package host

import (
	"os/exec"
	"sort"

	"github.com/yama-lei/sub2agent/internal/config"
)

// SourceLocal marks agents Local Host runs on this machine.
const SourceLocal = "local"

// Agent is one agent Local Host can start.
type Agent struct {
	ID        string // public id, "local:<name>"
	Name      string
	Source    string
	Harness   string
	Command   []string
	Env       map[string]string
	Translate string
	Prompt    PromptCaps
	Available bool
	Reason    string // why the agent is unavailable
}

// PromptCaps are the prompt contents an agent accepts beyond text.
type PromptCaps struct {
	Image           bool `json:"image"`
	Audio           bool `json:"audio"`
	EmbeddedContext bool `json:"embeddedContext"`
}

// LookPath finds a program; tests replace it.
type LookPath func(string) (string, error)

// LocalAgents lists the agents of cfg: the built-in claude and codex
// drivers, then [[local.agents]], where an entry with a built-in id
// replaces that driver. Every agent is listed; Available says whether its
// program was found.
func LocalAgents(cfg config.LocalConfig, look LookPath) []Agent {
	if look == nil {
		look = exec.LookPath
	}
	byID := map[string]Agent{}
	byID["claude"] = claudeAgent(look)
	byID["codex"] = codexAgent(look)
	for _, id := range []string{"pi", "omp"} {
		a := Agent{ID: "local:" + id, Name: id, Source: SourceLocal, Harness: id, Prompt: PromptCaps{Image: true, EmbeddedContext: true}}
		if id == "omp" {
			a.Name = "oh-my-pi"
			if bin, err := look("omp"); err == nil {
				a.Command = []string{bin, "acp"}
				a.Available = true
			} else {
				a.Reason = "omp is not installed"
			}
		} else if adapter, err := look("pi-acp"); err != nil {
			a.Reason = "pi-acp is not installed"
		} else if pi, err := look("pi"); err != nil {
			a.Reason = "pi is not installed"
		} else {
			a.Command = []string{adapter}
			a.Env = map[string]string{"PI_ACP_PI_COMMAND": pi, "PI_ACP_ENABLE_EMBEDDED_CONTEXT": "true"}
			a.Available = true
		}
		byID[id] = a
	}
	for _, c := range cfg.Agents {
		a := Agent{
			ID: "local:" + c.ID, Name: c.Name, Source: SourceLocal, Harness: c.ID,
			Command: append([]string(nil), c.Command...), Env: c.Env, Translate: c.Translate,
		}
		if b, ok := byID[c.ID]; ok {
			a.Harness = b.Harness
			if a.Name == "" {
				a.Name = b.Name
			}
		}
		if a.Name == "" {
			a.Name = c.ID
		}
		for _, p := range c.Prompt {
			switch p {
			case "image":
				a.Prompt.Image = true
			case "audio":
				a.Prompt.Audio = true
			case "embedded_context":
				a.Prompt.EmbeddedContext = true
			}
		}
		switch {
		case c.Disabled:
			a.Reason = "disabled in config.toml"
		case len(a.Command) == 0:
			a.Reason = "no command configured"
		default:
			if p, err := look(a.Command[0]); err != nil {
				a.Reason = a.Command[0] + " is not installed"
			} else {
				a.Command[0] = p
				a.Available = true
			}
		}
		byID[c.ID] = a
	}
	out := make([]Agent, 0, len(byID))
	for _, a := range byID {
		out = append(out, a)
	}
	sort.Slice(out, func(i, j int) bool { return out[i].ID < out[j].ID })
	return out
}

// claudeAgent runs claude-agent-acp, which drives the user's own claude
// through the Agent SDK.
func claudeAgent(look LookPath) Agent {
	a := Agent{
		ID: "local:claude", Name: "Claude Code", Source: SourceLocal, Harness: "claude",
		Prompt: PromptCaps{Image: true, EmbeddedContext: true},
	}
	acpBin, err := look("claude-agent-acp")
	if err != nil {
		a.Reason = "claude-agent-acp is not installed: npm install -g @agentclientprotocol/claude-agent-acp"
		return a
	}
	a.Command = []string{acpBin}
	if claude, err := look("claude"); err == nil {
		a.Env = map[string]string{"CLAUDE_CODE_EXECUTABLE": claude}
	}
	a.Available = true
	return a
}

// codexAgent runs `codex app-server` behind the ACP translation.
func codexAgent(look LookPath) Agent {
	a := Agent{
		ID: "local:codex", Name: "Codex", Source: SourceLocal, Harness: "codex", Translate: "codex",
		Prompt: PromptCaps{Image: true, EmbeddedContext: true},
	}
	bin, err := look("codex")
	if err != nil {
		a.Reason = "codex is not installed: npm install -g @openai/codex"
		return a
	}
	a.Command = []string{bin, "app-server"}
	a.Available = true
	return a
}

// findAgent returns the agent with a public id or a bare name.
func findAgent(agents []Agent, id string) (Agent, bool) {
	for _, a := range agents {
		if a.ID == id || a.ID == "local:"+id {
			return a, true
		}
	}
	return Agent{}, false
}
