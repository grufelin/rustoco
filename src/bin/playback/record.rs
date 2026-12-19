use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use super::Result;

type Item = Map<String, Value>;

#[derive(Default, Deserialize)]
pub(super) struct Snapshot {
    pub thread_id: Option<String>,
    responses: Vec<Response>,
}

#[derive(Deserialize)]
struct Response {
    id: String,
    status: String,
    #[serde(rename = "final")]
    final_id: Option<Value>,
    duration: Option<Value>,
    items: Vec<Item>,
    #[serde(flatten)]
    extra: Map<String, Value>,
}

#[derive(Serialize)]
struct ResponseMetadata<'a> {
    id: &'a str,
    status: &'a str,
    #[serde(rename = "final")]
    final_id: &'a Option<Value>,
    duration: &'a Option<Value>,
    items: Vec<CompactItem<'a>>,
    #[serde(flatten)]
    extra: &'a Map<String, Value>,
}

#[derive(Deserialize)]
pub(super) struct Event {
    pub thread_id: String,
    pub seq: i64,
    pub at_ms: u64,
    response_id: String,
    #[serde(flatten)]
    op: Operation,
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "lowercase")]
enum Operation {
    Response {
        #[serde(flatten)]
        extra: Map<String, Value>,
    },
    Settle {
        status: String,
        #[serde(rename = "final")]
        final_id: Option<Value>,
        duration: Option<Value>,
    },
    Insert {
        item: Item,
    },
    Append {
        id: String,
        field: Option<String>,
        text: String,
    },
    #[serde(alias = "replace")]
    Patch {
        id: String,
        fields: Item,
    },
    Clear {
        id: String,
        field: String,
    },
}

impl Snapshot {
    pub fn mark_started(&mut self) {
        for response in &mut self.responses {
            if response.status == "ready" {
                response.status = "running".to_owned();
            }
        }
    }

    pub fn apply(&mut self, event: Event) -> Result<()> {
        let response = self
            .responses
            .iter_mut()
            .find(|r| r.id == event.response_id);
        if let Operation::Response { mut extra } = event.op {
            // The prepared format only copies response provenance on creation.
            extra.retain(|key, _| key == "recorded");
            if let Some(response) = response {
                response.status = "running".to_owned();
            } else {
                self.responses.push(Response {
                    id: event.response_id,
                    status: "running".to_owned(),
                    final_id: None,
                    duration: None,
                    items: Vec::new(),
                    extra,
                });
            }
            return Ok(());
        }

        let response = response.ok_or("Missing response in recording")?;
        let item = match event.op {
            Operation::Response { .. } => unreachable!(),
            Operation::Settle {
                status,
                final_id,
                duration,
            } => {
                response.status = status;
                response.final_id = final_id;
                response.duration = duration;
                return Ok(());
            }
            Operation::Insert { item } => {
                let id = item
                    .get("id")
                    .and_then(Value::as_str)
                    .ok_or("Missing item ID")?;
                if response
                    .items
                    .iter()
                    .any(|item| item.get("id").and_then(Value::as_str) == Some(id))
                {
                    return Err("Duplicate item insertion".into());
                }
                response.items.push(item);
                response.items.last_mut().unwrap()
            }
            Operation::Append { id, field, text } => {
                let item = response.item(&id)?;
                let body = item
                    .entry(field.unwrap_or_else(|| "text".to_owned()))
                    .or_insert_with(|| Value::String(String::new()));
                let Value::String(body) = body else {
                    return Err("Cannot append text to a non-string recording field".into());
                };
                body.push_str(&text);
                item
            }
            Operation::Patch { id, fields } => {
                let item = response.item(&id)?;
                item.extend(fields);
                item
            }
            Operation::Clear { id, field } => {
                let item = response.item(&id)?;
                item.remove(&field);
                item
            }
        };
        item.insert("updated".into(), json!(event.seq));
        Ok(())
    }

    pub fn metadata(&self) -> impl Serialize + '_ {
        #[derive(Serialize)]
        struct Metadata<'a> {
            thread_id: Option<&'a str>,
            responses: Vec<ResponseMetadata<'a>>,
        }
        Metadata {
            thread_id: self.thread_id.as_deref(),
            responses: self.responses.iter().map(Response::metadata).collect(),
        }
    }

    pub fn detail(&self, id: &str) -> Option<(String, u64)> {
        let item = self
            .responses
            .iter()
            .flat_map(|r| &r.items)
            .find(|item| item.get("id").and_then(Value::as_str) == Some(id))?;
        let text = match item.get("kind").and_then(Value::as_str) {
            Some("reasoning") => item
                .get("text")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned(),
            Some("tasks") => {
                let lines = item
                    .get("steps")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .map(|step| {
                        format!(
                            "{}  {}",
                            step["status"].as_str().unwrap_or(""),
                            step["text"].as_str().unwrap_or(""),
                        )
                    })
                    .collect::<Vec<_>>();
                if lines.is_empty() {
                    "Empty plan snapshot".to_owned()
                } else {
                    lines.join("\n")
                }
            }
            _ => {
                let input = detail_field(item.get("input"), "Unavailable in recording");
                let fallback = match item.get("status").and_then(Value::as_str) {
                    Some("running" | "pending") => "Loading…",
                    _ => "Unavailable in recording",
                };
                let output = detail_field(item.get("output"), fallback);
                format!("INPUT\n{input}\n\nOUTPUT\n{output}")
            }
        };
        Some((
            text,
            item.get("updated").and_then(Value::as_u64).unwrap_or(0),
        ))
    }
}

impl Response {
    fn item(&mut self, id: &str) -> Result<&mut Item> {
        self.items
            .iter_mut()
            .find(|item| item.get("id").and_then(Value::as_str) == Some(id))
            .ok_or_else(|| "Missing item in recording".into())
    }

    fn metadata(&self) -> ResponseMetadata<'_> {
        ResponseMetadata {
            id: &self.id,
            status: &self.status,
            final_id: &self.final_id,
            duration: &self.duration,
            items: self.items.iter().map(CompactItem).collect(),
            extra: &self.extra,
        }
    }
}

struct CompactItem<'a>(&'a Item);

impl Serialize for CompactItem<'_> {
    fn serialize<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;

        let item = self.0;
        let compact = matches!(
            item.get("kind").and_then(Value::as_str),
            Some("command" | "edit" | "tool")
        );
        let mut map = serializer.serialize_map(None)?;
        for (key, value) in item {
            if !compact
                || !matches!(
                    key.as_str(),
                    "input" | "output" | "changes" | "command_title"
                )
            {
                map.serialize_entry(key, value)?;
            }
        }
        if compact {
            let command = match item.get("input") {
                Some(Value::Object(input)) => input
                    .get("command")
                    .or_else(|| input.get("cmd"))
                    .and_then(Value::as_str),
                Some(Value::String(input)) => Some(input.as_str()),
                _ => None,
            }
            .unwrap_or("");
            let end = command
                .char_indices()
                .nth(512)
                .map_or(command.len(), |(index, _)| index);
            map.serialize_entry("command_title", &command[..end])?;
        }
        map.end()
    }
}

fn detail_field(value: Option<&Value>, fallback: &str) -> String {
    match value {
        Some(Value::String(text)) => text.clone(),
        Some(value) => serde_json::to_string_pretty(value).expect("JSON values serialize"),
        None => fallback.to_owned(),
    }
}
