//! Thin coding-agent adapters for Root continuity.
//!
//! Adapters own harness identity, compatibility checks, MCP configuration,
//! Root-specific instructions, and session metadata. They do not own canonical
//! work state; Root's schema remains harness-independent.
//!
//! v0.5 supports Codex CLI and Claude Code. OpenCode uses the same permissive
//! detection and the `mcp.<name>` local-server shape from the agent bundle.

use anyhow::{bail, Context, Result};
use serde::Serialize;
use serde_json::{Map, Value};
use std::io::Write;
use std::path::{Path, PathBuf};

/// Supported adapter ids, in stable order.
pub const SUPPORTED: &[&str] = &["codex", "claude", "opencode"];

const ROOT_COMMAND: &str = "root";
const ROOT_ARGS: [&str; 2] = ["mcp", "serve"];
const BACKUP_HEADER: &[u8] = b"root-setup-backup-v1\n";

fn canonical_id(id: &str) -> Result<&'static str> {
    match id.trim().to_ascii_lowercase().as_str() {
        "codex" => Ok("codex"),
        "claude" => Ok("claude"),
        "opencode" => Ok("opencode"),
        _ => bail!(
            "Unsupported adapter '{}'. Supported adapters: {}.",
            id.trim(),
            SUPPORTED.join(", ")
        ),
    }
}

fn binary_for(id: &str) -> &'static str {
    match id {
        "claude" => "claude",
        "opencode" => "opencode",
        _ => "codex",
    }
}

/// Human-facing adapter name. Unknown ids are returned unchanged.
pub fn display_name(id: &str) -> String {
    match id.trim().to_ascii_lowercase().as_str() {
        "codex" => "Codex".to_string(),
        "claude" => "Claude Code".to_string(),
        "opencode" => "OpenCode".to_string(),
        other => other.to_string(),
    }
}

/// List supported adapter ids.
pub fn list() -> Vec<&'static str> {
    SUPPORTED.to_vec()
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct AdapterDetection {
    pub id: String,
    pub present: bool,
    pub version: Option<String>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct CompatibilityReport {
    pub adapter: String,
    pub present: bool,
    pub version: Option<String>,
    pub supported: bool,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct McpConfig {
    pub adapter: String,
    pub format: String,
    pub snippet: String,
    pub instructions: Vec<String>,
}

/// Result of registering Root's stdio MCP server in one adapter config file.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct RegisterReport {
    pub adapter: String,
    pub config_path: PathBuf,
    pub unchanged: bool,
}

/// Detect a supported adapter's local binary and version.
pub fn detect(id: &str) -> Result<AdapterDetection> {
    let id = canonical_id(id)?;
    Ok(detect_binary(id, binary_for(id)))
}

/// Detect an arbitrary binary by name. Exposed so tests can probe a
/// definitely-absent binary without depending on the local machine.
pub fn detect_binary(id: &str, binary: &str) -> AdapterDetection {
    let mut warnings = Vec::new();
    match std::process::Command::new(binary).arg("--version").output() {
        Ok(output) => {
            let version = parse_version(&output.stdout);
            if !output.status.success() && version.is_none() {
                warnings.push(format!(
                    "'{binary} --version' exited with status {}; version unknown.",
                    output.status
                ));
            }
            AdapterDetection {
                id: id.to_string(),
                present: true,
                version,
                warnings,
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => AdapterDetection {
            id: id.to_string(),
            present: false,
            version: None,
            warnings: vec![format!("not installed: '{binary}' was not found on PATH")],
        },
        Err(error) => AdapterDetection {
            id: id.to_string(),
            present: false,
            version: None,
            warnings: vec![format!("not installed: failed to run '{binary}': {error}")],
        },
    }
}

fn parse_version(bytes: &[u8]) -> Option<String> {
    let text = String::from_utf8_lossy(bytes);
    text.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(str::to_string)
}

/// Compatibility is intentionally permissive: Root prefers warnings over hard
/// version gates and only marks an adapter unsupported for clearly
/// incompatible cases, which v0.5 does not define.
pub fn compatibility(id: &str) -> Result<CompatibilityReport> {
    let detection = detect(id)?;
    Ok(compatibility_from(&detection))
}

fn compatibility_from(detection: &AdapterDetection) -> CompatibilityReport {
    let mut warnings = detection.warnings.clone();
    if !detection.present {
        warnings.push(
            "adapter is not installed locally; the MCP configuration is provided for reference."
                .to_string(),
        );
    } else if detection.version.is_none() {
        warnings.push(
            "version could not be determined; Root will continue without a version gate."
                .to_string(),
        );
    }
    CompatibilityReport {
        adapter: detection.id.clone(),
        present: detection.present,
        version: detection.version.clone(),
        supported: true,
        warnings,
    }
}

/// MCP configuration snippet that registers Root's stdio server.
pub fn mcp_config(id: &str) -> Result<McpConfig> {
    let id = canonical_id(id)?;
    let (format, snippet, instructions) = match id {
        "codex" => (
            "toml".to_string(),
            "# ~/.codex/config.toml\n\n[mcp_servers.root]\n# Runs: root mcp serve\ncommand = \"root\"\nargs = [\"mcp\", \"serve\"]\n"
                .to_string(),
            vec![
                "Add the [mcp_servers.root] table to ~/.codex/config.toml.".to_string(),
                "Restart Codex so it loads the Root MCP server.".to_string(),
                "Verify the connection with: root mcp status".to_string(),
            ],
        ),
        "claude" => (
            "shell + json".to_string(),
            "# Register Root's MCP server with Claude Code\nclaude mcp add root -- root mcp serve\n\n# or add to .mcp.json\n{\n  \"mcpServers\": {\n    \"root\": {\n      \"command\": \"root\",\n      \"args\": [\"mcp\", \"serve\"]\n    }\n  }\n}\n"
                .to_string(),
            vec![
                "Run: claude mcp add root -- root mcp serve".to_string(),
                "Alternatively add a root entry to .mcp.json.".to_string(),
                "Verify the connection with: root mcp status".to_string(),
            ],
        ),
        "opencode" => (
            "json".to_string(),
            "# ~/.config/opencode/opencode.json\n# Runs: root mcp serve\n{\n  \"mcp\": {\n    \"root\": {\n      \"type\": \"local\",\n      \"command\": [\"root\", \"mcp\", \"serve\"],\n      \"enabled\": true\n    }\n  }\n}\n"
                .to_string(),
            vec![
                "Add mcp.root to ~/.config/opencode/opencode.json.".to_string(),
                "Use type \"local\" and command [\"root\", \"mcp\", \"serve\"].".to_string(),
                "Restart OpenCode so it loads the Root MCP server.".to_string(),
                "Verify the connection with: root mcp status".to_string(),
            ],
        ),
        _ => bail!("Unsupported adapter '{id}'."),
    };
    Ok(McpConfig {
        adapter: id.to_string(),
        format,
        snippet,
        instructions,
    })
}

/// Small Root-specific instructions for a supported harness. Root captures
/// durable engineering state, not chain-of-thought.
pub fn root_instructions(id: &str) -> Result<String> {
    let id = canonical_id(id)?;
    Ok(format!(
        "Root continuity instructions ({})\n\
         - Inspect Root before you start: call get_workspace and get_goal.\n\
         - Record durable decisions with record_decision when a choice must survive this session.\n\
         - Record evidence-backed findings with record_finding when you learn something that changes direction.\n\
         - Create a checkpoint with create_checkpoint before stopping or switching agents.\n\
         - Resume with get_resume from the latest checkpoint, or use get_handoff to brief another agent.\n\
         Root captures durable engineering state, not chain-of-thought or raw transcripts.",
        display_name(id)
    ))
}

/// Register Root's stdio MCP server (`root mcp serve`) in an explicit config file.
///
/// This never reads the home directory. The caller supplies `config_path`.
/// A matching Root entry is left untouched. A Root entry with a different
/// command or args is an error and the file is not modified. The first
/// mutation writes `config_path` + `.root-setup-backup` and later registrations
/// do not replace that backup.
pub fn register_mcp(adapter_id: &str, config_path: &Path) -> Result<RegisterReport> {
    let id = canonical_id(adapter_id)?;
    ensure_not_symlink(config_path)?;
    let existing = read_optional(config_path)?;
    let action = match id {
        "codex" => plan_codex(existing.as_deref())?,
        "claude" => plan_json(existing.as_deref(), JsonAdapter::Claude)?,
        "opencode" => plan_json(existing.as_deref(), JsonAdapter::OpenCode)?,
        _ => bail!("Unsupported adapter '{id}'."),
    };
    match action {
        Plan::Unchanged => Ok(report(id, config_path, true)),
        Plan::Conflict(reason) => bail!("{reason}"),
        Plan::Write { bytes, private } => {
            write_backup_once(config_path, existing.as_deref())?;
            write_bytes(config_path, &bytes, private)?;
            Ok(report(id, config_path, false))
        }
    }
}

/// Restore the config file from the backup written by [`register_mcp`].
///
/// If that backup records the file as absent, the config file is removed.
/// A second call fails because the backup is consumed and is not recreated.
pub fn rollback_mcp_config(config_path: &Path) -> Result<()> {
    let backup = backup_path(config_path);
    if !backup.exists() {
        bail!("no Root setup backup for {}", config_path.display());
    }
    ensure_not_symlink(&backup)?;
    ensure_not_symlink(config_path)?;
    let bytes =
        std::fs::read(&backup).with_context(|| format!("failed to read {}", backup.display()))?;
    let rest = bytes
        .strip_prefix(BACKUP_HEADER)
        .context("backup is not a Root setup backup; refusing to restore")?;
    if let Some(content) = rest.strip_prefix(b"absent\n") {
        if !content.is_empty() {
            bail!("Root setup backup is corrupt; refusing to restore");
        }
        if config_path.exists() {
            std::fs::remove_file(config_path)
                .with_context(|| format!("failed to remove {}", config_path.display()))?;
        }
    } else if let Some(content) = rest.strip_prefix(b"present\n") {
        write_bytes(config_path, content, false)?;
    } else {
        bail!("Root setup backup is corrupt; refusing to restore");
    }
    std::fs::remove_file(&backup)
        .with_context(|| format!("failed to remove {}", backup.display()))?;
    Ok(())
}

fn report(adapter: &str, config_path: &Path, unchanged: bool) -> RegisterReport {
    RegisterReport {
        adapter: adapter.to_string(),
        config_path: config_path.to_path_buf(),
        unchanged,
    }
}

enum Plan {
    Unchanged,
    Conflict(String),
    Write { bytes: Vec<u8>, private: bool },
}

enum JsonAdapter {
    Claude,
    OpenCode,
}

enum RootSlot {
    Absent,
    Matches,
    Conflicts(String),
}

fn plan_codex(existing: Option<&[u8]>) -> Result<Plan> {
    let Some(bytes) = existing else {
        return Ok(Plan::Write {
            bytes: codex_root_table().as_bytes().to_vec(),
            private: true,
        });
    };
    let text =
        std::str::from_utf8(bytes).context("Codex config is not UTF-8; refusing to modify it")?;
    match classify_codex(text)? {
        RootSlot::Absent => {
            let mut out = bytes.to_vec();
            if !out.is_empty() && !out.ends_with(b"\n") {
                out.push(b'\n');
            }
            if !out.is_empty() {
                out.push(b'\n');
            }
            out.extend_from_slice(codex_root_table().as_bytes());
            Ok(Plan::Write {
                bytes: out,
                private: false,
            })
        }
        RootSlot::Matches => Ok(Plan::Unchanged),
        RootSlot::Conflicts(reason) => Ok(Plan::Conflict(format!(
            "Codex MCP server 'root' already exists with a different command or args ({reason}); leaving the file unchanged."
        ))),
    }
}

fn codex_root_table() -> &'static str {
    "[mcp_servers.root]\ncommand = \"root\"\nargs = [\"mcp\", \"serve\"]\n"
}

fn plan_json(existing: Option<&[u8]>, adapter: JsonAdapter) -> Result<Plan> {
    let (label, key) = match adapter {
        JsonAdapter::Claude => ("Claude", "mcpServers"),
        JsonAdapter::OpenCode => ("OpenCode", "mcp"),
    };
    let Some(bytes) = existing else {
        let value = match adapter {
            JsonAdapter::Claude => claude_document(),
            JsonAdapter::OpenCode => opencode_document(),
        };
        return Ok(Plan::Write {
            bytes: to_pretty(&value)?,
            private: true,
        });
    };
    let text = std::str::from_utf8(bytes)
        .with_context(|| format!("{label} config is not UTF-8; refusing to modify it"))?;
    let mut value = parse_json_object(text)?;
    match classify_json(&value, &adapter)? {
        RootSlot::Matches => Ok(Plan::Unchanged),
        RootSlot::Conflicts(reason) => Ok(Plan::Conflict(format!(
            "{label} MCP server 'root' already exists with a different command or args ({reason}); leaving the file unchanged."
        ))),
        RootSlot::Absent => {
            insert_json_root(&mut value, &adapter).with_context(|| {
                format!("{key} cannot accept a root server; leaving the file unchanged")
            })?;
            Ok(Plan::Write {
                bytes: to_pretty(&value)?,
                private: false,
            })
        }
    }
}

fn claude_document() -> Value {
    serde_json::json!({
        "mcpServers": {
            "root": {
                "command": ROOT_COMMAND,
                "args": ROOT_ARGS
            }
        }
    })
}

fn opencode_document() -> Value {
    serde_json::json!({
        "mcp": {
            "root": {
                "type": "local",
                "command": [ROOT_COMMAND, "mcp", "serve"],
                "enabled": true
            }
        }
    })
}

fn parse_json_object(text: &str) -> Result<Value> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        bail!("config file is empty; refusing to replace it");
    }
    let value: Value =
        serde_json::from_str(trimmed).context("config file is not JSON; refusing to modify it")?;
    if !value.is_object() {
        bail!("config file must be a JSON object; refusing to modify it");
    }
    Ok(value)
}

fn classify_json(value: &Value, adapter: &JsonAdapter) -> Result<RootSlot> {
    let key = match adapter {
        JsonAdapter::Claude => "mcpServers",
        JsonAdapter::OpenCode => "mcp",
    };
    let Some(table) = value.get(key) else {
        return Ok(RootSlot::Absent);
    };
    let Some(table) = table.as_object() else {
        bail!("{key} is not a JSON object; refusing to modify the file");
    };
    let Some(root) = table.get("root") else {
        return Ok(RootSlot::Absent);
    };
    Ok(match adapter {
        JsonAdapter::Claude => classify_claude_entry(root),
        JsonAdapter::OpenCode => classify_opencode_entry(root),
    })
}

fn classify_claude_entry(root: &Value) -> RootSlot {
    let Some(obj) = root.as_object() else {
        return RootSlot::Conflicts("root entry is not an object".to_string());
    };
    let command = obj.get("command").and_then(Value::as_str);
    let args = string_array(obj.get("args"));
    match (command, args) {
        (Some(ROOT_COMMAND), Some(args)) if args_match(&args) => RootSlot::Matches,
        (Some(command), Some(args)) => {
            RootSlot::Conflicts(format!("command = {command:?}, args = {args:?}"))
        }
        _ => RootSlot::Conflicts("missing command or args".to_string()),
    }
}

fn classify_opencode_entry(root: &Value) -> RootSlot {
    let Some(obj) = root.as_object() else {
        return RootSlot::Conflicts("mcp.root is not an object".to_string());
    };
    let Some(command) = obj.get("command") else {
        return RootSlot::Conflicts("missing command".to_string());
    };
    let Some(parts) = string_array(Some(command)) else {
        return RootSlot::Conflicts("command is not a string array".to_string());
    };
    if parts.len() == 3 && parts[0] == ROOT_COMMAND && args_match(&parts[1..]) {
        RootSlot::Matches
    } else {
        RootSlot::Conflicts(format!("command = {parts:?}"))
    }
}

fn string_array(value: Option<&Value>) -> Option<Vec<String>> {
    value?
        .as_array()?
        .iter()
        .map(|item| item.as_str().map(str::to_string))
        .collect()
}

fn args_match(args: &[String]) -> bool {
    args == [ROOT_ARGS[0].to_string(), ROOT_ARGS[1].to_string()]
}

fn insert_json_root(value: &mut Value, adapter: &JsonAdapter) -> Result<()> {
    let key = match adapter {
        JsonAdapter::Claude => "mcpServers",
        JsonAdapter::OpenCode => "mcp",
    };
    let entry = match adapter {
        JsonAdapter::Claude => serde_json::json!({
            "command": ROOT_COMMAND,
            "args": ROOT_ARGS
        }),
        JsonAdapter::OpenCode => serde_json::json!({
            "type": "local",
            "command": [ROOT_COMMAND, "mcp", "serve"],
            "enabled": true
        }),
    };
    let obj = value
        .as_object_mut()
        .context("config must be a JSON object")?;
    if !obj.contains_key(key) {
        obj.insert(key.to_string(), Value::Object(Map::new()));
    }
    let table = obj
        .get_mut(key)
        .and_then(Value::as_object_mut)
        .with_context(|| format!("{key} is not a JSON object"))?;
    table.insert("root".to_string(), entry);
    Ok(())
}

fn to_pretty(value: &Value) -> Result<Vec<u8>> {
    let mut bytes = serde_json::to_vec_pretty(value).context("failed to serialize config")?;
    if !bytes.ends_with(b"\n") {
        bytes.push(b'\n');
    }
    Ok(bytes)
}

fn classify_codex(text: &str) -> Result<RootSlot> {
    let mut command: Option<String> = None;
    let mut args: Option<Vec<String>> = None;
    let mut saw_root = false;
    let mut section = String::new();
    for raw in text.lines() {
        let line = strip_hash_comment(raw);
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed.starts_with("[[") {
            bail!("Codex config uses array tables; refusing to modify it");
        }
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            section = normalize_toml_key(&trimmed[1..trimmed.len() - 1]);
            if section == "mcp_servers.root" {
                saw_root = true;
            }
            continue;
        }
        let Some((key, value)) = split_kv(trimmed) else {
            bail!("unrecognized Codex config line; refusing to modify it");
        };
        let path = {
            let key = normalize_toml_key(key);
            if section.is_empty() {
                key
            } else {
                format!("{section}.{key}")
            }
        };
        if path == "mcp_servers.root" {
            saw_root = true;
            let (parsed_command, parsed_args) = parse_inline_root(value)?;
            command = Some(parsed_command);
            args = Some(parsed_args);
        } else if path == "mcp_servers.root.command" {
            saw_root = true;
            command = Some(parse_toml_string(value)?);
        } else if path == "mcp_servers.root.args" {
            saw_root = true;
            args = Some(parse_toml_string_array(value)?);
        }
    }
    if !saw_root {
        return Ok(RootSlot::Absent);
    }
    Ok(match (command, args) {
        (Some(parsed_command), Some(parsed_args))
            if parsed_command == ROOT_COMMAND && args_match(&parsed_args) =>
        {
            RootSlot::Matches
        }
        (Some(parsed_command), Some(parsed_args)) => RootSlot::Conflicts(format!(
            "command = {parsed_command:?}, args = {parsed_args:?}"
        )),
        _ => RootSlot::Conflicts("missing command or args".to_string()),
    })
}

fn strip_hash_comment(line: &str) -> String {
    let mut out = String::new();
    let mut basic = false;
    let mut literal = false;
    let mut escape = false;
    for ch in line.chars() {
        if basic {
            out.push(ch);
            if escape {
                escape = false;
                continue;
            }
            if ch == '\\' {
                escape = true;
                continue;
            }
            if ch == '"' {
                basic = false;
            }
            continue;
        }
        if literal {
            out.push(ch);
            if ch == '\'' {
                literal = false;
            }
            continue;
        }
        match ch {
            '"' => {
                basic = true;
                out.push(ch);
            }
            '\'' => {
                literal = true;
                out.push(ch);
            }
            '#' => break,
            _ => out.push(ch),
        }
    }
    out
}

fn normalize_toml_key(key: &str) -> String {
    key.split('.')
        .map(|part| {
            let part = part.trim();
            part.strip_prefix('"')
                .and_then(|stripped| stripped.strip_suffix('"'))
                .or_else(|| {
                    part.strip_prefix('\'')
                        .and_then(|stripped| stripped.strip_suffix('\''))
                })
                .unwrap_or(part)
                .trim()
                .to_string()
        })
        .collect::<Vec<_>>()
        .join(".")
}

fn split_kv(line: &str) -> Option<(&str, &str)> {
    let eq = find_unquoted(line, '=')?;
    let key = line[..eq].trim();
    let value = line[eq + 1..].trim();
    if key.is_empty() {
        None
    } else {
        Some((key, value))
    }
}

fn find_unquoted(input: &str, needle: char) -> Option<usize> {
    let mut basic = false;
    let mut literal = false;
    let mut escape = false;
    for (index, ch) in input.char_indices() {
        if basic {
            if escape {
                escape = false;
                continue;
            }
            if ch == '\\' {
                escape = true;
                continue;
            }
            if ch == '"' {
                basic = false;
            }
            continue;
        }
        if literal {
            if ch == '\'' {
                literal = false;
            }
            continue;
        }
        match ch {
            '"' => basic = true,
            '\'' => literal = true,
            ch if ch == needle => return Some(index),
            _ => {}
        }
    }
    None
}

fn parse_toml_string(value: &str) -> Result<String> {
    let value = value.trim();
    let mut chars = value.chars().peekable();
    let quote = chars.next().context("expected a TOML string")?;
    if quote != '"' && quote != '\'' {
        bail!("expected a TOML string, found {value}");
    }
    let mut out = String::new();
    let mut escape = false;
    for ch in chars {
        if quote == '"' && escape {
            escape = false;
            match ch {
                'n' => out.push('\n'),
                't' => out.push('\t'),
                '\\' => out.push('\\'),
                '"' => out.push('"'),
                other => out.push(other),
            }
            continue;
        }
        if quote == '"' && ch == '\\' {
            escape = true;
            continue;
        }
        if ch == quote {
            return Ok(out);
        }
        out.push(ch);
    }
    bail!("unterminated TOML string")
}

fn parse_toml_string_array(value: &str) -> Result<Vec<String>> {
    let value = value.trim();
    let inner = value
        .strip_prefix('[')
        .and_then(|rest| rest.strip_suffix(']'))
        .context("expected a TOML string array")?;
    let mut out = Vec::new();
    for part in split_top_level(inner, ',')? {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        out.push(parse_toml_string(part)?);
    }
    Ok(out)
}

fn parse_inline_root(value: &str) -> Result<(String, Vec<String>)> {
    let inner = value
        .trim()
        .strip_prefix('{')
        .and_then(|rest| rest.strip_suffix('}'))
        .context("mcp_servers.root must be an inline table")?;
    let mut command = None;
    let mut args = None;
    for part in split_top_level(inner, ',')? {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        let (key, val) = split_kv(part).context("inline table entry")?;
        match normalize_toml_key(key).as_str() {
            "command" => command = Some(parse_toml_string(val)?),
            "args" => args = Some(parse_toml_string_array(val)?),
            _ => {}
        }
    }
    match (command, args) {
        (Some(command), Some(args)) => Ok((command, args)),
        _ => bail!("mcp_servers.root inline table is missing command or args"),
    }
}

fn split_top_level(input: &str, separator: char) -> Result<Vec<String>> {
    let mut parts = Vec::new();
    let mut current = String::new();
    let mut basic = false;
    let mut literal = false;
    let mut escape = false;
    let mut bracket = 0i32;
    let mut brace = 0i32;
    for ch in input.chars() {
        if basic {
            current.push(ch);
            if escape {
                escape = false;
                continue;
            }
            if ch == '\\' {
                escape = true;
                continue;
            }
            if ch == '"' {
                basic = false;
            }
            continue;
        }
        if literal {
            current.push(ch);
            if ch == '\'' {
                literal = false;
            }
            continue;
        }
        match ch {
            '"' => {
                basic = true;
                current.push(ch);
            }
            '\'' => {
                literal = true;
                current.push(ch);
            }
            '[' => {
                bracket += 1;
                current.push(ch);
            }
            ']' => {
                bracket -= 1;
                current.push(ch);
            }
            '{' => {
                brace += 1;
                current.push(ch);
            }
            '}' => {
                brace -= 1;
                current.push(ch);
            }
            ch if ch == separator && bracket == 0 && brace == 0 => {
                parts.push(std::mem::take(&mut current));
            }
            _ => current.push(ch),
        }
    }
    if basic || literal || bracket != 0 || brace != 0 {
        bail!("unbalanced TOML value");
    }
    parts.push(current);
    Ok(parts)
}

fn backup_path(config_path: &Path) -> PathBuf {
    let mut name = config_path.as_os_str().to_owned();
    name.push(".root-setup-backup");
    PathBuf::from(name)
}

fn read_optional(path: &Path) -> Result<Option<Vec<u8>>> {
    match std::fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error).with_context(|| format!("failed to read {}", path.display())),
    }
}

fn write_backup_once(config_path: &Path, existing: Option<&[u8]>) -> Result<()> {
    let backup = backup_path(config_path);
    ensure_not_symlink(&backup)?;
    if backup.exists() {
        return Ok(());
    }
    let mut payload = Vec::from(BACKUP_HEADER);
    match existing {
        None => payload.extend_from_slice(b"absent\n"),
        Some(bytes) => {
            payload.extend_from_slice(b"present\n");
            payload.extend_from_slice(bytes);
        }
    }
    write_bytes(&backup, &payload, true)
}

fn write_bytes(path: &Path, bytes: &[u8], private: bool) -> Result<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("failed to create {}", parent.display()))?;
        }
    }
    ensure_not_symlink(path)?;
    {
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options
            .open(path)
            .with_context(|| format!("failed to write {}", path.display()))?;
        file.write_all(bytes)?;
    }
    if private {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
        }
    }
    Ok(())
}

fn ensure_not_symlink(path: &Path) -> Result<()> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() => {
            bail!("refusing to edit symlink {}", path.display())
        }
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ABSENT_BINARY: &str = "root-definitely-absent-binary-xyz";

    #[test]
    fn absent_binary_is_not_present_and_warns() {
        let detection = detect_binary("codex", ABSENT_BINARY);
        assert!(!detection.present);
        assert!(detection.version.is_none());
        assert!(detection
            .warnings
            .iter()
            .any(|warning| warning.contains("not installed")));
    }

    #[test]
    fn unsupported_adapter_errors_clearly() {
        for id in ["gemini", "cursor", ""] {
            let error = detect(id).unwrap_err().to_string();
            assert!(error.contains("Unsupported adapter"), "{error}");
            assert!(mcp_config(id).is_err());
            assert!(root_instructions(id).is_err());
            assert!(register_mcp(id, Path::new("unused")).is_err());
        }
    }

    #[test]
    fn mcp_config_registers_root_mcp_serve_for_every_adapter() {
        for id in list() {
            let config = mcp_config(id).unwrap();
            assert!(
                config.snippet.contains("root mcp serve"),
                "{} missing command: {}",
                id,
                config.snippet
            );
            assert!(!config.instructions.is_empty());
        }
    }

    #[test]
    fn root_instructions_cover_the_continuity_loop() {
        for id in list() {
            let text = root_instructions(id).unwrap();
            for token in [
                "get_workspace",
                "get_goal",
                "record_decision",
                "record_finding",
                "create_checkpoint",
                "get_resume",
                "get_handoff",
            ] {
                assert!(text.contains(token), "{id} missing {token}: {text}");
            }
            assert!(!text.contains("workspace.status"), "{text}");
            assert!(!text.contains("work."), "{text}");
            assert!(!text.contains("continuity."), "{text}");
        }
    }

    #[test]
    fn compatibility_is_permissive_for_unknown_or_old_versions() {
        let old = AdapterDetection {
            id: "codex".to_string(),
            present: true,
            version: Some("0.0.1".to_string()),
            warnings: Vec::new(),
        };
        let report = compatibility_from(&old);
        assert!(report.supported);
        assert!(report.warnings.is_empty());

        let unknown = AdapterDetection {
            id: "claude".to_string(),
            present: true,
            version: None,
            warnings: Vec::new(),
        };
        let report = compatibility_from(&unknown);
        assert!(report.supported);
        assert!(report.warnings.iter().any(|w| w.contains("version")));

        let absent = AdapterDetection {
            id: "claude".to_string(),
            present: false,
            version: None,
            warnings: vec!["not installed".to_string()],
        };
        let report = compatibility_from(&absent);
        assert!(report.supported);
        assert!(report.warnings.iter().any(|w| w.contains("not installed")));
    }

    #[test]
    fn display_names_are_friendly() {
        assert_eq!(display_name("codex"), "Codex");
        assert_eq!(display_name("claude"), "Claude Code");
        assert_eq!(display_name("opencode"), "OpenCode");
    }

    #[test]
    fn supported_order_includes_opencode() {
        assert_eq!(list(), vec!["codex", "claude", "opencode"]);
    }

    #[test]
    fn opencode_absent_binary_is_not_present() {
        let live = detect("opencode").unwrap();
        assert_eq!(live.id, "opencode");
        let detection = detect_binary("opencode", ABSENT_BINARY);
        assert_eq!(detection.id, "opencode");
        assert!(!detection.present);
        assert!(detection.version.is_none());
        assert!(detection
            .warnings
            .iter()
            .any(|warning| warning.contains("not installed")));
        let config = mcp_config("opencode").unwrap();
        assert_eq!(config.format, "json");
        assert!(config.snippet.contains("\"type\": \"local\""));
        assert!(config.snippet.contains("[\"root\", \"mcp\", \"serve\"]"));
    }

    #[test]
    fn register_creates_private_file_and_second_call_is_unchanged() {
        let dir = scratch("create");
        for (id, file) in [
            ("codex", "config.toml"),
            ("claude", ".mcp.json"),
            ("opencode", "opencode.json"),
        ] {
            let path = dir.join(file);
            let created = register_mcp(id, &path).unwrap();
            assert!(!created.unchanged, "{id}");
            assert_root_shape(id, &path);
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
                assert_eq!(mode, 0o600, "{id} mode {mode:o}");
            }
            let backup = std::fs::read(backup_path(&path)).unwrap();
            assert!(
                backup.starts_with(b"root-setup-backup-v1\nabsent\n"),
                "{id}"
            );
            let bytes = std::fs::read(&path).unwrap();
            let again = register_mcp(id, &path).unwrap();
            assert!(again.unchanged, "{id}");
            assert_eq!(std::fs::read(&path).unwrap(), bytes, "{id}");
            assert_eq!(std::fs::read(backup_path(&path)).unwrap(), backup, "{id}");
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn conflicting_root_entry_is_refused() {
        let dir = scratch("conflict");
        let cases = [
            (
                "codex",
                "config.toml",
                "[mcp_servers.root]\ncommand = \"other\"\nargs = [\"mcp\", \"serve\"]\n",
            ),
            (
                "claude",
                ".mcp.json",
                "{\n  \"mcpServers\": {\n    \"root\": { \"command\": \"other\", \"args\": [\"mcp\", \"serve\"] },\n    \"keep\": { \"command\": \"npx\", \"args\": [\"a\"] }\n  }\n}\n",
            ),
            (
                "opencode",
                "opencode.json",
                "{\n  \"mcp\": {\n    \"root\": { \"type\": \"local\", \"command\": [\"node\", \"server.js\"], \"enabled\": true }\n  }\n}\n",
            ),
        ];
        for (id, file, original) in cases {
            let path = dir.join(file);
            std::fs::write(&path, original).unwrap();
            let error = register_mcp(id, &path).unwrap_err().to_string();
            assert!(
                error.contains("different command") || error.contains("leaving the file unchanged"),
                "{id}: {error}"
            );
            assert_eq!(std::fs::read(&path).unwrap(), original.as_bytes(), "{id}");
            assert!(!backup_path(&path).exists(), "{id}");
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn rollback_restores_previous_bytes_and_does_not_invent_a_second_copy() {
        let dir = scratch("rollback");
        let path = dir.join("config.toml");
        let original = b"model = \"keep\"\n";
        std::fs::write(&path, original).unwrap();
        let created = register_mcp("codex", &path).unwrap();
        assert!(!created.unchanged);
        assert_ne!(std::fs::read(&path).unwrap(), original);
        rollback_mcp_config(&path).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), original);
        let error = rollback_mcp_config(&path).unwrap_err().to_string();
        assert!(error.contains("no Root setup backup"), "{error}");
        assert_eq!(std::fs::read(&path).unwrap(), original);

        let created_path = dir.join("opencode.json");
        register_mcp("opencode", &created_path).unwrap();
        assert!(created_path.exists());
        rollback_mcp_config(&created_path).unwrap();
        assert!(!created_path.exists());
        assert!(rollback_mcp_config(&created_path).is_err());
        assert!(!created_path.exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    fn assert_root_shape(id: &str, path: &Path) {
        let text = std::fs::read_to_string(path).unwrap();
        match id {
            "codex" => {
                assert!(text.contains("[mcp_servers.root]"));
                assert!(text.contains("command = \"root\""));
                assert!(text.contains("args = [\"mcp\", \"serve\"]"));
            }
            "claude" => {
                let value: Value = serde_json::from_str(&text).unwrap();
                assert_eq!(value["mcpServers"]["root"]["command"], "root");
                assert_eq!(
                    value["mcpServers"]["root"]["args"],
                    serde_json::json!(["mcp", "serve"])
                );
            }
            "opencode" => {
                let value: Value = serde_json::from_str(&text).unwrap();
                assert_eq!(value["mcp"]["root"]["type"], "local");
                assert_eq!(value["mcp"]["root"]["enabled"], true);
                assert_eq!(
                    value["mcp"]["root"]["command"],
                    serde_json::json!(["root", "mcp", "serve"])
                );
            }
            other => panic!("unexpected adapter {other}"),
        }
    }

    fn scratch(label: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "root-adapters-{label}-{}-{nanos}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }
}
