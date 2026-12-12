package host

import (
	"bufio"
	"bytes"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"os"
	"os/exec"
	"sync"
	"time"

	"github.com/yama-lei/sub2agent/internal/acp"
)

// maxQueued bounds what may wait for one peer: a few full ACP messages.
const maxQueued = 4 * acp.MaxMessageBytes

// runtime is one running agent process: the live generation of one
// session.
type runtime struct {
	agent  Agent
	cmd    *exec.Cmd
	stdin  *outbox // raw lines for the process
	in     *outbox // ACP messages for the agent, through the bridge if any
	bridge *acp.CodexBridge
	exited chan struct{}

	stopOnce sync.Once
}

// startRuntime starts agent a in dir. onMsg receives every ACP message the
// agent sends; onExit runs once when the process is gone.
func startRuntime(a Agent, dir, version string, logw io.Writer, onMsg func([]byte), onExit func(error)) (*runtime, error) {
	if len(a.Command) == 0 {
		return nil, fmt.Errorf("%s has no command", a.ID)
	}
	cmd := exec.Command(a.Command[0], a.Command[1:]...)
	cmd.Dir = dir
	cmd.Env = os.Environ()
	for k, v := range a.Env {
		cmd.Env = append(cmd.Env, k+"="+v)
	}
	ownProcessGroup(cmd)
	in, err := cmd.StdinPipe()
	if err != nil {
		return nil, err
	}
	out, err := cmd.StdoutPipe()
	if err != nil {
		return nil, err
	}
	cmd.Stderr = &prefixWriter{w: logw, prefix: a.ID + ": "}
	rt := &runtime{agent: a, cmd: cmd, stdin: newOutbox(maxQueued), in: newOutbox(maxQueued), exited: make(chan struct{})}
	switch a.Translate {
	case "":
	case "codex":
		rt.bridge = &acp.CodexBridge{
			Local:    true,
			Version:  version,
			ToAgent:  func(b []byte) { rt.stdin.push(b) },
			ToClient: onMsg,
		}
	default:
		return nil, fmt.Errorf("%s: unknown translation %q", a.ID, a.Translate)
	}
	if err := cmd.Start(); err != nil {
		return nil, fmt.Errorf("start %s: %w", a.ID, err)
	}
	go rt.stdin.run(func(b []byte) error {
		_, err := in.Write(append(bytes.TrimSpace(b), '\n'))
		return err
	})
	go func() {
		<-rt.stdin.done
		in.Close()
	}()
	go rt.in.run(func(b []byte) error {
		if rt.bridge != nil {
			rt.bridge.FromClient(b)
		} else {
			rt.stdin.push(b)
		}
		return nil
	})
	go func() {
		r := bufio.NewReaderSize(out, 64<<10)
		var readErr error
		for {
			line, err := acp.ReadLine(r, acp.MaxMessageBytes)
			if len(bytes.TrimSpace(line)) > 0 {
				if rt.bridge != nil {
					rt.bridge.FromAgent(line)
				} else if b := bytes.TrimSpace(line); json.Valid(b) {
					onMsg(b)
				}
			}
			if err != nil {
				if !errors.Is(err, io.EOF) {
					readErr = err
					killProcessGroup(cmd)
				}
				break
			}
		}
		werr := cmd.Wait()
		rt.in.close()
		rt.stdin.close()
		close(rt.exited)
		if readErr != nil {
			werr = readErr
		}
		onExit(werr)
	}()
	return rt, nil
}

// send queues one ACP message for the agent.
func (rt *runtime) send(m *acp.Msg) { rt.in.push(acp.Encode(m)) }

// stop closes the agent's stdin and, if it has not exited after grace,
// kills its process group. It does not wait.
func (rt *runtime) stop(grace time.Duration) {
	rt.stopOnce.Do(func() {
		rt.in.close()
		go func() {
			<-rt.in.done
			rt.stdin.close()
		}()
		go func() {
			select {
			case <-rt.exited:
			case <-time.After(grace):
				killProcessGroup(rt.cmd)
			}
		}()
	})
}

// prefixWriter labels each line an agent writes to stderr.
type prefixWriter struct {
	mu     sync.Mutex
	w      io.Writer
	prefix string
	buf    []byte
}

func (p *prefixWriter) Write(b []byte) (int, error) {
	p.mu.Lock()
	defer p.mu.Unlock()
	p.buf = append(p.buf, b...)
	for {
		i := bytes.IndexByte(p.buf, '\n')
		if i < 0 {
			break
		}
		if p.w != nil {
			fmt.Fprintf(p.w, "%s%s\n", p.prefix, p.buf[:i])
		}
		p.buf = p.buf[i+1:]
	}
	if len(p.buf) > 64<<10 {
		p.buf = p.buf[:0]
	}
	return len(b), nil
}
