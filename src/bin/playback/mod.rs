mod dataset;
mod record;

use std::collections::VecDeque;
use std::path::Path;
use std::time::Instant;

use serde::Serialize;
use serde_json::{Value, json};

use dataset::{Case, Dataset};
use record::{Event, Snapshot};

pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

const SPEEDS: [f64; 5] = [0.5, 1.0, 1.5, 2.0, 3.0];
const COUNTS: [u64; 3] = [10, 15, 20];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Section {
    Patterns,
    Replay,
    Stress,
}

impl Section {
    fn name(self) -> &'static str {
        match self {
            Self::Patterns => "patterns",
            Self::Replay => "replay",
            Self::Stress => "stress",
        }
    }

    fn parse(value: &Value) -> Result<Self> {
        match value.as_str() {
            Some("patterns") => Ok(Self::Patterns),
            Some("replay") => Ok(Self::Replay),
            Some("stress") => Ok(Self::Stress),
            _ => Err("Unknown section".into()),
        }
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
enum State {
    #[default]
    Ready,
    Running,
    Paused,
    Completed,
    Stopped,
}

#[derive(Default, Serialize)]
struct Progress {
    state: State,
    cursor: i64,
    total: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    elapsed_ms: Option<f64>,
}

struct Schedule {
    elapsed: f64,
    events: VecDeque<Event>,
}

struct Thread {
    snapshot: Snapshot,
    progress: Progress,
    schedule: Option<Schedule>,
}

impl Thread {
    fn prepare(&mut self, dataset: &Dataset, case: &Case) -> Result<()> {
        if case.dynamic && self.schedule.is_none() {
            let (elapsed, events) = dataset.continuation(case)?;
            self.schedule = Some(Schedule { elapsed, events });
        }
        Ok(())
    }

    fn apply_next(&mut self) -> Result<()> {
        if let Some(event) = self.schedule.as_mut().and_then(|s| s.events.pop_front()) {
            self.progress.cursor = event.seq;
            self.progress.elapsed_ms = Some(event.at_ms as f64);
            self.snapshot.apply(event)?;
        }
        Ok(())
    }

    fn set_state(&mut self, state: State) {
        self.progress.state = state;
        self.progress.elapsed_ms = self.schedule.as_ref().map(|s| s.elapsed);
        if matches!(state, State::Running | State::Paused) {
            self.snapshot.mark_started();
        }
    }

    fn advance(&mut self, delta: f64, selected: bool) -> Result<bool> {
        let Some(schedule) = &mut self.schedule else {
            return Ok(false);
        };
        if self.progress.state != State::Running {
            return Ok(false);
        }
        schedule.elapsed += delta;
        let elapsed = schedule.elapsed;
        let mut changed = false;
        while self
            .schedule
            .as_ref()
            .and_then(|s| s.events.front())
            .is_some_and(|event| event.at_ms as f64 <= elapsed)
        {
            self.apply_next()?;
            changed = selected;
        }
        if self.progress.cursor == self.progress.total {
            self.set_state(State::Completed);
            changed = true;
        }
        Ok(changed)
    }

    fn step(&mut self) -> Result<()> {
        let Some(schedule) = &mut self.schedule else {
            return Ok(());
        };
        if let Some(event) = schedule.events.front() {
            schedule.elapsed = event.at_ms as f64;
            self.apply_next()?;
            if self.progress.cursor == self.progress.total {
                self.set_state(State::Completed);
                return Ok(());
            }
        }
        self.set_state(State::Paused);
        Ok(())
    }
}

struct Entry {
    case: Case,
    thread: Option<Thread>,
    run_revision: u64,
}

impl Entry {
    fn load(&mut self, dataset: &Dataset, section: Section) -> Result<&mut Thread> {
        if self.thread.is_none() {
            self.thread = Some(self.initial(dataset, section)?);
        }
        Ok(self.thread.as_mut().unwrap())
    }

    fn initial(&self, dataset: &Dataset, section: Section) -> Result<Thread> {
        Ok(Thread {
            snapshot: dataset.initial(section, &self.case)?,
            progress: Progress {
                state: match section {
                    Section::Replay => State::Ready,
                    _ if self.case.dynamic => State::Running,
                    _ => State::Completed,
                },
                cursor: self.case.initial_cursor,
                total: self.case.event_count,
                elapsed_ms: None,
            },
            schedule: None,
        })
    }

    fn reset(&mut self, dataset: &Dataset, section: Section) -> Result<()> {
        self.thread = Some(self.initial(dataset, section)?);
        self.run_revision += 1;
        Ok(())
    }

    fn prepare(&mut self, dataset: &Dataset, section: Section) -> Result<()> {
        self.load(dataset, section)?;
        self.thread.as_mut().unwrap().prepare(dataset, &self.case)
    }
}

pub struct Playback {
    dataset: Dataset,
    fixture_id: String,
    patterns: Vec<Entry>,
    replays: Vec<Entry>,
    stress: Vec<Entry>,
    section: Section,
    selected: Option<usize>,
    speed: f64,
    count: u64,
    stress_revision: u64,
    preparing: Option<usize>,
    last_tick: Instant,
}

impl Playback {
    pub fn open(path: &Path, pattern: &str) -> Result<Self> {
        let dataset = Dataset::open(path)?;
        let mut playback = Self {
            fixture_id: dataset.fixture_id()?,
            patterns: Self::entries(&dataset, Section::Patterns, -1)?,
            replays: Self::entries(&dataset, Section::Replay, -1)?,
            dataset,
            stress: Vec::new(),
            section: Section::Patterns,
            selected: None,
            speed: 1.0,
            count: COUNTS[0],
            stress_revision: 0,
            preparing: None,
            last_tick: Instant::now(),
        };
        let qualified = format!("response:{pattern}");
        let initial = [pattern, &qualified, "response:commands"]
            .into_iter()
            .find(|id| playback.patterns.iter().any(|entry| entry.case.id == *id));
        playback.select(Section::Patterns, initial)?;
        Ok(playback)
    }

    fn entries(dataset: &Dataset, section: Section, limit: i64) -> Result<Vec<Entry>> {
        Ok(dataset
            .catalogue(section, limit)?
            .into_iter()
            .map(|case| Entry {
                case,
                thread: None,
                run_revision: 0,
            })
            .collect())
    }

    fn choices(&self, section: Section) -> &[Entry] {
        match section {
            Section::Patterns => &self.patterns,
            Section::Replay => &self.replays,
            Section::Stress => &self.stress,
        }
    }

    fn choices_mut(&mut self, section: Section) -> (&Dataset, &mut [Entry]) {
        let entries = match section {
            Section::Patterns => &mut self.patterns,
            Section::Replay => &mut self.replays,
            Section::Stress => &mut self.stress,
        };
        (&self.dataset, entries)
    }

    fn find(&self, section: Section, id: &str) -> Result<usize> {
        self.choices(section)
            .iter()
            .position(|entry| entry.case.id == id)
            .ok_or_else(|| "Thread is not in this section".into())
    }

    fn select(&mut self, section: Section, id: Option<&str>) -> Result<bool> {
        let index = match id.filter(|id| !id.is_empty()) {
            Some(id) => Some(self.find(section, id)?),
            None => (!self.choices(section).is_empty()).then_some(0),
        };
        self.select_index(section, index)
    }

    fn select_index(&mut self, section: Section, index: Option<usize>) -> Result<bool> {
        if let Some(index) = index {
            let (dataset, entries) = self.choices_mut(section);
            entries[index].load(dataset, section)?;
        }
        let changed = self.section != section || self.selected != index;
        self.section = section;
        self.selected = index;
        Ok(changed)
    }

    fn target_section(&self, message: &Value) -> Result<Section> {
        message
            .get("target_section")
            .map_or(Ok(self.section), Section::parse)
    }

    pub fn command(&mut self, message: &Value) -> Result<bool> {
        if let Some(section) = message
            .get("section")
            .filter(|_| message.get("action").is_none())
        {
            self.select(Section::parse(section)?, None)
        } else if let Some(id) = message.get("select") {
            let id = if id.is_null() {
                None
            } else {
                Some(id.as_str().ok_or("Expected a thread ID")?)
            };
            self.select(self.target_section(message)?, id)
        } else if let Some(count) = message.get("population_count") {
            let Some(count) = count.as_u64().filter(|count| COUNTS.contains(count)) else {
                return Ok(false);
            };
            Ok(std::mem::replace(&mut self.count, count) != count)
        } else if let Some(speed) = message.get("speed") {
            let speed = speed
                .as_f64()
                .or_else(|| speed.as_str()?.parse().ok())
                .filter(|speed| SPEEDS.contains(speed))
                .ok_or("Unsupported playback speed")?;
            Ok(std::mem::replace(&mut self.speed, speed) != speed)
        } else if let Some(delta) = message.get("move") {
            let delta = delta
                .as_i64()
                .or_else(|| delta.as_str()?.parse().ok())
                .ok_or("Expected a move offset")?;
            self.move_selection(delta, message["query"].as_str().unwrap_or(""))
        } else if let Some(action) = message.get("action") {
            self.action(action.as_str().ok_or("Unknown action")?, message)
        } else {
            Ok(false)
        }
    }

    fn move_selection(&mut self, delta: i64, query: &str) -> Result<bool> {
        let query = query.to_lowercase();
        let matching: Vec<_> = self
            .choices(self.section)
            .iter()
            .enumerate()
            .filter(|(_, entry)| entry.case.title.to_lowercase().contains(&query))
            .map(|(index, _)| index)
            .collect();
        if matching.is_empty() {
            return Ok(false);
        }
        let position = matching
            .iter()
            .position(|index| Some(*index) == self.selected)
            .map_or(-1, |index| index as i64);
        let index = position
            .saturating_add(delta)
            .clamp(0, matching.len() as i64 - 1) as usize;
        self.select_index(self.section, Some(matching[index]))
    }

    fn action(&mut self, action: &str, message: &Value) -> Result<bool> {
        match action {
            "populate" | "clear" => {
                self.stress = if action == "populate" {
                    Self::entries(&self.dataset, Section::Stress, self.count as i64)?
                } else {
                    Vec::new()
                };
                self.preparing = (!self.stress.is_empty()).then_some(0);
                self.stress_revision += 1;
                self.section = Section::Stress;
                self.selected = self.preparing;
                return Ok(true);
            }
            _ if self.section == Section::Patterns || self.selected.is_none() => return Ok(false),
            _ => {}
        }
        let section = self.target_section(message)?;
        let selected = &self.choices(self.section)[self.selected.unwrap()].case.id;
        let id = message["thread_id"]
            .as_str()
            .filter(|id| !id.is_empty())
            .unwrap_or(selected);
        let index = self.find(section, id)?;
        let (dataset, entries) = self.choices_mut(section);
        let entry = &mut entries[index];
        match action {
            "play" => {
                let state = entry.load(dataset, section)?.progress.state;
                if matches!(state, State::Completed | State::Stopped) {
                    entry.reset(dataset, section)?;
                } else if state == State::Running
                    && entry.thread.as_ref().unwrap().schedule.is_some()
                {
                    return Ok(false);
                }
                entry.prepare(dataset, section)?;
                let schedule = entry.thread.as_mut().unwrap().schedule.take();
                // Charge the load time to streams that were already running.
                self.advance()?;
                let (_, entries) = self.choices_mut(section);
                let thread = entries[index].thread.as_mut().unwrap();
                thread.schedule = schedule;
                if thread.schedule.is_some() {
                    thread.set_state(State::Running);
                }
            }
            "step" => {
                entry.prepare(dataset, section)?;
                entry.thread.as_mut().unwrap().step()?;
            }
            "pause" | "stop" => {
                let Some(thread) = entry.thread.as_mut().filter(|t| t.schedule.is_some()) else {
                    return Ok(false);
                };
                thread.set_state(if action == "pause" {
                    State::Paused
                } else {
                    State::Stopped
                });
            }
            "reset" => entry.reset(dataset, section)?,
            _ => return Err("Unknown action".into()),
        }
        Ok(true)
    }

    pub fn advance(&mut self) -> Result<bool> {
        let now = Instant::now();
        let delta = now.duration_since(self.last_tick).as_secs_f64() * 1_000.0 * self.speed;
        self.last_tick = now;
        let mut changed = false;
        for (section, entries) in [
            (Section::Replay, &mut self.replays),
            (Section::Stress, &mut self.stress),
        ] {
            if section == Section::Stress && self.preparing.is_some() {
                continue;
            }
            for (index, entry) in entries.iter_mut().enumerate() {
                if let Some(thread) = &mut entry.thread {
                    changed |= thread.advance(
                        delta,
                        self.section == section && self.selected == Some(index),
                    )?;
                }
            }
        }
        Ok(changed)
    }

    pub fn preparing(&self) -> bool {
        self.preparing.is_some()
    }

    pub fn prepare_next(&mut self) -> Result<bool> {
        let Some(index) = self.preparing else {
            return Ok(false);
        };
        if let Some(entry) = self.stress.get_mut(index) {
            entry.prepare(&self.dataset, Section::Stress)?;
            self.preparing = Some(index + 1);
            return Ok(self.section == Section::Stress && self.selected == Some(index));
        }
        self.advance()?;
        for entry in &mut self.stress {
            if let Some(thread) = entry.thread.as_mut().filter(|t| t.schedule.is_some()) {
                thread.set_state(State::Running);
            }
        }
        self.preparing = None;
        Ok(true)
    }

    pub fn snapshot(&self, command_id: Option<&Value>) -> Value {
        let section = self.section;
        let selected = self.selected.map(|index| &self.choices(section)[index]);
        let thread = selected.and_then(|entry| entry.thread.as_ref());
        let empty = Snapshot::default();
        let snapshot = thread.map_or(&empty, |t| &t.snapshot);
        let choices = |section| {
            self.choices(section).iter().map(|entry| {
                let running = !(section == Section::Stress && self.preparing())
                    && entry.thread.as_ref().is_some_and(|t| t.progress.state == State::Running);
                json!({"id": entry.case.id, "title": entry.case.title, "dynamic": entry.case.dynamic, "running": running})
            }).collect::<Vec<_>>()
        };
        let mut value = json!({
            "schema_version": 1,
            "fixture_id": self.fixture_id,
            "section": section.name(),
            "selected": selected.map(|entry| &entry.case.id),
            "title": selected.map_or("Populate stress threads", |entry| entry.case.title.as_str()),
            "patterns": choices(Section::Patterns),
            "replays": choices(Section::Replay),
            "threads": choices(Section::Stress),
            "choices": choices(section),
            "snapshot": snapshot.metadata(),
            "progress": thread.map_or_else(|| json!(Progress::default()), |t| json!(t.progress)),
            "speed": self.speed,
            "speeds": SPEEDS,
            "population_count": self.count,
            "population_counts": COUNTS,
            "stress_preparing": self.preparing(),
            "run_revision": match section {
                Section::Patterns => 0,
                Section::Replay => selected.map_or(0, |entry| entry.run_revision),
                Section::Stress => self.stress_revision,
            },
        });
        if let Some(id) = command_id {
            value["command_id"] = id.clone();
        }
        value
    }

    pub fn detail(&self, message: &Value) -> Value {
        let detail = Section::parse(&message["section"])
            .ok()
            .and_then(|section| {
                let id = message["thread_id"].as_str()?;
                let index = self.find(section, id).ok()?;
                self.choices(section)[index]
                    .thread
                    .as_ref()?
                    .snapshot
                    .detail(message["details"].as_str()?)
            });
        match detail {
            Some((text, revision)) => json!({
                "detail_token": message["token"], "detail_text": text, "detail_revision": revision,
            }),
            None => json!({
                "detail_token": message["token"], "detail_error": "The recorded entry is no longer available.",
            }),
        }
    }
}
