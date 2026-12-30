//! The app menus for Windows and Linux, which have no menu bar of Athas's own
//! (`window-menu-bar.tsx`): one button in the title row whose menu lists File, Edit, View and the
//! rest, each opening its items beside it.
//!
//! What the menus hold is `menu_model.rs`, the same tree the macOS menu bar is built from. Every
//! shortcut shown here comes from the keymap, so a rebound key reads as it is bound.

use ui::scale::px;
use gpui::{Anchor, AnyElement, App, Context, FocusHandle, Window, div, img, prelude::*,};
use ui::{Button, ButtonSize, MenuEntry, MenuItem, Plane, metrics};

use crate::menu_model::{Only, Run};
use crate::*;

pub(crate) const WINDOW_MENU: &str = "window-menu";

/// The menus' entries. Each item gives the keyboard back to what had it before it runs, so editor
/// commands reach the editor.
pub(crate) fn window_menu_entries(previous_focus: Option<FocusHandle>, cx: &App) -> Vec<MenuEntry> {
    menu_entries(previous_focus, cx)
        .into_iter()
        .map(|(name, icon, entries)| MenuItem::new(name).icon(icon).submenu(entries).into())
        .collect()
}

/// Each menu's name, icon and items.
fn menu_entries(previous_focus: Option<FocusHandle>, cx: &App) -> Vec<(&'static str, ui::IconName, Vec<MenuEntry>)> {
    let shortcuts = cx.try_global::<keymap::ActiveKeymap>().map(|active| keymap::shortcuts_by_command(&active.bindings)).unwrap_or_default();
    menu_model::menus_for(Only::Drawn, cx)
        .into_iter()
        .map(|menu| {
            let mut entries: Vec<MenuEntry> = Vec::new();
            for item in menu.items {
                let Some(item) = item else {
                    entries.push(MenuEntry::Separator);
                    continue;
                };
                let (action, shortcut) = match item.run {
                    Run::Command(id) => {
                        let Some(action) = cx.global::<keymap::CommandRegistry>().action(id) else { continue };
                        (action, shortcuts.get(id).cloned())
                    }
                    Run::Action(action) => (action, None),
                };
                let focus = previous_focus.clone();
                let mut menu_item = MenuItem::new(item.label).on_select(move |window, cx| {
                    if let Some(focus) = &focus {
                        window.focus(focus, cx);
                    }
                    window.dispatch_action(action.boxed_clone(), cx);
                });
                if let Some(shortcut) = shortcut {
                    menu_item = menu_item.shortcut(keymap::display_key(&shortcut));
                }
                entries.push(menu_item.into());
            }
            (menu.name, menu.icon, entries)
        })
        .collect()
}

impl Workbench {
    /// Opens the app menu from the title row's button, with `open` (File, Edit, …) showing.
    pub fn show_window_menu(&mut self, open: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        let entries = window_menu_entries(window.focused(cx).filter(|focus| *focus != self.focus_handle), cx);
        // Under the title row's first button, which starts clear of the window buttons.
        let position = gpui::point(metrics::traffic_lights_inset(), metrics::workbench_gap() + metrics::pane_header() - px(4.));
        self.show_menu(WINDOW_MENU, entries, position, Anchor::TopLeft, window, cx);
        if let Some(menu) = self.open_menu.as_ref().map(|menu| menu.menu.clone()) {
            menu.update(cx, |menu, cx| menu.highlight(open, open.is_some(), window, cx));
        }
    }

    /// The menu button at the start of the title row on Windows and Linux; with
    /// `compactMenuBar` off, each menu's name in a row instead.
    pub(crate) fn render_window_menu_button(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if matches!(self.platform, Platform::Mac) {
            return None;
        }
        let compact = cx.try_global::<settings::SettingsStore>().is_none_or(|_| settings::get(cx).compact_menu_bar);
        if !compact {
            let names: Vec<&'static str> = menu_model::menus_for(Only::Drawn, cx).into_iter().map(|menu| menu.name).collect();
            return Some(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(metrics::space_xs())
                    .children(names.into_iter().enumerate().map(|(index, name)| {
                        let key = menu_key(index);
                        Button::new(gpui::ElementId::Name(format!("window-menu-{name}").into()), name)
                            .variant(ui::ButtonVariant::Ghost)
                            .size(ButtonSize::Medium)
                            .plane(Plane::Page)
                            .active(self.menu_is_open(key))
                            .on_click(cx.listener(move |this, event: &gpui::ClickEvent, window, cx| {
                                let focus = window.focused(cx).filter(|focus| *focus != this.focus_handle);
                                let Some((_, _, entries)) = menu_entries(focus, cx).into_iter().nth(index) else { return };
                                let position = gpui::point(event.position().x - px(12.), metrics::workbench_gap() + metrics::pane_header() - px(4.));
                                this.show_menu(key, entries, position, Anchor::TopLeft, window, cx);
                            }))
                    }))
                    .into_any_element(),
            );
        }
        let open = self.menu_is_open(WINDOW_MENU);
        Some(
            div().flex().flex_none().ml(px(-2.)).child(
                Button::new("window-menu", "")
                    .variant(ui::ButtonVariant::Ghost)
                    .size(ButtonSize::Large)
                    .plane(Plane::Page)
                    .leading(img("icons/athas_mark.png").size(px(16.)).flex_none())
                    .icon_only()
                    .active(open)
                    .tooltip("Menu")
                    .on_click(cx.listener(|this, event: &gpui::ClickEvent, window, cx| {
                        let entries = window_menu_entries(window.focused(cx).filter(|focus| *focus != this.focus_handle), cx);
                        let position = event.position();
                        let position = gpui::point(position.x - px(12.), metrics::workbench_gap() + metrics::pane_header() - px(4.));
                        this.show_menu(WINDOW_MENU, entries, position, Anchor::TopLeft, window, cx);
                    })),
            )
            .into_any_element(),
        )
    }
}

/// The open-menu key of one menu of the full menu bar.
fn menu_key(index: usize) -> &'static str {
    const KEYS: [&str; 12] = [
        "window-menu-0", "window-menu-1", "window-menu-2", "window-menu-3", "window-menu-4", "window-menu-5",
        "window-menu-6", "window-menu-7", "window-menu-8", "window-menu-9", "window-menu-10", "window-menu-11",
    ];
    KEYS.get(index).copied().unwrap_or(WINDOW_MENU)
}
