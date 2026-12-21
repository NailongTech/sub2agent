package host

import (
	"bufio"
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net"
	"os"
	"os/exec"
	"path/filepath"
	"sync"
	"time"

	"github.com/yama-lei/sub2agent/internal/acp"
	"github.com/yama-lei/sub2agent/internal/config"
)

// ProtocolVersion is the IPC hello's version; a peer of another version is
// refused before any ACP is exchanged.
const ProtocolVersion = 1

// Hello is the first line a client sends, before ACP. Op is "acp" (an ACP
// connection), "ping" (a liveness check) or "stop".
type Hello struct {
	Proto   int    `json:"sub2agentHost"`
	Version string `json:"version"`
	Op      string `json:"op"`
	// Agent is the default agent of this connection's new sessions.
	Agent string `json:"agent,omitempty"`
}

// HelloReply is the Host's answer to a Hello.
type HelloReply struct {
	Proto   int    `json:"sub2agentHost"`
	Version string `json:"version"`
	OK      bool   `json:"ok"`
	Error   string `json:"error,omitempty"`
	Live    int    `json:"live,omitempty"`
}

// Paths locate one Local Host: the socket and startup lock in a private
// runtime directory, and the state (session index, log) beside the config.
type Paths struct {
	RunDir string
	Socket string
	Lock   string
	State  string
}

// PathsFor returns the paths of the Host for a client config. Each
// resolved config path has its own Host.
func PathsFor(configPath string) (Paths, error) {
	abs, err := filepath.Abs(configPath)
	if err != nil {
		return Paths{}, err
	}
	state, err := config.ClientStateDir(abs)
	if err != nil {
		return Paths{}, err
	}
	sum := sha256.Sum256([]byte(filepath.Clean(abs)))
	name := hex.EncodeToString(sum[:8])
	run, err := runDir()
	if err != nil {
		return Paths{}, err
	}
	p := Paths{
		RunDir: run,
		Socket: filepath.Join(run, name+".sock"),
		Lock:   filepath.Join(run, name+".lock"),
		State:  filepath.Join(state, "host"),
	}
	if len(p.Socket) > maxSocketPath {
		return Paths{}, fmt.Errorf("Local Host socket path %s is longer than %d bytes: set XDG_RUNTIME_DIR to a shorter directory", p.Socket, maxSocketPath)
	}
	return p, nil
}

// IndexPath is the session index of this Host.
func (p Paths) IndexPath() string { return filepath.Join(p.State, "sessions.json") }

// LogPath is where an auto-started Host writes its log.
func (p Paths) LogPath() string { return filepath.Join(p.State, "host.log") }

// ErrRunning means another Host already serves this config.
var ErrRunning = errors.New("a Local Host is already running for this config")

// ErrNotRunning means no Host answers on the socket.
var ErrNotRunning = errors.New("no Local Host is running for this config")

// VersionError is a Host of another version.
type VersionError struct{ Running, Mine string }

func (e *VersionError) Error() string {
	return fmt.Sprintf("Local Host %s is running for this config, this sub is %s: run `sub host stop`, then retry", e.Running, e.Mine)
}

// Listener is a Host's socket and the startup lock it holds for its life.
type Listener struct {
	net.Listener
	paths Paths
	lock  *os.File
	once  sync.Once
	err   error
}

// Close stops listening, removes the socket and releases the lock. Only
// the first call acts: a later one must not remove a socket a newer Host
// has since created.
func (l *Listener) Close() error {
	l.once.Do(func() {
		l.err = l.Listener.Close()
		os.Remove(l.paths.Socket)
		unlockFile(l.lock)
		l.lock.Close()
	})
	return l.err
}

// Listen claims the Host endpoint of p. The startup lock serializes
// concurrent starts: the loser gets ErrRunning. A socket left by a dead
// Host is removed only after it fails a liveness check under the lock.
func Listen(p Paths) (*Listener, error) {
	if err := privateDir(p.RunDir); err != nil {
		return nil, err
	}
	lock, err := os.OpenFile(p.Lock, os.O_CREATE|os.O_RDWR, 0o600)
	if err != nil {
		return nil, err
	}
	if err := lockFile(lock); err != nil {
		lock.Close()
		if errors.Is(err, errLocked) {
			return nil, ErrRunning
		}
		return nil, err
	}
	fail := func(err error) (*Listener, error) {
		unlockFile(lock)
		lock.Close()
		return nil, err
	}
	if st, err := os.Lstat(p.Socket); err == nil {
		if st.IsDir() || !isSocket(st) {
			return fail(fmt.Errorf("%s exists and is not a socket: remove it", p.Socket))
		}
		if _, err := Ping(p, 500*time.Millisecond); err == nil {
			return fail(ErrRunning)
		}
		if err := os.Remove(p.Socket); err != nil {
			return fail(err)
		}
	}
	ln, err := net.Listen("unix", p.Socket)
	if err != nil {
		return fail(err)
	}
	if err := os.Chmod(p.Socket, 0o600); err != nil {
		ln.Close()
		os.Remove(p.Socket)
		return fail(err)
	}
	return &Listener{Listener: ln, paths: p, lock: lock}, nil
}

// dial connects and exchanges the hello.
func dial(p Paths, hello Hello, timeout time.Duration) (net.Conn, *bufio.Reader, HelloReply, error) {
	if err := checkPrivateDir(p.RunDir); err != nil {
		return nil, nil, HelloReply{}, err
	}
	nc, err := net.DialTimeout("unix", p.Socket, timeout)
	if err != nil {
		return nil, nil, HelloReply{}, ErrNotRunning
	}
	hello.Proto = ProtocolVersion
	nc.SetDeadline(time.Now().Add(timeout))
	if _, err := nc.Write(append(acp.Encode(hello), '\n')); err != nil {
		nc.Close()
		return nil, nil, HelloReply{}, err
	}
	br := bufio.NewReaderSize(nc, 64<<10)
	line, err := acp.ReadLine(br, 64<<10)
	if err != nil {
		nc.Close()
		return nil, nil, HelloReply{}, fmt.Errorf("Local Host hello: %w", err)
	}
	var rep HelloReply
	if err := json.Unmarshal(line, &rep); err != nil || rep.Proto == 0 {
		nc.Close()
		return nil, nil, HelloReply{}, fmt.Errorf("Local Host sent a bad hello")
	}
	nc.SetDeadline(time.Time{})
	return nc, br, rep, nil
}

// Ping checks that a Host answers and returns its version.
func Ping(p Paths, timeout time.Duration) (HelloReply, error) {
	nc, _, rep, err := dial(p, Hello{Op: "ping"}, timeout)
	if err != nil {
		return HelloReply{}, err
	}
	nc.Close()
	if !rep.OK {
		return rep, errors.New(rep.Error)
	}
	return rep, nil
}

// Stop asks the Host to exit; it refuses while sessions are live.
func Stop(p Paths) (HelloReply, error) {
	nc, _, rep, err := dial(p, Hello{Op: "stop"}, 5*time.Second)
	if err != nil {
		return HelloReply{}, err
	}
	nc.Close()
	if !rep.OK {
		return rep, errors.New(rep.Error)
	}
	return rep, nil
}

// Connect opens an ACP connection to the Host of p, starting one with
// start when none answers. Concurrent callers converge on one Host.
func Connect(p Paths, version, agent string, start func() error) (net.Conn, *bufio.Reader, error) {
	hello := Hello{Version: version, Op: "acp", Agent: agent}
	try := func() (net.Conn, *bufio.Reader, error) {
		nc, br, rep, err := dial(p, hello, 5*time.Second)
		if err != nil {
			return nil, nil, err
		}
		if !rep.OK {
			nc.Close()
			if rep.Proto != ProtocolVersion || rep.Version != version {
				return nil, nil, &VersionError{Running: rep.Version, Mine: version}
			}
			return nil, nil, errors.New("Local Host: " + rep.Error)
		}
		return nc, br, nil
	}
	nc, br, err := try()
	if !errors.Is(err, ErrNotRunning) || start == nil {
		return nc, br, err
	}
	if err := start(); err != nil {
		return nil, nil, fmt.Errorf("start Local Host: %w", err)
	}
	deadline := time.Now().Add(10 * time.Second)
	for {
		nc, br, err = try()
		if !errors.Is(err, ErrNotRunning) || time.Now().After(deadline) {
			return nc, br, err
		}
		time.Sleep(50 * time.Millisecond)
	}
}

// StartDetached runs `exe args...` as an auto-started Host that outlives
// this process, logging to p.LogPath().
func StartDetached(p Paths, exe string, args ...string) error {
	if err := os.MkdirAll(p.State, 0o700); err != nil {
		return err
	}
	logf, err := os.OpenFile(p.LogPath(), os.O_CREATE|os.O_WRONLY|os.O_APPEND, 0o600)
	if err != nil {
		return err
	}
	defer logf.Close()
	cmd := exec.Command(exe, args...)
	cmd.Stdout, cmd.Stderr = logf, logf
	cmd.Stdin = nil
	detach(cmd)
	if err := cmd.Start(); err != nil {
		return err
	}
	return cmd.Process.Release()
}

// Pipe relays ACP between stdio and a Host connection until either side
// ends: stdin EOF closes the connection's write side, and the Host's close
// ends the relay.
func Pipe(nc net.Conn, br *bufio.Reader, stdin io.Reader, stdout io.Writer) error {
	done := make(chan error, 1)
	go func() {
		_, err := io.Copy(stdout, br)
		done <- err
	}()
	go func() {
		io.Copy(nc, stdin)
		if cw, ok := nc.(interface{ CloseWrite() error }); ok {
			cw.CloseWrite()
		} else {
			nc.Close()
		}
	}()
	err := <-done
	nc.Close()
	return err
}
