//! Athas in the browser: the workbench compiled to wasm, drawn by GPUI's web platform into a page
//! canvas, with its project on a workspace server (`athas_server`, or a cloud workspace) reached
//! over the workspace protocol (`web_protocol`).
//!
//! The backends the workbench asks for (files, editor buffers, git, diffs and blame, search,
//! terminals, language servers, agents, GitHub, Docker) are plain Rust over a [`Transport`], so they are tested natively
//! against an in-process server. The browser's transport makes blocking calls with synchronous
//! `POST /call` requests, the way the workbench's file system and git interfaces expect, and
//! listens on the workspace socket for file changes, terminal output and language servers'
//! messages ([`Events`]).

mod agents;
#[cfg(any(target_family = "wasm", test))]
mod billing;
pub mod cloud;
mod diffs;
mod events;
mod files;
mod git;
mod github;
mod lsp;
mod search;
mod services;
mod terminal;
pub mod transfers;
#[cfg(target_family = "wasm")]
mod web;

use std::path::{Path, PathBuf};

use anyhow::{Result, anyhow};
use serde_json::Value;
use web_protocol::CallError;

pub use agents::RemoteAgentHost;
pub use diffs::RemoteDiffs;
pub use events::Events;
pub use files::RemoteFs;
pub use git::{RemoteGit, discover};
pub use github::GitHubRelay;
pub use lsp::RemoteLauncher;
pub use search::grep;
pub use services::{ServiceRelay, preview_address};
pub use terminal::{RemotePty, send_input, spawn_terminal};

/// How the backends reach the workspace server.
pub trait Transport: Send + Sync {
    fn is_cloud(&self) -> bool {
        false
    }

    /// Runs one protocol method and waits for its answer.
    fn call(&self, method: &str, params: Value) -> Result<Value, CallError>;
    /// Runs a method whose answer nobody waits for, such as terminal input.
    fn notify(&self, method: &str, params: Value) {
        let _ = self.call(method, params);
    }
}

#[cfg(any(test, target_family = "wasm"))]
fn call_response(status: u16, body: &str) -> Result<Value, CallError> {
    let mut reply: Value = serde_json::from_str(body).map_err(|error| CallError::invalid(error.to_string()))?;
    if let Some(error) = reply.get_mut("error").filter(|error| !error.is_null()) {
        return Err(serde_json::from_value(error.take()).map_err(|error| CallError::invalid(error.to_string()))?);
    }
    if status != 200 || reply.get("ok").is_some_and(|ok| ok != true) {
        return Err(CallError::new("error", format!("The workspace server answered {status}.")));
    }
    // Cloud sends {value}, athas-server sends {ok, value}.
    if reply.get("value").is_none() && reply["ok"] != true {
        return Err(CallError::invalid("Missing workspace result."));
    }
    Ok(reply["value"].take())
}

/// The protocol path of `path`, which must be inside `root`.
pub(crate) fn relative(root: &Path, path: &Path) -> Result<String> {
    let relative = path.strip_prefix(root).map_err(|_| anyhow!("{} is outside the workspace", path.display()))?;
    Ok(relative.to_string_lossy().replace('\\', "/"))
}

pub(crate) fn absolute(root: &Path, relative: &str) -> PathBuf {
    if relative.is_empty() { root.to_path_buf() } else { root.join(relative) }
}

pub(crate) fn failed(error: CallError) -> anyhow::Error {
    anyhow!(error.message)
}

#[cfg(test)]
mod tests;
