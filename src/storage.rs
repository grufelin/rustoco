use crate::platform;
use serde::{Deserialize, Serialize};
use std::{
    fs, io,
    path::{Path, PathBuf},
};
use tempfile::NamedTempFile;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Agent {
    pub name: String,
    pub program: String,
    #[serde(default)]
    pub args: Vec<String>,
}

impl Agent {
    pub fn validate(&self) -> io::Result<()> {
        if self.name.trim().is_empty() || self.program.trim().is_empty() {
            return Err(io::Error::other("Enter an agent name and executable"));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub enum Message {
    User(String),
    Assistant(String),
    Thought(String),
    Tool {
        id: String,
        title: String,
        status: String,
        detail: String,
    },
    Notice(String),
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
}

pub struct Store(pub PathBuf);

impl Store {
    pub fn open() -> io::Result<Self> {
        let root = platform::config_home()
            .ok_or_else(|| io::Error::other("Set HOME or XDG_CONFIG_HOME"))?;
        Ok(Self(root.join("rustoco")))
    }

    pub fn agents(&self) -> io::Result<Vec<Agent>> {
        let mut agents: Vec<Agent> = match fs::read(self.0.join("agents.json")) {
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
        for (name, program, args) in [
            ("OpenCode", "opencode", &["acp"][..]),
            ("Codex", "codex-acp", &[]),
            ("Claude", "claude-agent-acp", &[]),
            ("Gemini", "gemini", &["--acp"]),
        ] {
            if agents.iter().any(|a| a.name == name) {
                continue;
            }
            if let Some(path) = platform::executable(program) {
                agents.push(Agent {
                    name: name.to_owned(),
                    program: path.to_string_lossy().into_owned(),
                    args: args.iter().map(|s| s.to_string()).collect(),
                });
            }
        }
        Ok(agents)
    }

    pub fn save_agents(&self, agents: &[Agent]) -> io::Result<()> {
        write_json(&self.0.join("agents.json"), agents)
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

    pub fn histories(&self) -> io::Result<Vec<(PathBuf, io::Result<History>)>> {
        let files = match fs::read_dir(self.0.join("sessions")) {
            Ok(files) => files,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(e),
        };
        let mut paths = Vec::new();
        for entry in files {
            let entry = entry?;
            if entry.file_type()?.is_file()
                && entry.path().extension().is_some_and(|ext| ext == "json")
            {
                paths.push((entry.metadata()?.modified()?, entry.path()));
            }
        }
        paths.sort_by_key(|(time, _)| std::cmp::Reverse(*time));
        Ok(paths
            .into_iter()
            .map(|(_, p)| {
                let h = fs::read(&p).and_then(|b| Ok(serde_json::from_slice(&b)?));
                (p, h)
            })
            .collect())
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
fn configured_agent_overrides_discovery_without_shell_parsing() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store(dir.path().into());
    let agent = Agent {
        name: "OpenCode".into(),
        program: "/custom/path with spaces".into(),
        args: vec!["one argument".into()],
    };
    store.save_agents(std::slice::from_ref(&agent)).unwrap();
    let agents = store.agents().unwrap();
    assert_eq!(agents[0], agent);
    assert_eq!(agents.iter().filter(|a| a.name == agent.name).count(), 1);
}
