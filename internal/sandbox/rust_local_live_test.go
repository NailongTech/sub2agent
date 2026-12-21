//go:build linux && live

package sandbox

import (
	"context"
	"encoding/json"
	"fmt"
	"io"
	"net/http"
	"net/http/httptest"
	"os"
	"os/exec"
	"path/filepath"
	"regexp"
	"slices"
	"strings"
	"testing"
	"time"

	"github.com/creack/pty"
)

// TestRustLocalAdapters runs the installed agents against scripted model
// replies. The test binary and the Rust client share a private loopback
// network, an empty home and no vendor account. Set SUB2AGENT_RUST_CLIENT
// to the absolute path of the built Rust client, with the agents on PATH.
func TestRustLocalAdapters(t *testing.T) {
	self, err := os.Executable()
	if err != nil {
		t.Fatal(err)
	}
	if agent := os.Getenv("SUB_TEST_ADAPTER"); agent != "" {
		if self != "/test" || (agent != "codex" && agent != "claude" && agent != "handoff") {
			t.Fatal("expected the isolated test child")
		}
		exerciseRustAdapter(t, agent)
		return
	}
	client := os.Getenv("SUB2AGENT_RUST_CLIENT")
	if client == "" {
		t.Skip("set SUB2AGENT_RUST_CLIENT to the built Rust executable")
	}
	if !filepath.IsAbs(client) {
		t.Fatal("SUB2AGENT_RUST_CLIENT must be absolute")
	}
	if err := ProbeBwrap(""); err != nil {
		t.Skip(err)
	}
	for _, agent := range []string{"codex", "claude", "handoff"} {
		t.Run(agent, func(t *testing.T) {
			args := append(bwrapBaseArgs(), "--ro-bind", self, "/test", "--ro-bind", client, "/tools/sub", "--chdir", "/tmp")
			programs := []string{"node"}
			if agent != "claude" {
				programs = append(programs, "codex")
			}
			if agent != "codex" {
				programs = append(programs, "claude", "claude-agent-acp")
			}
			for _, program := range programs {
				path, err := exec.LookPath(program)
				if err != nil {
					t.Skip(err)
				}
				path, err = filepath.EvalSymlinks(path)
				if err != nil {
					t.Fatal(err)
				}
				// npm launchers need their sibling modules and native binaries.
				if base, rel, ok := strings.Cut(path, "/node_modules/"); ok {
					dir := "/packages/" + program + "/node_modules"
					root, mount := base+"/node_modules", dir
					if strings.HasPrefix(rel, "@openai/codex/") {
						// The global CLI installation contains the native package.
						root, mount = root+"/@openai/codex", dir+"/@openai/codex"
					}
					args = append(args, "--ro-bind", root, mount,
						"--symlink", filepath.Join(dir, rel), "/tools/"+program)
				} else {
					args = append(args, "--ro-bind", path, "/tools/"+program)
				}
			}
			args = append(args, "--", "/test", "-test.run=^TestRustLocalAdapters$", "-test.v")
			ctx, cancel := context.WithTimeout(context.Background(), 90*time.Second)
			defer cancel()
			cmd := exec.CommandContext(ctx, "bwrap", args...)
			cmd.Env = []string{"PATH=/tools:/usr/bin:/bin", "HOME=/tmp", "SUB_TEST_ADAPTER=" + agent}
			if out, err := cmd.CombinedOutput(); err != nil {
				t.Fatalf("isolated %s: %v\n%s", agent, err, out)
			} else {
				t.Logf("%s", out)
			}
		})
	}
}

func exerciseRustAdapter(t *testing.T, agent string) {
	codex, claude := &responsesMock{}, &messagesMock{}
	if agent == "handoff" {
		codex.first = []map[string]any{{
			"type": "message", "role": "assistant", "id": "msg_codex",
			"content": []any{map[string]any{"type": "output_text", "text": "reply-from-codex", "annotations": []any{}}},
		}}
	}
	mux := http.NewServeMux()
	mux.Handle("/v1/responses", codex)
	mux.Handle("/", claude)
	server := httptest.NewServer(mux)
	t.Cleanup(server.Close)
	home, project := t.TempDir(), t.TempDir()
	env := []string{
		"PATH=/tools:/usr/bin:/bin", "HOME=" + home, "XDG_RUNTIME_DIR=/tmp",
		"NO_PROXY=127.0.0.1,localhost", "TERM=xterm-256color", "CODEX_HOME=" + home,
		"MOCK_KEY=dummy-key", "ANTHROPIC_API_KEY=dummy-key", "ANTHROPIC_BASE_URL=" + server.URL,
		"CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1",
	}
	if agent != "claude" {
		cfg := fmt.Sprintf(`model_provider = "mock"
[model_providers.mock]
name = "mock"
base_url = "%s/v1"
wire_api = "responses"
env_key = "MOCK_KEY"
`, server.URL)
		if err := os.WriteFile(filepath.Join(home, "config.toml"), []byte(cfg), 0600); err != nil {
			t.Fatal(err)
		}
	}
	run := func(args ...string) []byte {
		cmd := exec.Command("/tools/sub", args...)
		cmd.Dir, cmd.Env = project, env
		out, err := cmd.CombinedOutput()
		if err != nil {
			log, _ := os.ReadFile(filepath.Join(home, ".config", "sub2agent", "host", "host.log"))
			t.Fatalf("sub %v: %v\n%.1024s\n%.2048s", args, err, out, log)
		}
		return out
	}
	if agent == "handoff" {
		checkAdapterHandoff(t, project, env, run)
		rows := string(run("sessions"))
		run("host", "stop")
		if strings.Count(rows, "local:claude") != 2 || strings.Count(rows, "local:codex") != 1 {
			t.Fatalf("original sessions not retained: %s", rows)
		}
		if !slices.ContainsFunc(codex.snapshot(), func(body string) bool {
			return strings.Contains(body, "Original request · fixture-start") &&
				strings.Contains(body, "Assistant · done") && strings.Contains(body, "fixture-middle")
		}) {
			t.Fatal("Codex did not receive the confirmed Claude notes")
		}
		if !slices.ContainsFunc(claude.snapshot(), func(body string) bool {
			return strings.Contains(body, "Original request · fixture-middle") &&
				strings.Contains(body, "Assistant · reply-from-codex") &&
				strings.Contains(body, "fixture-end") && !strings.Contains(body, "fixture-start")
		}) {
			t.Fatal("Claude did not receive only the confirmed Codex notes")
		}
		return
	}
	var id string
	for _, prompt := range []string{"fixture-one", "fixture-two", "fixture-three"} {
		if prompt == "fixture-three" {
			// First rejoin a live Host. Then force a new process to restore
			// the native history from disk using the same product session ID.
			run("host", "stop")
		}
		args := []string{"--agent", "local:" + agent, "--output-format", "json", "-p", prompt}
		if id != "" {
			args = append(args, "-r", id)
		}
		out := run(args...)
		var response struct {
			Session string `json:"session_id"`
			Result  string `json:"result"`
		}
		if err := json.Unmarshal(out, &response); err != nil || response.Result != "done" || response.Session == "" || id != "" && id != response.Session {
			t.Fatalf("turn %s: %s", prompt, out)
		}
		id = response.Session
	}
	run("host", "stop")
	bodies := codex.snapshot()
	if agent == "claude" {
		bodies = claude.snapshot()
	}
	if !slices.ContainsFunc(bodies, func(body string) bool {
		return strings.Contains(body, "fixture-one") && strings.Contains(body, "fixture-two") && strings.Contains(body, "fixture-three")
	}) {
		t.Fatalf("no restored history in %d model requests", len(bodies))
	}
}

func (m *messagesMock) snapshot() []string {
	m.mu.Lock()
	defer m.mu.Unlock()
	return slices.Clone(m.bodies)
}

// Drive the actual TUI, then verify the prompts at both model endpoints.
func checkAdapterHandoff(t *testing.T, project string, env []string, run func(...string) []byte) {
	ctx, cancel := context.WithTimeout(context.Background(), 70*time.Second)
	defer cancel()
	cmd := exec.CommandContext(ctx, "/tools/sub", "--agent", "local:claude")
	cmd.Dir, cmd.Env = project, env
	term, err := pty.StartWithSize(cmd, &pty.Winsize{Cols: 120, Rows: 36})
	if err != nil {
		t.Fatal(err)
	}
	defer term.Close()
	exited := make(chan error, 1)
	go func() { exited <- cmd.Wait() }()
	frames := make(chan string, 128)
	go func() {
		defer close(frames)
		b := make([]byte, 32768)
		for {
			n, err := term.Read(b)
			if n > 0 {
				select {
				case frames <- string(b[:n]):
				case <-ctx.Done():
					return
				}
			}
			if err != nil {
				return
			}
		}
	}()
	ansi := regexp.MustCompile(`\x1b\[[0-9;?]*[ -/]*[@-~]|\x1b\][^\x07]*\x07`)
	send := func(keys string) {
		t.Helper()
		if _, err := io.WriteString(term, keys); err != nil {
			t.Fatal(err)
		}
	}
	var pending string
	see := func(want string) {
		t.Helper()
		timeout := time.After(12 * time.Second)
		for {
			if _, rest, ok := strings.Cut(ansi.ReplaceAllString(pending, ""), want); ok {
				pending = rest
				return
			}
			select {
			case frame, ok := <-frames:
				if !ok {
					t.Fatalf("terminal closed before %q, saw %q", want, ansi.ReplaceAllString(pending, ""))
				}
				pending += frame
			case <-timeout:
				t.Fatalf("missing %q, saw %q", want, ansi.ReplaceAllString(pending, ""))
			}
		}
	}
	// A text chunk can precede turn/completed. Wait for the actual Host
	// before attempting handoff or exit. Neither operation should queue.
	idle := func() {
		t.Helper()
		deadline := time.Now().Add(10 * time.Second)
		for {
			rows := string(run("sessions"))
			if strings.Contains(rows, "\tidle\t") && !strings.Contains(rows, "\trunning\t") {
				return
			}
			if time.Now().After(deadline) {
				t.Fatalf("sessions still busy: %s", rows)
			}
			time.Sleep(25 * time.Millisecond)
		}
	}
	see("Claude Code")
	send("fixture-start\r")
	see("done")
	for _, step := range []struct{ name, prompt, reply string }{
		{"Codex", "fixture-middle", "reply-from-codex"},
		{"Claude Code", "fixture-end", "done"},
	} {
		idle()
		send("/handoff\r")
		see("Hand off to")
		send("\r")
		see("Ctrl+Y confirm")
		send("\x19")
		see("Switching to " + step.name)
		send(step.prompt + "\r")
		see(step.reply)
	}
	idle()
	send("/exit\r")
	select {
	case err := <-exited:
		if err != nil {
			t.Fatal(err)
		}
	case <-ctx.Done():
		t.Fatal("TUI did not exit")
	}
}
