//! What a machine tells its organization's controller about itself
//! (w-749b): the versions it runs and how its updates ended. The formats
//! are in the aspen project's `proposals/2026-12-O-fleet-formats.md`.
//!
//! The report holds nothing about the work: no names of people, agents, or
//! repos, no paths, and not what an update printed. How many agents run and
//! when the node started are in it only when the machine's owner accepted
//! terms that ask for them (`terms.rs`). The last report to each organization is kept as it was
//! sent (`fleet-reports.json`), and the console shows it.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};

use anyhow::{anyhow, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::grove;
use crate::mesh::now_secs;
use crate::node::NodeInner;
use crate::runtimes::{RunState, RuntimeStatus};
use crate::servicing::{NodeState, Outcome};

const FILE: &str = "fleet-reports.json";
/// A change that isn't an update's ending waits until this long after the
/// last report.
const CHANGE_EVERY: u64 = 3600;
/// A report goes out this often without any change, so a controller that
/// was restored catches up.
const ANYWAY_EVERY: u64 = 86400;
/// At start, how long to wait for the first reading of the runtimes.
const READING_FOR: f64 = 120.0;

/// A report as it was sent.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Sent {
    pub at: u64,
    pub report: Value,
}

fn load(dir: &Path) -> HashMap<String, Sent> {
    std::fs::read_to_string(dir.join(FILE))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

/// The last report this node sent to `org`.
pub fn last_sent(inner: &NodeInner, org: &str) -> Option<Sent> {
    load(inner.data_dir.as_deref()?).remove(org)
}

/// Whether this node runs from a container image, so an update made on it
/// is gone at its next start: a workspace, or an image that says so.
pub fn from_image(inner: &NodeInner) -> bool {
    crate::workspace::is_workspace(inner)
        || std::env::var("ASPEN_FROM_IMAGE").is_ok_and(|v| v == "1")
}

/// Who asked for an update, without a name.
fn asked_by(by: &str) -> &'static str {
    match by {
        "policy" => "policy",
        "organization" => "organization",
        _ => "person",
    }
}

fn aspen_json(version: &str, auto: bool, state: &NodeState, last: Option<&Outcome>) -> Value {
    let (state, target) = match state {
        NodeState::Draining { target, .. } => ("waiting", Some(target)),
        NodeState::Updating { target, .. } => ("updating", Some(target)),
        NodeState::Ready | NodeState::Evacuating { .. } => ("ready", None),
    };
    json!({
        "version": version,
        "policy": if auto { "auto" } else { "notify" },
        "state": state,
        "target": target,
        "last": last.map(|o| json!({
            "from": o.from,
            "to": o.to,
            "at": o.finished_at as u64,
            "ended": match (o.ok, o.rolled_back) {
                (true, _) => "updated",
                (false, true) => "rolled_back",
                (false, false) => "failed",
            },
            "asked_by": asked_by(&o.trigger),
        })),
    })
}

fn runtime_json(r: &RuntimeStatus, activity: bool) -> Value {
    if !r.installed {
        return json!({ "name": r.harness, "installed": false });
    }
    let last = r.run.as_ref().filter(|x| x.state != RunState::Running);
    let mut v = json!({
        "name": r.harness,
        "installed": true,
        "version": r.version,
        "older_running": r.running.iter().any(|x| x.version.is_none() || x.version != r.version),
        "updating": r.run.as_ref().is_some_and(|x| x.state == RunState::Running),
        "last": last.map(|x| json!({
            "from": x.from,
            "to": x.to,
            "at": x.finished_at.map(|t| t as u64),
            "ended": x.state,
            "asked_by": asked_by(&x.by),
        })),
    });
    if activity {
        v["running"] = json!(r.running);
    }
    v
}

/// The report as it would be sent now to an organization, by the terms
/// this machine's owner accepted for it.
pub fn report(inner: &NodeInner, terms: &crate::terms::State, notice: Option<u64>) -> Value {
    let (accepted, activity) = crate::terms::for_report(terms);
    let s = &inner.servicing;
    let auto = inner
        .data_dir
        .as_deref()
        .map(crate::settings::load)
        .unwrap_or_default()
        .update
        .auto();
    let last = s.last_outcome.lock().unwrap().clone();
    let mut v = json!({
        "v": 1,
        "os": s.inventory.os,
        "arch": s.inventory.arch,
        "from_image": from_image(inner),
        "aspen": aspen_json(&s.current, auto, &s.state(), last.as_ref()),
        "runtimes": crate::runtimes::mine(inner).iter().map(|r| runtime_json(r, activity)).collect::<Vec<_>>(),
        "terms": accepted,
        "fleet": notice,
    });
    if activity {
        v["started_at"] = json!(s.inventory.started_at as u64);
    }
    v
}

/// How the last update of Aspen and of each runtime ended. A change here is
/// reported at once, and so is a change of the accepted terms.
fn endings(report: &Value) -> Vec<&Value> {
    let runtimes = report["runtimes"].as_array().into_iter().flatten();
    std::iter::once(&report["aspen"]["last"])
        .chain(runtimes.map(|r| &r["last"]))
        .filter(|l| !l.is_null())
        .collect()
}

/// Whether to send `now_report`: `sent` is the last one, and `fresh` says
/// that none has gone since this node started.
fn due(sent: Option<&Sent>, fresh: bool, now_report: &Value, now: u64) -> bool {
    let Some(s) = sent.filter(|_| !fresh) else {
        return true;
    };
    let age = now.saturating_sub(s.at);
    age >= ANYWAY_EVERY
        || s.at > now
        || (s.report != *now_report
            && (age >= CHANGE_EVERY
                || s.report["terms"] != now_report["terms"]
                || endings(now_report)
                    .iter()
                    .any(|e| !endings(&s.report).contains(e))))
}

/// What this process knows of one organization's reports.
#[derive(Default)]
struct Track {
    sent_once: bool,
    not_before: u64,
}

fn tracks() -> &'static Mutex<HashMap<String, Track>> {
    static T: OnceLock<Mutex<HashMap<String, Track>>> = OnceLock::new();
    T.get_or_init(Default::default)
}

/// Report to `org` at the next tick, whatever was sent or refused before.
pub fn report_soon(org: &str) {
    tracks().lock().unwrap().remove(org);
}

/// How long to wait after a report that wasn't taken. A controller from
/// before reports has no such route.
fn wait_after(e: &anyhow::Error) -> u64 {
    match grove::refusal(e) {
        Some(r) if r.status == 404 || r.status == 405 => ANYWAY_EVERY,
        Some(r) => r.retry_after.unwrap_or(600).clamp(5, CHANGE_EVERY),
        None => 600,
    }
}

/// Report to each organization this node joined with `aspen login`, or that
/// hosts it, when a report is due. Called on the certificate tick (15 s).
pub async fn report_due(inner: &Arc<NodeInner>) {
    let (Some(mesh), Some(dir)) = (inner.mesh(), inner.data_dir.clone()) else {
        return;
    };
    let orgs: Vec<_> = mesh
        .configs()
        .into_iter()
        .filter_map(|c| {
            Some((
                c.controller.filter(|x| x.stopped.is_none())?,
                c.mesh,
                c.root_public,
            ))
        })
        .collect();
    if orgs.is_empty() {
        return;
    }
    let started = inner.servicing.inventory.started_at;
    if crate::runtimes::mine(inner).is_empty() && crate::store::now_epoch() - started < READING_FOR
    {
        return;
    }
    let now = now_secs();
    for (ctl, org, root) in orgs {
        let notice = crate::terms::fleet(&dir, &org, &root).map(|n| n.serial);
        let current = report(inner, &crate::terms::state(&dir, &org, &root), notice);
        let (fresh, wait) = {
            let mut t = tracks().lock().unwrap();
            let t = t.entry(org.clone()).or_default();
            (!t.sent_once, now < t.not_before)
        };
        if wait || !due(load(&dir).get(&org), fresh, &current, now) {
            continue;
        }
        let (mesh, api, org2, body) = (mesh.clone(), ctl.api.clone(), org.clone(), current.clone());
        let got = tokio::task::spawn_blocking(move || {
            grove::machine_report(&api, &mesh.identity, &org2, body)
        })
        .await
        .unwrap_or_else(|e| Err(anyhow!("report task failed: {e}")));
        match got {
            Ok(answer) => {
                tracks()
                    .lock()
                    .unwrap()
                    .entry(org.clone())
                    .or_default()
                    .sent_once = true;
                if let Err(e) = keep(&dir, &org, now, &current) {
                    tracing::warn!(error = %format!("{e:#}"), "couldn't keep the report that was sent");
                }
                tracing::debug!(mesh = %org, "reported this machine's versions to the organization's controller");
                if !answer.issuers.is_empty() {
                    crate::federation::take_issuers_in(inner, &org, &answer.issuers);
                }
                if let Some(t) = &answer.terms {
                    crate::terms::take_in(inner, &org, t);
                }
                if let Some(n) = &answer.fleet {
                    crate::fleet_notice::take_in(inner, &org, n);
                }
                crate::catalog::take_in(inner, &org, &answer.catalogs);
                if let Some(r) = &answer.required {
                    crate::required::take_in(inner, &org, r);
                }
            }
            Err(e) => {
                let wait = wait_after(&e);
                tracks()
                    .lock()
                    .unwrap()
                    .entry(org.clone())
                    .or_default()
                    .not_before = now + wait;
                if wait == ANYWAY_EVERY {
                    tracing::debug!(mesh = %org, "the organization's controller doesn't take reports");
                } else {
                    tracing::warn!(mesh = %org, error = %format!("{e:#}"), "couldn't report to the organization's controller");
                }
            }
        }
    }
}

/// Keep a report as sent, and drop those of organizations this node left.
fn keep(dir: &Path, org: &str, at: u64, report: &Value) -> Result<()> {
    let mut m = load(dir);
    let files = crate::mesh::MeshFiles::new(dir);
    let mut held: Vec<String> = files.load_mesh()?.into_iter().map(|c| c.mesh).collect();
    held.extend(files.load_extra_meshes()?.into_iter().map(|c| c.mesh));
    m.retain(|k, _| held.contains(k));
    m.insert(
        org.to_owned(),
        Sent {
            at,
            report: report.clone(),
        },
    );
    aspen_core::wholefile::write(&dir.join(FILE), serde_json::to_string_pretty(&m)?)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtimes::{Run, Running};

    fn status() -> RuntimeStatus {
        RuntimeStatus {
            harness: "claude".into(),
            installed: true,
            version: Some("2.1.356".into()),
            needs_restart: false,
            from_image: false,
            checked_at: 5.0,
            running: vec![Running {
                version: Some("2.1.356".into()),
                agents: 3,
            }],
            run: None,
            again: None,
        }
    }

    fn run() -> Run {
        Run {
            id: "r1".into(),
            harness: "claude".into(),
            state: RunState::Failed,
            from: Some("2.1.355".into()),
            to: Some("2.1.355".into()),
            output: vec!["EACCES /home/ana/secret-project".into()],
            started_at: 90.0,
            finished_at: Some(100.0),
            by: "ana".into(),
            seen: false,
        }
    }

    fn outcome() -> Outcome {
        Outcome {
            from: "0.77.0".into(),
            to: "0.78.0".into(),
            ok: false,
            rolled_back: true,
            error: Some("no answer at /home/ana/.aspen".into()),
            trigger: "peer:anas-laptop".into(),
            started_at: 1.0,
            finished_at: 2.0,
            recorded: true,
        }
    }

    #[test]
    fn a_report_holds_no_names_paths_or_counts() {
        let mut r = status();
        r.run = Some(run());
        r.running.push(Running {
            version: None,
            agents: 4,
        });
        let j = runtime_json(&r, false);
        assert_eq!(j["older_running"], true);
        assert_eq!(j["last"]["ended"], "failed");
        assert_eq!(j["last"]["asked_by"], "person");
        let state = NodeState::Draining {
            since: 1.0,
            by: "ana".into(),
            when: "quiet".into(),
            waiting_on: vec!["billing-bot busy".into()],
            overdue: false,
            target: "0.78.1".into(),
        };
        let a = aspen_json("0.77.0", false, &state, Some(&outcome()));
        assert_eq!(
            (&a["state"], &a["target"]),
            (&json!("waiting"), &json!("0.78.1"))
        );
        assert_eq!(a["last"]["ended"], "rolled_back");
        let text = format!("{j}{a}");
        for private in ["ana", "billing", "home", "agents", "secret"] {
            assert!(!text.contains(private), "{private} is in {text}");
        }
        // Only when the accepted terms ask for them.
        assert_eq!(runtime_json(&r, true)["running"][1]["agents"], 4);
        // Every agent on the installed version, and a runtime that isn't there.
        assert_eq!(runtime_json(&status(), false)["older_running"], false);
        r.installed = false;
        assert_eq!(
            runtime_json(&r, false),
            json!({ "name": "claude", "installed": false })
        );
    }

    #[test]
    fn a_report_goes_out_when_there_is_news() {
        let base = json!({ "aspen": { "version": "0.77.0", "last": null }, "runtimes": [] });
        let sent = Sent {
            at: 1_000_000,
            report: base.clone(),
        };
        let at = |after: u64| 1_000_000 + after;
        // The first since the node started goes at once.
        assert!(due(Some(&sent), true, &base, at(1)));
        assert!(due(None, false, &base, at(1)));
        assert!(!due(Some(&sent), false, &base, at(CHANGE_EVERY)));
        assert!(due(Some(&sent), false, &base, at(ANYWAY_EVERY)));
        // A change waits for the hour, an update's ending doesn't.
        let mut changed = base.clone();
        changed["aspen"]["state"] = json!("waiting");
        assert!(!due(Some(&sent), false, &changed, at(60)));
        assert!(due(Some(&sent), false, &changed, at(CHANGE_EVERY)));
        changed["aspen"]["last"] = json!({ "at": 7, "ended": "updated" });
        assert!(due(Some(&sent), false, &changed, at(60)));
        // So do terms that were accepted.
        let mut accepted = base.clone();
        accepted["terms"] = json!({ "serial": 3, "digest": "00" });
        assert!(due(Some(&sent), false, &accepted, at(60)));
        // The clock was set back.
        assert!(due(Some(&sent), false, &base, 5));
    }

    #[test]
    fn a_controller_without_reports_is_asked_once_a_day() {
        let refused = |status, retry_after| {
            anyhow::Error::from(grove::Refusal {
                status,
                code: "x".into(),
                message: String::new(),
                retry_after,
            })
        };
        assert_eq!(wait_after(&refused(404, None)), ANYWAY_EVERY);
        assert_eq!(wait_after(&refused(429, Some(9))), 9);
        assert_eq!(wait_after(&refused(500, None)), 600);
        assert_eq!(wait_after(&anyhow!("no network")), 600);
    }
}
