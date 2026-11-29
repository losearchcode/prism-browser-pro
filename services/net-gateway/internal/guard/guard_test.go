package guard

import (
	"io"
	"net"
	"net/http"
	"net/http/httptest"
	"net/url"
	"strconv"
	"sync/atomic"
	"testing"
	"time"

	"mz-browser-pro/net-gateway/internal/model"
	"mz-browser-pro/net-gateway/internal/router"
)

func TestAntiDriftGuardTripsCircuitOnIPChange(t *testing.T) {
	var currentIP atomic.Value
	currentIP.Store("198.51.100.10")

	geo := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		w.Header().Set("Content-Type", "application/json")
		ip := currentIP.Load().(string)
		_, _ = w.Write([]byte(`{"ip":"` + ip + `","country_code":"US"}`))
	}))
	defer geo.Close()

	proxy := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.Method == http.MethodConnect {
			tc, err := net.DialTimeout("tcp", r.Host, 2*time.Second)
			if err != nil {
				http.Error(w, err.Error(), http.StatusBadGateway)
				return
			}
			hj := w.(http.Hijacker)
			cc, _, _ := hj.Hijack()
			_, _ = cc.Write([]byte("HTTP/1.1 200 Connection Established\r\n\r\n"))
			go func() { defer tc.Close(); defer cc.Close(); _, _ = io.Copy(tc, cc) }()
			go func() { defer tc.Close(); defer cc.Close(); _, _ = io.Copy(cc, tc) }()
			return
		}
		req, _ := http.NewRequestWithContext(r.Context(), r.Method, r.RequestURI, r.Body)
		resp, err := (&http.Client{Transport: &http.Transport{Proxy: nil}}).Do(req)
		if err != nil {
			http.Error(w, err.Error(), http.StatusBadGateway)
			return
		}
		defer resp.Body.Close()
		w.WriteHeader(resp.StatusCode)
		_, _ = io.Copy(w, resp.Body)
	}))
	defer proxy.Close()

	pu, _ := url.Parse(proxy.URL)
	pport, _ := strconv.Atoi(pu.Port())

	rm := router.NewManager()
	defer rm.CloseAll()
	hub := NewEventHub()
	g := NewAntiDriftGuard(rm, hub)
	defer g.StopAll()

	ch, unsub := hub.Subscribe()
	defer unsub()

	req := model.BindRequest{
		ProfileID:        "prof-drift",
		Mode:             "direct_node",
		DisableRemoteDNS: true,
		BlockOnIPChange:  true,
		ExpectedIP:       "198.51.100.10",
		ExpectedCountry:  "US",
		ProbeURL:         geo.URL,
		DriftIntervalSec: 1,
		PrimaryOutbound: map[string]any{
			"type":        "http",
			"server":      pu.Hostname(),
			"server_port": pport,
		},
	}

	if _, err := rm.Bind(req, &model.ExitProfile{IP: "198.51.100.10", CountryCode: "US"}, false); err != nil {
		t.Fatalf("Bind failed: %v", err)
	}
	g.Watch("prof-drift", req, nil)

	// Simulate mid-session upstream IP change
	currentIP.Store("198.51.100.99")

	deadline := time.After(5 * time.Second)
	sawDrift := false
	sawCircuit := false
	for !sawDrift || !sawCircuit {
		select {
		case ev := <-ch:
			if ev.Type == "ip_drifted" && ev.ProfileID == "prof-drift" {
				sawDrift = true
			}
			if ev.Type == "circuit_opened" && ev.ProfileID == "prof-drift" {
				sawCircuit = true
			}
		case <-deadline:
			t.Fatalf("timed out waiting for drift events (sawDrift=%v sawCircuit=%v)", sawDrift, sawCircuit)
		}
	}

	summary, _, _, _, ok := rm.Get("prof-drift")
	if !ok || summary.CircuitState != "open" {
		t.Fatalf("expected circuit_state=open, got %+v ok=%v", summary, ok)
	}
}
