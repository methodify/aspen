//! Whether the node can write to its data folder (docs/SERVICING.md §8b,
//! w-e560). Two things say so: a small file written and synced every
//! minute, and `bus.db`'s own last result, read each time the store lets go
//! of it ([`Conn`]), so an error counts also when its caller drops it.
//! SQLite's error log wouldn't do: a commit that fails isn't in it.
//!
//! What they find is kept in memory and rides the host sample
//! ([`crate::hoststats`]) that every peer already gets: a disk that takes no
//! writes can still be told of.

use std::io::Write;
use std::ops::{Deref, DerefMut};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::node::NodeInner;
use crate::store::now_epoch;

/// How often the file is written.
const EVERY: Duration = Duration::from_secs(60);
/// A write that takes longer than this counts as failing.
const SLOW: Duration = Duration::from_secs(60);
/// Waited once more after [`SLOW`]: a laptop that slept through it finishes
/// the write in this time.
const AGAIN: Duration = Duration::from_secs(10);
/// The trouble is over when nothing failed for this long, so that a disk
/// that fails now and then doesn't tell you each time.
const CALM: f64 = 180.0;
/// A peer's word older than this isn't shown: nobody knows by now.
const STALE: f64 = 600.0;
/// The file. A backup leaves it out.
pub(crate) const FILE: &str = ".write-check";

/// What is wrong with a data folder.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Trouble {
    /// Epoch seconds, by that node's clock.
    pub since: f64,
    pub why: Why,
    /// The error as the system gave it.
    pub said: String,
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Why {
    /// No space left.
    Full,
    ReadOnly,
    /// A write doesn't end.
    Slow,
    /// Any other error, also one that a newer node has a word for.
    #[default]
    #[serde(other)]
    Failed,
}

impl Trouble {
    /// It in plain words.
    pub fn words(&self, node: &str) -> String {
        let why = match self.why {
            Why::Full => "The disk is full. Free some space on it.",
            Why::ReadOnly => "The folder is read-only.",
            Why::Slow => "A write has taken more than a minute, so the disk may be failing.",
            Why::Failed => "The disk may be failing. Check it, and copy what you need from it.",
        };
        format!("{node} can't save to its data folder, so what happens there may be lost. {why}")
    }
}

/// An error, and when it was seen.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Failure {
    at: f64,
    why: Why,
    said: String,
}

/// The store's connection. It keeps the last failed write.
pub(crate) struct Conn {
    conn: Mutex<Connection>,
    failed: Mutex<Option<Failure>>,
}

/// The connection, while it's locked.
pub(crate) struct Held<'a> {
    conn: MutexGuard<'a, Connection>,
    failed: &'a Mutex<Option<Failure>>,
}

impl Conn {
    pub fn new(conn: Connection) -> Self {
        Conn {
            conn: Mutex::new(conn),
            failed: Mutex::new(None),
        }
    }

    pub fn lock(&self) -> Result<Held<'_>, &'static str> {
        let conn = self.conn.lock().map_err(|_| "a query panicked before")?;
        Ok(Held {
            conn,
            failed: &self.failed,
        })
    }

    /// The last failed write since this was asked.
    pub fn take_failed(&self) -> Option<Failure> {
        self.failed.lock().ok()?.take()
    }
}

impl Deref for Held<'_> {
    type Target = Connection;
    fn deref(&self) -> &Connection {
        &self.conn
    }
}

impl DerefMut for Held<'_> {
    fn deref_mut(&mut self) -> &mut Connection {
        &mut self.conn
    }
}

impl Drop for Held<'_> {
    fn drop(&mut self) {
        // SAFETY: the connection is open and locked by this thread, and the
        // call only reads its last result.
        let code = unsafe { rusqlite::ffi::sqlite3_extended_errcode(self.conn.handle()) };
        let Some(why) = why_of_sqlite(code) else {
            return;
        };
        if let Ok(mut f) = self.failed.lock() {
            *f = Some(Failure {
                at: now_epoch(),
                why,
                said: format!("bus.db: {}", rusqlite::ffi::code_to_str(code)),
            });
        }
    }
}

/// What a SQLite result code says about the disk, if anything.
fn why_of_sqlite(code: i32) -> Option<Why> {
    match code & 0xff {
        rusqlite::ffi::SQLITE_IOERR => Some(Why::Failed),
        rusqlite::ffi::SQLITE_FULL => Some(Why::Full),
        _ => None,
    }
}

fn why_of_io(e: &std::io::Error) -> Why {
    use std::io::ErrorKind as K;
    match e.kind() {
        K::StorageFull | K::QuotaExceeded => Why::Full,
        K::ReadOnlyFilesystem | K::PermissionDenied => Why::ReadOnly,
        _ => Why::Failed,
    }
}

/// Write a small file to `dir` and sync it to the disk.
fn try_write(dir: &Path) -> std::io::Result<()> {
    let path = dir.join(FILE);
    let wrote = (|| {
        let mut f = std::fs::File::create(&path)?;
        f.write_all(&[0x5a; 4096])?;
        f.sync_all()
    })();
    let gone = std::fs::remove_file(&path);
    wrote.and(gone)
}

fn try_all(dirs: &[PathBuf]) -> Option<Failure> {
    dirs.iter().find_map(|d| {
        try_write(d).err().map(|e| Failure {
            at: now_epoch(),
            why: why_of_io(&e),
            said: format!("{}: {e}", d.display()),
        })
    })
}

/// Where the trouble stands, from where it stood and the last failure.
fn next(was: Option<&Trouble>, last: Option<&Failure>, now: f64) -> Option<Trouble> {
    let f = last.filter(|f| now - f.at < CALM)?;
    Some(Trouble {
        since: was.map_or(f.at, |t| t.since),
        why: f.why,
        said: f.said.clone(),
    })
}

/// Check every minute, and tell of the trouble when it starts.
pub fn spawn_loop(inner: Arc<NodeInner>) {
    let Some(data) = inner.data_dir.clone() else {
        return;
    };
    let mut dirs = vec![data.clone()];
    let db = crate::store::db_dir(&data);
    if db != data {
        dirs.push(db);
    }
    tokio::spawn(async move {
        let mut last: Option<Failure> = None;
        // A write that doesn't end is waited for: never two at a time.
        let mut running = None;
        loop {
            let mut task = running.take().unwrap_or_else(|| {
                let dirs = dirs.clone();
                tokio::task::spawn_blocking(move || try_all(&dirs))
            });
            let mut done = tokio::time::timeout(SLOW, &mut task).await;
            if done.is_err() {
                done = tokio::time::timeout(AGAIN, &mut task).await;
            }
            let tried = match done {
                Ok(r) => r.ok().flatten(),
                Err(_) => {
                    running = Some(task);
                    Some(Failure {
                        at: now_epoch(),
                        why: Why::Slow,
                        said: "a write to the data folder doesn't end".into(),
                    })
                }
            };
            // The database's error is the one that lost something.
            if let Some(f) = inner.store.take_failed().or(tried) {
                last = Some(f);
            }
            let was = inner.host.trouble();
            let is = next(was.as_ref(), last.as_ref(), now_epoch());
            inner.host.set_trouble(is.clone());
            match (&was, &is) {
                (None, Some(t)) => tell(&inner, t),
                (Some(_), None) => tracing::info!("the data folder takes writes again"),
                _ => {}
            }
            if running.is_none() {
                tokio::time::sleep(EVERY).await;
            }
        }
    });
}

fn tell(inner: &Arc<NodeInner>, t: &Trouble) {
    tracing::error!(why = ?t.why, said = %t.said, "the data folder doesn't take writes");
    let node = inner.node_name();
    crate::notify::raise(
        inner,
        "",
        "disk",
        &format!("{node} can't save to its data folder"),
        Some(&t.words(&node)),
        Some("/mesh?view=machines"),
    );
}

/// Each node whose data folder is in trouble by its newest word, and that
/// `shown` lets through, for **Needs you**.
pub fn needs(inner: &NodeInner, shown: impl Fn(&str) -> bool) -> Vec<Value> {
    let now = now_epoch();
    let me = inner.node_name();
    let mut l: Vec<(String, Trouble)> = inner
        .host
        .newest()
        .into_iter()
        .filter(|(node, s)| *node != me && now - s.at < STALE)
        .filter_map(|(node, s)| Some((node, s.trouble?)))
        .collect();
    l.extend(inner.host.trouble().map(|t| (me, t)));
    l.retain(|(node, _)| shown(node));
    l.sort_by(|a, b| a.0.cmp(&b.0));
    l.into_iter()
        .map(|(node, t)| json!({ "node": node, "since": t.since, "said": t.words(&node), "error": t.said }))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn failed(at: f64, why: Why) -> Failure {
        Failure {
            at,
            why,
            said: "x".into(),
        }
    }

    #[test]
    fn trouble_starts_at_the_first_error_and_ends_when_nothing_fails_any_more() {
        assert_eq!(next(None, None, 100.0), None);
        let first = failed(100.0, Why::Failed);
        let t = next(None, Some(&first), 101.0).unwrap();
        assert_eq!((t.since, t.why), (100.0, Why::Failed));
        let more = failed(160.0, Why::Full);
        let t = next(Some(&t), Some(&more), 161.0).unwrap();
        assert_eq!((t.since, t.why), (100.0, Why::Full));
        assert!(next(Some(&t), Some(&more), 160.0 + CALM - 1.0).is_some());
        assert_eq!(next(Some(&t), Some(&more), 160.0 + CALM), None);
    }

    #[test]
    fn a_folder_that_takes_no_file_is_told_and_a_good_one_is_left_clean() {
        let t = tempfile::tempdir().unwrap();
        assert_eq!(try_all(&[t.path().to_owned()]), None);
        assert_eq!(std::fs::read_dir(t.path()).unwrap().count(), 0);
        let gone = t.path().join("gone");
        let f = try_all(&[t.path().to_owned(), gone.clone()]).unwrap();
        assert!(f.said.contains(&gone.display().to_string()), "{}", f.said);
        // A real full disk, where there is one to write to.
        #[cfg(target_os = "linux")]
        {
            let e = std::fs::OpenOptions::new()
                .write(true)
                .open("/dev/full")
                .and_then(|mut f| f.write_all(b"x"))
                .unwrap_err();
            assert_eq!(why_of_io(&e), Why::Full);
        }
    }

    #[test]
    fn only_errors_of_the_disk_count() {
        use rusqlite::ffi;
        assert_eq!(why_of_sqlite(ffi::SQLITE_IOERR_WRITE), Some(Why::Failed));
        assert_eq!(why_of_sqlite(ffi::SQLITE_FULL), Some(Why::Full));
        for code in [
            ffi::SQLITE_CONSTRAINT,
            ffi::SQLITE_BUSY,
            ffi::SQLITE_SCHEMA,
            ffi::SQLITE_NOTICE_RECOVER_WAL,
        ] {
            assert_eq!(why_of_sqlite(code), None, "{code}");
        }
    }

    /// A commit that the disk refuses is kept, though its caller drops the
    /// error, and a statement that is wrong isn't.
    #[test]
    fn a_dropped_error_of_the_database_counts() {
        let t = tempfile::tempdir().unwrap();
        let c = Conn::new(Connection::open(t.path().join("x.db")).unwrap());
        let run = |sql: &str| drop(c.lock().unwrap().execute_batch(sql));
        run("PRAGMA journal_mode=WAL; CREATE TABLE a(x); PRAGMA max_page_count=3;");
        run("INSERT INTO nothing VALUES(1);");
        assert_eq!(c.take_failed(), None);
        run("INSERT INTO a VALUES(randomblob(100000));");
        assert_eq!(c.take_failed().unwrap().why, Why::Full);
        run("INSERT INTO a VALUES(1);");
        assert_eq!(c.take_failed(), None);
    }

    #[test]
    fn a_reason_from_a_newer_node_still_reads() {
        let t: Trouble =
            serde_json::from_value(json!({ "since": 1.0, "why": "on_fire", "said": "y" })).unwrap();
        assert_eq!(t.why, Why::Failed);
        assert!(t.words("desk").starts_with("desk can't save"));
    }
}
