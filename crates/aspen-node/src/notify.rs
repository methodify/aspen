//! Notices (docs/NOTIFICATIONS.md): moments the operator may want told
//! about — a turn ending, a question, a permission prompt, a background
//! activity settling, an exit, mail for the operator. Raised by the
//! session pump and the bus, kept in the store for the console to poll,
//! and optionally pushed out through a webhook or a command.

use std::sync::Arc;

use serde_json::{json, Value};

use crate::node::NodeInner;
use crate::store::Notice;

/// Raise a notice: store it, then fire the outbound hook if this kind is
/// configured to. Never blocks the caller on the hook.
pub fn raise(
    inner: &Arc<NodeInner>,
    agent: &str,
    kind: &str,
    title: &str,
    body: Option<&str>,
    link: Option<&str>,
) {
    raise_for(inner, None, agent, kind, title, body, link)
}

/// [`raise`] for one person (`person:<id>`), or for the node's owner with
/// `None` (Part 2 §5.6). A person's notice goes to their consoles only, so
/// it skips this node's own hooks.
pub fn raise_for(
    inner: &Arc<NodeInner>,
    person: Option<&str>,
    agent: &str,
    kind: &str,
    title: &str,
    body: Option<&str>,
    link: Option<&str>,
) {
    let notice = match inner
        .store
        .add_notice(agent, kind, title, body, link, person)
    {
        Ok(n) => n,
        Err(e) => {
            tracing::warn!(%e, "storing notice");
            // Devices and the other nodes still get it: the reason may be
            // the very thing it tells of.
            let ts = crate::store::now_epoch();
            Notice {
                id: (ts * 1000.0) as i64,
                ts,
                agent: agent.to_owned(),
                kind: kind.to_owned(),
                title: title.to_owned(),
                body: body.map(str::to_owned),
                link: link.map(str::to_owned),
                person: person.map(str::to_owned),
            }
        }
    };
    // Push devices and hooks belong to the node's owner: a person's notice
    // reaches them in their console's Needs you and notice list only.
    if person.is_some() {
        return;
    }
    let Some(data_dir) = inner.data_dir.clone() else {
        return;
    };
    // Web Push (push.rs): every device subscribed here that asked for this
    // kind — and every linked peer gets the notice too, for the devices
    // subscribed there (NOTIFICATIONS.md §6). Independent of the
    // webhook/command hook below.
    {
        let node = inner.mesh().map(|m| m.identity.node.clone());
        let n = notice_json(&notice, node.as_deref());
        crate::push::send_for_notice(inner, &n);
        if let Some(mesh) = inner.mesh() {
            let frame = serde_json::json!({ "t": "notice", "notice": n });
            for p in mesh.up_peers() {
                // It's for this node's owner, so it goes to their other
                // nodes and no one else's.
                if p.starts_with("console-") || !mesh.same_owner(&p) {
                    continue;
                }
                let _ = mesh.send_to(&p, &frame);
            }
        }
    }
    let settings = crate::settings::load(&data_dir).notify;
    if !settings.configured() || !settings.fires(kind) {
        return;
    }
    let node = inner.mesh().map(|m| m.identity.node.clone());
    let payload = notice_json(&notice, node.as_deref());
    tokio::spawn(async move {
        if let Some(url) = settings.webhook.as_deref().filter(|u| !u.trim().is_empty()) {
            let url = url.trim().to_owned();
            let body = payload.to_string();
            let r = tokio::task::spawn_blocking(move || {
                ureq::post(&url)
                    .timeout(std::time::Duration::from_secs(5))
                    .set("content-type", "application/json")
                    .send_string(&body)
                    .map(|_| ())
                    .map_err(|e| e.to_string())
            })
            .await;
            match r {
                Ok(Ok(())) => {}
                Ok(Err(e)) => tracing::warn!(%e, "notify webhook"),
                Err(e) => tracing::warn!(%e, "notify webhook task"),
            }
        }
        if let Some(cmd) = settings.command.as_deref().filter(|c| !c.trim().is_empty()) {
            let cmd = cmd.trim().to_owned();
            let body = payload.to_string();
            let r = tokio::task::spawn_blocking(move || run_command(&cmd, &body)).await;
            match r {
                Ok(Ok(())) => {}
                Ok(Err(e)) => tracing::warn!(%e, "notify command"),
                Err(e) => tracing::warn!(%e, "notify command task"),
            }
        }
    });
}

pub fn notice_json(n: &Notice, node: Option<&str>) -> Value {
    json!({
        "id": n.id,
        "ts": n.ts,
        "node": node,
        "agent": n.agent,
        "kind": n.kind,
        "title": n.title,
        "body": n.body,
        "link": n.link,
        "person": n.person,
    })
}

fn run_command(cmd: &str, stdin: &str) -> Result<(), String> {
    use std::io::Write;
    use std::process::Stdio;
    // quiet_command: a hook must not flash a console on Windows.
    let mut child = if cfg!(windows) {
        aspen_core::quiet_command("cmd")
            .args(["/C", cmd])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
    } else {
        aspen_core::quiet_command("sh")
            .args(["-c", cmd])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
    }
    .map_err(|e| e.to_string())?;
    if let Some(mut si) = child.stdin.take() {
        let _ = si.write_all(stdin.as_bytes());
    }
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        match child.try_wait() {
            Ok(Some(st)) => {
                if st.success() {
                    return Ok(());
                }
                let mut err = String::new();
                if let Some(mut se) = child.stderr.take() {
                    use std::io::Read;
                    let _ = se.read_to_string(&mut err);
                }
                return Err(format!("exit {st}: {}", err.trim()));
            }
            Ok(None) if std::time::Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            Ok(None) => {
                let _ = child.kill();
                return Err("timed out after 5s".into());
            }
            Err(e) => return Err(e.to_string()),
        }
    }
}
