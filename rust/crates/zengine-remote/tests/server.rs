//! The server end to end in one process: discovery file, auth, queued calls, off-thread status, stop.

use std::time::Duration;

use serde_json::json;
use zengine_remote::{Client, Config, Kind, Report, Server, discovery};

#[test]
fn serve_and_stop() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().to_path_buf();
    let mut server = Server::start(Config {
        root: root.clone(),
        kind: "editor".into(),
        session: None,
        port: 0,
        version: "test".into(),
        waker: None,
    })
    .unwrap();
    server.set_status(json!({"kind": "editor", "ready": true, "compileState": "ok"}));
    let d = discovery::find(&root).expect("discovery file");
    assert_eq!(d.port, server.port);
    assert_eq!(d.pid, std::process::id());

    let client = Client::new(d.clone(), Duration::from_secs(10));
    // Answered on the connection thread.
    let st = client.call("editor.status", json!({})).unwrap();
    assert_eq!(st.data["compileState"], "ok");
    let disc = client.call("rpc.discover", json!({})).unwrap();
    assert!(disc.data["methods"].as_array().unwrap().iter().any(|m| m["name"] == "scene.tree"));
    // Bad parameters and unknown methods never reach the main thread.
    assert_eq!(client.call("scene.tree", json!({"depth": "x"})).unwrap_err().kind, Kind::Usage);
    assert_eq!(client.call("no.such", json!({})).unwrap_err().kind, Kind::NotFound);

    // A queued call, answered by "the main thread".
    let c2 = client.clone();
    let t = std::thread::spawn(move || c2.call("editor.command", json!({"command": "dump"})));
    let inc = loop {
        if let Some(i) = server.try_recv() {
            break i;
        }
        std::thread::sleep(Duration::from_millis(5));
    };
    assert_eq!(inc.method, "editor.command");
    assert_eq!(inc.params["command"], "dump");
    inc.reply(Ok(Report::new(json!({"ran": true})).human("ok")));
    let r = t.join().unwrap().unwrap();
    assert_eq!(r.data["ran"], true);
    assert_eq!(r.human.as_deref(), Some("ok"));

    // Errors keep their token.
    let c3 = client.clone();
    let t = std::thread::spawn(move || c3.call("editor.undo", json!({})));
    let inc = loop {
        if let Some(i) = server.try_recv() {
            break i;
        }
        std::thread::sleep(Duration::from_millis(5));
    };
    inc.reply(Err(zengine_remote::CliError::new(Kind::UnsavedChanges, "unsaved")));
    assert_eq!(t.join().unwrap().unwrap_err().kind, Kind::UnsavedChanges);

    // A wrong token is refused.
    let mut bad = d.clone();
    bad.token = "nope".into();
    let e = Client::new(bad, Duration::from_secs(5)).call("editor.status", json!({})).unwrap_err();
    assert_eq!(e.kind, Kind::Unreachable);

    server.stop();
    assert!(!discovery::path(&root).exists(), "discovery file removed");
    let e = client.call("editor.status", json!({})).unwrap_err();
    assert_eq!(e.kind, Kind::Unreachable);
}

#[test]
fn multi_agent_sessions_meta_and_batch() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().to_path_buf();
    let mut s_a = Server::start(Config {
        root: root.clone(),
        kind: "player".into(),
        session: Some("agent-a".into()),
        port: 0,
        version: "test".into(),
        waker: None,
    })
    .unwrap();
    let mut s_b = Server::start(Config {
        root: root.clone(),
        kind: "player".into(),
        session: Some("agent-b".into()),
        port: 0,
        version: "test".into(),
        waker: None,
    })
    .unwrap();
    assert_eq!(discovery::list_kind(&root, "player").len(), 2);

    let ca = Client::find_session(&root, "player", Some("agent-a"), Duration::from_secs(10))
        .expect("session a")
        .with_agent(Some("agent-a".into()))
        .with_if_match_rev(Some(42));
    let cb = Client::find_session(&root, "player", Some("agent-b"), Duration::from_secs(10)).expect("session b");
    assert_ne!(ca.discovery.port, cb.discovery.port);

    // Header metadata arrives in Incoming.meta and batch.apply validates sub-ops before reaching main thread.
    let disc = ca.call("rpc.discover", json!({})).unwrap();
    assert!(disc.data["methods"].as_array().unwrap().iter().any(|m| m["name"] == "batch.apply"));
    let t = std::thread::spawn(move || {
        ca.call("batch.apply", json!({"ops": [{"method": "object.create", "params": {"name": "Box"}}]}))
    });
    let inc = loop {
        if let Some(i) = s_a.try_recv() {
            break i;
        }
        std::thread::sleep(Duration::from_millis(5));
    };
    assert_eq!(inc.method, "batch.apply");
    assert_eq!(inc.meta.agent_id.as_deref(), Some("agent-a"));
    assert_eq!(inc.meta.if_match_rev, Some(42));
    inc.reply(Err(zengine_remote::CliError::new(Kind::Conflict, "stale rev")));
    assert_eq!(t.join().unwrap().unwrap_err().kind, Kind::Conflict);

    s_a.stop();
    assert!(discovery::find_session(&root, "player", Some("agent-a")).is_none());
    assert!(discovery::find_session(&root, "player", Some("agent-b")).is_some());
    s_b.stop();
    assert!(discovery::list_kind(&root, "player").is_empty());
}
