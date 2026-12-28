use ui::scale::px;
use gpui::{Context, IntoElement, ParentElement, Styled, Window, div};
use ui::prelude::FluentBuilder as _;
use ui::{Avatar, Button, ButtonSize, IconName, metrics};
use workspace::SidebarView;

use crate::{ToggleAccountMenu, Workbench};

/// Runs the command `id` (`app.downloadUpdate`, …) through the command registry.
pub(crate) fn run_command(id: &str, window: &mut gpui::Window, cx: &mut gpui::App) {
    if let Some(action) = cx.try_global::<keymap::CommandRegistry>().and_then(|registry| registry.action(id)) {
        window.dispatch_action(action, cx);
    }
}

/// The Problems control's colour and tooltip (`buildDiagnosticsActivityStatus`): hidden with
/// diagnostics off or none reported; red with errors, amber with warnings.
pub(crate) fn diagnostics_activity_status(enabled: bool, errors: usize, warnings: usize, infos: usize) -> Option<(ui::ButtonTone, String)> {
    let total = errors + warnings + infos;
    if !enabled || total == 0 {
        return None;
    }
    let details: Vec<String> = [(errors, "error"), (warnings, "warning"), (infos, "info")]
        .into_iter()
        .filter(|(count, _)| *count > 0)
        .map(|(count, severity)| format!("{count} {severity}{}", if count == 1 { "" } else { "s" }))
        .collect();
    let tone = if errors > 0 {
        ui::ButtonTone::Danger
    } else if warnings > 0 {
        ui::ButtonTone::Warning
    } else {
        ui::ButtonTone::Default
    };
    Some((tone, format!("{total} diagnostic{}: {}", if total == 1 { "" } else { "s" }, details.join(", "))))
}

/// Whether the Terminal control is drawn: before the settings store exists (early boot) it
/// shows, otherwise the Terminal feature flag decides. The store is read lazily (`is_none_or`)
/// so a missing store cannot panic on `settings::get`.
pub(crate) fn terminal_control_shown(cx: &gpui::App) -> bool {
    cx.try_global::<settings::SettingsStore>().is_none_or(|_| settings::get(cx).core_features.terminal)
}

/// Whether the Terminal control fills: the bottom pane is up and Terminal is the tab in front.
pub(crate) fn terminal_control_active(bottom_pane_visible: bool, bottom_tab: workspace::BottomTab) -> bool {
    bottom_pane_visible && bottom_tab == workspace::BottomTab::Terminal
}

/// The layout a Terminal toggle lands on: hidden only when the terminal was already the pane
/// in front; either way Terminal becomes the bottom tab, so a toggle from another tab opens it.
pub(crate) fn terminal_toggle(bottom_pane_visible: bool, bottom_tab: workspace::BottomTab) -> (bool, workspace::BottomTab) {
    (!terminal_control_active(bottom_pane_visible, bottom_tab), workspace::BottomTab::Terminal)
}

impl Workbench {
    /// The Terminal control: toggles the bottom pane's terminal, filled while it is the pane in
    /// front. The menu and Cmd-J already toggled it; nothing on the chrome said where it was.
    fn render_terminal_control(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        if !terminal_control_shown(cx) {
            return None;
        }
        let active = terminal_control_active(self.state.layout.bottom_pane_visible, self.state.layout.bottom_tab);
        let shortcut = ["workbench.toggleTerminal", "view.toggleTerminal", "workbench.toggleTerminalAlt"].iter().find_map(|command| {
            cx.try_global::<keymap::ActiveKeymap>()
                .and_then(|active| keymap::shortcuts_by_command(&active.bindings).get(*command).map(|key| keymap::display_key(key)))
        });
        Some(
            Button::icon("activity-terminal", IconName::TerminalWindow)
                .size(ButtonSize::Large)
                .solid_icon()
                .variant(ui::ButtonVariant::Chrome)
                .quiet_hover()
                .filled_when_active()
                .active(active)
                .tooltip("Toggle Terminal")
                .tooltip_side(rail_tooltip_side(cx))
                .tooltip_quick()
                .when_some(shortcut, |button, key| button.shortcut(key))
                .on_click(|_, window, cx| window.dispatch_action(Box::new(crate::ToggleTerminal), cx))
                .into_any_element(),
        )
    }

    /// `DiagnosticsActivityControl`: opens Problems, highlighted while it is the tab in front.
    fn render_diagnostics_control(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let counts = cx.try_global::<lsp_client::DiagnosticsStore>().map(|store| store.counts_within(&self.diagnostics_roots())).unwrap_or_default();
        let enabled = settings::get(cx).core_features.diagnostics;
        let (tone, tooltip) = diagnostics_activity_status(enabled, counts.errors, counts.warnings, counts.infos + counts.hints)?;
        let active = matches!(
            self.state.focused_tabs().and_then(|tabs| tabs.active_item()),
            Some(workspace::TabItem::Resource { kind, .. }) if kind == "problems"
        );
        Some(
            Button::icon("diagnostics-activity", IconName::Warning)
                .size(ButtonSize::Large)
                .solid_icon()
                .variant(ui::ButtonVariant::Chrome)
                .quiet_hover()
                .tone(tone)
                .filled_when_active()
                .active(active)
                .tooltip(tooltip)
                .tooltip_side(rail_tooltip_side(cx))
                .tooltip_quick()
                .on_click(|_, window, cx| window.dispatch_action(Box::new(crate::ShowProblems), cx))
                .into_any_element(),
        )
    }
}

/// The rail's tooltips open towards the centre, whichever side the rail stands on.
pub(crate) fn rail_tooltip_side(cx: &gpui::App) -> ui::TooltipSide {
    if settings::sidebar_on_right(cx) { ui::TooltipSide::Left } else { ui::TooltipSide::Right }
}

pub(crate) fn account_menu_anchor(window: &Window, cx: &gpui::App) -> (gpui::Point<gpui::Pixels>, gpui::Anchor) {
    let viewport = window.viewport_size();
    let inset = metrics::workbench_gap() + metrics::rail_control() + metrics::space::snug();
    let (x, anchor) = if settings::sidebar_on_right(cx) {
        (viewport.width - inset, gpui::Anchor::BottomRight)
    } else {
        (inset, gpui::Anchor::BottomLeft)
    };
    (gpui::point(x, viewport.height - metrics::space::section()), anchor)
}

fn rail_icon() -> ui::IconSize {
    ui::IconSize::Custom(ui::scale::px(18.))
}

impl Workbench {
    /// The column down the sidebar's edge of the window that picks what the sidebar shows: the agents, then every
    /// project tool. Workbench status and the account (which also holds Help) sit at its foot.
    pub(crate) fn render_activity_bar(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let narrow = Self::is_narrow(window);
        let shown = if narrow { self.sidebar_overlay_open } else { self.state.layout.sidebar_visible };
        let active_view = (shown && self.shown_extension_view(cx).is_none()).then_some(self.state.layout.sidebar_view);
        // Signed out shows a plain user icon; the avatar needs a name to take its initial from.
        let signed_in_name = match crate::web_chrome::web_chrome(cx) {
            Some(chrome) => (chrome.account_name)(cx),
            None => account::AccountStore::global(cx).filter(|store| store.read(cx).is_signed_in()).map(|_| account::avatar_name(cx)),
        };
        let signed_out = signed_in_name.is_none();
        let account_avatar = match signed_in_name {
            Some(name) => Avatar::new(&name).size(px(18.)).image(ui::avatar::account(cx).and_then(|me| me.picture())).into_any_element(),
            None => gpui::Empty.into_any_element(),
        };

        let tools: Vec<SidebarView> = SidebarView::PROJECT_TOOLS.into_iter().filter(|view| self.tool_available(*view, cx)).collect();
        let agents_shown = self.tool_available(SidebarView::Agents, cx);
        let item = |view: SidebarView, cx: &mut Context<Self>| {
            let button = match view {
                SidebarView::Agents => Button::icon("activity-agents", IconName::Agents),
                SidebarView::Files => Button::icon("activity-files", IconName::Folder),
                SidebarView::Git => Button::icon("activity-git", IconName::GitBranch),
                SidebarView::GitHub => Button::new("activity-github", "").icon_path("icons/github.svg").icon_only(),
                SidebarView::Settings => Button::icon("activity-settings", IconName::Settings),
            };
            button
                .size(ButtonSize::Large)
                // Outline until it is the tool in front, then solid: one weight down the rail,
                // and the fill is what says which one is open.
                .icon_size(rail_icon())
                .variant(ui::ButtonVariant::Chrome)
                .quiet_hover()
                .filled_when_active()
                .active(active_view == Some(view))
                .tooltip(view.title())
                .tooltip_side(rail_tooltip_side(cx))
                .tooltip_quick()
                .on_click(cx.listener(move |this, _, window, cx| this.toggle_sidebar_view(view, window, cx)))
        };
        let extension_items = self.extension_activity_items(shown, cx);

        div()
            .flex()
            .flex_col()
            .flex_none()
            .items_center()
            .h_full()
            .w(metrics::rail_control())
            .overflow_hidden()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .items_center()
                    .gap(metrics::chrome_gap_tight())
                    .pt(metrics::chrome_gap_tight())
                    .children(agents_shown.then(|| item(SidebarView::Agents, cx)))
                    .children(tools.into_iter().map(|view| item(view, cx)))
                    .children(extension_items),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_none()
                    .items_center()
                    .gap(metrics::chrome_gap_tight())
                    .pt(metrics::chrome_gap_tight())
                    .pb(metrics::workbench_gap())
                    .children(self.render_terminal_control(cx))
                    .children(self.render_diagnostics_control(cx))
                    .child(
                        Button::icon("integrations", IconName::Extensions)
                            .size(ButtonSize::Large)
                            .icon_size(rail_icon())
                            .variant(ui::ButtonVariant::Chrome)
                            .quiet_hover()
                            .filled_when_active()
                            .active(matches!(
                                self.state.focused_tabs().and_then(|tabs| tabs.active_item()),
                                Some(workspace::TabItem::Resource { kind, .. }) if kind == "extensions"
                            ))
                            .tooltip("Integrations")
                            .tooltip_side(rail_tooltip_side(cx))
                            .tooltip_quick()
                            .on_click(|_, window, cx| window.dispatch_action(Box::new(crate::ShowExtensions), cx)),
                    )
                    .child(
                        (if signed_out {
                            Button::icon("account", IconName::User).icon_size(rail_icon())
                        } else {
                            Button::new("account", "").icon_only().leading(account_avatar)
                        })
                            .size(ButtonSize::Large)
                            .variant(ui::ButtonVariant::Chrome)
                            .quiet_hover()
                            .filled_when_active()
                            .active(self.account_menu.is_some() || self.web_account_menu_open())
                            .tooltip("Account")
                            .tooltip_side(rail_tooltip_side(cx))
                            .tooltip_quick()
                            .on_click(|_, window, cx| window.dispatch_action(Box::new(ToggleAccountMenu), cx)),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use workspace::BottomTab;

    #[gpui::test]
    fn rail_tooltips_and_account_menu_follow_the_sidebar(cx: &mut gpui::TestAppContext) {
        cx.add_empty_window().update(|window, cx| {
            settings::init(cx, settings::Settings::default(), None);
            let (left, anchor) = super::account_menu_anchor(window, cx);
            assert_eq!(anchor, gpui::Anchor::BottomLeft);
            assert_eq!(super::rail_tooltip_side(cx), ui::TooltipSide::Right);

            let mut settings = settings::Settings::default();
            settings.sidebar_position = "right".into();
            settings::init(cx, settings, None);
            let (right, anchor) = super::account_menu_anchor(window, cx);
            assert_eq!(anchor, gpui::Anchor::BottomRight);
            assert_eq!(super::rail_tooltip_side(cx), ui::TooltipSide::Left);
            assert_eq!(right.x, window.viewport_size().width - left.x);
            assert_eq!(right.y, left.y);
        });
    }

    #[gpui::test]
    fn terminal_control_shows_before_the_settings_store_exists(cx: &mut gpui::TestAppContext) {
        // No settings store yet (early boot): the control shows rather than panicking or vanishing.
        cx.update(|cx| assert!(super::terminal_control_shown(cx)));
    }

    #[gpui::test]
    fn terminal_control_follows_the_feature_flag(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            let mut on = settings::Settings::default();
            on.core_features.terminal = true;
            settings::init(cx, on, None);
            assert!(super::terminal_control_shown(cx));
            let mut off = settings::Settings::default();
            off.core_features.terminal = false;
            settings::init(cx, off, None);
            assert!(!super::terminal_control_shown(cx));
        });
    }

    #[test]
    fn terminal_control_fills_only_with_the_terminal_in_front() {
        assert!(super::terminal_control_active(true, BottomTab::Terminal));
        assert!(!super::terminal_control_active(true, BottomTab::Buffers));
        assert!(!super::terminal_control_active(true, BottomTab::Debugger));
        assert!(!super::terminal_control_active(false, BottomTab::Terminal));
    }

    #[test]
    fn terminal_toggle_opens_closes_and_switches_from_another_tab() {
        // Closed -> open.
        assert_eq!(super::terminal_toggle(false, BottomTab::Buffers), (true, BottomTab::Terminal));
        // Open with the terminal in front -> closed.
        assert_eq!(super::terminal_toggle(true, BottomTab::Terminal), (false, BottomTab::Terminal));
        // Open on another tab -> stays open, switches to the terminal.
        assert_eq!(super::terminal_toggle(true, BottomTab::Buffers), (true, BottomTab::Terminal));
        assert_eq!(super::terminal_toggle(true, BottomTab::Debugger), (true, BottomTab::Terminal));
    }

    #[test]
    fn diagnostics_status_reads_like_the_original() {
        assert_eq!(super::diagnostics_activity_status(true, 0, 0, 0), None);
        assert_eq!(super::diagnostics_activity_status(false, 2, 0, 0), None);
        let (tone, tooltip) = super::diagnostics_activity_status(true, 2, 1, 0).unwrap();
        assert_eq!(tone, ui::ButtonTone::Danger);
        assert_eq!(tooltip, "3 diagnostics: 2 errors, 1 warning");
        assert_eq!(super::diagnostics_activity_status(true, 0, 1, 0).unwrap().0, ui::ButtonTone::Warning);
    }
}
