package router

import (
	"context"
	"errors"
	"fmt"
	"sync"
	"time"

	box "github.com/sagernet/sing-box"

	"mz-browser-pro/net-gateway/internal/model"
)

var (
	// ErrProfileNotBound indicates no active binding exists for the profile.
	ErrProfileNotBound = errors.New("profile is not bound")
	// ErrStaleOperation indicates the profile state changed while a probe was in flight.
	ErrStaleOperation = errors.New("profile state changed concurrently")
)

// ProfileInstance represents an active per-profile sing-box isolation context.
type ProfileInstance struct {
	ProfileID    string
	ListenHost   string
	ListenPort   int
	Username     string
	Password     string
	Request      model.BindRequest
	CircuitState string // closed | open
	TripReason   string
	ExitProfile  *model.ExitProfile
	UDPSupported bool
	BoundAt      time.Time

	gen    uint64
	box    *box.Box
	cancel context.CancelFunc
}

func (p *ProfileInstance) stopBox() {
	if p.box != nil {
		_ = p.box.Close()
		p.box = nil
	}
	if p.cancel != nil {
		p.cancel()
		p.cancel = nil
	}
}

func (p *ProfileInstance) summary() model.ProfileSummary {
	return model.ProfileSummary{
		ProfileID:    p.ProfileID,
		ListenHost:   p.ListenHost,
		ListenPort:   p.ListenPort,
		Mode:         p.Request.Mode,
		CircuitState: p.CircuitState,
		TripReason:   p.TripReason,
		ExitProfile:  p.ExitProfile,
		UDPSupported: p.UDPSupported,
		BoundAt:      p.BoundAt,
	}
}

// Manager manages concurrent per-profile sing-box instances with zero cross-profile interruption.
type Manager struct {
	mu       sync.RWMutex
	profiles map[string]*ProfileInstance
}

// NewManager creates a new per-profile router manager.
func NewManager() *Manager {
	return &Manager{
		profiles: make(map[string]*ProfileInstance),
	}
}

// Bind creates or replaces an isolated sing-box router for the given profile.
func (m *Manager) Bind(req model.BindRequest, exitProfile *model.ExitProfile, udpSupported bool) (model.BindResponse, error) {
	if req.ProfileID == "" {
		return model.BindResponse{}, errors.New("profile_id is required")
	}
	if req.Mode == "" {
		req.Mode = "direct_node"
	}

	port, err := AllocatePort()
	if err != nil {
		return model.BindResponse{}, err
	}
	user, err := RandomHex(8)
	if err != nil {
		return model.BindResponse{}, err
	}
	pass, err := RandomHex(16)
	if err != nil {
		return model.BindResponse{}, err
	}

	raw, err := BuildBoxConfigJSON(port, user, pass, req)
	if err != nil {
		return model.BindResponse{}, err
	}

	// Stop existing binding for this same profile before starting the new listener.
	m.mu.Lock()
	if prev, ok := m.profiles[req.ProfileID]; ok {
		prev.stopBox()
		delete(m.profiles, req.ProfileID)
	}
	m.mu.Unlock()

	instance, cancel, err := StartBoxFromConfig(raw)
	if err != nil {
		return model.BindResponse{}, err
	}

	rec := &ProfileInstance{
		ProfileID:    req.ProfileID,
		ListenHost:   "127.0.0.1",
		ListenPort:   port,
		Username:     user,
		Password:     pass,
		Request:      req,
		CircuitState: "closed",
		ExitProfile:  exitProfile,
		UDPSupported: udpSupported,
		BoundAt:      time.Now().UTC(),
		gen:          1,
		box:          instance,
		cancel:       cancel,
	}

	m.mu.Lock()
	m.profiles[req.ProfileID] = rec
	m.mu.Unlock()

	return model.BindResponse{
		ProfileID:    rec.ProfileID,
		ListenHost:   rec.ListenHost,
		ListenPort:   rec.ListenPort,
		Username:     rec.Username,
		Password:     rec.Password,
		Scheme:       "socks5",
		Mode:         rec.Request.Mode,
		CircuitState: rec.CircuitState,
		ExitProfile:  rec.ExitProfile,
		UDPSupported: rec.UDPSupported,
	}, nil
}

// MergeSwitchRequest constructs the effective BindRequest that would result from applying sw to cur.
func MergeSwitchRequest(cur model.BindRequest, sw model.SwitchRequest) model.BindRequest {
	nextReq := cur
	if sw.Mode != "" {
		nextReq.Mode = sw.Mode
	}
	nextReq.PrimaryOutbound = sw.PrimaryOutbound
	nextReq.LandingOutbound = sw.LandingOutbound
	if sw.RoutingPolicy != "" {
		nextReq.RoutingPolicy = sw.RoutingPolicy
	}
	if sw.BypassDomains != nil {
		nextReq.BypassDomains = append([]string(nil), sw.BypassDomains...)
	} else if cur.BypassDomains != nil {
		nextReq.BypassDomains = append([]string(nil), cur.BypassDomains...)
	}
	if sw.ExpectedIP != "" {
		nextReq.ExpectedIP = sw.ExpectedIP
	}
	if sw.ExpectedCountry != "" {
		nextReq.ExpectedCountry = sw.ExpectedCountry
	}
	return nextReq
}

// HotSwitch replaces a single bound profile's outbound while preserving its local
// listen port and credentials so sibling profiles experience zero interruption.
func (m *Manager) HotSwitch(profileID string, sw model.SwitchRequest, exitProfile *model.ExitProfile, udpSupported bool) (model.BindResponse, error) {
	return m.hotSwitchInternal(profileID, nil, sw, exitProfile, udpSupported)
}

// HotSwitchIfGen atomically applies sw only if the profile's generation matches expectedGen.
func (m *Manager) HotSwitchIfGen(profileID string, expectedGen uint64, sw model.SwitchRequest, exitProfile *model.ExitProfile, udpSupported bool) (model.BindResponse, error) {
	return m.hotSwitchInternal(profileID, &expectedGen, sw, exitProfile, udpSupported)
}

func (m *Manager) hotSwitchInternal(profileID string, expectedGen *uint64, sw model.SwitchRequest, exitProfile *model.ExitProfile, udpSupported bool) (model.BindResponse, error) {
	m.mu.Lock()
	defer m.mu.Unlock()

	rec, ok := m.profiles[profileID]
	if !ok {
		return model.BindResponse{}, fmt.Errorf("%w: %q", ErrProfileNotBound, profileID)
	}
	if expectedGen != nil && rec.gen != *expectedGen {
		return model.BindResponse{}, fmt.Errorf("%w: generation %d != %d", ErrStaleOperation, rec.gen, *expectedGen)
	}

	nextReq := MergeSwitchRequest(rec.Request, sw)

	raw, err := BuildBoxConfigJSON(rec.ListenPort, rec.Username, rec.Password, nextReq)
	if err != nil {
		return model.BindResponse{}, err
	}

	// Close only this profile's box, then rebind immediately on the same port & credentials.
	rec.stopBox()
	instance, cancel, err := StartBoxFromConfig(raw)
	if err != nil {
		rec.gen++
		rec.CircuitState = "open"
		rec.TripReason = fmt.Sprintf("hot switch failed: %v", err)
		return model.BindResponse{}, err
	}

	rec.gen++
	rec.Request = nextReq
	rec.box = instance
	rec.cancel = cancel
	rec.CircuitState = "closed"
	rec.TripReason = ""
	if exitProfile != nil {
		rec.ExitProfile = exitProfile
	}
	rec.UDPSupported = udpSupported

	return model.BindResponse{
		ProfileID:    rec.ProfileID,
		ListenHost:   rec.ListenHost,
		ListenPort:   rec.ListenPort,
		Username:     rec.Username,
		Password:     rec.Password,
		Scheme:       "socks5",
		Mode:         rec.Request.Mode,
		CircuitState: rec.CircuitState,
		ExitProfile:  rec.ExitProfile,
		UDPSupported: rec.UDPSupported,
	}, nil
}

// TripCircuit enforces Fail-Closed by immediately tearing down the profile's
// local proxy listener so no traffic can leak or continue on a drifted exit.
func (m *Manager) TripCircuit(profileID, reason string) error {
	m.mu.Lock()
	defer m.mu.Unlock()

	rec, ok := m.profiles[profileID]
	if !ok {
		return fmt.Errorf("%w: %q", ErrProfileNotBound, profileID)
	}
	rec.gen++
	rec.stopBox()
	rec.CircuitState = "open"
	rec.TripReason = reason
	return nil
}

// ResetCircuit restores a tripped profile's sing-box listener on the same port and credentials.
func (m *Manager) ResetCircuit(profileID string) (model.BindResponse, error) {
	return m.resetCircuitInternal(profileID, nil, nil, nil)
}

// ResetCircuitIfGen restores a tripped profile's listener only if generation matches expectedGen.
func (m *Manager) ResetCircuitIfGen(profileID string, expectedGen uint64, exitProfile *model.ExitProfile, udpSupported bool) (model.BindResponse, error) {
	return m.resetCircuitInternal(profileID, &expectedGen, exitProfile, &udpSupported)
}

func (m *Manager) resetCircuitInternal(profileID string, expectedGen *uint64, exitProfile *model.ExitProfile, udpSupported *bool) (model.BindResponse, error) {
	m.mu.Lock()
	defer m.mu.Unlock()

	rec, ok := m.profiles[profileID]
	if !ok {
		return model.BindResponse{}, fmt.Errorf("%w: %q", ErrProfileNotBound, profileID)
	}
	if expectedGen != nil && rec.gen != *expectedGen {
		return model.BindResponse{}, fmt.Errorf("%w: generation %d != %d", ErrStaleOperation, rec.gen, *expectedGen)
	}
	raw, err := BuildBoxConfigJSON(rec.ListenPort, rec.Username, rec.Password, rec.Request)
	if err != nil {
		return model.BindResponse{}, err
	}
	rec.stopBox()
	instance, cancel, err := StartBoxFromConfig(raw)
	if err != nil {
		rec.gen++
		rec.CircuitState = "open"
		rec.TripReason = fmt.Sprintf("reset failed: %v", err)
		return model.BindResponse{}, err
	}
	rec.gen++
	rec.box = instance
	rec.cancel = cancel
	rec.CircuitState = "closed"
	rec.TripReason = ""
	if exitProfile != nil {
		rec.ExitProfile = exitProfile
	}
	if udpSupported != nil {
		rec.UDPSupported = *udpSupported
	}

	return model.BindResponse{
		ProfileID:    rec.ProfileID,
		ListenHost:   rec.ListenHost,
		ListenPort:   rec.ListenPort,
		Username:     rec.Username,
		Password:     rec.Password,
		Scheme:       "socks5",
		Mode:         rec.Request.Mode,
		CircuitState: rec.CircuitState,
		ExitProfile:  rec.ExitProfile,
		UDPSupported: rec.UDPSupported,
	}, nil
}

// Unbind closes and removes a profile's isolated router.
func (m *Manager) Unbind(profileID string) bool {
	m.mu.Lock()
	defer m.mu.Unlock()

	rec, ok := m.profiles[profileID]
	if !ok {
		return false
	}
	rec.gen++
	rec.stopBox()
	delete(m.profiles, profileID)
	return true
}

// Get returns a snapshot of a bound profile's configuration & state.
func (m *Manager) Get(profileID string) (model.ProfileSummary, string, string, model.BindRequest, bool) {
	summary, user, pass, req, _, ok := m.GetWithGen(profileID)
	return summary, user, pass, req, ok
}

// GetWithGen returns a snapshot of a bound profile's configuration, state, and mutation generation.
func (m *Manager) GetWithGen(profileID string) (model.ProfileSummary, string, string, model.BindRequest, uint64, bool) {
	m.mu.RLock()
	defer m.mu.RUnlock()

	rec, ok := m.profiles[profileID]
	if !ok {
		return model.ProfileSummary{}, "", "", model.BindRequest{}, 0, false
	}
	return rec.summary(), rec.Username, rec.Password, rec.Request, rec.gen, true
}

// List returns summaries of all currently bound profiles.
func (m *Manager) List() []model.ProfileSummary {
	m.mu.RLock()
	defer m.mu.RUnlock()

	out := make([]model.ProfileSummary, 0, len(m.profiles))
	for _, rec := range m.profiles {
		out = append(out, rec.summary())
	}
	return out
}

// Count returns the number of active profile bindings.
func (m *Manager) Count() int {
	m.mu.RLock()
	defer m.mu.RUnlock()
	return len(m.profiles)
}

// SetProbeMetadata updates cached exit profile and UDP support on a bound profile.
func (m *Manager) SetProbeMetadata(profileID string, exitProfile *model.ExitProfile, udpSupported bool) {
	m.mu.Lock()
	defer m.mu.Unlock()
	if rec, ok := m.profiles[profileID]; ok {
		rec.ExitProfile = exitProfile
		rec.UDPSupported = udpSupported
	}
}

// CloseAll gracefully closes every bound profile router.
func (m *Manager) CloseAll() {
	m.mu.Lock()
	defer m.mu.Unlock()

	for id, rec := range m.profiles {
		rec.stopBox()
		delete(m.profiles, id)
	}
}
