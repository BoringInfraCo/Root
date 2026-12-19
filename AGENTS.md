# Root — Agent Guide

Root is a deterministic package manager (built on Nix, no Nix knowledge required).  
Binary: `crates/root-cli/src/main.rs` → produces `root` CLI.

## Commands

```bash
cargo build
cargo test --all                          # all workspace tests
cargo test -p root-core                   # single crate
cargo fmt --all -- --check                # formatting check (no config, uses defaults)
cargo clippy --all-targets --all-features -- -D warnings
```

CI order: `fmt` → `clippy` → `test` (`.github/workflows/ci.yml`).

Release: tag `v*` triggers cross-compile for `aarch64-apple-darwin`, `x86_64-apple-darwin`, `x86_64-unknown-linux-gnu`, `aarch64-unknown-linux-gnu`.

## Release Process

### Prerequisites (before tagging)

1. Bump `version` in root `Cargo.toml` (workspace-level).
2. Build and verify the binary:
   ```bash
   cargo build && target/debug/root --version
   ```
3. Run full CI locally:
   ```bash
   cargo fmt --all -- --check && cargo clippy --all-targets --all-features -- -D warnings && cargo test --all
   ```
4. Update CHANGELOG.md with changes since last release (under `## [X.Y.Z] - YYYY-MM-DD`).
5. Update README.md if new features or notable fixes exist:
   - Add a `## What vX.Y.Z Changed` section after the current top section
   - Update the title `# Root vX.Y.Z` (if minor or major release)
   - Update `## Limitations (vX.Y.Z)` section header
   - Update experimental-commands prefix to match new version
6. Verify that `Docs/Release/` smoke test docs for the *previous* version are still accurate or have been reviewed for the new version.
7. Commit the version bump.
8. Tag and push:
   ```bash
   git tag vX.Y.Z && git push origin vX.Y.Z
   ```

### Version Consistency Checklist

Before tagging, verify all of these match the **new** version (X.Y.Z):

| Source | Check | Expected |
|--------|-------|----------|
| `Cargo.toml` | `workspace.package.version` | `X.Y.Z` |
| `Cargo.lock` | all 15 workspace crates (`root-cli`, `root-core`, `root-agent`, `root-agent-bundle`, `root-sandbox`, `root-work`, `root-continuity`, `root-mcp`, `root-adapters`, `root-eval`, `root-lockfile`, `root-nix`, `root-snapshot`, `root-doctor`, `root-verify`) | `X.Y.Z` (run `cargo metadata --no-deps --format-version 1`) |
| `cargo build && root --version` | Binary banner | contains `X.Y.Z` |
| `CHANGELOG.md` | Has `## [X.Y.Z]` entry | present |
| `README.md` | Title `# Root vX.Y.Z` | correct |
| `README.md` | `## Limitations (vX.Y.Z)` | correct |
| `README.md` | `not part of the vX.Y.Z public surface` | correct |
| `crates/root-lockfile` | `ROOT_LOCK_SCHEMA_VERSION` (package-only emit) | `2` |
| `crates/root-lockfile` | `ROOT_LOCK_MAX_SUPPORTED_VERSION` (v3 models map) | `3` |
| `Docs/Release/` smoke test docs | Title version references | up to date (check previous version smoke tests) |
| Git tag | `git tag` output | `vX.Y.Z` exists after push |

> **Policy note:** Old release notes in README (e.g., "What v0.1.8 Changed") are historical documentation and must not be rewritten. Git tags must never be deleted or recreated. If a tag was missed, accept the gap — do not retroactively create it.

## Testing quirks

- `MockNixAdapter` (in `root-nix`) lets unit tests run without real Nix.
- Tests that set `ROOT_DIR` env var **must** be serialized with `TEST_MUTEX: Mutex<()>` (see `root-core/src/lib.rs`). Cross-crate test pollution risk.
- Mock recognizes special packages: `"missing_pkg"` → `NotFound`, `"bad_platform_pkg"` → `PlatformMissing`.

## Architecture

15 crates (authoritative list: `Cargo.toml` `[workspace] members`). Local and synchronous — no async runtime; process spawning uses `std::process::Command`.

```
root-cli (bin)
  ├─ package/environment: root-core → root-lockfile, root-nix, root-snapshot, root-doctor, root-verify, root-sandbox
  ├─ agent configuration: root-agent-bundle → root-lockfile
  ├─ continuity:          root-continuity → root-work, root-agent-bundle, root-adapters, root-lockfile
  ├─ local capability:    root-mcp → root-work, root-continuity, root-agent, root-core, root-nix
  └─ identity helpers:    root-adapters (standalone)

root-agent                   # static Safe Install Protocol serializer; root-cli depends on it
root-eval                    # skill-evaluation domain: task records, context manifests, plan hashing, materialization, supervised runner, evidence/store, scheduler/report, feasibility driver (M1-M6; no CLI yet) → root-lockfile
```

`NixAdapter` trait in `root-nix` has two impls: `RealNixAdapter` (shells out to `nix` CLI) and `MockNixAdapter` (in-memory).

## CLI

Every command supports `--json` flag for structured output. Exit codes:

| Code | Meaning |
|------|---------|
| 0 | Success |
| 1 | Generic failure |
| 2 | Invalid arguments / unsupported import |
| 3 | Package not found |
| 4 | Verification failed |
| 5 | Drift detected |
| 6 | Rollback failed |
| 7 | Nix unavailable |
| 8 | Platform missing |

## Config

- `~/.root/Rootfile` — user TOML (package → version mappings; optional `[agents]` presence-only; optional `[models]` with `runtime = "ollama"` only — no digest, no endpoint)
- `~/.root/root.lock` — auto-generated JSON lockfile (schema v2 package-only; v3 when `models` is present; max supported 3)
- `~/.root/snapshots/` — JSON snapshot files
- `~/.root/model-pull.json` — exclusive in-progress model-pull marker (v0.3+)
- Agent-config resolution order: explicit `--env` → Rootfile `[agents].env` → project `.root/agent.toml` → `~/.root/agent.toml`; exactly one source wins, never merged (`crates/root-agent-bundle/src/project.rs`)

## Design docs

`Docs/Core/` has the full spec chain (PRD → TECH_SPEC → ARCHITECTURE → UX_FLOWS → IMPLEMENTATION_PLAN → AGENT_SKILL_SPEC).

## Skill packs

`skills/` contains agent onboarding files for Codex (`skills/codex/AGENTS.md`), Claude (`skills/claude/SKILL.md`), Cursor (`skills/cursor/root.mdc`), and generic agents (`skills/generic/ROOT_AGENT_PROTOCOL.md`). These teach agents to use Root instead of Brew/curl for system tool installs.

## MCP cold start

Use the development `root` binary and a temp `ROOT_DIR`. Never use `~/.root`. `root approval approve` is what executes an install or a rollback. These steps must not call it against the user's Nix profile.

Existing tests already cover this path. `crates/root-cli/tests/mcp.rs` uses a temp `ROOT_DIR`, a stdio handshake, an HTTP bearer, and a daemon proxy. `crates/root-mcp/src/tests.rs` test `every_advertised_builtin_is_called_and_filters_apply` calls every advertised built-in and checks filters.

`plan_package` with an unknown package name fails inside `resolve_package` and does not prove Nix ran. Process isolation is not OS isolation: a process that can read the socket and the token can call the daemon.

1. Build with `CARGO_TARGET_DIR` outside the repo. The in-repo `target/` directory may be an iCloud placeholder.

   ```bash
   export CARGO_TARGET_DIR=/tmp/root-dev-target
   cargo build -p root-cli --bin root
   ```

   The binary is `$CARGO_TARGET_DIR/debug/root`. Leave `ROOTD_IDLE_EXIT` unset so this daemon stays up.

2. Export `ROOT_DIR` to a fresh `mktemp` directory. Create a second temp directory, `git init` it, and work there. `crates/root-cli/tests/mcp.rs` also commits one file (`README.md`, message `initial`) before workspace init.

3. From that repo, run `"$CARGO_TARGET_DIR/debug/root" init`. That is the `workspace init` alias the CLI test calls.

4. Start `"$CARGO_TARGET_DIR/debug/root" mcp daemon --http 127.0.0.1:9741` in the background. Any free loopback port works; the HTTP test passes `127.0.0.1:0` and reads the bound address. Wait until `$ROOT_DIR/rootd.http` shows the listener. The bearer file is `$ROOT_DIR/rootd.token`, mode `0600`. Do not print the token.

5. HTTP `initialize` with `protocolVersion` `2025-11-25`. POST to `http://<address in rootd.http>/mcp` with header `Authorization: Bearer` read from the token file and `Content-Type: application/json`. Do not put the token in the URL. Body: `{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","clientInfo":{"name":"cold-start","version":"0"}}}`. `result.instructions` must contain `get_workspace` and must not contain `workspace.status`. Send the response `Mcp-Session-Id` on the calls below.

6. `tools/list` returns 16 built-in tools. `request_install` has `readOnlyHint` false.

7. `tools/call` `get_workspace` with `{}` succeeds (`isError` false).

8. `tools/call` `request_install` with an unknown extra argument fails. The test sends `{"package":"not-a-root-package","extra":true}`. The call must not create `$ROOT_DIR/environment/intents.json`.

9. `tools/call` `set_goal` with a non-secret `statement` (the test uses `Exercise every built-in tool`), then `tools/call` `get_goal` shows that statement.

10. Stop the daemon and delete the temp `ROOT_DIR` and the temp git repo.

The macOS gate commands are `cargo fmt --all -- --check`, `cargo clippy --all-targets --all-features -- -D warnings`, and `cargo test --all`, with `CARGO_TARGET_DIR` outside the repo. Those commands are the gate. Once recorded, the report is `Docs/Validation/MACOS_CI_GATE.md`. That path is not in the tree yet, so it does not already contain a result.
