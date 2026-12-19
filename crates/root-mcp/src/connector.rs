//! Local connector packages.
//!
//! A package is a content-addressed manifest plus an executable. Root stores
//! credential names, not values. Write and destructive tools wait on a separate
//! approval. The child process gets a scrubbed environment, an empty working
//! directory, a timeout, and an output cap. This is not a kernel sandbox:
//! network and filesystem grants other than `none` are rejected until they can
//! be enforced.

use crate::auth;
use crate::policy;
use crate::registry::RegisteredCapability;
use crate::tools::ToolError;
use anyhow::{Context, Result};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const SCHEMA: u32 = 1;
const RESERVED: &[&str] = &["workspace", "work", "continuity", "environment", "mcp"];

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    schema: u32,
    id: String,
    version: String,
    publisher: String,
    executable: String,
    executable_sha256: String,
    tools: Vec<ToolSpec>,
    events: Vec<String>,
    credentials: Vec<CredentialSpec>,
    network: Vec<String>,
    filesystem: Vec<String>,
    limits: Limits,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ToolSpec {
    name: String,
    description: String,
    risk: Risk,
    input_schema: Value,
    idempotent: bool,
    /// Session grant this tool requires: observe, act, or elevated.
    #[serde(default)]
    grant: Option<String>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum Risk {
    Read,
    Write,
    Destructive,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct CredentialSpec {
    name: String,
    scopes: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Limits {
    timeout_ms: u64,
    max_output_bytes: u64,
    max_calls: u64,
    window_seconds: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct Index {
    connectors: Vec<Installed>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Installed {
    id: String,
    enabled: bool,
    manifest_sha256: String,
    executable_sha256: String,
    credentials: Vec<StoredCredential>,
    recent_calls: Vec<u64>,
    results: Vec<StoredResult>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct StoredCredential {
    name: String,
    scopes: Vec<String>,
    bound: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct StoredResult {
    key: String,
    content: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct ApprovalFile {
    approvals: Vec<Approval>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Approval {
    id: String,
    connector_id: String,
    tool: String,
    risk: String,
    args_sha256: String,
    status: String,
    created_at: String,
}

#[derive(Debug, Serialize)]
pub struct InstallReport {
    pub id: String,
    pub enabled: bool,
    pub executable_sha256: String,
    pub manifest_sha256: String,
}

#[derive(Debug, Serialize)]
pub struct ConnectorSummary {
    pub id: String,
    pub version: String,
    pub publisher: String,
    pub enabled: bool,
    pub tools: usize,
    pub credentials_bound: usize,
    pub credentials_required: usize,
}

#[derive(Debug, Serialize)]
pub struct ConnectorDetail {
    pub id: String,
    pub version: String,
    pub publisher: String,
    pub enabled: bool,
    pub executable_sha256: String,
    pub manifest_sha256: String,
    pub intact: bool,
    pub tools: Vec<ToolView>,
    pub events: Vec<String>,
    pub credentials: Vec<CredentialView>,
    pub network: Vec<String>,
    pub filesystem: Vec<String>,
    pub isolation: &'static str,
}

#[derive(Debug, Serialize)]
pub struct ToolView {
    pub name: String,
    pub risk: String,
    pub idempotent: bool,
    pub description: String,
    pub grant: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct CredentialView {
    pub name: String,
    pub scopes: Vec<String>,
    pub bound: bool,
}

#[derive(Debug, Serialize)]
pub struct AuthPlan {
    pub id: String,
    pub credentials: Vec<CredentialView>,
}

#[derive(Debug, Serialize)]
pub struct ApprovalView {
    pub id: String,
    pub connector_id: String,
    pub tool: String,
    pub risk: String,
    pub status: String,
    pub args_sha256: String,
    pub created_at: String,
}

pub fn install(manifest_path: &Path, package_dir: &Path) -> Result<InstallReport> {
    let manifest = load_manifest(manifest_path)?;
    let source = package_dir.join(&manifest.executable);
    if manifest.id.starts_with("finance.") {
        crate::finance::screen_package(package_dir)?;
    }
    let digest =
        sha256_file(&source).with_context(|| format!("could not hash {}", source.display()))?;
    if digest != manifest.executable_sha256 {
        anyhow::bail!(
            "executable digest mismatch for {}: manifest {} actual {digest}",
            manifest.id,
            manifest.executable_sha256
        );
    }
    let _lock = lock_host()?;
    let mut index = read_index()?;
    if index.connectors.iter().any(|item| item.id == manifest.id) {
        anyhow::bail!("connector {} is already installed", manifest.id);
    }
    let dir = package_dir_for(&manifest.id)?;
    fs::create_dir_all(dir.join("bin")).and_then(|_| fs::create_dir_all(dir.join("run")))?;
    let stored_manifest = dir.join("manifest.json");
    fs::copy(manifest_path, &stored_manifest)?;
    let stored_bin = dir.join("bin").join(&manifest.executable);
    fs::copy(&source, &stored_bin)?;
    let files = dir.join("files");
    fs::create_dir_all(&files)?;
    for entry in fs::read_dir(package_dir).context("could not read connector package")? {
        let entry = entry?;
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let name = entry.file_name();
        if name == std::ffi::OsStr::new("manifest.json")
            || name == std::ffi::OsStr::new(&manifest.executable)
        {
            continue;
        }
        fs::copy(&path, files.join(name))?;
    }
    let mut permissions = fs::metadata(&stored_bin)?.permissions();
    permissions.set_mode(0o700);
    fs::set_permissions(&stored_bin, permissions)?;
    let manifest_sha = sha256_file(&stored_manifest)?;
    index.connectors.push(Installed {
        id: manifest.id.clone(),
        enabled: false,
        manifest_sha256: manifest_sha.clone(),
        executable_sha256: digest.clone(),
        credentials: manifest
            .credentials
            .iter()
            .map(|item| StoredCredential {
                name: item.name.clone(),
                scopes: item.scopes.clone(),
                bound: false,
            })
            .collect(),
        recent_calls: Vec::new(),
        results: Vec::new(),
    });
    write_index(&index)?;
    audit(&manifest.id, "", "install", &digest, "installed")?;
    Ok(InstallReport {
        id: manifest.id,
        enabled: false,
        executable_sha256: digest,
        manifest_sha256: manifest_sha,
    })
}

pub fn list() -> Result<Vec<ConnectorSummary>> {
    let _lock = lock_host()?;
    let index = read_index()?;
    index
        .connectors
        .iter()
        .map(|item| {
            let manifest = load_installed(&item.id)?;
            let bound = item.credentials.iter().filter(|cred| cred.bound).count();
            Ok(ConnectorSummary {
                id: item.id.clone(),
                version: manifest.version,
                publisher: manifest.publisher,
                enabled: item.enabled,
                tools: manifest.tools.len(),
                credentials_bound: bound,
                credentials_required: item.credentials.len(),
            })
        })
        .collect()
}

pub fn inspect(id: &str) -> Result<ConnectorDetail> {
    let _lock = lock_host()?;
    let index = read_index()?;
    let item = installed(&index, id)?;
    detail(item)
}

pub fn enable(id: &str) -> Result<ConnectorDetail> {
    let _lock = lock_host()?;
    let mut index = read_index()?;
    let position = position(&index, id)?;
    {
        let manifest = load_installed(id)?;
        ensure_intact(&index.connectors[position], &manifest)?;
        health_check(&index.connectors[position], &manifest)?;
    }
    index.connectors[position].enabled = true;
    write_index(&index)?;
    audit(id, "", "enable", "", "enabled")?;
    detail(&index.connectors[position])
}

pub fn disable(id: &str) -> Result<ConnectorDetail> {
    let _lock = lock_host()?;
    let mut index = read_index()?;
    let position = position(&index, id)?;
    index.connectors[position].enabled = false;
    write_index(&index)?;
    audit(id, "", "disable", "", "disabled")?;
    detail(&index.connectors[position])
}

pub fn remove(id: &str) -> Result<InstallReport> {
    let _lock = lock_host()?;
    let mut index = read_index()?;
    let position = position(&index, id)?;
    let removed = index.connectors.remove(position);
    write_index(&index)?;
    let _ = fs::remove_dir_all(package_dir_for(id)?);
    let mut approvals = read_approvals()?;
    approvals.approvals.retain(|item| item.connector_id != id);
    write_approvals(&approvals)?;
    audit(id, "", "remove", &removed.executable_sha256, "removed")?;
    Ok(InstallReport {
        id: id.to_string(),
        enabled: false,
        executable_sha256: removed.executable_sha256,
        manifest_sha256: removed.manifest_sha256,
    })
}

pub fn auth_plan(id: &str) -> Result<AuthPlan> {
    let _lock = lock_host()?;
    let index = read_index()?;
    let item = installed(&index, id)?;
    Ok(AuthPlan {
        id: id.to_string(),
        credentials: credential_views(item),
    })
}

pub fn auth_bind(id: &str, name: &str) -> Result<AuthPlan> {
    let _lock = lock_host()?;
    if std::env::var_os(name).is_none() {
        anyhow::bail!("credential {name} is not present in the environment");
    }
    let mut index = read_index()?;
    let position = position(&index, id)?;
    let Some(credential) = index.connectors[position]
        .credentials
        .iter_mut()
        .find(|item| item.name == name)
    else {
        anyhow::bail!("connector {id} does not require credential {name}");
    };
    credential.bound = true;
    write_index(&index)?;
    audit(id, "", "auth.bind", name, "bound")?;
    Ok(AuthPlan {
        id: id.to_string(),
        credentials: credential_views(&index.connectors[position]),
    })
}

pub fn auth_revoke(id: &str, name: &str) -> Result<AuthPlan> {
    let _lock = lock_host()?;
    let mut index = read_index()?;
    let position = position(&index, id)?;
    let Some(credential) = index.connectors[position]
        .credentials
        .iter_mut()
        .find(|item| item.name == name)
    else {
        anyhow::bail!("connector {id} does not require credential {name}");
    };
    credential.bound = false;
    write_index(&index)?;
    audit(id, "", "auth.revoke", name, "revoked")?;
    Ok(AuthPlan {
        id: id.to_string(),
        credentials: credential_views(&index.connectors[position]),
    })
}

pub fn approval_list() -> Result<Vec<ApprovalView>> {
    let _lock = lock_host()?;
    Ok(read_approvals()?
        .approvals
        .iter()
        .map(approval_view)
        .collect())
}

pub fn approval_decide(id: &str, approve: bool) -> Result<ApprovalView> {
    let _lock = lock_host()?;
    let mut file = read_approvals()?;
    let Some(item) = file.approvals.iter_mut().find(|item| item.id == id) else {
        anyhow::bail!("unknown approval {id}");
    };
    if item.status != "pending" {
        anyhow::bail!("approval {id} is already {}", item.status);
    }
    item.status = if approve { "approved" } else { "denied" }.to_string();
    let view = approval_view(item);
    write_approvals(&file)?;
    audit(
        &view.connector_id,
        &view.tool,
        "approval",
        &view.args_sha256,
        &view.status,
    )?;
    Ok(view)
}

pub fn enabled_capabilities() -> Result<Vec<RegisteredCapability>> {
    if host_dir_existing().is_none() {
        return Ok(Vec::new());
    }
    let Ok(_lock) = lock_host() else {
        return Ok(Vec::new());
    };
    let Ok(index) = read_index() else {
        return Ok(Vec::new());
    };
    let mut tools = Vec::new();
    for item in index.connectors.iter().filter(|item| item.enabled) {
        let Ok(manifest) = load_installed(&item.id) else {
            continue;
        };
        for tool in &manifest.tools {
            tools.push(RegisteredCapability {
                name: tool.name.clone(),
                namespace: tool
                    .name
                    .split('.')
                    .next()
                    .unwrap_or(&tool.name)
                    .to_string(),
                capability: risk_name(tool.risk).to_string(),
                description: tool.description.clone(),
            });
        }
    }
    Ok(tools)
}

fn invalid_connector_policy() -> bool {
    match policy::root_dir() {
        Ok(root) => policy::Policy::load_at(&root).source() == "invalid",
        Err(_) => false,
    }
}

/// `read = "deny"` blocks connector tools whose risk is read.
/// Write and destructive tools keep the approval queue.
fn policy_allows_read() -> bool {
    match policy::root_dir() {
        Ok(root) => policy::Policy::load_at(&root).allowed(policy::CAP_READ),
        Err(_) => true,
    }
}

pub fn mcp_tools() -> Vec<Value> {
    if invalid_connector_policy() {
        return Vec::new();
    }
    if host_dir_existing().is_none() {
        return Vec::new();
    }
    enabled_capabilities()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|tool| {
            let manifest = load_installed(
                tool.name
                    .split('.')
                    .take(2)
                    .collect::<Vec<_>>()
                    .join(".")
                    .as_str(),
            )
            .ok()?;
            let spec = manifest.tools.iter().find(|item| item.name == tool.name)?;
            Some(serde_json::json!({
                "name": spec.name,
                "description": spec.description,
                "inputSchema": published_input_schema(&spec.input_schema),
                "annotations": risk_annotations(spec.risk),
            }))
        })
        .collect()
}

fn published_input_schema(schema: &Value) -> Value {
    let mut schema = schema.clone();
    if let Some(object) = schema.as_object_mut() {
        if !object.contains_key("additionalProperties") {
            object.insert("additionalProperties".to_string(), Value::Bool(false));
        }
    }
    schema
}

fn risk_annotations(risk: Risk) -> Value {
    let (read_only, destructive) = match risk {
        Risk::Read => (true, false),
        Risk::Write => (false, false),
        Risk::Destructive => (false, true),
    };
    serde_json::json!({
        "readOnlyHint": read_only,
        "destructiveHint": destructive,
        "openWorldHint": false,
    })
}

/// `None` when `name` is not an enabled connector tool.
/// An invalid policy is a tool error and does not run the connector.
pub fn invoke(name: &str, arguments: &Value) -> Option<Result<Value, ToolError>> {
    if invalid_connector_policy() {
        return Some(Err(ToolError::Invalid(
            "invalid policy; connector tools are unavailable".to_string(),
        )));
    }
    let outcome = invoke_inner(name, arguments);
    match outcome {
        Ok(None) => None,
        Ok(Some(payload)) => Some(Ok(payload)),
        Err(error) => Some(Err(ToolError::Invalid(error.to_string()))),
    }
}

fn invoke_inner(name: &str, arguments: &Value) -> Result<Option<Value>> {
    if host_dir_existing().is_none() {
        return Ok(None);
    }
    let _lock = match lock_host() {
        Ok(lock) => lock,
        Err(_) => return Ok(None),
    };
    let mut index = match read_index() {
        Ok(index) => index,
        Err(_) => return Ok(None),
    };
    let Some(position) = index.connectors.iter().position(|item| {
        item.enabled
            && load_installed(&item.id)
                .ok()
                .is_some_and(|manifest| manifest.tools.iter().any(|tool| tool.name == name))
    }) else {
        return Ok(None);
    };
    let manifest = load_installed(&index.connectors[position].id)?;
    let tool = manifest
        .tools
        .iter()
        .find(|tool| tool.name == name)
        .unwrap()
        .clone();
    // Unknown keys never reach the rate-limit index, finance projection,
    // approval queue, or a child process. Declared keys continue through
    // the grant and approval path below.
    reject_unknown_arguments(&tool, arguments)?;
    // A configured read deny stops read-risk tools before rate limits,
    // the approval queue, and the child. Write and destructive tools
    // still use the connector approval path below.
    if tool.risk == Risk::Read && !policy_allows_read() {
        anyhow::bail!("policy denies read");
    }
    ensure_intact(&index.connectors[position], &manifest)?;
    let args_hash = sha256_bytes(&canonical(arguments));
    let correlation = auth::random_hex(8)?;

    if let Some(kind) = tool.grant.clone() {
        let target = arguments
            .get("target")
            .and_then(Value::as_str)
            .unwrap_or("");
        if let Err(error) = crate::computer::require(&kind, target) {
            audit(&manifest.id, name, "call", &args_hash, "grant_required")?;
            drop(_lock);
            anyhow::bail!("{error}");
        }
    }

    let unknown = match messaging_unknown(&manifest.id, name, arguments) {
        Ok(unknown) => unknown,
        Err(error) => {
            audit(&manifest.id, name, "call", &args_hash, "recipient_invalid")?;
            drop(_lock);
            return Err(error);
        }
    };

    let needs_queue = match tool.risk {
        Risk::Read => false,
        Risk::Write => tool.grant.as_deref() != Some("act"),
        Risk::Destructive => true,
    };
    if needs_queue {
        let gate = gate_approval(&manifest.id, &tool, &args_hash)?;
        if let Some(message) = gate {
            let denied = message.starts_with("approval denied");
            let status = if denied {
                "denied"
            } else if unknown {
                "unknown_recipient"
            } else {
                "approval_required"
            };
            let message = if unknown && !denied {
                format!("unknown recipient: {message}")
            } else {
                message
            };
            audit(&manifest.id, name, "call", &args_hash, status)?;
            drop(_lock);
            anyhow::bail!("{message}");
        }
    }

    let replay_key = format!("{name}:{args_hash}");
    if tool.idempotent {
        if let Some(content) = index.connectors[position]
            .results
            .iter()
            .find(|item| item.key == replay_key)
            .map(|item| item.content.clone())
        {
            audit(&manifest.id, name, "call", &args_hash, "replay")?;
            return Ok(Some(call_payload(&correlation, &content)));
        }
    }

    enforce_rate(&mut index.connectors[position], &manifest.limits)?;
    write_index(&index)?;
    drop(_lock);

    // Finance tools are read-only projections of the installed fixture files.
    // The child is not asked, so it cannot report a transfer.
    let value = if manifest.id.starts_with("finance.") {
        let content = match crate::finance::project(&manifest.id, name) {
            Ok(content) => content,
            Err(error) => {
                let _lock = lock_host()?;
                audit(&manifest.id, name, "call", &args_hash, "refused")?;
                drop(_lock);
                return Err(error);
            }
        };
        serde_json::json!({"ok": true, "content": content})
    } else {
        run_process(
            &manifest,
            &index.connectors[position],
            "call",
            name,
            arguments,
        )?
    };
    let content = redact_output(value.get("content").and_then(Value::as_str).unwrap_or(""));

    let _lock = lock_host()?;
    let mut index = read_index()?;
    if let Some(item) = index
        .connectors
        .iter_mut()
        .find(|item| item.id == manifest.id)
    {
        if tool.idempotent {
            item.results.push(StoredResult {
                key: replay_key,
                content: content.clone(),
            });
            if item.results.len() > 32 {
                item.results.remove(0);
            }
            write_index(&index)?;
        }
    }
    audit(&manifest.id, name, "call", &args_hash, "ran")?;
    drop(_lock);
    if tool.grant.is_some() {
        let selector = match tool.grant.as_deref() {
            Some("observe") => "computer.browser.observed",
            Some("elevated") => "computer.browser.elevated",
            _ => "computer.browser.acted",
        };
        let summary = format!(
            "{name} {target}",
            target = arguments
                .get("target")
                .and_then(Value::as_str)
                .unwrap_or("")
        );
        crate::events::record(&manifest.id, selector, &correlation, &summary)?;
    }
    Ok(Some(call_payload(&correlation, &content)))
}

fn reject_unknown_arguments(tool: &ToolSpec, arguments: &Value) -> Result<()> {
    let keys = match arguments {
        Value::Object(map) => map.keys().map(String::as_str).collect::<Vec<_>>(),
        Value::Null => return Ok(()),
        _ => anyhow::bail!("arguments must be an object"),
    };
    let mut unknown: Vec<&str> = keys
        .into_iter()
        .filter(|key| !schema_allows_argument(&tool.input_schema, key))
        .collect();
    unknown.sort_unstable();
    if unknown.is_empty() {
        return Ok(());
    }
    anyhow::bail!("unknown argument {} for {}", unknown.join(", "), tool.name)
}

fn schema_allows_argument(schema: &Value, key: &str) -> bool {
    schema
        .get("properties")
        .and_then(Value::as_object)
        .is_some_and(|properties| properties.contains_key(key))
}

fn call_payload(correlation: &str, content: &str) -> Value {
    serde_json::json!({
        "status": "ok",
        "content": content,
        "correlation_id": correlation,
    })
}

/// Draft and send on `messages.local` name a display-name recipient.
/// An unknown name stays on the existing approval queue.
fn messaging_unknown(connector_id: &str, tool: &str, arguments: &Value) -> Result<bool> {
    if connector_id != "messages.local" {
        return Ok(false);
    }
    if tool != "messages.local.draft" && tool != "messages.local.send" {
        return Ok(false);
    }
    let recipient = arguments
        .get("recipient")
        .and_then(Value::as_str)
        .unwrap_or("");
    if !display_name(recipient) {
        anyhow::bail!("recipient must be a display name");
    }
    if root_work::secrets::detect(recipient).is_some() {
        anyhow::bail!("refusing a recipient that looks like a secret");
    }
    Ok(!known_contact(connector_id, recipient)?)
}

fn display_name(name: &str) -> bool {
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    first.is_ascii_lowercase()
        && name.len() <= 32
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-')
}

fn known_contact(connector_id: &str, name: &str) -> Result<bool> {
    let path = package_dir_for(connector_id)?
        .join("files")
        .join("contacts.txt");
    if !path.is_file() {
        return Ok(false);
    }
    let text = fs::read_to_string(path)?;
    Ok(text.lines().any(|line| line.trim() == name))
}

fn gate_approval(connector_id: &str, tool: &ToolSpec, args_hash: &str) -> Result<Option<String>> {
    let mut file = read_approvals()?;
    if let Some(item) = file.approvals.iter().find(|item| {
        item.connector_id == connector_id
            && item.tool == tool.name
            && item.args_sha256 == args_hash
            && item.status == "denied"
    }) {
        return Ok(Some(format!("approval denied: {}", item.id)));
    }
    if let Some(item) = file.approvals.iter_mut().find(|item| {
        item.connector_id == connector_id
            && item.tool == tool.name
            && item.args_sha256 == args_hash
            && item.status == "approved"
    }) {
        item.status = "consumed".to_string();
        write_approvals(&file)?;
        return Ok(None);
    }
    if let Some(item) = file.approvals.iter().find(|item| {
        item.connector_id == connector_id
            && item.tool == tool.name
            && item.args_sha256 == args_hash
            && item.status == "pending"
    }) {
        return Ok(Some(format!("approval required: {}", item.id)));
    }
    let id = format!("root_appr_{}", auth::random_hex(8)?);
    file.approvals.push(Approval {
        id: id.clone(),
        connector_id: connector_id.to_string(),
        tool: tool.name.clone(),
        risk: risk_name(tool.risk).to_string(),
        args_sha256: args_hash.to_string(),
        status: "pending".to_string(),
        created_at: Utc::now().to_rfc3339(),
    });
    write_approvals(&file)?;
    Ok(Some(format!("approval required: {id}")))
}

pub(crate) fn exchange(id: &str, op: &str) -> Result<Value> {
    let _lock = lock_host()?;
    let index = read_index()?;
    let installed = installed(&index, id)?.clone();
    if !installed.enabled {
        anyhow::bail!("connector {id} is disabled");
    }
    let manifest = load_installed(id)?;
    ensure_intact(&installed, &manifest)?;
    drop(_lock);
    run_process(&manifest, &installed, op, "", &Value::Object(Map::new()))
}

pub(crate) fn queue_approval(
    connector_id: &str,
    tool: &str,
    risk: &str,
    args_sha256: &str,
) -> Result<String> {
    let _lock = lock_host()?;
    let mut file = read_approvals()?;
    if let Some(existing) = file.approvals.iter().find(|item| {
        item.connector_id == connector_id
            && item.tool == tool
            && item.args_sha256 == args_sha256
            && item.status == "pending"
    }) {
        return Ok(existing.id.clone());
    }
    let id = format!("root_appr_{}", auth::random_hex(8)?);
    file.approvals.push(Approval {
        id: id.clone(),
        connector_id: connector_id.to_string(),
        tool: tool.to_string(),
        risk: risk.to_string(),
        args_sha256: args_sha256.to_string(),
        status: "pending".to_string(),
        created_at: Utc::now().to_rfc3339(),
    });
    write_approvals(&file)?;
    Ok(id)
}

pub(crate) fn consume_approval(id: &str) -> Result<bool> {
    let _lock = lock_host()?;
    let mut file = read_approvals()?;
    let Some(item) = file.approvals.iter_mut().find(|item| item.id == id) else {
        return Ok(false);
    };
    if item.status != "approved" {
        return Ok(false);
    }
    item.status = "consumed".to_string();
    write_approvals(&file)?;
    Ok(true)
}

fn run_process(
    manifest: &Manifest,
    installed: &Installed,
    op: &str,
    tool: &str,
    arguments: &Value,
) -> Result<Value> {
    let dir = package_dir_for(&manifest.id)?;
    let exe = dir.join("bin").join(&manifest.executable);
    let run_dir = dir.join("run");
    fs::create_dir_all(&run_dir)?;
    let request = serde_json::json!({
        "op": op,
        "tool": tool,
        "arguments": arguments,
    });
    let mut command = std::process::Command::new(&exe);
    command
        .env_clear()
        .current_dir(&run_dir)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null());
    for credential in &installed.credentials {
        if !credential.bound {
            continue;
        }
        if let Some(value) = std::env::var_os(&credential.name) {
            command.env(&credential.name, value);
        }
    }
    let mut child = command
        .spawn()
        .with_context(|| format!("failed to start {}", exe.display()))?;
    if let Some(mut stdin) = child.stdin.take() {
        writeln!(stdin, "{request}")?;
    }
    let max = manifest.limits.max_output_bytes;
    let stdout = child.stdout.take();
    let reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(stdout) = stdout {
            let _ = stdout.take(max.saturating_add(1)).read_to_end(&mut buf);
        }
        buf
    });
    let timeout = Duration::from_millis(manifest.limits.timeout_ms);
    let started = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if started.elapsed() > timeout {
            let _ = child.kill();
            let _ = child.wait();
            anyhow::bail!(
                "connector {} exceeded {} ms",
                manifest.id,
                manifest.limits.timeout_ms
            );
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    if !status.success() {
        anyhow::bail!("connector {} exited {status}", manifest.id);
    }
    let buf = reader.join().unwrap_or_default();
    if buf.len() as u64 > max {
        anyhow::bail!("connector {} exceeded output limit", manifest.id);
    }
    let text = String::from_utf8(buf).context("connector output is not UTF-8")?;
    let line = text.lines().next().unwrap_or("");
    let value: Value = serde_json::from_str(line).context("connector output is not JSON")?;
    if value.get("ok").and_then(Value::as_bool) != Some(true) {
        let message = value
            .get("error")
            .and_then(Value::as_str)
            .unwrap_or("connector failed");
        anyhow::bail!("{message}");
    }
    Ok(value)
}

fn health_check(installed: &Installed, manifest: &Manifest) -> Result<()> {
    let content = run_process(
        manifest,
        installed,
        "health",
        "",
        &Value::Object(Map::new()),
    )?;
    let _ = content;
    Ok(())
}

fn enforce_rate(installed: &mut Installed, limits: &Limits) -> Result<()> {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let window = limits.window_seconds;
    installed
        .recent_calls
        .retain(|at| now.saturating_sub(*at) < window);
    if installed.recent_calls.len() as u64 >= limits.max_calls {
        anyhow::bail!("connector {} rate limit exceeded", installed.id);
    }
    installed.recent_calls.push(now);
    Ok(())
}

fn load_manifest(path: &Path) -> Result<Manifest> {
    let text =
        fs::read_to_string(path).with_context(|| format!("could not read {}", path.display()))?;
    if let Some(label) = root_work::secrets::detect(&text) {
        anyhow::bail!("refusing connector manifest: it looks like a secret ({label})");
    }
    let manifest: Manifest = serde_json::from_str(&text).context("invalid connector manifest")?;
    validate(&manifest)?;
    Ok(manifest)
}

fn validate(manifest: &Manifest) -> Result<()> {
    if manifest.schema != SCHEMA {
        anyhow::bail!("unsupported connector schema {}", manifest.schema);
    }
    if !valid_id(&manifest.id) {
        anyhow::bail!("invalid connector id {}", manifest.id);
    }
    let namespace = manifest.id.split('.').next().unwrap_or("");
    if RESERVED.contains(&namespace) {
        anyhow::bail!("connector id {} uses a reserved namespace", manifest.id);
    }
    if manifest.executable.contains('/')
        || manifest.executable.contains("..")
        || manifest.executable.is_empty()
    {
        anyhow::bail!("executable must be a single file name");
    }
    if manifest.executable_sha256.len() != 64
        || !manifest
            .executable_sha256
            .chars()
            .all(|c| c.is_ascii_hexdigit())
    {
        anyhow::bail!("executable_sha256 must be 64 hex characters");
    }
    if manifest.network != ["none"] || manifest.filesystem != ["none"] {
        anyhow::bail!(
            "only default-deny grants are accepted (network and filesystem must be [\"none\"])"
        );
    }
    if manifest.limits.timeout_ms == 0 || manifest.limits.timeout_ms > 60_000 {
        anyhow::bail!("timeout_ms must be 1..=60000");
    }
    if manifest.limits.max_output_bytes == 0 || manifest.limits.max_output_bytes > 1_048_576 {
        anyhow::bail!("max_output_bytes must be 1..=1048576");
    }
    if manifest.limits.max_calls == 0 || manifest.limits.window_seconds == 0 {
        anyhow::bail!("rate limit must be positive");
    }
    if manifest.tools.is_empty() {
        anyhow::bail!("connector must declare at least one tool");
    }
    for tool in &manifest.tools {
        if !tool.name.starts_with(&format!("{}.", manifest.id)) {
            anyhow::bail!("tool {} must be named under {}", tool.name, manifest.id);
        }
        if !tool.input_schema.is_object() {
            anyhow::bail!("tool {} input_schema must be an object", tool.name);
        }
        if let Some(grant) = &tool.grant {
            if !matches!(grant.as_str(), "observe" | "act" | "elevated") {
                anyhow::bail!("tool {} grant must be observe, act, or elevated", tool.name);
            }
        }
    }
    if manifest.id.starts_with("finance.") {
        require_read_only_finance(manifest)?;
    }
    for credential in &manifest.credentials {
        if !credential
            .name
            .chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
            || credential.name.is_empty()
        {
            anyhow::bail!(
                "credential name {} must be an uppercase identifier",
                credential.name
            );
        }
    }
    for event in &manifest.events {
        if event.is_empty() || event.contains(' ') {
            anyhow::bail!("invalid event type {event}");
        }
    }
    Ok(())
}

fn valid_id(id: &str) -> bool {
    let mut parts = id.split('.');
    let Some(first) = parts.next() else {
        return false;
    };
    let Some(second) = parts.next() else {
        return false;
    };
    parts.next().is_none() && ident(first) && ident(second)
}

fn ident(part: &str) -> bool {
    let mut chars = part.chars();
    matches!(chars.next(), Some(c) if c.is_ascii_lowercase())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-')
}

fn load_installed(id: &str) -> Result<Manifest> {
    load_manifest(&package_dir_for(id)?.join("manifest.json"))
}

fn ensure_intact(installed: &Installed, manifest: &Manifest) -> Result<()> {
    let dir = package_dir_for(&installed.id)?;
    let manifest_sha = sha256_file(&dir.join("manifest.json"))?;
    let executable_sha = sha256_file(&dir.join("bin").join(&manifest.executable))?;
    if manifest_sha != installed.manifest_sha256 || executable_sha != installed.executable_sha256 {
        anyhow::bail!("connector {} package changed on disk", installed.id);
    }
    Ok(())
}

fn detail(installed: &Installed) -> Result<ConnectorDetail> {
    let manifest = load_installed(&installed.id)?;
    let intact = ensure_intact(installed, &manifest).is_ok();
    Ok(ConnectorDetail {
        id: installed.id.clone(),
        version: manifest.version,
        publisher: manifest.publisher,
        enabled: installed.enabled,
        executable_sha256: installed.executable_sha256.clone(),
        manifest_sha256: installed.manifest_sha256.clone(),
        intact,
        tools: manifest
            .tools
            .iter()
            .map(|tool| ToolView {
                name: tool.name.clone(),
                risk: risk_name(tool.risk).to_string(),
                idempotent: tool.idempotent,
                description: tool.description.clone(),
                grant: tool.grant.clone(),
            })
            .collect(),
        events: manifest.events,
        credentials: credential_views(installed),
        network: manifest.network,
        filesystem: manifest.filesystem,
        isolation: "separate process, scrubbed environment, empty working directory, timeout, output cap; not a kernel sandbox",
    })
}

fn credential_views(installed: &Installed) -> Vec<CredentialView> {
    installed
        .credentials
        .iter()
        .map(|item| CredentialView {
            name: item.name.clone(),
            scopes: item.scopes.clone(),
            bound: item.bound,
        })
        .collect()
}

fn approval_view(item: &Approval) -> ApprovalView {
    ApprovalView {
        id: item.id.clone(),
        connector_id: item.connector_id.clone(),
        tool: item.tool.clone(),
        risk: item.risk.clone(),
        status: item.status.clone(),
        args_sha256: item.args_sha256.clone(),
        created_at: item.created_at.clone(),
    }
}

fn require_read_only_finance(manifest: &Manifest) -> Result<()> {
    let expected = [
        format!("{}.transactions", manifest.id),
        format!("{}.receipts", manifest.id),
        format!("{}.reconcile", manifest.id),
    ];
    if manifest.tools.len() != expected.len() {
        anyhow::bail!("finance connector must declare transactions, receipts, and reconcile");
    }
    for name in &expected {
        if manifest
            .tools
            .iter()
            .filter(|tool| &tool.name == name)
            .count()
            != 1
        {
            anyhow::bail!("finance connector must declare {name} once");
        }
    }
    for tool in &manifest.tools {
        if tool.risk != Risk::Read {
            anyhow::bail!("finance tools are read-only");
        }
        if tool.grant.is_some() {
            anyhow::bail!("finance tools do not take a session grant");
        }
    }
    Ok(())
}

fn risk_name(risk: Risk) -> &'static str {
    match risk {
        Risk::Read => "read",
        Risk::Write => "write",
        Risk::Destructive => "destructive",
    }
}

fn redact_output(content: &str) -> String {
    if root_work::secrets::detect(content).is_some() {
        "[redacted]".to_string()
    } else {
        content.to_string()
    }
}

fn host_dir_existing() -> Option<PathBuf> {
    let root = policy::root_dir().ok()?;
    let dir = root.join("connectors");
    dir.is_dir().then_some(dir)
}

fn host_dir() -> Result<PathBuf> {
    let root = policy::root_dir()?;
    let dir = root.join("connectors");
    fs::create_dir_all(&dir)?;
    Ok(dir)
}

fn package_dir_for(id: &str) -> Result<PathBuf> {
    Ok(host_dir()?.join(id))
}

struct HostLock {
    file: File,
}

fn lock_host() -> Result<HostLock> {
    let path = host_dir()?.join("host.lock");
    let file = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .open(&path)?;
    file.lock().context("could not lock connector host")?;
    Ok(HostLock { file })
}

impl Drop for HostLock {
    fn drop(&mut self) {
        let _ = self.file.unlock();
    }
}

fn index_path() -> Result<PathBuf> {
    Ok(host_dir()?.join("index.json"))
}

fn read_index() -> Result<Index> {
    let path = index_path()?;
    if !path.exists() {
        return Ok(Index::default());
    }
    let text = fs::read_to_string(path)?;
    Ok(serde_json::from_str(&text).unwrap_or_default())
}

fn write_index(index: &Index) -> Result<()> {
    let path = index_path()?;
    let bytes = serde_json::to_vec_pretty(index)?;
    atomic_write(&path, &bytes)
}

fn approvals_path() -> Result<PathBuf> {
    Ok(host_dir()?.join("approvals.json"))
}

fn read_approvals() -> Result<ApprovalFile> {
    let path = approvals_path()?;
    if !path.exists() {
        return Ok(ApprovalFile::default());
    }
    let text = fs::read_to_string(path)?;
    Ok(serde_json::from_str(&text).unwrap_or_default())
}

fn write_approvals(file: &ApprovalFile) -> Result<()> {
    atomic_write(&approvals_path()?, &serde_json::to_vec_pretty(file)?)
}

fn atomic_write(path: &Path, bytes: &[u8]) -> Result<()> {
    let tmp = path.with_extension("tmp");
    fs::write(&tmp, bytes)?;
    fs::rename(&tmp, path)?;
    Ok(())
}

fn audit(
    connector_id: &str,
    tool: &str,
    action: &str,
    args_sha256: &str,
    status: &str,
) -> Result<()> {
    let path = host_dir()?.join("audit.jsonl");
    let mut file = OpenOptions::new().create(true).append(true).open(path)?;
    let line = serde_json::json!({
        "at": Utc::now().to_rfc3339(),
        "correlation_id": auth::random_hex(8).unwrap_or_else(|_| "unknown".to_string()),
        "connector_id": connector_id,
        "tool": tool,
        "action": action,
        "args_sha256": args_sha256,
        "status": status,
    });
    writeln!(file, "{line}")?;
    Ok(())
}

fn installed<'a>(index: &'a Index, id: &str) -> Result<&'a Installed> {
    index
        .connectors
        .iter()
        .find(|item| item.id == id)
        .context(format!("unknown connector {id}"))
}

fn position(index: &Index, id: &str) -> Result<usize> {
    index
        .connectors
        .iter()
        .position(|item| item.id == id)
        .context(format!("unknown connector {id}"))
}

fn sha256_file(path: &Path) -> Result<String> {
    let bytes = fs::read(path)?;
    Ok(sha256_bytes(&bytes))
}

fn sha256_bytes(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    hex::encode(digest)
}

fn canonical(value: &Value) -> Vec<u8> {
    serde_json::to_vec(&canonicalize(value)).unwrap_or_default()
}

fn canonicalize(value: &Value) -> Value {
    match value {
        Value::Object(map) => {
            let mut keys: Vec<_> = map.keys().cloned().collect();
            keys.sort();
            let mut out = Map::new();
            for key in keys {
                if let Some(child) = map.get(&key) {
                    out.insert(key, canonicalize(child));
                }
            }
            Value::Object(out)
        }
        Value::Array(items) => Value::Array(items.iter().map(canonicalize).collect()),
        other => other.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::path::{Path, PathBuf};
    use std::sync::MutexGuard;

    #[test]
    fn published_schema_closes_objects_without_inventing_properties() {
        let missing = serde_json::json!({
            "type": "object",
            "properties": { "query": { "type": "string" } }
        });
        let published = published_input_schema(&missing);
        assert_eq!(published["additionalProperties"], false);
        assert_eq!(published["properties"]["query"]["type"], "string");
        assert!(published.get("anyOf").is_none());
        assert!(published.get("oneOf").is_none());
        assert_eq!(published["properties"].as_object().unwrap().len(), 1);

        let present = serde_json::json!({
            "type": "object",
            "additionalProperties": true,
            "properties": {}
        });
        assert_eq!(
            published_input_schema(&present)["additionalProperties"],
            true
        );

        let not_object = Value::String("nope".into());
        assert_eq!(published_input_schema(&not_object), not_object);
    }

    #[test]
    fn risk_annotations_follow_read_write_and_destructive() {
        assert_eq!(risk_annotations(Risk::Read)["readOnlyHint"], true);
        assert_eq!(risk_annotations(Risk::Read)["destructiveHint"], false);
        assert_eq!(risk_annotations(Risk::Read)["openWorldHint"], false);

        assert_eq!(risk_annotations(Risk::Write)["readOnlyHint"], false);
        assert_eq!(risk_annotations(Risk::Write)["destructiveHint"], false);
        assert_eq!(risk_annotations(Risk::Write)["openWorldHint"], false);

        assert_eq!(risk_annotations(Risk::Destructive)["readOnlyHint"], false);
        assert_eq!(risk_annotations(Risk::Destructive)["destructiveHint"], true);
        assert_eq!(risk_annotations(Risk::Destructive)["openWorldHint"], false);
    }

    #[test]
    fn reject_unknown_arguments_names_undeclared_keys() {
        let tool = sample_tool();
        assert!(reject_unknown_arguments(&tool, &serde_json::json!({"text": "hi"})).is_ok());
        assert!(reject_unknown_arguments(&tool, &Value::Null).is_ok());

        let error = reject_unknown_arguments(
            &tool,
            &serde_json::json!({"text": "hi", "zz": 1, "extra": true}),
        )
        .expect_err("undeclared keys");
        let message = error.to_string();
        assert!(
            message.contains("unknown argument extra, zz for fixture.echo.say"),
            "{message}"
        );

        let closed = ToolSpec {
            input_schema: serde_json::json!({"type": "object"}),
            ..sample_tool()
        };
        let error = reject_unknown_arguments(&closed, &serde_json::json!({"text": "hi"}))
            .expect_err("missing properties allow nothing");
        assert!(
            error.to_string().contains("unknown argument text"),
            "{error}"
        );
    }

    #[test]
    fn unknown_argument_does_not_spawn_or_update_rate_limit() {
        let base = TempDir::new("unknown-arg");
        let package = base.join("package");
        let root = base.join("root");
        fs::create_dir_all(&package).unwrap();
        fs::create_dir_all(&root).unwrap();
        let script = r#"#!/bin/sh
req=$(cat)
out=$(CDPATH= cd "$(dirname "$0")/.." && pwd)/invocations.log
printf '%s\n' "$req" >> "$out"
printf '%s\n' '{"ok":true,"content":"echo"}'
"#;
        let executable = package.join("echo-connector");
        fs::write(&executable, script).unwrap();
        let mut permissions = fs::metadata(&executable).unwrap().permissions();
        permissions.set_mode(0o700);
        fs::set_permissions(&executable, permissions).unwrap();
        let digest = sha256_bytes(script.as_bytes());
        let manifest = package.join("manifest.json");
        fs::write(
            &manifest,
            format!(
                r#"{{
  "schema": 1,
  "id": "fixture.echo",
  "version": "0.1.0",
  "publisher": "test",
  "executable": "echo-connector",
  "executable_sha256": "{digest}",
  "tools": [
    {{
      "name": "fixture.echo.say",
      "description": "Read fixture.",
      "risk": "read",
      "input_schema": {{ "type": "object", "properties": {{ "text": {{ "type": "string" }} }} }},
      "idempotent": true
    }},
    {{
      "name": "fixture.echo.store",
      "description": "Write fixture.",
      "risk": "write",
      "input_schema": {{ "type": "object", "properties": {{ "note": {{ "type": "string" }} }} }},
      "idempotent": false
    }},
    {{
      "name": "fixture.echo.drop",
      "description": "Destructive fixture.",
      "risk": "destructive",
      "input_schema": {{ "type": "object", "properties": {{ "id": {{ "type": "string" }} }} }},
      "idempotent": false
    }}
  ],
  "events": [],
  "credentials": [],
  "network": ["none"],
  "filesystem": ["none"],
  "limits": {{
    "timeout_ms": 2000,
    "max_output_bytes": 4096,
    "max_calls": 30,
    "window_seconds": 60
  }}
}}"#
            ),
        )
        .unwrap();

        let _env = RootEnv::set(&root);
        install(&manifest, &package).unwrap();
        enable("fixture.echo").unwrap();

        let listed = mcp_tools();
        assert_eq!(listed.len(), 3);
        assert_annotations(&listed, "fixture.echo.say", true, false);
        assert_annotations(&listed, "fixture.echo.store", false, false);
        assert_annotations(&listed, "fixture.echo.drop", false, true);
        let say = listed
            .iter()
            .find(|tool| tool["name"] == "fixture.echo.say")
            .unwrap();
        assert_eq!(say["inputSchema"]["additionalProperties"], false);
        assert!(say["inputSchema"].get("anyOf").is_none());
        assert!(say["inputSchema"].get("oneOf").is_none());
        assert_eq!(
            say["inputSchema"]["properties"].as_object().unwrap().len(),
            1
        );

        let before = invocation_text(&root);
        assert_eq!(before.matches("\"op\"").count(), 1, "{before}");

        for (name, arguments) in [
            (
                "fixture.echo.say",
                serde_json::json!({"text": "hi", "extra": true}),
            ),
            (
                "fixture.echo.store",
                serde_json::json!({"note": "keep", "extra": true}),
            ),
            (
                "fixture.echo.drop",
                serde_json::json!({"id": "1", "extra": true}),
            ),
        ] {
            let message = match invoke(name, &arguments) {
                Some(Err(crate::tools::ToolError::Invalid(message))) => message,
                Some(Err(crate::tools::ToolError::Internal(message))) => {
                    panic!("{name} returned an internal error: {message}")
                }
                Some(Ok(_)) => panic!("{name} accepted an unknown argument"),
                None => panic!("{name} was not an enabled connector tool"),
            };
            assert!(
                message.contains("unknown argument extra"),
                "{name}: {message}"
            );
        }

        let after_unknown = invocation_text(&root);
        assert_eq!(
            after_unknown.matches("\"op\"").count(),
            1,
            "unknown keys must not start the connector: {after_unknown}"
        );
        assert!(
            !after_unknown.contains("extra"),
            "child saw an unknown key: {after_unknown}"
        );
        assert!(
            read_index()
                .unwrap()
                .connectors
                .iter()
                .find(|item| item.id == "fixture.echo")
                .unwrap()
                .recent_calls
                .is_empty(),
            "unknown keys must not update the rate-limit index"
        );
        assert!(
            read_approvals().unwrap().approvals.is_empty(),
            "unknown keys must not enter the approval queue"
        );

        let ran = match invoke("fixture.echo.say", &serde_json::json!({"text": "hi"})) {
            Some(Ok(value)) => value,
            Some(Err(crate::tools::ToolError::Invalid(message))) => {
                panic!("declared keys failed: {message}")
            }
            Some(Err(crate::tools::ToolError::Internal(message))) => {
                panic!("declared keys failed: {message}")
            }
            None => panic!("fixture.echo.say was not an enabled connector tool"),
        };
        assert_eq!(ran["content"], "echo");
        assert_eq!(invocation_text(&root).matches("\"op\"").count(), 2);
        assert_eq!(
            read_index()
                .unwrap()
                .connectors
                .iter()
                .find(|item| item.id == "fixture.echo")
                .unwrap()
                .recent_calls
                .len(),
            1
        );
    }

    #[test]
    fn invalid_policy_source_skips_connector_execution() {
        let base = TempDir::new("invalid-policy");
        let package = base.join("package");
        let root = base.join("root");
        fs::create_dir_all(&package).unwrap();
        fs::create_dir_all(&root).unwrap();
        let script = r#"#!/bin/sh
req=$(cat)
out=$(CDPATH= cd "$(dirname "$0")/.." && pwd)/invocations.log
printf '%s\n' "$req" >> "$out"
printf '%s\n' '{"ok":true,"content":"echo"}'
"#;
        let executable = package.join("echo-connector");
        fs::write(&executable, script).unwrap();
        let mut permissions = fs::metadata(&executable).unwrap().permissions();
        permissions.set_mode(0o700);
        fs::set_permissions(&executable, permissions).unwrap();
        let digest = sha256_bytes(script.as_bytes());
        let manifest = package.join("manifest.json");
        fs::write(
            &manifest,
            format!(
                r#"{{
  "schema": 1,
  "id": "fixture.echo",
  "version": "0.1.0",
  "publisher": "test",
  "executable": "echo-connector",
  "executable_sha256": "{digest}",
  "tools": [
    {{
      "name": "fixture.echo.say",
      "description": "Read fixture.",
      "risk": "read",
      "input_schema": {{ "type": "object", "properties": {{ "text": {{ "type": "string" }} }} }},
      "idempotent": true
    }}
  ],
  "events": [],
  "credentials": [],
  "network": ["none"],
  "filesystem": ["none"],
  "limits": {{
    "timeout_ms": 2000,
    "max_output_bytes": 4096,
    "max_calls": 30,
    "window_seconds": 60
  }}
}}"#
            ),
        )
        .unwrap();

        let _env = RootEnv::set(&root);
        install(&manifest, &package).unwrap();
        enable("fixture.echo").unwrap();
        assert_eq!(
            policy::Policy::load_at(&root).source(),
            "default",
            "a missing mcp.toml stays the default allow policy"
        );
        assert_eq!(mcp_tools().len(), 1);

        fs::write(root.join("mcp.toml"), "[capabilities]\nread = \"deny\"\n").unwrap();
        assert_eq!(policy::Policy::load_at(&root).source(), "configured");
        assert_eq!(
            mcp_tools().len(),
            1,
            "a configured deny does not hide connector tools"
        );

        let before = invocation_text(&root);
        let calls_before = read_index()
            .unwrap()
            .connectors
            .iter()
            .find(|item| item.id == "fixture.echo")
            .unwrap()
            .recent_calls
            .len();

        fs::write(root.join("mcp.toml"), "this is not toml [[[").unwrap();
        assert_eq!(policy::Policy::load_at(&root).source(), "invalid");
        assert!(mcp_tools().is_empty());

        for arguments in [
            serde_json::json!({"text": "hi", "extra": true}),
            serde_json::json!({"text": "hi"}),
        ] {
            let message = match invoke("fixture.echo.say", &arguments) {
                Some(Err(crate::tools::ToolError::Invalid(message))) => message,
                Some(Err(crate::tools::ToolError::Internal(message))) => {
                    panic!("invalid policy returned an internal error: {message}")
                }
                Some(Ok(value)) => panic!("invalid policy executed the connector: {value}"),
                None => panic!("invalid policy skipped the connector error"),
            };
            assert!(
                message.contains("invalid policy"),
                "expected the policy error before argument checks: {message}"
            );
            assert!(
                !message.contains("unknown argument"),
                "argument rejection ran before the invalid-policy check: {message}"
            );
        }

        let after = invocation_text(&root);
        assert_eq!(
            after.matches("\"op\"").count(),
            before.matches("\"op\"").count(),
            "invalid policy must not start the connector: {after}"
        );
        assert!(
            !after.contains("extra"),
            "child saw an unknown key: {after}"
        );
        assert_eq!(
            read_index()
                .unwrap()
                .connectors
                .iter()
                .find(|item| item.id == "fixture.echo")
                .unwrap()
                .recent_calls
                .len(),
            calls_before,
            "invalid policy must not update the rate-limit index"
        );
        assert!(
            read_approvals().unwrap().approvals.is_empty(),
            "invalid policy must not enter the approval queue"
        );
    }

    #[test]
    fn read_deny_blocks_read_tools_and_still_queues_writes() {
        let base = TempDir::new("read-deny");
        let package = base.join("package");
        let root = base.join("root");
        fs::create_dir_all(&package).unwrap();
        fs::create_dir_all(&root).unwrap();
        let script = r#"#!/bin/sh
req=$(cat)
out=$(CDPATH= cd "$(dirname "$0")/.." && pwd)/invocations.log
printf '%s\n' "$req" >> "$out"
printf '%s\n' '{"ok":true,"content":"echo"}'
"#;
        let executable = package.join("echo-connector");
        fs::write(&executable, script).unwrap();
        let mut permissions = fs::metadata(&executable).unwrap().permissions();
        permissions.set_mode(0o700);
        fs::set_permissions(&executable, permissions).unwrap();
        let digest = sha256_bytes(script.as_bytes());
        let manifest = package.join("manifest.json");
        fs::write(
            &manifest,
            format!(
                r#"{{
  "schema": 1,
  "id": "fixture.echo",
  "version": "0.1.0",
  "publisher": "test",
  "executable": "echo-connector",
  "executable_sha256": "{digest}",
  "tools": [
    {{
      "name": "fixture.echo.say",
      "description": "Read fixture.",
      "risk": "read",
      "input_schema": {{ "type": "object", "properties": {{ "text": {{ "type": "string" }} }} }},
      "idempotent": true
    }},
    {{
      "name": "fixture.echo.store",
      "description": "Write fixture.",
      "risk": "write",
      "input_schema": {{ "type": "object", "properties": {{ "note": {{ "type": "string" }} }} }},
      "idempotent": false
    }},
    {{
      "name": "fixture.echo.drop",
      "description": "Destructive fixture.",
      "risk": "destructive",
      "input_schema": {{ "type": "object", "properties": {{ "id": {{ "type": "string" }} }} }},
      "idempotent": false
    }}
  ],
  "events": [],
  "credentials": [],
  "network": ["none"],
  "filesystem": ["none"],
  "limits": {{
    "timeout_ms": 2000,
    "max_output_bytes": 4096,
    "max_calls": 30,
    "window_seconds": 60
  }}
}}"#
            ),
        )
        .unwrap();

        let _env = RootEnv::set(&root);
        install(&manifest, &package).unwrap();
        enable("fixture.echo").unwrap();

        let allowed = "[capabilities]\nread = \"allow\"\nrecord = \"allow\"\ncheckpoint = \"allow\"\nenvironment_verify = \"allow\"\n";
        assert_eq!(policy::Policy::load_at(&root).source(), "default");
        assert!(policy::Policy::load_at(&root).allowed(policy::CAP_READ));
        match invoke(
            "fixture.echo.say",
            &serde_json::json!({"text": "from-default"}),
        ) {
            Some(Ok(value)) => assert_eq!(value["content"], "echo"),
            Some(Err(crate::tools::ToolError::Invalid(message))) => {
                panic!("default policy refused a read tool: {message}")
            }
            Some(Err(crate::tools::ToolError::Internal(message))) => {
                panic!("default policy refused a read tool: {message}")
            }
            None => panic!("fixture.echo.say was not an enabled connector tool"),
        };

        fs::write(root.join("mcp.toml"), allowed).unwrap();
        assert_eq!(policy::Policy::load_at(&root).source(), "configured");
        assert!(policy::Policy::load_at(&root).allowed(policy::CAP_READ));
        match invoke(
            "fixture.echo.say",
            &serde_json::json!({"text": "from-configured"}),
        ) {
            Some(Ok(value)) => assert_eq!(value["content"], "echo"),
            Some(Err(crate::tools::ToolError::Invalid(message))) => {
                panic!("configured allow refused a read tool: {message}")
            }
            Some(Err(crate::tools::ToolError::Internal(message))) => {
                panic!("configured allow refused a read tool: {message}")
            }
            None => panic!("fixture.echo.say was not an enabled connector tool"),
        };
        assert_eq!(rate_calls(), 2);

        fs::write(
            root.join("mcp.toml"),
            "[capabilities]\nread = \"deny\"\nrecord = \"allow\"\ncheckpoint = \"allow\"\nenvironment_verify = \"allow\"\n",
        )
        .unwrap();
        let policy = policy::Policy::load_at(&root);
        assert_eq!(policy.source(), "configured");
        assert!(!policy.allowed(policy::CAP_READ));
        assert!(policy.allowed(policy::CAP_RECORD));
        assert!(policy.allowed(policy::CAP_CHECKPOINT));
        assert!(policy.allowed(policy::CAP_ENVIRONMENT_VERIFY));

        let calls_before = rate_calls();
        let ops_before = invocation_text(&root).matches("\"op\"").count();

        let message = match invoke("fixture.echo.say", &serde_json::json!({"text": "denied"})) {
            Some(Err(crate::tools::ToolError::Invalid(message))) => message,
            Some(Err(crate::tools::ToolError::Internal(message))) => {
                panic!("read deny returned an internal error: {message}")
            }
            Some(Ok(value)) => panic!("read deny executed the connector: {value}"),
            None => panic!("read deny skipped the connector error"),
        };
        assert!(
            message.contains("policy denies read"),
            "expected the read deny before execution: {message}"
        );
        assert!(
            read_approvals().unwrap().approvals.is_empty(),
            "a denied read must not enter the approval queue"
        );
        assert_eq!(
            rate_calls(),
            calls_before,
            "a denied read must not update the rate-limit index"
        );
        let after_read = invocation_text(&root);
        assert_eq!(
            after_read.matches("\"op\"").count(),
            ops_before,
            "a denied read must not start the connector: {after_read}"
        );
        assert!(
            !after_read.contains("denied"),
            "child saw the denied read: {after_read}"
        );

        for (name, arguments, risk) in [
            (
                "fixture.echo.store",
                serde_json::json!({"note": "keep"}),
                "write",
            ),
            (
                "fixture.echo.drop",
                serde_json::json!({"id": "1"}),
                "destructive",
            ),
        ] {
            let message = match invoke(name, &arguments) {
                Some(Err(crate::tools::ToolError::Invalid(message))) => message,
                Some(Err(crate::tools::ToolError::Internal(message))) => {
                    panic!("{name} returned an internal error: {message}")
                }
                Some(Ok(value)) => panic!("{name} ran without approval: {value}"),
                None => panic!("{name} was not an enabled connector tool"),
            };
            assert!(
                message.contains("approval required"),
                "{name} left the approval path: {message}"
            );
            assert!(
                read_approvals().unwrap().approvals.iter().any(|item| {
                    item.tool == name && item.status == "pending" && item.risk == risk
                }),
                "{name} did not queue a pending {risk} approval"
            );
        }

        let after_writes = invocation_text(&root);
        assert_eq!(
            after_writes.matches("\"op\"").count(),
            ops_before,
            "queued write and destructive tools must not start the connector: {after_writes}"
        );
        assert!(
            !after_writes.contains("keep"),
            "child saw the write: {after_writes}"
        );
        assert_eq!(
            rate_calls(),
            calls_before,
            "queuing approval must not update the rate-limit index"
        );
        assert!(
            !read_approvals()
                .unwrap()
                .approvals
                .iter()
                .any(|item| item.tool == "fixture.echo.say"),
            "the read tool must not be queued"
        );
    }

    fn rate_calls() -> usize {
        read_index()
            .unwrap()
            .connectors
            .iter()
            .find(|item| item.id == "fixture.echo")
            .unwrap()
            .recent_calls
            .len()
    }

    fn sample_tool() -> ToolSpec {
        ToolSpec {
            name: "fixture.echo.say".to_string(),
            description: "Read fixture.".to_string(),
            risk: Risk::Read,
            input_schema: serde_json::json!({
                "type": "object",
                "properties": { "text": { "type": "string" } }
            }),
            idempotent: true,
            grant: None,
        }
    }

    fn assert_annotations(tools: &[Value], name: &str, read_only: bool, destructive: bool) {
        let tool = tools.iter().find(|tool| tool["name"] == name).unwrap();
        assert_eq!(tool["annotations"]["readOnlyHint"], read_only);
        assert_eq!(tool["annotations"]["destructiveHint"], destructive);
        assert_eq!(tool["annotations"]["openWorldHint"], false);
    }

    fn invocation_text(root: &Path) -> String {
        fs::read_to_string(root.join("connectors/fixture.echo/invocations.log")).unwrap()
    }

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            let path = std::env::temp_dir().join(format!(
                "root_mcp_connector_{tag}_{}_{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl std::ops::Deref for TempDir {
        type Target = Path;
        fn deref(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    struct RootEnv {
        previous: Option<std::ffi::OsString>,
        _lock: MutexGuard<'static, ()>,
    }

    impl RootEnv {
        fn set(root: &Path) -> Self {
            let lock = crate::policy::lock_test_root_dir();
            let previous = std::env::var_os("ROOT_DIR");
            std::env::set_var("ROOT_DIR", root);
            Self {
                previous,
                _lock: lock,
            }
        }
    }

    impl Drop for RootEnv {
        fn drop(&mut self) {
            match &self.previous {
                Some(value) => std::env::set_var("ROOT_DIR", value),
                None => std::env::remove_var("ROOT_DIR"),
            }
        }
    }
}
