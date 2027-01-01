//! The Help menu's keyboard shortcuts reference: the shortcuts people reach for most, read from
//! the active keymap so remapped keys show as they are bound, and named by the command catalog
//! (`assets/keymaps/commands.json`) so a row reads the same here as in the palette.

use ui::scale::px;
use gpui::{App, Context, DismissEvent, EventEmitter, FocusHandle, Focusable, Window, div, prelude::*,};
use theme::ActiveTheme;
use ui::{Button, Dialog, DialogSize, IconName, Kbd, typography};

/// The commands the reference lists, by section. Their names come from the catalog.
const SECTIONS: &[(&str, &[&str])] = &[
    (
        "General",
        &[
            "workbench.commandPalette",
            "file.quickOpen",
            "workbench.showGlobalSearch",
            "workbench.openSettings",
            "workbench.openKeyboardShortcuts",
            "workbench.toggleSidebar",
            "workbench.toggleTerminal",
            "workbench.toggleActivePaneFullscreen",
        ],
    ),
    (
        "Tabs and Files",
        &[
            "workbench.newTab",
            "file.close",
            "file.reopenClosed",
            "workbench.nextTab",
            "workbench.previousTab",
            "file.save",
            "file.openFolder",
        ],
    ),
    (
        "Editing",
        &[
            "workbench.showFind",
            "editor.toggleComment",
            "editor.selectNextOccurrence",
            "editor.moveLineUp",
            "editor.moveLineDown",
            "editor.deleteLine",
            "editor.goToDefinition",
            "editor.quickFix",
            "editor.formatDocument",
            "editor.addSelectionToChat",
        ],
    ),
    (
        "Terminal",
        &[
            "terminal.new",
            "terminal.split",
            "terminal.find",
            "terminal.clear",
        ],
    ),
];

fn shortcut(command: &str, cx: &App) -> Option<String> {
    let active = cx.try_global::<keymap::ActiveKeymap>()?;
    let binding = active.bindings.iter().find(|binding| binding.command == command && binding.enabled != Some(false) && !binding.key.is_empty())?;
    Some(keymap::display_key(&binding.key))
}

pub(crate) struct ShortcutsDialog {
    focus_handle: FocusHandle,
}

impl ShortcutsDialog {
    pub(crate) fn new(cx: &mut Context<Self>) -> Self {
        Self { focus_handle: cx.focus_handle() }
    }
}

impl EventEmitter<DismissEvent> for ShortcutsDialog {}

impl Focusable for ShortcutsDialog {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for ShortcutsDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors.clone();
        let weak = cx.entity().downgrade();
        let sections: Vec<_> = SECTIONS.iter().map(|(title, rows)| {
            div()
                .flex()
                .flex_col()
                .gap(ui::metrics::space_xs())
                .child(div().pb(ui::metrics::space_sm()).text_size(typography::text_caption()).font_weight(typography::MEDIUM).text_color(colors.subtle_foreground).child(*title))
                .children(rows.iter().filter_map(|command| {
                    let keys = shortcut(command, cx)?;
                    let label = keymap::command_info(cx, command)?.title;
                    Some(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(ui::metrics::space_lg())
                            .h(px(26.))
                            .text_size(typography::text_sm())
                            .text_color(colors.foreground)
                            .child(label)
                            .child(Kbd::new(keys)),
                    )
                }))
        }).collect();
        let mut sections = sections.into_iter();
        let left: Vec<_> = sections.by_ref().take(2).collect();
        let right: Vec<_> = sections.collect();
        div()
            .on_key_down(cx.listener(|_, event: &gpui::KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    cx.emit(DismissEvent);
                }
            }))
            .child(
                Dialog::new("keyboard-shortcuts", "Keyboard Shortcuts")
                    .icon(IconName::Keyboard)
                    .size(DialogSize::Custom(px(720.)))
                    .scrollable(true)
                    .track_focus(&self.focus_handle)
                    .on_close(move |_, cx| {
                        weak.update(cx, |_, cx| cx.emit(DismissEvent)).ok();
                    })
                    .footer([Button::new("shortcuts-customize", "Customize…")
                        .on_click(cx.listener(|_, _, window, cx| {
                            cx.emit(DismissEvent);
                            if let Some(action) = cx.try_global::<keymap::CommandRegistry>().and_then(|registry| registry.action("workbench.openKeyboardShortcuts")) {
                                window.dispatch_action(action, cx);
                            }
                        }))
                        .into_any_element()])
                    .child(
                        div()
                            .flex()
                            .gap(px(32.))
                            .child(div().flex().flex_col().flex_1().min_w_0().gap(ui::metrics::space_xl()).children(left))
                            .child(div().flex().flex_col().flex_1().min_w_0().gap(ui::metrics::space_xl()).children(right)),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every row names a command the catalog knows, so none is dropped from the reference for
    /// want of a name.
    #[test]
    fn every_row_is_in_the_catalog() {
        let missing: Vec<&str> =
            SECTIONS.iter().flat_map(|(_, rows)| rows.iter().copied()).filter(|id| keymap::command(id).is_none()).collect();
        assert!(missing.is_empty(), "not in assets/keymaps/commands.json: {missing:?}");
    }
}
