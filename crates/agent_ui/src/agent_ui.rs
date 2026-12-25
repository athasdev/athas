//! An agent session in the centre (`features/ai`): the transcript, tool calls, permission
//! requests, plans and the composer, talking to the agent over ACP (`crates/ai/src/acp`).
//!
//! The transcript model and tail-following list follow the shape of Zed's `acp_thread` and
//! `agent_ui` crates (GPL-3.0); the composer adapts GPUI's input example.
//!
//! Besides sessions: agent edit review and checkpoints (`review`), inline edit (`inline_edit`),
//! the Settings > AI page (`ai_settings`), installable ACP agents (`agent_registry`), skills
//! (`skills`), agent questions (`elicitation`), what the
//! built-in agent may always do (`allowlist`) and `!` commands from the composer (`user_command`).
//!
//! # Integrating (crates/workbench, crates/settings_ui, crates/editor)
//!
//! - Start-up: call [`init`] once after `keymap` is set up (it registers `ai.keepAgentHunk`,
//!   `ai.rejectAgentHunk`, `ai.keepAllAgentChanges`, `ai.rejectAllAgentChanges`,
//!   `ai.reviewAgentChanges`, the session commands in `session_commands` and binds the review's
//!   keys). Session commands act on the focused `SessionView`; the workbench answers them when no
//!   session is in front.
//! - Centre views: for a `TabItem::Resource` whose kind is in [`RESOURCE_KINDS`], use
//!   [`open_resource_with_focus`] (as `git_diff` is used). Kinds and ids:
//!   - `agent-review`: id = session id. "Review changes" in a session, and
//!     `ai.reviewAgentChanges` there, open it through `workbench_api::open_resource`.
//!   - `skills`: id = the project root (or empty). Its `SkillsEvent::Use(skill)` should reach the
//!     active `SessionView` as `session.attach_skill(&skill, cx)` (subscribe when opening it, or
//!     open `SkillsView` directly to subscribe).
//!   - `acp-inspector`: id empty; the JSON-RPC traffic of the ACP agents that ran (`acp::traffic`).
//!   Commands to open them: "Agent: Review Changes" (`agent-review`, the active session) and
//!   "Agent: Skills" (`skills`).
//! - Settings > AI: mount [`AiSettingsView`] (see `ai_settings`).
//! - Editor: inline accept/reject lenses from `review::hunks_for_path` / `review::apply`, Cmd-K
//!   with `inline_edit::InlineEditPrompt` (see those modules).

pub mod acp;
mod add_context;
pub use add_context::DraggedTab;
pub mod acp_inspector;
pub mod agent_registry;
pub mod ai_settings;
pub mod allowlist;
pub mod assistant_markdown;
pub mod attention;
pub mod attachment_groups;
pub mod builtin;
pub mod chat_link;
mod chat_preferences;
pub mod codex;
mod compaction;
pub mod connectivity;
pub mod completion_context;
mod composer;
pub mod composer_modes;
pub mod composer_notice;
pub mod context_budget;
pub mod context_refs;
pub mod dev_servers;
pub mod diff;
mod edit_capture;
mod dock_view;
pub mod elicitation;
pub mod extension_hooks;
mod follow_ups;
pub mod handoff;
mod image_attachments;
mod image_preview;
pub mod history;
pub mod hosted_usage;
pub mod inline_edit;
pub mod intelligence;
pub mod intelligence_sync;
mod locale_format;
pub mod markdown;
pub mod mcp_install_link;
mod message_search;
pub mod model_vendor;
pub mod native_notification;
pub mod outside_sessions;
pub mod overview;
pub mod plan_block;
pub mod plan_usage;
mod mentions;
pub mod permission_preview;
pub mod persistence;
pub mod project_suggestions;
pub mod provider_key_dialog;
pub mod pull_request;
mod quote;
mod render;
mod changes_panel;
mod session_tools;
pub mod review;
mod selection;
pub mod session_commands;
pub mod shell_command;
mod session_input;
mod session_view;
mod session_connection;
#[cfg(not(target_family = "wasm"))]
mod native_cli;
#[cfg(not(target_family = "wasm"))]
mod native_questions;
pub mod memory;
mod resources;
pub mod skills;
pub mod stop_notice;
mod subagent_panel;
pub mod summary;
pub mod tab_completion;
pub mod team_context;
pub mod thread;
pub mod tool_diff;
pub mod tool_groups;
pub mod tool_summary;
pub mod tool_locations;
pub mod turn_error;
pub mod title;
pub mod user_command;
pub mod voice;

use std::path::PathBuf;

use gpui::{AnyView, App, AppContext as _, Focusable as _, Window};

pub use ai_settings::AiSettingsView;
pub use dock_view::{SessionDockView, reveal_box as reveal_session_box, side_panel_shown as session_side_panel_shown, toggle_side_panel as toggle_session_side_panel};
pub use review::ReviewView;
pub use session_view::{RemoteOutcome, SessionView, remote_prompt, remote_status, remote_stop};
use workspace::SessionStatus;

/// What the workbench knows about the session a view shows.
#[derive(Clone, Debug)]
pub struct SessionInfo {
    pub id: String,
    pub title: String,
    /// The agent's id, such as `claude-code`.
    pub agent: String,
    /// The project folder the agent works in; `None` for a chat of no project.
    pub cwd: Option<PathBuf>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum SessionViewEvent {
    /// The session got a title (the agent's, or from the first prompt).
    TitleChanged(String),
    StatusChanged(SessionStatus),
    /// The session runs on another agent now (picked, or its own was uninstalled).
    AgentChanged(String),
    /// Something happened in the session: a message arrived or was sent.
    Activity,
    TurnCompleted,
    /// Open a file the agent touched, in the session's tabs.
    OpenFile(PathBuf),
    ChooseProjects(Vec<PathBuf>),
    /// A dev server the session's commands started answers at `url`; `open` for the session's
    /// first, when its browser should open on it.
    DevServer { url: String, open: bool },
    /// The dev server at this address stopped answering.
    DevServerStopped(String),
    /// Start a session of this one's history up to and including a reply, so the conversation
    /// can go another way from there without losing this one. The transcript is the fork's own
    /// copy, already cut.
    Fork { title: String, transcript: Box<crate::thread::Transcript> },
}

#[test]
fn old_session_ids_match_picker_entries() {
    assert_eq!(canonical_agent("claude-code"), "claude-acp");
    assert_eq!(canonical_agent("gemini"), "gemini-cli");
    assert_eq!(canonical_agent("intelligence"), "athas");
    #[cfg(not(target_family = "wasm"))]
    assert_eq!(canonical_agent("codex-cli"), "codex");
}

pub fn canonical_agent(agent: &str) -> &str {
    if builtin::is_builtin(agent) { builtin::AGENT_ID }
    else if codex::is_codex(agent) { codex::AGENT_ID }
    else { acp::agents::catalog_id(agent) }
}

/// Whether a session can start `agent` on this machine: Athas Agent with a provider, another once its
/// program is installed.
pub fn agent_is_usable(agent: &str, cx: &mut App) -> bool {
    if builtin::is_builtin(agent) {
        return builtin::available_provider(cx).is_some();
    }
    if let Some(native) = extensions::catalog::NATIVE_AGENTS.iter().find(|native| native.id == canonical_agent(agent)) {
        #[cfg(not(target_family = "wasm"))]
        return agent_registry::native::resolve(native.binary).is_some();
        #[cfg(target_family = "wasm")]
        return acp::agents::find_on_path(native.binary, &acp::agents::search_path()).is_some();
    }
    let registry = agent_registry::AgentRegistry::global(cx);
    registry.read(cx).state(acp::agents::catalog_id(agent)).is_installed()
}

/// Opens Integrations on its Agents, where agents are installed and removed.
pub fn open_agent_integrations(cx: &mut App) {
    settings::update(cx, |settings| settings.extensions_active_tab = extensions::ExtensionKind::Agent.id().to_string());
    workbench_api::open_resource(cx, "extensions", "", "Integrations");
}

/// Registers the AI commands with the command palette and binds the AI views' keys. Call once at
/// start-up, after `keymap` is set up.
pub fn init(cx: &mut App) {
    keymap::register(cx, "ai.keepAgentHunk", review::KeepAgentHunk);
    keymap::register(cx, "ai.rejectAgentHunk", review::RejectAgentHunk);
    keymap::register(cx, "ai.keepAllAgentChanges", review::KeepAllAgentChanges);
    keymap::register(cx, "ai.rejectAllAgentChanges", review::RejectAllAgentChanges);
    keymap::register(cx, "ai.reviewAgentChanges", review::ReviewAgentChanges);
    session_commands::register(cx);
    ui::bind_keys_once(cx, "agent_ui", review::view::bind_keys);
    ui::bind_keys_once(cx, "agent_ui_message_search", message_search::bind_keys);
    ui::bind_keys_once(cx, "agent_ui_selection", selection::bind_keys);
    // The skills search field advertises ⌘F; nothing bound it.
    ui::bind_keys_once(cx, "agent_ui_resources", resources::bind_keys);
    keymap::register(cx, "ai.searchMessages", message_search::SearchMessages);
    dev_servers::track_typing(cx);
    tool_groups::mark_app_started();
    intelligence_sync::init(cx);
    intelligence::publish_connection_gate(cx);
    native_notification::init(cx);
}

/// The centre views this crate opens by `(kind, id)`, as `workspace::TabItem::Resource` names
/// them.
pub const RESOURCE_KINDS: &[&str] = &[review::RESOURCE_KIND, memory::RESOURCE_KIND, skills::RESOURCE_KIND, acp_inspector::RESOURCE_KIND, tool_diff::RESOURCE_KIND];

/// The view for a resource tab of one of [`RESOURCE_KINDS`], with the handle to focus.
pub fn open_resource_with_focus(kind: &str, id: &str, window: &mut Window, cx: &mut App) -> Option<(AnyView, gpui::FocusHandle)> {
    match kind {
        review::RESOURCE_KIND => {
            let view = cx.new(|cx| ReviewView::for_session(id.to_string(), cx));
            let focus = view.focus_handle(cx);
            Some((view.into(), focus))
        }
        memory::RESOURCE_KIND => {
            let project = (!id.is_empty()).then(|| PathBuf::from(id));
            let view = cx.new(|cx| memory::MemoryView::new(project, window, cx));
            let focus = view.focus_handle(cx);
            Some((view.into(), focus))
        }
        skills::RESOURCE_KIND => {
            // `"<project>\u{1f}<skill id>"` opens on that skill's editor (`workbench_api::open_skill`).
            let (project, skill) = match id.split_once(workbench_api::SKILL_ID_SEPARATOR) {
                Some((project, skill)) => (project, Some(skill.to_string())),
                None => (id, None),
            };
            let project = (!project.is_empty()).then(|| PathBuf::from(project));
            let view = cx.new(|cx| {
                let mut view = skills::SkillsView::new(project, window, cx);
                if let Some(skill) = skill.filter(|skill| !skill.is_empty()) {
                    view.edit_skill(skill, cx);
                }
                view
            });
            let focus = view.focus_handle(cx);
            Some((view.into(), focus))
        }
        acp_inspector::RESOURCE_KIND => {
            let view = cx.new(|cx| acp_inspector::AcpInspectorView::new(window, cx));
            let focus = view.focus_handle(cx);
            Some((view.into(), focus))
        }
        tool_diff::RESOURCE_KIND => {
            let view = cx.new(|cx| tool_diff::ToolDiffView::new(id, cx));
            let focus = view.focus_handle(cx);
            Some((view.into(), focus))
        }
        _ => None,
    }
}

/// The view for a resource tab of one of [`RESOURCE_KINDS`].
pub fn open_resource(kind: &str, id: &str, window: &mut Window, cx: &mut App) -> Option<AnyView> {
    open_resource_with_focus(kind, id, window, cx).map(|(view, _)| view)
}

/// `Command::new` for a process the user never sees. Athas is a GUI-subsystem app on Windows, so
/// a console-subsystem child (git, node) would open a console window of its own.
pub(crate) fn background_command(program: impl AsRef<std::ffi::OsStr>) -> std::process::Command {
    #[allow(unused_mut)]
    let mut command = std::process::Command::new(program);
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut command, 0x0800_0000);
    command
}
