//! The catalogs of an organization's libraries (w-261f). A controller signs
//! which versions a library published, by hash; the document is
//! `aspen_wire::catalog`, and docs/LIBRARIES.md has the rules.
//!
//! - A node that holds a library's catalog gives an agent only what the
//!   catalog lists. A library without one, as every personal one, works as
//!   it did before catalogs.
//! - After someone publishes or withdraws on their own node, the node asks
//!   the controller to list it, and goes on asking while the controller
//!   can't be reached.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use anyhow::{anyhow, bail, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use aspen_wire::catalog::Catalog;
pub use aspen_wire::catalog::Says;
use aspen_wire::identity::Signed;

use crate::grove;
use crate::library::{Row, Use, Version};
use crate::mesh::now_secs;
use crate::node::NodeInner;

// --------------------------------------------------------------- what is held

/// One organization's catalogs, by library, each verified when it was kept.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Kept {
    /// The organization's root key then: the catalogs of an earlier
    /// organization with the same id say nothing about this one.
    #[serde(with = "aspen_wire::b64")]
    root: Vec<u8>,
    docs: BTreeMap<String, Signed>,
}

fn path(dir: &Path, org: &str) -> PathBuf {
    dir.join("catalogs")
        .join(format!("{}.json", org.replace(['/', '\\'], "_")))
}

fn read(dir: &Path, org: &str, root: &[u8]) -> Kept {
    let empty = || Kept {
        root: root.to_owned(),
        docs: BTreeMap::new(),
    };
    let Ok(text) = std::fs::read_to_string(path(dir, org)) else {
        return empty();
    };
    match serde_json::from_str::<Kept>(&text) {
        Ok(k) if k.root == root => k,
        Ok(_) => empty(),
        Err(e) => {
            tracing::warn!(mesh = %org, error = %e, "couldn't read the catalogs of the organization's libraries");
            empty()
        }
    }
}

/// Keep `doc` when it verifies and is newer than the one held of its
/// library. Returns whether it was.
pub fn take(dir: &Path, org: &str, root: &[u8], issuers: &[Signed], doc: &Signed) -> Result<bool> {
    let c = Catalog::open(doc, org, root, issuers, now_secs())?;
    let _one = crate::mesh::files_lock();
    let mut k = read(dir, org, root);
    let held = k.docs.get(&c.collection).and_then(|d| d.peek::<Catalog>());
    if held.is_some_and(|h| h.serial >= c.serial) {
        return Ok(false);
    }
    k.docs.insert(c.collection, doc.clone());
    std::fs::create_dir_all(dir.join("catalogs"))?;
    aspen_core::wholefile::write(&path(dir, org), serde_json::to_string_pretty(&k)?)?;
    Ok(true)
}

/// Leaving an organization ends its catalogs here.
pub fn forget(dir: &Path, org: &str) {
    let _ = std::fs::remove_file(path(dir, org));
}

/// Take catalogs that `org`'s controller or its relay sent.
pub fn take_in(inner: &Arc<NodeInner>, org: &str, docs: &[Signed]) {
    let (Some(mesh), Some(dir)) = (inner.mesh(), inner.data_dir.as_deref()) else {
        return;
    };
    let configs = mesh.configs();
    let Some(cfg) = configs
        .iter()
        .find(|c| c.mesh == org && c.controller.is_some())
    else {
        return;
    };
    let mut n = 0;
    for d in docs {
        match take(dir, org, &cfg.root_public, &cfg.issuers, d) {
            Ok(new) => n += usize::from(new),
            Err(e) => {
                tracing::warn!(mesh = %org, error = %format!("{e:#}"), "ignoring a library's catalog: it doesn't verify")
            }
        }
    }
    if n > 0 {
        tracing::info!(mesh = %org, n, "took newer catalogs of the organization's libraries");
        // An item about a version can come before the catalog that lists it.
        crate::federation::look_again();
    }
}

/// The catalogs this node holds, read once for whoever asks about several
/// versions.
#[derive(Default)]
pub struct Catalogs {
    /// By mesh and library.
    held: HashMap<(String, String), Catalog>,
    /// The organizations' names, by mesh.
    names: HashMap<String, String>,
}

impl Catalogs {
    pub fn load(inner: &NodeInner) -> Self {
        let mut c = Self::default();
        let (Some(mesh), Some(dir)) = (inner.mesh(), inner.data_dir.as_deref()) else {
            return c;
        };
        for cfg in mesh.configs() {
            let Some(ctl) = &cfg.controller else {
                continue;
            };
            for (lib, d) in read(dir, &cfg.mesh, &cfg.root_public).docs {
                if let Some(x) = d.peek::<Catalog>() {
                    c.held.insert((cfg.mesh.clone(), lib), x);
                }
            }
            let name = if ctl.name.is_empty() {
                &cfg.mesh
            } else {
                &ctl.name
            };
            c.names.insert(cfg.mesh.clone(), name.clone());
        }
        c
    }

    /// What the catalog of library `lib` in `mesh` says of a version.
    /// `None`: this node holds no catalog of it, so nothing is checked.
    pub fn says(
        &self,
        mesh: &str,
        lib: &str,
        name: &str,
        version: u32,
        hash: &str,
    ) -> Option<Says> {
        let c = self.held.get(&(mesh.to_owned(), lib.to_owned()))?;
        Some(c.says(name, version, hash))
    }

    /// The organization's collections, as organization, library, and name:
    /// the libraries whose catalog says that everyone reads them.
    pub fn collections(&self) -> impl Iterator<Item = (&str, &str, &str)> {
        let mut l: Vec<_> = self
            .held
            .iter()
            .filter(|(_, c)| c.everyone)
            .map(|((org, lib), c)| (org.as_str(), lib.as_str(), c.name.as_str()))
            .collect();
        l.sort_by_key(|(org, lib, name)| (name.to_lowercase(), *org, *lib));
        l.into_iter()
    }

    /// The name of library `lib` in `mesh`, when it's a collection.
    pub fn collection(&self, mesh: &str, lib: &str) -> Option<&str> {
        let c = self.held.get(&(mesh.to_owned(), lib.to_owned()))?;
        c.everyone.then_some(c.name.as_str())
    }

    /// How many versions the catalog lists and hasn't withdrawn.
    pub fn standing(&self, mesh: &str, lib: &str) -> usize {
        self.held
            .get(&(mesh.to_owned(), lib.to_owned()))
            .map_or(0, |c| {
                let l = c.standards.iter().flat_map(|e| &e.versions);
                l.filter(|v| !v.withdrawn).count()
            })
    }

    /// The newest listed version of a pattern that isn't withdrawn.
    pub fn newest(&self, mesh: &str, lib: &str, name: &str) -> Option<u32> {
        let c = self.held.get(&(mesh.to_owned(), lib.to_owned()))?;
        let l = c.standards.iter().filter(|e| e.name == name);
        l.flat_map(|e| &e.versions)
            .filter(|v| !v.withdrawn)
            .map(|v| v.version)
            .max()
    }

    /// [`newest`](Self::newest), when the library is a collection.
    pub fn in_collection(&self, mesh: &str, lib: &str, name: &str) -> Option<u32> {
        self.collection(mesh, lib)
            .and_then(|_| self.newest(mesh, lib, name))
    }

    /// What everyone may start from in `mesh`: each collection's id and name,
    /// with the names of its patterns.
    pub fn offered(&self, mesh: &str) -> Vec<(&str, &str, Vec<&str>)> {
        self.collections()
            .filter(|(org, ..)| *org == mesh)
            .map(|(_, lib, name)| {
                let l = self.held[&(mesh.to_owned(), lib.to_owned())]
                    .standards
                    .iter()
                    .filter(|e| e.versions.iter().any(|v| !v.withdrawn));
                (lib, name, l.map(|e| e.name.as_str()).collect::<Vec<_>>())
            })
            .filter(|(.., l)| !l.is_empty())
            .collect()
    }

    /// The organization's name.
    pub fn org_name<'a>(&'a self, mesh: &'a str) -> &'a str {
        self.names.get(mesh).map_or(mesh, String::as_str)
    }

    /// Whether this node holds a catalog of library `lib` in `mesh`.
    pub fn holds(&self, mesh: &str, lib: &str) -> bool {
        self.held.contains_key(&(mesh.to_owned(), lib.to_owned()))
    }

    /// Whether the catalog lists a version, by its number alone: for a node
    /// that holds the catalog and not the library. `None`: no catalog of
    /// it here, or no such version in it.
    pub fn stands(&self, mesh: &str, lib: &str, name: &str, version: u32) -> Option<bool> {
        let c = self.held.get(&(mesh.to_owned(), lib.to_owned()))?;
        c.listed(name, version).map(|l| !l.withdrawn)
    }

    /// Whether a version may be used: listed, or not checked.
    pub fn allows(&self, mesh: &str, v: &Version) -> bool {
        matches!(
            self.says(mesh, &v.library, &v.name, v.version, &v.hash),
            None | Some(Says::Listed)
        )
    }

    /// Why agents don't get the version a project uses. `None`: they do.
    pub fn blocks(&self, mesh: &str, u: &Use) -> Option<String> {
        let s = self.says(mesh, &u.library, &u.name, u.version, &u.hash)?;
        self.why(mesh, s, &u.name, u.version)
    }

    /// Why an agent doesn't get a version, for a person or an agent to read.
    pub fn why(&self, mesh: &str, says: Says, name: &str, version: u32) -> Option<String> {
        let org = self.org_name(mesh);
        Some(match says {
            Says::Listed => return None,
            Says::Withdrawn => format!("{org} withdrew version {version} of {name}."),
            Says::OtherHash => format!("Version {version} of {name} here isn't the one that {org} published."),
            Says::Missing => format!("Version {version} of {name} isn't in {org}'s catalog. Someone who publishes in the library can add it there."),
        })
    }
}

/// How the console names what a catalog says.
pub fn word(s: Option<Says>) -> Option<&'static str> {
    Some(match s? {
        Says::Listed => "listed",
        Says::Withdrawn => "withdrawn",
        Says::OtherHash => "other_hash",
        Says::Missing => "missing",
    })
}

/// The mesh a library or a project on this node is in.
pub fn mesh_of(inner: &NodeInner, project: &str) -> String {
    crate::boards::project_mesh(inner, project).unwrap_or_default()
}

// --------------------------------------------------------- asking to be listed

/// What waits for the controller, by organization and library.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
struct Ask {
    org: String,
    library: String,
    #[serde(default)]
    add: Vec<(String, u32)>,
    #[serde(default)]
    withdraw: Vec<(String, u32)>,
}

const FILE: &str = "catalog-asks.json";

fn asks_of(dir: &Path) -> Vec<Ask> {
    std::fs::read_to_string(dir.join(FILE))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

/// One change of the file at a time.
fn asks_lock() -> std::sync::MutexGuard<'static, ()> {
    static L: Mutex<()> = Mutex::new(());
    L.lock().unwrap_or_else(|e| e.into_inner())
}

fn keep(dir: &Path, l: &[Ask]) -> Result<()> {
    aspen_core::wholefile::write(&dir.join(FILE), serde_json::to_string_pretty(l)?)?;
    Ok(())
}

fn add_to(l: &mut Vec<Ask>, new: &Ask) {
    let i = l
        .iter()
        .position(|a| a.org == new.org && a.library == new.library)
        .unwrap_or_else(|| {
            l.push(Ask {
                org: new.org.clone(),
                library: new.library.clone(),
                ..Default::default()
            });
            l.len() - 1
        });
    let a = &mut l[i];
    for (to, from) in [(&mut a.add, &new.add), (&mut a.withdraw, &new.withdraw)] {
        to.extend(from.iter().cloned());
        to.sort();
        to.dedup();
    }
}

/// Take away what an answered request asked, and keep what came since.
fn take_from(l: &mut Vec<Ask>, done: &Ask) {
    for a in l.iter_mut() {
        if a.org == done.org && a.library == done.library {
            a.add.retain(|x| !done.add.contains(x));
            a.withdraw.retain(|x| !done.withdraw.contains(x));
        }
    }
    l.retain(|a| !a.add.is_empty() || !a.withdraw.is_empty());
}

/// The organization that signs the catalogs of a library, when it has a
/// controller.
fn org_of(inner: &NodeInner, lib: &str) -> Option<String> {
    let org = mesh_of(inner, lib);
    let mesh = inner.mesh()?;
    let has = mesh
        .configs()
        .iter()
        .any(|c| c.mesh == org && c.controller.is_some());
    has.then_some(org)
}

/// Whether whoever makes the current request is the person this node
/// belongs to in `org`. The controller takes this node's call as that
/// person's word, so it carries nobody else's.
fn is_theirs(inner: &NodeInner, org: &str) -> bool {
    let mine = inner
        .mesh()
        .and_then(|m| m.cert_for(org))
        .and_then(|c| c.body())
        .and_then(|b| b.person);
    let Some(mine) = mine else {
        return false;
    };
    match crate::caller::current() {
        Some(c) if !c.local => c.person.is_some_and(|p| p.id == mine.id),
        _ => true,
    }
}

/// Who asks the controller for a change someone made here.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Asks {
    /// This node: whoever made the change is its person.
    Node,
    /// The console that made it, with its person's session at the
    /// controller (`POST /catalog/console`).
    Console,
    /// Nobody: neither this node nor the console can ask.
    Nobody,
}

/// How a change reaches the catalog, for the answer to whoever made it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Asked {
    pub asks: Asks,
    pub org: String,
    /// With [`Asks::Console`]: the bodies to send, each as it is.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub requests: Vec<Value>,
}

/// Who asks, for a change by someone who `theirs` says is this node's own
/// person. A console hands over only what a machine of the organization's
/// gave it: another member's machine could name hashes of its own choice,
/// and a steward's session would have them listed.
fn who_asks(theirs: bool, from_console: bool, service: bool) -> Asks {
    match (theirs, from_console && service) {
        (true, _) => Asks::Node,
        (false, true) => Asks::Console,
        (false, false) => Asks::Nobody,
    }
}

/// Whether a key that `org` vouches for may sign catalogs.
fn signs_catalogs(inner: &NodeInner, org: &str) -> bool {
    inner
        .mesh()
        .map(|m| m.configs())
        .unwrap_or_default()
        .iter()
        .filter(|c| c.mesh == org)
        .flat_map(|c| &c.issuers)
        .filter_map(|s| s.peek::<aspen_wire::identity::IssuerStatement>())
        .any(|s| s.uses.iter().any(|u| u == "catalog"))
}

/// While the library has no catalog, a request carries all it has, so that
/// what was published before is still given to agents.
fn complete(a: &mut Ask, rows: &[Version], held: bool) {
    if held {
        return;
    }
    a.add = rows
        .iter()
        .filter(|v| v.withdrawn.is_none())
        .map(|v| (v.name.clone(), v.version))
        .collect();
}

/// The bodies that ask for `a`, as `POST /catalog` takes them.
fn bodies(a: Ask, rows: &[Version]) -> Vec<Value> {
    let mut l = vec![a];
    let mut out = vec![];
    while let Some(p) = l.first().map(part) {
        let (add, withdraw) = body(&p, rows);
        if !(add.is_empty() && withdraw.is_empty()) {
            out.push(json!({ "collection": p.library, "add": add, "withdraw": withdraw }));
        }
        take_from(&mut l, &p);
    }
    out
}

/// Someone published or withdrew versions of a library here. When the
/// library is an organization's, ask its controller to say so in the
/// catalog, or say who has to. `None` on a personal mesh.
pub fn ask(
    inner: &Arc<NodeInner>,
    lib: &str,
    add: Vec<(String, u32)>,
    withdraw: Vec<(String, u32)>,
) -> Result<Option<Asked>> {
    let (Some(org), Some(dir)) = (org_of(inner, lib), inner.data_dir.as_deref()) else {
        return Ok(None);
    };
    let mut new = Ask {
        org: org.clone(),
        library: lib.to_owned(),
        add,
        withdraw,
    };
    let console = crate::caller::current().is_some_and(|c| !c.local && c.console.is_some());
    let service = inner
        .mesh()
        .and_then(|m| m.cert_for(&org))
        .is_some_and(|c| c.kind() == "service");
    let asks = who_asks(is_theirs(inner, &org), console, service);
    let mut requests = vec![];
    match asks {
        Asks::Node => {
            {
                let _one = asks_lock();
                let mut l = asks_of(dir);
                add_to(&mut l, &new);
                keep(dir, &l)?;
            }
            not_before().lock().unwrap().remove(&org);
            if let Ok(rt) = tokio::runtime::Handle::try_current() {
                let inner = inner.clone();
                rt.spawn(async move { ask_due(&inner).await });
            }
        }
        Asks::Console => {
            let held = Catalogs::load(inner).holds(&org, lib);
            let rows = versions(inner, lib);
            complete(&mut new, &rows, held);
            requests = bodies(new, &rows);
        }
        Asks::Nobody => {
            // Nothing to tell anyone when the organization signs none.
            if !signs_catalogs(inner, &org) {
                return Ok(None);
            }
            tracing::info!(library = %lib, mesh = %org, "not asking for the catalog: the person who published isn't the one this node belongs to");
        }
    }
    Ok(Some(Asked {
        asks,
        org,
        requests,
    }))
}

/// Ask for everything about a library that its catalog doesn't say yet:
/// the versions it doesn't list, and the withdrawn ones it still lists.
/// Someone who may publish stands for them. Returns how many.
pub fn ask_all(inner: &Arc<NodeInner>, lib: &str) -> Result<(usize, Option<Asked>)> {
    crate::library::may(inner, lib, crate::authz::Cap::ProjectAdmin)?;
    let Some(org) = org_of(inner, lib) else {
        bail!("only an organization's library has a catalog");
    };
    let c = Catalogs::load(inner);
    let (add, withdraw) = unsaid(&versions(inner, lib), |v| {
        c.says(&org, lib, &v.name, v.version, &v.hash)
    });
    let n = add.len() + withdraw.len();
    if n == 0 {
        return Ok((0, None));
    }
    let asked = ask(inner, lib, add, withdraw)?;
    if asked.as_ref().is_some_and(|a| a.asks == Asks::Nobody) {
        bail!("this node belongs to someone else in {org}, so it can't ask for you. Open the library on your own node, or on the organization's");
    }
    Ok((n, asked))
}

type Named = Vec<(String, u32)>;

/// What a catalog has to learn: the versions to list, and to withdraw.
fn unsaid(rows: &[Version], says: impl Fn(&Version) -> Option<Says>) -> (Named, Named) {
    let (mut add, mut withdraw) = (vec![], vec![]);
    for v in rows {
        match (v.withdrawn.is_some(), says(v)) {
            (false, None | Some(Says::Missing)) => add.push((v.name.clone(), v.version)),
            (true, Some(Says::Listed)) => withdraw.push((v.name.clone(), v.version)),
            _ => {}
        }
    }
    (add, withdraw)
}

fn versions(inner: &NodeInner, lib: &str) -> Vec<Version> {
    inner
        .store
        .standard_rows(Some(lib))
        .unwrap_or_default()
        .into_iter()
        .filter_map(|r| match r {
            Row::Version(v) => Some(v),
            _ => None,
        })
        .collect()
}

/// How many versions one request names: a controller takes 64 KB.
const PART: usize = 100;

/// The next part of what waits.
fn part(a: &Ask) -> Ask {
    let some = |l: &[(String, u32)]| l.iter().take(PART).cloned().collect();
    Ask {
        add: some(&a.add),
        withdraw: some(&a.withdraw),
        ..a.clone()
    }
}

/// The `add` and `withdraw` of a request. The hashes are the ones the node
/// holds now: a version that lost to one published earlier isn't asked for.
fn body(a: &Ask, rows: &[Version]) -> (Vec<Value>, Vec<Value>) {
    let add = rows
        .iter()
        .filter(|v| v.withdrawn.is_none() && a.add.contains(&(v.name.clone(), v.version)))
        .map(|v| json!({ "name": v.name, "version": v.version, "hash": v.hash }))
        .collect();
    let withdraw = a
        .withdraw
        .iter()
        .map(|(n, v)| json!({ "name": n, "version": v }))
        .collect();
    (add, withdraw)
}

fn not_before() -> &'static Mutex<HashMap<String, u64>> {
    static T: OnceLock<Mutex<HashMap<String, u64>>> = OnceLock::new();
    T.get_or_init(Default::default)
}

/// What a failed request means: how long to wait before the next one, or
/// `None` when asking again won't help.
fn again_after(e: &anyhow::Error) -> Option<u64> {
    match grove::refusal(e) {
        None => Some(120),
        Some(r) => match (r.status, r.code.as_str()) {
            (429 | 500..=599, _) | (_, "stale" | "replayed") => {
                Some(r.retry_after.unwrap_or(120).clamp(5, 3600))
            }
            // Renewal says so too, and the person puts it right.
            (_, "needs_sign_in" | "terms" | "behind") => Some(3600),
            _ => None,
        },
    }
}

/// Send what waits. Called on the certificate tick (15 s), and at once when
/// someone publishes.
pub async fn ask_due(inner: &Arc<NodeInner>) {
    static ONE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let (Some(mesh), Some(dir)) = (inner.mesh(), inner.data_dir.clone()) else {
        return;
    };
    if !dir.join(FILE).exists() {
        return;
    }
    let _one = ONE.lock().await;
    for a in asks_of(&dir) {
        let cfg = mesh.configs().into_iter().find(|c| c.mesh == a.org);
        let Some(cfg) = cfg.filter(|c| c.controller.is_some()) else {
            settle(&dir, &a);
            continue;
        };
        let Some(ctl) = cfg.controller.filter(|c| c.stopped.is_none()) else {
            continue;
        };
        let who = if ctl.name.is_empty() {
            a.org.clone()
        } else {
            ctl.name.clone()
        };
        let wait = not_before().lock().unwrap().get(&a.org).copied();
        if wait.is_some_and(|t| now_secs() < t) {
            continue;
        }
        let rows = versions(inner, &a.library);
        let mut a = a;
        let held = read(&dir, &a.org, &cfg.root_public);
        if !held.docs.contains_key(&a.library) {
            complete(&mut a, &rows, false);
            let _one = asks_lock();
            let mut l = asks_of(&dir);
            add_to(&mut l, &a);
            if let Err(e) = keep(&dir, &l) {
                tracing::warn!(error = %e, "couldn't keep what waits for the catalog");
                continue;
            }
        }
        while !a.add.is_empty() || !a.withdraw.is_empty() {
            let p = part(&a);
            let (add, withdraw) = body(&p, &rows);
            if !(add.is_empty() && withdraw.is_empty()) {
                let (m, api) = (mesh.clone(), ctl.api.clone());
                let (org, lib) = (a.org.clone(), a.library.clone());
                let got = tokio::task::spawn_blocking(move || {
                    grove::catalog_ask(&api, &m.identity, &org, &lib, json!(add), json!(withdraw))
                })
                .await
                .unwrap_or_else(|e| Err(anyhow!("the request for the catalog failed: {e}")));
                match got {
                    Ok(r) => answered(inner, &p, &who, r).await,
                    Err(e) => {
                        failed(inner, &dir, &a, &who, &e);
                        break;
                    }
                }
            }
            settle(&dir, &p);
            let mut left = vec![a.clone()];
            take_from(&mut left, &p);
            a = left.pop().unwrap_or_default();
        }
    }
}

async fn answered(inner: &Arc<NodeInner>, a: &Ask, who: &str, r: grove::CatalogAnswer) {
    grove::learn_issuers(inner, &a.org, &[&r.catalog]).await;
    take_in(inner, &a.org, std::slice::from_ref(&r.catalog));
    if r.refused.is_empty() {
        return;
    }
    let mut l = vec![];
    for x in &r.refused {
        tracing::warn!(mesh = %a.org, library = %a.library, name = %x.name, version = x.version, error = %x.error, "the organization's catalog didn't take a version");
        l.push(json!({ "name": x.name, "version": x.version, "error": x.error }));
    }
    let _ = inner.store.record_event(
        crate::servicing::NODE_AGENT,
        "catalog_refused",
        json!({ "mesh": a.org, "library": a.library, "refused": l }),
    );
    let l: Vec<_> = r
        .refused
        .iter()
        .map(|x| (x.name.as_str(), x.version, x.error.as_str()))
        .collect();
    if let Some(body) = entries_said(&l) {
        tell(inner, a, who, &body);
    }
}

/// What a person reads about versions the catalog didn't take. A withdrawal
/// of a version it never listed needs nothing from them: agents don't get
/// that version anyway.
fn entries_said(l: &[(&str, u32, &str)]) -> Option<String> {
    let mut said: Vec<String> = l
        .iter()
        .filter(|x| x.2 != "unknown_version")
        .map(|(name, version, error)| match *error {
            "other_hash" => format!(
                "The catalog already lists another text as {name} version {version}. Publish yours as a new version."
            ),
            "bad_entry" => format!("The controller can't read the entry for {name} version {version}."),
            e => format!("{name} version {version}: {e}."),
        })
        .collect();
    let more = said.len().saturating_sub(3);
    said.truncate(3);
    if more > 0 {
        said.push(format!("And {more} more."));
    }
    (!said.is_empty()).then(|| said.join(" "))
}

/// Tell the node's owner that the organization didn't take what they
/// published or withdrew here.
fn tell(inner: &Arc<NodeInner>, a: &Ask, who: &str, body: &str) {
    let name = inner
        .store
        .boards(false)
        .ok()
        .and_then(|l| l.into_iter().find(|b| b.id == a.library))
        .map_or_else(|| "a library".into(), |b| b.name);
    crate::notify::raise(
        inner,
        "",
        "catalog",
        &format!("{who} didn't take a change to {name}"),
        Some(body),
        Some(&format!("/library/{}", a.library)),
    );
}

fn failed(inner: &Arc<NodeInner>, dir: &Path, a: &Ask, who: &str, e: &anyhow::Error) {
    let text = format!("{e:#}");
    if let Some(s) = again_after(e) {
        tracing::warn!(mesh = %a.org, library = %a.library, error = %text, wait = s, "couldn't ask for the catalog; trying again");
        let mut t = not_before().lock().unwrap();
        t.insert(a.org.clone(), now_secs() + s);
        return;
    }
    settle(dir, a);
    // No such route (a controller from before catalogs), or the
    // organization doesn't sign any. Its libraries have none, so nothing is
    // checked, and the next request carries everything again.
    let none = grove::refusal(e).is_some_and(|r| {
        r.code == "catalog_off" || (matches!(r.status, 404 | 405) && r.code == "refused")
    });
    if none {
        tracing::debug!(mesh = %a.org, "the organization keeps no catalogs");
        return;
    }
    tracing::warn!(mesh = %a.org, library = %a.library, error = %text, "the organization's controller refused a request for the catalog");
    let _ = inner.store.record_event(
        crate::servicing::NODE_AGENT,
        "catalog_refused",
        json!({ "mesh": a.org, "library": a.library, "message": text }),
    );
    tell(inner, a, who, &text);
}

fn settle(dir: &Path, a: &Ask) {
    let _one = asks_lock();
    let mut l = asks_of(dir);
    take_from(&mut l, a);
    if let Err(e) = keep(dir, &l) {
        tracing::warn!(error = %e, "couldn't keep what waits for the catalog");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aspen_wire::catalog::{Entry, Listed};
    use aspen_wire::identity::{Issuer, IssuerStatement, MeshRoot, NodeIdentity};

    fn org() -> (Vec<u8>, Issuer, Vec<Signed>) {
        let root = MeshRoot::create("contoso");
        // Any new ed25519 key: a node's identity has one.
        let id = NodeIdentity::create("issuer");
        let secret: [u8; 32] = id.ed_secret.clone().try_into().unwrap();
        let st = IssuerStatement::ed25519(&id.ed_public, &["catalog"], 0, u64::MAX / 2).unwrap();
        let signed = root.vouch(&st).unwrap();
        let key = Issuer::new(&secret, &st.id, "contoso", &root.root_public)
            .unwrap()
            .with_statement(signed.clone());
        (root.root_public.clone(), key, vec![signed])
    }

    fn doc(key: &Issuer, lib: &str, serial: u64) -> Signed {
        key.sign_catalog(&Catalog {
            v: 1,
            org: "contoso".into(),
            collection: lib.into(),
            serial,
            issued_at: 1,
            standards: vec![Entry {
                name: "a".into(),
                versions: vec![Listed {
                    version: 1,
                    hash: "h".into(),
                    withdrawn: false,
                }],
            }],
            ..Default::default()
        })
        .unwrap()
    }

    #[test]
    fn the_highest_serial_of_each_library_is_kept() {
        let ((root, key, st), d) = (org(), tempfile::tempdir().unwrap());
        let d = d.path();
        let take = |s: &Signed| take(d, "contoso", &root, &st, s);
        assert!(take(&doc(&key, "x", 7)).unwrap());
        assert!(!take(&doc(&key, "x", 7)).unwrap());
        assert!(!take(&doc(&key, "x", 6)).unwrap());
        assert!(take(&doc(&key, "y", 1)).unwrap());
        assert!(take(&doc(&key, "x", 900)).unwrap());
        assert_eq!(read(d, "contoso", &root).docs.len(), 2);
        // Another organization's key, and another root of the same name.
        let (root2, key2, _) = org();
        assert!(take(&doc(&key2, "x", 999)).is_err());
        assert!(read(d, "contoso", &root2).docs.is_empty());
        forget(d, "contoso");
        assert!(read(d, "contoso", &root).docs.is_empty());
    }

    #[test]
    fn what_waits_is_sent_in_parts_and_loses_nothing() {
        let one = |add: &[(&str, u32)], withdraw: &[(&str, u32)]| Ask {
            org: "contoso".into(),
            library: "x".into(),
            add: add.iter().map(|(n, v)| ((*n).to_owned(), *v)).collect(),
            withdraw: withdraw
                .iter()
                .map(|(n, v)| ((*n).to_owned(), *v))
                .collect(),
        };
        let mut l = vec![];
        add_to(&mut l, &one(&[("a", 1)], &[]));
        add_to(&mut l, &one(&[("a", 1), ("b", 1)], &[("a", 1)]));
        assert_eq!(l, [one(&[("a", 1), ("b", 1)], &[("a", 1)])]);
        // `b` came after the request for `a` was made.
        take_from(&mut l, &one(&[("a", 1)], &[("a", 1)]));
        assert_eq!(l, [one(&[("b", 1)], &[])]);
        take_from(&mut l, &one(&[("b", 1)], &[]));
        assert!(l.is_empty());

        let many: Vec<(String, u32)> = (0..250).map(|n| (format!("p{n:03}"), 1)).collect();
        let mut l = vec![Ask {
            add: many,
            ..one(&[], &[])
        }];
        let mut sizes = vec![];
        while let Some(a) = l.first().cloned() {
            let p = part(&a);
            sizes.push(p.add.len());
            take_from(&mut l, &p);
        }
        assert_eq!(sizes, [100, 100, 50]);
    }

    fn version(name: &str, version: u32, withdrawn: bool) -> Version {
        let mark = json!({ "at": 1.0, "by": { "person": "p", "name": "P", "node": "n" } });
        serde_json::from_value(json!({
            "library": "lib", "name": name, "version": version, "hash": format!("h{version}"),
            "title": name, "description": "", "files": [], "at": 1.0,
            "by": { "person": "p", "name": "P", "node": "n" },
            "withdrawn": withdrawn.then_some(mark),
        }))
        .unwrap()
    }

    #[test]
    fn a_console_asks_only_for_what_the_organizations_machine_gave_it() {
        assert_eq!(who_asks(true, true, false), Asks::Node);
        assert_eq!(who_asks(false, true, true), Asks::Console);
        assert_eq!(who_asks(false, true, false), Asks::Nobody);
        assert_eq!(who_asks(false, false, true), Asks::Nobody);
    }

    #[test]
    fn a_consoles_first_request_carries_every_version() {
        let mut rows: Vec<_> = (1..=120).map(|v| version("a", v, v == 3)).collect();
        rows.push(version("b", 1, false));
        let new = || Ask {
            org: "contoso".into(),
            library: "lib".into(),
            add: vec![("b".into(), 1)],
            withdraw: vec![],
        };
        let mut first = new();
        complete(&mut first, &rows, false);
        let l = bodies(first, &rows);
        let names = |b: &Value| b["add"].as_array().unwrap().len();
        assert_eq!(l.iter().map(names).collect::<Vec<_>>(), [100, 20]);
        assert_eq!(l[0]["collection"], "lib");
        let mut later = new();
        complete(&mut later, &rows, true);
        let l = bodies(later, &rows);
        assert_eq!(
            l,
            [json!({ "collection": "lib", "withdraw": [],
                "add": [{ "name": "b", "version": 1, "hash": "h1" }] })]
        );
    }

    #[test]
    fn asking_again_covers_a_withdrawal_that_the_catalog_missed() {
        let rows = [
            version("a", 1, true),
            version("a", 2, false),
            version("a", 3, false),
            version("a", 4, true),
        ];
        let (add, withdraw) = unsaid(&rows, |v| {
            Some(match v.version {
                1 | 2 => Says::Listed,
                3 => Says::Missing,
                _ => Says::Withdrawn,
            })
        });
        assert_eq!(add, [("a".to_string(), 3)]);
        assert_eq!(withdraw, [("a".to_string(), 1)]);
    }

    #[test]
    fn a_person_hears_of_the_versions_they_can_do_something_about() {
        assert_eq!(entries_said(&[("a", 1, "unknown_version")]), None);
        let one = entries_said(&[("a", 1, "unknown_version"), ("b", 2, "other_hash")]).unwrap();
        assert!(
            one.contains("b version 2") && !one.contains("a version 1"),
            "{one}"
        );
        let l: Vec<_> = (1..=5).map(|v| ("a", v, "bad_entry")).collect();
        let many = entries_said(&l).unwrap();
        assert!(many.ends_with("And 2 more."), "{many}");
    }

    #[test]
    fn a_refusal_that_wont_change_isnt_asked_again() {
        let e = |status, code: &str| {
            anyhow::Error::from(grove::Refusal {
                status,
                code: code.into(),
                message: String::new(),
                retry_after: None,
            })
        };
        assert!(again_after(&anyhow!("couldn't reach the controller")).is_some());
        assert!(again_after(&e(503, "no_issuer")).is_some());
        assert!(again_after(&e(429, "slow_down")).is_some());
        assert!(again_after(&e(403, "needs_sign_in")).is_some());
        for (s, c) in [
            (404, "refused"),
            (409, "catalog_off"),
            (403, "not_steward"),
            (404, "unknown_collection"),
            (403, "archived"),
        ] {
            assert!(again_after(&e(s, c)).is_none(), "{c}");
        }
    }
}
