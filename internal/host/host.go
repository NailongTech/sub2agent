package host

import (
	"crypto/rand"
	"encoding/hex"
	"encoding/json"
	"fmt"
	"io"
	"strconv"
	"strings"
	"sync"
	"time"

	"github.com/yama-lei/sub2agent/internal/acp"
	"github.com/yama-lei/sub2agent/internal/config"
)

// Error codes of the Host's replies (ACP v1 and spec §13.6).
const (
	CodeAuthRequired     = -32000
	CodeResourceNotFound = -32002
	CodeExtension        = -32090
)

// Extension keys and methods of contract v1 (spec §13.6).
const (
	ExtAgents       = "com.subagent/agents"
	ExtSession      = "com.subagent/session"
	MethodAgentList = "_com.subagent/agents/list"
	MethodStatus    = "_com.subagent/session/status"
	MethodAttach    = "_com.subagent/session/attach"
	MethodDetach    = "_com.subagent/session/detach"
	MetaAgentID     = "com.subagent/agentId"
	metaPrefix      = "com.subagent/"
)

// Options configure a Host.
type Options struct {
	Version string
	// LoadConfig reads the client config; the Host reads it again for
	// every new session, so edits apply without a restart.
	LoadConfig func() (config.ClientConfig, error)
	Index      *Index
	Log        io.Writer
	LookPath   LookPath
	// StopGrace is how long a stopped agent may take to exit before its
	// process group is killed. Default 3s.
	StopGrace time.Duration
}

// Host terminates ACP for local clients and runs one agent process per
// live session.
type Host struct {
	opts Options

	mu        sync.Mutex
	conns     map[*conn]struct{}
	live      map[string]*session
	idleSince time.Time
	nextID    int64
}

// New returns a Host.
func New(opts Options) *Host {
	if opts.StopGrace == 0 {
		opts.StopGrace = 3 * time.Second
	}
	if opts.Log == nil {
		opts.Log = io.Discard
	}
	return &Host{opts: opts, conns: map[*conn]struct{}{}, live: map[string]*session{}, idleSince: time.Now()}
}

func (h *Host) logf(format string, args ...any) {
	fmt.Fprintf(h.opts.Log, time.Now().Format(time.RFC3339)+" "+format+"\n", args...)
}

// session is one live session: a generation of an indexed session.
type session struct {
	rec     SessionRecord
	gen     string
	agent   Agent
	rt      *runtime
	owner   *conn
	ready   bool
	ended   bool
	nextID  int64
	pending map[string]func(*acp.Msg) // agent-side request id -> handler
	task    string                    // active prompt's task id
	asks    map[string]*ask           // owner-local request id -> ask
}

// ask is an agent request waiting for a client's answer.
type ask struct {
	sess    *session
	agentID json.RawMessage
	localID string
}

// conn is one ACP client connection.
type conn struct {
	out          *outbox
	defaultAgent string
	initialized  bool
	optIn        map[string]bool
	sessions     map[string]*session
	asks         map[string]*ask
	nextAsk      int64
	closed       bool
}

func newConn(defaultAgent string) *conn {
	return &conn{
		out: newOutbox(maxQueued), defaultAgent: defaultAgent,
		optIn: map[string]bool{}, sessions: map[string]*session{}, asks: map[string]*ask{},
	}
}

func (c *conn) send(m *acp.Msg) {
	if !c.closed {
		c.out.push(acp.Encode(m))
	}
}

func (c *conn) fail(id json.RawMessage, code int, msg string) {
	c.send(acp.ErrorResponse(id, code, msg))
}

// failExt sends an extension error with its reason (spec §13.6).
func (c *conn) failExt(id json.RawMessage, reason, msg string) {
	data, _ := json.Marshal(map[string]string{"reason": reason})
	c.send(&acp.Msg{JSONRPC: "2.0", ID: id, Error: &acp.RPCError{Code: CodeExtension, Message: msg, Data: data}})
}

func randomID(prefix string) string {
	b := make([]byte, 12)
	if _, err := rand.Read(b); err != nil {
		panic(err)
	}
	return prefix + hex.EncodeToString(b)
}

// attach registers a new client connection.
func (h *Host) attach(defaultAgent string) *conn {
	c := newConn(defaultAgent)
	h.mu.Lock()
	h.conns[c] = struct{}{}
	h.touchLocked()
	h.mu.Unlock()
	return c
}

// release ends a client connection. Its sessions stop: leaving the last
// client stops its work (spec §13.4, the "Stop and exit" default).
func (h *Host) release(c *conn) {
	h.mu.Lock()
	defer h.mu.Unlock()
	if c.closed {
		return
	}
	for _, s := range c.sessions {
		h.endLocked(s, "client left")
	}
	c.closed = true
	c.asks = map[string]*ask{}
	delete(h.conns, c)
	c.out.close()
	h.touchLocked()
}

func (h *Host) touchLocked() {
	if len(h.conns) == 0 && len(h.live) == 0 {
		if h.idleSince.IsZero() {
			h.idleSince = time.Now()
		}
	} else {
		h.idleSince = time.Time{}
	}
}

// idleFor reports how long the Host has had no client and no live session.
func (h *Host) idleFor() time.Duration {
	h.mu.Lock()
	defer h.mu.Unlock()
	if h.idleSince.IsZero() {
		return 0
	}
	return time.Since(h.idleSince)
}

// liveCount is the number of live sessions.
func (h *Host) liveCount() int {
	h.mu.Lock()
	defer h.mu.Unlock()
	return len(h.live)
}

// fromClient handles one message from client c.
func (h *Host) fromClient(c *conn, raw []byte) {
	m, err := acp.Parse(raw)
	if err != nil {
		c.fail(nil, -32700, "parse error: "+err.Error())
		return
	}
	h.mu.Lock()
	defer h.mu.Unlock()
	if c.closed {
		return
	}
	switch {
	case m.IsResponse():
		h.answerLocked(c, m)
	case m.IsRequest():
		h.requestLocked(c, m)
	default:
		h.notifyLocked(c, m)
	}
}

type sessionParams struct {
	SessionID  string                     `json:"sessionId"`
	Cwd        string                     `json:"cwd"`
	McpServers json.RawMessage            `json:"mcpServers"`
	Cursor     string                     `json:"cursor"`
	Meta       map[string]json.RawMessage `json:"_meta"`
}

func (h *Host) requestLocked(c *conn, m *acp.Msg) {
	var p sessionParams
	if len(m.Params) > 0 && json.Unmarshal(m.Params, &p) != nil {
		c.fail(m.ID, acp.CodeInvalidParams, "params must be an object")
		return
	}
	if m.Method == "initialize" {
		h.initializeLocked(c, m)
		return
	}
	if !c.initialized {
		c.fail(m.ID, acp.CodeInvalidRequest, "initialize first")
		return
	}
	switch m.Method {
	case "authenticate":
		c.fail(m.ID, acp.CodeInvalidParams, "Local Host offers no sign-in method: sign in with the agent's own CLI")
	case "session/new":
		h.newSessionLocked(c, m, p)
	case "session/load":
		h.loadSessionLocked(c, m, p)
	case "session/list":
		h.listLocked(c, m, p)
	case "session/close":
		h.closeLocked(c, m, p)
	case MethodAgentList:
		if !c.optIn[ExtAgents] {
			c.fail(m.ID, acp.CodeMethodNotFound, m.Method+" needs the "+ExtAgents+" capability")
			return
		}
		h.agentsLocked(c, m, p)
	case MethodStatus:
		if !c.optIn[ExtSession] {
			c.fail(m.ID, acp.CodeMethodNotFound, m.Method+" needs the "+ExtSession+" capability")
			return
		}
		h.statusLocked(c, m, p)
	case MethodAttach, MethodDetach:
		if !c.optIn[ExtSession] {
			c.fail(m.ID, acp.CodeMethodNotFound, m.Method+" needs the "+ExtSession+" capability")
			return
		}
		c.failExt(m.ID, "unsupportedCapability", m.Method+" is not available yet")
	default:
		if p.SessionID == "" {
			c.fail(m.ID, acp.CodeMethodNotFound, m.Method+" is not supported")
			return
		}
		s := c.sessions[p.SessionID]
		if s == nil {
			c.fail(m.ID, CodeResourceNotFound, "session "+p.SessionID+" is not open on this connection")
			return
		}
		h.forwardLocked(c, s, m)
	}
}

func (h *Host) initializeLocked(c *conn, m *acp.Msg) {
	var p struct {
		ProtocolVersion    int `json:"protocolVersion"`
		ClientCapabilities struct {
			Meta map[string]struct {
				Version int `json:"version"`
			} `json:"_meta"`
		} `json:"clientCapabilities"`
	}
	if json.Unmarshal(m.Params, &p) != nil {
		c.fail(m.ID, acp.CodeInvalidParams, "initialize: bad params")
		return
	}
	c.initialized = true
	c.optIn = map[string]bool{}
	for _, k := range []string{ExtAgents, ExtSession} {
		if v, ok := p.ClientCapabilities.Meta[k]; ok && v.Version == 1 {
			c.optIn[k] = true
		}
	}
	c.send(acp.Response(m.ID, map[string]any{
		"protocolVersion": 1,
		"agentCapabilities": map[string]any{
			"loadSession":        true,
			"promptCapabilities": h.promptCaps(c),
			"mcpCapabilities":    map[string]bool{"http": false, "sse": false},
			"sessionCapabilities": map[string]any{
				"list":  map[string]any{},
				"close": map[string]any{},
			},
			"_meta": map[string]any{
				ExtAgents:  map[string]int{"version": 1},
				ExtSession: map[string]int{"version": 1},
			},
		},
		"agentInfo":   map[string]string{"name": "sub2agent-host", "title": "sub2agent Local Host", "version": h.opts.Version},
		"authMethods": []any{},
	}))
}

// promptCaps are the prompt contents every agent this client may reach
// accepts: its default agent's, or what all available agents share.
func (h *Host) promptCaps(c *conn) PromptCaps {
	agents := h.agents()
	if c.defaultAgent != "" {
		if a, ok := findAgent(agents, c.defaultAgent); ok {
			return a.Prompt
		}
	}
	caps := PromptCaps{Image: true, Audio: true, EmbeddedContext: true}
	found := false
	for _, a := range agents {
		if a.Available {
			found = true
			caps.Image = caps.Image && a.Prompt.Image
			caps.Audio = caps.Audio && a.Prompt.Audio
			caps.EmbeddedContext = caps.EmbeddedContext && a.Prompt.EmbeddedContext
		}
	}
	if !found {
		return PromptCaps{}
	}
	return caps
}

func (h *Host) config() (config.ClientConfig, error) {
	if h.opts.LoadConfig == nil {
		return config.DefaultClient(), nil
	}
	return h.opts.LoadConfig()
}

func (h *Host) agents() []Agent {
	cfg, err := h.config()
	if err != nil {
		h.logf("config: %v", err)
		return nil
	}
	return LocalAgents(cfg.Local, h.opts.LookPath)
}

// pickAgent resolves the agent of a new session: the client's
// com.subagent/agentId when it negotiated agents, else the connection's
// default, else the config's default agent.
func (h *Host) pickAgent(c *conn, m *acp.Msg, p sessionParams) (Agent, bool) {
	cfg, err := h.config()
	if err != nil {
		c.fail(m.ID, acp.CodeInternal, "client config: "+err.Error())
		return Agent{}, false
	}
	id := c.defaultAgent
	if raw, ok := p.Meta[MetaAgentID]; ok && c.optIn[ExtAgents] {
		if json.Unmarshal(raw, &id) != nil || id == "" {
			c.fail(m.ID, acp.CodeInvalidParams, MetaAgentID+" must be a string")
			return Agent{}, false
		}
	}
	if id == "" {
		id = "local:" + cfg.DefaultAgent
	}
	a, ok := findAgent(LocalAgents(cfg.Local, h.opts.LookPath), id)
	if !ok {
		c.fail(m.ID, acp.CodeInvalidParams, "unknown agent "+id)
		return Agent{}, false
	}
	if !a.Available {
		c.failExt(m.ID, "providerUnavailable", a.ID+": "+a.Reason)
		return Agent{}, false
	}
	return a, true
}

// stripMeta drops Host-private metadata before a message reaches an agent.
func stripMeta(meta map[string]json.RawMessage) map[string]json.RawMessage {
	out := map[string]json.RawMessage{}
	for k, v := range meta {
		if !strings.HasPrefix(k, metaPrefix) {
			out[k] = v
		}
	}
	return out
}

func mcpOrEmpty(raw json.RawMessage) json.RawMessage {
	if len(raw) == 0 || string(raw) == "null" {
		return json.RawMessage("[]")
	}
	return raw
}

// startLocked starts s's agent and initializes it, then runs next.
func (h *Host) startLocked(c *conn, m *acp.Msg, s *session, next func(loadSession bool)) bool {
	rt, err := startRuntime(s.agent, s.rec.Workspace, h.opts.Version, h.opts.Log,
		func(b []byte) { h.fromAgent(s, b) },
		func(err error) { h.agentExited(s, err) })
	if err != nil {
		c.failExt(m.ID, "providerUnavailable", err.Error())
		return false
	}
	s.rt = rt
	h.live[s.rec.ID] = s
	c.sessions[s.rec.ID] = s
	h.touchLocked()
	h.logf("session %s: %s started in %s (generation %s)", s.rec.ID, s.agent.ID, s.rec.Workspace, s.gen)
	h.callLocked(s, "initialize", map[string]any{
		"protocolVersion": 1,
		"clientCapabilities": map[string]any{
			"fs":       map[string]bool{"readTextFile": false, "writeTextFile": false},
			"terminal": false,
		},
		"clientInfo": map[string]string{"name": "sub2agent", "title": "sub2agent Local Host", "version": h.opts.Version},
	}, func(r *acp.Msg) {
		if r.Error != nil {
			h.agentFailedLocked(c, m, s, r.Error)
			return
		}
		var res struct {
			ProtocolVersion   int `json:"protocolVersion"`
			AgentCapabilities struct {
				LoadSession bool `json:"loadSession"`
			} `json:"agentCapabilities"`
		}
		if json.Unmarshal(r.Result, &res) != nil || res.ProtocolVersion != 1 {
			h.agentFailedLocked(c, m, s, &acp.RPCError{Code: acp.CodeInternal, Message: fmt.Sprintf("%s answered initialize with protocol version %d, Local Host speaks 1", s.agent.ID, res.ProtocolVersion)})
			return
		}
		next(res.AgentCapabilities.LoadSession)
	})
	return true
}

// agentFailedLocked passes an agent's refusal to the client and ends the
// session. A sign-in refusal keeps its code and gains a hint.
func (h *Host) agentFailedLocked(c *conn, m *acp.Msg, s *session, e *acp.RPCError) {
	out := *e
	if out.Code == CodeAuthRequired {
		out.Message = fmt.Sprintf("%s: %s (sign in with the agent's own CLI, then retry)", s.agent.ID, e.Message)
	}
	c.send(&acp.Msg{JSONRPC: "2.0", ID: m.ID, Error: &out})
	h.endLocked(s, "start failed")
}

func (h *Host) newSessionLocked(c *conn, m *acp.Msg, p sessionParams) {
	ws, err := Workspace(p.Cwd)
	if err != nil {
		c.fail(m.ID, acp.CodeInvalidParams, err.Error())
		return
	}
	a, ok := h.pickAgent(c, m, p)
	if !ok {
		return
	}
	now := time.Now().UTC()
	s := &session{
		rec:   SessionRecord{ID: randomID("s_"), Workspace: ws, Source: a.Source, Agent: a.ID, Harness: a.Harness, Created: now, Updated: now},
		gen:   randomID("g_"),
		agent: a, owner: c,
		pending: map[string]func(*acp.Msg){}, asks: map[string]*ask{},
	}
	h.startLocked(c, m, s, func(bool) {
		params := map[string]any{"cwd": ws, "mcpServers": mcpOrEmpty(p.McpServers)}
		if meta := stripMeta(p.Meta); len(meta) > 0 {
			params["_meta"] = meta
		}
		h.callLocked(s, "session/new", params, func(r *acp.Msg) {
			if r.Error != nil {
				h.agentFailedLocked(c, m, s, r.Error)
				return
			}
			var res map[string]json.RawMessage
			var native string
			if json.Unmarshal(r.Result, &res) != nil || json.Unmarshal(res["sessionId"], &native) != nil || native == "" {
				h.agentFailedLocked(c, m, s, &acp.RPCError{Code: acp.CodeInternal, Message: s.agent.ID + " returned no session id"})
				return
			}
			s.rec.NativeID = native
			if err := h.opts.Index.Put(s.rec); err != nil {
				h.agentFailedLocked(c, m, s, &acp.RPCError{Code: acp.CodeInternal, Message: "session index: " + err.Error()})
				return
			}
			s.ready = true
			res["sessionId"], _ = json.Marshal(s.rec.ID)
			c.send(&acp.Msg{JSONRPC: "2.0", ID: m.ID, Result: mustJSON(res)})
		})
	})
}

func (h *Host) loadSessionLocked(c *conn, m *acp.Msg, p sessionParams) {
	rec, ok := h.opts.Index.Get(p.SessionID)
	if !ok {
		c.fail(m.ID, CodeResourceNotFound, "unknown session "+p.SessionID)
		return
	}
	ws, err := Workspace(p.Cwd)
	if err != nil {
		c.fail(m.ID, acp.CodeInvalidParams, err.Error())
		return
	}
	if ws != rec.Workspace {
		c.fail(m.ID, CodeResourceNotFound, "session "+rec.ID+" belongs to another workspace")
		return
	}
	if s := h.live[rec.ID]; s != nil {
		if s.owner == c {
			c.fail(m.ID, acp.CodeInvalidRequest, "session "+rec.ID+" is already open on this connection")
		} else {
			c.failExt(m.ID, "conflict", "session "+rec.ID+" is open in another client")
		}
		return
	}
	cfg, err := h.config()
	if err != nil {
		c.fail(m.ID, acp.CodeInternal, "client config: "+err.Error())
		return
	}
	a, ok := findAgent(LocalAgents(cfg.Local, h.opts.LookPath), rec.Agent)
	if !ok || !a.Available {
		reason := "is no longer configured"
		if ok {
			reason = a.Reason
		}
		c.failExt(m.ID, "providerUnavailable", rec.Agent+": "+reason)
		return
	}
	if rec.NativeID == "" {
		c.failExt(m.ID, "historyUnavailable", "session "+rec.ID+" has no harness history")
		return
	}
	s := &session{
		rec: rec, gen: randomID("g_"), agent: a, owner: c,
		pending: map[string]func(*acp.Msg){}, asks: map[string]*ask{},
	}
	h.startLocked(c, m, s, func(loadSession bool) {
		if rec.Outcome == "" {
			// No turn ever ran, so the harness may keep no history of the
			// session (codex writes no rollout): start it afresh.
			h.freshNativeLocked(c, m, s, p)
			return
		}
		if !loadSession {
			data, _ := json.Marshal(map[string]string{"reason": "historyUnavailable"})
			h.agentFailedLocked(c, m, s, &acp.RPCError{Code: CodeExtension, Message: a.ID + " cannot load earlier sessions", Data: data})
			return
		}
		params := map[string]any{"sessionId": rec.NativeID, "cwd": ws, "mcpServers": mcpOrEmpty(p.McpServers)}
		if meta := stripMeta(p.Meta); len(meta) > 0 {
			params["_meta"] = meta
		}
		h.callLocked(s, "session/load", params, func(r *acp.Msg) {
			if r.Error != nil {
				h.agentFailedLocked(c, m, s, r.Error)
				return
			}
			s.ready = true
			c.send(&acp.Msg{JSONRPC: "2.0", ID: m.ID, Result: r.Result})
		})
	})
}

// freshNativeLocked answers a load of a session without history with a
// new harness session under the same Host id.
func (h *Host) freshNativeLocked(c *conn, m *acp.Msg, s *session, p sessionParams) {
	params := map[string]any{"cwd": s.rec.Workspace, "mcpServers": mcpOrEmpty(p.McpServers)}
	if meta := stripMeta(p.Meta); len(meta) > 0 {
		params["_meta"] = meta
	}
	h.callLocked(s, "session/new", params, func(r *acp.Msg) {
		if r.Error != nil {
			h.agentFailedLocked(c, m, s, r.Error)
			return
		}
		var res map[string]json.RawMessage
		var native string
		if json.Unmarshal(r.Result, &res) != nil || json.Unmarshal(res["sessionId"], &native) != nil || native == "" {
			h.agentFailedLocked(c, m, s, &acp.RPCError{Code: acp.CodeInternal, Message: s.agent.ID + " returned no session id"})
			return
		}
		s.rec.NativeID = native
		s.rec.Updated = time.Now().UTC()
		if err := h.opts.Index.Put(s.rec); err != nil {
			h.agentFailedLocked(c, m, s, &acp.RPCError{Code: acp.CodeInternal, Message: "session index: " + err.Error()})
			return
		}
		s.ready = true
		delete(res, "sessionId")
		c.send(&acp.Msg{JSONRPC: "2.0", ID: m.ID, Result: mustJSON(res)})
	})
}

const listPage = 50

func (h *Host) listLocked(c *conn, m *acp.Msg, p sessionParams) {
	ws := ""
	if p.Cwd != "" {
		var err error
		if ws, err = Workspace(p.Cwd); err != nil {
			c.fail(m.ID, acp.CodeInvalidParams, err.Error())
			return
		}
	}
	rows := h.opts.Index.List(ws)
	start := 0
	if p.Cursor != "" {
		n, err := strconv.Atoi(p.Cursor)
		if err != nil || n < 0 || n > len(rows) {
			c.fail(m.ID, acp.CodeInvalidParams, "bad cursor")
			return
		}
		start = n
	}
	end := min(start+listPage, len(rows))
	infos := make([]map[string]any, 0, end-start)
	for _, r := range rows[start:end] {
		info := map[string]any{
			"sessionId": r.ID,
			"cwd":       r.Workspace,
			"updatedAt": r.Updated.UTC().Format(time.RFC3339),
			"_meta":     map[string]any{MetaAgentID: r.Agent},
		}
		if r.Title != "" {
			info["title"] = r.Title
		}
		infos = append(infos, info)
	}
	res := map[string]any{"sessions": infos}
	if end < len(rows) {
		res["nextCursor"] = strconv.Itoa(end)
	}
	c.send(acp.Response(m.ID, res))
}

func (h *Host) closeLocked(c *conn, m *acp.Msg, p sessionParams) {
	if s := c.sessions[p.SessionID]; s != nil {
		h.endLocked(s, "closed by client")
		c.send(acp.Response(m.ID, map[string]any{}))
		return
	}
	if _, ok := h.opts.Index.Get(p.SessionID); !ok || h.live[p.SessionID] != nil {
		c.fail(m.ID, CodeResourceNotFound, "session "+p.SessionID+" is not open on this connection")
		return
	}
	c.send(acp.Response(m.ID, map[string]any{}))
}

func (h *Host) agentsLocked(c *conn, m *acp.Msg, p sessionParams) {
	if _, err := Workspace(p.Cwd); err != nil {
		c.fail(m.ID, acp.CodeInvalidParams, err.Error())
		return
	}
	list := []map[string]any{}
	for _, a := range h.agents() {
		avail := map[string]any{"available": a.Available}
		if !a.Available {
			avail["reason"] = a.Reason
		}
		list = append(list, map[string]any{
			"id":           a.ID,
			"source":       a.Source,
			"harness":      a.Harness,
			"displayName":  a.Name,
			"availability": avail,
			"capabilities": map[string]any{"promptCapabilities": a.Prompt},
		})
	}
	c.send(acp.Response(m.ID, map[string]any{"agents": list}))
}

func (h *Host) statusLocked(c *conn, m *acp.Msg, p sessionParams) {
	rec, ok := h.opts.Index.Get(p.SessionID)
	s := h.live[p.SessionID]
	if !ok && s == nil {
		c.fail(m.ID, CodeResourceNotFound, "unknown session "+p.SessionID)
		return
	}
	if s != nil {
		rec = s.rec
	}
	res := map[string]any{
		"sessionId":           rec.ID,
		"runtime":             "unloaded",
		"activity":            "idle",
		"attachments":         0,
		"background":          false,
		"pendingInteractions": []string{},
	}
	if rec.Outcome != "" {
		res["lastOutcome"] = rec.Outcome
	}
	if s != nil {
		res["generation"] = s.gen
		res["runtime"] = "starting"
		if s.ready {
			res["runtime"] = "live"
		}
		if s.owner != nil {
			res["attachments"] = 1
		}
		if s.task != "" {
			res["activity"] = "running"
			res["activeTaskId"] = s.task
		}
		var pend []string
		for id := range s.asks {
			if s.owner == c {
				pend = append(pend, id)
			}
		}
		if len(pend) > 0 {
			res["activity"] = "waiting"
			res["pendingInteractions"] = pend
		}
	}
	c.send(acp.Response(m.ID, res))
}

// rewriteParams replaces params.sessionId and drops Host-private _meta.
func rewriteParams(raw json.RawMessage, sessionID string) json.RawMessage {
	var obj map[string]json.RawMessage
	if json.Unmarshal(raw, &obj) != nil {
		return raw
	}
	if _, ok := obj["sessionId"]; ok {
		obj["sessionId"], _ = json.Marshal(sessionID)
	}
	if rawMeta, ok := obj["_meta"]; ok {
		var meta map[string]json.RawMessage
		if json.Unmarshal(rawMeta, &meta) == nil {
			if meta = stripMeta(meta); len(meta) > 0 {
				obj["_meta"] = mustJSON(meta)
			} else {
				delete(obj, "_meta")
			}
		}
	}
	return mustJSON(obj)
}

func mustJSON(v any) json.RawMessage {
	b, err := json.Marshal(v)
	if err != nil {
		panic(err)
	}
	return b
}

// forwardLocked sends a client request on to s's agent and its answer back.
func (h *Host) forwardLocked(c *conn, s *session, m *acp.Msg) {
	if !s.ready {
		c.fail(m.ID, acp.CodeInvalidRequest, "session "+s.rec.ID+" is still starting")
		return
	}
	params := rewriteParams(m.Params, s.rec.NativeID)
	prompt := m.Method == "session/prompt"
	if prompt {
		if s.task != "" {
			c.fail(m.ID, acp.CodeInvalidRequest, "a prompt is already running in session "+s.rec.ID)
			return
		}
		h.nextID++
		s.task = "t_" + strconv.FormatInt(h.nextID, 10)
		if s.rec.Title == "" {
			s.rec.Title = promptTitle(m.Params)
		}
	}
	task := s.task
	h.callLocked(s, m.Method, params, func(r *acp.Msg) {
		if prompt && s.task == task {
			s.task = ""
			s.rec.Updated = time.Now().UTC()
			s.rec.Outcome = "failed"
			var res struct {
				StopReason string `json:"stopReason"`
			}
			if r.Error == nil && json.Unmarshal(r.Result, &res) == nil && res.StopReason != "" {
				s.rec.Outcome = res.StopReason
			}
			if err := h.opts.Index.Put(s.rec); err != nil {
				h.logf("session %s: index: %v", s.rec.ID, err)
			}
		}
		c.send(&acp.Msg{JSONRPC: "2.0", ID: m.ID, Result: r.Result, Error: r.Error})
	})
}

// promptTitle is the first line of a prompt's text, shortened.
func promptTitle(params json.RawMessage) string {
	var p struct {
		Prompt []struct {
			Type string `json:"type"`
			Text string `json:"text"`
		} `json:"prompt"`
	}
	if json.Unmarshal(params, &p) != nil {
		return ""
	}
	for _, b := range p.Prompt {
		if b.Type == "text" {
			t := strings.TrimSpace(b.Text)
			if i := strings.IndexByte(t, '\n'); i >= 0 {
				t = t[:i]
			}
			if r := []rune(t); len(r) > 80 {
				t = string(r[:79]) + "…"
			}
			if t != "" {
				return t
			}
		}
	}
	return ""
}

func (h *Host) callLocked(s *session, method string, params any, onResp func(*acp.Msg)) {
	s.nextID++
	id := json.RawMessage(strconv.FormatInt(s.nextID, 10))
	s.pending[acp.IDKey(id)] = onResp
	s.rt.send(acp.Request(id, method, params))
}

func (h *Host) answerLocked(c *conn, m *acp.Msg) {
	key := acp.IDKey(m.ID)
	a := c.asks[key]
	if a == nil {
		return // stale or unknown: never delivered twice
	}
	delete(c.asks, key)
	delete(a.sess.asks, key)
	if a.sess.ended {
		return
	}
	a.sess.rt.send(&acp.Msg{JSONRPC: "2.0", ID: a.agentID, Result: m.Result, Error: m.Error})
}

func (h *Host) notifyLocked(c *conn, m *acp.Msg) {
	var p sessionParams
	if json.Unmarshal(m.Params, &p) != nil || p.SessionID == "" {
		return
	}
	s := c.sessions[p.SessionID]
	if s == nil || !s.ready {
		return
	}
	s.rt.send(&acp.Msg{JSONRPC: "2.0", Method: m.Method, Params: rewriteParams(m.Params, s.rec.NativeID)})
}

// fromAgent handles one ACP message from s's agent.
func (h *Host) fromAgent(s *session, raw []byte) {
	m, err := acp.Parse(raw)
	if err != nil {
		h.logf("session %s: %s sent a bad message: %v", s.rec.ID, s.agent.ID, err)
		return
	}
	h.mu.Lock()
	defer h.mu.Unlock()
	if s.ended {
		return
	}
	switch {
	case m.IsResponse():
		key := acp.IDKey(m.ID)
		if fn := s.pending[key]; fn != nil {
			delete(s.pending, key)
			fn(m)
		}
	case m.IsRequest():
		h.agentRequestLocked(s, m)
	default:
		h.agentNotifyLocked(s, m)
	}
}

func (h *Host) agentRequestLocked(s *session, m *acp.Msg) {
	refuse := func(code int, msg string) { s.rt.send(acp.ErrorResponse(m.ID, code, msg)) }
	if strings.HasPrefix(m.Method, "fs/") || strings.HasPrefix(m.Method, "terminal/") {
		refuse(acp.CodeMethodNotFound, m.Method+" is not offered by Local Host")
		return
	}
	var p sessionParams
	_ = json.Unmarshal(m.Params, &p)
	if p.SessionID != s.rec.NativeID || s.rec.NativeID == "" {
		refuse(acp.CodeInvalidParams, "unknown session")
		return
	}
	c := s.owner
	if c == nil || c.closed {
		// Never approve due to absence (spec §13.4).
		if m.Method == "session/request_permission" {
			s.rt.send(acp.Response(m.ID, map[string]any{"outcome": map[string]string{"outcome": "cancelled"}}))
		} else {
			refuse(acp.CodeInternal, "no client is attached")
		}
		return
	}
	c.nextAsk++
	local := "h" + strconv.FormatInt(c.nextAsk, 10)
	id := json.RawMessage(strconv.Quote(local))
	a := &ask{sess: s, agentID: m.ID, localID: local}
	c.asks[acp.IDKey(id)] = a
	s.asks[acp.IDKey(id)] = a
	c.send(&acp.Msg{JSONRPC: "2.0", ID: id, Method: m.Method, Params: rewriteParams(m.Params, s.rec.ID)})
}

func (h *Host) agentNotifyLocked(s *session, m *acp.Msg) {
	var p struct {
		SessionID string `json:"sessionId"`
		Update    struct {
			SessionUpdate string  `json:"sessionUpdate"`
			Title         *string `json:"title"`
		} `json:"update"`
	}
	if json.Unmarshal(m.Params, &p) != nil || p.SessionID == "" || p.SessionID != s.rec.NativeID {
		return
	}
	if p.Update.SessionUpdate == "session_info_update" && p.Update.Title != nil && s.ready {
		s.rec.Title = *p.Update.Title
		s.rec.Updated = time.Now().UTC()
		if err := h.opts.Index.Put(s.rec); err != nil {
			h.logf("session %s: index: %v", s.rec.ID, err)
		}
	}
	if s.owner != nil {
		s.owner.send(&acp.Msg{JSONRPC: "2.0", Method: m.Method, Params: rewriteParams(m.Params, s.rec.ID)})
	}
}

// agentExited ends s when its process goes away on its own.
func (h *Host) agentExited(s *session, err error) {
	h.mu.Lock()
	defer h.mu.Unlock()
	if err != nil {
		h.logf("session %s: %s exited: %v", s.rec.ID, s.agent.ID, err)
	} else {
		h.logf("session %s: %s exited", s.rec.ID, s.agent.ID)
	}
	h.endLocked(s, "agent exited")
}

// endLocked stops s: pending requests fail, open questions close, a
// running task is recorded as interrupted and the process is stopped.
func (h *Host) endLocked(s *session, why string) {
	if s.ended {
		return
	}
	s.ended = true
	if h.live[s.rec.ID] == s {
		delete(h.live, s.rec.ID)
	}
	if s.owner != nil {
		if s.owner.sessions[s.rec.ID] == s {
			delete(s.owner.sessions, s.rec.ID)
		}
		for k := range s.asks {
			delete(s.owner.asks, k)
		}
	}
	s.asks = map[string]*ask{}
	if s.task != "" && s.ready {
		s.task = ""
		s.rec.Outcome = "interrupted"
		s.rec.Updated = time.Now().UTC()
		if err := h.opts.Index.Put(s.rec); err != nil {
			h.logf("session %s: index: %v", s.rec.ID, err)
		}
	}
	pending := s.pending
	s.pending = map[string]func(*acp.Msg){}
	for _, fn := range pending {
		fn(acp.ErrorResponse(nil, acp.CodeInternal, "session ended: "+why))
	}
	if s.rt != nil {
		s.rt.stop(h.opts.StopGrace)
	}
	h.logf("session %s: ended (%s)", s.rec.ID, why)
	h.touchLocked()
}

// shutdown ends every session and client.
func (h *Host) shutdown() {
	h.mu.Lock()
	defer h.mu.Unlock()
	for _, s := range h.live {
		h.endLocked(s, "Host stopped")
	}
	for c := range h.conns {
		c.closed = true
		c.out.close()
		delete(h.conns, c)
	}
}
