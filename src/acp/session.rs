use std::sync::mpsc::Sender;

use serde::Deserialize;
use serde_json::{Value, json};

use super::Event;

pub(super) struct Session {
    rpc: Rpc,
    phase: Phase,
}

enum Phase {
    Initializing {
        request_id: i64,
        cwd: String,
        resume: Option<String>,
    },
    Opening {
        request_id: i64,
        method: &'static str,
        existing: Option<String>,
    },
    Ready {
        session_id: String,
        turn: Option<Turn>,
    },
}

struct Turn {
    request_id: i64,
    cancelling: bool,
    permissions: Vec<PendingPermission>,
}

struct PendingPermission {
    id: Value,
    option_ids: Vec<String>,
}

impl Session {
    pub(super) fn initialize(
        outgoing: Sender<Value>,
        cwd: &str,
        resume: Option<&str>,
    ) -> Result<Self, String> {
        let mut rpc = Rpc {
            outgoing,
            next_id: 1,
        };
        let request_id = rpc.request(
            "initialize",
            json!({
                "protocolVersion": 1,
                "clientCapabilities": {},
            }),
        )?;
        Ok(Self {
            rpc,
            phase: Phase::Initializing {
                request_id,
                cwd: cwd.to_owned(),
                resume: resume.map(str::to_owned),
            },
        })
    }

    pub(super) fn prompt(&mut self, text: &str) -> Result<(), String> {
        let Phase::Ready { session_id, turn } = &mut self.phase else {
            return Err("ACP session is still opening".into());
        };
        if turn.is_some() {
            return Err("ACP session already has an active prompt".into());
        }
        let request_id = self.rpc.request(
            "session/prompt",
            json!({
                "sessionId": session_id,
                "prompt": [{ "type": "text", "text": text }],
            }),
        )?;
        *turn = Some(Turn {
            request_id,
            cancelling: false,
            permissions: Vec::new(),
        });
        Ok(())
    }

    pub(super) fn cancel(&mut self) -> Result<(), String> {
        let Phase::Ready { session_id, turn } = &mut self.phase else {
            return Err("ACP session is still opening".into());
        };
        if let Some(turn) = turn
            && !turn.cancelling
        {
            self.rpc.send(json!({
                "jsonrpc": "2.0",
                "method": "session/cancel",
                "params": { "sessionId": session_id },
            }))?;
            turn.cancelling = true;
            turn.cancel_permissions(&self.rpc)?;
        }
        Ok(())
    }

    pub(super) fn answer(&mut self, id: &Value, option: Option<&str>) -> Result<(), String> {
        let Phase::Ready {
            turn: Some(turn), ..
        } = &mut self.phase
        else {
            return Err(format!("no pending ACP permission request with id {id}"));
        };
        let index = turn
            .permission_index(id)
            .ok_or_else(|| format!("no pending ACP permission request with id {id}"))?;
        if let Some(option) = option
            && !turn.permissions[index]
                .option_ids
                .iter()
                .any(|id| id == option)
        {
            return Err(format!(
                "unknown option {option:?} for ACP permission request {id}"
            ));
        }
        self.rpc.permission(id, option)?;
        turn.permissions.remove(index);
        Ok(())
    }

    pub(super) fn message(
        &mut self,
        message: &Value,
        events: &mut Vec<Event>,
    ) -> Result<(), String> {
        if message["jsonrpc"] != "2.0" {
            return Err("ACP agent sent a message without JSON-RPC 2.0 framing".into());
        }
        if let Some(method) = message.get("method") {
            let method = method
                .as_str()
                .ok_or("ACP message method must be a string")?;
            let params = &message["params"];
            if let Some(id) = message.get("id") {
                return self.agent_request(method, id, params, events);
            }
            if method == "session/update" {
                self.session_update(params, events);
            }
            if method == "$/cancel_request"
                && let Phase::Ready {
                    turn: Some(turn), ..
                } = &mut self.phase
                && let Some(id) = params.get("requestId")
                && let Some(index) = turn.permission_index(id)
            {
                self.rpc.permission(id, None)?;
                turn.permissions.remove(index);
            }
            return Ok(());
        }
        self.response(message, events)
    }

    fn response(&mut self, message: &Value, events: &mut Vec<Event>) -> Result<(), String> {
        // Outbound requests use numeric ids. A request from the agent has its own id space,
        // and unknown, duplicate, or string response ids cannot advance the session.
        let Some(id) = message["id"].as_i64() else {
            return Ok(());
        };
        match &mut self.phase {
            Phase::Initializing {
                request_id,
                cwd,
                resume,
            } if *request_id == id => {
                let result = rpc_result(message, "initialize")?;
                if result["protocolVersion"] != 1 {
                    return Err(format!(
                        "unsupported ACP protocol version {}",
                        result["protocolVersion"]
                    ));
                }
                let mut params = json!({ "cwd": cwd, "mcpServers": [] });
                let method = if let Some(existing) = resume.as_ref() {
                    params["sessionId"] = json!(existing);
                    let capabilities = &result["agentCapabilities"];
                    if capabilities["sessionCapabilities"]["resume"].is_object() {
                        "session/resume"
                    } else if capabilities["loadSession"] == true {
                        "session/load"
                    } else {
                        return Err(format!(
                            "ACP agent cannot resume session {existing:?}: neither resume nor load was advertised"
                        ));
                    }
                } else {
                    "session/new"
                };
                let request_id = self.rpc.request(method, params)?;
                self.phase = Phase::Opening {
                    request_id,
                    method,
                    existing: resume.take(),
                };
            }
            Phase::Opening {
                request_id,
                method,
                existing,
            } if *request_id == id => {
                let result = rpc_result(message, method)?;
                let session_id = match existing.take() {
                    Some(session_id) => session_id,
                    None => result["sessionId"]
                        .as_str()
                        .ok_or("ACP session/new returned no sessionId")?
                        .to_owned(),
                };
                events.push(Event::Ready(session_id.clone()));
                self.phase = Phase::Ready {
                    session_id,
                    turn: None,
                };
            }
            Phase::Ready { turn, .. }
                if turn.as_ref().is_some_and(|turn| turn.request_id == id) =>
            {
                if let Some(mut finished) = turn.take() {
                    finished.cancel_permissions(&self.rpc)?;
                }
                let result = rpc_result(message, "session/prompt").and_then(|result| {
                    result["stopReason"]
                        .as_str()
                        .ok_or_else(|| "ACP session/prompt returned no stopReason".to_owned())
                });
                events.push(match result {
                    Ok(reason) => Event::Finished(reason.to_owned()),
                    Err(error) => Event::Failed(error),
                });
            }
            _ => {}
        }
        Ok(())
    }

    fn agent_request(
        &mut self,
        method: &str,
        id: &Value,
        params: &Value,
        events: &mut Vec<Event>,
    ) -> Result<(), String> {
        if !(id.is_null() || id.is_string() || id.is_i64()) {
            return self.rpc.error(&Value::Null, -32600, "Invalid request id");
        }
        if let Phase::Ready {
            turn: Some(turn), ..
        } = &self.phase
            && turn.permission_index(id).is_some()
        {
            return Err(format!("ACP agent reused pending request id {id}"));
        }
        if method != "session/request_permission" {
            return self
                .rpc
                .error(id, -32601, &format!("Method not supported: {method}"));
        }
        let Ok(permission) = Permission::deserialize(params) else {
            return self
                .rpc
                .error(id, -32602, "Invalid permission request parameters");
        };
        let Phase::Ready {
            session_id,
            turn: Some(turn),
        } = &mut self.phase
        else {
            return self
                .rpc
                .error(id, -32602, "No active prompt for permission request");
        };
        if *session_id != permission.session_id {
            return self
                .rpc
                .error(id, -32602, "Unknown session for permission request");
        }
        if turn.cancelling {
            return self.rpc.permission(id, None);
        }
        let title = permission
            .tool_call
            .title
            .unwrap_or_else(|| format!("Permission for {}", permission.tool_call.tool_call_id));
        let options: Vec<_> = permission
            .options
            .into_iter()
            .map(|option| (option.option_id, option.name))
            .collect();
        turn.permissions.push(PendingPermission {
            id: id.clone(),
            option_ids: options.iter().map(|(id, _)| id.clone()).collect(),
        });
        events.push(Event::Permission {
            id: id.clone(),
            title,
            options,
        });
        Ok(())
    }

    fn session_update(&self, params: &Value, events: &mut Vec<Event>) {
        let session_id = match &self.phase {
            Phase::Ready { session_id, .. } => session_id,
            Phase::Opening {
                existing: Some(session_id),
                ..
            } => session_id,
            _ => return,
        };
        if params["sessionId"].as_str() == Some(session_id)
            && let Some(event) = update_event(&params["update"])
        {
            events.push(event);
        }
    }
}

impl Turn {
    fn permission_index(&self, id: &Value) -> Option<usize> {
        self.permissions
            .iter()
            .position(|permission| permission.id == *id)
    }

    fn cancel_permissions(&mut self, rpc: &Rpc) -> Result<(), String> {
        for permission in self.permissions.drain(..) {
            rpc.permission(&permission.id, None)?;
        }
        Ok(())
    }
}

struct Rpc {
    outgoing: Sender<Value>,
    next_id: i64,
}

impl Rpc {
    fn send(&self, message: Value) -> Result<(), String> {
        self.outgoing
            .send(message)
            .map_err(|_| "ACP writer is closed".to_owned())
    }

    fn request(&mut self, method: &str, params: Value) -> Result<i64, String> {
        let id = self.next_id;
        self.send(json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }))?;
        self.next_id += 1;
        Ok(id)
    }

    fn error(&self, id: &Value, code: i64, message: &str) -> Result<(), String> {
        self.send(json!({
            "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message },
        }))
    }

    fn permission(&self, id: &Value, option: Option<&str>) -> Result<(), String> {
        let outcome = match option {
            Some(option_id) => json!({ "outcome": "selected", "optionId": option_id }),
            None => json!({ "outcome": "cancelled" }),
        };
        self.send(json!({ "jsonrpc": "2.0", "id": id, "result": { "outcome": outcome } }))
    }
}

fn rpc_result<'a>(message: &'a Value, method: &str) -> Result<&'a Value, String> {
    if let Some(error) = message.get("error") {
        let description = error["message"]
            .as_str()
            .unwrap_or("invalid JSON-RPC error");
        return Err(match error["code"].as_i64() {
            Some(code) => format!("ACP {method}: {description} ({code})"),
            None => format!("ACP {method}: {description}"),
        });
    }
    message
        .get("result")
        .filter(|result| result.is_object())
        .ok_or_else(|| format!("ACP {method} returned an invalid result"))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Permission {
    session_id: String,
    tool_call: PermissionTool,
    options: Vec<PermissionOption>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PermissionTool {
    tool_call_id: String,
    title: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PermissionOption {
    option_id: String,
    name: String,
}

fn update_event(update: &Value) -> Option<Event> {
    let kind = update["sessionUpdate"].as_str()?;
    match kind {
        "agent_message_chunk" => {
            text_content(&update["content"]).map(|text| Event::Text(text.to_owned()))
        }
        "agent_thought_chunk" => {
            text_content(&update["content"]).map(|text| Event::Thought(text.to_owned()))
        }
        "tool_call" | "tool_call_update" => Some(Event::Tool {
            id: update["toolCallId"].as_str()?.to_owned(),
            title: update["title"].as_str().map(str::to_owned),
            status: update["status"]
                .as_str()
                .or((kind == "tool_call").then_some("pending"))
                .map(str::to_owned),
            detail: tool_detail(update),
        }),
        _ => None,
    }
}

fn text_content(content: &Value) -> Option<&str> {
    if content["type"] == "text" {
        return content["text"].as_str();
    }
    None
}

fn tool_detail(update: &Value) -> Option<String> {
    if let Some(content) = update["content"].as_array() {
        let text: Vec<_> = content
            .iter()
            .filter(|entry| entry["type"] == "content")
            .filter_map(|entry| text_content(&entry["content"]))
            .collect();
        if !text.is_empty() {
            return Some(text.join("\n"));
        }
    }
    ["rawOutput", "rawInput"]
        .into_iter()
        .map(|field| &update[field])
        .find(|value| !value.is_null())
        .map(|value| {
            value
                .as_str()
                .map_or_else(|| value.to_string(), str::to_owned)
        })
}
