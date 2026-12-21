package host

import (
	"path/filepath"
	"testing"
)

func TestSiblingConfigsNeverShareASessionIndexOrLog(t *testing.T) {
	dir := shortTemp(t)
	t.Setenv("XDG_RUNTIME_DIR", filepath.Join(dir, "run"))
	used := map[string]string{}
	for _, name := range []string{"config.toml", "home.toml", "work.toml", "工作.toml"} {
		p, err := PathsFor(filepath.Join(dir, name))
		if err != nil {
			t.Fatal(err)
		}
		for _, path := range []string{p.Socket, p.Lock, p.IndexPath(), p.LogPath()} {
			if prev, ok := used[path]; ok {
				t.Errorf("%s and %s both use %s", prev, name, path)
			}
			used[path] = name
		}
		if name == "config.toml" && p.State != filepath.Join(dir, "host") {
			t.Errorf("standard path moved: %s", p.State)
		}
	}
}
