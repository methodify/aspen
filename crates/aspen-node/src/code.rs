//! A project's code (w-c36d; docs/CODE.md): the parts it has, and reading
//! one on the machine of someone who has it.
//!
//! The project's record lists the parts and the machines that offer one
//! (`Board.code`). It reaches every member, and permits nothing. What
//! permits a read is a row on the machine that has the folder
//! (`code_permits`), which its person makes and which never leaves it. That
//! machine decides, for every read ([`read`]): who asks comes from the
//! asker's certificate, and what they may do from the project's role list.
//!
//! Agents read with the `source_` tools (sources.rs), which find the parts
//! of their projects here.

use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{anyhow, bail, Result};
use serde_json::{json, Value};

use crate::asking::Asker;
use crate::authz::{About, Cap};
use crate::node::NodeInner;
use crate::sources::{bare_url, Tree};
use crate::store::Board;

const NAME_MAX: usize = 60;
const TEXT_MAX: usize = 300;
/// The most parts a project lists, and paths a person leaves out.
const PARTS_MAX: usize = 60;
const OUT_MAX: usize = 500;
/// How many files the dialog lists before a person allows a folder.
const SHOWN: usize = 5000;
const MESH_TIMEOUT: Duration = Duration::from_secs(10);

fn s<'a>(v: &'a Value, k: &str) -> &'a str {
    v.get(k).and_then(|x| x.as_str()).unwrap_or("").trim()
}

// ---------------------------------------------------------------- the list

fn live(b: &Board) -> impl Iterator<Item = &Value> {
    b.code
        .as_ref()
        .and_then(|a| a.as_array())
        .into_iter()
        .flatten()
        .filter(|e| e["removed"] != true)
}

/// The parts, by name.
pub fn parts(b: &Board) -> Vec<Value> {
    let mut l: Vec<Value> = live(b).filter(|e| s(e, "of").is_empty()).cloned().collect();
    l.sort_by_key(|p| (s(p, "name").to_lowercase(), s(p, "id").to_owned()));
    l
}

/// The machines that offer part `id`.
fn places(b: &Board, id: &str) -> Vec<Value> {
    live(b).filter(|e| s(e, "of") == id).cloned().collect()
}

/// Whether a peer may make this change to an entry (merging, federation.rs).
/// Whoever administers the project changes the parts. A machine is offered,
/// and taken back, by its own person.
pub fn entry_allowed(
    new: &Value,
    held: Option<&Value>,
    sender: &str,
    is_senders: &dyn Fn(&str) -> bool,
    may_join: bool,
    may_admin: bool,
) -> bool {
    if may_admin {
        return true;
    }
    let own = |e: &Value| {
        !s(e, "of").is_empty()
            && s(e, "id") == place_id(s(e, "of"), s(e, "node"))
            && s(e, "person") == sender
            && is_senders(s(e, "node"))
    };
    own(new) && held.is_none_or(own) && (may_join || new["removed"] == true)
}

fn place_id(part: &str, node: &str) -> String {
    format!("{part}@{node}")
}

fn write(inner: &Arc<NodeInner>, b: &Board, mut entries: Vec<Value>) -> Result<()> {
    for e in &mut entries {
        e["edited"] = json!(inner.store.hlc_now());
    }
    crate::boards::put_back(inner, &json!({ "id": b.id, "code": entries }))?;
    crate::federation::broadcast_roster(inner);
    Ok(())
}

fn project(inner: &Arc<NodeInner>, id: &str) -> Result<Board> {
    crate::boards::find(inner, id)
        .filter(|b| !b.deleted)
        .ok_or_else(|| anyhow!("no such project here"))
}

fn part(b: &Board, id: &str) -> Result<Value> {
    parts(b)
        .into_iter()
        .find(|p| s(p, "id") == id)
        .ok_or_else(|| anyhow!("“{}” doesn't list that part of the code any more", b.name))
}

fn may(inner: &NodeInner, c: &crate::caller::Caller, cap: Cap, project: &str) -> Result<()> {
    crate::authz::allowed_about(
        inner,
        crate::authz::ctl_need(cap),
        c,
        &About::project(project),
    )
    .map_err(|e| anyhow!("{e}"))
}

fn line(v: &Value, k: &str, most: usize) -> Result<String> {
    let t = s(v, k).split_whitespace().collect::<Vec<_>>().join(" ");
    if t.chars().count() > most {
        bail!("that text is longer than {most} characters");
    }
    Ok(t)
}

/// Add a part, or change one that has the `id`. `body`: `{id?, name, what,
/// kept, origin?}`. The route checked `project.admin`.
pub fn put_part(inner: &Arc<NodeInner>, b: &Board, body: &Value) -> Result<Value> {
    let all = parts(b);
    let name = line(body, "name", NAME_MAX)?;
    if name.is_empty() {
        bail!("give the part a name");
    }
    let id = s(body, "id");
    if all
        .iter()
        .any(|p| s(p, "id") != id && s(p, "name").eq_ignore_ascii_case(&name))
    {
        bail!("“{}” has a part named {name:?}", b.name);
    }
    let mut e = if id.is_empty() {
        if all.len() >= PARTS_MAX {
            bail!("a project lists {PARTS_MAX} parts at most");
        }
        let n = aspen_wire::random::<6>()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>();
        json!({
            "id": format!("c-{n}"), "at": crate::store::now_epoch(),
            "origin": line(body, "origin", TEXT_MAX)?,
        })
    } else {
        part(b, id)?
    };
    e["name"] = json!(name);
    e["what"] = json!(line(body, "what", TEXT_MAX)?);
    e["kept"] = json!(line(body, "kept", TEXT_MAX)?);
    e["by"] = json!(crate::caller::by(inner).name);
    let id = e["id"].clone();
    write(inner, b, vec![e])?;
    Ok(json!({ "ok": true, "id": id }))
}

/// Take a part off, with the machines that offer it, or one such machine.
/// The route checked `project.admin`.
pub fn remove(inner: &Arc<NodeInner>, b: &Board, id: &str) -> Result<Value> {
    let gone: Vec<Value> = live(b)
        .filter(|e| s(e, "id") == id || s(e, "of") == id)
        .cloned()
        .map(|mut e| {
            e["removed"] = json!(true);
            e
        })
        .collect();
    if gone.is_empty() {
        bail!("“{}” doesn't list that", b.name);
    }
    write(inner, b, gone)?;
    tidy(inner);
    Ok(json!({ "ok": true }))
}

/// Make what the record says of this machine and what its person permits
/// agree: an offer with no permission behind it goes, and so does a
/// permission for a part that was taken off.
pub fn tidy(inner: &Arc<NodeInner>) {
    let me = inner.node_name();
    let boards = inner.store.boards(false).unwrap_or_default();
    for b in &boards {
        let gone: Vec<Value> = live(b)
            .filter(|e| s(e, "node") == me && !s(e, "of").is_empty())
            .filter(|e| inner.store.code_permit(&b.id, s(e, "of")).is_none())
            .cloned()
            .map(|mut e| {
                e["removed"] = json!(true);
                e
            })
            .collect();
        if !gone.is_empty() {
            if let Err(e) = write(inner, b, gone) {
                tracing::warn!(project = %b.id, error = %e, "couldn't take this machine off a project's code");
            }
        }
    }
    for (project, id) in inner.store.code_permits().unwrap_or_default() {
        let removed = boards
            .iter()
            .filter(|b| b.id == project)
            .flat_map(|b| b.code.as_ref().and_then(|c| c.as_array()))
            .flatten()
            .any(|e| s(e, "id") == id && e["removed"] == true);
        if removed {
            let _ = inner.store.drop_code_permit(&project, &id);
        }
    }
}

// ------------------------------------------------ this machine's person's yes

/// Why no folder that holds this one may be read.
fn folder_refused(inner: &NodeInner, path: &Path) -> Option<String> {
    crate::asking::folder_holds(inner, path)
        .map(|what| format!("this folder holds {what}. Choose a folder inside it"))
}

fn folder(inner: &NodeInner, path: &str) -> Result<std::path::PathBuf> {
    let p = Path::new(path);
    if !p.is_absolute() {
        bail!("give the folder's full path");
    }
    if !p.is_dir() {
        bail!("{} has no folder {path}", inner.node_name());
    }
    if let Some(why) = folder_refused(inner, p) {
        bail!("{why}");
    }
    Ok(p.to_owned())
}

/// The paths a person leaves out: files, folders, or patterns.
fn left_out(body: &Value) -> Result<Vec<String>> {
    let list = match body.get("leave_out") {
        None | Some(Value::Null) => vec![],
        Some(v) => serde_json::from_value::<Vec<String>>(v.clone())
            .map_err(|_| anyhow!("'leave_out' is a list of paths"))?,
    };
    if list.len() > OUT_MAX {
        bail!("you can leave out {OUT_MAX} paths at most; name a folder that holds several");
    }
    let mut out = Vec::new();
    for p in list {
        let t = p.trim().replace('\\', "/");
        let t = t.trim_start_matches("./").trim_end_matches('/').to_owned();
        if t.is_empty() {
            continue;
        }
        // A path that matches nothing would leave its file readable.
        if t.starts_with('/') || t.contains(':') || t.split('/').any(|x| x == "..") {
            bail!("{p:?} isn't a path inside the folder");
        }
        if !out.contains(&t) {
            out.push(t);
        }
    }
    Ok(out)
}

/// What the project's people could read in a folder, for its person to look
/// at first: `{path, leave_out}`.
async fn look(inner: &Arc<NodeInner>, body: &Value) -> Result<Value> {
    let root = folder(inner, s(body, "path"))?;
    let out = left_out(body)?;
    tokio::task::spawn_blocking(move || {
        let t = Tree::open_without(&root, &out)?;
        let files = t.files();
        Ok(json!({
            "git": t.git, "origin": t.origin(), "count": files.len(),
            "secrets": t.left_out, "left_out": t.by_person,
            "files": &files[..files.len().min(SHOWN)],
            "check": t.to_check(),
        }))
    })
    .await?
}

/// Let the project read a folder of this machine as one of its parts:
/// `{project, part, path, leave_out?}`. By the machine's person.
fn allow(inner: &Arc<NodeInner>, body: &Value) -> Result<Value> {
    let b = project(inner, s(body, "project"))?;
    let p = part(&b, s(body, "part"))?;
    let c = crate::caller::current().unwrap_or_else(|| crate::caller::local(inner));
    may(inner, &c, Cap::AgentJoin, &b.id)?;
    let mesh = crate::boards::mesh_of(inner, &b);
    if let Some(org) = crate::terms::code_reads_off(inner, &mesh) {
        bail!("{org} doesn't let its machines show code to other people's agents");
    }
    let path = folder(inner, s(body, "path"))?;
    let out = left_out(body)?;
    let (me, id) = (inner.node_name(), s(&p, "id").to_owned());
    let path = path
        .to_str()
        .ok_or_else(|| anyhow!("the folder's name isn't text that Aspen can keep"))?;
    inner.store.set_code_permit(&b.id, &id, path, &out)?;
    if !places(&b, &id).iter().any(|e| s(e, "node") == me) {
        let person = crate::holders::me(inner, &mesh);
        let name = inner
            .mesh()
            .and_then(|m| m.cert_for(&mesh))
            .and_then(|c| c.body())
            .and_then(|b| b.person)
            .map(|p| p.name)
            .unwrap_or_else(|| crate::caller::owner_name(inner));
        let e = json!({
            "id": place_id(&id, &me), "of": id, "node": me,
            "person": crate::boards::holder_key(&person), "person_name": name,
            "at": crate::store::now_epoch(),
        });
        write(inner, &b, vec![e])?;
    }
    Ok(json!({ "ok": true }))
}

/// Take the permission back: `{project, part}`. The next read is refused.
fn stop(inner: &Arc<NodeInner>, body: &Value) -> Result<Value> {
    let (id, part) = (s(body, "project"), s(body, "part"));
    inner.store.drop_code_permit(id, part)?;
    if let Ok(b) = project(inner, id) {
        let me = inner.node_name();
        let gone: Vec<Value> = places(&b, part)
            .into_iter()
            .filter(|e| s(e, "node") == me)
            .map(|mut e| {
                e["removed"] = json!(true);
                e
            })
            .collect();
        if !gone.is_empty() {
            write(inner, &b, gone)?;
        }
    }
    Ok(json!({ "ok": true }))
}

// ------------------------------------------------------------- the ops

/// The ops about a project's code, on the node they were sent to.
pub async fn serve(inner: &Arc<NodeInner>, op: &str, body: &Value) -> Result<Value> {
    match op {
        "project_code" => state(inner, s(body, "project")).await,
        "project_code_read" => read(inner, body).await,
        "project_code_read_for" => read_for(inner, body).await,
        "code_look" => look(inner, body).await,
        "code_allow" => allow(inner, body),
        "code_stop" => stop(inner, body),
        "code_reads" => {
            let id = s(body, "project");
            Ok(json!({ "reads": inner.store.code_reads(id, 300)? }))
        }
        other => bail!("unknown remote op {other:?}"),
    }
}

/// A read by an agent: `{project, part, by, what, ...}`, `what` being one of
/// `about`, `search`, `read`, and `log` (sources.rs). From this machine's
/// person's own agents it needs only the permission.
pub async fn read(inner: &Arc<NodeInner>, body: &Value) -> Result<Value> {
    let b = project(inner, s(body, "project")).map_err(|e| anyhow!("refused: {e}"))?;
    let own = crate::caller::current().is_none_or(|c| c.owner);
    let who = if own {
        None
    } else {
        Some(caller_reads(inner, &b, body)?)
    };
    read_as(inner, &b, body, who, None).await
}

const READING: &str = "reading its code";

/// The person at the other end of the link, and why their role doesn't let
/// them read the code, if so.
fn caller_reads(inner: &NodeInner, b: &Board, body: &Value) -> Result<(Asker, Option<String>)> {
    crate::asking::asker_for(inner, b, s(body, "by"), Cap::CodeRead, READING)
        .map_err(|e| anyhow!("refused: {e}"))
}

/// The op `project_code_read_for`: a read for a side copy that answers
/// another person (copytools.rs). `{project, part | pin, sub, by, for:
/// {person, by}, what, ...}`, from the node where the copy runs.
///
/// The link's certificate names the copy's person and says nothing of the
/// asker, whom that node names. So both must be allowed to read the code, by
/// the role list held here: naming someone can only narrow what the copy's
/// person could read anyway. An older node doesn't know this op. It would
/// take the name for nothing, and check one person only.
pub async fn read_for(inner: &Arc<NodeInner>, body: &Value) -> Result<Value> {
    let b = project(inner, s(body, "project")).map_err(|e| anyhow!("refused: {e}"))?;
    let c = crate::caller::current().ok_or_else(|| anyhow!("refused: it comes over a link"))?;
    let (person, copy) = if c.owner {
        // Another machine of this one's person.
        may(inner, &c, Cap::CodeRead, &b.id).map_err(|e| anyhow!("refused: {e}"))?;
        (None, s(body, "by").to_owned())
    } else {
        let (a, why) = caller_reads(inner, &b, body)?;
        if let Some(why) = why {
            bail!("refused: {why}");
        }
        (Some(a.name), a.by)
    };
    let f = &body["for"];
    let (id, mesh) = (s(f, "person").to_owned(), inner.mesh());
    let member = mesh
        .as_ref()
        .and_then(|m| m.role_list(&b.id))
        .and_then(|l| l.members.iter().find(|m| m.person == id).cloned());
    let owner = mesh.as_ref().is_some_and(|m| {
        crate::boards::mesh_of(inner, &b) == m.mesh_name() && m.is_mesh_owner(&id)
    });
    if id.is_empty() || (member.is_none() && !owner) {
        bail!(
            "refused: the person who asks has no role on \u{201c}{}\u{201d}",
            b.name
        );
    }
    let a = Asker {
        name: member
            .as_ref()
            .map(|m| m.name.clone())
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| id.clone()),
        role: member.map_or_else(|| "owner".into(), |m| m.role),
        node: c.node.clone(),
        by: s(f, "by").to_owned(),
        id,
    };
    let as_asker = crate::caller::Caller {
        owner: false,
        mesh_owner: owner,
        local: false,
        console: None,
        admin: false,
        serial: None,
        name: a.name.clone(),
        person: Some(aspen_wire::identity::Person {
            id: a.id.clone(),
            name: a.name.clone(),
        }),
        node: c.node,
    };
    let why = may(inner, &as_asker, Cap::CodeRead, &b.id).err().map(|_| {
        format!(
            "{}'s role on \u{201c}{}\u{201d}, {}, doesn't allow {READING}",
            a.name, b.name, a.role
        )
    });
    let via = Through { copy, person };
    read_as(inner, &b, body, Some((a, why)), Some(via)).await
}

/// The side copy that read for someone.
struct Through {
    copy: String,
    /// Its person, unless that's this machine's.
    person: Option<String>,
}

/// The part that a pin on this machine lies in, and its path there. A pin
/// outside what the project may read here is refused.
fn pinned(inner: &Arc<NodeInner>, b: &Board, id: &str, sub: &str) -> Result<(Value, String)> {
    let me = inner.node_name();
    let pin = crate::pins::find(b, id)
        .filter(|p| s(p, "node") == me)
        .ok_or_else(|| anyhow!("\u{201c}{}\u{201d} has no pin {id:?} on {me}", b.name))?;
    let rel = [s(&pin, "path"), sub]
        .iter()
        .filter(|x| !x.is_empty())
        .copied()
        .collect::<Vec<_>>()
        .join("/");
    // The shared folder's path is resolved, so the pin's is too: a link, or a
    // short name on Windows, is the same folder.
    let repo = crate::node::normalize_repo(Path::new(s(&pin, "repo")));
    let at = crate::pins::join(&repo.to_string_lossy(), &rel);
    parts(b)
        .into_iter()
        .filter(|p| places(b, s(p, "id")).iter().any(|e| s(e, "node") == me))
        .find_map(|p| {
            let (root, _) = inner.store.code_permit(&b.id, s(&p, "id"))?;
            let root = crate::node::normalize_repo(&root);
            let path = crate::pins::relative(&root.to_string_lossy(), &at)?;
            Some((p, path))
        })
        .ok_or_else(|| {
            anyhow!(
                "the pin isn't in code that {me}'s person shares with \u{201c}{}\u{201d}, and a side \
                 copy reads no other pin",
                b.name
            )
        })
}

/// `who` reads: nobody for this machine's own person's agents.
async fn read_as(
    inner: &Arc<NodeInner>,
    b: &Board,
    body: &Value,
    who: Option<(Asker, Option<String>)>,
    through: Option<Through>,
) -> Result<Value> {
    let own = who.is_none();
    let mut body = body.clone();
    // Of a refusal before the part is known, the record has the pin.
    let p = match s(&body, "pin") {
        "" => part(b, s(&body, "part")).map_err(|e| anyhow!("refused: {e}"))?,
        pin => match pinned(inner, b, pin, s(&body, "sub")) {
            // Who may not read the code isn't told where a pin lies.
            _ if who.as_ref().is_some_and(|(_, why)| why.is_some()) => {
                json!({ "id": "", "name": format!("pin:{pin}") })
            }
            Ok((p, path)) => {
                body["path"] = json!(path);
                p
            }
            Err(e) => bail!("refused: {e}"),
        },
    };
    let body = &body;
    let id = s(&p, "id").to_owned();
    let what = s(body, "what").to_owned();
    let note = |refused: Option<&str>| {
        let Some((a, _)) = &who else { return };
        let mut rec = json!({
            "ts": crate::store::now_epoch(), "part": p["name"], "person_name": a.name, "role": a.role,
            "by": a.by, "what": what, "path": s(body, "path"), "refused": refused,
        });
        if let Some(t) = &through {
            rec["copy"] = json!(t.copy);
            rec["copy_person"] = json!(t.person);
        }
        if let Err(e) = inner.store.record_code_read(&b.id, &id, &rec) {
            tracing::warn!(project = %b.id, error = %e, "a read of a project's code wasn't kept");
        }
    };
    let refuse = |why: String| {
        note(Some(&why));
        anyhow!("refused: {why}")
    };
    if let Some((_, Some(why))) = &who {
        return Err(refuse(why.clone()));
    }
    let mesh = crate::boards::mesh_of(inner, b);
    if let Some(org) = crate::terms::code_reads_off(inner, &mesh).filter(|_| !own) {
        return Err(refuse(format!(
            "{org} doesn't let its machines show code to other people's agents"
        )));
    }
    let me = inner.node_name();
    let offered = places(b, &id).iter().any(|e| s(e, "node") == me);
    let Some((root, out)) = inner.store.code_permit(&b.id, &id).filter(|_| offered) else {
        return Err(refuse(format!(
            "the person of {me} doesn't let “{}” read {:?} there",
            b.name,
            s(&p, "name")
        )));
    };
    if let Some(why) = folder_refused(inner, &root) {
        return Err(refuse(why));
    }
    // A whole file by its commit is for a library's own drafts: it could be
    // one that is left out here.
    if !matches!(what.as_str(), "about" | "search" | "read" | "log") {
        return Err(refuse(format!("unknown question {what:?} about the code")));
    }
    let ask = body.clone();
    let got = tokio::task::spawn_blocking(move || {
        let t = Tree::open_without(&root, &out)?;
        // The history of a file that isn't shown would name it.
        if s(&ask, "what") == "log" && !t.shows(s(&ask, "path"))? {
            bail!(
                "no file or folder {:?} is there now, or it's left out",
                s(&ask, "path")
            );
        }
        t.answer(&ask)
    })
    .await
    .map_err(anyhow::Error::from)
    .and_then(|r| r);
    match &got {
        Ok(_) => note(None),
        Err(e) => note(Some(&format!("{e:#}"))),
    }
    got
}

/// What this machine knows of a project's code: the parts its person lets
/// the project read, and the folders of the project's agents here, which
/// the project could list. The paths are for its person, and where a folder
/// comes from for them and whoever changes the list.
async fn state(inner: &Arc<NodeInner>, id: &str) -> Result<Value> {
    let c = crate::caller::current().unwrap_or_else(|| crate::caller::local(inner));
    let mut permits = serde_json::Map::new();
    for (project, part) in inner.store.code_permits()? {
        if project != id {
            continue;
        }
        let Some((path, out)) = inner.store.code_permit(&project, &part) else {
            continue;
        };
        permits.insert(
            part,
            match c.owner {
                true => json!({ "path": path, "leave_out": out }),
                false => json!({}),
            },
        );
    }
    let mut folders = Vec::new();
    if c.owner || may(inner, &c, Cap::ProjectAdmin, id).is_ok() {
        for a in inner.store.agents()? {
            if crate::projects::of_agent(inner, &a.name)
                .iter()
                .any(|b| b.id == id)
            {
                folders.push((a.name, a.repo));
            }
        }
    }
    let owner = c.owner;
    let folders = tokio::task::spawn_blocking(move || {
        folders
            .into_iter()
            .map(|(agent, repo)| {
                let git = |a: &[&str]| crate::changes::git_ok(&repo, a).ok();
                let is_git = git(&["rev-parse", "--git-dir"]).is_some();
                let origin = git(&["remote", "get-url", "origin"]).map(|o| bare_url(o.trim()));
                json!({
                    "agent": agent, "git": is_git, "origin": origin,
                    "path": owner.then(|| repo.to_string_lossy().into_owned()),
                })
            })
            .collect::<Vec<_>>()
    })
    .await?;
    Ok(json!({ "permits": permits, "folders": folders }))
}

/// One form for the addresses of one repository: `github.com/org/name`.
/// None for a folder on one machine, which says nothing about another's.
fn same_origin(o: &str) -> Option<String> {
    let o = o.trim();
    let (host, path) = match o.split_once("://") {
        Some(("file", _)) => return None,
        Some((_, rest)) => rest.split_once('/')?,
        // git@host:org/name. One letter is a Windows drive.
        None => o
            .split_once(':')
            .filter(|(h, _)| h.len() > 1 && !h.contains(['/', '\\']))?,
    };
    let host = host.rsplit('@').next().unwrap_or(host);
    let host = host.split(':').next().unwrap_or(host);
    let path = path.trim_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    Some(format!("{host}/{path}").to_lowercase())
}

/// The project's code for the console.
pub async fn report(inner: &Arc<NodeInner>, b: &Board) -> Result<Value> {
    let me = inner.node_name();
    let mesh = inner.mesh();
    let c = crate::caller::current().unwrap_or_else(|| crate::caller::local(inner));
    let own = |n: &str| {
        n == me
            || mesh
                .as_ref()
                .is_some_and(|m| m.peer_cert(n).is_some_and(|c| m.whose(&c) == Some("you")))
    };
    let mut nodes: Vec<String> = live(b)
        .map(|e| s(e, "node").to_owned())
        .chain(
            crate::store::live_agents(b.agents.as_ref())
                .iter()
                .filter_map(|a| a.rsplit_once('@').map(|(_, n)| n.to_owned())),
        )
        .filter(|n| !n.is_empty() && *n != me)
        .collect();
    nodes.sort();
    nodes.dedup();
    let asks = nodes.into_iter().filter_map(|n| {
        let m = mesh.clone().filter(|m| m.link_up(&n))?;
        let body = json!({ "project": b.id });
        Some(async move {
            let r = m
                .api_call(&n, "project_code", "", body, MESH_TIMEOUT)
                .await
                .ok();
            (n, r)
        })
    });
    let mut said: HashMap<String, Option<Value>> = futures_util::future::join_all(asks)
        .await
        .into_iter()
        .collect();
    said.insert(me.clone(), Some(state(inner, &b.id).await?));

    let all = parts(b);
    let shown: Vec<Value> = all
        .iter()
        .map(|p| {
            let id = s(p, "id");
            let at: Vec<Value> = places(b, id)
                .iter()
                .map(|e| {
                    let node = s(e, "node");
                    let mine = own(node);
                    let up = node == me || mesh.as_ref().is_some_and(|m| m.link_up(node));
                    let its = said.get(node).and_then(|r| r.as_ref());
                    let name = mesh
                        .as_ref()
                        .and_then(|m| m.person_of(node))
                        .map(|p| p.name)
                        .unwrap_or_else(|| s(e, "person_name").to_owned());
                    json!({
                        "id": e["id"], "node": node, "person_name": name, "mine": mine, "up": up,
                        "starts": !up && mesh.as_ref().is_some_and(|m| !m.wake_relays(node).is_empty()),
                        "holds": its.map(|v| v["permits"][id].is_object()),
                        "path": its.map(|v| v["permits"][id]["path"].clone()),
                        "leave_out": its.map(|v| v["permits"][id]["leave_out"].clone()),
                    })
                })
                .collect();
            json!({ "id": id, "name": p["name"], "what": p["what"], "kept": p["kept"], "places": at })
        })
        .collect();

    let admin = may(inner, &c, Cap::ProjectAdmin, &b.id).is_ok();
    let mut mine: Vec<String> = mesh.as_ref().map(|m| m.up_nodes()).unwrap_or_default();
    mine.retain(|n| own(n));
    mine.insert(0, me.clone());
    let of = crate::boards::mesh_of(inner, b);
    Ok(json!({
        "parts": shown,
        "found": if admin { found(&all, &said) } else { vec![] },
        // The folders of this person's agents, to start the dialog with.
        "folders": said.iter().filter(|(n, _)| own(n)).flat_map(|(n, r)| {
            let l = r.as_ref().and_then(|v| v["folders"].as_array()).cloned().unwrap_or_default();
            let n = n.clone();
            l.into_iter().map(move |f| json!({
                "node": n, "agent": f["agent"], "path": f["path"],
                "key": key(&f, &n),
            }))
        }).collect::<Vec<_>>(),
        "nodes": mine,
        "admin": admin,
        "may_offer": c.owner && may(inner, &c, Cap::AgentJoin, &b.id).is_ok(),
        "may_read": may(inner, &c, Cap::CodeRead, &b.id).is_ok(),
        "off": crate::terms::code_reads_off(inner, &of).is_some(),
    }))
}

/// What tells one body of code from another: its repository's address, or
/// for a folder with none the machine and the agent's repository there.
fn key(folder: &Value, node: &str) -> String {
    same_origin(s(folder, "origin"))
        .unwrap_or_else(|| format!("{}@{node}", repo_of(s(folder, "agent"))))
}

fn repo_of(agent: &str) -> &str {
    crate::addr::repo_of(agent).unwrap_or(agent)
}

/// The team's folders that no part stands for: one entry for all the clones
/// of a repository.
fn found(parts: &[Value], said: &HashMap<String, Option<Value>>) -> Vec<Value> {
    let mut m: BTreeMap<String, (bool, Vec<String>, String)> = BTreeMap::new();
    for (node, r) in said {
        for f in r
            .iter()
            .flat_map(|v| v["folders"].as_array().into_iter().flatten())
        {
            let e = m.entry(key(f, node)).or_insert_with(|| {
                let git = f["git"] == true;
                (git, vec![], repo_of(s(f, "agent")).to_owned())
            });
            e.1.push(format!("{}@{node}", s(f, "agent")));
        }
    }
    m.retain(|k, _| !parts.iter().any(|p| s(p, "origin") == k));
    m.into_iter()
        .map(|(k, (git, mut agents, repo))| {
            agents.sort();
            let hosted = !k.contains('@');
            let kept = match (git, hosted) {
                (true, true) => format!("git, {k}"),
                (true, false) => "git".to_owned(),
                _ => String::new(),
            };
            let name = if hosted {
                k.rsplit('/').next().unwrap_or(&k).to_owned()
            } else {
                repo
            };
            json!({ "origin": k, "name": name, "kept": kept, "agents": agents })
        })
        .collect()
}

// ---------------------------------------------------------- for the agents

/// A part of the code of a project that an agent is on, and where the agent
/// can read it.
#[derive(Debug, Clone)]
pub struct Part {
    pub project: String,
    pub project_name: String,
    pub id: String,
    pub name: String,
    pub what: String,
    pub kept: String,
    /// The machine to ask, and whether it's a workspace to start first; or
    /// why there is none.
    pub at: Result<(String, bool), String>,
}

/// The parts of the projects `agent` is on.
pub fn of_agent(inner: &Arc<NodeInner>, agent: &str) -> Vec<Part> {
    crate::projects::of_agent(inner, agent)
        .iter()
        .flat_map(|b| of_project(inner, b))
        .collect()
}

/// The parts of one project.
pub fn of_project(inner: &Arc<NodeInner>, b: &Board) -> Vec<Part> {
    parts(b)
        .into_iter()
        .map(|p| Part {
            project: b.id.clone(),
            project_name: b.name.clone(),
            id: s(&p, "id").to_owned(),
            name: s(&p, "name").to_owned(),
            what: s(&p, "what").to_owned(),
            kept: s(&p, "kept").to_owned(),
            at: choose(inner, b, s(&p, "id")),
        })
        .collect()
}

fn choose(inner: &Arc<NodeInner>, b: &Board, id: &str) -> Result<(String, bool), String> {
    let me = inner.node_name();
    let mesh = inner.mesh();
    let all = places(b, id);
    if all.is_empty() {
        return Err("nobody lets the project read it on their machine yet".into());
    }
    let own = |n: &str| {
        n == me
            || mesh
                .as_ref()
                .is_some_and(|m| m.peer_cert(n).is_some_and(|c| m.whose(&c) == Some("you")))
    };
    let role = may(inner, &crate::caller::local(inner), Cap::CodeRead, &b.id);
    let mut open: Vec<&str> = all.iter().map(|e| s(e, "node")).collect();
    if let Err(e) = role {
        open.retain(|n| own(n));
        if open.is_empty() {
            return Err(format!("{e}").trim_start_matches("forbidden: ").to_owned());
        }
    }
    // This machine first, then the person's others, then anyone's.
    open.sort_by_key(|n| (*n != me, !own(n), n.to_string()));
    if let Some(n) = open.iter().find(|n| {
        **n == me
            || mesh
                .as_ref()
                .is_some_and(|m| m.link_up(n) && m.serves(n, "projects"))
    }) {
        return Ok(((*n).to_owned(), false));
    }
    if let Some(n) = open
        .iter()
        .find(|n| mesh.as_ref().is_some_and(|m| !m.wake_relays(n).is_empty()))
    {
        return Ok(((*n).to_owned(), true));
    }
    Err(format!(
        "{} off or can't be reached",
        match open.as_slice() {
            [one] => format!("{one}, which has it, is"),
            many => format!("the machines that have it ({}) are", many.join(", ")),
        }
    ))
}

/// Ask for a read of `p` as `agent`, on the machine that was chosen.
pub async fn ask(inner: &Arc<NodeInner>, agent: &str, p: &Part, mut body: Value) -> Result<Value> {
    let (node, starts) = p.at.clone().map_err(|e| anyhow!(e))?;
    body["project"] = json!(p.project);
    body["part"] = json!(p.id);
    body["by"] = json!(format!("{agent}@{}", inner.node_name()));
    if node == inner.node_name() {
        return read(inner, &body).await;
    }
    let mesh = inner.mesh().ok_or_else(|| anyhow!("not in a mesh"))?;
    if starts {
        let what = format!("which has {:?}", p.name);
        crate::waking::reach(&mesh, &node, &what).await?;
    }
    mesh.api_call(
        &node,
        "project_code_read",
        "",
        body,
        Duration::from_secs(30),
    )
    .await
    .map_err(|e| match crate::federation::is_unknown_op(&e.to_string()) {
        true => anyhow!(
            "{node} runs an older version of Aspen, which can't show code. It needs an update"
        ),
        false => e,
    })
}

/// [`ask`] for a side copy of `agent` that answers `a`, as the caller, who
/// is `a`. It starts no machine.
pub async fn ask_for(
    inner: &Arc<NodeInner>,
    agent: &str,
    a: &Asker,
    p: &Part,
    mut body: Value,
) -> Result<Value> {
    let (node, starts) = p.at.clone().map_err(|e| anyhow!(e))?;
    if starts {
        bail!("{node} is a workspace that's stopped");
    }
    body["project"] = json!(p.project);
    body["part"] = json!(p.id);
    send_for(inner, agent, a, &node, body).await
}

async fn send_for(
    inner: &Arc<NodeInner>,
    agent: &str,
    a: &Asker,
    node: &str,
    mut body: Value,
) -> Result<Value> {
    let copy = format!("{agent}@{}", inner.node_name());
    if node == inner.node_name() {
        // Here the asker's own certificate says who reads.
        let b = project(inner, s(&body, "project"))?;
        body["by"] = json!(a.by);
        let who = caller_reads(inner, &b, &body)?;
        let via = Through { copy, person: None };
        return read_as(inner, &b, &body, Some(who), Some(via)).await;
    }
    body["by"] = json!(copy);
    body["for"] = json!({ "person": a.id, "by": a.by });
    let mesh = inner.mesh().ok_or_else(|| anyhow!("not in a mesh"))?;
    if !mesh.link_up(node) {
        bail!("{node} is off or can't be reached");
    }
    mesh.api_call(
        node,
        "project_code_read_for",
        "",
        body,
        Duration::from_secs(30),
    )
    .await
    .map_err(|e| match crate::federation::is_unknown_op(&e.to_string()) {
        true => anyhow!(
            "{node} runs an older version of Aspen, which can't show code to a side copy that answers \
             another person. It needs an update"
        ),
        false => e,
    })
}

/// `project_read "pin:<id>/sub"` for such a copy.
pub async fn read_pin(
    inner: &Arc<NodeInner>,
    b: &Board,
    agent: &str,
    a: &Asker,
    spec: &str,
) -> Result<String> {
    let rest = spec.strip_prefix("pin:").unwrap_or(spec);
    let (id, sub) = rest.split_once('/').unwrap_or((rest, ""));
    let sub = crate::pins::clean_sub(sub)?;
    let pin = crate::pins::find(b, id).ok_or_else(|| {
        anyhow!(
            "no pin {id:?} in \u{201c}{}\u{201d}; project_get lists the pins",
            b.name
        )
    })?;
    let node = s(&pin, "node").to_owned();
    let body = json!({ "project": b.id, "pin": id, "sub": sub, "what": "read" });
    let v = send_for(inner, agent, a, &node, body).await?;
    Ok(crate::sources::read_text(
        &format!("pin:{id} on {node}"),
        &v,
    ))
}

/// What an agent reads about the project's code at its start; empty when
/// the project lists none. `role`: the person's role allows reading it.
pub fn told(b: &Board, role: bool) -> String {
    const EACH: usize = 160;
    const MOST: usize = 20;
    let all = parts(b);
    if all.is_empty() {
        return String::new();
    }
    let cut = |t: &str| -> String {
        let short: String = t.chars().take(EACH).collect();
        let more = if short.len() < t.len() { "…" } else { "" };
        json!(format!("{short}{more}")).to_string()
    };
    let list: Vec<String> = all
        .iter()
        .take(MOST)
        .map(|p| {
            let mut t = json!(s(p, "name")).to_string();
            if !s(p, "kept").is_empty() {
                t.push_str(&format!(" (kept in {})", cut(s(p, "kept"))));
            }
            if !s(p, "what").is_empty() {
                t.push_str(&format!(": {}", cut(s(p, "what"))));
            }
            t
        })
        .collect();
    let more = match all.len().saturating_sub(MOST) {
        0 => String::new(),
        n => format!("; and {n} more, which source_repos lists"),
    };
    let how = if role {
        "Your folder may hold one of them, or none. To read one that isn't there, use source_search \
         and source_read with its name as repo. source_repos says which can be read now."
    } else {
        "Your person's role doesn't allow reading them on another person's machine."
    };
    format!(
        "The code of \u{201c}{}\u{201d} has these parts, as its people describe them: {}{more}. {how}",
        b.name,
        list.join("; ")
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::asking::tests::rig_as;

    #[test]
    fn one_repository_has_one_address() {
        for o in [
            "https://github.com/Acme/Web.git",
            "https://token@github.com/Acme/Web",
            "git@github.com:Acme/Web.git",
            "ssh://git@github.com/Acme/Web.git/",
        ] {
            assert_eq!(same_origin(o).unwrap(), "github.com/acme/web", "{o}");
        }
        for o in [
            "C:/repos/web",
            "/srv/web.git",
            "file:///srv/web",
            "../web",
            "",
        ] {
            assert_eq!(same_origin(o), None, "{o}");
        }
    }

    #[test]
    fn clones_are_one_suggestion_and_a_listed_one_is_none() {
        let f = |agent: &str, origin: Option<&str>| json!({ "agent": agent, "git": origin.is_some(), "origin": origin });
        let said = HashMap::from([
            (
                "mac".to_owned(),
                Some(
                    json!({ "folders": [f("a@web", Some("git@h.io:x/web.git")), f("b@erp", None)] }),
                ),
            ),
            (
                "pc".to_owned(),
                Some(json!({ "folders": [f("c@site", Some("https://h.io/x/web"))] })),
            ),
            ("off".to_owned(), None),
        ]);
        let got = found(&[], &said);
        assert_eq!(got.len(), 2, "{got:?}");
        assert_eq!(got[0]["origin"], "erp@mac");
        assert_eq!(got[1]["name"], "web");
        assert_eq!(got[1]["agents"], json!(["a@web@mac", "c@site@pc"]));
        let part = json!({ "id": "c-1", "origin": "h.io/x/web" });
        assert_eq!(found(&[part], &said).len(), 1);
    }

    #[test]
    fn only_a_machines_person_offers_it() {
        let hers = |n: &str| n == "mac";
        let place = |node: &str, person: &str| json!({ "id": format!("c-1@{node}"), "of": "c-1", "node": node, "person": person });
        let ok = |e: &Value, held: Option<&Value>, join: bool, admin: bool| {
            entry_allowed(e, held, "ana", &hers, join, admin)
        };
        let own = place("mac", "ana");
        assert!(ok(&own, None, true, false));
        assert!(!ok(&own, None, false, false));
        assert!(!ok(&place("pc", "ana"), None, true, false), "his machine");
        assert!(!ok(&place("mac", "bo"), None, true, false));
        assert!(
            !ok(&json!({ "id": "c-1", "name": "web" }), None, true, false),
            "a part"
        );
        let mut over = own.clone();
        over["id"] = json!("c-1");
        assert!(!ok(&over, None, true, false), "an entry in a part's place");
        let mut gone = own.clone();
        gone["removed"] = json!(true);
        assert!(ok(&gone, Some(&own), false, false));
        assert!(ok(&json!({ "id": "c-2", "name": "x" }), None, false, true));
    }

    async fn from(n: &Arc<NodeInner>, node: &str, id: &str, what: Value) -> Result<Value, String> {
        let mut body = json!({ "project": "app", "part": id, "by": "x@y" });
        for (k, v) in what.as_object().unwrap() {
            body[k] = v.clone();
        }
        let c = crate::caller::for_peer(n, node, false);
        crate::caller::scope(c, read(n, &body))
            .await
            .map_err(|e| format!("{e:#}"))
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn every_read_is_checked_where_the_folder_is() {
        let t = tempfile::tempdir().unwrap();
        let node = rig_as(t.path(), "owner");
        let n = &node.inner;
        let b = || project(n, "app").unwrap();
        // A folder without git, as a TFS workspace is.
        let dir = t.path().join("erp");
        std::fs::create_dir_all(dir.join("Billing/old")).unwrap();
        std::fs::write(dir.join("Billing/Post.cs"), "class Post {}\n").unwrap();
        std::fs::write(dir.join("Billing/old/Post.cs"), "class Post {}\n").unwrap();
        std::fs::write(
            dir.join("web.config"),
            "<add name=\"Db\" connectionString=\"Server=x;Password=hunter22;\" />\n",
        )
        .unwrap();
        let made = put_part(
            n,
            &b(),
            &json!({ "name": "erp", "what": "Billing", "kept": "TFS" }),
        );
        let id = made.unwrap()["id"].as_str().unwrap().to_owned();
        assert!(put_part(n, &b(), &json!({ "name": "ERP" })).is_err());
        let about = json!({ "what": "about" });

        let e = from(n, "pc", &id, about.clone()).await.unwrap_err();
        assert!(e.contains("doesn't let"), "{e}");
        let path = dir.to_string_lossy().into_owned();
        // What its person sees first.
        let seen = look(n, &json!({ "path": path })).await.unwrap();
        assert_eq!(
            (&seen["count"], &seen["check"]),
            (&json!(3), &json!(["web.config"]))
        );
        assert!(allow(
            n,
            &json!({ "project": "app", "part": id, "path": t.path() })
        )
        .is_err());
        assert!(left_out(&json!({ "leave_out": ["../x"] })).is_err());
        let yes = json!({ "project": "app", "part": id, "path": path, "leave_out": ["web.config", "billing\\old\\"] });
        allow(n, &yes).unwrap();
        assert_eq!(places(&b(), &id).len(), 1);

        // Bo is a builder.
        let v = from(n, "pc", &id, about.clone()).await.unwrap();
        assert_eq!(v["files"], 1, "{v}");
        let v = from(
            n,
            "pc",
            &id,
            json!({ "what": "search", "text": "Post|Password" }),
        )
        .await
        .unwrap();
        assert_eq!(v["hits"].as_array().unwrap().len(), 1, "{v}");
        for q in [
            json!({ "what": "read", "path": "web.config" }),
            json!({ "what": "read", "path": "Billing/old/Post.cs" }),
            json!({ "what": "read", "path": "../data/bus.db" }),
            json!({ "what": "file", "path": "web.config" }),
            json!({ "what": "log", "path": "web.config" }),
        ] {
            assert!(from(n, "pc", &id, q.clone()).await.is_err(), "{q}");
        }
        // Cy is an observer, and Di isn't on the project.
        let e = from(n, "lap", &id, about.clone()).await.unwrap_err();
        assert!(
            e.contains("observer, doesn't allow reading its code"),
            "{e}"
        );
        let e = from(n, "far", &id, about.clone()).await.unwrap_err();
        assert!(e.contains("no role"), "{e}");
        let log = n.store.code_reads("app", 50).unwrap();
        assert!(log[0]["person_name"] == "CY" && log[0]["refused"].is_string());
        assert!(!log.iter().any(|r| r["person_name"] == "DI"), "{log:?}");

        // A side copy on Bo's machine reads for someone else: both need the
        // right, whatever the answering machine says.
        let on_behalf = |node: &'static str, who: &'static str, more: Value| {
            let mut body =
                json!({ "project": "app", "by": "m@w", "for": { "person": who, "by": "q@z@far" } });
            for (k, v) in more.as_object().unwrap() {
                body[k] = v.clone();
            }
            async move {
                let c = crate::caller::for_peer(n, node, false);
                crate::caller::scope(c, read_for(n, &body))
                    .await
                    .map_err(|e| format!("{e:#}"))
            }
        };
        let q = json!({ "part": id, "what": "read", "path": "Billing/Post.cs" });
        for (node, who, want) in [
            ("pc", "cy", "observer, doesn't allow"),
            ("pc", "di", "no role"),
            ("pc", "", "no role"),
            ("lap", "bo", "observer, doesn't allow"),
            ("far", "bo", "no role"),
        ] {
            let e = on_behalf(node, who, q.clone()).await.unwrap_err();
            assert!(e.contains(want), "{node} for {who}: {e}");
        }
        let v = on_behalf("pc", "ana", q.clone()).await.unwrap();
        assert!(v["text"].as_str().unwrap().contains("Post"), "{v}");
        let log = n.store.code_reads("app", 50).unwrap();
        assert_eq!(
            (
                &log[0]["person_name"],
                &log[0]["copy"],
                &log[0]["copy_person"]
            ),
            (&json!("ANA"), &json!("m@w@pc"), &json!("BO"))
        );

        // A pin is read only in what is shared here, with the same files
        // left out.
        let pin = |id: &str, repo: &Path, path: &str| json!({ "id": id, "node": "mac", "repo": repo, "repo_name": "x", "path": path, "kind": "dir", "by": "operator", "at": 1.0 });
        // The same folder by another name.
        #[cfg(unix)]
        let link = {
            let link = t.path().join("link");
            std::os::unix::fs::symlink(&dir, &link).unwrap();
            link
        };
        #[cfg(not(unix))]
        let link = dir.clone();
        let mut theirs = pin("p4", &dir, "Billing");
        theirs["node"] = json!("pc");
        n.store
            .upsert_board_from_console(&json!({ "id": "app", "pins": [
                pin("p1", &dir, "Billing"), pin("p2", &t.path().join("r"), ""), pin("p3", &dir, "web.config"), theirs,
                pin("p5", &link, "Billing"), pin("p6", &link, "web.config"),
            ] }))
            .unwrap();
        let read_pin = |id: &str, sub: &str| json!({ "pin": id, "sub": sub, "what": "read" });
        on_behalf("pc", "ana", read_pin("p5", "Post.cs"))
            .await
            .unwrap();
        let v = on_behalf("pc", "ana", read_pin("p1", "Post.cs"))
            .await
            .unwrap();
        assert!(v["text"].as_str().unwrap().contains("Post"), "{v}");
        for (id, sub) in [
            ("p1", "old/Post.cs"),
            ("p1", "../web.config"),
            ("p2", ""),
            ("p3", ""),
            ("p4", ""),
            ("p6", ""),
            ("p9", ""),
        ] {
            assert!(
                on_behalf("pc", "ana", read_pin(id, sub)).await.is_err(),
                "{id} {sub}"
            );
        }
        assert!(on_behalf("pc", "cy", read_pin("p1", "Post.cs"))
            .await
            .is_err());
        let log = n.store.code_reads("app", 50).unwrap();

        // Here, for a copy of this machine's agent, the asker is the caller.
        let bo = Asker::test("bo", "BO", "builder", "pc");
        let c = crate::caller::for_peer(n, "pc", false);
        let shared = &of_project(n, &b())[0];
        crate::caller::scope(c, ask_for(n, "a@r", &bo, shared, q))
            .await
            .unwrap();
        let newer = n.store.code_reads("app", 50).unwrap();
        assert_eq!(
            (&newer[0]["person_name"], &newer[0]["copy"]),
            (&json!("BO"), &json!("a@r@mac"))
        );
        assert_eq!(newer.len(), log.len() + 1);
        let log = newer;

        // Its own person's agent reads the same, and isn't written down.
        let mine = of_agent(n, "a@r");
        assert_eq!(mine[0].at, Ok(("mac".into(), false)));
        ask(n, "a@r", &mine[0], about.clone()).await.unwrap();
        assert_eq!(n.store.code_reads("app", 50).unwrap().len(), log.len());

        stop(n, &json!({ "project": "app", "part": id })).unwrap();
        assert!(from(n, "pc", &id, about.clone()).await.is_err());
        assert!(places(&b(), &id).is_empty());
        // A part that is taken off takes the permission with it.
        allow(n, &yes).unwrap();
        remove(n, &b(), &id).unwrap();
        assert!(n.store.code_permits().unwrap().is_empty());
        assert!(of_agent(n, "a@r").is_empty());
    }
}
