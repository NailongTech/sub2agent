# sub2agent

<p align="center">
  <img src="docs/public/shades.svg" width="160" alt="Shades, sub2agent pixel rabbit mascot">
</p>

<p align="center">
  <strong>One local-first workspace for coding agents.</strong><br>
  Run local and cloud agents in one terminal UI, keep work moving in the background, and switch agents without leaving your project.
</p>

<p align="center">
  <a href="https://yama-lei.github.io/sub2agent/">Documentation</a> ·
  <a href="https://github.com/yama-lei/sub2agent/releases">Releases</a> ·
  <a href="docs/integrations/herdr-app.md">Herdr App integration</a>
</p>

---

## Try the full-screen client

This guide covers the Rust client built from this checkout. Check `sub --help` for `--agent` and `sessions` if you have a packaged version. To try the new client before upgrading, [build it locally](#quick-start-dev) and run `./bin/sub`.

```sh
cd path/to/project
sub                         # choose an agent
sub --agent local:codex     # use the locally installed Codex
sub --agent local:pi        # requires pi and pi-acp on PATH
sub --agent local:omp       # requires omp acp
sub --agent claude          # use the server's Claude Code
sub pty claude              # open Claude Code's own terminal UI
```

- **Local agents** use their own login and tools. Local Codex needs `codex app-server`. Local Claude Code uses `claude-agent-acp`. You can also connect a trusted stdio ACP program directly with `sub run -- <command>`.
- **Cloud agents** require a server and a key from **API keys** in the portal. Run `sub acp --login` to enter the server address and key interactively. For the full-screen client, the server needs an ACP-capable driver and an available account. Claude Code and Codex support ACP. Administrators can enable pi and omp in the [server configuration](docs/guide/self-host.md).
- **Background work** starts with `/bg` while a turn is running. To close the UI, use `/exit` and select **Continue in background**. Keep your machine and Local Host running, and stay connected for cloud work. A pending approval waits for your answer. Use **Alt+S** or `sub -r` in the same directory to return.
- **Handoff** is available after a turn ends. Run `/handoff`, pick the next agent and review the excerpts. **Ctrl+Y** confirms and **Esc** cancels. The approved text goes with your next message in a separate conversation.

See [快速开始](docs/guide/quickstart.md) for a walkthrough and [CLI 命令](docs/reference/cli.md) for scripting, editor integration and session management.

[Herdr App integration](integrations/herdr-app/README.md) adds sub2agent to the launch menu with the Shades pixel mascot and live agent status.

## Install the client

```sh
npm i -g sub2agent
```

The npm package installs `sub` and `sub2agent` and uses a small Node launcher to start the native x64 or arm64 binary. If your server offers downloads, use the installer from its portal to get a matching binary without Node.

```sh
curl -fsSL https://agent.example.com/install.sh | sh
```

Every release on GitHub carries the same binaries with a `SHA256SUMS` file and build provenance (`gh attestation verify <file> -R yama-lei/sub2agent`). The server image is `ghcr.io/yama-lei/sub2agentd:<version>`.

## Deploy the server

On a Linux host with Docker, ports 80 and 443 open to the internet:

```sh
git clone https://github.com/yama-lei/sub2agent && cd sub2agent/deploy/docker
docker compose up -d
docker compose logs sub2agentd | grep -i password   # the admin's one-time password
```

Caddy finds the host's public IP and requests a Let's Encrypt certificate. When no release image is available, Compose builds one from the checkout. Open `https://<public IP>/`, sign in as `admin` and add an agent account under **Accounts**. Grant users access to the agent under **Users**. For a domain, a proxy, or a custom admin login, copy `.env.example` to `.env` and follow [自建服务](docs/guide/self-host.md).

## Releasing

Tag a commit on `main` with `vX.Y.Z` and push the tag. `.github/workflows/release.yml` builds every binary once (`make dist`), tests them on Linux, macOS and Windows, and publishes the same files to the GitHub Release, npm and ghcr.io. A tag such as `v0.2.0-rc.1` makes a pre-release, published on npm under the `next` dist-tag.

The first npm release is published by hand, because npm trusts a workflow only for packages that already exist:

```sh
npm login                                  # an account that owns the npm org "sub2agent"
make dist VERSION=0.1.0
scripts/npm-publish.sh dist/npm            # skips whatever is already published
```

Then, for each of the eight packages (`sub2agent`, `sub2agent-cli` and `@sub2agent/{darwin,linux,win32}-{arm64,x64}`), open **Settings → Trusted publishing** on npmjs.com and add GitHub Actions with repository `yama-lei/sub2agent`, workflow `release.yml` and environment `npm`. Also create the `npm` environment under the GitHub repository's **Settings → Environments**. After that, push the tag `v0.1.0`: the release workflow skips the npm packages that already exist and publishes everything else; every later tag publishes to npm by itself.

## 文档

[在线文档](https://yama-lei.github.io/sub2agent/)

- [快速开始](docs/guide/quickstart.md)
- [自建服务](docs/guide/self-host.md)
- [CLI 命令](docs/reference/cli.md)
- [配置文件](docs/reference/configuration.md)

使用 Node.js 24 在本地预览文档站。

```sh
npm --prefix docs ci
npm --prefix docs run dev
```

GitHub Actions 的 **Docs** 工作流会构建文档 PR。首次启用时，在 GitHub 仓库的 **Settings → Pages → Build and deployment** 中把 **Source** 设为 **GitHub Actions**。此后，`main` 上的文档变更会触发部署，也可以从 **Actions → Docs** 手动发布 `main`。

## Quick Start (Dev)

Install Go 1.24.2 or newer for the server and comparison tests, and Rust via `rustup` for the client. The Rust workspace pins its toolchain in `client/rust-toolchain.toml`. Run `make` to list the targets.

```sh
make build           # Rust bin/sub2agent and bin/sub, Go bin/sub2agentd
make check           # Go checks and cross-build, Rust fmt, clippy and tests
make install         # into ~/.local/bin; PREFIX=/usr/local copies with sudo
make build-server    # server only, Go toolchain
make build-client    # native client only, Rust toolchain
```

Release builds use Zig 0.15.2 on PATH and cargo-zigbuild 0.23.0. For macOS targets, set `SDKROOT` to an installed SDK or let `scripts/darwin-sdk.sh` download a checksum-pinned SDK archive and extract only the required linker stubs and metadata. Linux builds need curl, tar, xz and sha256sum for that step. The npm packaging step also needs Node.js 24. Run these commands on Linux to prepare and test the artifacts locally.

```sh
(cd client && cargo install --locked cargo-zigbuild@0.23.0)
make cross-rust      # six client binaries for Linux, macOS and Windows
make dist            # server, clients, manifests and npm packages in dist/
scripts/npm-smoke.sh dist/npm
```

The Go client is still available with `make build-client CLIENT=go` or `make install-client CLIENT=go`. Finish active work and stop the previous Local Host with `sub host stop` before switching clients. The rollback build in this checkout preserves `[tui]` settings. Earlier Go releases may reject that section.

## Vendor API-key accounts

In the admin portal, open **Accounts → Add account**, select **Codex** or **Claude Code**, and select **API key**. Use an OpenAI Platform key for Codex or a Claude Console key for Claude Code. These accounts use vendor API billing. They share the agent's pool with subscription accounts, ordered by priority.

Both kinds of API-key account can be pointed at a custom endpoint (a relay, a gateway, a self-hosted proxy) in the **Endpoint** field; leave it empty to use the vendor's own API. The endpoint must be `https://` (plain `http://` is accepted only for this machine), and every session of the account sends its key there. Replacing the key keeps the account's endpoint unless the replacement names a new one.

From the server CLI, pipe a key on stdin to `sub2agentd account add --agent codex --method codex-apikey --name openai-production` or `sub2agentd account add --agent claude --method claude-apikey --name anthropic-production`. Add `--endpoint https://relay.example/v1` to spend the key at that endpoint. Use **Replace API key** in the portal, or pass `--replace ACCOUNT_ID` in place of `--name` to update the credential for new sessions. `sub2agentd account ls` shows account IDs and methods.

## Server Sandbox

`sub2agentd` runs every vendor CLI inside `bwrap` and **refuses to start** when bwrap cannot create its sandbox. There is no silent fallback.

- **Debian / most distros**: `apt install bubblewrap`.
- **Ubuntu 23.10+**: AppArmor blocks unprivileged user namespaces. Load the bundled profile:
  ```sh
  sudo install -m 0644 deploy/apparmor/bwrap /etc/apparmor.d/bwrap
  sudo apparmor_parser -r /etc/apparmor.d/bwrap
  ```
- **Docker**: the host kernel must allow user namespaces, and the container needs `--security-opt seccomp=unconfined --security-opt apparmor=unconfined --security-opt systempaths=unconfined`.
- **Development only**: `[sandbox] engine = "none"` runs CLIs unisolated and logs a warning on every start and session.


## Credits & Acknowledgements
We draw inspiration from the following works and part of them are a component of our project:
- [cc-remote: use remote claude code in acp mode at local](https://github.com/AkaraChen/cc-remote)
- [acpc: an acp client](https://github.com/AkaraChen/acpc)
- [magpie: a](https://github.com/yetone/magpie)

The name and UI draws inspiration from [sub2api](https://github.com/Wei-Shaw/sub2api)
