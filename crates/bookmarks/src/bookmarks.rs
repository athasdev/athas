//! The bookmarks of every open project: lines, symbols (functions, classes, …) and files, shared
//! by the editor's gutter, the file tree and the bookmarks list. It keeps them the way
//! `dap::BreakpointStore` keeps breakpoints.
//!
//! # Using it
//!
//! ```ignore
//! let store = bookmarks::BookmarkStore::global(cx);        // Entity<BookmarkStore>
//! cx.observe(&store, |editor, _, cx| cx.notify()).detach(); // redraw on any change
//! for bookmark in store.read(cx).bookmarks_for(&path) {
//!     // bookmark.row() is zero-based, `None` for a file bookmark; dim it when `stale`.
//! }
//! store.update(cx, |store, cx| store.toggle_line(&path, row, cx));
//! store.update(cx, |store, cx| store.shift_rows(&path, row, delta, cx)); // after an edit
//! store.update(cx, |store, cx| store.resolve(&path, found, cx));         // new symbols
//! ```
//!
//! A symbol bookmark remembers the names from the outermost symbol down to its own (`Editor`,
//! then `buffer_changed`), so it finds its symbol again after the code around it moves; a
//! symbol that is renamed or deleted leaves its bookmark `stale` rather than taking it away.
//!
//! Paths are absolute. Bookmarks persist per project in
//! `<data dir>/dev.athas.gpui/bookmarks.json`, keyed by project root with paths relative to it;
//! call [`BookmarkStore::load_project`] when a project opens.
//!
//! Nothing here touches the disk on the UI thread: a project's bookmarks load on a background
//! thread, and a change is saved there [`SAVE_DELAY`] after the last one (so a burst of edits
//! is one write), or when the app quits.

use std::{
    collections::{BTreeMap, HashMap},
    path::{Path, PathBuf},
    sync::Mutex,
    time::Duration,
};

use gpui::{App, AppContext as _, Context, Entity, EventEmitter, Global, Task};
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct BookmarkId(pub u64);

/// One symbol on the way down to a bookmarked one: its name and its kind as the outline words it
/// (`function`, `class`, …).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SymbolStep {
    pub name: String,
    pub kind: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BookmarkTarget {
    /// A line, zero-based.
    Line { row: u32 },
    /// A function, class or other symbol: the line its name was last seen on, and the symbols
    /// from the outermost one down to it.
    Symbol { row: u32, path: Vec<SymbolStep> },
    /// A whole file.
    File,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Bookmark {
    pub id: BookmarkId,
    pub target: BookmarkTarget,
    /// Its symbol is no longer in the file, or its file is gone. Not saved.
    pub stale: bool,
}

impl Bookmark {
    /// The line it is on; `None` for a file bookmark.
    pub fn row(&self) -> Option<u32> {
        match &self.target {
            BookmarkTarget::Line { row } | BookmarkTarget::Symbol { row, .. } => Some(*row),
            BookmarkTarget::File => None,
        }
    }

    /// The symbols down to a symbol bookmark's own; empty for the other kinds.
    pub fn symbol_path(&self) -> &[SymbolStep] {
        match &self.target {
            BookmarkTarget::Symbol { path, .. } => path,
            _ => &[],
        }
    }

    fn set_row(&mut self, new_row: u32) {
        if let BookmarkTarget::Line { row } | BookmarkTarget::Symbol { row, .. } = &mut self.target {
            *row = new_row;
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum BookmarkStoreEvent {
    /// Bookmarks in this file were added, removed or moved.
    Changed { path: PathBuf },
}

/// A place a bookmark sends you: a file, and a line in it unless it is a file bookmark.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BookmarkLocation {
    pub path: PathBuf,
    pub row: Option<u32>,
}

/// How long the store waits after a change before it saves.
pub const SAVE_DELAY: Duration = Duration::from_millis(500);

#[derive(Default)]
pub struct BookmarkStore {
    files: BTreeMap<PathBuf, Vec<Bookmark>>,
    /// Projects whose saved bookmarks are loaded; saving writes each file under its root.
    roots: Vec<PathBuf>,
    /// Projects whose saved bookmarks are still being read; saving leaves their entries alone.
    loading: Vec<PathBuf>,
    persist_path: Option<PathBuf>,
    next_id: u64,
    /// A change not yet handed to a save.
    dirty: bool,
    /// The save waiting out [`SAVE_DELAY`], then writing on a background thread.
    save_task: Option<Task<()>>,
}

impl EventEmitter<BookmarkStoreEvent> for BookmarkStore {}

struct GlobalBookmarkStore(Entity<BookmarkStore>);

impl Global for GlobalBookmarkStore {}

/// One bookmark as saved.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct SavedBookmark {
    /// Relative to the project root (absolute for files outside every project).
    path: String,
    #[serde(flatten)]
    target: SavedTarget,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
enum SavedTarget {
    Line { row: u32 },
    Symbol { row: u32, symbol: Vec<SymbolStep> },
    File,
}

/// Saved files outside every project are kept under this key.
const NO_PROJECT: &str = "";

impl BookmarkStore {
    /// A store saving to `persist_path` (none keeps it in memory, as tests do).
    pub fn new(persist_path: Option<PathBuf>) -> Self {
        Self { persist_path, next_id: 1, ..Default::default() }
    }

    /// The app's store, created on first use with the default save file.
    pub fn global(cx: &mut App) -> Entity<Self> {
        if let Some(store) = cx.try_global::<GlobalBookmarkStore>() {
            return store.0.clone();
        }
        let path = dirs::data_dir().map(|dir| dir.join(paths::APP_ID).join("bookmarks.json"));
        let store = cx.new(|_| Self::new(path));
        store.update(cx, |store, cx| store.load_project(Path::new(NO_PROJECT), cx));
        cx.set_global(GlobalBookmarkStore(store.clone()));
        // A change still waiting out its delay is written before the app goes.
        let weak = store.downgrade();
        cx.on_app_quit(move |cx| {
            if let Some(store) = weak.upgrade() {
                store.update(cx, |store, _| store.flush());
            }
            async {}
        })
        .detach();
        store
    }

    /// Makes `store` the app's store; for tests and snapshots.
    pub fn set_global(store: Entity<Self>, cx: &mut App) {
        cx.set_global(GlobalBookmarkStore(store));
    }

    /// Loads a project's saved bookmarks (once per project), reading them on a background thread.
    /// A bookmark whose file is gone loads `stale`.
    pub fn load_project(&mut self, root: &Path, cx: &mut Context<Self>) {
        if self.roots.iter().chain(&self.loading).any(|loaded| loaded == root) {
            return;
        }
        let Some(persist_path) = self.persist_path.clone() else {
            self.roots.push(root.to_path_buf());
            return;
        };
        self.loading.push(root.to_path_buf());
        let root = root.to_path_buf();
        cx.spawn(async move |this, cx| {
            let read_root = root.clone();
            let loaded = cx.background_spawn(async move { read_project(&persist_path, &read_root) }).await;
            this.update(cx, |this, cx| this.finish_loading(root, loaded, cx)).ok();
        })
        .detach();
    }

    fn finish_loading(&mut self, root: PathBuf, loaded: Vec<(PathBuf, BookmarkTarget, bool)>, cx: &mut Context<Self>) {
        self.loading.retain(|loading| *loading != root);
        // Bookmarks made while the file was being read are not saved yet.
        let made_meanwhile = self.dirty || self.files.keys().any(|path| path.starts_with(&root));
        self.roots.push(root);
        let mut changed = Vec::new();
        for (path, target, stale) in loaded {
            let file = self.files.entry(path.clone()).or_default();
            if file.iter().any(|existing| same_place(&existing.target, &target)) {
                continue;
            }
            file.push(Bookmark { id: BookmarkId(self.next_id), target, stale });
            self.next_id += 1;
            sort(file);
            if !changed.contains(&path) {
                changed.push(path);
            }
        }
        if changed.is_empty() && !made_meanwhile {
            return;
        }
        for path in changed {
            cx.emit(BookmarkStoreEvent::Changed { path });
        }
        if made_meanwhile {
            self.schedule_save(cx);
        }
        cx.notify();
    }

    /// A file's bookmarks: its file bookmark first, then by line.
    pub fn bookmarks_for(&self, path: &Path) -> &[Bookmark] {
        self.files.get(path).map(Vec::as_slice).unwrap_or_default()
    }

    /// The line or symbol bookmark on `row`.
    pub fn bookmark_at(&self, path: &Path, row: u32) -> Option<&Bookmark> {
        self.bookmarks_for(path).iter().find(|bookmark| bookmark.row() == Some(row))
    }

    pub fn is_file_bookmarked(&self, path: &Path) -> bool {
        self.bookmarks_for(path).iter().any(|bookmark| bookmark.target == BookmarkTarget::File)
    }

    /// Every file with bookmarks, and its bookmarks, by path.
    pub fn files(&self) -> impl Iterator<Item = (&Path, &[Bookmark])> {
        self.files.iter().filter(|(_, bookmarks)| !bookmarks.is_empty()).map(|(path, bookmarks)| (path.as_path(), bookmarks.as_slice()))
    }

    pub fn len(&self) -> usize {
        self.files.values().map(Vec::len).sum()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn find(&self, id: BookmarkId) -> Option<(&Path, &Bookmark)> {
        self.files().find_map(|(path, bookmarks)| bookmarks.iter().find(|bookmark| bookmark.id == id).map(|bookmark| (path, bookmark)))
    }

    /// Adds a line bookmark on `row`, or removes the line or symbol bookmark there. Returns
    /// whether one was added.
    pub fn toggle_line(&mut self, path: &Path, row: u32, cx: &mut Context<Self>) -> bool {
        self.toggle(path, BookmarkTarget::Line { row }, cx)
    }

    /// Adds a symbol bookmark on `row`, or removes the line or symbol bookmark there. Returns
    /// whether one was added.
    pub fn toggle_symbol(&mut self, path: &Path, row: u32, symbol: Vec<SymbolStep>, cx: &mut Context<Self>) -> bool {
        self.toggle(path, BookmarkTarget::Symbol { row, path: symbol }, cx)
    }

    /// Bookmarks the whole file, or removes its file bookmark. Returns whether one was added.
    pub fn toggle_file(&mut self, path: &Path, cx: &mut Context<Self>) -> bool {
        self.toggle(path, BookmarkTarget::File, cx)
    }

    fn toggle(&mut self, path: &Path, target: BookmarkTarget, cx: &mut Context<Self>) -> bool {
        let file = self.files.entry(path.to_path_buf()).or_default();
        let added = match file.iter().position(|existing| same_place(&existing.target, &target)) {
            Some(index) => {
                file.remove(index);
                false
            }
            None => {
                file.push(Bookmark { id: BookmarkId(self.next_id), target, stale: false });
                self.next_id += 1;
                sort(file);
                true
            }
        };
        self.changed(path, cx);
        added
    }

    pub fn remove(&mut self, id: BookmarkId, cx: &mut Context<Self>) {
        let Some(path) = self.find(id).map(|(path, _)| path.to_path_buf()) else { return };
        if let Some(file) = self.files.get_mut(&path) {
            file.retain(|bookmark| bookmark.id != id);
        }
        self.changed(&path, cx);
    }

    /// Removes a file's line and symbol bookmarks, keeping a bookmark on the file itself.
    pub fn clear_lines(&mut self, path: &Path, cx: &mut Context<Self>) {
        let Some(file) = self.files.get_mut(path) else { return };
        file.retain(|bookmark| bookmark.target == BookmarkTarget::File);
        self.changed(path, cx);
    }

    pub fn clear(&mut self, cx: &mut Context<Self>) {
        let paths: Vec<PathBuf> = self.files.keys().cloned().collect();
        self.files.clear();
        for path in paths {
            self.changed(&path, cx);
        }
    }

    /// Keeps bookmarks on their code after an edit: lines from `from_row` on move by `delta`.
    /// A line bookmark on a deleted line goes; a symbol bookmark there stays on the line the
    /// deletion closed up to, until the next symbols say where its symbol is.
    pub fn shift_rows(&mut self, path: &Path, from_row: u32, delta: i64, cx: &mut Context<Self>) {
        let Some(file) = self.files.get_mut(path) else { return };
        if delta == 0 || file.iter().all(|bookmark| bookmark.row().is_none_or(|row| row < from_row)) {
            return;
        }
        let deleted_end = if delta < 0 { from_row as i64 - delta } else { from_row as i64 };
        let deleted = |row: u32| delta < 0 && row >= from_row && (row as i64) < deleted_end;
        file.retain(|bookmark| !matches!(bookmark.target, BookmarkTarget::Line { row } if deleted(row)));
        for bookmark in file.iter_mut() {
            let Some(row) = bookmark.row().filter(|row| *row >= from_row) else { continue };
            let moved = if deleted(row) { from_row } else { (row as i64 + delta).max(0) as u32 };
            bookmark.set_row(moved);
        }
        dedup(file);
        self.changed(path, cx);
    }

    /// Records where a file's symbols are now: for each symbol bookmark, the line its symbol's
    /// name is on, or `None` when the symbol is gone, which leaves it `stale` where it was.
    pub fn resolve(&mut self, path: &Path, found: Vec<(BookmarkId, Option<u32>)>, cx: &mut Context<Self>) {
        let Some(file) = self.files.get_mut(path) else { return };
        let mut changed = false;
        for (id, row) in found {
            let Some(bookmark) = file.iter_mut().find(|bookmark| bookmark.id == id && matches!(bookmark.target, BookmarkTarget::Symbol { .. })) else { continue };
            let stale = row.is_none();
            if let Some(row) = row
                && bookmark.row() != Some(row)
            {
                bookmark.set_row(row);
                changed = true;
            }
            if bookmark.stale != stale {
                bookmark.stale = stale;
                changed = true;
            }
        }
        if changed {
            sort(file);
            dedup(file);
            self.changed(path, cx);
        }
    }

    /// Moves the bookmarks of `from`, and of every file under it when it is a folder, to `to`:
    /// after a rename or a move in the file tree.
    pub fn relocate(&mut self, from: &Path, to: &Path, cx: &mut Context<Self>) {
        let moved: Vec<PathBuf> = self.files.keys().filter(|path| path.starts_with(from)).cloned().collect();
        for old in moved {
            let Some(bookmarks) = self.files.remove(&old) else { continue };
            let new = match old.strip_prefix(from) {
                Ok(rest) if !rest.as_os_str().is_empty() => to.join(rest),
                _ => to.to_path_buf(),
            };
            let file = self.files.entry(new.clone()).or_default();
            file.extend(bookmarks.into_iter().map(|bookmark| Bookmark { stale: bookmark.stale && !new.exists(), ..bookmark }));
            sort(file);
            dedup(file);
            self.changed(&old, cx);
            self.changed(&new, cx);
        }
    }

    /// Marks the bookmarks of deleted files, and of the files under deleted folders, `stale`.
    pub fn mark_missing(&mut self, deleted: &[PathBuf], cx: &mut Context<Self>) {
        let paths: Vec<PathBuf> = self.files.keys().filter(|path| deleted.iter().any(|gone| path.starts_with(gone))).cloned().collect();
        if paths.is_empty() {
            return;
        }
        for path in paths {
            if let Some(file) = self.files.get_mut(&path) {
                file.iter_mut().for_each(|bookmark| bookmark.stale = true);
            }
            cx.emit(BookmarkStoreEvent::Changed { path });
        }
        cx.notify();
    }

    /// Every place a bookmark sends you, by path and then by line, a file bookmark before its
    /// file's lines. Stale bookmarks are left out: their symbol or file is not there to go to.
    pub fn locations(&self) -> Vec<BookmarkLocation> {
        let mut locations: Vec<BookmarkLocation> = self
            .files()
            .flat_map(|(path, bookmarks)| bookmarks.iter().filter(|bookmark| !bookmark.stale).map(move |bookmark| BookmarkLocation { path: path.to_path_buf(), row: bookmark.row() }))
            .collect();
        locations.dedup();
        locations
    }

    /// The bookmark after (or before) the caret's line in `path`, across every file, wrapping
    /// round at the ends. `row` is `None` when no file is open.
    pub fn step(&self, path: Option<&Path>, row: Option<u32>, forward: bool) -> Option<BookmarkLocation> {
        step(&self.locations(), path, row, forward)
    }

    fn changed(&mut self, path: &Path, cx: &mut Context<Self>) {
        if self.files.get(path).is_some_and(Vec::is_empty) {
            self.files.remove(path);
        }
        self.schedule_save(cx);
        cx.emit(BookmarkStoreEvent::Changed { path: path.to_path_buf() });
        cx.notify();
    }

    /// Saves [`SAVE_DELAY`] after the last change, on a background thread; a change before then
    /// starts the wait again.
    fn schedule_save(&mut self, cx: &mut Context<Self>) {
        if self.persist_path.is_none() {
            return;
        }
        self.dirty = true;
        self.save_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SAVE_DELAY).await;
            let Ok(Some(save)) = this.update(cx, |this, _| this.take_save()) else { return };
            cx.background_spawn(async move { save.write() }).await;
        }));
    }

    /// Writes a change still waiting to be saved, now and on this thread: for when the app quits.
    pub fn flush(&mut self) {
        self.save_task = None;
        if let Some(save) = self.take_save() {
            save.write();
        }
    }

    /// What there is to save, if anything changed since the last save: each loaded project's
    /// bookmarks with paths relative to its root. Cheap; the disk is left to [`Save::write`].
    fn take_save(&mut self) -> Option<Save> {
        if self.loading.iter().any(|root| root.as_os_str().is_empty()) || !std::mem::take(&mut self.dirty) {
            return None;
        }
        let persist_path = self.persist_path.clone()?;
        let mut entries: BTreeMap<String, Vec<SavedBookmark>> = BTreeMap::new();
        for (path, bookmarks) in &self.files {
            // A project still loading keeps what its save file has until it has loaded.
            if self.loading.iter().any(|root| path.starts_with(root)) {
                continue;
            }
            let root = self.roots.iter().filter(|root| path.starts_with(root)).max_by_key(|root| root.as_os_str().len());
            let (key, relative) = match root {
                Some(root) => (root.to_string_lossy().into_owned(), path.strip_prefix(root).unwrap_or(path)),
                None => (NO_PROJECT.to_string(), path.as_path()),
            };
            entries.entry(key).or_default().extend(bookmarks.iter().map(|bookmark| SavedBookmark {
                path: relative.to_string_lossy().into_owned(),
                target: match &bookmark.target {
                    BookmarkTarget::Line { row } => SavedTarget::Line { row: *row },
                    BookmarkTarget::Symbol { row, path } => SavedTarget::Symbol { row: *row, symbol: path.clone() },
                    BookmarkTarget::File => SavedTarget::File,
                },
            }));
        }
        let mut replaces: Vec<String> = self.roots.iter().map(|root| root.to_string_lossy().into_owned()).collect();
        if !self.roots.iter().any(|root| root.as_os_str().is_empty()) {
            replaces.push(NO_PROJECT.to_string());
        }
        let sequence = SAVE_SEQUENCE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Some(Save { persist_path, replaces, entries, sequence })
    }
}

/// Counts saves, so an older one that finishes late does not overwrite a newer one.
static SAVE_SEQUENCE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

/// The newest save written to each save file.
static WRITTEN: Mutex<Option<HashMap<PathBuf, u64>>> = Mutex::new(None);

/// One save of the store, ready to write off the UI thread.
struct Save {
    persist_path: PathBuf,
    /// The keys this save rewrites: the loaded projects' roots and [`NO_PROJECT`]. The other
    /// projects' entries in the file are kept.
    replaces: Vec<String>,
    entries: BTreeMap<String, Vec<SavedBookmark>>,
    sequence: u64,
}

impl Save {
    fn write(self) {
        let mut written = WRITTEN.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let written = written.get_or_insert_with(HashMap::new);
        if written.get(&self.persist_path).is_some_and(|newest| *newest > self.sequence) {
            return;
        }
        let Some(mut saved) = read_saved(&self.persist_path) else { return };
        for key in &self.replaces {
            saved.remove(key);
        }
        saved.extend(self.entries);
        saved.retain(|_, entries| !entries.is_empty());
        let json = serde_json::json!({ "version": 1, "projects": saved });
        let Ok(json) = serde_json::to_string_pretty(&json) else { return };
        if let Some(parent) = self.persist_path.parent() {
            std::fs::create_dir_all(parent).ok();
        }
        // Written beside it and moved over it, so a reader never sees half a file.
        let temporary = self.persist_path.with_extension("json.tmp");
        if std::fs::write(&temporary, json).is_ok() && std::fs::rename(&temporary, &self.persist_path).is_ok() {
            written.insert(self.persist_path, self.sequence);
        }
    }
}

fn read_saved(persist_path: &Path) -> Option<BTreeMap<String, Vec<SavedBookmark>>> {
    let json = match std::fs::read_to_string(persist_path) {
        Ok(json) => json,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Some(BTreeMap::new()),
        Err(_) => return None,
    };
    let mut value = serde_json::from_str::<Value>(&json).ok()?;
    if value.get("version")?.as_u64()? != 1 {
        return None;
    }
    serde_json::from_value(value.get_mut("projects")?.take()).ok()
}

/// A project's saved bookmarks, with absolute paths and whether each one's file is gone. Reads
/// the disk: run it on a background thread.
fn read_project(persist_path: &Path, root: &Path) -> Vec<(PathBuf, BookmarkTarget, bool)> {
    let Some(saved) = read_saved(persist_path) else { return Vec::new() };
    let Some(entries) = saved.get(root.to_string_lossy().as_ref()) else { return Vec::new() };
    entries
        .iter()
        .map(|entry| {
            let path = root.join(&entry.path);
            let target = match &entry.target {
                SavedTarget::Line { row } => BookmarkTarget::Line { row: *row },
                SavedTarget::Symbol { row, symbol } => BookmarkTarget::Symbol { row: *row, path: symbol.clone() },
                SavedTarget::File => BookmarkTarget::File,
            };
            let stale = !path.exists();
            (path, target, stale)
        })
        .collect()
}

/// Whether two bookmarks are on the same place: the same line (whatever their kind), or both on
/// the file.
fn same_place(a: &BookmarkTarget, b: &BookmarkTarget) -> bool {
    match (a, b) {
        (BookmarkTarget::File, BookmarkTarget::File) => true,
        (BookmarkTarget::File, _) | (_, BookmarkTarget::File) => false,
        _ => row_of(a) == row_of(b),
    }
}

fn row_of(target: &BookmarkTarget) -> Option<u32> {
    match target {
        BookmarkTarget::Line { row } | BookmarkTarget::Symbol { row, .. } => Some(*row),
        BookmarkTarget::File => None,
    }
}

/// A file bookmark first, then by line.
fn sort(file: &mut [Bookmark]) {
    file.sort_by_key(|bookmark| bookmark.row().map_or(0, |row| row as u64 + 1));
}

/// Two bookmarks an edit brought onto one line become one, the symbol bookmark kept.
fn dedup(file: &mut Vec<Bookmark>) {
    file.dedup_by(|later, earlier| {
        let same = later.row().is_some() && later.row() == earlier.row();
        if same && matches!(later.target, BookmarkTarget::Symbol { .. }) && !matches!(earlier.target, BookmarkTarget::Symbol { .. }) {
            std::mem::swap(later, earlier);
        }
        same
    });
}

/// The next (or previous) of `locations`, which are in order, from the caret at `row` in `path`,
/// wrapping round at the ends.
pub fn step(locations: &[BookmarkLocation], path: Option<&Path>, row: Option<u32>, forward: bool) -> Option<BookmarkLocation> {
    if locations.is_empty() {
        return None;
    }
    // Where the caret is in the order: a file bookmark counts as before the file's first line.
    let key = |location: &BookmarkLocation| (location.path.clone(), location.row.map_or(0, |row| row as u64 + 1));
    let here = path.map(|path| (path.to_path_buf(), row.map_or(0, |row| row as u64 + 1)));
    let found = match &here {
        Some(here) if forward => locations.iter().find(|location| key(location) > *here),
        Some(here) => locations.iter().rev().find(|location| key(location) < *here),
        None => None,
    };
    let wrapped = if forward { locations.first() } else { locations.last() };
    found.or(wrapped).cloned()
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;

    use super::*;

    fn rows(store: &BookmarkStore, path: &Path) -> Vec<Option<u32>> {
        store.bookmarks_for(path).iter().map(Bookmark::row).collect()
    }

    fn steps(names: &[(&str, &str)]) -> Vec<SymbolStep> {
        names.iter().map(|(name, kind)| SymbolStep { name: name.to_string(), kind: kind.to_string() }).collect()
    }

    #[gpui::test]
    fn toggles_lines_symbols_and_files(cx: &mut TestAppContext) {
        let store = cx.new(|_| BookmarkStore::new(None));
        let path = PathBuf::from("/p/src/main.rs");
        store.update(cx, |store, cx| {
            assert!(store.toggle_line(&path, 9, cx));
            assert!(store.toggle_symbol(&path, 2, steps(&[("main", "function")]), cx));
            assert!(store.toggle_file(&path, cx));
            assert_eq!(rows(store, &path), vec![None, Some(2), Some(9)]);
            assert!(store.is_file_bookmarked(&path));

            // A toggle on a bookmarked line removes what is there, whatever its kind.
            assert!(!store.toggle_line(&path, 2, cx));
            assert_eq!(rows(store, &path), vec![None, Some(9)]);

            store.clear_lines(&path, cx);
            assert_eq!(rows(store, &path), vec![None]);
            assert!(!store.toggle_file(&path, cx));
            assert!(store.is_empty());
        });
    }

    #[gpui::test]
    fn shifts_rows_after_edits(cx: &mut TestAppContext) {
        let store = cx.new(|_| BookmarkStore::new(None));
        let path = PathBuf::from("/p/a.py");
        store.update(cx, |store, cx| {
            for row in [1, 5, 10] {
                store.toggle_line(&path, row, cx);
            }
            store.toggle_symbol(&path, 6, steps(&[("run", "function")]), cx);
            store.toggle_file(&path, cx);
            store.shift_rows(&path, 3, 2, cx);
            assert_eq!(rows(store, &path), vec![None, Some(1), Some(7), Some(8), Some(12)]);
            // Lines 7 and 8 are deleted: the line bookmark goes, the symbol bookmark waits on 7.
            store.shift_rows(&path, 7, -2, cx);
            assert_eq!(rows(store, &path), vec![None, Some(1), Some(7), Some(10)]);
            assert!(matches!(store.bookmark_at(&path, 7).unwrap().target, BookmarkTarget::Symbol { .. }));
        });
    }

    #[gpui::test]
    fn symbols_move_and_go_stale(cx: &mut TestAppContext) {
        let store = cx.new(|_| BookmarkStore::new(None));
        let path = PathBuf::from("/p/a.ts");
        store.update(cx, |store, cx| {
            store.toggle_symbol(&path, 4, steps(&[("Point", "class"), ("norm", "method")]), cx);
            let id = store.bookmarks_for(&path)[0].id;
            store.resolve(&path, vec![(id, Some(20))], cx);
            assert_eq!(rows(store, &path), vec![Some(20)]);
            assert!(!store.bookmarks_for(&path)[0].stale);

            // Renamed away: it stays where it was, stale, until the symbol comes back.
            store.resolve(&path, vec![(id, None)], cx);
            assert_eq!(rows(store, &path), vec![Some(20)]);
            assert!(store.bookmarks_for(&path)[0].stale);
            store.resolve(&path, vec![(id, Some(3))], cx);
            assert!(!store.bookmarks_for(&path)[0].stale);
            assert_eq!(rows(store, &path), vec![Some(3)]);
        });
    }

    #[gpui::test]
    fn follows_renames_and_deletes(cx: &mut TestAppContext) {
        let store = cx.new(|_| BookmarkStore::new(None));
        store.update(cx, |store, cx| {
            store.toggle_file(Path::new("/p/src/a.rs"), cx);
            store.toggle_line(Path::new("/p/src/b.rs"), 3, cx);
            store.toggle_file(Path::new("/p/README.md"), cx);
            store.relocate(Path::new("/p/src"), Path::new("/p/lib"), cx);
            assert!(store.is_file_bookmarked(Path::new("/p/lib/a.rs")));
            assert_eq!(rows(store, Path::new("/p/lib/b.rs")), vec![Some(3)]);
            assert!(store.bookmarks_for(Path::new("/p/src/a.rs")).is_empty());

            store.mark_missing(&[PathBuf::from("/p/lib")], cx);
            assert!(store.bookmarks_for(Path::new("/p/lib/a.rs"))[0].stale);
            assert!(!store.bookmarks_for(Path::new("/p/README.md"))[0].stale);
        });
    }

    #[test]
    fn steps_through_files_and_wraps() {
        let at = |path: &str, row: Option<u32>| BookmarkLocation { path: PathBuf::from(path), row };
        let locations = vec![at("/p/a.rs", None), at("/p/a.rs", Some(4)), at("/p/b.rs", Some(1)), at("/p/b.rs", Some(9))];
        let a = Path::new("/p/a.rs");
        let b = Path::new("/p/b.rs");
        assert_eq!(step(&locations, Some(a), Some(0), true), Some(at("/p/a.rs", Some(4))));
        assert_eq!(step(&locations, Some(a), Some(4), true), Some(at("/p/b.rs", Some(1))));
        assert_eq!(step(&locations, Some(b), Some(9), true), Some(at("/p/a.rs", None)));
        assert_eq!(step(&locations, Some(b), Some(1), false), Some(at("/p/a.rs", Some(4))));
        assert_eq!(step(&locations, Some(a), Some(4), false), Some(at("/p/a.rs", None)));
        assert_eq!(step(&locations, Some(a), Some(0), false), Some(at("/p/a.rs", None)));
        assert_eq!(step(&locations, None, None, true), Some(at("/p/a.rs", None)));
        assert_eq!(step(&[], Some(a), Some(0), true), None);
    }

    #[gpui::test]
    fn restores_standalone_files(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("bookmarks.json");
        let path = dir.path().join("notes.md");
        let store = cx.new(|_| BookmarkStore::new(Some(file.clone())));
        store.update(cx, |store, cx| {
            store.toggle_file(&path, cx);
            store.flush();
        });
        let reloaded = cx.new(|_| BookmarkStore::new(Some(file.clone())));
        reloaded.update(cx, |store, cx| {
            store.load_project(Path::new(NO_PROJECT), cx);
            store.toggle_file(&dir.path().join("other.md"), cx);
            store.flush();
        });
        cx.run_until_parked();
        reloaded.update(cx, |store, _| {
            assert!(store.is_file_bookmarked(&path));
            store.flush();
        });
        assert_eq!(read_project(&file, Path::new(NO_PROJECT)).len(), 2);
    }

    #[gpui::test]
    fn preserves_unreadable_or_newer_data(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("bookmarks.json");
        for contents in ["{", r#"{"version":2,"projects":{}}"#] {
            std::fs::write(&file, contents).unwrap();
            let store = cx.new(|_| BookmarkStore::new(Some(file.clone())));
            store.update(cx, |store, cx| {
                store.toggle_file(&dir.path().join("notes.md"), cx);
                store.flush();
            });
            assert_eq!(std::fs::read_to_string(&file).unwrap(), contents);
        }
    }

    #[gpui::test]
    fn persists_per_project(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("bookmarks.json");
        let root = dir.path().join("app");
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(root.join("src/main.rs"), "fn main() {}\n").unwrap();

        let store = cx.new(|_| BookmarkStore::new(Some(file.clone())));
        store.update(cx, |store, cx| store.load_project(&root, cx));
        cx.run_until_parked();
        store.update(cx, |store, cx| {
            store.toggle_symbol(&root.join("src/main.rs"), 0, steps(&[("main", "function")]), cx);
            store.toggle_line(&root.join("src/main.rs"), 5, cx);
            store.toggle_file(&root.join("gone.rs"), cx);
        });
        cx.executor().advance_clock(SAVE_DELAY);
        cx.run_until_parked();
        let saved: Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
        let entries = &saved["projects"][root.to_string_lossy().as_ref()];
        assert_eq!(entries[0]["path"], "gone.rs");
        assert_eq!(entries[0]["kind"], "file");
        assert_eq!(entries[1]["kind"], "symbol");
        assert_eq!(entries[1]["symbol"][0]["name"], "main");
        assert_eq!(entries[2]["kind"], "line");

        let reloaded = cx.new(|_| BookmarkStore::new(Some(file.clone())));
        reloaded.update(cx, |store, cx| store.load_project(&root, cx));
        cx.run_until_parked();
        reloaded.update(cx, |store, _| {
            let main = store.bookmarks_for(&root.join("src/main.rs"));
            assert_eq!(main[0].symbol_path()[0].name, "main");
            assert_eq!(main[1].row(), Some(5));
            assert!(!main[0].stale);
            // A file that is not there any more loads stale.
            assert!(store.bookmarks_for(&root.join("gone.rs"))[0].stale);
        });
    }

    /// Edits that move bookmarks (each Enter above one) touch no disk: the save comes once,
    /// after the typing pauses.
    #[gpui::test]
    fn saves_once_after_the_edits_settle(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("bookmarks.json");
        let root = dir.path().join("app");
        let path = root.join("main.rs");
        let store = cx.new(|_| BookmarkStore::new(Some(file.clone())));
        store.update(cx, |store, cx| store.load_project(&root, cx));
        cx.run_until_parked();
        store.update(cx, |store, cx| {
            store.toggle_line(&path, 10, cx);
            for _ in 0..200 {
                store.shift_rows(&path, 0, 1, cx);
            }
        });
        cx.executor().advance_clock(SAVE_DELAY / 2);
        cx.run_until_parked();
        assert!(!file.exists(), "saved while the edits were still coming");
        cx.executor().advance_clock(SAVE_DELAY);
        cx.run_until_parked();
        let saved: Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
        assert_eq!(saved["projects"][root.to_string_lossy().as_ref()][0]["row"], 210);
    }

    #[gpui::test]
    fn quitting_writes_a_waiting_save(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("bookmarks.json");
        let store = cx.new(|_| BookmarkStore::new(Some(file.clone())));
        store.update(cx, |store, cx| {
            store.toggle_file(&dir.path().join("notes.md"), cx);
            store.flush();
        });
        assert!(file.exists());
        // Nothing left to save: the delayed save that was waiting writes nothing more.
        std::fs::remove_file(&file).unwrap();
        cx.executor().advance_clock(SAVE_DELAY);
        cx.run_until_parked();
        assert!(!file.exists());
    }

    /// A bookmark made while a project's saved ones are being read is kept, and so are the
    /// saved ones.
    #[gpui::test]
    fn a_bookmark_made_while_loading_joins_the_saved_ones(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("bookmarks.json");
        let root = dir.path().join("app");
        std::fs::create_dir_all(&root).unwrap();
        let key = root.to_string_lossy().into_owned();
        let saved = serde_json::json!({ "version": 1, "projects": { key.clone(): [{ "path": "a.rs", "kind": "line", "row": 3 }] } });
        std::fs::write(&file, saved.to_string()).unwrap();

        let store = cx.new(|_| BookmarkStore::new(Some(file.clone())));
        store.update(cx, |store, cx| {
            store.load_project(&root, cx);
            store.toggle_line(&root.join("b.rs"), 7, cx);
        });
        cx.run_until_parked();
        cx.executor().advance_clock(SAVE_DELAY);
        cx.run_until_parked();
        store.update(cx, |store, _| {
            assert_eq!(rows(store, &root.join("a.rs")), vec![Some(3)]);
            assert_eq!(rows(store, &root.join("b.rs")), vec![Some(7)]);
        });
        let saved: Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
        let paths: Vec<&str> = saved["projects"][key.as_str()].as_array().unwrap().iter().map(|entry| entry["path"].as_str().unwrap()).collect();
        assert_eq!(paths, vec!["a.rs", "b.rs"]);
    }
}
