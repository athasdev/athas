//! How a session looks: the start screen, the transcript (messages, thoughts, tool calls,
//! notices), the plan, the agent's questions and the composer with its pickers.
//!
//! Drawn after Athas's `features/ai/components/{chat,messages,input}` and `src/ui/{bubble,marker}`.

use ui::CardFill as _;
use std::{path::PathBuf, rc::Rc};

use ui::scale::px;
use ui::OpenOutbound;
use gpui::{
    AnyElement, App, ClickEvent, Context, ExternalPaths, FontStyle, FontWeight, HighlightStyle, Hsla, InteractiveText, IntoElement,
    MouseButton, SharedString, StrikethroughStyle, StyledText, UnderlineStyle, Window, div, list, prelude::*,
};
use theme::ActiveTheme;
use ui::WithScrollbar as _;
use ui::{Button, ButtonSize, ButtonTone, ButtonVariant, Icon, IconName, IconSize, MenuEntry, MenuItem, OpenMenu, TooltipExt as _, metrics, typography};

use crate::{
    acp::schema,
    builtin,
    diff::{self, LineKind},
    mentions::{self, Attachment, FileGroup, Trigger},
    selection::{Selecting, SpanPath},
    session_input::{ComposerAction, CompletionItem},
    markdown::{Block, Inline},
    session_view::{AgentState, SessionView},
    thread::{Entry, NoticeKind, PlanStatus, ToolCall, ToolContent, ToolKind, ToolStatus},
};

/// The transcript's column, as wide as Athas's `chatContentWidth`.
pub(crate) const CONTENT_WIDTH: f32 = 760.;
/// The side padding every page of the session (chat, overview, issues) keeps around its column.
pub(crate) const CONTENT_PADDING: f32 = 24.;
const OUTPUT_LINE_LIMIT: usize = 200;
/// How tall an open tool step grows before its body scrolls.
const TOOL_BODY_MAX_HEIGHT: f32 = 320.;
/// How tall an open group of steps grows before it scrolls: about seven and a half rows, so the
/// cut row shows there is more.
const TOOL_GROUP_MAX_HEIGHT: f32 = 225.;
/// Rows a diff shows inside the transcript before the user asks for the rest (`DIFF_PREVIEW_ROWS`).
const DIFF_PREVIEW_ROWS: usize = 16;
/// A diff row's height; the diff box sets it as its line height.
pub(crate) const DIFF_ROW_HEIGHT: f32 = 19.;
/// A prompt shows this many lines until the user asks for the rest.
const PROMPT_LINES: usize = 8;

impl Render for SessionView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if window.is_window_active() {
            self.seen_at = Some(web_time::Instant::now());
        }
        self.schedule_elapsed_tick(cx);
        self.schedule_waiting_tick(cx);
        self.sync_composer_block(cx);
        if builtin::is_builtin(&self.info.agent) {
            self.load_rules_budget(cx);
        }
        let colors = cx.theme().colors.clone();
        self.activity_runs.take();
        let empty = self.transcript.entries.is_empty();
        let body = if empty && let Some(error) = &self.history_error {
            div()
                .id("history-error")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .items_center()
                .gap(metrics::space_md())
                .py(metrics::space_xl())
                .child(div().flex_1())
                .child(
                    ui::EmptyState::new("Couldn’t load conversation")
                        .icon(IconName::WarningCircle)
                        .message(error.clone())
                        .action(Button::new("retry-history", "Retry").on_click(cx.listener(|this, _, _, cx| this.retry_history(cx)))),
                )
                .when(self.auth_choices.is_some(), |body| body.children(self.render_composer_notice(cx)))
                .child(div().flex_1())
                .scrollbar_on(ui::FadePlane::Content, window, cx)
                .into_any_element()
        } else if empty && self.replaying {
            div()
                .id("agent-loading")
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(metrics::space_lg())
                .px(metrics::space_2xl())
                .child(busy_spinner("agent-loading", colors.subtle_foreground))
                .child(
                    div()
                        .text_size(typography::text_sm())
                        .text_color(colors.muted_foreground)
                        .child(format!("Loading this conversation from {}…", self.agent_name())),
                )
                .into_any_element()
        } else if empty {
            div()
                .id("agent-start")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .items_center()
                .px(metrics::space_2xl())
                .py(metrics::space_xl())
                .child(div().flex_1())
                .child(
                    div()
                        .w_full()
                        .max_w(px(680.))
                        .flex_none()
                        .flex()
                        .flex_col()
                        .gap(metrics::space_xl())
                        .child(
                            div()
                                .w_full()
                                .flex()
                                .flex_col()
                                .items_center()
                                .gap(metrics::space_md())
                                .child(
                                    div()
                                        .text_size(typography::text_base() * 1.8)
                                        .font_weight(typography::MEDIUM)
                                        .text_color(colors.foreground.opacity(0.8))
                                        .child("Welcome back"),
                                )
                                .child(
                                    div()
                                        .max_w_full()
                                        .flex()
                                        .items_center()
                                        .pl(metrics::space_md())
                                        .gap(metrics::space_sm())
                                        .child(div().flex_none().text_size(typography::text_sm()).text_color(colors.muted_foreground).child("Choose folders"))
                                        .child(self.project_picker(cx)),
                                ),
                        )
                        .children(arriving("agent-state", self.render_agent_state(cx)))
                        .child(self.render_composer(window, cx)),
                )
                .child(div().flex_1())
                .scrollbar_on(ui::FadePlane::Content, window, cx)
                .into_any_element()
        } else {
            self.anchor_room = self.last_drawn_entry().and_then(|last| self.anchor_min_height(last));
            div()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .children(arriving("message-search", self.render_message_search(cx)))
                // Only the fades here: the bar itself hangs on the session's right edge (see
                // `with_side_column`), away from the column and the composer.
                .child(
                    ui::faded_list_scroll(
                        list(self.list.clone(), cx.processor(|this, index: usize, window, cx| this.render_entry(index, window, cx)))
                            .flex_1()
                            .size_full(),
                        &self.list,
                        ui::plane_color(ui::Plane::Content, cx),
                        cx,
                    )
                    .flex_1()
                    .min_h_0()
                    .children(self.jump_to_latest_button(cx)),
                )
                .child(
                    div()
                        .flex_none()
                        .w_full()
                        .flex()
                        .justify_center()
                        .px(px(CONTENT_PADDING))
                        .pb(metrics::space_lg())
                        .child(
                            div()
                                .w_full()
                                .max_w(px(CONTENT_WIDTH))
                                .flex()
                                .flex_col()
                                .gap(metrics::space())
                                // Each of these is put up and taken away between turns, so each
                                // arrives rather than appearing between two frames.
                                .children(arriving("agent-state", self.render_agent_state(cx)))
                                .children(arriving("plan-box", self.render_plan(window, cx)))
                                .children(arriving("review-bar", self.render_review_bar(cx)))
                                .children(arriving("permission", self.render_permission(window, cx)))
                                .children(arriving("elicitation", self.render_elicitation(window, cx)))
                                .child(self.render_composer(window, cx)),
                        ),
                )
                .into_any_element()
        };
        let body = if empty { body } else { self.with_side_column(body, window, cx) };
        div()
            .id("agent-session")
            .group("agent-session")
            .key_context("AgentSession")
            // The whole chat takes a drop, not only the composer: a file dropped on the
            // transcript is as clearly meant for the next prompt as one dropped on the box.
            .drag_over::<crate::DraggedTab>(|style, _, _, _| style)
            .drag_over::<ui::DraggedSelection>(|style, _, _, _| style)
            .on_drop(cx.listener(|this, drag: &ui::DraggedSelection, window, cx| {
                this.add_selection(drag.path.clone(), drag.first, drag.last, drag.text().to_owned(), window, cx);
            }))
            .drag_over::<ExternalPaths>(|style, _, _, _| style)
            .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| this.attach_paths(paths.paths().to_vec(), cx)))
            .drag_over::<ui::DraggedResource>(|style, _, _, _| style)
            .on_drop(cx.listener(|this, resource: &ui::DraggedResource, _, cx| this.attach_dragged_resource(resource, cx)))
            .drag_over::<file_tree::DraggedEntry>(|style, _, _, _| style)
            .on_drop(cx.listener(|this, entry: &file_tree::DraggedEntry, _, cx| this.attach_dragged_entry(entry, cx)))
            // A press anywhere puts the transcript's selection away, unless it is about to
            // extend it; the run of text pressed then starts a new one as the press bubbles.
            // The capture phase runs before the quote card's own buttons and occlusion does not
            // stop it, so a press on the card would otherwise close it before Quote was heard.
            .capture_any_mouse_down(cx.listener(|this, event: &gpui::MouseDownEvent, window, cx| {
                if event.button == MouseButton::Left && !ui::occlusion::over_overlay(event.position, window, cx) {
                    this.clear_text_selection(event.modifiers.shift, cx);
                    this.close_quote_card(cx);
                }
            }))
            // Letting go of a selection raises the quote card where the pointer was. Letting go
            // over the card is a press on it, not the end of a drag through the text.
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, event: &gpui::MouseUpEvent, window, cx| {
                    if ui::occlusion::over_overlay(event.position, window, cx) {
                        return;
                    }
                    this.finish_text_selection(event.position, window, cx);
                }),
            )
            .on_action(cx.listener(SessionView::copy_text_selection))
            .on_action(cx.listener(|this, _: &crate::review::KeepAllAgentChanges, _, cx| this.review_all(true, cx)))
            .on_action(cx.listener(|this, _: &crate::review::RejectAllAgentChanges, _, cx| this.review_all(false, cx)))
            .on_action(cx.listener(|this, _: &crate::review::ReviewAgentChanges, _, cx| this.open_review(cx)))
            .on_action(cx.listener(|this, _: &crate::session_commands::OpenChatTranscript, _, cx| this.open_chat_transcript(cx)))
            .on_action(cx.listener(|this, _: &crate::session_commands::CycleAgentMode, _, cx| this.cycle_mode(cx)))
            .on_action(cx.listener(|this, _: &crate::session_commands::LogOutOfAgent, _, cx| this.log_out_of_agent(cx)))
            .on_action(cx.listener(|this, _: &crate::session_commands::RestartAgent, _, cx| this.restart_agent(cx)))
            .on_action(cx.listener(|this, _: &crate::session_commands::OpenAgentCliInTerminal, _, cx| this.open_agent_cli(cx)))
            .on_action(cx.listener(|this, _: &crate::message_search::SearchMessages, window, cx| this.toggle_message_search(window, cx)))
            .size_full()
            .min_h_0()
            .flex()
            .flex_col()
            .card_fill(cx)
            .font_family(typography::ui_font())
            .text_size(typography::text_base())
            .text_color(colors.foreground)
            .child(body)
            .child(self.render_session_drop_hint(cx))
            .children(self.render_effort_popover(cx))
            .children(self.render_quote_card(window, cx))
            .children(self.render_image_preview(cx))
            .children(self.open_menu.as_ref().map(|menu| menu.render()))
            .children(self.render_sandbox_confirm(cx))
            .children(self.tools.confirm.as_ref().map(|(dialog, _)| {
                gpui::deferred(div().id("rerun-confirm-layer").absolute().inset_0().bg(colors.scrim).flex().items_center().justify_center().occlude().child(dialog.clone()))
            }))
    }
}

impl SessionView {
    /// The question asked before this session's workspace is copied anywhere but this computer.
    #[cfg(not(target_family = "wasm"))]
    fn render_sandbox_confirm(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let colors = colors(cx);
        self.sandbox_confirm.as_ref().map(|(dialog, _)| {
            gpui::deferred(
                div().id("sandbox-confirm-layer").absolute().inset_0().bg(colors.scrim).flex().items_center().justify_center().occlude().child(dialog.clone()),
            )
            .into_any_element()
        })
    }

    #[cfg(target_family = "wasm")]
    fn render_sandbox_confirm(&self, _cx: &Context<Self>) -> Option<AnyElement> {
        None
    }

    /// The sheet that says the chat takes what is being dragged, over the whole view. It never
    /// takes the mouse itself: the composer's own drop target stays in front of it.
    fn render_session_drop_hint(&self, cx: &Context<Self>) -> impl IntoElement {
        let colors = colors(cx);
        div()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(colors.background.opacity(0.8))
            .invisible()
            .drag_over::<ExternalPaths>(|style, _, _, _| style)
            .drag_over::<crate::DraggedTab>(|style, drag, _, _| if drag.attachable() { style.visible() } else { style })
            .group_drag_over::<ui::DraggedSelection>("agent-session", |style| style.visible())
            .group_drag_over::<ExternalPaths>("agent-session", |style| style.visible())
            .group_drag_over::<ui::DraggedResource>("agent-session", |style| style.visible())
            .group_drag_over::<file_tree::DraggedEntry>("agent-session", |style| style.visible())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(metrics::space_md())
                    .px(metrics::space_xl())
                    .py(metrics::space_lg())
                    .rounded(metrics::radius_xl())
                    .border_1()
                    .border_color(colors.primary)
                    .bg(colors.primary_soft)
                    .text_size(typography::text_sm())
                    .font_weight(typography::MEDIUM)
                    .text_color(colors.primary)
                    .child(Icon::new(IconName::FilePlus).size(IconSize::Small).color(colors.primary))
                    .child("Drop to add as context"),
            )
    }
}

impl SessionView {
    fn project_picker(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let folders = self.selected_folders();
        let label = match folders.first() {
            None => "Select…".into(),
            Some(path) => {
                let name = path.file_name().unwrap_or(path.as_os_str()).to_string_lossy();
                if folders.len() == 1 { name.into_owned() } else { format!("{name} +{}", folders.len() - 1) }
            }
        };
        picker_button("session-project", label, Some(IconName::Folder), false)
            .tooltip(if folders.is_empty() { "Choose folders".into() } else { folders.iter().map(|p| p.display().to_string()).collect::<Vec<_>>().join("\n") })
            .on_click(cx.listener(|this, event, window, cx| this.show_project_menu(event, window, cx)))
    }

    fn show_project_menu(&mut self, event: &ClickEvent, window: &mut Window, cx: &mut Context<Self>) {
        let view = cx.weak_entity();
        let mut entries = Vec::new();
        let selected = self.selected_folders();
        let mut options = selected.clone();
        for path in workbench_api::projects(cx).open.into_iter().map(PathBuf::from) {
            if !options.contains(&path) {
                options.push(path);
            }
        }
        for path in options {
            let checked = selected.contains(&path);
            let mut next = selected.clone();
            if checked {
                next.retain(|p| p != &path);
            } else {
                next.push(path.clone());
            }
            let view = view.clone();
            let label = path.file_name().unwrap_or(path.as_os_str()).to_string_lossy().into_owned();
            entries.push(MenuItem::new(label)
                .icon(IconName::Folder)
                .checked(checked)
                .disabled(next.is_empty())
                .tooltip(path.display().to_string())
                .on_select(move |_, cx| {
                    view.update(cx, |_, cx| cx.emit(crate::SessionViewEvent::ChooseProjects(next.clone()))).ok();
                }).into());
        }
        if !entries.is_empty() {
            entries.push(MenuEntry::Separator);
        }
        for (label, add) in [("Add folders…", true), ("Choose folders…", false)] {
            if add && selected.is_empty() {
                continue;
            }
            let view = view.clone();
            entries.push(MenuItem::new(label).icon(if add { IconName::Plus } else { IconName::FolderOpen }).on_select(move |_, cx| {
                let paths = cx.prompt_for_paths(gpui::PathPromptOptions {
                    files: false, directories: true, multiple: true, prompt: Some(if add { "Add" } else { "Choose" }.into()),
                });
                let view = view.clone();
                cx.spawn(async move |cx| {
                    if let Ok(Ok(Some(paths))) = paths.await && !paths.is_empty() {
                        view.update(cx, |session, cx| {
                            let mut next = if add { session.selected_folders() } else { Vec::new() };
                            for path in paths {
                                if !next.contains(&path) {
                                    next.push(path);
                                }
                            }
                            cx.emit(crate::SessionViewEvent::ChooseProjects(next));
                        }).ok();
                    }
                }).detach();
            }).into());
        }
        self.show_menu("session-projects", entries, event, window, cx);
    }

    fn jump_to_latest_button(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let remaining = self.list.max_offset_for_scrollbar().y + self.list.scroll_px_offset_for_scrollbar().y;
        if self.list.is_following_tail() || remaining <= metrics::space_xs() {
            return None;
        }
        Some(
            div()
                .absolute()
                .bottom(metrics::space_md())
                .w_full()
                .flex()
                .justify_center()
                .child(
                    div().occlude().child(
                        Button::icon("conversation-end", IconName::ArrowDown)
                            .variant(ButtonVariant::Outline)
                            .size(ButtonSize::Large)
                            .tooltip("Jump to latest message")
                            .on_click(cx.listener(|this, _, _, cx| this.jump_to_latest(cx))),
                    ),
                )
                .into_any_element(),
        )
    }

    fn render_entry(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {

        // A step of a group is drawn by the group's first entry, which also notes its text.
        let run = self.activity_run_at(index);
        if run.as_ref().is_some_and(|run| run.start != index) {
            return div().into_any_element();
        }
        // The runs of text this entry draws are noted as they are drawn, for the selection.
        let Some(entry) = self.transcript.entries.get(index) else { return div().into_any_element() };
        self.forget_drawn_runs(index);
        if let Some(run) = run.clone() {
            for step in run {
                self.forget_drawn_runs(step);
            }
        }
        let first = index == 0;
        // The last entry that draws anything: a group at the end is drawn by its first entry.
        let last = self.last_drawn_entry() == Some(index);
        // Measured in `render`, before the list lays out: reading the list's state from inside
        // its own item callback panics (the list holds its state mutably while it lays out).
        let pinned_room = if last { self.anchor_room } else { None };
        // A user message starts a turn: more room above it. A reply the agent writes as several
        // messages, with nothing between them, reads as one: no gap, no second block.
        let joined = matches!(entry, Entry::Agent(_)) && matches!(self.transcript.entries.get(index.wrapping_sub(1)), Some(Entry::Agent(_)));
        let top = match entry {
            Entry::User(_) if !first => px(20.),
            _ if first => px(16.),
            _ if joined => px(0.),
            _ => px(6.),
        };
        let content = match entry {
            Entry::User(message) => self.render_user_message(index, message, cx),
            Entry::Agent(message) => self.render_agent_message(index, &message.text, window, cx),
            // A step that starts a subagent is drawn on its own, not behind a run's summary:
            // "Worked for 2s" is how another agent starting went unnoticed.
            Entry::ToolCall(call) if run.is_none() => self.render_tool_call(index, call, false, window, cx),
            Entry::Thought(_) | Entry::ToolCall(_) => {
                match run {
                    // A group: its summary, and while open all its steps in one box that shows
                    // about eight rows and scrolls the rest. It follows the newest step while the
                    // agent works.
                    Some(run) => {
                        let open = self.group_open(&run);
                        let header = self.render_group_header(run.clone(), open, cx);
                        let fold = ("tool-group-fold", index);
                        let amount = ui::disclosure_frame(fold, open, window, cx);
                        let steps: Vec<AnyElement> = (amount > 0.).then_some(run)
                            .into_iter()
                            .flatten()
                            .filter_map(|step| match self.transcript.entries.get(step) {
                                Some(Entry::ToolCall(call)) => Some(self.render_tool_call(step, call, false, window, cx)),
                                Some(Entry::Thought(thought)) => Some(self.render_thought(step, &thought.text, window, cx)),
                                _ => None,
                            })
                            .collect();
                        let body = (!steps.is_empty()).then(|| {
                            let (handle, seen) = window
                                .use_keyed_state(("tool-group-scroll", index), cx, |_, _| (gpui::ScrollHandle::new(), Rc::new(std::cell::Cell::new(0usize))))
                                .read(cx)
                                .clone();
                            if steps.len() > seen.get() {
                                if self.is_running() && seen.get() > 0 {
                                    handle.scroll_to_bottom();
                                }
                                seen.set(steps.len());
                            }
                            div()
                                .id(("tool-group-steps", index))
                                .max_h(px(TOOL_GROUP_MAX_HEIGHT))
                                .overflow_y_scroll()
                                .flex()
                                .flex_col()
                                .gap(metrics::space())
                                .min_w_0()
                                .children(steps)
                                .scrollbar_with(&handle)
                        });
                        div()
                            .flex()
                            .flex_col()
                            .gap(metrics::space())
                            .child(header)
                            .children(ui::disclosure_body(fold, amount, div().children(body), window, cx))
                            .into_any_element()
                    }
                    None => div().into_any_element(),
                }
            }
            Entry::Notice(notice) if notice.kind == NoticeKind::Error => self.render_error(index, &notice.text, window, cx),
            Entry::Notice(notice) if notice.kind == NoticeKind::Warning => self.render_stop_notice(index, &notice.text, cx),
            Entry::Notice(notice) => {
                let sel = self.selecting(cx);
                render_notice(notice.kind, &notice.text, SpanPath::entry(index).child(0), &sel, cx)
            }
        };
        div()
            .w_full()
            .flex()
            .justify_center()
            .px(px(CONTENT_PADDING))
            .pt(top)
            .when(last, |this| this.pb(metrics::space_xl()))
            .when_some(pinned_room, |this, room| this.min_h(room).items_start())
            .child({
                let (active, matched) = self.message_match_state(index);
                let colors = cx.theme().colors.clone();
                div()
                    .w_full()
                    .max_w(px(CONTENT_WIDTH))
                    .min_w_0()
                    .when(matched, |this| this.p(metrics::space()).rounded(metrics::radius_lg()).border_1().border_color(if active { colors.primary } else { colors.border }))
                    .child(content)
            })
            .into_any_element()
    }

    /// A failed turn: its headline and next step, what can be done about it, and the raw error
    /// on request (`ChatErrorBlock`).
    /// `AgentStopNotice`: why the turn ended early, as a warning with what to do next. The
    /// latest one cut short by a limit offers Continue (`getAgentStopFollowUpActions`).
    fn render_stop_notice(&self, index: usize, text: &str, cx: &mut Context<Self>) -> AnyElement {
        let notice = crate::stop_notice::StopNotice::from_text(text);
        let (title, description) = match notice {
            Some(notice) => (notice.title().to_string(), notice.description().to_string()),
            None => text.split_once('\n').map_or((text.to_string(), String::new()), |(title, rest)| (title.to_string(), rest.to_string())),
        };
        let latest = !self.is_running() && !self.transcript.entries[index + 1..].iter().any(|entry| matches!(entry, Entry::User(_) | Entry::Agent(_)));
        let alert = ui::Alert::new().tone(ui::Tone::Warning).icon(IconName::Warning).title(title).when(!description.is_empty(), |alert| alert.description(description));
        let alert = if latest && notice.is_some_and(|notice| notice.can_continue()) {
            alert.action(
                Button::new(("stop-continue", index), "Continue")
                    .leading_icon(IconName::Play)
                    .size(ButtonSize::Small)
                    .tooltip(crate::stop_notice::CONTINUE_PROMPT)
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.send(crate::stop_notice::CONTINUE_PROMPT.to_string(), cx))),
            )
        } else {
            alert
        };
        alert.into_any_element()
    }

    fn render_error(&self, index: usize, text: &str, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        use crate::turn_error::Action;
        let is_acp = !builtin::is_builtin(&self.info.agent);
        let hosted = !is_acp
            && cx.try_global::<settings::SettingsStore>().is_some_and(|_| builtin::session_provider(crate::intelligence::task_provider(settings::get(cx), "agent"), &self.transcript).provider_id == "athas");
        let offline = self.offline_errors.contains(&(index, text.to_string()));
        let failure = crate::turn_error::describe_for(text, is_acp, offline, hosted);
        let auth_choice = (self.auth_choice_entry() == Some(index)).then(|| self.render_auth_choice_inline(cx)).flatten();
        if auth_choice.is_none() && failure.title == "Error" && failure.details.is_empty() && failure.actions.is_empty() {
            // An agent that stops on a limit says so in its reply and then fails the turn with the
            // same words; the line in red adds nothing but a second answer to read.
            if said_already(&self.transcript.entries[..index], text) {
                return div().into_any_element();
            }
            let sel = self.selecting(cx);
            return render_notice(NoticeKind::Error, text, SpanPath::entry(index).child(0), &sel, cx);
        }
        let colors = colors(cx);
        let key = format!("error-details-{index}");
        let open = self.expanded.contains(&key);
        let latest = !self.transcript.entries[index + 1..].iter().any(|entry| matches!(entry, Entry::User(_)));
        let mut buttons: Vec<AnyElement> = Vec::new();
        let can_retry = failure.actions.contains(&Action::Retry) && latest && !self.is_running();
        if failure.provider_settings {
            use crate::turn_error::Recovery;
            let (recovery, label, model_settings) = failure.recovery(hosted, can_retry);
            let signing_in = recovery == Recovery::SignIn && account::AccountStore::global(cx).is_some_and(|store| store.read(cx).state().login_url().is_some());
            buttons.push(
                Button::new(("error-recover", index), if signing_in { "Waiting for browser…" } else { label })
                    .size(ButtonSize::Small)
                    .disabled(signing_in)
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| match &recovery {
                        Recovery::StartNewChat => cx.defer(|cx| {
                            if let Some(action) = cx.try_global::<keymap::CommandRegistry>().and_then(|registry| registry.action("agent.newChat")) {
                                cx.dispatch_action(action.as_ref());
                            }
                        }),
                        Recovery::OpenBilling(url) => {
                            let urls = account::urls(cx);
                            cx.open_outbound(&crate::turn_error::resolve_billing_url(url.as_deref(), &urls.api_base, &urls.website, &urls.billing()));
                        }
                        Recovery::SignIn => {
                            if let Some(store) = account::AccountStore::global(cx) {
                                store.update(cx, |store, cx| store.sign_in(cx));
                            }
                        }
                        Recovery::ConfigureProvider => {
                            let provider = cx
                                .try_global::<settings::SettingsStore>()
                                .map(|_| builtin::session_provider(crate::intelligence::task_provider(settings::get(cx), "agent"), &this.transcript).provider_id);
                            workbench_api::open_provider_api_key(cx, provider.as_deref());
                        }
                        Recovery::ConfigureModels => workbench_api::open_settings(cx, Some("ai"), None),
                        Recovery::Retry => this.retry_turn_before(index, cx),
                    }))
                    .into_any_element(),
            );
            if signing_in {
                buttons.push(
                    Button::new(("error-reopen-sign-in", index), "Open sign-in page")
                        .variant(ButtonVariant::Ghost)
                        .size(ButtonSize::Small)
                        .on_click(|_, _, cx| {
                            if let Some(store) = account::AccountStore::global(cx) {
                                store.update(cx, |store, cx| store.reopen_sign_in(cx));
                            }
                        })
                        .into_any_element(),
                );
                buttons.push(
                    Button::new(("error-cancel-sign-in", index), "Cancel")
                        .variant(ButtonVariant::Ghost)
                        .size(ButtonSize::Small)
                        .on_click(|_, _, cx| {
                            if let Some(store) = account::AccountStore::global(cx) {
                                store.update(cx, |store, cx| store.cancel_sign_in(cx));
                            }
                        })
                        .into_any_element(),
                );
            } else if model_settings {
                buttons.push(
                    Button::new(("error-model-settings", index), "Model settings")
                        .variant(ButtonVariant::Ghost)
                        .size(ButtonSize::Small)
                        .on_click(|_, _, cx| workbench_api::open_settings(cx, Some("ai"), None))
                        .into_any_element(),
                );
            }
        }
        for action in &failure.actions {
            let button = match action {
                Action::Retry if failure.provider_settings => continue,
                Action::Retry if can_retry => Button::new(("error-retry", index), "Try again")
                    .leading_icon(IconName::ArrowClockwise)
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.retry_turn_before(index, cx))),
                Action::RestartAgent | Action::OpenAgentTerminal if auth_choice.is_some() => continue,
                Action::RestartAgent => Button::new(("error-restart", index), "Restart agent session")
                    .leading_icon(IconName::Terminal)
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.restart_agent(cx))),
                Action::OpenAgentTerminal => Button::new(("error-terminal", index), "Open agent terminal")
                    .variant(ButtonVariant::Ghost)
                    .leading_icon(IconName::Terminal)
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.open_agent_cli(cx))),
                Action::Retry => continue,
            };
            buttons.push(button.size(ButtonSize::Small).into_any_element());
        }
        if !failure.details.is_empty() {
            buttons.push(
                Button::new(("error-details", index), if open { "Hide details" } else { "Details" })
                    .variant(ButtonVariant::Ghost)
                    .size(ButtonSize::Small)
                    .leading_icon(if open { IconName::ChevronDown } else { IconName::ChevronRight })
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.toggle_expanded(key.clone(), index, cx)))
                    .into_any_element(),
            );
        }
        let details = failure.details.clone();
        let card = div()
            .flex()
            .items_start()
            .gap(metrics::space_md())
            .px(px(10.))
            .py(metrics::space_md())
            .rounded(metrics::radius_lg())
            .bg(colors.destructive_soft)
            .text_size(typography::text_sm())
            .line_height(px(19.))
            .child(div().pt(metrics::space_xs()).child(Icon::new(IconName::WarningCircle).size(IconSize::Medium).color(colors.destructive)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(metrics::space_xs())
                    .child(
                        div()
                            .flex()
                            .gap(metrics::space())
                            .child(div().font_weight(typography::MEDIUM).text_color(colors.destructive).child(failure.title.clone()))
                            .children(failure.code.clone().map(|code| div().text_color(colors.subtle_foreground).child(code))),
                    )
                    .when(failure.message != failure.title, |this| {
                        let sel = self.selecting(cx);
                        this.child(div().text_color(colors.muted_foreground).child(selectable_text(&failure.message, SpanPath::entry(index).child(0), &sel, cx)))
                    })
                    .when(!buttons.is_empty(), |this| this.child(div().mt(metrics::space()).flex().flex_wrap().items_center().gap(metrics::space()).children(buttons)))
                    .children(failure.setup_hint.filter(|_| auth_choice.is_none()).map(|hint| div().mt(metrics::space_sm()).text_color(colors.muted_foreground).child(hint)))
                    .children(auth_choice.map(|choice| div().mt(metrics::space()).child(choice)))
                    .children({
                        let amount = ui::disclosure_frame(("error-details", index), open, window, cx);
                        let body = (amount > 0.).then(|| {
                            let sel = self.selecting(cx);
                            div().mt(metrics::space()).child(code_box(&details, SpanPath::entry(index).child(1), &sel, cx))
                        });
                        ui::disclosure_body(("error-details", index), amount, div().children(body), window, cx)
                    }),
            );
        card.into_any_element()
    }

    fn render_user_message(&self, index: usize, message: &crate::thread::UserMessage, cx: &mut Context<Self>) -> AnyElement {
        let text = message.text.as_str();
        let colors = cx.theme().colors.clone();
        let chips: Vec<AnyElement> = message
            .attachments
            .iter()
            .enumerate()
            .map(|(position, path)| {
                let label = path.to_string_lossy();
                // A session and a skill are not files; everything else is one the chip opens.
                let (icon, label, file) = match label.strip_prefix('@') {
                    Some(session) => (IconName::ChatBubbleText, session.to_string(), false),
                    None if label.starts_with('/') && !label[1..].contains('/') => (IconName::BookOpen, label.into_owned(), false),
                    None if mentions::image_media_type(path).is_some() && !path.is_absolute() => (IconName::Image, label.into_owned(), true),
                    None => (IconName::File, path.file_name().map_or_else(|| label.to_string(), |name| name.to_string_lossy().into_owned()), true),
                };
                let chip = attachment_chip(icon, label.clone(), cx);
                if !file {
                    return chip.into_any_element();
                }
                let path = path.clone();
                chip.id(SharedString::from(format!("prompt-attachment-{index}-{position}")))
                    .cursor_pointer()
                    .tooltip(ui::Tooltip::text(format!("Open {label}")))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.open_location(path.clone(), None, cx)))
                    .into_any_element()
            })
            .collect();
        let thumbnails: Vec<AnyElement> = message
            .images
            .iter()
            .enumerate()
            .filter_map(|(position, image)| {
                let decoded = self.thumbnail(image)?;
                Some(
                    div()
                        .id(SharedString::from(format!("prompt-image-{index}-{position}")))
                        .size(px(64.))
                        .flex_none()
                        .overflow_hidden()
                        .rounded(metrics::radius_md())
                        .border_1()
                        .border_color(colors.border)
                        .child(gpui::img(decoded.clone()).size_full().object_fit(gpui::ObjectFit::Cover))
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.open_image_preview(format!("Attached image {}", position + 1), decoded.clone(), cx)
                        }))
                        .anchored_tooltip({
                            let text: SharedString = format!("Attached image {} — click to open", position + 1).into();
                            move || ui::Tooltip::new(text.clone())
                        })
                        .into_any_element(),
                )
            })
            .collect();
        let query = self.message_search.as_ref().map(|search| search.input.read(cx).text().trim().to_lowercase()).unwrap_or_default();
        let matched = !query.is_empty() && text.to_lowercase().contains(&query);
        let long = prompt_is_long(text);
        let key = format!("prompt-{index}");
        let open = matched || self.expanded.contains(&key);
        let mut highlights = Vec::new();
        if !query.is_empty() {
            let lowered = text.to_lowercase();
            if lowered.len() == text.len() {
                let style = HighlightStyle { background_color: Some(colors.primary.opacity(0.25)), ..Default::default() };
                highlights = lowered.match_indices(query.as_str()).map(|(at, found)| (at..at + found.len(), style)).collect();
            }
        }
        let path = SpanPath::entry(index).child(0);
        let body = StyledText::new(text.to_string()).with_highlights(self.selecting(cx).highlights(&path, text, highlights));
        let layout = body.layout().clone();
        let copy = text.to_string();
        let restorable = self.checkpoint_turns.contains(&index) && !self.is_running();
        let sent_at = message.time_of_day();
        div()
            .id(("user-turn", index))
            .group("user-turn")
            .w_full()
            .flex()
            .flex_col()
            .items_end()
            .gap(metrics::space_sm())
            .when(!thumbnails.is_empty(), |this| this.child(div().flex().flex_wrap().justify_end().gap(metrics::space()).max_w(gpui::relative(0.85)).children(thumbnails)))
            .when(!chips.is_empty(), |this| this.child(div().flex().flex_wrap().justify_end().gap(metrics::space_sm()).max_w(gpui::relative(0.85)).children(chips)))
            .child(
                div()
                    .id(("user-message", index))
                    .max_w(gpui::relative(0.85))
                    .min_w_0()
                    .px(metrics::space_lg())
                    .py(metrics::space_md())
                    .rounded(metrics::radius_lg())
                    .bg(colors.accent)
                    .text_color(colors.foreground)
                    .line_height(px(20.))
                    .flex()
                    .flex_col()
                    .items_start()
                    .gap(metrics::space_sm())
                    .child(
                        crate::selection::draggable(div().min_w_0(), path, layout, cx)
                            .when(long && !open, |this| this.max_h(px(20. * PROMPT_LINES as f32)).overflow_hidden())
                            .child(body),
                    )
                    .when(long && !matched, |this| {
                        this.child(
                            Button::new(("prompt-more", index), if open { "Show less" } else { "Show more" })
                                .variant(ButtonVariant::Ghost)
                                .size(ButtonSize::XSmall)
                                .leading_icon(if open { IconName::ChevronUp } else { IconName::ChevronDown })
                                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.toggle_expanded(key.clone(), index, cx))),
                        )
                    }),
            )
            .when(!self.is_running(), |this| {
                this.child(
                    div()
                        .flex()
                        .items_center()
                        .min_h(px(24.))
                        .gap(metrics::space_xs())
                        .text_size(typography::text_sm())
                        .text_color(colors.subtle_foreground)
                        .invisible()
                        .group_hover("user-turn", |style| style.visible())
                        .children(sent_at.map(|time| div().px(metrics::space_sm()).child(time)))
                        .child(
                            Button::icon(("copy-prompt", index), IconName::Copy)
                                .variant(ButtonVariant::Ghost)
                                .size(ButtonSize::XSmall)
                                .tooltip("Copy prompt")
                                .on_click(move |_, _, cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string(copy.clone()))),
                        )
                        .child(
                            Button::icon(("edit-prompt", index), IconName::PencilLine)
                                .variant(ButtonVariant::Ghost)
                                .size(ButtonSize::XSmall)
                                .tooltip("Edit and send again")
                                .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| this.edit_prompt(index, window, cx))),
                        )
                        .when(restorable, |this| {
                            this.child(
                                Button::new(("restore-checkpoint", index), "Restore checkpoint")
                                    .variant(ButtonVariant::Ghost)
                                    .size(ButtonSize::XSmall)
                                    .leading_icon(IconName::ArrowCounterClockwise)
                                    .tooltip("Put the files back as they were before this message")
                                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.restore_checkpoint(index, cx))),
                            )
                        }),
                )
            })
            .into_any_element()
    }

    fn render_agent_message(&self, index: usize, text: &str, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let (text, follow_ups) = crate::follow_ups::rendering(text, self.is_running() && self.current_turn.is_some_and(|start| index > start));
        let plan = crate::plan_block::has_plan_block(text).then(|| crate::plan_block::parse_plan(text)).flatten();
        let blocks = self.markdown(index, text);
        let colors = cx.theme().colors.clone();
        let running_last = self.is_running() && index + 1 == self.transcript.entries.len();
        let last_answer = !self.is_running() && !self.transcript.entries[index + 1..].iter().any(|entry| matches!(entry, Entry::Agent(_) | Entry::User(_)));
        let chips: Vec<AnyElement> = if last_answer {
            let mut chips: Vec<AnyElement> = follow_ups
                .iter()
                .enumerate()
                .map(|(chip, action)| {
                    let prompt = action.prompt.clone();
                    let copy = action.prompt.clone();
                    div()
                        .flex()
                        .items_center()
                        .gap(px(2.))
                        .child(
                            Button::new(("follow-up", chip), action.label.clone())
                                .leading_icon(action.icon_name())
                                .variant(ButtonVariant::Default)
                                .size(ButtonSize::Small)
                                .tooltip(action.prompt.clone())
                                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.send(prompt.clone(), cx))),
                        )
                        .child(
                            div()
                                .id(("follow-up-copy", chip))
                                .debug_selector(move || format!("follow-up-copy-{chip}"))
                                .child(
                                    Button::icon(("copy-follow-up", chip), IconName::Copy)
                                        .variant(ButtonVariant::Ghost)
                                        .size(ButtonSize::XSmall)
                                        .tooltip("Copy prompt")
                                        .on_click(move |_, _, cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string(copy.clone()))),
                                ),
                        )
                        .into_any_element()
                })
                .collect();
            if !follow_ups.is_empty() {
                let actions = follow_ups.clone();
                chips.push(
                    div()
                        .id("follow-up-all")
                        .debug_selector(|| "follow-up-all".to_string())
                        .child(
                            Button::new("do-all-follow-ups", "Do them all")
                                .leading_icon(IconName::ListChecks)
                                .variant(ButtonVariant::Default)
                                .size(ButtonSize::Small)
                                .tooltip("Send every suggested prompt as one message")
                                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.send_all_follow_ups(&actions, cx))),
                        )
                        .into_any_element(),
                );
            }
            chips
        } else {
            Vec::new()
        };
        let views: Vec<AnyElement> = match &self.transcript.entries[index] {
            Entry::Agent(message) => message
                .ui
                .iter()
                .enumerate()
                .filter_map(|(view_index, view)| crate::extension_hooks::generative_view(&format!("{}-m{index}-{view_index}", self.info.id), view, cx))
                .map(|view| view.into_any_element())
                .collect(),
            _ => Vec::new(),
        };
        let images: Vec<AnyElement> = match &self.transcript.entries[index] {
            Entry::Agent(message) => message
                .images
                .iter()
                .enumerate()
                .filter_map(|(position, image)| {
                    let decoded = self.thumbnail(image)?;
                    Some(
                        div()
                            .id(SharedString::from(format!("reply-image-{index}-{position}")))
                            .size(px(96.))
                            .flex_none()
                            .overflow_hidden()
                            .rounded(metrics::radius_md())
                            .border_1()
                            .border_color(colors.border)
                            .child(gpui::img(decoded).size_full().object_fit(gpui::ObjectFit::Cover))
                            .anchored_tooltip({
                                let text: SharedString = format!("Generated image {} · {}", position + 1, image.media_type).into();
                                move || ui::Tooltip::new(text.clone())
                            })
                            .into_any_element(),
                    )
                })
                .collect(),
            _ => Vec::new(),
        };
        // One row per turn, under its last reply: a turn the agent writes as several messages
        // between its tool calls is one answer, not one Copy and one timestamp per paragraph.
        // While the turn is running its last reply is not known yet, and half a turn is not one
        // to copy or fork from.
        let turn_running = self.is_running() && self.current_turn.is_some_and(|start| index > start);
        let reply_actions = (!running_last && !turn_running && self.ends_turn(index)).then(|| self.render_reply_actions(index, &colors, cx)).flatten();
        div()
            .id(("agent-message", index))
            .group(TURN_TAIL)
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(metrics::space_md())
            .line_height(px(20.))
            .when(!images.is_empty(), |this| this.child(div().flex().flex_wrap().gap(metrics::space()).children(images)))
            .when(!views.is_empty(), |this| this.child(div().flex().flex_col().gap(metrics::space_md()).children(views)))
            .map(|this| match &plan {
                Some(plan) => this.child(self.render_plan_block(index, plan, running_last, window, cx)),
                None => {
                    let sel = self.selecting(cx);
                    this.children(render_blocks(&blocks, &SpanPath::entry(index).child(0), &sel, cx))
                }
            })
            .when(!chips.is_empty(), |this| this.child(div().flex().flex_wrap().gap(metrics::space()).children(chips)))
            // While the reply is still being written it has no row yet: the words under it keep
            // moving, and half a reply is not one to copy or fork from.
            .children(reply_actions)
            .text_color(colors.foreground)
            .into_any_element()
    }

    /// Starts a session of this one's history up to and including `index`. The fork gets its own
    /// copy of the transcript, cut there, so neither conversation can disturb the other.
    fn fork_from(&mut self, index: usize, cx: &mut Context<Self>) {
        let mut transcript = self.transcript.clone();
        transcript.entries.truncate(index + 1);
        let title = crate::summary::fork_title(&self.info.title);
        cx.emit(crate::SessionViewEvent::Fork { title, transcript: Box::new(transcript) });
    }

    /// Whether the reply at `index` is the turn's last: no other reply follows it before the next
    /// prompt.
    fn ends_turn(&self, index: usize) -> bool {
        !self.transcript.entries[index + 1..]
            .iter()
            .take_while(|entry| !matches!(entry, Entry::User(_)))
            .any(|entry| matches!(entry, Entry::Agent(_)))
    }

    /// What the turn ending at `index` said, as Copy writes it out: every reply of it since the
    /// prompt, in order, without the follow-up block.
    fn reply_text(&self, index: usize) -> String {
        let entries = &self.transcript.entries[..=index.min(self.transcript.entries.len().saturating_sub(1))];
        let start = entries.iter().rposition(|entry| matches!(entry, Entry::User(_))).map_or(0, |user| user + 1);
        entries[start..]
            .iter()
            .filter_map(|entry| match entry {
                Entry::Agent(message) => Some(crate::follow_ups::extract(&message.text).0.trim().to_string()),
                _ => None,
            })
            .filter(|text| !text.is_empty())
            .collect::<Vec<_>>()
            .join("\n\n")
    }

    /// The row under a turn's last reply, on hover: Copy, Fork chat from here, and when it arrived.
    fn render_reply_actions(&self, index: usize, colors: &theme::ThemeColors, cx: &mut Context<Self>) -> Option<AnyElement> {
        let text = self.reply_text(index);
        if text.is_empty() {
            return None;
        }
        let at = match self.transcript.entries.get(index) {
            Some(Entry::Agent(message)) => message.time_of_day(),
            _ => None,
        };
        let copy = text.clone();
        Some(
            div()
                .flex()
                .items_center()
                .min_h(px(24.))
                .gap(metrics::space_xs())
                .text_size(typography::text_sm())
                .text_color(colors.subtle_foreground)
                .invisible()
                .group_hover(TURN_TAIL, |style| style.visible())
                .child(
                    Button::icon(("copy-message", index), IconName::Copy)
                        .variant(ButtonVariant::Ghost)
                        .size(ButtonSize::XSmall)
                        .tooltip("Copy response as Markdown")
                        .on_click(move |_, _, cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string(copy.clone()))),
                )
                .child(
                    Button::icon(("fork-chat", index), IconName::GitBranch)
                        .variant(ButtonVariant::Ghost)
                        .size(ButtonSize::XSmall)
                        .tooltip("Fork chat from here")
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.fork_from(index, cx))),
                )
                .children(at.map(|time| div().px(metrics::space_sm()).child(time)))
                .into_any_element(),
        )
    }

    /// A `[PLAN_BLOCK]` plan between the text around it (`PlanBlockDisplay`): its steps, each
    /// opening on its description, and Execute Plan once the reply is complete.
    fn render_plan_block(&self, index: usize, plan: &crate::plan_block::ParsedPlan, streaming: bool, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let colors = colors(cx);
        let executing = self.executing_plans.contains(&index);
        let count = plan.steps.len();
        let steps: Vec<AnyElement> = plan
            .steps
            .iter()
            .map(|step| {
                let key = format!("plan-{index}-{}", step.index);
                let expanded = self.expanded.contains(&key);
                let current = executing && step.index == 0;
                let has_description = !step.description.is_empty();
                let (icon, color) = if current { (IconName::Play, colors.primary) } else { (IconName::CircleDotted, colors.subtle_foreground) };
                div()
                    .flex()
                    .flex_col()
                    .rounded(metrics::radius_md())
                    .border_1()
                    .border_color(if current { colors.primary } else { colors.border })
                    .when(current, |this| this.bg(colors.primary_soft))
                    .child(
                        div()
                            .id(SharedString::from(key.clone()))
                            .flex()
                            .items_center()
                            .gap(metrics::space())
                            .px(metrics::space_md())
                            .py(metrics::space())
                            .rounded(metrics::radius_md())
                            .hover(|style| style.bg(colors.accent))
                            .child(Icon::new(icon).size(IconSize::Small).color(color))
                            .child(div().flex_1().min_w_0().font_weight(FontWeight::MEDIUM).text_color(colors.foreground).child(format!("{}. {}", step.index + 1, step.title)))
                            .when(has_description, |this| {
                                this.child(Icon::new(if expanded { IconName::ChevronDown } else { IconName::ChevronRight }).size(IconSize::Small).color(colors.subtle_foreground))
                            })
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                if has_description {
                                    this.toggle_expanded(key.clone(), index, cx);
                                }
                            })),
                    )
                    .children({
                        let key = ("plan-step-description", index * 1000 + step.index);
                        let amount = ui::disclosure_frame(key, expanded && has_description, window, cx);
                        let body = (amount > 0.).then(|| {
                            let blocks = crate::markdown::parse(&step.description);
                            div()
                                .border_t_1()
                                .border_color(colors.border)
                                .px(metrics::space_lg())
                                .py(px(10.))
                                .text_size(typography::text_sm())
                                .text_color(colors.muted_foreground)
                                .children(render_blocks(&blocks, &SpanPath::entry(index).child(2).child(step.index), &self.selecting(cx), cx))
                        });
                        ui::disclosure_body(key, amount, div().children(body), window, cx)
                    })
                    .into_any_element()
            })
            .collect();
        let first = plan.steps.first().cloned();
        div()
            .flex()
            .flex_col()
            .gap(metrics::space_md())
            .when(!plan.before_plan.is_empty(), |this| this.children(render_blocks(&crate::markdown::parse(&plan.before_plan), &SpanPath::entry(index).child(1), &self.selecting(cx), cx)))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .rounded(metrics::radius_lg())
                    .border_1()
                    .border_color(colors.primary)
                    .bg(colors.primary_soft)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(metrics::space())
                            .px(metrics::space_lg())
                            .pt(px(10.))
                            .pb(metrics::space())
                            .text_color(colors.primary)
                            .child(Icon::new(IconName::ListChecks).size(IconSize::Small).color(colors.primary))
                            .child(div().font_weight(FontWeight::MEDIUM).child(format!("Plan ({count} {})", if count == 1 { "step" } else { "steps" }))),
                    )
                    .child(div().flex().flex_col().gap(metrics::space()).px(metrics::space_lg()).pb(px(10.)).children(steps))
                    .when_some(first.filter(|_| !streaming), |this, first| {
                        this.child(
                            div().flex().px(metrics::space_lg()).py(metrics::space_md()).border_t_1().border_color(colors.primary).child(
                                Button::new(("execute-plan", index), "Execute Plan").variant(ButtonVariant::Accent).size(ButtonSize::Small).leading_icon(IconName::Play).on_click(cx.listener(
                                    move |this, _: &ClickEvent, _, cx| {
                                        this.executing_plans.insert(index);
                                        this.entry_changed(index);
                                        this.send(crate::plan_block::execute_step_prompt(&first), cx);
                                    },
                                )),
                            ),
                        )
                    }),
            )
            .when(!plan.after_plan.is_empty(), |this| this.children(render_blocks(&crate::markdown::parse(&plan.after_plan), &SpanPath::entry(index).child(3), &self.selecting(cx), cx)))
            .into_any_element()
    }

    fn render_thought(&self, index: usize, text: &str, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let colors = cx.theme().colors.clone();
        let key = format!("thought-{index}");
        let expanded = self.expanded.contains(&key);
        let thinking = self.is_running() && index + 1 == self.transcript.entries.len();
        let label = if thinking { "Thinking" } else { "Thought" };
        let toggle_key = key.clone();
        div()
            .w_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .id(("thought", index))
                    .role(gpui::Role::Button)
                    .aria_label("Thinking")
                    .aria_expanded(expanded)
                    .flex()
                    .items_center()
                    .gap(metrics::space_md())
                    .h(px(24.))
                    .w_full()
                    .text_size(typography::text_sm())
                    .text_color(colors.subtle_foreground)
                    .hover(|style| style.text_color(colors.foreground))
                    .child(Icon::new(IconName::Brain).size(IconSize::Small).color(if thinking { colors.primary } else { colors.subtle_foreground }))
                    .child(label)
                    .child(disclosure(("thought-body", index), expanded, colors.subtle_foreground, window, cx))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.toggle_expanded(toggle_key.clone(), index, cx))),
            )
            .children({
                let amount = ui::disclosure_frame(("thought-body", index), expanded, window, cx);
                let body = (amount > 0.).then(|| {
                    div()
                        .ml(px(20.))
                        .mt(metrics::space_xs())
                        .mb(metrics::space())
                        .text_size(typography::text_sm())
                        .line_height(px(19.))
                        .text_color(colors.muted_foreground)
                        .child({
                            let sel = self.selecting(cx);
                            selectable_text(text.trim(), SpanPath::entry(index).child(0), &sel, cx)
                        })
                });
                ui::disclosure_body(("thought-body", index), amount, div().children(body), window, cx)
            })
            .into_any_element()
    }

    /// `capped`: the open body gets its own height limit; a step inside a group is not capped
    /// again, since the group's box already scrolls.
    fn render_tool_call(&self, index: usize, call: &ToolCall, capped: bool, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        use crate::tool_summary::Phase;
        let colors = cx.theme().colors.clone();
        let subagent = call.subagent();
        let expanded = if subagent.is_some() {
            matches!(&self.side_pane, Some(crate::changes_panel::SidePane::Subagent(id)) if id == &call.id)
        } else {
            self.is_expanded(&call.id, index)
        };
        let body = self.tool_call_body(index, call, window, cx);
        let has_body = subagent.is_some() || !body.is_empty();
        // A `!` command runs on its own, not with the agent's turn.
        let user_command = call.id.starts_with(crate::session_view::USER_COMMAND_PREFIX);
        let command_running = user_command && self.user_commands.contains_key(&call.id);
        let summary = crate::tool_summary::summarize(call, if user_command { command_running } else { self.is_running() }, self.info.cwd.as_deref());
        let waiting = call.status == ToolStatus::WaitingForPermission;
        let icon: AnyElement = match summary.phase {
            _ if subagent.is_some() => crate::model_vendor::agent_mark(&self.info.agent, IconSize::Small.pixels(), colors.muted_foreground),
            Phase::Background => div().size(px(14.)).flex().items_center().justify_center().child(div().size(px(6.)).rounded_full().bg(colors.success)).into_any_element(),
            // The step is working: the arc turns, rather than a ring of dots standing still.
            Phase::Running if !waiting => busy_spinner(("tool-call", index), colors.muted_foreground),
            phase => {
                let (icon, color) = match phase {
                    Phase::Running => (IconName::Key, colors.warning),
                    Phase::Failed if user_command => (IconName::WarningCircle, colors.destructive),
                    _ => (kind_icon(summary.kind), colors.subtle_foreground),
                };
                Icon::new(icon).size(IconSize::Small).color(color).into_any_element()
            }
        };
        let caption = |text: String, color: Hsla| div().flex_none().text_size(typography::text_caption()).text_color(color).child(text).into_any_element();
        let status: Option<AnyElement> = match summary.phase {
            Phase::Failed => Some(caption(call.exit_code.map_or_else(|| "Failed".into(), |code| format!("Exit {code}")), colors.subtle_foreground)),
            Phase::Declined => Some(caption("Declined".into(), colors.subtle_foreground)),
            Phase::Cancelled => Some(caption("Cancelled".into(), colors.subtle_foreground)),
            Phase::Running if waiting => Some(caption("Waiting for you".into(), colors.warning)),
            _ if summary.additions + summary.deletions > 0 => Some(
                div()
                    .flex()
                    .flex_none()
                    .gap(metrics::space_sm())
                    .text_size(typography::text_caption())
                    .child(div().text_color(colors.git_added).child(format!("+{}", summary.additions)))
                    .child(div().text_color(colors.git_deleted).child(format!("-{}", summary.deletions)))
                    .into_any_element(),
            ),
            Phase::Done => summary.count.map(|count| caption(if count == 1 { "1 result".into() } else { format!("{count} results") }, colors.subtle_foreground)),
            _ => None,
        };
        // A `!` command from the composer reads as `ChatTerminalCommand` does: Stopped, Exit N,
        // Done, or Interrupted when it no longer runs (Athas restarted).
        let command_stopping = command_running && self.user_commands.get(&call.id).is_some_and(|command| command.is_stopping());
        let status = if user_command {
            match call.status {
                _ if command_stopping => Some(caption("Stopping…".into(), colors.subtle_foreground)),
                _ if command_running => Some(caption("Running…".into(), colors.subtle_foreground)),
                _ if call.timed_out => Some(caption("Timed out after 60 seconds".into(), colors.destructive)),
                ToolStatus::Canceled => Some(caption("Stopped".into(), colors.subtle_foreground)),
                ToolStatus::Failed => Some(caption(call.exit_code.map_or_else(|| "Failed".into(), |code| format!("Exit {code}")), colors.destructive)),
                ToolStatus::Completed => Some(caption("Done".into(), colors.subtle_foreground)),
                _ => Some(caption("Interrupted".into(), colors.warning)),
            }
        } else {
            status
        };
        let command_output = call
            .terminal_output
            .as_deref()
            .filter(|_| user_command)
            .map(|output| crate::acp::host::plain_terminal_text(output).trim_end().to_string())
            .filter(|output| !output.is_empty());
        let duration = if summary.phase == Phase::Running { None } else { crate::tool_groups::format_duration(call.duration_ms) };
        let toggle_id = call.id.clone();
        // `canOpenFile`: the file the call is about, at the line a location gives.
        let location = summary.path.clone().filter(|_| summary.kind != ToolKind::Execute).map(|path| {
            let path = match &self.info.cwd {
                Some(cwd) if path.is_relative() => cwd.join(path),
                _ => path,
            };
            let line = call.locations.iter().find(|location| location.path == path).and_then(|location| location.line);
            (path, line)
        });
        // `canOpenDiff`: only the change this call recorded, not one against HEAD.
        let can_open_diff = call.diffs().next().is_some();
        // A thought reads "Thought" with its first line; one on its own reads "Thought for 3s"
        // (`ThoughtRow`).
        let thought = summary.kind == ToolKind::Think && subagent.is_none();
        let lone_thought = thought && self.activity_run_at(index).is_none();
        let thought_text = call
            .content
            .iter()
            .find_map(|content| match content {
                ToolContent::Text { text } => Some(text.trim().lines().next().unwrap_or_default().trim().to_string()),
                _ => None,
            })
            .or_else(|| {
                let text = call.raw_output.as_ref().filter(|_| thought && call.content.is_empty()).map(crate::tool_summary::raw_output_text)?;
                Some(text.trim().lines().next().unwrap_or_default().trim().to_string())
            });
        // A step that starts a subagent read "Thought" with the adapter's internal metadata
        // after it. It says which agent it started and what it was sent to do.
        let (verb, target) = if let Some(subagent) = &subagent {
            let target = subagent
                .description
                .clone()
                .or_else(|| subagent.prompt.lines().find(|line| !line.trim().is_empty()).map(|line| line.trim().to_string()));
            (format!("Subagent · {}", subagent.kind), target)
        } else if lone_thought {
            (duration.as_ref().map_or_else(|| "Thought".to_string(), |duration| format!("Thought for {duration}")), None)
        } else if thought {
            ("Thought".to_string(), thought_text.filter(|line| !line.is_empty()))
        } else {
            (summary.verb.clone(), summary.target.clone())
        };
        let duration = if lone_thought { None } else { duration };
        // The step finishes the moment a background agent starts; the agent itself is still out
        // there, and its answer goes back to the agent that sent it, not to this step.
        let (status, duration) = match &subagent {
            Some(_) if self.subagent_panel.completed.contains(&call.id) => (Some(caption("Done".into(), colors.subtle_foreground)), None),
            Some(subagent) if subagent.background && call.status == ToolStatus::Completed => (Some(caption("Launched".into(), colors.subtle_foreground)), None),
            _ => (status, duration),
        };
        let running_text = summary.phase == Phase::Running && !waiting;
        let is_agent = subagent.is_some();
        div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .child(
                div()
                    .id(("tool-call", index))
                    .when(is_agent, |row| {
                        let name = format!("Open transcript for {}", target.as_deref().unwrap_or(&verb));
                        row.role(gpui::Role::Button).aria_label(name.clone()).aria_expanded(expanded)
                            .children(ui::inspect::mark(ui::inspect::Role::Button, || name.into()))
                    })
                    .group("tool-row")
                    .flex()
                    .items_center()
                    .gap(metrics::space_md())
                    .min_h(px(24.))
                    .w_full()
                    .min_w_0()
                    .text_size(typography::text_sm())
                    .text_color(colors.muted_foreground)
                    .when(has_body, |this| {
                        this.hover(|style| style.text_color(colors.foreground))
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                if is_agent {
                                    this.toggle_subagent(&toggle_id, cx);
                                } else {
                                    this.toggle_expanded(toggle_id.clone(), index, cx);
                                }
                            }))
                    })
                    .child(icon)
                    .child(
                        div()
                            .min_w_0()
                            .flex_shrink(1.)
                            .truncate()
                            .child(
                                div()
                                    .flex()
                                    .items_baseline()
                                    .gap(metrics::space_sm())
                                    .min_w_0()
                                    // A running step's text shimmers (`<Shimmer active={isRunning}>`).
                                    .child(
                                        div()
                                            .flex_none()
                                            .child(ui::Shimmer::new(("tool-verb", index), verb).active(running_text)),
                                    )
                                    .children(target.map(|target| {
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .text_color(if thought { colors.subtle_foreground } else { colors.foreground })
                                            .child(ui::Shimmer::new(("tool-target", index), target).active(running_text))
                                    })),
                            ),
                    )
                    .children(status)
                    .children(duration.map(|duration| div().flex_none().text_size(typography::text_caption()).text_color(colors.subtle_foreground).child(duration)))
                    .when(is_agent, |this| this.child(Icon::new(IconName::ChevronRight).size(IconSize::XSmall).color(colors.subtle_foreground)))
                    .when(has_body && !is_agent, |this| this.child(disclosure(("tool-call-fold", index), expanded, colors.subtle_foreground, window, cx)))
                    .when(command_running || command_output.is_some(), |this| {
                        let call_id = call.id.clone();
                        this.child(
                            div()
                                .flex_none()
                                .flex()
                                .items_center()
                                .when(command_running, |this| {
                                    this.child(
                                        Button::icon(("stop-command", index), IconName::Stop)
                                            .variant(ButtonVariant::Ghost)
                                            .size(ButtonSize::XSmall)
                                            .tooltip("Stop command")
                                            .disabled(command_stopping)
                                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.stop_user_command(&call_id, cx))),
                                    )
                                })
                                .children(command_output.map(|output| {
                                    Button::icon(("copy-command-output", index), IconName::Copy)
                                        .variant(ButtonVariant::Ghost)
                                        .size(ButtonSize::XSmall)
                                        .tooltip("Copy command output")
                                        .on_click(move |_, _, cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string(output.clone())))
                                })),
                        )
                    })
                    .when(can_open_diff || location.is_some(), |this| {
                        let call_id = call.id.clone();
                        this.child(
                            div()
                                .flex_none()
                                .flex()
                                .items_center()
                                .invisible()
                                .group_hover("tool-row", |style| style.visible())
                                .when(can_open_diff, |this| {
                                    this.child(
                                        Button::icon(("open-diff", index), IconName::GitDiff)
                                            .variant(ButtonVariant::Ghost)
                                            .size(ButtonSize::XSmall)
                                            .tooltip("Open diff")
                                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.open_tool_diff(&call_id, cx))),
                                    )
                                })
                                .children(location.map(|(path, line)| {
                                    Button::icon(("open-location", index), IconName::FileText)
                                        .variant(ButtonVariant::Ghost)
                                        .size(ButtonSize::XSmall)
                                        .tooltip("Open file")
                                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.open_location(path.clone(), line, cx)))
                                })),
                        )
                    }),
            )
            .children({
                let key = ("tool-call-fold", index);
                let amount = ui::disclosure_frame(key, expanded && !body.is_empty(), window, cx);
                // One height for every open step; longer output scrolls inside it.
                let body = (amount > 0.).then(|| {
                    div()
                        .id(("tool-call-body", index))
                        .ml(px(20.))
                        .mt(metrics::space_sm())
                        .mb(metrics::space_md())
                        .when(capped, |this| this.max_h(px(TOOL_BODY_MAX_HEIGHT)))
                        .overflow_y_scroll()
                        .flex()
                        .flex_col()
                        .gap(metrics::space())
                        .min_w_0()
                        .children(body)
                        .scrollbar(window, cx)
                });
                ui::disclosure_body(key, amount, div().children(body), window, cx)
            })
            .into_any_element()
    }

    /// Where the next part of a tool call's body sits among the runs of text the entry draws:
    /// parts go into `body` in reading order, so its length places the one about to be pushed.
    fn part_path(&self, index: usize, body: &[AnyElement]) -> SpanPath {
        SpanPath::entry(index).child(body.len())
    }

    fn tool_call_body(&self, index: usize, call: &ToolCall, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut body = Vec::new();
        // "The prompt above the composer is the request": while a permission asks about this call,
        // its text, diffs, command and files show there, not a second time in the row.
        if self.permissions.iter().any(|permission| permission.tool_call_id == call.id) {
            return body;
        }
        if call.is_subagent() {
            return body;
        }
        if let Some(command) = call.command()
            && call.kind == ToolKind::Execute
        {
            body.push(code_box(&format!("$ {command}"), self.part_path(index, &body), &self.selecting(cx), cx));
        }
        let diff_count = call.diffs().count();
        // `showInput`: the arguments of a tool Athas has no words for, and of a mode switch.
        let kind = crate::tool_summary::summarize(call, false, None).kind;
        let input_text = matches!(kind, ToolKind::Other | ToolKind::SwitchMode)
            .then(|| call.raw_input.as_ref())
            .flatten()
            .filter(|input| !input.is_null() && input.as_object().is_none_or(|object| !object.is_empty()))
            .map(|input| match input {
                serde_json::Value::String(text) => text.clone(),
                input => serde_json::to_string_pretty(input).unwrap_or_default(),
            });
        let mut input_shown = false;
        for (content_index, content) in call.content.iter().enumerate() {
            if !matches!(content, ToolContent::Diff { .. })
                && !input_shown
                && let Some(input) = &input_text
            {
                body.push(code_box(&last_lines(input, OUTPUT_LINE_LIMIT), self.part_path(index, &body), &self.selecting(cx), cx));
                input_shown = true;
            }
            match content {
                ToolContent::Text { text } if kind == ToolKind::Think => {
                    let path = self.part_path(index, &body);
                    let sel = self.selecting(cx);
                    body.push(
                        div()
                            .text_size(typography::text_sm())
                            .line_height(px(19.))
                            .text_color(colors(cx).muted_foreground)
                            .child(selectable_text(text.trim(), path, &sel, cx))
                            .into_any_element(),
                    );
                }
                ToolContent::Text { text } => {
                    let blocks = Rc::new(crate::markdown::parse(text));
                    let path = self.part_path(index, &body);
                    let sel = self.selecting(cx);
                    body.push(
                        div()
                            .text_size(typography::text_sm())
                            .line_height(px(19.))
                            .text_color(colors(cx).muted_foreground)
                            .flex()
                            .flex_col()
                            .gap(metrics::space())
                            .children(render_blocks(&blocks, &path, &sel, cx))
                            .into_any_element(),
                    );
                }
                ToolContent::Diff { path, old_text, new_text } => {
                    body.push(self.render_diff(index, content_index, path, old_text.as_deref(), new_text, diff_count > 1, window, cx));
                }
                ToolContent::Terminal { terminal_id } => {
                    if let Some(snapshot) = self.terminal_output(terminal_id) {
                        let output = crate::acp::host::plain_terminal_text(&snapshot.output);
                        let output = output.trim_end();
                        let mut text = format!("$ {}", snapshot.command);
                        if !output.is_empty() {
                            text.push('\n');
                            if snapshot.truncated {
                                text.push_str("…\n");
                            }
                            text.push_str(output);
                        }
                        body.push(code_box(&last_lines(&text, OUTPUT_LINE_LIMIT), self.part_path(index, &body), &self.selecting(cx), cx));
                        // `describeAcpTerminalExit`, under the output once the command ended.
                        if let Some(exit) = &snapshot.exit {
                            let reason = match (&exit.signal, exit.code) {
                                (Some(signal), _) if signal == "released" => "Stopped when the agent released the terminal".to_string(),
                                (Some(signal), _) if signal == "pty_error" => "The terminal failed".to_string(),
                                (Some(signal), _) => format!("Ended by signal {signal}"),
                                (None, Some(code)) => format!("Exited with code {code}"),
                                (None, None) => "Exited".to_string(),
                            };
                            body.push(
                                div()
                                    .text_size(typography::text_sm())
                                    .text_color(colors(cx).subtle_foreground)
                                    .child(reason)
                                    .into_any_element(),
                            );
                        }
                    }
                }
            }
        }
        if !input_shown && let Some(input) = &input_text {
            body.push(code_box(&last_lines(input, OUTPUT_LINE_LIMIT), self.part_path(index, &body), &self.selecting(cx), cx));
        }
        if let Some(output) = &call.terminal_output
            && !output.trim().is_empty()
        {
            body.push(code_box(&last_lines(crate::acp::host::plain_terminal_text(output).trim_end(), OUTPUT_LINE_LIMIT), self.part_path(index, &body), &self.selecting(cx), cx));
        } else if call.id.starts_with(crate::session_view::USER_COMMAND_PREFIX) {
            let text = if self.user_commands.contains_key(&call.id) {
                "Waiting for output…"
            } else if matches!(call.status, ToolStatus::InProgress | ToolStatus::Pending) {
                "This command is no longer running. Type it again to rerun."
            } else {
                "No output"
            };
            body.push(div().text_size(typography::text_sm()).text_color(colors(cx).subtle_foreground).child(text).into_any_element());
        }
        if let Some(rows) = crate::tool_locations::location_tree(&call.locations, self.info.cwd.as_deref()) {
            body.push(self.render_location_tree(index, rows, cx));
        }
        if call.content.is_empty()
            && let Some(output) = &call.raw_output
        {
            // With no content, the raw output reads as text (`getOutputText`).
            let text = crate::tool_summary::raw_output_text(output);
            if !text.trim().is_empty() {
                if kind == ToolKind::Think {
                    let path = self.part_path(index, &body);
                    let sel = self.selecting(cx);
                    body.push(div().text_size(typography::text_sm()).line_height(px(19.)).text_color(colors(cx).muted_foreground).child(selectable_text(text.trim(), path, &sel, cx)).into_any_element());
                } else {
                    body.push(code_box(&last_lines(text.trim_end(), OUTPUT_LINE_LIMIT), self.part_path(index, &body), &self.selecting(cx), cx));
                }
            }
            for (view_index, view) in crate::extension_hooks::structured_views(output).into_iter().enumerate() {
                if let Some(view) = crate::extension_hooks::generative_view(&format!("{}-{view_index}", call.id), view, cx) {
                    body.push(view.into_any_element());
                }
            }
        }
        body
    }

    /// The files a call touches, as a tree; each file opens at its line.
    fn render_location_tree(&self, index: usize, rows: Vec<crate::tool_locations::TreeRow>, cx: &mut Context<Self>) -> AnyElement {
        let colors = colors(cx);
        div()
            .flex()
            .flex_col()
            .text_size(typography::text_sm())
            .children(rows.into_iter().enumerate().map(|(row_index, row)| {
                let (depth, name, open) = match row {
                    crate::tool_locations::TreeRow::Folder { depth, name } => (depth, name, None),
                    crate::tool_locations::TreeRow::File { depth, name, path, line } => (depth, name, Some((path, line))),
                };
                let icon = match open.is_some() {
                    true => extensions::file_icon(&name, px(14.), cx)
                        .unwrap_or_else(|| Icon::new(IconName::FileText).size(IconSize::XSmall).color(colors.subtle_foreground).into_any_element()),
                    false => Icon::new(IconName::Folder).size(IconSize::XSmall).color(colors.subtle_foreground).into_any_element(),
                };
                let line = open.as_ref().and_then(|(_, line)| *line);
                div()
                    .id(gpui::ElementId::NamedInteger(format!("tool-location-{index}").into(), row_index as u64))
                    .flex()
                    .items_center()
                    .gap(metrics::space())
                    .h(px(22.))
                    .pl(px(6. + depth as f32 * 14.))
                    .pr(metrics::space())
                    .rounded(metrics::radius_md())
                    .text_color(colors.muted_foreground)
                    .child(icon)
                    .child(div().min_w_0().truncate().child(name))
                    .children(line.map(|line| div().flex_none().text_color(colors.subtle_foreground).child(format!("line {line}"))))
                    .when_some(open, |this, (path, line)| {
                        this.hover(|style| style.bg(colors.accent).text_color(colors.foreground))
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.open_location(path.clone(), line, cx)))
                    })
            }))
            .into_any_element()
    }

    /// `ExtensionDiffPreview`: the call's change to one file, a header before each hunk and both
    /// line numbers beside every line, highlighted for the file's language. `caption` names the
    /// file above its lines with the counts (the fold toggle); the tool row already does when the
    /// call edits one file.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn render_diff(
        &self,
        index: usize,
        content_index: usize,
        path: &PathBuf,
        old: Option<&str>,
        new: &str,
        caption: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        use crate::diff::NumberedRow;
        let colors = colors(cx);
        let rows = diff::shared_rows(old.unwrap_or(""), new);
        let (added, removed) = diff::stats(&rows);
        let numbered = diff::numbered_rows(&rows);
        // The transcript shows a preview; the whole diff is on the Changes page.
        let fold_key = format!("diff-fold-{index}-{content_index}");
        let folded = caption && self.expanded.contains(&fold_key);
        let shown = numbered.len().min(DIFF_PREVIEW_ROWS);
        let hidden = numbered.len() - shown;
        let display = display_path(path, self.info.cwd.as_deref());
        let open = path.clone();

        // Highlighted as one text so tokens that depend on earlier lines stay right.
        let language = path.extension().map(|extension| extension.to_string_lossy().into_owned());
        let code = numbered[..shown].iter().map(|row| if let NumberedRow::Line { text, .. } = row { text.as_str() } else { "" }).collect::<Vec<_>>().join("\n");
        let spans = code_line_spans(language.as_deref(), &code);
        let theme = cx.theme().clone();
        let lines: Vec<AnyElement> = if numbered.is_empty() {
            // A no-op edit still says so.
            vec![div().px(px(10.)).text_color(colors.subtle_foreground).child("No changes").into_any_element()]
        } else {
            numbered[..shown].iter().enumerate().map(|(row, item)| diff_row(row, item, &spans, &colors, &theme)).collect()
        };
        let diff_box = div()
            .w_full()
            .min_w_0()
            .rounded(metrics::radius_lg())
            .bg(colors.raised)
            .shadow(cx.theme().shadows.raised.clone())
            .overflow_hidden()
            .when(caption, |this| {
                this.child(
                    div()
                        .id(("diff-path", index * 100 + content_index))
                        .role(gpui::Role::Button)
                        .aria_label(SharedString::from(display.to_string()))
                        .aria_expanded(!folded)
                        .flex()
                        .items_center()
                        .gap(metrics::space_md())
                        .min_h(px(32.))
                        .px(px(10.))
                        .bg(colors.surface)
                        .when(!folded, |this| this.border_b_1().border_color(colors.divider))
                        .text_size(typography::text_sm())
                        .hover(|style| style.bg(colors.accent))
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            if !this.expanded.remove(&fold_key) {
                                this.expanded.insert(fold_key.clone());
                            }
                            this.entry_changed(index);
                            cx.notify();
                        }))
                        .child(disclosure(("diff-hunk-fold", index * 100 + content_index), !folded, colors.subtle_foreground, window, cx))
                        .child(div().flex_1().min_w_0().truncate().font_family(typography::MONO_FONT).text_color(colors.foreground).child(display))
                        .when(added > 0, |this| this.child(div().flex_none().text_color(colors.git_added).child(format!("+{added}"))))
                        .when(removed > 0, |this| this.child(div().flex_none().text_color(colors.git_deleted).child(format!("-{removed}"))))
                        .child(
                            Button::icon(("diff-open", index * 100 + content_index), IconName::SquareArrowUp)
                                .size(ButtonSize::XSmall)
                                .tooltip("Open file")
                                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                    cx.stop_propagation();
                                    this.open_file(open.clone(), cx);
                                })),
                        ),
                )
            })
            .when(!folded, |this| {
                this.child(
                    div()
                        .id(("diff", index * 100 + content_index))
                        .flex()
                        .overflow_x_scroll()
                        .bg(colors.background)
                        .font_family(typography::MONO_FONT)
                        .text_size(typography::text_caption())
                        .line_height(px(DIFF_ROW_HEIGHT))
                        .child(div().flex().flex_col().flex_none().min_w_full().children(lines)),
                )
            });
        div()
            .flex()
            .flex_col()
            .gap(metrics::space_sm())
            .min_w_0()
            .child(diff_box)
            .when(hidden > 0 && !folded, |this| {
                this.child(
                    div()
                        .id(("expand-diff", index * 100 + content_index))
                        .self_start()
                        .text_size(typography::text_sm())
                        .text_color(colors.primary)
                        .hover(|style| style.underline())
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.open_review(cx)))
                        .child(format!("Show all {} lines", numbered.len())),
                )
            })
            .into_any_element()
    }

    /// "N files changed" with Review, Reject all and Keep all, while the agent's edits wait.
    fn render_review_bar(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (files, added, removed) = self.review_totals;
        if files == 0 {
            return None;
        }
        let colors = colors(cx);
        Some(
            div()
                .flex()
                .items_center()
                .gap(metrics::space())
                .h(px(34.))
                .px(px(10.))
                .rounded(metrics::radius_lg())
                .border_1()
                .border_color(colors.border)
                .bg(colors.raised)
                .text_size(typography::text_sm())
                .child(Icon::new(IconName::GitDiff).size(IconSize::XSmall).color(colors.muted_foreground))
                .child(div().child(format!("{files} {} changed", if files == 1 { "file" } else { "files" })))
                .child(div().text_color(colors.git_added).child(format!("+{added}")))
                .child(div().text_color(colors.git_deleted).child(format!("−{removed}")))
                .child(div().flex_1())
                .child(
                    Button::new("review-reject-all", "Reject all")
                        .variant(ButtonVariant::Ghost)
                        .size(ButtonSize::XSmall)
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.review_all(false, cx))),
                )
                .child(
                    Button::new("review-keep-all", "Keep all")
                        .variant(ButtonVariant::Ghost)
                        .size(ButtonSize::XSmall)
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.review_all(true, cx))),
                )
                .child(
                    Button::new("review-open", "Review")
                        .variant(ButtonVariant::Default)
                        .size(ButtonSize::XSmall)
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.open_review(cx))),
                )
                .into_any_element(),
        )
    }

    /// What keeps the agent from answering: not installed, starting up.
    fn render_agent_state(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let colors = colors(cx);
        match &self.agent {
            AgentState::NotInstalled { title, hint, .. } => Some(
                div()
                    .flex()
                    .items_center()
                    .gap(metrics::space_md())
                    .p(px(10.))
                    .rounded(metrics::radius_lg())
                    .bg(colors.warning_soft)
                    .text_size(typography::text_sm())
                    .child(Icon::new(IconName::Warning).size(IconSize::Small).color(colors.warning))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(metrics::space_xs())
                            .min_w_0()
                            .child(div().font_weight(typography::MEDIUM).child(title.clone()))
                            .child(div().text_color(colors.muted_foreground).child(hint.clone())),
                    )
                    .child(div().flex_1())
                    .child(
                        Button::new("open-agent-integrations", "Integrations")
                            .variant(ButtonVariant::Default)
                            .size(ButtonSize::Small)
                            .on_click(|_: &ClickEvent, _, cx| crate::open_agent_integrations(cx)),
                    )
                    .into_any_element(),
            ),
            AgentState::Starting if self.is_new_session() => None,
            AgentState::Starting => Some(
                div()
                    .flex()
                    .items_center()
                    .gap(metrics::space_md())
                    .h(px(24.))
                    .text_size(typography::text_sm())
                    .text_color(colors.subtle_foreground)
                    .child(busy_spinner("agent-starting", colors.subtle_foreground))
                    .child(format!("Starting {}…", self.agent_name()))
                    .into_any_element(),
            ),
            _ => {
                let waited = self.awaiting_first_response()?;
                let stalled = waited >= crate::session_view::STILL_WAITING;
                let seconds = waited.as_secs();
                Some(
                    div()
                        .flex()
                        .items_center()
                        .gap(metrics::space_md())
                        .h(px(24.))
                        .text_size(typography::text_sm())
                        .text_color(colors.subtle_foreground)
                        .child(busy_spinner("agent-waiting", colors.subtle_foreground))
                        .child(if stalled { "Still waiting for the agent…" } else { "Waiting for response…" })
                        .when(seconds > 0, |this| this.child(crate::tool_groups::format_elapsed(seconds)))
                        .when(stalled, |this| {
                            this.child(
                                Button::new("retry-stalled", "Retry")
                                    .variant(ButtonVariant::Ghost)
                                    .size(ButtonSize::XSmall)
                                    .leading_icon(IconName::ArrowClockwise)
                                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.retry_stalled_turn(cx))),
                            )
                        })
                        .into_any_element(),
                )
            }
        }
    }

    fn render_plan(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.transcript.plan.is_empty() {
            return None;
        }
        let colors = colors(cx);
        let done = self.transcript.plan.iter().filter(|entry| entry.status == PlanStatus::Completed).count();
        let total = self.transcript.plan.len();
        let collapsed = self.plan_collapsed;
        let current = self.transcript.plan.iter().find(|entry| entry.status == PlanStatus::InProgress).map(|entry| entry.content.clone());
        Some(
            div()
                .w_full()
                .flex()
                .flex_col()
                .rounded(metrics::radius_lg())
                .bg(colors.raised)
                .shadow(cx.theme().shadows.raised.clone())
                .text_size(typography::text_sm())
                .child(
                    div()
                        .id("plan-header")
                        .role(gpui::Role::Button)
                        .aria_label("Plan")
                        .aria_expanded(!collapsed)
                        .flex()
                        .items_center()
                        .gap(metrics::space_md())
                        .h(px(30.))
                        .px(px(10.))
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.plan_collapsed = !this.plan_collapsed;
                            cx.notify();
                        }))
                        .child(Icon::new(IconName::ListChecks).size(IconSize::Small).color(colors.primary))
                        .child(div().font_weight(typography::MEDIUM).child("Plan"))
                        .child(div().text_color(colors.subtle_foreground).child(format!("{done}/{total}")))
                        .when_some(current.filter(|_| collapsed), |this, current| {
                            this.child(div().min_w_0().flex_1().truncate().text_color(colors.muted_foreground).child(current))
                        })
                        .child(div().flex_1())
                        .child(disclosure("plan-box", !collapsed, colors.subtle_foreground, window, cx)),
                )
                .children({
                    let amount = ui::disclosure_frame("plan-box", !collapsed, window, cx);
                    let body = (amount > 0.).then(|| {
                    div().flex().flex_col().gap(metrics::space_xs()).px(px(10.)).pb(metrics::space_md()).children(self.transcript.plan.iter().map(
                        |entry| {
                            let (icon, color, text) = match entry.status {
                                PlanStatus::Completed => (IconName::CheckCircle, colors.success, colors.subtle_foreground),
                                PlanStatus::InProgress => (IconName::CircleDot, colors.primary, colors.foreground),
                                PlanStatus::Pending => (IconName::CircleDotted, colors.subtle_foreground, colors.muted_foreground),
                            };
                            div()
                                .flex()
                                .items_start()
                                .gap(metrics::space_md())
                                .py(metrics::space_xs())
                                .child(div().pt(metrics::space_xs()).child(Icon::new(icon).size(IconSize::XSmall).color(color)))
                                .child(
                                    div()
                                        .min_w_0()
                                        .text_color(text)
                                        .when(entry.status == PlanStatus::Completed, |this| this.line_through())
                                        .child(entry.content.clone()),
                                )
                        },
                    ))
                    });
                    ui::disclosure_body("plan-box", amount, div().children(body), window, cx)
                })
                .into_any_element(),
        )
    }

    fn render_permission(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let permission = self.permissions.front()?;
        let colors = colors(cx);
        let queued = self.permissions.len() - 1;
        let options: Vec<AnyElement> = if permission.options.is_empty() {
            // `fallbackOptions`: an agent that sends no options still gets a Deny and an Allow.
            [(false, "Deny", ButtonVariant::Ghost, ButtonTone::Danger, "⎋", "Deny once"), (true, "Allow", ButtonVariant::Default, ButtonTone::Default, "↩", "Allow once")]
                .into_iter()
                .map(|(approved, label, variant, tone, shortcut, tooltip)| {
                    Button::new(("permission-fallback", usize::from(approved)), label)
                        .variant(variant)
                        .tone(tone)
                        .size(ButtonSize::Small)
                        .tooltip(tooltip)
                        .shortcut(shortcut)
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.answer_permission_plainly(approved, cx)))
                        .into_any_element()
                })
                .collect()
        } else {
            permission
                .options
                .iter()
                .enumerate()
                .map(|(index, option)| {
                    let (label, variant, tone) = match option.kind {
                        schema::PermissionOptionKind::AllowOnce => ("Allow", ButtonVariant::Default, ButtonTone::Default),
                        schema::PermissionOptionKind::AllowAlways => ("Always", ButtonVariant::Accent, ButtonTone::Default),
                        schema::PermissionOptionKind::RejectOnce => ("Deny", ButtonVariant::Ghost, ButtonTone::Danger),
                        schema::PermissionOptionKind::RejectAlways => ("Never", ButtonVariant::Ghost, ButtonTone::Danger),
                        _ => (option.name.as_str(), ButtonVariant::Ghost, ButtonTone::Default),
                    };
                    let id = option.option_id.clone();
                    let shortcut = match option.kind {
                        schema::PermissionOptionKind::AllowOnce => Some("↩"),
                        schema::PermissionOptionKind::AllowAlways => Some("⌘↩"),
                        schema::PermissionOptionKind::RejectOnce => Some("⎋"),
                        _ => None,
                    };
                    // `getOptionTooltip`: what the choice means, not the agent's own wording.
                    let tooltip = match option.kind {
                        schema::PermissionOptionKind::AllowOnce => "Allow once".to_string(),
                        schema::PermissionOptionKind::AllowAlways => "Always allow this request type".to_string(),
                        schema::PermissionOptionKind::RejectOnce => "Deny once".to_string(),
                        schema::PermissionOptionKind::RejectAlways => "Always deny this request type".to_string(),
                        _ => option.name.clone(),
                    };
                    let button = Button::new(("permission-option", index), label.to_string())
                        .variant(variant)
                        .tone(tone)
                        .size(ButtonSize::Small)
                        .tooltip(tooltip);
                    let button = match shortcut {
                        Some(shortcut) => button.shortcut(shortcut),
                        None => button,
                    };
                    button
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.answer_permission(id.clone(), cx)))
                        .into_any_element()
                })
                .collect()
        };
        let call = self.transcript.entries.iter().enumerate().rev().find_map(|(index, entry)| match entry {
            Entry::ToolCall(call) if call.id == permission.tool_call_id => Some((index, call)),
            _ => None,
        });
        // `createAcpDiffViewNode`: each file the call would change as its full diff.
        let diffs: Vec<AnyElement> = call
            .map(|(index, call)| {
                call.content
                    .iter()
                    .enumerate()
                    .filter_map(|(content_index, content)| match content {
                        ToolContent::Diff { path, old_text, new_text } => Some(self.render_diff(index, content_index, path, old_text.as_deref(), new_text, true, window, cx)),
                        _ => None,
                    })
                    .collect()
            })
            .unwrap_or_default();
        let locations = call.and_then(|(index, call)| crate::tool_locations::location_tree(&call.locations, self.info.cwd.as_deref()).map(|rows| self.render_location_tree(index, rows, cx)));
        let preview = call
            .and_then(|(_, call)| crate::permission_preview::preview(call, self.info.cwd.as_deref()))
            .or_else(|| locations.is_some().then(Default::default));
        let block = |text: String, mono: bool| {
            div()
                .w_full()
                .max_h(px(160.))
                .overflow_hidden()
                .px(px(10.))
                .py(metrics::space())
                .rounded(metrics::radius_md())
                .border_1()
                .border_color(colors.border)
                .bg(colors.raised)
                .text_size(typography::text_sm())
                .text_color(colors.muted_foreground)
                .when(mono, |this| this.font_family(typography::MONO_FONT))
                .child(text)
        };
        let preview = preview.map(|preview| {
            div()
                .id("permission-preview")
                .w_full()
                .max_h(px(288.))
                .overflow_y_scroll()
                .scrollbar(window, cx)
                .flex()
                .flex_col()
                .gap(metrics::space())
                .children(diffs)
                .children(preview.command.map(|command| block(command, true)))
                .children(preview.text.map(|text| block(text, false)))
                .children(preview.input_summary.map(|summary| block(summary, true)))
                .children(locations)
        });
        let bar = div()
            .w_full()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(metrics::space_md())
            .px(px(10.))
            .py(metrics::space())
            .rounded(metrics::radius_xl())
            .bg(colors.raised)
            .shadow(cx.theme().shadows.raised.clone())
            .text_size(typography::text_sm())
            .child(Icon::new(IconName::Key).size(IconSize::Small).color(colors.subtle_foreground))
            .child(
                // "Permission / what it would do", the summary in the mono face.
                div()
                    .flex_1()
                    .min_w(px(160.))
                    .flex()
                    .items_center()
                    .text_color(colors.foreground)
                    .child(div().flex_none().font_weight(typography::MEDIUM).text_color(colors.muted_foreground).child("Permission"))
                    .child(div().flex_none().px(metrics::space()).text_color(colors.subtle_foreground).child("/"))
                    .child(div().min_w_0().truncate().font_family(typography::MONO_FONT).child(if permission.title.is_empty() {
                        "The agent asks for permission".to_string()
                    } else {
                        permission.title.clone()
                    })),
            )
            .when(queued > 0, |this| this.child(ui::Badge::new(format!("+{queued}"))))
            .child(div().ml_auto().flex().flex_none().flex_wrap().justify_end().items_center().gap(metrics::space_sm()).children(options));
        Some(div().w_full().flex().flex_col().gap(metrics::space()).children(preview).child(bar).into_any_element())
    }

    /// An agent's `elicitation/create`: a form stepped through one field at a time, or a link to
    /// open. Decline lets the agent go on without an answer; Cancel abandons what it was doing.
    fn render_elicitation(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        use crate::elicitation::{Link, Mode, QuestionKind, TextKind};
        let queued = self.elicitations.len().checked_sub(1)?;
        let agent = self.agent_name();
        let colors = colors(cx);
        let pending = self.elicitations.front_mut()?;
        if let Mode::Form { questions, .. } = &pending.elicitation.mode
            && let Some(question) = questions.get(pending.step)
        {
            let wants_input = match &question.kind {
                QuestionKind::Choice { other_field, .. } => other_field.is_some(),
                _ => true,
            };
            if wants_input && !pending.inputs.contains_key(&question.name) {
                let text = pending.answers.get(&question.name).map(|answer| answer.text.clone()).unwrap_or_default();
                let placeholder = match &question.kind {
                    QuestionKind::Choice { .. } => "Something else",
                    QuestionKind::Number { .. } => "A number",
                    QuestionKind::Text { kind: TextKind::Email, .. } => "name@example.com",
                    QuestionKind::Text { kind: TextKind::Url, .. } => "https://",
                    QuestionKind::Text { kind: TextKind::Date, .. } => "YYYY-MM-DD",
                    QuestionKind::Text { kind: TextKind::DateTime, .. } => "YYYY-MM-DDTHH:MM",
                    QuestionKind::Text { .. } => "Your answer",
                };
                let masked = matches!(question.kind, QuestionKind::Text { kind: TextKind::Password, .. });
                let last = pending.step + 1 == questions.len();
                let input = cx.new(|cx| {
                    let mut input = ui::TextInput::new(window, cx).placeholder(placeholder);
                    if masked {
                        input = input.masked();
                    }
                    input.set_text(text, cx);
                    input
                });
                // The handler already holds the session; going through the entity again would
                // be updating it while it is being updated, which panics.
                cx.subscribe(&input, move |this, _, event: &ui::TextInputEvent, cx| {
                    if matches!(event, ui::TextInputEvent::Confirmed) {
                        if last {
                            this.answer_elicitation("accept", cx);
                        } else {
                            this.elicitation_step(true, false, cx);
                        }
                    }
                })
                .detach();
                pending.inputs.insert(question.name.clone(), input);
            }
        }
        let pending = self.elicitations.front()?;
        let ghost = |id: &'static str, label: &'static str, tooltip: &'static str, action: &'static str, tone: ButtonTone, cx: &mut Context<Self>| {
            Button::new(id, label)
                .variant(ButtonVariant::Ghost)
                .tone(tone)
                .size(ButtonSize::Small)
                .tooltip(tooltip)
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.answer_elicitation(action, cx)))
        };
        let header_icon = if matches!(pending.elicitation.mode, Mode::Url { .. }) { IconName::Link } else { IconName::Question };
        let mut header = div()
            .flex()
            .items_start()
            .gap(metrics::space_md())
            .child(div().pt(metrics::space_xs()).child(Icon::new(header_icon).size(IconSize::Small).color(colors.subtle_foreground)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(metrics::space_xs())
                    .child(div().text_size(typography::text_caption()).text_color(colors.subtle_foreground).child(if matches!(pending.elicitation.mode, Mode::Url { .. }) {
                        format!("{agent} asks you to open a link")
                    } else {
                        format!("{agent} is asking")
                    }))
                    .child(div().text_color(colors.foreground).child(pending.elicitation.message.clone())),
            )
            .when(queued > 0, |this| this.child(div().flex_none().text_color(colors.subtle_foreground).child(format!("+{queued}"))));
        let mut body: Vec<AnyElement> = Vec::new();
        match &pending.elicitation.mode {
            Mode::Url { url, link, .. } => {
                if pending.waiting {
                    header = header.child(
                        Button::new("elicitation-dismiss", "Dismiss")
                            .variant(ButtonVariant::Ghost)
                            .size(ButtonSize::Small)
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.dismiss_elicitation(cx))),
                    );
                } else {
                    header = header
                        .child(ghost("elicitation-decline", "Decline", "Don't open it; the agent continues without it", "decline", ButtonTone::Default, cx))
                        .child(ghost("elicitation-cancel", "Cancel", "Cancel what the agent was doing", "cancel", ButtonTone::Danger, cx));
                }
                match link {
                    Link::Openable { host, insecure, punycode, .. } => {
                        body.push(
                            div()
                                .flex()
                                .flex_col()
                                .gap(metrics::space_xs())
                                .child(div().font_weight(FontWeight::MEDIUM).text_color(colors.foreground).child(host.clone()))
                                .child(div().text_size(typography::text_caption()).text_color(colors.muted_foreground).child(url.clone()))
                                .into_any_element(),
                        );
                        if *punycode {
                            body.push(
                                div()
                                    .text_color(colors.warning)
                                    .child("This address uses international characters that can imitate a familiar site. Check it before signing in.")
                                    .into_any_element(),
                            );
                        }
                        if *insecure {
                            body.push(
                                div()
                                    .text_color(colors.warning)
                                    .child("This link is not encrypted (http). Anything you type there can be read on the way.")
                                    .into_any_element(),
                            );
                        }
                        let label = if pending.waiting { "Open again" } else { "Open in browser" };
                        body.push(
                            div()
                                .flex()
                                .items_center()
                                .gap(metrics::space_md())
                                .when(pending.waiting, |this| {
                                    this.child(div().flex_1().text_color(colors.muted_foreground).child("Waiting for the agent to hear back…"))
                                })
                                .when(!pending.waiting, |this| this.child(div().flex_1()))
                                .child(
                                    Button::new("elicitation-open", label)
                                        .variant(if pending.waiting { ButtonVariant::Default } else { ButtonVariant::Accent })
                                        .size(ButtonSize::Small)
                                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.open_elicitation_link(cx))),
                                )
                                .into_any_element(),
                        );
                    }
                    Link::Refused(reason) => {
                        body.push(div().text_size(typography::text_caption()).text_color(colors.muted_foreground).child(url.clone()).into_any_element());
                        body.push(ui::ErrorText::new(reason.clone()).into_any_element());
                    }
                }
            }
            Mode::Form { title, description, questions, unanswerable } => {
                header = header
                    .child(ghost("elicitation-decline", "Decline", "Don't answer; the agent continues without it", "decline", ButtonTone::Default, cx))
                    .child(ghost("elicitation-cancel", "Cancel", "Cancel what the agent was doing", "cancel", ButtonTone::Danger, cx));
                if title.is_some() || description.is_some() {
                    body.push(
                        div()
                            .flex()
                            .flex_col()
                            .gap(metrics::space_xs())
                            .children(title.clone().map(|title| div().font_weight(FontWeight::MEDIUM).text_color(colors.foreground).child(title)))
                            .children(description.clone().map(|description| div().text_color(colors.muted_foreground).child(description)))
                            .into_any_element(),
                    );
                }
                if *unanswerable {
                    body.push(
                        div()
                            .text_color(colors.muted_foreground)
                            .child("This asks for something Athas can't show yet. Decline to let the agent continue without it.")
                            .into_any_element(),
                    );
                } else if let Some(question) = questions.get(pending.step) {
                    let step = pending.step;
                    let total = questions.len();
                    let answer = pending.answers.get(&question.name).cloned().unwrap_or_default();
                    body.push(
                        div()
                            .flex()
                            .items_baseline()
                            .gap(metrics::space())
                            // The prompt is a sentence, not a name: let it shrink below its
                            // longest line so it wraps instead of painting past the card.
                            .child(
                                div()
                                    .min_w_0()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(colors.foreground)
                                    .child(question.title.clone()),
                            )
                            .when(!question.required, |this| {
                                this.child(
                                    div()
                                        .flex_none()
                                        .text_size(typography::text_caption())
                                        .text_color(colors.subtle_foreground)
                                        .child("Optional"),
                                )
                            })
                            .when(total > 1, |this| {
                                this.child(div().flex_1()).child(
                                    div()
                                        .flex_none()
                                        .text_size(typography::text_caption())
                                        .text_color(colors.subtle_foreground)
                                        .child(format!("{} of {total}", step + 1)),
                                )
                            })
                            .into_any_element(),
                    );
                    if let Some(description) = &question.description {
                        body.push(div().text_color(colors.muted_foreground).child(description.clone()).into_any_element());
                    }
                    if let QuestionKind::Choice { options, multiple, .. } = &question.kind {
                        let rows = options.iter().enumerate().map(|(index, option)| {
                            let chosen = answer.chosen.contains(&option.value);
                            let name = question.name.clone();
                            let value = option.value.clone();
                            let mark = match (*multiple, chosen) {
                                (true, true) => IconName::Check,
                                (true, false) => IconName::Square,
                                (false, true) => IconName::CircleDot,
                                (false, false) => IconName::CircleDotted,
                            };
                            div()
                                .id(("elicitation-option", index))
                                .flex()
                                .items_start()
                                .gap(metrics::space_md())
                                .px(metrics::space_md())
                                .py(metrics::space_sm())
                                .rounded(metrics::radius_md())
                                .when(chosen, |this| this.bg(colors.selected))
                                .hover(|this| this.bg(colors.accent))
                                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.choose_elicitation_option(&name, &value, cx)))
                                .child(div().pt(metrics::space_xs()).child(Icon::new(mark).size(IconSize::Small).color(if chosen { colors.primary } else { colors.subtle_foreground })))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .flex()
                                        .flex_col()
                                        .gap(metrics::space_xs())
                                        .child(div().text_color(colors.foreground).child(option.label.clone()))
                                        .children(option.description.clone().map(|text| div().text_size(typography::text_caption()).text_color(colors.muted_foreground).child(text)))
                                        .children(option.preview.clone().map(|preview| {
                                            div()
                                                .mt(metrics::space_xs())
                                                .px(metrics::space())
                                                .py(metrics::space_sm())
                                                .rounded(metrics::radius_md())
                                                .bg(colors.background)
                                                .font_family(typography::MONO_FONT)
                                                .text_size(typography::text_caption())
                                                .child(preview)
                                        })),
                                )
                        });
                        body.push(div().flex().flex_col().gap(metrics::space_xs()).children(rows).into_any_element());
                    }
                    if let Some(input) = pending.inputs.get(&question.name) {
                        body.push(input.clone().into_any_element());
                    }
                    if let Some(error) = &pending.error {
                        body.push(ui::ErrorText::new(error.clone()).into_any_element());
                    }
                    let last = step + 1 == total;
                    body.push(
                        div()
                            .flex()
                            .items_center()
                            .gap(metrics::space_sm())
                            .child(div().flex_1())
                            .when(step > 0, |this| {
                                this.child(
                                    Button::new("elicitation-previous", "Back")
                                        .variant(ButtonVariant::Ghost)
                                        .size(ButtonSize::Small)
                                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.elicitation_step(false, false, cx))),
                                )
                            })
                            .when(!question.required && !last, |this| {
                                this.child(
                                    Button::new("elicitation-skip", "Skip")
                                        .variant(ButtonVariant::Ghost)
                                        .size(ButtonSize::Small)
                                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.elicitation_step(true, true, cx))),
                                )
                            })
                            .child(if last {
                                Button::new("elicitation-submit", "Send answer")
                                    .variant(ButtonVariant::Accent)
                                    .size(ButtonSize::Small)
                                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.answer_elicitation("accept", cx)))
                            } else {
                                Button::new("elicitation-next", "Next")
                                    .variant(ButtonVariant::Accent)
                                    .size(ButtonSize::Small)
                                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.elicitation_step(true, false, cx)))
                            })
                            .into_any_element(),
                    );
                } else {
                    body.push(
                        div()
                            .flex()
                            .justify_end()
                            .child(
                                Button::new("elicitation-continue", "Continue")
                                    .variant(ButtonVariant::Accent)
                                    .size(ButtonSize::Small)
                                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.answer_elicitation("accept", cx))),
                            )
                            .into_any_element(),
                    );
                }
            }
        }
        Some(
            div()
                .w_full()
                .flex()
                .flex_col()
                .gap(metrics::space_lg())
                .p(px(10.))
                .rounded(metrics::radius_xl())
                .bg(colors.raised)
                .shadow(cx.theme().shadows.raised.clone())
                .text_size(typography::text_sm())
                .child(header)
                .children(body)
                .into_any_element(),
        )
    }

    /// Quotes do not fit a chip. A chip is a name -- a file, a folder, a diff -- and a quote is
    /// the passage itself; truncated to 180px it says nothing about which part of the answer the
    /// prompt is about. They sit above the chips as what they are: the passage behind its rule,
    /// the reply under it.
    fn render_quote_attachments(&self, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let colors = colors(cx);
        self.attachments
            .iter()
            .enumerate()
            .filter_map(|(index, attachment)| {
                let crate::mentions::Attachment::Context { reference: crate::context_refs::ContextRef::Quote { text, reply }, .. } = attachment else {
                    return None;
                };
                let indices = vec![index];
                Some(
                    div()
                        .id(SharedString::from(format!("quote-attachment-{index}")))
                        .flex()
                        .items_start()
                        .gap(metrics::space())
                        .w_full()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap(metrics::space_sm())
                                .child(crate::quote::quote_block(text, ui::Plane::Content, window, cx))
                                .when(!reply.trim().is_empty(), |this| {
                                    this.child(div().text_size(typography::text_sm()).line_height(gpui::relative(typography::LEADING_ROW)).text_color(colors.foreground).child(reply.trim().to_string()))
                                }),
                        )
                        .child(
                            Button::icon(SharedString::from(format!("remove-quote-{index}")), IconName::X)
                                .variant(ButtonVariant::Ghost)
                                .size(ButtonSize::XSmall)
                                .tooltip("Remove quote from context")
                                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                    cx.stop_propagation();
                                    this.remove_attachments(&indices, cx);
                                })),
                        ),
                )
                // A quote arrives as its own card: it is the answer to a selection the user just
                // made, and it lands rather than blinking into the box.
                .map(|quote| ui::enter(("quote-attachment", index), quote))
            })
            .collect()
    }

    /// The attachments summed up by kind; a group opens on its items, each removable
    /// (`ComposerAttachments`).
    /// The composer's attachments. A handful show one chip each — its icon, its name and a way to
    /// take it off — because "2 files" never said *which* files; past that they fall back to a chip
    /// per kind that opens on its items.
    fn render_attachment_groups(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        use crate::attachment_groups;
        let mut groups = attachment_groups::groups(&self.attachments);
        // `render_quote_attachments` has already drawn these in full.
        groups.retain(|group| group.kind != attachment_groups::Kind::Quotes);
        if groups.is_empty() {
            return None;
        }
        let colors = colors(cx);
        let items: Vec<(attachment_groups::Kind, Vec<usize>)> =
            groups.iter().flat_map(|group| group.items.iter().map(|indices| (group.kind, indices.clone()))).collect();
        let every: Vec<usize> = groups.iter().flat_map(|group| group.items.iter().flatten().copied()).collect();
        let clear_all = (items.len() > 1).then(|| {
            Button::new("clear-attachments", "Clear all")
                .variant(ButtonVariant::Ghost)
                .size(ButtonSize::XSmall)
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    let every = every.clone();
                    this.remove_attachments(&every, cx);
                    this.open_attachment_group = None;
                }))
        });

        // Few enough to name: a chip each.
        if items.len() <= ATTACHMENT_CHIPS {
            let mut chips: Vec<AnyElement> = Vec::new();
            for (position, (kind, indices)) in items.iter().enumerate() {
                if let Some(chip) = self.render_attachment_chip(position, *kind, indices, &colors, cx) {
                    chips.push(chip);
                }
            }
            return Some(div().flex().flex_wrap().items_center().gap(metrics::space_sm()).children(chips).children(clear_all).into_any_element());
        }

        let open = self.open_attachment_group.and_then(|kind| groups.iter().find(|group| group.kind == kind)).cloned();
        let open_kind = open.as_ref().map(|group| group.kind);
        // Collected before the panel asks for `cx` again. A group of one names what it holds:
        // "1 folder" says less than "ui/".
        let mut chips: Vec<AnyElement> = Vec::new();
        for (position, group) in groups.iter().enumerate() {
            let kind = group.kind;
            if let [indices] = group.items.as_slice()
                && let Some(chip) = self.render_attachment_chip(position, kind, indices, &colors, cx)
            {
                chips.push(chip);
                continue;
            }
            let active = open_kind == Some(kind);
            chips.push(
                div()
                    .id(SharedString::from(format!("attachment-group-{kind:?}")))
                    .flex()
                    .items_center()
                    .gap(metrics::space_sm())
                    .h(px(22.))
                    .px(metrics::space())
                    .rounded(metrics::radius_md())
                    .text_size(typography::text_sm())
                    .text_color(if active { colors.foreground } else { colors.muted_foreground })
                    .when(active, |this| this.bg(colors.selected))
                    .hover(|style| style.bg(colors.accent).text_color(colors.foreground))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.open_attachment_group = if this.open_attachment_group == Some(kind) { None } else { Some(kind) };
                        cx.notify();
                    }))
                    .child(Icon::new(attachment_kind_icon(kind)).size(IconSize::XSmall))
                    .child(div().text_color(colors.foreground).child(group.items.len().to_string()))
                    .child(group.noun)
                    .child(Icon::new(if active { IconName::ChevronUp } else { IconName::ChevronDown }).size(IconSize::XSmall).color(colors.subtle_foreground))
                    .into_any_element(),
            );
        }
        let panel = open.map(|group| {
            let kind = group.kind;
            let all: Vec<usize> = group.items.iter().flatten().copied().collect();
            let mut rows: Vec<AnyElement> = Vec::new();
            for (position, indices) in group.items.iter().enumerate() {
                if let Some(row) = self.render_attachment_row(position, kind, indices, &colors, cx) {
                    rows.push(row);
                }
            }
            div()
                .flex()
                .flex_col()
                .gap(px(1.))
                .p(metrics::space_sm())
                .rounded(metrics::radius_md())
                .bg(colors.surface)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .pl(metrics::space_sm())
                        .child(div().text_size(typography::text_sm()).font_weight(typography::MEDIUM).text_color(colors.foreground).child(group.label.clone()))
                        .child(
                            Button::new("clear-attachment-group", "Clear")
                                .variant(ButtonVariant::Ghost)
                                .size(ButtonSize::XSmall)
                                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                    this.remove_attachments(&all, cx);
                                    this.open_attachment_group = None;
                                })),
                        ),
                )
                .child(div().id("attachment-group-items").flex().flex_col().gap(px(1.)).max_h(px(256.)).overflow_y_scroll().scrollbar_on(ui::Plane::Overlay, window, cx).children(rows))
        });
        Some(
            div()
                .flex()
                .flex_col()
                .gap(metrics::space_sm())
                .children(panel)
                .child(div().flex().flex_wrap().items_center().gap(metrics::space_sm()).children(chips).children(clear_all))
                .into_any_element(),
        )
    }

    /// The picture an attachment opens, when it is a pasted image: a chip of it is 16 pixels
    /// wide, which is nothing to look at.
    fn attachment_image(&self, attachment: &Attachment) -> Option<(String, std::sync::Arc<gpui::Image>)> {
        let Attachment::Image { name, media_type, data } = attachment else { return None };
        let image = self.thumbnail(&crate::thread::MessageImage { media_type: media_type.clone(), data: data.clone() })?;
        Some((name.clone(), image))
    }

    /// One attachment as a chip: what it is, and an × that takes it off. Files and tabs open on a
    /// click, as their chips do in a sent prompt.
    fn render_attachment_chip(
        &self,
        position: usize,
        kind: crate::attachment_groups::Kind,
        indices: &[usize],
        colors: &theme::ThemeColors,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let attachment = self.attachments.get(*indices.first()?)?;
        let (name, description) = attachment_description(attachment, self.info.cwd.as_deref());
        let leading = self.attachment_media(attachment, kind, px(16.), colors, cx);
        let open = attachment_target(attachment);
        let indices = indices.to_vec();
        let tooltip = if description.is_empty() || description == name { name.clone() } else { format!("{name} — {description}") };
        let remove_label = format!("Remove {name} from context");
        Some(
            div()
                .id(SharedString::from(format!("attachment-chip-{position}")))
                .when_some(attachment_drag(attachment), |row, drag| row.on_drag(drag, ui::DraggedEntry::preview))
                .when_some(attachment_resource(attachment), |row, drag| row.on_drag(drag, |drag, _, _, cx| drag.preview(cx)))
                .flex()
                .items_center()
                .gap(metrics::space_sm())
                .h(px(22.))
                .pl(metrics::space())
                .pr(metrics::space_xs())
                .rounded(metrics::radius_md())
                .bg(colors.accent)
                .text_size(typography::text_sm())
                .text_color(colors.foreground)
                .tooltip(ui::Tooltip::text(tooltip))
                .child(leading)
                .child(div().max_w(px(180.)).min_w_0().truncate().child(name))
                .child(
                    Button::icon(SharedString::from(format!("remove-attachment-chip-{position}")), IconName::X)
                        .variant(ButtonVariant::Ghost)
                        .size(ButtonSize::XSmall)
                        .tooltip(remove_label)
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            cx.stop_propagation();
                            this.remove_attachments(&indices, cx);
                        })),
                )
                .when_some(open, |this, open| this.cursor_pointer().on_click(move |_: &ClickEvent, _, cx| open(cx)))
                .when_some(self.attachment_image(attachment), |this, (name, image)| {
                    this.cursor_pointer().on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.open_image_preview(name.clone(), image.clone(), cx)))
                })
                .into_any_element(),
        )
    }

    /// One attachment as a row of an open group.
    fn render_attachment_row(
        &self,
        position: usize,
        kind: crate::attachment_groups::Kind,
        indices: &[usize],
        colors: &theme::ThemeColors,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let attachment = self.attachments.get(*indices.first()?)?;
        let (name, description) = attachment_description(attachment, self.info.cwd.as_deref());
        let media = self.attachment_media(attachment, kind, px(20.), colors, cx);
        let open = attachment_target(attachment);
        let indices = indices.to_vec();
        let remove_label = format!("Remove {name} from context");
        Some(
            div()
                .id(SharedString::from(format!("attachment-row-{position}")))
                .when_some(attachment_drag(attachment), |row, drag| row.on_drag(drag, ui::DraggedEntry::preview))
                .when_some(attachment_resource(attachment), |row, drag| row.on_drag(drag, |drag, _, _, cx| drag.preview(cx)))
                .flex()
                .items_center()
                .gap(metrics::space_md())
                .px(metrics::space_sm())
                .py(metrics::space_xs())
                .rounded(metrics::radius_md())
                .hover(|style| style.bg(colors.accent))
                .child(media)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .child(div().truncate().text_size(typography::text_sm()).text_color(colors.foreground).child(name.clone()))
                        .children((!description.is_empty() && description != name).then(|| {
                            div().truncate().text_size(typography::text_caption()).text_color(colors.subtle_foreground).child(description)
                        })),
                )
                .child(
                    Button::icon(SharedString::from(format!("remove-attachment-{position}")), IconName::X)
                        .variant(ButtonVariant::Ghost)
                        .size(ButtonSize::XSmall)
                        .tooltip(remove_label)
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            cx.stop_propagation();
                            this.remove_attachments(&indices, cx);
                        })),
                )
                .when_some(open, |this, open| this.cursor_pointer().on_click(move |_: &ClickEvent, _, cx| open(cx)))
                .when_some(self.attachment_image(attachment), |this, (name, image)| {
                    this.cursor_pointer().on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.open_image_preview(name.clone(), image.clone(), cx)))
                })
                .into_any_element(),
        )
    }

    /// An attachment's picture: a pasted image shows itself, a file takes the icon theme's icon,
    /// anything else its kind's.
    fn attachment_media(&self, attachment: &Attachment, kind: crate::attachment_groups::Kind, size: gpui::Pixels, colors: &theme::ThemeColors, cx: &App) -> AnyElement {
        if let Attachment::Image { media_type, data, .. } = attachment
            && let Some(image) = self.thumbnail(&crate::thread::MessageImage { media_type: media_type.clone(), data: data.clone() })
        {
            return div()
                .size(size)
                .flex_none()
                .overflow_hidden()
                .rounded(metrics::radius())
                .child(gpui::img(image).size_full().object_fit(gpui::ObjectFit::Cover))
                .into_any_element();
        }
        extensions::file_icon(&attachment.label(), size * 0.75, cx)
            .unwrap_or_else(|| Icon::new(attachment_kind_icon(kind)).size(IconSize::XSmall).color(colors.subtle_foreground).into_any_element())
    }

    fn render_composer(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let colors = colors(cx);
        let running = self.is_running();
        let has_text = !self.composer.read(cx).text().trim().is_empty();
        let terminal_command = crate::user_command::composer_command(self.composer.read(cx).text()).map(str::to_string);
        let terminal_mode = terminal_command.is_some();
        let terminal_enabled = terminal_enabled(cx);
        let has_content = self.pending_images.is_none() && (has_text || !self.attachments.is_empty());
        let send_button = |tooltip: &'static str, cx: &mut Context<Self>| {
            Button::icon("send-prompt", IconName::ArrowUp)
                .variant(ButtonVariant::Accent)
                .size(ButtonSize::Small)
                .disabled(!has_content)
                .tooltip(tooltip)
                .shortcut("↩")
                .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.submit(window, cx)))
        };
        // `sendControls`: Run command for a `!command`; while a turn runs, Interrupt and send now
        // and Send after current response beside Stop once something is typed; otherwise Send.
        let send: Vec<Button> = if terminal_mode {
            vec![
                Button::icon("send-prompt", IconName::Play)
                    .variant(ButtonVariant::Accent)
                    .size(ButtonSize::Small)
                    .disabled(self.pending_images.is_some() || !terminal_enabled || terminal_command.as_deref().is_none_or(str::is_empty))
                    .tooltip("Run command")
                    .shortcut("↩")
                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.submit(window, cx))),
            ]
        } else if running || (self.user_command_running() && !has_text) {
            let mut buttons = Vec::new();
            if has_content && running {
                buttons.push(
                    Button::icon("interrupt-send", IconName::Bolt)
                        .variant(ButtonVariant::Ghost)
                        .size(ButtonSize::Small)
                        .tooltip("Interrupt and send now")
                        .shortcut("⌘↩")
                        .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.submit_now(window, cx))),
                );
                buttons.push(send_button("Send after current response", cx).variant(ButtonVariant::Ghost).tone(ButtonTone::Accent));
            }
            buttons.push(
                Button::icon("stop-turn", IconName::Stop)
                    .variant(ButtonVariant::Default)
                    .size(ButtonSize::Small)
                    .tooltip("Stop generation")
                    .shortcut("⎋")
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.stop(cx))),
            );
            buttons
        } else {
            vec![send_button("Send message", cx)]
        };
        // The controls that live on the typing line: attachments lead it, voice and send close
        // it. Everything that picks *how* the prompt runs sits under the box instead.
        let add_context: Option<AnyElement> = (!terminal_mode).then(|| {
            Button::icon("add-context", IconName::Plus)
                .variant(ButtonVariant::Ghost)
                .size(ButtonSize::Small)
                .tooltip("Add context")
                .on_click(cx.listener(|this, event: &ClickEvent, window, cx| this.open_add_context_menu(event, window, cx)))
                .into_any_element()
        });
        let voice: Option<AnyElement> = (cfg!(target_os = "macos") && !terminal_mode).then(|| {
            let supported = crate::voice::supported();
            let listening = self.voice.as_ref().is_some_and(|voice| voice.is_listening());
            let tooltip = if !supported {
                "Voice input is unavailable in macOS development builds. Use a packaged build.".to_string()
            } else if listening {
                self.voice.as_ref().map(|voice| voice.interim.clone()).filter(|interim| !interim.is_empty()).unwrap_or_else(|| "Stop voice input".into())
            } else {
                "Start voice input".into()
            };
            Button::icon("voice-input", IconName::Microphone)
                .variant(ButtonVariant::Ghost)
                .tone(if listening { ButtonTone::Accent } else { ButtonTone::Default })
                .size(ButtonSize::Small)
                .active(listening)
                .disabled(!supported)
                .tooltip(tooltip)
                .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.toggle_voice(window, cx)))
                .into_any_element()
        });
        let composer = self.composer.clone();
        let quotes = self.render_quote_attachments(window, cx);
        let attachments = arriving("attachments", self.render_attachment_groups(window, cx));
        let composer_box = div()
            .id("composer-box")
            .on_drop(cx.listener(|this, drag: &crate::DraggedTab, _, cx| this.attach_tab_drop(drag, cx)))
            .group("composer-box")
            .relative()
            .w_full()
            .flex()
            .flex_col()
            .gap(metrics::space())
            .p(metrics::space())
            .rounded(metrics::radius_2xl())
            .bg(colors.raised)
            .shadow(cx.theme().shadows.raised.clone())
            .cursor_text()
            .drag_over::<ExternalPaths>(move |style, _, _, _| style.border_1().border_color(colors.primary))
            .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| this.attach_paths(paths.paths().to_vec(), cx)))
            .drag_over::<ui::DraggedResource>(move |style, _, _, _| style.border_1().border_color(colors.primary))
            .on_drop(cx.listener(|this, resource: &ui::DraggedResource, _, cx| this.attach_dragged_resource(resource, cx)))
            .drag_over::<file_tree::DraggedEntry>(move |style, _, _, _| style.border_1().border_color(colors.primary))
            .on_drop(cx.listener(|this, entry: &file_tree::DraggedEntry, _, cx| this.attach_dragged_entry(entry, cx)))
            .on_mouse_down(MouseButton::Left, move |_, window, cx| composer.update(cx, |composer, cx| composer.focus(window, cx)))
            .when(!terminal_mode, |this| this.children(quotes).children(attachments))
            .when(terminal_mode, |this| {
                // The Terminal badge and the folder the command runs in.
                let folder = self.info.cwd.as_ref().and_then(|cwd| cwd.file_name()).map(|name| name.to_string_lossy().into_owned());
                let title = self.info.cwd.as_ref().map(|cwd| cwd.display().to_string()).unwrap_or_default();
                this.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(metrics::space())
                        .min_w_0()
                        .child(ui::Badge::new("Terminal").icon(IconName::Terminal).tone(ui::Tone::Accent))
                        .child(
                            div()
                                .id("terminal-folder")
                                .min_w_0()
                                .truncate()
                                .text_size(typography::text_sm())
                                .text_color(colors.muted_foreground)
                                .when(!title.is_empty(), |this| {
                                    let title: SharedString = title.into();
                                    this.anchored_tooltip(move || ui::Tooltip::new(title.clone()))
                                })
                                .child(folder.unwrap_or_else(|| "Default directory".into())),
                        ),
                )
            })
            .when(self.pending_images.is_some(), |this| {
                this.child(ui::Spinner::new("prepare-image").label("Preparing image").show_label().compact())
            })
            .when_some(self.input_notice.clone(), |this, notice| {
                this.child(div().text_size(typography::text_caption()).text_color(colors.warning).child(notice))
            })
            // One line to type on: the attachment control, the text, and the controls that send
            // it. The model and where it runs sit under the box, off the typing line.
            .child(
                div()
                    .flex()
                    .items_end()
                    .gap(metrics::space_sm())
                    .child(div().flex().flex_none().items_center().cursor_default().children(add_context))
                    // The text box starts exactly one control tall and centres its line in it, so
                    // a one-line prompt sits level with the buttons beside it; past one line it
                    // grows and `items_end` keeps the buttons on the last line.
                    .child(div().flex_1().min_w_0().flex().flex_col().justify_center().min_h(ui::metrics::chrome_control()).child(self.composer.clone()))
                    .child(div().flex().flex_none().items_center().gap(metrics::space_xs()).cursor_default().children(voice).children(send)),
            )
            .when(terminal_mode, |this| {
                // The terminal toolbar: how to run, or that Terminal is off, and Back to chat.
                this.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(metrics::space_xs())
                        .cursor_default()
                        .child(
                            div()
                                .px(metrics::space())
                                .min_w_0()
                                .truncate()
                                .text_size(typography::text_sm())
                                .text_color(colors.muted_foreground)
                                .child(if terminal_enabled { "Enter to run · Output appears in chat" } else { "Enable Terminal in Settings to run commands" }),
                        )
                        .child(div().flex_1())
                        .child(
                            Button::new("back-to-chat", "Back to chat")
                                .variant(ButtonVariant::Ghost)
                                .size(ButtonSize::XSmall)
                                .tooltip("Back to chat")
                                .shortcut("⎋")
                                .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.leave_terminal_mode(window, cx))),
                        ),
                )
            })
            .child(
                // `ComposerDropHint`: covers the box while something droppable is over it.
                div()
                    .absolute()
                    .inset_0()
                    .rounded(metrics::radius_2xl())
                    .bg(colors.primary_soft)
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(metrics::space())
                    .text_size(typography::text_sm())
                    .font_weight(typography::MEDIUM)
                    .text_color(colors.primary)
                    .invisible()
                    .drag_over::<ExternalPaths>(|style, _, _, _| style)
                    .drag_over::<crate::DraggedTab>(|style, drag, _, _| if drag.attachable() { style.visible() } else { style })
                    .group_drag_over::<ui::DraggedSelection>("composer-box", |style| style.visible())
                    .group_drag_over::<ExternalPaths>("composer-box", |style| style.visible())
                    .group_drag_over::<ui::DraggedResource>("composer-box", |style| style.visible())
                    .group_drag_over::<file_tree::DraggedEntry>("composer-box", |style| style.visible())
                    .child(Icon::new(IconName::FilePlus).size(IconSize::Small).color(colors.primary))
                    .child("Drop to add as context"),
            );
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(metrics::space())
            .when(!terminal_mode, |this| {
                this.children(arriving("completion", self.render_completion(cx)))
                    .children(arriving("composer-notice", self.render_composer_notice(cx)))
                    .children(arriving("queue", self.render_queue(cx)))
            })
            .child(composer_box)
            .when(!terminal_mode, |this| {
                this.child(
                    div().flex().items_center().gap(metrics::space_sm()).px(metrics::space_xs())
                        .child(div().flex_1().min_w_0().flex().flex_wrap().items_center().gap(metrics::space_xs())
                            .child(self.agent_picker(cx))
                            .children(self.environment_picker(cx))
                            .children(self.agent_update_button(cx)))
                        .children(self.usage_button.as_ref().map(|render| render(&self.info.agent, cx))),
                )
            })
            .into_any_element()
    }

    /// The `@` and `/` menu, above the composer.
    fn render_completion(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let completion = self.completion.as_ref()?;
        let colors = colors(cx);
        let root = self.info.cwd.clone();
        let rows = completion.items.iter().enumerate().map(|(index, item)| {
            let selected = index == completion.selected;
            let mut badge = None;
            let (icon, label, detail) = match item {
                CompletionItem::File { relative, group, .. } => {
                    let name = relative.rsplit('/').next().unwrap_or(relative).to_string();
                    let folder = relative.strip_suffix(&name).unwrap_or_default().trim_end_matches('/').to_string();
                    badge = match group {
                        FileGroup::Open => Some(div().child("open").into_any_element()),
                        FileGroup::Recent => Some(Icon::new(IconName::Clock).size(IconSize::XSmall).color(colors.muted_foreground).into_any_element()),
                        FileGroup::Files => None,
                    };
                    (IconName::File, name, folder)
                }
                CompletionItem::Session { title, .. } => (IconName::ChatBubbleText, title.clone(), "Session".to_string()),
                CompletionItem::Command { name, description, hint } => {
                    let detail = match hint {
                        Some(hint) if description.is_empty() => hint.clone(),
                        _ => description.clone(),
                    };
                    (IconName::Terminal, format!("/{name}"), detail)
                }
                CompletionItem::Skill { command, description, .. } => {
                    let detail = if description.is_empty() { "Skill".to_string() } else { format!("Skill · {description}") };
                    (IconName::BookOpen, format!("/{command}"), detail)
                }
                CompletionItem::Action { name, description, action } => {
                    let icon = match action {
                        ComposerAction::Mode(_) => IconName::Sliders,
                        ComposerAction::Review => IconName::GitDiff,
                        ComposerAction::New => IconName::Plus,
                        ComposerAction::Compact => IconName::ArrowsIn,
                        ComposerAction::Clear => IconName::Broom,
                    };
                    (icon, format!("/{name}"), description.clone())
                }
            };
            let heading = match item {
                CompletionItem::File { group, .. } if index == 0 || !matches!(&completion.items[index - 1], CompletionItem::File { group: previous, .. } if previous == group) => group.heading(),
                _ => None,
            };
            let row = div()
                .id(("completion", index))
                .flex()
                .items_center()
                .gap(metrics::space_md())
                .h(ui::metrics::list_row())
                .px(metrics::space_md())
                .rounded(metrics::radius_md())
                .when(selected, |this| this.bg(colors.selected))
                .when(!selected, |this| this.hover(|style| style.bg(colors.accent)))
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.accept_completion(index, cx)))
                .child(match item {
                    CompletionItem::File { .. } => extensions::file_icon(&label, px(14.), cx)
                        .unwrap_or_else(|| Icon::new(icon).size(IconSize::Small).color(if selected { colors.foreground } else { colors.subtle_foreground }).into_any_element()),
                    _ => Icon::new(icon).size(IconSize::Small).color(if selected { colors.foreground } else { colors.subtle_foreground }).into_any_element(),
                })
                .child(div().flex_none().max_w(px(260.)).truncate().text_color(colors.foreground).child(label))
                .child(div().flex_1().min_w_0().truncate().text_color(colors.subtle_foreground).child(detail))
                .when_some(badge, |this, badge| {
                    this.child(
                        div().flex_none().px(metrics::space_sm()).rounded(metrics::radius()).bg(colors.accent).text_size(typography::text_caption()).text_color(colors.muted_foreground).child(badge),
                    )
                });
            div()
                .flex()
                .flex_col()
                .gap(px(1.))
                .when_some(heading, |this, heading| {
                    this.child(div().flex().items_center().h(px(22.)).px(metrics::space_md()).font_weight(typography::MEDIUM).text_color(colors.subtle_foreground).child(heading))
                })
                .child(row)
        });
        let title = match completion.trigger {
            Trigger::Mention { .. } if root.is_some() => "Files and sessions",
            Trigger::Mention { .. } => "Sessions",
            Trigger::Slash { .. } => "Commands",
        };
        Some(
            div()
                .id("composer-completion")
                .w_full()
                .flex()
                .flex_col()
                .gap(px(1.))
                .p(metrics::space_sm())
                .rounded(metrics::radius_xl())
                .bg(colors.overlay)
                .shadow(cx.theme().shadows.raised.clone())
                .text_size(typography::text_sm())
                .child(
                    div()
                        .flex()
                        .items_center()
                        .h(px(22.))
                        .px(metrics::space_md())
                        .text_size(typography::text_caption())
                        .text_color(colors.subtle_foreground)
                        .child(title)
                        .child(div().flex_1())
                        .child("↑↓ to move · ↩ to pick · esc to close"),
                )
                .children(rows)
                .into_any_element(),
        )
    }

    /// Prompts waiting for the running turn, with a way to drop each.
    fn render_queue(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.queue.is_empty() {
            return None;
        }
        let colors = colors(cx);
        let running = self.is_running();
        let count = self.queue.len();
        let rows = self.queue.iter().enumerate().map(|(index, queued)| {
            let text = queued.text.lines().next().unwrap_or_default().to_string();
            let extra = if queued.attachments.is_empty() { String::new() } else { format!(" +{}", queued.attachments.len()) };
            let editing = self.queued_edit.as_ref().filter(|edit| edit.id == queued.id).map(|edit| edit.input.clone());
            let action = |id: &'static str, icon: IconName, tooltip: &'static str| {
                Button::icon((id, index), icon).variant(ButtonVariant::Ghost).size(ButtonSize::XSmall).tooltip(tooltip)
            };
            let actions = if editing.is_some() {
                div()
                    .flex()
                    .flex_none()
                    .child(action("save-queued", IconName::Check, "Save queued message").shortcut("enter").on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.finish_queued_edit(true, cx))))
                    .child(action("cancel-queued", IconName::X, "Cancel editing").shortcut("escape").on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.finish_queued_edit(false, cx))))
            } else {
                div()
                    .flex()
                    .flex_none()
                    .child(action("send-queued-now", IconName::Bolt, "Send now").tone(ButtonTone::Accent).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.send_queued_now(index, cx))))
                    .when(count > 1, |this| {
                        this.child(action("queued-earlier", IconName::ArrowUp, "Move earlier").disabled(index == 0).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.move_queued(index, index - 1, cx))))
                            .child(action("queued-later", IconName::ArrowDown, "Move later").disabled(index + 1 == count).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.move_queued(index, index + 1, cx))))
                    })
                    .child(action("edit-queued", IconName::Pencil, "Edit queued message").on_click(cx.listener(move |this, _: &ClickEvent, window, cx| this.edit_queued(index, window, cx))))
                    .child(action("remove-queued", IconName::Trash, "Remove queued message").tone(ButtonTone::Danger).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.remove_queued(index, cx))))
            };
            div()
                .flex()
                .items_center()
                .gap(metrics::space_md())
                .min_h(px(26.))
                .px(metrics::space_md())
                .child(Icon::new(IconName::Clock).size(IconSize::XSmall).color(colors.subtle_foreground))
                .child(match editing {
                    Some(input) => div().flex_1().min_w_0().child(input).into_any_element(),
                    None => div().flex_1().min_w_0().truncate().text_color(colors.muted_foreground).child(format!("{text}{extra}")).into_any_element(),
                })
                .child(actions)
        });
        let note = if running { "Sends when the agent finishes" } else { "Press ↩ to send the next one" };
        Some(
            div()
                .w_full()
                .flex()
                .flex_col()
                .py(metrics::space_sm())
                .rounded(metrics::radius_xl())
                .bg(colors.raised)
                .shadow(cx.theme().shadows.raised.clone())
                .text_size(typography::text_sm())
                .child(
                    div()
                        .flex()
                        .items_center()
                        .h(px(22.))
                        .px(metrics::space_md())
                        .text_size(typography::text_caption())
                        .text_color(colors.subtle_foreground)
                        .child(format!("Queued ({})", self.queue.len()))
                        .child(div().flex_1())
                        .child(note),
                )
                .children(rows)
                .into_any_element(),
        )
    }

    /// Reads the project rules for the meter in the background, once until a turn ends.
    pub(crate) fn load_rules_budget(&mut self, cx: &mut Context<Self>) {
        // The attached files, open tabs and selections scope nested and glob rules (`rulePaths`);
        // the rules are read again when they change.
        let mut paths: Vec<PathBuf> = self.attachments.iter().filter_map(|attachment| if let Attachment::File(path) = attachment { Some(path.clone()) } else { None }).collect();
        paths.extend(crate::session_view::attached_editor_files(&self.attachments));
        paths.sort();
        paths.dedup();
        if self.rules_budget.as_ref().is_some_and(|(read_for, _)| *read_for == paths) || self.rules_budget_task.is_some() {
            return;
        }
        // The user's rules count with the project's, as `loadContextProjectRules` adds them.
        let user_rules = settings_or_default(cx).ai_user_rules;
        let root = self.info.cwd.clone();
        self.rules_budget_task = Some(cx.spawn(async move |this, cx| {
            let read_for = paths.clone();
            let rules = cx.background_spawn(async move { builtin::prompt::project_rules_section(root.as_deref(), &paths, &user_rules) }).await;
            this.update(cx, |this, cx| {
                this.rules_budget = Some((read_for, rules));
                this.rules_budget_task = None;
                cx.notify();
            })
            .ok();
        }));
    }


    fn agent_picker(&self, cx: &mut Context<Self>) -> Button {
        // Reads as the model and its effort ("Opus 5.5 Medium"); the agent's mark leads it, and
        // before the agent offers a model it shows the agent's name.
        let option_of = |category| self.transcript.config_options.iter().find(|option| crate::chat_preferences::classify(option) == category && !option.choices.is_empty());
        // A model picked before the agent has started (a downloaded model under Local) is held
        // with no choices yet; it is still the model the chip names.
        let model_option = option_of(crate::chat_preferences::OptionCategory::Model)
            .or_else(|| self.transcript.config_options.iter().find(|option| crate::chat_preferences::classify(option) == crate::chat_preferences::OptionCategory::Model && !option.current.is_empty()));
        let local_model = self.local_model_choice();
        let model = local_model.as_ref().map(|(name, _)| name.clone()).or_else(|| model_option.map(|option| option.current_name().to_string())).filter(|name| !name.is_empty());
        // The chip reads as the model, so it is the model's maker that belongs beside it; the
        // agent's own mark leads only when the agent has not said which model it runs.
        let model_value = model_option.map(|option| option.current.clone()).filter(|_| model.is_some());
        let local_icon = local_model.map(|(_, icon)| icon);
        let effort = option_of(crate::chat_preferences::OptionCategory::ThoughtLevel).map(|option| {
            option.choices.iter().find(|choice| choice.value == option.current).map_or_else(|| option.current_name().to_string(), |choice| crate::chat_preferences::effort_label(&choice.value, &choice.name))
        });
        let agent = self.agent_name();
        let label = model.unwrap_or_else(|| agent.clone());
        let mut button = picker_button("agent-picker", label.clone(), None, true)
            .secondary_label(effort.unwrap_or_default())
            .leading(match &model_value {
                _ if self.is_new_session() && matches!(self.agent, AgentState::Starting) => busy_spinner("agent-starting", colors(cx).muted_foreground),
                // A downloaded model shows its family's mark (Gemma, Qwen, …), not the agent's.
                Some(_) if let Some(path) = local_icon => ui::Icon::from_path(path).size(ui::IconSize::Custom(px(14.))).color(colors(cx).muted_foreground).into_any_element(),
                Some(value) => ui::Icon::new(crate::model_vendor::model_icon(&self.info.agent, value))
                    .size(ui::IconSize::Custom(px(14.)))
                    .color(colors(cx).muted_foreground)
                    .into_any_element(),
                None => crate::model_vendor::agent_mark(&self.info.agent, px(14.), colors(cx).muted_foreground),
            })
            .on_click(cx.listener(|this, event: &ClickEvent, window, cx| this.open_preferences_menu(event.position(), window, cx)));
        // The agent's name as the tooltip, but only when the chip shows a model instead: a
        // tooltip that repeats the label says nothing.
        if label != agent {
            button = button.tooltip(agent);
        }
        button
    }

    fn agent_update_button(&mut self, cx: &mut Context<Self>) -> Option<Button> {
        if builtin::is_builtin(&self.info.agent) {
            return None;
        }
        let button = |name: &str, installed: Option<String>, latest: String| {
            let versions = match installed {
                Some(version) => format!("{version} → {latest}"),
                None => latest,
            };
            Button::new("agent-update", format!("Update {name}"))
                .size(ButtonSize::Small)
                .tone(ButtonTone::Accent)
                .leading_icon(IconName::Download)
                .tooltip(versions)
                .shrinkable()
        };
        let id = crate::canonical_agent(&self.info.agent);
        let registry = crate::agent_registry::AgentRegistry::global(cx);
        let state = registry.read(cx);
        if state.agent(id).and_then(|a| a.extension_id.as_deref()).is_some_and(|ext| !extensions::allowed_by_policy(ext, settings::get(cx))) {
            return None;
        }
        if state.operation(id) == Some(crate::agent_registry::Operation::Installing) {
            return Some(Button::new("agent-updating", "Updating…").size(ButtonSize::Small).disabled(true));
        }
        if state.needs_repair(id) && let Some(agent) = state.agent(id)
            && !agent.unverified_download() && agent.install_issue(state.tools(), settings::get(cx)).is_none()
        {
            let id = id.to_owned();
            return Some(Button::new("agent-repair", "Repair").size(ButtonSize::Small)
                .disabled(self.is_running() || state.operation(&id).is_some())
                .on_click(move |_, _, cx| registry.update(cx, |registry, cx| registry.install(&id, cx))));
        }
        if let Some(update) = state.external_update(id) {
            let id = id.to_owned();
            return Some(button(&self.agent_name(), Some(update.installed.clone()), update.latest.clone())
                .disabled(self.is_running() || state.operation(&id).is_some())
                .on_click(move |_, _, cx| registry.update(cx, |registry, cx| registry.update_external(&id, cx))));
        }
        let crate::agent_registry::InstallState::Managed { version, update: Some(update) } = state.state(id) else {
            return None;
        };
        let agent = state.agent(id)?;
        if agent.unverified_download() || agent.install_issue(state.tools(), settings::get(cx)).is_some() {
            return None;
        }
        let id = id.to_string();
        Some(button(&self.agent_name(), version, update).disabled(self.is_running() || state.operation(&id).is_some()).on_click(move |_, _, cx| {
            registry.update(cx, |registry, cx| registry.install(&id, cx));
        }))
    }

    fn environment_picker(&self, _cx: &mut Context<Self>) -> Option<Button> {
        #[cfg(target_family = "wasm")]
        return None;
        #[cfg(not(target_family = "wasm"))]
        {
            let cx = _cx;
            let target = self.sandbox_target();
            let chosen = target.as_ref().and_then(|target| self.environments().iter().find(|choice| choice.id == target.provider));
            let ran = self.sandbox_commands_run();
            let live = self.sandbox_live_id();
            let label = match (chosen, &self.sandbox_work()) {
                (Some(choice), Some(work)) => format!("{} · {work}", choice.name),
                (Some(choice), None) if choice.machine => choice.name.clone(),
                (Some(choice), None) => format!("{} · {}", choice.name, live.clone().unwrap_or_else(|| "not started".into())),
                (None, _) => crate::session_view::local_machine_name(),
            };
            // The honest answer to "did it really run there", which is a number, and the reason
            // it can be zero: an agent with a shell of its own never asks Athas to run anything.
            let tooltip = match (chosen, ran) {
                (None, _) => "Commands run on this computer".to_string(),
                (Some(choice), 0) => format!(
                    "Nothing has run in {} yet. Only commands the agent asks Athas to run go there; one that runs its own shell does not.",
                    choice.name
                ),
                (Some(choice), 1) => format!("1 command has run in {}.", choice.name),
                (Some(choice), count) => format!("{count} commands have run in {}.", choice.name),
            };
            // The provider's own mark where the cube would be, so the chip looks like the place
            // it names; the cube is for a provider that ships no icon.
            let leading: AnyElement = match chosen.and_then(|choice| choice.icon.as_ref()) {
                Some(icon) => icon.render(IconSize::Small.pixels(), cx.theme().colors.foreground),
                None => Icon::new(match chosen {
                    Some(choice) if choice.machine => IconName::Remote,
                    Some(_) => IconName::Cube,
                    None => IconName::Laptop,
                })
                .size(IconSize::Custom(px(14.)))
                .color(colors(cx).muted_foreground)
                .into_any_element(),
            };
            Some(
                picker_button("sandbox-picker", label, None, !self.is_new_session())
                    .leading(leading)
                    .tooltip(tooltip)
                    .on_click(cx.listener(|this, event: &ClickEvent, window, cx| {
                        this.deploy_environment_menu(event.position(), window, cx)
                    })),
            )
        }
    }

    /// The agent picker's providers (`composer-agent-selector.tsx`): Athas on its credit, then
    /// each provider with a key; picking one runs the built-in agent on its first recommended
    /// model, or its first model.
    pub(crate) fn provider_entries(&self, cx: &mut Context<Self>) -> Vec<MenuEntry> {
        use ai_providers::catalog;
        let builtin = builtin::is_builtin(&self.info.agent);
        let current = builtin.then(|| builtin::session_provider(crate::intelligence::task_provider(&settings_or_default(cx), "agent"), &self.transcript).provider_id);
        let signed_in = account::AccountStore::global(cx).is_some_and(|store| store.read(cx).is_signed_in());
        let view = cx.entity();
        let athas = {
            let view = view.clone();
            let already = current.as_deref() == Some(catalog::ATHAS);
            MenuItem::new("Athas").icon(crate::model_vendor::provider_icon(catalog::ATHAS)).checked(already).trailing_text(if signed_in { "Athas credit" } else { "Sign in" }).on_select(move |_, cx| {
                if !already {
                    view.update(cx, |this, cx| this.choose_provider(catalog::ATHAS, "auto", cx));
                }
            })
        };
        let mut entries = Vec::new();
        if builtin::allowed(catalog::ATHAS, cx) { entries.push(MenuEntry::Item(athas)); }
        let secrets: &dyn ai_providers::SecretStore =
            if std::env::var_os("ATHAS_AGENT_FIXTURE").is_some() { &ai_providers::MemorySecrets::default() } else { &crate::ai_settings::KeychainRef };
        let connected: Vec<&catalog::Provider> = crate::intelligence::providers()
            .filter(|provider| provider.id != catalog::ATHAS && builtin::allowed(provider.id, cx) && provider.requires_api_key && ai_providers::secrets::api_key(secrets, provider).is_some())
            .collect();
        if !connected.is_empty() {
            entries.push(MenuEntry::Label("Your API keys".into()));
        }
        if builtin::allowed(catalog::LOCAL, cx) && let Some(model) = self.local_model(cx) {
            let already = current.as_deref() == Some(catalog::LOCAL);
            let view = view.clone();
            entries.push(MenuEntry::Item(MenuItem::new("This Machine").icon(IconName::Laptop).checked(already).trailing_text("Local models").on_select(move |_, cx| {
                if !already {
                    view.update(cx, |this, cx| this.choose_provider(catalog::LOCAL, &model, cx));
                }
            })));
        }
        for provider in connected {
            let ids: Vec<&str> = provider.models.iter().map(|model| model.id).collect();
            let model = crate::model_vendor::recommended(ids.iter().copied()).first().or(ids.first()).map(|id| id.to_string());
            let already = current.as_deref() == Some(provider.id);
            let view = view.clone();
            let id = provider.id;
            let mut item = MenuItem::new(provider.name).icon(crate::model_vendor::provider_icon(id)).checked(already);
            if model.is_none() {
                item = item.disabled(true).trailing_text("No models available");
            }
            entries.push(MenuEntry::Item(item.on_select(move |_, cx| {
                if let (false, Some(model)) = (already, &model) {
                    view.update(cx, |this, cx| this.choose_provider(id, model, cx));
                }
            })));
        }
        entries
    }

    /// A config option's menu rows (`config-{id}`), and whether it is a model list
    /// with search; a Codex model menu ends with its loading or error rows.
    pub(crate) fn config_option_entries(&mut self, id: &str, cx: &mut Context<Self>) -> Option<(Vec<MenuEntry>, bool)> {
        let mut option = self.transcript.config_options.iter().find(|option| option.id == id)?.clone();
        let view = cx.entity();
        let model_option = crate::chat_preferences::classify(&option) == crate::chat_preferences::OptionCategory::Model;
        if model_option && builtin::is_builtin(&self.info.agent) {
            // A Local session picks among the downloaded models only; the rest is another agent.
            let local = option.current.starts_with("local::");
            option.choices.retain(|choice| choice.value.starts_with("local::") == local || !choice.value.contains("::"));
            option.choices.retain(|choice| choice.value.split_once("::").is_none_or(|(id, _)| builtin::allowed(id, cx)));
            if option.choices.is_empty() { return None; }
        }
        if model_option && crate::codex::is_codex(&self.info.agent)
            && let Some(choice) = option.choices.iter_mut().find(|choice| choice.value == "default")
        {
            choice.name.push_str(" (Default)");
        }
        let status_rows = if model_option { self.codex_model_status_rows(cx) } else { Vec::new() };
        if model_option && crate::model_vendor::is_long(option.choices.len()) {
            let ids: Vec<String> = option.choices.iter().map(|choice| choice.value.clone()).collect();
            let agent = self.info.agent.clone();
            let mut entries = crate::model_vendor::model_entries(&ids, |index| {
                let choice = &option.choices[index];
                let id = option.id.clone();
                let value = choice.value.clone();
                let view = view.clone();
                MenuItem::new(choice.name.clone())
                    .icon(crate::model_vendor::model_icon(&agent, &choice.value))
                    .checked(choice.value == option.current)
                    .on_select(move |_, cx| {
                        view.update(cx, |this, cx| this.set_config_option(id.clone(), value.clone(), cx));
                    })
            });
            entries.extend(status_rows);
            return Some((entries, true));
        }
        let mut entries = Vec::new();
        let mut group: Option<String> = None;
        for choice in &option.choices {
            if choice.group != group {
                group = choice.group.clone();
                if let Some(name) = &group {
                    entries.push(MenuEntry::Label(name.clone().into()));
                }
            }
            let id = option.id.clone();
            let value = choice.value.clone();
            let view = view.clone();
            entries.push(MenuEntry::Item(
                MenuItem::new(choice.name.clone()).checked(choice.value == option.current).on_select(move |_, cx| {
                    view.update(cx, |this, cx| this.set_config_option(id.clone(), value.clone(), cx));
                }),
            ));
        }
        entries.extend(status_rows);
        Some((entries, model_option))
    }

    /// An open model menu shows the list (or the read's state) that just arrived.
    pub(crate) fn refresh_open_model_menu(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.open_menu.as_ref().and_then(|menu| menu.key.strip_prefix("config-").map(str::to_string)) else { return };
        let Some((entries, searchable)) = self.config_option_entries(&id, cx) else { return };
        let Some(open) = &self.open_menu else { return };
        open.menu.update(cx, |menu, cx| {
            // A query being typed stays; an empty one loses nothing when the search is set again.
            if searchable && menu.query().is_empty() {
                menu.set_searchable("Search models…", "No matching models");
            }
            menu.set_entries(entries, cx);
        });
    }

    pub(crate) fn show_menu(&mut self, key: &str, entries: Vec<MenuEntry>, event: &ClickEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.show_menu_at(key, entries, event.position(), window, cx);
    }

    pub(crate) fn show_menu_at(&mut self, key: &str, entries: Vec<MenuEntry>, position: gpui::Point<gpui::Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        self.open_menu = Some(OpenMenu::new(key.to_string(), entries, position, gpui::Anchor::BottomLeft, window, cx, |this, _| {
            this.open_menu = None;
        }));
        cx.notify();
    }
}

fn settings_or_default(cx: &App) -> settings::Settings {
    cx.try_global::<settings::SettingsStore>().map(|_| settings::get(cx).clone()).unwrap_or_default()
}

/// Whether Settings' Terminal feature is on, which `!commands` need (`coreFeatures.terminal`).
pub(crate) fn terminal_enabled(cx: &App) -> bool {
    cx.try_global::<settings::SettingsStore>().is_none_or(|_| settings::get(cx).core_features.terminal)
}

/// One row of a diff: a hunk header, or a line with its numbers, marker and highlighted text.
pub(crate) fn diff_row(row_index: usize, row: &crate::diff::NumberedRow, spans: &LineSpans, colors: &theme::ThemeColors, theme: &theme::Theme) -> AnyElement {
    use crate::diff::NumberedRow;
    let number = |value: Option<usize>| {
        div()
            .w(px(40.))
            .flex_none()
            .px(metrics::space_md())
            .border_r_1()
            .border_color(colors.divider)
            .flex()
            .justify_end()
            .text_color(colors.subtle_foreground)
            .child(value.map(|value| value.to_string()).unwrap_or_default())
    };
    match row {
        NumberedRow::Header(range) => div()
            .flex()
            .min_w_full()
            .h(px(DIFF_ROW_HEIGHT))
            .bg(colors.surface)
            .text_color(colors.subtle_foreground)
            .child(div().w(px(100.)).flex_none().px(metrics::space_md()).border_r_1().border_color(colors.divider).flex().justify_end().child("@@"))
            .child(div().flex_none().px(px(10.)).whitespace_nowrap().child(range.clone()))
            .into_any_element(),
        NumberedRow::Line { kind, text, old, new } => {
            let (marker, bar, marker_color) = match kind {
                LineKind::Added => ("+", Some(colors.git_added), colors.git_added),
                LineKind::Removed => ("-", Some(colors.git_deleted), colors.git_deleted),
                LineKind::Context => (" ", None, colors.subtle_foreground),
            };
            let line_spans = spans.get(row_index).map(Vec::as_slice).unwrap_or_default();
            div()
                .relative()
                .flex()
                .min_w_full()
                .h(px(DIFF_ROW_HEIGHT))
                .when_some(bar, |this, bar| this.bg(bar.opacity(0.14)).child(div().absolute().left_0().top_0().bottom_0().w(px(2.)).bg(bar)))
                .child(number(*old))
                .child(number(*new))
                .child(div().w(px(20.)).flex_none().flex().justify_center().text_color(marker_color).child(marker))
                .child(div().flex_none().pl(metrics::space_xs()).pr(px(10.)).whitespace_nowrap().text_color(colors.foreground).child(crate::inline_edit::styled_code_line(text, line_spans, theme)))
                .into_any_element()
        }
    }
}

fn colors(cx: &App) -> theme::ThemeColors {
    cx.theme().colors.clone()
}

/// A file, session or image that goes along with a prompt.
fn attachment_kind_icon(kind: crate::attachment_groups::Kind) -> IconName {
    use crate::attachment_groups::Kind;
    match kind {
        Kind::Files => IconName::File,
        Kind::Folders => IconName::Folder,
        Kind::Diffs => IconName::GitDiff,
        Kind::Images => IconName::Image,
        Kind::Selections => IconName::TextAlignLeft,
        Kind::Quotes => IconName::ChatBubbleText,
        Kind::Terminals => IconName::Terminal,
        Kind::GitHub => IconName::Github,
        Kind::Problems => IconName::Warning,
        Kind::Chats => IconName::ChatBubbleText,
        Kind::Skills => IconName::BookOpen,
        Kind::Other => IconName::Columns,
    }
}

/// An attachment's name and where it comes from, as its group lists it.
/// Where an attachment's chip goes when it is clicked, if anywhere.
fn attachment_resource(attachment: &Attachment) -> Option<ui::DraggedResource> {
    let Attachment::Context { reference: crate::context_refs::ContextRef::Tab { kind: Some(kind), id: Some(id), title, path: None }, .. } = attachment else { return None };
    Some(ui::DraggedResource::new(kind.clone(), id.clone(), title.clone(), title.clone(), IconName::File))
}

fn attachment_drag(attachment: &Attachment) -> Option<ui::DraggedEntry> {
    use crate::context_refs::ContextRef;
    match attachment {
        Attachment::File(path) | Attachment::Context { reference: ContextRef::Tab { path: Some(path), .. }, .. } => Some(ui::DraggedEntry::file(path)),
        Attachment::Context { reference: ContextRef::Selection { path, start_line, .. }, .. } => Some(ui::DraggedEntry::file(path).at(*start_line as u32, None)),
        _ => None,
    }
}

fn attachment_target(attachment: &Attachment) -> Option<Box<dyn Fn(&mut App)>> {
    use crate::context_refs::ContextRef;
    match attachment {
        Attachment::File(path) => {
            let path = path.clone();
            Some(Box::new(move |cx: &mut App| workbench_api::open_file(cx, path.clone(), None)))
        }
        Attachment::Context { reference: ContextRef::Selection { path, start_line, .. }, .. } => {
            let (path, line) = (path.clone(), *start_line as u32);
            Some(Box::new(move |cx: &mut App| workbench_api::open_file(cx, path.clone(), Some(line))))
        }
        Attachment::Context { reference: ContextRef::Tab { path: Some(path), .. }, .. } => {
            let path = path.clone();
            Some(Box::new(move |cx: &mut App| workbench_api::open_file(cx, path.clone(), None)))
        }
        Attachment::Context { reference: ContextRef::Tab { kind: Some(kind), id: Some(id), title, .. }, .. } => {
            let (kind, id, title) = (kind.clone(), id.clone(), title.clone());
            Some(Box::new(move |cx: &mut App| workbench_api::open_resource(cx, &kind, &id, &title)))
        }
        _ => None,
    }
}

/// How many attachments show one chip each before they fall back to a chip per kind.
const ATTACHMENT_CHIPS: usize = 5;

/// Something is working: the arc that turns, in the colour of the text beside it. The box keeps
/// an icon's width so a row does not shift when the work ends.
pub(crate) fn busy_spinner(id: impl Into<gpui::ElementId>, color: Hsla) -> AnyElement {
    div()
        .flex_none()
        .size(px(14.))
        .flex()
        .items_center()
        .justify_center()
        .child(ui::Spinner::new(id).compact().color(color))
        .into_any_element()
}

/// The group a turn's last entry carries, so its actions show when the pointer is anywhere on it.
const TURN_TAIL: &str = "turn-tail";

/// The sentence an error carries, without the `… error: ` an RPC layer puts in front of it.
fn error_core(text: &str) -> &str {
    match text.split_once(": ") {
        Some((head, rest)) if head.len() <= 32 && head.to_lowercase().contains("error") => rest.trim(),
        _ => text.trim(),
    }
}

/// Whether the turn's reply already said what this error says. Agents that stop on a limit send
/// the sentence as a message and then fail the turn with the same words.
fn said_already(before: &[Entry], text: &str) -> bool {
    let core = error_core(text).to_lowercase();
    if core.chars().count() < 12 {
        return false;
    }
    before
        .iter()
        .rev()
        .take_while(|entry| !matches!(entry, Entry::User(_)))
        .any(|entry| matches!(entry, Entry::Agent(message) if message.text.trim().to_lowercase().contains(core.as_str())))
}

fn attachment_description(attachment: &Attachment, root: Option<&std::path::Path>) -> (String, String) {
    match attachment {
        Attachment::File(path) => (attachment.label(), display_path(path, root)),
        Attachment::Session { .. } => (attachment.label(), "Past chat".into()),
        Attachment::Image { .. } => (attachment.label(), "Pasted image".into()),
        Attachment::Skill { .. } => (attachment.label(), "Skill".into()),
        Attachment::Context { reference, .. } => reference.describe(root),
    }
}

/// A prompt's attachment as a chip. A file takes the icon theme's icon, as the lists do.
fn attachment_chip(icon: IconName, label: String, cx: &App) -> gpui::Div {
    let colors = &cx.theme().colors;
    let leading = match icon {
        IconName::File => extensions::file_icon(&label, px(12.), cx),
        _ => None,
    }
    .unwrap_or_else(|| Icon::new(icon).size(IconSize::XSmall).color(colors.subtle_foreground).into_any_element());
    div()
        .flex()
        .items_center()
        .gap(metrics::space_sm())
        .max_w(px(220.))
        .h(px(22.))
        .px(metrics::space())
        .rounded(metrics::radius_md())
        .bg(colors.accent)
        .text_size(typography::text_caption())
        .text_color(colors.muted_foreground)
        .child(leading)
        .child(div().min_w_0().truncate().child(label))
}

/// A surface the session puts up or takes away: it arrives, rather than being there the next
/// frame. `id` has to be the surface's own and nothing else's -- the motion plays on the frame
/// the id is first drawn, so two surfaces under one id would take turns playing it.
fn arriving(id: &'static str, element: Option<AnyElement>) -> Option<AnyElement> {
    element.map(|element| ui::enter(id, element))
}

fn picker_button(id: impl Into<gpui::ElementId>, label: String, icon: Option<IconName>, locked: bool) -> Button {
    let button = Button::new(id, label).variant(ButtonVariant::Ghost).size(ButtonSize::Small).regular_weight().shrinkable();
    let button = match icon {
        Some(icon) => button.leading_icon(icon),
        None => button,
    };
    if locked { button } else { button.trailing_icon(IconName::ChevronDown) }
}

/// A section's chevron, turning instead of being swapped: one glyph that rotates a quarter
/// clockwise over the same motion the body opens with. `id` is the section's, the same one its
/// body is kept under, so the two move together.
fn disclosure(id: impl Into<gpui::ElementId>, expanded: bool, color: Hsla, window: &mut Window, cx: &mut App) -> impl IntoElement {
    ui::disclosure_chevron(ui::disclosure_frame(id, expanded, window, cx), color)
}

fn kind_icon(kind: ToolKind) -> IconName {
    match kind {
        ToolKind::Read => IconName::FileText,
        ToolKind::Edit => IconName::PencilLine,
        ToolKind::Delete => IconName::Trash,
        ToolKind::Move => IconName::ArrowsLeftRight,
        ToolKind::Search => IconName::Search,
        ToolKind::Execute => IconName::Terminal,
        ToolKind::Think => IconName::Brain,
        ToolKind::Fetch => IconName::Globe,
        ToolKind::SwitchMode => IconName::Sliders,
        ToolKind::Other => IconName::Wrench,
    }
}

fn render_notice(kind: NoticeKind, text: &str, path: SpanPath, sel: &Selecting, cx: &mut Context<SessionView>) -> AnyElement {
    let colors = colors(cx);
    let (icon, color) = match kind {
        NoticeKind::Error => (IconName::WarningCircle, colors.destructive),
        NoticeKind::Stopped => (IconName::Stop, colors.subtle_foreground),
        NoticeKind::Warning => (IconName::Warning, colors.warning),
        NoticeKind::Info => (IconName::Info, colors.subtle_foreground),
    };
    div()
        .flex()
        .items_start()
        .gap(metrics::space_md())
        .py(metrics::space_xs())
        .text_size(typography::text_sm())
        .line_height(px(19.))
        .text_color(color)
        .child(div().pt(metrics::space_xs()).child(Icon::new(icon).size(IconSize::Small).color(color)))
        .child(selectable_text(text, path, sel, cx))
        .into_any_element()
}

/// A run of plain text the mouse can select, as the transcript's runs all are.
pub(crate) fn selectable_text(text: &str, path: SpanPath, sel: &Selecting, cx: &mut Context<SessionView>) -> gpui::Div {
    let styled = StyledText::new(text.to_string()).with_highlights(sel.highlights(&path, text, Vec::new()));
    let layout = styled.layout().clone();
    crate::selection::draggable(div().min_w_0(), path, layout, cx).child(styled)
}

pub(crate) fn code_box(text: &str, path: SpanPath, sel: &Selecting, cx: &mut Context<SessionView>) -> AnyElement {
    let colors = colors(cx);
    div()
        .w_full()
        .min_w_0()
        .px(px(10.))
        .py(metrics::space_md())
        .rounded(metrics::radius_lg())
        .bg(colors.field)
        .border_1()
        .border_color(colors.border)
        .font_family(typography::MONO_FONT)
        .text_size(typography::text_caption())
        .line_height(px(17.))
        .text_color(colors.muted_foreground)
        .child(linked_text(text, colors.primary, path, sel, cx))
        .into_any_element()
}

/// Plain text with its web addresses underlined and opening in the browser.
fn linked_text(text: &str, link: Hsla, path: SpanPath, sel: &Selecting, cx: &mut Context<SessionView>) -> AnyElement {
    let ranges = crate::chat_link::web_urls(text);
    let highlights: Vec<_> = ranges
        .iter()
        .map(|range| {
            (range.clone(), HighlightStyle { color: Some(link), underline: Some(UnderlineStyle { thickness: px(1.), color: Some(link.opacity(0.4)), wavy: false }), ..Default::default() })
        })
        .collect();
    let highlights = sel.highlights(&path, text, highlights);
    let styled = StyledText::new(text.to_string()).with_highlights(highlights);
    let layout = styled.layout().clone();
    let holder = crate::selection::draggable(div().min_w_0(), path, layout, cx);
    if ranges.is_empty() {
        return holder.child(styled).into_any_element();
    }
    let urls: Vec<String> = ranges.iter().map(|range| text[range.clone()].to_string()).collect();
    let id = {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        text.hash(&mut hasher);
        format!("linked-{:x}", hasher.finish())
    };
    holder
        .child(
            InteractiveText::new(SharedString::from(id), styled).on_click(ranges, move |index, _, cx| {
                if let Some(url) = urls.get(index) {
                    cx.open_url(url);
                }
            }),
        )
        .into_any_element()
}

/// Whether a prompt is long enough to be clamped: more lines than [`PROMPT_LINES`], counting
/// the wrapping of long lines at about eighty characters.
fn prompt_is_long(text: &str) -> bool {
    text.lines().map(|line| line.chars().count().div_ceil(80).max(1)).sum::<usize>() > PROMPT_LINES
}

fn last_lines(text: &str, limit: usize) -> String {
    let cut = text.ceil_char_boundary(text.len().saturating_sub(128 * 1024));
    let tail = &text[cut..];
    let count = tail.lines().count();
    if count > limit {
        let kept = tail.lines().skip(count - limit).collect::<Vec<_>>().join("\n");
        if cut > 0 { return format!("… earlier output truncated\n{kept}"); }
        return format!("… {} earlier lines\n{kept}", count - limit);
    }
    if cut > 0 { format!("… earlier output truncated\n{tail}") } else { tail.to_owned() }
}

use util::format::display_path;

/// Draws Markdown blocks. `path` keeps element ids unique across the transcript and places
/// each run of text in the selection (`selection::SpanPath`).
pub(crate) fn render_blocks(blocks: &[Block], path: &SpanPath, sel: &Selecting, cx: &mut Context<SessionView>) -> Vec<AnyElement> {
    blocks.iter().enumerate().map(|(index, block)| render_block(block, &path.child(index), sel, cx)).collect()
}

fn render_block(block: &Block, path: &SpanPath, sel: &Selecting, cx: &mut Context<SessionView>) -> AnyElement {
    let colors = colors(cx);
    match block {
        Block::Heading { level, text } => {
            let size = match level {
                1 => px(18.),
                2 => typography::text_lg(),
                _ => typography::text_base(),
            };
            div()
                .pt(metrics::space_sm())
                .text_size(size)
                .font_weight(typography::SEMIBOLD)
                .child(render_inline(text, path, sel, cx))
                .into_any_element()
        }
        Block::Paragraph(text) => div().min_w_0().child(render_inline(text, path, sel, cx)).into_any_element(),
        Block::Image { src, alt } => {
            let label = SharedString::from(if alt.is_empty() { "Image".to_string() } else { alt.clone() });
            let muted = colors.subtle_foreground;
            let image = gpui::img(SharedString::from(src.clone()))
                .max_w_full()
                .max_h(px(480.))
                .object_fit(gpui::ObjectFit::Contain)
                .rounded(metrics::radius_md())
                .with_fallback(move || div().text_color(muted).child(label.clone()).into_any_element());
            div().flex().min_w_0().max_w_full().child(image).into_any_element()
        }
        Block::Code { language, code } => {
            let copy = code.clone();
            div()
                .w_full()
                .min_w_0()
                .rounded(metrics::radius_lg())
                .bg(colors.field)
                .border_1()
                .border_color(colors.border)
                .overflow_hidden()
                .group("code-block")
                .child(
                    div()
                        .flex()
                        .items_center()
                        .h(px(26.))
                        .pl(px(10.))
                        .pr(metrics::space_sm())
                        .text_size(typography::text_caption())
                        .text_color(colors.subtle_foreground)
                        .child(div().flex_1().child(language.clone().unwrap_or_default()))
                        .child(
                            div().invisible().group_hover("code-block", |style| style.visible()).child(
                                Button::icon(SharedString::from(format!("copy-{path}")), IconName::Copy)
                                    .size(ButtonSize::XSmall)
                                    .tooltip("Copy")
                                    .on_click(move |_, _, cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string(copy.clone()))),
                            ),
                        ),
                )
                .child(
                    div()
                        .id(SharedString::from(format!("code-{path}")))
                        .flex()
                        .overflow_x_scroll()
                        .px(px(10.))
                        .pb(metrics::space_md())
                        .font_family(typography::MONO_FONT)
                        .text_size(typography::text_sm())
                        .line_height(px(19.))
                        .whitespace_nowrap()
                        .child({
                            let spans = code_line_spans(language.as_deref(), code);
                            let theme = cx.theme().clone();
                            let lines: Vec<AnyElement> = code
                                .split('\n')
                                .enumerate()
                                .map(|(row, line)| {
                                    let line_path = path.child(row);
                                    let drawn = crate::inline_edit::code_line_text(line);
                                    let highlights = sel.highlights(&line_path, &drawn, crate::inline_edit::code_line_highlights(line, spans.get(row).map(Vec::as_slice).unwrap_or_default(), &theme));
                                    let text = StyledText::new(drawn).with_highlights(highlights);
                                    let layout = text.layout().clone();
                                    crate::selection::draggable(div().min_h(px(19.)), line_path, layout, cx).child(text).into_any_element()
                                })
                                .collect();
                            div().flex().flex_col().flex_none().min_w_full().children(lines)
                        }),
                )
                .into_any_element()
        }
        Block::List { start, items } => div()
            .flex()
            .flex_col()
            .gap(metrics::space_sm())
            .children(items.iter().enumerate().map(|(index, item)| {
                let marker: AnyElement = match (item.checked, start) {
                    (Some(checked), _) => Icon::new(if checked { IconName::CheckCircle } else { IconName::CircleDotted })
                        .size(IconSize::XSmall)
                        .color(if checked { colors.success } else { colors.subtle_foreground })
                        .into_any_element(),
                    (None, Some(start)) => div().child(format!("{}.", start + index as u64)).into_any_element(),
                    (None, None) => div().child("•").into_any_element(),
                };
                div()
                    .flex()
                    .items_start()
                    .gap(metrics::space())
                    .child(div().flex_none().min_w(px(16.)).flex().justify_end().pt(px(1.)).text_color(colors.subtle_foreground).child(marker))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(metrics::space_sm())
                            .children(render_blocks(&item.blocks, &path.child(index), sel, cx)),
                    )
            }))
            .into_any_element(),
        Block::Quote(blocks) => div()
            .pl(px(10.))
            .border_l_2()
            .border_color(colors.border_strong)
            .text_color(colors.muted_foreground)
            .flex()
            .flex_col()
            .gap(metrics::space())
            .children(render_blocks(blocks, path, sel, cx))
            .into_any_element(),
        Block::Rule => div().h(px(1.)).my(metrics::space_sm()).bg(colors.divider).into_any_element(),
        Block::Table { header, rows } => {
            let cell = |text: &Inline, cell_path: SpanPath, bold: bool, cx: &mut Context<SessionView>| {
                div()
                    .flex_1()
                    .min_w_0()
                    .px(metrics::space_md())
                    .py(metrics::space_sm())
                    .when(bold, |this| this.font_weight(typography::MEDIUM))
                    .child(render_inline(text, &cell_path, sel, cx))
            };
            let header_row = div()
                .flex()
                .bg(colors.raised)
                .border_b_1()
                .border_color(colors.border)
                .children(header.iter().enumerate().map(|(index, text)| cell(text, path.child(0).child(index), true, cx)).collect::<Vec<_>>());
            let body_rows: Vec<AnyElement> = rows
                .iter()
                .enumerate()
                .map(|(row_index, row)| {
                    div()
                        .flex()
                        .when(row_index + 1 < rows.len(), |this| this.border_b_1().border_color(colors.divider))
                        .children(row.iter().enumerate().map(|(index, text)| cell(text, path.child(row_index + 1).child(index), false, cx)).collect::<Vec<_>>())
                        .into_any_element()
                })
                .collect();
            div()
                .w_full()
                .rounded(metrics::radius_lg())
                .border_1()
                .border_color(colors.border)
                .overflow_hidden()
                .text_size(typography::text_sm())
                .child(header_row)
                .children(body_rows)
                .into_any_element()
        }
    }
}

/// Inline text with emphasis, code and clickable links. Links to files in the project open them;
/// web links open in the browser.
fn render_inline(inline: &Inline, path: &SpanPath, sel: &Selecting, cx: &mut Context<SessionView>) -> AnyElement {
    let colors = colors(cx);
    // A GitHub link reads with its entity's icon before the text (`GitHubEntityIcon`); the icon
    // is drawn over non-breaking spaces so it wraps with the link.
    let (marked, marks) = inline.with_link_marks(LINK_ICON_SPACE, |href| matches!(crate::chat_link::target(href), crate::chat_link::LinkTarget::GitHub(_)));
    let inline = &marked;
    let mut highlights = Vec::new();
    let mut fonts = Vec::new();
    for span in &inline.spans {
        if marks.iter().any(|(range, _)| *range == span.range) {
            continue;
        }
        let style = &span.style;
        let mut highlight = HighlightStyle::default();
        if style.bold {
            highlight.font_weight = Some(FontWeight::SEMIBOLD);
        }
        if style.italic {
            highlight.font_style = Some(FontStyle::Italic);
        }
        if style.strikethrough {
            highlight.strikethrough = Some(StrikethroughStyle { thickness: px(1.), color: None });
        }
        if style.code {
            highlight.background_color = Some(colors.accent);
            fonts.push((span.range.clone(), SharedString::from(typography::MONO_FONT)));
        }
        // `TextLink`: the primary colour, not underlined at rest.
        if style.link.is_some() {
            highlight.color = Some(colors.primary);
        }
        highlights.push((span.range.clone(), highlight));
    }
    let highlights = sel.highlights(path, &inline.text, highlights);
    let text = StyledText::new(inline.text.clone()).with_highlights(highlights).with_font_family_overrides(fonts);
    let layout = text.layout().clone();
    let holder = crate::selection::draggable(div().min_w_0(), path.clone(), layout.clone(), cx);
    let links = inline.links();
    if links.is_empty() {
        return holder.child(text).into_any_element();
    }
    let ranges: Vec<std::ops::Range<usize>> = links.iter().map(|(range, _)| range.clone()).collect();
    let targets: Vec<String> = links.into_iter().map(|(_, target)| target).collect();
    let labels: Vec<String> = ranges.iter().map(|range| inline.text.get(range.clone()).unwrap_or_default().to_string()).collect();
    let view = cx.entity().downgrade();
    let card_targets: Vec<(std::ops::Range<usize>, String)> = ranges.iter().cloned().zip(targets.iter().cloned()).collect();
    let card_view = view.clone();
    let text = InteractiveText::new(SharedString::from(format!("inline-{path}")), text)
        .tooltip(move |position, _, cx| {
            let (_, href) = card_targets.iter().find(|(range, _)| range.contains(&position))?;
            let root = card_view.read_with(cx, |this, _| this.info.cwd.clone()).ok().flatten();
            let href = href.clone();
            Some(LinkCardView::build(href, root, cx))
        })
        .on_click(ranges, move |index, _, cx| {
            let Some(target) = targets.get(index) else { return };
            let label = labels.get(index).map(String::as_str).unwrap_or_default();
            if let Ok(Some(link)) = view.update(cx, |this, cx| this.file_link(target, label, cx)) {
                view.update(cx, |this, cx| this.open_location(link.path, link.line, cx)).ok();
                return;
            }
            if let crate::chat_link::LinkTarget::GitHub(entity) = crate::chat_link::target(target)
                && let Some((kind, id)) = entity.resource()
                && let Ok(Some(root)) = view.read_with(cx, |this, _| this.info.cwd.clone())
                && crate::chat_link::project_repository(&root).is_some_and(|repository| entity.belongs_to(&repository))
            {
                workbench_api::open_resource(cx, kind, &id, &entity.reference(true));
                return;
            }
            if (target.starts_with("http://") || target.starts_with("https://"))
                && let Ok(session) = view.read_with(cx, |this, _| this.info.id.clone())
            {
                workbench_api::request(cx, workbench_api::OpenRequest::SessionLink { session, url: target.clone() });
                return;
            }
            cx.open_url(target);
        })
        .into_any_element();
    if marks.is_empty() {
        return holder.child(text).into_any_element();
    }
    let icons: Vec<(std::ops::Range<usize>, IconName)> = marks.into_iter().filter_map(|(range, href)| Some((range, link_entity_icon(&href)?))).collect();
    let color = colors.subtle_foreground;
    holder
        .relative()
        .child(text)
        .child(
            gpui::canvas(
                |_, _, _| (),
                move |_, _, window, cx| {
                    for (range, icon) in &icons {
                        let (Some(start), Some(end)) = (layout.position_for_index(range.start), layout.position_for_index(range.end)) else { continue };
                        if start.y != end.y {
                            continue;
                        }
                        let line_height = layout.line_height();
                        let size = (end.x - start.x - px(4.)).min(line_height).max(px(8.));
                        let bounds = gpui::Bounds::new(gpui::point(start.x, start.y + (line_height - size) / 2.), gpui::size(size, size));
                        window.paint_svg(bounds, icon.path().into(), None, gpui::TransformationMatrix::unit(), color, cx).ok();
                    }
                },
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full(),
        )
        .into_any_element()
}

/// Two figure spaces and a narrow one, all non-breaking: about the width of the original's
/// 16px icon and its 4px gap at the chat's text size.
pub(crate) const LINK_ICON_SPACE: &str = "\u{2007}\u{2007}\u{202F}";

/// The icon a GitHub link shows before its text, before its state is known.
fn link_entity_icon(href: &str) -> Option<IconName> {
    use crate::chat_link::{GitHubEntity, LinkTarget};
    let LinkTarget::GitHub(entity) = crate::chat_link::target(href) else { return None };
    Some(match entity {
        GitHubEntity::PullRequest { .. } => IconName::GitPullRequest,
        GitHubEntity::Issue { .. } => IconName::CircleDot,
        GitHubEntity::Commit { .. } => IconName::GitCommit,
        GitHubEntity::ActionRun { .. } => IconName::Play,
    })
}

/// What a link in an answer leads to, shown while the pointer rests on it (`LinkCard`).
/// A pull request's or issue's live title, state and author, as a link's hover card shows them.
#[derive(Clone, Debug, PartialEq, Eq)]
struct GitHubDetails {
    title: String,
    state: String,
    author: String,
}

/// A link's hover card; for a pull request or issue of the project's repository it asks GitHub
/// for the title and state when it opens (`GitHubCard`).
struct LinkCardView {
    href: String,
    root: Option<PathBuf>,
    details: Option<Result<GitHubDetails, ()>>,
    _lookup: Option<gpui::Task<()>>,
}

impl LinkCardView {
    fn build(href: String, root: Option<PathBuf>, cx: &mut App) -> gpui::AnyView {
        let preference = cx.try_global::<settings::SettingsStore>().map(|_| settings::get(cx).github_token_source.clone());
        cx.new(|cx| {
            let lookup = Self::lookup(&href, root.as_deref(), preference).map(|lookup| {
                cx.spawn(async move |this, cx| {
                    let found = cx.background_spawn(async move { lookup() }).await;
                    this.update(cx, |this: &mut Self, cx| {
                        this.details = Some(found.ok_or(()));
                        cx.notify();
                    })
                    .ok();
                })
            });
            Self { href, root, details: None, _lookup: lookup }
        })
        .into()
    }

    /// The GitHub call for a pull request or issue of the project's own repository.
    fn lookup(href: &str, root: Option<&std::path::Path>, preference: Option<String>) -> Option<impl FnOnce() -> Option<GitHubDetails> + Send + 'static> {
        use crate::chat_link::{GitHubEntity, LinkTarget};
        let LinkTarget::GitHub(entity) = crate::chat_link::target(href) else { return None };
        let root = root?;
        let repository = crate::chat_link::project_repository(root)?;
        if !entity.belongs_to(&repository) {
            return None;
        }
        let path = root.to_string_lossy().into_owned();
        let (pull_request, number) = match entity {
            GitHubEntity::PullRequest { number, .. } => (true, number as i64),
            GitHubEntity::Issue { number, .. } => (false, number as i64),
            _ => return None,
        };
        Some(move || {
            let token = github_token(preference.as_deref());
            if pull_request {
                let details = github_panel::gh::github_get_pr_details(path, number, token).ok()?;
                Some(GitHubDetails { title: details.title, state: details.state, author: details.author.login })
            } else {
                let details = github_panel::gh::github_get_issue_details(path, number, token).ok()?;
                Some(GitHubDetails { title: details.title, state: details.state, author: details.author.login })
            }
        })
    }
}

#[cfg(not(target_family = "wasm"))]
fn github_token(preference: Option<&str>) -> Option<String> {
    github_panel::auth::find_token(github_panel::gh::TokenSourcePreference::from_setting(preference)).map(|token| token.value)
}

#[cfg(target_family = "wasm")]
fn github_token(_preference: Option<&str>) -> Option<String> {
    None
}

impl Render for LinkCardView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let loading = self._lookup.is_some() && self.details.is_none();
        let details = self.details.clone().and_then(Result::ok);
        link_card(&self.href, self.root.as_deref(), details.as_ref(), loading, cx)
    }
}

fn link_card(href: &str, root: Option<&std::path::Path>, details: Option<&GitHubDetails>, loading: bool, cx: &App) -> ui::HoverCard {
    use crate::chat_link::{GitHubEntity, LinkTarget};
    let colors = colors(cx);
    let mut icon_color = colors.subtle_foreground;
    let (icon, title, meta, hint) = match crate::chat_link::target(href) {
        LinkTarget::GitHub(entity) => {
            let same = root.and_then(crate::chat_link::project_repository).is_some_and(|repository| entity.belongs_to(&repository));
            let state = details.map(|details| details.state.to_uppercase());
            icon_color = match state.as_deref() {
                Some("MERGED") => colors.merged,
                Some("CLOSED") => colors.destructive,
                Some("OPEN") => colors.success,
                _ => colors.subtle_foreground,
            };
            let icon = match entity {
                GitHubEntity::PullRequest { .. } if state.as_deref() == Some("MERGED") => IconName::GitMerge,
                GitHubEntity::PullRequest { .. } => IconName::GitPullRequest,
                GitHubEntity::Issue { .. } => IconName::CircleDot,
                GitHubEntity::Commit { .. } => IconName::GitCommit,
                GitHubEntity::ActionRun { .. } => IconName::Play,
            };
            let hint = if same && !matches!(entity, GitHubEntity::Commit { .. }) { "Opens in Athas" } else { "Opens on GitHub" };
            let reference = entity.reference(same);
            match details {
                Some(details) => {
                    let mut state = details.state.to_lowercase();
                    if let Some(first) = state.get_mut(0..1) {
                        first.make_ascii_uppercase();
                    }
                    let author = (!details.author.is_empty()).then(|| format!("by {}", details.author));
                    let meta = [Some(reference), Some(state), author].into_iter().flatten().collect::<Vec<_>>().join(" · ");
                    (icon, details.title.clone(), Some(meta), hint)
                }
                None => {
                    let url = href.trim().trim_start_matches("https://").trim_start_matches("http://").trim_start_matches("www.").to_string();
                    // The project's own items read their reference alone once the lookup is over.
                    let meta = (loading || !same).then_some(url);
                    (icon, if loading { "Loading…".to_string() } else { reference }, meta, hint)
                }
            }
        }
        LinkTarget::Web { host, .. } => (IconName::Globe, host, Some(href.trim().to_string()), "Opens in your browser"),
        LinkTarget::Mail(address) => (IconName::Globe, address, None, "Opens your mail app"),
        LinkTarget::File { path, line } => {
            let shown = root.and_then(|root| std::path::Path::new(&path).strip_prefix(root).ok()).map_or(path.clone(), |relative| relative.display().to_string());
            (IconName::File, shown, line.map(|line| format!("Line {line}")), "Opens in the editor")
        }
    };
    ui::HoverCard::new().child(
        div()
            .flex()
            .items_start()
            .gap(metrics::space_lg())
            .min_w_0()
            .child(div().mt(metrics::space_xs()).flex_none().child(Icon::new(icon).size(IconSize::Small).color(icon_color)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(div().font_weight(typography::MEDIUM).text_color(colors.foreground).child(title))
                    .children(meta.map(|meta| div().mt(metrics::space_xs()).truncate().text_size(typography::text_sm()).text_color(colors.subtle_foreground).child(meta)))
                    .child(div().mt(metrics::space_md()).text_size(typography::text_sm()).text_color(colors.subtle_foreground).child(hint)),
            ),
    )
}

#[cfg(test)]
mod tests {
    #[test]
    fn an_error_the_reply_already_said_is_not_repeated() {
        use crate::thread::{AgentMessage, Entry};
        let limit = "You've hit your 5-hour limit · resets 7am (Europe/Istanbul)";
        let entries = vec![
            Entry::User(Default::default()),
            Entry::Agent(AgentMessage { text: limit.to_string(), ..Default::default() }),
        ];
        assert_eq!(error_core("Internal error: abc def ghij"), "abc def ghij");
        assert_eq!(error_core("no prefix here at all"), "no prefix here at all");
        assert!(said_already(&entries, &format!("Internal error: {limit}")));
        assert!(said_already(&entries, limit));
        // Something the reply did not say stays, and a few words are too little to match on.
        assert!(!said_already(&entries, "Internal error: the agent stopped unexpectedly"));
        assert!(!said_already(&entries, "Error: nope"));
        // A reply from an earlier turn is not this turn's.
        let earlier = vec![entries[1].clone(), Entry::User(Default::default())];
        assert!(!said_already(&earlier, limit));
    }

    use super::*;

    #[test]
    fn long_output_keeps_its_last_lines() {
        assert_eq!(last_lines("a\nb\nc", 2), "… 1 earlier lines\nb\nc");
    }
}

pub(crate) type LineSpans = Rc<Vec<Vec<(std::ops::Range<usize>, editor::SyntaxKind)>>>;

thread_local! {
    static CODE_SPANS: std::cell::RefCell<std::collections::HashMap<(Option<String>, String), LineSpans>> = Default::default();
}

/// Syntax spans of each line of a reply's code block, by the fence's language; kept per block so
/// a redraw does not parse it again.
pub(crate) fn code_line_spans(language: Option<&str>, code: &str) -> LineSpans {
    let key = (language.map(str::to_string), code.to_string());
    if let Some(spans) = CODE_SPANS.with(|cache| cache.borrow().get(&key).cloned()) {
        return spans;
    }
    let lower = language.unwrap_or_default().to_lowercase();
    let extension = editor::extension_for_language(&lower);
    let path = std::path::Path::new("snippet").with_extension(extension);
    let spans: LineSpans = if language.is_none() { Rc::new(Vec::new()) } else { Rc::new(crate::inline_edit::split_line_spans(editor::highlight_snippet(&path, code), code)) };
    CODE_SPANS.with(|cache| {
        let mut cache = cache.borrow_mut();
        if cache.len() > 256 {
            cache.clear();
        }
        cache.insert(key, spans.clone());
    });
    spans
}

impl SessionView {
    /// The agents a session can run. `hand_off` is for a conversation that has already started:
    /// picking one there hands the work over to it in a new session instead of changing this
    /// one's agent, which cannot be done once it has a history.
    pub(crate) fn agent_choice_entries(&mut self, hand_off: bool, cx: &mut Context<Self>) -> Vec<MenuEntry> {
        let current = crate::canonical_agent(&self.info.agent).to_owned();
        let on_local = builtin::is_builtin(&self.info.agent) && self.session_provider_id(cx).as_deref() == Some(ai_providers::catalog::LOCAL);
        let mut entries: Vec<MenuEntry> = crate::agent_registry::new_chat_agents(cx)
            .into_iter()
            .map(|(id, name)| {
                let view = cx.entity();
                let item = MenuItem::new(name).checked(current == crate::canonical_agent(&id) && !(on_local && builtin::is_builtin(&id)));
                let item = if id == crate::codex::AGENT_ID {
                    item.icon(IconName::BrandOpenai)
                } else {
                    crate::model_vendor::agent_menu_item(item, &id)
                };
                // The session's own agent is where the conversation already is: nothing to
                // hand over to.
                if hand_off && current == crate::canonical_agent(&id) {
                    return MenuEntry::Item(item.disabled(true));
                }
                MenuEntry::Item(item.on_select(move |window, cx| {
                    view.update(cx, |this, cx| if hand_off { this.hand_off_to(&id, window, cx) } else { this.set_agent(id.clone(), cx) });
                }))
            })
            .collect();
        // The models downloaded in Integrations > Models, run by Athas Agent on this machine.
        // Local opens straight onto the downloaded models: picking one is the whole choice.
        let local_models = ai_providers::local::downloaded_models();
        if !hand_off && !local_models.is_empty() {
            let current_model = on_local.then(|| builtin::session_provider(crate::intelligence::task_provider(&settings_or_default(cx), "agent"), &self.transcript).model_id);
            let rows: Vec<MenuEntry> = local_models
                .into_iter()
                .map(|(id, name)| {
                    let view = cx.entity();
                    let checked = current_model.as_deref() == Some(id.as_str());
                    MenuEntry::Item(MenuItem::new(name).checked(checked).on_select(move |_, cx| {
                        if !checked {
                            view.update(cx, |this, cx| this.choose_provider(ai_providers::catalog::LOCAL, &id, cx));
                        }
                    }))
                })
                .collect();
            let item = MenuItem::new("Local").icon(IconName::Laptop).checked(on_local).submenu(rows);
            entries.insert(0, MenuEntry::Item(item));
        }
        if !entries.is_empty() {
            entries.push(MenuEntry::Separator);
        }
        entries.push(MenuEntry::Item(MenuItem::new("More agents…").icon(IconName::Plus).on_select(|_, cx| crate::open_agent_integrations(cx))));
        entries
    }

    /// The provider this session's built-in agent runs on, when it runs the built-in agent.
    fn session_provider_id(&self, cx: &App) -> Option<String> {
        builtin::is_builtin(&self.info.agent).then(|| builtin::session_provider(crate::intelligence::task_provider(&settings_or_default(cx), "agent"), &self.transcript).provider_id)
    }

    /// The local model a session switched to Local starts on: the one chosen last, else the first
    /// downloaded. `None` when nothing is downloaded.
    fn local_model(&self, cx: &App) -> Option<String> {
        let models = ai_providers::local::downloaded_models();
        let settings = settings_or_default(cx);
        let chosen = (settings.ai_provider_id == ai_providers::catalog::LOCAL).then_some(settings.ai_model_id.clone());
        chosen.filter(|chosen| models.iter().any(|(id, _)| id == chosen)).or_else(|| models.first().map(|(id, _)| id.clone()))
    }
}
