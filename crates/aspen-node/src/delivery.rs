//! The delivery engine (PROPOSALS-2026-09-H.md, decision 2026-09-16).
//!
//! Owning the pipe makes delivery physics simple and exact:
//!
//! - recipient live + idle  → write now: wakes them, one batch, one turn
//! - recipient live + busy  → write now, exactly as an operator's message
//!   mid-turn: the harness appends it to its next model request, so the
//!   recipient sees it at the next sensible point in its own work and
//!   decides for itself whether to act now or park it. No interrupt —
//!   the sender's guess at urgency is not the recipient's judgement.
//! - recipient not running  → rows stay pending; delivered at next spawn
//!
//! Urgency is carried in the envelope for the recipient to read; it no
//! longer changes timing — except **ambient** (PROPOSALS-2026-11-A §A-3),
//! Aspen's own notices that can wait: they never wake anyone, and go out
//! with the next thing written to the agent. Agents cannot send ambient. Everything pending delivers together, in send
//! order. A machine notice (machine_notes.rs) goes the same way, once to
//! each agent. What a mid-turn write does *not* guarantee is a wake at the
//! boundary when the harness has no further model request in that turn:
//! node.rs watches the replay acks and nudges at the boundary for
//! anything still held (the record of every write is `inputs`).

use std::sync::Arc;

use tokio::sync::mpsc;

use crate::node::{ManagedSession, NodeInner, TurnState};
use crate::store::StoredMessage;

pub async fn run(inner: Arc<NodeInner>, mut rx: mpsc::UnboundedReceiver<String>) {
    while let Some(recipient) = rx.recv().await {
        if recipient == "operator" || recipient.starts_with("person:") {
            continue; // a person's mail is read from the store/UI, not injected
        }
        let Some(sess) = inner.live(&recipient) else {
            // Not running here. A node-qualified address (`name@node`) or a
            // bare name homed elsewhere forwards over the mesh when the
            // link is up; otherwise rows stay pending (next spawn here, or
            // next link-up).
            if let Some(mesh) = inner.mesh() {
                // `name@repo@node` names its home; `name@repo` may be homed
                // on a peer whose roster lists that key.
                let home = match crate::addr::home_node(&recipient) {
                    Some(node) => Some(node.to_owned()),
                    None => mesh.find_remote(&recipient).map(|(node, _)| node),
                };
                if let Some(node) = home {
                    if mesh.link_up(&node) {
                        crate::federation::forward_pending(&inner, &recipient, &node);
                    } else {
                        // No link: a relay mailbox carries it until the
                        // peer shows up (bounded; rows stay pending here
                        // until the peer's ack comes back).
                        crate::federation::mail_pending(&inner, &recipient, &node);
                    }
                }
            }
            continue;
        };
        if let Err(e) = attempt(&inner, &sess).await {
            tracing::warn!(recipient, error = %e, "bus delivery attempt failed; rows remain pending");
        }
    }
}

/// Write what is pending, and count what still waits, so that the console
/// can say so.
async fn attempt(inner: &Arc<NodeInner>, sess: &Arc<ManagedSession>) -> anyhow::Result<()> {
    let done = write(inner, sess).await;
    count(inner, sess);
    done
}

/// Count what still waits for this agent, for the console.
fn count(inner: &Arc<NodeInner>, sess: &ManagedSession) {
    let n = notes(inner, &sess.name).len();
    let had = std::mem::replace(&mut sess.summary.lock().unwrap().notes, n);
    if had != n {
        crate::federation::broadcast_roster(inner);
    }
}

/// The quiet notes that wait for an agent, oldest first: what goes with
/// the next thing written to it. Each is a line without its envelope.
pub fn notes(inner: &Arc<NodeInner>, agent: &str) -> Vec<serde_json::Value> {
    let pending = inner.store.pending_for(agent).unwrap_or_default();
    crate::settle::settle(inner, agent, pending)
        .keep
        .iter()
        .filter(|m| m.urgency == "ambient")
        .map(|m| serde_json::json!({ "at": m.created_at, "text": gist(&m.body) }))
        .chain(crate::machine_notes::unseen(inner, agent).iter().map(|n| {
            serde_json::json!({ "at": n.at, "text": format!("Machine notice: {}", gist(&n.text)) })
        }))
        .collect()
}

/// A turn that the runtime started by itself, for example when a command
/// in the background ended, has no write of Aspen's for a machine notice to
/// go with. At its first tool call another model request is certain, and a
/// notice written now is part of it, so it starts no turn of its own.
pub fn join_turn(inner: &Arc<NodeInner>, sess: &Arc<ManagedSession>) {
    use aspen_core::Harness;
    if !matches!(sess.harness, Harness::Claude | Harness::Codex) {
        return;
    }
    let Some(began) = sess.presence_detail().0 else {
        return;
    };
    let waits = crate::machine_notes::unseen(inner, &sess.name);
    if !waits.iter().any(|n| n.at <= began)
        || crate::signin::hold(inner, sess.harness.as_str()).is_some()
    {
        return;
    }
    let (inner, sess) = (inner.clone(), sess.clone());
    tokio::spawn(async move {
        let notes = crate::machine_notes::take(&inner, &sess.name, Some(began));
        if notes.is_empty() {
            return;
        }
        if let Err(e) = put(&inner, &sess, Vec::new(), Vec::new(), notes).await {
            tracing::warn!(agent = %sess.name, error = %e, "machine notice not written");
        }
        crate::machine_notes::recount(&inner);
    });
}

/// A notice's first line, without the bracket that says what it's about.
fn gist(body: &str) -> String {
    let l = body.lines().find(|l| !l.trim().is_empty()).unwrap_or("");
    let l = match l.strip_prefix('[').and_then(|r| r.split_once("] ")) {
        Some((_, rest)) => rest,
        None => l,
    };
    let mut out: String = l.trim().chars().take(200).collect();
    if l.trim().chars().count() > 200 {
        out.push('\u{2026}');
    }
    out
}

/// Ambient rows alone wait. An operator message takes them along
/// ([`riding`]).
async fn write(inner: &Arc<NodeInner>, sess: &Arc<ManagedSession>) -> anyhow::Result<()> {
    let pending = inner.store.pending_for(&sess.name)?;
    let quiet = |p: &[StoredMessage]| p.iter().all(|m| m.urgency == "ambient");
    if quiet(&pending) {
        return Ok(());
    }
    // The node's sign-in waits for the owner to confirm a new account:
    // rows stay pending and go once it is confirmed (Part 2 §5.3).
    if crate::signin::hold(inner, sess.harness.as_str()).is_some() {
        return Ok(());
    }
    // A sender whose role doesn't allow agent.message reaches it only as a
    // work request (Part 2 §5.5); the rest carry their sender's label.
    let (pending, labels) = prepare(inner, &sess.name, pending);
    if quiet(&pending) {
        return Ok(());
    }
    let notes = crate::machine_notes::take(inner, &sess.name, None);
    put(inner, sess, pending, labels, notes).await
}

/// These messages, after the machine notices taken for this agent, as one
/// text; the event log gets the write.
fn envelope(
    inner: &NodeInner,
    agent: &str,
    pending: &[StoredMessage],
    mut labels: Vec<Option<String>>,
    notes: &[crate::machine_notes::MachineNote],
    busy: bool,
) -> String {
    // The notices first: they are about where the agent works.
    let here = inner.node_name();
    let mut all: Vec<StoredMessage> = notes
        .iter()
        .map(|n| crate::machine_notes::message(&here, agent, n))
        .collect();
    labels.splice(0..0, all.iter().map(|_| None));
    all.extend(pending.iter().cloned());
    let _ = inner.store.record_event(
        agent,
        "ask",
        serde_json::json!({
            "from": "bus",
            "senders": all.iter().map(|m| m.sender.clone()).collect::<std::collections::BTreeSet<_>>(),
            "count": all.len(),
            "mid_turn": busy,
        }),
    );
    compose_labeled(&all, &labels)
}

fn via(busy: bool) -> &'static str {
    if busy {
        "mid-turn"
    } else {
        "wake"
    }
}

/// Write these messages, and the machine notices taken for this agent, as
/// one text.
async fn put(
    inner: &Arc<NodeInner>,
    sess: &Arc<ManagedSession>,
    pending: Vec<StoredMessage>,
    labels: Vec<Option<String>>,
    notes: Vec<crate::machine_notes::MachineNote>,
) -> anyhow::Result<()> {
    let busy = sess.turn_state() == TurnState::Busy;
    let text = envelope(inner, &sess.name, &pending, labels, &notes, busy);
    sess.mark_busy();
    // A wedged child must not stall delivery for every other agent.
    let ingest_uuid = tokio::time::timeout(
        std::time::Duration::from_secs(30),
        sess.handle.send_user(text.clone()),
    )
    .await
    .map_err(|_| {
        anyhow::anyhow!(
            "@{}: the session did not accept input within 30s",
            sess.name
        )
    })?
    // After the 30 s it may still arrive, so only a refusal gives them back.
    .inspect_err(|_| crate::machine_notes::give_back(inner, &sess.name, &notes))?;
    sess.sent(&ingest_uuid, &text);
    if !busy {
        // A bus row woke it: the turn is started by the first sender's
        // owner (PROPOSALS-2026-12-I Part 2 §5.2).
        if let Some(m) = pending.iter().find(|m| m.urgency != "ambient") {
            sess.summary.lock().unwrap().started_by =
                Some(crate::caller::by_sender(inner, &m.sender));
        }
    }
    let ids: Vec<i64> = pending.iter().map(|m| m.id).collect();
    inner
        .store
        .mark_delivered(&ids, via(busy), Some(&ingest_uuid))?;
    measure(inner, &pending);
    let _ = inner
        .store
        .record_input(&sess.name, &ingest_uuid, "bus", &text, busy, None);
    Ok(())
}

/// What waited for an agent and goes first in the write of an operator
/// message. Until [`Riding::written`], nothing counts as delivered: if the
/// message doesn't go, everything waits as before.
pub struct Riding {
    inner: Arc<NodeInner>,
    sess: Arc<ManagedSession>,
    pending: Vec<StoredMessage>,
    notes: Vec<crate::machine_notes::MachineNote>,
    text: String,
}

/// Take what waits for the session, in send order, to go in front of the
/// operator's `words`: the operator's reply to a message then comes after
/// that message, and the agent reads it all in one turn.
///
/// A runtime reads a command only at the start of a message. So a command
/// goes alone, and what waits goes with the next message.
pub fn riding(inner: &Arc<NodeInner>, sess: &Arc<ManagedSession>, words: &str) -> Option<Riding> {
    let pending = inner.store.pending_for(&sess.name).unwrap_or_default();
    if pending.is_empty() && crate::machine_notes::unseen(inner, &sess.name).is_empty() {
        return None;
    }
    let commands = inner
        .adapters
        .get(&sess.harness)
        .is_some_and(|a| a.capabilities().slash_commands);
    if (commands && is_command(words))
        || crate::signin::hold(inner, sess.harness.as_str()).is_some()
    {
        return None;
    }
    let (pending, labels) = prepare(inner, &sess.name, pending);
    let notes = crate::machine_notes::take(inner, &sess.name, None);
    if pending.is_empty() && notes.is_empty() {
        count(inner, sess);
        return None;
    }
    let busy = sess.turn_state() == TurnState::Busy;
    let text = envelope(inner, &sess.name, &pending, labels, &notes, busy);
    Some(Riding {
        inner: inner.clone(),
        sess: sess.clone(),
        pending,
        notes,
        text,
    })
}

/// `/compact`, `/plugin:skill and more`; not a path, `/home/ana`.
fn is_command(words: &str) -> bool {
    words
        .trim_start()
        .strip_prefix('/')
        .and_then(|r| r.split_whitespace().next().filter(|w| r.starts_with(w)))
        .is_some_and(|w| !w.contains('/'))
}

fn before(notices: &str, words: &str) -> String {
    format!("{notices}\n{words}")
}

fn before_blocks(notices: &str, content: &mut serde_json::Value) {
    let Some(blocks) = content.as_array_mut() else {
        return;
    };
    match blocks.first_mut() {
        Some(b) if b["type"] == "text" => {
            b["text"] = before(notices, b["text"].as_str().unwrap_or("")).into();
        }
        _ => blocks.insert(0, serde_json::json!({ "type": "text", "text": notices })),
    }
}

impl Riding {
    /// The whole text of the write.
    pub fn before(&self, words: &str) -> String {
        before(&self.text, words)
    }

    /// The same for a message made of content blocks.
    pub fn before_blocks(&self, content: &mut serde_json::Value) {
        before_blocks(&self.text, content);
    }

    /// The runtime has it, as the message `uuid`.
    pub fn written(mut self, uuid: &str, busy: bool) {
        self.notes.clear();
        let ids: Vec<i64> = self.pending.iter().map(|m| m.id).collect();
        if let Err(e) = self.inner.store.mark_delivered(&ids, via(busy), Some(uuid)) {
            tracing::warn!(agent = %self.sess.name, error = %e, "messages written with the operator's, but not marked");
        }
        measure(&self.inner, &self.pending);
        count(&self.inner, &self.sess);
    }
}

impl Drop for Riding {
    /// The message didn't go, or its caller stopped waiting for it.
    fn drop(&mut self) {
        crate::machine_notes::give_back(&self.inner, &self.sess.name, &self.notes);
    }
}

pub use aspen_core::bus::END as BUS_END;

/// How long one of Aspen's own notices waits before it says when it was
/// written: an hour.
const LATE: f64 = 3600.0;

/// The injection envelope: unmistakably bus traffic, never mistaken for the
/// operator. One write carries everything pending, in send order, each
/// message self-contained between its header line and `[aspen bus end]`.
pub fn compose(messages: &[StoredMessage]) -> String {
    compose_labeled(messages, &[])
}

/// [`compose`], each header followed by its sender's label when it has
/// one (`labels[i]` for `messages[i]`).
pub fn compose_labeled(messages: &[StoredMessage], labels: &[Option<String>]) -> String {
    let mut out = String::new();
    for (i, m) in messages.iter().enumerate() {
        if i > 0 {
            out.push('\n');
        }
        out.push_str(&format!("[aspen bus] {} from @{}", m.urgency, m.sender));
        if let Some(Some(l)) = labels.get(i) {
            out.push_str(&format!(" \u{2014} {l}"));
        }
        if m.to_display.starts_with('#') {
            out.push_str(&format!(" · {}", m.to_display));
        }
        if let Some(t) = &m.thread {
            out.push_str(&format!(" · thread {t}"));
        }
        if let Some(r) = &m.record_ref {
            out.push_str(&format!(" · record {r}"));
        }
        // One of Aspen's own that waited for the agent's next turn (a
        // machine notice, with no row, says when it was posted).
        if m.urgency == "ambient" && m.id != 0 && crate::store::now_epoch() - m.created_at > LATE {
            if let Some(at) = crate::when::local_time(m.created_at as i64) {
                out.push_str(&format!(" \u{b7} written {at}"));
            }
        }
        out.push('\n');
        out.push_str(m.body.trim_end());
        out.push('\n');
        out.push_str(BUS_END);
        out.push('\n');
    }
    out
}

// ------------------------------------------------------------ labels (§5.5)

/// Who sent a message, as a person: their id and name, and whether an
/// agent of theirs sent it or they did.
#[derive(Debug, Clone, PartialEq)]
pub struct Who {
    pub id: String,
    pub name: String,
    pub agent: bool,
}

/// Where the sender stands on the receiving agent's projects.
#[derive(Debug, Clone, PartialEq)]
pub enum Standing {
    /// Their role on a project the agent is on, and whether it allows
    /// `agent.message`.
    Role {
        role: String,
        project: String,
        message: bool,
    },
    /// Not on any of the agent's projects; the first one is named.
    NotOn { project: String },
    /// The agent is on no project.
    NoProject,
}

impl Standing {
    /// Whether the message may reach the agent as a message: the sender's
    /// role on one of its projects allows `agent.message`.
    fn may_message(&self) -> bool {
        matches!(self, Standing::Role { message: true, .. })
    }
}

/// The label after the sender in a header: "agent of Ana Ruiz, observer
/// on “billing”", or "Ana Ruiz, not on “billing”" when the person sent it.
pub fn label_text(who: &Who, standing: &Standing) -> String {
    let whose = if who.agent {
        format!("agent of {}", who.name)
    } else {
        who.name.clone()
    };
    match standing {
        Standing::Role { role, project, .. } => {
            format!("{whose}, {role} on \u{201c}{project}\u{201d}")
        }
        Standing::NotOn { project } => format!("{whose}, not on \u{201c}{project}\u{201d}"),
        Standing::NoProject => format!("{whose}, not on a project with this agent"),
    }
}

/// The person behind a stored sender: `person:<id>`, `operator` (this
/// node's person), `operator@node`, or an agent's address (its home
/// node's person; a local agent is this node's).
fn sender_person(
    mesh: &crate::federation::MeshState,
    dir: &aspen_wire::identity::Directory,
    me: &str,
    sender: &str,
) -> Option<Who> {
    let name_of = |id: &str, fallback: &str| {
        dir.people
            .iter()
            .find(|p| p.id == id)
            .map(|p| p.name.clone())
            .unwrap_or_else(|| fallback.to_owned())
    };
    if let Some(id) = sender.strip_prefix("person:") {
        let p = dir.people.iter().find(|p| p.id == id)?;
        return Some(Who {
            id: p.id.clone(),
            name: p.name.clone(),
            agent: false,
        });
    }
    let agent = sender != "operator" && crate::addr::operator_node(sender).is_none();
    let p = match crate::addr::home_node(sender).filter(|n| *n != me) {
        Some(node) => mesh.person_of(node)?,
        None => mesh.my_person()?,
    };
    Some(Who {
        name: name_of(&p.id, &p.name),
        id: p.id,
        agent,
    })
}

/// A message's label for `agent`, and where its sender stands; `None` on
/// a mesh with one person, for this node's own person, and for a sender
/// whose person isn't known (a version 1 peer).
pub fn label(
    inner: &Arc<NodeInner>,
    agent: &str,
    sender: &str,
) -> Option<(String, Standing, Vec<crate::store::Board>)> {
    let mesh = inner.mesh()?;
    let dir = mesh.config.read().unwrap().directory()?;
    if dir.people.len() < 2 {
        return None;
    }
    let who = sender_person(&mesh, &dir, &inner.node_name(), sender)?;
    if mesh.my_person().is_some_and(|p| p.id == who.id) {
        return None;
    }
    let projects = crate::projects::of_agent(inner, agent);
    let owner = mesh.is_mesh_owner(&who.id);
    let now = crate::store::now_epoch() as u64;
    // Each project the sender has a role on; the first whose role allows
    // `agent.message` names the label, else the first with any role.
    let roles: Vec<Standing> = projects
        .iter()
        .filter_map(|b| {
            if owner {
                return Some(Standing::Role {
                    role: "owner".into(),
                    project: b.name.clone(),
                    message: true,
                });
            }
            let list = mesh.role_list(&b.id)?;
            let role = list.role_of(&who.id)?.to_owned();
            Some(Standing::Role {
                message: list.allows(&who.id, "agent.message", now),
                role,
                project: b.name.clone(),
            })
        })
        .collect();
    let standing = roles
        .iter()
        .find(|s| s.may_message())
        .or_else(|| roles.first())
        .cloned()
        .unwrap_or_else(|| match projects.first() {
            Some(b) => Standing::NotOn {
                project: b.name.clone(),
            },
            None => Standing::NoProject,
        });
    Some((label_text(&who, &standing), standing, projects))
}

/// How long each message waited for its agent.
pub fn measure(inner: &Arc<NodeInner>, delivered: &[StoredMessage]) {
    for m in delivered {
        inner
            .measure
            .since(&crate::measure::BUS_DELIVERED, &[&m.urgency], m.created_at);
    }
}

/// Label what is pending for `agent`, and take out the messages whose
/// sender's role on its projects doesn't allow `agent.message` (or who
/// has none): each becomes a work request to the
/// agent's first project that takes them, or, with none, mail for this
/// node's owner. Those rows are marked delivered, never written to the
/// agent. Aspen's own notices are compared with how things stand first
/// (settle.rs).
pub fn prepare(
    inner: &Arc<NodeInner>,
    agent: &str,
    pending: Vec<StoredMessage>,
) -> (Vec<StoredMessage>, Vec<Option<String>>) {
    let pending = crate::settle::settle(inner, agent, pending).save(inner);
    let mut keep = Vec::new();
    let mut labels = Vec::new();
    for m in pending {
        match label(inner, agent, &m.sender) {
            Some((_, standing, projects)) if !standing.may_message() => {
                let via = redirect(inner, agent, &m, &projects);
                let _ = inner.store.mark_delivered(&[m.id], via, None);
            }
            l => {
                labels.push(l.map(|(text, _, _)| text));
                keep.push(m);
            }
        }
    }
    (keep, labels)
}

/// A message from someone not on the agent's projects: a request to the
/// first of them that uses work items, else mail for the operator.
/// Returns how it went, for the row's `delivered_via`.
fn redirect(
    inner: &Arc<NodeInner>,
    agent: &str,
    m: &StoredMessage,
    projects: &[crate::store::Board],
) -> &'static str {
    let label = label(inner, agent, &m.sender)
        .map(|(t, _, _)| t)
        .unwrap_or_default();
    let first = m.body.lines().find(|l| !l.trim().is_empty()).unwrap_or("");
    let mut title: String = first.trim().chars().take(80).collect();
    if title.chars().count() < first.trim().chars().count() {
        title.push('\u{2026}');
    }
    if title.is_empty() {
        title = "A message".into();
    }
    let body = format!(
        "@{} ({label}) sent this to @{} as a message. The sender's role doesn't allow messaging the project's agents, so it arrived as a request.\n\n{}",
        m.sender,
        crate::addr::bare(agent),
        m.body.trim_end()
    );
    let (from, node) = match crate::addr::home_node(&m.sender) {
        Some(n) => (
            crate::addr::strip_node(&m.sender, n).to_owned(),
            n.to_owned(),
        ),
        None => (m.sender.clone(), inner.node_name()),
    };
    if let Some(to) = projects.iter().find(|b| {
        crate::projects::work_on(b)
            && crate::projects::status(b) != "archived"
            && crate::join::out(b).is_none()
    }) {
        match crate::work::request_from(inner, to, &from, &node, &title, &body) {
            Ok(_) => return "request",
            Err(e) => {
                tracing::warn!(agent, error = %e, "message from outside the project: request failed; sending it to the operator")
            }
        }
    }
    let text = format!(
        "@{} ({label}) sent this to @{}. The sender's role doesn't allow messaging that agent, and none of its projects takes requests, so it came to you instead.\n\n{}",
        m.sender,
        crate::addr::bare(agent),
        m.body.trim_end()
    );
    if inner
        .store
        .insert_message(
            &m.sender,
            "operator",
            "@operator",
            &m.urgency,
            &text,
            m.thread.as_deref(),
            m.record_ref.as_deref(),
            None,
        )
        .is_ok()
    {
        inner.tick_delivery("operator");
    }
    "operator"
}

#[cfg(test)]
mod tests {
    use super::*;

    fn msg(urgency: &str, sender: &str, body: &str) -> StoredMessage {
        StoredMessage {
            id: 1,
            uuid: "u".into(),
            thread: None,
            sender: sender.into(),
            recipient: "impl".into(),
            to_display: "@impl".into(),
            urgency: urgency.into(),
            body: body.into(),
            record_ref: None,
            created_at: 0.0,
            delivered_at: None,
            delivered_via: None,
            ingested_at: None,
            post: None,
        }
    }

    #[test]
    fn compose_single_and_batch() {
        let one = compose(&[msg("normal", "arch", "hello")]);
        assert!(one.starts_with("[aspen bus] normal from @arch"));
        assert!(one.trim_end().ends_with(BUS_END));
        assert!(one.contains("hello"));
        let two = compose(&[
            msg("normal", "arch", "first"),
            msg("gating", "op", "second"),
        ]);
        assert!(two.starts_with("[aspen bus] "));
        assert_eq!(two.matches(BUS_END).count(), 2);
        // Send order preserved in the rendered text.
        assert!(two.find("first").unwrap() < two.find("second").unwrap());
    }

    #[test]
    fn a_command_is_one_word_after_a_slash() {
        for w in ["/compact", " /model opus", "/aspen:style x/y", "/a\n/b"] {
            assert!(is_command(w), "{w}");
        }
        for w in ["/home/ana is full", "/ x", "/", "see /compact", ""] {
            assert!(!is_command(w), "{w}");
        }
    }

    #[test]
    fn notices_go_before_the_words_and_split_off_again() {
        let notices = compose(&[
            msg("ambient", "op", "joined"),
            msg("ambient", "op", "moved"),
        ]);
        let image = serde_json::json!({ "type": "image", "source": {} });
        let mut content = serde_json::json!([{ "type": "text", "text": "look" }, image]);
        before_blocks(&notices, &mut content);
        assert_eq!(content[1], image);
        let line = serde_json::json!({
            "role": "user", "uuid": "u", "images": ["pic"], "text": content[0]["text"],
        });
        let got: Vec<_> = crate::node::split_user_item(&line)
            .iter()
            .map(|i| {
                (
                    i["uuid"].clone(),
                    i["bus"].clone(),
                    i.get("images").is_some(),
                )
            })
            .collect();
        assert_eq!(
            serde_json::json!(got),
            serde_json::json!([
                ["u#0", true, false],
                ["u#1", true, false],
                ["u", false, true]
            ])
        );
        let mut content = serde_json::json!([image]);
        before_blocks(&notices, &mut content);
        assert_eq!(content[0]["text"], notices.as_str());
        assert_eq!(content[1], image);
    }

    #[test]
    fn a_label_follows_the_sender() {
        let ms = [
            msg("normal", "x@web@ana-mac", "hi"),
            msg("normal", "arch", "yo"),
        ];
        let labels = [
            Some("agent of Ana Ruiz, observer on \u{201c}billing\u{201d}".to_owned()),
            None,
        ];
        let text = compose_labeled(&ms, &labels);
        assert!(text.starts_with(
            "[aspen bus] normal from @x@web@ana-mac \u{2014} agent of Ana Ruiz, observer on \u{201c}billing\u{201d}\nhi"
        ));
        assert!(text.contains("[aspen bus] normal from @arch\nyo"));
    }

    #[test]
    fn label_words() {
        let ana = Who {
            id: "a".into(),
            name: "Ana Ruiz".into(),
            agent: true,
        };
        let on = Standing::Role {
            role: "observer".into(),
            project: "billing".into(),
            message: false,
        };
        assert_eq!(
            label_text(&ana, &on),
            "agent of Ana Ruiz, observer on \u{201c}billing\u{201d}"
        );
        let off = Standing::NotOn {
            project: "billing".into(),
        };
        let person = Who {
            agent: false,
            ..ana.clone()
        };
        assert_eq!(
            label_text(&person, &off),
            "Ana Ruiz, not on \u{201c}billing\u{201d}"
        );
        // An observer's role doesn't allow agent.message: a request.
        assert!(!on.may_message() && !off.may_message() && !Standing::NoProject.may_message());
        let builder = Standing::Role {
            role: "builder".into(),
            project: "billing".into(),
            message: true,
        };
        assert!(builder.may_message());
    }
}
