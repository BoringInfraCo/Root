//! Approval-gated environment intents.
//!
//! MCP tools may queue an apply or rollback. They cannot approve, deny, or
//! execute one. A human `root approval` command is what marks an intent and,
//! only after approval, runs install or rollback.

use anyhow::{bail, Context, Result};
use root_nix::NixAdapter;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::Read;
use std::path::PathBuf;

const KIND_APPLY: &str = "apply";
const KIND_ROLLBACK: &str = "rollback";

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum IntentStatus {
    Pending,
    Approved,
    Denied,
    Executed,
}

impl IntentStatus {
    fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Approved => "approved",
            Self::Denied => "denied",
            Self::Executed => "executed",
        }
    }
}

impl fmt::Display for IntentStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct EnvironmentIntent {
    pub id: String,
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub package: Option<String>,
    status: IntentStatus,
    pub executed: bool,
    /// Snapshot `rollback_last` would have restored when this intent was approved.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snapshot_id: Option<String>,
}

impl EnvironmentIntent {
    /// Status word stored in intents.json: pending, approved, denied, or executed.
    pub fn status(&self) -> &'static str {
        self.status.as_str()
    }
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct QueuedIntent {
    pub intent: EnvironmentIntent,
    pub executed: bool,
}

#[derive(Debug, Serialize)]
pub struct ApprovalIndex {
    pub connector: Vec<crate::connector::ApprovalView>,
    pub environment: Vec<EnvironmentIntent>,
}

#[derive(Debug, Serialize, Deserialize, Default)]
struct IntentFile {
    intents: Vec<EnvironmentIntent>,
}

struct IntentLock {
    file: File,
}

impl Drop for IntentLock {
    fn drop(&mut self) {
        let _ = self.file.unlock();
    }
}

/// Preview an install with the same Nix adapter the CLI plan uses.
/// Does not write an intent and does not install.
pub fn plan(package: &str) -> Result<root_core::PlanReport> {
    plan_with(&live_adapter(), package)
}

fn plan_with(adapter: &impl NixAdapter, package: &str) -> Result<root_core::PlanReport> {
    root_core::plan(adapter, package)
}

/// Verify one package. Does not write an intent.
pub fn verify_package(package: &str) -> Result<Value> {
    let report = root_core::verify(package)?;
    Ok(serde_json::to_value(report)?)
}

/// Queue a pending apply. A second pending apply for the same package returns
/// the original intent and does not rewrite the file.
pub fn apply(package: &str) -> Result<QueuedIntent> {
    apply_with(&live_adapter(), package)
}

fn apply_with(adapter: &impl NixAdapter, package: &str) -> Result<QueuedIntent> {
    let report = plan_with(adapter, package)?;
    if !report.found {
        bail!("Package '{}' was not found in nixpkgs.", report.package);
    }
    let _lock = lock_intents()?;
    let mut file = read_intents()?;
    if let Some(existing) = file.intents.iter().find(|item| {
        item.kind == KIND_APPLY
            && item.status == IntentStatus::Pending
            && item.package.as_deref() == Some(report.package.as_str())
    }) {
        return Ok(queued(existing.clone()));
    }
    let intent = EnvironmentIntent {
        id: fresh_id(&file)?,
        kind: KIND_APPLY.to_string(),
        package: Some(report.package),
        status: IntentStatus::Pending,
        executed: false,
        snapshot_id: None,
    };
    file.intents.push(intent.clone());
    write_intents(&file)?;
    Ok(queued(intent))
}

/// Queue one pending rollback. Does not call rollback.
pub fn rollback() -> Result<QueuedIntent> {
    let _lock = lock_intents()?;
    let mut file = read_intents()?;
    if let Some(existing) = file
        .intents
        .iter()
        .find(|item| item.kind == KIND_ROLLBACK && item.status == IntentStatus::Pending)
    {
        return Ok(queued(existing.clone()));
    }
    let intent = EnvironmentIntent {
        id: fresh_id(&file)?,
        kind: KIND_ROLLBACK.to_string(),
        package: None,
        status: IntentStatus::Pending,
        executed: false,
        snapshot_id: None,
    };
    file.intents.push(intent.clone());
    write_intents(&file)?;
    Ok(queued(intent))
}

/// Environment intents still waiting on a human. Includes a pending request
/// and an approved intent whose execution failed, so `root approval list`
/// still shows the id that a later approve retries. A missing file is empty
/// and is not created.
pub fn list() -> Result<Vec<EnvironmentIntent>> {
    Ok(read_intents()?
        .intents
        .into_iter()
        .filter(|item| {
            !item.executed
                && (item.status == IntentStatus::Pending || item.status == IntentStatus::Approved)
        })
        .collect())
}

pub fn approval_index() -> Result<ApprovalIndex> {
    Ok(ApprovalIndex {
        connector: crate::connector::approval_list()?,
        environment: list()?,
    })
}

/// Mark an intent approved and execute it. Execution failure leaves the
/// intent approved so a later approve of the same id retries.
pub fn approve(id: &str) -> Result<EnvironmentIntent> {
    approve_with(id, execute_live)
}

fn approve_with(
    id: &str,
    execute: impl FnOnce(&EnvironmentIntent) -> Result<()>,
) -> Result<EnvironmentIntent> {
    if !intent_file()?.is_file() {
        bail!("unknown environment intent {id}");
    }
    let _lock = lock_intents()?;
    let mut file = read_intents()?;
    let Some(position) = file.intents.iter().position(|item| item.id == id) else {
        bail!("unknown environment intent {id}");
    };
    if file.intents[position].executed || file.intents[position].status == IntentStatus::Executed {
        return Ok(file.intents[position].clone());
    }
    if file.intents[position].status == IntentStatus::Denied {
        bail!("environment intent {id} is denied");
    }
    if file.intents[position].status == IntentStatus::Pending {
        if file.intents[position].kind == KIND_ROLLBACK
            && file.intents[position].snapshot_id.is_none()
        {
            if let Ok(snapshot_id) = root_core::rollback_target_id() {
                file.intents[position].snapshot_id = Some(snapshot_id);
            }
        }
        file.intents[position].status = IntentStatus::Approved;
        write_intents(&file)?;
    } else if file.intents[position].status != IntentStatus::Approved {
        bail!(
            "environment intent {id} is {}",
            file.intents[position].status
        );
    }
    let snapshot = file.intents[position].clone();
    execute(&snapshot)?;
    file.intents[position].status = IntentStatus::Executed;
    file.intents[position].executed = true;
    write_intents(&file)?;
    Ok(file.intents[position].clone())
}

/// Mark an intent denied. Does not execute it.
pub fn deny(id: &str) -> Result<EnvironmentIntent> {
    if !intent_file()?.is_file() {
        bail!("unknown environment intent {id}");
    }
    let _lock = lock_intents()?;
    let mut file = read_intents()?;
    let Some(position) = file.intents.iter().position(|item| item.id == id) else {
        bail!("unknown environment intent {id}");
    };
    if file.intents[position].executed || file.intents[position].status == IntentStatus::Executed {
        return Ok(file.intents[position].clone());
    }
    if file.intents[position].status != IntentStatus::Denied {
        file.intents[position].status = IntentStatus::Denied;
        file.intents[position].executed = false;
        write_intents(&file)?;
    }
    Ok(file.intents[position].clone())
}

fn execute_live(intent: &EnvironmentIntent) -> Result<()> {
    let adapter = live_adapter();
    match intent.kind.as_str() {
        KIND_APPLY => {
            let package = intent
                .package
                .as_deref()
                .context("apply intent is missing a package")?;
            root_core::install(&adapter, package)?;
            Ok(())
        }
        KIND_ROLLBACK => execute_rollback(&adapter, intent),
        other => bail!("unknown environment intent kind {other}"),
    }
}

fn execute_rollback(adapter: &impl NixAdapter, intent: &EnvironmentIntent) -> Result<()> {
    match intent.snapshot_id.as_deref() {
        Some(snapshot_id) => {
            root_core::rollback_to(adapter, snapshot_id)?;
        }
        None => {
            root_core::rollback_last(adapter)?;
        }
    }
    Ok(())
}

fn queued(intent: EnvironmentIntent) -> QueuedIntent {
    QueuedIntent {
        intent,
        executed: false,
    }
}

fn live_adapter() -> root_nix::RealNixAdapter {
    let profile_path = std::env::var("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("~"))
        .join(".root")
        .join("profiles")
        .join("default");
    root_nix::RealNixAdapter::new(profile_path)
}

fn root_dir() -> Result<PathBuf> {
    crate::policy::root_dir()
}

fn environment_dir() -> Result<PathBuf> {
    Ok(root_dir()?.join("environment"))
}

fn intent_file() -> Result<PathBuf> {
    Ok(environment_dir()?.join("intents.json"))
}

fn read_intents() -> Result<IntentFile> {
    let path = intent_file()?;
    if !path.is_file() {
        return Ok(IntentFile::default());
    }
    let text =
        fs::read_to_string(&path).with_context(|| format!("could not read {}", path.display()))?;
    serde_json::from_str(&text).with_context(|| format!("could not read {}", path.display()))
}

fn write_intents(file: &IntentFile) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let dir = environment_dir()?;
    fs::create_dir_all(&dir)?;
    let path = dir.join("intents.json");
    let tmp = dir.join("intents.json.tmp");
    let body = serde_json::to_vec_pretty(file)?;
    fs::write(&tmp, &body)?;
    fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600))?;
    fs::rename(&tmp, &path).context("could not store environment intents")?;
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
    Ok(())
}

fn lock_intents() -> Result<IntentLock> {
    let dir = environment_dir()?;
    fs::create_dir_all(&dir)?;
    let file = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .open(dir.join(".lock"))?;
    file.lock().context("could not lock environment intents")?;
    Ok(IntentLock { file })
}

fn fresh_id(file: &IntentFile) -> Result<String> {
    for _ in 0..8 {
        let mut bytes = [0u8; 8];
        File::open("/dev/urandom")
            .context("could not read randomness for an environment intent id")?
            .read_exact(&mut bytes)?;
        let id = format!("env_{}", hex::encode(bytes));
        if !file.intents.iter().any(|item| item.id == id) {
            return Ok(id);
        }
    }
    bail!("could not allocate an environment intent id")
}

#[cfg(test)]
mod tests {
    use super::*;
    use root_nix::MockNixAdapter;
    use std::ffi::OsString;
    use std::path::Path;
    use std::sync::MutexGuard;
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    struct RootGuard {
        previous: Option<OsString>,
        dir: PathBuf,
        _lock: MutexGuard<'static, ()>,
    }

    impl RootGuard {
        fn set(tag: &str) -> Self {
            let lock = crate::policy::lock_test_root_dir();
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let dir = std::env::temp_dir().join(format!(
                "root_env_intent_{tag}_{}_{nanos}",
                std::process::id()
            ));
            fs::create_dir_all(&dir).unwrap();
            let previous = std::env::var_os("ROOT_DIR");
            std::env::set_var("ROOT_DIR", &dir);
            Self {
                previous,
                dir,
                _lock: lock,
            }
        }

        fn intent_path(&self) -> PathBuf {
            self.dir.join("environment").join("intents.json")
        }
    }

    impl Drop for RootGuard {
        fn drop(&mut self) {
            match &self.previous {
                Some(value) => std::env::set_var("ROOT_DIR", value),
                None => std::env::remove_var("ROOT_DIR"),
            }
            let _ = fs::remove_dir_all(&self.dir);
        }
    }

    fn files_under(dir: &Path) -> Vec<String> {
        let mut found = Vec::new();
        walk(dir, dir, &mut found);
        found.sort();
        found
    }

    fn walk(root: &Path, dir: &Path, found: &mut Vec<String>) {
        let entries = match fs::read_dir(dir) {
            Ok(entries) => entries,
            Err(_) => return,
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(root, &path, found);
            } else {
                let relative = path.strip_prefix(root).unwrap_or(&path);
                found.push(relative.display().to_string());
            }
        }
    }

    #[test]
    fn plan_does_not_write_intents() {
        let guard = RootGuard::set("plan");
        let error = plan("not-a-real-root-package").unwrap_err();
        assert!(error.to_string().contains("does not support"), "{error}");
        let adapter = MockNixAdapter::new(true);
        let report = plan_with(&adapter, "jq").unwrap();
        assert!(report.found);
        assert_eq!(report.package, "jq");
        let unsupported = apply_with(&adapter, "not-a-real-root-package").unwrap_err();
        assert!(
            unsupported.to_string().contains("does not support"),
            "{unsupported}"
        );
        assert!(!guard.dir.join("environment").exists());
    }

    #[test]
    fn duplicate_pending_apply_is_unchanged() {
        use std::os::unix::fs::PermissionsExt;
        let guard = RootGuard::set("apply");
        let adapter = MockNixAdapter::new(true);
        let first = apply_with(&adapter, "jq").unwrap();
        assert!(!first.executed);
        assert_eq!(first.intent.kind, KIND_APPLY);
        assert_eq!(first.intent.package.as_deref(), Some("jq"));
        assert_eq!(first.intent.status, IntentStatus::Pending);
        assert!(!first.intent.executed);
        assert!(first.intent.id.starts_with("env_"));
        let path = guard.intent_path();
        let before = fs::read(&path).unwrap();
        let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        let modified = fs::metadata(&path).unwrap().modified().unwrap();
        std::thread::sleep(Duration::from_millis(20));
        let second = apply_with(&adapter, "jq").unwrap();
        assert_eq!(second.intent, first.intent);
        assert!(!second.executed);
        assert_eq!(fs::read(&path).unwrap(), before);
        assert_eq!(fs::metadata(&path).unwrap().modified().unwrap(), modified);
    }

    #[test]
    fn rollback_is_not_executed_by_the_mcp_function() {
        let guard = RootGuard::set("rollback");
        let first = rollback().unwrap();
        assert!(!first.executed);
        assert_eq!(first.intent.kind, KIND_ROLLBACK);
        assert_eq!(first.intent.status, IntentStatus::Pending);
        assert!(!first.intent.executed);
        assert!(first.intent.package.is_none());
        assert!(first.intent.id.starts_with("env_"));
        let path = guard.intent_path();
        let before = fs::read(&path).unwrap();
        let modified = fs::metadata(&path).unwrap().modified().unwrap();
        std::thread::sleep(Duration::from_millis(20));
        let second = rollback().unwrap();
        assert_eq!(second.intent, first.intent);
        assert!(!second.executed);
        assert_eq!(fs::read(&path).unwrap(), before);
        assert_eq!(fs::metadata(&path).unwrap().modified().unwrap(), modified);
        assert_eq!(
            files_under(&guard.dir),
            vec![
                "environment/.lock".to_string(),
                "environment/intents.json".to_string()
            ]
        );
    }

    #[test]
    fn deny_does_not_execute() {
        let guard = RootGuard::set("deny");
        let queued = rollback().unwrap();
        let denied = deny(&queued.intent.id).unwrap();
        assert_eq!(denied.status, IntentStatus::Denied);
        assert!(!denied.executed);
        assert_eq!(denied.id, queued.intent.id);
        let again = deny(&queued.intent.id).unwrap();
        assert_eq!(again, denied);
        assert_eq!(
            files_under(&guard.dir),
            vec![
                "environment/.lock".to_string(),
                "environment/intents.json".to_string()
            ]
        );
    }

    #[test]
    fn missing_intents_file_is_not_created_by_list() {
        let guard = RootGuard::set("list");
        let pending = list().unwrap();
        assert!(pending.is_empty());
        assert!(!guard.dir.join("environment").exists());
        let missing = approve("env_missing").unwrap_err();
        assert!(missing.to_string().contains("unknown"), "{missing}");
        assert!(!guard.dir.join("environment").exists());
    }

    #[test]
    fn failed_approve_retries_the_same_intent() {
        let guard = RootGuard::set("retry");
        let queued = rollback().unwrap();
        let id = queued.intent.id.clone();
        let error = approve_with(&id, |_| bail!("boom")).unwrap_err();
        assert!(error.to_string().contains("boom"), "{error}");
        let stored: IntentFile =
            serde_json::from_slice(&fs::read(guard.intent_path()).unwrap()).unwrap();
        assert_eq!(stored.intents.len(), 1);
        assert_eq!(stored.intents[0].status, IntentStatus::Approved);
        assert!(!stored.intents[0].executed);
        let visible = list().unwrap();
        assert_eq!(visible.len(), 1);
        assert_eq!(visible[0].id, id);
        let mut runs = 0;
        let executed = approve_with(&id, |_| {
            runs += 1;
            Ok(())
        })
        .unwrap();
        assert_eq!(runs, 1);
        assert_eq!(executed.status, IntentStatus::Executed);
        assert!(executed.executed);
        let repeated = approve_with(&id, |_| {
            runs += 1;
            Ok(())
        })
        .unwrap();
        assert_eq!(runs, 1);
        assert_eq!(repeated, executed);
        let denied = deny(&id).unwrap();
        assert_eq!(denied, executed);
        assert_eq!(runs, 1);
        let stored: IntentFile =
            serde_json::from_slice(&fs::read(guard.intent_path()).unwrap()).unwrap();
        assert_eq!(stored.intents.len(), 1);
    }

    fn lock_package_names(dir: &Path) -> Vec<String> {
        let value: serde_json::Value =
            serde_json::from_slice(&fs::read(dir.join("root.lock")).unwrap()).unwrap();
        value["packages"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|package| package["name"].as_str().map(str::to_string))
            .collect()
    }

    fn safety_snapshot_count(target: &str) -> usize {
        root_core::history()
            .unwrap()
            .snapshots
            .iter()
            .filter(|snapshot| snapshot.reason == format!("before rollback to {target}"))
            .count()
    }

    #[test]
    fn failed_approve_retries_the_same_rollback_snapshot() {
        let guard = RootGuard::set("rollback_retry");
        let adapter = MockNixAdapter::new(true);
        root_core::install(&adapter, "ffmpeg").unwrap();
        let history = root_core::history().unwrap();
        let target = history.snapshots[0].id.clone();
        assert_eq!(history.snapshots[0].reason, "before install ffmpeg");
        assert!(lock_package_names(&guard.dir)
            .iter()
            .any(|name| name == "ffmpeg"));

        let queued = rollback().unwrap();
        let id = queued.intent.id.clone();

        let early = approve_with(&id, |_| bail!("boom")).unwrap_err();
        assert!(early.to_string().contains("boom"), "{early}");
        let stored: IntentFile =
            serde_json::from_slice(&fs::read(guard.intent_path()).unwrap()).unwrap();
        assert_eq!(stored.intents.len(), 1);
        assert_eq!(stored.intents[0].status, IntentStatus::Approved);
        assert!(!stored.intents[0].executed);
        assert_eq!(
            stored.intents[0].snapshot_id.as_deref(),
            Some(target.as_str())
        );
        assert_eq!(safety_snapshot_count(&target), 0);
        assert!(lock_package_names(&guard.dir)
            .iter()
            .any(|name| name == "ffmpeg"));

        let crashed = approve_with(&id, |intent| {
            assert_eq!(intent.snapshot_id.as_deref(), Some(target.as_str()));
            execute_rollback(&adapter, intent)?;
            bail!("stopped before marking the intent executed")
        })
        .unwrap_err();
        assert!(crashed.to_string().contains("stopped before"), "{crashed}");
        let stored: IntentFile =
            serde_json::from_slice(&fs::read(guard.intent_path()).unwrap()).unwrap();
        assert_eq!(
            stored.intents[0].snapshot_id.as_deref(),
            Some(target.as_str())
        );
        assert_eq!(stored.intents[0].status, IntentStatus::Approved);
        assert!(!stored.intents[0].executed);
        assert_eq!(safety_snapshot_count(&target), 1);
        assert!(!lock_package_names(&guard.dir)
            .iter()
            .any(|name| name == "ffmpeg"));

        let executed = approve_with(&id, |intent| {
            assert_eq!(intent.snapshot_id.as_deref(), Some(target.as_str()));
            execute_rollback(&adapter, intent)
        })
        .unwrap();
        assert_eq!(executed.snapshot_id.as_deref(), Some(target.as_str()));
        assert_eq!(executed.status, IntentStatus::Executed);
        assert!(executed.executed);
        assert_eq!(safety_snapshot_count(&target), 1);
        assert!(!lock_package_names(&guard.dir)
            .iter()
            .any(|name| name == "ffmpeg"));
        let profile = adapter.list().unwrap();
        assert!(!profile.contains("ffmpeg"), "{profile}");
    }

    #[test]
    fn existing_status_strings_still_load() {
        let raw = r#"{
            "intents": [
                {"id":"env_pending","kind":"apply","package":"jq","status":"pending","executed":false},
                {"id":"env_approved","kind":"rollback","status":"approved","executed":false},
                {"id":"env_denied","kind":"apply","package":"jq","status":"denied","executed":false},
                {"id":"env_executed","kind":"rollback","status":"executed","executed":true,"snapshot_id":"snap_1"}
            ]
        }"#;
        let file: IntentFile = serde_json::from_str(raw).unwrap();
        assert_eq!(file.intents[0].status, IntentStatus::Pending);
        assert_eq!(file.intents[1].status, IntentStatus::Approved);
        assert!(file.intents[1].snapshot_id.is_none());
        assert_eq!(file.intents[2].status, IntentStatus::Denied);
        assert_eq!(file.intents[3].status, IntentStatus::Executed);
        assert_eq!(file.intents[3].snapshot_id.as_deref(), Some("snap_1"));
        let encoded = serde_json::to_value(&file.intents[0]).unwrap();
        assert_eq!(encoded["status"], "pending");
        assert_eq!(file.intents[0].status(), "pending");
    }

    #[test]
    fn unknown_status_string_is_rejected() {
        let raw = r#"{"intents":[{"id":"env_bad","kind":"apply","package":"jq","status":"queued","executed":false}]}"#;
        let error = serde_json::from_str::<IntentFile>(raw).unwrap_err();
        assert!(
            error.to_string().contains("queued") || error.to_string().contains("unknown variant"),
            "{error}"
        );
    }

    #[test]
    fn stored_intent_status_strings_load_from_disk() {
        let guard = RootGuard::set("status_load");
        let dir = guard.dir.join("environment");
        fs::create_dir_all(&dir).unwrap();
        let path = guard.intent_path();
        fs::write(
            &path,
            r#"{
            "intents": [
                {"id":"env_pending","kind":"apply","package":"jq","status":"pending","executed":false},
                {"id":"env_approved","kind":"rollback","status":"approved","executed":false},
                {"id":"env_denied","kind":"apply","package":"jq","status":"denied","executed":false},
                {"id":"env_executed","kind":"rollback","status":"executed","executed":true,"snapshot_id":"snap_1"}
            ]
        }"#,
        )
        .unwrap();
        let file = read_intents().unwrap();
        assert_eq!(file.intents.len(), 4);
        assert_eq!(file.intents[0].status(), "pending");
        assert_eq!(file.intents[1].status(), "approved");
        assert_eq!(file.intents[2].status(), "denied");
        assert_eq!(file.intents[3].status(), "executed");
        assert_eq!(file.intents[3].snapshot_id.as_deref(), Some("snap_1"));
        let visible = list().unwrap();
        assert_eq!(
            visible
                .iter()
                .map(|item| item.id.as_str())
                .collect::<Vec<_>>(),
            vec!["env_pending", "env_approved"]
        );
    }

    #[test]
    fn unknown_stored_status_fails_to_load() {
        let guard = RootGuard::set("status_bad");
        let dir = guard.dir.join("environment");
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            guard.intent_path(),
            r#"{"intents":[{"id":"env_bad","kind":"apply","package":"jq","status":"queued","executed":false}]}"#,
        )
        .unwrap();
        let error = read_intents().unwrap_err();
        assert!(
            error.to_string().contains("could not read")
                || error.to_string().contains("queued")
                || error.to_string().contains("unknown variant"),
            "{error}"
        );
        let list_error = list().unwrap_err();
        assert!(
            list_error.to_string().contains("could not read")
                || list_error.to_string().contains("queued")
                || list_error.to_string().contains("unknown variant"),
            "{list_error}"
        );
    }
}
