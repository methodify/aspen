//! A library's map of placeholders (docs/LIBRARIES.md): from a real value in
//! a person's projects, such as a host name, to the placeholder that stands
//! for it in the library's standards.
//!
//! It's a file on the librarian's node, and nothing sends it anywhere: it
//! says exactly what no standard may. Aspen puts the placeholders into each
//! file on its way in, and refuses a draft that still has a value.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::Mutex;

use anyhow::{anyhow, bail, Result};
use aspen_wire::standard::{self, Files};

use crate::node::NodeInner;

/// Shorter ones are in ordinary words.
const VALUE_MIN: usize = 4;
const TEXT_MAX: usize = 300;
const MAX: usize = 1000;
/// Places that an answer lists.
const LISTED: usize = 20;

/// Value → placeholder.
pub type Map = BTreeMap<String, String>;

static LOCK: Mutex<()> = Mutex::new(());

fn path(inner: &NodeInner, lib: &str) -> Result<PathBuf> {
    if lib.is_empty() || !lib.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        bail!("{lib:?} isn't a library's id");
    }
    let root = inner
        .data_dir
        .as_ref()
        .ok_or_else(|| anyhow!("this node keeps no data"))?;
    Ok(root.join("placeholders").join(format!("{lib}.json")))
}

/// The map of a library on this node: empty when there is none.
pub fn map(inner: &NodeInner, lib: &str) -> Result<Map> {
    let p = path(inner, lib)?;
    match std::fs::read(&p) {
        Ok(b) => serde_json::from_slice(&b).map_err(|e| anyhow!("{}: {e}", p.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Map::new()),
        Err(e) => Err(anyhow!("{}: {e}", p.display())),
    }
}

/// Add a value, or change what stands for it. Without a placeholder, take
/// the value out.
pub fn set(inner: &NodeInner, lib: &str, value: &str, placeholder: Option<&str>) -> Result<Map> {
    let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut m = map(inner, lib)?;
    match placeholder {
        None => {
            m.remove(value)
                .ok_or_else(|| anyhow!("that value isn't in the map"))?;
        }
        Some(p) => {
            if value.chars().count() < VALUE_MIN {
                bail!("a value has {VALUE_MIN} characters or more: a shorter one is in ordinary words");
            }
            if p.is_empty() || value.len() > TEXT_MAX || p.len() > TEXT_MAX {
                bail!("a value and its placeholder have 1 to {TEXT_MAX} bytes");
            }
            if value.contains('\n') || p.contains('\n') {
                bail!("a value and its placeholder are each on one line");
            }
            m.insert(value.into(), p.into());
            if m.len() > MAX {
                bail!("the map has {MAX} values already");
            }
            // Else a text with the placeholder in it would have a value again.
            if let Some(q) = m.values().find(|q| !hits(q, value).is_empty()) {
                bail!("the placeholder {q:?} has that value in it. Choose another placeholder");
            }
            if m.keys().any(|v| !hits(p, v).is_empty()) {
                bail!("the placeholder {p:?} has a value of the map in it. Choose another");
            }
        }
    }
    let at = path(inner, lib)?;
    if let Some(d) = at.parent() {
        std::fs::create_dir_all(d)?;
    }
    aspen_core::wholefile::write_private(&at, serde_json::to_vec_pretty(&m)?)?;
    Ok(m)
}

/// Where a value is in a text, in any case.
fn hits(text: &str, value: &str) -> Vec<usize> {
    let (t, v) = (text.to_ascii_lowercase(), value.to_ascii_lowercase());
    t.match_indices(&v).map(|(i, _)| i).collect()
}

/// A text with each value replaced, and how often each placeholder went in.
/// A longer value wins over one inside it. Only the same case is replaced:
/// what else is there, [`left`] names.
pub fn apply(m: &Map, text: &str) -> (String, BTreeMap<String, usize>) {
    let mut values: Vec<&String> = m.keys().collect();
    values.sort_by_key(|v| std::cmp::Reverse(v.len()));
    let mut out = String::with_capacity(text.len());
    let mut n = BTreeMap::new();
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        match values.iter().find(|v| rest.starts_with(v.as_str())) {
            Some(v) => {
                out.push_str(&m[*v]);
                *n.entry(m[*v].clone()).or_default() += 1;
                rest = &rest[v.len()..];
            }
            None => {
                out.push(c);
                rest = &rest[c.len_utf8()..];
            }
        }
    }
    (out, n)
}

/// The places in a standard's files that still have a value, by the
/// placeholder that belongs there. The value itself isn't in the answer.
/// `Seen in` is left out: it names projects because that's what it's for.
pub fn left(m: &Map, files: &Files) -> Vec<String> {
    let mut out = BTreeSet::new();
    if m.is_empty() {
        return Vec::new();
    }
    for (path, bytes) in files {
        let mut text = String::from_utf8_lossy(bytes).into_owned();
        if path == standard::MAIN {
            text = without_seen_in(&text);
        }
        for (v, p) in m {
            if !hits(path, v).is_empty() {
                out.insert(format!("the name of {path}, where {p:?} belongs"));
            }
            for i in hits(&text, v) {
                let line = text.as_bytes()[..i].iter().filter(|b| **b == b'\n').count() + 1;
                out.insert(format!("{path}, line {line}, where {p:?} belongs"));
            }
        }
    }
    let more = out.len().saturating_sub(LISTED);
    let mut out: Vec<String> = out.into_iter().take(LISTED).collect();
    if more > 0 {
        out.push(format!("{more} more places"));
    }
    out
}

/// The text with the lines of `Seen in` empty, so that the others keep their
/// numbers.
fn without_seen_in(text: &str) -> String {
    let mut seen = false;
    text.lines()
        .map(|l| {
            if let Some(h) = l.strip_prefix("## ") {
                seen = h.trim().eq_ignore_ascii_case("seen in");
            }
            if seen {
                ""
            } else {
                l
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m(l: &[(&str, &str)]) -> Map {
        l.iter()
            .map(|(a, b)| ((*a).to_owned(), (*b).to_owned()))
            .collect()
    }

    #[test]
    fn the_longer_value_wins_and_what_is_put_in_is_not_read_again() {
        let m = m(&[
            ("contoso", "myorg"),
            ("api.contoso.example", "api.example.com"),
        ]);
        let (t, n) = apply(&m, "é api.contoso.example contoso-app Contoso");
        assert_eq!(t, "é api.example.com myorg-app Contoso");
        assert_eq!((n["api.example.com"], n["myorg"]), (1, 1));
        let mut f = Files::new();
        f.insert("SKILL.md".into(), format!("one\n{t}\n").into_bytes());
        // Another case isn't replaced, and it's named, without the value.
        assert_eq!(left(&m, &f), ["SKILL.md, line 2, where \"myorg\" belongs"]);
        f.insert(
            "SKILL.md".into(),
            b"## Seen in\n\ncontoso\n\n## Why\n\ncontoso".to_vec(),
        );
        assert_eq!(left(&m, &f), ["SKILL.md, line 7, where \"myorg\" belongs"]);
        f.insert("files/contoso.yml".into(), vec![0xff, 0]);
        assert!(left(&m, &f)
            .iter()
            .any(|l| l.starts_with("the name of files/contoso.yml")));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_map_is_a_private_file_and_refuses_what_could_never_be_clean() {
        let t = tempfile::tempdir().unwrap();
        let node = crate::node::Node::open(&t.path().join("data")).unwrap();
        let n = &node.inner;
        assert!(map(n, "lib1").unwrap().is_empty());
        set(n, "lib1", "10.20.0.0/16", Some("10.0.0.0/16")).unwrap();
        assert!(set(n, "lib1", "app", Some("myapp")).is_err());
        assert!(set(n, "lib1", "Contoso", Some("mycontoso")).is_err());
        assert!(set(n, "../x", "Contoso", Some("myorg")).is_err());
        assert_eq!(map(n, "lib1").unwrap().len(), 1);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let p = t.path().join("data/placeholders/lib1.json");
            let mode = std::fs::metadata(p).unwrap().permissions().mode();
            assert_eq!(mode & 0o077, 0);
        }
        assert!(set(n, "lib1", "10.20.0.0/16", None).unwrap().is_empty());
        assert!(set(n, "lib1", "10.20.0.0/16", None).is_err());
    }
}
