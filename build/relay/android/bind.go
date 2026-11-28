// Package androidbind holds blank imports pinning both libXray and fracture relay/mobile
// into a single unified Go module graph for gomobile bind.
package androidbind

import (
	_ "fracture.local/relay/mobile"
	_ "github.com/xtls/libxray"
	_ "golang.org/x/mobile/bind"
)
