# Root v0.9.0

**A persistent engineering environment for AI agents.**

Start in Codex. Continue in Claude. Pick it up tomorrow. The work stays where you left it.

Root installs developer tools from a `Rootfile`, pins them in `root.lock`, and keeps the work so another agent can resume. v0.9 changes the local MCP tool names, adds agent onboarding, and queues install and rollback until `root approval approve`.

[![CI](https://github.com/BoringInfraCo/Root/actions/workflows/ci.yml/badge.svg)](https://github.com/BoringInfraCo/Root/actions/workflows/ci.yml)
[![License](https://img.shields.io/badge/License-Apache_2.0-blue.svg)](LICENSE)

[Docs](Docs/) · [Changelog](CHANGELOG.md) · [Smoke tests](Docs/Release/) · [MCP security](Docs/MCP/SECURITY.md)

## What v0.9.0 Changed

- **MCP tools.** Built-in tools are `get_workspace`, `get_goal`, `list_records`, `record_decision`, `set_goal`, `record_finding`, `record_artifact`, `create_checkpoint`, `get_resume`, `get_handoff`, `get_environment`, `plan_package`, `verify_package`, `request_install`, `request_rollback`, and `get_agent`. The v0.8.0 dotted names are gone.
- **Approvals.** `request_install` and `request_rollback` only queue. `root approval approve` executes the install or rollback.
- **Onboarding.** `root init`, `root agent list`, `root setup --detect-agent`, and `root connect`. `root init` creates the workspace. The installer can install to `~/.local/bin` without sudo.
- **Policy.** A missing `$ROOT_DIR/mcp.toml` still allows every capability. An unreadable file, bad TOML, or an unknown key denies every capability.
- **Compatibility.** v0.8.0 MCP clients that call names such as `workspace.status` or `work.record_decision` must use the new tool names. `root init --install-nix` is no longer a flag; Nix setup stays on the installer and `root doctor`.

## What v0.8.0 Changed

- **Evaluation foundation.** `root-eval` is an internal crate for sealed benchmark tasks, isolated trials, sealed evidence, and paired feasibility reports. It is not wired into the CLI.
- **Conformance fixes.** Five resolver fixes and event-parser enrichment came from live probes against OpenCode 1.18.27.
- **First real run.** 10 tasks × 2 conditions, 20 trials at $0.00: 2 better / 0 worse / 6 same across 8 valid blocks.
- **No verdict.** The feasibility verdict is DEFERRED; no effectiveness claim is made.
- **No CLI change.** No `root` command, flag, output shape, or exit code changed in v0.8.0.

## Why Root

Each harness wants its own setup, and a new chat does not remember the last one. Root keeps the machine and the work in one place.

- **Undo.** Every install snapshots first. `root rollback --last` restores the lock.
- **Verified.** Binaries are checked in `~/.root/profiles/default`, not on the global PATH.
- **Resumable.** `root checkpoint create` and `root resume --with` hand the next agent a continuation, not a transcript.
- **One local interface.** `rootd` serves MCP. Connectors, approvals, and events are shared by Codex, Claude, and OpenCode.

## How it works

1. **Declare** packages in `~/.root/Rootfile`.
2. **Pin** them to Nix store paths in `root.lock`.
3. **Apply** into an isolated profile. Snapshot first, verify after.
4. **Resume** from a checkpoint, or pull a handed route with `root event pull`.

## Install

Nix is required. The installer offers Determinate Nix if it is missing.

```bash
curl -fsSL https://boringinfra.company/root/install.sh | sh
root doctor
```

## Quick start

```bash
root plan install ripgrep
root install ripgrep
root verify ripgrep
root rollback --last
```

```bash
root workspace init
root checkpoint create
root resume --with codex
root mcp serve
```

**Agent bootstrap.** Root is the machine: Nix, reproducible, one local MCP server. It is not the multiplayer room, and it does not scan the repo. These commands create the workspace and the local MCP entry. They do not request a root password, store credentials, or enable connector write tools. The installer can install to `~/.local/bin` without sudo. [Agent bootstrap](Docs/Onboarding/AGENT_BOOTSTRAP.md).

```bash
root init
root agent list
root setup --detect-agent
root setup --detect-agent --apply
root connect
```

Every command accepts `--json`. `root --help` lists the rest. v0.4 through v0.9 are in [CHANGELOG.md](CHANGELOG.md).

## v0.7

- **MCP.** `root mcp serve` talks to `rootd` on a mode `0600` Unix socket. Loopback HTTP is opt-in and needs the bearer token.
- **Connectors and events.** Packages install by digest. Writes wait on `root approval`. `root event pull` returns a handed route and does not start an agent.
- **Checkpoint references.** `root checkpoint-sync` moves ciphertext over a folder you choose. `root sync` still reconciles the Nix profile. Git carries source.
- **Fixtures.** Browser grants, `messages.local`, and `finance.local` stay on this machine. A payment intent does not move money.

## Compare

|  | Root | brew | curl \| sh | raw Nix |
|---|---|---|---|---|
| Deterministic lock (`root.lock`) | yes | no | no | manual |
| Undo (`rollback --last`) | yes | no | no | manual |
| Post-install verify | yes | no | no | no |
| No Nix to learn | yes | yes | yes | no |

## Limitations (v0.9.0)

- `root import brew` is experimental and outside the v0.9.0 public surface.
- Curated catalog, 42 tools. Arbitrary packages are rejected.
- Codex 0.150.1, OpenCode 1.18.27, and Claude Code 2.1.260 exactly.
- No cloud account. Checkpoint sync is a folder of ciphertext.
- Connector network and filesystem grants stay `none`.
- `root-eval` is internal and **not part of the v0.9.0 public surface**; it has no CLI command.
- Its feasibility verdict remains **DEFERRED**; no effectiveness claim is made.
- Trial isolation is process/env-level, not OS-level.

## Develop

```bash
cargo test --all
cargo fmt --all -- --check
cargo clippy --all-targets --all-features -- -D warnings
```

## License

Apache 2.0 — see [LICENSE](LICENSE).
