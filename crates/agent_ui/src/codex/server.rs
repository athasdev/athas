//! Direct connection to the Codex app-server.

use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, Mutex, PoisonError},
};

use futures::{
    FutureExt as _, StreamExt as _,
    channel::{mpsc, oneshot},
    future::BoxFuture,
    stream::FuturesUnordered,
};
use serde_json::{Map, Value, json};

use super::{CodexModel, CodexSettings};
use crate::acp::{
    rpc::{Incoming, RpcConnection, RpcError, Transport},
    schema as acp,
};

/// Command output shown in a tool call, from the end.
const SHOWN_OUTPUT_CHARS: usize = 4000;
const MODEL_OPTION: &str = "model";
const EFFORT_OPTION: &str = "effort";
const DEFAULT_MODEL: &str = "default";
const DEFAULT_EFFORTS: &[&str] = &["low", "medium", "high"];

/// A dynamic tool Codex called that needs the app: open a pull request or issue, or run the
/// hosted browser. The answer is the tool result Codex takes (`contentItems`, `success`).
pub struct HostCall {
    pub tool: String,
    pub arguments: Value,
    /// Unique per call, for the hosted browser's request id.
    pub call_id: String,
    pub respond: oneshot::Sender<Value>,
}

pub type HostCalls = mpsc::UnboundedSender<HostCall>;

/// Hears the settings whenever the session changes the model, effort or mode.
pub type SaveSettings = Arc<dyn Fn(&CodexSettings) + Send + Sync>;

pub struct CodexConfig {
    pub cwd: PathBuf,
    pub folders: Vec<PathBuf>,
    pub settings: CodexSettings,
    /// The hosted browser's tool definition, when it is offered.
    pub browser_tool: Option<Value>,
    pub host: Option<HostCalls>,
    pub save_settings: Option<SaveSettings>,
}

type TurnResult = Result<&'static str, RpcError>;

#[derive(Default)]
struct State {
    initialized: bool,
    settings: CodexSettings,
    models: Vec<CodexModel>,
    thread_default_model: Option<String>,
    thread_id: Option<String>,
    turn_id: Option<String>,
    /// Stop was pressed before Codex named the turn: it is interrupted as soon as it has an id,
    /// instead of running on unwatched.
    interrupt_pending: bool,
    turn: Option<oneshot::Sender<TurnResult>>,
    /// Command output so far, by item id.
    outputs: HashMap<String, String>,
}

pub(crate) struct Codex {
    events: crate::session_connection::Events,
    cancel: mpsc::UnboundedSender<()>,
    codex: Arc<RpcConnection>,
    cwd: PathBuf,
    folders: Vec<PathBuf>,
    browser_tool: Option<Value>,
    host: Option<HostCalls>,
    save_settings: Option<SaveSettings>,
    state: Mutex<State>,
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The app-server takes JSON-RPC without the `jsonrpc` member.
pub(super) fn plain_json_rpc(transport: Transport) -> (Transport, impl Future<Output = ()> + Send + 'static) {
    let Transport { outgoing, incoming } = transport;
    let (tx, mut rx) = mpsc::unbounded::<String>();
    let forward = async move {
        while let Some(line) = rx.next().await {
            if outgoing.unbounded_send(line.replacen("\"jsonrpc\":\"2.0\",", "", 1)).is_err() {
                break;
            }
        }
    };
    (Transport { outgoing: tx, incoming }, forward)
}

pub(crate) fn connect(
    codex: Transport,
    config: CodexConfig,
) -> (
    Arc<Codex>,
    mpsc::UnboundedReceiver<crate::acp::client::ClientEvent>,
    BoxFuture<'static, ()>,
) {
    let (events, receiver) = mpsc::unbounded();
    let (cancel, mut cancelled) = mpsc::unbounded();
    let (codex, forward) = plain_json_rpc(codex);
    let (codex_rpc, mut codex_in, codex_reader) = RpcConnection::new(codex);
    let bridge = Arc::new(Codex {
        events,
        cancel,
        codex: codex_rpc.clone(),
        cwd: config.cwd,
        folders: config.folders,
        browser_tool: config.browser_tool,
        host: config.host,
        save_settings: config.save_settings,
        state: Mutex::new(State {
            settings: config.settings,
            ..Default::default()
        }),
    });
    let client = bridge.clone();
    let io = async move {
        let mut handlers: FuturesUnordered<BoxFuture<'static, ()>> = FuturesUnordered::new();
        let mut codex_reader = codex_reader.boxed().fuse();
        let mut forward = forward.boxed().fuse();
        loop {
            futures::select! {
                _ = codex_reader => {}
                _ = forward => {}
                _ = cancelled.select_next_some() => handlers.push(bridge.clone().interrupt().boxed()),
                message = codex_in.next() => match message {
                    Some(Incoming::Response { id, result }) => codex_rpc.resolve(id, result),
                    Some(Incoming::Notification { method, params }) => bridge.on_notification(&method, &params),
                    Some(Incoming::Request { id, method, params }) => handlers.push(bridge.clone().on_request(id, method, params).boxed()),
                    None => {
                        break;
                    }
                },
                _ = handlers.select_next_some() => {}
            }
        }
        bridge.finish_turn(Err(RpcError::new(RpcError::DISCONNECTED, "Codex app-server exited")));
        bridge.cancel.close_channel();
        bridge.events.close_channel();
        codex_rpc.fail_pending();
        codex_rpc.close();
    }.boxed();
    (client, receiver, io)
}

impl Codex {
    pub(crate) fn cancel(&self) {
        let _ = self.cancel.unbounded_send(());
    }
    pub(crate) fn is_closed(&self) -> bool {
        self.cancel.is_closed()
    }

    pub(crate) fn set_mode(&self, mode: &str) -> Result<(), RpcError> {
        if !["default", "plan"].contains(&mode) {
            return Err(RpcError::invalid_params("unknown mode"));
        }
        self.change_settings(|settings| settings.collaboration_mode = Some(mode.to_string()));
        Ok(())
    }
    pub(crate) fn set_config(
        &self,
        option: &str,
        value: &str,
    ) -> Result<acp::SetSessionConfigOptionResponse, RpcError> {
        let value = value.to_owned();
        match option {
            MODEL_OPTION => {
                let models = lock(&self.state).models.clone();
                self.change_settings(|settings| {
                    settings.model = (value != DEFAULT_MODEL).then(|| value.clone());
                    let model = models.iter().find(|model| {
                        if value == DEFAULT_MODEL {
                            model.is_default
                        } else {
                            model.id == value
                        }
                    });
                    if let Some(effort) = model.and_then(|model| {
                        super::effort_for_model(model, settings.effort.as_deref())
                    }) {
                        settings.effort = Some(effort);
                    }
                });
            }
            EFFORT_OPTION => self.change_settings(|settings| settings.effort = Some(value)),
            other => return Err(RpcError::invalid_params(format!("unknown option {other}"))),
        }

        serde_json::from_value(json!({"configOptions":self.config_options()}))
            .map_err(RpcError::invalid_params)
    }
    pub(crate) async fn ext_request(&self, method: &str, params: Value) -> Result<Value, RpcError> {
        match method {
            super::MODELS_METHOD => {
                self.ensure_initialized().await?;
                let models = self
                    .codex
                    .request_value(
                        "model/list",
                        json!({ "limit": 100, "includeHidden": false }),
                    )
                    .await?;
                lock(&self.state).models = super::normalize_models(&models);
                Ok(json!({ "configOptions": self.config_options() }))
            }
            super::SKILLS_METHOD => {
                self.ensure_initialized().await?;
                let force = params
                    .get("force")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                self.codex
                    .request_value(
                        "skills/list",
                        json!({ "cwds": [self.cwd.to_string_lossy()], "forceReload": force }),
                    )
                    .await
            }
            other => Err(RpcError::method_not_found(other)),
        }
    }

    fn change_settings(&self, change: impl FnOnce(&mut CodexSettings)) {
        let settings = {
            let mut state = lock(&self.state);
            change(&mut state.settings);
            state.settings.clone()
        };
        if let Some(save) = &self.save_settings {
            save(&settings);
        }
    }

    async fn ensure_initialized(&self) -> Result<(), RpcError> {
        if lock(&self.state).initialized {
            return Ok(());
        }
        self.codex
            .request_value(
                "initialize",
                json!({
                    "clientInfo": { "name": "athas", "title": "Athas", "version": env!("CARGO_PKG_VERSION") },
                    "capabilities": { "experimentalApi": true },
                }),
            )
            .await?;
        self.codex.notify("initialized", json!({}));
        let account = self.codex.request_value("account/read", json!({ "refreshToken": false })).await?;
        if account.get("account").is_none_or(Value::is_null) && account.get("requiresOpenaiAuth").and_then(Value::as_bool) == Some(true) {
            return Err(RpcError::new(RpcError::AUTH_REQUIRED, "Sign in to Codex with `codex login`"));
        }
        if let Ok(models) = self.codex.request_value("model/list", json!({ "limit": 100, "includeHidden": false })).await {
            lock(&self.state).models = super::normalize_models(&models);
        }
        lock(&self.state).initialized = true;
        Ok(())
    }

    pub(crate) async fn open(
        &self,
        resume: Option<String>,
        have_history: bool,
    ) -> Result<crate::acp::OpenedSession, crate::acp::OpenError> {
        use crate::acp::OpenError;
        let mut lost = false;
        let result = match self.start(resume.clone(), !have_history).await {
            Err(error)
                if resume.is_some()
                    && have_history
                    && error.code == RpcError::RESOURCE_NOT_FOUND =>
            {
                lost = true;
                self.start(None, false).await
            }
            other => other,
        };
        let session_id = result.map_err(|e| {
            if e.code == RpcError::AUTH_REQUIRED {
                OpenError::AuthRequired(Vec::new(), None)
            } else {
                OpenError::Failed(e)
            }
        })?;
        Ok(crate::acp::OpenedSession {
            session_id,
            modes: Some(
                serde_json::from_value(self.modes())
                    .map_err(|e| OpenError::Failed(RpcError::invalid_params(e)))?,
            ),
            config_options: Some(
                serde_json::from_value(self.config_options())
                    .map_err(|e| OpenError::Failed(RpcError::invalid_params(e)))?,
            ),
            context_lost: lost,
            skipped_mcp: vec![],
        })
    }
    async fn start(&self, resume: Option<String>, replay: bool) -> Result<String, RpcError> {
        self.ensure_initialized().await?;
        let resuming = resume.is_some();
        let mut params = Map::new();
        if !self.folders.is_empty() {
            params.insert(
                "config".into(),
                json!({ "sandbox_workspace_write.writable_roots": self.folders }),
            );
        }
        let result = match resume {
            Some(thread_id) => {
                params.insert("threadId".into(), json!(thread_id));
                self.codex
                    .request_value("thread/resume", Value::Object(params))
                    .await
                    .map_err(|error| RpcError::new(RpcError::RESOURCE_NOT_FOUND, error.message))?
            }
            None => {
                let settings = lock(&self.state).settings.clone();
                params.extend([
                    ("serviceName".to_string(), json!("athas")),
                    ("cwd".to_string(), json!(self.cwd.to_string_lossy())),
                    ("ephemeral".to_string(), json!(false)),
                    (
                        "dynamicTools".to_string(),
                        super::dynamic_tools(self.browser_tool.clone()),
                    ),
                ]);
                super::apply_thread_settings(&mut params, &settings);
                super::apply_athas_developer_instructions(&mut params);
                self.codex
                    .request_value("thread/start", Value::Object(params))
                    .await?
            }
        };
        let thread_id = result
            .pointer("/thread/id")
            .and_then(Value::as_str)
            .ok_or_else(|| RpcError::internal("Codex returned a thread without an id"))?
            .to_string();
        {
            let mut state = lock(&self.state);
            state.thread_id = Some(thread_id.clone());
            if state.settings.model.is_none() {
                state.thread_default_model = result
                    .get("model")
                    .and_then(Value::as_str)
                    .filter(|id| !id.is_empty())
                    .map(str::to_owned);
            }
        }
        if resuming && replay {
            let mut updates = super::thread_history_updates(&result);
            if updates.is_empty() {
                let thread = self
                    .codex
                    .request_value(
                        "thread/read",
                        json!({ "threadId": thread_id, "includeTurns": true }),
                    )
                    .await?;
                updates = super::thread_history_updates(&thread);
            }
            for update in updates {
                self.notify(update);
            }
        }
        Ok(thread_id)
    }

    pub(crate) async fn list_threads(&self) -> Result<Vec<acp::SessionInfo>, RpcError> {
        self.ensure_initialized().await?;
        let cwd = self.cwd.to_string_lossy();
        let mut request = json!({"limit":super::THREAD_LIMIT,"cwd":cwd});
        let mut sessions = Vec::new();
        let mut seen = std::collections::HashSet::new();
        loop {
            let threads = self
                .codex
                .request_value("thread/list", request.clone())
                .await?;
            for row in super::threads_as_sessions(&threads, &cwd) {
                sessions.push(serde_json::from_value(row).map_err(RpcError::invalid_params)?);
            }
            let Some(cursor) = threads["nextCursor"]
                .as_str()
                .filter(|cursor| !cursor.is_empty() && seen.insert(cursor.to_string()))
            else {
                break;
            };
            request["cursor"] = json!(cursor);
        }
        Ok(sessions)
    }

    fn modes(&self) -> Value {
        let current = lock(&self.state).settings.collaboration_mode.clone().unwrap_or_else(|| "default".into());
        json!({
            "currentModeId": current,
            "availableModes": [
                { "id": "default", "name": "Agent", "description": "Codex edits files and runs commands" },
                { "id": "plan", "name": "Plan", "description": "Codex proposes a plan first" },
            ],
        })
    }

    fn config_options(&self) -> Value {
        let state = lock(&self.state);
        let current_model = state.settings.model.clone().unwrap_or_else(|| DEFAULT_MODEL.into());
        let default_name = match state.thread_default_model.as_deref() {
            Some(id) => state.models.iter().find(|model| model.id == id).map_or(id, |model| model.name.as_str()),
            None => state.models.iter().find(|model| model.is_default).map_or(super::NAME, |model| model.name.as_str()),
        };
        let mut models = vec![json!({ "value": DEFAULT_MODEL, "name": default_name })];
        models.extend(state.models.iter().map(|model| {
            let mut option = json!({ "value": model.id, "name": model.name });
            if !model.description.is_empty() {
                option["description"] = json!(model.description);
            }
            option
        }));
        if current_model != DEFAULT_MODEL && !state.models.iter().any(|model| model.id == current_model) {
            models.push(json!({ "value": current_model, "name": current_model }));
        }
        let model = state.models.iter().find(|model| match &state.settings.model {
            Some(id) => &model.id == id,
            None => model.is_default,
        });
        let mut efforts: Vec<String> = match model {
            Some(model) if !model.efforts.is_empty() => model.efforts.clone(),
            _ => DEFAULT_EFFORTS.iter().map(|effort| effort.to_string()).collect(),
        };
        let default_effort = model.map(|model| model.default_effort.clone()).filter(|effort| !effort.is_empty());
        let effort = state.settings.effort.clone().unwrap_or_else(|| "medium".into());
        if !efforts.contains(&effort) {
            efforts.push(effort.clone());
        }
        json!([
            { "id": MODEL_OPTION, "name": "Model", "category": "model", "type": "select", "currentValue": current_model, "options": models },
            {
                "id": EFFORT_OPTION,
                "name": "Reasoning",
                "category": "thought_level",
                "type": "select",
                "currentValue": effort,
                "options": efforts
                    .iter()
                    .map(|effort| {
                        let mut option = json!({ "value": effort, "name": effort });
                        let description = model.and_then(|model| model.effort_descriptions.iter().find(|(value, _)| value == effort)).map(|(_, label)| label);
                        if let Some(description) = description.filter(|label| *label != effort) {
                            option["description"] = json!(description);
                        }
                        option
                    })
                    .collect::<Vec<_>>(),
                "_meta": { "defaultValue": default_effort },
            },
        ])
    }

    fn notify(&self, update: Value) {
        crate::session_connection::update(&self.events, update);
    }

    pub(crate) async fn prompt(
        &self,
        prompt: Vec<acp::ContentBlock>,
    ) -> Result<acp::PromptResponse, RpcError> {
        let mut text = String::new();
        let mut images = Vec::new();
        for block in &prompt {
            match block {
                acp::ContentBlock::Text(block) => text.push_str(&block.text),
                acp::ContentBlock::Image(image) => images.push(json!({ "type": "image", "url": format!("data:{};base64,{}", image.mime_type, image.data) })),
                acp::ContentBlock::ResourceLink(link) => {
                    let path = link.uri.strip_prefix("file://").unwrap_or(&link.uri);
                    text.push_str(&format!("\n\n@{path}"));
                }
                acp::ContentBlock::Resource(resource) => {
                    if let acp::EmbeddedResourceResource::TextResourceContents(contents) = &resource.resource {
                        let fence = if contents.text.contains("```") { "````" } else { "```" };
                        text.push_str(&format!("\n\nAttached {}:\n{fence}\n{}\n{fence}", contents.uri, contents.text));
                    }
                }
                _ => {}
            }
        }
        let mut input = Vec::new();
        if !text.is_empty() {
            input.push(json!({ "type": "text", "text": text, "text_elements": [] }));
        }
        input.extend(images);
        let (thread_id, settings, done, default_model) = {
            let mut state = lock(&self.state);
            let thread_id = state.thread_id.clone().ok_or_else(|| RpcError::invalid_params("no session"))?;
            let (tx, rx) = oneshot::channel();
            state.turn = Some(tx);
            state.turn_id = None;
            state.interrupt_pending = false;
            let default_model = state.models.iter().find(|model| model.is_default).map(|model| model.id.clone());
            (thread_id, state.settings.clone(), rx, default_model)
        };
        let mut params = Map::from_iter([("threadId".to_string(), json!(thread_id)), ("input".to_string(), Value::Array(input))]);
        super::apply_turn_settings(&mut params, &settings, default_model.as_deref());
        match self.codex.request_value("turn/start", Value::Object(params)).await {
            Ok(response) => {
                if let Some(turn_id) = response.pointer("/turn/id").and_then(Value::as_str) {
                    let stopped = {
                        let mut state = lock(&self.state);
                        if std::mem::take(&mut state.interrupt_pending) {
                            true
                        } else {
                            state.turn_id.get_or_insert_with(|| turn_id.to_string());
                            false
                        }
                    };
                    if stopped {
                        let _ = self.codex.request_value("turn/interrupt", json!({ "threadId": thread_id, "turnId": turn_id })).await;
                    }
                }
            }
            Err(error) => {
                lock(&self.state).turn = None;
                return Err(error);
            }
        }
        match done.await {
            Ok(Ok(stop)) => serde_json::from_value(json!({ "stopReason": stop }))
                .map_err(RpcError::invalid_params),
            Ok(Err(error)) => Err(error),
            Err(_) => Err(RpcError::new(
                RpcError::DISCONNECTED,
                "Codex app-server stopped",
            )),
        }
    }

    async fn interrupt(self: Arc<Self>) {
        let (thread_id, turn_id) = {
            let state = lock(&self.state);
            (state.thread_id.clone(), state.turn_id.clone())
        };
        match (thread_id, turn_id) {
            (Some(thread_id), Some(turn_id)) => {
                if self.codex.request_value("turn/interrupt", json!({ "threadId": thread_id, "turnId": turn_id })).await.is_err() {
                    self.finish_turn(Ok("cancelled"));
                }
            }
            (Some(_), None) => {
                lock(&self.state).interrupt_pending = true;
                self.finish_turn(Ok("cancelled"));
            }
            _ => self.finish_turn(Ok("cancelled")),
        }
    }

    fn finish_turn(&self, result: TurnResult) {
        let turn = {
            let mut state = lock(&self.state);
            state.turn_id = None;
            state.outputs.clear();
            state.turn.take()
        };
        if let Some(turn) = turn {
            let _ = turn.send(result);
        }
    }

    /// Whether an event belongs to the thread and turn this session runs.
    fn is_current(&self, params: &Value) -> bool {
        let state = lock(&self.state);
        let Some(thread_id) = state.thread_id.as_deref() else { return false };
        if params.get("threadId").and_then(Value::as_str) != Some(thread_id) {
            return false;
        }
        let event_turn = params.get("turnId").and_then(Value::as_str).or_else(|| params.pointer("/turn/id").and_then(Value::as_str));
        match (state.turn_id.as_deref(), event_turn) {
            (Some(current), Some(event)) => current == event,
            _ => true,
        }
    }

    fn on_notification(&self, method: &str, params: &Value) {
        if method == "thread/name/updated" {
            let current = lock(&self.state).thread_id.clone();
            let title = params.get("threadName").and_then(Value::as_str).map(str::trim).unwrap_or_default();
            if current.as_deref() == params.get("threadId").and_then(Value::as_str) && !title.is_empty() {
                self.notify(json!({ "sessionUpdate": "session_info_update", "title": title }));
            }
            return;
        }
        if !self.is_current(params) {
            return;
        }
        match method {
            "turn/plan/updated" => {
                let entries = params["plan"].as_array().into_iter().flatten().filter_map(|step| {
                    let status = match step["status"].as_str() {
                        Some("completed") => "completed",
                        Some("inProgress" | "in_progress") => "in_progress",
                        _ => "pending",
                    };
                    Some(json!({"content":step["step"].as_str()?, "priority":"medium", "status":status}))
                }).collect::<Vec<_>>();
                self.notify(json!({"sessionUpdate":"plan","entries":entries}));
            }
            "mcpServer/elicitation/completed" => {
                if let Some(id) = params["elicitationId"].as_str() {
                    let _ = self.events.unbounded_send(crate::acp::client::ClientEvent::ElicitationComplete(id.to_owned()));
                }
            }
            "turn/started" => {
                if let Some(turn_id) = params.pointer("/turn/id").and_then(Value::as_str) {
                    let mut state = lock(&self.state);
                    // A turn already stopped is not adopted: its events stay out of the chat until
                    // the `turn/start` answer interrupts it.
                    if !state.interrupt_pending {
                        state.turn_id = Some(turn_id.to_string());
                    }
                }
            }
            "item/agentMessage/delta" => {
                let delta = params.get("delta").and_then(Value::as_str).unwrap_or_default();
                let mut update = json!({ "sessionUpdate": "agent_message_chunk", "content": { "type": "text", "text": delta } });
                if let Some(item) = params.get("itemId").and_then(Value::as_str) {
                    update["messageId"] = json!(item);
                }
                self.notify(update);
            }
            "item/reasoning/summaryTextDelta" | "item/reasoning/textDelta" => {
                let delta = params.get("delta").and_then(Value::as_str).unwrap_or_default();
                self.notify(json!({ "sessionUpdate": "agent_thought_chunk", "content": { "type": "text", "text": delta } }));
            }
            "item/started" => {
                let Some(item) = params.get("item").filter(|item| super::is_tool_item(item)) else { return };
                let Some(id) = item.get("id").and_then(Value::as_str) else { return };
                self.notify(json!({
                    "sessionUpdate": "tool_call",
                    "toolCallId": id,
                    "title": super::item_title(item),
                    "kind": super::item_kind(item),
                    "status": "in_progress",
                    "locations": self.locations(item),
                    "content": self.diff_content(item),
                    "rawInput": item,
                }));
            }
            "item/commandExecution/outputDelta" => {
                let Some(id) = params.get("itemId").and_then(Value::as_str) else { return };
                let delta = params.get("delta").and_then(Value::as_str).unwrap_or_default();
                let output = {
                    let mut state = lock(&self.state);
                    let output = state.outputs.entry(id.to_string()).or_default();
                    output.push_str(delta);
                    // Only the tail is ever shown: keep a little more than that, so a command
                    // printing megabytes is not copied and counted whole on every delta.
                    let keep = SHOWN_OUTPUT_CHARS * 8;
                    if output.len() > keep * 2 {
                        let mut start = output.len() - keep;
                        while !output.is_char_boundary(start) {
                            start += 1;
                        }
                        output.drain(..start);
                    }
                    output.clone()
                };
                self.notify(json!({ "sessionUpdate": "tool_call_update", "toolCallId": id, "content": [output_content(&output)] }));
            }
            "item/completed" => {
                let Some(item) = params.get("item").filter(|item| super::is_tool_item(item)) else { return };
                let Some(id) = item.get("id").and_then(Value::as_str) else { return };
                let failed = item.get("error").is_some_and(|error| !error.is_null())
                    || matches!(item.get("status").and_then(Value::as_str), Some("failed" | "declined"));
                let mut content = self.diff_content(item);
                if content.is_empty() {
                    let output = item
                        .get("aggregatedOutput")
                        .and_then(Value::as_str)
                        .map(str::to_string)
                        .or_else(|| lock(&self.state).outputs.remove(id))
                        .or_else(|| item.pointer("/error/message").and_then(Value::as_str).map(str::to_string));
                    content.extend(output.filter(|output| !output.trim().is_empty()).map(|output| output_content(&output)));
                }
                self.notify(json!({
                    "sessionUpdate": "tool_call_update",
                    "toolCallId": id,
                    "status": if failed { "failed" } else { "completed" },
                    "content": content,
                    "rawOutput": item,
                }));
            }
            "thread/tokenUsage/updated" => {
                // `last` is the request that just ran, and what it sent is what sits in the
                // model's context now. `total` is everything the thread has ever spent: it
                // keeps climbing and goes past the window, which the context meter then drew
                // as 100% of a window twice its size. An older build that sends only `total`
                // still gets a number rather than nothing.
                let used = params
                    .pointer("/tokenUsage/last/totalTokens")
                    .or_else(|| params.pointer("/tokenUsage/total/totalTokens"))
                    .and_then(Value::as_u64);
                let size = params.pointer("/tokenUsage/modelContextWindow").and_then(Value::as_u64);
                if let (Some(used), Some(size)) = (used, size) {
                    self.notify(json!({ "sessionUpdate": "usage_update", "used": used, "size": size }));
                }
            }
            "error" => {
                if params.get("willRetry").and_then(Value::as_bool) == Some(true) {
                    return;
                }
                let message = params
                    .pointer("/error/message")
                    .or_else(|| params.get("message"))
                    .and_then(Value::as_str)
                    .unwrap_or("Codex app-server error")
                    .to_string();
                self.finish_turn(Err(RpcError::internal(message)));
            }
            "turn/completed" => {
                let status = params.pointer("/turn/status").and_then(Value::as_str).unwrap_or_default();
                let result = match status {
                    "failed" => Err(RpcError::internal(params.pointer("/turn/error/message").and_then(Value::as_str).unwrap_or("Codex turn failed"))),
                    "interrupted" | "canceled" | "cancelled" => Ok("cancelled"),
                    _ => Ok("end_turn"),
                };
                self.finish_turn(result);
            }
            _ => {}
        }
    }

    fn absolute(&self, path: &str) -> PathBuf {
        let path = PathBuf::from(path);
        if path.is_absolute() { path } else { self.cwd.join(path) }
    }

    fn diff_content(&self, item: &Value) -> Vec<Value> {
        super::file_change_diffs(item)
            .into_iter()
            .map(|(path, old, new)| json!({ "type": "diff", "path": self.absolute(&path), "oldText": (!old.is_empty()).then_some(old), "newText": new }))
            .collect()
    }

    fn locations(&self, item: &Value) -> Vec<Value> {
        super::file_change_diffs(item).into_iter().map(|(path, ..)| json!({ "path": self.absolute(&path) })).collect()
    }

    async fn on_request(self: Arc<Self>, id: Value, method: String, params: Value) {
        let result = if params["threadId"].is_string() && !self.is_current(&params) {
            Err(RpcError::invalid_params("Request for an inactive turn"))
        } else if matches!(method.as_str(), "item/tool/requestUserInput" | "tool/requestUserInput") {
            let answers = crate::native_questions::ask(&self.events, &params, false).await.unwrap_or_else(|| json!({}));
            Ok(json!({ "answers": answers }))
        } else if method == "mcpServer/elicitation/request" {
            Ok(crate::native_questions::elicit(&self.events, params).await)
        } else if method == "item/permissions/requestApproval" {
            let requested = &params["permissions"];
            let reason = params["reason"].as_str().unwrap_or("Grant permissions for this turn");
            let allow = requested.is_object() && crate::session_connection::approve(&self.events, json!({
                "toolCallId": params["itemId"], "title": format!("{reason}: {requested}"), "kind":"other",
                "status":"pending", "rawInput":requested
            })).await;
            Ok(json!({"permissions":if allow { requested.clone() } else {json!({})}, "scope":"turn"}))
        } else if method.ends_with("/requestApproval") {
            Ok(self.approve(&id, &method, &params).await)
        } else if method == "item/tool/call" {
            Ok(self.dynamic_tool(&id, &params).await)
        } else {
            Err(RpcError::method_not_found(&method))
        };
        self.codex.respond(id, result);
    }

    /// Asks the user whether Codex may run a command or change files.
    async fn approve(&self, id: &Value, method: &str, params: &Value) -> Value {
        let file_change = method.contains("fileChange");
        let tool_call_id = params
            .get("itemId")
            .and_then(Value::as_str)
            .map(str::to_string)
            .unwrap_or_else(|| format!("codex-approval-{id}"));
        let title = params
            .get("command")
            .and_then(Value::as_str)
            .map(str::to_string)
            .or_else(|| {
                params
                    .get("reason")
                    .and_then(Value::as_str)
                    .map(str::to_string)
            })
            .unwrap_or_else(|| {
                if file_change {
                    "Apply file changes".into()
                } else {
                    "Run a command".into()
                }
            });
        let accepted = crate::session_connection::approve(&self.events, json!({
            "toolCallId":tool_call_id, "title": title, "kind": if file_change {"edit"} else {"execute"}, "status":"pending", "rawInput":params
        })).await;
        json!({ "decision": if accepted { "accept" } else { "decline" } })
    }

    async fn dynamic_tool(&self, id: &Value, params: &Value) -> Value {
        let tool = params.get("tool").and_then(Value::as_str).unwrap_or_default().to_string();
        let arguments = params.get("arguments").cloned().unwrap_or(Value::Null);
        match tool.as_str() {
            super::SET_CHAT_TITLE_TOOL => match super::chat_title(&arguments) {
                Ok(title) => {
                    self.notify(json!({ "sessionUpdate": "session_info_update", "title": title }));
                    super::tool_result(format!("Athas chat renamed to \"{title}\"."), true)
                }
                Err(error) => super::tool_result(error, false),
            },
            super::OPEN_PULL_REQUEST_TOOL | super::OPEN_ISSUE_TOOL => {
                let resource = if tool == super::OPEN_PULL_REQUEST_TOOL { "pull request" } else { "issue" };
                if let Err(error) = super::resource_number(&arguments, resource) {
                    return super::tool_result(error, false);
                }
                self.host_call(&tool, arguments, id).await
            }
            super::BROWSER_TOOL if self.browser_tool.is_some() => self.host_call(&tool, arguments, id).await,
            other => super::tool_result(format!("Unknown Athas tool: {other}"), false),
        }
    }

    async fn host_call(&self, tool: &str, arguments: Value, id: &Value) -> Value {
        let call_id = {
            let state = lock(&self.state);
            format!("{}:{}:{id}", state.thread_id.as_deref().unwrap_or_default(), state.turn_id.as_deref().unwrap_or_default())
        };
        let Some(host) = &self.host else { return super::tool_result("Athas is not available to run this tool.", false) };
        let (respond, answer) = oneshot::channel();
        if host.unbounded_send(HostCall { tool: tool.to_string(), arguments, call_id, respond }).is_err() {
            return super::tool_result("Athas is not available to run this tool.", false);
        }
        answer.await.unwrap_or_else(|_| super::tool_result("Athas closed the session.", false))
    }
}

fn output_content(output: &str) -> Value {
    let skip = output.chars().count().saturating_sub(SHOWN_OUTPUT_CHARS);
    let shown: String = output.chars().skip(skip).collect();
    json!({ "type": "content", "content": { "type": "text", "text": format!("```\n{}\n```", shown.trim_end()) } })
}
