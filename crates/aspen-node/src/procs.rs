//! The process tree under a session (PROPOSALS-MCP.md §6.4): what a
//! harness's background tasks and a plugin's hook-launched monitors look
//! like from the outside — a child of the session's process with a
//! command line. Linux/WSL read `/proc`; Windows asks CIM. Used to list
//! them and to stop one; inference, not a contract, and labelled so.

use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
pub struct Proc {
    pub pid: u32,
    pub parent: u32,
    pub cmdline: String,
    /// Seconds since the process started, when the platform says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub age_secs: Option<u64>,
}

/// This machine's processes, read once, when first asked for: one listing
/// can take seconds on Windows.
#[derive(Default)]
pub struct Listing(std::cell::OnceCell<Vec<Proc>>);

impl Listing {
    /// Every descendant of `root`, or `None` when the processes can't be
    /// read or `root` isn't among them: nothing is known then.
    pub fn descendants(&self, root: u32) -> Option<Vec<Proc>> {
        let all = self.0.get_or_init(list_all);
        all.iter().any(|p| p.pid == root).then(|| under(all, root))
    }
}

/// Every descendant of `root`, breadth-first.
pub fn descendants(root: u32) -> Vec<Proc> {
    under(&list_all(), root)
}

fn under(all: &[Proc], root: u32) -> Vec<Proc> {
    let mut out = Vec::new();
    let mut frontier = vec![root];
    let mut seen = std::collections::HashSet::new();
    while let Some(p) = frontier.pop() {
        for c in all.iter().filter(|c| c.parent == p) {
            if seen.insert(c.pid) {
                out.push(c.clone());
                frontier.push(c.pid);
            }
        }
    }
    out
}

#[cfg(target_os = "linux")]
fn list_all() -> Vec<Proc> {
    let mut out = Vec::new();
    let Ok(rd) = std::fs::read_dir("/proc") else {
        return out;
    };
    let uptime = std::fs::read_to_string("/proc/uptime")
        .ok()
        .and_then(|s| s.split_whitespace().next()?.parse::<f64>().ok());
    let hz = 100.0;
    for e in rd.flatten() {
        let Ok(pid) = e.file_name().to_string_lossy().parse::<u32>() else {
            continue;
        };
        let Ok(stat) = std::fs::read_to_string(e.path().join("stat")) else {
            continue;
        };
        // "pid (comm) state ppid ..." — comm may contain spaces/parens.
        let Some(close) = stat.rfind(')') else {
            continue;
        };
        let rest: Vec<&str> = stat[close + 1..].split_whitespace().collect();
        let Some(parent) = rest.get(1).and_then(|p| p.parse::<u32>().ok()) else {
            continue;
        };
        let start_ticks = rest.get(19).and_then(|s| s.parse::<f64>().ok());
        let cmdline = std::fs::read(e.path().join("cmdline"))
            .map(|b| {
                b.split(|c| *c == 0)
                    .filter(|p| !p.is_empty())
                    .map(|p| String::from_utf8_lossy(p).into_owned())
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .unwrap_or_default();
        if cmdline.is_empty() {
            continue; // kernel threads
        }
        let age_secs = match (uptime, start_ticks) {
            (Some(u), Some(st)) => Some((u - st / hz).max(0.0) as u64),
            _ => None,
        };
        out.push(Proc {
            pid,
            parent,
            cmdline,
            age_secs,
        });
    }
    out
}

#[cfg(windows)]
fn list_all() -> Vec<Proc> {
    let script = "Get-CimInstance Win32_Process | ForEach-Object { $age = if ($_.CreationDate) { [int]((Get-Date) - $_.CreationDate).TotalSeconds } else { -1 }; \"$($_.ProcessId)|$($_.ParentProcessId)|$age|$($_.CommandLine)\" }";
    let Ok(out) = aspen_core::quiet_command("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command", script])
        .output()
    else {
        return Vec::new();
    };
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| {
            let mut it = l.splitn(4, '|');
            let pid = it.next()?.trim().parse().ok()?;
            let parent = it.next()?.trim().parse().ok()?;
            let age: i64 = it.next()?.trim().parse().ok()?;
            let cmdline = it.next().unwrap_or("").trim().to_owned();
            if cmdline.is_empty() {
                return None;
            }
            Some(Proc {
                pid,
                parent,
                cmdline,
                age_secs: (age >= 0).then_some(age as u64),
            })
        })
        .collect()
}

#[cfg(not(any(target_os = "linux", windows)))]
fn list_all() -> Vec<Proc> {
    let Ok(out) = std::process::Command::new("ps") // quiet: not windows
        .args(["-axo", "pid=,ppid=,etime=,args="])
        .output()
    else {
        return Vec::new();
    };
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| {
            let mut it = l.split_whitespace();
            let pid = it.next()?.parse().ok()?;
            let parent = it.next()?.parse().ok()?;
            let age = secs_of(it.next()?);
            let cmdline = it.collect::<Vec<_>>().join(" ");
            Some(Proc {
                pid,
                parent,
                cmdline,
                age_secs: age,
            })
        })
        .collect()
}

/// `ps`'s elapsed time, `[[dd-]hh:]mm:ss`, in seconds (macOS has no
/// `etimes`).
#[cfg(any(test, not(any(target_os = "linux", windows))))]
fn secs_of(etime: &str) -> Option<u64> {
    let (days, clock) = match etime.split_once('-') {
        Some((d, c)) => (d.parse::<u64>().ok()?, c),
        None => (0, etime),
    };
    let mut secs = 0;
    for part in clock.split(':') {
        secs = secs * 60 + part.parse::<u64>().ok()?;
    }
    Some(days * 86400 + secs)
}

/// Mark the shell commands of a ledger whose process is gone as ended. The
/// runtime reports a command's end at its next turn, and sometimes never
///. `procs` is `None` when the
/// processes can't be read: what the ledger says stands.
pub fn end_gone_commands(acts: &mut [serde_json::Value], procs: Option<&[Proc]>) {
    let Some(procs) = procs else { return };
    for a in acts.iter_mut() {
        if a["kind"] != "task" || a["status"] != "running" {
            continue;
        }
        let Some(cmd) = a["detail"]["command"].as_str() else {
            continue;
        };
        if !procs.iter().any(|p| matches_script(&p.cmdline, cmd)) {
            a["status"] = serde_json::json!("ended");
            a["detail"]["note"] =
                serde_json::json!("its process is gone; the runtime hasn't reported the end");
        }
    }
}

/// Terminate a process (and, on Unix, its own children): SIGTERM, then
/// SIGKILL after a grace period; Windows `taskkill /T /F`.
pub fn terminate(pid: u32) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        let alive = |p: u32| std::path::Path::new(&format!("/proc/{p}")).exists();
        for c in descendants(pid) {
            let _ = std::process::Command::new("kill") // quiet: unix only
                .args(["-TERM", &c.pid.to_string()])
                .status();
        }
        // The parent (a shell wrapper) often exits on its own once its
        // child is gone; a missing process is the outcome we wanted.
        let _ = std::process::Command::new("kill") // quiet: unix only
            .args(["-TERM", &pid.to_string()])
            .status();
        std::thread::sleep(std::time::Duration::from_millis(1500));
        if alive(pid) {
            let _ = std::process::Command::new("kill") // quiet: unix only
                .args(["-KILL", &pid.to_string()])
                .status();
            std::thread::sleep(std::time::Duration::from_millis(300));
        }
        if alive(pid) {
            return Err(std::io::Error::other(format!(
                "process {pid} is still running after SIGKILL"
            )));
        }
        Ok(())
    }
    #[cfg(windows)]
    {
        let st = aspen_core::quiet_command("taskkill")
            .args(["/PID", &pid.to_string(), "/T", "/F"])
            .status()?;
        if st.success() {
            Ok(())
        } else {
            Err(std::io::Error::other(format!("taskkill {pid} failed")))
        }
    }
    #[cfg(not(any(unix, windows)))]
    {
        Err(std::io::Error::other("not supported on this platform"))
    }
}

/// A loose match between a ledger row's script and a process's command
/// line: the script whole, or its first 60 characters. The ledger keeps a
/// script on one line, and a shell wrapper (`bash -c '…'`) quotes it, so
/// both are compared without line breaks, quotes, or escapes.
pub fn matches_script(cmdline: &str, script: &str) -> bool {
    let plain = |s: &str| {
        s.replace(['\'', '"', '\\'], "")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
    };
    let (cmdline, s) = (plain(cmdline), plain(script));
    if s.is_empty() {
        return false;
    }
    if cmdline.contains(&s) {
        return true;
    }
    // The first 60 chars, if distinctive.
    let head: String = s.chars().take(60).collect();
    head.len() >= 12 && cmdline.contains(head.trim())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_command_runs_only_while_its_process_does() {
        let row = |kind: &str, cmd: &str| serde_json::json!({ "kind": kind, "status": "running", "detail": { "command": cmd } });
        let ledger = || {
            vec![
                row("task", "sleep 170 && echo done"),
                row("task", "gh run watch 5114"),
                row("workflow", ""),
            ]
        };
        let status = |v: &[serde_json::Value]| -> Vec<String> {
            v.iter()
                .map(|a| a["status"].as_str().unwrap().to_owned())
                .collect()
        };
        let procs = [Proc {
            pid: 2,
            parent: 1,
            cmdline: "/bin/bash -c eval 'sleep 170 && echo done'".into(),
            age_secs: None,
        }];
        let mut a = ledger();
        end_gone_commands(&mut a, Some(&procs));
        assert_eq!(status(&a), ["running", "ended", "running"]);
        // The processes can't be read: nothing is called ended.
        let mut a = ledger();
        end_gone_commands(&mut a, None);
        assert_eq!(status(&a), ["running", "running", "running"]);
        assert!(Listing::default().descendants(u32::MAX).is_none());
        assert!(Listing::default().descendants(std::process::id()).is_some());
    }

    #[test]
    fn elapsed_times_read_in_every_length() {
        assert_eq!(secs_of("05:09"), Some(309));
        assert_eq!(secs_of("02:00:01"), Some(7201));
        assert_eq!(secs_of("3-01:00:00"), Some(3 * 86400 + 3600));
        assert_eq!(secs_of("bash"), None);
    }

    #[test]
    fn a_script_of_several_lines_matches_its_process() {
        let run = "/bin/bash -c eval 'cd /tmp\necho '\\''long job'\\''\nsleep 170' < /dev/null";
        assert!(matches_script(run, "cd /tmp echo 'long job' sleep 170"));
        assert!(!matches_script(run, "cd /tmp echo 'other' sleep 170"));
        assert!(!matches_script(run, ""));
    }
}
