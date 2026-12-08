//! A project's one watch of its folders. The tree, the search indexes, the git store and the open
//! editors all hear of changes from it, so the files are watched once however many views are
//! open, and whether or not the Files tool is.

use std::{
    any::Any,
    collections::HashMap,
    path::{Path, PathBuf},
    sync::Arc,
};

use futures::StreamExt as _;
use gpui::{AppContext as _, Context, EventEmitter, Task};

use crate::{ChangeHook, fs::{Changes, Fs}};

pub enum WatcherEvent {
    /// The project's own folder is being watched: views of files it reports on can stop polling.
    Ready,
    Changed(Changes),
}

pub struct ProjectWatcher {
    fs: Arc<dyn Fs>,
    root: PathBuf,
    local: bool,
    ready: bool,
    sender: futures::channel::mpsc::UnboundedSender<Changes>,
    /// The folders to watch: the project's own, then those added to the workspace.
    folders: Vec<PathBuf>,
    /// The guards of the folders whose watch is up.
    guards: HashMap<PathBuf, Box<dyn Any + Send>>,
    /// Setting a watch up is the one blocking call; these hold those tasks.
    setup: Vec<Task<()>>,
    _receive: Task<()>,
}

impl EventEmitter<WatcherEvent> for ProjectWatcher {}

impl ProjectWatcher {
    /// Watches `root` through `fs`. `local` says the files are on this machine, where the
    /// watcher's ignore rules can tell which files it reports on.
    pub fn new(root: PathBuf, fs: Arc<dyn Fs>, local: bool, cx: &mut Context<Self>) -> Self {
        let (sender, mut receiver) = futures::channel::mpsc::unbounded::<Changes>();
        let receive = cx.spawn(async move |this, cx| {
            while let Some(mut changes) = receiver.next().await {
                while let Ok(more) = receiver.try_recv() {
                    changes.rescan |= more.rescan;
                    changes.git_changed |= more.git_changed;
                    changes.paths.extend(more.paths);
                    changes.git_paths.extend(more.git_paths);
                }
                let delivered = this.update(cx, |this, cx| {
                    if let Some(hook) = cx.try_global::<ChangeHook>().map(|hook| hook.0.clone()) {
                        hook(&this.root, &changes, cx);
                    }
                    cx.emit(WatcherEvent::Changed(changes));
                });
                if delivered.is_err() {
                    break;
                }
            }
        });
        let mut watcher = Self {
            fs,
            root: root.clone(),
            local,
            ready: false,
            sender,
            folders: vec![root.clone()],
            guards: HashMap::new(),
            setup: Vec::new(),
            _receive: receive,
        };
        watcher.watch(root, cx);
        watcher
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Whether the project's own folder is watched yet.
    pub fn is_ready(&self) -> bool {
        self.ready
    }

    /// Whether a change to `path` reaches the watcher's listeners: false before the watch is up,
    /// outside the watched folders, for ignored files, and for remote files, whose backends
    /// filter on their own terms.
    pub fn reports_changes(&self, path: &Path) -> bool {
        if !self.ready || !self.local {
            return false;
        }
        #[cfg(not(target_family = "wasm"))]
        {
            self.guards.keys().any(|root| athas_project::reports_changes(root, path))
        }
        #[cfg(target_family = "wasm")]
        {
            let _ = path;
            false
        }
    }

    /// Watches the folders added to the workspace beside the project's own.
    pub fn set_extra_roots(&mut self, roots: &[PathBuf], cx: &mut Context<Self>) {
        let folders: Vec<PathBuf> = std::iter::once(self.root.clone()).chain(roots.iter().cloned()).collect();
        let added: Vec<PathBuf> = folders.iter().filter(|folder| !self.folders.contains(folder)).cloned().collect();
        self.guards.retain(|watched, _| folders.contains(watched));
        self.folders = folders;
        for folder in added {
            self.watch(folder, cx);
        }
    }

    /// `Fs::watch` blocks: on Linux it walks the tree to register a watch per directory, and over
    /// a mounted remote filesystem that walk is network-bound. On the main thread it froze the
    /// whole window (#805), so it runs off it.
    fn watch(&mut self, folder: PathBuf, cx: &mut Context<Self>) {
        let fs = self.fs.clone();
        let sender = self.sender.clone();
        let watched = folder.clone();
        self.setup.push(cx.spawn(async move |this, cx| {
            let guard = cx
                .background_spawn(async move {
                    fs.watch(&watched, Box::new(move |changes| {
                        sender.unbounded_send(changes).ok();
                    }))
                    .ok()
                })
                .await;
            let Some(guard) = guard else { return };
            this.update(cx, |this, cx| {
                // Removed from the workspace while its watch was being set up.
                if !this.folders.contains(&folder) {
                    return;
                }
                let own = folder == this.root;
                this.guards.insert(folder, guard);
                if own && !this.ready {
                    this.ready = true;
                    cx.emit(WatcherEvent::Ready);
                }
            })
            .ok();
        }));
    }
}

#[cfg(all(test, not(target_family = "wasm")))]
mod tests {
    use std::{cell::RefCell, rc::Rc, time::Duration};

    use gpui::TestAppContext;

    use super::*;

    #[gpui::test]
    fn reports_ready_then_changes_and_knows_what_it_covers(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        std::fs::write(root.join(".gitignore"), "*.log\n").unwrap();
        let watcher = cx.new(|cx| ProjectWatcher::new(root.clone(), crate::fs::local(), true, cx));
        let seen: Rc<RefCell<Vec<PathBuf>>> = Rc::default();
        let record = seen.clone();
        cx.update(|cx| {
            cx.subscribe(&watcher, move |_, event: &WatcherEvent, _| {
                if let WatcherEvent::Changed(changes) = event {
                    record.borrow_mut().extend(changes.paths.iter().cloned());
                }
            })
            .detach()
        });
        let wait = |cx: &mut TestAppContext, done: &dyn Fn(&mut TestAppContext) -> bool| {
            for _ in 0..500 {
                cx.run_until_parked();
                if done(cx) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            panic!("timed out");
        };
        wait(cx, &|cx| watcher.read_with(cx, |watcher, _| watcher.is_ready()));
        watcher.read_with(cx, |watcher, _| {
            assert!(watcher.reports_changes(&root.join("main.rs")));
            assert!(!watcher.reports_changes(&root.join("server.log")), "ignored files keep polling");
        });

        // FSEvents can start a moment after the watch is registered.
        std::thread::sleep(Duration::from_millis(200));
        std::fs::write(root.join("main.rs"), "fn main() {}\n").unwrap();
        wait(cx, &|_| seen.borrow().iter().any(|path| path.ends_with("main.rs")));
    }

    #[gpui::test]
    fn reports_git_commands_as_git_changes(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let git = |args: &[&str]| assert!(std::process::Command::new("git").args(args).current_dir(&root).status().unwrap().success());
        git(&["init", "-q"]);
        std::fs::write(root.join("a.txt"), "a\n").unwrap();
        let watcher = cx.new(|cx| ProjectWatcher::new(root.clone(), crate::fs::local(), true, cx));
        let git_changed = Rc::new(RefCell::new(false));
        let record = git_changed.clone();
        cx.update(|cx| {
            cx.subscribe(&watcher, move |_, event: &WatcherEvent, _| {
                if let WatcherEvent::Changed(changes) = event {
                    *record.borrow_mut() |= changes.git_changed;
                }
            })
            .detach()
        });
        for _ in 0..500 {
            cx.run_until_parked();
            if watcher.read_with(cx, |watcher, _| watcher.is_ready()) {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        std::thread::sleep(Duration::from_millis(200));
        git(&["add", "a.txt"]);
        for _ in 0..500 {
            cx.run_until_parked();
            if *git_changed.borrow() {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("git add was not reported as a git change");
    }
}
