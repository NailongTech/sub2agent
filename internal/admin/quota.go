package admin

import (
	"context"
	"log"
	"net/http"
	"slices"
	"time"

	"github.com/yama-lei/sub2agent/internal/controlplane"
	"github.com/yama-lei/sub2agent/internal/drivers"
	"github.com/yama-lei/sub2agent/internal/proto"
)

// The quota pages: what each account has left of its vendor's allowance
// (dev-docs/spec.md §3.6, §3.8). The portal only shows readings the
// gateway stored, and asks the gateway for a new one.

// Quotas is what those pages read; controlplane's SQLiteProvider is one.
type Quotas interface {
	AccountQuotas(ctx context.Context) ([]controlplane.AccountQuota, error)
	QuotaHistory(ctx context.Context, accountID string, since time.Time) ([]controlplane.QuotaPoint, error)
}

// QuotaReader is the gateway's side: it runs an account's own CLI to read
// its quota now.
type QuotaReader interface {
	// Read starts the reads of one agent's accounts, of one account, or,
	// both empty, of all. It says how many accounts that is (0: no such
	// account) and does not wait for them.
	Read(ctx context.Context, agent, accountID string) (int, error)
	// Reading lists the accounts being read now.
	Reading() map[string]bool
}

type quotaView struct {
	AccountID string              `json:"account_id,omitempty"`
	Account   string              `json:"account"`
	Agent     string              `json:"agent"`
	ReadAt    int64               `json:"read_at,omitempty"`
	TriedAt   int64               `json:"tried_at,omitempty"`
	Error     string              `json:"error,omitempty"`
	Reading   bool                `json:"reading,omitempty"`
	Windows   []proto.QuotaWindow `json:"windows"`
}

func (s *Server) quotas(w http.ResponseWriter) (Quotas, bool) {
	qs, ok := s.store.(Quotas)
	if !ok {
		writeErr(w, http.StatusNotFound, "this server keeps no quota")
	}
	return qs, ok
}

// quotaList is the last reading of each account. A user gets those of the
// agents they may run, unnamed, as GET /v1/quota gives them.
func (s *Server) quotaList(admin bool) authedHandler {
	return func(w http.ResponseWriter, r *http.Request, userID string) {
		qs, ok := s.quotas(w)
		if !ok {
			return
		}
		u, err := s.store.User(r.Context(), userID)
		if err != nil {
			writeErr(w, http.StatusUnauthorized, "sign in")
			return
		}
		all, err := qs.AccountQuotas(r.Context())
		if err != nil {
			s.failed(w, "quota", err)
			return
		}
		allowed := u.AllowedAgents
		var reading map[string]bool
		if admin {
			allowed = nil
			if s.Quota != nil {
				reading = s.Quota.Reading()
			}
		}
		out := []quotaView{}
		for _, a := range controlplane.VisibleQuotas(all, allowed, admin, drivers.QuotaReadable) {
			out = append(out, quotaView{AccountID: a.AccountID, Account: a.Name, Agent: a.Agent, ReadAt: a.ReadAt, TriedAt: a.TriedAt,
				Error: a.Error, Reading: admin && reading[a.AccountID], Windows: a.Windows})
		}
		writeJSON(w, map[string]any{"accounts": out, "can_read": admin && s.Quota != nil, "now": time.Now().Unix()})
	}
}

// readQuota starts reading quotas now. The page follows the reads through
// quotaList's reading mark.
func (s *Server) readQuota(w http.ResponseWriter, r *http.Request, adminID string) {
	var in struct {
		Agent     string `json:"agent"`
		AccountID string `json:"account_id"`
	}
	if !readJSON(w, r, &in) {
		return
	}
	if s.Quota == nil {
		writeErr(w, http.StatusNotFound, "no gateway runs beside this portal to read quotas")
		return
	}
	n, err := s.Quota.Read(r.Context(), in.Agent, in.AccountID)
	if err != nil {
		s.failed(w, "quota read", err)
		return
	}
	if n == 0 {
		writeErr(w, http.StatusNotFound, "no active account with a quota to read")
		return
	}
	log.Printf("admin: user %s reads the quota of %d account(s)", adminID, n)
	writeJSON(w, map[string]any{"accounts": n})
}

func (s *Server) quotaHistory(w http.ResponseWriter, r *http.Request, _ string) {
	qs, ok := s.quotas(w)
	if !ok {
		return
	}
	days, ok := queryInt(w, r, "days", 7, 1, proto.UsageMaxDays)
	if !ok {
		return
	}
	id := r.URL.Query().Get("account_id")
	accs, err := s.store.ListAccounts(r.Context())
	if err != nil {
		s.failed(w, "quota history", err)
		return
	}
	if !slices.ContainsFunc(accs, func(a controlplane.AccountSummary) bool { return a.ID == id }) {
		writeErr(w, http.StatusNotFound, "no such account")
		return
	}
	now := time.Now()
	since := now.AddDate(0, 0, -days)
	points, err := qs.QuotaHistory(r.Context(), id, since)
	if err != nil {
		s.failed(w, "quota history", err)
		return
	}
	writeJSON(w, map[string]any{"points": points, "since": since.Unix(), "now": now.Unix()})
}
