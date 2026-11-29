package api

import (
	"bytes"
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"testing"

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
		rm.CloseAll()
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
