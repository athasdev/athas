use std::{
    collections::{BTreeMap, HashSet},
    path::PathBuf,
};

use gpui::{AnyElement, App, ClickEvent, Context, Entity, Focusable, Hsla, Subscription, Window, div, prelude::*};
use terminal_view::{TerminalPanel, TerminalPanelEvent, TerminalStarter};
use theme::ActiveTheme;
use ui::{Button, ButtonSize, IconName, WithScrollbar as _, metrics, typography};

use crate::{
    SessionView,
    changes_panel::{SidePane, SideResource},
    context_budget::truncate_text_to_tokens,
    thread::{ToolCall, ToolContent, ToolStatus},
};

struct Shell {
    panel: Entity<TerminalPanel>,
    _events: Subscription,
    _output: Subscription,
}

#[derive(Default)]
pub(crate) struct SessionTools {
    starter: Option<TerminalStarter>,
    shells: BTreeMap<usize, Shell>,
    last_id: usize,
    pub command_watch: Option<gpui::Task<()>>,
    pub pinned: HashSet<PathBuf>,
    pub confirm: Option<(Entity<ui::AlertDialog>, Subscription)>,
}

impl SessionTools {
    pub fn terminal_ids(&self) -> Vec<usize> {
        self.shells.keys().copied().collect()
    }

    pub fn present(&self, pane: &Option<SidePane>, cx: &mut App) {
        for (&id, shell) in &self.shells {
            let shown = *pane == Some(SidePane::Terminal(id));
            shell.panel.update(cx, |panel, cx| panel.set_presentation(shown, false, cx));
        }
    }
}

impl SessionView {
    pub fn set_terminal_starter(&mut self, starter: TerminalStarter) {
        self.tools.starter = Some(starter);
    }

    pub fn visible_session_terminal(&self) -> Option<Entity<TerminalPanel>> {
        let Some(SidePane::Terminal(id)) = self.side_pane else { return None };
        self.tools.shells.get(&id).map(|shell| shell.panel.clone())
    }

    pub fn show_session_server(&mut self, url: String, window: &mut Window, cx: &mut Context<Self>) {
        let server = SideResource::Server(url);
        if !server.selected(&self.side_pane) {
            self.toggle_resource(server, window, cx);
        }
        crate::dock_view::reveal_box("servers", cx);
    }

    pub fn show_session_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !crate::render::terminal_enabled(cx) {
            return;
        }
        if let Some(panel) = self.visible_session_terminal() {
            window.focus(&panel.focus_handle(cx), cx);
        } else if let Some(&id) = self.tools.shells.keys().next_back() {
            self.toggle_terminal(id, window, cx);
        } else {
            self.new_session_terminal(None, window, cx);
        }
        crate::dock_view::reveal_box("running", cx);
    }

    pub(crate) fn new_session_terminal(&mut self, command: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        if !crate::render::terminal_enabled(cx) {
            return;
        }
        let cwd = crate::session_view::session_cwd(&self.info);
        let starter = self.tools.starter.clone();
        let panel = cx.new(|cx| TerminalPanel::buffer(Some(cwd), starter, None, command, window, cx));
        self.tools.last_id += 1;
        let id = self.tools.last_id;
        let events = cx.subscribe(&panel, move |this, _, event: &TerminalPanelEvent, cx| {
            if matches!(event, TerminalPanelEvent::Hide) {
                this.tools.shells.remove(&id);
                this.dev_servers.sources.retain(|_, source| *source != SidePane::Terminal(id));
                if this.side_pane == Some(SidePane::Terminal(id)) {
                    this.set_side_pane(None, cx);
                }
                cx.notify();
            }
        });
        let output = cx.subscribe(&panel, |this, _, _: &terminal_view::OutputChanged, cx| this.schedule_dev_server_scan(cx));
        self.tools.shells.insert(id, Shell { panel, _events: events, _output: output });
        self.toggle_terminal(id, window, cx);
        crate::dock_view::reveal_box("running", cx);
    }

    pub(crate) fn terminal_logs(&self, cx: &App) -> Vec<(usize, String)> {
        self.tools.shells.iter().filter_map(|(&id, shell)| Some((id, shell.panel.read(cx).recent_output(cx)?))).collect()
    }

    pub(crate) fn toggle_terminal(&mut self, id: usize, window: &mut Window, cx: &mut Context<Self>) {
        if !self.tools.shells.contains_key(&id) {
            return;
        }
        self.toggle_tool(SidePane::Terminal(id), cx);
        if let Some(panel) = self.visible_session_terminal() {
            window.focus(&panel.focus_handle(cx), cx);
        }
    }

    pub(crate) fn toggle_tool(&mut self, pane: SidePane, cx: &mut Context<Self>) {
        self.set_side_pane((self.side_pane.as_ref() != Some(&pane)).then_some(pane), cx);
    }

    fn ask_about_output(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        let excerpt = truncate_text_to_tokens(&text, 4096).text;
        self.composer.update(cx, |composer, cx| {
            let end = composer.text().len();
            let prefix = if end == 0 { "" } else { "\n\n" };
            composer.replace_range(end..end, &format!("{prefix}Terminal output:\n```text\n{excerpt}\n```\n"), cx);
            composer.focus(window, cx);
        });
        if self.side_wide == Some(false) {
            self.set_side_pane(None, cx);
        }
        cx.notify();
    }

    pub(crate) fn tools_header(&self, title: impl Into<gpui::SharedString>, cx: &App) -> gpui::Div {
        let colors = &cx.theme().colors;
        self.changes_header(colors)
            .child(div().flex_1().min_w_0().truncate().text_size(typography::text_sm()).text_color(colors.foreground).child(title.into()))
    }

    pub(crate) fn render_session_terminal(&self, id: usize, cx: &mut Context<Self>) -> AnyElement {
        let Some(shell) = self.tools.shells.get(&id) else { return div().into_any_element() };
        let panel = shell.panel.clone();
        let header = self
            .tools_header(format!("Terminal {id}"), cx)
            .child(
                Button::icon("ask-terminal", IconName::ChatBubbleText).size(ButtonSize::XSmall).tooltip("Ask agent about selection or last output").on_click(
                    cx.listener(move |this, _: &ClickEvent, window, cx| {
                        let Some(panel) = this.visible_session_terminal() else { return };
                        let terminal = panel.read(cx);
                        let output = terminal.selected_output(cx).filter(|s| !s.is_empty()).or_else(|| terminal.recent_output(cx));
                        if let Some(text) = output.filter(|s| !s.trim().is_empty()) {
                            this.ask_about_output(text, window, cx);
                        }
                    }),
                ),
            )
            .child(Button::icon("end-session-terminal", IconName::Trash).size(ButtonSize::XSmall).tooltip("End terminal").on_click(cx.listener(
                move |this, _: &ClickEvent, window, cx| {
                    if let Some(shell) = this.tools.shells.get(&id) {
                        shell.panel.update(cx, |panel, cx| panel.close_all(window, cx));
                    }
                },
            )))
            .child(self.changes_close_button(cx));
        div()
            .flex()
            .flex_col()
            .size_full()
            .min_h_0()
            .overflow_hidden()
            .bg(cx.theme().colors.background)
            .child(header)
            .child(div().flex().flex_1().min_h_0().min_w_0().child(panel))
            .into_any_element()
    }

    fn command_log(&self, call: &ToolCall) -> String {
        let mut chunks = Vec::new();
        if let Some(text) = &call.terminal_output {
            chunks.push(text.clone());
        }
        for item in &call.content {
            match item {
                ToolContent::Text { text } => chunks.push(text.clone()),
                ToolContent::Terminal { terminal_id } => {
                    if let Some(snapshot) = self.terminal_output(terminal_id) {
                        chunks.push(snapshot.output);
                    }
                }
                ToolContent::Diff { .. } => {}
            }
        }
        let output = clean_log(chunks);
        if output.is_empty()
            && let Some(raw) = &call.raw_output
        {
            return crate::tool_summary::raw_output_text(raw);
        }
        output
    }

    pub(crate) fn watch_command(&mut self, id: String, cx: &mut Context<Self>) {
        self.tools.command_watch = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(crate::dev_servers::SCAN_DELAY).await;
                let running = this.update(cx, |this, cx| {
                    let Some((_, call)) = this.transcript.tool_call(&id) else { return false };
                    if call.content.iter().any(|content| matches!(content, ToolContent::Terminal { .. })) {
                        this.schedule_dev_server_scan(cx);
                    }
                    cx.notify();
                    this.transcript.tool_call(&id).is_some_and(|(_, call)| call.status.is_running())
                });
                if !matches!(running, Ok(true)) {
                    break;
                }
            }
        }));
    }

    fn stoppable_terminal(&self, call: &ToolCall) -> Option<String> {
        #[cfg(not(target_family = "wasm"))]
        if let crate::session_view::AgentState::Ready(agent) = &self.agent
            && agent.host.is_some()
            && call.status.is_running()
        {
            return call.content.iter().find_map(|item| match item {
                ToolContent::Terminal { terminal_id } if self.terminal_output(terminal_id)?.exit.is_none() => Some(terminal_id.clone()),
                _ => None,
            });
        }
        let _ = call;
        None
    }

    fn stop_terminal(&self, id: &str) {
        #[cfg(not(target_family = "wasm"))]
        if let crate::session_view::AgentState::Ready(agent) = &self.agent
            && let Some(host) = &agent.host
        {
            host.stop_session_terminal(&agent.session_id, id);
        }
        let _ = id;
    }

    fn confirm_rerun(&mut self, command: String, window: &mut Window, cx: &mut Context<Self>) {
        let cwd = crate::session_view::session_cwd(&self.info);
        let view = cx.weak_entity();
        let dialog = ui::AlertDialog::confirm(
            "Run in a new terminal?",
            format!("{}\n\n{command}", cwd.display()),
            ui::ConfirmOptions { confirm_label: "Run".into(), cancel_label: "Cancel".into(), destructive: false },
            move |window, cx| {
                view.update(cx, |session, cx| session.new_session_terminal(Some(command.clone()), window, cx)).ok();
            },
            cx,
        );
        let subscription = cx.subscribe(&dialog, |this, _, _: &gpui::DismissEvent, cx| {
            this.tools.confirm = None;
            cx.notify();
        });
        window.focus(&dialog.focus_handle(cx), cx);
        self.tools.confirm = Some((dialog, subscription));
        cx.notify();
    }

    pub(crate) fn render_command_panel(&self, id: &str, cx: &mut Context<Self>) -> AnyElement {
        let colors = cx.theme().colors.clone();
        let mut header = self.tools_header("Command", cx);
        let Some((_, call)) = self.transcript.tool_call(id) else {
            return header.child("No longer available").child(self.changes_close_button(cx)).into_any_element();
        };
        let output = self.command_log(call);
        let command = call.command();
        let title = command.clone().unwrap_or_else(|| call.title.clone());
        let (status, _, color) = command_status(call.status, &colors);
        let mut meta = status.to_owned();
        if let Some(code) = call.exit_code {
            meta.push_str(&format!(" · Exit {code}"));
        }
        let elapsed = call.duration_ms.or_else(|| call.status.is_running().then_some(crate::thread::now_ms().saturating_sub(call.started_at?)));
        if let Some(duration) = crate::tool_groups::format_duration(elapsed) {
            meta.push_str(&format!(" · {duration}"));
        }
        let copy = output.clone();
        let ask = format!("$ {title}\n{output}");
        header = header
            .child(
                Button::icon("ask-command", IconName::ChatBubbleText)
                    .size(ButtonSize::XSmall)
                    .tooltip("Ask agent about command")
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| this.ask_about_output(ask.clone(), window, cx))),
            )
            .child(
                Button::icon("copy-session-log", IconName::Copy)
                    .size(ButtonSize::XSmall)
                    .tooltip("Copy output")
                    .disabled(copy.is_empty())
                    .on_click(move |_, _, cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string(copy.clone()))),
            );
        if self.user_commands.contains_key(id) {
            let id = id.to_owned();
            header = header.child(
                Button::icon("stop-session-command", IconName::Stop)
                    .size(ButtonSize::XSmall)
                    .tooltip("Stop command")
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.stop_user_command(&id, cx))),
            );
        } else if let Some(terminal) = self.stoppable_terminal(call) {
            header = header.child(
                Button::icon("stop-agent-command", IconName::Stop)
                    .size(ButtonSize::XSmall)
                    .tooltip("Stop command")
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, _| this.stop_terminal(&terminal))),
            );
        } else if call.status.is_running() && self.is_running() {
            header = header.child(
                Button::new("stop-agent-turn", "Stop turn")
                    .size(ButtonSize::XSmall)
                    .tooltip("Stop the current agent turn")
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.stop(cx))),
            );
        } else if !call.status.is_running()
            && crate::render::terminal_enabled(cx)
            && let Some(command) = command
        {
            header = header.child(
                Button::icon("rerun-session-command", IconName::Play)
                    .size(ButtonSize::XSmall)
                    .tooltip("Run again in terminal")
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| this.confirm_rerun(command.clone(), window, cx))),
            );
        }
        let scroll = &self.changes_scroll;
        if call.status.is_running() && scroll.offset().y + scroll.max_offset().y <= metrics::space_sm() {
            scroll.scroll_to_bottom();
        }
        let text = if output.is_empty() { if call.status.is_running() { "Waiting for output…".into() } else { "No output recorded".into() } } else { output };
        let body = div()
            .flex()
            .flex_col()
            .gap(metrics::space_lg())
            .p(metrics::space_xl())
            .min_w_0()
            .child(div().text_color(color).text_size(typography::text_caption()).child(meta))
            .child(div().font_family(typography::MONO_FONT).text_color(colors.foreground).child(format!("$ {title}")))
            .child(div().font_family(typography::MONO_FONT).text_color(colors.muted_foreground).child(text));
        self.tool_body(header, body, cx)
    }

    pub(crate) fn tool_body(&self, header: gpui::Div, body: gpui::Div, cx: &mut Context<Self>) -> AnyElement {
        div()
            .flex()
            .flex_col()
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .bg(cx.theme().colors.background)
            .text_size(typography::text_sm())
            .child(header.child(self.changes_close_button(cx)))
            .child(div().id("session-tool-body").flex_1().min_h_0().min_w_0().overflow_y_scroll().child(body).scrollbar_with(&self.changes_scroll))
            .into_any_element()
    }
}

pub(crate) fn command_status(status: ToolStatus, colors: &theme::ThemeColors) -> (&'static str, IconName, Hsla) {
    match status {
        ToolStatus::Pending => ("Queued", IconName::Clock, colors.subtle_foreground),
        ToolStatus::WaitingForPermission => ("Waiting for approval", IconName::Clock, colors.warning),
        ToolStatus::InProgress => ("Running", IconName::TerminalWindow, colors.primary),
        ToolStatus::Completed => ("Completed", IconName::CheckCircle, colors.success),
        ToolStatus::Failed => ("Failed", IconName::WarningCircle, colors.destructive),
        ToolStatus::Canceled => ("Cancelled", IconName::Stop, colors.subtle_foreground),
    }
}

fn clean_log(chunks: Vec<String>) -> String {
    let mut output = String::new();
    for chunk in chunks {
        let text = crate::acp::host::plain_terminal_text(&chunk);
        let text = text.trim_end();
        if text.is_empty() || output == text {
            continue;
        }
        if !output.is_empty() {
            output.push('\n');
        }
        output.push_str(text);
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn streamed_and_final_output_only_appear_once() {
        let output = clean_log(vec!["\x1b[32mready\x1b[0m\n".into(), "ready".into(), "done\n".into()]);
        assert_eq!(output, "ready\ndone");
        assert!(clean_log(vec![String::new()]).is_empty());
    }

    #[cfg(not(target_family = "wasm"))]
    #[gpui::test]
    fn session_finds_two_servers_and_drops_only_the_stopped_one(cx: &mut gpui::TestAppContext) {
        use crate::{
            agent_registry::AgentRegistry,
            changes_panel::SideResource,
            thread::{Entry, ToolKind},
        };
        use std::net::TcpListener;

        let first = TcpListener::bind("127.0.0.1:0").unwrap();
        let second = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/", first.local_addr().unwrap());
        let other = format!("http://{}/preview", second.local_addr().unwrap());
        cx.executor().allow_parking();
        cx.update(|cx| {
            theme::init(cx, None, theme::Appearance::Dark, false);
            ui::init(cx);
            settings::init(cx, settings::Settings::default(), None);
            extensions::init_with(cx, None, None);
            let registry = cx.new(|cx| AgentRegistry::new(None, false, cx));
            AgentRegistry::set_global(registry, cx);
        });
        let (_, cx) = cx.add_window_view(|_, _| gpui::EmptyView);
        let session = cx.update(|window, cx| {
            let info = crate::SessionInfo { id: "test-session-servers".into(), title: "Test".into(), agent: "athas".into(), cwd: None };
            let session = cx.new(|cx| SessionView::new(info, window, cx));
            session.update(cx, |this, cx| {
                this.transcript.browser_auto_opened = true;
                this.transcript.entries.push(Entry::ToolCall(ToolCall {
                    id: "server".into(),
                    kind: ToolKind::Execute,
                    status: ToolStatus::InProgress,
                    terminal_output: Some(format!("Local: {url} and {other}")),
                    ..Default::default()
                }));
                this.schedule_dev_server_scan(cx);
            });
            session
        });
        cx.run_until_parked();
        cx.executor().advance_clock(crate::dev_servers::SCAN_DELAY);
        cx.run_until_parked();
        cx.update(|window, cx| {
            session.update(cx, |this, cx| {
                assert_eq!(this.dev_servers.live.len(), 2);
                assert!(this.dev_servers.sources.get(&other) == Some(&SidePane::Command("server".into())));
                this.show_session_server(other.clone(), window, cx);
                assert!(SideResource::Server(other.clone()).selected(&this.side_pane));
                this.toggle_tool(SidePane::Command("server".into()), cx);
                assert!(matches!(this.side_pane, Some(SidePane::Command(_))));
                this.toggle_tool(SidePane::Context, cx);
                assert!(this.side_pane == Some(SidePane::Context));
            })
        });
        drop(first);
        cx.executor().advance_clock(crate::dev_servers::LIVENESS_INTERVAL);
        cx.run_until_parked();
        session.read_with(cx, |this, _| assert_eq!(this.dev_servers.live, [other]));
    }
}
