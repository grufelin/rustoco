use std::io::{BufRead, BufReader, Error, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use rune::Waker;
use serde::Deserialize;
use serde_json::Value;

use super::model::BridgeSnapshot;

pub struct Config {
    database: PathBuf,
    case: String,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            database: ".data/demo-v2.sqlite".into(),
            case: "commands".into(),
        }
    }
}

impl Config {
    pub fn parse(args: &[String]) -> Result<Self, String> {
        let mut config = Self::default();
        let mut args = args.iter();
        while let Some(arg) = args.next() {
            match arg.as_str() {
                "--case" => {
                    let value = args
                        .next()
                        .ok_or_else(|| format!("Missing value for {arg}"))?;
                    config.case.clone_from(value);
                }
                "--database" => {
                    let value = args
                        .next()
                        .ok_or_else(|| format!("Missing value for {arg}"))?;
                    config.database = value.into();
                }
                _ => return Err(format!("Unknown option {arg}")),
            }
        }
        Ok(config)
    }
}

pub enum Event {
    Snapshot(Box<BridgeSnapshot>),
    Detail(DetailReply),
    Error(String),
    Ended,
}

#[derive(Deserialize)]
pub struct DetailReply {
    pub detail_token: u64,
    #[serde(default)]
    pub detail_revision: u64,
    pub detail_text: Option<String>,
    pub detail_error: Option<String>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct ReplyKind {
    detail_token: Option<u64>,
    error: Option<String>,
}

fn decode(line: &str) -> Result<Event, serde_json::Error> {
    let reply: ReplyKind = serde_json::from_str(line)?;
    if let Some(error) = reply.error {
        Ok(Event::Error(error))
    } else if reply.detail_token.is_some() {
        serde_json::from_str(line).map(Event::Detail)
    } else {
        BridgeSnapshot::from_json_line(line).map(|snapshot| Event::Snapshot(Box::new(snapshot)))
    }
}

pub struct Bridge {
    stdin: Option<ChildStdin>,
    child: Child,
    events: mpsc::Receiver<Event>,
}

impl Bridge {
    pub fn spawn(config: &Config, waker: Waker) -> std::io::Result<Self> {
        let mut directory = std::env::current_exe()?;
        directory.pop();
        #[cfg(test)]
        directory.pop(); // Cargo places the test executable under deps/.
        let binary = directory.join("rustoco-simulator");
        let mut child = Command::new(&binary)
            .arg("--database")
            .arg(&config.database)
            .arg("--case")
            .arg(&config.case)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .map_err(|e| Error::new(e.kind(), format!("{}: {e}", binary.display())))?;
        let stdin = child.stdin.take();
        let stdout = child.stdout.take().expect("bridge stdout is piped");
        let (send, events) = mpsc::channel();
        thread::spawn(move || {
            let publish = |event| {
                let accepted = send.send(event).is_ok();
                waker();
                accepted
            };
            for line in BufReader::new(stdout).lines() {
                let event = match line {
                    Ok(line) => decode(&line).unwrap_or_else(|error| {
                        Event::Error(format!("Invalid simulator bridge message: {error}"))
                    }),
                    Err(error) => {
                        Event::Error(format!("Could not read the simulator bridge: {error}"))
                    }
                };
                if !publish(event) {
                    return;
                }
            }
            publish(Event::Ended);
        });
        Ok(Self {
            stdin,
            child,
            events,
        })
    }

    pub fn receive(&self) -> Option<Event> {
        self.events.try_recv().ok()
    }

    pub fn send(&mut self, value: &Value) -> std::io::Result<()> {
        let stdin = self
            .stdin
            .as_mut()
            .ok_or_else(|| Error::other("Bridge is closed"))?;
        writeln!(stdin, "{value}")
    }
}

impl Drop for Bridge {
    fn drop(&mut self) {
        drop(self.stdin.take());
        // EOF asks the simulator to shut down before we force it to exit.
        let deadline = Instant::now() + Duration::from_millis(400);
        while matches!(self.child.try_wait(), Ok(None)) && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(10));
        }
        if matches!(self.child.try_wait(), Ok(None)) {
            let _ = self.child.kill();
        }
        let _ = self.child.wait();
    }
}
