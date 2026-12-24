//! The patterns that an organization requires of its projects (w-f028): one
//! signed list for the organization, apart from the catalogs. The
//! controller signs it with an issuer key whose statement lists the use
//! `catalog`. Nothing enforces it: it says what to show, and what to count.

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};

use crate::identity::{Signed, REQUIRED_CTX};

/// The list, signed with the context [`REQUIRED_CTX`]. The highest serial
/// counts, and it doesn't expire. An empty one takes every requirement
/// away.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Required {
    pub v: u32,
    pub org: String,
    pub serial: u64,
    pub issued_at: u64,
    #[serde(default)]
    pub required: Vec<Entry>,
}

/// One pattern, and the projects it's required of: exactly one of `all` and
/// `projects`, so that a missing field can't read as every project.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Entry {
    /// The library: the id of its project.
    pub collection: String,
    /// The pattern. No version: every listed one that isn't withdrawn
    /// counts.
    pub name: String,
    /// Every project of the organization that isn't a library and isn't
    /// archived.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub all: bool,
    /// Their ids. Never a workgroup: the controller works that out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub projects: Option<Vec<String>>,
    /// When it became required, in epoch seconds.
    pub since: u64,
}

impl Entry {
    /// Whether it says what it's about. One that doesn't covers nothing.
    pub fn sound(&self) -> bool {
        !self.collection.is_empty()
            && crate::standard::name_ok(&self.name)
            && self.all != self.projects.is_some()
    }

    pub fn covers(&self, project: &str) -> bool {
        self.sound()
            && (self.all
                || self
                    .projects
                    .as_ref()
                    .is_some_and(|l| l.iter().any(|p| p == project)))
    }
}

impl Required {
    /// Verify `org`'s list against its pinned root and issuers.
    pub fn open(
        s: &Signed,
        org: &str,
        root_public: &[u8],
        issuers: &[Signed],
        now: u64,
    ) -> Result<Self> {
        let r: Self = s
            .open_with(REQUIRED_CTX, root_public, issuers, now)
            .context("the list of required patterns")?;
        if r.v != 1 {
            bail!(
                "a list of required patterns of version {}; this release reads 1",
                r.v
            );
        }
        if r.org != org {
            bail!("a list of required patterns for {:?}, not {org:?}", r.org);
        }
        Ok(r)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::identity::{Issuer, IssuerStatement, MeshRoot};

    fn entry(json: &str) -> Entry {
        serde_json::from_str(json).unwrap()
    }

    #[test]
    fn an_entry_names_every_project_or_some_and_never_neither() {
        let some = entry(r#"{"collection":"lib","name":"a","projects":["p1"],"since":1}"#);
        assert!(some.covers("p1") && !some.covers("p2"));
        let all = entry(r#"{"collection":"lib","name":"a","all":true,"since":1}"#);
        assert!(all.covers("p1") && all.covers("p2"));
        // A workgroup without projects.
        let none = entry(r#"{"collection":"lib","name":"a","projects":[],"since":1}"#);
        assert!(none.sound() && !none.covers("p1"));
        let neither = entry(r#"{"collection":"lib","name":"a","since":1}"#);
        let both =
            entry(r#"{"collection":"lib","name":"a","all":true,"projects":["p1"],"since":1}"#);
        for e in [neither, both] {
            assert!(!e.sound() && !e.covers("p1"));
        }
    }

    #[test]
    fn it_cant_pass_for_a_catalog_nor_a_catalog_for_it() {
        let root = MeshRoot::create("contoso");
        let secret = crate::random::<32>();
        let public = ed25519_dalek::SigningKey::from_bytes(&secret)
            .verifying_key()
            .to_bytes();
        let key = |uses: &[&str]| {
            let st = IssuerStatement::ed25519(&public, uses, 0, u64::MAX / 2).unwrap();
            let signed = root.vouch(&st).unwrap();
            let k = Issuer::new(&secret, &st.id, "contoso", &root.root_public)
                .unwrap()
                .with_statement(signed.clone());
            (k, vec![signed])
        };
        let list = Required {
            v: 1,
            org: "contoso".into(),
            serial: 2,
            issued_at: 1,
            required: vec![entry(
                r#"{"collection":"lib","name":"a","all":true,"since":1}"#,
            )],
        };
        let pk = &root.root_public;
        let (k, st) = key(&["catalog"]);
        let s = k.sign_required(&list).unwrap();
        assert_eq!(Required::open(&s, "contoso", pk, &st, 10).unwrap(), list);
        assert!(Required::open(&s, "fabrikam", pk, &st, 10).is_err());
        assert!(crate::catalog::Catalog::open(&s, "contoso", pk, &st, 10).is_err());
        let c = crate::catalog::Catalog {
            v: 1,
            org: "contoso".into(),
            collection: "lib".into(),
            ..Default::default()
        };
        let s = k.sign_catalog(&c).unwrap();
        assert!(Required::open(&s, "contoso", pk, &st, 10).is_err());
        let (k, st) = key(&["fleet"]);
        let s = k.sign_required(&list).unwrap();
        assert!(Required::open(&s, "contoso", pk, &st, 10).is_err());
    }
}
