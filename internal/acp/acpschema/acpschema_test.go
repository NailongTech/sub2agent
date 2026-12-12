package acpschema

import (
	"encoding/json"
	"os"
	"path/filepath"
	"testing"
)

// TestPinnedFixtures checks every wire fixture against the pinned schema:
// valid ones must pass, invalid ones must fail (so the validator is not
// silently accepting everything).
func TestPinnedFixtures(t *testing.T) {
	if Pin() != "6cfd016aa671d049c7ae35a0354f09b68168050c" {
		t.Fatalf("pin changed to %s: review schema diffs and fixtures (spec §13.5)", Pin())
	}
	for _, v := range []int{1, 2} {
		s, err := Load(v)
		if err != nil {
			t.Fatal(err)
		}
		paths, _ := filepath.Glob(filepath.Join("testdata", "v"+string(rune('0'+v)), "*.json"))
		if len(paths) == 0 {
			t.Fatalf("no v%d fixtures", v)
		}
		for _, p := range paths {
			raw, err := os.ReadFile(p)
			if err != nil {
				t.Fatal(err)
			}
			var f struct {
				Def     string          `json:"def"`
				Valid   bool            `json:"valid"`
				Message json.RawMessage `json:"message"`
			}
			if err := json.Unmarshal(raw, &f); err != nil {
				t.Fatalf("%s: %v", p, err)
			}
			err = s.Validate(f.Def, f.Message)
			if f.Valid && err != nil {
				t.Errorf("%s: %v", p, err)
			}
			if !f.Valid && err == nil {
				t.Errorf("%s: invalid fixture passed validation", p)
			}
		}
	}
}

// TestMetaMethods pins the method tables §13.5 relies on.
func TestMetaMethods(t *testing.T) {
	v1, _ := Load(1)
	v2, _ := Load(2)
	for _, m := range []string{"initialize", "authenticate", "session/new", "session/load", "session/list", "session/resume", "session/close", "session/prompt", "session/cancel"} {
		if !v1.Meta.HasAgentMethod(m) {
			t.Errorf("v1 lacks agent method %s", m)
		}
	}
	for _, m := range []string{"initialize", "auth/login", "auth/logout", "session/new", "session/resume", "session/close", "session/prompt"} {
		if !v2.Meta.HasAgentMethod(m) {
			t.Errorf("v2 lacks agent method %s", m)
		}
	}
	if v2.Meta.HasAgentMethod("authenticate") || v2.Meta.HasAgentMethod("session/load") {
		t.Error("v2 is expected to drop authenticate and session/load")
	}
}
