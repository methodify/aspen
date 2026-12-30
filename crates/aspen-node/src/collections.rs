//! Collections of an organization (w-c6b9): libraries whose catalog says
//! that everyone in the organization reads them (docs/LIBRARIES.md).
//!
//! What everyone reads is the versions the catalog lists and hasn't
//! withdrawn, with their files. The rest of the library stays with its
//! members: drafts, notes, sources, the projects that use it, its work, and
//! its files. So does who published a version, and where a file came from.
//!
//! A machine that doesn't hold the library asks the organization's machine
//! that does. That one checks who asks and what its own catalog says, and
//! the machine that asked checks what it got against the catalog it holds.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{anyhow, bail, Context, Result};
use aspen_wire::standard::Files;
use base64::Engine;
use serde_json::{json, Value};

use crate::caller::By;
use crate::catalog::{Catalogs, Says};
use crate::library::{self, Version};
use crate::node::NodeInner;
use crate::projfiles;

const B64: base64::engine::GeneralPurpose = base64::engine::general_purpose::STANDARD;
const NOT_ALL: &str =
    "the organization's machine doesn't have everything that the catalog lists yet";
/// How long to wait for the organization's machine.
const WAIT: Duration = Duration::from_secs(20);

/// One version of a collection's, with its files.
#[derive(Debug, Clone)]
pub struct Copy {
    pub org: String,
    /// The collection's name.
    pub library_name: String,
    pub version: Version,
    pub files: Files,
}

/// Whether whoever asks is someone in `org`: this node's own person, or the
/// person that a certificate of the organization's names.
fn in_org(inner: &NodeInner, org: &str) -> bool {
    let Some(mesh) = inner.mesh() else {
        return false;
    };
    match crate::caller::current() {
        Some(c) if !c.local => {
            c.person.is_some() && mesh.mesh_of_peer(&c.peer_name()).as_deref() == Some(org)
        }
        _ => mesh.configs().iter().any(|c| c.mesh == org),
    }
}

/// What everyone may read of a library held here: what its catalog lists.
/// Empty when it isn't a collection, or isn't held here.
fn published(inner: &NodeInner, c: &Catalogs, org: &str, lib: &str) -> Vec<Version> {
    if c.collection(org, lib).is_none() {
        return vec![];
    }
    let held = library::board(inner, lib)
        .is_ok_and(|b| library::is_library(&b) && crate::boards::mesh_of(inner, &b) == org);
    if !held {
        return vec![];
    }
    let rows = inner.store.standard_rows(Some(lib)).unwrap_or_default();
    library::versions(&rows)
        .into_values()
        .flatten()
        .filter(|v| {
            v.withdrawn.is_none()
                && c.says(org, lib, &v.name, v.version, &v.hash) == Some(Says::Listed)
        })
        .map(|v| bare(v, c.org_name(org)))
        .collect()
}

/// A version without what only the library's members read.
fn bare(v: &Version, org_name: &str) -> Version {
    let mut v = v.clone();
    v.by = By {
        name: org_name.to_owned(),
        ..Default::default()
    };
    v.built = None;
    for f in &mut v.files {
        f.from = None;
    }
    v
}

/// The ops, on the machine they were sent to.
pub fn serve(inner: &Arc<NodeInner>, op: &str, body: &Value) -> Result<Value> {
    let s = |k: &str| body[k].as_str().unwrap_or_default();
    let org = s("org");
    if !in_org(inner, org) {
        bail!("refused: only people in the organization read its collections");
    }
    let c = Catalogs::load(inner);
    match op {
        "collections" => {
            let l: BTreeMap<String, Vec<Version>> = c
                .collections()
                .filter(|(o, ..)| *o == org)
                .map(|(_, lib, _)| (lib.to_owned(), published(inner, &c, org, lib)))
                .collect();
            Ok(json!({ "published": l }))
        }
        "collection_read" => {
            let v = published(inner, &c, org, s("library"))
                .into_iter()
                .find(|v| v.name == s("name") && Some(u64::from(v.version)) == body["version"].as_u64())
                .ok_or_else(|| anyhow!("refused: the catalog here doesn't list that version, or its library isn't here"))?;
            let files: BTreeMap<String, String> = library::load(inner, s("library"), &v.files)?
                .into_iter()
                .map(|(p, b)| (p, B64.encode(b)))
                .collect();
            Ok(json!({ "version": v, "files": files }))
        }
        other => bail!("unknown remote op {other:?}"),
    }
}

/// Ask the organization's own machines, until one answers with something
/// `good`.
async fn ask(
    inner: &Arc<NodeInner>,
    org: &str,
    op: &str,
    body: Value,
    good: impl Fn(&Value) -> bool,
) -> Result<Value> {
    let mesh = inner
        .mesh()
        .ok_or_else(|| anyhow!("this node is in no mesh"))?;
    let homes: Vec<String> = mesh
        .configs()
        .iter()
        .filter(|c| c.mesh == org)
        .flat_map(|c| &c.peers)
        .filter(|p| p.cert.kind() == "service")
        .map(|p| p.cert.node.clone())
        .collect();
    // This is the organization's machine, and there's no other to ask: what
    // the catalog lists hasn't arrived here from whoever published it.
    if homes.is_empty() && crate::holders::me(inner, org).service {
        bail!("{NOT_ALL}");
    }
    let mut why = None;
    for h in homes.iter().filter(|h| mesh.link_up(h)) {
        match mesh.api_call(h, op, "", body.clone(), WAIT).await {
            Ok(v) if good(&v) => return Ok(v),
            Ok(_) => why = Some(anyhow!("{h} doesn't have it")),
            Err(e) => {
                let e = format!("{e:#}");
                why = Some(if e.contains("timed out") {
                    anyhow!("{h} didn't answer in time")
                } else {
                    anyhow!("{h}: {e}")
                });
            }
        }
    }
    Err(why.unwrap_or_else(|| {
        anyhow!("the organization's machine is off or can't be reached. Try again when it's on")
    }))
}

/// Every collection of the organizations this node is in, with what
/// everyone reads of it: `{id, org, org_name, name, patterns, away?}`, where
/// `away` says why the patterns are missing.
pub async fn list(inner: &Arc<NodeInner>) -> Value {
    let c = Catalogs::load(inner);
    let mut out = vec![];
    let mut asked: BTreeMap<String, Result<Value>> = BTreeMap::new();
    for (org, lib, name) in c.collections() {
        if !in_org(inner, org) {
            continue;
        }
        let mut l = published(inner, &c, org, lib);
        let mut away = None;
        // A copy that hasn't all arrived is as good as none.
        if l.len() < c.standing(org, lib) {
            if !asked.contains_key(org) {
                let r = ask(inner, org, "collections", json!({ "org": org }), |v| {
                    v["published"].is_object()
                })
                .await;
                asked.insert(org.to_owned(), r);
            }
            match &asked[org] {
                Ok(v) => {
                    let got: Vec<Version> =
                        serde_json::from_value(v["published"][lib].clone()).unwrap_or_default();
                    // Only what the catalog here lists, whatever was sent.
                    let got: Vec<Version> = got
                        .into_iter()
                        .filter(|v| {
                            v.library == lib
                                && c.says(org, lib, &v.name, v.version, &v.hash)
                                    == Some(Says::Listed)
                        })
                        .collect();
                    if got.len() > l.len() {
                        l = got;
                    }
                    if l.len() < c.standing(org, lib) {
                        away = Some(NOT_ALL.into());
                    }
                }
                Err(e) => away = Some(format!("{e:#}")),
            }
        }
        // Each pattern once, by its newest version.
        let mut by: BTreeMap<String, Version> = BTreeMap::new();
        for v in l {
            if by.get(&v.name).is_none_or(|x| x.version < v.version) {
                by.insert(v.name.clone(), v);
            }
        }
        out.push(json!({
            "id": lib, "org": org, "org_name": c.org_name(org), "name": name,
            "patterns": by.into_values().collect::<Vec<_>>(), "away": away,
        }));
    }
    json!({ "collections": out })
}

/// One listed version of a collection's, the newest without `version`. It is
/// the one the catalog names: every file is checked against it.
pub async fn fetch(
    inner: &Arc<NodeInner>,
    lib: &str,
    name: &str,
    version: Option<u32>,
) -> Result<Copy> {
    let c = Catalogs::load(inner);
    let (org, library_name) = c
        .collections()
        .find(|(org, l, _)| *l == lib && in_org(inner, org))
        .map(|(o, _, n)| (o.to_owned(), n.to_owned()))
        .ok_or_else(|| anyhow!("no library {lib:?} that you can read"))?;
    let n = version
        .or_else(|| c.newest(&org, lib, name))
        .ok_or_else(|| anyhow!("\u{201c}{library_name}\u{201d} has no pattern {name:?}"))?;
    let body = json!({ "org": org, "library": lib, "name": name, "version": n });
    let got = match serve(inner, "collection_read", &body) {
        Ok(v) => v,
        Err(_) => {
            ask(inner, &org, "collection_read", body, |v| {
                v["version"].is_object()
            })
            .await?
        }
    };
    taken(&c, &org, (lib, &library_name), name, n, &got)
}

/// What a machine sent, checked against the catalog held here.
fn taken(
    c: &Catalogs,
    org: &str,
    (lib, library_name): (&str, &str),
    name: &str,
    n: u32,
    got: &Value,
) -> Result<Copy> {
    let v: Version = serde_json::from_value(got["version"].clone())
        .context("the organization's machine sent something else")?;
    let sent: BTreeMap<String, String> = serde_json::from_value(got["files"].clone())?;
    let files: Files = sent
        .into_iter()
        .map(|(p, b)| Ok((p, B64.decode(b)?)))
        .collect::<Result<_>>()?;
    let sound = v.library == lib
        && v.name == name
        && v.version == n
        && c.says(org, lib, name, n, &v.hash) == Some(Says::Listed)
        && library::hash_of(&v.files) == v.hash
        && v.files.len() == files.len()
        && v.files.iter().all(|f| {
            files
                .get(&f.path)
                .is_some_and(|b| projfiles::sha_of(b) == f.sha)
        });
    if !sound {
        bail!(
            "version {n} of {name} isn't the one that {} published, so it isn't used",
            c.org_name(org)
        );
    }
    Ok(Copy {
        org: org.to_owned(),
        library_name: library_name.to_owned(),
        version: v,
        files,
    })
}

/// Whether a pattern of `lib` has to come by [`fetch`]: whoever asks can't
/// read the library here, and it's a collection.
pub fn only_so(inner: &NodeInner, lib: &str) -> bool {
    !library::readable(inner, lib)
        && Catalogs::load(inner)
            .collections()
            .any(|(_, l, _)| l == lib)
}

/// [`fetch`], when the pattern has to come that way.
pub async fn copy_for(
    inner: &Arc<NodeInner>,
    lib: &str,
    name: &str,
    version: Option<u32>,
) -> Result<Option<Copy>> {
    if !only_so(inner, lib) {
        return Ok(None);
    }
    fetch(inner, lib, name, version).await.map(Some)
}

/// One version with its text and what reading it says, as
/// [`library::get`] gives one of a library held here.
pub async fn get(
    inner: &Arc<NodeInner>,
    lib: &str,
    name: &str,
    version: Option<u32>,
) -> Result<Value> {
    let c = fetch(inner, lib, name, version).await?;
    let mut v = json!(c.version);
    v["library_name"] = json!(c.library_name);
    v["text"] = json!(c
        .files
        .get(aspen_wire::standard::MAIN)
        .map(|b| String::from_utf8_lossy(b)));
    Ok(v)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::federation::MeshState;
    use crate::mesh::{MeshConfig, PeerConfig};
    use aspen_wire::catalog::{Catalog, Entry, Listed};
    use aspen_wire::identity::{Issuer, IssuerStatement, MeshRoot, NodeIdentity, Person, RoleList};

    struct Org {
        root: MeshRoot,
        iss: Issuer,
        vouched: aspen_wire::identity::Signed,
    }

    fn org() -> Org {
        let root = MeshRoot::create("contoso");
        let key = NodeIdentity::create("issuer");
        let now = crate::mesh::now_secs();
        let uses = ["cert", "roles", "catalog"];
        let st = IssuerStatement::ed25519(&key.ed_public, &uses, now - 60, now + 86400).unwrap();
        let vouched = root.vouch(&st).unwrap();
        let iss = Issuer::new(&key.ed_secret, &st.id, "contoso", &root.root_public)
            .unwrap()
            .with_statement(vouched.clone());
        Org { root, iss, vouched }
    }

    impl Org {
        /// A node of the organization's, whose peers are `peers`.
        fn node(
            &self,
            dir: &std::path::Path,
            name: &str,
            kind: &str,
            peers: &[(&str, &str)],
        ) -> crate::node::Node {
            let cert = |id: &NodeIdentity, kind: &str| {
                let p = (kind != "service").then(|| Person {
                    id: id.node.clone(),
                    name: id.node.clone(),
                });
                self.iss
                    .certify_v2(&id.join_request(), kind, p, None, 3600)
                    .unwrap()
            };
            let mut me = NodeIdentity::create(name);
            me.install_cert(cert(&me, kind)).unwrap();
            let cfg: MeshConfig = serde_json::from_value(json!({
                "mesh": "contoso", "root_public": B64.encode(&self.root.root_public), "peers": [], "policy": "roles",
                "controller": { "url": "http://127.0.0.1:1", "api": "http://127.0.0.1:1", "renew_every": 3600, "name": "Contoso", "renewed_at": 0 },
            }))
            .unwrap();
            let cfg = MeshConfig {
                issuers: vec![self.vouched.clone()],
                peers: peers
                    .iter()
                    .map(|(n, k)| PeerConfig {
                        cert: cert(&NodeIdentity::create(n), k),
                        url: None,
                    })
                    .collect(),
                ..cfg
            };
            let now = crate::mesh::now_secs();
            let list: RoleList = serde_json::from_value(json!({
                "v": 1, "org": "contoso", "project": "app", "serial": 1, "issued_at": now, "not_after": now + 9999,
                "roles": aspen_wire::identity::starting_roles(),
                "members": [{ "person": name, "name": name, "role": "owner" }],
            }))
            .unwrap();
            let mut cfg = cfg;
            cfg.roles
                .insert("app".into(), self.iss.sign_roles(&list).unwrap());
            let node = crate::node::Node::open(&dir.join(name)).unwrap();
            *node.inner.mesh.write().unwrap() = Some(Arc::new(MeshState::new(me, cfg)));
            node
        }

        fn tell(
            &self,
            n: &Arc<NodeInner>,
            serial: u64,
            everyone: bool,
            versions: &[(u32, &str, bool)],
        ) {
            let listed = |(v, h, w): &(u32, &str, bool)| Listed {
                version: *v,
                hash: (*h).into(),
                withdrawn: *w,
            };
            let c = Catalog {
                v: 1,
                org: "contoso".into(),
                collection: "eng".into(),
                serial,
                issued_at: 1,
                standards: vec![Entry {
                    name: "sign-in".into(),
                    versions: versions.iter().map(listed).collect(),
                }],
                everyone,
                name: if everyone {
                    "Engineering".into()
                } else {
                    String::new()
                },
            };
            crate::catalog::take_in(n, "contoso", &[self.iss.sign_catalog(&c).unwrap()]);
        }
    }

    fn by_console(node: &str, person: Option<&str>) -> crate::caller::Caller {
        crate::caller::Caller {
            console: None,
            owner: false,
            mesh_owner: false,
            local: false,
            admin: false,
            node: node.into(),
            name: node.into(),
            person: person.map(|p| Person {
                id: p.into(),
                name: p.into(),
            }),
            serial: None,
        }
    }

    const TEXT: &str = "---\nname: sign-in\ndescription: How people sign in.\n---\n\n# Sign in\n\nUse the proxy.\n";

    /// A library on the home, with a published version and a draft of the
    /// next one.
    fn publish(n: &Arc<NodeInner>) -> String {
        crate::boards::patch_and_notify(
            n,
            &json!({ "id": "eng", "name": "Engineering", "mesh": "contoso", "settings": { "kind": "library" } }),
        )
        .unwrap();
        let sha = projfiles::store_blob(n, TEXT.as_bytes()).unwrap();
        n.store.add_project_blob("eng", &sha).unwrap();
        let files = json!([{ "path": aspen_wire::standard::MAIN, "sha": sha, "size": TEXT.len(), "from": "secret-app@abc:docs/x.md" }]);
        let hash = library::hash_of(
            &serde_json::from_value::<Vec<library::FileRef>>(files.clone()).unwrap(),
        );
        let by = json!({ "person": "sam", "name": "Sam", "node": "sams-pc" });
        for row in [
            json!({ "kind": "version", "library": "eng", "name": "sign-in", "version": 1, "hash": hash, "title": "Sign in",
                "description": "How people sign in.", "files": files, "at": 1.0, "by": by }),
            json!({ "kind": "draft", "library": "eng", "id": "d1", "name": "hidden-draft", "state": "draft", "at": 1.0,
                "edited": 1.0, "by": by, "edited_by": by }),
        ] {
            n.store
                .put_standard_row(&serde_json::from_value(row).unwrap())
                .unwrap();
        }
        hash
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn everyone_reads_what_a_collections_catalog_lists_and_nothing_else() {
        let (o, t) = (org(), tempfile::tempdir().unwrap());
        let home = o.node(
            t.path(),
            "home1",
            "service",
            &[("anas-pc", "node"), ("home2", "service")],
        );
        let h = &home.inner;
        let hash = publish(h);
        let as_ana = |op: &str, body: Value| {
            crate::caller::scope_sync(by_console("anas-pc", Some("ana")), || serve(h, op, &body))
        };
        let all = json!({ "org": "contoso" });
        let one = json!({ "org": "contoso", "library": "eng", "name": "sign-in", "version": 1 });

        // Not a collection: neither the name nor a text.
        o.tell(h, 1, false, &[(1, &hash, false)]);
        assert_eq!(
            as_ana("collections", all.clone()).unwrap(),
            json!({ "published": {} })
        );
        assert!(as_ana("collection_read", one.clone()).is_err());

        o.tell(h, 2, true, &[(1, &hash, false)]);
        let l = as_ana("collections", all.clone()).unwrap();
        assert_eq!(l["published"]["eng"][0]["name"], "sign-in");
        let got = as_ana("collection_read", one.clone()).unwrap();
        for v in [&l, &got] {
            let v = v.to_string();
            for secret in ["hidden-draft", "secret-app", "Sam", "sams-pc"] {
                assert!(!v.contains(secret), "{secret}: {v}");
            }
        }

        // Someone with no person, from elsewhere, or asking about another
        // organization.
        for (node, person) in [
            ("home2", None),
            ("stranger", Some("ana")),
            ("anas-pc", None),
        ] {
            let r = crate::caller::scope_sync(by_console(node, person), || {
                serve(h, "collections", &all)
            });
            assert!(r.is_err(), "{node}");
        }
        assert!(as_ana("collections", json!({ "org": "fabrikam" })).is_err());

        // Ana's machine holds the catalog and not the library.
        let mine = o.node(t.path(), "ana", "node", &[("home1", "service")]);
        let n = &mine.inner;
        o.tell(n, 2, true, &[(1, &hash, false)]);
        let c = Catalogs::load(n);
        let take = |v: &Value| taken(&c, "contoso", ("eng", "Engineering"), "sign-in", 1, v);
        for (at, bad) in [
            ("/files/SKILL.md", json!(B64.encode("other"))),
            ("/version/hash", json!("sha256:x")),
            ("/version/version", json!(2)),
            ("/files", json!({})),
        ] {
            let mut v = got.clone();
            if let Some(x) = v.pointer_mut(at) {
                *x = bad;
                assert!(take(&v).is_err(), "{at}");
            }
        }
        let copy = take(&got).unwrap();
        for (id, mesh) in [("app", "contoso"), ("own", "elsewhere")] {
            let b = json!({ "id": id, "name": id, "mesh": mesh, "updated_at": 2.0 });
            n.store
                .upsert_board(&serde_json::from_value(b).unwrap())
                .unwrap();
        }
        let choose =
            |p: &str| library::choose_with(n, p, "eng", "sign-in", None, Some(copy.clone()));
        assert!(choose("own").is_err());
        let u = choose("app").unwrap();
        assert_eq!((u.library_name.as_str(), u.version), ("Engineering", 1));
        let which = library::Which {
            name: "sign-in".into(),
            library: Some("eng".into()),
            version: None,
            draft: None,
            path: None,
        };
        assert_eq!(library::get(n, "app", &which).unwrap()["text"], TEXT);
        assert!(!library::readable(n, "eng"));

        // The next version, which only the catalog tells this machine of.
        let app = library::board(n, "app").unwrap();
        o.tell(n, 3, true, &[(1, &hash, false), (2, "sha256:x", false)]);
        let v = library::overview(n, "app").unwrap();
        assert_eq!(v["uses"][0]["newer"]["version"], 2);
        assert_eq!(v["uses"][0]["to_review"], true);
        assert_eq!(library::waiting(n, "app", "eng", "sign-in"), Some(2));
        let mut two = copy.clone();
        two.version.version = 2;
        two.files.insert("extra.txt".into(), b"more\n".to_vec());
        two.version.files.push(
            serde_json::from_value(json!({ "path": "extra.txt", "sha": "x", "size": 5 })).unwrap(),
        );
        let d = crate::standards::changes_with(n, "app", "eng", "sign-in", Some(two)).unwrap();
        assert!(d["diff"].as_str().unwrap().contains("+more"), "{d}");

        // An agent hears of what the project doesn't use.
        let said = |b| crate::standards::tool(n, "x", b, "standards_list", &json!({}), true);
        assert!(!said(&app).unwrap().contains("also publishes"));
        let mut other = app.clone();
        other.id = "other".into();
        n.store.upsert_board(&other).unwrap();
        assert!(said(&other)
            .unwrap()
            .contains("\u{201c}Engineering\u{201d}: sign-in"));

        // It reads the text on the home, which has the library, and the
        // answer says that the project doesn't use it.
        let mut own = other.clone();
        own.id = "own-app".into();
        own.name = "Own app".into();
        let read = |lib: Value| {
            let args = json!({ "name": "sign-in", "library": lib });
            crate::standards::tool(h, "x", &own, "standards_get", &args, true)
        };
        let text = read(Value::Null).unwrap();
        assert!(text.starts_with("\u{201c}Own app\u{201d} doesn't use this standard"));
        assert!(text.contains("Use the proxy."), "{text}");
        assert!(read(json!("engineering")).is_ok() && read(json!("another")).is_err());

        // The home is off here, so the list says why it's empty.
        let l = list(n).await;
        assert_eq!(l["collections"][0]["name"], "Engineering");
        assert!(l["collections"][0]["away"]
            .as_str()
            .unwrap()
            .contains("can't be reached"));

        // A home without a version that its catalog lists doesn't say that
        // it can't be reached.
        let alone = o.node(t.path(), "home3", "service", &[("anas-pc", "node")]);
        o.tell(&alone.inner, 2, true, &[(1, &hash, false)]);
        let l = list(&alone.inner).await;
        assert_eq!(l["collections"][0]["away"], NOT_ALL);

        // Withdrawn, and then no collection any more.
        o.tell(h, 3, true, &[(1, &hash, true)]);
        assert!(as_ana("collection_read", one.clone()).is_err());
        o.tell(h, 4, false, &[(1, &hash, false)]);
        assert!(as_ana("collection_read", one).is_err());
    }
}
