//! A question to an agent in a stopped workspace starts the workspace
//! (w-6204; docs/ASKING.md). The asking node leaves a note at the
//! organization's relay, which starts the workspace or says why it doesn't.
//! The question itself is asked over the link once the workspace is on, and
//! is never stored at the relay.

use std::time::{Duration, Instant};

use anyhow::{bail, Result};
use serde_json::json;

use crate::federation::MeshState;

/// How long a relay has to say whether it starts the workspace. One that
/// doesn't know the note never says.
const ANSWER: Duration = Duration::from_secs(15);
/// How long a workspace that is starting has to be linked.
const START: Duration = Duration::from_secs(180);

/// Return once `node` is linked. `what` says why it's asked, for a
/// refusal: "where @a runs". A stopped workspace is
/// started for it; any other machine that is off is refused at once.
pub async fn reach(mesh: &MeshState, node: &str, what: &str) -> Result<()> {
    within(mesh, node, what, ANSWER, START).await
}

async fn within(
    mesh: &MeshState,
    node: &str,
    what: &str,
    answer: Duration,
    start: Duration,
) -> Result<()> {
    if mesh.link_up(node) {
        return Ok(());
    }
    let relays = mesh.wake_relays(node);
    let asked = Instant::now();
    let mut left = false;
    for url in &relays {
        let note = json!({ "t": "wake" });
        let id = aspen_wire::relay::WAKE_ID;
        match crate::federation::mailbox_send_on(mesh, url, node, id, &note) {
            Ok(()) => left = true,
            Err(e) => {
                tracing::warn!(peer = %node, relay = %url, error = %format!("{e:#}"), "couldn't ask the relay to start a workspace")
            }
        }
    }
    if !left {
        bail!("{node}, {what}, is off or can't be reached. It has to be on to answer");
    }
    loop {
        if mesh.link_up(node) {
            tracing::info!(peer = %node, secs = asked.elapsed().as_secs(), "a workspace started for a question");
            return Ok(());
        }
        // An answer to another agent's question of a moment ago isn't this one's.
        let said = mesh
            .wakes
            .lock()
            .unwrap()
            .get(node)
            .filter(|(at, _)| *at >= asked)
            .map(|(_, s)| s.clone());
        match said.as_deref() {
            None if asked.elapsed() < answer => {}
            None => bail!(
                "{node}, {what}, is a workspace that's stopped, and its organization's relay didn't say \
                 whether it starts. It may be starting: ask again in a few minutes"
            ),
            Some("starting") if asked.elapsed() < start => {}
            Some("starting") => bail!(
                "{node}, {what}, is a workspace that was stopped. It was asked to start, and wasn't on \
                 after {} minutes. Ask again later",
                start.as_secs() / 60
            ),
            Some("off") => bail!(
                "{node}, {what}, is a workspace that's stopped, and its person doesn't let other \
                 people's machines start it. Ask again when it's on"
            ),
            Some("limit") => bail!(
                "{node}, {what}, is a workspace that's stopped, and other people's machines have \
                 started it as often as a day allows. Ask again later"
            ),
            Some(_) => bail!(
                "{node}, {what}, is a workspace that's stopped, and it couldn't be started. Ask again later"
            ),
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aspen_wire::identity::{Issuer, IssuerStatement, MeshRoot, NodeIdentity, Person};
    use aspen_wire::relay::RelayFrame;
    use std::sync::Arc;

    const RELAY: &str = "wss://grove.example/relay";

    /// Ana's node in an organization with Bo's workspace and Bo's laptop,
    /// both off, and what it writes to the organization's relay.
    fn off() -> (Arc<MeshState>, tokio::sync::mpsc::UnboundedReceiver<String>) {
        let root = MeshRoot::create("acme");
        let key = NodeIdentity::create("issuer");
        let now = crate::mesh::now_secs();
        let st = IssuerStatement::ed25519(&key.ed_public, &["cert"], now - 60, now + 9999).unwrap();
        let vouched = root.vouch(&st).unwrap();
        let iss = Issuer::new(&key.ed_secret, &st.id, "acme", &root.root_public)
            .unwrap()
            .with_statement(vouched.clone());
        let cert = |n: &NodeIdentity, kind: &str, p: &str| {
            let person = Person {
                id: p.into(),
                name: p.into(),
            };
            iss.certify_v2(&n.join_request(), kind, Some(person), None, 3600)
                .unwrap()
        };
        let mut me = NodeIdentity::create("mac");
        me.install_cert(cert(&me, "node", "ana")).unwrap();
        let mut cfg: crate::mesh::MeshConfig = serde_json::from_value(json!({
            "mesh": "acme", "root_public": aspen_wire::b64::encode(&root.root_public), "peers": [],
            "relay": RELAY, "controller": { "url": "https://grove.example", "api": "https://grove.example/api", "renew_every": 3600 },
        }))
        .unwrap();
        cfg.peers = [("ws-bo", "workspace"), ("pc", "node")]
            .iter()
            .map(|(n, kind)| crate::mesh::PeerConfig {
                cert: cert(&NodeIdentity::create(n), kind, "bo"),
                url: None,
            })
            .collect();
        cfg.issuers = vec![vouched];
        let m = Arc::new(MeshState::new(me, cfg));
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        m.relay_up
            .lock()
            .unwrap()
            .insert(RELAY.to_owned(), (0.0, tx));
        (m, rx)
    }

    async fn asked(m: &Arc<MeshState>, says: &[&str]) -> String {
        let (m2, says) = (
            m.clone(),
            says.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>(),
        );
        tokio::spawn(async move {
            for s in says {
                tokio::time::sleep(Duration::from_millis(50)).await;
                let mut w = m2.wakes.lock().unwrap();
                w.insert("ws-bo".into(), (Instant::now(), s));
            }
        });
        let (answer, start) = (Duration::from_millis(500), Duration::from_millis(900));
        match within(m, "ws-bo", "where @a@r runs", answer, start).await {
            Ok(()) => "reached".into(),
            Err(e) => e.to_string(),
        }
    }

    #[tokio::test]
    async fn a_stopped_workspace_gets_a_note_without_the_question() {
        let (m, mut rx) = off();
        assert!(asked(&m, &["off"]).await.contains("doesn't let other"));
        let f: RelayFrame = serde_json::from_str(&rx.recv().await.unwrap()).unwrap();
        let RelayFrame::Store { to, id, .. } = f else {
            panic!("{f:?}")
        };
        assert_eq!((to.as_str(), id.as_str()), ("ws-bo", "wake"));
        assert!(rx.try_recv().is_err(), "one note");
    }

    #[tokio::test]
    async fn each_answer_has_its_words() {
        let (m, _rx) = off();
        for (says, words) in [
            (&["limit"][..], "as often as a day allows"),
            (&["failed"], "couldn't be started"),
            (&["a later version's"], "couldn't be started"),
            (&["starting", "failed"], "couldn't be started"),
            (&["starting"], "wasn't on after"),
            // The last answer was to an earlier question.
            (&[], "didn't say whether it starts"),
        ] {
            let got = asked(&m, says).await;
            assert!(got.contains(words), "{says:?}: {got}");
        }
    }

    #[tokio::test]
    async fn a_laptop_that_is_off_is_refused_at_once() {
        let (m, mut rx) = off();
        let e = reach(&m, "pc", "where @a@r runs")
            .await
            .unwrap_err()
            .to_string();
        assert!(e.contains("has to be on"), "{e}");
        assert!(rx.try_recv().is_err());
        // And a workspace with no relay of its organization up.
        m.relay_up.lock().unwrap().clear();
        let e = reach(&m, "ws-bo", "where @a@r runs")
            .await
            .unwrap_err()
            .to_string();
        assert!(e.contains("has to be on"), "{e}");
    }
}
