//! A watchdog that tells you (PROPOSALS-2026-12-G §G3). The node notices
//! an agent that may be stuck, and a project that went quiet, and tells
//! the operator. It never restarts anything, never calls an agent stuck
//! from one signal, and treats an agent paused at a usage limit, or
//! waiting on the operator, as not stuck. Everything comes from what the
//! node already sees; nothing asks a model (except the operator's
//! "stuck or thinking?", which asks a side copy of the agent).

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, OnceLock};

use aspen_core::{Harness, SessionEvent};
use serde_json::{json, Value};

use crate::node::{ManagedSession, NodeInner, TurnState};

/// Minutes without an event from the runtime, while busy and with no
/// tool running, before an agent counts as quiet.
pub const QUIET_MIN: u64 = 15;
/// Minutes one tool call may run before it counts as long.
pub const TOOL_MIN: u64 = 30;
/// API retries in a row before an agent counts as retrying.
pub const RETRIES: u32 = 3;
/// How often the watchdog looks.
const TICK_SECS: u64 = 30;
/// How long a project stays quiet before the notice (so a member that
/// starts again within a moment, on a message, is not news).
const PROJECT_SETTLE_SECS: f64 = 60.0;
/// A project of one member goes quiet after every turn, so it tells only
/// when the run lasted this long: work the operator likely wasn't watching.
const SOLO_RUN_SECS: f64 = 10.0 * 60.0;
/// Tools that run as long as the work they start (a subagent, a
/// workflow): they have their own events, so never "long".
const LONG_OK: &[&str] = &["Agent", "Task", "Workflow"];

/// One session's watch.
#[derive(Debug, Default)]
pub struct Watch {
    /// The last event from the runtime (stderr aside), epoch seconds.
    pub last_event_at: f64,
    /// Tool calls in flight: id → (name, since).
    pub tools: HashMap<String, (String, f64)>,
    /// API retries in a row.
    pub retries: u32,
    /// Told the operator already, this stretch.
    told_quiet: bool,
    told_tools: HashSet<String>,
    told_retry: bool,
    /// The operator stopped it: an exit mid-turn is not news.
    pub stopping: bool,
    /// The operator interrupted the turn, and hasn't written since.
    pub interrupted: bool,
    /// The mark the last look made: `{kind, since, tool?, retries?}`.
    pub mark: Option<Value>,
    /// The last "stuck or thinking?" answer: `{text, at}`.
    pub glance: Option<Value>,
}

fn now() -> f64 {
    crate::store::now_epoch()
}

impl Watch {
    /// A watch that starts now: a session just started or reattached has
    /// been heard from as of now. Starting at 0 let a reattached agent,
    /// busy since hours before the relaunch, read as quiet that long at
    /// the first tick (2026-12-20, w-a8e0).
    pub fn starting_at(t: f64) -> Self {
        Watch {
            last_event_at: t,
            ..Default::default()
        }
    }

    /// When the quiet stretch began: the last event, or the turn start if
    /// that is later.
    fn quiet_since(&self, busy_since: Option<f64>) -> f64 {
        self.last_event_at.max(busy_since.unwrap_or(0.0))
    }
}

/// Every event through the pump passes here first.
pub fn observe(sess: &ManagedSession, ev: &SessionEvent) {
    if matches!(ev, SessionEvent::Stderr { .. } | SessionEvent::Raw { .. }) {
        return;
    }
    let t = now();
    let mut w = sess.watch.lock().unwrap();
    w.last_event_at = t;
    w.told_quiet = false;
    if w.mark.as_ref().and_then(|m| m["kind"].as_str()) == Some("quiet") {
        w.mark = None;
    }
    match ev {
        SessionEvent::ToolUse {
            tool_use_id,
            tool_name,
            ..
        } => {
            w.tools.insert(tool_use_id.clone(), (tool_name.clone(), t));
        }
        SessionEvent::ToolResult {
            tool_use_id: Some(id),
            ..
        } => {
            w.tools.remove(id);
            w.told_tools.remove(id);
            if w.mark.as_ref().and_then(|m| m["tool_id"].as_str()) == Some(id.as_str()) {
                w.mark = None;
            }
        }
        // Streamed text means the model has its tool results back.
        SessionEvent::TextDelta {
            thinking: false, ..
        } => {
            w.tools.clear();
            w.told_tools.clear();
            w.retries = 0;
            w.told_retry = false;
            if w.mark.is_some() {
                w.mark = None;
            }
        }
        SessionEvent::TextDelta { .. } | SessionEvent::AssistantMessage { .. } => {
            w.retries = 0;
            w.told_retry = false;
            if w.mark.as_ref().and_then(|m| m["kind"].as_str()) == Some("retrying") {
                w.mark = None;
            }
        }
        SessionEvent::Status { raw } => {
            let retry = raw.get("subtype").and_then(|s| s.as_str()) == Some("api_retry")
                || (raw.get("type").and_then(|s| s.as_str()) == Some("error")
                    && raw.get("will_retry").and_then(|r| r.as_bool()) == Some(true));
            if retry {
                w.retries += 1;
            }
        }
        SessionEvent::TurnEnded { .. } => {
            w.tools.clear();
            w.told_tools.clear();
            w.retries = 0;
            w.told_retry = false;
            w.mark = None;
            w.glance = None;
        }
        _ => {}
    }
}

/// A turn starts (the operator, a message, a nudge): the clock starts too.
pub fn turn_started(sess: &ManagedSession) {
    let mut w = sess.watch.lock().unwrap();
    w.last_event_at = now();
    w.told_quiet = false;
}

/// The mark and the last glance, for the agent's summary.
pub fn json(sess: &ManagedSession) -> Value {
    let w = sess.watch.lock().unwrap();
    if w.mark.is_none() && w.glance.is_none() {
        return Value::Null;
    }
    json!({ "mark": w.mark, "glance": w.glance })
}

/// The process ended. Mid-turn, and not stopped by the operator or the
/// node going down: tell the operator, who can start it again. Returns
/// whether it told (the plain "exited" notice is then not needed).
pub fn exited(inner: &Arc<NodeInner>, sess: &ManagedSession, code: Option<i32>) -> bool {
    let busy = sess.turn_state() == TurnState::Busy;
    let stopping = sess.watch.lock().unwrap().stopping;
    let down = inner
        .shutting_down
        .load(std::sync::atomic::Ordering::SeqCst);
    if !busy || stopping || down {
        return false;
    }
    let how = match code {
        Some(0) => "It exited cleanly, but in the middle of a turn.".to_owned(),
        Some(c) => format!("Exit code {c}."),
        None => "Killed by a signal.".to_owned(),
    };
    crate::notify::raise(
        inner,
        &sess.name,
        "watch",
        &format!("@{} exited in the middle of a turn", sess.name),
        Some(&format!(
            "{how} To pick up where it stopped, start it again."
        )),
        Some(&format!("/session/{}", sess.name)),
    );
    true
}

/// Whether the operator stopped its last turn and hasn't written since.
pub fn interrupted(sess: &ManagedSession) -> bool {
    sess.watch.lock().unwrap().interrupted
}

/// The operator is stopping it.
pub fn stopping(sess: &ManagedSession) {
    sess.watch.lock().unwrap().stopping = true;
}

/// The thresholds for an agent: the lowest any of its projects sets,
/// else the defaults. (quiet minutes, tool minutes)
pub fn thresholds(inner: &Arc<NodeInner>, agent: &str) -> (u64, u64) {
    let mut q = None::<u64>;
    let mut t = None::<u64>;
    for b in crate::projects::of_agent(inner, agent) {
        let s = b.settings.as_ref();
        let get = |k: &str| s.and_then(|s| s.get(k)).and_then(|v| v.as_u64());
        if let Some(v) = get("watch_quiet_min").filter(|v| *v > 0) {
            q = Some(q.map_or(v, |c| c.min(v)));
        }
        if let Some(v) = get("watch_tool_min").filter(|v| *v > 0) {
            t = Some(t.map_or(v, |c| c.min(v)));
        }
    }
    (q.unwrap_or(QUIET_MIN), t.unwrap_or(TOOL_MIN))
}

/// What one look found for one agent, to be told.
#[derive(Debug, Clone, PartialEq)]
enum Found {
    Quiet(u64),
    LongTool(String, u64),
    Retrying(u32),
}

fn mins(secs: f64) -> u64 {
    (secs / 60.0).floor().max(0.0) as u64
}

/// Look at one session; returns what is newly worth telling.
fn look(inner: &Arc<NodeInner>, sess: &ManagedSession, t: f64) -> Vec<Found> {
    let busy = sess.turn_state() == TurnState::Busy;
    let paused = sess.summary.lock().unwrap().limit.is_some();
    let asking = sess
        .broker
        .as_ref()
        .is_some_and(|b| !b.open_prompts().is_empty());
    let recapping = sess.recap.lock().unwrap().is_some();
    let busy_since = *sess.busy_since.lock().unwrap();
    if !busy || paused || asking || recapping {
        let mut w = sess.watch.lock().unwrap();
        w.mark = None;
        return Vec::new();
    }
    let (quiet_min, tool_min) = thresholds(inner, &sess.name);
    let mut w = sess.watch.lock().unwrap();
    let since = w.quiet_since(busy_since);
    let mut out = Vec::new();
    let mut mark = None;
    // The oldest tool still running, past the threshold.
    let long = w
        .tools
        .iter()
        .filter(|(_, (name, _))| !LONG_OK.contains(&name.as_str()))
        .filter(|(_, (_, s))| t - s >= (tool_min * 60) as f64)
        .min_by(|a, b| {
            a.1 .1
                .partial_cmp(&b.1 .1)
                .unwrap_or(std::cmp::Ordering::Equal)
        })
        .map(|(id, (name, s))| (id.clone(), name.clone(), *s));
    if let Some((id, name, s)) = long {
        mark = Some(json!({ "kind": "tool", "since": s, "tool": name, "tool_id": id }));
        if w.told_tools.insert(id) {
            out.push(Found::LongTool(name, mins(t - s)));
        }
    } else if w.tools.is_empty() && since > 0.0 && t - since >= (quiet_min * 60) as f64 {
        mark = Some(json!({ "kind": "quiet", "since": since }));
        if !w.told_quiet {
            w.told_quiet = true;
            out.push(Found::Quiet(mins(t - since)));
        }
    }
    if w.retries >= RETRIES {
        if mark.is_none() {
            mark = Some(json!({ "kind": "retrying", "since": since, "retries": w.retries }));
        }
        if !w.told_retry {
            w.told_retry = true;
            out.push(Found::Retrying(w.retries));
        }
    }
    w.mark = mark;
    out
}

fn names(list: &[String]) -> String {
    let mut s: Vec<String> = list.iter().take(8).map(|n| format!("@{n}")).collect();
    if list.len() > 8 {
        s.push(format!("and {} more", list.len() - 8));
    }
    s.join(", ")
}

/// Tell the operator what one look found, one notice per kind.
fn tell(inner: &Arc<NodeInner>, found: Vec<(String, Found)>) {
    let mut quiet: Vec<(String, u64)> = Vec::new();
    let mut tools: Vec<(String, String, u64)> = Vec::new();
    let mut retry: Vec<(String, u32)> = Vec::new();
    for (a, f) in found {
        match f {
            Found::Quiet(m) => quiet.push((a, m)),
            Found::LongTool(n, m) => tools.push((a, n, m)),
            Found::Retrying(r) => retry.push((a, r)),
        }
    }
    let link = |a: &str| format!("/session/{a}");
    if !quiet.is_empty() {
        let who: Vec<String> = quiet.iter().map(|q| q.0.clone()).collect();
        let title = match quiet.as_slice() {
            [(a, m)] => format!("@{a} has been quiet for {m}m"),
            _ => format!("{} agents have been quiet for a while", quiet.len()),
        };
        let mut body = format!(
            "Busy, with no word from the runtime and no tool running: {}. To ask what it is doing without disturbing it, use stuck or thinking? on its card.",
            names(&who)
        );
        for a in &who {
            if let Some(line) = inner.live(a).as_deref().and_then(crate::goals::driving) {
                body.push(' ');
                body.push_str(&line);
            }
        }
        crate::notify::raise(
            inner,
            &who[0],
            "watch",
            &title,
            Some(&body),
            Some(&link(&who[0])),
        );
    }
    if !tools.is_empty() {
        let who: Vec<String> = tools.iter().map(|q| q.0.clone()).collect();
        let title = match tools.as_slice() {
            [(a, n, m)] => format!("@{a}'s {n} has run for {m}m"),
            _ => format!("Long tool calls on {} agents", tools.len()),
        };
        let body = tools
            .iter()
            .map(|(a, n, m)| format!("@{a}: {n}, {m}m"))
            .collect::<Vec<_>>()
            .join("; ");
        crate::notify::raise(
            inner,
            &who[0],
            "watch",
            &title,
            Some(&body),
            Some(&link(&who[0])),
        );
    }
    if !retry.is_empty() {
        let who: Vec<String> = retry.iter().map(|q| q.0.clone()).collect();
        let title = match retry.as_slice() {
            [(a, r)] => format!("@{a}'s runtime has retried its API calls {r} times"),
            _ => format!("{} agents' runtimes are retrying API calls", retry.len()),
        };
        let body = format!(
            "{}. The service may be slow or down; the runtime keeps trying on its own.",
            names(&who)
        );
        crate::notify::raise(
            inner,
            &who[0],
            "watch",
            &title,
            Some(&body),
            Some(&link(&who[0])),
        );
    }
}

/// A project's quiet watch: whether a local member was running at the
/// last look, and since when no member is.
#[derive(Debug, Default, Clone)]
struct ProjectWatch {
    local_ran: bool,
    quiet_since: Option<f64>,
    /// When the current run began (some member running), epoch seconds.
    run_since: Option<f64>,
}

/// Whether a project's member is at work: in a turn, or with work of its
/// own running in the background.
fn at_work(m: &Value) -> bool {
    m["state"] == "running" || m["background"] == true
}

/// Whether a project that went quiet is worth a notice: always with two
/// or more members; with one, only after a long run (w-286d).
fn quiet_worth_telling(members: usize, run_secs: f64) -> bool {
    members > 1 || run_secs >= SOLO_RUN_SECS
}

fn projects_state() -> &'static Mutex<HashMap<String, ProjectWatch>> {
    static S: OnceLock<Mutex<HashMap<String, ProjectWatch>>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(HashMap::new()))
}

/// B-5: an active project whose last member at work stopped. The
/// node whose member ran last tells it, once.
fn look_projects(inner: &Arc<NodeInner>, t: f64) {
    let boards = inner.store.boards(false).unwrap_or_default();
    let mut state = projects_state().lock().unwrap();
    let mut seen = HashSet::new();
    for b in boards {
        if crate::projects::status(&b) != "active" {
            continue;
        }
        let team = crate::projects::team(inner, &b);
        if team.is_empty() {
            continue;
        }
        seen.insert(b.id.clone());
        let me_node = inner
            .mesh()
            .map(|m| m.identity.node.clone())
            .unwrap_or_else(|| "this node".into());
        let local_running = team
            .iter()
            .filter(|m| m["node"].as_str() == Some(me_node.as_str()))
            .any(at_work);
        let any_running = team.iter().any(at_work);
        let pw = state.entry(b.id.clone()).or_default();
        if any_running {
            pw.local_ran = local_running;
            pw.quiet_since = None;
            pw.run_since.get_or_insert(t);
            continue;
        }
        if !pw.local_ran {
            pw.run_since = None;
            continue;
        }
        let since = *pw.quiet_since.get_or_insert(t);
        if t - since < PROJECT_SETTLE_SECS {
            continue;
        }
        pw.local_ran = false;
        pw.quiet_since = None;
        let ran = since - pw.run_since.take().unwrap_or(since);
        if !quiet_worth_telling(team.len(), ran) || crate::steer::watched(inner, &b) {
            continue;
        }
        let lines: Vec<String> = team
            .iter()
            .map(|m| {
                let agent = m["agent"].as_str().unwrap_or("?");
                // name@repo: two repos may each have an agent of one name.
                let bare: String = agent.splitn(3, '@').take(2).collect::<Vec<_>>().join("@");
                let st = m["state"].as_str().unwrap_or("unknown");
                let (paused, reply) = inner
                    .live(agent)
                    .map(|s| {
                        let sum = s.summary.lock().unwrap();
                        (sum.limit.is_some(), sum.last_reply.clone())
                    })
                    .unwrap_or((false, None));
                let st = if paused {
                    "paused at a usage limit"
                } else {
                    st
                };
                match reply.as_deref().map(str::trim).filter(|r| !r.is_empty()) {
                    Some(r) => {
                        let r: String = r.lines().next().unwrap_or("").chars().take(140).collect();
                        format!("@{bare} ({st}): {r}")
                    }
                    None => format!("@{bare} ({st})"),
                }
            })
            .collect();
        crate::notify::raise(
            inner,
            "",
            "project_quiet",
            &format!("The project \u{201c}{}\u{201d} went quiet", b.name),
            Some(&lines.join("\n")),
            Some(&format!("/board/{}?view=brief", b.id)),
        );
    }
    state.retain(|k, _| seen.contains(k));
}

/// The watchdog's loop.
pub fn spawn_loop(inner: Arc<NodeInner>) {
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(std::time::Duration::from_secs(TICK_SECS)).await;
            let t = now();
            let sessions: Vec<Arc<ManagedSession>> =
                inner.sessions.lock().unwrap().values().cloned().collect();
            // Goals first: a quiet notice says when one drives the turn.
            crate::goals::refresh(&inner, &sessions).await;
            let mut found = Vec::new();
            for s in &sessions {
                for f in look(&inner, s, t) {
                    found.push((s.name.clone(), f));
                }
            }
            if !found.is_empty() {
                tell(&inner, found);
            }
            look_projects(&inner, t);
            {
                let inner = inner.clone();
                let _ = tokio::task::spawn_blocking(move || crate::standards::tend(&inner)).await;
            }
            crate::joining::tend(&inner).await;
            crate::project_goal::sweep(&inner, t);
            crate::take::sweep(&inner, t);
            crate::nudge::sweep(&inner, t);
        }
    });
}

/// What a side copy of the agent is asked.
const GLANCE_PROMPT: &str = "You are a side copy of this session, asked while the original goes on working. A tool call of yours with no result yet is still running in the original. In one short line, say what you are doing right now and what you are waiting on, if anything (a tool, a command, a person, or the service). Do not run any tools.";

/// "Stuck or thinking?": ask a side copy of the agent (an ephemeral
/// fork) for one line on what it is doing. The agent itself is not
/// disturbed. Claude and Codex; other runtimes have no side copy.
pub async fn glance(inner: &Arc<NodeInner>, name: &str) -> anyhow::Result<Value> {
    let sess = inner
        .live(name)
        .ok_or_else(|| anyhow::anyhow!("no running agent named @{name}"))?;
    let text = match sess.harness {
        Harness::Codex => sess
            .handle
            .recap_text(GLANCE_PROMPT)
            .await?
            .ok_or_else(|| anyhow::anyhow!("this runtime has no side copy"))?,
        Harness::Claude => claude_glance(inner, &sess).await?,
        _ => anyhow::bail!("only Claude and Codex agents can answer stuck or thinking?"),
    };
    let text: String = text
        .trim()
        .lines()
        .next()
        .unwrap_or("")
        .chars()
        .take(300)
        .collect();
    let v = json!({ "text": text, "at": now() });
    sess.watch.lock().unwrap().glance = Some(v.clone());
    crate::federation::broadcast_roster(inner);
    Ok(v)
}

/// Claude: a one-shot fork of the session's transcript (as it stands, even
/// mid-turn), no tools, saved nowhere.
async fn claude_glance(inner: &Arc<NodeInner>, sess: &ManagedSession) -> anyhow::Result<String> {
    let row = inner
        .store
        .agents()?
        .into_iter()
        .find(|a| a.name == sess.name)
        .ok_or_else(|| anyhow::anyhow!("no agent row for @{}", sess.name))?;
    let sid = row
        .session_id
        .ok_or_else(|| anyhow::anyhow!("@{} has no session yet", sess.name))?;
    let bin = inner
        .adapter(Harness::Claude)
        .map(|a| a.binary().to_owned())
        .unwrap_or_else(|| "claude".into());
    let cwd = sess.repo.clone();
    let run = tokio::task::spawn_blocking(move || {
        let mut cmd = crate::gitstate::quiet_command(&bin);
        cmd.current_dir(&cwd)
            .args([
                "-p",
                "--resume",
                &sid,
                "--fork-session",
                "--no-session-persistence",
                "--tools",
                "",
                "--output-format",
                "text",
                GLANCE_PROMPT,
            ])
            .env_remove("ASPEN_DETACHED")
            .env_remove("ASPEN_SUPERVISOR")
            .stdin(std::process::Stdio::null());
        for (k, _) in std::env::vars() {
            if k.starts_with("ASPEN_") {
                cmd.env_remove(k);
            }
        }
        cmd.output()
    });
    let out = tokio::time::timeout(std::time::Duration::from_secs(90), run)
        .await
        .map_err(|_| anyhow::anyhow!("no answer in 90 seconds"))???;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        anyhow::bail!(
            "the side copy failed: {}",
            err.lines().last().unwrap_or("no output")
        );
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn background_work_keeps_a_project_from_being_quiet() {
        let m = |state: &str, counts: Value| {
            at_work(&json!({ "state": state, "background": crate::node::works_behind(&counts) }))
        };
        let none = json!({ "running": 0, "tasks": 0, "agents": 0, "workflows": 0, "monitors": 0 });
        assert!(m("running", none.clone()));
        assert!(!m("idle", none));
        assert!(m("idle", json!({ "running": 1, "tasks": 1 })));
        assert!(m("idle", json!({ "running": 1, "agents": 1 })));
        assert!(m("idle", json!({ "running": 1, "workflows": 1 })));
        // A monitor may never end; counts that can't be read say nothing.
        assert!(!m("idle", json!({ "running": 1, "monitors": 1 })));
        assert!(!m("idle", Value::Null));
    }

    #[test]
    fn quiet_one_member_needs_a_long_run() {
        assert!(!quiet_worth_telling(1, 90.0));
        assert!(!quiet_worth_telling(1, SOLO_RUN_SECS - 1.0));
        assert!(quiet_worth_telling(1, SOLO_RUN_SECS));
        assert!(quiet_worth_telling(2, 30.0));
    }

    #[test]
    fn minutes_floor() {
        assert_eq!(mins(899.0), 14);
        assert_eq!(mins(900.0), 15);
        assert_eq!(mins(-3.0), 0);
    }

    #[test]
    fn a_reattached_turn_is_quiet_from_the_reattach() {
        // Busy since 12:55 (restored from the host memo), reattached at
        // 19:01: quiet from 19:01, not 12:55.
        let busy_since = Some(1_000.0);
        let w = Watch::starting_at(22_000.0);
        assert_eq!(w.quiet_since(busy_since), 22_000.0);
        // A turn started after the last event counts from the turn.
        assert_eq!(w.quiet_since(Some(23_000.0)), 23_000.0);
    }

    #[test]
    fn names_cap_at_eight() {
        let l: Vec<String> = (0..10).map(|i| format!("a{i}")).collect();
        let s = names(&l);
        assert!(s.starts_with("@a0, @a1"));
        assert!(s.ends_with("and 2 more"));
    }
}
