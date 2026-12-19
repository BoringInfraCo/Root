//! Unit tests for the MCP request handler and provenance wiring.

use crate::http::{self, Request};
use crate::protocol;
use crate::server::{handle_line, handle_message};
use crate::session::ServerState;
use crate::Policy;
use root_work::{Repository, WorkStore};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::MutexGuard;

fn temp(tag: &str) -> PathBuf {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    std::env::temp_dir().join(format!(
        "root_mcp_unit_{tag}_{}_{}",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::SeqCst)
    ))
}

struct Fixture {
    base: PathBuf,
    repo: PathBuf,
    root_dir: PathBuf,
}

impl Fixture {
    fn new(tag: &str) -> Self {
        let base = temp(tag);
        let repo = base.join("campfire");
        let root_dir = base.join("root");
        std::fs::create_dir_all(repo.join(".git")).unwrap();
        std::fs::create_dir_all(&root_dir).unwrap();
        let repository = Repository::discover(&repo).unwrap();
        WorkStore::init_at(&root_dir, repository).unwrap();
        Self {
            base,
            repo,
            root_dir,
        }
    }

    fn state(&self, policy: Policy) -> ServerState {
        let repository = Repository::discover(&self.repo).unwrap();
        let store = WorkStore::open_at(&self.root_dir, repository.clone()).unwrap();
        ServerState::new(store, self.root_dir.clone(), repository, policy)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.base);
    }
}

/// Serialize tests that mutate `ROOT_DIR` (see AGENTS.md testing quirks) and
/// restore the previous value on drop.
struct EnvGuard {
    previous_root: Option<OsString>,
    _lock: MutexGuard<'static, ()>,
}

impl EnvGuard {
    fn set(root_dir: &Path) -> Self {
        let lock = crate::policy::lock_test_root_dir();
        let previous_root = std::env::var_os("ROOT_DIR");
        std::env::set_var("ROOT_DIR", root_dir);
        Self {
            previous_root,
            _lock: lock,
        }
    }
}

impl Drop for EnvGuard {
    fn drop(&mut self) {
        match &self.previous_root {
            Some(value) => std::env::set_var("ROOT_DIR", value),
            None => std::env::remove_var("ROOT_DIR"),
        }
    }
}

/// List files under `dir`, ignoring SQLite sidecar files that opening a WAL
/// database may touch.
fn list_files(dir: &Path) -> Vec<String> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(current) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&current) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
                continue;
            }
            let name = path
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("");
            if name.ends_with("-wal") || name.ends_with("-shm") || name.ends_with("-journal") {
                continue;
            }
            out.push(path.display().to_string());
        }
    }
    out.sort();
    out
}

fn request(state: &mut ServerState, id: i64, method: &str, params: Value) -> Value {
    let message = json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": method,
        "params": params,
    });
    handle_message(state, message).expect("request must produce a response")
}

fn initialize(state: &mut ServerState) {
    let response = request(
        state,
        1,
        "initialize",
        json!({
            "protocolVersion": "2024-11-05",
            "clientInfo": { "name": "codex", "version": "1.0" },
        }),
    );
    assert_eq!(response["result"]["serverInfo"]["name"], "root");
}

fn call(state: &mut ServerState, id: i64, name: &str, arguments: Value) -> Value {
    request(
        state,
        id,
        "tools/call",
        json!({ "name": name, "arguments": arguments }),
    )["result"]
        .clone()
}

#[test]
fn initialize_handshake_reports_capabilities_and_creates_session() {
    let fixture = Fixture::new("init");
    let mut state = fixture.state(Policy::default_allow());

    let response = request(
        &mut state,
        1,
        "initialize",
        json!({
            "protocolVersion": "2024-11-05",
            "clientInfo": { "name": "codex", "version": "1.0" },
        }),
    );

    assert_eq!(response["result"]["protocolVersion"], "2024-11-05");
    assert_eq!(response["result"]["serverInfo"]["name"], "root");
    assert_eq!(
        response["result"]["serverInfo"]["version"],
        env!("CARGO_PKG_VERSION")
    );
    assert!(response["result"]["capabilities"]["tools"].is_object());
    assert!(state.session_id().is_some());
    assert_eq!(state.agent(), Some("codex"));
    assert_eq!(state.harness(), Some("codex"));
    assert_eq!(state.client_name(), Some("codex"));
    assert_eq!(state.client_version(), Some("1.0"));
    assert_eq!(state.protocol_version(), Some("2024-11-05"));
}

#[test]
fn each_handshake_version_is_echoed() {
    for version in protocol::HANDSHAKE_PROTOCOL_VERSIONS {
        let fixture = Fixture::new("handshake");
        let mut state = fixture.state(Policy::default_allow());
        let response = request(
            &mut state,
            1,
            "initialize",
            json!({
                "protocolVersion": version,
                "clientInfo": { "name": "codex", "version": "1.0" },
            }),
        );
        assert_eq!(response["result"]["protocolVersion"], *version);
        assert_eq!(state.protocol_version(), Some(*version));
        assert!(response.get("error").is_none());
    }
}

#[test]
fn unknown_protocol_version_counter_offers_latest_handshake() {
    let fixture = Fixture::new("version");
    let mut state = fixture.state(Policy::default_allow());
    let response = request(
        &mut state,
        1,
        "initialize",
        json!({ "protocolVersion": "2099-01-01" }),
    );
    assert_eq!(
        response["result"]["protocolVersion"],
        protocol::LATEST_HANDSHAKE_PROTOCOL_VERSION
    );
    assert!(response.get("error").is_none());
}

#[test]
fn modern_version_on_initialize_is_a_handshake_counter_offer() {
    let fixture = Fixture::new("modern-init");
    let mut state = fixture.state(Policy::default_allow());
    let response = request(
        &mut state,
        1,
        "initialize",
        json!({ "protocolVersion": protocol::MODERN_PROTOCOL_VERSION }),
    );
    assert_eq!(
        response["result"]["protocolVersion"],
        protocol::LATEST_HANDSHAKE_PROTOCOL_VERSION
    );
}

#[test]
fn missing_protocol_version_is_invalid_params() {
    let fixture = Fixture::new("missing-version");
    let mut state = fixture.state(Policy::default_allow());
    let response = request(
        &mut state,
        1,
        "initialize",
        json!({ "clientInfo": { "name": "codex", "version": "1.0" } }),
    );
    assert_eq!(response["error"]["code"], -32602);
    assert!(state.session_id().is_none());
    assert!(!state.is_initialized());
}

#[test]
fn server_discover_lists_supported_versions_before_initialize() {
    let fixture = Fixture::new("discover");
    let mut state = fixture.state(Policy::default_allow());
    let response = request(&mut state, 1, "server/discover", json!({}));
    assert_eq!(
        response["result"]["supportedVersions"],
        json!(protocol::SUPPORTED_PROTOCOL_VERSIONS)
    );
    assert_eq!(response["result"]["serverInfo"]["name"], "root");
    assert_eq!(response["result"]["capabilities"], json!({ "tools": {} }));
    assert_eq!(response["result"]["resultType"], "complete");
    assert!(response["result"]["capabilities"]
        .get("resources")
        .is_none());
    assert!(response["result"]["capabilities"].get("prompts").is_none());
    assert!(!state.is_initialized());
}

#[test]
fn tools_call_before_initialize_is_not_initialized() {
    let fixture = Fixture::new("early-call");
    let mut state = fixture.state(Policy::default_allow());
    let response = request(
        &mut state,
        7,
        "tools/call",
        json!({ "name": "get_workspace", "arguments": {} }),
    );
    assert_eq!(response["error"]["code"], -32001);
    assert_eq!(response["error"]["message"], "Session not initialized");
    assert!(response["result"].is_null());
    assert!(!state.is_initialized());
}

#[test]
fn modern_request_records_provenance_once() {
    let fixture = Fixture::new("modern");
    let mut state = fixture.state(Policy::default_allow());
    let params = json!({
        "_meta": {
            "io.modelcontextprotocol/protocolVersion": "2026-07-28",
            "io.modelcontextprotocol/clientInfo": { "name": "codex", "version": "9.9.9" }
        }
    });
    let response = request(&mut state, 1, "tools/list", params.clone());
    assert!(response["result"]["tools"].is_array());
    assert_eq!(state.agent(), Some("codex"));
    assert_eq!(state.harness(), Some("codex"));
    assert_eq!(state.client_name(), Some("codex"));
    assert_eq!(state.client_version(), Some("9.9.9"));
    assert_eq!(state.protocol_version(), Some("2026-07-28"));
    let session = state.session_id().unwrap().to_string();

    let again = request(&mut state, 2, "tools/list", params);
    assert!(again["result"]["tools"].is_array());
    assert_eq!(state.session_id(), Some(session.as_str()));
}

#[test]
fn unsupported_modern_version_lists_every_supported_revision() {
    let fixture = Fixture::new("bad-modern");
    let mut state = fixture.state(Policy::default_allow());
    let response = request(
        &mut state,
        1,
        "tools/call",
        json!({
            "name": "get_workspace",
            "_meta": { "io.modelcontextprotocol/protocolVersion": "1900-01-01" }
        }),
    );
    assert_eq!(response["error"]["code"], -32022);
    assert_eq!(response["error"]["message"], "Unsupported protocol version");
    assert_eq!(
        response["error"]["data"]["supported"],
        json!(protocol::SUPPORTED_PROTOCOL_VERSIONS)
    );
    assert_eq!(response["error"]["data"]["requested"], "1900-01-01");
    assert!(!state.is_initialized());
}

#[test]
fn notification_produces_no_response() {
    let fixture = Fixture::new("notification");
    let mut state = fixture.state(Policy::default_allow());
    let response = handle_message(
        &mut state,
        json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }),
    );
    assert!(response.is_none());
}

#[test]
fn ping_returns_empty_object() {
    let fixture = Fixture::new("ping");
    let mut state = fixture.state(Policy::default_allow());
    let response = request(&mut state, 1, "ping", json!({}));
    assert_eq!(response["result"], json!({}));
}

#[test]
fn tools_list_includes_the_documented_surface() {
    let fixture = Fixture::new("list");
    let mut state = fixture.state(Policy::default_allow());
    initialize(&mut state);
    let response = request(&mut state, 1, "tools/list", json!({}));
    let names: Vec<&str> = response["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect();
    for expected in [
        "get_workspace",
        "get_goal",
        "list_records",
        "record_decision",
        "set_goal",
        "record_finding",
        "record_artifact",
        "create_checkpoint",
        "get_resume",
        "get_handoff",
        "get_environment",
        "plan_package",
        "verify_package",
        "request_install",
        "request_rollback",
        "get_agent",
    ] {
        assert!(names.contains(&expected), "missing tool {expected}");
    }
}

#[test]
fn workspace_status_returns_structured_content() {
    let fixture = Fixture::new("status");
    let mut state = fixture.state(Policy::default_allow());
    initialize(&mut state);

    let result = call(&mut state, 2, "get_workspace", json!({}));
    assert_eq!(result["isError"], false);
    assert_eq!(result["structuredContent"]["success"], true);
    assert_eq!(result["structuredContent"]["workspace"]["name"], "campfire");
    assert!(result["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("success"));
}

#[test]
fn record_decision_then_list_decisions() {
    let fixture = Fixture::new("decision");
    let mut state = fixture.state(Policy::default_allow());
    initialize(&mut state);

    let recorded = call(
        &mut state,
        2,
        "record_decision",
        json!({ "statement": "Invitations expire after 24h", "rationale": "security" }),
    );
    assert_eq!(recorded["isError"], false);
    assert_eq!(
        recorded["structuredContent"]["decision"]["statement"],
        "Invitations expire after 24h"
    );
    assert!(recorded["structuredContent"]["decision"]["provenance_id"]
        .as_str()
        .is_some());

    let listed = call(
        &mut state,
        3,
        "list_records",
        json!({ "kind": "decisions" }),
    );
    assert_eq!(listed["isError"], false);
    let decisions = listed["structuredContent"]["decisions"].as_array().unwrap();
    assert_eq!(decisions.len(), 1);
    assert_eq!(decisions[0]["statement"], "Invitations expire after 24h");
}

#[test]
fn record_finding_requires_statement() {
    let fixture = Fixture::new("finding");
    let mut state = fixture.state(Policy::default_allow());
    initialize(&mut state);

    let missing = call(&mut state, 2, "record_finding", json!({}));
    assert_eq!(missing["isError"], true);
    assert!(missing["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("statement"));

    let recorded = call(
        &mut state,
        3,
        "record_finding",
        json!({ "statement": "Consumption fails", "evidence_ref": "test output" }),
    );
    assert_eq!(recorded["isError"], false);
    assert_eq!(
        recorded["structuredContent"]["finding"]["evidence_ref"],
        "test output"
    );
}

#[test]
fn malformed_json_is_a_parse_error() {
    let fixture = Fixture::new("parse");
    let mut state = fixture.state(Policy::default_allow());
    let response = handle_line(&mut state, "{ this is not json").unwrap();
    assert_eq!(response["error"]["code"], -32700);
}

#[test]
fn unknown_method_is_method_not_found() {
    let fixture = Fixture::new("method");
    let mut state = fixture.state(Policy::default_allow());
    let response = request(&mut state, 1, "workspace.bogus", json!({}));
    assert_eq!(response["error"]["code"], -32601);
}

#[test]
fn unknown_tool_is_invalid_params() {
    let fixture = Fixture::new("unknowntool");
    let mut state = fixture.state(Policy::default_allow());
    initialize(&mut state);
    let response = request(
        &mut state,
        1,
        "tools/call",
        json!({ "name": "workspace.nope", "arguments": {} }),
    );
    assert_eq!(response["error"]["code"], -32602);
}

#[test]
fn non_object_arguments_are_invalid_params() {
    let fixture = Fixture::new("badargs");
    let mut state = fixture.state(Policy::default_allow());
    initialize(&mut state);
    let response = request(
        &mut state,
        1,
        "tools/call",
        json!({ "name": "get_workspace", "arguments": 42 }),
    );
    assert_eq!(response["error"]["code"], -32602);
}

#[test]
fn denied_record_capability_returns_tool_error() {
    let fixture = Fixture::new("denied");
    std::fs::write(
        fixture.root_dir.join("mcp.toml"),
        "[capabilities]\nrecord = \"deny\"\n",
    )
    .unwrap();
    let policy = Policy::load_at(&fixture.root_dir);
    let mut state = fixture.state(policy);
    initialize(&mut state);

    let result = call(
        &mut state,
        2,
        "record_decision",
        json!({ "statement": "Should not be recorded" }),
    );
    assert_eq!(result["isError"], true);
    assert_eq!(
        result["content"][0]["text"],
        "Unauthorized: record capability is denied by policy."
    );

    let listed = call(
        &mut state,
        3,
        "list_records",
        json!({ "kind": "decisions" }),
    );
    assert_eq!(
        listed["structuredContent"]["decisions"]
            .as_array()
            .unwrap()
            .len(),
        0
    );

    let names = tool_names(&request(&mut state, 4, "tools/list", json!({})));
    assert!(names.iter().any(|name| name == "get_workspace"));
    assert!(names.iter().any(|name| name == "list_records"));
    assert!(!names.iter().any(|name| name == "record_decision"));
    assert!(!names.iter().any(|name| name == "set_goal"));
    assert!(!names.iter().any(|name| name == "record_finding"));
    assert!(!names.iter().any(|name| name == "record_artifact"));
}

#[test]
fn mutations_record_agent_provenance() {
    let fixture = Fixture::new("provenance");
    let mut state = fixture.state(Policy::default_allow());
    initialize(&mut state);

    let result = call(
        &mut state,
        2,
        "record_decision",
        json!({ "statement": "Adopt durable provenance" }),
    );
    let provenance_id = result["structuredContent"]["decision"]["provenance_id"]
        .as_str()
        .unwrap()
        .to_string();

    let record = state.store().provenance(&provenance_id).unwrap();
    assert_eq!(record.source_type, "agent");
    assert_eq!(record.agent.as_deref(), Some("codex"));
    assert_eq!(record.harness.as_deref(), Some("codex"));
    assert_eq!(record.session_id.as_deref(), state.session_id());
    assert!(record.session_id.is_some());
}

#[test]
fn checkpoint_records_agent_provenance() {
    let fixture = Fixture::new("checkpoint_provenance");
    let mut state = fixture.state(Policy::default_allow());
    initialize(&mut state);

    let result = call(
        &mut state,
        2,
        "create_checkpoint",
        json!({ "message": "agent checkpoint" }),
    );
    assert_eq!(result["isError"], false);
    let provenance_id = result["structuredContent"]["checkpoint"]["provenance_id"]
        .as_str()
        .unwrap()
        .to_string();

    let record = state.store().provenance(&provenance_id).unwrap();
    assert_eq!(record.source_type, "agent");
    assert_eq!(record.agent.as_deref(), Some("codex"));
    assert_eq!(record.session_id.as_deref(), state.session_id());
}

#[test]
fn handoff_tool_projects_state_and_rejects_unknown_target() {
    let fixture = Fixture::new("handoff");
    let repository = Repository::discover(&fixture.repo).unwrap();
    let mut store = WorkStore::open_at(&fixture.root_dir, repository.clone()).unwrap();
    store.set_goal("Implement workspace invitations").unwrap();
    let mut state = ServerState::new(
        store,
        fixture.root_dir.clone(),
        repository,
        Policy::default_allow(),
    );
    initialize(&mut state);
    let _guard = EnvGuard::set(&fixture.root_dir);

    let decision = call(
        &mut state,
        2,
        "record_decision",
        json!({ "statement": "Tokens expire after 24h" }),
    );
    assert_eq!(decision["isError"], false);

    let checkpoint = call(
        &mut state,
        3,
        "create_checkpoint",
        json!({ "message": "agent checkpoint" }),
    );
    assert_eq!(checkpoint["isError"], false);

    let result = call(&mut state, 4, "get_handoff", json!({ "to": "claude" }));

    assert_eq!(result["isError"], false);
    assert_eq!(result["structuredContent"]["handoff"]["to"], "claude");
    assert_eq!(result["structuredContent"]["handoff"]["from"], "codex");
    assert_eq!(
        result["structuredContent"]["handoff"]["goal"]["statement"],
        "Implement workspace invitations"
    );
    assert_eq!(
        result["structuredContent"]["handoff"]["checkpoint"]["message"],
        "agent checkpoint"
    );
    assert!(
        result["structuredContent"]["handoff"]["suggested_continuation"][0]
            .as_str()
            .unwrap()
            .starts_with("Suggestion (not verified):")
    );
    assert!(result["structuredContent"]["rendered"]
        .as_str()
        .unwrap()
        .contains("Handoff"));

    let invalid = call(&mut state, 5, "get_handoff", json!({ "to": "gemini" }));
    assert_eq!(invalid["isError"], true);
    assert!(invalid["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("Supported adapters"));
}

#[test]
fn oversized_statement_is_rejected() {
    let fixture = Fixture::new("oversized");
    let mut state = fixture.state(Policy::default_allow());
    initialize(&mut state);

    let statement = "x".repeat(10_001);
    let result = call(
        &mut state,
        2,
        "record_decision",
        json!({ "statement": statement }),
    );
    assert_eq!(result["isError"], true);
    assert!(result["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("10000"));
}

#[test]
fn secret_statement_is_refused_by_mcp() {
    let fixture = Fixture::new("secret");
    let mut state = fixture.state(Policy::default_allow());
    initialize(&mut state);

    let result = call(
        &mut state,
        2,
        "record_decision",
        json!({ "statement": "password = hunter2-secret" }),
    );
    assert_eq!(result["isError"], true);
    assert!(result["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("Refusing to persist what looks like a secret"));

    let listed = call(
        &mut state,
        3,
        "list_records",
        json!({ "kind": "decisions" }),
    );
    assert_eq!(
        listed["structuredContent"]["decisions"]
            .as_array()
            .unwrap()
            .len(),
        0
    );
}

#[test]
fn tools_call_params_must_be_an_object() {
    let fixture = Fixture::new("paramsobject");
    let mut state = fixture.state(Policy::default_allow());
    initialize(&mut state);
    let response = request(&mut state, 1, "tools/call", json!("not-an-object"));
    assert_eq!(response["error"]["code"], -32602);
}

#[test]
fn tools_call_requires_string_name() {
    let fixture = Fixture::new("paramname");
    let mut state = fixture.state(Policy::default_allow());
    initialize(&mut state);
    let response = request(
        &mut state,
        1,
        "tools/call",
        json!({ "name": 42, "arguments": {} }),
    );
    assert_eq!(response["error"]["code"], -32602);
}

#[test]
fn continuity_resume_with_target_returns_steps_without_mutation() {
    let fixture = Fixture::new("resume_with");
    let mut state = fixture.state(Policy::default_allow());
    initialize(&mut state);
    let _guard = EnvGuard::set(&fixture.root_dir);

    let checkpoint = call(
        &mut state,
        2,
        "create_checkpoint",
        json!({ "message": "agent checkpoint" }),
    );
    assert_eq!(checkpoint["isError"], false);

    let files_before = list_files(&fixture.root_dir);
    let events_before = state.store().events().unwrap().len();

    let result = call(&mut state, 3, "get_resume", json!({ "with": "claude" }));

    assert_eq!(result["isError"], false);
    assert_eq!(result["structuredContent"]["target"], "claude");
    let steps = result["structuredContent"]["steps"].as_array().unwrap();
    assert_eq!(steps.len(), 7);
    assert!(steps.iter().all(|step| step["ok"].is_boolean()));

    assert_eq!(list_files(&fixture.root_dir), files_before);
    assert_eq!(state.store().events().unwrap().len(), events_before);
}

#[test]
fn continuity_resume_with_unknown_target_fails_closed() {
    let fixture = Fixture::new("resume_bad_target");
    let mut state = fixture.state(Policy::default_allow());
    initialize(&mut state);
    let _guard = EnvGuard::set(&fixture.root_dir);

    let checkpoint = call(
        &mut state,
        2,
        "create_checkpoint",
        json!({ "message": "agent checkpoint" }),
    );
    assert_eq!(checkpoint["isError"], false);

    let result = call(&mut state, 3, "get_resume", json!({ "with": "gemini" }));

    assert_eq!(result["isError"], true);
    let text = result["content"][0]["text"].as_str().unwrap();
    assert!(text.contains("Unsupported --with target"), "{text}");
    assert!(text.contains("codex, opencode, claude"), "{text}");
}

#[test]
fn continuity_resume_with_non_string_target_is_invalid() {
    let fixture = Fixture::new("resume_bad_with");
    let mut state = fixture.state(Policy::default_allow());
    initialize(&mut state);
    let _guard = EnvGuard::set(&fixture.root_dir);

    let result = call(&mut state, 2, "get_resume", json!({ "with": 42 }));

    assert_eq!(result["isError"], true);
    assert!(result["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("with"));
}

#[test]
fn continuity_resume_without_target_is_unchanged() {
    let fixture = Fixture::new("resume_plain");
    let repository = Repository::discover(&fixture.repo).unwrap();
    let mut store = WorkStore::open_at(&fixture.root_dir, repository.clone()).unwrap();
    store.set_goal("Bound the package").unwrap();
    for index in 0..12 {
        store
            .add_decision(&format!("Decision {index:02}"), None)
            .unwrap();
    }
    for index in 0..12 {
        store
            .add_finding(&format!("Finding {index:02}"), None)
            .unwrap();
    }
    let mut state = ServerState::new(
        store,
        fixture.root_dir.clone(),
        repository,
        Policy::default_allow(),
    );
    initialize(&mut state);
    let _guard = EnvGuard::set(&fixture.root_dir);

    let checkpoint = call(
        &mut state,
        2,
        "create_checkpoint",
        json!({ "message": "agent checkpoint" }),
    );
    assert_eq!(checkpoint["isError"], false);

    let result = call(&mut state, 3, "get_resume", json!({}));
    assert_eq!(result["isError"], false);
    let resume = &result["structuredContent"]["resume"];
    assert_eq!(resume["decisions"].as_array().unwrap().len(), 10);
    assert_eq!(resume["decisions_omitted"], 2);
    assert_eq!(resume["findings"].as_array().unwrap().len(), 10);
    assert_eq!(resume["findings_omitted"], 2);
    let rendered = result["structuredContent"]["rendered"].as_str().unwrap();
    assert!(rendered.contains("Root Resume"));
    assert!(rendered.contains("\nEnvironment\n"), "{rendered}");
    assert!(rendered.contains("\nDrift\n"), "{rendered}");
    assert!(!rendered.contains("\nWorkspace\n"), "{rendered}");
    assert!(rendered.contains("Suggestion (not verified):"));
    assert!(resume["suggested_continuation"][0]
        .as_str()
        .unwrap()
        .starts_with("Investigate:"));
}

#[test]
fn browser_grant_is_scoped_and_reading_it_does_not_create_state() {
    let root_dir = temp("browser_grant");
    std::fs::create_dir_all(&root_dir).unwrap();
    let _guard = EnvGuard::set(&root_dir);

    let listed = crate::computer::session().unwrap();
    assert!(listed.is_empty());
    assert!(
        !root_dir.join("computer").exists(),
        "listing grants must not create computer/"
    );
    assert!(crate::computer::require("observe", "https://example.com/inbox").is_err());
    assert!(!root_dir.join("computer").exists());

    let bad_host = crate::computer::grant("observe", "http://localhost.evil.com", 15);
    assert!(bad_host.is_err(), "{bad_host:?}");
    assert!(crate::computer::grant("observe", "http://localhost:80@evil.com", 15).is_err());
    assert!(crate::computer::grant("observe", "http://localhost:@evil.com", 15).is_err());
    assert!(crate::computer::grant("observe", "http://localhost:3000.evil.com", 15).is_err());
    assert!(crate::computer::grant("observe", "https://example.com/", 15).is_err());
    assert!(crate::computer::grant("observe", "https://example.com", 0).is_err());
    assert!(crate::computer::grant("observe", "https://example.com", 241).is_err());
    assert!(!root_dir.join("computer").exists());

    let observe = crate::computer::grant("observe", "https://example.com", 15).unwrap();
    assert!(crate::computer::require("observe", "https://example.com/inbox").is_ok());
    assert!(crate::computer::require("observe", "https://example.com").is_ok());
    assert!(crate::computer::require("act", "https://example.com/inbox").is_err());
    assert!(crate::computer::require("elevated", "https://example.com/file").is_err());
    assert!(crate::computer::require("observe", "https://evil.test/inbox").is_err());
    assert!(crate::computer::require("observe", "https://example.com.evil/inbox").is_err());

    let local = crate::computer::grant("observe", "http://localhost:3000", 15).unwrap();
    assert!(crate::computer::require("observe", "http://localhost:3000/page").is_ok());
    assert!(crate::computer::require("observe", "http://localhost/page").is_err());
    assert!(crate::computer::require("observe", "http://localhost.evil.com/page").is_err());

    let path = root_dir.join("computer/grants.json");
    let mut stored: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    for grant in stored["grants"].as_array_mut().unwrap() {
        grant["expires_at"] = json!("2000-01-01T00:00:00Z");
    }
    std::fs::write(&path, serde_json::to_vec_pretty(&stored).unwrap()).unwrap();
    let expired = crate::computer::require("observe", "https://example.com/inbox").unwrap_err();
    assert!(expired.to_string().contains("grant required"), "{expired}");

    let act = crate::computer::grant("act", "https://example.com", 15).unwrap();
    assert!(crate::computer::require("observe", "https://example.com/inbox").is_ok());
    assert!(crate::computer::require("act", "https://example.com/inbox").is_ok());
    assert!(crate::computer::require("elevated", "https://example.com/file").is_ok());
    crate::computer::revoke(&act.id).unwrap();
    assert!(crate::computer::require("act", "https://example.com/inbox").is_err());
    assert!(crate::computer::require("observe", "https://example.com/inbox").is_err());
    assert!(observe.id.starts_with("root_cs_"));
    assert!(local.id.starts_with("root_cs_"));
    assert_ne!(observe.id, local.id);

    std::fs::write(&path, b"{").unwrap();
    assert!(crate::computer::grant("act", "https://example.com", 15).is_err());
    assert_eq!(std::fs::read(&path).unwrap(), b"{");
    assert!(crate::computer::require("observe", "https://example.com/inbox").is_err());
}

fn http_request(headers: &[(&str, &str)], body: &str) -> Request {
    let mut map = HashMap::new();
    for (name, value) in headers {
        map.insert((*name).to_ascii_lowercase(), (*value).to_string());
    }
    Request {
        method: "POST".into(),
        path: "/mcp".into(),
        query: String::new(),
        headers: map,
        body: body.as_bytes().to_vec(),
    }
}

fn http_json(response: &http::Response) -> Value {
    serde_json::from_slice(&response.body).unwrap()
}

#[test]
fn modern_http_request_with_matching_header_is_accepted() {
    let fixture = Fixture::new("http-modern");
    let _guard = EnvGuard::set(&fixture.root_dir);
    let mut sessions = HashMap::new();
    let body = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "server/discover",
        "params": {
            "_meta": {
                "io.modelcontextprotocol/protocolVersion": "2026-07-28",
                "io.modelcontextprotocol/clientInfo": { "name": "codex", "version": "2.0" }
            }
        }
    })
    .to_string();
    let response = http::post(
        &mut sessions,
        &fixture.repo,
        &http_request(&[("mcp-protocol-version", "2026-07-28")], &body),
    );
    assert_eq!(
        response.status,
        200,
        "{}",
        String::from_utf8_lossy(&response.body)
    );
    let payload = http_json(&response);
    assert_eq!(
        payload["result"]["supportedVersions"],
        json!(protocol::SUPPORTED_PROTOCOL_VERSIONS)
    );
    let session = response
        .headers
        .iter()
        .find(|(name, _)| name == "Mcp-Session-Id")
        .map(|(_, value)| value.clone())
        .expect("modern request mints a session");
    assert!(sessions.contains_key(&session));

    let again = http::post(
        &mut sessions,
        &fixture.repo,
        &http_request(
            &[
                ("mcp-protocol-version", "2026-07-28"),
                ("mcp-session-id", &session),
            ],
            &body,
        ),
    );
    assert_eq!(again.status, 200);
    assert_eq!(sessions.len(), 1);
}

#[test]
fn mismatched_modern_protocol_header_is_http_400() {
    let mut sessions = HashMap::new();
    let body = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "server/discover",
        "params": {
            "_meta": { "io.modelcontextprotocol/protocolVersion": "2025-11-25" }
        }
    })
    .to_string();
    let response = http::post(
        &mut sessions,
        Path::new("."),
        &http_request(&[("MCP-Protocol-Version", "2026-07-28")], &body),
    );
    assert_eq!(response.status, 400);
    assert!(sessions.is_empty());
}

#[test]
fn unsupported_protocol_header_is_http_400_with_supported_list() {
    let mut sessions = HashMap::new();
    let body = r#"{"jsonrpc":"2.0","id":4,"method":"ping","params":{}}"#;
    let response = http::post(
        &mut sessions,
        Path::new("."),
        &http_request(&[("MCP-Protocol-Version", "1999-01-01")], body),
    );
    assert_eq!(response.status, 400);
    let payload = http_json(&response);
    assert_eq!(payload["error"]["code"], -32022);
    assert_eq!(payload["error"]["message"], "Unsupported protocol version");
    assert_eq!(
        payload["error"]["data"]["supported"],
        json!(protocol::SUPPORTED_PROTOCOL_VERSIONS)
    );
    assert_eq!(payload["error"]["data"]["requested"], "1999-01-01");
    assert_eq!(payload["id"], 4);
}

#[test]
fn uninitialized_http_tool_call_is_403() {
    let fixture = Fixture::new("http-early");
    let mut sessions = HashMap::new();
    sessions.insert("sess".into(), fixture.state(Policy::default_allow()));
    let body = json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "tools/call",
        "params": { "name": "get_workspace", "arguments": {} }
    })
    .to_string();
    let response = http::post(
        &mut sessions,
        &fixture.repo,
        &http_request(
            &[
                ("mcp-protocol-version", "2025-11-25"),
                ("mcp-session-id", "sess"),
            ],
            &body,
        ),
    );
    assert_eq!(response.status, 403);
    let payload = http_json(&response);
    assert_eq!(payload["error"]["code"], -32001);
    assert_eq!(payload["error"]["message"], "Session not initialized");
}

fn tool_names(response: &Value) -> Vec<String> {
    response["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap().to_string())
        .collect()
}

fn assert_no_nulls(value: &Value) {
    match value {
        Value::Null => panic!("null field remained in {value}"),
        Value::Object(map) => {
            for child in map.values() {
                assert_no_nulls(child);
            }
        }
        Value::Array(items) => {
            for item in items {
                assert_no_nulls(item);
            }
        }
        _ => {}
    }
}

fn http_request_query(query: &str, headers: &[(&str, &str)], body: &str) -> Request {
    let mut request = http_request(headers, body);
    request.query = query.to_string();
    request
}

#[test]
fn every_advertised_builtin_is_called_and_filters_apply() {
    let fixture = Fixture::new("surface");
    let _guard = EnvGuard::set(&fixture.root_dir);
    let artifact = fixture.repo.join("note.txt");
    std::fs::write(&artifact, b"artifact").unwrap();
    let mut state = fixture.state(Policy::default_allow());
    let init = request(
        &mut state,
        1,
        "initialize",
        json!({
            "protocolVersion": "2024-11-05",
            "clientInfo": { "name": "codex", "version": "1.0" },
        }),
    );
    let instructions = init["result"]["instructions"].as_str().unwrap();
    assert!(instructions.starts_with("Available tools: "));
    assert!(instructions.contains("get_workspace"));
    assert!(instructions.contains("request_rollback"));
    assert!(!instructions.contains("workspace.status"));
    assert!(!instructions.contains("work.record_decision"));

    let intents = fixture.root_dir.join("environment/intents.json");
    let unknown_install = call(
        &mut state,
        2,
        "request_install",
        json!({ "package": "not-a-root-package", "extra": true }),
    );
    assert_eq!(unknown_install["isError"], true);
    assert!(unknown_install["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("Unknown argument"));
    assert!(
        !intents.exists(),
        "unknown install argument created an intent"
    );
    let unknown_rollback = call(&mut state, 3, "request_rollback", json!({ "extra": true }));
    assert_eq!(unknown_rollback["isError"], true);
    assert!(unknown_rollback["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("Unknown argument"));
    assert!(
        !intents.exists(),
        "unknown rollback argument created an intent"
    );

    let list = request(&mut state, 4, "tools/list", json!({}));
    let builtins: Vec<String> = crate::tools::definitions()
        .into_iter()
        .map(|tool| tool.name.to_string())
        .collect();
    let mut cases = HashMap::<String, Value>::new();
    cases.insert("get_workspace".into(), json!({}));
    cases.insert("get_goal".into(), json!({}));
    cases.insert("list_records".into(), json!({ "kind": "decisions" }));
    cases.insert(
        "record_decision".into(),
        json!({ "statement": "Ship the tool tree", "rationale": "one surface" }),
    );
    cases.insert(
        "set_goal".into(),
        json!({ "statement": "Exercise every built-in tool" }),
    );
    cases.insert(
        "record_finding".into(),
        json!({ "statement": "Sixteen tools", "evidence_ref": "tools/list" }),
    );
    cases.insert(
        "record_artifact".into(),
        json!({ "path": artifact.display().to_string() }),
    );
    cases.insert("create_checkpoint".into(), json!({ "message": "surface" }));
    cases.insert("get_resume".into(), json!({}));
    cases.insert("get_handoff".into(), json!({ "to": "claude" }));
    cases.insert("get_environment".into(), json!({}));
    cases.insert(
        "plan_package".into(),
        json!({ "package": "not-a-root-package" }),
    );
    cases.insert(
        "verify_package".into(),
        json!({ "package": "not-a-root-package" }),
    );
    cases.insert(
        "request_install".into(),
        json!({ "package": "not-a-root-package" }),
    );
    cases.insert("request_rollback".into(), json!({}));
    cases.insert("get_agent".into(), json!({ "part": "instructions" }));

    let advertised: Vec<String> = tool_names(&list)
        .into_iter()
        .filter(|name| builtins.iter().any(|builtin| builtin == name))
        .collect();
    assert_eq!(advertised, builtins, "tools/list omitted a built-in");
    let mut described = 0usize;
    let mut description_chars = 0usize;
    let mut description_max = 0usize;
    let mut read_true = 0usize;
    let mut read_false = 0usize;
    let mut destructive_false = 0usize;
    let mut open_false = 0usize;
    for tool in list["result"]["tools"].as_array().unwrap() {
        let name = tool["name"].as_str().unwrap();
        if !builtins.iter().any(|builtin| builtin == name) {
            continue;
        }
        let description = tool["description"].as_str().unwrap();
        let length = description.chars().count();
        described += 1;
        description_chars += length;
        description_max = description_max.max(length);
        assert!(length < 250, "{name} description is {length}");
        assert!(description.contains("Unlike"), "{name}");
        assert_eq!(tool["inputSchema"]["additionalProperties"], false);
        assert!(tool["inputSchema"].get("anyOf").is_none());
        assert!(tool["inputSchema"].get("oneOf").is_none());
        if tool["annotations"]["readOnlyHint"] == true {
            read_true += 1;
        } else {
            read_false += 1;
        }
        if tool["annotations"]["destructiveHint"] == false {
            destructive_false += 1;
        }
        if tool["annotations"]["openWorldHint"] == false {
            open_false += 1;
        }
    }
    let compact = serde_json::to_vec(&list["result"]).unwrap();
    eprintln!(
        "SURFACE count={described} bytes={} tokens={} desc_avg={} desc_max={description_max} read_true={read_true} read_false={read_false} destructive_false={destructive_false} open_false={open_false}",
        compact.len(),
        compact.len() / 4,
        description_chars / described.max(1),
    );

    for name in advertised {
        let arguments = cases
            .remove(&name)
            .unwrap_or_else(|| panic!("missing test case for {name}"));
        let response = request(
            &mut state,
            5,
            "tools/call",
            json!({ "name": name.clone(), "arguments": arguments }),
        );
        assert!(
            response["result"].is_object() || response["error"].is_object(),
            "{name} produced no response: {response}"
        );
        if matches!(
            name.as_str(),
            "plan_package" | "verify_package" | "request_install"
        ) {
            continue;
        }
        assert_eq!(response["result"]["isError"], false, "{name}: {response}");
        if let Some(content) = response["result"].get("structuredContent") {
            assert_no_nulls(content);
        }
    }
    assert!(
        cases.is_empty(),
        "unused test cases: {:?}",
        cases.keys().collect::<Vec<_>>()
    );

    let read_only = request(&mut state, 6, "tools/list", json!({ "readOnly": true }));
    let read_only_names = tool_names(&read_only);
    let snake = tool_names(&request(
        &mut state,
        7,
        "tools/list",
        json!({ "read_only": true }),
    ));
    assert_eq!(read_only_names, snake);
    assert!(read_only_names.iter().any(|name| name == "get_workspace"));
    assert!(read_only_names.iter().any(|name| name == "get_agent"));
    assert!(!read_only_names.iter().any(|name| name == "record_decision"));
    assert!(!read_only_names.iter().any(|name| name == "set_goal"));
    assert!(!read_only_names
        .iter()
        .any(|name| name == "create_checkpoint"));
    assert!(!read_only_names.iter().any(|name| name == "request_install"));
    assert!(!read_only_names
        .iter()
        .any(|name| name == "request_rollback"));
    for tool in read_only["result"]["tools"].as_array().unwrap() {
        assert_eq!(
            tool["annotations"]["readOnlyHint"], true,
            "{}",
            tool["name"]
        );
    }

    let by_toolset = [
        (
            "work",
            vec![
                "get_workspace",
                "get_goal",
                "list_records",
                "record_decision",
                "set_goal",
                "record_finding",
                "record_artifact",
            ],
        ),
        (
            "continuity",
            vec!["create_checkpoint", "get_resume", "get_handoff"],
        ),
        (
            "environment",
            vec![
                "get_environment",
                "plan_package",
                "verify_package",
                "request_install",
                "request_rollback",
            ],
        ),
        ("agent", vec!["get_agent"]),
    ];
    for (toolset, expected) in by_toolset {
        let names = tool_names(&request(
            &mut state,
            8,
            "tools/list",
            json!({ "toolsets": [toolset] }),
        ));
        assert_eq!(names, expected, "{toolset}");
    }

    let still = call(
        &mut state,
        9,
        "record_decision",
        json!({ "statement": "A list filter does not hide later calls" }),
    );
    assert_eq!(still["isError"], false, "{still}");
}

#[test]
fn http_query_filters_the_session_and_the_request() {
    let fixture = Fixture::new("http-filter");
    let _guard = EnvGuard::set(&fixture.root_dir);
    let mut sessions = HashMap::new();
    let init_body = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "protocolVersion": "2024-11-05",
            "clientInfo": { "name": "codex", "version": "1" }
        }
    })
    .to_string();
    let opened = http::post(
        &mut sessions,
        &fixture.repo,
        &http_request_query("read_only=true&toolsets=work,continuity", &[], &init_body),
    );
    assert_eq!(
        opened.status,
        200,
        "{}",
        String::from_utf8_lossy(&opened.body)
    );
    let payload = http_json(&opened);
    let instructions = payload["result"]["instructions"].as_str().unwrap();
    let named = instructions
        .trim_end_matches('.')
        .split_once(": ")
        .unwrap()
        .1
        .split(", ")
        .collect::<Vec<_>>();
    assert_eq!(
        named,
        vec![
            "get_workspace",
            "get_goal",
            "list_records",
            "get_resume",
            "get_handoff",
        ]
    );
    let session = opened
        .headers
        .iter()
        .find(|(name, _)| name == "Mcp-Session-Id")
        .map(|(_, value)| value.clone())
        .unwrap();
    let list_body = json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "tools/list",
        "params": {}
    })
    .to_string();
    let listed = http::post(
        &mut sessions,
        &fixture.repo,
        &http_request_query("", &[("mcp-session-id", session.as_str())], &list_body),
    );
    assert_eq!(
        tool_names(&http_json(&listed)),
        named
            .iter()
            .map(|name| (*name).to_string())
            .collect::<Vec<_>>()
    );
    let hidden = json!({
        "jsonrpc": "2.0",
        "id": 3,
        "method": "tools/call",
        "params": { "name": "record_decision", "arguments": { "statement": "hidden" } }
    })
    .to_string();
    let called = http::post(
        &mut sessions,
        &fixture.repo,
        &http_request_query("", &[("mcp-session-id", session.as_str())], &hidden),
    );
    let called = http_json(&called);
    assert_eq!(called["result"]["isError"], true);
    assert!(called["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("not available"));

    let mut open_sessions = HashMap::new();
    let plain = http::post(
        &mut open_sessions,
        &fixture.repo,
        &http_request_query("", &[], &init_body),
    );
    let plain_session = plain
        .headers
        .iter()
        .find(|(name, _)| name == "Mcp-Session-Id")
        .map(|(_, value)| value.clone())
        .unwrap();
    let filtered = http::post(
        &mut open_sessions,
        &fixture.repo,
        &http_request_query(
            "read_only=true",
            &[("mcp-session-id", plain_session.as_str())],
            &list_body,
        ),
    );
    let filtered_names = tool_names(&http_json(&filtered));
    assert!(filtered_names.iter().any(|name| name == "get_environment"));
    assert!(!filtered_names.iter().any(|name| name == "request_install"));
    let toolsets = http::post(
        &mut open_sessions,
        &fixture.repo,
        &http_request_query(
            "toolsets=work,continuity",
            &[("mcp-session-id", plain_session.as_str())],
            &list_body,
        ),
    );
    let toolset_names = tool_names(&http_json(&toolsets));
    assert!(toolset_names.iter().any(|name| name == "get_workspace"));
    assert!(toolset_names.iter().any(|name| name == "create_checkpoint"));
    assert!(!toolset_names.iter().any(|name| name == "get_agent"));
    assert!(!toolset_names.iter().any(|name| name == "plan_package"));
}
