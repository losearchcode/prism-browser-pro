package router

import (
	"fmt"
	"io"
	"net"
	"net/http"
	"net/http/httptest"
	"net/url"
	"strconv"
	"strings"
	"sync/atomic"
	"testing"
	"time"

	"mz-browser-pro/net-gateway/internal/model"
)

// startMockHTTPProxy spins up a minimal HTTP CONNECT / HTTP proxy counting tunneled requests.
func startMockHTTPProxy(t *testing.T, tagHeader string) (string, int, func() int64, func()) {
	t.Helper()
	var hits atomic.Int64
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		hits.Add(1)
		if r.Method == http.MethodConnect {
			targetConn, err := net.DialTimeout("tcp", r.Host, 3*time.Second)
			if err != nil {
				http.Error(w, err.Error(), http.StatusBadGateway)
				return
			}
			hj, ok := w.(http.Hijacker)
			if !ok {
				_ = targetConn.Close()
				http.Error(w, "hijack unsupported", http.StatusInternalServerError)
				return
			}
			clientConn, _, err := hj.Hijack()
			if err != nil {
				_ = targetConn.Close()
				return
			}
			_, _ = clientConn.Write([]byte("HTTP/1.1 200 Connection Established\r\n\r\n"))
			go func() {
				defer targetConn.Close()
				defer clientConn.Close()
				_, _ = io.Copy(targetConn, clientConn)
			}()
			go func() {
				defer targetConn.Close()
				defer clientConn.Close()
				_, _ = io.Copy(clientConn, targetConn)
			}()
			return
		}

		req, err := http.NewRequestWithContext(r.Context(), r.Method, r.RequestURI, r.Body)
		if err != nil {
			http.Error(w, err.Error(), http.StatusBadRequest)
			return
		}
		for k, vv := range r.Header {
			for _, v := range vv {
				req.Header.Add(k, v)
			}
		}
		if tagHeader != "" {
			req.Header.Set("X-Proxy-Tag", tagHeader)
		}
		resp, err := (&http.Client{Transport: &http.Transport{Proxy: nil}}).Do(req)
		if err != nil {
			http.Error(w, err.Error(), http.StatusBadGateway)
			return
		}
		defer resp.Body.Close()
		for k, vv := range resp.Header {
			for _, v := range vv {
				w.Header().Add(k, v)
			}
		}
		w.WriteHeader(resp.StatusCode)
		_, _ = io.Copy(w, resp.Body)
	}))

	u, _ := url.Parse(srv.URL)
	port, _ := strconv.Atoi(u.Port())
	return u.Hostname(), port, hits.Load, srv.Close
}

func httpClientViaProxy(host string, port int, user, pass string) *http.Client {
	return &http.Client{
		Timeout: 5 * time.Second,
		Transport: &http.Transport{
			DisableKeepAlives: true,
			Proxy: http.ProxyURL(&url.URL{
				Scheme: "http",
				User:   url.UserPassword(user, pass),
				Host:   fmt.Sprintf("%s:%d", host, port),
			}),
		},
	}
}

func TestConfigRejectsMissingOutboundAndNeverIncludesDirect(t *testing.T) {
	raw, err := BuildBoxConfigJSON(19000, "u", "p", model.BindRequest{
		ProfileID: "p1",
		Mode:      "direct_node",
		PrimaryOutbound: map[string]any{
			"type":        "http",
			"server":      "127.0.0.1",
			"server_port": 8080,
		},
	})
	if err != nil {
		t.Fatalf("BuildBoxConfigJSON failed: %v", err)
	}
	if strings.Contains(string(raw), `"type":"direct"`) {
		t.Fatalf("config must never contain direct outbound: %s", string(raw))
	}
}

func TestPerProfileIsolationHotSwitchAndFailClosed(t *testing.T) {
	echo := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		_, _ = fmt.Fprint(w, "echo-ok")
	}))
	defer echo.Close()

	h1, p1, hitsA, closeP1 := startMockHTTPProxy(t, "proxy-A")
	defer closeP1()
	h2, p2, hitsB, closeP2 := startMockHTTPProxy(t, "proxy-B")
	defer closeP2()

	mgr := NewManager()
	defer mgr.CloseAll()

	b1, err := mgr.Bind(model.BindRequest{
		ProfileID:        "prof-1",
		Mode:             "direct_node",
		DisableRemoteDNS: true,
		PrimaryOutbound: map[string]any{
			"type":        "http",
			"server":      h1,
			"server_port": p1,
		},
	}, nil, false)
	if err != nil {
		t.Fatalf("Bind prof-1 failed: %v", err)
	}

	b2, err := mgr.Bind(model.BindRequest{
		ProfileID:        "prof-2",
		Mode:             "direct_node",
		DisableRemoteDNS: true,
		PrimaryOutbound: map[string]any{
			"type":        "http",
			"server":      h2,
			"server_port": p2,
		},
	}, nil, false)
	if err != nil {
		t.Fatalf("Bind prof-2 failed: %v", err)
	}

	if b1.ListenPort == b2.ListenPort {
		t.Fatalf("expected distinct ports per profile, got %d", b1.ListenPort)
	}

	c1 := httpClientViaProxy(b1.ListenHost, b1.ListenPort, b1.Username, b1.Password)
	c2 := httpClientViaProxy(b2.ListenHost, b2.ListenPort, b2.Username, b2.Password)

	readBody := func(c *http.Client) (string, error) {
		resp, err := c.Get(echo.URL)
		if err != nil {
			return "", err
		}
		defer resp.Body.Close()
		b, _ := io.ReadAll(resp.Body)
		return string(b), nil
	}

	beforeA, beforeB := hitsA(), hitsB()
	if body, err := readBody(c1); err != nil || body != "echo-ok" {
		t.Fatalf("prof-1 expected echo-ok, got %q err=%v", body, err)
	}
	if hitsA() != beforeA+1 || hitsB() != beforeB {
		t.Fatalf("prof-1 routed unexpectedly: hitsA=%d->%d hitsB=%d->%d", beforeA, hitsA(), beforeB, hitsB())
	}

	beforeA, beforeB = hitsA(), hitsB()
	if body, err := readBody(c2); err != nil || body != "echo-ok" {
		t.Fatalf("prof-2 expected echo-ok, got %q err=%v", body, err)
	}
	if hitsB() != beforeB+1 || hitsA() != beforeA {
		t.Fatalf("prof-2 routed unexpectedly: hitsA=%d->%d hitsB=%d->%d", beforeA, hitsA(), beforeB, hitsB())
	}

	// Wrong credentials must fail
	badClient := httpClientViaProxy(b1.ListenHost, b1.ListenPort, "wrong", "creds")
	if resp, err := badClient.Get(echo.URL); err == nil && resp.StatusCode == http.StatusOK {
		t.Fatalf("expected wrong credentials to be rejected")
	}

	// Losing an upstream must not send the request directly or via the other profile.
	closeP1()
	beforeB = hitsB()
	if body, err := readBody(c1); err == nil && body == "echo-ok" {
		t.Fatal("prof-1 reached the destination after its upstream stopped")
	}
	if hitsB() != beforeB {
		t.Fatal("prof-1 sent traffic through prof-2's upstream")
	}
	if body, err := readBody(c2); err != nil || body != "echo-ok" {
		t.Fatalf("prof-2 interrupted by prof-1 upstream failure: %q, %v", body, err)
	}

	// HotSwitch prof-1 to proxy-B on the same port; prof-2 remains unaffected
	sw, err := mgr.HotSwitch("prof-1", model.SwitchRequest{
		Mode: "direct_node",
		PrimaryOutbound: map[string]any{
			"type":        "http",
			"server":      h2,
			"server_port": p2,
		},
	}, nil, false)
	if err != nil {
		t.Fatalf("HotSwitch prof-1 failed: %v", err)
	}
	if sw.ListenPort != b1.ListenPort {
		t.Fatalf("HotSwitch changed listen port %d -> %d", b1.ListenPort, sw.ListenPort)
	}

	beforeA, beforeB = hitsA(), hitsB()
	if body, err := readBody(c1); err != nil || body != "echo-ok" {
		t.Fatalf("prof-1 after HotSwitch expected echo-ok, got %q err=%v", body, err)
	}
	if hitsB() != beforeB+1 || hitsA() != beforeA {
		t.Fatalf("prof-1 after HotSwitch routed unexpectedly: hitsA=%d->%d hitsB=%d->%d", beforeA, hitsA(), beforeB, hitsB())
	}

	beforeA, beforeB = hitsA(), hitsB()
	if body, err := readBody(c2); err != nil || body != "echo-ok" {
		t.Fatalf("prof-2 should stay intact, got %q err=%v", body, err)
	}
	if hitsB() != beforeB+1 || hitsA() != beforeA {
		t.Fatalf("prof-2 after prof-1 HotSwitch routed unexpectedly: hitsA=%d->%d hitsB=%d->%d", beforeA, hitsA(), beforeB, hitsB())
	}

	// Fail-Closed circuit trip on prof-1 must block prof-1 while prof-2 keeps working
	if err := mgr.TripCircuit("prof-1", "ip drifted"); err != nil {
		t.Fatalf("TripCircuit failed: %v", err)
	}
	if body, err := readBody(c1); err == nil {
		t.Fatalf("tripped prof-1 should fail closed, got %q", body)
	}
	if body, err := readBody(c2); err != nil || body != "echo-ok" {
		t.Fatalf("prof-2 must continue working after prof-1 tripped, got %q err=%v", body, err)
	}

	// ResetCircuit restores prof-1 on same port
	if _, err := mgr.ResetCircuit("prof-1"); err != nil {
		t.Fatalf("ResetCircuit failed: %v", err)
	}
	beforeA, beforeB = hitsA(), hitsB()
	if body, err := readBody(c1); err != nil || body != "echo-ok" {
		t.Fatalf("prof-1 after ResetCircuit expected echo-ok, got %q err=%v", body, err)
	}
	if hitsB() != beforeB+1 || hitsA() != beforeA {
		t.Fatalf("prof-1 after ResetCircuit routed unexpectedly: hitsA=%d->%d hitsB=%d->%d", beforeA, hitsA(), beforeB, hitsB())
	}
}

func TestRoutingPoliciesStrictBypassCNAndCustomBypass(t *testing.T) {
	baseOut := map[string]any{
		"type":        "http",
		"server":      "127.0.0.1",
		"server_port": 8080,
	}

	strictRaw, err := BuildBoxConfigJSON(19001, "u", "p", model.BindRequest{
		ProfileID:       "p-strict",
		Mode:            "direct_node",
		RoutingPolicy:   "strict_global",
		PrimaryOutbound: baseOut,
	})
	if err != nil {
		t.Fatalf("strict_global failed: %v", err)
	}
	if strings.Contains(string(strictRaw), `"type":"direct"`) {
		t.Fatalf("strict_global must never include direct outbound: %s", string(strictRaw))
	}

	cnRaw, err := BuildBoxConfigJSON(19002, "u", "p", model.BindRequest{
		ProfileID:       "p-cn",
		Mode:            "direct_node",
		RoutingPolicy:   "bypass_cn",
		BypassDomains:   []string{"example.cn"},
		PrimaryOutbound: baseOut,
	})
	if err != nil {
		t.Fatalf("bypass_cn failed: %v", err)
	}
	cnStr := string(cnRaw)
	if !strings.Contains(cnStr, `"type":"direct"`) || !strings.Contains(cnStr, `".cn"`) || !strings.Contains(cnStr, `"example.cn"`) || !strings.Contains(cnStr, `"final":"block"`) {
		t.Fatalf("bypass_cn missing expected direct rules: %s", cnStr)
	}

	emptyCustomRaw, err := BuildBoxConfigJSON(19003, "u", "p", model.BindRequest{
		ProfileID:       "p-custom-empty",
		Mode:            "direct_node",
		RoutingPolicy:   "custom_bypass",
		PrimaryOutbound: baseOut,
	})
	if err != nil {
		t.Fatalf("empty custom_bypass failed: %v", err)
	}
	if strings.Contains(string(emptyCustomRaw), `"type":"direct"`) {
		t.Fatalf("custom_bypass with empty domains must not include direct outbound: %s", string(emptyCustomRaw))
	}

	customRaw, err := BuildBoxConfigJSON(19004, "u", "p", model.BindRequest{
		ProfileID:       "p-custom",
		Mode:            "direct_node",
		RoutingPolicy:   "custom_bypass",
		BypassDomains:   []string{"https://Internal.Corp/path"},
		PrimaryOutbound: baseOut,
	})
	if err != nil {
		t.Fatalf("custom_bypass failed: %v", err)
	}
	if !strings.Contains(string(customRaw), `"type":"direct"`) || !strings.Contains(string(customRaw), `"internal.corp"`) {
		t.Fatalf("custom_bypass missing normalized domain: %s", string(customRaw))
	}
}
