//! One status per repository, read once and shared. The panel, the file tree's colours and the
//! views told through `workbench_api` all show the same read instead of each polling git.
//!
//! A read starts when someone asks ([`GitStore::read`]), when git's own files change (a commit,
//! a checkout, a stage from a terminal), when something in the app writes under the repository
//! (`workbench_api::touch_repository`), and every few seconds while a window is active, for edits
//! made outside the app. Reads never overlap: asks that come in during one share the next.

use std::{collections::HashMap, path::PathBuf, sync::Arc, time::Duration};

use futures::channel::oneshot;
use gpui::{App, AppContext, Context, Entity, EventEmitter, Global, Task, WeakEntity};

use crate::repository::{GitRepository, WorkingTree};

/// How often the status is read while a window is active, for changes no event reports.
const POLL_INTERVAL: Duration = Duration::from_secs(4);
/// How long a burst of events (a checkout touching many files) settles before one read.
const SETTLE: Duration = Duration::from_millis(150);

pub type StatusResult = Result<WorkingTree, String>;

pub enum GitStoreEvent {
    /// A read finished with a status that differs from the last one.
    Changed,
}

pub struct GitStore {
    repo: Arc<dyn GitRepository>,
    status: Option<StatusResult>,
    reading: bool,
    /// Asks waiting for the next read; a read takes all of them when it starts.
    waiting: Vec<oneshot::Sender<StatusResult>>,
    /// A read without anyone waiting, asked for while one ran.
    again: bool,
    scheduled: Option<Task<()>>,
    _poll: Task<()>,
    #[cfg(not(target_family = "wasm"))]
    _watcher: Option<notify::RecommendedWatcher>,
}

impl EventEmitter<GitStoreEvent> for GitStore {}

#[derive(Default)]
struct Stores(HashMap<PathBuf, WeakEntity<GitStore>>);

impl Global for Stores {}

/// Lets `workbench_api::touch_repository` reach the stores.
pub(crate) fn init(cx: &mut App) {
    workbench_api::on_repository_touched(cx, |path, cx| {
        for store in GitStore::live(cx) {
            let root = store.read(cx).repo.root().to_path_buf();
            if path.starts_with(&root) || root.starts_with(path) {
                store.update(cx, |store, cx| store.schedule(cx));
            }
        }
    });
}

impl GitStore {
    /// The store of `repo`'s working tree, made the first time anyone asks. It lives while
    /// someone holds it.
    pub fn for_repository(repo: Arc<dyn GitRepository>, cx: &mut App) -> Entity<GitStore> {
        let root = repo.root().to_path_buf();
        if let Some(store) = cx.try_global::<Stores>().and_then(|stores| stores.0.get(&root)).and_then(WeakEntity::upgrade) {
            return store;
        }
        let store = cx.new(|cx| GitStore::new(repo, cx));
        let stores = cx.default_global::<Stores>();
        stores.0.retain(|_, store| store.upgrade().is_some());
        stores.0.insert(root, store.downgrade());
        store
    }

    fn live(cx: &App) -> Vec<Entity<GitStore>> {
        cx.try_global::<Stores>().map(|stores| stores.0.values().filter_map(WeakEntity::upgrade).collect()).unwrap_or_default()
    }

    fn new(repo: Arc<dyn GitRepository>, cx: &mut Context<Self>) -> Self {
        let poll = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(POLL_INTERVAL).await;
                let polled = this.update(cx, |store, cx| {
                    let enabled = !cx.has_global::<settings::SettingsStore>() || settings::get(cx).auto_refresh_git_status;
                    if enabled && cx.active_window().is_some() {
                        store.start_or_queue(cx);
                    }
                });
                if polled.is_err() {
                    break;
                }
            }
        });
        let mut store = Self {
            #[cfg(not(target_family = "wasm"))]
            _watcher: watch_git_dir(repo.root(), cx),
            repo,
            status: None,
            reading: false,
            waiting: Vec::new(),
            again: false,
            scheduled: None,
            _poll: poll,
        };
        store.start_or_queue(cx);
        store
    }

    pub fn repository(&self) -> &Arc<dyn GitRepository> {
        &self.repo
    }

    /// The last status read, if one finished.
    pub fn status(&self) -> Option<&StatusResult> {
        self.status.as_ref()
    }

    /// A status read that starts after this call, so it sees every change made before it.
    pub fn read(&mut self, cx: &mut Context<Self>) -> oneshot::Receiver<StatusResult> {
        let (sender, receiver) = oneshot::channel();
        self.waiting.push(sender);
        if !self.reading {
            self.start(cx);
        }
        receiver
    }

    /// Reads again once a burst of changes settles.
    pub fn schedule(&mut self, cx: &mut Context<Self>) {
        self.scheduled = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SETTLE).await;
            this.update(cx, |store, cx| {
                store.scheduled = None;
                store.start_or_queue(cx);
            })
            .ok();
        }));
    }

    fn start_or_queue(&mut self, cx: &mut Context<Self>) {
        if self.reading {
            self.again = true;
        } else {
            self.start(cx);
        }
    }

    fn start(&mut self, cx: &mut Context<Self>) {
        self.reading = true;
        self.again = false;
        let waiting = std::mem::take(&mut self.waiting);
        let repo = self.repo.clone();
        let task = cx.background_spawn(async move { repo.status().map_err(|error| error.to_string()) });
        cx.spawn(async move |this, cx| {
            let status = task.await;
            this.update(cx, |store, cx| store.finish(status, waiting, cx)).ok();
        })
        .detach();
    }

    fn finish(&mut self, status: StatusResult, waiting: Vec<oneshot::Sender<StatusResult>>, cx: &mut Context<Self>) {
        self.reading = false;
        for sender in waiting {
            sender.send(status.clone()).ok();
        }
        if self.status.as_ref() != Some(&status) {
            let head = status.as_ref().ok().and_then(|tree| tree.head.clone());
            self.status = Some(status);
            workbench_api::publish_repository(cx, self.repo.root().to_path_buf(), head);
            cx.emit(GitStoreEvent::Changed);
        }
        if !self.waiting.is_empty() || self.again {
            self.start(cx);
        }
    }
}

/// Watches the files git itself writes when the repository changes: HEAD, the index, refs and a
/// merge's state. Not the working tree: the file tree's watcher, saves and the poll cover that.
#[cfg(not(target_family = "wasm"))]
fn watch_git_dir(root: &std::path::Path, cx: &mut Context<GitStore>) -> Option<notify::RecommendedWatcher> {
    use futures::StreamExt as _;
    use notify::{RecursiveMode, Watcher as _};

    let git_dir = git2::Repository::open(root).ok()?.path().to_path_buf();
    let (sender, mut receiver) = futures::channel::mpsc::unbounded::<()>();
    let watched = git_dir.clone();
    let mut watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
        let Ok(event) = event else { return };
        let relevant = event.paths.iter().any(|path| {
            let Ok(relative) = path.strip_prefix(&watched) else { return false };
            let name = relative.to_string_lossy();
            !name.ends_with(".lock") && (relative.starts_with("refs") || matches!(name.as_ref(), "HEAD" | "index" | "packed-refs" | "MERGE_HEAD" | "ORIG_HEAD"))
        });
        if relevant {
            sender.unbounded_send(()).ok();
        }
    })
    .ok()?;
    watcher.watch(&git_dir, RecursiveMode::NonRecursive).ok()?;
    watcher.watch(&git_dir.join("refs"), RecursiveMode::Recursive).ok();
    cx.spawn(async move |this, cx| {
        while receiver.next().await.is_some() {
            if this.update(cx, |store, cx| store.schedule(cx)).is_err() {
                break;
            }
        }
    })
    .detach();
    Some(watcher)
}
