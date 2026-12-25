//! Before a node is restored: is its old machine still in the mesh?
//! (docs/BACKUP.md). Two nodes with one name and key take each other's
//! place, over and over.
//!
//! This asks as the node itself, with its keys from the backup:
//!
//! - **A peer** it can dial says whether it has a link to the node now
//!   (`Hello::here`). The answer is sealed to the node's own key.
//! - **A relay** keeps one connection for each name and drops the older. If
//!   ours is dropped, the old machine came back for its place. This needs
//!   nothing new of the relay. Mail that waits there comes to us and isn't
//!   lost: a sender hands it over again until it's acknowledged.

use std::time::Duration;

use anyhow::{anyhow, bail, Context, Result};
use aspen_wire::envelope::SealedEnvelope;
use aspen_wire::identity::{NodeCert, NodeIdentity};
use aspen_wire::relay::{Challenge, Register, RelayFrame};
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use tokio_tungstenite::tungstenite::Message;

use crate::mesh::MeshConfig;

const DIAL: Duration = Duration::from_secs(8);
const ANSWER: Duration = Duration::from_secs(8);
/// A node that lost its relay connection is back within this.
const RETURNS: Duration = Duration::from_secs(40);

#[derive(Debug, Clone, PartialEq)]
pub enum Seen {
    /// It's online, and who says so.
    Online(String),
    /// Someone who would know says it isn't.
    Gone,
    /// Nobody could be asked, and why.
    Unknown(Vec<String>),
}

fn cert_for<'a>(id: &'a NodeIdentity, mesh: &str) -> Option<&'a NodeCert> {
    id.cert.iter().chain(&id.certs).find(|c| c.mesh == mesh)
}

type Ask<'a> =
    std::pin::Pin<Box<dyn std::future::Future<Output = (String, Result<bool>)> + Send + 'a>>;

/// Ask the peers, then the relays, each group at once. The first one that
/// sees it settles it. Asking a relay takes the node's connection for a
/// moment, so that waits until no peer sees it.
pub async fn look(id: &NodeIdentity, meshes: &[MeshConfig]) -> Seen {
    let (mut peers, mut relays): (Vec<Ask>, Vec<Ask>) = Default::default();
    for m in meshes {
        let Some(cert) = cert_for(id, &m.mesh) else {
            continue;
        };
        for p in &m.peers {
            let Some(url) = p.url.clone().filter(|_| p.cert.node != id.node) else {
                continue;
            };
            peers.push(Box::pin(async move {
                (p.cert.node.clone(), ask_peer(id, cert, &p.cert, &url).await)
            }));
        }
        for url in m.relay_urls() {
            relays.push(Box::pin(async move {
                let r = ask_relay(id, cert, &url).await;
                (format!("the relay {url}"), r)
            }));
        }
    }
    let (mut gone, mut unknown) = (false, Vec::new());
    for group in [peers, relays] {
        let mut asks: futures_util::stream::FuturesUnordered<Ask> = group.into_iter().collect();
        while let Some((who, r)) = asks.next().await {
            match r {
                Ok(true) => return Seen::Online(who),
                Ok(false) => gone = true,
                Err(e) => unknown.push(format!("{who}: {e:#}")),
            }
        }
    }
    if gone {
        Seen::Gone
    } else {
        Seen::Unknown(unknown)
    }
}

type Ws =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

async fn dial(url: &str) -> Result<Ws> {
    Ok(
        tokio::time::timeout(DIAL, tokio_tungstenite::connect_async(url))
            .await
            .map_err(|_| anyhow!("no answer"))??
            .0,
    )
}

async fn text(ws: &mut Ws) -> Result<String> {
    tokio::time::timeout(ANSWER, async {
        loop {
            match ws.next().await {
                Some(Ok(Message::Text(t))) => return Ok(t.to_string()),
                Some(Ok(Message::Close(_))) | None => bail!("it closed the connection"),
                Some(Ok(_)) => {}
                Some(Err(e)) => return Err(e.into()),
            }
        }
    })
    .await
    .map_err(|_| anyhow!("no answer"))?
}

async fn ask_peer(id: &NodeIdentity, mine: &NodeCert, peer: &NodeCert, url: &str) -> Result<bool> {
    let mut ws = dial(url).await?;
    let nonce = aspen_wire::random::<32>();
    let hello = json!({
        "hello": mine,
        "nonce": aspen_wire::b64::encode(&nonce),
        "proto": crate::federation::PROTOCOL,
        "here": true,
    });
    ws.send(Message::text(hello.to_string())).await?;
    // Its hello, then the answer. Only the peer we have on file can seal it.
    text(&mut ws).await?;
    let env: SealedEnvelope = serde_json::from_str(&text(&mut ws).await?)?;
    let v: Value = serde_json::from_slice(&env.open(id, peer)?)?;
    if v["t"] != "here" || v["nonce"] != aspen_wire::b64::encode(&nonce) {
        // An older version goes on to link instead.
        bail!("its version of Aspen can't say");
    }
    v["up"].as_bool().context("its answer isn't one")
}

/// A connection to a relay with the node's name.
async fn register(id: &NodeIdentity, cert: &NodeCert, url: &str) -> Result<Ws> {
    let mut ws = dial(url).await?;
    let c: Challenge = serde_json::from_str(&text(&mut ws).await?)?;
    let reg = Register {
        mesh: cert.mesh.clone(),
        node: id.node.clone(),
        cert: cert.clone(),
        challenge_sig: id.sign_relay_challenge(&cert.mesh, &c.nonce)?,
    };
    ws.send(Message::text(serde_json::to_string(&reg)?)).await?;
    match serde_json::from_str(&text(&mut ws).await?)? {
        RelayFrame::Welcome { .. } => Ok(ws),
        RelayFrame::Rejected { reason, .. } => bail!("it refused: {reason}"),
        _ => bail!("it answered otherwise"),
    }
}

/// Whether a connection is dropped for a newer one within `wait`.
async fn dropped(ws: &mut Ws, wait: Duration) -> Result<bool> {
    let until = tokio::time::Instant::now() + wait;
    let mut ping = tokio::time::interval(Duration::from_secs(10));
    loop {
        tokio::select! {
            _ = tokio::time::sleep_until(until) => return Ok(false),
            _ = ping.tick() => {
                // A connection that's closing says so when it's read.
                let _ = ws.send(Message::text("ping")).await;
            }
            m = ws.next() => match m {
                Some(Ok(Message::Close(_)) | Err(_)) | None => return Ok(true),
                Some(Ok(Message::Text(t))) => {
                    if let Ok(RelayFrame::Rejected { code, reason }) = serde_json::from_str(&t) {
                        if code.as_deref() == Some("replaced") {
                            return Ok(true);
                        }
                        bail!("it dropped us: {reason}");
                    }
                }
                Some(Ok(_)) => {}
            }
        }
    }
}

/// Whether a relay drops us for another connection with our name.
async fn ask_relay(id: &NodeIdentity, cert: &NodeCert, url: &str) -> Result<bool> {
    // Aspen's own relays up to v0.84 kept the older connection open, and
    // there silence says nothing. So try it with two of ours first.
    let mut first = register(id, cert, url).await?;
    let mut second = register(id, cert, url).await?;
    if !dropped(&mut first, Duration::from_secs(4)).await? {
        bail!(
            "its version of Aspen can't say. If the old machine is on after all, \
             restart Aspen there: this relay may have lost it"
        );
    }
    let r = dropped(&mut second, RETURNS).await;
    let _ = second.close(None).await;
    r
}
