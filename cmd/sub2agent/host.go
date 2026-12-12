package main

import (
	"flag"
	"fmt"
	"io"
	"os"
	"os/exec"
	"os/signal"
	"path/filepath"
	"strings"
	"syscall"
	"time"

	"github.com/yama-lei/sub2agent/internal/config"
	"github.com/yama-lei/sub2agent/internal/host"
)

// hostIdleExit is how long an auto-started Host waits with no client and
// no live session before it exits (spec §13.4).
const hostIdleExit = 60 * time.Second

// runHost runs or manages the Local Host of a config:
//
//	sub host [--foreground]   serve in this process
//	sub host --auto           serve, exiting when idle (started by `sub acp`)
//	sub host status|stop
func runHost(prog string, args []string) {
	fs := flag.NewFlagSet("host", flag.ExitOnError)
	fs.SetOutput(os.Stderr)
	cfgPath := fs.String("config", config.DefaultClientPath(), "path to config.toml")
	auto := fs.Bool("auto", false, "exit after 60s with no client and no session")
	_ = fs.Bool("foreground", true, "serve in this process (the default)")
	op := ""
	if len(args) > 0 && !strings.HasPrefix(args[0], "-") {
		op, args = args[0], args[1:]
	}
	_ = fs.Parse(args)
	if op == "" && fs.NArg() > 0 {
		op = fs.Arg(0)
	}
	fail := func(err error) {
		fmt.Fprintf(os.Stderr, "%s host: %v\n", prog, err)
		os.Exit(1)
	}
	paths, err := host.PathsFor(*cfgPath)
	if err != nil {
		fail(err)
	}
	switch op {
	case "status":
		rep, err := host.Ping(paths, 2*time.Second)
		if err != nil {
			fail(err)
		}
		fmt.Printf("Local Host %s: running, %d live session(s), socket %s\n", rep.Version, rep.Live, paths.Socket)
		return
	case "stop":
		if _, err := host.Stop(paths); err != nil {
			fail(err)
		}
		fmt.Println("Local Host stopped")
		return
	case "":
	default:
		fail(fmt.Errorf("unknown command %q (want status or stop)", op))
	}
	if _, err := config.LoadClient(*cfgPath); err != nil {
		fail(err)
	}
	ln, err := host.Listen(paths)
	if err != nil {
		fail(err)
	}
	idx, err := host.OpenIndex(paths.IndexPath())
	if err != nil {
		ln.Close()
		fail(err)
	}
	var logw io.Writer = os.Stderr
	h := host.New(host.Options{
		Version:    version,
		LoadConfig: func() (config.ClientConfig, error) { return config.LoadClient(*cfgPath) },
		Index:      idx,
		Log:        logw,
		LookPath:   exec.LookPath,
	})
	stop := make(chan struct{})
	sig := make(chan os.Signal, 1)
	signal.Notify(sig, os.Interrupt, syscall.SIGTERM)
	go func() { <-sig; close(stop) }()
	opts := host.ServeOptions{}
	if *auto {
		opts.IdleExit = hostIdleExit
	}
	fmt.Fprintf(logw, "%s Local Host %s listening on %s (pid %d)\n", time.Now().Format(time.RFC3339), version, paths.Socket, os.Getpid())
	err = h.Serve(ln, stop, opts)
	ln.Close()
	if err != nil {
		fail(err)
	}
}

// runLocalACP relays ACP between stdio and the Local Host, starting one
// when none runs, with agent as the connection's default agent.
func runLocalACP(prog, cfgPath, agent string) {
	paths, err := host.PathsFor(cfgPath)
	if err != nil {
		fmt.Fprintf(os.Stderr, "%s acp: %v\n", prog, err)
		os.Exit(1)
	}
	start := func() error {
		exe, err := os.Executable()
		if err != nil {
			return err
		}
		abs, err := filepath.Abs(cfgPath)
		if err != nil {
			return err
		}
		return host.StartDetached(paths, exe, "host", "--auto", "--config", abs)
	}
	nc, br, err := host.Connect(paths, version, agent, start)
	if err != nil {
		fmt.Fprintf(os.Stderr, "%s acp: %v\n", prog, err)
		os.Exit(1)
	}
	if err := host.Pipe(nc, br, os.Stdin, os.Stdout); err != nil {
		fmt.Fprintf(os.Stderr, "%s acp: %v\n", prog, err)
		os.Exit(1)
	}
}
