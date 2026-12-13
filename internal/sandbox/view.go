package sandbox

import (
	"path/filepath"
	"regexp"
	"strings"

	"github.com/yama-lei/sub2agent/internal/drivers"
)

// StageView is where a session's staged attachments appear in the sandbox.
const StageView = "/tmp/attachments"

// View is where a session's own directories appear inside the sandbox
// (dev-docs/spec.md §10.3 "Stable device per account"): every session of an
// account sees the same HOME, cwd and hostname, whatever temp dirs back them
// on the host. The zero View (engine "none") shows the host paths as they are.
type View struct {
	// Hostname is the sandbox's uts hostname; "" keeps the host's.
	Hostname string
	maps     [][2]string // {host dir, sandbox dir}, longest host dir first
}

// SessionView binds the session's account home at home, its shadow at
// home/project and its stage dir at StageView.
func SessionView(home, hostHome, hostWork, hostStage, project, hostname string) View {
	v := View{Hostname: hostname}
	for _, m := range [][2]string{
		{hostWork, filepath.Join(home, project)},
		{hostStage, StageView},
		{hostHome, home},
	} {
		if m[0] != "" {
			v.maps = append(v.maps, [2]string{filepath.Clean(m[0]), m[1]})
		}
	}
	for i := 1; i < len(v.maps); i++ {
		for j := i; j > 0 && len(v.maps[j][0]) > len(v.maps[j-1][0]); j-- {
			v.maps[j], v.maps[j-1] = v.maps[j-1], v.maps[j]
		}
	}
	return v
}

// Path is where the host path p appears inside the sandbox.
func (v View) Path(p string) string {
	for _, m := range v.maps {
		if p == m[0] {
			return m[1]
		}
		if strings.HasPrefix(p, m[0]+"/") {
			return m[1] + p[len(m[0]):]
		}
	}
	return p
}

// sandboxDir is the sandbox dir a host dir is bound at, if it is remapped.
func (v View) sandboxDir(host string) (string, bool) {
	host = filepath.Clean(host)
	for _, m := range v.maps {
		if m[0] == host {
			return m[1], true
		}
	}
	return "", false
}

// rewrite replaces every host dir inside s (an argument, an env value, a
// PATH list) with its sandbox dir. A match must end the name: the host dir
// followed by a letter is some other path.
func (v View) rewrite(s string) string {
	for _, m := range v.maps {
		var b strings.Builder
		rest := s
		for {
			i := strings.Index(rest, m[0])
			if i < 0 {
				b.WriteString(rest)
				break
			}
			end := i + len(m[0])
			if end < len(rest) && isNameByte(rest[end]) {
				b.WriteString(rest[:end])
				rest = rest[end:]
				continue
			}
			b.WriteString(rest[:i])
			b.WriteString(m[1])
			rest = rest[end:]
		}
		s = b.String()
	}
	return s
}

func isNameByte(c byte) bool {
	return c == '.' || c == '_' || c == '-' || c >= '0' && c <= '9' || c >= 'a' && c <= 'z' || c >= 'A' && c <= 'Z'
}

var projectBad = regexp.MustCompile(`[^A-Za-z0-9._-]+`)

// ProjectName is the shadow's directory name for the client cwd: its base
// name with other characters as '-', or "project" when nothing usable is
// left or it would be a dot dir.
func ProjectName(clientCwd string) string {
	p := strings.TrimRight(strings.ReplaceAll(clientCwd, `\`, "/"), "/")
	p = projectBad.ReplaceAllString(p[strings.LastIndex(p, "/")+1:], "-")
	if strings.Trim(p, "-") == "" || strings.HasPrefix(p, ".") {
		return "project"
	}
	return p
}

// apply is spec as the CLI must get it inside the sandbox: arguments, env
// values and workdir with the session's host dirs replaced. The binary is
// left alone (it is bound at its real path).
func (v View) apply(spec *drivers.LaunchSpec) *drivers.LaunchSpec {
	if len(v.maps) == 0 {
		return spec
	}
	out := *spec
	out.Args = make([]string, len(spec.Args))
	for i, a := range spec.Args {
		out.Args[i] = v.rewrite(a)
	}
	out.Env = make(map[string]string, len(spec.Env))
	for k, val := range spec.Env {
		out.Env[k] = v.rewrite(val)
	}
	out.WorkDir = v.Path(spec.WorkDir)
	return &out
}
