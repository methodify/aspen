//! What a node's backups are kept as, in any `Place`: a folder of sealed files that only the
//! recovery key opens (docs/BACKUP.md). A node adds to it with the public
//! half of the key.
//!
//! ```text
//! packs/<id>.pack       pieces of files, each sealed on its own
//! backups/<id>.backup   one backup: every file in it, and which pieces of
//!                       which packs it's made of
//! backups/<id>.json     what the node may know of it later (`Note`): its
//!                       size, and which packs it needs. Not sealed.
//! ```
//!
//! The first two start the same way: a mark, then the file's own random key, sealed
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

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs::File;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use anyhow::{anyhow, bail, Context, Result};
use aspen_wire::recovery::{RecoveryKey, RecoveryPublic, SEALED};
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use serde::{Deserialize, Serialize};
use sha2::Digest as _;

use crate::place::Place;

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

/// What a node keeps beside each backup, to show the list and to remove old
/// ones: it can't open the backups themselves.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Note {
    pub at: f64,
    pub files: usize,
    pub bytes: u64,
    pub written: u64,
    /// How many things the backup doesn't have.
    pub missing: usize,
    /// Why it was made, when it wasn't one of the usual ones. It's kept for
    /// a month.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
    pub packs: BTreeSet<String>,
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
    place: Place,
    sub: &'static str,
    name: String,
    id: String,
    cipher: XChaCha20Poly1305,
    at: u64,
}

impl Sealing {
    fn create(
        place: &Place,
        sub: &'static str,
        id: &str,
        ext: &str,
        to: &RecoveryPublic,
    ) -> Result<Self> {
        let name = format!("{id}.{ext}");
        // One for elsewhere is written here first, and then sent whole.
        let tmp = match place {
            Place::Folder(d) => {
                let d = d.join(sub);
                std::fs::create_dir_all(&d).with_context(|| format!("making {}", d.display()))?;
                d.join(format!("{name}.part"))
            }
            _ => std::env::temp_dir()
                .join(format!("aspen-{}.part", aspen_wire::identity::random_id())),
        };
        let key: [u8; 32] = aspen_wire::random();
        let mut file =
            File::create_new(&tmp).with_context(|| format!("writing {}", tmp.display()))?;
        file.write_all(MARK)?;
        file.write_all(&to.seal(&key, id.as_bytes())?)?;
        Ok(Self {
            file,
            tmp,
            place: place.clone(),
            sub,
            name,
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
        self.place
            .put(self.sub, &self.name, &self.tmp)
            .with_context(|| format!("storing {}", self.name))?;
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

/// A pack being filled. Its pieces count as sent once it's on disk.
struct Open {
    file: Sealing,
    fresh: HashMap<String, Piece>,
}

/// Below this share still in use, a pack isn't built on any more: what's in
/// use is stored again, and the pack goes with the last backup that needs it.
const WORTH: f64 = 0.4;

pub struct Writer<'a> {
    place: Place,
    to: RecoveryPublic,
    sent: &'a mut Sent,
    /// One for full pieces, which stay as they are, and one for the ends of
    /// files, which the next backup replaces.
    packs: [Option<Open>; 2],
    /// Bytes read so far, for whoever waits.
    pub done: Option<std::sync::Arc<std::sync::atomic::AtomicU64>>,
    files: BTreeMap<String, Entry>,
    out: Saved,
}

impl<'a> Writer<'a> {
    /// `id` names the backup and orders it: later ones sort after it.
    pub fn new(
        place: impl Into<Place>,
        id: &str,
        to: RecoveryPublic,
        sent: &'a mut Sent,
    ) -> Result<Self> {
        let place = place.into();
        if sent.key != to.id() {
            *sent = Sent {
                key: to.id(),
                ..Default::default()
            };
        }
        // Another disk in the same place, or a pack someone removed: only
        // what's still there counts.
        let here: HashMap<String, u64> = place
            .list("packs")?
            .into_iter()
            .filter_map(|(name, size)| Some((name.strip_suffix(".pack")?.to_owned(), size)))
            .collect();
        // A pack that a finished backup named, and that the newest one uses
        // little of. A pack of a backup that stopped is all still to come.
        let mut used: HashMap<&str, HashMap<u64, u64>> = HashMap::new();
        for p in sent.files.values().flat_map(|f| &f.pieces) {
            used.entry(&p.pack).or_default().insert(p.at, p.len as u64);
        }
        let named: HashSet<String> = notes(&place)
            .unwrap_or_default()
            .into_values()
            .flatten()
            .flat_map(|n| n.packs)
            .collect();
        let thin: HashSet<String> = here
            .iter()
            .filter(|(id, size)| {
                let live: u64 = used.get(id.as_str()).map_or(0, |m| m.values().sum());
                named.contains(*id) && (live as f64) < **size as f64 * WORTH
            })
            .map(|(id, _)| id.clone())
            .collect();
        let whole = |p: &Piece| {
            !thin.contains(&p.pack) && here.get(&p.pack).is_some_and(|n| p.at + p.len as u64 <= *n)
        };
        sent.pieces.retain(|_, p| whole(p));
        sent.files.retain(|_, f| f.pieces.iter().all(whole));
        Ok(Self {
            place,
            to,
            sent,
            packs: [None, None],
            done: None,
            files: BTreeMap::new(),
            out: Saved {
                id: id.to_owned(),
                ..Default::default()
            },
        })
    }

    fn close_pack(&mut self, n: usize) -> Result<()> {
        if let Some(p) = self.packs[n].take() {
            self.out.written += p.file.finish()?;
            self.sent.pieces.extend(p.fresh);
        }
        Ok(())
    }

    fn piece(&mut self, bytes: &[u8]) -> Result<Piece> {
        if let Some(d) = &self.done {
            d.fetch_add(bytes.len() as u64, std::sync::atomic::Ordering::Relaxed);
        }
        let sha = sha(bytes);
        let open = self.packs.iter().flatten().find_map(|p| p.fresh.get(&sha));
        if let Some(p) = open.or_else(|| self.sent.pieces.get(&sha)) {
            return Ok(p.clone());
        }
        let n = usize::from(bytes.len() < PIECE);
        if self.packs[n].as_ref().is_some_and(|p| p.file.at >= PACK) {
            self.close_pack(n)?;
        }
        if self.packs[n].is_none() {
            let id = aspen_wire::identity::random_id();
            self.packs[n] = Some(Open {
                file: Sealing::create(&self.place, "packs", &id, "pack", &self.to)?,
                fresh: HashMap::new(),
            });
        }
        let pack = self.packs[n].as_mut().expect("opened above");
        let (at, len) = pack.file.add(bytes)?;
        let p = Piece {
            pack: pack.file.id.clone(),
            at,
            len,
            size: bytes.len() as u32,
            sha: sha.clone(),
        };
        pack.fresh.insert(sha, p.clone());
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
                if let Some(d) = &self.done {
                    d.fetch_add(size, std::sync::atomic::Ordering::Relaxed);
                }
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
    pub fn finish(mut self, about: serde_json::Value, why: Option<&str>) -> Result<Saved> {
        self.close_pack(0)?;
        self.close_pack(1)?;
        let b = Backup {
            v: 1,
            about,
            files: std::mem::take(&mut self.files),
        };
        let mut f = Sealing::create(&self.place, "backups", &self.out.id, "backup", &self.to)?;
        let json = serde_json::to_vec(&b)?;
        let mut sizes = Vec::new();
        for part in json.chunks(PIECE) {
            sizes.push(f.add(part)?.1);
        }
        // The pieces' sizes close the file, sealed too, so a file cut short
        // is noticed.
        let (_, tail) = f.add(&serde_json::to_vec(&sizes)?)?;
        f.file.write_all(&tail.to_be_bytes())?;
        self.out.written += f.at + 4;
        // Its note goes first: a backup without one would keep every pack.
        let note = Note {
            at: crate::store::now_epoch(),
            files: self.out.files,
            bytes: self.out.bytes,
            written: self.out.written,
            missing: b.about["missing"].as_array().map_or(0, Vec::len),
            why: why.map(str::to_owned),
            packs: b
                .files
                .values()
                .flat_map(|f| f.pieces.iter().map(|p| p.pack.clone()))
                .collect(),
        };
        self.place.write(
            "backups",
            &format!("{}.json", self.out.id),
            &serde_json::to_vec(&note)?,
        )?;
        f.finish()?;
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

/// The backups in a place, oldest first. This needs no key.
pub fn list(place: &Place) -> Result<Vec<String>> {
    let mut v: Vec<String> = place
        .list("backups")?
        .into_iter()
        .filter_map(|(n, _)| Some(n.strip_suffix(".backup")?.to_owned()))
        .collect();
    v.sort();
    Ok(v)
}

/// [`list`], when one that can't be read may as well be empty.
pub fn backups(place: impl Into<Place>) -> Vec<String> {
    list(&place.into()).unwrap_or_default()
}

/// Notes never change, and elsewhere each takes a request.
static NOTES: std::sync::Mutex<BTreeMap<String, Note>> = std::sync::Mutex::new(BTreeMap::new());

/// The backups in a place with their notes, oldest first. `None`: it has
/// none that can be read. A place that can't be read is an error.
pub fn notes(place: &Place) -> Result<BTreeMap<String, Option<Note>>> {
    let far = !matches!(place, Place::Folder(_));
    let mut out = BTreeMap::new();
    for id in list(place)? {
        let known = format!("{}/{id}", place.label());
        let had = NOTES.lock().unwrap().get(&known).filter(|_| far).cloned();
        let note = had.or_else(|| {
            let b = place.get("backups", &format!("{id}.json")).ok()?;
            let n: Note = serde_json::from_slice(&b).ok()?;
            if far {
                NOTES.lock().unwrap().insert(known, n.clone());
            }
            Some(n)
        });
        out.insert(id, note);
    }
    Ok(out)
}

/// What the packs take up.
pub fn size(place: &Place) -> Result<u64> {
    Ok(place.list("packs")?.iter().map(|f| f.1).sum())
}

/// Remove the backups that aren't in `keep`, and what only they needed. The
/// newest always stays. Only for whoever may write to the folder: a backup
/// being made has packs that no note names yet.
pub fn prune(place: &Place, keep: &HashSet<String>) -> Result<Vec<String>> {
    let all = notes(place)?;
    let newest = all.keys().next_back().cloned();
    let mut gone = Vec::new();
    for id in all.keys() {
        if keep.contains(id) || Some(id) == newest.as_ref() {
            continue;
        }
        place.remove("backups", &format!("{id}.backup"))?;
        gone.push(id.clone());
    }
    let left = notes(place)?;
    for (name, _) in place.list("backups")? {
        let alone = name
            .strip_suffix(".json")
            .is_some_and(|id| !left.contains_key(id));
        if alone || name.ends_with(".part") {
            let _ = place.remove("backups", &name);
        }
    }
    // Without its note, nobody can say which packs a backup needs.
    let known = left.values().all(Option::is_some);
    let used: HashSet<&String> = left.values().flatten().flat_map(|n| &n.packs).collect();
    if left.is_empty() {
        return Ok(gone);
    }
    for (name, _) in place.list("packs")? {
        let old = name
            .strip_suffix(".pack")
            .is_some_and(|id| known && !used.contains(&id.to_owned()));
        if old || name.ends_with(".part") {
            let _ = place.remove("packs", &name);
        }
    }
    Ok(gone)
}

/// How much to read ahead from elsewhere: a file's pieces follow each other.
const AHEAD: usize = 8 * 1024 * 1024;

/// An open file of a place: in a folder it stays open, and from elsewhere
/// its last part read is kept.
enum Source {
    Here(File),
    Far(u64, Vec<u8>),
}

impl Source {
    fn read(
        &mut self,
        place: &Place,
        sub: &str,
        name: &str,
        at: u64,
        len: usize,
    ) -> Result<Vec<u8>> {
        match self {
            Self::Here(f) => {
                use std::io::{Seek as _, SeekFrom};
                let mut out = vec![0u8; len];
                f.seek(SeekFrom::Start(at))?;
                f.read_exact(&mut out).map_err(|_| damaged(name))?;
                Ok(out)
            }
            Self::Far(from, had) => {
                let end = at + len as u64;
                if at < *from || end > *from + had.len() as u64 {
                    *had = place.range(sub, name, at, len.max(AHEAD))?;
                    *from = at;
                }
                let n = (at - *from) as usize;
                Ok(had.get(n..n + len).ok_or_else(|| damaged(name))?.to_vec())
            }
        }
    }
}

pub struct Reader {
    place: Place,
    key: RecoveryKey,
    packs: HashMap<String, (Source, XChaCha20Poly1305)>,
}

impl Reader {
    pub fn new(place: impl Into<Place>, key: RecoveryKey) -> Self {
        Self {
            place: place.into(),
            key,
            packs: HashMap::new(),
        }
    }

    /// The key of one file, from its start.
    fn unlock(&self, head: &[u8], id: &str) -> Result<XChaCha20Poly1305> {
        let what = || format!("opening {id} in {}", self.place.label());
        if head.len() < HEAD as usize {
            return Err(damaged("the file").context(what()));
        }
        if &head[..MARK.len()] != MARK {
            bail!("{id} isn't a backup this version reads");
        }
        let key = self
            .key
            .open(&head[MARK.len()..HEAD as usize], id.as_bytes())
            .with_context(what)?;
        Ok(XChaCha20Poly1305::new(&key.into()))
    }

    fn pack(&self, id: &str) -> Result<(Source, XChaCha20Poly1305)> {
        let name = format!("{id}.pack");
        let mut src = match &self.place {
            Place::Folder(d) => {
                let p = d.join("packs").join(&name);
                let f = File::open(&p).with_context(|| format!("opening {}", p.display()))?;
                Source::Here(f)
            }
            _ => Source::Far(0, Vec::new()),
        };
        let head = src.read(&self.place, "packs", &name, 0, HEAD as usize)?;
        let cipher = self.unlock(&head, id)?;
        Ok((src, cipher))
    }

    pub fn backup(&self, id: &str) -> Result<Backup> {
        let all = self.place.get("backups", &format!("{id}.backup"))?;
        let cipher = self.unlock(&all, id)?;
        let rest = &all[HEAD as usize..];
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
                let opened = self.pack(&p.pack)?;
                // A long backup spans many packs. A system lets a program
                // hold only so many files open, and what's read ahead takes
                // memory.
                if self.packs.len() >= 32
                    || (self.packs.len() >= 6 && !matches!(self.place, Place::Folder(_)))
                {
                    self.packs.clear();
                }
                self.packs.insert(p.pack.clone(), opened);
            }
            let (src, cipher) = self.packs.get_mut(&p.pack).expect("opened above");
            if p.len as usize > PIECE_MAX {
                return Err(damaged("the backup"));
            }
            let name = format!("{}.pack", p.pack);
            let ct = src.read(&self.place, "packs", &name, p.at, p.len as usize)?;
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
            w.finish(json!({ "node": "a" }), None).unwrap()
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

        // One changed byte in the pack of full pieces.
        let pack = r
            .packs()
            .into_iter()
            .max_by_key(|p| p.metadata().unwrap().len())
            .unwrap();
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
    fn old_backups_go_with_what_only_they_needed() {
        let mut r = Rig::new();
        let mut data = noise(2 * PIECE + 100);
        let total = |r: &Rig| size(&Place::from(&r.dir)).unwrap();
        for id in ["1", "2", "3", "4", "5"] {
            std::fs::write(&r.src, &data).unwrap();
            r.save(id);
            data.extend(noise(40_000 + id.len()));
        }
        let before = total(&r);
        assert_eq!(notes(&Place::from(&r.dir)).unwrap().len(), 5);
        // A stopped backup's leftovers.
        std::fs::write(r.dir.join("packs/x.pack.part"), "x").unwrap();
        let gone = prune(&Place::from(&r.dir), &HashSet::from(["2".to_owned()])).unwrap();
        assert_eq!(gone, ["1", "3", "4"]);
        assert_eq!(backups(&r.dir), ["2", "5"]);
        assert!(total(&r) < before);
        assert!(!r.dir.join("packs/x.pack.part").exists());
        assert!(!r.dir.join("backups/1.json").exists());
        let mut read = r.read();
        for id in ["2", "5"] {
            let b = read.backup(id).unwrap();
            assert_eq!(read.check(&b), [], "{id}");
        }
        // One without its note: every pack stays.
        std::fs::remove_file(r.dir.join("backups/2.json")).unwrap();
        let had = r.packs();
        prune(&Place::from(&r.dir), &HashSet::from(["2".to_owned()])).unwrap();
        assert_eq!(r.packs(), had);
        // The newest stays whatever is asked.
        prune(&Place::from(&r.dir), &HashSet::new()).unwrap();
        assert_eq!(backups(&r.dir), ["5"]);
        let mut read = r.read();
        let b = read.backup("5").unwrap();
        assert_eq!(read.check(&b), []);
    }

    #[test]
    fn a_pack_with_little_left_in_use_is_let_go() {
        let mut r = Rig::new();
        let many: Vec<PathBuf> = (0..10)
            .map(|i| r.src.with_file_name(format!("f{i}")))
            .collect();
        for (i, p) in many.iter().enumerate() {
            std::fs::write(p, &noise(20_000 + 1000 * i)[500 * i..]).unwrap();
        }
        let save = |r: &mut Rig, id: &str, n: usize| {
            let to = r.key().public();
            let mut w = Writer::new(&r.dir, id, to, &mut r.sent).unwrap();
            for p in &many[..n] {
                w.file(&p.to_string_lossy(), p).unwrap();
            }
            w.finish(json!({}), None).unwrap()
        };
        save(&mut r, "1", 10);
        // Most of the files are gone: the next one still builds on the pack,
        // the one after stores the two that are left again.
        save(&mut r, "2", 2);
        assert!(save(&mut r, "3", 2).written > 30_000);
        prune(&Place::from(&r.dir), &HashSet::new()).unwrap();
        assert!(
            size(&Place::from(&r.dir)).unwrap() < 60_000,
            "{}",
            size(&Place::from(&r.dir)).unwrap()
        );
        let b = r.read().backup("3").unwrap();
        assert_eq!(r.read().check(&b), []);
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
            let s = w.finish(json!({}), None).unwrap();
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
