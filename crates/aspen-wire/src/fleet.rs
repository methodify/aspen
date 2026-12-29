//! What an organization may say about the machines in it (w-228f): the
//! terms, which a machine's owner accepts, and the fleet notice, which
//! names the lowest versions the organization wants. Both are signed by an
//! issuer key whose statement lists the use `fleet`. A node verifies them
//! and decides by the terms its owner accepted.
//!
//! The words a person reads for a term are here, and not the controller's
//! to choose: they say what a node does.

use std::collections::BTreeMap;

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};

use crate::identity::{Signed, FLEET_CTX, TERMS_CTX};

/// The terms this release knows, each with its values. The first value is
/// what a term that isn't named means.
pub const TERMS: &[(&str, &[&str])] = &[
    ("updates", &["ask", "managed"]),
    ("report", &["versions", "activity"]),
    ("code_reads", &["allowed", "off"]),
];

/// Terms that only say what an organization doesn't allow, and that ask for
/// nothing from a machine's owner. They apply once they're signed, and a
/// change of one doesn't ask the owner to accept again.
pub const LIMITS: &[&str] = &["code_reads"];

/// The runtimes a notice may name.
pub const RUNTIMES: &[&str] = &["claude", "codex", "agy"];

/// The longest note that is shown, in characters.
pub const NOTE_CHARS: usize = 280;

/// An organization's terms, signed with the context [`TERMS_CTX`].
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Terms {
    pub v: u32,
    pub org: String,
    pub serial: u64,
    pub issued_at: u64,
    /// A name and a value for each term.
    pub terms: BTreeMap<String, String>,
    /// When the organization asks its machines to accept these by.
    #[serde(default)]
    pub accept_by: Option<u64>,
    /// After `accept_by`, the controller stops renewing a machine whose
    /// owner hasn't accepted.
    #[serde(default)]
    pub required: bool,
    #[serde(default)]
    pub note: String,
}

impl Terms {
    /// Verify terms for `org` against its pinned root and issuers.
    pub fn open(
        s: &Signed,
        org: &str,
        root_public: &[u8],
        issuers: &[Signed],
        now: u64,
    ) -> Result<Self> {
        let t: Self = s.open_with(TERMS_CTX, root_public, issuers, now)?;
        check(t.v, &t.org, org).context("the organization's terms")?;
        Ok(t)
    }

    /// The value of `name`: its first one when these terms don't name it.
    pub fn value<'a>(&'a self, name: &str) -> Option<&'a str> {
        self.terms
            .get(name)
            .map(String::as_str)
            .or_else(|| first(name))
    }

    /// Whether accepting one of the two is accepting the other: the same
    /// terms, whatever the serial, the dates, and the note.
    /// Nor a change of one of the [`LIMITS`].
    pub fn same_as(&self, other: &Self) -> bool {
        let asks = |t: &Self| {
            let mut m = full(&t.terms);
            m.retain(|k, _| !LIMITS.contains(&k.as_str()));
            m
        };
        asks(self) == asks(other)
    }

    /// Terms this release can't act on, so can't accept: `name: value`.
    pub fn unknown(&self) -> Vec<String> {
        self.terms
            .iter()
            .filter(|(k, v)| !known(k, v))
            .map(|(k, v)| format!("{}: {}", plain(k), plain(v)))
            .collect()
    }

    /// What a machine's owner accepts, in words, one entry for each term.
    pub fn words(&self, org_name: &str) -> Vec<String> {
        TERMS
            .iter()
            .filter_map(|(k, _)| words(k, self.value(k)?, org_name))
            .collect()
    }
}

/// What says which terms were accepted: a serial alone could name two
/// documents after a controller was restored.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Accepted {
    pub serial: u64,
    pub digest: String,
}

impl Accepted {
    /// For a document of terms already verified.
    pub fn of(s: &Signed) -> Option<Self> {
        Some(Self {
            serial: s.peek::<Terms>()?.serial,
            digest: digest(s),
        })
    }
}

/// SHA-256 of a document's payload, in hexadecimal.
pub fn digest(s: &Signed) -> String {
    use sha2::Digest as _;
    sha2::Sha256::digest(&s.payload)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// The lowest versions an organization wants on its machines, signed with
/// the context [`FLEET_CTX`]. It never names a program or an address.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct FleetNotice {
    pub v: u32,
    pub org: String,
    pub serial: u64,
    pub issued_at: u64,
    #[serde(default)]
    pub aspen: Option<String>,
    #[serde(default)]
    pub runtimes: BTreeMap<String, String>,
    #[serde(default)]
    pub by: Option<u64>,
    #[serde(default)]
    pub urgent: bool,
    /// After `by`, the controller stops renewing a machine whose last
    /// report is below this.
    #[serde(default)]
    pub required: bool,
    #[serde(default)]
    pub note: String,
}

impl FleetNotice {
    /// Verify a notice for `org` against its pinned root and issuers.
    pub fn open(
        s: &Signed,
        org: &str,
        root_public: &[u8],
        issuers: &[Signed],
        now: u64,
    ) -> Result<Self> {
        let n: Self = s.open_with(FLEET_CTX, root_public, issuers, now)?;
        check(n.v, &n.org, org).context("the organization's fleet notice")?;
        Ok(n)
    }

    /// Whether `installed` of `what` (`aspen`, or a runtime) is below what
    /// the notice asks for. Not when it asks for nothing there, or either
    /// version has another form.
    pub fn behind(&self, what: &str, installed: &str) -> bool {
        let want = match what {
            "aspen" => self.aspen.as_deref(),
            r if RUNTIMES.contains(&r) => self.runtimes.get(r).map(String::as_str),
            _ => None,
        };
        match (want.and_then(version), version(installed)) {
            (Some(w), Some(i)) => i < w,
            _ => false,
        }
    }
}

fn check(v: u32, named: &str, org: &str) -> Result<()> {
    if v != 1 {
        bail!("version {v}; this release reads 1");
    }
    if named != org {
        bail!("for {named:?}, not {org:?}");
    }
    Ok(())
}

fn first(name: &str) -> Option<&'static str> {
    TERMS.iter().find(|(k, _)| *k == name).map(|(_, v)| v[0])
}

fn known(name: &str, value: &str) -> bool {
    TERMS
        .iter()
        .any(|(k, values)| *k == name && values.contains(&value))
}

/// The terms with the ones that aren't named filled in.
fn full(terms: &BTreeMap<String, String>) -> BTreeMap<String, String> {
    let mut m: BTreeMap<String, String> = TERMS
        .iter()
        .map(|(k, v)| ((*k).to_owned(), v[0].to_owned()))
        .collect();
    m.extend(terms.clone());
    m
}

/// What one term's value means on a machine, for its owner to read.
/// `None` for one this release doesn't know.
pub fn words(name: &str, value: &str, org_name: &str) -> Option<String> {
    let org = plain(org_name);
    let sees = format!("{org}'s administrators can see which versions of Aspen and the agent runtimes this machine has, its operating system, and how its updates ended.");
    Some(match (name, value) {
        ("updates", "ask") => format!("{org} can ask for newer versions of Aspen and the agent runtimes. You decide when this machine updates."),
        ("updates", "managed") => format!("{org} decides when this machine updates. Its administrators can make it update Aspen and the agent runtimes (Claude, Codex, and agy) at any time. This covers the whole machine, also your own work and work for other organizations. An urgent update can interrupt agents that are working."),
        ("report", "versions") => sees,
        ("code_reads", "allowed") => format!("{org} lets you share folders of this machine with the people on a project, so that their agents can read the code there. Nothing is shared until you choose a folder."),
        ("code_reads", "off") => format!("{org} doesn't let this machine show code to other people's agents. A folder that you shared with a project isn't read while this holds."),
        ("report", "activity") => format!("{sees} They can also see when Aspen started on this machine and how many agents are running, also agents that work on something else."),
        _ => return None,
    })
}

/// Text from an administrator as it's shown: one line, no control
/// characters, and no longer than [`NOTE_CHARS`].
pub fn plain(s: &str) -> String {
    let line: String = s
        .chars()
        .map(|c| if c.is_whitespace() { ' ' } else { c })
        // The second set turns the direction of text around, which can make
        // a line read as something else.
        .filter(|c| !c.is_control() && !matches!(c, '\u{200e}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
        .take(NOTE_CHARS)
        .collect();
    line.trim().to_owned()
}

/// A version in the one form a notice may use: three numbers.
pub fn version(s: &str) -> Option<(u64, u64, u64)> {
    let mut p = s.split('.').map(|x| {
        x.parse::<u64>()
            .ok()
            .filter(|_| x.bytes().all(|b| b.is_ascii_digit()))
    });
    let v = (p.next()??, p.next()??, p.next()??);
    p.next().is_none().then_some(v)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::identity::{Issuer, IssuerStatement, MeshRoot};

    fn issuer(root: &MeshRoot, uses: &[&str]) -> (Issuer, Vec<Signed>) {
        let secret = crate::random::<32>();
        let public = ed25519_dalek::SigningKey::from_bytes(&secret)
            .verifying_key()
            .to_bytes();
        let st = IssuerStatement::ed25519(&public, uses, 0, u64::MAX / 2).unwrap();
        let signed = root.vouch(&st).unwrap();
        let i = Issuer::new(&secret, &st.id, "contoso", &root.root_public)
            .unwrap()
            .with_statement(signed.clone());
        (i, vec![signed])
    }

    fn terms(pairs: &[(&str, &str)]) -> Terms {
        Terms {
            v: 1,
            org: "contoso".into(),
            serial: 3,
            terms: pairs
                .iter()
                .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                .collect(),
            ..Default::default()
        }
    }

    #[test]
    fn only_a_key_with_the_use_fleet_signs_them() {
        let root = MeshRoot::create("contoso");
        let pk = root.root_public.clone();
        let t = terms(&[("updates", "managed")]);
        let n = FleetNotice {
            v: 1,
            org: "contoso".into(),
            aspen: Some("0.77.1".into()),
            ..Default::default()
        };
        let (old, st) = issuer(&root, &["cert", "roles", "notice"]);
        let s = old.sign_terms(&t).unwrap();
        assert!(Terms::open(&s, "contoso", &pk, &st, 10).is_err());
        let s = old.sign_fleet(&n).unwrap();
        assert!(FleetNotice::open(&s, "contoso", &pk, &st, 10).is_err());

        let (key, st) = issuer(&root, &["fleet"]);
        let s = key.sign_terms(&t).unwrap();
        assert_eq!(Terms::open(&s, "contoso", &pk, &st, 10).unwrap(), t);
        assert!(Terms::open(&s, "fabrikam", &pk, &st, 10).is_err());
        // One document isn't the other, though one use covers both.
        assert!(FleetNotice::open(&s, "contoso", &pk, &st, 10).is_err());
        let s = key.sign_fleet(&n).unwrap();
        assert_eq!(FleetNotice::open(&s, "contoso", &pk, &st, 10).unwrap(), n);
        assert_eq!(Accepted::of(&s).map(|a| a.digest.len()), None);
    }

    #[test]
    fn terms_are_the_same_whatever_the_serial_and_the_note() {
        let mut a = terms(&[("updates", "managed")]);
        let b = terms(&[("updates", "managed"), ("report", "versions")]);
        a.serial = 9;
        a.note = "later".into();
        assert!(a.same_as(&b));
        assert!(!a.same_as(&terms(&[("updates", "managed"), ("report", "activity")])));
        assert!(terms(&[]).same_as(&terms(&[("updates", "ask")])));
        // One this release doesn't know is a difference.
        let c = terms(&[("updates", "managed"), ("hold", "yes")]);
        assert!(!c.same_as(&b));
        assert_eq!(c.unknown(), ["hold: yes"]);
        assert!(b.unknown().is_empty());
    }

    #[test]
    fn every_value_has_words() {
        for (name, values) in TERMS {
            for v in *values {
                assert!(words(name, v, "Contoso").unwrap().contains("Contoso"));
            }
        }
        assert_eq!(terms(&[]).words("Contoso").len(), TERMS.len());
        assert!(words("updates", "always", "Contoso").is_none());
    }

    #[test]
    fn a_notice_is_a_lowest_version() {
        let n = FleetNotice {
            aspen: Some("0.77.1".into()),
            runtimes: [
                ("claude", "2.1.357"),
                ("codex", "newest"),
                ("other", "9.0.0"),
            ]
            .map(|(k, v)| (k.to_owned(), v.to_owned()))
            .into(),
            ..Default::default()
        };
        assert!(n.behind("aspen", "0.77.0"));
        assert!(!n.behind("aspen", "0.77.1"));
        assert!(!n.behind("aspen", "0.100.0"));
        assert!(n.behind("claude", "2.1.99"));
        assert!(!n.behind("codex", "0.1.0"), "not a version");
        assert!(!n.behind("other", "1.0.0"), "not a runtime");
        assert!(!n.behind("agy", "1.0.0"), "not asked for");
        for bad in ["1.2", "1.2.3.4", "v1.2.3", "1.2.+3", "1.2.3-rc1", ""] {
            assert_eq!(version(bad), None, "{bad}");
        }
    }

    #[test]
    fn a_note_is_one_plain_line() {
        assert_eq!(plain(" a\nb\u{1b}[31m\u{202e}c "), "a b[31mc");
        assert_eq!(plain(&"x".repeat(1000)).len(), NOTE_CHARS);
    }
}
