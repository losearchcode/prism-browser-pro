package api

import (
	"bytes"
	"encoding/json"
	"fmt"
	"io"
	"net"
	"net/http"
	"net/http/httptest"
	"net/url"
	"strconv"
	"sync/atomic"
	"testing"
	"time"

	"mz-browser-pro/net-gateway/internal/guard"
	"mz-browser-pro/net-gateway/internal/model"
	"mz-browser-pro/net-gateway/internal/router"
)

func newTestServer() (*Server, func()) {
	rm := router.NewManager()
	hub := guard.NewEventHub()
	g := guard.NewAntiDriftGuard(rm, hub)
	srv := NewServer("test-secret-token", rm, g, hub)
	return srv, func() {
		g.StopAll()
		srv.Close()
		rm.CloseAll()
	}
}

func TestClientProxyRefusesDirectOutbound(t *testing.T) {
	srv, cleanup := newTestServer()
	defer cleanup()

	req := httptest.NewRequest(http.MethodPost, "/v1/client-proxy", bytes.NewBufferString(`{"outbound":{"type":"direct"}}`))
	req.Header.Set("Authorization", "Bearer test-secret-token")
	res := httptest.NewRecorder()
	srv.Handler().ServeHTTP(res, req)
	if res.Code != http.StatusBadRequest || srv.clientRouter.Count() != 0 || srv.router.Count() != 0 {
		t.Fatalf("expected direct outbound to be rejected without a binding, status=%d", res.Code)
	}
}

func TestClientProxyBindsAuthenticatedPortOutsideWindowRouter(t *testing.T) {
	srv, cleanup := newTestServer()
	defer cleanup()
	target := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, _ *http.Request) {
		_, _ = fmt.Fprint(w, "synthetic-target")
	}))
	defer target.Close()
	host, port, hits, closeProxy := startMockProxyForAPI(t, "client")
	defer closeProxy()

	bind := httptest.NewRequest(http.MethodPost, "/v1/client-proxy", bytes.NewBufferString(
		fmt.Sprintf(`{"outbound":{"type":"http","server":%q,"server_port":%d}}`, host, port)))
	bind.Header.Set("Authorization", "Bearer test-secret-token")
	res := httptest.NewRecorder()
	srv.Handler().ServeHTTP(res, bind)
	var bound model.BindResponse
	if res.Code != http.StatusOK || json.Unmarshal(res.Body.Bytes(), &bound) != nil {
		t.Fatalf("failed to bind the application proxy: %d", res.Code)
	}
	if srv.router.Count() != 0 || srv.clientRouter.Count() != 1 {
		t.Fatal("application bind changed the list of window bindings")
	}
	client := &http.Client{Timeout: 3 * time.Second, Transport: &http.Transport{
		DisableKeepAlives: true,
		Proxy: http.ProxyURL(&url.URL{
			Scheme: "http",
			Host:   net.JoinHostPort(bound.ListenHost, strconv.Itoa(bound.ListenPort)),
			User:   url.UserPassword(bound.Username, bound.Password),
		}),
	}}
	resp, err := client.Get(target.URL)
	if err != nil {
		t.Fatalf("request through application proxy: %v", err)
	}
	_ = resp.Body.Close()
	if resp.StatusCode != http.StatusOK || hits.Load() != 1 {
		t.Fatalf("application request did not reach the configured node: status=%d hits=%d", resp.StatusCode, hits.Load())
	}

	closeProxy()
	resp, err = client.Get(target.URL)
	if err == nil {
		_ = resp.Body.Close()
		if resp.StatusCode == http.StatusOK {
			t.Fatal("application reached the target after its node stopped")
		}
	}
}

func TestAuthMiddlewareRejectsMissingAndInvalidTokens(t *testing.T) {
	srv, cleanup := newTestServer()
	defer cleanup()

	ts := httptest.NewServer(srv.Handler())
	defer ts.Close()

	resp, err := http.Get(ts.URL + "/v1/health")
	if err != nil {
		t.Fatalf("GET health failed: %v", err)
	}
	_ = resp.Body.Close()
	if resp.StatusCode != http.StatusUnauthorized {
		t.Fatalf("expected 401 without token, got %d", resp.StatusCode)
	}

	req, _ := http.NewRequest(http.MethodGet, ts.URL+"/v1/health", nil)
	req.Header.Set("Authorization", "Bearer test-secret-token")
	resp2, err := http.DefaultClient.Do(req)
	if err != nil {
		t.Fatalf("GET health with token failed: %v", err)
	}
	_ = resp2.Body.Close()
	if resp2.StatusCode != http.StatusOK {
		t.Fatalf("expected 200 with valid token, got %d", resp2.StatusCode)
	}
}

func TestSubscriptionParseDiffAndProfileLifecycle(t *testing.T) {
	srv, cleanup := newTestServer()
	defer cleanup()

	ts := httptest.NewServer(srv.Handler())
	defer ts.Close()

	doPost := func(path string, body any) *http.Response {
		b, _ := json.Marshal(body)
		req, _ := http.NewRequest(http.MethodPost, ts.URL+path, bytes.NewReader(b))
		req.Header.Set("Authorization", "Bearer test-secret-token")
		req.Header.Set("Content-Type", "application/json")
		resp, err := http.DefaultClient.Do(req)
		if err != nil {
			t.Fatalf("POST %s failed: %v", path, err)
		}
		return resp
	}

	parseResp := doPost("/v1/subscriptions/parse", model.ParseSubscriptionRequest{
		RawContent: "socks5://u:p@127.0.0.1:1080#Node-1",
	})
	defer parseResp.Body.Close()
	if parseResp.StatusCode != http.StatusOK {
		t.Fatalf("expected 200 on parse, got %d", parseResp.StatusCode)
	}

	bindResp := doPost("/v1/profiles/env-1/bind", model.BindRequest{
		Mode:             "direct_node",
		DisableRemoteDNS: true,
		SkipInitialProbe: true,
		PrimaryOutbound: map[string]any{
			"type":        "socks",
			"server":      "127.0.0.1",
			"server_port": 1080,
		},
	})
	defer bindResp.Body.Close()
	if bindResp.StatusCode != http.StatusOK {
		t.Fatalf("expected 200 on bind, got %d", bindResp.StatusCode)
	}

	tripResp := doPost("/v1/profiles/env-1/trip", model.TripRequest{Reason: "test trip"})
	defer tripResp.Body.Close()
	if tripResp.StatusCode != http.StatusOK {
		t.Fatalf("expected 200 on trip, got %d", tripResp.StatusCode)
	}

	delReq, _ := http.NewRequest(http.MethodDelete, ts.URL+"/v1/profiles/env-1/unbind", nil)
	delReq.Header.Set("Authorization", "Bearer test-secret-token")
	delResp, err := http.DefaultClient.Do(delReq)
	if err != nil {
		t.Fatalf("DELETE unbind failed: %v", err)
	}
	_ = delResp.Body.Close()
	if delResp.StatusCode != http.StatusOK {
		t.Fatalf("expected 200 on unbind, got %d", delResp.StatusCode)
	}
}

func startMockProxyForAPI(t *testing.T, label string) (string, int, *atomic.Int64, func()) {
	t.Helper()
	var hits atomic.Int64
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		hits.Add(1)
		if r.Method == http.MethodConnect {
			tc, err := net.DialTimeout("tcp", r.Host, 3*time.Second)
			if err != nil {
				http.Error(w, err.Error(), http.StatusBadGateway)
				return
			}
			hj := w.(http.Hijacker)
			cc, _, err := hj.Hijack()
			if err != nil {
				_ = tc.Close()
				return
			}
			_, _ = cc.Write([]byte("HTTP/1.1 200 Connection Established\r\n\r\n"))
			go func() {
				defer tc.Close()
				defer cc.Close()
				_, _ = io.Copy(tc, cc)
			}()
			go func() {
				defer tc.Close()
				defer cc.Close()
				_, _ = io.Copy(cc, tc)
			}()
			return
		}
		req, err := http.NewRequestWithContext(r.Context(), r.Method, r.RequestURI, r.Body)
		if err != nil {
			http.Error(w, err.Error(), http.StatusBadRequest)
			return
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
		w.Header().Set("X-Mock-Proxy", label)
		w.WriteHeader(resp.StatusCode)
		_, _ = io.Copy(w, resp.Body)
	}))
	u, _ := url.Parse(srv.URL)
	port, _ := strconv.Atoi(u.Port())
	return u.Hostname(), port, &hits, srv.Close
}

func deadPortForAPI(t *testing.T) int {
	t.Helper()
	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatalf("listen failed: %v", err)
	}
	port := ln.Addr().(*net.TCPAddr).Port
	_ = ln.Close()
	return port
}

func TestHotSwitchAndResetValidateBeforeCommitAndHandleConcurrentUnbind(t *testing.T) {
	srv, cleanup := newTestServer()
	defer cleanup()
	ts := httptest.NewServer(srv.Handler())
	defer ts.Close()

	// Controllable GeoIP / echo probe endpoint.
	var probeDelayMs atomic.Int64
	var probeIP atomic.Value
	var probeCC atomic.Value
	probeIP.Store("203.0.113.10")
	probeCC.Store("US")
	probeSrv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if d := probeDelayMs.Load(); d > 0 {
			time.Sleep(time.Duration(d) * time.Millisecond)
		}
		w.Header().Set("Content-Type", "application/json")
		ip, _ := probeIP.Load().(string)
		cc, _ := probeCC.Load().(string)
		if cc == "" {
			_, _ = fmt.Fprintf(w, `{"ip":%q}`, ip)
			return
		}
		_, _ = fmt.Fprintf(w, `{"ip":%q,"country_code":%q}`, ip, cc)
	}))
	defer probeSrv.Close()

	h1, p1, hits1, close1 := startMockProxyForAPI(t, "proxy-1")
	defer close1()
	h2, p2, hits2, close2 := startMockProxyForAPI(t, "proxy-2")
	defer close2()
	deadPort := deadPortForAPI(t)

	doJSON := func(method, path string, body any) (*http.Response, []byte) {
		var r io.Reader
		if body != nil {
			b, _ := json.Marshal(body)
			r = bytes.NewReader(b)
		}
		req, _ := http.NewRequest(method, ts.URL+path, r)
		req.Header.Set("Authorization", "Bearer test-secret-token")
		if body != nil {
			req.Header.Set("Content-Type", "application/json")
		}
		resp, err := http.DefaultClient.Do(req)
		if err != nil {
			t.Fatalf("%s %s failed: %v", method, path, err)
		}
		defer resp.Body.Close()
		raw, _ := io.ReadAll(resp.Body)
		return resp, raw
	}

	// 1. Bind missing country_code when BlockOnCountryChange=true must fail closed (422).
	probeCC.Store("")
	resp, raw := doJSON(http.MethodPost, "/v1/profiles/env-miss/bind", model.BindRequest{
		Mode:                 "direct_node",
		DisableRemoteDNS:     true,
		BlockOnCountryChange: true,
		ExpectedCountry:      "US",
		ProbeURL:             probeSrv.URL,
		PrimaryOutbound:      map[string]any{"type": "http", "server": h1, "server_port": p1},
	})
	if resp.StatusCode != http.StatusUnprocessableEntity {
		t.Fatalf("expected 422 on missing country_code, got %d: %s", resp.StatusCode, string(raw))
	}

	// 2. Bind valid env-live with proxy-1.
	probeIP.Store("203.0.113.10")
	probeCC.Store("US")
	resp, raw = doJSON(http.MethodPost, "/v1/profiles/env-live/bind", model.BindRequest{
		Mode:                 "direct_node",
		DisableRemoteDNS:     true,
		BlockOnIPChange:      true,
		BlockOnCountryChange: true,
		ExpectedIP:           "203.0.113.10",
		ExpectedCountry:      "US",
		ProbeURL:             probeSrv.URL,
		PrimaryOutbound:      map[string]any{"type": "http", "server": h1, "server_port": p1},
	})
	if resp.StatusCode != http.StatusOK {
		t.Fatalf("bind env-live failed: %d %s", resp.StatusCode, string(raw))
	}
	var bound model.BindResponse
	_ = json.Unmarshal(raw, &bound)

	proxyClient := &http.Client{
		Timeout: 5 * time.Second,
		Transport: &http.Transport{
			DisableKeepAlives: true,
			Proxy: http.ProxyURL(&url.URL{
				Scheme: "http",
				User:   url.UserPassword(bound.Username, bound.Password),
				Host:   fmt.Sprintf("%s:%d", bound.ListenHost, bound.ListenPort),
			}),
		},
	}

	// 3. HotSwitch to dead proxy fails (422) and leaves proxy-1 untouched.
	resp, raw = doJSON(http.MethodPost, "/v1/profiles/env-live/switch", model.SwitchRequest{
		Mode:            "direct_node",
		ExpectedIP:      "203.0.113.10",
		ExpectedCountry: "US",
		PrimaryOutbound: map[string]any{"type": "http", "server": "127.0.0.1", "server_port": deadPort},
	})
	if resp.StatusCode != http.StatusUnprocessableEntity {
		t.Fatalf("expected 422 for unreachable candidate, got %d: %s", resp.StatusCode, string(raw))
	}
	before1 := hits1.Load()
	checkResp, err := proxyClient.Get(probeSrv.URL)
	if err != nil {
		t.Fatalf("old route should still work after failed HotSwitch: %v", err)
	}
	_ = checkResp.Body.Close()
	if hits1.Load() != before1+1 {
		t.Fatalf("expected request to still go via proxy-1")
	}

	// 4. HotSwitch with mismatched country_code fails (422) and preserves proxy-1.
	probeCC.Store("DE")
	resp, raw = doJSON(http.MethodPost, "/v1/profiles/env-live/switch", model.SwitchRequest{
		Mode:            "direct_node",
		ExpectedIP:      "203.0.113.10",
		ExpectedCountry: "US",
		PrimaryOutbound: map[string]any{"type": "http", "server": h2, "server_port": p2},
	})
	if resp.StatusCode != http.StatusUnprocessableEntity {
		t.Fatalf("expected 422 for country mismatch, got %d: %s", resp.StatusCode, string(raw))
	}

	// 5. HotSwitch with matching exit succeeds (200) and moves traffic to proxy-2.
	probeIP.Store("203.0.113.20")
	probeCC.Store("US")
	resp, raw = doJSON(http.MethodPost, "/v1/profiles/env-live/switch", model.SwitchRequest{
		Mode:            "direct_node",
		ExpectedIP:      "203.0.113.20",
		ExpectedCountry: "US",
		PrimaryOutbound: map[string]any{"type": "http", "server": h2, "server_port": p2},
	})
	if resp.StatusCode != http.StatusOK {
		t.Fatalf("expected 200 for valid HotSwitch, got %d: %s", resp.StatusCode, string(raw))
	}
	before2 := hits2.Load()
	checkResp, err = proxyClient.Get(probeSrv.URL)
	if err != nil {
		t.Fatalf("new route via proxy-2 failed: %v", err)
	}
	_ = checkResp.Body.Close()
	if hits2.Load() != before2+1 {
		t.Fatalf("expected request to route via proxy-2")
	}

	// 6. Trip circuit, attempt ResetCircuit while country drifted (422 stays open), then restore.
	resp, _ = doJSON(http.MethodPost, "/v1/profiles/env-live/trip", model.TripRequest{Reason: "drift"})
	if resp.StatusCode != http.StatusOK {
		t.Fatalf("trip failed: %d", resp.StatusCode)
	}
	probeCC.Store("JP")
	resp, raw = doJSON(http.MethodPost, "/v1/profiles/env-live/reset", nil)
	if resp.StatusCode != http.StatusUnprocessableEntity {
		t.Fatalf("expected 422 on ResetCircuit while drifted, got %d: %s", resp.StatusCode, string(raw))
	}
	summary, _, _, _, ok := srv.router.Get("env-live")
	if !ok || summary.CircuitState != "open" {
		t.Fatalf("circuit must remain open after failed reset, got ok=%v state=%q", ok, summary.CircuitState)
	}

	probeCC.Store("US")
	resp, raw = doJSON(http.MethodPost, "/v1/profiles/env-live/reset", nil)
	if resp.StatusCode != http.StatusOK {
		t.Fatalf("expected 200 on ResetCircuit after fix, got %d: %s", resp.StatusCode, string(raw))
	}

	// 7. Concurrent unbind during slow HotSwitch probe must yield 409 Conflict and not revive profile.
	probeDelayMs.Store(350)
	doneCh := make(chan int, 1)
	go func() {
		swResp, _ := doJSON(http.MethodPost, "/v1/profiles/env-live/switch", model.SwitchRequest{
			Mode:            "direct_node",
			ExpectedIP:      "203.0.113.20",
			ExpectedCountry: "US",
			PrimaryOutbound: map[string]any{"type": "http", "server": h1, "server_port": p1},
		})
		doneCh <- swResp.StatusCode
	}()
	time.Sleep(80 * time.Millisecond)
	unbindResp, _ := doJSON(http.MethodDelete, "/v1/profiles/env-live/unbind", nil)
	if unbindResp.StatusCode != http.StatusOK {
		t.Fatalf("concurrent unbind failed: %d", unbindResp.StatusCode)
	}
	swCode := <-doneCh
	if swCode != http.StatusConflict {
		t.Fatalf("expected 409 Conflict for stale HotSwitch after unbind, got %d", swCode)
	}
	if _, _, _, _, stillExists := srv.router.Get("env-live"); stillExists {
		t.Fatalf("stale HotSwitch must not revive unbound profile")
	}
}
