use ui::TooltipExt as _;
use ui::scale::px;
use gpui::{
    Anchor, Context, IntoElement, ParentElement, ResizeEdge, SharedString, Styled, Window, WindowControlArea, canvas, div,
    point, prelude::*,
};
use theme::ActiveTheme;
use ui::{Button, ButtonSize, Icon, IconName, IconSize, metrics};

use crate::{Platform, ToggleSidebar, Workbench, bounds_right};

const PROJECT_SWITCHER_MENU: &str = "project-switcher";

impl Workbench {
    /// The leading end of the title row, next to the window controls: the sidebar toggle, search,
    /// then the project switcher. It floats over the top of the sidebar, in line with the pane
    /// headers; while the sidebar is hidden the centre's header makes room for it.
    pub(crate) fn render_title_leading(
        &self,
        sidebar_shown: bool,
        traffic_lights: bool,
        show_new_tab: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let narrow = Self::is_narrow(window);
        let sidebar_visible = if narrow { self.sidebar_overlay_open } else { sidebar_shown };
        let inset = if traffic_lights {
            metrics::traffic_lights_inset()
        } else {
            // Lines the first button up with the activity rail below it.
            metrics::workbench_gap()
        };
        let active = self.state.active_project().cloned();
        let leading_end = self.title_leading_end.clone();
        let platform = self.platform;
        let switcher_open = self.menu_is_open(PROJECT_SWITCHER_MENU);
        let muted = cx.theme().colors.muted_foreground;
        let right = settings::sidebar_on_right(cx);
        // Over the sidebar, the row ends where the sidebar does; a long project name truncates.
        // A sidebar on the right is not under the row, which then sits over the centre.
        let max_width = if sidebar_shown && !narrow && !right {
            metrics::workbench_gap() + metrics::rail_control() + px(self.state.layout.sidebar_width)
        } else {
            window.viewport_size().width * 0.5
        };

        let switcher = Button::new(
            "project-switcher",
            active.as_ref().map_or("Open project".to_string(), |project| project.name.clone()),
        )
        .variant(ui::ButtonVariant::Chrome)
        .size(ButtonSize::Medium)
        .shrinkable()
        .active(switcher_open)
        .leading(match &active {
            Some(project) => crate::project_icon::project_glyph(Some(&project.path), project.custom_icon.as_deref(), IconSize::Small.pixels(), muted),
            None => Icon::new(IconName::FolderOpen).color(muted).into_any_element(),
        })
        .tooltip("Switch Project")
        .on_click(cx.listener(|this, event: &gpui::ClickEvent, window, cx| {
            let mut entries: Vec<ui::MenuEntry> = this
                .state
                .projects
                .iter()
                .map(|project| {
                    let id = project.id.clone();
                    let weak = cx.weak_entity();
                    ui::MenuItem::new(project.name.clone())
                        .checked(this.state.active_project.as_ref() == Some(&project.id))
                        .on_select(move |_, cx| {
                            weak.update(cx, |this, cx| this.activate_project(id.clone(), cx)).ok();
                        })
                        .into()
                })
                .collect();
            // What the project in front offers — its dashboard, its folder, its icon — belongs
            // here, where projects are switched, not under a list of sessions.
            if let Some(id) = this.state.active_project.clone() {
                entries.push(ui::MenuEntry::Separator);
                entries.extend(this.project_menu_entries(&id, cx));
            }
            if !entries.is_empty() {
                entries.push(ui::MenuEntry::Separator);
            }
            entries.extend(this.add_project_entries(cx));
            let position = event.position();
            let position = point(position.x - px(12.), metrics::workbench_gap() + metrics::pane_header() - px(4.));
            this.show_menu(PROJECT_SWITCHER_MENU, entries, position, Anchor::TopLeft, window, cx);
        }));

        // The strip moves the window on a press and a drag; its controls keep their press, as the
        // pane header's tabs and buttons do, and on Windows they lie above the drag region.
        let keep_press = || crate::over_drag_region(div().on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation()));

        let row = div()
            .id("title-leading")
            // The band a title-bar tab fills, so its controls centre with the tabs and the
            // window buttons.
            .h(metrics::chrome_tab())
            .pl(inset)
            .pr(metrics::space_sm())
            .max_w(max_width)
            .flex()
            .items_center()
            .gap(if platform == Platform::Mac { metrics::chrome_gap_tight() } else { metrics::chrome_gap() })
            .children(self.render_window_menu_button(cx).map(|button| keep_press().child(button)))
            .child(keep_press().child(
                Button::icon("toggle-sidebar", if right { IconName::SidebarTrailing } else { IconName::Sidebar })
                    .size(ButtonSize::Medium)
                    .variant(ui::ButtonVariant::Chrome)
                    .filled_when_active()
                    .active(sidebar_visible)
                    .tooltip(if sidebar_visible { "Hide Sidebar" } else { "Show Sidebar" })
                    .shortcut(platform.shortcut("⌘B", "Ctrl+B"))
                    .on_click(|_, window, cx| window.dispatch_action(Box::new(ToggleSidebar), cx)),
            ))
            .child(keep_press().child({
                let search_active = self.search_tab_active();
                Button::icon("global-search", if search_active { IconName::X } else { IconName::Search })
                    .size(ButtonSize::Medium)
                    .variant(ui::ButtonVariant::Chrome)
                    .active(search_active)
                    .filled_when_active()
                    .tooltip(if search_active { "Close Search" } else { "Search" })
                    .shortcut(platform.shortcut("⇧⌘F", "Ctrl+Shift+F"))
                    .on_click(cx.listener(|this, _, window, cx| {
                        if this.search_tab_active() {
                            let Some(index) = this.state.focused_tabs().and_then(|tabs| tabs.active) else { return };
                            this.close_tabs_guarded(move |state| state.close_tab(index), window, cx);
                        } else {
                            this.modal = None;
                            this.open_menu = None;
                            this.update_state(cx, |state| state.open_resource("search", "project", "Search"));
                        }
                    }))
            }))
            .child(keep_press().flex().min_w_0().flex_shrink(1.).overflow_hidden().child(switcher))
            .when(show_new_tab, |row| {
                row.child(keep_press().flex_none().child(
                    Button::icon("title-new-folder-tab", IconName::Plus)
                        .size(ButtonSize::Medium)
                        .variant(ui::ButtonVariant::Chrome)
                        .tooltip(if platform == Platform::Mac { "Open Folder in New Tab" } else { "Open Folder" })
                        .on_click(cx.listener(|this, _, _, cx| this.prompt_open_project_in_new_tab(cx))),
                ))
            })
            .child(
                canvas(
                    move |bounds, _, _| leading_end.set(bounds_right(bounds)),
                    |_, _, _, _| {},
                )
                .size_0(),
            );
        row
    }

    pub(crate) fn render_title_sign_in(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        use account::state::{Session, SignInFlow};

        let store = account::AccountStore::global(cx)?;
        let state = store.read(cx).state();
        if self.sign_in_dismissed || !matches!(state.session, Session::SignedOut) {
            return None;
        }
        let label = match state.sign_in {
            SignInFlow::Idle => "Sign in to Athas",
            SignInFlow::Starting => "Signing in…",
            SignInFlow::Waiting { .. } => "Continue in browser",
        };
        let group = "title-sign-in-chip";
        let leading = div()
            .relative()
            .flex_none()
            .size(IconSize::XSmall.pixels())
            .child(
                div()
                    .group_hover(group, |style| style.invisible())
                    .child(Icon::new(IconName::SignIn).size(IconSize::XSmall).color(cx.theme().colors.muted_foreground)),
            )
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .invisible()
                    .group_hover(group, |style| style.visible())
                    .child(
                        Button::icon("dismiss-title-sign-in", IconName::X)
                            .size(ButtonSize::XSmall)
                            .tone(ui::ButtonTone::Neutral)
                            .tooltip("Dismiss sign-in prompt")
                            .on_click(cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                this.sign_in_dismissed = true;
                                cx.notify();
                            })),
                    ),
            );
        let chip = crate::over_drag_region(div())
            .group(group)
            .flex()
            .flex_none()
            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                Button::new("title-sign-in", label)
                    .size(ButtonSize::Medium)
                    // The title bar's own trigger, as its other buttons: no grey plate of its own.
                    .variant(ui::ButtonVariant::Chrome)
                    .leading(leading)
                    .disabled(matches!(state.sign_in, SignInFlow::Starting))
                    .on_click(move |_, _, cx| store.update(cx, |store, cx| store.sign_in(cx))),
            );
        Some(chip)
    }

    /// The trailing end of the title row, before the window controls: an update on offer (a
    /// labelled button whose menu installs it, reads its notes or puts it off), its progress, or
    /// the What's New notes of an update not read yet. It sits here rather than on the activity
    /// rail because an icon alone down the side never said what it was offering.
    pub(crate) fn render_title_trailing(&mut self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        // The title row moves the window on a press; the control keeps its own.
        let keep_press = || crate::over_drag_region(div().on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation()));
        let control = self.render_update_control(cx)?;
        let trailing_end = self.title_trailing_end.clone();
        Some(
            keep_press()
                .flex()
                .items_center()
                .pr(metrics::chrome_gap())
                .child(control)
                .child(canvas(move |bounds, _, _| trailing_end.set(bounds_right(bounds)), |_, _, _, _| {}).size_0()),
        )
    }

    /// `AppUpdateControl`, as the title row draws it.
    fn render_update_control(&mut self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let status = workbench_api::update_status(cx);
        let busy = status.downloading || status.installing;
        if let Some(version) = status.available.clone().filter(|_| !status.checking || busy) {
            let tooltip = match (&status.error, status.downloading, status.installing) {
                (Some(error), _, _) => error.clone(),
                (None, true, _) => format!("Updating Athas {}%", status.progress.unwrap_or(0)),
                (None, false, true) => "Installing update...".to_string(),
                _ => format!("Update available: {version}"),
            };
            if busy {
                return Some(
                    div()
                        .id("update-progress")
                        .flex()
                        .items_center()
                        .justify_center()
                        .h(metrics::chrome_hit_target())
                        .px(metrics::space())
                        .child(ui::Spinner::new("update-spinner").label(if status.downloading { "Downloading" } else { "Installing" }).compact())
                        .anchored_tooltip(move || ui::Tooltip::new(tooltip.clone()).side(ui::TooltipSide::Bottom))
                        .into_any_element(),
                );
            }
            let verb = if status.download_only { "Download" } else { "Install" };
            return Some(
                Button::new("app-update", "Update available")
                    .size(ButtonSize::Medium)
                    .leading_icon(IconName::Download)
                    .variant(ui::ButtonVariant::Accent)
                    .tooltip(tooltip)
                    .tooltip_side(ui::TooltipSide::Bottom)
                    .tooltip_quick()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let item = |label: String, icon: IconName, command: &'static str| -> ui::MenuEntry {
                            ui::MenuItem::new(label).icon(icon).on_select(move |window, cx| crate::activity_bar::run_command(command, window, cx)).into()
                        };
                        let entries = vec![
                            item(format!("{verb} Athas {version}"), IconName::Download, "app.downloadUpdate"),
                            item("View release notes".into(), IconName::FileText, "app.viewReleaseNotes"),
                            item("Download later".into(), IconName::Clock, "app.downloadUpdateLater"),
                        ];
                        let position = point(this.title_trailing_end.get(), metrics::pane_header() - px(4.));
                        this.show_menu("app-update", entries, position, Anchor::TopRight, window, cx);
                    }))
                    .into_any_element(),
            );
        }
        // The one time after an update lands: the notes of this version, until they are read.
        let unread = *self.whats_new_unread.get_or_insert_with(|| onboarding::whats_new::WhatsNewStore::default_location().is_unread(env!("CARGO_PKG_VERSION")));
        unread.then(|| {
            Button::new("whats-new", "What's New")
                .size(ButtonSize::Medium)
                .leading_icon(IconName::FileText)
                .variant(ui::ButtonVariant::Chrome)
                .tooltip("What's new in Athas")
                .tooltip_side(ui::TooltipSide::Bottom)
                .tooltip_quick()
                .on_click(|_, window, cx| crate::activity_bar::run_command("help.showWhatsNew", window, cx))
                .into_any_element()
        })
    }

    /// Minimise, maximise and close for Windows and Linux, where Athas draws its own title bar
    /// (`window-controls.tsx`): each names itself and its shortcut in a tooltip, and maximise
    /// turns into Restore while the window fills the screen.
    pub(crate) fn render_window_controls(&self, window: &Window, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        if matches!(self.platform, Platform::Mac | Platform::Web) {
            return None;
        }
        let colors = cx.theme().colors.clone();
        let shortcuts = cx.try_global::<keymap::ActiveKeymap>().map(|active| keymap::shortcuts_by_command(&active.bindings)).unwrap_or_default();
        let shortcut = |ids: &[&str]| ids.iter().find_map(|id| shortcuts.get(*id)).map(|key| SharedString::from(keymap::display_key(key)));
        let maximized = window.is_maximized();
        let control = |id: &'static str, icon: IconName, area: WindowControlArea, label: &'static str, shortcut: Option<SharedString>| {
            let hover = if area == WindowControlArea::Close { colors.destructive } else { colors.accent };
            div()
                .id(id)
                .role(gpui::Role::Button)
                .aria_label(label)
                .flex()
                .items_center()
                .justify_center()
                .w(px(36.))
                .h(metrics::chrome_hit_target())
                .rounded(metrics::radius_md())
                .window_control_area(area)
                // The title row under them moves the window on a press; the control keeps it.
                .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .hover(move |style| style.bg(hover))
                .anchored_tooltip(move || ui::Tooltip::new(label).shortcut(shortcut.clone()))
                .child(Icon::new(icon).size(IconSize::Small).color(colors.muted_foreground))
                .on_click(move |_, window, cx| match area {
                    WindowControlArea::Min => window.minimize_window(),
                    WindowControlArea::Max => window.zoom_window(),
                    WindowControlArea::Close => window.dispatch_action(Box::new(crate::CloseWindow), cx),
                    WindowControlArea::Drag => {}
                })
        };
        let (max_icon, max_label) = if maximized { (IconName::ArrowsIn, "Restore") } else { (IconName::ArrowsOut, "Maximize") };
        Some(
            div()
                .h_full()
                .flex_none()
                .flex()
                .items_center()
                .gap(metrics::space_xs())
                .child(control("window-minimize", IconName::Minus, WindowControlArea::Min, "Minimize", shortcut(&["window.minimize.alt", "window.minimize"])))
                .child(control("window-maximize", max_icon, WindowControlArea::Max, max_label, shortcut(&["window.maximize"])))
                .child(control("window-close", IconName::X, WindowControlArea::Close, "Close", shortcut(&["workbench.closeWindow"]))),
        )
    }

    /// Shown while files are dragged over the window (`main-layout.tsx`).
    pub(crate) fn render_drop_overlay(&self, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .absolute()
            .inset_0()
            .border_2()
            .border_color(cx.theme().colors.primary)
            .invisible()
            .drag_over::<gpui::ExternalPaths>(|style, _, _, _| style.visible())
    }

    pub(crate) fn render_resize_border(&self, window: &Window) -> Option<impl IntoElement> {
        resize_border(self.platform, window)
    }
}

/// Edges and corners that resize a window drawing its own frame (`window-resize-border.tsx`);
/// only Linux leaves that to the app. Every window asks for client-side decorations
/// (`platform::windows`), so every window draws these.
pub(crate) fn resize_border(platform: Platform, window: &Window) -> Option<impl IntoElement + use<>> {
    if platform != Platform::Linux || !matches!(window.window_decorations(), gpui::Decorations::Client { .. }) {
        return None;
    }
    const EDGE: f32 = 8.;
    const CORNER: f32 = 16.;
    let zone = |id: &'static str, edge: ResizeEdge| {
        let base = div().id(id).absolute().occlude();
        let base = match edge {
            ResizeEdge::TopLeft => base.top_0().left_0().size(px(CORNER)).cursor_nwse_resize(),
            ResizeEdge::TopRight => base.top_0().right_0().size(px(CORNER)).cursor_nesw_resize(),
            ResizeEdge::BottomLeft => base.bottom_0().left_0().size(px(CORNER)).cursor_nesw_resize(),
            ResizeEdge::BottomRight => base.bottom_0().right_0().size(px(CORNER)).cursor_nwse_resize(),
            ResizeEdge::Top => base.top_0().left(px(CORNER)).right(px(CORNER)).h(px(EDGE)).cursor_ns_resize(),
            ResizeEdge::Bottom => base.bottom_0().left(px(CORNER)).right(px(CORNER)).h(px(EDGE)).cursor_ns_resize(),
            ResizeEdge::Left => base.left_0().top(px(CORNER)).bottom(px(CORNER)).w(px(EDGE)).cursor_ew_resize(),
            ResizeEdge::Right => base.right_0().top(px(CORNER)).bottom(px(CORNER)).w(px(EDGE)).cursor_ew_resize(),
        };
        base.on_mouse_down(gpui::MouseButton::Left, move |_, window, cx| {
            cx.stop_propagation();
            window.start_window_resize(edge);
        })
    };
    Some(
        div()
            .absolute()
            .inset_0()
            .child(zone("resize-nw", ResizeEdge::TopLeft))
            .child(zone("resize-ne", ResizeEdge::TopRight))
            .child(zone("resize-sw", ResizeEdge::BottomLeft))
            .child(zone("resize-se", ResizeEdge::BottomRight))
            .child(zone("resize-n", ResizeEdge::Top))
            .child(zone("resize-s", ResizeEdge::Bottom))
            .child(zone("resize-w", ResizeEdge::Left))
            .child(zone("resize-e", ResizeEdge::Right)),
    )
}
