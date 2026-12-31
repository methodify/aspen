//! A backup opened on the node that made it, to fill in what's missing or
//! to go back (docs/BACKUP.md). The person's recovery key comes with the
//! first call and is only kept in memory, until the backup is closed or
//! nobody has used it for half an hour.

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};
use aspen_wire::recovery::RecoveryKey;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::backup::{self, About, Config};
use crate::backup_store::{Backup, Reader};
use crate::goback::{self, Pick, Went};
use crate::node::NodeInner;
use crate::place::Place;
use crate::restore::{self, Here, Moved};
use crate::store::{now_epoch, BusStore, Template};

const PREFIX: &str = "opened-";
const IDLE: Duration = Duration::from_secs(30 * 60);

pub struct Opened {
    session: String,
    id: String,
    read: Reader,
    files: Backup,
    about: About,
    store: BusStore,
    /// Its database's folder. After `store`, so it goes once that is closed.
    aside: tempfile::TempDir,
    /// What's on its way.
    tmp: tempfile::TempDir,
    /// The contents of project files it has, by SHA-256.
    blobs: HashMap<String, String>,
    used: Instant,
}

#[derive(Default)]
pub struct Desk {
    open: Mutex<Option<Opened>>,
    /// What's being done now.
    doing: Mutex<Option<Now>>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Now {
    pub run: String,
    pub since: f64,
    pub step: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct Ask {
    pub session: String,
    /// Go back. Without it, only what's gone is filled in.
    #[serde(default)]
    pub back: bool,
    #[serde(default)]
    pub projects: Vec<Pick>,
    #[serde(default)]
    pub agents: Vec<String>,
    /// The conversations that aren't on the machine any more.
    #[serde(default)]
    pub conversations: bool,
    /// Templates and skills that are gone.
    #[serde(default)]
    pub shared: bool,
}

/// How it went: kept in `backup-state.json`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Restored {
    pub run: String,
    pub at: f64,
    pub back: bool,
    /// The backup it came from, and the one made before it started.
    pub backup: String,
    #[serde(default)]
    pub safety: Option<String>,
    #[serde(default)]
    pub projects: Vec<Went>,
    #[serde(default)]
    pub agents: Vec<String>,
    #[serde(default)]
    pub conversations: usize,
    #[serde(default)]
    pub shared: usize,
    /// What didn't work, and why.
    #[serde(default)]
    pub failed: Vec<(String, String)>,
}

fn here(inner: &NodeInner) -> Result<Here> {
    let dir = inner.data_dir.as_deref().context("node has no data dir")?;
    Ok(Here::this_machine(dir, Moved::new()))
}

/// Other machines' folders in the same place, and older ones of this one.
pub fn others(root: &Place, mine: &str) -> Vec<Value> {
    let mut parts = root.parts().unwrap_or_default();
    parts.sort();
    parts
        .into_iter()
        .filter(|p| p != mine)
        .filter_map(|p| {
            let mut ids = crate::backup_store::backups(root.join(&p));
            ids.reverse();
            (!ids.is_empty()).then(|| json!({ "part": p, "ids": ids }))
        })
        .collect()
}

/// Open a backup: `id`, `key`, and with `part` one of another folder beside
/// this node's. Answers with what it could bring back.
pub fn open(inner: &Arc<NodeInner>, body: &Value) -> Result<Value> {
    free(inner)?;
    let s = |k: &str| body[k].as_str().map(str::trim).filter(|s| !s.is_empty());
    let dir = inner.data_dir.as_deref().context("node has no data dir")?;
    let cfg = Config::load(dir)?;
    let root = cfg.place(Some(inner))?;
    let key = RecoveryKey::parse(s("key").context("the recovery key is missing")?)?;
    let from = match s("part") {
        Some(p) if p.contains(['/', '\\']) || p.starts_with('.') => bail!("no such folder"),
        Some(p) => root.join(p),
        None => {
            let (node, node_key, _) = crate::backup_run::who(dir)?;
            root.join(&backup::part(&node, &node_key))
        }
    };
    let id = s("id").context("say which backup")?;
    if !crate::backup_store::list(&from)?.iter().any(|b| b == id) {
        bail!("there's no backup {id}");
    }
    let mut read = Reader::new(&from, key);
    let files = read.backup(id)?;
    let about: About = serde_json::from_value(files.about.clone())
        .context("the backup doesn't say whose it is")?;
    let staging = crate::migrate::staging_root(dir);
    std::fs::create_dir_all(&staging)?;
    let tmp = tempfile::Builder::new()
        .prefix(PREFIX)
        .tempdir_in(&staging)?;
    let aside = crate::store::aside(dir, PREFIX)?;
    let db = aside.path().join("bus.db");
    let e = files
        .files
        .get("db/bus.db")
        .context("the backup has no database")?
        .clone();
    read.read(&e, &mut std::fs::File::create(&db)?)?;
    let store = BusStore::open(&db)?;
    let blobs = files
        .files
        .keys()
        .filter_map(|n| {
            let sha = n.strip_prefix("data/blobs/")?.rsplit('/').next()?;
            Some((sha.to_owned(), n.clone()))
        })
        .collect();
    let o = Opened {
        session: aspen_wire::identity::random_id(),
        id: id.to_owned(),
        read,
        files,
        about,
        store,
        aside,
        tmp,
        blobs,
        used: Instant::now(),
    };
    let v = o.plan(inner)?;
    *inner.backup.desk.open.lock().unwrap() = Some(o);
    Ok(v)
}

impl Opened {
    fn when(&self) -> String {
        jiff::Timestamp::from_second(self.about.at as i64)
            .unwrap_or_default()
            .to_zoned_datetime(jiff::tz::TimeZone::system())
            .strftime("%-d %B %Y, %H:%M")
            .to_string()
    }

    /// It's this node's own, so its agents and conversations are too.
    fn own(&self, inner: &NodeInner) -> bool {
        let dir = inner.data_dir.as_deref();
        dir.and_then(|d| crate::backup_run::who(d).ok())
            .is_some_and(|(node, ..)| node == self.about.node)
    }

    fn agents(&self, inner: &NodeInner) -> Result<Vec<&backup::Agent>> {
        if !self.own(inner) || crate::holders::is_home(inner) {
            return Ok(vec![]);
        }
        let have: BTreeSet<String> = inner.store.agents()?.into_iter().map(|a| a.name).collect();
        Ok(self
            .about
            .agents
            .iter()
            .filter(|a| !have.contains(&a.name))
            .collect())
    }

    fn conversations(&self, inner: &NodeInner) -> Result<Vec<String>> {
        if !self.own(inner) {
            return Ok(vec![]);
        }
        Ok(restore::gone(&self.files, &self.about, &here(inner)?))
    }

    /// Templates, then skills, that aren't here.
    fn shared(&self, inner: &NodeInner) -> Result<(Vec<Template>, Vec<Template>)> {
        let gone = |was: Vec<Template>, now: Vec<Template>| {
            was.into_iter()
                .filter(|t| !now.iter().any(|n| n.id == t.id))
                .collect()
        };
        Ok((
            gone(self.store.templates(false)?, inner.store.templates(false)?),
            gone(self.store.skills(false)?, inner.store.skills(false)?),
        ))
    }

    fn plan(&self, inner: &NodeInner) -> Result<Value> {
        let has = |sha: &str| self.blobs.contains_key(sha);
        let projects = goback::projects(&self.store)?
            .iter()
            .map(|b| goback::plan(inner, &self.store, b, &has))
            .collect::<Result<Vec<_>>>()?;
        let gone = self.conversations(inner)?;
        let agents: Vec<Value> = self
            .agents(inner)?
            .into_iter()
            .map(|a| {
                json!({
                    "name": a.name,
                    "repo": a.repo,
                    "there": Path::new(&a.repo).is_dir(),
                })
            })
            .collect();
        let (templates, skills) = self.shared(inner)?;
        let names = |l: Vec<Template>| l.into_iter().map(|t| t.name).collect::<Vec<_>>();
        Ok(json!({
            "session": self.session,
            "id": self.id,
            "node": self.about.node,
            "at": self.about.at,
            "projects": projects,
            "theirs": self.about.theirs,
            "agents": agents,
            "conversations": gone.iter().filter(|n| is_transcript(n)).count(),
            "templates": names(templates),
            "skills": names(skills),
        }))
    }
}

/// A conversation itself, not a file that belongs to one.
fn is_transcript(name: &str) -> bool {
    match name.strip_prefix("claude/") {
        Some(rest) => rest.ends_with(".jsonl") && rest.matches('/').count() == 1,
        None => name.starts_with("codex/"),
    }
}

/// The opened backup's plan again, worked out from how things are now.
pub fn plan(inner: &Arc<NodeInner>, body: &Value) -> Result<Value> {
    free(inner)?;
    let mut open = inner.backup.desk.open.lock().unwrap();
    let o = opened(&mut open, body["session"].as_str().unwrap_or(""))?;
    o.plan(inner)
}

fn opened<'a>(open: &'a mut Option<Opened>, session: &str) -> Result<&'a mut Opened> {
    match open {
        Some(o) if o.session == session => {
            o.used = Instant::now();
            Ok(o)
        }
        _ => bail!("the backup was closed. Open it again"),
    }
}

/// Copies that a node which stopped had open.
pub(crate) fn clear(data_dir: &Path) {
    for dir in [data_dir, &crate::store::db_dir(data_dir)] {
        let all = std::fs::read_dir(crate::migrate::staging_root(dir));
        for e in all.into_iter().flatten().flatten() {
            if e.file_name().to_string_lossy().starts_with(PREFIX) {
                let _ = std::fs::remove_dir_all(e.path());
            }
        }
    }
}

/// One restore at a time, and nothing else has the backup meanwhile.
fn free(inner: &NodeInner) -> Result<()> {
    if doing(inner).is_some() {
        bail!("{} is bringing something back already", inner.node_name());
    }
    Ok(())
}

pub fn close(inner: &NodeInner) {
    // One at work has it, and closes it.
    if let Ok(mut o) = inner.backup.desk.open.try_lock() {
        *o = None;
    }
}

/// Nobody has used it for a while: forget the key.
pub fn close_idle(inner: &NodeInner) {
    if let Ok(mut o) = inner.backup.desk.open.try_lock() {
        if o.as_ref().is_some_and(|o| o.used.elapsed() > IDLE) {
            *o = None;
        }
    }
}

pub fn doing(inner: &NodeInner) -> Option<Now> {
    inner.backup.desk.doing.lock().unwrap().clone()
}

/// Whether the caller may bring a project back here.
fn may(inner: &NodeInner, c: &crate::caller::Caller, id: &str, was: &BusStore) -> Result<()> {
    if c.admin || (c.owner && crate::holders::is_home(inner)) {
        return Ok(());
    }
    if crate::boards::project_mesh(inner, id).is_some() {
        let need = crate::authz::ctl_need(crate::authz::Cap::ProjectAdmin);
        let about = crate::authz::About::project(id);
        return crate::authz::allowed_about(inner, need, c, &about)
            .map_err(|e| anyhow::anyhow!("{e}"));
    }
    let b = was.boards(false)?.into_iter().find(|b| b.id == id);
    let b = b.with_context(|| format!("the backup has no project {id}"))?;
    let made = b.creator.is_some() && b.creator == c.person.as_ref().map(|p| p.id.clone());
    let mesh = crate::boards::mesh_of(inner, &b);
    if c.mesh_owner || made || inner.mesh().is_none() || crate::authz::owner_in_mesh(inner, &mesh) {
        return Ok(());
    }
    bail!("forbidden: {} is someone else's project", b.name)
}

/// Do what the person picked. It checks, answers at once, and goes on by
/// itself: it's done when `restored` in the node's status has the same run.
pub fn start(inner: &Arc<NodeInner>, body: &Value) -> Result<Value> {
    let ask: Ask = serde_json::from_value(body.clone()).context("that isn't a restore")?;
    let c = crate::caller::current().unwrap_or_else(|| crate::caller::local(inner));
    let by = c.by();
    free(inner)?;
    {
        let mut open = inner.backup.desk.open.lock().unwrap();
        let o = opened(&mut open, &ask.session)?;
        let d = goback::Doing {
            inner,
            was: &o.store,
            by: by.clone(),
            when: o.when(),
            back: ask.back,
        };
        for p in &ask.projects {
            if !p.copy {
                may(inner, &c, &p.id, &o.store)?;
            }
            d.check(p)?;
        }
    }
    let run = aspen_wire::identity::random_id();
    {
        let mut doing = inner.backup.desk.doing.lock().unwrap();
        if doing.is_some() {
            bail!("{} is bringing something back already", inner.node_name());
        }
        *doing = Some(Now {
            run: run.clone(),
            since: now_epoch(),
            step: "Starting".into(),
        });
    }
    let (inner, name) = (inner.clone(), run.clone());
    // It writes notices and starts turns, so it needs the runtime.
    let rt = tokio::runtime::Handle::current();
    std::thread::Builder::new()
        .name("restore".into())
        .spawn(move || {
            let _rt = rt.enter();
            let mut out = Restored {
                run: name,
                at: now_epoch(),
                back: ask.back,
                ..Default::default()
            };
            let made = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                go(&inner, &ask, by, &mut out)
            }));
            match made {
                Ok(Ok(())) => {}
                Ok(Err(e)) => out.failed.push((String::new(), format!("{e:#}"))),
                Err(_) => out.failed.push((String::new(), "it stopped".into())),
            }
            if let Err(e) = crate::backup_run::restored(&inner, out) {
                tracing::warn!("writing down how the restore went: {e:#}");
            }
            *inner.backup.desk.doing.lock().unwrap() = None;
            crate::projfiles::wake();
            crate::federation::broadcast_roster(&inner);
        })?;
    Ok(json!({ "run": run }))
}

fn step(inner: &NodeInner, what: &str) {
    if let Some(n) = &mut *inner.backup.desk.doing.lock().unwrap() {
        n.step = what.to_owned();
    }
}

fn go(inner: &Arc<NodeInner>, ask: &Ask, by: crate::caller::By, out: &mut Restored) -> Result<()> {
    let dir = inner.data_dir.as_deref().context("node has no data dir")?;
    let mut open = inner.backup.desk.open.lock().unwrap();
    let o = opened(&mut open, &ask.session)?;
    out.backup = o.id.clone();
    let when = o.when();
    if ask.back {
        step(inner, "Backing up how things are now");
        let why = format!("before going back to {when}");
        let r = crate::backup_run::run(dir, &inner.store, Some(inner), &out.run, Some(&why), None)
            .context("nothing changed, because the backup of how things are now didn't work")?;
        out.safety = Some(r.saved.id);
    }
    let Opened {
        read,
        files,
        store,
        blobs,
        ..
    } = &mut *o;
    let mut fetch = |sha: &str| -> Option<Vec<u8>> {
        let mut b = Vec::new();
        read.read(files.files.get(blobs.get(sha)?)?, &mut b).ok()?;
        Some(b)
    };
    let d = goback::Doing {
        inner,
        was: store,
        by,
        when,
        back: ask.back,
    };
    for p in &ask.projects {
        let name = d.name(&p.id);
        step(inner, &name);
        match d.project(p, &mut fetch) {
            Ok(w) => out.projects.push(w),
            Err(e) => out.failed.push((name, format!("{e:#}"))),
        }
    }

    let gone = o.conversations(inner)?;
    let mut want: Vec<String> = Vec::new();
    let known: Vec<String> = o
        .agents(inner)?
        .into_iter()
        .map(|a| a.name.clone())
        .collect();
    for a in ask.agents.iter().filter(|a| known.contains(a)) {
        step(inner, a);
        match inner.store.take_agent(&o.aside.path().join("bus.db"), a) {
            Ok(_) => {
                let sids = o.store.sessions_of(a)?;
                let of = |n: &&String| sids.iter().any(|s| s.len() > 8 && n.contains(s.as_str()));
                want.extend(gone.iter().filter(of).cloned());
                out.agents.push(a.clone());
            }
            Err(e) => out.failed.push((format!("@{a}"), format!("{e:#}"))),
        }
    }
    if ask.conversations {
        want = gone;
    }
    if !want.is_empty() {
        step(inner, "Conversations");
        let to: PathBuf = o.tmp.path().join("files");
        std::fs::create_dir_all(&to)?;
        restore::put(&mut o.read, &o.files, &o.about, &here(inner)?, &want, &to)?;
        out.conversations = want.iter().filter(|n| is_transcript(n)).count();
    }
    if ask.shared {
        let (templates, skills) = o.shared(inner)?;
        for mut t in templates {
            t.updated_at = inner.store.hlc_now();
            out.shared += usize::from(inner.store.upsert_template(&t)?);
        }
        for mut t in skills {
            t.updated_at = inner.store.hlc_now();
            out.shared += usize::from(inner.store.upsert_skill(&t)?);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Rig {
        _t: tempfile::TempDir,
        node: crate::node::Node,
        key: String,
    }

    fn rig() -> Rig {
        use base64::Engine as _;
        let t = tempfile::tempdir().unwrap();
        let to = t.path().join("to");
        std::fs::create_dir(&to).unwrap();
        let node = crate::node::Node::open(&t.path().join("data")).unwrap();
        let key = RecoveryKey::create();
        let public = base64::engine::general_purpose::STANDARD.encode(key.public().bytes());
        crate::backup_run::change(&node.inner, &json!({ "dir": to, "key": public })).unwrap();
        Rig {
            _t: t,
            node,
            key: key.text(),
        }
    }

    impl Rig {
        fn n(&self) -> &Arc<NodeInner> {
            &self.node.inner
        }

        fn save(&self) -> String {
            let dir = self.n().data_dir.clone().unwrap();
            let r = crate::backup_run::run(&dir, &self.n().store, None, "r", None, None).unwrap();
            r.saved.id
        }

        fn open(&self, id: &str) -> Value {
            open(self.n(), &json!({ "id": id, "key": self.key })).unwrap()
        }

        async fn restore(&self, body: Value) -> Restored {
            let run = start(self.n(), &body).unwrap()["run"].clone();
            for _ in 0..500 {
                let v = crate::backup_run::status(self.n()).unwrap();
                if v["restored"]["run"] == run && v["restoring"].is_null() {
                    return serde_json::from_value(v["restored"].clone()).unwrap();
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            panic!("it never finished");
        }

        fn project(&self, id: &str) -> crate::store::Board {
            crate::boards::find(self.n(), id).unwrap()
        }

        /// What the project reads like.
        fn reads(&self, id: &str) -> Value {
            let n = self.n();
            let b = self.project(id);
            let mut items: Vec<_> = n.store.work_items(Some(id)).unwrap();
            items.retain(|w| !w.deleted);
            items.sort_by(|a, b| a.title.cmp(&b.title));
            let mut files = n.store.file_entries(Some(id)).unwrap();
            files.retain(|f| !f.deleted);
            files.sort_by(|a, b| a.path.cmp(&b.path));
            json!({
                "name": b.name,
                "deleted": b.deleted,
                "charter": b.charter,
                "items": items.iter().map(|w| json!([w.title, w.status])).collect::<Vec<_>>(),
                "files": files.iter().map(|f| json!([f.path, f.sha])).collect::<Vec<_>>(),
            })
        }
    }

    fn item(title: &str) -> crate::work::NewItem {
        crate::work::NewItem {
            title: title.into(),
            ..Default::default()
        }
    }

    fn lines(v: &Value) -> Vec<(String, String, String)> {
        let s = |x: &Value| x.as_str().unwrap().to_owned();
        let l = v["projects"][0]["steps"].as_array().unwrap();
        l.iter()
            .map(|x| (s(&x["why"]), s(&x["what"]), s(&x["name"])))
            .collect()
    }

    /// A project with two items and two files, backed up, then changed in
    /// every way.
    async fn changed(r: &Rig) -> (String, Value, Value) {
        let n = r.n();
        let new = json!({ "id": "p1", "name": "Alpha", "charter": "First", "status": "active" });
        crate::boards::patch_and_notify(n, &new).unwrap();
        let b = r.project("p1");
        let keep = crate::work::add(n, &b, "operator", item("A keep")).unwrap();
        let lose = crate::work::add(n, &b, "operator", item("B lose")).unwrap();
        crate::projfiles::write(n, "p1", "a.md", b"one", "operator").unwrap();
        crate::projfiles::write(n, "p1", "b.md", b"two", "operator").unwrap();
        let was = r.reads("p1");
        let id = r.save();

        let patch = json!({ "id": "p1", "name": "Alpha", "charter": "Second" });
        crate::boards::patch_and_notify(n, &patch).unwrap();
        crate::work::close(n, &b, "operator", &keep.id, "done").unwrap();
        let mut gone = lose;
        gone.deleted = true;
        crate::work::touch(&mut gone, &["deleted"], n.store.hlc_now());
        n.store.put_work(&gone).unwrap();
        crate::work::add(n, &b, "operator", item("C new")).unwrap();
        crate::projfiles::write(n, "p1", "a.md", b"one, changed", "operator").unwrap();
        crate::projfiles::delete(n, "p1", "b.md", "operator").unwrap();
        crate::projfiles::write(n, "p1", "c.md", b"three", "operator").unwrap();
        (id, was, r.reads("p1"))
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_project_goes_back_and_forward_again() {
        let r = rig();
        let (id, was, now) = changed(&r).await;
        let v = r.open(&id);
        let l = lines(&v);
        let has = |why: &str, what: &str| {
            l.iter()
                .filter(|x| x.0 == why && x.1 == what)
                .map(|x| x.2.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(has("changed", "brief").len(), 1, "{l:?}");
        assert!(has("changed", "item")[0].ends_with("A keep"));
        assert!(has("gone", "item")[0].ends_with("B lose"));
        assert!(has("added", "item")[0].ends_with("C new"));
        assert_eq!(has("changed", "file"), ["a.md"]);
        assert_eq!(has("gone", "file"), ["b.md"]);
        assert_eq!(has("added", "file"), ["c.md"]);
        assert_eq!(l.len(), 7, "{l:?}");
        assert_eq!(v["projects"][0]["lost"], json!([]));

        let pick = json!([{ "id": "p1", "mark": v["projects"][0]["mark"] }]);
        let ask = json!({ "session": v["session"], "back": true, "projects": pick });
        let out = r.restore(ask.clone()).await;
        assert_eq!(out.failed, vec![]);
        assert_eq!(out.projects[0].did, 7);
        assert_eq!(r.reads("p1"), was);
        // The plan was for how it was before.
        let e = start(r.n(), &ask).unwrap_err().to_string();
        assert!(e.contains("changed since"), "{e}");
        assert_eq!(lines(&plan(r.n(), &v).unwrap()), []);

        // The safety backup undoes it.
        let safety = out.safety.unwrap();
        let v = r.open(&safety);
        let ask = json!({ "session": v["session"], "back": true, "projects": [{ "id": "p1" }] });
        assert_eq!(r.restore(ask).await.failed, vec![]);
        assert_eq!(r.reads("p1"), now);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn filling_in_leaves_what_is_there() {
        let r = rig();
        let (id, was, now) = changed(&r).await;
        let v = r.open(&id);
        let fill = json!({ "session": v["session"], "projects": [{ "id": "p1" }] });
        let out = r.restore(fill.clone()).await;
        assert_eq!((out.failed, out.safety), (vec![], None));
        assert_eq!(out.projects[0].did, 2);
        let got = r.reads("p1");
        assert_eq!(got["charter"], now["charter"]);
        assert_eq!(got["items"].as_array().unwrap().len(), 3);
        assert_eq!(got["files"].as_array().unwrap().len(), 3);
        assert_eq!(got["files"][0], now["files"][0]);
        assert_eq!(got["files"][1], was["files"][1]);

        // Deleted outright, it comes back as the backup has it.
        let gone = json!({ "id": "p1", "name": "Alpha", "deleted": true });
        crate::boards::patch_and_notify(r.n(), &gone).unwrap();
        let v = plan(r.n(), &v).unwrap();
        assert_eq!(v["projects"][0]["state"], "deleted");
        assert_eq!(r.restore(fill).await.failed, vec![]);
        assert_eq!(r.reads("p1")["deleted"], false);
        assert_eq!(r.reads("p1")["charter"], "First");

        // And a copy goes beside it.
        let copy = json!([{ "id": "p1", "copy": true }]);
        let ask = json!({ "session": v["session"], "projects": copy });
        let out = r.restore(ask).await;
        assert_eq!(out.failed, vec![]);
        let c = &out.projects[0];
        assert!(c.id != "p1" && c.name.starts_with("Alpha (from "));
        let got = r.reads(&c.id);
        for k in ["charter", "items", "files"] {
            assert_eq!(got[k], was[k], "{k}");
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn an_agent_comes_back_stopped_with_what_it_had() {
        let r = rig();
        let n = r.n();
        let s = &n.store;
        let sid = "0f0e0d0c-aaaa-4bbb-8ccc-1234567890ab";
        let repo = r._t.path().join("web");
        let add = |name: &str| {
            let h = aspen_core::Harness::Claude;
            s.register_agent(name, &repo, "web", sid, None, None, h)
                .unwrap()
        };
        add("ana@web");
        add("bo@web");
        s.set_agent_live("ana@web", true).unwrap();
        s.add_bookmark("ana@web", sid, None, Some("Here"), "mark")
            .unwrap();
        let t = Template {
            id: "t1".into(),
            name: "Reviewer".into(),
            spec: json!({}),
            updated_at: s.hlc_now(),
            deleted: false,
        };
        s.upsert_template(&t).unwrap();
        let id = r.save();
        s.delete_agent_row("ana@web").unwrap();
        let del = Template {
            updated_at: s.hlc_now(),
            deleted: true,
            ..t
        };
        s.upsert_template(&del).unwrap();
        let v = r.open(&id);
        assert_eq!(v["agents"].as_array().unwrap().len(), 1);
        assert_eq!(v["agents"][0]["name"], "ana@web");
        assert_eq!(v["templates"], json!(["Reviewer"]));
        // One that's here isn't replaced.
        let ask = json!({
            "session": v["session"], "agents": ["ana@web", "bo@web"], "shared": true,
        });
        let out = r.restore(ask).await;
        assert_eq!(out.failed, vec![]);
        assert_eq!((out.agents, out.shared), (vec!["ana@web".to_owned()], 1));
        let a = s.agents().unwrap();
        let a = a.iter().find(|a| a.name == "ana@web").unwrap();
        assert_eq!(a.session_id.as_deref(), Some(sid));
        assert!(!s.agents_marked_live().unwrap().contains(&a.name));
        assert!(!s.bookmarks("ana@web").unwrap().is_empty());
        assert_eq!(s.templates(false).unwrap().len(), 1);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_backup_opens_only_with_its_key_and_only_from_its_folder() {
        let r = rig();
        let id = r.save();
        let no = |b: Value| open(r.n(), &b).unwrap_err().to_string();
        no(json!({ "id": id, "key": RecoveryKey::create().text() }));
        no(json!({ "id": id, "key": "nonsense" }));
        no(json!({ "id": "../x", "key": r.key }));
        no(json!({ "id": id, "key": r.key, "part": "../to" }));
        assert!(start(r.n(), &json!({ "session": "x" })).is_err());
        let v = r.open(&id);
        close(r.n());
        assert!(plan(r.n(), &v).is_err(), "closed");
        let left = crate::migrate::staging_root(r.n().data_dir.as_deref().unwrap());
        assert_eq!(std::fs::read_dir(left).unwrap().count(), 0);
    }
}
