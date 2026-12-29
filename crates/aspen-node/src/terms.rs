//! What each organization asks of this machine, and what the machine's
//! owner accepted (w-2916). The formats and the words are in
//! `aspen_wire::fleet`; the design is in the aspen project's
//! `proposals/2026-12-O-fleet-formats.md`.
//!
//! An owner accepts in a shell on the machine, never in a console: an
//! organization's controller can serve the console, and could accept its own
//! terms there. The two documents are kept in two files, because the node
//! writes one and the shell the other: `terms/<org>.offered.json` and
//! `terms/<org>.accepted.json`.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{anyhow, bail, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use aspen_wire::fleet::{self, Accepted, FleetNotice, Terms};
use aspen_wire::identity::Signed;

use crate::mesh::now_secs;
use crate::node::NodeInner;

/// A document of terms that was verified when it was kept.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Kept {
    /// When it came, or when it was accepted.
    pub at: u64,
    /// The organization's root key then. Terms of an earlier organization
    /// with the same id say nothing about this one.
    #[serde(with = "aspen_wire::b64")]
    root: Vec<u8>,
    pub doc: Signed,
}

impl Kept {
    pub fn terms(&self) -> Option<Terms> {
        self.doc.peek()
    }
}

/// One organization's terms on this machine.
#[derive(Debug, Clone, Default)]
pub struct State {
    /// The newest document the organization offered.
    pub offered: Option<Kept>,
    pub accepted: Option<Kept>,
}

impl State {
    /// The accepted terms, which the node keeps to.
    pub fn in_effect(&self) -> Option<Terms> {
        self.accepted.as_ref()?.terms()
    }

    /// What a term of [`fleet::LIMITS`] says now: the newest signed terms
    /// count, accepted or not.
    pub fn limit(&self, name: &str) -> Option<String> {
        let newest = self.offered.as_ref().or(self.accepted.as_ref())?;
        newest.terms()?.value(name).map(str::to_owned)
    }

    /// The offered terms, when they wait for the owner: none are accepted,
    /// or ones that say something else.
    pub fn open(&self) -> Option<Terms> {
        let offered = self.offered.as_ref()?.terms()?;
        match self.in_effect() {
            Some(a) if a.same_as(&offered) => None,
            _ => Some(offered),
        }
    }
}

fn path(dir: &Path, org: &str, which: &str) -> PathBuf {
    dir.join("terms")
        .join(format!("{}.{which}.json", org.replace(['/', '\\'], "_")))
}

fn read(dir: &Path, org: &str, which: &str, root: &[u8]) -> Option<Kept> {
    let text = std::fs::read_to_string(path(dir, org, which)).ok()?;
    let k: Kept = match serde_json::from_str(&text) {
        Ok(k) => k,
        Err(e) => {
            tracing::warn!(mesh = %org, error = %e, "couldn't read the {which} terms");
            return None;
        }
    };
    let named = k.doc.peek::<Value>()?["org"] == org;
    (k.root == root && named).then_some(k)
}

fn write(dir: &Path, org: &str, which: &str, root: &[u8], doc: &Signed) -> Result<()> {
    let p = path(dir, org, which);
    std::fs::create_dir_all(dir.join("terms"))?;
    let k = Kept {
        at: now_secs(),
        root: root.to_owned(),
        doc: doc.clone(),
    };
    aspen_core::wholefile::write(&p, serde_json::to_string_pretty(&k)?)?;
    Ok(())
}

pub fn state(dir: &Path, org: &str, root: &[u8]) -> State {
    State {
        offered: read(dir, org, "offered", root),
        accepted: read(dir, org, "accepted", root),
    }
}

/// Keep `doc` when it verifies and is newer than the one held. Returns
/// whether it was.
pub fn take(dir: &Path, org: &str, root: &[u8], issuers: &[Signed], doc: &Signed) -> Result<bool> {
    let t = Terms::open(doc, org, root, issuers, now_secs())?;
    let _one = crate::mesh::files_lock();
    let held = read(dir, org, "offered", root).and_then(|k| k.terms());
    if held.is_some_and(|h| h.serial >= t.serial) {
        return Ok(false);
    }
    write(dir, org, "offered", root, doc)?;
    Ok(true)
}

/// Keep an organization's fleet notice, the same way.
pub fn take_fleet(
    dir: &Path,
    org: &str,
    root: &[u8],
    issuers: &[Signed],
    doc: &Signed,
) -> Result<bool> {
    let n = FleetNotice::open(doc, org, root, issuers, now_secs())?;
    let _one = crate::mesh::files_lock();
    if fleet(dir, org, root).is_some_and(|h| h.serial >= n.serial) {
        return Ok(false);
    }
    write(dir, org, "fleet", root, doc)?;
    Ok(true)
}

/// The newest fleet notice held of an organization.
pub fn fleet(dir: &Path, org: &str, root: &[u8]) -> Option<FleetNotice> {
    read(dir, org, "fleet", root)?.doc.peek()
}

/// Record that the owner accepted `doc`, which was verified before they
/// read it. Terms this release doesn't know can't be accepted.
pub fn accept(dir: &Path, org: &str, root: &[u8], doc: &Signed) -> Result<()> {
    let t: Terms = doc
        .peek()
        .ok_or_else(|| anyhow!("the terms can't be read"))?;
    let unknown = t.unknown();
    if !unknown.is_empty() {
        bail!("{}", update_first(&unknown));
    }
    write(dir, org, "accepted", root, doc)
}

/// What stands in the way of accepting terms this release doesn't know.
pub fn update_first(unknown: &[String]) -> String {
    format!(
        "Aspen {} doesn't know these terms: {}. Update Aspen on this machine, then accept them.",
        env!("CARGO_PKG_VERSION"),
        unknown.join(", ")
    )
}

/// The name of the organization whose mesh is `org`, when it doesn't let
/// this machine show code to other people's agents. None when it does, and
/// in a mesh with no terms.
pub fn code_reads_off(inner: &NodeInner, org: &str) -> Option<String> {
    let mesh = inner.mesh()?;
    let configs = mesh.configs();
    let cfg = configs.iter().find(|c| c.mesh == org)?;
    let says = state(inner.data_dir.as_deref()?, org, &cfg.root_public).limit("code_reads")?;
    (says != "allowed").then(|| crate::tls::org_name(cfg).unwrap_or_else(|| org.to_owned()))
}

/// Leaving an organization ends its terms and its fleet notice here.
pub fn forget(dir: &Path, org: &str) {
    for which in ["offered", "accepted", "fleet"] {
        let _ = std::fs::remove_file(path(dir, org, which));
    }
}

/// Whether a certificate is of an organization's own machine. Such a
/// machine has no person to ask, so it takes the terms in force.
pub fn is_own(kind: &str) -> bool {
    matches!(kind, "service" | "workspace")
}

/// Accept the offered terms on an organization's own machine.
pub fn accept_own(dir: &Path, org: &str, root: &[u8]) -> Result<()> {
    let s = state(dir, org, root);
    if s.open().is_some() {
        if let Some(k) = &s.offered {
            accept(dir, org, root, &k.doc)?;
        }
    }
    Ok(())
}

/// Take terms that `org`'s controller or its relay sent.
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
    let root = &cfg.root_public;
    match take(dir, org, root, &cfg.issuers, doc) {
        Ok(false) => {}
        Ok(true) => {
            if mesh.cert_for(org).is_some_and(|c| is_own(&c.kind())) {
                if let Err(e) = accept_own(dir, org, root) {
                    tracing::warn!(mesh = %org, error = %e, "couldn't take the organization's terms");
                }
            }
            let waits = state(dir, org, root).open().is_some();
            tracing::info!(mesh = %org, waits, "took newer terms of the organization");
            let _ = inner.store.record_event(
                crate::servicing::NODE_AGENT,
                "org_terms",
                json!({ "mesh": org, "waits": waits }),
            );
        }
        Err(e) => {
            tracing::warn!(mesh = %org, error = %format!("{e:#}"), "ignoring the organization's terms: they don't verify")
        }
    }
}

/// The words of the terms in `new` that say something else than `held`, or
/// of every term when none are accepted.
pub fn changes(held: Option<&Terms>, new: &Terms, org_name: &str) -> Vec<String> {
    fleet::TERMS
        .iter()
        .filter(|(k, _)| held.is_none_or(|h| h.value(k) != new.value(k)))
        .filter_map(|(k, _)| fleet::words(k, new.value(k)?, org_name))
        .collect()
}

/// The command that accepts an organization's terms.
pub fn command(org: &str) -> String {
    format!("aspen terms accept {org}")
}

/// What the console shows: what is accepted, and what waits. Null for an
/// organization that never offered any.
pub fn json_for(dir: &Path, org: &str, root: &[u8], org_name: &str) -> Value {
    let s = state(dir, org, root);
    if s.offered.is_none() && s.accepted.is_none() {
        return Value::Null;
    }
    let held = s.in_effect();
    json!({
        "accepted": s.accepted.as_ref().zip(held.as_ref()).map(|(k, t)| json!({
            "serial": t.serial,
            "at": k.at,
            "words": t.words(org_name),
        })),
        "open": s.open().map(|t| json!({
            "serial": t.serial,
            "words": changes(held.as_ref(), &t, org_name),
            "unknown": t.unknown(),
            "accept_by": t.accept_by,
            "required": t.required && t.accept_by.is_some(),
            "note": fleet::plain(&t.note),
            "command": command(org),
        })),
    })
}

/// What a report says about the terms: which were accepted, and whether
/// they ask for activity.
pub fn for_report(s: &State) -> (Option<Accepted>, bool) {
    let activity = s
        .in_effect()
        .is_some_and(|t| t.value("report") == Some("activity"));
    let accepted = s.accepted.as_ref().and_then(|k| Accepted::of(&k.doc));
    (accepted, activity)
}

#[cfg(test)]
mod tests {
    use super::*;
    use aspen_wire::identity::{Issuer, IssuerStatement, MeshRoot, NodeIdentity};

    struct Org {
        root: Vec<u8>,
        key: Issuer,
        issuers: Vec<Signed>,
    }

    fn org() -> Org {
        let root = MeshRoot::create("contoso");
        // Any new ed25519 key: a node's identity has one.
        let id = NodeIdentity::create("issuer");
        let secret: [u8; 32] = id.ed_secret.clone().try_into().unwrap();
        let st = IssuerStatement::ed25519(&id.ed_public, &["fleet"], 0, u64::MAX / 2).unwrap();
        let signed = root.vouch(&st).unwrap();
        let key = Issuer::new(&secret, &st.id, "contoso", &root.root_public)
            .unwrap()
            .with_statement(signed.clone());
        Org {
            root: root.root_public.clone(),
            key,
            issuers: vec![signed],
        }
    }

    fn doc(o: &Org, serial: u64, pairs: &[(&str, &str)]) -> Signed {
        o.key
            .sign_terms(&Terms {
                v: 1,
                org: "contoso".into(),
                serial,
                terms: pairs
                    .iter()
                    .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                    .collect(),
                ..Default::default()
            })
            .unwrap()
    }

    #[test]
    fn terms_wait_for_the_owner_only_when_they_change() {
        let (o, d) = (org(), tempfile::tempdir().unwrap());
        let d = d.path();
        let take = |s: &Signed| take(d, "contoso", &o.root, &o.issuers, s).unwrap();
        let now = || state(d, "contoso", &o.root);
        let first = doc(&o, 3, &[("updates", "ask")]);
        assert!(take(&first));
        assert!(!take(&first), "the same one again");
        assert_eq!(now().open().unwrap().serial, 3);
        assert!(now().in_effect().is_none());
        assert_eq!(for_report(&now()), (None, false));
        accept(d, "contoso", &o.root, &first).unwrap();
        assert!(now().open().is_none());
        // A limit applies at once, and asks for no new yes.
        assert_eq!(now().limit("code_reads").unwrap(), "allowed");
        let narrow = doc(&o, 4, &[("updates", "ask"), ("code_reads", "off")]);
        let d2 = tempfile::tempdir().unwrap();
        accept(d2.path(), "contoso", &o.root, &first).unwrap();
        super::take(d2.path(), "contoso", &o.root, &o.issuers, &narrow).unwrap();
        let s = state(d2.path(), "contoso", &o.root);
        assert_eq!(s.limit("code_reads").unwrap(), "off");
        assert!(s.open().is_none());
        // The same terms under a new serial need no new yes.
        assert!(take(&doc(&o, 4, &[("report", "versions")])));
        assert!(now().open().is_none());
        assert_eq!(for_report(&now()).0.unwrap().serial, 3);
        // Other ones do, and what was accepted holds until then.
        let more = doc(&o, 5, &[("updates", "managed"), ("report", "activity")]);
        assert!(take(&more));
        assert!(!take(&doc(&o, 4, &[])), "an older one");
        let open = now().open().unwrap();
        assert_eq!(now().in_effect().unwrap().value("updates"), Some("ask"));
        assert!(!for_report(&now()).1);
        assert_eq!(
            changes(now().in_effect().as_ref(), &open, "Contoso").len(),
            2
        );
        accept(d, "contoso", &o.root, &more).unwrap();
        assert!(for_report(&now()).1);
        // An organization of the same name with another root has none.
        assert!(state(d, "contoso", &org().root).accepted.is_none());
        forget(d, "contoso");
        assert!(now().offered.is_none() && now().accepted.is_none());
    }

    #[test]
    fn an_organizations_own_machine_takes_the_terms_in_force() {
        assert!(is_own("service") && is_own("workspace") && !is_own("node"));
        let (o, d) = (org(), tempfile::tempdir().unwrap());
        accept_own(d.path(), "contoso", &o.root).unwrap();
        for (serial, updates) in [(1, "ask"), (2, "managed")] {
            let s = doc(&o, serial, &[("updates", updates)]);
            take(d.path(), "contoso", &o.root, &o.issuers, &s).unwrap();
            accept_own(d.path(), "contoso", &o.root).unwrap();
            let now = state(d.path(), "contoso", &o.root);
            assert_eq!(now.in_effect().unwrap().value("updates"), Some(updates));
        }
    }

    #[test]
    fn terms_from_a_later_release_cant_be_accepted() {
        let (o, d) = (org(), tempfile::tempdir().unwrap());
        let s = doc(&o, 1, &[("hold", "yes")]);
        assert!(take(d.path(), "contoso", &o.root, &o.issuers, &s).unwrap());
        let e = accept(d.path(), "contoso", &o.root, &s).unwrap_err();
        assert!(e.to_string().contains("hold: yes"), "{e}");
        assert!(accept_own(d.path(), "contoso", &o.root).is_err());
        assert!(state(d.path(), "contoso", &o.root).open().is_some());
    }

    #[test]
    fn terms_signed_by_no_issuer_of_the_organization_are_refused() {
        let (o, other, d) = (org(), org(), tempfile::tempdir().unwrap());
        let s = doc(&other, 9, &[]);
        assert!(take(d.path(), "contoso", &o.root, &o.issuers, &s).is_err());
        assert!(state(d.path(), "contoso", &o.root).offered.is_none());
    }
}
