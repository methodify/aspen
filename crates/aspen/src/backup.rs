//! `aspen backup` and `aspen restore` (docs/BACKUP.md).

use std::io::{IsTerminal as _, Write as _};
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use aspen_node::backup::{self, Config};
use aspen_node::backup_run;
use aspen_node::backup_store::{list, Reader};
use aspen_node::place::{is_far, Cloud, Place};
use aspen_node::restore::{self, Here, Moved};
use aspen_node::still_here::{self, Seen};
use aspen_node::store::{bus_db, db_dir, BusStore};
use aspen_wire::recovery::RecoveryKey;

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

/// Back up every machine of the mesh that can be reached, and wait for them.
pub fn every(data_dir: &Path) -> Result<()> {
    let started = crate::local_api_post(data_dir, "/api/mesh/backup", serde_json::json!({}), 40)?;
    let empty = Vec::new();
    let mut waiting = std::collections::BTreeMap::new();
    let mut bad = 0;
    for n in started["nodes"].as_array().unwrap_or(&empty) {
        let name = n["node"].as_str().unwrap_or_default().to_owned();
        if let Some(run) = n["said"]["run"].as_str() {
            println!("{name}: backing up …");
            waiting.insert(name, run.to_owned());
        } else if n["up"] == false {
            println!("{name}: it's off or can't be reached");
            bad += 1;
        } else {
            let e = n["error"].as_str().unwrap_or("it didn't answer");
            // Another person's machine is theirs to back up.
            if e.contains("forbidden") && !e.contains("unknown op") {
                println!("{name}: it's another person's");
            } else {
                println!("{name}: {e}");
                bad += 1;
            }
        }
    }
    let mut silent = 0;
    while !waiting.is_empty() {
        std::thread::sleep(std::time::Duration::from_secs(1));
        let now = match crate::local_api_get(data_dir, "/api/mesh/backup") {
            Ok(v) => v,
            Err(e) if silent >= 60 => return Err(e),
            Err(_) => {
                silent += 1;
                continue;
            }
        };
        silent = 0;
        for n in now["nodes"].as_array().unwrap_or(&empty) {
            let name = n["node"].as_str().unwrap_or_default();
            let Some(run) = waiting.get(name) else {
                continue;
            };
            let last = &n["said"]["last"];
            if n["up"] == false {
                println!("{name}: it went off meanwhile");
                bad += 1;
            } else if last["run"] != run.as_str() {
                if n["said"].is_object() && n["said"]["running"].is_null() {
                    println!("{name}: the backup stopped");
                    bad += 1;
                } else {
                    continue;
                }
            } else if let Some(e) = last["error"].as_str() {
                println!("{name}: {e}");
                bad += 1;
            } else {
                println!(
                    "{name}: saved {} as {}, {} new{}",
                    size(last["bytes"].as_u64().unwrap_or(0)),
                    last["id"].as_str().unwrap_or("?"),
                    size(last["written"].as_u64().unwrap_or(0)),
                    match last["missing"].as_array().map_or(0, Vec::len) {
                        0 => String::new(),
                        1 => ", without 1 thing (see Settings, Backup)".into(),
                        n => format!(", without {n} things (see Settings, Backup)"),
                    }
                );
            }
            waiting.remove(name);
        }
    }
    if bad > 0 {
        bail!("not every machine has a new backup");
    }
    Ok(())
}

pub fn backup(data_dir: &Path, ask: Ask) -> Result<()> {
    let mut cfg = Config::load(data_dir)?;
    let had = cfg.clone();
    if let Some(to) = ask.to {
        if is_far(&to) {
            cfg.cloud = Some(cloud_keys(&to)?);
            cfg.dir = Some(to);
        } else {
            let to = std::path::absolute(to)?;
            if !to.is_dir() {
                bail!("{} isn't a folder", to.display());
            }
            (cfg.dir, cfg.cloud) = (Some(to), None);
        }
    }
    let Some(dir) = cfg.dir.clone() else {
        bail!("say where the backup goes the first time: `aspen backup --to <folder>`");
    };
    let (node, node_key, _) = backup_run::who(data_dir)?;
    if ask.list {
        let mine = cfg.place(None)?.join(&backup::part(&node, &node_key));
        println!("{}", mine.label());
        for id in list(&mine)? {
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
        if is_far(&dir) && (&cfg.dir, &cfg.cloud) != (&had.dir, &had.cloud) {
            let part = backup::part(&node, &node_key);
            cfg.place(None)?.join(&part).try_out()?;
        }
        backup_run::apply(data_dir, &had, cfg)?;
    }

    println!("Backing up {node} to {} …", dir.display());
    let r = backup_run::run(data_dir, &store, None, "command", None, None)?;
    println!(
        "Saved {} files ({}) as {}. New in the folder: {}.",
        r.saved.files,
        size(r.saved.bytes),
        r.saved.id,
        size(r.saved.written)
    );
    println!("  {}", r.folder);
    if !r.removed.is_empty() {
        println!("Removed {} older.", r.removed.len());
    }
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
    pub new_keys: bool,
    pub dry_run: bool,
    pub yes: bool,
    pub key_env: Option<String>,
}

/// Cloud storage's keys, from the environment.
fn cloud_keys(at: &Path) -> Result<Cloud> {
    let var = |k: &str| std::env::var(k).ok().filter(|v| !v.trim().is_empty());
    let need = |k: &str| var(k).with_context(|| format!("set {k} to use this storage"));
    let azure = at.to_str().is_some_and(|d| d.starts_with("azure:"));
    if at.to_str().is_some_and(|d| d.starts_with("node:")) {
        bail!("to keep backups on another machine, pick it in Settings, Backup");
    }
    Ok(if azure {
        Cloud {
            endpoint: var("AZURE_STORAGE_ENDPOINT"),
            secret: var("AZURE_STORAGE_SAS_TOKEN").map_or_else(|| need("AZURE_STORAGE_KEY"), Ok)?,
            ..Default::default()
        }
    } else {
        Cloud {
            endpoint: var("AWS_ENDPOINT_URL"),
            region: var("AWS_REGION").or_else(|| var("AWS_DEFAULT_REGION")),
            id: Some(need("AWS_ACCESS_KEY_ID")?),
            secret: need("AWS_SECRET_ACCESS_KEY")?,
        }
    })
}

/// One node's folder: the one given, or the one in it that's meant.
fn one_node(from: &Place, node: Option<&str>) -> Result<Place> {
    if !from.list("backups")?.is_empty() {
        return Ok(from.clone());
    }
    let mut all = from.parts()?;
    all.sort();
    let named: Vec<&String> = all
        .iter()
        .filter(|p| node.is_none_or(|n| *p == n || p.rsplit_once('-').is_some_and(|(a, _)| a == n)))
        .collect();
    match named[..] {
        [one] => Ok(from.join(one)),
        [] if all.is_empty() => bail!("{} has no backups in it", from.label()),
        _ => bail!("say which node with --node: {}", all.join(", ")),
    }
}

pub async fn restore(data_dir: &Path, from: &Path, w: Which) -> Result<()> {
    if !w.dry_run && !crate::onenode::is_free(data_dir) {
        bail!(
            "a node is running from {}. Stop it first with `aspen down`",
            data_dir.display()
        );
    }
    let from = if is_far(from) {
        Place::at(from, Some(&cloud_keys(from)?), None)?
    } else {
        Place::from(from)
    };
    let dir = one_node(&from, w.node.as_deref())?;
    let all = list(&dir)?;
    let id = match w.backup {
        Some(id) if all.contains(&id) => id,
        Some(id) => bail!("there's no backup {id}. These are: {}", all.join(", ")),
        None => all
            .last()
            .cloned()
            .with_context(|| format!("{} has no finished backup", dir.label()))?,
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
    let mut here = Here::this_machine(&std::path::absolute(data_dir)?, moved);
    here.new_keys = w.new_keys;
    let p = restore::plan(&read, &id, &here)?;
    show(&p, &here);
    let was = restore::member(&mut read, &id)?;
    if w.new_keys {
        if was.is_none() {
            bail!(
                "this node was in no mesh, so there are no keys to replace: leave out --new-keys"
            );
        }
        println!("\nIt gets new keys, so the old machine doesn't have to be off.");
    } else if let Some((who, meshes)) = &was {
        println!(
            "\nAsking the mesh whether {} is still online. This can take 40 seconds …",
            who.node
        );
        match still_here::look(who, meshes).await {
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
    if w.new_keys {
        rejoin(
            &here.data_dir,
            &p.about,
            was.map(|(_, m)| m).unwrap_or_default(),
        )?;
    }
    println!("\nNext:");
    println!("  - Sign in to the runtimes again. A backup doesn't have your sign-ins.");
    if p.repos.iter().any(|r| !r.there) {
        println!("  - Clone the repositories listed above.");
    }
    println!("  - Start the node with `aspen up -d`. Its agents come back stopped.");
    Ok(())
}

/// What brings a node with new keys back into its mesh.
fn rejoin(
    data_dir: &Path,
    a: &backup::About,
    meshes: Vec<aspen_node::mesh::MeshConfig>,
) -> Result<()> {
    if let Some(root) = a.roots.first() {
        println!(
            "\nThe root key of the mesh {root} was on the old machine, so whoever has it can add \
             machines to that mesh. Make a new one with the same name, which keeps the projects:"
        );
        println!("  1. Here: aspen mesh init {root} --node {}", a.node);
        println!("  2. On each other machine: aspen mesh leave, then aspen mesh enroll");
        println!("  3. Here, for each: aspen mesh certify <what enroll printed>");
        println!("  4. On each other machine: aspen mesh join <what certify printed>");
        return Ok(());
    }
    let files = aspen_node::mesh::MeshFiles::new(data_dir);
    let d = crate::meshops::enroll(&files, &a.node)?;
    let name = meshes.first().map_or("the mesh", |m| m.mesh.as_str());
    println!("\nTo bring it back into {name}, and stop {name} from trusting the old machine:");
    println!("  1. Where {name}'s root key is, run:\n");
    println!(
        "     aspen mesh certify --replace {}\n",
        d.artifact.unwrap_or_default()
    );
    println!("  2. Here, run: aspen mesh join <what that printed>");
    for m in meshes.iter().skip(1) {
        println!(
            "  It was also in {}. Ask there to remove the old keys, and join again.",
            m.mesh
        );
    }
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
    if a.paths.home != here.home.to_string_lossy() {
        println!(
            "  Paths change from {} to {}",
            a.paths.home,
            here.home.display()
        );
    } else if p.paths_change {
        println!("  Some folders are elsewhere on this machine, and paths change with them");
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
