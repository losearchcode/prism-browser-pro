package main

import (
	"context"
	"encoding/json"
	"flag"
	"fmt"
	"net"
	"net/http"
	"os"
	"os/signal"
	"syscall"
	"time"

	"mz-browser-pro/net-gateway/internal/api"
	"mz-browser-pro/net-gateway/internal/guard"
	"mz-browser-pro/net-gateway/internal/router"
)

func main() {
	listenAddr := flag.String("listen", "127.0.0.1:0", "local TCP address to bind")
	tokenEnv := flag.String("token-env", "MZ_GATEWAY_TOKEN", "environment variable holding the bearer token")
	flag.Parse()

	token := os.Getenv(*tokenEnv)
	if token == "" {
		var err error
		token, err = router.RandomHex(32)
		if err != nil {
			fmt.Fprintf(os.Stderr, "failed generating session token: %v\n", err)
			os.Exit(1)
		}
	}

	ln, err := net.Listen("tcp", *listenAddr)
	if err != nil {
		fmt.Fprintf(os.Stderr, "failed listening on %s: %v\n", *listenAddr, err)
		os.Exit(1)
	}
	tcpAddr := ln.Addr().(*net.TCPAddr)

	rm := router.NewManager()
	hub := guard.NewEventHub()
	antiDrift := guard.NewAntiDriftGuard(rm, hub)
	srv := api.NewServer(token, rm, antiDrift, hub)

	httpServer := &http.Server{
		Handler:           srv.Handler(),
		ReadHeaderTimeout: 10 * time.Second,
	}

	readyPayload, _ := json.Marshal(map[string]any{
		"status": "ready",
		"listen": ln.Addr().String(),
		"port":   tcpAddr.Port,
		"pid":    os.Getpid(),
	})
	fmt.Println(string(readyPayload))
	_ = os.Stdout.Sync()

	errCh := make(chan error, 1)
	go func() {
		errCh <- httpServer.Serve(ln)
	}()

	sigCh := make(chan os.Signal, 1)
	signal.Notify(sigCh, os.Interrupt, syscall.SIGTERM)

	select {
	case <-sigCh:
	case serveErr := <-errCh:
		if serveErr != nil && serveErr != http.ErrServerClosed {
			fmt.Fprintf(os.Stderr, "gateway http server error: %v\n", serveErr)
		}
	}

	ctx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
	defer cancel()
	_ = httpServer.Shutdown(ctx)
	antiDrift.StopAll()
	srv.Close()
	rm.CloseAll()
}
