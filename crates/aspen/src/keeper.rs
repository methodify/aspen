//! Starts a detached node again when it stops without being asked (w-560a).
//! systemd and launchd do this on Linux and macOS; a Windows scheduled task
//! doesn't. `aspen up -d` starts one keeper beside the node, and the newest
//! keeper is the one that counts.
//!
//! A node holds `node.lock` until its process ends, however it ends, and
//! removes `daemon.json` when it stops on request. So a free lock with
//! `daemon.json` still there is a node that stopped unexpectedly.

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::Result;
use aspen_node::stops::{self, Stop};

const LOOK: Duration = Duration::from_secs(2);
/// Before each try, in seconds. The first gives a machine that is shutting
/// down the time to do so.
const WAITS: [u64; stops::TRIES] = [5, 15, 40];

fn wanted() -> bool {
    match std::env::var("ASPEN_KEEPER").as_deref() {
        Ok("1") => true,
        Ok("0") => false,
        _ => cfg!(windows),
    }
}

fn claim(dir: &Path) -> PathBuf {
    dir.join("keeper.pid")
}

/// Starts the keeper for a node that `up -d` has started.
pub fn start(dir: &Path) {
    if !wanted() {
        return;
    }
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    if let Err(e) = aspen_node::servicing::detached_cli(&exe, dir, &["keep"]).spawn() {
        eprintln!("[aspen] no keeper for this node ({e}), so nothing starts it again if it stops unexpectedly");
    }
}

#[derive(Debug, PartialEq)]
enum Seen {
    /// It runs, or it's starting or stopping.
    Runs,
    /// It stopped as asked, or isn't a keeper's to start.
    Done,
    /// It stopped without being asked.
    Gone,
}

fn look(dir: &Path) -> Seen {
    let free = crate::onenode::is_free(dir);
    let Some(st) = crate::read_daemon_state(dir) else {
        return if free { Seen::Done } else { Seen::Runs };
    };
    if st["detached"] != true || !st["supervisor"].is_null() {
        return Seen::Done;
    }
    if !free {
        return Seen::Runs;
    }
    match (stops::asked(dir), st["pid"].as_u64()) {
        (Some(a), Some(p)) if a as u64 == p => Seen::Done,
        _ => Seen::Gone,
    }
}

/// `aspen keep`: runs until the node stops on request, or a newer keeper
/// takes over.
pub fn run(dir: &Path) -> Result<()> {
    let me = std::process::id().to_string();
    std::fs::write(claim(dir), &me)?;
    let mine = || std::fs::read_to_string(claim(dir)).is_ok_and(|p| p.trim() == me);
    let mut look = || if mine() { look(dir) } else { Seen::Done };
    loop {
        match look() {
            Seen::Done => break,
            Seen::Runs => std::thread::sleep(LOOK),
            Seen::Gone => {
                if !again(dir, &mut look, &WAITS, &mut || crate::start_as_before(dir)) {
                    break;
                }
            }
        }
    }
    if mine() {
        let _ = std::fs::remove_file(claim(dir));
    }
    Ok(())
}

/// Tries to start the node again. Whether to go on watching: false when the
/// keeper gave up.
fn again(
    dir: &Path,
    look: &mut dyn FnMut() -> Seen,
    waits: &[u64],
    start: &mut dyn FnMut() -> Result<()>,
) -> bool {
    let now = aspen_node::store::now_epoch();
    let mut all = stops::read(dir);
    let lately = all.iter().filter(|s| now - s.at < stops::WINDOW).count();
    all.push(Stop {
        at: now,
        why: stops::why(dir),
        gave_up: lately >= stops::TRIES,
        ..Default::default()
    });
    stops::write(dir, &all);
    eprintln!("[aspen] the node stopped unexpectedly");
    // The stop is the last one in the file: only a keeper adds them.
    let note = |f: &dyn Fn(&mut Stop)| {
        let mut all = stops::read(dir);
        if let Some(s) = all.last_mut() {
            f(s);
        }
        stops::write(dir, &all);
    };
    if lately < stops::TRIES {
        for wait in waits {
            std::thread::sleep(Duration::from_secs(*wait));
            // Someone started or stopped it meanwhile.
            if look() != Seen::Gone {
                return true;
            }
            note(&|s| s.tries += 1);
            match start() {
                Ok(()) => {
                    eprintln!("[aspen] started the node again");
                    return true;
                }
                Err(e) => eprintln!("[aspen] couldn't start the node again: {e:#}"),
            }
        }
        if look() != Seen::Gone {
            return true;
        }
        note(&|s| s.gave_up = true);
    }
    eprintln!(
        "[aspen] the node keeps stopping, so it stays stopped. To start it, run `aspen up -d`"
    );
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state(dir: &Path, v: serde_json::Value) {
        std::fs::write(dir.join("daemon.json"), v.to_string()).unwrap();
    }

    #[test]
    fn a_stop_is_unexpected_only_when_nobody_asked() {
        let d = tempfile::tempdir().unwrap();
        let dir = d.path();
        assert_eq!(look(dir), Seen::Done);
        let node = crate::onenode::hold(dir).unwrap();
        // It hasn't written its state yet.
        assert_eq!(look(dir), Seen::Runs);
        state(dir, serde_json::json!({ "pid": 7, "detached": true }));
        assert_eq!(look(dir), Seen::Runs);
        drop(node);
        assert_eq!(look(dir), Seen::Gone);
        stops::ask(dir, 6);
        assert_eq!(look(dir), Seen::Gone);
        stops::ask(dir, 7);
        assert_eq!(look(dir), Seen::Done);
        stops::forget_ask(dir);
        state(
            dir,
            serde_json::json!({ "pid": 7, "detached": true, "supervisor": "systemd" }),
        );
        assert_eq!(look(dir), Seen::Done);
        // In a terminal.
        state(dir, serde_json::json!({ "pid": 7, "detached": false }));
        assert_eq!(look(dir), Seen::Done);
    }

    #[test]
    fn it_tries_a_few_times_and_gives_up() {
        let d = tempfile::tempdir().unwrap();
        let dir = d.path();
        let mut tries = 0;
        // The second try works.
        let on = again(dir, &mut || Seen::Gone, &[0, 0, 0], &mut || {
            tries += 1;
            anyhow::ensure!(tries == 2);
            Ok(())
        });
        assert!(on);
        assert_eq!(stops::read(dir)[0].tries, 2);
        // None works.
        assert!(!again(dir, &mut || Seen::Gone, &[0, 0, 0], &mut || {
            anyhow::bail!("port in use")
        }));
        let s = stops::read(dir);
        assert_eq!((s[1].tries, s[1].gave_up), (3, true));
        // It starts, and stops again within minutes: the fourth is one too many.
        assert!(again(dir, &mut || Seen::Gone, &[0], &mut || Ok(())));
        assert!(!again(dir, &mut || Seen::Gone, &[0], &mut || {
            unreachable!()
        }));
        // Stopped on purpose while the keeper waited.
        std::fs::remove_file(dir.join("stops.json")).unwrap();
        assert!(again(dir, &mut || Seen::Done, &[0], &mut || unreachable!()));
    }
}
