use ui::scale::px;
use gpui::{
    Anchor, App, Context, Div, Focusable as _, IntoElement, MouseButton, ParentElement, Pixels, Point, Styled, Window, div,
    point,
    prelude::*,
};
use theme::ActiveTheme;
use ui::{
    Button, ButtonSize, EmptyState, Icon, IconName, IconSize, MenuEntry, MenuItem, SidebarListItem,
    island, metrics,
};
use workspace::{Owner, Session, SessionStatus, SidebarView, now_ms, relative_time};

use crate::{Drag, Workbench};

/// A tool that floats over the centre in a narrow window: the sidebar. It lies
/// inside the shell, flush with its edges, so the title row and its sidebar toggle stay above it
/// and take their own clicks (#817), and a press on the backdrop behind it puts it away. It comes
/// in from the side the sidebar stands on (`right`).
pub(crate) fn narrow_overlay(
    id: &'static str,
    width: Pixels,
    right: bool,
    dismiss: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
    content: impl IntoElement,
    cx: &App,
) -> Div {
    island(cx)
        .absolute()
        .inset_0()
        .child(div().id(id).absolute().inset_0().occlude().on_click(dismiss))
        .child(
            island(cx)
                .absolute()
                .top_0()
                .bottom_0()
                .when(right, |this| this.right_0().border_l_1())
                .when(!right, |this| this.left_0().border_r_1())
                .w(width)
                .rounded(metrics::island_radius())
                .bg(gpui::Hsla { a: 1., ..cx.theme().colors.surface })
                .border_color(cx.theme().colors.border)
                .shadow(cx.theme().shadows.popover.clone())
                .occlude()
                .child(content),
        )
}

/// What every session row reads, gathered once for the whole list.
pub(crate) struct SessionRowContext {
    pub(crate) colors: theme::ThemeColors,
    /// Sessions showing in a window of their own: their rows cannot open a menu.
    detached: std::collections::HashSet<String>,
    /// The moment the list was drawn, for "3m" and the like.
    now: u64,
}

/// What the Sessions list is narrowed to (the sidebar's Filter menu).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum SessionFilter {
    #[default]
    All,
    Running,
    NeedsInput,
    ReviewReady,
    Failed,
}

impl SessionFilter {
    pub(crate) const ALL: [SessionFilter; 5] =
        [SessionFilter::All, SessionFilter::Running, SessionFilter::NeedsInput, SessionFilter::ReviewReady, SessionFilter::Failed];

    pub(crate) fn label(self) -> &'static str {
        match self {
            SessionFilter::All => "All sessions",
            SessionFilter::Running => "Working",
            SessionFilter::NeedsInput => "Needs input",
            SessionFilter::ReviewReady => "Ready to review",
            SessionFilter::Failed => "Failed",
        }
    }

    fn icon(self) -> IconName {
        match self {
            SessionFilter::All => IconName::ChatBubbleText,
            SessionFilter::Running => IconName::Play,
            SessionFilter::NeedsInput => IconName::WarningCircle,
            SessionFilter::ReviewReady => IconName::CheckCircle,
            SessionFilter::Failed => IconName::Xcircle,
        }
    }

    /// Whether a session's status is what the filter asks for; a filtered list leaves out the
    /// agents' own sessions, which carry no status of ours.
    pub(crate) fn matches(self, status: SessionStatus) -> bool {
        match self {
            SessionFilter::All => true,
            SessionFilter::Running => status == SessionStatus::Running,
            SessionFilter::NeedsInput => status == SessionStatus::NeedsInput,
            SessionFilter::ReviewReady => matches!(status, SessionStatus::ReviewReady | SessionStatus::PrOpen),
            SessionFilter::Failed => status == SessionStatus::Failed,
        }
    }
}

/// What one agent's sessions open now have spent, as the Usage menu says it.
pub(crate) struct AgentSpend {
    pub(crate) id: String,
    pub(crate) name: String,
    tokens: u64,
    /// The cost so far and its currency, when the agent reports one.
    cost: Option<(f64, String)>,
    sessions: usize,
}

impl AgentSpend {
    /// What the row ends with: the cost when the agent reports one, else the tokens.
    pub(crate) fn value(&self) -> String {
        match &self.cost {
            Some((amount, currency)) => agent_ui::context_budget::format_usage_cost(*amount, currency),
            None => format!("{} tokens", agent_ui::summary::format_token_count(self.tokens)),
        }
    }

    /// "128k tokens · 2 sessions", the part the value does not already say.
    pub(crate) fn detail(&self) -> String {
        let mut parts = Vec::new();
        if self.cost.is_some() && self.tokens > 0 {
            parts.push(format!("{} tokens", agent_ui::summary::format_token_count(self.tokens)));
        }
        parts.push(match self.sessions {
            1 => "1 session open".to_string(),
            count => format!("{count} sessions open"),
        });
        parts.join(" · ")
    }
}

/// An ACP agent this machine can run.
pub(crate) struct InstalledAgent {
    pub(crate) id: String,
    pub(crate) name: String,
    /// What runs it: the version Athas installed, or that it was found on `PATH`.
    pub(crate) source: String,
}

/// How many agents are installed, without building their rows: the footer counts them on every
/// frame.

/// The agents installed here, in the registry's order.
pub(crate) fn installed_agents(cx: &mut App) -> Vec<InstalledAgent> {
    use agent_ui::agent_registry::{AgentRegistry, InstallState};
    let registry = AgentRegistry::global(cx);
    let registry = registry.read(cx);
    registry
        .agents()
        .iter()
        .filter_map(|agent| {
            let source = match registry.state(&agent.id) {
                InstallState::NotInstalled => return None,
                InstallState::Managed { version: Some(version), .. } => version,
                InstallState::Managed { version: None, .. } => "Installed".to_string(),
                InstallState::External(_) => "On PATH".to_string(),
            };
            Some(InstalledAgent { id: agent.id.clone(), name: agent.name.clone(), source })
        })
        .collect()
}

/// A provider whose API key is saved here.
#[derive(Clone)]
pub(crate) struct ProviderKey {
    pub(crate) id: String,
    pub(crate) name: String,
    /// The key as settings shows it: the last four characters.
    pub(crate) masked: String,
}

/// The saved keys, read once and kept: a keychain read is slow and the footer counts them on
/// every render. [`refresh_provider_keys`] reads them again when the Accounts menu opens.
#[derive(Default)]
struct ProviderKeys(Vec<ProviderKey>);

impl gpui::Global for ProviderKeys {}

pub(crate) fn provider_keys(cx: &mut App) -> Vec<ProviderKey> {
    if !cx.has_global::<ProviderKeys>() {
        // The first read asks the OS keychain once per provider, which is slow enough to be
        // worth keeping out of the render that asked; the count arrives with the next frame.
        cx.set_global(ProviderKeys::default());
        cx.observe_global::<agent_ui::provider_key_dialog::ProviderKeyChanged>(|cx| {
            refresh_provider_keys(cx);
            cx.refresh_windows();
        }).detach();
        cx.defer(|cx| {
            refresh_provider_keys(cx);
            cx.refresh_windows();
        });
    }
    cx.global::<ProviderKeys>().0.clone()
}

pub(crate) fn refresh_provider_keys(cx: &mut App) {
    let keychain = ai_providers::secrets::Keychain::shared();
    let keys = agent_ui::provider_key_dialog::providers()
        .into_iter()
        .filter_map(|provider| {
            let key = ai_providers::secrets::api_key(keychain, provider)?;
            Some(ProviderKey { id: provider.id.to_string(), name: provider.name.to_string(), masked: ai_providers::secrets::mask(&key) })
        })
        .collect();
    cx.set_global(ProviderKeys(keys));
}

/// Sessions a project's list shows before "Show more".
const PROJECT_SESSION_LIMIT: usize = 5;
/// How many more rows each "Show more" adds. Every row of the sidebar is built on every frame,
/// so a list of hundreds is paged rather than opened whole.
pub(crate) const SESSION_PAGE: usize = 25;
/// How long a new rename field keeps its focus through the menu closing.
pub(crate) const RENAME_FOCUS_SETTLE: std::time::Duration = std::time::Duration::from_millis(300);

impl Workbench {
    /// The sidebar as a column beside the centre, with its resize edge. On the right the column
    /// is mirrored: the edge comes first, and the panel is pinned to the window's edge, so it
    /// still slides out from under the centre.
    pub(crate) fn render_sidebar_column(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Opening and closing slides the column out from under the centre: the pane keeps its
        // full width throughout and the column clips it, so nothing inside reflows as it moves.
        let width = px(self.sidebar_width());
        let shown = width * self.sidebar_motion.value();
        div()
            .relative()
            .flex()
            .flex_none()
            .h_full()
            .w(shown)
            .overflow_hidden()
            .flex_row()
            .when(settings::sidebar_on_right(cx), |this| this.flex_row_reverse())
            .child(div().flex().flex_col().flex_none().w(width - px(1.)).h_full().child(self.render_sidebar(false, window, cx)))
            // The column has no surface: it is the window plane the rail is on. The centre's own
            // border is the line between the two, so the resize edge draws nothing of its own.
            .child(crate::resize_edge(true, gpui::transparent_black(), self.sidebar_grab(cx)))
    }

    /// The width the sidebar is drawn at: its own, or the one a drag shut it at while it slides away.
    pub(crate) fn sidebar_width(&self) -> f32 {
        self.sidebar_closing_width.filter(|_| !self.state.layout.sidebar_visible).unwrap_or(self.state.layout.sidebar_width)
    }

    /// The strip that resizes the sidebar. Pulled in past half the narrowest width it shuts the
    /// sidebar, and pulled back out it opens it again.
    fn sidebar_grab(&self, cx: &mut Context<Self>) -> gpui::Stateful<Div> {
        let resizing = matches!(self.drag, Some(Drag::Sidebar { .. }));
        let line = if resizing { cx.theme().colors.primary } else { cx.theme().colors.border_strong };
        div()
            .id("sidebar-resize")
            .flex()
            .justify_center()
            .cursor_col_resize()
            .group("sidebar-resize")
            .child(
                div()
                    .w(px(1.))
                    .h_full()
                    .when(resizing, |this| this.bg(line))
                    .group_hover("sidebar-resize", move |style| style.bg(line)),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &gpui::MouseDownEvent, window, cx| {
                    let width = this.state.layout.sidebar_width;
                    let shown = if Self::is_narrow(window) { this.sidebar_overlay_open } else { this.state.layout.sidebar_visible };
                    this.drag = Some(Drag::Sidebar {
                        start_x: event.position.x,
                        start_width: if shown { width } else { 0. },
                        last_width: width,
                    });
                    cx.stop_propagation();
                    cx.notify();
                }),
            )
            .on_click(cx.listener(|this, event: &gpui::ClickEvent, window, cx| {
                if event.click_count() == 2 {
                    let narrow = Self::is_narrow(window);
                    if narrow {
                        this.sidebar_overlay_open = true;
                    }
                    this.update_state(cx, |state| {
                        state.layout.sidebar_width = f32::from(metrics::sidebar_default_width());
                        if !narrow {
                            state.layout.sidebar_visible = true;
                        }
                    });
                }
            }))
    }

    /// The resize strip while no column carries it: in the gap beside the rail when the sidebar is
    /// shut, or on the edge of the sidebar floating over a narrow window.
    pub(crate) fn render_sidebar_edge(&self, narrow: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let gap = metrics::workbench_gap();
        let offset = if narrow && self.sidebar_overlay_open { px(self.state.layout.sidebar_width) - gap / 2. } else { -gap };
        let right = settings::sidebar_on_right(cx);
        gpui::deferred(
            self.sidebar_grab(cx)
                .absolute()
                .top_0()
                .bottom_0()
                .w(gap)
                .when(right, |this| this.right(offset))
                .when(!right, |this| this.left(offset)),
        )
    }

    /// In a narrow window the sidebar floats over the centre, below the title row.
    /// Opens the sidebar floating over a narrow window, for previews.
    pub fn show_sidebar_overlay(&mut self, cx: &mut Context<Self>) {
        self.sidebar_overlay_open = true;
        cx.notify();
    }

    pub(crate) fn render_sidebar_overlay(
        &self,
        narrow: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement> {
        if !narrow || !self.sidebar_overlay_open {
            return None;
        }
        let content = self.render_sidebar(false, window, cx).into_any_element();
        let dismiss = cx.listener(|this: &mut Workbench, _, _, cx| {
            this.sidebar_overlay_open = false;
            cx.notify();
        });
        Some(narrow_overlay("sidebar-backdrop", px(self.state.layout.sidebar_width), settings::sidebar_on_right(cx), dismiss, content, cx))
    }

    /// The view the activity bar picked: the agents, or a project tool.
    fn render_sidebar(&self, title_row: bool, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let view = self.state.layout.sidebar_view;
        let extension_view = self.shown_extension_view(cx);
        // A tool's own buttons, such as refresh or collapse, sit at the end of the top row.
        let actions = match view {
            _ if extension_view.is_some() => None,
            SidebarView::Files => self
                .file_tree
                .as_ref()
                .map(|(tree, _)| tree.update(cx, |tree, cx| (tree.render_more_action(cx), tree.render_header_actions(window, cx)))),
            // Source Control and GitHub put their buttons in their own header, beside the
            // section switcher.
            _ => None,
        };
        // The top row belongs to the window's controls; a tool's own buttons get a row of their
        // own under it, so neither covers the other at any sidebar width. Like the original's
        // pane actions, they stay hidden until the pointer is over the sidebar.
        let header = title_row.then(|| {
            let row = div().id("sidebar-title-row").h(metrics::pane_header()).w_full().flex_none();
            self.drag_region(row, cx)
        });
        // Files gets a titled header, as the Sessions list has: its two buttons (New, More) stay
        // visible, where a hidden row of five used to leave an empty band over the tree.
        let files_header = view == SidebarView::Files && extension_view.is_none();
        let toolbar = actions.map(|(more, actions)| {
            if files_header {
                return ui::PanelHeader::new("Files").flush().more(more).trailing(actions).into_any_element();
            }
            div()
                .flex()
                .flex_none()
                .items_center()
                .justify_end()
                .h(metrics::chrome_control() + px(4.))
                .px(metrics::space_sm())
                .invisible()
                .group_hover("sidebar-pane", |style| style.visible())
                .child(actions)
                .child(more)
                .into_any_element()
        });
        let body = match view {
            _ if extension_view.is_some() && self.state.active_project().is_none() => self.render_project_tool(view, cx).into_any_element(),
            _ if let Some(extension_view) = &extension_view => self.render_extension_view(extension_view, cx),
            SidebarView::Agents => self.render_agents_view(window, cx).into_any_element(),
            tool => self.render_project_tool(tool, cx).into_any_element(),
        };
        div()
            .group("sidebar-pane")
            .track_focus(&self.sidebar_focus)
            // A click in the sidebar keeps focus there unless a view in it took it, as a
            // button keeps it in the original.
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _: &gpui::MouseDownEvent, window, cx| {
                    if !this.sidebar_focus.contains_focused(window, cx) {
                        window.focus(&this.sidebar_focus, cx);
                    }
                }),
            )
            .flex()
            .flex_col()
            .size_full()
            .min_h_0()
            .min_w_0()
            // The window chrome has a strip of its own now, so the sidebar opens at the shell's
            // edge; it keeps the gap off the border itself.
            .when(!title_row, |this| this.pt(metrics::workbench_gap()))
            .children(header)
            .children(toolbar)
            .child(body)
    }

    fn render_project_tool(&self, tool: SidebarView, cx: &mut Context<Self>) -> impl IntoElement {
        // Source Control without a project is the panel's own "No repository selected".
        if tool == SidebarView::Git
            && self.state.active_project().is_none()
            && let Some((git, _)) = &self.git_panel
        {
            return div().flex().flex_col().flex_1().min_h_0().child(git.clone());
        }
        let message = match self.state.active_project() {
            None => EmptyState::new("No project open")
                .icon(IconName::FolderOpen)
                .message("Open a folder to use its tools here.")
                .action(
                    Button::new("tool-open-project", "Open project…")
                        .size(ButtonSize::Medium)
                        .on_click(cx.listener(|this, _, _, cx| this.prompt_open_project(cx))),
                ),
            Some(project) => {
                let view = match tool {
                    SidebarView::Files => self.file_tree.as_ref().map(|(tree, _)| tree.clone().into_any_element()),
                    SidebarView::Git => self.git_panel.as_ref().map(|(git, _)| git.clone().into_any_element()),
                    SidebarView::GitHub => self.github_panel.as_ref().map(|(github, _)| github.clone().into_any_element()),
                    _ => None,
                };
                if let Some(view) = view {
                    return div().flex().flex_col().flex_1().min_h_0().child(view);
                }
                EmptyState::new(tool.title())
                    .icon(IconName::GitPullRequest)
                    .message(format!("{} for {} arrives with its port.", tool.title(), project.name))
            }
        };
        div().flex().flex_1().min_h_0().items_center().justify_center().child(message)
    }

    fn render_agents_view(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors.clone();
        let lists = self.state.sidebar_sessions();
        let now = now_ms();
        let rows = self.session_row_context(now, cx);
        let focused_session = match &self.state.focus {
            Some(Owner::Session(id)) => Some(id.clone()),
            _ => None,
        };
        let emphasized = self.sidebar_focus.contains_focused(window, cx);
        let row = |session: &Session, this: &Self, cx: &mut Context<Self>| {
            this.render_session_row(session, focused_session.as_ref() == Some(&session.id), emphasized, &rows, cx)
        };

        // The header is a line of its own, not a label stuck to the first row: the list starts a
        // gap below it, the same gap the footer keeps at the bottom.
        let mut content = div().flex().flex_col().gap(metrics::space_lg()).px(metrics::sidebar_inset()).pt(metrics::sidebar_list_top()).pb(metrics::space_md());

        let project = self.state.active_project().cloned();
        if project.is_none() {
            content = content.child(
                SidebarListItem::new("sidebar-open-project", "Open project…")
                    .leading(Icon::new(IconName::FolderOpen).size(IconSize::XSmall).color(colors.subtle_foreground))
                    .on_click(cx.listener(|this, _, _, cx| this.prompt_open_project(cx))),
            );
        }
        // Chats (sessions of no open project) are sessions like any other and share the list.
        let project_id = project.as_ref().map(|project| project.id.clone());
        let new_session = Button::icon("project-new-session", IconName::Plus)
            .size(ButtonSize::Small)
            .plane(ui::Plane::Page)
            .tooltip("New session")
            .on_click(cx.listener({
                let project_id = project_id.clone();
                move |this, _, _, cx| this.start_session(project_id.clone(), cx)
            }));
        let header_actions = div().flex().items_center().gap(metrics::space_xs()).child(new_session).child(self.render_session_filter(cx));
        let header_more = {
            let menu_key = "sessions-actions".to_string();
            let menu_open = self.menu_is_open(&menu_key);
            Button::icon("session-actions", IconName::Dots)
                .size(ButtonSize::Small)
                .plane(ui::Plane::Page)
                .active(menu_open)
                .tooltip("Session actions")
                .on_click(cx.listener(move |this, event: &gpui::ClickEvent, window, cx| {
                    let entries = this.session_list_menu_entries(cx);
                    let position = event.position();
                    let position = point(position.x + px(8.), position.y + px(8.));
                    this.show_menu(&menu_key, entries, position, Anchor::TopRight, window, cx);
                }))
        };
        let sessions: Vec<&Session> = lists.project.iter().chain(lists.chats.iter()).copied().collect();
        let outside = project
            .as_ref()
            .map(|project| agent_ui::outside_sessions::sidebar_sessions(std::path::Path::new(&project.path), cx))
            .unwrap_or_default();
        let mut section = div().id("project-sessions").flex().flex_col().gap(metrics::space_sm());
        if project_id.is_some() {
            section = section.on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &gpui::MouseDownEvent, window, cx| {
                    let entries = this.session_list_menu_entries(cx);
                    this.show_menu("sessions-context", entries, event.position, Anchor::TopLeft, window, cx);
                }),
            );
        }
        // Pinned sessions sit at the top, over a line that divides them from the project's own
        // list.
        if !lists.pinned.is_empty() {
            section = section.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(1.))
                    .pt(metrics::space_xs())
                    .children(lists.pinned.iter().map(|session| row(session, self, cx)))
                    .child(div().pt(metrics::space_sm()).pb(px(1.)).px(metrics::space()).child(ui::Separator::horizontal())),
            );
        }
        // Folders sit between the pinned rows and the list itself: a session filed under one is
        // drawn there and not again below.
        let folders = self.render_session_folders(project_id.as_ref(), focused_session.as_ref(), emphasized, &rows, window, cx);
        let folders_shown = folders.is_some();
        if let Some(folders) = folders {
            section = section.child(folders);
        }
        let mut list = div().flex().flex_col().gap(px(1.));
        let filter = self.session_filter;
        if sessions.is_empty() && outside.is_empty() {
            // The header's New session button says what to do; a row repeating it read as a session.
            list = list.child(
                ui::quiet_note("No sessions yet", cx).w_full().text_center().py(metrics::space_2xl()),
            );
        } else {
            let list_key = project_id.as_ref().map_or_else(|| "chats".to_string(), |id| id.0.clone());
            // How many rows the list shows: the first few, then a page more each time it is
            // asked. Two hundred rows at once made every frame of the whole window slow, and the
            // ones past the first screenful were not being read anyway.
            let shown = self.expanded_session_lists.get(&list_key).copied().unwrap_or(PROJECT_SESSION_LIMIT);
            // A filter narrows the list to the sessions in that state; the agents' own sessions
            // carry no status of ours, so they show only under All.
            let mut entries: Vec<(u64, Result<&Session, &agent_ui::outside_sessions::OutsideSession>)> = sessions
                .iter()
                .filter(|session| filter.matches(session.status) && !self.session_is_filed(session, project_id.as_ref()))
                .map(|session| (session.last_activity_at, Ok(*session)))
                .chain(outside.iter().filter(|_| filter == SessionFilter::All).map(|session| (session.updated_ms(), Err(session))))
                .collect();
            entries.sort_by_key(|(at, _)| std::cmp::Reverse(*at));
            // A filter that leaves nothing says so -- unless the folders above are answering it,
            // and the rows are simply all filed.
            if entries.is_empty() && !folders_shown {
                list = list.child(
                    div()
                        .px(metrics::space())
                        .py(metrics::space_xs())
                        .text_size(ui::typography::text_caption())
                        .text_color(colors.subtle_foreground)
                        .child(format!("No session is {}", filter.label().to_lowercase())),
                );
            }
            let visible = entries.len().min(shown);
            let hidden = entries.len() - visible;
            list = list.children(entries.iter().take(visible).map(|(_, entry)| match entry {
                Ok(session) => {
                    let built = row(session, self, cx);
                    self.draggable_session_row(session, built, cx)
                }
                // An agent's own conversation is not Athas's to file: it has no session here
                // until it is opened, and then its row is one of the list's.
                Err(session) => self.render_outside_session_row(session, now, cx),
            }));
            if hidden > 0 || shown > PROJECT_SESSION_LIMIT {
                let step = hidden.min(SESSION_PAGE);
                let label = if hidden == 0 { "Show less".to_string() } else { format!("Show {step} more") };
                list = list.child(
                    SidebarListItem::new("project-sessions-show-more", label)
                        .leading(
                            Icon::new(if hidden == 0 { IconName::ChevronUp } else { IconName::ChevronDown })
                                .size(IconSize::XSmall)
                                .color(colors.subtle_foreground),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            match hidden {
                                0 => {
                                    this.expanded_session_lists.remove(&list_key);
                                }
                                _ => {
                                    let shown = this.expanded_session_lists.entry(list_key.clone()).or_insert(PROJECT_SESSION_LIMIT);
                                    *shown += SESSION_PAGE;
                                }
                            }
                            cx.notify();
                        })),
                );
            }
        }
        let has_folders = self.state.session_folders_in(project_id.as_ref()).next().is_some();
        let list = div()
            .id("sessions-ungrouped")
            .flex()
            .flex_col()
            .rounded(metrics::radius_md())
            .border_1()
            .border_color(gpui::transparent_black())
            // Only worth marking while there is a folder to come out of.
            .when(has_folders, |this| {
                this.drag_over::<crate::session_folders::DraggedSession>(move |style, dragged, _, _| {
                    if dragged.folder.is_some() { style.border_color(colors.border_strong) } else { style }
                })
            })
            .on_drag_move(cx.listener(|this, event: &gpui::DragMoveEvent<crate::session_folders::DraggedSession>, _, cx| {
                if event.bounds.contains(&event.event.position) {
                    this.leave_folders(cx);
                }
            }))
            .on_drop(cx.listener(|this, dragged: &crate::session_folders::DraggedSession, _, cx| {
                cx.stop_propagation();
                this.file_session_in(&dragged.id, None, cx);
            }))
            // A folder dropped past the last one goes to the end of them.
            .on_drop(cx.listener(|this, dragged: &crate::session_folders::DraggedFolder, _, cx| {
                cx.stop_propagation();
                let moved = dragged.id.clone();
                this.update_state(cx, |state| state.move_session_folder(&moved, None));
            }))
            .child(list);
        content = content.child(section.child(list));

        let scroll = window.use_keyed_state("sessions-scroll-handle", cx, |_, _| gpui::ScrollHandle::new()).read(cx).clone();
        let list = div()
            .id("sessions-scroll")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&scroll)
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, event: &gpui::MouseDownEvent, window, cx| {
                    let weak = cx.weak_entity();
                    let mut entries: Vec<ui::MenuEntry> = vec![
                        ui::MenuItem::new("New session")
                            .icon(IconName::PencilLine)
                            .on_select({
                                let weak = weak.clone();
                                move |_, cx| {
                                    weak.update(cx, |this, cx| {
                                        this.start_session(this.state.active_project.clone(), cx)
                                    })
                                    .ok();
                                }
                            })
                            .into(),
                        ui::MenuItem::new("New folder")
                            .icon(IconName::FolderPlus)
                            .on_select({
                                let weak = weak.clone();
                                move |window, cx| {
                                    weak.update(cx, |this, cx| this.new_session_folder(window, cx)).ok();
                                }
                            })
                            .into(),
                        ui::MenuEntry::Separator,
                    ];
                    entries.extend(this.add_project_entries(cx));
                    this.show_menu("sidebar-context", entries, event.position, Anchor::TopLeft, window, cx);
                }),
            )
            .child(content);
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .child(ui::PanelHeader::new("Sessions").flush().more(header_more).trailing(header_actions))
            .relative().child(ui::drag_scroll(&scroll, false))
            .child(ui::with_scrollbar_on(list, ui::Scrollbar::new("sessions-scrollbar", &scroll).flush(), ui::Plane::Page).flex_1())
    }

    /// What a device's row offers: the name it goes by here. This machine takes the name with
    /// it -- it publishes under the new one, so every device of the account sees it. Another
    /// machine is named here only; it goes on calling itself whatever its owner called it.
    #[cfg(not(target_family = "wasm"))]
    pub(crate) fn device_menu_entries(&self, key: &str, name: &str, cx: &mut Context<Self>) -> Vec<ui::MenuEntry> {
        let this = cx.weak_entity();
        let (rename_key, reset_key) = (key.to_string(), key.to_string());
        let named = collaboration::device_list::chosen_name(key, cx).is_some();
        let mut entries = vec![
            ui::MenuItem::new("Rename…")
                .icon(IconName::PencilLine)
                .on_select(move |window, cx| {
                    let key = rename_key.clone();
                    this.update(cx, |this, cx| this.start_device_rename(&key, window, cx)).ok();
                })
                .into(),
        ];
        if named {
            let this = cx.weak_entity();
            entries.push(
                ui::MenuItem::new("Use the name it reports")
                    .icon(IconName::ArrowCounterClockwise)
                    .on_select(move |_, cx| {
                        let key = reset_key.clone();
                        this.update(cx, |_, cx| collaboration::device_list::rename(&key, None, cx)).ok();
                    })
                    .into(),
            );
        }
        let _ = name;
        entries
    }

    /// Turns a device's row into a field, as a session's row does.
    #[cfg(not(target_family = "wasm"))]
    pub(crate) fn start_device_rename(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let name = collaboration::device_list::devices(cx)
            .iter()
            .find(|device| device.key == key)
            .map(|device| device.name.clone())
            .unwrap_or_else(|| key.to_string());
        let input = cx.new(|cx| {
            let mut input = ui::TextInput::new(window, cx).appearance(ui::InputAppearance::Bare).placeholder("Device name");
            input.set_text(name, cx);
            input.select_all_text(cx);
            input
        });
        let subscription = cx.subscribe_in(&input, window, |this, _, event: &ui::TextInputEvent, window, cx| match event {
            ui::TextInputEvent::Confirmed => this.finish_device_rename(true, cx),
            ui::TextInputEvent::Cancelled => this.finish_device_rename(false, cx),
            ui::TextInputEvent::Blurred => {
                let Some((_, input, _, opened)) = &this.device_rename else { return };
                if opened.elapsed() < RENAME_FOCUS_SETTLE {
                    let input = input.clone();
                    window.defer(cx, move |window, cx| {
                        let handle = input.focus_handle(cx);
                        window.focus(&handle, cx);
                    });
                } else {
                    this.finish_device_rename(true, cx);
                }
            }
            _ => {}
        });
        let focus = input.clone();
        window.defer(cx, move |window, cx| {
            let handle = focus.focus_handle(cx);
            window.focus(&handle, cx);
        });
        self.device_rename = Some((key.to_string(), input, subscription, std::time::Instant::now()));
        cx.notify();
    }

    #[cfg(not(target_family = "wasm"))]
    fn finish_device_rename(&mut self, keep: bool, cx: &mut Context<Self>) {
        let Some((key, input, _, _)) = self.device_rename.take() else { return };
        let name = input.read(cx).text().trim().to_string();
        if keep {
            // An empty field is the machine asking for its own name back.
            collaboration::device_list::rename(&key, Some(name).filter(|name| !name.is_empty()), cx);
        }
        cx.notify();
    }

    /// What the sessions open now have spent, by agent: the tokens and the cost each agent
    /// reports for its session (`Transcript::usage`). Agents that report neither are left out.
    pub(crate) fn session_spend(&self, cx: &App) -> Vec<AgentSpend> {
        let mut spend: Vec<AgentSpend> = Vec::new();
        for view in self.centre_views.values() {
            let Some(session) = &view.session else { continue };
            let session = session.read(cx);
            let Some(usage) = session.transcript().usage.as_ref() else { continue };
            let tokens = usage.input_tokens.unwrap_or_default() + usage.output_tokens.unwrap_or_default();
            if tokens == 0 && usage.cost.is_none() {
                continue;
            }
            let id = session.info().agent.clone();
            let agent = match spend.iter().position(|agent| agent.id == id) {
                Some(index) => &mut spend[index],
                None => {
                    spend.push(AgentSpend { name: agent_ui::acp::agents::display_name(&id), id, tokens: 0, cost: None, sessions: 0 });
                    spend.last_mut().expect("just pushed")
                }
            };
            agent.sessions += 1;
            agent.tokens += tokens;
            if let Some(cost) = &usage.cost {
                let spent = agent.cost.as_ref().map_or(0., |(amount, _)| *amount);
                agent.cost = Some((spent + cost.amount, cost.currency.clone()));
            }
        }
        spend.sort_by(|left, right| right.tokens.cmp(&left.tokens));
        spend
    }

    /// The accounts the agents sign in with: the Athas account and GitHub, the ACP agents
    /// installed here, and the providers whose API key is saved. Each row opens where it is
    /// managed; the Athas account keeps its own actions in a submenu, as a stash does.
    /// The Filter button in the Sessions header, before More actions: what the list is narrowed
    /// to, with the search over every session inside its menu. It stays filled while a filter is
    /// on, so a short list says why it is short.
    fn render_session_filter(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let filter = self.session_filter;
        let tooltip = if filter == SessionFilter::All { "Filter sessions".to_string() } else { format!("Filter: {}", filter.label()) };
        Button::icon("sessions-filter", IconName::Filter)
            .size(ButtonSize::Small)
            .plane(ui::Plane::Page)
            .active(self.menu_is_open("sessions-filter") || filter != SessionFilter::All)
            .tooltip(tooltip)
            .on_click(cx.listener(|this, event: &gpui::ClickEvent, window, cx| {
                let position = event.position();
                this.show_session_filter_menu(point(position.x + px(8.), position.y + px(8.)), window, cx)
            }))
    }

    /// The Filter menu: what the list shows, and — once something is typed in its field — every
    /// session whose title matches, so the search lives where the filter does.
    fn show_session_filter_menu(&mut self, position: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let current = self.session_filter;
        let weak = cx.weak_entity();
        let mut entries: Vec<MenuEntry> = vec![MenuEntry::Label("Show".into())];
        for filter in SessionFilter::ALL {
            entries.push(
                MenuItem::new(filter.label())
                    .icon(filter.icon())
                    .checked(current == filter)
                    .on_select({
                        let weak = weak.clone();
                        move |_, cx| {
                            weak.update(cx, |this, cx| {
                                this.session_filter = filter;
                                cx.notify();
                            })
                            .ok();
                        }
                    })
                    .into(),
            );
        }
        let lists = self.state.sidebar_sessions();
        let sessions: Vec<Session> = lists
            .pinned
            .iter()
            .chain(lists.project.iter())
            .chain(lists.chats.iter())
            .chain(lists.archived.iter())
            .map(|session| (*session).clone())
            .collect();
        self.show_menu("sessions-filter", entries, position, Anchor::TopRight, window, cx);
        self.make_menu_searchable("sessions-filter", "Search sessions…", "No matching sessions", cx);
        // What is typed searches every session, in place of the rows above (`set_query_source`),
        // so the menu stays the few filters until it is used as a search.
        let Some(menu) = self.open_menu.as_ref().filter(|menu| menu.key.as_ref() == "sessions-filter") else { return };
        let now = now_ms();
        let weak = cx.weak_entity();
        menu.menu.update(cx, move |menu, _| {
            menu.set_query_source(std::rc::Rc::new(move |query, _, _| {
                let query = query.to_lowercase();
                sessions
                    .iter()
                    .filter(|session| session.title.to_lowercase().contains(&query) || session.agent.to_lowercase().contains(&query))
                    .map(|session| {
                        let id = session.id.clone();
                        let weak = weak.clone();
                        MenuItem::new(session.title.clone())
                            .icon(agent_ui::model_vendor::provider_icon(&session.agent))
                            .trailing_text(relative_time(session.last_activity_at, now))
                            .on_select(move |window, cx| {
                                weak.update(cx, |this, cx| this.open_session(id.clone(), window, cx)).ok();
                            })
                            .into()
                    })
                    .collect()
            }))
        });
    }

    /// Opens one of the Sessions sidebar's own menus at `position`, so a headless snapshot can
    /// draw it (`ATHAS_SNAPSHOT_SIDEBAR_MENU`).
    pub fn show_sidebar_menu(&mut self, which: &str, position: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        match which {
            // `usage`, or `usage-codex` for the menu a Codex session opens.
            which if which.starts_with("usage") => {
                let entries = self.usage_entries(which.strip_prefix("usage-").unwrap_or(""), cx);
                self.show_menu("composer-usage", entries, position, Anchor::BottomRight, window, cx);
            }
            #[cfg(not(target_family = "wasm"))]
            "devices" => self.open_page(crate::pages::DEVICES_KIND, "Devices", cx),
            "accounts" => self.open_accounts_page(cx),
            "history" => self.open_session_history(false, cx),
            "archived" => self.open_session_history(true, cx),
            "filter" => self.show_session_filter_menu(position, window, cx),
            _ => {}
        }
    }

    /// Opens a sidebar tool's command surface, so a headless snapshot can draw it
    /// (`ATHAS_SNAPSHOT_COMMAND_SURFACE`).
    pub fn show_tool_command_surface(&mut self, which: &str, cx: &mut Context<Self>) {
        // Source Control's four and GitHub's lists open as pages in the centre now.
        if let Some(section) = git_panel::GitSection::from_key(which) {
            self.open_source_control_page(section, cx);
            return;
        }
        if let Some(section) = github_panel::Section::ALL.into_iter().find(|section| section.id() == which) {
            self.open_github_page(section, cx);
        }
    }

    /// A search field over an open menu's rows, as the Source Control menus have.
    pub(crate) fn make_menu_searchable(&mut self, key: &str, placeholder: &str, empty: &str, cx: &mut Context<Self>) {
        if self.menu_is_open(key) && let Some(menu) = self.open_menu.take() {
            self.open_menu = Some(menu.searchable(placeholder.to_string(), empty.to_string(), cx));
        }
    }


    /// What every session row needs to know, read once for the whole list: the theme and the
    /// sessions in a window of their own. Asking per row walked the open windows and formatted a
    /// tab key for each of two hundred rows, on every frame.
    pub(crate) fn session_row_context(&self, now: u64, cx: &mut Context<Self>) -> SessionRowContext {
        SessionRowContext { colors: cx.theme().colors.clone(), detached: crate::detached::detached_sessions(cx), now }
    }

    /// A sidebar session row; `emphasized` while the sidebar has focus.
    pub(crate) fn render_session_row(&self, session: &Session, active: bool, emphasized: bool, rows: &SessionRowContext, cx: &mut Context<Self>) -> gpui::AnyElement {
        self.render_session_row_in(session, active && emphasized, active, true, rows, cx)
    }

    /// A session's row; `renamable` rows turn into the rename field while it is open, so the
    /// field shows in the sidebar only, not again in the project's home.
    pub(crate) fn render_session_row_in(
        &self,
        session: &Session,
        emphasized: bool,
        active: bool,
        renamable: bool,
        rows: &SessionRowContext,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let colors = &rows.colors;
        let detached = rows.detached.contains(&session.id.0);
        if let Some((_, input, _, _)) = self.session_rename.as_ref().filter(|(id, ..)| renamable && *id == session.id) {
            return div()
                .flex()
                .w_full()
                .items_center()
                .gap(metrics::chrome_gap())
                .min_h(metrics::list_row())
                .px(metrics::space())
                .py(metrics::space_xs())
                .rounded(metrics::radius_md())
                .bg(colors.selected)
                .child(Icon::new(agent_ui::model_vendor::provider_icon(&session.agent)).size(IconSize::XSmall).color(colors.subtle_foreground))
                .child(div().flex_1().min_w_0().py(metrics::space_sm()).border_b_1().border_color(colors.primary).child(input.clone()))
                .into_any_element();
        }
        let (icon, color) = match session.status {
            SessionStatus::Idle | SessionStatus::Running => (agent_ui::model_vendor::provider_icon(&session.agent), colors.subtle_foreground),
            SessionStatus::NeedsInput => (IconName::WarningCircle, colors.warning),
            SessionStatus::ReviewReady => (IconName::CheckCircle, colors.success),
            SessionStatus::PrOpen => (IconName::GitPullRequest, colors.success),
            SessionStatus::Merged => (IconName::GitMerge, colors.merged),
            SessionStatus::Failed => (IconName::Xcircle, colors.destructive),
        };
        let icon = Icon::new(icon).size(IconSize::XSmall).color(color);
        let leading = if session.unread && !active {
            let offset = -metrics::space() / 2.;
            div()
                .relative()
                .child(icon)
                .child(
                    div()
                        .id(gpui::ElementId::Name(format!("session-unread-{}", session.id.0).into()))
                        .absolute()
                        .right(offset)
                        .bottom(offset)
                        .rounded_full()
                        .border_1()
                        .border_color(colors.window)
                        .child(ui::StatusDot::unread()),
                )
                .into_any_element()
        } else {
            icon.into_any_element()
        };
        let id = session.id.clone();
        let menu_id = session.id.clone();
        let more_id = session.id.clone();
        let more_key = format!("session-more:{}", session.id.0);
        let more_open = self.menu_is_open(&more_key);
        let trailing = div()
            .flex()
            .items_center()
            .gap(metrics::space())
            .text_size(ui::typography::text_caption())
            .text_color(colors.subtle_foreground)
            .when(session.pinned, |this| {
                this.child(Icon::new(IconName::Pin).size(IconSize::XSmall).color(colors.subtle_foreground))
            })
            .child(if session.status == SessionStatus::Running {
                ui::Spinner::new(gpui::ElementId::Name(format!("session-spinner-{}", session.id.0).into())).compact().into_any_element()
            } else {
                session_age(session.last_activity_at, rows.now).into_any_element()
            });

        let new_window_id = session.id.clone();
        SidebarListItem::new(gpui::ElementId::Name(format!("session-{}", session.id.0).into()), session.title.clone())
            .leading(leading)
            .trailing(trailing)
            .hover_trailing(
                Button::icon(gpui::ElementId::Name(format!("session-more-{}", session.id.0).into()), IconName::Dots)
                    .size(ButtonSize::Small)
                    .plane(ui::Plane::Page)
                    .active(more_open)
                    .disabled(detached)
                    .tooltip("More actions")
                    .on_click(cx.listener(move |this, event: &gpui::ClickEvent, window, cx| {
                        cx.stop_propagation();
                        let entries = this.session_menu_entries(&more_id, false, cx);
                        let position = event.position();
                        let position = point(position.x + px(8.), position.y + px(8.));
                        this.show_menu(&more_key, entries, position, Anchor::TopRight, window, cx);
                    })),
            )
            .active(active)
            .emphasized(emphasized)
            // A click opens the session; a double click moves it to a window of its own.
            .on_click(cx.listener(move |this, event: &gpui::ClickEvent, window, cx| {
                if event.click_count() == 2 {
                    this.move_session_to_new_window(&new_window_id, cx);
                } else {
                    this.open_session(id.clone(), window, cx);
                }
            }))
            .on_secondary_mouse_down(cx.listener(move |this, event: &gpui::MouseDownEvent, window, cx| {
                cx.stop_propagation();
                let entries = this.session_menu_entries(&menu_id, true, cx);
                this.show_menu("session-context", entries, event.position, Anchor::TopLeft, window, cx);
            }))
            .into_any_element()
    }

    /// A conversation an agent keeps for the project outside Athas; opening it imports it as a
    /// session the agent replays.
    pub(crate) fn render_outside_session_row(&self, session: &agent_ui::outside_sessions::OutsideSession, now: u64, cx: &mut Context<Self>) -> gpui::AnyElement {
        let colors = cx.theme().colors.clone();
        let updated = Some(session.updated_ms()).filter(|ms| *ms > 0).map(|ms| relative_time(ms, now));
        let (open, menu_session) = (session.clone(), session.clone());
        SidebarListItem::new(gpui::ElementId::Name(format!("outside-session-{}-{}", session.agent, session.session_id).into()), session.title.clone())
            .leading(Icon::new(agent_ui::model_vendor::provider_icon(&session.agent)).size(IconSize::XSmall).color(colors.subtle_foreground))
            .trailing(div().text_size(ui::typography::text_caption()).text_color(colors.subtle_foreground).children(updated))
            .on_click(cx.listener(move |this, _, _, cx| this.import_outside_session(open.clone(), cx)))
            .on_secondary_mouse_down(cx.listener(move |this, event: &gpui::MouseDownEvent, window, cx| {
                cx.stop_propagation();
                let session = menu_session.clone();
                let view = cx.entity();
                let entries: Vec<ui::MenuEntry> = vec![
                    ui::MenuItem::new("Open in Athas")
                        .icon(IconName::ChatBubbleText)
                        .on_select(move |_, cx| view.update(cx, |this, cx| this.import_outside_session(session.clone(), cx)))
                        .into(),
                ];
                this.show_menu("outside-session-context", entries, event.position, Anchor::TopLeft, window, cx);
            }))
            .into_any_element()
    }

    /// Turns a session's sidebar row into a field holding its title.
    pub fn start_session_rename(&mut self, id: &workspace::SessionId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.state.session(id) else { return };
        let title = session.title.clone();
        let input = cx.new(|cx| {
            let mut input = ui::TextInput::new(window, cx).appearance(ui::InputAppearance::Bare).placeholder("Session title");
            input.set_text(title, cx);
            input.select_all_text(cx);
            input
        });
        let subscription = cx.subscribe_in(&input, window, |this, _, event: &ui::TextInputEvent, window, cx| match event {
            ui::TextInputEvent::Confirmed => this.finish_session_rename(true, cx),
            ui::TextInputEvent::Cancelled => this.finish_session_rename(false, cx),
            ui::TextInputEvent::Blurred => {
                let Some((_, input, _, opened)) = &this.session_rename else { return };
                if opened.elapsed() < RENAME_FOCUS_SETTLE {
                    let input = input.clone();
                    window.defer(cx, move |window, cx| {
                        let handle = input.focus_handle(cx);
                        window.focus(&handle, cx);
                    });
                } else {
                    this.finish_session_rename(true, cx);
                }
            }
            _ => {}
        });
        let focus = input.clone();
        window.defer(cx, move |window, cx| {
            let handle = focus.focus_handle(cx);
            window.focus(&handle, cx);
        });
        self.session_rename = Some((id.clone(), input, subscription, std::time::Instant::now()));
        cx.notify();
    }

    fn finish_session_rename(&mut self, keep: bool, cx: &mut Context<Self>) {
        let Some((id, input, _, _)) = self.session_rename.take() else { return };
        let title = input.read(cx).text().trim().to_string();
        let changed = self.state.session(&id).is_some_and(|session| session.title != title);
        if keep && !title.is_empty() && changed {
            self.update_state(cx, |state| state.rename_session(&id, &title));
            let key = crate::centre_views::tab_key(&workspace::TabItem::Session { id: id.clone() });
            if let Some(view) = self.centre_views.get(&key).and_then(|view| view.session.clone()) {
                view.update(cx, |view, _| view.rename(title));
            }
        }
        cx.notify();
    }
}

/// How long ago a session was active, as its row says it (`relativeTime` of
/// `workbench-sessions.tsx`): now, minutes, hours, days for the first week, then weeks.
fn session_age(then: u64, now: u64) -> String {
    let minutes = now.saturating_sub(then) / 60_000;
    let (hours, days) = (minutes / 60, minutes / 1440);
    match () {
        _ if minutes < 1 => "now".into(),
        _ if hours < 1 => format!("{minutes}m"),
        _ if days < 1 => format!("{hours}h"),
        _ if days < 7 => format!("{days}d"),
        _ => format!("{}w", days / 7),
    }
}

#[cfg(test)]
mod session_age_tests {
    #[test]
    fn counts_weeks_past_the_first() {
        let now = 100 * 86_400_000;
        assert_eq!(super::session_age(now - 30_000, now), "now");
        assert_eq!(super::session_age(now - 5 * 60_000, now), "5m");
        assert_eq!(super::session_age(now - 6 * 86_400_000, now), "6d");
        assert_eq!(super::session_age(now - 63 * 86_400_000, now), "9w");
    }
}
