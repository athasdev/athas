//! The session's side column: quiet boxes on the right of the conversation (Environment,
//! Context, Changes, Running, Plan, Connectors, Cost), each folding from its title and shown
//! only when it has something to say. The column hides when the session view is narrow, and
//! the session header's toggle puts it away; both choices are kept in the settings. Showing it
//! and putting it away is a movement: the island slides out of the session's right edge over
//! `PANE_MOTION`, as the sidebar and the bottom pane do, rather than appearing between two
//! frames.

use ui::WithScrollbar as _;
use std::{path::PathBuf, time::Duration};

use ui::scale::px;
use gpui::{
    AnyElement, AnyView, App, ClickEvent, Context, Entity, Hsla, IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent, ParentElement,
    Pixels, Render, SharedString, Styled, Subscription, Task, WeakEntity, Window, div, prelude::*, relative,
};
use serde_json::Value;
use theme::ActiveTheme;
use ui::{Button, ButtonSize, ButtonVariant, Icon, IconName, IconSize, metrics, typography};

use crate::{
    SessionView, builtin,
    changes_panel::{ChangesPane, SidePane, SideResource},
    context_budget::estimate_tokens,
    summary::{self, SessionSummary},
    thread::{Entry, PlanStatus, ToolContent, ToolStatus},
};

/// Files listed in the Changes box before "N more".
const MAX_BOX_CHANGES: usize = 8;
/// How wide the rail stands when it has never been dragged, and how far the drag goes either
/// way: narrow enough to leave the conversation its width, wide enough to read a diff in.
pub(crate) const SIDE_WIDTH_DEFAULT: f32 = 288.;
pub(crate) const SIDE_WIDTH_MIN: f32 = 240.;
pub(crate) const SIDE_WIDTH_MAX: f32 = 420.;
/// The divider the pointer grabs between the rail and the pane it opens.
pub(crate) const DIVIDER_WIDTH: f32 = 5.;
/// The pane the rail opens beside itself: wide enough for a diff, and what the drag does to it.
pub(crate) const DETAIL_WIDTH_DEFAULT: f32 = 460.;
pub(crate) const DETAIL_WIDTH_MIN: f32 = 320.;
pub(crate) const DETAIL_WIDTH_MAX: f32 = 900.;

fn stored_width(key: &str, default: f32, min: f32, max: f32, cx: &App) -> f32 {
    if cx.try_global::<settings::SettingsStore>().is_none() {
        return default;
    }
    settings::get(cx).extra.get(key).and_then(Value::as_f64).map_or(default, |width| (width as f32).clamp(min, max))
}

fn store_width(key: &str, width: f32, min: f32, max: f32, cx: &mut App) {
    if cx.try_global::<settings::SettingsStore>().is_none() {
        return;
    }
    let width = f64::from(width.clamp(min, max).round());
    settings::update(cx, |settings| {
        settings.extra.insert(key.into(), Value::from(width));
    });
}

/// The rail's width as it was last left.
pub(crate) fn side_column_width(cx: &App) -> f32 {
    stored_width(WIDTH_KEY, SIDE_WIDTH_DEFAULT, SIDE_WIDTH_MIN, SIDE_WIDTH_MAX, cx)
}

/// The detail pane's width as it was last left.
pub(crate) fn side_detail_width(cx: &App) -> f32 {
    stored_width(DETAIL_WIDTH_KEY, DETAIL_WIDTH_DEFAULT, DETAIL_WIDTH_MIN, DETAIL_WIDTH_MAX, cx)
}
/// Below this width of the session view the column stays hidden.
fn side_min_view_width() -> Pixels { px(900.) }
/// Settings keys: whether the column shows, and the boxes folded away.
const SHOWN_KEY: &str = "agentSessionSidePanel";
const COLLAPSED_KEY: &str = "agentSessionCollapsedBoxes";
/// How wide the user dragged the rail, and the pane it opens.
const WIDTH_KEY: &str = "agentSessionSideWidth";
const DETAIL_WIDTH_KEY: &str = "agentSessionDetailWidth";

/// Whether the session's side column is turned on (it still hides in a narrow view).
pub fn side_panel_shown(cx: &App) -> bool {
    cx.try_global::<settings::SettingsStore>().is_none_or(|_| settings::get(cx).extra.get(SHOWN_KEY).and_then(Value::as_bool).unwrap_or(true))
}

/// Shows or puts away the session's side column (the session header's toggle).
pub fn toggle_side_panel(cx: &mut App) {
    if cx.try_global::<settings::SettingsStore>().is_none() {
        return;
    }
    let shown = side_panel_shown(cx);
    settings::update(cx, |settings| {
        settings.extra.insert(SHOWN_KEY.into(), Value::Bool(!shown));
    });
    cx.refresh_windows();
}

/// Shows the side column with one box unfolded (More actions > Plan).
pub fn reveal_box(id: &str, cx: &mut App) {
    if cx.try_global::<settings::SettingsStore>().is_none() {
        return;
    }
    let mut collapsed = collapsed_boxes(cx);
    collapsed.retain(|box_id| box_id != id);
    settings::update(cx, |settings| {
        settings.extra.insert(SHOWN_KEY.into(), Value::Bool(true));
        settings.extra.insert(COLLAPSED_KEY.into(), Value::Array(collapsed.into_iter().map(Value::String).collect()));
    });
    cx.refresh_windows();
}

/// A drag of one of the island's two edges: where it started and how wide each pane was then.
/// The outer edge widens the rail out of the conversation; the divider between the panes trades
/// width between them, as a sidebar's divider does, leaving the island the width it had.
#[derive(Clone, Copy)]
pub(crate) struct SideDrag {
    start: f32,
    rail: f32,
    detail: f32,
    divider: bool,
}

fn collapsed_boxes(cx: &App) -> Vec<String> {
    if cx.try_global::<settings::SettingsStore>().is_none() {
        return Vec::new();
    }
    settings::get(cx)
        .extra
        .get(COLLAPSED_KEY)
        .and_then(Value::as_array)
        .map(|ids| ids.iter().filter_map(|id| id.as_str().map(str::to_string)).collect())
        .unwrap_or_default()
}

impl SessionView {
    /// The conversation with the side column beside it, when the view is wide enough and the
    /// column is on. The view's width is measured each frame; crossing the threshold redraws.
    pub(crate) fn with_side_column(&mut self, body: AnyElement, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        #[cfg(not(target_family = "wasm"))]
        self.watch_subagents(cx);
        let wide = self.side_wide.unwrap_or_else(|| window.viewport_size().width >= side_min_view_width() + px(300.));
        let on = wide && side_panel_shown(cx);
        let narrow_detail = !wide && side_panel_shown(cx) && self.side_pane.is_some();
        // The column slides out of the session's right edge rather than appearing between two
        // frames. It is still drawn on the way out, so `show` outlives the toggle by the motion.
        let amount = self.side_motion.get_or_insert_with(|| ui::Transition::new(on)).frame(on, window);
        let show = on || amount > 0.001;
        let rail_width = self.side_width.unwrap_or_else(|| side_column_width(cx));
        let detail_width = self.detail_width.unwrap_or_else(|| side_detail_width(cx));
        // The rail is the sidebar of what it opens: the detail pane stands beside it in the same
        // island, and the edge the pointer grabs resizes whichever pane that edge belongs to.
        let detail = self.side_pane.clone().filter(|_| show && !narrow_detail).map(|pane| self.render_side_detail(pane, window, cx));
        let open = detail.is_some();
        let dragging = self.side_drag.is_some();
        let colors = cx.theme().colors.clone();
        let side = show.then(|| {
            let view = match &self.side_boxes {
                Some(view) => view.clone(),
                None => {
                    let session = cx.entity();
                    let this: &SessionView = self;
                    let view = cx.new(|cx| SessionDockView::new(&session, this, cx));
                    self.side_boxes = Some(view.clone());
                    view
                }
            };
            // The rail floats: an island set into the session rather than a slab against its
            // edge, with the one gutter around it and the floating ring and shadow. Closed it is
            // as tall as the boxes it holds and no taller; open it takes the height the diff
            // beside it wants.
            let (grab_rail, grab_detail) = (rail_width, detail_width);
            let column = div()
                .flex()
                .flex_none()
                .flex_col()
                .h_full()
                .min_h_0()
                .py(metrics::workbench_gap())
                .pr(metrics::workbench_gap())
                .child(
                    div()
                        .relative()
                        .flex()
                        .when(open, |this| this.flex_1().min_h_0())
                        .when(!open, |this| this.flex_none())
                        .child(
                            div()
                                .flex()
                                .flex_none()
                                .flex_row()
                                .min_h_0()
                                .overflow_hidden()
                                .rounded(metrics::island_radius())
                                .bg(colors.surface)
                                .shadow(cx.theme().shadows.popover.clone())
                                .child(div().flex().flex_col().flex_none().w(px(rail_width)).min_h_0().child(AnyView::from(view)))
                                .when(open, |this| {
                                    this.child(
                                        div()
                                            .id("session-side-divider")
                                            .flex()
                                            .flex_none()
                                            .justify_center()
                                            .w(px(DIVIDER_WIDTH))
                                            .h_full()
                                            .cursor_col_resize()
                                            .group("session-side-divider")
                                            .child(
                                                div()
                                                    .w(px(1.))
                                                    .h_full()
                                                    .bg(colors.divider)
                                                    .when(dragging, |this| this.bg(colors.primary))
                                                    .group_hover("session-side-divider", move |style| style.bg(colors.border_strong)),
                                            )
                                            .on_mouse_down(
                                                MouseButton::Left,
                                                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                                                    cx.stop_propagation();
                                                    this.side_drag =
                                                        Some(SideDrag { start: f32::from(event.position.x), rail: grab_rail, detail: grab_detail, divider: true });
                                                    cx.notify();
                                                }),
                                            ),
                                    )
                                })
                                .children(detail.map(|detail| div().flex().flex_col().flex_none().w(px(detail_width)).min_h_0().child(detail))),
                        )
                        // The edge that resizes the rail lies along the island's own left edge
                        // rather than taking a strip of the gutter: the gutter belongs to the
                        // conversation, so the transcript's scrollbar runs down it and rests
                        // against the island instead of hanging in the gap. Added after the
                        // island so the grab is on top of it, with its line out in the gutter.
                        .child(
                            div()
                                .id("session-side-resize")
                                .group("session-side-handle")
                                .absolute()
                                .left_0()
                                .top_0()
                                .h_full()
                                .w(metrics::workbench_gap())
                                .cursor_col_resize()
                                .child(
                                    div()
                                        .absolute()
                                        .top_0()
                                        .left(-(metrics::workbench_gap() / 2.))
                                        .w(px(1.))
                                        .h_full()
                                        .when(dragging, |this| this.bg(colors.primary))
                                        .group_hover("session-side-handle", move |style| style.bg(colors.border_strong)),
                                )
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                                        cx.stop_propagation();
                                        this.side_drag =
                                            Some(SideDrag { start: f32::from(event.position.x), rail: grab_rail, detail: grab_detail, divider: false });
                                        cx.notify();
                                    }),
                                ),
                        ),
                );
            // The column keeps its full width throughout and a window on it opens from the
            // session's edge, so nothing inside reflows as it moves: the island slides out from
            // the right rather than being squeezed into shape.
            let full = px(rail_width + if open { DIVIDER_WIDTH + detail_width } else { 0. }) + metrics::workbench_gap();
            div()
                .flex()
                .flex_none()
                .flex_row()
                .justify_end()
                .h_full()
                .min_h_0()
                .overflow_hidden()
                .w(full * amount)
                .child(div().flex().flex_none().flex_row().w(full).h_full().min_h_0().child(column))
                .into_any_element()
        });
        let weak = cx.weak_entity();
        let measured = self.side_wide;
        div()
            .relative()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_row()
            // The drag runs over the conversation, so the move and the release are watched here
            // rather than on the handle the pointer has already left.
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                let Some(drag) = this.side_drag else { return };
                if !event.dragging() {
                    this.side_drag = None;
                    cx.notify();
                    return;
                }
                let moved = f32::from(event.position.x) - drag.start;
                let (rail, detail) = if drag.divider {
                    // The divider trades: the rail gives the pane what it loses, and the island
                    // stays the width it was.
                    let total = drag.rail + drag.detail;
                    let rail = (drag.rail + moved).clamp(SIDE_WIDTH_MIN, SIDE_WIDTH_MAX.min(total - DETAIL_WIDTH_MIN));
                    (rail, Some(total - rail))
                } else {
                    // The outer edge widens the rail out of the conversation's side.
                    ((drag.rail - moved).clamp(SIDE_WIDTH_MIN, SIDE_WIDTH_MAX), None)
                };
                if this.side_width != Some(rail) || detail.is_some_and(|detail| this.detail_width != Some(detail)) {
                    this.side_width = Some(rail);
                    if let Some(detail) = detail {
                        this.detail_width = Some(detail);
                    }
                    cx.notify();
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if this.side_drag.take().is_none() {
                        return;
                    }
                    // Kept only when the drag ends: a setting written every frame would redraw
                    // every window of the app as the pointer moves.
                    if let Some(width) = this.side_width {
                        store_width(WIDTH_KEY, width, SIDE_WIDTH_MIN, SIDE_WIDTH_MAX, cx);
                    }
                    if let Some(width) = this.detail_width {
                        store_width(DETAIL_WIDTH_KEY, width, DETAIL_WIDTH_MIN, DETAIL_WIDTH_MAX, cx);
                    }
                    cx.notify();
                }),
            )
            .child(
                gpui::canvas(
                    move |bounds, _, cx| {
                        let now = bounds.size.width >= side_min_view_width();
                        if measured != Some(now) {
                            cx.defer(move |cx| {
                                weak.update(cx, |this, cx| {
                                    if this.side_wide != Some(now) {
                                        this.side_wide = Some(now);
                                        cx.notify();
                                    }
                                })
                                .ok();
                            });
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .child(div().flex_1().min_w_0().min_h_0().flex().flex_col().child(match self.side_pane.clone() {
                Some(pane) if narrow_detail => self.render_side_detail(pane, window, cx),
                _ => body,
            }))
            .children(side)
            // The transcript's bar runs down the session's own right edge, the whole height of
            // it: past the column beside the conversation and past the composer below it, so it
            // is where a window's scrollbar is rather than stopping short against the box the
            // prompt is typed into. The fades stay on the transcript, which is what is clipped.
            .when(!narrow_detail, |this| this.child(ui::Scrollbar::list("transcript-scrollbar", &self.list)))
            .into_any_element()
    }
}

/// The Context box's reading: tokens in the window, its size, and what fills it.
#[derive(Clone, Debug, PartialEq)]
struct ContextState {
    used: u64,
    /// 0 when the agent does not say how big its window is.
    size: u64,
    /// The count is Athas's estimate, not the agent's.
    estimated: bool,
    /// What fills the window, largest first, estimated from the conversation.
    parts: Vec<(&'static str, u64)>,
    can_compact: bool,
    running: bool,
}

fn entry_tokens(entry: &Entry) -> u64 {
    let tokens = match entry {
        Entry::User(message) => estimate_tokens(&message.text),
        Entry::Agent(message) => estimate_tokens(&message.text),
        Entry::Thought(thought) => estimate_tokens(&thought.text),
        Entry::ToolCall(call) => {
            let content = call.content.iter().map(|content| match content {
                ToolContent::Text { text } => estimate_tokens(text),
                ToolContent::Diff { old_text, new_text, .. } => estimate_tokens(new_text) + old_text.as_deref().map_or(0, estimate_tokens),
                ToolContent::Terminal { .. } => 0,
            }).sum::<usize>();
            estimate_tokens(&call.title) + content + call.terminal_output.as_deref().map_or(0, estimate_tokens)
        }
        Entry::Notice(_) => 0,
    };
    tokens as u64
}

impl ContextState {
    fn of(session: &SessionView, summary: &SessionSummary) -> Option<Self> {
        let (mut messages, mut tools, mut thinking) = (0u64, 0u64, 0u64);
        for entry in &session.transcript.entries {
            let tokens = entry_tokens(entry);
            match entry {
                Entry::User(_) | Entry::Agent(_) => messages += tokens,
                Entry::Thought(_) => thinking += tokens,
                Entry::ToolCall(_) => tools += tokens,
                Entry::Notice(_) => {}
            }
        }
        let rules = session.rules_budget.as_ref().map_or(0, |(_, rules)| estimate_tokens(rules) as u64);
        let mut parts: Vec<(&'static str, u64)> = vec![("Messages", messages), ("Tool results", tools), ("Thinking", thinking), ("Project rules", rules)];
        let estimate: u64 = parts.iter().map(|(_, tokens)| tokens).sum();
        let (used, size, estimated) = match summary.context {
            Some(context) => (context.used, context.size, false),
            None if estimate > 0 => (estimate, 0, true),
            None => return None,
        };
        if !estimated {
            // The agent's count is the truth: the estimate is scaled into it, and what is left
            // is its own instructions and tools.
            if estimate > used && estimate > 0 {
                let scale = used as f64 / estimate as f64;
                for part in &mut parts {
                    part.1 = (part.1 as f64 * scale) as u64;
                }
            }
            let counted: u64 = parts.iter().map(|(_, tokens)| tokens).sum();
            parts.push(("System and tools", used.saturating_sub(counted)));
        }
        parts.retain(|(_, tokens)| *tokens > 0);
        parts.sort_by(|a, b| b.1.cmp(&a.1));
        let can_compact = builtin::is_builtin(&session.info.agent) || session.transcript.commands.iter().any(|command| command.name == "compact");
        Some(Self { used, size, estimated, parts, can_compact, running: session.is_running() })
    }

    fn percent(&self) -> Option<f32> {
        (self.size > 0).then(|| (self.used as f32 / self.size as f32 * 100.).clamp(0., 100.))
    }
}

pub struct SessionDockView {
    session: WeakEntity<SessionView>,
    summary: SessionSummary,
    agent_id: String,
    /// Where this session's commands run, and what else they could run on. Read from the session
    /// when the boxes refresh, never during a draw.
    #[cfg(not(target_family = "wasm"))]
    sandbox: Option<crate::thread::SandboxTarget>,
    #[cfg(not(target_family = "wasm"))]
    sandbox_choices: Vec<crate::session_view::SandboxChoice>,
    /// The sandbox the session is in right now, once its first command has made one.
    #[cfg(not(target_family = "wasm"))]
    sandbox_live: Option<String>,
    /// What the sandbox is busy with, while it is.
    #[cfg(not(target_family = "wasm"))]
    sandbox_work: Option<gpui::SharedString>,
    #[cfg(not(target_family = "wasm"))]
    sandbox_error: Option<gpui::SharedString>,
    terminals: Vec<usize>,
    context: Option<ContextState>,
    skipped_mcp: Vec<String>,
    pull_request: Option<crate::pull_request::BranchPullRequest>,
    /// The file the rail has open beside itself, so its row can show as the open one. Read off
    /// the session when the boxes refresh, never during a draw.
    side_pane: Option<SidePane>,
    selected: Vec<PathBuf>,
    touched: Vec<PathBuf>,
    folders: Vec<EnvironmentFolder>,
    discovery: Option<Task<()>>,
    refresh: Option<Task<()>>,
    _observe: Subscription,
}

impl SessionDockView {
    /// `current` is the session's state now: the view is made while the session draws.
    pub(crate) fn new(session: &Entity<SessionView>, current: &SessionView, cx: &mut Context<Self>) -> Self {
        let observe = cx.observe(session, |this, _, cx| this.schedule_refresh(cx));
        let mut this = Self {
            session: session.downgrade(),
            summary: SessionSummary::default(),
            agent_id: current.info.agent.clone(),
            #[cfg(not(target_family = "wasm"))]
            sandbox: None,
            #[cfg(not(target_family = "wasm"))]
            sandbox_choices: Vec::new(),
            #[cfg(not(target_family = "wasm"))]
            sandbox_live: None,
            #[cfg(not(target_family = "wasm"))]
            sandbox_work: None,
            #[cfg(not(target_family = "wasm"))]
            sandbox_error: None,
            terminals: Vec::new(),
            context: None,
            skipped_mcp: Vec::new(),
            pull_request: None,
            side_pane: None,
            selected: current.selected_folders(),
            touched: Vec::new(),
            folders: Vec::new(),
            discovery: None,
            refresh: None,
            _observe: observe,
        };
        this.read_session(current);
        this.discover_folders(cx);
        this
    }

    fn read_session(&mut self, session: &SessionView) -> (bool, bool) {
        let summary = session.summary();
        let touched = touched_paths(session);
        let folders_changed = touched != self.touched;
        self.touched = touched;
        let context = ContextState::of(session, &summary);
        let pull_request = session.pull_request().cloned();
        #[cfg(not(target_family = "wasm"))]
        let sandbox = session.sandbox_target();
        #[cfg(not(target_family = "wasm"))]
        let choices = session.environments().to_vec();
        #[cfg(not(target_family = "wasm"))]
        let live = session.sandbox_live_id();
        #[cfg(not(target_family = "wasm"))]
        let work = session.sandbox_work();
        #[cfg(not(target_family = "wasm"))]
        let sandbox_error = session.sandbox_error();
        #[cfg(not(target_family = "wasm"))]
        let sandbox_changed =
            sandbox != self.sandbox
                || choices != self.sandbox_choices
                || live != self.sandbox_live
                || work != self.sandbox_work
                || sandbox_error != self.sandbox_error;
        #[cfg(target_family = "wasm")]
        let sandbox_changed = false;
        let terminals = session.tools.terminal_ids();
        let side_pane = session.side_pane.clone();
        let changed = folders_changed || summary != self.summary || self.agent_id != session.info.agent
            || terminals != self.terminals
            || context != self.context
            || session.skipped_mcp != self.skipped_mcp
            || pull_request != self.pull_request
            || side_pane != self.side_pane
            || sandbox_changed;
        if changed {
            #[cfg(not(target_family = "wasm"))]
            {
                self.sandbox = sandbox;
                self.sandbox_choices = choices;
                self.sandbox_live = live;
                self.sandbox_work = work;
                self.sandbox_error = sandbox_error;
            }
            self.agent_id = session.info.agent.clone();
            self.summary = summary;
            self.terminals = terminals;
            self.context = context;
            self.skipped_mcp = session.skipped_mcp.clone();
            self.pull_request = pull_request;
            self.side_pane = side_pane;
        }
        (changed, folders_changed)
    }

    fn discover_folders(&mut self, cx: &mut Context<Self>) {
        let selected = self.selected.clone();
        let touched = self.touched.clone();
        let open: Vec<_> = workbench_api::projects(cx).open.into_iter().map(PathBuf::from).collect();
        if self.folders.is_empty() {
            self.folders = selected.iter().map(|path| EnvironmentFolder { path: path.clone(), git: None }).collect();
        }
        self.discovery = Some(cx.spawn(async move |this, cx| {
            let found = cx.background_spawn(async move {
                let mut found: Vec<_> = selected.iter().map(|path| (path.clone(), git_panel::discover_repository(path))).collect();
                let mut seen = std::collections::HashSet::new();
                for path in touched {
                    let path = crate::acp::host::real_path(&path);
                    let Some(dir) = (if path.is_dir() { Some(path.as_path()) } else { path.parent() }) else { continue };
                    if !seen.insert(dir.to_owned()) || selected.iter().any(|root| dir.starts_with(root)) {
                        continue;
                    }
                    let repo = git_panel::discover_repository(dir);
                    let root = repo.as_ref().map(|r| r.root())
                        .or_else(|| open.iter().filter(|root| dir.starts_with(root)).max_by_key(|p| p.components().count()).map(|p| p.as_path()))
                        .unwrap_or(dir);
                    if !found.iter().any(|(path, existing)| path == root || existing.as_ref().is_some_and(|r| r.root() == root)) {
                        found.push((root.to_owned(), repo));
                    }
                }
                found
            }).await;
            this.update(cx, |this, cx| {
                this.folders = found.into_iter().map(|(path, repo)| {
                    let git = repo.map(|repo| {
                        let store = git_panel::GitStore::for_repository(repo, cx);
                        let subscription = cx.subscribe(&store, |_, _, _: &git_panel::GitStoreEvent, cx| cx.notify());
                        (store, subscription)
                    });
                    EnvironmentFolder { path, git }
                }).collect();
                cx.notify();
            }).ok();
        }));
    }

    /// The first row of the Environment box: where this session's commands run. With a sandbox
    /// integration installed it is the choice itself, not a label -- "This Mac" is a place, and
    /// the place is what a reader wants to change when they read it.
    fn location_row(&self, icon: IconName, place: String, cx: &mut Context<Self>) -> AnyElement {
        #[cfg(not(target_family = "wasm"))]
        if !self.sandbox_choices.is_empty() {
            let colors = cx.theme().colors.clone();
            let target = self.sandbox.as_ref();
            let chosen = target.and_then(|target| self.sandbox_choices.iter().find(|choice| choice.id == target.provider));
            // The provider's own mark where the laptop would be, so the row looks like the place
            // it names.
            let leading: AnyElement = match chosen.and_then(|choice| choice.icon.as_ref()) {
                Some(icon) => icon.render(IconSize::XSmall.pixels(), cx.theme().colors.foreground),
                None => Icon::new(match chosen {
                    // Somebody's computer, a sandbox, or this machine -- three places, three marks.
                    Some(choice) if choice.machine => IconName::Monitor,
                    Some(_) => IconName::Cube,
                    None => icon,
                })
                .size(IconSize::XSmall)
                .color(colors.subtle_foreground)
                .into_any_element(),
            };
            // The provider and which of its sandboxes -- the one running, else the one picked,
            // else a plain word for "chosen, but nothing has run in it yet". A session that has
            // not run a command has no sandbox, and saying so beats implying it has one.
            // What it is doing while it does it, else which sandbox it is, else that it is only
            // a destination so far.
            let label = match chosen {
                // A machine's name is the whole answer: there is no sandbox inside it to name,
                // and its connection id is the name said twice.
                Some(choice) if choice.machine => match self.sandbox_work.clone() {
                    Some(work) => format!("{} · {work}", choice.name),
                    None => choice.name.clone(),
                },
                Some(choice) => {
                    let which = self
                        .sandbox_work
                        .clone()
                        .map(|work| work.to_string())
                        .or_else(|| self.sandbox_live.clone())
                        .or_else(|| target.and_then(|target| target.sandbox.clone()));
                    format!("{} · {}", choice.name, which.unwrap_or_else(|| "not started".into()))
                }
                None => place,
            };
            let session = self.session.clone();
            // Built by hand rather than through `row`: the chevron belongs against the label it
            // opens, not pushed to the far edge of the box by a row that fills the space.
            return div()
                .id("env-location")
                .role(gpui::Role::Button)
                .aria_label(label.clone())
                .flex()
                .items_center()
                .px(metrics::chrome_padding_inline())
                .gap(metrics::chrome_gap())
                .min_w_0()
                .min_h(px(24.))
                .rounded(ui::metrics::radius_md())
                .text_size(typography::text_sm())
                .text_color(colors.muted_foreground)
                .hover(|style| style.text_color(colors.foreground))
                .child(div().flex().flex_none().child(leading))
                .child(div().min_w_0().truncate().child(label))
                .child(Icon::new(IconName::ChevronDown).size(IconSize::XSmall).color(colors.subtle_foreground))
                .when_some(self.sandbox_error.clone(), |this, error| this.tooltip(ui::Tooltip::text(error)))
                .on_click(move |event: &gpui::ClickEvent, window, cx| {
                    let position = event.position();
                    session.update(cx, |session, cx| session.deploy_environment_menu(position, window, cx)).ok();
                })
                .into_any_element();
        }
        row(Some(icon), place, None, None, cx).px(metrics::chrome_padding_inline()).into_any_element()
    }

    /// Streaming changes the session many times a second; the boxes follow a few times a second.
    fn schedule_refresh(&mut self, cx: &mut Context<Self>) {
        if self.refresh.is_some() {
            return;
        }
        self.refresh = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(200)).await;
            this.update(cx, |this, cx| {
                this.refresh = None;
                let Some(session) = this.session.upgrade() else { return };
                let (changed, folders_changed) = this.read_session(session.read(cx));
                if changed {
                    if folders_changed {
                        this.discover_folders(cx);
                    }
                    for folder in &this.folders {
                        if let Some((store, _)) = &folder.git {
                            store.update(cx, |store, cx| store.schedule(cx));
                        }
                    }
                    cx.notify();
                }
            })
            .ok();
        }));
    }

    pub(crate) fn with_session(&self, cx: &mut Context<Self>, f: impl FnOnce(&mut SessionView, &mut Context<SessionView>)) {
        if let Some(session) = self.session.upgrade() {
            session.update(cx, f);
        }
    }

    fn toggle(&mut self, id: &'static str, cx: &mut Context<Self>) {
        let mut collapsed = collapsed_boxes(cx);
        if collapsed.iter().any(|box_id| box_id == id) {
            collapsed.retain(|box_id| box_id != id);
        } else {
            collapsed.push(id.to_string());
        }
        if cx.try_global::<settings::SettingsStore>().is_some() {
            settings::update(cx, |settings| {
                settings.extra.insert(COLLAPSED_KEY.into(), Value::Array(collapsed.into_iter().map(Value::String).collect()));
            });
        }
        cx.notify();
    }

    /// One box: a quiet title that folds it, a short reading beside the title, and its rows.
    fn section(
        &self,
        id: &'static str,
        title: &'static str,
        reading: Option<AnyElement>,
        rows: Vec<AnyElement>,
        collapsed: &[String],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let colors = cx.theme().colors.clone();
        let expanded = !collapsed.iter().any(|box_id| box_id == id);
        let group = SharedString::from(format!("side-box-{id}"));
        // Flat inside the rail: the rail is the surface the boxes sit on, so each is a section of
        // it with a hairline between, not a tinted card nested in a tinted card.
        div()
            .flex()
            .flex_col()
            .min_w_0()
            .px(metrics::pane_inset() - metrics::chrome_padding_inline())
            .py(metrics::space_md())
            .child(
                div()
                    .id(SharedString::from(format!("side-box-title-{id}")))
                    .role(gpui::Role::Button)
                    .aria_label(title)
                    .aria_expanded(expanded)
                    .children(ui::inspect::mark(ui::inspect::Role::Button, || title.into()))
                    .group(group.clone())
                    .px(metrics::chrome_padding_inline())
                    .flex()
                    .items_center()
                    .gap(metrics::space())
                    .h(px(18.))
                    .text_size(typography::text_caption())
                    .text_color(colors.subtle_foreground)
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.toggle(id, cx)))
                    .child(div().font_weight(typography::MEDIUM).hover(|style| style.text_color(colors.muted_foreground)).child(title))
                    .child(
                        div()
                            .invisible()
                            .group_hover(group, |style| style.visible())
                            .child(Icon::new(if expanded { IconName::ChevronDown } else { IconName::ChevronRight }).size(IconSize::XSmall).color(colors.subtle_foreground)),
                    )
                    .child(div().flex_1())
                    .children(reading),
            )
            .children(ui::disclosure(
                SharedString::from(format!("side-box-body-{id}")),
                expanded,
                div().flex().flex_col().min_w_0().gap(metrics::space_xs()).pt(metrics::space_md()).children(rows),
                window,
                cx,
            ))
            .into_any_element()
    }
}

/// The enabled MCP servers from the settings, which go along to the session's agent.
fn connectors(cx: &App) -> Vec<String> {
    let Some(_) = cx.try_global::<settings::SettingsStore>() else { return Vec::new() };
    settings::get(cx)
        .mcp_servers
        .iter()
        .filter_map(|value| serde_json::from_value::<ai_mcp::McpServerSetting>(value.clone()).ok())
        .filter(|server| server.enabled && !server.name.trim().is_empty())
        .map(|server| server.name.trim().to_string())
        .collect()
}

/// The context fill at which the Context box offers "Compact session".
const COMPACT_SUGGEST_PERCENT: f32 = 70.;

/// A plain row: an icon, a label (with a quieter line under it), and a value at the end.
fn row(icon: Option<IconName>, label: impl Into<SharedString>, detail: Option<String>, trailing: Option<AnyElement>, cx: &App) -> gpui::Div {
    row_with(icon, label, detail, false, trailing, cx)
}

/// A row whose quieter text sits beside the label, on the same line.
struct EnvironmentFolder {
    path: PathBuf,
    git: Option<(Entity<git_panel::GitStore>, Subscription)>,
}

fn touched_paths(session: &SessionView) -> Vec<PathBuf> {
    let mut paths = std::collections::BTreeSet::new();
    let Some(cwd) = session.info().cwd.as_deref() else { return Vec::new() };
    let selected = session.selected_folders();
    for entry in &session.transcript.entries {
        let crate::thread::Entry::ToolCall(call) = entry else { continue };
        let locations = call.locations.iter().map(|location| &location.path);
        for path in locations.chain(call.diffs().map(|(path, _, _)| path)) {
            let path = cwd.join(path);
            let outside = !selected.iter().any(|root| path.starts_with(root));
            if path.is_absolute() && (outside || path.components().any(|part| part == std::path::Component::ParentDir)) {
                paths.insert(path);
            }
        }
    }
    paths.into_iter().collect()
}

impl EnvironmentFolder {
    fn row(&self, index: usize, fallback: Option<String>, pane: &Option<SidePane>, cx: &Context<SessionDockView>) -> AnyElement {
        let name = self.path.file_name().unwrap_or(self.path.as_os_str()).to_string_lossy().into_owned();
        let mut row = ui::SidebarListItem::new(("env-folder", index), name).leading_icon(IconName::Folder);
        let store = self.git.as_ref().map(|(store, _)| store.read(cx));
        let status = store.and_then(|store| store.status()?.as_ref().ok());
        if let Some(branch) = status.map(|tree| tree.branch.clone()).filter(|s| !s.is_empty()).or(fallback) {
            row = row.detail(branch);
        }
        if let Some(store) = store {
            let root = store.repository().root().to_owned();
            if let Some(tree) = status {
                let (added, deleted) = tree.stats.iter().fold((0, 0), |(a, d), stat| (a + stat.additions, d + stat.deletions));
                row = row.trailing(diff_stats(added, deleted, true, cx));
            }
            let resource = SideResource::Repository(root);
            row = row.active(resource.selected(pane)).on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                this.with_session(cx, |session, cx| session.toggle_resource(resource.clone(), window, cx));
            }));
        }
        row.into_any_element()
    }
}

fn row_with(icon: Option<IconName>, label: impl Into<SharedString>, detail: Option<String>, inline: bool, trailing: Option<AnyElement>, cx: &App) -> gpui::Div {
    let leading = icon.map(|icon| Icon::new(icon).size(IconSize::XSmall).color(cx.theme().colors.subtle_foreground).into_any_element());
    row_parts(leading, label, detail, inline, trailing, cx)
}

/// A changed file's row: the icon theme's icon for it, its name and folder on one line.
fn file_row(name: String, folder: Option<String>, trailing: Option<AnyElement>, cx: &App) -> gpui::Div {
    let icon = extensions::file_icon(&name, IconSize::XSmall.pixels(), cx)
        .unwrap_or_else(|| Icon::new(IconName::File).size(IconSize::XSmall).color(cx.theme().colors.subtle_foreground).into_any_element());
    row_parts(Some(icon), name, folder, true, trailing, cx)
}

fn row_parts(leading: Option<AnyElement>, label: impl Into<SharedString>, detail: Option<String>, inline: bool, trailing: Option<AnyElement>, cx: &App) -> gpui::Div {
    let colors = &cx.theme().colors;
    let detail = detail.map(|detail| div().truncate().text_size(typography::text_caption()).text_color(colors.subtle_foreground).child(detail));
    div()
        .flex()
        .items_center()
        .gap(metrics::chrome_gap())
        .min_w_0()
        .min_h(px(24.))
        .text_size(typography::text_sm())
        .text_color(colors.muted_foreground)
        .children(leading.map(|leading| div().flex().flex_none().child(leading)))
        .child(if inline {
            div()
                .flex()
                .items_baseline()
                .gap(metrics::space())
                .flex_1()
                .min_w_0()
                .child(div().truncate().child(label.into()))
                .children(detail.map(|detail| detail.flex_1().min_w_0()))
        } else {
            div().flex().flex_col().flex_1().min_w_0().child(div().truncate().child(label.into())).children(detail)
        })
        .children(trailing.map(|trailing| div().flex().flex_none().items_center().child(trailing)))
}

/// A thin bar of coloured segments over the track; `fractions` add up to at most 1.
fn reading(text: impl Into<SharedString>, cx: &App) -> AnyElement {
    div().text_size(typography::text_caption()).text_color(cx.theme().colors.subtle_foreground).child(text.into()).into_any_element()
}

fn diff_stats(additions: usize, deletions: usize, show_zero: bool, cx: &App) -> AnyElement {
    let colors = &cx.theme().colors;
    div()
        .flex()
        .gap(metrics::space_sm())
        .text_size(typography::text_caption())
        .when(show_zero || additions > 0, |this| this.child(div().text_color(colors.git_added).child(format!("+{additions}"))))
        .when(show_zero || deletions > 0, |this| this.child(div().text_color(colors.git_deleted).child(format!("−{deletions}"))))
        .into_any_element()
}

fn segmented_bar(segments: &[(f32, Hsla)], cx: &App) -> AnyElement {
    div()
        .flex()
        .h(px(4.))
        .w_full()
        .rounded(ui::metrics::radius_sm())
        .overflow_hidden()
        .bg(cx.theme().colors.divider)
        .children(segments.iter().filter(|(fraction, _)| *fraction > 0.).map(|(fraction, color)| div().h_full().flex_none().bg(*color).w(relative(fraction.clamp(0., 1.)))))
        .into_any_element()
}

fn dot(color: Hsla) -> AnyElement {
    div().size(IconSize::XSmall.pixels()).flex_none().flex().items_center().justify_center().child(div().size(metrics::space()).rounded_full().bg(color)).into_any_element()
}

fn location_of(workspace: &std::path::Path) -> (IconName, String) {
    let workspace = workspace.to_string_lossy();
    if let Some(rest) = workspace.strip_prefix("remote://") {
        (IconName::Remote, format!("SSH · {}", rest.split('/').next().unwrap_or_default()))
    } else if let Some(rest) = workspace.strip_prefix("wsl://") {
        (IconName::TerminalWindow, format!("WSL · {}", rest.split('/').next().unwrap_or_default()))
    } else {
        (IconName::Laptop, crate::session_view::local_machine_name())
    }
}

impl Render for SessionDockView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let summary = self.summary.clone();
        let colors = cx.theme().colors.clone();
        let collapsed = collapsed_boxes(cx);
        let mut boxes = Vec::new();

        let mut environment: Vec<AnyElement> = Vec::new();
        if let Some(info) = &summary.environment {
            let (icon, place) = location_of(&info.workspace);
            environment.push(self.location_row(icon, place, cx));
            for (index, folder) in self.folders.iter().enumerate() {
                let fallback = if folder.path == info.workspace { info.branch.clone() } else { None };
                environment.push(folder.row(index, fallback, &self.side_pane, cx));
            }
            if let Some(pull_request) = self.pull_request.clone() {
                let resource = SideResource::PullRequest(pull_request.number);
                environment.push(
                    ui::SidebarListItem::new("env-pull-request", pull_request.title.clone())
                        .leading_icon(IconName::GitPullRequest)
                        .detail(format!("#{} · {}", pull_request.number, pull_request.head_ref))
                        .trailing(reading(pull_request.state_label(), cx))
                        .active(resource.selected(&self.side_pane))
                        .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                            this.with_session(cx, |session, cx| session.toggle_resource(resource.clone(), window, cx));
                        }))
                        .into_any_element(),
                );
            }
        }
        if !environment.is_empty() {
            boxes.push(self.section("environment", "Environment", None, environment, &collapsed, window, cx));
        }

        if !summary.subagents.is_empty() {
            let count = ui::Badge::new(summary.subagents.len().to_string()).into_any_element();
            let rows = summary.subagents.iter().enumerate().map(|(index, agent)| {
                let id = agent.id.clone();
                let selected = matches!(&self.side_pane, Some(SidePane::Subagent(open)) if open == &id);
                let state = match agent.state {
                    summary::SubagentState::Running => crate::render::busy_spinner(("side-subagent-spinner", index), colors.primary),
                    summary::SubagentState::Done => Icon::new(IconName::CheckCircle).size(IconSize::XSmall).color(colors.success).into_any_element(),
                    _ => reading(agent.state.label(), cx),
                };
                let mut hint = format!("{} · {} · {}", agent.task, agent.kind, agent.state.label());
                if let Some(duration) = &agent.duration {
                    hint.push_str(&format!(" · {duration}"));
                }
                ui::SidebarListItem::new(("side-subagent", index), agent.task.clone())
                    .leading(crate::model_vendor::agent_mark(&self.agent_id, IconSize::XSmall.pixels(), colors.muted_foreground))
                    .active(selected)
                    .text_tooltip(hint)
                    .trailing(state)
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.with_session(cx, |session, cx| session.toggle_subagent(&id, cx));
                    }))
                    .into_any_element()
            }).collect();
            boxes.push(self.section("subagents", "Subagents", Some(count), rows, &collapsed, window, cx));
        }

        if let Some(context) = self.context.clone() {
            let percent = context.percent();
            let palette = [colors.primary, colors.merged, colors.warning, colors.success, colors.info];
            let mut rows: Vec<AnyElement> = Vec::new();
            let headline = match percent {
                Some(percent) => format!("{}% used", percent.round()),
                None if context.estimated => format!("About {} tokens", summary::format_tokens(context.used)),
                None => format!("{} tokens", summary::format_tokens(context.used)),
            };
            let amount = (context.size > 0).then(|| format!("{} / {}", summary::format_tokens(context.used), summary::format_tokens(context.size)));
            rows.push(
                ui::SidebarListItem::new("inspect-context", headline)
                    .active(self.side_pane == Some(SidePane::Context))
                    .trailing(div().flex().items_center().gap(metrics::space_sm())
                        .children(amount.map(|value| reading(value, cx)))
                        .child(Icon::new(IconName::ChevronRight).size(IconSize::XSmall).color(colors.subtle_foreground)))
                    .text_tooltip("Inspect context")
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.with_session(cx, |session, cx| session.toggle_tool(SidePane::Context, cx));
                    }))
                    .into_any_element(),
            );
            let total = if context.size > 0 { context.size } else { context.used.max(1) };
            let segments: Vec<(f32, Hsla)> = context.parts.iter().enumerate().map(|(index, (_, tokens))| (*tokens as f32 / total as f32, palette[index % palette.len()])).collect();
            rows.push(div().px(metrics::chrome_padding_inline()).pt(metrics::space()).pb(metrics::space_md()).child(segmented_bar(&segments, cx)).into_any_element());
            for (index, (label, tokens)) in context.parts.iter().enumerate() {
                rows.push(
                    div()
                        .flex()
                        .items_center()
                        .px(metrics::chrome_padding_inline())
                        .gap(metrics::chrome_gap())
                        .min_w_0()
                        .child(dot(palette[index % palette.len()]))
                        .child(row(None, *label, None, Some(reading(summary::format_tokens(*tokens), cx)), cx).min_h(px(22.)).flex_1())
                        .into_any_element(),
                );
            }
            if context.size > context.used {
                rows.push(
                    div()
                        .flex()
                        .items_center()
                        .px(metrics::chrome_padding_inline())
                        .gap(metrics::chrome_gap())
                        .child(dot(colors.divider))
                        .child(row(None, "Free space", None, Some(reading(summary::format_tokens(context.size - context.used), cx)), cx).min_h(px(22.)).flex_1())
                        .into_any_element(),
                );
            }
            if let Some(cost) = &summary.cost {
                if let Some(total) = cost.cost.as_ref() {
                    rows.push(div().h(px(6.)).into_any_element());
                    rows.push(row(None, "Cost", None, Some(reading(summary::format_cost(total), cx)), cx).px(metrics::chrome_padding_inline()).min_h(px(22.)).into_any_element());
                }
                if let (Some(input), Some(output)) = (cost.input_tokens, cost.output_tokens) {
                    rows.push(
                        row(None, "Read / written", None, Some(reading(format!("{} / {}", summary::format_tokens(input), summary::format_tokens(output)), cx)), cx)
                            .px(metrics::chrome_padding_inline())
                            .min_h(px(22.))
                            .into_any_element(),
                    );
                }
            }
            // Compacting is offered once the context is filling up.
            if context.can_compact && percent.is_some_and(|percent| percent >= COMPACT_SUGGEST_PERCENT) {
                rows.push(
                    div()
                        .flex()
                        .px(metrics::chrome_padding_inline())
                        .pt(metrics::space_md())
                        .child(
                            Button::new("compact-session", "Compact session")
                                .leading_icon(IconName::ArrowsIn)
                                .variant(ButtonVariant::Outline)
                                .size(ButtonSize::Small)
                                .disabled(context.running)
                                .tooltip(if context.running { "Wait for the current response to finish" } else { "Summarise earlier messages to free up context" })
                                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                    this.with_session(cx, |session, cx| {
                                        if builtin::is_builtin(&session.info.agent) {
                                            session.compact(cx);
                                        } else {
                                            session.send("/compact".into(), cx);
                                        }
                                    })
                                })),
                        )
                        .into_any_element(),
                );
            }
            let reading_text = percent.map(|percent| format!("{}%", percent.round()));
            boxes.push(self.section("context", "Context", reading_text.map(|text| reading(text, cx)), rows, &collapsed, window, cx));
        }

        let changes = &summary.changes;
        let mut change_rows: Vec<AnyElement> = Vec::new();
        let root = summary.environment.as_ref().map(|environment| environment.workspace.clone());
        for (index, change) in changes.files.iter().take(MAX_BOX_CHANGES).enumerate() {
            let name = change.path.file_name().map_or_else(|| change.path.display().to_string(), |name| name.to_string_lossy().into_owned());
            let folder = change
                .path
                .parent()
                .map(|parent| match &root {
                    Some(root) => parent.strip_prefix(root).unwrap_or(parent).display().to_string(),
                    None => parent.display().to_string(),
                })
                .unwrap_or_default();
            let path: PathBuf = change.path.clone();
            let failed = change.status == ToolStatus::Failed;
            let open = self.side_pane.as_ref().is_some_and(|pane| matches!(pane, SidePane::Changes(ChangesPane::File(open)) if open == &change.path));
            let click = path.clone();
            change_rows.push(
                file_row(name, (!folder.is_empty()).then_some(folder), Some(diff_stats(change.additions, change.deletions, false, cx)), cx)
                    .id(("side-change", index))
                    .when(!failed, |row| row.on_drag(ui::DraggedEntry::file(&path), ui::DraggedEntry::preview))
                    .px(metrics::chrome_padding_inline())
                    .rounded(ui::metrics::radius_md())
                    .when(failed, |this| this.text_color(colors.destructive))
                    .when(open, |this| this.bg(colors.selected).text_color(colors.foreground))
                    .hover(|style| style.bg(colors.accent).text_color(colors.foreground))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        let click = click.clone();
                        this.with_session(cx, move |session, cx| session.toggle_changes_file(&click, cx));
                    }))
                    .into_any_element(),
            );
        }
        let hidden = changes.files.len().saturating_sub(MAX_BOX_CHANGES);
        if hidden > 0 {
            let label = format!("{hidden} more {}", if hidden == 1 { "file" } else { "files" });
            change_rows.push(
                row(Some(IconName::GitDiff), label, None, None, cx)
                    .id("side-changes-more")
                    .px(metrics::chrome_padding_inline())
                    .hover(|style| style.text_color(colors.foreground))
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.with_session(cx, |session, cx| session.toggle_all_changes(cx));
                    }))
                    .into_any_element(),
            );
        }
        if !change_rows.is_empty() {
            // The totals open every change in the pane beside the rail, as a row opens its own
            // file there: the sum of the rows opens what the rows open, not a tab of its own.
            let all_open = self.side_pane == Some(SidePane::Changes(ChangesPane::All));
            let change_reading = (!changes.files.is_empty()).then(|| {
                div()
                    .id("side-changes-total")
                    .px(metrics::space_sm())
                    .mr(px(-4.))
                    .rounded(ui::metrics::radius_md())
                    .hover(|style| style.bg(colors.accent))
                    .when(all_open, |this| this.bg(colors.selected))
                    .tooltip(ui::Tooltip::text("Show every change"))
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        cx.stop_propagation();
                        this.with_session(cx, |session, cx| session.toggle_all_changes(cx));
                    }))
                    .child(diff_stats(changes.additions, changes.deletions, false, cx))
                    .into_any_element()
            });
            boxes.push(self.section("changes", "Changes", change_reading, change_rows, &collapsed, window, cx));
        }

        if let Some(plan) = &summary.plan {
            let total = plan.entries.len();
            let streaming = summary.turn_running;
            let mut rows = vec![div().px(metrics::chrome_padding_inline()).pb(metrics::space()).child(segmented_bar(&[(plan.done as f32 / total.max(1) as f32, colors.success)], cx)).into_any_element()];
            for (index, entry) in plan.entries.iter().enumerate() {
                let done = entry.status == PlanStatus::Completed;
                let running = entry.status == PlanStatus::InProgress;
                let mark = if done {
                    Icon::new(IconName::Check).size(IconSize::XSmall).color(colors.success).into_any_element()
                } else if running && streaming {
                    ui::Spinner::new(("side-plan-step", index)).compact().into_any_element()
                } else if running {
                    Icon::new(IconName::CircleDot).size(IconSize::XSmall).color(colors.primary).into_any_element()
                } else {
                    Icon::new(IconName::CircleDotted).size(IconSize::XSmall).color(colors.subtle_foreground).into_any_element()
                };
                rows.push(
                    div()
                        .flex()
                        .items_start()
                        .px(metrics::chrome_padding_inline())
                        .gap(metrics::chrome_gap())
                        .min_w_0()
                        .py(metrics::space_xs())
                        .text_size(typography::text_sm())
                        .text_color(if done { colors.subtle_foreground } else if running { colors.foreground } else { colors.muted_foreground })
                        .child(div().mt(metrics::space_xs()).flex().flex_none().size(IconSize::XSmall.pixels()).items_center().justify_center().child(mark))
                        .child(div().flex_1().min_w_0().child(entry.content.clone()))
                        .into_any_element(),
                );
            }
            boxes.push(self.section("plan", "Plan", Some(reading(format!("{} of {total} done", plan.done), cx)), rows, &collapsed, window, cx));
        }

        let mut running_rows = Vec::new();
        if crate::render::terminal_enabled(cx) {
            if self.terminals.is_empty() {
                running_rows.push(ui::SidebarListItem::new("session-terminal", "Terminal")
                    .leading_icon(IconName::TerminalWindow)
                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                        this.with_session(cx, |session, cx| session.new_session_terminal(None, window, cx));
                    })).into_any_element());
            }
            for &id in &self.terminals {
                running_rows.push(ui::SidebarListItem::new(("session-terminal", id), format!("Terminal {id}"))
                    .leading_icon(IconName::TerminalWindow)
                    .active(self.side_pane == Some(SidePane::Terminal(id)))
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        this.with_session(cx, |session, cx| session.toggle_terminal(id, window, cx));
                    })).into_any_element());
            }
        }
        let mut recent = 0;
        for (index, command) in summary.commands.iter().enumerate() {
            let id = command.tool_call_id.clone();
            let active = self.side_pane == Some(SidePane::Command(id.clone()));
            if !command.status.is_running() {
                recent += 1;
                if recent > 3 && !active {
                    continue;
                }
            }
            let (label, icon, color) = crate::session_tools::command_status(command.status, &colors);
            let mut short = crate::shell_command::first_line(&command.command).to_owned();
            if let Some(root) = self.selected.first().and_then(|root| root.to_str()).filter(|root| !root.is_empty()) {
                short = short.replace(&format!("{root}/"), "");
            }
            if short.chars().count() > 34 {
                let end = short.chars().rev().take(10).collect::<Vec<_>>();
                short = format!("{}…{}", short.chars().take(21).collect::<String>(), end.into_iter().rev().collect::<String>());
            }
            running_rows.push(ui::SidebarListItem::new(("session-command", index), short)
                .leading(Icon::new(icon).size(IconSize::XSmall).color(color))
                .text_tooltip(format!("{label} · {}", command.command))
                .active(active)
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.with_session(cx, |session, cx| session.toggle_tool(SidePane::Command(id.clone()), cx));
                })).into_any_element());
        }
        if !running_rows.is_empty() {
            let add = crate::render::terminal_enabled(cx).then(|| Button::icon("new-session-terminal", IconName::Plus)
                .size(ButtonSize::XSmall)
                .tooltip("New terminal")
                .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                    cx.stop_propagation();
                    this.with_session(cx, |session, cx| session.new_session_terminal(None, window, cx));
                })).into_any_element());
            boxes.push(self.section("running", "Running", add, running_rows, &collapsed, window, cx));
        }
        if !summary.servers.is_empty() {
            let rows = summary.servers.iter().enumerate().map(|(index, url)| {
                let resource = SideResource::Server(url.clone());
                ui::SidebarListItem::new(("side-server", index), resource.title())
                    .leading(dot(colors.success))
                    .trailing(Icon::new(IconName::Globe).size(IconSize::XSmall).color(colors.subtle_foreground))
                    .active(resource.selected(&self.side_pane))
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        this.with_session(cx, |session, cx| session.toggle_resource(resource.clone(), window, cx));
                    })).into_any_element()
            }).collect();
            boxes.push(self.section("servers", "Dev servers", None, rows, &collapsed, window, cx));
        }

        let connectors = connectors(cx);
        if !connectors.is_empty() {
            let rows = connectors
                .iter()
                .map(|name| {
                    let skipped = self.skipped_mcp.contains(name);
                    row(Some(IconName::PlugsConnected), name.clone(), skipped.then(|| "This agent cannot use it".to_string()), None, cx)
                        .px(metrics::chrome_padding_inline())
                        .when(skipped, |this| this.text_color(colors.subtle_foreground))
                        .into_any_element()
                })
                .collect();
            let manage = div()
                .flex()
                .items_center()
                .gap(metrics::space_sm())
                .child(reading(connectors.len().to_string(), cx))
                .child(
                    Button::icon("manage-connectors", IconName::Settings)
                        .variant(ButtonVariant::Ghost)
                        .size(ButtonSize::XSmall)
                        .tooltip("Manage MCP servers")
                        .on_click(|_, _, cx| workbench_api::open_settings(cx, Some("ai"), Some("MCP servers"))),
                )
                .into_any_element();
            boxes.push(self.section("connectors", "Connectors", Some(manage), rows, &collapsed, window, cx));
        }

        let mut sections: Vec<AnyElement> = Vec::with_capacity(boxes.len() * 2);
        for section in boxes {
            if !sections.is_empty() {
                sections.push(div().flex_none().h(px(1.)).w_full().bg(colors.divider).into_any_element());
            }
            sections.push(section);
        }
        div()
            .id("session-side")
            .w_full()
            // No height of its own: closed, the island is as tall as these boxes; open, the
            // pane beside them gives the island its height and this scrolls inside it.
            .max_h_full()
            .min_h_0()
            .flex()
            .flex_col()
            .overflow_y_scroll()
            .scrollbar_on(ui::Plane::Page, window, cx)
            .py(metrics::space_sm())
            .font_family(typography::ui_font())
            .text_size(typography::text_sm())
            .text_color(colors.foreground)
            .children(sections)
    }
}

impl SessionView {
    pub(crate) fn render_context_panel(&self, cx: &mut Context<Self>) -> AnyElement {
        use crate::mentions::Attachment;
        let colors = cx.theme().colors.clone();
        let header = self.tools_header("Context", cx);
        let summary = self.summary();
        let mut body = div().flex().flex_col().min_w_0().p(metrics::space_xl()).gap(metrics::space_md()).text_color(colors.foreground);
        let heading = |title: &'static str| div().mt(metrics::space_md()).text_size(typography::text_caption()).text_color(colors.subtle_foreground).child(title);
        if let Some(context) = ContextState::of(self, &summary) {
            let mut usage = summary::format_token_count(context.used);
            if context.size > 0 {
                usage.push_str(&format!(" / {}", summary::format_token_count(context.size)));
            }
            body = body.child(div().font_weight(typography::MEDIUM).child(format!("{usage} tokens")))
                .child(reading(if context.estimated { "Estimated from this conversation" } else { "Reported usage · category sizes are estimates" }, cx));
            let palette = [colors.primary, colors.merged, colors.warning, colors.success, colors.info];
            let total = context.size.max(context.used).max(1);
            let parts = context.parts.iter().enumerate().map(|(i, (_, tokens))| (*tokens as f32 / total as f32, palette[i % palette.len()])).collect::<Vec<_>>();
            body = body.child(segmented_bar(&parts, cx));
            for (i, (label, tokens)) in context.parts.iter().enumerate() {
                body = body.child(div().flex().items_center().gap(metrics::space_md()).child(dot(parts[i].1))
                    .child(row(None, *label, None, Some(reading(summary::format_token_count(*tokens), cx)), cx).flex_1()));
            }
            if context.size > context.used {
                body = body.child(row(None, "Free space", None, Some(reading(summary::format_token_count(context.size - context.used), cx)), cx));
            }
            if context.can_compact {
                body = body.child(Button::new("inspect-compact", "Compact session").size(ButtonSize::Small).leading_icon(IconName::ArrowsIn)
                    .disabled(context.running).on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        if builtin::is_builtin(&this.info.agent) {
                            this.compact(cx);
                        } else {
                            this.send("/compact".into(), cx);
                        }
                    })));
            }
        }
        let mut largest = self.transcript.entries.iter().enumerate()
            .filter(|(_, entry)| matches!(entry, Entry::ToolCall(_) | Entry::User(_) | Entry::Agent(_)))
            .map(|(index, entry)| (entry_tokens(entry), index)).filter(|(tokens, _)| *tokens > 0).collect::<Vec<_>>();
        largest.sort_unstable_by(|a, b| b.cmp(a));
        if !largest.is_empty() {
            body = body.child(heading("Largest transcript entries · estimated tokens"));
        }
        for (tokens, index) in largest.into_iter().take(5) {
            let entry = &self.transcript.entries[index];
            let (icon, label) = match entry {
                Entry::ToolCall(call) => (IconName::Stack, call.title.as_str()),
                Entry::User(message) => (IconName::ChatBubbleText, message.text.as_str()),
                Entry::Agent(message) => (IconName::Text, message.text.as_str()),
                _ => continue,
            };
            let label = label.lines().find(|line| !line.trim().is_empty()).unwrap_or("Message").chars().take(120).collect::<String>();
            body = body.child(ui::SidebarListItem::new(("context-entry", index), label)
                .in_content().leading_icon(icon).trailing(reading(summary::format_token_count(tokens), cx))
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    let Some(entry) = this.transcript.entries.get(index) else { return };
                    let id = match entry {
                        Entry::ToolCall(call) => Some(call.id.clone()),
                        _ => None,
                    };
                    let target = if let Some(run) = this.activity_run_at(index) {
                        if !this.group_open(&run) {
                            this.toggle_group(run.clone(), cx);
                        }
                        run.start
                    } else {
                        index
                    };
                    if this.side_wide == Some(false) {
                        this.set_side_pane(None, cx);
                    }
                    if let Some(id) = id {
                        this.expand_step(&id, cx);
                    }
                    this.list.scroll_to_reveal_item(target);
                    cx.notify();
                })));
        }
        let enabled = connectors(cx).into_iter().filter(|name| !self.skipped_mcp.contains(name)).collect::<Vec<_>>();
        if !enabled.is_empty() {
            body = body.child(heading("Enabled MCP servers")).child(enabled.join(", "));
        }
        if let Some((_, rules)) = &self.rules_budget && !rules.trim().is_empty() {
            body = body.child(heading("Project rules")).child(div().text_color(colors.muted_foreground).child(rules.clone()));
        }
        if !self.attachments.is_empty() {
            body = body.child(heading("Next message"));
            for (index, attachment) in self.attachments.iter().enumerate() {
                let mut line = div().flex().items_center().gap(metrics::space_sm())
                    .child(div().flex_1().min_w_0().truncate().child(attachment.label()));
                if let Attachment::File(path) = attachment {
                    let path = path.clone();
                    let pinned = self.tools.pinned.contains(&path);
                    line = line.child(Button::icon(("pin-context", index), if pinned { IconName::PinSlash } else { IconName::Pin })
                        .size(ButtonSize::XSmall).active(pinned).tooltip(if pinned { "Unpin file" } else { "Include in future messages" })
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            if !this.tools.pinned.remove(&path) {
                                this.tools.pinned.insert(path.clone());
                            }
                            cx.notify();
                        })));
                }
                body = body.child(line.child(Button::icon(("remove-context", index), IconName::X).size(ButtonSize::XSmall).tooltip("Remove attachment")
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.remove_attachment(index, cx)))));
            }
        }
        let mut seen = std::collections::HashSet::new();
        let files = self.transcript.entries.iter().rev().filter_map(|entry| match entry {
            Entry::User(message) => Some(message.attachments.iter()),
            _ => None,
        }).flatten().chain(summary.files.iter()).chain(summary.changes.files.iter().map(|file| &file.path));
        for file in files {
            let path = self.info.cwd.as_ref().map_or_else(|| file.clone(), |root| root.join(file));
            if !seen.insert(path.clone()) {
                continue;
            }
            if seen.len() == 1 {
                body = body.child(heading("Files referenced in this session"));
            }
            let label = self.info.cwd.as_ref().and_then(|root| path.strip_prefix(root).ok()).unwrap_or(&path).display().to_string();
            let attached = self.attachments.contains(&Attachment::File(path.clone()));
            body = body.child(div().flex().items_center().gap(metrics::space_sm())
                .child(div().flex_1().min_w_0().truncate().child(label))
                .child(Button::icon(("attach-context", seen.len()), if attached { IconName::CheckCircle } else { IconName::Paperclip })
                    .size(ButtonSize::XSmall).disabled(attached).tooltip("Attach to next message")
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.attach_paths(vec![path.clone()], cx)))));
        }
        self.tool_body(header, body, cx)
    }
}
