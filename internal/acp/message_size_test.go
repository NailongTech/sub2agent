package acp

import (
	"bytes"
	"encoding/base64"
	"testing"
)

// A 20 MiB attachment is larger once BASE64-encoded in the ACP prompt.
// The RPC stays below the gateway's 32 MiB WebSocket envelope limit.
func TestTwentyMiBAttachmentFitsACP(t *testing.T) {
	raw := []byte(`{"jsonrpc":"2.0","id":1,"method":"session/prompt","params":{"sessionId":"s","prompt":[{"type":"image","mimeType":"image/png","data":"`)
	raw = append(raw, bytes.Repeat([]byte("A"), base64.StdEncoding.EncodedLen(20<<20)-1)...)
	raw = append(raw, `="}]}}`...)
	if _, err := Parse(raw); err != nil {
		t.Fatal(err)
	}
	if _, err := Parse(make([]byte, MaxMessageBytes+1)); err == nil {
		t.Error("oversized message accepted")
	}
}
