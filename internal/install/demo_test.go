package install

import (
	"os"
	"os/exec"
	"path/filepath"
	"runtime"
	"strings"
	"testing"
)

// Run the real script against a throwaway checkout with no connection to
// Docker, a server or a user account. Only the test commands are on PATH.
func TestTryLiveUsesCurrentAccountColumnsAndNoRemovedFlagOrTokenInArgv(t *testing.T) {
	testDemo(t, true)
}

func TestTryLiveFreshCheckoutDoesNotRequireIgnoredServerConfig(t *testing.T) {
	testDemo(t, false)
}

func testDemo(t *testing.T, withConfig bool) {
	t.Helper()
	if runtime.GOOS != "linux" {
		t.Skip("try-live is a Linux server demo")
	}
	root := t.TempDir()
	bin := filepath.Join(root, "bin")
	for _, name := range []string{"bin", "scripts", ".claude"} {
		if err := os.Mkdir(filepath.Join(root, name), 0o700); err != nil {
			t.Fatal(err)
		}
	}
	for _, name := range []string{"awk", "bash", "cat", "chmod", "date", "dirname", "mkdir", "sed"} {
		real, err := exec.LookPath(name)
		if err != nil {
			t.Skipf("%s unavailable", name)
		}
		if err := os.Symlink(real, filepath.Join(bin, name)); err != nil {
			t.Fatal(err)
		}
	}
	write := func(name, body string) {
		t.Helper()
		if err := os.WriteFile(filepath.Join(root, name), []byte(body), 0o700); err != nil {
			t.Fatal(err)
		}
	}
	demo, err := os.ReadFile("../../scripts/try-live.sh")
	if err != nil {
		t.Fatal(err)
	}
	write("scripts/try-live.sh", string(demo))
	if withConfig {
		write("config.toml", "idle_hibernate = \"8m\"\n")
	}
	write("bin/sub", "#!/bin/sh\nexit 1\n")
	write("bin/curl", "#!/bin/sh\nexit 0\n")
	write("bin/sub2agentd", `#!/bin/sh
echo "$*" >> "$HOME/server.log"
case "$1 $2" in
  "user create") echo "  sub_k_demo_fixture" ;;
  "account ls") echo "id claude demo-account local active 1 100 false -" ;;
  "account add") exit 0 ;;
  *) exit 1 ;;
esac
`)
	write("bin/docker", `#!/bin/sh
echo "$*" >> "$HOME/docker.log"
if [ "$1" = "exec" ] && [ "$2" = "-it" ]; then
  test "$SUB2AGENT_TOKEN" = sub_k_demo_fixture && echo "token in environment" >> "$HOME/docker.log"
fi
exit 0
`)
	cmd := exec.Command(filepath.Join(bin, "bash"), "scripts/try-live.sh")
	cmd.Dir = root
	cmd.Env = []string{"PATH=" + bin, "HOME=" + root, "STATE_DIR=" + root}
	out, err := cmd.CombinedOutput()
	if err != nil {
		t.Fatalf("try-live: %v\n%s", err, out)
	}
	if !withConfig {
		demoCfg, err := os.ReadFile(filepath.Join(root, "server-live.toml"))
		if err != nil || !strings.Contains(string(demoCfg), root) || !strings.Contains(string(demoCfg), "127.0.0.1:8443") {
			t.Fatalf("fresh demo must use a private data directory and loopback: %s, %v", demoCfg, err)
		}
	}
	server, _ := os.ReadFile(filepath.Join(root, "server.log"))
	if strings.Contains(string(server), "account add") {
		t.Errorf("script did not recognize an existing account: %s", server)
	}
	args, _ := os.ReadFile(filepath.Join(root, "docker.log"))
	log := string(args)
	for _, forbidden := range []string{"--yolo", "--token", "sub_k_demo_fixture"} {
		if strings.Contains(log+string(out), forbidden) {
			t.Errorf("unwanted %s in Docker arguments or console", forbidden)
		}
	}
	if !strings.Contains(log, "token in environment") || !strings.Contains(log, "-e SUB2AGENT_TOKEN ") || !strings.Contains(log, " sub claude ") {
		t.Errorf("Docker did not receive the PTY command and token environment")
	}
}
