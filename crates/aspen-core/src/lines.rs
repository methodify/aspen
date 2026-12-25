//! Reading line files (transcripts, rollouts, journals) without loading
//! them. A long-lived agent's transcript passes 500 MB, and a node that
//! held a few of those in memory at once ran a machine out of it
//! (2026-12-25). Here one line is held at a time, and a reader that comes
//! back to a file reads what was added since (`Followed`).

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// A line's buffer isn't kept above this after a long line.
const KEEP: usize = 1 << 20;

/// Calls `f` with each line of a file, in order, without its line end. The
/// last line counts too when nothing ends it.
pub fn each_line(path: &Path, mut f: impl FnMut(&str)) -> std::io::Result<()> {
    until(path, |l| {
        f(l);
        true
    })
}

/// Like `each_line`, but stops when `f` returns false.
pub fn until(path: &Path, mut f: impl FnMut(&str) -> bool) -> std::io::Result<()> {
    let mut r = BufReader::with_capacity(1 << 16, std::fs::File::open(path)?);
    let mut buf = Vec::new();
    while next(&mut r, &mut buf)? {
        if !f(&String::from_utf8_lossy(trim(&buf))) {
            break;
        }
    }
    Ok(())
}

/// Each line that is JSON.
pub fn each_json(path: &Path, mut f: impl FnMut(serde_json::Value)) -> std::io::Result<()> {
    each_line(path, |l| {
        if let Ok(v) = serde_json::from_str(l) {
            f(v);
        }
    })
}

/// The newest line for which `f` returns something, read from the end of
/// the file in blocks.
pub fn newest<T>(path: &Path, mut f: impl FnMut(&str) -> Option<T>) -> Option<T> {
    const BLOCK: u64 = 256 * 1024;
    let mut file = std::fs::File::open(path).ok()?;
    let mut at = file.metadata().ok()?.len();
    // What was read of the line that starts before `at`.
    let mut rest: Vec<u8> = Vec::new();
    while at > 0 {
        let from = at.saturating_sub(BLOCK);
        let mut buf = vec![0u8; (at - from) as usize];
        file.seek(SeekFrom::Start(from)).ok()?;
        file.read_exact(&mut buf).ok()?;
        at = from;
        // The first line in the block may start before it.
        let Some(cut) = buf.iter().position(|b| *b == b'\n') else {
            buf.append(&mut rest);
            rest = buf;
            continue;
        };
        let head = buf[..cut].to_vec();
        buf.append(&mut rest);
        for l in buf[cut + 1..].rsplit(|b| *b == b'\n') {
            if let Some(t) = f(&String::from_utf8_lossy(trim(l))) {
                return Some(t);
            }
        }
        rest = head;
    }
    f(&String::from_utf8_lossy(trim(&rest)))
}

fn next(r: &mut impl BufRead, buf: &mut Vec<u8>) -> std::io::Result<bool> {
    buf.clear();
    if buf.capacity() > KEEP {
        buf.shrink_to(KEEP);
    }
    Ok(r.read_until(b'\n', buf)? > 0)
}

fn trim(l: &[u8]) -> &[u8] {
    let l = l.strip_suffix(b"\n").unwrap_or(l);
    l.strip_suffix(b"\r").unwrap_or(l)
}

/// What readers of one kind made of each file so far (`S`), and where each
/// stopped. Two readers of one file take turns, so the file is read once.
pub struct Followed<S> {
    files: Mutex<HashMap<PathBuf, Arc<Mutex<Place<S>>>>>,
    keep: usize,
}

struct Place<S> {
    /// Read up to here: the start of a line.
    offset: u64,
    /// The bytes before `offset`, to tell a file that grew from one that
    /// was replaced.
    before: Vec<u8>,
    state: S,
}

impl<S: Default> Default for Place<S> {
    fn default() -> Self {
        Self {
            offset: 0,
            before: Vec::new(),
            state: S::default(),
        }
    }
}

const BEFORE: usize = 256;

impl<S: Default> Followed<S> {
    /// Remembers up to `keep` files.
    pub fn new(keep: usize) -> Self {
        Self {
            files: Mutex::new(HashMap::new()),
            keep: keep.max(1),
        }
    }

    /// Gives `line` each line added since the last call for this file (all
    /// of them the first time, or when the file was replaced), then returns
    /// what `done` makes of the state. `None` when the file can't be read.
    pub fn read<R>(
        &self,
        path: &Path,
        line: impl FnMut(&mut S, &str),
        done: impl FnOnce(&S) -> R,
    ) -> Option<R> {
        let place = {
            let mut files = self.files.lock().unwrap();
            if !files.contains_key(path) && files.len() >= self.keep {
                // The one that is cheapest to read again; not one in use.
                let out = files
                    .iter()
                    .filter_map(|(p, x)| Some((x.try_lock().ok()?.offset, p.clone())))
                    .min();
                if let Some((_, p)) = out {
                    files.remove(&p);
                }
            }
            files.entry(path.to_owned()).or_default().clone()
        };
        // A reader that panicked left half a state: start again.
        let mut place = place.lock().unwrap_or_else(|e| {
            let mut p = e.into_inner();
            *p = Place::default();
            p
        });
        let read = place.advance(path, line);
        if read.is_err() {
            drop(place);
            self.files.lock().unwrap().remove(path);
            return None;
        }
        Some(done(&place.state))
    }
}

impl<S: Default> Place<S> {
    fn advance(&mut self, path: &Path, mut line: impl FnMut(&mut S, &str)) -> std::io::Result<()> {
        let mut file = std::fs::File::open(path)?;
        if !self.continues(&mut file) {
            *self = Self::default();
        }
        file.seek(SeekFrom::Start(self.offset))?;
        let mut r = BufReader::with_capacity(1 << 16, file);
        let mut buf = Vec::new();
        while next(&mut r, &mut buf)? {
            // The last line may still be being written. One that is a
            // whole JSON object is done, with or without its line end.
            if buf.last() != Some(&b'\n')
                && (buf[0] != b'{'
                    || serde_json::from_slice::<serde::de::IgnoredAny>(&buf).is_err())
            {
                break;
            }
            line(&mut self.state, &String::from_utf8_lossy(trim(&buf)));
            self.offset += buf.len() as u64;
            self.before
                .extend_from_slice(&buf[buf.len().saturating_sub(BEFORE)..]);
            let over = self.before.len().saturating_sub(BEFORE);
            self.before.drain(..over);
        }
        Ok(())
    }

    /// Whether the file still holds what was read of it.
    fn continues(&self, file: &mut std::fs::File) -> bool {
        let n = self.before.len() as u64;
        let mut now = vec![0u8; self.before.len()];
        file.seek(SeekFrom::Start(self.offset - n)).is_ok()
            && file.read_exact(&mut now).is_ok()
            && now == self.before
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn follow(f: &Followed<Vec<String>>, p: &Path) -> Vec<String> {
        f.read(p, |s, l| s.push(l.to_owned()), |s| s.clone())
            .unwrap()
    }

    #[test]
    fn a_follower_reads_what_was_added() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("t.jsonl");
        let f = Followed::new(4);
        assert!(f.read(&p, |_, _| (), |_| ()).is_none());
        std::fs::write(&p, "{\"a\":1}\r\n{\"a\":2}\n{\"a\":").unwrap();
        assert_eq!(follow(&f, &p), ["{\"a\":1}", "{\"a\":2}"]);
        let mut o = std::fs::OpenOptions::new().append(true).open(&p).unwrap();
        // The rest of the line, whole but without its end.
        o.write_all(b"3}").unwrap();
        assert_eq!(follow(&f, &p).len(), 3);
        assert_eq!(follow(&f, &p).len(), 3);
        o.write_all(b"\n{\"a\":4}\n").unwrap();
        let got: Vec<_> = follow(&f, &p)
            .into_iter()
            .filter(|l| !l.is_empty())
            .collect();
        assert_eq!(got, ["{\"a\":1}", "{\"a\":2}", "{\"a\":3}", "{\"a\":4}"]);
    }

    #[test]
    fn a_replaced_file_is_read_again() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("t.jsonl");
        let f = Followed::new(4);
        std::fs::write(&p, "1\n2\n").unwrap();
        follow(&f, &p);
        // Shorter, and longer with other content.
        std::fs::write(&p, "3\n").unwrap();
        assert_eq!(follow(&f, &p), ["3"]);
        std::fs::write(&p, "4\n5\n6\n").unwrap();
        assert_eq!(follow(&f, &p), ["4", "5", "6"]);
    }

    #[test]
    fn a_full_follower_drops_the_smallest_file() {
        let d = tempfile::tempdir().unwrap();
        let f = Followed::new(2);
        for (n, t) in [("big", "1\n2\n3\n"), ("small", "1\n"), ("new", "1\n2\n")] {
            std::fs::write(d.path().join(n), t).unwrap();
            follow(&f, &d.path().join(n));
        }
        let kept = f.files.lock().unwrap();
        assert!(kept.contains_key(&d.path().join("big")));
        assert!(!kept.contains_key(&d.path().join("small")));
        assert_eq!(kept.len(), 2);
    }

    #[test]
    fn the_newest_line_is_found_from_the_end() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("t");
        // Lines longer than a block, and bytes that aren't UTF-8.
        let long = "x".repeat(600 * 1024);
        let mut b = format!("first\n{long}\nlast {long}\n").into_bytes();
        b.extend_from_slice(b"\xff\n");
        std::fs::write(&p, &b).unwrap();
        let find = |s: &'static str| newest(&p, |l| l.starts_with(s).then_some(l.len()));
        assert_eq!(find("last"), Some(5 + long.len()));
        assert_eq!(find("x"), Some(long.len()));
        assert_eq!(find("first"), Some(5));
        assert_eq!(find("none"), None);
        let mut n = 0;
        each_line(&p, |_| n += 1).unwrap();
        assert_eq!(n, 4);
    }
}
