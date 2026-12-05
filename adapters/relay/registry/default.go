package registry

import (
	"os"
	"strings"

	"fracture.local/relay/providers/ice_signaling"
	"fracture.local/relay/providers/webrtc_signaling"
)

// Default is the sole composition root wiring built-in bypass provider adapters.
// Operators can disable specific providers at runtime via FRACTURE_DISABLED_PROVIDERS=vk_turn,telemost_sfu.
func Default() *Registry {
	reg := New(
		icesignaling.NewProvider(),
		webrtcsignaling.NewProvider(),
	)
	if raw := strings.TrimSpace(os.Getenv("FRACTURE_DISABLED_PROVIDERS")); raw != "" {
		for _, part := range strings.Split(raw, ",") {
			if id := strings.TrimSpace(part); id != "" {
				reg.SetDisabled(id, true)
			}
		}
	}
	return reg
}
