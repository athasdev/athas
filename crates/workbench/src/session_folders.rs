//! Folders in the Sessions list: a name sessions are filed under, with the rows that go in one
//! dragged there. A folder groups the list and nothing else -- a session keeps its project, its
//! agent and its transcript, and the sessions inside a folder keep the list's own order, most
//! recent first.
//!
//! The state is the workspace's ([`workspace::SessionFolder`]), so a folder opens again as it
//! was left and comes back with the window. What lives here is the list's half: the folder's
//! row, the rows under it (through [`ui::disclosure`], as every section of the app opens), and
//! the drag that moves a session from one to another.

use std::{rc::Rc, time::Duration};

use gpui::{
    Anchor, AnimationExt as _, AnyElement, App, Context, DragMoveEvent, ElementId, Focusable as _, ParentElement, Render,
    SharedString, Styled, Window, div, point, prelude::*,
};
use theme::ActiveTheme;
use ui::{Button, ButtonSize, Icon, IconName, IconSize, MenuEntry, MenuItem, metrics, scale::px, typography};
use workspace::{ProjectId, Session, SessionFolder, SessionId};

use crate::{Workbench, sidebar::SessionRowContext};

/// How many of a folder's sessions show before "Show more". A folder is a few rows someone put
/// together, not the whole history, so it starts taller than the list's own first few.
const FOLDER_SESSION_LIMIT: usize = 8;

/// How long a row rests over a shut folder before it opens itself.
const SPRING_OPEN: Duration = Duration::from_millis(420);

/// How much the list scrolls each time a dragged row is held against its top or bottom edge, and
/// how near the edge that is.
const EDGE_SCROLL: f32 = 14.;
const EDGE_BAND: f32 = 28.;

/// What a folder's colour is called in its menu.
fn color_label(name: &str) -> &'static str {
    match name {
        "blue" => "Blue",
        "green" => "Green",
        "yellow" => "Yellow",
        "red" => "Red",
        "purple" => "Purple",
        _ => "Colour",
    }
}

/// A folder's colour as this theme draws it: the glyph's colour and the quieter one its rows'
/// guide line takes. Every colour is the theme's own, so a folder keeps its meaning in all of
/// them rather than carrying a hue of its own.
fn folder_colors(name: Option<&str>, colors: &theme::ThemeColors) -> Option<(gpui::Hsla, gpui::Hsla)> {
    match name? {
        "blue" => Some((colors.primary, colors.primary_soft)),
        "green" => Some((colors.success, colors.success_soft)),
        "yellow" => Some((colors.warning, colors.warning_soft)),
        "red" => Some((colors.destructive, colors.destructive_soft)),
        "purple" => Some((colors.merged, colors.merged_soft)),
        _ => None,
    }
}

/// The glyph a folder carries, for one that was given one.
fn folder_icon(name: Option<&str>) -> Option<IconName> {
    IconName::from_name(name?)
}

/// A session's row in hand: dropped on a folder it is filed there, dropped on the list itself it
/// comes out of the folder it was in.
#[derive(Clone)]
pub(crate) struct DraggedSession {
    pub(crate) id: SessionId,
    pub(crate) title: SharedString,
    /// The folder it is in now, so a drop back on to that one changes nothing.
    pub(crate) folder: Option<String>,
}

/// A folder's own row in hand, for putting the folders in the order someone wants.
#[derive(Clone)]
pub(crate) struct DraggedFolder {
    pub(crate) id: String,
    pub(crate) name: SharedString,
    /// The glyph it carries, so the pill under the pointer is the row that was picked up.
    pub(crate) icon: Option<IconName>,
}

/// What follows the pointer through a drag: the row's name on a small raised pill, as the file
/// tree's dragged entry is.
pub(crate) struct DragPill {
    label: SharedString,
    icon: IconName,
}

impl Render for DragPill {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors.clone();
        div()
            // Away from the pointer's own place, so the row or folder it is over stays in view.
            .ml(px(12.))
            .mt(px(10.))
            .flex()
            .items_center()
            .gap(px(6.))
            .px(px(8.))
            .py(px(3.))
            .rounded(metrics::radius_md())
            .bg(colors.overlay)
            .border_1()
            .border_color(colors.border)
            .shadow(cx.theme().shadows.popover.clone())
            .text_size(typography::text_sm())
            .text_color(colors.foreground)
            .child(Icon::new(self.icon).size(IconSize::XSmall).color(colors.subtle_foreground))
            .child(div().max_w(px(220.)).truncate().child(self.label.clone()))
    }
}

impl Workbench {
    /// Whether the list draws the session inside a folder rather than among its own rows.
    pub(crate) fn session_is_filed(&self, session: &Session, project: Option<&ProjectId>) -> bool {
        let Some(folder) = session.folder.as_deref() else { return false };
        self.state.session_folders_in(project).any(|shown| shown.id == folder)
    }

    /// The folders of the list `project` shows, each with the sessions filed under it, in the
    /// order the state keeps them.
    fn folders_with_sessions<'a>(
        &'a self,
        project: Option<&ProjectId>,
        filter: crate::sidebar::SessionFilter,
    ) -> Vec<(&'a SessionFolder, Vec<&'a Session>)> {
        self.state
            .session_folders_in(project)
            .map(|folder| {
                let mut sessions: Vec<&Session> = self
                    .state
                    .sessions
                    .iter()
                    .filter(|session| {
                        session.folder.as_deref() == Some(folder.id.as_str())
                            && session.archived_at.is_none()
                            && !session.is_unused()
                            && filter.matches(session.status)
                    })
                    .collect();
                sessions.sort_by_key(|session| std::cmp::Reverse(session.last_activity_at));
                (folder, sessions)
            })
            .collect()
    }

    /// The folder rows of the Sessions list, between the pinned sessions and the list itself.
    /// `None` when there are none to show: a list with no folder looks exactly as it did before
    /// anyone made one.
    pub(crate) fn render_session_folders(
        &self,
        project: Option<&ProjectId>,
        focused: Option<&SessionId>,
        emphasized: bool,
        rows: &SessionRowContext,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let filter = self.session_filter;
        let folders = self.folders_with_sessions(project, filter);
        if folders.is_empty() {
            return None;
        }
        // A filter is a question about sessions; a folder with no answer to it stands aside
        // rather than taking a row to say it is empty.
        let narrowed = filter != crate::sidebar::SessionFilter::All;
        let dragging = cx.has_active_drag();
        let blocks: Vec<AnyElement> = folders
            .iter()
            .filter(|(_, sessions)| !narrowed || !sessions.is_empty())
            .map(|(folder, sessions)| self.render_session_folder(folder, sessions, focused, emphasized, dragging, rows, window, cx))
            .collect();
        if blocks.is_empty() {
            return None;
        }
        Some(div().flex().flex_col().gap(px(1.)).children(blocks).into_any_element())
    }

    /// One folder: its row, and while it is open the sessions under it. The whole block is where
    /// a dragged session lands, so a shut folder takes a drop without having to be opened first.
    #[allow(clippy::too_many_arguments)]
    fn render_session_folder(
        &self,
        folder: &SessionFolder,
        sessions: &[&Session],
        focused: Option<&SessionId>,
        emphasized: bool,
        dragging: bool,
        rows: &SessionRowContext,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let colors = &rows.colors;
        let id = folder.id.clone();
        let open = !folder.collapsed;
        let targeted = dragging && self.folder_drop.as_deref() == Some(id.as_str());
        let accent = folder_colors(folder.color.as_deref(), colors);
        let glyph = folder_icon(folder.icon.as_deref());
        let group = SharedString::from(format!("folder-block-{id}"));
        let body_id = ElementId::Name(format!("session-folder-body-{id}").into());
        let amount = ui::disclosure_frame(body_id.clone(), open, window, cx);

        let header = match self.folder_rename.as_ref().filter(|(renaming, ..)| *renaming == id) {
            // The row turns into its own name under a field, as a session's row does.
            Some((_, input, _, _)) => div()
                .flex()
                .w_full()
                .items_center()
                .gap(px(6.))
                .h(metrics::list_row())
                .px(px(6.))
                .rounded(metrics::radius_md())
                .bg(colors.selected)
                .child(Icon::new(IconName::Folder).size(IconSize::XSmall).color(colors.subtle_foreground))
                .child(div().flex_1().min_w_0().py(px(2.)).border_b_1().border_color(colors.primary).child(input.clone()))
                .into_any_element(),
            None => {
                let menu_key = format!("session-folder-menu:{id}");
                let menu_open = self.menu_is_open(&menu_key);
                let actions = {
                    let id = id.clone();
                    Button::icon(ElementId::Name(format!("session-folder-more-{id}").into()), IconName::Dots)
                        .size(ButtonSize::Small)
                        .plane(ui::Plane::Page)
                        .active(menu_open)
                        .tooltip("Folder actions")
                        .on_click(cx.listener(move |this, event: &gpui::ClickEvent, window, cx| {
                            cx.stop_propagation();
                            let entries = this.folder_menu_entries(&id, cx);
                            let position = event.position();
                            let position = point(position.x + px(8.), position.y + px(8.));
                            this.show_menu(&menu_key, entries, position, Anchor::TopRight, window, cx);
                        }))
                };
                let toggle_id = id.clone();
                let context_id = id.clone();
                ui::FolderRow::new(ElementId::Name(format!("session-folder-{id}").into()), folder.name.clone(), open)
                    .icon(glyph)
                    .accent(accent.map(|(strong, _)| strong))
                    .pinned(folder.pinned)
                    .targeted(targeted)
                    .when(targeted, |row| row.note("Move here"))
                    .trailing(actions)
                    .on_toggle(cx.listener(move |this, _, _, cx| {
                        let id = toggle_id.clone();
                        this.update_state(cx, |state| state.toggle_session_folder(&id));
                    }))
                    .on_secondary_mouse_down(cx.listener(move |this, event: &gpui::MouseDownEvent, window, cx| {
                        cx.stop_propagation();
                        let entries = this.folder_menu_entries(&context_id, cx);
                        this.show_menu("session-folder-context", entries, event.position, Anchor::TopLeft, window, cx);
                    }))
                    .into_any_element()
            }
        };
        // The row carries the folder itself, so the folders can be put in the order someone
        // wants; dropping one on another puts it in front of it.
        let dragged_folder = DraggedFolder { id: id.clone(), name: folder.name.clone().into(), icon: glyph };
        let header = div()
            .id(ElementId::Name(format!("session-folder-drag-{id}").into()))
            .on_drag(dragged_folder, |dragged, _, _, cx| {
                let (label, icon) = (dragged.name.clone(), dragged.icon.unwrap_or(IconName::Folder));
                cx.new(|_| DragPill { label, icon })
            })
            .child(header);

        let mut body: Option<AnyElement> = None;
        if amount > 0. {
            let shown = self.expanded_session_lists.get(&folder_list_key(&id)).copied().unwrap_or(FOLDER_SESSION_LIMIT);
            let visible = sessions.len().min(shown);
            let hidden = sessions.len() - visible;
            let mut column = div()
                .flex()
                .flex_col()
                .gap(px(1.))
                .ml(px(9.))
                .pl(px(5.))
                .pt(px(1.))
                .border_l_1()
                // The guide line carries the folder's colour, quietly: the rows under it are the
                // list's own and keep their colours.
                .border_color(accent.map_or(colors.divider, |(_, soft)| soft));
            if sessions.is_empty() {
                // Idle it is one quiet line, so a few empty folders do not fill the list with
                // boxes; with a row in hand it becomes the place that row would land.
                column = column.child(
                    div()
                        .my(px(1.))
                        .py(if dragging { px(6.) } else { px(2.) })
                        .rounded(metrics::radius_md())
                        .when(dragging, |this| this.border_1().border_color(if targeted { colors.primary } else { colors.border }))
                        .text_center()
                        .text_size(typography::text_caption())
                        .text_color(if targeted { colors.primary } else { colors.subtle_foreground })
                        .child(if targeted { "Drop to file it here" } else { "Drag sessions here" }),
                );
            }
            column = column.children(sessions.iter().take(visible).map(|session| {
                let row = self.render_session_row(session, focused == Some(&session.id), emphasized, rows, cx);
                let row = self.draggable_session_row(session, row, cx);
                // A session filed into a folder slides into it rather than appearing there
                // between two frames: the id holds both, so only a row that was not under this
                // folder last frame plays it. It moves rather than fades: a row that starts at
                // nothing is a row missing from the first frame a headless snapshot draws.
                div()
                    .child(row)
                    .with_animation(
                        ElementId::Name(format!("session-into-{}-{}", id, session.id.0).into()),
                        gpui::Animation::new(Duration::from_millis(180)).with_easing(gpui::ease_out_quint()),
                        |this, delta| this.ml(px((1. - delta) * 10.)),
                    )
                    .into_any_element()
            }));
            if hidden > 0 || shown > FOLDER_SESSION_LIMIT {
                let key = folder_list_key(&id);
                let step = hidden.min(crate::sidebar::SESSION_PAGE);
                let label = if hidden == 0 { "Show less".to_string() } else { format!("Show {step} more") };
                column = column.child(
                    ui::SidebarListItem::new(ElementId::Name(format!("session-folder-more-rows-{id}").into()), label)
                        .leading(
                            Icon::new(if hidden == 0 { IconName::ChevronUp } else { IconName::ChevronDown })
                                .size(IconSize::XSmall)
                                .color(colors.subtle_foreground),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            match hidden {
                                0 => {
                                    this.expanded_session_lists.remove(&key);
                                }
                                _ => {
                                    let shown = this.expanded_session_lists.entry(key.clone()).or_insert(FOLDER_SESSION_LIMIT);
                                    *shown += crate::sidebar::SESSION_PAGE;
                                }
                            }
                            cx.notify();
                        })),
                );
            }
            body = ui::disclosure_body(body_id, amount, column, window, cx);
        }

        let drop_id = id.clone();
        let hover_id = id.clone();
        let before_id = id.clone();
        div()
            .id(ElementId::Name(format!("session-folder-block-{id}").into()))
            .group(group.clone())
            .relative()
            .flex()
            .flex_col()
            .rounded(metrics::radius_md())
            // The border is always there and usually invisible, so marking the folder as where a
            // drop lands moves nothing on the way in or out.
            .border_1()
            .border_color(gpui::transparent_black())
            .when(targeted, |this| this.bg(colors.primary_soft).border_color(colors.primary))
            .on_drag_move(cx.listener(move |this, event: &DragMoveEvent<DraggedSession>, _, cx| {
                if !event.bounds.contains(&event.event.position) {
                    return;
                }
                // The list's own handler would take the mark straight off again.
                cx.stop_propagation();
                this.hover_folder(&hover_id, cx);
            }))
            .on_drop(cx.listener(move |this, dragged: &DraggedSession, _, cx| {
                cx.stop_propagation();
                this.file_session_in(&dragged.id, Some(drop_id.clone()), cx);
            }))
            .on_drop(cx.listener(move |this, dragged: &DraggedFolder, _, cx| {
                cx.stop_propagation();
                this.folder_drop = None;
                let (moved, before) = (dragged.id.clone(), before_id.clone());
                this.update_state(cx, |state| state.move_session_folder(&moved, Some(&before)));
            }))
            // Where a dragged folder would land: the line above the row it is over.
            .child(
                div()
                    .absolute()
                    .top(px(-1.))
                    .left(px(4.))
                    .right(px(4.))
                    .h(px(2.))
                    .rounded(px(1.))
                    .bg(colors.primary)
                    .invisible()
                    .drag_over::<DraggedFolder>(|style, _, _, _| style)
                    .group_drag_over::<DraggedFolder>(group, |style| style.visible()),
            )
            .child(header)
            .children(body)
            .into_any_element()
    }

    /// A session's row with its drag on it: every row of the list carries its session, so one can
    /// be put into a folder or taken out of the one it is in.
    pub(crate) fn draggable_session_row(&self, session: &Session, row: AnyElement, _cx: &mut Context<Self>) -> AnyElement {
        let dragged = DraggedSession { id: session.id.clone(), title: session.title.clone().into(), folder: session.folder.clone() };
        let icon = agent_ui::model_vendor::provider_icon(&session.agent);
        div()
            .id(ElementId::Name(format!("session-drag-{}", session.id.0).into()))
            .on_drag(dragged, move |dragged, _, _, cx| {
                let label = dragged.title.clone();
                cx.new(move |_| DragPill { label, icon })
            })
            .child(row)
            .into_any_element()
    }

    /// Marks a folder as where a drop would land, and starts the wait that opens it while it is
    /// shut. Called on every move of the pointer over it, so it does nothing when the mark is
    /// already this folder's.
    fn hover_folder(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.folder_drop.as_deref() == Some(id) {
            return;
        }
        self.folder_drop = Some(id.to_string());
        cx.notify();
        if self.state.session_folder(id).is_none_or(|folder| !folder.collapsed) {
            self.folder_spring = None;
            return;
        }
        let folder = id.to_string();
        let task = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SPRING_OPEN).await;
            this.update(cx, |this, cx| {
                // Still over it, and still something in hand.
                if this.folder_drop.as_deref() != Some(folder.as_str()) || !cx.has_active_drag() {
                    return;
                }
                this.update_state(cx, |state| state.set_session_folder_collapsed(&folder, false));
            })
            .ok();
        });
        self.folder_spring = Some((id.to_string(), task));
    }

    /// Takes the drop mark off, when the row is held over the list itself rather than a folder.
    pub(crate) fn leave_folders(&mut self, cx: &mut Context<Self>) {
        if self.folder_drop.is_none() {
            return;
        }
        self.folder_drop = None;
        self.folder_spring = None;
        cx.notify();
    }

    /// Files a session under a folder, or takes it out of the one it is in (`None`).
    pub(crate) fn file_session_in(&mut self, id: &SessionId, folder: Option<String>, cx: &mut Context<Self>) {
        self.folder_drop = None;
        self.folder_spring = None;
        let already = self.state.session(id).and_then(|session| session.folder.clone());
        if already == folder {
            cx.notify();
            return;
        }
        // A session dropped into a folder that is shut would leave no sign of where it went.
        if let Some(folder) = folder.clone() {
            self.update_state(cx, |state| state.set_session_folder_collapsed(&folder, false));
        }
        let target = folder.clone();
        self.update_state(cx, |state| state.file_session(id, target.as_deref()));
        cx.notify();
    }

    /// Makes a folder in the list in front and puts its name under a field, so it is named where
    /// it was made instead of through a dialog.
    pub(crate) fn new_session_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let project = self.state.active_project().map(|project| project.id.clone());
        let mut made = None;
        self.update_state(cx, |state| {
            made = Some(state.create_session_folder(workspace::NEW_FOLDER_NAME, project));
        });
        let Some(id) = made else { return };
        // The Sessions list has to be the one showing for the field to be in view.
        self.show_sidebar_view(workspace::SidebarView::Agents, window, cx);
        self.start_folder_rename(&id, window, cx);
    }

    /// Makes a folder and files `session` in it straight away, for a session dragged on to New
    /// folder and for the row's own menu.
    pub(crate) fn new_session_folder_with(&mut self, session: &SessionId, window: &mut Window, cx: &mut Context<Self>) {
        let project = self.state.active_project().map(|project| project.id.clone());
        let mut made = None;
        self.update_state(cx, |state| {
            made = Some(state.create_session_folder(workspace::NEW_FOLDER_NAME, project));
        });
        let Some(id) = made else { return };
        self.file_session_in(session, Some(id.clone()), cx);
        self.show_sidebar_view(workspace::SidebarView::Agents, window, cx);
        self.start_folder_rename(&id, window, cx);
    }

    /// What a folder's row offers: a session of its own, its name, and taking it away.
    pub(crate) fn folder_menu_entries(&self, id: &str, cx: &mut Context<Self>) -> Vec<MenuEntry> {
        let weak = cx.weak_entity();
        let Some(folder) = self.state.session_folder(id) else { return Vec::new() };
        let collapsed = folder.collapsed;
        let project = folder.project.clone();
        let mut entries: Vec<MenuEntry> = Vec::new();
        entries.push({
            let weak = weak.clone();
            let id = id.to_string();
            MenuItem::new("New Session in Folder")
                .icon(IconName::Plus)
                .key('n')
                .on_select(move |_, cx| {
                    let (id, project) = (id.clone(), project.clone());
                    weak.update(cx, |this, cx| {
                        let agent = this.new_session_agent(cx);
                        this.update_state(cx, |state| {
                            state.start_draft_in_folder(project.clone(), &agent, &id);
                        });
                    })
                    .ok();
                })
                .into()
        });
        entries.push({
            let weak = weak.clone();
            let id = id.to_string();
            MenuItem::new("Rename")
                .icon(IconName::PencilLine)
                .key('r')
                .on_select(move |window, cx| {
                    let id = id.clone();
                    weak.update(cx, |this, cx| this.start_folder_rename(&id, window, cx)).ok();
                })
                .into()
        });
        entries.push({
            let weak = weak.clone();
            let id = id.to_string();
            let pinned = folder.pinned;
            MenuItem::new(if pinned { "Unpin" } else { "Pin" })
                .icon(if pinned { IconName::PinSlash } else { IconName::Pin })
                .key('p')
                .on_select(move |_, cx| {
                    let id = id.clone();
                    weak.update(cx, |this, cx| this.update_state(cx, |state| state.set_session_folder_pinned(&id, !pinned))).ok();
                })
                .into()
        });
        entries.push(self.folder_color_entry(id, cx).into());
        entries.push(self.folder_icon_entry(id, cx).into());
        entries.push(MenuEntry::Separator);
        entries.push({
            let weak = weak.clone();
            let id = id.to_string();
            MenuItem::new(if collapsed { "Expand" } else { "Collapse" })
                .icon(if collapsed { IconName::ChevronDown } else { IconName::ChevronRight })
                .on_select(move |_, cx| {
                    let id = id.clone();
                    weak.update(cx, |this, cx| this.update_state(cx, |state| state.toggle_session_folder(&id))).ok();
                })
                .into()
        });
        entries.push(MenuEntry::Separator);
        entries.push({
            let weak = weak.clone();
            let id = id.to_string();
            MenuItem::new("Delete Folder")
                .icon(IconName::Trash)
                .on_select(move |_, cx| {
                    let id = id.clone();
                    weak.update(cx, |this, cx| this.delete_session_folder(&id, cx)).ok();
                })
                .destructive()
                .into()
        });
        entries
    }

    /// Colour: the theme's own colours by name, the folder's one marked. The row says which it
    /// is already in, so the fly-out answers only what to change it to.
    fn folder_color_entry(&self, id: &str, cx: &mut Context<Self>) -> MenuItem {
        let weak = cx.weak_entity();
        let colors = cx.theme().colors.clone();
        let current = self.state.session_folder(id).and_then(|folder| folder.color.clone());
        let row = |label: &'static str, color: Option<&'static str>, icon: IconName, tint: Option<gpui::Hsla>| {
            let weak = weak.clone();
            let id = id.to_string();
            let item = MenuItem::new(label).icon(icon).checked(current.as_deref() == color).on_select(move |_, cx| {
                let id = id.clone();
                weak.update(cx, |this, cx| this.update_state(cx, |state| state.set_session_folder_color(&id, color))).ok();
            });
            match tint {
                Some(tint) => item.icon_tint(tint),
                None => item,
            }
        };
        let mut rows: Vec<MenuEntry> = vec![row("No colour", None, IconName::CircleDotted, None).into()];
        for name in workspace::FOLDER_COLORS {
            let tint = folder_colors(Some(name), &colors).map(|(strong, _)| strong);
            rows.push(row(color_label(name), Some(name), IconName::CircleDot, tint).into());
        }
        MenuItem::new("Colour")
            .icon(IconName::Palette)
            .value(current.as_deref().map_or("None", color_label))
            .submenu(rows)
    }

    /// Icon: the short set a folder can carry, drawn in the folder's own colour so the fly-out
    /// shows what the row will look like.
    fn folder_icon_entry(&self, id: &str, cx: &mut Context<Self>) -> MenuItem {
        let weak = cx.weak_entity();
        let colors = cx.theme().colors.clone();
        let folder = self.state.session_folder(id);
        let current = folder.and_then(|folder| folder.icon.clone());
        let tint = folder_colors(folder.and_then(|folder| folder.color.as_deref()), &colors).map(|(strong, _)| strong);
        let row = |label: String, icon: IconName, name: Option<&'static str>| {
            let weak = weak.clone();
            let id = id.to_string();
            let item = MenuItem::new(label).icon(icon).checked(current.as_deref() == name).on_select(move |_, cx| {
                let id = id.clone();
                weak.update(cx, |this, cx| this.update_state(cx, |state| state.set_session_folder_icon(&id, name))).ok();
            });
            match tint {
                Some(tint) => item.icon_tint(tint),
                None => item,
            }
        };
        let mut rows: Vec<MenuEntry> = vec![row("Folder".to_string(), IconName::Folder, None).into()];
        for name in workspace::FOLDER_ICONS {
            let Some(icon) = IconName::from_name(name) else { continue };
            rows.push(row(icon_label(name), icon, Some(name)).into());
        }
        MenuItem::new("Icon")
            .icon(current.as_deref().and_then(IconName::from_name).unwrap_or(IconName::Folder))
            .value(current.as_deref().map_or_else(|| "Folder".to_string(), icon_label))
            .submenu(rows)
    }

    /// Takes a folder away. The sessions it held go back to the list, and the notice puts the
    /// folder back with them: nothing here is worth a confirmation dialog.
    fn delete_session_folder(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(folder) = self.state.session_folder(id).cloned() else { return };
        let index = self.state.session_folders.iter().position(|shown| shown.id == folder.id).unwrap_or_default();
        let members: Vec<SessionId> =
            self.state.sessions.iter().filter(|session| session.folder.as_deref() == Some(id)).map(|session| session.id.clone()).collect();
        let name = folder.name.clone();
        self.update_state(cx, |state| state.delete_session_folder(id));
        let weak = cx.weak_entity();
        let undo = Rc::new(move |_: &mut Window, cx: &mut App| {
            let (folder, members) = (folder.clone(), members.clone());
            weak.update(cx, |this, cx| this.update_state(cx, |state| state.restore_session_folder(folder, index, &members))).ok();
        });
        notifications::notify_with(
            cx,
            notifications::NotificationKind::Info,
            notifications::NotificationCategory::Athas,
            "Folder deleted",
            Some(format!("The sessions in \u{201c}{name}\u{201d} are back in the list.").into()),
            None,
            notifications::ToastOptions {
                action: Some(notifications::NotificationAction { label: "Undo".into(), handler: undo }),
                ..Default::default()
            },
        );
    }

    /// Turns a folder's row into a field holding its name.
    pub(crate) fn start_folder_rename(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(folder) = self.state.session_folder(id) else { return };
        let name = folder.name.clone();
        // A shut folder opens, so the rows the name belongs to are in view while it is typed.
        let id = id.to_string();
        let open = id.clone();
        self.update_state(cx, |state| state.set_session_folder_collapsed(&open, false));
        let input = cx.new(|cx| {
            let mut input = ui::TextInput::new(window, cx).appearance(ui::InputAppearance::Bare).placeholder("Folder name");
            input.set_text(name, cx);
            input.select_all_text(cx);
            input
        });
        let subscription = cx.subscribe_in(&input, window, |this, _, event: &ui::TextInputEvent, window, cx| match event {
            ui::TextInputEvent::Confirmed => this.finish_folder_rename(true, cx),
            ui::TextInputEvent::Cancelled => this.finish_folder_rename(false, cx),
            ui::TextInputEvent::Blurred => {
                let Some((_, input, _, opened)) = &this.folder_rename else { return };
                // The menu that asked for the rename closes a moment after the field opens, and
                // closing it takes the focus with it.
                if opened.elapsed() < crate::sidebar::RENAME_FOCUS_SETTLE {
                    let input = input.clone();
                    window.defer(cx, move |window, cx| {
                        let handle = input.focus_handle(cx);
                        window.focus(&handle, cx);
                    });
                } else {
                    this.finish_folder_rename(true, cx);
                }
            }
            _ => {}
        });
        let focus = input.clone();
        window.defer(cx, move |window, cx| {
            let handle = focus.focus_handle(cx);
            window.focus(&handle, cx);
        });
        self.folder_rename = Some((id, input, subscription, std::time::Instant::now()));
        cx.notify();
    }

    fn finish_folder_rename(&mut self, keep: bool, cx: &mut Context<Self>) {
        let Some((id, input, _, _)) = self.folder_rename.take() else { return };
        let name = input.read(cx).text().trim().to_string();
        let changed = self.state.session_folder(&id).is_some_and(|folder| folder.name != name);
        if keep && !name.is_empty() && changed {
            self.update_state(cx, |state| state.rename_session_folder(&id, &name));
        }
        cx.notify();
    }

    /// Move to Folder, for a session's own menu: the folders of its list, the one it is in
    /// marked, and a new folder to file it under.
    pub(crate) fn move_to_folder_entry(&self, id: &SessionId, disabled: bool, cx: &mut Context<Self>) -> Option<MenuItem> {
        let weak = cx.weak_entity();
        let project = self.state.active_project().map(|project| project.id.clone());
        let folders: Vec<&SessionFolder> = self.state.session_folders_in(project.as_ref()).collect();
        let current = self.state.session(id).and_then(|session| session.folder.clone());
        let mut rows: Vec<MenuEntry> = vec![{
            let weak = weak.clone();
            let session = id.clone();
            MenuItem::new("New Folder…")
                .icon(IconName::FolderPlus)
                .on_select(move |window, cx| {
                    let session = session.clone();
                    weak.update(cx, |this, cx| this.new_session_folder_with(&session, window, cx)).ok();
                })
                .into()
        }];
        if !folders.is_empty() {
            rows.push(MenuEntry::Separator);
        }
        let colors = cx.theme().colors.clone();
        for folder in &folders {
            let weak = weak.clone();
            let session = id.clone();
            let folder_id = folder.id.clone();
            // Each row is the folder as the list draws it: its glyph, in its colour.
            let item = MenuItem::new(folder.name.clone())
                .icon(folder_icon(folder.icon.as_deref()).unwrap_or(IconName::Folder))
                .checked(current.as_deref() == Some(folder.id.as_str()))
                .on_select(move |_, cx| {
                    let (session, folder) = (session.clone(), folder_id.clone());
                    weak.update(cx, |this, cx| this.file_session_in(&session, Some(folder), cx)).ok();
                });
            let tint = folder_colors(folder.color.as_deref(), &colors).map(|(strong, _)| strong);
            rows.push(match tint {
                Some(tint) => item.icon_tint(tint).into(),
                None => item.into(),
            });
        }
        if current.is_some() {
            let weak = weak.clone();
            let session = id.clone();
            rows.push(MenuEntry::Separator);
            rows.push(
                MenuItem::new("Remove from Folder")
                    .icon(IconName::Xcircle)
                    .on_select(move |_, cx| {
                        let session = session.clone();
                        weak.update(cx, |this, cx| this.file_session_in(&session, None, cx)).ok();
                    })
                    .into(),
            );
        }
        let in_now = current
            .as_deref()
            .and_then(|id| folders.iter().find(|folder| folder.id == id))
            .map(|folder| folder.name.clone())
            .unwrap_or_else(|| "None".to_string());
        Some(
            MenuItem::new("Move to Folder")
                .icon(IconName::Folder)
                .value(in_now)
                .disabled(disabled)
                .submenu(rows)
                .searchable_submenu("Search folders…", "No folders"),
        )
    }

    /// Scrolls the list while a row is held against its top or bottom edge, so a session can be
    /// carried to a folder that is off screen.
    pub(crate) fn scroll_sessions_for_drag(&self, scroll: &gpui::ScrollHandle, event: &DragMoveEvent<DraggedSession>) {
        let bounds = event.bounds;
        let y = f32::from(event.event.position.y);
        let (top, bottom) = (f32::from(bounds.origin.y), f32::from(bounds.origin.y + bounds.size.height));
        let step = if y - top < EDGE_BAND {
            EDGE_SCROLL
        } else if bottom - y < EDGE_BAND {
            -EDGE_SCROLL
        } else {
            return;
        };
        let offset = scroll.offset();
        let furthest = scroll.max_offset().y;
        let next = (offset.y + px(step)).clamp(-furthest, px(0.));
        scroll.set_offset(point(offset.x, next));
    }
}

/// What a folder's icon is called in its menu: the word someone would use for it, not the icon's
/// own name.
fn icon_label(name: &str) -> String {
    match name {
        "FolderStar" => "Starred",
        "Bug" => "Bugs",
        "Rocket" => "Shipping",
        "CheckCircle" => "Done",
        "GitBranch" => "Branches",
        "Terminal" => "Terminal",
        "BookOpen" => "Reading",
        "Sparkle" => "Ideas",
        other => other,
    }
    .to_string()
}

/// Where a folder's "Show more" keeps how many rows it shows; the list's own pages share the map.
fn folder_list_key(id: &str) -> String {
    format!("folder:{id}")
}
