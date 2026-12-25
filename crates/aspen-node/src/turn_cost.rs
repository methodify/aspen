//! What each turn cost, and what each session has used (docs/USAGE.md §1).
//!
//! The runtime reports a running total at each turn's end, so a turn's cost
//! is the total less the total before it. Within a process that is the
//! turn before. For a process's first turn it is where the process started
//! counting: the total the runtime saved in the transcript, for a session
//! that was resumed or forked, or zero. An agent this node takes back is
//! the same process, so its last turn still counts.
//!
//! Before v0.76 the first turn after each start had no total before it, and
//! was recorded at the session's whole lifetime cost (w-ada2).
//! [`repair`] works those rows out again, once.

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use aspen_core::Harness;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::node::NodeInner;
use crate::store::{AgentRow, FleetEvent};

/// A turn's cost: the total at its end, less the total before it. A total
/// that went down started again from zero.
pub fn cost_of(total: f64, before: Option<f64>) -> f64 {
    match before {
        // Totals are sums of fractions: a hair less is the same total.
        Some(b) if total >= b - 0.001 => (total - b).max(0.0),
        _ => total,
    }
}

/// Whether a `turn` row may hold a whole total as one turn's cost: recorded
/// before turns named their session, and not looked at yet.
fn suspect(d: &Value) -> bool {
    d.get("session").is_none()
        && d.get("cost_was").is_none()
        && d["cost_usd"].as_f64().is_some_and(|c| c > 0.0)
        && d["cost_usd"] == d["cost_delta"]
}

/// The turns to correct, from an agent's `turn` and start events in order:
/// each row's id and what the turn cost (`None`: nothing says).
/// `saved(session, at)` is the total the runtime had saved by then:
/// `None` when the session can't be read, `Some(None)` when it saved none.
fn corrections(
    events: &[FleetEvent],
    mut saved: impl FnMut(&str, f64) -> Option<Option<f64>>,
) -> Vec<(i64, Option<f64>)> {
    let mut out = Vec::new();
    let mut before: Option<f64> = None;
    let mut session: Option<String> = None;
    // The start since the last turn, when there was one.
    let mut started: Option<&str> = None;
    for e in events {
        let d = &e.detail;
        match e.kind.as_str() {
            "spawn" | "revive" | "branch" => {
                started = Some(e.kind.as_str());
                if let Some(s) = d["session"].as_str() {
                    session = Some(s.to_owned());
                }
            }
            "turn" => {
                let Some(total) = d["cost_usd"].as_f64() else {
                    continue;
                };
                if suspect(d) {
                    let began = e.ts - d["duration_ms"].as_f64().unwrap_or(0.0) / 1000.0;
                    let cost = match (started, before) {
                        // The same process, taken back.
                        (None, Some(b)) => Some(cost_of(total, Some(b))),
                        (Some("spawn"), _) => Some(total),
                        _ => match session.as_deref().and_then(|s| saved(s, began + 1.0)) {
                            Some(base) => Some(cost_of(total, base)),
                            // No transcript here: the turn before is the
                            // nearest total, unless it was higher.
                            None => before.filter(|b| total >= *b).map(|b| total - b),
                        },
                    };
                    out.push((e.id, cost));
                }
                before = Some(total);
                started = None;
            }
            _ => {}
        }
    }
    out
}

/// Correct the turns recorded with a whole total. Each keeps what it said
/// in `cost_was`, so none is looked at twice.
pub fn repair(inner: &Arc<NodeInner>) -> usize {
    let Ok(events) = inner.store.cost_events() else {
        return 0;
    };
    let rows = inner.store.agents().unwrap_or_default();
    let mut by_agent: BTreeMap<String, Vec<FleetEvent>> = BTreeMap::new();
    for e in events {
        by_agent.entry(e.agent.clone()).or_default().push(e);
    }
    let mut fixed = 0;
    for (agent, events) in by_agent {
        let mut read: HashMap<String, Option<Vec<(f64, f64)>>> = HashMap::new();
        let row = rows.iter().find(|r| r.name == agent);
        let found = corrections(&events, |sid, at| {
            let row = row?;
            let list = read.entry(sid.to_owned()).or_insert_with(|| {
                let all = inner.store_for(row.harness).saved_costs(&row.repo, sid)?;
                Some(
                    all.into_iter()
                        .map(|(t, c)| (aspen_core::time::parse_iso(&t).unwrap_or(0.0), c))
                        .collect(),
                )
            });
            let list = list.as_ref()?;
            Some(
                list.iter()
                    .take_while(|(t, _)| *t <= at)
                    .last()
                    .map(|(_, c)| *c),
            )
        });
        for (id, cost) in found {
            match inner.store.correct_turn_cost(id, cost) {
                Ok(()) => fixed += 1,
                Err(e) => tracing::warn!(agent, err = %e, "turn cost not corrected"),
            }
        }
    }
    fixed
}

/// The total an agent's process had counted when this node took it back:
/// its last turn, else where it started counting.
pub fn base_of_running(
    inner: &Arc<NodeInner>,
    row: &AgentRow,
    memo: &Value,
    spawned_at: f64,
) -> Option<f64> {
    if let Ok(Some(c)) = inner.store.last_turn_total(&row.name, spawned_at) {
        return Some(c);
    }
    match memo.get("cost_base") {
        Some(b) => b.as_f64(),
        // Started by a node before v0.76.
        None => {
            let sid = row.session_id.as_deref()?;
            inner.store_for(row.harness).saved_cost(&row.repo, sid)
        }
    }
}

// ----------------------------------------------------- what a session used

#[derive(Clone, Serialize, Deserialize)]
struct Kept {
    stamp: String,
    usage: Value,
}

#[derive(Default, Serialize, Deserialize)]
struct KeptUsage {
    /// By runtime and session.
    sessions: HashMap<String, Kept>,
    /// Each runtime's own state ([`aspen_core::SessionStore::usage_state`]).
    #[serde(default)]
    state: HashMap<String, Value>,
}

/// Usage by session, kept while its files stay as they are, and in
/// `usage-cache.json` so that a restart reads only what changed.
#[derive(Default)]
pub struct UsageCache {
    kept: Mutex<Option<KeptUsage>>,
    changed: std::sync::atomic::AtomicBool,
}

fn cache_file(inner: &NodeInner) -> Option<PathBuf> {
    Some(inner.data_dir.as_deref()?.join("usage-cache.json"))
}

fn key(h: Harness, sid: &str) -> String {
    format!("{}:{sid}", h.as_str())
}

/// A session's usage, read again only when its files changed.
pub fn usage(inner: &Arc<NodeInner>, row: &AgentRow, sid: &str) -> Value {
    let store = inner.store_for(row.harness);
    let Some(stamp) = store.usage_stamp(&row.repo, sid) else {
        return store.usage(&row.repo, sid);
    };
    let k = key(row.harness, sid);
    {
        let mut kept = inner.usage.kept.lock().unwrap();
        let kept = kept.get_or_insert_with(|| {
            let mut k: KeptUsage = cache_file(inner)
                .and_then(|p| std::fs::read(p).ok())
                .and_then(|b| serde_json::from_slice(&b).ok())
                .unwrap_or_default();
            for (h, a) in &inner.adapters {
                if let Some(v) = k.state.remove(h.as_str()) {
                    a.store().restore_usage_state(v);
                }
            }
            k
        });
        if let Some(c) = kept.sessions.get(&k).filter(|c| c.stamp == stamp) {
            return c.usage.clone();
        }
    }
    let usage = store.usage(&row.repo, sid);
    if !usage.is_null() {
        if let Some(kept) = inner.usage.kept.lock().unwrap().as_mut() {
            kept.sessions.insert(
                k,
                Kept {
                    stamp,
                    usage: usage.clone(),
                },
            );
        }
        inner
            .usage
            .changed
            .store(true, std::sync::atomic::Ordering::Relaxed);
    }
    usage
}

/// Read every agent's usage, and keep it on disk.
fn refresh(inner: &Arc<NodeInner>) {
    let rows = inner.store.agents().unwrap_or_default();
    let mut current = std::collections::HashSet::new();
    for row in &rows {
        if let Some(sid) = row.session_id.as_deref() {
            usage(inner, row, sid);
            current.insert(key(row.harness, sid));
        }
    }
    if !inner
        .usage
        .changed
        .swap(false, std::sync::atomic::Ordering::Relaxed)
    {
        return;
    }
    let state: HashMap<String, Value> = inner
        .adapters
        .iter()
        .filter_map(|(h, a)| Some((h.as_str().to_owned(), a.store().usage_state()?)))
        .collect();
    let bytes = inner.usage.kept.lock().unwrap().as_mut().and_then(|k| {
        k.sessions.retain(|k, _| current.contains(k));
        serde_json::to_vec(&json!({ "sessions": k.sessions, "state": state })).ok()
    });
    let (Some(path), Some(bytes)) = (cache_file(inner), bytes) else {
        return;
    };
    if let Err(e) = aspen_core::wholefile::write(&path, bytes) {
        tracing::warn!(err = %e, "usage not kept on disk");
    }
}

/// At start: correct old turns, then read what changed while the node was
/// stopped, before someone opens the Usage page. Every five minutes after
/// that, the same, so that the page and the next start have little to read.
pub fn spawn_loop(inner: Arc<NodeInner>) {
    tokio::spawn(async move {
        let i = inner.clone();
        match tokio::task::spawn_blocking(move || repair(&i)).await {
            Ok(0) => {}
            Ok(n) => tracing::info!(turns = n, "corrected the cost of turns after a restart"),
            Err(e) => tracing::warn!(err = %e, "turn costs not corrected"),
        }
        loop {
            let i = inner.clone();
            let _ = tokio::task::spawn_blocking(move || refresh(&i)).await;
            tokio::time::sleep(std::time::Duration::from_secs(300)).await;
        }
    });
}

/// `usage` with its lifetime cost brought up to date. The runtime saves its
/// total when it ends, so a running session's is behind, and a process that
/// was cut off never saved its own: the turns recorded here say more.
pub fn with_lifetime(mut usage: Value, recorded: Option<&crate::store::TurnCosts>) -> Value {
    let Some(r) = recorded.filter(|r| r.priced > 0) else {
        return usage;
    };
    let saved = usage["cost_usd"].as_f64().unwrap_or(0.0);
    usage["cost_usd"] = json!(saved.max(r.all).max(r.last_total.unwrap_or(0.0)));
    usage
}

/// Add what the agent's side copies used, which no transcript holds. Call it
/// after [`with_lifetime`], whose figures are the session's own.
pub fn with_side(mut usage: Value, side: &crate::store::SideCosts) -> Value {
    if side.asked == 0 {
        return usage;
    }
    let add = |t: &mut Value, [new, cached, out, calls]: [u64; 4]| {
        for (k, v) in [
            ("cache_create", new),
            ("cache_read", cached),
            ("output", out),
            ("calls", calls),
        ] {
            t[k] = json!(t[k].as_u64().unwrap_or(0) + v);
        }
    };
    for (model, n) in &side.tokens {
        add(&mut usage["total"], *n);
        // Only a model's own row, never one made up for an older record.
        if !model.is_empty() {
            let m = &mut usage["models"][model.as_str()];
            if m.is_null() {
                *m = json!({ "input": 0, "cost_usd": null });
            }
            add(m, *n);
        }
    }
    if side.priced > 0 {
        usage["cost_usd"] = json!(usage["cost_usd"].as_f64().unwrap_or(0.0) + side.cost);
    }
    usage["side"] = json!({ "asked": side.asked, "cost_usd": side.cost, "priced": side.priced });
    usage
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::BusStore;

    fn ev(id: i64, kind: &str, detail: Value) -> FleetEvent {
        FleetEvent {
            id,
            ts: id as f64 * 100.0,
            agent: "a".into(),
            kind: kind.into(),
            detail,
        }
    }
    /// A turn as nodes before v0.76 recorded a process's first.
    fn first(id: i64, total: f64) -> FleetEvent {
        ev(
            id,
            "turn",
            json!({ "cost_usd": total, "cost_delta": total, "duration_ms": 1000 }),
        )
    }
    fn costs(events: &[FleetEvent], saved: &[(f64, f64)]) -> Vec<(i64, Option<f64>)> {
        corrections(events, |_, at| {
            Some(
                saved
                    .iter()
                    .take_while(|(t, _)| *t <= at)
                    .last()
                    .map(|(_, c)| *c),
            )
        })
        .into_iter()
        .map(|(i, c)| (i, c.map(|c| (c * 100.0).round() / 100.0)))
        .collect()
    }

    #[test]
    fn a_turn_costs_what_the_total_rose_by() {
        assert_eq!(cost_of(5.0, None), 5.0);
        assert_eq!(cost_of(5.0, Some(3.0)), 2.0);
        assert_eq!(cost_of(3.0, Some(3.0 + 1e-9)), 0.0);
        // Started again from zero.
        assert_eq!(cost_of(0.5, Some(900.0)), 0.5);
    }

    #[test]
    fn old_turns_after_a_restart_are_worked_out_again() {
        let s = |id| ev(id, "revive", json!({ "session": "s" }));
        // Taken back: the same process, so the turn before counts.
        let back = [first(1, 10.0), ev(2, "reattach", json!({})), first(3, 12.0)];
        assert_eq!(costs(&back, &[(50.0, 4.0)])[1], (3, Some(2.0)));
        // Resumed: from the total saved by then, not a later one.
        let resumed = [first(1, 10.0), s(2), first(3, 12.0)];
        assert_eq!(
            costs(&resumed, &[(110.0, 11.0), (400.0, 99.0)])[1],
            (3, Some(1.0))
        );
        // Cut off before it saved: the total went back to the saved one.
        let cut = [first(1, 8856.0), s(2), first(3, 8343.0)];
        assert_eq!(costs(&cut, &[(50.0, 8340.0)])[1], (3, Some(3.0)));
        // A runtime that didn't count on: the total started from zero.
        let reset = [first(1, 9.0), s(2), first(3, 5.0)];
        assert_eq!(costs(&reset, &[(50.0, 936.0)])[1], (3, Some(5.0)));
        // A fork carries its parent's total; a new session has none.
        let fork = [ev(1, "branch", json!({ "session": "p" })), first(2, 165.0)];
        assert_eq!(costs(&fork, &[(50.0, 160.0)]), [(2, Some(5.0))]);
        let new = [
            first(1, 9.0),
            ev(2, "spawn", json!({ "session": "n" })),
            first(3, 12.0),
        ];
        assert_eq!(costs(&new, &[(50.0, 9.0)])[1], (3, Some(12.0)));
        // First resumed in Aspen, with a total from before.
        assert_eq!(
            costs(&[s(1), first(2, 162.0)], &[(50.0, 160.0)]),
            [(2, Some(2.0))]
        );
    }

    #[test]
    fn a_session_that_cant_be_read_is_never_charged_its_total() {
        let s = |id| ev(id, "revive", json!({ "session": "s" }));
        let events = [
            s(1),
            first(2, 100.0),
            s(3),
            first(4, 103.0),
            s(5),
            first(6, 90.0),
        ];
        assert_eq!(
            corrections(&events, |_, _| None),
            [(2, None), (4, Some(3.0)), (6, None)]
        );
    }

    #[test]
    fn side_copies_count_on_the_agent_that_was_asked() {
        let st = BusStore::open_in_memory().unwrap();
        // One from before v0.82, without a model or a cost.
        let old = json!({ "tokens_new": 100, "tokens_cached": 1000, "tokens_out": 10 });
        let new = json!({ "tokens_new": 5, "tokens_cached": 50, "tokens_out": 1, "rounds": 3, "model": "m2", "cost_usd": 1.5 });
        for d in [old, new] {
            st.record_event("a@r", "consulted", d).unwrap();
        }
        st.record_event("a@r", "turn", json!({ "cost_usd": 2.0, "cost_delta": 2.0 }))
            .unwrap();
        let c = &st.turn_costs(0.0, f64::MAX).unwrap()["a@r"];
        assert_eq!((c.window, c.window_turns, c.side_window.asked), (2.0, 1, 2));
        let none = st.turn_costs(0.0, 1.0).unwrap();
        assert_eq!(
            (none["a@r"].side_window.asked, none["a@r"].side.asked),
            (0, 2)
        );
        let u = json!({ "cost_usd": 2.0, "models": { "m1": { "calls": 1 } }, "total": { "calls": 1, "cache_read": 7 } });
        let u = with_side(with_lifetime(u, Some(c)), &c.side);
        assert_eq!(u["cost_usd"], 3.5);
        assert_eq!(
            (&u["total"]["cache_read"], &u["total"]["calls"]),
            (&json!(1057), &json!(5))
        );
        assert_eq!(u["models"]["m2"]["cache_read"], 50);
        assert!(u["models"].as_object().unwrap().len() == 2 && u["side"]["asked"] == 2);
    }

    #[test]
    fn a_range_never_costs_more_than_the_lifetime() {
        let st = BusStore::open_in_memory().unwrap();
        // A session cut off at 20 goes back to the 8 it had saved.
        let mut before = None;
        for (total, resumed) in [(5.0, None), (20.0, None), (9.0, Some(8.0))] {
            if resumed.is_some() {
                before = resumed;
            }
            st.record_event(
                "a",
                "turn",
                json!({ "session": "s", "cost_usd": total, "cost_delta": cost_of(total, before) }),
            )
            .unwrap();
            before = Some(total);
        }
        let c = st.turn_costs(0.0, f64::MAX).unwrap();
        let a = &c["a"];
        assert_eq!((a.window, a.window_turns), (21.0, 3));
        let u = with_lifetime(json!({ "cost_usd": 8.0 }), Some(a));
        assert_eq!(u["cost_usd"], 21.0);
        // A runtime that reports no cost still has none.
        let u = with_lifetime(json!({ "cost_usd": null }), None);
        assert!(u["cost_usd"].is_null());
    }

    #[test]
    fn a_corrected_turn_keeps_what_it_said() {
        let st = BusStore::open_in_memory().unwrap();
        st.record_event("a", "turn", json!({ "cost_usd": 7.0, "cost_delta": 7.0 }))
            .unwrap();
        let e = st.cost_events().unwrap().remove(0);
        assert!(suspect(&e.detail));
        st.correct_turn_cost(e.id, Some(2.0)).unwrap();
        let e = st.cost_events().unwrap().remove(0);
        assert_eq!(e.detail["cost_delta"], 2.0);
        assert_eq!(e.detail["cost_was"], 7.0);
        assert!(!suspect(&e.detail));
        assert_eq!(st.last_turn_total("a", 0.0).unwrap(), Some(7.0));
    }
}
