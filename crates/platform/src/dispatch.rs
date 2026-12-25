//! Carries out what the `athas` command, a second launch or a link asked for.

use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    time::Instant,
};

use anyhow::{Context, Result, bail, ensure};
use cli::{CliRequest, protocol::Reply};
use gpui::{App, Entity};
use workbench::Workbench;
use workspace::TabItem;

use crate::{OpenEvent, PlatformState, deep_link::DeepLink, waits};

pub(crate) fn handle(event: OpenEvent, cx: &mut App) {
    if cx.has_global::<PlatformState>() {
        cx.global_mut::<PlatformState>().focus = None;
    }
    match event {
        OpenEvent::Requests { requests, reply } => {
            let result = handle_requests(requests, cx);
            match (reply, result) {
                (Some(reply), result) => {
                    let response = match result {
                        Ok(response) => response,
                        Err(error) => Reply::Error { message: error.to_string() },
                    };
                    reply.send(response).ok();
                }
                (None, Err(error)) => {
                    notifications::error(cx, error.to_string(), None);
                }
                (None, Ok(Reply::Output { text })) => println!("{text}"),
                _ => {}
            }
        }
        OpenEvent::Urls(urls) => {
            for url in urls {
                match crate::deep_link::parse(&url) {
                    Some(link) => {
                        if let Err(error) = open_link(link, cx) {
                            notifications::error(cx, error.to_string(), None);
                        }
                    }
                    None => match crate::deep_link::file_path(&url) {
                        Some(path) => {
                            notifications::error(cx, format!("{} does not exist", path.display()), None);
                        }
                        None => eprintln!("athas: ignoring the link {url}"),
                    },
                }
            }
            bring_forward(cx);
        }
    }
}

fn handle_requests(requests: Vec<CliRequest>, cx: &mut App) -> Result<Reply> {
    match requests.as_slice() {
        [CliRequest::Status] => {
            let mut lines = vec![format!("Athas PID {}", std::process::id())];
            for handle in cx.global::<PlatformState>().window_handles() {
                let state = handle.read(cx)?.state();
                let paths = state.projects.iter().map(|project| project.path.as_str()).collect::<Vec<_>>();
                lines.push(format!("Window {}  {}", handle.window_id().as_u64(), paths.join(", ")));
            }
            return Ok(Reply::Output { text: lines.join("\n") });
        }
        [CliRequest::Sessions] => {
            let mut rows = Vec::new();
            for handle in cx.global::<PlatformState>().window_handles() {
                for session in &handle.read(cx)?.state().sessions {
                    if !session.is_unused() && session.archived_at.is_none() {
                        let title = session.title.replace(char::is_control, " ");
                        rows.push((session.last_activity_at, format!("{}\t{}\t{title}", session.id.0, session.agent)));
                    }
                }
            }
            rows.sort_by_key(|(time, _)| std::cmp::Reverse(*time));
            let mut lines = vec!["ID\tAGENT\tTITLE".to_string()];
            lines.extend(rows.into_iter().map(|(_, line)| line));
            return Ok(Reply::Output { text: lines.join("\n") });
        }
        [CliRequest::Install { id }] => {
            use futures::FutureExt;
            ensure!(extensions::get(cx).entry(id).is_some(), "Unknown extension: {id}");
            let mut task = extensions::install(id, cx);
            if let Some(result) = (&mut task).now_or_never() {
                result?;
            } else {
                cx.spawn(async move |cx| {
                    if let Err(error) = task.await {
                        cx.update(|cx| {
                            notifications::error(cx, error.to_string(), None);
                        });
                    }
                }).detach();
            }
            return Ok(Reply::Output { text: format!("Requested installation of {id}. Check Integrations for progress.") });
        }
        _ => {}
    }
    for request in requests {
        open_request_from(request, false, false, cx)?;
    }
    bring_forward(cx);
    Ok(Reply::Ok)
}

fn workbench(cx: &mut App) -> Option<Entity<Workbench>> {
    let handle = crate::target_window(cx)?;
    handle.update(cx, |_, _, cx| cx.entity()).ok()
}

fn bring_forward(cx: &mut App) {
    let picked = cx.try_global::<PlatformState>().and_then(|state| state.focus);
    if let Some(handle) = picked.or_else(|| crate::target_window(cx)) {
        handle.update(cx, |_, window, _| window.activate_window()).ok();
    }
    if cx.has_global::<PlatformState>() {
        cx.global_mut::<PlatformState>().focus = None;
    }
    cx.activate(true);
}

fn target(cx: &App) -> Result<gpui::WindowHandle<Workbench>> {
    crate::target_window(cx).context("No Athas window is available")
}

/// A request for a new window (`athas -n`, `athas window`) opens one and does the rest there.
fn open_in_new_window(request: CliRequest, from_link: bool, cx: &mut App) -> Result<()> {
    let state = workbench(cx).map(|entity| entity.read(cx).state().recent_projects.clone()).unwrap_or_default();
    let mut request_state = workspace::WorkspaceState::default();
    request_state.recent_projects = state;
    let opening = crate::windows::open_new(workbench::NewWindowRequest { state: request_state, as_tab: false, setup: None }, cx);
    // The window opens on a later turn of the run loop, so the rest of the request is carried out
    // there and reports its own failure.
    cx.spawn(async move |cx| {
        let opened = opening.await;
        cx.update(|cx| {
            let result = opened
                .context("Could not open a new Athas window")
                .and_then(|handle| {
                    pick_window(handle, cx);
                    open_request_from(request, from_link, true, cx)
                });
            if let Err(error) = result {
                notifications::error(cx, error.to_string(), None);
            }
            bring_forward(cx);
        });
    })
    .detach();
    Ok(())
}

fn open_request_from(request: CliRequest, from_link: bool, reuse: bool, cx: &mut App) -> Result<()> {
    match request {
        CliRequest::NewWindow { request } => open_in_new_window(*request, from_link, cx)?,
        CliRequest::ReuseWindow { request } => open_request_from(*request, from_link, true, cx)?,
        CliRequest::Empty => {}
        CliRequest::Status | CliRequest::Sessions | CliRequest::Install { .. } => bail!("This command must run alone"),
        CliRequest::Resume { id } => {
            let session = workspace::SessionId(id.clone());
            let handle = cx.global::<PlatformState>().window_handles().into_iter()
                .find(|handle| handle.read(cx).is_ok_and(|view| view.state().session(&session).is_some()))
                .with_context(|| format!("Unknown session: {id}"))?;
            handle.update(cx, |workbench, window, cx| workbench.open_session(session, window, cx))?;
            pick_window(handle, cx);
        }
        CliRequest::Agent { prompt, working_directory } => {
            ensure!(!prompt.trim().is_empty(), "Expected a prompt");
            open_folder(Path::new(&working_directory), cx)?;
            target(cx)?.update(cx, |workbench, window, cx| workbench.start_prompt(prompt, window, cx))?
                .map_err(anyhow::Error::msg)?;
        }
        CliRequest::Diff { old, new } => {
            let left = Path::new(&old);
            let right = Path::new(&new);
            ensure!(left.is_file() && right.is_file(), "Expected two files");
            if target(cx)?.read(cx)?.state().active_project.is_none() {
                open_folder(right.parent().context("Missing parent directory")?, cx)?;
            }
            let title = format!("{} vs {}", left.file_name().unwrap_or_default().to_string_lossy(), right.file_name().unwrap_or_default().to_string_lossy());
            let diff = git_diff::DiffTarget::Files { title, path: new.clone(), old, new };
            let id = git_diff::diff_id(None, &diff);
            target(cx)?.update(cx, |workbench, _, cx| workbench.open_resource_tab(git_diff::DIFF_KIND, &id, &diff.title(), cx))?;
        }
        CliRequest::Path { path, is_directory: true, .. } => open_folder_request(Path::new(&path), reuse, cx)?,
        CliRequest::Path { path, line, column, wait_marker, .. } => {
            open_file(Path::new(&path), line, column, cx)?;
            if let Some(marker) = wait_marker {
                track_wait(&marker, &path, cx);
                check_waits(cx);
            }
        }
        CliRequest::Web { url } => {
            ensure!(cli::args::valid_web_url(&url), "Expected an HTTP or HTTPS URL");
            cx.open_url(&url);
        }
        CliRequest::Surface { name, working_directory, resource_id } => {
            open_surface(&name, Path::new(&working_directory), resource_id, cx)?;
        }
        CliRequest::Terminal { command, working_directory } => {
            let cwd = working_directory.map(PathBuf::from);
            if let Some(path) = &cwd {
                ensure!(path.is_dir(), "Invalid terminal directory: {}", path.display());
            }
            target(cx)?.update(cx, |workbench, window, cx| workbench.open_terminal(command, cwd, from_link, window, cx))?;
        }
        CliRequest::Remote { connection_id, name } => {
            target(cx)?.update(cx, |workbench, window, cx| {
                workbench.try_open_remote_connection(&connection_id, name.as_deref(), window, cx)
            })?.map_err(anyhow::Error::msg)?;
        }
    }
    Ok(())
}

fn open_link(link: DeepLink, cx: &mut App) -> Result<()> {
    match link {
        DeepLink::Open(CliRequest::Path { path, line, column, .. }) => {
            let path = PathBuf::from(path);
            if !path.is_absolute() || !path.exists() {
                notifications::error(cx, format!("{} does not exist", path.display()), None);
                return Ok(());
            }
            if path.is_dir() {
                open_folder_request(&path, false, cx)?;
            } else {
                open_file(&path, line, column, cx)?;
            }
        }
        DeepLink::Open(request) => open_request_from(request, true, false, cx)?,
        DeepLink::Settings { .. } => open_settings(cx)?,
        DeepLink::Extensions { .. } => workbench_api::open_resource(cx, "extensions", "", "Extensions"),
        // The extension's page has the Install button, so a link never installs on its own.
        DeepLink::InstallExtension { id } => workbench_api::open_resource(cx, "extensions", &id, &id),
        // The server editor opens filled in; nothing is saved until the user does.
        DeepLink::InstallMcp { url } => agent_ui::mcp_install_link::open(&url, cx),
    }
    Ok(())
}

fn open_settings(cx: &mut App) -> Result<()> {
    target(cx)?.update(cx, |workbench, window, cx| workbench.open_settings_at(None, None, window, cx))
}

fn open_surface(name: &str, working_directory: &Path, resource_id: Option<u64>, cx: &mut App) -> Result<()> {
    let (kind, title) = match (name, resource_id) {
        ("settings", _) => return open_settings(cx),
        ("extensions", _) => ("extensions", "Extensions".into()),
        ("pr", Some(id)) => ("github-pr", format!("#{id}")),
        ("issue", Some(id)) => ("github-issue", format!("#{id}")),
        ("action", Some(id)) => ("github-run", format!("Run {id}")),
        _ => bail!("Invalid Athas surface: {name}"),
    };
    if kind != "extensions" || workbench(cx).is_some_and(|view| view.read(cx).state().active_project.is_none()) {
        open_folder(working_directory, cx)?;
    }
    let id = resource_id.map(|id| id.to_string()).unwrap_or_default();
    let opened = target(cx)?.update(cx, |workbench, _, cx| {
        workbench.open_resource_tab(kind, &id, &title, cx);
        workbench.state().all_group_tabs().any(|(_, tab)| {
            matches!(tab, TabItem::Resource { kind: k, id: i, .. } if k == kind && i == &id)
        })
    })?;
    ensure!(opened, "Could not open {title}");
    Ok(())
}

/// Where `athas <folder>` puts the folder: the window that already has it, a new window when
/// Open Folders in New Window is on and the window in front has a project, else that window.
/// `--reuse-window` skips all of it.
fn open_folder_request(path: &Path, reuse: bool, cx: &mut App) -> Result<()> {
    ensure!(path.is_dir(), "Invalid directory: {}", path.display());
    if let Some(handle) = window_with_project(path, cx) {
        let path_buf = path.to_path_buf();
        // The window may hold several projects; this one comes to the front there.
        handle.update(cx, |workbench, _, cx| workbench.open_project_path(path_buf, cx))?;
        pick_window(handle, cx);
        return Ok(());
    }
    if !reuse && opens_folders_elsewhere(cx) {
        let request = CliRequest::Path {
            path: path.to_string_lossy().into_owned(),
            is_directory: true,
            line: None,
            column: None,
            wait_marker: None,
        };
        return open_in_new_window(request, false, cx);
    }
    open_folder(path, cx)
}

/// The window that already has `path` open as a project, so a second `athas .` brings it forward
/// rather than opening the folder twice.
fn window_with_project(path: &Path, cx: &mut App) -> Option<gpui::WindowHandle<Workbench>> {
    // Projects are kept without their trailing separator, as `WorkspaceState` stores them.
    let path = path.to_string_lossy();
    let path = path.trim_end_matches(['/', '\\']).to_string();
    let handles: Vec<gpui::WindowHandle<Workbench>> =
        cx.try_global::<PlatformState>().map(|state| state.window_handles()).unwrap_or_default();
    handles.into_iter().find(|handle| {
        handle
            .update(cx, |workbench, _, _| workbench.state().projects.iter().any(|project| project.path == path))
            .unwrap_or(false)
    })
}

/// Whether the window in front hands a folder to a window of its own (`openFoldersInNewWindow`).
fn opens_folders_elsewhere(cx: &mut App) -> bool {
    workbench(cx).is_some_and(|entity| entity.read(cx).opens_folders_elsewhere(cx))
}

/// The window [`bring_forward`] ends on, when a request named one of its own.
fn pick_window(handle: gpui::WindowHandle<Workbench>, cx: &mut App) {
    if cx.has_global::<PlatformState>() {
        cx.global_mut::<PlatformState>().focus = Some(handle);
    }
}

fn open_folder(path: &Path, cx: &mut App) -> Result<()> {
    ensure!(path.is_dir(), "Invalid directory: {}", path.display());
    let handle = target(cx)?;
    let path_buf = path.to_path_buf();
    handle.update(cx, |workbench, _, cx| workbench.open_project_path(path_buf, cx))?;
    crate::note_recent(path, cx);
    Ok(())
}

/// Opens a file in the project that holds it. Without one and with no project open, its folder
/// becomes the project, since the workbench shows files inside projects.
fn open_file(path: &Path, line: Option<u32>, column: Option<u32>, cx: &mut App) -> Result<()> {
    ensure!(path.is_file(), "Invalid file: {}", path.display());
    if let Some(entity) = workbench(cx) {
        let state = entity.read(cx).state();
        let holder = state
            .projects
            .iter()
            .filter(|project| path.starts_with(&project.path))
            .max_by_key(|project| project.path.len())
            .map(|project| (project.path.clone(), Some(&project.id) == state.active_project.as_ref()));
        let has_active = state.active_project.is_some();
        match holder {
            Some((project, false)) => open_folder(Path::new(&project), cx)?,
            None if !has_active => {
                if let Some(parent) = path.parent() {
                    open_folder(parent, cx)?;
                }
            }
            _ => {}
        }
    }
    let opened = target(cx)?.update(cx, |workbench, _, cx| {
        workbench.open_file_at(path.to_path_buf(), line, column, cx);
        workbench.state().all_group_tabs().any(|(_, tab)| {
            matches!(tab, TabItem::File { path: file } if Path::new(file) == path)
        })
    })?;
    ensure!(opened, "Could not open {}", path.display());
    crate::note_recent(path, cx);
    Ok(())
}

fn track_wait(marker: &str, path: &str, cx: &mut App) {
    if cx.has_global::<PlatformState>() {
        cx.global_mut::<PlatformState>().waits.track(marker, path, Instant::now());
    }
    // A file that never opens still lets the command return after the grace period.
    cx.spawn(async move |cx| {
        cx.background_executor().timer(waits::OPEN_GRACE + std::time::Duration::from_millis(500)).await;
        cx.update(check_waits);
    })
    .detach();
}

/// Releases the markers of files that were opened and closed again; runs when the workbench changes.
pub(crate) fn check_waits(cx: &mut App) {
    if cx.try_global::<PlatformState>().is_none_or(|state| state.waits.is_empty()) {
        return;
    }
    let open: HashSet<String> = crate::workbenches(cx)
        .iter()
        .flat_map(|entity| {
            entity
                .read(cx)
                .state()
                .all_group_tabs()
                .filter_map(|(_, tab)| match tab {
                    TabItem::File { path } => Some(path.clone()),
                    _ => None,
                })
                .collect::<Vec<_>>()
        })
        .collect();
    let finished = cx.global_mut::<PlatformState>().waits.update(&open, Instant::now());
    release(finished);
}

pub(crate) fn release(markers: Vec<String>) {
    for marker in markers {
        if let Err(error) = cli::wait::release_marker(&marker) {
            eprintln!("athas: could not release the wait marker {marker}: {error}");
        }
    }
}
