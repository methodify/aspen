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
}

/// This node's sampler and the samples it and its peers have sent.
#[derive(Default)]
pub struct HostStats {
    sys: Mutex<Option<sysinfo::System>>,
    /// By node name; this node's own under its own name.
    history: Mutex<HashMap<String, VecDeque<HostSample>>>,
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
        })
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
        loop {
            let i2 = inner.clone();
            let got = tokio::task::spawn_blocking(move || i2.host.sample())
                .await
                .ok()
                .flatten();
            if let Some(s) = got {
                inner.host.record(&inner.node_name(), s);
            }
            tokio::time::sleep(std::time::Duration::from_secs(SAMPLE_SECS)).await;
        }
    });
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
    fn an_older_peers_sample_without_new_fields_parses() {
        let s: HostSample = serde_json::from_value(serde_json::json!({
            "at": 1.0, "cpu": 50.0, "cores": 8, "mem_used": 1, "mem_total": 2
        }))
        .unwrap();
        assert!(s.load.is_none() && s.top.is_empty());
    }
}
