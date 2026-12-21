//! One ACP v1 session over a dedicated agent subprocess.

mod session;
#[cfg(test)]
mod tests;

use std::{
    borrow::Cow,
    collections::VecDeque,
    fs,
    io::{BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    process::{Child, ChildStderr, ChildStdin, ChildStdout, Stdio},
    sync::{
        Arc, Condvar, Mutex, Weak,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

use crate::platform;
use serde_json::{Value, json};
use session::Session;

const MAX_PROBE_LINE_BYTES: usize = 256 * 1024;
const DEFAULT_STDERR_MAX_LINES: usize = 500;
const DEFAULT_STDERR_MAX_BYTES: usize = 64 * 1024;
const STDERR_TRUNCATED_BANNER: &str = "[earlier stderr output truncated]\n";

pub const MAX_IMAGE_ATTACHMENT_BYTES: usize = 10 * 1024 * 1024;
pub const MAX_EMBEDDED_TEXT_BYTES: usize = 256 * 1024;
pub const MAX_TOTAL_EMBEDDED_BYTES: usize = 1024 * 1024;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PromptCapabilities {
    pub image: bool,
    pub audio: bool,
    pub embedded_context: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AvailableCommand {
    pub name: String,
    pub description: String,
    pub input_hint: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PromptPart {
    Text(String),
    Image {
        name: String,
        mime_type: String,
        data: Vec<u8>,
        uri: Option<String>,
    },
    File {
        path: PathBuf,
        name: String,
        mime_type: Option<String>,
    },
}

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

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PermissionOptionKind {
    AllowOnce,
    AllowAlways,
    RejectOnce,
    RejectAlways,
    Other(String),
}

impl PermissionOptionKind {
    pub fn from_wire(raw: Option<&str>) -> Self {
        match raw {
            Some("allow_once") => Self::AllowOnce,
            Some("allow_always") => Self::AllowAlways,
            Some("reject_once") => Self::RejectOnce,
            Some("reject_always") => Self::RejectAlways,
            Some(other) if !other.is_empty() => Self::Other(other.to_owned()),
            _ => Self::Other(String::new()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PermissionOption {
    pub id: String,
    pub name: String,
    pub kind: PermissionOptionKind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PermissionRequest {
    pub id: Value,
    pub tool_call_id: String,
    pub title: String,
    pub kind: Option<String>,
    pub locations: Vec<ToolLocation>,
    pub content: Vec<ToolContent>,
    pub raw_input: Option<String>,
    pub options: Vec<PermissionOption>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfigOptionSource {
    ConfigOption,
    LegacyMode,
    LegacyModel,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigChoice {
    pub value: String,
    pub name: String,
    pub description: Option<String>,
    pub group: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigOption {
    pub id: String,
    pub name: String,
    pub description: Option<String>,
    pub category: Option<String>,
    pub current_value: String,
    pub choices: Vec<ConfigChoice>,
    pub source: ConfigOptionSource,
}

impl ConfigOption {
    pub fn effective_category(&self) -> Option<&str> {
        if let Some(cat) = self.category.as_deref()
            && !cat.is_empty()
        {
            return Some(cat);
        }
        match self.source {
            ConfigOptionSource::LegacyModel => Some("model"),
            ConfigOptionSource::LegacyMode => Some("mode"),
            ConfigOptionSource::ConfigOption => match self.id.as_str() {
                "model" => Some("model"),
                "mode" => Some("mode"),
                "thought_level" => Some("thought_level"),
                _ => None,
            },
        }
    }

    pub fn current_choice(&self) -> Option<&ConfigChoice> {
        self.choices.iter().find(|c| c.value == self.current_value)
    }

    pub fn current_label(&self) -> &str {
        self.current_choice()
            .map(|c| c.name.as_str())
            .filter(|s| !s.is_empty())
            .unwrap_or(&self.current_value)
    }

    pub fn has_value(&self, value: &str) -> bool {
        self.choices.iter().any(|c| c.value == value)
    }
}

#[derive(Debug)]
pub enum PromptError {
    Rejected(String),
    Closed(String),
}

impl std::fmt::Display for PromptError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Rejected(message) | Self::Closed(message) => f.write_str(message),
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Event {
    PromptCapabilities(PromptCapabilities),
    Ready(String),
    AvailableCommands(Vec<AvailableCommand>),
    ConfigOptions(Vec<ConfigOption>),
    ConfigChanged {
        config_id: String,
        value: String,
        options: Option<Vec<ConfigOption>>,
    },
    CurrentMode(String),
    ConfigError {
        config_id: String,
        message: String,
    },
    Text(String),
    Thought(String),
    Plan(Vec<PlanEntry>),
    Tool(ToolUpdate),
    Permission(PermissionRequest),
    PermissionCancelled(Value),
    Finished(String),
    PromptFailed(String),
    Failed(String),
}

pub(crate) struct StderrBuffer {
    lines: VecDeque<String>,
    bytes: usize,
    max_lines: usize,
    max_bytes: usize,
    open_line: bool,
    truncated: bool,
}

impl StderrBuffer {
    pub(crate) fn new() -> Self {
        Self::with_limits(DEFAULT_STDERR_MAX_LINES, DEFAULT_STDERR_MAX_BYTES)
    }

    pub(crate) fn with_limits(max_lines: usize, max_bytes: usize) -> Self {
        Self {
            lines: VecDeque::new(),
            bytes: 0,
            max_lines,
            max_bytes,
            open_line: false,
            truncated: false,
        }
    }

    pub(crate) fn push(&mut self, chunk: &str) {
        if chunk.is_empty() || self.max_lines == 0 || self.max_bytes == 0 {
            return;
        }
        let normalized: Cow<'_, str> = if chunk.contains('\r') {
            chunk.replace("\r\n", "\n").replace('\r', "\n").into()
        } else {
            chunk.into()
        };
        let mut rest = normalized.as_ref();
        while let Some(pos) = rest.find('\n') {
            self.append_piece(&rest[..pos]);
            self.open_line = false;
            rest = &rest[pos + 1..];
        }
        if !rest.is_empty() {
            self.append_piece(rest);
            self.open_line = true;
        }
    }

    fn append_piece(&mut self, piece: &str) {
        if piece.len() > self.max_bytes {
            let cut = piece.ceil_char_boundary(piece.len() - self.max_bytes);
            let tail = &piece[cut..];
            self.lines.clear();
            self.bytes = tail.len();
            self.lines.push_back(tail.to_owned());
            self.truncated = true;
            return;
        }
        if self.open_line {
            if let Some(last) = self.lines.back_mut() {
                last.push_str(piece);
                self.bytes += piece.len();
            } else {
                self.bytes += piece.len();
                self.lines.push_back(piece.to_owned());
            }
        } else {
            self.bytes += piece.len();
            self.lines.push_back(piece.to_owned());
        }
        self.enforce_limits();
    }

    fn enforce_limits(&mut self) {
        while self.lines.len() > self.max_lines {
            if let Some(removed) = self.lines.pop_front() {
                self.bytes = self.bytes.saturating_sub(removed.len());
                self.truncated = true;
            }
        }
        while self.bytes > self.max_bytes {
            if self.lines.len() > 1 {
                if let Some(removed) = self.lines.pop_front() {
                    self.bytes = self.bytes.saturating_sub(removed.len());
                    self.truncated = true;
                }
            } else if let Some(only) = self.lines.front_mut() {
                let excess = only.len() - self.max_bytes;
                let cut = only.ceil_char_boundary(excess);
                only.drain(..cut);
                self.bytes = only.len();
                self.truncated = true;
                break;
            } else {
                break;
            }
        }
    }

    pub(crate) fn snapshot(&self) -> String {
        if self.lines.is_empty() {
            return String::new();
        }
        let mut out = String::with_capacity(
            self.bytes
                + self.lines.len()
                + usize::from(self.truncated) * STDERR_TRUNCATED_BANNER.len(),
        );
        if self.truncated {
            out.push_str(STDERR_TRUNCATED_BANNER);
        }
        for (i, line) in self.lines.iter().enumerate() {
            if i > 0 {
                out.push('\n');
            }
            out.push_str(line);
        }
        out
    }
}

fn drain_valid_utf8(pending: &mut Vec<u8>) -> String {
    let mut out = String::new();
    loop {
        match std::str::from_utf8(pending) {
            Ok(valid) => {
                out.push_str(valid);
                pending.clear();
                break;
            }
            Err(error) => {
                let valid_len = error.valid_up_to();
                if valid_len > 0 {
                    out.push_str(std::str::from_utf8(&pending[..valid_len]).unwrap());
                }
                match error.error_len() {
                    Some(invalid_len) => {
                        out.push('\u{FFFD}');
                        pending.drain(..valid_len + invalid_len);
                    }
                    None => {
                        pending.drain(..valid_len);
                        break;
                    }
                }
            }
        }
    }
    out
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
        let mut child = platform::agent_command(program)
            .args(args)
            .current_dir(cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|error| format!("start ACP agent {program}: {error}"))?;
        let pid = child.id();
        let stdin = child.stdin.take().expect("piped agent stdin");
        let stdout = child.stdout.take().expect("piped agent stdout");
        let stderr = child.stderr.take().expect("piped agent stderr");
        let (event_sender, events) = mpsc::channel();
        let client = Self {
            connection: Arc::new(Connection {
                session: Mutex::new(Some(session)),
                child: Mutex::new(Some(child)),
                stderr: Mutex::new(StderrState {
                    buffer: StderrBuffer::new(),
                    closed: false,
                }),
                stderr_done: Condvar::new(),
                stdout_closed: Mutex::new(false),
                stdout_done: Condvar::new(),
                stopping: AtomicBool::new(false),
                events: event_sender,
                wake: Box::new(wake),
            }),
            events,
        };

        let connection = Arc::downgrade(&client.connection);
        thread::Builder::new()
            .name("acp-stderr".into())
            .spawn(move || Connection::read_stderr(connection, stderr))
            .map_err(|error| format!("start ACP stderr reader: {error}"))?;
        let connection = Arc::downgrade(&client.connection);
        thread::Builder::new()
            .name("acp-stdout".into())
            .spawn(move || {
                Connection::read(connection.clone(), stdout);
                if let Some(connection) = connection.upgrade() {
                    *connection.stdout_closed.lock().unwrap() = true;
                    connection.stdout_done.notify_all();
                }
            })
            .map_err(|error| format!("start ACP reader: {error}"))?;
        let connection = Arc::downgrade(&client.connection);
        thread::Builder::new()
            .name("acp-stdin".into())
            .spawn(move || Connection::write(connection, stdin, writes))
            .map_err(|error| format!("start ACP writer: {error}"))?;
        let connection = Arc::downgrade(&client.connection);
        thread::Builder::new()
            .name("acp-exit".into())
            .spawn(move || {
                if platform::wait_for_agent_exit(pid, true)
                    && let Some(connection) = connection.upgrade()
                {
                    connection.wait_stdout();
                    connection.fail_on_exit("ACP agent exited".into());
                }
            })
            .map_err(|error| format!("start ACP exit monitor: {error}"))?;
        Ok(client)
    }

    pub fn stop_and_drain(&mut self) -> impl Iterator<Item = Event> + '_ {
        // Stop the producer first, then let the reader finish any buffered lines.
        self.connection.stopping.store(true, Ordering::SeqCst);
        self.connection.reap();
        self.connection.wait_stdout();
        self.connection.session.lock().unwrap().take();
        self.events.try_iter()
    }

    /// Returns the next queued event without waiting for the agent.
    pub fn receive(&self) -> Option<Event> {
        self.events.try_recv().ok()
    }

    /// Returns a bounded snapshot of stderr captured from the agent subprocess.
    pub fn stderr(&self) -> String {
        self.connection.stderr.lock().unwrap().buffer.snapshot()
    }

    #[cfg(test)]
    pub fn prompt_capabilities(&self) -> PromptCapabilities {
        self.connection
            .session
            .lock()
            .unwrap()
            .as_ref()
            .map_or_else(PromptCapabilities::default, Session::prompt_capabilities)
    }

    #[cfg(test)]
    pub fn prompt(&mut self, text: &str) -> Result<(), String> {
        self.prompt_parts(&[PromptPart::Text(text.to_owned())])
            .map_err(|e| e.to_string())
    }

    pub fn prompt_parts(&mut self, parts: &[PromptPart]) -> Result<(), PromptError> {
        // Capabilities are fixed at initialization. Avoid holding the reader's
        // lock while opening files or encoding image data.
        let capabilities = self
            .connection
            .session
            .lock()
            .unwrap()
            .as_ref()
            .ok_or_else(|| PromptError::Closed("ACP connection is closed".into()))?
            .prompt_capabilities();
        let blocks = encode_prompt_blocks(parts, capabilities).map_err(PromptError::Rejected)?;
        self.connection
            .session
            .lock()
            .unwrap()
            .as_mut()
            .ok_or_else(|| PromptError::Closed("ACP connection is closed".into()))?
            .send_prompt(blocks)
    }

    pub fn cancel(&mut self) -> Result<(), String> {
        self.connection.command(Session::cancel)
    }

    /// Selects a supplied option, or dismisses the request with `None`.
    pub fn answer(&mut self, id: Value, option: Option<&str>) -> Result<(), String> {
        self.connection
            .command(|session| session.answer(&id, option))
    }

    pub fn set_config_option(&mut self, config_id: &str, value: &str) -> Result<(), String> {
        self.connection
            .command(|session| session.set_config_option(config_id, value))
    }

    pub fn set_mode(&mut self, mode_id: &str) -> Result<(), String> {
        self.connection.command(|session| session.set_mode(mode_id))
    }

    pub fn set_model(&mut self, model_id: &str) -> Result<(), String> {
        self.connection
            .command(|session| session.set_model(model_id))
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        self.connection.session.lock().unwrap().take();
        self.connection.reap();
    }
}

// A pipe can close just before the process becomes waitable. Prefer its
// exit status over a generic EOF or broken pipe diagnostic.
fn agent_exit_message(child: &Mutex<Option<Child>>, fallback: String) -> String {
    let deadline = Instant::now() + Duration::from_millis(50);
    loop {
        {
            let mut guard = child.lock().unwrap();
            let Some(agent) = guard.as_ref() else { break };
            if platform::wait_for_agent_exit(agent.id(), false) {
                let mut agent = guard.take().unwrap();
                if let Ok(status) = platform::reap_agent(&mut agent) {
                    return format!("ACP agent exited ({status})");
                }
                break;
            }
        }
        if Instant::now() >= deadline {
            break;
        }
        thread::sleep(Duration::from_millis(5));
    }
    fallback
}

struct StderrState {
    buffer: StderrBuffer,
    closed: bool,
}

struct Connection {
    // Serialize state changes and writes to the outgoing queue. Pipe I/O and wake callbacks
    // happen outside this lock, so neither can hold up the UI's commands.
    session: Mutex<Option<Session>>,
    child: Mutex<Option<Child>>,
    stderr: Mutex<StderrState>,
    stderr_done: Condvar,
    stdout_closed: Mutex<bool>,
    stdout_done: Condvar,
    stopping: AtomicBool,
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

    fn push_stderr(&self, text: &str) {
        self.stderr.lock().unwrap().buffer.push(text);
    }

    fn finish_stderr(&self) {
        let mut state = self.stderr.lock().unwrap();
        state.closed = true;
        self.stderr_done.notify_all();
    }

    fn wait_stderr(&self, timeout: Duration) {
        let deadline = Instant::now() + timeout;
        let mut state = self.stderr.lock().unwrap();
        while !state.closed {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                break;
            }
            let (next, result) = self.stderr_done.wait_timeout(state, remaining).unwrap();
            state = next;
            if result.timed_out() {
                break;
            }
        }
    }

    fn wait_stdout(&self) {
        let _ = self
            .stdout_done
            .wait_timeout_while(
                self.stdout_closed.lock().unwrap(),
                Duration::from_millis(150),
                |closed| !*closed,
            )
            .unwrap();
    }

    fn fail_on_exit(&self, fallback: String) {
        self.fail(|| agent_exit_message(&self.child, fallback));
    }

    fn read_stderr(connection: Weak<Self>, mut stderr: ChildStderr) {
        let mut chunk = [0u8; 4096];
        let mut pending_utf8 = Vec::new();
        loop {
            let read = stderr.read(&mut chunk);
            let Some(connection) = connection.upgrade() else {
                break;
            };
            match read {
                Ok(0) | Err(_) => {
                    if !pending_utf8.is_empty() {
                        let tail = String::from_utf8_lossy(&pending_utf8);
                        connection.push_stderr(&tail);
                        pending_utf8.clear();
                    }
                    connection.finish_stderr();
                    break;
                }
                Ok(n) => {
                    pending_utf8.extend_from_slice(&chunk[..n]);
                    let text = drain_valid_utf8(&mut pending_utf8);
                    if !text.is_empty() {
                        connection.push_stderr(&text);
                    }
                }
            }
        }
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
                    connection.fail_on_exit("ACP agent closed stdout".into());
                    break;
                }
                Ok(_) => match serde_json::from_str(&line) {
                    Ok(message) => {
                        if !connection.message(message) {
                            break;
                        }
                    }
                    Err(error) => {
                        connection.fail(|| format!("invalid ACP message: {error}"));
                        break;
                    }
                },
                Err(error) => {
                    connection.fail(|| format!("read ACP stdout: {error}"));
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
        let result = session.message(&message, &mut events);
        let wake = !events.is_empty();
        // Publish the batch before stop_and_drain can close the session.
        for event in events {
            let _ = self.events.send(event);
        }
        drop(state);
        if let Err(error) = result {
            self.fail(|| error);
            return false;
        }
        if wake && !self.stopping.load(Ordering::SeqCst) {
            (self.wake)();
        }
        true
    }

    fn write(connection: Weak<Self>, mut stdin: ChildStdin, writes: mpsc::Receiver<Value>) {
        for message in writes {
            let mut line = message.to_string();
            line.push('\n');
            if let Err(error) = stdin.write_all(line.as_bytes()) {
                if let Some(connection) = connection.upgrade() {
                    connection.wait_stdout();
                    connection.fail_on_exit(format!("write ACP stdin: {error}"));
                }
                break;
            }
        }
    }

    // Only the first of EOF, a write failure or the exit monitor collects the
    // status and reports failure. Keep pipe waits outside the session lock.
    fn fail(&self, error: impl FnOnce() -> String) {
        let mut state = self.session.lock().unwrap();
        if state.take().is_some() {
            drop(state);
            if self.stopping.load(Ordering::SeqCst) {
                return;
            }
            let error = error();
            self.reap();
            self.wait_stderr(Duration::from_millis(100));
            let _ = self.events.send(Event::Failed(error));
            (self.wake)();
        }
    }

    fn reap(&self) {
        if let Some(mut child) = self.child.lock().unwrap().take() {
            let _ = platform::reap_agent(&mut child);
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProbeInfo {
    pub protocol_version: i64,
    pub agent_name: Option<String>,
    pub agent_version: Option<String>,
    pub can_resume: bool,
    pub prompt_capabilities: PromptCapabilities,
}

impl ProbeInfo {
    pub fn summary(&self) -> String {
        let mut parts = vec![format!("ACP v{}", self.protocol_version)];
        if let Some(name) = self.agent_name.as_deref().filter(|s| !s.is_empty()) {
            match self.agent_version.as_deref().filter(|s| !s.is_empty()) {
                Some(ver) => parts.push(format!("{name} {ver}")),
                None => parts.push(name.to_owned()),
            }
        }
        if self.can_resume {
            parts.push("resume".into());
        }
        if self.prompt_capabilities.image {
            parts.push("images".into());
        }
        format!("Connected ({})", parts.join(", "))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProbeError {
    pub message: String,
    pub stderr: String,
}

struct ProbeState {
    child: Mutex<Option<Child>>,
    stderr: Mutex<StderrState>,
    stderr_done: Condvar,
    cancelled: AtomicBool,
}

impl ProbeState {
    fn push_stderr(&self, text: &str) {
        self.stderr.lock().unwrap().buffer.push(text);
    }

    fn finish_stderr(&self) {
        let mut state = self.stderr.lock().unwrap();
        state.closed = true;
        self.stderr_done.notify_all();
    }

    fn wait_stderr(&self, timeout: Duration) {
        let deadline = Instant::now() + timeout;
        let mut state = self.stderr.lock().unwrap();
        while !state.closed {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                break;
            }
            let (next, result) = self.stderr_done.wait_timeout(state, remaining).unwrap();
            state = next;
            if result.timed_out() {
                break;
            }
        }
    }

    fn stderr_snapshot(&self) -> String {
        self.stderr.lock().unwrap().buffer.snapshot()
    }

    fn reap(&self) {
        if let Some(mut child) = self.child.lock().unwrap().take() {
            let _ = platform::reap_agent(&mut child);
        }
    }
}

/// Non-blocking ACP `initialize` probe against a harmless temporary working directory.
/// Dropping the handle cancels any in-flight probe and reaps its child process immediately.
pub struct AgentProbe {
    state: Arc<ProbeState>,
    result: mpsc::Receiver<Result<ProbeInfo, ProbeError>>,
}

impl AgentProbe {
    pub fn start(
        program: String,
        args: Vec<String>,
        timeout: Duration,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> Self {
        let state = Arc::new(ProbeState {
            child: Mutex::new(None),
            stderr: Mutex::new(StderrState {
                buffer: StderrBuffer::new(),
                closed: false,
            }),
            stderr_done: Condvar::new(),
            cancelled: AtomicBool::new(false),
        });
        let (result_tx, result_rx) = mpsc::channel();
        let worker_state = Arc::clone(&state);
        let _ = thread::Builder::new()
            .name("acp-probe".into())
            .spawn(move || {
                let outcome = run_probe(&worker_state, &program, &args, timeout);
                worker_state.reap();
                if !worker_state.cancelled.load(Ordering::SeqCst) {
                    let _ = result_tx.send(outcome);
                    wake();
                }
            });
        Self {
            state,
            result: result_rx,
        }
    }

    pub fn try_recv(&self) -> Option<Result<ProbeInfo, ProbeError>> {
        self.result.try_recv().ok()
    }
}

impl Drop for AgentProbe {
    fn drop(&mut self) {
        self.state.cancelled.store(true, Ordering::SeqCst);
        self.state.reap();
    }
}

fn parse_probe_response(message: &Value) -> Result<Option<ProbeInfo>, String> {
    if message["jsonrpc"] != "2.0" {
        return Err("ACP agent sent a message without JSON-RPC 2.0 framing".into());
    }
    if message.get("method").is_some() {
        return Ok(None);
    }
    if message["id"].as_i64() != Some(1) {
        return Ok(None);
    }
    let result = session::rpc_result(message, "initialize")?;
    let protocol_version = result["protocolVersion"].as_i64().ok_or_else(|| {
        format!(
            "unsupported ACP protocol version {}",
            result["protocolVersion"]
        )
    })?;
    if protocol_version != 1 {
        return Err(format!(
            "unsupported ACP protocol version {protocol_version}"
        ));
    }
    let agent_info = result.get("agentInfo");
    let agent_name = agent_info
        .and_then(|info| info.get("name"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let agent_version = agent_info
        .and_then(|info| info.get("version"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let caps = &result["agentCapabilities"];
    let can_resume =
        caps["sessionCapabilities"]["resume"].is_object() || caps["loadSession"] == true;
    let prompt_capabilities =
        session::parse_prompt_capabilities(result).unwrap_or_else(PromptCapabilities::default);
    Ok(Some(ProbeInfo {
        protocol_version,
        agent_name,
        agent_version,
        can_resume,
        prompt_capabilities,
    }))
}

fn run_probe(
    state: &Arc<ProbeState>,
    program: &str,
    args: &[String],
    timeout: Duration,
) -> Result<ProbeInfo, ProbeError> {
    let temp_dir = tempfile::tempdir().map_err(|error| ProbeError {
        message: format!("create probe working directory: {error}"),
        stderr: String::new(),
    })?;
    if state.cancelled.load(Ordering::SeqCst) {
        return Err(ProbeError {
            message: "Connection test cancelled".into(),
            stderr: String::new(),
        });
    }
    let mut child = platform::agent_command(program)
        .args(args)
        .current_dir(temp_dir.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| ProbeError {
            message: format!("Failed to start {program}: {error}"),
            stderr: String::new(),
        })?;
    let mut stdin = child.stdin.take().expect("piped probe stdin");
    let stdout = child.stdout.take().expect("piped probe stdout");
    let stderr = child.stderr.take().expect("piped probe stderr");
    {
        let mut guard = state.child.lock().unwrap();
        if state.cancelled.load(Ordering::SeqCst) {
            let _ = platform::reap_agent(&mut child);
            return Err(ProbeError {
                message: "Connection test cancelled".into(),
                stderr: String::new(),
            });
        }
        *guard = Some(child);
    }

    let stderr_state = Arc::clone(state);
    let _ = thread::Builder::new()
        .name("acp-probe-stderr".into())
        .spawn(move || {
            let mut stderr = stderr;
            let mut chunk = [0u8; 4096];
            let mut pending_utf8 = Vec::new();
            loop {
                match stderr.read(&mut chunk) {
                    Ok(0) | Err(_) => {
                        if !pending_utf8.is_empty() {
                            let tail = String::from_utf8_lossy(&pending_utf8);
                            stderr_state.push_stderr(&tail);
                        }
                        stderr_state.finish_stderr();
                        break;
                    }
                    Ok(n) => {
                        pending_utf8.extend_from_slice(&chunk[..n]);
                        let text = drain_valid_utf8(&mut pending_utf8);
                        if !text.is_empty() {
                            stderr_state.push_stderr(&text);
                        }
                    }
                }
            }
        });

    let init_request = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "protocolVersion": 1,
            "clientCapabilities": {},
        },
    });
    let mut line = init_request.to_string();
    line.push('\n');
    if let Err(error) = stdin
        .write_all(line.as_bytes())
        .and_then(|()| stdin.flush())
    {
        let message = agent_exit_message(
            &state.child,
            format!("Failed to send ACP initialize: {error}"),
        );
        state.reap();
        state.wait_stderr(Duration::from_millis(150));
        return Err(ProbeError {
            message,
            stderr: state.stderr_snapshot(),
        });
    }

    let (io_tx, io_rx) = mpsc::channel::<Result<ProbeInfo, String>>();
    let reader_state = Arc::clone(state);
    let _ = thread::Builder::new()
        .name("acp-probe-stdout".into())
        .spawn(move || {
            let mut stdout = BufReader::new(stdout);
            let mut line = String::new();
            loop {
                line.clear();
                match stdout
                    .by_ref()
                    .take(MAX_PROBE_LINE_BYTES as u64 + 1)
                    .read_line(&mut line)
                {
                    Ok(n) if n > MAX_PROBE_LINE_BYTES => {
                        let _ = io_tx.send(Err(format!(
                            "ACP probe line exceeds {MAX_PROBE_LINE_BYTES} bytes"
                        )));
                        break;
                    }
                    Ok(0) => {
                        reader_state.wait_stderr(Duration::from_millis(150));
                        let message = agent_exit_message(
                            &reader_state.child,
                            "ACP agent closed stdout before responding".into(),
                        );
                        let _ = io_tx.send(Err(message));
                        break;
                    }
                    Ok(_) => {
                        if line.trim().is_empty() {
                            continue;
                        }
                        match serde_json::from_str::<Value>(&line) {
                            Ok(msg) => match parse_probe_response(&msg) {
                                Ok(Some(info)) => {
                                    let _ = io_tx.send(Ok(info));
                                    break;
                                }
                                Ok(None) => {}
                                Err(err) => {
                                    let _ = io_tx.send(Err(err));
                                    break;
                                }
                            },
                            Err(error) => {
                                let _ = io_tx.send(Err(format!("invalid ACP message: {error}")));
                                break;
                            }
                        }
                    }
                    Err(error) => {
                        let _ = io_tx.send(Err(format!("read ACP stdout: {error}")));
                        break;
                    }
                }
            }
        });

    let outcome = match io_rx.recv_timeout(timeout) {
        Ok(Ok(info)) => Ok(info),
        Ok(Err(message)) => {
            state.reap();
            state.wait_stderr(Duration::from_millis(100));
            Err(ProbeError {
                message,
                stderr: state.stderr_snapshot(),
            })
        }
        Err(mpsc::RecvTimeoutError::Timeout) => {
            state.reap();
            state.wait_stderr(Duration::from_millis(100));
            let secs = timeout.as_secs_f32();
            let timeout_label = if (secs - secs.round()).abs() < 0.05 && secs >= 1.0 {
                format!("{}s", secs.round() as u64)
            } else {
                format!("{secs:.1}s")
            };
            Err(ProbeError {
                message: format!("Timed out after {timeout_label} waiting for ACP initialize"),
                stderr: state.stderr_snapshot(),
            })
        }
        Err(mpsc::RecvTimeoutError::Disconnected) => {
            state.reap();
            state.wait_stderr(Duration::from_millis(100));
            Err(ProbeError {
                message: "ACP connection probe aborted".into(),
                stderr: state.stderr_snapshot(),
            })
        }
    };
    drop(stdin);
    state.reap();
    outcome
}

pub fn encode_base64(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((triple >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3f) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((triple >> 6) & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(triple & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

pub fn path_to_file_uri(path: &Path) -> String {
    let abs = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    let raw = abs.to_string_lossy();
    let mut uri = String::with_capacity(raw.len() + 16);
    uri.push_str("file://");
    if !raw.starts_with('/') {
        uri.push('/');
    }
    for byte in raw.as_bytes() {
        let keep = matches!(
            byte,
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' | b'/'
        );
        if keep {
            uri.push(*byte as char);
        } else {
            use std::fmt::Write as _;
            let _ = write!(&mut uri, "%{byte:02X}");
        }
    }
    uri
}

pub fn infer_mime_type(path: &Path) -> Option<&'static str> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    match ext.as_str() {
        "png" => Some("image/png"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        "gif" => Some("image/gif"),
        "webp" => Some("image/webp"),
        "bmp" => Some("image/bmp"),
        "avif" => Some("image/avif"),
        "svg" => Some("image/svg+xml"),
        "rs" => Some("text/x-rust"),
        "py" => Some("text/x-python"),
        "js" | "mjs" | "cjs" => Some("text/javascript"),
        "ts" | "tsx" => Some("text/typescript"),
        "jsx" => Some("text/jsx"),
        "json" => Some("application/json"),
        "toml" => Some("application/toml"),
        "yaml" | "yml" => Some("application/yaml"),
        "md" | "markdown" => Some("text/markdown"),
        "html" | "htm" => Some("text/html"),
        "css" => Some("text/css"),
        "xml" => Some("application/xml"),
        "sh" | "bash" | "zsh" => Some("text/x-shellscript"),
        "c" | "h" => Some("text/x-c"),
        "cc" | "cpp" | "cxx" | "hpp" => Some("text/x-c++"),
        "go" => Some("text/x-go"),
        "java" => Some("text/x-java"),
        "sql" => Some("application/sql"),
        "txt" | "log" | "csv" | "ini" | "cfg" | "conf" | "env" => Some("text/plain"),
        "pdf" => Some("application/pdf"),
        _ => None,
    }
}

pub fn is_image_mime(mime: &str) -> bool {
    matches!(
        mime,
        "image/png" | "image/jpeg" | "image/gif" | "image/webp" | "image/bmp" | "image/avif"
    )
}

pub fn is_image_path(path: &Path) -> bool {
    infer_mime_type(path).is_some_and(is_image_mime)
}

pub fn format_byte_size(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{} KB", bytes.div_ceil(1024))
    } else {
        let mb = bytes as f64 / (1024.0 * 1024.0);
        format!("{mb:.1} MB")
    }
}

fn read_bounded_bytes(path: &Path, limit: usize) -> Result<Vec<u8>, String> {
    let file = fs::File::open(path).map_err(|e| format!("Cannot read {}: {e}", path.display()))?;
    let mut buf = Vec::new();
    file.take((limit + 1) as u64)
        .read_to_end(&mut buf)
        .map_err(|e| format!("Cannot read {}: {e}", path.display()))?;
    Ok(buf)
}

fn resource_link_block(
    uri: String,
    name: &str,
    mime_type: Option<&str>,
    description: Option<String>,
) -> Value {
    let mut obj = serde_json::Map::new();
    obj.insert("type".into(), json!("resource_link"));
    obj.insert("uri".into(), json!(uri));
    obj.insert("name".into(), json!(name));
    if let Some(mime) = mime_type {
        obj.insert("mimeType".into(), json!(mime));
    }
    if let Some(desc) = description {
        obj.insert("description".into(), json!(desc));
    }
    Value::Object(obj)
}

pub fn encode_prompt_blocks(
    parts: &[PromptPart],
    capabilities: PromptCapabilities,
) -> Result<Vec<Value>, String> {
    let mut blocks = Vec::new();
    let mut total_embedded = 0usize;

    for part in parts {
        match part {
            PromptPart::Text(text) => {
                if !text.is_empty() {
                    blocks.push(json!({ "type": "text", "text": text }));
                }
            }
            PromptPart::Image {
                name,
                mime_type,
                data,
                uri,
            } => {
                if !capabilities.image {
                    return Err(format!(
                        "This agent does not advertise image prompt support ({name}). Remove the image to send."
                    ));
                }
                if data.is_empty() {
                    return Err(format!("Image attachment {name} is empty."));
                }
                if data.len() > MAX_IMAGE_ATTACHMENT_BYTES {
                    return Err(format!(
                        "Image attachment {name} ({}) exceeds the {} limit.",
                        format_byte_size(data.len() as u64),
                        format_byte_size(MAX_IMAGE_ATTACHMENT_BYTES as u64),
                    ));
                }
                let mut obj = serde_json::Map::new();
                obj.insert("type".into(), json!("image"));
                obj.insert("data".into(), json!(encode_base64(data)));
                obj.insert("mimeType".into(), json!(mime_type));
                if let Some(uri) = uri {
                    obj.insert("uri".into(), json!(uri));
                }
                blocks.push(Value::Object(obj));
            }
            PromptPart::File {
                path,
                name,
                mime_type,
            } => {
                let meta = fs::metadata(path)
                    .map_err(|e| format!("Cannot read attached file {name}: {e}"))?;
                let abs = path.canonicalize().unwrap_or_else(|_| path.clone());
                let uri = path_to_file_uri(&abs);
                let mime = mime_type.as_deref().or_else(|| infer_mime_type(&abs));

                if meta.is_dir() {
                    blocks.push(resource_link_block(
                        uri,
                        name,
                        None,
                        Some("Directory".into()),
                    ));
                    continue;
                }

                if !meta.is_file() {
                    return Err(format!("Attachment {name} is not a regular file."));
                }
                let size = meta.len();
                if capabilities.embedded_context {
                    let remaining = MAX_TOTAL_EMBEDDED_BYTES.saturating_sub(total_embedded);
                    let file_cap = MAX_EMBEDDED_TEXT_BYTES.min(remaining);
                    if size <= file_cap as u64 {
                        let bytes = read_bounded_bytes(&abs, file_cap)?;
                        if bytes.len() <= file_cap && !bytes.contains(&0) {
                            if let Ok(text) = String::from_utf8(bytes) {
                                total_embedded += text.len();
                                blocks.push(json!({
                                    "type": "resource",
                                    "resource": {
                                        "uri": uri,
                                        "mimeType": mime.unwrap_or("text/plain"),
                                        "text": text,
                                    }
                                }));
                                continue;
                            }
                        }
                        let desc = if size > file_cap as u64 {
                            format!(
                                "Exceeds inline limit ({}); referenced by path",
                                format_byte_size(size)
                            )
                        } else {
                            format!(
                                "Binary file ({}); referenced by path",
                                format_byte_size(size)
                            )
                        };
                        blocks.push(resource_link_block(uri, name, mime, Some(desc)));
                    } else {
                        let desc = format!(
                            "Exceeds inline limit ({}); referenced by path",
                            format_byte_size(size)
                        );
                        blocks.push(resource_link_block(uri, name, mime, Some(desc)));
                    }
                } else {
                    blocks.push(resource_link_block(uri, name, mime, None));
                }
            }
        }
    }

    if blocks.is_empty() {
        return Err("Enter a prompt or attach a file".into());
    }
    Ok(blocks)
}
