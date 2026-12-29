//! Measurements (docs/MEASUREMENTS.md): counts, times, and sizes of how this
//! node behaves, kept on this node.
//!
//! Everything a node can measure is an entry in the list below, and nothing
//! outside this file can make an entry, so a name that isn't on the list
//! can't be recorded. A label takes only values from a fixed set; anything
//! else is recorded as `other`, so a name, a path, or an address never gets
//! in. `docs/MEASUREMENTS.md` is written from the list, and a test compares
//! them.
//!
//! One file a week in `<data-dir>/measurements`, kept a year. Figures are
//! kept apart by the version of Aspen that recorded them, to compare before
//! and after an update.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::node::NodeInner;
use crate::store::now_epoch;

/// The format of a week's file.
const FORMAT: u32 = 1;
/// Weeks kept, this one included.
const KEEP_WEEKS: i64 = 53;
const WEEK_SECS: i64 = 7 * 86_400;
/// Minutes between saves, and between samples of the node itself.
const SAVE_EVERY: u64 = 5;
const SAMPLE_EVERY: u64 = 10;
/// What a label's value becomes when it isn't one of the allowed ones.
const OTHER: &str = "other";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Unit {
    /// Only how many times it happened.
    Times,
    Milliseconds,
    Seconds,
    Bytes,
    Agents,
    Tokens,
    Items,
}

impl Unit {
    fn word(self) -> &'static str {
        match self {
            Unit::Times => "times",
            Unit::Milliseconds => "milliseconds",
            Unit::Seconds => "seconds",
            Unit::Bytes => "bytes",
            Unit::Agents => "agents",
            Unit::Tokens => "tokens",
            Unit::Items => "items",
        }
    }
}

/// What a label may hold.
#[derive(Clone, Copy)]
enum Label {
    /// A route of this node's API, as a pattern: `GET /agents/{name}/transcript`.
    Route,
    /// What a message between nodes is: an operation, or one of `FRAMES`.
    Message,
    /// One of Aspen's own tools.
    Tool,
    /// One of these.
    Of(&'static str, &'static [&'static str]),
}

/// Messages between nodes that aren't an operation.
const FRAMES: &[&str] = &[
    "bus",
    "bus_ack",
    "ev",
    "notice",
    "renew_refused",
    "renewed",
    "roster",
    "sub",
    "sub_end",
    "unsub",
    "update_hint",
];

impl Label {
    fn name(self) -> &'static str {
        match self {
            Label::Route => "route",
            Label::Message => "message",
            Label::Tool => "tool",
            Label::Of(name, _) => name,
        }
    }

    fn allows(self, v: &str) -> bool {
        match self {
            Label::Route => v
                .split_once(' ')
                .is_some_and(|(m, t)| crate::authz::route_need(m, t).is_some()),
            Label::Message => FRAMES.contains(&v) || crate::authz::op_need(v).is_some(),
            Label::Tool => crate::authz::tool_need(v).is_some(),
            Label::Of(_, all) => all.contains(&v),
        }
    }

    #[cfg(test)]
    fn says(self) -> String {
        match self {
            Label::Route => "`route`: a pattern such as `GET /agents/{name}/transcript`".into(),
            Label::Message => {
                "`message`: an operation such as `transcript`, or a kind such as `roster`".into()
            }
            Label::Tool => "`tool`: such as `bus_send`".into(),
            Label::Of(name, all) => format!(
                "`{name}`: {}",
                all.iter()
                    .map(|v| format!("`{v}`"))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        }
    }
}

/// One thing a node measures. To change an entry's ranges or labels, give it
/// a new name: readers add up figures from nodes with different versions.
/// Its fields are private to this file, so every
/// entry is on the list.
pub struct Measure {
    name: &'static str,
    unit: Unit,
    /// The upper end of each range; one more range holds what is above.
    ranges: &'static [u64],
    labels: &'static [Label],
    asks: &'static str,
}

impl Measure {
    /// A figure's label values, each checked again.
    fn labels_of(&self, key: &str) -> String {
        let values: Vec<&str> = key.split('|').collect();
        if self.labels.len() != values.len() {
            return if self.labels.is_empty() { "" } else { OTHER }.to_owned();
        }
        let all = self.labels.iter().zip(values);
        all.map(|(l, v)| if l.allows(v) { v } else { OTHER })
            .map(|v| format!("`{v}`"))
            .collect::<Vec<_>>()
            .join(", ")
    }
}

const STATUSES: &[&str] = &[
    "400", "401", "403", "404", "409", "410", "413", "422", "429", "500", "502", "503", "504",
];
/// The same, or no answer.
const ENDS: &[&str] = &[
    "none", "400", "401", "403", "404", "409", "410", "413", "422", "429", "500", "502", "503",
    "504",
];
const MS: &[u64] = &[10, 30, 100, 300, 1_000, 3_000, 10_000, 30_000];
const SECS: &[u64] = &[1, 5, 30, 60, 300, 900, 3_600, 21_600, 86_400];
const BYTES: &[u64] = &[1_000, 10_000, 100_000, 1_000_000, 10_000_000, 100_000_000];
const TOKENS: &[u64] = &[
    10_000, 50_000, 100_000, 300_000, 1_000_000, 3_000_000, 10_000_000,
];
const BIG: &[u64] = &[
    50_000_000,
    100_000_000,
    200_000_000,
    400_000_000,
    800_000_000,
    1_600_000_000,
    5_000_000_000,
];
const FEW: &[u64] = &[0, 1, 2, 5, 10, 20, 50];

/// The console's pages.
const PAGES: &[&str] = &[
    "attach",
    "changes",
    "files",
    "flow",
    "history",
    "mesh",
    "mesh_health",
    "mesh_machines",
    "mesh_map",
    "mesh_people",
    "mesh_setup",
    "now",
    "org",
    "plugins",
    "preview",
    "project",
    "projects",
    "search",
    "session",
    "settings",
    "subagent",
    "usage",
    "view",
    "workflow",
];

/// What people and agents can use, where a page or a tool's name doesn't
/// already say it.
const FEATURES: &[&str] = &[
    "agent_message",
    "agent_move",
    "agent_start",
    "bookmark",
    "branch",
    "channel",
    "decision",
    "goal",
    "linked_folder",
    "mention_file",
    "mention_name",
    "mention_work",
    "pin",
    "plugin",
    "project_file",
    "project_memory",
    "project_post",
    "push",
    "repo_copy",
    "search",
    "skill",
    "standard",
    "template",
    "upload",
    "work_item",
    "work_request",
];

/// The feature that a call to this route uses.
pub fn feature_of_route(method: &str, template: &str) -> Option<&'static str> {
    Some(match (method, template) {
        ("POST", "/agents") => "agent_start",
        ("POST", "/agents/{name}/move" | "/agents/{name}/move-repo" | "/agents/{name}/move-to") => {
            "agent_move"
        }
        ("POST", "/agents/{name}/bookmarks/{id}/resume") => "bookmark",
        ("POST", "/agents/{name}/branch") => "branch",
        ("POST", "/channels") => "channel",
        ("POST", "/boards/{id}/decisions") => "decision",
        ("POST", "/boards/{id}/links" | "/boards/{id}/links/{link}") => "linked_folder",
        ("POST", "/boards/{id}/pins") => "pin",
        ("PUT", "/plugins/library/{marketplace}/{plugin}") => "plugin",
        ("PUT", "/boards/{id}/files") => "project_file",
        ("POST", "/boards/{id}/memory" | "/boards/{id}/memory/forget") => "project_memory",
        ("POST", "/boards/{id}/post") => "project_post",
        ("POST", "/push/subscribe") => "push",
        ("POST", "/repos/export" | "/repos/import" | "/repos/transfers") => "repo_copy",
        ("GET", "/search" | "/boards/{id}/search") => "search",
        ("PUT", "/library/skills/{id}" | "/repo/skill") => "skill",
        (
            "POST",
            "/boards/{id}/standards/use"
            | "/boards/{id}/standards/review"
            | "/boards/{id}/standards/drafts/{did}/publish",
        ) => "standard",
        ("PUT", "/templates/{id}") | ("POST", "/templates/{id}/spawn") => "template",
        ("POST", "/boards/{id}/files/upload") => "upload",
        (
            "POST",
            "/boards/{id}/work"
            | "/boards/{id}/work/import"
            | "/boards/{id}/work/{wid}"
            | "/boards/{id}/work/{wid}/accept"
            | "/boards/{id}/work/{wid}/decline",
        ) => "work_item",
        ("POST", "/boards/{id}/work/request") => "work_request",
        _ => return None,
    })
}

/// The feature that a call to one of Aspen's tools uses.
pub fn feature_of_tool(tool: &str) -> Option<&'static str> {
    Some(match tool {
        "bus_send" => "agent_message",
        "project_post" => "project_post",
        "project_pin" => "pin",
        "project_write" => "project_file",
        "project_remember" | "project_forget" | "project_recall" => "project_memory",
        "project_search" => "search",
        "goal_met" => "goal",
        "goal_decide" => "decision",
        "standards_get" | "standards_review" => "standard",
        "work_add" | "work_update" | "work_claim" | "work_close" | "work_accept"
        | "work_decline" => "work_item",
        "work_request" => "work_request",
        _ => return None,
    })
}

const VIA: Label = Label::Of("via", &["direct", "relay"]);
const AFTER: Label = Label::Of("after", &["first", "stop", "update", "unclean"]);

macro_rules! measures {
    ($($id:ident = $name:literal, $unit:ident, $ranges:expr, [$($label:expr),*], $asks:literal;)*) => {
        $(pub static $id: Measure = Measure {
            name: $name,
            unit: Unit::$unit,
            ranges: $ranges,
            labels: &[$($label),*],
            asks: $asks,
        };)*
        /// Everything a node measures.
        pub static LIST: &[&Measure] = &[$(&$id),*];
    };
}

measures! {
    API_TIME = "api.time", Milliseconds, MS, [Label::Route],
        "How long does this node take to answer the console? Which page is the slowest in real use?";
    API_SIZE = "api.size", Bytes, BYTES, [Label::Route],
        "How big are the answers? Which one grows with the size of a project or transcript?";
    API_ERROR = "api.error", Times, &[], [
        Label::Route,
        Label::Of("status", STATUSES)
    ], "Which calls end in an error?";
    API_LEFT = "api.left", Times, &[], [Label::Route],
        "Which calls did the caller give up on before the answer?";
    LINK_SENT = "link.sent", Bytes, BYTES, [Label::Message, VIA],
        "What does the network carry between nodes and to consoles, and how much of it goes through a relay? Counts what this node sends, after it's sealed.";
    LINK_UP = "link.up", Times, &[], [VIA],
        "How often does a link to another node start?";
    LINK_DOWN = "link.down", Times, &[], [
        VIA,
        Label::Of("why", &["closed", "silent", "restarted", "removed", "untrusted"])
    ], "How often do links drop, and why? `restarted` means that the other node started again.";
    LINK_APART = "link.apart", Seconds, SECS, [],
        "After a link drops, how long until the two nodes are linked again?";
    LINK_MINUTES = "link.minutes", Times, &[], [Label::Of("state", &["direct", "relay", "none"])],
        "What share of the time is each other node linked? Adds one a minute for each node in the mesh, so a computer that is asleep counts as `none`.";
    CALL_TIME = "call.time", Milliseconds, MS, [Label::Message, VIA],
        "How long do other nodes take to answer this one?";
    CALL_FAILED = "call.failed", Times, &[], [
        Label::Message,
        Label::Of("why", &["timeout", "dropped", "not_linked", "forbidden", "older_version", "error"])
    ], "Which calls to other nodes fail, and how?";
    TOOL_TIME = "tool.time", Milliseconds, MS, [Label::Tool],
        "Which of Aspen's tools do agents use, and how long does each take?";
    TOOL_REFUSED = "tool.refused", Times, &[], [
        Label::Tool,
        Label::Of("why", &["bad_argument", "forbidden", "not_found", "wrong_state", "unknown_tool"])
    ], "Which tool descriptions mislead an agent into a call that is refused?";
    BUS_DELIVERED = "bus.delivered", Seconds, SECS, [
        Label::Of("urgency", &["gating", "normal", "notice", "ambient"])
    ], "How long does a message wait before its agent gets it? A message that is still waiting isn't counted yet.";
    UPDATE_ENDED = "update.ended", Times, &[], [
        Label::Of("what", &["aspen", "claude", "codex", "agy"]),
        Label::Of("how", &["updated", "already_newest", "failed", "timed_out", "interrupted", "rolled_back"])
    ], "Do updates work?";
    UPDATE_WAITED = "update.waited", Seconds, SECS, [],
        "How long does an update of Aspen wait for a quiet moment?";
    NODE_START = "node.start", Times, &[], [AFTER],
        "How often does the node start, and after what? `unclean` means that it didn't stop normally: a crash, a lost connection to its session, or a power cut.";
    NODE_AWAY = "node.away", Seconds, SECS, [AFTER],
        "How long was there no node? After an unclean stop, this can be up to 5 minutes too long.";
    AGENTS_BACK = "agents.back", Times, &[], [
        Label::Of("how", &["kept_running", "started_again", "ended_meanwhile", "unreachable", "failed"])
    ], "After the node starts, do its agents come back?";
    AGENTS_RUNNING = "agents.running", Agents, FEW, [],
        "How many agents run at once on this node? Read every 10 minutes.";
    NODE_MEMORY = "node.memory", Bytes, BIG, [],
        "Does the node's own memory grow over days? Read every 10 minutes.";
    STORE_SIZE = "store.size", Bytes, BIG, [],
        "How big is the node's database? Read every 10 minutes.";
    WORK_GIVEN = "work.given", Times, &[], [
        Label::Of("what", &["item", "heading"])
    ], "How often does Aspen give an idle agent its next work item? `heading` means one whose parts are all done, for a check of the whole.";
    WORK_STOPPED = "work.stopped", Times, &[], [
        Label::Of("then", &["asked", "operator_told", "lead_told"])
    ], "How often does an agent stop with an item in progress, and does asking it to go on help? The other two mean that it stopped again after it was asked: `lead_told` when the project's goal has a lead.";
    GOAL_STATE = "goal.state", Times, &[], [Label::Of("state", crate::project_goal::STATES)],
        "Where does the time go while a project has a goal? Adds one a minute for each, on the machine of its lead. `waiting_for_you` uses no turns.";
    GOAL_ENDED = "goal.ended", Times, &[], [Label::Of("how", &["met", "stopped"])],
        "Do projects reach their goals?";
    GOAL_RAN = "goal.ran", Seconds, SECS, [Label::Of("how", &["met", "stopped"])],
        "How long did a goal run, from when it was set?";
    GOAL_WAKE = "goal.wake", Times, &[], [Label::Of("reason", crate::steer::REASONS)],
        "What wakes the lead of a goal, and how often? One wake can have several reasons. `low` means that a member was about to run out of work.";
    GOAL_WAKE_RESULT = "goal.wake_result", Times, &[], [Label::Of("result", crate::steer::RESULTS)],
        "Is waking the lead worth its cost? What had changed on the project when the lead's turn ended: an item finished, added, or changed, a decision, or nothing. Other members can have done it.";
    GOAL_WAKE_TOKENS = "goal.wake_tokens", Tokens, TOKENS, [Label::Of("kind", &["new", "cached"])],
        "What does steering cost? What the lead's turns read after each wake, over all their requests.";
    GOAL_HELD = "goal.held", Times, &[], [Label::Of("by", crate::steer::HELD)],
        "What keeps Aspen from waking a lead who is needed? `limit` is the project's limit for a day.";
    GOAL_AHEAD = "goal.ready_ahead", Items, FEW, [],
        "How many items can a member go on with, without help? Read every 10 minutes for each member who takes work on a project with a goal. A lot of 0 means that the lead plans too late.";
    GOAL_CHOICE = "goal.choice", Times, &[], [Label::Of("undo", crate::project_goal::UNDO)],
        "How often does a team decide something without its operator, and how hard is it to undo?";
    GOAL_DECIDED = "goal.decided", Seconds, SECS, [Label::Of("answer", &["kept", "changed"])],
        "Do agents decide well? What the operator said when they looked at a choice, and how long it had been there.";
    GOAL_WAITED = "goal.waited_for_you", Seconds, SECS, [Label::Of("held_up", &["nothing", "work"])],
        "How long does an item wait for something only the operator can do, and did other items wait on it?";
    PAGE_OPEN = "page.open", Times, &[], [Label::Of("page", PAGES)],
        "Which pages of the console do people open?";
    PAGE_TIME = "page.time", Milliseconds, MS, [
        Label::Of("page", PAGES),
        Label::Of("load", &["first", "later"])
    ], "How long until a page of the console shows everything it asked for? `first` is the page that the console opened with, so it includes loading the console itself. A page that you leave or hide before then isn't counted. After 30 seconds it counts as above the highest range.";
    CONSOLE_TIME = "console.time", Milliseconds, MS, [Label::Route, VIA],
        "How long does the console wait for an answer, with the time on the network? Compare it with `api.time`, which is the node's part.";
    CONSOLE_ERROR = "console.error", Times, &[], [
        Label::Route,
        Label::Of("status", ENDS)
    ], "Which actions in the console end in an error? `none` means that no answer came. Reading a page isn't an action.";
    FEATURE_USED = "feature.used", Times, &[], [
        Label::Of("feature", FEATURES),
        Label::Of("by", &["person", "agent"])
    ], "Which features do people and agents use? Counts what worked. A page is in `page.open` instead, and a goal counts when it ends.";
}

/// What a console may send. Everything else is the node's own to record.
static FROM_CONSOLE: &[&Measure] = &[
    &PAGE_OPEN,
    &PAGE_TIME,
    &CONSOLE_TIME,
    &CONSOLE_ERROR,
    &FEATURE_USED,
];

/// At most this many figures in one call from a console.
pub const CONSOLE_MAX: usize = 500;

/// One figure from a console. A route comes as the path that was called;
/// the node keeps only its pattern.
#[derive(Debug, Deserialize)]
pub struct Sent {
    pub name: String,
    #[serde(default)]
    pub labels: Vec<String>,
    #[serde(default)]
    pub value: u64,
}

fn on_list(name: &str) -> Option<&'static Measure> {
    LIST.iter().copied().find(|m| m.name == name)
}

/// The list, for a reader of the figures.
pub fn list() -> Value {
    json!(LIST
        .iter()
        .map(|m| json!({
            "name": m.name,
            "unit": m.unit.word(),
            "ranges": m.ranges,
            "labels": m.labels.iter().map(|l| l.name()).collect::<Vec<_>>(),
            "asks": m.asks,
        }))
        .collect::<Vec<_>>())
}

/// How often, how much in all, and how many in each range.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct Figure {
    pub n: u64,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub sum: u64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ranges: Vec<u64>,
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

impl Figure {
    fn add(&mut self, m: &Measure, v: u64) {
        self.n = self.n.saturating_add(1);
        if m.ranges.is_empty() {
            return;
        }
        self.sum = self.sum.saturating_add(v);
        self.ranges.resize(m.ranges.len() + 1, 0);
        let i = m.ranges.partition_point(|&top| top < v);
        self.ranges[i] = self.ranges[i].saturating_add(1);
    }

    fn merge(&mut self, o: &Figure) {
        self.n = self.n.saturating_add(o.n);
        self.sum = self.sum.saturating_add(o.sum);
        self.ranges.resize(self.ranges.len().max(o.ranges.len()), 0);
        for (a, b) in self.ranges.iter_mut().zip(&o.ranges) {
            *a = a.saturating_add(*b);
        }
    }

    /// Made with this entry's ranges, so more can be added to it.
    fn fits(&self, m: &Measure) -> bool {
        if m.ranges.is_empty() {
            self.ranges.is_empty()
        } else {
            self.ranges.len() == m.ranges.len() + 1
        }
    }
}

/// Measurement name → label values, joined with `|` → figure.
type Figures = BTreeMap<String, BTreeMap<String, Figure>>;

/// What one version of Aspen recorded in a week.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct Part {
    pub since: f64,
    pub until: f64,
    pub figures: Figures,
}

/// One week's file.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct Week {
    pub v: u32,
    pub week: String,
    pub os: String,
    pub arch: String,
    pub saved_at: f64,
    /// The node stopped normally after this save.
    #[serde(default)]
    pub stopped: bool,
    pub by_version: BTreeMap<String, Part>,
}

impl Week {
    fn new(week: String) -> Self {
        Self {
            v: FORMAT,
            week,
            os: std::env::consts::OS.into(),
            arch: std::env::consts::ARCH.into(),
            ..Default::default()
        }
    }

    /// The version that recorded last.
    fn last_version(&self) -> Option<&str> {
        self.by_version
            .iter()
            .max_by(|a, b| a.1.until.total_cmp(&b.1.until))
            .map(|(v, _)| v.as_str())
    }
}

#[derive(Default)]
struct State {
    /// By the number of the week since 1970: this one, and an earlier one
    /// not saved yet.
    weeks: BTreeMap<i64, Week>,
    changed: bool,
    stopped: bool,
}

/// Records into memory; the loop saves to the week's file.
pub struct Recorder {
    version: String,
    /// None: kept in memory only (tests, a node with no data folder).
    dir: Option<PathBuf>,
    on: AtomicBool,
    /// The last lock anyone takes: nothing else is locked under it.
    state: Mutex<State>,
    /// One save at a time, so an earlier one never lands last.
    saving: Mutex<()>,
}

impl Recorder {
    pub fn new(version: String, data_dir: Option<&Path>) -> Self {
        Self {
            version,
            dir: data_dir.map(|d| d.join("measurements")),
            on: AtomicBool::new(data_dir.is_none_or(|d| crate::settings::load(d).measures())),
            state: Mutex::new(State::default()),
            saving: Mutex::new(()),
        }
    }

    pub fn on(&self) -> bool {
        self.on.load(Ordering::Relaxed)
    }

    /// Off stops recording; what was recorded stays.
    pub fn set_on(&self, on: bool) {
        self.on.store(on, Ordering::Relaxed);
    }

    /// It happened once.
    pub fn count(&self, m: &'static Measure, labels: &[&str]) {
        self.add_at(m, labels, 0, now_epoch());
    }

    /// A value, in the entry's unit.
    pub fn add(&self, m: &'static Measure, labels: &[&str], v: u64) {
        self.add_at(m, labels, v, now_epoch());
    }

    pub fn time(&self, m: &'static Measure, labels: &[&str], took: Duration) {
        let v = match m.unit {
            Unit::Milliseconds => took.as_millis() as u64,
            _ => took.as_secs(),
        };
        self.add(m, labels, v);
    }

    /// Seconds between two moments; a clock that went back counts as 0.
    pub fn since(&self, m: &'static Measure, labels: &[&str], from: f64) {
        self.add(m, labels, (now_epoch() - from).max(0.0) as u64);
    }

    /// A person or an agent used something. Nothing to record for None.
    pub fn used(&self, feature: Option<&'static str>, by: &str) {
        if let Some(f) = feature {
            self.count(&FEATURE_USED, &[f, by]);
        }
    }

    /// Figures from a console, each checked against the list. A name that
    /// isn't a console's to send, for example from a newer console, is
    /// skipped. How many were recorded.
    pub fn from_console(&self, sent: &[Sent]) -> usize {
        if !self.on() {
            return 0;
        }
        let mut kept = 0;
        for s in sent.iter().take(CONSOLE_MAX) {
            let Some(m) = FROM_CONSOLE.iter().copied().find(|m| m.name == s.name) else {
                continue;
            };
            if s.labels.len() != m.labels.len() {
                continue;
            }
            let labels: Vec<String> = m
                .labels
                .iter()
                .zip(&s.labels)
                .map(|(l, v)| match l {
                    Label::Route => crate::authz::pattern_of(v).unwrap_or_else(|| OTHER.into()),
                    _ => v.clone(),
                })
                .collect();
            let labels: Vec<&str> = labels.iter().map(String::as_str).collect();
            // Ten minutes is longer than anything a console waits for.
            self.add(m, &labels, s.value.min(600_000));
            kept += 1;
        }
        kept
    }

    fn add_at(&self, m: &'static Measure, labels: &[&str], v: u64, now: f64) {
        if !self.on() {
            return;
        }
        debug_assert_eq!(labels.len(), m.labels.len(), "{}", m.name);
        let key = m
            .labels
            .iter()
            .zip(labels)
            .map(|(l, v)| if l.allows(v) { *v } else { OTHER })
            .collect::<Vec<_>>()
            .join("|");
        let mut st = self.state.lock().unwrap();
        st.changed = true;
        let part = self.part(&mut st, now);
        part.until = now;
        part.figures
            .entry(m.name.to_owned())
            .or_default()
            .entry(key)
            .or_default()
            .add(m, v);
    }

    /// This week's figures for this version.
    fn part<'a>(&self, st: &'a mut State, now: f64) -> &'a mut Part {
        st.weeks
            .entry(week_no(now))
            .or_insert_with(|| Week::new(week_name(now)))
            .by_version
            .entry(self.version.clone())
            .or_insert_with(|| Part {
                since: now,
                ..Default::default()
            })
    }

    /// Go on with this week's file, and record how the node came to start.
    /// Figures recorded before this call are kept.
    fn start(&self, now: f64) {
        let last = self
            .dir
            .as_deref()
            .and_then(|d| files(d).pop())
            .and_then(|p| read(&p));
        if let Some(w) = last.as_ref().filter(|w| w.week == week_name(now)) {
            let mut st = self.state.lock().unwrap();
            let fresh = st.weeks.insert(week_no(now), w.clone());
            let part = self.part(&mut st, now);
            // A build with the same version can have other entries or ranges.
            part.figures.retain(|name, by| match on_list(name) {
                Some(m) => {
                    by.retain(|_, f| f.fits(m));
                    true
                }
                None => false,
            });
            let recorded = fresh.and_then(|mut w| w.by_version.remove(&self.version));
            for (name, by) in recorded.unwrap_or_default().figures {
                let into = part.figures.entry(name).or_default();
                for (k, f) in by {
                    into.entry(k).or_default().merge(&f);
                }
            }
        }
        let after = match &last {
            None => "first",
            Some(w) if w.last_version() != Some(&self.version) => "update",
            Some(w) if w.stopped => "stop",
            Some(_) => "unclean",
        };
        self.count(&NODE_START, &[after]);
        if let Some(w) = &last {
            self.since(&NODE_AWAY, &[after], w.saved_at);
        }
        self.save(now);
    }

    /// Write what changed, and delete what is over a year old.
    fn save(&self, now: f64) {
        let Some(dir) = self.dir.as_deref() else {
            return;
        };
        let _one = self.saving.lock().unwrap();
        let weeks = {
            let mut st = self.state.lock().unwrap();
            if !std::mem::take(&mut st.changed) {
                return;
            }
            let stopped = st.stopped;
            for w in st.weeks.values_mut() {
                w.saved_at = now;
                w.stopped = stopped;
            }
            let all = st.weeks.clone();
            st.weeks.retain(|no, _| *no >= week_no(now));
            all
        };
        let wrote = std::fs::create_dir_all(dir).and_then(|()| {
            weeks.values().try_for_each(|w| {
                let text = serde_json::to_string(w).map_err(std::io::Error::other)?;
                aspen_core::wholefile::write(&dir.join(format!("{}.json", w.week)), text)
            })
        });
        if let Err(e) = wrote {
            tracing::warn!(error = %e, "couldn't save the measurements");
            let mut st = self.state.lock().unwrap();
            st.changed = true;
            for (no, w) in weeks {
                st.weeks.entry(no).or_insert(w);
            }
            return;
        }
        let oldest = week_name(now - ((KEEP_WEEKS - 1) * WEEK_SECS) as f64);
        for p in files(dir) {
            if p.file_stem()
                .is_some_and(|s| *s.to_string_lossy() < oldest[..])
            {
                let _ = std::fs::remove_file(p);
            }
        }
    }

    /// The node is stopping: the last save, which says that it stopped
    /// normally.
    pub fn stop(&self) {
        {
            let mut st = self.state.lock().unwrap();
            // Nothing recorded: no week to mark.
            if st.weeks.is_empty() {
                return;
            }
            st.stopped = true;
            st.changed = true;
        }
        self.save(now_epoch());
    }

    /// This node's answer to a reader: whether it measures, and its weeks.
    pub fn answer(&self, max: usize) -> Value {
        json!({ "on": self.on(), "weeks": self.weeks(max.clamp(1, KEEP_WEEKS as usize)) })
    }

    /// The newest weeks, newest first, with what isn't saved yet.
    pub fn weeks(&self, max: usize) -> Vec<Week> {
        let held = self.state.lock().unwrap().weeks.clone();
        let mut all: BTreeMap<String, Week> =
            held.into_values().map(|w| (w.week.clone(), w)).collect();
        for p in self.dir.as_deref().map(files).unwrap_or_default() {
            let name = p.file_stem().unwrap_or_default().to_string_lossy();
            if !all.contains_key(&*name) {
                if let Some(w) = read(&p) {
                    all.insert(w.week.clone(), w);
                }
            }
        }
        all.into_values().rev().take(max).collect()
    }
}

/// Weeks since the Monday before 1970, which began on a Thursday.
fn week_no(now: f64) -> i64 {
    (now as i64 + 3 * 86_400).div_euclid(WEEK_SECS)
}

/// The names of this week and the one before.
pub fn this_and_last_week() -> (String, String) {
    let now = now_epoch();
    (week_name(now), week_name(now - WEEK_SECS as f64))
}

fn week_name(now: f64) -> String {
    crate::when::week(now as i64).unwrap_or_default()
}

/// The weeks on disk, oldest first. Only names a node gives are listed, so
/// nothing else in the folder is read or deleted.
fn files(dir: &Path) -> Vec<PathBuf> {
    let ours = |p: &PathBuf| {
        let name = p.file_name().unwrap_or_default().to_string_lossy();
        let b = name.as_bytes();
        name.len() == "2026-W52.json".len()
            && name.ends_with(".json")
            && &b[4..6] == b"-W"
            && b[..4].iter().chain(&b[6..8]).all(u8::is_ascii_digit)
    };
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(ours)
        .collect();
    v.sort();
    v
}

fn read(p: &Path) -> Option<Week> {
    let text = std::fs::read_to_string(p).ok()?;
    match serde_json::from_str::<Week>(&text) {
        Ok(w) if w.v == FORMAT => Some(w),
        Ok(w) => {
            tracing::warn!(file = %p.display(), format = w.v, "measurements in another format skipped");
            None
        }
        Err(e) => {
            tracing::warn!(file = %p.display(), error = %e, "measurements skipped");
            None
        }
    }
}

/// `direct` or `relay`, from a link's kind (`relay:<url>`).
pub fn via(kind: Option<&str>) -> &'static str {
    match kind {
        Some(k) if k.starts_with("relay") => "relay",
        _ => "direct",
    }
}

/// The kind of a tool's refusal, from its text, which isn't kept.
pub fn refusal(text: &str) -> &'static str {
    let t = text.to_lowercase();
    let has = |all: &[&str]| all.iter().any(|w| t.contains(w));
    if t.starts_with("forbidden") || has(&["topology is closed", "read-only"]) {
        "forbidden"
    } else if t.starts_with("unknown tool") {
        "unknown_tool"
    } else if t.starts_with("missing ")
        || has(&[
            " must be ",
            "say why",
            "say which",
            " needs ",
            "malformed",
            "nothing to change",
            "empty message",
            "too long",
            "too large",
        ])
    {
        "bad_argument"
    } else if has(&["already", " is done", "archived", "changed since"]) {
        "wrong_state"
    } else if t.starts_with("no ")
        || has(&[
            "not found",
            "no such",
            "no item",
            "no agent",
            "has no ",
            "unknown ",
            "isn't an open request",
            "not on ",
            "on no project",
            "nothing is ready",
        ])
    {
        "not_found"
    } else {
        OTHER
    }
}

/// At the node's start, before it takes its agents back.
pub fn on_start(inner: &Arc<NodeInner>) {
    inner.measure.start(now_epoch());
}

/// Every minute: the setting, and which nodes are linked. Less often: the
/// node itself, and a save.
pub fn spawn_loop(inner: Arc<NodeInner>) {
    tokio::spawn(async move {
        let mut minute = 0u64;
        loop {
            tokio::time::sleep(Duration::from_secs(60)).await;
            minute += 1;
            let i = inner.clone();
            let _ = tokio::task::spawn_blocking(move || tick(&i, minute)).await;
        }
    });
}

fn tick(inner: &Arc<NodeInner>, minute: u64) {
    let m = &inner.measure;
    if let Some(d) = inner.data_dir.as_deref() {
        m.set_on(crate::settings::load(d).measures());
    }
    if let Some(mesh) = inner.mesh() {
        let kinds = mesh.link_kind.lock().unwrap().clone();
        for p in mesh.peers() {
            if mesh.is_console(&p.cert.node) || p.cert.node == mesh.identity.node {
                continue;
            }
            let state = match kinds.get(&p.cert.node) {
                Some(k) if mesh.link_up(&p.cert.node) => via(Some(k)),
                _ => "none",
            };
            m.count(&LINK_MINUTES, &[state]);
        }
    }
    if minute.is_multiple_of(SAMPLE_EVERY) {
        let running = inner.sessions.lock().unwrap().len();
        m.add(&AGENTS_RUNNING, &[], running as u64);
        if let Some(b) = inner.host.own_memory() {
            m.add(&NODE_MEMORY, &[], b);
        }
        if let Some(d) = inner.data_dir.as_deref() {
            let db = crate::store::db_dir(d).join("bus.db");
            if let Ok(f) = std::fs::metadata(db) {
                m.add(&STORE_SIZE, &[], f.len());
            }
        }
    }
    if minute.is_multiple_of(SAVE_EVERY) {
        m.save(now_epoch());
    }
}

/// A value for a person: `300 ms`, `1.5 MB`.
fn say(unit: Unit, v: f64) -> String {
    let (n, u) = match unit {
        Unit::Milliseconds if v < 1e3 => (v, " ms"),
        Unit::Milliseconds => (v / 1e3, " s"),
        Unit::Seconds if v < 60.0 => (v, " s"),
        Unit::Seconds if v < 3_600.0 => (v / 60.0, " min"),
        Unit::Seconds => (v / 3_600.0, " h"),
        Unit::Bytes if v < 1e3 => (v, " bytes"),
        Unit::Bytes if v < 1e6 => (v / 1e3, " KB"),
        Unit::Bytes if v < 1e9 => (v / 1e6, " MB"),
        Unit::Bytes => (v / 1e9, " GB"),
        Unit::Tokens if v >= 1e6 => (v / 1e6, " million"),
        Unit::Tokens if v >= 1e3 => (v / 1e3, " thousand"),
        Unit::Times | Unit::Agents | Unit::Items | Unit::Tokens => (v, ""),
    };
    let n = format!("{n:.1}");
    format!("{}{u}", n.strip_suffix(".0").unwrap_or(&n))
}

/// The range that 95% of the values stay in.
fn most(m: &Measure, f: &Figure) -> String {
    let all: u64 = f.ranges.iter().sum();
    let mut seen = 0;
    let at = f.ranges.iter().position(|n| {
        seen += n;
        seen as f64 >= all as f64 * 0.95
    });
    match (at.and_then(|i| m.ranges.get(i)), m.ranges.last()) {
        (Some(top), _) => format!("up to {}", say(m.unit, *top as f64)),
        (None, Some(top)) => format!("over {}", say(m.unit, *top as f64)),
        (None, None) => String::new(),
    }
}

/// The figures of one or more machines as Markdown, for a person to read and
/// attach to an issue. It's written again from the list: a name or a label
/// that isn't on it, for example from a file someone edited, is left out or
/// shown as `other`.
pub fn report(machines: &[Vec<Week>]) -> String {
    // A version or a system's name, and nothing else.
    let plain = |s: &str| {
        let ok = |c: char| c.is_ascii_alphanumeric() || "._-+".contains(c);
        if !s.is_empty() && s.len() <= 40 && s.chars().all(ok) {
            s.to_owned()
        } else {
            "unknown".to_owned()
        }
    };
    let day = |at: f64| crate::when::day(at as i64).unwrap_or_default();
    let mut out = String::from(
        "# How Aspen behaved\n\n\
         This report comes from the measurements that Aspen keeps on each machine. It holds no \
         names of people, agents, machines, or projects, and no paths, addresses, or message text. \
         Read it before you share it.\n\n\
         For what each measurement means, see \
         <https://github.com/methodify/aspen/blob/main/docs/MEASUREMENTS.md>.\n",
    );
    for (i, weeks) in machines.iter().filter(|w| !w.is_empty()).enumerate() {
        out += &format!(
            "\n## Machine {}: {} {}\n",
            i + 1,
            plain(&weeks[0].os),
            plain(&weeks[0].arch)
        );
        let mut parts: BTreeMap<&str, Part> = BTreeMap::new();
        for (v, p) in weeks.iter().flat_map(|w| &w.by_version) {
            let into = parts.entry(v).or_insert_with(|| Part {
                since: p.since,
                ..Default::default()
            });
            into.since = into.since.min(p.since);
            into.until = into.until.max(p.until);
            for (name, by) in &p.figures {
                let to = into.figures.entry(name.clone()).or_default();
                for (k, f) in by {
                    to.entry(k.clone()).or_default().merge(f);
                }
            }
        }
        let mut parts: Vec<_> = parts.into_iter().collect();
        parts.sort_by(|a, b| b.1.until.total_cmp(&a.1.until));
        for (version, part) in parts {
            out += &format!(
                "\n### Aspen {}, {} to {}\n\n\
                 | Measurement | Of | Times | Average | 95% |\n|---|---|---|---|---|\n",
                plain(version),
                day(part.since),
                day(part.until)
            );
            for m in LIST {
                let mut by: BTreeMap<String, Figure> = BTreeMap::new();
                for (k, f) in part.figures.get(m.name).into_iter().flatten() {
                    by.entry(m.labels_of(k)).or_default().merge(f);
                }
                let mut by: Vec<_> = by.into_iter().collect();
                by.sort_by_key(|x| std::cmp::Reverse(x.1.n));
                for (of, f) in by {
                    let average = if m.ranges.is_empty() || f.n == 0 {
                        String::new()
                    } else {
                        say(m.unit, f.sum as f64 / f.n as f64)
                    };
                    out += &format!(
                        "| `{}` | {of} | {} | {average} | {} |\n",
                        m.name,
                        f.n,
                        most(m, &f)
                    );
                }
            }
        }
    }
    out
}

/// The file name for a report made now.
pub fn report_name() -> String {
    format!("aspen-report-{}.md", crate::when::local_stamp())
}

/// The part of docs/MEASUREMENTS.md that is made from the list.
#[cfg(test)]
fn page() -> String {
    let mut out = String::new();
    for m in LIST {
        out += &format!("\n### `{}`\n\n{}\n\n", m.name, m.asks);
        if m.ranges.is_empty() {
            out += "- **Keeps:** how many times.\n";
        } else {
            let top = m
                .ranges
                .iter()
                .map(|r| say(m.unit, *r as f64))
                .collect::<Vec<_>>()
                .join(", ");
            out += &format!(
                "- **Keeps:** how many, the total in {}, and how many were in each range: up to {top}, and above.\n",
                m.unit.word()
            );
        }
        for l in m.labels {
            out += &format!("- **By** {}.\n", l.says());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: f64 = 1_798_000_000.0; // Wednesday, 2026-12-23

    fn figure(r: &Recorder, name: &str, key: &str) -> Figure {
        let w = r.weeks(1).remove(0);
        w.by_version[&r.version]
            .figures
            .get(name)
            .and_then(|by| by.get(key))
            .cloned()
            .unwrap_or_default()
    }

    /// The page is made from the list. To write it again after a change to
    /// the list: `ASPEN_WRITE_DOCS=1 cargo test -p aspen-node measure`.
    #[test]
    fn the_page_matches_the_list() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/MEASUREMENTS.md");
        let text = std::fs::read_to_string(&path)
            .unwrap()
            .replace("\r\n", "\n");
        let mark = "<!-- Made from the list in crates/aspen-node/src/measure.rs. -->\n";
        let (head, made) = text.split_once(mark).expect("the mark is in the page");
        if std::env::var_os("ASPEN_WRITE_DOCS").is_some() {
            std::fs::write(&path, format!("{head}{mark}{}", page())).unwrap();
            return;
        }
        assert!(
            made == page(),
            "docs/MEASUREMENTS.md differs from the list; run: ASPEN_WRITE_DOCS=1 cargo test -p aspen-node measure"
        );
    }

    #[test]
    fn each_entry_is_listed_once_and_well_formed() {
        let mut seen = std::collections::HashSet::new();
        for m in LIST {
            assert!(seen.insert(m.name), "{} is listed twice", m.name);
            assert!(m.ranges.is_sorted(), "{}", m.name);
            assert_eq!(m.ranges.is_empty(), m.unit == Unit::Times, "{}", m.name);
            assert!(m.asks.contains('?'), "{} answers no question", m.name);
        }
    }

    #[test]
    fn a_label_never_holds_anything_but_its_set() {
        let r = Recorder::new("1.0.0".into(), None);
        r.count(&API_LEFT, &["GET /agents/{name}/transcript"]);
        r.count(&API_LEFT, &["GET /agents/ana@secret-repo"]);
        r.count(&TOOL_REFUSED, &["bus_send", "no agent named ana"]);
        r.add(&LINK_SENT, &["transcript", "relay"], 5);
        r.add(&LINK_SENT, &["roster", "https://relay.example"], 5);
        assert_eq!(figure(&r, "api.left", "GET /agents/{name}/transcript").n, 1);
        assert_eq!(figure(&r, "api.left", "other").n, 1);
        assert_eq!(figure(&r, "tool.refused", "bus_send|other").n, 1);
        assert_eq!(figure(&r, "link.sent", "transcript|relay").n, 1);
        assert_eq!(figure(&r, "link.sent", "roster|other").n, 1);
        let all = serde_json::to_string(&r.weeks(9)).unwrap();
        assert!(!all.contains("ana") && !all.contains("example"));
    }

    #[test]
    fn a_console_sends_only_what_is_its_own_and_no_path_is_kept() {
        let r = Recorder::new("1.0.0".into(), None);
        let sent = |name: &str, labels: &[&str], value| Sent {
            name: name.into(),
            labels: labels.iter().map(|l| l.to_string()).collect(),
            value,
        };
        let kept = r.from_console(&[
            sent("page.open", &["session"], 0),
            sent("page.time", &["ana's page", "first"], 40),
            sent(
                "console.time",
                &["GET /api/agents/ana%40secret/transcript?q=x", "relay"],
                u64::MAX,
            ),
            sent("console.error", &["POST /api/ana/secret", "none"], 0),
            sent("feature.used", &["mention_work", "person"], 0),
            // Not a console's to send, not on the list, and malformed.
            sent("node.start", &["unclean"], 0),
            sent("secret.name", &[], 0),
            sent("page.open", &[], 0),
        ]);
        assert_eq!(kept, 5);
        assert_eq!(figure(&r, "page.open", "session").n, 1);
        assert_eq!(figure(&r, "page.time", "other|first").sum, 40);
        let f = figure(&r, "console.time", "GET /agents/{name}/transcript|relay");
        assert_eq!((f.n, f.sum), (1, 600_000));
        assert_eq!(figure(&r, "console.error", "other|none").n, 1);
        assert_eq!(figure(&r, "feature.used", "mention_work|person").n, 1);
        let all = serde_json::to_string(&r.weeks(9)).unwrap();
        assert!(!all.contains("ana") && !all.contains("secret"));
        r.set_on(false);
        assert_eq!(r.from_console(&[sent("page.open", &["now"], 0)]), 0);
    }

    #[test]
    fn features_are_on_the_list_and_their_routes_exist() {
        let mut routes = 0;
        for (method, path, _) in crate::authz::ROUTES {
            if let Some(f) = feature_of_route(method, path) {
                assert!(FEATURES.contains(&f), "{f}");
                routes += 1;
            }
        }
        // Each route named in `feature_of_route`, so one that is renamed
        // doesn't stop counting without a word.
        assert_eq!(routes, 36);
        for t in [
            "bus_send",
            "project_pin",
            "work_close",
            "project_recall",
            "standards_get",
        ] {
            assert!(FEATURES.contains(&feature_of_tool(t).unwrap()));
            assert!(crate::authz::tool_need(t).is_some());
        }
    }

    #[test]
    fn values_go_into_their_range() {
        let r = Recorder::new("1.0.0".into(), None);
        for ms in [0, 10, 11, 30_001] {
            r.time(&API_TIME, &["GET /node"], Duration::from_millis(ms));
        }
        let f = figure(&r, "api.time", "GET /node");
        assert_eq!((f.n, f.sum), (4, 30_022));
        assert_eq!(f.ranges, [2, 1, 0, 0, 0, 0, 0, 0, 1]);
        r.set_on(false);
        r.count(&NODE_START, &["stop"]);
        assert_eq!(figure(&r, "node.start", "stop").n, 0);
    }

    #[test]
    fn a_week_is_kept_across_starts_and_versions() {
        let d = tempfile::tempdir().unwrap();
        let open = |v: &str| Recorder::new(v.into(), Some(d.path()));
        let now = now_epoch();

        let a = open("1.0.0");
        a.count(&LINK_UP, &["direct"]); // before the start is recorded
        a.start(now);
        assert_eq!(figure(&a, "node.start", "first").n, 1);
        assert_eq!(figure(&a, "node.away", "first").n, 0);
        a.count(&LINK_UP, &["direct"]);
        a.stop();

        let b = open("1.0.0");
        b.count(&LINK_UP, &["direct"]);
        b.start(now);
        assert_eq!(figure(&b, "link.up", "direct").n, 3);
        assert_eq!(figure(&b, "node.start", "stop").n, 1);
        assert_eq!(figure(&b, "node.away", "stop").n, 1);

        // No stop: the next start says so.
        let c = open("1.0.0");
        c.start(now);
        assert_eq!(figure(&c, "node.start", "unclean").n, 1);
        c.stop();

        // Another version keeps its figures apart.
        let e = open("1.1.0");
        e.start(now);
        assert_eq!(figure(&e, "node.start", "update").n, 1);
        assert_eq!(figure(&e, "link.up", "direct").n, 0);
        assert_eq!(e.weeks(9).len(), 1);
        assert_eq!(e.weeks(9)[0].by_version.len(), 2);
    }

    #[test]
    fn a_new_week_starts_a_new_file_and_a_year_is_kept() {
        let d = tempfile::tempdir().unwrap();
        let dir = d.path().join("measurements");
        std::fs::create_dir_all(&dir).unwrap();
        for f in ["2025-W52.json", "2026-W01.json", "notes.json"] {
            std::fs::write(dir.join(f), "{}").unwrap();
        }
        let r = Recorder::new("1.0.0".into(), Some(d.path()));
        r.add_at(&LINK_UP, &["direct"], 0, NOW);
        r.add_at(&LINK_UP, &["direct"], 0, NOW + 7.0 * 86_400.0);
        r.save(NOW + 7.0 * 86_400.0);
        let mut names: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        assert_eq!(
            names,
            [
                "2026-W01.json",
                "2026-W52.json",
                "2026-W53.json",
                "notes.json"
            ]
        );
        assert_eq!(r.state.lock().unwrap().weeks.len(), 1);
        // The damaged one is skipped.
        assert_eq!(r.weeks(9).len(), 2);
        assert_eq!(r.weeks(9)[0].week, "2026-W53");
    }

    #[test]
    fn weeks_begin_on_monday() {
        // 2026-12-21 is a Monday.
        let monday = 1_797_811_200.0;
        assert_eq!(week_no(monday - 1.0) + 1, week_no(monday));
        assert_eq!(week_no(monday), week_no(monday + 7.0 * 86_400.0 - 1.0));
        assert_eq!(week_name(monday - 1.0), "2026-W51");
        assert_eq!(week_name(monday), "2026-W52");
    }

    #[test]
    fn a_report_holds_only_what_is_on_the_list() {
        let r = Recorder::new("1.0.0".into(), None);
        for ms in [5, 5, 5_000] {
            r.time(&API_TIME, &["GET /agents"], Duration::from_millis(ms));
        }
        r.count(&LINK_DOWN, &["relay", "silent"]);
        r.add(&NODE_MEMORY, &[], 150_000_000);
        let mut weeks = r.weeks(9);
        // As if someone, or something, had written into the file.
        let mut odd = weeks[0].by_version["1.0.0"].clone();
        let figure = || BTreeMap::from([("ana@secret".to_owned(), Figure::default())]);
        odd.figures.insert("api.time".into(), figure());
        odd.figures.insert("secret.name".into(), figure());
        weeks[0].by_version.insert("/home/ana".into(), odd);
        weeks[0].os = "| ana |".into();
        let text = report(&[vec![], weeks]);
        assert!(!text.contains("ana") && !text.contains("secret"), "{text}");
        assert!(text.contains("## Machine 1: unknown "), "{text}");
        for line in [
            "| `api.time` | `GET /agents` | 3 | 1.7 s | up to 10 s |",
            "| `link.down` | `relay`, `silent` | 1 |  |  |",
            "| `node.memory` |  | 1 | 150 MB | up to 200 MB |",
        ] {
            assert!(text.contains(line), "{line}\n{text}");
        }
    }

    #[test]
    fn a_relay_address_is_only_relay() {
        assert_eq!(via(Some("relay:wss://relay.example/x")), "relay");
        assert_eq!(via(Some("direct")), "direct");
    }

    #[test]
    fn refusals_have_a_kind() {
        for (text, kind) in [
            (
                "forbidden: ana has no role that allows it here",
                "forbidden",
            ),
            ("unknown tool 'x'", "unknown_tool"),
            ("missing 'body'", "bad_argument"),
            (
                "status must be one of open, done, not \"x\"",
                "bad_argument",
            ),
            ("no item w-1 in this project", "not_found"),
            ("w-1 is already in progress with @ana", "wrong_state"),
            ("disk full", "other"),
        ] {
            assert_eq!(refusal(text), kind, "{text}");
        }
    }
}
