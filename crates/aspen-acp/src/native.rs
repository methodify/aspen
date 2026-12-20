//! Sessions the agent keeps itself (PROPOSALS-2026-12-S §S4): the ones
//! started outside Aspen, listed by ACP `session/list` so the console can
//! offer to pick one up. Picking one up starts an agent that resumes it;
//! the start path loads it (`session/load`) and journals the replay, and
//! from then on it is an ordinary journaled session.
//!
//! Listing means starting the agent, so it runs on its own thread and the
//! answer is cached per folder; a caller gets the last answer at once and a
//! fresh one on a later call.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{bail, Result};
use serde_json::{json, Value};

use aspen_core::jsonrpc::{Launch, RpcClient};

use crate::caps::{version_at_least, AgentInit};
use crate::flavor::Flavor;

/// How long one folder's list stays fresh.
const FRESH: Duration = Duration::from_secs(60);
/// How long a listing may take before it is given up.
const LIST_TIMEOUT: Duration = Duration::from_secs(20);
/// At most this many pages of `session/list`.
const MAX_PAGES: usize = 10;

#[derive(Debug, Clone, PartialEq)]
pub struct NativeSession {
    pub session_id: String,
    pub title: Option<String>,
    /// `updatedAt` as epoch seconds; 0 when the agent didn't say.
    pub updated: f64,
}

#[derive(Default)]
struct Entry {
    at: Option<Instant>,
    rows: Vec<NativeSession>,
    busy: bool,
}

pub struct NativeLister {
    flavor: Arc<dyn Flavor>,
    bin: PathBuf,
    cache: Arc<Mutex<HashMap<PathBuf, Entry>>>,
}

impl NativeLister {
    pub fn new(flavor: Arc<dyn Flavor>, bin: PathBuf) -> NativeLister {
        NativeLister {
            flavor,
            bin,
            cache: Default::default(),
        }
    }

    /// The last list for `repo`, and a refresh in the background when it is
    /// missing or stale. The first call for a folder returns nothing.
    pub fn cached(&self, repo: &Path) -> Vec<NativeSession> {
        let key = repo.canonicalize().unwrap_or_else(|_| repo.to_path_buf());
        let mut cache = self.cache.lock().unwrap();
        let e = cache.entry(key.clone()).or_default();
        let stale = e.at.is_none_or(|t| t.elapsed() > FRESH);
        if stale && !e.busy {
            e.busy = true;
            let (flavor, bin, cache) = (self.flavor.clone(), self.bin.clone(), self.cache.clone());
            std::thread::spawn(move || {
                let rows = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .map_err(anyhow::Error::from)
                    .and_then(|rt| rt.block_on(list(flavor.as_ref(), &bin, &key)));
                let mut cache = cache.lock().unwrap();
                let e = cache.entry(key.clone()).or_default();
                e.busy = false;
                e.at = Some(Instant::now());
                match rows {
                    Ok(rows) => e.rows = rows,
                    Err(err) => {
                        tracing::debug!(
                            "{}: session/list in {}: {err:#}",
                            flavor.binary(),
                            key.display()
                        )
                    }
                }
            });
        }
        e.rows.clone()
    }
}

/// One listing: start the agent in `cwd`, `initialize`, page through
/// `session/list`, stop it.
pub async fn list(flavor: &dyn Flavor, bin: &Path, cwd: &Path) -> Result<Vec<NativeSession>> {
    let launch = Launch {
        program: bin.to_string_lossy().into_owned(),
        args: flavor.args(),
        cwd: cwd.to_path_buf(),
        env: flavor.env(),
        env_remove: flavor.env_remove(),
        harness: flavor.harness().as_str().into(),
    };
    let (rpc, _inbound) = RpcClient::spawn(&launch)?;
    let out = tokio::time::timeout(LIST_TIMEOUT, async {
        let init = AgentInit::parse(
            &rpc.call(
                "initialize",
                json!({
                    "protocolVersion": 1,
                    "clientCapabilities": { "fs": { "readTextFile": false, "writeTextFile": false }, "terminal": false },
                    "clientInfo": { "name": "aspen", "version": env!("CARGO_PKG_VERSION") },
                }),
                LIST_TIMEOUT,
            )
            .await?,
        );
        if !init.list {
            bail!("{} doesn't list its sessions", flavor.binary());
        }
        if let Some(v) = &init.version {
            if !version_at_least(v, flavor.min_version()) {
                bail!("{} {v} is below {}", flavor.binary(), flavor.min_version());
            }
        }
        let dir = cwd.to_string_lossy().into_owned();
        let mut rows = Vec::new();
        let mut cursor: Option<String> = None;
        for _ in 0..MAX_PAGES {
            let mut p = json!({ "cwd": dir });
            if let Some(c) = &cursor {
                p["cursor"] = json!(c);
            }
            let page = rpc.call("session/list", p, LIST_TIMEOUT).await?;
            rows.extend(parse_page(&page, cwd));
            cursor = page
                .get("nextCursor")
                .and_then(|c| c.as_str())
                .map(str::to_owned);
            if cursor.is_none() {
                break;
            }
        }
        Ok(rows)
    })
    .await;
    rpc.kill();
    // Give the kill a moment to land before this runtime goes away.
    tokio::time::sleep(Duration::from_millis(200)).await;
    match out {
        Ok(r) => r,
        Err(_) => bail!("{} took too long to list its sessions", flavor.binary()),
    }
}

/// One `session/list` answer's sessions in `cwd`.
pub fn parse_page(page: &Value, cwd: &Path) -> Vec<NativeSession> {
    page.get("sessions")
        .and_then(|s| s.as_array())
        .into_iter()
        .flatten()
        .filter(|s| {
            s.get("cwd")
                .and_then(|c| c.as_str())
                .is_none_or(|c| crate::store::same_dir(Path::new(c), cwd))
        })
        .filter_map(|s| {
            Some(NativeSession {
                session_id: s.get("sessionId")?.as_str()?.to_owned(),
                title: s
                    .get("title")
                    .and_then(|t| t.as_str())
                    .filter(|t| !t.trim().is_empty())
                    .map(str::to_owned),
                updated: s
                    .get("updatedAt")
                    .and_then(|u| u.as_str())
                    .and_then(epoch_of)
                    .unwrap_or(0.0),
            })
        })
        .collect()
}

/// RFC 3339 (`2026-12-20T01:18:35Z`, fractions and offsets allowed) as
/// epoch seconds.
pub fn epoch_of(t: &str) -> Option<f64> {
    let n = |r: std::ops::Range<usize>| t.get(r)?.parse::<i64>().ok();
    let (y, mo, d) = (n(0..4)?, n(5..7)?, n(8..10)?);
    let (h, mi, s) = (n(11..13)?, n(14..16)?, n(17..19)?);
    let mut rest = &t[19..];
    let mut frac = 0.0;
    if let Some(r) = rest.strip_prefix('.') {
        let digits = r.find(|c: char| !c.is_ascii_digit()).unwrap_or(r.len());
        frac = format!("0.{}", &r[..digits]).parse().unwrap_or(0.0);
        rest = &r[digits..];
    }
    let offset = match rest {
        "Z" | "z" | "" => 0,
        o if o.len() == 6 => {
            let sign = if o.starts_with('-') { -1 } else { 1 };
            sign * (o[1..3].parse::<i64>().ok()? * 3600 + o[4..6].parse::<i64>().ok()? * 60)
        }
        _ => return None,
    };
    // Days since 1970-01-01 from a civil date (Howard Hinnant's algorithm).
    let y = if mo <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (mo + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some((days * 86_400 + h * 3600 + mi * 60 + s - offset) as f64 + frac)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_a_recorded_page() {
        let page = json!({"sessions": [
            {"sessionId": "6630ddb9", "cwd": "/work", "title": "Run Shell Command Ls -La", "updatedAt": "2026-12-20T01:18:35Z"},
            {"sessionId": "af4b54fe", "cwd": "/elsewhere", "title": "Other folder"},
            {"sessionId": "b1", "title": " "},
        ]});
        let rows = parse_page(&page, Path::new("/work"));
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].session_id, "6630ddb9");
        assert_eq!(rows[0].title.as_deref(), Some("Run Shell Command Ls -La"));
        assert!(rows[0].updated > 1.79e9);
        assert_eq!(rows[1].title, None);
        assert_eq!(rows[1].updated, 0.0);
    }

    #[test]
    fn reads_rfc3339() {
        assert_eq!(epoch_of("1970-01-01T00:00:00Z"), Some(0.0));
        assert_eq!(epoch_of("2026-12-20T01:18:35Z"), Some(1_797_729_515.0));
        assert_eq!(
            epoch_of("2026-12-20T02:18:35.5+01:00"),
            Some(1_797_729_515.5)
        );
        assert_eq!(epoch_of("soon"), None);
    }
}

#[cfg(test)]
mod live {
    /// Against the installed agy: `cargo test -p aspen-acp native::live -- --ignored`.
    #[tokio::test]
    #[ignore]
    async fn lists_with_the_installed_agy() {
        let bin = crate::adapter::resolve(None).expect("agy installed");
        let dir = std::env::var("AGY_LIST_DIR").unwrap_or_else(|_| ".".into());
        let rows = super::list(&crate::flavor::Agy, &bin, std::path::Path::new(&dir)).await;
        println!("{rows:?}");
        rows.unwrap();
    }
}
