use std::collections::VecDeque;
use std::path::Path;

use rusqlite::{Connection, OpenFlags};

use super::record::{Event, Snapshot};
use super::{Result, Section};

pub(super) struct Dataset(Connection);

pub(super) struct Case {
    pub id: String,
    pub title: String,
    pub dynamic: bool,
    pub initial_cursor: i64,
    pub event_count: i64,
}

impl Dataset {
    pub fn open(path: &Path) -> Result<Self> {
        Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map(Self)
            .map_err(|error| {
                format!(
                    "Could not open simulator database {}: {error}",
                    path.display()
                )
                .into()
            })
    }

    pub fn fixture_id(&self) -> Result<String> {
        let raw: String = self.0.query_row(
            "SELECT value FROM metadata WHERE key = 'fixture_id'",
            [],
            |row| row.get(0),
        )?;
        Ok(serde_json::from_str(&raw)?)
    }

    pub fn catalogue(&self, section: Section, limit: i64) -> Result<Vec<Case>> {
        let mut stmt = self.0.prepare(
            "SELECT thread_id, title, dynamic, initial_cursor, event_count
             FROM cases JOIN threads USING (thread_id)
             WHERE section = ?1 ORDER BY position LIMIT ?2",
        )?;
        let cases = stmt.query_map((section.name(), limit), |row| {
            Ok(Case {
                id: row.get(0)?,
                title: row.get(1)?,
                dynamic: row.get(2)?,
                initial_cursor: row.get(3)?,
                event_count: row.get(4)?,
            })
        })?;
        Ok(cases.collect::<rusqlite::Result<_>>()?)
    }

    pub fn initial(&self, section: Section, case: &Case) -> Result<Snapshot> {
        let raw: String = self.0.query_row(
            "SELECT initial_json FROM cases WHERE section = ?1 AND thread_id = ?2",
            (section.name(), &case.id),
            |row| row.get(0),
        )?;
        let snapshot: Snapshot = serde_json::from_str(&raw)?;
        if snapshot.thread_id.as_deref() != Some(&case.id)
            || !(0..=case.event_count).contains(&case.initial_cursor)
        {
            return Err("Invalid initial recording".into());
        }
        Ok(snapshot)
    }

    pub fn continuation(&self, case: &Case) -> Result<(f64, VecDeque<Event>)> {
        let origin = if case.initial_cursor == 0 {
            0.0
        } else {
            self.0.query_row(
                "SELECT at_ms FROM events WHERE thread_id = ?1 AND seq = ?2",
                (&case.id, case.initial_cursor),
                |row| row.get::<_, i64>(0),
            )? as f64
        };
        let mut stmt = self.0.prepare(
            "SELECT event_json FROM events WHERE thread_id = ?1 AND seq > ?2 ORDER BY seq",
        )?;
        let rows = stmt.query_map((&case.id, case.initial_cursor), |row| {
            row.get::<_, String>(0)
        })?;
        let mut events = VecDeque::new();
        for raw in rows {
            let event: Event = serde_json::from_str(&raw?)?;
            if event.thread_id != case.id
                || event.seq != case.initial_cursor + events.len() as i64 + 1
            {
                return Err("Noncontiguous continuation".into());
            }
            events.push_back(event);
        }
        if events.len() as i64 != case.event_count - case.initial_cursor {
            return Err("Incomplete continuation".into());
        }
        Ok((origin, events))
    }
}
