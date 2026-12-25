//! The rendezvous relay, embedded in every node at
//! `/api/federation/relay` — the same protocol as the standalone
//! `aspen-relay` (aspen-wire::relay), served by the daemon itself.
//!
//! Why: nodes that only dial out (a laptop's Windows and WSL sides, each on
//! a loopback listener) can both reach the root but not each other. The
//! root already talks to everyone; letting it route sealed frames between
//! them makes the mesh whole without a separate process. Any node can host
//! this — it needs only the mesh's root PUBLIC key to admit members, and
//! it reads nothing it routes. It is on whenever the node is in a mesh;
//! whether anyone uses it is a matter of what they set with
//! `aspen mesh relay`.

use std::collections::HashMap;
use std::sync::Arc;

use axum::extract::ws::{Message, WebSocket};
use tokio::sync::{mpsc, Mutex};

use aspen_wire::relay::{Challenge, Mailbox, Register, RelayFrame};

#[derive(Default)]
pub struct RelayHost {
    /// node name → its socket writer.
    nodes: Mutex<HashMap<String, mpsc::UnboundedSender<String>>>,
    /// Bus envelopes waiting for nodes that aren't here (bounded, TTL'd).
    mailbox: Mutex<Mailbox>,
}

impl RelayHost {
    pub async fn present(&self) -> Vec<String> {
        let mut v: Vec<String> = self.nodes.lock().await.keys().cloned().collect();
        v.sort();
        v
    }
    /// recipient → items waiting.
    pub async fn waiting(&self) -> HashMap<String, usize> {
        self.mailbox.lock().await.waiting()
    }
}

/// Serve one relay connection: challenge → register (verified against the
/// mesh's root) → welcome → route until it closes.
pub async fn serve(
    host: Arc<RelayHost>,
    meshes: Vec<(String, Vec<u8>, Vec<aspen_wire::identity::Signed>)>,
    host_node: String,
    mut socket: WebSocket,
) {
    // 1. Challenge.
    let nonce: [u8; 32] = aspen_wire::random();
    let challenge = serde_json::to_string(&Challenge {
        nonce: nonce.to_vec(),
    })
    .unwrap_or_default();
    if socket.send(Message::Text(challenge.into())).await.is_err() {
        return;
    }

    // 2. Register.
    let reg: Register = loop {
        match socket.recv().await {
            Some(Ok(Message::Text(t))) => match serde_json::from_str(&t) {
                Ok(r) => break r,
                Err(e) => {
                    reject(&mut socket, &format!("bad register: {e}")).await;
                    return;
                }
            },
            Some(Ok(_)) => continue,
            _ => return,
        }
    };
    // Admit a member of any mesh this node is in (MESHES.md), verified
    // against that mesh's root.
    let Some((mesh, root_pubkey, issuers)) =
        meshes.iter().find(|(m, _, _)| *m == reg.mesh).cloned()
    else {
        reject(
            &mut socket,
            &format!(
                "this relay serves mesh {}, not {}",
                meshes
                    .iter()
                    .map(|(m, _, _)| m.as_str())
                    .collect::<Vec<_>>()
                    .join("/"),
                reg.mesh
            ),
        )
        .await;
        return;
    };
    if let Err(reason) =
        aspen_wire::relay::verify_register(&mesh, &root_pubkey, &issuers, &reg, &nonce)
    {
        reject(&mut socket, &reason).await;
        return;
    }
    let name = reg.node.clone();
    tracing::info!(node = %name, "relay: node registered");

    // 3. Register the connection; announce presence.
    let (tx, mut rx) = mpsc::unbounded_channel::<String>();
    // Weak, so that a newer socket for this name ends this one: the list
    // holds the only sender, and `rx` closes when it's replaced. Otherwise
    // the older node would stay on a connection that carries nothing.
    let mine = tx.downgrade();
    let (existing, replaced): (Vec<String>, bool) = {
        let mut nodes = host.nodes.lock().await;
        let peers = nodes.keys().filter(|n| *n != &name).cloned().collect();
        let replaced = nodes.insert(name.clone(), tx).is_some();
        (peers, replaced)
    };
    if replaced {
        // The node restarted: peers linked over its old socket must hear
        // "offline" first, or they keep sending into a dead session.
        broadcast_presence(&host, &name, false).await;
    }
    let welcome = serde_json::to_string(&RelayFrame::Welcome {
        peers: existing,
        host: Some(host_node),
    })
    .unwrap_or_default();
    if socket.send(Message::Text(welcome.into())).await.is_err() {
        host.nodes.lock().await.remove(&name);
        return;
    }
    broadcast_presence(&host, &name, true).await;
    // Mail that waited for this node, oldest first.
    // Taken out first: the lock held through every socket send let one
    // slow node freeze the relay's mail for everyone.
    let waiting = host.mailbox.lock().await.drain(&name);
    for item in waiting {
        let frame = serde_json::to_string(&RelayFrame::Mail {
            from: item.from,
            id: item.id,
            data: item.data,
        })
        .unwrap_or_default();
        if socket.send(Message::Text(frame.into())).await.is_err() {
            break;
        }
    }

    // 4. Pump both directions.
    loop {
        tokio::select! {
            out = rx.recv() => match out {
                Some(frame) => {
                    if socket.send(Message::Text(frame.into())).await.is_err() { break; }
                }
                None => break,
            },
            inbound = socket.recv() => match inbound {
                Some(Ok(Message::Text(t))) if t.as_str() == "ping" => {
                    if socket.send(Message::Text("pong".into())).await.is_err() { break; }
                }
                Some(Ok(Message::Text(t))) => route(&host, &name, &t).await,
                Some(Ok(Message::Close(_))) | None => break,
                Some(Ok(_)) => {}
                Some(Err(_)) => break,
            },
        }
    }

    // 5. Teardown — only if the registration is still ours (a newer socket
    // for the same node name replaces us and must not be unregistered).
    let still_ours = {
        let mut nodes = host.nodes.lock().await;
        match nodes.get(&name) {
            Some(cur) if mine.upgrade().is_some_and(|m| cur.same_channel(&m)) => {
                nodes.remove(&name);
                true
            }
            _ => false,
        }
    };
    if still_ours {
        broadcast_presence(&host, &name, false).await;
    }
    tracing::info!(node = %name, "relay: node disconnected");
}

async fn route(host: &RelayHost, from: &str, text: &str) {
    let Ok(frame) = serde_json::from_str::<RelayFrame>(text) else {
        return;
    };
    match frame {
        RelayFrame::Route {
            to: Some(to), data, ..
        } => {
            let nodes = host.nodes.lock().await;
            if let Some(dest) = nodes.get(&to) {
                let fwd = serde_json::to_string(&RelayFrame::Route {
                    to: None,
                    from: Some(from.to_owned()),
                    data,
                })
                .unwrap_or_default();
                let _ = dest.send(fwd);
            } else if let Some(src) = nodes.get(from) {
                let note =
                    serde_json::to_string(&RelayFrame::Undeliverable { to }).unwrap_or_default();
                let _ = src.send(note);
            }
        }
        RelayFrame::Store { to, id, data } => {
            let nodes = host.nodes.lock().await;
            if let Some(dest) = nodes.get(&to) {
                // Present: hand it straight over.
                let m = serde_json::to_string(&RelayFrame::Mail {
                    from: from.to_owned(),
                    id,
                    data,
                })
                .unwrap_or_default();
                let _ = dest.send(m);
            } else if !host.mailbox.lock().await.store(&to, from, &id, data) {
                if let Some(src) = nodes.get(from) {
                    let note =
                        serde_json::to_string(&RelayFrame::MailboxFull { to }).unwrap_or_default();
                    let _ = src.send(note);
                }
            }
        }
        _ => {}
    }
}

async fn broadcast_presence(host: &RelayHost, node: &str, online: bool) {
    let msg = serde_json::to_string(&RelayFrame::Presence {
        node: node.to_owned(),
        online,
    })
    .unwrap_or_default();
    let nodes = host.nodes.lock().await;
    for (name, tx) in nodes.iter() {
        if name != node {
            let _ = tx.send(msg.clone());
        }
    }
}

async fn reject(socket: &mut WebSocket, reason: &str) {
    if let Ok(msg) = serde_json::to_string(&RelayFrame::Rejected {
        reason: reason.to_owned(),
        code: None,
    }) {
        let _ = socket.send(Message::Text(msg.into())).await;
    }
    tracing::warn!(reason, "relay: registration rejected");
}
