package host

import (
	"encoding/json"
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"sort"
	"sync"
	"time"
)

// indexVersion is the sessions.json format. A file of another version is
// refused rather than rewritten.
const indexVersion = 1

// SessionRecord is one session of the index (spec §13.3). It never holds
// credentials.
type SessionRecord struct {
	ID        string    `json:"id"`
	Workspace string    `json:"workspace"`
	Source    string    `json:"source"`
	Agent     string    `json:"agent"`
	Harness   string    `json:"harness,omitempty"`
	Title     string    `json:"title,omitempty"`
	Created   time.Time `json:"created"`
	Updated   time.Time `json:"updated"`
	// NativeID is the harness's own session id, once the harness gave one.
	NativeID string `json:"nativeId,omitempty"`
	// Outcome is the last confirmed end of a task: an ACP stop reason,
	// "failed", or "interrupted" when the runtime went away mid-task.
	Outcome string `json:"outcome,omitempty"`
}

// Index is the per-config session index, saved whole with an atomic
// rename after every change.
type Index struct {
	path string
	mu   sync.Mutex
	rows map[string]SessionRecord
}

type indexFile struct {
	Version  int             `json:"version"`
	Sessions []SessionRecord `json:"sessions"`
}

// OpenIndex reads path, or starts empty when it does not exist.
func OpenIndex(path string) (*Index, error) {
	x := &Index{path: path, rows: map[string]SessionRecord{}}
	raw, err := os.ReadFile(path)
	if errors.Is(err, os.ErrNotExist) {
		return x, nil
	}
	if err != nil {
		return nil, err
	}
	var f indexFile
	if err := json.Unmarshal(raw, &f); err != nil {
		return nil, fmt.Errorf("session index %s: %w", path, err)
	}
	if f.Version != indexVersion {
		return nil, fmt.Errorf("session index %s: version %d, this sub reads %d", path, f.Version, indexVersion)
	}
	for _, r := range f.Sessions {
		if r.ID == "" || r.Workspace == "" {
			return nil, fmt.Errorf("session index %s: a session without id or workspace", path)
		}
		if _, dup := x.rows[r.ID]; dup {
			return nil, fmt.Errorf("session index %s: session %s appears twice", path, r.ID)
		}
		x.rows[r.ID] = r
	}
	return x, nil
}

// Get returns one session.
func (x *Index) Get(id string) (SessionRecord, bool) {
	x.mu.Lock()
	defer x.mu.Unlock()
	r, ok := x.rows[id]
	if !ok || r.Source != SourceLocal {
		return SessionRecord{}, false
	}
	return r, true
}

// Put adds or replaces a session and saves the index. A native id already
// held by another session of the same source and agent is a conflict.
func (x *Index) Put(r SessionRecord) error {
	x.mu.Lock()
	defer x.mu.Unlock()
	if r.NativeID != "" {
		for id, o := range x.rows {
			if id != r.ID && o.Source == r.Source && o.Agent == r.Agent && o.NativeID == r.NativeID {
				return fmt.Errorf("native session %s is already indexed as %s", r.NativeID, id)
			}
		}
	}
	old, had := x.rows[r.ID]
	x.rows[r.ID] = r
	if err := x.save(); err != nil {
		if had {
			x.rows[r.ID] = old
		} else {
			delete(x.rows, r.ID)
		}
		return err
	}
	return nil
}

// List returns the sessions of one workspace (every session when
// workspace is empty), most recently updated first.
func (x *Index) List(workspace string) []SessionRecord {
	x.mu.Lock()
	out := make([]SessionRecord, 0, len(x.rows))
	for _, r := range x.rows {
		// This Host cannot verify the sign-in of a Rust cloud session.
		// Keep those rows on disk without exposing them to local clients.
		if r.Source == SourceLocal && (workspace == "" || r.Workspace == workspace) {
			out = append(out, r)
		}
	}
	x.mu.Unlock()
	sort.Slice(out, func(i, j int) bool {
		if !out[i].Updated.Equal(out[j].Updated) {
			return out[i].Updated.After(out[j].Updated)
		}
		return out[i].ID < out[j].ID
	})
	return out
}

func (x *Index) save() error {
	f := indexFile{Version: indexVersion, Sessions: make([]SessionRecord, 0, len(x.rows))}
	for _, r := range x.rows {
		f.Sessions = append(f.Sessions, r)
	}
	sort.Slice(f.Sessions, func(i, j int) bool { return f.Sessions[i].ID < f.Sessions[j].ID })
	raw, err := json.MarshalIndent(f, "", "  ")
	if err != nil {
		return err
	}
	return writeFileAtomic(x.path, append(raw, '\n'))
}

// writeFileAtomic replaces path with data through a synced temporary file
// in the same directory, so a crash leaves the old or the new file whole.
func writeFileAtomic(path string, data []byte) error {
	dir := filepath.Dir(path)
	if err := os.MkdirAll(dir, 0o700); err != nil {
		return err
	}
	tmp, err := os.CreateTemp(dir, "."+filepath.Base(path)+".*")
	if err != nil {
		return err
	}
	name := tmp.Name()
	defer os.Remove(name)
	if err := tmp.Chmod(0o600); err != nil {
		tmp.Close()
		return err
	}
	if _, err := tmp.Write(data); err != nil {
		tmp.Close()
		return err
	}
	if err := tmp.Sync(); err != nil {
		tmp.Close()
		return err
	}
	if err := tmp.Close(); err != nil {
		return err
	}
	return os.Rename(name, path)
}
