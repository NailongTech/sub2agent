package server

import (
	"log"

	"github.com/yama-lei/sub2agent/internal/controlplane"
	"github.com/yama-lei/sub2agent/internal/sandbox"
)

// leaseDevice is the device the leased account appears to run on
// (dev-docs/spec.md §10.3 "Stable device per account"). A provider that
// keeps none gets a throwaway device for this run, logged, so the CLI still
// sees one consistent machine within it.
func leaseDevice(lease *controlplane.AccountLease) *controlplane.Device {
	if lease.Device == nil {
		d, err := controlplane.NewDevice()
		if err != nil {
			log.Printf("account %s: no device: %v", lease.AccountID, err)
			return nil
		}
		log.Printf("account %s: the control plane keeps no device for it; this run gets a throwaway one", lease.AccountID)
		lease.Device = d
	}
	return lease.Device
}

// sandboxView is where a run's dirs appear to its CLI: the account home at
// [sandbox] home, the workspace at <home>/<project of cwd>, staged files at
// sandbox.StageView, under the device's hostname. Engine "none" cannot
// remap, so its CLI sees the host paths.
func (g *Gateway) sandboxView(dev *controlplane.Device, accountHome, workDir, stageDir, cwd string) sandbox.View {
	if g.cfg.Sandbox.Engine != "bwrap" {
		return sandbox.View{}
	}
	home := g.cfg.Sandbox.Home
	if home == "" {
		home = "/home/dev"
	}
	host := ""
	if dev != nil {
		host = dev.Hostname
	}
	return sandbox.SessionView(home, accountHome, workDir, stageDir, sandbox.ProjectName(cwd), host)
}
