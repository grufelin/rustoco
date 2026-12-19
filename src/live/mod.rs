mod forms;
mod transcript;
mod view;

use crate::{
    acp::{
        MAX_IMAGE_ATTACHMENT_BYTES, PromptPart, format_byte_size, infer_mime_type, is_image_path,
    },
    appearance::{AppearancePreference, MAX_TEXT_SIZE, MIN_TEXT_SIZE, ThemePreference},
    composer_suggest::{
        CommandSuggestion, ComposerTrigger, TriggerKind, apply_trigger_replacement, detect_trigger,
        discover_local_skills, extract_file_mentions, merge_and_filter_commands,
    },
    icons, platform,
    project_index::{
        DEFAULT_MAX_ENTRIES, ProjectEntry, collect_project_entries, filter_project_entries,
    },
    rendering::RenderPreference,
    session::{Phase, PromptSubmission, Session},
    storage::{
        Agent, AgentEntry, AttachmentKind, Project, SavedAttachment, Store, expand_user_path,
        next_project_id, normalize_path, project_name_from_path, validate_new_project_dir,
    },
};
use rune::{ClipboardContent, ClipboardImage, Key, KeyEvent, Mods, TextEdit, Tx, Waker};
use runestone::shell::{Action, Overlay, Shell};
use std::{
    cmp::Reverse,
    collections::{BTreeMap, HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};
use transcript::{ComposerAttachment, Conversation};

const PROJECT_INDEX_TTL: Duration = Duration::from_secs(15);
const SKILLS_CACHE_TTL: Duration = Duration::from_secs(15);
const SUGGEST_LIMIT: usize = 24;

#[derive(PartialEq, Eq, Clone, Copy, Debug)]
enum Page {
    Empty,
    Settings,
    Session(usize),
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum MenuTarget {
    Project(String),
    Session(usize),
    ComposerAgent(usize),
    ComposerConfig { conv_id: usize, config_id: String },
    ComposerAttach(usize),
}

struct ProjectIndexCache {
    entries: Vec<ProjectEntry>,
    indexed_at: Instant,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ComposerSuggestState {
    conv_id: usize,
    trigger: ComposerTrigger,
    selected: usize,
}

enum SuggestList {
    Mentions {
        items: Vec<ProjectEntry>,
        loading: bool,
    },
    Commands(Vec<CommandSuggestion>),
}

impl SuggestList {
    fn len(&self) -> usize {
        match self {
            Self::Mentions { items, .. } => items.len(),
            Self::Commands(items) => items.len(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum ProjectAttention {
    Unread = 1,
    Running = 2,
    Disconnected = 3,
    NeedsPermission = 4,
}

const DIALOG_ADD_PROJECT: Overlay = Overlay::Dialog {
    id: "add-project",
    title: "Add project",
};
const DIALOG_RENAME_SESSION: Overlay = Overlay::Dialog {
    id: "rename-session",
    title: "Rename session",
};
const DIALOG_DELETE_SESSION: Overlay = Overlay::Dialog {
    id: "delete-session",
    title: "Delete session",
};
const DIALOG_REMOVE_PROJECT: Overlay = Overlay::Dialog {
    id: "remove-project",
    title: "Remove project",
};

struct App {
    shell: Shell,
    actions: Vec<Action<Self>>,
    appearance: AppearancePreference,
    rendering: RenderPreference,
    store: Option<Store>,
    agent_entries: Vec<AgentEntry>,
    agents: Vec<Agent>,
    agents_load_failed: bool,
    agents_error: Option<String>,
    projects: Vec<Project>,
    projects_load_failed: bool,
    orphans_expanded: bool,
    sessions: Vec<Conversation>,
    next_session_id: usize,
    page: Page,
    last_session: Option<usize>,
    form: forms::Form,
    menu_target: Option<MenuTarget>,
    attach_path_input: TextEdit,
    attach_error: Option<String>,
    file_picker: Option<(usize, mpsc::Receiver<Result<Vec<PathBuf>, String>>)>,
    next_clipboard_image_id: u64,
    project_index_cache: HashMap<PathBuf, ProjectIndexCache>,
    project_index_pending: HashMap<PathBuf, mpsc::Receiver<Vec<ProjectEntry>>>,
    skills_cache: HashMap<PathBuf, (Instant, Vec<CommandSuggestion>)>,
    suggest: Option<ComposerSuggestState>,
    suggest_dismissed: Option<(usize, usize)>,
    add_project_path: TextEdit,
    add_project_name: TextEdit,
    folder_picker: Option<mpsc::Receiver<Result<Option<PathBuf>, String>>>,
    rename_target: Option<usize>,
    rename_input: TextEdit,
    delete_target: Option<usize>,
    remove_project_target: Option<String>,
    dialog_error: Option<String>,
    error: Option<String>,
    waker: Option<Waker>,
}

impl App {
    fn new() -> Self {
        Self::load(Store::open(), RenderPreference::load())
    }

    fn load(storage: std::io::Result<Store>, rendering: RenderPreference) -> Self {
        let mut shell = Shell::new(rune_adwaita::theme());
        shell.appearance.set_text_weight(Some(400.));
        shell.sidebar_ratio = 0.24;

        let mut error = None;
        let mut appearance = AppearancePreference::default();
        let mut agent_entries = vec![];
        let mut agents = vec![];
        let mut agents_load_failed = false;
        let mut agents_error = None;
        let mut projects = vec![];
        let mut projects_load_failed = false;
        let mut sessions = vec![];
        let mut next_session_id = 0usize;

        let store = match storage {
            Ok(store) => {
                appearance = AppearancePreference::from_config_dir(&store.0);
                match store.agent_entries() {
                    Ok(entries) => {
                        agents = entries.iter().map(|entry| entry.agent.clone()).collect();
                        agent_entries = entries;
                    }
                    Err(e) => {
                        let msg = format!("Cannot load agents.json: {e}");
                        agents_load_failed = true;
                        agents_error = Some(msg.clone());
                        error = Some(msg);
                    }
                }
                let had_projects_file = store.has_projects_file();
                match store.projects() {
                    Ok(loaded) => projects = loaded,
                    Err(e) => {
                        projects_load_failed = true;
                        error = Some(format!("Cannot load projects.json: {e}"));
                    }
                }
                match store.histories() {
                    Ok(histories) => {
                        for (path, record) in histories {
                            match record {
                                Ok(h) => {
                                    let id = next_session_id;
                                    next_session_id += 1;
                                    sessions.push(Conversation::new(id, Session::restore(path, h)));
                                }
                                Err(e) => {
                                    error = Some(format!("Cannot read {}: {e}", path.display()))
                                }
                            }
                        }
                    }
                    Err(e) => error = Some(format!("Cannot read sessions: {e}")),
                }

                // One-time migration: adopt existing sessions' directories as projects
                // when projects.json does not exist yet.
                if !had_projects_file && !projects_load_failed && !sessions.is_empty() {
                    let mut migrated = false;
                    for conv in &sessions {
                        let cwd = normalize_path(&conv.session.history.cwd);
                        if !projects.iter().any(|p| normalize_path(&p.path) == cwd) {
                            let id = next_project_id(&projects);
                            projects.push(Project {
                                id,
                                name: project_name_from_path(&cwd),
                                path: cwd,
                                expanded: true,
                                default_agent: None,
                                agent_defaults: BTreeMap::new(),
                            });
                            migrated = true;
                        }
                    }
                    if migrated && let Err(e) = store.save_projects(&projects) {
                        error = Some(format!("Cannot save projects.json: {e}"));
                    }
                }
                Some(store)
            }
            Err(e) => {
                error = Some(e.to_string());
                None
            }
        };

        let saved_appearance = appearance.saved();
        shell
            .appearance
            .set_initial_scheme(saved_appearance.theme.color_scheme());
        shell
            .appearance
            .set_base_size(Some(f32::from(saved_appearance.text_size)));
        shell.appearance.reduced_motion = saved_appearance.reduced_motion;

        let mut app = Self {
            shell,
            actions: vec![
                Action::new("new", "New session", "mod+n", |s: &mut Self, tx| {
                    s.new_session_shortcut(tx)
                }),
                Action::new("add-project", "Add project", "mod+o", |s: &mut Self, tx| {
                    s.open_add_project_dialog(tx)
                }),
                Action::new("settings", "Settings", "mod+i", |s: &mut Self, tx| {
                    s.toggle_settings(tx)
                }),
            ],
            appearance,
            rendering,
            store,
            agent_entries,
            agents,
            agents_load_failed,
            agents_error,
            projects,
            projects_load_failed,
            orphans_expanded: true,
            sessions,
            next_session_id,
            page: Page::Empty,
            last_session: None,
            form: forms::Form::new(),
            menu_target: None,
            attach_path_input: TextEdit::default(),
            attach_error: None,
            file_picker: None,
            next_clipboard_image_id: 0,
            project_index_cache: HashMap::new(),
            project_index_pending: HashMap::new(),
            skills_cache: HashMap::new(),
            suggest: None,
            suggest_dismissed: None,
            add_project_path: TextEdit::default(),
            add_project_name: TextEdit::default(),
            folder_picker: None,
            rename_target: None,
            rename_input: TextEdit::default(),
            delete_target: None,
            remove_project_target: None,
            dialog_error: None,
            error,
            waker: None,
        };

        if let Some(first) = app.most_recent_session_id() {
            app.page = Page::Session(first);
            app.last_session = Some(first);
        } else if let Some(project_id) = app.projects.first().map(|p| p.id.clone()) {
            let id = app.create_draft_in_project(&project_id);
            if let Some(id) = id {
                app.page = Page::Session(id);
                app.last_session = Some(id);
            }
        }
        app
    }

    fn show(&mut self, page: Page) {
        if let Page::Session(id) = page {
            self.last_session = Some(id);
        }
        self.page = page;
        self.error = None;
    }

    fn toggle_settings(&mut self, tx: &mut Tx) {
        if self.page == Page::Settings {
            self.leave_settings(tx);
        } else {
            self.show(Page::Settings);
        }
    }

    fn leave_settings(&mut self, tx: &mut Tx) {
        let target = self
            .last_session
            .filter(|&id| self.find_session(id).is_some())
            .or_else(|| self.most_recent_session_id());
        match target {
            Some(id) => self.select(id, tx),
            None => self.show(Page::Empty),
        }
    }

    fn set_agent_entries(&mut self, entries: Vec<AgentEntry>) {
        self.agents = entries.iter().map(|entry| entry.agent.clone()).collect();
        self.agent_entries = entries;
    }

    fn set_theme(&mut self, theme: ThemePreference, tx: &mut Tx) {
        self.shell.appearance.set_scheme(theme.color_scheme(), tx);
        let mut next = self.appearance.saved();
        next.theme = theme;
        self.appearance.save(next);
    }

    fn set_text_size(&mut self, size: u16) {
        let clamped = size.clamp(MIN_TEXT_SIZE, MAX_TEXT_SIZE);
        self.shell
            .appearance
            .set_base_size(Some(f32::from(clamped)));
        let mut next = self.appearance.saved();
        next.text_size = clamped;
        self.appearance.save(next);
    }

    fn set_reduced_motion(&mut self, reduced: bool, tx: &mut Tx) {
        self.shell.appearance.reduced_motion = Some(reduced);
        tx.settle();
        let mut next = self.appearance.saved();
        next.reduced_motion = Some(reduced);
        self.appearance.save(next);
    }

    fn active_session_id(&self) -> Option<usize> {
        match self.page {
            Page::Session(id) => Some(id),
            _ => None,
        }
    }

    fn find_session(&self, id: usize) -> Option<&Conversation> {
        self.sessions.iter().find(|c| c.id == id)
    }

    fn find_session_mut(&mut self, id: usize) -> Option<&mut Conversation> {
        self.sessions.iter_mut().find(|c| c.id == id)
    }

    fn current_mut(&mut self) -> Option<&mut Conversation> {
        let id = self.active_session_id()?;
        self.find_session_mut(id)
    }

    fn most_recent_session_id(&self) -> Option<usize> {
        self.sessions
            .iter()
            .max_by_key(|c| (c.session.history.updated_at, c.id))
            .map(|c| c.id)
    }

    fn project_for_cwd(&self, cwd: &Path) -> Option<&Project> {
        let norm = normalize_path(cwd);
        self.projects
            .iter()
            .find(|p| normalize_path(&p.path) == norm)
    }

    fn project_for_cwd_mut(&mut self, cwd: &Path) -> Option<&mut Project> {
        let norm = normalize_path(cwd);
        self.projects
            .iter_mut()
            .find(|p| normalize_path(&p.path) == norm)
    }

    fn agent_defaults_for(&self, project: &Project, agent: &str) -> BTreeMap<String, String> {
        project
            .agent_defaults
            .get(agent)
            .cloned()
            .unwrap_or_default()
    }

    fn sessions_for_project(&self, project: &Project) -> Vec<&Conversation> {
        let target = normalize_path(&project.path);
        let mut list: Vec<&Conversation> = self
            .sessions
            .iter()
            .filter(|c| normalize_path(&c.session.history.cwd) == target)
            .collect();
        list.sort_by_key(|c| (Reverse(c.session.history.updated_at), Reverse(c.id)));
        list
    }

    fn orphan_sessions(&self) -> Vec<&Conversation> {
        let project_paths: Vec<PathBuf> = self
            .projects
            .iter()
            .map(|p| normalize_path(&p.path))
            .collect();
        let mut list: Vec<&Conversation> = self
            .sessions
            .iter()
            .filter(|c| {
                let norm = normalize_path(&c.session.history.cwd);
                !project_paths.iter().any(|p| p == &norm)
            })
            .collect();
        list.sort_by_key(|c| (Reverse(c.session.history.updated_at), Reverse(c.id)));
        list
    }

    fn attention_for(list: &[&Conversation]) -> Option<ProjectAttention> {
        list.iter()
            .filter_map(|c| {
                if !c.session.requests.is_empty() {
                    Some(ProjectAttention::NeedsPermission)
                } else if c.session.is_active() {
                    Some(ProjectAttention::Running)
                } else if c.unread {
                    Some(ProjectAttention::Unread)
                } else if matches!(c.session.phase, Phase::Disconnected { .. }) {
                    Some(ProjectAttention::Disconnected)
                } else {
                    None
                }
            })
            .max()
    }

    fn visible_sidebar_session_ids(&self) -> Vec<usize> {
        let mut ids = Vec::new();
        for project in &self.projects {
            if project.expanded {
                ids.extend(self.sessions_for_project(project).into_iter().map(|c| c.id));
            }
        }
        if self.orphans_expanded {
            ids.extend(self.orphan_sessions().into_iter().map(|c| c.id));
        }
        ids
    }

    fn step_sidebar_session(&mut self, delta: isize, tx: &mut Tx) -> bool {
        let visible = self.visible_sidebar_session_ids();
        if visible.is_empty() {
            return false;
        }
        let next_idx = match self
            .active_session_id()
            .and_then(|id| visible.iter().position(|&v| v == id))
        {
            Some(pos) => (pos as isize + delta).clamp(0, visible.len() as isize - 1) as usize,
            None => 0,
        };
        let target = visible[next_idx];
        if self.active_session_id() == Some(target) {
            return false;
        }
        self.select(target, tx);
        tx.focus(format!("session-{target}"), false);
        true
    }

    fn default_agent_for(&self, project: &Project) -> String {
        if let Some(preferred) = &project.default_agent
            && self.agents.iter().any(|a| &a.name == preferred)
        {
            return preferred.clone();
        }
        self.agents
            .first()
            .map(|a| a.name.clone())
            .unwrap_or_default()
    }

    fn has_agent(&self, name: &str) -> bool {
        !name.is_empty() && self.agents.iter().any(|a| a.name == name)
    }

    fn save_projects(&mut self) {
        if self.projects_load_failed {
            return;
        }
        let Some(store) = &self.store else {
            return;
        };
        if let Err(e) = store.save_projects(&self.projects) {
            self.error = Some(format!("Cannot save projects.json: {e}"));
        }
    }

    fn toggle_project(&mut self, project_id: &str) {
        if let Some(project) = self.projects.iter_mut().find(|p| p.id == project_id) {
            project.expanded = !project.expanded;
            self.save_projects();
        }
    }

    fn create_draft_in_project(&mut self, project_id: &str) -> Option<usize> {
        let project = self.projects.iter().find(|p| p.id == project_id)?.clone();
        let norm = normalize_path(&project.path);
        // Reuse an untouched blank draft in the same project instead of stacking blanks.
        if let Some(existing) = self.sessions.iter().find(|c| {
            c.session.phase == Phase::Draft
                && !c.session.is_persisted()
                && c.session.history.auto_title
                && c.draft.text.trim().is_empty()
                && c.attachments.is_empty()
                && normalize_path(&c.session.history.cwd) == norm
        }) {
            return Some(existing.id);
        }
        let agent = self.default_agent_for(&project);
        let defaults = self.agent_defaults_for(&project, &agent);
        let id = self.next_session_id;
        self.next_session_id += 1;
        let session = Session::draft_with_defaults(project.path.clone(), agent, defaults);
        self.sessions.push(Conversation::new(id, session));
        Some(id)
    }

    fn new_draft_in_project(&mut self, project_id: &str, tx: &mut Tx) {
        if let Some(project) = self.projects.iter_mut().find(|p| p.id == project_id)
            && !project.expanded
        {
            project.expanded = true;
            self.save_projects();
        }
        if let Some(id) = self.create_draft_in_project(project_id) {
            self.select(id, tx);
            tx.focus("draft", false);
        }
    }

    fn new_session_shortcut(&mut self, tx: &mut Tx) {
        let target_project = self
            .active_session_id()
            .and_then(|id| self.find_session(id))
            .and_then(|c| self.project_for_cwd(&c.session.history.cwd))
            .or_else(|| self.projects.first())
            .map(|p| p.id.clone());
        match target_project {
            Some(project_id) => self.new_draft_in_project(&project_id, tx),
            None => self.open_add_project_dialog(tx),
        }
    }

    fn select(&mut self, id: usize, tx: &mut Tx) {
        let Some(conv) = self.find_session_mut(id) else {
            return;
        };
        conv.unread = false;
        let transcript = conv.transcript.clone();
        if matches!(
            self.menu_target,
            Some(
                MenuTarget::ComposerAgent(_)
                    | MenuTarget::ComposerConfig { .. }
                    | MenuTarget::ComposerAttach(_)
            )
        ) || self.is_suggest_popover_open()
        {
            self.menu_target = None;
            self.suggest = None;
            self.suggest_dismissed = None;
            self.shell.overlays.dismiss(tx);
        }
        self.show(Page::Session(id));
        tx.instant();
        transcript.restore(tx);
    }

    fn open_add_project_dialog(&mut self, tx: &mut Tx) {
        self.add_project_path = TextEdit::default();
        self.add_project_name = TextEdit::default();
        self.dialog_error = None;
        self.folder_picker = None;
        self.shell.overlays.open(DIALOG_ADD_PROJECT, tx);
        tx.focus("add-project-path", false);
    }

    fn browse_project_folder(&mut self) {
        if self.folder_picker.is_some() {
            return;
        }
        let initial = {
            let raw = self.add_project_path.text.trim();
            if raw.is_empty() {
                None
            } else {
                Some(expand_user_path(raw))
            }
        };
        let (sender, receiver) = mpsc::channel();
        let wake = self.waker.clone();
        self.folder_picker = Some(receiver);
        self.dialog_error = None;
        thread::spawn(move || {
            let result = platform::pick_directory(initial.as_deref());
            let _ = sender.send(result);
            if let Some(w) = wake {
                w();
            }
        });
    }

    fn confirm_add_project(&mut self, tx: &mut Tx) {
        let Some(store) = &self.store else {
            self.dialog_error = Some("No writable config directory".into());
            return;
        };
        if self.projects_load_failed {
            self.dialog_error = Some("Fix projects.json before adding projects".into());
            return;
        }
        let canonical = match validate_new_project_dir(&self.add_project_path.text, &self.projects)
        {
            Ok(path) => path,
            Err(err) => {
                self.dialog_error = Some(err);
                return;
            }
        };
        let custom_name = self.add_project_name.text.trim();
        let name = if custom_name.is_empty() {
            project_name_from_path(&canonical)
        } else {
            custom_name.to_owned()
        };
        let project = Project {
            id: next_project_id(&self.projects),
            name,
            path: canonical.clone(),
            expanded: true,
            default_agent: None,
            agent_defaults: BTreeMap::new(),
        };
        if let Err(e) = store.projects() {
            self.dialog_error = Some(format!("Check projects.json: {e}"));
            return;
        }
        let mut updated = self.projects.clone();
        updated.push(project.clone());
        if let Err(e) = store.save_projects(&updated) {
            self.dialog_error = Some(format!("Cannot save projects.json: {e}"));
            return;
        }
        self.projects = updated;
        self.dialog_error = None;
        self.folder_picker = None;
        self.shell.overlays.dismiss(tx);

        // If saved sessions already exist for this directory, select the newest one;
        // otherwise open a fresh draft session ready to prompt.
        let existing_id = self.sessions_for_project(&project).first().map(|c| c.id);
        match existing_id {
            Some(id) => self.select(id, tx),
            None => self.new_draft_in_project(&project.id, tx),
        }
    }

    fn open_project_menu(&mut self, project_id: String, tx: &mut Tx) {
        let anchor = format!("project-menu-{project_id}");
        self.menu_target = Some(MenuTarget::Project(project_id));
        self.shell
            .overlays
            .open_popover_at("project-menu", anchor, tx);
    }

    fn open_session_menu(&mut self, conv_id: usize, tx: &mut Tx) {
        let anchor = format!("session-menu-{conv_id}");
        self.menu_target = Some(MenuTarget::Session(conv_id));
        self.shell
            .overlays
            .open_popover_at("session-menu", anchor, tx);
    }

    fn open_composer_agent_menu(&mut self, conv_id: usize, tx: &mut Tx) {
        let Some(conv) = self.find_session(conv_id) else {
            return;
        };
        if conv.session.phase != Phase::Draft || self.agents.is_empty() {
            return;
        }
        self.menu_target = Some(MenuTarget::ComposerAgent(conv_id));
        self.shell
            .overlays
            .open_popover_at("composer-agent-menu", "composer-agent", tx);
    }

    fn open_composer_config_menu(&mut self, conv_id: usize, config_id: String, tx: &mut Tx) {
        let Some(conv) = self.find_session(conv_id) else {
            return;
        };
        if conv.session.phase != Phase::Ready || conv.session.is_switching_config() {
            return;
        }
        let anchor = format!("composer-config-{config_id}");
        self.menu_target = Some(MenuTarget::ComposerConfig { conv_id, config_id });
        self.shell
            .overlays
            .open_popover_at("composer-config-menu", anchor, tx);
    }

    fn open_attach_menu(&mut self, conv_id: usize, tx: &mut Tx) {
        let Some(conv) = self.find_session(conv_id) else {
            return;
        };
        if matches!(conv.session.phase, Phase::Running | Phase::Stopping) {
            return;
        }
        self.suggest = None;
        self.attach_path_input = TextEdit::default();
        self.attach_error = None;
        self.menu_target = Some(MenuTarget::ComposerAttach(conv_id));
        self.shell
            .overlays
            .open_popover_at("composer-attach-menu", "composer-attach", tx);
        tx.focus("attach-path-input", false);
    }

    fn browse_attach_files(&mut self, conv_id: usize) {
        if self.file_picker.is_some() {
            return;
        }
        let initial = self
            .find_session(conv_id)
            .map(|c| c.session.history.cwd.clone());
        let (sender, receiver) = mpsc::channel();
        let wake = self.waker.clone();
        self.file_picker = Some((conv_id, receiver));
        self.attach_error = None;
        thread::spawn(move || {
            let result = platform::pick_files(initial.as_deref());
            let _ = sender.send(result);
            if let Some(w) = wake {
                w();
            }
        });
    }

    fn confirm_attach_path(&mut self, conv_id: usize, tx: &mut Tx) {
        let raw = self.attach_path_input.text.trim().to_owned();
        if raw.is_empty() {
            self.attach_error = Some("Enter a file path".into());
            return;
        }
        let Some(cwd) = self
            .find_session(conv_id)
            .map(|c| c.session.history.cwd.clone())
        else {
            return;
        };
        let expanded = expand_user_path(&raw);
        let resolved = if expanded.is_absolute() {
            expanded
        } else {
            cwd.join(expanded)
        };
        match self.attach_file_path(conv_id, resolved) {
            Ok(()) => {
                self.attach_path_input = TextEdit::default();
                self.attach_error = None;
                self.menu_target = None;
                self.shell.overlays.dismiss(tx);
                tx.focus("draft", false);
            }
            Err(err) => {
                self.attach_error = Some(err);
            }
        }
    }

    fn attach_file_path(&mut self, conv_id: usize, path: PathBuf) -> Result<(), String> {
        if !path.exists() {
            return Err(format!("File does not exist: {}", path.display()));
        }
        let meta =
            fs::metadata(&path).map_err(|e| format!("Cannot read {}: {e}", path.display()))?;
        if !meta.is_file() {
            return Err(format!("Path is not a file: {}", path.display()));
        }
        let canonical = path.canonicalize().unwrap_or(path);
        let is_image = is_image_path(&canonical);
        if is_image && meta.len() > MAX_IMAGE_ATTACHMENT_BYTES as u64 {
            return Err(format!(
                "Image {} ({}) exceeds the {} limit.",
                canonical
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| canonical.display().to_string()),
                format_byte_size(meta.len()),
                format_byte_size(MAX_IMAGE_ATTACHMENT_BYTES as u64),
            ));
        }
        let mime_type = infer_mime_type(&canonical).map(str::to_owned);
        let Some(conv) = self.find_session_mut(conv_id) else {
            return Err("Session not found".into());
        };
        if conv
            .attachments
            .iter()
            .any(|att| att.canonical_path() == Some(&canonical))
        {
            return Ok(());
        }
        let cwd = normalize_path(&conv.session.history.cwd);
        let name = canonical
            .strip_prefix(&cwd)
            .ok()
            .map(|rel| rel.to_string_lossy().into_owned())
            .filter(|s| !s.is_empty())
            .or_else(|| {
                canonical
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
            })
            .unwrap_or_else(|| canonical.display().to_string());
        conv.attachments.push(ComposerAttachment::File {
            path: canonical,
            name,
            is_image,
            mime_type,
            bytes: Some(meta.len()),
        });
        self.error = None;
        Ok(())
    }

    fn attach_clipboard_image(
        &mut self,
        conv_id: usize,
        image: &ClipboardImage,
    ) -> Result<(), String> {
        let png = image.png();
        if png.len() > MAX_IMAGE_ATTACHMENT_BYTES {
            return Err(format!(
                "Pasted image ({}) exceeds the {} limit.",
                format_byte_size(png.len() as u64),
                format_byte_size(MAX_IMAGE_ATTACHMENT_BYTES as u64),
            ));
        }
        self.next_clipboard_image_id += 1;
        let id = self.next_clipboard_image_id;
        let Some(conv) = self.find_session_mut(conv_id) else {
            return Err("Session not found".into());
        };
        conv.attachments.push(ComposerAttachment::ClipboardImage {
            id,
            name: format!("clipboard-{id}.png"),
            mime_type: "image/png".into(),
            png_bytes: png.to_vec(),
            size: image.size(),
        });
        self.error = None;
        Ok(())
    }

    fn remove_attachment(&mut self, conv_id: usize, index: usize) {
        if let Some(conv) = self.find_session_mut(conv_id)
            && index < conv.attachments.len()
        {
            conv.attachments.remove(index);
        }
    }

    fn handle_composer_paste(&mut self, content: &ClipboardContent, _tx: &mut Tx) -> bool {
        let Some(conv_id) = self.active_session_id() else {
            return false;
        };
        if !content.files().is_empty() {
            let mut last_err = None;
            for path in content.files() {
                if let Err(err) = self.attach_file_path(conv_id, path.clone()) {
                    last_err = Some(err);
                }
            }
            if let Some(err) = last_err {
                self.error = Some(err);
            }
            return true;
        }
        if let Some(image) = content.image() {
            if let Err(err) = self.attach_clipboard_image(conv_id, image) {
                self.error = Some(err);
            }
            return true;
        }
        false
    }

    fn is_suggest_popover_open(&self) -> bool {
        matches!(
            self.shell.overlays.active(),
            Some(Overlay::Popover {
                id: "composer-suggest",
                ..
            })
        )
    }

    fn ensure_project_index(&mut self, cwd: &Path) {
        let root = normalize_path(cwd);
        let fresh = self
            .project_index_cache
            .get(&root)
            .is_some_and(|c| c.indexed_at.elapsed() < PROJECT_INDEX_TTL);
        if fresh || self.project_index_pending.contains_key(&root) {
            return;
        }
        let (sender, receiver) = mpsc::channel();
        let wake = self.waker.clone();
        let scan_root = root.clone();
        self.project_index_pending.insert(root, receiver);
        thread::spawn(move || {
            let entries = collect_project_entries(&scan_root, DEFAULT_MAX_ENTRIES);
            let _ = sender.send(entries);
            if let Some(w) = wake {
                w();
            }
        });
    }

    fn ensure_local_skills(&mut self, cwd: &Path) {
        let root = normalize_path(cwd);
        let fresh = self
            .skills_cache
            .get(&root)
            .is_some_and(|(at, _)| at.elapsed() < SKILLS_CACHE_TTL);
        if fresh {
            return;
        }
        let skills = discover_local_skills(&root);
        self.skills_cache.insert(root, (Instant::now(), skills));
    }

    fn suggest_items(&self, state: &ComposerSuggestState) -> SuggestList {
        let Some(conv) = self.find_session(state.conv_id) else {
            return SuggestList::Commands(Vec::new());
        };
        let root = normalize_path(&conv.session.history.cwd);
        match state.trigger.kind {
            TriggerKind::Mention => {
                let loading = self.project_index_pending.contains_key(&root);
                let items = self
                    .project_index_cache
                    .get(&root)
                    .map(|cache| {
                        filter_project_entries(&cache.entries, &state.trigger.query, SUGGEST_LIMIT)
                            .into_iter()
                            .cloned()
                            .collect()
                    })
                    .unwrap_or_default();
                SuggestList::Mentions { items, loading }
            }
            TriggerKind::Command => {
                let local = self
                    .skills_cache
                    .get(&root)
                    .map(|(_, skills)| skills.as_slice())
                    .unwrap_or(&[]);
                let items = merge_and_filter_commands(
                    conv.session.available_commands(),
                    local,
                    &state.trigger.query,
                    SUGGEST_LIMIT,
                );
                SuggestList::Commands(items)
            }
        }
    }

    fn sync_composer_suggest(&mut self, tx: &mut Tx) {
        let Some(conv_id) = self.active_session_id() else {
            self.dismiss_composer_suggest(tx, false);
            return;
        };
        let Some((trigger, cwd)) = self.find_session(conv_id).map(|conv| {
            (
                detect_trigger(&conv.draft),
                conv.session.history.cwd.clone(),
            )
        }) else {
            self.dismiss_composer_suggest(tx, false);
            return;
        };

        let Some(trigger) = trigger else {
            self.suggest_dismissed = None;
            self.dismiss_composer_suggest(tx, false);
            return;
        };

        if self.suggest_dismissed == Some((conv_id, trigger.range.start)) {
            self.dismiss_composer_suggest(tx, false);
            return;
        }
        self.suggest_dismissed = None;

        // Avoid stomping a modal dialog or another menu popover.
        if self.shell.overlays.active().is_some() && !self.is_suggest_popover_open() {
            return;
        }

        let selected = match &self.suggest {
            Some(prev)
                if prev.conv_id == conv_id
                    && prev.trigger.kind == trigger.kind
                    && prev.trigger.query == trigger.query =>
            {
                prev.selected
            }
            _ => 0,
        };
        match trigger.kind {
            TriggerKind::Mention => self.ensure_project_index(&cwd),
            TriggerKind::Command => self.ensure_local_skills(&cwd),
        }
        self.suggest = Some(ComposerSuggestState {
            conv_id,
            trigger,
            selected,
        });
        if let Some(state) = self.suggest.clone() {
            let count = self.suggest_items(&state).len();
            if let Some(cur) = self.suggest.as_mut() {
                cur.selected = if count == 0 {
                    0
                } else {
                    cur.selected.min(count - 1)
                };
            }
        }
        self.shell
            .overlays
            .open_passive_popover("composer-suggest", "draft");
    }

    fn dismiss_composer_suggest(&mut self, tx: &mut Tx, remember_suppression: bool) {
        if remember_suppression && let Some(state) = &self.suggest {
            self.suggest_dismissed = Some((state.conv_id, state.trigger.range.start));
        }
        self.suggest = None;
        if self.is_suggest_popover_open() {
            self.shell.overlays.dismiss(tx);
        }
    }

    fn accept_composer_suggestion(&mut self, index: usize, tx: &mut Tx) -> bool {
        let Some(state) = self.suggest.clone() else {
            return false;
        };
        let list = self.suggest_items(&state);
        let inserted = match list {
            SuggestList::Mentions { items, .. } => {
                let Some(entry) = items.get(index) else {
                    return false;
                };
                format!("@{}", entry.path)
            }
            SuggestList::Commands(items) => {
                let Some(cmd) = items.get(index) else {
                    return false;
                };
                format!("/{}", cmd.name)
            }
        };
        let Some(conv) = self.find_session_mut(state.conv_id) else {
            return false;
        };
        apply_trigger_replacement(&mut conv.draft, state.trigger.range, &inserted);
        self.suggest_dismissed = None;
        self.dismiss_composer_suggest(tx, false);
        tx.focus("draft", false);
        true
    }

    fn handle_composer_key_preview(&mut self, ev: &KeyEvent, tx: &mut Tx) -> bool {
        if !self.is_suggest_popover_open() || ev.mods != Mods::default() {
            return false;
        }
        let Some(state) = self.suggest.clone() else {
            return false;
        };
        let count = self.suggest_items(&state).len();
        match ev.key {
            Key::Escape => {
                self.dismiss_composer_suggest(tx, true);
                true
            }
            Key::Down if count > 0 => {
                if let Some(cur) = self.suggest.as_mut() {
                    cur.selected = (cur.selected + 1) % count;
                }
                true
            }
            Key::Up if count > 0 => {
                if let Some(cur) = self.suggest.as_mut() {
                    cur.selected = if cur.selected == 0 {
                        count - 1
                    } else {
                        cur.selected - 1
                    };
                }
                true
            }
            Key::Tab => {
                if count > 0 {
                    let idx = state.selected.min(count - 1);
                    self.accept_composer_suggestion(idx, tx)
                } else {
                    false
                }
            }
            Key::Enter => {
                if count > 0 {
                    let idx = state.selected.min(count - 1);
                    self.accept_composer_suggestion(idx, tx)
                } else {
                    self.dismiss_composer_suggest(tx, true);
                    false
                }
            }
            _ => false,
        }
    }

    fn open_remove_project_dialog(&mut self, project_id: String, tx: &mut Tx) {
        self.remove_project_target = Some(project_id);
        self.dialog_error = None;
        self.shell.overlays.open(DIALOG_REMOVE_PROJECT, tx);
    }

    fn confirm_remove_project(&mut self, tx: &mut Tx) {
        let Some(project_id) = self.remove_project_target.clone() else {
            return;
        };
        let Some(pos) = self.projects.iter().position(|p| p.id == project_id) else {
            self.shell.overlays.dismiss(tx);
            return;
        };
        let project = self.projects[pos].clone();
        let target_path = normalize_path(&project.path);

        // Stop any live agent processes in this project and discard unsent drafts.
        // Saved transcripts remain untouched on disk and accessible under Other sessions.
        let mut discarded_ids = Vec::new();
        for conv in &mut self.sessions {
            if normalize_path(&conv.session.history.cwd) == target_path {
                if !conv.session.is_persisted() && conv.session.phase == Phase::Draft {
                    discarded_ids.push(conv.id);
                } else {
                    conv.session.stop();
                    conv.project();
                }
            }
        }
        self.sessions.retain(|c| !discarded_ids.contains(&c.id));
        self.projects.remove(pos);
        self.save_projects();

        if let Some(active) = self.active_session_id()
            && discarded_ids.contains(&active)
        {
            self.page = self
                .most_recent_session_id()
                .map(Page::Session)
                .unwrap_or(Page::Empty);
        }
        self.remove_project_target = None;
        self.shell.overlays.dismiss(tx);
    }

    fn open_rename_dialog(&mut self, conv_id: usize, tx: &mut Tx) {
        let Some(title) = self
            .find_session(conv_id)
            .map(|c| c.session.history.title.clone())
        else {
            return;
        };
        self.rename_target = Some(conv_id);
        self.rename_input = TextEdit::new(title);
        self.dialog_error = None;
        self.shell.overlays.open(DIALOG_RENAME_SESSION, tx);
        tx.focus("rename-session-input", false);
    }

    fn confirm_rename(&mut self, tx: &mut Tx) {
        let Some(conv_id) = self.rename_target else {
            return;
        };
        let new_title = self.rename_input.text.clone();
        let Some(conv) = self.find_session_mut(conv_id) else {
            self.shell.overlays.dismiss(tx);
            return;
        };
        match conv.session.rename(&new_title) {
            Ok(()) => {
                self.rename_target = None;
                self.dialog_error = None;
                self.shell.overlays.dismiss(tx);
            }
            Err(err) => {
                self.dialog_error = Some(err);
            }
        }
    }

    fn open_delete_dialog(&mut self, conv_id: usize, tx: &mut Tx) {
        if self.find_session(conv_id).is_none() {
            return;
        }
        self.delete_target = Some(conv_id);
        self.dialog_error = None;
        self.shell.overlays.open(DIALOG_DELETE_SESSION, tx);
    }

    fn confirm_delete(&mut self, tx: &mut Tx) {
        let Some(conv_id) = self.delete_target else {
            return;
        };
        let Some(pos) = self.sessions.iter().position(|c| c.id == conv_id) else {
            self.shell.overlays.dismiss(tx);
            return;
        };
        let deleted_cwd = normalize_path(&self.sessions[pos].session.history.cwd);
        if let Some(store) = &self.store {
            if let Err(err) = self.sessions[pos].session.stop_and_delete(store) {
                self.dialog_error = Some(err);
                return;
            }
        } else {
            self.sessions[pos].session.stop();
        }
        self.sessions.remove(pos);

        if self.active_session_id() == Some(conv_id) {
            // Prefer another session in the same project, then any remaining session.
            let next = self
                .sessions
                .iter()
                .filter(|c| normalize_path(&c.session.history.cwd) == deleted_cwd)
                .max_by_key(|c| (c.session.history.updated_at, c.id))
                .map(|c| c.id)
                .or_else(|| self.most_recent_session_id());
            match next {
                Some(id) => self.select(id, tx),
                None => self.show(Page::Empty),
            }
        }
        self.delete_target = None;
        self.dialog_error = None;
        self.shell.overlays.dismiss(tx);
    }

    fn set_draft_agent(&mut self, conv_id: usize, agent_name: String) {
        let cwd = match self.find_session_mut(conv_id) {
            Some(conv) => match conv.session.set_agent(agent_name.clone()) {
                Ok(()) => conv.session.history.cwd.clone(),
                Err(e) => {
                    self.error = Some(e);
                    return;
                }
            },
            None => return,
        };
        let mut defaults = BTreeMap::new();
        let mut projects_changed = false;
        if let Some(project) = self.project_for_cwd_mut(&cwd) {
            if project.default_agent.as_deref() != Some(agent_name.as_str()) {
                project.default_agent = Some(agent_name.clone());
                projects_changed = true;
            }
            if let Some(saved) = project.agent_defaults.get(&agent_name) {
                defaults = saved.clone();
            }
        }
        if let Some(conv) = self.find_session_mut(conv_id) {
            conv.session.set_desired_defaults(defaults);
        }
        if projects_changed {
            self.save_projects();
        }
        self.error = None;
    }

    fn select_config_option(&mut self, conv_id: usize, config_id: String, value: String) {
        let Some(conv) = self.find_session_mut(conv_id) else {
            return;
        };
        self.error = conv.session.set_config_option(&config_id, &value).err();
    }

    fn connect(&mut self, conv_id: usize) {
        let agent_name = match self.find_session(conv_id) {
            Some(c) => c.session.history.agent.clone(),
            None => return,
        };
        let Some(agent) = self.agents.iter().find(|a| a.name == agent_name).cloned() else {
            self.error = Some(format!(
                "Configure {agent_name} in Settings to resume this session."
            ));
            return;
        };
        let wake = self.waker.clone();
        self.error = None;
        if let Some(conv) = self.find_session_mut(conv_id) {
            conv.session.connect(&agent, move || {
                if let Some(w) = &wake {
                    w()
                }
            });
            conv.stderr_expanded = false;
            conv.project();
        }
    }

    fn disconnect(&mut self, conv_id: usize) {
        self.error = None;
        if let Some(conv) = self.find_session_mut(conv_id) {
            conv.session.stop();
            if let Some(failed) = conv.session.take_failed_submission() {
                if conv.draft.text.trim().is_empty() && !failed.text.is_empty() {
                    conv.draft = TextEdit::new(&failed.text);
                }
                if conv.attachments.is_empty()
                    && let Some(prev) = conv.pending_attachments_backup.take()
                {
                    conv.attachments = prev;
                }
            }
            conv.stderr_expanded = false;
            conv.project();
        }
    }

    fn answer_permission(&mut self, conv_id: usize, id: serde_json::Value, option: Option<&str>) {
        if let Some(conv) = self.find_session_mut(conv_id) {
            let err = conv.session.answer(id, option).err();
            conv.project();
            self.error = err;
        }
    }

    fn on_key(&mut self, ev: &KeyEvent, tx: &mut Tx) -> bool {
        if ev.key == Key::Escape && self.is_suggest_popover_open() {
            self.dismiss_composer_suggest(tx, true);
            return true;
        }
        if runestone::shell::on_key(self, ev, tx) {
            return true;
        }
        if self.shell.overlays.active().is_some() || ev.mods != Mods::default() {
            return false;
        }
        if tx.focused() == Some("draft") {
            return false;
        }
        let Some(conv_id) = self.active_session_id() else {
            return false;
        };
        let Some((req_id, option_id)) = self
            .find_session(conv_id)
            .and_then(|c| c.session.requests.front())
            .and_then(|req| match &ev.key {
                Key::Escape => Some((req.id.clone(), None)),
                Key::Text(s) if s.len() == 1 => {
                    let digit = s.as_bytes()[0];
                    if (b'1'..=b'9').contains(&digit) {
                        let idx = (digit - b'1') as usize;
                        req.options
                            .get(idx)
                            .map(|opt| (req.id.clone(), Some(opt.id.clone())))
                    } else {
                        None
                    }
                }
                _ => None,
            })
        else {
            return false;
        };
        self.answer_permission(conv_id, req_id, option_id.as_deref());
        true
    }

    fn poll(&mut self, _: f64, tx: &mut Tx) -> bool {
        let mut changed = false;

        if self.poll_agent_probe() {
            changed = true;
        }

        if let Some(picker) = &self.folder_picker {
            match picker.try_recv() {
                Ok(Ok(Some(path))) => {
                    self.add_project_path = TextEdit::new(path.to_string_lossy().into_owned());
                    self.dialog_error = None;
                    self.folder_picker = None;
                    changed = true;
                }
                Ok(Ok(None)) => {
                    self.folder_picker = None;
                    changed = true;
                }
                Ok(Err(err)) => {
                    self.dialog_error = Some(err);
                    self.folder_picker = None;
                    changed = true;
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.folder_picker = None;
                    changed = true;
                }
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }

        if let Some((conv_id, picker)) = self.file_picker.take() {
            match picker.try_recv() {
                Ok(Ok(paths)) => {
                    let mut last_err = None;
                    for path in paths {
                        if let Err(err) = self.attach_file_path(conv_id, path) {
                            last_err = Some(err);
                        }
                    }
                    if let Some(err) = last_err {
                        self.attach_error = Some(err);
                    } else if matches!(self.menu_target, Some(MenuTarget::ComposerAttach(id)) if id == conv_id)
                    {
                        self.menu_target = None;
                        self.attach_error = None;
                        self.shell.overlays.dismiss(tx);
                    }
                    changed = true;
                }
                Ok(Err(err)) => {
                    self.attach_error = Some(err);
                    changed = true;
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    changed = true;
                }
                Err(mpsc::TryRecvError::Empty) => {
                    self.file_picker = Some((conv_id, picker));
                }
            }
        }

        if !self.project_index_pending.is_empty() {
            let mut completed = Vec::new();
            let mut disconnected = Vec::new();
            for (root, rx) in &self.project_index_pending {
                match rx.try_recv() {
                    Ok(entries) => completed.push((root.clone(), entries)),
                    Err(mpsc::TryRecvError::Disconnected) => disconnected.push(root.clone()),
                    Err(mpsc::TryRecvError::Empty) => {}
                }
            }
            for root in disconnected {
                self.project_index_pending.remove(&root);
            }
            for (root, entries) in completed {
                self.project_index_pending.remove(&root);
                self.project_index_cache.insert(
                    root,
                    ProjectIndexCache {
                        entries,
                        indexed_at: Instant::now(),
                    },
                );
                changed = true;
            }
        }

        let active = self.active_session_id();
        let mut confirmed_defaults: Vec<(PathBuf, String, String, String)> = Vec::new();
        for conversation in &mut self.sessions {
            let outcome = conversation.session.poll();
            if outcome.changed {
                if conversation.session.phase == Phase::Running {
                    conversation.pending_attachments_backup = None;
                }
                if let Some(failed) = conversation.session.take_failed_submission() {
                    if conversation.draft.text.trim().is_empty() && !failed.text.is_empty() {
                        conversation.draft = TextEdit::new(&failed.text);
                    }
                    if conversation.attachments.is_empty()
                        && let Some(prev) = conversation.pending_attachments_backup.take()
                    {
                        conversation.attachments = prev;
                    }
                }
                if let Some(err) = outcome.prompt_error.or(outcome.config_error)
                    && active == Some(conversation.id)
                {
                    self.error = Some(err);
                }
                for (config_id, value) in outcome.confirmed_user_configs {
                    confirmed_defaults.push((
                        conversation.session.history.cwd.clone(),
                        conversation.session.history.agent.clone(),
                        config_id,
                        value,
                    ));
                }
                conversation.project();
                if active != Some(conversation.id)
                    && (outcome.completed_turn || outcome.failed || outcome.permission_requested)
                {
                    conversation.unread = true;
                }
                changed = true;
            }
        }
        if !confirmed_defaults.is_empty() {
            let mut projects_changed = false;
            for (cwd, agent_name, config_id, value) in confirmed_defaults {
                if let Some(project) = self.project_for_cwd_mut(&cwd) {
                    let entry = project.agent_defaults.entry(agent_name).or_default();
                    if entry.get(&config_id).map(String::as_str) != Some(value.as_str()) {
                        entry.insert(config_id, value);
                        projects_changed = true;
                    }
                }
            }
            if projects_changed {
                self.save_projects();
            }
        }
        changed
    }

    fn build_submission(
        text: &str,
        attachments: &[ComposerAttachment],
        cwd: &Path,
    ) -> Result<PromptSubmission, String> {
        let mut parts = Vec::new();
        let mut saved_attachments = Vec::new();
        let mut seen_paths: HashSet<PathBuf> = HashSet::new();

        if !text.is_empty() {
            parts.push(PromptPart::Text(text.to_owned()));
        }
        for att in attachments {
            parts.push(att.to_prompt_part()?);
            saved_attachments.push(att.to_saved_attachment());
            if let Some(path) = att.canonical_path() {
                seen_paths.insert(path.clone());
            }
        }
        for (display, canonical) in extract_file_mentions(text, cwd) {
            if seen_paths.insert(canonical.clone()) {
                let mime_type = infer_mime_type(&canonical).map(str::to_owned);
                parts.push(PromptPart::File {
                    path: canonical.clone(),
                    name: display.clone(),
                    mime_type: mime_type.clone(),
                });
                saved_attachments.push(SavedAttachment {
                    name: display,
                    kind: AttachmentKind::Mention,
                    path: Some(canonical.display().to_string()),
                    mime_type,
                    bytes: fs::metadata(&canonical)
                        .ok()
                        .filter(|m| m.is_file())
                        .map(|m| m.len()),
                });
            }
        }
        Ok(PromptSubmission {
            text: text.to_owned(),
            parts,
            saved_attachments,
        })
    }

    fn submit(&mut self, tx: &mut Tx) {
        self.dismiss_composer_suggest(tx, false);
        let Some(conv_id) = self.active_session_id() else {
            return;
        };
        let (phase, text, attachments, cwd, agent_name) = match self.find_session(conv_id) {
            Some(c) => (
                c.session.phase == Phase::Draft,
                c.draft.text.clone(),
                c.attachments.clone(),
                c.session.history.cwd.clone(),
                c.session.history.agent.clone(),
            ),
            None => return,
        };
        if text.trim().is_empty() && attachments.is_empty() {
            return;
        }
        let submission = match Self::build_submission(&text, &attachments, &cwd) {
            Ok(sub) => sub,
            Err(err) => {
                self.error = Some(err);
                return;
            }
        };

        if phase {
            if self.store.is_none() {
                self.error = Some("No writable config directory".into());
                return;
            }
            let agent = self
                .agents
                .iter()
                .find(|a| a.name == agent_name)
                .or_else(|| self.agents.first())
                .cloned();
            let Some(agent) = agent else {
                self.error = Some("Add an agent in Settings to start a session.".into());
                return;
            };
            let wake = self.waker.clone();
            let need_defaults = match self.find_session(conv_id) {
                Some(conv) => conv.session.history.agent != agent.name,
                None => return,
            };
            let mut defaults_to_apply = None;
            let mut projects_changed = false;
            if let Some(project) = self.project_for_cwd_mut(&cwd) {
                if project.default_agent.as_deref() != Some(agent.name.as_str()) {
                    project.default_agent = Some(agent.name.clone());
                    projects_changed = true;
                }
                if need_defaults {
                    defaults_to_apply = Some(
                        project
                            .agent_defaults
                            .get(&agent.name)
                            .cloned()
                            .unwrap_or_default(),
                    );
                }
            }
            if projects_changed {
                self.save_projects();
            }
            let Some(store) = self.store.as_ref() else {
                self.error = Some("No writable config directory".into());
                return;
            };
            let Some(conv) = self.sessions.iter_mut().find(|c| c.id == conv_id) else {
                return;
            };
            if conv.session.history.agent != agent.name {
                let _ = conv.session.set_agent(agent.name.clone());
            }
            if let Some(defaults) = defaults_to_apply {
                conv.session.set_desired_defaults(defaults);
            }
            conv.pending_attachments_backup = if attachments.is_empty() {
                None
            } else {
                Some(attachments)
            };
            match conv
                .session
                .start_with_submission(store, &agent, submission, move || {
                    if let Some(w) = &wake {
                        w()
                    }
                }) {
                Ok(()) => {
                    if let Some(failed) = conv.session.take_failed_submission() {
                        conv.draft = TextEdit::new(&failed.text);
                        if let Some(prev) = conv.pending_attachments_backup.take() {
                            conv.attachments = prev;
                        }
                    } else {
                        conv.draft.clear();
                        conv.attachments.clear();
                    }
                    conv.project();
                    conv.transcript.latest(tx);
                    self.error = None;
                }
                Err(e) => {
                    conv.pending_attachments_backup = None;
                    self.error = Some(e);
                }
            }
            return;
        }

        let Some(conv) = self.find_session_mut(conv_id) else {
            return;
        };
        if conv.session.phase != Phase::Ready || conv.session.is_switching_config() {
            return;
        }
        match conv.session.prompt_submission(submission) {
            Ok(()) => {
                conv.draft.clear();
                conv.attachments.clear();
                conv.pending_attachments_backup = None;
                conv.project();
                conv.transcript.latest(tx);
                self.error = None;
            }
            Err(e) => self.error = Some(e),
        }
    }
}

impl Drop for App {
    fn drop(&mut self) {
        for conv in &mut self.sessions {
            conv.session.shutdown();
        }
    }
}

fn spec() -> rune::AppSpec<App> {
    let mut spec =
        runestone::shell::spec("Rustoco", (1160., 800.), &rune_adwaita::theme(), App::new);
    spec.min_size = Some((800., 540.));
    spec.setup = Some(|s, w| s.waker = Some(w));
    spec.poll = Some(App::poll);
    spec.on_key = Some(App::on_key);
    spec
}

pub fn run() {
    let app = App::new();
    let mode = app.rendering.saved().cpu_first();
    let scheme = app.shell.appearance.scheme();
    spec()
        .with_init(move || app)
        .cpu_first(mode)
        .color_scheme(scheme)
        .run();
}

#[cfg(test)]
mod tests;
