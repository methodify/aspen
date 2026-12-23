//! Files Aspen keeps its own state in, replaced whole. `std::fs::write`
//! empties a file and then fills it, so a crash in between, or two saves at
//! once, leaves a damaged file, and a node can't start on a damaged
//! `mesh.json`.

use std::io::{Error, ErrorKind, Result, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// Replace `path` with `bytes`: a reader, or the next start after the node
/// crashed, finds the old file or the new one.
pub fn write(path: &Path, bytes: impl AsRef<[u8]>) -> Result<()> {
    replace(path, bytes.as_ref(), false)
}

/// The same for a file with a secret in it: only its owner can read it, from
/// the moment it exists (Unix).
pub fn write_private(path: &Path, bytes: impl AsRef<[u8]>) -> Result<()> {
    replace(path, bytes.as_ref(), true)
}

fn replace(path: &Path, bytes: &[u8], private: bool) -> Result<()> {
    static N: AtomicU64 = AtomicU64::new(0);
    let path = &behind_links(path);
    let (Some(dir), Some(name)) = (path.parent(), path.file_name()) else {
        return Err(Error::new(ErrorKind::InvalidInput, "not a file path"));
    };
    // The same folder, so the rename stays on one disk; a name of its own,
    // so two saves never share one.
    let tmp = dir.join(format!(
        ".{}.{}-{}.tmp",
        name.to_string_lossy(),
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ));
    let done = fill(&tmp, bytes, private).and_then(|()| rename(&tmp, path));
    if done.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    done
}

/// A linked file stays a link: the save replaces what it points to. This
/// reads the links and never opens the file (`canonicalize` does): on
/// Windows, a file replaced while it's open resolves to a path among the
/// deleted files, and the save would go there.
fn behind_links(path: &Path) -> PathBuf {
    let mut path = path.to_owned();
    for _ in 0..16 {
        let Ok(to) = std::fs::read_link(&path) else {
            break;
        };
        path = path.parent().unwrap_or(Path::new("")).join(to);
    }
    path
}

fn fill(tmp: &Path, bytes: &[u8], private: bool) -> Result<()> {
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create(true).truncate(true);
    #[cfg(unix)]
    if private {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    let mut f = o.open(tmp)?;
    f.write_all(bytes)?;
    // A key can't be made again, so it's on disk before the rename, or a
    // power cut could leave the new name on an empty file. A sync can take
    // half a second on a busy disk; the other files are saved from the
    // node's workers, and do without, as they always have. Some filesystems
    // have no sync.
    if private {
        match f.sync_all() {
            Err(e) if !matches!(e.kind(), ErrorKind::Unsupported | ErrorKind::InvalidInput) => {
                return Err(e)
            }
            _ => {}
        }
    }
    Ok(())
}

/// Windows and network shares refuse a rename while someone else has the
/// target open, or is replacing it, so one that is refused is tried again for
/// up to a second.
fn rename(from: &Path, to: &Path) -> Result<()> {
    let mut tries = 0;
    loop {
        match std::fs::rename(from, to) {
            Err(e) if e.kind() == ErrorKind::PermissionDenied && tries < 100 => {
                tries += 1;
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            r => return r,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn busy(e: &Error) -> bool {
        matches!(e.kind(), ErrorKind::PermissionDenied | ErrorKind::NotFound)
    }

    #[test]
    fn saves_at_once_never_leave_a_mixed_file() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("mesh.json");
        write(&p, "a").unwrap();
        std::thread::scope(|s| {
            for (c, n) in [("x", 40_000), ("y", 90_000), ("z", 7)] {
                let p = &p;
                s.spawn(move || (0..40).for_each(|_| write(p, c.repeat(n)).unwrap()));
            }
            s.spawn(|| {
                for _ in 0..200 {
                    let t = match std::fs::read_to_string(&p) {
                        // At the moment of a rename, Windows can refuse a read
                        // or not find the file. It never gives a mixed one.
                        Err(e) if cfg!(windows) && busy(&e) => continue,
                        t => t.unwrap(),
                    };
                    assert!(matches!(t.len(), 1 | 7 | 40_000 | 90_000), "{}", t.len());
                    assert!(t.bytes().all(|b| b == t.as_bytes()[0]));
                }
            });
        });
        // No temporary file stays behind.
        assert_eq!(std::fs::read_dir(d.path()).unwrap().count(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn a_private_file_is_its_owners_and_a_link_stays_a_link() {
        use std::os::unix::fs::PermissionsExt;
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("identity.json");
        std::fs::write(&p, "old").unwrap();
        let link = d.path().join("link.json");
        std::os::unix::fs::symlink(&p, &link).unwrap();
        write_private(&link, "new").unwrap();
        assert!(link.symlink_metadata().unwrap().is_symlink());
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "new");
        let mode = std::fs::metadata(&p).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
}
