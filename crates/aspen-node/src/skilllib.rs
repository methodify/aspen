//! Skills from Aspen (PROPOSALS-2026-11-F).
//!
//! The mesh keeps a skill library (the `skills` table, synced like
//! templates). Each Claude agent gets one extra plugin folder, written by
//! its node under `<data>/skills/agents/<agent>/`: a plugin named `aspen`
//! holding the skills that apply to that agent. Every Claude agent gets
//! the folder, empty or not, so a skill added later reaches it: on any
//! change the node rewrites each running agent's folder and reloads its
//! plugins.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{bail, Result};
use serde_json::{json, Value};

use crate::node::NodeInner;
use crate::store::Template;

/// The plugin's name: the agent sees `aspen:<skill>`.
pub const PLUGIN: &str = "aspen";

/// A skill's name: lowercase letters, digits and hyphens.
pub fn valid_name(n: &str) -> bool {
    !n.is_empty()
        && n.len() <= 64
        && n.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        && !n.starts_with('-')
}

/// Whether a skill applies to this agent: its scopes, any of which may
/// enclose it (none, or `everywhere`, is everyone).
pub fn applies(
    spec: &Value,
    node: &str,
    repo_handle: &str,
    agent: &str,
    projects: &[String],
) -> bool {
    let scopes = spec
        .get("scopes")
        .and_then(|s| s.as_array())
        .cloned()
        .unwrap_or_default();
    if scopes.is_empty() {
        return true;
    }
    let bare_agent = agent.split('@').take(2).collect::<Vec<_>>().join("@");
    scopes.iter().any(|sc| {
        let kind = sc.get("kind").and_then(|k| k.as_str()).unwrap_or("");
        let value = sc.get("value").and_then(|v| v.as_str()).unwrap_or("");
        match kind {
            "everywhere" | "mesh" => true,
            "node" => value.eq_ignore_ascii_case(node),
            "repo" => value == repo_handle,
            "project" => projects.iter().any(|p| p == value),
            "agent" => {
                // Written either way: `x@repo` or `x@repo@node`.
                value == agent
                    || value == bare_agent
                    || crate::addr::strip_node(value, node) == bare_agent
            }
            _ => false,
        }
    })
}

/// The `SKILL.md` as written to disk: the operator's text, with
/// frontmatter (name, description) added when it has none.
pub fn skill_md(name: &str, spec: &Value) -> String {
    let body = spec.get("body").and_then(|b| b.as_str()).unwrap_or("");
    if body.trim_start().starts_with("---") {
        return body.to_owned();
    }
    let desc = spec
        .get("description")
        .and_then(|d| d.as_str())
        .unwrap_or("")
        .replace('\n', " ");
    format!("---\nname: {name}\ndescription: {desc}\n---\n\n{body}")
}

fn agents_dir(inner: &NodeInner) -> Option<PathBuf> {
    Some(inner.data_dir.as_deref()?.join("skills").join("agents"))
}

/// The folder for one agent (its local key, made path-safe).
pub fn folder(inner: &NodeInner, agent: &str) -> Option<PathBuf> {
    let safe: String = agent
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    Some(agents_dir(inner)?.join(safe))
}

/// The skills that apply to an agent (on this node): name → SKILL.md.
pub fn for_agent(inner: &Arc<NodeInner>, agent: &str, repo: &Path) -> BTreeMap<String, String> {
    let node = inner.node_name();
    let handle = inner
        .store
        .repo(repo)
        .ok()
        .flatten()
        .map(|r| r.handle)
        .unwrap_or_else(|| crate::addr::repo_of(agent).unwrap_or("").to_owned());
    let projects: Vec<String> = crate::projects::of_agent(inner, agent)
        .into_iter()
        .map(|b| b.id)
        .collect();
    inner
        .store
        .skills(false)
        .unwrap_or_default()
        .into_iter()
        .filter(|t| valid_name(&t.name) && applies(&t.spec, &node, &handle, agent, &projects))
        .map(|t| (t.name.clone(), skill_md(&t.name, &t.spec)))
        .collect()
}

/// Write an agent's `aspen` plugin folder to hold exactly `skills`.
/// Returns the folder and whether anything on disk changed.
pub fn write_folder(dir: &Path, skills: &BTreeMap<String, String>) -> Result<bool> {
    let mut changed = false;
    let manifest = dir.join(".claude-plugin").join("plugin.json");
    let m = serde_json::to_string_pretty(&json!({
        "name": PLUGIN,
        "description": "Skills from Aspen's library, for this agent",
        "version": "1.0.0",
    }))?;
    if std::fs::read_to_string(&manifest).ok().as_deref() != Some(m.as_str()) {
        std::fs::create_dir_all(manifest.parent().unwrap())?;
        std::fs::write(&manifest, m)?;
        changed = true;
    }
    let sk = dir.join("skills");
    std::fs::create_dir_all(&sk)?;
    for (name, text) in skills {
        if !valid_name(name) {
            bail!("not a skill name: {name:?}");
        }
        let f = sk.join(name).join("SKILL.md");
        if std::fs::read_to_string(&f).ok().as_deref() != Some(text.as_str()) {
            std::fs::create_dir_all(f.parent().unwrap())?;
            std::fs::write(&f, text)?;
            changed = true;
        }
    }
    // Skills that no longer apply leave.
    if let Ok(rd) = std::fs::read_dir(&sk) {
        for e in rd.flatten() {
            let n = e.file_name().to_string_lossy().into_owned();
            if !skills.contains_key(&n) && e.path().is_dir() {
                let _ = std::fs::remove_dir_all(e.path());
                changed = true;
            }
        }
    }
    Ok(changed)
}

/// Prepare an agent's folder at spawn: the `--plugin-dir` to add.
pub fn prepare(inner: &Arc<NodeInner>, agent: &str, repo: &Path) -> Option<String> {
    let dir = folder(inner, agent)?;
    let skills = for_agent(inner, agent, repo);
    match write_folder(&dir, &skills) {
        Ok(_) => Some(dir.to_string_lossy().into_owned()),
        Err(e) => {
            tracing::warn!(agent, err = %e, "skills folder not written");
            None
        }
    }
}

/// After the library changed: rewrite every running Claude agent's folder
/// and reload the plugins of those whose skills changed.
pub fn refresh_live(inner: &Arc<NodeInner>) {
    let inner = inner.clone();
    tokio::spawn(async move {
        let agents = inner.store.agents().unwrap_or_default();
        for a in agents {
            // Claude reloads its plugins; Codex its skills root (§B-4).
            if inner.live(&a.name).is_none() {
                continue;
            }
            let Some(dir) = folder(&inner, &a.name) else {
                continue;
            };
            let skills = for_agent(&inner, &a.name, &a.repo);
            match write_folder(&dir, &skills) {
                Ok(true) => {
                    if let Some(sess) = inner.live(&a.name) {
                        if let Err(e) = sess.handle.reload().await {
                            tracing::warn!(agent = %a.name, err = %e, "skills changed; plugins not reloaded");
                        }
                    }
                }
                Ok(false) => {}
                Err(e) => tracing::warn!(agent = %a.name, err = %e, "skills folder not written"),
            }
        }
    });
}

/// A skill row for the API (the library as the console reads it).
pub fn row_json(t: &Template) -> Value {
    json!({
        "id": t.id, "name": t.name, "updated_at": t.updated_at, "deleted": t.deleted,
        "description": t.spec.get("description"),
        "body": t.spec.get("body"),
        "scopes": t.spec.get("scopes").cloned().unwrap_or_else(|| json!([])),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_skill_applies_where_its_scopes_say() {
        let every = json!({});
        assert!(applies(&every, "a", "deck", "main@deck", &[]));
        let node = json!({ "scopes": [{ "kind": "node", "value": "B" }] });
        assert!(applies(&node, "b", "deck", "main@deck", &[]));
        assert!(!applies(&node, "a", "deck", "main@deck", &[]));
        let proj = json!({ "scopes": [{ "kind": "project", "value": "p1" }] });
        assert!(applies(&proj, "a", "deck", "main@deck", &["p1".into()]));
        assert!(!applies(&proj, "a", "deck", "main@deck", &[]));
        let agent = json!({ "scopes": [{ "kind": "agent", "value": "main@deck@a" }] });
        assert!(applies(&agent, "a", "deck", "main@deck", &[]));
        assert!(!applies(&agent, "a", "deck", "lane@deck", &[]));
        assert!(valid_name("house-writing-style"));
        assert!(!valid_name("House Style"));
        assert!(!valid_name("../x"));
    }

    #[test]
    fn the_folder_holds_exactly_the_skills_that_apply() {
        let t = tempfile::tempdir().unwrap();
        let dir = t.path().join("main_deck");
        let mut s = BTreeMap::new();
        s.insert(
            "house-writing-style".to_string(),
            skill_md(
                "house-writing-style",
                &json!({ "description": "Write plainly.", "body": "Say what happens." }),
            ),
        );
        assert!(write_folder(&dir, &s).unwrap());
        let md = std::fs::read_to_string(dir.join("skills/house-writing-style/SKILL.md")).unwrap();
        assert!(md.starts_with("---\nname: house-writing-style\ndescription: Write plainly.\n---"));
        assert!(dir.join(".claude-plugin/plugin.json").is_file());
        // The same again changes nothing; a skill withdrawn leaves.
        assert!(!write_folder(&dir, &s).unwrap());
        assert!(write_folder(&dir, &BTreeMap::new()).unwrap());
        assert!(!dir.join("skills/house-writing-style").exists());
    }
}
