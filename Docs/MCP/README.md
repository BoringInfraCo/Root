# Root MCP Interface

Root exposes a local MCP interface so coding agents can read and record
engineering continuity state. `rootd` listens on a Unix socket. The path is
short (`/tmp/rootd-<hash>.sock`) because macOS limits socket paths to 104
bytes; `$ROOT_DIR/rootd.path` records it. `root mcp serve` is the
stdio shim agents already launch: it connects to that socket, starting `rootd`
if it is not already running. Non-stdio connections present the bearer token
in `$ROOT_DIR/rootd.token`. MCP is an interface, not the product.

## Commands

```bash
root mcp serve              # stdio shim to rootd (newline-delimited JSON-RPC 2.0)
root mcp daemon [--http 127.0.0.1:PORT]   # foreground rootd; HTTP is opt-in loopback
root mcp status             # workspace, capabilities, policy source, and exposed tools
root capability list        # registered capabilities and their namespaces
root capability inspect NAME
root connector install|list|inspect|enable|disable|remove
root connector auth plan|bind|revoke
root approval list|approve|deny
root event list|watch|ack|ingest|deliver|pull
root event route add|list
root device list|pair|revoke
root checkpoint-sync init|status|push|pull
root checkpoint-sync relay set|show
root checkpoint create --sync
root computer grant|session|revoke
root finance intent|list|approve
```

`messages.local` is the local messaging fixture: `messages.local.threads`,
`messages.local.read`, `messages.local.draft`, and `messages.local.send`.
`finance.local` is the read-only ledger fixture: `finance.local.transactions`,
`finance.local.receipts`, and `finance.local.reconcile`.

## Agent setup

Agents start the server with `root mcp serve` from inside the target repository
and `ROOT_DIR` pointing at the Root state directory. Codex and Claude
instructions live in `root adapters inspect --agent codex|claude`. See
[`Docs/Release/V0_5_CROSS_AGENT_HANDOFF.md`](../Release/V0_5_CROSS_AGENT_HANDOFF.md).

## Protocol

- `initialize` accepts handshake revisions `2024-11-05`, `2025-03-26`, `2025-06-18`, and `2025-11-25`, and echoes the revision the client requested.
- An unknown `initialize` `protocolVersion` counter-offers `2025-11-25`.
- `2026-07-28` is accepted as the per-request revision (`params._meta["io.modelcontextprotocol/protocolVersion"]` and the `MCP-Protocol-Version` header). It is not rejected.
- HTTP, when enabled, is Streamable HTTP `POST /mcp` on `127.0.0.1` only.
  `Authorization: Bearer` is required. `initialize` returns `Mcp-Session-Id`;
  later calls send it back. `GET` is refused. `DELETE` ends the session.
  The token is never accepted in the URL.
- Methods: `initialize`, `notifications/initialized`, `ping`, `tools/list`,
  `tools/call`.

## Tools

| Tool | Capability | Purpose |
|------|-----------|---------|
| `get_workspace` | read | Workspace identity, active goal, and record counts |
| `get_goal` | read | Active goal only |
| `list_records` | read | Decision, finding, or artifact records (`kind`) |
| `record_decision` | record | Record a durable decision (agent-attributed) |
| `set_goal` | record | Replace the active goal |
| `record_finding` | record | Record an evidence-backed finding |
| `record_artifact` | record | Record a reference to an existing file path |
| `create_checkpoint` | checkpoint | Write an immutable checkpoint |
| `get_resume` | read | Read a continuation package |
| `get_handoff` | read | Read a portable handoff package |
| `get_environment` | read | Observed environment state only |
| `plan_package` | environment_verify | Preview an install; does not install |
| `verify_package` | environment_verify | Check one package; does not change the machine |
| `request_install` | environment_verify | Queue an install approval; does not install |
| `request_rollback` | environment_verify | Queue a rollback of the newest profile snapshot; does not roll back until `root approval approve` |
| `get_agent` | read | Safe Install Protocol or capability list (`part`: `instructions` or `capabilities`) |

## Authorization

Capabilities are enforced server-side. The policy file is `$ROOT_DIR/mcp.toml`.
A missing file allows every capability. An unreadable file, unparseable TOML, or
an unknown key denies every capability. An explicit `deny` removes one known
capability:

```toml
[capabilities]
read = "allow"
record = "deny"
checkpoint = "allow"
environment_verify = "allow"
```

See [SECURITY.md](SECURITY.md) for the security model and limitations.
