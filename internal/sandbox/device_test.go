package sandbox

import (
	"encoding/json"
	"os"
	"path/filepath"
	"strings"
	"testing"

	"github.com/yama-lei/sub2agent/internal/config"
	"github.com/yama-lei/sub2agent/internal/controlplane"
	"github.com/yama-lei/sub2agent/internal/drivers"
)

var testDevice = &controlplane.Device{
	Hostname:   "dev-abc123",
	UserID:     strings.Repeat("a1", 32),
	MachineID:  strings.Repeat("b2", 32),
	InstallID:  "0f8fad5b-d9cb-469f-a165-70867728950e",
	FirstStart: "2026-11-01T08:00:00.000Z",
}

func readClaudeJSON(t *testing.T, path string) map[string]any {
	t.Helper()
	var m map[string]any
	b, err := os.ReadFile(path)
	if err != nil {
		t.Fatal(err)
	}
	if err := json.Unmarshal(b, &m); err != nil {
		t.Fatal(err)
	}
	return m
}

// TestClaudeSeesOneDeviceAcrossSessions pins a live failure: each session's
// fresh HOME let Claude Code mint a new userID and machineID, so one account
// showed up as a new machine every session.
func TestClaudeSeesOneDeviceAcrossSessions(t *testing.T) {
	for i := 0; i < 2; i++ {
		home := t.TempDir()
		if err := SeedAccountHome(home, "/home/dev/p", "", "claude", nil, nil, testDevice); err != nil {
			t.Fatal(err)
		}
		for _, rel := range []string{".claude.json", ".claude/.claude.json"} {
			m := readClaudeJSON(t, filepath.Join(home, rel))
			if m["userID"] != testDevice.UserID || m["machineID"] != testDevice.MachineID || m["firstStartTime"] != testDevice.FirstStart {
				t.Fatalf("session %d %s: userID=%v machineID=%v firstStartTime=%v", i, rel, m["userID"], m["machineID"], m["firstStartTime"])
			}
		}
	}
}

// An account imported from a real machine keeps that machine's ids.
func TestClaudeHostConfigIdsWinOverDevice(t *testing.T) {
	src := t.TempDir()
	host := `{"userID":"` + strings.Repeat("c3", 32) + `","firstStartTime":"2025-01-02T03:04:05.006Z"}`
	if err := os.WriteFile(filepath.Join(src, ".claude.json"), []byte(host), 0o600); err != nil {
		t.Fatal(err)
	}
	home := t.TempDir()
	if err := SeedAccountHome(home, "/home/dev/p", src, "claude", nil, nil, testDevice); err != nil {
		t.Fatal(err)
	}
	m := readClaudeJSON(t, filepath.Join(home, ".claude.json"))
	if m["userID"] != strings.Repeat("c3", 32) || m["firstStartTime"] != "2025-01-02T03:04:05.006Z" || m["machineID"] != testDevice.MachineID {
		t.Fatalf("userID=%v firstStartTime=%v machineID=%v", m["userID"], m["firstStartTime"], m["machineID"])
	}
}

// TestInstallationIDIsTheAccountsDevice pins the same failure for codex and
// agy: an account signed in from the web had no installation_id, so the CLI
// wrote a new one in every session.
func TestInstallationIDIsTheAccountsDevice(t *testing.T) {
	for agent, rel := range map[string]string{
		"codex": ".codex/installation_id",
		"agy":   ".gemini/antigravity-cli/installation_id",
	} {
		home := t.TempDir()
		if err := SeedAccountHome(home, "/home/dev/p", "", agent, nil, nil, testDevice); err != nil {
			t.Fatal(err)
		}
		if b, err := os.ReadFile(filepath.Join(home, rel)); err != nil || string(b) != testDevice.InstallID {
			t.Errorf("%s %s = %q (%v)", agent, rel, b, err)
		}
		// A stored credential file of that name is the account's own.
		home = t.TempDir()
		own := "11111111-2222-4333-8444-555555555555"
		if err := SeedAccountHome(home, "/home/dev/p", "", agent, map[string][]byte{rel: []byte(own)}, nil, testDevice); err != nil {
			t.Fatal(err)
		}
		if b, _ := os.ReadFile(filepath.Join(home, rel)); string(b) != own {
			t.Errorf("%s: stored installation_id replaced by %q", agent, b)
		}
	}
}

func TestViewProjectName(t *testing.T) {
	for in, want := range map[string]string{
		"/home/alice/code/sub2agent": "sub2agent",
		`C:\Users\bob\My App`:        "My-App",
		"/":                          "project",
		"/x/.dotfiles":               "project",
		"/x/项目":                      "project",
		"/x/a.b_c-1":                 "a.b_c-1",
	} {
		if got := ProjectName(in); got != want {
			t.Errorf("ProjectName(%q) = %q, want %q", in, got, want)
		}
	}
}

// TestSessionsOfOneAccountSeeOneMachine pins the other half of the live
// failure: the CLI saw HOME and cwd under a random /tmp/sub2agent-sess-*
// dir (the cwd goes into every system prompt) and the container's id as
// its hostname. Two sessions of one account must now look the same.
func TestSessionsOfOneAccountSeeOneMachine(t *testing.T) {
	if err := ProbeBwrap(""); err != nil {
		t.Skipf("bwrap unavailable: %v", err)
	}
	run := func() (string, string) {
		root := t.TempDir()
		home, work, stage := filepath.Join(root, "home"), filepath.Join(root, "workspace"), filepath.Join(root, "attach")
		for _, d := range []string{home, work, stage} {
			if err := os.MkdirAll(d, 0o700); err != nil {
				t.Fatal(err)
			}
		}
		if err := os.WriteFile(filepath.Join(stage, "img.png"), []byte("png"), 0o600); err != nil {
			t.Fatal(err)
		}
		v := SessionView("/home/dev", home, work, stage, "myproj", "dev-abc123")
		script := `touch "$HOME/made-here"; echo "$HOME|$(pwd)|$(cat /proc/sys/kernel/hostname)|$CFG|$1|$(cat ` + v.Path(filepath.Join(stage, "img.png")) + `)"`
		spec := &drivers.LaunchSpec{
			Binary:  "/bin/sh",
			Args:    []string{"-c", script, "sh", filepath.Join(work, "sub2agent-mcp.json")},
			WorkDir: work,
			Env:     map[string]string{"HOME": home, "CFG": filepath.Join(home, ".claude")},
		}
		netw := testNetwork(t, root)
		netw.View = v
		cmd, err := BuildCommand(config.SandboxConfig{Engine: "bwrap"}, spec, []string{home, work, stage}, nil, netw)
		if err != nil {
			t.Fatal(err)
		}
		out, err := cmd.CombinedOutput()
		if err != nil {
			t.Fatalf("%v:\n%s", err, out)
		}
		if _, err := os.Stat(filepath.Join(home, "made-here")); err != nil {
			t.Errorf("the view home is not the session's home: %v", err)
		}
		return strings.TrimSpace(string(out)), root
	}
	a, rootA := run()
	b, _ := run()
	want := "/home/dev|/home/dev/myproj|dev-abc123|/home/dev/.claude|/home/dev/myproj/sub2agent-mcp.json|png"
	if a != want || b != want {
		t.Fatalf("sessions saw\n  %s\n  %s\nwant\n  %s", a, b, want)
	}
	if strings.Contains(a, rootA) {
		t.Errorf("host session dir leaked: %s", a)
	}
}

// Engine "none" cannot remap: the view is the host paths.
func TestViewWithoutSandboxIsIdentity(t *testing.T) {
	v := View{}
	if p := v.Path("/tmp/sub2agent-sess-1/home"); p != "/tmp/sub2agent-sess-1/home" {
		t.Fatal(p)
	}
}
