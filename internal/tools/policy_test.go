package tools

import (
	"path/filepath"
	"testing"
)

func TestInsideDirAndSensitivePath(t *testing.T) {
	root := t.TempDir()
	if !InsideDir(root, "src/main.go") {
		t.Fatal("expected relative file inside root")
	}
	if !InsideDir(root, filepath.Join(root, "a", "b.txt")) {
		t.Fatal("expected nested file inside root")
	}
	if InsideDir(root, "../outside.txt") {
		t.Fatal("expected ../ escape to be rejected")
	}
	if InsideDir(root, filepath.Join(root, "..", "outside.txt")) {
		t.Fatal("expected resolved escape to be rejected")
	}

	home := t.TempDir()
	if !SensitivePath(home, filepath.Join(home, ".ssh", "id_ed25519")) {
		t.Fatal("expected ~/.ssh to be sensitive")
	}
	if !SensitivePath(home, filepath.Join(home, ".aws", "credentials")) {
		t.Fatal("expected ~/.aws to be sensitive")
	}
	if SensitivePath(home, filepath.Join(home, "projects", "app", "main.go")) {
		t.Fatal("expected normal project file not to be sensitive")
	}
}

// TestWindowsPathSpellingsThatEvadeTheGate pins names Windows opens as
// another path than the one the gate compares. It is a pure check, so it runs
// everywhere.
func TestWindowsPathSpellingsThatEvadeTheGate(t *testing.T) {
	for _, p := range []string{
		`\\?\C:\Users\u\.ssh\id_rsa`, `\\.\C:\Users\u\x`, `\\evil\share\x`, `//evil/share`,
		`C:\Users\u\.ssh.\id_rsa`, `C:\Users\u\.ssh \id_rsa`, `C:\Users\u\.ssh::$INDEX_ALLOCATION\id_rsa`,
		`C:\a\id_rsa:stream`, `C:rel`, `\rooted`,
	} {
		if !oddWindowsPath(p) {
			t.Errorf("%s passes", p)
		}
	}
	for _, p := range []string{`C:\Users\u\proj\main.go`, `C:\a\.env`, `C:\`, `D:/x/y`} {
		if oddWindowsPath(p) {
			t.Errorf("%s is refused", p)
		}
	}
}
