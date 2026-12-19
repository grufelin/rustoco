use serde::Deserialize;
use serde_json::Value;

/// Normalized conversation item kind from the recording format.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ItemKind {
    User,
    Assistant,
    Reasoning,
    Command,
    Edit,
    Tool,
    Tasks,
    Attention,
    Metadata,
}

impl ItemKind {
    pub fn from_wire(raw: &str) -> Self {
        match raw {
            "user" => Self::User,
            "assistant" => Self::Assistant,
            "reasoning" => Self::Reasoning,
            "command" => Self::Command,
            "edit" => Self::Edit,
            "tool" => Self::Tool,
            "tasks" => Self::Tasks,
            "attention" => Self::Attention,
            _ => Self::Metadata,
        }
    }

    pub fn is_tool(self) -> bool {
        matches!(self, Self::Command | Self::Edit | Self::Tool)
    }

    pub fn is_work(self, group_tasks: bool) -> bool {
        self.is_tool() || self == Self::Reasoning || (group_tasks && self == Self::Tasks)
    }
}

/// Supplied execution status preserved without fabricating completion or success.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum ExecutionStatus {
    Pending,
    Running,
    Paused,
    Completed,
    Failed,
    Cancelled,
    Unknown(String),
}

impl ExecutionStatus {
    pub fn from_wire(raw: &str) -> Self {
        match raw {
            "pending" | "ready" => Self::Pending,
            "running" | "in_progress" | "inProgress" => Self::Running,
            "paused" => Self::Paused,
            "completed" => Self::Completed,
            "failed" => Self::Failed,
            "cancelled" | "interrupted" => Self::Cancelled,
            "unknown" | "" => Self::Unknown("unknown".to_owned()),
            other => Self::Unknown(other.to_owned()),
        }
    }

    pub fn is_active(&self) -> bool {
        matches!(self, Self::Pending | Self::Running | Self::Paused)
    }

    pub fn is_terminal(&self) -> bool {
        !self.is_active()
    }

    pub fn label(&self) -> &str {
        match self {
            Self::Pending => "Pending",
            Self::Running => "Running",
            Self::Paused => "Paused",
            Self::Completed => "Completed",
            Self::Failed => "Failed",
            Self::Cancelled => "Cancelled",
            Self::Unknown(_) => "Unknown",
        }
    }
}

/// One step in a `TasksActivity` snapshot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TaskStep {
    pub text: String,
    pub status: ExecutionStatus,
}

/// Normalized retained record for one message or activity inside a response.
#[derive(Clone, Debug, PartialEq)]
pub struct ConversationItem {
    pub id: String,
    pub source_id: String,
    pub source_type: String,
    pub kind: ItemKind,
    pub title: String,
    pub text: String,
    pub status: ExecutionStatus,
    pub failure: bool,
    pub exit_code: Option<i64>,
    pub paths: Vec<String>,
    pub command_title: String,
    pub steps: Vec<TaskStep>,
    pub updated: u64,
    /// Present only when a non-metadata snapshot (e.g. a unit test) supplies inline input.
    pub inline_input: Option<String>,
    /// Present only when a non-metadata snapshot (e.g. a unit test) supplies inline output.
    pub inline_output: Option<String>,
}

impl ConversationItem {
    /// Failure evidence overrides a nominal `completed` lifecycle state.
    pub fn is_failed(&self) -> bool {
        self.status == ExecutionStatus::Failed
            || self.failure
            || self.exit_code.is_some_and(|code| code != 0)
    }

    pub fn is_successful(&self) -> bool {
        self.status == ExecutionStatus::Completed && !self.is_failed()
    }

    pub fn effective_status(&self) -> ExecutionStatus {
        if self.is_failed() && self.status == ExecutionStatus::Completed {
            ExecutionStatus::Failed
        } else {
            self.status.clone()
        }
    }

    pub fn display_command(&self) -> &str {
        if !self.command_title.is_empty() {
            &self.command_title
        } else if let Some(input) = &self.inline_input {
            input
        } else {
            &self.title
        }
    }
}

/// One response boundary and its retained ordered records.
#[derive(Clone, Debug, PartialEq)]
pub struct ResponseRecord {
    pub id: String,
    pub status: ExecutionStatus,
    pub final_id: Option<String>,
    pub duration_secs: Option<f64>,
    pub items: Vec<ConversationItem>,
}

impl ResponseRecord {
    pub fn is_settled(&self) -> bool {
        self.status.is_terminal()
    }
}

/// Canonical retained snapshot of one thread.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ThreadSnapshot {
    pub thread_id: Option<String>,
    pub responses: Vec<ResponseRecord>,
}

/// Sidebar entry supplied by the recording catalogue.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct CaseChoice {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub dynamic: bool,
    #[serde(default)]
    pub running: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Section {
    #[default]
    Patterns,
    Replay,
    Stress,
}

impl Section {
    pub const ALL: [Self; 3] = [Self::Patterns, Self::Replay, Self::Stress];

    pub const fn wire(self) -> &'static str {
        match self {
            Self::Patterns => "patterns",
            Self::Replay => "replay",
            Self::Stress => "stress",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Patterns => "Patterns",
            Self::Replay => "Replay",
            Self::Stress => "Stress",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PlaybackState {
    #[default]
    Ready,
    Running,
    Paused,
    Completed,
    Stopped,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
pub struct PlaybackProgress {
    pub state: PlaybackState,
    pub cursor: u64,
    pub total: u64,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(default)]
pub struct PlaybackSnapshot {
    pub progress: PlaybackProgress,
    pub speed: f64,
    pub speeds: Vec<f64>,
    pub population_count: usize,
    pub population_counts: Vec<usize>,
}

impl Default for PlaybackSnapshot {
    fn default() -> Self {
        Self {
            progress: PlaybackProgress::default(),
            speed: 1.0,
            speeds: Vec::new(),
            population_count: 10,
            population_counts: Vec::new(),
        }
    }
}

/// Snapshot payload published by the simulator.
#[derive(Clone, Debug, Default)]
pub struct BridgeSnapshot {
    pub schema_version: u32,
    pub fixture_id: String,
    pub section: Section,
    pub selected: Option<String>,
    pub title: String,
    pub patterns: Vec<CaseChoice>,
    pub replays: Vec<CaseChoice>,
    pub threads: Vec<CaseChoice>,
    pub stress_preparing: bool,
    pub playback: PlaybackSnapshot,
    pub run_revision: u64,
    pub command_id: Option<u64>,
    pub snapshot: ThreadSnapshot,
}

// --- Wire deserialization from the simulator ---

#[derive(Deserialize)]
struct WireEnvelope {
    schema_version: u32,
    fixture_id: String,
    section: Section,
    selected: Option<String>,
    #[serde(default)]
    title: String,
    #[serde(default)]
    patterns: Vec<CaseChoice>,
    #[serde(default)]
    replays: Vec<CaseChoice>,
    #[serde(default)]
    threads: Vec<CaseChoice>,
    #[serde(default)]
    stress_preparing: bool,
    #[serde(flatten)]
    playback: PlaybackSnapshot,
    #[serde(default)]
    run_revision: u64,
    command_id: Option<u64>,
    snapshot: WireSnapshot,
}

#[derive(Deserialize)]
struct WireSnapshot {
    thread_id: Option<String>,
    #[serde(default)]
    responses: Vec<WireResponse>,
}

#[derive(Deserialize)]
struct WireResponse {
    id: String,
    #[serde(default)]
    status: String,
    #[serde(rename = "final")]
    final_id: Option<String>,
    duration: Option<f64>,
    #[serde(default)]
    items: Vec<WireItem>,
}

#[derive(Deserialize)]
struct WireStep {
    #[serde(default)]
    text: String,
    #[serde(default)]
    status: String,
}

#[derive(Deserialize)]
struct WireItem {
    id: String,
    #[serde(default)]
    source_id: String,
    #[serde(default)]
    source_type: String,
    #[serde(default)]
    kind: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    text: String,
    #[serde(default)]
    status: String,
    #[serde(default)]
    failure: bool,
    #[serde(rename = "exitCode")]
    exit_code: Option<i64>,
    #[serde(default)]
    paths: Vec<String>,
    #[serde(default)]
    command_title: String,
    #[serde(default)]
    steps: Vec<WireStep>,
    #[serde(default)]
    updated: u64,
    input: Option<Value>,
    output: Option<Value>,
}

fn json_value_to_literal(value: Value) -> String {
    match value {
        Value::String(s) => s,
        other => serde_json::to_string_pretty(&other).unwrap_or_default(),
    }
}

impl BridgeSnapshot {
    pub fn from_json_line(line: &str) -> Result<Self, serde_json::Error> {
        let env: WireEnvelope = serde_json::from_str(line)?;
        Ok(Self::from_wire(env))
    }

    pub(crate) fn from_json_value(value: Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value(value).map(Self::from_wire)
    }

    fn from_wire(env: WireEnvelope) -> Self {
        let responses = env
            .snapshot
            .responses
            .into_iter()
            .map(|r| ResponseRecord {
                id: r.id,
                status: ExecutionStatus::from_wire(&r.status),
                final_id: r.final_id,
                duration_secs: r.duration,
                items: r
                    .items
                    .into_iter()
                    .map(|item| {
                        let inline_input = item.input.map(json_value_to_literal);
                        let inline_output = item.output.map(json_value_to_literal);
                        ConversationItem {
                            id: item.id,
                            source_id: item.source_id,
                            source_type: item.source_type,
                            kind: ItemKind::from_wire(&item.kind),
                            title: item.title,
                            text: item.text,
                            status: ExecutionStatus::from_wire(&item.status),
                            failure: item.failure,
                            exit_code: item.exit_code,
                            paths: item.paths,
                            command_title: item.command_title,
                            steps: item
                                .steps
                                .into_iter()
                                .map(|s| TaskStep {
                                    text: s.text,
                                    status: ExecutionStatus::from_wire(&s.status),
                                })
                                .collect(),
                            updated: item.updated,
                            inline_input,
                            inline_output,
                        }
                    })
                    .collect(),
            })
            .collect();

        Self {
            schema_version: env.schema_version,
            fixture_id: env.fixture_id,
            section: env.section,
            selected: env.selected,
            title: env.title,
            patterns: env.patterns,
            replays: env.replays,
            threads: env.threads,
            stress_preparing: env.stress_preparing,
            playback: env.playback,
            run_revision: env.run_revision,
            command_id: env.command_id,
            snapshot: ThreadSnapshot {
                thread_id: env.snapshot.thread_id,
                responses,
            },
        }
    }
}

/// Purely lexical executable extraction for compact WorkGroup headers.
/// Never evaluates shell syntax or executes commands.
pub fn lexical_command_executable(command: &str) -> String {
    let mut current = command.to_owned();
    let mut fallback = "command".to_owned();

    for _ in 0..5 {
        let words = split_shell_words(&current);
        let mut idx = 0;
        while idx < words.len() && is_env_assignment(&words[idx]) {
            idx += 1;
        }
        if idx >= words.len() {
            return fallback;
        }
        let mut name = basename(&words[idx]);
        if name == "env" {
            idx += 1;
            while idx < words.len() && (words[idx] == "--" || is_env_assignment(&words[idx])) {
                idx += 1;
            }
            if idx >= words.len() {
                return fallback;
            }
            name = basename(&words[idx]);
        }
        if matches!(name, "bash" | "sh" | "zsh" | "dash" | "ksh" | "fish") {
            fallback = name.to_owned();
            let mut unwrapped = false;
            let mut j = idx + 1;
            while j + 1 < words.len() {
                let w = &words[j];
                if w == "--command"
                    || (w.starts_with('-') && !w.starts_with("--") && w.contains('c'))
                {
                    current = words[j + 1].clone();
                    unwrapped = true;
                    break;
                }
                j += 1;
            }
            if unwrapped {
                continue;
            }
        }
        if matches!(
            name,
            "for" | "if" | "while" | "until" | "case" | "function" | "{" | "("
        ) || name.is_empty()
        {
            return fallback;
        }
        return name.to_owned();
    }
    fallback
}

fn basename(word: &str) -> &str {
    word.rsplit('/').next().unwrap_or(word)
}

fn is_env_assignment(word: &str) -> bool {
    let Some((key, _)) = word.split_once('=') else {
        return false;
    };
    let mut chars = key.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn split_shell_words(input: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    let mut escaped = false;

    for ch in input.chars() {
        if escaped {
            current.push(ch);
            escaped = false;
        } else if ch == '\\' && quote != Some('\'') {
            escaped = true;
        } else if let Some(q) = quote {
            if ch == q {
                quote = None;
            } else {
                current.push(ch);
            }
        } else if ch == '\'' || ch == '"' {
            quote = Some(ch);
        } else if ch.is_whitespace() {
            if !current.is_empty() {
                words.push(std::mem::take(&mut current));
            }
        } else {
            current.push(ch);
        }
    }
    if escaped {
        current.push('\\');
    }
    if !current.is_empty() {
        words.push(current);
    }
    words
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lexical_executable_unwraps_env_and_shell_c_without_executing() {
        assert_eq!(
            lexical_command_executable("RUST_LOG=debug cargo test --all"),
            "cargo"
        );
        assert_eq!(
            lexical_command_executable("/usr/bin/env FOO=1 bash -lc 'git status --short'"),
            "git"
        );
        assert_eq!(
            lexical_command_executable("sh -c 'for x in 1; do :; done'"),
            "sh"
        );
    }

    #[test]
    fn failure_evidence_overrides_completed_status() {
        let item = ConversationItem {
            id: "1".into(),
            source_id: "1".into(),
            source_type: "command_execution".into(),
            kind: ItemKind::Command,
            title: String::new(),
            text: String::new(),
            status: ExecutionStatus::Completed,
            failure: false,
            exit_code: Some(1),
            paths: Vec::new(),
            command_title: "false".into(),
            steps: Vec::new(),
            updated: 1,
            inline_input: None,
            inline_output: None,
        };
        assert!(item.is_failed());
        assert!(!item.is_successful());
        assert_eq!(item.effective_status(), ExecutionStatus::Failed);
    }
}
