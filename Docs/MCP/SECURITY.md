# Root MCP Security Model

This document describes what the local Root MCP server does and does not
protect. It is deliberately conservative. The current local MCP server is a
single-user, local tool; it is not a multi-tenant service.

## Workspace isolation

- A server process binds to exactly one workspace, discovered from the current
  directory and `ROOT_DIR`.
- All reads and mutations are scoped to that workspace's ID. Object IDs are
  additionally checked against the bound workspace on every lookup.
- One process cannot address another workspace through a tool call. There is no
  cross-workspace query, export, or mutation surface.

## Authorization capabilities

Capabilities are enforced server-side before dispatch:

| Capability | Governs |
|------------|---------|
| `read` | `get_workspace`, `get_goal`, `list_records`, `get_resume`, `get_handoff`, `get_environment`, `get_agent` |
| `record` | `record_decision`, `set_goal`, `record_finding`, `record_artifact` |
| `checkpoint` | `create_checkpoint` |
| `environment_verify` | `plan_package`, `verify_package`, `request_install`, `request_rollback` |

`get_agent` takes `part` `instructions` or `capabilities`. `request_install` and `request_rollback` only queue a human approval. `root approval approve` is what executes. `record_artifact` records a path.

The policy file is `$ROOT_DIR/mcp.toml`. A missing file allows every capability.
An unreadable file, unparseable TOML, or an unknown key denies every capability
and records the policy source as invalid. Known keys are `read`, `record`,
`checkpoint`, and `environment_verify`. An explicit `deny` removes one known
capability. Enforcement is server-side; a client cannot grant itself a
capability. A denied call returns a tool error and performs no mutation.

Connector read tools honor `read = "deny"` and return a policy error before the
rate limit, the approval queue, or a child process. Write and destructive
connector tools still queue.

## Mutation surface

The mutation surface is intentionally small:

- record a decision, finding, or goal, and `record_artifact` records a path;
- create an immutable checkpoint;
- `request_install` and `request_rollback` only queue a human approval; they do not install or roll back;
- `root approval approve` is what executes a queued install or rollback;
- (indirectly) start an agent-attributed session on `initialize`.

Root does **not** expose MCP server configuration changes, Git mutation, or
shell execution through MCP. An install or rollback runs only after
`root approval approve`.

## Input validation

- `tools/call` `params` must be an object; `name` must be a string; `arguments`
  must be an object when present.
- Unknown tools and unknown methods are rejected (invalid params / method not
  found).
- Statements and optional strings are rejected when empty or longer than 10,000
  characters.
- Text that looks like an obvious credential is refused before persistence
  (PEM private keys, AWS/GitHub/Slack/OpenAI-style keys, bearer tokens,
  password/secret/token assignments). This is a guard rail, not a complete
  scanner.
- Malformed JSON yields a JSON-RPC parse error.

## Path handling

MCP exposes no arbitrary shell or filesystem mutation.

- `record_artifact` records a path: a reference to an existing file. It does not upload file bytes.
- `create_checkpoint` and `get_resume` use records already stored in the workspace. They do not read an arbitrary path.
- `get_environment` reports observed state. `plan_package` and `verify_package` do not change the machine.
- `request_install` and `request_rollback` only queue a human approval. `root approval approve` is what executes the install or rollback.

## Session attribution

- `initialize` creates one session attributed to the connecting client name.
  Re-initializing on the same connection keeps the original session.
- Recorded decisions, findings, and checkpoints carry that session's provenance
  (`source_type = agent`).
- Attribution is self-asserted by the client (`clientInfo.name`). Root does not
  authenticate the agent; it faithfully records what connected. Treat provenance
  as a claim, not cryptographic proof.

## Remaining limitations

- The stdio shim is still local and unauthenticated from the agent's point of
  view. It reads `$ROOT_DIR/rootd.token` (mode `0600`) and sends
  `Authorization: Bearer` on the Unix socket. A socket client that does not
  present that token is rejected. The same token is required on HTTP.
- HTTP is off unless `root mcp daemon --http 127.0.0.1:PORT` is set. Other
  bind addresses are refused. A token in the URL is refused. A present
  `Origin` must be `http://127.0.0.1:<port>` or `http://localhost:<port>`.
- The token is a local shared secret, not an OAuth access token. A process
  that can read `$ROOT_DIR/rootd.token` and the socket is the user. This is
  the same-user trust boundary, and it is not an OS sandbox. A process
  running as the same user can read the token file. This does not stop that
  user. It stops other users and browser pages that can reach loopback but
  cannot read the file.
- No OS sandbox around the MCP process; isolation is by convention and by the
  narrow tool surface, not by privilege separation.
- Work state, policy, the bearer token, and the socket follow `ROOT_DIR`. The
  Nix profile does not. CLI install and rollback, and MCP `live_adapter`, use
  `$HOME/.root/profiles/default`. `root approval approve` can change that
  profile even when `ROOT_DIR` is a temp directory.
- `request_rollback` and `root rollback --last` restore the newest shared
  profile snapshot, not one agent's private change. Two sessions sharing
  `$HOME/.root` can undo each other.
- Secret detection is heuristic and incomplete. Do not rely on it as a secrets
  manager.
- Provenance and session identity are not cryptographically verified.
- Denial is per capability, not per tool or per workspace; there is no RBAC.
- There is no public TCP listener. Loopback HTTP is opt-in. An unknown `initialize` version counter-offers `2025-11-25`. `2026-07-28` is accepted as the per-request revision, not rejected.
- Connector manifests store credential names and scopes, never values. A
  connector process is started with a scrubbed environment and an empty
  working directory. Grants other than `none` are rejected. This is not a
  kernel sandbox: the executable can still open its own sockets. Write and
  destructive tools do not run until `root approval approve`. Audit lines
  store hashes and statuses, not argument values.
- Inbound events are ledger records. A route creates a delivery record and
  does not start an agent. `root event pull` returns only deliveries already
  handed to the named harness. Unrouted events stay recorded. `email.local` is a
  fixture mailbox, not a provider connection. Sending is a destructive tool
  and waits for approval.
- Checkpoint sync encrypts references with a workspace key. The folder relay
  sees ciphertext, workspace ids, device ids, sizes, and timestamps. Credential
  values are not written. `root sync` is still the Nix profile reconcile;
  encrypted sync is `root checkpoint-sync`. Git still carries source code.
- `connectors/computer.browser` is a fixture. It does not attach to a desktop
  or a live browser, and its network and filesystem grants stay `none`.
  Observe and act are separate session grants with a visible target and an
  expiry. A screenshot is not a click. Downloads, credential entry, and
  purchases still wait on `root approval approve`. A browser event is a ledger
  record and does not start an agent.
- `connectors/messages.local` is a fixture. Network and filesystem grants stay
  `none`. Threads and read run immediately. Draft and send wait on
  `root approval approve`. An unknown display name is labeled on that same
  approval. Recipients are names in `contacts.txt`, and a phone number is
  refused. Inbound `message.received` stays recorded until a route exists.
  A route still does not start an agent. The fixture does not contact a carrier.
- `connectors/finance.local` is a read-only ledger fixture. Its tools list
  transactions, receipts, and a reconcile match. They do not enter the approval
  queue and they do not transfer money. Categories are fields on the fixture
  rows. A card number, a long digit run, or a secret-shaped ledger file is
  refused at install and is not copied into Root state. There is no payment
  tool.
- `root finance intent` stores a payment intent: amount, recipient, purpose,
  and an idempotency key. The fixture provider limit is 25000 cents. A card or
  bank number is refused and not written. `root finance approve` changes the
  intent to approved and does not move money. `root approval approve` does not
  pay either. Intents are mode `0600` under `$ROOT_DIR/finance/intents.json`.
- `root-eval` is not a release claim. Its feasibility verdict remains deferred.
