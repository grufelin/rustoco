mod bridge;
mod icons;
#[allow(dead_code)]
mod model;
#[allow(dead_code)]
mod projection;
use crate::rendering;
mod settings;
mod thread;
mod view;
pub use bridge::Config;
use bridge::{Bridge, Event};
use model::{BridgeSnapshot, Section};
use rendering::RenderPreference;
use rune::{AppSpec, Key, KeyEvent, Mods, Tx, Waker};
use runestone::shell::{Action, Shell};
use serde_json::{Value, json};
use std::collections::HashMap;
use thread::Thread;

type Identity = (Section, String);
struct Simulation {
    shell: Shell,
    options: projection::PresentationOptions,
    rendering: RenderPreference,
    actions: Vec<Action<Self>>,
    config: Config,
    bridge: Option<Bridge>,
    data: BridgeSnapshot,
    views: HashMap<Identity, Thread>,
    last: HashMap<Section, String>,
    pending: Option<u64>,
    sequence: u64,
    error: Option<String>,
    waker: Option<Waker>,
}

impl Simulation {
    fn new() -> Self {
        Self::with_config(Config::default())
    }

    fn with_config(config: Config) -> Self {
        let mut shell = Shell::new(rune_adwaita::theme());
        shell.appearance.set_text_weight(Some(400.));
        shell.sidebar_ratio = 0.27;
        shell.appearance.set_base_size(Some(18.));
        Self {
            shell,
            options: Default::default(),
            rendering: Default::default(),
            actions: vec![
                Action::new("patterns", "Open Patterns", "mod+1", |s: &mut Self, _| {
                    s.open(Section::Patterns)
                }),
                Action::new("replay", "Open Replay", "mod+2", |s, _| {
                    s.open(Section::Replay)
                }),
                Action::new("stress", "Open Stress", "mod+3", |s, _| {
                    s.open(Section::Stress)
                }),
                Action::new("appearance", "Settings", "mod+i", |s, tx| {
                    s.shell.overlays.open(settings::panel(), tx)
                }),
            ],
            config,
            bridge: None,
            data: Default::default(),
            views: Default::default(),
            last: Default::default(),
            pending: None,
            sequence: 0,
            error: None,
            waker: None,
        }
    }

    fn setup(&mut self, waker: Waker) {
        self.waker = Some(waker);
        self.connect();
    }
    fn connect(&mut self) {
        self.bridge = None;
        self.pending = None;
        self.data = Default::default();
        self.views.clear();
        self.last.clear();
        match Bridge::spawn(
            &self.config,
            self.waker.clone().expect("setup installs the waker"),
        ) {
            Ok(b) => {
                self.bridge = Some(b);
                self.error = None;
            }
            Err(e) => self.error = Some(e.to_string()),
        }
    }
    fn identity(&self) -> Option<Identity> {
        Some((self.data.section, self.data.selected.clone()?))
    }
    fn current(&self) -> Option<&Thread> {
        self.views.get(&self.identity()?)
    }
    fn current_mut(&mut self) -> Option<&mut Thread> {
        self.views.get_mut(&self.identity()?)
    }
    fn cases(&self) -> &[model::CaseChoice] {
        match self.data.section {
            Section::Patterns => &self.data.patterns,
            Section::Replay => &self.data.replays,
            Section::Stress => &self.data.threads,
        }
    }
    fn step_case(&mut self, delta: isize, tx: &mut Tx) -> bool {
        let cases = self.cases();
        if cases.is_empty() {
            return false;
        }
        if self.busy() {
            return true;
        }
        let current = self
            .data
            .selected
            .as_deref()
            .and_then(|id| cases.iter().position(|c| c.id == id));
        let next = match current {
            Some(i) if delta < 0 => i.saturating_sub(1),
            Some(i) => (i + 1).min(cases.len() - 1),
            None if delta < 0 => cases.len() - 1,
            None => 0,
        };
        let scope = format!("cases-{}", self.data.section.wire());
        let key = format!("case-{next}");
        let ring = tx.focus_visible();
        if current == Some(next) {
            if !ring {
                tx.focus_in(scope, key, false);
            }
            return true;
        }
        let id = cases[next].id.clone();
        self.control(json!({"select": id}));
        tx.scroll_into_view_in(&scope, &key);
        tx.focus_in(scope, key, ring);
        true
    }
    fn open(&mut self, mode: Section) {
        if mode == self.data.section {
            return;
        }
        self.control(match self.last.get(&mode) {
            Some(id) => json!({"target_section":mode.wire(),"select":id}),
            None => json!({"section":mode.wire()}),
        })
    }
    fn busy(&self) -> bool {
        self.pending.is_some() || self.data.stress_preparing
    }
    fn control(&mut self, mut cmd: Value) {
        if self.busy() || self.bridge.is_none() {
            return;
        }
        self.sequence += 1;
        self.pending = Some(self.sequence);
        cmd["command_id"] = json!(self.sequence);
        self.send(cmd);
    }
    fn send(&mut self, cmd: Value) {
        if let Some(b) = &mut self.bridge
            && let Err(e) = b.send(&cmd)
        {
            self.error = Some(e.to_string());
        }
    }
    fn poll(&mut self, _: f64, tx: &mut Tx) -> bool {
        let mut changed = false;
        while let Some(event) = self.bridge.as_ref().and_then(Bridge::receive) {
            changed = true;
            match event {
                Event::Snapshot(data) => self.accept(*data, tx),
                Event::Detail(reply) => {
                    if let Some(t) = self
                        .views
                        .values_mut()
                        .find(|t| t.waiting_for(reply.detail_token))
                    {
                        t.receive(reply);
                        self.fetch_open();
                    }
                }
                Event::Error(e) => self.error = Some(e),
                Event::Ended => {
                    self.bridge = None;
                    self.error
                        .get_or_insert("Simulator bridge disconnected".into());
                }
            }
        }
        changed
    }
    fn accept(&mut self, data: BridgeSnapshot, tx: &mut Tx) {
        // The bridge publishes acknowledgements in order after older snapshots.
        if self.pending.is_some() && data.command_id != self.pending {
            return;
        }
        self.pending = None;
        if data.schema_version != 1 {
            self.error = Some("Incompatible simulator protocol".into());
            return;
        }
        let initial = self.data.schema_version == 0;
        let old = self.identity();
        self.data = data;
        if initial && tx.focused().is_none() {
            tx.focus("sidebar-scope", false);
        }
        let d = &self.data;
        if d.section == Section::Stress {
            self.views
                .retain(|(mode, _), t| *mode != Section::Stress || t.run == d.run_revision);
            if d.threads.is_empty() {
                self.last.remove(&Section::Stress);
            }
        }
        let Some(id) = self.identity() else { return };
        self.last.insert(id.0, id.1.clone());
        if d.snapshot.thread_id.is_none() {
            return;
        }
        let fresh = self.views.get(&id).is_none_or(|t| t.run != d.run_revision);
        if fresh {
            self.sequence += 1;
            self.views.insert(
                id.clone(),
                Thread::new(self.sequence, d.section, d.run_revision),
            );
        }
        let t = self.views.get_mut(&id).unwrap();
        t.project(&d.snapshot, &self.options);
        if fresh || old.as_ref() != Some(&id) {
            tx.instant();
            t.view.restore(tx);
        }
        self.fetch_open();
    }
    fn reproject(&mut self) {
        if let Some(id) = self.identity()
            && let Some(t) = self.views.get_mut(&id)
        {
            t.project(&self.data.snapshot, &self.options);
            self.fetch_open();
        }
    }
    fn fetch_open(&mut self) {
        let Some(id) = self.identity() else { return };
        let Some(t) = self.views.get_mut(&id) else {
            return;
        };
        for (item, token) in t.requests(&mut self.sequence) {
            self.send(json!({"section":id.0.wire(),"thread_id":id.1,"details":item,"token":token}));
        }
    }
}
fn spec() -> AppSpec<Simulation> {
    let mut spec = runestone::shell::spec(
        "rustoco",
        (1160., 800.),
        &rune_adwaita::theme(),
        Simulation::new,
    );
    spec.setup = Some(Simulation::setup);
    spec.poll = Some(Simulation::poll);
    spec.min_size = Some((900., 560.));
    spec
}
pub fn run(config: Config) {
    let rendering = RenderPreference::load();
    let mode = rendering.saved().cpu_first();
    spec()
        .with_init(move || Simulation {
            rendering,
            ..Simulation::with_config(config)
        })
        .cpu_first(mode)
        .run();
}

#[cfg(test)]
mod tests;
