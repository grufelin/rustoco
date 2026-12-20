//! Composer `@` mention and `/` command trigger detection, token replacement,
//! `@` mention resolution, and local `SKILL.md` discovery.

use crate::{acp::AvailableCommand, platform};
use rune::TextEdit;
use std::{
    collections::HashSet,
    fs,
    io::Read,
    ops::Range,
    path::{Path, PathBuf},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TriggerKind {
    Mention,
    Command,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComposerTrigger {
    pub kind: TriggerKind,
    pub range: Range<usize>,
    pub query: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkillSource {
    AcpCommand,
    ProjectSkill,
    UserSkill,
}

impl SkillSource {
    pub fn badge(self) -> Option<&'static str> {
        match self {
            Self::AcpCommand => None,
            Self::ProjectSkill => Some("Project skill"),
            Self::UserSkill => Some("Skill"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandSuggestion {
    pub name: String,
    pub description: String,
    pub input_hint: Option<String>,
    pub source: SkillSource,
}

pub fn detect_trigger(draft: &TextEdit) -> Option<ComposerTrigger> {
    if draft.anchor != draft.focus {
        return None;
    }
    detect_trigger_at(&draft.text, draft.focus)
}

pub fn detect_trigger_at(text: &str, cursor: usize) -> Option<ComposerTrigger> {
    let mut end = cursor.min(text.len());
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    let before = &text[..end];
    let token_start = before
        .char_indices()
        .rev()
        .find(|(_, c)| c.is_whitespace())
        .map_or(0, |(idx, c)| idx + c.len_utf8());
    let token = &before[token_start..];
    if token.is_empty() {
        return None;
    }

    if let Some(query) = token.strip_prefix('/') {
        if before[..token_start].trim().is_empty() && !query.contains('/') {
            return Some(ComposerTrigger {
                kind: TriggerKind::Command,
                range: token_start..end,
                query: query.to_owned(),
            });
        }
        return None;
    }

    // Allow `@` either at the start of the token or after opening punctuation like `(@foo`.
    if let Some(rel_at) = token.rfind('@') {
        let at_pos = token_start + rel_at;
        let valid_boundary = at_pos == 0
            || before[..at_pos]
                .chars()
                .next_back()
                .is_some_and(is_mention_boundary);
        if valid_boundary {
            let query = &before[at_pos + 1..end];
            if !query.chars().any(char::is_whitespace) {
                return Some(ComposerTrigger {
                    kind: TriggerKind::Mention,
                    range: at_pos..end,
                    query: query.to_owned(),
                });
            }
        }
    }

    None
}

fn is_mention_boundary(ch: char) -> bool {
    ch.is_whitespace() || matches!(ch, '(' | '[' | '{' | '"' | '\'' | ',' | ':' | ';')
}

pub fn apply_trigger_replacement(draft: &mut TextEdit, range: Range<usize>, inserted: &str) {
    let start = range.start.min(draft.text.len());
    let end = range.end.min(draft.text.len());
    let needs_space = !draft.text[end..]
        .chars()
        .next()
        .is_some_and(char::is_whitespace);
    let mut replacement = String::with_capacity(inserted.len() + usize::from(needs_space));
    replacement.push_str(inserted);
    if needs_space {
        replacement.push(' ');
    }
    draft.set_selection(start, end);
    draft.insert(&replacement);
}

/// Extract `@relative/path` mentions from `text` that resolve to existing files or
/// directories inside `cwd`. Preserves order and deduplicates by canonical path.
pub fn extract_file_mentions(text: &str, cwd: &Path) -> Vec<(String, PathBuf)> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    let bytes = text.as_bytes();
    let mut i = 0;

    while i < bytes.len() {
        if bytes[i] == b'@' {
            let valid_boundary = i == 0
                || text[..i]
                    .chars()
                    .next_back()
                    .is_some_and(is_mention_boundary);
            if valid_boundary {
                let rest = &text[i + 1..];
                let (raw, end) = if let Some(quoted) = rest.strip_prefix('"') {
                    let Some((raw, _)) = quoted.split_once('"') else {
                        i += 1;
                        continue;
                    };
                    (raw, i + raw.len() + 3)
                } else {
                    let len = rest.find(char::is_whitespace).unwrap_or(rest.len());
                    (&rest[..len], i + 1 + len)
                };
                if let Some((display, canonical)) = resolve_mention_candidate(raw, cwd)
                    && seen.insert(canonical.clone())
                {
                    out.push((display, canonical));
                }
                i = end;
                continue;
            }
        }
        let ch = text[i..].chars().next().unwrap();
        i += ch.len_utf8();
    }
    out
}

fn resolve_mention_candidate(raw: &str, cwd: &Path) -> Option<(String, PathBuf)> {
    let root = cwd.canonicalize().ok()?;
    let mut candidate = raw;
    while !candidate.is_empty() {
        let trimmed = candidate.trim_end_matches('/');
        if !trimmed.is_empty()
            && !Path::new(trimmed).is_absolute()
            && let Ok(canonical) = root.join(trimmed).canonicalize()
        {
            if !canonical.starts_with(&root) {
                return None;
            }
            let meta = fs::metadata(&canonical).ok()?;
            return (meta.is_file() || meta.is_dir()).then(|| (trimmed.to_owned(), canonical));
        }
        let Some(last) = candidate.chars().next_back() else {
            break;
        };
        if matches!(
            last,
            '.' | ',' | ';' | ':' | ')' | ']' | '}' | '"' | '\'' | '!' | '?'
        ) {
            candidate = &candidate[..candidate.len() - last.len_utf8()];
        } else {
            break;
        }
    }
    None
}

pub fn discover_local_skills(project_root: &Path) -> Vec<CommandSuggestion> {
    let project_dirs = [
        project_root.join(".agents/skills"),
        project_root.join(".claude/skills"),
        project_root.join(".codex/skills"),
        project_root.join(".opencode/skills"),
    ];
    let mut user_dirs = Vec::new();
    if let Some(home) = platform::home_dir() {
        user_dirs.push(home.join(".agents/skills"));
        user_dirs.push(home.join(".claude/skills"));
        user_dirs.push(home.join(".codex/skills"));
        user_dirs.push(home.join(".gemini/config/skills"));
    }
    if let Some(config) = platform::config_home() {
        user_dirs.push(config.join("opencode/skills"));
    }
    discover_skills_in_roots(&project_dirs, &user_dirs)
}

pub fn discover_skills_in_roots(
    project_dirs: &[PathBuf],
    user_dirs: &[PathBuf],
) -> Vec<CommandSuggestion> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();

    for dir in project_dirs {
        collect_skills_dir(dir, SkillSource::ProjectSkill, &mut seen, &mut out);
    }
    for dir in user_dirs {
        collect_skills_dir(dir, SkillSource::UserSkill, &mut seen, &mut out);
    }
    out.sort_by(|a, b| {
        a.name
            .to_ascii_lowercase()
            .cmp(&b.name.to_ascii_lowercase())
    });
    out
}

fn collect_skills_dir(
    root: &Path,
    source: SkillSource,
    seen: &mut HashSet<String>,
    out: &mut Vec<CommandSuggestion>,
) {
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    let mut children: Vec<_> = entries.take(256).flatten().collect();
    children.sort_by_key(|e| e.file_name());
    for entry in children {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let skill_md = path.join("SKILL.md");
        if !fs::metadata(&skill_md).is_ok_and(|m| m.is_file()) {
            continue;
        }
        let Ok(file) = fs::File::open(&skill_md) else {
            continue;
        };
        let mut bytes = Vec::new();
        if file.take(8192).read_to_end(&mut bytes).is_err() {
            continue;
        }
        let content = String::from_utf8_lossy(&bytes);
        let fallback_name = entry.file_name().to_string_lossy().into_owned();
        let (parsed_name, description) = parse_skill_frontmatter(&content);
        let name = parsed_name
            .as_deref()
            .map(|s| s.trim().trim_start_matches('/').trim())
            .filter(|s| !s.is_empty())
            .unwrap_or(&fallback_name)
            .to_owned();
        if name.is_empty() {
            continue;
        }
        let key = name.to_ascii_lowercase();
        if seen.insert(key) {
            out.push(CommandSuggestion {
                name,
                description: description.unwrap_or_default(),
                input_hint: None,
                source,
            });
        }
    }
}

fn parse_skill_frontmatter(content: &str) -> (Option<String>, Option<String>) {
    let mut lines = content.lines();
    if lines.next().map(str::trim) != Some("---") {
        return (None, None);
    }
    let mut name = None;
    let mut description = None;
    for line in lines {
        let trimmed = line.trim();
        if trimmed == "---" {
            break;
        }
        if let Some((key, val)) = trimmed.split_once(':') {
            let val = strip_yaml_quotes(val.trim());
            if val.is_empty() {
                continue;
            }
            match key.trim() {
                "name" if name.is_none() => name = Some(val.to_owned()),
                "description" if description.is_none() => description = Some(val.to_owned()),
                _ => {}
            }
        }
    }
    (name, description)
}

fn strip_yaml_quotes(raw: &str) -> &str {
    if raw.len() >= 2
        && ((raw.starts_with('"') && raw.ends_with('"'))
            || (raw.starts_with('\'') && raw.ends_with('\'')))
    {
        &raw[1..raw.len() - 1]
    } else {
        raw
    }
}

pub fn merge_and_filter_commands(
    acp_commands: &[AvailableCommand],
    local_skills: &[CommandSuggestion],
    query: &str,
    limit: usize,
) -> Vec<CommandSuggestion> {
    if limit == 0 {
        return Vec::new();
    }
    let mut seen = HashSet::new();
    let mut merged = Vec::new();

    for cmd in acp_commands {
        let key = cmd.name.to_ascii_lowercase();
        if seen.insert(key) {
            merged.push(CommandSuggestion {
                name: cmd.name.clone(),
                description: cmd.description.clone(),
                input_hint: cmd.input_hint.clone(),
                source: SkillSource::AcpCommand,
            });
        }
    }
    for skill in local_skills {
        let key = skill.name.to_ascii_lowercase();
        if seen.insert(key) {
            merged.push(skill.clone());
        }
    }

    let needle = query.trim().to_ascii_lowercase();
    if needle.is_empty() {
        merged.truncate(limit);
        return merged;
    }

    let mut scored: Vec<((u8, u8, String), CommandSuggestion)> = merged
        .into_iter()
        .filter_map(|item| {
            let lower_name = item.name.to_ascii_lowercase();
            let lower_desc = item.description.to_ascii_lowercase();
            let score = if lower_name == needle {
                0
            } else if lower_name.starts_with(&needle) {
                1
            } else if lower_name.contains(&needle) {
                2
            } else if lower_desc.contains(&needle) {
                3
            } else {
                return None;
            };
            let source_rank = match item.source {
                SkillSource::AcpCommand => 0,
                SkillSource::ProjectSkill => 1,
                SkillSource::UserSkill => 2,
            };
            Some(((score, source_rank, lower_name), item))
        })
        .collect();
    scored.sort_by(|a, b| a.0.cmp(&b.0));
    scored
        .into_iter()
        .take(limit)
        .map(|(_, item)| item)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_at_mentions_and_slash_commands_with_boundaries() {
        assert_eq!(
            detect_trigger_at("@src/ma", 7),
            Some(ComposerTrigger {
                kind: TriggerKind::Mention,
                range: 0..7,
                query: "src/ma".into(),
            })
        );
        assert_eq!(
            detect_trigger_at("check (@view", 12),
            Some(ComposerTrigger {
                kind: TriggerKind::Mention,
                range: 7..12,
                query: "view".into(),
            })
        );
        // Email address must NOT trigger @ mention.
        assert_eq!(detect_trigger_at("mail user@example", 17), None);
        // After space, @ trigger ends.
        assert_eq!(detect_trigger_at("@src/main.rs ", 13), None);

        // Slash commands at start of composer.
        assert_eq!(
            detect_trigger_at("/rev", 4),
            Some(ComposerTrigger {
                kind: TriggerKind::Command,
                range: 0..4,
                query: "rev".into(),
            })
        );
        assert_eq!(
            detect_trigger_at("  /", 3),
            Some(ComposerTrigger {
                kind: TriggerKind::Command,
                range: 2..3,
                query: String::new(),
            })
        );
        // Slash mid-sentence or path-like `/usr/bin` does not trigger.
        assert_eq!(detect_trigger_at("run /review", 11), None);
        assert_eq!(detect_trigger_at("/usr/bin", 8), None);
        assert_eq!(detect_trigger_at("/review ", 8), None);

        // Non-collapsed selection suppresses trigger.
        let mut draft = TextEdit::new("@src");
        draft.set_selection(0, 4);
        assert_eq!(detect_trigger(&draft), None);
    }

    #[test]
    fn replaces_trigger_token_cleanly_and_moves_caret() {
        let mut draft = TextEdit::new("Inspect @vi please");
        draft.set_caret(11);
        let trigger = detect_trigger(&draft).unwrap();
        assert_eq!(trigger.range, 8..11);
        apply_trigger_replacement(&mut draft, trigger.range, "@src/live/view.rs");
        assert_eq!(draft.text, "Inspect @src/live/view.rs please");
        assert_eq!(draft.focus, 25);

        let mut cmd = TextEdit::new("/re");
        cmd.set_caret(3);
        let trigger = detect_trigger(&cmd).unwrap();
        apply_trigger_replacement(&mut cmd, trigger.range, "/review");
        assert_eq!(cmd.text, "/review ");
        assert_eq!(cmd.focus, 8);
    }

    #[test]
    fn extracts_existing_mentions_and_trims_sentence_punctuation() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join("src")).unwrap();
        let main_rs = dir.path().join("src/main.rs");
        fs::write(&main_rs, "fn main() {}").unwrap();

        let mentions = extract_file_mentions(
            "Check @src/main.rs, (@src/main.rs), email a@b.com, and @missing.rs.",
            dir.path(),
        );
        assert_eq!(mentions.len(), 1);
        assert_eq!(mentions[0].0, "src/main.rs");
        assert_eq!(mentions[0].1, main_rs.canonicalize().unwrap());

        // An unclosed quoted mention must not suppress later mentions.
        let after_unclosed =
            extract_file_mentions("Check @\"unclosed quote and @src/main.rs", dir.path());
        assert_eq!(after_unclosed.len(), 1);
        assert_eq!(after_unclosed[0].0, "src/main.rs");
    }

    #[test]
    fn mentions_reject_traversal_external_links_and_special_files() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("repo");
        fs::create_dir(&root).unwrap();
        let outside = dir.path().join("outside.txt");
        fs::write(&outside, "private").unwrap();
        std::os::unix::fs::symlink(&outside, root.join("link")).unwrap();
        let fifo = root.join("pipe");
        assert!(
            std::process::Command::new("mkfifo")
                .arg(&fifo)
                .status()
                .unwrap()
                .success()
        );
        fs::write(root.join("inside"), "ok").unwrap();
        let mentions = extract_file_mentions("@../outside.txt @link @pipe @inside", &root);
        assert_eq!(mentions, [("inside".into(), root.join("inside"))]);
        let file = crate::acp::PromptPart::File {
            path: fifo,
            name: "pipe".into(),
            mime_type: None,
        };
        let caps = crate::acp::PromptCapabilities {
            embedded_context: true,
            ..Default::default()
        };
        assert!(
            crate::acp::encode_prompt_blocks(&[file], caps)
                .unwrap_err()
                .contains("regular file")
        );
    }

    #[test]
    fn skill_discovery_skips_special_files_and_limits_frontmatter() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::create_dir(root.join("pipe")).unwrap();
        fs::create_dir(root.join("valid")).unwrap();
        assert!(
            std::process::Command::new("mkfifo")
                .arg(root.join("pipe/SKILL.md"))
                .status()
                .unwrap()
                .success()
        );
        fs::write(
            root.join("valid/SKILL.md"),
            format!(
                "---\nname: short\n{}\ndescription: too late\n---",
                "x".repeat(8192)
            ),
        )
        .unwrap();
        let skills = discover_skills_in_roots(&[root.into()], &[]);
        assert_eq!(skills.len(), 1);
        assert_eq!(skills[0].name, "short");
        assert!(skills[0].description.is_empty());
    }

    #[test]
    fn discovers_local_skills_and_deduplicates_against_acp_commands() {
        let dir = tempfile::tempdir().unwrap();
        let proj_skills = dir.path().join("proj-skills");
        let user_skills = dir.path().join("user-skills");
        fs::create_dir_all(proj_skills.join("review")).unwrap();
        fs::create_dir_all(proj_skills.join("deploy")).unwrap();
        fs::create_dir_all(user_skills.join("deploy")).unwrap();
        fs::create_dir_all(user_skills.join("lint")).unwrap();

        fs::write(
            proj_skills.join("review/SKILL.md"),
            "---\nname: review\ndescription: \"Local review skill\"\n---\nBody",
        )
        .unwrap();
        fs::write(
            proj_skills.join("deploy/SKILL.md"),
            "---\nname: deploy\ndescription: Project deploy helper\n---\nBody",
        )
        .unwrap();
        fs::write(
            user_skills.join("deploy/SKILL.md"),
            "---\nname: deploy\ndescription: Global deploy helper\n---\nBody",
        )
        .unwrap();
        fs::write(
            user_skills.join("lint/SKILL.md"),
            "---\ndescription: Run linter\n---\nBody",
        )
        .unwrap();

        let local = discover_skills_in_roots(&[proj_skills], &[user_skills]);
        assert_eq!(local.len(), 3);
        let deploy = local.iter().find(|s| s.name == "deploy").unwrap();
        assert_eq!(deploy.source, SkillSource::ProjectSkill);
        assert_eq!(deploy.description, "Project deploy helper");
        let lint = local.iter().find(|s| s.name == "lint").unwrap();
        assert_eq!(lint.source, SkillSource::UserSkill);

        let acp_cmds = vec![AvailableCommand {
            name: "review".into(),
            description: "ACP review command".into(),
            input_hint: Some("PR or branch".into()),
        }];
        let merged = merge_and_filter_commands(&acp_cmds, &local, "", 10);
        assert_eq!(merged.len(), 3);
        // ACP command wins over local skill with the same name.
        assert_eq!(merged[0].name, "review");
        assert_eq!(merged[0].source, SkillSource::AcpCommand);
        assert_eq!(merged[0].input_hint.as_deref(), Some("PR or branch"));

        let filtered = merge_and_filter_commands(&acp_cmds, &local, "dep", 10);
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].name, "deploy");
    }
}
