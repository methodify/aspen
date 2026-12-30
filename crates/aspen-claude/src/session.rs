//! The protocol client: owns the handshake, control correlation, the four
//! CLI-initiated request subtypes, permissions, and event normalization.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{anyhow, Context, Result};
use async_trait::async_trait;
use serde_json::{json, Value};
use tokio::sync::{mpsc, oneshot};
use uuid::Uuid;

pub use aspen_core::permission::PermissionPolicy;
use aspen_core::{
    AdapterCapabilities, Harness, PromptKind, RuntimeInfo, SessionEvent, SessionHandle, SessionId,
};

use crate::mcp::McpServer;
use crate::normalize::normalize;
use crate::process::{self, SpawnSpec};

#[derive(Debug, Clone)]
pub struct ClaudeConfig {
    pub repo: PathBuf,
    pub session_id: SessionId,
    pub resume: Option<String>,
    /// With resume: branch to a fresh session id instead of appending.
    pub fork: bool,
    /// With resume: truncate history to this message first.
    pub resume_at: Option<String>,
    pub permission_mode: Option<String>,
    pub model: Option<String>,
    pub policy: PermissionPolicy,
    pub claude_bin: String,
    /// Injected as `appendSystemPrompt` at initialize — the session's
    /// charter (who you are on the bus), when set.
    pub charter: Option<String>,
    /// Extra CLI arguments appended verbatim after the protocol flags
    /// (harness defaults + per-session args, already split).
    pub extra_args: Vec<String>,
    /// Extra environment for the process (the session's identity, the
    /// node's API); see `aspen_core::SpawnSpec::env`.
    pub env: Vec<(String, String)>,
    /// Run under an agent host (PROPOSALS-2026-12-A) instead of as a child.
    pub host: Option<aspen_core::host::HostLaunch>,
}

impl ClaudeConfig {
    pub fn new(repo: PathBuf) -> Self {
        Self {
            repo,
            session_id: SessionId::new(),
            resume: None,
            fork: false,
            resume_at: None,
            permission_mode: None,
            model: None,
            policy: PermissionPolicy::ReadOnlyAuto,
            claude_bin: "claude".into(),
            charter: None,
            extra_args: Vec::new(),
            env: Vec::new(),
            host: None,
        }
    }
}

type Pending = Arc<Mutex<HashMap<String, oneshot::Sender<Result<Value, String>>>>>;

/// Everything learned from the `initialize` response (commands, models,
/// account, current mode) — populated once the handshake completes.
#[derive(Default)]
pub struct HandshakeInfo(Mutex<Option<Value>>);

impl HandshakeInfo {
    pub fn get(&self) -> Option<Value> {
        self.0.lock().unwrap().clone()
    }

    /// Take the `commands` of `from`, an answer to a reload or a
    /// `commands_changed` frame. The handshake with them, when it changed.
    fn with_commands(&self, from: &Value) -> Option<Value> {
        let new = from.get("commands").filter(|c| c.is_array())?;
        let mut h = self.0.lock().unwrap();
        let h = h.as_mut()?;
        if !h.is_object() || h.get("commands") == Some(new) {
            return None;
        }
        h["commands"] = new.clone();
        Some(h.clone())
    }
}

pub struct ClaudeSession {
    id: SessionId,
    stdin_tx: mpsc::Sender<String>,
    pending: Pending,
    kill_tx: Mutex<Option<oneshot::Sender<()>>>,
    pub handshake: Arc<HandshakeInfo>,
    pid: Option<u32>,
    /// Present when an agent host holds the process (PROPOSALS-2026-12-A).
    host: Option<aspen_core::host::HostControl>,
}

/// How the process ends: a child of this node, or one an agent host holds.
enum Ending {
    Child(Box<tokio::process::Child>),
    Host(
        oneshot::Receiver<Option<i32>>,
        aspen_core::host::HostControl,
    ),
}

impl ClaudeSession {
    /// Spawn with the config's policy as the broker (no operator surface).
    pub async fn spawn(
        cfg: ClaudeConfig,
        mcp: McpServer,
    ) -> Result<(Arc<Self>, mpsc::Receiver<SessionEvent>)> {
        let broker: Arc<dyn crate::broker::PermissionBroker> = Arc::new(PolicyBroker(cfg.policy));
        Self::spawn_with_broker(cfg, mcp, broker).await
    }

    /// Spawn, wire the loops, and perform the `initialize` handshake.
    /// Returns the handle plus the normalized event stream.
    pub async fn spawn_with_broker(
        cfg: ClaudeConfig,
        mcp: McpServer,
        broker: Arc<dyn crate::broker::PermissionBroker>,
    ) -> Result<(Arc<Self>, mpsc::Receiver<SessionEvent>)> {
        let mut spec = SpawnSpec::new(cfg.repo.clone());
        spec.claude_bin = cfg.claude_bin.clone();
        spec.permission_mode = cfg.permission_mode.clone();
        spec.model = cfg.model.clone();
        spec.extra_args = cfg.extra_args.clone();
        spec.extra_env.extend(cfg.env.iter().cloned());
        if let Some(r) = &cfg.resume {
            spec.resume = Some(r.clone());
            spec.fork_session = cfg.fork;
            spec.resume_at = cfg.resume_at.clone();
        } else {
            spec.session_id = Some(cfg.session_id.to_string());
        }

        let (session, events_rx) = if let Some(h) = &cfg.host {
            let mut env = vec![("CLAUDE_CODE_ENTRYPOINT".to_owned(), spec.entrypoint.clone())];
            env.extend(spec.extra_env.iter().cloned());
            let hs = aspen_core::host::HostSpec {
                program: spec.claude_bin.clone(),
                args: spec.argv(),
                cwd: spec.cwd.clone(),
                env,
                env_remove: vec!["ASPEN_DETACHED".into(), "ASPEN_SUPERVISOR".into()],
                rule: aspen_core::host::RequestRule::Claude,
                transient: vec!["stream_event".into()],
                registry: h.registry.clone(),
                agent: h.agent.clone(),
                harness: "claude".into(),
            };
            let conn = aspen_core::host::launch(&h.exe, &hs).await?;
            let control = conn.control.clone();
            Self::wire(
                cfg.session_id,
                conn.stdin_tx,
                conn.stdout_rx,
                conn.stderr_rx,
                conn.child_pid,
                Ending::Host(conn.exit_rx, control.clone()),
                Some(control),
                mcp,
                broker,
            )
        } else {
            let proc = process::spawn(&spec)?;
            let pid = proc.child.id();
            Self::wire(
                cfg.session_id,
                proc.stdin_tx,
                proc.stdout_rx,
                proc.stderr_rx,
                pid,
                Ending::Child(Box::new(proc.child)),
                None,
                mcp,
                broker,
            )
        };

        // Handshake. `system/init` will NOT arrive until the first turn
        // (reference §4.1) — nothing here blocks on it.
        let mut init_req = json!({
            "subtype": "initialize",
            "sdkMcpServers": [crate::mcp::SERVER_NAME],
        });
        if let Some(charter) = &cfg.charter {
            init_req["appendSystemPrompt"] = json!(charter);
        }
        let resp = session
            .request(init_req, Duration::from_secs(60))
            .await
            .context("initialize handshake")?;
        if let Some(h) = &session.host {
            // The next node takes the agent back without a new handshake.
            h.memo("claude", json!({ "handshake": resp }));
        }
        *session.handshake.0.lock().unwrap() = Some(resp);

        Ok((session, events_rx))
    }

    /// Take back an agent an agent host kept running (PROPOSALS-2026-12-A
    /// §H-2): no new process and no handshake. Requests the agent is still
    /// waiting on arrive first, through the same router.
    pub fn attach(
        session_id: SessionId,
        conn: aspen_core::host::HostConn,
        mcp: McpServer,
        broker: Arc<dyn crate::broker::PermissionBroker>,
    ) -> (Arc<Self>, mpsc::Receiver<SessionEvent>) {
        let handshake = conn.welcome.pointer("/memo/claude/handshake").cloned();
        let control = conn.control.clone();
        let (session, rx) = Self::wire(
            session_id,
            conn.stdin_tx,
            conn.stdout_rx,
            conn.stderr_rx,
            conn.child_pid,
            Ending::Host(conn.exit_rx, control.clone()),
            Some(control),
            mcp,
            broker,
        );
        *session.handshake.0.lock().unwrap() = handshake;
        (session, rx)
    }

    #[allow(clippy::too_many_arguments)]
    fn wire(
        id: SessionId,
        stdin_tx: mpsc::Sender<String>,
        stdout_rx: mpsc::Receiver<String>,
        stderr_rx: mpsc::Receiver<String>,
        pid: Option<u32>,
        ending: Ending,
        host: Option<aspen_core::host::HostControl>,
        mcp: McpServer,
        broker: Arc<dyn crate::broker::PermissionBroker>,
    ) -> (Arc<Self>, mpsc::Receiver<SessionEvent>) {
        let (events_tx, events_rx) = mpsc::channel::<SessionEvent>(4096);
        let pending: Pending = Arc::new(Mutex::new(HashMap::new()));
        let (kill_tx, kill_rx) = oneshot::channel::<()>();

        let session = Arc::new(Self {
            id,
            stdin_tx,
            pending: pending.clone(),
            kill_tx: Mutex::new(Some(kill_tx)),
            handshake: Arc::new(HandshakeInfo::default()),
            pid,
            host,
        });

        // Process supervisor: waits for the exit or a kill order.
        {
            let events_tx = events_tx.clone();
            let pending = pending.clone();
            tokio::spawn(async move {
                let code = match ending {
                    Ending::Child(mut child) => tokio::select! {
                        status = child.wait() => status.ok().and_then(|s| s.code()),
                        _ = kill_rx => {
                            let _ = child.kill().await;
                            None
                        }
                    },
                    Ending::Host(mut exit_rx, control) => tokio::select! {
                        code = &mut exit_rx => code.ok().flatten(),
                        _ = kill_rx => {
                            control.kill();
                            tokio::time::timeout(Duration::from_secs(10), exit_rx)
                                .await
                                .ok()
                                .and_then(|c| c.ok())
                                .flatten()
                        }
                    },
                };
                // Reject everything in flight — the pre-attached-catch
                // lesson: awaiting callers see the error; nobody hangs.
                let drained: Vec<_> = pending.lock().unwrap().drain().collect();
                for (_, tx) in drained {
                    let _ = tx.send(Err("session process exited".into()));
                }
                let _ = events_tx.send(SessionEvent::Exited { code }).await;
            });
        }

        // Stderr: the debug channel, surfaced not swallowed.
        {
            let events_tx = events_tx.clone();
            let mut stderr_rx = stderr_rx;
            tokio::spawn(async move {
                while let Some(line) = stderr_rx.recv().await {
                    tracing::debug!(target: "claude_stderr", "{line}");
                    let _ = events_tx.send(SessionEvent::Stderr { line }).await;
                }
            });
        }

        // The single choke point: one reader, one router.
        {
            let session = session.clone();
            let mut stdout_rx = stdout_rx;
            let events_tx = events_tx.clone();
            let mcp = Arc::new(mcp);
            tokio::spawn(async move {
                while let Some(line) = stdout_rx.recv().await {
                    let frame: Value = match serde_json::from_str(&line) {
                        Ok(v) => v,
                        // Trust the CLI's stdout guard, but verify: skip,
                        // never crash (reference §2.3).
                        Err(_) => {
                            tracing::warn!(line, "unparseable stdout line skipped");
                            continue;
                        }
                    };
                    session.route_frame(frame, &events_tx, &broker, &mcp).await;
                }
            });
        }
        (session, events_rx)
    }

    /// Send one control request and await its correlated response.
    /// Timeouts are mandatory: a dead child must not leak promises.
    pub async fn request(&self, request: Value, timeout: Duration) -> Result<Value> {
        let request_id = Uuid::new_v4().to_string();
        let (tx, rx) = oneshot::channel();
        self.pending.lock().unwrap().insert(request_id.clone(), tx);
        let frame = json!({
            "type": "control_request",
            "request_id": request_id,
            "request": request,
        });
        // The timeout covers the write too: a child that stopped reading
        // stdin fills the channel, and a bare write would wait forever.
        match tokio::time::timeout(timeout, async {
            self.write(frame).await?;
            Ok::<_, anyhow::Error>(rx.await)
        })
        .await
        {
            Ok(Err(e)) => {
                self.pending.lock().unwrap().remove(&request_id);
                Err(e)
            }
            Ok(Ok(Ok(Ok(v)))) => Ok(v),
            Ok(Ok(Ok(Err(e)))) => Err(anyhow!("control error: {e}")),
            Ok(Ok(Err(_))) => Err(anyhow!("session closed before response")),
            Err(_) => {
                self.pending.lock().unwrap().remove(&request_id);
                Err(anyhow!("control request timed out"))
            }
        }
    }

    async fn write(&self, frame: Value) -> Result<()> {
        let line = serde_json::to_string(&frame)?;
        self.stdin_tx
            .send(line)
            .await
            .map_err(|_| anyhow!("session stdin closed"))
    }

    async fn respond_success(&self, request_id: &str, response: Value) {
        let _ = self
            .write(json!({
                "type": "control_response",
                "response": { "subtype": "success", "request_id": request_id, "response": response },
            }))
            .await;
    }

    async fn respond_error(&self, request_id: &str, error: &str) {
        let _ = self
            .write(json!({
                "type": "control_response",
                "response": { "subtype": "error", "request_id": request_id, "error": error },
            }))
            .await;
    }

    async fn route_frame(
        self: &Arc<Self>,
        frame: Value,
        events_tx: &mpsc::Sender<SessionEvent>,
        broker: &Arc<dyn crate::broker::PermissionBroker>,
        mcp: &Arc<McpServer>,
    ) {
        match frame.get("type").and_then(|t| t.as_str()).unwrap_or("") {
            "control_response" => {
                let resp = frame.get("response").cloned().unwrap_or(Value::Null);
                let rid = resp
                    .get("request_id")
                    .and_then(|r| r.as_str())
                    .unwrap_or("")
                    .to_owned();
                if let Some(tx) = self.pending.lock().unwrap().remove(&rid) {
                    let result = match resp.get("subtype").and_then(|s| s.as_str()) {
                        Some("success") => Ok(resp.get("response").cloned().unwrap_or(Value::Null)),
                        _ => Err(resp
                            .get("error")
                            .and_then(|e| e.as_str())
                            .unwrap_or("unknown control error")
                            .to_owned()),
                    };
                    let _ = tx.send(result);
                }
            }
            "control_request" => {
                self.handle_cli_request(frame, events_tx, broker, mcp).await;
            }
            "control_cancel_request" => {
                // The CLI raced a hook or moved on: close any prompt the
                // broker holds open (reference §3, invariant 5).
                if let Some(rid) = frame.get("request_id").and_then(|r| r.as_str()) {
                    broker.cancel(rid);
                }
            }
            _ => {
                if frame.get("subtype").and_then(|t| t.as_str()) == Some("commands_changed") {
                    self.keep_commands(&frame);
                }
                for ev in normalize(frame) {
                    let _ = events_tx.send(ev).await;
                }
            }
        }
    }

    /// The four subtypes the CLI originates (reference §6). Handle all;
    /// never hang any — an unanswered request wedges the CLI forever.
    async fn handle_cli_request(
        self: &Arc<Self>,
        frame: Value,
        events_tx: &mpsc::Sender<SessionEvent>,
        broker: &Arc<dyn crate::broker::PermissionBroker>,
        mcp: &Arc<McpServer>,
    ) {
        let request_id = frame
            .get("request_id")
            .and_then(|r| r.as_str())
            .unwrap_or("")
            .to_owned();
        let request = frame.get("request").cloned().unwrap_or(Value::Null);
        let subtype = request
            .get("subtype")
            .and_then(|s| s.as_str())
            .unwrap_or("");

        match subtype {
            "can_use_tool" => {
                // A decision can take minutes at a console. NEVER block the
                // reader on it — spawn, decide, respond.
                let session = self.clone();
                let events_tx = events_tx.clone();
                let broker = broker.clone();
                tokio::spawn(async move {
                    let tool_name = request
                        .get("tool_name")
                        .and_then(|t| t.as_str())
                        .unwrap_or("")
                        .to_owned();
                    let input = request.get("input").cloned().unwrap_or(json!({}));
                    let suggestions = request
                        .get("permission_suggestions")
                        .cloned()
                        .unwrap_or(Value::Null);
                    let kind = crate::adapter::classify(&tool_name, &input);
                    let prompt = if kind == aspen_core::ToolKind::Question {
                        PromptKind::Question
                    } else {
                        PromptKind::Permission
                    };
                    let req = crate::broker::PermissionRequest {
                        request_id: request_id.clone(),
                        tool_name,
                        kind,
                        prompt,
                        decisions: crate::adapter::decisions_for(prompt, &suggestions),
                        questions: if prompt == PromptKind::Question {
                            input.get("questions").cloned().unwrap_or(Value::Null)
                        } else {
                            Value::Null
                        },
                        input,
                        suggestions,
                        raw: request,
                    };
                    let tool_name = req.tool_name.clone();
                    let (decision, by) = broker.decide(req).await;
                    let allowed = matches!(decision, crate::broker::BrokerDecision::Allow { .. });
                    let _ = events_tx
                        .send(SessionEvent::PermissionSettled {
                            request_id: request_id.clone(),
                            tool_name,
                            allowed,
                            by_policy: by == crate::broker::DecidedBy::Policy,
                        })
                        .await;
                    match decision {
                        crate::broker::BrokerDecision::Allow {
                            updated_input,
                            updated_permissions,
                            ..
                        } => {
                            // updatedInput is REQUIRED on allow; envelope is
                            // snake_case but this payload is camelCase
                            // (reference §3 invariant 2 — real, not a typo).
                            let mut payload =
                                json!({ "behavior": "allow", "updatedInput": updated_input });
                            if let Some(p) = updated_permissions {
                                payload["updatedPermissions"] = p;
                            }
                            session.respond_success(&request_id, payload).await;
                        }
                        crate::broker::BrokerDecision::Deny { message, .. } => {
                            session
                                .respond_success(
                                    &request_id,
                                    json!({ "behavior": "deny", "message": message }),
                                )
                                .await;
                        }
                    }
                });
            }
            "hook_callback" => {
                // `{}` is a valid HookJSONOutput; broken hooks must not
                // wedge a turn.
                self.respond_success(&request_id, json!({})).await;
            }
            "mcp_message" => {
                // Bus tools touch the store and disk: off the router, off
                // the runtime workers.
                let message = request.get("message").cloned().unwrap_or(Value::Null);
                let session = self.clone();
                let mcp = mcp.clone();
                tokio::spawn(async move {
                    let reply = tokio::task::spawn_blocking(move || mcp.handle(&message))
                        .await
                        .unwrap_or(Value::Null);
                    session
                        .respond_success(&request_id, json!({ "mcp_response": reply }))
                        .await;
                });
            }
            "elicitation" => {
                self.respond_success(&request_id, json!({ "action": "decline" }))
                    .await;
            }
            other => {
                // Unknown subtype: error rather than silence — the CLI's own
                // dispatcher does the same for us.
                self.respond_error(&request_id, &format!("hub: unsupported subtype {other:?}"))
                    .await;
            }
        }
    }

    /// Re-read plugins/skills/commands from disk (reference §12.4). Returns
    /// the refreshed inventory the CLI reports.
    pub async fn reload_plugins(&self) -> Result<Value> {
        let v = self
            .request(
                json!({ "subtype": "reload_plugins" }),
                Duration::from_secs(30),
            )
            .await?;
        self.keep_commands(&v);
        Ok(v)
    }

    /// The commands the runtime has now. The list from the handshake is the
    /// one it started with, and lacks a skill added since.
    fn keep_commands(&self, from: &Value) {
        if let Some(h) = self.handshake.with_commands(from) {
            if let Some(c) = &self.host {
                c.memo("claude", json!({ "handshake": h }));
            }
        }
    }

    /// Rich context breakdown (reference §9): percentage, per-category
    /// tokens, a pre-computed visual grid. Poll at turn end, never mid-turn.
    pub async fn get_context_usage(&self) -> Result<Value> {
        self.request(
            json!({ "subtype": "get_context_usage" }),
            Duration::from_secs(30),
        )
        .await
    }

    /// Switch model; takes effect next turn (say so in the UI). Pass None
    /// or "default" to reset.
    pub async fn set_model(&self, model: Option<&str>) -> Result<Value> {
        self.request(
            json!({ "subtype": "set_model", "model": model }),
            Duration::from_secs(30),
        )
        .await
    }

    /// Live-switch the session-wide permission posture (reference §7.1).
    pub async fn set_permission_mode(&self, mode: &str) -> Result<Value> {
        self.request(
            json!({ "subtype": "set_permission_mode", "mode": mode }),
            Duration::from_secs(30),
        )
        .await
    }

    /// End-of-session ladder: `end_session`, a moment to exit on its own,
    /// then kill. (Reference §4.3 also has a stdin-EOF step; the writer's
    /// sender has other holders, so it is not taken here — the doc and log
    /// claimed it was; the 2026-10 quality pass.) Transcripts persist in
    /// all cases.
    pub async fn shutdown_ladder(&self) {
        let end = self
            .request(json!({ "subtype": "end_session" }), Duration::from_secs(5))
            .await;
        if end.is_err() {
            tracing::debug!("end_session unavailable or timed out; the kill follows");
        }
        // Give the CLI a moment to drain and exit on its own…
        tokio::time::sleep(Duration::from_millis(1500)).await;
        // …then order the kill (no-op if it already exited).
        if let Some(tx) = self.kill_tx.lock().unwrap().take() {
            let _ = tx.send(());
        }
    }
}

use aspen_core::permission::PolicyBroker;

#[async_trait]
impl SessionHandle for ClaudeSession {
    fn id(&self) -> SessionId {
        self.id
    }

    fn harness(&self) -> Harness {
        Harness::Claude
    }

    fn capabilities(&self) -> AdapterCapabilities {
        crate::adapter::capabilities()
    }

    fn runtime_info(&self) -> RuntimeInfo {
        let hs = self.handshake.get().unwrap_or(Value::Null);
        RuntimeInfo {
            model: None,
            mode: None,
            models: hs
                .get("models")
                .and_then(|m| m.as_array())
                .cloned()
                .unwrap_or_default(),
            commands: hs
                .get("commands")
                .and_then(|m| m.as_array())
                .cloned()
                .unwrap_or_default(),
            skills: Vec::new(),
            context_window: None,
            raw: hs,
        }
    }

    async fn set_model(&self, model: Option<&str>) -> Result<()> {
        ClaudeSession::set_model(self, model).await.map(|_| ())
    }

    async fn set_mode(&self, mode: &str) -> Result<()> {
        self.set_permission_mode(mode).await.map(|_| ())
    }

    async fn context_usage(&self) -> Result<Value> {
        self.get_context_usage().await
    }

    fn pid(&self) -> Option<u32> {
        self.pid
    }

    fn hosted(&self) -> bool {
        self.host.is_some()
    }

    async fn set_effort(&self, effort: Option<&str>) -> Result<()> {
        // Claude's own `/effort` command: local to the CLI, no model turn.
        self.send_user(format!("/effort {}", effort.unwrap_or("auto")))
            .await
            .map(|_| ())
    }

    fn detach(&self) {
        if let Some(h) = &self.host {
            h.detach();
        }
    }

    fn host_memo(&self, key: &str, value: Value) {
        if let Some(h) = &self.host {
            h.memo(key, value);
        }
    }

    async fn mcp_servers(&self) -> Result<Vec<aspen_core::McpServerState>> {
        let v = self
            .request(json!({ "subtype": "mcp_status" }), Duration::from_secs(30))
            .await?;
        Ok(v.get("mcpServers")
            .and_then(|a| a.as_array())
            .map(|a| a.iter().map(crate::adapter::mcp_state_from).collect())
            .unwrap_or_default())
    }

    async fn mcp_reconnect(&self, name: &str) -> Result<()> {
        // A failed reconnect answers with a control error carrying the
        // reason ("Connection closed"): that text is the diagnosis.
        self.request(
            json!({ "subtype": "mcp_reconnect", "serverName": name }),
            Duration::from_secs(60),
        )
        .await
        .map(|_| ())
        .map_err(|e| anyhow!("{}", e.to_string().trim_start_matches("control error: ")))
    }

    async fn mcp_toggle(&self, name: &str, enabled: bool) -> Result<()> {
        self.request(
            json!({ "subtype": "mcp_toggle", "serverName": name, "enabled": enabled }),
            Duration::from_secs(30),
        )
        .await
        .map(|_| ())
    }

    async fn mcp_authenticate(&self, name: &str) -> Result<aspen_core::McpAuth> {
        let v = self
            .request(
                json!({ "subtype": "mcp_authenticate", "serverName": name }),
                Duration::from_secs(60),
            )
            .await?;
        Ok(aspen_core::McpAuth {
            url: v.get("authUrl").and_then(|u| u.as_str()).map(str::to_owned),
            requires_user: v
                .get("requiresUserAction")
                .and_then(|b| b.as_bool())
                .unwrap_or(true),
        })
    }

    async fn mcp_add(&self, name: &str, config: Value) -> Result<()> {
        let v = self
            .request(
                json!({ "subtype": "mcp_set_servers", "servers": { name: config } }),
                Duration::from_secs(60),
            )
            .await?;
        if let Some(errs) = v
            .get("errors")
            .and_then(|e| e.as_object())
            .filter(|e| !e.is_empty())
        {
            let text: Vec<String> = errs
                .iter()
                .map(|(k, v)| format!("{k}: {}", v.as_str().unwrap_or(&v.to_string())))
                .collect();
            anyhow::bail!("{}", text.join("; "));
        }
        Ok(())
    }

    async fn reload(&self) -> Result<Value> {
        self.reload_plugins().await
    }

    async fn send_user(&self, text: String) -> Result<String> {
        // Generate the uuid BEFORE sending (the replay ack can race any
        // post-send bookkeeping). Callers correlate on UserReplay events.
        let uuid = Uuid::new_v4().to_string();
        self.write(json!({
            "type": "user",
            "message": { "role": "user", "content": text },
            "parent_tool_use_id": null,
            "uuid": uuid,
        }))
        .await?;
        Ok(uuid)
    }

    async fn send_user_content(&self, content: Value) -> Result<String> {
        let uuid = Uuid::new_v4().to_string();
        self.write(json!({
            "type": "user",
            "message": { "role": "user", "content": content },
            "parent_tool_use_id": null,
            "uuid": uuid,
        }))
        .await?;
        Ok(uuid)
    }

    async fn interrupt(&self) -> Result<()> {
        self.request(json!({ "subtype": "interrupt" }), Duration::from_secs(30))
            .await
            .map(|_| ())
    }

    async fn shutdown(&self) -> Result<()> {
        self.shutdown_ladder().await;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reload_brings_the_commands_up_to_date() {
        let h = HandshakeInfo::default();
        let two = json!({ "commands": [{ "name": "a" }, { "name": "b" }], "plugins": [] });
        assert!(h.with_commands(&two).is_none(), "no handshake yet");
        *h.0.lock().unwrap() = Some(json!({ "commands": [{ "name": "a" }], "models": [1] }));
        assert!(h.with_commands(&json!({ "plugins": [] })).is_none());
        let now = h.with_commands(&two).expect("changed");
        assert_eq!(now["commands"], two["commands"]);
        assert_eq!(now["models"], json!([1]), "the rest stays");
        assert_eq!(h.get(), Some(now));
        assert!(h.with_commands(&two).is_none(), "the same list again");
    }
}
