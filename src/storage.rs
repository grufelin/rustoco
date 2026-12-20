use crate::platform;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs, io,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};
use tempfile::NamedTempFile;

const MAX_AUTO_TITLE_CHARS: usize = 52;

fn default_true() -> bool {
    true
}

fn default_pending() -> String {
    "pending".into()
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Agent {
    pub name: String,
    pub program: String,
    #[serde(default)]
    pub args: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentSource {
    /// Defined explicitly in `agents.json`.
    Configured,
    /// Auto-discovered on `PATH` (not persisted in `agents.json`).
    Discovered,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentEntry {
    pub agent: Agent,
    pub source: AgentSource,
}

impl Agent {
    pub fn validate(&self) -> io::Result<()> {
        if self.name.trim().is_empty() || self.program.trim().is_empty() {
            return Err(io::Error::other("Enter an agent name and executable"));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Project {
    pub id: String,
    pub name: String,
    pub path: PathBuf,
    #[serde(default = "default_true")]
    pub expanded: bool,
    #[serde(default)]
    pub default_agent: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub agent_defaults: BTreeMap<String, BTreeMap<String, String>>,
}

impl Project {
    pub fn validate(&self) -> io::Result<()> {
        if self.id.trim().is_empty() {
            return Err(io::Error::other("Project entry is missing an id"));
        }
        if self.name.trim().is_empty() {
            return Err(io::Error::other("Project entry is missing a name"));
        }
        if self.path.as_os_str().is_empty() {
            return Err(io::Error::other("Project entry is missing a path"));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PlanEntry {
    pub content: String,
    #[serde(default = "default_pending")]
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub priority: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ToolLocation {
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ToolContent {
    Text {
        text: String,
    },
    Diff {
        path: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        old_text: Option<String>,
        new_text: String,
    },
    Terminal {
        id: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AttachmentKind {
    File,
    Image,
    Mention,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SavedAttachment {
    pub name: String,
    pub kind: AttachmentKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mime_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bytes: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserMessage {
    pub text: String,
    pub attachments: Vec<SavedAttachment>,
}

impl UserMessage {
    pub fn new(text: impl Into<String>, attachments: Vec<SavedAttachment>) -> Self {
        Self {
            text: text.into(),
            attachments,
        }
    }
}

impl From<&str> for UserMessage {
    fn from(text: &str) -> Self {
        Self {
            text: text.to_owned(),
            attachments: Vec::new(),
        }
    }
}

impl From<String> for UserMessage {
    fn from(text: String) -> Self {
        Self {
            text,
            attachments: Vec::new(),
        }
    }
}

impl Serialize for UserMessage {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        if self.attachments.is_empty() {
            serializer.serialize_str(&self.text)
        } else {
            #[derive(Serialize)]
            struct UserMessageWire<'a> {
                text: &'a str,
                attachments: &'a [SavedAttachment],
            }
            UserMessageWire {
                text: &self.text,
                attachments: &self.attachments,
            }
            .serialize(serializer)
        }
    }
}

impl<'de> Deserialize<'de> for UserMessage {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum UserMessageWire {
            Plain(String),
            Rich {
                #[serde(default)]
                text: String,
                #[serde(default)]
                attachments: Vec<SavedAttachment>,
            },
        }
        match UserMessageWire::deserialize(deserializer)? {
            UserMessageWire::Plain(text) => Ok(Self {
                text,
                attachments: Vec::new(),
            }),
            UserMessageWire::Rich { text, attachments } => Ok(Self { text, attachments }),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub enum Message {
    User(UserMessage),
    Assistant(String),
    Thought(String),
    Plan {
        #[serde(default)]
        entries: Vec<PlanEntry>,
    },
    Tool {
        id: String,
        title: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        kind: Option<String>,
        status: String,
        #[serde(default)]
        detail: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        locations: Vec<ToolLocation>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        content: Vec<ToolContent>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        raw_input: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        raw_output: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        exit_code: Option<i64>,
    },
    Notice(String),
    TurnEnd {
        stop_reason: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        duration_ms: Option<u64>,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SavedConfig {
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub category: Option<String>,
    pub value: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value_name: Option<String>,
}

impl SavedConfig {
    pub fn display_value(&self) -> &str {
        self.value_name
            .as_deref()
            .filter(|s| !s.is_empty())
            .unwrap_or(&self.value)
    }

    pub fn effective_category(&self) -> Option<&str> {
        if let Some(cat) = self.category.as_deref()
            && !cat.is_empty()
        {
            return Some(cat);
        }
        match self.id.as_str() {
            "model" => Some("model"),
            "mode" => Some("mode"),
            "thought_level" => Some("thought_level"),
            _ => None,
        }
    }
}

/// Only durable conversation data belongs here. Permission requests are scoped
/// to a running process and can never be answered from a saved transcript.
#[derive(Debug, Serialize, Deserialize)]
pub struct History {
    pub title: String,
    pub cwd: PathBuf,
    pub agent: String,
    pub remote: Option<String>,
    pub messages: Vec<Message>,
    #[serde(default)]
    pub auto_title: bool,
    #[serde(default)]
    pub updated_at: u64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub config: Vec<SavedConfig>,
}

impl History {
    pub fn config_display(&self, category: &str) -> Option<&str> {
        self.config
            .iter()
            .find(|c| c.effective_category() == Some(category))
            .map(SavedConfig::display_value)
            .filter(|s| !s.is_empty())
    }
}

pub fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis().min(u64::MAX as u128) as u64)
}

fn system_time_millis(time: SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis().min(u64::MAX as u128) as u64)
}

pub fn normalize_path(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
}

pub fn expand_user_path(raw: &str) -> PathBuf {
    let trimmed = raw.trim();
    if trimmed == "~"
        && let Some(home) = platform::home_dir()
    {
        return home;
    }
    if let Some(rest) = trimmed.strip_prefix("~/")
        && let Some(home) = platform::home_dir()
    {
        return home.join(rest);
    }
    PathBuf::from(trimmed)
}

pub fn project_name_from_path(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| path.display().to_string())
}

pub fn next_project_id(existing: &[Project]) -> String {
    let mut n = existing
        .iter()
        .filter_map(|p| p.id.strip_prefix("proj-")?.parse::<u64>().ok())
        .max()
        .unwrap_or(0)
        + 1;
    loop {
        let candidate = format!("proj-{n}");
        if !existing.iter().any(|p| p.id == candidate) {
            return candidate;
        }
        n += 1;
    }
}

pub fn validate_new_project_dir(raw: &str, existing: &[Project]) -> Result<PathBuf, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Enter a project folder path".into());
    }
    let expanded = expand_user_path(trimmed);
    if !expanded.exists() {
        return Err(format!("Folder does not exist: {}", expanded.display()));
    }
    if !expanded.is_dir() {
        return Err(format!("Path is not a folder: {}", expanded.display()));
    }
    let canonical = expanded
        .canonicalize()
        .map_err(|e| format!("Cannot open folder: {e}"))?;
    if existing
        .iter()
        .any(|project| normalize_path(&project.path) == canonical)
    {
        return Err(format!("Project already added: {}", canonical.display()));
    }
    Ok(canonical)
}

/// Derive a concise single-line session title from the first user prompt.
pub fn derive_title(prompt: &str) -> String {
    let cleaned = prompt.split_whitespace().collect::<Vec<_>>().join(" ");
    if cleaned.is_empty() {
        return "New session".into();
    }
    if cleaned.chars().count() <= MAX_AUTO_TITLE_CHARS {
        return cleaned;
    }
    let mut prefix: String = cleaned.chars().take(MAX_AUTO_TITLE_CHARS).collect();
    if let Some(pos) = prefix.rfind(' ')
        && prefix[..pos].chars().count() >= 18
    {
        prefix.truncate(pos);
    }
    let trimmed = prefix.trim_end_matches(|c: char| c.is_whitespace() || ",;:.-".contains(c));
    format!("{trimmed}…")
}

pub struct Store(pub PathBuf);

impl Store {
    pub fn open() -> io::Result<Self> {
        let root = platform::config_home()
            .ok_or_else(|| io::Error::other("Set HOME or XDG_CONFIG_HOME"))?;
        Ok(Self(root.join("rustoco")))
    }

    pub fn projects_path(&self) -> PathBuf {
        self.0.join("projects.json")
    }

    pub fn has_projects_file(&self) -> bool {
        self.projects_path().exists()
    }

    pub fn projects(&self) -> io::Result<Vec<Project>> {
        let mut projects: Vec<Project> = match fs::read(self.projects_path()) {
            Ok(bytes) => serde_json::from_slice(&bytes)?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => Vec::new(),
            Err(e) => return Err(e),
        };
        for project in &mut projects {
            project.validate()?;
            project.path = normalize_path(&project.path);
        }
        for (i, project) in projects.iter().enumerate() {
            if projects[..i].iter().any(|p| p.id == project.id) {
                return Err(io::Error::other(format!(
                    "Duplicate project id: {}",
                    project.id
                )));
            }
            if projects[..i].iter().any(|p| p.path == project.path) {
                return Err(io::Error::other(format!(
                    "Duplicate project path: {}",
                    project.path.display()
                )));
            }
        }
        Ok(projects)
    }

    pub fn save_projects(&self, projects: &[Project]) -> io::Result<()> {
        write_json(&self.projects_path(), projects)
    }

    pub fn agents_path(&self) -> PathBuf {
        self.0.join("agents.json")
    }

    pub fn configured_agents(&self) -> io::Result<Vec<Agent>> {
        let agents: Vec<Agent> = match fs::read(self.agents_path()) {
            Ok(bytes) => serde_json::from_slice(&bytes)?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => Vec::new(),
            Err(e) => return Err(e),
        };
        for (i, agent) in agents.iter().enumerate() {
            agent.validate()?;
            if agents[..i].iter().any(|a| a.name == agent.name) {
                return Err(io::Error::other(format!(
                    "Duplicate agent name: {}",
                    agent.name
                )));
            }
        }
        Ok(agents)
    }

    pub fn agent_entries(&self) -> io::Result<Vec<AgentEntry>> {
        let configured = self.configured_agents()?;
        let mut entries: Vec<AgentEntry> = configured
            .into_iter()
            .map(|agent| AgentEntry {
                agent,
                source: AgentSource::Configured,
            })
            .collect();
        for (name, program, args) in [
            ("OpenCode", "opencode", &["acp"][..]),
            ("Codex", "codex-acp", &[]),
            ("Claude", "claude-agent-acp", &[]),
            ("Gemini", "gemini", &["--acp"]),
        ] {
            if entries.iter().any(|entry| entry.agent.name == name) {
                continue;
            }
            if let Some(path) = platform::executable(program) {
                entries.push(AgentEntry {
                    agent: Agent {
                        name: name.to_owned(),
                        program: path.to_string_lossy().into_owned(),
                        args: args.iter().map(|s| s.to_string()).collect(),
                    },
                    source: AgentSource::Discovered,
                });
            }
        }
        Ok(entries)
    }

    #[cfg(test)]
    pub fn agents(&self) -> io::Result<Vec<Agent>> {
        Ok(self
            .agent_entries()?
            .into_iter()
            .map(|entry| entry.agent)
            .collect())
    }

    pub fn save_agents(&self, agents: &[Agent]) -> io::Result<()> {
        write_json(&self.agents_path(), agents)
    }

    pub fn upsert_agent(
        &self,
        original_name: Option<&str>,
        agent: Agent,
    ) -> io::Result<Vec<AgentEntry>> {
        agent.validate()?;
        let mut configured = self.configured_agents()?;
        if original_name != Some(&agent.name) && configured.iter().any(|a| a.name == agent.name) {
            return Err(io::Error::other(format!(
                "Duplicate agent name: {}",
                agent.name
            )));
        }
        if let Some(slot) = configured
            .iter_mut()
            .find(|a| Some(a.name.as_str()) == original_name)
        {
            *slot = agent;
        } else {
            configured.push(agent);
        }
        self.save_agents(&configured)?;
        self.agent_entries()
    }

    pub fn remove_agent(&self, name: &str) -> io::Result<Vec<AgentEntry>> {
        let mut configured = self.configured_agents()?;
        let Some(pos) = configured.iter().position(|a| a.name == name) else {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                format!("Agent {name:?} is not configured in agents.json"),
            ));
        };
        configured.remove(pos);
        self.save_agents(&configured)?;
        self.agent_entries()
    }

    pub fn create(&self, history: &History) -> io::Result<PathBuf> {
        let dir = self.0.join("sessions");
        fs::create_dir_all(&dir)?;
        let mut file = tempfile::Builder::new()
            .prefix("session-")
            .suffix(".json")
            .tempfile_in(dir)?;
        serde_json::to_writer(file.as_file_mut(), history)?;
        Ok(file.keep()?.1)
    }

    pub fn delete_session(&self, path: &Path) -> io::Result<()> {
        match fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e),
        }
    }

    pub fn histories(&self) -> io::Result<Vec<(PathBuf, io::Result<History>)>> {
        let files = match fs::read_dir(self.0.join("sessions")) {
            Ok(files) => files,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(e),
        };
        let mut records = Vec::new();
        for entry in files {
            let entry = entry?;
            if entry.file_type()?.is_file()
                && entry.path().extension().is_some_and(|ext| ext == "json")
            {
                let mtime = entry
                    .metadata()
                    .and_then(|m| m.modified())
                    .map(system_time_millis)
                    .unwrap_or(0);
                let path = entry.path();
                let parsed: io::Result<History> = fs::read(&path)
                    .and_then(|b| Ok(serde_json::from_slice::<History>(&b)?))
                    .map(|mut h| {
                        if h.updated_at == 0 {
                            h.updated_at = mtime;
                        }
                        h
                    });
                let sort_key = parsed.as_ref().map_or(mtime, |h| h.updated_at);
                records.push((sort_key, path, parsed));
            }
        }
        records.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));
        Ok(records.into_iter().map(|(_, p, h)| (p, h)).collect())
    }
}

pub fn write_json(path: &Path, value: &(impl Serialize + ?Sized)) -> io::Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::other("Missing parent directory"))?;
    fs::create_dir_all(parent)?;
    let mut file = NamedTempFile::new_in(parent)?;
    serde_json::to_writer_pretty(file.as_file_mut(), value)?;
    file.as_file().sync_all()?;
    file.persist(path)?;
    Ok(())
}

#[test]
fn sessions_survive_restart_and_one_bad_file_does_not_hide_the_rest() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store(dir.path().into());
    let mut h = History {
        title: "Fix parser".into(),
        cwd: dir.path().into(),
        agent: "Local".into(),
        remote: None,
        messages: vec![],
        auto_title: false,
        updated_at: 100,
        config: vec![],
    };
    let path = store.create(&h).unwrap();
    h.remote = Some("session-1".into());
    h.messages.push(Message::User("Test parser".into()));
    write_json(&path, &h).unwrap();
    let other = store.create(&h).unwrap();
    fs::write(other, b"{").unwrap();
    let loaded = store.histories().unwrap();
    assert_eq!(loaded.len(), 2);
    let restored = loaded
        .into_iter()
        .find(|(p, _)| p == &path)
        .unwrap()
        .1
        .unwrap();
    assert_eq!(restored.messages, h.messages);
    assert_eq!(restored.remote, h.remote);
}

#[test]
fn legacy_history_without_new_fields_deserializes_and_sorts_by_recency() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store(dir.path().into());
    let sessions_dir = dir.path().join("sessions");
    fs::create_dir_all(&sessions_dir).unwrap();
    let legacy_path = sessions_dir.join("session-legacy.json");
    fs::write(
        &legacy_path,
        r#"{
            "title":"Old thread",
            "cwd":"/tmp",
            "agent":"OpenCode",
            "remote":null,
            "messages":[
                {"User":"Check files"},
                {"Thought":"Looking around"},
                {"Tool":{"id":"t1","title":"Read","status":"completed","detail":"contents"}},
                {"Assistant":"Done"},
                {"Notice":"cancelled"}
            ]
        }"#,
    )
    .unwrap();
    let loaded = store.histories().unwrap();
    assert_eq!(loaded.len(), 1);
    let history = loaded[0].1.as_ref().unwrap();
    assert_eq!(history.title, "Old thread");
    assert!(!history.auto_title);
    assert!(history.updated_at > 0);
    assert_eq!(
        history.messages,
        vec![
            Message::User("Check files".into()),
            Message::Thought("Looking around".into()),
            Message::Tool {
                id: "t1".into(),
                title: "Read".into(),
                kind: None,
                status: "completed".into(),
                detail: "contents".into(),
                locations: vec![],
                content: vec![],
                raw_input: None,
                raw_output: None,
                exit_code: None,
            },
            Message::Assistant("Done".into()),
            Message::Notice("cancelled".into()),
        ]
    );
}

#[test]
fn rich_messages_round_trip_through_json() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store(dir.path().into());
    let history = History {
        title: "Rich trace".into(),
        cwd: dir.path().into(),
        agent: "Codex".into(),
        remote: Some("remote-1".into()),
        messages: vec![
            Message::User("Fix bug".into()),
            Message::Plan {
                entries: vec![
                    PlanEntry {
                        content: "Read parser".into(),
                        status: "completed".into(),
                        priority: Some("high".into()),
                    },
                    PlanEntry {
                        content: "Patch bug".into(),
                        status: "in_progress".into(),
                        priority: None,
                    },
                ],
            },
            Message::Tool {
                id: "call-1".into(),
                title: "Edit parser".into(),
                kind: Some("edit".into()),
                status: "completed".into(),
                detail: String::new(),
                locations: vec![ToolLocation {
                    path: "src/parser.rs".into(),
                    line: Some(18),
                }],
                content: vec![
                    ToolContent::Diff {
                        path: "src/parser.rs".into(),
                        old_text: Some("old\n".into()),
                        new_text: "new\n".into(),
                    },
                    ToolContent::Text {
                        text: "Updated 1 file".into(),
                    },
                    ToolContent::Terminal {
                        id: "term-1".into(),
                    },
                ],
                raw_input: Some("{\"path\":\"src/parser.rs\"}".into()),
                raw_output: Some("ok".into()),
                exit_code: Some(0),
            },
            Message::TurnEnd {
                stop_reason: "end_turn".into(),
                duration_ms: Some(1500),
            },
        ],
        auto_title: false,
        updated_at: 42,
        config: vec![
            SavedConfig {
                id: "model".into(),
                name: "Model".into(),
                category: Some("model".into()),
                value: "claude-sonnet-4".into(),
                value_name: Some("Claude Sonnet 4".into()),
            },
            SavedConfig {
                id: "mode".into(),
                name: "Mode".into(),
                category: Some("mode".into()),
                value: "code".into(),
                value_name: Some("Code".into()),
            },
        ],
    };
    let path = store.create(&history).unwrap();
    let loaded = store.histories().unwrap();
    let restored = loaded
        .into_iter()
        .find(|(p, _)| p == &path)
        .unwrap()
        .1
        .unwrap();
    assert_eq!(restored.messages, history.messages);
    assert_eq!(restored.config, history.config);
    assert_eq!(restored.config_display("model"), Some("Claude Sonnet 4"));
    assert_eq!(restored.config_display("mode"), Some("Code"));
}

#[test]
fn projects_persist_collapse_state_and_reject_invalid_or_duplicate_paths() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store(dir.path().into());
    let repo_a = dir.path().join("repo-a");
    let repo_b = dir.path().join("repo-b");
    let plain_file = dir.path().join("notes.txt");
    fs::create_dir(&repo_a).unwrap();
    fs::create_dir(&repo_b).unwrap();
    fs::write(&plain_file, "hi").unwrap();

    assert!(!store.has_projects_file());
    assert!(store.projects().unwrap().is_empty());

    let canonical_a = validate_new_project_dir(repo_a.to_str().unwrap(), &[]).unwrap();
    let proj_a = Project {
        id: next_project_id(&[]),
        name: project_name_from_path(&canonical_a),
        path: canonical_a.clone(),
        expanded: false,
        default_agent: Some("OpenCode".into()),
        agent_defaults: BTreeMap::from([(
            "OpenCode".into(),
            BTreeMap::from([("model".into(), "claude-sonnet".into())]),
        )]),
    };
    assert_eq!(proj_a.id, "proj-1");
    assert_eq!(proj_a.name, "repo-a");

    // Reject duplicates, files, missing paths, and blank input.
    assert!(validate_new_project_dir("", std::slice::from_ref(&proj_a)).is_err());
    assert!(
        validate_new_project_dir(repo_a.to_str().unwrap(), std::slice::from_ref(&proj_a)).is_err()
    );
    assert!(
        validate_new_project_dir(plain_file.to_str().unwrap(), std::slice::from_ref(&proj_a))
            .is_err()
    );
    assert!(
        validate_new_project_dir(
            dir.path().join("missing").to_str().unwrap(),
            std::slice::from_ref(&proj_a)
        )
        .is_err()
    );

    let canonical_b =
        validate_new_project_dir(repo_b.to_str().unwrap(), std::slice::from_ref(&proj_a)).unwrap();
    let proj_b = Project {
        id: next_project_id(std::slice::from_ref(&proj_a)),
        name: project_name_from_path(&canonical_b),
        path: canonical_b,
        expanded: true,
        default_agent: None,
        agent_defaults: BTreeMap::new(),
    };
    assert_eq!(proj_b.id, "proj-2");

    store
        .save_projects(&[proj_a.clone(), proj_b.clone()])
        .unwrap();
    assert!(store.has_projects_file());
    let reloaded = store.projects().unwrap();
    assert_eq!(reloaded, vec![proj_a, proj_b]);
}

#[test]
fn derive_title_normalizes_whitespace_and_truncates_cleanly() {
    assert_eq!(derive_title("   \n\t  "), "New session");
    assert_eq!(
        derive_title("  Fix   parser\nfor   JSON  "),
        "Fix parser for JSON"
    );
    let long =
        "Investigate why background sessions lose scroll state when switching projects rapidly";
    let title = derive_title(long);
    assert!(title.ends_with('…'));
    assert!(title.chars().count() <= MAX_AUTO_TITLE_CHARS + 1);
    assert!(!title.contains('\n'));
}

#[test]
fn configured_agent_overrides_discovery_without_shell_parsing() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store(dir.path().into());
    let agent = Agent {
        name: "OpenCode".into(),
        program: "/custom/path with spaces".into(),
        args: vec!["one argument".into()],
    };
    store.upsert_agent(None, agent.clone()).unwrap();
    let agents = store.agents().unwrap();
    assert_eq!(agents[0], agent);
    assert_eq!(agents.iter().filter(|a| a.name == agent.name).count(), 1);
}

#[test]
fn legacy_projects_json_without_agent_defaults_deserializes() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("repo");
    fs::create_dir(&repo).unwrap();
    let store = Store(dir.path().into());
    fs::write(
        store.projects_path(),
        serde_json::json!([{
            "id": "proj-1",
            "name": "repo",
            "path": repo,
            "expanded": true,
            "default_agent": "Codex"
        }])
        .to_string(),
    )
    .unwrap();
    let projects = store.projects().unwrap();
    assert_eq!(projects.len(), 1);
    assert_eq!(projects[0].default_agent.as_deref(), Some("Codex"));
    assert!(projects[0].agent_defaults.is_empty());
}

#[test]
fn user_message_with_attachments_round_trips_and_plain_stays_backwards_compatible() {
    let plain = Message::User("Hello".into());
    let plain_json = serde_json::to_value(&plain).unwrap();
    assert_eq!(plain_json, serde_json::json!({"User": "Hello"}));
    assert_eq!(
        serde_json::from_value::<Message>(plain_json).unwrap(),
        plain
    );

    let rich = Message::User(UserMessage::new(
        "Inspect @src/main.rs",
        vec![
            SavedAttachment {
                name: "screen.png".into(),
                kind: AttachmentKind::Image,
                path: Some("/tmp/screen.png".into()),
                mime_type: Some("image/png".into()),
                bytes: Some(2048),
            },
            SavedAttachment {
                name: "src/main.rs".into(),
                kind: AttachmentKind::Mention,
                path: Some("/repo/src/main.rs".into()),
                mime_type: Some("text/x-rust".into()),
                bytes: None,
            },
        ],
    ));
    let rich_json = serde_json::to_value(&rich).unwrap();
    assert_eq!(rich_json["User"]["text"], "Inspect @src/main.rs");
    assert_eq!(
        rich_json["User"]["attachments"].as_array().unwrap().len(),
        2
    );
    assert_eq!(serde_json::from_value::<Message>(rich_json).unwrap(), rich);

    // Rich object omitting attachments field still loads cleanly.
    let partial: Message = serde_json::from_value(serde_json::json!({
        "User": { "text": "Only text" }
    }))
    .unwrap();
    assert_eq!(partial, Message::User("Only text".into()));
}

#[test]
fn upsert_and_remove_agent_preserves_sources_and_refuses_to_clobber_malformed_file() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store(dir.path().into());

    let custom = Agent {
        name: "My Custom".into(),
        program: "/usr/bin/env".into(),
        args: vec!["my-acp".into()],
    };
    let entries = store.upsert_agent(None, custom.clone()).unwrap();
    assert!(
        entries
            .iter()
            .any(|e| e.agent == custom && e.source == AgentSource::Configured)
    );
    // Only explicitly configured entries are persisted into agents.json.
    assert_eq!(store.configured_agents().unwrap(), vec![custom.clone()]);

    let mut edited = custom.clone();
    edited.program = "/another/program".into();
    let err = store.upsert_agent(None, edited.clone()).unwrap_err();
    assert!(err.to_string().contains("Duplicate agent name"));
    assert_eq!(store.configured_agents().unwrap(), vec![custom.clone()]);
    store
        .upsert_agent(Some(&custom.name), edited.clone())
        .unwrap();
    assert_eq!(store.configured_agents().unwrap(), vec![edited]);

    // Renaming replaces the entry in place.
    let renamed = Agent {
        name: "Renamed Custom".into(),
        program: "/usr/bin/env".into(),
        args: vec!["my-acp-2".into()],
    };
    let entries = store
        .upsert_agent(Some(&custom.name), renamed.clone())
        .unwrap();
    assert!(!entries.iter().any(|e| e.agent.name == custom.name));
    assert_eq!(store.configured_agents().unwrap(), vec![renamed.clone()]);

    // Removing deletes the configured entry cleanly.
    let entries = store.remove_agent(&renamed.name).unwrap();
    assert!(!entries.iter().any(|e| e.agent.name == renamed.name));
    assert!(store.configured_agents().unwrap().is_empty());

    // Removing a non-configured entry returns NotFound.
    let err = store.remove_agent("DoesNotExist").unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::NotFound);

    // Corrupting agents.json blocks both upsert and remove without overwriting the file.
    fs::write(store.agents_path(), "{broken json").unwrap();
    assert!(store.upsert_agent(None, custom).is_err());
    assert!(store.remove_agent("Anything").is_err());
    assert_eq!(
        fs::read_to_string(store.agents_path()).unwrap(),
        "{broken json"
    );
}
