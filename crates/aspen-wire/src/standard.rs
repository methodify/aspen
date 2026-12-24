//! A standard: a technical pattern with the real files a new project starts
//! from, as a folder that is also a valid Agent Skill. The public text is
//! docs/STANDARDS.md; this reads a folder, says everything that is wrong
//! with it, and gives it its hash.
//!
//! What a library knows about a standard isn't in the folder: its version,
//! who published it, and whether anyone has built it. Each can change while
//! the text doesn't, and the hash must not.

use std::collections::{BTreeMap, HashSet};

use sha2::{Digest, Sha256};

/// The format this release reads and writes (`aspen-standard`).
pub const FORMAT: u32 = 1;
/// The file that makes a folder a standard.
pub const MAIN: &str = "SKILL.md";
/// The longest `SKILL.md`, in bytes.
pub const MAIN_MAX: usize = 64 * 1024;
/// The most a folder may hold, in bytes and in files.
pub const FOLDER_MAX: usize = 2 * 1024 * 1024;
pub const FILES_MAX: usize = 100;
/// The longest path in a folder, and the longest `description`.
pub const PATH_MAX: usize = 200;
pub const DESCRIPTION_MAX: usize = 300;
const NAME_MAX: usize = 64;

const HASH_CTX: &[u8] = b"aspen-standard-v1\0";
const M_FORMAT: &str = "aspen-standard";
const M_GOES_WITH: &str = "aspen-goes-with";
/// The fields a skill's header may have at the top; its validator refuses
/// others, so a standard's own go under `metadata`.
const TOP: &[&str] = &[
    "name",
    "description",
    "license",
    "compatibility",
    "metadata",
    "allowed-tools",
];

/// A folder's files, by path with `/` between its parts.
pub type Files = BTreeMap<String, Vec<u8>>;

/// The header of a `SKILL.md`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Header {
    pub name: String,
    pub description: String,
    /// The standards of the same library that this one needs or assumes.
    pub goes_with: Vec<String>,
    /// Every other field, as written: `license`, or `metadata.author`.
    pub other: BTreeMap<String, String>,
}

/// A folder that is a standard.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Standard {
    pub header: Header,
    /// The first heading, else the name.
    pub title: String,
    /// The headings of its parts, in order.
    pub parts: Vec<String>,
    pub hash: String,
    /// Worth a look before it's published, and no reason to refuse it.
    pub notes: Vec<String>,
}

/// Why a folder isn't a standard, in words for a person.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refused {
    /// It's in a format from a later release: update Aspen to read it.
    pub newer: bool,
    pub reasons: Vec<String>,
}

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.reasons.join("; "))
    }
}
impl std::error::Error for Refused {}

/// The hash of a folder: every path and every byte, the same on every
/// platform. SHA-256 of `aspen-standard-v1\0`, then a line for each file in
/// the byte order of its path: the file's SHA-256 in hex, two spaces, the
/// path, a newline.
pub fn hash(files: &Files) -> String {
    let l: Vec<(&str, String)> = files
        .iter()
        .map(|(p, b)| (p.as_str(), hex(&Sha256::digest(b))))
        .collect();
    hash_of(l.iter().map(|(p, h)| (*p, h.as_str())))
}

/// [`hash`] from each file's path and SHA-256 (lowercase hex), so a record
/// that names its files can be checked without them.
pub fn hash_of<'a>(files: impl IntoIterator<Item = (&'a str, &'a str)>) -> String {
    let mut l: Vec<(&str, &str)> = files.into_iter().collect();
    l.sort_unstable();
    let mut h = Sha256::new();
    h.update(HASH_CTX);
    for (path, sha) in l {
        h.update(format!("{sha}  {path}\n"));
    }
    format!("sha256:{}", hex(&h.finalize()))
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|b| format!("{b:02x}")).collect()
}

/// Read a folder. An error lists everything that is wrong with it.
pub fn read(files: &Files) -> Result<Standard, Refused> {
    let mut bad: Vec<String> = Vec::new();
    check_files(files, &mut bad);
    let no = |bad: Vec<String>| Refused {
        newer: false,
        reasons: bad,
    };
    let Some(main) = files.get(MAIN) else {
        bad.push(format!("there is no {MAIN} at the top of the folder"));
        return Err(no(bad));
    };
    if main.len() > MAIN_MAX {
        bad.push(format!(
            "{MAIN} is {} KB; the most is {}. Move long material to a file beside it",
            main.len() / 1024,
            MAIN_MAX / 1024
        ));
    }
    let Ok(text) = std::str::from_utf8(main) else {
        bad.push(format!("{MAIN} isn't UTF-8 text"));
        return Err(no(bad));
    };
    let (fields, body) = match split(text) {
        Ok(x) => x,
        Err(e) => {
            bad.push(e);
            return Err(no(bad));
        }
    };
    if let Some(v) = fields.get(&format!("metadata.{M_FORMAT}")) {
        match v.parse::<u32>() {
            Ok(n) if n > FORMAT => {
                return Err(Refused {
                    newer: true,
                    reasons: vec![format!(
                        "it's in format {n}, and this Aspen reads format {FORMAT}; to use it, update Aspen"
                    )],
                });
            }
            Ok(FORMAT) => {}
            _ => bad.push(format!("{M_FORMAT} is {v:?}; it's \"{FORMAT}\"")),
        }
    }
    let header = header_of(fields, &mut bad);
    let (title, parts) = headings(body);
    if !parts
        .iter()
        .any(|p| same(p, "What we do") || same(p, "How"))
    {
        bad.push(format!(
            "{MAIN} says neither \"## What we do\" nor \"## How\", so there is nothing to build from"
        ));
    }
    if !bad.is_empty() {
        return Err(no(bad));
    }
    let mut notes = Vec::new();
    for p in files.keys().filter(|p| *p != MAIN) {
        let last = p.rsplit('/').next().unwrap_or(p);
        if !body.contains(last) {
            notes.push(format!("{MAIN} doesn't mention {p}"));
        }
    }
    if !parts.iter().any(|p| same(p, "Why")) {
        notes.push("it doesn't say why".into());
    }
    if !parts.iter().any(|p| same(p, "Seen in")) {
        notes.push("it doesn't say where it was seen".into());
    }
    Ok(Standard {
        title: title.unwrap_or_else(|| header.name.clone()),
        header,
        parts,
        hash: hash(files),
        notes,
    })
}

fn same(heading: &str, part: &str) -> bool {
    heading.eq_ignore_ascii_case(part)
}

/// Whether a name can be a standard's: a skill's rules.
pub fn name_ok(n: &str) -> bool {
    !n.is_empty()
        && n.len() <= NAME_MAX
        && n.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        && !n.starts_with('-')
        && !n.ends_with('-')
        && !n.contains("--")
}

fn header_of(mut f: BTreeMap<String, String>, bad: &mut Vec<String>) -> Header {
    f.remove(&format!("metadata.{M_FORMAT}"));
    let name = f.remove("name").unwrap_or_default();
    if !name_ok(&name) {
        bad.push(format!(
            "the name {name:?} isn't lowercase letters, digits, and single hyphens, {NAME_MAX} at most"
        ));
    }
    let description = f.remove("description").unwrap_or_default();
    let n = description.chars().count();
    if description.trim().is_empty() {
        bad.push("there is no description: one line on when a project needs this".into());
    } else if n > DESCRIPTION_MAX {
        bad.push(format!(
            "the description is {n} characters; the most is {DESCRIPTION_MAX}"
        ));
    }
    let goes_with: Vec<String> = f
        .remove(&format!("metadata.{M_GOES_WITH}"))
        .unwrap_or_default()
        .split(',')
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .collect();
    for g in &goes_with {
        if !name_ok(g) {
            bad.push(format!(
                "{M_GOES_WITH} names {g:?}, which can't be a standard's name"
            ));
        } else if *g == name {
            bad.push(format!("{M_GOES_WITH} names the standard itself"));
        }
    }
    for k in f.keys().filter(|k| k.starts_with("metadata.aspen-")) {
        bad.push(format!(
            "{} isn't a field of this format; names that start with aspen- are Aspen's",
            k.trim_start_matches("metadata.")
        ));
    }
    Header {
        name,
        description,
        goes_with,
        other: f,
    }
}

// -------------------------------------------------------------- the header
//
// A skill's header is YAML. This reads the part of YAML that a standard
// needs, one `key: value` a line, and refuses the rest by name. So what it
// accepts, every YAML reader reads the same way.

/// The header's fields, with `metadata.` before the ones under it, and the
/// text after it.
fn split(text: &str) -> Result<(BTreeMap<String, String>, &str), String> {
    if text.starts_with('\u{feff}') {
        return Err(format!(
            "{MAIN} starts with a byte order mark; save it without one"
        ));
    }
    let mut at = 0;
    let mut lines = text.split_inclusive('\n').map(|l| {
        at += l.len();
        (at, l.trim_end_matches('\n').trim_end_matches('\r'))
    });
    if lines.next().map(|(_, l)| l) != Some("---") {
        return Err(format!(
            "{MAIN} doesn't start with a header between two lines of ---"
        ));
    }
    let mut out = BTreeMap::new();
    let mut in_meta = false;
    for (n, (end, line)) in lines.enumerate() {
        let n = n + 2;
        if line == "---" {
            return Ok((out, &text[end..]));
        }
        if line.trim().is_empty() || line.trim_start().starts_with('#') {
            continue;
        }
        if line.contains('\t') {
            return Err(format!("line {n} of {MAIN} has a tab; use spaces"));
        }
        let under = line.starts_with(' ');
        let Some((k, v)) = line.trim_start().split_once(':') else {
            return Err(format!(
                "line {n} of {MAIN} isn't \"field: value\" on one line"
            ));
        };
        if !k
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
            || k.is_empty()
            || !(v.is_empty() || v.starts_with(' '))
        {
            return Err(format!(
                "line {n} of {MAIN} isn't \"field: value\" on one line"
            ));
        }
        let v = v.trim();
        let key = if under {
            if !in_meta {
                return Err(format!(
                    "line {n} of {MAIN} is indented, and only metadata has fields under it"
                ));
            }
            format!("metadata.{k}")
        } else {
            if !TOP.contains(&k) {
                return Err(format!(
                    "a skill's header has no field {k:?}; put your own fields under metadata"
                ));
            }
            in_meta = k == "metadata";
            if in_meta {
                if !v.is_empty() {
                    return Err(format!(
                        "line {n} of {MAIN}: put metadata's fields on the lines after it"
                    ));
                }
                continue;
            }
            k.to_owned()
        };
        let v = value(v).map_err(|e| format!("line {n} of {MAIN}, {k}: {e}"))?;
        if out.insert(key, v).is_some() {
            return Err(format!("line {n} of {MAIN}: {k} is there twice"));
        }
    }
    Err(format!("the header of {MAIN} has no closing line of ---"))
}

/// One value: in quotes, or plain when YAML reads it as text.
fn value(v: &str) -> Result<String, String> {
    if v.is_empty() {
        return Err("it has no value on its line".into());
    }
    if v.starts_with('"') {
        // YAML reads a JSON string as JSON does.
        return serde_json::from_str::<String>(v).map_err(|_| {
            "the text in double quotes isn't closed, or has an escape that isn't JSON's".into()
        });
    }
    if let Some(rest) = v.strip_prefix('\'') {
        let inner = rest
            .strip_suffix('\'')
            .filter(|i| !i.replace("''", "").contains('\''));
        return inner
            .map(|i| i.replace("''", "'"))
            .ok_or_else(|| "the text in single quotes isn't closed".into());
    }
    if plain_ok(v) {
        Ok(v.to_owned())
    } else {
        Err(format!(
            "put it in double quotes: YAML doesn't read {v} as plain text"
        ))
    }
}

/// Whether YAML reads `v` as this text without quotes.
fn plain_ok(v: &str) -> bool {
    let first = v.chars().next().unwrap_or(' ');
    let lower = v.to_ascii_lowercase();
    !v.contains(": ")
        && !v.ends_with(':')
        && !v.contains(" #")
        && !v.chars().any(|c| c.is_control())
        && v == v.trim()
        // A letter first: no indicator, number, or date.
        && first.is_alphabetic()
        && !["true", "false", "yes", "no", "on", "off", "null", "y", "n"].contains(&lower.as_str())
}

/// The header as text, with the lines of --- around it.
pub fn write_header(h: &Header) -> String {
    let q = |v: &str| {
        if plain_ok(v) {
            v.to_owned()
        } else {
            serde_json::to_string(v).expect("a string")
        }
    };
    let mut o = format!(
        "---\nname: {}\ndescription: {}\n",
        q(&h.name),
        q(&h.description)
    );
    for (k, v) in h.other.iter().filter(|(k, _)| !k.starts_with("metadata.")) {
        o.push_str(&format!("{k}: {}\n", q(v)));
    }
    o.push_str(&format!("metadata:\n  {M_FORMAT}: \"{FORMAT}\"\n"));
    if !h.goes_with.is_empty() {
        let l = h.goes_with.join(", ");
        o.push_str(&format!("  {M_GOES_WITH}: \"{l}\"\n"));
    }
    for (k, v) in &h.other {
        if let Some(k) = k.strip_prefix("metadata.") {
            o.push_str(&format!(
                "  {k}: {}\n",
                serde_json::to_string(v).expect("a string")
            ));
        }
    }
    o.push_str("---\n");
    o
}

/// `SKILL.md` with its header written again: what a harvested one, with
/// only a name and a description, becomes.
pub fn with_header(text: &str, h: &Header) -> Result<String, String> {
    let (_, body) = split(text)?;
    Ok(format!("{}{body}", write_header(h)))
}

/// The first `#` heading, and the `##` ones, outside code.
fn headings(body: &str) -> (Option<String>, Vec<String>) {
    let (mut title, mut parts) = (None, Vec::new());
    let mut fence: Option<&str> = None;
    for l in body.lines() {
        let t = l.trim_start();
        let mark = ["```", "~~~"].into_iter().find(|m| t.starts_with(m));
        match (fence, mark) {
            (Some(f), Some(m)) if f == m => fence = None,
            (None, Some(m)) => fence = Some(m),
            (None, None) => {
                let clean = |s: &str| s.trim().trim_end_matches('#').trim().to_owned();
                if let Some(h) = l.strip_prefix("# ") {
                    title.get_or_insert_with(|| clean(h));
                } else if let Some(h) = l.strip_prefix("## ") {
                    parts.push(clean(h));
                }
            }
            _ => {}
        }
    }
    (title, parts)
}

// --------------------------------------------------------------- the files

fn check_files(files: &Files, bad: &mut Vec<String>) {
    if files.len() > FILES_MAX {
        bad.push(format!(
            "it has {} files; the most is {FILES_MAX}",
            files.len()
        ));
    }
    let size: usize = files.values().map(Vec::len).sum();
    if size > FOLDER_MAX {
        bad.push(format!(
            "it holds {} KB; the most is {}",
            size / 1024,
            FOLDER_MAX / 1024
        ));
    }
    let mut seen = HashSet::new();
    for p in files.keys() {
        if let Err(e) = path_ok(p) {
            bad.push(format!("the path {p:?} {e}"));
        }
        if !seen.insert(p.to_ascii_lowercase()) {
            bad.push(format!(
                "{p:?} differs from another path only in capitals, and some systems can't keep both"
            ));
        }
    }
    // A file where another path needs a folder.
    for p in files.keys() {
        let mut at = p.as_str();
        while let Some((up, _)) = at.rsplit_once('/') {
            if files.contains_key(up) {
                bad.push(format!(
                    "{up:?} is a file, and {p:?} needs it to be a folder"
                ));
            }
            at = up;
        }
    }
}

/// Whether every system can keep a file under this path, inside the folder.
pub fn path_ok(p: &str) -> Result<(), String> {
    if p.is_empty() || p.len() > PATH_MAX {
        return Err(format!("is empty or longer than {PATH_MAX} characters"));
    }
    if !p.bytes().all(|b| (0x20..0x7f).contains(&b)) {
        return Err("has characters outside ASCII, which systems store in different ways".into());
    }
    if let Some(c) = p.chars().find(|c| "<>:\"|?*\\".contains(*c)) {
        return Err(format!("has {c:?}, which Windows doesn't allow"));
    }
    for part in p.split('/') {
        if part.is_empty() || part == "." || part == ".." {
            return Err("doesn't stay in the folder, or has an empty part".into());
        }
        if part.ends_with('.') || part.ends_with(' ') || part.starts_with(' ') {
            return Err("has a part that starts or ends with a space or ends with a dot".into());
        }
        let stem = part.split('.').next().unwrap_or("").to_ascii_lowercase();
        let numbered = |s: &str| {
            stem.strip_prefix(s)
                .is_some_and(|n| n.len() == 1 && n.as_bytes()[0].is_ascii_digit() && n != "0")
        };
        if ["con", "prn", "aux", "nul"].contains(&stem.as_str())
            || numbered("com")
            || numbered("lpt")
        {
            return Err(format!("uses {part:?}, a name Windows keeps for itself"));
        }
        if part.eq_ignore_ascii_case(".git") {
            return Err("is inside a Git folder".into());
        }
    }
    Ok(())
}

/// Whether a file is made executable where it's written out: Windows keeps
/// no such mark, so the first line decides.
pub fn executable(bytes: &[u8]) -> bool {
    bytes.starts_with(b"#!")
}
