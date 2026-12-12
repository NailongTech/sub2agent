package acp

import (
	"testing"

	"github.com/yama-lei/sub2agent/internal/acp/acpschema"
)

// TestAllowlistsNameRealMethods: every method the client lets through from
// the agent is a client method of ACP v1 at the pinned revision, so a typo
// or an upstream rename cannot silently drop or admit traffic.
func TestAllowlistsNameRealMethods(t *testing.T) {
	s, err := acpschema.Load(1)
	if err != nil {
		t.Fatal(err)
	}
	for m := range agentRequests {
		if !s.Meta.HasClientMethod(m) {
			t.Errorf("agentRequests: %s is not a v1 client method", m)
		}
	}
	for m := range agentNotifications {
		if !s.Meta.HasClientMethod(m) {
			t.Errorf("agentNotifications: %s is not a v1 client method", m)
		}
	}
}
