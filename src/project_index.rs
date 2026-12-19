//! Fast, bounded project file indexing and filtering for `@` mentions.

use std::{
    collections::{BTreeSet, VecDeque},
    fs,
    io::Read,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

pub const DEFAULT_MAX_ENTRIES: usize = 5_000;
const MAX_WALK_DEPTH: usize = 12;
const MAX_GIT_STDOUT_BYTES: usize = 8 * 1024 * 1024;

const SKIP_DIRS: &[&str] = &[
    ".git",
    "target",
    "node_modules",
    ".hg",
    ".svn",
    "__pycache__",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectEntry {
    /// Forward-slash relative path from project root (e.g. `src/live/mod.rs` or `src/live`).
    pub path: String,
    pub is_dir: bool,
}

pub fn collect_project_entries(root: &Path, max_entries: usize) -> Vec<ProjectEntry> {
    if max_entries == 0 || !root.is_dir() {
        return Vec::new();
    }
    if let Some(entries) = collect_via_git(root, max_entries) {
        return entries;
    }
    collect_via_walk(root, max_entries)
}

fn has_skipped_component(rel: &str) -> bool {
    rel.split('/').any(|part| SKIP_DIRS.contains(&part))
}

fn collect_via_git(root: &Path, max_entries: usize) -> Option<Vec<ProjectEntry>> {
    // Only invoke git ls-files when inside a git work tree.
    let in_repo = root.join(".git").exists()
        || Command::new("git")
            .arg("-C")
            .arg(root)
            .args(["rev-parse", "--is-inside-work-tree"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .output()
            .ok()
            .is_some_and(|out| {
                out.status.success() && String::from_utf8_lossy(&out.stdout).trim() == "true"
            });
    if !in_repo {
        return None;
    }

    let mut child = Command::new("git")
        .arg("-C")
        .arg(root)
        .args([
            "ls-files",
            "--cached",
            "--others",
            "--exclude-standard",
            "-z",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut stdout = child.stdout.take()?;
    let mut buf = Vec::new();
    let _ = stdout
        .by_ref()
        .take((MAX_GIT_STDOUT_BYTES + 1) as u64)
        .read_to_end(&mut buf);
    let truncated = buf.len() > MAX_GIT_STDOUT_BYTES;
    if truncated {
        let _ = child.kill();
    }
    let status = child.wait().ok()?;
    if !truncated && !status.success() {
        return None;
    }

    let mut files = BTreeSet::new();
    let mut dirs = BTreeSet::new();
    for raw in buf.split(|&b| b == 0) {
        if raw.is_empty() {
            continue;
        }
        let Ok(path) = std::str::from_utf8(raw) else {
            continue;
        };
        let normalized = path.trim_matches('/');
        if normalized.is_empty() || has_skipped_component(normalized) {
            continue;
        }
        let mut prefix = normalized;
        while let Some((parent, _)) = prefix.rsplit_once('/') {
            if !dirs.insert(parent.to_owned()) {
                break;
            }
            prefix = parent;
        }
        files.insert(normalized.to_owned());
        if files.len() >= max_entries {
            break;
        }
    }

    let mut entries = Vec::with_capacity((files.len() + dirs.len()).min(max_entries));
    for path in files {
        if entries.len() >= max_entries {
            break;
        }
        entries.push(ProjectEntry {
            path,
            is_dir: false,
        });
    }
    for path in dirs {
        if entries.len() >= max_entries {
            break;
        }
        entries.push(ProjectEntry { path, is_dir: true });
    }
    entries.sort_by(|a, b| {
        depth_of(&a.path)
            .cmp(&depth_of(&b.path))
            .then_with(|| a.path.cmp(&b.path))
    });
    Some(entries)
}

#[derive(Debug, Clone)]
struct IgnoreRule {
    base: String,
    pattern: String,
    negated: bool,
    dir_only: bool,
    anchored: bool,
}

impl IgnoreRule {
    fn parse(base: &str, raw_line: &str) -> Option<Self> {
        let line = raw_line.trim_end_matches('\r');
        if line.is_empty() || line.starts_with('#') {
            return None;
        }
        let mut pat = line;
        let negated = if let Some(rest) = pat.strip_prefix('!') {
            pat = rest;
            true
        } else {
            false
        };
        let dir_only = if let Some(rest) = pat.strip_suffix('/') {
            pat = rest;
            true
        } else {
            false
        };
        let anchored = if let Some(rest) = pat.strip_prefix('/') {
            pat = rest;
            true
        } else {
            pat.contains('/')
        };
        if pat.is_empty() {
            return None;
        }
        Some(Self {
            base: base.to_owned(),
            pattern: pat.to_owned(),
            negated,
            dir_only,
            anchored,
        })
    }

    fn matches(&self, rel: &str, is_dir: bool) -> bool {
        if self.dir_only && !is_dir {
            return false;
        }
        let scoped = if self.base.is_empty() {
            rel
        } else if let Some(rest) = rel.strip_prefix(&self.base) {
            let Some(rest) = rest.strip_prefix('/') else {
                return false;
            };
            rest
        } else {
            return false;
        };
        if self.anchored {
            glob_match(&self.pattern, scoped)
        } else {
            let name = scoped.rsplit('/').next().unwrap_or(scoped);
            glob_match(&self.pattern, name) || glob_match(&self.pattern, scoped)
        }
    }
}

fn load_gitignore(dir: &Path, rel_base: &str) -> Vec<IgnoreRule> {
    let Ok(text) = fs::read_to_string(dir.join(".gitignore")) else {
        return Vec::new();
    };
    text.lines()
        .filter_map(|line| IgnoreRule::parse(rel_base, line))
        .collect()
}

fn is_ignored(rules: &[IgnoreRule], rel: &str, is_dir: bool) -> bool {
    let mut ignored = false;
    for rule in rules {
        if rule.matches(rel, is_dir) {
            ignored = !rule.negated;
        }
    }
    ignored
}

fn glob_match(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = text.chars().collect();
    glob_match_slice(&p, &t)
}

fn glob_match_slice(p: &[char], t: &[char]) -> bool {
    if p.is_empty() {
        return t.is_empty();
    }
    if p.len() >= 2 && p[0] == '*' && p[1] == '*' {
        let mut rest = &p[2..];
        if rest.first() == Some(&'/') {
            rest = &rest[1..];
        }
        if glob_match_slice(rest, t) {
            return true;
        }
        for i in 0..=t.len() {
            if glob_match_slice(rest, &t[i..]) {
                return true;
            }
        }
        return false;
    }
    match p[0] {
        '*' => {
            if glob_match_slice(&p[1..], t) {
                return true;
            }
            for i in 0..t.len() {
                if t[i] == '/' {
                    break;
                }
                if glob_match_slice(&p[1..], &t[i + 1..]) {
                    return true;
                }
            }
            false
        }
        '?' => !t.is_empty() && t[0] != '/' && glob_match_slice(&p[1..], &t[1..]),
        ch => !t.is_empty() && t[0] == ch && glob_match_slice(&p[1..], &t[1..]),
    }
}

fn collect_via_walk(root: &Path, max_entries: usize) -> Vec<ProjectEntry> {
    let max_visited = max_entries.saturating_mul(6).max(10_000);
    let mut entries = Vec::new();
    let mut visited = 0usize;

    let root_rules = load_gitignore(root, "");
    let mut queue: VecDeque<(PathBuf, String, usize, Vec<IgnoreRule>)> = VecDeque::new();
    queue.push_back((root.to_path_buf(), String::new(), 0, root_rules));

    while let Some((dir, rel_dir, depth, rules)) = queue.pop_front() {
        if entries.len() >= max_entries || visited >= max_visited {
            break;
        }
        let Ok(read_dir) = fs::read_dir(&dir) else {
            continue;
        };
        let mut children: Vec<_> = read_dir.flatten().collect();
        children.sort_by_key(|e| e.file_name());

        for child in children {
            visited += 1;
            if entries.len() >= max_entries || visited >= max_visited {
                break;
            }
            let Ok(ft) = child.file_type() else {
                continue;
            };
            if ft.is_symlink() {
                continue;
            }
            let name = child.file_name();
            let Some(name_str) = name.to_str() else {
                continue;
            };
            let is_dir = ft.is_dir();
            if is_dir && SKIP_DIRS.contains(&name_str) {
                continue;
            }
            let rel = if rel_dir.is_empty() {
                name_str.to_owned()
            } else {
                format!("{rel_dir}/{name_str}")
            };
            if is_ignored(&rules, &rel, is_dir) {
                continue;
            }
            if is_dir {
                entries.push(ProjectEntry {
                    path: rel.clone(),
                    is_dir: true,
                });
                if depth + 1 < MAX_WALK_DEPTH {
                    let mut child_rules = rules.clone();
                    let extra = load_gitignore(&child.path(), &rel);
                    if !extra.is_empty() {
                        child_rules.extend(extra);
                    }
                    queue.push_back((child.path(), rel, depth + 1, child_rules));
                }
            } else if ft.is_file() {
                entries.push(ProjectEntry {
                    path: rel,
                    is_dir: false,
                });
            }
        }
    }

    entries.sort_by(|a, b| {
        depth_of(&a.path)
            .cmp(&depth_of(&b.path))
            .then_with(|| a.path.cmp(&b.path))
    });
    entries
}

fn depth_of(path: &str) -> usize {
    path.bytes().filter(|&b| b == b'/').count()
}

pub fn filter_project_entries<'a>(
    entries: &'a [ProjectEntry],
    query: &str,
    limit: usize,
) -> Vec<&'a ProjectEntry> {
    if limit == 0 {
        return Vec::new();
    }
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return entries.iter().take(limit).collect();
    }
    let needle = trimmed.to_ascii_lowercase();
    let mut scored: Vec<((u8, usize, usize, &str), &'a ProjectEntry)> = entries
        .iter()
        .filter_map(|entry| {
            let score = match_score(&entry.path, &needle)?;
            Some((
                (
                    score,
                    usize::from(entry.is_dir),
                    entry.path.len(),
                    entry.path.as_str(),
                ),
                entry,
            ))
        })
        .collect();
    scored.sort_by(|a, b| a.0.cmp(&b.0));
    scored.into_iter().take(limit).map(|(_, e)| e).collect()
}

fn match_score(path: &str, needle: &str) -> Option<u8> {
    let lower = path.to_ascii_lowercase();
    let basename = lower.rsplit('/').next().unwrap_or(&lower);
    if lower == needle || basename == needle {
        return Some(0);
    }
    if basename.starts_with(needle) {
        return Some(1);
    }
    if lower.starts_with(needle) {
        return Some(2);
    }
    if basename.contains(needle) {
        return Some(3);
    }
    if lower.contains(needle) {
        return Some(4);
    }
    if is_subsequence(&lower, needle) {
        return Some(5);
    }
    None
}

fn is_subsequence(haystack: &str, needle: &str) -> bool {
    let mut chars = haystack.chars();
    for target in needle.chars() {
        if !chars.any(|c| c == target) {
            return false;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn non_git_walk_skips_heavy_dirs_and_respects_gitignore_and_caps() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();

        fs::write(root.join(".gitignore"), "*.log\nbuild/\n!important.log\n").unwrap();
        fs::create_dir_all(root.join("src/live")).unwrap();
        fs::create_dir_all(root.join("target/debug")).unwrap();
        fs::create_dir_all(root.join("node_modules/pkg")).unwrap();
        fs::create_dir_all(root.join(".git/objects")).unwrap();
        fs::create_dir_all(root.join("build")).unwrap();

        fs::write(root.join("src/main.rs"), "fn main() {}").unwrap();
        fs::write(root.join("src/live/view.rs"), "// view").unwrap();
        fs::write(root.join("debug.log"), "ignored").unwrap();
        fs::write(root.join("important.log"), "kept").unwrap();
        fs::write(root.join("build/out.txt"), "ignored").unwrap();
        fs::write(root.join("target/debug/bin"), "ignored").unwrap();
        fs::write(root.join("node_modules/pkg/index.js"), "ignored").unwrap();
        fs::write(root.join(".git/objects/abc"), "ignored").unwrap();

        let entries = collect_via_walk(root, 100);
        let paths: Vec<&str> = entries.iter().map(|e| e.path.as_str()).collect();
        assert!(paths.contains(&"src/main.rs"), "got {paths:?}");
        assert!(paths.contains(&"src/live/view.rs"), "got {paths:?}");
        assert!(paths.contains(&"src/live"), "got {paths:?}");
        assert!(paths.contains(&"important.log"), "got {paths:?}");
        assert!(!paths.contains(&"debug.log"), "got {paths:?}");
        assert!(
            !paths.iter().any(|p| p.starts_with("build")),
            "got {paths:?}"
        );
        assert!(
            !paths.iter().any(|p| p.starts_with("target")),
            "got {paths:?}"
        );
        assert!(
            !paths.iter().any(|p| p.starts_with("node_modules")),
            "got {paths:?}"
        );
        assert!(
            !paths.iter().any(|p| *p == ".git" || p.starts_with(".git/")),
            "got {paths:?}"
        );

        // Safe cap holds strictly.
        let capped = collect_via_walk(root, 2);
        assert_eq!(capped.len(), 2);
    }

    #[test]
    fn git_index_respects_gitignore_and_includes_untracked_files_and_dirs() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();

        let status = Command::new("git")
            .arg("-C")
            .arg(root)
            .arg("init")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        if status.is_err() || !status.unwrap().success() {
            return;
        }

        fs::write(root.join(".gitignore"), "ignored.txt\n").unwrap();
        fs::create_dir_all(root.join("src/sub")).unwrap();
        fs::write(root.join("src/sub/mod.rs"), "pub fn hi() {}").unwrap();
        fs::write(root.join("ignored.txt"), "secret").unwrap();
        fs::create_dir_all(root.join("target")).unwrap();
        fs::write(root.join("target/artifact"), "skip").unwrap();

        let entries = collect_project_entries(root, 100);
        let paths: Vec<&str> = entries.iter().map(|e| e.path.as_str()).collect();
        assert!(paths.contains(&"src/sub/mod.rs"), "got {paths:?}");
        assert!(paths.contains(&"src/sub"), "got {paths:?}");
        assert!(paths.contains(&"src"), "got {paths:?}");
        assert!(!paths.contains(&"ignored.txt"), "got {paths:?}");
        assert!(
            !paths.iter().any(|p| p.starts_with("target")),
            "got {paths:?}"
        );
    }

    #[test]
    fn filter_ranks_exact_prefix_substring_and_fuzzy_matches() {
        let entries = vec![
            ProjectEntry {
                path: "src/live/view.rs".into(),
                is_dir: false,
            },
            ProjectEntry {
                path: "src/live".into(),
                is_dir: true,
            },
            ProjectEntry {
                path: "src/main.rs".into(),
                is_dir: false,
            },
            ProjectEntry {
                path: "README.md".into(),
                is_dir: false,
            },
        ];

        let all = filter_project_entries(&entries, "", 10);
        assert_eq!(all.len(), 4);

        let prefix = filter_project_entries(&entries, "view", 10);
        assert_eq!(prefix[0].path, "src/live/view.rs");

        let fuzzy = filter_project_entries(&entries, "slv", 10);
        assert_eq!(fuzzy[0].path, "src/live/view.rs");

        let exact = filter_project_entries(&entries, "readme.md", 10);
        assert_eq!(exact[0].path, "README.md");

        assert!(filter_project_entries(&entries, "zzzz", 10).is_empty());
    }
}
