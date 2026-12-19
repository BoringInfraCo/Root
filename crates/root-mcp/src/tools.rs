//! MCP tool definitions, validation, and dispatch.
//!
//! Tools are deliberately narrow. Root does not expose shell execution,
//! arbitrary filesystem mutation, package installation, or Git mutation.

use crate::policy::{Policy, CAP_CHECKPOINT, CAP_ENVIRONMENT_VERIFY, CAP_READ, CAP_RECORD};
use crate::session::{ServerState, ToolView};
use root_continuity::EnvironmentState;
use root_work::{ProvenanceContext, SOURCE_AGENT};
use serde_json::{json, Value};

const MAX_STATEMENT_CHARS: usize = 10_000;
const TOOLSETS: &[&str] = &["work", "continuity", "environment", "agent"];

pub struct ToolDef {
    pub name: &'static str,
    pub description: &'static str,
    pub capability: &'static str,
    pub toolset: &'static str,
    pub read_only: bool,
    pub input_schema: Value,
    pub call: fn(&mut ServerState, &Value) -> Result<Value, ToolError>,
}

pub enum ToolError {
    Invalid(String),
    Internal(String),
}

fn empty_schema() -> Value {
    object_schema(json!({}), &[])
}

fn object_schema(properties: Value, required: &[&str]) -> Value {
    let mut schema = json!({
        "type": "object",
        "properties": properties,
        "additionalProperties": false
    });
    if !required.is_empty() {
        schema["required"] = Value::Array(required.iter().copied().map(Value::from).collect());
    }
    schema
}

fn string_prop() -> Value {
    json!({ "type": "string" })
}

pub fn definitions() -> Vec<ToolDef> {
    vec![
        ToolDef {
            name: "get_workspace",
            description: "Return workspace identity, the active goal, and record counts. Unlike get_goal, this includes decision, finding, and artifact counts.",
            capability: CAP_READ,
            toolset: "work",
            read_only: true,
            input_schema: empty_schema(),
            call: get_workspace,
        },
        ToolDef {
            name: "get_goal",
            description: "Return the active goal only. Unlike get_workspace, this omits workspace identity and record counts.",
            capability: CAP_READ,
            toolset: "work",
            read_only: true,
            input_schema: empty_schema(),
            call: get_goal,
        },
        ToolDef {
            name: "list_records",
            description: "List decision, finding, or artifact records for one kind. Unlike get_workspace, this returns the records rather than counts.",
            capability: CAP_READ,
            toolset: "work",
            read_only: true,
            input_schema: object_schema(
                json!({
                    "kind": {
                        "type": "string",
                        "enum": ["decisions", "findings", "artifacts"]
                    }
                }),
                &["kind"],
            ),
            call: list_records,
        },
        ToolDef {
            name: "record_decision",
            description: "Record a durable decision and an optional rationale. Unlike record_finding, this stores a choice rather than an observation.",
            capability: CAP_RECORD,
            toolset: "work",
            read_only: false,
            input_schema: object_schema(
                json!({
                    "statement": string_prop(),
                    "rationale": string_prop()
                }),
                &["statement"],
            ),
            call: record_decision,
        },
        ToolDef {
            name: "set_goal",
            description: "Replace the active goal statement. Unlike record_decision, this updates the goal and does not append a decision.",
            capability: CAP_RECORD,
            toolset: "work",
            read_only: false,
            input_schema: object_schema(json!({ "statement": string_prop() }), &["statement"]),
            call: set_goal,
        },
        ToolDef {
            name: "record_finding",
            description: "Record a finding and an optional evidence reference. Unlike record_decision, this stores an observation rather than a choice.",
            capability: CAP_RECORD,
            toolset: "work",
            read_only: false,
            input_schema: object_schema(
                json!({
                    "statement": string_prop(),
                    "evidence_ref": string_prop()
                }),
                &["statement"],
            ),
            call: record_finding,
        },
        ToolDef {
            name: "record_artifact",
            description: "Record a reference to an existing file path. Unlike record_finding, this stores a file reference rather than a statement.",
            capability: CAP_RECORD,
            toolset: "work",
            read_only: false,
            input_schema: object_schema(json!({ "path": string_prop() }), &["path"]),
            call: record_artifact,
        },
        ToolDef {
            name: "create_checkpoint",
            description: "Write an immutable checkpoint of work, Git, and environment state. Unlike get_resume, this stores a new checkpoint.",
            capability: CAP_CHECKPOINT,
            toolset: "continuity",
            read_only: false,
            input_schema: object_schema(json!({ "message": string_prop() }), &[]),
            call: create_checkpoint,
        },
        ToolDef {
            name: "get_resume",
            description: "Read a continuation package from a checkpoint. Unlike create_checkpoint, this does not write a checkpoint.",
            capability: CAP_READ,
            toolset: "continuity",
            read_only: true,
            input_schema: object_schema(
                json!({
                    "checkpoint_id": string_prop(),
                    "with": {
                        "type": "string",
                        "enum": ["codex", "opencode", "claude"]
                    }
                }),
                &[],
            ),
            call: get_resume,
        },
        ToolDef {
            name: "get_handoff",
            description: "Read a portable handoff package for another agent. Unlike get_resume, this is a transfer package rather than a checkpoint continuation.",
            capability: CAP_READ,
            toolset: "continuity",
            read_only: true,
            input_schema: object_schema(json!({ "to": string_prop() }), &[]),
            call: get_handoff,
        },
        ToolDef {
            name: "get_environment",
            description: "Report observed environment state only. Unlike verify_package, this does not check a named package.",
            capability: CAP_READ,
            toolset: "environment",
            read_only: true,
            input_schema: empty_schema(),
            call: get_environment,
        },
        ToolDef {
            name: "plan_package",
            description: "Preview an install for one package. Unlike request_install, this does not queue an intent or install anything.",
            capability: CAP_ENVIRONMENT_VERIFY,
            toolset: "environment",
            read_only: true,
            input_schema: object_schema(json!({ "package": string_prop() }), &["package"]),
            call: plan_package,
        },
        ToolDef {
            name: "verify_package",
            description: "Check one package and do not change the machine. Unlike plan_package, this reports verification rather than an install preview.",
            capability: CAP_ENVIRONMENT_VERIFY,
            toolset: "environment",
            read_only: true,
            input_schema: object_schema(json!({ "package": string_prop() }), &["package"]),
            call: verify_package,
        },
        ToolDef {
            name: "request_install",
            description: "Queue an install intent for one package. Unlike plan_package, this writes an intent and still does not install.",
            capability: CAP_ENVIRONMENT_VERIFY,
            toolset: "environment",
            read_only: false,
            input_schema: object_schema(json!({ "package": string_prop() }), &["package"]),
            call: request_install,
        },
        ToolDef {
            name: "request_rollback",
            description: "Queue one rollback intent and do not roll back. Unlike request_install, this does not name a package. An approved rollback restores the newest shared profile snapshot, not one agent's private change.",
            capability: CAP_ENVIRONMENT_VERIFY,
            toolset: "environment",
            read_only: false,
            input_schema: empty_schema(),
            call: request_rollback,
        },
        ToolDef {
            name: "get_agent",
            description: "Return Safe Install Protocol instructions or the capability list. Unlike get_workspace, this describes the agent contract rather than workspace records.",
            capability: CAP_READ,
            toolset: "agent",
            read_only: true,
            input_schema: object_schema(
                json!({
                    "part": {
                        "type": "string",
                        "enum": ["instructions", "capabilities"]
                    }
                }),
                &["part"],
            ),
            call: get_agent,
        },
    ]
}

pub fn find(name: &str) -> Option<ToolDef> {
    definitions().into_iter().find(|tool| tool.name == name)
}

pub(crate) fn view_allows(view: &ToolView, tool: &ToolDef) -> bool {
    if view.read_only && !tool.read_only {
        return false;
    }
    match &view.toolsets {
        Some(toolsets) => toolsets.iter().any(|name| name == tool.toolset),
        None => true,
    }
}

/// `true` when a connector tool may run under this view.
/// Connector tools are outside the four built-in toolsets.
pub(crate) fn connector_allowed(view: &ToolView, capability: &str) -> bool {
    if view.toolsets.is_some() {
        return false;
    }
    if view.read_only {
        return capability == CAP_READ;
    }
    true
}

pub(crate) fn list_for(policy: &Policy, view: &ToolView) -> Value {
    let mut tools: Vec<Value> = definitions()
        .iter()
        .filter(|tool| policy.allowed(tool.capability) && view_allows(view, tool))
        .map(listed_tool)
        .collect();
    if !view.read_only && view.toolsets.is_none() {
        tools.extend(crate::connector::mcp_tools());
    }
    json!({ "tools": tools })
}

pub fn list() -> Value {
    list_for(&Policy::default_allow(), &ToolView::all())
}

pub(crate) fn instruction_text(policy: &Policy, view: &ToolView) -> String {
    let names: Vec<&str> = definitions()
        .iter()
        .filter(|tool| policy.allowed(tool.capability) && view_allows(view, tool))
        .map(|tool| tool.name)
        .collect();
    if names.is_empty() {
        return "Available tools: none.".to_string();
    }
    format!("Available tools: {}.", names.join(", "))
}

/// Query string on `POST /mcp`. Accepts `read_only` and `readOnly`, plus
/// `toolsets` as a comma-separated list.
pub(crate) fn parse_query(query: &str) -> Result<ToolView, String> {
    if query.is_empty() {
        return Ok(ToolView::all());
    }
    let mut read_only = false;
    let mut toolsets = None;
    for pair in query.split('&') {
        if pair.is_empty() {
            continue;
        }
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        match key {
            "read_only" | "readOnly" => {
                let flag = match value {
                    "true" => true,
                    "false" => false,
                    "" if !pair.contains('=') => true,
                    _ => return Err("read_only must be true or false.".into()),
                };
                read_only = read_only || flag;
            }
            "toolsets" => {
                let names = value
                    .split(',')
                    .map(str::trim)
                    .filter(|name| !name.is_empty())
                    .map(str::to_string)
                    .collect();
                toolsets = Some(parse_toolset_names(names)?);
            }
            _ => {}
        }
    }
    Ok(ToolView {
        read_only,
        toolsets,
    })
}

/// `tools/list` params. Accepts `readOnly` and `read_only`, and `toolsets`
/// as an array of toolset names. Other keys, including `_meta`, are ignored.
pub(crate) fn parse_list_params(params: &Value) -> Result<ToolView, String> {
    if params.is_null() {
        return Ok(ToolView::all());
    }
    let Some(object) = params.as_object() else {
        return Err("tools/list params must be an object.".into());
    };
    let mut read_only = false;
    if let Some(value) = object.get("readOnly") {
        read_only = read_only || parse_flag(value)?;
    }
    if let Some(value) = object.get("read_only") {
        read_only = read_only || parse_flag(value)?;
    }
    let toolsets = if let Some(value) = object.get("toolsets") {
        let array = value
            .as_array()
            .ok_or_else(|| "toolsets must be an array.".to_string())?;
        let mut names = Vec::with_capacity(array.len());
        for item in array {
            let name = item
                .as_str()
                .ok_or_else(|| "toolsets entries must be strings.".to_string())?;
            names.push(name.to_string());
        }
        Some(parse_toolset_names(names)?)
    } else {
        None
    };
    Ok(ToolView {
        read_only,
        toolsets,
    })
}

pub fn dispatch(
    state: &mut ServerState,
    name: &str,
    arguments: &Value,
) -> Result<Value, ToolError> {
    let Some(tool) = find(name) else {
        return Err(ToolError::Invalid(format!("Unknown tool '{name}'.")));
    };
    reject_unknown_keys(&tool, arguments)?;
    (tool.call)(state, arguments)
}

fn listed_tool(tool: &ToolDef) -> Value {
    json!({
        "name": tool.name,
        "description": tool.description,
        "inputSchema": tool.input_schema,
        "annotations": {
            "readOnlyHint": tool.read_only,
            "destructiveHint": false,
            "openWorldHint": false
        }
    })
}

fn reject_unknown_keys(tool: &ToolDef, arguments: &Value) -> Result<(), ToolError> {
    let Some(object) = arguments.as_object() else {
        return Err(ToolError::Invalid(
            "Tool arguments must be an object.".into(),
        ));
    };
    let Some(properties) = tool
        .input_schema
        .get("properties")
        .and_then(Value::as_object)
    else {
        return Err(ToolError::Internal(
            "tool schema is missing properties.".into(),
        ));
    };
    for key in object.keys() {
        if !properties.contains_key(key) {
            return Err(ToolError::Invalid(format!("Unknown argument '{key}'.")));
        }
    }
    Ok(())
}

fn parse_toolset_names(names: Vec<String>) -> Result<Vec<String>, String> {
    for name in &names {
        if !TOOLSETS.contains(&name.as_str()) {
            return Err(format!(
                "Unknown toolset '{name}'. Expected work, continuity, environment, or agent."
            ));
        }
    }
    Ok(names)
}

fn parse_flag(value: &Value) -> Result<bool, String> {
    match value {
        Value::Bool(flag) => Ok(*flag),
        Value::String(text) if text == "true" => Ok(true),
        Value::String(text) if text == "false" => Ok(false),
        _ => Err("readOnly must be a boolean.".into()),
    }
}

fn get_workspace(state: &mut ServerState, _arguments: &Value) -> Result<Value, ToolError> {
    let status = state.store.status().map_err(internal)?;
    to_value(status)
}

fn get_goal(state: &mut ServerState, _arguments: &Value) -> Result<Value, ToolError> {
    let goal = state.store.active_goal().map_err(internal)?;
    Ok(json!({ "goal": goal }))
}

fn list_records(state: &mut ServerState, arguments: &Value) -> Result<Value, ToolError> {
    match required_string(arguments, "kind")?.as_str() {
        "decisions" => {
            let decisions = state.store.list_decisions().map_err(internal)?;
            Ok(json!({
                "workspace_id": state.store.workspace().id,
                "decisions": decisions,
            }))
        }
        "findings" => {
            let findings = state.store.list_findings().map_err(internal)?;
            Ok(json!({
                "workspace_id": state.store.workspace().id,
                "findings": findings,
            }))
        }
        "artifacts" => {
            let artifacts = state.store.list_artifacts().map_err(internal)?;
            Ok(json!({
                "workspace_id": state.store.workspace().id,
                "artifacts": artifacts,
            }))
        }
        _ => Err(ToolError::Invalid(
            "Argument 'kind' must be decisions, findings, or artifacts.".into(),
        )),
    }
}

fn record_decision(state: &mut ServerState, arguments: &Value) -> Result<Value, ToolError> {
    let statement = required_string(arguments, "statement")?;
    let rationale = optional_string(arguments, "rationale")?;
    let agent = state.agent.clone();
    let harness = state.harness.clone();
    let session = state.session_id.clone();
    let context = ProvenanceContext {
        source_type: SOURCE_AGENT,
        agent: agent.as_deref(),
        harness: harness.as_deref(),
        session_id: session.as_deref(),
        evidence_ref: None,
    };
    let decision = state
        .store
        .add_decision_with(&statement, rationale.as_deref(), context)
        .map_err(|error| ToolError::Invalid(error.to_string()))?;
    Ok(json!({ "decision": decision }))
}

fn record_finding(state: &mut ServerState, arguments: &Value) -> Result<Value, ToolError> {
    let statement = required_string(arguments, "statement")?;
    let evidence_ref = optional_string(arguments, "evidence_ref")?;
    let agent = state.agent.clone();
    let harness = state.harness.clone();
    let session = state.session_id.clone();
    let context = ProvenanceContext {
        source_type: SOURCE_AGENT,
        agent: agent.as_deref(),
        harness: harness.as_deref(),
        session_id: session.as_deref(),
        evidence_ref: evidence_ref.as_deref(),
    };
    let finding = state
        .store
        .add_finding_with(&statement, evidence_ref.as_deref(), context)
        .map_err(|error| ToolError::Invalid(error.to_string()))?;
    Ok(json!({ "finding": finding }))
}

fn set_goal(state: &mut ServerState, arguments: &Value) -> Result<Value, ToolError> {
    let statement = required_string(arguments, "statement")?;
    let report = root_work::goal_set(&state.repository.root, &statement)
        .map_err(|error| ToolError::Invalid(error.to_string()))?;
    to_value(report)
}

fn record_artifact(state: &mut ServerState, arguments: &Value) -> Result<Value, ToolError> {
    let path = required_string(arguments, "path")?;
    let report = root_work::artifact_add(&state.repository.root, &path)
        .map_err(|error| ToolError::Invalid(error.to_string()))?;
    to_value(report)
}

fn create_checkpoint(state: &mut ServerState, arguments: &Value) -> Result<Value, ToolError> {
    let message = optional_string(arguments, "message")?;
    let agent = state.agent.clone();
    let harness = state.harness.clone();
    let session = state.session_id.clone();
    let context = ProvenanceContext {
        source_type: SOURCE_AGENT,
        agent: agent.as_deref(),
        harness: harness.as_deref(),
        session_id: session.as_deref(),
        evidence_ref: None,
    };
    let repository = state.repository.clone();
    let root_dir = state.root_dir.clone();
    let report = root_continuity::create_on_store(
        &mut state.store,
        &repository,
        &root_dir,
        message.as_deref(),
        context,
    )
    .map_err(|error| ToolError::Invalid(error.to_string()))?;
    to_value(report)
}

fn get_resume(state: &mut ServerState, arguments: &Value) -> Result<Value, ToolError> {
    let checkpoint_id = optional_string(arguments, "checkpoint_id")?;
    let target = optional_string(arguments, "with")?;
    if let Some(target) = target.as_deref() {
        let report =
            root_continuity::resume_with(&state.repository.root, checkpoint_id.as_deref(), target)
                .map_err(|error| ToolError::Invalid(error.to_string()))?;
        return to_value(report);
    }
    let report = root_continuity::resume(&state.repository.root, checkpoint_id.as_deref())
        .map_err(|error| ToolError::Invalid(error.to_string()))?;
    let rendered = root_continuity::render_resume(&report);
    Ok(json!({
        "resume": report,
        "rendered": rendered,
    }))
}

fn get_handoff(state: &mut ServerState, arguments: &Value) -> Result<Value, ToolError> {
    let to = optional_string(arguments, "to")?;
    let report = root_continuity::handoff(&state.repository.root, to.as_deref())
        .map_err(|error| ToolError::Invalid(error.to_string()))?;
    let rendered = root_continuity::render_handoff(&report);
    Ok(json!({
        "handoff": report,
        "rendered": rendered,
    }))
}

fn plan_package(_state: &mut ServerState, arguments: &Value) -> Result<Value, ToolError> {
    let package = required_string(arguments, "package")?;
    let report = crate::environment_intent::plan(&package).map_err(map_environment)?;
    to_value(report)
}

fn verify_package(_state: &mut ServerState, arguments: &Value) -> Result<Value, ToolError> {
    let package = required_string(arguments, "package")?;
    crate::environment_intent::verify_package(&package).map_err(map_environment)
}

fn request_install(_state: &mut ServerState, arguments: &Value) -> Result<Value, ToolError> {
    let package = required_string(arguments, "package")?;
    let queued = crate::environment_intent::apply(&package).map_err(map_environment)?;
    to_value(queued)
}

fn request_rollback(_state: &mut ServerState, _arguments: &Value) -> Result<Value, ToolError> {
    let queued = crate::environment_intent::rollback().map_err(map_environment)?;
    to_value(queued)
}

fn map_environment(error: anyhow::Error) -> ToolError {
    let message = error.to_string();
    if message.contains("does not support")
        || message.contains("was not found")
        || message.contains("not found in nixpkgs")
    {
        ToolError::Invalid(message)
    } else {
        ToolError::Internal(message)
    }
}

fn get_environment(state: &mut ServerState, _arguments: &Value) -> Result<Value, ToolError> {
    let environment = EnvironmentState::capture_at(&state.root_dir).map_err(internal)?;
    Ok(json!({ "environment": environment }))
}

fn get_agent(state: &mut ServerState, arguments: &Value) -> Result<Value, ToolError> {
    match required_string(arguments, "part")?.as_str() {
        "instructions" => agent_instructions(state),
        "capabilities" => agent_capabilities(state),
        _ => Err(ToolError::Invalid(
            "Argument 'part' must be instructions or capabilities.".into(),
        )),
    }
}

fn agent_instructions(_state: &ServerState) -> Result<Value, ToolError> {
    let protocol = root_agent::AgentProtocol::new();
    let markdown = protocol.to_markdown();
    Ok(json!({
        "name": protocol.name,
        "version": protocol.version,
        "description": protocol.description,
        "markdown": markdown,
        "steps": protocol.steps,
        "restrictions": protocol.restrictions,
    }))
}

fn agent_capabilities(state: &ServerState) -> Result<Value, ToolError> {
    let capabilities: Vec<Value> = crate::registry::registered()
        .into_iter()
        .map(|tool| {
            json!({
                "name": tool.name,
                "namespace": tool.namespace,
                "capability": tool.capability,
                "description": tool.description,
                "allowed": state.policy.allowed(&tool.capability),
            })
        })
        .collect();
    Ok(json!({ "capabilities": capabilities }))
}

fn required_string(arguments: &Value, key: &str) -> Result<String, ToolError> {
    let value = arguments
        .get(key)
        .ok_or_else(|| ToolError::Invalid(format!("Missing required argument '{key}'.")))?;
    let text = value
        .as_str()
        .ok_or_else(|| ToolError::Invalid(format!("Argument '{key}' must be a string.")))?;
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Err(ToolError::Invalid(format!(
            "Argument '{key}' must not be empty."
        )));
    }
    if trimmed.chars().count() > MAX_STATEMENT_CHARS {
        return Err(ToolError::Invalid(format!(
            "Argument '{key}' exceeds {MAX_STATEMENT_CHARS} characters."
        )));
    }
    Ok(trimmed.to_string())
}

fn optional_string(arguments: &Value, key: &str) -> Result<Option<String>, ToolError> {
    match arguments.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => {
            if text.chars().count() > MAX_STATEMENT_CHARS {
                return Err(ToolError::Invalid(format!(
                    "Argument '{key}' exceeds {MAX_STATEMENT_CHARS} characters."
                )));
            }
            Ok(Some(text.clone()))
        }
        Some(_) => Err(ToolError::Invalid(format!(
            "Argument '{key}' must be a string."
        ))),
    }
}

fn to_value<T: serde::Serialize>(value: T) -> Result<Value, ToolError> {
    serde_json::to_value(value).map_err(|error| ToolError::Internal(error.to_string()))
}

fn internal(error: anyhow::Error) -> ToolError {
    ToolError::Internal(error.to_string())
}

#[cfg(test)]
mod agent_instructions {
    use super::*;
    use crate::policy::Policy;
    use crate::session::ServerState;
    use root_work::{Repository, WorkStore};
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    struct Fixture {
        base: PathBuf,
        state: ServerState,
    }

    impl Fixture {
        fn new() -> Self {
            static COUNTER: AtomicU64 = AtomicU64::new(0);
            let base = std::env::temp_dir().join(format!(
                "root_mcp_agent_tools_{}_{}",
                std::process::id(),
                COUNTER.fetch_add(1, Ordering::Relaxed)
            ));
            let repo = base.join("repo");
            let root_dir = base.join("root");
            std::fs::create_dir_all(repo.join(".git")).unwrap();
            std::fs::create_dir_all(&root_dir).unwrap();
            let repository = Repository::discover(&repo).unwrap();
            WorkStore::init_at(&root_dir, repository.clone()).unwrap();
            let store = WorkStore::open_at(&root_dir, repository.clone()).unwrap();
            let state = ServerState::new(store, root_dir, repository, Policy::default_allow());
            Self { base, state }
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.base);
        }
    }

    fn unwrap_tool(result: Result<Value, ToolError>) -> Value {
        match result {
            Ok(value) => value,
            Err(ToolError::Invalid(message) | ToolError::Internal(message)) => {
                panic!("{message}")
            }
        }
    }

    #[test]
    fn get_agent_is_a_read_tool_with_a_part_argument() {
        let tool = definitions()
            .into_iter()
            .find(|tool| tool.name == "get_agent")
            .unwrap();
        assert_eq!(tool.capability, CAP_READ);
        assert!(tool.read_only);
        assert_eq!(tool.input_schema["required"][0], "part");
        assert_eq!(
            tool.input_schema["properties"]["part"]["enum"],
            json!(["instructions", "capabilities"])
        );
    }

    #[test]
    fn get_agent_instructions_returns_the_safe_install_protocol() {
        let mut fixture = Fixture::new();
        let result = unwrap_tool(dispatch(
            &mut fixture.state,
            "get_agent",
            &json!({ "part": "instructions" }),
        ));
        assert_eq!(result["name"], "Root Safe Install Protocol");
        assert_eq!(result["version"], "1.0.0");
        let markdown = result["markdown"].as_str().unwrap();
        assert!(markdown.contains("Root Safe Install Protocol"));
        assert!(markdown.contains("root doctor --json"));
        let steps = result["steps"].as_array().unwrap();
        assert_eq!(steps.len(), 5);
        assert_eq!(steps[0]["order"], 1);
        assert_eq!(steps[0]["command"], "root doctor --json");
        assert_eq!(steps[0]["required"], true);
        assert_eq!(steps[4]["command"], "root rollback --last --json");
        assert_eq!(steps[4]["required"], false);
        assert_eq!(result["restrictions"].as_array().unwrap().len(), 5);
    }

    #[test]
    fn get_agent_capabilities_lists_get_workspace_and_get_agent() {
        let mut fixture = Fixture::new();
        let result = unwrap_tool(dispatch(
            &mut fixture.state,
            "get_agent",
            &json!({ "part": "capabilities" }),
        ));
        let capabilities = result["capabilities"].as_array().unwrap();
        for name in ["get_workspace", "get_agent"] {
            let tool = capabilities
                .iter()
                .find(|tool| tool["name"] == name)
                .unwrap_or_else(|| panic!("missing {name}"));
            assert_eq!(tool["capability"], "read");
            assert_eq!(tool["allowed"], true);
            assert!(tool["description"].is_string());
            assert!(tool["namespace"].is_string());
            assert!(tool.get("secret").is_none());
        }
    }

    #[test]
    fn get_environment_reports_observed_state_only() {
        let mut fixture = Fixture::new();
        let result = unwrap_tool(dispatch(&mut fixture.state, "get_environment", &json!({})));
        assert!(result["environment"].is_object());
        assert!(result.get("verified").is_none());
    }

    #[test]
    fn unknown_argument_is_rejected_before_dispatch_side_effects() {
        let mut fixture = Fixture::new();
        let error = dispatch(
            &mut fixture.state,
            "request_rollback",
            &json!({ "extra": true }),
        )
        .unwrap_err();
        match error {
            ToolError::Invalid(message) => assert!(message.contains("Unknown argument 'extra'")),
            ToolError::Internal(message) => panic!("{message}"),
        }
        let error = dispatch(
            &mut fixture.state,
            "get_workspace",
            &json!({ "extra": true }),
        )
        .unwrap_err();
        match error {
            ToolError::Invalid(message) => assert!(message.contains("Unknown argument")),
            ToolError::Internal(message) => panic!("{message}"),
        }
    }
}

#[cfg(test)]
mod surface {
    use super::*;

    #[test]
    fn builtin_surface_is_the_sixteen_tool_tree() {
        let tools = definitions();
        let names: Vec<&str> = tools.iter().map(|tool| tool.name).collect();
        assert_eq!(
            names,
            vec![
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
            ]
        );
        let writes = [
            "record_decision",
            "set_goal",
            "record_finding",
            "record_artifact",
            "create_checkpoint",
            "request_install",
            "request_rollback",
        ];
        for tool in &tools {
            assert!(tool.description.chars().count() < 250, "{}", tool.name);
            assert!(tool.description.contains("Unlike"), "{}", tool.name);
            assert_eq!(tool.input_schema["type"], "object", "{}", tool.name);
            assert_eq!(
                tool.input_schema["additionalProperties"], false,
                "{}",
                tool.name
            );
            assert!(tool.input_schema.get("anyOf").is_none(), "{}", tool.name);
            assert!(tool.input_schema.get("oneOf").is_none(), "{}", tool.name);
            let properties = tool.input_schema["properties"].as_object().unwrap();
            assert!(
                properties
                    .values()
                    .all(|value| { value.get("type").and_then(Value::as_str) != Some("object") }),
                "{} schema is not flat",
                tool.name
            );
            let listed = listed_tool(tool);
            assert_eq!(listed["annotations"]["readOnlyHint"], tool.read_only);
            assert_eq!(listed["annotations"]["destructiveHint"], false);
            assert_eq!(listed["annotations"]["openWorldHint"], false);
            assert_eq!(
                writes.contains(&tool.name),
                !tool.read_only,
                "{}",
                tool.name
            );
        }
        assert_eq!(
            tools
                .iter()
                .find(|tool| tool.name == "set_goal")
                .unwrap()
                .capability,
            CAP_RECORD
        );
        assert_eq!(
            tools
                .iter()
                .find(|tool| tool.name == "record_artifact")
                .unwrap()
                .capability,
            CAP_RECORD
        );
        assert_eq!(
            tools
                .iter()
                .find(|tool| tool.name == "create_checkpoint")
                .unwrap()
                .capability,
            CAP_CHECKPOINT
        );
        for name in [
            "plan_package",
            "verify_package",
            "request_install",
            "request_rollback",
        ] {
            assert_eq!(
                tools
                    .iter()
                    .find(|tool| tool.name == name)
                    .unwrap()
                    .capability,
                CAP_ENVIRONMENT_VERIFY,
                "{name}"
            );
        }
        assert_eq!(
            tools
                .iter()
                .find(|tool| tool.name == "get_environment")
                .unwrap()
                .capability,
            CAP_READ
        );
        assert!(tools
            .iter()
            .find(|tool| tool.name == "request_rollback")
            .unwrap()
            .input_schema["properties"]
            .as_object()
            .unwrap()
            .is_empty());
    }
}
