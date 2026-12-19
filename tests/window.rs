//! Run explicitly with a Linux display. All settings and snapshots stay in a temporary directory.
#![cfg(target_os = "linux")]
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Write},
    os::unix::net::UnixStream,
    path::PathBuf,
    process::{Child, Command},
    thread::sleep,
    time::{Duration, Instant},
};

struct Window {
    child: Child,
    socket: PathBuf,
    home: tempfile::TempDir,
}

impl Drop for Window {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Window {
    #[cfg(feature = "simulation")]
    fn launch(args: &[&str]) -> Self {
        Self::launch_with(args, tempfile::tempdir().unwrap())
    }
    fn launch_with(args: &[&str], home: tempfile::TempDir) -> Self {
        let socket = home.path().join("window.sock");
        let child = Command::new(env!("CARGO_BIN_EXE_rustoco"))
            .env("XDG_CONFIG_HOME", home.path())
            .args(args)
            .arg("--inspect-background")
            .arg("--inspect-socket")
            .arg(&socket)
            .spawn()
            .unwrap();
        let mut window = Self {
            child,
            socket,
            home,
        };
        let start = Instant::now();
        while !window.socket.exists() {
            assert!(
                window.child.try_wait().unwrap().is_none(),
                "Rustoco exited before opening the inspector"
            );
            assert!(
                start.elapsed() < Duration::from_secs(30),
                "Inspector unavailable"
            );
            sleep(Duration::from_millis(50));
        }
        window.call("hello", json!({}));
        window
    }
    fn call(&self, method: &str, params: Value) -> Value {
        let mut socket = UnixStream::connect(&self.socket).unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(30)))
            .unwrap();
        writeln!(
            socket,
            "{}",
            json!({"jsonrpc":"2.0","id":1,"method":method,"params":params})
        )
        .unwrap();
        let mut line = String::new();
        BufReader::new(socket).read_line(&mut line).unwrap();
        let reply: Value = serde_json::from_str(&line).unwrap();
        assert!(reply["error"].is_null(), "{method}: {}", reply["error"]);
        reply["result"].clone()
    }
    fn wait(&self, key: &str, predicate: impl Fn(&Value) -> bool) -> Value {
        self.find(key, |e| e["key"] == key && predicate(e))
    }
    fn find(&self, key: &str, predicate: impl Fn(&Value) -> bool) -> Value {
        let start = Instant::now();
        loop {
            let tree = self.call("tree", json!({}));
            if let Some(element) = tree["tree"]["elements"]
                .as_array()
                .unwrap()
                .iter()
                .find(|e| predicate(e))
            {
                return element.clone();
            }
            if start.elapsed() >= Duration::from_secs(20) {
                let current = tree["tree"]["elements"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|e| e["key"] == key);
                panic!("Timed out waiting for {key}; current={current:?}");
            }
            sleep(Duration::from_millis(65));
        }
    }
    fn tap(&self, key: &str) {
        self.wait(key, |_| true);
        self.call(
            "input",
            json!({"events":[{"type":"tap","key":key}],"awaitFrame":true}),
        );
    }
    fn snapshot(&self, name: &str) {
        let path = self.home.path().join(format!("{name}.png"));
        self.call("snap", json!({"path":path}));
        assert!(path.metadata().unwrap().len() > 10000);
    }
}

#[cfg(feature = "simulation")]
#[test]
#[ignore = "requires a display and V2 recordings"]
fn recorded_window() {
    let w = Window::launch(&["--simulation", "--database", ".data/demo-v2.sqlite"]);
    w.wait("prose", |_| true);
    w.tap("trace-1");
    let header = w.find("tool header", |e| e["label"] == "Preparing workspace");
    let key = header["key"].as_str().unwrap();
    w.tap(key);
    let log = format!("thread-1-log-{}", key.strip_prefix("trace-").unwrap());
    w.wait(&log, |_| true);
    w.find("command input", |e| {
        e["text"].as_str().is_some_and(|t| t.contains("INPUT"))
    });
    w.snapshot("patterns");
    w.tap("case-8");
    w.wait("attention", |_| true);
    w.snapshot("attention");
    w.tap("case-1");
    w.wait(&log, |_| true);
    w.tap("draft");
    w.call(
        "input",
        json!({"events":[{"type":"type","text":"Local test note"}],"awaitFrame":true}),
    );
    w.call(
        "input",
        json!({"events":[{"type":"key","name":"Enter"}],"awaitFrame":true}),
    );
    w.wait("message", |e| {
        e["text"]
            .as_str()
            .is_some_and(|s| s.contains("Local test note"))
    });
    w.tap("mode-replay");
    w.tap("step");
    w.wait("progress", |e| {
        e["text"].as_str().is_some_and(|s| s.starts_with("Paused"))
    });
    for rate in ["1.5×", "2×", "3×", "0.5×", "1×"] {
        w.tap("speed");
        w.wait("speed", |e| e["label"] == rate);
    }
    w.tap("play");
    w.tap("pause");
    w.wait("progress", |e| {
        e["text"].as_str().is_some_and(|s| s.starts_with("Paused"))
    });
    w.snapshot("replay");
    w.tap("reset");
    w.wait("progress", |e| {
        e["text"].as_str().is_some_and(|s| s.starts_with("Ready"))
    });
    w.tap("mode-stress");
    for count in [10, 15, 20] {
        if count != 10 {
            w.tap("count");
            w.wait("count", |e| e["label"] == format!("{count} threads"));
        }
        w.tap("populate");
        w.wait("population", |e| {
            e["text"]
                .as_str()
                .is_some_and(|s| s.ends_with(&format!("{count} loaded")))
        });
        w.wait(&format!("case-{}", count - 1), |_| true);
        let previous = w.wait("title", |_| true);
        w.tap("case-1");
        w.wait("title", |e| e["text"] != previous["text"]);
    }
    w.snapshot("stress");
    w.tap("clear");
    w.wait("empty", |_| true);
    w.tap("settings");
    w.tap("scheme-trigger");
    w.tap("option2");
    w.wait("settings-content", |_| true);
}

#[path = "window/live.rs"]
mod live;
