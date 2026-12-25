//! "Show Bookmarks" (`bookmarks.show`): every bookmark in the open projects in the command
//! surface, by file, filtered as you type; picking one opens it.

use std::path::PathBuf;

use bookmarks::{Bookmark, BookmarkStore, BookmarkTarget};
use gpui::{AnyElement, Context, SharedString, WeakEntity, Window, div, prelude::*};
use palette::{Picker, PickerDelegate};
use theme::ActiveTheme;
use ui::{Icon, IconName, IconSize, scale::px, typography};

use crate::Workbench;

/// One row: a bookmark and what the list shows for it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct BookmarkRow {
    pub path: PathBuf,
    pub row: Option<u32>,
    /// The symbol's names (`Point › norm`), the line's text, or the file's name.
    pub title: String,
    /// Where it is, relative to the project: `src/main.rs:12`.
    pub place: String,
    pub icon: IconName,
    pub stale: bool,
}

/// The icon for a symbol, by the kind the outline words it as.
fn kind_icon(kind: &str) -> IconName {
    match kind {
        "function" | "method" | "constructor" => IconName::Function,
        "class" | "struct" | "interface" | "object" => IconName::BracketsCurly,
        "module" | "namespace" | "package" => IconName::Package,
        "enum" => IconName::List,
        _ => IconName::Cube,
    }
}

/// The rows for `store`, in its order; `line_text` reads a line of a file for line bookmarks.
pub(crate) fn rows(store: &BookmarkStore, roots: &[PathBuf], line_text: impl Fn(&std::path::Path, u32) -> Option<String>) -> Vec<BookmarkRow> {
    let mut rows = Vec::new();
    for (path, bookmarks) in store.files() {
        let root = roots.iter().filter(|root| path.starts_with(root)).max_by_key(|root| root.as_os_str().len());
        let relative = root.and_then(|root| path.strip_prefix(root).ok()).unwrap_or(path).to_string_lossy().replace('\\', "/");
        for bookmark in bookmarks {
            rows.push(row(path, &relative, bookmark, &line_text));
        }
    }
    rows
}

fn row(path: &std::path::Path, relative: &str, bookmark: &Bookmark, line_text: &impl Fn(&std::path::Path, u32) -> Option<String>) -> BookmarkRow {
    let place = match bookmark.row() {
        Some(row) => format!("{relative}:{}", row + 1),
        None => relative.to_string(),
    };
    let (title, icon) = match &bookmark.target {
        BookmarkTarget::Symbol { path: symbol, .. } => {
            let names: Vec<&str> = symbol.iter().map(|step| step.name.as_str()).collect();
            (names.join(" › "), symbol.last().map_or(IconName::Cube, |step| kind_icon(&step.kind)))
        }
        BookmarkTarget::Line { row } => (line_text(path, *row).map(|text| text.trim().to_string()).filter(|text| !text.is_empty()).unwrap_or_else(|| format!("Line {}", row + 1)), IconName::Bookmark),
        BookmarkTarget::File => (path.file_name().map_or_else(|| relative.to_string(), |name| name.to_string_lossy().into_owned()), IconName::File),
    };
    BookmarkRow { path: path.to_path_buf(), row: bookmark.row(), title, place, icon, stale: bookmark.stale }
}

/// The rows whose title or place holds every word of `query`, case ignored.
pub(crate) fn filter(rows: &[BookmarkRow], query: &str) -> Vec<BookmarkRow> {
    let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    rows.iter()
        .filter(|row| {
            let haystack = format!("{} {}", row.title, row.place).to_lowercase();
            words.iter().all(|word| haystack.contains(word))
        })
        .cloned()
        .collect()
}

pub struct BookmarkPickerDelegate {
    workbench: WeakEntity<Workbench>,
    all: Vec<BookmarkRow>,
    rows: Vec<BookmarkRow>,
    selected: usize,
}

impl BookmarkPickerDelegate {
    pub(crate) fn new(workbench: WeakEntity<Workbench>, all: Vec<BookmarkRow>) -> Self {
        Self { workbench, rows: all.clone(), all, selected: 0 }
    }
}

impl PickerDelegate for BookmarkPickerDelegate {
    fn placeholder(&self) -> SharedString {
        "Bookmarks".into()
    }

    fn match_count(&self) -> usize {
        self.rows.len()
    }

    fn selected_index(&self) -> usize {
        self.selected
    }

    fn set_selected_index(&mut self, index: usize, _: &mut Context<Picker<Self>>) {
        self.selected = index;
    }

    fn leading_icon(&self) -> IconName {
        IconName::Bookmark
    }

    fn update_matches(&mut self, query: &str, _: &mut Window, _: &mut Context<Picker<Self>>) {
        self.rows = filter(&self.all, query);
        self.selected = 0;
    }

    fn render_match(&self, index: usize, selected: bool, _: &mut Window, cx: &mut Context<Picker<Self>>) -> AnyElement {
        let colors = cx.theme().colors.clone();
        let row = &self.rows[index];
        let (text, muted) = if selected { (colors.primary_foreground, colors.primary_foreground.opacity(0.8)) } else { (colors.foreground, colors.subtle_foreground) };
        let text = if row.stale && !selected { colors.subtle_foreground } else { text };
        div()
            .flex()
            .items_center()
            .gap(px(6.))
            .h(ui::metrics::list_row())
            .px(px(10.))
            .rounded(ui::metrics::radius_md())
            .text_size(typography::text_sm())
            .text_color(text)
            .when(selected, |this| this.bg(colors.primary))
            .child(Icon::new(row.icon).size(IconSize::XSmall).color(muted))
            .child(div().flex_none().max_w(px(360.)).truncate().child(row.title.clone()))
            .child(div().flex_1().min_w_0().truncate().text_size(typography::text_caption()).text_color(muted).child(row.place.clone()))
            .when(row.stale, |this| this.child(div().flex_none().text_size(typography::text_caption()).text_color(muted).child(if row.row.is_some() { "not found" } else { "missing" })))
            .into_any_element()
    }

    fn confirm(&mut self, index: usize, _: &mut Window, cx: &mut Context<Picker<Self>>) -> bool {
        let Some(row) = self.rows.get(index).cloned() else { return false };
        self.workbench
            .update(cx, |workbench, cx| {
                // The workbench counts lines from 1, bookmarks from 0.
                workbench.open_file_at(row.path, row.row.map(|line| line + 1), None, cx);
            })
            .is_ok()
    }

    fn empty_message(&self) -> SharedString {
        if self.all.is_empty() { "No bookmarks yet. Toggle a bookmark in the editor or bookmark a file from the file tree.".into() } else { "No bookmarks match".into() }
    }
}

#[cfg(test)]
mod tests {
    use bookmarks::SymbolStep;
    use gpui::TestAppContext;

    use super::*;

    #[gpui::test]
    fn rows_name_symbols_lines_and_files(cx: &mut TestAppContext) {
        let store = cx.new(|_| BookmarkStore::new(None));
        let root = PathBuf::from("/p");
        store.update(cx, |store, cx| {
            store.toggle_symbol(&root.join("src/geo.ts"), 3, vec![SymbolStep { name: "Point".into(), kind: "class".into() }, SymbolStep { name: "norm".into(), kind: "method".into() }], cx);
            store.toggle_line(&root.join("src/geo.ts"), 9, cx);
            store.toggle_file(&root.join("README.md"), cx);
        });
        let rows = store.read_with(cx, |store, _| rows(store, &[root.clone()], |_, row| (row == 9).then(|| "  return x;".to_string())));
        let shown: Vec<(&str, &str)> = rows.iter().map(|row| (row.title.as_str(), row.place.as_str())).collect();
        assert_eq!(shown, [("README.md", "README.md"), ("Point › norm", "src/geo.ts:4"), ("return x;", "src/geo.ts:10")]);
        assert_eq!(rows[1].icon, IconName::Function);

        let found = filter(&rows, "geo NORM");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].title, "Point › norm");
    }
}
