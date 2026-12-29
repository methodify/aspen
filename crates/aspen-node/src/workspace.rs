//! A node in an organization's workspace (aspen-grove SIGN_IN.md, "A
//! workspace, as built"; w-354a). The controller starts the container with
//! a one-time token in its environment; the node enrolls with it at start,
//! then reports about once a minute whether an agent is at work and when to
//! start the workspace again, so the controller can stop it when idle.

use std::sync::Arc;
use std::sync::Mutex;

use anyhow::{anyhow, bail, Context, Result};

use crate::grove::{self, Controller};
use crate::mesh::MeshFiles;
use crate::node::{NodeInner, TurnState};
use aspen_wire::identity::NodeIdentity;

/// What the controller puts in a workspace container's environment.
#[derive(Debug, Clone)]
pub struct Env {
    pub controller: String,
    pub org: String,
    pub node: String,
    pub token: String,
}

impl Env {
    /// The variables, when all four are set (`ASPEN_DATA` is the data
    /// folder, read where the folder is chosen).
    pub fn from_env() -> Option<Env> {
        let get = |k: &str| std::env::var(k).ok().filter(|v| !v.trim().is_empty());
        Some(Env {
            controller: get("ASPEN_CONTROLLER")?,
            org: get("ASPEN_ORG")?,
            node: get("ASPEN_NODE")?,
            token: get("ASPEN_ENROLL_TOKEN")?,
        })
    }
}

/// Enroll with the token when the node holds no current membership in the
/// workspace's organization: no keys yet, no certificate there, or one the
/// controller has stopped (`removed`: the workspace was deleted and made
/// again). A node that already belongs renews as any machine does, and the
/// token, new at every start, is left unused. Returns what was done.
pub fn enroll_if_needed(files: &MeshFiles, env: &Env) -> Result<Option<String>> {
    let member = membership(files, &env.org)?;
    if member.is_some_and(|ctl| ctl.stopped.is_none() && !is_out(files, &env.org, &ctl)) {
        return Ok(None);
    }
    enroll(files, env).map(Some)
}

/// Whether the controller says this machine is out of the organization. A
/// workspace is deleted while it's stopped, so its node never hears of it:
/// it asks at the next start, while the token still works. Any other
/// answer, or none, leaves the membership as it is.
fn is_out(files: &MeshFiles, org: &str, ctl: &Controller) -> bool {
    let Ok(Some(id)) = files.load_identity() else {
        return false;
    };
    match grove::roles(&ctl.api, &id, org) {
        Ok(_) => false,
        Err(e) => {
            let out = grove::refusal(&e).is_some_and(|r| grove::halts(&r.code));
            if !out {
                tracing::warn!(mesh = %org, error = %format!("{e:#}"), "couldn't ask the controller whether this workspace is still in the organization");
            }
            out
        }
    }
}

/// The organization's controller record when this node belongs to `org`.
fn membership(files: &MeshFiles, org: &str) -> Result<Option<Controller>> {
    let Some(id) = files.load_identity()? else {
        return Ok(None);
    };
    if id.cert.is_none() {
        return Ok(None);
    }
    let primary = files.load_mesh()?.into_iter();
    let extra = files.load_extra_meshes()?.into_iter();
    Ok(primary
        .chain(extra)
        .find(|m| m.mesh == org)
        .and_then(|m| m.controller))
}

fn enroll(files: &MeshFiles, env: &Env) -> Result<String> {
    let url = env.controller.trim_end_matches('/');
    let wk = grove::patiently(|| grove::well_known(url))?;
    if wk.org != env.org {
        bail!(
            "the controller at {url} is the organization {:?}, not {:?}",
            wk.org,
            env.org
        );
    }
    let id = match files.load_identity()? {
        Some(id) if id.node == env.node => id,
        Some(id) if id.cert.is_some() => bail!(
            "this node is already '{}', and a node has one name in every mesh; the workspace is '{}'",
            id.node,
            env.node
        ),
        _ => {
            let id = NodeIdentity::create(&env.node);
            files.save_identity(&id)?;
            id
        }
    };
    let bundle = grove::patiently(|| grove::workspace_enroll(&wk.api, &id, &wk.org, &env.token))
        .context("enrolling with the workspace's token")?;
    let cert = grove::check_bundle(&id.join_request(), &wk.org, &wk.root.public, &bundle)?;
    if cert.kind() != "workspace" {
        bail!(
            "the controller sent a {} certificate, not a workspace's; nothing was installed",
            cert.kind()
        );
    }
    let name = if wk.name.is_empty() {
        wk.org.clone()
    } else {
        wk.name.clone()
    };
    let ctl = Controller {
        url: url.to_owned(),
        api: wk.api.clone(),
        name,
        renew_every: bundle.renew_every,
        renewed_at: crate::mesh::now_secs(),
        needs_sign_in: None,
        stopped: None,
        stopped_code: None,
        terms_refused: None,
        behind_refused: None,
        dev: wk.dev,
    };
    grove::install(files, cert, &bundle, ctl)
}

/// The organization this node is a workspace of: a membership with a
/// controller whose certificate is of kind `workspace`.
fn workspace_mesh(inner: &NodeInner) -> Option<(String, Controller)> {
    let mesh = inner.mesh()?;
    mesh.configs().into_iter().find_map(|cfg| {
        let ctl = cfg.controller.clone().filter(|c| c.stopped.is_none())?;
        let kind = mesh.cert_for(&cfg.mesh)?.kind();
        (kind == "workspace").then_some((cfg.mesh, ctl))
    })
}

/// Whether this node is an organization's workspace.
pub fn is_workspace(inner: &NodeInner) -> bool {
    workspace_mesh(inner).is_some()
}

/// What a report says: what keeps the workspace busy, if anything (`turn`,
/// a model `sign_in` waiting for its person, `background` work that outlives
/// a turn, or a `consult`: an open copy that answers another person), and the soonest time to start the workspace again — a
/// paused agent set to continue at the reset, or deferred work coming due
/// for an agent that takes work.
pub fn state(inner: &Arc<NodeInner>) -> (Option<&'static str>, Option<f64>) {
    let now = crate::store::now_epoch();
    let sessions: Vec<_> = inner.sessions.lock().unwrap().values().cloned().collect();
    let running = |s: &crate::node::ManagedSession| {
        crate::node::works_behind(&s.activity_counts.lock().unwrap())
    };
    let busy = if sessions.iter().any(|s| s.turn_state() == TurnState::Busy) {
        Some("turn")
    } else if inner.signin.job().is_some_and(|j| j.state.open()) {
        // Ends by itself after 15 minutes.
        Some("sign_in")
    } else if sessions.iter().any(|s| running(s)) {
        Some("background")
    } else if crate::sidecopy::answers_others() {
        // Ends 15 minutes after the last question.
        Some("consult")
    } else {
        None
    };
    let mut wake: Option<f64> = None;
    let mut sooner = |t: f64| {
        if t > now && wake.is_none_or(|w| t < w) {
            wake = Some(t);
        }
    };
    for s in &sessions {
        let limit = s.summary.lock().unwrap().limit.clone();
        if let Some(l) = limit.filter(|l| l.continue_at_reset) {
            if let Some(t) = l.resets_at {
                sooner(t);
            }
        }
        for b in crate::projects::of_agent(inner, &s.name) {
            if !crate::take::on_for(&b, &s.name) {
                continue;
            }
            for w in crate::work::items(inner, &b.id) {
                let for_it = w.assignee.is_none() || w.is_for(&s.name, &inner.node_name());
                if for_it && w.status != "done" {
                    if let Some(t) = w.defer_until {
                        sooner(t);
                    }
                }
            }
        }
    }
    (busy, wake)
}

/// About once a minute; sooner when `busy` changes.
const REPORT_EVERY: u64 = 60;

struct Last {
    at: u64,
    busy: Option<&'static str>,
    wake: Option<f64>,
}

fn last() -> &'static Mutex<Option<Last>> {
    static L: std::sync::OnceLock<Mutex<Option<Last>>> = std::sync::OnceLock::new();
    L.get_or_init(Default::default)
}

/// Report to the controller when a report is due. Called on the daemon's
/// certificate tick (15 s); does nothing on a node that isn't a workspace.
pub async fn report_due(inner: &Arc<NodeInner>) {
    let Some((org, ctl)) = workspace_mesh(inner) else {
        return;
    };
    let (busy, wake) = state(inner);
    let now = crate::mesh::now_secs();
    let due = match &*last().lock().unwrap() {
        None => true,
        Some(l) => now >= l.at + REPORT_EVERY || l.busy != busy || l.wake != wake,
    };
    if !due {
        return;
    }
    let Some(mesh) = inner.mesh() else { return };
    let (api, org2) = (ctl.api.clone(), org.clone());
    let got = tokio::task::spawn_blocking(move || {
        grove::workspace_report(&api, &mesh.identity, &org2, busy, wake)
    })
    .await
    .unwrap_or_else(|e| Err(anyhow!("report task failed: {e}")));
    match got {
        Ok(idle) => {
            *last().lock().unwrap() = Some(Last {
                at: now,
                busy,
                wake,
            });
            tracing::debug!(?busy, wake_at = ?wake, stops_after_idle = ?idle, "reported to the workspace's controller");
        }
        Err(e) => {
            // Tried again on the next tick; a report missed for 5 minutes
            // after a start makes the controller stop the workspace.
            *last().lock().unwrap() = Some(Last {
                at: now.saturating_sub(REPORT_EVERY - 15),
                busy,
                wake,
            });
            tracing::warn!(mesh = %org, error = %format!("{e:#}"), "couldn't report to the workspace's controller");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Read, Write};

    /// A controller that gives one answer to one call. Returns its address
    /// and the path it was asked for.
    fn answers(status: &str, body: &str) -> (String, std::thread::JoinHandle<String>) {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let api = format!("http://{}", l.local_addr().unwrap());
        let reply = format!(
            "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len()
        );
        let t = std::thread::spawn(move || {
            let (s, _) = l.accept().unwrap();
            let mut r = BufReader::new(s);
            let (mut first, mut len) = (String::new(), 0);
            r.read_line(&mut first).unwrap();
            loop {
                let mut h = String::new();
                r.read_line(&mut h).unwrap();
                if h.trim().is_empty() {
                    break;
                }
                if let Some(n) = h.to_lowercase().strip_prefix("content-length:") {
                    len = n.trim().parse().unwrap();
                }
            }
            r.read_exact(&mut vec![0; len]).unwrap();
            r.get_mut().write_all(reply.as_bytes()).unwrap();
            first.split(' ').nth(1).unwrap().to_owned()
        });
        (api, t)
    }

    #[test]
    fn asks_whether_it_was_removed_while_it_was_stopped() {
        let dir = tempfile::tempdir().unwrap();
        let files = MeshFiles::new(dir.path());
        files
            .save_identity(&NodeIdentity::create("ws-ana"))
            .unwrap();
        let ctl = |api: &str| -> Controller {
            serde_json::from_value(
                serde_json::json!({ "url": api, "api": api, "renew_every": 60, "renewed_at": 1 }),
            )
            .unwrap()
        };
        let removed = r#"{"error":"removed","message":"gone"}"#;
        for (status, body, out) in [
            ("403 Forbidden", removed, true),
            ("200 OK", r#"{"roles":[]}"#, false),
            (
                "503 Service Unavailable",
                r#"{"error":"no_database"}"#,
                false,
            ),
        ] {
            let (api, asked) = answers(status, body);
            assert_eq!(is_out(&files, "contoso", &ctl(&api)), out, "{status}");
            assert_eq!(asked.join().unwrap(), "/roles");
        }
        // No controller there: the membership stands.
        assert!(!is_out(&files, "contoso", &ctl("http://127.0.0.1:1")));
    }
}
