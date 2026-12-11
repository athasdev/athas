//! The macOS menu bar (`src-tauri/src/menu.rs`): the "Athas" menu the system owns, then the menu
//! tree every platform shares (`menu_model.rs`). An item whose command this build does not
//! register is left out, and the system draws each shortcut from the action's own binding.

use gpui::{App, Menu, MenuItem, SystemMenuType};
use ui::OpenOutbound;

use crate::menu_model::{Only, Run};
use crate::*;

pub(crate) const DOCS_URL: &str = "https://athas.dev/docs";
pub(crate) const CHANGELOG_URL: &str = "https://athas.dev/changelog";
pub(crate) const BUG_URL: &str = "https://github.com/athasdev/athas/issues/new?template=01-bug.yml";
pub(crate) const FEATURE_URL: &str = "https://github.com/athasdev/athas/discussions/new?category=ideas";

/// A menu item for an action another crate registers (the platform crate depends on this one),
/// left out when that crate is not linked, as in headless snapshots.
fn named_item(cx: &App, label: &'static str, action: &str) -> Option<MenuItem> {
    cx.build_action(action, None).ok().map(|action| MenuItem::Action {
        name: label.into(),
        action,
        os_action: None,
        checked: false,
        disabled: false,
    })
}

pub fn app_menus(cx: &App) -> Vec<Menu> {
    let platform_items: Vec<MenuItem> = [
        named_item(cx, "Check for Updates…", "platform::CheckForUpdates"),
        named_item(cx, "Install Shell Command", "platform::InstallCliCommand"),
    ]
    .into_iter()
    .flatten()
    .collect();
    // The app menu is the system's own: Services and Quit belong to macOS, not to the tree every
    // platform shares.
    let athas = Menu::new("Athas").items(platform_items.into_iter().chain([
        MenuItem::separator(),
        MenuItem::action("Settings…", OpenSettings),
        MenuItem::action("Color Theme…", SelectTheme),
        MenuItem::action("Icon Theme…", SelectIconTheme),
        MenuItem::action("Extensions", ShowExtensions),
        MenuItem::separator(),
        MenuItem::os_submenu("Services", SystemMenuType::Services),
        MenuItem::separator(),
        MenuItem::action("Quit Athas", Quit),
    ]));
    std::iter::once(athas).chain(menu_model::menus_for(Only::Mac, cx).into_iter().map(|menu| shared_menu(menu, cx))).collect()
}

/// One menu of the shared tree as the system menu bar draws it. The system takes the shortcut
/// from the action's own binding, so nothing here names a key.
fn shared_menu(menu: menu_model::Menu, cx: &App) -> Menu {
    let items: Vec<MenuItem> = menu
        .items
        .into_iter()
        .filter_map(|item| {
            let Some(item) = item else { return Some(MenuItem::separator()) };
            let action = match item.run {
                Run::Command(id) => cx.try_global::<keymap::CommandRegistry>()?.action(id)?,
                Run::Action(action) => action,
            };
            Some(MenuItem::Action { name: item.label.into(), action, os_action: item.os, checked: false, disabled: false })
        })
        .collect();
    Menu::new(menu.name).items(items)
}

/// What the menu bar was last built for, so a settings write that leaves `coreFeatures.aiChat`
/// alone does not rebuild the native menus under the user.
#[derive(Default)]
struct MenusBuiltFor(Option<bool>);

impl gpui::Global for MenusBuiltFor {}

/// Rebuilds the menu bar when AI goes on or off: the File menu's items depend on it.
pub fn settings_changed(cx: &mut App) {
    let ai = menu_model::ai_on(cx);
    if cx.default_global::<MenusBuiltFor>().0 == Some(ai) {
        return;
    }
    cx.global_mut::<MenusBuiltFor>().0 = Some(ai);
    cx.set_menus(app_menus(cx));
}

/// Sets the menu bar and the help actions, which open pages in the browser.
pub fn init(cx: &mut App) {
    cx.on_action(|_: &OpenDocs, cx| cx.open_outbound(DOCS_URL));
    cx.on_action(|_: &OpenChangelog, cx| cx.open_outbound(CHANGELOG_URL));
    cx.on_action(|_: &ReportBug, cx| cx.open_outbound(BUG_URL));
    cx.on_action(|_: &RequestFeature, cx| cx.open_outbound(FEATURE_URL));
    keymap::register(cx, "help.requestFeature", RequestFeature);
    settings_changed(cx);
    cx.set_dock_menu(vec![MenuItem::action("New Window", NewWindow)]);
}
