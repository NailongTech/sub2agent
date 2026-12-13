package controlplane

import (
	"context"
	"path/filepath"
	"regexp"
	"sync"
	"testing"

	"github.com/yama-lei/sub2agent/internal/crypto"
)

func openDeviceTestProvider(t *testing.T) *SQLiteProvider {
	t.Helper()
	dir := t.TempDir()
	box, err := crypto.LoadOrCreateMasterKey("", filepath.Join(dir, "master.key"))
	if err != nil {
		t.Fatal(err)
	}
	p, err := OpenSQLite(filepath.Join(dir, "sub2agent.db"), box)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { p.Close() })
	return p
}

// TestAccountKeepsOneDeviceAcrossLeases pins a live failure: every session
// ran in a fresh HOME, so Claude Code minted a new userID and machineID
// (and codex a new installation_id) each time, and one account looked like
// a new machine on every session. Its leases must now carry one device.
func TestAccountKeepsOneDeviceAcrossLeases(t *testing.T) {
	ctx := context.Background()
	p := openDeviceTestProvider(t)
	acc, err := p.AddAccount(ctx, AddAccountParams{Agent: "claude", Name: "c1", MaxConcurrency: 4,
		Credentials: map[string][]byte{".claude/.credentials.json": []byte(`{}`)}})
	if err != nil {
		t.Fatal(err)
	}

	first, err := p.AcquireLease(ctx, LeaseRequest{Agent: "claude"})
	if err != nil {
		t.Fatal(err)
	}
	d := first.Device
	if d == nil {
		t.Fatal("lease carries no device")
	}
	hex64 := regexp.MustCompile(`^[0-9a-f]{64}$`)
	uuid4 := regexp.MustCompile(`^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$`)
	if !hex64.MatchString(d.UserID) || !hex64.MatchString(d.MachineID) || d.UserID == d.MachineID {
		t.Errorf("user/machine id = %q / %q", d.UserID, d.MachineID)
	}
	if !uuid4.MatchString(d.InstallID) {
		t.Errorf("install id = %q", d.InstallID)
	}
	if !regexp.MustCompile(`^dev-[0-9a-f]{6}$`).MatchString(d.Hostname) {
		t.Errorf("hostname = %q", d.Hostname)
	}
	if !regexp.MustCompile(`^\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d\.\d{3}Z$`).MatchString(d.FirstStart) {
		t.Errorf("first start = %q", d.FirstStart)
	}
	_ = p.ReleaseLease(ctx, first.LeaseID, ReleaseNormal)

	again, err := p.AcquireLease(ctx, LeaseRequest{Agent: "claude"})
	if err != nil {
		t.Fatal(err)
	}
	_ = p.ReleaseLease(ctx, again.LeaseID, ReleaseNormal)
	quota, err := p.LeaseAccount(ctx, acc)
	if err != nil {
		t.Fatal(err)
	}
	_ = p.ReleaseLease(ctx, quota.LeaseID, ReleaseNormal)
	for name, l := range map[string]*AccountLease{"second lease": again, "quota lease": quota} {
		if l.Device == nil || *l.Device != *d {
			t.Errorf("%s device = %+v, want %+v", name, l.Device, d)
		}
	}
}

// Concurrent first leases of one account must agree on its device.
func TestConcurrentFirstLeasesShareOneDevice(t *testing.T) {
	ctx := context.Background()
	p := openDeviceTestProvider(t)
	if _, err := p.AddAccount(ctx, AddAccountParams{Agent: "codex", Name: "x1", MaxConcurrency: 8}); err != nil {
		t.Fatal(err)
	}
	var wg sync.WaitGroup
	devs := make([]*Device, 8)
	for i := range devs {
		wg.Add(1)
		go func(i int) {
			defer wg.Done()
			l, err := p.AcquireLease(ctx, LeaseRequest{Agent: "codex"})
			if err != nil {
				t.Error(err)
				return
			}
			devs[i] = l.Device
		}(i)
	}
	wg.Wait()
	for i, d := range devs {
		if d == nil || *d != *devs[0] {
			t.Fatalf("lease %d device = %+v, want %+v", i, d, devs[0])
		}
	}
}
