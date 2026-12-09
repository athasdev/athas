//! One status per repository, read once and shared. The project hub keeps the project's store
//! for as long as the project is in front; the panel, the file tree's colours, Quick Open, the
//! project overview and the views told through `workbench_api` (editors, diffs, the agent) all
//! show the same read instead of each reading git.
//!
//! A read starts when someone asks ([`GitStore::read`]: the panel, on the project watcher's
//! changes or its fallback poll), and when files under the repository change, git's own included
//! (`workbench_api::touch_repository`, from the project watcher, a save, a hunk action). It
//! watches and polls nothing itself, so an idle window does no git work. Reads never overlap:
//! asks that come in during one share the next.

use std::{collections::HashMap, path::PathBuf, sync::Arc, time::Duration};

use futures::channel::oneshot;
use gpui::{App, AppContext, Context, Entity, EventEmitter, Global, Task, WeakEntity};

use crate::repository::{GitRepository, WorkingTree};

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
    /// The diff numbers of the last read, still being counted.
    stats: Option<Task<()>>,
    /// Bumped by every read, so numbers that arrive for a status that has been replaced are
    /// dropped instead of put on the new one.
    reads: u64,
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
        let mut store = Self {
            repo,
            status: None,
            reading: false,
            waiting: Vec::new(),
            again: false,
            scheduled: None,
            stats: None,
            reads: 0,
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

    /// The last status when no read is running or waiting to, else the next read's.
    pub fn current(&mut self, cx: &mut Context<Self>) -> oneshot::Receiver<StatusResult> {
        match &self.status {
            Some(status) if !self.reading && self.scheduled.is_none() => {
                let (sender, receiver) = oneshot::channel();
                sender.send(status.clone()).ok();
                receiver
            }
            _ => self.read(cx),
        }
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
        self.reads += 1;
        self.stats = None;
        // The numbers come after the status, so a read of the same files starts from the ones
        // it had: without them every read would blank the counts for as long as the diff
        // takes, and a save would make them flicker.
        let status = match (&self.status, status) {
            (Some(Ok(old)), Ok(tree)) if tree.stats.is_empty() && tree.files == old.files => {
                Ok(WorkingTree { stats: old.stats.clone(), ..tree })
            }
            (_, status) => status,
        };
        for sender in waiting {
            sender.send(status.clone()).ok();
        }
        if self.status.as_ref() != Some(&status) {
            self.publish(status, cx);
        }
        if !self.waiting.is_empty() || self.again {
            self.start(cx);
            return;
        }
        self.count_lines(cx);
    }

    /// Puts the status in and tells everyone watching.
    fn publish(&mut self, status: StatusResult, cx: &mut Context<Self>) {
        let head = status.as_ref().ok().and_then(|tree| tree.head.clone());
        let changed_files = status.as_ref().map_or(0, |tree| tree.files.iter().map(|file| &file.path).collect::<std::collections::HashSet<_>>().len());
        self.status = Some(status);
        workbench_api::publish_repository(cx, self.repo.root().to_path_buf(), head, changed_files);
        cx.emit(GitStoreEvent::Changed);
    }

    /// The lines each file adds and removes, read after the status it belongs to: the diff
    /// behind them costs an order of magnitude more than the status on a large working tree,
    /// and the file list should not wait on decoration.
    fn count_lines(&mut self, cx: &mut Context<Self>) {
        let Some(Ok(tree)) = self.status.as_ref() else { return };
        if tree.files.is_empty() {
            return;
        }
        let repo = self.repo.clone();
        let read = self.reads;
        self.stats = Some(cx.spawn(async move |this, cx| {
            let Some(stats) = cx.background_spawn(async move { repo.diff_stats() }).await else { return };
            let Ok(stats) = stats else { return };
            this.update(cx, |store, cx| {
                store.stats = None;
                // Another read has been and gone: its own numbers are on the way.
                if store.reads != read {
                    return;
                }
                let Some(Ok(tree)) = store.status.clone() else { return };
                if tree.stats == stats {
                    return;
                }
                store.publish(Ok(WorkingTree { stats, ..tree }), cx);
            })
            .ok();
        }));
    }
}
