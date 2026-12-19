#![cfg(feature = "simulation")]

use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::{Duration, Instant};

use rusqlite::Connection;
use serde_json::{Value, json};

#[test]
fn child_plays_recorded_updates_and_serves_lazy_details() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("recording.sqlite");
    fixture(&path);
    let mut simulator = Simulator::spawn(&path);

    let initial = simulator.receive(|_| true);
    assert_eq!(initial["selected"], "response:commands");
    assert_eq!(initial["fixture_id"], "synthetic");
    let ready = simulator.command(1, json!({"section": "replay"}));
    assert_eq!(ready["progress"]["state"], "ready");
    assert_eq!(ready["progress"]["cursor"], 0);

    assert_eq!(
        simulator.command(2, json!({"action": "play"}))["progress"]["state"],
        "running"
    );
    let inserted = simulator.receive(|r| r["progress"]["cursor"] == 1);
    let item = &inserted["snapshot"]["responses"][0]["items"][0];
    assert_eq!(item["command_title"], "example");
    assert!(item.get("input").is_none());
    assert!(item.get("output").is_none());
    assert_eq!(
        simulator.detail(3)["detail_text"],
        "INPUT\n{\n  \"cmd\": \"example\"\n}\n\nOUTPUT\nLoading…"
    );

    let paused = simulator.command(4, json!({"action": "pause"}));
    assert_eq!(paused["progress"]["state"], "paused");
    let stepped = simulator.command(5, json!({"action": "step"}));
    assert_eq!(stepped["progress"]["state"], "paused");
    assert_eq!(stepped["progress"]["cursor"], 2);
    let details = simulator.detail(6);
    assert_eq!(details["detail_revision"], 2);
    assert!(
        details["detail_text"]
            .as_str()
            .unwrap()
            .ends_with("\n\nOUTPUT\nresult")
    );

    let reset = simulator.command(7, json!({"action": "reset"}));
    assert_eq!(reset["snapshot"], ready["snapshot"]);
    assert_eq!(reset["progress"], ready["progress"]);
    assert_eq!(reset["run_revision"], 1);
    assert!(simulator.detail(8)["detail_error"].is_string());
    simulator.finish();
}

fn fixture(path: &Path) {
    let db = Connection::open(path).unwrap();
    db.execute_batch(
        "CREATE TABLE metadata (key TEXT PRIMARY KEY, value TEXT);
         CREATE TABLE threads (thread_id TEXT PRIMARY KEY, title TEXT);
         CREATE TABLE cases (section TEXT, position INTEGER, thread_id TEXT, dynamic INTEGER,
                             initial_cursor INTEGER, event_count INTEGER, initial_json TEXT);
         CREATE TABLE events (thread_id TEXT, seq INTEGER, at_ms INTEGER, event_json TEXT);
         INSERT INTO metadata VALUES ('fixture_id', '\"synthetic\"');
         INSERT INTO threads VALUES ('response:commands', 'Command examples');",
    )
    .unwrap();
    for (section, dynamic, status) in [("patterns", 0, "completed"), ("replay", 1, "ready")] {
        let initial = json!({
            "thread_id": "response:commands",
            "responses": [{"id": "turn", "status": status, "final": null, "duration": null, "items": []}],
        });
        db.execute(
            "INSERT INTO cases VALUES (?1, 0, 'response:commands', ?2, 0, 3, ?3)",
            (section, dynamic, initial.to_string()),
        )
        .unwrap();
    }
    let operations = [
        json!({"op": "insert", "item": {
            "id": "tool", "kind": "command", "status": "running", "input": {"cmd": "example"},
        }}),
        json!({"op": "append", "id": "tool", "field": "output", "text": "result"}),
        json!({"op": "patch", "id": "tool", "fields": {"status": "completed"}}),
    ];
    for (index, mut event) in operations.into_iter().enumerate() {
        let seq = index as i64 + 1;
        let at_ms = 100 + 60_000 * index as i64;
        event["seq"] = json!(seq);
        event["at_ms"] = json!(at_ms);
        event["thread_id"] = json!("response:commands");
        event["response_id"] = json!("turn");
        db.execute(
            "INSERT INTO events VALUES ('response:commands', ?1, ?2, ?3)",
            (seq, at_ms, event.to_string()),
        )
        .unwrap();
    }
}

struct Simulator {
    child: Child,
    stdin: Option<ChildStdin>,
    replies: Receiver<Value>,
}

impl Simulator {
    fn spawn(path: &Path) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_rustoco-simulator"))
            .arg("--database")
            .arg(path)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let stdin = child.stdin.take();
        let stdout = child.stdout.take().unwrap();
        let (send, replies) = mpsc::channel();
        thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                let reply = serde_json::from_str(&line.unwrap()).unwrap();
                if send.send(reply).is_err() {
                    break;
                }
            }
        });
        Self {
            child,
            stdin,
            replies,
        }
    }

    fn receive(&self, accept: impl Fn(&Value) -> bool) -> Value {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let reply = self
                .replies
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .expect("simulator reply");
            assert!(reply.get("error").is_none(), "{reply}");
            if accept(&reply) {
                return reply;
            }
        }
    }

    fn command(&mut self, id: u64, mut input: Value) -> Value {
        input["command_id"] = json!(id);
        writeln!(self.stdin.as_mut().unwrap(), "{input}").unwrap();
        self.receive(|r| r["command_id"] == id)
    }

    fn detail(&mut self, token: u64) -> Value {
        let request = json!({"section":"replay", "thread_id":"response:commands", "details":"tool", "token":token});
        writeln!(self.stdin.as_mut().unwrap(), "{request}").unwrap();
        self.receive(|r| r["detail_token"] == token)
    }

    fn finish(mut self) {
        self.stdin.take();
        assert!(matches!(
            self.replies.recv_timeout(Duration::from_secs(5)),
            Err(mpsc::RecvTimeoutError::Disconnected)
        ));
        assert!(self.child.wait().unwrap().success());
    }
}

impl Drop for Simulator {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
fn missing_dataset_is_reported_without_creating_it() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("missing.sqlite");
    let output = Command::new(env!("CARGO_BIN_EXE_rustoco-simulator"))
        .arg("--database")
        .arg(&path)
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(!path.exists());
    let reply: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert!(reply["error"].as_str().unwrap().contains("missing.sqlite"));
}
