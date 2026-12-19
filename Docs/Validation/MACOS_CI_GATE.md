# macOS CI gate

Date: 2026-12-19 (local time, America/New_York)

This run covers the workspace after the 0.9.0 version bump. Toolchain: rustc 1.96.1 (31fca3adb 2026-06-26), cargo 1.96.1 (356927216 2026-06-26), rustfmt 1.9.0-stable (31fca3adb2 2026-06-26), clippy 0.1.96 (31fca3adb2 2026-06-26). `CARGO_TARGET_DIR=/tmp/root-090-gate`. Commands ran from `/Users/sergio/Developer/Root`. In-repo `target/` and `target 2/` were not used. `~/.root` was not used. `root approval approve` was not run. Full logs are under `/tmp/root-090-gate-logs/`.

HEAD at gate time: `6483ed6dea2b4b34b8a88bfc154e228a8a9138ce` on `main`. Workspace `[workspace.package] version` is `0.9.0`.

## Exit codes

| Command | Exit | Log |
| --- | ---: | --- |
| `cargo fmt --all -- --check` | 0 | `/tmp/root-090-gate-logs/01-fmt-check.log` |
| `cargo clippy --all-targets --all-features -- -D warnings` | 0 | `/tmp/root-090-gate-logs/02-clippy.log` |
| `cargo test --all --offline` | 0 | `/tmp/root-090-gate-logs/03-test-offline.log` |
| `cargo build -p root-cli --bin root` | 0 | `/tmp/root-090-gate-logs/04-build.log` |
| `/tmp/root-090-gate/debug/root --version` | 0 | `/tmp/root-090-gate-logs/05-version.log` |

Final gate codes: fmt **0**, clippy **0**, test **0**. The gate is green.

`--offline` compiled from the local cache and did not fail because a locked crate was missing, so the test command was not repeated without `--offline`. Dependency versions were not changed.

## Counts

Fmt check produced no diff. Clippy finished with no warnings.

`cargo test --all --offline` finished with **1464 passed, 0 failed, 0 ignored** across 84 `test result` lines. No suite was left unrun.

## Version banner

`/tmp/root-090-gate/debug/root --version` printed:

```
root 0.9.0
```

The banner contains `0.9.0`.

## Tags

`v0.8.0` was not moved. It still points at `fa06544eb057e49495d80d8fa5cf4365ae47acbd` (`release: v0.8.0 internal evaluation foundation`). No `v0.9.0` tag was created in this gate. Nothing was committed, tagged, or pushed.
