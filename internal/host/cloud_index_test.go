package host

import (
	"path/filepath"
	"testing"
)

// The Go Host only serves native agents. A shared v1 index may also
// contain Rust cloud sessions belonging to a different sign-in.
func TestLegacyHostPreservesCloudRowsWithoutExposingThem(t *testing.T) {
	path := filepath.Join(t.TempDir(), "sessions.json")
	index, err := OpenIndex(path)
	if err != nil {
		t.Fatal(err)
	}
	cloud := SessionRecord{ID: "s_cloud", Workspace: "/work", Source: "cloud:test", Agent: "cloud:claude"}
	if err := index.Put(cloud); err != nil {
		t.Fatal(err)
	}
	if _, ok := index.Get(cloud.ID); ok || len(index.List("/work")) != 0 {
		t.Error("cloud rows visible without matching sign-in")
	}
	if err := index.Put(SessionRecord{ID: "s_local", Workspace: "/work", Source: SourceLocal, Agent: "local:claude"}); err != nil {
		t.Fatal(err)
	}
	again, err := OpenIndex(path)
	if err != nil {
		t.Fatal(err)
	}
	if items := again.List(""); len(items) != 1 || items[0].ID != "s_local" {
		t.Error("only the local row should be visible")
	}
	if again.rows[cloud.ID].Agent != cloud.Agent {
		t.Error("legacy rewrite lost the cloud session")
	}
}
