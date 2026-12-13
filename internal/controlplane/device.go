package controlplane

import (
	"context"
	"crypto/rand"
	"encoding/hex"
	"encoding/json"
	"fmt"
	"time"
)

// Device is the one machine an account appears to run on, whoever uses it
// (dev-docs/spec.md §10.3 "Stable device per account"). Its ids are random
// and not secret; the sandbox seeds them where each CLI keeps its own.
type Device struct {
	Hostname   string `json:"hostname"`    // the sandbox's uts hostname
	UserID     string `json:"user_id"`     // Claude Code .claude.json userID (64 hex)
	MachineID  string `json:"machine_id"`  // Claude Code .claude.json machineID (64 hex)
	InstallID  string `json:"install_id"`  // codex / agy installation_id (UUID v4)
	FirstStart string `json:"first_start"` // Claude Code firstStartTime (ISO, ms, UTC)
}

// NewDevice makes a device with fresh random ids, first started now.
func NewDevice() (*Device, error) {
	b := make([]byte, 3+32+32+16)
	if _, err := rand.Read(b); err != nil {
		return nil, err
	}
	u := b[67:83]
	u[6] = u[6]&0x0f | 0x40
	u[8] = u[8]&0x3f | 0x80
	x := hex.EncodeToString(u)
	return &Device{
		Hostname:   "dev-" + hex.EncodeToString(b[:3]),
		UserID:     hex.EncodeToString(b[3:35]),
		MachineID:  hex.EncodeToString(b[35:67]),
		InstallID:  x[:8] + "-" + x[8:12] + "-" + x[12:16] + "-" + x[16:20] + "-" + x[20:],
		FirstStart: time.Now().UTC().Format("2006-01-02T15:04:05.000Z"),
	}, nil
}

func (d *Device) complete() bool {
	return d.Hostname != "" && d.UserID != "" && d.MachineID != "" && d.InstallID != "" && d.FirstStart != ""
}

// accountDevice returns the account's device, creating it on first use.
// The write only lands while the column is still empty, so concurrent
// first leases all read back the one that won.
func (p *SQLiteProvider) accountDevice(ctx context.Context, accountID string) (*Device, error) {
	read := func() (*Device, error) {
		var raw string
		if err := p.db.QueryRowContext(ctx, `SELECT device FROM accounts WHERE id = ?`, accountID).Scan(&raw); err != nil {
			return nil, err
		}
		if raw == "" {
			return nil, nil
		}
		var d Device
		if err := json.Unmarshal([]byte(raw), &d); err != nil || !d.complete() {
			return nil, fmt.Errorf("controlplane: account %s has a malformed device record", accountID)
		}
		return &d, nil
	}
	if d, err := read(); d != nil || err != nil {
		return d, err
	}
	d, err := NewDevice()
	if err != nil {
		return nil, err
	}
	b, err := json.Marshal(d)
	if err != nil {
		return nil, err
	}
	if _, err := p.db.ExecContext(ctx, `UPDATE accounts SET device = ? WHERE id = ? AND device = ''`, string(b), accountID); err != nil {
		return nil, err
	}
	if d, err := read(); d != nil || err != nil {
		return d, err
	}
	return nil, fmt.Errorf("controlplane: account %s: device record not stored", accountID)
}
