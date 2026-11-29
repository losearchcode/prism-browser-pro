package subscription

import (
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"fmt"
	"sort"
	"strings"
)

// NormalizeProtocol maps protocol aliases into canonical sing-box outbound types.
func NormalizeProtocol(protocol string) string {
	p := strings.ToLower(strings.TrimSpace(protocol))
	switch p {
	case "ss":
		return "shadowsocks"
	case "hy2":
		return "hysteria2"
	case "wg":
		return "wireguard"
	case "socks":
		return "socks"
	case "socks5":
		return "socks"
	case "https":
		return "http"
	default:
		return p
	}
}

// ComputeNodeUID generates a deterministic SHA-256 identifier based on protocol,
// endpoint, credentials, and transport/TLS parameters while ignoring display names/tags.
func ComputeNodeUID(protocol, server string, port int, outbound map[string]any) string {
	normProto := NormalizeProtocol(protocol)
	normServer := strings.ToLower(strings.TrimSpace(server))

	canonical := map[string]any{
		"protocol": normProto,
		"server":   normServer,
		"port":     port,
	}

	credKeys := []string{
		"uuid", "password", "username", "method",
		"private_key", "peer_public_key", "pre_shared_key",
		"security", "alter_id", "flow", "obfs",
		"congestion_control", "udp_relay_mode",
	}
	for _, k := range credKeys {
		if v, ok := outbound[k]; ok && v != nil {
			canonical[k] = normalizeValue(v)
		}
	}

	transportKeys := []string{
		"transport", "tls", "network", "packet_encoding",
		"local_address", "peers", "reserved", "mtu",
		"up_mbps", "down_mbps", "version",
	}
	for _, k := range transportKeys {
		if v, ok := outbound[k]; ok && v != nil {
			canonical[k] = normalizeValue(v)
		}
	}

	encoded, err := json.Marshal(canonical)
	if err != nil {
		encoded = []byte(fmt.Sprintf("%s|%s|%d", normProto, normServer, port))
	}
	sum := sha256.Sum256(encoded)
	return hex.EncodeToString(sum[:])
}

func normalizeValue(v any) any {
	switch typed := v.(type) {
	case map[string]any:
		keys := make([]string, 0, len(typed))
		for k := range typed {
			keys = append(keys, k)
		}
		sort.Strings(keys)
		out := make(map[string]any, len(typed))
		for _, k := range keys {
			out[k] = normalizeValue(typed[k])
		}
		return out
	case []any:
		out := make([]any, len(typed))
		for i, item := range typed {
			out[i] = normalizeValue(item)
		}
		return out
	default:
		return v
	}
}
