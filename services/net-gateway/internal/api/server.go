package api

import (
	"context"
	"crypto/subtle"
	"encoding/json"
	"errors"
	"fmt"
	"net/http"
	"net/url"
	"strings"
	"time"

	"mz-browser-pro/net-gateway/internal/guard"
	"mz-browser-pro/net-gateway/internal/model"
	"mz-browser-pro/net-gateway/internal/probe"
	"mz-browser-pro/net-gateway/internal/router"
	"mz-browser-pro/net-gateway/internal/subscription"
)

// Server exposes the authenticated local Gateway RPC and SSE stream.
type Server struct {
	token        string
	startedAt    time.Time
	router       *router.Manager
	clientRouter *router.Manager
	guard        *guard.AntiDriftGuard
	hub          *guard.EventHub
	mux          *http.ServeMux
}

// NewServer constructs the Gateway HTTP server.
func NewServer(token string, rm *router.Manager, g *guard.AntiDriftGuard, hub *guard.EventHub) *Server {
	s := &Server{
		token:        token,
		startedAt:    time.Now().UTC(),
		router:       rm,
		clientRouter: router.NewManager(),
		guard:        g,
		hub:          hub,
		mux:          http.NewServeMux(),
	}
	s.registerRoutes()
	return s
}

func (s *Server) Handler() http.Handler {
	return s.authMiddleware(s.mux)
}

func (s *Server) Close() {
	s.clientRouter.CloseAll()
}

func (s *Server) registerRoutes() {
	s.mux.HandleFunc("GET /v1/health", s.handleHealth)
	s.mux.HandleFunc("POST /v1/subscriptions/parse", s.handleParseSubscription)
	s.mux.HandleFunc("POST /v1/subscriptions/diff", s.handleDiffSubscription)
	s.mux.HandleFunc("POST /v1/nodes/probe", s.handleProbeNodes)
	s.mux.HandleFunc("POST /v1/client-proxy", s.handleBindClientProxy)
	s.mux.HandleFunc("DELETE /v1/client-proxy", s.handleUnbindClientProxy)
	s.mux.HandleFunc("GET /v1/profiles", s.handleListProfiles)
	s.mux.HandleFunc("POST /v1/profiles/{profile_id}/bind", s.handleBindProfile)
	s.mux.HandleFunc("POST /v1/profiles/{profile_id}/switch", s.handleSwitchProfile)
	s.mux.HandleFunc("DELETE /v1/profiles/{profile_id}/unbind", s.handleUnbindProfile)
	s.mux.HandleFunc("POST /v1/profiles/{profile_id}/trip", s.handleTripProfile)
	s.mux.HandleFunc("POST /v1/profiles/{profile_id}/reset", s.handleResetProfile)
	s.mux.HandleFunc("GET /v1/events/stream", s.handleEventsStream)
}

func (s *Server) handleBindClientProxy(w http.ResponseWriter, r *http.Request) {
	var req struct {
		Outbound map[string]any `json:"outbound"`
	}
	if err := decodeJSON(r, &req); err != nil {
		writeJSONError(w, http.StatusBadRequest, err.Error())
		return
	}
	bound, err := s.clientRouter.Bind(model.BindRequest{
		ProfileID:       "client",
		Mode:            "direct_node",
		PrimaryOutbound: req.Outbound,
		RoutingPolicy:   "strict_global",
	}, nil, false)
	if err != nil {
		writeJSONError(w, http.StatusBadRequest, err.Error())
		return
	}
	writeJSON(w, http.StatusOK, bound)
}

func (s *Server) handleUnbindClientProxy(w http.ResponseWriter, _ *http.Request) {
	s.clientRouter.Unbind("client")
	writeJSON(w, http.StatusOK, map[string]bool{"ok": true})
}

func (s *Server) authMiddleware(next http.Handler) http.Handler {
	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		auth := r.Header.Get("Authorization")
		const prefix = "Bearer "
		if !strings.HasPrefix(auth, prefix) {
			writeJSONError(w, http.StatusUnauthorized, "missing bearer token")
			return
		}
		provided := strings.TrimPrefix(auth, prefix)
		if len(provided) != len(s.token) || subtle.ConstantTimeCompare([]byte(provided), []byte(s.token)) != 1 {
			writeJSONError(w, http.StatusUnauthorized, "invalid bearer token")
			return
		}
		next.ServeHTTP(w, r)
	})
}

func (s *Server) handleHealth(w http.ResponseWriter, r *http.Request) {
	writeJSON(w, http.StatusOK, map[string]any{
		"status":           "ok",
		"version":          "0.1.0",
		"sing_box_version": "1.14.5",
		"active_profiles":  s.router.Count(),
		"uptime_sec":       int64(time.Since(s.startedAt).Seconds()),
	})
}

func (s *Server) handleParseSubscription(w http.ResponseWriter, r *http.Request) {
	var req model.ParseSubscriptionRequest
	if err := decodeJSON(r, &req); err != nil {
		writeJSONError(w, http.StatusBadRequest, err.Error())
		return
	}
	if strings.TrimSpace(req.RawContent) != "" {
		resp, err := subscription.ParseContent(req.RawContent)
		if err != nil {
			writeJSONError(w, http.StatusBadRequest, err.Error())
			return
		}
		writeJSON(w, http.StatusOK, resp)
		return
	}
	if strings.TrimSpace(req.URL) == "" {
		writeJSONError(w, http.StatusBadRequest, "raw_content or url is required")
		return
	}

	var client *http.Client
	if len(req.FetchViaOutbound) > 0 {
		port, user, pass, cleanup, err := router.StartEphemeralNodeBox(req.FetchViaOutbound, false)
		if err != nil {
			writeJSONError(w, http.StatusBadGateway, fmt.Sprintf("start fetch tunnel failed: %v", err))
			return
		}
		defer cleanup()
		client = &http.Client{
			Timeout: 25 * time.Second,
			Transport: &http.Transport{
				Proxy: http.ProxyURL(&url.URL{
					Scheme: "http",
					User:   url.UserPassword(user, pass),
					Host:   fmt.Sprintf("127.0.0.1:%d", port),
				}),
			},
		}
	}

	resp, err := subscription.FetchSubscription(r.Context(), req.URL, req.UserAgent, client)
	if err != nil {
		writeJSONError(w, http.StatusBadGateway, err.Error())
		return
	}
	writeJSON(w, http.StatusOK, resp)
}

func (s *Server) handleDiffSubscription(w http.ResponseWriter, r *http.Request) {
	var req model.DiffRequest
	if err := decodeJSON(r, &req); err != nil {
		writeJSONError(w, http.StatusBadRequest, err.Error())
		return
	}
	res := subscription.DiffNodes(req.ExistingNodes, req.BoundNodeUIDs, req.IncomingNodes)
	writeJSON(w, http.StatusOK, res)
}

func (s *Server) handleProbeNodes(w http.ResponseWriter, r *http.Request) {
	var req model.ProbeRequest
	if err := decodeJSON(r, &req); err != nil {
		writeJSONError(w, http.StatusBadRequest, err.Error())
		return
	}
	results := probe.ProbeNodesConcurrent(r.Context(), req, false)
	writeJSON(w, http.StatusOK, map[string]any{
		"results": results,
	})
}

func (s *Server) handleListProfiles(w http.ResponseWriter, r *http.Request) {
	writeJSON(w, http.StatusOK, map[string]any{
		"profiles": s.router.List(),
	})
}

func (s *Server) handleBindProfile(w http.ResponseWriter, r *http.Request) {
	profileID := strings.TrimSpace(r.PathValue("profile_id"))
	if profileID == "" {
		writeJSONError(w, http.StatusBadRequest, "profile_id is required")
		return
	}
	var req model.BindRequest
	if err := decodeJSON(r, &req); err != nil {
		writeJSONError(w, http.StatusBadRequest, err.Error())
		return
	}
	req.ProfileID = profileID

	s.guard.StopWatch(profileID)
	bound, err := s.router.Bind(req, nil, false)
	if err != nil {
		writeJSONError(w, http.StatusBadRequest, err.Error())
		return
	}

	if !req.SkipInitialProbe {
		exitProfile, _, probeErr := probe.ProbeThroughLocalProxy(
			r.Context(),
			bound.ListenHost,
			bound.ListenPort,
			bound.Username,
			bound.Password,
			req.ProbeURL,
			10*time.Second,
		)
		if probeErr != nil {
			s.router.Unbind(profileID)
			writeJSONError(w, http.StatusUnprocessableEntity, fmt.Sprintf("fail-closed: initial exit probe failed: %v", probeErr))
			return
		}
		if err := guard.ValidateExitConstraints(req, exitProfile); err != nil {
			s.router.Unbind(profileID)
			writeJSONError(w, http.StatusUnprocessableEntity, err.Error())
			return
		}
		udpOK := probe.CheckSOCKS5UDP(r.Context(), bound.ListenHost, bound.ListenPort, bound.Username, bound.Password, 3*time.Second)
		s.router.SetProbeMetadata(profileID, exitProfile, udpOK)
		bound.ExitProfile = exitProfile
		bound.UDPSupported = udpOK
	}

	s.guard.Watch(profileID, req, bound.ExitProfile)
	s.hub.Publish(model.GatewayEvent{
		Type:      "profile_bound",
		ProfileID: profileID,
		Details: map[string]any{
			"mode":        bound.Mode,
			"listen_port": bound.ListenPort,
		},
	})
	writeJSON(w, http.StatusOK, bound)
}

func validateCandidateRoute(ctx context.Context, req model.BindRequest) (*model.ExitProfile, bool, error) {
	port, user, pass, cleanup, err := router.StartEphemeralBindBox(req)
	if err != nil {
		return nil, false, fmt.Errorf("fail-closed: candidate route startup failed: %w", err)
	}
	defer cleanup()

	exitProfile, _, probeErr := probe.ProbeThroughLocalProxy(
		ctx,
		"127.0.0.1",
		port,
		user,
		pass,
		req.ProbeURL,
		10*time.Second,
	)
	if probeErr != nil {
		return nil, false, fmt.Errorf("fail-closed: candidate exit probe failed: %w", probeErr)
	}
	if err := guard.ValidateExitConstraints(req, exitProfile); err != nil {
		return nil, false, err
	}
	udpOK := probe.CheckSOCKS5UDP(ctx, "127.0.0.1", port, user, pass, 3*time.Second)
	return exitProfile, udpOK, nil
}

func (s *Server) handleSwitchProfile(w http.ResponseWriter, r *http.Request) {
	profileID := strings.TrimSpace(r.PathValue("profile_id"))
	var sw model.SwitchRequest
	if err := decodeJSON(r, &sw); err != nil {
		writeJSONError(w, http.StatusBadRequest, err.Error())
		return
	}

	_, _, _, curReq, gen, ok := s.router.GetWithGen(profileID)
	if !ok {
		writeJSONError(w, http.StatusNotFound, fmt.Sprintf("profile %q is not bound", profileID))
		return
	}

	candidateReq := router.MergeSwitchRequest(curReq, sw)
	var exitProfile *model.ExitProfile
	var udpOK bool
	if !sw.SkipInitialProbe {
		var err error
		exitProfile, udpOK, err = validateCandidateRoute(r.Context(), candidateReq)
		if err != nil {
			writeJSONError(w, http.StatusUnprocessableEntity, err.Error())
			return
		}
	}

	bound, err := s.router.HotSwitchIfGen(profileID, gen, sw, exitProfile, udpOK)
	if err != nil {
		if errors.Is(err, router.ErrStaleOperation) || errors.Is(err, router.ErrProfileNotBound) {
			writeJSONError(w, http.StatusConflict, err.Error())
		} else {
			writeJSONError(w, http.StatusBadRequest, err.Error())
		}
		return
	}

	s.guard.StopWatch(profileID)
	if _, _, _, committedReq, _, stillBound := s.router.GetWithGen(profileID); stillBound {
		s.guard.Watch(profileID, committedReq, bound.ExitProfile)
	}
	s.hub.Publish(model.GatewayEvent{
		Type:      "profile_switched",
		ProfileID: profileID,
		Details: map[string]any{
			"mode": bound.Mode,
		},
	})
	writeJSON(w, http.StatusOK, bound)
}

func (s *Server) handleUnbindProfile(w http.ResponseWriter, r *http.Request) {
	profileID := strings.TrimSpace(r.PathValue("profile_id"))
	s.guard.StopWatch(profileID)
	removed := s.router.Unbind(profileID)
	if !removed {
		writeJSONError(w, http.StatusNotFound, fmt.Sprintf("profile %q is not bound", profileID))
		return
	}
	s.hub.Publish(model.GatewayEvent{
		Type:      "profile_unbound",
		ProfileID: profileID,
	})
	writeJSON(w, http.StatusOK, map[string]any{
		"unbound":    true,
		"profile_id": profileID,
	})
}

func (s *Server) handleTripProfile(w http.ResponseWriter, r *http.Request) {
	profileID := strings.TrimSpace(r.PathValue("profile_id"))
	var req model.TripRequest
	_ = decodeJSON(r, &req)
	if strings.TrimSpace(req.Reason) == "" {
		req.Reason = "manual fail-closed circuit trip"
	}
	s.guard.StopWatch(profileID)
	if err := s.router.TripCircuit(profileID, req.Reason); err != nil {
		writeJSONError(w, http.StatusNotFound, err.Error())
		return
	}
	s.hub.Publish(model.GatewayEvent{
		Type:      "circuit_opened",
		ProfileID: profileID,
		Details:   map[string]any{"reason": req.Reason},
	})
	writeJSON(w, http.StatusOK, map[string]any{
		"profile_id":    profileID,
		"circuit_state": "open",
		"reason":        req.Reason,
	})
}

func (s *Server) handleResetProfile(w http.ResponseWriter, r *http.Request) {
	profileID := strings.TrimSpace(r.PathValue("profile_id"))
	_, _, _, curReq, gen, ok := s.router.GetWithGen(profileID)
	if !ok {
		writeJSONError(w, http.StatusNotFound, fmt.Sprintf("profile %q is not bound", profileID))
		return
	}

	var exitProfile *model.ExitProfile
	var udpOK bool
	if !curReq.SkipInitialProbe {
		var err error
		exitProfile, udpOK, err = validateCandidateRoute(r.Context(), curReq)
		if err != nil {
			writeJSONError(w, http.StatusUnprocessableEntity, err.Error())
			return
		}
	}

	bound, err := s.router.ResetCircuitIfGen(profileID, gen, exitProfile, udpOK)
	if err != nil {
		if errors.Is(err, router.ErrStaleOperation) || errors.Is(err, router.ErrProfileNotBound) {
			writeJSONError(w, http.StatusConflict, err.Error())
		} else {
			writeJSONError(w, http.StatusBadRequest, err.Error())
		}
		return
	}
	s.guard.StopWatch(profileID)
	if _, _, _, committedReq, _, stillBound := s.router.GetWithGen(profileID); stillBound {
		s.guard.Watch(profileID, committedReq, bound.ExitProfile)
	}
	s.hub.Publish(model.GatewayEvent{
		Type:      "circuit_reset",
		ProfileID: profileID,
	})
	writeJSON(w, http.StatusOK, bound)
}

func (s *Server) handleEventsStream(w http.ResponseWriter, r *http.Request) {
	flusher, ok := w.(http.Flusher)
	if !ok {
		writeJSONError(w, http.StatusInternalServerError, "streaming unsupported")
		return
	}
	w.Header().Set("Content-Type", "text/event-stream")
	w.Header().Set("Cache-Control", "no-cache")
	w.Header().Set("Connection", "keep-alive")

	ch, unsub := s.hub.Subscribe()
	defer unsub()

	_, _ = w.Write([]byte(": connected\n\n"))
	flusher.Flush()

	heartbeat := time.NewTicker(15 * time.Second)
	defer heartbeat.Stop()

	for {
		select {
		case <-r.Context().Done():
			return
		case <-heartbeat.C:
			_, _ = w.Write([]byte(": ping\n\n"))
			flusher.Flush()
		case ev, open := <-ch:
			if !open {
				return
			}
			payload, err := json.Marshal(ev)
			if err != nil {
				continue
			}
			_, _ = fmt.Fprintf(w, "event: %s\ndata: %s\n\n", ev.Type, string(payload))
			flusher.Flush()
		}
	}
}

func decodeJSON(r *http.Request, dst any) error {
	defer r.Body.Close()
	dec := json.NewDecoder(http.MaxBytesReader(nil, r.Body, 4*1024*1024))
	return dec.Decode(dst)
}

func writeJSON(w http.ResponseWriter, status int, payload any) {
	w.Header().Set("Content-Type", "application/json")
	w.WriteHeader(status)
	_ = json.NewEncoder(w).Encode(payload)
}

func writeJSONError(w http.ResponseWriter, status int, msg string) {
	writeJSON(w, status, map[string]any{
		"error": msg,
	})
}
