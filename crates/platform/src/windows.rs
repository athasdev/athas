//! Every workbench window: which ones were open when Athas quit, so they all come back, and where
//! each sat. Each window keeps its own projects, sessions and tabs (`workspace-tabs.store.ts` keys
//! them by window label); a window closed for good forgets its state, as the old app dropped the
//! storage of windows that were gone. The last window to close is kept, since closing it quits.

#[cfg(target_os = "macos")]
use std::collections::{HashMap, HashSet};
use std::{path::PathBuf, rc::Rc, time::Duration};

use gpui::{
    App, AppContext, Bounds, Task, TitlebarOptions, WindowBounds, WindowDecorations, WindowHandle, WindowId,
    WindowOptions, px, size,
};
use serde::{Deserialize, Serialize};
use workbench::{NewWindowRequest, Workbench};
use workspace::{FileStore, MAIN_WINDOW, StateStore};

use crate::{PlatformState, window_state};

const FILE_NAME: &str = "windows.json";
const SAVE_DELAY: Duration = Duration::from_millis(500);
/// The size of a new window, centred on the display (`create_app_window`).
const NEW_WINDOW_SIZE: (f32, f32) = (1200., 800.);
/// Settings opens as wide as its sidebar and one readable page, and no narrower than keeps both.
const SETTINGS_SIZE: (f32, f32) = (920., 700.);
const SETTINGS_MIN_SIZE: (f32, f32) = (740., 460.);

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WindowEntry {
    pub id: String,
    #[serde(default)]
    pub bounds: Option<window_state::WindowState>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tab_group: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tab_index: Option<usize>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub active_tab: bool,
}

impl WindowEntry {
    fn new(id: impl Into<String>) -> Self {
        Self { id: id.into(), bounds: None, tab_group: None, tab_index: None, active_tab: false }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TabGroupSnapshot {
    /// Saved window IDs (e.g. `"main"`, `"window-1"`) in left-to-right tab order.
    pub members: Vec<String>,
    /// The selected tab's window ID within this group, if known.
    pub active: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RestoreGroup {
    /// Windows in left-to-right tab order; len == 1 is a standalone window, len > 1 is a tab group.
    pub entries: Vec<WindowEntry>,
    /// Index into `entries` of the tab to activate after attaching.
    pub active_index: usize,
}

/// The workbench windows, in the order they opened.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct WindowSet {
    pub windows: Vec<WindowEntry>,
    #[serde(default)]
    next: u32,
}

impl WindowSet {
    /// The windows to open at launch: those open at quit, or the first window.
    pub fn to_restore(&self) -> Vec<WindowEntry> {
        if self.windows.is_empty() { vec![WindowEntry::new(MAIN_WINDOW)] } else { self.windows.clone() }
    }

    /// Names a new window and adds it.
    pub fn allocate(&mut self) -> String {
        let id = loop {
            self.next += 1;
            let id = format!("window-{}", self.next);
            if !self.contains(&id) && id != MAIN_WINDOW {
                break id;
            }
        };
        self.windows.push(WindowEntry::new(id.clone()));
        id
    }

    pub fn contains(&self, id: &str) -> bool {
        self.windows.iter().any(|entry| entry.id == id)
    }

    pub fn ensure(&mut self, id: &str) {
        if !self.contains(id) {
            self.windows.push(WindowEntry::new(id));
        }
    }

    /// Forgets a window closed for good; the last one stays, since closing it quits Athas and it
    /// should open again. Returns whether it was forgotten.
    pub fn close(&mut self, id: &str) -> bool {
        if self.windows.len() <= 1 {
            return false;
        }
        let removed_group = self.windows.iter().find(|entry| entry.id == id).and_then(|entry| entry.tab_group);
        let before = self.windows.len();
        self.windows.retain(|entry| entry.id != id);
        let removed = self.windows.len() != before;
        if removed && let Some(group) = removed_group {
            let mut members: Vec<usize> = self
                .windows
                .iter()
                .enumerate()
                .filter_map(|(index, entry)| (entry.tab_group == Some(group)).then_some(index))
                .collect();
            if members.len() == 1 {
                let entry = &mut self.windows[members[0]];
                entry.tab_group = None;
                entry.tab_index = None;
                entry.active_tab = false;
            } else if members.len() > 1 {
                members.sort_by_key(|index| self.windows[*index].tab_index.unwrap_or(usize::MAX));
                for (tab_index, index) in members.into_iter().enumerate() {
                    self.windows[index].tab_index = Some(tab_index);
                }
            }
        }
        removed
    }

    /// Records the live native tab groups against the windows they contain.
    pub fn set_tab_groups(&mut self, groups: &[TabGroupSnapshot]) {
        for entry in &mut self.windows {
            entry.tab_group = None;
            entry.tab_index = None;
            entry.active_tab = false;
        }
        let mut next_group = 1u32;
        for snapshot in groups {
            let mut members = Vec::new();
            for member in &snapshot.members {
                if members.iter().any(|known| known == member) || !self.contains(member) {
                    continue;
                }
                members.push(member.clone());
            }
            if members.len() <= 1 {
                continue;
            }
            for (index, member) in members.iter().enumerate() {
                if let Some(entry) = self.windows.iter_mut().find(|entry| entry.id == *member) {
                    entry.tab_group = Some(next_group);
                    entry.tab_index = Some(index);
                    entry.active_tab = snapshot.active.as_deref() == Some(member.as_str());
                }
            }
            next_group += 1;
        }
    }

    /// The windows to open at launch, grouped as the native tabs they belonged to.
    pub fn restore_plan(&self) -> Vec<RestoreGroup> {
        let mut plan: Vec<(bool, usize, Vec<(usize, WindowEntry)>)> = Vec::new();
        for (position, entry) in self.to_restore().into_iter().enumerate() {
            let grouped = entry.tab_group.is_some();
            let key = entry.tab_group.map(|group| group as usize).unwrap_or(position);
            if let Some((_, _, entries)) = plan.iter_mut().find(|(kind, group, _)| *kind == grouped && *group == key) {
                entries.push((position, entry));
            } else {
                plan.push((grouped, key, vec![(position, entry)]));
            }
        }
        plan.into_iter()
            .map(|(_, _, mut entries)| {
                entries.sort_by_key(|(position, entry)| (entry.tab_index.unwrap_or(usize::MAX), *position));
                let entries: Vec<WindowEntry> = entries.into_iter().map(|(_, entry)| entry).collect();
                let active_index = entries.iter().position(|entry| entry.active_tab).unwrap_or(entries.len().saturating_sub(1));
                RestoreGroup { entries, active_index }
            })
            .collect()
    }

    pub fn set_bounds(&mut self, id: &str, bounds: window_state::WindowState) {
        if let Some(entry) = self.windows.iter_mut().find(|entry| entry.id == id) {
            entry.bounds = Some(bounds);
        }
    }
}

pub fn path() -> Option<PathBuf> {
    cli::data_dir().map(|dir| dir.join(FILE_NAME))
}

pub fn load(path: &std::path::Path) -> WindowSet {
    std::fs::read_to_string(path).ok().and_then(|json| serde_json::from_str(&json).ok()).unwrap_or_default()
}

pub fn save(path: &std::path::Path, set: &WindowSet) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, serde_json::to_vec_pretty(set).map_err(std::io::Error::other)?)
}

/// A workbench window that is open, and the name its state is kept under.
#[derive(Clone)]
pub(crate) struct OpenWindow {
    pub handle: WindowHandle<Workbench>,
    pub id: String,
}

fn options(bounds: WindowBounds, display: Option<gpui::DisplayId>) -> WindowOptions {
    WindowOptions {
        window_bounds: Some(bounds),
        display_id: display,
        titlebar: Some(TitlebarOptions {
            title: Some("Athas".into()),
            appears_transparent: true,
            // The left inset every other Mac app has, with the buttons centred on the title
            // strip. The workbench asks again whenever a zoom changes the strip's height.
            traffic_light_position: Some(workbench::workbench_traffic_lights()),
        }),
        // The workbench moves the window itself (`drag_region`); without this AppKit drags the
        // window from anywhere in the top ~28px, so dragging a tab there moved the window.
        app_owns_titlebar_drag: true,
        window_min_size: Some(size(px(480.), px(360.))),
        // Linux: the window draws its own title bar, buttons and resize edges, so it asks for
        // client-side decorations. gpui otherwise asks for server-side ones, and a compositor
        // that draws them (KDE) put its own title bar above the app's.
        window_decorations: Some(WindowDecorations::Client),
        app_id: Some(if cfg!(any(target_os = "macos", target_os = "windows")) { paths::BUNDLE_ID.into() } else { paths::linux_app_id() }),
        tabbing_identifier: Some(workbench::TABBING_IDENTIFIER.into()),
        ..Default::default()
    }
}

fn share_closed_project_tabs(workbench: &mut Workbench) {
    if let Some(file) = FileStore::closed_project_tabs_location() {
        workbench.share_closed_project_tabs(file);
    }
}

fn store(id: &str) -> Option<Rc<FileStore>> {
    FileStore::window_location(id).map(Rc::new)
}

fn launch_options(mut options: WindowOptions) -> WindowOptions {
    // SetWindowPlacement can dispatch WM_ACTIVATE while GPUI is still drawing the root.
    if cfg!(windows) {
        options.show = false;
        options.focus = false;
    }
    options
}

/// Opens the windows open at the last quit; resolves to false when none could open.
pub(crate) fn restore_all(cx: &mut App) -> Task<bool> {
    let plan = cx.global::<PlatformState>().set.restore_plan();
    let legacy = window_state::path().and_then(|path| window_state::load(&path));
    let mut opening = Vec::new();
    for (group_index, group) in plan.into_iter().enumerate() {
        let saved = group
            .entries
            .get(group.active_index)
            .and_then(|entry| entry.bounds.clone())
            .or_else(|| group.entries.iter().find_map(|entry| entry.bounds.clone()))
            .or_else(|| if group_index == 0 { legacy.clone() } else { None });
        let restored = window_state::restore_saved(saved.as_ref(), size(px(1280.), px(820.)), cx);
        let mut restore_fullscreen = false;
        let window_bounds = match restored.bounds {
            WindowBounds::Fullscreen(inner) if cfg!(target_os = "macos") && group.entries.len() > 1 => {
                // Opening a tab group straight into full screen lets AppKit split the tabs into
                // spaces of their own; attach them windowed first, then fill the screen.
                restore_fullscreen = true;
                WindowBounds::Windowed(inner)
            }
            bounds => bounds,
        };
        let mut tasks = Vec::new();
        for (entry_index, entry) in group.entries.into_iter().enumerate() {
            let id = entry.id.clone();
            let store = store(&id);
            let mut restored_options = launch_options(options(window_bounds, restored.display));
            if cfg!(target_os = "macos") && (group_index > 0 || entry_index > 0) {
                restored_options.tabbing_identifier = None;
            }
            let opened = open(id.clone(), restored_options, cx, move |window, cx| {
                let store = store.map(|store| store as Rc<dyn StateStore>);
                cx.new(|cx| {
                    let mut workbench = Workbench::new(store, window, cx);
                    share_closed_project_tabs(&mut workbench);
                    workbench
                })
            });
            tasks.push((id, opened));
        }
        opening.push((group_index, group.active_index, restore_fullscreen, tasks));
    }
    cx.spawn(async move |cx| {
        for (group_index, active_index, fullscreen, tasks) in opening {
            let mut handles = Vec::new();
            for (index, (id, task)) in tasks.into_iter().enumerate() {
                match task.await {
                    Ok(handle) => handles.push((index, handle)),
                    Err(error) => eprintln!("athas: could not open the window {id}: {error:#}"),
                }
            }
            #[cfg(target_os = "macos")]
            cx.update(|cx| restore_tabs(group_index, active_index, fullscreen, &handles, cx));
            #[cfg(not(target_os = "macos"))]
            let _ = (group_index, active_index, fullscreen, handles);
        }
        cx.update(|cx| {
            let restored = &cx.global::<PlatformState>().windows;
            if cfg!(windows) {
                for entry in restored {
                    let handle = entry.handle;
                    cx.spawn(async move |cx| {
                        handle.update(cx, |_, window, _| window.activate_window()).ok();
                    }).detach();
                }
            }
            !restored.is_empty()
        })
    })
}

#[cfg(target_os = "macos")]
fn restore_tabs(group: usize, selected: usize, fullscreen: bool, handles: &[(usize, WindowHandle<Workbench>)], cx: &mut App) {
    let Some(&(_, first)) = handles.first() else { return };
    let mut previous = None;
    for &(index, handle) in handles {
        if group > 0 || index > 0 {
            with_window(handle, cx, |window| window.set_tabbing_identifier(Some(workbench::TABBING_IDENTIFIER.into())));
            if previous.is_none() {
                handle.update(cx, |_, window, cx| {
                    if let Some(tabs) = window.tabbed_windows() {
                        gpui::SystemWindowTabController::remove_tab(cx, handle.window_id());
                        gpui::SystemWindowTabController::add_tab(cx, handle.window_id(), tabs);
                    }
                }).ok();
            }
        }
        if let Some(parent) = previous {
            add_as_tab(parent, handle, false, cx);
        }
        previous = Some(handle);
    }
    let active = handles.iter().find(|(index, _)| *index == selected).map_or(first, |(_, handle)| *handle);
    if handles.len() > 1 {
        if let Some(view) = ns_view(active, cx) {
            native_tabs::select_tab(view);
        }
        workbench::set_front_window(active.window_id(), cx);
        workbench::set_toast_window(active.window_id(), cx);
        with_window(active, cx, |window| window.activate_window());
        cx.refresh_windows();
        schedule_save(cx);
    }
    if fullscreen {
        with_window(active, cx, |window| {
            if !window.is_fullscreen() {
                window.toggle_fullscreen();
            }
        });
    }
}

/// Opens a new workbench window for the workbench's New Window, New Window Tab and Open in New
/// Window, and for requests from the `athas` command and links that ask for one.
/// Reads something off an open window without leasing its root view.
///
/// `WindowHandle::update` hands out `&mut Workbench` as well as the window, so it aborts when the
/// window it names is the one whose root view is already being updated. That is exactly the case
/// while a workbench opens a second window: with a project already open, Open Folder runs
/// `open_folder_in_new_window` inside the workbench's own update, and the parent it measures here
/// is itself (#810).
fn with_window<V: 'static + gpui::Render, R>(handle: WindowHandle<V>, cx: &mut App, read: impl FnOnce(&mut gpui::Window) -> R) -> Option<R> {
    cx.update_window(handle.into(), |_, window, _| read(window)).ok()
}

#[cfg(target_os = "macos")]
fn ns_view<V: 'static + gpui::Render>(handle: WindowHandle<V>, cx: &mut App) -> Option<usize> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};

    with_window(handle, cx, |window| match HasWindowHandle::window_handle(window).map(|handle| handle.as_raw()) {
        Ok(RawWindowHandle::AppKit(appkit)) => Some(appkit.ns_view.as_ptr() as usize),
        _ => None,
    })
    .flatten()
}

pub(crate) fn open_new(request: NewWindowRequest, cx: &mut App) -> Task<Option<WindowHandle<Workbench>>> {
    let parent = crate::target_window(cx);
    let parent_fullscreen = parent.and_then(|parent| with_window(parent, cx, |window| window.is_fullscreen())).unwrap_or(false);
    let id = cx.global_mut::<PlatformState>().set.allocate();
    let bounds = WindowBounds::Windowed(Bounds::centered(None, size(px(NEW_WINDOW_SIZE.0), px(NEW_WINDOW_SIZE.1)), cx));
    let store = store(&id);
    if let Some(store) = &store {
        // A name used before may still have a file from a window that never closed cleanly.
        store.remove();
    }
    let NewWindowRequest { state, as_tab, setup } = request;
    let opening = open(id.clone(), options(bounds, None), cx, move |window, cx| {
        let store = store.map(|store| store as Rc<dyn StateStore>);
        cx.new(|cx| {
            let mut workbench = Workbench::with_state(state, store, window, cx);
            share_closed_project_tabs(&mut workbench);
            workbench.save();
            if let Some(setup) = setup {
                setup(&mut workbench, window, cx);
            }
            workbench
        })
    });
    cx.spawn(async move |cx| {
        let opened = opening.await;
        cx.update(|cx| {
            let handle = match opened {
                Ok(handle) => handle,
                Err(error) => {
                    eprintln!("athas: could not open a new window: {error:#}");
                    let state = cx.global_mut::<PlatformState>();
                    state.set.windows.retain(|entry| entry.id != id);
                    schedule_save(cx);
                    return None;
                }
            };
            if as_tab && let Some(parent) = parent {
                add_as_tab(parent, handle, true, cx);
                cx.refresh_windows();
                schedule_save(cx);
            }
            // A new window follows a full-screen one into its own space instead of floating over
            // it; a tab joins its window's space on its own.
            with_window(handle, cx, |window| {
                if parent_fullscreen && !window.is_fullscreen() {
                    window.toggle_fullscreen();
                }
            });
            Some(handle)
        })
    })
}

/// Opens a workbench window and starts following it once it exists: `open_window` builds the
/// window on a later turn of the run loop, not inside the caller's update.
fn open(
    id: String,
    options: WindowOptions,
    cx: &mut App,
    build: impl FnOnce(&mut gpui::Window, &mut App) -> gpui::Entity<Workbench> + 'static,
) -> Task<anyhow::Result<WindowHandle<Workbench>>> {
    let opening = cx.open_window(options, build);
    cx.spawn(async move |cx| {
        let handle = opening.await?;
        cx.update(|cx| {
            let state = cx.global_mut::<PlatformState>();
            state.set.ensure(&id);
            state.windows.push(OpenWindow { handle, id: id.clone() });
            schedule_save(cx);
            crate::watch_window(handle, id, cx);
        });
        Ok(handle)
    })
}

/// A settings window does not zoom, and says so: its button is dimmed, as the minimize button is
/// by the window not being minimizable. Its edges still resize it.
#[cfg(target_os = "macos")]
fn dim_zoom_button(ns_view: usize) {
    use objc2::{msg_send, runtime::AnyObject};
    // SAFETY: `ns_view` is the live view of a window that just opened, on the main thread.
    unsafe {
        let window: *mut AnyObject = msg_send![ns_view as *mut AnyObject, window];
        if window.is_null() {
            return;
        }
        // NSWindowZoomButton
        let button: *mut AnyObject = msg_send![window, standardWindowButton: 2usize];
        if !button.is_null() {
            let _: () = msg_send![button, setEnabled: false];
        }
    }
}

/// Opens a single-view window (`create_app_window` with `content` or `detached`): AppKit's own
/// traffic lights over a 32px title bar, outside the workbench windows' tab group, and not
/// restored after a restart.
pub(crate) fn open_detached(content: workbench::DetachedContent, cx: &mut App) -> Task<Option<gpui::AnyWindowHandle>> {
    let settings = matches!(content, workbench::DetachedContent::Settings);
    let (opens_at, smallest) = if settings { (SETTINGS_SIZE, SETTINGS_MIN_SIZE) } else { (NEW_WINDOW_SIZE, (400., 400.)) };
    let bounds = WindowBounds::Windowed(Bounds::centered(None, size(px(opens_at.0), px(opens_at.1)), cx));
    let mut options = options(bounds, None);
    options.window_min_size = Some(size(px(smallest.0), px(smallest.1)));
    options.is_minimizable = !settings;
    options.tabbing_identifier = None;
    if let Some(titlebar) = options.titlebar.as_mut() {
        titlebar.title = Some(content.window_title().into());
        // Settings draws no title bar of its own: the lights sit centred in the space its
        // sidebar leaves at the top.
        titlebar.traffic_light_position = content.overlays_title_bar().then(workbench::detached_traffic_lights);
    }
    let opening = cx.open_window(options, move |window, cx| cx.new(|cx| workbench::DetachedWindow::new(content, window, cx)));
    cx.spawn(async move |cx| match opening.await {
        Ok(handle) => {
            #[cfg(target_os = "macos")]
            if settings && let Some(view) = cx.update(|cx| ns_view(handle, cx)) {
                dim_zoom_button(view);
            }
            Some(handle.into())
        }
        Err(error) => {
            cx.update(|cx| notifications::error(cx, "Could not open a new window", Some(error.to_string().into())));
            None
        }
    })
}

/// Makes `tab` a tab of `parent`'s group, right after it (`add_window_tab`), unless macOS
/// already grouped it.
fn add_as_tab(parent: WindowHandle<Workbench>, tab: WindowHandle<Workbench>, activate: bool, cx: &mut App) {
    #[cfg(target_os = "macos")]
    {
        let (Some(parent_view), Some(tab_view)) = (ns_view(parent, cx), ns_view(tab, cx)) else { return };
        let grouped = with_window(tab, cx, |window| {
            window.tabbed_windows().is_some_and(|tabs| tabs.iter().any(|other| other.id == parent.window_id()))
        })
        .unwrap_or(false);
        if !grouped {
            native_tabs::add_tabbed_window(parent_view, tab_view);
        }
        tab.update(cx, |_, window, cx| {
            if let Some(tabs) = window.tabbed_windows() {
                if window.tab_bar_visible() {
                    gpui::SystemWindowTabController::set_visible(cx, true);
                }
                gpui::SystemWindowTabController::remove_tab(cx, tab.window_id());
                gpui::SystemWindowTabController::add_tab(cx, tab.window_id(), tabs);
            }
            if activate {
                window.activate_window();
            }
        })
        .ok();
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (parent, tab, activate, cx);
    }
}

#[cfg(target_os = "macos")]
mod native_tabs {
    use objc2::{msg_send, runtime::AnyObject};

    /// `[[parent_view window] addTabbedWindow:[[tab_view window]] ordered:NSWindowAbove]`.
    pub(super) fn add_tabbed_window(parent_view: usize, tab_view: usize) {
        unsafe {
            let parent_view = parent_view as *mut AnyObject;
            let tab_view = tab_view as *mut AnyObject;
            let parent: *mut AnyObject = msg_send![parent_view, window];
            let tab: *mut AnyObject = msg_send![tab_view, window];
            if parent.is_null() || tab.is_null() || parent == tab {
                return;
            }
            let _: () = msg_send![parent, addTabbedWindow: tab, ordered: 1isize];
        }
    }

    /// Whether this view's window is its tab group's selected window.
    pub(super) fn is_selected_tab(ns_view: usize) -> bool {
        unsafe {
            let view = ns_view as *mut AnyObject;
            let window: *mut AnyObject = msg_send![view, window];
            if window.is_null() {
                return false;
            }
            let group: *mut AnyObject = msg_send![window, tabGroup];
            if group.is_null() {
                return false;
            }
            let selected: *mut AnyObject = msg_send![group, selectedWindow];
            selected == window
        }
    }

    /// Makes this view's window its tab group's selected tab.
    pub(super) fn select_tab(ns_view: usize) {
        unsafe {
            let view = ns_view as *mut AnyObject;
            let window: *mut AnyObject = msg_send![view, window];
            if window.is_null() {
                return;
            }
            let group: *mut AnyObject = msg_send![window, tabGroup];
            if !group.is_null() {
                let _: () = msg_send![group, setSelectedWindow: window];
            }
        }
    }
}

/// Forgets a window the user closed: its entry and its saved state, unless it was the last.
pub(crate) fn closed(window: WindowId, cx: &mut App) {
    workbench::forget_window(window, cx);
    if !cx.has_global::<PlatformState>() {
        return;
    }
    let state = cx.global_mut::<PlatformState>();
    let Some(index) = state.windows.iter().position(|open| open.handle.window_id() == window) else { return };
    let open = state.windows.remove(index);
    if state.set.close(&open.id)
        && let Some(store) = FileStore::window_location(&open.id)
    {
        store.remove();
    }
    schedule_save(cx);
}

pub(crate) fn record_bounds(id: &str, window: &gpui::Window, cx: &mut App) {
    let display = window.display(cx).and_then(|display| display.uuid().ok()).map(|uuid| uuid.to_string());
    let bounds = window_state::WindowState::from_window(window.window_bounds(), display);
    if cx.has_global::<PlatformState>() {
        cx.global_mut::<PlatformState>().set.set_bounds(id, bounds);
    }
    schedule_save(cx);
}

/// Records which open windows sit in which native tab group, in left-to-right order.
fn capture_tab_groups(cx: &mut App) {
    if !cx.has_global::<PlatformState>() {
        return;
    }
    #[cfg(target_os = "macos")]
    {
        let open: Vec<(WindowHandle<Workbench>, String)> =
            cx.global::<PlatformState>().windows.iter().map(|open| (open.handle, open.id.clone())).collect();
        // When the last window closes, `windows` is already empty while `set` keeps that window
        // for the next launch; capturing now would erase its tab group before it is written.
        if open.is_empty() {
            return;
        }
        let by_id: HashMap<WindowId, (WindowHandle<Workbench>, String)> =
            open.iter().map(|(handle, id)| (handle.window_id(), (*handle, id.clone()))).collect();
        let mut visited = HashSet::new();
        let mut groups = Vec::new();
        for (handle, _) in open {
            if visited.contains(&handle.window_id()) {
                continue;
            }
            let tabs = with_window(handle, cx, |window| window.tabbed_windows()).flatten().unwrap_or_default();
            let mut members = Vec::new();
            for tab in tabs {
                if let Some((tab_handle, saved_id)) = by_id.get(&tab.id) {
                    members.push((tab.id, *tab_handle, saved_id.clone()));
                    visited.insert(tab.id);
                }
            }
            if members.len() <= 1 {
                continue;
            }
            let mut active = members
                .iter()
                .find(|(_, handle, _)| ns_view(*handle, cx).is_some_and(native_tabs::is_selected_tab))
                .map(|(_, _, id)| id.clone());
            if active.is_none() {
                active = members
                    .iter()
                    .find(|(_, handle, _)| with_window(*handle, cx, |window| window.is_window_active()) == Some(true))
                    .map(|(_, _, id)| id.clone());
            }
            if active.is_none() && let Some(front) = workbench::front_window(cx) {
                active = members.iter().find(|(id, _, _)| *id == front).map(|(_, _, id)| id.clone());
            }
            groups.push(TabGroupSnapshot { members: members.into_iter().map(|(_, _, id)| id).collect(), active });
        }
        cx.global_mut::<PlatformState>().set.set_tab_groups(&groups);
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = cx;
    }
}

pub(crate) fn schedule_save(cx: &mut App) {
    if cx.try_global::<PlatformState>().is_none_or(|state| state.save_task.is_some()) {
        return;
    }
    let task: Task<()> = cx.spawn(async move |cx| {
        cx.background_executor().timer(SAVE_DELAY).await;
        cx.update(flush);
    });
    cx.global_mut::<PlatformState>().save_task = Some(task);
}

/// Writes the window set now; called on quit.
pub(crate) fn flush(cx: &mut App) {
    if !cx.has_global::<PlatformState>() {
        return;
    }
    capture_tab_groups(cx);
    let state = cx.global_mut::<PlatformState>();
    state.save_task = None;
    if let Some(path) = path()
        && let Err(error) = save(&path, &state.set)
    {
        eprintln!("athas: could not save the open windows: {error}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bounds(x: f32) -> window_state::WindowState {
        window_state::WindowState { display: Some("main".into()), mode: window_state::WindowMode::Windowed, x, y: 0., width: 900., height: 700. }
    }

    #[test]
    fn only_restored_windows_on_windows_wait_for_activation() {
        let launch = launch_options(WindowOptions::default());
        assert_eq!(launch.show, !cfg!(windows));
        assert_eq!(launch.focus, !cfg!(windows));
        assert!(WindowOptions::default().show);
    }

    #[test]
    fn launches_with_the_first_window_until_more_were_open() {
        let set = WindowSet::default();
        assert_eq!(set.to_restore(), vec![WindowEntry::new(MAIN_WINDOW)]);
    }

    #[test]
    fn new_windows_get_names_of_their_own() {
        let mut set = WindowSet::default();
        set.ensure(MAIN_WINDOW);
        let second = set.allocate();
        let third = set.allocate();
        assert_eq!((second.as_str(), third.as_str()), ("window-1", "window-2"));
        assert!(set.close(&second));
        assert_eq!(set.allocate(), "window-3", "a closed window's name is not reused while its file may linger");
        assert_eq!(set.windows.iter().map(|entry| entry.id.as_str()).collect::<Vec<_>>(), ["main", "window-2", "window-3"]);
    }

    #[test]
    fn the_last_window_is_kept_for_the_next_launch() {
        let mut set = WindowSet::default();
        set.ensure(MAIN_WINDOW);
        let second = set.allocate();
        assert!(set.close(MAIN_WINDOW));
        assert!(!set.close(&second));
        assert_eq!(set.to_restore().iter().map(|entry| entry.id.as_str()).collect::<Vec<_>>(), [second.as_str()]);
    }

    #[test]
    fn windows_and_their_places_round_trip_through_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nested").join(FILE_NAME);
        let mut set = WindowSet::default();
        set.ensure(MAIN_WINDOW);
        let second = set.allocate();
        set.set_bounds(&second, bounds(300.));
        save(&path, &set).unwrap();
        let loaded = load(&path);
        assert_eq!(loaded, set);
        assert_eq!(loaded.to_restore()[1].bounds, Some(bounds(300.)));
        assert_eq!(load(&dir.path().join("missing.json")), WindowSet::default());
    }

    #[test]
    fn tab_groups_round_trip_and_restore_in_tab_order() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE_NAME);
        let mut set = WindowSet::default();
        set.ensure(MAIN_WINDOW);
        let first = set.allocate();
        let second = set.allocate();
        let third = set.allocate();
        assert_eq!((first.as_str(), second.as_str(), third.as_str()), ("window-1", "window-2", "window-3"));
        set.set_tab_groups(&[
            TabGroupSnapshot { members: vec![second.clone(), MAIN_WINDOW.into()], active: Some(MAIN_WINDOW.into()) },
            TabGroupSnapshot { members: vec![first.clone(), third.clone()], active: Some(third.clone()) },
        ]);
        save(&path, &set).unwrap();
        let loaded = load(&path);
        assert_eq!(loaded, set);
        let plan = loaded.restore_plan();
        assert_eq!(plan.len(), 2);
        assert_eq!(plan[0].entries.iter().map(|entry| entry.id.as_str()).collect::<Vec<_>>(), ["window-2", "main"]);
        assert_eq!(plan[0].active_index, 1);
        assert_eq!(plan[1].entries.iter().map(|entry| entry.id.as_str()).collect::<Vec<_>>(), ["window-1", "window-3"]);
        assert_eq!(plan[1].active_index, 1);
    }

    #[test]
    fn legacy_windows_json_without_tab_fields_deserializes_as_standalone() {
        let set: WindowSet = serde_json::from_str(
            r#"{
                "windows": [
                    { "id": "main" },
                    { "id": "window-1" }
                ],
                "next": 1
            }"#,
        )
        .unwrap();
        assert!(set.windows.iter().all(|entry| entry.tab_group.is_none() && entry.tab_index.is_none() && !entry.active_tab));
        let plan = set.restore_plan();
        assert_eq!(plan.len(), 2);
        assert!(plan.iter().all(|group| group.entries.len() == 1 && group.active_index == 0));
        assert_eq!(plan[0].entries[0].id, "main");
        assert_eq!(plan[1].entries[0].id, "window-1");
    }

    #[test]
    fn closing_a_tab_compacts_remaining_group_and_dissolves_singleton() {
        let mut set = WindowSet::default();
        set.ensure(MAIN_WINDOW);
        let second = set.allocate();
        let third = set.allocate();
        set.set_tab_groups(&[TabGroupSnapshot {
            members: vec![MAIN_WINDOW.into(), second.clone(), third.clone()],
            active: Some(third.clone()),
        }]);
        assert!(set.close(&second));
        let main = set.windows.iter().find(|entry| entry.id == MAIN_WINDOW).unwrap();
        let third_entry = set.windows.iter().find(|entry| entry.id == third).unwrap();
        assert_eq!((main.tab_group, main.tab_index), (Some(1), Some(0)));
        assert_eq!((third_entry.tab_group, third_entry.tab_index), (Some(1), Some(1)));
        assert!(third_entry.active_tab);
        assert!(set.close(&third));
        let main = set.windows.iter().find(|entry| entry.id == MAIN_WINDOW).unwrap();
        assert_eq!((main.tab_group, main.tab_index, main.active_tab), (None, None, false));
    }
}

#[cfg(test)]
mod window_lease_tests {
    use super::with_window;
    use gpui::{Context, IntoElement, Render, TestAppContext, Window, div};

    struct Root;

    impl Render for Root {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
        }
    }

    /// Opening a second window measures the parent, and the parent is the window whose root view
    /// is already being updated: Open Folder with a project open runs `open_folder_in_new_window`
    /// inside the workbench's own entity update (#810). `WindowHandle::update` would lease that
    /// root a second time and abort the app; reading the window alone does not touch it.
    #[gpui::test]
    fn a_window_is_readable_while_its_root_view_is_being_updated(cx: &mut TestAppContext) {
        let handle = cx.add_window(|_, _| Root);
        let root = cx.update(|cx| handle.root(cx).unwrap());
        cx.update(|cx| {
            root.update(cx, |_, cx| {
                let fullscreen = with_window(handle, cx, |window| window.is_fullscreen());
                assert_eq!(fullscreen, Some(false), "the parent's window state is readable while its root view is leased");
            });
        });
    }
}
