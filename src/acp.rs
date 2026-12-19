//! One ACP v1 session over a dedicated agent subprocess.

mod session;
#[cfg(test)]
mod tests;

use std::{
    io::{BufRead, BufReader, Write},
    path::Path,
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
    sync::{Arc, Mutex, Weak, mpsc},
    thread,
};

use serde_json::Value;
use session::Session;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanEntry {
    pub content: String,
    pub status: String,
    pub priority: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolLocation {
    pub path: String,
    pub line: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToolContent {
    Text(String),
    Diff {
        path: String,
        old_text: Option<String>,
        new_text: String,
    },
    Terminal(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolUpdate {
    pub id: String,
    pub title: Option<String>,
    pub kind: Option<String>,
    pub status: Option<String>,
    pub locations: Option<Vec<ToolLocation>>,
    pub content: Option<Vec<ToolContent>>,
    pub raw_input: Option<String>,
    pub raw_output: Option<String>,
    pub exit_code: Option<i64>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Event {
    Ready(String),
    Text(String),
    Thought(String),
    Plan(Vec<PlanEntry>),
    Tool(ToolUpdate),
    Permission {
        id: Value,
        title: String,
        /// Pairs of option ID and display name.
        options: Vec<(String, String)>,
    },
    Finished(String),
    Failed(String),
}

pub struct Client {
    connection: Arc<Connection>,
    events: mpsc::Receiver<Event>,
}

impl Client {
    /// Starts the process and begins the handshake. Wait for `Ready` before prompting.
    /// An agent loading an existing session may stream history before `Ready`.
    pub fn spawn(
        program: &str,
        args: &[String],
        cwd: &Path,
        resume: Option<&str>,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> Result<Self, String> {
        let cwd = std::path::absolute(cwd)
            .map_err(|error| format!("resolve ACP working directory: {error}"))?;
        let cwd = cwd
            .to_str()
            .ok_or("ACP working directory must be valid UTF-8")?;
        let (outgoing, writes) = mpsc::channel();
        let session = Session::initialize(outgoing, cwd, resume)?;
        let mut child = Command::new(program)
            .args(args)
            .current_dir(cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .map_err(|error| format!("start ACP agent {program}: {error}"))?;
        let stdin = child.stdin.take().expect("piped agent stdin");
        let stdout = child.stdout.take().expect("piped agent stdout");
        let (event_sender, events) = mpsc::channel();
        let client = Self {
            connection: Arc::new(Connection {
                session: Mutex::new(Some(session)),
                child: Mutex::new(Some(child)),
                events: event_sender,
                wake: Box::new(wake),
            }),
            events,
        };

        let connection = Arc::downgrade(&client.connection);
        thread::Builder::new()
            .name("acp-stdout".into())
            .spawn(move || Connection::read(connection, stdout))
            .map_err(|error| format!("start ACP reader: {error}"))?;
        let connection = Arc::downgrade(&client.connection);
        thread::Builder::new()
            .name("acp-stdin".into())
            .spawn(move || Connection::write(connection, stdin, writes))
            .map_err(|error| format!("start ACP writer: {error}"))?;
        Ok(client)
    }

    /// Returns the next queued event without waiting for the agent.
    pub fn receive(&self) -> Option<Event> {
        self.events.try_recv().ok()
    }

    pub fn prompt(&mut self, text: &str) -> Result<(), String> {
        self.connection.command(|session| session.prompt(text))
    }

    pub fn cancel(&mut self) -> Result<(), String> {
        self.connection.command(Session::cancel)
    }

    /// Selects a supplied option, or dismisses the request with `None`.
    pub fn answer(&mut self, id: Value, option: Option<&str>) -> Result<(), String> {
        self.connection
            .command(|session| session.answer(&id, option))
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        self.connection.session.lock().unwrap().take();
        self.connection.reap();
    }
}

struct Connection {
    // Serialize state changes and writes to the outgoing queue. Pipe I/O and wake callbacks
    // happen outside this lock, so neither can hold up the UI's commands.
    session: Mutex<Option<Session>>,
    child: Mutex<Option<Child>>,
    events: mpsc::Sender<Event>,
    wake: Box<dyn Fn() + Send + Sync>,
}

impl Connection {
    fn command(
        &self,
        command: impl FnOnce(&mut Session) -> Result<(), String>,
    ) -> Result<(), String> {
        let mut session = self.session.lock().unwrap();
        command(session.as_mut().ok_or("ACP connection is closed")?)
    }

    fn read(connection: Weak<Self>, stdout: ChildStdout) {
        let mut stdout = BufReader::new(stdout);
        let mut line = String::new();
        loop {
            line.clear();
            let read = stdout.read_line(&mut line);
            // A descendant can inherit stdout and keep the pipe open after the agent dies.
            let Some(connection) = connection.upgrade() else {
                break;
            };
            match read {
                Ok(0) => {
                    let status = connection
                        .child
                        .lock()
                        .unwrap()
                        .as_mut()
                        .and_then(|child| child.try_wait().ok().flatten());
                    let message = match status {
                        Some(status) => format!("ACP agent exited ({status})"),
                        None => "ACP agent closed stdout".into(),
                    };
                    connection.fail(message);
                    break;
                }
                Ok(_) => match serde_json::from_str(&line) {
                    Ok(message) => {
                        if !connection.message(message) {
                            break;
                        }
                    }
                    Err(error) => {
                        connection.fail(format!("invalid ACP message: {error}"));
                        break;
                    }
                },
                Err(error) => {
                    connection.fail(format!("read ACP stdout: {error}"));
                    break;
                }
            }
        }
    }

    fn message(&self, message: Value) -> bool {
        let mut events = Vec::new();
        let mut state = self.session.lock().unwrap();
        let Some(session) = state.as_mut() else {
            return false;
        };
        let connected = match session.message(&message, &mut events) {
            Ok(()) => true,
            Err(error) => {
                state.take();
                events.push(Event::Failed(error));
                false
            }
        };
        let wake = !events.is_empty();
        for event in events {
            let _ = self.events.send(event);
        }
        drop(state);
        if !connected {
            self.reap();
        }
        if wake {
            (self.wake)();
        }
        connected
    }

    fn write(connection: Weak<Self>, mut stdin: ChildStdin, writes: mpsc::Receiver<Value>) {
        for message in writes {
            let mut line = message.to_string();
            line.push('\n');
            if let Err(error) = stdin.write_all(line.as_bytes()) {
                if let Some(connection) = connection.upgrade() {
                    connection.fail(format!("write ACP stdin: {error}"));
                }
                break;
            }
        }
    }

    fn fail(&self, error: String) {
        let mut state = self.session.lock().unwrap();
        if state.take().is_some() {
            let _ = self.events.send(Event::Failed(error));
            drop(state);
            self.reap();
            (self.wake)();
        }
    }

    fn reap(&self) {
        if let Some(mut child) = self.child.lock().unwrap().take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}
