#[cfg(not(target_family = "wasm"))]
use crate::acp::client::{ClientEvent, PermissionRequest};
use crate::{
    acp::{client::AgentConnection, rpc::RpcError, schema},
    session_input::PromptSupport,
};
#[cfg(not(target_family = "wasm"))]
use futures::channel::{mpsc, oneshot};
use serde_json::Value;
use std::sync::Arc;

#[cfg(not(target_family = "wasm"))]
pub(crate) type Events = mpsc::UnboundedSender<ClientEvent>;

#[cfg(not(target_family = "wasm"))]
pub(crate) fn update(events: &Events, value: Value) {
    match serde_json::from_value(value) {
        Ok(update) => {
            let _ = events.unbounded_send(ClientEvent::Update(update));
        }
        Err(e) => eprintln!("Invalid native agent event: {e}"),
    }
}

#[cfg(not(target_family = "wasm"))]
pub(crate) async fn approve(events: &Events, tool: Value) -> bool {
    let Ok(tool_call) = serde_json::from_value(tool) else {
        return false;
    };
    let (respond, answer) = oneshot::channel();
    let options = vec![
        schema::PermissionOption::new("accept", "Allow", schema::PermissionOptionKind::AllowOnce),
        schema::PermissionOption::new("decline", "Deny", schema::PermissionOptionKind::RejectOnce),
    ];
    if events.unbounded_send(ClientEvent::Permission(PermissionRequest { tool_call, options, respond })).is_err() {
        return false;
    }
    matches!(answer.await,Ok(Some(id)) if id.0.as_ref()=="accept")
}

#[derive(Clone)]
pub(crate) enum Connection {
    Acp(Arc<AgentConnection>),
    #[cfg(not(target_family = "wasm"))]
    Codex(Arc<crate::codex::Codex>),
    #[cfg(not(target_family = "wasm"))]
    Cli(Arc<crate::native_cli::Session>),
}

impl Connection {
    pub fn acp(&self) -> Option<&Arc<AgentConnection>> {
        match self {
            Self::Acp(agent) => Some(agent),
            #[cfg(not(target_family = "wasm"))]
            _ => None,
        }
    }
    pub fn supports_logout(&self) -> bool {
        self.acp().is_some_and(|agent| agent.supports_logout())
    }
    pub fn is_closed(&self) -> bool {
        match self {
            Self::Acp(agent) => agent.is_closed(),
            #[cfg(not(target_family = "wasm"))]
            Self::Codex(agent) => agent.is_closed(),
            #[cfg(not(target_family = "wasm"))]
            Self::Cli(_) => false,
        }
    }
    pub fn support(&self) -> PromptSupport {
        match self {
            Self::Acp(agent) => agent
                .agent_capabilities()
                .map(|caps| PromptSupport { images: caps.prompt_capabilities.image, embedded_context: caps.prompt_capabilities.embedded_context })
                .unwrap_or_default(),
            #[cfg(not(target_family = "wasm"))]
            Self::Codex(_) => PromptSupport { images: true, embedded_context: false },
            #[cfg(not(target_family = "wasm"))]
            Self::Cli(agent) => PromptSupport { images: agent.images(), embedded_context: false },
        }
    }
    pub async fn prompt_with_meta(&self, id: &str, prompt: Vec<schema::ContentBlock>, meta: Option<schema::Meta>) -> Result<schema::PromptResponse, RpcError> {
        match self {
            Self::Acp(agent) => agent.prompt_with_meta(id, prompt, meta).await,
            #[cfg(not(target_family = "wasm"))]
            Self::Codex(agent) => agent.prompt(prompt).await,
            #[cfg(not(target_family = "wasm"))]
            Self::Cli(agent) => agent.prompt(prompt).await,
        }
    }
    pub fn cancel(&self, id: &str) {
        match self {
            Self::Acp(agent) => agent.cancel(id),
            #[cfg(not(target_family = "wasm"))]
            Self::Codex(agent) => agent.cancel(),
            #[cfg(not(target_family = "wasm"))]
            Self::Cli(agent) => agent.cancel(),
        }
    }
    pub async fn set_mode(&self, id: &str, mode: &str) -> Result<(), RpcError> {
        match self {
            Self::Acp(agent) => agent.set_mode(id, mode).await,
            #[cfg(not(target_family = "wasm"))]
            Self::Codex(agent) => agent.set_mode(mode),
            #[cfg(not(target_family = "wasm"))]
            Self::Cli(agent) => agent.set_mode(mode),
        }
    }
    pub async fn set_config_option(&self, id: &str, key: &str, value: &str) -> Result<schema::SetSessionConfigOptionResponse, RpcError> {
        match self {
            Self::Acp(agent) => agent.set_config_option(id, key, value).await,
            #[cfg(not(target_family = "wasm"))]
            Self::Codex(agent) => agent.set_config(key, value),
            #[cfg(not(target_family = "wasm"))]
            Self::Cli(agent) => agent.set_config(key, value),
        }
    }
    pub async fn ext_request(&self, method: &str, params: Value) -> Result<Value, RpcError> {
        match self {
            Self::Acp(agent) => agent.ext_request(method, params).await,
            #[cfg(not(target_family = "wasm"))]
            Self::Codex(agent) => agent.ext_request(method, params).await,
            #[cfg(not(target_family = "wasm"))]
            Self::Cli(_) => Err(RpcError::method_not_found(method)),
        }
    }
}
