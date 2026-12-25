//! One node for each data folder (w-b019). A second one would take the
//! running node's agents from their hosts and write to the same store, so
//! `aspen up` holds a lock on `node.lock` for as long as it runs, and takes
//! it before anything else in the folder is touched. The system lets go of
//! it when the process ends, however it ends.

use std::fs::{File, TryLockError};
use std::path::Path;
use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};

/// A node that is stopping removes `daemon.json` first and ends moments
/// later; one that starts writes it moments after the lock.
const WAIT: Duration = Duration::from_secs(10);

/// Held while the node runs. Empty where the folder can't be locked.
pub struct OneNode(#[allow(dead_code)] Option<File>);

/// Whether no node holds the folder now. A folder that can't be locked
/// never counts as free.
pub fn is_free(data_dir: &Path) -> bool {
    let lock = data_dir.join("node.lock");
    match File::options().write(true).open(lock) {
        Ok(f) => f.try_lock().is_ok(),
        Err(e) => e.kind() == std::io::ErrorKind::NotFound,
    }
}

pub fn hold(data_dir: &Path) -> Result<OneNode> {
    // A workspace's folder can be a network share, where a container that
    // was lost keeps its lock for minutes. Its organization's controller
    // sees to it that one runs at a time.
    if aspen_node::workspace::Env::from_env().is_some() {
        return Ok(OneNode(None));
    }
    hold_for(data_dir, WAIT)
}

fn hold_for(data_dir: &Path, wait: Duration) -> Result<OneNode> {
    std::fs::create_dir_all(data_dir)
        .with_context(|| format!("creating {}", data_dir.display()))?;
    let path = data_dir.join("node.lock");
    let f = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&path)
        .with_context(|| format!("opening {}", path.display()))?;
    let until = Instant::now() + wait;
    // A keeper that looks holds the lock for a moment (`is_free`), and a
    // node that stopped unexpectedly leaves its state.
    let sure = Instant::now() + wait.min(Duration::from_millis(300));
    loop {
        match f.try_lock() {
            Ok(()) => return Ok(OneNode(Some(f))),
            Err(TryLockError::Error(e)) => {
                eprintln!(
                    "[aspen] can't lock {} ({e}), so a second node on this folder wouldn't be noticed",
                    path.display()
                );
                return Ok(OneNode(None));
            }
            Err(TryLockError::WouldBlock) => {}
        }
        let dir = data_dir.display();
        let state = crate::read_daemon_state(data_dir).filter(|_| Instant::now() >= sure);
        if let Some(st) = state {
            bail!(
                "a node already runs on {dir} (pid {}, http://{}). To stop it, run `aspen --data-dir {dir} down`. To run another one beside it, give it its own `--data-dir`.",
                st["pid"],
                st["listen"].as_str().unwrap_or("?"),
            );
        }
        if Instant::now() >= until {
            bail!("another node is starting or stopping on {dir}. Try again when it's done.");
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_has_one_node_at_a_time() {
        let d = tempfile::tempdir().unwrap();
        let dir = d.path().join("new");
        let wait = Duration::from_millis(250);
        let said = || hold_for(&dir, wait).err().map(|e| e.to_string());
        let first = hold_for(&dir, wait).unwrap();
        assert!(first.0.is_some());
        assert!(said().unwrap().starts_with("another node is starting"));
        std::fs::write(
            dir.join("daemon.json"),
            r#"{"pid":7,"listen":"127.0.0.1:7420"}"#,
        )
        .unwrap();
        let running = said().unwrap();
        assert!(
            running.contains("(pid 7, http://127.0.0.1:7420)"),
            "{running}"
        );
        // It ended: what it left in the folder doesn't matter.
        drop(first);
        assert_eq!(said(), None);
    }
}
