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
    /// When it started (epoch seconds), to a few seconds.
    #[serde(skip)]
    pub started: Option<f64>,
    /// The id of the Claude command it runs for, from the file its output
    /// goes to (`…/tasks/<id>.output`). Linux only.
    #[serde(skip)]
    pub command_id: Option<String>,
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

fn list_all() -> Vec<Proc> {
    // The ages are counted from when each platform reads its clock, which is
    // near the end of a slow listing.
    let mut v = read_all();
    let now = crate::store::now_epoch();
    for p in v.iter_mut() {
        p.started = p.age_secs.map(|a| now - a as f64);
    }
    v
}

/// `b1x2y3` from `/tmp/…/tasks/b1x2y3.output`, where Claude sends a
/// command's output.
#[cfg(any(test, target_os = "linux"))]
fn command_id_of(output: &str) -> Option<String> {
    let file = output.trim_end_matches(" (deleted)");
    let (dir, name) = file.rsplit_once('/')?;
    let id = name.strip_suffix(".output")?;
    (dir.ends_with("/tasks") && !id.is_empty()).then(|| id.to_owned())
}

#[cfg(target_os = "linux")]
fn read_all() -> Vec<Proc> {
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
        let command_id = std::fs::read_link(e.path().join("fd/1"))
            .ok()
            .and_then(|f| command_id_of(&f.to_string_lossy()));
        out.push(Proc {
            pid,
            parent,
            cmdline,
            age_secs,
            started: None,
            command_id,
        });
    }
    out
}

#[cfg(windows)]
fn read_all() -> Vec<Proc> {
    // One line for each process: a command line can have line breaks of its
    // own. UTF-8, or other characters than English ones come out changed.
    let script = "[Console]::OutputEncoding = [Text.Encoding]::UTF8; Get-CimInstance Win32_Process | ForEach-Object { $age = if ($_.CreationDate) { [int]((Get-Date) - $_.CreationDate).TotalSeconds } else { -1 }; \"$($_.ProcessId)|$($_.ParentProcessId)|$age|$($_.CommandLine -replace '[\\r\\n]+', ' ')\" }";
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
                started: None,
                command_id: None,
            })
        })
        .collect()
}

#[cfg(not(any(target_os = "linux", windows)))]
fn read_all() -> Vec<Proc> {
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
                started: None,
                command_id: None,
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
/// runtime reports a command's end at its next turn, and sometimes never.
/// `procs` is `None` when the processes can't be read: what the ledger says
/// stands.
pub fn end_gone_commands(acts: &mut [serde_json::Value], procs: Option<&[Proc]>) {
    let Some(procs) = procs else { return };
    for a in acts.iter_mut() {
        if a["kind"] != "task" || a["status"] != "running" || !a["detail"]["command"].is_string() {
            continue;
        }
        if !procs.iter().any(|p| runs(p, a).is_some()) {
            a["status"] = serde_json::json!("ended");
            a["detail"]["note"] =
                serde_json::json!("its process is gone; the runtime hasn't reported the end");
        }
    }
}

/// What marks a Claude shell that doesn't show its command: it gets the
/// command from a variable, or through its input.
const HIDES_COMMAND: [&str; 3] = [
    "__CLAUDE_CC_COMMAND_TEXT",
    "__CLAUDE_MARK_PATH",
    // PowerShell, and the cmd.exe that Claude starts it with.
    "CLAUDE_CODE_SHELL_LAUNCHER_SCRIPT",
];

fn hides_command(cmdline: &str) -> bool {
    HIDES_COMMAND.iter().any(|m| cmdline.contains(m))
}

/// Whether Claude started this shell for a command, whether or not the
/// command shows. Its other shells read a snapshot of the person's shell.
pub fn is_command_shell(cmdline: &str) -> bool {
    cmdline.contains("shell-snapshots") || hides_command(cmdline)
}

/// How a process was recognized as the one a ledger's command runs in,
/// the surest first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Known {
    /// Its output goes to the command's own file.
    Output,
    /// The command is on its command line.
    Text,
    /// Its times fit, and it doesn't show its command: another command
    /// can look the same.
    Time,
}

/// Whether the ledger's command `act` runs in process `p`, and how that is
/// known. Commands often start alike (`cd …; S=…;`), and the same command
/// runs again and again, so a like text alone proves little: the process
/// must have started when the command did.
pub fn runs(p: &Proc, act: &serde_json::Value) -> Option<Known> {
    // Clocks are read to a second, and a listing can take a few.
    const NEAR: f64 = 10.0;
    // Claude can record a call some seconds after it started the shell: 6 in
    // a real case on Windows. Nothing but the time tells such a shell.
    const EARLY: f64 = 20.0;
    let early = if hides_command(&p.cmdline) {
        EARLY
    } else {
        NEAR
    };
    let text = |v: &serde_json::Value| v.as_str().unwrap_or("").to_owned();
    let (id, call) = (text(&act["id"]), text(&act["tool_use_id"]));
    if let Some(c) = &p.command_id {
        if *c == id {
            return Some(Known::Output);
        }
        // Until the launch is reported, a row has the call's id.
        if act["kind"] == "task" && id != call {
            return None;
        }
    }
    let epoch = |v: &serde_json::Value| v.as_str().and_then(aspen_core::time::parse_iso);
    let asked = epoch(&act["started_at"]);
    let launched = epoch(&act["detail"]["launched_at"]);
    if matches!((p.started, asked), (Some(s), Some(a)) if s < a - early)
        || matches!((p.started, launched), (Some(s), Some(l)) if s > l + NEAR)
    {
        return None;
    }
    let on_time = p.started.is_some() && asked.is_some() && launched.is_some();
    let script = act["detail"]["command"].as_str().unwrap_or("");
    if shows_script(&p.cmdline, script, on_time) {
        return Some(Known::Text);
    }
    (on_time && act["kind"] == "task" && hides_command(&p.cmdline)).then_some(Known::Time)
}

/// The process to stop for the ledger's command `act`: the surest match,
/// and the outermost of those. An error, never a guess, when only the times
/// fit and it could be another command's: one of several that match, or,
/// while the agent is `busy`, the one it runs now.
pub fn process_of<'a>(
    procs: &'a [Proc],
    act: &serde_json::Value,
    busy: bool,
) -> Result<&'a Proc, String> {
    let mut found: Vec<(Known, &Proc)> = procs
        .iter()
        .filter_map(|p| Some((runs(p, act)?, p)))
        .collect();
    found.sort_by_key(|(k, _)| *k);
    let Some((known, first)) = found.first().copied() else {
        return Err(
            "no running process under this session matches the script; it may have already ended"
                .into(),
        );
    };
    // Inside the first: the same command's own processes.
    let inside = |p: &Proc| {
        let mut at = Some(p);
        while let Some(q) = at {
            if q.pid == first.pid {
                return true;
            }
            at = procs.iter().find(|x| x.pid == q.parent);
        }
        false
    };
    if known == Known::Time && (busy || found.iter().any(|(_, p)| !inside(p))) {
        return Err(
            "its process can't be told from another command's; try again when the agent is idle, or ask the agent to stop it"
                .into(),
        );
    }
    Ok(first)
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

/// Whether a command line shows a ledger's script. The ledger keeps a
/// script on one line, cut with `…` when it's long; a shell wrapper quotes
/// it, and on Windows Claude can pass it in pieces. So both are compared
/// without spaces, line breaks, quotes, and escapes. `start_is_enough`: the
/// first 60 characters do, for a command line that was cut.
fn shows_script(cmdline: &str, script: &str, start_is_enough: bool) -> bool {
    let plain = |s: &str| -> String {
        s.chars()
            .filter(|c| !c.is_whitespace() && !matches!(c, '\'' | '"' | '\\'))
            .collect()
    };
    let (cmdline, s) = (plain(cmdline), plain(script.trim_end_matches('…')));
    if s.is_empty() {
        return false;
    }
    let head: String = s.chars().take(60).collect();
    cmdline.contains(&s) || (start_is_enough && head.len() >= 12 && cmdline.contains(&head))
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
            started: None,
            command_id: None,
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
    fn a_script_shows_through_quotes_line_breaks_and_pieces() {
        let run = "/bin/bash -c eval 'cd /tmp\necho '\\''long job'\\''\nsleep 170' < /dev/null";
        assert!(shows_script(
            run,
            "cd /tmp echo 'long job' sleep 170",
            false
        ));
        assert!(!shows_script(run, "cd /tmp echo 'other' sleep 170", false));
        assert!(!shows_script(run, "", true));
        // Windows: the script comes in pieces, each with a space around it.
        let pieces =
            r#"bash.exe -c "…" /usr/bin/bash " 'target/release/au " " ra.exe bow > \"$TEMP/x\"' ""#;
        assert!(shows_script(
            pieces,
            "target/release/aura.exe bow > \"$TEMP/x\"",
            false
        ));
        // The ledger's cut of a long script.
        assert!(shows_script(
            "sh -c 'make one two three'",
            "make one tw…",
            false
        ));
    }

    const VARIABLE: &str = r#"/bin/bash -c \eval "\builtin unset -v __CLAUDE_CC_COMMAND_TEXT; ${__CLAUDE_CC_COMMAND_TEXT?}""#;
    const T0: f64 = 1_797_998_280.0; // 2026-12-23T03:58:00Z

    fn proc(pid: u32, parent: u32, cmdline: &str, after: f64, id: Option<&str>) -> Proc {
        Proc {
            pid,
            parent,
            cmdline: cmdline.into(),
            age_secs: None,
            started: Some(T0 + after),
            command_id: id.map(str::to_owned),
        }
    }

    /// A command asked for and launched at `at` (`03:58:00` is `T0`).
    fn command(id: &str, at: &str, script: &str) -> serde_json::Value {
        let at = format!("2026-12-23T{at}Z");
        serde_json::json!({
            "id": id, "tool_use_id": format!("toolu_{id}"), "kind": "task", "status": "running",
            "started_at": at, "detail": { "command": script, "launched_at": at },
        })
    }

    #[test]
    fn commands_that_start_alike_are_told_apart() {
        let start = "S=/tmp/claude-1000/-home-me-src-grove/5c5a5010-b726-42de-81ea-ea26904e74e7/scratchpad;";
        let old = command("b1", "01:00:00", &format!("{start} make one"));
        let new = command("b2", "03:58:00", &format!("{start} make two"));
        let line = format!("/bin/bash -c source shell-snapshots/x && eval '{start} make two'");
        // By the output file (Linux), and by the time and the text.
        for id in [Some("b2"), None] {
            let p = proc(9, 1, &line, 0.5, id);
            assert_eq!(runs(&p, &old), None);
            assert!(runs(&p, &new).is_some());
        }
        // The same command, run again: only the new run.
        let again = command("b0", "01:00:00", &format!("{start} make two"));
        assert_eq!(runs(&proc(9, 1, &line, 0.5, None), &again), None);
    }

    #[test]
    fn a_command_kept_in_a_variable_is_known_by_its_output_or_its_time() {
        assert!(is_command_shell(VARIABLE));
        let a = command("b1", "03:58:00", "target/release/aura.exe bow");
        assert_eq!(
            runs(&proc(9, 1, VARIABLE, 0.0, Some("b1")), &a),
            Some(Known::Output)
        );
        assert_eq!(runs(&proc(9, 1, VARIABLE, 0.0, Some("b7")), &a), None);
        assert_eq!(
            runs(&proc(9, 1, VARIABLE, 2.0, None), &a),
            Some(Known::Time)
        );
        assert_eq!(runs(&proc(9, 1, VARIABLE, 90.0, None), &a), None);
        // Another program that started then isn't the command.
        assert_eq!(runs(&proc(9, 1, "node server.js", 0.0, None), &a), None);
        assert_eq!(
            command_id_of("/tmp/claude-1000/x/tasks/bb540y8zo.output (deleted)").as_deref(),
            Some("bb540y8zo")
        );
        assert_eq!(command_id_of("/tmp/x/bb540y8zo.output"), None);
    }

    #[test]
    fn a_stop_never_guesses_between_two_commands() {
        let a = command("b1", "03:58:00", "make one");
        let one = [
            proc(9, 1, VARIABLE, 0.0, None),
            proc(10, 9, VARIABLE, 0.0, None),
        ];
        assert_eq!(process_of(&one, &a, false).unwrap().pid, 9);
        let two = [
            proc(9, 1, VARIABLE, 0.0, None),
            proc(11, 1, VARIABLE, 1.0, None),
        ];
        assert!(process_of(&two, &a, false).is_err());
        let sure = [
            proc(9, 1, VARIABLE, 0.0, None),
            proc(11, 1, "sh -c 'make one'", 1.0, None),
        ];
        assert_eq!(process_of(&sure, &a, false).unwrap().pid, 11);
        assert!(process_of(&[], &a, false).is_err());
    }

    /// From a real command line on Windows, cut short.
    #[test]
    fn a_command_sent_through_the_input_is_known_by_its_time() {
        let shell = r#"bash.exe -c "(( BASH_VERSINFO[0] )) && \builtin printf . >> \"$__CLAUDE_MARK_PATH\" && IFS= \builtin read""#;
        assert!(is_command_shell(shell));
        let a = command("b1", "03:58:00", "target/release/aura.exe bow");
        let procs = [proc(9, 1, shell, -1.0, None), proc(10, 9, shell, 0.0, None)];
        assert_eq!(runs(&procs[0], &a), Some(Known::Time));
        assert_eq!(process_of(&procs, &a, false).unwrap().pid, 9);
        // The agent runs something now, and it could be that.
        assert!(process_of(&procs, &a, true).is_err());
        let old = command("b0", "03:00:00", "cargo build");
        assert_eq!(runs(&procs[0], &old), None);
    }

    /// The command lines of a real one on Windows (2026-12-26): the shells
    /// started 6 seconds before the call was recorded.
    #[test]
    fn a_powershell_command_is_known_by_its_time() {
        let ps = r#""C:\WINDOWS\System32\WindowsPowerShell\v1.0\powershell.exe"  -NoProfile -NonInteractive -ExecutionPolicy Bypass -Command "$__claudeCodeScript = $env:CLAUDE_CODE_SHELL_LAUNCHER_SCRIPT; $env:CLAUDE_CODE_SHELL_LAUNCHER_SCRIPT = $null; Invoke-Expression -Command $__claudeCodeScript""#;
        let cmd =
            format!(r#"C:\WINDOWS\System32\cmd.exe /q /d /s /c ""chcp.com" 65001 >nul & {ps}""#);
        assert!(is_command_shell(ps) && is_command_shell(&cmd));
        let procs = [
            proc(9, 1, &cmd, -6.0, None),
            proc(10, 9, ps, -6.0, None),
            proc(11, 10, r"C:\x\aura.exe guitar-retime", 0.5, None),
        ];
        let a = command(
            "b1",
            "03:58:00",
            "Set-Location C:\\aura; $p = Start-Process x",
        );
        let mut acts = vec![a.clone(), command("b0", "03:50:00", "Get-Date")];
        end_gone_commands(&mut acts, Some(&procs));
        assert_eq!(acts[0]["status"], "running");
        assert_eq!(acts[1]["status"], "ended");
        // Stopping it stops the outer shell, and all under it.
        assert_eq!(process_of(&procs, &a, false).unwrap().pid, 9);
    }
}
