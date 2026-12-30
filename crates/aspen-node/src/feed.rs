//! The change feed (w-8c98): the node says what changed, so a console
//! fetches that and nothing else, in place of asking for everything every
//! few seconds. A frame names topics and carries no content, so it needs
//! no filter for who reads it.
//!
//! Changes come from two places:
//! - the store: SQLite tells `Dirty` the table of every row written, so no
//!   writer has to remember to announce;
//! - what lives in memory (turn states, prompts, links, rosters): while
//!   someone watches, its fingerprint is taken once a second and compared.
//!
//! With no one watching, nothing runs.
//!
//! What a person needs, their mail and notices also come from the other
//! nodes. For a console, this node watches its peers the same way, and
//! `covered` names the topics that are announced in full: with an older
//! peer linked those three aren't, and the console keeps asking.

use std::collections::{BTreeMap, HashMap};
use std::hash::{Hash, Hasher};
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use tokio::sync::{broadcast, Notify};

use crate::node::{NodeInner, TurnState};

/// Something in the agent list.
pub const AGENTS: u32 = 1;
/// Who is running, busy, or idle: a part of `AGENTS` that changes less.
pub const LIVE: u32 = 1 << 1;
pub const NEEDS: u32 = 1 << 2;
pub const MAIL: u32 = 1 << 3;
pub const NOTICES: u32 = 1 << 4;
pub const BOARDS: u32 = 1 << 5;
pub const WORK: u32 = 1 << 6;
pub const FILES: u32 = 1 << 7;
pub const NODE: u32 = 1 << 8;
/// `covered` may have changed.
const COVER: u32 = 1 << 30;
/// A message was written: `MAIL` when it was someone's mail.
const MESSAGES: u32 = 1 << 31;

const TOPICS: &[(u32, &str)] = &[
    (AGENTS, "agents"),
    (LIVE, "live"),
    (NEEDS, "needs"),
    (MAIL, "mail"),
    (NOTICES, "notices"),
    (BOARDS, "boards"),
    (WORK, "work"),
    (FILES, "files"),
    (NODE, "node"),
];
const ALL: u32 = (1 << 9) - 1;
/// What also comes from other nodes, asked of them when a console asks.
const FROM_PEERS: u32 = NEEDS | MAIL | NOTICES;

/// The `sub` names for this feed (an older node has no such agent and ends
/// the subscription, which is how the other side learns to keep asking).
pub const SUB: &str = "*changes";
/// The same for a node: only what changed on the node asked, so two nodes
/// that watch each other don't pass a change back and forth.
pub const SUB_HERE: &str = "*changes-here";

/// How often a quiet feed says it's still there.
const BEAT: Duration = Duration::from_secs(25);
/// How often what's in memory is compared.
const LOOK: Duration = Duration::from_secs(1);
/// Writes close together become one frame.
const GATHER: Duration = Duration::from_millis(150);
/// The watch goes on this long with no one watching, so a page that loads
/// again doesn't start over.
const LINGER: Duration = Duration::from_secs(10);
/// A peer without the feed is asked for it again after this.
const RETRY: Duration = Duration::from_secs(60);
/// A covered answer is asked for again after this, whatever was announced.
const TRUST_FOR: Duration = Duration::from_secs(55);

fn names(bits: u32) -> Vec<&'static str> {
    TOPICS
        .iter()
        .filter(|(b, _)| bits & b != 0)
        .map(|(_, n)| *n)
        .collect()
}

fn bits_of(names: &Value) -> u32 {
    names
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|n| TOPICS.iter().find(|(_, t)| n.as_str() == Some(t)))
        .fold(0, |a, (b, _)| a | b)
}

/// What a write to `table` changes. A table that no topic covers is listed
/// as 0, and a test fails for one that isn't listed.
fn of_table(table: &str) -> Option<u32> {
    Some(match table {
        "messages" => MESSAGES | AGENTS,
        "agents" => AGENTS,
        "notices" => NOTICES | NEEDS,
        "adoptions" => NEEDS,
        // An agent's **take work** and a card's project name come from it.
        "boards" => BOARDS | AGENTS | NEEDS,
        "desks" | "removed_projects" => BOARDS,
        "project_work" => WORK | NEEDS,
        "project_files" | "project_disk" => FILES,
        "repos" | "channels" | "channel_members" | "bookmarks" | "events" | "links" | "lineage"
        | "marketplaces" | "plugin_library" | "plugin_rules" | "replicas" | "project_blobs"
        | "project_replicas" | "repo_meshes" | "templates" | "skills" | "harness_defaults"
        | "inputs" | "push_subs" | "memory_base" | "seen_sessions" | "served_roots"
        | "link_pending" | "project_standards" | "moves" | "queued_inputs" | "machine_notes"
        | "machine_note_told" | "role_told" | "answer_permits" | "asked" | "code_permits"
        | "code_reads" | "merged_via" => 0,
        _ => return None,
    })
}

/// What the store has written since the last look.
#[derive(Default)]
pub struct Dirty {
    bits: AtomicU32,
    wake: Notify,
}

impl Dirty {
    /// SQLite calls this for each row, with the store's connection held:
    /// it must not touch the store.
    pub fn wrote(&self, table: &str) {
        self.mark(of_table(table).unwrap_or(0));
    }
    fn mark(&self, bits: u32) {
        if bits != 0 && self.bits.fetch_or(bits, Ordering::AcqRel) & bits != bits {
            self.wake.notify_one();
        }
    }
    fn take(&self) -> u32 {
        self.bits.swap(0, Ordering::AcqRel)
    }
}

#[derive(Clone, Copy)]
struct Said {
    bits: u32,
    from_peer: bool,
}

/// This node's watch on one peer.
struct PeerWatch {
    id: String,
    /// It answered, so its changes arrive.
    up: bool,
    /// Ended: ask again then.
    retry: Option<Instant>,
    /// When it last said a topic changed.
    changed: HashMap<u32, Instant>,
}

pub struct Feed {
    tx: broadcast::Sender<Said>,
    /// Streams of any kind, and those for consoles.
    watchers: AtomicUsize,
    consoles: AtomicUsize,
    /// The last fingerprints; None while no one watches.
    prints: Mutex<Option<Prints>>,
    starting: tokio::sync::Mutex<()>,
    peers: Mutex<HashMap<String, PeerWatch>>,
}

impl Default for Feed {
    fn default() -> Self {
        Feed {
            tx: broadcast::channel(256).0,
            watchers: AtomicUsize::new(0),
            consoles: AtomicUsize::new(0),
            prints: Mutex::new(None),
            starting: tokio::sync::Mutex::new(()),
            peers: Mutex::new(HashMap::new()),
        }
    }
}

// ------------------------------------------------------------ fingerprints

#[derive(Clone, Default, PartialEq, Debug)]
struct Prints {
    agents: u64,
    live: u64,
    needs: u64,
    /// Read from files, so looked at every third time.
    files: u64,
    config: u64,
    links: u64,
    node: u64,
    mail: u64,
    /// Writes by another process, which the hook doesn't see.
    outside: i64,
    looks: u32,
}

fn print_of(f: impl FnOnce(&mut std::collections::hash_map::DefaultHasher)) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    f(&mut h);
    h.finish()
}

fn say(h: &mut impl Hasher, v: &impl serde::Serialize) {
    serde_json::to_string(v).unwrap_or_default().hash(h);
}

fn look(inner: &Arc<NodeInner>, last: Option<&Prints>) -> Prints {
    let looks = last.map_or(0, |p| p.looks.wrapping_add(1));
    let mesh = inner.mesh();
    let me = inner.node_name();
    let mut sessions: Vec<_> = inner.sessions.lock().unwrap().values().cloned().collect();
    sessions.sort_by(|a, b| a.name.cmp(&b.name));
    let mut remote = mesh
        .as_ref()
        .map(|m| m.remote_snapshot())
        .unwrap_or_default();
    remote.sort_by(|a, b| a.0.cmp(&b.0));
    let mut up = mesh.as_ref().map(|m| m.up_peers()).unwrap_or_default();
    up.sort();
    let busy = |s: &crate::node::ManagedSession| s.turn_state() == TurnState::Busy;

    let live = print_of(|h| {
        for s in &sessions {
            (&s.name, busy(s)).hash(h);
        }
        up.hash(h);
        for (n, agents) in &remote {
            for a in agents {
                (n, &a.name, a.live, &a.turn_state).hash(h);
            }
        }
    });
    let agents = print_of(|h| {
        live.hash(h);
        for s in &sessions {
            say(h, &crate::node::summary_json(s));
            say(h, &*s.activity_counts.lock().unwrap());
            say(h, &crate::node::mcp_summary(s));
            s.spawn_note.lock().unwrap().hash(h);
        }
        for a in inner.store.agents().unwrap_or_default() {
            // Asking also keeps a shown folder's git state current.
            say(h, &crate::gitstate::shown(&a.repo));
            if inner.live(&a.name).is_some() {
                say(h, &inner.last_active(&a));
            }
        }
        for (n, agents) in &remote {
            n.hash(h);
            say(h, agents);
        }
    });
    let needs = print_of(|h| {
        for s in &sessions {
            for p in s.broker.iter().flat_map(|b| b.open_prompts()) {
                (&s.name, p.request_id).hash(h);
            }
        }
        say(
            h,
            &inner
                .signin
                .all(&me)
                .into_iter()
                .collect::<BTreeMap<_, _>>(),
        );
        for (n, list) in crate::runtimes::all(inner)
            .into_iter()
            .collect::<BTreeMap<_, _>>()
        {
            for run in list.into_iter().filter_map(|r| r.run) {
                n.hash(h);
                say(h, &run);
            }
        }
        crate::authz::trust_seen_id(inner).hash(h);
    });
    let configs = mesh.as_ref().map(|m| m.configs()).unwrap_or_default();
    let config = print_of(|h| say(h, &configs));
    let files = match last {
        Some(p) if !looks.is_multiple_of(3) => p.files,
        _ => print_of(|h| {
            say(h, &crate::memory::conflicts(inner));
            if let Some(dir) = inner.data_dir.as_deref() {
                for c in configs.iter().filter(|c| c.controller.is_some()) {
                    say(h, &crate::fleet_notice::json_for(inner, &c.mesh));
                    say(
                        h,
                        &crate::terms::json_for(dir, &c.mesh, &c.root_public, &c.mesh),
                    );
                }
            }
        }),
    };
    let node = print_of(|h| {
        say(h, &inner.servicing.roster_json(""));
        say(h, &*inner.servicing.rollout.lock().unwrap());
        // The other nodes' versions and updates, from their rosters.
        let health: BTreeMap<_, _> = match &mesh {
            Some(m) => m.health.lock().unwrap().clone().into_iter().collect(),
            None => BTreeMap::new(),
        };
        for (n, p) in health {
            (n, p.version, p.update_available, p.service_state).hash(h);
            (p.service_detail, p.policy).hash(h);
            say(h, &p.last_outcome);
        }
        crate::caller::owner_name(inner).hash(h);
    });
    Prints {
        agents,
        live,
        needs,
        files,
        config,
        links: print_of(|h| up.hash(h)),
        node,
        mail: print_of(|h| inner.store.mail_mark().hash(h)),
        outside: inner.store.written_elsewhere(),
        looks,
    }
}

impl Prints {
    fn changed_since(&self, was: &Prints) -> u32 {
        let mut bits = 0;
        let mut on = |a: u64, b: u64, topics: u32| {
            if a != b {
                bits |= topics;
            }
        };
        on(self.agents, was.agents, AGENTS);
        on(self.live, was.live, LIVE);
        on(self.needs, was.needs, NEEDS);
        on(self.files, was.files, NEEDS);
        // Who may read what, and an organization's word.
        on(self.config, was.config, NEEDS | BOARDS | NODE);
        on(self.links, was.links, FROM_PEERS | NODE);
        on(self.node, was.node, NODE);
        on(self.mail, was.mail, MAIL | NEEDS);
        on(self.outside as u64, was.outside as u64, ALL);
        bits
    }
}

// --------------------------------------------------------------- the watch

fn announce(inner: &NodeInner, bits: u32, from_peer: bool) {
    if bits != 0 {
        let _ = inner.feed.tx.send(Said { bits, from_peer });
    }
}

/// Announce topics to the consoles here: for an answer that arrived after
/// the console stopped waiting for it.
pub fn touch(inner: &NodeInner, bits: u32) {
    announce(inner, bits, true);
}

async fn look_now(inner: &Arc<NodeInner>) -> u32 {
    let (i, last) = (inner.clone(), inner.feed.prints.lock().unwrap().clone());
    // Files and the store: not on a runtime worker.
    let Ok(now) = tokio::task::spawn_blocking(move || look(&i, last.as_ref())).await else {
        return 0;
    };
    let mut prints = inner.feed.prints.lock().unwrap();
    let bits = prints.as_ref().map_or(0, |was| now.changed_since(was));
    *prints = Some(now);
    bits
}

async fn run(inner: Weak<NodeInner>) {
    let mut looked = Instant::now();
    let mut watched = Instant::now();
    loop {
        let Some(node) = inner.upgrade() else { return };
        tokio::select! {
            _ = node.store.dirty.wake.notified() => tokio::time::sleep(GATHER).await,
            _ = tokio::time::sleep(LOOK) => {}
        }
        if node.feed.watchers.load(Ordering::SeqCst) > 0 {
            watched = Instant::now();
        } else if watched.elapsed() > LINGER {
            // Under the lock a new stream takes to start the watch.
            let _start = node.feed.starting.lock().await;
            if node.feed.watchers.load(Ordering::SeqCst) == 0 {
                *node.feed.prints.lock().unwrap() = None;
                return;
            }
        }
        let wrote = node.store.dirty.take();
        let mut bits = wrote & ALL;
        if wrote & MESSAGES != 0 || looked.elapsed() >= LOOK - GATHER {
            bits |= look_now(&node).await;
            looked = Instant::now();
        }
        announce(&node, bits, false);
        watch_peers(&node);
    }
}

/// The linked nodes that hold a part of `FROM_PEERS`.
fn asked_peers(mesh: &crate::federation::MeshState) -> Vec<String> {
    let mut v = mesh.up_serving("mail");
    v.extend(mesh.up_serving("trust"));
    v.sort();
    v.dedup();
    v.retain(|p| !mesh.is_console(p));
    v
}

/// While a console watches here, watch every linked peer.
fn watch_peers(inner: &Arc<NodeInner>) {
    let Some(mesh) = inner.mesh() else { return };
    let want = if inner.feed.consoles.load(Ordering::SeqCst) > 0 {
        asked_peers(&mesh)
    } else {
        Vec::new()
    };
    let (mut drop_, mut start) = (Vec::new(), Vec::new());
    {
        let mut peers = inner.feed.peers.lock().unwrap();
        peers.retain(|p, w| {
            let keep = want.contains(p);
            if !keep && w.retry.is_none() {
                drop_.push((p.clone(), w.id.clone()));
            }
            keep
        });
        for p in want {
            let due = peers
                .get(&p)
                .is_none_or(|w| w.retry.is_some_and(|t| t <= Instant::now()));
            if due {
                let id = uuid::Uuid::new_v4().to_string();
                peers.insert(
                    p.clone(),
                    PeerWatch {
                        id: id.clone(),
                        up: false,
                        retry: None,
                        changed: HashMap::new(),
                    },
                );
                start.push((p, id));
            }
        }
    }
    for (p, id) in drop_ {
        mesh.remote_subs.lock().unwrap().remove(&id);
        let _ = mesh.send_to(&p, &json!({ "t": "unsub", "id": id }));
        announce(inner, COVER, true);
    }
    for (p, id) in start {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<Value>();
        mesh.remote_subs
            .lock()
            .unwrap()
            .insert(id.clone(), (p.clone(), tx));
        let sent = mesh.send_to(&p, &json!({ "t": "sub", "id": id, "agent": SUB_HERE }));
        if sent.is_err() {
            mesh.remote_subs.lock().unwrap().remove(&id);
        }
        // A new link may not be covered yet.
        announce(inner, COVER, true);
        let node = Arc::downgrade(inner);
        tokio::spawn(async move {
            // Ends when the link does, or at `sub_end`.
            while let Some(f) = rx.recv().await {
                let Some(ev) = f.get("ev") else { break };
                let Some(node) = node.upgrade() else { return };
                peer_said(&node, &p, &id, ev);
            }
            let Some(node) = node.upgrade() else { return };
            if let Some(w) = node.feed.peers.lock().unwrap().get_mut(&p) {
                if w.id == id {
                    w.up = false;
                    w.retry = Some(Instant::now() + RETRY);
                }
            }
            announce(&node, COVER, true);
        });
    }
}

fn peer_said(inner: &Arc<NodeInner>, peer: &str, id: &str, ev: &Value) {
    let mut bits = bits_of(&ev["changed"]) & FROM_PEERS;
    {
        let mut peers = inner.feed.peers.lock().unwrap();
        let Some(w) = peers.get_mut(peer).filter(|w| w.id == id) else {
            return;
        };
        if !w.up {
            // What changed before it answered is asked for once.
            w.up = true;
            bits = FROM_PEERS;
        }
        for (b, _) in TOPICS.iter().filter(|(b, _)| bits & b != 0) {
            w.changed.insert(*b, Instant::now());
        }
    }
    announce(inner, bits | COVER, true);
}

/// The topics announced in full. What a peer without the feed holds a part
/// of isn't.
fn covered(inner: &NodeInner) -> u32 {
    let Some(mesh) = inner.mesh() else { return ALL };
    let asked = asked_peers(&mesh);
    let peers = inner.feed.peers.lock().unwrap();
    if asked.iter().all(|p| peers.get(p).is_some_and(|w| w.up)) {
        ALL
    } else {
        ALL & !FROM_PEERS
    }
}

/// Whether `peer`'s answer, asked for at `asked`, still stands. None when
/// the peer doesn't say what changes, so its answers go by their age.
pub fn stands(inner: &NodeInner, peer: &str, topic: u32, asked: Instant) -> Option<bool> {
    let peers = inner.feed.peers.lock().unwrap();
    let w = peers.get(peer).filter(|w| w.up)?;
    let since = w.changed.get(&topic);
    Some(asked.elapsed() < TRUST_FOR && since.is_none_or(|at| *at < asked))
}

/// The topic a fanned-out operation is part of.
pub fn topic_of(op: &str) -> Option<u32> {
    match op {
        "needs" => Some(NEEDS),
        "operator_mail" => Some(MAIL),
        "notices" => Some(NOTICES),
        _ => None,
    }
}

// ------------------------------------------------------------- one watcher

/// One console's or node's view of the feed.
pub struct Stream {
    inner: Arc<NodeInner>,
    rx: broadcast::Receiver<Said>,
    console: bool,
    said: Option<u32>,
}

impl Drop for Stream {
    fn drop(&mut self) {
        self.inner.feed.watchers.fetch_sub(1, Ordering::SeqCst);
        if self.console {
            self.inner.feed.consoles.fetch_sub(1, Ordering::SeqCst);
        }
    }
}

/// Start watching. `console`: with the peers' part.
pub async fn watch(inner: &Arc<NodeInner>, console: bool) -> Stream {
    let feed = &inner.feed;
    feed.watchers.fetch_add(1, Ordering::SeqCst);
    if console {
        feed.consoles.fetch_add(1, Ordering::SeqCst);
    }
    let stream = Stream {
        inner: inner.clone(),
        rx: feed.tx.subscribe(),
        console,
        said: None,
    };
    let _start = feed.starting.lock().await;
    let running = feed.prints.lock().unwrap().is_some();
    if !running {
        // The baseline comes before the first frame: the watcher fetches
        // after that frame, so a change in between is announced.
        look_now(inner).await;
        // It must be there even when the look failed, or this starts twice.
        feed.prints.lock().unwrap().get_or_insert_default();
        tokio::spawn(run(Arc::downgrade(inner)));
    }
    if console {
        watch_peers(inner);
    }
    stream
}

impl Stream {
    /// The next frame, `{covered, changed}`: the first at once, then each
    /// change, and an empty one when it has been quiet for `BEAT`. None
    /// when the node goes down. Safe to drop and call again.
    pub async fn next(&mut self) -> Option<Value> {
        let mut bits = 0;
        if self.said.is_some() {
            let beat = tokio::time::sleep(BEAT);
            tokio::pin!(beat);
            loop {
                let got = tokio::select! {
                    r = self.rx.recv() => r,
                    _ = &mut beat => break,
                };
                match got {
                    Ok(s) if s.from_peer && !self.console => continue,
                    Ok(s) => bits |= s.bits,
                    Err(broadcast::error::RecvError::Lagged(_)) => bits |= ALL,
                    Err(broadcast::error::RecvError::Closed) => return None,
                }
                if !self.console {
                    bits &= FROM_PEERS;
                }
                // `COVER` alone is news only when the answer changed.
                if bits & ALL != 0 || (bits & COVER != 0 && self.said != Some(self.cover())) {
                    break;
                }
            }
        }
        let cover = self.cover();
        self.said = Some(cover);
        Some(json!({ "covered": names(cover), "changed": names(bits) }))
    }

    fn cover(&self) -> u32 {
        if self.console {
            covered(&self.inner)
        } else {
            FROM_PEERS
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::BusStore;

    /// A new table must say which topics it changes, or that it changes
    /// none; otherwise a console would show old rows for a minute.
    #[test]
    fn every_table_says_what_it_changes() {
        let store = BusStore::open_in_memory().unwrap();
        let unknown: Vec<String> = store
            .table_names()
            .into_iter()
            .filter(|t| of_table(t).is_none())
            .collect();
        assert!(
            unknown.is_empty(),
            "add these to feed::of_table: {unknown:?}"
        );
    }

    #[test]
    fn a_write_marks_its_topics_and_wakes_the_watch_once() {
        let d = Dirty::default();
        d.wrote("project_work");
        d.wrote("project_work");
        d.wrote("events");
        assert_eq!(d.take(), WORK | NEEDS);
        assert_eq!(d.take(), 0);
    }

    #[test]
    fn topics_go_by_name_both_ways() {
        assert_eq!(names(NEEDS | MAIL), ["needs", "mail"]);
        assert_eq!(bits_of(&json!(names(ALL))), ALL);
        assert_eq!(bits_of(&json!(["needs", "later-topic"])), NEEDS);
        assert_eq!(bits_of(&Value::Null), 0);
    }

    #[test]
    fn a_change_names_only_its_topics() {
        let was = Prints::default();
        let with = |f: fn(&mut Prints)| {
            let mut p = was.clone();
            f(&mut p);
            p.changed_since(&was)
        };
        assert_eq!(with(|_| {}), 0);
        assert_eq!(with(|p| p.agents = 1), AGENTS);
        assert_eq!(with(|p| p.mail = 1), MAIL | NEEDS);
        assert_eq!(with(|p| p.links = 1), FROM_PEERS | NODE);
        assert_eq!(with(|p| p.outside = 1), ALL);
    }
}
