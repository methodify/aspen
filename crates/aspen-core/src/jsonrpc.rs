//! A line-delimited JSON-RPC client over a child's stdio, shared by the
//! runtimes that speak it (Codex's app server, ACP agents; PROPOSALS-2026-12-S
//! §S0). Schema-ignorant: it spawns the process (or takes it from an agent
//! host), correlates our requests with their responses, hands requests from
//! the agent to the caller, and streams notifications.

use std::collections::HashMap;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{anyhow, Context, Result};
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;
use tokio::sync::{mpsc, oneshot};

/// How to launch the process.
#[derive(Debug, Clone)]
pub struct Launch {
    pub program: String,
    pub args: Vec<String>,
    pub cwd: PathBuf,
    pub env: Vec<(String, String)>,
    /// Variables taken out of the inherited environment (besides
    /// ASPEN_DETACHED and ASPEN_SUPERVISOR, always removed).
    pub env_remove: Vec<String>,
    /// The runtime's name, for logs, errors and the host registry.
    pub harness: String,
}

/// An error answer from the other side, kept whole so callers can match its
/// code (ACP's "auth required", "unknown session").
#[derive(Debug, Clone)]
pub struct RpcError {
    pub method: String,
    pub code: i64,
    pub message: String,
    pub data: Value,
}

impl std::fmt::Display for RpcError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.method, self.message)
    }
}

impl std::error::Error for RpcError {}

/// What a pending request settles with: the result, or the error object.
pub type Answer = std::result::Result<Value, (i64, String, Value)>;

/// A message from the server: a notification or a request we must answer.
#[derive(Debug, Clone)]
pub enum Inbound {
    Notification {
        method: String,
        params: Value,
    },
    Request {
        id: Value,
        method: String,
        params: Value,
    },
    /// A stderr line.
    Stderr(String),
    /// The process exited.
    Exited(Option<i32>),
}

type Pending = Arc<Mutex<HashMap<u64, oneshot::Sender<Answer>>>>;

pub struct RpcClient {
    stdin_tx: mpsc::Sender<String>,
    pending: Pending,
    next_id: AtomicU64,
    kill_tx: Mutex<Option<oneshot::Sender<()>>>,
    /// Present when an agent host holds the process (PROPOSALS-2026-12-A).
    pub host: Option<crate::host::HostControl>,
    pub pid: Option<u32>,
    label: String,
}

impl RpcClient {
    /// Spawn the process. Returns the client and the inbound stream.
    pub fn spawn(spec: &Launch) -> Result<(Arc<Self>, mpsc::Receiver<Inbound>)> {
        let mut cmd = Command::new(&spec.program); // quiet: CREATE_NO_WINDOW below
        cmd.args(&spec.args)
            .current_dir(&spec.cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .env_remove("ASPEN_DETACHED")
            .env_remove("ASPEN_SUPERVISOR")
            .kill_on_drop(true);
        for k in &spec.env_remove {
            cmd.env_remove(k);
        }
        for (k, v) in &spec.env {
            if crate::process::env_entry_ok(k, v) {
                cmd.env(k, v);
            }
        }
        #[cfg(windows)]
        cmd.creation_flags(0x0800_0000);
        let mut child = cmd.spawn().with_context(|| {
            format!(
                "spawning {} {} in {}",
                spec.program,
                spec.args.join(" "),
                spec.cwd.display()
            )
        })?;
        let pid = child.id();
        let stdin = child.stdin.take().context("child stdin missing")?;
        let stdout = child.stdout.take().context("child stdout missing")?;
        let stderr = child.stderr.take().context("child stderr missing")?;

        let (stdin_tx, mut stdin_rx) = mpsc::channel::<String>(1024);
        let (out_tx, out_rx) = mpsc::channel::<String>(4096);
        let (err_tx, err_rx) = mpsc::channel::<String>(256);
        let (kill_tx, kill_rx) = oneshot::channel::<()>();
        let (exit_tx, exit_rx) = oneshot::channel::<Option<i32>>();

        // Writer.
        tokio::spawn(async move {
            let mut stdin = stdin;
            while let Some(line) = stdin_rx.recv().await {
                if stdin.write_all(line.as_bytes()).await.is_err()
                    || stdin.write_all(b"\n").await.is_err()
                {
                    break;
                }
                let _ = stdin.flush().await;
            }
        });
        tokio::spawn(async move {
            let mut lines = BufReader::new(stdout).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                if out_tx.send(line).await.is_err() {
                    return;
                }
            }
        });
        tokio::spawn(async move {
            let mut lines = BufReader::new(stderr).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let _ = err_tx.send(line).await;
            }
        });
        // Supervisor.
        tokio::spawn(async move {
            let code = tokio::select! {
                status = child.wait() => status.ok().and_then(|s| s.code()),
                _ = kill_rx => {
                    let _ = child.kill().await;
                    None
                }
            };
            let _ = exit_tx.send(code);
        });
        Ok(Self::wire(
            stdin_tx,
            out_rx,
            err_rx,
            exit_rx,
            Some(kill_tx),
            None,
            pid,
            1,
            spec.harness.clone(),
        ))
    }

    /// Run the process under an agent host (PROPOSALS-2026-12-A).
    pub async fn spawn_hosted(
        spec: &Launch,
        launch: &crate::host::HostLaunch,
    ) -> Result<(Arc<Self>, mpsc::Receiver<Inbound>)> {
        let mut env_remove = vec!["ASPEN_DETACHED".to_string(), "ASPEN_SUPERVISOR".to_string()];
        env_remove.extend(spec.env_remove.iter().cloned());
        let hs = crate::host::HostSpec {
            program: spec.program.clone(),
            args: spec.args.clone(),
            cwd: spec.cwd.clone(),
            env: spec.env.clone(),
            env_remove,
            rule: crate::host::RequestRule::JsonRpc,
            transient: Vec::new(),
            registry: launch.registry.clone(),
            agent: launch.agent.clone(),
            harness: spec.harness.clone(),
        };
        let conn = crate::host::launch(&launch.exe, &hs).await?;
        Ok(Self::from_host(conn, &spec.harness))
    }

    /// Over a host connection: a fresh one, or one taken back.
    pub fn from_host(
        conn: crate::host::HostConn,
        harness: &str,
    ) -> (Arc<Self>, mpsc::Receiver<Inbound>) {
        // Ids this client asks with start past any an earlier node used,
        // so a late answer to one of those never settles one of ours.
        let first = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(1);
        let control = conn.control.clone();
        Self::wire(
            conn.stdin_tx,
            conn.stdout_rx,
            conn.stderr_rx,
            conn.exit_rx,
            None,
            Some(control),
            conn.child_pid,
            first,
            harness.to_owned(),
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn wire(
        stdin_tx: mpsc::Sender<String>,
        mut out_rx: mpsc::Receiver<String>,
        mut err_rx: mpsc::Receiver<String>,
        exit_rx: oneshot::Receiver<Option<i32>>,
        kill_tx: Option<oneshot::Sender<()>>,
        host: Option<crate::host::HostControl>,
        pid: Option<u32>,
        first_id: u64,
        label: String,
    ) -> (Arc<Self>, mpsc::Receiver<Inbound>) {
        let (inbound_tx, inbound_rx) = mpsc::channel::<Inbound>(4096);
        let pending: Pending = Arc::new(Mutex::new(HashMap::new()));
        let client = Arc::new(Self {
            stdin_tx,
            pending: pending.clone(),
            next_id: AtomicU64::new(first_id),
            kill_tx: Mutex::new(kill_tx),
            host,
            pid,
            label: label.clone(),
        });

        // Reader: responses settle pending calls; everything else flows out.
        // (The stream ends when the process does; the exit follows it.)
        let (read_done_tx, read_done_rx) = oneshot::channel::<()>();
        {
            let pending = pending.clone();
            let inbound_tx = inbound_tx.clone();
            let label = label.clone();
            tokio::spawn(async move {
                while let Some(line) = out_rx.recv().await {
                    let v: Value = match serde_json::from_str(&line) {
                        Ok(v) => v,
                        Err(_) => {
                            tracing::debug!(target: "jsonrpc_stdout", harness = %label, "non-json line: {line}");
                            continue;
                        }
                    };
                    let method = v.get("method").and_then(|m| m.as_str()).map(str::to_owned);
                    match (method, v.get("id")) {
                        (Some(method), Some(id)) => {
                            let _ = inbound_tx
                                .send(Inbound::Request {
                                    id: id.clone(),
                                    method,
                                    params: v.get("params").cloned().unwrap_or(Value::Null),
                                })
                                .await;
                        }
                        (Some(method), None) => {
                            let _ = inbound_tx
                                .send(Inbound::Notification {
                                    method,
                                    params: v.get("params").cloned().unwrap_or(Value::Null),
                                })
                                .await;
                        }
                        (None, Some(id)) => {
                            let Some(id) = id.as_u64() else { continue };
                            if let Some(tx) = pending.lock().unwrap().remove(&id) {
                                let r = match v.get("error") {
                                    Some(e) if !e.is_null() => Err((
                                        e.get("code").and_then(|c| c.as_i64()).unwrap_or(0),
                                        e.get("message")
                                            .and_then(|m| m.as_str())
                                            .map(str::to_owned)
                                            .unwrap_or_else(|| e.to_string()),
                                        e.get("data").cloned().unwrap_or(Value::Null),
                                    )),
                                    _ => Ok(v.get("result").cloned().unwrap_or(Value::Null)),
                                };
                                let _ = tx.send(r);
                            }
                        }
                        (None, None) => {}
                    }
                }
                let _ = read_done_tx.send(());
            });
        }

        // Stderr. The last line often says why a process ended.
        let last_err: Arc<Mutex<String>> = Arc::default();
        let (err_done_tx, err_done_rx) = oneshot::channel::<()>();
        {
            let inbound_tx = inbound_tx.clone();
            let label = label.clone();
            let last_err = last_err.clone();
            tokio::spawn(async move {
                let _done = err_done_tx;
                while let Some(line) = err_rx.recv().await {
                    if !line.trim().is_empty() {
                        *last_err.lock().unwrap() = line.trim().chars().take(400).collect();
                    }
                    tracing::debug!(target: "jsonrpc_stderr", harness = %label, "{line}");
                    let _ = inbound_tx.send(Inbound::Stderr(line)).await;
                }
            });
        }

        // Supervisor.
        {
            let pending = pending.clone();
            let label = label.clone();
            tokio::spawn(async move {
                let code = exit_rx.await.ok().flatten();
                let _ = tokio::time::timeout(Duration::from_secs(5), read_done_rx).await;
                let _ = tokio::time::timeout(Duration::from_millis(500), err_done_rx).await;
                let why = match last_err.lock().unwrap().as_str() {
                    "" => format!("{label} exited"),
                    e => format!("{label} exited: {e}"),
                };
                let drained: Vec<_> = pending.lock().unwrap().drain().collect();
                for (_, tx) in drained {
                    let _ = tx.send(Err((0, why.clone(), Value::Null)));
                }
                let _ = inbound_tx.send(Inbound::Exited(code)).await;
            });
        }

        (client, inbound_rx)
    }

    async fn write(&self, v: Value) -> Result<()> {
        let line = serde_json::to_string(&v)?;
        self.stdin_tx
            .send(line)
            .await
            .map_err(|_| anyhow!("{} stdin closed", self.label))
    }

    /// Send a request and hand back its id and the answer to come, for a
    /// request that lasts as long as it takes (ACP's `session/prompt` is the
    /// whole turn). Await the answer with [`RpcClient::settle`].
    pub async fn start(
        &self,
        method: &str,
        params: Value,
    ) -> Result<(u64, oneshot::Receiver<Answer>)> {
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        let (tx, rx) = oneshot::channel();
        self.pending.lock().unwrap().insert(id, tx);
        let frame = json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params });
        if let Err(e) = self.write(frame).await {
            self.pending.lock().unwrap().remove(&id);
            return Err(e);
        }
        Ok((id, rx))
    }

    /// The answer to a request from [`RpcClient::start`]. An error answer is
    /// an [`RpcError`] inside the anyhow error.
    pub async fn settle(&self, method: &str, rx: oneshot::Receiver<Answer>) -> Result<Value> {
        match rx.await {
            Ok(Ok(v)) => Ok(v),
            Ok(Err((code, message, data))) => Err(RpcError {
                method: method.to_owned(),
                code,
                message,
                data,
            }
            .into()),
            Err(_) => Err(anyhow!("{method}: {} closed before responding", self.label)),
        }
    }

    /// Wait for the answer to a request an earlier node sent (its id kept
    /// in the agent host's note), so the answer still ends what it ends.
    pub fn expect(&self, id: u64) -> oneshot::Receiver<Answer> {
        let (tx, rx) = oneshot::channel();
        self.pending.lock().unwrap().insert(id, tx);
        rx
    }

    /// Stop waiting for a request (its answer, if it comes, is dropped).
    pub fn forget(&self, id: u64) {
        self.pending.lock().unwrap().remove(&id);
    }

    /// One request, awaited with a timeout (a dead child must not leak
    /// promises).
    pub async fn call(&self, method: &str, params: Value, timeout: Duration) -> Result<Value> {
        let (id, rx) = self.start(method, params).await?;
        match tokio::time::timeout(timeout, self.settle(method, rx)).await {
            Ok(r) => r,
            Err(_) => {
                self.forget(id);
                Err(anyhow!("{method}: timed out after {}s", timeout.as_secs()))
            }
        }
    }

    /// A notification to the server (no response).
    pub async fn notify(&self, method: &str, params: Value) -> Result<()> {
        self.write(json!({ "jsonrpc": "2.0", "method": method, "params": params }))
            .await
    }

    /// Answer a server→client request.
    pub async fn respond(&self, id: Value, result: Value) -> Result<()> {
        self.write(json!({ "jsonrpc": "2.0", "id": id, "result": result }))
            .await
    }

    pub async fn respond_error(&self, id: Value, message: &str) -> Result<()> {
        self.respond_error_code(id, -32000, message).await
    }

    /// Answer a request with an error of a given code (JSON-RPC's -32601
    /// "method not found", for one).
    pub async fn respond_error_code(&self, id: Value, code: i64, message: &str) -> Result<()> {
        self.write(
            json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } }),
        )
        .await
    }

    /// Kill the child (idempotent).
    pub fn kill(&self) {
        if let Some(tx) = self.kill_tx.lock().unwrap().take() {
            let _ = tx.send(());
        }
        if let Some(h) = &self.host {
            h.kill();
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn sh(script: &str) -> Launch {
        Launch {
            program: "sh".into(),
            args: vec!["-c".into(), script.into()],
            cwd: std::env::temp_dir(),
            env: Vec::new(),
            env_remove: Vec::new(),
            harness: "test".into(),
        }
    }

    #[tokio::test]
    async fn results_errors_notifications_and_exit() {
        let script = r#"read l; echo '{"jsonrpc":"2.0","method":"note","params":{"a":1}}'; echo '{"jsonrpc":"2.0","id":1,"result":{"ok":true}}'; read l; echo '{"jsonrpc":"2.0","id":2,"error":{"code":-32002,"message":"unknown session"}}'; read l"#;
        let (rpc, mut inbound) = RpcClient::spawn(&sh(script)).unwrap();
        let v = rpc
            .call("initialize", json!({}), Duration::from_secs(5))
            .await
            .unwrap();
        assert_eq!(v["ok"], true);
        match inbound.recv().await.unwrap() {
            Inbound::Notification { method, params } => {
                assert_eq!(method, "note");
                assert_eq!(params["a"], 1);
            }
            other => panic!("{other:?}"),
        }
        // An error answer keeps its code.
        let (_, rx) = rpc.start("session/load", json!({})).await.unwrap();
        let e = rpc.settle("session/load", rx).await.unwrap_err();
        let re = e.downcast_ref::<RpcError>().unwrap();
        assert_eq!(re.code, -32002);
        assert_eq!(e.to_string(), "session/load: unknown session");
        // The child exits: a waiting request fails, and the exit is said.
        let (_, rx) = rpc.start("x", json!({})).await.unwrap();
        assert!(rpc.settle("x", rx).await.is_err());
        loop {
            if let Inbound::Exited(_) = inbound.recv().await.unwrap() {
                break;
            }
        }
    }
}
