package probe

import (
	"context"
	"io"
	"net"
	"net/http"
	"net/http/httptest"
	"net/url"
	"strconv"
	"testing"
	"time"

	"mz-browser-pro/net-gateway/internal/model"
)

func TestParseExitProfileJSONFormats(t *testing.T) {
	ipwho := []byte(`{"ip":"1.2.3.4","country":"United States","country_code":"US","city":"Los Angeles","latitude":34.05,"longitude":-118.24,"timezone":{"id":"America/Los_Angeles"},"connection":{"asn":13335,"isp":"Cloudflare"}}`)
	p1, err := ParseExitProfileJSON(ipwho)
	if err != nil {
		t.Fatalf("ParseExitProfileJSON ipwho failed: %v", err)
	}
	if p1.IP != "1.2.3.4" || p1.CountryCode != "US" || p1.Timezone != "America/Los_Angeles" || p1.ASN != "13335" {
		t.Fatalf("unexpected ipwho profile: %+v", p1)
	}

	ipinfo := []byte(`{"ip":"5.6.7.8","country":"JP","city":"Tokyo","timezone":"Asia/Tokyo","loc":"35.6895,139.6917","org":"AS2516 KDDI"}`)
	p2, err := ParseExitProfileJSON(ipinfo)
	if err != nil {
		t.Fatalf("ParseExitProfileJSON ipinfo failed: %v", err)
	}
	if p2.CountryCode != "JP" || p2.Lat == nil || *p2.Lat < 35 {
		t.Fatalf("unexpected ipinfo profile: %+v", p2)
	}
}

func TestProbeNodeThroughEphemeralSingbox(t *testing.T) {
	geo := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		w.Header().Set("Content-Type", "application/json")
		_, _ = w.Write([]byte(`{"ip":"203.0.113.50","country":"Germany","country_code":"DE","city":"Frankfurt","timezone":"Europe/Berlin","lat":50.11,"lon":8.68,"asn":"AS3320","isp":"DTAG","ip_type":"isp"}`))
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

	res := ProbeNode(context.Background(), model.ProxyNode{
		NodeUID: "node-de-1",
		Outbound: map[string]any{
			"type":        "http",
			"server":      pu.Hostname(),
			"server_port": pport,
		},
	}, geo.URL, 5*time.Second, true)

	if !res.Success || res.ExitProfile == nil {
		t.Fatalf("expected ProbeNode success, got err=%s", res.Error)
	}
	if res.ExitProfile.IP != "203.0.113.50" || res.ExitProfile.CountryCode != "DE" {
		t.Fatalf("unexpected exit profile: %+v", res.ExitProfile)
	}
}
