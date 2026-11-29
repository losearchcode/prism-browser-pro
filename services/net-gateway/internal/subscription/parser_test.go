package subscription

import (
	"encoding/base64"
	"strings"
	"testing"

	"mz-browser-pro/net-gateway/internal/model"
)

func TestParseUserInfoHeader(t *testing.T) {
	info := ParseUserInfoHeader("upload=1024; download=2048; total=1048576; expire=1893456000")
	if info == nil {
		t.Fatal("expected non-nil userinfo")
	}
	if info.Upload != 1024 || info.Download != 2048 || info.Total != 1048576 || info.Expire != 1893456000 {
		t.Fatalf("unexpected userinfo: %+v", info)
	}
}

func TestParseURIProtocolsAndRenameUIDStability(t *testing.T) {
	vmessJSON := `{"v":"2","ps":"HK-01","add":"hk.example.com","port":"443","id":"11111111-1111-1111-1111-111111111111","aid":"0","scy":"auto","net":"ws","path":"/ws","tls":"tls","sni":"hk.example.com"}`
	vmessURI := "vmess://" + base64.StdEncoding.EncodeToString([]byte(vmessJSON))

	lines := strings.Join([]string{
		"vless://22222222-2222-2222-2222-222222222222@us.example.com:443?security=reality&pbk=pub123&sid=abcd&fp=chrome&sni=www.microsoft.com&flow=xtls-rprx-vision#US-Node-A",
		vmessURI,
		"trojan://pass123@jp.example.com:443?sni=jp.example.com#JP-01",
		"ss://" + base64.StdEncoding.EncodeToString([]byte("aes-256-gcm:secret")) + "@sg.example.com:8388#SG-01",
		"hysteria2://hypass@uk.example.com:8443?sni=uk.example.com#UK-HY2",
		"tuic://33333333-3333-3333-3333-333333333333:tuicpass@de.example.com:443?congestion_control=bbr#DE-TUIC",
		"socks5://u:p@127.0.0.1:1080#LocalSocks",
		"http://u:p@127.0.0.1:8080#LocalHTTP",
		"wireguard://privkey123@wg.example.com:51820?publickey=pubkey123&address=10.0.0.2/32#WG-01",
	}, "\n")

	encoded := base64.StdEncoding.EncodeToString([]byte(lines))
	resp, err := ParseContent(encoded)
	if err != nil {
		t.Fatalf("ParseContent failed: %v", err)
	}
	if resp.Format != "base64-uri" {
		t.Fatalf("expected base64-uri, got %s", resp.Format)
	}
	if len(resp.Nodes) != 9 {
		t.Fatalf("expected 9 nodes, got %d (warnings: %v)", len(resp.Nodes), resp.Warnings)
	}

	// Renaming node must keep identical NodeUID
	renamedURI := "vless://22222222-2222-2222-2222-222222222222@us.example.com:443?security=reality&pbk=pub123&sid=abcd&fp=chrome&sni=www.microsoft.com&flow=xtls-rprx-vision#Renamed-US-Node"
	respRenamed, err := ParseContent(renamedURI)
	if err != nil {
		t.Fatalf("ParseContent renamed failed: %v", err)
	}
	if resp.Nodes[0].NodeUID != respRenamed.Nodes[0].NodeUID {
		t.Fatalf("NodeUID changed after rename: %s vs %s", resp.Nodes[0].NodeUID, respRenamed.Nodes[0].NodeUID)
	}
}

func TestParseClashYAMLAndSingboxJSON(t *testing.T) {
	clashYAML := `
proxies:
  - name: "TW-Node"
    type: vless
    server: tw.example.com
    port: 443
    uuid: 44444444-4444-4444-4444-444444444444
    tls: true
    servername: tw.example.com
    network: ws
    ws-opts:
      path: /vless
`
	r1, err := ParseContent(clashYAML)
	if err != nil || r1.Format != "clash-yaml" || len(r1.Nodes) != 1 {
		t.Fatalf("clash yaml parse failed: %+v err=%v", r1, err)
	}

	sbJSON := `{"outbounds":[{"type":"socks","tag":"S1","server":"127.0.0.1","server_port":1080},{"type":"direct","tag":"direct"}]}`
	r2, err := ParseContent(sbJSON)
	if err != nil || r2.Format != "sing-box-json" || len(r2.Nodes) != 1 {
		t.Fatalf("sing-box json parse failed: %+v err=%v", r2, err)
	}
}

func TestDiffNodesPreservesOrphanedBoundNodes(t *testing.T) {
	nBound := model.ProxyNode{NodeUID: "uid-bound", Name: "Bound", Protocol: "socks", Server: "1.1.1.1", Port: 1080, Status: "active", Outbound: map[string]any{"type": "socks"}}
	nDrop := model.ProxyNode{NodeUID: "uid-unbound", Name: "Unbound", Protocol: "http", Server: "2.2.2.2", Port: 8080, Status: "active", Outbound: map[string]any{"type": "http"}}
	nNew := model.ProxyNode{NodeUID: "uid-new", Name: "New", Protocol: "trojan", Server: "3.3.3.3", Port: 443, Status: "active", Outbound: map[string]any{"type": "trojan"}}

	diff := DiffNodes([]model.ProxyNode{nBound, nDrop}, []string{"uid-bound"}, []model.ProxyNode{nNew})
	if len(diff.Added) != 1 || diff.Added[0].NodeUID != "uid-new" {
		t.Fatalf("unexpected Added: %+v", diff.Added)
	}
	if len(diff.Removed) != 1 || diff.Removed[0].NodeUID != "uid-unbound" {
		t.Fatalf("unexpected Removed: %+v", diff.Removed)
	}
	if len(diff.Orphaned) != 1 || diff.Orphaned[0].NodeUID != "uid-bound" || diff.Orphaned[0].Status != "orphaned" {
		t.Fatalf("unexpected Orphaned: %+v", diff.Orphaned)
	}
	if len(diff.Merged) != 2 {
		t.Fatalf("expected 2 merged nodes, got %d", len(diff.Merged))
	}
}
