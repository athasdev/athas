//! The one menu tree the app draws, wherever it draws it: the macOS menu bar (`menus.rs`) and the
//! menu Athas draws itself on Windows, Linux and the web (`window_menu.rs`) both build from here.
//!
//! An item names an Athas command, so the registry gives it its action and the keymap gives it
//! its shortcut: a rebound key shows as it is bound, and a command this build does not register
//! leaves the item out instead of drawing a row that does nothing. The few items with no command
//! of their own — the macOS window tabs, and the Edit items the system menu hands to the focused
//! text field — carry their action and say which platform they are for.

use gpui::{Action, App, OsAction};
use ui::IconName;

use crate::*;

/// Which platforms an item belongs to.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Only {
    Everywhere,
    /// The macOS menu bar; the system owns the behaviour.
    Mac,
    /// The menu Athas draws itself, where there is no system menu bar to carry it.
    Drawn,
}

pub(crate) enum Run {
    /// An Athas command by id: the registry has the action, the keymap has the shortcut.
    Command(&'static str),
    /// An action with no command id, kept for the platform that needs it.
    Action(Box<dyn Action>),
}

pub(crate) struct Item {
    pub label: &'static str,
    pub run: Run,
    pub only: Only,
    /// The system equivalent, so the native Edit menu reaches whatever has the keyboard.
    pub os: Option<OsAction>,
}

/// One menu of the bar. `None` among the items is a separator.
pub(crate) struct Menu {
    pub name: &'static str,
    pub icon: IconName,
    pub items: Vec<Option<Item>>,
}

fn item(label: &'static str, run: Run, only: Only, os: Option<OsAction>) -> Option<Item> {
    Some(Item { label, run, only, os })
}

/// An item that runs the command `id`.
fn command(label: &'static str, id: &'static str) -> Option<Item> {
    item(label, Run::Command(id), Only::Everywhere, None)
}

/// A command item only one kind of menu carries.
fn command_only(label: &'static str, id: &'static str, only: Only) -> Option<Item> {
    item(label, Run::Command(id), only, None)
}

/// An item with no command of its own.
fn action(label: &'static str, run: impl Action, only: Only) -> Option<Item> {
    item(label, Run::Action(Box::new(run)), only, None)
}

/// An Edit item the system menu bar hands to the focused text field.
fn os_action(label: &'static str, run: impl Action, os: OsAction) -> Option<Item> {
    item(label, Run::Action(Box::new(run)), Only::Mac, Some(os))
}

/// A separator.
fn sep() -> Option<Item> {
    None
}

/// Whether Settings leaves the agent on; AI off takes the agent's items out of the bar, as it
/// takes them out of the palette (`commands.rs: is_agent_command`).
pub(crate) fn ai_on(cx: &App) -> bool {
    cx.try_global::<settings::SettingsStore>().is_none_or(|_| settings::get(cx).core_features.ai_chat)
}

/// The menus, from File to Help. The macOS "Athas" menu is the system's own and `menus.rs` adds
/// it in front.
pub(crate) fn menus(cx: &App) -> Vec<Menu> {
    let ai = ai_on(cx);
    let agent_items = |items: Vec<Option<Item>>| if ai { items } else { Vec::new() };
    vec![
        Menu {
            name: "File",
            icon: IconName::File,
            items: [
                vec![
                    command(if ai { "New Session" } else { "New Tab" }, "workbench.newTab"),
                    command("New File", "file.new"),
                    command("New Window", "workbench.newWindow"),
                    action("New Window Tab", NewWindowTab, Only::Mac),
                ],
                agent_items(vec![
                    sep(),
                    command("New Chat", "agent.newChat"),
                    agent_ui::builtin::available_provider(cx).and_then(|_| command("New Athas Agent Session", "workbench.hostedAgent")),
                    command("History", "ai.searchHistory"),
                ]),
                vec![
                    sep(),
                    command("Open Folder…", "file.openFolder"),
                    command("Open Remote…", "remote.connect"),
                    command("Close Folder", "project.close"),
                    sep(),
                    command("Save", "file.save"),
                    command("Save As…", "file.saveAs"),
                    command("Save All", "file.saveAll"),
                    command("Revert File", "file.revert"),
                    command("Show Local History", "file.localHistory"),
                    sep(),
                    command("Close Tab", "file.close"),
                    command("Close Other Tabs", "file.closeOthers"),
                    command("Close Saved Tabs", "file.closeSaved"),
                    command("Close Tabs to the Left", "file.closeTabsToLeft"),
                    command("Close Tabs to the Right", "file.closeTabsToRight"),
                    command("Close All Tabs", "file.closeAll"),
                    command("Reopen Closed Tab", "file.reopenClosed"),
                    sep(),
                    // macOS keeps Close Window and Quit in the window and app menus.
                    command_only("Close Window", "workbench.closeWindow", Only::Drawn),
                    command_only("Quit", "window.quit", Only::Drawn),
                ],
            ]
            .into_iter()
            .flatten()
            .collect(),
        },
        Menu {
            name: "Edit",
            icon: IconName::Pencil,
            items: vec![
                command("Undo", "editor.undo"),
                command("Redo", "editor.redo"),
                sep(),
                // The system menu bar routes these to whatever has the keyboard, which is how a
                // text field outside the editor gets them; the drawn menu dispatches the
                // editor's own commands.
                os_action("Cut", ui::text_input::Cut, OsAction::Cut),
                os_action("Copy", ui::text_input::Copy, OsAction::Copy),
                os_action("Paste", ui::text_input::Paste, OsAction::Paste),
                os_action("Select All", ui::text_input::SelectAll, OsAction::SelectAll),
                command_only("Cut", "editor.cut", Only::Drawn),
                command_only("Copy", "editor.copy", Only::Drawn),
                command_only("Paste", "editor.paste", Only::Drawn),
                command_only("Select All", "editor.selectAll", Only::Drawn),
                sep(),
                command("Find", "workbench.showFind"),
                command("Find and Replace", "workbench.showFindReplace"),
                command("Toggle Comment", "editor.toggleComment"),
                command("Quick Fix", "editor.quickFix"),
                command("Trigger Parameter Hints", "editor.triggerParameterHints"),
                command("Show Hover", "editor.showHover"),
                sep(),
                command("Duplicate Line", "editor.copyLineDown"),
                command("Delete Line", "editor.deleteLine"),
                command("Move Line Up", "editor.moveLineUp"),
                command("Move Line Down", "editor.moveLineDown"),
                command("Format Document", "editor.formatDocument"),
                command("Format Selection", "editor.formatSelection"),
            ],
        },
        Menu {
            name: "View",
            icon: IconName::Eye,
            items: [
                vec![
                    command("Command Palette…", "workbench.commandPalette"),
                    sep(),
                    command("Toggle Sidebar", "workbench.toggleSidebar"),
                    command("Toggle Terminal", "view.toggleTerminal"),
                ],
                agent_items(vec![command("Toggle Session Details", "workbench.toggleDock")]),
                vec![
                    command("Toggle Maximized Pane", "workbench.togglePaneMaximize"),
                    sep(),
                    command("Global Search", "workbench.showGlobalSearch"),
                    command("Problems", "workbench.toggleDiagnostics"),
                    command("Outline", "workbench.showOutline"),
                    sep(),
                    command("File Explorer", "view.showFiles"),
                    command("Source Control", "view.showGit"),
                    command("GitHub", "view.showPullRequests"),
                ],
                agent_items(vec![command("Agents", "ai.showAgentSessions")]),
                vec![
                    command("Run and Debug", "view.showRunAndDebug"),
                    sep(),
                    command("Split Editor Right", "workbench.splitEditorRight"),
                    command("Split Editor Down", "workbench.splitEditorDown"),
                    command("Toggle Minimap", "workbench.toggleMinimap"),
                    command("Toggle Word Wrap", "editor.toggleWordWrap"),
                    command("Toggle Line Numbers", "editor.toggleLineNumbers"),
                    command("Toggle Render Whitespace", "editor.toggleRenderWhitespace"),
                    sep(),
                    command("Zoom In", "workbench.zoomIn"),
                    command("Zoom Out", "workbench.zoomOut"),
                    command("Reset Zoom", "workbench.zoomReset"),
                    sep(),
                    command("Color Theme…", "preferences.colorTheme"),
                    command("Icon Theme…", "preferences.iconTheme"),
                    sep(),
                    command_only("Enter Full Screen", "window.toggleFullscreen", Only::Mac),
                ],
            ]
            .into_iter()
            .flatten()
            .collect(),
        },
        Menu {
            name: "Go",
            icon: IconName::ArrowRight,
            items: vec![
                command("Quick Open…", "file.quickOpen"),
                sep(),
                command("Go Back", "navigation.goBack"),
                command("Go Forward", "navigation.goForward"),
                sep(),
                command("Go to Definition", "editor.goToDefinition"),
                command("Go to Implementation", "editor.goToImplementation"),
                command("Go to Type Definition", "editor.goToTypeDefinition"),
                command("Go to References", "editor.goToReferences"),
                command("Rename Symbol", "editor.renameSymbol"),
                sep(),
                command("Toggle Bookmark", "editor.toggleBookmark"),
                command("Next Bookmark", "bookmarks.next"),
                command("Previous Bookmark", "bookmarks.previous"),
                command("Show Bookmarks…", "bookmarks.show"),
                sep(),
                command("Show Next Tab", "workbench.nextTab"),
                command("Show Previous Tab", "workbench.previousTab"),
            ],
        },
        Menu {
            name: "Terminal",
            icon: IconName::TerminalWindow,
            items: vec![
                command("New Terminal", "terminal.new"),
                command("Split Terminal Right", "terminal.split"),
                command("Split Terminal Down", "terminal.splitDown"),
                command("Close Terminal", "terminal.close"),
                sep(),
                command("Toggle Terminal", "view.toggleTerminal"),
            ],
        },
        Menu {
            name: "Run",
            icon: IconName::Play,
            items: vec![
                command("Start Debugging", "debug.start"),
                command("Stop Debugging", "debug.stop"),
                command("Restart Debugging", "debug.restart"),
                command("Toggle Breakpoint", "debug.toggleBreakpoint"),
                sep(),
                command("Run and Debug", "view.showRunAndDebug"),
                command("Run Script or Task…", "run.showActions"),
            ],
        },
        Menu {
            name: "Agent",
            icon: IconName::Sparkle,
            items: agent_items(vec![
                command("New Agent", "workbench.agentLauncher"),
                command("Inline Edit", "editor.inlineEdit"),
                command("Skills", "ai.openSkills"),
                command("Memory", "ai.openMemory"),
            ]),
        },
        Menu {
            name: "Tools",
            icon: IconName::Wrench,
            items: vec![
                command("Docker…", "workbench.showDocker"),
                command("Extensions", "view.showIntegrations"),
                sep(),
                command("Keyboard Shortcuts", "workbench.openKeyboardShortcuts"),
                // macOS keeps Settings in the app menu.
                command_only("Preferences", "workbench.openSettings", Only::Drawn),
            ],
        },
        Menu {
            name: "Window",
            icon: IconName::WindowExpand,
            items: vec![
                command("Minimize", "window.minimize"),
                command_only("Zoom", "window.maximize", Only::Mac),
                command_only("Maximize", "window.maximize", Only::Drawn),
                sep(),
                action("Show Previous Window Tab", ShowPreviousWindowTab, Only::Mac),
                action("Show Next Window Tab", ShowNextWindowTab, Only::Mac),
                action("Move Tab to New Window", MoveTabToNewWindow, Only::Mac),
                action("Merge All Windows", MergeAllWindows, Only::Mac),
                action("Show All Tabs", ShowAllWindowTabs, Only::Mac),
                sep(),
                command_only("Toggle Menu Bar", "view.toggleCompactMenuBar", Only::Drawn),
                command_only("Toggle Fullscreen", "window.toggleFullscreen", Only::Drawn),
            ],
        },
        Menu {
            name: "Help",
            icon: IconName::Question,
            items: vec![
                command("Documentation", "help.documentation"),
                command("What's New", "help.showWhatsNew"),
                command("Changelog", "help.changelog"),
                sep(),
                command("Send Feedback…", "help.sendProductFeedback"),
                command("Report a Bug…", "help.reportBug"),
                command("Request a Feature…", "help.requestFeature"),
                sep(),
                command("Check for Updates", "app.checkForUpdates"),
                command("Install Shell Command", "cli.installTerminalCommand"),
            ],
        },
    ]
}

/// The menus for one kind of bar, with the items the other kind owns taken out and the
/// separators that go with them. Items whose command this build does not register are left out,
/// so a menu never draws a row that does nothing.
pub(crate) fn menus_for(only: Only, cx: &App) -> Vec<Menu> {
    let registry = cx.try_global::<keymap::CommandRegistry>();
    let mut out = Vec::new();
    for menu in menus(cx) {
        let mut items: Vec<Option<Item>> = Vec::new();
        for entry in menu.items {
            let Some(entry) = entry else {
                if items.last().is_some_and(Option::is_some) {
                    items.push(None);
                }
                continue;
            };
            if entry.only != Only::Everywhere && entry.only != only {
                continue;
            }
            if let (Run::Command(id), Some(registry)) = (&entry.run, registry) {
                if registry.action(id).is_none() {
                    continue;
                }
            }
            items.push(Some(entry));
        }
        if items.last().is_some_and(Option::is_none) {
            items.pop();
        }
        if items.is_empty() {
            continue;
        }
        out.push(Menu { name: menu.name, icon: menu.icon, items });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every item names a command the catalog knows, so its title, its palette row and its menu
    /// row are the same fact. The few actions with no command id are the platform's own.
    #[test]
    fn every_menu_command_is_in_the_catalog() {
        gpui::TestAppContext::single().update(|cx| {
            settings::init(cx, settings::Settings::default(), None);
            let missing: Vec<&str> = menus(cx)
                .iter()
                .flat_map(|menu| menu.items.iter().flatten())
                .filter_map(|item| match item.run {
                    Run::Command(id) => keymap::command(id).is_none().then_some(id),
                    Run::Action(_) => None,
                })
                .collect();
            assert!(missing.is_empty(), "not in assets/keymaps/commands.json: {missing:?}");
        });
    }

    /// Nothing is listed twice inside one menu.
    #[test]
    fn a_menu_lists_each_command_once() {
        gpui::TestAppContext::single().update(|cx| {
            settings::init(cx, settings::Settings::default(), None);
            for menu in menus(cx) {
                let mut seen: Vec<(&str, Only)> = Vec::new();
                for item in menu.items.iter().flatten() {
                    let Run::Command(id) = item.run else { continue };
                    assert!(!seen.contains(&(id, item.only)), "{} lists {id} twice", menu.name);
                    seen.push((id, item.only));
                }
            }
        });
    }

    /// With AI off the bar has no agent item, as the palette has no agent command.
    #[test]
    fn ai_off_takes_the_agent_items_out() {
        gpui::TestAppContext::single().update(|cx| {
            let mut settings = settings::Settings::default();
            settings.core_features.ai_chat = false;
            settings::init(cx, settings, None);
            let ids: Vec<&str> = menus(cx)
                .iter()
                .flat_map(|menu| menu.items.iter().flatten())
                .filter_map(|item| match item.run {
                    Run::Command(id) => Some(id),
                    Run::Action(_) => None,
                })
                .collect();
            assert!(!ids.iter().any(|id| crate::commands::is_agent_command(id)), "{ids:?}");
            // An empty menu is dropped before it is drawn, so the Agent menu does not show.
            assert!(menus(cx).iter().all(|menu| menu.name != "Agent" || menu.items.is_empty()));
            assert!(menus_for(Only::Mac, cx).iter().all(|menu| menu.name != "Agent"));
        });
    }
}
