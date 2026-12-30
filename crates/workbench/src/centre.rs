use ui::scale::px;
use gpui::{AnyElement, App, Context, DragMoveEvent, IntoElement, MouseButton, ParentElement, SharedString, Styled, StyledImage, Window, canvas, div, prelude::*, relative};
use theme::ActiveTheme;
use ui::{Button, ButtonSize, ButtonVariant, EmptyState, framed_pane, Icon, IconName, IconSize, pane_actions, pane_header, Tab, metrics};
use workspace::{DropZone, PaneNode, Panes, SplitAxis, TabItem, project_name};

/// `shouldShowTabCloseButton`: pinned tabs always show their pin.
fn close_button_shown(visibility: &str, active: bool, pinned: bool) -> bool {
    pinned || visibility == "always" || (visibility == "active" && active)
}

use agent_ui::DraggedTab;
use crate::session_folders::DraggedSession;

trait TabSource {
    fn source(&self, state: &workspace::WorkspaceState, cx: &Context<Workbench>) -> Option<(u64, usize)>;
}

impl TabSource for DraggedTab {
    fn source(&self, state: &workspace::WorkspaceState, cx: &Context<Workbench>) -> Option<(u64, usize)> {
        if self.owner != cx.entity_id() {
            return None;
        }
        let group = state.bottom.group(self.group).or_else(|| state.centre_panes()?.group(self.group))?;
        let index = group.tabs.tabs.iter().position(|item| *item == self.item)?;
        Some((self.group, index))
    }
}

/// The tab under the pointer while it is dragged.
struct DraggedTabPreview(String, IconName);

impl gpui::Render for DraggedTabPreview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        ui::drag_preview(self.0.clone(), Some(self.1), cx)
    }
}

#[derive(Clone)]
enum TabLeading {
    /// The agent's id, not its mark: a dragged tab carries this and draws the mark later.
    Brand(String),
    Favicon(SharedString),
    /// An extension's own mark: its asset path or a CDN URL, and whether it is drawn in the text
    /// colour (a monochrome glyph) or as it comes (a brand's own colours).
    Mark { source: SharedString, monochrome: bool },
    File(String),
    Icon(IconName),
}

impl TabLeading {
    fn apply(&self, tab: Tab, cx: &App) -> Tab {
        match self {
            TabLeading::Brand(agent) => tab.leading(agent_ui::model_vendor::agent_mark(agent, px(12.), cx.theme().colors.foreground)),
            TabLeading::Favicon(url) => {
                let globe = cx.theme().colors.subtle_foreground;
                let fallback = move || Icon::new(IconName::Globe).size(IconSize::XSmall).color(globe).into_any_element();
                tab.leading(gpui::img(url.clone()).flex_none().size(px(12.)).object_fit(gpui::ObjectFit::Contain).with_loading(fallback).with_fallback(fallback))
            }
            TabLeading::Mark { source, monochrome } => match monochrome {
                true => tab.leading(gpui::svg().path(source.clone()).flex_none().size(px(12.)).text_color(cx.theme().colors.foreground)),
                false => tab.leading(gpui::img(source.clone()).flex_none().size(px(12.)).object_fit(gpui::ObjectFit::Contain)),
            },
            TabLeading::File(name) => match extensions::file_icon(name, px(12.), cx) {
                Some(icon) => tab.leading(icon),
                None => tab.icon(IconName::File),
            },
            TabLeading::Icon(icon) => tab.icon(*icon),
        }
    }
}

/// Where a dragged tab will land: a 2px bar in the gap before that tab, 4px in from top and
/// bottom, so the strip does not shift while a tab is dragged.
fn tab_drop_marker(group: SharedString, color: gpui::Hsla, left: gpui::Pixels) -> gpui::Div {
    div()
        .absolute()
        .top(px(4.))
        .bottom(px(4.))
        .left(left)
        .w(px(2.))
        .bg(color)
        .invisible()
        // GPUI applies drag-over styles, group ones included, only to an element with a hitbox;
        // this no-op `drag_over` gives the bar one, which takes no clicks from the tab under it.
        .drag_over::<DraggedTab>(|style, _, _, _| style)
        .group_drag_over::<DraggedTab>(group, |style| style.visible())
}

/// What every group of the split needs to know about the whole.
struct PaneLayout<'a> {
    panes: &'a Panes,
    /// The group in the top-left corner, under the floating title controls.
    leading: u64,
    /// The group in the top-right corner, which carries the centre's own actions.
    trailing: u64,
}

fn top_left(node: &PaneNode) -> u64 {
    match node {
        PaneNode::Group { id } => *id,
        PaneNode::Split { first, .. } => top_left(first),
    }
}

fn top_right(node: &PaneNode) -> u64 {
    match node {
        PaneNode::Group { id } => *id,
        PaneNode::Split { axis: SplitAxis::Horizontal, second, .. } => top_right(second),
        PaneNode::Split { first, .. } => top_right(first),
    }
}

use gpui::AnimationExt as _;

use crate::{Drag, NewSession, OpenProject, QuickOpen, Workbench};

impl Workbench {
    /// The centre: the tabs of the session or project in front, and the bottom pane below them.
    pub(crate) fn render_centre(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let bottom = (self.state.layout.bottom_pane_visible && !self.centre_maximized) || self.bottom_motion.visible();
        let bottom_full_screen = self.bottom_full_screen && self.state.layout.bottom_pane_visible;
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w(metrics::min_centre_width())
            .min_h_0()
            .when(bottom_full_screen, |this| this.child(self.render_bottom_content(window, cx)))
            .when(!bottom_full_screen, |this| {
                this.child(self.render_editor_island(window, cx))
                    .when(bottom, |this| this.child(self.render_bottom_pane(window, cx)))
            })
    }

    /// What the bottom pane shows (`bottomPaneActiveTab`): the terminals, the debugger with a
    /// header of its own, or the editor groups moved down there.
    fn render_bottom_content(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        match self.state.layout.bottom_tab {
            workspace::BottomTab::Buffers if !self.state.bottom.is_empty() => {
                let panes = self.state.bottom.clone();
                let layout = PaneLayout { panes: &panes, leading: u64::MAX, trailing: u64::MAX };
                div().flex().flex_col().flex_1().min_h_0().child(self.render_pane_node(&panes.root, &layout, window, cx)).into_any_element()
            }
            workspace::BottomTab::Debugger if self.debugger.is_some() => {
                let full_screen = self.bottom_full_screen;
                let header = div()
                    .absolute()
                    .top(px(6.))
                    .right(px(8.))
                    .child(
                        pane_actions()
                            .child(
                                Button::icon("debugger-full-screen", if full_screen { IconName::ArrowsIn } else { IconName::ArrowsOut })
                                    .size(ButtonSize::Small)
                                    .tooltip(if full_screen { "Exit full screen Run and Debug" } else { "Full screen Run and Debug" })
                                    .on_click(cx.listener(|this, _, _, cx| this.toggle_bottom_full_screen(cx))),
                            )
                            .child(
                                Button::icon("debugger-hide", IconName::X)
                                    .size(ButtonSize::Small)
                                    .tooltip("Close Panel")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.bottom_full_screen = false;
                                        this.update_state(cx, |state| state.layout.bottom_pane_visible = false);
                                        this.restore_focus(window, cx);
                                    })),
                            ),
                    );
                framed_pane()
                    .relative()
                    .flex_1()
                    .child(div().flex().flex_col().flex_1().min_h_0().children(self.debugger.as_ref().map(|(debugger, _)| debugger.clone())))
                    .child(header)
                    .into_any_element()
            }
            _ => framed_pane().flex_1().children(self.terminal.as_ref().map(|(terminal, _)| terminal.clone())).into_any_element(),
        }
    }

    fn render_editor_island(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let panes = self.state.centre_panes().cloned().unwrap_or_default();
        if let Some(group) = self.fullscreen_group.filter(|group| panes.group(*group).is_some()) {
            let layout = PaneLayout { panes: &panes, leading: group, trailing: group };
            return self.render_group(group, &layout, window, cx);
        }
        let leading = top_left(&panes.root);
        let trailing = top_right(&panes.root);
        let layout = PaneLayout { panes: &panes, leading, trailing };
        self.render_pane_node(&panes.root, &layout, window, cx)
    }

    fn render_pane_node(&self, node: &PaneNode, layout: &PaneLayout, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        match node {
            PaneNode::Group { id } => self.render_group(*id, layout, window, cx),
            PaneNode::Split { id, axis, ratio, first, second } => {
                let horizontal = *axis == SplitAxis::Horizontal;
                let split_id = *id;
                let axis = *axis;
                let ratio = *ratio;
                let sizes = self.split_sizes.clone();
                let resizing = matches!(self.drag, Some(Drag::Split { split, .. }) if split == split_id);
                let focus = self.split_focus.borrow_mut().entry(split_id).or_insert_with(|| cx.focus_handle()).clone();
                let focused = focus.is_focused(window);
                // Primary while dragged; hovered or focused (it takes focus for the arrow keys) it
                // shows the strong border, so a finished drag does not leave it lit.
                let line = if resizing { cx.theme().colors.primary } else { cx.theme().colors.border_strong };
                let divider = cx.theme().colors.divider;
                let handle = div()
                    .id(("split-handle", split_id as usize))
                    .track_focus(&focus.tab_stop(true))
                    .on_key_down(cx.listener(move |this, event: &gpui::KeyDownEvent, _, cx| {
                        let keystroke = &event.keystroke;
                        if keystroke.modifiers.platform || keystroke.modifiers.control || keystroke.modifiers.alt {
                            return;
                        }
                        let Some(next) = workspace::split_ratio_for_key(ratio, &keystroke.key, keystroke.modifiers.shift, horizontal) else { return };
                        cx.stop_propagation();
                        this.update_state(cx, |state| state.set_split_ratio(split_id, next));
                    }))
                    .on_click(cx.listener(move |this, event: &gpui::ClickEvent, _, cx| {
                        if event.click_count() == 2 {
                            this.update_state(cx, |state| state.set_split_ratio(split_id, 0.5));
                        }
                    }))
                    .flex()
                    .items_center()
                    .justify_center()
                    .group("split-handle")
                    .when(horizontal, |this| this.cursor_col_resize())
                    .when(!horizontal, |this| this.cursor_row_resize())
                    .child(
                        div()
                            .when(horizontal, |this| this.w(px(1.)).h_full())
                            .when(!horizontal, |this| this.h(px(1.)).w_full())
                            .when(resizing || focused, |this| this.bg(line))
                            .group_hover("split-handle", move |style| style.bg(line)),
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, event: &gpui::MouseDownEvent, window, cx| {
                            if let Some(focus) = this.split_focus.borrow().get(&split_id) {
                                window.focus(focus, cx);
                            }
                            this.drag = Some(Drag::Split {
                                split: split_id,
                                horizontal: axis == SplitAxis::Horizontal,
                                start: if horizontal { event.position.x } else { event.position.y },
                                start_ratio: ratio,
                            });
                            cx.stop_propagation();
                            cx.notify();
                        }),
                    );
                div()
                    .relative()
                    .flex()
                    .when(horizontal, |this| this.flex_row())
                    .when(!horizontal, |this| this.flex_col())
                    .flex_1()
                    .size_full()
                    .min_w_0()
                    .min_h_0()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_basis(gpui::relative(ratio))
                            .flex_shrink(1.)
                            .min_w_0()
                            .min_h_0()
                            .child(self.render_pane_node(first, layout, window, cx)),
                    )
                    .child(crate::resize_edge(horizontal, divider, handle))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .min_h_0()
                            .child(self.render_pane_node(second, layout, window, cx)),
                    )
                    .child(
                        canvas(
                            move |bounds, _, _| {
                                let size = if horizontal { bounds.size.width } else { bounds.size.height };
                                sizes.borrow_mut().insert(split_id, size);
                            },
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .size_full(),
                    )
                    .into_any_element()
            }
        }
    }

    fn render_group(&self, group_id: u64, layout: &PaneLayout, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(group) = layout.panes.group(group_id) else { return div().into_any_element() };
        let tabs = group.tabs.clone();
        let platform = self.platform;
        let split = layout.panes.groups.len() > 1;
        // The single editor group's tabs stand in the title bar, as a browser's do; a split keeps
        // a strip on each group, and the groups moved into the bottom pane keep theirs.
        let in_title = self.tabs_in_title.get() && !split && layout.leading != u64::MAX;
        // While the sidebar is hidden, the title controls float over the top-left header.
        let leading_space = px(0.);
        let trailing = group_id == layout.trailing;
        let trailing_space = if trailing && matches!(platform, crate::Platform::Windows | crate::Platform::Linux) {
            px(116.)
        } else {
            px(0.)
        };

        let (show_icons, close_visibility) = {
            let settings = settings::get(cx);
            (settings.show_tab_icons, settings.tab_close_button_visibility.clone())
        };
        let scroll = {
            let mut scrolls = self.tab_scrolls.borrow_mut();
            let (handle, shown) = scrolls.entry(group_id).or_default();
            // Bring the tab in front into view when it changes or a tab opens.
            if tabs.active.is_some() && *shown != tabs.active {
                if let Some(active) = tabs.active {
                    handle.scroll_to_item(active);
                }
                *shown = tabs.active;
            }
            handle.clone()
        };
        let strip_plane = if in_title { ui::Plane::Page } else { ui::Plane::Content };
        // Over glass no fade can be painted at the strip's ends, so a tab cut off there goes
        // faint instead. Never the one in front: its foot covers the card's line.
        let fade_tabs = ui::see_through(ui::plane_color(strip_plane, cx));
        let owner = cx.entity_id();
        let pin_count = tabs.pinned;
        let drop_marker = cx.theme().colors.primary;
        let marker_left = -(metrics::chrome_gap() / 2. + px(1.));
        let file_paths: Vec<Option<&str>> = tabs.tabs.iter().map(|item| if let TabItem::File { path } = item { Some(path.as_str()) } else { None }).collect();
        let tab_details = tab_details(&file_paths);
        // The welcome opens as a tab of its own in the top-left group (`openOnboardingBuffer`).
        let welcome = self.onboarding.as_ref().filter(|_| group_id == layout.leading).map(|(view, _)| view.clone());
        let draft = self.state.session_draft().filter(|_| group_id == layout.panes.active && layout.leading != u64::MAX);
        let welcome_active = welcome.is_some() && (self.onboarding_reopened || (draft.is_none() && tabs.tabs.is_empty()));
        let close_shortcut = cx
            .try_global::<keymap::ActiveKeymap>()
            .and_then(|active| keymap::shortcuts_by_command(&active.bindings).get("file.close").map(|key| SharedString::from(keymap::display_key(key))));
        let mut tab_elements: Vec<AnyElement> = tabs
            .tabs
            .iter()
            .enumerate()
            .map(|(index, item)| {
                let (label, icon) = self.tab_label(item);
                let active = tabs.active == Some(index) && !welcome_active;
                let pinned = tabs.is_pinned(index);
                let (brand, attention) = self.tab_decoration(item);
                let mark = self.tab_mark(group_id, item, cx).or_else(|| self.session_model_mark(item, cx));
                let leading = show_icons.then(|| match (brand, self.tab_favicon(group_id, item, cx), mark, item) {
                    // A session on a downloaded model wears the model's family mark, as its chip does.
                    (Some(_), _, Some((source, monochrome)), TabItem::Session { .. }) => TabLeading::Mark { source, monochrome },
                    (Some(brand), _, _, _) => TabLeading::Brand(brand),
                    (None, Some(url), _, _) => TabLeading::Favicon(url),
                    (None, None, Some((source, monochrome)), _) => TabLeading::Mark { source, monochrome },
                    (None, None, None, TabItem::File { path }) => TabLeading::File(path.rsplit(['/', '\\']).next().unwrap_or(path).to_string()),
                    (None, None, None, _) => TabLeading::Icon(icon),
                });
                let url = match item {
                    TabItem::Resource { kind, id, .. } if kind == browser_view::BROWSER_KIND => self.centre_views
                        .get(&crate::centre_views::view_key(group_id, item))
                        .and_then(|view| view.view.clone().downcast::<browser_view::BrowserPage>().ok())
                        .map(|page| page.read(cx).url().to_string())
                        .or_else(|| browser_view::pages::with_store(|store| store.get(id).map(|p| p.url.clone())))
                        .filter(|url| !url.is_empty()),
                    _ => None,
                };
                let preview_label = label.clone();
                let source = cx.weak_entity();
                let dragged = DraggedTab { owner, item: item.clone(), group: group_id, index, url };
                let warning = cx.theme().colors.warning;
                // A rule between two tabs that are both behind, as a browser draws them.
                let next_active = tabs.active == Some(index + 1) && !welcome_active;
                let tab = Tab::new(gpui::ElementId::Name(format!("tab-{group_id}-{index}").into()), label)
                    .chrome(in_title)
                    .separator(in_title && !next_active && index + 1 < tabs.tabs.len())
                    .detail(tab_details[index].clone().map(SharedString::from))
                    .when_some(leading, |tab, leading| leading.apply(tab, cx))
                    .when(attention, |tab| tab.indicator(div().flex_none().size(px(8.)).rounded_full().bg(warning)))
                    .dirty(self.dirty_tabs.contains(&crate::centre_views::view_key(group_id, item)))
                    .active(active)
                    .pinned(pinned)
                    .close_shortcut(close_shortcut.clone().filter(|_| !pinned))
                    .show_close(close_button_shown(&close_visibility, active, pinned))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.onboarding_reopened = false;
                        this.update_state(cx, |state| {
                            state.focus_group(group_id);
                            state.activate_tab(index);
                        });
                        // The tab that had focus is no longer drawn; keys pressed with focus on
                        // it reach no handler, so ⌘2 and the others would go nowhere.
                        this.focus_front_tab(window, cx)
                    }))
                    .on_close(cx.listener(move |this, _, window, cx| {
                        if pinned {
                            this.update_state(cx, |state| {
                                state.focus_group(group_id);
                                state.toggle_tab_pinned(index);
                            });
                        } else {
                            this.close_tabs_guarded(
                                move |state| {
                                    state.focus_group(group_id);
                                    state.close_tab(index);
                                },
                                window,
                                cx,
                            );
                        }
                    }))
                    .on_middle_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.close_tabs_guarded(
                            move |state| {
                                state.focus_group(group_id);
                                state.close_tab(index);
                            },
                            window,
                            cx,
                        );
                    }))
                    .on_secondary_mouse_down(cx.listener({
                        let item = item.clone();
                        move |this, event: &gpui::MouseDownEvent, window, cx| {
                            this.update_state(cx, |state| state.focus_group(group_id));
                            let entries = this.tab_menu_entries(index, &item, cx);
                            this.show_menu("tab-context", entries, event.position, gpui::Anchor::TopLeft, window, cx);
                        }
                    }));
                let element = div()
                    .id(gpui::ElementId::Name(format!("tab-drag-{group_id}-{index}").into()))
                    .relative()
                    // The header's window-drag handler would start moving the window on the first mouse move,
                    // before the tab's own drag passes its threshold.
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_drag(dragged, move |dragged, _, _, cx| {
                        source.update(cx, |this, _| this.outgoing_drag = Some((Some(group_id), dragged.item.clone()))).ok();
                        cx.new(|_| DraggedTabPreview(preview_label.clone(), icon))
                    })
                    .on_drag_move(cx.listener(move |this, event: &DragMoveEvent<ui::DraggedEntry>, _, cx| {
                        this.hover_tab(group_id, index, event.bounds.contains(&event.event.position), cx);
                    }))
                    .on_drag_move(cx.listener(move |this, event: &DragMoveEvent<gpui::ExternalPaths>, _, cx| {
                        this.hover_tab(group_id, index, event.bounds.contains(&event.event.position), cx);
                    }))
                    .on_drag_move(cx.listener(move |this, event: &DragMoveEvent<ui::DraggedResource>, _, cx| {
                        this.hover_tab(group_id, index, event.bounds.contains(&event.event.position), cx);
                    }))
                    .on_drag_move(cx.listener(move |this, event: &DragMoveEvent<ui::DraggedSelection>, _, cx| {
                        this.hover_tab(group_id, index, event.bounds.contains(&event.event.position), cx);
                    }))
                    .on_drag_move(cx.listener(move |this, event: &DragMoveEvent<DraggedTab>, _, cx| {
                        this.hover_tab(group_id, index, event.bounds.contains(&event.event.position), cx);
                    }))
                    .on_drag_move(cx.listener(move |this, event: &DragMoveEvent<DraggedSession>, _, cx| {
                        this.hover_tab(group_id, index, event.bounds.contains(&event.event.position), cx);
                    }))
                    .when(fade_tabs && !active, |this| this.opacity(ui::side_fade_opacity(&scroll, index)))
                    .child(tab)
                    .children([false, true].map(|after| {
                        let before = index + usize::from(after);
                        ui::tab_drop_target::<DraggedTab>(after, drop_marker, move |drag| {
                            if drag.owner != owner {
                                return false;
                            }
                            if drag.group != group_id {
                                return before >= pin_count;
                            }
                            let allowed = if drag.index < pin_count { before <= pin_count } else { before >= pin_count };
                            allowed && before != drag.index && before != drag.index + 1
                        })
                        .when(index == 0 && !after, |target| target.left_0())
                        .on_drop(cx.listener(move |this, dragged: &DraggedTab, _, cx| {
                            this.tab_drop_zone = None;
                            if let Some((from, index)) = dragged.source(&this.state, cx) {
                                this.update_state(cx, |state| state.drop_tab_before(from, index, group_id, before));
                            }
                        }))
                    }));
                // A tab opened lands in the strip rather than blinking into it. The id carries the
                // slot, so only a slot that was not there last frame -- the new tab -- plays it.
                div()
                    .flex_none()
                    .child(element)
                    .with_animation(
                        gpui::ElementId::Name(format!("tab-in-{group_id}-{index}").into()),
                        gpui::Animation::new(std::time::Duration::from_millis(160)).with_easing(gpui::ease_out_quint()),
                        |this, delta| this.opacity(delta).mt(px((1. - delta) * 8.)),
                    )
                    .into_any_element()
            })
            .collect();
        if let Some(view) = welcome.clone() {
            let title = view.read(cx).title();
            tab_elements.push(
                // As for the other tabs: the header's window drag must not take the press.
                div().on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()).child(
                Tab::new(gpui::ElementId::Name(format!("tab-welcome-{group_id}").into()), title)
                    .chrome(in_title)
                    .when(show_icons, |tab| tab.icon(IconName::File))
                    .active(welcome_active)
                    .show_close(close_button_shown(&close_visibility, welcome_active, false))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.onboarding_reopened = true;
                        cx.notify();
                    }))
                    .on_close(move |_, _, cx| view.update(cx, |view, cx| view.close(cx))),
                )
                .into_any_element(),
            );
        }
        let tab_count = tabs.tabs.len();
        let end_group = SharedString::from(format!("tab-drop-{group_id}-end"));
        tab_elements.push(
            div()
                .id(gpui::ElementId::Name(format!("tab-drop-end-{group_id}").into()))
                .group(end_group.clone())
                .relative()
                .flex_1()
                .min_w(px(24.))
                .h_full()
                .on_drop(cx.listener(move |this, dragged: &DraggedTab, _, cx| {
                    cx.stop_propagation();
                    this.tab_drop_zone = None;
                    let Some((from, from_index)) = dragged.source(&this.state, cx) else { return };
                    this.update_state(cx, |state| state.drop_tab_before(from, from_index, group_id, tab_count));
                }))
                .child(tab_drop_marker(end_group, drop_marker, if tab_count == 0 { px(0.) } else { marker_left }))
                .into_any_element(),
        );

        let vim_editor = tabs
            .active
            .and_then(|index| tabs.tabs.get(index))
            .and_then(|item| self.centre_views.get(&crate::centre_views::view_key(group_id, item)))
            .and_then(|view| view.editor.clone());
        let previewing = vim_editor.as_ref().is_some_and(|editor| editor.read(cx).previewing());
        let front_session = match tabs.active_item() {
            Some(TabItem::Session { id }) if !welcome_active => Some(id.clone()),
            _ => None,
        };
        // The header moves the window on a press and drag; its buttons keep their press so a
        // slight move between down and up does not swallow the click (New, More).
        // Fullscreen lives in the More actions menu rather than the strip.
        let more_session = front_session.clone();
        let front_session = front_session.filter(|id| {
            self.centre_views.get(&crate::centre_views::tab_key(&TabItem::Session { id: id.clone() }))
                .and_then(|view| view.session.as_ref())
                .is_some_and(|session| !session.read(cx).is_new_session())
        });
        // In the title bar the actions are title controls, the same size and look as the sidebar
        // toggle and search at the other end; in a pane's own header they are its small buttons.
        let action_size = if in_title { ButtonSize::Medium } else { ButtonSize::Small };
        let action_variant = if in_title { ui::ButtonVariant::Chrome } else { ui::ButtonVariant::Ghost };
        let actions = crate::over_drag_region(pane_actions().id(gpui::ElementId::Name(format!("centre-actions-{group_id}").into())))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .when_some(vim_editor, |this, editor| this.child(editor::VimModeIndicator::new(editor)))
            .when_some(front_session, |this, id| {
                let side_shown = agent_ui::session_side_panel_shown(cx);
                // The key is on the button as well as in the palette: it is the one way to the
                // rail that is in front of the user.
                let side_shortcut = cx.try_global::<keymap::ActiveKeymap>().and_then(|active| {
                    keymap::shortcuts_by_command(&active.bindings).get("ai.toggleSessionDetails").map(|key| SharedString::from(keymap::display_key(key)))
                });
                this.child(
                    Button::icon(gpui::ElementId::Name(format!("session-side-{}", id.0).into()), IconName::SidebarRight)
                        .size(action_size)
                        .variant(action_variant)
                        .filled_when_active()
                        .tooltip(if side_shown { "Hide session details" } else { "Show session details" })
                        .when_some(side_shortcut, |button, shortcut| button.shortcut(shortcut))
                        .active(side_shown)
                        .on_click(|_, _, cx| agent_ui::toggle_session_side_panel(cx)),
                )
            })
            .when(split, |this| {
                this.child(
                    Button::icon(gpui::ElementId::Name(format!("close-split-{group_id}").into()), IconName::Sidebar)
                        .size(action_size)
                        .variant(action_variant)
                        .tooltip("Close split")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.update_state(cx, |state| {
                                state.focus_group(group_id);
                                state.close_active_group();
                            })
                        })),
                )
            })
            .when(trailing, |this| {
                this.child(
                    Button::icon("centre-new-session", IconName::Plus)
                        .size(action_size)
                        .variant(action_variant)
                        .tooltip("New Session")
                        .shortcut(platform.shortcut("⌘N", "Ctrl+N"))
                        .on_click(|_, window, cx| window.dispatch_action(Box::new(NewSession), cx)),
                )
            })
            // The More actions menu carries Fullscreen, so it stands wherever that group can be
            // made fullscreen -- the trailing group -- as well as over any session.
            .when(trailing || more_session.is_some(), |this| {
                this.child(
                    Button::icon(gpui::ElementId::Name(format!("centre-more-{group_id}").into()), IconName::Dots)
                        .size(action_size)
                        .variant(action_variant)
                        .tooltip("More actions")
                        .active(self.open_menu.as_ref().is_some_and(|menu| menu.key.as_ref() == SESSION_MORE_MENU))
                        .on_click(cx.listener(move |this, event: &gpui::ClickEvent, window, cx| {
                            this.show_group_more_actions(group_id, more_session.clone(), event.position(), window, cx)
                        })),
                )
            });

        let strip = {
                // The strip's edges fade while more tabs are hidden beyond them (`TabStrip`'s
                // `scroll-fade-x scroll-fade-6`).
                ui::faded_scroll_x(
                        // The strip itself lies above the drag region on Windows, so the wheel
                        // still scrolls it while a tab takes its own press.
                        crate::over_drag_region(div()
                            .id(gpui::ElementId::Name(format!("centre-tabs-{group_id}").into()))
                            .flex()
                            .flex_1()
                            .min_w_0()
                            // Title-bar tabs stand on the line at the row's foot and touch. The bottom
                            // padding lets the foot curve flare past the clip without moving the tab.
                            .when(in_title, |this| this.h_full().self_start().items_end().px(metrics::chrome_tab_radius()).pb(gpui::px(1.)))
                            .when(!in_title, |this| this.items_center().gap(metrics::chrome_gap()))
                            .overflow_x_scroll()
                            .when(!settings::get(cx).horizontal_tab_scroll, |this| this.restrict_scroll_to_axis())
                            .track_scroll(&scroll)
                            .children(tab_elements)),
                        &scroll,
                        ui::plane_color(strip_plane, cx),
                    )
                    .flex_1()
                    .h_full()
                    .when(!in_title, |this| this.items_center())
                    .child(ui::drag_scroll(&scroll, true))
        };
        let header = if in_title {
            *self.title_strip.borrow_mut() = Some((strip.into_any_element(), actions.into_any_element()));
            None
        } else {
            let header = pane_header(cx)
                .id(gpui::ElementId::Name(format!("centre-header-{group_id}").into()))
                .child(div().w(leading_space).h_full().flex_none())
                .child(strip)
                .child(actions)
                .child(div().w(trailing_space).flex_none());
            Some(self.drag_region(header, cx))
        };

        let session_body = !welcome_active && (matches!(tabs.active_item(), Some(TabItem::Session { .. })) || (tabs.active_item().is_none() && draft.is_some()));
        let session_target = match tabs.active_item() {
            Some(TabItem::Session { id }) => Some(id.clone()),
            None => draft.cloned(),
            _ => None,
        };
        let body = match tabs.active_item().cloned() {
            _ if welcome_active => div().flex().flex_1().min_h_0().children(welcome).into_any_element(),
            Some(item) => self.render_tab_content(group_id, &item),
            None => match draft {
                Some(id) => self.render_tab_content(group_id, &TabItem::Session { id: id.clone() }),
                None if split => div().flex_1().into_any_element(),
                None => self.render_no_tabs(cx),
            },
        };
        let body = match self.docked_outline(group_id, layout, cx) {
            Some(outline) => div()
                .flex()
                .flex_1()
                .min_h_0()
                .child(div().flex().flex_col().flex_1().min_w_0().child(body))
                .child(div().flex().flex_col().flex_none().w(px(256.)).min_w_0().border_l_1().border_color(cx.theme().colors.divider).child(outline))
                .into_any_element(),
            None => body,
        };
        let active_key = tabs.active_item().map(|item| crate::centre_views::view_key(group_id, item));
        let crumbs = active_key.as_ref().and_then(|key| self.breadcrumbs.get(key)).cloned();
        let status = active_key.as_ref().and_then(|key| {
            let editor = self.centre_views.get(key)?.editor.clone()?;
            let existing = self.editor_status.borrow().get(key).cloned();
            Some(existing.unwrap_or_else(|| {
                let status = cx.new(|cx| editor::EditorStatusActions::new(&editor, window, cx));
                self.editor_status.borrow_mut().insert(key.clone(), status.clone());
                status
            }))
        });
        let body = match (crumbs, status) {
            (crumbs, Some(status)) => div()
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .min_w_0()
                        .pr(metrics::space())
                        .child(
                            div()
                                .flex()
                                .flex_1()
                                .min_w_0()
                                .items_center()
                                .children(crumbs.map(|crumbs| div().min_w_0().child(crumbs)))
                                .children(crate::extension_contributions::toolbar_buttons(extensions_ui::ui_extensions::ToolbarPosition::Left, cx)),
                        )
                        .child(self.completion_status.clone())
                        .children(crate::extension_contributions::toolbar_buttons(extensions_ui::ui_extensions::ToolbarPosition::Right, cx))
                        .child(status),
                )
                .child(div().flex().flex_col().flex_1().min_h_0().child(body))
                .into_any_element(),
            (_, None) => body,
        };

        let drop_bounds = ui::DropBounds::default();
        let release_zone = {
            let bounds = drop_bounds.clone();
            move |window: &Window| bounds.hit(window).map_or(DropZone::Center, |(point, area)| {
                DropZone::at((point.x - area.left()) / area.size.width, (point.y - area.top()) / area.size.height)
            })
        };
        let tab_zone_bounds = drop_bounds.clone();
        let tab_zone = release_zone.clone();
        let resource_zone = release_zone.clone();
        let file_zone = release_zone.clone();
        let selection_zone = release_zone.clone();
        let external_zone = release_zone.clone();
        let session_zone = release_zone.clone();
        let split_files = tab_count > 0 && !session_body && !previewing
            && !matches!(tabs.active_item(), Some(TabItem::Resource { kind, .. }) if kind == "terminal");
        let drop_fill = cx.theme().colors.primary_soft;
        let zone = self.tab_drop_zone.filter(|(group, _)| *group == group_id && cx.has_active_drag()).map(|(_, zone)| zone);
        let overlay = zone.map(|zone| {
            let fill = div().absolute().rounded(metrics::radius_lg()).bg(drop_fill);
            let fill = match zone {
                DropZone::Left => fill.top(px(4.)).bottom(px(4.)).left(px(4.)).right(relative(0.5)),
                DropZone::Right => fill.top(px(4.)).bottom(px(4.)).right(px(4.)).left(relative(0.5)),
                DropZone::Top => fill.left(px(4.)).right(px(4.)).top(px(4.)).bottom(relative(0.5)),
                DropZone::Bottom => fill.left(px(4.)).right(px(4.)).bottom(px(4.)).top(relative(0.5)),
                DropZone::Center => fill.inset(px(4.)),
            };
            div().absolute().inset_0().child(fill)
        });
        framed_pane()
            .flex_1()
            .size_full()
            .when(split && group_id != layout.panes.active, |this| this.opacity(0.98))
            .on_drop(cx.listener(move |this, dragged: &DraggedTab, window, cx| {
                let Some((from, index)) = dragged.source(&this.state, cx) else { return };
                this.tab_drop_zone = None;
                if session_body && dragged.attachable() && tab_zone_bounds.hit(window).is_some()
                    && let Some(id) = &session_target
                    && let Some(view) = this.centre_views.get(&format!("session:{}", id.0)).and_then(|v| v.session.clone())
                {
                    view.update(cx, |view, cx| view.attach_tab_drop(dragged, cx));
                    return;
                }
                let zone = tab_zone(window);
                match zone.split() {
                    Some((axis, before)) => this.update_state(cx, |state| state.split_with_tab(from, index, group_id, axis, before)),
                    None => this.update_state(cx, |state| state.move_tab(from, index, group_id)),
                }
            }))
            .on_drop(cx.listener(move |this, dragged: &ui::DraggedResource, window, cx| {
                this.tab_drop_zone = None;
                let zone = if session_body { DropZone::Center } else { resource_zone(window) };
                if dragged.kind == ui::WORKTREE_KIND {
                    this.open_project_path(std::path::PathBuf::from(&dragged.id), cx);
                    return;
                }
                this.update_state(cx, |state| {
                    state.focus_group(group_id);
                    state.open_resource(&dragged.kind, &dragged.id, &dragged.title);
                    if let Some((axis, before)) = zone.split()
                        && let Some(index) = state.focused_tabs().and_then(|tabs| tabs.active)
                    {
                        state.split_with_tab(group_id, index, group_id, axis, before);
                    }
                });
            }))
            .on_drop(cx.listener(move |this, dragged: &terminal_view::DraggedTerminalTab, window, cx| {
                this.tab_drop_zone = None;
                let zone = release_zone(window);
                let Some(moved) = dragged.take(window, cx) else { return };
                this.update_state(cx, |state| state.focus_group(group_id));
                this.open_terminal_tab(crate::centre_views::PendingTerminal::Moved(moved), &dragged.title, cx);
                if let Some((axis, before)) = zone.split() {
                    this.update_state(cx, |state| {
                        if let Some(index) = state.focused_tabs().and_then(|tabs| tabs.active) {
                            state.split_with_tab(group_id, index, group_id, axis, before);
                        }
                    });
                }
            }))
            .on_drop(cx.listener(move |this, drag: &ui::DraggedSelection, window, cx| {
                this.tab_drop_zone = None;
                let zone = if split_files { selection_zone(window) } else { DropZone::Center };
                let path = drag.path.to_string_lossy().into_owned();
                this.pending_lines.insert(path.clone(), drag.location);
                this.update_state(cx, |state| state.open_dropped_files(group_id, zone, &[path]));
            }))
            .on_drop(cx.listener(move |this, drag: &DraggedSession, window, cx| {
                this.tab_drop_zone = None;
                this.update_state(cx, |state| state.drop_session(&drag.id, group_id, session_zone(window)));
                this.pending_session_focus = Some(drag.id.clone());
            }))
            .on_drop(cx.listener(move |this, paths: &gpui::ExternalPaths, window, cx| {
                this.tab_drop_zone = None;
                let zone = if split_files { external_zone(window) } else { DropZone::Center };
                this.open_dropped_paths(paths.paths(), Some((group_id, zone)), cx);
            }))
            .on_drop(cx.listener(move |this, dragged: &ui::DraggedEntry, window, cx| {
                this.tab_drop_zone = None;
                let zone = if split_files { file_zone(window) } else { DropZone::Center };
                let paths: Vec<String> = dragged.sources().filter(|(_, dir)| !dir).map(|(path, _)| path.to_string_lossy().into_owned()).collect();
                if paths.is_empty() {
                    return;
                }
                if let Some(location) = dragged.location {
                    this.pending_lines.insert(paths[0].clone(), location);
                }
                this.update_state(cx, |state| state.open_dropped_files(group_id, zone, &paths));
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, _, cx| {
                    if this.state.focused_panes().is_none_or(|panes| panes.group(group_id).is_none() || panes.active != group_id) {
                        this.update_state(cx, |state| state.focus_group(group_id));
                    }
                }),
            )
            .children(header)
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .on_drag_move(cx.listener(move |this, event: &DragMoveEvent<ui::DraggedSelection>, _, cx| {
                        if split_files { this.track_drop_zone(group_id, event.bounds, event.event.position, cx); }
                    }))
                    .on_drag_move::<ui::DraggedEntry>(cx.listener(move |this, event: &DragMoveEvent<ui::DraggedEntry>, _, cx| {
                        if split_files && event.drag(cx).sources().any(|(_, dir)| !dir) {
                            this.track_drop_zone(group_id, event.bounds, event.event.position, cx);
                        }
                    }))
                    .on_drag_move(cx.listener(move |this, event: &DragMoveEvent<gpui::ExternalPaths>, _, cx| {
                        if split_files { this.track_drop_zone(group_id, event.bounds, event.event.position, cx); }
                    }))
                    .on_drag_move(cx.listener(move |this, event: &DragMoveEvent<DraggedSession>, _, cx| {
                        this.track_drop_zone(group_id, event.bounds, event.event.position, cx);
                    }))
                    .on_drag_move::<DraggedTab>(cx.listener(move |this, event: &DragMoveEvent<DraggedTab>, _, cx| {
                        let drag = event.drag(cx);
                        if drag.owner != owner || (session_body && drag.attachable()) || (drag.group == group_id && tab_count < 2) {
                            return;
                        }
                        this.track_drop_zone(group_id, event.bounds, event.event.position, cx);
                    }))
                    .on_drag_move::<ui::DraggedResource>(cx.listener(move |this, event: &DragMoveEvent<ui::DraggedResource>, _, cx| {
                        if event.drag(cx).kind == ui::WORKTREE_KIND || session_body {
                            return;
                        }
                        this.track_drop_zone(group_id, event.bounds, event.event.position, cx);
                    }))
                    .on_drag_move::<terminal_view::DraggedTerminalTab>(cx.listener(move |this, event: &DragMoveEvent<terminal_view::DraggedTerminalTab>, _, cx| {
                        this.track_drop_zone(group_id, event.bounds, event.event.position, cx);
                    }))
                    .child(body)
                    .child(drop_bounds.measure())
                    .children(overlay),
            )
            .into_any_element()
    }

    /// Shows the context menu of the front group's tab `index` at `position` (snapshots).
    pub fn show_tab_menu(&mut self, index: usize, position: gpui::Point<gpui::Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(item) = self.state.focused_tabs().and_then(|tabs| tabs.tabs.get(index)).cloned() else { return };
        let entries = self.tab_menu_entries(index, &item, cx);
        self.show_menu("tab-context", entries, position, gpui::Anchor::TopLeft, window, cx);
    }

    fn hover_tab(&mut self, group: u64, index: usize, inside: bool, cx: &mut Context<Self>) {
        let current = self.tab_hover.as_ref().is_some_and(|(g, i, _)| (*g, *i) == (group, index));
        if !inside {
            if current { self.tab_hover = None; }
            return;
        }
        if current { return; }
        let Some(tabs) = self.state.bottom.group(group).or_else(|| self.state.centre_panes()?.group(group)).map(|g| &g.tabs) else { return };
        let Some(item) = tabs.tabs.get(index).cloned() else { return };
        if tabs.active == Some(index) { self.tab_hover = None; return; }
        let task = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(std::time::Duration::from_millis(550)).await;
            this.update(cx, |this, cx| {
                if !cx.has_active_drag() { return; }
                let target = this.state.bottom.group(group).or_else(|| this.state.centre_panes()?.group(group));
                if target.and_then(|g| g.tabs.tabs.get(index)) != Some(&item) { return; }
                this.update_state(cx, |state| {
                    state.focus_group(group);
                    state.activate_tab(index);
                });
            }).ok();
        });
        self.tab_hover = Some((group, index, task));
    }

    /// The edge of `group_id` a dragged tab or sidebar resource would split, as the pointer moves.
    fn track_drop_zone(&mut self, group_id: u64, bounds: gpui::Bounds<gpui::Pixels>, position: gpui::Point<gpui::Pixels>, cx: &mut Context<Self>) {
        let zone = bounds.contains(&position).then(|| {
            let x = (position.x - bounds.origin.x) / bounds.size.width;
            let y = (position.y - bounds.origin.y) / bounds.size.height;
            (group_id, DropZone::at(x, y))
        });
        let current = self.tab_drop_zone.filter(|(group, _)| *group == group_id);
        if zone != current && (zone.is_some() || current.is_some()) {
            self.tab_drop_zone = zone;
            cx.notify();
        }
    }

    /// `TabContextMenu`: pin and layout items, then the file's (or page's) items, then closing.
    fn tab_menu_entries(&self, index: usize, item: &TabItem, cx: &mut Context<Self>) -> Vec<ui::MenuEntry> {
        let weak = cx.weak_entity();
        let change = |label: &'static str, change: fn(&mut workspace::WorkspaceState, usize)| {
            let weak = weak.clone();
            ui::MenuItem::new(label).on_select(move |_, cx| {
                weak.update(cx, |this, cx| this.update_state(cx, |state| change(state, index))).ok();
            })
        };
        // Closing rows ask about unsaved files first.
        let close = |label: &'static str, change: fn(&mut workspace::WorkspaceState, usize)| {
            let weak = weak.clone();
            ui::MenuItem::new(label).on_select(move |window, cx| {
                weak.update(cx, |this, cx| this.close_tabs_guarded(move |state| change(state, index), window, cx)).ok();
            })
        };
        let pinned = self.state.focused_tabs().is_some_and(|tabs| tabs.is_pinned(index));
        let mut entries: Vec<ui::MenuEntry> = vec![
            change(if pinned { "Unpin Tab" } else { "Pin Tab" }, |state, index| state.toggle_tab_pinned(index))
                .icon(if pinned { IconName::PinSlash } else { IconName::Pin })
                .into(),
            change("Split Right", |state, index| {
                state.activate_tab(index);
                state.split_pane(SplitAxis::Horizontal);
            })
            .icon(IconName::Columns)
            .into(),
            change("Split Down", |state, index| {
                state.activate_tab(index);
                state.split_pane(SplitAxis::Vertical);
            })
            .icon(IconName::Rows)
            .into(),
        ];
        let group = self.state.focused_panes().map(|panes| panes.active);
        let locked = self.state.focused_panes().and_then(|panes| group.and_then(|group| panes.group(group))).is_some_and(|group| group.locked);
        entries.push(
            ui::MenuItem::new(if locked { "Unlock Editor Group" } else { "Lock Editor Group" })
                .icon(if locked { IconName::LockOpen } else { IconName::Lock })
                .on_select(|window, cx| window.dispatch_action(Box::new(crate::more_commands::ToggleEditorGroupLock), cx))
                .into(),
        );
        let view = group.and_then(|group| self.centre_views.get(&crate::centre_views::view_key(group, item)));
        let mut file_entries: Vec<ui::MenuEntry> = Vec::new();
        match item {
            TabItem::Resource { kind, id, .. } if kind == browser_view::BROWSER_KIND => {
                let page = view.and_then(|view| view.view.clone().downcast::<browser_view::BrowserPage>().ok());
                let address = page
                    .as_ref()
                    .map(|page| page.read(cx).url().to_string())
                    .or_else(|| browser_view::pages::with_store(|store| store.get(id).map(|page| page.url.clone())))
                    .unwrap_or_default();
                file_entries.push(
                    ui::MenuItem::new("Copy Address")
                        .icon(IconName::Copy)
                        .on_select(move |_, cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string(address.clone())))
                        .into(),
                );
                if let Some(page) = page {
                    file_entries.push(
                        ui::MenuItem::new("Reload")
                            .icon(IconName::ArrowCounterClockwise)
                            .on_select(move |_, cx| page.update(cx, |page, cx| page.reload(cx)))
                            .into(),
                    );
                }
            }
            TabItem::File { path } => {
                let copy = path.clone();
                let reveal = path.clone();
                let relative = match self.state.active_project() {
                    Some(project) => std::path::Path::new(path)
                        .strip_prefix(&project.path)
                        .map_or_else(|_| path.clone(), |relative| relative.to_string_lossy().into_owned()),
                    None => path.clone(),
                };
                file_entries.push(
                    ui::MenuItem::new("Copy Path")
                        .icon(IconName::Copy)
                        .on_select(move |_, cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string(copy.clone())))
                        .into(),
                );
                file_entries.push(
                    ui::MenuItem::new("Copy Relative Path")
                        .icon(IconName::Copy)
                        .on_select(move |_, cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string(relative.clone())))
                        .into(),
                );
                file_entries.push(
                    ui::MenuItem::new("Reveal in Finder")
                        .icon(IconName::FolderOpen)
                        .on_select(move |_, cx| {
                            if let Err(error) = file_tree::reveal(std::path::Path::new(&reveal), cx) {
                                notifications::info(cx, error);
                            }
                        })
                        .into(),
                );
                if !path.contains("://") {
                    if cfg!(target_os = "macos") {
                        let file = std::path::PathBuf::from(path);
                        file_entries.push(
                            ui::MenuItem::new("Share…")
                                .icon(IconName::SquareArrowUp)
                                .on_select(move |window, cx| {
                                    if let Err(error) = file_tree::share(window, &file) {
                                        notifications::error(cx, format!("Unable to share file: {error:#}"), None);
                                    }
                                })
                                .into(),
                        );
                    }
                    let folder = std::path::Path::new(path).parent().map(std::path::Path::to_path_buf);
                    let weak = weak.clone();
                    file_entries.push(
                        ui::MenuItem::new("Open in Terminal")
                            .icon(IconName::TerminalWindow)
                            .on_select(move |_, cx| {
                                let title = folder.as_deref().and_then(std::path::Path::file_name).map_or_else(|| "terminal".to_string(), |name| name.to_string_lossy().into_owned());
                                weak.update(cx, |this, cx| this.open_terminal_tab(crate::centre_views::PendingTerminal::In(folder.clone()), &title, cx)).ok();
                            })
                            .into(),
                    );
                }
                if let Some(editor) = view.and_then(|view| view.editor.clone()) {
                    file_entries.push(
                        ui::MenuItem::new("Reload")
                            .icon(IconName::ArrowCounterClockwise)
                            .on_select(move |_, cx| editor.update(cx, |editor, cx| editor.revert(cx)))
                            .into(),
                    );
                }
            }
            TabItem::Session { .. } => {
                let activate = move |weak: gpui::WeakEntity<Self>, window: &mut Window, cx: &mut App, action: Box<dyn gpui::Action>| {
                    weak.update(cx, |this, cx| this.update_state(cx, |state| state.activate_tab(index))).ok();
                    window.dispatch_action(action, cx);
                };
                let markdown = weak.clone();
                file_entries.push(
                    ui::MenuItem::new("Open Conversation as Markdown")
                        .icon(IconName::File)
                        .on_select(move |window, cx| activate(markdown.clone(), window, cx, Box::new(agent_ui::session_commands::OpenChatTranscript)))
                        .into(),
                );
                let share = weak.clone();
                file_entries.push(
                    ui::MenuItem::new("Share Agent to Web")
                        .icon(IconName::Upload)
                        .on_select(move |window, cx| activate(share.clone(), window, cx, Box::new(collaboration::ShareSession)))
                        .into(),
                );
            }
            _ => {}
        }
        if !file_entries.is_empty() {
            entries.push(ui::MenuEntry::Separator);
            entries.extend(file_entries);
        }
        entries.extend([
            ui::MenuEntry::Separator,
            close("Close", |state, index| state.close_tab(index)).into(),
            close("Close Others", |state, index| state.close_other_tabs(index)).into(),
            close("Close to Right", |state, index| state.close_tabs_to_the_right(index)).into(),
            close("Close All", |state, _| state.close_all_tabs()).into(),
        ]);
        entries
    }

    /// `registerTabDecoration("agent", …)`: a chat tab shows its agent's mark, and a dot while
    /// the chat waits on the user.
    fn tab_decoration(&self, item: &TabItem) -> (Option<String>, bool) {
        let TabItem::Session { id } = item else { return (None, false) };
        let Some(session) = self.state.session(id) else { return (None, false) };
        let agent = agent_ui::model_vendor::agent_mark_source(&session.agent).map(|_| session.agent.clone());
        (agent, session.status == workspace::SessionStatus::NeedsInput)
    }

    /// A browser tab's page icon (`BrowserTabIcon`): the globe while it loads or when it fails.
    fn tab_favicon(&self, group_id: u64, item: &TabItem, cx: &App) -> Option<SharedString> {
        let TabItem::Resource { kind, .. } = item else { return None };
        if kind != browser_view::BROWSER_KIND {
            return None;
        }
        let view = self.centre_views.get(&crate::centre_views::view_key(group_id, item))?;
        let page = view.view.clone().downcast::<browser_view::BrowserPage>().ok()?;
        page.read(cx).state().favicon.clone().filter(|url| url.starts_with("https://") || url.starts_with("http://")).map(SharedString::from)
    }

    /// The mark of the downloaded model a session tab's built-in agent runs, if it runs one.
    fn session_model_mark(&self, item: &TabItem, cx: &App) -> Option<(SharedString, bool)> {
        let TabItem::Session { .. } = item else { return None };
        let session = self.centre_views.get(&crate::centre_views::tab_key(item))?.session.as_ref()?;
        session.read(cx).local_model_choice().map(|(_, icon)| (SharedString::from(icon), true))
    }

    /// The mark an Integrations tab wears: the extension whose page it has open, if any.
    fn tab_mark(&self, group_id: u64, item: &TabItem, cx: &App) -> Option<(SharedString, bool)> {
        let TabItem::Resource { kind, .. } = item else { return None };
        if kind != "extensions" {
            return None;
        }
        let view = self.centre_views.get(&crate::centre_views::view_key(group_id, item))?;
        let extensions = view.view.clone().downcast::<extensions_ui::ExtensionsView>().ok()?;
        extensions.read(cx).open_mark(cx)
    }

    pub(crate) fn tab_label(&self, item: &TabItem) -> (String, IconName) {
        match item {
            TabItem::Session { id } => (
                self.state.session(id).map_or("Session".to_string(), |session| session.title.clone()),
                IconName::Sparkle,
            ),
            TabItem::File { path } => (project_name(path), IconName::File),
            // A tab kind this build dropped is gone before the layout is drawn.
            TabItem::Gone => ("Closed".to_string(), IconName::File),
            TabItem::Resource { kind, title, .. } => (
                // The catalog's buffer is "Integrations" (`SINGLETON_TOOL_BUFFER_METADATA`), whatever
                // older callers titled it.
                if kind == "extensions" && title == "Extensions" { "Integrations".to_string() } else { title.clone() },
                match kind.as_str() {
                    "search" => IconName::Search,
                    "resources" => IconName::Activity,
                    "docker" => IconName::Package,
                    "extensions" => IconName::Extensions,
                    "debugger" => IconName::Bug,
                    "terminal" => IconName::TerminalWindow,
                    "problems" => IconName::WarningCircle,
                    "git-diff" => IconName::GitDiff,
                    "git-commit" => IconName::GitCommit,
                    "git-blame" => IconName::History,
                    "references" => IconName::Link,
                    "outline" => IconName::ListChecks,
                    "team" | "team-session" => IconName::Users,
                    "github-issue" => IconName::CircleDot,
                    "github-run" => IconName::PlayCircle,
                    "agent-review" => IconName::GitDiff,
                    "skills" => IconName::BookOpen,
                    "memory" => IconName::Brain,
                    crate::session_history::RESOURCE_KIND => IconName::History,
                    "acp-inspector" => IconName::ArrowsLeftRight,
                    "browser" => IconName::Globe,
                    "preview" => IconName::Eye,
                    _ => IconName::GitPullRequest,
                },
            ),
        }
    }

    /// `showOutline`: the outline docks beside the editor it follows, unless an Outline tab shows
    /// it already.
    fn docked_outline(&self, group_id: u64, layout: &PaneLayout, cx: &App) -> Option<AnyElement> {
        if !settings::get(cx).show_outline {
            return None;
        }
        let (outline, _) = self.outline.as_ref()?;
        let item = layout.panes.group(group_id)?.tabs.active_item()?;
        let editor = self.centre_views.get(&crate::centre_views::view_key(group_id, item))?.editor.as_ref()?;
        if outline.read(cx).editor().map(|followed| followed.entity_id()) != Some(editor.entity_id()) {
            return None;
        }
        let tab_open = layout
            .panes
            .groups
            .iter()
            .any(|group| matches!(group.tabs.active_item(), Some(TabItem::Resource { kind, .. }) if kind == "outline"));
        (!tab_open).then(|| outline.clone().into_any_element())
    }

    fn render_tab_content(&self, group: u64, item: &TabItem) -> AnyElement {
        if let Some(view) = self.centre_views.get(&crate::centre_views::view_key(group, item)) {
            return div().flex().flex_col().flex_1().min_h_0().min_w_0().overflow_hidden().child(view.view.clone()).into_any_element();
        }
        let content = match item {
            TabItem::Session { id } => {
                let title = self.state.session(id).map_or("Session".to_string(), |session| session.title.clone());
                let place = self
                    .state
                    .session(id)
                    .and_then(|session| session.project.as_ref())
                    .and_then(|project| self.state.project(project))
                    .map_or("a chat of no project".to_string(), |project| project.name.clone());
                EmptyState::new(title)
                    .icon(IconName::Sparkle)
                    .message(format!("Agent session in {place}. The transcript and composer arrive with the AI port."))
            }
            TabItem::File { path } => EmptyState::new(project_name(path))
                .icon(IconName::File)
                .message("The editor arrives with the editor port."),
            TabItem::Resource { title, .. } => EmptyState::new(title.clone()).icon(IconName::Square),
            TabItem::Gone => EmptyState::new("Closed").icon(IconName::Square),
        };
        div().flex().flex_1().items_center().justify_center().child(content).into_any_element()
    }

    fn no_tabs_state(&self, cx: &App) -> EmptyState {
        let platform = self.platform;
        let ai = ai_enabled(cx);
        let quick_open = Button::new("empty-quick-open", "Quick Open")
            .variant(if ai { ButtonVariant::Ghost } else { ButtonVariant::Accent })
            .leading_icon(IconName::Search)
            .on_click(|_, window, cx| window.dispatch_action(Box::new(QuickOpen), cx));
        let open_folder = Button::new("empty-open-folder", "Open Folder…")
            .variant(ButtonVariant::Ghost)
            .leading_icon(IconName::FolderOpen)
            .on_click(|_, window, cx| window.dispatch_action(Box::new(OpenProject), cx));
        let state = EmptyState::new("No open tabs");
        if !ai {
            return state.message("Open a file or folder to get started.").action(quick_open).action(open_folder);
        }
        state
            .message("Start a session, or open a file or folder.")
            .action(
                Button::new("empty-new-session", "New Session")
                    .variant(ButtonVariant::Accent)
                    .leading_icon(IconName::PencilLine)
                    .tooltip("New Session")
                    .shortcut(platform.shortcut("⌘N", "Ctrl+N"))
                    .on_click(|_, window, cx| window.dispatch_action(Box::new(NewSession), cx)),
            )
            .action(quick_open)
            .action(open_folder)
    }

    /// With every tab closed. A new session takes the place of the last tab to close while
    /// agents are on (`Workbench::update_state`), so what is left here is onboarding, or a
    /// starting point for a window with no agents.
    fn render_no_tabs(&self, cx: &mut Context<Self>) -> AnyElement {
        if let Some((view, _)) = &self.onboarding {
            return div().flex().flex_1().min_h_0().child(view.clone()).into_any_element();
        }
        div()
            .flex()
            .flex_1()
            .justify_center()
            .pt(metrics::space_lg())
            .child(self.no_tabs_state(cx))
            .into_any_element()
    }

    /// The terminal and output panel under the centre.
    fn render_bottom_pane(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // As the sidebar does: the pane keeps its height and the frame around it shrinks, so the
        // terminal inside is not relaid out line by line as the pane opens.
        let height = px(self.state.layout.bottom_pane_height);
        let shown = height * self.bottom_motion.value();
        let takes_tabs = self.state.layout.bottom_tab != workspace::BottomTab::Buffers;
        let drop_ring = cx.theme().colors.primary;
        let resizing = matches!(self.drag, Some(Drag::BottomPane { .. }));
        let line = if resizing { cx.theme().colors.primary } else { cx.theme().colors.border_strong };
        div()
            .relative()
            .flex()
            .flex_col()
            .flex_none()
            .h(shown)
            .overflow_hidden()
            // Inside the shell the bottom pane has no edge of its own; a hairline marks where the
            // centre ends, as the sidebar's divider does.
            .child(crate::resize_edge(
                false,
                cx.theme().colors.divider,
                div()
                    .id("bottom-resize")
                    .flex()
                    .items_center()
                    .cursor_row_resize()
                    .group("bottom-resize")
                    .child(
                        div()
                            .h(px(1.))
                            .w_full()
                            .when(resizing, |this| this.bg(line))
                            .group_hover("bottom-resize", move |style| style.bg(line)),
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, event: &gpui::MouseDownEvent, _, cx| {
                            this.drag = Some(Drag::BottomPane {
                                start_y: event.position.y,
                                start_height: this.state.layout.bottom_pane_height,
                            });
                            cx.stop_propagation();
                            cx.notify();
                        }),
                    ),
            ))
            .child(
                div()
                    .id("bottom-pane-content")
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .rounded(metrics::radius_lg())
                    // An editor tab dropped here moves into the bottom pane's own groups.
                    .when(takes_tabs, |this| {
                        this.drag_over::<DraggedTab>(move |style, _, _, _| style.border_2().border_color(drop_ring)).on_drop(cx.listener(
                            |this, dragged: &DraggedTab, window, cx| {
                                let Some((group, index)) = dragged.source(&this.state, cx) else { return };
                                this.move_tab_to_bottom(group, index, window, cx);
                            },
                        ))
                    })
                    .child(self.render_bottom_content(window, cx)),
            )
    }
}


/// The folders that tell same-named files apart (`calculateDisplayNames`), shown dimmed after
/// the file name: a name shared by several tabs gets as many parent folders as it takes, as
/// `src` for `src/main.rs`; `None` for a name no other tab shares.
pub(crate) fn tab_details(paths: &[Option<&str>]) -> Vec<Option<String>> {
    let split = |path: &str| -> (String, Vec<String>) {
        let normalized = path.replace('\\', "/");
        let mut parts: Vec<String> = normalized.split('/').filter(|part| !part.is_empty()).map(str::to_string).collect();
        let name = normalized.rsplit('/').next().unwrap_or_default().to_string();
        parts.pop();
        (name, parts)
    };
    let entries: Vec<Option<(String, Vec<String>)>> = paths.iter().map(|path| path.map(split)).collect();
    let mut names = vec![None; paths.len()];
    let mut groups: Vec<(String, Vec<usize>)> = Vec::new();
    for (index, entry) in entries.iter().enumerate() {
        let Some((name, _)) = entry else { continue };
        match groups.iter_mut().find(|(group, _)| group == name) {
            Some((_, members)) => members.push(index),
            None => groups.push((name.clone(), vec![index])),
        }
    }
    for (_, members) in groups {
        if members.len() == 1 {
            continue;
        }
        let segments = |index: usize| &entries[index].as_ref().expect("grouped entries are files").1;
        let longest = members.iter().map(|index| segments(*index).len()).max().unwrap_or(0);
        let detail = |index: usize, count: usize| {
            let parts = segments(index);
            let tail = &parts[parts.len().saturating_sub(count)..];
            (!tail.is_empty()).then(|| tail.join("/"))
        };
        let needed = (1..=longest).find(|count| {
            let mut seen = std::collections::HashSet::new();
            members.iter().all(|index| {
                let parts = segments(*index);
                seen.insert(parts[parts.len().saturating_sub(*count)..].join("/"))
            })
        });
        for index in &members {
            names[*index] = detail(*index, needed.unwrap_or(longest));
        }
    }
    names
}

#[cfg(test)]
mod tab_detail_tests {
    use super::tab_details;

    #[test]
    fn same_named_files_get_the_folders_that_tell_them_apart() {
        let details = tab_details(&[Some("/p/src/main.rs"), Some("/p/tests/main.rs"), Some("/p/lib.rs"), None, Some("/p/a/x/mod.rs"), Some("/p/b/x/mod.rs")]);
        assert_eq!(details, vec![Some("src".into()), Some("tests".into()), None, None, Some("a/x".into()), Some("b/x".into())]);
    }
}

fn ai_enabled(cx: &App) -> bool {
    cx.try_global::<settings::SettingsStore>().is_none_or(|_| settings::get(cx).core_features.ai_chat)
}

const SESSION_MORE_MENU: &str = "session-more-actions";

impl Workbench {
    /// The session's other actions (`SessionMoreActionsMenu`): its plan, then the conversation's
    /// own actions.
    /// Opens the More actions menu of the session in front of the focused group, hanging from
    /// `position` (the header's … button).
    pub fn show_front_session_more_actions(&mut self, position: gpui::Point<gpui::Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(group) = self.state.focused_panes().map(|panes| panes.active) else { return };
        let id = match self.state.focused_tabs().and_then(|tabs| tabs.active_item()).cloned() {
            Some(TabItem::Session { id }) => Some(id),
            _ => None,
        };
        self.show_group_more_actions(group, id, position, window, cx);
    }

    /// The header's More actions menu: the session's own actions when one is in front, and
    /// Fullscreen, which this menu holds in place of a button on the tab strip.
    fn show_group_more_actions(
        &mut self,
        group_id: u64,
        id: Option<workspace::SessionId>,
        position: gpui::Point<gpui::Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.open_menu.as_ref().is_some_and(|menu| menu.key.as_ref() == SESSION_MORE_MENU) {
            self.close_menu(window, cx);
            return;
        }
        let weak = cx.weak_entity();
        let mut entries: Vec<ui::MenuEntry> = Vec::new();
        if let Some(id) = id.as_ref() {
            let view = self.centre_views.get(&format!("session:{}", id.0)).and_then(|view| view.session.clone());
            let (has_plan, has_messages) = view.as_ref().map_or((false, false), |view| {
                let transcript = view.read(cx).transcript();
                (!transcript.plan.is_empty(), !transcript.entries.is_empty())
            });
            // The plan unfolds in the session's side column (`openSessionTool(chatId, "plan")`).
            if has_plan {
                let (weak, id) = (weak.clone(), id.clone());
                entries.push(
                    ui::MenuItem::new("Plan")
                        .icon(IconName::ListChecks)
                        .on_select(move |_, cx| {
                            weak.update(cx, |this, cx| this.open_session_plan(&id.0, cx)).ok();
                        })
                        .into(),
                );
                entries.push(ui::MenuEntry::Separator);
            }
            let run = |action: Box<dyn gpui::Action>| {
                let weak = weak.clone();
                let id = id.clone();
                move |window: &mut Window, cx: &mut App| {
                    // The action works on the session in front, so this one comes to the front first.
                    weak.update(cx, |this, cx| this.update_state(cx, |state| {
                        state.focus_group(group_id);
                        state.open_session(&id);
                    }))
                    .ok();
                    window.dispatch_action(action.boxed_clone(), cx);
                }
            };
            // Opening the conversation as a tab is this menu's own: it is about the thing in
            // front, not about the session as a row.
            entries.push(
                ui::MenuItem::new("Open as Markdown")
                    .icon(IconName::File)
                    .disabled(!has_messages)
                    .on_select(run(Box::new(agent_ui::session_commands::OpenChatTranscript)))
                    .into(),
            );
            // The rest is what the session's row in the sidebar offers, built once so the two
            // menus cannot drift: Fork, Rename, Copy as Markdown, Export, Share, Move to Project,
            // Archive, Delete.
            entries.extend(self.session_menu_entries(id, false, cx));
            entries.push(ui::MenuEntry::Separator);
        }
        let full_screen = self.fullscreen_group.is_some();
        entries.push(
            ui::MenuItem::new(if full_screen { "Exit Fullscreen" } else { "Fullscreen" })
                .icon(if full_screen { IconName::ArrowsIn } else { IconName::ArrowsOut })
                .on_select(move |_, cx| {
                    weak.update(cx, |this, cx| {
                        this.fullscreen_group = if this.fullscreen_group.is_some() { None } else { Some(group_id) };
                        this.centre_maximized = this.fullscreen_group.is_some();
                        cx.notify();
                    })
                    .ok();
                })
                .into(),
        );
        self.open_menu = Some(ui::OpenMenu::sized(SESSION_MORE_MENU, entries, ui::MenuSize::Default, position, gpui::Anchor::TopRight, window, cx, |this, _| this.open_menu = None));
        cx.notify();
    }
}
