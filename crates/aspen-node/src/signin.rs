//! Model sign-in from the console (PROPOSALS-2026-12-I §I2).
//!
//! A provider sign-in lasts a few weeks. When it ends on a node nobody is
//! sitting at, every agent there fails until someone reaches a terminal on
//! it. This module lets the console see each node's sign-in and renew it
//! from anywhere, inside the provider's rules:
//!
//! - The credential stays where the provider's program puts it. Aspen never
//!   reads, copies, or moves it; it only runs the program's own commands.
//! - Aspen carries only what a person would see and type in a terminal: the
//!   sign-in address the program prints, and the code the person pastes
//!   back. Both travel over the console's encrypted link, are held in
//!   memory only while the program runs, and are never logged.
//!
//! Each runtime plugs in through [`Runtime`]: how to read its status, how
//! to start its sign-in, and how to find the address in what it prints.
//! Claude is the first.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use aspen_core::Harness;
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt};

use crate::node::{ManagedSession, Node, NodeInner, TurnState};

/// How often each node checks its sign-in.
pub const CHECK_SECS: u64 = 30 * 60;

/// How far ahead of the end the node raises a notice.
pub const WARN_SECS: f64 = 3.0 * 86400.0;

/// How long a sign-in may wait for its code before the node stops it.
const JOB_SECS: u64 = 15 * 60;

/// How long the start call waits for the program to print its address.
const ADDRESS_SECS: u64 = 30;

/// What a paused agent is told once the node is signed in again.
pub const CONTINUE_TEXT: &str = "You are signed in again. Continue where you left off.";

/// The `limit` a sign-in pause carries in [`crate::limits::LimitState`].
pub const PAUSE: &str = "sign_in";

/// One runtime's sign-in on one node, as the roster carries it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SignInStatus {
    /// `claude`, `codex`, …
    pub harness: String,
    pub signed_in: bool,
    /// How it is signed in, as the runtime names it (`claude.ai`,
    /// `console`, `api_key`, …).
    #[serde(default)]
    pub method: Option<String>,
    /// The subscription, when the runtime says (`max`, `pro`, …).
    #[serde(default)]
    pub plan: Option<String>,
    /// When the sign-in ends, epoch seconds, when the runtime says.
    #[serde(default)]
    pub ends_at: Option<f64>,
    pub checked_at: f64,
    /// The account it is signed in to, when the runtime says (Claude's
    /// email).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    /// A sign-in from a console changed the account from this one: the
    /// node's agents start no turn until the owner confirms the new one
    /// (PROPOSALS-2026-12-I Part 2 §5.3).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub held_from: Option<String>,
    /// The provider's organization the account signed in to, when the
    /// runtime says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub org_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub org_id: Option<String>,
}

impl SignInStatus {
    /// What someone who may not see the account gets (w-e24b): whether the
    /// node is signed in, until when, and the organization's name. Claude
    /// names a personal account's organization after its email address, so
    /// a name with an address in it goes too.
    pub fn without_account(mut self) -> Self {
        self.account = None;
        self.held_from = None;
        self.plan = None;
        self.org_id = None;
        self.org_name = self.org_name.filter(|n| !n.contains('@'));
        self
    }
}

/// `list`, a node's sign-ins, for someone who may see the accounts (the
/// node's own person and the mesh's owner) or may not.
pub fn view(list: Vec<SignInStatus>, accounts: bool) -> Vec<SignInStatus> {
    if accounts {
        return list;
    }
    list.into_iter()
        .map(SignInStatus::without_account)
        .collect()
}

/// Whether the caller of this request may see which account `node` is
/// signed in to.
pub fn may_see_account(inner: &NodeInner, node: &str) -> bool {
    let v = crate::attention::Viewer::current(inner);
    v.mesh_owner || v.owns_node(inner, node)
}

/// An event's detail without the accounts it names.
pub fn event_without_account(kind: &str, detail: &mut serde_json::Value) {
    if kind.starts_with("sign_in_") {
        if let Some(o) = detail.as_object_mut() {
            o.remove("was");
            o.remove("now");
        }
    }
}

/// What a runtime reports about its sign-in, before the node stamps it.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Reading {
    pub signed_in: bool,
    pub method: Option<String>,
    pub plan: Option<String>,
    pub ends_at: Option<f64>,
    pub account: Option<String>,
    pub org_name: Option<String>,
    pub org_id: Option<String>,
}

/// One runtime's sign-in commands. Codex (device sign-in) and others need
/// only another implementation.
pub trait Runtime: Send + Sync {
    fn harness(&self) -> Harness;
    /// The program to run.
    fn program(&self) -> String;
    /// Arguments that print the sign-in status.
    fn status_args(&self) -> Vec<&'static str>;
    /// The status from what those printed (stdout; exit codes vary).
    fn parse_status(&self, out: &str) -> Option<Reading>;
    /// Arguments that start the provider's own sign-in.
    fn login_args(&self) -> Vec<&'static str>;
    /// The sign-in address in a line the program printed.
    fn address_in(&self, line: &str) -> Option<String>;
    /// Whether the person types a code back (Claude), or only enters one
    /// on the provider's page (a device sign-in).
    fn takes_code(&self) -> bool;
}

/// Claude Code: `claude auth status` (JSON) and `claude auth login`.
pub struct Claude {
    pub program: String,
}

impl Runtime for Claude {
    fn harness(&self) -> Harness {
        Harness::Claude
    }
    fn program(&self) -> String {
        self.program.clone()
    }
    fn status_args(&self) -> Vec<&'static str> {
        vec!["auth", "status", "--json"]
    }
    fn parse_status(&self, out: &str) -> Option<Reading> {
        let v: serde_json::Value = serde_json::from_str(out.trim()).ok()?;
        let signed_in = v.get("loggedIn")?.as_bool()?;
        let text = |k: &str| {
            v.get(k)
                .and_then(|x| x.as_str())
                .filter(|s| !s.is_empty() && *s != "none")
                .map(str::to_owned)
        };
        let ends_at = v
            .get("loginExpiresAt")
            .and_then(|x| x.as_str())
            .and_then(crate::when::epoch);
        Some(Reading {
            signed_in,
            method: text("authMethod"),
            plan: text("subscriptionType"),
            ends_at,
            account: text("email"),
            org_name: text("orgName"),
            org_id: text("orgId"),
        })
    }
    fn login_args(&self) -> Vec<&'static str> {
        vec!["auth", "login"]
    }
    fn address_in(&self, line: &str) -> Option<String> {
        first_https(line)
    }
    fn takes_code(&self) -> bool {
        true
    }
}

/// The first `https://` address in a line, ANSI codes removed.
fn first_https(line: &str) -> Option<String> {
    let clean = strip_ansi(line);
    let at = clean.find("https://")?;
    let url: String = clean[at..]
        .chars()
        .take_while(|c| !c.is_whitespace() && !c.is_control())
        .collect();
    (url.len() > "https://".len()).then_some(url)
}

fn strip_ansi(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            if chars.peek() == Some(&'[') {
                chars.next();
                for d in chars.by_ref() {
                    if d.is_ascii_alphabetic() {
                        break;
                    }
                }
            }
            continue;
        }
        out.push(c);
    }
    out
}

/// The runtimes this node can sign in: those it has an adapter for.
///
/// None on an organization's project home: it runs no agents and is
/// nobody's, so no person's account belongs there, also when its image
/// has the program.
pub fn runtimes(inner: &NodeInner) -> Vec<Arc<dyn Runtime>> {
    let mut out: Vec<Arc<dyn Runtime>> = Vec::new();
    if crate::holders::is_home(inner) {
        return out;
    }
    if let Some(a) = inner.adapter(Harness::Claude) {
        out.push(Arc::new(Claude {
            program: a.binary().to_owned(),
        }));
    }
    out
}

fn runtime_for(inner: &NodeInner, harness: &str) -> anyhow::Result<Arc<dyn Runtime>> {
    if crate::holders::is_home(inner) {
        anyhow::bail!(
            "{} is an organization's project home: it runs no agents, so there's nothing to sign in to",
            inner.node_name()
        );
    }
    runtimes(inner)
        .into_iter()
        .find(|r| r.harness().as_str() == harness)
        .ok_or_else(|| anyhow::anyhow!("this node can't sign in to {harness} from the console"))
}

/// Where a sign-in is.
#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum JobState {
    /// The program is starting; no address yet.
    Starting,
    /// The address is out; waiting for the person (and, for Claude, the
    /// code).
    Waiting,
    /// The code went in; waiting for the program to finish.
    Checking,
    Done,
    Failed,
    Cancelled,
}

impl JobState {
    /// The program is still running.
    pub fn open(self) -> bool {
        matches!(self, Self::Starting | Self::Waiting | Self::Checking)
    }
}

/// A sign-in in progress, as the console sees it.
#[derive(Debug, Clone, Serialize)]
pub struct JobView {
    pub id: String,
    pub harness: String,
    pub state: JobState,
    /// The address to open. Only while the program waits; gone after.
    pub address: Option<String>,
    pub takes_code: bool,
    pub error: Option<String>,
    pub started_at: f64,
    pub by: String,
}

struct Job {
    view: JobView,
    /// The account before this sign-in, to compare with after it.
    was: Option<String>,
    stdin: Option<Arc<tokio::sync::Mutex<tokio::process::ChildStdin>>>,
    cancel: Option<tokio::sync::oneshot::Sender<()>>,
    /// The code the person pasted, while the program runs: what it prints
    /// is searched for it before anything is shown or logged.
    code: Option<String>,
}

/// This node's sign-ins and its peers', and the one sign-in running here.
#[derive(Default)]
pub struct SignInBook {
    mine: Mutex<Vec<SignInStatus>>,
    peers: Mutex<HashMap<String, Vec<SignInStatus>>>,
    job: Mutex<Option<Job>>,
    /// Notices already raised (`ends:<harness>:<at>`, `out:<harness>`).
    told: Mutex<HashSet<String>>,
    /// The last account each runtime reported, and the holds (kept in
    /// `signin-accounts.json`, so a hold survives a restart).
    accounts: Mutex<Accounts>,
}

/// The last account each runtime reported, and a hold for each runtime a
/// console signed in to a different account.
#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct Accounts {
    #[serde(default)]
    pub last: HashMap<String, String>,
    #[serde(default)]
    pub held: HashMap<String, Hold>,
}

/// A console's sign-in changed the account; turns wait for the owner.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Hold {
    pub was: String,
    pub now: Option<String>,
    pub by: String,
    pub at: f64,
}

const ACCOUNTS_FILE: &str = "signin-accounts.json";

impl SignInBook {
    pub fn mine(&self) -> Vec<SignInStatus> {
        self.mine.lock().unwrap().clone()
    }
    pub fn of(&self, node: &str, me: &str) -> Vec<SignInStatus> {
        if node == me {
            self.mine()
        } else {
            self.peers
                .lock()
                .unwrap()
                .get(node)
                .cloned()
                .unwrap_or_default()
        }
    }
    /// A peer's sign-ins, from its roster.
    pub fn record(&self, peer: &str, list: Vec<SignInStatus>) {
        self.peers.lock().unwrap().insert(peer.to_owned(), list);
    }
    /// Every node's, this one's included.
    pub fn all(&self, me: &str) -> HashMap<String, Vec<SignInStatus>> {
        let mut m = self.peers.lock().unwrap().clone();
        m.insert(me.to_owned(), self.mine());
        m
    }
    pub fn job(&self) -> Option<JobView> {
        self.job.lock().unwrap().as_ref().map(|j| j.view.clone())
    }
    /// The code the person pasted into sign-in `id`.
    fn code(&self, id: &str) -> Option<String> {
        let job = self.job.lock().unwrap();
        job.as_ref()
            .filter(|j| j.view.id == id)
            .and_then(|j| j.code.clone())
    }
    fn set_job(&self, id: &str, f: impl FnOnce(&mut Job)) {
        if let Some(j) = self.job.lock().unwrap().as_mut() {
            if j.view.id == id {
                f(j);
            }
        }
    }
}

fn save_accounts(inner: &NodeInner, a: &Accounts) {
    if let Some(d) = inner.data_dir.as_deref() {
        if let Ok(text) = serde_json::to_string_pretty(a) {
            let _ = aspen_core::wholefile::write(&d.join(ACCOUNTS_FILE), text);
        }
    }
}

fn load_accounts(inner: &NodeInner) {
    let Some(d) = inner.data_dir.as_deref() else {
        return;
    };
    if let Some(a) = std::fs::read_to_string(d.join(ACCOUNTS_FILE))
        .ok()
        .and_then(|t| serde_json::from_str::<Accounts>(&t).ok())
    {
        *inner.signin.accounts.lock().unwrap() = a;
    }
}

/// The hold on `harness`, if a console signed this node in to another
/// account and the owner hasn't confirmed it.
pub fn hold(inner: &NodeInner, harness: &str) -> Option<Hold> {
    inner
        .signin
        .accounts
        .lock()
        .unwrap()
        .held
        .get(harness)
        .cloned()
}

/// Refuse a turn while the node's sign-in for this runtime waits for the
/// owner to confirm a new account.
pub fn gate(inner: &NodeInner, harness: &str, agent: &str) -> anyhow::Result<()> {
    match hold(inner, harness) {
        None => Ok(()),
        Some(h) => anyhow::bail!(
            "@{agent} waits: {} was signed in to {} instead of {}. To let its agents work, confirm the account on the Mesh page.",
            inner.node_name(),
            h.now.as_deref().unwrap_or("another account"),
            h.was
        ),
    }
}

/// The owner confirmed the account: end the hold, and let the agents
/// that waited carry on.
pub fn confirm(inner: &Arc<NodeInner>, harness: &str) -> anyhow::Result<()> {
    let removed = {
        let mut a = inner.signin.accounts.lock().unwrap();
        let removed = a.held.remove(harness);
        if removed.is_some() {
            save_accounts(inner, &a);
        }
        removed
    };
    let Some(h) = removed else {
        anyhow::bail!(
            "{harness}'s sign-in on {} isn't waiting for you",
            inner.node_name()
        );
    };
    let _ = inner.store.record_event(
        "node",
        "sign_in_confirmed",
        serde_json::json!({ "harness": harness, "was": h.was, "now": h.now, "by": crate::caller::by(inner) }),
    );
    {
        let mut mine = inner.signin.mine.lock().unwrap();
        for st in mine.iter_mut().filter(|st| st.harness == harness) {
            st.held_from = None;
        }
    }
    crate::federation::broadcast_roster(inner);
    resume_paused(inner, harness);
    let names: Vec<String> = inner
        .sessions
        .lock()
        .unwrap()
        .values()
        .filter(|s| s.harness.as_str() == harness)
        .map(|s| s.name.clone())
        .collect();
    for n in names {
        inner.tick_delivery(&n);
    }
    Ok(())
}

/// After a console's sign-in: compare the account with the one before,
/// and hold turns when it changed. Signing back in to the account before
/// ends a hold.
fn check_account(inner: &Arc<NodeInner>, harness: &str, was: Option<String>, by: &str) {
    let now = inner
        .signin
        .mine()
        .into_iter()
        .find(|st| st.harness == harness)
        .and_then(|st| st.account);
    let changed = {
        let mut a = inner.signin.accounts.lock().unwrap();
        let before = a.held.get(harness).map(|h| h.was.clone()).or(was);
        let changed = match (&before, &now) {
            (Some(b), Some(n)) if b == n => {
                a.held.remove(harness);
                None
            }
            (Some(b), n) => {
                let h = Hold {
                    was: b.clone(),
                    now: n.clone(),
                    by: by.to_owned(),
                    at: crate::store::now_epoch(),
                };
                a.held.insert(harness.to_owned(), h.clone());
                Some(h)
            }
            (None, _) => None,
        };
        save_accounts(inner, &a);
        changed
    };
    {
        let mut mine = inner.signin.mine.lock().unwrap();
        for st in mine.iter_mut().filter(|st| st.harness == harness) {
            st.held_from = changed.as_ref().map(|h| h.was.clone());
        }
    }
    crate::federation::broadcast_roster(inner);
    if let Some(h) = changed {
        let node = inner.node_name();
        let _ = inner.store.record_event(
            "node",
            "sign_in_account_changed",
            serde_json::json!({ "harness": harness, "was": h.was, "now": h.now, "by": by }),
        );
        crate::notify::raise(
            inner,
            "sign-in",
            crate::authz::TRUST_NOTICE,
            &format!(
                "{node} is signed in to {} now, not {}",
                h.now.as_deref().unwrap_or("another account"),
                h.was
            ),
            Some(&format!(
                "Its {} agents start no turn until you confirm the account on the Mesh page.",
                who(harness)
            )),
            Some(&mesh_link(inner)),
        );
    }
}

/// Read one runtime's status.
async fn read_status(rt: &Arc<dyn Runtime>) -> Option<SignInStatus> {
    let mut cmd = tokio::process::Command::from(aspen_core::quiet_command(rt.program()));
    cmd.args(rt.status_args())
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true);
    let out = tokio::time::timeout(Duration::from_secs(30), cmd.output())
        .await
        .ok()?
        .ok()?;
    let r = rt.parse_status(&String::from_utf8_lossy(&out.stdout))?;
    Some(SignInStatus {
        harness: rt.harness().as_str().to_owned(),
        signed_in: r.signed_in,
        method: r.method,
        plan: r.plan,
        ends_at: r.ends_at,
        checked_at: crate::store::now_epoch(),
        account: r.account,
        org_name: r.org_name,
        org_id: r.org_id,
        held_from: None,
    })
}

/// Check every runtime now: keep the result, tell peers, raise a notice
/// when a sign-in is about to end or has ended, and continue paused agents
/// when a new sign-in appears (from the console or a terminal).
pub async fn refresh(inner: &Arc<NodeInner>) -> Vec<SignInStatus> {
    let mut list = Vec::new();
    for rt in runtimes(inner) {
        // A runtime that isn't installed here reports nothing (a node
        // with no Codex isn't "signed out of Codex").
        if let Some(st) = read_status(&rt).await {
            list.push(st);
        }
    }
    {
        // Remember the account each runtime reports, and mark the holds.
        let mut a = inner.signin.accounts.lock().unwrap();
        let mut dirty = false;
        for st in list.iter_mut() {
            if let Some(acc) = &st.account {
                if a.last.get(&st.harness) != Some(acc) {
                    a.last.insert(st.harness.clone(), acc.clone());
                    dirty = true;
                }
            }
            st.held_from = a.held.get(&st.harness).map(|h| h.was.clone());
        }
        if dirty {
            save_accounts(inner, &a);
        }
    }
    let before = std::mem::replace(&mut *inner.signin.mine.lock().unwrap(), list.clone());
    if before != list {
        crate::federation::broadcast_roster(inner);
    }
    let now = crate::store::now_epoch();
    for st in &list {
        let was = before.iter().find(|b| b.harness == st.harness);
        if st.signed_in {
            inner
                .signin
                .told
                .lock()
                .unwrap()
                .remove(&format!("out:{}", st.harness));
            let renewed = match was {
                Some(w) => !w.signed_in || w.ends_at != st.ends_at,
                None => false,
            };
            if renewed && st.held_from.is_none() {
                resume_paused(inner, &st.harness);
            }
            if let Some(at) = st.ends_at.filter(|at| at - now < WARN_SECS) {
                notice_ending(inner, st, at, now);
            }
        } else {
            notice_signed_out(inner, &st.harness);
        }
    }
    list
}

fn who(harness: &str) -> &'static str {
    match harness {
        "codex" => "Codex",
        "agy" => "agy",
        _ => "Claude",
    }
}

fn mesh_link(inner: &NodeInner) -> String {
    format!(
        "/mesh?view=machines&signin={}",
        urlencode(&inner.node_name())
    )
}

pub(crate) fn urlencode(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

fn notice_ending(inner: &Arc<NodeInner>, st: &SignInStatus, at: f64, now: f64) {
    let key = format!("ends:{}:{}", st.harness, at as i64);
    if !inner.signin.told.lock().unwrap().insert(key) {
        return;
    }
    let node = inner.node_name();
    let when = if at <= now {
        "has ended".to_owned()
    } else {
        format!("ends {}", crate::limits::until(at, now))
    };
    crate::notify::raise(
        inner,
        "sign-in",
        "sign_in",
        &format!("{}'s sign-in on {node} {when}", who(&st.harness)),
        Some("To keep its agents working, sign in again from the Mesh page before then."),
        Some(&mesh_link(inner)),
    );
}

fn notice_signed_out(inner: &Arc<NodeInner>, harness: &str) {
    if !inner
        .signin
        .told
        .lock()
        .unwrap()
        .insert(format!("out:{harness}"))
    {
        return;
    }
    let node = inner.node_name();
    let paused = paused_names(inner, harness);
    let body = match paused.len() {
        0 => format!("Its agents on {node} can't work until you sign in."),
        1 => format!("@{} is paused until you sign in.", paused[0]),
        n => format!("{n} agents are paused until you sign in."),
    };
    crate::notify::raise(
        inner,
        "sign-in",
        "sign_in",
        &format!("{} isn't signed in on {node}", who(harness)),
        Some(&body),
        Some(&mesh_link(inner)),
    );
}

fn paused_names(inner: &NodeInner, harness: &str) -> Vec<String> {
    let mut v: Vec<String> = inner
        .sessions
        .lock()
        .unwrap()
        .values()
        .filter(|s| s.harness.as_str() == harness && paused_by_signin(s))
        .map(|s| s.name.clone())
        .collect();
    v.sort();
    v
}

fn paused_by_signin(s: &ManagedSession) -> bool {
    s.summary
        .lock()
        .unwrap()
        .limit
        .as_ref()
        .is_some_and(|l| l.limit == PAUSE)
}

/// A turn failed on the sign-in: pause the agent the way a usage limit
/// does, and check the sign-in now so the Mesh page shows it at once.
pub fn on_failed(inner: &Arc<NodeInner>, sess: &Arc<ManagedSession>) {
    let now = crate::store::now_epoch();
    {
        let mut s = sess.summary.lock().unwrap();
        if s.limit.as_ref().is_some_and(|l| l.limit == PAUSE) {
            return;
        }
        let mid_turn = sess.turn_state() == TurnState::Busy;
        s.limit = Some(crate::limits::LimitState {
            limit: PAUSE.to_owned(),
            resets_at: None,
            since: now,
            mid_turn,
            // Work it was doing continues once the node is signed in.
            continue_at_reset: mid_turn,
            by_project: false,
        });
    }
    let _ = inner
        .store
        .record_event(&sess.name, "sign_in_failed", serde_json::json!({}));
    crate::federation::broadcast_roster(inner);
    let inner = inner.clone();
    let h = sess.harness.as_str().to_owned();
    tokio::spawn(async move {
        // The status may still read "signed in" (a sign-in the provider
        // revoked); say so anyway, once.
        let list = refresh(&inner).await;
        if list.iter().any(|s| s.harness == h && s.signed_in) {
            notice_signed_out(&inner, &h);
        }
    });
}

/// The node is signed in again: end every sign-in pause for the runtime,
/// and tell agents that were mid-work to continue.
fn resume_paused(inner: &Arc<NodeInner>, harness: &str) {
    let sessions: Vec<Arc<ManagedSession>> = inner
        .sessions
        .lock()
        .unwrap()
        .values()
        .filter(|s| s.harness.as_str() == harness)
        .cloned()
        .collect();
    let mut any = false;
    for sess in sessions {
        let go = {
            let mut s = sess.summary.lock().unwrap();
            match s.limit.as_ref() {
                Some(l) if l.limit == PAUSE => {
                    let go = l.continue_at_reset;
                    s.limit = None;
                    go
                }
                _ => continue,
            }
        };
        any = true;
        if go && sess.turn_state() != TurnState::Busy {
            let node = Node {
                inner: inner.clone(),
            };
            let name = sess.name.clone();
            tokio::spawn(async move {
                match node
                    .send_operator_message(&name, CONTINUE_TEXT.to_owned())
                    .await
                {
                    Ok(_) => tracing::info!(agent = %name, "continued after sign-in"),
                    Err(e) => {
                        tracing::warn!(agent = %name, err = %e, "not continued after sign-in")
                    }
                }
            });
        } else {
            crate::queue::after_turn(inner.clone(), sess.clone());
        }
    }
    if any {
        crate::federation::broadcast_roster(inner);
    }
}

/// Start the provider's sign-in on this node. Answers once the program
/// has printed its address (or failed to).
pub async fn start(inner: &Arc<NodeInner>, harness: &str, by: &str) -> anyhow::Result<JobView> {
    let rt = runtime_for(inner, harness)?;
    {
        let job = inner.signin.job.lock().unwrap();
        if let Some(j) = job.as_ref() {
            if j.view.state.open() {
                anyhow::bail!(
                    "a sign-in started by {} is already running on this node; finish or cancel it first",
                    j.view.by
                );
            }
        }
    }
    let mut cmd = tokio::process::Command::from(aspen_core::quiet_command(rt.program()));
    cmd.args(rt.login_args())
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    // The person is at the console, not at this machine: no browser here.
    #[cfg(unix)]
    cmd.env("BROWSER", "true");
    let mut child = cmd
        .spawn()
        .map_err(|e| anyhow::anyhow!("couldn't start {}: {e}", rt.program()))?;
    let id = format!("{:016x}", u64::from_ne_bytes(aspen_wire::random()));
    let stdin = child
        .stdin
        .take()
        .map(|s| Arc::new(tokio::sync::Mutex::new(s)));
    let (cancel_tx, cancel_rx) = tokio::sync::oneshot::channel();
    let view = JobView {
        id: id.clone(),
        harness: harness.to_owned(),
        state: JobState::Starting,
        address: None,
        takes_code: rt.takes_code(),
        error: None,
        started_at: crate::store::now_epoch(),
        by: by.to_owned(),
    };
    let was = inner
        .signin
        .accounts
        .lock()
        .unwrap()
        .last
        .get(harness)
        .cloned();
    *inner.signin.job.lock().unwrap() = Some(Job {
        view,
        was,
        stdin,
        cancel: Some(cancel_tx),
        code: None,
    });
    // Recorded like any trust action; the address and code never are.
    let _ = inner.store.record_event(
        "node",
        "sign_in_started",
        serde_json::json!({ "harness": harness, "by": by }),
    );
    tracing::info!(%harness, %by, "sign-in started");
    tokio::spawn(drive(inner.clone(), rt, id.clone(), child, cancel_rx));
    // Wait for the address (or the end).
    let deadline = tokio::time::Instant::now() + Duration::from_secs(ADDRESS_SECS);
    loop {
        if let Some(v) = inner.signin.job().filter(|v| v.id == id) {
            if v.state != JobState::Starting {
                return Ok(v);
            }
        }
        if tokio::time::Instant::now() >= deadline {
            cancel(inner, &id)?;
            anyhow::bail!("the sign-in program printed no address in {ADDRESS_SECS} seconds");
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// Pass the code the person pasted to the program.
pub async fn submit_code(inner: &Arc<NodeInner>, id: &str, code: &str) -> anyhow::Result<JobView> {
    let code = code.trim();
    if code.is_empty() || code.contains(['\n', '\r']) {
        anyhow::bail!("paste the code from the sign-in page");
    }
    let stdin = {
        let mut job = inner.signin.job.lock().unwrap();
        let j = job
            .as_mut()
            .filter(|j| j.view.id == id)
            .ok_or_else(|| anyhow::anyhow!("that sign-in is over; start again"))?;
        if j.view.state != JobState::Waiting {
            anyhow::bail!("the sign-in isn't waiting for a code");
        }
        let stdin = j
            .stdin
            .clone()
            .ok_or_else(|| anyhow::anyhow!("this sign-in doesn't take a code"))?;
        j.code = Some(code.to_owned());
        stdin
    };
    {
        let mut w = stdin.lock().await;
        let mut line = String::with_capacity(code.len() + 1);
        line.push_str(code);
        line.push('\n');
        w.write_all(line.as_bytes())
            .await
            .map_err(|_| anyhow::anyhow!("the sign-in program stopped before the code went in"))?;
        w.flush().await.ok();
    }
    inner
        .signin
        .set_job(id, |j| j.view.state = JobState::Checking);
    // The program either finishes or asks again; give it a moment.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(45);
    loop {
        let v = inner
            .signin
            .job()
            .filter(|v| v.id == id)
            .ok_or_else(|| anyhow::anyhow!("that sign-in is over"))?;
        if v.state != JobState::Checking || tokio::time::Instant::now() >= deadline {
            return Ok(v);
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

/// Stop a sign-in.
pub fn cancel(inner: &Arc<NodeInner>, id: &str) -> anyhow::Result<JobView> {
    let mut job = inner.signin.job.lock().unwrap();
    let j = job
        .as_mut()
        .filter(|j| j.view.id == id)
        .ok_or_else(|| anyhow::anyhow!("no such sign-in"))?;
    if let Some(tx) = j.cancel.take() {
        let _ = tx.send(());
    }
    Ok(j.view.clone())
}

/// Run the program to its end: find its address, finish on its exit, and
/// forget the address and stdin the moment it stops.
async fn drive(
    inner: Arc<NodeInner>,
    rt: Arc<dyn Runtime>,
    id: String,
    mut child: tokio::process::Child,
    mut cancel_rx: tokio::sync::oneshot::Receiver<()>,
) {
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<(bool, String)>();
    if let Some(out) = child.stdout.take() {
        let tx = tx.clone();
        tokio::spawn(async move {
            let mut lines = tokio::io::BufReader::new(out).lines();
            while let Ok(Some(l)) = lines.next_line().await {
                let _ = tx.send((false, l));
            }
        });
    }
    if let Some(err) = child.stderr.take() {
        let tx = tx.clone();
        tokio::spawn(async move {
            let mut lines = tokio::io::BufReader::new(err).lines();
            while let Ok(Some(l)) = lines.next_line().await {
                let _ = tx.send((true, l));
            }
        });
    }
    drop(tx);
    let deadline = tokio::time::sleep(Duration::from_secs(JOB_SECS));
    tokio::pin!(deadline);
    let mut said = Said::default();
    let mut ended: Option<(JobState, Option<String>)> = None;
    let mut status: Option<std::process::ExitStatus> = None;
    let mut lines_open = true;
    while status.is_none() && ended.is_none() {
        tokio::select! {
            l = rx.recv(), if lines_open => match l {
                Some((err, l)) => {
                    let have = inner.signin.job().is_some_and(|v| v.address.is_some());
                    match rt.address_in(&l).filter(|_| !have) {
                        Some(a) => inner.signin.set_job(&id, |j| {
                            j.view.address = Some(a);
                            j.view.state = JobState::Waiting;
                        }),
                        None => said.hear(err, &l, inner.signin.code(&id).as_deref()),
                    }
                }
                None => lines_open = false,
            },
            s = child.wait() => status = s.ok(),
            _ = &mut cancel_rx => {
                let _ = child.kill().await;
                ended = Some((JobState::Cancelled, None));
            }
            _ = &mut deadline => {
                let _ = child.kill().await;
                ended = Some((JobState::Failed, Some(format!(
                    "No code came in {} minutes; the sign-in stopped.", JOB_SECS / 60
                ))));
            }
        }
    }
    // What it printed last, often the reason, can still be on its way when
    // the program is gone. A program it left behind can hold the pipe open,
    // so this doesn't wait for long.
    let code = inner.signin.code(&id);
    let more = tokio::time::Instant::now() + Duration::from_secs(1);
    while let Ok(Some((err, l))) = tokio::time::timeout_at(more, rx.recv()).await {
        said.hear(err, &l, code.as_deref());
    }
    // The address, the code, and the program's input are gone from here on.
    inner.signin.set_job(&id, |j| {
        j.code = None;
        j.view.address = None;
        j.stdin = None;
        j.cancel = None;
    });
    let exit = status.map(|s| s.to_string());
    let (state, error) = match (ended, status) {
        (Some(e), _) => e,
        (None, Some(s)) if s.success() => {
            let list = refresh(&inner).await;
            let h = rt.harness().as_str();
            if list.iter().any(|st| st.harness == h && st.signed_in) {
                // The account before, and who asked (§5.3: the account
                // check after a sign-in).
                let (was, by) = {
                    let job = inner.signin.job.lock().unwrap();
                    job.as_ref()
                        .filter(|j| j.view.id == id)
                        .map(|j| (j.was.clone(), j.view.by.clone()))
                        .unwrap_or_default()
                };
                check_account(&inner, h, was, &by);
                // A sign-in from the console always continues the paused
                // agents, even when the status read the same before, unless
                // the account changed.
                if hold(&inner, h).is_none() {
                    resume_paused(&inner, h);
                }
                (JobState::Done, None)
            } else {
                (
                    JobState::Failed,
                    Some("The program finished, but the node still isn't signed in.".to_owned()),
                )
            }
        }
        (None, s) => (
            JobState::Failed,
            Some(match said.reason(code.is_some()) {
                Some(t) => format!("The sign-in didn't finish: {t}"),
                None => format!(
                    "The sign-in program stopped{}.",
                    s.and_then(|s| s.code())
                        .map(|c| format!(" (exit {c})"))
                        .unwrap_or_default()
                ),
            }),
        ),
    };
    let by = inner.signin.job().map(|v| v.by).unwrap_or_default();
    inner.signin.set_job(&id, |j| {
        j.view.state = state;
        j.view.error = error;
    });
    let _ = inner.store.record_event(
        "node",
        "sign_in_ended",
        serde_json::json!({ "harness": rt.harness().as_str(), "by": by, "state": state }),
    );
    let exit = exit.unwrap_or_else(|| "stopped by the node".into());
    if state == JobState::Failed {
        let lines = said.lines.iter().map(|l| l.text.as_str());
        let output = lines.collect::<Vec<_>>().join(" | ");
        tracing::warn!(harness = %rt.harness().as_str(), ?state, %exit, %output, "sign-in ended");
    } else {
        tracing::info!(harness = %rt.harness().as_str(), ?state, %exit, "sign-in ended");
    }
}

/// A line the program printed, safe to show and log.
struct Line {
    text: String,
    /// It came on the program's error output.
    err: bool,
    /// It came after the code went in.
    coded: bool,
}

/// The last lines the program printed.
#[derive(Default)]
struct Said {
    lines: std::collections::VecDeque<Line>,
}

impl Said {
    fn hear(&mut self, err: bool, line: &str, code: Option<&str>) {
        if let Some(text) = speakable(line, code) {
            let coded = code.is_some();
            self.lines.push_back(Line { text, err, coded });
            if self.lines.len() > 20 {
                self.lines.pop_front();
            }
        }
    }

    /// The line that most likely says why the sign-in failed: the last one
    /// on the error output, else the last one. When a code went in, a line
    /// from before it isn't the reason. Neither is a line that introduces
    /// something ("If the browser didn't open, visit:") or tells what the
    /// program is about to do.
    fn reason(&self, coded: bool) -> Option<&str> {
        let can = |l: &&Line| {
            (l.coded || !coded) && !l.text.ends_with(':') && !l.text.starts_with("Opening browser")
        };
        let mut last = self.lines.iter().rev().filter(can);
        let any = last.clone().next();
        last.find(|l| l.err).or(any).map(|l| l.text.as_str())
    }
}

/// A line of the program's output, safe to show and log: `(address)` for an
/// address, `(removed)` for the code and anything else that looks like a
/// secret (a long run of letters and digits). Paths stay.
fn speakable(line: &str, code: Option<&str>) -> Option<String> {
    let mut t = strip_ansi(line);
    if let Some(code) = code {
        // Claude's code has two parts, `code#state`.
        for part in std::iter::once(code).chain(code.split('#')) {
            if part.len() >= 4 {
                t = t.replace(part, "(removed)");
            }
        }
    }
    let t = t
        .trim()
        .trim_start_matches("Paste code here if prompted >")
        .trim();
    let letters = |s: &str| s.chars().filter(|c| c.is_ascii_alphanumeric()).count();
    let words = t.split_whitespace().map(|w| {
        if w.contains("://") {
            "(address)"
        } else if w.split(['/', '\\', '.']).any(|p| letters(p) >= 20)
            || (w.contains(['+', '=', '#', '%']) && letters(w) >= 20)
        {
            "(removed)"
        } else {
            w
        }
    });
    let t = words.collect::<Vec<_>>().join(" ");
    let t: String = t.chars().take(300).collect();
    (!t.is_empty()).then_some(t)
}

/// This node's sign-ins and the sign-in running here, for the console.
pub fn status_json(inner: &NodeInner) -> serde_json::Value {
    serde_json::json!({
        "node": inner.node_name(),
        "signin": view(inner.signin.mine(), may_see_account(inner, &inner.node_name())),
        "runtimes": runtimes(inner).iter().map(|r| r.harness().as_str()).collect::<Vec<_>>(),
        // Without the address: anyone who may watch this node may read
        // this, and only the console that started the sign-in gets it.
        "job": inner.signin.job().map(|mut j| {
            j.address = None;
            j
        }),
    })
}

/// Check now, then every [`CHECK_SECS`].
pub fn spawn_loop(inner: Arc<NodeInner>) {
    load_accounts(&inner);
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(5)).await;
        loop {
            refresh(&inner).await;
            tokio::time::sleep(Duration::from_secs(CHECK_SECS)).await;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_claude_status() {
        let c = Claude {
            program: "claude".into(),
        };
        let r = c
            .parse_status(r#"{"loggedIn":true,"authMethod":"claude.ai","loginExpiresAt":"2027-01-05T12:31:41.147Z","subscriptionType":"max","email":"x","orgName":"Acme","orgId":"o-1"}"#)
            .unwrap();
        assert!(r.signed_in);
        assert_eq!(r.method.as_deref(), Some("claude.ai"));
        assert_eq!(r.plan.as_deref(), Some("max"));
        assert_eq!(r.ends_at.map(|t| t as i64), Some(1_799_152_301));
        assert_eq!(r.account.as_deref(), Some("x"));
        assert_eq!(r.org_name.as_deref(), Some("Acme"));
        assert_eq!(r.org_id.as_deref(), Some("o-1"));
        let out = c
            .parse_status(r#"{"loggedIn":false,"authMethod":"none","loginExpiresAt":null}"#)
            .unwrap();
        assert!(!out.signed_in);
        assert_eq!(out.method, None);
        assert_eq!(out.ends_at, None);
        assert!(c.parse_status("not json").is_none());
    }

    #[test]
    fn others_get_no_email_by_any_field() {
        let st = |org: &str| SignInStatus {
            harness: "claude".into(),
            signed_in: true,
            method: Some("claude.ai".into()),
            plan: Some("max".into()),
            ends_at: Some(9.0),
            checked_at: 1.0,
            account: Some("ana@x.test".into()),
            held_from: Some("ben@x.test".into()),
            org_name: Some(org.into()),
            org_id: Some("o-1".into()),
        };
        // A personal account's organization is named after its address.
        let list = vec![st("Acme"), st("ana@x.test's Organization")];
        assert_eq!(view(list.clone(), true), list);
        let cut = view(list, false);
        let text = serde_json::to_string(&cut).unwrap();
        assert!(!text.contains('@') && !text.contains("o-1"), "{text}");
        assert_eq!(cut[0].org_name.as_deref(), Some("Acme"));
        assert_eq!(cut[0].ends_at, Some(9.0));
        let mut d =
            serde_json::json!({ "harness": "claude", "was": "ben@x.test", "now": "ana@x.test" });
        event_without_account("sign_in_account_changed", &mut d);
        assert_eq!(d, serde_json::json!({ "harness": "claude" }));
    }

    #[test]
    fn finds_the_address() {
        let c = Claude {
            program: "claude".into(),
        };
        assert_eq!(
            c.address_in("\u{1b}[1mhttps://claude.ai/oauth/authorize?x=1\u{1b}[0m "),
            Some("https://claude.ai/oauth/authorize?x=1".to_owned())
        );
        assert_eq!(c.address_in("If the browser didn't open, visit:"), None);
    }

    #[test]
    fn errors_never_carry_codes_or_addresses() {
        let say = |l: &str| speakable(l, Some("short7#st8te")).unwrap();
        assert_eq!(
            say("Paste code here if prompted > OAuth error: invalid code"),
            "OAuth error: invalid code"
        );
        assert_eq!(
            say("visit https://claude.ai/x?c=1 now"),
            "visit (address) now"
        );
        assert_eq!(
            say("bad code abcdefghijklmnopqrstuvwxyz0123#state"),
            "bad code (removed)"
        );
        assert_eq!(
            say("code=short7 state=st8te"),
            "code=(removed) state=(removed)"
        );
        // The path in an error is what tells you where it went wrong.
        let e = "EACCES: permission denied, open '/data/home/.claude/.credentials.json'";
        assert_eq!(say(e), e);
        assert_eq!(speakable("  ", None), None);
    }

    #[test]
    fn a_failure_shows_the_error_and_not_a_prompt() {
        let mut s = Said::default();
        s.hear(false, "Opening browser to sign in…", None);
        s.hear(false, "If the browser didn't open, visit:", None);
        assert_eq!(s.reason(false), None);
        s.hear(false, "No network.", None);
        assert_eq!(s.reason(false), Some("No network."));
        // From before the code, so not why the code's sign-in failed.
        assert_eq!(s.reason(true), None);
        s.hear(true, "Login failed: EACCES", Some("abcd"));
        s.hear(false, "Press Enter to leave.", Some("abcd"));
        assert_eq!(s.reason(true), Some("Login failed: EACCES"));
    }
}
