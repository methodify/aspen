//! Where a node's backups are kept: a folder of sealed files that only the
//! recovery key opens (docs/BACKUP.md). A node adds to it with the public
//! half of the key.
//!
//! ```text
//! packs/<id>.pack       pieces of files, each sealed on its own
//! backups/<id>.backup   one backup: every file in it, and which pieces of
//!                       which packs it's made of
//! ```
//!
//! Both start the same way: a mark, then the file's own random key, sealed
//! for the recovery key. A backup names pieces in earlier packs, so one that
//! changed little is small, and each is complete by itself.
//!
//! A node can't read what it stored, so it keeps its own list of the pieces
//! it has sent (`Sent`, in its data folder). If the list is lost, the next
//! backup saves everything again.
//!
//! A pack is written under another name and renamed when it's on disk, and
//! the backup that names it comes last. A stop at any moment leaves the
//! earlier backups whole.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use anyhow::{anyhow, bail, Context, Result};
use aspen_wire::recovery::{RecoveryKey, RecoveryPublic, SEALED};
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use serde::{Deserialize, Serialize};
use sha2::Digest as _;

const MARK: &[u8; 14] = b"ASPEN-BACKUP1\n";
const HEAD: u64 = (MARK.len() + SEALED) as u64;
/// A transcript only grows, so its full pieces stay the same from one backup
/// to the next, and only its last piece is saved again.
/// Tests use small ones, to be quick.
const PIECE: usize = if cfg!(test) {
    64 * 1024
} else {
    4 * 1024 * 1024
};
/// A sealed piece: its length before compression, how it's packed, its tag,
/// and what little a piece that doesn't compress grows by.
const PIECE_MAX: usize = PIECE + 64 * 1024;
/// Small enough for a folder that a service syncs, and for old packs to be
/// removed once no backup needs them.
const PACK: u64 = 128 * 1024 * 1024;

/// One piece of a file: where it is, and what it holds.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Piece {
    pub pack: String,
    pub at: u64,
    /// Its size in the pack.
    pub len: u32,
    /// Its own size.
    pub size: u32,
    /// The SHA-256 of what it holds.
    pub sha: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    pub size: u64,
    /// Seconds since 1970, to put back on the restored file.
    pub modified: f64,
    /// A file to run (Unix).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub exec: bool,
    pub pieces: Vec<Piece>,
}

/// One backup, as its file says it.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Backup {
    pub v: u32,
    /// What the maker wants to say about it (the node, its agents, what's
    /// missing).
    pub about: serde_json::Value,
    pub files: BTreeMap<String, Entry>,
}

/// What this node has already stored, by a piece's SHA-256.
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Sent {
    /// The key it was all sealed for. Another key can't open it.
    key: String,
    pieces: HashMap<String, Piece>,
    files: HashMap<String, Entry>,
}

impl Sent {
    pub fn load(path: &Path) -> Self {
        std::fs::read(path)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        aspen_core::wholefile::write_private(path, serde_json::to_vec(self)?)?;
        Ok(())
    }
}

fn nonce(at: u64) -> XNonce {
    let mut n = [0u8; 24];
    n[16..].copy_from_slice(&at.to_be_bytes());
    XNonce::from(n)
}

fn sha(b: &[u8]) -> String {
    sha2::Sha256::digest(b)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// The file isn't as it was written.
fn damaged(what: &str) -> anyhow::Error {
    anyhow!("{what} is damaged or incomplete")
}

/// A sealed file while it's written.
struct Sealing {
    file: File,
    tmp: PathBuf,
    path: PathBuf,
    id: String,
    cipher: XChaCha20Poly1305,
    at: u64,
}

impl Sealing {
    fn create(dir: &Path, id: &str, ext: &str, to: &RecoveryPublic) -> Result<Self> {
        std::fs::create_dir_all(dir).with_context(|| format!("making {}", dir.display()))?;
        let key: [u8; 32] = aspen_wire::random();
        let path = dir.join(format!("{id}.{ext}"));
        let tmp = dir.join(format!("{id}.{ext}.part"));
        let mut file =
            File::create_new(&tmp).with_context(|| format!("writing {}", tmp.display()))?;
        file.write_all(MARK)?;
        file.write_all(&to.seal(&key, id.as_bytes())?)?;
        Ok(Self {
            file,
            tmp,
            path,
            id: id.to_owned(),
            cipher: XChaCha20Poly1305::new(&key.into()),
            at: HEAD,
        })
    }

    /// Seal one piece at the end. The nonce is its place, so a piece can't
    /// be moved to another one.
    fn add(&mut self, piece: &[u8]) -> Result<(u64, u32)> {
        let mut plain = Vec::with_capacity(piece.len() / 3 + 64);
        plain.push(1);
        let mut z = flate2::write::DeflateEncoder::new(plain, flate2::Compression::fast());
        z.write_all(piece)?;
        let mut plain = z.finish()?;
        if plain.len() > piece.len() {
            plain.clear();
            plain.push(0);
            plain.extend_from_slice(piece);
        }
        let ct = self
            .cipher
            .encrypt(
                &nonce(self.at),
                Payload {
                    msg: &plain,
                    aad: self.id.as_bytes(),
                },
            )
            .map_err(|_| anyhow!("sealing failed"))?;
        self.file.write_all(&ct)?;
        let at = self.at;
        self.at += ct.len() as u64;
        Ok((at, ct.len() as u32))
    }

    /// Put it on disk under its own name.
    fn finish(mut self) -> Result<u64> {
        self.file.flush()?;
        self.file.sync_all()?;
        std::fs::rename(&self.tmp, &self.path)?;
        Ok(self.at)
    }
}

fn unseal(cipher: &XChaCha20Poly1305, id: &str, at: u64, ct: &[u8]) -> Result<Vec<u8>> {
    let plain = cipher
        .decrypt(
            &nonce(at),
            Payload {
                msg: ct,
                aad: id.as_bytes(),
            },
        )
        .map_err(|_| damaged("a piece of the backup"))?;
    match plain.split_first() {
        Some((0, rest)) => Ok(rest.to_vec()),
        Some((1, rest)) => {
            let mut out = Vec::new();
            flate2::read::DeflateDecoder::new(rest)
                .take(PIECE as u64 + 1)
                .read_to_end(&mut out)?;
            if out.len() > PIECE {
                bail!("a piece of the backup is larger than any this version writes");
            }
            Ok(out)
        }
        _ => bail!("a newer version of Aspen made this backup: update Aspen, then restore"),
    }
}

/// How one backup went.
#[derive(Debug, Default, Clone, PartialEq, Serialize)]
pub struct Saved {
    pub id: String,
    pub files: usize,
    /// All the files' sizes together.
    pub bytes: u64,
    /// What this backup added to the folder.
    pub written: u64,
    /// Files that couldn't be read, and why.
    pub missed: Vec<(String, String)>,
}

pub struct Writer<'a> {
    dir: PathBuf,
    to: RecoveryPublic,
    sent: &'a mut Sent,
    pack: Option<Sealing>,
    /// Pieces in the open pack: they count as sent once it's on disk.
    fresh: Vec<Piece>,
    files: BTreeMap<String, Entry>,
    out: Saved,
}

impl<'a> Writer<'a> {
    /// `id` names the backup and orders it: later ones sort after it.
    pub fn new(dir: &Path, id: &str, to: RecoveryPublic, sent: &'a mut Sent) -> Result<Self> {
        if sent.key != to.id() {
            *sent = Sent {
                key: to.id(),
                ..Default::default()
            };
        }
        // Another disk in the same place, or a pack someone removed: only
        // what's still there counts.
        let here: HashMap<String, u64> = std::fs::read_dir(dir.join("packs"))
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| {
                let name = e.file_name().into_string().ok()?;
                Some((
                    name.strip_suffix(".pack")?.to_owned(),
                    e.metadata().ok()?.len(),
                ))
            })
            .collect();
        let whole = |p: &Piece| here.get(&p.pack).is_some_and(|n| p.at + p.len as u64 <= *n);
        sent.pieces.retain(|_, p| whole(p));
        sent.files.retain(|_, f| f.pieces.iter().all(whole));
        Ok(Self {
            dir: dir.to_owned(),
            to,
            sent,
            pack: None,
            fresh: Vec::new(),
            files: BTreeMap::new(),
            out: Saved {
                id: id.to_owned(),
                ..Default::default()
            },
        })
    }

    fn close_pack(&mut self) -> Result<()> {
        if let Some(p) = self.pack.take() {
            self.out.written += p.finish()?;
            for p in self.fresh.drain(..) {
                self.sent.pieces.insert(p.sha.clone(), p);
            }
        }
        Ok(())
    }

    fn piece(&mut self, bytes: &[u8]) -> Result<Piece> {
        let sha = sha(bytes);
        if let Some(p) = self
            .sent
            .pieces
            .get(&sha)
            .or_else(|| self.fresh.iter().find(|p| p.sha == sha))
        {
            return Ok(p.clone());
        }
        if self.pack.as_ref().is_some_and(|p| p.at >= PACK) {
            self.close_pack()?;
        }
        if self.pack.is_none() {
            let id = aspen_wire::identity::random_id();
            self.pack = Some(Sealing::create(
                &self.dir.join("packs"),
                &id,
                "pack",
                &self.to,
            )?);
        }
        let pack = self.pack.as_mut().expect("opened above");
        let (at, len) = pack.add(bytes)?;
        let p = Piece {
            pack: pack.id.clone(),
            at,
            len,
            size: bytes.len() as u32,
            sha,
        };
        self.fresh.push(p.clone());
        Ok(p)
    }

    /// Save a file. One that can't be read is noted, and the backup goes on.
    /// One that can't be stored stops it.
    pub fn file(&mut self, name: &str, path: &Path) -> Result<()> {
        match self.read_file(name, path) {
            Ok(Ok(e)) => self.keep(name, e),
            Ok(Err(e)) => self.out.missed.push((name.to_owned(), format!("{e}"))),
            Err(e) => return Err(e),
        }
        Ok(())
    }

    /// Note something the backup doesn't have.
    pub fn miss(&mut self, name: &str, why: &str) {
        self.out.missed.push((name.to_owned(), why.to_owned()));
    }

    pub fn missed(&self) -> &[(String, String)] {
        &self.out.missed
    }

    fn read_file(&mut self, name: &str, path: &Path) -> Result<std::io::Result<Entry>> {
        macro_rules! read {
            ($e:expr) => {
                match $e {
                    Ok(v) => v,
                    Err(e) => return Ok(Err(e)),
                }
            };
        }
        let mut f = read!(File::open(path));
        let meta = read!(f.metadata());
        let (size, modified) = (meta.len(), modified(&meta));
        if let Some(had) = self.sent.files.get(name) {
            if had.size == size && had.modified == modified {
                return Ok(Ok(had.clone()));
            }
        }
        // A file that grows meanwhile is saved as long as it was here.
        let mut left = size;
        let mut pieces = Vec::new();
        let mut buf = vec![0u8; PIECE.min(size as usize)];
        while left > 0 {
            let n = PIECE.min(left as usize);
            read!(f.read_exact(&mut buf[..n]));
            pieces.push(self.piece(&buf[..n])?);
            left -= n as u64;
        }
        Ok(Ok(Entry {
            size,
            modified,
            exec: runs(&meta),
            pieces,
        }))
    }

    /// Save bytes that aren't a file on disk, such as a copy of a database.
    pub fn bytes(&mut self, name: &str, bytes: &[u8], modified: f64) -> Result<()> {
        let pieces = bytes
            .chunks(PIECE)
            .map(|b| self.piece(b))
            .collect::<Result<_>>()?;
        let e = Entry {
            size: bytes.len() as u64,
            modified,
            exec: false,
            pieces,
        };
        self.keep(name, e);
        Ok(())
    }

    fn keep(&mut self, name: &str, e: Entry) {
        self.out.files += 1;
        self.out.bytes += e.size;
        self.files.insert(name.to_owned(), e);
    }

    /// Write the backup itself. Until this returns, there isn't one.
    pub fn finish(mut self, about: serde_json::Value) -> Result<Saved> {
        self.close_pack()?;
        let b = Backup {
            v: 1,
            about,
            files: std::mem::take(&mut self.files),
        };
        let mut f = Sealing::create(&self.dir.join("backups"), &self.out.id, "backup", &self.to)?;
        let json = serde_json::to_vec(&b)?;
        let mut sizes = Vec::new();
        for part in json.chunks(PIECE) {
            sizes.push(f.add(part)?.1);
        }
        // The pieces' sizes close the file, sealed too, so a file cut short
        // is noticed.
        let (_, tail) = f.add(&serde_json::to_vec(&sizes)?)?;
        f.file.write_all(&tail.to_be_bytes())?;
        self.out.written += f.finish()? + 4;
        self.sent.files = b.files.into_iter().collect();
        Ok(self.out)
    }
}

/// A stopped backup's unfinished files are removed.
impl Drop for Sealing {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.tmp);
    }
}

fn modified(m: &std::fs::Metadata) -> f64 {
    m.modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0.0, |d| d.as_secs_f64())
}

#[cfg(unix)]
fn runs(m: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::PermissionsExt;
    m.permissions().mode() & 0o100 != 0
}
#[cfg(not(unix))]
fn runs(_: &std::fs::Metadata) -> bool {
    false
}

/// The backups in a folder, oldest first. This needs no key.
pub fn backups(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir.join("backups"))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| Some(e.file_name().to_str()?.strip_suffix(".backup")?.to_owned()))
        .collect();
    v.sort();
    v
}

pub struct Reader {
    dir: PathBuf,
    key: RecoveryKey,
    packs: HashMap<String, (File, XChaCha20Poly1305)>,
}

impl Reader {
    pub fn new(dir: &Path, key: RecoveryKey) -> Self {
        Self {
            dir: dir.to_owned(),
            key,
            packs: HashMap::new(),
        }
    }

    fn open(&self, path: &Path, id: &str) -> Result<(File, XChaCha20Poly1305)> {
        let what = || format!("opening {}", path.display());
        let mut f = File::open(path).with_context(what)?;
        let mut head = [0u8; HEAD as usize];
        f.read_exact(&mut head)
            .map_err(|_| damaged("the file"))
            .with_context(what)?;
        if &head[..MARK.len()] != MARK {
            bail!("{} isn't a backup this version reads", path.display());
        }
        let key = self
            .key
            .open(&head[MARK.len()..], id.as_bytes())
            .with_context(what)?;
        Ok((f, XChaCha20Poly1305::new(&key.into())))
    }

    pub fn backup(&self, id: &str) -> Result<Backup> {
        let path = self.dir.join("backups").join(format!("{id}.backup"));
        let (mut f, cipher) = self.open(&path, id)?;
        let mut rest = Vec::new();
        f.read_to_end(&mut rest)?;
        let bad = || damaged(&format!("the backup {id}"));
        let cut = rest.len().checked_sub(4).ok_or_else(bad)?;
        let tail = u32::from_be_bytes(rest[cut..].try_into()?) as usize;
        let start = cut.checked_sub(tail).ok_or_else(bad)?;
        let sizes =
            unseal(&cipher, id, HEAD + start as u64, &rest[start..cut]).map_err(|_| bad())?;
        let sizes: Vec<u32> = serde_json::from_slice(&sizes).map_err(|_| bad())?;
        if sizes.iter().map(|n| *n as usize).sum::<usize>() != start {
            return Err(bad());
        }
        let (mut at, mut json) = (0, Vec::new());
        for n in sizes {
            let end = at + n as usize;
            json.extend(unseal(&cipher, id, HEAD + at as u64, &rest[at..end])?);
            at = end;
        }
        let v: serde_json::Value = serde_json::from_slice(&json).map_err(|_| bad())?;
        if v["v"] != 1 {
            bail!("a newer version of Aspen made this backup: update Aspen, then restore");
        }
        serde_json::from_value(v).map_err(|_| bad())
    }

    /// Write one file's content to `out`, each piece checked before it goes.
    pub fn read(&mut self, e: &Entry, out: &mut impl Write) -> Result<()> {
        for p in &e.pieces {
            if !self.packs.contains_key(&p.pack) {
                if p.pack.contains(['/', '\\', '.']) {
                    bail!("the backup names a pack outside its folder");
                }
                let path = self.dir.join("packs").join(format!("{}.pack", p.pack));
                let opened = self.open(&path, &p.pack)?;
                // A long backup spans many packs, and a system lets a
                // program hold only so many files open.
                if self.packs.len() >= 32 {
                    self.packs.clear();
                }
                self.packs.insert(p.pack.clone(), opened);
            }
            let (f, cipher) = self.packs.get_mut(&p.pack).expect("opened above");
            if p.len as usize > PIECE_MAX {
                return Err(damaged("the backup"));
            }
            let mut ct = vec![0u8; p.len as usize];
            f.seek(SeekFrom::Start(p.at))?;
            f.read_exact(&mut ct)
                .map_err(|_| damaged(&format!("the pack {}", p.pack)))?;
            let plain = unseal(cipher, &p.pack, p.at, &ct)?;
            if plain.len() != p.size as usize || sha(&plain) != p.sha {
                return Err(damaged(&format!("the pack {}", p.pack)));
            }
            out.write_all(&plain)?;
        }
        Ok(())
    }

    /// Whether every piece a backup names can be read: the packs that can't,
    /// with the files that need them.
    pub fn check(&mut self, b: &Backup) -> Vec<(String, String)> {
        let mut bad = Vec::new();
        let mut ok: HashSet<&str> = HashSet::new();
        for (name, e) in &b.files {
            if e.pieces.iter().all(|p| ok.contains(p.sha.as_str())) {
                continue;
            }
            match self.read(e, &mut std::io::sink()) {
                Ok(()) => ok.extend(e.pieces.iter().map(|p| p.sha.as_str())),
                Err(err) => bad.push((name.clone(), format!("{err:#}"))),
            }
        }
        bad
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// Bytes that don't compress.
    fn noise(n: usize) -> Vec<u8> {
        let mut x = 0x2545_f491_4f6c_dd1du64;
        (0..n)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                x as u8
            })
            .collect()
    }

    fn content(r: &mut Reader, b: &Backup, name: &str) -> Result<Vec<u8>> {
        let mut out = Vec::new();
        r.read(&b.files[name], &mut out)?;
        Ok(out)
    }

    struct Rig {
        _tmp: tempfile::TempDir,
        dir: PathBuf,
        src: PathBuf,
        key: String,
        sent: Sent,
    }

    impl Rig {
        fn new() -> Self {
            let tmp = tempfile::tempdir().unwrap();
            Self {
                dir: tmp.path().join("to"),
                src: tmp.path().join("t.jsonl"),
                _tmp: tmp,
                key: RecoveryKey::create().text(),
                sent: Sent::default(),
            }
        }
        fn key(&self) -> RecoveryKey {
            RecoveryKey::parse(&self.key).unwrap()
        }
        fn save(&mut self, id: &str) -> Saved {
            let to = self.key().public();
            let mut w = Writer::new(&self.dir, id, to, &mut self.sent).unwrap();
            w.file("t.jsonl", &self.src).unwrap();
            w.bytes("small", b"hello", 1.0).unwrap();
            w.finish(json!({ "node": "a" })).unwrap()
        }
        fn read(&self) -> Reader {
            Reader::new(&self.dir, self.key())
        }
        fn packs(&self) -> Vec<PathBuf> {
            let mut v: Vec<_> = std::fs::read_dir(self.dir.join("packs"))
                .unwrap()
                .map(|e| e.unwrap().path())
                .collect();
            v.sort();
            v
        }
    }

    #[test]
    fn a_grown_file_saves_only_its_end() {
        let mut r = Rig::new();
        let mut data = noise(3 * PIECE + 1000);
        std::fs::write(&r.src, &data).unwrap();
        let first = r.save("1");
        assert!(first.written > 3 * PIECE as u64);

        // Nothing changed: only the backup's own list is written.
        let same = r.save("2");
        assert!(same.written < 10_000, "{same:?}");
        assert_eq!((same.files, same.bytes), (first.files, first.bytes));

        let old = data.clone();
        data.extend(noise(500));
        std::fs::write(&r.src, &data).unwrap();
        let grown = r.save("3");
        assert!(grown.written < 20_000, "{grown:?}");

        // The list goes through a file and back.
        let list = r.dir.join("sent.json");
        r.sent.save(&list).unwrap();
        r.sent = Sent::load(&list);
        assert!(r.save("4").written < 10_000);

        // Each backup is whole.
        let mut read = r.read();
        assert_eq!(backups(&r.dir), ["1", "2", "3", "4"]);
        for (id, want) in [("1", &old), ("2", &old), ("3", &data), ("4", &data)] {
            let b = read.backup(id).unwrap();
            assert_eq!(b.about["node"], "a");
            assert!(content(&mut read, &b, "t.jsonl").unwrap() == *want);
            assert_eq!(content(&mut read, &b, "small").unwrap(), b"hello");
            assert_eq!(read.check(&b), []);
        }
    }

    #[test]
    fn the_wrong_key_and_damage_are_said() {
        let mut r = Rig::new();
        std::fs::write(&r.src, noise(PIECE + 10)).unwrap();
        r.save("1");
        let err = Reader::new(&r.dir, RecoveryKey::create())
            .backup("1")
            .unwrap_err();
        assert!(format!("{err:#}").contains("doesn't open"), "{err:#}");

        // Nothing in the folder can be read without the key.
        let b = std::fs::read(r.dir.join("backups/1.backup")).unwrap();
        assert!(!b.windows(7).any(|w| w == b"t.jsonl"));

        // One changed byte in a pack.
        let pack = r.packs().remove(0);
        let mut bytes = std::fs::read(&pack).unwrap();
        let n = HEAD as usize + 100;
        bytes[n] ^= 1;
        std::fs::write(&pack, &bytes).unwrap();
        let mut read = r.read();
        let backup = read.backup("1").unwrap();
        assert!(content(&mut read, &backup, "t.jsonl").is_err());
        assert_eq!(content(&mut read, &backup, "small").unwrap(), b"hello");
        let bad = read.check(&backup);
        assert_eq!(bad.len(), 1);
        assert_eq!(bad[0].0, "t.jsonl");

        // A backup's own file cut short, or changed.
        let file = r.dir.join("backups/1.backup");
        let whole = std::fs::read(&file).unwrap();
        for cut in [0, 50, HEAD as usize, whole.len() - 1, whole.len() - 40] {
            std::fs::write(&file, &whole[..cut]).unwrap();
            assert!(r.read().backup("1").is_err(), "cut at {cut}");
        }
        for at in [0, 20, HEAD as usize + 3, whole.len() - 1] {
            let mut b = whole.clone();
            b[at] ^= 1;
            std::fs::write(&file, &b).unwrap();
            assert!(r.read().backup("1").is_err(), "changed at {at}");
        }
    }

    #[test]
    fn a_stopped_backup_leaves_the_earlier_ones() {
        let mut r = Rig::new();
        std::fs::write(&r.src, noise(1000)).unwrap();
        r.save("1");
        std::fs::write(&r.src, noise(2000)).unwrap();
        {
            let to = r.key().public();
            let mut w = Writer::new(&r.dir, "2", to, &mut r.sent).unwrap();
            w.file("t.jsonl", &r.src).unwrap();
        }
        assert_eq!(backups(&r.dir), ["1"]);
        assert_eq!(r.packs().len(), 1, "the unfinished pack is gone");
        // The pieces of the unfinished pack don't count as sent.
        r.save("3");
        let mut read = r.read();
        let b = read.backup("3").unwrap();
        assert!(content(&mut read, &b, "t.jsonl").unwrap() == noise(2000));
    }

    #[test]
    fn a_lost_pack_or_a_new_key_saves_again() {
        let mut r = Rig::new();
        std::fs::write(&r.src, noise(50_000)).unwrap();
        r.save("1");
        for p in r.packs() {
            std::fs::remove_file(p).unwrap();
        }
        assert!(r.save("2").written > 50_000);
        let mut read = r.read();
        let b = read.backup("2").unwrap();
        assert_eq!(read.check(&b), []);
        let b = read.backup("1").unwrap();
        assert_eq!(read.check(&b).len(), 2);

        r.key = RecoveryKey::create().text();
        assert!(r.save("3").written > 50_000);
        let mut read = r.read();
        let b = read.backup("3").unwrap();
        assert_eq!(read.check(&b), []);
    }

    #[test]
    fn a_file_that_cant_be_read_is_named() {
        let mut r = Rig::new();
        let s = r.save("1");
        assert_eq!(s.missed.len(), 1);
        assert_eq!(s.missed[0].0, "t.jsonl");
        assert_eq!(s.files, 1);
        std::fs::write(&r.src, b"").unwrap();
        assert_eq!(r.save("2").missed, []);
        let mut read = r.read();
        let b = read.backup("2").unwrap();
        assert_eq!(content(&mut read, &b, "t.jsonl").unwrap(), b"");
    }

    /// `ASPEN_BACKUP_TRY=<a folder>`: save it twice and check it, to see how
    /// long that takes and how large it gets.
    #[test]
    #[ignore]
    fn a_real_folder() {
        let Ok(from) = std::env::var("ASPEN_BACKUP_TRY") else {
            return;
        };
        let mut r = Rig::new();
        let mut files = Vec::new();
        let mut todo = vec![PathBuf::from(&from)];
        while let Some(d) = todo.pop() {
            for e in std::fs::read_dir(d).into_iter().flatten().flatten() {
                match e.file_type() {
                    Ok(t) if t.is_dir() => todo.push(e.path()),
                    Ok(t) if t.is_file() => files.push(e.path()),
                    _ => {}
                }
            }
        }
        for id in ["1", "2"] {
            let t = std::time::Instant::now();
            let to = r.key().public();
            let mut w = Writer::new(&r.dir, id, to, &mut r.sent).unwrap();
            for f in &files {
                w.file(&f.to_string_lossy(), f).unwrap();
            }
            let s = w.finish(json!({})).unwrap();
            eprintln!(
                "{id}: {} files, {} MB, wrote {} MB, missed {}, {:?}",
                s.files,
                s.bytes >> 20,
                s.written >> 20,
                s.missed.len(),
                t.elapsed()
            );
        }
        let t = std::time::Instant::now();
        let mut read = r.read();
        let b = read.backup("2").unwrap();
        eprintln!("check: {} bad, {:?}", read.check(&b).len(), t.elapsed());
    }
}
