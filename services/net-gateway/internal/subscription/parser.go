package subscription

import (
	"context"
	"encoding/base64"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net/http"
	"net/url"
	"strconv"
	"strings"
	"time"

	"gopkg.in/yaml.v3"

	"mz-browser-pro/net-gateway/internal/model"
)

const maxSubscriptionBytes = 16 * 1024 * 1024

// ParseUserInfoHeader parses the standard Subscription-Userinfo header.
func ParseUserInfoHeader(header string) *model.SubscriptionUserInfo {
	header = strings.TrimSpace(header)
	if header == "" {
		return nil
	}
	info := &model.SubscriptionUserInfo{}
	matched := false
	for _, part := range strings.Split(header, ";") {
		kv := strings.SplitN(strings.TrimSpace(part), "=", 2)
		if len(kv) != 2 {
			continue
		}
		key := strings.ToLower(strings.TrimSpace(kv[0]))
		val, err := strconv.ParseInt(strings.TrimSpace(kv[1]), 10, 64)
		if err != nil {
			continue
		}
		switch key {
		case "upload":
			info.Upload = val
			matched = true
		case "download":
			info.Download = val
			matched = true
		case "total":
			info.Total = val
			matched = true
		case "expire":
			info.Expire = val
			matched = true
		}
	}
	if !matched {
		return nil
	}
	return info
}

// FetchSubscription downloads subscription text via a dedicated HTTP client
// (never borrowing host env proxy or business profile routers).
func FetchSubscription(
	ctx context.Context,
	subURL string,
	userAgent string,
	customClient *http.Client,
) (*model.ParseSubscriptionResponse, error) {
	parsedURL, err := url.Parse(strings.TrimSpace(subURL))
	if err != nil || (parsedURL.Scheme != "http" && parsedURL.Scheme != "https") {
		return nil, fmt.Errorf("invalid subscription URL")
	}

	client := customClient
	if client == nil {
		client = &http.Client{
			Timeout: 25 * time.Second,
			Transport: &http.Transport{
				Proxy: nil,
			},
		}
	}

	req, err := http.NewRequestWithContext(ctx, http.MethodGet, parsedURL.String(), nil)
	if err != nil {
		return nil, err
	}
	if strings.TrimSpace(userAgent) == "" {
		userAgent = "sing-box/1.14.5 mz-browser-pro"
	}
	req.Header.Set("User-Agent", userAgent)

	resp, err := client.Do(req)
	if err != nil {
		return nil, fmt.Errorf("fetch subscription failed: %w", err)
	}
	defer resp.Body.Close()

	if resp.StatusCode < 200 || resp.StatusCode >= 300 {
		return nil, fmt.Errorf("subscription server returned HTTP %d", resp.StatusCode)
	}

	rawBytes, err := io.ReadAll(io.LimitReader(resp.Body, maxSubscriptionBytes))
	if err != nil {
		return nil, fmt.Errorf("read subscription body failed: %w", err)
	}

	parsed, err := ParseContent(string(rawBytes))
	if err != nil {
		return nil, err
	}
	parsed.UserInfo = ParseUserInfoHeader(resp.Header.Get("Subscription-Userinfo"))
	return parsed, nil
}

// ParseContent parses Sing-box JSON, SIP008 JSON, Clash/Mihomo YAML, or Base64/plain URI lists.
func ParseContent(raw string) (*model.ParseSubscriptionResponse, error) {
	cleaned := strings.TrimPrefix(strings.TrimSpace(raw), "\uFEFF")
	if cleaned == "" {
		return nil, errors.New("subscription content is empty")
	}

	if strings.HasPrefix(cleaned, "{") || strings.HasPrefix(cleaned, "[") {
		if resp, ok := tryParseJSON(cleaned); ok {
			return resp, nil
		}
	}

	if looksLikeClashYAML(cleaned) {
		if resp, ok, err := tryParseClashYAML(cleaned); ok {
			return resp, err
		}
	}

	uriText := cleaned
	format := "uri-list"
	if !containsProxyScheme(uriText) {
		if decoded, ok := decodeBase64Flexible(cleaned); ok && containsProxyScheme(decoded) {
			uriText = decoded
			format = "base64-uri"
		} else if looksLikeClashYAML(decoded) {
			if resp, ok, err := tryParseClashYAML(decoded); ok {
				return resp, err
			}
		}
	}

	resp := parseURILines(uriText, format)
	if len(resp.Nodes) == 0 {
		if respYAML, ok, err := tryParseClashYAML(cleaned); ok && err == nil && len(respYAML.Nodes) > 0 {
			return respYAML, nil
		}
		return nil, errors.New("no valid proxy nodes found in subscription content")
	}
	return resp, nil
}

func tryParseJSON(raw string) (*model.ParseSubscriptionResponse, bool) {
	var doc map[string]any
	if err := json.Unmarshal([]byte(raw), &doc); err != nil {
		return nil, false
	}

	if rawOutbounds, ok := doc["outbounds"].([]any); ok {
		resp := &model.ParseSubscriptionResponse{Format: "sing-box-json"}
		for _, entry := range rawOutbounds {
			ob, ok := entry.(map[string]any)
			if !ok {
				continue
			}
			typ := NormalizeProtocol(asString(ob["type"]))
			if typ == "" || typ == "direct" || typ == "block" || typ == "dns" || typ == "selector" || typ == "urltest" {
				continue
			}
			node, warn := nodeFromSingboxOutbound(ob)
			if warn != "" {
				resp.Warnings = append(resp.Warnings, warn)
				continue
			}
			resp.Nodes = append(resp.Nodes, node)
		}
		if len(resp.Nodes) > 0 {
			return resp, true
		}
	}

	if servers, ok := doc["servers"].([]any); ok {
		resp := &model.ParseSubscriptionResponse{Format: "sip008-json"}
		for _, entry := range servers {
			s, ok := entry.(map[string]any)
			if !ok {
				continue
			}
			host := asString(s["server"])
			port := asInt(s["server_port"])
			method := asString(s["method"])
			password := asString(s["password"])
			remarks := asString(s["remarks"])
			if host == "" || port <= 0 || method == "" {
				continue
			}
			if remarks == "" {
				remarks = fmt.Sprintf("%s:%d", host, port)
			}
			ob := map[string]any{
				"type":        "shadowsocks",
				"server":      host,
				"server_port": port,
				"method":      method,
				"password":    password,
			}
			resp.Nodes = append(resp.Nodes, buildNode(remarks, "shadowsocks", host, port, ob))
		}
		if len(resp.Nodes) > 0 {
			return resp, true
		}
	}

	return nil, false
}

func looksLikeClashYAML(text string) bool {
	return strings.Contains(text, "proxies:")
}

func tryParseClashYAML(raw string) (*model.ParseSubscriptionResponse, bool, error) {
	var doc map[string]any
	if err := yaml.Unmarshal([]byte(raw), &doc); err != nil {
		return nil, false, nil
	}
	rawProxies, ok := doc["proxies"].([]any)
	if !ok {
		return nil, false, nil
	}
	resp := &model.ParseSubscriptionResponse{Format: "clash-yaml"}
	for idx, item := range rawProxies {
		m, ok := item.(map[string]any)
		if !ok {
			continue
		}
		node, err := nodeFromClashMap(m)
		if err != nil {
			resp.Warnings = append(resp.Warnings, fmt.Sprintf("clash proxy #%d (%s): %v", idx+1, asString(m["name"]), err))
			continue
		}
		resp.Nodes = append(resp.Nodes, node)
	}
	if len(resp.Nodes) == 0 {
		return nil, false, errors.New("clash YAML contained no supported proxies")
	}
	return resp, true, nil
}

func nodeFromSingboxOutbound(ob map[string]any) (model.ProxyNode, string) {
	cloned := cloneMap(ob)
	proto := NormalizeProtocol(asString(cloned["type"]))
	cloned["type"] = proto
	name := asString(cloned["tag"])
	server := asString(cloned["server"])
	port := asInt(cloned["server_port"])
	if proto == "wireguard" && server == "" {
		if peers, ok := cloned["peers"].([]any); ok && len(peers) > 0 {
			if p0, ok := peers[0].(map[string]any); ok {
				server = asString(p0["address"])
				port = asInt(p0["port"])
			}
		}
	}
	if server == "" || port <= 0 {
		return model.ProxyNode{}, fmt.Sprintf("outbound %q (%s) missing server/port", name, proto)
	}
	if name == "" {
		name = fmt.Sprintf("%s-%s:%d", proto, server, port)
	}
	delete(cloned, "tag")
	return buildNode(name, proto, server, port, cloned), ""
}

func nodeFromClashMap(m map[string]any) (model.ProxyNode, error) {
	proto := NormalizeProtocol(asString(m["type"]))
	name := asString(m["name"])
	server := asString(m["server"])
	port := asInt(m["port"])
	if server == "" || port <= 0 {
		return model.ProxyNode{}, errors.New("missing server or port")
	}
	if name == "" {
		name = fmt.Sprintf("%s-%s:%d", proto, server, port)
	}

	ob := map[string]any{
		"type":        proto,
		"server":      server,
		"server_port": port,
	}

	switch proto {
	case "shadowsocks":
		ob["method"] = asString(m["cipher"])
		if ob["method"] == "" {
			ob["method"] = asString(m["method"])
		}
		ob["password"] = asString(m["password"])
		if ob["method"] == "" || ob["password"] == "" {
			return model.ProxyNode{}, errors.New("shadowsocks missing cipher or password")
		}
	case "vmess":
		ob["uuid"] = asString(m["uuid"])
		ob["alter_id"] = asInt(m["alterId"])
		sec := asString(m["cipher"])
		if sec == "" {
			sec = "auto"
		}
		ob["security"] = sec
		applyClashTransportAndTLS(m, ob, asBool(m["tls"]))
	case "vless":
		ob["uuid"] = asString(m["uuid"])
		if flow := asString(m["flow"]); flow != "" {
			ob["flow"] = flow
		}
		tlsEnabled := asBool(m["tls"]) || m["reality-opts"] != nil
		applyClashTransportAndTLS(m, ob, tlsEnabled)
	case "trojan":
		ob["password"] = asString(m["password"])
		applyClashTransportAndTLS(m, ob, true)
	case "hysteria2":
		ob["password"] = asString(m["password"])
		if obfs := asString(m["obfs"]); obfs != "" {
			ob["obfs"] = map[string]any{
				"type":     obfs,
				"password": asString(m["obfs-password"]),
			}
		}
		applyClashTLS(m, ob, true)
	case "tuic":
		ob["uuid"] = asString(m["uuid"])
		ob["password"] = asString(m["password"])
		if cc := asString(m["congestion-controller"]); cc != "" {
			ob["congestion_control"] = cc
		}
		if mode := asString(m["udp-relay-mode"]); mode != "" {
			ob["udp_relay_mode"] = mode
		}
		applyClashTLS(m, ob, true)
	case "socks":
		if u := asString(m["username"]); u != "" {
			ob["username"] = u
		}
		if p := asString(m["password"]); p != "" {
			ob["password"] = p
		}
		ob["version"] = "5"
	case "http":
		if u := asString(m["username"]); u != "" {
			ob["username"] = u
		}
		if p := asString(m["password"]); p != "" {
			ob["password"] = p
		}
		if asBool(m["tls"]) {
			applyClashTLS(m, ob, true)
		}
	case "wireguard":
		ob["private_key"] = asString(m["private-key"])
		if addr := asString(m["ip"]); addr != "" {
			ob["local_address"] = []string{ensureCIDR(addr)}
		}
		ob["peer_public_key"] = asString(m["public-key"])
		if psk := asString(m["pre-shared-key"]); psk != "" {
			ob["pre_shared_key"] = psk
		}
		if mtu := asInt(m["mtu"]); mtu > 0 {
			ob["mtu"] = mtu
		}
	default:
		return model.ProxyNode{}, fmt.Errorf("unsupported clash protocol %q", proto)
	}

	return buildNode(name, proto, server, port, ob), nil
}

func applyClashTransportAndTLS(m map[string]any, ob map[string]any, tlsEnabled bool) {
	applyClashTLS(m, ob, tlsEnabled)
	netType := strings.ToLower(asString(m["network"]))
	switch netType {
	case "ws":
		tr := map[string]any{"type": "ws"}
		if wsOpts, ok := m["ws-opts"].(map[string]any); ok {
			if p := asString(wsOpts["path"]); p != "" {
				tr["path"] = p
			}
			if hdrs, ok := wsOpts["headers"].(map[string]any); ok {
				tr["headers"] = hdrs
			}
		}
		ob["transport"] = tr
	case "grpc":
		tr := map[string]any{"type": "grpc"}
		if grpcOpts, ok := m["grpc-opts"].(map[string]any); ok {
			if sn := asString(grpcOpts["grpc-service-name"]); sn != "" {
				tr["service_name"] = sn
			}
		}
		ob["transport"] = tr
	case "h2", "http":
		tr := map[string]any{"type": "http"}
		if h2Opts, ok := m["h2-opts"].(map[string]any); ok {
			if p := asString(h2Opts["path"]); p != "" {
				tr["path"] = p
			}
			if hosts, ok := h2Opts["host"].([]any); ok {
				tr["host"] = hosts
			}
		}
		ob["transport"] = tr
	}
}

func applyClashTLS(m map[string]any, ob map[string]any, enabled bool) {
	if !enabled {
		return
	}
	tlsCfg := map[string]any{"enabled": true}
	if sni := firstNonEmpty(asString(m["servername"]), asString(m["sni"])); sni != "" {
		tlsCfg["server_name"] = sni
	}
	if asBool(m["skip-cert-verify"]) {
		tlsCfg["insecure"] = true
	}
	if alpn, ok := m["alpn"].([]any); ok && len(alpn) > 0 {
		tlsCfg["alpn"] = alpn
	}
	if fp := asString(m["client-fingerprint"]); fp != "" {
		tlsCfg["utls"] = map[string]any{
			"enabled":     true,
			"fingerprint": fp,
		}
	}
	if realityOpts, ok := m["reality-opts"].(map[string]any); ok {
		reality := map[string]any{"enabled": true}
		if pk := asString(realityOpts["public-key"]); pk != "" {
			reality["public_key"] = pk
		}
		if sid := asString(realityOpts["short-id"]); sid != "" {
			reality["short_id"] = sid
		}
		tlsCfg["reality"] = reality
	}
	ob["tls"] = tlsCfg
}

func parseURILines(raw, format string) *model.ParseSubscriptionResponse {
	resp := &model.ParseSubscriptionResponse{Format: format}
	lines := strings.Split(strings.ReplaceAll(raw, "\r\n", "\n"), "\n")
	for idx, line := range lines {
		line = strings.TrimSpace(line)
		if line == "" || strings.HasPrefix(line, "#") {
			continue
		}
		node, err := parseSingleURI(line)
		if err != nil {
			resp.Warnings = append(resp.Warnings, fmt.Sprintf("line %d: %v", idx+1, err))
			continue
		}
		resp.Nodes = append(resp.Nodes, node)
	}
	return resp
}

func parseSingleURI(line string) (model.ProxyNode, error) {
	lower := strings.ToLower(line)
	switch {
	case strings.HasPrefix(lower, "vmess://"):
		return parseVMessURI(line)
	case strings.HasPrefix(lower, "ss://"):
		return parseSSURI(line)
	case strings.HasPrefix(lower, "vless://"):
		return parseVLESSURI(line)
	case strings.HasPrefix(lower, "trojan://"):
		return parseTrojanURI(line)
	case strings.HasPrefix(lower, "hysteria2://"), strings.HasPrefix(lower, "hy2://"):
		return parseHysteria2URI(line)
	case strings.HasPrefix(lower, "tuic://"):
		return parseTUICURI(line)
	case strings.HasPrefix(lower, "socks5://"), strings.HasPrefix(lower, "socks://"):
		return parseSocksOrHTTPURI(line, "socks")
	case strings.HasPrefix(lower, "http://"), strings.HasPrefix(lower, "https://"):
		return parseSocksOrHTTPURI(line, "http")
	case strings.HasPrefix(lower, "wireguard://"), strings.HasPrefix(lower, "wg://"):
		return parseWireGuardURI(line)
	default:
		return model.ProxyNode{}, fmt.Errorf("unsupported URI scheme")
	}
}

func parseVMessURI(raw string) (model.ProxyNode, error) {
	payload := strings.TrimPrefix(raw, "vmess://")
	if decoded, ok := decodeBase64Flexible(payload); ok && strings.HasPrefix(strings.TrimSpace(decoded), "{") {
		var m map[string]any
		if err := json.Unmarshal([]byte(decoded), &m); err != nil {
			return model.ProxyNode{}, fmt.Errorf("invalid vmess json: %w", err)
		}
		host := asString(m["add"])
		port := asInt(m["port"])
		uuid := asString(m["id"])
		if host == "" || port <= 0 || uuid == "" {
			return model.ProxyNode{}, errors.New("vmess missing add/port/id")
		}
		name := firstNonEmpty(asString(m["ps"]), fmt.Sprintf("vmess-%s:%d", host, port))
		sec := firstNonEmpty(asString(m["scy"]), "auto")
		ob := map[string]any{
			"type":        "vmess",
			"server":      host,
			"server_port": port,
			"uuid":        uuid,
			"alter_id":    asInt(m["aid"]),
			"security":    sec,
		}
		if strings.EqualFold(asString(m["tls"]), "tls") {
			tlsCfg := map[string]any{"enabled": true}
			if sni := firstNonEmpty(asString(m["sni"]), asString(m["host"])); sni != "" {
				tlsCfg["server_name"] = sni
			}
			if fp := asString(m["fp"]); fp != "" {
				tlsCfg["utls"] = map[string]any{"enabled": true, "fingerprint": fp}
			}
			ob["tls"] = tlsCfg
		}
		netType := strings.ToLower(asString(m["net"]))
		switch netType {
		case "ws":
			tr := map[string]any{"type": "ws"}
			if p := asString(m["path"]); p != "" {
				tr["path"] = p
			}
			if h := asString(m["host"]); h != "" {
				tr["headers"] = map[string]any{"Host": h}
			}
			ob["transport"] = tr
		case "grpc":
			tr := map[string]any{"type": "grpc"}
			if sn := asString(m["path"]); sn != "" {
				tr["service_name"] = sn
			}
			ob["transport"] = tr
		}
		return buildNode(name, "vmess", host, port, ob), nil
	}
	return model.ProxyNode{}, errors.New("unsupported vmess URI format")
}

func parseSSURI(raw string) (model.ProxyNode, error) {
	u, err := url.Parse(raw)
	if err != nil {
		return model.ProxyNode{}, err
	}
	name := firstNonEmpty(unescapeFrag(u.Fragment), "")
	var method, password, host string
	var port int

	if u.User != nil && u.Hostname() != "" {
		host = u.Hostname()
		port, _ = strconv.Atoi(u.Port())
		rawUser := u.User.Username()
		if p, hasPass := u.User.Password(); hasPass {
			method = rawUser
			password = p
		} else if decoded, ok := decodeBase64Flexible(rawUser); ok {
			parts := strings.SplitN(decoded, ":", 2)
			if len(parts) == 2 {
				method = parts[0]
				password = parts[1]
			}
		}
	} else {
		body := strings.TrimPrefix(raw, "ss://")
		if idx := strings.Index(body, "#"); idx >= 0 {
			name = unescapeFrag(body[idx+1:])
			body = body[:idx]
		}
		if idx := strings.Index(body, "?"); idx >= 0 {
			body = body[:idx]
		}
		if decoded, ok := decodeBase64Flexible(body); ok {
			at := strings.LastIndex(decoded, "@")
			if at > 0 {
				creds := strings.SplitN(decoded[:at], ":", 2)
				hp := decoded[at+1:]
				if len(creds) == 2 {
					method = creds[0]
					password = creds[1]
				}
				if parsedHP, err := url.Parse("ss://" + hp); err == nil {
					host = parsedHP.Hostname()
					port, _ = strconv.Atoi(parsedHP.Port())
				}
			}
		}
	}
	if host == "" || port <= 0 || method == "" {
		return model.ProxyNode{}, errors.New("invalid ss URI")
	}
	if name == "" {
		name = fmt.Sprintf("ss-%s:%d", host, port)
	}
	ob := map[string]any{
		"type":        "shadowsocks",
		"server":      host,
		"server_port": port,
		"method":      method,
		"password":    password,
	}
	return buildNode(name, "shadowsocks", host, port, ob), nil
}

func parseVLESSURI(raw string) (model.ProxyNode, error) {
	u, err := url.Parse(raw)
	if err != nil {
		return model.ProxyNode{}, err
	}
	uuid := ""
	if u.User != nil {
		uuid = u.User.Username()
	}
	host := u.Hostname()
	port, _ := strconv.Atoi(u.Port())
	if uuid == "" || host == "" || port <= 0 {
		return model.ProxyNode{}, errors.New("vless missing uuid/server/port")
	}
	q := u.Query()
	name := firstNonEmpty(unescapeFrag(u.Fragment), fmt.Sprintf("vless-%s:%d", host, port))
	ob := map[string]any{
		"type":        "vless",
		"server":      host,
		"server_port": port,
		"uuid":        uuid,
	}
	if flow := q.Get("flow"); flow != "" {
		ob["flow"] = flow
	}
	applyQueryTLSAndTransport(q, ob, false)
	return buildNode(name, "vless", host, port, ob), nil
}

func parseTrojanURI(raw string) (model.ProxyNode, error) {
	u, err := url.Parse(raw)
	if err != nil {
		return model.ProxyNode{}, err
	}
	password := ""
	if u.User != nil {
		password = u.User.Username()
	}
	host := u.Hostname()
	port, _ := strconv.Atoi(u.Port())
	if password == "" || host == "" || port <= 0 {
		return model.ProxyNode{}, errors.New("trojan missing password/server/port")
	}
	q := u.Query()
	name := firstNonEmpty(unescapeFrag(u.Fragment), fmt.Sprintf("trojan-%s:%d", host, port))
	ob := map[string]any{
		"type":        "trojan",
		"server":      host,
		"server_port": port,
		"password":    password,
	}
	applyQueryTLSAndTransport(q, ob, true)
	return buildNode(name, "trojan", host, port, ob), nil
}

func parseHysteria2URI(raw string) (model.ProxyNode, error) {
	u, err := url.Parse(raw)
	if err != nil {
		return model.ProxyNode{}, err
	}
	password := ""
	if u.User != nil {
		password = u.User.Username()
		if p, ok := u.User.Password(); ok && p != "" {
			password = password + ":" + p
		}
	}
	host := u.Hostname()
	port, _ := strconv.Atoi(u.Port())
	if port == 0 {
		port = 443
	}
	if password == "" || host == "" {
		return model.ProxyNode{}, errors.New("hysteria2 missing password/server")
	}
	q := u.Query()
	name := firstNonEmpty(unescapeFrag(u.Fragment), fmt.Sprintf("hy2-%s:%d", host, port))
	ob := map[string]any{
		"type":        "hysteria2",
		"server":      host,
		"server_port": port,
		"password":    password,
	}
	if obfs := q.Get("obfs"); obfs != "" {
		ob["obfs"] = map[string]any{
			"type":     obfs,
			"password": q.Get("obfs-password"),
		}
	}
	applyQueryTLS(q, ob, true)
	return buildNode(name, "hysteria2", host, port, ob), nil
}

func parseTUICURI(raw string) (model.ProxyNode, error) {
	u, err := url.Parse(raw)
	if err != nil {
		return model.ProxyNode{}, err
	}
	if u.User == nil {
		return model.ProxyNode{}, errors.New("tuic missing credentials")
	}
	uuid := u.User.Username()
	password, _ := u.User.Password()
	host := u.Hostname()
	port, _ := strconv.Atoi(u.Port())
	if uuid == "" || host == "" || port <= 0 {
		return model.ProxyNode{}, errors.New("tuic missing uuid/server/port")
	}
	q := u.Query()
	name := firstNonEmpty(unescapeFrag(u.Fragment), fmt.Sprintf("tuic-%s:%d", host, port))
	ob := map[string]any{
		"type":        "tuic",
		"server":      host,
		"server_port": port,
		"uuid":        uuid,
		"password":    password,
	}
	if cc := q.Get("congestion_control"); cc != "" {
		ob["congestion_control"] = cc
	}
	if mode := q.Get("udp_relay_mode"); mode != "" {
		ob["udp_relay_mode"] = mode
	}
	applyQueryTLS(q, ob, true)
	return buildNode(name, "tuic", host, port, ob), nil
}

func parseSocksOrHTTPURI(raw, proto string) (model.ProxyNode, error) {
	u, err := url.Parse(raw)
	if err != nil {
		return model.ProxyNode{}, err
	}
	host := u.Hostname()
	port, _ := strconv.Atoi(u.Port())
	if port == 0 {
		switch strings.ToLower(u.Scheme) {
		case "https":
			port = 443
		case "http":
			port = 80
		default:
			port = 1080
		}
	}
	if host == "" {
		return model.ProxyNode{}, fmt.Errorf("%s missing server", proto)
	}
	name := firstNonEmpty(unescapeFrag(u.Fragment), fmt.Sprintf("%s-%s:%d", proto, host, port))
	ob := map[string]any{
		"type":        proto,
		"server":      host,
		"server_port": port,
	}
	if proto == "socks" {
		ob["version"] = "5"
	}
	if u.User != nil {
		if user := u.User.Username(); user != "" {
			ob["username"] = user
		}
		if pass, ok := u.User.Password(); ok && pass != "" {
			ob["password"] = pass
		}
	}
	if strings.EqualFold(u.Scheme, "https") {
		ob["tls"] = map[string]any{"enabled": true, "server_name": host}
	}
	return buildNode(name, proto, host, port, ob), nil
}

func parseWireGuardURI(raw string) (model.ProxyNode, error) {
	u, err := url.Parse(raw)
	if err != nil {
		return model.ProxyNode{}, err
	}
	host := u.Hostname()
	port, _ := strconv.Atoi(u.Port())
	if port == 0 {
		port = 51820
	}
	priv := ""
	if u.User != nil {
		priv = u.User.Username()
	}
	q := u.Query()
	pub := q.Get("publickey")
	if host == "" || priv == "" || pub == "" {
		return model.ProxyNode{}, errors.New("wireguard missing server, private_key, or publickey")
	}
	name := firstNonEmpty(unescapeFrag(u.Fragment), fmt.Sprintf("wg-%s:%d", host, port))
	addrs := []string{"10.0.0.2/32"}
	if rawAddr := q.Get("address"); rawAddr != "" {
		parts := strings.Split(rawAddr, ",")
		addrs = addrs[:0]
		for _, a := range parts {
			if t := strings.TrimSpace(a); t != "" {
				addrs = append(addrs, ensureCIDR(t))
			}
		}
	}
	ob := map[string]any{
		"type":            "wireguard",
		"server":          host,
		"server_port":     port,
		"private_key":     priv,
		"peer_public_key": pub,
		"local_address":   addrs,
	}
	if mtu, err := strconv.Atoi(q.Get("mtu")); err == nil && mtu > 0 {
		ob["mtu"] = mtu
	}
	return buildNode(name, "wireguard", host, port, ob), nil
}

func applyQueryTLSAndTransport(q url.Values, ob map[string]any, defaultTLS bool) {
	applyQueryTLS(q, ob, defaultTLS)
	netType := strings.ToLower(q.Get("type"))
	switch netType {
	case "ws":
		tr := map[string]any{"type": "ws"}
		if p := q.Get("path"); p != "" {
			tr["path"] = p
		}
		if h := q.Get("host"); h != "" {
			tr["headers"] = map[string]any{"Host": h}
		}
		ob["transport"] = tr
	case "grpc":
		tr := map[string]any{"type": "grpc"}
		if sn := q.Get("serviceName"); sn != "" {
			tr["service_name"] = sn
		}
		ob["transport"] = tr
	case "http", "h2":
		tr := map[string]any{"type": "http"}
		if p := q.Get("path"); p != "" {
			tr["path"] = p
		}
		if h := q.Get("host"); h != "" {
			tr["host"] = strings.Split(h, ",")
		}
		ob["transport"] = tr
	}
}

func applyQueryTLS(q url.Values, ob map[string]any, defaultTLS bool) {
	sec := strings.ToLower(q.Get("security"))
	if sec == "" && defaultTLS {
		sec = "tls"
	}
	if sec != "tls" && sec != "reality" {
		return
	}
	tlsCfg := map[string]any{"enabled": true}
	if sni := firstNonEmpty(q.Get("sni"), q.Get("peer")); sni != "" {
		tlsCfg["server_name"] = sni
	}
	if q.Get("allowInsecure") == "1" || strings.EqualFold(q.Get("allowInsecure"), "true") || q.Get("insecure") == "1" {
		tlsCfg["insecure"] = true
	}
	if alpn := q.Get("alpn"); alpn != "" {
		tlsCfg["alpn"] = strings.Split(alpn, ",")
	}
	if fp := q.Get("fp"); fp != "" {
		tlsCfg["utls"] = map[string]any{"enabled": true, "fingerprint": fp}
	}
	if sec == "reality" {
		reality := map[string]any{"enabled": true}
		if pbk := q.Get("pbk"); pbk != "" {
			reality["public_key"] = pbk
		}
		if sid := q.Get("sid"); sid != "" {
			reality["short_id"] = sid
		}
		tlsCfg["reality"] = reality
	}
	ob["tls"] = tlsCfg
}

func buildNode(name, proto, server string, port int, outbound map[string]any) model.ProxyNode {
	normProto := NormalizeProtocol(proto)
	return model.ProxyNode{
		NodeUID:  ComputeNodeUID(normProto, server, port, outbound),
		Name:     name,
		Protocol: normProto,
		Server:   server,
		Port:     port,
		Outbound: outbound,
		Status:   "active",
	}
}

func containsProxyScheme(text string) bool {
	lower := strings.ToLower(text)
	for _, s := range []string{"vless://", "vmess://", "trojan://", "ss://", "hysteria2://", "hy2://", "tuic://", "socks5://", "socks://", "http://", "https://", "wireguard://", "wg://"} {
		if strings.Contains(lower, s) {
			return true
		}
	}
	return false
}

func decodeBase64Flexible(s string) (string, bool) {
	cleaned := strings.TrimSpace(strings.NewReplacer("\r", "", "\n", "", " ", "").Replace(s))
	if cleaned == "" {
		return "", false
	}
	for _, enc := range []*base64.Encoding{
		base64.StdEncoding,
		base64.RawStdEncoding,
		base64.URLEncoding,
		base64.RawURLEncoding,
	} {
		if b, err := enc.DecodeString(cleaned); err == nil {
			return string(b), true
		}
	}
	return "", false
}

func cloneMap(in map[string]any) map[string]any {
	out := make(map[string]any, len(in))
	for k, v := range in {
		out[k] = v
	}
	return out
}

func unescapeFrag(frag string) string {
	v, err := url.QueryUnescape(frag)
	if err != nil {
		return frag
	}
	return v
}

func ensureCIDR(addr string) string {
	if strings.Contains(addr, "/") {
		return addr
	}
	if strings.Contains(addr, ":") {
		return addr + "/128"
	}
	return addr + "/32"
}

func firstNonEmpty(values ...string) string {
	for _, v := range values {
		if t := strings.TrimSpace(v); t != "" {
			return t
		}
	}
	return ""
}

func asString(v any) string {
	switch t := v.(type) {
	case string:
		return strings.TrimSpace(t)
	case fmt.Stringer:
		return strings.TrimSpace(t.String())
	default:
		return ""
	}
}

func asInt(v any) int {
	switch t := v.(type) {
	case int:
		return t
	case int64:
		return int(t)
	case float64:
		return int(t)
	case string:
		i, _ := strconv.Atoi(strings.TrimSpace(t))
		return i
	default:
		return 0
	}
}

func asBool(v any) bool {
	switch t := v.(type) {
	case bool:
		return t
	case string:
		return strings.EqualFold(strings.TrimSpace(t), "true") || strings.TrimSpace(t) == "1"
	case int:
		return t != 0
	default:
		return false
	}
}
