package probe

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net"
	"net/http"
	"net/url"
	"strconv"
	"strings"
	"sync"
	"time"

	"mz-browser-pro/net-gateway/internal/model"
	"mz-browser-pro/net-gateway/internal/router"
)

// DefaultProbeURL is used when callers do not override the GeoIP probe endpoint.
const DefaultProbeURL = "https://ipwho.is/"

// ProbeThroughLocalProxy executes a real HTTP(S) probe strictly through the
// provided local proxy endpoint (no host environment fallback) and parses GeoIP metadata.
func ProbeThroughLocalProxy(
	ctx context.Context,
	host string,
	port int,
	username string,
	password string,
	probeURL string,
	timeout time.Duration,
) (*model.ExitProfile, int64, error) {
	if strings.TrimSpace(probeURL) == "" {
		probeURL = DefaultProbeURL
	}
	if timeout <= 0 {
		timeout = 10 * time.Second
	}

	proxyURL := &url.URL{
		Scheme: "http",
		User:   url.UserPassword(username, password),
		Host:   fmt.Sprintf("%s:%d", host, port),
	}
	client := &http.Client{
		Timeout: timeout,
		Transport: &http.Transport{
			Proxy: http.ProxyURL(proxyURL),
		},
	}

	req, err := http.NewRequestWithContext(ctx, http.MethodGet, probeURL, nil)
	if err != nil {
		return nil, 0, err
	}
	req.Header.Set("User-Agent", "mz-browser-pro-probe/1.0")
	req.Header.Set("Accept", "application/json")

	start := time.Now()
	resp, err := client.Do(req)
	latency := time.Since(start).Milliseconds()
	if err != nil {
		return nil, latency, err
	}
	defer resp.Body.Close()

	if resp.StatusCode < 200 || resp.StatusCode >= 300 {
		return nil, latency, fmt.Errorf("probe endpoint returned HTTP %d", resp.StatusCode)
	}

	body, err := io.ReadAll(io.LimitReader(resp.Body, 256*1024))
	if err != nil {
		return nil, latency, err
	}

	profile, err := ParseExitProfileJSON(body)
	if err != nil {
		return nil, latency, err
	}
	return profile, latency, nil
}

// ParseExitProfileJSON normalizes GeoIP payloads from ipwho.is, ip-api.com, ipinfo.io,
// or internal test servers.
func ParseExitProfileJSON(body []byte) (*model.ExitProfile, error) {
	var raw map[string]any
	if err := json.Unmarshal(body, &raw); err != nil {
		return nil, fmt.Errorf("decode probe response: %w", err)
	}

	ip := firstString(raw["ip"], raw["query"])
	if ip == "" {
		return nil, errors.New("probe response missing exit ip")
	}

	profile := &model.ExitProfile{
		IP:          ip,
		Country:     firstString(raw["country"], raw["country_name"]),
		CountryCode: firstString(raw["country_code"], raw["countryCode"]),
		City:        firstString(raw["city"]),
		IPType:      firstString(raw["ip_type"]),
	}
	if len(profile.Country) == 2 && profile.CountryCode == "" {
		profile.CountryCode = strings.ToUpper(profile.Country)
	}

	// Timezone can be a string (ip-api/ipinfo/mock) or an object {"id": "America/New_York"} (ipwho.is)
	switch tz := raw["timezone"].(type) {
	case string:
		profile.Timezone = strings.TrimSpace(tz)
	case map[string]any:
		profile.Timezone = firstString(tz["id"], tz["name"])
	}

	// Coordinates
	profile.Lat = firstFloatPtr(raw["lat"], raw["latitude"])
	profile.Lon = firstFloatPtr(raw["lon"], raw["longitude"])
	if profile.Lat == nil || profile.Lon == nil {
		if loc := firstString(raw["loc"]); strings.Contains(loc, ",") {
			parts := strings.SplitN(loc, ",", 2)
			if la, err := strconv.ParseFloat(strings.TrimSpace(parts[0]), 64); err == nil {
				if lo, err := strconv.ParseFloat(strings.TrimSpace(parts[1]), 64); err == nil {
					profile.Lat = &la
					profile.Lon = &lo
				}
			}
		}
	}

	// ASN / ISP
	if conn, ok := raw["connection"].(map[string]any); ok {
		profile.ASN = firstString(conn["asn"])
		profile.ISP = firstString(conn["isp"], conn["org"])
	}
	if profile.ASN == "" {
		profile.ASN = firstString(raw["asn"], raw["as"])
	}
	if profile.ISP == "" {
		profile.ISP = firstString(raw["isp"], raw["org"])
	}

	// IP Type inference if not explicitly present
	if profile.IPType == "" {
		if hosting, ok := raw["hosting"].(bool); ok && hosting {
			profile.IPType = "datacenter"
		} else if typ := firstString(raw["type"]); typ != "" {
			profile.IPType = strings.ToLower(typ)
		} else {
			profile.IPType = "unknown"
		}
	}

	return profile, nil
}

// CheckSOCKS5UDP verifies whether the local sing-box SOCKS5 mixed inbound
// accepts UDP ASSOCIATE with credentials.
func CheckSOCKS5UDP(ctx context.Context, host string, port int, username, password string, timeout time.Duration) bool {
	if timeout <= 0 {
		timeout = 3 * time.Second
	}
	d := net.Dialer{Timeout: timeout}
	conn, err := d.DialContext(ctx, "tcp", net.JoinHostPort(host, strconv.Itoa(port)))
	if err != nil {
		return false
	}
	defer conn.Close()
	_ = conn.SetDeadline(time.Now().Add(timeout))

	// Greeting: SOCKS5, 1 method: 0x02 (username/password)
	if _, err := conn.Write([]byte{0x05, 0x01, 0x02}); err != nil {
		return false
	}
	methodResp := make([]byte, 2)
	if _, err := io.ReadFull(conn, methodResp); err != nil || methodResp[0] != 0x05 || methodResp[1] != 0x02 {
		return false
	}

	// RFC 1929 username/password subnegotiation
	auth := make([]byte, 0, 3+len(username)+len(password))
	auth = append(auth, 0x01, byte(len(username)))
	auth = append(auth, []byte(username)...)
	auth = append(auth, byte(len(password)))
	auth = append(auth, []byte(password)...)
	if _, err := conn.Write(auth); err != nil {
		return false
	}
	authResp := make([]byte, 2)
	if _, err := io.ReadFull(conn, authResp); err != nil || authResp[1] != 0x00 {
		return false
	}

	// SOCKS5 UDP ASSOCIATE request (0.0.0.0:0)
	if _, err := conn.Write([]byte{0x05, 0x03, 0x00, 0x01, 0, 0, 0, 0, 0, 0}); err != nil {
		return false
	}
	repHeader := make([]byte, 4)
	if _, err := io.ReadFull(conn, repHeader); err != nil {
		return false
	}
	return repHeader[0] == 0x05 && repHeader[1] == 0x00
}

// ProbeNode starts an ephemeral sing-box instance for a single node, measures
// exit IP intelligence and SOCKS5 UDP capability, and tears down cleanly.
func ProbeNode(ctx context.Context, node model.ProxyNode, probeURL string, timeout time.Duration, disableRemoteDNS bool) model.ProbeResult {
	res := model.ProbeResult{NodeUID: node.NodeUID}
	if len(node.Outbound) == 0 {
		res.Error = "node outbound config is empty"
		return res
	}

	port, user, pass, cleanup, err := router.StartEphemeralNodeBox(node.Outbound, disableRemoteDNS)
	if err != nil {
		res.Error = err.Error()
		return res
	}
	defer cleanup()

	profile, latency, err := ProbeThroughLocalProxy(ctx, "127.0.0.1", port, user, pass, probeURL, timeout)
	res.LatencyMS = latency
	if err != nil {
		res.Error = err.Error()
		return res
	}

	res.Success = true
	res.ExitProfile = profile
	res.UDPSupported = CheckSOCKS5UDP(ctx, "127.0.0.1", port, user, pass, 3*time.Second)
	return res
}

// ProbeNodesConcurrent probes a batch of nodes using a bounded worker pool.
func ProbeNodesConcurrent(ctx context.Context, req model.ProbeRequest, disableRemoteDNS bool) []model.ProbeResult {
	results := make([]model.ProbeResult, len(req.Nodes))
	if len(req.Nodes) == 0 {
		return results
	}
	concurrency := req.Concurrency
	if concurrency <= 0 {
		concurrency = 5
	}
	if concurrency > len(req.Nodes) {
		concurrency = len(req.Nodes)
	}
	timeout := time.Duration(req.TimeoutMS) * time.Millisecond
	if timeout <= 0 {
		timeout = 10 * time.Second
	}

	jobs := make(chan int, len(req.Nodes))
	for i := range req.Nodes {
		jobs <- i
	}
	close(jobs)

	var wg sync.WaitGroup
	for w := 0; w < concurrency; w++ {
		wg.Add(1)
		go func() {
			defer wg.Done()
			for idx := range jobs {
				results[idx] = ProbeNode(ctx, req.Nodes[idx], req.ProbeURL, timeout, disableRemoteDNS)
			}
		}()
	}
	wg.Wait()
	return results
}

func firstString(vals ...any) string {
	for _, v := range vals {
		switch t := v.(type) {
		case string:
			if s := strings.TrimSpace(t); s != "" {
				return s
			}
		case float64:
			return strconv.FormatInt(int64(t), 10)
		case int:
			return strconv.Itoa(t)
		}
	}
	return ""
}

func firstFloatPtr(vals ...any) *float64 {
	for _, v := range vals {
		switch t := v.(type) {
		case float64:
			val := t
			return &val
		case string:
			if f, err := strconv.ParseFloat(strings.TrimSpace(t), 64); err == nil {
				return &f
			}
		}
	}
	return nil
}
