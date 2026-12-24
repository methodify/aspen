//! The agent host end to end (PROPOSALS-2026-12-A): a real `aspen host`
//! process holding `aspen dev fake-runtime`, on every CI platform.

use std::path::{Path, PathBuf};
use std::time::Duration;

use aspen_core::host::{self, HostConn, HostSpec, RequestRule};
use serde_json::{json, Value};

fn exe() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_aspen"))
}

fn spec(dir: &Path) -> HostSpec {
    HostSpec {
        program: exe().to_string_lossy().into_owned(),
        args: vec!["dev".into(), "fake-runtime".into()],
        cwd: dir.to_path_buf(),
        env: Vec::new(),
        env_remove: Vec::new(),
        rule: RequestRule::Claude,
        transient: vec!["stream_event".into()],
        registry: dir.join("hosts").join("t.json"),
        agent: "t@repo".into(),
        harness: "claude".into(),
    }
}

async fn next(c: &mut HostConn) -> Value {
    let line = tokio::time::timeout(Duration::from_secs(10), c.stdout_rx.recv())
        .await
        .expect("a line from the runtime in time")
        .expect("the stream open");
    serde_json::from_str(&line).unwrap()
}

async fn send(c: &HostConn, v: Value) {
    c.stdin_tx.send(v.to_string()).await.unwrap();
}

fn registry(dir: &Path) -> host::Registry {
    serde_json::from_slice(&std::fs::read(dir.join("hosts").join("t.json")).unwrap()).unwrap()
}

/// Stops the host a test started, and its runtime, when the test ends,
/// passed or failed. A host outlives whoever started it by design, so
/// without this each run of these tests left one running (w-1a73).
/// Declare it after the temp dir, so it reads the host's file first.
struct StopHost(PathBuf);

impl Drop for StopHost {
    fn drop(&mut self) {
        let Ok(bytes) = std::fs::read(self.0.join("hosts").join("t.json")) else {
            return; // the host went and took its file
        };
        let Ok(reg) = serde_json::from_slice::<host::Registry>(&bytes) else {
            return;
        };
        if reg.exited.is_some() {
            return; // the host wrote down the exit and went; its pids are stale
        }
        // The runtime first: the host would only restart nothing, but an
        // orphaned runtime would stay.
        for pid in [reg.child_pid, Some(reg.host_pid)].into_iter().flatten() {
            if host::alive(pid) {
                stop(pid);
            }
        }
        for _ in 0..40 {
            if !host::alive(reg.host_pid) && !reg.child_pid.is_some_and(host::alive) {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

/// Stop one process this test started, by its id.
fn stop(pid: u32) {
    #[cfg(unix)]
    // SAFETY: a plain signal to one process id.
    unsafe {
        libc::kill(pid as i32, libc::SIGKILL);
    }
    #[cfg(windows)]
    {
        let _ = aspen_core::process::quiet_command("taskkill")
            .args(["/PID", &pid.to_string(), "/T", "/F"])
            .output();
    }
}

/// What Linux says a process is doing, for a failure's message.
fn state(pid: u32) -> String {
    std::fs::read_to_string(format!("/proc/{pid}/status"))
        .ok()
        .and_then(|s| {
            s.lines()
                .find(|l| l.starts_with("State:"))
                .map(str::to_owned)
        })
        .unwrap_or_else(|| "in a state this system doesn't tell".into())
}

/// Wait until no process has this id, up to `ms`.
async fn gone(pid: u32, ms: u64) -> bool {
    for _ in 0..ms / 50 {
        if !host::alive(pid) {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    !host::alive(pid)
}

#[tokio::test]
async fn an_agent_outlives_its_node_and_comes_back_whole() {
    let t = tempfile::tempdir().unwrap();
    let _stop = StopHost(t.path().to_path_buf());
    let s = spec(t.path());
    let mut c = host::launch(&exe(), &s).await.expect("host starts");
    send(&c, json!({ "say": "hi" })).await;
    assert_eq!(next(&mut c).await["say"], "hi");

    // A request the agent waits on, then something it writes while no
    // node is connected.
    send(&c, json!({ "ask": "r1" })).await;
    assert_eq!(next(&mut c).await["request_id"], "r1");
    send(&c, json!({ "later": "while-away", "ms": 1800 })).await;
    tokio::time::sleep(Duration::from_millis(1300)).await; // past one ack
    c.control.detach();
    drop(c);
    tokio::time::sleep(Duration::from_millis(1500)).await;

    // The next node: the open request first, then what it missed.
    let mut c = host::connect(registry(t.path()), None)
        .await
        .expect("reconnects");
    assert_eq!(next(&mut c).await["request_id"], "r1");
    assert_eq!(next(&mut c).await["say"], "while-away");
    // Answering it closes it: a third node is not asked again.
    send(
        &c,
        json!({ "type": "control_response", "response": { "subtype": "success", "request_id": "r1", "response": {} } }),
    )
    .await;
    assert_eq!(next(&mut c).await["answered"], "r1");
    tokio::time::sleep(Duration::from_millis(1300)).await;
    c.control.detach();
    drop(c);
    tokio::time::sleep(Duration::from_millis(300)).await;
    let mut c = host::connect(registry(t.path()), None).await.unwrap();
    assert!(c.welcome["open"].as_array().unwrap().is_empty());
    send(&c, json!({ "say": "still here" })).await;
    assert_eq!(next(&mut c).await["say"], "still here");

    // An exit seen by a node: the code arrives and the host's file goes.
    send(&c, json!({ "exit": 3 })).await;
    let code = tokio::time::timeout(Duration::from_secs(10), &mut c.exit_rx)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(code, Some(3));
    tokio::time::sleep(Duration::from_millis(800)).await;
    assert!(!t.path().join("hosts").join("t.json").exists());
}

#[tokio::test]
async fn an_exit_while_no_node_is_connected_is_written_down() {
    let t = tempfile::tempdir().unwrap();
    let _stop = StopHost(t.path().to_path_buf());
    let s = spec(t.path());
    let c = host::launch(&exe(), &s).await.expect("host starts");
    send(&c, json!({ "exit": 5, "ms": 500 })).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    c.control.detach();
    drop(c);
    tokio::time::sleep(Duration::from_millis(2500)).await;
    let reg = registry(t.path());
    assert_eq!(reg.exited.as_ref().and_then(|x| x.code), Some(5));
    assert!(host::connect(reg, None).await.is_err(), "the host is gone");
}

#[tokio::test]
async fn a_wrong_secret_gets_nothing() {
    let t = tempfile::tempdir().unwrap();
    let _stop = StopHost(t.path().to_path_buf());
    let c = host::launch(&exe(), &spec(t.path())).await.unwrap();
    let mut reg = registry(t.path());
    let (host_pid, runtime_pid) = (reg.host_pid, reg.child_pid);
    reg.secret = "nope".into();
    assert!(host::connect(reg, None).await.is_err());
    // Stop it and wait: returning at once ended the test before the
    // request was sent, and the host and its runtime stayed (w-1a73).
    c.control.kill();
    assert!(
        gone(host_pid, 10_000).await,
        "the host stops when asked to; it is {}",
        state(host_pid)
    );
    if let Some(pid) = runtime_pid {
        assert!(gone(pid, 2_000).await, "its runtime stops with it");
    }
}

/// Stopping an agent and starting it again at once: the first host, on its
/// way out, must leave the second one's file alone. Without that file the
/// next node can't find the agent, and starts a second process on its
/// conversation.
#[tokio::test]
async fn a_host_on_its_way_out_leaves_the_next_ones_file() {
    let t = tempfile::tempdir().unwrap();
    let _stop = StopHost(t.path().to_path_buf());
    for _ in 0..3 {
        let mut a = host::launch(&exe(), &spec(t.path())).await.unwrap();
        let first = registry(t.path()).host_pid;
        a.control.kill();
        // The node has seen the exit, and starts the agent again.
        let _ = tokio::time::timeout(Duration::from_secs(10), &mut a.exit_rx).await;
        let b = host::launch(&exe(), &spec(t.path())).await.unwrap();
        let second = registry(t.path()).host_pid;
        assert_ne!(first, second);
        assert!(gone(first, 8000).await, "the first host is still there");
        let reg = registry(t.path());
        assert_eq!(reg.host_pid, second);
        assert!(reg.exited.is_none());
        b.control.kill();
        assert!(gone(second, 10_000).await);
    }
}

/// A node that goes away after the exit, without a word that it saw it (it
/// crashed, or the connection was reset): the host goes at once, and its
/// file tells the next node.
#[tokio::test]
async fn a_host_does_not_wait_for_a_node_that_left() {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    let t = tempfile::tempdir().unwrap();
    let _stop = StopHost(t.path().to_path_buf());
    let c = host::launch(&exe(), &spec(t.path())).await.unwrap();
    let reg = registry(t.path());
    c.control.detach();
    drop(c);
    let s = tokio::net::TcpStream::connect(("127.0.0.1", reg.port))
        .await
        .unwrap();
    let (r, mut w) = s.into_split();
    let hello = json!({ "hello": reg.protocol, "secret": reg.secret });
    w.write_all(format!("{hello}\n").as_bytes()).await.unwrap();
    let mut lines = BufReader::new(r).lines();
    assert!(lines
        .next_line()
        .await
        .unwrap()
        .unwrap()
        .contains("welcome"));
    w.write_all(b"{\"k\":1}\n").await.unwrap();
    while !lines
        .next_line()
        .await
        .unwrap()
        .unwrap()
        .starts_with("{\"x\"")
    {}
    drop((lines, w));
    assert!(
        gone(reg.host_pid, 5_000).await,
        "the host goes when its node has; it is {}",
        state(reg.host_pid)
    );
    assert!(registry(t.path()).exited.is_some(), "its file has the exit");
}
