//! What the machine under a node is doing: CPU, load, memory and the
//! busiest programs, sampled every few seconds (docs/SERVICING.md
//! §8b). The latest sample rides the roster every peer already gets, so
//! a node that answers slowly can be seen to be busy (a compile, a test
//! run) from any console on the mesh, without going to the machine.
//!
//! Cost: one CPU, memory and process-table read per sample, off the
//! runtime workers; a sample is about 300 bytes on the wire. Nothing is
//! started (no child processes) on any platform.

use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;

/// Seconds between samples (the roster's own cadence).
pub const SAMPLE_SECS: u64 = 10;
/// Samples kept per node: 15 minutes.
pub const HISTORY: usize = 90;
/// Programs named in a sample, busiest first.
const TOP: usize = 3;

/// A program (all processes of one name) in a sample.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct TopProgram {
    pub name: String,
    /// Processes of this name.
    pub count: u32,
    /// Share of the whole machine, 0–100 (not of one core).
    pub cpu: f64,
    /// Resident memory, bytes.
    pub mem: u64,
}

/// A disk that holds something the node uses: its home, its data, or a
/// repo its agents work in (2026-12-19). Disks the node does not use are
/// left out, so a machine with many mounts shows the few that matter.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct DiskUse {
    /// Where it is mounted (`/`, `C:\\`).
    pub mount: String,
    /// Bytes free for this user.
    pub free: u64,
    pub total: u64,
    /// What it holds, for its tooltip: `home`, `aspen data`, repo handles.
    #[serde(default)]
    pub holds: Vec<String>,
}

/// The node's database and the room beside it: a backup makes a second copy
/// there (w-fb35).
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Database {
    /// Bytes, with the part that isn't merged into the file yet.
    pub size: u64,
    /// Bytes free on its disk.
    pub free: u64,
    /// Too little for a copy, or soon.
    pub tight: bool,
}

/// The database in `dir`, by the disk it's on.
fn database_in(dir: &std::path::Path) -> Option<Database> {
    let len = |f: &str| std::fs::metadata(dir.join(f)).map(|m| m.len());
    let size = len("bus.db").ok()? + len("bus.db-wal").unwrap_or(0);
    let free = free_at(dir)?;
    Some(Database {
        size,
        free,
        tight: is_tight(size, free),
    })
}

/// Bytes free for us on the disk that holds `dir`. The folder itself is asked:
/// sysinfo leaves out a container's tmpfs and a network share, and the match
/// by mount then answers with another disk's room.
#[cfg(unix)]
fn free_at(dir: &std::path::Path) -> Option<u64> {
    use std::os::unix::ffi::OsStrExt;
    let c = std::ffi::CString::new(dir.as_os_str().as_bytes()).ok()?;
    let mut s = std::mem::MaybeUninit::<libc::statvfs>::zeroed();
    // SAFETY: `c` ends in NUL, and `s` is read only after the call filled it.
    let s = unsafe {
        if libc::statvfs(c.as_ptr(), s.as_mut_ptr()) != 0 {
            return None;
        }
        s.assume_init()
    };
    #[allow(clippy::unnecessary_cast)] // narrower on macOS
    let free = (s.f_bavail as u64).saturating_mul(s.f_frsize as u64);
    Some(free)
}

#[cfg(not(unix))]
fn free_at(dir: &std::path::Path) -> Option<u64> {
    let d = disks_for(&[(String::new(), dir.to_owned())]).pop()?;
    Some(d.free)
}

/// A copy and a quarter more: the database grows between two looks.
fn is_tight(size: u64, free: u64) -> bool {
    free < size + size / 4
}

/// One reading of the machine.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct HostSample {
    /// Epoch seconds, by the sampling node's clock.
    pub at: f64,
    /// Whole-machine CPU use, 0–100.
    pub cpu: f64,
    /// Logical cores.
    pub cores: u32,
    /// 1, 5 and 15 minute load averages; none on Windows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub load: Option<[f64; 3]>,
    pub mem_used: u64,
    pub mem_total: u64,
    #[serde(default)]
    pub swap_used: u64,
    #[serde(default)]
    pub swap_total: u64,
    /// Seconds since the machine booted.
    #[serde(default)]
    pub uptime: u64,
    #[serde(default)]
    pub top: Vec<TopProgram>,
    /// The disks the node uses, by mount point. Read every DISK_EVERY
    /// samples; empty from a node before v0.65.0.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub disks: Vec<DiskUse>,
    /// `bus.db`, read with the disks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub database: Option<Database>,
    /// The node can't write to its data folder (datadir.rs).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trouble: Option<crate::datadir::Trouble>,
}

/// Disks are read every this many samples (a minute).
pub const DISK_EVERY: u64 = 6;

/// The disks that hold the given paths, each once, with what it holds.
/// A path's disk is the mount whose mount point is the longest prefix of
/// the path, after resolving links.
pub fn disks_for(paths: &[(String, std::path::PathBuf)]) -> Vec<DiskUse> {
    use sysinfo::{DiskRefreshKind, Disks};
    let Ok(disks) =
        Disks::new_with_refreshed_list_specifics(DiskRefreshKind::nothing().with_storage())
    else {
        return Vec::new();
    };
    let mounts: Vec<(std::path::PathBuf, u64, u64)> = disks
        .iter()
        .map(|d| {
            (
                d.mount_point().to_path_buf(),
                d.available_space(),
                d.total_space(),
            )
        })
        .collect();
    let mut out = pick_disks(&mounts, paths);
    // On macOS sysinfo counts what the system could clear, too. The room now
    // is what `df` says, and what the database's row says.
    if cfg!(target_os = "macos") {
        for d in &mut out {
            d.free = free_at(std::path::Path::new(&d.mount)).unwrap_or(d.free);
        }
    }
    out
}

/// The pure half of `disks_for`: match each path to its mount.
pub fn pick_disks(
    mounts: &[(std::path::PathBuf, u64, u64)],
    paths: &[(String, std::path::PathBuf)],
) -> Vec<DiskUse> {
    let mut out: Vec<DiskUse> = Vec::new();
    for (label, p) in paths {
        let p = dunce::canonicalize(p).unwrap_or_else(|_| p.clone());
        let best = mounts
            .iter()
            .filter(|(m, _, total)| *total > 0 && p.starts_with(m))
            .max_by_key(|(m, _, _)| m.as_os_str().len());
        let Some((m, free, total)) = best else {
            continue;
        };
        let mount = m.to_string_lossy().into_owned();
        match out.iter_mut().find(|d| d.mount == mount) {
            Some(d) => {
                if !d.holds.contains(label) {
                    d.holds.push(label.clone());
                }
            }
            None => out.push(DiskUse {
                mount,
                free: *free,
                total: *total,
                holds: vec![label.clone()],
            }),
        }
    }
    out.sort_by(|a, b| a.mount.cmp(&b.mount));
    out
}

/// This node's sampler and the samples it and its peers have sent.
#[derive(Default)]
pub struct HostStats {
    sys: Mutex<Option<sysinfo::System>>,
    /// By node name; this node's own under its own name.
    history: Mutex<HashMap<String, VecDeque<HostSample>>>,
    /// What is wrong with this node's data folder now.
    trouble: Mutex<Option<crate::datadir::Trouble>>,
}

impl HostStats {
    /// Read the machine now. The first call only primes the CPU counters
    /// (CPU use is a difference between two reads) and returns None.
    pub fn sample(&self) -> Option<HostSample> {
        use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System};
        let mut guard = self.sys.lock().unwrap();
        let first = guard.is_none();
        if first {
            *guard = System::new().ok();
        }
        let sys = guard.as_mut()?;
        sys.refresh_cpu_usage();
        sys.refresh_memory();
        sys.refresh_processes_specifics(
            ProcessesToUpdate::All,
            true,
            // Threads (Linux tasks) are not programs: leave them out.
            ProcessRefreshKind::nothing()
                .with_cpu()
                .with_memory()
                .without_tasks(),
        );
        if first {
            return None;
        }
        let cores = sys.cpus().len().max(1) as u32;
        let procs = sys.processes().values().map(|p| {
            (
                p.name().to_string_lossy().into_owned(),
                p.cpu_usage() as f64,
                p.memory(),
            )
        });
        Some(HostSample {
            at: crate::store::now_epoch(),
            cpu: round1(sys.global_cpu_usage() as f64),
            cores,
            load: if cfg!(windows) {
                None
            } else {
                System::load_average()
                    .ok()
                    .map(|l| [round2(l.one), round2(l.five), round2(l.fifteen)])
            },
            mem_used: sys.used_memory(),
            mem_total: sys.total_memory(),
            swap_used: sys.used_swap(),
            swap_total: sys.total_swap(),
            uptime: System::uptime().unwrap_or(0),
            top: top_programs(procs, cores),
            disks: Vec::new(),
            database: None,
            trouble: self.trouble(),
        })
    }

    pub fn trouble(&self) -> Option<crate::datadir::Trouble> {
        self.trouble.lock().unwrap().clone()
    }

    pub fn set_trouble(&self, t: Option<crate::datadir::Trouble>) {
        *self.trouble.lock().unwrap() = t;
    }

    /// Every node's newest sample.
    pub fn newest(&self) -> Vec<(String, HostSample)> {
        let h = self.history.lock().unwrap();
        h.iter()
            .filter_map(|(k, q)| Some((k.clone(), q.back()?.clone())))
            .collect()
    }

    /// This process's resident memory, as of the last sample.
    pub fn own_memory(&self) -> Option<u64> {
        let me = sysinfo::Pid::from_u32(std::process::id());
        let guard = self.sys.lock().unwrap();
        guard.as_ref()?.process(me).map(|p| p.memory())
    }

    /// Keep a sample under a node's name (dropping a repeat and the
    /// oldest past the window).
    pub fn record(&self, node: &str, s: HostSample) {
        let mut h = self.history.lock().unwrap();
        let q = h.entry(node.to_owned()).or_default();
        if q.back().is_some_and(|b| b.at >= s.at) {
            return;
        }
        q.push_back(s);
        while q.len() > HISTORY {
            q.pop_front();
        }
    }

    /// The newest sample held for a node.
    pub fn latest(&self, node: &str) -> Option<HostSample> {
        self.history
            .lock()
            .unwrap()
            .get(node)
            .and_then(|q| q.back().cloned())
    }

    /// Every node's samples, oldest first.
    pub fn all(&self) -> HashMap<String, Vec<HostSample>> {
        self.history
            .lock()
            .unwrap()
            .iter()
            .map(|(k, q)| (k.clone(), q.iter().cloned().collect()))
            .collect()
    }
}

/// Fold processes into programs by name, busiest first. A process's CPU is
/// a share of one core; a program's is of the whole machine.
pub fn top_programs(
    procs: impl Iterator<Item = (String, f64, u64)>,
    cores: u32,
) -> Vec<TopProgram> {
    let mut by: HashMap<String, TopProgram> = HashMap::new();
    for (name, cpu, mem) in procs {
        let e = by.entry(name.clone()).or_insert_with(|| TopProgram {
            name,
            ..Default::default()
        });
        e.count += 1;
        e.cpu += cpu;
        e.mem += mem;
    }
    let mut v: Vec<TopProgram> = by
        .into_values()
        .map(|mut p| {
            p.cpu = round1(p.cpu / cores.max(1) as f64);
            p
        })
        .filter(|p| p.cpu >= 1.0)
        .collect();
    v.sort_by(|a, b| b.cpu.total_cmp(&a.cpu).then_with(|| a.name.cmp(&b.name)));
    v.truncate(TOP);
    v
}

fn round1(x: f64) -> f64 {
    (x * 10.0).round() / 10.0
}
fn round2(x: f64) -> f64 {
    (x * 100.0).round() / 100.0
}

/// Sample this machine every SAMPLE_SECS, off the runtime workers, and
/// keep the samples under this node's name. The roster sends the latest.
pub fn spawn_sampler(inner: std::sync::Arc<crate::node::NodeInner>) {
    tokio::spawn(async move {
        let mut n: u64 = 0;
        let mut disks: Vec<DiskUse> = Vec::new();
        let mut database = None;
        loop {
            let i2 = inner.clone();
            let read_disks = n.is_multiple_of(DISK_EVERY);
            n += 1;
            let got = tokio::task::spawn_blocking(move || {
                let s = i2.host.sample();
                let d = read_disks.then(|| {
                    let db = i2.data_dir.as_deref().map(crate::store::db_dir);
                    let db = db.and_then(|d| database_in(&d));
                    (disks_for(&disk_paths(&i2)), db)
                });
                (s, d)
            })
            .await
            .ok();
            if let Some((s, d)) = got {
                if let Some(d) = d {
                    (disks, database) = d;
                }
                if let Some(mut s) = s {
                    s.disks = disks.clone();
                    s.database = database.clone();
                    inner.host.record(&inner.node_name(), s);
                }
            }
            tokio::time::sleep(std::time::Duration::from_secs(SAMPLE_SECS)).await;
        }
    });
}

/// The places the node uses: its home, its data folder, its repos.
fn disk_paths(inner: &crate::node::NodeInner) -> Vec<(String, std::path::PathBuf)> {
    let mut v = Vec::new();
    if let Some(h) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")) {
        v.push(("home".to_owned(), std::path::PathBuf::from(h)));
    }
    if let Some(d) = &inner.data_dir {
        v.push(("aspen data".to_owned(), d.clone()));
    }
    for r in inner.store.repos().unwrap_or_default() {
        v.push((r.handle, r.path));
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn programs_fold_by_name_as_a_share_of_the_machine() {
        let procs = vec![
            ("rustc".to_owned(), 100.0, 10),
            ("rustc".to_owned(), 100.0, 20),
            ("rustc".to_owned(), 80.0, 30),
            ("node".to_owned(), 40.0, 5),
            ("idle".to_owned(), 0.5, 1),
            ("claude".to_owned(), 20.0, 7),
            ("bash".to_owned(), 8.0, 1),
        ];
        let top = top_programs(procs.into_iter(), 4);
        let names: Vec<_> = top
            .iter()
            .map(|p| (p.name.as_str(), p.count, p.cpu))
            .collect();
        assert_eq!(
            names,
            vec![("rustc", 3, 70.0), ("node", 1, 10.0), ("claude", 1, 5.0)]
        );
        assert_eq!(top[0].mem, 60);
    }

    #[test]
    fn history_keeps_the_window_and_drops_repeats() {
        let h = HostStats::default();
        for i in 0..(HISTORY + 5) {
            h.record(
                "a",
                HostSample {
                    at: i as f64,
                    ..Default::default()
                },
            );
        }
        h.record(
            "a",
            HostSample {
                at: 3.0,
                ..Default::default()
            },
        );
        let all = h.all();
        assert_eq!(all["a"].len(), HISTORY);
        assert_eq!(all["a"][0].at, 5.0);
        assert_eq!(h.latest("a").unwrap().at, (HISTORY + 4) as f64);
    }

    #[test]
    fn a_sample_reads_the_machine_after_priming() {
        let h = HostStats::default();
        assert!(h.sample().is_none());
        let s = h.sample().expect("second read");
        assert!(s.cores >= 1 && s.mem_total > 0);
    }

    #[test]
    fn a_database_says_when_a_copy_wont_fit() {
        let t = tempfile::tempdir().unwrap();
        assert_eq!(database_in(t.path()), None);
        std::fs::write(t.path().join("bus.db"), [0; 3000]).unwrap();
        std::fs::write(t.path().join("bus.db-wal"), [0; 1000]).unwrap();
        if let Some(d) = database_in(t.path()) {
            assert_eq!((d.size, d.tight), (4000, false));
        }
        assert!(is_tight(4000, 4999) && !is_tight(4000, 5000));
    }

    #[test]
    fn paths_fold_onto_their_longest_mount() {
        use std::path::PathBuf;
        let mounts = vec![
            (PathBuf::from("/"), 10, 100),
            (PathBuf::from("/data"), 5, 50),
            (PathBuf::from("/proc"), 0, 0),
        ];
        let paths = vec![
            ("home".to_owned(), PathBuf::from("/nonexistent-home/x")),
            ("hub".to_owned(), PathBuf::from("/data/nonexistent/hub")),
            ("facet".to_owned(), PathBuf::from("/data/nonexistent/facet")),
            ("hub".to_owned(), PathBuf::from("/data/nonexistent/hub")),
        ];
        let d = pick_disks(&mounts, &paths);
        assert_eq!(d.len(), 2);
        assert_eq!(d[0].mount, "/");
        assert_eq!(d[0].holds, ["home"]);
        assert_eq!(d[1].mount, "/data");
        assert_eq!(d[1].holds, ["hub", "facet"]);
        assert_eq!((d[1].free, d[1].total), (5, 50));
    }

    #[test]
    fn this_machines_home_is_on_a_disk() {
        let home = std::env::temp_dir();
        let d = disks_for(&[("tmp".to_owned(), home)]);
        assert_eq!(d.len(), 1, "{d:?}");
        assert!(d[0].total > 0);
    }

    #[test]
    fn an_older_peers_sample_without_new_fields_parses() {
        let s: HostSample = serde_json::from_value(serde_json::json!({
            "at": 1.0, "cpu": 50.0, "cores": 8, "mem_used": 1, "mem_total": 2
        }))
        .unwrap();
        assert!(s.load.is_none() && s.top.is_empty());
    }
}
