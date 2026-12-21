package shim

import (
	"bufio"
	"bytes"
	"encoding/json"
	"fmt"
	"io"
	"net/http"
	"os"
	"os/exec"
	"strings"
	"testing"
	"time"
)

func TestBridgeRejectsDuplicateActiveCallback(t *testing.T) {
	calls := make(chan Call, 2)
	br, err := NewBridge(nil, func(c Call) { calls <- c }, nil, nil)
	if err != nil {
		t.Fatal(err)
	}
	defer br.Close()
	addr, err := os.ReadFile(br.CallbackFile())
	if err != nil {
		t.Fatal(err)
	}
	send := func() (int, error) {
		client := callbackClient(br.CallbackFile())
		client.Timeout = 3 * time.Second
		defer client.CloseIdleConnections()
		body := bytes.NewBufferString(`{"tool_call_id":"same","name":"Read","arguments":{}}`)
		resp, err := client.Post(strings.TrimSpace(string(addr)), "application/json", body)
		if err != nil {
			return 0, err
		}
		defer resp.Body.Close()
		_, _ = io.Copy(io.Discard, resp.Body)
		return resp.StatusCode, nil
	}
	done := make(chan int, 1)
	go func() {
		code, _ := send()
		done <- code
	}()
	select {
	case <-calls:
	case <-time.After(2 * time.Second):
		t.Fatal("first call not forwarded")
	}
	if code, err := send(); code != http.StatusConflict || err != nil {
		t.Fatalf("second live callback should conflict, got %d (%v)", code, err)
	}
	if err := br.Answer(Result{ID: "same", Content: json.RawMessage("[]")}); err != nil {
		t.Fatal(err)
	}
	if code := <-done; code != http.StatusOK {
		t.Fatalf("first callback got %d", code)
	}
	if len(calls) != 0 {
		t.Fatal("duplicate executed")
	}
}

func TestMCPShimCancellationStopsOnlyTheNamedCall(t *testing.T) {
	calls := make(chan Call, 2)
	drops := make(chan string, 2)
	br, err := NewBridge(nil, func(c Call) { calls <- c }, func(id string) { drops <- id }, nil)
	if err != nil {
		t.Fatal(err)
	}
	defer br.Close()
	exe, err := os.Executable()
	if err != nil {
		t.Fatal(err)
	}
	cmd := exec.Command(exe, "-test.run=^TestMCPHelperChild$")
	cmd.Env = append(cmd.Environ(),
		"SUB2AGENT_TEST_MCP_CHILD=1",
		"SUB2AGENT_TEST_CB="+br.CallbackFile(),
		"SUB2AGENT_TEST_TOOLS="+br.ToolsFile(),
		"SUB2AGENT_TEST_LISTED="+br.ListedFile(),
	)
	in, err := cmd.StdinPipe()
	if err != nil {
		t.Fatal(err)
	}
	out, err := cmd.StdoutPipe()
	if err != nil {
		t.Fatal(err)
	}
	if err := cmd.Start(); err != nil {
		t.Fatal(err)
	}
	defer func() {
		_ = in.Close()
		_ = cmd.Process.Kill()
		_ = cmd.Wait()
	}()
	request := func(id string) string {
		t.Helper()
		if _, err := fmt.Fprintf(in, `{"jsonrpc":"2.0","id":%s,"method":"tools/call","params":{"name":"Read"}}`+"\n", id); err != nil {
			t.Fatal(err)
		}
		select {
		case c := <-calls:
			return c.ID
		case <-time.After(3 * time.Second):
			t.Fatal("no callback")
		}
		return ""
	}
	// JSON-RPC string and integer ids have different scopes.
	one := request("1")
	two := request(`"1"`)
	if _, err := fmt.Fprintln(in, `{"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":1,"reason":"cancel" }}`); err != nil {
		t.Fatal(err)
	}
	select {
	case id := <-drops:
		if id != one {
			t.Fatalf("wrong cancelled operation %q", id)
		}
	case <-time.After(3 * time.Second):
		t.Fatal("cancelled ACP request did not release its callback")
	}
	if err := br.Answer(Result{ID: two, Content: json.RawMessage(`[{"type":"text","text":"kept"}]`)}); err != nil {
		t.Fatal(err)
	}
	read := make(chan string, 3)
	go func() {
		sc := bufio.NewScanner(out)
		for sc.Scan() {
			read <- sc.Text()
		}
		close(read)
	}()
	timeout := time.After(3 * time.Second)
	for {
		select {
		case line, ok := <-read:
			if !ok {
				t.Fatal("shim exited")
			}
			var msg struct {
				ID     json.RawMessage
				Result json.RawMessage
			}
			if err := json.Unmarshal([]byte(line), &msg); err != nil {
				t.Fatal(err)
			}
			if string(msg.ID) == `"1"` {
				if !bytes.Contains(msg.Result, []byte("kept")) {
					t.Fatalf("sibling failed: %s", line)
				}
				return
			}
		case <-timeout:
			t.Fatal("sibling never completed")
		}
	}
}
