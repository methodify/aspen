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

#[tokio::test]
async fn an_agent_outlives_its_node_and_comes_back_whole() {
    let t = tempfile::tempdir().unwrap();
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
    let c = host::launch(&exe(), &spec(t.path())).await.unwrap();
    let mut reg = registry(t.path());
    reg.secret = "nope".into();
    assert!(host::connect(reg, None).await.is_err());
    c.control.kill();
}
