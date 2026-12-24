//! The standards format against test files (docs/STANDARDS.md). The hashes in
//! `standards.json` were made by a separate script, not by this crate.

use aspen_wire::standard::*;

fn files(l: &[(&str, &str)]) -> Files {
    l.iter()
        .map(|(p, t)| (p.to_string(), t.as_bytes().to_vec()))
        .collect()
}

fn vectors() -> Vec<(serde_json::Value, Files)> {
    let v: Vec<serde_json::Value> = serde_json::from_str(include_str!("standards.json")).unwrap();
    v.into_iter()
        .map(|x| {
            let f = x["files"]
                .as_object()
                .unwrap()
                .iter()
                .map(|(p, t)| (p.clone(), t.as_str().unwrap().as_bytes().to_vec()))
                .collect();
            (x, f)
        })
        .collect()
}

/// A folder with this header and a part to build from.
fn with(header: &str) -> Files {
    files(&[(
        "SKILL.md",
        &format!("---\n{header}\n---\n\n## How\n\nDo it.\n"),
    )])
}

fn why(f: &Files) -> String {
    read(f).unwrap_err().to_string()
}

#[test]
fn folders_read_and_hash_as_written_down() {
    for (x, f) in vectors() {
        let s = read(&f).unwrap_or_else(|e| panic!("{}: {e}", x["what"]));
        assert_eq!(s.hash, x["hash"], "{}", x["what"]);
        assert_eq!(serde_json::json!(s.header.goes_with), x["goes_with"]);
        assert_eq!(serde_json::json!(s.parts), x["parts"]);
        assert_eq!(s.title, x["title"]);
    }
}

#[test]
fn the_hash_covers_every_byte_and_path() {
    let (_, f) = vectors().remove(1);
    let h = hash(&f);
    let mut g = f.clone();
    g.get_mut("files/Zebra.txt").unwrap().pop();
    assert_ne!(hash(&g), h);
    let mut g = f.clone();
    let b = g.remove("files/Zebra.txt").unwrap();
    g.insert("files/zebra.txt".into(), b);
    assert_ne!(hash(&g), h);
}

/// What the Agent Skills validator checks, applied to what this crate reads
/// and writes: the fields, the name, and the lengths.
#[test]
fn every_standard_is_a_valid_agent_skill() {
    let odd = Header {
        name: "a1-b2".into(),
        description: "When: it's #1, \"quoted\", or yes".into(),
        goes_with: vec!["other".into()],
        other: [
            ("license".to_string(), "true".to_string()),
            ("metadata.author".to_string(), "7".to_string()),
        ]
        .into(),
    };
    let text = with_header("---\nname: x\n---\n\n## How\n\nx\n", &odd).unwrap();
    let mut all: Vec<Files> = vectors().into_iter().map(|(_, f)| f).collect();
    all.push(files(&[("SKILL.md", &text)]));
    // Written and read again, nothing is lost.
    assert_eq!(read(all.last().unwrap()).unwrap().header, odd);
    assert!(text.contains("description: \"When: it's #1"));
    assert!(text.contains("license: \"true\""));
    for f in all {
        let s = read(&f).unwrap();
        assert!(name_ok(&s.header.name));
        let d = s.header.description.chars().count();
        assert!(d > 0 && d <= 1024);
        let main = String::from_utf8(f["SKILL.md"].clone()).unwrap();
        let top: Vec<&str> = main
            .split("---")
            .nth(1)
            .unwrap()
            .lines()
            .filter(|l| !l.is_empty() && !l.starts_with(' '))
            .map(|l| l.split(':').next().unwrap())
            .collect();
        for k in top {
            assert!(
                [
                    "name",
                    "description",
                    "license",
                    "compatibility",
                    "metadata",
                    "allowed-tools"
                ]
                .contains(&k),
                "{k}"
            );
        }
    }
}

#[test]
fn a_folder_is_refused_with_every_reason() {
    assert!(why(&files(&[("README.md", "x")])).contains("no SKILL.md"));
    let e = read(&with("name: Bad_Name\nlicense: MIT")).unwrap_err();
    assert_eq!(e.reasons.len(), 2, "{e}");
    assert!(!e.newer);
    let long = format!("name: a\ndescription: {}", "x".repeat(301));
    assert!(why(&with(&long)).contains("301 characters"));
    let ok = "name: a\ndescription: When it helps";
    assert!(why(&files(&[(
        "SKILL.md",
        &format!("---\n{ok}\n---\n\nNo parts.\n")
    )]))
    .contains("nothing to build from"));
    for (extra, says) in [
        ("title: X", "under metadata"),
        ("name: b", "twice"),
        ("  a: b", "indented"),
        ("metadata: {a: b}", "on the lines after it"),
        ("license: yes", "double quotes"),
        ("license: a: b", "double quotes"),
        ("license: [a]", "double quotes"),
        ("license: \"open", "isn't closed"),
        ("license:", "no value"),
        ("just words", "isn't \"field: value\""),
        (
            "metadata:\n  aspen-title: \"X\"",
            "isn't a field of this format",
        ),
        ("metadata:\n  aspen-goes-with: \"a\"", "itself"),
        ("metadata:\n  aspen-goes-with: \"Not A Name\"", "can't be"),
        ("metadata:\n  aspen-standard: \"one\"", "aspen-standard"),
    ] {
        let e = why(&with(&format!("{ok}\n{extra}")));
        assert!(e.contains(says), "{extra:?}: {e}");
    }
    assert!(why(&files(&[("SKILL.md", "# Hi\n")])).contains("doesn't start with a header"));
    assert!(why(&files(&[("SKILL.md", "---\nname: a\n")])).contains("no closing line"));
}

#[test]
fn a_later_format_says_to_update() {
    let e = read(&with(
        "name: a\ndescription: x\nmetadata:\n  aspen-standard: \"2\"\n  aspen-new: \"y\"",
    ))
    .unwrap_err();
    assert!(e.newer && e.to_string().contains("update Aspen"));
}

#[test]
fn paths_work_on_every_system() {
    for p in [
        "files/a.rs",
        "files/.gitleaks.toml",
        "files/.env.example",
        "files/my file.txt",
        "files/com10.txt",
        "files/console.ts",
    ] {
        assert!(path_ok(p).is_ok(), "{p}");
    }
    for p in [
        "",
        "/etc/passwd",
        "../x",
        "a/../b",
        "a//b",
        "a\\b",
        "C:x",
        "a/con",
        "a/NUL.txt",
        "a/com1",
        "a/b.",
        "a/ b",
        "a/.git/config",
        "a/é",
        "a/\u{1}",
    ] {
        assert!(path_ok(p).is_err(), "{p:?}");
    }
    let main = "---\nname: a\ndescription: x\n---\n## How\n";
    assert!(why(&files(&[("SKILL.md", main), ("f/a", "1"), ("f/A", "2")])).contains("capitals"));
    assert!(why(&files(&[("SKILL.md", main), ("f", "1"), ("f/a", "2")])).contains("folder"));
}

#[test]
fn limits_hold() {
    let main = "---\nname: a\ndescription: x\n---\n## How\n";
    let mut f = files(&[("SKILL.md", main)]);
    f.insert("files/big".into(), vec![0; FOLDER_MAX]);
    assert!(why(&f).contains("the most is 2048"));
    let mut f = files(&[("SKILL.md", main)]);
    for i in 0..FILES_MAX {
        f.insert(format!("files/{i}"), vec![]);
    }
    assert!(why(&f).contains("101 files"));
    let f = files(&[("SKILL.md", &format!("{main}{}", "x".repeat(MAIN_MAX)))]);
    assert!(why(&f).contains("beside it"));
}

#[test]
fn notes_are_for_a_person_and_refuse_nothing() {
    let main = "---\r\nname: a\r\ndescription: x\r\n---\r\n\r\n## How\r\n\r\nSee `one.rs`.\r\n";
    let s = read(&files(&[
        ("SKILL.md", main),
        ("files/one.rs", ""),
        ("files/two.rs", ""),
    ]))
    .unwrap();
    assert_eq!(s.title, "a");
    assert!(s.notes.iter().any(|n| n.contains("two.rs")));
    assert!(!s.notes.iter().any(|n| n.contains("one.rs")));
    assert!(executable(b"#!/bin/sh\n") && !executable(b"echo"));
}
