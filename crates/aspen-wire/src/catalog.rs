//! The catalog of an organization's library (w-261f): the name, version,
//! and hash of everything its stewards published. The controller signs it
//! with an issuer key whose statement lists the use `catalog`, and never
//! sees a text. A node that holds a library's catalog gives an agent only
//! what the catalog lists.

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};

use crate::identity::{Signed, CATALOG_CTX};

/// One library's catalog, signed with the context [`CATALOG_CTX`]. The
/// highest serial counts. It doesn't expire.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Catalog {
    pub v: u32,
    pub org: String,
    /// The library: the id of its project.
    pub collection: String,
    pub serial: u64,
    pub issued_at: u64,
    #[serde(default)]
    pub standards: Vec<Entry>,
    /// The library is a collection of the organization (w-c6b9): everyone
    /// in it reads the versions listed here, and nothing else of the
    /// library. Without it, only the library's members read them.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub everyone: bool,
    /// With `everyone`, the library's name, for people whose machines don't
    /// hold it. A library's name stays with its members otherwise.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub versions: Vec<Listed>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Listed {
    pub version: u32,
    /// As `standard::hash_of` gives it.
    pub hash: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub withdrawn: bool,
}

/// What a catalog says of one version.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Says {
    Listed,
    Withdrawn,
    /// It lists this version with another hash.
    OtherHash,
    Missing,
}

impl Catalog {
    /// Verify a catalog of `org`'s against its pinned root and issuers.
    pub fn open(
        s: &Signed,
        org: &str,
        root_public: &[u8],
        issuers: &[Signed],
        now: u64,
    ) -> Result<Self> {
        let c: Self = s
            .open_with(CATALOG_CTX, root_public, issuers, now)
            .context("a library's catalog")?;
        if c.v != 1 {
            bail!(
                "a library's catalog of version {}; this release reads 1",
                c.v
            );
        }
        if c.org != org {
            bail!("a library's catalog for {:?}, not {org:?}", c.org);
        }
        if c.collection.is_empty() {
            bail!("a catalog that names no library");
        }
        Ok(c)
    }

    /// The entry of one version.
    pub fn listed(&self, name: &str, version: u32) -> Option<&Listed> {
        self.standards
            .iter()
            .filter(|e| e.name == name)
            .flat_map(|e| &e.versions)
            .find(|l| l.version == version)
    }

    pub fn says(&self, name: &str, version: u32, hash: &str) -> Says {
        match self.listed(name, version) {
            None => Says::Missing,
            Some(l) if l.hash != hash => Says::OtherHash,
            Some(l) if l.withdrawn => Says::Withdrawn,
            Some(_) => Says::Listed,
        }
    }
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

    fn catalog() -> Catalog {
        let l = |version, hash: &str, withdrawn| Listed {
            version,
            hash: hash.into(),
            withdrawn,
        };
        Catalog {
            v: 1,
            org: "contoso".into(),
            collection: "lib".into(),
            serial: 4,
            issued_at: 1,
            standards: vec![Entry {
                name: "easy-auth".into(),
                versions: vec![l(2, "sha256:b", false), l(1, "sha256:a", true)],
            }],
            ..Default::default()
        }
    }

    #[test]
    fn only_a_key_with_the_use_catalog_signs_one() {
        let root = MeshRoot::create("contoso");
        let pk = &root.root_public;
        let (old, st) = issuer(&root, &["cert", "roles", "notice", "fleet"]);
        let s = old.sign_catalog(&catalog()).unwrap();
        assert!(Catalog::open(&s, "contoso", pk, &st, 10).is_err());
        let (key, st) = issuer(&root, &["catalog"]);
        let s = key.sign_catalog(&catalog()).unwrap();
        assert_eq!(
            Catalog::open(&s, "contoso", pk, &st, 10).unwrap(),
            catalog()
        );
        assert!(Catalog::open(&s, "fabrikam", pk, &st, 10).is_err());
        let none = Catalog {
            collection: String::new(),
            ..catalog()
        };
        let s = key.sign_catalog(&none).unwrap();
        assert!(Catalog::open(&s, "contoso", pk, &st, 10).is_err());
    }

    /// A node from before `everyone` reads a marked catalog as it read any,
    /// and an unmarked one is the same bytes as before.
    #[test]
    fn a_marked_catalog_is_an_ordinary_one_to_an_earlier_node() {
        let plain = serde_json::to_value(catalog()).unwrap();
        assert!(plain.get("everyone").is_none() && plain.get("name").is_none());
        let marked = Catalog {
            everyone: true,
            name: "Engineering".into(),
            ..catalog()
        };
        let v = serde_json::to_value(&marked).unwrap();
        assert_eq!(
            serde_json::from_value::<Catalog>(v.clone()).unwrap(),
            marked
        );
        #[derive(Deserialize)]
        struct Earlier {
            collection: String,
            standards: Vec<Entry>,
        }
        let e: Earlier = serde_json::from_value(v).unwrap();
        assert_eq!(
            (e.collection, e.standards),
            ("lib".into(), marked.standards)
        );
    }

    #[test]
    fn it_lists_a_version_by_its_hash() {
        let c = catalog();
        assert_eq!(c.says("easy-auth", 2, "sha256:b"), Says::Listed);
        assert_eq!(c.says("easy-auth", 2, "sha256:c"), Says::OtherHash);
        assert_eq!(c.says("easy-auth", 1, "sha256:a"), Says::Withdrawn);
        assert_eq!(c.says("easy-auth", 3, "sha256:b"), Says::Missing);
        assert_eq!(c.says("other", 2, "sha256:b"), Says::Missing);
    }
}
