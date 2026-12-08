//! The services of the project in front, kept for as long as it is in front, whichever tools are
//! showing: its one file watcher, which the Files tool, the search indexes, Source Control, the
//! git store and the open editors all hear of changes from, and its repository's git store,
//! which the Files tool's colours, Quick Open and the project overview read.

use std::path::PathBuf;

use file_tree::{Changes, ProjectWatcher, WatcherEvent};
use gpui::{AppContext as _, Context, Entity, EntityId, Subscription, Task};

use crate::{Workbench, remote_projects};

pub(crate) struct ProjectHub {
    pub root: PathBuf,
    pub watcher: Entity<ProjectWatcher>,
    folders: Vec<PathBuf>,
    _subscription: Subscription,
    /// The status of the repository holding the project, shared with Source Control (local
    /// projects).
    git: Option<(Entity<git_panel::GitStore>, Subscription)>,
    /// The Files tool that was last shown `git`'s status.
    git_tree: Option<EntityId>,
    _discover: Option<Task<()>>,
}

impl ProjectHub {
    pub fn git_store(&self) -> Option<&Entity<git_panel::GitStore>> {
        self.git.as_ref().map(|(store, _)| store)
    }
}

impl Workbench {
    /// Keeps the hub of the project in front: made when it comes to the front, dropped with its
    /// watch when it leaves.
    pub(crate) fn sync_project_hub(&mut self, cx: &mut Context<Self>) {
        let Some(project) = self.state.active_project() else {
            self.project_hub = None;
            return;
        };
        let root = PathBuf::from(&project.path);
        let folders: Vec<PathBuf> = project.folders.iter().map(PathBuf::from).collect();
        if self.project_hub.as_ref().is_some_and(|hub| hub.root != root) {
            self.project_hub = None;
        }
        let hub = self.project_hub.get_or_insert_with(|| {
            let (fs, local) = match remote_projects::file_tree_fs(&root) {
                Some(fs) => (fs, false),
                None => (file_tree::local_fs(), true),
            };
            let watcher = cx.new(|cx| ProjectWatcher::new(root.clone(), fs, local, cx));
            let subscription = cx.subscribe(&watcher, |this, _, event: &WatcherEvent, cx| match event {
                WatcherEvent::Ready => {
                    this.sync_editor_disk_events(cx);
                    this.sync_git_panel_watch(cx);
                }
                WatcherEvent::Changed(changes) => {
                    this.files_changed(changes, cx);
                    if let Some((git, _)) = &this.git_panel {
                        git.update(cx, |git, cx| git.watched_changes(&changes.paths, &changes.git_paths, changes.git_changed, changes.rescan, cx));
                    }
                }
            });
            let discover = local.then(|| {
                let root = root.clone();
                cx.spawn(async move |this, cx| {
                    let found = root.clone();
                    let Some(repo) = cx.background_spawn(async move { git_panel::discover_repository(&found) }).await else { return };
                    this.update(cx, |this, cx| {
                        let store = git_panel::GitStore::for_repository(repo, cx);
                        let subscription = cx.subscribe(&store, |this, store, _: &git_panel::GitStoreEvent, cx| this.repository_changed(&store, cx));
                        let Some(hub) = this.project_hub.as_mut().filter(|hub| hub.root == root) else { return };
                        hub.git = Some((store.clone(), subscription));
                        this.repository_changed(&store, cx);
                    })
                    .ok();
                })
            });
            ProjectHub { root: root.clone(), watcher, folders: Vec::new(), _subscription: subscription, git: None, git_tree: None, _discover: discover }
        });
        if hub.folders != folders {
            hub.watcher.update(cx, |watcher, cx| watcher.set_extra_roots(&folders, cx));
            hub.folders = folders;
            self.sync_editor_disk_events(cx);
        }
    }

    fn repository_changed(&mut self, store: &Entity<git_panel::GitStore>, cx: &mut Context<Self>) {
        let tree = self.file_tree.as_ref().map(|(tree, _)| tree.entity_id());
        if let Some(hub) = &mut self.project_hub {
            hub.git_tree = tree;
        }
        self.show_tree_git_status(store, cx);
        cx.notify();
    }

    /// Shows the repository's status in a Files tool that has not been shown it yet.
    pub(crate) fn sync_tree_git_status(&mut self, cx: &mut Context<Self>) {
        let Some(tree) = self.file_tree.as_ref().map(|(tree, _)| tree.entity_id()) else { return };
        let Some(hub) = &mut self.project_hub else { return };
        if hub.git_tree == Some(tree) {
            return;
        }
        let Some((store, _)) = &hub.git else { return };
        let store = store.clone();
        hub.git_tree = Some(tree);
        self.show_tree_git_status(&store, cx);
    }

    /// Tells Source Control whether the project's watcher is up, so it stops polling while it is.
    pub(crate) fn sync_git_panel_watch(&mut self, cx: &mut Context<Self>) {
        let watched = self.project_hub.as_ref().is_some_and(|hub| hub.watcher.read(cx).is_ready());
        if let Some((git, _)) = &self.git_panel {
            git.update(cx, |git, _| git.set_watched(watched));
        }
    }

    /// Tells `editor` whether the project's watcher reports changes to its file, so it can stop
    /// polling for them.
    pub(crate) fn sync_editor_disk_events(&mut self, cx: &mut Context<Self>) {
        let editors: Vec<Entity<editor::Editor>> = self.centre_views.values().filter_map(|view| view.editor.clone()).collect();
        for editor in editors {
            self.set_editor_disk_events(&editor, cx);
        }
    }

    pub(crate) fn set_editor_disk_events(&self, editor: &Entity<editor::Editor>, cx: &mut Context<Self>) {
        let covered = self.project_hub.as_ref().is_some_and(|hub| hub.watcher.read(cx).reports_changes(editor.read(cx).path()));
        editor.update(cx, |editor, _| editor.set_disk_events(covered));
    }

    /// The open files that changed are checked now, once each however many views show them:
    /// the others follow the reload as an edit. After lost events every file in the project is
    /// checked.
    fn files_changed(&mut self, changes: &Changes, cx: &mut Context<Self>) {
        let Some(hub) = &self.project_hub else { return };
        let roots: Vec<PathBuf> = std::iter::once(hub.root.clone()).chain(hub.folders.iter().cloned()).collect();
        let mut documents = std::collections::HashSet::new();
        let editors: Vec<Entity<editor::Editor>> = self
            .centre_views
            .values()
            .filter_map(|view| view.editor.clone())
            .filter(|editor| {
                let editor = editor.read(cx);
                let path = editor.path();
                let changed = changes.paths.iter().any(|changed| changed == path) || (changes.rescan && roots.iter().any(|root| path.starts_with(root)));
                changed && documents.insert(editor.document_id())
            })
            .collect();
        for editor in editors {
            editor.update(cx, |editor, cx| editor.disk_changed(cx));
        }
    }
}
