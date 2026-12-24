//! The agent host (PROPOSALS-2026-12-A §H-1): a small process that holds
//! one agent's pipes so the agent outlives its node.
//!
//! The node starts `aspen host` detached, hands it the runtime's command
//! line on stdin, and talks to it over a loopback socket that needs the
//! host's secret. The host starts the runtime, numbers every line the
//! runtime writes, keeps the lines the node has not acknowledged, and keeps
//! every request the runtime made that has no answer yet. A node that
//! connects later (a new version, after a crash) gets those again and goes
//! on where the old one stopped.
//!
//! Like `process.rs` in each adapter, the host does not understand the
//! protocol. It knows one rule per runtime: which lines are requests that
//! wait for an answer, and which lines answer them.
//!
//! Wire (one JSON value per line, both ways):
//! - node → host: `{"hello":1,"secret":…,"from":seq?}` first, then
//!   `{"i":line}` (to the runtime's stdin), `{"a":seq}` (handled up to),
//!   `{"m":{key:value}}` (keep this note), `{"k":1}` (stop the runtime),
//!   `{"bye":1}` (the exit was seen).
//! - host → node: `{"welcome":1,…}` first, then `{"s":seq,"o":line}`
//!   (stdout), `{"e":line}` (stderr), `{"x":code}` (the runtime exited).

use std::collections::{BTreeMap, VecDeque};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, oneshot};

/// The host protocol. A node speaks this one and the one before it
/// (§H-5); a host only ever speaks its own.
pub const PROTOCOL: u32 = 1;
/// The oldest host protocol this node still speaks (§H-5: the current one
/// and the one before it, once there is one).
pub const MIN_PROTOCOL: u32 = 1;
/// The secret reaches the host in its environment, never on its argv.
const SECRET_ENV: &str = "ASPEN_HOST_SECRET";
/// Lines kept for a node that is away, at most (oldest go first; the node
/// then reads the gap from the transcript).
const JOURNAL_CAP: usize = 16 << 20;

/// Which lines are requests that wait for an answer.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum RequestRule {
    /// Claude's control channel: `control_request` / `control_response`
    /// by `request_id`.
    Claude,
    /// JSON-RPC (Codex's app server): a request has `method` and `id`; a
    /// response has `id` and no `method`.
    JsonRpc,
}

/// Where a node wants an agent's host: the binary to run it from, and the
/// file the host writes.
#[derive(Clone, Debug)]
pub struct HostLaunch {
    pub exe: PathBuf,
    pub registry: PathBuf,
    pub agent: String,
}

/// What the host runs, given on its stdin.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HostSpec {
    pub program: String,
    pub args: Vec<String>,
    pub cwd: PathBuf,
    pub env: Vec<(String, String)>,
    #[serde(default)]
    pub env_remove: Vec<String>,
    pub rule: RequestRule,
    /// Line `type`s not kept while no node is connected: they only matter
    /// live (Claude's partial-message deltas).
    #[serde(default)]
    pub transient: Vec<String>,
    /// Where the host writes its [`Registry`].
    pub registry: PathBuf,
    pub agent: String,
    pub harness: String,
}

/// A host's file in `<data>/hosts/`: how to reach it, and how its agent
/// ended when that happened while no node was connected.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Registry {
    pub protocol: u32,
    pub agent: String,
    pub harness: String,
    pub port: u16,
    pub secret: String,
    pub host_pid: u32,
    #[serde(default)]
    pub child_pid: Option<u32>,
    pub started_at: f64,
    /// The binary the host runs from (its own copy, §H-1).
    #[serde(default)]
    pub exe: String,
    /// The host's Aspen version.
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub exited: Option<Exited>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Exited {
    pub code: Option<i32>,
    pub at: f64,
}

fn now() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

/// Whether the file at `path` was written by the host `reg` describes.
fn is_ours(path: &Path, reg: &Registry) -> bool {
    std::fs::read(path)
        .ok()
        .and_then(|b| serde_json::from_slice::<Registry>(&b).ok())
        .is_some_and(|r| r.secret == reg.secret)
}

/// Wait for an agent's previous host to go, a few seconds at most. It
/// writes how the agent ended and then removes its file, by name; a host
/// from before v0.75.0 does so even when the file is the next host's, and
/// then no node can find the agent again.
async fn previous_gone(path: &Path) {
    let read = || {
        std::fs::read(path)
            .ok()
            .and_then(|b| serde_json::from_slice::<Registry>(&b).ok())
    };
    for i in 0..50 {
        let Some(reg) = read() else { return };
        // Asking about a process is slow on Windows: once a second.
        if i % 10 == 0 {
            let pid = reg.host_pid;
            if !tokio::task::spawn_blocking(move || alive(pid))
                .await
                .unwrap_or(false)
            {
                return;
            }
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

fn write_registry(path: &Path, reg: &Registry) -> Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(reg)?)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
    }
    std::fs::rename(&tmp, path)?;
    Ok(())
}

/// Whether a process runs with this pid (Unix: `kill 0`; Windows:
/// `tasklist`).
pub fn alive(pid: u32) -> bool {
    #[cfg(unix)]
    {
        unsafe { libc::kill(pid as i32, 0) == 0 }
    }
    #[cfg(windows)]
    {
        crate::process::quiet_command("tasklist")
            .args(["/FI", &format!("PID eq {pid}"), "/NH", "/FO", "CSV"])
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).contains(&format!("\"{pid}\"")))
            .unwrap_or(false)
    }
}

/// Every host file in a directory.
pub fn registries(dir: &Path) -> Vec<(PathBuf, Registry)> {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    rd.flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "json"))
        .filter_map(|p| {
            let r = serde_json::from_slice::<Registry>(&std::fs::read(&p).ok()?).ok()?;
            Some((p, r))
        })
        .collect()
}

/// The file name for an agent's host (its local key, made path-safe).
pub fn registry_name(agent: &str) -> String {
    let safe: String = agent
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    format!("{safe}.json")
}

// ------------------------------------------------------------- the rule

fn parse(line: &str) -> Option<Value> {
    serde_json::from_str(line).ok()
}

fn id_key(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

/// A runtime line that opens a request (its key).
fn opens(rule: RequestRule, line: &str) -> Option<String> {
    match rule {
        RequestRule::Claude => {
            if !line.contains("control_request") {
                return None;
            }
            let v = parse(line)?;
            (v.get("type")?.as_str()? == "control_request")
                .then(|| v.get("request_id")?.as_str().map(str::to_owned))?
        }
        RequestRule::JsonRpc => {
            let v = parse(line)?;
            v.get("method")?;
            id_key(v.get("id")?)
        }
    }
}

/// A runtime line that withdraws a request: Claude's cancel, or JSON-RPC's
/// `$/cancel_request` (ACP), which names the request it gives up on.
fn withdraws(rule: RequestRule, line: &str) -> Option<String> {
    match rule {
        RequestRule::Claude => {
            if !line.contains("control_cancel_request") {
                return None;
            }
            let v = parse(line)?;
            (v.get("type")?.as_str()? == "control_cancel_request")
                .then(|| v.get("request_id")?.as_str().map(str::to_owned))?
        }
        RequestRule::JsonRpc => {
            if !line.contains("$/cancel_request") {
                return None;
            }
            let v = parse(line)?;
            if v.get("method")?.as_str()? != "$/cancel_request" || v.get("id").is_some() {
                return None;
            }
            let p = v.get("params")?;
            id_key(p.get("requestId").or_else(|| p.get("id"))?)
        }
    }
}

/// A node line that answers a request (its key).
fn answers(rule: RequestRule, line: &str) -> Option<String> {
    match rule {
        RequestRule::Claude => {
            if !line.contains("control_response") {
                return None;
            }
            let v = parse(line)?;
            (v.get("type")?.as_str()? == "control_response").then(|| {
                v.pointer("/response/request_id")?
                    .as_str()
                    .map(str::to_owned)
            })?
        }
        RequestRule::JsonRpc => {
            let v = parse(line)?;
            if v.get("method").is_some() {
                return None;
            }
            id_key(v.get("id")?)
        }
    }
}

fn transient(kinds: &[String], line: &str) -> bool {
    if kinds.is_empty() {
        return false;
    }
    // Cheap first: a type we drop must at least appear in the line.
    if !kinds.iter().any(|k| line.contains(k.as_str())) {
        return false;
    }
    parse(line)
        .and_then(|v| v.get("type")?.as_str().map(str::to_owned))
        .is_some_and(|t| kinds.contains(&t))
}

// ------------------------------------------------------------ the server

#[derive(Default)]
struct Shared {
    seq: u64,
    journal: VecDeque<(u64, String)>,
    bytes: usize,
    /// The newest line dropped before a node acknowledged it.
    floor: u64,
    acked: u64,
    open: BTreeMap<String, (u64, String)>,
    memo: Map<String, Value>,
    exited: Option<Option<i32>>,
    exit_seen: bool,
    client: Option<(u64, mpsc::UnboundedSender<String>)>,
}

impl Shared {
    fn trim_acked(&mut self) {
        while let Some((q, l)) = self.journal.front() {
            if *q > self.acked {
                break;
            }
            self.bytes -= l.len();
            self.journal.pop_front();
        }
    }
}

/// `aspen host`: run one agent until it exits. Reads its [`HostSpec`] from
/// stdin, answers `{"port":…}` on stdout, and from then on talks only on
/// its socket.
pub async fn serve() -> Result<()> {
    let secret = std::env::var(SECRET_ENV).context("no host secret")?;
    std::env::remove_var(SECRET_ENV);
    let mut stdin = BufReader::new(tokio::io::stdin());
    let mut first = String::new();
    stdin.read_line(&mut first).await?;
    let spec: HostSpec = serde_json::from_str(first.trim()).context("host spec")?;
    let mut stdout = tokio::io::stdout();
    match start(spec, secret).await {
        Ok((port, child_pid, run)) => {
            let _ = stdout
                .write_all(
                    format!("{}\n", json!({ "port": port, "child_pid": child_pid })).as_bytes(),
                )
                .await;
            let _ = stdout.flush().await;
            drop(stdout);
            drop(stdin);
            run.await;
            Ok(())
        }
        Err(e) => {
            let _ = stdout
                .write_all(format!("{}\n", json!({ "error": format!("{e:#}") })).as_bytes())
                .await;
            let _ = stdout.flush().await;
            Err(e)
        }
    }
}

type Run = std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>>;

async fn start(spec: HostSpec, secret: String) -> Result<(u16, Option<u32>, Run)> {
    let mut cmd = tokio::process::Command::new(&spec.program); // quiet: CREATE_NO_WINDOW below
    cmd.args(&spec.args)
        .current_dir(&spec.cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    for k in &spec.env_remove {
        cmd.env_remove(k);
    }
    cmd.env_remove(SECRET_ENV);
    for (k, v) in &spec.env {
        if crate::process::env_entry_ok(k, v) {
            cmd.env(k, v);
        }
    }
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000);
    let mut child = cmd
        .spawn()
        .with_context(|| format!("starting {} in {}", spec.program, spec.cwd.display()))?;
    let child_pid = child.id();
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port();
    let reg = Registry {
        protocol: PROTOCOL,
        agent: spec.agent.clone(),
        harness: spec.harness.clone(),
        port,
        secret: secret.clone(),
        host_pid: std::process::id(),
        child_pid,
        started_at: now(),
        exe: std::env::current_exe()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default(),
        version: env!("CARGO_PKG_VERSION").to_owned(),
        exited: None,
    };
    write_registry(&spec.registry, &reg)?;

    let shared = Arc::new(Mutex::new(Shared::default()));
    let (stdin_tx, mut stdin_rx) = mpsc::unbounded_channel::<String>();
    let (kill_tx, mut kill_rx) = mpsc::unbounded_channel::<()>();
    let mut child_in = child.stdin.take().context("child stdin")?;
    let child_out = child.stdout.take().context("child stdout")?;
    let child_err = child.stderr.take().context("child stderr")?;

    // The runtime's stdin.
    tokio::spawn(async move {
        while let Some(line) = stdin_rx.recv().await {
            if child_in.write_all(line.as_bytes()).await.is_err()
                || child_in.write_all(b"\n").await.is_err()
                || child_in.flush().await.is_err()
            {
                return;
            }
        }
    });
    // The runtime's stdout: numbered, kept, forwarded.
    let (out_done_tx, out_done_rx) = oneshot::channel::<()>();
    {
        let shared = shared.clone();
        let rule = spec.rule;
        let kinds = spec.transient.clone();
        tokio::spawn(async move {
            let mut lines = BufReader::new(child_out).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                if line.is_empty() {
                    continue;
                }
                let mut s = shared.lock().unwrap();
                if s.client.is_none() && transient(&kinds, &line) {
                    continue;
                }
                s.seq += 1;
                let q = s.seq;
                if let Some(k) = opens(rule, &line) {
                    s.open.insert(k, (q, line.clone()));
                }
                if let Some(k) = withdraws(rule, &line) {
                    s.open.remove(&k);
                }
                if let Some((_, tx)) = &s.client {
                    let _ = tx.send(json!({ "s": q, "o": line }).to_string());
                }
                s.bytes += line.len();
                s.journal.push_back((q, line));
                while s.bytes > JOURNAL_CAP {
                    let Some((dq, dl)) = s.journal.pop_front() else {
                        break;
                    };
                    s.bytes -= dl.len();
                    if dq > s.acked {
                        s.floor = dq;
                    }
                }
            }
            let _ = out_done_tx.send(());
        });
    }
    // The runtime's stderr: live only.
    {
        let shared = shared.clone();
        tokio::spawn(async move {
            let mut lines = BufReader::new(child_err).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                if let Some((_, tx)) = &shared.lock().unwrap().client {
                    let _ = tx.send(json!({ "e": line }).to_string());
                }
            }
        });
    }
    // Nodes.
    {
        let shared = shared.clone();
        let secret = secret.clone();
        let rule = spec.rule;
        tokio::spawn(async move {
            let mut next = 0u64;
            while let Ok((stream, _)) = listener.accept().await {
                next += 1;
                tokio::spawn(connection(
                    stream,
                    next,
                    shared.clone(),
                    secret.clone(),
                    rule,
                    stdin_tx.clone(),
                    kill_tx.clone(),
                    child_pid,
                ));
            }
        });
    }

    let registry = spec.registry.clone();
    let run: Run = Box::pin(async move {
        let code = loop {
            tokio::select! {
                st = child.wait() => break st.ok().and_then(|s| s.code()),
                Some(()) = kill_rx.recv() => { let _ = child.start_kill(); }
            }
        };
        // The last lines (the result) go before the exit.
        let _ = tokio::time::timeout(Duration::from_secs(5), out_done_rx).await;
        let connected = {
            let mut s = shared.lock().unwrap();
            s.exited = Some(code);
            if let Some((_, tx)) = &s.client {
                let _ = tx.send(json!({ "x": code }).to_string());
            }
            s.client.is_some()
        };
        let mut reg = reg;
        reg.exited = Some(Exited { code, at: now() });
        // Only while the file is this host's: the agent may have started
        // again by now, and the file is then its new host's.
        if is_ours(&registry, &reg) {
            let _ = write_registry(&registry, &reg);
        }
        if connected {
            // A node is here: wait (a little) for it to say it saw the exit.
            for _ in 0..150 {
                let done = {
                    let s = shared.lock().unwrap();
                    // Or it left without a word: the file has the exit.
                    s.exit_seen || s.client.is_none()
                };
                if done {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
        }
        // Seen: nothing left to tell. Unseen: the file tells the next node.
        if shared.lock().unwrap().exit_seen && is_ours(&registry, &reg) {
            let _ = std::fs::remove_file(&registry);
        }
    });
    Ok((port, child_pid, run))
}

#[allow(clippy::too_many_arguments)]
async fn connection(
    stream: TcpStream,
    id: u64,
    shared: Arc<Mutex<Shared>>,
    secret: String,
    rule: RequestRule,
    stdin_tx: mpsc::UnboundedSender<String>,
    kill_tx: mpsc::UnboundedSender<()>,
    child_pid: Option<u32>,
) {
    let _ = stream.set_nodelay(true);
    let (r, mut w) = stream.into_split();
    let mut lines = BufReader::new(r).lines();
    let hello = match tokio::time::timeout(Duration::from_secs(5), lines.next_line()).await {
        Ok(Ok(Some(l))) => parse(&l).unwrap_or(Value::Null),
        _ => return,
    };
    if hello.get("secret").and_then(|s| s.as_str()) != Some(secret.as_str()) {
        return;
    }
    let (tx, mut rx) = mpsc::unbounded_channel::<String>();
    {
        let mut s = shared.lock().unwrap();
        let from = hello
            .get("from")
            .and_then(|f| f.as_u64())
            .unwrap_or(s.acked);
        let open: Vec<Value> = s
            .open
            .values()
            .filter(|(q, _)| *q <= from)
            .map(|(q, l)| json!({ "s": q, "o": l }))
            .collect();
        let welcome = json!({
            "welcome": PROTOCOL,
            "child_pid": child_pid,
            "seq": s.seq,
            "from": from,
            "gap": from < s.floor,
            "memo": s.memo,
            "open": open,
        });
        let _ = tx.send(welcome.to_string());
        for (q, l) in s.journal.iter().filter(|(q, _)| *q > from) {
            let _ = tx.send(json!({ "s": q, "o": l }).to_string());
        }
        if let Some(code) = s.exited {
            let _ = tx.send(json!({ "x": code }).to_string());
        }
        // One node at a time: a newer connection replaces an older one.
        s.client = Some((id, tx));
    }
    let writer = tokio::spawn(async move {
        while let Some(l) = rx.recv().await {
            if w.write_all(l.as_bytes()).await.is_err() || w.write_all(b"\n").await.is_err() {
                break;
            }
        }
        let _ = w.shutdown().await;
    });
    while let Ok(Some(line)) = lines.next_line().await {
        let current = shared
            .lock()
            .unwrap()
            .client
            .as_ref()
            .is_some_and(|(c, _)| *c == id);
        if !current {
            break;
        }
        let Some(v) = parse(&line) else { continue };
        if let Some(l) = v.get("i").and_then(|l| l.as_str()) {
            if let Some(k) = answers(rule, l) {
                shared.lock().unwrap().open.remove(&k);
            }
            let _ = stdin_tx.send(l.to_owned());
        } else if let Some(a) = v.get("a").and_then(|a| a.as_u64()) {
            let mut s = shared.lock().unwrap();
            if a > s.acked {
                s.acked = a.min(s.seq);
                s.trim_acked();
            }
        } else if let Some(m) = v.get("m").and_then(|m| m.as_object()) {
            let mut s = shared.lock().unwrap();
            for (k, val) in m {
                s.memo.insert(k.clone(), val.clone());
            }
        } else if v.get("k").is_some() {
            let _ = kill_tx.send(());
        } else if v.get("bye").is_some() {
            shared.lock().unwrap().exit_seen = true;
            break;
        }
    }
    {
        let mut s = shared.lock().unwrap();
        if s.client.as_ref().is_some_and(|(c, _)| *c == id) {
            s.client = None;
        }
    }
    writer.abort();
}

// ------------------------------------------------------------ the client

/// A node's line to one host: the same channels a piped child gives
/// (`process.rs`), plus the host's own controls.
pub struct HostConn {
    pub stdin_tx: mpsc::Sender<String>,
    pub stdout_rx: mpsc::Receiver<String>,
    pub stderr_rx: mpsc::Receiver<String>,
    /// The runtime exited (its code), or the host went away (None).
    pub exit_rx: oneshot::Receiver<Option<i32>>,
    pub control: HostControl,
    pub child_pid: Option<u32>,
    /// What the host said on connecting: `memo`, `gap`, `seq`, `from`.
    pub welcome: Value,
    pub registry: Registry,
}

/// The host's controls, cheap to clone.
#[derive(Clone)]
pub struct HostControl {
    tx: mpsc::UnboundedSender<String>,
    last: Arc<AtomicU64>,
    detached: Arc<AtomicBool>,
}

const CLOSE: &str = "\u{0}close";

impl HostControl {
    /// Stop the runtime (the host exits after it).
    pub fn kill(&self) {
        let _ = self.tx.send(json!({ "k": 1 }).to_string());
    }
    /// Keep a note in the host for the next node (merged by key).
    pub fn memo(&self, key: &str, value: Value) {
        let _ = self.tx.send(json!({ "m": { key: value } }).to_string());
    }
    /// Let go: say what was handled, then close. The runtime keeps running.
    pub fn detach(&self) {
        self.detached.store(true, Ordering::SeqCst);
        let _ = self
            .tx
            .send(json!({ "a": self.last.load(Ordering::SeqCst) }).to_string());
        let _ = self.tx.send(CLOSE.to_owned());
    }
    pub fn is_detached(&self) -> bool {
        self.detached.load(Ordering::SeqCst)
    }
}

/// Start a host for a runtime and connect to it. `exe` is the binary the
/// host runs from (its own copy).
pub async fn launch(exe: &Path, spec: &HostSpec) -> Result<HostConn> {
    previous_gone(&spec.registry).await;
    let secret = format!(
        "{}{}",
        uuid::Uuid::new_v4().simple(),
        uuid::Uuid::new_v4().simple()
    );
    let mut child = host_command(exe, &secret, true)
        .spawn()
        .or_else(|_| host_command(exe, &secret, false).spawn())
        .with_context(|| format!("starting the agent host {}", exe.display()))?;
    let mut stdin = child.stdin.take().context("host stdin")?;
    stdin
        .write_all(format!("{}\n", serde_json::to_string(spec)?).as_bytes())
        .await?;
    stdin.flush().await?;
    let stdout = child.stdout.take().context("host stdout")?;
    let mut first = String::new();
    tokio::time::timeout(
        Duration::from_secs(30),
        BufReader::new(stdout).read_line(&mut first),
    )
    .await
    .map_err(|_| anyhow!("the agent host did not answer"))??;
    drop(stdin);
    // Not waited on and not killed: the host outlives this node. Tokio
    // reaps it if it exits while we run.
    drop(child);
    let said: Value =
        serde_json::from_str(first.trim()).map_err(|_| anyhow!("the agent host did not start"))?;
    if let Some(e) = said.get("error").and_then(|e| e.as_str()) {
        bail!("{e}");
    }
    let reg: Registry = serde_json::from_slice(&std::fs::read(&spec.registry)?)
        .context("reading the agent host's file")?;
    connect(reg, Some(0)).await
}

fn host_command(exe: &Path, secret: &str, breakaway: bool) -> tokio::process::Command {
    let mut cmd = tokio::process::Command::new(exe); // quiet: DETACHED_PROCESS below
    cmd.arg("host")
        .env(SECRET_ENV, secret)
        .env_remove("ASPEN_DETACHED")
        .env_remove("ASPEN_SUPERVISOR")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(false);
    #[cfg(unix)]
    {
        let _ = breakaway;
        // Its own session: no signal aimed at the node's group or
        // terminal reaches it.
        unsafe {
            cmd.pre_exec(|| {
                libc::setsid();
                Ok(())
            });
        }
    }
    #[cfg(windows)]
    {
        // DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW,
        // and out of the node's job when the job allows it (a Scheduled
        // Task runs the node in one).
        let mut flags = 0x0000_0008 | 0x0000_0200 | 0x0800_0000;
        if breakaway {
            flags |= 0x0100_0000; // CREATE_BREAKAWAY_FROM_JOB
        }
        cmd.creation_flags(flags);
    }
    cmd
}

/// Connect to a running host. `from`: the last line this node handled
/// (None: what the host remembers the last node acknowledged).
pub async fn connect(reg: Registry, from: Option<u64>) -> Result<HostConn> {
    if !(MIN_PROTOCOL..=PROTOCOL).contains(&reg.protocol) {
        bail!(
            "the agent host speaks protocol {} (this node speaks {MIN_PROTOCOL} to {PROTOCOL}); restart the agent to update its host",
            reg.protocol
        );
    }
    let stream = tokio::time::timeout(
        Duration::from_secs(3),
        TcpStream::connect(("127.0.0.1", reg.port)),
    )
    .await
    .map_err(|_| anyhow!("the agent host did not answer"))??;
    let _ = stream.set_nodelay(true);
    let (r, mut w) = stream.into_split();
    let mut hello = json!({ "hello": PROTOCOL, "secret": reg.secret });
    if let Some(f) = from {
        hello["from"] = json!(f);
    }
    w.write_all(format!("{hello}\n").as_bytes()).await?;
    let mut lines = BufReader::new(r).lines();
    let welcome = tokio::time::timeout(Duration::from_secs(5), lines.next_line())
        .await
        .map_err(|_| anyhow!("the agent host did not welcome us"))??
        .and_then(|l| parse(&l))
        .filter(|v| v.get("welcome").is_some())
        .ok_or_else(|| anyhow!("the agent host refused the connection"))?;
    let child_pid = welcome
        .get("child_pid")
        .and_then(|p| p.as_u64())
        .map(|p| p as u32)
        .or(reg.child_pid);
    let from_seq = welcome.get("from").and_then(|f| f.as_u64()).unwrap_or(0);

    let (sock_tx, mut sock_rx) = mpsc::unbounded_channel::<String>();
    let (stdin_tx, mut stdin_rx) = mpsc::channel::<String>(256);
    let (stdout_tx, stdout_rx) = mpsc::channel::<String>(1024);
    let (stderr_tx, stderr_rx) = mpsc::channel::<String>(256);
    let (exit_tx, exit_rx) = oneshot::channel::<Option<i32>>();
    let last = Arc::new(AtomicU64::new(from_seq));
    let detached = Arc::new(AtomicBool::new(false));
    let control = HostControl {
        tx: sock_tx.clone(),
        last: last.clone(),
        detached: detached.clone(),
    };

    // Socket writer.
    tokio::spawn(async move {
        while let Some(l) = sock_rx.recv().await {
            if l == CLOSE {
                break;
            }
            if w.write_all(l.as_bytes()).await.is_err() || w.write_all(b"\n").await.is_err() {
                break;
            }
        }
        let _ = w.shutdown().await;
    });
    // The runtime's stdin, through the host.
    {
        let sock_tx = sock_tx.clone();
        tokio::spawn(async move {
            while let Some(line) = stdin_rx.recv().await {
                if line.contains('\n') || line.contains('\r') || parse(&line).is_none() {
                    tracing::error!("refusing to write a malformed line to the agent");
                    continue;
                }
                if sock_tx.send(json!({ "i": line }).to_string()).is_err() {
                    return;
                }
            }
        });
    }
    // Acknowledge what was handed on, once a second.
    {
        let sock_tx = sock_tx.clone();
        let last = last.clone();
        let detached = detached.clone();
        tokio::spawn(async move {
            let mut sent = from_seq;
            loop {
                tokio::time::sleep(Duration::from_secs(1)).await;
                if detached.load(Ordering::SeqCst) {
                    return;
                }
                let now = last.load(Ordering::SeqCst);
                if now != sent {
                    if sock_tx.send(json!({ "a": now }).to_string()).is_err() {
                        return;
                    }
                    sent = now;
                }
            }
        });
    }
    // The host's lines: open requests first, then the journal, then live.
    {
        let open: Vec<(u64, String)> = welcome
            .get("open")
            .and_then(|o| o.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|x| Some((x.get("s")?.as_u64()?, x.get("o")?.as_str()?.to_owned())))
                    .collect()
            })
            .unwrap_or_default();
        let sock_tx = sock_tx.clone();
        tokio::spawn(async move {
            for (_, line) in open {
                if stdout_tx.send(line).await.is_err() {
                    return;
                }
            }
            let mut exit_tx = Some(exit_tx);
            while let Ok(Some(line)) = lines.next_line().await {
                let Some(v) = parse(&line) else { continue };
                if let (Some(q), Some(o)) = (
                    v.get("s").and_then(|s| s.as_u64()),
                    v.get("o").and_then(|o| o.as_str()),
                ) {
                    if stdout_tx.send(o.to_owned()).await.is_err() {
                        return;
                    }
                    last.store(q, Ordering::SeqCst);
                } else if let Some(e) = v.get("e").and_then(|e| e.as_str()) {
                    let _ = stderr_tx.try_send(e.to_owned());
                } else if let Some(x) = v.get("x") {
                    let _ = sock_tx.send(json!({ "bye": 1 }).to_string());
                    let _ = sock_tx.send(CLOSE.to_owned());
                    if let Some(tx) = exit_tx.take() {
                        let _ = tx.send(x.as_i64().map(|c| c as i32));
                    }
                    return;
                }
            }
            // The socket closed without an exit: the host is gone, unless
            // we let go on purpose.
            if !detached.load(Ordering::SeqCst) {
                if let Some(tx) = exit_tx.take() {
                    let _ = tx.send(None);
                }
            }
        });
    }
    Ok(HostConn {
        stdin_tx,
        stdout_rx,
        stderr_rx,
        exit_rx,
        control,
        child_pid,
        welcome,
        registry: reg,
    })
}

/// The binary a host runs from: this node's binary, copied once per
/// version under `<data>/hosts/bin/` (§H-1: the updater renames the node's
/// own binary, which a running host would hold).
pub fn host_exe(data_dir: &Path, version: &str) -> Result<PathBuf> {
    let me = std::env::current_exe().context("finding this binary")?;
    let ext = me
        .extension()
        .map(|e| format!(".{}", e.to_string_lossy()))
        .unwrap_or_default();
    // Size and time in the name: a rebuilt binary of the same version
    // (development) gets its own copy.
    let meta = std::fs::metadata(&me)?;
    let stamp = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let dir = data_dir.join("hosts").join("bin");
    let target = dir.join(format!("aspen-{version}-{:x}{stamp:x}{ext}", meta.len()));
    if target.is_file() {
        return Ok(target);
    }
    std::fs::create_dir_all(&dir)?;
    let tmp = dir.join(format!(".aspen-{version}-{}{ext}", std::process::id()));
    std::fs::copy(&me, &tmp).with_context(|| format!("copying {}", me.display()))?;
    std::fs::rename(&tmp, &target).or_else(|e| {
        // Another start copied it first.
        let _ = std::fs::remove_file(&tmp);
        if target.is_file() {
            Ok(())
        } else {
            Err(e)
        }
    })?;
    Ok(target)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_claude_rule_pairs_requests_and_answers() {
        let req =
            r#"{"type":"control_request","request_id":"r1","request":{"subtype":"can_use_tool"}}"#;
        assert_eq!(opens(RequestRule::Claude, req).as_deref(), Some("r1"));
        let ans = r#"{"type":"control_response","response":{"subtype":"success","request_id":"r1","response":{}}}"#;
        assert_eq!(answers(RequestRule::Claude, ans).as_deref(), Some("r1"));
        let cancel = r#"{"type":"control_cancel_request","request_id":"r1"}"#;
        assert_eq!(
            withdraws(RequestRule::Claude, cancel).as_deref(),
            Some("r1")
        );
        assert!(opens(RequestRule::Claude, r#"{"type":"assistant"}"#).is_none());
    }

    #[test]
    fn the_jsonrpc_rule_pairs_requests_and_answers() {
        assert_eq!(
            opens(
                RequestRule::JsonRpc,
                r#"{"id":7,"method":"item/approve","params":{}}"#
            )
            .as_deref(),
            Some("7")
        );
        assert!(opens(
            RequestRule::JsonRpc,
            r#"{"method":"turn/started","params":{}}"#
        )
        .is_none());
        assert_eq!(
            answers(RequestRule::JsonRpc, r#"{"id":7,"result":{}}"#).as_deref(),
            Some("7")
        );
        assert!(answers(RequestRule::JsonRpc, r#"{"id":8,"method":"x"}"#).is_none());
        // ACP: the agent gives up on a request it made.
        assert_eq!(
            withdraws(
                RequestRule::JsonRpc,
                r#"{"jsonrpc":"2.0","method":"$/cancel_request","params":{"requestId":7}}"#
            )
            .as_deref(),
            Some("7")
        );
        assert!(withdraws(
            RequestRule::JsonRpc,
            r#"{"method":"session/update","params":{}}"#
        )
        .is_none());
    }

    #[test]
    fn partial_deltas_are_transient() {
        let kinds = vec!["stream_event".to_string()];
        assert!(transient(&kinds, r#"{"type":"stream_event","event":{}}"#));
        assert!(!transient(
            &kinds,
            r#"{"type":"assistant","note":"stream_event"}"#
        ));
    }
}
