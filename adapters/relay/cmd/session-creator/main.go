package main

import (
	"context"
	"encoding/json"
	"errors"
	"flag"
	"log/slog"
	"net/url"
	"os"
	"os/signal"
	"strings"
	"syscall"

	"fracture.local/relay/providers/webrtc_signaling/creator"
)

func init() {
	_ = os.Unsetenv("SSLKEYLOGFILE")
}

func redactErrorString(err error, markers ...string) string {
	if err == nil {
		return ""
	}
	var ue *url.Error
	if errors.As(err, &ue) && ue.Err != nil {
		err = ue.Err
	}
	msg := err.Error()
	for _, m := range markers {
		if m != "" {
			msg = strings.ReplaceAll(msg, m, "[REDACTED]")
			msg = strings.ReplaceAll(msg, url.QueryEscape(m), "[REDACTED]")
		}
	}
	return msg
}

func main() {
	cfgPath := flag.String("config", "", "path to creator.json")
	flag.Parse()

	if *cfgPath == "" {
		slog.Error("missing --config")
		os.Exit(2)
	}
	raw, err := os.ReadFile(*cfgPath)
	if err != nil {
		slog.Error("failed to read creator config", "error", redactErrorString(err))
		os.Exit(1)
	}
	var cfg creator.CreatorConfig
	if err := json.Unmarshal(raw, &cfg); err != nil {
		slog.Error("failed to parse creator config")
		os.Exit(1)
	}

	ctx, stop := signal.NotifyContext(context.Background(), os.Interrupt, syscall.SIGTERM)
	defer stop()

	if err := creator.RunCreator(ctx, cfg, slog.Default()); err != nil {
		slog.Error("WebRTC session creator exited with error", "error", redactErrorString(err, cfg.RoomURI, cfg.CookieString))
		os.Exit(1)
	}
}
