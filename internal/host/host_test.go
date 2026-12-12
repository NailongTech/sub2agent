package host

import (
	"bufio"
	"encoding/json"
	"errors"
	"fmt"
	"net"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/yama-lei/sub2agent/internal/acp"
	"github.com/yama-lei/sub2agent/internal/acp/acpschema"
	"github.com/yama-lei/sub2agent/internal/config"
)

const mockEnv = "SUB2AGENT_HOST_MOCK_AGENT"

func TestMain(m *testing.M) {
	if os.Getenv(mockEnv) == "1" {
		mockAgent()
		os.Exit(0)
	}
	os.Exit(m.Run())
}

// mockAgent is a small ACP v1 agent: the test binary re-executed. A prompt
// "ask" asks the client for permission first; "exit" kills the agent
// mid-task; anything else is echoed with the agent's working directory.
func mockAgent() {
	in := bufio.NewReaderSize(os.Stdin, 1<<20)
	var mu sync.Mutex
	enc := json.NewEncoder(os.Stdout)
	send := func(v any) {
		mu.Lock()
		defer mu.Unlock()
		_ = enc.Encode(v)
	}
	var amu sync.Mutex
	answers := map[string]chan json.RawMessage{}
	n := 0
	wd, _ := os.Getwd()
	for {
		line, err := acp.ReadLine(in, acp.MaxMessageBytes)
		if err != nil {
			return
		}
		m, err := acp.Parse(line)
		if err != nil {
			continue
		}
		if m.IsResponse() {
			amu.Lock()
			ch := answers[acp.IDKey(m.ID)]
			amu.Unlock()
			if ch != nil {
				ch <- m.Result
			}
			continue
		}
		var p struct {
			SessionID string `json:"sessionId"`
			Prompt    []struct {
				Text string `json:"text"`
			} `json:"prompt"`
		}
		_ = json.Unmarshal(m.Params, &p)
		chunk := func(text string) {
			send(map[string]any{"jsonrpc": "2.0", "method": "session/update", "params": map[string]any{
				"sessionId": p.SessionID,
				"update":    map[string]any{"sessionUpdate": "agent_message_chunk", "content": map[string]string{"type": "text", "text": text}},
			}})
		}
		switch m.Method {
		case "initialize":
			send(acp.Response(m.ID, map[string]any{"protocolVersion": 1, "agentCapabilities": map[string]any{"loadSession": true}, "authMethods": []any{}}))
		case "session/new":
			n++
			send(acp.Response(m.ID, map[string]any{"sessionId": fmt.Sprintf("native-%d-%d", os.Getpid(), n)}))
		case "session/load":
			// Like codex: a session with no turn has no history to load.
			if _, err := os.Stat(filepath.Join(wd, ".mock-"+p.SessionID)); err != nil {
				send(acp.ErrorResponse(m.ID, acp.CodeInvalidRequest, "no rollout found for thread id "+p.SessionID))
				continue
			}
			chunk("replay")
			send(acp.Response(m.ID, map[string]any{}))
		case "session/prompt":
			id := m.ID
			text := ""
			if len(p.Prompt) > 0 {
				text = p.Prompt[0].Text
			}
			_ = os.WriteFile(filepath.Join(wd, ".mock-"+p.SessionID), nil, 0o600)
			go func() {
				switch text {
				case "exit":
					os.Exit(3)
				case "ask":
					ch := make(chan json.RawMessage, 1)
					amu.Lock()
					answers[acp.IDKey(json.RawMessage(`"perm-1"`))] = ch
					amu.Unlock()
					send(acp.Request(json.RawMessage(`"perm-1"`), "session/request_permission", map[string]any{
						"sessionId": p.SessionID,
						"toolCall":  map[string]any{"toolCallId": "call-1", "title": "run make"},
						"options":   []map[string]string{{"optionId": "allow", "name": "Allow", "kind": "allow_once"}},
					}))
					chunk("answer:" + string(<-ch))
				default:
					chunk("echo:" + text + "@" + wd)
				}
				send(acp.Response(id, map[string]any{"stopReason": "end_turn"}))
			}()
		default:
			send(acp.ErrorResponse(m.ID, acp.CodeMethodNotFound, m.Method))
		}
	}
}

func testLook(name string) (string, error) {
	if filepath.IsAbs(name) {
		return name, nil
	}
	return "", exec.ErrNotFound
}

func mockConfig(t *testing.T) config.ClientConfig {
	exe, err := os.Executable()
	if err != nil {
		t.Fatal(err)
	}
	cfg := config.DefaultClient()
	cfg.DefaultAgent = "mock"
	cfg.Local.Agents = []config.LocalAgent{{ID: "mock", Name: "Mock", Command: []string{exe}, Env: map[string]string{mockEnv: "1"}, Prompt: []string{"image"}}}
	return cfg
}

// shortTemp is a temp dir short enough for a socket path.
func shortTemp(t *testing.T) string {
	dir, err := os.MkdirTemp("", "h")
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { os.RemoveAll(dir) })
	return dir
}

type rig struct {
	paths Paths
	host  *Host
	ws    string
}

// startHost serves a Host for a fresh config in a fresh runtime dir.
func startHost(t *testing.T, version string, cfg config.ClientConfig) *rig {
	t.Helper()
	dir := shortTemp(t)
	t.Setenv("XDG_RUNTIME_DIR", filepath.Join(dir, "run"))
	p, err := PathsFor(filepath.Join(dir, "config.toml"))
	if err != nil {
		t.Fatal(err)
	}
	r := &rig{paths: p, ws: filepath.Join(dir, "ws")}
	if err := os.MkdirAll(filepath.Join(r.ws, "child"), 0o755); err != nil {
		t.Fatal(err)
	}
	r.host = serveHost(t, p, version, cfg)
	return r
}

func serveHost(t *testing.T, p Paths, version string, cfg config.ClientConfig) *Host {
	t.Helper()
	ln, err := Listen(p)
	if err != nil {
		t.Fatal(err)
	}
	idx, err := OpenIndex(p.IndexPath())
	if err != nil {
		t.Fatal(err)
	}
	h := New(Options{
		Version: version, Index: idx, LookPath: testLook, StopGrace: time.Second,
		LoadConfig: func() (config.ClientConfig, error) { return cfg, nil },
	})
	stop := make(chan struct{})
	done := make(chan error, 1)
	go func() { done <- h.Serve(ln, stop, ServeOptions{}) }()
	t.Cleanup(func() {
		close(stop)
		<-done
		ln.Close()
	})
	return h
}

// tclient is one ACP client over the Host socket.
type tclient struct {
	t     *testing.T
	nc    net.Conn
	msgs  chan []byte
	next  int
	notes []*acp.Msg
	raw   [][]byte // every message the Host sent
	// onReq answers the Host's requests; nil refuses them.
	onReq func(*acp.Msg) any
}

func dialHost(t *testing.T, p Paths, version, agent string) *tclient {
	t.Helper()
	nc, br, err := Connect(p, version, agent, nil)
	if err != nil {
		t.Fatal(err)
	}
	c := &tclient{t: t, nc: nc, msgs: make(chan []byte, 256)}
	go func() {
		defer close(c.msgs)
		for {
			line, err := acp.ReadLine(br, acp.MaxMessageBytes)
			if len(line) > 0 {
				c.msgs <- append([]byte(nil), line...)
			}
			if err != nil {
				return
			}
		}
	}()
	t.Cleanup(func() { nc.Close() })
	return c
}

func (c *tclient) write(m *acp.Msg) {
	if _, err := c.nc.Write(append(acp.Encode(m), '\n')); err != nil {
		c.t.Fatal(err)
	}
}

// call sends a request and returns its response, keeping notifications
// and answering the Host's requests on the way.
func (c *tclient) call(method string, params any) *acp.Msg {
	c.t.Helper()
	c.next++
	id := json.RawMessage(fmt.Sprint(c.next))
	c.write(acp.Request(id, method, params))
	timeout := time.After(10 * time.Second)
	for {
		select {
		case b, ok := <-c.msgs:
			if !ok {
				c.t.Fatalf("%s: Host closed the connection", method)
			}
			c.raw = append(c.raw, b)
			m, err := acp.Parse(b)
			if err != nil {
				c.t.Fatalf("bad message %s: %v", b, err)
			}
			switch {
			case m.IsResponse() && acp.IDKey(m.ID) == acp.IDKey(id):
				return m
			case m.IsRequest():
				if c.onReq == nil {
					c.write(acp.ErrorResponse(m.ID, acp.CodeMethodNotFound, "no"))
				} else {
					c.write(acp.Response(m.ID, c.onReq(m)))
				}
				c.notes = append(c.notes, m)
			default:
				c.notes = append(c.notes, m)
			}
		case <-timeout:
			c.t.Fatalf("%s: no response", method)
		}
	}
}

func (c *tclient) ok(method string, params any) map[string]any {
	c.t.Helper()
	m := c.call(method, params)
	if m.Error != nil {
		c.t.Fatalf("%s: %d %s", method, m.Error.Code, m.Error.Message)
	}
	var out map[string]any
	if err := json.Unmarshal(m.Result, &out); err != nil {
		c.t.Fatalf("%s result %s: %v", method, m.Result, err)
	}
	return out
}

func (c *tclient) init(optIn bool) map[string]any {
	caps := map[string]any{}
	if optIn {
		caps["_meta"] = map[string]any{ExtAgents: map[string]int{"version": 1}, ExtSession: map[string]int{"version": 1}}
	}
	return c.ok("initialize", map[string]any{"protocolVersion": 1, "clientCapabilities": caps})
}

func (c *tclient) newSession(cwd string) string {
	c.t.Helper()
	res := c.ok("session/new", map[string]any{"cwd": cwd, "mcpServers": []any{}})
	id, _ := res["sessionId"].(string)
	if !strings.HasPrefix(id, "s_") {
		c.t.Fatalf("session id %q is not a Host id", id)
	}
	return id
}

func (c *tclient) prompt(id, text string) map[string]any {
	return c.ok("session/prompt", map[string]any{"sessionId": id, "prompt": []map[string]string{{"type": "text", "text": text}}})
}

func (c *tclient) lastText() string {
	for i := len(c.notes) - 1; i >= 0; i-- {
		var p struct {
			Update struct {
				Content struct {
					Text string `json:"text"`
				} `json:"content"`
			} `json:"update"`
		}
		if c.notes[i].Method == "session/update" && json.Unmarshal(c.notes[i].Params, &p) == nil {
			return p.Update.Content.Text
		}
	}
	return ""
}

func listIDs(c *tclient, cwd string) []string {
	params := map[string]any{}
	if cwd != "" {
		params["cwd"] = cwd
	}
	res := c.ok("session/list", params)
	var ids []string
	for _, s := range res["sessions"].([]any) {
		ids = append(ids, s.(map[string]any)["sessionId"].(string))
	}
	return ids
}

func TestLocalHostRunsAgentInSessionWorkspace(t *testing.T) {
	r := startHost(t, "1.0", mockConfig(t))
	c := dialHost(t, r.paths, "1.0", "")
	c.init(false)
	child := filepath.Join(r.ws, "child")
	id := c.newSession(child)
	if res := c.prompt(id, "hi"); res["stopReason"] != "end_turn" {
		t.Fatalf("prompt: %v", res)
	}
	if got, want := c.lastText(), "echo:hi@"+child; got != want {
		t.Fatalf("agent said %q, want %q", got, want)
	}
	var p struct {
		SessionID string `json:"sessionId"`
	}
	_ = json.Unmarshal(c.notes[len(c.notes)-1].Params, &p)
	if p.SessionID != id {
		t.Fatalf("update carried session %q, want the Host id %q", p.SessionID, id)
	}
}

func TestLocalHostListsSessionsByExactWorkspace(t *testing.T) {
	r := startHost(t, "1.0", mockConfig(t))
	a := dialHost(t, r.paths, "1.0", "")
	a.init(false)
	parent := a.newSession(r.ws)
	child := a.newSession(filepath.Join(r.ws, "child"))

	b := dialHost(t, r.paths, "1.0", "")
	b.init(false)
	if got := listIDs(b, r.ws); len(got) != 1 || got[0] != parent {
		t.Fatalf("parent listing %v, want [%s]", got, parent)
	}
	if got := listIDs(b, filepath.Join(r.ws, "child")); len(got) != 1 || got[0] != child {
		t.Fatalf("child listing %v, want [%s]", got, child)
	}
	if got, again := listIDs(a, r.ws+"/"), listIDs(b, r.ws); fmt.Sprint(got) != fmt.Sprint(again) {
		t.Fatalf("two clients of one workspace disagree: %v vs %v", got, again)
	}
	if got := listIDs(b, ""); len(got) != 2 {
		t.Fatalf("listing without cwd %v, want both sessions", got)
	}
	if m := b.call("session/list", map[string]any{"cwd": "relative"}); m.Error == nil || m.Error.Code != acp.CodeInvalidParams {
		t.Fatalf("relative cwd: %+v", m.Error)
	}
}

func TestLocalHostForwardsPermissionToOwner(t *testing.T) {
	r := startHost(t, "1.0", mockConfig(t))
	c := dialHost(t, r.paths, "1.0", "")
	var asked *acp.Msg
	c.onReq = func(m *acp.Msg) any {
		asked = m
		return map[string]any{"outcome": map[string]string{"outcome": "selected", "optionId": "allow"}}
	}
	c.init(false)
	id := c.newSession(r.ws)
	c.prompt(id, "ask")
	if asked == nil || asked.Method != "session/request_permission" {
		t.Fatalf("no permission request reached the client")
	}
	if !strings.Contains(string(asked.Params), `"sessionId":"`+id+`"`) {
		t.Fatalf("permission request names %s, want the Host id", asked.Params)
	}
	if got := c.lastText(); !strings.Contains(got, `"optionId":"allow"`) {
		t.Fatalf("agent got %q, want the client's answer", got)
	}
}

func TestLocalHostLoadReplaysUnderHostID(t *testing.T) {
	r := startHost(t, "1.0", mockConfig(t))
	a := dialHost(t, r.paths, "1.0", "")
	a.init(false)
	id := a.newSession(r.ws)
	a.prompt(id, "first task\nsecond line")
	a.nc.Close() // leaving stops the session

	b := dialHost(t, r.paths, "1.0", "")
	b.init(false)
	waitFor(t, func() bool { return r.host.liveCount() == 0 })
	if m := b.call("session/load", map[string]any{"sessionId": id, "cwd": filepath.Join(r.ws, "child"), "mcpServers": []any{}}); m.Error == nil || m.Error.Code != CodeResourceNotFound {
		t.Fatalf("load from another workspace: %+v", m.Error)
	}
	b.ok("session/load", map[string]any{"sessionId": id, "cwd": r.ws, "mcpServers": []any{}})
	if got := b.lastText(); got != "replay" {
		t.Fatalf("replay %q", got)
	}
	if !strings.Contains(string(b.notes[len(b.notes)-1].Params), `"sessionId":"`+id+`"`) {
		t.Fatalf("replay not under the Host id: %s", b.notes[len(b.notes)-1].Params)
	}
	b.prompt(id, "again")
	res := b.ok("session/list", map[string]any{"cwd": r.ws})
	if title := res["sessions"].([]any)[0].(map[string]any)["title"]; title != "first task" {
		t.Fatalf("title %v", title)
	}
	if m := b.call("session/load", map[string]any{"sessionId": "s_nope", "cwd": r.ws, "mcpServers": []any{}}); m.Error == nil || m.Error.Code != CodeResourceNotFound {
		t.Fatalf("unknown session: %+v", m.Error)
	}
}

func TestLocalHostAgentExitInterruptsTask(t *testing.T) {
	r := startHost(t, "1.0", mockConfig(t))
	c := dialHost(t, r.paths, "1.0", "")
	c.init(true)
	id := c.newSession(r.ws)
	m := c.call("session/prompt", map[string]any{"sessionId": id, "prompt": []map[string]string{{"type": "text", "text": "exit"}}})
	if m.Error == nil {
		t.Fatalf("prompt survived the agent's exit: %s", m.Result)
	}
	st := c.ok(MethodStatus, map[string]any{"sessionId": id})
	if st["runtime"] != "unloaded" || st["lastOutcome"] != "interrupted" {
		t.Fatalf("status after exit: %v", st)
	}
	if m := c.call("session/prompt", map[string]any{"sessionId": id, "prompt": []any{}}); m.Error == nil || m.Error.Code != CodeResourceNotFound {
		t.Fatalf("prompt to an ended session: %+v", m.Error)
	}
}

func TestLocalHostExtensionsNeedOptIn(t *testing.T) {
	r := startHost(t, "1.0", mockConfig(t))
	plain := dialHost(t, r.paths, "1.0", "")
	plain.init(false)
	if m := plain.call(MethodAgentList, map[string]any{"cwd": r.ws}); m.Error == nil || m.Error.Code != acp.CodeMethodNotFound {
		t.Fatalf("agents/list without opt-in: %+v", m.Error)
	}
	c := dialHost(t, r.paths, "1.0", "")
	c.init(true)
	res := c.ok(MethodAgentList, map[string]any{"cwd": r.ws})
	byID := map[string]map[string]any{}
	for _, a := range res["agents"].([]any) {
		byID[a.(map[string]any)["id"].(string)] = a.(map[string]any)
	}
	if byID["local:mock"]["availability"].(map[string]any)["available"] != true {
		t.Fatalf("mock agent: %v", byID["local:mock"])
	}
	codex := byID["local:codex"]["availability"].(map[string]any)
	if codex["available"] != false || !strings.Contains(codex["reason"].(string), "npm install") {
		t.Fatalf("missing codex: %v", codex)
	}
	m := c.call("session/new", map[string]any{"cwd": r.ws, "mcpServers": []any{}, "_meta": map[string]any{MetaAgentID: "local:codex"}})
	if m.Error == nil || m.Error.Code != CodeExtension || !strings.Contains(string(m.Error.Data), "providerUnavailable") {
		t.Fatalf("unavailable agent: %+v", m.Error)
	}
	m = c.call(MethodAttach, map[string]any{"sessionId": "s_x"})
	if m.Error == nil || !strings.Contains(string(m.Error.Data), "unsupportedCapability") {
		t.Fatalf("attach: %+v", m.Error)
	}
}

func TestLocalHostRepliesMatchPinnedSchema(t *testing.T) {
	s, err := acpschema.Load(1)
	if err != nil {
		t.Fatal(err)
	}
	r := startHost(t, "1.0", mockConfig(t))
	c := dialHost(t, r.paths, "1.0", "local:mock")
	c.onReq = func(*acp.Msg) any { return map[string]any{"outcome": map[string]string{"outcome": "cancelled"}} }
	check := func(def string, v any) {
		t.Helper()
		b, _ := json.Marshal(v)
		if err := s.Validate(def, b); err != nil {
			t.Errorf("%s: %v\n%s", def, err, b)
		}
	}
	init := c.init(true)
	check("InitializeResponse", init)
	if caps := init["agentCapabilities"].(map[string]any)["promptCapabilities"].(map[string]any); caps["image"] != true || caps["audio"] != false {
		t.Errorf("prompt caps of the default agent: %v", caps)
	}
	id := c.newSession(r.ws)
	check("NewSessionResponse", map[string]any{"sessionId": id})
	check("ListSessionsResponse", c.ok("session/list", map[string]any{"cwd": r.ws}))
	check("PromptResponse", c.prompt(id, "ask"))
	check("CloseSessionResponse", c.ok("session/close", map[string]any{"sessionId": id}))
	for _, m := range c.notes {
		switch m.Method {
		case "session/update":
			check("SessionNotification", json.RawMessage(m.Params))
		case "session/request_permission":
			check("RequestPermissionRequest", json.RawMessage(m.Params))
		}
	}
	for _, e := range []*acp.Msg{
		c.call("session/new", map[string]any{"cwd": "nope", "mcpServers": []any{}}),
		c.call("authenticate", map[string]any{"methodId": "x"}),
		c.call(MethodAttach, map[string]any{"sessionId": id}),
	} {
		if e.Error == nil {
			t.Fatalf("expected an error")
		}
		check("Error", e.Error)
	}
}

func TestLocalHostRefusesRequestsBeforeInitialize(t *testing.T) {
	r := startHost(t, "1.0", mockConfig(t))
	c := dialHost(t, r.paths, "1.0", "")
	if m := c.call("session/new", map[string]any{"cwd": r.ws, "mcpServers": []any{}}); m.Error == nil || m.Error.Code != acp.CodeInvalidRequest {
		t.Fatalf("session/new before initialize: %+v", m.Error)
	}
}

func TestLocalHostVersionMismatchIsRefused(t *testing.T) {
	r := startHost(t, "1.0", mockConfig(t))
	_, _, err := Connect(r.paths, "2.0", "", func() error { t.Fatal("started a second Host"); return nil })
	var ve *VersionError
	if !errors.As(err, &ve) || ve.Running != "1.0" || !strings.Contains(err.Error(), "sub host stop") {
		t.Fatalf("got %v, want a version error naming 1.0", err)
	}
	if rep, err := Ping(r.paths, time.Second); err != nil || rep.Version != "1.0" {
		t.Fatalf("ping across versions: %v %v", rep, err)
	}
}

func TestLocalHostConcurrentConnectSharesOneHost(t *testing.T) {
	dir := shortTemp(t)
	t.Setenv("XDG_RUNTIME_DIR", filepath.Join(dir, "run"))
	p, err := PathsFor(filepath.Join(dir, "config.toml"))
	if err != nil {
		t.Fatal(err)
	}
	cfg := mockConfig(t)
	var mu sync.Mutex
	started := 0
	stops := []chan struct{}{}
	start := func() error {
		ln, err := Listen(p)
		if errors.Is(err, ErrRunning) {
			return nil
		}
		if err != nil {
			return err
		}
		idx, err := OpenIndex(p.IndexPath())
		if err != nil {
			return err
		}
		h := New(Options{Version: "1.0", Index: idx, LookPath: testLook, LoadConfig: func() (config.ClientConfig, error) { return cfg, nil }})
		stop := make(chan struct{})
		mu.Lock()
		started++
		stops = append(stops, stop)
		mu.Unlock()
		go func() { h.Serve(ln, stop, ServeOptions{}); ln.Close() }()
		return nil
	}
	defer func() {
		for _, s := range stops {
			close(s)
		}
	}()
	var wg sync.WaitGroup
	errs := make([]error, 8)
	for i := range errs {
		wg.Add(1)
		go func() {
			defer wg.Done()
			nc, _, err := Connect(p, "1.0", "", start)
			if err == nil {
				nc.Close()
			}
			errs[i] = err
		}()
	}
	wg.Wait()
	for _, err := range errs {
		if err != nil {
			t.Fatal(err)
		}
	}
	if started != 1 {
		t.Fatalf("%d Hosts started, want 1", started)
	}
}

func TestLocalHostReplacesStaleSocket(t *testing.T) {
	dir := shortTemp(t)
	t.Setenv("XDG_RUNTIME_DIR", filepath.Join(dir, "run"))
	p, err := PathsFor(filepath.Join(dir, "config.toml"))
	if err != nil {
		t.Fatal(err)
	}
	if err := privateDir(p.RunDir); err != nil {
		t.Fatal(err)
	}
	// A Host that died left its socket behind.
	ln, err := net.Listen("unix", p.Socket)
	if err != nil {
		t.Fatal(err)
	}
	ln.(*net.UnixListener).SetUnlinkOnClose(false)
	ln.Close()
	if _, err := os.Lstat(p.Socket); err != nil {
		t.Fatal("no stale socket to test with")
	}
	serveHost(t, p, "1.0", mockConfig(t))
	if _, err := Ping(p, time.Second); err != nil {
		t.Fatalf("new Host does not answer: %v", err)
	}
	// A second Host is refused while the first lives.
	if _, err := Listen(p); !errors.Is(err, ErrRunning) {
		t.Fatalf("second Listen: %v", err)
	}
}

func TestLocalHostRefusesNonSocketAtSocketPath(t *testing.T) {
	dir := shortTemp(t)
	t.Setenv("XDG_RUNTIME_DIR", filepath.Join(dir, "run"))
	p, _ := PathsFor(filepath.Join(dir, "config.toml"))
	if err := privateDir(p.RunDir); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(p.Socket, []byte("keep me"), 0o600); err != nil {
		t.Fatal(err)
	}
	if _, err := Listen(p); err == nil || !strings.Contains(err.Error(), "not a socket") {
		t.Fatalf("Listen over a file: %v", err)
	}
	if b, _ := os.ReadFile(p.Socket); string(b) != "keep me" {
		t.Fatal("Listen removed a file that was not a socket")
	}
}

func TestLocalHostRefusesSharedRunDir(t *testing.T) {
	dir := shortTemp(t)
	t.Setenv("XDG_RUNTIME_DIR", filepath.Join(dir, "run"))
	p, _ := PathsFor(filepath.Join(dir, "config.toml"))
	if err := os.MkdirAll(p.RunDir, 0o700); err != nil {
		t.Fatal(err)
	}
	if err := os.Chmod(p.RunDir, 0o777); err != nil {
		t.Fatal(err)
	}
	if _, err := Listen(p); err == nil || !strings.Contains(err.Error(), "open to other users") {
		t.Fatalf("Listen in a world-writable dir: %v", err)
	}
}

func TestLocalHostPathsDifferPerConfig(t *testing.T) {
	t.Setenv("XDG_RUNTIME_DIR", "/run/user/1000")
	a, _ := PathsFor("/home/u/.config/sub2agent/config.toml")
	b, _ := PathsFor("/home/u/other/config.toml")
	if a.Socket == b.Socket || a.State == b.State {
		t.Fatalf("two configs share a Host: %+v %+v", a, b)
	}
	if a.State != "/home/u/.config/sub2agent/host" {
		t.Fatalf("state dir %s", a.State)
	}
}

func TestLocalHostIdleExit(t *testing.T) {
	dir := shortTemp(t)
	t.Setenv("XDG_RUNTIME_DIR", filepath.Join(dir, "run"))
	p, _ := PathsFor(filepath.Join(dir, "config.toml"))
	ln, err := Listen(p)
	if err != nil {
		t.Fatal(err)
	}
	defer ln.Close()
	idx, _ := OpenIndex(p.IndexPath())
	h := New(Options{Version: "1.0", Index: idx, LookPath: testLook})
	done := make(chan error, 1)
	go func() { done <- h.Serve(ln, nil, ServeOptions{IdleExit: 200 * time.Millisecond}) }()
	select {
	case err := <-done:
		if err != nil {
			t.Fatal(err)
		}
	case <-time.After(5 * time.Second):
		t.Fatal("idle Host did not exit")
	}
}

func TestLocalHostStopRefusedWhileSessionsLive(t *testing.T) {
	r := startHost(t, "1.0", mockConfig(t))
	c := dialHost(t, r.paths, "1.0", "")
	c.init(false)
	c.newSession(r.ws)
	if _, err := Stop(r.paths); err == nil || !strings.Contains(err.Error(), "sessions are live") {
		t.Fatalf("stop with a live session: %v", err)
	}
}

// TestLocalHostLoadsSessionThatNeverRan: codex keeps no history of a
// thread without a turn, so loading such a session must start the harness
// afresh instead of failing with "no rollout found" (live run, 2026-12-12).
func TestLocalHostLoadsSessionThatNeverRan(t *testing.T) {
	r := startHost(t, "1.0", mockConfig(t))
	a := dialHost(t, r.paths, "1.0", "")
	a.init(false)
	id := a.newSession(r.ws)
	a.nc.Close()
	waitFor(t, func() bool { return r.host.liveCount() == 0 })

	b := dialHost(t, r.paths, "1.0", "")
	b.init(false)
	b.ok("session/load", map[string]any{"sessionId": id, "cwd": r.ws, "mcpServers": []any{}})
	b.prompt(id, "now")
	if got := b.lastText(); got != "echo:now@"+r.ws {
		t.Fatalf("agent said %q", got)
	}
	if got := listIDs(b, r.ws); len(got) != 1 || got[0] != id {
		t.Fatalf("listing %v, want the one session %s", got, id)
	}
}

func waitFor(t *testing.T, cond func() bool) {
	t.Helper()
	for deadline := time.Now().Add(5 * time.Second); time.Now().Before(deadline); time.Sleep(20 * time.Millisecond) {
		if cond() {
			return
		}
	}
	t.Fatal("condition not reached")
}

func TestListenerCloseTwiceKeepsNewerHostSocket(t *testing.T) {
	dir := shortTemp(t)
	t.Setenv("XDG_RUNTIME_DIR", filepath.Join(dir, "run"))
	p, _ := PathsFor(filepath.Join(dir, "config.toml"))
	old, err := Listen(p)
	if err != nil {
		t.Fatal(err)
	}
	old.Close()
	serveHost(t, p, "1.0", mockConfig(t))
	old.Close() // e.g. Serve and its caller both closing
	if _, err := Ping(p, time.Second); err != nil {
		t.Fatalf("a stale Close removed the newer Host's socket: %v", err)
	}
}
