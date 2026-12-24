use std::path::PathBuf;
use std::sync::Arc;

use anyhow::Result;
use async_trait::async_trait;
use serde_json::Value;

use crate::harness::{
    Harness, HarnessCapabilities, McpAuth, McpServerState, PermissionMode, Posture, RuntimeInfo,
};
use crate::ids::SessionId;
use crate::permission::{PermissionBroker, PermissionPolicy};
use crate::store::SessionStore;
use crate::SessionEvent;

/// What a runtime can actually do. A missing capability is shown, never
/// hidden. (Urgency no longer changes delivery timing at all: delivery.rs.)
pub type AdapterCapabilities = HarnessCapabilities;

/// A tool the node offers every session (the bus tools), served in
/// whatever way the harness reaches tools — in-process for Claude, a
/// stdio bridge for Codex.
pub struct ToolDef {
    pub name: &'static str,
    pub description: String,
    pub input_schema: Value,
}

pub trait ToolProvider: Send + Sync {
    fn list(&self) -> Vec<ToolDef>;
    /// Sync and fast by contract; returns the text result or an error text.
    fn call(&self, name: &str, args: Value) -> std::result::Result<String, String>;
}

/// How to start a session, harness-neutrally. Adapters map it to their argv
/// and handshake (PROPOSALS-HARNESSES.md §3.1).
#[derive(Clone)]
pub struct SpawnSpec {
    pub repo: PathBuf,
    /// Aspen's own id for a fresh session (Claude uses it as the session id).
    pub session_id: SessionId,
    pub resume: Option<String>,
    pub fork: bool,
    pub resume_at: Option<String>,
    pub model: Option<String>,
    /// The harness's own mode id, when the operator chose one explicitly.
    pub mode: Option<String>,
    /// Aspen's posture; the adapter maps it when `mode` is absent.
    pub posture: Option<Posture>,
    pub policy: PermissionPolicy,
    pub charter: Option<String>,
    pub extra_args: Vec<String>,
    /// Environment for the harness process: the session's identity as
    /// `ASPEN_AGENT` (the bus address), `ASPEN_AGENT_NAME`, `ASPEN_CHANNEL`,
    /// `ASPEN_NODE`, `ASPEN_SESSION_ID`, and the node's API for hooks and
    /// MCP servers that want to talk back (`ASPEN_NODE_API`,
    /// `ASPEN_NODE_TOKEN`). Names are validated by the adapters.
    pub env: Vec<(String, String)>,
    /// Plugin directories (Claude `--plugin-dir`); ignored by harnesses
    /// without the capability.
    pub plugin_dirs: Vec<String>,
    pub tools: Option<Arc<dyn ToolProvider>>,
    pub broker: Option<Arc<dyn PermissionBroker>>,
    /// The agent's address, for the harness's originator/entrypoint stamp
    /// and the tool bridge.
    pub agent: String,
    /// A token the tool bridge presents to the node (Codex).
    pub bridge_token: Option<String>,
    /// The node's local API address, for the tool bridge.
    pub node_api: Option<String>,
    /// Run the runtime under an agent host so it outlives this node
    /// (PROPOSALS-2026-12-A); None: a child of the node, as before.
    pub host: Option<crate::host::HostLaunch>,
    /// How hard the model thinks (Aspen's words: low … max), for runtimes
    /// that take it per session rather than as an argument.
    pub effort: Option<String>,
    /// The agent's skills from Aspen's library (PROPOSALS-2026-11-F): for
    /// Claude a plugin folder, for Codex the folder of skills inside it.
    pub skills: Option<String>,
}

/// One harness: how to spawn its sessions and read its store.
#[async_trait]
pub trait AgentAdapter: Send + Sync {
    fn harness(&self) -> Harness;
    fn capabilities(&self) -> HarnessCapabilities;
    fn permission_modes(&self) -> Vec<PermissionMode>;
    /// The harness's mode id for a posture.
    fn mode_for_posture(&self, posture: Posture) -> Option<String>;
    async fn spawn(
        &self,
        spec: SpawnSpec,
    ) -> Result<(
        Arc<dyn SessionHandle>,
        tokio::sync::mpsc::Receiver<SessionEvent>,
    )>;
    /// Take back a session an agent host kept running (PROPOSALS-2026-12-A
    /// §H-2). `spec` carries what the node serves the session (tools, the
    /// broker, the agent); nothing is started.
    async fn attach(
        &self,
        conn: crate::host::HostConn,
        spec: SpawnSpec,
    ) -> Result<(
        Arc<dyn SessionHandle>,
        tokio::sync::mpsc::Receiver<SessionEvent>,
    )> {
        let _ = (conn, spec);
        Err(Unsupported {
            harness: self.harness(),
            what: "running under an agent host",
        }
        .into())
    }
    fn store(&self) -> Arc<dyn SessionStore>;
    /// The installed binary's version, if it can be found.
    fn version(&self) -> Option<String>;
    /// Run the binary for its version now, and keep it for [`version`].
    /// Blocking: a second or more on Windows.
    ///
    /// [`version`]: AgentAdapter::version
    fn read_version(&self) -> Option<String> {
        self.version()
    }
    /// The runtime's own command that updates it in place: a fixed
    /// program and arguments, no shell. `None`: it has none.
    fn update_command(&self) -> Option<std::process::Command> {
        None
    }
    /// The binary name, for inventory.
    fn binary(&self) -> &'static str;
    /// Why this node can't run sessions on it, when it can't (installed
    /// but below the version Aspen needs).
    fn unusable(&self) -> Option<String> {
        None
    }
}

/// A capability the handle does not have.
#[derive(Debug, thiserror::Error)]
#[error("not available for {harness} sessions: {what}")]
pub struct Unsupported {
    pub harness: Harness,
    pub what: &'static str,
}

/// The live handle to one running agent session.
///
/// The adapter behind this trait owns every protocol quirk of its runtime;
/// nothing protocol-shaped leaks upward. Events flow out separately (an
/// `mpsc::Receiver<SessionEvent>` returned at spawn) so consumers can be
/// moved freely.
#[async_trait]
pub trait SessionHandle: Send + Sync {
    fn id(&self) -> SessionId;
    fn harness(&self) -> Harness;
    fn capabilities(&self) -> AdapterCapabilities;
    /// What the runtime said about itself (models, commands, mode…), once known.
    fn runtime_info(&self) -> RuntimeInfo;

    /// Send content into the session as user-role input. Returns the wire
    /// uuid of the sent message so callers can correlate the runtime's
    /// delivery ack (`UserReplay`) — the bus trail's proof of ingestion.
    async fn send_user(&self, text: String) -> Result<String>;

    /// Send structured user content — an array of runtime content blocks
    /// (text and images interleaved) — for runtimes that accept it.
    /// Default: not supported.
    async fn send_user_content(&self, content: serde_json::Value) -> Result<String> {
        let _ = content;
        anyhow::bail!("this runtime does not accept structured user content")
    }

    /// Add to a resumed session's own instructions, without a turn. Default:
    /// not supported.
    async fn add_instructions(&self, text: &str) -> Result<()> {
        let _ = text;
        Err(Unsupported {
            harness: self.harness(),
            what: "adding instructions",
        }
        .into())
    }

    /// Abort the in-flight turn (if the runtime supports it).
    async fn interrupt(&self) -> Result<()>;

    /// Clean shutdown ladder. Must be safe to call on an already-dead
    /// session.
    async fn shutdown(&self) -> Result<()>;

    /// Switch model; takes effect next turn.
    async fn set_model(&self, model: Option<&str>) -> Result<()> {
        let _ = model;
        Err(Unsupported {
            harness: self.harness(),
            what: "changing the model",
        }
        .into())
    }
    /// Live-switch the permission mode (a harness mode id).
    async fn set_mode(&self, mode: &str) -> Result<()> {
        let _ = mode;
        Err(Unsupported {
            harness: self.harness(),
            what: "changing the mode",
        }
        .into())
    }
    /// Context usage breakdown, in the harness's own shape.
    async fn context_usage(&self) -> Result<Value> {
        Err(Unsupported {
            harness: self.harness(),
            what: "context usage",
        }
        .into())
    }
    /// A recap the runtime writes apart from the conversation (Codex: an
    /// ephemeral fork). None: the runtime has its own command for it
    /// (Claude's `/recap`), run as a side turn.
    async fn recap_text(&self, prompt: &str) -> Result<Option<String>> {
        let _ = prompt;
        Ok(None)
    }
    /// Set how hard the model thinks (Aspen's words: low … max; None: the
    /// model's default), from the next turn or at once.
    async fn set_effort(&self, effort: Option<&str>) -> Result<()> {
        let _ = effort;
        Err(Unsupported {
            harness: self.harness(),
            what: "setting the effort",
        }
        .into())
    }
    /// Reload plugins/skills/commands from disk.
    async fn reload(&self) -> Result<Value> {
        Err(Unsupported {
            harness: self.harness(),
            what: "reloading plugins",
        }
        .into())
    }

    /// Whether an agent host holds this process (PROPOSALS-2026-12-A).
    fn hosted(&self) -> bool {
        false
    }
    /// Let go of a hosted process: it keeps running, and the next node
    /// takes it back. A no-op for a child of the node.
    fn detach(&self) {}
    /// Keep a note in the agent host for the next node (merged by key).
    fn host_memo(&self, key: &str, value: Value) {
        let _ = (key, value);
    }

    /// The harness process id, for the process-tree view (PROPOSALS-MCP.md §6).
    fn pid(&self) -> Option<u32> {
        None
    }

    /// MCP servers as the harness sees them now (PROPOSALS-MCP.md §3.1).
    async fn mcp_servers(&self) -> Result<Vec<McpServerState>> {
        Err(Unsupported {
            harness: self.harness(),
            what: "MCP server status",
        }
        .into())
    }
    /// Reconnect one server; Err carries the harness's reason.
    async fn mcp_reconnect(&self, name: &str) -> Result<()> {
        let _ = name;
        Err(Unsupported {
            harness: self.harness(),
            what: "reconnecting an MCP server",
        }
        .into())
    }
    async fn mcp_toggle(&self, name: &str, enabled: bool) -> Result<()> {
        let _ = (name, enabled);
        Err(Unsupported {
            harness: self.harness(),
            what: "enabling or disabling an MCP server",
        }
        .into())
    }
    async fn mcp_authenticate(&self, name: &str) -> Result<McpAuth> {
        let _ = name;
        Err(Unsupported {
            harness: self.harness(),
            what: "MCP authentication",
        }
        .into())
    }
    /// Add a server to the running session (harness config shape).
    async fn mcp_add(&self, name: &str, config: Value) -> Result<()> {
        let _ = (name, config);
        Err(Unsupported {
            harness: self.harness(),
            what: "adding an MCP server to a running session",
        }
        .into())
    }
}
