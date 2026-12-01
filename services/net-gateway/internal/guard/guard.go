package guard

import (
	"context"
	"fmt"
	"strings"
	"sync"
	"time"

	"mz-browser-pro/net-gateway/internal/model"
	"mz-browser-pro/net-gateway/internal/probe"
	"mz-browser-pro/net-gateway/internal/router"
)

// EventHub broadcasts real-time gateway events to SSE subscribers.
type EventHub struct {
	mu          sync.RWMutex
	subscribers map[chan model.GatewayEvent]struct{}
}

// NewEventHub initializes a broadcast hub for gateway events.
func NewEventHub() *EventHub {
	return &EventHub{
		subscribers: make(map[chan model.GatewayEvent]struct{}),
	}
}

// Subscribe registers a buffered event channel and returns an unsubscribe cleanup function.
func (h *EventHub) Subscribe() (<-chan model.GatewayEvent, func()) {
	ch := make(chan model.GatewayEvent, 64)
	h.mu.Lock()
	h.subscribers[ch] = struct{}{}
	h.mu.Unlock()

	return ch, func() {
		h.mu.Lock()
		if _, ok := h.subscribers[ch]; ok {
			delete(h.subscribers, ch)
			close(ch)
		}
		h.mu.Unlock()
	}
}

// Publish emits an event to all connected subscribers without blocking slow consumers.
func (h *EventHub) Publish(ev model.GatewayEvent) {
	if ev.Timestamp.IsZero() {
		ev.Timestamp = time.Now().UTC()
	}
	h.mu.RLock()
	defer h.mu.RUnlock()
	for ch := range h.subscribers {
		select {
		case ch <- ev:
		default:
		}
	}
}

// AntiDriftGuard monitors bound profiles through their own proxy tunnels and trips
// the Fail-Closed circuit breaker if exit IP or country drifts.
type AntiDriftGuard struct {
	mu      sync.Mutex
	watches map[string]context.CancelFunc
	router  *router.Manager
	hub     *EventHub
}

// NewAntiDriftGuard creates a guard coordinated with a router manager and event hub.
func NewAntiDriftGuard(rm *router.Manager, hub *EventHub) *AntiDriftGuard {
	return &AntiDriftGuard{
		watches: make(map[string]context.CancelFunc),
		router:  rm,
		hub:     hub,
	}
}

// Watch starts or replaces background exit-IP monitoring for a bound profile.
func (g *AntiDriftGuard) Watch(profileID string, req model.BindRequest, initialExit *model.ExitProfile) {
	g.StopWatch(profileID)

	if !req.BlockOnIPChange && !req.BlockOnCountryChange {
		return
	}
	if req.DriftIntervalSec <= 0 {
		return
	}

	expectedIP := strings.TrimSpace(req.ExpectedIP)
	expectedCountry := strings.ToUpper(strings.TrimSpace(req.ExpectedCountry))
	if expectedIP == "" && initialExit != nil {
		expectedIP = strings.TrimSpace(initialExit.IP)
	}
	if expectedCountry == "" && initialExit != nil {
		expectedCountry = strings.ToUpper(strings.TrimSpace(initialExit.CountryCode))
	}
	if expectedIP == "" && expectedCountry == "" {
		return
	}

	ctx, cancel := context.WithCancel(context.Background())
	g.mu.Lock()
	g.watches[profileID] = cancel
	g.mu.Unlock()

	interval := time.Duration(req.DriftIntervalSec) * time.Second
	go g.runLoop(ctx, profileID, interval, req.ProbeURL, expectedIP, expectedCountry, req.BlockOnIPChange, req.BlockOnCountryChange)
}

// StopWatch cancels any running drift monitor for the given profile.
func (g *AntiDriftGuard) StopWatch(profileID string) {
	g.mu.Lock()
	cancel, ok := g.watches[profileID]
	if ok {
		delete(g.watches, profileID)
	}
	g.mu.Unlock()
	if ok && cancel != nil {
		cancel()
	}
}

// StopAll cancels all background drift monitors.
func (g *AntiDriftGuard) StopAll() {
	g.mu.Lock()
	cancels := make([]context.CancelFunc, 0, len(g.watches))
	for id, cancel := range g.watches {
		cancels = append(cancels, cancel)
		delete(g.watches, id)
	}
	g.mu.Unlock()
	for _, cancel := range cancels {
		if cancel != nil {
			cancel()
		}
	}
}

// CheckExitConstraints enforces strictFail-Closed exit IP and country validation,
// treating missing fields as validation failures whenever the corresponding check is enabled.
func CheckExitConstraints(expectedIP, expectedCountry string, blockOnIP, blockOnCountry bool, exit *model.ExitProfile) error {
	if blockOnIP {
		actualIP := ""
		if exit != nil {
			actualIP = strings.TrimSpace(exit.IP)
		}
		if actualIP == "" {
			return fmt.Errorf("fail-closed: probe response missing required exit ip")
		}
		if exp := strings.TrimSpace(expectedIP); exp != "" && !strings.EqualFold(actualIP, exp) {
			return fmt.Errorf("fail-closed: exit ip drifted (%s != %s)", actualIP, exp)
		}
	}
	if blockOnCountry {
		actualCC := ""
		if exit != nil {
			actualCC = strings.TrimSpace(exit.CountryCode)
		}
		if actualCC == "" {
			return fmt.Errorf("fail-closed: probe response missing required exit country_code")
		}
		if exp := strings.TrimSpace(expectedCountry); exp != "" && !strings.EqualFold(actualCC, exp) {
			return fmt.Errorf("fail-closed: exit country drifted (%s != %s)", actualCC, exp)
		}
	}
	return nil
}

// ValidateExitConstraints validates an exit probe against BindRequest constraints.
func ValidateExitConstraints(req model.BindRequest, exit *model.ExitProfile) error {
	return CheckExitConstraints(req.ExpectedIP, req.ExpectedCountry, req.BlockOnIPChange, req.BlockOnCountryChange, exit)
}

func (g *AntiDriftGuard) runLoop(
	ctx context.Context,
	profileID string,
	interval time.Duration,
	probeURL string,
	expectedIP string,
	expectedCountry string,
	blockOnIP bool,
	blockOnCountry bool,
) {
	ticker := time.NewTicker(interval)
	defer ticker.Stop()

	consecutiveFailures := 0
	for {
		select {
		case <-ctx.Done():
			return
		case <-ticker.C:
			summary, user, pass, _, ok := g.router.Get(profileID)
			if !ok || summary.CircuitState == "open" {
				return
			}

			exit, _, err := probe.ProbeThroughLocalProxy(
				ctx,
				summary.ListenHost,
				summary.ListenPort,
				user,
				pass,
				probeURL,
				8*time.Second,
			)
			if err != nil {
				if ctx.Err() != nil {
					return
				}
				consecutiveFailures++
				if consecutiveFailures >= 2 {
					reason := fmt.Sprintf("proxy unreachable during guard probe: %v", err)
					_ = g.router.TripCircuit(profileID, reason)
					g.hub.Publish(model.GatewayEvent{
						Type:      "proxy_down",
						ProfileID: profileID,
						Details: map[string]any{
							"error": reason,
						},
					})
					g.hub.Publish(model.GatewayEvent{
						Type:      "circuit_opened",
						ProfileID: profileID,
						Details: map[string]any{
							"reason": reason,
						},
					})
					return
				}
				continue
			}

			consecutiveFailures = 0
			if err := CheckExitConstraints(expectedIP, expectedCountry, blockOnIP, blockOnCountry, exit); err != nil {
				actualIP, actualCountry := "", ""
				if exit != nil {
					actualIP = strings.TrimSpace(exit.IP)
					actualCountry = strings.TrimSpace(exit.CountryCode)
				}
				reason := fmt.Sprintf("exit drifted: expected (%s / %s), observed (%s / %s): %v",
					expectedIP, expectedCountry, actualIP, actualCountry, err)
				_ = g.router.TripCircuit(profileID, reason)
				g.hub.Publish(model.GatewayEvent{
					Type:      "ip_drifted",
					ProfileID: profileID,
					Details: map[string]any{
						"expected_ip":      expectedIP,
						"observed_ip":      actualIP,
						"expected_country": expectedCountry,
						"observed_country": actualCountry,
						"reason":           reason,
					},
				})
				g.hub.Publish(model.GatewayEvent{
					Type:      "circuit_opened",
					ProfileID: profileID,
					Details: map[string]any{
						"reason": reason,
					},
				})
				return
			}
		}
	}
}
