use std::sync::mpsc::Sender;

use serde::Deserialize;
use serde_json::{Value, json};

use super::{
    AvailableCommand, ConfigChoice, ConfigOption, ConfigOptionSource, Event, PermissionOption,
    PermissionOptionKind, PermissionRequest, PlanEntry, PromptCapabilities, PromptError,
    ToolContent, ToolLocation, ToolUpdate,
};

pub(super) struct Session {
    rpc: Rpc,
    phase: Phase,
    prompt_capabilities: PromptCapabilities,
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
        pending_configs: Vec<PendingConfig>,
    },
}

enum PendingConfigKind {
    ConfigOption,
    LegacyMode,
    LegacyModel,
}

impl PendingConfigKind {
    fn method(&self) -> &'static str {
        match self {
            Self::ConfigOption => "session/set_config_option",
            Self::LegacyMode => "session/set_mode",
            Self::LegacyModel => "session/set_model",
        }
    }
}

struct PendingConfig {
    request_id: i64,
    config_id: String,
    value: String,
    kind: PendingConfigKind,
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
            prompt_capabilities: PromptCapabilities::default(),
        })
    }

    pub(super) fn prompt_capabilities(&self) -> PromptCapabilities {
        self.prompt_capabilities
    }

    pub(super) fn send_prompt(&mut self, blocks: Vec<Value>) -> Result<(), PromptError> {
        let Phase::Ready {
            session_id, turn, ..
        } = &mut self.phase
        else {
            return Err(PromptError::Rejected("ACP session is still opening".into()));
        };
        if turn.is_some() {
            return Err(PromptError::Rejected(
                "ACP session already has an active prompt".into(),
            ));
        }
        let request_id = self
            .rpc
            .request(
                "session/prompt",
                json!({
                    "sessionId": session_id,
                    "prompt": blocks,
                }),
            )
            .map_err(PromptError::Closed)?;
        *turn = Some(Turn {
            request_id,
            cancelling: false,
            permissions: Vec::new(),
        });
        Ok(())
    }

    pub(super) fn cancel(&mut self) -> Result<(), String> {
        let Phase::Ready {
            session_id, turn, ..
        } = &mut self.phase
        else {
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

    pub(super) fn set_config_option(&mut self, config_id: &str, value: &str) -> Result<(), String> {
        let Phase::Ready {
            session_id,
            turn,
            pending_configs,
        } = &mut self.phase
        else {
            return Err("ACP session is still opening".into());
        };
        if turn.is_some() {
            return Err("Cannot change configuration while a prompt is running".into());
        }
        let request_id = self.rpc.request(
            "session/set_config_option",
            json!({
                "sessionId": session_id,
                "configId": config_id,
                "value": value,
            }),
        )?;
        pending_configs.push(PendingConfig {
            request_id,
            config_id: config_id.to_owned(),
            value: value.to_owned(),
            kind: PendingConfigKind::ConfigOption,
        });
        Ok(())
    }

    pub(super) fn set_mode(&mut self, mode_id: &str) -> Result<(), String> {
        let Phase::Ready {
            session_id,
            turn,
            pending_configs,
        } = &mut self.phase
        else {
            return Err("ACP session is still opening".into());
        };
        if turn.is_some() {
            return Err("Cannot change mode while a prompt is running".into());
        }
        let request_id = self.rpc.request(
            "session/set_mode",
            json!({
                "sessionId": session_id,
                "modeId": mode_id,
            }),
        )?;
        pending_configs.push(PendingConfig {
            request_id,
            config_id: "mode".into(),
            value: mode_id.to_owned(),
            kind: PendingConfigKind::LegacyMode,
        });
        Ok(())
    }

    pub(super) fn set_model(&mut self, model_id: &str) -> Result<(), String> {
        let Phase::Ready {
            session_id,
            turn,
            pending_configs,
        } = &mut self.phase
        else {
            return Err("ACP session is still opening".into());
        };
        if turn.is_some() {
            return Err("Cannot change model while a prompt is running".into());
        }
        let request_id = self.rpc.request(
            "session/set_model",
            json!({
                "sessionId": session_id,
                "modelId": model_id,
            }),
        )?;
        pending_configs.push(PendingConfig {
            request_id,
            config_id: "model".into(),
            value: model_id.to_owned(),
            kind: PendingConfigKind::LegacyModel,
        });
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
                events.push(Event::PermissionCancelled(id.clone()));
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
                if let Some(caps) = parse_prompt_capabilities(result) {
                    self.prompt_capabilities = caps;
                    events.push(Event::PromptCapabilities(caps));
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
                let config_options = parse_session_config(result);
                if !config_options.is_empty() {
                    events.push(Event::ConfigOptions(config_options));
                }
                events.push(Event::Ready(session_id.clone()));
                self.phase = Phase::Ready {
                    session_id,
                    turn: None,
                    pending_configs: Vec::new(),
                };
            }
            Phase::Ready {
                pending_configs, ..
            } if pending_configs.iter().any(|p| p.request_id == id) => {
                let pos = pending_configs
                    .iter()
                    .position(|p| p.request_id == id)
                    .unwrap();
                let pending = pending_configs.remove(pos);
                let method = pending.kind.method();
                match rpc_result_allow_null(message, method) {
                    Ok(result) => match pending.kind {
                        PendingConfigKind::ConfigOption => {
                            let options = result
                                .get("configOptions")
                                .and_then(parse_config_options_array);
                            let value = options
                                .as_ref()
                                .and_then(|opts| opts.iter().find(|o| o.id == pending.config_id))
                                .map(|o| o.current_value.clone())
                                .unwrap_or(pending.value);
                            events.push(Event::ConfigChanged {
                                config_id: pending.config_id,
                                value,
                                options,
                            });
                        }
                        PendingConfigKind::LegacyMode => {
                            let value = result
                                .get("currentModeId")
                                .or_else(|| result.get("modeId"))
                                .and_then(Value::as_str)
                                .map(str::to_owned)
                                .unwrap_or(pending.value);
                            events.push(Event::ConfigChanged {
                                config_id: pending.config_id,
                                value,
                                options: None,
                            });
                        }
                        PendingConfigKind::LegacyModel => {
                            let value = result
                                .get("currentModelId")
                                .or_else(|| result.get("modelId"))
                                .and_then(Value::as_str)
                                .map(str::to_owned)
                                .unwrap_or(pending.value);
                            events.push(Event::ConfigChanged {
                                config_id: pending.config_id,
                                value,
                                options: None,
                            });
                        }
                    },
                    Err(error) => {
                        events.push(Event::ConfigError {
                            config_id: pending.config_id,
                            message: error,
                        });
                    }
                }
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
                    Err(error) => Event::PromptFailed(error),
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
        let Some(parsed) = decode_permission_params(id, params) else {
            return self
                .rpc
                .error(id, -32602, "Invalid permission request parameters");
        };
        let Phase::Ready {
            session_id,
            turn: Some(turn),
            ..
        } = &mut self.phase
        else {
            return self
                .rpc
                .error(id, -32602, "No active prompt for permission request");
        };
        if *session_id != parsed.session_id {
            return self
                .rpc
                .error(id, -32602, "Unknown session for permission request");
        }
        if turn.cancelling {
            return self.rpc.permission(id, None);
        }
        turn.permissions.push(PendingPermission {
            id: id.clone(),
            option_ids: parsed
                .request
                .options
                .iter()
                .map(|opt| opt.id.clone())
                .collect(),
        });
        events.push(Event::Permission(parsed.request));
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

pub(super) fn rpc_result<'a>(message: &'a Value, method: &str) -> Result<&'a Value, String> {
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

fn rpc_result_allow_null<'a>(message: &'a Value, method: &str) -> Result<&'a Value, String> {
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
        .filter(|result| result.is_object() || result.is_null())
        .ok_or_else(|| format!("ACP {method} returned an invalid result"))
}

pub(super) fn parse_session_config(result: &Value) -> Vec<ConfigOption> {
    let mut options = result
        .get("configOptions")
        .and_then(parse_config_options_array)
        .unwrap_or_default();
    if !options
        .iter()
        .any(|o| o.effective_category() == Some("model"))
        && let Some(models) = parse_legacy_models(result)
    {
        options.push(models);
    }
    if !options
        .iter()
        .any(|o| o.effective_category() == Some("mode"))
        && let Some(modes) = parse_legacy_modes(result)
    {
        options.push(modes);
    }
    options
}

pub(super) fn parse_config_options_array(value: &Value) -> Option<Vec<ConfigOption>> {
    let items = value.as_array()?;
    let mut options = Vec::new();
    for entry in items {
        let Some(id) = entry
            .get("id")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
        else {
            continue;
        };
        if let Some(kind) = entry.get("type").and_then(Value::as_str)
            && kind != "select"
        {
            continue;
        }
        let name = entry
            .get("name")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(id)
            .to_owned();
        let description = entry
            .get("description")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .map(str::to_owned);
        let category = entry
            .get("category")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .map(str::to_owned);
        let current_value = entry
            .get("currentValue")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let choices = parse_config_choices(entry.get("options"));
        if choices.is_empty() && current_value.is_empty() {
            continue;
        }
        options.push(ConfigOption {
            id: id.to_owned(),
            name,
            description,
            category,
            current_value,
            choices,
            source: ConfigOptionSource::ConfigOption,
        });
    }
    Some(options)
}

fn parse_config_choices(raw: Option<&Value>) -> Vec<ConfigChoice> {
    let Some(items) = raw.and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut choices = Vec::new();
    for item in items {
        if let Some(group_items) = item.get("options").and_then(Value::as_array) {
            let group_name = item
                .get("name")
                .and_then(Value::as_str)
                .or_else(|| item.get("group").and_then(Value::as_str))
                .filter(|s| !s.trim().is_empty())
                .map(str::to_owned);
            for opt in group_items {
                if let Some(choice) = parse_single_choice(opt, group_name.clone()) {
                    choices.push(choice);
                }
            }
        } else if let Some(choice) = parse_single_choice(item, None) {
            choices.push(choice);
        }
    }
    choices
}

fn parse_single_choice(entry: &Value, group: Option<String>) -> Option<ConfigChoice> {
    let value = entry
        .get("value")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())?;
    let name = entry
        .get("name")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(value)
        .to_owned();
    let description = entry
        .get("description")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(str::to_owned);
    Some(ConfigChoice {
        value: value.to_owned(),
        name,
        description,
        group,
    })
}

fn parse_legacy_models(result: &Value) -> Option<ConfigOption> {
    let models = result.get("models")?.as_object()?;
    let current = models
        .get("currentModelId")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let choices: Vec<ConfigChoice> = models
        .get("availableModels")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|entry| {
            let value = entry
                .get("modelId")
                .or_else(|| entry.get("id"))
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())?;
            let name = entry
                .get("name")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
                .unwrap_or(value)
                .to_owned();
            let description = entry
                .get("description")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
                .map(str::to_owned);
            Some(ConfigChoice {
                value: value.to_owned(),
                name,
                description,
                group: None,
            })
        })
        .collect();
    if choices.is_empty() && current.is_empty() {
        return None;
    }
    Some(ConfigOption {
        id: "model".into(),
        name: "Model".into(),
        description: None,
        category: Some("model".into()),
        current_value: current,
        choices,
        source: ConfigOptionSource::LegacyModel,
    })
}

fn parse_legacy_modes(result: &Value) -> Option<ConfigOption> {
    let modes = result.get("modes")?.as_object()?;
    let current = modes
        .get("currentModeId")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let choices: Vec<ConfigChoice> = modes
        .get("availableModes")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|entry| {
            let value = entry
                .get("id")
                .or_else(|| entry.get("modeId"))
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())?;
            let name = entry
                .get("name")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
                .unwrap_or(value)
                .to_owned();
            let description = entry
                .get("description")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
                .map(str::to_owned);
            Some(ConfigChoice {
                value: value.to_owned(),
                name,
                description,
                group: None,
            })
        })
        .collect();
    if choices.is_empty() && current.is_empty() {
        return None;
    }
    Some(ConfigOption {
        id: "mode".into(),
        name: "Mode".into(),
        description: None,
        category: Some("mode".into()),
        current_value: current,
        choices,
        source: ConfigOptionSource::LegacyMode,
    })
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PermissionWire {
    session_id: String,
    tool_call: Value,
    options: Vec<PermissionOptionWire>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PermissionOptionWire {
    option_id: String,
    name: String,
    #[serde(default)]
    kind: Option<Value>,
}

pub(super) struct DecodedPermission {
    pub(super) session_id: String,
    pub(super) request: PermissionRequest,
}

pub(super) fn decode_permission_params(id: &Value, params: &Value) -> Option<DecodedPermission> {
    let wire = PermissionWire::deserialize(params).ok()?;
    let tool = wire.tool_call.as_object()?;
    let tool_call_id = tool.get("toolCallId")?.as_str()?.to_owned();
    let title = tool
        .get("title")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| format!("Permission for {tool_call_id}"));
    let kind = tool
        .get("kind")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(str::to_owned);
    let locations = tool_locations(&wire.tool_call).unwrap_or_default();
    let content = tool_content(&wire.tool_call).unwrap_or_default();
    let raw_input = raw_field(&wire.tool_call, "rawInput");
    let options = wire
        .options
        .into_iter()
        .map(|option| PermissionOption {
            id: option.option_id,
            name: option.name,
            kind: PermissionOptionKind::from_wire(option.kind.as_ref().and_then(Value::as_str)),
        })
        .collect();
    Some(DecodedPermission {
        session_id: wire.session_id,
        request: PermissionRequest {
            id: id.clone(),
            tool_call_id,
            title,
            kind,
            locations,
            content,
            raw_input,
            options,
        },
    })
}

pub(super) fn update_event(update: &Value) -> Option<Event> {
    let kind = update["sessionUpdate"].as_str()?;
    match kind {
        "agent_message_chunk" => {
            text_content(&update["content"]).map(|text| Event::Text(text.to_owned()))
        }
        "agent_thought_chunk" => {
            text_content(&update["content"]).map(|text| Event::Thought(text.to_owned()))
        }
        "plan" | "plan_update" => plan_entries(update).map(Event::Plan),
        "config_option_update" => update
            .get("configOptions")
            .and_then(parse_config_options_array)
            .map(Event::ConfigOptions),
        "available_commands_update" => update
            .get("availableCommands")
            .and_then(parse_available_commands)
            .map(Event::AvailableCommands),
        "current_mode_update" => update
            .get("currentModeId")
            .or_else(|| update.get("modeId"))
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(|mode_id| Event::CurrentMode(mode_id.to_owned())),
        "tool_call" | "tool_call_update" => Some(Event::Tool(ToolUpdate {
            id: update["toolCallId"].as_str()?.to_owned(),
            title: update["title"].as_str().map(str::to_owned),
            kind: update["kind"].as_str().map(str::to_owned),
            status: update["status"].as_str().map(str::to_owned),
            locations: tool_locations(update),
            content: tool_content(update),
            raw_input: raw_field(update, "rawInput"),
            raw_output: raw_field(update, "rawOutput"),
            exit_code: tool_exit_code(update),
        })),
        _ => None,
    }
}

fn text_content(content: &Value) -> Option<&str> {
    if content["type"] == "text" {
        return content["text"].as_str();
    }
    None
}

fn plan_entries(update: &Value) -> Option<Vec<PlanEntry>> {
    let entries = update["entries"].as_array()?;
    let decoded = entries
        .iter()
        .filter_map(|entry| {
            let content = entry["content"].as_str()?.to_owned();
            let status = entry["status"].as_str().unwrap_or("pending").to_owned();
            let priority = entry["priority"].as_str().map(str::to_owned);
            Some(PlanEntry {
                content,
                status,
                priority,
            })
        })
        .collect();
    Some(decoded)
}

fn tool_locations(update: &Value) -> Option<Vec<ToolLocation>> {
    let items = update.get("locations")?.as_array()?;
    let decoded: Vec<ToolLocation> = items
        .iter()
        .filter_map(|entry| {
            let path = entry["path"].as_str()?.trim();
            if path.is_empty() {
                return None;
            }
            let line = entry["line"].as_u64().and_then(|n| u32::try_from(n).ok());
            Some(ToolLocation {
                path: path.to_owned(),
                line,
            })
        })
        .collect();
    if !items.is_empty() && decoded.is_empty() {
        return None;
    }
    Some(decoded)
}

fn tool_content(update: &Value) -> Option<Vec<ToolContent>> {
    let items = update.get("content")?.as_array()?;
    let mut decoded = Vec::new();
    for entry in items {
        match entry["type"].as_str() {
            Some("content") => {
                if let Some(text) = text_content(&entry["content"]) {
                    decoded.push(ToolContent::Text(text.to_owned()));
                }
            }
            Some("text") => {
                if let Some(text) = entry["text"].as_str() {
                    decoded.push(ToolContent::Text(text.to_owned()));
                }
            }
            Some("diff") => {
                if let (Some(path), Some(new_text)) =
                    (entry["path"].as_str(), entry["newText"].as_str())
                {
                    let old_text = entry["oldText"].as_str().map(str::to_owned);
                    decoded.push(ToolContent::Diff {
                        path: path.to_owned(),
                        old_text,
                        new_text: new_text.to_owned(),
                    });
                }
            }
            Some("terminal") => {
                if let Some(id) = entry["terminalId"].as_str() {
                    decoded.push(ToolContent::Terminal(id.to_owned()));
                }
            }
            _ => {}
        }
    }
    if !items.is_empty() && decoded.is_empty() {
        return None;
    }
    Some(decoded)
}

fn raw_field(update: &Value, field: &str) -> Option<String> {
    let value = update.get(field)?;
    if value.is_null() {
        return None;
    }
    Some(match value {
        Value::String(text) => text.clone(),
        other => serde_json::to_string_pretty(other).unwrap_or_else(|_| other.to_string()),
    })
}

fn tool_exit_code(update: &Value) -> Option<i64> {
    update
        .get("rawOutput")
        .and_then(|raw| raw.get("exitCode").or_else(|| raw.get("exit_code")))
        .or_else(|| update.get("exitCode").or_else(|| update.get("exit_code")))
        .and_then(Value::as_i64)
}

pub(super) fn parse_prompt_capabilities(result: &Value) -> Option<PromptCapabilities> {
    let caps = result
        .get("agentCapabilities")?
        .get("promptCapabilities")?
        .as_object()?;
    Some(PromptCapabilities {
        image: caps.get("image").and_then(Value::as_bool).unwrap_or(false),
        audio: caps.get("audio").and_then(Value::as_bool).unwrap_or(false),
        embedded_context: caps
            .get("embeddedContext")
            .and_then(Value::as_bool)
            .unwrap_or(false),
    })
}

pub(super) fn parse_available_commands(value: &Value) -> Option<Vec<AvailableCommand>> {
    let items = value.as_array()?;
    let mut commands = Vec::new();
    for entry in items {
        let Some(raw_name) = entry.get("name").and_then(Value::as_str) else {
            continue;
        };
        let name = raw_name.trim().trim_start_matches('/').trim();
        if name.is_empty() {
            continue;
        }
        let description = entry
            .get("description")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or_default()
            .to_owned();
        let input_hint = entry
            .get("input")
            .and_then(|input| input.get("hint"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|hint| !hint.is_empty())
            .map(str::to_owned);
        commands.push(AvailableCommand {
            name: name.to_owned(),
            description,
            input_hint,
        });
    }
    Some(commands)
}
