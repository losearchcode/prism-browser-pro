package router

import (
	"context"
	"crypto/rand"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"net"
	"strings"

	box "github.com/sagernet/sing-box"
	"github.com/sagernet/sing-box/include"
	"github.com/sagernet/sing-box/option"
	singjson "github.com/sagernet/sing/common/json"
	"github.com/sagernet/sing/service"

	"mz-browser-pro/net-gateway/internal/model"
)

// AllocatePort reserves a free ephemeral localhost TCP port and releases it for immediate rebind.
func AllocatePort() (int, error) {
	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		return 0, fmt.Errorf("allocate ephemeral port: %w", err)
	}
	port := ln.Addr().(*net.TCPAddr).Port
	_ = ln.Close()
	return port, nil
}

// RandomHex returns a cryptographically random lowercase hex string of byteLen bytes.
func RandomHex(byteLen int) (string, error) {
	buf := make([]byte, byteLen)
	if _, err := rand.Read(buf); err != nil {
		return "", err
	}
	return hex.EncodeToString(buf), nil
}

// BuildBoxConfigJSON builds a strictly isolated, Fail-Closed sing-box v1.14 config
// for a single profile (zero direct outbound fallback).
func BuildBoxConfigJSON(listenPort int, username, password string, req model.BindRequest) ([]byte, error) {
	if listenPort <= 0 || listenPort > 65535 {
		return nil, fmt.Errorf("invalid listen port: %d", listenPort)
	}
	if len(req.PrimaryOutbound) == 0 {
		return nil, errors.New("primary_outbound is required")
	}
	if !isProxyOutbound(req.PrimaryOutbound) {
		return nil, errors.New("primary_outbound must be a proxy node")
	}

	mode := strings.ToLower(strings.TrimSpace(req.Mode))
	if mode == "" {
		mode = "direct_node"
	}

	outbounds := make([]map[string]any, 0, 3)

	switch mode {
	case "chain":
		if len(req.LandingOutbound) == 0 {
			return nil, errors.New("landing_outbound is required for chain mode")
		}
		if !isProxyOutbound(req.LandingOutbound) {
			return nil, errors.New("landing_outbound must be a proxy node")
		}
		relay := cloneOutbound(req.PrimaryOutbound, "relay")
		delete(relay, "detour")

		landing := cloneOutbound(req.LandingOutbound, "target")
		landing["detour"] = "relay"

		outbounds = append(outbounds, relay, landing)
	case "direct_node", "custom_proxy":
		target := cloneOutbound(req.PrimaryOutbound, "target")
		delete(target, "detour")
		outbounds = append(outbounds, target)
	default:
		return nil, fmt.Errorf("unsupported bind mode: %s", req.Mode)
	}

	// Fail-Closed default: only register "out-direct" when an explicit bypass policy asks for it.
	policy := strings.ToLower(strings.TrimSpace(req.RoutingPolicy))
	if policy == "" {
		policy = "strict_global"
	}
	bypassDomains := cleanDomains(req.BypassDomains)
	rules := make([]map[string]any, 0, 4)

	switch policy {
	case "strict_global":
		// Zero direct outbound: Fail-Closed strict global routing.
	case "bypass_cn":
		outbounds = append(outbounds, map[string]any{
			"type": "direct",
			"tag":  "out-direct",
		})
		rules = append(rules, map[string]any{
			"inbound":       []string{"profile-in"},
			"ip_is_private": true,
			"action":        "route",
			"outbound":      "out-direct",
		})
		suffixes := mergeDomainSuffixes([]string{
			".cn", "qq.com", "weixin.qq.com", "wechat.com", "alipay.com",
			"taobao.com", "tmall.com", "jd.com", "baidu.com", "bilibili.com",
			"douyin.com", "163.com", "126.com", "dingtalk.com", "feishu.cn", "weibo.com",
		}, bypassDomains)
		rules = append(rules, map[string]any{
			"inbound":       []string{"profile-in"},
			"domain_suffix": suffixes,
			"action":        "route",
			"outbound":      "out-direct",
		})
	case "custom_bypass":
		if len(bypassDomains) > 0 {
			outbounds = append(outbounds, map[string]any{
				"type": "direct",
				"tag":  "out-direct",
			})
			rules = append(rules, map[string]any{
				"inbound":       []string{"profile-in"},
				"domain_suffix": bypassDomains,
				"action":        "route",
				"outbound":      "out-direct",
			})
		}
	default:
		return nil, fmt.Errorf("unsupported routing_policy: %s", req.RoutingPolicy)
	}

	outbounds = append(outbounds, map[string]any{
		"type": "block",
		"tag":  "block",
	})

	inbound := map[string]any{
		"type":        "mixed",
		"tag":         "profile-in",
		"listen":      "127.0.0.1",
		"listen_port": listenPort,
		"users": []map[string]any{
			{
				"username": username,
				"password": password,
			},
		},
	}

	rules = append(rules, map[string]any{
		"inbound":  []string{"profile-in"},
		"action":   "route",
		"outbound": "target",
	})

	route := map[string]any{
		"final": "block",
		"rules": rules,
	}

	cfg := map[string]any{
		"log": map[string]any{
			"level":    "warn",
			"disabled": false,
		},
		"inbounds":  []map[string]any{inbound},
		"outbounds": outbounds,
		"route":     route,
	}

	if !req.DisableRemoteDNS {
		cfg["dns"] = map[string]any{
			"servers": []map[string]any{
				{
					"type": "local",
					"tag":  "bootstrap-dns",
				},
				{
					"type":        "https",
					"tag":         "remote-dns",
					"server":      "1.1.1.1",
					"server_port": 443,
					"path":        "/dns-query",
					"detour":      "target",
				},
			},
			"final":    "remote-dns",
			"strategy": "prefer_ipv4",
		}
		route["default_domain_resolver"] = "bootstrap-dns"
	}

	return json.Marshal(cfg)
}

// StartBoxFromConfig validates, builds, and starts an embedded sing-box instance.
func StartBoxFromConfig(rawJSON []byte) (*box.Box, context.CancelFunc, error) {
	globalCtx := include.Context(context.Background())
	options, err := singjson.UnmarshalExtendedContext[option.Options](globalCtx, rawJSON)
	if err != nil {
		return nil, nil, fmt.Errorf("decode sing-box config: %w", err)
	}

	ctx, cancel := context.WithCancel(service.ExtendContext(globalCtx))
	instance, err := box.New(box.Options{
		Context: ctx,
		Options: options,
	})
	if err != nil {
		cancel()
		return nil, nil, fmt.Errorf("create sing-box instance: %w", err)
	}

	if err := instance.Start(); err != nil {
		_ = instance.Close()
		cancel()
		return nil, nil, fmt.Errorf("start sing-box instance: %w", err)
	}
	return instance, cancel, nil
}

// StartEphemeralNodeBox spins up a temporary isolated sing-box listener for a single node
// (used for node exit probing and isolated subscription fetching).
func StartEphemeralNodeBox(outbound map[string]any, disableRemoteDNS bool) (int, string, string, func(), error) {
	port, err := AllocatePort()
	if err != nil {
		return 0, "", "", nil, err
	}
	user, err := RandomHex(8)
	if err != nil {
		return 0, "", "", nil, err
	}
	pass, err := RandomHex(12)
	if err != nil {
		return 0, "", "", nil, err
	}

	raw, err := BuildBoxConfigJSON(port, user, pass, model.BindRequest{
		ProfileID:        "ephemeral",
		Mode:             "direct_node",
		PrimaryOutbound:  outbound,
		DisableRemoteDNS: disableRemoteDNS,
	})
	if err != nil {
		return 0, "", "", nil, err
	}

	instance, cancel, err := StartBoxFromConfig(raw)
	if err != nil {
		return 0, "", "", nil, err
	}
	cleanup := func() {
		_ = instance.Close()
		cancel()
	}
	return port, user, pass, cleanup, nil
}

// StartEphemeralBindBox starts an isolated temporary sing-box listener for validating
// a candidate BindRequest (single node, chain, routing policy, DNS) before committing.
func StartEphemeralBindBox(req model.BindRequest) (int, string, string, func(), error) {
	port, err := AllocatePort()
	if err != nil {
		return 0, "", "", nil, err
	}
	user, err := RandomHex(8)
	if err != nil {
		return 0, "", "", nil, err
	}
	pass, err := RandomHex(16)
	if err != nil {
		return 0, "", "", nil, err
	}

	raw, err := BuildBoxConfigJSON(port, user, pass, req)
	if err != nil {
		return 0, "", "", nil, err
	}

	instance, cancel, err := StartBoxFromConfig(raw)
	if err != nil {
		return 0, "", "", nil, err
	}
	cleanup := func() {
		_ = instance.Close()
		cancel()
	}
	return port, user, pass, cleanup, nil
}

func isProxyOutbound(outbound map[string]any) bool {
	typ, _ := outbound["type"].(string)
	switch strings.ToLower(strings.TrimSpace(typ)) {
	case "", "direct", "block", "dns", "selector", "urltest":
		return false
	default:
		return true
	}
}

func cloneOutbound(src map[string]any, tag string) map[string]any {
	out := make(map[string]any, len(src)+1)
	for k, v := range src {
		out[k] = v
	}
	out["tag"] = tag
	return out
}

func cleanDomains(items []string) []string {
	out := make([]string, 0, len(items))
	seen := make(map[string]struct{}, len(items))
	for _, raw := range items {
		d := strings.ToLower(strings.TrimSpace(raw))
		d = strings.TrimPrefix(d, "http://")
		d = strings.TrimPrefix(d, "https://")
		if idx := strings.IndexByte(d, '/'); idx >= 0 {
			d = d[:idx]
		}
		d = strings.TrimSuffix(d, ".")
		if d == "" {
			continue
		}
		if _, ok := seen[d]; ok {
			continue
		}
		seen[d] = struct{}{}
		out = append(out, d)
	}
	return out
}

func mergeDomainSuffixes(base, extra []string) []string {
	seen := make(map[string]struct{}, len(base)+len(extra))
	out := make([]string, 0, len(base)+len(extra))
	for _, item := range append(append([]string(nil), base...), extra...) {
		if _, ok := seen[item]; ok {
			continue
		}
		seen[item] = struct{}{}
		out = append(out, item)
	}
	return out
}
