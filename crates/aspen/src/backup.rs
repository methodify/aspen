//! `aspen backup` and `aspen restore` (docs/BACKUP.md).

use std::io::{IsTerminal as _, Write as _};
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use aspen_node::backup::{self, Config, From};
use aspen_node::backup_store::{backups, Reader};
use aspen_node::restore::{self, Here, Moved};
use aspen_node::still_here::{self, Seen};
use aspen_node::store::{bus_db, db_dir, BusStore};
use aspen_wire::recovery::RecoveryKey;
use sha2::Digest as _;

pub struct Ask {
    pub to: Option<PathBuf>,
    pub new_key: bool,
    pub include_work: Vec<PathBuf>,
    pub leave_out_work: Vec<PathBuf>,
    pub list: bool,
}

fn line(ask: &str) -> Result<String> {
    print!("{ask}");
    std::io::stdout().flush()?;
    let mut s = String::new();
    if std::io::stdin().read_line(&mut s)? == 0 {
        bail!("no answer");
    }
    Ok(s.trim().to_owned())
}

fn size(b: u64) -> String {
    match b {
        0..=999_999 => format!("{} KB", b.div_ceil(1000)),
        1_000_000..=999_999_999 => format!("{:.1} MB", b as f64 / 1e6),
        _ => format!("{:.1} GB", b as f64 / 1e9),
    }
}

/// The node's name and key. One that never joined a mesh has neither, and
/// goes by its machine and folder.
fn who(data_dir: &Path) -> Result<(String, Vec<u8>, Vec<String>)> {
    let files = aspen_node::mesh::MeshFiles::new(data_dir);
    let roots = files.load_root()?.map(|r| r.mesh).into_iter().collect();
    Ok(match files.load_identity()? {
        Some(id) => (id.node, id.ed_public, roots),
        None => {
            let name = aspen_node::federation::hostname().unwrap_or_else(|| "node".into());
            let real = dunce::canonicalize(data_dir).unwrap_or_else(|_| data_dir.to_owned());
            let key = sha2::Sha256::digest(format!("{name}\n{}", real.display()));
            (name, key.to_vec(), roots)
        }
    })
}

/// Show a new recovery key once, and have part of it typed back.
fn new_key() -> Result<Vec<u8>> {
    if !std::io::stdin().is_terminal() || !std::io::stdout().is_terminal() {
        bail!(
            "a new recovery key is shown once, so make it in a terminal: run `aspen backup` there"
        );
    }
    let key = RecoveryKey::create();
    let text = key.text();
    println!("This is the recovery key for your backups:\n\n  {text}\n");
    println!("Keep it in your password manager or on paper, not on this machine.");
    println!("Aspen doesn't keep it. Without it, nobody can open the backups.\n");
    let groups: Vec<&str> = text.split('-').collect();
    for n in [3, 11] {
        loop {
            let said = line(&format!(
                "To check your copy, type group {n} of {}: ",
                groups.len()
            ))?;
            if said.eq_ignore_ascii_case(groups[n - 1]) {
                break;
            }
            println!("That isn't group {n}.");
        }
    }
    println!();
    Ok(key.public().bytes().to_vec())
}

pub fn backup(data_dir: &Path, ask: Ask) -> Result<()> {
    let mut cfg = Config::load(data_dir)?;
    let had = cfg.clone();
    if let Some(to) = ask.to {
        let to = std::path::absolute(to)?;
        if !to.is_dir() {
            bail!("{} isn't a folder", to.display());
        }
        cfg.dir = Some(to);
    }
    let Some(dir) = cfg.dir.clone() else {
        bail!("say where the backup goes the first time: `aspen backup --to <folder>`");
    };
    let (node, node_key, roots) = who(data_dir)?;
    if ask.list {
        let mine = backup::folder(&dir, &node, &node_key);
        println!("{}", mine.display());
        for id in backups(&mine) {
            println!("  {id}");
        }
        return Ok(());
    }
    let store = BusStore::open(&bus_db(data_dir, &db_dir(data_dir))?)?;
    let repos = store.repos()?;
    for (list, add) in [(&ask.include_work, true), (&ask.leave_out_work, false)] {
        for p in list {
            let p = aspen_node::node::normalize_repo(&std::path::absolute(p)?);
            let name = p.to_string_lossy().into_owned();
            if !add {
                cfg.work.remove(&name);
            } else if repos.iter().any(|r| r.path == p) {
                cfg.work.insert(name);
            } else {
                bail!("{name} isn't one of {node}'s repositories");
            }
        }
    }
    if cfg.key.is_empty() || ask.new_key {
        cfg.key = new_key()?;
    }
    if cfg != had {
        cfg.save(data_dir)?;
    }

    println!("Backing up {node} to {} …", dir.display());
    let r = backup::save(
        &From {
            data_dir,
            store: &store,
            node: &node,
            node_key: &node_key,
            roots,
        },
        &cfg,
    )?;
    println!(
        "Saved {} files ({}) as {}. New in the folder: {}.",
        r.saved.files,
        size(r.saved.bytes),
        r.saved.id,
        size(r.saved.written)
    );
    println!("  {}", r.folder.display());
    if r.same_disk {
        println!(
            "\nThis folder is on the same disk as Aspen, so it doesn't help if the disk fails."
        );
    }
    if !r.about.missing.is_empty() {
        println!("\nNot in the backup:");
        for (what, why) in &r.about.missing {
            println!("  {what}: {why}");
        }
    }
    let work: Vec<_> = r
        .about
        .repos
        .iter()
        .filter(|x| x.work.is_none() && (x.uncommitted > 0 || x.unpushed > 0))
        .collect();
    if !work.is_empty() {
        println!("\nWork that's only on this machine, and not in the backup:");
        for x in work {
            println!("  {}: {}", x.path, only_here(x.uncommitted, x.unpushed));
        }
        println!("Commit and push it, or add `--include-work <folder>`.");
    }
    Ok(())
}

fn only_here(uncommitted: u32, unpushed: u32) -> String {
    let n = |n: u32, one: &str, many: &str| match n {
        0 => None,
        1 => Some(format!("1 {one}")),
        n => Some(format!("{n} {many}")),
    };
    [
        n(uncommitted, "uncommitted file", "uncommitted files"),
        n(unpushed, "unpushed commit", "unpushed commits"),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(", ")
}

pub struct Which {
    pub node: Option<String>,
    pub backup: Option<String>,
    pub moved: Vec<String>,
    pub dry_run: bool,
    pub yes: bool,
    pub key_env: Option<String>,
}

/// One node's folder: the one given, or the one in it that's meant.
fn one_node(from: &Path, node: Option<&str>) -> Result<PathBuf> {
    if from.join("backups").is_dir() {
        return Ok(from.to_owned());
    }
    let mut all: Vec<PathBuf> = std::fs::read_dir(from)
        .with_context(|| format!("reading {}", from.display()))?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.join("backups").is_dir())
        .collect();
    all.sort();
    let name = |p: &PathBuf| {
        p.file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned()
    };
    let named: Vec<&PathBuf> = all
        .iter()
        .filter(|p| {
            node.is_none_or(|n| {
                let p = name(p);
                p == n || p.rsplit_once('-').is_some_and(|(a, _)| a == n)
            })
        })
        .collect();
    match named[..] {
        [one] => Ok(one.clone()),
        [] if all.is_empty() => bail!("{} has no backups in it", from.display()),
        _ => bail!(
            "say which node with --node: {}",
            all.iter().map(name).collect::<Vec<_>>().join(", ")
        ),
    }
}

pub async fn restore(data_dir: &Path, from: &Path, w: Which) -> Result<()> {
    if !w.dry_run && !crate::onenode::is_free(data_dir) {
        bail!(
            "a node is running from {}. Stop it first with `aspen down`",
            data_dir.display()
        );
    }
    let dir = one_node(from, w.node.as_deref())?;
    let all = backups(&dir);
    let id = match w.backup {
        Some(id) if all.contains(&id) => id,
        Some(id) => bail!("there's no backup {id}. These are: {}", all.join(", ")),
        None => all
            .last()
            .cloned()
            .with_context(|| format!("{} has no finished backup", dir.display()))?,
    };
    let key = match &w.key_env {
        Some(n) => std::env::var(n).map_err(|_| anyhow::anyhow!("${n} is not set"))?,
        None => rpassword::prompt_password("recovery key: ")?,
    };
    let mut moved = Moved::new();
    for m in &w.moved {
        let (old, new) = m
            .split_once('=')
            .with_context(|| format!("{m:?} isn't OLD=NEW"))?;
        moved.insert(old.into(), std::path::absolute(new)?);
    }
    let mut read = Reader::new(&dir, RecoveryKey::parse(&key)?);
    let here = Here::this_machine(&std::path::absolute(data_dir)?, moved);
    let p = restore::plan(&read, &id, &here)?;
    show(&p, &here);
    if let Some((who, meshes)) = restore::member(&mut read, &id)? {
        println!(
            "\nAsking the mesh whether {} is still online. This can take 40 seconds …",
            who.node
        );
        match still_here::look(&who, &meshes).await {
            Seen::Online(by) => bail!(
                "{} is online: {by} sees it. Two nodes with one name and key would take each \
                 other's place. Stop the old one for good first",
                who.node
            ),
            Seen::Gone => println!("It isn't."),
            Seen::Unknown(why) => {
                println!(
                    "Nobody could say. Make sure yourself that the old machine is off for good."
                );
                for w in why {
                    println!("  {w}");
                }
            }
        }
    }
    if w.dry_run {
        return Ok(());
    }
    if !w.yes && !matches!(line("\nRestore? [y/N] ")?.as_str(), "y" | "Y" | "yes") {
        println!("Nothing changed.");
        return Ok(());
    }
    println!("Restoring …");
    let d = restore::apply(&mut read, &id, &here)?;
    println!(
        "\n{} is back. Wrote {} transcripts and memory files; {} were here already.",
        p.about.node, d.written, d.had
    );
    if !d.kept.is_empty() {
        println!("These differ from the backup, and stay as they are:");
        for k in &d.kept {
            println!("  {}", k.display());
        }
    }
    if let Some(a) = &d.aside {
        println!("The folder that was here is now {}", a.display());
    }
    if let Some(w) = &d.work {
        println!("Uncommitted and unpushed work is in {}", w.display());
    }
    println!("\nNext:");
    println!("  - Sign in to the runtimes again. A backup doesn't have your sign-ins.");
    if p.repos.iter().any(|r| !r.there) {
        println!("  - Clone the repositories listed above.");
    }
    println!("  - Start the node with `aspen up -d`. Its agents come back stopped.");
    Ok(())
}

fn show(p: &restore::Plan, here: &Here) {
    let a = &p.about;
    let when = jiff::Timestamp::from_second(a.at as i64)
        .unwrap_or_default()
        .strftime("%Y-%m-%d %H:%M UTC");
    println!(
        "\nBackup of {} from {when}: {} files, {}",
        a.node,
        p.files,
        size(p.bytes)
    );
    for m in &a.roots {
        println!("  It has the root key of the mesh {m}.");
    }
    println!("  Agents: {}, all stopped", a.agents.len());
    println!(
        "  Transcripts and memory files: {} new here, {} here already (they're never cut short)",
        p.new_files, p.here_files
    );
    if p.aside {
        println!(
            "  {} isn't empty: it's set aside, not deleted",
            here.data_dir.display()
        );
    }
    if p.paths_change {
        println!(
            "  Paths change from {} to {}",
            a.paths.home,
            here.home.display()
        );
    }
    let missing: Vec<_> = p.repos.iter().filter(|r| !r.there).collect();
    if !missing.is_empty() {
        println!("\nRepositories to clone:");
        for r in missing {
            match &r.origin {
                Some(o) => println!("  git clone {o} \"{}\"", r.path),
                None => println!("  {} (it had no origin)", r.path),
            }
            let lost = only_here(r.uncommitted, r.unpushed);
            if !lost.is_empty() {
                let has = if r.work {
                    "is in the backup"
                } else {
                    "isn't in the backup"
                };
                println!("    {lost}: {has}");
            }
        }
    }
    for (title, list) in [
        ("The backup was made without:", &a.missing),
        ("Can't be written here:", &p.cant),
    ] {
        if !list.is_empty() {
            println!("\n{title}");
            for (what, why) in list {
                println!("  {what}: {why}");
            }
        }
    }
}
