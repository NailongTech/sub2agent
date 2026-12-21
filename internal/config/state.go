package config

import (
	"crypto/sha256"
	"encoding/hex"
	"errors"
	"path/filepath"
	"slices"
	"unicode/utf8"
)

const profileDir = ".sub2agent-state"

// ClientStateDir is the parent of the Host and TUI folders, shared with
// sub_wire::config::client_state_dir in Rust. Only the standard filename
// owns the old unsuffixed state. It lacks the provenance needed to safely
// assign records to a custom config.
func ClientStateDir(abs string) (string, error) {
	if !filepath.IsAbs(abs) || !utf8.ValidString(abs) || filepath.Dir(abs) == abs {
		return "", errors.New("expected an absolute UTF-8 client configuration path")
	}
	dir, name := filepath.Dir(abs), filepath.Base(abs)
	if name == "config.toml" {
		return dir, nil
	}
	digest := sha256.Sum256([]byte(name))
	return filepath.Join(dir, profileDir, hex.EncodeToString(digest[:8])), nil
}

// ProtectClientState adds runtime-only denials. The parent may itself be a
// project, so reserve just the private paths, including sibling state.
func (p PolicyConfig) ProtectClientState(path string) (PolicyConfig, error) {
	if path == "" {
		return p, nil
	}
	abs, err := filepath.Abs(path)
	if err != nil {
		return p, err
	}
	if _, err := ClientStateDir(abs); err != nil {
		return p, err
	}
	dir := filepath.Dir(abs)
	p.DenyPaths = append(slices.Clone(p.DenyPaths), abs,
		filepath.Join(dir, "config.toml"),
		filepath.Join(dir, profileDir),
		filepath.Join(dir, "host", "sessions.json"),
		filepath.Join(dir, "host", "host.log"),
		filepath.Join(dir, "tui", "history.jsonl"),
		filepath.Join(dir, "tui", "ui.json"),
	)
	return p, nil
}
