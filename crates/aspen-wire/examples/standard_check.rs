//! Read folders as standards (docs/STANDARDS.md) and say what is wrong:
//!
//! ```text
//! cargo run -p aspen-wire --example standard_check -- <folder>...
//! ```

use std::path::Path;

use aspen_wire::standard::{read, Files};

fn load(root: &Path, dir: &Path, out: &mut Files) -> std::io::Result<()> {
    for e in std::fs::read_dir(dir)? {
        let e = e?;
        let p = e.path();
        // A link isn't followed: a standard holds its own files.
        if e.file_type()?.is_dir() {
            load(root, &p, out)?;
        } else if e.file_type()?.is_file() {
            let rel = p.strip_prefix(root).expect("under the root");
            let rel: Vec<_> = rel.iter().map(|c| c.to_string_lossy()).collect();
            out.insert(rel.join("/"), std::fs::read(&p)?);
        }
    }
    Ok(())
}

fn main() -> std::io::Result<()> {
    let mut failed = false;
    for a in std::env::args().skip(1) {
        let dir = Path::new(&a);
        let mut f = Files::new();
        load(dir, dir, &mut f)?;
        match read(&f) {
            Ok(s) => {
                println!(
                    "{}: {} ({} files) {}",
                    s.header.name,
                    s.title,
                    f.len(),
                    s.hash
                );
                if dir.file_name().is_some_and(|n| *n != *s.header.name) {
                    println!("  note: the folder has another name");
                }
                for n in s.notes {
                    println!("  note: {n}");
                }
            }
            Err(e) => {
                failed = true;
                println!("{a}: refused");
                for r in e.reasons {
                    println!("  {r}");
                }
            }
        }
    }
    std::process::exit(failed.into())
}
