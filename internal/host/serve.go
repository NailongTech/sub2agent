package host

import (
	"bufio"
	"bytes"
	"encoding/json"
	"errors"
	"io"
	"net"
	"sync"
	"time"

	"github.com/yama-lei/sub2agent/internal/acp"
)

// ServeOptions control a Host's serving loop.
type ServeOptions struct {
	// IdleExit ends the Host after this long with no client and no live
	// session; zero keeps it running.
	IdleExit time.Duration
}

// Serve accepts clients on ln until stop is closed, a client asks the
// Host to stop, or the Host stays idle for opts.IdleExit. It ends every
// session before returning.
func (h *Host) Serve(ln net.Listener, stop <-chan struct{}, opts ServeOptions) error {
	quit := make(chan struct{})
	var once sync.Once
	end := func() { once.Do(func() { close(quit) }) }
	go func() {
		select {
		case <-stop:
		case <-quit:
		}
		end()
		ln.Close()
	}()
	if opts.IdleExit > 0 {
		go func() {
			t := time.NewTicker(min(opts.IdleExit/4+time.Millisecond, time.Second))
			defer t.Stop()
			for {
				select {
				case <-quit:
					return
				case <-t.C:
					if h.idleFor() >= opts.IdleExit {
						h.logf("idle for %s: exiting", opts.IdleExit)
						end()
						return
					}
				}
			}
		}()
	}
	var wg sync.WaitGroup
	var err error
	for {
		nc, aerr := ln.Accept()
		if aerr != nil {
			select {
			case <-quit:
			default:
				err = aerr
				end()
			}
			break
		}
		wg.Add(1)
		go func() {
			defer wg.Done()
			h.handle(nc, end)
		}()
	}
	h.shutdown()
	wg.Wait()
	return err
}

// handle runs one client connection: the hello, then ACP lines.
func (h *Host) handle(nc net.Conn, stopHost func()) {
	defer nc.Close()
	br := bufio.NewReaderSize(nc, 64<<10)
	nc.SetReadDeadline(time.Now().Add(10 * time.Second))
	line, err := acp.ReadLine(br, 64<<10)
	if err != nil {
		return
	}
	nc.SetReadDeadline(time.Time{})
	reply := func(r HelloReply) {
		r.Proto, r.Version = ProtocolVersion, h.opts.Version
		nc.SetWriteDeadline(time.Now().Add(5 * time.Second))
		nc.Write(append(acp.Encode(r), '\n'))
		nc.SetWriteDeadline(time.Time{})
	}
	var hello Hello
	if json.Unmarshal(line, &hello) != nil || hello.Proto == 0 {
		reply(HelloReply{Error: "expected a sub2agent Host hello"})
		return
	}
	switch hello.Op {
	case "ping":
		reply(HelloReply{OK: true, Live: h.liveCount()})
		return
	case "stop":
		if n := h.liveCount(); n > 0 {
			reply(HelloReply{Error: "sessions are live: close them first", Live: n})
			return
		}
		reply(HelloReply{OK: true})
		h.logf("stop requested")
		stopHost()
		return
	case "acp":
	default:
		reply(HelloReply{Error: "unknown op " + hello.Op})
		return
	}
	if hello.Proto != ProtocolVersion || hello.Version != h.opts.Version {
		reply(HelloReply{Error: "version mismatch"})
		return
	}
	reply(HelloReply{OK: true})

	c := h.attach(hello.Agent)
	defer h.release(c)
	go c.out.run(func(b []byte) error {
		_, err := nc.Write(append(b, '\n'))
		return err
	})
	go func() {
		// A client cut off for falling behind loses its socket too.
		<-c.out.done
		nc.Close()
	}()
	for {
		line, err := acp.ReadLine(br, acp.MaxMessageBytes)
		if b := bytes.TrimSpace(line); len(b) > 0 {
			h.fromClient(c, b)
		}
		if err != nil {
			if !errors.Is(err, io.EOF) {
				h.logf("client: %v", err)
			}
			break
		}
	}
	// Flush what is queued (replies to the last requests), then close.
	h.release(c)
	select {
	case <-c.out.done:
	case <-time.After(5 * time.Second):
	}
}
