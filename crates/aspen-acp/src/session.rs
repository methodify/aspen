//! One ACP session (PROPOSALS-2026-12-S §S1–S2): the handshake, the turn
//! (a pending `session/prompt`), permissions and questions through the
//! broker, steering by a second prompt, cancel, config options, and the
//! journal.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Result};
use async_trait::async_trait;
use serde_json::{json, Value};
use tokio::sync::mpsc;

use aspen_core::jsonrpc::{Inbound, Launch, RpcClient, RpcError};
use aspen_core::{
    BrokerDecision, DecidedBy, DecisionOption, DecisionScope, Harness, HarnessCapabilities,
    PermissionBroker, PermissionRequest, PromptKind, RuntimeInfo, SessionEvent, SessionHandle,
    SessionId, ToolKind,
};

use crate::caps::{version_at_least, AgentInit};
use crate::flavor::{aspen_tool, Flavor};
use crate::journal::Journal;
use crate::normalize::{kind_of, name_of, usage_of, Norm};

const HANDSHAKE: Duration = Duration::from_secs(60);
const CONTROL: Duration = Duration::from_secs(20);

/// The `aspen mcp` bridge the agent starts for the bus tools.
#[derive(Debug, Clone)]
pub struct Bridge {
    pub node_api: String,
    pub token: Option<String>,
    pub aspen_bin: String,
}

#[derive(Clone)]
pub struct AcpConfig {
    pub repo: PathBuf,
    pub aspen_id: SessionId,
    /// An ACP session id to continue.
    pub resume: Option<String>,
    /// With `resume`: a copy of it instead.
    pub fork: bool,
    pub model: Option<String>,
    pub mode: Option<String>,
    pub charter: Option<String>,
    pub effort: Option<String>,
    pub env: Vec<(String, String)>,
    pub extra_args: Vec<String>,
    pub bin: String,
    pub agent: String,
    pub bridge: Option<Bridge>,
    pub host: Option<aspen_core::host::HostLaunch>,
    /// The journal folder.
    pub journal_root: PathBuf,
}

pub struct AcpSession {
    flavor: Arc<dyn Flavor>,
    rpc: Arc<RpcClient>,
    sid: String,
    aspen_id: SessionId,
    init: AgentInit,
    journal: Arc<Journal>,
    norm: Mutex<Norm>,
    events: mpsc::Sender<SessionEvent>,
    runtime: Mutex<RuntimeInfo>,
    open_prompts: Mutex<HashSet<u64>>,
    turn_t0: Mutex<Option<Instant>>,
    last_text: Mutex<Option<String>>,
    /// Prompts sent but not yet acked to the node: ACP doesn't echo a
    /// prompt, so the ack goes out with agy's next message (§S2).
    unacked: Mutex<Vec<String>>,
    broker: Arc<dyn PermissionBroker>,
    /// Requests from the agent still waiting on an answer: our key → its id.
    open_requests: Mutex<HashMap<String, Value>>,
    /// Images ride prompts only when advertised.
    image: bool,
    /// The session's own Arc, weakly: prompts spawn tasks that need it, and
    /// the handle methods take `&self`.
    me: std::sync::OnceLock<std::sync::Weak<AcpSession>>,
}

/// The MCP servers a session gets: `aspen mcp` for the bus tools.
fn mcp_servers(cfg: &AcpConfig) -> Value {
    match &cfg.bridge {
        Some(b) => {
            let mut env = vec![
                json!({ "name": "ASPEN_NODE_API", "value": b.node_api }),
                json!({ "name": "ASPEN_AGENT", "value": cfg.agent }),
            ];
            if let Some(t) = &b.token {
                // agy 1.5.26+ keeps client MCP environments out of its saved
                // conversations (the version floor is above it).
                env.push(json!({ "name": "ASPEN_NODE_TOKEN", "value": t }));
            }
            json!([{ "name": "aspen", "command": b.aspen_bin, "args": ["mcp"], "env": env }])
        }
        None => json!([]),
    }
}

/// The capabilities an ACP session has, from what the agent advertised.
pub fn capabilities(init: &AgentInit) -> HarnessCapabilities {
    HarnessCapabilities {
        streaming: true,
        interrupt: true,
        // agy applies a second prompt at the next reply boundary (1.5.0+).
        mid_turn_inject: true,
        permission_callback: true,
        in_process_mcp: false,
        resume: init.resume || init.load,
        fork: init.fork,
        set_model: true,
        set_mode: true,
        context_usage: true,
        question_prompts: true,
        always_allow: true,
        transcript_on_disk: true,
        slash_commands: true,
        ..Default::default()
    }
}

fn stop_subtype(reason: &str) -> String {
    match reason {
        "end_turn" => "success".into(),
        "cancelled" => "interrupted".into(),
        other => other.into(),
    }
}

impl AcpSession {
    pub async fn start(
        flavor: Arc<dyn Flavor>,
        cfg: AcpConfig,
        broker: Arc<dyn PermissionBroker>,
    ) -> Result<(Arc<Self>, mpsc::Receiver<SessionEvent>)> {
        let cwd = cfg.repo.canonicalize().unwrap_or_else(|_| cfg.repo.clone());
        let cwd_str = cwd.to_string_lossy().into_owned();
        let mut env = flavor.env();
        env.extend(cfg.env.iter().cloned());
        let mut args = flavor.args();
        args.extend(cfg.extra_args.iter().cloned());
        let launch = Launch {
            program: cfg.bin.clone(),
            args,
            cwd: cwd.clone(),
            env,
            env_remove: flavor.env_remove(),
            harness: flavor.harness().as_str().into(),
        };
        let (rpc, mut inbound) = match &cfg.host {
            Some(h) => RpcClient::spawn_hosted(&launch, h).await?,
            None => RpcClient::spawn(&launch)?,
        };
        let fail = |rpc: &Arc<RpcClient>, e: anyhow::Error| {
            rpc.kill();
            e
        };

        // Handshake: protocol v1 and the version floor.
        let init_raw = rpc
            .call(
                "initialize",
                json!({
                    "protocolVersion": 1,
                    "clientCapabilities": {
                        "fs": { "readTextFile": false, "writeTextFile": false },
                        "terminal": false,
                        "elicitation": { "form": {}, "url": {} },
                    },
                    "clientInfo": { "name": "aspen", "version": env!("CARGO_PKG_VERSION") },
                }),
                HANDSHAKE,
            )
            .await
            .map_err(|e| fail(&rpc, e))?;
        let init = AgentInit::parse(&init_raw);
        if init.protocol_version != 1 {
            rpc.kill();
            bail!(
                "{} answered with ACP protocol version {}; Aspen speaks version 1",
                flavor.binary(),
                init.protocol_version
            );
        }
        if let Some(v) = &init.version {
            if !version_at_least(v, flavor.min_version()) {
                rpc.kill();
                bail!(
                    "{} {} or later is required; this node has {v}. Run `{} update`.",
                    flavor.binary(),
                    flavor.min_version(),
                    flavor.binary()
                );
            }
        }

        let mcp = mcp_servers(&cfg);
        let meta = flavor.session_meta(&init, cfg.charter.as_deref(), &["aspen"]);
        let with_meta = |mut p: Value| {
            if !meta.is_null() {
                p["_meta"] = meta.clone();
            }
            p
        };
        let root = cfg.journal_root.clone();
        let ours = |sid: &str| crate::journal::path_for(&root, sid).is_file();

        // The session: new, a copy, continued, or picked up (adopted).
        let (sid, setup, journal, adopted) = match (&cfg.resume, cfg.fork) {
            (None, _) => {
                let r = rpc
                    .call(
                        "session/new",
                        with_meta(json!({ "cwd": cwd_str, "mcpServers": mcp })),
                        HANDSHAKE,
                    )
                    .await
                    .map_err(|e| fail(&rpc, e))?;
                let sid = r["sessionId"]
                    .as_str()
                    .ok_or_else(|| anyhow!("session/new gave no sessionId"))?
                    .to_owned();
                let j = Journal::open(
                    &root,
                    &sid,
                    json!({ "session": sid, "cwd": cwd_str, "harness": flavor.harness().as_str(), "agent": cfg.agent }),
                )?;
                (sid, r, j, false)
            }
            (Some(parent), true) => {
                if !init.fork {
                    rpc.kill();
                    bail!("this {} doesn't fork sessions", flavor.binary());
                }
                let r = rpc
                    .call(
                        "session/fork",
                        with_meta(
                            json!({ "sessionId": parent, "cwd": cwd_str, "mcpServers": mcp }),
                        ),
                        HANDSHAKE,
                    )
                    .await
                    .map_err(|e| fail(&rpc, e))?;
                let sid = r["sessionId"]
                    .as_str()
                    .ok_or_else(|| anyhow!("session/fork gave no sessionId"))?
                    .to_owned();
                let j = Journal::open(
                    &root,
                    &sid,
                    json!({ "session": sid, "cwd": cwd_str, "harness": flavor.harness().as_str(), "agent": cfg.agent, "forked_from": parent }),
                )?;
                // The copy's history starts with the parent's.
                if let Ok(lines) = crate::journal::read(&crate::journal::path_for(&root, parent)) {
                    for l in lines.iter().skip(1) {
                        match l["dir"].as_str() {
                            Some("in") => j.inbound(&l["msg"]),
                            Some("out") => j.outbound(&l["msg"]),
                            _ => {}
                        }
                    }
                    // Marks and answers keep their shape.
                }
                (sid, r, j, false)
            }
            (Some(sid), false) if ours(sid) && init.resume => {
                let r = rpc
                    .call(
                        "session/resume",
                        with_meta(json!({ "sessionId": sid, "cwd": cwd_str, "mcpServers": mcp })),
                        HANDSHAKE,
                    )
                    .await
                    .map_err(|e| fail(&rpc, e))?;
                let j = Journal::open(&root, sid, json!({ "session": sid, "cwd": cwd_str }))?;
                (sid.clone(), r, j, false)
            }
            (Some(sid), false) if init.load => {
                // Not resumable here, or started outside Aspen: load it. The
                // replay arrives before the answer; it is recorded (for a
                // session Aspen didn't start) and never shown as live.
                let fresh = !ours(sid);
                let r = rpc
                    .call(
                        "session/load",
                        with_meta(json!({ "sessionId": sid, "cwd": cwd_str, "mcpServers": mcp })),
                        HANDSHAKE,
                    )
                    .await
                    .map_err(|e| fail(&rpc, e))?;
                let j = Journal::open(
                    &root,
                    sid,
                    json!({ "session": sid, "cwd": cwd_str, "harness": flavor.harness().as_str(), "agent": cfg.agent, "adopted": fresh }),
                )?;
                while let Ok(m) = inbound.try_recv() {
                    if let (true, Inbound::Notification { method, params }) = (fresh, &m) {
                        j.inbound(&json!({ "jsonrpc": "2.0", "method": method, "params": params }));
                    }
                }
                (sid.clone(), r, j, fresh)
            }
            (Some(_), false) => {
                rpc.kill();
                bail!(
                    "this {} can neither resume nor load a session",
                    flavor.binary()
                );
            }
        };
        let journal = Arc::new(journal);
        journal.mark(
            "setup",
            json!({ "init": init_raw, "setup": setup, "adopted": adopted }),
        );

        let mut norm = Norm::new(&format!("{}-", &sid[..sid.len().min(8)]));
        norm.config = setup.get("configOptions").cloned().unwrap_or(Value::Null);
        norm.read_config();
        let (events_tx, events_rx) = mpsc::channel::<SessionEvent>(4096);
        let session = Arc::new(AcpSession {
            image: init.image,
            flavor: flavor.clone(),
            rpc: rpc.clone(),
            sid: sid.clone(),
            aspen_id: cfg.aspen_id,
            init,
            journal,
            norm: Mutex::new(norm),
            events: events_tx.clone(),
            runtime: Mutex::new(RuntimeInfo::default()),
            open_prompts: Mutex::new(HashSet::new()),
            turn_t0: Mutex::new(None),
            last_text: Mutex::new(None),
            unacked: Mutex::new(Vec::new()),
            broker,
            open_requests: Mutex::new(HashMap::new()),
            me: std::sync::OnceLock::new(),
        });
        let _ = session.me.set(Arc::downgrade(&session));

        // The operator's choices: mode, model, effort.
        if let Some(m) = &cfg.mode {
            let _ = session.set_option("mode", m).await;
        }
        if let Some(m) = cfg.model.as_deref().filter(|m| !m.is_empty()) {
            if let Err(e) = session.set_option("model", m).await {
                tracing::warn!(model = m, error = %e, "agy did not take the model");
            }
        }
        if let Some(e) = cfg.effort.as_deref().and_then(|e| flavor.effort_value(e)) {
            let _ = session.set_option("thought_level", &e).await;
        }
        session.refresh_runtime(&setup);

        let rt = session.runtime.lock().unwrap().clone();
        let _ = events_tx
            .send(SessionEvent::RuntimeInit {
                session_id: sid.clone(),
                model: rt.model.clone(),
                raw: json!({
                    "session_id": sid, "model": rt.model, "mode": rt.mode, "harness": flavor.harness().as_str(),
                    "models": rt.models, "agent": session.init.name, "version": session.init.version,
                }),
            })
            .await;
        if let Some(h) = &rpc.host {
            let config = session.norm.lock().unwrap().config.clone();
            h.memo(
                "acp",
                json!({ "session": sid, "cwd": cwd_str, "init": session.init.raw, "mode": rt.mode, "model": rt.model, "config": config }),
            );
        }

        let reader = session.clone();
        tokio::spawn(async move {
            while let Some(m) = inbound.recv().await {
                if !reader.on_inbound(m).await {
                    break;
                }
            }
        });
        Ok((session, events_rx))
    }

    /// Take back a session an agent host kept running (§S3): no handshake;
    /// the session comes from the host's note, and prompts the last node
    /// left open are awaited again, so their answers still end the turn.
    pub fn attach(
        flavor: Arc<dyn Flavor>,
        aspen_id: SessionId,
        conn: aspen_core::host::HostConn,
        broker: Arc<dyn PermissionBroker>,
        journal_root: PathBuf,
    ) -> Result<(Arc<Self>, mpsc::Receiver<SessionEvent>)> {
        let memo = conn
            .welcome
            .pointer("/memo/acp")
            .cloned()
            .unwrap_or_default();
        let sid = memo
            .get("session")
            .and_then(|s| s.as_str())
            .ok_or_else(|| anyhow!("the agent host has no ACP session on record"))?
            .to_owned();
        let open: Vec<u64> = conn
            .welcome
            .pointer("/memo/acp_prompts")
            .and_then(|p| p.as_array())
            .map(|a| a.iter().filter_map(|x| x.as_u64()).collect())
            .unwrap_or_default();
        let init = AgentInit::parse(memo.get("init").unwrap_or(&Value::Null));
        let journal = Arc::new(Journal::open(
            &journal_root,
            &sid,
            json!({ "session": sid, "cwd": memo["cwd"] }),
        )?);
        journal.mark("attached", json!({ "open_prompts": open }));
        let (rpc, mut inbound) = RpcClient::from_host(conn, flavor.harness().as_str());
        let mut norm = Norm::new(&format!("{}-", &sid[..sid.len().min(8)]));
        norm.config = memo.get("config").cloned().unwrap_or(Value::Null);
        norm.read_config();
        let (events_tx, events_rx) = mpsc::channel::<SessionEvent>(4096);
        let session = Arc::new(AcpSession {
            image: init.image,
            flavor,
            rpc,
            sid,
            aspen_id,
            init,
            journal,
            norm: Mutex::new(norm),
            events: events_tx,
            runtime: Mutex::new(RuntimeInfo::default()),
            open_prompts: Mutex::new(open.iter().copied().collect()),
            turn_t0: Mutex::new(if open.is_empty() {
                None
            } else {
                Some(Instant::now())
            }),
            last_text: Mutex::new(None),
            unacked: Mutex::new(Vec::new()),
            broker,
            open_requests: Mutex::new(HashMap::new()),
            me: std::sync::OnceLock::new(),
        });
        let _ = session.me.set(Arc::downgrade(&session));
        session.refresh_runtime(&Value::Null);
        for id in open {
            let rx = session.rpc.expect(id);
            session.watch_prompt(id, rx);
        }
        let reader = session.clone();
        tokio::spawn(async move {
            while let Some(m) = inbound.recv().await {
                if !reader.on_inbound(m).await {
                    break;
                }
            }
        });
        Ok((session, events_rx))
    }

    pub fn acp_session_id(&self) -> &str {
        &self.sid
    }

    async fn send(&self, e: SessionEvent) {
        if let SessionEvent::AssistantMessage { raw, .. } = &e {
            let text: String = raw["content"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|b| (b["type"] == "text").then(|| b["text"].as_str()).flatten())
                .collect();
            if !text.is_empty() {
                *self.last_text.lock().unwrap() = Some(text);
            }
        }
        let _ = self.events.send(e).await;
    }

    /// Model, mode, models and commands from the config options.
    fn refresh_runtime(&self, setup: &Value) {
        let n = self.norm.lock().unwrap();
        let mut rt = self.runtime.lock().unwrap();
        rt.model = n.model.clone();
        rt.mode = n.mode.clone();
        rt.models = n
            .config
            .as_array()
            .into_iter()
            .flatten()
            .find(|o| o["category"] == "model")
            .and_then(|o| o["options"].as_array().cloned())
            .unwrap_or_default();
        rt.commands = n.commands.clone();
        if !setup.is_null() {
            rt.raw = setup.clone();
        }
    }

    async fn set_option(&self, id: &str, value: &str) -> Result<()> {
        let params = json!({ "sessionId": self.sid, "configId": id, "value": value });
        self.journal
            .outbound(&json!({ "method": "session/set_config_option", "params": params }));
        let r = self
            .rpc
            .call("session/set_config_option", params, CONTROL)
            .await?;
        if let Some(opts) = r.get("configOptions") {
            let mut n = self.norm.lock().unwrap();
            n.config = opts.clone();
            n.read_config();
        }
        self.refresh_runtime(&Value::Null);
        Ok(())
    }

    /// One message from the agent. False once it has exited.
    /// After a turn: has the model's usage limit run out? (§S5) One
    /// answer from `agy usage` serves every agy agent for two minutes.
    fn check_usage(self: &Arc<Self>) {
        if self.flavor.harness() != aspen_core::Harness::Agy {
            return;
        }
        let me = self.clone();
        tokio::spawn(async move {
            let Some(name) = me.norm.lock().unwrap().model_name() else {
                return;
            };
            let Some(v) = crate::usage::current().await else {
                return;
            };
            if let Some((limit, resets_at)) =
                crate::usage::exhausted(&crate::usage::buckets(&v), &name)
            {
                me.send(SessionEvent::UsageLimit {
                    limit,
                    blocked: true,
                    resets_at,
                })
                .await;
            }
        });
    }

    /// Ack the prompts agy has taken: the console's "sending…" and the bus
    /// trail's ingestion mark. Called on agy's next message, which comes
    /// after the node has recorded the input.
    async fn ack_prompts(&self) {
        let uuids = std::mem::take(&mut *self.unacked.lock().unwrap());
        for uuid in uuids {
            self.send(SessionEvent::UserReplay { uuid }).await;
        }
    }

    async fn on_inbound(self: &Arc<Self>, m: Inbound) -> bool {
        self.ack_prompts().await;
        match m {
            Inbound::Notification { method, params } => {
                self.journal
                    .inbound(&json!({ "jsonrpc": "2.0", "method": method, "params": params }));
                match method.as_str() {
                    "session/update" => {
                        let u = params.get("update").cloned().unwrap_or(Value::Null);
                        let refresh = matches!(
                            u["sessionUpdate"].as_str(),
                            Some(
                                "config_option_update"
                                    | "current_mode_update"
                                    | "available_commands_update"
                            )
                        );
                        let evs = self.norm.lock().unwrap().update(&u, self.flavor.as_ref());
                        if refresh {
                            self.refresh_runtime(&Value::Null);
                        }
                        for e in evs {
                            self.send(e).await;
                        }
                    }
                    // The agent gave up on one of its own requests.
                    "$/cancel_request" => {
                        if let Some(id) = params.get("requestId").or_else(|| params.get("id")) {
                            let key = id_key(id);
                            if self.open_requests.lock().unwrap().remove(&key).is_some() {
                                self.broker.cancel(&key);
                            }
                        }
                    }
                    _ => {
                        self.send(SessionEvent::Raw {
                            raw: json!({ "method": method, "params": params }),
                        })
                        .await
                    }
                }
            }
            Inbound::Request { id, method, params } => {
                self.journal.inbound(
                    &json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }),
                );
                let me = self.clone();
                tokio::spawn(async move { me.on_request(id, method, params).await });
            }
            Inbound::Stderr(line) => self.send(SessionEvent::Stderr { line }).await,
            Inbound::Exited(code) => {
                let open = !self.open_prompts.lock().unwrap().is_empty();
                if open {
                    self.open_prompts.lock().unwrap().clear();
                    self.end_turn(
                        "error",
                        Some(format!("{} exited during the turn", self.flavor.binary())),
                        Value::Null,
                        json!({}),
                    )
                    .await;
                }
                self.send(SessionEvent::Exited { code }).await;
                return false;
            }
        }
        true
    }

    async fn answer(&self, id: Value, result: Value) {
        self.journal
            .outbound(&json!({ "jsonrpc": "2.0", "id": id, "result": result }));
        let _ = self.rpc.respond(id, result).await;
    }

    async fn on_request(self: Arc<Self>, id: Value, method: String, params: Value) {
        let key = id_key(&id);
        match method.as_str() {
            "session/request_permission" => {
                self.open_requests
                    .lock()
                    .unwrap()
                    .insert(key.clone(), id.clone());
                let result = self.permission(&key, &params).await;
                if self.open_requests.lock().unwrap().remove(&key).is_some() {
                    self.answer(id, result).await;
                }
            }
            "elicitation/create" => {
                self.open_requests
                    .lock()
                    .unwrap()
                    .insert(key.clone(), id.clone());
                let result = self.elicitation(&key, &params).await;
                if self.open_requests.lock().unwrap().remove(&key).is_some() {
                    self.answer(id, result).await;
                }
            }
            other => {
                // fs and terminal are advertised off; anything else is new.
                self.journal.outbound(
                    &json!({ "id": id, "error": { "code": -32601, "message": "not supported" } }),
                );
                let _ = self
                    .rpc
                    .respond_error_code(id, -32601, &format!("aspen does not handle {other}"))
                    .await;
            }
        }
    }

    async fn settled(&self, key: &str, tool: &str, decision: &BrokerDecision, by: DecidedBy) {
        self.send(SessionEvent::PermissionSettled {
            request_id: key.to_owned(),
            tool_name: tool.to_owned(),
            allowed: matches!(decision, BrokerDecision::Allow { .. }),
            by_policy: by == DecidedBy::Policy,
        })
        .await;
    }

    /// `session/request_permission` → the broker → the option chosen.
    async fn permission(&self, key: &str, params: &Value) -> Value {
        let call = params.get("toolCall").cloned().unwrap_or(Value::Null);
        let options: Vec<Value> = params["options"].as_array().cloned().unwrap_or_default();
        let opt_of = |kind_prefix: &str| {
            options
                .iter()
                .find(|o| {
                    o["kind"]
                        .as_str()
                        .is_some_and(|k| k == format!("{kind_prefix}_once"))
                })
                .or_else(|| {
                    options.iter().find(|o| {
                        o["kind"]
                            .as_str()
                            .is_some_and(|k| k.starts_with(kind_prefix))
                    })
                })
                .and_then(|o| o["optionId"].as_str())
                .map(str::to_owned)
        };
        let selected = |id: Option<String>| match id {
            Some(o) => json!({ "outcome": { "outcome": "selected", "optionId": o } }),
            None => json!({ "outcome": { "outcome": "cancelled" } }),
        };
        let name = name_of(&call);

        // A question in a permission's clothes: its options are answers.
        if self.flavor.is_question(params) {
            let labels: Vec<Value> = options
                .iter()
                .map(|o| json!({ "label": o["name"] }))
                .collect();
            let question = call["title"]
                .as_str()
                .unwrap_or("The agent has a question.")
                .to_owned();
            let questions = json!([{ "question": question, "header": "", "multiSelect": false, "options": labels }]);
            let req = PermissionRequest {
                request_id: key.to_owned(),
                tool_name: name.clone(),
                kind: ToolKind::Question,
                prompt: PromptKind::Question,
                input: json!({ "questions": questions }),
                suggestions: Value::Null,
                decisions: vec![answer_option()],
                questions: questions.clone(),
                raw: params.clone(),
            };
            let (d, by) = self.broker.decide(req).await;
            self.settled(key, &name, &d, by).await;
            let chosen = match &d {
                BrokerDecision::Allow { updated_input, .. } => {
                    let a = first_answer(updated_input, &question);
                    options
                        .iter()
                        .find(|o| a.as_deref().is_some_and(|a| o["name"].as_str() == Some(a)))
                        .and_then(|o| o["optionId"].as_str())
                        .map(str::to_owned)
                }
                BrokerDecision::Deny { .. } => None,
            };
            return selected(chosen);
        }

        // Aspen's own bus tools always go through.
        if aspen_tool(&call).is_some() {
            let d = BrokerDecision::Allow {
                updated_input: Value::Null,
                updated_permissions: None,
                decision_id: None,
            };
            self.settled(key, &name, &d, DecidedBy::Policy).await;
            return selected(opt_of("allow"));
        }

        let decisions: Vec<DecisionOption> = options
            .iter()
            .map(|o| {
                let kind = o["kind"].as_str().unwrap_or("");
                DecisionOption {
                    id: o["optionId"].as_str().unwrap_or("").to_owned(),
                    label: o["name"].as_str().unwrap_or(kind).to_owned(),
                    allow: kind.starts_with("allow"),
                    scope: if kind.ends_with("always") {
                        DecisionScope::Always
                    } else {
                        DecisionScope::Once
                    },
                    payload: None,
                }
            })
            .collect();
        let req = PermissionRequest {
            request_id: key.to_owned(),
            tool_name: name.clone(),
            kind: kind_of(&call, self.flavor.as_ref()),
            prompt: PromptKind::Permission,
            input: call.get("rawInput").cloned().unwrap_or_else(|| json!({})),
            suggestions: Value::Null,
            decisions,
            questions: Value::Null,
            raw: params.clone(),
        };
        let (d, by) = self.broker.decide(req).await;
        self.settled(key, &name, &d, by).await;
        let known = |id: &Option<String>| {
            id.clone().filter(|i| {
                options
                    .iter()
                    .any(|o| o["optionId"].as_str() == Some(i.as_str()))
            })
        };
        selected(match &d {
            BrokerDecision::Allow { decision_id, .. } => {
                known(decision_id).or_else(|| opt_of("allow"))
            }
            // ACP has no field for a deny's reason (the gate card says so).
            BrokerDecision::Deny { decision_id, .. } => {
                known(decision_id).or_else(|| opt_of("reject"))
            }
        })
    }

    /// `elicitation/create`: a form (agy's questions) or a URL to open.
    async fn elicitation(&self, key: &str, params: &Value) -> Value {
        let message = params["message"]
            .as_str()
            .unwrap_or("The agent has a question.")
            .to_owned();
        if params["mode"] == "url" {
            let req = PermissionRequest {
                request_id: key.to_owned(),
                tool_name: "elicitation".into(),
                kind: ToolKind::Other,
                prompt: PromptKind::Elicitation,
                input: json!({ "message": message, "url": params["url"] }),
                suggestions: Value::Null,
                decisions: vec![
                    DecisionOption {
                        id: "accept".into(),
                        label: "done".into(),
                        allow: true,
                        scope: DecisionScope::Once,
                        payload: None,
                    },
                    DecisionOption {
                        id: "decline".into(),
                        label: "decline".into(),
                        allow: false,
                        scope: DecisionScope::Once,
                        payload: None,
                    },
                ],
                questions: Value::Null,
                raw: params.clone(),
            };
            let (d, by) = self.broker.decide(req).await;
            self.settled(key, "elicitation", &d, by).await;
            return match d {
                BrokerDecision::Allow { .. } => json!({ "action": "accept" }),
                BrokerDecision::Deny { .. } => json!({ "action": "decline" }),
            };
        }
        let props = params
            .pointer("/requestedSchema/properties")
            .and_then(|p| p.as_object())
            .cloned()
            .unwrap_or_default();
        let mut questions = Vec::new();
        for (k, p) in &props {
            if k.ends_with("_other") {
                continue;
            }
            let opts = p
                .get("oneOf")
                .or_else(|| p.pointer("/items/anyOf"))
                .and_then(|o| o.as_array())
                .cloned()
                .unwrap_or_default();
            questions.push(json!({
                "id": k,
                "question": p["title"].as_str().unwrap_or(&message),
                "header": "",
                "multiSelect": p["type"] == "array",
                "options": opts.iter().map(|o| json!({ "label": o["title"] })).collect::<Vec<_>>(),
            }));
        }
        let req = PermissionRequest {
            request_id: key.to_owned(),
            tool_name: "ask_question".into(),
            kind: ToolKind::Question,
            prompt: PromptKind::Question,
            input: json!({ "questions": questions }),
            suggestions: Value::Null,
            decisions: vec![answer_option()],
            questions: json!(questions),
            raw: params.clone(),
        };
        let (d, by) = self.broker.decide(req).await;
        self.settled(key, "ask_question", &d, by).await;
        let BrokerDecision::Allow { updated_input, .. } = d else {
            return json!({ "action": "decline" });
        };
        let mut content = serde_json::Map::new();
        for (k, p) in &props {
            if k.ends_with("_other") {
                continue;
            }
            let qtext = p["title"].as_str().unwrap_or(&message);
            let Some(ans) =
                first_answer(&updated_input, qtext).or_else(|| first_answer(&updated_input, k))
            else {
                continue;
            };
            let opts = p
                .get("oneOf")
                .and_then(|o| o.as_array())
                .cloned()
                .unwrap_or_default();
            match opts
                .iter()
                .find(|o| o["title"].as_str() == Some(ans.as_str()))
            {
                Some(o) => {
                    content.insert(k.clone(), o["const"].clone());
                }
                None if props.contains_key(&format!("{k}_other")) => {
                    content.insert(format!("{k}_other"), json!(ans));
                }
                None => {
                    content.insert(k.clone(), json!(ans));
                }
            }
        }
        json!({ "action": "accept", "content": content })
    }

    async fn end_turn(&self, subtype: &str, error: Option<String>, raw: Value, usage: Value) {
        let flushed = self.norm.lock().unwrap().flush();
        if let Some(e) = flushed {
            self.send(e).await;
        }
        let t0 = self.turn_t0.lock().unwrap().take();
        let mut text = self.last_text.lock().unwrap().take();
        if let Some(e) = &error {
            text = Some(match text {
                Some(t) => format!("{t}\n\n{e}"),
                None => e.clone(),
            });
        }
        self.send(SessionEvent::TurnEnded {
            subtype: subtype.to_owned(),
            duration_ms: t0.map(|t| t.elapsed().as_millis() as u64),
            total_cost_usd: None,
            result_text: text,
            raw: json!({ "type": "result", "harness": self.flavor.harness().as_str(), "result": raw }),
            usage,
        })
        .await;
    }

    /// Start a prompt (or steer the running turn with one).
    async fn prompt(self: &Arc<Self>, blocks: Value, text: String) -> Result<String> {
        let uuid = uuid::Uuid::new_v4().to_string();
        self.journal
            .mark("turn_started", json!({ "uuid": uuid, "text": text }));
        {
            let mut t0 = self.turn_t0.lock().unwrap();
            if t0.is_none() {
                *t0 = Some(Instant::now());
            }
        }
        let params = json!({ "sessionId": self.sid, "prompt": blocks });
        let (id, rx) = self.rpc.start("session/prompt", params.clone()).await?;
        self.journal
            .outbound(&json!({ "id": id, "method": "session/prompt", "params": params }));
        self.open_prompts.lock().unwrap().insert(id);
        if let Some(h) = &self.rpc.host {
            let open: Vec<u64> = self.open_prompts.lock().unwrap().iter().copied().collect();
            h.memo("acp_prompts", json!(open));
        }
        self.unacked.lock().unwrap().push(uuid.clone());
        self.watch_prompt(id, rx);
        Ok(uuid)
    }

    /// Await a prompt's answer; the last open prompt's answer ends the turn.
    fn watch_prompt(
        self: &Arc<Self>,
        id: u64,
        rx: tokio::sync::oneshot::Receiver<aspen_core::jsonrpc::Answer>,
    ) {
        let me = self.clone();
        tokio::spawn(async move {
            let r = me.rpc.settle("session/prompt", rx).await;
            me.ack_prompts().await;
            match &r {
                Ok(v) => me.journal.answer("session/prompt", id, Ok(v)),
                Err(e) => me.journal.answer("session/prompt", id, Err(&e.to_string())),
            }
            let last = {
                let mut open = me.open_prompts.lock().unwrap();
                open.remove(&id);
                open.is_empty()
            };
            if let Some(h) = &me.rpc.host {
                let open: Vec<u64> = me.open_prompts.lock().unwrap().iter().copied().collect();
                h.memo("acp_prompts", json!(open));
            }
            // Steered turns settle on the last prompt; earlier answers are
            // part of the same turn.
            if !last {
                return;
            }
            me.check_usage();
            match r {
                Ok(v) => {
                    let reason = v["stopReason"].as_str().unwrap_or("end_turn").to_owned();
                    me.end_turn(
                        &stop_subtype(&reason),
                        None,
                        v.clone(),
                        usage_of(&v["usage"]),
                    )
                    .await;
                }
                Err(e) => {
                    let (code, msg) = match e.downcast_ref::<RpcError>() {
                        Some(re) => (re.code, re.message.clone()),
                        None => (0, e.to_string()),
                    };
                    let msg = if me.flavor.sign_in_required(code, &msg) {
                        format!(
                            "{} needs signing in on this machine: run `{}` in a terminal once and sign in. ({msg})",
                            me.flavor.binary(),
                            me.flavor.binary()
                        )
                    } else {
                        msg
                    };
                    me.end_turn("error", Some(msg), json!({ "code": code }), Value::Null)
                        .await;
                }
            }
        });
    }
}

fn id_key(id: &Value) -> String {
    match id {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

fn answer_option() -> DecisionOption {
    DecisionOption {
        id: "answer".into(),
        label: "answer".into(),
        allow: true,
        scope: DecisionScope::Once,
        payload: None,
    }
}

/// The operator's answer to a question, from the broker's updated input
/// (`{answers: {<question>: <label> | [labels]}}`).
fn first_answer(updated: &Value, key: &str) -> Option<String> {
    match updated.pointer("/answers").and_then(|a| a.get(key)) {
        Some(Value::String(s)) => Some(s.clone()),
        Some(Value::Array(a)) => a.first().and_then(|x| x.as_str()).map(str::to_owned),
        _ => None,
    }
}

/// Claude-shaped content blocks (text, base64 images) → ACP blocks.
fn acp_blocks(content: &Value, image: bool) -> (Value, String) {
    let mut out = Vec::new();
    let mut text = String::new();
    for b in content.as_array().into_iter().flatten() {
        match b["type"].as_str() {
            Some("text") => {
                let t = b["text"].as_str().unwrap_or("");
                text.push_str(t);
                out.push(json!({ "type": "text", "text": t }));
            }
            Some("image") if image => out.push(json!({
                "type": "image",
                "mimeType": b.pointer("/source/media_type").cloned().unwrap_or(json!("image/png")),
                "data": b.pointer("/source/data").cloned().unwrap_or(json!("")),
            })),
            _ => {}
        }
    }
    (json!(out), text)
}

#[async_trait]
impl SessionHandle for AcpSession {
    fn id(&self) -> SessionId {
        self.aspen_id
    }
    fn harness(&self) -> Harness {
        self.flavor.harness()
    }
    fn capabilities(&self) -> HarnessCapabilities {
        capabilities(&self.init)
    }
    fn runtime_info(&self) -> RuntimeInfo {
        self.runtime.lock().unwrap().clone()
    }
    async fn send_user(&self, text: String) -> Result<String> {
        let me = self.self_arc()?;
        me.prompt(json!([{ "type": "text", "text": text }]), text)
            .await
    }
    async fn send_user_content(&self, content: Value) -> Result<String> {
        let (blocks, text) = acp_blocks(&content, self.image);
        let me = self.self_arc()?;
        me.prompt(blocks, text).await
    }
    async fn interrupt(&self) -> Result<()> {
        // Open requests are answered `cancelled` before the cancel.
        let open: Vec<(String, Value)> = self.open_requests.lock().unwrap().drain().collect();
        for (key, id) in open {
            self.broker.cancel(&key);
            self.answer(id, json!({ "outcome": { "outcome": "cancelled" } }))
                .await;
        }
        let params = json!({ "sessionId": self.sid });
        self.journal
            .outbound(&json!({ "method": "session/cancel", "params": params }));
        self.rpc.notify("session/cancel", params).await
    }
    async fn shutdown(&self) -> Result<()> {
        if self.init.close {
            let _ = self
                .rpc
                .call(
                    "session/close",
                    json!({ "sessionId": self.sid }),
                    Duration::from_secs(5),
                )
                .await;
        }
        self.rpc.kill();
        Ok(())
    }
    async fn set_model(&self, model: Option<&str>) -> Result<()> {
        match model {
            Some(m) => self.set_option("model", m).await,
            None => Ok(()),
        }
    }
    async fn set_mode(&self, mode: &str) -> Result<()> {
        self.set_option("mode", mode).await
    }
    async fn set_effort(&self, effort: Option<&str>) -> Result<()> {
        let v = self
            .flavor
            .effort_value(effort.unwrap_or("high"))
            .ok_or_else(|| anyhow!("{} has no effort called {effort:?}", self.flavor.binary()))?;
        self.set_option("thought_level", &v).await
    }
    async fn context_usage(&self) -> Result<Value> {
        let (used, size) = self.norm.lock().unwrap().context.unwrap_or((0, 0));
        Ok(
            json!({ "totalTokens": used, "maxTokens": size, "rawMaxTokens": size, "percentage": if size > 0 { (used as f64 * 100.0 / size as f64).round() } else { 0.0 }, "categories": [] }),
        )
    }
    fn hosted(&self) -> bool {
        self.rpc.host.is_some()
    }
    fn detach(&self) {
        if let Some(h) = &self.rpc.host {
            h.detach();
        }
    }
    fn host_memo(&self, key: &str, value: Value) {
        if let Some(h) = &self.rpc.host {
            h.memo(key, value);
        }
    }
    fn pid(&self) -> Option<u32> {
        self.rpc.pid
    }
}

impl AcpSession {
    fn self_arc(&self) -> Result<Arc<AcpSession>> {
        self.me
            .get()
            .and_then(|w| w.upgrade())
            .ok_or_else(|| anyhow!("the session has ended"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn content_blocks_become_acp_blocks() {
        let c = json!([{"type":"text","text":"look"},{"type":"image","source":{"type":"base64","media_type":"image/jpeg","data":"AAA"}}]);
        let (b, t) = acp_blocks(&c, true);
        assert_eq!(t, "look");
        assert_eq!(
            b[1],
            json!({"type":"image","mimeType":"image/jpeg","data":"AAA"})
        );
        let (b, _) = acp_blocks(&c, false);
        assert_eq!(b.as_array().unwrap().len(), 1);
    }

    #[test]
    fn answers_are_read_by_question() {
        let u = json!({"answers": {"Do you prefer red or blue?": "Blue", "multi": ["a", "b"]}});
        assert_eq!(
            first_answer(&u, "Do you prefer red or blue?").as_deref(),
            Some("Blue")
        );
        assert_eq!(first_answer(&u, "multi").as_deref(), Some("a"));
        assert!(first_answer(&u, "nope").is_none());
    }
}
