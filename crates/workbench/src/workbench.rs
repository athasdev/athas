//! The Athas workbench: one window with the activity bar, the sidebar of projects and sessions,
//! the centre (a session, or a project's classic view) and the dock of session tools.

mod activity_bar;
mod agent_hooks;
mod pages;
pub mod agent_usage;
mod centre;
mod centre_views;
mod project_hub;
mod claude_ide_hooks;
#[cfg(not(target_family = "wasm"))]
mod collaboration_hooks;
mod close_guard;
mod command_surface;
mod commands;
mod detached;
mod extension_contributions;
mod menu_model;
mod menus;
mod agent_commands;
mod bookmark_commands;
mod bookmark_picker;
mod more_commands;
mod navigation;
mod dock;
#[cfg(not(target_family = "wasm"))]
// The session browser's controls wait for the browser tab to take the session's servers.
#[allow(dead_code)]
mod session_browser;
mod session_history;
mod session_folders;
mod shortcuts_dialog;
mod folder_picker;
mod git_commands;
mod project_icon;
mod project_picker;
mod remote_projects;
mod sidebar;
mod title;
mod window_menu;
mod windows;

pub use close_guard::CloseIntent;
pub use detached::{
    DetachedContent, DetachedSession, DetachedWindow, NewExtensionsWindow, NewSettingsWindow, NewTerminalWindow,
    detached_traffic_lights, open_detached, recall_session, session_is_detached, set_detached_opener,
};
#[cfg(target_family = "wasm")]
pub use remote_projects::{WebBackend, set_web_backend};
pub use project_picker::ProjectPickerStep;

/// Where a workbench window wants its macOS window buttons, for the platform crate that opens it.
pub fn workbench_traffic_lights() -> gpui::Point<gpui::Pixels> {
    ui::metrics::workbench_traffic_lights()
}
pub use windows::{
    MergeAllWindows, MoveTabToNewWindow, NewWindow, NewWindowRequest, NewWindowTab, ShowAllWindowTabs,
    ShowNextWindowTab, ShowPreviousWindowTab, TABBING_IDENTIFIER, WindowLabel, WindowSetup, WindowTab,
    front_window, open_window, set_front_window, set_toast_window, set_window_opener, strip_shown, window_tabs,
};

use std::{cell::Cell, collections::HashMap, path::PathBuf, rc::Rc};

use file_tree::{FileTree, FileTreeEvent};
use git_panel::{GitPanel, GitPanelEvent};
use ui::scale::px;
use gpui::{
    Anchor, AnyView, App, Bounds, ClipboardItem, Context, DismissEvent, Entity, EventEmitter,
    FocusHandle, Focusable, MouseButton, MouseMoveEvent, PathPromptOptions, Pixels,
    Point, SharedString, Subscription, Window, WindowAppearance, actions, div, prelude::*,
};
use terminal_view::{TerminalPanel, TerminalPanelEvent};
use theme::{ActiveTheme, Appearance};
use ui::{MenuEntry, MenuItem, OpenMenu, metrics, typography};
use workspace::{ProjectId, SessionId, SidebarView, StateStore, TabItem, WorkspaceState};

actions!(
    workbench,
    [
        ToggleSidebar,
        ToggleTerminal,
        NewSession,
        NewSessionFolder,
        OpenProject,
        OpenRemote,
        CloseTab,
        ShowGlobalSearch,
        QuickOpen,
        CommandPalette,
        OpenSettings,
        SelectTheme,
        ShowAgents,
        ShowFiles,
        ShowSourceControl,
        ShowGitHub,
        ToggleMaximize,
        CloseProject,
        RemoveProject,
        ShowShortcuts,
        NewChat,
        NextTab,
        PreviousTab,
        ToggleDock,
        MinimizeWindow,
        ZoomWindow,
        ToggleFullscreen,
        OpenDocker,
        OpenDocs,
        OpenChangelog,
        ReportBug,
        RequestFeature,
        ClearNotifications,
        ShowRunActions,
        ReopenClosedTab,
        CloseAllTabs,
        ShowLocalHistory,
        SplitRight,
        SplitDown,
        ShowExtensions,
        ShowDebugger,
        DebugStart,
        DebugStop,
        DebugRestart,
        ToggleBreakpoint,
        SaveAll,
        ShowProblems,
        ShowOutline,
        ShowSessionHistory,
        NewAthasAgentSession,
        SendFeedback,
        ToggleAccountMenu,
        ShowSkills,
        ShowMemory,
        Quit,
        ShowProjectPicker,
        NewProject,
        CloseWindow,
        SwitchToTab1,
        SwitchToTab2,
        SwitchToTab3,
        SwitchToTab4,
        SwitchToTab5,
        SwitchToTab6,
        SwitchToTab7,
        SwitchToTab8,
        SwitchToTab9,
    ]
);

/// The agent new sessions start with until agents are configurable.
pub const DEFAULT_AGENT: &str = "claude-code";

/// The Athas command each workbench action implements, by the web workbench's command id, so
/// default bindings, presets and user bindings apply to them.
const COMMANDS: fn(&mut App) = |cx| {
    keymap::register(cx, "workbench.newTab", NewSession);
    keymap::register(cx, "workbench.agentLauncher", NewSession);
    keymap::register(cx, "agent.newChat", NewChat);
    keymap::register(cx, "agent.newSessionFolder", NewSessionFolder);
    keymap::register(cx, "ai.showAgentSessions", ShowAgents);
    keymap::register(cx, "workbench.toggleSidebar", ToggleSidebar);
    keymap::register(cx, "workbench.toggleTerminal", ToggleTerminal);
    keymap::register(cx, "view.toggleTerminal", ToggleTerminal);
    keymap::register(cx, "workbench.toggleTerminalAlt", ToggleTerminal);
    keymap::register(cx, "ai.toggleSessionPanel", ToggleDock);
    keymap::register(cx, "workbench.showFileExplorer", ShowFiles);
    keymap::register(cx, "view.showFiles", ShowFiles);
    keymap::register(cx, "workbench.showSourceControl", ShowSourceControl);
    keymap::register(cx, "view.showGit", ShowSourceControl);
    keymap::register(cx, "workbench.showGitHub", ShowGitHub);
    keymap::register(cx, "workbench.togglePaneMaximize", ToggleMaximize);
    keymap::register(cx, "workbench.commandPalette", CommandPalette);
    keymap::register(cx, "file.quickOpen", QuickOpen);
    keymap::register(cx, "workbench.showGlobalSearch", ShowGlobalSearch);
    keymap::register(cx, "file.openFolder", OpenProject);
    keymap::register(cx, "file.open", ShowProjectPicker);
    keymap::register(cx, "workbench.closeWindow", CloseWindow);
    keymap::register(cx, "workbench.newWindow", NewWindow);
    keymap::register(cx, "workbench.switchToTab1", SwitchToTab1);
    keymap::register(cx, "workbench.switchToTab2", SwitchToTab2);
    keymap::register(cx, "workbench.switchToTab3", SwitchToTab3);
    keymap::register(cx, "workbench.switchToTab4", SwitchToTab4);
    keymap::register(cx, "workbench.switchToTab5", SwitchToTab5);
    keymap::register(cx, "workbench.switchToTab6", SwitchToTab6);
    keymap::register(cx, "workbench.switchToTab7", SwitchToTab7);
    keymap::register(cx, "workbench.switchToTab8", SwitchToTab8);
    keymap::register(cx, "workbench.switchToTab9", SwitchToTab9);
    keymap::register(cx, "remote.connect", OpenRemote);
    keymap::register(cx, "project.close", CloseProject);
    keymap::register(cx, "project.remove", RemoveProject);
    keymap::register(cx, "help.shortcuts", ShowShortcuts);
    keymap::register(cx, "file.close", CloseTab);
    keymap::register(cx, "file.reopenClosed", ReopenClosedTab);
    keymap::register(cx, "file.closeAll", CloseAllTabs);
    keymap::register(cx, "file.localHistory", ShowLocalHistory);
    keymap::register(cx, "workbench.toggleDiagnostics", ShowProblems);
    keymap::register(cx, "workbench.showOutline", ShowOutline);
    keymap::register(cx, "ai.searchHistory", ShowSessionHistory);
    keymap::register(cx, "workbench.hostedAgent", NewAthasAgentSession);
    keymap::register(cx, "help.sendProductFeedback", SendFeedback);
    keymap::register(cx, "workbench.showDebugger", ShowDebugger);
    keymap::register(cx, "view.showRunAndDebug", ShowDebugger);
    keymap::register(cx, "debug.start", DebugStart);
    keymap::register(cx, "debug.stop", DebugStop);
    keymap::register(cx, "debug.restart", DebugRestart);
    keymap::register(cx, "debug.toggleBreakpoint", ToggleBreakpoint);
    keymap::register(cx, "file.saveAll", SaveAll);
    keymap::register(cx, "view.showIntegrations", ShowExtensions);
    keymap::register(cx, "ai.openCustomize", ShowExtensions);
    keymap::register(cx, "workbench.splitEditorRight", SplitRight);
    keymap::register(cx, "workbench.splitEditorDown", SplitDown);
    keymap::register(cx, "workbench.nextTab", NextTab);
    keymap::register(cx, "workbench.nextTabCtrlTab", NextTab);
    keymap::register(cx, "workbench.nextTabAlt", NextTab);
    keymap::register(cx, "workbench.previousTab", PreviousTab);
    keymap::register(cx, "workbench.previousTabCtrlTab", PreviousTab);
    keymap::register(cx, "workbench.previousTabAlt", PreviousTab);
    keymap::register(cx, "workbench.openSettings", OpenSettings);
    keymap::register(cx, "workbench.showThemeSelector", SelectTheme);
    keymap::register(cx, "preferences.colorTheme", SelectTheme);
    keymap::register(cx, "window.minimize", MinimizeWindow);
    keymap::register(cx, "window.minimize.mac", MinimizeWindow);
    keymap::register(cx, "window.maximize", ZoomWindow);
    keymap::register(cx, "window.toggleMaximize", ZoomWindow);
    keymap::register(cx, "window.toggleFullscreen", ToggleFullscreen);
    keymap::register(cx, "window.toggleFullscreenMac", ToggleFullscreen);
    keymap::register(cx, "workbench.showProjectSearch", ShowGlobalSearch);
    keymap::register(cx, "workbench.openGlobalSearchInTab", ShowGlobalSearch);
    keymap::register(cx, "docker.open", OpenDocker);
    keymap::register(cx, "window.quit", Quit);
    detached::register(cx);
    keymap::register(cx, "run.showActions", ShowRunActions);
    keymap::register(cx, "notifications.clear", ClearNotifications);
    keymap::register(cx, "help.documentation", OpenDocs);
    keymap::register(cx, "help.changelog", OpenChangelog);
    keymap::register(cx, "help.reportBug", ReportBug);
    keymap::register(cx, "ai.reviewPendingAgentChanges", agent_ui::review::ReviewAgentChanges);
    keymap::register(cx, "ai.openSkills", ShowSkills);
    keymap::register(cx, "ai.openMemory", ShowMemory);
    keymap::register(cx, "editor.inlineEdit", editor::InlineEdit);
};

/// Where browser tabs report their frames.
fn browser_frame_tracker() -> Option<impl IntoElement> {
    Some(browser_view::frame_tracker())
}

/// Registers the workbench's commands and binds the keys the settings ask for.
pub fn init(cx: &mut App) {
    cx.intercept_keystrokes(|event, window, cx| {
        if event.keystroke.key == "escape" && cx.stop_active_drag(window) {
            cx.stop_propagation();
        }
    }).detach();
    cx.set_global(onboarding::AppearanceChoices(settings_ui::theme_choices));
    agent_ui::init(cx);
    browser_view::init(cx);
    #[cfg(not(target_arch = "wasm32"))]
    wsl::init(cx);
    #[cfg(not(target_family = "wasm"))]
    crate::remote_projects::register_remote_search();
    terminal_view::init(cx);
    editor::init(cx);
    agent_hooks::init(cx);
    extension_contributions::init(cx);
    claude_ide_hooks::init(cx);
    COMMANDS(cx);
    #[cfg(debug_assertions)]
    cx.defer(|cx| {
        let undescribed = keymap::undescribed_commands(cx);
        if !undescribed.is_empty() {
            eprintln!("commands: no assets/keymaps/commands.json entry for {undescribed:?}");
        }
    });
    more_commands::register(cx);
    bookmark_commands::register(cx);
    agent_commands::register(cx);
    git_commands::register(cx);
    // One account lookup for every avatar in the app: commits, the team, GitHub and the activity
    // bar all ask `ui::avatar` who this is.
    ui::avatar::set_account_lookup(cx, |cx| {
        let store = account::AccountStore::global(cx)?;
        let user = store.read(cx).user()?.clone();
        Some(ui::avatar::AccountIdentity {
            user_id: user.id,
            name: user.name.unwrap_or_default(),
            email: user.email,
            avatar_url: user.avatar_url,
            github_login: user.github_username,
        })
    });
    editor::set_author_avatar_lookup(cx, git_diff::avatar::author_avatar);
    remote_projects::init(cx);
    lsp_client::init(cx);
    palette::init(cx);
    file_tree::on_watched_changes(cx, |root, changes, cx| {
        palette::index_files_changed(root, &changes.paths, changes.rescan, cx);
        search_panel::index_files_changed(root, &changes.paths, changes.rescan, cx);
        workbench_api::touch_repository(root, cx);
    });
    cx.on_action(|_: &Quit, cx| cx.quit());
    menus::init(cx);
    reload_keymap(cx);
    // The keybinding editor rewrote `keymap.json`: bind the keys again.
    cx.observe_global::<keymap::UserKeymapRevision>(reload_keymap).detach();
}

/// Binds every key again: the shared controls' keys, then the commands' keys in effect for the
/// keybinding preset and the user's own bindings.
pub fn reload_keymap(cx: &mut App) {
    // Registering a crate's binder binds its keys straight away, so register before clearing:
    // `rebind_all` is then the only pass that binds, and no key ends up bound twice.
    ui::init(cx);
    palette::init(cx);
    cx.clear_key_bindings();
    ui::rebind_all(cx);
    let preset = cx
        .try_global::<settings::SettingsStore>()
        .map(|_| settings::get(cx).keybinding_preset.clone())
        .unwrap_or_else(|| "none".into());
    #[cfg(not(target_family = "wasm"))]
    let user = keymap::load_user_bindings(keymap::user_bindings_path().as_ref());
    #[cfg(target_family = "wasm")]
    let user = Vec::new();
    keymap::bind(cx, &preset, &user);
}

/// Applies the theme the settings ask for: the light or dark one of the system's appearance
/// while syncing with the system, otherwise the chosen theme.
pub fn apply_theme(appearance: Appearance, cx: &mut App) {
    sync_glass(cx);
    let settings = settings::get(cx);
    let id = if settings.sync_system_theme {
        match appearance {
            Appearance::Dark => settings.auto_theme_dark.clone(),
            Appearance::Light => settings.auto_theme_light.clone(),
        }
    } else {
        settings.theme.clone()
    };
    let accent = settings.system_accent_color && cfg!(target_os = "macos");
    // The accent follows the picked theme's appearance, so it is built for that one.
    let target = theme::registry(cx).get(&id).map_or(appearance, |theme| theme.appearance);
    // Includes the themes installed extensions contribute.
    extensions::init_theme(cx, Some(&id), target, accent);
}

/// Glass as the settings and the system ask for it: the Interface Style setting, unless the
/// system asks to reduce transparency, on macOS. True when it changed.
///
/// Windows has the material too, but its acrylic is what brought older integrated graphics
/// down every launch after the first (#854), so it stays opaque there.
pub fn sync_glass(cx: &mut App) -> bool {
    let requested = cx.try_global::<settings::SettingsStore>().is_some_and(|_| settings::get(cx).window_transparency);
    let on = requested && cfg!(target_os = "macos") && !theme::accessibility(cx).reduce_transparency;
    theme::set_glass(cx, on)
}

/// The window's material: the desktop blurred through it with glass on, else opaque.
pub fn background_appearance(cx: &App) -> gpui::WindowBackgroundAppearance {
    if theme::glass(cx) { gpui::WindowBackgroundAppearance::Blurred } else { gpui::WindowBackgroundAppearance::Opaque }
}

/// Gives every open window the material glass asks for, after glass turned on or off.
fn sync_window_materials(cx: &mut App) {
    cx.defer(|cx| {
        let appearance = background_appearance(cx);
        for handle in cx.windows() {
            if let Some(workbench) = handle.downcast::<Workbench>() {
                workbench.update(cx, |_, window, _| window.set_background_appearance(appearance)).ok();
            } else if let Some(detached) = handle.downcast::<crate::detached::DetachedWindow>() {
                detached.update(cx, |this, window, cx| window.set_background_appearance(this.background(cx))).ok();
            }
        }
        cx.refresh_windows();
    });
}

pub fn apply_ui_settings(cx: &mut App) {
    let Some(settings) = cx.try_global::<settings::SettingsStore>().map(|_| settings::get(cx)) else { return };
    let family = settings.ui_font_family.trim();
    let zoom = ui::scale::from_setting(settings.zoom_level);
    let ui = typography::UiTypography {
        family: if family.is_empty() { typography::UI_FONT.into() } else { SharedString::from(family.to_string()) },
        size: settings.ui_font_size.clamp(10., 24.) as f32,
    };
    typography::set_ui(cx, ui);
    ui::scale::set_zoom(zoom, cx);
}

/// Follows the window's light or dark appearance with the Athas theme.
pub fn appearance_of(appearance: WindowAppearance) -> Appearance {
    match appearance {
        WindowAppearance::Dark | WindowAppearance::VibrantDark => Appearance::Dark,
        WindowAppearance::Light | WindowAppearance::VibrantLight => Appearance::Light,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Platform {
    Mac,
    Windows,
    Linux,
    Web,
}

impl Platform {
    pub fn current() -> Self {
        if cfg!(target_family = "wasm") {
            Platform::Web
        } else if cfg!(target_os = "macos") {
            Platform::Mac
        } else if cfg!(target_os = "windows") {
            Platform::Windows
        } else {
            Platform::Linux
        }
    }

    /// The window controls share the top row of panes (the macOS traffic lights).
    pub fn has_traffic_lights(self) -> bool {
        self == Platform::Mac
    }

    pub fn shortcut(self, mac: &'static str, other: &'static str) -> &'static str {
        if matches!(self, Platform::Mac | Platform::Web) { mac } else { other }
    }
}

/// How long the workspace state waits for the changes to stop before it is written.
const SAVE_DEBOUNCE: std::time::Duration = std::time::Duration::from_millis(400);

/// What a session's menu says when it has done something quietly: copied, exported. It goes in
/// the Athas history like any other notice, so a toast that was missed is still somewhere.
fn session_notice(cx: &mut App, message: &'static str, description: Option<SharedString>) {
    notifications::notify(cx, notifications::NotificationKind::Success, notifications::NotificationCategory::Athas, message, description, None);
}

/// The file an exported conversation is offered as: the session's title, with everything a file
/// name cannot hold replaced, and `.md` on the end. A session with no title of its own falls back
/// to a plain name rather than offering a file called `.md`.
fn export_file_name(title: &str) -> String {
    let stem: String = title
        .chars()
        .map(|character| if character.is_alphanumeric() || matches!(character, ' ' | '-' | '_') { character } else { '-' })
        .collect();
    let stem = stem.trim().trim_matches('-').trim();
    if stem.is_empty() { "conversation.md".to_string() } else { format!("{stem}.md") }
}

#[derive(Clone, Copy, PartialEq)]
enum Drag {
    /// `start_width` is 0 from a shut sidebar; `last_width` is what a drag that shuts it leaves
    /// for the next time it opens.
    Sidebar { start_x: Pixels, start_width: f32, last_width: f32 },
    BottomPane { start_y: Pixels, start_height: f32 },
    Split { split: u64, horizontal: bool, start: Pixels, start_ratio: f32 },
}

pub struct Workbench {
    state: WorkspaceState,
    store: Option<Rc<dyn StateStore>>,
    focus_handle: FocusHandle,
    /// Held by the sidebar while it, or a view in it, has focus: its active row then reads
    /// `selected-emphasized` (`group-focus-within/sidebar-panel`).
    pub(crate) sidebar_focus: FocusHandle,
    /// Where the keyboard was before an overlay (a modal, the account menu) took it,
    /// so closing the overlay hands it back there instead of to the workbench itself.
    focus_before_overlay: Option<FocusHandle>,
    /// Puts the keyboard back in a surface when the view holding it stops being drawn.
    _focus_lost: Subscription,
    platform: Platform,
    open_menu: Option<OpenMenu>,
    drag: Option<Drag>,
    should_move_window: bool,
    /// Whether the sidebar floats over the centre (narrow windows).
    sidebar_overlay_open: bool,
    /// Where the floating title controls end, so a header under them makes room.
    title_leading_end: Rc<Cell<Pixels>>,
    /// The centre card's left and right edges in the last frame, where the title bar's tab
    /// strip starts and ends.
    centre_edges: Rc<Cell<(Pixels, Pixels)>>,
    /// Set while this frame draws the single editor group's tabs in the title bar.
    tabs_in_title: Cell<bool>,
    /// The tabs and actions `render_group` built for the title bar this frame.
    title_strip: std::cell::RefCell<Option<(gpui::AnyElement, gpui::AnyElement)>>,
    /// Where the title row's update control ends, so its menu hangs from that edge.
    title_trailing_end: Rc<Cell<Pixels>>,
    centre_maximized: bool,
    /// The sidebar's and the bottom pane's openness while they slide, 0 shut to 1 open. Toggling
    /// one flips the layout flag; these carry the pane there over a few frames.
    sidebar_motion: ui::Transition,
    /// The width the sidebar had when a drag shut it, kept while it slides away.
    sidebar_closing_width: Option<f32>,
    bottom_motion: ui::Transition,
    /// Switch between the light and dark theme with the system.
    pub follow_system_appearance: bool,
    file_tree: Option<(Entity<FileTree>, Subscription)>,
    settings_panel: Option<(Entity<settings_ui::SettingsView>, Vec<Subscription>)>,
    settings_open: bool,
    settings_motion: ui::Transition,
    settings_previous_focus: Option<FocusHandle>,
    /// Archived Sessions: what is ticked there.
    /// The Git panel, its events and the observer that publishes its repository
    /// (`workbench_api::git_repository`).
    git_panel: Option<(Entity<GitPanel>, [Subscription; 2])>,
    terminal: Option<(Entity<TerminalPanel>, Subscription)>,
    /// Terminals of the other open projects, kept running while another project is in front.
    parked_terminals: HashMap<Option<PathBuf>, (Entity<TerminalPanel>, Subscription)>,
    /// A floating view over the workbench: a picker or Settings.
    modal: Option<(AnyView, Subscription)>,
    /// UI extensions' sidebar views and dialogs on screen.
    extension_contributions: extension_contributions::ExtensionContributions,
    github_panel: Option<(Entity<github_panel::GitHubPanel>, Subscription)>,
    /// The views behind centre tabs, by tab key, kept while a tab shows them.
    centre_views: std::collections::HashMap<String, centre_views::CentreView>,
    /// Tabs whose view holds unsaved changes.
    dirty_tabs: std::collections::HashSet<String>,
    /// Toasts with a timer running to put them away.
    timed_toasts: std::collections::HashSet<SharedString>,
    /// The editor and terminal zoom last drawn, and the badge a change shows for a moment
    /// (`ZoomIndicator`).
    zoom_seen: (f32, f32),
    /// The zoom the window buttons were last placed for.
    traffic_lights_zoom: f32,
    zoom_badge: Option<(SharedString, gpui::Task<()>)>,
    /// Whether this version's What's New is unread, read once and cleared when it is shown.
    whats_new_unread: Option<bool>,
    /// The first-run welcome, shown in the centre until it is finished.
    onboarding: Option<(Entity<onboarding::OnboardingView>, Subscription)>,
    /// Each split's length along its axis, measured as it lays out, for resizing by ratio.
    split_sizes: Rc<std::cell::RefCell<std::collections::HashMap<u64, Pixels>>>,
    /// Focus of each split handle, so it takes arrow keys after a click or Tab.
    split_focus: std::cell::RefCell<HashMap<u64, FocusHandle>>,
    /// Lines to move to once a file's editor opens, by path: (line, column), 1-based.
    pending_lines: std::collections::HashMap<String, (u32, Option<u32>)>,
    /// Byte ranges to select in files once their editors exist (Claude Code's `openFile`).
    pending_file_selections: std::collections::HashMap<String, std::ops::Range<usize>>,
    /// Pane groups by when they were last focused, most recent first (followed files open there).
    group_history: Vec<u64>,
    /// The include filter Find in Folder hands the search view it opens.
    pending_search_include: Option<String>,
    debugger: Option<(Entity<debugger_ui::DebuggerView>, Subscription)>,
    diagnostics: Option<(Entity<diagnostics_panel::DiagnosticsPanel>, Subscription)>,
    references: Option<(Entity<diagnostics_panel::ReferencesView>, Subscription)>,
    _references_full_screen: Option<Subscription>,
    outline: Option<(Entity<outline_panel::OutlinePanel>, Subscription)>,
    /// The bar above each file tab's editor, by view key.
    pub(crate) breadcrumbs: std::collections::HashMap<String, Entity<outline_panel::breadcrumbs::Breadcrumbs>>,
    /// The editor actions at the end of that bar, made as the bar first draws.
    pub(crate) editor_status: Rc<std::cell::RefCell<std::collections::HashMap<String, Entity<editor::EditorStatusActions>>>>,
    /// Tab autocomplete's status item, at the end of each breadcrumb bar.
    pub(crate) completion_status: Entity<agent_ui::tab_completion::CompletionStatusItem>,
    /// Editors' language-server events, kept while the editors live.
    /// Per editor (by entity), dropped with its view in `sync_centre_views`.
    lsp_subscriptions: Vec<(gpui::EntityId, Subscription)>,
    pub(crate) session_panes: std::collections::HashMap<String, crate::dock::SessionPanes>,
    /// The session whose composer takes the keyboard once its view is in front: a session opened
    /// from anywhere but its own tab (the sidebar, a menu, Cmd-N). A view built for the group in
    /// front is focused as it is made, but a session that already has one -- an unused session
    /// started again, or one opened a second time -- is not.
    pub(crate) pending_session_focus: Option<SessionId>,
    sign_in_dismissed: bool,
    account_menu: Option<(Entity<account::AccountMenu>, Vec<Subscription>)>,
    /// Where and when a press outside closed the account menu: the press on its trigger closes it
    /// first, and the click after it must not open it again.
    account_menu_pressed: Option<(Point<Pixels>, web_time::Instant)>,
    /// The tab the GitHub page shows, which the sidebar's rows pick when they open it.
    pub(crate) github_page_section: github_panel::Section,
    /// The tab the Source Control page shows.
    pub(crate) git_page_section: git_panel::GitSection,
    /// What the next team session tab opens to do: a review or a hand-off.
    pending_team_send: Option<collaboration::SendTo>,
    /// Terminals on their way into an editor tab, by the tab's id: one dragged out of the bottom
    /// pane, or the command a new one runs.
    pending_terminals: HashMap<String, centre_views::PendingTerminal>,
    next_terminal_tab: u64,
    /// A close or quit waiting on answers about agents and unsaved files.
    close_guard: close_guard::CloseGuard,
    /// Tabs (or a project) waiting to close until their unsaved files are answered for.
    pending_tab_close: Option<close_guard::PendingTabClose>,
    folder_picker_requested: bool,
    /// What this window last told the other windows of its tab group it shows.
    window_label: Option<WindowLabel>,
    /// What the window last told the OS: unsaved changes, and the file in front.
    document_state: Option<(bool, Option<PathBuf>)>,
    window_tabs_preview: Option<Vec<WindowTab>>,
    /// The window tab strip's scroll, so its ends fade the way the centre's strip does.
    pub(crate) window_tab_scroll: gpui::ScrollHandle,
    /// Each tab strip's scroll, and the tab it last brought into view.
    tab_scrolls: std::cell::RefCell<std::collections::HashMap<u64, (gpui::ScrollHandle, Option<usize>)>>,
    /// The editor group that fills the centre on its own (`togglePaneFullscreen`).
    fullscreen_group: Option<u64>,
    /// The group a dragged tab is over, and where in it it would land.
    outgoing_drag: Option<(Option<u64>, TabItem)>,
    tab_hover: Option<(u64, usize, gpui::Task<()>)>,
    tab_drop_zone: Option<(u64, workspace::DropZone)>,
    /// The bottom pane fills the workbench (the terminal's full screen button).
    bottom_full_screen: bool,
    jump_list: navigation::JumpList,
    /// Help > Onboarding asked for the welcome over the centre, tabs or not.
    onboarding_reopened: bool,
    /// Opening a document from Settings should reveal the new tab.
    settings_yield_centre: bool,
    /// The git status the Files tool colors its rows with: the project's repository's shared
    /// store, once found.
    /// The services of the project in front (its file watcher), whichever tools are open.
    project_hub: Option<project_hub::ProjectHub>,
    /// The session whose sidebar row is being renamed, and its field.
    pub(crate) session_rename: Option<(SessionId, Entity<ui::TextInput>, Subscription, std::time::Instant)>,
    /// How many rows a project's session list shows past its first few, by project id (absent:
    /// the first few).
    pub(crate) expanded_session_lists: std::collections::HashMap<String, usize>,
    /// What the Sessions list is narrowed to, from the sidebar's Filter menu.
    pub(crate) session_filter: crate::sidebar::SessionFilter,
    /// The session folder whose row is being renamed, and its field.
    pub(crate) folder_rename: Option<(String, Entity<ui::TextInput>, Subscription, std::time::Instant)>,
    /// The folder a row is being held over, so it marks itself as where the drop would land.
    pub(crate) folder_drop: Option<String>,
    /// That same folder while it is shut, and the task that opens it if the row rests there: a
    /// folder opens under what is being dragged into it, as a spring-loaded folder does.
    pub(crate) folder_spring: Option<(String, gpui::Task<()>)>,
    /// The device whose row in the Devices panel is being renamed, and its field.
    #[cfg(not(target_family = "wasm"))]
    pub(crate) device_rename: Option<(String, Entity<ui::TextInput>, Subscription, std::time::Instant)>,
    /// The debounced write of the workspace state (`save_soon`).
    save_task: Option<gpui::Task<()>>,
}

impl Focusable for Workbench {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Workbench {
    /// Shows a tab of the Source Control panel by its name (`tags`, `branches`, ...), for
    /// headless snapshots.
    pub fn open_git_tab(&mut self, name: &str, cx: &mut Context<Self>) {
        if let Some((git, _)) = &self.git_panel {
            git.update(cx, |git, cx| git.open_tab(name, cx));
        }
    }

    pub fn new(store: Option<Rc<dyn StateStore>>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let state = store
            .as_ref()
            .and_then(|store| store.load())
            .and_then(|json| match WorkspaceState::from_json(&json) {
                Ok(state) => Some(state),
                Err(error) => {
                    eprintln!("workspace: could not restore state: {error:#}");
                    // The first change saves over the file: keep what could not be read (an older
                    // or newer build's state, a hand edit) instead of losing every project in it.
                    if let Some(store) = &store {
                        store.set_aside(&json);
                    }
                    None
                }
            })
            .unwrap_or_default();
        let (mut state, repaired) = repair_session_titles(state);
        state.restore_draft();
        let this = Self::with_state(state, store, window, cx);
        if repaired {
            this.save();
        }
        this
    }

    pub fn with_state(
        mut state: WorkspaceState,
        store: Option<Rc<dyn StateStore>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus_handle = cx.focus_handle();
        window.focus(&focus_handle, cx);
        let weak = cx.weak_entity();
        #[cfg(not(target_family = "wasm"))]
        collaboration_hooks::init(weak.clone(), cx);
        window.on_window_should_close(cx, move |window, cx| {
            weak.update(cx, |this, cx| this.should_close_window(window, cx)).unwrap_or(true)
        });
        // Another window of the tab group may have changed while this one was behind it.
        windows::set_front_window(window.window_handle().window_id(), cx);
        windows::set_toast_window(window.window_handle().window_id(), cx);
        window.set_background_appearance(background_appearance(cx));
        cx.observe_window_activation(window, |this, window, cx| {
            if window.is_window_active() {
                if theme::refresh_accessibility(cx) {
                    let appearance = if this.follow_system_appearance { appearance_of(window.appearance()) } else { cx.theme().appearance };
                    let glass_before = theme::glass(cx);
                    apply_theme(appearance, cx);
                    // Reduce transparency turned on or off in System Settings.
                    if theme::glass(cx) != glass_before {
                        sync_window_materials(cx);
                    }
                    cx.refresh_windows();
                }
                windows::set_front_window(window.window_handle().window_id(), cx);
                windows::set_toast_window(window.window_handle().window_id(), cx);
                #[cfg(not(target_family = "wasm"))]
                collaboration_hooks::init(cx.weak_entity(), cx);
            }
            cx.notify();
        })
        .detach();
        // Entering or leaving full screen moves the traffic lights, so the title row must re-lay out.
        cx.observe_window_bounds(window, |_, _, cx| cx.notify()).detach();
        cx.observe_window_appearance(window, |this, window, cx| {
            if !this.follow_system_appearance {
                return;
            }
            apply_theme(appearance_of(window.appearance()), cx);
            cx.refresh_windows();
        })
        .detach();
        let window_id = window.window_handle().window_id();
        let workbench = cx.weak_entity();
        cx.intercept_keystrokes(move |event, window, cx| {
            if window.window_handle().window_id() != window_id {
                return;
            }
            let modifiers = &event.keystroke.modifiers;
            let primary = if cfg!(target_os = "macos") { modifiers.platform && !modifiers.control } else { modifiers.control && !modifiers.platform };
            if !primary || !modifiers.alt || modifiers.shift {
                return;
            }
            let direction = match event.keystroke.key.as_str() {
                "left" => workspace::Direction::Left,
                "right" => workspace::Direction::Right,
                "up" => workspace::Direction::Up,
                "down" => workspace::Direction::Down,
                _ => return,
            };
            // Terminals keep these keys for their own split panes.
            if event.context_stack.iter().any(|context| context.contains("Terminal")) {
                return;
            }
            if workbench.update(cx, |this, cx| this.focus_adjacent_group(direction, window, cx)).unwrap_or(false) {
                cx.stop_propagation();
            }
        })
        .detach();
        cx.observe_global_in::<workbench_api::OpenRequests>(window, |this, window, cx| {
            this.handle_open_requests(window, cx);
        })
        .detach();
        // A panel that wants a command surface leaves the list here; the sidebar is too narrow
        // to hold one and the workbench owns the modal layer.
        cx.observe_global_in::<palette::PendingCommandLists>(window, |this, window, cx| {
            this.open_pending_command_lists(window, cx);
        })
        .detach();
        if let Some(account) = account::AccountStore::global(cx) {
            cx.observe(&account, |_, _, cx| cx.notify()).detach();
        }
        cx.observe_global::<notifications::Notifications>(|this, cx| {
            this.time_toasts(cx);
            cx.notify();
        })
        .detach();
        cx.observe_global_in::<settings::SettingsStore>(window, |this, window, cx| {
            let appearance = if this.follow_system_appearance {
                appearance_of(window.appearance())
            } else {
                cx.theme().appearance
            };
            let before = cx.theme().id.clone();
            let glass_before = theme::glass(cx);
            apply_theme(appearance, cx);
            if theme::glass(cx) != glass_before {
                sync_window_materials(cx);
            }
            apply_ui_settings(cx);
            if !this.tool_available(this.state.layout.sidebar_view, cx) {
                this.state.layout.sidebar_view = SidebarView::Files;
                this.save();
            }
            crate::menus::settings_changed(cx);
            let preset = settings::get(cx).keybinding_preset.clone();
            if cx.try_global::<keymap::ActiveKeymap>().is_some_and(|active| active.preset != preset) {
                reload_keymap(cx);
            }
            if cx.theme().id != before {
                cx.refresh_windows();
            }
            cx.notify();
        })
        .detach();
        apply_ui_settings(cx);
        Self::watch_closed_pull_requests(cx);
        #[cfg(not(target_family = "wasm"))]
        collaboration::device_list::watch(cx);
        Self::watch_hosted_browser_runs(cx);
        // Older layouts persisted Settings as a sidebar tool.
        if state.layout.sidebar_view == SidebarView::Settings {
            state.layout.sidebar_view = SidebarView::Agents;
        }
        let (sidebar_visible, bottom_visible) = (state.layout.sidebar_visible, state.layout.bottom_pane_visible);
        let mut this = Self {
            state,
            store,
            focus_handle,
            sidebar_focus: cx.focus_handle(),
            platform: Platform::current(),
            open_menu: None,
            drag: None,
            should_move_window: false,
            sidebar_overlay_open: false,
            title_leading_end: Rc::new(Cell::new(px(0.))),
            centre_edges: Rc::new(Cell::new((px(0.), px(0.)))),
            tabs_in_title: Cell::new(false),
            title_strip: Default::default(),
            title_trailing_end: Rc::new(Cell::new(px(0.))),
            centre_maximized: false,
            sidebar_motion: ui::Transition::new(sidebar_visible),
            sidebar_closing_width: None,
            bottom_motion: ui::Transition::new(bottom_visible),
            follow_system_appearance: true,
            file_tree: None,
            settings_panel: None,
            settings_open: false,
            settings_motion: ui::Transition::new(false),
            settings_previous_focus: None,
            git_panel: None,
            terminal: None,
            parked_terminals: HashMap::new(),
            modal: None,
            extension_contributions: Default::default(),
            github_panel: None,
            centre_views: Default::default(),
            dirty_tabs: Default::default(),
            timed_toasts: Default::default(),
            zoom_seen: (ui::scale::zoom(), settings::get(cx).terminal_font_size as f32),
            traffic_lights_zoom: ui::scale::zoom(),
            zoom_badge: None,
            whats_new_unread: None,
            onboarding: None,
            split_sizes: Default::default(),
            split_focus: Default::default(),
            pending_lines: Default::default(),
            pending_file_selections: Default::default(),
            group_history: Vec::new(),
            pending_search_include: None,
            debugger: None,
            diagnostics: None,
            references: None,
            outline: None,
            breadcrumbs: Default::default(),
            editor_status: Default::default(),
            completion_status: cx.new(agent_ui::tab_completion::CompletionStatusItem::new),
            lsp_subscriptions: Vec::new(),
            session_panes: Default::default(),
            pending_session_focus: None,
            account_menu: None,
            sign_in_dismissed: false,
            account_menu_pressed: None,
            github_page_section: github_panel::Section::PullRequests,
            git_page_section: git_panel::GitSection::History,
            pending_team_send: None,
            pending_terminals: HashMap::new(),
            next_terminal_tab: 0,
            close_guard: Default::default(),
            pending_tab_close: None,
            folder_picker_requested: false,
            window_label: None,
            document_state: None,
            window_tabs_preview: None,
            window_tab_scroll: gpui::ScrollHandle::new(),
            tab_scrolls: Default::default(),
            fullscreen_group: None,
            _references_full_screen: None,
            outgoing_drag: None,
            tab_hover: None,
            tab_drop_zone: None,
            bottom_full_screen: false,
            jump_list: Default::default(),
            onboarding_reopened: false,
            settings_yield_centre: false,
            project_hub: None,
            session_rename: None,
            expanded_session_lists: Default::default(),
            session_filter: Default::default(),
            folder_rename: None,
            folder_drop: None,
            folder_spring: None,
            #[cfg(not(target_family = "wasm"))]
            device_rename: None,
            save_task: None,
            focus_before_overlay: None,
            // Every key is bound in a surface's key context, so a window with nothing focused
            // answers no shortcut at all. When the view holding the keyboard stops being drawn
            // (a tab closes, a panel goes away), take it back right here.
            _focus_lost: cx.on_focus_lost(window, |this, window, cx| this.restore_focus(window, cx)),
        };
        // Settings had a tab of its own for a while, cloud agents a screen, and the chats a
        // History screen before quick open's Agents section took it over; a saved workspace may
        // still hold any of them. None has a view any more, so drop the tab rather than leave
        // one that draws nothing.
        this.state.close_resource("settings", "settings");
        this.state.close_resource_kind("cloud-runs");
        this.state.close_resource_kind("cloud-run");
        this.state.close_resource_kind("history");
        this.publish_projects(cx);
        this.observe_ui_extensions(window, cx);
        this
    }

    pub fn state(&self) -> &WorkspaceState {
        &self.state
    }

    /// Draws the window chrome of another platform, for previews.
    pub fn set_platform(&mut self, platform: Platform) {
        self.platform = platform;
    }

    /// The editor of the file tab in front.
    pub fn active_file_editor(&self) -> Option<Entity<editor::Editor>> {
        self.active_editor()
    }

    /// The Files tool's tree, once the sidebar has shown it.
    pub fn file_tree(&self) -> Option<Entity<FileTree>> {
        self.file_tree.as_ref().map(|(tree, _)| tree.clone())
    }

    /// Select project icon, for a project.
    pub fn show_project_icon_picker(&mut self, id: &ProjectId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(project) = self.state.project(id).cloned() else { return };
        let workbench = cx.weak_entity();
        let picker = cx.new(|cx| project_icon::ProjectIconPicker::new(workbench, project.id.clone(), project.path.clone(), project.custom_icon.clone(), window, cx));
        self.open_modal(picker, window, cx);
    }

    /// Changes the workspace, saves it and redraws.
    fn update_state(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut WorkspaceState)) {
        self.capture_editor_views(cx);
        let front = self.state.focused_tabs().map(|tabs| (tabs.active, tabs.tabs.len()));
        let draft_before = self.state.session_draft().is_some();
        let front_file = |state: &WorkspaceState| match state.focused_tabs().and_then(|tabs| tabs.active_item()) {
            Some(TabItem::File { path }) => Some(PathBuf::from(path)),
            _ => None,
        };
        let file_before = front_file(&self.state);
        change(&mut self.state);
        if let Some(path) = front_file(&self.state).filter(|path| self.store.is_some() && Some(path) != file_before.as_ref()) {
            let root = self.state.projects.iter().map(|project| PathBuf::from(&project.path)).find(|root| path.starts_with(root));
            palette::record_active_file(&path, root.as_deref(), cx);
        }
        if let Some(active) = self.state.focused_panes().map(|panes| panes.active) {
            self.group_history.retain(|group| *group != active);
            self.group_history.insert(0, active);
            self.group_history.truncate(32);
        }
        // A newly opened tab replaces the welcome screen or Settings.
        if self.state.focused_tabs().map(|tabs| (tabs.active, tabs.tabs.len())) != front {
            self.onboarding_reopened = false;
            self.settings_yield_centre = true;
        }
        let max_tabs = settings::get(cx).max_open_tabs.max(0.) as usize;
        let dirty = &self.dirty_tabs;
        let open: Vec<(u64, TabItem)> = self.state.all_group_tabs().map(|(group, tab)| (group, tab.clone())).collect();
        self.state.limit_tabs(max_tabs, |tab| {
            open.iter().any(|(group, open)| open == tab && dirty.contains(&centre_views::view_key(*group, tab)))
        });
        // A window with no tabs has nothing to do with itself: the session ⌘N would have
        // started takes the place of the last tab to close, so closing everything lands on a
        // new session rather than on an empty centre -- unless the tab that closed was that new
        // session, which would only open again under the pointer.
        let emptied = !draft_before && front.is_some_and(|(_, open)| open > 0) && self.state.focused_tabs().is_none_or(|tabs| tabs.tabs.is_empty());
        if emptied && self.state.session_draft().is_none() && self.onboarding.is_none() && self.tool_available(SidebarView::Agents, cx) {
            let project = self.state.active_project.clone();
            let weak = cx.weak_entity();
            cx.defer(move |cx| {
                weak.update(cx, |this, cx| {
                    if this.state.session_draft().is_none() && this.state.focused_tabs().is_none_or(|tabs| tabs.tabs.is_empty()) {
                        this.start_session(project, cx);
                    }
                })
                .ok();
            });
        }
        self.save_soon(cx);
        self.publish_projects(cx);
        cx.notify();
    }

    /// The view in front of the focused group, once it has been drawn.
    pub fn active_centre_view(&self) -> Option<gpui::AnyView> {
        Some(self.front_centre_view()?.view.clone())
    }

    fn front_centre_view(&self) -> Option<&centre_views::CentreView> {
        if !self.state.bottom_focused && let Some(id) = self.state.session_draft() {
            return self.centre_views.get(&format!("session:{}", id.0));
        }
        let panes = self.state.focused_panes()?;
        self.centre_views.get(&centre_views::view_key(panes.active, panes.active_set().active_item()?))
    }

    fn active_editor(&self) -> Option<Entity<editor::Editor>> {
        let panes = self.state.focused_panes()?;
        let group = panes.group(panes.active)?;
        let item = group.tabs.active_item()?;
        self.centre_views.get(&centre_views::view_key(group.id, item))?.editor.clone()
    }

    /// The project root tools of no particular project open in, or empty.
    fn active_root(&self) -> String {
        self.state.active_project().filter(|project| !project.is_remote()).map(|project| project.path.clone()).unwrap_or_default()
    }

    fn review_agent_changes(&mut self, _: &agent_ui::review::ReviewAgentChanges, _: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.state.focused_session() else {
            notifications::info(cx, "Open an agent session to review its changes");
            return;
        };
        let (id, title) = (session.id.0.clone(), format!("Review: {}", session.title));
        self.update_state(cx, |state| state.open_resource(agent_ui::review::RESOURCE_KIND, &id, &title));
    }

    fn resolve_all_agent_changes(&mut self, keep: bool, cx: &mut Context<Self>) {
        let Some(session) = self.state.focused_session().map(|session| session.id.0.clone()) else { return };
        let action = if keep { agent_ui::review::ReviewAction::KeepAll } else { agent_ui::review::ReviewAction::RejectAll };
        agent_ui::review::apply(session, action, cx).detach();
    }

    fn resolve_agent_hunk(&mut self, keep: bool, cx: &mut Context<Self>) {
        if let Some(editor) = self.active_editor() {
            editor.update(cx, |editor, cx| editor.resolve_agent_hunk_at_caret(keep, cx));
        }
    }

    /// Writes the workspace to its store now.
    /// Keeps closed projects' tabs in `file`, which every window shares.
    pub fn share_closed_project_tabs(&mut self, file: PathBuf) {
        self.state.share_closed_project_tabs(file);
    }

    /// Writes the state after a short quiet spell. Every change goes through [`update_state`],
    /// and a working agent changes its session's state several times a second; writing the whole
    /// file on each of them was the main thread's work, not the disk's. Anything that must not be
    /// lost (closing a window, quitting) calls [`save`] itself.
    fn save_soon(&mut self, cx: &mut Context<Self>) {
        if self.store.is_none() || self.save_task.is_some() {
            return;
        }
        self.save_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SAVE_DEBOUNCE).await;
            this.update(cx, |this, _| {
                this.save_task = None;
                this.save();
            })
            .ok();
        }));
    }

    pub fn save(&self) {
        let Some(store) = &self.store else { return };
        match self.state.to_json() {
            Ok(json) => {
                if let Err(error) = store.save(&json) {
                    eprintln!("workspace: could not save state: {error:#}");
                }
            }
            Err(error) => eprintln!("workspace: could not encode state: {error:#}"),
        }
    }

    fn is_narrow(window: &Window) -> bool {
        window.viewport_size().width < metrics::narrow_window()
    }

    /// Creates the tool views the layout shows, for the project in front, and drops the ones of
    /// a project that left.
    fn sync_tool_views(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.settings_yield_centre) && self.settings_open {
            cx.defer_in(window, |this, window, cx| this.dismiss_settings(window, cx));
        }
        let root = self.state.active_project().map(|project| PathBuf::from(&project.path));
        let view = self.state.layout.sidebar_view;
        self.sync_project_hub(cx);

        let stale_tree = self.file_tree.as_ref().is_some_and(|(tree, _)| Some(tree.read(cx).root()) != root.as_deref());
        if stale_tree || root.is_none() {
            self.file_tree = None;
        }
        if self.file_tree.is_none()
            && view == SidebarView::Files
            && let Some(root) = root.clone()
            && let Some(watcher) = self.project_hub.as_ref().map(|hub| hub.watcher.clone())
        {
            let tree = cx.new(|cx| match remote_projects::file_tree_fs(&root) {
                Some(fs) => FileTree::with_fs(root, fs, &watcher, cx),
                None => FileTree::new(root, &watcher, window, cx),
            });
            let subscription = cx.subscribe_in(&tree, window, |this, _, event: &FileTreeEvent, window, cx| match event {
                FileTreeEvent::OpenFiles(paths) => {
                    this.update_state(cx, |state| {
                        for path in paths {
                            state.open_file(&path.to_string_lossy());
                        }
                    });
                }
                FileTreeEvent::OpenTerminal(dir) => {
                    this.update_state(cx, |state| state.show_bottom_tab(workspace::BottomTab::Terminal));
                    let terminal = this.ensure_terminal(window, cx);
                    terminal.update(cx, |terminal, cx| terminal.open_in(Some(dir.clone()), window, cx));
                }
                FileTreeEvent::FindInFolder(dir) => this.find_in_folder(dir, cx),
                FileTreeEvent::ShowLocalHistory(path) => this.show_local_history_for(path.clone(), window, cx),
                FileTreeEvent::OpenFile(path) => {
                    let path = path.to_string_lossy().into_owned();
                    this.update_state(cx, |state| state.open_file(&path));
                }
                FileTreeEvent::Moved { from, to } => this.files_moved(from, to, cx),
                FileTreeEvent::Deleted(paths) => {
                    this.mark_bookmarks_missing(paths, cx);
                    this.update_state(cx, |state| {
                        for path in paths {
                            state.close_paths_under(&path.to_string_lossy());
                        }
                    });
                }
                FileTreeEvent::Confirm(dialog) => this.open_modal(dialog.clone(), window, cx),
                FileTreeEvent::ShowProperties(dialog) => this.open_modal(dialog.clone(), window, cx),
                FileTreeEvent::AddFolderToWorkspace => this.add_folder_to_workspace(window, cx),
                FileTreeEvent::RemoveFolderFromWorkspace(path) => {
                    let Some(id) = this.state.active_project().map(|project| project.id.clone()) else { return };
                    let folder = path.to_string_lossy().into_owned();
                    this.update_state(cx, |state| {
                        state.remove_project_folder(&id, &folder);
                    });
                }
            });
            self.file_tree = Some((tree, subscription));
        }

        // The tree follows the file in front.
        if let Some((tree, _)) = &self.file_tree {
            let folders: Vec<PathBuf> = self.state.active_project().map(|project| project.folders.iter().map(PathBuf::from).collect()).unwrap_or_default();
            tree.update(cx, |tree, cx| tree.set_extra_roots(folders, cx));
            let active = match self.state.focused_tabs().and_then(|tabs| tabs.active_item()) {
                Some(workspace::TabItem::File { path }) => Some(PathBuf::from(path)),
                _ => None,
            };
            tree.update(cx, |tree, cx| tree.set_active_file(active, cx));
        }
        self.sync_tree_git_status(cx);

        // Problems' "Only Current File" follows the editor in front; a tab that is no editor
        // clears it, except Problems itself, which keeps the file it was opened over.
        if let Some((diagnostics, _)) = &self.diagnostics {
            let problems_in_front = matches!(
                self.state.focused_tabs().and_then(|tabs| tabs.active_item()),
                Some(workspace::TabItem::Resource { kind, .. }) if kind == "problems"
            );
            if !problems_in_front {
                let active = self.active_editor().map(|editor| editor.read(cx).path().to_path_buf());
                diagnostics.update(cx, |view, cx| view.set_active_file(active, cx));
            }
        }

        let stale_github = self.github_panel.as_ref().is_some_and(|(github, _)| Some(github.read(cx).root()) != root.as_deref());
        if stale_github || root.is_none() {
            self.github_panel = None;
        }
        let github_wanted = view == SidebarView::GitHub || self.page_is_open(crate::pages::GITHUB_KIND);
        if self.github_panel.is_none() && github_wanted && let Some(root) = root.clone() {
            let github = cx.new(|cx| github_panel::GitHubPanel::new(root, window, cx));
            let subscription = cx.subscribe(&github, |this, _, event: &github_panel::GitHubEvent, cx| match event {
                github_panel::GitHubEvent::OpenResource { kind, id, title } => {
                    this.update_state(cx, |state| state.open_resource(kind, id, title));
                }
                github_panel::GitHubEvent::OpenFile(path) => {
                    let path = path.to_string_lossy().into_owned();
                    this.update_state(cx, |state| state.open_file(&path));
                }
                github_panel::GitHubEvent::OpenInNewWindow { kind, id, title } => this.open_resource_in_detached_window(kind, id, title, cx),
                github_panel::GitHubEvent::OpenPage(section) => this.open_github_page(*section, cx),
            });
            self.github_panel = Some((github, subscription));
        }

        self.sync_centre_views(window, cx);
        if settings::get(cx).show_outline {
            self.ensure_outline(window, cx);
        }
        self.sync_outline(cx);
        self.sync_breadcrumbs(cx);
        if let Some((references, _)) = &self.references {
            let full = self.fullscreen_group.is_some();
            references.update(cx, |view, cx| view.set_full_screen(full, cx));
        }

        if self.onboarding.is_none() && !onboarding::is_completed(cx) && self.state.focused_tabs().is_none_or(|tabs| tabs.tabs.is_empty()) {
            self.ensure_onboarding(cx);
        }

        // Without a project the panel is given no folder and says "No repository selected".
        let git_root = root.clone().unwrap_or_default();
        let stale_git = self.git_panel.as_ref().is_some_and(|(git, _)| git.read(cx).root() != git_root.as_path());
        if stale_git || (root.is_none() && view != SidebarView::Git) {
            self.git_panel = None;
            workbench_api::set_git_repository(cx, None);
        }
        let auto_fetch = settings::get(cx).git_auto_fetch_interval > 0.;
        let git_wanted = view == SidebarView::Git || (root.is_some() && (auto_fetch || self.page_is_open(crate::pages::SOURCE_CONTROL_KIND)));
        if self.git_panel.is_none() && git_wanted {
            let git = cx.new(|cx| match root.as_deref().and_then(remote_projects::git_discovery) {
                Some(discover) => GitPanel::with_discovery(git_root, discover, window, cx),
                None => GitPanel::new(git_root, window, cx),
            });
            let subscription = cx.subscribe_in(&git, window, |this, _, event: &GitPanelEvent, window, cx| match event {
                GitPanelEvent::OpenFile(path) => {
                    let path = path.to_string_lossy().into_owned();
                    this.update_state(cx, |state| state.open_file(&path));
                }
                GitPanelEvent::OpenPage(section) => this.open_source_control_page(*section, cx),
                GitPanelEvent::ShowDialog(dialog) => this.open_modal(dialog.clone(), window, cx),
            });
            // The selected repository, for views that follow it (`context-references.ts`).
            let observer = cx.observe(&git, |_, git, cx| {
                let root = git.read(cx).repo_root();
                workbench_api::set_git_repository(cx, root);
            });
            self.git_panel = Some((git, [subscription, observer]));
            self.sync_git_panel_watch(cx);
        }

        // Each project keeps its own terminals: the ones of the project that left wait for it.
        if let Some(current) = self.terminal.as_ref().map(|(terminal, _)| terminal.read(cx).working_directory())
            && current != root
            && let Some((terminal, subscription)) = self.terminal.take()
        {
            terminal.update(cx, |terminal, cx| terminal.set_presentation(false, false, cx));
            self.parked_terminals.insert(current, (terminal, subscription));
            self.terminal = self.parked_terminals.remove(&root);
        }
        let open: Vec<Option<PathBuf>> = self.state.projects.iter().map(|project| Some(PathBuf::from(&project.path))).collect();
        self.parked_terminals.retain(|folder, _| folder.is_none() || open.contains(folder));
        let bottom_tab = self.state.layout.bottom_tab;
        if self.state.layout.bottom_pane_visible && bottom_tab == workspace::BottomTab::Buffers && self.state.bottom.is_empty() {
            self.state.layout.bottom_pane_visible = false;
            self.state.layout.bottom_tab = workspace::BottomTab::Terminal;
        }
        if self.state.bottom_focused && !(self.state.layout.bottom_pane_visible && bottom_tab == workspace::BottomTab::Buffers) {
            self.state.bottom_focused = false;
        }
        if self.state.layout.bottom_pane_visible && bottom_tab == workspace::BottomTab::Debugger && self.debugger.is_none() && self.ensure_debugger(window, cx).is_none() {
            self.state.layout.bottom_tab = workspace::BottomTab::Terminal;
        }
        if self.state.layout.bottom_pane_visible && self.state.layout.bottom_tab == workspace::BottomTab::Terminal && self.terminal.is_none() {
            self.ensure_terminal(window, cx);
        }
        if !self.state.layout.bottom_pane_visible {
            self.bottom_full_screen = false;
        }
        if let Some((terminal, _)) = &self.terminal {
            let (shown, full) = (self.state.layout.bottom_pane_visible, self.bottom_full_screen);
            terminal.update(cx, |terminal, cx| terminal.set_presentation(shown, full, cx));
        }
    }

    pub(crate) fn show_tree_git_status(&mut self, store: &Entity<git_panel::GitStore>, cx: &mut Context<Self>) {
        let Some((tree, _)) = &self.file_tree else { return };
        let store = store.read(cx);
        let Some(Ok(status)) = store.status() else { return };
        let files = status
            .files
            .iter()
            .map(|file| file_tree::GitFileStatus {
                path: file.path.clone(),
                kind: match file.status {
                    git_panel::FileStatus::Modified | git_panel::FileStatus::Conflicted => file_tree::GitStatusKind::Modified,
                    git_panel::FileStatus::Added => file_tree::GitStatusKind::Added,
                    git_panel::FileStatus::Deleted => file_tree::GitStatusKind::Deleted,
                    git_panel::FileStatus::Renamed => file_tree::GitStatusKind::Renamed,
                    git_panel::FileStatus::Untracked => file_tree::GitStatusKind::Untracked,
                },
                staged: file.staged,
            })
            .collect();
        let repo_root = store.repository().root().to_path_buf();
        tree.update(cx, |tree, cx| tree.set_git_status(Some((repo_root, files)), cx));
    }

    fn ensure_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Entity<TerminalPanel> {
        if let Some((terminal, _)) = &self.terminal {
            return terminal.clone();
        }
        let root = self.state.active_project().map(|project| PathBuf::from(&project.path));
        let sessions = self.store.is_some().then(|| terminal_view::sessions_location(cx)).flatten();
        let terminal = cx.new(|cx| TerminalPanel::with_sessions(root, Some(remote_projects::terminal_starter()), sessions, window, cx));
        let subscription = cx.subscribe(&terminal, |this, panel, event: &TerminalPanelEvent, cx| match event {
            _ if this.terminal.as_ref().is_none_or(|(terminal, _)| *terminal != panel) => {}
            TerminalPanelEvent::TitleChanged(_) | TerminalPanelEvent::CommandFinished(_) => {}
            TerminalPanelEvent::Hide => {
                this.bottom_full_screen = false;
                this.update_state(cx, |state| state.layout.bottom_pane_visible = false)
            }
            TerminalPanelEvent::ToggleFullScreen => this.toggle_bottom_full_screen(cx),
        });
        self.terminal = Some((terminal.clone(), subscription));
        terminal
    }

    /// A terminal the `athas` command or a link asked for, running `command` in `cwd` when given.
    /// A command from a link runs only once the user agrees.
    pub fn open_terminal(&mut self, command: Option<String>, cwd: Option<PathBuf>, confirm: bool, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(command) = command.filter(|command| !command.is_empty()) {
            if confirm {
                let mut lines = vec!["Open a terminal and run this command?".to_string(), String::new(), command.clone()];
                if let Some(cwd) = &cwd {
                    lines.extend([String::new(), format!("Working directory: {}", cwd.display())]);
                }
                let weak = cx.weak_entity();
                let dialog = ui::AlertDialog::confirm(
                    "Run Terminal Command",
                    lines.join("\n"),
                    ui::ConfirmOptions { confirm_label: "Run Command".into(), ..Default::default() },
                    move |window, cx| {
                        weak.update(cx, |this, cx| this.open_terminal(Some(command.clone()), cwd.clone(), false, window, cx)).ok();
                    },
                    cx,
                );
                self.open_modal(dialog, window, cx);
                return;
            }
            self.update_state(cx, |state| state.show_bottom_tab(workspace::BottomTab::Terminal));
            let terminal = self.ensure_terminal(window, cx);
            terminal.update(cx, |terminal, cx| terminal.run_command(&command, cwd, window, cx));
            return;
        }
        self.update_state(cx, |state| state.show_bottom_tab(workspace::BottomTab::Terminal));
        let terminal = self.ensure_terminal(window, cx);
        window.focus(&terminal.focus_handle(cx), cx);
    }

    /// The run menu: the project's scripts and tasks, run in a new terminal.
    pub fn show_run_actions(&mut self, _: &ShowRunActions, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = self.state.active_project().map(|project| PathBuf::from(&project.path)) else {
            notifications::info(cx, "Open a project to run its scripts");
            return;
        };
        let weak = cx.weak_entity();
        let workspace_path = Some(root.to_string_lossy().into_owned());
        let lens_editor = self.active_editor().filter(|editor| !editor.read(cx).is_untitled());
        let lenses = lens_editor
            .as_ref()
            .map(|editor| {
                let editor = editor.read(cx);
                run_actions::lens_actions(editor.path(), &editor.runnable_lenses())
            })
            .unwrap_or_default();
        let lens_target = lens_editor.map(|editor| editor.downgrade());
        let delegate = run_actions::RunActionsDelegate::new(root, cx, move |action, window, cx| {
            if let (Some(index), Some(editor)) = (action.lens, lens_target.as_ref()) {
                editor.update(cx, |editor, cx| editor.run_runnable_lens(index, window, cx)).ok();
                return;
            }
            let command = action.command.clone();
            let cwd = action.working_directory.clone();
            weak.update(cx, |this, cx| {
                this.update_state(cx, |state| state.show_bottom_tab(workspace::BottomTab::Terminal));
                let terminal = this.ensure_terminal(window, cx);
                terminal.update(cx, |terminal, cx| terminal.run_command(&command, Some(cwd), window, cx));
            })
            .ok();
        })
        .on_manage({
            let weak = cx.weak_entity();
            move |request, window, cx| {
                let workspace_path = workspace_path.clone();
                weak.update(cx, |this, cx| this.manage_run_action(request, workspace_path, window, cx)).ok();
            }
        })
        .with_lenses(lenses);
        let picker = cx.new(|cx| palette::Picker::new(delegate, window, cx));
        self.open_modal(picker, window, cx);
    }

    /// New action…, Edit action… and Delete action… from the run menu.
    pub fn manage_run_action(&mut self, request: run_actions::ManageRequest, workspace_path: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        match request {
            run_actions::ManageRequest::New | run_actions::ManageRequest::Edit(_) => {
                let existing = match request {
                    run_actions::ManageRequest::Edit(action) => Some(action),
                    _ => None,
                };
                let dialog = cx.new(|cx| run_actions::RunActionDialog::new(existing, workspace_path, |_, _| {}, window, cx));
                self.open_modal(dialog, window, cx);
            }
            run_actions::ManageRequest::Workspace => window.dispatch_action(Box::new(settings_ui::ManageWorkspaces), cx),
            run_actions::ManageRequest::Delete(action) => {
                let dialog = ui::AlertDialog::confirm(
                    "Delete run action",
                    format!("Delete the run action \u{201c}{}\u{201d}?", action.name),
                    ui::ConfirmOptions { confirm_label: "Delete".into(), destructive: true, ..Default::default() },
                    move |_, cx| {
                        if let Err(error) = run_actions::delete_custom_action(&action.id) {
                            notifications::error(cx, "Failed to delete run action", Some(format!("{error:#}").into()));
                        }
                    },
                    cx,
                );
                self.open_modal(dialog, window, cx);
            }
        }
    }

    // Commands.

    fn toggle_sidebar(&mut self, _: &ToggleSidebar, window: &mut Window, cx: &mut Context<Self>) {
        self.dismiss_settings(window, cx);
        if Self::is_narrow(window) {
            self.sidebar_overlay_open = !self.sidebar_overlay_open;
            cx.notify();
        } else {
            self.update_state(cx, |state| state.layout.sidebar_visible = !state.layout.sidebar_visible);
        }
    }

    /// Picks what the sidebar shows; picking the view that already shows puts the sidebar away.
    fn toggle_sidebar_view(&mut self, view: SidebarView, window: &mut Window, cx: &mut Context<Self>) {
        if view == SidebarView::Settings || self.leave_extension_view() {
            self.show_sidebar_view(view, window, cx);
            return;
        }
        let narrow = Self::is_narrow(window);
        let shown = if narrow { self.sidebar_overlay_open } else { self.state.layout.sidebar_visible };
        if shown && self.state.layout.sidebar_view == view {
            if narrow {
                self.sidebar_overlay_open = false;
            }
            self.update_state(cx, |state| {
                if !narrow {
                    state.layout.sidebar_visible = false;
                }
            });
        } else {
            if narrow {
                self.sidebar_overlay_open = true;
            }
            self.update_state(cx, |state| {
                state.layout.sidebar_view = view;
                if !narrow {
                    state.layout.sidebar_visible = true;
                }
            });
        }
    }

    fn toggle_terminal(&mut self, _: &ToggleTerminal, window: &mut Window, cx: &mut Context<Self>) {
        self.dismiss_settings(window, cx);
        self.update_state(cx, |state| {
            let (visible, tab) = crate::activity_bar::terminal_toggle(state.layout.bottom_pane_visible, state.layout.bottom_tab);
            state.layout.bottom_pane_visible = visible;
            state.layout.bottom_tab = tab;
        });
        if self.state.layout.bottom_pane_visible {
            // A pane that opens takes the keyboard; the panel passes it to the terminal in front.
            if let Some((terminal, _)) = &self.terminal {
                window.focus(&terminal.focus_handle(cx), cx);
            }
        } else {
            self.restore_focus(window, cx);
        }
    }

    /// New Session Folder: makes one in the list the sidebar shows and puts its name under a
    /// field, where it is named in place.
    fn new_session_folder_action(&mut self, _: &NewSessionFolder, window: &mut Window, cx: &mut Context<Self>) {
        self.new_session_folder(window, cx);
    }

    fn new_session(&mut self, _: &NewSession, window: &mut Window, cx: &mut Context<Self>) {
        // Cmd-T and Cmd-N in a terminal open another terminal (`terminal.new`).
        if self.focused_terminal(window, cx).is_some() {
            window.dispatch_action(Box::new(terminal_view::NewTerminal), cx);
            return;
        }
        // With AI off there is no session to start, so the shortcut keeps its other meaning: a
        // new file.
        if !self.tool_available(SidebarView::Agents, cx) {
            window.dispatch_action(Box::new(crate::more_commands::NewFile), cx);
            return;
        }
        self.start_session(self.state.active_project.clone(), cx);
    }

    fn start_session(&mut self, project: Option<ProjectId>, cx: &mut Context<Self>) {
        let Some(agent) = self.new_session_agent(cx) else { return };
        self.start_agent_draft(project, &agent, cx);
    }

    fn start_agent_draft(&mut self, project: Option<ProjectId>, agent: &str, cx: &mut Context<Self>) {
        self.centre_maximized = false;
        self.onboarding_reopened = false;
        let mut started = None;
        self.update_state(cx, |state| {
            started = Some(state.start_draft(project, agent));
        });
        self.pending_session_focus = started;
    }

    pub(crate) fn new_session_agent(&self, cx: &mut Context<Self>) -> Option<String> {
        let choices = agent_ui::agent_registry::new_chat_agents(cx);
        let recent = self.state.sessions.iter()
            .filter(|session| choices.iter().any(|(id, ..)| id == agent_ui::canonical_agent(&session.agent)))
            .max_by_key(|session| session.last_activity_at);
        let picked = recent.map(|session| agent_ui::canonical_agent(&session.agent).to_owned()).or_else(|| choices.into_iter().next().map(|(id, ..)| id));
        if picked.is_none() { agent_ui::open_agent_integrations(cx); }
        picked
    }

    fn open_project(&mut self, _: &OpenProject, _: &mut Window, cx: &mut Context<Self>) {
        self.prompt_open_project(cx);
    }

    fn prompt_open_project(&mut self, cx: &mut Context<Self>) {
        self.prompt_open_project_with(false, cx);
    }

    pub(crate) fn prompt_open_project_in_new_tab(&mut self, cx: &mut Context<Self>) {
        self.prompt_open_project_with(true, cx);
    }

    fn prompt_open_project_with(&mut self, as_tab: bool, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Open".into()),
        });
        cx.spawn(async move |this, cx| {
            match paths.await {
                Ok(Ok(Some(paths))) => {
                    let Some(path) = paths.into_iter().next() else { return };
                    this.update(cx, |this, cx| {
                        let open_here = this.state.projects.iter().any(|project| std::path::Path::new(&project.path) == path);
                        if open_here || this.state.projects.is_empty() {
                            this.open_project_path(path, cx);
                        } else if as_tab && this.platform == Platform::Mac {
                            this.open_folder_in_new_tab(path, cx);
                        } else if this.opens_folders_elsewhere(cx) {
                            this.open_folder_in_new_window(path, cx);
                        } else {
                            this.open_project_path(path, cx);
                        }
                    })
                    .ok();
                }
                Ok(Err(error)) if cfg!(target_os = "linux") => {
                    eprintln!("Native folder dialog failed, using the Athas folder picker: {error:#}");
                    this.update(cx, |this, cx| this.show_folder_picker(cx)).ok();
                }
                _ => {}
            }
        })
        .detach();
    }

    /// Athas's own folder picker, where the system's dialog cannot open; it opens on the next frame,
    /// which has the window.
    pub(crate) fn show_folder_picker(&mut self, cx: &mut Context<Self>) {
        self.folder_picker_requested = true;
        cx.notify();
    }

    pub fn open_folder_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.folder_picker_requested = false;
        let open = cx.weak_entity();
        let picker = cx.new(|cx| {
            folder_picker::FolderPicker::new(
                None,
                move |path, _, cx| {
                    open.update(cx, |this, cx| this.open_project_path(path, cx)).ok();
                },
                window,
                cx,
            )
        });
        self.open_modal(picker, window, cx);
    }

    /// Opens what was dropped on the window: folders as projects, files in the editor.
    fn open_dropped_paths(&mut self, paths: &[PathBuf], target: Option<(u64, workspace::DropZone)>, cx: &mut Context<Self>) {
        let paths = paths.to_vec();
        let kinds = cx.background_spawn(async move { paths.into_iter().map(|path| (path.is_dir(), path.exists(), path)).collect::<Vec<_>>() });
        cx.spawn(async move |this, cx| {
            let kinds = kinds.await;
            this.update(cx, |this, cx| {
                if let Some((group, zone)) = target
                    && !kinds.is_empty() && kinds.iter().all(|(dir, exists, _)| !dir && *exists)
                    && this.state.centre_panes().is_some_and(|panes| panes.group(group).is_some())
                {
                    let files = kinds.into_iter().map(|(_, _, path)| path.to_string_lossy().into_owned()).collect::<Vec<_>>();
                    this.update_state(cx, |state| state.open_dropped_files(group, zone, &files));
                    return;
                }
                let mut opened = 0;
                for (is_dir, exists, path) in kinds {
                    if !exists {
                        eprintln!("Failed to open dropped path: {}", path.display());
                    } else if is_dir {
                        this.open_project_path(path, cx);
                        opened += 1;
                    } else {
                        this.open_file_at(path, None, None, cx);
                        opened += 1;
                    }
                }
                if opened == 0 {
                    notifications::notify(
                        cx,
                        notifications::NotificationKind::Warning,
                        notifications::NotificationCategory::Athas,
                        "No supported dropped files or folders could be opened.",
                        None,
                        None,
                    );
                }
            })
            .ok();
        })
        .detach();
    }

    pub fn open_project_path(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let path = path.to_string_lossy().into_owned();
        if !remote_projects::is_remote_or_wsl(&path) {
            self.update_state(cx, |state| {
                state.open_project(&path);
            });
            return;
        }
        // The connection's name comes from its saved settings on disk.
        let name = cx.background_spawn({
            let path = path.clone();
            async move { remote_projects::display_name(&path) }
        });
        cx.spawn(async move |this, cx| {
            let name = name.await;
            this.update(cx, |this, cx| {
                this.update_state(cx, |state| {
                    let id = state.open_project(&path);
                    let Some(name) = name else { return };
                    if let Some(project) = state.projects.iter_mut().find(|project| project.id == id) {
                        project.name = name.clone();
                    }
                    if let Some(recent) = state.recent_projects.iter_mut().find(|recent| recent.path == id.0) {
                        recent.name = name;
                    }
                });
            })
            .ok();
        })
        .detach();
    }

    fn open_remote(&mut self, _: &OpenRemote, window: &mut Window, cx: &mut Context<Self>) {
        self.show_remote_connections(window, cx);
    }

    pub fn show_remote_connections(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        #[cfg(not(target_family = "wasm"))]
        {
            let view = cx.new(|cx| remote::ConnectionsView::new(window, cx));
            cx.subscribe(&view, |this, _, event: &remote::ConnectionsEvent, cx| match event {
                remote::ConnectionsEvent::OpenProject(path) => this.open_project_path(PathBuf::from(path), cx),
            })
            .detach();
            self.open_modal(view, window, cx);
        }
        #[cfg(target_family = "wasm")]
        {
            let _ = window;
            notifications::info(cx, "Remote projects need the desktop app");
        }
    }

    fn activate_project(&mut self, id: ProjectId, cx: &mut Context<Self>) {
        self.update_state(cx, |state| {
            state.activate_project(&id);
            state.show_project_view();
        });
    }

    pub fn start_prompt(&mut self, prompt: String, window: &mut Window, cx: &mut Context<Self>) -> Result<(), String> {
        if !self.tool_available(SidebarView::Agents, cx) {
            return Err("AI features are disabled".into());
        }
        let agent = self.new_session_agent(cx).ok_or("Install an agent or configure a model first")?;
        let mut started = None;
        self.update_state(cx, |state| {
            started = Some(state.new_session(state.active_project.clone(), &agent));
        });
        let id = started.ok_or("Could not start a session")?;
        let view = self.ensure_session_view(&id, window, cx).ok_or("Could not open the agent")?;
        self.pending_session_focus = Some(id);
        view.update(cx, |session, cx| session.send(prompt, cx));
        Ok(())
    }

    pub fn open_session(&mut self, id: SessionId, window: &mut Window, cx: &mut Context<Self>) {
        if Self::is_narrow(window) {
            self.sidebar_overlay_open = false;
        }
        self.pending_session_focus = Some(id.clone());
        self.update_state(cx, |state| state.open_session(&id));
    }

    fn close_tab(&mut self, _: &CloseTab, window: &mut Window, cx: &mut Context<Self>) {
        if self.settings_open {
            self.dismiss_settings(window, cx);
            return;
        }
        // Cmd-W in a terminal closes that terminal (`terminal.close`), not the tab behind it.
        if self.focused_terminal(window, cx).is_some() {
            window.dispatch_action(Box::new(terminal_view::CloseTerminal), cx);
            return;
        }
        if let Some(index) = self.state.focused_tabs().and_then(|tabs| tabs.active) {
            self.close_tabs_guarded(move |state| state.close_tab(index), window, cx);
        }
    }

    pub(crate) fn search_tab_active(&self) -> bool {
        self.state.focused_tabs().is_some_and(|tabs| {
            tabs.active.is_some_and(|index| matches!(tabs.tabs.get(index), Some(TabItem::Resource { kind, .. }) if kind == "search"))
        })
    }

    fn show_global_search(&mut self, _: &ShowGlobalSearch, window: &mut Window, cx: &mut Context<Self>) {
        // Search puts away a menu or picker over the workbench, such as Run Actions; Quick Open,
        // the palette, the project picker and the database dialog replace it as modals.
        self.modal = None;
        self.open_menu = None;
        if self.search_tab_active() {
            self.focus_front_tab(window, cx);
        } else {
            self.update_state(cx, |state| state.open_resource("search", "project", "Search"));
        }
    }

    /// Floats a view over the workbench until it emits `DismissEvent`.
    /// Opens what a panel asked to show as a command surface (`palette::show_command_list`).
    /// Only the last list matters when several arrive at once: an action that opens another
    /// surface does so from the one in front.
    pub(crate) fn open_pending_command_lists(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if crate::windows::front_window(cx).is_some_and(|front| front != window.window_handle().window_id()) {
            return;
        }
        let Some(list) = palette::take_command_lists(cx).pop() else { return };
        let picker = cx.new(|cx| palette::Picker::new(palette::CommandListDelegate::new(list), window, cx));
        self.open_modal(picker, window, cx);
    }

    pub fn open_modal<V>(&mut self, view: Entity<V>, window: &mut Window, cx: &mut Context<Self>)
    where
        V: Render + EventEmitter<DismissEvent> + Focusable,
    {
        self.open_menu = None;
        // A blocking modal (the palette, quick open, a dialog) takes over from the account menu.
        self.account_menu = None;
        let subscription = cx.subscribe_in(&view, window, |this, view, _: &DismissEvent, window, cx| {
            // A dialog that hands over to another must not close the one it opened.
            if this.modal.as_ref().is_some_and(|(modal, _)| modal.entity_id() != view.entity_id()) {
                return;
            }
            this.modal = None;
            this.restore_focus(window, cx);
            cx.notify();
        });
        self.remember_focus(window, cx);
        window.focus(&view.focus_handle(cx), cx);
        self.modal = Some((view.into(), subscription));
        cx.notify();
    }

    /// AppKit leaves the window buttons wherever it was last told and draws them at its own size,
    /// so a zoom that changes the title strip's height leaves them off it: high in the strip
    /// zoomed in, over the content below it zoomed out. Asks for the strip's middle again.
    fn centre_traffic_lights(&mut self, window: &Window) {
        let zoom = ui::scale::zoom();
        if !self.platform.has_traffic_lights() || self.traffic_lights_zoom == zoom {
            return;
        }
        self.traffic_lights_zoom = zoom;
        #[cfg(target_os = "macos")]
        window.set_traffic_light_position(ui::metrics::workbench_traffic_lights());
        #[cfg(not(target_os = "macos"))]
        let _ = window;
    }

    /// The terminal panel holding the keyboard, if one is.
    ///
    /// The macOS menu bar claims a key equivalent for every action it lists, and AppKit answers
    /// that key before the window sees it. So Cmd-W reaches File > Close Tab wherever the
    /// keyboard is, and the keymap's `terminalFocus` binding beside it never runs. The actions
    /// the menu takes over route through here instead, and do what the focused surface means.
    pub(crate) fn focused_terminal(&self, window: &Window, cx: &App) -> Option<Entity<terminal_view::TerminalPanel>> {
        self.terminal
            .iter()
            .map(|(terminal, _)| terminal.clone())
            .chain(self.session_panes.values().filter_map(|panes| panes.terminal_panel()))
            .chain(self.front_session_view().and_then(|session| session.read(cx).visible_session_terminal()))
            .find(|terminal| terminal.focus_handle(cx).contains_focused(window, cx))
    }

    /// Zoom In, Zoom Out and Reset Zoom work on "the focused view", as the command catalog puts
    /// it: the terminal holding the keyboard, else the editors. Without this they always zoomed
    /// the editors, so the keys looked dead anywhere else.
    pub(crate) fn zoom_focused_view(&mut self, step: Option<bool>, window: &mut Window, cx: &mut Context<Self>) {
        if self.focused_terminal(window, cx).is_some() {
            let action: Box<dyn gpui::Action> = match step {
                Some(true) => Box::new(terminal_view::IncreaseFontSize),
                Some(false) => Box::new(terminal_view::DecreaseFontSize),
                None => Box::new(terminal_view::ResetFontSize),
            };
            window.dispatch_action(action, cx);
            return;
        }
        match step {
            Some(in_) => ui::scale::zoom_by(in_, cx),
            None => ui::scale::reset_zoom(cx),
        }
        settings::update(cx, |settings| settings.zoom_level = ui::scale::to_setting(ui::scale::zoom()));
    }

    /// Switch to Tab 1–9: the tab at that place in the group in front.
    /// Cmd-1…9: the terminal's own tabs while a terminal has focus (`terminal:activate-tab`),
    /// else the focused group's tabs.
    fn switch_to_tab(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(terminal) = self.focused_terminal(window, cx) {
            terminal.update(cx, |terminal, cx| terminal.activate_index(index, window, cx));
            return;
        }
        if self.state.focused_tabs().is_some_and(|tabs| index < tabs.tabs.len()) {
            self.update_state(cx, |state| state.activate_tab(index));
            self.focus_front_tab(window, cx);
        }
    }

    /// Puts focus in the view of the tab now in front, or the workbench when it has none yet.
    /// The view that had focus may no longer be drawn, and keys pressed with focus on a view
    /// that is gone reach no handler at all.
    pub(crate) fn focus_front_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let handle = self.front_tab_focus().unwrap_or_else(|| self.focus_handle.clone());
        window.focus(&handle, cx);
    }

    /// The view of the tab in front of the focused group: the bottom pane's groups while they
    /// hold the keyboard, else the centre's.
    fn front_tab_focus(&self) -> Option<FocusHandle> {
        self.front_centre_view()?.focus.clone()
    }

    /// Puts the keyboard back in a surface after an overlay closes or the view holding it goes
    /// away: where it was before the overlay opened, else the tab in front.
    ///
    /// Shortcuts are bound in the key context of the surface they belong to, so focus left on the
    /// workbench itself answers only the handful of bindings with no `when` clause. Everything
    /// that closes an overlay or a pane hands the keyboard back through here.
    pub(crate) fn restore_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // A remembered handle whose view is gone leaves the window with nothing focused, which
        // calls this again with nothing remembered: the tab in front then takes the keyboard.
        match self.focus_before_overlay.take() {
            Some(handle) => window.focus(&handle, cx),
            None => self.focus_front_tab(window, cx),
        }
    }

    /// Puts away the open menu, handing the keyboard back to whatever held it before. Dropping
    /// the menu instead runs no dismiss handler and leaves the window with nothing focused.
    pub(crate) fn close_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(menu) = self.open_menu.take() {
            menu.close(window, cx);
        }
        cx.notify();
    }

    /// Whether an overlay over the workbench holds the keyboard: a modal, a menu or the account
    /// menu. Views built underneath must not take it from them.
    pub(crate) fn overlay_has_focus(&self) -> bool {
        self.settings_open || self.modal.is_some() || self.open_menu.is_some() || self.account_menu.is_some()
    }

    /// Remembers where the keyboard is before an overlay takes it, unless an overlay already has
    /// it (one dialog handing over to another keeps the surface the first one left).
    fn remember_focus(&mut self, window: &mut Window, cx: &App) {
        if self.focus_before_overlay.is_some() || self.focus_handle.is_focused(window) {
            return;
        }
        self.focus_before_overlay = window.focused(cx);
    }

    fn cycle_tab(&mut self, step: isize, window: &mut Window, cx: &mut Context<Self>) {
        // Cmd-Alt-Left/Right in a terminal move between its panes (`terminal.focusNextPane`).
        if self.focused_terminal(window, cx).is_some() {
            let action: Box<dyn gpui::Action> =
                if step > 0 { Box::new(terminal_view::FocusNextPane) } else { Box::new(terminal_view::FocusPreviousPane) };
            window.dispatch_action(action, cx);
            return;
        }
        let Some(tabs) = self.state.focused_tabs() else { return };
        let count = tabs.tabs.len() as isize;
        if count == 0 {
            return;
        }
        let current = tabs.active.unwrap_or(0) as isize;
        let next = (current + step).rem_euclid(count) as usize;
        self.update_state(cx, |state| state.activate_tab(next));
        self.focus_front_tab(window, cx);
    }

    /// Puts each new toast away after a while.
    fn time_toasts(&mut self, cx: &mut Context<Self>) {
        let ids: Vec<SharedString> = cx
            .try_global::<notifications::Notifications>()
            .map(|store| store.toasts().filter(|toast| !toast.sticky).map(|toast| toast.id.clone()).collect())
            .unwrap_or_default();
        self.timed_toasts.retain(|id| ids.contains(id));
        for id in ids {
            if !self.timed_toasts.insert(id.clone()) {
                continue;
            }
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(std::time::Duration::from_millis(notifications::TOAST_MS)).await;
                this.update(cx, |_, cx| {
                    if cx.try_global::<notifications::Notifications>().and_then(|store| store.get(&id)).is_some_and(|toast| !toast.sticky) {
                        notifications::dismiss_toast(cx, &id);
                    }
                    cx.notify();
                })
                .ok();
            })
            .detach();
        }
    }

    /// "Editor: 110%" at the top right for a moment after a zoom level changes.
    fn render_zoom_badge(&mut self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let levels = (ui::scale::zoom(), settings::get(cx).terminal_font_size as f32);
        if levels != self.zoom_seen {
            let label = if levels.0 != self.zoom_seen.0 {
                format!("Zoom: {}%", (levels.0 * 100.).round())
            } else {
                format!("Terminal: {} px", levels.1)
            };
            self.zoom_seen = levels;
            let hide = cx.spawn(async move |this, cx| {
                cx.background_executor().timer(std::time::Duration::from_millis(1500)).await;
                this.update(cx, |this, cx| {
                    this.zoom_badge = None;
                    cx.notify();
                })
                .ok();
            });
            self.zoom_badge = Some((label.into(), hide));
        }
        let (text, _) = self.zoom_badge.as_ref()?;
        let theme = cx.theme();
        Some(
            gpui::deferred(
                div()
                    .absolute()
                    .top(px(16.))
                    .right(px(16.))
                    .px(metrics::space_md())
                    .py(metrics::space_sm())
                    .rounded(metrics::radius_md())
                    .bg(theme.colors.overlay)
                    .shadow(theme.shadows.popover.clone())
                    .text_size(typography::text_sm())
                    .text_color(theme.colors.foreground)
                    .child(text.clone()),
            )
            .with_priority(3),
        )
    }

    /// Keeps a snapshot of a file the editor just saved, off the UI thread.
    pub(crate) fn record_local_history(&self, path: &std::path::Path, cx: &mut Context<Self>) {
        let Some(history) = local_history::LocalHistory::default_location() else { return };
        let path = path.to_path_buf();
        cx.background_spawn(async move {
            if let Err(error) = history.record(&path, "save", None) {
                eprintln!("local history: {error:#}");
            }
        })
        .detach();
    }

    fn show_local_history(&mut self, _: &ShowLocalHistory, window: &mut Window, cx: &mut Context<Self>) {
        let Some(workspace::TabItem::File { path }) = self.state.focused_tabs().and_then(|tabs| tabs.active_item()).cloned() else {
            notifications::notify(cx, notifications::NotificationKind::Warning, notifications::NotificationCategory::Athas, "Open a local file first.", None, None);
            return;
        };
        self.show_local_history_for(PathBuf::from(path), window, cx);
    }

    /// Project search limited to `dir` (the file tree's Find in Folder): its include filter is
    /// `dir/**` relative to the project, or cleared outside it.
    /// Add Folder to Workspace (`addFolderToWorkspace`): a local folder listed beside the
    /// project's, searched and watched with it; without a project it opens as one.
    pub(crate) fn add_folder_to_workspace(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(gpui::PathPromptOptions { files: false, directories: true, multiple: false, prompt: Some("Add".into()) });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = paths.await else { return };
            let Some(path) = paths.into_iter().next() else { return };
            this.update_in(cx, |this, _, cx| {
                let folder = path.to_string_lossy().into_owned();
                let Some(project) = this.state.active_project().cloned() else {
                    this.update_state(cx, |state| {
                        state.open_project(&folder);
                    });
                    return;
                };
                if remote_projects::is_remote_or_wsl(&project.path) || remote_projects::is_remote_or_wsl(&folder) {
                    notifications::notify(cx, notifications::NotificationKind::Warning, notifications::NotificationCategory::Athas, "Add Folder to Workspace is only available for local folders.", None, None);
                    return;
                }
                let mut added = false;
                this.update_state(cx, |state| added = state.add_project_folder(&project.id, &folder));
                if !added {
                    notifications::info(cx, "Folder is already in this workspace.");
                }
            })
            .ok();
        })
        .detach();
    }

    fn find_in_folder(&mut self, dir: &std::path::Path, cx: &mut Context<Self>) {
        let root = self.state.active_project().map(|project| PathBuf::from(&project.path));
        let include = root
            .as_deref()
            .and_then(|root| dir.strip_prefix(root).ok())
            .filter(|relative| !relative.as_os_str().is_empty())
            .map(|relative| format!("{}/**", relative.to_string_lossy()))
            .unwrap_or_default();
        let open_search = self.centre_views.values().find_map(|view| view.view.clone().downcast::<search_panel::SearchView>().ok());
        match open_search {
            Some(search) => search.update(cx, |search, cx| search.set_include(include, cx)),
            None => self.pending_search_include = Some(include),
        }
        self.update_state(cx, |state| state.open_resource("search", "project", "Search"));
    }

    fn show_local_history_for(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        // Remote and virtual files keep no local history.
        if path.to_string_lossy().contains("://") {
            notifications::notify(cx, notifications::NotificationKind::Warning, notifications::NotificationCategory::Athas, "Select a local file first.", None, None);
            return;
        }
        let Some(history) = local_history::LocalHistory::default_location() else { return };
        let workbench = cx.weak_entity();
        let (open, prompt, current) = (workbench.clone(), workbench.clone(), workbench.clone());
        let file = path.clone();
        let delegate = local_history::LocalHistoryDelegate::new(path, std::rc::Rc::new(history), |path, _, cx| {
            notifications::info(cx, format!("Restored an earlier version of {}", path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default()));
        })
        .on_open(move |snapshot, _, cx| {
            let path = editor::register_snapshot(&snapshot.id, &snapshot.title, &snapshot.file, snapshot.text);
            open.update(cx, |this, cx| this.open_file_at(path, None, None, cx)).ok();
        })
        .on_current_text(move |file, cx| {
            let workbench = current.upgrade()?;
            let workbench = workbench.read(cx);
            workbench.centre_views.values().filter_map(|view| view.editor.as_ref()).find(|editor| editor.read(cx).path() == file).map(|editor| editor.read(cx).text())
        })
        .on_diff(|request, _, cx| {
            let target = git_diff::DiffTarget::Files {
                title: request.title,
                path: request.file.to_string_lossy().into_owned(),
                old: request.old.to_string_lossy().into_owned(),
                new: request.new.to_string_lossy().into_owned(),
            };
            git_diff::open_diff(cx, None, &target);
        })
        .on_prompt(move |title, message, value, apply, window, cx| {
            let file = file.clone();
            prompt
                .update(cx, |this, cx| {
                    let reopen = cx.weak_entity();
                    let dialog = cx.new(|cx| {
                        ui::PromptDialog::new(
                            title,
                            message,
                            value,
                            move |answer, window, cx| {
                                apply(answer.to_string(), window, cx);
                                let file = file.clone();
                                reopen.update(cx, |this, cx| this.show_local_history_for(file, window, cx)).ok();
                            },
                            window,
                            cx,
                        )
                        .placeholder("Optional name", cx)
                    });
                    this.open_modal(dialog, window, cx);
                })
                .ok();
        });
        let picker = cx.new(|cx| palette::Picker::new(delegate, window, cx));
        self.open_modal(picker, window, cx);
    }

    /// The folders whose diagnostics this window shows: every window's servers publish into one
    /// store. A remote project has no local folders, so it keeps the whole store.
    pub(crate) fn diagnostics_roots(&self) -> Vec<PathBuf> {
        self.state.active_project().filter(|project| !project.is_remote()).map(|project| project.roots().into_iter().map(PathBuf::from).collect()).unwrap_or_default()
    }

    pub(crate) fn ensure_diagnostics(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<Entity<diagnostics_panel::DiagnosticsPanel>> {
        let roots = self.diagnostics_roots();
        let active_file = self.active_editor().map(|editor| editor.read(cx).path().to_path_buf());
        if let Some((view, _)) = &self.diagnostics {
            view.update(cx, |view, cx| {
                view.set_project_roots(roots, cx);
                if active_file.is_some() {
                    view.set_active_file(active_file, cx);
                }
            });
            return Some(view.clone());
        }
        let view = cx.new(|cx| {
            let mut view = diagnostics_panel::DiagnosticsPanel::new(roots, window, cx);
            view.set_active_file(active_file, cx);
            view
        });
        let subscription = cx.subscribe_in(&view, window, |this, _, event: &diagnostics_panel::PanelEvent, _, cx| match event {
            diagnostics_panel::PanelEvent::OpenLocation { path, line, column } => {
                this.open_file_at(path.clone(), Some(*line as u32), Some(*column as u32), cx)
            }
        });
        self.diagnostics = Some((view.clone(), subscription));
        Some(view)
    }

    pub(crate) fn ensure_references(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Entity<diagnostics_panel::ReferencesView> {
        if let Some((view, _)) = &self.references {
            return view.clone();
        }
        let root = self.state.active_project().map(|project| PathBuf::from(&project.path));
        let view = cx.new(|cx| diagnostics_panel::ReferencesView::new(root, cx));
        let subscription = cx.subscribe_in(&view, window, |this, _, event: &diagnostics_panel::PanelEvent, _, cx| match event {
            diagnostics_panel::PanelEvent::OpenLocation { path, line, column } => {
                this.open_file_at(path.clone(), Some(*line as u32), Some(*column as u32), cx)
            }
        });
        // The header's Fullscreen button fills the centre with the group in front, as
        // `workbench.toggleActivePaneFullscreen` does for an editor.
        let full_screen = cx.subscribe(&view, |this, view, event: &diagnostics_panel::ReferencesEvent, cx| match event {
            diagnostics_panel::ReferencesEvent::ToggleFullScreen => {
                let active = this.state.focused_panes().map(|panes| panes.active);
                this.fullscreen_group = if this.fullscreen_group.is_some() { None } else { active };
                this.centre_maximized = this.fullscreen_group.is_some();
                let full = this.fullscreen_group.is_some();
                view.update(cx, |view, cx| view.set_full_screen(full, cx));
                cx.notify();
            }
        });
        self._references_full_screen = Some(full_screen);
        self.references = Some((view.clone(), subscription));
        view
    }

    pub(crate) fn ensure_outline(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Entity<outline_panel::OutlinePanel> {
        if let Some((view, _)) = &self.outline {
            return view.clone();
        }
        let view = cx.new(|cx| outline_panel::OutlinePanel::new(window, cx));
        let subscription = cx.subscribe(&view, |this, _, event: &outline_panel::OutlineEvent, cx| match event {
            outline_panel::OutlineEvent::OpenLocation { path, .. } => {
                let path = path.to_string_lossy().into_owned();
                this.update_state(cx, |state| state.open_file(&path));
            }
        });
        self.outline = Some((view.clone(), subscription));
        view
    }

    /// `coreFeatures.breadcrumbs`: a bar above every file tab's editor.
    fn sync_breadcrumbs(&mut self, cx: &mut Context<Self>) {
        {
            let centre_views = &self.centre_views;
            self.editor_status.borrow_mut().retain(|key, status| {
                centre_views
                    .get(key)
                    .and_then(|view| view.editor.as_ref())
                    .is_some_and(|editor| status.read(cx).editor().upgrade().is_some_and(|status_editor| status_editor.entity_id() == editor.entity_id()))
            });
        }
        if !settings::get(cx).core_features.breadcrumbs {
            self.breadcrumbs.clear();
            return;
        }
        let root = Some(self.active_root()).filter(|root| !root.is_empty()).map(PathBuf::from);
        let centre_views = &self.centre_views;
        self.breadcrumbs.retain(|key, crumbs| {
            centre_views.get(key).and_then(|view| view.editor.as_ref()).is_some_and(|editor| crumbs.read(cx).editor().entity_id() == editor.entity_id())
        });
        for (key, view) in centre_views {
            let Some(editor) = view.editor.clone() else { continue };
            match self.breadcrumbs.get(key) {
                Some(crumbs) => crumbs.update(cx, |crumbs, _| crumbs.set_root(root.clone())),
                None => {
                    let crumbs = cx.new(|cx| outline_panel::breadcrumbs::Breadcrumbs::new(editor, root.clone(), cx));
                    self.breadcrumbs.insert(key.clone(), crumbs);
                }
            }
        }
    }

    /// The editor of the file most recently in front, for the outline.
    fn sync_outline(&mut self, cx: &mut Context<Self>) {
        let Some((outline, _)) = &self.outline else { return };
        let Some(panes) = self.state.focused_panes() else { return };
        let editor_of = |group: &workspace::PaneGroup| match group.tabs.active_item() {
            Some(item @ workspace::TabItem::File { .. }) => self.centre_views.get(&centre_views::view_key(group.id, item)).and_then(|view| view.editor.clone()),
            _ => None,
        };
        let editor = panes
            .groups
            .iter()
            .find(|group| group.id == panes.active)
            .and_then(editor_of)
            .or_else(|| panes.groups.iter().find_map(editor_of));
        if let Some(editor) = editor {
            outline.update(cx, |outline, cx| outline.set_editor(Some(editor), cx));
        }
    }

    fn share_session(&mut self, _: &collaboration::ShareSession, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.state.focused_session().cloned() else {
            notifications::info(cx, "Open a session to share it");
            return;
        };
        self.share_session_by_id(&session.id, window, cx);
    }

    /// Shares a session named by its row, which need not be the one in front: the draft is read
    /// from the history on disk, as the share dialog's own refresh does.
    pub(crate) fn share_session_by_id(&mut self, id: &SessionId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.state.session(id).cloned() else { return };
        let Some(draft) = agent_ui::persistence::sessions_dir()
            .and_then(|dir| collaboration::sharing::agent_draft_from_disk(&dir, &session.id.0, &session.title))
        else {
            notifications::info(cx, "This session has nothing to share yet");
            return;
        };
        let dialog = cx.new(|cx| collaboration::ShareDialog::new(draft, window, cx));
        self.open_modal(dialog, window, cx);
    }

    /// A session's history as markdown, read from disk. `None` when the session has no history
    /// yet, so a row that cannot produce one says so rather than writing an empty file.
    fn session_markdown(&self, id: &SessionId) -> Option<String> {
        let session = self.state.session(id)?;
        let dir = agent_ui::persistence::sessions_dir()?;
        let transcript = agent_ui::persistence::load(&dir, &id.0)?;
        if transcript.entries.is_empty() {
            return None;
        }
        let running = session.status == workspace::SessionStatus::Running;
        Some(agent_ui::session_commands::format_transcript(session.title.trim(), &transcript, running))
    }

    /// Copy as Markdown: the whole conversation on the clipboard, the same text Open as Markdown
    /// puts in a tab.
    fn copy_session_markdown(&mut self, id: &SessionId, cx: &mut Context<Self>) {
        match self.session_markdown(id) {
            Some(markdown) => {
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(markdown));
                session_notice(cx, "Conversation copied", None);
            }
            None => {
                notifications::info(cx, "This session has nothing to copy yet");
            }
        }
    }

    /// Export…: the same markdown, written wherever the save panel is pointed.
    fn export_session(&mut self, id: &SessionId, cx: &mut Context<Self>) {
        let Some(markdown) = self.session_markdown(id) else {
            notifications::info(cx, "This session has nothing to export yet");
            return;
        };
        let name = self.state.session(id).map(|session| session.title.trim().to_string()).unwrap_or_default();
        let name = export_file_name(&name);
        // The home folder where there is one; the web build has none, and the save panel there
        // takes the path it is given as a name only.
        let home = crate::project_picker::home_directory();
        let directory = if home.is_empty() { std::path::PathBuf::from(".") } else { std::path::PathBuf::from(home) };
        let path = cx.prompt_for_new_path(&directory, Some(&name));
        cx.spawn(async move |_, cx| {
            let Ok(Ok(Some(path))) = path.await else { return };
            let written = std::fs::write(&path, markdown);
            cx.update(|cx| match written {
                Ok(()) => {
                    let name = path.file_name().map(|name| name.to_string_lossy().into_owned());
                    session_notice(cx, "Conversation exported", name.map(Into::into));
                }
                Err(error) => {
                    notifications::error(cx, "Could not export the conversation", Some(format!("{error:#}").into()));
                }
            });
        })
        .detach();
    }

    /// Forks a session named by its row: its history up to now becomes a new session of the same
    /// agent, so this one can be left where it is. The transcript is the one on disk, which is
    /// what a session that is not open has.
    fn fork_session_by_id(&mut self, id: &SessionId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.state.session(id).cloned() else { return };
        let transcript = agent_ui::persistence::sessions_dir().and_then(|dir| agent_ui::persistence::load(&dir, &id.0));
        let Some(transcript) = transcript.filter(|transcript| !transcript.entries.is_empty()) else {
            notifications::info(cx, "This session has nothing to fork yet");
            return;
        };
        let title = agent_ui::summary::fork_title(&session.title);
        self.fork_session(id, &title, &transcript, window, cx);
    }

    /// Shares the file in front, or its selected code, to the web (`shareEditor`).
    fn share_editor(&mut self, selection_only: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = self.active_editor() else { return };
        let draft = {
            let editor = editor.read(cx);
            let path = editor.path().to_string_lossy().into_owned();
            let title = editor.path().file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_else(|| path.clone());
            let ((start, _), _, selected) = editor.selection_points();
            if selection_only && selected.is_empty() {
                return;
            }
            let selection = selection_only.then_some((start, selected));
            collaboration::sharing::editor_draft(&path, &title, editor.language_name(), editor.text(), selection)
        };
        let dialog = cx.new(|cx| collaboration::ShareDialog::new(draft, window, cx));
        self.open_modal(dialog, window, cx);
    }

    /// Opens the session in front as a team share, ready to hand off or ask for a review.
    fn send_session_to_team(&mut self, send: collaboration::SendTo, cx: &mut Context<Self>) {
        let Some(session) = self.state.focused_session().cloned() else { return };
        self.pending_team_send = Some(send);
        let (id, title) = (session.id.0.clone(), session.title.clone());
        self.update_state(cx, |state| state.open_resource("team-session", &id, &title));
    }

    /// The account menu, floating from the avatar at the foot of the activity bar.
    fn toggle_account_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.account_menu.take().is_some() {
            cx.notify();
            return;
        }
        let reopened = self.account_menu_pressed.take().is_some_and(|(position, at)| {
            let moved = window.mouse_position() - position;
            at.elapsed() < std::time::Duration::from_millis(1500) && moved.x.abs() < px(12.) && moved.y.abs() < px(12.)
        });
        if reopened {
            return;
        }
        let menu = cx.new(|cx| account::AccountMenu::new(window, cx));
        let dismiss = cx.subscribe_in(&menu, window, |this, menu, _: &DismissEvent, window, cx| {
            if menu.read(cx).dismissed_by_press() {
                this.account_menu_pressed = Some((window.mouse_position(), web_time::Instant::now()));
            }
            this.account_menu = None;
            this.restore_focus(window, cx);
            cx.notify();
        });
        let events = cx.subscribe_in(&menu, window, |this, _, event: &account::AccountMenuEvent, window, cx| {
            this.account_menu = None;
            match event {
                account::AccountMenuEvent::OpenSettings(page) => this.open_settings_page(*page, window, cx),
                account::AccountMenuEvent::OpenTeam => this.update_state(cx, |state| state.open_resource("team", "", "Team")),
                account::AccountMenuEvent::SendFeedback => {
                    let dialog = cx.new(|cx| account::FeedbackDialog::new(env!("CARGO_PKG_VERSION"), window, cx));
                    this.open_modal(dialog, window, cx);
                }
            }
            cx.notify();
        });
        self.remember_focus(window, cx);
        window.focus(&menu.focus_handle(cx), cx);
        self.account_menu = Some((menu, vec![dismiss, events]));
        cx.notify();
    }

    /// The Run and Debug view of the project in front, made when first needed.
    pub(crate) fn ensure_debugger(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<Entity<debugger_ui::DebuggerView>> {
        let root = PathBuf::from(&self.state.active_project()?.path);
        if let Some((debugger, _)) = &self.debugger {
            return Some(debugger.clone());
        }
        let debugger = cx.new(|cx| debugger_ui::DebuggerView::new(root, window, cx));
        // The custom debug command and an adapter's `runInTerminal` run in a terminal tab.
        debugger.update(cx, |debugger, _| {
            debugger.set_run_in_terminal(Some(Rc::new(|request: dap::RunInTerminal, cx: &mut App| {
                workbench_api::run_in_terminal(cx, run_in_terminal_command(&request), request.cwd.clone());
                Ok(None)
            })))
        });
        let subscription = cx.subscribe_in(&debugger, window, |this, _, event: &debugger_ui::DebuggerViewEvent, window, cx| match event {
            debugger_ui::DebuggerViewEvent::OpenLocation { path, line } => this.open_file_at(path.clone(), Some(*line), None, cx),
            debugger_ui::DebuggerViewEvent::ShowPicker(picker) => this.open_modal(picker.clone(), window, cx),
        });
        self.debugger = Some((debugger.clone(), subscription));
        Some(debugger)
    }

    /// Run and Debug in the bottom pane (`openDebuggerPane`); `toggle` puts it away when it shows.
    pub(crate) fn show_debugger_pane(&mut self, toggle: bool, window: &mut Window, cx: &mut Context<Self>) {
        if toggle && self.state.layout.bottom_pane_visible && self.state.layout.bottom_tab == workspace::BottomTab::Debugger {
            self.bottom_full_screen = false;
            self.update_state(cx, |state| state.layout.bottom_pane_visible = false);
            self.restore_focus(window, cx);
            return;
        }
        let Some(debugger) = self.ensure_debugger(window, cx) else {
            notifications::info(cx, "Open a project to debug it");
            return;
        };
        self.update_state(cx, |state| state.show_bottom_tab(workspace::BottomTab::Debugger));
        window.focus(&debugger.focus_handle(cx), cx);
    }

    /// Moves a centre tab into the bottom pane's groups and shows them.
    pub(crate) fn move_tab_to_bottom(&mut self, group: u64, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.tab_drop_zone = None;
        if self.state.layout.bottom_tab == workspace::BottomTab::Terminal
            && let Some(item @ TabItem::Resource { kind, .. }) = self.state.centre_panes().and_then(|p| p.group(group)).and_then(|g| g.tabs.tabs.get(index))
            && kind == "terminal"
        {
            let key = centre_views::view_key(group, item);
            if let Some(panel) = self.centre_views.get(&key).and_then(|v| v.view.clone().downcast::<TerminalPanel>().ok())
                && let Some(moved) = panel.update(cx, |panel, cx| panel.take_active_terminal(window, cx))
            {
                self.ensure_terminal(window, cx).update(cx, |panel, cx| panel.adopt(moved, window, cx));
            }
            return;
        }
        self.update_state(cx, |state| {
            if state.move_tab_to_bottom(group, index) {
                state.show_bottom_tab(workspace::BottomTab::Buffers);
            }
        });
    }

    /// Toggles a breakpoint on the line the cursor is on in the file in front.
    fn toggle_breakpoint(&mut self, _: &ToggleBreakpoint, _: &mut Window, cx: &mut Context<Self>) {
        let Some(panes) = self.state.focused_panes() else { return };
        let Some(group) = panes.group(panes.active) else { return };
        let Some(workspace::TabItem::File { path }) = group.tabs.active_item() else { return };
        let key = centre_views::view_key(group.id, &workspace::TabItem::File { path: path.clone() });
        let Some(editor) = self.centre_views.get(&key).and_then(|view| view.editor.clone()) else { return };
        // The editor counts lines from 1, breakpoints from 0.
        let row = editor.read(cx).cursor_position().0.saturating_sub(1);
        let path = PathBuf::from(path);
        let store = dap::BreakpointStore::global(cx);
        store.update(cx, |store, cx| {
            store.toggle(&path, row as u32, cx);
        });
    }

    /// Files are saved at once. Untitled documents then ask for a path one after another, oldest
    /// first, until one is cancelled.
    fn save_all(&mut self, _: &SaveAll, _: &mut Window, cx: &mut Context<Self>) {
        let editors: Vec<_> = self.centre_views.values().filter_map(|view| view.editor.clone()).collect();
        let mut untitled = std::collections::BTreeMap::new();
        for editor in editors {
            let read = editor.read(cx);
            if !read.is_untitled() {
                editor.update(cx, |editor, cx| editor.save_if_dirty(cx));
            } else if read.is_dirty() {
                // By path: a document open in two splits asks once.
                untitled.insert(read.path().to_path_buf(), editor);
            }
        }
        if untitled.is_empty() {
            return;
        }
        cx.spawn(async move |_, cx| {
            for editor in untitled.into_values() {
                if !editor.update(cx, |editor, cx| editor.ask_where_to_save(cx)).await {
                    break;
                }
            }
        })
        .detach();
    }

    pub fn has_modal(&self) -> bool {
        self.modal.is_some()
    }

    // Menus.

    fn show_menu(
        &mut self,
        key: &str,
        entries: Vec<MenuEntry>,
        position: Point<Pixels>,
        anchor: Anchor,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.open_menu.as_ref().is_some_and(|menu| menu.key.as_ref() == key) {
            self.close_menu(window, cx);
            return;
        }
        self.open_menu = Some(OpenMenu::new(
            key.to_string(),
            entries,
            position,
            anchor,
            window,
            cx,
            |this: &mut Self, _| this.open_menu = None,
        ));
        cx.notify();
    }

    fn menu_is_open(&self, key: &str) -> bool {
        self.open_menu.as_ref().is_some_and(|menu| menu.key.as_ref() == key)
    }

    /// Open project…, then folders opened before that are not open now.
    fn add_project_entries(&self, cx: &mut Context<Self>) -> Vec<MenuEntry> {
        let weak = cx.weak_entity();
        let mut entries: Vec<MenuEntry> = vec![
            MenuItem::new("Open project…")
                .icon(ui::IconName::FolderOpen)
                .shortcut(self.platform.shortcut("⌘O", "Ctrl+O"))
                .on_select({
                    let weak = weak.clone();
                    move |_, cx| {
                        weak.update(cx, |this, cx| this.prompt_open_project(cx)).ok();
                    }
                })
                .into(),
            MenuItem::new("Open remote…")
                .icon(ui::IconName::Remote)
                .on_select({
                    let weak = weak.clone();
                    move |window, cx| {
                        weak.update(cx, |this, cx| this.show_remote_connections(window, cx)).ok();
                    }
                })
                .into(),
        ];
        let recent: Vec<_> = self
            .state
            .recent_projects
            .iter()
            .filter(|recent| !self.state.projects.iter().any(|project| project.path == recent.path))
            .take(8)
            .cloned()
            .collect();
        if !recent.is_empty() {
            entries.push(MenuEntry::Separator);
            entries.push(MenuEntry::Label("Recent".into()));
            for recent in recent {
                let weak = weak.clone();
                entries.push(
                    MenuItem::new(recent.name.clone())
                        .icon(ui::IconName::Folder)
                        .on_select(move |_, cx| {
                            let path = PathBuf::from(&recent.path);
                            weak.update(cx, |this, cx| this.open_project_path(path, cx)).ok();
                        })
                        .into(),
                );
            }
        }
        entries
    }

    /// What the Sessions list offers: starting one, and the places the agents' own work is kept.
    /// Nothing about the project — a list of sessions is no place to reveal a folder, copy its
    /// path or pick its icon, and the project's own menu in the title strip has all of that.
    pub(crate) fn session_list_menu_entries(&self, cx: &mut Context<Self>) -> Vec<MenuEntry> {
        let weak = cx.weak_entity();
        let project = self.state.active_project().cloned();
        let mut entries: Vec<MenuEntry> = vec![
            MenuItem::new("New session")
                .icon(ui::IconName::Plus)
                .on_select({
                    let weak = weak.clone();
                    let id = project.as_ref().map(|project| project.id.clone());
                    move |_, cx| {
                        weak.update(cx, |this, cx| this.start_session(id.clone(), cx)).ok();
                    }
                })
                .into(),
            MenuItem::new("New folder")
                .icon(ui::IconName::FolderPlus)
                .on_select({
                    let weak = weak.clone();
                    move |window, cx| {
                        weak.update(cx, |this, cx| this.new_session_folder(window, cx)).ok();
                    }
                })
                .into(),
        ];
        if let Some(project) = project.filter(|project| !project.is_remote()) {
            let path = project.path.clone();
            let tool = |label: &'static str, icon: ui::IconName, kind: &'static str, title: &'static str| -> MenuEntry {
                let weak = weak.clone();
                let path = path.clone();
                MenuItem::new(label)
                    .icon(icon)
                    .on_select(move |_, cx| {
                        weak.update(cx, |this, cx| this.update_state(cx, |state| state.open_resource(kind, &path, title))).ok();
                    })
                    .into()
            };
            entries.push(MenuEntry::Separator);
            entries.push(tool("Memory", ui::IconName::Brain, agent_ui::memory::RESOURCE_KIND, "Memory"));
            entries.push(tool("Skills", ui::IconName::BookOpen, agent_ui::skills::RESOURCE_KIND, "Skills"));
        }
        // History opens a tab of its own: every session, with the archived ones on a second
        // shelf of the same page, so the menu needs no separate Archived row.
        entries.push(
            MenuItem::new("History")
                .icon(ui::IconName::History)
                .on_select({
                    let weak = weak.clone();
                    move |_, cx| {
                        weak.update(cx, |this, cx| this.open_session_history(false, cx)).ok();
                    }
                })
                .into(),
        );
        // Your machines and your accounts, each a page in the centre.
        #[cfg(not(target_family = "wasm"))]
        entries.push(
            MenuItem::new("Devices")
                .icon(ui::IconName::Laptop)
                .on_select({
                    let weak = weak.clone();
                    move |_, cx| {
                        weak.update(cx, |this, cx| this.open_page(crate::pages::DEVICES_KIND, "Devices", cx)).ok();
                    }
                })
                .into(),
        );
        entries.push(
            MenuItem::new("Accounts")
                .icon(ui::IconName::UserCircle)
                .on_select(move |_, cx| {
                    weak.update(cx, |this, cx| this.open_accounts_page(cx)).ok();
                })
                .into(),
        );
        entries
    }

    pub(crate) fn project_menu_entries(&self, id: &ProjectId, cx: &mut Context<Self>) -> Vec<MenuEntry> {
        let weak = cx.weak_entity();
        let Some(project) = self.state.project(id).cloned() else { return Vec::new() };
        let path = project.path.clone();
        let mut entries: Vec<MenuEntry> = Vec::new();
        if !project.is_remote() && self.platform != Platform::Web {
            let path = path.clone();
            entries.push(
                MenuItem::new(match self.platform {
                    Platform::Mac => "Reveal in Finder",
                    Platform::Windows => "Reveal in File Explorer",
                    _ => "Reveal in file manager",
                })
                .icon(ui::IconName::FolderOpen)
                .on_select(move |_, cx| {
                    if let Err(error) = file_tree::reveal(std::path::Path::new(&path), cx) {
                        notifications::info(cx, error);
                    }
                })
                .into(),
            );
        }
        entries.push(
            MenuItem::new("Copy path")
                .icon(ui::IconName::Copy)
                .on_select({
                    let path = path.clone();
                    move |_, cx| cx.write_to_clipboard(ClipboardItem::new_string(path.clone()))
                })
                .into(),
        );
        if !project.is_remote() {
            let id = id.clone();
            let weak = weak.clone();
            entries.push(
                MenuItem::new("Select project icon…")
                    .icon(ui::IconName::Image)
                    .on_select(move |window, cx| {
                        weak.update(cx, |this, cx| this.show_project_icon_picker(&id, window, cx)).ok();
                    })
                    .into(),
            );
        }
        let id = id.clone();
        entries.push(
            MenuItem::new("Close project")
                .icon(ui::IconName::X)
                .on_select(move |window, cx| {
                    let id = id.clone();
                    weak.update(cx, |this, cx| this.close_tabs_guarded(move |state| state.close_project(&id), window, cx)).ok();
                })
                .into(),
        );
        entries
    }

    /// A session's actions (`SessionSidebarRow`): its More actions menu (`context` false) holds
    /// Open in New Window, Fork, Pin, Rename and Mark as Unread; then what the conversation can
    /// be turned into -- Copy as Markdown, Copy Working Directory, Export and Share -- then Move
    /// to Project, Archive and Delete. The right-click menu leads with Open, and while the
    /// session is in another window only Open and Open in New Window work.
    ///
    /// Each row carries the letter that picks it while the menu is open (`MenuItem::key`), so the
    /// common ones are one keystroke from the menu being up.
    fn session_menu_entries(&self, id: &SessionId, context: bool, cx: &mut Context<Self>) -> Vec<MenuEntry> {
        let weak = cx.weak_entity();
        let Some(session) = self.state.session(id) else { return Vec::new() };
        let pinned = session.pinned;
        let archived = session.archived_at.is_some();
        let title = session.title.clone();
        let unread = session.unread;
        let in_front = self.state.focused_session().is_some_and(|front| front.id == *id);
        let workspace_path = session.workspace_path.clone();
        let elsewhere = context && crate::detached::session_is_detached(&id.0, cx);
        let item = |label: &'static str, icon: ui::IconName, change: fn(&mut WorkspaceState, &SessionId)| {
            let weak = weak.clone();
            let id = id.clone();
            MenuItem::new(label).icon(icon).disabled(elsewhere).on_select(move |_, cx| {
                weak.update(cx, |this, cx| this.update_state(cx, |state| change(state, &id))).ok();
            })
        };
        // What the conversation itself can be turned into: these read the history from disk, so
        // they work on a row whose session is not open.
        let act = |label: &'static str, icon: ui::IconName, key: char, run: fn(&mut Self, &SessionId, &mut Window, &mut Context<Self>)| {
            let weak = weak.clone();
            let id = id.clone();
            MenuItem::new(label).icon(icon).key(key).disabled(elsewhere).on_select(move |window, cx| {
                weak.update(cx, |this, cx| run(this, &id, window, cx)).ok();
            })
        };
        let new_window = {
            let weak = weak.clone();
            let id = id.clone();
            MenuItem::new("Open in New Window").icon(ui::IconName::WindowExpand).key('w').on_select(move |_, cx| {
                weak.update(cx, |this, cx| this.move_session_to_new_window(&id, cx)).ok();
            })
        };
        let rename = {
            let weak = weak.clone();
            let id = id.clone();
            MenuItem::new("Rename").icon(ui::IconName::PencilLine).key('r').disabled(elsewhere).on_select(move |window, cx| {
                weak.update(cx, |this, cx| this.start_session_rename(&id, window, cx)).ok();
            })
        };
        // The folder the session works in, for pasting into a terminal. A chat that belongs to no
        // folder has nothing to copy, so the row is disabled rather than copying an empty string.
        let copy_directory = {
            let path = workspace_path.clone();
            MenuItem::new("Copy Working Directory")
                .icon(ui::IconName::FolderOpen)
                .key('d')
                .disabled(elsewhere || path.is_none())
                .on_select(move |_, cx| {
                    let Some(path) = path.clone() else { return };
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(path));
                    session_notice(cx, "Working directory copied", None);
                })
        };
        // Move to Project lists the projects the workspace knows, with the one the session is
        // already in marked, and "No Project" for a chat that belongs to none.
        let move_to_project = {
            let current = session.project.clone();
            let mut rows: Vec<MenuEntry> = Vec::new();
            let row = |label: String, project: Option<workspace::ProjectId>, checked: bool| {
                let weak = weak.clone();
                let id = id.clone();
                MenuItem::new(label).checked(checked).on_select(move |_, cx| {
                    let project = project.clone();
                    let id = id.clone();
                    weak.update(cx, |this, cx| this.update_state(cx, |state| state.set_session_project(&id, project.clone()))).ok();
                })
            };
            rows.push(row("No Project".to_string(), None, current.is_none()).into());
            if !self.state.projects.is_empty() {
                rows.push(MenuEntry::Separator);
            }
            for project in &self.state.projects {
                rows.push(row(project.name.clone(), Some(project.id.clone()), current.as_ref() == Some(&project.id)).into());
            }
            // The project it is in already, on the row itself, so the menu answers "which one?"
            // without the fly-out having to be opened.
            let current_name = current
                .as_ref()
                .and_then(|project| self.state.project(project))
                .map(|project| project.name.clone())
                .unwrap_or_else(|| "None".to_string());
            MenuItem::new("Move to Project")
                .icon(ui::IconName::Folder)
                .value(current_name)
                .disabled(elsewhere)
                .submenu(rows)
                .searchable_submenu("Search projects…", "No projects")
        };
        let delete = {
            let weak = weak.clone();
            let id = id.clone();
            MenuItem::new("Delete")
                .icon(ui::IconName::Trash)
                .disabled(elsewhere)
                .on_select(move |window, cx| {
                    let id = id.clone();
                    let title = title.clone();
                    weak.update(cx, |this, cx| this.confirm_delete_session(id, title, window, cx)).ok();
                })
                .destructive()
        };
        let mut entries: Vec<MenuEntry> = Vec::new();
        if context {
            entries.push(item("Open", ui::IconName::ChatBubbleText, |state, id| state.open_session(id)).disabled(false).into());
        }
        entries.push(new_window.into());
        entries.push(act("Fork", ui::IconName::GitBranch, 'f', |this, id, window, cx| this.fork_session_by_id(id, window, cx)).into());
        entries.push(if pinned {
            item("Unpin", ui::IconName::PinSlash, |state, id| state.set_session_pinned(id, false)).key('p').into()
        } else {
            item("Pin", ui::IconName::Pin, |state, id| state.set_session_pinned(id, true)).key('p').into()
        });
        entries.push(rename.into());
        // Marking the session in front unread would be undone by the frame after it, so the row
        // is there and disabled rather than missing: the menu keeps its shape between sessions.
        entries.push(
            item("Mark as Unread", ui::IconName::CircleDot, |state, id| state.set_session_unread(id, true))
                .key('u')
                .disabled(elsewhere || unread || in_front)
                .into(),
        );
        entries.push(MenuEntry::Separator);
        entries.push(act("Copy as Markdown", ui::IconName::Copy, 'm', |this, id, _, cx| this.copy_session_markdown(id, cx)).into());
        entries.push(copy_directory.into());
        entries.push(act("Export…", ui::IconName::Download, 'e', |this, id, _, cx| this.export_session(id, cx)).into());
        entries.push(act("Share…", ui::IconName::Upload, 's', |this, id, window, cx| this.share_session_by_id(id, window, cx)).into());
        entries.push(MenuEntry::Separator);
        entries.push(move_to_project.into());
        entries.extend(self.move_to_folder_entry(id, elsewhere, cx).map(MenuEntry::from));
        entries.push(if archived {
            item("Restore", ui::IconName::ArrowCounterClockwise, |state, id| state.archive_session(id, false)).key('a').into()
        } else {
            item("Archive", ui::IconName::Archive, |state, id| state.archive_session(id, true)).key('a').into()
        });
        entries.push(MenuEntry::Separator);
        entries.push(delete.into());
        entries
    }

    /// Asks before deleting a session (`confirmDeleteChat`).
    fn confirm_delete_session(&mut self, id: SessionId, title: String, window: &mut Window, cx: &mut Context<Self>) {
        let weak = cx.weak_entity();
        let dialog = ui::AlertDialog::confirm(
            "Delete Session",
            format!("Delete \u{201c}{title}\u{201d}? This cannot be undone."),
            ui::ConfirmOptions { confirm_label: "Delete".into(), destructive: true, ..Default::default() },
            move |_, cx| {
                weak.update(cx, |this, cx| this.delete_sessions(std::slice::from_ref(&id), cx)).ok();
            },
            cx,
        );
        self.open_modal(dialog, window, cx);
    }

    // Window chrome.

    /// Makes an element a place to drag the window from, as the title rows are. Controls inside
    /// one go through [`over_drag_region`].
    fn drag_region<E: InteractiveElement + StatefulInteractiveElement>(&self, element: E, cx: &mut Context<Self>) -> E {
        element
            .window_control_area(gpui::WindowControlArea::Drag)
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, _| this.should_move_window = true))
            .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, _| this.should_move_window = false))
            .on_mouse_move(cx.listener(|this, _: &MouseMoveEvent, window, cx| {
                if this.should_move_window {
                    this.should_move_window = false;
                    // A tab being dragged (started by the tab, which sees the move first) is not a window drag.
                    if !cx.has_active_drag() {
                        window.start_window_move();
                    }
                }
            }))
            .on_click(|event, window, _| {
                if event.click_count() == 2 && cfg!(target_os = "macos") {
                    window.titlebar_double_click();
                }
            })
    }

    fn end_drag(&mut self, _: &gpui::MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.drag.take().is_some() {
            self.save();
            cx.notify();
        }
    }

    fn on_drag_move(&mut self, event: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(drag) = self.drag else { return };
        if !event.dragging() {
            self.drag = None;
            self.save();
            cx.notify();
            return;
        }
        let viewport = window.viewport_size();
        // On the right a column grows as its edge moves left.
        let direction = if settings::sidebar_on_right(cx) { -1. } else { 1. };
        match drag {
            Drag::Sidebar { start_x, start_width, last_width } => {
                let narrow = Self::is_narrow(window);
                // Over a narrow window the sidebar floats, so it may cover what the centre would
                // need beside it, up to what still fits once the window is wide again.
                let room = if narrow { metrics::narrow_window() } else { viewport.width };
                let max = f32::from(room - metrics::min_centre_width() - metrics::rail_control())
                    .min(f32::from(viewport.width - metrics::rail_control() * 2.))
                    .max(200.);
                let pulled = start_width + direction * f32::from(event.position.x - start_x);
                let width = dragged_sidebar_width(pulled, f32::from(metrics::sidebar_min_width()), max);
                if narrow {
                    self.sidebar_overlay_open = width.is_some();
                } else {
                    if width.is_none() && self.state.layout.sidebar_visible {
                        self.sidebar_closing_width = Some(self.state.layout.sidebar_width);
                    }
                    self.state.layout.sidebar_visible = width.is_some();
                }
                self.state.layout.sidebar_width = width.unwrap_or(last_width);
            }
            Drag::Split { split, horizontal, start, start_ratio } => {
                let size = self.split_sizes.borrow().get(&split).copied().unwrap_or(px(0.));
                if size > px(0.) {
                    let position = if horizontal { event.position.x } else { event.position.y };
                    let ratio = start_ratio + f32::from(position - start) / f32::from(size);
                    self.state.set_split_ratio(split, ratio);
                }
            }
            Drag::BottomPane { start_y, start_height } => {
                let max = f32::from(viewport.height * 0.8);
                let height = (start_height - f32::from(event.position.y - start_y)).clamp(120., max);
                self.state.layout.bottom_pane_height = height;
            }
        }
        cx.notify();
    }
}

impl Workbench {
    fn render_workspace(&mut self, window: &mut Window, cx: &mut Context<Self>) -> gpui::Div {
        let narrow = Self::is_narrow(window);
        // A full-screen editor group takes the whole workbench, sidebars included.
        let pane_fullscreen = self
            .fullscreen_group
            .is_some_and(|group| self.state.centre_panes().is_some_and(|panes| panes.group(group).is_some()));
        // The sidebar and the bottom pane slide; both are still drawn on the way out, so the
        // frame they are leaving counts them in the layout until they have gone.
        let sidebar_open = self.state.layout.sidebar_visible && !narrow && !pane_fullscreen;
        self.sidebar_motion.frame(sidebar_open, window);
        if sidebar_open {
            self.sidebar_closing_width = None;
        }
        self.bottom_motion.frame(self.state.layout.bottom_pane_visible && !self.centre_maximized, window);
        let sidebar_column = sidebar_open || self.sidebar_motion.visible();
        // The sidebar's side: on the right the rail, the sidebar and the secondary column are
        // mirrored, each row reversed rather than built a second time.
        let right = settings::sidebar_on_right(cx);
        let window_tabs = self.window_tabs(window, cx);
        // With window tabs, the traffic lights sit in the tab row above the workbench.
        let traffic_lights = self.platform.has_traffic_lights() && !window.is_fullscreen() && window_tabs.is_empty();

        // The window chrome frames the workbench: a title strip the whole way across, then the
        // activity bar beside the shell. The window controls live in the strip, so no pane has to
        // keep a row clear for them.
        // The chrome panels (the sidebar) sit on the window plane beside
        // the rail, with no surface of their own: the rail, the sidebar and the title strip read
        // as one page. Only the centre is a panel, and its border is what divides the two.
        //
        // With one editor group, its tabs stand in the title bar over the centre card, as a
        // browser's stand over the page: the card loses its top edge and the strip draws the line
        // the tab in front opens into. The card is built first so the strip can be had from it.
        let bottom_full_screen = self.bottom_full_screen && self.state.layout.bottom_pane_visible;
        let tabs_in_title = !bottom_full_screen && self.state.centre_panes().is_some_and(|panes| panes.groups.len() == 1);
        self.tabs_in_title.set(tabs_in_title);
        *self.title_strip.borrow_mut() = None;
        let border = gpui::px(settings::get(cx).shell_border_width as f32);
        let edges = self.centre_edges.clone();
        let measure = gpui::canvas(
            move |bounds, window, _| {
                // The card's outer edges: the measure lies inside its border.
                let measured = (bounds.left() - border, bounds.right() + border);
                if edges.get() != measured {
                    edges.set(measured);
                    window.refresh();
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .size_full();
        let centre = self.render_centre(window, cx).into_any_element();
        let centre_card = ui::shell(cx, border).relative().child(centre).child(measure);
        self.tabs_in_title.set(false);
        let title_strip = self.title_strip.borrow_mut().take();

        let leading = self.render_title_leading(sidebar_column, traffic_lights, window_tabs.is_empty() && self.platform != Platform::Web, window, cx);
        // The controls stand in the band a title-bar tab fills -- from its top down to the card's
        // line, which the tab's foot covers -- so they centre with the tabs and the window buttons.
        let band = |row: gpui::Div| row.h(metrics::chrome_tab()).flex().items_center().gap(metrics::chrome_gap());
        let title_row = div()
            .id("title-row")
            .relative()
            .h(metrics::pane_header())
            .w_full()
            .flex_none()
            .flex()
            .items_start()
            .pt(metrics::title_row_top() + border)
            .pr(metrics::workbench_gap())
            .child(leading);
        // The strip is laid over the title row and the card's top edge, after both, so the tab in
        // front paints over the card's line and opens into it. It starts past the card's rounded
        // corner, so the curve at the first tab's foot never meets the corner's.
        let (title_row, title_strip) = match title_strip {
            Some((tabs, actions)) => {
                let (left, _) = self.centre_edges.get();
                let start = (left + metrics::island_radius()).max(self.title_leading_end.get());
                let height = metrics::pane_header();
                let strip = div()
                    .absolute()
                    .top_0()
                    .left(start)
                    .right_0()
                    .h(height + border)
                    .pr(metrics::workbench_gap())
                    .flex()
                    .items_start()
                    .gap(metrics::chrome_gap())
                    .child(div().flex().flex_1().min_w_0().h_full().child(tabs))
                    .child(
                        band(div().mt(metrics::title_row_top() + border))
                            .child(actions)
                            .children(self.render_title_trailing(cx))
                            .children(self.render_title_sign_in(cx))
                            .children(self.render_window_controls(window, cx)),
                    );
                (title_row, Some(strip))
            }
            None => (
                title_row.child(div().flex_1().min_w_0()).child(
                    band(div())
                        .children(self.render_title_trailing(cx))
                        .children(self.render_title_sign_in(cx))
                        .children(self.render_window_controls(window, cx)),
                ),
                None,
            ),
        };
        let title_row = self.drag_region(title_row, cx);
        let shell = div()
            .relative()
            .flex()
            .flex_row()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .when(right, |this| this.flex_row_reverse())
            .when(sidebar_column, |this| this.child(self.render_sidebar_column(window, cx)))
            .child(centre_card)
            .when(!pane_fullscreen && (sidebar_column || (narrow && self.sidebar_overlay_open)), |shell| {
                let line = cx.theme().colors.divider;
                let clear = gpui::Hsla { a: 0., ..line };
                let fade = |angle| div().w_full().h(gpui::relative(0.16)).bg(gpui::linear_gradient(
                    angle, gpui::linear_color_stop(clear, 0.), gpui::linear_color_stop(line, 1.),
                ));
                shell.child(
                    div()
                        .absolute()
                        .when(right, |this| this.right(metrics::workbench_gap() * -0.5))
                        .when(!right, |this| this.left(metrics::workbench_gap() * -0.5))
                        .top_0()
                        .bottom_0()
                        .w(gpui::px(1.))
                        .flex()
                        .flex_col()
                        .opacity(if narrow { 1. } else { self.sidebar_motion.value() })
                        .child(fade(180.))
                        .child(div().flex_1().bg(line))
                        .child(fade(0.)),
                )
            })
            .children(self.render_sidebar_overlay(narrow, window, cx))
            .when(!pane_fullscreen && !sidebar_column, |this| this.child(self.render_sidebar_edge(narrow, cx)));
        let body = div()
            .relative()
            .flex()
            .flex_row()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .rounded_b(metrics::island_radius() + metrics::workbench_gap())
            .px(metrics::workbench_gap())
            .pb(metrics::workbench_gap())
            .gap(metrics::workbench_gap())
            .when(right, |this| this.flex_row_reverse())
            .when(!pane_fullscreen, |this| this.child(self.render_activity_bar(window, cx)))
            .child(shell);

        let window_tab_row = (!window_tabs.is_empty()).then(|| self.render_window_tabs(window_tabs, window, cx));
        div()
            .relative()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .children(window_tab_row)
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .child(title_row)
                    .child(body)
                    .children(title_strip),
            )
    }

    fn render_settings_drawer(&self, amount: f32, window: &Window, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let title = div()
            .id("settings-title")
            .absolute()
            .top_0()
            .w_full()
            .h(metrics::pane_header())
            .flex()
            .items_center()
            // Level with the window buttons, on the title row's centre line.
            .pt(metrics::title_row_top())
            .pr(metrics::workbench_gap())
            .child(div().flex_1())
            .children(self.render_window_controls(window, cx));
        div()
            .id("settings-drawer")
            .role(gpui::Role::Dialog)
            .aria_label("Settings")
            .absolute()
            .top_0()
            .left(metrics::pane_header() * (1. - amount))
            .size_full()
            .opacity(amount)
            .occlude()
            .children(self.settings_panel.as_ref().map(|(view, _)| view.clone()))
            .child(self.drag_region(title, cx))
    }
}

impl Render for Workbench {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !cx.has_active_drag() {
            self.tab_hover = None;
            self.outgoing_drag = None;
            self.tab_drop_zone = None;
            self.folder_drop = None;
            self.folder_spring = None;
        }
        if self.folder_picker_requested {
            self.open_folder_picker(window, cx);
        }
        self.sync_tool_views(window, cx);
        self.sync_window_label(window, cx);
        self.sync_document_state(window);
        self.publish_editor_index(window, cx);
        let theme = cx.theme().clone();
        self.centre_traffic_lights(window);
        let dragging = self.drag.is_some();
        if theme::accessibility(cx).reduce_motion {
            self.settings_motion = ui::Transition::new(self.settings_open);
        }
        let amount = self.settings_motion.frame(self.settings_open, window);
        let workspace = (amount < 1.).then(|| self.render_workspace(window, cx).opacity(1. - amount));
        let drawer = (self.settings_open || amount > 0.).then(|| self.render_settings_drawer(amount, window, cx));

        let root = div()
            .id("workbench")
            .group("workbench")
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::release_outside))
            // `App` is on every window root, workbench or detached, so a binding that holds
            // anywhere reaches this window too; `Workbench` is what `when` clauses name.
            .key_context(keymap::when::WORKBENCH_CONTEXT)
            .track_focus(&self.focus_handle)
            .map(|this| more_commands::handlers(this, cx))
            .map(|this| bookmark_commands::handlers(this, cx))
            .map(|this| agent_commands::handlers(this, cx))
            .map(|this| git_commands::handlers(this, self.state.active_project().map(|project| std::path::Path::new(&project.path)), window.is_window_active(), cx))
            .on_action(cx.listener(Self::toggle_sidebar))
            .on_action(cx.listener(Self::toggle_terminal))
            .on_action(cx.listener(Self::new_session))
            .on_action(cx.listener(Self::new_session_folder_action))
            .on_action(cx.listener(Self::open_project))
            .on_action(cx.listener(Self::open_remote))
            .on_action(cx.listener(|this, _: &ShowProjectPicker, window, cx| this.show_project_picker(ProjectPickerStep::Picker, window, cx)))
            .on_action(cx.listener(|this, _: &NewProject, window, cx| this.show_project_picker(ProjectPickerStep::NewProject, window, cx)))
            .on_action(cx.listener(|this, _: &CloseWindow, window, cx| this.request_close(CloseIntent::Close, window, cx)))
            .on_action(cx.listener(|this, _: &Quit, window, cx| {
                close_guard::start_quit(window, cx);
                this.request_close(CloseIntent::Quit, window, cx)
            }))
            .on_action(cx.listener(|this, _: &SwitchToTab1, window, cx| this.switch_to_tab(0, window, cx)))
            .on_action(cx.listener(|this, _: &SwitchToTab2, window, cx| this.switch_to_tab(1, window, cx)))
            .on_action(cx.listener(|this, _: &SwitchToTab3, window, cx| this.switch_to_tab(2, window, cx)))
            .on_action(cx.listener(|this, _: &SwitchToTab4, window, cx| this.switch_to_tab(3, window, cx)))
            .on_action(cx.listener(|this, _: &SwitchToTab5, window, cx| this.switch_to_tab(4, window, cx)))
            .on_action(cx.listener(|this, _: &SwitchToTab6, window, cx| this.switch_to_tab(5, window, cx)))
            .on_action(cx.listener(|this, _: &SwitchToTab7, window, cx| this.switch_to_tab(6, window, cx)))
            .on_action(cx.listener(|this, _: &SwitchToTab8, window, cx| this.switch_to_tab(7, window, cx)))
            .on_action(cx.listener(|this, _: &SwitchToTab9, window, cx| this.switch_to_tab(8, window, cx)))
            .on_drop(cx.listener(|this, paths: &gpui::ExternalPaths, _, cx| this.open_dropped_paths(paths.paths(), None, cx)))
            .on_action(cx.listener(Self::close_tab))
            .on_action(cx.listener(Self::show_global_search))
            .on_action(cx.listener(Self::quick_open))
            .on_action(cx.listener(Self::command_palette))
            .on_action(cx.listener(Self::open_settings))
            .on_action(cx.listener(Self::new_terminal_window))
            .on_action(cx.listener(Self::new_settings_window))
            .on_action(cx.listener(Self::new_extensions_window))
            .on_action(cx.listener(Self::select_theme))
            .on_action(cx.listener(|this, _: &ShowAgents, window, cx| this.show_sidebar_view(SidebarView::Agents, window, cx)))
            .on_action(cx.listener(|this, _: &ShowFiles, window, cx| this.show_sidebar_view(SidebarView::Files, window, cx)))
            .on_action(cx.listener(|this, _: &ShowSourceControl, window, cx| this.show_sidebar_view(SidebarView::Git, window, cx)))
            .on_action(cx.listener(|this, _: &ShowGitHub, window, cx| this.show_sidebar_view(SidebarView::GitHub, window, cx)))
            .on_action(cx.listener(|this, _: &ToggleMaximize, _, cx| {
                this.centre_maximized = !this.centre_maximized;
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &CloseProject, window, cx| {
                if let Some(id) = this.state.active_project.clone() {
                    this.close_tabs_guarded(move |state| state.close_project(&id), window, cx);
                }
            }))
            // Forgetting a project is a project action, not one to keep behind a `...` over the
            // sessions list, where it sat next to Rename and New session.
            .on_action(cx.listener(|this, _: &ShowShortcuts, window, cx| {
                let dialog = cx.new(shortcuts_dialog::ShortcutsDialog::new);
                this.open_modal(dialog, window, cx);
            }))
            .on_action(cx.listener(|this, _: &RemoveProject, window, cx| {
                if let Some(id) = this.state.active_project.clone() {
                    this.close_tabs_guarded(move |state| state.remove_project(&id), window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &NewChat, _, cx| this.start_session(None, cx)))
            .on_action(cx.listener(|this, _: &NextTab, window, cx| this.cycle_tab(1, window, cx)))
            .on_action(cx.listener(|this, _: &PreviousTab, window, cx| this.cycle_tab(-1, window, cx)))
            .on_action(cx.listener(|_, _: &ToggleDock, _, cx| agent_ui::toggle_session_side_panel(cx)))
            .on_action(cx.listener(|this, _: &editor::ZoomIn, window, cx| this.zoom_focused_view(Some(true), window, cx)))
            .on_action(cx.listener(|this, _: &editor::ZoomOut, window, cx| this.zoom_focused_view(Some(false), window, cx)))
            .on_action(cx.listener(|this, _: &editor::ResetZoom, window, cx| this.zoom_focused_view(None, window, cx)))
            .on_action(|_: &MinimizeWindow, window, _| window.minimize_window())
            .on_action(|_: &ZoomWindow, window, _| window.zoom_window())
            .on_action(|_: &ToggleFullscreen, window, _| window.toggle_fullscreen())
            .on_action(cx.listener(Self::show_run_actions))
            .on_action(cx.listener(Self::show_local_history))
            .on_action(cx.listener(|this, _: &ShowProblems, _, cx| {
                this.update_state(cx, |state| state.open_resource("problems", "", "Diagnostics"))
            }))
            .on_action(cx.listener(|this, _: &ShowOutline, _, cx| {
                this.update_state(cx, |state| state.open_resource("outline", "", "Outline"))
            }))
            .on_action(cx.listener(|this, _: &ShowSessionHistory, _, cx| this.open_session_history(false, cx)))
            .on_action(cx.listener(|this, _: &ShowMemory, _, cx| {
                let root = this.active_root();
                this.update_state(cx, |state| state.open_resource(agent_ui::memory::RESOURCE_KIND, &root, "Memory"))
            }))
            .on_action(cx.listener(|this, _: &ShowSkills, _, cx| {
                let root = this.active_root();
                this.update_state(cx, |state| state.open_resource(agent_ui::skills::RESOURCE_KIND, &root, "Skills"))
            }))
            .on_action(cx.listener(Self::review_agent_changes))
            .on_action(cx.listener(|this, _: &agent_ui::review::KeepAllAgentChanges, _, cx| this.resolve_all_agent_changes(true, cx)))
            .on_action(cx.listener(|this, _: &agent_ui::review::RejectAllAgentChanges, _, cx| this.resolve_all_agent_changes(false, cx)))
            .on_action(cx.listener(|this, _: &agent_ui::review::KeepAgentHunk, _, cx| this.resolve_agent_hunk(true, cx)))
            .on_action(cx.listener(|this, _: &agent_ui::review::RejectAgentHunk, _, cx| this.resolve_agent_hunk(false, cx)))
            .on_action(cx.listener(|this, _: &NewAthasAgentSession, _, cx| {
                let project = this.state.active_project.clone();
                if agent_ui::builtin::available_provider(cx).is_some() {
                    this.start_agent_draft(project, agent_ui::builtin::AGENT_ID, cx);
                } else {
                    agent_ui::open_agent_integrations(cx);
                }
            }))
            .on_action(cx.listener(|this, _: &SendFeedback, window, cx| {
                let dialog = cx.new(|cx| account::FeedbackDialog::new(env!("CARGO_PKG_VERSION"), window, cx));
                this.open_modal(dialog, window, cx);
            }))
            .on_action(cx.listener(|this, _: &collaboration::OpenTeam, _, cx| {
                this.update_state(cx, |state| state.open_resource("team", "", "Team"))
            }))
            .on_action(cx.listener(Self::share_session))
            .on_action(cx.listener(|this, _: &collaboration::ShareBuffer, window, cx| this.share_editor(false, window, cx)))
            .on_action(cx.listener(|this, _: &collaboration::ShareSelection, window, cx| this.share_editor(true, window, cx)))
            .on_action(cx.listener(|this, _: &collaboration::HandOffSession, _, cx| this.send_session_to_team(collaboration::SendTo::HandOff, cx)))
            .on_action(cx.listener(|this, _: &collaboration::RequestReview, _, cx| this.send_session_to_team(collaboration::SendTo::Review, cx)))
            .on_action(cx.listener(|this, _: &ToggleAccountMenu, window, cx| this.toggle_account_menu(window, cx)))
            .on_action(cx.listener(|this, _: &ShowDebugger, window, cx| this.show_debugger_pane(true, window, cx)))
            .on_action(cx.listener(|this, _: &DebugStart, window, cx| {
                if let Some(debugger) = this.ensure_debugger(window, cx) {
                    debugger.update(cx, |debugger, cx| debugger.start(window, cx));
                    this.show_debugger_pane(false, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &DebugStop, _, cx| {
                if let Some((debugger, _)) = &this.debugger {
                    debugger.update(cx, |debugger, cx| debugger.stop(cx));
                }
            }))
            .on_action(cx.listener(|this, _: &DebugRestart, window, cx| {
                if let Some((debugger, _)) = &this.debugger {
                    debugger.update(cx, |debugger, cx| debugger.restart(window, cx));
                }
            }))
            .on_action(cx.listener(Self::toggle_breakpoint))
            .on_action(cx.listener(Self::save_all))
            .on_action(cx.listener(|this, _: &ShowExtensions, _, cx| {
                this.update_state(cx, |state| state.open_resource("extensions", "", "Integrations"))
            }))
            .on_action(cx.listener(|this, _: &SplitRight, _, cx| {
                this.update_state(cx, |state| {
                    state.split_pane(workspace::SplitAxis::Horizontal);
                })
            }))
            .on_action(cx.listener(|this, _: &SplitDown, _, cx| {
                this.update_state(cx, |state| {
                    state.split_pane(workspace::SplitAxis::Vertical);
                })
            }))
            .on_action(cx.listener(|this, _: &ReopenClosedTab, _, cx| {
                this.update_state(cx, |state| {
                    state.reopen_closed_tab();
                })
            }))
            .on_action(cx.listener(|this, _: &CloseAllTabs, window, cx| this.close_tabs_guarded(|state| state.close_all_tabs(), window, cx)))
            .on_action(cx.listener(|_, _: &ClearNotifications, _, cx| {
                notifications::clear(cx);
                cx.notify();
            }))
            // Docker opens as a command palette page (`docker-command`).
            .on_action(cx.listener(|this, _: &OpenDocker, window, cx| {
                let root = this.state.active_project().filter(|project| !project.is_remote()).map(|project| PathBuf::from(&project.path));
                let picker = docker_view::docker_picker(root, window, cx);
                this.open_modal(picker, window, cx);
            }))
            .on_mouse_move(cx.listener(Self::on_drag_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::end_drag))
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .map(|this| {
                if window.is_fullscreen() || window.is_maximized() {
                    this.rounded(gpui::px(0.))
                } else {
                    this.rounded(metrics::window_radius())
                }
            })
            .overflow_hidden()
            .bg(theme.colors.window)
            .font_family(typography::ui(cx).family)
            .text_size(typography::ui(cx).base())
            .text_color(theme.colors.foreground)
            .when(dragging, |this| this.cursor_col_resize())
            // First, so it lies under everything: the light along the glass.
            // The sidebar floating over a narrow window takes the pointer from what is under it,
            // this root included, so its resize is followed from above it.
            .when(matches!(self.drag, Some(Drag::Sidebar { .. })) && Self::is_narrow(window), |this| {
                this.child(gpui::deferred(
                    div()
                        .absolute()
                        .inset_0()
                        .cursor_col_resize()
                        .on_mouse_move(cx.listener(Self::on_drag_move))
                        .on_mouse_up(MouseButton::Left, cx.listener(Self::end_drag)),
                ))
            })
            .children(ui::glass_light(!(window.is_fullscreen() || window.is_maximized()), cx))
            .children(workspace)
            .children(drawer)
            .children(self.account_menu.as_ref().map(|(menu, _)| {
                let (position, anchor) = crate::activity_bar::account_menu_anchor(window, cx);
                gpui::deferred(
                    gpui::anchored()
                        .position(position)
                        .anchor(anchor)
                        .snap_to_window_with_margin(px(8.))
                        .child(menu.clone()),
                )
                .with_priority(1)
            }))
            .child(self.render_drop_overlay(cx))
            .children(self.render_resize_border(window))
            .children(browser_frame_tracker())
            .children(toast_stack(window, true, cx))
            .children(self.render_zoom_badge(cx))
            .children(self.open_menu.as_ref().map(|menu| menu.render()))
            .children(self.modal.as_ref().map(|(view, _)| {
                let viewport = window.viewport_size();
                // A dialog is centred like every `AppDialog`; pickers sit a tenth down.
                let centred = view.clone().downcast::<account::FeedbackDialog>().is_ok();
                gpui::deferred(
                    div()
                        .id("modal-layer")
                        .absolute()
                        .inset_0()
                        .bg(theme.colors.scrim)
                        // The scrim covers the window, so it takes the mouse with it: without
                        // this the press that closes the modal also lands on whatever is under
                        // it, rows below light up on hover, and the editor's I-beam shows
                        // through the dimmed area, since a cursor is read off the topmost
                        // element that asks for one, not the topmost element.
                        .occlude()
                        .flex()
                        .justify_center()
                        .map(|this| if centred { this.items_center() } else { this.items_start().pt(viewport.height * 0.1) })
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, window, cx| {
                                this.modal = None;
                                this.restore_focus(window, cx);
                                cx.notify();
                            }),
                        )
                        .child(ui::occluder())
                        .child(view.clone()),
                )
                .with_priority(2)
            }));
        self.window_tab_actions(root, cx)
    }
}

/// Drops what a closed window told the other windows of its tab group.
pub fn forget_window(window: gpui::WindowId, cx: &mut App) {
    Workbench::forget_window_label(window, cx);
}

pub(crate) fn bounds_right(bounds: Bounds<Pixels>) -> Pixels {
    bounds.origin.x + bounds.size.width
/// The width a sidebar pulled to `pulled` takes, or `None` once it is pulled in past half its
/// narrowest and shuts.
fn dragged_sidebar_width(pulled: f32, min: f32, max: f32) -> Option<f32> {
    (pulled >= min / 2.).then(|| pulled.min(max).max(min))
}

}

/// A 1px divider between two areas, flush with both, and `grab`, the wider strip that resizes
/// them, laid over it. The strip is deferred so it paints after the areas on both sides: it
/// takes no room of its own, and its hit area wins over theirs.
pub(crate) fn resize_edge(vertical: bool, hairline: gpui::Hsla, grab: gpui::Stateful<gpui::Div>) -> gpui::Div {
    let reach = metrics::workbench_gap();
    let overhang = -(reach - px(1.)) / 2.;
    div()
        .relative()
        .flex_none()
        .bg(hairline)
        .when(vertical, |this| this.w(px(1.)).h_full())
        .when(!vertical, |this| this.h(px(1.)).w_full())
        .child(gpui::deferred(
            grab.absolute()
                .when(vertical, |this| this.top_0().bottom_0().left(overhang).w(reach))
                .when(!vertical, |this| this.left_0().right_0().top(overhang).h(reach)),
        ))
}


/// A control, or a group of them, inside a [`Workbench::drag_region`]. On Windows a drag region
/// answers the system's hit test as the title bar, and the system then runs its own move loop
/// on a press there: the press reached the button, the release never did, and a click on a
/// title-bar button did nothing (#804). Over these the region gives way, so the press is the
/// button's. Elsewhere the region moves the window itself, from a drag rather than a press.
pub(crate) fn over_drag_region<E: InteractiveElement>(element: E) -> E {
    if cfg!(target_os = "windows") { element.occlude() } else { element }
}

/// A workspace with projects and sessions in it, for previews and screenshots.
pub fn demo_state() -> WorkspaceState {
    use workspace::{Session, SessionStatus, now_ms};
    let mut state = WorkspaceState::default();
    let www = state.open_project("/Users/me/Documents/Git/athasdev/www");
    let athas = state.open_project("/Users/me/Documents/Git/athasdev/athas");
    let now = now_ms();
    let session = |id: &str, title: &str, minutes: u64, project: Option<&ProjectId>, status: SessionStatus| Session {
        id: SessionId(id.to_string()),
        title: title.to_string(),
        project: project.cloned(),
        folder: None,
        workspace_path: None,
        additional_folders: None,
        imported_session: None,
        agent: DEFAULT_AGENT.to_string(),
        created_at: now - minutes * 60_000 - 600_000,
        last_activity_at: now - minutes * 60_000,
        message_count: 4,
        pinned: false,
        archived_at: None,
        status,
        unread: false,
        branch: Some("main".to_string()),
    };
    state.insert_session(session("s1", "Fix terminal resize on Windows", 3, Some(&athas), SessionStatus::Running));
    state.insert_session(Session { unread: true, ..session("s2", "Add GPUI shell skeleton", 40, Some(&athas), SessionStatus::ReviewReady) });
    state.insert_session(session("s3", "Refactor dock layout store", 300, Some(&athas), SessionStatus::PrOpen));
    state.insert_session(Session { pinned: true, ..session("s4", "Release checklist", 1000, Some(&athas), SessionStatus::Idle) });
    state.insert_session(session("s5", "Explain ACP bridge", 2000, None, SessionStatus::Idle));
    state.insert_session(session("s6", "Pricing page copy", 90, Some(&www), SessionStatus::Merged));
    // A folder of the Sessions list: pinned, with a colour and a glyph of its own, and one
    // session filed under it.
    let folder = state.create_session_folder("Release 0.2", Some(athas.clone()));
    state.set_session_folder_pinned(&folder, true);
    state.set_session_folder_color(&folder, Some("purple"));
    state.set_session_folder_icon(&folder, Some("Rocket"));
    state.file_session(&SessionId("s3".into()), Some(&folder));
    state.activate_project(&athas);
    state
}

/// The shell line for a debuggee started in a terminal: its environment changes, then its
/// arguments, each quoted for a POSIX shell.
fn run_in_terminal_command(request: &dap::RunInTerminal) -> String {
    fn quote(arg: &str) -> String {
        if !arg.is_empty() && arg.chars().all(|c| c.is_ascii_alphanumeric() || "-_./=:@%+,".contains(c)) {
            arg.to_string()
        } else {
            format!("'{}'", arg.replace('\'', "'\\''"))
        }
    }
    let mut parts: Vec<String> = Vec::new();
    if !request.env.is_empty() {
        parts.push("env".into());
        for (key, value) in &request.env {
            match value {
                Some(value) => parts.push(quote(&format!("{key}={value}"))),
                None => {
                    parts.push("-u".into());
                    parts.push(quote(key));
                }
            }
        }
    }
    parts.extend(request.args.iter().map(|arg| quote(arg)));
    parts.join(" ")
}

#[cfg(test)]
mod run_in_terminal_tests {
    #[test]
    fn quotes_arguments_and_environment() {
        let request = dap::RunInTerminal {
            title: None,
            cwd: None,
            args: vec!["node".into(), "app.js".into(), "it's here".into()],
            env: vec![("PORT".into(), Some("3000".into())), ("DEBUG".into(), None)],
        };
        assert_eq!(super::run_in_terminal_command(&request), "env PORT=3000 -u DEBUG node app.js 'it'\\''s here'");
    }
}

/// The toasts, bottom right, in the window that shows them: the one last brought to the front,
/// workbench or detached, as each of the original's windows has its own toaster.
///
/// Every message of the app lands here, in one place. Like Sonner: the newest toast in front with
/// the older ones peeking above it as narrower cards; under the pointer the stack spreads out to
/// show them all. A toast slides up and fades in as it arrives.
pub(crate) fn toast_stack(window: &Window, workbench: bool, cx: &mut App) -> Option<gpui::AnyElement> {
    use gpui::{Animation, AnimationExt as _};

    if !windows::shows_toasts(window.window_handle().window_id(), workbench, cx) {
        return None;
    }
    let store = cx.try_global::<notifications::Notifications>()?;
    // Oldest first, as they arrived; the newest is the last.
    let toasts: Vec<notifications::Notification> = store.toasts().cloned().collect();
    if toasts.is_empty() {
        return None;
    }
    let expanded = toasts.len() == 1 || cx.try_global::<notifications::ToastStackHover>().is_some_and(|hover| hover.0);
    let theme = cx.theme().clone();
    let toast = |toast: &notifications::Notification, cx: &mut App| {
        let id = toast.id.clone();
        let card = notifications::render_toast(
            toast,
            move |window, cx| {
                notifications::close_toast(cx, &id);
                window.refresh();
            },
            cx,
        );
        div().child(card).with_animation(
            gpui::ElementId::Name(format!("toast-in-{}", toast.id).into()),
            Animation::new(std::time::Duration::from_millis(220)).with_easing(gpui::ease_out_quint()),
            |this, delta| this.opacity(delta).mt(px((1. - delta) * 16.)),
        )
    };
    let stack = if expanded {
        div().flex().flex_col().gap(metrics::space_md()).children(toasts.iter().map(|item| toast(item, cx)).collect::<Vec<_>>()).into_any_element()
    } else {
        let newest = toasts.last()?;
        let behind = toasts.len().saturating_sub(1).min(2);
        // Cards behind the newest: each a little narrower and fainter, peeking 10px above it.
        let shells: Vec<gpui::AnyElement> = (1..=behind)
            .rev()
            .map(|depth| {
                let inset = px(10. * depth as f32);
                div()
                    .absolute()
                    .left(inset)
                    .right(inset)
                    .top(px(-10. * depth as f32))
                    .h(px(40.))
                    .occlude()
                    .rounded(metrics::radius_xl())
                    .bg(theme.colors.overlay)
                    .shadow(theme.shadows.popover.clone())
                    .opacity(1. - 0.3 * depth as f32)
                    .into_any_element()
            })
            .collect();
        div().relative().children(shells).child(toast(newest, cx)).into_any_element()
    };
    Some(
        div()
            .id("toast-stack")
            .absolute()
            .bottom(px(24.))
            .right(px(24.))
            // `ui::occluder` below only reports where the stack paints; this is what keeps a
            // press on a toast from also landing on what it covers.
            .occlude()
            // Toasts float over the editor and the chat: without a cursor of their own they
            // wear the I-beam of the text they cover.
            .cursor(gpui::CursorStyle::Arrow)
            // A browser page under a toast would otherwise share its clicks.
            .occlude()
            .on_hover(|hovered, window, cx| {
                cx.set_global(notifications::ToastStackHover(*hovered));
                window.refresh();
            })
            .child(stack)
            .child(ui::occluder())
            .into_any_element(),
    )
}

/// Sessions titled with Athas's context preamble (an agent named them by the first prompt as
/// sent) take their title from the saved transcript instead.
fn repair_session_titles(mut state: WorkspaceState) -> (WorkspaceState, bool) {
    let broken: Vec<usize> = state.sessions.iter().enumerate().filter(|(_, session)| agent_ui::title::needs_repair(&session.title)).map(|(index, _)| index).collect();
    if broken.is_empty() {
        return (state, false);
    }
    let dir = agent_ui::persistence::sessions_dir();
    for index in broken {
        let session = &mut state.sessions[index];
        let transcript = dir.as_deref().and_then(|dir| agent_ui::persistence::load(dir, &session.id.0));
        session.title = transcript.map(|transcript| agent_ui::history::transcript_title(&transcript)).unwrap_or_else(|| "Untitled session".into());
    }
    (state, true)
}

#[cfg(test)]
mod tests {
    /// Real presses and moves on the sidebar's edge, in a wide and a narrow window, on both sides.
    #[gpui::test]
    fn the_sidebar_edge_shuts_and_opens_it(cx: &mut gpui::TestAppContext) {
        use gpui::{Modifiers, MouseButton, point, px, size};
        use ui::metrics;

        cx.update(|cx| {
            let mut settings = settings::Settings::default();
            settings.extra.insert("gpuiOnboardingCompleted".into(), true.into());
            settings::init(cx, settings, None);
            extensions::init(cx);
            extensions_ui::ui_extensions::init_with(cx, None);
            extensions_ui::init(cx);
            theme::init(cx, None, theme::Appearance::Dark, false);
            settings_ui::init(cx);
            super::init(cx);
        });
        let (view, cx) = cx.add_window_view(|window, cx| super::Workbench::with_state(super::WorkspaceState::default(), None, window, cx));
        for (width, right) in [(1200., false), (1200., true), (600., false), (600., true)] {
            let narrow = width < 760.;
            cx.simulate_resize(size(px(width), px(800.)));
            cx.update(|_, cx| settings::update(cx, |settings| settings.sidebar_position = if right { "right" } else { "left" }.into()));
            view.update(cx, |this, cx| {
                this.state.layout.sidebar_width = 220.;
                this.state.layout.sidebar_visible = true;
                this.sidebar_overlay_open = true;
                cx.notify();
            });
            // Lets the slide end, so the edge is where it rests.
            let settle = |cx: &mut gpui::VisualTestContext| {
                for _ in 0..2 {
                    cx.update(|window, _| window.refresh());
                    cx.run_until_parked();
                    std::thread::sleep(ui::PANE_MOTION + std::time::Duration::from_millis(20));
                }
                cx.update(|window, _| window.refresh());
                cx.run_until_parked();
            };
            let (gap, rail) = (f32::from(metrics::workbench_gap()), f32::from(metrics::rail_control()));
            let at = |from_side: f32| point(px(if right { width - from_side } else { from_side }), px(400.));
            let shut_edge = gap + rail + gap / 2.;
            let open_edge = |sidebar: f32| gap + rail + gap + sidebar;
            let drag = |from: f32, to: f32, cx: &mut gpui::VisualTestContext| {
                settle(cx);
                cx.simulate_mouse_move(at(from), None, Modifiers::default());
                cx.simulate_mouse_down(at(from), MouseButton::Left, Modifiers::default());
                for step in 1..=4 {
                    cx.simulate_mouse_move(at(from + (to - from) * step as f32 / 4.), MouseButton::Left, Modifiers::default());
                    cx.run_until_parked();
                }
                cx.simulate_mouse_up(at(to), MouseButton::Left, Modifiers::default());
                view.update(cx, |this, _| {
                    assert!(this.drag.is_none(), "the drag ended");
                    let shown = if narrow { this.sidebar_overlay_open } else { this.state.layout.sidebar_visible };
                    (shown, this.state.layout.sidebar_width.round())
                })
            };
            let case = format!("width {width}, right {right}");
            assert_eq!(drag(open_edge(220.), open_edge(190.), cx), (true, 190.), "resize: {case}");
            assert_eq!(drag(open_edge(190.), shut_edge, cx), (false, 190.), "shut: {case}");
            assert_eq!(drag(shut_edge, shut_edge + 30., cx), (false, 190.), "a nudge: {case}");
            assert_eq!(drag(shut_edge, shut_edge + 180., cx), (true, 180.), "open: {case}");
        }
    }

    #[test]
    fn a_dragged_sidebar_shuts_past_half_its_narrowest() {
        use super::dragged_sidebar_width;
        assert_eq!(dragged_sidebar_width(300., 140., 600.), Some(300.));
        assert_eq!(dragged_sidebar_width(900., 140., 600.), Some(600.));
        assert_eq!(dragged_sidebar_width(90., 140., 600.), Some(140.));
        assert_eq!(dragged_sidebar_width(69., 140., 600.), None);
        assert_eq!(dragged_sidebar_width(-40., 140., 600.), None);
        // A large interface scale can put the narrowest width over the room there is.
        assert_eq!(dragged_sidebar_width(250., 280., 200.), Some(280.));
    }

    use super::export_file_name;

    #[test]
    fn export_name_keeps_a_readable_title() {
        assert_eq!(export_file_name("Pull request #852 merge"), "Pull request -852 merge.md");
        assert_eq!(export_file_name("WASM decision"), "WASM decision.md");
    }

    #[test]
    fn export_name_falls_back_when_the_title_has_nothing_to_keep() {
        assert_eq!(export_file_name(""), "conversation.md");
        assert_eq!(export_file_name("///"), "conversation.md");
    }

    #[test]
    fn export_name_does_not_leave_a_path_separator_in() {
        assert!(!export_file_name("a/b/c").contains('/'));
        // A title that is only path travel leaves nothing to keep, so it falls back rather than
        // offering `...md` in the save panel.
        assert_eq!(export_file_name(".."), "conversation.md");
        assert_eq!(export_file_name("../../etc/passwd"), "etc-passwd.md");
    }

    #[gpui::test]
    async fn save_all_asks_where_untitled_documents_go(cx: &mut gpui::TestAppContext) {
        use super::{SaveAll, Workbench};

        cx.executor().allow_parking();
        cx.update(|cx| {
            settings::init(cx, settings::Settings::default(), None);
            theme::init(cx, None, theme::Appearance::Dark, false);
        });
        let dir = std::env::temp_dir().join(format!("athas-save-all-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (workbench, cx) = cx.add_window_view(|window, cx| Workbench::with_state(Default::default(), None, window, cx));
        workbench.update(cx, |workbench, cx| {
            workbench.update_state(cx, |state| {
                state.open_project(&dir.to_string_lossy());
            })
        });
        let mut open = |text: &str| {
            let path = editor::new_untitled_path().to_string_lossy().into_owned();
            workbench.update_in(cx, |workbench, window, cx| {
                workbench.update_state(cx, |state| state.open_file(&path));
                workbench.sync_centre_views(window, cx);
            });
            cx.run_until_parked();
            let editor = workbench.read_with(cx, |workbench, _| workbench.active_editor()).expect("the document's editor");
            editor.update(cx, |editor, cx| editor.replace_text(text, cx));
            editor
        };
        let (first, second) = (open("first"), open("second"));

        workbench.update_in(cx, |workbench, window, cx| workbench.save_all(&SaveAll, window, cx));
        cx.run_until_parked();
        assert!(first.read_with(cx, |editor, _| editor.is_dirty()), "nothing is saved before a path is chosen");

        let saved = dir.join("first.md");
        cx.simulate_new_path_selection(|_| Some(saved.clone()));
        for _ in 0..200 {
            cx.run_until_parked();
            if saved.exists() && cx.did_prompt_for_new_path() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(std::fs::read_to_string(&saved).unwrap(), "first");

        // Cancelled: the document stays unsaved, so closing it still asks.
        cx.simulate_new_path_selection(|_| None);
        cx.run_until_parked();
        assert!(second.read_with(cx, |editor, _| editor.is_dirty() && editor.is_untitled()));
        std::fs::remove_dir_all(&dir).ok();
    }
}
