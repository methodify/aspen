//! Acting on an organization's fleet notice (w-0a1d): the lowest versions
//! of Aspen and of each runtime that an organization wants on its machines.
//! The format is `aspen_wire::fleet::FleetNotice`; the design is in the
//! aspen project's `proposals/2026-12-O-fleet-formats.md`, §4.
//!
//! Each notice is judged by the terms this machine's owner accepted for the
//! organization that signed it (`terms.rs`). Under `updates: ask` it is a
//! card, and the owner decides. Under `managed` this module decides when to
//! start, and `servicing.rs` and `runtimes.rs` do the update as they do any
//! other: from the release channel with its checksum, or with the runtime's
//! own updater. A notice names no program and no address, and a version
//! that is already met is never changed, so nothing goes back.
//!
//! A machine that runs from an image does nothing here: an update would be
//! gone at its next start. Its report says so.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use aspen_wire::fleet::{self, FleetNotice};
use aspen_wire::identity::Signed;

use crate::mesh::now_secs;
use crate::node::NodeInner;
use crate::servicing::{NodeState, Outcome};

/// Who asked, in an update's record and in the report.
pub const ORG: &str = "organization";
const TRIES_FILE: &str = "fleet-tries.json";
/// An urgent update starts within this long, at a random moment, so that an
/// office doesn't download at once.
const SPREAD_SECS: u64 = 300;
/// How long an urgent update of Aspen waits for agents that a restart would
/// interrupt.
pub const URGENT_WAIT_SECS: f64 = 600.0;
/// An update that was rolled back, and a runtime's updater, run again for
/// the same notice no sooner than this.
const AGAIN_SECS: u64 = 86400;
/// An update that failed before it changed anything, for example because the
/// version doesn't exist, is looked at again this often.
const FAILED_AGAIN_SECS: u64 = 6 * 3600;
/// How often one notice may install a version that was rolled back.
const MOST_TRIES: u32 = 3;
/// How often to look for idle agents that still run an older version.
const IDLE_EVERY: u64 = 300;

/// One organization's notice, with how its owner's terms let it act.
#[derive(Debug, Clone)]
pub struct Ask {
    pub org: String,
    pub org_name: String,
    pub managed: bool,
    pub notice: FleetNotice,
}

/// Keep a newer notice that `org`'s controller or its relay sent.
pub fn take_in(inner: &Arc<NodeInner>, org: &str, doc: &Signed) {
    let (Some(mesh), Some(dir)) = (inner.mesh(), inner.data_dir.as_deref()) else {
        return;
    };
    let Some(cfg) = mesh
        .configs()
        .into_iter()
        .find(|c| c.mesh == org && c.controller.is_some())
    else {
        return;
    };
    match crate::terms::take_fleet(dir, org, &cfg.root_public, &cfg.issuers, doc) {
        Ok(false) => {}
        Ok(true) => {
            let serial = doc.peek::<FleetNotice>().map(|n| n.serial);
            tracing::info!(mesh = %org, serial, "took a newer fleet notice of the organization");
            let _ = inner.store.record_event(
                crate::servicing::NODE_AGENT,
                "fleet_notice",
                json!({ "mesh": org, "serial": serial }),
            );
            // An owner whose own policy is `auto` follows it with the
            // newest release, so look for that now. Nobody else asks
            // GitHub here: a whole office gets a notice at once.
            let policy = crate::settings::load(dir).update;
            let behind = asks(inner).iter().any(|a| {
                a.org == org && !a.managed && a.notice.behind("aspen", &inner.servicing.current)
            });
            if policy.checks() && policy.auto() && behind {
                inner.servicing.check_now.notify_one();
            }
        }
        Err(e) => {
            tracing::warn!(mesh = %org, error = %format!("{e:#}"), "ignoring the organization's fleet notice: it doesn't verify")
        }
    }
}

/// The notices this machine holds from organizations it is still in.
pub fn asks(inner: &NodeInner) -> Vec<Ask> {
    let (Some(mesh), Some(dir)) = (inner.mesh(), inner.data_dir.as_deref()) else {
        return Vec::new();
    };
    mesh.configs()
        .into_iter()
        .filter_map(|c| {
            let ctl = c.controller.filter(|x| x.stopped.is_none())?;
            let notice = crate::terms::fleet(dir, &c.mesh, &c.root_public)?;
            let terms = crate::terms::state(dir, &c.mesh, &c.root_public).in_effect();
            Some(Ask {
                org_name: if ctl.name.is_empty() {
                    c.mesh.clone()
                } else {
                    ctl.name
                },
                managed: terms.is_some_and(|t| t.value("updates") == Some("managed")),
                org: c.mesh,
                notice,
            })
        })
        .collect()
}

/// What the organizations that manage this machine want of one program.
#[derive(Debug, Clone, PartialEq)]
struct Order {
    version: String,
    urgent: bool,
    by: Option<u64>,
    /// The notices behind it. A notice with a higher serial makes another.
    key: String,
    org_name: String,
    note: String,
}

/// The order for `what`, when the installed version is behind. Every notice
/// gives a lowest version, so the highest one meets them all.
fn order(asks: &[Ask], what: &str, installed: &str) -> Option<Order> {
    let mut on: Vec<&Ask> = asks
        .iter()
        .filter(|a| a.managed && a.notice.behind(what, installed))
        .collect();
    let named = |a: &Ask| match what {
        "aspen" => a.notice.aspen.clone(),
        r => a.notice.runtimes.get(r).cloned(),
    };
    on.sort_by_key(|a| std::cmp::Reverse(named(a).as_deref().and_then(fleet::version)));
    let top = on.first()?;
    let mut key: Vec<String> = on
        .iter()
        .map(|a| format!("{}:{}", a.org, a.notice.serial))
        .collect();
    key.sort();
    Some(Order {
        version: named(top)?,
        urgent: on.iter().any(|a| a.notice.urgent),
        by: on.iter().filter_map(|a| a.notice.by).min(),
        key: key.join(" "),
        org_name: fleet::plain(&top.org_name),
        note: fleet::plain(&top.notice.note),
    })
}

/// Whether an order may start now.
#[derive(Debug, Clone, Copy, PartialEq)]
enum When {
    Wait,
    /// At a quiet moment.
    Quiet,
    /// Without waiting long for one.
    Urgent,
}

fn timing(o: &Order, urgent_from: u64, in_window: bool, now: u64) -> When {
    if o.urgent {
        if now >= urgent_from {
            When::Urgent
        } else {
            When::Wait
        }
    } else if in_window || o.by.is_some_and(|by| now >= by) {
        When::Quiet
    } else {
        When::Wait
    }
}

/// When an urgent order starts on this machine: picked once for each.
fn urgent_from(what: &str, key: &str, now: u64) -> u64 {
    static T: OnceLock<Mutex<HashMap<String, u64>>> = OnceLock::new();
    let spread = std::env::var("ASPEN_FLEET_SPREAD")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(SPREAD_SECS);
    let mut t = T.get_or_init(Default::default).lock().unwrap();
    *t.entry(format!("{what} {key}")).or_insert_with(|| {
        let r = u64::from_le_bytes(aspen_wire::random::<8>());
        now + r % (spread + 1)
    })
}

/// The last time an order was carried out here.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Tried {
    version: String,
    key: String,
    count: u32,
    at: u64,
    pub org_name: String,
    pub note: String,
}

fn tries(dir: &Path) -> HashMap<String, Tried> {
    std::fs::read_to_string(dir.join(TRIES_FILE))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

/// What an organization last asked for `what`, for the words about how it
/// ended.
pub fn last_try(inner: &NodeInner, what: &str) -> Option<Tried> {
    tries(inner.data_dir.as_deref()?).remove(what)
}

fn note_try(dir: &Path, what: &str, o: &Order, now: u64) {
    let mut m = tries(dir);
    let count = match m.get(what) {
        Some(t) if t.version == o.version && t.key == o.key => t.count + 1,
        _ => 1,
    };
    m.insert(
        what.to_owned(),
        Tried {
            version: o.version.clone(),
            key: o.key.clone(),
            count,
            at: now,
            org_name: o.org_name.clone(),
            note: o.note.clone(),
        },
    );
    let text = serde_json::to_string_pretty(&m).unwrap_or_default();
    if let Err(e) = aspen_core::wholefile::write(&dir.join(TRIES_FILE), text) {
        tracing::warn!(error = %e, "couldn't keep when the organization's update ran");
    }
}

/// How an earlier try of the same order ended.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Before {
    /// It changed nothing.
    Failed,
    RolledBack,
    /// A runtime's updater ran.
    Runtime,
}

fn may_try(tried: Option<&Tried>, o: &Order, before: Before, now: u64) -> bool {
    let Some(t) = tried.filter(|t| t.version == o.version && t.key == o.key) else {
        return true;
    };
    let since = now.saturating_sub(t.at);
    match before {
        Before::Failed => since >= FAILED_AGAIN_SECS,
        Before::RolledBack => t.count < MOST_TRIES && since >= AGAIN_SECS,
        Before::Runtime => since >= AGAIN_SECS,
    }
}

fn ended(t: Option<&Tried>, last: Option<&Outcome>) -> Before {
    let rolled = t
        .zip(last)
        .is_some_and(|(t, l)| l.rolled_back && l.to == t.version && l.finished_at >= t.at as f64);
    if rolled {
        Before::RolledBack
    } else {
        Before::Failed
    }
}

/// The updater was started for an organization.
pub fn launched(inner: &NodeInner) {
    let Some(dir) = inner.data_dir.as_deref() else {
        return;
    };
    if let Some(o) = order(&asks(inner), "aspen", &inner.servicing.current) {
        note_try(dir, "aspen", &o, now_secs());
    }
}

fn in_window(dir: &Path) -> bool {
    crate::settings::load(dir).update.in_window_now()
}

/// Start what the organizations that manage this machine want, when it's
/// time. Called on the drain tick (10 s), before it looks at the state.
pub async fn tick(inner: &Arc<NodeInner>) {
    let Some(dir) = inner.data_dir.clone() else {
        return;
    };
    let asks = asks(inner);
    let ours = matches!(inner.servicing.state(), NodeState::Draining { by, .. } if by == ORG);
    if !ours && (!asks.iter().any(|a| a.managed) || crate::fleet::from_image(inner)) {
        return;
    }
    // A runtime first: an update of Aspen waits for it.
    runtimes(inner, &dir, &asks).await;
    aspen(inner, &dir, &asks);
}

fn aspen(inner: &Arc<NodeInner>, dir: &Path, asks: &[Ask]) {
    let s = &inner.servicing;
    let now = now_secs();
    let go = order(asks, "aspen", &s.current).and_then(|o| {
        let when = timing(&o, urgent_from("aspen", &o.key, now), in_window(dir), now);
        let tried = tries(dir).remove("aspen");
        let before = ended(tried.as_ref(), s.last_outcome.lock().unwrap().as_ref());
        let ok = when != When::Wait && s.exe.is_some() && may_try(tried.as_ref(), &o, before, now);
        ok.then_some((
            o,
            if when == When::Urgent {
                "urgent"
            } else {
                "quiet"
            },
        ))
    });
    match (s.state(), go) {
        (NodeState::Draining { by, .. }, None) if by == ORG => {
            // The notice was withdrawn, the terms ended, or the window
            // closed.
            let _ = crate::servicing::cancel(inner, ORG);
        }
        (NodeState::Ready, Some((o, when))) => {
            crate::servicing::drain_to(inner, &o.version, when, ORG);
        }
        (
            NodeState::Draining {
                by, when, target, ..
            },
            Some((o, to)),
        ) => {
            let changed = by == ORG && (target != o.version || when != to);
            // An owner's quiet update could wait for days.
            let sooner = by != ORG && to == "urgent" && when == "quiet";
            if changed || sooner {
                crate::servicing::drain_to(inner, &o.version, to, ORG);
            }
        }
        _ => {}
    }
}

async fn runtimes(inner: &Arc<NodeInner>, dir: &Path, asks: &[Ask]) {
    let now = now_secs();
    for r in crate::runtimes::mine(inner) {
        // Neither goes with an update of Aspen that is on its way.
        if !matches!(inner.servicing.state(), NodeState::Ready) {
            return;
        }
        let what = r.harness.as_str();
        let running = r
            .run
            .as_ref()
            .is_some_and(|x| x.state == crate::runtimes::RunState::Running);
        let (Some(installed), true, false) = (r.version.as_deref(), r.installed, running) else {
            continue;
        };
        let at = |o: &Order| timing(o, urgent_from(what, &o.key, now), in_window(dir), now);
        if let Some(o) = order(asks, what, installed) {
            let tried = tries(dir).remove(what);
            if at(&o) == When::Wait || !may_try(tried.as_ref(), &o, Before::Runtime, now) {
                continue;
            }
            note_try(dir, what, &o, now);
            if let Err(e) = crate::runtimes::update(inner, what, ORG).await {
                tracing::warn!(runtime = %what, error = %format!("{e:#}"), "couldn't start the update that the organization asks for");
            }
            continue;
        }
        // Installed: agents that still run an older one start again as they
        // become idle.
        let older = r
            .running
            .iter()
            .filter_map(|x| order(asks, what, x.version.as_deref()?))
            .any(|o| at(&o) != When::Wait);
        if older && idle_due(what, now) {
            if let Err(e) = crate::runtimes::start_idle_again(inner, what).await {
                tracing::debug!(runtime = %what, error = %format!("{e:#}"), "couldn't start idle agents again");
            }
        }
    }
}

fn idle_due(what: &str, now: u64) -> bool {
    static T: OnceLock<Mutex<HashMap<String, u64>>> = OnceLock::new();
    let mut t = T.get_or_init(Default::default).lock().unwrap();
    let due = t.get(what).is_none_or(|at| now >= at + IDLE_EVERY);
    if due {
        t.insert(what.to_owned(), now);
    }
    due
}

/// What the console shows of one organization's notice: what is behind
/// here. Null when nothing is.
pub fn json_for(inner: &NodeInner, org: &str) -> Value {
    let asks = asks(inner);
    let Some(a) = asks.iter().find(|a| a.org == org) else {
        return Value::Null;
    };
    let mut items = Vec::new();
    let current = inner.servicing.current.as_str();
    if a.notice.behind("aspen", current) {
        let state = match inner.servicing.state() {
            NodeState::Draining { .. } => Some("waiting"),
            NodeState::Updating { .. } => Some("updating"),
            _ => None,
        };
        let last = inner.servicing.last_outcome.lock().unwrap().clone();
        let failed = last
            .filter(|o| !o.ok && crate::release::is_newer(&o.to, current))
            .map(|o| json!({ "to": o.to, "rolled_back": o.rolled_back, "error": o.error }));
        items.push(json!({
            "what": "aspen", "installed": current, "wants": a.notice.aspen,
            "state": state, "failed": failed,
        }));
    }
    for r in crate::runtimes::mine(inner) {
        let Some(v) = r.version.as_deref().filter(|_| r.installed) else {
            continue;
        };
        if a.notice.behind(&r.harness, v) {
            items.push(json!({
                "what": r.harness, "installed": v, "wants": a.notice.runtimes.get(&r.harness),
                "state": r.run.as_ref()
                    .filter(|x| x.state == crate::runtimes::RunState::Running)
                    .map(|_| "updating"),
            }));
        }
    }
    if items.is_empty() {
        return Value::Null;
    }
    json!({
        "serial": a.notice.serial,
        "managed": a.managed,
        "urgent": a.notice.urgent,
        "by": a.notice.by,
        "required": a.notice.required && a.notice.by.is_some(),
        "note": fleet::plain(&a.notice.note),
        "from_image": crate::fleet::from_image(inner),
        "items": items,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ask(org: &str, managed: bool, serial: u64, aspen: &str) -> Ask {
        Ask {
            org: org.into(),
            org_name: org.to_uppercase(),
            managed,
            notice: FleetNotice {
                v: 1,
                org: org.into(),
                serial,
                aspen: Some(aspen.into()),
                runtimes: [("claude".to_owned(), "2.1.357".to_owned())].into(),
                ..Default::default()
            },
        }
    }

    #[test]
    fn the_highest_version_of_those_who_manage_it_wins() {
        let mut a = [
            ask("contoso", true, 7, "0.78.1"),
            ask("fabrikam", true, 2, "0.80.0"),
            ask("other", false, 9, "0.90.0"),
        ];
        a[0].notice.by = Some(50);
        a[0].notice.urgent = true;
        a[1].notice.by = Some(90);
        let o = order(&a, "aspen", "0.77.0").unwrap();
        assert_eq!(
            (o.version.as_str(), o.org_name.as_str()),
            ("0.80.0", "FABRIKAM")
        );
        assert_eq!((o.by, o.urgent), (Some(50), true));
        assert_eq!(o.key, "contoso:7 fabrikam:2");
        // One that is already met says nothing, also about the hurry.
        let o = order(&a, "aspen", "0.79.0").unwrap();
        assert_eq!((o.key.as_str(), o.urgent), ("fabrikam:2", false));
        // Never back, and never under `ask`.
        assert_eq!(order(&a, "aspen", "0.80.0"), None);
        assert_eq!(order(&a, "aspen", "0.99.0"), None);
        assert_eq!(order(&a[2..], "aspen", "0.77.0"), None);
        assert_eq!(order(&a, "claude", "2.1.356").unwrap().version, "2.1.357");
        assert_eq!(order(&a, "codex", "0.1.0"), None);
    }

    #[test]
    fn a_calm_one_waits_for_the_window_until_its_date() {
        let a = [ask("contoso", true, 7, "0.78.1")];
        let mut o = order(&a, "aspen", "0.77.0").unwrap();
        assert_eq!(timing(&o, 0, false, 100), When::Wait);
        assert_eq!(timing(&o, 0, true, 100), When::Quiet);
        o.by = Some(100);
        assert_eq!(timing(&o, 0, false, 99), When::Wait);
        assert_eq!(timing(&o, 0, false, 100), When::Quiet);
        o.urgent = true;
        assert_eq!(timing(&o, 120, true, 119), When::Wait);
        assert_eq!(timing(&o, 120, false, 120), When::Urgent);
        let from = urgent_from("aspen", "a test:1", 1000);
        assert!((1000..=1000 + SPREAD_SECS).contains(&from));
        assert_eq!(urgent_from("aspen", "a test:1", 5000), from);
    }

    #[test]
    fn a_failed_update_isnt_tried_without_end() {
        let d = tempfile::tempdir().unwrap();
        let mut a = [ask("contoso", true, 7, "0.78.1")];
        let o = order(&a, "aspen", "0.77.0").unwrap();
        let tried = || tries(d.path()).remove("aspen");
        let may = |o: &Order, b, now| may_try(tried().as_ref(), o, b, now);
        assert!(may(&o, Before::Failed, 0));
        for n in 1..=MOST_TRIES {
            let at = u64::from(n) * AGAIN_SECS;
            note_try(d.path(), "aspen", &o, at);
            assert_eq!(tried().unwrap().count, n);
            assert!(!may(&o, Before::RolledBack, at + AGAIN_SECS - 1));
            assert_eq!(may(&o, Before::RolledBack, at + AGAIN_SECS), n < MOST_TRIES);
            assert!(!may(&o, Before::Failed, at + 60));
            assert!(may(&o, Before::Failed, at + FAILED_AGAIN_SECS));
            assert!(!may(&o, Before::Runtime, at + FAILED_AGAIN_SECS));
        }
        // The next notice starts over.
        a[0].notice.serial = 8;
        let next = order(&a, "aspen", "0.77.0").unwrap();
        assert!(may(&next, Before::RolledBack, 0));
        note_try(d.path(), "aspen", &next, 5);
        assert_eq!(tried().unwrap().count, 1);
    }
}
