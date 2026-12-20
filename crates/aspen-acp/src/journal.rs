//! Aspen's own record of an ACP session (PROPOSALS-2026-12-S §S1): every
//! message in and out, raw, one JSON object per line, plus marks of its own
//! (`meta` first, `turn_started` with Aspen's message id). The agent's own
//! store is private to it; this file is what history, usage, replication and
//! migration read. Raw messages mean a fix to the reader applies to old
//! sessions too.
//!
//! A line: `{"t": <epoch secs>, "dir": "in" | "out" | "mark", "msg": {…}}`;
//! a prompt's answer also carries `"for": "session/prompt"`.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use anyhow::{Context, Result};
use serde_json::{json, Value};

pub fn now() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

/// The journal file for a session id under a root.
pub fn path_for(root: &Path, sid: &str) -> PathBuf {
    root.join(format!("{sid}.ndjson"))
}

pub struct Journal {
    path: PathBuf,
    file: Mutex<Option<std::fs::File>>,
}

impl Journal {
    /// Open (or create) the journal for `sid`. A new file starts with the
    /// `meta` mark.
    pub fn open(root: &Path, sid: &str, meta: Value) -> Result<Journal> {
        std::fs::create_dir_all(root).with_context(|| format!("creating {}", root.display()))?;
        let path = path_for(root, sid);
        let fresh = std::fs::metadata(&path)
            .map(|m| m.len() == 0)
            .unwrap_or(true);
        let f = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .with_context(|| format!("opening {}", path.display()))?;
        let j = Journal {
            path,
            file: Mutex::new(Some(f)),
        };
        if fresh {
            let mut m = meta;
            m["mark"] = json!("meta");
            j.line(json!({ "t": now(), "dir": "mark", "msg": m }));
        }
        Ok(j)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    fn line(&self, v: Value) {
        let mut g = self.file.lock().unwrap();
        if let Some(f) = g.as_mut() {
            let mut s = v.to_string();
            s.push('\n');
            if f.write_all(s.as_bytes()).is_err() {
                tracing::warn!(path = %self.path.display(), "could not write the ACP journal");
                *g = None;
            }
        }
    }

    /// A message from the agent.
    pub fn inbound(&self, msg: &Value) {
        self.line(json!({ "t": now(), "dir": "in", "msg": msg }));
    }

    /// A message to the agent.
    pub fn outbound(&self, msg: &Value) {
        self.line(json!({ "t": now(), "dir": "out", "msg": msg }));
    }

    /// The answer to a request of ours (the RPC client consumes answers, so
    /// the session records the ones history needs).
    pub fn answer(&self, method: &str, id: u64, result: std::result::Result<&Value, &str>) {
        let msg = match result {
            Ok(r) => json!({ "id": id, "result": r }),
            Err(e) => json!({ "id": id, "error": { "message": e } }),
        };
        self.line(json!({ "t": now(), "dir": "in", "for": method, "msg": msg }));
    }

    pub fn mark(&self, mark: &str, mut fields: Value) {
        if !fields.is_object() {
            fields = json!({});
        }
        fields["mark"] = json!(mark);
        self.line(json!({ "t": now(), "dir": "mark", "msg": fields }));
    }
}

/// Every line of a journal (bad lines skipped).
pub fn read(path: &Path) -> Result<Vec<Value>> {
    let text =
        std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    Ok(text
        .lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect())
}

/// The `meta` mark (the first line), cheaply: only the first line is read.
pub fn meta(path: &Path) -> Option<Value> {
    use std::io::BufRead;
    let f = std::fs::File::open(path).ok()?;
    let mut first = String::new();
    std::io::BufReader::new(f).read_line(&mut first).ok()?;
    let v: Value = serde_json::from_str(first.trim()).ok()?;
    (v.pointer("/msg/mark").and_then(|m| m.as_str()) == Some("meta")).then(|| v["msg"].clone())
}
