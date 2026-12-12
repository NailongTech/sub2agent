// Package host is the Local Host (dev-docs/spec.md §13): one long-running
// process per OS user and client config that terminates ACP for every
// local client, starts local agents as the user, and keeps the session
// index of each workspace.
package host

import (
	"fmt"
	"os"
	"path/filepath"
)

// Workspace returns the identity of a launch directory (spec §13.3): the
// cleaned absolute path as spelled, symlinks and case kept, so parent,
// child and worktree directories stay apart. The real path is checked
// separately: a missing, unreadable or non-directory root is refused.
func Workspace(dir string) (string, error) {
	if dir == "" || !filepath.IsAbs(dir) {
		return "", fmt.Errorf("cwd %q must be an absolute path", dir)
	}
	id := filepath.Clean(dir)
	real, err := filepath.EvalSymlinks(id)
	if err != nil {
		return "", fmt.Errorf("cwd %s: %w", id, err)
	}
	st, err := os.Stat(real)
	if err != nil {
		return "", fmt.Errorf("cwd %s: %w", id, err)
	}
	if !st.IsDir() {
		return "", fmt.Errorf("cwd %s is not a directory", id)
	}
	f, err := os.Open(real)
	if err != nil {
		return "", fmt.Errorf("cwd %s: %w", id, err)
	}
	f.Close()
	return id, nil
}
