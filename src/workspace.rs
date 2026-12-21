//! Project preferences and the agents available to new conversations.
use crate::{
    session::{Phase, Session},
    storage::{Agent, AgentEntry, Project},
};

pub fn agent<'a>(entries: &'a [AgentEntry], name: &str) -> Option<&'a Agent> {
    entries
        .iter()
        .map(|entry| &entry.agent)
        .find(|a| a.name == name)
}

fn default_agent(entries: &[AgentEntry], project: Option<&Project>) -> String {
    let preferred = project.and_then(|p| p.default_agent.as_deref());
    preferred
        .and_then(|name| agent(entries, name))
        .or_else(|| entries.first().map(|entry| &entry.agent))
        .map(|agent| agent.name.clone())
        .unwrap_or_default()
}

fn defaults_for(
    project: Option<&Project>,
    name: &str,
) -> std::collections::BTreeMap<String, String> {
    project
        .and_then(|p| p.agent_defaults.get(name))
        .cloned()
        .unwrap_or_default()
}

pub fn create_draft(entries: &[AgentEntry], project: &Project) -> Session {
    let name = default_agent(entries, Some(project));
    let defaults = defaults_for(Some(project), &name);
    Session::draft_with_defaults(project.path.clone(), name, defaults)
}

/// An explicit choice becomes the project's preference. Settings repairs below
/// only change open drafts, so temporarily missing agents keep their defaults.
pub fn select_agent(
    session: &mut Session,
    project: Option<&mut Project>,
    name: String,
) -> Result<bool, String> {
    session.set_agent(name.clone(), defaults_for(project.as_deref(), &name))?;
    if let Some(project) = project
        && project.default_agent.as_ref() != Some(&name)
    {
        project.default_agent = Some(name);
        return Ok(true);
    }
    Ok(false)
}

pub enum AgentChange<'a> {
    Saved {
        previous: Option<&'a str>,
        name: &'a str,
    },
    Removed(&'a str),
}

pub fn update_draft(
    session: &mut Session,
    project: Option<&Project>,
    entries: &[AgentEntry],
    change: &AgentChange<'_>,
) -> Result<(), String> {
    if session.phase != Phase::Draft {
        return Ok(());
    }
    let current = session.history.agent.as_str();
    let next = match change {
        AgentChange::Saved { previous, name }
            if current.is_empty() || *previous == Some(current) =>
        {
            name.to_string()
        }
        AgentChange::Removed(name) if current == *name && agent(entries, name).is_none() => {
            default_agent(entries, project)
        }
        _ => return Ok(()),
    };
    let defaults = defaults_for(project, &next);
    session.set_agent(next, defaults)
}
