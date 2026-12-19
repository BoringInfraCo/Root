# macOS CI gate

Date: 2026-12-19 (local time, America/New_York)

Toolchain: rustc 1.96.1 (31fca3adb 2026-06-26), cargo 1.96.1 (356927216 2026-06-26), rustfmt 1.9.0-stable (31fca3adb2 2026-06-26), clippy 0.1.96 (31fca3adb2 2026-06-26). `CARGO_TARGET_DIR=/tmp/root-release-gate`. Commands ran from `/Users/sergio/Developer/Root`. Worktree files were local and readable. In-repo `target/` and `target 2/` were not used. `~/.root` was not used. `root approval approve` was not run. Full logs are under `/tmp/root-release-gate-logs/`.

## Exit codes

| Command | Exit | Log |
| --- | ---: | --- |
| `cargo fmt --all -- --check` | 0 | `/tmp/root-release-gate-logs/05-full-gate.log` |
| `cargo clippy --all-targets --all-features -- -D warnings` | 0 | `/tmp/root-release-gate-logs/05-full-gate.log` |
| `cargo test --all --offline` | 0 | `/tmp/root-release-gate-logs/05-full-gate.log` |

Final gate codes: fmt **0**, clippy **0**, test **0**. The gate is green.

`--offline` compiled from the local cache and did not fail because a locked crate was missing, so the test command was not repeated without `--offline`.

## Counts

Fmt check produced no diff. Clippy finished with no warnings.

`cargo test --all --offline` finished with **1464 passed, 0 failed, 0 ignored** across 84 `test result` lines.

## Earlier runs on this tree

- A fail-fast `cargo test --all --offline` stopped on `plan_codex_to_opencode_portable` with Codex version `unknown`. The same test then passed alone and in the full `root-cli --test agent` suite.
- A `--no-fail-fast` rerun passed 1463 and failed 1: `ab_treatment_root_skill_is_byte_identical_to_the_repository_skill`, because the A/B fixture still held the previous `skills/claude/SKILL.md`. The fixture copies and pinned hashes were updated to the current skill, then this gate was rerun.

`v0.8.0` remains the published tag at `fa06544`. This gate covers the uncommitted work on top of that tag.
