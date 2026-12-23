//! `aspen terms`: what an organization asks of this machine, and accepting
//! it. A shell command, never an API route: an organization's controller can
//! serve the console, and could accept its own terms there.

use std::io::{IsTerminal as _, Write as _};

use anyhow::{anyhow, bail, Result};
use aspen_node::mesh::MeshFiles;
use aspen_node::terms::{self, State};
use aspen_wire::fleet::{self, Terms};

fn day(ts: u64) -> String {
    aspen_node::when::day(ts as i64).unwrap_or_else(|| ts.to_string())
}

/// Print terms that wait for the owner: only what changes, when they
/// accepted some before.
fn print_open(t: &Terms, held: Option<&Terms>, org_name: &str) {
    println!();
    match held {
        None => println!(
            "{org_name}'s terms for this machine (version {}):",
            t.serial
        ),
        Some(_) => println!(
            "{org_name}'s terms for this machine change (version {}). What changes:",
            t.serial
        ),
    }
    for w in terms::changes(held, t, org_name) {
        println!("  - {w}");
    }
    for u in t.unknown() {
        println!("  - {u} (this release of Aspen doesn't know it)");
    }
    let note = fleet::plain(&t.note);
    if !note.is_empty() {
        println!("  A note from {org_name}'s administrators: \"{note}\"");
    }
    match t.accept_by {
        Some(at) if t.required => println!(
            "  Accept them by {}. After that, {org_name} stops renewing this machine's certificate until you do.",
            day(at)
        ),
        Some(at) => println!("  {org_name} asks you to accept them by {}.", day(at)),
        None => {}
    }
    println!();
}

/// Ask the owner, or take the serial they gave as the answer. Refuses when
/// there's no one to ask; `how` says how to answer then.
fn agree(t: &Terms, given: Option<u64>, how: &str) -> Result<()> {
    if let Some(n) = given {
        if n != t.serial {
            bail!(
                "you gave version {n}, and the terms are version {}; read them again, then give that version",
                t.serial
            );
        }
        println!("Accepted: version {n}, as given on the command line.");
        return Ok(());
    }
    if !std::io::stdin().is_terminal() {
        bail!("nobody can answer here, so nothing was accepted. To accept these terms, {how}");
    }
    print!("Do you accept these terms for this machine? [y/N] ");
    std::io::stdout().flush().ok();
    let mut line = String::new();
    std::io::stdin().read_line(&mut line).ok();
    if !matches!(line.trim(), "y" | "Y" | "yes") {
        bail!("you didn't accept the terms; nothing changed");
    }
    Ok(())
}

/// The question at `aspen login`, before anything is sent: nothing to ask
/// when the owner accepted the same terms before, or for a machine of the
/// organization's own.
pub fn at_login(
    t: &Terms,
    held: Option<&Terms>,
    org_name: &str,
    own: bool,
    given: Option<u64>,
) -> Result<()> {
    let unknown = t.unknown();
    if !unknown.is_empty() {
        bail!("{}", terms::update_first(&unknown));
    }
    if own {
        println!("As a machine of {org_name}'s own, it takes these terms:");
        for w in t.words(org_name) {
            println!("  - {w}");
        }
        return Ok(());
    }
    if held.is_some_and(|h| h.same_as(t)) {
        println!(
            "{org_name}'s terms are the ones you accepted before. To read them, run aspen terms."
        );
        return Ok(());
    }
    print_open(t, held, org_name);
    agree(
        t,
        given,
        &format!("run aspen login again with --accept-terms {}", t.serial),
    )
}

struct Org {
    id: String,
    name: String,
    root: Vec<u8>,
    state: State,
}

fn orgs(files: &MeshFiles) -> Result<Vec<Org>> {
    Ok(files
        .load_all_meshes()?
        .into_iter()
        .filter_map(|m| {
            let c = m.controller?;
            Some(Org {
                state: terms::state(&files.data_dir, &m.mesh, &m.root_public),
                name: if c.name.is_empty() {
                    m.mesh.clone()
                } else {
                    c.name
                },
                id: m.mesh,
                root: m.root_public,
            })
        })
        .collect())
}

/// `aspen terms`.
pub fn show(files: &MeshFiles) -> Result<()> {
    let orgs = orgs(files)?;
    if orgs.is_empty() {
        println!("This machine is in no organization. To join one, run aspen login <url>.");
    }
    for o in orgs {
        let held = o.state.in_effect();
        match (&o.state.accepted, &held) {
            (Some(k), Some(t)) => {
                println!(
                    "{} ({}): you accepted version {} on {}.",
                    o.name,
                    o.id,
                    t.serial,
                    day(k.at)
                );
                for w in t.words(&o.name) {
                    println!("  - {w}");
                }
            }
            _ if o.state.offered.is_none() => {
                println!(
                    "{} ({}) has no terms. As for every organization:",
                    o.name, o.id
                );
                for w in Terms::default().words(&o.name) {
                    println!("  - {w}");
                }
            }
            _ => println!("{} ({}): you accepted no terms.", o.name, o.id),
        }
        if let Some(t) = o.state.open() {
            print_open(&t, held.as_ref(), &o.name);
            println!("To accept them, run {}.", terms::command(&o.id));
        }
    }
    Ok(())
}

/// `aspen terms accept <org>`.
pub fn accept(files: &MeshFiles, org: &str, given: Option<u64>) -> Result<()> {
    let o = orgs(files)?
        .into_iter()
        .find(|o| o.id == org || o.name.eq_ignore_ascii_case(org))
        .ok_or_else(|| {
            anyhow!("this machine is in no organization {org:?}; aspen terms lists them")
        })?;
    let (Some(t), Some(k)) = (o.state.open(), &o.state.offered) else {
        println!("Nothing to accept: {} asks for nothing new.", o.name);
        return Ok(());
    };
    let unknown = t.unknown();
    if !unknown.is_empty() {
        bail!("{}", terms::update_first(&unknown));
    }
    print_open(&t, o.state.in_effect().as_ref(), &o.name);
    agree(
        &t,
        given,
        &format!("run {} --serial {}", terms::command(&o.id), t.serial),
    )?;
    // The document that was shown, also when a newer one came meanwhile.
    terms::accept(&files.data_dir, &o.id, &o.root, &k.doc)?;
    println!(
        "Accepted {}'s terms, version {}. The node tells {} within a minute.",
        o.name, t.serial, o.name
    );
    Ok(())
}
