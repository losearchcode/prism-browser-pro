package model

import "time"

// ProxyNode represents a normalized proxy node in the gateway pool.
type ProxyNode struct {
	NodeUID         string         `json:"node_uid"`
	SubscriptionID  string         `json:"subscription_id,omitempty"`
	Name            string         `json:"name"`
	Protocol        string         `json:"protocol"`
	Server          string         `json:"server"`
	Port            int            `json:"port"`
	Outbound        map[string]any `json:"outbound"`
	Status          string         `json:"status"` // active | orphaned | disabled
	LatencyMS       *int64         `json:"latency_ms,omitempty"`
	ExitIP          string         `json:"exit_ip,omitempty"`
	ExitCountry     string         `json:"exit_country,omitempty"`
	ExitCountryCode string         `json:"exit_country_code,omitempty"`
	ExitCity        string         `json:"exit_city,omitempty"`
	ExitTimezone    string         `json:"exit_timezone,omitempty"`
	ExitLat         *float64       `json:"exit_lat,omitempty"`
	ExitLon         *float64       `json:"exit_lon,omitempty"`
	ExitASN         string         `json:"exit_asn,omitempty"`
	ExitISP         string         `json:"exit_isp,omitempty"`
	IPType          string         `json:"ip_type,omitempty"`
	UDPSupported    bool           `json:"udp_supported"`
}

// SubscriptionUserInfo holds parsed Subscription-Userinfo header quotas.
type SubscriptionUserInfo struct {
	Upload   int64 `json:"upload"`
	Download int64 `json:"download"`
	Total    int64 `json:"total"`
	Expire   int64 `json:"expire"`
}

// ParseSubscriptionRequest parses either raw content or fetches a remote URL.
type ParseSubscriptionRequest struct {
	RawContent       string         `json:"raw_content,omitempty"`
	URL              string         `json:"url,omitempty"`
	FetchViaOutbound map[string]any `json:"fetch_via_outbound,omitempty"`
	UserAgent        string         `json:"user_agent,omitempty"`
}

// ParseSubscriptionResponse returns normalized nodes and subscription metadata.
type ParseSubscriptionResponse struct {
	Format   string                `json:"format"`
	Nodes    []ProxyNode           `json:"nodes"`
	UserInfo *SubscriptionUserInfo `json:"user_info,omitempty"`
	Warnings []string              `json:"warnings,omitempty"`
}

// DiffRequest compares existing pool nodes against a newly parsed list.
type DiffRequest struct {
	ExistingNodes []ProxyNode `json:"existing_nodes"`
	BoundNodeUIDs []string    `json:"bound_node_uids"`
	IncomingNodes []ProxyNode `json:"incoming_nodes"`
}

// DiffResult describes the 3-way diff preserving bound orphaned nodes.
type DiffResult struct {
	Added    []ProxyNode `json:"added"`
	Updated  []ProxyNode `json:"updated"`
	Removed  []ProxyNode `json:"removed"`
	Orphaned []ProxyNode `json:"orphaned"`
	Merged   []ProxyNode `json:"merged"`
}

// ProbeRequest triggers concurrent health and exit IP checks for a node batch.
type ProbeRequest struct {
	Nodes       []ProxyNode `json:"nodes"`
	ProbeURL    string      `json:"probe_url,omitempty"`
	TimeoutMS   int         `json:"timeout_ms,omitempty"`
	Concurrency int         `json:"concurrency,omitempty"`
}

// ExitProfile captures real exit IP geolocation and network characteristics.
type ExitProfile struct {
	IP          string   `json:"ip"`
	Country     string   `json:"country,omitempty"`
	CountryCode string   `json:"country_code,omitempty"`
	City        string   `json:"city,omitempty"`
	Timezone    string   `json:"timezone,omitempty"`
	Lat         *float64 `json:"lat,omitempty"`
	Lon         *float64 `json:"lon,omitempty"`
	ASN         string   `json:"asn,omitempty"`
	ISP         string   `json:"isp,omitempty"`
	IPType      string   `json:"ip_type,omitempty"`
}

// ProbeResult holds the probe outcome for one node.
type ProbeResult struct {
	NodeUID      string       `json:"node_uid"`
	Success      bool         `json:"success"`
	Error        string       `json:"error,omitempty"`
	LatencyMS    int64        `json:"latency_ms"`
	ExitProfile  *ExitProfile `json:"exit_profile,omitempty"`
	UDPSupported bool         `json:"udp_supported"`
}

// BindRequest registers or replaces a per-profile isolated proxy router.
type BindRequest struct {
	ProfileID            string         `json:"profile_id"`
	Mode                 string         `json:"mode"` // direct_node | chain | custom_proxy
	PrimaryOutbound      map[string]any `json:"primary_outbound"`
	LandingOutbound      map[string]any `json:"landing_outbound,omitempty"`
	RoutingPolicy        string         `json:"routing_policy,omitempty"` // strict_global | bypass_cn | custom_bypass
	BypassDomains        []string       `json:"bypass_domains,omitempty"`
	BlockOnIPChange      bool           `json:"block_on_ip_change"`
	BlockOnCountryChange bool           `json:"block_on_country_change"`
	ExpectedIP           string         `json:"expected_ip,omitempty"`
	ExpectedCountry      string         `json:"expected_country,omitempty"`
	ProbeURL             string         `json:"probe_url,omitempty"`
	DriftIntervalSec     int            `json:"drift_interval_sec,omitempty"`
	SkipInitialProbe     bool           `json:"skip_initial_probe,omitempty"`
	DisableRemoteDNS     bool           `json:"disable_remote_dns,omitempty"`
}

// BindResponse returns the dedicated local proxy endpoint and exit probe result.
type BindResponse struct {
	ProfileID    string       `json:"profile_id"`
	ListenHost   string       `json:"listen_host"`
	ListenPort   int          `json:"listen_port"`
	Username     string       `json:"username"`
	Password     string       `json:"password"`
	Scheme       string       `json:"scheme"`
	Mode         string       `json:"mode"`
	CircuitState string       `json:"circuit_state"` // closed | open
	ExitProfile  *ExitProfile `json:"exit_profile,omitempty"`
	UDPSupported bool         `json:"udp_supported"`
}

// SwitchRequest hot-swaps a running profile's outbound without disturbing other profiles.
type SwitchRequest struct {
	Mode             string         `json:"mode"`
	PrimaryOutbound  map[string]any `json:"primary_outbound"`
	LandingOutbound  map[string]any `json:"landing_outbound,omitempty"`
	RoutingPolicy    string         `json:"routing_policy,omitempty"`
	BypassDomains    []string       `json:"bypass_domains,omitempty"`
	ExpectedIP       string         `json:"expected_ip,omitempty"`
	ExpectedCountry  string         `json:"expected_country,omitempty"`
	SkipInitialProbe bool           `json:"skip_initial_probe,omitempty"`
}

// TripRequest manually opens a profile's Fail-Closed circuit breaker.
type TripRequest struct {
	Reason string `json:"reason,omitempty"`
}

// ProfileSummary describes a currently bound profile in the gateway.
type ProfileSummary struct {
	ProfileID    string       `json:"profile_id"`
	ListenHost   string       `json:"listen_host"`
	ListenPort   int          `json:"listen_port"`
	Mode         string       `json:"mode"`
	CircuitState string       `json:"circuit_state"`
	TripReason   string       `json:"trip_reason,omitempty"`
	ExitProfile  *ExitProfile `json:"exit_profile,omitempty"`
	UDPSupported bool         `json:"udp_supported"`
	BoundAt      time.Time    `json:"bound_at"`
}

// GatewayEvent is pushed over /v1/events/stream (SSE).
type GatewayEvent struct {
	Type      string         `json:"type"`
	ProfileID string         `json:"profile_id,omitempty"`
	Timestamp time.Time      `json:"timestamp"`
	Details   map[string]any `json:"details,omitempty"`
}
