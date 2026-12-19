//! MCP server state: one workspace store plus the active agent session.

use crate::policy::Policy;
use anyhow::Result;
use root_work::{Repository, WorkStore};
use std::path::PathBuf;

/// Which built-in tools a session or a single request may see.
/// `toolsets == None` means every toolset.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ToolView {
    pub(crate) read_only: bool,
    pub(crate) toolsets: Option<Vec<String>>,
}

impl ToolView {
    pub(crate) fn all() -> Self {
        Self {
            read_only: false,
            toolsets: None,
        }
    }

    pub(crate) fn intersect(self, other: &Self) -> Self {
        let toolsets = match (&self.toolsets, &other.toolsets) {
            (None, None) => None,
            (Some(left), None) => Some(left.clone()),
            (None, Some(right)) => Some(right.clone()),
            (Some(left), Some(right)) => Some(
                left.iter()
                    .filter(|name| right.iter().any(|item| item == *name))
                    .cloned()
                    .collect(),
            ),
        };
        Self {
            read_only: self.read_only || other.read_only,
            toolsets,
        }
    }
}

pub struct ServerState {
    pub(crate) store: WorkStore,
    pub(crate) root_dir: PathBuf,
    pub(crate) repository: Repository,
    pub(crate) policy: Policy,
    pub(crate) session_id: Option<String>,
    pub(crate) harness: Option<String>,
    pub(crate) agent: Option<String>,
    pub(crate) client_name: Option<String>,
    pub(crate) client_version: Option<String>,
    pub(crate) protocol_version: Option<String>,
    pub(crate) initialized: bool,
    pub(crate) session_view: ToolView,
    pub(crate) request_view: ToolView,
}

impl ServerState {
    pub fn new(
        store: WorkStore,
        root_dir: PathBuf,
        repository: Repository,
        policy: Policy,
    ) -> Self {
        Self {
            store,
            root_dir,
            repository,
            policy,
            session_id: None,
            harness: None,
            agent: None,
            client_name: None,
            client_version: None,
            protocol_version: None,
            initialized: false,
            session_view: ToolView::all(),
            request_view: ToolView::all(),
        }
    }

    pub fn store(&self) -> &WorkStore {
        &self.store
    }

    pub fn session_id(&self) -> Option<&str> {
        self.session_id.as_deref()
    }

    pub fn agent(&self) -> Option<&str> {
        self.agent.as_deref()
    }

    pub fn harness(&self) -> Option<&str> {
        self.harness.as_deref()
    }

    pub fn client_name(&self) -> Option<&str> {
        self.client_name.as_deref()
    }

    pub fn client_version(&self) -> Option<&str> {
        self.client_version.as_deref()
    }

    pub fn protocol_version(&self) -> Option<&str> {
        self.protocol_version.as_deref()
    }

    pub fn is_initialized(&self) -> bool {
        self.initialized
    }

    /// Associate an agent session with this connection. Re-initialization keeps
    /// the original session rather than duplicating it.
    pub fn initialize(&mut self, harness: String, agent: String) -> Result<()> {
        self.harness = Some(harness);
        self.agent = Some(agent);
        if self.session_id.is_none() {
            let harness = self.harness.clone();
            let agent = self.agent.clone();
            let session = self
                .store
                .start_session(harness.as_deref(), agent.as_deref())?;
            self.session_id = Some(session.id);
        }
        self.initialized = true;
        Ok(())
    }
}
