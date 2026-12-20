# Root v0.9.0

**A persistent engineering environment for AI agents.**

Start in Codex. Continue in Claude. Pick it up tomorrow. The tools and the work stay on your machine.

Root keeps two things in one local place: the developer tools an agent needs, and the engineering work the last agent left behind. It installs a curated catalog with Nix, pins every package in `root.lock`, and records goals, decisions, findings, and checkpoints so another agent can resume from the recorded work.

[![CI](https://github.com/BoringInfraCo/Root/actions/workflows/ci.yml/badge.svg)](https://github.com/BoringInfraCo/Root/actions/workflows/ci.yml)
[![License](https://img.shields.io/badge/License-Apache_2.0-blue.svg)](LICENSE)

[Docs](Docs/) · [Changelog](CHANGELOG.md) · [Agent bootstrap](Docs/Onboarding/AGENT_BOOTSTRAP.md) · [MCP](Docs/MCP/README.md) · [MCP security](Docs/MCP/SECURITY.md)

## What is Root?

Each coding agent wants its own setup, and a new chat starts empty. Root is the machine those agents share.

- **The machine.** Declare packages in `~/.root/Rootfile`. Root pins them with Nix, installs them into `~/.root/profiles/default`, snapshots before every change, verifies the binaries, and can undo with `root rollback --last`. Root drives Nix for you.
- **The work.** A workspace is bound to one Git repository. Goals, decisions, findings, artifact paths, and checkpoints live under `~/.root`. `root resume --with` hands the next agent a continuation: the goal, the records, and the current repository and environment state.
- **One local interface.** Agents launch `root mcp serve`. That talks to `rootd` on this machine. The same tools, approvals, and work records are available from the CLI and from MCP.

Root runs on your machine. Git carries source. Checkpoint sync copies ciphertext through a folder you choose.

## What it does

- **Installs tools safely.** `root catalog` lists 42 supported packages. `root plan install`, `root install`, and `root verify` follow the [Safe Install Protocol](skills/generic/ROOT_AGENT_PROTOCOL.md). Names outside the catalog are rejected.
- **Pins and undoes.** `root.lock` records Nix store paths. Every install snapshots first. `root rollback --last` restores the previous lock.
- **Keeps work across agents.** `root init` creates the workspace. Record a goal, decisions, and findings. `root checkpoint create` freezes a continuation. `root resume --with codex` (or `claude`, or `opencode`) prints what the next agent needs.
- **Connects agents over MCP.** Built-in tools include `get_workspace`, `get_goal`, `record_decision`, `create_checkpoint`, `get_resume`, `get_handoff`, `plan_package`, `request_install`, and `get_agent`. The full list is in [Docs/MCP/README.md](Docs/MCP/README.md).
- **Asks before changing the machine.** From MCP, `request_install` and `request_rollback` only queue. You run `root approval approve` to execute the install or rollback.

## How it works

1. **Install** Root. Nix is required. The installer offers Determinate Nix if it is missing.
2. **Declare** packages in `~/.root/Rootfile` and apply them into the isolated profile.
3. **Pin** those packages to Nix store paths in `root.lock`.
4. **Work** in a Git repo. Root records the goal and the durable decisions in the workspace.
5. **Resume** from a checkpoint in another agent.

## Install

```bash
curl -fsSL https://boringinfra.company/root/install.sh | sh
root doctor
```

If `/usr/local/bin` is writable, the default install goes there. An unwritable `/usr/local/bin` defaults to `~/.local/bin` without sudo. `--prefix` never uses sudo. Details are in [Agent bootstrap](Docs/Onboarding/AGENT_BOOTSTRAP.md).

## Quick start

Install a tool, then undo it:

```bash
root plan install ripgrep
root install ripgrep
root verify ripgrep
root rollback --last
```

Create a workspace and hand the work to the next agent:

```bash
root init
root checkpoint create
root resume --with codex
```

Every command accepts `--json`. `root --help` lists the rest.

## Connect your agent

These commands create the workspace and write a local MCP entry for Codex, Claude Code, and OpenCode. Setup writes local config only.

```bash
root init
root agent list
root setup --detect-agent
root setup --detect-agent --apply
root connect
```

`root setup --detect-agent` is a dry run. `--apply` writes each present agent's native config so it launches `root mcp serve`. Codex uses `[mcp_servers.root]` in `config.toml`. Claude uses `mcpServers`. OpenCode uses `mcp.root`. `root connect` prints MCP status. `root mcp serve` is what starts `rootd`. See [Agent bootstrap](Docs/Onboarding/AGENT_BOOTSTRAP.md).

## Compare

|  | Root | brew | curl \| sh | raw Nix |
|---|---|---|---|---|
| Deterministic lock (`root.lock`) | yes | no | no | manual |
| Undo (`rollback --last`) | yes | no | no | manual |
| Post-install verify | yes | no | no | no |
| Work survives a new chat | yes | no | no | no |
| No Nix to learn | yes | yes | yes | no |

## What v0.9.0 Changed

- **MCP tools.** Built-in tools are `get_workspace`, `get_goal`, `list_records`, `record_decision`, `set_goal`, `record_finding`, `record_artifact`, `create_checkpoint`, `get_resume`, `get_handoff`, `get_environment`, `plan_package`, `verify_package`, `request_install`, `request_rollback`, and `get_agent`. The v0.8.0 dotted names are gone.
- **Approvals.** `request_install` and `request_rollback` only queue. `root approval approve` executes the install or rollback.
- **Onboarding.** `root init`, `root agent list`, `root setup --detect-agent`, and `root connect`. `root init` creates the workspace. The installer can install to `~/.local/bin` without sudo.
- **Policy.** A missing `$ROOT_DIR/mcp.toml` still allows every capability. An unreadable file, bad TOML, or an unknown key denies every capability.
- **Compatibility.** v0.8.0 MCP clients that call names such as `workspace.status` or `work.record_decision` must use the new tool names. `root init --install-nix` is no longer a flag; Nix setup stays on the installer and `root doctor`.

Older releases are in [CHANGELOG.md](CHANGELOG.md).

## Limitations (v0.9.0)

- `root import brew` is experimental and outside the v0.9.0 public surface.
- Curated catalog, 42 tools. Arbitrary packages are rejected.
- Codex 0.150.1, OpenCode 1.18.27, and Claude Code 2.1.260 exactly.
- No cloud account. Checkpoint sync is a folder of ciphertext.
- Connector network and filesystem grants stay `none`.
- `root-eval` is internal and **not part of the v0.9.0 public surface**; it has no CLI command.
- Its feasibility verdict remains **DEFERRED**; no effectiveness claim is made.
- Trial isolation is process/env-level, not OS-level.

## Learn more

- [Agent bootstrap](Docs/Onboarding/AGENT_BOOTSTRAP.md) — install Root and connect Codex, Claude, and OpenCode
- [MCP interface](Docs/MCP/README.md) — tools, protocol, and commands
- [MCP security](Docs/MCP/SECURITY.md) — local trust boundary, policy, and approvals
- [Work state](Docs/Work/README.md) — goals, decisions, findings, and artifacts
- [Continuity](Docs/Continuity/README.md) — checkpoints, drift, and resume
- [Changelog](CHANGELOG.md) — v0.4 through v0.9

## Develop

```bash
cargo test --all
cargo fmt --all -- --check
cargo clippy --all-targets --all-features -- -D warnings
```

## License

Apache 2.0 — see [LICENSE](LICENSE).
