//! Text search over the sessions this node holds (PROPOSALS-2026-09-C.md
//! §2): every session of every registered repo, both harnesses, plus the
//! replicas held here. The main file is read once and pre-filtered by a
//! case-insensitive substring; only files that match are rehydrated, and
//! the hits are the items whose text carries the query. Ordinary text
//! search — no index, no ranking beyond recency — which is what "where did
//! we decide X" needs.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;

use serde_json::{json, Value};

use crate::node::NodeInner;

/// Hits per session, so one long session cannot crowd out the rest.
const PER_SESSION: usize = 5;
/// Files bigger than this are skipped: a runaway transcript should not
/// hold the search for everyone else.
const MAX_FILE_BYTES: u64 = 256 * 1024 * 1024;

#[derive(Debug, Default)]
pub struct SearchResult {
    /// One row per session with hits: `{session_id, repo, repo_handle,
    /// agent, harness, title, modified, replica, home, hits: [...]}`.
    pub sessions: Vec<Value>,
    /// Session files looked at.
    pub scanned: usize,
}

pub fn search_local(
    inner: &Arc<NodeInner>,
    needle: &str,
    limit: usize,
    repo_filter: Option<&str>,
) -> SearchResult {
    let needle_lc = needle.to_lowercase();
    if needle_lc.trim().is_empty() {
        return SearchResult::default();
    }
    let me = inner
        .mesh()
        .map(|m| m.identity.node.clone())
        .unwrap_or_default();
    let agents = inner.store.agents().unwrap_or_default();
    let repos = inner.store.repos().unwrap_or_default();
    let mut out = SearchResult::default();
    // Newest sessions first across every repo, so the cap keeps recency.
    let mut candidates: Vec<(std::path::PathBuf, String, aspen_core::SessionInfo)> = Vec::new();
    for r in &repos {
        if let Some(f) = repo_filter {
            if r.handle != f && r.path.to_string_lossy() != f {
                continue;
            }
        }
        for si in crate::node::enumerate_all(inner, &r.path) {
            candidates.push((r.path.clone(), r.handle.clone(), si));
        }
    }
    candidates.sort_by(|a, b| b.2.modified_epoch.total_cmp(&a.2.modified_epoch));
    for (repo, handle, si) in candidates {
        if out.sessions.len() >= limit {
            break;
        }
        let st = inner.store_for(si.harness);
        let main = st.main_path(&repo, &si.session_id);
        out.scanned += 1;
        if !file_mentions(&main, &needle_lc) {
            continue;
        }
        let items = st.rehydrate(&repo, &si.session_id).unwrap_or_default();
        let hits = hits_in(&items, &needle_lc);
        if hits.is_empty() {
            continue;
        }
        let agent = agents
            .iter()
            .find(|a| {
                a.session_id.as_deref() == Some(si.session_id.as_str()) && a.moved_to.is_none()
            })
            .map(|a| a.name.clone());
        let title = agents
            .iter()
            .find(|a| a.session_id.as_deref() == Some(si.session_id.as_str()))
            .and_then(|a| a.title.clone())
            .or_else(|| si.title.clone());
        out.sessions.push(json!({
            "session_id": si.session_id,
            "repo": repo.to_string_lossy(),
            "repo_handle": handle,
            "agent": agent,
            "harness": si.harness,
            "title": title,
            "modified": si.modified_epoch,
            "replica": false,
            "home": me,
            "hits": hits,
        }));
    }
    if repo_filter.is_none() {
        for r in crate::replicate::list(inner) {
            if out.sessions.len() >= limit {
                break;
            }
            let Some(main) = r.main.as_deref() else {
                continue;
            };
            out.scanned += 1;
            if !file_mentions(main, &needle_lc) {
                continue;
            }
            let st = inner.store_for(r.harness);
            let items = st.rehydrate_file(main).unwrap_or_default();
            let hits = hits_in(&items, &needle_lc);
            if hits.is_empty() {
                continue;
            }
            out.sessions.push(json!({
                "session_id": r.session_id,
                "repo": r.repo,
                "repo_handle": Path::new(&r.repo).file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_else(|| r.repo.clone()),
                "agent": r.agent,
                "harness": r.harness,
                "title": r.title,
                "modified": r.updated_at,
                "replica": true,
                "home": r.node,
                "hits": hits,
            }));
        }
    }
    out
}

// ------------------------------------------------------------ the index
// (PROPOSALS-2026-12-I §I1): ranked search over every kind this node holds,
// from its index; the file scan above stays the fallback while the index
// is first built.

/// What a search asks for. The same fields come over the mesh.
#[derive(Debug, Clone, Default, serde::Deserialize, serde::Serialize)]
pub struct Params {
    pub q: String,
    #[serde(default)]
    pub limit: Option<usize>,
    /// Repo handle or path (this node's repos only): the file scan.
    #[serde(default)]
    pub repo: Option<String>,
    /// A project's id or name: its rows, and its members' transcripts.
    #[serde(default)]
    pub project: Option<String>,
    #[serde(default)]
    pub agent: Option<String>,
    /// Kinds, comma-separated: transcript, file, brief, decision, memory,
    /// work, message. Empty: every kind.
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub since: Option<f64>,
    #[serde(default)]
    pub until: Option<f64>,
}

impl Params {
    fn limit(&self) -> usize {
        self.limit.unwrap_or(200).clamp(1, 1000)
    }
    fn kinds(&self) -> Vec<String> {
        self.kind
            .as_deref()
            .unwrap_or("")
            .split(',')
            .map(|k| k.trim().to_owned())
            .filter(|k| !k.is_empty())
            .collect()
    }
}

/// This node's answer: ranked `results` of every kind, and the transcript
/// hits grouped as `sessions` (the shape older consoles read).
pub fn search_node(inner: &Arc<NodeInner>, p: &Params) -> Value {
    let limit = p.limit();
    let ix = crate::index::get(inner).filter(|i| i.ready());
    let Some(ix) = ix.filter(|_| p.repo.is_none()) else {
        // The index is still being built (or a repo filter asks for the
        // scan): read the files, transcripts only.
        let r = search_local(inner, &p.q, limit, p.repo.as_deref());
        let results: Vec<Value> = r
            .sessions
            .iter()
            .flat_map(|sv| {
                sv["hits"]
                    .as_array()
                    .cloned()
                    .unwrap_or_default()
                    .into_iter()
                    .map(move |h| {
                        json!({
                            "kind": "transcript",
                            "title": sv["title"],
                            "snippet": h["snippet"],
                            "agent": sv["agent"],
                            "place": h["uuid"],
                            "at": sv["modified"],
                            "rank": 0.0,
                            "extra": {
                                "session_id": sv["session_id"], "repo": sv["repo"],
                                "repo_handle": sv["repo_handle"], "harness": sv["harness"],
                                "replica": sv["replica"], "home": sv["home"],
                                "role": h["role"], "timestamp": h["timestamp"],
                            },
                        })
                    })
            })
            .collect();
        return json!({ "sessions": r.sessions, "scanned": r.scanned, "results": results, "indexed": false });
    };
    let boards = inner.store.boards(false).unwrap_or_default();
    let project = p.project.as_deref().and_then(|want| {
        boards
            .iter()
            .find(|b| b.id == want)
            .or_else(|| boards.iter().find(|b| b.name.eq_ignore_ascii_case(want)))
    });
    if p.project.is_some() && project.is_none() {
        return json!({ "sessions": [], "scanned": 0, "results": [], "indexed": true });
    }
    let members: Vec<String> = project
        .map(|b| crate::topology::board_panes(inner, b))
        .unwrap_or_default();
    let names: HashMap<&str, &str> = boards
        .iter()
        .map(|b| (b.id.as_str(), b.name.as_str()))
        .collect();
    // A filter after the query: fetch more than the limit to fill it.
    let filtered = project.is_some() || p.agent.is_some();
    let want = if filtered {
        (limit * 5).min(5000)
    } else {
        limit
    };
    let hits: Vec<crate::index::Hit> = ix
        .query(&p.q, &p.kinds(), p.since, p.until, want)
        .into_iter()
        .filter(|h| match project {
            None => true,
            Some(b) => {
                h.project == b.id
                    || (h.kind == "transcript"
                        && !h.agent.is_empty()
                        && members
                            .iter()
                            .any(|m| crate::project_memory::same_agent(m, &h.agent)))
            }
        })
        .filter(|h| {
            p.agent
                .as_deref()
                .is_none_or(|a| crate::project_memory::same_agent(a, &h.agent))
        })
        .take(limit)
        .collect();
    let results: Vec<Value> = hits
        .iter()
        .map(|h| {
            json!({
                "kind": h.kind,
                "title": if h.title.is_empty() { h.extra["title"].as_str().unwrap_or("").to_owned() } else { h.title.clone() },
                "snippet": h.snippet_json(),
                "project": (!h.project.is_empty()).then_some(&h.project),
                "project_name": names.get(h.project.as_str()),
                "agent": (!h.agent.is_empty()).then_some(&h.agent),
                "place": h.place,
                "at": h.at,
                "rank": h.rank,
                "extra": h.extra,
            })
        })
        .collect();
    // The transcript hits, grouped by session, best session first.
    let mut order: Vec<(String, String)> = Vec::new();
    let mut groups: HashMap<(String, String), Value> = HashMap::new();
    for h in hits.iter().filter(|h| h.kind == "transcript") {
        let e = &h.extra;
        let key = (
            e["home"].as_str().unwrap_or("").to_owned(),
            e["session_id"].as_str().unwrap_or("").to_owned(),
        );
        let g = groups.entry(key.clone()).or_insert_with(|| {
            order.push(key.clone());
            json!({
                "session_id": e["session_id"], "repo": e["repo"], "repo_handle": e["repo_handle"],
                "agent": (!h.agent.is_empty()).then_some(&h.agent), "harness": e["harness"],
                "title": e["title"], "modified": h.at, "replica": e["replica"], "home": e["home"],
                "hits": [],
            })
        });
        if g["modified"].as_f64().unwrap_or(0.0) < h.at {
            g["modified"] = json!(h.at);
        }
        let hits = g["hits"].as_array_mut().unwrap();
        if hits.len() < PER_SESSION {
            hits.push(json!({
                "uuid": h.place, "role": e["role"], "timestamp": e["timestamp"],
                "snippet": h.snippet_json(),
            }));
        }
    }
    let sessions: Vec<Value> = order
        .into_iter()
        .filter_map(|k| groups.remove(&k))
        .collect();
    json!({ "sessions": sessions, "scanned": 0, "results": results, "indexed": true })
}

/// A search across the mesh: this node's answer and every linked peer's,
/// merged. Results by rank; sessions one per (home, session), newest first.
pub async fn search_mesh(inner: &Arc<NodeInner>, p: Params, mesh: bool) -> Value {
    let limit = p.limit();
    let me = inner
        .mesh()
        .map(|m| m.identity.node.clone())
        .unwrap_or_else(|| "this node".into());
    let local = {
        let (inner, p) = (inner.clone(), p.clone());
        tokio::task::spawn_blocking(move || search_node(&inner, &p))
            .await
            .unwrap_or(Value::Null)
    };
    let tag = |mut v: Value, node: &str| {
        v["node"] = json!(node);
        v
    };
    let mut sessions: Vec<Value> = local["sessions"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .map(|v| tag(v, &me))
        .collect();
    let mut results: Vec<Value> = local["results"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .map(|v| tag(v, &me))
        .collect();
    let mut scanned = local["scanned"].as_u64().unwrap_or(0);
    let mut indexed = vec![json!({ "node": me, "indexed": local["indexed"] })];
    let mut nodes_asked = vec![me.clone()];
    let mut nodes_failed: Vec<String> = Vec::new();
    if mesh && p.repo.is_none() {
        if let Some(m) = inner.mesh() {
            let calls = m
                .node_peers()
                .into_iter()
                .filter(|peer| m.link_up(&peer.cert.node))
                .map(|peer| {
                    let (m, p) = (m.clone(), p.clone());
                    async move {
                        let name = peer.cert.node.clone();
                        let r = m
                            .api_call(
                                &name,
                                "search",
                                "",
                                json!(p),
                                std::time::Duration::from_secs(25),
                            )
                            .await
                            .ok();
                        (name, r)
                    }
                });
            for (name, r) in futures_util::future::join_all(calls).await {
                nodes_asked.push(name.clone());
                let Some(v) = r else {
                    nodes_failed.push(name);
                    continue;
                };
                scanned += v["scanned"].as_u64().unwrap_or(0);
                indexed.push(json!({ "node": name, "indexed": v.get("indexed").cloned().unwrap_or(json!(false)) }));
                // A replica a peer holds of OUR session is ours: the live
                // copy is here, and the local pass already saw it.
                let ours = |x: &Value| {
                    let rep = x["replica"]
                        .as_bool()
                        .or_else(|| x["extra"]["replica"].as_bool())
                        == Some(true);
                    let home = x["home"].as_str().or_else(|| x["extra"]["home"].as_str());
                    rep && home == Some(me.as_str())
                };
                for sv in v["sessions"].as_array().cloned().unwrap_or_default() {
                    if !ours(&sv) {
                        sessions.push(tag(sv, &name));
                    }
                }
                let theirs = v["results"].as_array().cloned();
                // A peer before the index answers sessions only.
                let theirs = theirs.unwrap_or_else(|| {
                    v["sessions"].as_array().cloned().unwrap_or_default().iter().flat_map(|sv| {
                        sv["hits"].as_array().cloned().unwrap_or_default().into_iter().map(move |h| json!({
                            "kind": "transcript", "title": sv["title"], "snippet": h["snippet"],
                            "agent": sv["agent"], "place": h["uuid"], "at": sv["modified"], "rank": 0.0,
                            "extra": { "session_id": sv["session_id"], "repo": sv["repo"], "repo_handle": sv["repo_handle"],
                                       "harness": sv["harness"], "replica": sv["replica"], "home": sv["home"],
                                       "role": h["role"], "timestamp": h["timestamp"] },
                        }))
                    }).collect()
                });
                for r in theirs {
                    if !ours(&r) {
                        results.push(tag(r, &name));
                    }
                }
            }
        }
    }
    // One row per (home node, session): a replica held elsewhere duplicates
    // its home's live copy when the home answered.
    let is_replica = |x: &Value| x["replica"].as_bool().unwrap_or(false);
    sessions.sort_by(|a, b| {
        is_replica(a).cmp(&is_replica(b)).then_with(|| {
            b["modified"]
                .as_f64()
                .unwrap_or(0.0)
                .total_cmp(&a["modified"].as_f64().unwrap_or(0.0))
        })
    });
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for sv in sessions {
        let home = sv["home"]
            .as_str()
            .or_else(|| sv["node"].as_str())
            .unwrap_or("")
            .to_owned();
        let sid = sv["session_id"].as_str().unwrap_or("").to_owned();
        if seen.insert((home, sid)) {
            out.push(sv);
        }
    }
    out.sort_by(|a, b| {
        b["modified"]
            .as_f64()
            .unwrap_or(0.0)
            .total_cmp(&a["modified"].as_f64().unwrap_or(0.0))
    });
    out.truncate(limit);
    // Results: a transcript row once (its live copy before a replica's),
    // then by rank (bm25: lower is better).
    results.sort_by(|a, b| is_replica(&a["extra"]).cmp(&is_replica(&b["extra"])));
    let mut seen = HashSet::new();
    results.retain(|r| {
        if r["kind"] == "message" {
            // A notice goes to each member as its own message: one copy.
            return seen.insert((
                r["kind"].to_string(),
                r["agent"].to_string(),
                String::new(),
                r["snippet"].to_string(),
            ));
        }
        if r["kind"] != "transcript" {
            // Project rows replicate to every member's node: one copy.
            return seen.insert((
                r["kind"].to_string(),
                r["project"].to_string(),
                r["place"].to_string(),
                r["snippet"].to_string(),
            ));
        }
        let e = &r["extra"];
        seen.insert((
            e["home"].to_string(),
            e["session_id"].to_string(),
            r["place"].to_string(),
            String::new(),
        ))
    });
    results.sort_by(|a, b| {
        a["rank"]
            .as_f64()
            .unwrap_or(0.0)
            .total_cmp(&b["rank"].as_f64().unwrap_or(0.0))
    });
    results.truncate(limit);
    json!({
        "sessions": out,
        "results": results,
        "scanned": scanned,
        "indexed": indexed,
        "nodes": nodes_asked,
        "nodes_failed": nodes_failed,
    })
}

/// The cheap gate: does the file contain the needle at all, case-folded?
fn file_mentions(path: &Path, needle_lc: &str) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    if meta.len() > MAX_FILE_BYTES {
        return false;
    }
    let Ok(bytes) = std::fs::read(path) else {
        return false;
    };
    // JSON escapes newlines and quotes, so a needle with either would miss
    // here; the item pass below sees the real text. Gate on the first
    // "word" then, which is never escaped.
    let probe = needle_lc.split_whitespace().next().unwrap_or(needle_lc);
    let text = String::from_utf8_lossy(&bytes).to_lowercase();
    text.contains(probe)
}

/// The items carrying the needle, newest first, capped. Text is the user
/// or assistant text plus a tool chip's visible fields (name, summary,
/// path, command).
fn hits_in(items: &[Value], needle_lc: &str) -> Vec<Value> {
    let mut hits = Vec::new();
    for it in items.iter().rev() {
        let mut fields: Vec<String> = Vec::new();
        if let Some(t) = it.get("text").and_then(|t| t.as_str()) {
            fields.push(t.to_owned());
        }
        if let Some(tools) = it.get("tools").and_then(|t| t.as_array()) {
            for t in tools {
                let parts: Vec<&str> = ["name", "summary", "path", "command"]
                    .iter()
                    .filter_map(|k| t.get(k).and_then(|v| v.as_str()))
                    .collect();
                if !parts.is_empty() {
                    fields.push(parts.join(" "));
                }
            }
        }
        let Some((field, pos)) = fields
            .iter()
            .find_map(|f| f.to_lowercase().find(needle_lc).map(|p| (f, p)))
        else {
            continue;
        };
        hits.push(json!({
            "uuid": it.get("uuid"),
            "role": it.get("role"),
            "timestamp": it.get("timestamp"),
            "snippet": snippet_around(field, pos, needle_lc.len()),
        }));
        if hits.len() >= PER_SESSION {
            break;
        }
    }
    hits.reverse();
    hits
}

/// About 90 chars either side of the match, on char boundaries, with the
/// match's own offset so the console can highlight it.
fn snippet_around(text: &str, byte_pos: usize, needle_len: usize) -> Value {
    // `find` on the lowercased copy can drift from the original for
    // multi-byte case folds; clamp to boundaries rather than trust it.
    let mut start = byte_pos.min(text.len());
    while !text.is_char_boundary(start) {
        start -= 1;
    }
    let mut end = (start + needle_len).min(text.len());
    while !text.is_char_boundary(end) {
        end += 1;
    }
    let before: String = text[..start]
        .chars()
        .rev()
        .take(90)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    let after: String = text[end..].chars().take(90).collect();
    let cut_before = before.chars().count() < text[..start].chars().count();
    let cut_after = after.chars().count() < text[end..].chars().count();
    let matched = &text[start..end];
    json!({
        "before": format!("{}{}", if cut_before { "…" } else { "" }, before.replace('\n', " ")),
        "match": matched,
        "after": format!("{}{}", after.replace('\n', " "), if cut_after { "…" } else { "" }),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_in_text_and_tools() {
        let items = vec![
            json!({ "role": "user", "text": "let's decide on Postgres", "uuid": "a" }),
            json!({ "role": "assistant", "text": "ok", "tools": [{ "name": "Edit", "path": "db/postgres.rs" }], "uuid": "b" }),
            json!({ "role": "assistant", "text": "unrelated", "uuid": "c" }),
        ];
        let hits = hits_in(&items, "postgres");
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0]["uuid"], "a");
        assert_eq!(hits[0]["snippet"]["match"], "Postgres");
        assert_eq!(hits[1]["uuid"], "b");
    }

    #[test]
    fn snippet_is_bounded() {
        let long = format!("{}needle{}", "x".repeat(200), "y".repeat(200));
        let s = snippet_around(&long, 200, 6);
        assert!(s["before"].as_str().unwrap().starts_with('…'));
        assert!(s["after"].as_str().unwrap().ends_with('…'));
        assert_eq!(s["match"], "needle");
    }
}
