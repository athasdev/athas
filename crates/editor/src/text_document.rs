//! The text of an open file: its buffer, undo history and syntax tree, held by a `TextDocument`
//! entity, one per path. An `Editor` is a view of it. It keeps its own selections, reads a copy
//! of the text (`DocView`) and edits through the entity, so every view of a file (a split, a
//! second window) shows and changes the same text.

use std::{
    collections::HashMap,
    ops::{Deref, Range},
    path::{Path, PathBuf},
    sync::Arc,
    time::SystemTime,
};

use gpui::{App, Entity, EntityId, EventEmitter, Global, WeakEntity};

use crate::{
    buffer::{AppliedEdit, Bias, map_through},
    document::Document,
    selection::Selection,
};

pub(crate) enum DocumentEvent {
    /// The view `origin` changed the text; the other views follow `changes`.
    Edited { origin: EntityId, changes: Arc<[AppliedEdit]> },
}

#[derive(Default)]
struct Documents(HashMap<PathBuf, WeakEntity<TextDocument>>);

impl Global for Documents {}

pub struct TextDocument {
    pub(crate) document: Document,
    /// The file as its language server has it open. It sends `didClose` when the last holder
    /// lets go, so views keep clones of it and the document keeps the one that counts.
    pub(crate) lsp: Option<Arc<lsp_client::Document>>,
    /// The file's modification time when it was last loaded or saved.
    pub(crate) disk_modified: Option<SystemTime>,
    /// The file changed on disk under unsaved edits; a notice offers to reload.
    pub(crate) changed_on_disk: bool,
    /// A save is being written.
    pub(crate) saving: bool,
    /// The file has been read; a view opened after that shares the text instead of reading it.
    pub(crate) loaded: bool,
    /// The project root the language server was picked for, which a view must share to reuse it.
    pub(crate) lsp_root: Option<PathBuf>,
    /// The views showing the document, oldest first.
    views: Vec<WeakEntity<crate::Editor>>,
}

impl EventEmitter<DocumentEvent> for TextDocument {}

impl TextDocument {
    pub(crate) fn new(document: Document) -> Self {
        Self { document, lsp: None, disk_modified: None, changed_on_disk: false, saving: false, loaded: false, lsp_root: None, views: Vec::new() }
    }

    pub(crate) fn add_view(&mut self, view: WeakEntity<crate::Editor>) {
        self.views.retain(|view| view.upgrade().is_some());
        self.views.push(view);
    }

    /// Whether `view` checks the file on disk for every view of it: the oldest one still open.
    /// The others hear of a reload as an edit, so the file is read once however many show it.
    pub(crate) fn checks_disk(&self, view: EntityId) -> bool {
        self.views.iter().find(|view| view.upgrade().is_some()).is_none_or(|first| first.entity_id() == view)
    }

    /// The open document of `path`, while a view holds it.
    pub(crate) fn find(path: &Path, cx: &App) -> Option<Entity<TextDocument>> {
        cx.try_global::<Documents>()?.0.get(path)?.upgrade()
    }

    /// [`TextDocument::find`], also when `path` reaches the file another way (`/tmp` and
    /// `/private/tmp`, a symlinked folder).
    pub(crate) fn find_file(path: &Path, cx: &App) -> Option<Entity<TextDocument>> {
        Self::find(path, cx).or_else(|| {
            let wanted = std::fs::canonicalize(path).ok()?;
            let documents = cx.try_global::<Documents>()?;
            documents.0.iter().find(|(open, _)| std::fs::canonicalize(open).is_ok_and(|open| open == wanted)).and_then(|(_, document)| document.upgrade())
        })
    }

    /// The documents under `root` with unsaved changes, by path. A document opened under another
    /// spelling of the folder (`/tmp` and `/private/tmp`) is found too.
    pub(crate) fn unsaved_under(root: &Path, cx: &App) -> Vec<workbench_api::UnsavedFile> {
        let Some(documents) = cx.try_global::<Documents>() else { return Vec::new() };
        let canonical_root = std::cell::OnceCell::new();
        let mut files: Vec<_> = documents
            .0
            .iter()
            .filter_map(|(path, document)| {
                let document = &document.upgrade()?.read(cx).document;
                if !document.is_dirty() {
                    return None;
                }
                let relative = path.strip_prefix(root).map(Path::to_path_buf).ok().or_else(|| {
                    let root = canonical_root.get_or_init(|| std::fs::canonicalize(root).ok()).as_ref()?;
                    std::fs::canonicalize(path).ok()?.strip_prefix(root).ok().map(Path::to_path_buf)
                })?;
                let relative = relative.to_string_lossy().replace('\\', "/");
                Some(workbench_api::UnsavedFile { path: path.clone(), relative, text: document.buffer.text_for_disk() })
            })
            .collect();
        files.sort_by(|a, b| a.relative.cmp(&b.relative));
        files
    }

    /// The oldest view still showing the document.
    pub(crate) fn first_view(&self) -> Option<Entity<crate::Editor>> {
        self.views.iter().find_map(WeakEntity::upgrade)
    }

    /// Makes `document` the one views of `path` share, in place of the key `old` it had (a Save
    /// As), if any.
    pub(crate) fn register(path: PathBuf, old: Option<&Path>, document: &Entity<TextDocument>, cx: &mut App) {
        let documents = cx.default_global::<Documents>();
        documents.0.retain(|_, entry| entry.upgrade().is_some());
        if let Some(old) = old
            && documents.0.get(old).is_some_and(|entry| entry.entity_id() == document.entity_id())
        {
            documents.0.remove(old);
        }
        documents.0.insert(path, document.downgrade());
    }
}

/// A view's read-only copy of its document's text, with the view's own selections. It has no
/// mutable access on purpose: a change made to the copy would be lost at the next mirror, so
/// every change goes through `Editor::edit_document`. The undo history is not copied: read it
/// from the `TextDocument`.
pub(crate) struct DocView(Document);

impl Deref for DocView {
    type Target = Document;

    fn deref(&self) -> &Document {
        &self.0
    }
}

impl DocView {
    pub(crate) fn of(document: &Document) -> Self {
        Self(document.view_copy())
    }

    /// Runs `change` on the shared `document` with this view's selections, then takes the
    /// selections back and mirrors the text.
    pub(crate) fn edit<R>(&mut self, document: &mut Document, change: impl FnOnce(&mut Document) -> R) -> R {
        self.0.swap_selections(document);
        let result = change(document);
        self.0.swap_selections(document);
        self.0.mirror_text(document);
        result
    }

    /// Mirrors a change made to the shared document outside an edit of this view (a save, a
    /// parse, another view's edit).
    pub(crate) fn mirror(&mut self, document: &Document) {
        self.0.mirror_text(document);
    }

    /// Mirrors another view's edit and carries this view's selections through it.
    pub(crate) fn follow(&mut self, document: &Document, changes: &[AppliedEdit]) {
        let selections = self
            .0
            .selections
            .iter()
            .map(|selection| {
                let mut selection = selection.clone();
                selection.anchor = map_through(selection.anchor, changes, Bias::Left);
                selection.head = map_through(selection.head, changes, Bias::Left);
                selection
            })
            .collect();
        self.0.mirror_text(document);
        self.0.set_selections(selections);
    }

    // The selections are the view's own, so these change the copy directly.

    pub(crate) fn new_selection_id(&mut self) -> usize {
        self.0.new_selection_id()
    }

    pub(crate) fn set_selections(&mut self, selections: Vec<Selection>) {
        self.0.set_selections(selections);
    }

    pub(crate) fn set_cursor(&mut self, offset: usize) {
        self.0.set_cursor(offset);
    }

    pub(crate) fn select_range(&mut self, range: Range<usize>) {
        self.0.select_range(range);
    }

    pub(crate) fn reset_occurrence_mode(&mut self) {
        self.0.reset_occurrence_mode();
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    #[test]
    fn a_view_follows_another_views_edit() {
        let mut shared = Document::new("hello world", crate::syntax::language_for_path(Path::new("a.txt")));
        shared.buffer.record_changes(true);
        let mut first = DocView::of(&shared);
        let mut second = DocView::of(&shared);
        second.set_cursor(6);

        first.edit(&mut shared, |document| {
            document.set_cursor(0);
            document.insert("say ");
        });
        let changes = shared.buffer.take_changes();
        second.follow(&shared, &changes);

        assert_eq!(second.buffer.text(), "say hello world");
        assert_eq!(second.newest_selection().head, 10, "the other view's caret moves with the text");
        assert_eq!(first.newest_selection().head, 4, "the editing view keeps its own caret");
        assert_eq!(first.buffer.text(), second.buffer.text());
    }
}
