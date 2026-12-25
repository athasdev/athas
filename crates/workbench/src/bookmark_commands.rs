//! Going from bookmark to bookmark across the project (`bookmarks.next`, `bookmarks.previous`),
//! the list of them all (`bookmarks.show`),
//! and keeping bookmarks on their files when the file tree renames, moves or deletes them.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

use bookmarks::BookmarkStore;
use gpui::{AppContext as _, Context, Div, Stateful, Window, actions, prelude::*};

use crate::{Workbench, bookmark_picker};

actions!(workbench, [NextBookmark, PreviousBookmark, ShowBookmarks]);

pub(crate) fn register(cx: &mut gpui::App) {
    keymap::register(cx, "bookmarks.next", NextBookmark);
    keymap::register(cx, "bookmarks.previous", PreviousBookmark);
    keymap::register(cx, "bookmarks.show", ShowBookmarks);
}

/// Attaches the handlers to the workbench's root.
pub(crate) fn handlers(root: Stateful<Div>, cx: &mut Context<Workbench>) -> Stateful<Div> {
    root.on_action(cx.listener(|this, _: &NextBookmark, _, cx| this.step_bookmark(true, cx)))
        .on_action(cx.listener(|this, _: &PreviousBookmark, _, cx| this.step_bookmark(false, cx)))
        .on_action(cx.listener(|this, _: &ShowBookmarks, window, cx| this.show_bookmarks(window, cx)))
}

impl Workbench {
    /// Opens the bookmark after (or before) the caret, in this file and then the next ones,
    /// round to the first again.
    fn step_bookmark(&mut self, forward: bool, cx: &mut Context<Self>) {
        let here = self.active_editor().map(|editor| {
            let editor = editor.read(cx);
            (editor.path().to_path_buf(), editor.cursor_position().0.saturating_sub(1) as u32)
        });
        let store = BookmarkStore::global(cx);
        let Some(location) = store.read(cx).step(here.as_ref().map(|(path, _)| path.as_path()), here.as_ref().map(|(_, row)| *row), forward) else {
            notifications::info(cx, "No bookmarks yet");
            return;
        };
        // The workbench counts lines from 1, bookmarks from 0; a file bookmark just opens the file.
        self.open_file_at(location.path, location.row.map(|row| row + 1), None, cx);
    }

    /// Opens the list of every bookmark over the workbench.
    fn show_bookmarks(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let roots: Vec<PathBuf> = self.state.projects.iter().map(|project| PathBuf::from(&project.path)).collect();
        // A line bookmark shows its line: from the open editor when there is one, else from disk.
        let editors: Vec<_> = self.centre_views.values().filter_map(|view| view.editor.clone()).collect();
        let mut texts: HashMap<PathBuf, Vec<String>> = HashMap::new();
        let store = BookmarkStore::global(cx);
        for (path, bookmarks) in store.read(cx).files() {
            if !bookmarks.iter().any(|bookmark| matches!(bookmark.target, bookmarks::BookmarkTarget::Line { .. })) {
                continue;
            }
            let open = editors.iter().find(|editor| editor.read(cx).path() == path).map(|editor| editor.read(cx).text());
            let text = open.or_else(|| std::fs::read_to_string(path).ok()).unwrap_or_default();
            texts.insert(path.to_path_buf(), text.lines().map(str::to_string).collect());
        }
        let rows = bookmark_picker::rows(store.read(cx), &roots, |path, row| texts.get(path)?.get(row as usize).cloned());
        let delegate = bookmark_picker::BookmarkPickerDelegate::new(cx.weak_entity(), rows);
        let picker = cx.new(|cx| palette::Picker::new(delegate, window, cx));
        self.open_modal(picker, window, cx);
    }

    /// The file tree renamed or moved `from` to `to`: its bookmarks, and those of the files under
    /// it, follow.
    pub(crate) fn relocate_bookmarks(&mut self, from: &Path, to: &Path, cx: &mut Context<Self>) {
        BookmarkStore::global(cx).update(cx, |store, cx| store.relocate(from, to, cx));
    }

    /// The file tree deleted these: their bookmarks stay, marked missing.
    pub(crate) fn mark_bookmarks_missing(&mut self, deleted: &[PathBuf], cx: &mut Context<Self>) {
        BookmarkStore::global(cx).update(cx, |store, cx| store.mark_missing(deleted, cx));
    }
}
