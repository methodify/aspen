//! Side copies: a fork of an agent's transcript that is saved nowhere and
//! answers over several turns (w-2cbe). The agent can be working, idle, or
//! stopped, and nothing of it changes.
//!
//! This is the mechanism only. Who may open one, what it's told, and what is
//! kept of the answers belong to the feature that uses it, such as
//! `consult.rs`. A feature says in [`Spec`] what a copy may use beyond
//! reading files, and gives its copies a `purpose`, so that one feature's
//! ids mean nothing to another.
//!
//! What a copy can always do is read: files in the agent's repository, and
//! the transcripts of that repository's sessions, so it can look up what a
//! compaction left out. It has no shell, no writes, and no bus. Files that
//! usually hold secrets are refused ([`SECRET`]). MCP tools are refused
//! unless `Spec::allow` names them, or they're Aspen's own that only read
//! (`Spec::aspen`, copytools.rs).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Result};
use aspen_core::Harness;
use serde_json::{json, Map, Value};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::sync::Mutex;

use crate::node::NodeInner;

/// How long a copy waits for the next question.
pub const IDLE: Duration = Duration::from_secs(15 * 60);
/// How long one answer may take. Past it everything the copy read is lost,
/// and a copy with a lot of context takes minutes.
pub const ANSWER: Duration = Duration::from_secs(10 * 60);
/// The most copies open on a node, whatever they're for.
const MOST: usize = 6;
/// Of those, for other people: a person's own questions still find room.
const MOST_OUTSIDE: usize = 3;

/// Files a copy may not read or find by search, even in the repository.
const SECRET: &[&str] = &[
    ".env",
    ".env.*",
    "*.pem",
    "*.key",
    "*.pfx",
    "*.p12",
    "id_rsa*",
    "id_ed25519*",
    "id_ecdsa*",
    ".netrc",
    ".npmrc",
    ".pgpass",
    ".git-credentials",
    "credentials.json",
];

/// Whether a relative, `/`-separated path is of a file that usually holds
/// secrets, or in a folder named like one.
pub(crate) fn secret(path: &str) -> bool {
    path.split('/').any(|part| {
        let part = part.to_lowercase();
        SECRET.iter().any(|p| match p.strip_prefix('*') {
            Some(end) => part.ends_with(end),
            None => match p.strip_suffix('*') {
                Some(start) => part.starts_with(start),
                None => part == *p,
            },
        })
    })
}

/// What a feature opens a copy with.
pub struct Spec<'a> {
    /// The feature: `consult`.
    pub purpose: &'static str,
    /// Who may go on with it, as the feature names them.
    pub owner: &'a str,
    /// The MCP tools it may use: `server` for all of a server's, or
    /// `server/tool` for one. Empty for none.
    pub allow: &'a [String],
    /// Aspen's own server for this copy (copytools.rs).
    pub aspen: Option<crate::copytools::Server>,
    /// It answers another person (asking.rs): it can't read the
    /// transcripts of the repository's sessions, and [`MOST_OUTSIDE`] apply.
    pub outside: bool,
}

/// An agent a copy can be made of: what is known before one is opened.
pub struct Source {
    pub agent: String,
    pub repo: PathBuf,
    session: String,
    pub transcript: PathBuf,
    /// The context it holds, in tokens: about what the first question reads.
    pub tokens: Option<u64>,
    /// The model of its last answer, which the copy runs on.
    pub model: Option<String>,
    /// The total the runtime had saved for it: a fork counts on from there.
    saved_cost: Option<f64>,
    extra_args: Vec<String>,
}

impl Source {
    /// The servers a copy could be allowed to use.
    pub fn servers(&self) -> Vec<String> {
        offered(configured(&self.repo, &self.extra_args))
    }
}

/// One call of an MCP tool in an answer, for the record.
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Use {
    /// `server/tool`.
    pub tool: String,
    /// What it was called with, in short.
    pub about: String,
    /// Why it returned nothing, in short.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refused: Option<String>,
}
/// How much of a call's arguments, and of a refusal, is kept, and how many
/// calls.
const USE_KEPT: usize = 160;
const USES_MOST: usize = 200;

/// One answer, and what it used.
pub struct Answer {
    pub text: String,
    pub asked: u32,
    pub tokens_new: u64,
    pub tokens_cached: u64,
    pub tokens_out: u64,
    /// How often the model was asked for this answer: once, and again after
    /// each round of look-ups. Each time it reads the whole context.
    pub rounds: u64,
    /// The model that answered, as the runtime says.
    pub model: Option<String>,
    /// What the runtime says it cost.
    pub cost: Option<f64>,
}

pub struct Side {
    pub agent: String,
    purpose: &'static str,
    owner: String,
    outside: bool,
    child: tokio::process::Child,
    out: tokio::io::Lines<BufReader<tokio::process::ChildStdout>>,
    err: Arc<std::sync::Mutex<String>>,
    used: Instant,
    asked: u32,
    /// The runtime's running total before the next question.
    total: Option<f64>,
    /// The MCP servers it was started with. The file can hold their
    /// credentials, so it goes with the copy.
    servers: Option<PathBuf>,
    /// Its right to Aspen's own tools, which ends with it.
    pass: Option<crate::copytools::Pass>,
}

impl Drop for Side {
    fn drop(&mut self) {
        let _ = self.child.start_kill();
        if self.outside {
            OUTSIDE.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
        }
        if let Some(p) = self.servers.take() {
            let _ = std::fs::remove_file(p);
        }
    }
}

/// Whether a copy that answers another person is open here.
pub fn answers_others() -> bool {
    OUTSIDE.load(std::sync::atomic::Ordering::SeqCst) > 0
}

type Sides = Mutex<HashMap<String, Arc<Mutex<Side>>>>;
/// How many open copies answer another person. A copy that is answering
/// holds its lock, so this can't be read from the copies.
static OUTSIDE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
fn sides() -> &'static Sides {
    static S: OnceLock<Sides> = OnceLock::new();
    S.get_or_init(Default::default)
}

/// Look up an agent on this node to copy.
pub async fn source(inner: &Arc<NodeInner>, agent: &str) -> Result<Source> {
    let row = inner
        .store
        .agents()?
        .into_iter()
        .find(|a| a.name == agent)
        .ok_or_else(|| match inner.moved_to(agent) {
            Some(to) => anyhow!("@{agent} moved to {to}; ask it there"),
            None => anyhow!("no agent named @{agent} on {}", inner.node_name()),
        })?;
    if row.harness != Harness::Claude {
        bail!(
            "@{agent} runs on {}; only Claude agents can be asked through a side copy",
            row.harness.as_str()
        );
    }
    let session = row
        .session_id
        .clone()
        .filter(|_| !row.fork_pending)
        .ok_or_else(|| anyhow!("@{agent} has no conversation yet"))?;
    let transcript = aspen_claude::transcript::transcript_path(&row.repo, &session);
    if !transcript.exists() {
        bail!(
            "@{agent}'s conversation isn't on {}'s disk",
            inner.node_name()
        );
    }
    let t = transcript.clone();
    let (tokens, model) = tokio::task::spawn_blocking(move || last_usage(&t)).await?;
    let (store, repo, sid) = (
        inner.store_for(row.harness),
        row.repo.clone(),
        session.clone(),
    );
    let saved_cost = tokio::task::spawn_blocking(move || store.saved_cost(&repo, &sid)).await?;
    Ok(Source {
        agent: agent.to_owned(),
        extra_args: crate::settings::split_args("", row.extra_args.as_deref()).unwrap_or_default(),
        repo: row.repo,
        session,
        transcript,
        tokens,
        model,
        saved_cost,
    })
}

/// Open a copy of `src`. Returns its id.
pub async fn open(inner: &Arc<NodeInner>, src: &Source, spec: Spec<'_>) -> Result<String> {
    let id = format!(
        "c-{}",
        aspen_wire::random::<4>()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
    );
    let bin = inner
        .adapter(Harness::Claude)
        .map(|a| a.binary().to_owned())
        .unwrap_or_else(|| "claude".into());
    let mut all = sides().lock().await;
    if all.len() >= MOST {
        bail!(
            "{} side copies are open on {}, the most it runs; close one, or wait",
            all.len(),
            inner.node_name()
        );
    }
    // Counted under the lock on `all`; it goes down when a copy is dropped.
    if spec.outside && OUTSIDE.load(std::sync::atomic::Ordering::SeqCst) >= MOST_OUTSIDE {
        bail!(
            "{MOST_OUTSIDE} side copies answer other people on {}, the most it runs; wait for one to close",
            inner.node_name()
        );
    }
    let mut allow = spec.allow.to_vec();
    let (own, pass) = match spec.aspen {
        Some(s) => (Some(s.config), Some(s.pass)),
        None => (None, None),
    };
    let servers = if allow.is_empty() && own.is_none() {
        None
    } else {
        let mut found = pick(&configured(&src.repo, &src.extra_args), spec.allow)?;
        if let Some(c) = own {
            found["mcpServers"][ASPEN] = c;
            allow.retain(|a| a.split('/').next() != Some(ASPEN));
            allow.extend(crate::copytools::TOOLS.map(|t| format!("{ASPEN}/{t}")));
        }
        let dir = inner
            .data_dir
            .as_deref()
            .ok_or_else(|| anyhow!("no data folder"))?
            .join("side");
        Some(write_private(&dir, &id, &found)?)
    };
    let mut cmd = crate::gitstate::quiet_command(&bin);
    cmd.current_dir(&src.repo)
        .args(args(src, servers.as_deref(), &allow, spec.outside))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (k, _) in std::env::vars() {
        if k.starts_with("ASPEN_") || k == "CLAUDECODE" || k == "CLAUDE_CODE_ENTRYPOINT" {
            cmd.env_remove(k);
        }
    }
    let mut child = match tokio::process::Command::from(cmd)
        .kill_on_drop(true)
        .spawn()
    {
        Ok(c) => c,
        Err(e) => {
            if let Some(p) = servers {
                let _ = std::fs::remove_file(p);
            }
            bail!("the side copy didn't start: {e}");
        }
    };
    let out = BufReader::new(child.stdout.take().expect("piped")).lines();
    let err = Arc::new(std::sync::Mutex::new(String::new()));
    if let Some(mut e) = child.stderr.take() {
        let keep = err.clone();
        tokio::spawn(async move {
            let mut b = [0u8; 4096];
            while let Ok(n) = e.read(&mut b).await {
                if n == 0 {
                    break;
                }
                let mut k = keep.lock().unwrap();
                if k.len() < 16 * 1024 {
                    k.push_str(&String::from_utf8_lossy(&b[..n]));
                }
            }
        });
    }
    if spec.outside {
        OUTSIDE.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }
    let side = Arc::new(Mutex::new(Side {
        agent: src.agent.clone(),
        purpose: spec.purpose,
        owner: spec.owner.to_owned(),
        outside: spec.outside,
        child,
        out,
        err,
        used: Instant::now(),
        asked: 0,
        total: src.saved_cost,
        servers,
        pass,
    }));
    all.insert(id.clone(), side.clone());
    drop(all);
    // Closed once nobody has asked it anything for a while. A copy that is
    // answering holds its lock, so it isn't idle.
    let (id2, weak) = (id.clone(), Arc::downgrade(&side));
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(30)).await;
            let Some(s) = weak.upgrade() else { break };
            let idle = s
                .try_lock()
                .map(|c| c.used.elapsed() >= IDLE)
                .unwrap_or(false);
            if idle {
                sides().lock().await.remove(&id2);
                break;
            }
        }
    });
    Ok(id)
}

/// An open copy, for the feature and owner that opened it.
async fn own(purpose: &str, owner: &str, id: &str) -> Result<Arc<Mutex<Side>>> {
    let gone = || {
        anyhow!("that side copy is closed (it waits 15 minutes for a question); leave out `copy` to open a new one")
    };
    let side = sides().lock().await.get(id).cloned().ok_or_else(gone)?;
    let theirs = {
        let s = side.lock().await;
        s.owner == owner && s.purpose == purpose
    };
    theirs.then_some(side).ok_or_else(gone)
}

/// Ask an open copy. Returns its agent and the answer. A copy that fails to
/// answer is closed. `uses` gets the MCP tools it called, also then.
pub async fn ask(
    purpose: &str,
    owner: &str,
    id: &str,
    text: &str,
    uses: &mut Vec<Use>,
) -> Result<(String, Answer)> {
    let side = own(purpose, owner, id).await?;
    let mut c = side.lock().await;
    if let Some(p) = &c.pass {
        p.next_answer();
    }
    let mut seen = Seen::default();
    let got = tokio::time::timeout(ANSWER, turn(&mut c, text, &mut seen)).await;
    *uses = std::mem::take(&mut seen.uses);
    let got = match got {
        Ok(r) => r,
        Err(_) => Err(anyhow!(
            "no answer in {} minutes; the copy is closed",
            ANSWER.as_secs() / 60
        )),
    };
    let r = match got {
        Ok(r) => r,
        Err(e) => {
            drop(c);
            sides().lock().await.remove(id);
            return Err(e);
        }
    };
    c.used = Instant::now();
    c.asked += 1;
    let total = r["total_cost_usd"].as_f64();
    let cost = total.map(|t| crate::turn_cost::cost_of(t, c.total));
    c.total = total.or(c.total);
    let n = |k: &str| r["usage"][k].as_u64().unwrap_or(0);
    Ok((
        c.agent.clone(),
        Answer {
            text: r["result"].as_str().unwrap_or("").trim().to_owned(),
            asked: c.asked,
            tokens_new: n("input_tokens") + n("cache_creation_input_tokens"),
            tokens_cached: n("cache_read_input_tokens"),
            tokens_out: n("output_tokens"),
            rounds: seen.ids.len() as u64,
            model: seen.model,
            cost,
        },
    ))
}

pub async fn close(purpose: &str, owner: &str, id: &str) -> Result<()> {
    own(purpose, owner, id).await?;
    sides().lock().await.remove(id);
    Ok(())
}

/// Close the copies of a feature whose owner `old` picks. One that is
/// answering holds its lock and is left alone: whoever asked it calls this
/// again after the answer.
pub async fn end(purpose: &str, old: impl Fn(&str) -> bool) {
    sides().lock().await.retain(|_, side| {
        side.try_lock()
            .map_or(true, |s| s.purpose != purpose || !old(&s.owner))
    });
}

/// What the frames before a `result` said.
#[derive(Default)]
struct Seen {
    ids: std::collections::BTreeSet<String>,
    model: Option<String>,
    uses: Vec<Use>,
    /// Which of `uses` each call is, by its id.
    calls: HashMap<String, usize>,
}

/// `mcp__ide__get_code` as `ide/get_code`. None for the runtime's own.
fn mcp_name(tool: &str) -> Option<String> {
    let rest = tool.strip_prefix("mcp__")?;
    Some(match rest.split_once("__") {
        Some((s, t)) => format!("{s}/{t}"),
        None => rest.to_owned(),
    })
}

fn short(t: &str) -> String {
    let t = t.split_whitespace().collect::<Vec<_>>().join(" ");
    match t.char_indices().nth(USE_KEPT) {
        Some((i, _)) => format!("{}…", &t[..i]),
        None => t,
    }
}

impl Seen {
    fn take(&mut self, v: &Value) {
        let m = &v["message"];
        for b in m["content"].as_array().into_iter().flatten() {
            let id = |k: &str| b[k].as_str().unwrap_or("").to_owned();
            if b["type"] == "tool_use" && self.uses.len() < USES_MOST {
                if let Some(tool) = mcp_name(b["name"].as_str().unwrap_or("")) {
                    self.calls.insert(id("id"), self.uses.len());
                    let about = match b["input"].as_object() {
                        Some(o) if !o.is_empty() => short(&b["input"].to_string()),
                        _ => String::new(),
                    };
                    self.uses.push(Use {
                        tool,
                        about,
                        refused: None,
                    });
                }
            } else if b["type"] == "tool_result" && b["is_error"] == true {
                if let Some(i) = self.calls.get(&id("tool_use_id")) {
                    let c = &b["content"];
                    let text = c.as_str().or_else(|| c[0]["text"].as_str());
                    self.uses[*i].refused = Some(short(text.unwrap_or("no reason given")));
                }
            }
        }
        if v["type"] != "assistant" {
            return;
        }
        if let Some(model) = m["model"].as_str().filter(|m| !m.starts_with('<')) {
            self.model = Some(model.to_owned());
            // One answer comes as a frame for each of its blocks.
            self.ids.insert(m["id"].as_str().unwrap_or("").to_owned());
        }
    }
}

/// One user line in, and the `result` frame out.
async fn turn(c: &mut Side, text: &str, seen: &mut Seen) -> Result<Value> {
    let line = json!({ "type": "user", "message": { "role": "user", "content": text } });
    let ended = |c: &Side| {
        let e = c.err.lock().unwrap().clone();
        let why = e.lines().rev().find(|l| !l.trim().is_empty());
        anyhow!(
            "the side copy ended: {}",
            why.unwrap_or("it gave no reason").trim()
        )
    };
    let stdin = c.child.stdin.as_mut().ok_or_else(|| anyhow!("closed"))?;
    if stdin
        .write_all(format!("{line}\n").as_bytes())
        .await
        .is_err()
        || stdin.flush().await.is_err()
    {
        tokio::time::sleep(Duration::from_millis(200)).await;
        return Err(ended(c));
    }
    while let Some(l) = c.out.next_line().await? {
        let Ok(v) = serde_json::from_str::<Value>(&l) else {
            continue;
        };
        if v["type"] == "result" {
            if v["is_error"] == true {
                bail!(
                    "the side copy couldn't answer: {}",
                    v["result"].as_str().unwrap_or("no reason given")
                );
            }
            return Ok(v);
        }
        seen.take(&v);
    }
    tokio::time::sleep(Duration::from_millis(200)).await;
    Err(ended(c))
}

// ------------------------------------------------------------ what it may use

/// The runtime's own tools that a copy doesn't have. `--tools` already makes
/// it refuse them. But a resumed conversation keeps the definitions that it
/// began with, and the copy reads them again in every round (w-bfdb): naming
/// them here takes them out. One that's missing here is refused all the same.
const HIDDEN: &[&str] = &[
    "Agent",
    "AskUserQuestion",
    "Bash",
    "CronCreate",
    "CronDelete",
    "CronList",
    "Edit",
    "EnterPlanMode",
    "EnterWorktree",
    "ExitPlanMode",
    "ExitWorktree",
    "LSP",
    "ListAgents",
    "ListMcpResourcesTool",
    "Monitor",
    "NotebookEdit",
    "PowerShell",
    "PushNotification",
    "ReadMcpResourceDirTool",
    "ReadMcpResourceTool",
    "RemoteTrigger",
    "ReportFindings",
    "ScheduleWakeup",
    "SendMessage",
    "Skill",
    "TaskStop",
    "ToolSearch",
    "WebFetch",
    "WebSearch",
    "Workflow",
    "Write",
];

/// The settings a copy starts with: what it may not read, and the tools it
/// isn't shown.
fn settings() -> String {
    let deny: Vec<String> = SECRET
        .iter()
        .map(|p| format!("Read(**/{p})"))
        .chain(HIDDEN.iter().map(|t| t.to_string()))
        .collect();
    json!({ "permissions": { "deny": deny } }).to_string()
}

fn args(src: &Source, servers: Option<&Path>, allow: &[String], outside: bool) -> Vec<String> {
    let history = src.transcript.parent().unwrap_or(Path::new("."));
    let mut a: Vec<String> = [
        "-p",
        "--resume",
        &src.session,
        "--fork-session",
        "--no-session-persistence",
        "--restricted",
        "--strict-mcp-config",
        "--tools",
        "Read,Grep,Glob",
        "--settings",
        &settings(),
        "--input-format",
        "stream-json",
        "--output-format",
        "stream-json",
        "--verbose",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    if !outside {
        a.push(format!("--add-dir={}", history.to_string_lossy()));
    }
    if let Some(p) = servers {
        // A tool that isn't named here is refused: nobody is there to ask.
        let named: Vec<String> = allow.iter().map(|t| tool_name(t)).collect();
        a.push(format!("--mcp-config={}", p.to_string_lossy()));
        a.push(format!("--allowedTools={}", named.join(",")));
    }
    if let Some(m) = &src.model {
        a.extend(["--model".to_owned(), m.clone()]);
    }
    a
}

/// `ide` as `mcp__ide`, and `ide/get_code` as `mcp__ide__get_code`: how the
/// runtime names them.
fn tool_name(entry: &str) -> String {
    let safe = |s: &str| -> String {
        s.chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                    c
                } else {
                    '_'
                }
            })
            .collect()
    };
    match entry.split_once('/') {
        Some((s, t)) => format!("mcp__{}__{}", safe(s), safe(t)),
        None => format!("mcp__{}", safe(entry)),
    }
}

/// An allowlist as it's kept: trimmed, each once, and one tool of a server
/// dropped when the whole server is there.
pub fn tidy(list: &[String]) -> Result<Vec<String>> {
    let mut out: Vec<String> = Vec::new();
    for e in list.iter().map(|e| e.trim()) {
        let (server, tool) = match e.split_once('/') {
            Some((s, t)) => (s, Some(t)),
            None => (e, None),
        };
        let bad = |s: &str| s.is_empty() || s.contains([',', '*', '(', ')']) || s.len() > 200;
        if bad(server) || tool.is_some_and(bad) {
            bail!("{e:?} isn't a server, or a server and a tool as server/tool");
        }
        if !out.iter().any(|o| o == e) {
            out.push(e.to_owned());
        }
    }
    let whole: Vec<String> = out.iter().filter(|e| !e.contains('/')).cloned().collect();
    out.retain(|e| {
        e.split_once('/')
            .is_none_or(|(s, _)| !whole.iter().any(|w| w == s))
    });
    out.sort();
    Ok(out)
}

/// The MCP servers the agent's runtime would start with, by name: the
/// person's, the repository's `.mcp.json`, the person's for this repository,
/// and the agent's own `--mcp-config`. A later one replaces an earlier one.
/// A plugin's servers aren't here.
fn configured(repo: &Path, extra_args: &[String]) -> Map<String, Value> {
    let read = |p: &Path| -> Value {
        std::fs::read(p)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or(Value::Null)
    };
    let mut all = Map::new();
    let mut add = |v: &Value| {
        if let Some(m) = v.get("mcpServers").and_then(|m| m.as_object()) {
            all.extend(m.clone());
        }
    };
    let mine = claude_json().map(|p| read(&p)).unwrap_or(Value::Null);
    add(&mine);
    add(&read(&repo.join(".mcp.json")));
    if let Some(p) = mine
        .get("projects")
        .and_then(|p| p.get(repo.to_string_lossy().as_ref()))
    {
        add(p);
    }
    let mut it = extra_args.iter().peekable();
    while let Some(a) = it.next() {
        let mut given: Vec<&str> = Vec::new();
        if let Some(v) = a.strip_prefix("--mcp-config=") {
            given.push(v);
        } else if a == "--mcp-config" {
            while let Some(v) = it.next_if(|v| !v.starts_with('-')) {
                given.push(v);
            }
        }
        for v in given {
            match serde_json::from_str::<Value>(v) {
                Ok(j) => add(&j),
                Err(_) => add(&read(&repo.join(v))),
            }
        }
    }
    all
}

/// The servers a side copy of this agent could be allowed to use. Not a
/// plugin's or a claude.ai connector, whose settings aren't on disk here,
/// and not one called `ide`: Claude keeps that name for an editor.
pub fn usable(repo: &Path, extra_args: Option<&str>) -> Vec<String> {
    let flags = crate::settings::split_args("", extra_args).unwrap_or_default();
    offered(configured(repo, &flags))
}

/// Aspen's own server has this name in a copy, as it has in an agent.
const ASPEN: &str = "aspen";

fn offered(all: Map<String, Value>) -> Vec<String> {
    all.into_iter()
        .map(|(k, _)| k)
        .filter(|k| k != "ide" && k != ASPEN)
        .collect()
}

/// Where Claude keeps a person's own servers.
fn claude_json() -> Option<PathBuf> {
    if let Some(d) = std::env::var_os("CLAUDE_CONFIG_DIR") {
        return Some(PathBuf::from(d).join(".claude.json"));
    }
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(|h| PathBuf::from(h).join(".claude.json"))
}

/// The servers an allowlist names, and no others.
fn pick(all: &Map<String, Value>, allow: &[String]) -> Result<Value> {
    let mut m = Map::new();
    for e in allow {
        let name = e.split('/').next().unwrap_or(e);
        let Some(c) = all.get(name) else {
            bail!(
                "this agent's side copies may use the MCP server {name:?}, but it isn't in the \
                 agent's own settings; a plugin's servers and claude.ai connectors can't be used. \
                 Change it in the agent's mcp menu"
            );
        };
        m.insert(name.to_owned(), c.clone());
    }
    Ok(json!({ "mcpServers": m }))
}

/// Write a file only this account can read.
fn write_private(dir: &Path, id: &str, v: &Value) -> Result<PathBuf> {
    use std::io::Write;
    std::fs::create_dir_all(dir)?;
    let p = dir.join(format!("{id}.json"));
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    o.open(&p)?.write_all(v.to_string().as_bytes())?;
    Ok(p)
}

/// At start: remove what a node that stopped suddenly left behind.
pub fn clean(data_dir: &Path) {
    let _ = std::fs::remove_dir_all(data_dir.join("side"));
}

/// The context an agent holds, in tokens, and its model, from the last
/// answer in its transcript.
fn last_usage(transcript: &Path) -> (Option<u64>, Option<String>) {
    use std::io::{Read, Seek, SeekFrom};
    let Ok(mut f) = std::fs::File::open(transcript) else {
        return (None, None);
    };
    let len = f.metadata().map(|m| m.len()).unwrap_or(0);
    let _ = f.seek(SeekFrom::Start(len.saturating_sub(4 * 1024 * 1024)));
    let mut b = Vec::new();
    let _ = f.read_to_end(&mut b);
    for line in String::from_utf8_lossy(&b).lines().rev() {
        if !line.contains("\"usage\"") {
            continue;
        }
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if v["type"] != "assistant" || v["isSidechain"] == true {
            continue;
        }
        let Some(model) = v["message"]["model"]
            .as_str()
            .filter(|m| m.starts_with("claude"))
        else {
            continue;
        };
        let u = &v["message"]["usage"];
        let tokens = [
            "input_tokens",
            "cache_read_input_tokens",
            "cache_creation_input_tokens",
        ]
        .iter()
        .map(|k| u[*k].as_u64().unwrap_or(0))
        .sum();
        return (Some(tokens), Some(model.to_owned()));
    }
    (None, None)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// An open copy that says nothing.
    pub(crate) async fn opened(purpose: &'static str, owner: &str, id: &str) {
        let me = std::env::current_exe().unwrap();
        let mut cmd = crate::gitstate::quiet_command(me.to_str().unwrap());
        cmd.arg("--list")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let mut child = tokio::process::Command::from(cmd)
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let out = BufReader::new(child.stdout.take().unwrap()).lines();
        let side = Side {
            agent: "x@r".into(),
            purpose,
            owner: owner.to_owned(),
            outside: false,
            child,
            out,
            err: Default::default(),
            used: Instant::now(),
            asked: 1,
            total: None,
            servers: None,
            pass: None,
        };
        let side = Arc::new(Mutex::new(side));
        sides().lock().await.insert(id.to_owned(), side);
    }

    /// Hold an open copy as an answer does. None when it's closed.
    pub(crate) async fn answering(id: &str) -> Option<tokio::sync::OwnedMutexGuard<Side>> {
        let side = sides().lock().await.get(id).cloned()?;
        Some(side.lock_owned().await)
    }

    fn src(model: Option<&str>) -> Source {
        Source {
            agent: "why@web".into(),
            repo: "/r".into(),
            session: "s1".into(),
            transcript: "/h/s1.jsonl".into(),
            tokens: None,
            model: model.map(str::to_owned),
            saved_cost: None,
            extra_args: vec![],
        }
    }
    fn list(l: &[&str]) -> Vec<String> {
        l.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn a_copy_can_only_read_and_is_never_saved() {
        let a = args(&src(Some("claude-x")), None, &[], false);
        let after = |k: &str| a[a.iter().position(|x| x == k).unwrap() + 1].clone();
        assert_eq!(after("--resume"), "s1");
        assert_eq!(after("--tools"), "Read,Grep,Glob");
        assert_eq!(after("--model"), "claude-x");
        for k in [
            "--fork-session",
            "--no-session-persistence",
            "--restricted",
            "--strict-mcp-config",
            "--add-dir=/h",
        ] {
            assert!(a.iter().any(|x| x == k), "{k}");
        }
        assert!(!a.iter().any(|x| x.starts_with("--allowedTools")));
        assert!(!a.iter().any(|x| x.starts_with("--mcp-config")));
        let s: Value = serde_json::from_str(&after("--settings")).unwrap();
        let deny = s["permissions"]["deny"].as_array().unwrap();
        assert!(deny.contains(&json!("Read(**/.env)")));
        assert!(deny.contains(&json!("Read(**/*.pem)")));
        assert!(deny.contains(&json!("Write")));
        for has in ["Read", "Grep", "Glob"] {
            assert!(!deny.contains(&json!(has)), "{has}");
        }
        let other = args(&src(None), None, &[], true);
        assert!(!other.iter().any(|x| x == "--model"));
        // For another person, not the transcripts of the repository either.
        assert!(!other.iter().any(|x| x.starts_with("--add-dir")));
    }

    /// Stands in for the API on this machine: keeps each request, and answers
    /// "ok".
    fn stand_in() -> (u16, Arc<std::sync::Mutex<Vec<Value>>>) {
        use std::io::{BufRead, Read, Write};
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let (port, got) = (l.local_addr().unwrap().port(), Arc::default());
        let keep: Arc<std::sync::Mutex<Vec<Value>>> = Arc::clone(&got);
        std::thread::spawn(move || {
            for c in l.incoming().flatten() {
                let keep = keep.clone();
                std::thread::spawn(move || {
                    let mut r = std::io::BufReader::new(c);
                    let (mut head, mut len) = (String::new(), 0);
                    loop {
                        let mut line = String::new();
                        if r.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                            break;
                        }
                        if let Some(n) = line.to_lowercase().strip_prefix("content-length:") {
                            len = n.trim().parse().unwrap_or(0);
                        }
                        head.push_str(&line);
                    }
                    let mut body = vec![0; len];
                    let _ = r.read_exact(&mut body);
                    let first = head.lines().next().unwrap_or("").to_owned();
                    let mut c = r.into_inner();
                    if !first.contains("/messages") || first.contains("count_tokens") {
                        let _ = c.write_all(
                            b"HTTP/1.1 404 No\r\ncontent-length: 0\r\nconnection: close\r\n\r\n",
                        );
                        return;
                    }
                    let q: Value = serde_json::from_slice(&body).unwrap_or_default();
                    let mut out = String::from(
                        "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\n",
                    );
                    for e in [
                        json!({ "type": "message_start", "message": { "id": "msg_1", "type": "message", "role": "assistant", "model": q["model"], "content": [], "stop_reason": null, "stop_sequence": null, "usage": { "input_tokens": 1, "output_tokens": 1 } } }),
                        json!({ "type": "content_block_start", "index": 0, "content_block": { "type": "text", "text": "" } }),
                        json!({ "type": "content_block_delta", "index": 0, "delta": { "type": "text_delta", "text": "ok" } }),
                        json!({ "type": "content_block_stop", "index": 0 }),
                        json!({ "type": "message_delta", "delta": { "stop_reason": "end_turn", "stop_sequence": null }, "usage": { "output_tokens": 1 } }),
                        json!({ "type": "message_stop" }),
                    ] {
                        let name = e["type"].as_str().unwrap();
                        out.push_str(&format!("event: {name}\ndata: {e}\n\n"));
                    }
                    keep.lock().unwrap().push(q);
                    let _ = c.write_all(out.as_bytes());
                });
            }
        });
        (port, got)
    }

    /// Which tools the installed Claude shows a copy. It needs no sign-in.
    /// Run it for a new version of Claude:
    /// `cargo test -p aspen-node --lib shown_only -- --ignored --nocapture`
    #[test]
    #[ignore = "runs the installed Claude"]
    fn it_is_shown_only_the_tools_it_has() {
        use std::io::Write;
        let t = tempfile::tempdir().unwrap();
        let (home, repo) = (t.path().join("home"), t.path().join("repo"));
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&repo).unwrap();
        let (port, got) = stand_in();
        let run = |a: &[String]| -> Vec<Value> {
            got.lock().unwrap().clear();
            let mut c = crate::gitstate::quiet_command("claude");
            c.args(a).current_dir(&repo).env_clear();
            for k in ["PATH", "SystemRoot", "TEMP"] {
                if let Some(v) = std::env::var_os(k) {
                    c.env(k, v);
                }
            }
            let mut c = c
                .env("HOME", &home)
                .env("USERPROFILE", &home)
                .env("ANTHROPIC_BASE_URL", format!("http://127.0.0.1:{port}"))
                .env("ANTHROPIC_API_KEY", "stand-in")
                .env("DISABLE_AUTOUPDATER", "1")
                .env("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "1")
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .unwrap();
            let q = json!({ "type": "user", "message": { "role": "user", "content": "hi" } });
            writeln!(c.stdin.take().unwrap(), "{q}").unwrap();
            let o = c.wait_with_output().unwrap();
            assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stdout));
            let all = got.lock().unwrap();
            let asked = all.iter().find(|q| q["tools"][0].is_object()).unwrap();
            asked["tools"].as_array().unwrap().clone()
        };
        let names = |l: &[Value]| -> Vec<String> {
            l.iter()
                .map(|t| t["name"].as_str().unwrap_or("").to_owned())
                .collect()
        };
        let mut s = src(Some("claude-opus-5-6"));
        s.session = "6f1d0c1e-6c1b-4a51-9d5e-0a4b6f0e7a11".into();
        let first = "-p --input-format stream-json --output-format stream-json --verbose --model claude-opus-5-6 --session-id";
        let mut a: Vec<String> = first.split(' ').map(str::to_owned).collect();
        a.push(s.session.clone());
        let was = run(&a);
        assert!(names(&was).contains(&"Write".to_owned()));
        let now = run(&args(&s, None, &[], true));
        let size = |l: &[Value]| json!(l).to_string().len();
        println!("the agent: {} bytes, {:?}", size(&was), names(&was));
        println!("its copy: {} bytes, {:?}", size(&now), names(&now));
        let more: Vec<String> = names(&now)
            .into_iter()
            .filter(|n| !["Read", "Grep", "Glob", "DeferredToolPlaceholder"].contains(&n.as_str()))
            .collect();
        assert!(more.is_empty(), "add these to HIDDEN: {more:?}");
    }

    #[test]
    fn it_gets_the_mcp_tools_that_are_named_and_no_others() {
        let allow = list(&["ide/get_code", "my docs"]);
        let a = args(&src(None), Some(Path::new("/d/c.json")), &allow, false);
        assert!(a.contains(&"--mcp-config=/d/c.json".to_string()));
        assert!(a.contains(&"--allowedTools=mcp__ide__get_code,mcp__my_docs".to_string()));
        assert!(a.contains(&"--strict-mcp-config".to_string()));

        let all: Map<String, Value> = serde_json::from_value(
            json!({ "ide": { "command": "x" }, "my docs": {}, "mail": { "command": "y" } }),
        )
        .unwrap();
        let p = pick(&all, &allow).unwrap();
        let got: Vec<&String> = p["mcpServers"].as_object().unwrap().keys().collect();
        assert_eq!(got.len(), 2);
        assert!(p["mcpServers"].get("mail").is_none());
        assert!(pick(&all, &list(&["gone"])).is_err());
    }

    #[test]
    fn the_mcp_calls_of_an_answer_are_kept_in_short() {
        let mut s = Seen::default();
        s.take(&json!({ "type": "assistant", "message": { "id": "m1", "model": "claude-x", "content": [
            { "type": "text", "text": "Looking." },
            { "type": "tool_use", "id": "t1", "name": "mcp__aspen__work_get", "input": { "id": "w-1" } },
            { "type": "tool_use", "id": "t2", "name": "Read", "input": { "file_path": "a" } },
            { "type": "tool_use", "id": "t3", "name": "mcp__docs__find", "input": { "q": "é".repeat(900) } },
        ] } }));
        s.take(&json!({ "type": "user", "message": { "content": [
            { "type": "tool_result", "tool_use_id": "t1", "is_error": true, "content": [{ "type": "text", "text": "no such\nitem" }] },
            { "type": "tool_result", "tool_use_id": "t2", "is_error": true, "content": "gone" },
            { "type": "tool_result", "tool_use_id": "t3", "content": "ok" },
        ] } }));
        assert_eq!(s.uses.len(), 2);
        assert_eq!(s.uses[0].tool, "aspen/work_get");
        assert_eq!(s.uses[0].about, r#"{"id":"w-1"}"#);
        assert_eq!(s.uses[0].refused.as_deref(), Some("no such item"));
        assert_eq!(s.uses[1].refused, None);
        assert_eq!(s.uses[1].about.chars().count(), USE_KEPT + 1);
        assert_eq!(s.ids.len(), 1);
    }

    #[test]
    fn an_allowlist_is_tidied() {
        let t = |l: &[&str]| tidy(&list(l));
        assert_eq!(
            t(&["ide/a", " ide/a ", "docs/b", "ide/c"]).unwrap(),
            ["docs/b", "ide/a", "ide/c"]
        );
        assert_eq!(t(&["ide/a", "ide"]).unwrap(), ["ide"]);
        assert!(t(&[]).unwrap().is_empty());
        for bad in ["", "ide/", "/x", "ide/*", "a,Bash", "Bash(ls)"] {
            assert!(t(&[bad]).is_err(), "{bad}");
        }
    }

    #[test]
    fn servers_come_from_the_repository_and_the_agents_own_flags() {
        let d = std::env::temp_dir().join(format!("sidecopy-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(
            d.join(".mcp.json"),
            r#"{"mcpServers":{"zz-ide":{"command":"a"},"zz-db":{"command":"b"}}}"#,
        )
        .unwrap();
        std::fs::write(
            d.join("more.json"),
            r#"{"mcpServers":{"zz-file":{"command":"c"}}}"#,
        )
        .unwrap();
        let flags = list(&[
            "--mcp-config",
            "more.json",
            r#"{"mcpServers":{"zz-ide":{"command":"mine"}}}"#,
            "--model",
            "m",
        ]);
        let got = configured(&d, &flags);
        std::fs::remove_dir_all(&d).unwrap();
        assert_eq!(got["zz-ide"]["command"], "mine");
        assert_eq!(got["zz-db"]["command"], "b");
        assert_eq!(got["zz-file"]["command"], "c");
    }

    #[test]
    fn the_last_answers_context_and_model_are_read() {
        let p = std::env::temp_dir().join(format!("consult-{}.jsonl", std::process::id()));
        std::fs::write(
            &p,
            concat!(
                r#"{"type":"assistant","message":{"model":"claude-a","usage":{"input_tokens":1}}}"#,
                "\n",
                r#"{"type":"assistant","message":{"model":"claude-b","usage":{"input_tokens":5,"cache_read_input_tokens":100,"cache_creation_input_tokens":20}}}"#,
                "\n",
                r#"{"type":"assistant","isSidechain":true,"message":{"model":"claude-c","usage":{"input_tokens":9}}}"#,
                "\n",
                r#"{"type":"assistant","message":{"model":"<synthetic>","usage":{"input_tokens":0}}}"#,
                "\n{\"type\":\"user\"}\n"
            ),
        )
        .unwrap();
        let got = last_usage(&p);
        std::fs::remove_file(&p).unwrap();
        assert_eq!(got, (Some(125), Some("claude-b".into())));
    }
}
