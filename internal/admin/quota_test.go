package admin

import (
	"context"
	"net/http"
	"strings"
	"testing"
	"time"

	"github.com/yama-lei/sub2agent/internal/controlplane"
	"github.com/yama-lei/sub2agent/internal/proto"
)

type fakeReader struct {
	agent, account string
	n              int
}

func (f *fakeReader) Read(_ context.Context, agent, accountID string) (int, error) {
	f.agent, f.account = agent, accountID
	return f.n, nil
}
func (f *fakeReader) Reading() map[string]bool { return map[string]bool{f.account: true} }

// TestUserQuotaNeverNamesAnAccount pins what a user's quota page gets: the
// accounts of their agents only, by rank, with neither an id nor the CLI's
// own words, which can carry the vendor sign-in's email.
func TestUserQuotaNeverNamesAnAccount(t *testing.T) {
	p, _, _ := newPortal(t)
	ctx := context.Background()
	ids := map[string]string{}
	for _, a := range []string{"claude", "codex"} {
		id, err := p.store.AddAccount(ctx, controlplane.AddAccountParams{Agent: a, Name: a + "-vendor@example.com", MaxConcurrency: 1})
		if err != nil {
			t.Fatal(err)
		}
		ids[a] = id
		if err := p.store.SaveQuota(ctx, id, []proto.QuotaWindow{{Name: "5h", UsedPercent: 42}}, "", time.Now()); err != nil {
			t.Fatal(err)
		}
	}
	if err := p.store.SaveQuota(ctx, ids["claude"], nil, "signed out: vendor@example.com", time.Now()); err != nil {
		t.Fatal(err)
	}
	reader := &fakeReader{n: 1}
	p.api.Quota = reader

	p.do("POST", "/api/login", asAlice)
	code, q := p.do("GET", "/api/quota", nil)
	accs, _ := q["accounts"].([]any)
	if code != 200 || len(accs) != 1 || q["can_read"] != false {
		t.Fatalf("alice's quota = %d %v", code, q)
	}
	a := accs[0].(map[string]any)
	if a["account"] != "#1" || a["agent"] != "claude" || a["account_id"] != nil || strings.Contains(a["error"].(string), "@") || len(a["windows"].([]any)) != 1 {
		t.Fatalf("alice sees %v", a)
	}
	p.do("POST", "/api/logout", map[string]any{})

	p.do("POST", "/api/login", asRoot)
	code, out := p.do("POST", "/api/admin/quota/refresh", map[string]any{"account_id": ids["codex"]})
	if code != 200 || reader.account != ids["codex"] || reader.agent != "" {
		t.Fatalf("refresh = %d %v, read %+v", code, out, reader)
	}
	code, q = p.do("GET", "/api/admin/quota", nil)
	accs, _ = q["accounts"].([]any)
	if code != 200 || len(accs) != 2 || q["can_read"] != true {
		t.Fatalf("admin quota = %d %v", code, q)
	}
	for _, x := range accs {
		m := x.(map[string]any)
		if m["account"] != m["agent"].(string)+"-vendor@example.com" || (m["reading"] == true) != (m["agent"] == "codex") {
			t.Fatalf("an admin sees %v", m)
		}
	}
	code, hist := p.do("GET", "/api/admin/quota/history?account_id="+ids["claude"], nil)
	if code != 200 || len(hist["points"].([]any)) != 1 {
		t.Fatalf("history = %d %v", code, hist)
	}
	if code, _ := p.do("GET", "/api/admin/quota/history?account_id=nope", nil); code != http.StatusNotFound {
		t.Fatalf("history of no account = %d", code)
	}
	reader.n = 0
	if code, _ := p.do("POST", "/api/admin/quota/refresh", map[string]any{"account_id": "nope"}); code != http.StatusNotFound {
		t.Fatalf("refresh of no account = %d", code)
	}
}

// TestUserSeesAndStopsOnlyTheirOwnSession pins that another user's session
// is a 404 to read and to stop, and that the two ways to end one are told
// apart.
func TestUserSeesAndStopsOnlyTheirOwnSession(t *testing.T) {
	p, _ := usageFixture(t)
	live := &fakeLive{live: map[string]bool{"alice-1": true, "root-1": true}}
	p.api.Live = live
	p.do("POST", "/api/login", asAlice)

	for _, id := range []string{"root-1", "nope"} {
		if code, _ := p.do("GET", "/api/sessions/"+id, nil); code != http.StatusNotFound {
			t.Errorf("alice reads %s = %d", id, code)
		}
		if code, _ := p.do("POST", "/api/sessions/"+id+"/stop", map[string]any{}); code != http.StatusNotFound {
			t.Errorf("alice stops %s = %d", id, code)
		}
	}
	if !live.live["root-1"] {
		t.Fatal("alice stopped root's session")
	}
	code, d := p.do("GET", "/api/sessions/alice-1", nil)
	if code != 200 {
		t.Fatalf("detail = %d %v", code, d)
	}
	s, models := d["session"].(map[string]any), d["models"].([]any)
	if s["input_tokens"] != 100.0 || s["attached"] != true || s["account_id"] != nil || s["account_name"] != nil ||
		len(models) != 1 || models[0].(map[string]any)["input_tokens"] != 100.0 {
		t.Fatalf("detail = %v", d)
	}
	if code, _ := p.do("POST", "/api/sessions/alice-1/stop", map[string]any{}); code != 200 || live.why["alice-1"] != controlplane.EndStopped {
		t.Fatalf("stop = %d, %v", code, live.why)
	}
	code, r := p.do("GET", "/api/usage/records?session_id=root-1", nil)
	if code != 200 || r["total"] != 0.0 {
		t.Fatalf("root's turns as alice = %d %v", code, r)
	}
	// a user can't find their session by the hidden account's name
	if _, l := p.do("GET", "/api/sessions?q=claude-pool", nil); l["total"] != 0.0 {
		t.Fatalf("searching an account's name as a user = %v", l)
	}
	p.do("POST", "/api/logout", map[string]any{})

	p.do("POST", "/api/login", asRoot)
	if _, l := p.do("GET", "/api/admin/sessions?q=CLAUDE-pool&days=1", nil); l["total"] != 1.0 {
		t.Fatalf("searching an account's name as an admin = %v", l)
	}
	if code, d := p.do("GET", "/api/admin/sessions/alice-1", nil); code != 200 || d["session"].(map[string]any)["account_name"] != "claude-pool" {
		t.Fatalf("admin detail = %d %v", code, d)
	}
	if code, _ := p.do("POST", "/api/admin/sessions/root-1/terminate", map[string]any{}); code != 200 || live.why["root-1"] != controlplane.EndTerminated {
		t.Fatalf("terminate = %d, %v", code, live.why)
	}
}
