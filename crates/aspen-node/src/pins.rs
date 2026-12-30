//! Pinned files and folders in the members' repos (PROPOSALS-2026-12-E).
//!
//! A pin names a path in a repo on a node: `{id, node, repo, repo_name,
//! path, kind, label?, by, at, removed?, edited?}`, kept on the project
//! (`Board.pins`) and merged by id like the decisions. It is opened
//! through a member of that repo on that node, by the agent file ops, so a
//! pin serves nothing the agent's Files page would not.

use std::sync::Arc;
use std::time::Duration;

use anyhow::{anyhow, Result};
use serde_json::{json, Value};

use crate::node::{Node, NodeInner};
use crate::store::Board;

const MESH_TIMEOUT: Duration = Duration::from_secs(15);
/// What an agent reads through a pin, at most.
pub const READ_CAP: u64 = 1024 * 1024;

/// The project's pins, newest first, without the removed ones.
pub fn live(b: &Board) -> Vec<Value> {
    let mut out: Vec<Value> = b
        .pins
        .as_ref()
        .and_then(|p| p.as_array())
        .into_iter()
        .flatten()
        .filter(|p| p.get("removed").and_then(|r| r.as_bool()) != Some(true))
        .cloned()
        .collect();
    out.sort_by(|x, y| {
        let at = |p: &Value| p.get("at").and_then(|t| t.as_f64()).unwrap_or(0.0);
        at(y)
            .partial_cmp(&at(x))
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    out
}

pub fn find(b: &Board, id: &str) -> Option<Value> {
    live(b)
        .into_iter()
        .find(|p| p.get("id").and_then(|i| i.as_str()) == Some(id))
}

fn s<'a>(p: &'a Value, k: &str) -> &'a str {
    p.get(k).and_then(|v| v.as_str()).unwrap_or("")
}

/// Join a node's folder and a relative, `/`-separated path, in the
/// folder's own separator.
pub fn join(dir: &str, rel: &str) -> String {
    if rel.is_empty() {
        return dir.to_owned();
    }
    let win = dir.contains('\\') && !dir.contains('/');
    let sep = if win { '\\' } else { '/' };
    let rel = if win {
        rel.replace('/', "\\")
    } else {
        rel.to_owned()
    };
    if dir.ends_with(sep) {
        format!("{dir}{rel}")
    } else {
        format!("{dir}{sep}{rel}")
    }
}

/// A Windows path without its verbatim prefix (`\\?\C:\…` → `C:\…`,
/// `\\?\UNC\host\…` → `\\host\…`): std's canonicalize adds it, dunce's
/// does not, and both name the same folder.
pub fn plain(p: &str) -> String {
    if let Some(rest) = p.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{rest}")
    } else if let Some(rest) = p.strip_prefix(r"\\?\") {
        rest.to_owned()
    } else {
        p.to_owned()
    }
}

/// `abs` relative to `root` as a `/` path, when it is inside it.
pub fn relative(root: &str, abs: &str) -> Option<String> {
    let norm = |p: &str| plain(p).replace('\\', "/").trim_end_matches('/').to_owned();
    let (r, a) = (norm(root), norm(abs));
    let fold = |p: &str| {
        if cfg!(windows) || r.contains(':') {
            p.to_lowercase()
        } else {
            p.to_owned()
        }
    };
    if fold(&a) == fold(&r) {
        return Some(String::new());
    }
    let prefix = format!("{r}/");
    fold(&a)
        .starts_with(&fold(&prefix))
        .then(|| a[prefix.len()..].to_owned())
}

/// A clean relative path under a pinned folder: no `..`, not absolute.
pub(crate) fn clean_sub(sub: &str) -> Result<String> {
    let t = sub.trim().trim_matches('/');
    if t.is_empty() {
        return Ok(String::new());
    }
    crate::projfiles::clean_path(t).map_err(|e| anyhow!("{e}"))
}

/// Who can open a path for us: a member agent on the pin's node.
#[derive(Debug, Clone, PartialEq)]
pub enum Via {
    Local(String),
    Remote { node: String, key: String },
}

impl Via {
    pub fn address(&self) -> String {
        match self {
            Via::Local(k) => k.clone(),
            Via::Remote { node, key } => format!("{key}@{node}"),
        }
    }

    pub async fn stat(&self, inner: &Arc<NodeInner>, path: &str) -> Result<Value> {
        match self {
            Via::Local(k) => Node {
                inner: inner.clone(),
            }
            .file_stat(k, path),
            Via::Remote { node, key } => {
                mesh(inner)?
                    .api_call(
                        node,
                        "file_stat",
                        key,
                        json!({ "path": path }),
                        MESH_TIMEOUT,
                    )
                    .await
            }
        }
    }

    pub async fn list(&self, inner: &Arc<NodeInner>, dir: Option<&str>) -> Result<Value> {
        match self {
            Via::Local(k) => Node {
                inner: inner.clone(),
            }
            .file_list(k, dir),
            Via::Remote { node, key } => {
                mesh(inner)?
                    .api_call(node, "file_list", key, json!({ "dir": dir }), MESH_TIMEOUT)
                    .await
            }
        }
    }

    /// Up to `cap` bytes from the start of a served file.
    pub async fn read(&self, inner: &Arc<NodeInner>, path: &str, cap: u64) -> Result<Vec<u8>> {
        let mut out = Vec::new();
        while (out.len() as u64) < cap {
            let len = (cap - out.len() as u64).min(crate::artifacts::READ_CHUNK);
            let v = match self {
                Via::Local(k) => Node {
                    inner: inner.clone(),
                }
                .file_read(k, path, out.len() as u64, len)?,
                Via::Remote { node, key } => {
                    mesh(inner)?
                        .api_call(
                            node,
                            "file_read",
                            key,
                            json!({ "path": path, "offset": out.len(), "len": len }),
                            MESH_TIMEOUT,
                        )
                        .await?
                }
            };
            let data =
                aspen_wire::b64::decode(v.get("data").and_then(|d| d.as_str()).unwrap_or(""))
                    .map_err(|e| anyhow!("bad chunk: {e}"))?;
            let n = data.len();
            out.extend_from_slice(&data);
            if n == 0 || (n as u64) < len {
                break;
            }
        }
        Ok(out)
    }
}

fn mesh(inner: &Arc<NodeInner>) -> Result<Arc<crate::federation::MeshState>> {
    inner
        .mesh()
        .ok_or_else(|| anyhow!("this node is not in a mesh"))
}

/// The members that can open a pin, running ones first. On this node a
/// member counts when its repo is the pin's repo; on another node, when
/// its address names the pin's repo (that node's serving rule decides the
/// rest).
pub fn candidates(inner: &Arc<NodeInner>, b: &Board, pin: &Value) -> Vec<Via> {
    let me = inner.node_name();
    let (node, repo, repo_name) = (s(pin, "node"), s(pin, "repo"), s(pin, "repo_name"));
    let members = crate::topology::board_panes(inner, b);
    let mut out: Vec<(bool, Via)> = Vec::new();
    if node == me {
        let agents = inner.store.agents().unwrap_or_default();
        for m in &members {
            let key = crate::addr::strip_node(m, &me);
            let Some(a) = agents.iter().find(|a| a.name == key) else {
                continue;
            };
            let root = crate::node::normalize_repo(&a.repo);
            if relative(repo, &root.to_string_lossy()).as_deref() == Some("") {
                out.push((inner.live(&a.name).is_some(), Via::Local(a.name.clone())));
            }
        }
    } else {
        let remote = inner
            .mesh()
            .map(|m| m.remote_snapshot())
            .unwrap_or_default();
        let live_there: Vec<String> = remote
            .iter()
            .find(|(n, _)| n == node)
            .map(|(_, v)| {
                v.iter()
                    .filter(|a| a.live)
                    .map(|a| a.name.clone())
                    .collect()
            })
            .unwrap_or_default();
        for m in &members {
            if crate::addr::node_of(m) != Some(node) || crate::addr::repo_of(m) != Some(repo_name) {
                continue;
            }
            let key = crate::addr::strip_node(m, node).to_owned();
            out.push((
                live_there.contains(&key),
                Via::Remote {
                    node: node.to_owned(),
                    key,
                },
            ));
        }
    }
    out.sort_by_key(|(live, _)| !*live);
    out.into_iter().map(|(_, v)| v).collect()
}

/// Where a pin (and, for a folder, a path under it) stands.
pub struct Opened {
    pub via: Option<Via>,
    pub path: String,
    /// ok | missing | away | refused | no_member
    pub state: &'static str,
    pub stat: Value,
    pub error: Option<String>,
}

/// Find a member that can open the pin's path (`sub` under a folder pin).
pub async fn open(inner: &Arc<NodeInner>, b: &Board, pin: &Value, sub: &str) -> Result<Opened> {
    let sub = clean_sub(sub)?;
    if !sub.is_empty() && s(pin, "kind") != "dir" {
        return Err(anyhow!("that pin is a file, not a folder"));
    }
    let rel = match (s(pin, "path"), sub.as_str()) {
        (p, "") => p.to_owned(),
        ("", q) => q.to_owned(),
        (p, q) => format!("{p}/{q}"),
    };
    let path = join(s(pin, "repo"), &rel);
    let vias = candidates(inner, b, pin);
    if vias.is_empty() {
        return Ok(Opened {
            via: None,
            path,
            state: "no_member",
            stat: Value::Null,
            error: Some(format!(
                "no member of the project works in {} on {} now",
                s(pin, "repo_name"),
                s(pin, "node")
            )),
        });
    }
    let mut last = Opened {
        via: None,
        path: path.clone(),
        state: "away",
        stat: Value::Null,
        error: None,
    };
    for via in vias {
        match via.stat(inner, &path).await {
            Ok(st) => {
                let exists = st.get("exists").and_then(|e| e.as_bool()) == Some(true);
                return Ok(Opened {
                    via: Some(via),
                    path,
                    state: if exists { "ok" } else { "missing" },
                    stat: st,
                    error: None,
                });
            }
            Err(e) => {
                let msg = format!("{e:#}");
                let refused = msg.contains("not served");
                last = Opened {
                    via: Some(via),
                    path: path.clone(),
                    state: if refused { "refused" } else { "away" },
                    stat: Value::Null,
                    error: Some(msg),
                };
            }
        }
    }
    Ok(last)
}

/// Every live pin with where it stands, for the console.
pub async fn report(inner: &Arc<NodeInner>, b: &Board) -> Vec<Value> {
    let pins = live(b);
    let jobs = pins.iter().map(|p| open(inner, b, p, ""));
    let opened = futures_util::future::join_all(jobs).await;
    pins.into_iter()
        .zip(opened)
        .map(|(mut p, o)| {
            if let Some(m) = p.as_object_mut() {
                match o {
                    Ok(o) => {
                        m.insert("state".into(), json!(o.state));
                        m.insert("abs".into(), json!(o.path));
                        m.insert("via".into(), json!(o.via.map(|v| v.address())));
                        m.insert(
                            "size".into(),
                            o.stat.get("size").cloned().unwrap_or(Value::Null),
                        );
                        m.insert(
                            "mtime".into(),
                            o.stat.get("mtime").cloned().unwrap_or(Value::Null),
                        );
                        if let Some(e) = o.error {
                            m.insert("error".into(), json!(e));
                        }
                    }
                    Err(e) => {
                        m.insert("state".into(), json!("refused"));
                        m.insert("error".into(), json!(format!("{e:#}")));
                    }
                }
            }
            p
        })
        .collect()
}

/// Pin `path` (absolute, or relative to the agent's repo) through `agent`,
/// a member of the project. A path already pinned returns that pin.
pub async fn add(
    inner: &Arc<NodeInner>,
    b: &Board,
    agent: &str,
    path: &str,
    label: Option<&str>,
    by: &str,
) -> Result<Value> {
    let me = inner.node_name();
    let members = crate::topology::board_panes(inner, b);
    let local_key = crate::addr::strip_node(agent, &me).to_owned();
    let via = if inner
        .store
        .agents()
        .unwrap_or_default()
        .iter()
        .any(|a| a.name == local_key)
        && crate::addr::node_of(agent).is_none_or(|n| n == me)
    {
        Via::Local(local_key.clone())
    } else {
        let node = crate::addr::node_of(agent)
            .ok_or_else(|| anyhow!("no agent {agent:?} here"))?
            .to_owned();
        Via::Remote {
            key: crate::addr::strip_node(agent, &node).to_owned(),
            node,
        }
    };
    if !members.iter().any(|m| m == agent || *m == local_key) {
        return Err(anyhow!("{agent} is not on “{}”", b.name));
    }
    let roots = via.list(inner, None).await?;
    let repo = roots
        .get("roots")
        .and_then(|r| r.as_array())
        .into_iter()
        .flatten()
        .find(|r| r.get("label").and_then(|l| l.as_str()) == Some("repo"))
        .and_then(|r| r.get("path").and_then(|p| p.as_str()))
        .map(plain)
        .ok_or_else(|| anyhow!("{agent} has no repo"))?;
    let target = if path.trim().is_empty() {
        repo.clone()
    } else if std::path::Path::new(path.trim()).is_absolute()
        || path.trim().starts_with('/')
        || path.trim().get(1..2) == Some(":")
    {
        path.trim().to_owned()
    } else {
        join(&repo, path.trim().trim_start_matches("./"))
    };
    let st = via.stat(inner, &target).await?;
    if st.get("exists").and_then(|e| e.as_bool()) != Some(true) {
        return Err(anyhow!("no such file or folder: {target}"));
    }
    let canon = st.get("path").and_then(|p| p.as_str()).unwrap_or(&target);
    let rel = relative(&repo, canon).ok_or_else(|| {
        anyhow!("{canon} is outside {agent}'s repo ({repo}); only repo files can be pinned")
    })?;
    let (node, repo_name) = match &via {
        Via::Local(k) => (me.clone(), crate::addr::repo_of(k).unwrap_or("").to_owned()),
        Via::Remote { node, key } => (
            node.clone(),
            crate::addr::repo_of(key).unwrap_or("").to_owned(),
        ),
    };
    if let Some(p) = live(b).into_iter().find(|p| {
        s(p, "node") == node
            && relative(s(p, "repo"), &repo).as_deref() == Some("")
            && s(p, "path") == rel
    }) {
        return Ok(p);
    }
    let kind = if st.get("is_dir").and_then(|d| d.as_bool()) == Some(true) {
        "dir"
    } else {
        "file"
    };
    let mut pin = json!({
        "id": uuid::Uuid::new_v4().simple().to_string()[..12].to_owned(),
        "node": node,
        "repo": repo,
        "repo_name": repo_name,
        "path": rel,
        "kind": kind,
        "by": by,
        "at": inner.store.hlc_now(),
    });
    if let Some(l) = label.map(str::trim).filter(|l| !l.is_empty()) {
        pin["label"] = json!(l);
    }
    crate::boards::patch_and_notify(inner, &json!({ "id": b.id, "pins": [pin.clone()] }))?;
    crate::federation::broadcast_roster(inner);
    Ok(pin)
}

/// Unpin: the pin is kept, marked removed, so an older copy elsewhere
/// cannot bring it back.
pub fn remove(inner: &Arc<NodeInner>, b: &Board, id: &str) -> Result<Value> {
    let mut p = find(b, id).ok_or_else(|| anyhow!("no pin {id:?} in “{}”", b.name))?;
    p["removed"] = json!(true);
    p["edited"] = json!(inner.store.hlc_now());
    crate::boards::patch_and_notify(inner, &json!({ "id": b.id, "pins": [p.clone()] }))?;
    crate::federation::broadcast_roster(inner);
    Ok(p)
}

/// One line per pin, for an agent.
pub fn describe(p: &Value) -> String {
    let what = if s(p, "kind") == "dir" {
        "folder"
    } else {
        "file"
    };
    let path = if s(p, "path").is_empty() {
        "(the repo)".to_owned()
    } else {
        s(p, "path").to_owned()
    };
    let label = p
        .get("label")
        .and_then(|l| l.as_str())
        .map(|l| format!(" “{l}”"))
        .unwrap_or_default();
    format!(
        "pin:{} — {what} {path}{label} in {} on {} (by {})",
        s(p, "id"),
        s(p, "repo_name"),
        s(p, "node"),
        who(s(p, "by"))
    )
}

fn who(by: &str) -> String {
    if by == "operator" || by.is_empty() {
        "the operator".into()
    } else {
        format!("@{}", crate::addr::bare(by))
    }
}

/// Read through a pin, as an agent: `pin:<id>` or `pin:<id>/sub/path`. A
/// folder reads as its listing; a file as text, up to [`READ_CAP`].
pub async fn read_for_agent(inner: &Arc<NodeInner>, b: &Board, spec: &str) -> Result<String> {
    let rest = spec
        .strip_prefix("pin:")
        .ok_or_else(|| anyhow!("a pin path starts with pin:"))?;
    let (id, sub) = rest.split_once('/').unwrap_or((rest, ""));
    let pin = find(b, id)
        .ok_or_else(|| anyhow!("no pin {id:?} in “{}”; project_get lists the pins", b.name))?;
    let o = open(inner, b, &pin, sub).await?;
    let via = match (o.state, o.via) {
        ("ok", Some(v)) => v,
        ("missing", _) => return Err(anyhow!("{} is not there now (moved or deleted)", o.path)),
        (_, _) => {
            return Err(anyhow!(
                "can't open {}: {}",
                o.path,
                o.error.unwrap_or_else(|| "its node does not answer".into())
            ))
        }
    };
    if o.stat.get("is_dir").and_then(|d| d.as_bool()) == Some(true) {
        let l = via.list(inner, Some(&o.path)).await?;
        let base = format!(
            "pin:{id}{}",
            if sub.is_empty() {
                String::new()
            } else {
                format!("/{}", sub.trim_matches('/'))
            }
        );
        let mut lines = vec![format!("{base}/ (folder):")];
        for e in l
            .get("entries")
            .and_then(|e| e.as_array())
            .into_iter()
            .flatten()
        {
            if e.get("hidden").and_then(|h| h.as_bool()) == Some(true) {
                continue;
            }
            let name = s(e, "name");
            if e.get("is_dir").and_then(|d| d.as_bool()) == Some(true) {
                lines.push(format!("- {base}/{name}/"));
            } else {
                let size = e.get("size").and_then(|z| z.as_u64()).unwrap_or(0);
                lines.push(format!("- {base}/{name} ({size} bytes)"));
            }
        }
        if l.get("truncated").and_then(|t| t.as_bool()) == Some(true) {
            lines.push("(more not shown)".into());
        }
        return Ok(lines.join("\n"));
    }
    let size = o.stat.get("size").and_then(|z| z.as_u64()).unwrap_or(0);
    let bytes = via.read(inner, &o.path, READ_CAP).await?;
    let text = crate::projfiles::as_text(&bytes)
        .ok_or_else(|| anyhow!("{} is binary ({size} bytes)", o.path))?;
    if size > READ_CAP {
        Ok(format!(
            "{text}\n\n[first {} KB of {} KB]",
            READ_CAP / 1024,
            size / 1024
        ))
    } else {
        Ok(text.to_owned())
    }
}

/// Run a mesh-bound future from a tool call (sync, on a runtime worker).
pub fn block<F: std::future::Future>(f: F) -> Result<F::Output> {
    let h = tokio::runtime::Handle::try_current().map_err(|_| anyhow!("no runtime"))?;
    if h.runtime_flavor() != tokio::runtime::RuntimeFlavor::MultiThread {
        return Err(anyhow!("this can't run here"));
    }
    Ok(tokio::task::block_in_place(|| h.block_on(f)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn joins_and_relates_paths() {
        assert_eq!(join("/r", "a/b.md"), "/r/a/b.md");
        assert_eq!(join("/r/", "a"), "/r/a");
        assert_eq!(join("C:\\r", "a/b.md"), "C:\\r\\a\\b.md");
        assert_eq!(join("/r", ""), "/r");
        assert_eq!(relative("/r", "/r/a/b.md").as_deref(), Some("a/b.md"));
        assert_eq!(relative("/r", "/r").as_deref(), Some(""));
        assert_eq!(relative("/r", "/rx/a"), None);
        assert_eq!(
            relative("C:\\R", "c:\\r\\docs\\x.md").as_deref(),
            Some("docs/x.md")
        );
    }

    #[test]
    fn sub_paths_stay_inside() {
        assert!(clean_sub("../etc").is_err());
        assert_eq!(clean_sub("/a/b/").unwrap(), "a/b");
        assert_eq!(clean_sub("").unwrap(), "");
    }

    #[test]
    fn unpin_beats_an_older_copy() {
        let pin = json!({ "id": "p1", "node": "n", "repo": "/r", "repo_name": "r", "path": "a.md", "kind": "file", "by": "operator", "at": 1.0 });
        let mut gone = pin.clone();
        gone["removed"] = json!(true);
        gone["edited"] = json!(2.0);
        let m = crate::store::merge_decisions(&json!([gone]), &json!([pin.clone()]));
        assert_eq!(m[0]["removed"], json!(true));
        let other = json!({ "id": "p2", "node": "n", "repo": "/r", "repo_name": "r", "path": "b.md", "kind": "file", "by": "operator", "at": 3.0 });
        let m = crate::store::merge_decisions(&m, &json!([other]));
        assert_eq!(m.as_array().unwrap().len(), 2);
        let b: Board = serde_json::from_value(
            json!({ "id": "b", "name": "B", "layout": {}, "updated_at": 0.0, "pins": m }),
        )
        .unwrap();
        let l = live(&b);
        assert_eq!(l.len(), 1);
        assert_eq!(l[0]["id"], "p2");
    }
}
