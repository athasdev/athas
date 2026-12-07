//! Source Control over every repository of a workspace folder.
//!
//! The workspace's panel (the one the sidebar shows) finds the repositories inside its folder --
//! nested repositories at any depth, submodules and linked worktrees -- and keeps one embedded
//! [`GitPanel`] per repository, each drawn as a collapsible section with its own branch, sync
//! button, commit box and changes. A single file watcher over the workspace folder tells the
//! sections what moved, so an idle window does no Git work and runs no processes; the old 4 s
//! status poll only runs when the watcher could not start.
//!
//! The list of repositories and the folded sections are remembered per workspace folder, so a
//! reopened project shows its repositories at once while a fresh scan runs in the background.

use std::{
    collections::HashSet,
    path::{Path, PathBuf},
};

use gpui::{AnyElement, ClickEvent, Context, Entity, IntoElement, SharedString, Subscription, Window, div, prelude::*};
use theme::ActiveTheme;
use ui::{Button, ButtonSize, Icon, IconName, IconSize, Plane, WithScrollbar as _, scale::px, typography};

use crate::{GitPanel, GitPanelEvent, Reload, RepoState};

/// A full refresh (branches, stashes, worktrees, history) on coming back to the front at most
/// this often; in between only the working tree is read.
const ACTIVATION_FULL_RELOAD: std::time::Duration = std::time::Duration::from_secs(60);
/// Coming back to the front refreshes at most this often (alt-tabbing does not reread anything).
const ACTIVATION_DEBOUNCE: std::time::Duration = std::time::Duration::from_secs(2);
/// Folders the scan visits at most, whatever the depth.
const MAX_SCAN_DIRECTORIES: usize = 20_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RepoKind {
    Repository,
    Submodule,
    Worktree,
}

impl RepoKind {
    fn icon(self) -> IconName {
        match self {
            RepoKind::Repository => IconName::GitBranch,
            RepoKind::Submodule => IconName::Package,
            RepoKind::Worktree => IconName::Nodes,
        }
    }

    fn label(self) -> &'static str {
        match self {
            RepoKind::Repository => "repository",
            RepoKind::Submodule => "submodule",
            RepoKind::Worktree => "worktree",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ScannedRepo {
    pub path: PathBuf,
    pub kind: RepoKind,
}

/// One repository section of the workspace panel.
pub(crate) struct RepoChild {
    pub key: String,
    pub path: PathBuf,
    pub kind: RepoKind,
    pub panel: Entity<GitPanel>,
    _subscriptions: Vec<Subscription>,
}

/// A path as a comparable key: `C:/work/app/backend/` (libgit2) and `C:\work\app\backend` (the
/// scan) are the same repository. Windows paths compare without case.
pub(crate) fn path_key(path: &Path) -> String {
    let text = path.to_string_lossy().replace('\\', "/");
    let text = text.strip_prefix("//?/").unwrap_or(&text);
    let trimmed = text.trim_end_matches('/');
    let trimmed = if trimmed.is_empty() { "/" } else { trimmed };
    if cfg!(windows) { trimmed.to_lowercase() } else { trimmed.to_string() }
}

pub(crate) fn same_path(a: &Path, b: &Path) -> bool {
    path_key(a) == path_key(b)
}

/// Whether `key` lies inside the folder `folder_key` (or is it).
fn key_within(key: &str, folder_key: &str) -> bool {
    key == folder_key || (key.starts_with(folder_key) && (folder_key.ends_with('/') || key[folder_key.len()..].starts_with('/')))
}

/// What a `.git` entry makes its folder: a repository (a `.git` folder), or a submodule or linked
/// worktree (a `.git` file pointing into another repository's `.git`).
fn repo_kind(dot_git: &Path, is_dir: bool) -> RepoKind {
    if is_dir {
        return RepoKind::Repository;
    }
    let pointer = std::fs::read_to_string(dot_git).unwrap_or_default().replace('\\', "/");
    if pointer.contains("/worktrees/") {
        RepoKind::Worktree
    } else if pointer.contains("/modules/") {
        RepoKind::Submodule
    } else {
        RepoKind::Repository
    }
}

/// Folder levels below the workspace folder the scan descends. Six reaches `a/b/c/d/e/f`, which
/// is deeper than any layout that groups repositories in practice.
pub(crate) const SCAN_DEPTH: usize = 6;

/// Every folder under `root` (itself included) that holds a `.git`, breadth first: `depth` levels
/// down at most, never into `exclude` folders (lowercase names), symlinks or junctions, which
/// on Windows can lead back into the tree. Repositories inside repositories are found too.
///
/// With `skip_ignored`, a folder a *nested* repository ignores is not searched, unless it is
/// itself a repository: `tools/work/` ignored inside the `tools` repository is scratch space
/// (throwaway test repositories, caches) and is neither listed nor walked. The workspace's own
/// repository never hides anything: its `.gitignore` listing `/Backend/` or `/Services/` is how a
/// parent keeps its nested repositories out of its history.
#[cfg(not(target_family = "wasm"))]
pub(crate) fn scan(root: &Path, depth: usize, exclude: &[String], skip_ignored: bool) -> Vec<ScannedRepo> {
    // The repository enclosing each queued folder (with its folder as the scan spells it, so
    // relative paths never depend on how libgit2 spells its workdir), shared by the folders below.
    type Enclosing = Option<std::rc::Rc<(git2::Repository, PathBuf)>>;
    let mut found = Vec::new();
    let mut queue: std::collections::VecDeque<(PathBuf, usize, Enclosing)> = std::collections::VecDeque::from([(root.to_path_buf(), 0usize, None)]);
    let mut visited = 0;
    while let Some((dir, level, mut enclosing)) = queue.pop_front() {
        if visited >= MAX_SCAN_DIRECTORIES {
            log::warn!("[git] repository scan stopped after {MAX_SCAN_DIRECTORIES} folders under {}", root.display());
            break;
        }
        visited += 1;
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        let mut children = Vec::new();
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let Ok(file_type) = entry.file_type() else { continue };
            if name == ".git" {
                found.push(ScannedRepo { path: dir.clone(), kind: repo_kind(&entry.path(), file_type.is_dir()) });
                if skip_ignored {
                    enclosing = git2::Repository::open(&dir).ok().map(|repo| std::rc::Rc::new((repo, dir.clone())));
                }
                continue;
            }
            // `file_type` does not follow links: a junction or symlink reads as neither a folder
            // nor a file here, so it is never entered.
            if file_type.is_dir() && level < depth && !exclude.contains(&name.to_lowercase()) {
                children.push(entry.path());
            }
        }
        // The workspace's own repository is left out: its .gitignore is where people list their
        // nested repositories and the folders holding them (`/services/`).
        if skip_ignored
            && let Some((repo, repo_dir)) = enclosing.as_deref()
            && repo_dir.as_path() != root
        {
            children.retain(|child| child.join(".git").exists() || !is_ignored(repo, repo_dir, child));
        }
        children.sort();
        queue.extend(children.into_iter().map(|child| (child, level + 1, enclosing.clone())));
    }
    found
}

/// Whether `repo`'s ignore rules (its `.gitignore` files, `info/exclude`, the global excludes)
/// leave out the folder `path`, which lies inside `repo_dir` (the repository's folder).
#[cfg(not(target_family = "wasm"))]
fn is_ignored(repo: &git2::Repository, repo_dir: &Path, path: &Path) -> bool {
    let Ok(relative) = path.strip_prefix(repo_dir) else { return false };
    let relative = relative.to_string_lossy().replace('\\', "/");
    if relative.is_empty() {
        return false;
    }
    // `dir/` matches folder-only patterns (`/work/`); plain `dir` the rest.
    [format!("{relative}/"), relative].iter().any(|candidate| repo.is_path_ignored(candidate).unwrap_or(false))
}

/// The remembered repositories and folded sections of each workspace folder.
#[cfg(not(target_family = "wasm"))]
mod memory {
    use std::{collections::BTreeMap, path::PathBuf};

    use serde::{Deserialize, Serialize};

    #[derive(Default, Serialize, Deserialize)]
    pub struct Remembered {
        pub repositories: Vec<String>,
        pub collapsed: Vec<String>,
    }

    fn file() -> Option<PathBuf> {
        paths::data_dir().map(|dir| dir.join("custom-git-repositories.json"))
    }

    fn read_all() -> BTreeMap<String, Remembered> {
        file().and_then(|file| std::fs::read_to_string(file).ok()).and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default()
    }

    pub fn load(workspace: &str) -> Remembered {
        read_all().remove(workspace).unwrap_or_default()
    }

    pub fn save(workspace: String, remembered: Remembered) {
        let Some(file) = file() else { return };
        let mut all = read_all();
        all.insert(workspace, remembered);
        if let Some(parent) = file.parent() {
            std::fs::create_dir_all(parent).ok();
        }
        if let Ok(text) = serde_json::to_string_pretty(&all) {
            std::fs::write(file, text).ok();
        }
    }
}

/// Hands the watcher's batches to the panel's task.
#[cfg(not(target_family = "wasm"))]
struct Sink(futures::channel::mpsc::UnboundedSender<athas_project::WorkspaceFileChanges>);

#[cfg(not(target_family = "wasm"))]
impl athas_project::WorkspaceChangeSink for Sink {
    fn deliver(&self, changes: &athas_project::WorkspaceFileChanges, _: &[athas_project::Subscriber]) {
        self.0.unbounded_send(changes.clone()).ok();
    }
}

impl GitPanel {
    /// Whether the panel shows several repositories, each in its own section.
    pub(crate) fn is_multi(&self) -> bool {
        !self.embedded && !self.children.is_empty()
    }

    /// The workspace's own repository and every section's, with their keys.
    fn own_key(&self) -> Option<String> {
        self.repo_root().map(|root| path_key(&root))
    }

    /// The sections' repositories after a scan: new ones get a section, gone ones lose theirs.
    pub(crate) fn sync_children(&mut self, scanned: Vec<ScannedRepo>, window: &mut Window, cx: &mut Context<Self>) {
        if self.embedded {
            return;
        }
        let own = self.own_key().or_else(|| {
            // The workspace folder's own repository is discovered in parallel with the scan; the
            // scan already knows whether the folder itself holds one.
            scanned.iter().find(|repo| same_path(&repo.path, &self.root)).map(|repo| path_key(&repo.path))
        });
        let wanted: Vec<ScannedRepo> = if self.settings.multi_repository {
            scanned.into_iter().filter(|repo| Some(path_key(&repo.path)) != own).collect()
        } else {
            Vec::new()
        };
        let wanted_keys: HashSet<String> = wanted.iter().map(|repo| path_key(&repo.path)).collect();
        let before = self.children.len();
        self.children.retain(|child| wanted_keys.contains(&child.key));
        let mut changed = before != self.children.len();
        for repo in wanted {
            let key = path_key(&repo.path);
            if self.children.iter().any(|child| child.key == key) {
                continue;
            }
            let child = self.new_child(key, repo.path, repo.kind, window, cx);
            self.children.push(child);
            changed = true;
        }
        if changed {
            let root_key = path_key(&self.root);
            self.children.sort_by(|a, b| relative_name(&a.key, &root_key).to_lowercase().cmp(&relative_name(&b.key, &root_key).to_lowercase()));
            self.remember();
            cx.notify();
        }
    }

    fn new_child(&mut self, key: String, path: PathBuf, kind: RepoKind, window: &mut Window, cx: &mut Context<Self>) -> RepoChild {
        let discover = self.discover.clone();
        let panel = cx.new(|cx| GitPanel::embedded(path.clone(), discover, window, cx));
        let subscriptions = vec![
            // A section's file rows open files and diffs through the workspace panel's events.
            cx.subscribe(&panel, |_, _, event: &GitPanelEvent, cx| {
                if let GitPanelEvent::OpenFile(path) = event {
                    cx.emit(GitPanelEvent::OpenFile(path.clone()));
                }
            }),
            // Its header (branch, counts) is drawn here.
            cx.observe(&panel, |_, _, cx| cx.notify()),
        ];
        RepoChild { key, path, kind, panel, _subscriptions: subscriptions }
    }

    /// Shows the repositories found the last time this folder was open, before the scan ends.
    pub(crate) fn restore_remembered_repositories(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        #[cfg(not(target_family = "wasm"))]
        {
            if !self.settings.multi_repository {
                return;
            }
            let remembered = memory::load(&path_key(&self.root));
            self.collapsed_keys = remembered.collapsed.into_iter().collect();
            self.self_collapsed = self.collapsed_keys.contains(&path_key(&self.root));
            let scanned: Vec<ScannedRepo> = remembered
                .repositories
                .into_iter()
                .map(PathBuf::from)
                .filter(|path| path.join(".git").exists())
                .map(|path| {
                    let dot_git = path.join(".git");
                    let kind = repo_kind(&dot_git, dot_git.is_dir());
                    ScannedRepo { path, kind }
                })
                .collect();
            if !scanned.is_empty() {
                self.sync_children(scanned, window, cx);
            }
        }
        #[cfg(target_family = "wasm")]
        let _ = (window, cx);
    }

    fn remember(&self) {
        #[cfg(not(target_family = "wasm"))]
        {
            let remembered = memory::Remembered {
                repositories: self.children.iter().map(|child| child.path.to_string_lossy().into_owned()).collect(),
                collapsed: self.collapsed_keys.iter().cloned().collect(),
            };
            let workspace = path_key(&self.root);
            std::thread::spawn(move || memory::save(workspace, remembered));
        }
    }

    /// Watches the workspace folder; its batches refresh the sections whose files changed.
    pub(crate) fn start_watching(&mut self, cx: &mut Context<Self>) {
        #[cfg(not(target_family = "wasm"))]
        {
            use futures::StreamExt as _;
            let root = self.root.clone();
            if !root.is_dir() {
                return;
            }
            let (sender, mut receiver) = futures::channel::mpsc::unbounded();
            let setup = cx.background_spawn(async move {
                let watcher = athas_project::FileWatcher::new(std::sync::Arc::new(Sink(sender)));
                match watcher.watch_root(&root, athas_project::Subscriber::Window("git-panel".into())) {
                    Ok(()) => Some(watcher),
                    Err(error) => {
                        log::warn!("[git] could not watch {}: {error}; falling back to polling", root.display());
                        None
                    }
                }
            });
            self._watch_task = Some(cx.spawn(async move |this, cx| {
                let watcher = setup.await;
                let started = watcher.is_some();
                if this
                    .update(cx, |this, _| {
                        this.watching = started;
                        this._watcher = watcher.map(|watcher| Box::new(watcher) as Box<dyn std::any::Any>);
                    })
                    .is_err()
                    || !started
                {
                    return;
                }
                while let Some(mut batch) = receiver.next().await {
                    while let Ok(more) = receiver.try_recv() {
                        batch.rescan |= more.rescan;
                        batch.git_changed |= more.git_changed;
                        batch.changes.extend(more.changes);
                        batch.git_paths.extend(more.git_paths);
                    }
                    if this.update(cx, |this, cx| this.apply_watched(&batch, cx)).is_err() {
                        break;
                    }
                }
            }));
        }
        #[cfg(target_family = "wasm")]
        let _ = cx;
    }

    /// Refreshes the sections a watcher batch touches: the working tree of the repository
    /// holding each changed file, everything of a repository whose `.git` state moved.
    #[cfg(not(target_family = "wasm"))]
    fn apply_watched(&mut self, batch: &athas_project::WorkspaceFileChanges, cx: &mut Context<Self>) {
        if !self.settings.auto_refresh {
            return;
        }
        if batch.rescan {
            self.reload_all(Reload::Status, cx);
            return;
        }
        // The deepest repository holding a path owns it: `MyProject/Backend/x` is Backend's.
        let mut repos: Vec<(String, Option<usize>)> = Vec::new();
        if let Some(own) = self.own_key() {
            repos.push((own, None));
        }
        repos.extend(self.children.iter().enumerate().map(|(index, child)| (child.key.clone(), Some(index))));
        let owner = |path: &str| -> Option<Option<usize>> {
            let key = path_key(Path::new(path));
            repos.iter().filter(|(repo, _)| key_within(&key, repo)).max_by_key(|(repo, _)| repo.len()).map(|(_, target)| *target)
        };

        let mut status: Vec<Option<usize>> = Vec::new();
        let mut full: Vec<Option<usize>> = Vec::new();
        let mut everything = false;
        for path in &batch.git_paths {
            let normalized = path.replace('\\', "/");
            if normalized.contains("/.git/modules/") || normalized.contains("/.git/worktrees/") {
                // A submodule's or linked worktree's state lives in its parent's `.git`.
                everything = true;
                continue;
            }
            if let Some(target) = owner(path)
                && !full.contains(&target)
            {
                full.push(target);
            }
        }
        if batch.git_changed && batch.git_paths.is_empty() {
            everything = true;
        }
        for change in &batch.changes {
            if let Some(target) = owner(&change.path)
                && !status.contains(&target)
                && !full.contains(&target)
            {
                status.push(target);
            }
        }
        log::debug!(
            "[git] watcher batch: {} changes, {} git paths -> full {:?}, status {:?}, everything {everything}",
            batch.changes.len(),
            batch.git_paths.len(),
            full,
            status
        );
        if everything {
            self.reload_all(Reload::Full, cx);
            return;
        }
        for (targets, kind) in [(full, Reload::Full), (status, Reload::Status)] {
            for target in targets {
                match target {
                    None => self.reload(kind, cx),
                    Some(index) => {
                        if let Some(child) = self.children.get(index).map(|child| child.panel.clone()) {
                            child.update(cx, |child, cx| child.reload(kind, cx));
                        }
                    }
                }
            }
        }
    }

    /// Reloads the workspace's repository and every section.
    pub(crate) fn reload_all(&mut self, kind: Reload, cx: &mut Context<Self>) {
        match self.repo {
            RepoState::Ready(_) => self.reload(kind, cx),
            RepoState::Missing { .. } if kind == Reload::Full => self.discover(self.root.clone(), cx),
            _ => {}
        }
        for child in &self.children {
            child.panel.update(cx, |child, cx| match child.repo {
                RepoState::Ready(_) => child.reload(kind, cx),
                RepoState::Missing { .. } if kind == Reload::Full => child.discover(child.root.clone(), cx),
                _ => {}
            });
        }
    }

    /// The window came to the front. Before this build every activation reread everything --
    /// including `git stash list` and `git worktree list` processes, whose console windows took
    /// the focus away and brought it back, which reread everything again: the endless stream of
    /// CMD windows on Windows. Now it rereads the working trees (in-process, libgit2) at most
    /// every couple of seconds, and the full state at most once a minute.
    pub(crate) fn on_window_activated(&mut self, cx: &mut Context<Self>) {
        if !self.settings.auto_refresh {
            if matches!(self.repo, RepoState::Missing { .. }) {
                self.discover(self.root.clone(), cx);
            }
            return;
        }
        let now = web_time::Instant::now();
        if self.last_activation_reload.is_some_and(|last| now.duration_since(last) < ACTIVATION_DEBOUNCE) {
            return;
        }
        self.last_activation_reload = Some(now);
        let full_due = self.last_full_reload.is_none_or(|last| now.duration_since(last) >= ACTIVATION_FULL_RELOAD);
        match self.repo {
            RepoState::Missing { .. } => self.discover(self.root.clone(), cx),
            _ => {}
        }
        self.reload_all(if full_due { Reload::Full } else { Reload::Status }, cx);
    }

    fn toggle_repository(&mut self, key: Option<String>, cx: &mut Context<Self>) {
        let key = key.unwrap_or_else(|| path_key(&self.root));
        if !self.collapsed_keys.remove(&key) {
            self.collapsed_keys.insert(key.clone());
        }
        self.self_collapsed = self.collapsed_keys.contains(&path_key(&self.root));
        self.remember();
        cx.notify();
    }

    fn set_all_collapsed(&mut self, collapsed: bool, cx: &mut Context<Self>) {
        self.collapsed_keys.clear();
        if collapsed {
            self.collapsed_keys.insert(path_key(&self.root));
            self.collapsed_keys.extend(self.children.iter().map(|child| child.key.clone()));
        }
        self.self_collapsed = collapsed;
        self.remember();
        cx.notify();
    }

    /// What a section header shows for a panel: branch, counts, whether it is still loading.
    fn summary(panel: &GitPanel) -> Summary {
        let (ahead, behind) = panel.ahead_behind();
        let untracked = panel.groups.unstaged.iter().filter(|file| matches!(file.status, crate::FileStatus::Untracked)).count();
        Summary {
            branch: match (&panel.repo, panel.tree.as_ref()) {
                (RepoState::Ready(_), Some(tree)) if tree.branch.is_empty() || tree.branch == "HEAD" => Some("detached".into()),
                (RepoState::Ready(_), Some(tree)) => Some(tree.branch.clone().into()),
                _ => None,
            },
            loading: matches!(panel.repo, RepoState::Discovering) || (matches!(panel.repo, RepoState::Ready(_)) && panel.tree.is_none()),
            missing: matches!(panel.repo, RepoState::Missing { .. }),
            staged: panel.groups.staged.len(),
            unstaged: panel.groups.unstaged.len() - untracked,
            untracked,
            ahead,
            behind,
        }
    }

    /// Source Control with several repositories: a header, then one section per repository.
    pub(crate) fn render_multi(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let root_key = path_key(&self.root);
        let mut sections: Vec<AnyElement> = Vec::new();

        let own_ready = matches!(self.repo, RepoState::Ready(_));
        let mut total_changes = 0;
        if own_ready {
            let summary = Self::summary(self);
            total_changes += summary.staged + summary.unstaged + summary.untracked;
            let name = self.root.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_else(|| self.root.display().to_string());
            let collapsed = self.self_collapsed;
            sections.push(self.render_repo_header(0, name.into(), RepoKind::Repository, &summary, collapsed, None, cx));
            let amount = ui::disclosure_frame("git-repo-fold-0", !collapsed, window, cx);
            if amount > 0. {
                let body = div().id("git-repo-body-0").w_full().flex().flex_col().child(self.render_embedded_body(window, cx));
                sections.extend(ui::disclosure_body("git-repo-fold-0", amount, body, window, cx));
            }
        }
        let children: Vec<(String, PathBuf, RepoKind, Entity<GitPanel>)> =
            self.children.iter().map(|child| (child.key.clone(), child.path.clone(), child.kind, child.panel.clone())).collect();
        for (index, (key, _path, kind, panel)) in children.into_iter().enumerate() {
            let summary = Self::summary(panel.read(cx));
            total_changes += summary.staged + summary.unstaged + summary.untracked;
            let collapsed = self.collapsed_keys.contains(&key);
            let name = relative_name(&key, &root_key);
            sections.push(self.render_repo_header(index + 1, name.into(), kind, &summary, collapsed, Some(key.clone()), cx));
            let fold = ("git-repo-fold", index + 1);
            let amount = ui::disclosure_frame(fold, !collapsed, window, cx);
            if amount > 0. {
                let body = div().id(("git-repo-body", index + 1)).w_full().flex().flex_col().child(panel);
                sections.extend(ui::disclosure_body(fold, amount, body, window, cx));
            }
        }

        let count = self.children.len() + usize::from(own_ready);
        let detail = format!("{count} repositories · {total_changes} changes");
        let all_collapsed = (!own_ready || self.self_collapsed) && self.children.iter().all(|child| self.collapsed_keys.contains(&child.key));
        let header_buttons = div()
            .flex()
            .items_center()
            .gap(px(2.))
            .child(
                Button::icon("git-collapse-all", if all_collapsed { IconName::ChevronDown } else { IconName::ChevronRight })
                    .size(ButtonSize::Small)
                    .plane(Plane::Page)
                    .tooltip(if all_collapsed { "Expand all repositories" } else { "Collapse all repositories" })
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.set_all_collapsed(!all_collapsed, cx))),
            )
            .child(self.render_header_buttons(cx));
        let more = self.render_more_button(cx);

        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .child(ui::PanelHeader::new("Source Control").detail(detail).more(more).trailing(header_buttons))
            .child(
                div()
                    .id("git-multi-scroll")
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .overflow_x_hidden()
                    .overflow_y_scroll()
                    .track_scroll(&self.multi_scroll)
                    .children(sections)
                    .scrollbar_with_on(ui::Plane::Page, &self.multi_scroll),
            )
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn render_repo_header(
        &self,
        index: usize,
        name: SharedString,
        kind: RepoKind,
        summary: &Summary,
        collapsed: bool,
        key: Option<String>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let colors = cx.theme().colors.clone();
        let hover = colors.accent;
        let mut badges: Vec<AnyElement> = Vec::new();
        let badge = |text: String, color: gpui::Hsla, tip: &'static str| {
            div().id(SharedString::from(format!("{tip}-{index}"))).px(px(4.)).text_color(color).child(text).tooltip(ui::Tooltip::text(tip)).into_any_element()
        };
        if summary.staged > 0 {
            badges.push(badge(format!("●{}", summary.staged), colors.git_added, "Staged"));
        }
        if summary.unstaged > 0 {
            badges.push(badge(format!("M{}", summary.unstaged), colors.git_modified, "Changed"));
        }
        if summary.untracked > 0 {
            badges.push(badge(format!("U{}", summary.untracked), colors.git_untracked, "Untracked"));
        }
        if summary.ahead > 0 {
            badges.push(badge(format!("↑{}", summary.ahead), colors.subtle_foreground, "Commits to push"));
        }
        if summary.behind > 0 {
            badges.push(badge(format!("↓{}", summary.behind), colors.subtle_foreground, "Commits to pull"));
        }
        let state: SharedString = if summary.loading {
            "loading…".into()
        } else if summary.missing {
            "not readable".into()
        } else {
            summary.branch.clone().unwrap_or_default()
        };
        let tooltip = format!("{name} ({})", kind.label());
        div()
            .id(("git-repo-header", index))
            .flex()
            .flex_none()
            .items_center()
            .gap(px(6.))
            .h(px(28.))
            .px(px(8.))
            .mt(px(if index == 0 { 0. } else { 2. }))
            .border_t_1()
            .border_color(colors.border)
            .text_size(typography::text_sm())
            .cursor_pointer()
            .hover(move |style| style.bg(hover))
            .child(Icon::new(if collapsed { IconName::ChevronRight } else { IconName::ChevronDown }).size(IconSize::XSmall).color(colors.subtle_foreground))
            .child(Icon::new(kind.icon()).size(IconSize::XSmall).color(colors.subtle_foreground))
            .child(div().min_w_0().truncate().font_weight(typography::MEDIUM).text_color(colors.foreground).child(name))
            .child(div().flex_none().min_w_0().max_w(px(140.)).truncate().text_size(typography::text_caption()).text_color(colors.subtle_foreground).child(state))
            .child(div().flex_1())
            .child(div().flex().flex_none().items_center().text_size(typography::text_caption()).children(badges))
            .tooltip(ui::Tooltip::text(tooltip))
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.toggle_repository(key.clone(), cx)))
            .into_any_element()
    }
}

/// A section header's facts.
struct Summary {
    branch: Option<SharedString>,
    loading: bool,
    missing: bool,
    staged: usize,
    unstaged: usize,
    untracked: usize,
    ahead: usize,
    behind: usize,
}

/// A repository's name in its header: its path inside the workspace folder.
fn relative_name(key: &str, root_key: &str) -> String {
    match key.strip_prefix(root_key) {
        Some(rest) if !rest.is_empty() => rest.trim_start_matches('/').to_string(),
        _ => key.rsplit('/').next().unwrap_or(key).to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn git(dir: &Path, args: &[&str]) {
        let status = std::process::Command::new("git").args(args).current_dir(dir).output().expect("git runs");
        assert!(status.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&status.stderr));
    }

    fn init(dir: &Path) {
        std::fs::create_dir_all(dir).unwrap();
        git(dir, &["init", "-q", "-b", "main"]);
        git(dir, &["config", "user.name", "Test"]);
        git(dir, &["config", "user.email", "test@example.com"]);
        git(dir, &["config", "commit.gpgsign", "false"]);
        std::fs::write(dir.join("README.md"), "x\n").unwrap();
        git(dir, &["add", "."]);
        git(dir, &["commit", "-q", "-m", "init"]);
    }

    #[test]
    fn finds_nested_repositories_submodules_and_worktrees_at_any_depth() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("MyProject");
        init(&root);
        for nested in ["Backend", "Frontend", "Documentation", "Services/ServiceA", "Services/ServiceB", "a/b/c/d/Deep"] {
            init(&root.join(nested));
        }
        // The root marks its nested repositories as ignored: still listed.
        // ... and the folders that hold them (`/Services/`, `/a/`): still searched.
        std::fs::write(root.join(".gitignore"), "/Backend/\n/Frontend/\n/Services/\n/a/\n").unwrap();
        // A repository's ignored scratch folder with throwaway repositories: not listed.
        std::fs::write(root.join("Backend/.gitignore"), "/work/\n").unwrap();
        init(&root.join("Backend/work/test-1/repo"));
        // Not entered: excluded folders, however deep.
        init(&root.join("node_modules/pkg"));
        init(&root.join("Backend/bin/Debug/stale"));
        // A submodule and a linked worktree.
        let library = temp.path().join("library");
        init(&library);
        git(&root, &["-c", "protocol.file.allow=always", "submodule", "add", "-q", library.to_str().unwrap(), "libs/library"]);
        git(&root.join("Backend"), &["worktree", "add", "-q", "-b", "feature", root.join("Backend-feature").to_str().unwrap()]);

        let exclude: Vec<String> = settings::DEFAULT_REPOSITORY_SCAN_EXCLUDE.iter().map(|name| name.to_lowercase()).collect();
        let found = scan(&root, 6, &exclude, true);
        let names: Vec<(String, RepoKind)> = found
            .iter()
            .map(|repo| (repo.path.strip_prefix(&root).unwrap().to_string_lossy().replace('\\', "/"), repo.kind))
            .collect();
        for expected in ["", "Backend", "Frontend", "Documentation", "Services/ServiceA", "Services/ServiceB", "a/b/c/d/Deep"] {
            assert!(names.iter().any(|(name, kind)| name == expected && *kind == RepoKind::Repository), "{expected} missing from {names:?}");
        }
        assert!(names.contains(&("libs/library".to_string(), RepoKind::Submodule)), "{names:?}");
        assert!(names.contains(&("Backend-feature".to_string(), RepoKind::Worktree)), "{names:?}");
        assert!(!names.iter().any(|(name, _)| name.contains("node_modules") || name.contains("/bin/")), "{names:?}");
        assert!(!names.iter().any(|(name, _)| name.contains("work/")), "ignored scratch repositories: {names:?}");
        // With ignored folders searched, they are listed.
        let everything = scan(&root, 6, &exclude, false);
        assert!(everything.iter().any(|repo| repo.path.ends_with("repo")), "{everything:?}");

        // The depth limit holds.
        let shallow = scan(&root, 2, &exclude, true);
        assert!(!shallow.iter().any(|repo| repo.path.ends_with("Deep")));
        assert!(shallow.iter().any(|repo| repo.path.ends_with("ServiceA")));
    }

    #[test]
    fn path_keys_match_libgit2_and_scan_spellings() {
        if cfg!(windows) {
            assert!(same_path(Path::new("C:/work/app/backend/"), Path::new(r"C:\work\app\backend")));
            assert!(same_path(Path::new(r"\\?\C:\work\app"), Path::new("c:/work/app")));
        }
        assert!(same_path(Path::new("/a/b/"), Path::new("/a/b")));
        assert!(key_within("/a/b/c.rs", "/a/b"));
        assert!(key_within("/a/b", "/a/b"));
        assert!(!key_within("/a/bc/d.rs", "/a/b"));
        assert_eq!(relative_name("/w/services/a", "/w"), "services/a");
    }
}
