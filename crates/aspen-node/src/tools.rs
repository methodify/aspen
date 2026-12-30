//! The bus tools served to agents over the in-process MCP path.
//!
//! Tool descriptions ARE the contract — guidance delivered at the point of
//! use, traveling with the session (plumb's lesson). They also have to earn
//! their load: on current builds SDK-served tools arrive deferred and the
//! model reads the description to decide whether to load them.

use std::sync::Arc;

use serde_json::{json, Value};

use crate::node::{NodeInner, TurnState};

const BUS_SEND_DESC: &str = "Send a message to a peer agent, a repo channel, or the human operator \
on the aspen bus. `to` is '@name' (a peer in your repo), '@name@repo' (a peer in another repo; \
add '@node' only if that repo exists on several nodes), '#channel', or '@operator'. Every message is \
delivered now: an idle recipient starts a turn on it, and a busy one sees it at their next model \
request, without being interrupted. `urgency` changes none of that; the recipient reads it: \
'gating' says you can't go on without an answer, 'normal' is the default, and 'notice' says it's \
for information and needs no reply. A notice still costs an idle recipient a turn, so don't send \
one that nobody needs. A peer who is not running receives at \
their next session start. Delivery always carries everything pending in send order. There is \
no subject line; put everything in body. Silence from a peer never means your message was \
lost — check bus_status before concluding anything from silence.";
const BUS_STATUS_DESC: &str = "Who is on this bus: every agent, their repo channel, whether their \
session is running, whether they are mid-turn or idle, and how many messages are pending for \
them. Check here when a peer seems unresponsive before concluding a message was lost — \
silence usually means mid-turn or not running; it never means the bus dropped something.";
const BUS_INBOX_DESC: &str =
    "Read messages addressed to you that have not been delivered yet. You \
rarely need this: messages reach you as they are sent, during a turn or between turns. Reach for it to drain deliberately — e.g. before reporting status, so you are not \
reporting against a ruling you have not read.";

const PROJECT_LIST_DESC: &str = "The operator's projects you are on: each one's name, status, \
charter (its start) and team size. A project is a team the operator put together for one piece \
of work; its charter (in your instructions too) says what it is for.";
const PROJECT_GET_DESC: &str =
    "One of your projects in full: its charter, the team (each member's \
role from its own charter, node and state: running, idle, stopped or benched), the decisions \
pinned so far, where its shared files are, its files, and its pins: files and folders in the \
members' repos that the team refers to often (project_read 'pin:<id>' reads one, from any node).";
const PROJECT_POST_DESC: &str = "Post once to everyone else on a project, on the project's thread \
(instead of messaging each member). Delivered like bus_send: at once, and an idle member \
starts a turn on it. 'notice' tells them it needs no reply. kind 'decision' also pins the post as a \
decision: it heads the project's activity and every new member's briefing. Use it for what the \
team settled, not for progress.";
const PROJECT_FILES_DESC: &str = "List a project's shared files: path, size, who wrote it, when. \
The same files are a folder linked into your repo (.aspen/projects/<name>/, kept out of git); \
your own file tools work there too, and what you change there is shared within seconds.";
const PROJECT_READ_DESC: &str = "Read a project's shared file (text). `version` reads an earlier \
version by its sha (project_get lists none; the operator's console shows a file's history). \
A path 'pin:<id>' reads a pinned file in a member's repo, on whichever node it is; for a pinned \
folder, 'pin:<id>' lists it and 'pin:<id>/sub/file.md' reads a file in it (up to 1 MB of text).";
const PROJECT_PIN_DESC: &str = "Pin a file or folder in your own repo to a project, so the \
operator finds it in the project's Files tab and every member can read it with project_read \
'pin:<id>' from any node. Pin what the team keeps coming back to (a spec, a backlog, an API \
reference), not every file you write. The file stays in your repo; nothing is copied.";
const STANDARDS_LIST_DESC: &str = "The standards your project builds on: technical patterns taken \
from earlier projects, each with the version you use, one line on when it helps, and whether a \
later version is out.";
const STANDARDS_GET_DESC: &str = "Read one of your project's standards: the approach, the reason \
for it, and what to change. Its files are written under .aspen/standards/ in your repo, which Git \
leaves out; copy the ones you need into place with your own tools. With `changes` true, you get \
the difference between the version you use and the newest one instead. It also reads one that \
standards_list says your organization publishes and the project doesn't use yet.";
const STANDARDS_REVIEW_DESC: &str = "Answer about a new version of a standard your project uses, \
which closes its work item. `later`: the project stays on its version; with `until`, the question \
comes back on that date. `differs`: the project goes another way. `taken`: you ask the person who \
administers the project to take the new version, and the item goes to them.";
const SOURCE_REPOS_DESC: &str =
    "The code of your projects: the parts each project lists, what each is, \
and where it can be read, also when it isn't in your folder. For an agent on a library, also the \
repositories of the projects the library harvests. It names the ones you can't read now, and why.";
const SOURCE_SEARCH_DESC: &str = "Search code that isn't in your folder: a part of a project's code, or \
all of them, wherever each one is, by the text in files (`text`), by path (`name`), or both. Files that \
Git ignores and files that usually hold secrets are left out. For your own folder, use your own tools.";
const SOURCE_READ_DESC: &str =
    "Read a file, or list a folder, in a part of a project's code on any \
machine that lets the project read it. The first line of the answer says where it's from and which \
commit: keep it with whatever you take from the file. You can't change anything there.";
const SOURCE_LOG_DESC: &str = "The commits of a part of a project's code, newest first, with their \
messages, when it's in Git. Give a path for one file's history, which often says why it is the way it \
is.";
const LIBRARY_GUIDE_DESC: &str = "For an agent on a library: how to find patterns in a person's \
projects with them, what belongs in a standard and what doesn't, and how one is written. Read it before \
a harvest, and again when your conversation was compacted.";
const LIBRARY_LIST_DESC: &str = "For an agent on a library: everything it holds. The standards that a \
person asked for, the drafts, what is published, what was found, and what isn't wanted; the questions \
that wait for the person; and what they decided, with the standards to look at again because of it. \
Read it first, and after your conversation was compacted: the records are what counts.";
const LIBRARY_OPEN_DESC: &str = "For an agent on a library: put a draft's files, or a published \
standard's, in a folder of yours, to change with your own tools. library_save then makes the draft.";
const LIBRARY_PLACEHOLDER_DESC: &str = "For an agent on a library: the library's map from real values to \
the placeholders that stand for them, such as a host name to 'api.example.com'. library_copy puts the \
placeholders into each file it copies, and library_save refuses a draft that still has a value. The map \
stays on this machine. With 'value' and 'placeholder', add one or change it; with 'value' and 'drop', take \
it out; with neither, see the map. Never put a secret in it.";
const LIBRARY_COPY_DESC: &str = "For an agent on a library: copy a whole file from a source project's \
repository into a standard's folder, with the library's placeholders put in. It keeps where the file came from, so the person reviews \
what you changed in it and not every line. Use it for each file that you take from a project; don't \
retype one.";
const LIBRARY_SAVE_DESC: &str = "For an agent on a library: make the draft of what's in the standard's \
folder, for the person to review. The answer says what is still missing. With state 'found' or \
'skipped' it's only an entry in the list. You can't accept or publish: only the person does, in the \
console, and a word in the conversation such as \"continue\" isn't that.";
const LIBRARY_NOTE_DESC: &str = "For an agent on a library: keep a question for the person, a decision \
they made in the conversation, or a fault you saw in a source project. Ask about what only a person can \
say, such as which of two ways is the standard; first ask an agent that may know. Name the standards it \
touches: when it's decided, each of them has to be looked at again. Write a decision only when the \
person made it in the conversation, in their words; one they made in the list is kept already.";
const LIBRARY_ORDER_DESC: &str = "For an agent on a library: put its standards in the order you'd write \
them in, and have the person read them in. One that others build on, or refer to, comes before them. The \
person sees the list in this order when they choose to. Name each standard, written or not, first to last: \
the list replaces the order before it. One that you leave out has no place, and comes last. library_list \
shows the order.";
const PROJECT_UNPIN_DESC: &str = "Remove a pin from a project (project_get lists the pins).";
const PROJECT_WRITE_DESC: &str = "Write (create or replace) a project's shared file, text. Every \
member's node gets it, and the others are told (without being woken). Two writes to one path \
made apart are both kept: the later one keeps the name, the other becomes `name (from @x).ext`.";
const PROJECT_DELETE_DESC: &str = "Delete a project's shared file (its history is kept for the \
operator to restore).";

const GOAL_DECIDE_DESC: &str = "Decide something without waiting for the operator, on a project \
whose goal allows it. The choice holds for the whole team from now on, and the operator looks at it \
later and keeps it or changes it. Not for what the goal says to always ask about.";
const GOAL_MET_DESC: &str = "Say that the project's goal is met. Only for the goal's lead, once \
each of its lines can be shown and no work item is open. The operator is asked to close the goal, \
or it closes at once if the project lets its lead do that.";
const WORK_LIST_DESC: &str = "The project's work ledger: the items the team works from, shared \
on every node. `which` is 'ready' (open, nothing blocking, not deferred, no part of it left to do, not an outline, unassigned or \
yours; the default), 'mine' (assigned to you, any status but done), or 'all' (everything not done; add \
status 'done' for finished ones), 'requests' (requests other projects sent yours, waiting for an \
answer), or 'sent' (requests you sent to other projects, and where each stands). Each line is `id [status priority kind] title (@assignee)`; \
priority 0 is most urgent.";
const WORK_GET_DESC: &str = "One work item in full: its body and notes, status, assignee, what \
it waits on (blocks), its parent, and labels.";
const WORK_ADD_DESC: &str = "Add an item to the project's work ledger, for you or a teammate. \
Add what the team should do, not every step you take yourself. `blocks` lists ids it waits on; \
`found_from` is the item you were on when you found this one. An item with others under it \
(their `parent`) is a heading: nobody is given it until they're all done, and then its assignee \
gets it, to check the whole. For work that is planned and not detailed enough to start, add the \
label 'outline': nobody is given it until you take the label off or add its parts.";
const WORK_UPDATE_DESC: &str = "Change a work item: status (open, in_progress, blocked, \
deferred, done), a note (appended to the body with your name and the time; use it for progress \
worth keeping), priority, assignee (an agent's address or 'operator'; '' clears it), blocks, \
labels, title or body. Use work_close to finish one.";
const WORK_CLAIM_DESC: &str = "Take a work item: it becomes in progress and yours. `id` is an \
item's id, or 'next' for the best ready one (assigned to you first, then unassigned by \
priority). Two members who claim one item at once on different nodes: the earlier claim keeps \
it, and the other is told.";
const WORK_CLOSE_DESC: &str = "Finish a work item, with a short reason (what was done, or why \
it won't be). Items it blocked become ready, and so does its heading when this was the last part.";
const WORK_REQUEST_DESC: &str = "Ask another project for work, without joining it. `project` is \
the project you ask (its name or id); the request lands in its ledger as kind 'request', and \
nobody there takes it until a member accepts it. You are told when it's accepted or declined, \
and again when an accepted request is closed. To see where your requests stand, use work_list \
with which 'sent'. For work in your own project, use work_add, unless your person's role there \
only allows requests.";
const WORK_ACCEPT_DESC: &str = "Accept a request another project sent yours: it becomes an \
ordinary item (kind task unless you say otherwise), ready for the team, and the sender is told. \
work_list with which 'requests' lists the open ones.";
const WORK_DECLINE_DESC: &str = "Decline a request another project sent yours, with a reason \
the sender reads. The request is closed.";

const REMEMBER_DESC: &str = "Add a note to the project's memory, which every member carries in \
its start instructions: a lesson the team should keep (\"the staging deploy needs --no-cache\"), not \
a status update. The same key replaces the note. Types: project (how the work goes), feedback \
(what the operator asked for), reference (where something lives).";
const RECALL_DESC: &str = "Read the project's memory: every note, or those matching a word. Start \
instructions carry the newest notes; this finds the older ones too.";
const SEARCH_DESC: &str = "Search the project, across every node: its files, Brief, decisions, \
notes, work items, messages, and its members' transcripts. Ranked, best first. Use it to find what \
was said or decided before (\"why did we pick SQLite\"). `kind` narrows it: transcript, file, \
brief, decision, memory, work, message.";
const FORGET_DESC: &str = "Remove a note from the project's memory, by its key, when it is wrong \
or no longer true.";

const CONSULT_DESC: &str = "Ask a side copy of another agent, on any linked node, a question and get \
its answer: why something was done, what it thinks of a draft, where something is. The copy knows what \
that agent knows and can read its repository, and nothing else. The agent itself isn't interrupted and \
never sees it, and it can be stopped. Go on with the same copy by passing its id as `copy`. The first \
question rereads that agent's whole context on the operator's plan, so put your questions together, and \
close the copy when you're done. An answer is what a copy remembers or infers, not a ruling: check what \
matters. To ask another person's agent, pass a `project` you're both on: with no question you get the \
agents that answer for it and when to ask each, at no cost, and their person's plan pays for an answer. \
To ask for work, or to reach the agent itself, use bus_send.";

fn library_arg() -> Value {
    json!({ "type": "string", "description": "The library's name or id; leave it out when you are on just one." })
}

fn source_arg() -> Value {
    json!({ "type": "string", "description": "Only this project, or for a library this source project: its name or id." })
}

fn project_arg() -> Value {
    json!({ "type": "string", "description": "The project's name or id; leave it out when you are on just one." })
}

fn bus_send_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "to": { "type": "string", "description": "'@agent', '#channel', '@operator', or '@person:<handle>'. bus_status lists who exists." },
            "body": { "type": "string", "description": "The whole message." },
            "urgency": { "type": "string", "enum": ["gating", "normal", "notice"], "default": "normal" },
            "thread": { "type": "string", "description": "Optional thread id grouping an exchange; no effect on delivery." },
            "record": { "type": "string", "description": "Durable record this is about (issue id, doc path), if any — the message is the notification; the record is where it lives." }
        },
        "required": ["to", "body"]
    })
}

/// The bus tools as a harness-neutral provider (aspen-core `ToolProvider`):
/// Claude mounts it as an in-process MCP server, Codex reaches it through
/// the `aspen mcp` stdio bridge.
pub struct BusTools {
    inner: Arc<NodeInner>,
    me: String,
    /// For a side copy of `me`: nothing is written, and no machine started.
    copy: bool,
}

pub fn build_tools(inner: Arc<NodeInner>, me: String) -> Arc<dyn aspen_core::ToolProvider> {
    Arc::new(BusTools {
        inner,
        me,
        copy: false,
    })
}

/// A tool for a side copy that answers `me`'s own person (copytools.rs says
/// which): as the agent, without anything that writes or starts a machine.
pub(crate) fn for_own_copy(
    inner: &Arc<NodeInner>,
    me: &str,
    name: &str,
    args: Value,
) -> Result<String, String> {
    use aspen_core::ToolProvider;
    BusTools {
        inner: inner.clone(),
        me: me.to_owned(),
        copy: true,
    }
    .call(name, args)
}

/// A tool for a side copy that answers another person about `b`. It runs as
/// that person (`caller::current`), and what's only the agent's own is left
/// out: its standing, its folders, and its other projects.
pub(crate) fn for_asker(
    inner: &Arc<NodeInner>,
    me: &str,
    b: &crate::store::Board,
    asker: &crate::asking::Asker,
    name: &str,
    args: Value,
) -> Result<String, String> {
    use crate::measure::{refusal, TOOL_REFUSED, TOOL_TIME};
    let started = std::time::Instant::now();
    let r = match name {
        "project_get" => Ok(project_text(inner, me, b, true)),
        "project_files" => Ok(files_text(inner, b, None)),
        "project_read" => match str_arg(&args, "path").map(str::trim) {
            Ok(p) if p.starts_with("pin:") => {
                crate::pins::block(crate::code::read_pin(inner, b, me, asker, p))
                    .and_then(|r| r)
                    .map_err(|e| format!("{e:#}"))
            }
            _ => file_text(inner, b, &args, None),
        },
        "project_search" => search_project(inner, b, &args),
        "project_recall" => memory_tool(inner, me, b, name, &args),
        "work_list" if args["which"] == "sent" => sent_text(inner, b),
        "work_list" | "work_get" => work_tool(inner, me, b, name, &args),
        "standards_list" | "standards_get" => {
            crate::standards::tool(inner, me, b, name, &args, false).map_err(|e| format!("{e:#}"))
        }
        "source_repos" | "source_search" | "source_read" | "source_log" => {
            let reads = crate::sources::Reads::Asker { me, b, asker };
            crate::sources::tool(inner, &reads, name, &args).map_err(|e| format!("{e:#}"))
        }
        other => Err(format!("{other:?} doesn't work in a side copy")),
    };
    let m = &inner.measure;
    m.time(&TOOL_TIME, &[name], started.elapsed());
    if let Err(e) = &r {
        m.count(&TOOL_REFUSED, &[name, refusal(e)]);
    }
    r
}

/// `project_search` for a side copy, on this node's own index.
fn search_project(
    inner: &Arc<NodeInner>,
    b: &crate::store::Board,
    args: &Value,
) -> Result<String, String> {
    let query = str_arg(args, "query")?;
    let kind = args.get("kind").and_then(|v| v.as_str()).unwrap_or("");
    if !kind.is_empty() && !crate::copytools::KINDS.contains(&kind) {
        return Err(format!(
            "a side copy searches {}, and not {kind:?}",
            crate::copytools::KINDS.join(", ")
        ));
    }
    let kinds: Vec<String> = crate::copytools::KINDS
        .iter()
        .filter(|k| kind.is_empty() || **k == kind)
        // What the project turned off is still in the index.
        .filter(|k| match **k {
            "work" => crate::projects::work_on(b),
            "memory" => crate::projects::memory_on(b),
            _ => true,
        })
        .map(|k| k.to_string())
        .collect();
    let limit = args["limit"].as_u64().unwrap_or(15).clamp(1, 50) as usize;
    let v = if kinds.is_empty() {
        json!({})
    } else {
        crate::search::of_project(inner, b, query, &kinds, limit)?
    };
    Ok(search_text(&b.name, query, &v))
}

/// The requests a project sent: the ones to projects that the caller can
/// read, and a count of the others.
fn sent_text(inner: &Arc<NodeInner>, b: &crate::store::Board) -> Result<String, String> {
    if !crate::projects::work_on(b) {
        return Err(format!("\u{201c}{}\u{201d} doesn't use work items", b.name));
    }
    let (seen, not): (Vec<_>, Vec<_>) = crate::work::sent_from(inner, &b.id)
        .into_iter()
        .partition(|w| crate::authz::may_read_project(inner, &w.project));
    let mut out = format!(
        "{} request(s) that \u{201c}{}\u{201d} sent to other projects, newest first:\n",
        seen.len(),
        b.name
    );
    for w in &seen {
        out.push_str(&sent_line(inner, w));
    }
    if !not.is_empty() {
        out.push_str(&format!(
            "{} request(s) went to projects that the asker can't read.\n",
            not.len()
        ));
    }
    Ok(out)
}

fn sent_line(inner: &Arc<NodeInner>, w: &crate::work::WorkItem) -> String {
    let to = crate::boards::find(inner, &w.project)
        .map(|b| b.name)
        .unwrap_or_else(|| w.project.clone());
    format!(
        "{} to \u{201c}{to}\u{201d}: {} — {}\n",
        w.id,
        w.title,
        crate::work::request_state(w)
    )
}

impl aspen_core::ToolProvider for BusTools {
    fn list(&self) -> Vec<aspen_core::ToolDef> {
        vec![
            aspen_core::ToolDef {
                name: "bus_send",
                description: BUS_SEND_DESC.into(),
                input_schema: bus_send_schema(),
            },
            aspen_core::ToolDef {
                name: "bus_status",
                description: BUS_STATUS_DESC.into(),
                input_schema: json!({ "type": "object", "properties": {} }),
            },
            aspen_core::ToolDef {
                name: "bus_inbox",
                description: BUS_INBOX_DESC.into(),
                input_schema: json!({ "type": "object", "properties": {} }),
            },
            aspen_core::ToolDef {
                name: "agent_consult",
                description: CONSULT_DESC.into(),
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "agent": { "type": "string", "description": "'@name', '@name@repo', or '@name@repo@node'. Not needed with `copy`." },
                        "project": { "type": "string", "description": "Ask an agent that answers for this project: its name or id. Leave out `question` to see who answers." },
                        "question": { "type": "string", "description": "The question, with what the copy needs to answer it. Pass drafts in `files`." },
                        "files": { "type": "array", "items": { "type": "string" }, "description": "Text files in your own folder that the question is about, such as a draft. The copy gets each one in full. 256 KB at most." },
                        "copy": { "type": "string", "description": "The id of an open side copy, to go on with it." },
                        "close": { "type": "boolean", "description": "With `copy`: close it. No question is asked." },
                        "large_ok": { "type": "boolean", "description": "Set it after you were told that this agent holds a lot of context, when the answer is worth the cost. Your question is kept: leave it out." }
                    }
                }),
            },
            aspen_core::ToolDef {
                name: "project_list",
                description: PROJECT_LIST_DESC.into(),
                input_schema: json!({ "type": "object", "properties": {} }),
            },
            aspen_core::ToolDef {
                name: "project_get",
                description: PROJECT_GET_DESC.into(),
                input_schema: json!({ "type": "object", "properties": { "project": project_arg() } }),
            },
            aspen_core::ToolDef {
                name: "project_post",
                description: PROJECT_POST_DESC.into(),
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "project": project_arg(),
                        "body": { "type": "string", "description": "The whole post." },
                        "kind": { "type": "string", "enum": ["message", "decision"], "default": "message" },
                        "urgency": { "type": "string", "enum": ["normal", "notice"], "default": "normal" }
                    },
                    "required": ["body"]
                }),
            },
            aspen_core::ToolDef {
                name: "project_files",
                description: PROJECT_FILES_DESC.into(),
                input_schema: json!({ "type": "object", "properties": { "project": project_arg() } }),
            },
            aspen_core::ToolDef {
                name: "project_read",
                description: PROJECT_READ_DESC.into(),
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "project": project_arg(),
                        "path": { "type": "string", "description": "Relative to the project's files, e.g. 'specs/api.md'." },
                        "version": { "type": "string", "description": "An earlier version's sha." }
                    },
                    "required": ["path"]
                }),
            },
            aspen_core::ToolDef {
                name: "project_write",
                description: PROJECT_WRITE_DESC.into(),
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "project": project_arg(),
                        "path": { "type": "string", "description": "Relative, e.g. 'specs/api.md'; folders are made as needed." },
                        "content": { "type": "string", "description": "The whole file." }
                    },
                    "required": ["path", "content"]
                }),
            },
            aspen_core::ToolDef {
                name: "project_pin",
                description: PROJECT_PIN_DESC.into(),
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "project": project_arg(),
                        "path": { "type": "string", "description": "Relative to your repo (e.g. 'docs/BACKLOG.md'), or absolute inside it. A folder pins the folder." },
                        "label": { "type": "string", "description": "Optional short name to show instead of the path." }
                    },
                    "required": ["path"]
                }),
            },
            aspen_core::ToolDef {
                name: "project_unpin",
                description: PROJECT_UNPIN_DESC.into(),
                input_schema: json!({
                    "type": "object",
                    "properties": { "project": project_arg(), "pin": { "type": "string", "description": "The pin's id, as in 'pin:<id>'." } },
                    "required": ["pin"]
                }),
            },
            aspen_core::ToolDef {
                name: "work_list",
                description: WORK_LIST_DESC.into(),
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "project": project_arg(),
                        "which": { "type": "string", "enum": ["ready", "mine", "all", "requests", "sent"], "default": "ready" },
                        "status": { "type": "string", "enum": ["open", "in_progress", "blocked", "deferred", "done"], "description": "Only items with this status (with 'all')." },
                        "label": { "type": "string", "description": "Only items with this label." }
                    }
                }),
            },
            aspen_core::ToolDef {
                name: "work_get",
                description: WORK_GET_DESC.into(),
                input_schema: json!({
                    "type": "object",
                    "properties": { "project": project_arg(), "id": { "type": "string", "description": "e.g. 'w-3f9a'." } },
                    "required": ["id"]
                }),
            },
            aspen_core::ToolDef {
                name: "work_add",
                description: WORK_ADD_DESC.into(),
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "project": project_arg(),
                        "title": { "type": "string" },
                        "body": { "type": "string", "description": "What done looks like, and anything the taker needs (markdown)." },
                        "kind": { "type": "string", "enum": ["task", "bug", "question"], "default": "task" },
                        "priority": { "type": "integer", "minimum": 0, "maximum": 3, "default": 2 },
                        "assignee": { "type": "string", "description": "An agent's address, or 'operator'. Leave it out for anyone." },
                        "blocks": { "type": "array", "items": { "type": "string" }, "description": "Ids of items this one waits on." },
                        "parent": { "type": "string" },
                        "found_from": { "type": "string" },
                        "labels": { "type": "array", "items": { "type": "string" } }
                    },
                    "required": ["title"]
                }),
            },
            aspen_core::ToolDef {
                name: "work_update",
                description: WORK_UPDATE_DESC.into(),
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "project": project_arg(),
                        "id": { "type": "string" },
                        "status": { "type": "string", "enum": ["open", "in_progress", "blocked", "deferred", "done"] },
                        "note": { "type": "string" },
                        "priority": { "type": "integer", "minimum": 0, "maximum": 3 },
                        "assignee": { "type": "string" },
                        "blocks": { "type": "array", "items": { "type": "string" } },
                        "parent": { "type": "string", "description": "The item this one is part of; '' clears it." },
                        "labels": { "type": "array", "items": { "type": "string" } },
                        "title": { "type": "string" },
                        "body": { "type": "string", "description": "Replaces the body; prefer note to add to it." }
                    },
                    "required": ["id"]
                }),
            },
            aspen_core::ToolDef {
                name: "work_claim",
                description: WORK_CLAIM_DESC.into(),
                input_schema: json!({
                    "type": "object",
                    "properties": { "project": project_arg(), "id": { "type": "string", "description": "An item's id, or 'next'." } },
                    "required": ["id"]
                }),
            },
            aspen_core::ToolDef {
                name: "work_close",
                description: WORK_CLOSE_DESC.into(),
                input_schema: json!({
                    "type": "object",
                    "properties": { "project": project_arg(), "id": { "type": "string" }, "reason": { "type": "string" } },
                    "required": ["id", "reason"]
                }),
            },
            aspen_core::ToolDef {
                name: "work_request",
                description: WORK_REQUEST_DESC.into(),
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "project": { "type": "string", "description": "The project you ask: its name or id." },
                        "title": { "type": "string" },
                        "body": { "type": "string", "description": "What you need and why, and what done looks like (markdown)." },
                        "from": { "type": "string", "description": "Your project that asks, when you're on more than one: its name or id." }
                    },
                    "required": ["project", "title"]
                }),
            },
            aspen_core::ToolDef {
                name: "work_accept",
                description: WORK_ACCEPT_DESC.into(),
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "project": project_arg(),
                        "id": { "type": "string" },
                        "kind": { "type": "string", "enum": ["task", "bug", "question"], "default": "task" },
                        "priority": { "type": "integer", "minimum": 0, "maximum": 3 },
                        "assignee": { "type": "string", "description": "An agent's address, or 'operator'. Leave it out for anyone." }
                    },
                    "required": ["id"]
                }),
            },
            aspen_core::ToolDef {
                name: "work_decline",
                description: WORK_DECLINE_DESC.into(),
                input_schema: json!({
                    "type": "object",
                    "properties": { "project": project_arg(), "id": { "type": "string" }, "reason": { "type": "string" } },
                    "required": ["id", "reason"]
                }),
            },
            aspen_core::ToolDef {
                name: "project_remember",
                description: REMEMBER_DESC.into(),
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "project": project_arg(),
                        "key": { "type": "string", "description": "A short name for the note, e.g. staging-deploy." },
                        "text": { "type": "string" },
                        "type": { "type": "string", "enum": ["project", "feedback", "reference"] }
                    },
                    "required": ["key", "text"]
                }),
            },
            aspen_core::ToolDef {
                name: "project_recall",
                description: RECALL_DESC.into(),
                input_schema: json!({
                    "type": "object",
                    "properties": { "project": project_arg(), "word": { "type": "string" } }
                }),
            },
            aspen_core::ToolDef {
                name: "project_search",
                description: SEARCH_DESC.into(),
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "project": project_arg(),
                        "query": { "type": "string", "description": "Words to find; every word must appear." },
                        "kind": { "type": "string", "description": "Kinds, comma-separated: transcript, file, brief, decision, memory, work, message. Leave it out for every kind." },
                        "limit": { "type": "integer", "minimum": 1, "maximum": 50 }
                    },
                    "required": ["query"]
                }),
            },
            aspen_core::ToolDef {
                name: "project_forget",
                description: FORGET_DESC.into(),
                input_schema: json!({
                    "type": "object",
                    "properties": { "project": project_arg(), "key": { "type": "string" } },
                    "required": ["key"]
                }),
            },
            aspen_core::ToolDef {
                name: "standards_list",
                description: STANDARDS_LIST_DESC.into(),
                input_schema: json!({
                    "type": "object",
                    "properties": { "project": project_arg() }
                }),
            },
            aspen_core::ToolDef {
                name: "standards_get",
                description: STANDARDS_GET_DESC.into(),
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "project": project_arg(),
                        "name": { "type": "string" },
                        "library": { "type": "string", "description": "The library's name, when two have a standard of that name." },
                        "changes": { "type": "boolean", "description": "What a newer version changes, instead of the text." }
                    },
                    "required": ["name"]
                }),
            },
            aspen_core::ToolDef {
                name: "standards_review",
                description: STANDARDS_REVIEW_DESC.into(),
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "project": project_arg(),
                        "name": { "type": "string" },
                        "word": { "type": "string", "enum": ["taken", "later", "differs"] },
                        "note": { "type": "string", "description": "Why, if it helps whoever reads it later." },
                        "until": { "type": "string", "description": "With later: the date to ask again, such as 2027-01-15." }
                    },
                    "required": ["name", "word"]
                }),
            },
            aspen_core::ToolDef {
                name: "goal_decide",
                description: GOAL_DECIDE_DESC.into(),
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "project": project_arg(),
                        "question": { "type": "string", "description": "What had to be decided." },
                        "choice": { "type": "string", "description": "What you chose, in a sentence that stands on its own." },
                        "instead_of": { "type": "array", "items": { "type": "string" }, "description": "What else was possible." },
                        "why": { "type": "string" },
                        "undo": { "type": "string", "enum": crate::project_goal::UNDO, "description": "How hard it is to undo later." },
                        "items": { "type": "array", "items": { "type": "string" }, "description": "Ids of the work items that rely on it." }
                    },
                    "required": ["choice", "why", "undo"]
                }),
            },
            aspen_core::ToolDef {
                name: "goal_met",
                description: GOAL_MET_DESC.into(),
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "project": project_arg(),
                        "evidence": { "type": "array", "items": { "type": "string" }, "description": "For each line of the goal, in order: what shows it, such as a test that passed and where to see it." }
                    },
                    "required": ["evidence"]
                }),
            },
            aspen_core::ToolDef {
                name: "source_repos",
                description: SOURCE_REPOS_DESC.into(),
                input_schema: json!({
                    "type": "object",
                    "properties": { "project": source_arg() }
                }),
            },
            aspen_core::ToolDef {
                name: "source_search",
                description: SOURCE_SEARCH_DESC.into(),
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "project": source_arg(),
                        "repo": { "type": "string", "description": "One repository, as source_repos names it. Leave it out to search them all." },
                        "text": { "type": "string", "description": "A regular expression to find in the files' lines." },
                        "name": { "type": "string", "description": "Only files with this in their path, or that match a pattern such as '*.rs' or 'deploy/**/*.yml'." },
                        "any_case": { "type": "boolean" }
                    }
                }),
            },
            aspen_core::ToolDef {
                name: "source_read",
                description: SOURCE_READ_DESC.into(),
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "project": source_arg(),
                        "repo": { "type": "string", "description": "As source_repos names it." },
                        "path": { "type": "string", "description": "A file or folder, relative to the repository. Leave it out for the top folder." },
                        "from": { "type": "integer", "description": "The first line, counted from 1." },
                        "lines": { "type": "integer", "description": "How many lines (2000 at most)." }
                    },
                    "required": ["repo"]
                }),
            },
            aspen_core::ToolDef {
                name: "source_log",
                description: SOURCE_LOG_DESC.into(),
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "project": source_arg(),
                        "repo": { "type": "string", "description": "As source_repos names it." },
                        "path": { "type": "string", "description": "Only commits that changed this file or folder." },
                        "limit": { "type": "integer", "description": "20 unless you say; 100 at most." }
                    },
                    "required": ["repo"]
                }),
            },
            aspen_core::ToolDef {
                name: "library_guide",
                description: LIBRARY_GUIDE_DESC.into(),
                input_schema: json!({ "type": "object", "properties": { "library": library_arg() } }),
            },
            aspen_core::ToolDef {
                name: "library_list",
                description: LIBRARY_LIST_DESC.into(),
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "library": library_arg(),
                        "name": { "type": "string", "description": "One standard, with its files, where each came from, and every decision about it." }
                    }
                }),
            },
            aspen_core::ToolDef {
                name: "library_open",
                description: LIBRARY_OPEN_DESC.into(),
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "library": library_arg(),
                        "name": { "type": "string" },
                        "over": { "type": "boolean", "description": "Lose what you changed there and didn't save." }
                    },
                    "required": ["name"]
                }),
            },
            aspen_core::ToolDef {
                name: "library_copy",
                description: LIBRARY_COPY_DESC.into(),
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "library": library_arg(),
                        "name": { "type": "string", "description": "The standard it's for." },
                        "repo": { "type": "string", "description": "As source_repos names it." },
                        "path": { "type": "string", "description": "The file in that repository." },
                        "to": { "type": "string", "description": "Where in the standard; files/<name> unless you say." }
                    },
                    "required": ["name", "repo", "path"]
                }),
            },
            aspen_core::ToolDef {
                name: "library_order",
                description: LIBRARY_ORDER_DESC.into(),
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "library": library_arg(),
                        "names": { "type": "array", "items": { "type": "string" }, "description": "The standards, by name, first to last. An empty list takes the order away." }
                    },
                    "required": ["names"]
                }),
            },
            aspen_core::ToolDef {
                name: "library_placeholder",
                description: LIBRARY_PLACEHOLDER_DESC.into(),
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "library": library_arg(),
                        "value": { "type": "string", "description": "The real value, as it's written in the projects." },
                        "placeholder": { "type": "string", "description": "What goes in its place." },
                        "drop": { "type": "boolean" }
                    }
                }),
            },
            aspen_core::ToolDef {
                name: "library_save",
                description: LIBRARY_SAVE_DESC.into(),
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "library": library_arg(),
                        "name": { "type": "string", "description": "Lowercase letters, digits, and hyphens." },
                        "state": { "type": "string", "enum": ["draft", "found", "skipped"], "description": "found: seen in a project, and not written. skipped: the person doesn't want it." },
                        "title": { "type": "string", "description": "With found: its title." },
                        "description": { "type": "string", "description": "With found: one line on what it is and where you saw it." }
                    },
                    "required": ["name"]
                }),
            },
            aspen_core::ToolDef {
                name: "library_note",
                description: LIBRARY_NOTE_DESC.into(),
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "library": library_arg(),
                        "what": { "type": "string", "enum": ["question", "decision", "fault"] },
                        "text": { "type": "string" },
                        "choices": { "type": "array", "items": { "type": "string" }, "description": "With a question: short answers to pick from, 8 at most. The person can always write their own." },
                        "touches": { "type": "array", "items": { "type": "string" }, "description": "The standards it's about, by name." },
                        "project": { "type": "string", "description": "With a fault: the source project it's in." },
                        "id": { "type": "string", "description": "To change one that exists." },
                        "answer": { "type": "string", "description": "With a question's id: what the person told you, in their words." },
                        "looked": { "type": "array", "items": { "type": "string" }, "description": "With a decision: standards that need no change, or that you changed already." },
                        "drop": { "type": "boolean", "description": "Remove it." }
                    }
                }),
            },
            aspen_core::ToolDef {
                name: "project_delete",
                description: PROJECT_DELETE_DESC.into(),
                input_schema: json!({
                    "type": "object",
                    "properties": { "project": project_arg(), "path": { "type": "string" } },
                    "required": ["path"]
                }),
            },
        ]
    }
    fn call(&self, name: &str, args: Value) -> std::result::Result<String, String> {
        use crate::measure::{feature_of_tool, refusal, TOOL_REFUSED, TOOL_TIME};
        let started = std::time::Instant::now();
        let r = self.run(name, args);
        let m = &self.inner.measure;
        m.time(&TOOL_TIME, &[name], started.elapsed());
        if let Err(e) = &r {
            m.count(&TOOL_REFUSED, &[name, refusal(e)]);
        } else {
            m.used(feature_of_tool(name), "agent");
        }
        r
    }
}

impl BusTools {
    fn run(&self, name: &str, args: Value) -> std::result::Result<String, String> {
        // Checked as the agent's owner, who is the owner of its node, by
        // the same table as routes and ops (authz.rs; Part 2 §5.3, G9).
        let need = crate::authz::tool_need(name).ok_or_else(|| format!("unknown tool '{name}'"))?;
        let caller = crate::caller::local(&self.inner);
        // The agent's owner on another person's node has their roles (T5):
        // the project is the one the tool names, else the agent's own.
        let about = if caller.mesh_owner {
            crate::authz::About::default()
        } else {
            let about = if READS.contains(&name) || name.starts_with("source_") {
                pick_read(&self.inner, &self.me, &args)
            } else {
                pick(&self.inner, &self.me, &args)
            };
            match about {
                Ok(b) => crate::authz::About::project(b.id),
                Err(_) => crate::authz::About {
                    projects: crate::projects::of_agent(&self.inner, &self.me)
                        .into_iter()
                        .map(|b| b.id)
                        .collect(),
                    own_agent: true,
                },
            }
        };
        let to = args.get("to").and_then(|t| t.as_str()).unwrap_or("");
        let own = name == "bus_send"
            && caller.owner
            && !caller.mesh_owner
            && to_own_person(&self.inner, &self.me, to.trim());
        if !own {
            crate::authz::allowed_about(&self.inner, need, &caller, &about)
                .map_err(|e| format!("{e}.{}", crate::standing::instead(&self.inner, &self.me)))?;
        }
        match name {
            "bus_send" => bus_send(&self.inner, &self.me, args),
            "bus_status" => bus_status(&self.inner, &self.me),
            "bus_inbox" => bus_inbox(&self.inner, &self.me),
            "agent_consult" => crate::consult::tool(&self.inner, &self.me, &args),
            "project_list" => project_list(&self.inner, &self.me),
            "project_get" => project_get(&self.inner, &self.me, &args),
            "project_post" => {
                let b = pick(&self.inner, &self.me, &args)?;
                let body = args
                    .get("body")
                    .and_then(|v| v.as_str())
                    .ok_or("missing 'body'")?;
                let urgency = args
                    .get("urgency")
                    .and_then(|v| v.as_str())
                    .unwrap_or("normal");
                if urgency == "gating" {
                    return Err(
                        "a project post is normal or notice; to ask one peer for an answer you need, use bus_send".into(),
                    );
                }
                let decision = args.get("kind").and_then(|v| v.as_str()) == Some("decision");
                crate::projects::post(&self.inner, &self.me, &b, body, urgency, decision)
                    .map(|n| n.join("\n"))
            }
            "project_files" => project_files(&self.inner, &self.me, &args),
            "project_read" => project_read(&self.inner, &self.me, &args),
            "project_write" => {
                let b = pick(&self.inner, &self.me, &args)?;
                let path = str_arg(&args, "path")?;
                let content = str_arg(&args, "content")?;
                let e =
                    crate::projfiles::write(&self.inner, &b.id, path, content.as_bytes(), &self.me)
                        .map_err(|e| e.to_string())?;
                crate::federation::broadcast_roster(&self.inner);
                Ok(format!(
                    "Wrote {} ({} bytes) in \u{201c}{}\u{201d}; the team is told.",
                    e.path, e.size, b.name
                ))
            }
            "project_delete" => {
                let b = pick(&self.inner, &self.me, &args)?;
                let path = str_arg(&args, "path")?;
                crate::projfiles::delete(&self.inner, &b.id, path, &self.me)
                    .map_err(|e| e.to_string())?;
                crate::federation::broadcast_roster(&self.inner);
                Ok(format!("Deleted {path} in \u{201c}{}\u{201d}.", b.name))
            }
            "project_pin" => {
                let b = pick(&self.inner, &self.me, &args)?;
                let path = str_arg(&args, "path")?;
                let label = args.get("label").and_then(|v| v.as_str());
                let p = crate::pins::block(crate::pins::add(
                    &self.inner,
                    &b,
                    &self.me,
                    path,
                    label,
                    &self.me,
                ))
                .map_err(|e| e.to_string())?
                .map_err(|e| format!("{e:#}"))?;
                Ok(format!(
                    "Pinned in \u{201c}{}\u{201d}: {}",
                    b.name,
                    crate::pins::describe(&p)
                ))
            }
            "project_unpin" => {
                let b = pick(&self.inner, &self.me, &args)?;
                let id = str_arg(&args, "pin")?;
                let id = id.trim().trim_start_matches("pin:");
                crate::pins::remove(&self.inner, &b, id).map_err(|e| format!("{e:#}"))?;
                Ok(format!("Unpinned pin:{id} in \u{201c}{}\u{201d}.", b.name))
            }
            "project_search" => {
                let b = pick_read(&self.inner, &self.me, &args)?;
                if self.copy {
                    return search_project(&self.inner, &b, &args);
                }
                let query = str_arg(&args, "query")?;
                let limit = args
                    .get("limit")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(15)
                    .clamp(1, 50) as usize;
                let p = crate::search::Params {
                    q: query.to_owned(),
                    limit: Some(limit),
                    project: Some(b.id.clone()),
                    kind: args.get("kind").and_then(|v| v.as_str()).map(str::to_owned),
                    ..Default::default()
                };
                let v = crate::pins::block(crate::search::search_mesh(&self.inner, p, true))
                    .map_err(|e| format!("{e:#}"))?;
                Ok(search_text(&b.name, query, &v))
            }
            "project_recall" => {
                let b = pick_read(&self.inner, &self.me, &args)?;
                memory_tool(&self.inner, &self.me, &b, name, &args)
            }
            "project_remember" | "project_forget" => {
                let b = pick(&self.inner, &self.me, &args)?;
                memory_tool(&self.inner, &self.me, &b, name, &args)
            }
            "work_list" | "work_get" => {
                let b = pick_read(&self.inner, &self.me, &args)?;
                work_tool(&self.inner, &self.me, &b, name, &args)
            }
            "work_add" | "work_update" | "work_claim" | "work_close" | "work_accept"
            | "work_decline" => {
                let b = pick(&self.inner, &self.me, &args)?;
                work_tool(&self.inner, &self.me, &b, name, &args)
            }
            "goal_decide" => {
                let b = pick(&self.inner, &self.me, &args)?;
                let choice = serde_json::from_value(args.clone()).map_err(|e| e.to_string())?;
                let text = str_arg(&args, "choice")?;
                crate::project_goal::choose(&self.inner, &b, &self.me, text, choice)
                    .map_err(|e| format!("{e:#}"))
            }
            "goal_met" => {
                let b = pick(&self.inner, &self.me, &args)?;
                let evidence = args["evidence"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|v| v.as_str().map(str::to_owned))
                    .collect();
                crate::project_goal::met(&self.inner, &b, &self.me, evidence)
                    .map_err(|e| format!("{e:#}"))
            }
            "standards_list" | "standards_get" | "standards_review" => {
                let b = pick(&self.inner, &self.me, &args)?;
                crate::standards::tool(&self.inner, &self.me, &b, name, &args, !self.copy)
                    .map_err(|e| format!("{e:#}"))
            }
            "source_repos" | "source_search" | "source_read" | "source_log" => {
                let reads = crate::sources::Reads::Agent {
                    me: &self.me,
                    wake: !self.copy,
                };
                crate::sources::tool(&self.inner, &reads, name, &args).map_err(|e| format!("{e:#}"))
            }
            "library_guide"
            | "library_list"
            | "library_open"
            | "library_copy"
            | "library_save"
            | "library_note"
            | "library_order"
            | "library_placeholder" => crate::librarian::tool(&self.inner, &self.me, name, &args)
                .map_err(|e| format!("{e:#}")),
            "work_request" => work_request_tool(&self.inner, &self.me, &args),
            other => Err(format!("unknown tool {other:?}")),
        }
    }
}

/// `project_search`'s answer as text: one line a result, with where it is.
fn search_text(project: &str, query: &str, v: &Value) -> String {
    let results = v["results"].as_array().cloned().unwrap_or_default();
    let proj = format!("\u{201c}{project}\u{201d}");
    if results.is_empty() {
        let failed = v["nodes_failed"].as_array().map(|a| a.len()).unwrap_or(0);
        return format!(
            "Nothing in {proj} matches {query:?}.{}",
            if failed > 0 {
                format!(" ({failed} node(s) didn't answer.)")
            } else {
                String::new()
            }
        );
    }
    let mut out = format!(
        "{} result{} in {proj} for {query:?}, best first:",
        results.len(),
        if results.len() == 1 { "" } else { "s" }
    );
    for (i, r) in results.iter().enumerate() {
        let sn = &r["snippet"];
        let text = format!(
            "{}{}{}",
            sn["before"].as_str().unwrap_or(""),
            sn["match"].as_str().unwrap_or(""),
            sn["after"].as_str().unwrap_or("")
        );
        let when = r["at"]
            .as_f64()
            .and_then(|t| crate::when::day(t as i64))
            .unwrap_or_default();
        let who = r["agent"]
            .as_str()
            .map(|a| format!("@{}", crate::addr::bare(a)));
        let kind = r["kind"].as_str().unwrap_or("");
        let place = r["place"].as_str().unwrap_or("");
        let at = match kind {
            "work" => place.to_owned(),
            "file" => format!("{}:{place}", r["extra"]["path"].as_str().unwrap_or("")),
            "memory" => format!("note {place}"),
            "transcript" => format!("{} transcript", who.clone().unwrap_or_default()),
            _ => r["title"].as_str().unwrap_or("").to_owned(),
        };
        let meta: Vec<String> = [
            Some(at),
            (kind != "transcript").then_some(who).flatten(),
            Some(when),
        ]
        .into_iter()
        .flatten()
        .filter(|s| !s.is_empty())
        .collect();
        out.push_str(&format!(
            "\n{}. [{kind}] {} ({})",
            i + 1,
            text.trim(),
            meta.join(", ")
        ));
    }
    out
}

/// The memory tools (PROPOSALS-2026-12-G §G2).
fn memory_tool(
    inner: &Arc<NodeInner>,
    me: &str,
    b: &crate::store::Board,
    name: &str,
    args: &Value,
) -> Result<String, String> {
    use crate::project_memory as pm;
    let proj = format!("\u{201c}{}\u{201d}", b.name);
    if !crate::projects::memory_on(b) {
        return Err(format!(
            "{proj} has no project memory: the operator hasn't turned it on for this project"
        ));
    }
    match name {
        "project_recall" => {
            let word = args.get("word").and_then(|v| v.as_str());
            let notes = pm::recall(b, word);
            if notes.is_empty() {
                return Ok(match word {
                    Some(w) => format!("No note in {proj}'s memory mentions {w:?}."),
                    None => format!("{proj} remembers nothing yet."),
                });
            }
            let (_, left, total) = pm::carried(b);
            let mut out = format!("{proj} remembers ({} notes", notes.len());
            if word.is_none() {
                out.push_str(&format!(", {total} of {} bytes", pm::budget(b)));
                if left > 0 {
                    out.push_str(&format!(
                        "; the {left} oldest are left out of start instructions"
                    ));
                }
            }
            out.push_str("):");
            for n in &notes {
                out.push('\n');
                out.push_str(&n.line());
            }
            Ok(out)
        }
        _ if crate::projects::status(b) == "archived" => Err("the project is archived".into()),
        "project_remember" => {
            let key = str_arg(args, "key")?;
            let text = str_arg(args, "text")?;
            let kind = args.get("type").and_then(|v| v.as_str());
            let replaced = pm::remember(inner, b, me, key, text, kind)?;
            let fresh = crate::boards::find(inner, &b.id).unwrap_or_else(|| b.clone());
            let (_, left, total) = pm::carried(&fresh);
            let cap = pm::budget(&fresh);
            let mut out = format!(
                "{} {} in {proj}'s memory; the team hears of it.",
                if replaced { "Replaced" } else { "Remembered" },
                pm::norm_key(key)
            );
            if left > 0 {
                out.push_str(&format!(" The memory is past its budget ({total} of {cap} bytes): the {left} oldest notes are left out of start instructions. Forget what is no longer true."));
            } else if total * 5 > cap * 4 {
                out.push_str(&format!(" It is near its budget ({total} of {cap} bytes)."));
            }
            Ok(out)
        }
        "project_forget" => {
            let key = str_arg(args, "key")?;
            let n = pm::forget(inner, b, me, key)?;
            Ok(format!("Forgot {} in {proj}'s memory.", n.key))
        }
        other => Err(format!("unknown tool {other:?}")),
    }
}

/// The work tools (PROPOSALS-2026-12-G §G1).
fn work_tool(
    inner: &Arc<NodeInner>,
    me: &str,
    b: &crate::store::Board,
    name: &str,
    args: &Value,
) -> Result<String, String> {
    use crate::work;
    if !crate::projects::work_on(b) {
        return Err(format!(
            "\u{201c}{}\u{201d} doesn't use work items: the operator hasn't turned them on for this project",
            b.name
        ));
    }
    if crate::projects::status(b) == "archived" && !READS.contains(&name) {
        return Err("the project is archived".into());
    }
    let e = |e: anyhow::Error| format!("{e:#}");
    let strs = |k: &str| -> Option<Vec<String>> {
        args.get(k).and_then(|v| v.as_array()).map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(str::to_owned))
                .collect()
        })
    };
    let s = |k: &str| args.get(k).and_then(|v| v.as_str()).map(str::to_owned);
    let pri = args
        .get("priority")
        .and_then(|v| v.as_u64())
        .map(|p| p.min(3) as u8);
    let proj = format!("\u{201c}{}\u{201d}", b.name);
    match name {
        "work_list" => {
            let which = s("which").unwrap_or_else(|| "ready".into());
            let status = s("status");
            let label = s("label");
            let mut list = match which.as_str() {
                "ready" => work::ready(inner, &b.id, Some(me)),
                "mine" => work::items(inner, &b.id)
                    .into_iter()
                    .filter(|w| w.is_for(me, &inner.node_name()) && w.status != "done")
                    .collect(),
                "all" => work::items(inner, &b.id)
                    .into_iter()
                    .filter(|w| match &status {
                        Some(st) => &w.status == st,
                        None => w.status != "done",
                    })
                    .collect(),
                "requests" => work::items(inner, &b.id)
                    .into_iter()
                    .filter(|w| w.kind == work::REQUEST && w.status != "done")
                    .collect(),
                "sent" => {
                    let sent = work::sent_by(inner, me);
                    if sent.is_empty() {
                        return Ok("You have sent no requests.".into());
                    }
                    let mut out = format!("{} request(s) you sent, newest first:\n", sent.len());
                    for w in &sent {
                        out.push_str(&sent_line(inner, w));
                    }
                    return Ok(out);
                }
                other => {
                    return Err(format!(
                        "which must be ready, mine, all, requests or sent, not {other:?}"
                    ))
                }
            };
            if let Some(l) = &label {
                list.retain(|w| w.labels.iter().any(|x| x == l));
            }
            if which != "ready" {
                list.sort_by(|a, b| a.priority.cmp(&b.priority).then(a.at.total_cmp(&b.at)));
            }
            let head = work_list_head(
                &which,
                status.as_deref(),
                label.as_deref(),
                list.len(),
                &proj,
            );
            if list.is_empty() {
                return Ok(head);
            }
            let mut out = format!("{head}\n");
            for w in &list {
                out.push_str(&w.line());
                if !w.blocks.is_empty() {
                    out.push_str(&format!(" — waits on {}", w.blocks.join(", ")));
                }
                out.push('\n');
            }
            Ok(out)
        }
        "work_get" => {
            let w = work::find(inner, &b.id, &s("id").unwrap_or_default()).map_err(e)?;
            let mut out = w.line();
            out.push_str(&format!("\nadded by @{} · project {proj}", w.by));
            if !w.blocks.is_empty() {
                out.push_str(&format!("\nwaits on: {}", w.blocks.join(", ")));
            }
            if let Some(p) = &w.parent {
                out.push_str(&format!("\nparent: {p}"));
            }
            if let Some(f) = &w.found_from {
                out.push_str(&format!("\nfound from: {f}"));
            }
            if !w.labels.is_empty() {
                out.push_str(&format!("\nlabels: {}", w.labels.join(", ")));
            }
            if let Some(r) = &w.reason {
                out.push_str(&format!("\nclosed: {r}"));
            }
            if !w.body.trim().is_empty() {
                out.push_str(&format!("\n\n{}", w.body.trim()));
            }
            Ok(out)
        }
        "work_add" => {
            let w = work::add(
                inner,
                b,
                me,
                work::NewItem {
                    title: s("title").unwrap_or_default(),
                    body: s("body"),
                    kind: s("kind"),
                    priority: pri,
                    assignee: s("assignee").map(|a| a.trim_start_matches('@').to_owned()),
                    blocks: strs("blocks"),
                    parent: s("parent"),
                    found_from: s("found_from"),
                    labels: strs("labels"),
                    defer_until: None,
                },
            )
            .map_err(e)?;
            Ok(format!("Added {} to {proj}.", w.line()))
        }
        "work_update" => {
            let w = work::update(
                inner,
                b,
                me,
                &s("id").unwrap_or_default(),
                work::Patch {
                    title: s("title"),
                    body: s("body"),
                    note: s("note"),
                    priority: pri,
                    status: s("status"),
                    assignee: s("assignee"),
                    blocks: strs("blocks"),
                    labels: strs("labels"),
                    parent: s("parent"),
                    ..Default::default()
                },
            )
            .map_err(e)?;
            Ok(format!("Updated {}.", w.line()))
        }
        "work_claim" => {
            let w = work::claim(inner, b, me, &s("id").unwrap_or_default()).map_err(e)?;
            let body = if w.body.trim().is_empty() {
                String::new()
            } else {
                format!("\n\n{}", w.body.trim())
            };
            Ok(format!("You have {}.{body}", w.line()))
        }
        "work_close" => {
            let reason = s("reason").unwrap_or_default();
            if reason.trim().is_empty() {
                return Err("say why in 'reason'".into());
            }
            let w = work::close(inner, b, me, &s("id").unwrap_or_default(), &reason).map_err(e)?;
            let freed: Vec<String> = work::ready(inner, &b.id, None)
                .into_iter()
                .filter(|x| x.blocks.contains(&w.id))
                .map(|x| x.id)
                .collect();
            let tail = if freed.is_empty() {
                String::new()
            } else {
                format!(" Now ready: {}.", freed.join(", "))
            };
            let all = work::items(inner, &b.id);
            let whole = w
                .parent
                .as_ref()
                .and_then(|p| all.iter().find(|x| &x.id == p))
                .filter(|p| p.status != "done" && !p.has_open_parts(&all))
                .map(|p| format!(" That was the last part of {}.", p.line()))
                .unwrap_or_default();
            Ok(format!("Closed {}.{tail}{whole}", w.line()))
        }
        "work_accept" => {
            let w = work::accept(
                inner,
                b,
                me,
                &s("id").unwrap_or_default(),
                s("kind"),
                pri,
                s("assignee"),
            )
            .map_err(e)?;
            let who = w.request().map(|r| r.sender()).unwrap_or_default();
            Ok(format!("Accepted {}; {who} is told.", w.line()))
        }
        "work_decline" => {
            let w = work::decline(
                inner,
                b,
                me,
                &s("id").unwrap_or_default(),
                &s("reason").unwrap_or_default(),
            )
            .map_err(e)?;
            let who = w.request().map(|r| r.sender()).unwrap_or_default();
            Ok(format!("Declined {}; {who} is told why.", w.id))
        }
        _ => Err(format!("unknown tool {name:?}")),
    }
}

/// `work_request`: the target is any project this node knows, not only
/// the sender's.
fn work_request_tool(inner: &Arc<NodeInner>, me: &str, args: &Value) -> Result<String, String> {
    let want = str_arg(args, "project")?.trim();
    let title = str_arg(args, "title")?;
    let body = args.get("body").and_then(|v| v.as_str()).unwrap_or("");
    let all: Vec<crate::store::Board> = inner
        .store
        .boards(true)
        .unwrap_or_default()
        .into_iter()
        .filter(|b| crate::projects::status(b) != "archived")
        .collect();
    let wl = want.to_lowercase();
    let to = all
        .iter()
        .find(|b| b.id == want)
        .or_else(|| all.iter().find(|b| b.name.to_lowercase() == wl))
        .cloned()
        .ok_or_else(|| {
            let names: Vec<String> = all
                .iter()
                .filter(|b| crate::projects::work_on(b))
                .map(|b| format!("\u{201c}{}\u{201d}", b.name))
                .collect();
            format!(
                "no project called {want:?}. Projects that take requests: {}",
                if names.is_empty() {
                    "none".into()
                } else {
                    names.join(", ")
                }
            )
        })?;
    let mine = crate::projects::of_agent(inner, me);
    let from = match args.get("from").and_then(|v| v.as_str()) {
        Some(w) if !w.trim().is_empty() => Some(crate::projects::pick(inner, me, Some(w))?),
        _ => match mine.as_slice() {
            [] => None,
            [one] => Some(one.clone()),
            // A contributor asks the project they're on.
            many => Some(
                many.iter()
                    .find(|b| b.id == to.id)
                    .cloned()
                    .ok_or_else(|| {
                        let l: Vec<String> = many
                            .iter()
                            .map(|b| format!("\u{201c}{}\u{201d}", b.name))
                            .collect();
                        format!(
                            "you're on {} projects: say which one asks, with 'from': {}",
                            l.len(),
                            l.join(", ")
                        )
                    })?,
            ),
        },
    };
    let from = from.as_ref();
    let w =
        crate::work::request(inner, &to, me, from, title, body).map_err(|e| format!("{e:#}"))?;
    // Say who hears of it, so the sender needn't send a message as well.
    let told: Vec<String> = crate::topology::board_panes(inner, &to)
        .into_iter()
        .filter(|m| m != me)
        .map(|m| format!("@{m}"))
        .collect();
    let who = if told.is_empty() {
        format!(
            "\u{201c}{}\u{201d} has no agents on it, so it waits in its ledger until someone opens the project's Work view. The operator was told.",
            to.name
        )
    } else {
        format!(
            "Its members were told ({}), and so was the operator. Nobody there takes it until one of them accepts it.",
            told.join(", ")
        )
    };
    Ok(format!(
        "Sent {} to \u{201c}{}\u{201d}. {who} You'll be told when they answer.",
        w.id, to.name
    ))
}

fn str_arg<'a>(args: &'a Value, k: &str) -> Result<&'a str, String> {
    args.get(k)
        .and_then(|v| v.as_str())
        .ok_or_else(|| format!("missing '{k}'"))
}

fn pick(inner: &Arc<NodeInner>, me: &str, args: &Value) -> Result<crate::store::Board, String> {
    let which = args.get("project").and_then(|v| v.as_str());
    crate::projects::pick(inner, me, which).map_err(|e| {
        match crate::sources::project(inner, me, which.unwrap_or("")) {
            Some(b) => format!(
                "\u{201c}{}\u{201d} is a project your library harvests: you can read it, and not change it",
                b.name
            ),
            None => e,
        }
    })
}

/// The tools that also read a source of a library the agent is on, without
/// being a member there (sources.rs).
const READS: [&str; 7] = [
    "project_get",
    "project_files",
    "project_read",
    "project_recall",
    "project_search",
    "work_list",
    "work_get",
];

fn pick_read(
    inner: &Arc<NodeInner>,
    me: &str,
    args: &Value,
) -> Result<crate::store::Board, String> {
    pick(inner, me, args).or_else(|e| {
        let which = args.get("project").and_then(|v| v.as_str()).unwrap_or("");
        crate::sources::project(inner, me, which).ok_or(e)
    })
}

/// The project's folder in the agent's repo, for a member.
fn folder_of(inner: &Arc<NodeInner>, me: &str, b: &crate::store::Board) -> Option<String> {
    crate::projects::of_agent(inner, me)
        .iter()
        .any(|m| m.id == b.id)
        .then(|| crate::projfiles::folder_for(inner, me, b))?
}

fn size_text(n: u64) -> String {
    if n < 1024 {
        format!("{n} B")
    } else if n < 1024 * 1024 {
        format!("{:.1} KB", n as f64 / 1024.0)
    } else {
        format!("{:.1} MB", n as f64 / (1024.0 * 1024.0))
    }
}

fn project_list(inner: &Arc<NodeInner>, me: &str) -> Result<String, String> {
    let mine = crate::projects::of_agent(inner, me);
    if mine.is_empty() {
        return Ok("You are on no project.".into());
    }
    let mut out = Vec::new();
    for b in mine {
        let team = crate::topology::board_panes(inner, &b).len();
        let charter = crate::projects::charter(&b)
            .map(|c| {
                let short: String = c.chars().take(200).collect();
                format!(
                    "\n  charter: {}{}",
                    short.replace('\n', " "),
                    if c.chars().count() > 200 { "…" } else { "" }
                )
            })
            .unwrap_or_default();
        out.push(format!(
            "\u{201c}{}\u{201d} (id {}) — {}, {} on the team{}",
            b.name,
            b.id,
            crate::projects::status(&b),
            team,
            charter
        ));
    }
    Ok(out.join("\n"))
}

fn project_get(inner: &Arc<NodeInner>, me: &str, args: &Value) -> Result<String, String> {
    let b = pick_read(inner, me, args)?;
    Ok(project_text(inner, me, &b, false))
}

/// A project in full, as `me` reads it, or for another person who asks a
/// copy of `me` (`outside`).
fn project_text(
    inner: &Arc<NodeInner>,
    me: &str,
    b: &crate::store::Board,
    outside: bool,
) -> String {
    let mut out = vec![format!(
        "Project \u{201c}{}\u{201d} (id {}), {}.",
        b.name,
        b.id,
        crate::projects::status(b)
    )];
    match crate::projects::charter(b) {
        Some(c) => out.push(format!("\nCharter:\n{c}")),
        None => out.push("\nNo charter.".into()),
    }
    let role = crate::standing::shown(inner, b, me);
    if !role.is_empty() && !outside {
        out.push(format!("\n{role}"));
    }
    out.push("\nTeam:".into());
    for m in crate::projects::team(inner, b) {
        let agent = m["agent"].as_str().unwrap_or("?");
        let you = if agent == me && !outside {
            " (you)"
        } else {
            ""
        };
        let role = m["role"]
            .as_str()
            .map(|r| format!(" — {r}"))
            .unwrap_or_default();
        let state = if m["benched"].as_bool() == Some(true) {
            "benched".to_owned()
        } else {
            m["state"].as_str().unwrap_or("?").to_owned()
        };
        out.push(format!(
            "- @{agent}{you}{role} [{}, {state}]",
            m["node"].as_str().unwrap_or("?")
        ));
    }
    let decisions = crate::projects::decisions(b);
    if !decisions.is_empty() {
        out.push("\nDecisions:".into());
        for d in decisions.iter().rev().take(20) {
            out.push(format!(
                "- {} (@{})",
                d["text"].as_str().unwrap_or(""),
                crate::addr::bare(d["by"].as_str().unwrap_or("?"))
            ));
        }
    }
    let member = crate::projects::of_agent(inner, me)
        .iter()
        .any(|m| m.id == b.id);
    let notes = if crate::projects::memory_on(b) {
        crate::project_memory::notes(b)
    } else {
        Vec::new()
    };
    if !notes.is_empty() {
        out.push(format!(
            "\nMemory: {} note(s){}; project_recall reads them.",
            notes.len(),
            if member && !outside {
                ", which your start instructions carry"
            } else {
                ""
            }
        ));
    }
    let items = if crate::projects::work_on(b) {
        crate::work::items(inner, &b.id)
    } else {
        Vec::new()
    };
    let open: Vec<_> = items.iter().filter(|w| w.status != "done").collect();
    if !open.is_empty() {
        let ready = crate::work::ready(inner, &b.id, None).len();
        let mine: Vec<_> = open
            .iter()
            .filter(|w| w.is_for(me, &inner.node_name()))
            .collect();
        out.push(format!(
            "\nWork: {} open, {ready} ready; work_list shows them.",
            open.len()
        ));
        for w in mine.iter().take(if outside { 0 } else { 5 }) {
            out.push(format!("  yours: {}", w.line()));
        }
    }
    if let Some(f) = folder_of(inner, me, b).filter(|_| !outside) {
        out.push(format!("\nShared files: {f}"));
    }
    let files = crate::projfiles::listing(inner, &b.id);
    if !files.is_empty() {
        out.push(format!(
            "{} file(s); project_files lists them.",
            files.len()
        ));
    }
    let pins = crate::pins::live(b);
    if !pins.is_empty() {
        out.push("\nPinned (project_read 'pin:<id>' reads one):".into());
        for p in &pins {
            out.push(format!("- {}", crate::pins::describe(p)));
        }
    }
    if !outside {
        out.extend(crate::sources::for_library(inner, me, b));
    }
    out.join("\n")
}

fn project_files(inner: &Arc<NodeInner>, me: &str, args: &Value) -> Result<String, String> {
    let b = pick_read(inner, me, args)?;
    Ok(files_text(inner, &b, folder_of(inner, me, &b)))
}

/// A project's files. `folder`: where the reader has them.
fn files_text(inner: &Arc<NodeInner>, b: &crate::store::Board, folder: Option<String>) -> String {
    let files = crate::projfiles::listing(inner, &b.id);
    let at = folder
        .map(|f| format!(" (folder: {f})"))
        .unwrap_or_default();
    if files.is_empty() {
        return format!("\u{201c}{}\u{201d} has no files yet{at}.", b.name);
    }
    let mut out = vec![format!("Files of \u{201c}{}\u{201d}{at}:", b.name)];
    for e in files {
        let both = if e.conflict { " [both kept]" } else { "" };
        out.push(format!(
            "- {} — {} — {}{both}",
            e.path,
            size_text(e.size),
            if e.by.starts_with('(') || e.by == "operator" {
                e.by.clone()
            } else {
                format!("@{}", crate::addr::bare(&e.by))
            }
        ));
    }
    out.join("\n")
}

fn project_read(inner: &Arc<NodeInner>, me: &str, args: &Value) -> Result<String, String> {
    let b = pick_read(inner, me, args)?;
    let raw = str_arg(args, "path")?.trim();
    if raw.starts_with("pin:") {
        return crate::pins::block(crate::pins::read_for_agent(inner, &b, raw))
            .map_err(|e| e.to_string())?
            .map_err(|e| format!("{e:#}"));
    }
    file_text(inner, &b, args, folder_of(inner, me, &b))
}

/// A project's own file. `folder`: where the reader has the files.
fn file_text(
    inner: &Arc<NodeInner>,
    b: &crate::store::Board,
    args: &Value,
    folder: Option<String>,
) -> Result<String, String> {
    let path = crate::projfiles::clean_path(str_arg(args, "path")?).map_err(|e| e.to_string())?;
    let e = inner
        .store
        .file_entry(&b.id, &path)
        .map_err(|e| e.to_string())?
        .filter(|e| !e.deleted)
        .ok_or_else(|| {
            format!(
                "no file {path:?} in \u{201c}{}\u{201d}; project_files lists them",
                b.name
            )
        })?;
    let sha = match args.get("version").and_then(|v| v.as_str()) {
        Some(v) if v == e.sha || e.history.iter().any(|h| h.sha == v) => v.to_owned(),
        Some(v) => return Err(format!("{path:?} has no version {v}")),
        None => e.sha.clone(),
    };
    if !crate::projfiles::project_has_blob(inner, &b.id, &sha) {
        if let Ok(h) = tokio::runtime::Handle::try_current() {
            let inner = inner.clone();
            let node = e.node.clone();
            let sha = sha.clone();
            let project = b.id.clone();
            h.spawn(async move {
                let _ = crate::projfiles::fetch_blob(&inner, &project, &sha, Some(&node)).await;
            });
        }
        return Err(format!(
            "{path} is not on this node yet (written on {}); fetching it now — read again in a few seconds",
            e.node
        ));
    }
    let bytes =
        crate::projfiles::read_project_blob(inner, &b.id, &sha).map_err(|e| e.to_string())?;
    match crate::projfiles::as_text(&bytes) {
        Some(t) => Ok(t.to_owned()),
        None => Err(format!(
            "{path} is binary ({}){}",
            size_text(bytes.len() as u64),
            folder
                .map(|f| format!("; open it in the folder {f}"))
                .unwrap_or_default()
        )),
    }
}

fn bus_send(inner: &Arc<NodeInner>, me: &str, args: Value) -> Result<String, String> {
    let to = args
        .get("to")
        .and_then(|v| v.as_str())
        .ok_or("missing 'to'")?
        .trim()
        .to_owned();
    let body = args
        .get("body")
        .and_then(|v| v.as_str())
        .ok_or("missing 'body'")?;
    let urgency = args
        .get("urgency")
        .and_then(|v| v.as_str())
        .unwrap_or("normal");
    let thread = args.get("thread").and_then(|v| v.as_str());
    let record = args.get("record").and_then(|v| v.as_str());
    let notes = send_message(inner, me, &to, body, urgency, thread, record)?;
    Ok(format!("Sent ({urgency}) to {}.\n{}", to, notes.join("\n")))
}

/// Who a channel reaches. A custom channel carries explicit members (which
/// may span repos and nodes, and may include @operator); a bare repo name
/// falls back to that repo's auto-membership.
fn channel_members(inner: &Arc<NodeInner>, channel: &str) -> Result<Vec<String>, String> {
    let e = |e: anyhow::Error| e.to_string();
    if inner.store.channel_exists(channel).unwrap_or(false) {
        let m = inner.store.custom_channel_members(channel).map_err(e)?;
        return Ok(m.iter().map(|m| canonical_member(m)).collect());
    }
    let mut members = inner.store.channel_members(channel).map_err(e)?;
    if let Some(mesh) = inner.mesh() {
        for (name, _node) in mesh.remote_channel_members(channel) {
            if !members.contains(&name) {
                members.push(name);
            }
        }
    }
    Ok(members)
}

/// Whether a message to `to` stays with the agent's own person: them, their
/// agents, or a channel with no one else's. No role on a project is needed
/// for it (w-6204).
fn to_own_person(inner: &Arc<NodeInner>, me: &str, to: &str) -> bool {
    let own = |k: &str| k == "operator" || crate::authz::about_agent(inner, k).own_agent;
    if let Some(name) = to.strip_prefix('@').filter(|n| !n.starts_with("person:")) {
        return resolve_agent(inner, me, name).is_ok_and(|k| own(&k));
    }
    to.strip_prefix('#')
        .and_then(|c| channel_members(inner, c).ok())
        .is_some_and(|l| l.iter().all(|m| own(m)))
}

/// The one send path, shared by the agent-facing MCP tool and the operator
/// API. Returns per-recipient delivery notes.
pub fn send_message(
    inner: &Arc<NodeInner>,
    from: &str,
    to: &str,
    body: &str,
    urgency: &str,
    thread: Option<&str>,
    record: Option<&str>,
) -> Result<Vec<String>, String> {
    if body.trim().is_empty() {
        return Err("refusing to send an empty message".into());
    }
    if !["gating", "normal", "notice"].contains(&urgency) {
        return Err(format!(
            "urgency must be gating|normal|notice, not {urgency:?}"
        ));
    }

    let mut topology_note: Option<String> = None;
    // Resolve the address to concrete recipients.
    let recipients: Vec<String> = if to == "@operator" {
        vec!["operator".into()]
    } else if let Some(handle) = to.strip_prefix("@person:") {
        // A person (Part 2 §5.6): their mail on this node.
        vec![crate::attention::resolve_person(inner, handle)?]
    } else if let Some(name) = to.strip_prefix('@') {
        let target = resolve_agent(inner, from, name)?;
        // Topology: inside the sender's neighborhood, or a reply to someone
        // who messaged them — fine. Outside it: note (open) or refuse (closed).
        if from != "operator"
            && !from.starts_with("person:")
            && target != "operator"
            && !crate::topology::in_neighborhood(inner, from, &target)
            && !inner.store.has_messaged(&target, from).unwrap_or(false)
        {
            let closed = inner
                .data_dir
                .as_deref()
                .map(crate::settings::load)
                .and_then(|s| s.topology)
                .as_deref()
                == Some("closed");
            if closed {
                return Err(format!(
                    "no declared link between you and {target} (topology is closed) — ask the operator to link you, or use a shared channel"
                ));
            }
            topology_note = Some(format!(
                "note: {target} is outside your declared links/channels — delivered anyway (open topology); the operator can declare a link to make this a standing pathway."
            ));
        }
        vec![target]
    } else if let Some(channel) = to.strip_prefix('#') {
        let members = channel_members(inner, channel)?;
        let others: Vec<String> = members.into_iter().filter(|m| m != from).collect();
        if others.is_empty() {
            return Err(format!(
                "channel #{channel} has no members besides you — bus_status lists who exists"
            ));
        }
        others
    } else {
        return Err(format!(
            "'to' must be '@agent', '#channel', '@operator', or '@person:<handle>', not {to:?}"
        ));
    };

    // One post id groups a fan-out (channel → N recipients) into a single
    // logical message for conversation views.
    let post = uuid::Uuid::new_v4().to_string();
    let mut out = Vec::new();
    for r in recipients
        .iter()
        .filter(|r| (*r == "operator" || r.starts_with("person:")) && *r != from)
    {
        crate::notify::raise_for(
            inner,
            r.starts_with("person:").then_some(r.as_str()),
            from,
            "inbox",
            &format!(
                "{} wrote to you",
                crate::attention::sender_display(inner, from)
            ),
            Some(&body.chars().take(200).collect::<String>()),
            Some("/"),
        );
    }
    for recipient in &recipients {
        inner
            .store
            .insert_message(
                from,
                recipient,
                to,
                urgency,
                body,
                thread,
                record,
                Some(&post),
            )
            .map_err(|e| e.to_string())?;
        inner.tick_delivery(recipient);
        out.push(delivery_note(inner, recipient));
    }
    if let Some(n) = topology_note {
        out.push(n);
    }
    Ok(out)
}

/// The self node's mesh name, if in a mesh.
fn self_node(inner: &Arc<NodeInner>) -> Option<String> {
    inner.mesh().map(|m| m.identity.node.clone())
}

/// Every agent this node knows about, as (key, node) — local agents with
/// node = None, roster-known remote agents with their node.
fn known_agents(inner: &Arc<NodeInner>) -> Vec<(String, Option<String>)> {
    let mut out: Vec<(String, Option<String>)> = inner
        .store
        .agents()
        .unwrap_or_default()
        .into_iter()
        .map(|a| (a.name, None))
        .collect();
    if let Some(mesh) = inner.mesh() {
        for (node, agents) in mesh.remote.lock().unwrap().iter() {
            for a in agents {
                out.push((a.name.clone(), Some(node.clone())));
            }
        }
    }
    out
}

/// Resolve an agent address from the sender's context to a recipient key:
/// a local key (`arch@nl`) or a fully qualified remote one (`arch@nl@beta`).
///
/// - `name@repo@node`: taken literally (local if node is us).
/// - `name@repo`: local if such an agent (or at least the repo) is here;
///   else the one node whose roster has it; ambiguous → error.
/// - `name`: the sender's own repo first; else the single agent of that
///   name anywhere; else the single one sharing a custom channel with the
///   sender; else refused with the candidates — never a silent far guess.
///
/// An address an agent moved away from leads to where it is now.
pub fn resolve_agent(inner: &Arc<NodeInner>, from: &str, to: &str) -> Result<String, String> {
    let key = resolve_address(inner, from, to)?;
    Ok(inner.moved_to(&key).unwrap_or(key))
}

fn resolve_address(inner: &Arc<NodeInner>, from: &str, to: &str) -> Result<String, String> {
    let a = crate::addr::Addr::parse(to)?;
    if a.is_operator() {
        return Ok("operator".into());
    }
    let me = self_node(inner);
    // `operator@node`: that node's operator (PROPOSALS-2026-12-I Part 2
    // §5.2), the form a message from another owner's node carries.
    if a.name == "operator" && a.node.is_none() {
        if let Some(node) = &a.repo {
            if me.as_deref() == Some(node.as_str()) {
                return Ok("operator".into());
            }
            let peer = inner.mesh().is_some_and(|m| {
                m.link_up(node) || m.remote.lock().unwrap().contains_key(node.as_str())
            });
            if peer {
                return Ok(format!("operator@{node}"));
            }
            return Err(format!(
                "no node named {node} is linked here — bus_status lists who exists"
            ));
        }
    }
    if let (Some(repo), Some(node)) = (&a.repo, &a.node) {
        return Ok(if me.as_deref() == Some(node.as_str()) {
            crate::addr::local_key(&a.name, repo)
        } else {
            format!("{}@{}@{}", a.name, repo, node)
        });
    }
    let known = known_agents(inner);
    if let Some(repo) = &a.repo {
        let key = crate::addr::local_key(&a.name, repo);
        if known.iter().any(|(k, n)| k == &key && n.is_none()) || inner.moved_to(&key).is_some() {
            return Ok(key);
        }
        let remote: Vec<&String> = known
            .iter()
            .filter(|(k, n)| k == &key && n.is_some())
            .map(|(_, n)| n.as_ref().unwrap())
            .collect();
        return match remote.as_slice() {
            [node] => Ok(format!("{key}@{node}")),
            [] => {
                // The repo is here but the agent isn't registered yet — let
                // the message wait for it, as bare names always could.
                let repo_here = inner
                    .store
                    .repos()
                    .unwrap_or_default()
                    .iter()
                    .any(|r| r.handle == *repo);
                if repo_here {
                    Ok(key)
                } else {
                    Err(format!(
                        "no agent {key} on this node or any linked node — bus_status lists who exists"
                    ))
                }
            }
            many => Err(format!(
                "{key} exists on several nodes ({}) — say which: {key}@<node>",
                many.iter()
                    .map(|s| s.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            )),
        };
    }
    // Bare name: the sender's own repo first.
    if let Some(my_repo) = crate::addr::repo_of(from) {
        let key = crate::addr::local_key(&a.name, my_repo);
        if known.iter().any(|(k, n)| k == &key && n.is_none()) || inner.moved_to(&key).is_some() {
            return Ok(key);
        }
    }
    // Then a single match reachable through the sender's links — the
    // hotline case: `triage` from alpha resolves via alpha→triage@nl.
    {
        let via_links: Vec<String> = crate::topology::link_targets(inner, from)
            .into_iter()
            .filter(|t| crate::addr::bare(t) == a.name)
            .collect();
        if let [one] = via_links.as_slice() {
            return Ok(one.clone());
        }
    }
    let matches: Vec<&(String, Option<String>)> = known
        .iter()
        .filter(|(k, _)| crate::addr::bare(k) == a.name)
        .collect();
    let qualify = |(k, n): &(String, Option<String>)| match n {
        Some(node) => format!("{k}@{node}"),
        None => k.clone(),
    };
    match matches.as_slice() {
        [] => Err(format!(
            "no agent named '{}' anywhere on the bus — bus_status lists who exists",
            a.name
        )),
        [one] => Ok(qualify(one)),
        many => {
            // Disambiguate through shared custom channels with the sender.
            let mine: std::collections::HashSet<String> = inner
                .store
                .channels_of(from)
                .unwrap_or_default()
                .into_iter()
                .collect();
            let shared: Vec<String> = many
                .iter()
                .filter(|(k, n)| {
                    let full = match n {
                        Some(node) => format!("{k}@{node}"),
                        None => k.clone(),
                    };
                    inner
                        .store
                        .channels_of(&full)
                        .unwrap_or_default()
                        .iter()
                        .any(|c| mine.contains(c))
                })
                .map(|m| qualify(m))
                .collect();
            if let [one] = shared.as_slice() {
                return Ok(one.clone());
            }
            Err(format!(
                "'{}' is ambiguous — choose one of: {}",
                a.name,
                many.iter()
                    .map(|m| qualify(m))
                    .collect::<Vec<_>>()
                    .join(", ")
            ))
        }
    }
}

/// Canonicalize a channel-member address to a recipient key: `@operator`
/// and `operator` → "operator"; `@name` → "name"; `name@node` kept as-is
/// (the delivery engine forwards it).
pub fn canonical_member(addr: &str) -> String {
    let a = addr.trim();
    if a == "@operator" || a == "operator" {
        return "operator".into();
    }
    a.strip_prefix('@').unwrap_or(a).to_owned()
}

/// What the sender is told about how their message will actually land — the
/// signal no discipline ever gave them, at the moment they can act on it.
fn delivery_note(inner: &Arc<NodeInner>, recipient: &str) -> String {
    if recipient == "operator" {
        return "→ @operator: lands in the operator inbox; the operator reads it on their own schedule.".into();
    }
    if recipient.starts_with("person:") {
        let name =
            crate::attention::person_name(inner, recipient).unwrap_or_else(|| recipient.to_owned());
        return format!("→ {name}: lands in their inbox; they read it on their own schedule.");
    }
    match inner.live(recipient) {
        None => {
            // Homed on a peer node? Say what will actually happen. Both
            // node-qualified (`name@node`) and roster-known bare names.
            if let Some(mesh) = inner.mesh() {
                // `key@node` names its home outright; a bare key may be
                // homed on a peer whose roster lists it.
                let found = match crate::addr::node_of(recipient) {
                    Some(node) => {
                        let key = crate::addr::strip_node(recipient, node);
                        let ra = mesh
                            .remote
                            .lock()
                            .unwrap()
                            .get(node)
                            .and_then(|v| v.iter().find(|a| a.name == key).cloned());
                        Some((
                            node.to_owned(),
                            ra.unwrap_or(crate::federation::RemoteAgent {
                                name: key.to_owned(),
                                channel: String::new(),
                                live: false,
                                turn_state: None,
                                summary: None,
                                title: None,
                                activities: None,
                                harness: Default::default(),
                                mcp: None,
                                plugins: None,
                                plugin_updates: None,
                                last_active: None,
                                effort: None,
                                consults: false,
                                role: None,
                                hosted: false,
                                setup: None,
                            }),
                        ))
                    }
                    None => mesh.find_remote(recipient),
                };
                if let Some((node, ra)) = found {
                    return if mesh.link_up(&node) {
                        let state = if ra.live {
                            ra.turn_state.as_deref().unwrap_or("running").to_owned()
                        } else {
                            "not running there either".to_owned()
                        };
                        format!(
                            "→ @{recipient}: homed on node '{node}' ({state}) — forwarding \
                             over the mesh now; their node takes it from there."
                        )
                    } else {
                        format!(
                            "→ @{recipient}: homed on node '{node}', but that node is \
                             UNREACHABLE right now — held here and forwarded when the link \
                             returns."
                        )
                    };
                }
            }
            format!(
                "→ @{recipient}: NOT RUNNING — nothing can wake them; this is held and arrives at \
                 their next session start. If it needs them now, tell the operator."
            )
        }
        Some(sess) => match sess.turn_state() {
            TurnState::Idle => format!("→ @{recipient}: idle — delivered now (this wakes them)."),
            TurnState::Busy => format!(
                "→ @{recipient}: mid-turn — they see it at their next model request; a long tool call can hold that up."
            ),
        },
    }
}

fn bus_status(inner: &Arc<NodeInner>, me: &str) -> Result<String, String> {
    let agents = inner.store.agents().map_err(|e| e.to_string())?;
    if agents.is_empty() {
        return Ok("No agents registered on this bus yet.".into());
    }
    let my_repo = crate::addr::repo_of(me);
    let self_node = self_node(inner).unwrap_or_else(|| "local".into());
    let mut lines = vec![format!("You are {me}.")];
    // Topology first: this is who you're wired to, and why.
    let guidance = crate::topology::guidance(inner, me);
    if !guidance.is_empty() {
        lines.push("Your neighborhood (declared by the operator):".into());
        for g in guidance.lines() {
            lines.push(format!("  {g}"));
        }
    }
    let neighborhood = crate::topology::neighborhood(inner, me);
    let near: std::collections::HashSet<String> = neighborhood
        .repo_mates
        .iter()
        .cloned()
        .chain(neighborhood.links.iter().flat_map(|r| r.targets.clone()))
        .chain(neighborhood.channels.iter().flat_map(|(_, m)| m.clone()))
        .chain(neighborhood.boards.iter().flat_map(|(_, m, _)| m.clone()))
        .collect();
    lines.push(
        "Everyone on the bus (addresses as you should write them; * = in your neighborhood):"
            .into(),
    );
    for a in agents {
        let state = match inner.live(&a.name) {
            None => "not running".to_owned(),
            Some(s) => match s.turn_state() {
                TurnState::Idle => "running, idle".into(),
                TurnState::Busy => "running, mid-turn".into(),
            },
        };
        let pending = inner.store.pending_count(&a.name).unwrap_or(0);
        let shown = crate::addr::display_for(&a.name, my_repo, &self_node, false);
        let star = if near.contains(&a.name) { "*" } else { "" };
        let mut line = if a.name == me {
            format!("  {shown} (you) — #{}", a.channel)
        } else {
            format!("  {shown}{star} — #{} — {}", a.channel, state)
        };
        if pending > 0 && a.name != me {
            line.push_str(&format!(", {pending} pending"));
        }
        lines.push(line);
    }
    if let Some(mesh) = inner.mesh() {
        for (node, agents) in mesh.remote_snapshot() {
            let node = &node;
            let reachable = mesh.link_up(node);
            for a in agents {
                let state = if !reachable {
                    "node unreachable".to_owned()
                } else if a.live {
                    format!(
                        "running, {}",
                        a.turn_state.as_deref().unwrap_or("state unknown")
                    )
                } else {
                    "not running".to_owned()
                };
                let pending = inner
                    .store
                    .pending_count(&format!("{}@{}", a.name, node))
                    .unwrap_or(0);
                let star = if near.contains(&format!("{}@{}", a.name, node)) {
                    "*"
                } else {
                    ""
                };
                let mut line = format!(
                    "  {}@{}{star} — #{} — on node '{}' — {}",
                    a.name, node, a.channel, node, state
                );
                if pending > 0 {
                    line.push_str(&format!(", {pending} pending here"));
                }
                lines.push(line);
            }
        }
    }
    let op_pending = inner.store.pending_count("operator").unwrap_or(0);
    lines.push(format!(
        "  @operator — the human — {op_pending} unread in their inbox"
    ));
    Ok(lines.join("\n"))
}

fn bus_inbox(inner: &Arc<NodeInner>, me: &str) -> Result<String, String> {
    let pending = inner.store.pending_for(me).map_err(|e| e.to_string())?;
    let (pending, labels) = crate::delivery::prepare(inner, me, pending);
    if pending.is_empty() {
        return Ok("No undelivered messages.".into());
    }
    let text = crate::delivery::compose_labeled(&pending, &labels);
    let ids: Vec<i64> = pending.iter().map(|m| m.id).collect();
    inner
        .store
        .mark_delivered(&ids, "inbox", None)
        .map_err(|e| e.to_string())?;
    crate::delivery::measure(inner, &pending);
    Ok(text)
}

/// The first line of a `work_list` answer, as a sentence for each `which`:
/// "Nothing is ready in “p”." or "2 items assigned to you in “p”:".
fn work_list_head(
    which: &str,
    status: Option<&str>,
    label: Option<&str>,
    n: usize,
    proj: &str,
) -> String {
    let labeled = label.map(|l| format!(" labeled {l:?}")).unwrap_or_default();
    if which == "requests" {
        return match n {
            0 => format!("No requests{labeled} from other projects wait in {proj}."),
            1 => format!("1 request{labeled} from another project waits in {proj}; accept it with work_accept or decline it with work_decline:"),
            n => format!("{n} requests{labeled} from other projects wait in {proj}; accept each with work_accept or decline it with work_decline:"),
        };
    }
    let kind = match (which, status) {
        ("all", Some(st)) => format!("{st} "),
        ("all", None) => "open ".into(),
        ("ready", _) => "ready ".into(),
        _ => String::new(),
    };
    let mine = if which == "mine" {
        " assigned to you"
    } else {
        ""
    };
    if n == 0 {
        return match which {
            "ready" => format!("Nothing{labeled} is ready in {proj}."),
            "mine" => format!("Nothing{labeled} is assigned to you in {proj}."),
            _ => format!("No {kind}items{labeled} in {proj}."),
        };
    }
    let noun = if n == 1 { "item" } else { "items" };
    format!("{n} {kind}{noun}{labeled}{mine} in {proj}:")
}

#[cfg(test)]
mod work_list_tests {
    use super::work_list_head;

    #[test]
    fn each_which_reads_as_a_sentence() {
        let p = "\u{201c}aspen\u{201d}";
        assert_eq!(
            work_list_head("all", None, None, 0, p),
            "No open items in \u{201c}aspen\u{201d}."
        );
        assert_eq!(
            work_list_head("ready", None, None, 0, p),
            "Nothing is ready in \u{201c}aspen\u{201d}."
        );
        assert_eq!(
            work_list_head("mine", None, None, 0, p),
            "Nothing is assigned to you in \u{201c}aspen\u{201d}."
        );
        assert_eq!(
            work_list_head("all", Some("blocked"), None, 0, p),
            "No blocked items in \u{201c}aspen\u{201d}."
        );
        assert_eq!(
            work_list_head("ready", None, None, 1, p),
            "1 ready item in \u{201c}aspen\u{201d}:"
        );
        assert_eq!(
            work_list_head("mine", None, None, 2, p),
            "2 items assigned to you in \u{201c}aspen\u{201d}:"
        );
        assert_eq!(
            work_list_head("all", None, Some("ui"), 3, p),
            "3 open items labeled \"ui\" in \u{201c}aspen\u{201d}:"
        );
    }
}

#[cfg(test)]
mod authz_tests {
    /// Every tool this module offers has an entry in the authorization
    /// table, so none is refused as unknown.
    #[test]
    fn every_tool_has_an_authorization_entry() {
        let src = include_str!("tools.rs");
        let src = &src[..src.find("mod authz_tests").unwrap()];
        let mut n = 0;
        for part in src.split("aspen_core::ToolDef {").skip(1) {
            let name = part
                .split("name: \"")
                .nth(1)
                .and_then(|r| r.split('"').next())
                .expect("a tool name");
            assert!(
                crate::authz::tool_need(name).is_some(),
                "tool '{name}' has no entry in authz.rs"
            );
            n += 1;
        }
        assert!(n >= 20, "found only {n} tools");
    }
}
