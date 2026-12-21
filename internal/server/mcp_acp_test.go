package server_test

import (
	"encoding/json"
	"path/filepath"
	"slices"
	"testing"
	"time"

	"github.com/yama-lei/sub2agent/internal/config"
	"github.com/yama-lei/sub2agent/internal/controlplane"
	"github.com/yama-lei/sub2agent/internal/proto"
)

const (
	mcpLane    = "com.subagent/mcp"
	mcpVersion = "2026-07-28"
	mcpCap     = "mcp_over_acp_2026-07-28"
	serverID   = "0123456789abcdef0123456789abcdef"
)

func mcpServer(t *testing.T) (*testServer, proto.HelloPayload, string) {
	t.Helper()
	dir := t.TempDir()
	record := filepath.Join(dir, "args")
	fake := writeRecorder(t, dir, "claude", record)
	srv := startTestServer(t, map[string]string{"claude": fake}, func(c *config.ServerConfig) {
		c.ACPBinaries = map[string]string{"claude": fake}
	})
	h := validHello("claude", dir)
	h.Mode = proto.ModeACP
	h.EnvMeta = map[string]string{mcpLane: mcpVersion}
	return srv, h, record
}

func negotiated(t *testing.T, srv *testServer, h proto.HelloPayload) (*rawConn, string) {
	t.Helper()
	rc := srv.dialRaw(t)
	rc.send(proto.FrameHello, h)
	frame := rc.waitFor(proto.FrameWelcome, 5*time.Second)
	var w proto.WelcomePayload
	if err := json.Unmarshal(frame.Payload, &w); err != nil {
		t.Fatal(err)
	}
	if !slices.Contains(w.Capabilities, mcpCap) || slices.Contains(w.Capabilities, "reverse_mcp") {
		t.Fatalf("expected only negotiated tool transport, got %v", w.Capabilities)
	}
	rc.send(proto.FrameSyncBundle, proto.SyncBundlePayload{})
	return rc, w.SessionID
}

func TestACPToolsRefuseUnknownOfferAndMalformedRegistration(t *testing.T) {
	srv, hello, record := mcpServer(t)
	rc := srv.dialRaw(t)
	wrong := hello
	wrong.EnvMeta = map[string]string{mcpLane: "unknown"}
	rc.send(proto.FrameHello, wrong)
	expectRejected(t, rc, "bad_request")
	for _, payload := range []string{
		`{"tools":[]}`,
		`{"mcpServers":[]}`,
		`{"mcpServers":[{"type":"acp","name":"remote","serverId":"x"}]}`,
		`{"mcpServers":[{"type":"acp","name":"remote","serverId":"` + serverID + `","command":"ignored"}]}`,
		`{"mcpServers":[{"type":"acp","name":"remote","serverId":"` + serverID + `"}],"tools":[]}`,
		`{"mcpServers":[{"type":"acp","name":"remote","serverId":"` + serverID + `","serverId":"` + serverID + `"}]}`,
	} {
		rc, _ = negotiated(t, srv, hello)
		rc.send(proto.FrameMCPToolsSync, json.RawMessage(payload))
		expectRejected(t, rc, "bad_request")
	}
	assertNeverRan(t, record)
}

func TestACPToolsRequireMatchingDiscoveryBeforeLaunch(t *testing.T) {
	srv, h, record := mcpServer(t)
	rc, _ := negotiated(t, srv, h)
	rc.send(proto.FrameMCPToolsSync, json.RawMessage(`{"mcpServers":[{"type":"acp","name":"remote","serverId":"`+serverID+`"}]}`))
	request := rc.waitFor(proto.FrameACPMsg, 5*time.Second)
	if request.ID != mcpLane {
		t.Fatalf("unexpected route: %v", request)
	}
	var discover struct {
		RPC struct {
			Method string
			Params struct {
				Method, ServerID, RequestID string
				Params                      struct {
					Meta map[string]any `json:"_meta"`
				}
			}
		} `json:"jsonrpc_raw"`
	}
	if err := json.Unmarshal(request.Payload, &discover); err != nil {
		t.Fatal(err)
	}
	p := discover.RPC.Params
	if discover.RPC.Method != "mcp/message" || p.Method != "tools/list" || p.ServerID != serverID || p.RequestID == "" || p.Params.Meta["io.modelcontextprotocol/protocolVersion"] != mcpVersion {
		t.Fatalf("bad discovery request: %s", request.Payload)
	}
	// An ordinary ACP response cannot provide the tool catalog.
	rc.send(proto.FrameACPMsg, json.RawMessage(`{"jsonrpc_raw":{"jsonrpc":"2.0","id":1,"result":{"result":{"tools":[]}}}}`))
	expectRejected(t, rc, "bad_request")
	assertNeverRan(t, record)
}

func TestACPToolsRegistrationDoesNotSurviveItsConnection(t *testing.T) {
	srv, h, record := mcpServer(t)
	first, id := negotiated(t, srv, h)
	first.send(proto.FrameMCPToolsSync, json.RawMessage(`{"mcpServers":[{"type":"acp","name":"remote","serverId":"`+serverID+`"}]}`))
	first.waitFor(proto.FrameACPMsg, 5*time.Second)
	response, err := proto.NewEnvelope(proto.FrameACPMsg, 0, 0, mcpLane, json.RawMessage(`{"jsonrpc_raw":{"jsonrpc":"2.0","id":1,"result":{"result":{"tools":[{"name":"Read","inputSchema":{"type":"object"}}]}}}}`))
	if err != nil {
		t.Fatal(err)
	}
	if err := first.c.WriteJSON(response); err != nil {
		t.Fatal(err)
	}
	waitPID(t, record+".pid")
	h.SessionID = id
	h.Steal = true
	h.EnvMeta = nil
	second := srv.dialRaw(t)
	second.send(proto.FrameHello, h)
	expectRejected(t, second, "gone")
	first.c.Close()
	waitRow(t, srv, id, func(row controlplane.SessionRow) bool {
		return row.EndedAt != nil
	})
}

func TestACPToolsRejectsInvalidCatalog(t *testing.T) {
	srv, h, record := mcpServer(t)
	for _, tools := range []string{
		`[{}]`,
		`[{"name":"Bash","inputSchema":{"type":"object"},"annotations":{"readOnlyHint":true}}]`,
		`[{"name":"a tool","inputSchema":{"type":"object"}}]`,
		`[{"name":"Read","inputSchema":{"type":"string"}}]`,
		`[{"name":"Read","inputSchema":{"type":"object"}},{"name":"Read","inputSchema":{"type":"object"}}]`,
	} {
		first, _ := negotiated(t, srv, h)
		first.send(proto.FrameMCPToolsSync, json.RawMessage(`{"mcpServers":[{"type":"acp","name":"remote","serverId":"`+serverID+`"}]}`))
		first.waitFor(proto.FrameACPMsg, 5*time.Second)
		response, err := proto.NewEnvelope(proto.FrameACPMsg, 0, 0, mcpLane, json.RawMessage(`{"jsonrpc_raw":{"jsonrpc":"2.0","id":1,"result":{"result":{"tools":`+tools+`}}}}`))
		if err != nil {
			t.Fatal(err)
		}
		if err := first.c.WriteJSON(response); err != nil {
			t.Fatal(err)
		}
		expectRejected(t, first, "bad_request")
	}
	assertNeverRan(t, record)
}
