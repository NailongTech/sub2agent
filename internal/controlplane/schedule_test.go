package controlplane

import (
	"context"
	"testing"
	"time"

	"github.com/yama-lei/sub2agent/internal/proto"
)

func addPool(t *testing.T, p *SQLiteProvider, n, slots int) []string {
	t.Helper()
	var ids []string
	for i := range n {
		id, err := p.AddAccount(context.Background(), AddAccountParams{Agent: "claude", Name: "c-" + string(rune('a'+i)), MaxConcurrency: slots, Priority: 100})
		if err != nil {
			t.Fatal(err)
		}
		ids = append(ids, id)
	}
	return ids
}

func leaseOne(t *testing.T, p *SQLiteProvider) *AccountLease {
	t.Helper()
	l, err := p.AcquireLease(context.Background(), LeaseRequest{Agent: "claude"})
	if err != nil {
		t.Fatal(err)
	}
	return l
}

// Three sessions over two idle accounts of the same priority all landed on
// the first one until its slots were gone.
func TestSessionsSpreadOverAccountsOfOnePriority(t *testing.T) {
	p := openTestStore(t)
	addPool(t, p, 2, 3)
	got := map[string]int{}
	for range 4 {
		got[leaseOne(t, p).AccountID]++
	}
	for id, n := range got {
		if n != 2 {
			t.Fatalf("account %s holds %d of 4 sessions: %v", id, n, got)
		}
	}
}

// New sessions kept going to an account whose allowance was known to be
// spent while another one of the pool had plenty.
func TestSpentAccountIsLeasedLastUntilItsReset(t *testing.T) {
	ctx := context.Background()
	p := openTestStore(t)
	ids := addPool(t, p, 2, 1)
	first := leaseOne(t, p)
	_ = p.ReleaseLease(ctx, first.LeaseID, ReleaseNormal)
	other := ids[0]
	if other == first.AccountID {
		other = ids[1]
	}
	spent := func(reset time.Time) {
		t.Helper()
		if err := p.SaveQuota(ctx, first.AccountID, []proto.QuotaWindow{{Name: "5h", UsedPercent: 100, ResetsAt: reset.Unix()}}, "", time.Now()); err != nil {
			t.Fatal(err)
		}
	}
	spent(time.Now().Add(time.Hour))
	l := leaseOne(t, p)
	if l.AccountID != other {
		t.Fatal("leased the spent account while another was free")
	}
	// The reading may be out of date: with nothing else free it still serves.
	if last := leaseOne(t, p); last.AccountID != first.AccountID {
		t.Fatalf("leased %s, want the spent account as the last resort", last.AccountID)
	}
	// A window past its reset says nothing any more.
	p = openTestStore(t)
	addPool(t, p, 2, 1)
	first = leaseOne(t, p)
	_ = p.ReleaseLease(ctx, first.LeaseID, ReleaseNormal)
	spent(time.Now().Add(-time.Minute))
	if l := leaseOne(t, p); l.AccountID != first.AccountID {
		t.Fatal("a reading from before the reset still counted")
	}
}

// Priority still decides between accounts with allowance left.
func TestPriorityComesBeforeLoad(t *testing.T) {
	ctx := context.Background()
	p := openTestStore(t)
	addPool(t, p, 1, 5)
	high, err := p.AddAccount(ctx, AddAccountParams{Agent: "claude", Name: "high", MaxConcurrency: 2, Priority: 200})
	if err != nil {
		t.Fatal(err)
	}
	for range 2 {
		if l := leaseOne(t, p); l.AccountID != high {
			t.Fatalf("leased %s, want the high priority account", l.AccountID)
		}
	}
}
