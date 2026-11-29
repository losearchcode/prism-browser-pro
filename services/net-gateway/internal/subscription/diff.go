package subscription

import "mz-browser-pro/net-gateway/internal/model"

// DiffNodes computes a 3-way diff between existing pool nodes and newly parsed
// subscription nodes while preserving any bound node missing from incoming as "orphaned".
func DiffNodes(existing []model.ProxyNode, boundUIDs []string, incoming []model.ProxyNode) model.DiffResult {
	boundSet := make(map[string]struct{}, len(boundUIDs))
	for _, uid := range boundUIDs {
		if uid != "" {
			boundSet[uid] = struct{}{}
		}
	}

	existingByUID := make(map[string]model.ProxyNode, len(existing))
	for _, node := range existing {
		existingByUID[node.NodeUID] = node
	}

	seenIncoming := make(map[string]struct{}, len(incoming))
	var res model.DiffResult

	for _, inc := range incoming {
		if inc.NodeUID == "" {
			continue
		}
		if _, dup := seenIncoming[inc.NodeUID]; dup {
			continue
		}
		seenIncoming[inc.NodeUID] = struct{}{}

		if prev, exists := existingByUID[inc.NodeUID]; exists {
			updated := inc
			if updated.Status == "" || updated.Status == "orphaned" {
				updated.Status = "active"
			}
			// Preserve previously probed exit intelligence unless refreshed
			if updated.ExitIP == "" {
				updated.ExitIP = prev.ExitIP
				updated.ExitCountry = prev.ExitCountry
				updated.ExitCountryCode = prev.ExitCountryCode
				updated.ExitCity = prev.ExitCity
				updated.ExitTimezone = prev.ExitTimezone
				updated.ExitLat = prev.ExitLat
				updated.ExitLon = prev.ExitLon
				updated.ExitASN = prev.ExitASN
				updated.ExitISP = prev.ExitISP
				updated.IPType = prev.IPType
				updated.UDPSupported = prev.UDPSupported
				updated.LatencyMS = prev.LatencyMS
			}
			res.Updated = append(res.Updated, updated)
			res.Merged = append(res.Merged, updated)
		} else {
			if inc.Status == "" {
				inc.Status = "active"
			}
			res.Added = append(res.Added, inc)
			res.Merged = append(res.Merged, inc)
		}
	}

	for _, prev := range existing {
		if _, stillPresent := seenIncoming[prev.NodeUID]; stillPresent {
			continue
		}
		if _, isBound := boundSet[prev.NodeUID]; isBound {
			orphaned := prev
			orphaned.Status = "orphaned"
			res.Orphaned = append(res.Orphaned, orphaned)
			res.Merged = append(res.Merged, orphaned)
		} else {
			res.Removed = append(res.Removed, prev)
		}
	}

	return res
}
