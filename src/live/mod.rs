mod composer;
mod settings;
mod transcript;
mod view;

use crate::{
    acp::{MAX_IMAGE_ATTACHMENT_BYTES, format_byte_size, infer_mime_type, is_image_path},
    appearance::{
        AppearancePreference, AppearanceSettings, DEFAULT_TEXT_SIZE, MAX_TEXT_SIZE, MIN_TEXT_SIZE,
        ThemePreference,
    },
    composer_suggest::{
        CommandSuggestion, ComposerTrigger, TriggerKind, apply_trigger_replacement, detect_trigger,
        discover_local_skills, merge_and_filter_commands,
    },
    icons, platform,
    project_index::{
        DEFAULT_MAX_ENTRIES, ProjectEntry, collect_project_entries, filter_project_entries,
    },
    prompt::{ComposerAttachment, PromptSubmission},
    rendering::RenderPreference,
    session::{Phase, Session},
    storage::{
        Agent, AgentEntry, Project, Store, expand_user_path, next_project_id,
        project_name_from_path, validate_new_project_dir,
    },
    workspace,
};
use rune::{ClipboardContent, ClipboardImage, Key, KeyEvent, Mods, TextEdit, Tx, Waker};
use runestone::shell::{Action, Overlay, Shell};
use std::{
    cmp::Reverse,
    collections::{BTreeMap, HashMap},
    fs,
    path::{Path, PathBuf},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};
use transcript::Conversation;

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
    Error = 4,
    NeedsPermission = 5,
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
    agents_load_failed: bool,
    agents_error: Option<String>,
    projects: Vec<Project>,
    projects_load_failed: bool,
    orphans_expanded: bool,
    sessions: Vec<Conversation>,
    next_session_id: usize,
    page: Page,
    last_session: Option<usize>,
    form: settings::Form,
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
        shell.overlays.editor_anchors = settings::EDITOR_ANCHORS;

        let mut error = None;
        let mut appearance = AppearancePreference::default();
        let mut agent_entries = vec![];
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
                        let cwd = conv.normalized_cwd.clone();
                        if !projects.iter().any(|p| p.path == cwd) {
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
            agents_load_failed,
            agents_error,
            projects,
            projects_load_failed,
            orphans_expanded: true,
            sessions,
            next_session_id,
            page: Page::Empty,
            last_session: None,
            form: settings::Form::new(),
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

    fn update_agents(&mut self, entries: Vec<AgentEntry>, change: workspace::AgentChange<'_>) {
        self.agent_entries = entries;
        self.agents_load_failed = false;
        self.agents_error = None;
        for conversation in &mut self.sessions {
            let project = self
                .projects
                .iter()
                .find(|p| p.path == conversation.normalized_cwd);
            if let Err(error) = workspace::update_draft(
                &mut conversation.session,
                project,
                &self.agent_entries,
                &change,
            ) {
                self.error = Some(error);
            }
        }
    }

    fn live_appearance(&self) -> AppearanceSettings {
        let appearance = &self.shell.appearance;
        AppearanceSettings {
            theme: match appearance.scheme() {
                rune::ColorScheme::System => ThemePreference::System,
                rune::ColorScheme::Light => ThemePreference::Light,
                rune::ColorScheme::Dark => ThemePreference::Dark,
            },
            text_size: appearance
                .base_size()
                .map(|size| size.round() as u16)
                .unwrap_or(DEFAULT_TEXT_SIZE),
            reduced_motion: appearance.reduced_motion,
        }
    }

    fn set_theme(&mut self, theme: ThemePreference, tx: &mut Tx) {
        self.shell.appearance.set_scheme(theme.color_scheme(), tx);
        self.appearance.save(self.live_appearance());
    }

    fn set_text_size(&mut self, size: u16) {
        let clamped = size.clamp(MIN_TEXT_SIZE, MAX_TEXT_SIZE);
        self.shell
            .appearance
            .set_base_size(Some(f32::from(clamped)));
        self.appearance.save(self.live_appearance());
    }

    fn set_reduced_motion(&mut self, reduced: bool, tx: &mut Tx) {
        self.shell.appearance.reduced_motion = Some(reduced);
        tx.settle();
        self.appearance.save(self.live_appearance());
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
        self.projects.iter().find(|p| p.path == cwd)
    }

    fn project_for_cwd_mut(&mut self, cwd: &Path) -> Option<&mut Project> {
        self.projects.iter_mut().find(|p| p.path == cwd)
    }

    fn sessions_for_project(&self, project: &Project) -> Vec<&Conversation> {
        let mut list: Vec<&Conversation> = self
            .sessions
            .iter()
            .filter(|c| c.normalized_cwd == project.path)
            .collect();
        list.sort_by_key(|c| (Reverse(c.session.history.updated_at), Reverse(c.id)));
        list
    }

    fn orphan_sessions(&self) -> Vec<&Conversation> {
        let mut list: Vec<&Conversation> = self
            .sessions
            .iter()
            .filter(|c| self.project_for_cwd(&c.normalized_cwd).is_none())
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
                } else if c.last_error.is_some() {
                    Some(ProjectAttention::Error)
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

    fn has_agent(&self, name: &str) -> bool {
        workspace::agent(&self.agent_entries, name).is_some()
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
        let project = self.projects.iter().find(|p| p.id == project_id)?;
        if let Some(existing) = self
            .sessions
            .iter()
            .find(|c| c.is_blank_draft() && c.normalized_cwd == project.path)
        {
            return Some(existing.id);
        }
        let session = workspace::create_draft(&self.agent_entries, project);
        let id = self.next_session_id;
        self.next_session_id += 1;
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
            .and_then(|c| self.project_for_cwd(&c.normalized_cwd))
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
        let error = conv.last_error.take();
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
        self.error = error;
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
        let Some(store) = &self.store else {
            self.dialog_error = Some("No writable config directory".into());
            return;
        };
        if self.projects_load_failed {
            self.dialog_error = Some("Fix projects.json before removing projects".into());
            return;
        }
        if let Err(e) = store.projects() {
            self.dialog_error = Some(format!("Check projects.json: {e}"));
            return;
        }
        let mut updated = self.projects.clone();
        let project = updated.remove(pos);
        if let Err(e) = store.save_projects(&updated) {
            self.dialog_error = Some(format!("Cannot save projects.json: {e}"));
            return;
        }
        self.projects = updated;
        self.dialog_error = None;
        let mut discarded_ids = Vec::new();
        for conv in &mut self.sessions {
            if conv.normalized_cwd == project.path {
                if conv.is_blank_draft() {
                    discarded_ids.push(conv.id);
                } else {
                    conv.session.stop();
                    conv.restore_failed_submission();
                    conv.project();
                }
            }
        }
        self.sessions.retain(|c| !discarded_ids.contains(&c.id));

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
        let deleted_cwd = self.sessions[pos].normalized_cwd.clone();
        if let Some(store) = &self.store {
            if let Err(err) = self.sessions[pos].session.stop_and_delete(store) {
                self.sessions[pos].restore_failed_submission();
                self.sessions[pos].project();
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
                .filter(|c| c.normalized_cwd == deleted_cwd)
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

    fn connect(&mut self, conv_id: usize) {
        let agent_name = match self.find_session(conv_id) {
            Some(c) => c.session.history.agent.clone(),
            None => return,
        };
        let Some(agent) = workspace::agent(&self.agent_entries, &agent_name).cloned() else {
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
            conv.restore_failed_submission();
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
        let mut restored_active_draft = false;
        let mut confirmed_defaults: Vec<(PathBuf, String, String, String)> = Vec::new();
        for conversation in &mut self.sessions {
            let outcome = conversation.session.poll();
            if outcome.changed {
                if conversation.restore_failed_submission() && active == Some(conversation.id) {
                    restored_active_draft = true;
                }
                if outcome.first_prompt_sent {
                    conversation.pending_attachments_backup = None;
                }
                if let Some(err) = outcome.prompt_error.or(outcome.config_error) {
                    if active == Some(conversation.id) {
                        self.error = Some(err);
                    } else {
                        conversation.last_error = Some(err);
                        conversation.unread = true;
                    }
                }
                for (config_id, value) in outcome.confirmed_user_configs {
                    confirmed_defaults.push((
                        conversation.normalized_cwd.clone(),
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
        if restored_active_draft {
            self.suggest_dismissed = None;
            self.dismiss_composer_suggest(tx, false);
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
