use crate::{
    acp::{
        OpenedSession,
        agents::{self, AgentCommand},
        client::ClientEvent,
        process::AgentProcess,
        rpc::{RpcError, Transport},
        schema,
    },
    session_connection::{Events, approve, update},
};
use futures::stream::FusedStream;
use futures::{
    StreamExt,
    channel::{mpsc, oneshot},
};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Provider {
    Claude,
    Antigravity,
}

impl Provider {
    pub fn for_agent(id: &str) -> Option<Self> {
        match agents::catalog_id(id) {
            "claude-acp" => Some(Self::Claude),
            "antigravity-acp" | "antigravity" => Some(Self::Antigravity),
            _ => None,
        }
    }
    pub fn binary(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Antigravity => "agy",
        }
    }
    pub fn hint(self) -> String {
        format!("Install {} from Integrations, then choose Sign in.", self.binary())
    }
    pub fn resolve(self) -> Option<PathBuf> {
        crate::agent_registry::native::resolve(self.binary())
    }
    fn args(self, resume: Option<&str>, settings: &Settings, folders: &[PathBuf]) -> Vec<String> {
        let mut args: Vec<String> = ["--input-format", "stream-json", "--output-format", "stream-json"].into_iter().map(str::to_owned).collect();
        if self == Self::Claude {
            args.extend(["-p", "--verbose", "--include-partial-messages", "--permission-prompt-tool", "stdio"].map(str::to_owned));
        }
        if let Some(id) = resume {
            args.extend([if self == Self::Claude { "--resume" } else { "--conversation" }.into(), id.to_owned()]);
        }
        if settings.mode != "default" {
            args.extend([if self == Self::Claude { "--permission-mode" } else { "--mode" }.into(), settings.mode.clone()]);
        }
        for (flag, value) in [("--model", &settings.model), ("--effort", &settings.effort)] {
            if value != "default" {
                args.extend([flag.into(), value.clone()]);
            }
        }
        for path in folders {
            args.extend(["--add-dir".into(), path.to_string_lossy().into_owned()]);
        }
        args
    }
    fn input(self, prompt: Vec<schema::ContentBlock>) -> Result<Value, RpcError> {
        let mut blocks = Vec::new();
        for item in prompt {
            blocks.push(match item {
                schema::ContentBlock::Text(t) => json!({"type":"text","text":t.text}),
                schema::ContentBlock::ResourceLink(link) => json!({"type":"text","text":format!("\n\n@{}",link.uri.trim_start_matches("file://"))}),
                schema::ContentBlock::Image(image) if self == Self::Claude => {
                    json!({"type":"image","source":{"type":"base64","media_type":image.mime_type,"data":image.data}})
                }
                _ => return Err(RpcError::invalid_params("Unsupported attachment for this CLI")),
            });
        }
        Ok(match self {
            Self::Claude => {
                json!({"type":"user","message":{"role":"user","content":blocks},"parent_tool_use_id":null})
            }
            Self::Antigravity => json!({"event":"user","message":{"content":blocks}}),
        })
    }
}

#[derive(Clone, PartialEq, Eq)]
struct Settings {
    model: String,
    effort: String,
    mode: String,
}

impl Settings {
    fn options(&self, models: &[(String, String)], provider: Provider) -> Value {
        let mut options = vec![];
        if !models.is_empty() || self.model != "default" {
            let mut choices = vec![json!({"value":"default","name":"Default"})];
            choices.extend(models.iter().map(|(value, name)| json!({"value":value,"name":name})));
            if !choices.iter().any(|c| c["value"] == self.model) {
                choices.push(json!({"value":self.model,"name":self.model}));
            }
            options.push(json!({"id":"model","name":"Model","category":"model","type":"select","currentValue":self.model,"options":choices}));
        }
        let levels = ["default","none","low","medium","high","xhigh","max"].into_iter()
            .filter(|level|*level!="none" || provider==Provider::Antigravity)
            .map(|level|json!({"value":level,"name":match level {"default"=>"Default","none"=>"None","low"=>"Low","medium"=>"Medium","high"=>"High","xhigh"=>"Extra high",_=>"Max"}})).collect::<Vec<_>>();
        options.push(json!({
            "id":"effort","name":"Reasoning","category":"thought_level","type":"select","currentValue":self.effort,
            "options":levels
        }));
        json!(options)
    }
}

fn valid_model(value: &str) -> bool {
    value.starts_with(|c: char| c.is_ascii_alphanumeric()) && value.len() <= 200 && value.bytes().all(|c| c.is_ascii_alphanumeric() || b"-_.:/[]".contains(&c))
}

fn claude_models(catalog: &Value) -> Vec<(String, String)> {
    catalog["models"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|model| {
            let id = model["value"].as_str()?;
            if !valid_model(id) || id == "default" {
                return None;
            }
            Some((id.to_owned(), model["displayName"].as_str().unwrap_or(id).to_owned()))
        })
        .collect()
}

fn model_row(line: &str) -> Option<(String, String)> {
    let (id, name) = line.trim().split_once('\t')?;
    (valid_model(id) && !name.trim().is_empty()).then(|| (id.to_owned(), name.trim().to_owned()))
}

struct Process {
    child: AgentProcess,
    _mcp: Option<tempfile::TempDir>,
    io: Transport,
    settings: Settings,
}

pub(crate) struct Session {
    provider: Provider,
    program: PathBuf,
    cwd: PathBuf,
    folders: Vec<PathBuf>,
    events: Events,
    settings: Mutex<Settings>,
    models: Mutex<Vec<(String, String)>>,
    resume: Mutex<Option<String>>,
    idle: Mutex<Option<Process>>,
    mcp: Vec<ai_mcp::McpServerConfig>,
    cancel: Mutex<Option<oneshot::Sender<()>>>,
    executor: gpui::BackgroundExecutor,
}

impl Session {
    pub fn open(
        provider: Provider,
        program: PathBuf,
        cwd: PathBuf,
        folders: Vec<PathBuf>,
        resume: Option<String>,
        mcp: Vec<ai_mcp::McpServerConfig>,
        executor: gpui::BackgroundExecutor,
    ) -> Result<(Arc<Self>, OpenedSession, mpsc::UnboundedReceiver<ClientEvent>), RpcError> {
        if resume.as_deref().is_some_and(|id| !valid_id(id)) {
            return Err(RpcError::invalid_params("Invalid native conversation ID"));
        }
        let (events, receiver) = mpsc::unbounded();
        let settings = Settings { model: "default".into(), effort: "default".into(), mode: "default".into() };
        let models = match provider {
            Provider::Claude => ["Sonnet", "Opus", "Haiku"].into_iter().map(|name| (name.to_lowercase(), name.to_owned())).collect::<Vec<_>>(),
            Provider::Antigravity => Vec::new(),
        };
        let opened = OpenedSession {
            session_id: resume.clone().unwrap_or_default(),
            modes: Some(
                serde_json::from_value(json!({"currentModeId":"default","availableModes":[{"id":"default","name":"Agent"},{"id":"plan","name":"Plan"},{"id":"acceptEdits","name":"Accept edits"},{"id":"auto","name":"Auto"}]}))
                    .map_err(RpcError::invalid_params)?,
            ),
            config_options: Some(serde_json::from_value(settings.options(&models,provider)).map_err(RpcError::invalid_params)?),
            skipped_mcp: mcp.iter().filter(|s| !mcp::supported(provider, s)).map(|s| s.setting.name.clone()).collect(),
            context_lost: false,
        };
        Ok((
            Arc::new(Self {
                provider,
                program,
                cwd,
                folders,
                events,
                settings: Mutex::new(settings),
                models: Mutex::new(models),
                resume: Mutex::new(resume),
                mcp,
                idle: Mutex::default(),
                cancel: Mutex::default(),
                executor,
            }),
            opened,
            receiver,
        ))
    }
    pub async fn refresh_models(&self) {
        let args = match self.provider {
            Provider::Antigravity => vec!["models".into()],
            Provider::Claude => {
                self.provider.args(None, &Settings { model: "default".into(), effort: "default".into(), mode: "default".into() }, &self.folders)
            }
        };
        let command = AgentCommand { program: self.program.clone(), args, env: vec![] };
        let Ok((_child, mut io)) = AgentProcess::spawn(&command, &self.cwd) else { return };
        if self.provider == Provider::Claude {
            let request = json!({"type":"control_request","request_id":"catalog","request":{"subtype":"initialize"}});
            if io.outgoing.unbounded_send(request.to_string()).is_err() {
                return;
            }
        }
        drop(io.outgoing);
        let mut models = vec![];
        let timeout = self.executor.timer(std::time::Duration::from_secs(12));
        let read = async {
            while let Some(line) = io.incoming.next().await {
                if self.provider == Provider::Claude {
                    let Ok(event) = serde_json::from_str::<Value>(&line) else { continue };
                    if event["response"]["request_id"] != "catalog" {
                        continue;
                    }
                    let catalog = &event["response"]["response"];
                    models = claude_models(catalog);
                    if let Some(commands) = catalog["commands"].as_array() {
                        let commands=commands.iter().filter_map(|cmd|{
                            Some(json!({"name":cmd["name"].as_str()?,"description":cmd["description"].as_str().unwrap_or(""),"input":{"hint":cmd["argumentHint"].as_str().unwrap_or("")}}))
                        }).collect::<Vec<_>>();
                        update(&self.events, json!({"sessionUpdate":"available_commands_update","availableCommands":commands}));
                    }
                    break;
                } else if let Some(row) = model_row(&line) {
                    models.push(row);
                }
            }
        };
        futures::future::select(Box::pin(read), Box::pin(timeout)).await;
        if !models.is_empty() {
            let settings = self.settings.lock().unwrap();
            let options = settings.options(&models, self.provider);
            *self.models.lock().unwrap() = models;
            update(&self.events, json!({"sessionUpdate":"config_option_update","configOptions":options}));
        }
    }
    pub fn images(&self) -> bool {
        self.provider == Provider::Claude
    }
    pub fn set_mode(&self, mode: &str) -> Result<(), RpcError> {
        self.settings.lock().unwrap().mode = match mode {
            "default" | "plan" | "auto" => mode.to_owned(),
            "acceptEdits" => if self.provider == Provider::Claude { "acceptEdits" } else { "accept-edits" }.to_owned(),
            _ => return Err(RpcError::invalid_params("Unknown mode")),
        };
        Ok(())
    }
    pub fn set_config(&self, key: &str, value: &str) -> Result<schema::SetSessionConfigOptionResponse, RpcError> {
        let mut settings = self.settings.lock().unwrap();
        match key {
            "model" if valid_model(value) => settings.model = value.into(),
            "effort"
                if matches!(value, "default" | "low" | "medium" | "high" | "xhigh" | "max") || (self.provider == Provider::Antigravity && value == "none") =>
            {
                settings.effort = value.into()
            }
            _ => return Err(RpcError::invalid_params("Unsupported CLI option")),
        }
        serde_json::from_value(json!({"configOptions":settings.options(&self.models.lock().unwrap(),self.provider)})).map_err(RpcError::invalid_params)
    }
    pub fn cancel(&self) {
        if let Some(tx) = self.cancel.lock().unwrap().take() {
            let _ = tx.send(());
        }
    }
    pub async fn prompt(self: &Arc<Self>, prompt: Vec<schema::ContentBlock>) -> Result<schema::PromptResponse, RpcError> {
        let input = self.provider.input(prompt)?;
        let (tx, rx) = oneshot::channel();
        {
            let mut pending = self.cancel.lock().unwrap();
            if pending.is_some() {
                return Err(RpcError::internal("A turn is already running"));
            }
            *pending = Some(tx);
        }
        let session = self.clone();
        let result = self.executor.spawn(async move { session.run_until_cancelled(input, rx).await }).await;
        self.cancel.lock().unwrap().take();
        result
    }
    async fn run_until_cancelled(&self, input: Value, mut cancel: oneshot::Receiver<()>) -> Result<schema::PromptResponse, RpcError> {
        futures::select_biased! {
            _ = cancel => Ok(schema::PromptResponse::new(schema::StopReason::Cancelled)),
            result = futures::FutureExt::fuse(self.run(input)) => result,
        }
    }
    async fn run(&self, input: Value) -> Result<schema::PromptResponse, RpcError> {
        let settings = self.settings.lock().unwrap().clone();
        let cached = self.idle.lock().unwrap().take();
        let mut process = match cached.filter(|p| p.settings == settings && !p.io.incoming.is_terminated()) {
            Some(p) => p,
            None => {
                let resume = self.resume.lock().unwrap().clone();
                let args = self.provider.args(resume.as_deref(), &settings, &self.folders);
                let program = if self.program.is_file() {
                    self.program.clone()
                } else {
                    self.provider.resolve().ok_or_else(|| RpcError::internal(self.provider.hint()))?
                };
                let mut command = AgentCommand { program, args, env: vec![] };
                let mcp = mcp::prepare(self.provider, &mut command, &self.mcp).map_err(|e| RpcError::internal(e.to_string()))?;
                let (child, io) = AgentProcess::spawn(&command, &self.cwd).map_err(|e| RpcError::internal(e.to_string()))?;
                Process { child, _mcp: mcp, io, settings }
            }
        };
        let mut stream = Stream::new(self.provider, &self.events);
        stream.workspace = Some((&self.cwd, &self.folders));
        process.io.outgoing.unbounded_send(input.to_string()).map_err(|_| RpcError::internal("CLI input closed"))?;
        while let Some(line) = process.io.incoming.next().await {
            let Ok(event) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            let id = match self.provider {
                Provider::Claude => event["session_id"].as_str(),
                Provider::Antigravity => event["conversation_id"].as_str().or_else(|| event["result"]["conversation_id"].as_str()),
            };
            if let Some(id) = id.filter(|id| valid_id(id)) {
                let mut resume = self.resume.lock().unwrap();
                if resume.as_deref() != Some(id) {
                    *resume = Some(id.into());
                    let _ = self.events.unbounded_send(ClientEvent::SessionId(id.into()));
                }
            }
            if self.provider == Provider::Claude && event["type"] == "control_request" {
                let mut event = event;
                let req = &event["request"];
                if let Some(edit) = edits::Edit::capture(&self.cwd, &self.folders, req["tool_name"].as_str().unwrap_or_default(), &req["input"]) {
                    event["preview"] = edit.diff();
                }
                let reply = permission(&self.events, &event).await;
                process.io.outgoing.unbounded_send(reply.to_string()).map_err(|_| RpcError::internal("CLI closed during approval"))?;
            } else if let Some(result) = stream.receive(&event)? {
                *self.idle.lock().unwrap() = Some(process);
                return Ok(result);
            }
        }
        Err(RpcError::new(
            RpcError::DISCONNECTED,
            process
                .child
                .stderr_hint()
                .unwrap_or_else(|| format!("{} exited before returning a result. Check your CLI version and sign-in.", self.provider.binary())),
        ))
    }
}

async fn permission(events: &Events, event: &Value) -> Value {
    let request = &event["request"];
    let id = &event["request_id"];
    if request["subtype"] == "elicitation" {
        let mut form = request.clone();
        if let Some(schema) = request.get("requested_schema") {
            form["requestedSchema"] = schema.clone();
        }
        if let Some(key) = request.get("elicitation_id") {
            form["elicitationId"] = key.clone();
        }
        let answer = crate::native_questions::elicit(events, form).await;
        return json!({"type":"control_response","response":{"subtype":"success","request_id":id,"response":answer}});
    }
    if request["subtype"] != "can_use_tool" {
        return json!({"type":"control_response","response":{"subtype":"error","request_id":id,"error":"Unsupported request"}});
    }
    let tool = request["tool_name"].as_str().unwrap_or("Tool");
    let input = &request["input"];
    if tool == "AskUserQuestion" {
        let reply = match crate::native_questions::ask(events, input, true).await {
            Some(answers) => {
                let mut updated = input.clone();
                updated["answers"] = answers;
                json!({"behavior":"allow","updatedInput":updated})
            }
            None => json!({"behavior":"deny","message":"Question cancelled"}),
        };
        return json!({"type":"control_response","response":{"subtype":"success","request_id":id,"response":reply}});
    }
    let detail = input["command"].as_str().or_else(|| input["file_path"].as_str()).map(str::to_owned).unwrap_or_else(|| input.to_string());
    let allow = approve(
        events,
        json!({
            "toolCallId":request["tool_use_id"].as_str().or(id.as_str()).unwrap_or("tool"),
            "title":format!("{tool}: {detail}"),"kind":kind(tool),"status":"pending","rawInput":input,
            "content":event.get("preview").into_iter().collect::<Vec<_>>()
        }),
    )
    .await;
    let answer = if allow { json!({"behavior":"allow","updatedInput":input}) } else { json!({"behavior":"deny","message":"Denied by user"}) };
    json!({"type":"control_response","response":{"subtype":"success","request_id":id,"response":answer}})
}

fn kind(name: &str) -> &'static str {
    match name {
        "Bash" | "run_command" => "execute",
        "Edit" | "Write" | "MultiEdit" | "write_to_file" | "replace_file_content" | "multi_replace_file_content" => "edit",
        "Read" | "view_file" => "read",
        "Grep" | "Glob" => "search",
        _ => "other",
    }
}

fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 128 && id.as_bytes()[0].is_ascii_alphanumeric() && id.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
}

struct Stream<'a> {
    provider: Provider,
    events: &'a Events,
    partial: bool,
    wrote: bool,
    tools: std::collections::HashSet<String>,
    workspace: Option<(&'a Path, &'a [PathBuf])>,
    pending: std::collections::HashMap<String, edits::Edit>,
    commands: std::collections::HashSet<String>,
}
impl<'a> Stream<'a> {
    fn new(provider: Provider, events: &'a Events) -> Self {
        Self {
            provider,
            events,
            partial: false,
            wrote: false,
            tools: Default::default(),
            workspace: None,
            pending: Default::default(),
            commands: Default::default(),
        }
    }
    fn text(&mut self, value: &Value, role: &str) {
        let Some(text) = value.as_str().filter(|s| !s.is_empty()) else {
            return;
        };
        self.wrote |= role == "agent_message_chunk";
        update(self.events, json!({"sessionUpdate":role,"content":{"type":"text","text":text}}));
    }
    fn tool(&mut self, id: &str, name: &str, input: &Value) {
        if self.tools.insert(id.into()) {
            let locations = edits::path(input).map(|path| vec![json!({"path":path})]).unwrap_or_default();
            if let Some((root, folders)) = self.workspace
                && let Some(edit) = edits::Edit::capture(root, folders, name, input)
            {
                self.pending.insert(id.to_owned(), edit);
            }
            if kind(name) == "execute" {
                self.commands.insert(id.into());
            }
            if name == "TodoWrite"
                && let Some(todos) = input["todos"].as_array()
            {
                let entries = todos
                    .iter()
                    .filter_map(|item| {
                        let status = match item["status"].as_str() {
                            Some("in_progress") => "in_progress",
                            Some("completed") => "completed",
                            _ => "pending",
                        };
                        Some(json!({"content":item["content"].as_str()?,"priority":"medium","status":status}))
                    })
                    .collect::<Vec<_>>();
                update(self.events, json!({"sessionUpdate":"plan","entries":entries}));
            }
            update(
                self.events,
                json!({"sessionUpdate":"tool_call","toolCallId":id,"title":name,"kind":kind(name),"rawInput":input,"locations":locations,"status":"in_progress"}),
            );
        }
    }
    fn output(&mut self, id: &str, data: &Value, failed: bool) {
        let text = match data {
            Value::String(s) => s.clone(),
            Value::Array(items) => items.iter().filter_map(|v| v["text"].as_str()).collect::<Vec<_>>().join("\n"),
            Value::Null => String::new(),
            _ => data.to_string(),
        };
        let mut content = vec![json!({"type":"content","content":{"type":"text","text":text}})];
        if let Some(edit) = self.pending.remove(id)
            && !failed
            && let Some(diff) = edit.confirmed(self.events)
        {
            content.push(diff);
        }
        let mut event =
            json!({"sessionUpdate":"tool_call_update","toolCallId":id,"rawOutput":data,"status":if failed{"failed"}else{"completed"},"content":content});
        if self.commands.remove(id) {
            event["_meta"] = json!({"terminal_output":{"data":text}});
        }
        update(self.events, event);
    }
    fn claude_message(&mut self, event: &Value, replay: bool) {
        let content = &event["message"]["content"];
        let user = event["type"] == "user";
        let role = if user { "user_message_chunk" } else { "agent_message_chunk" };
        if (replay || !user) && !self.partial {
            self.text(content, role);
        }
        for block in content.as_array().into_iter().flatten() {
            match block["type"].as_str() {
                Some("text") if (replay || !user) && !self.partial => self.text(&block["text"], role),
                Some("thinking") if !self.partial => self.text(&block["thinking"], "agent_thought_chunk"),
                Some("tool_use") => {
                    if let Some(id) = block["id"].as_str() {
                        self.tool(id, block["name"].as_str().unwrap_or("Tool"), &block["input"]);
                    }
                }
                Some("tool_result") => {
                    if let Some(id) = block["tool_use_id"].as_str() {
                        self.output(id, &block["content"], block["is_error"] == true);
                    }
                }
                _ => {}
            }
        }
        if !user {
            self.partial = false;
        }
    }
    fn receive(&mut self, event: &Value) -> Result<Option<schema::PromptResponse>, RpcError> {
        let result = match self.provider {
            Provider::Claude => match event["type"].as_str() {
                Some("system") if event["subtype"] == "init" => {
                    if let Some(commands) = event["slash_commands"].as_array() {
                        let commands =
                            commands.iter().filter_map(|cmd| Some(json!({"name":cmd.as_str()?.trim_start_matches('/'),"description":""}))).collect::<Vec<_>>();
                        update(self.events, json!({"sessionUpdate":"available_commands_update","availableCommands":commands}));
                    }
                    return Ok(None);
                }
                Some("stream_event") => {
                    let delta = &event["event"]["delta"];
                    if delta["text"].is_string() || delta["thinking"].is_string() {
                        self.partial = true;
                        self.text(&delta["text"], "agent_message_chunk");
                        self.text(&delta["thinking"], "agent_thought_chunk");
                    }
                    return Ok(None);
                }
                Some("assistant" | "user") => {
                    self.claude_message(event, false);
                    return Ok(None);
                }
                Some("result") => event,
                _ => return Ok(None),
            },
            Provider::Antigravity => match event["event"].as_str() {
                Some("step_update") => {
                    let step = &event["step_update"];
                    match step["step_type"].as_str() {
                        Some("agent_response") => self.text(&step["text_delta"], "agent_message_chunk"),
                        Some("tool") => {
                            let id = format!("agy-{}", step["step_index"]);
                            let tool = &step["tool_info"];
                            let mut input = tool.get("parameters").cloned().unwrap_or_else(|| json!({}));
                            if let Some(command) = input["CommandLine"].as_str().map(str::to_owned) {
                                input["command"] = json!(command);
                            }
                            let name = step["tool_name"].as_str().or_else(|| tool["name"].as_str()).unwrap_or("Tool");
                            self.tool(&id, name, &input);
                            if step["state"] == "DONE" || step["state"] == "ERROR" {
                                let failed = step["state"] == "ERROR" || !tool["error"].is_null();
                                let output = if failed { tool["error"].get("message").unwrap_or(&tool["error"]) } else { &tool["output"] };
                                self.output(&id, output, failed);
                            }
                        }
                        _ => {}
                    }
                    return Ok(None);
                }
                Some("result") => &event["result"],
                _ => return Ok(None),
            },
        };
        if result["is_error"] == true || result["status"] == "ERROR" || result["subtype"].as_str().is_some_and(|s| s.starts_with("error")) {
            let msg = result["error"].as_str().or_else(|| result["result"].as_str()).or_else(|| result["errors"][0].as_str()).unwrap_or("The agent failed");
            let lower = msg.to_ascii_lowercase();
            let code = if ["authentication required", "not logged in", "please log in", "please run /login", "token expired", "invalid api key", "unauthenticated"].iter().any(|phrase| lower.contains(phrase)) {
                RpcError::AUTH_REQUIRED
            } else if lower.contains("model") && (lower.contains("not found") || lower.contains("unavailable") || lower.contains("does not exist")) {
                RpcError::RESOURCE_NOT_FOUND
            } else {
                RpcError::INTERNAL
            };
            return Err(RpcError::new(code, msg));
        }
        if !self.wrote {
            self.text(if self.provider == Provider::Claude { &result["result"] } else { &result["response"] }, "agent_message_chunk");
        }
        let mut response =
            schema::PromptResponse::new(if result["status"] == "CANCELLED" { schema::StopReason::Cancelled } else { schema::StopReason::EndTurn });
        let usage = &result["usage"];
        if let (Some(input), Some(output)) = (usage["input_tokens"].as_u64(), usage["output_tokens"].as_u64()) {
            let total = usage["total_tokens"].as_u64().unwrap_or_else(|| {
                input
                    .saturating_add(output)
                    .saturating_add(usage["cache_read_input_tokens"].as_u64().unwrap_or(0))
                    .saturating_add(usage["cache_creation_input_tokens"].as_u64().unwrap_or(0))
            });
            let mut tokens = schema::Usage::new(total, input, output);
            tokens.thought_tokens = usage["thinking_tokens"].as_u64();
            tokens.cached_read_tokens = usage["cache_read_input_tokens"].as_u64().or(usage["cache_read_tokens"].as_u64());
            tokens.cached_write_tokens = usage["cache_creation_input_tokens"].as_u64();
            response.usage = Some(tokens);
        }
        Ok(Some(response))
    }
}

fn claude_dir(cwd: &Path) -> Option<PathBuf> {
    let root = std::env::var_os("CLAUDE_CONFIG_DIR").filter(|s| !s.is_empty()).map(PathBuf::from).or_else(|| dirs::home_dir().map(|p| p.join(".claude")))?;
    let slug: String = dunce::canonicalize(cwd).ok()?.to_string_lossy().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
    Some(root.join("projects").join(slug))
}

fn messages(path: &Path) -> impl Iterator<Item = Value> {
    use std::io::{BufRead, BufReader};
    std::fs::File::open(path)
        .ok()
        .into_iter()
        .flat_map(|file| BufReader::new(file).lines().map_while(Result::ok))
        .filter_map(|line| serde_json::from_str::<Value>(&line).ok())
        .filter(|event| event["isSidechain"] != true && event["isMeta"] != true && matches!(event["type"].as_str(), Some("user" | "assistant")))
}

pub(crate) fn list_claude(cwd: &Path) -> Vec<crate::outside_sessions::OutsideSession> {
    let Some(entries) = claude_dir(cwd).and_then(|dir| dir.read_dir().ok()) else {
        return vec![];
    };
    entries
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            if path.extension()? != "jsonl" || !entry.file_type().ok()?.is_file() {
                return None;
            }
            let id = path.file_stem()?.to_str().filter(|id| valid_id(id))?;
            let first =
                messages(&path).find(|msg| msg["type"] == "user" && msg["sessionId"] == id && msg["cwd"].as_str().is_some_and(|dir| Path::new(dir) == cwd))?;
            let content = &first["message"]["content"];
            let title =
                content.as_str().or_else(|| content[0]["text"].as_str()).and_then(crate::title::title_from_prompt).unwrap_or_else(|| "Claude session".into());
            let updated_at = chrono::DateTime::<chrono::Utc>::from(entry.metadata().ok()?.modified().ok()?).to_rfc3339();
            Some(crate::outside_sessions::OutsideSession { agent: "claude-code".into(), session_id: id.into(), title, updated_at, deletable: false })
        })
        .collect()
}

impl Session {
    pub fn replay(&self, id: &str) -> Result<(), String> {
        if self.provider != Provider::Claude || !valid_id(id) {
            return Err("No local transcript for this conversation.".into());
        }
        let path = claude_dir(&self.cwd).ok_or("Claude project folder unavailable")?.join(format!("{id}.jsonl"));
        if !path.symlink_metadata().is_ok_and(|m| m.is_file()) {
            return Err("Claude transcript unavailable".into());
        }
        let mut stream = Stream::new(self.provider, &self.events);
        for event in messages(&path).filter(|event| event["sessionId"] == id && event["cwd"].as_str().is_some_and(|p| Path::new(p) == self.cwd)) {
            stream.claude_message(&event, true);
        }
        Ok(())
    }
}

mod edits;
mod mcp;

#[cfg(test)]
mod tests;
