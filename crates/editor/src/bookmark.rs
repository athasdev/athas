//! Bookmarks in the editor: toggling one on the caret's line (a function or class when its name
//! is on that line), keeping them on their code through edits, and finding a bookmarked symbol
//! again when the file's symbols change. The store is [`bookmarks::BookmarkStore`].

use bookmarks::{BookmarkTarget, SymbolStep};
use gpui::{Context, Window};
use lsp_client::{Symbol, lsp::SymbolKind, symbol_at_line, symbol_kind_label};

use crate::Editor;

/// How long the symbols wait after a change before bookmarks look for theirs again.
const RESOLVE_DELAY: std::time::Duration = std::time::Duration::from_millis(400);

/// Bookmark work waiting on the file's symbols (which come from [`Editor::document_symbols`],
/// shared with the breadcrumbs and the outline).
#[derive(Default)]
pub(crate) struct BookmarkSymbols {
    /// A toggle waiting on the symbols.
    toggle_task: Option<gpui::Task<()>>,
    resolve_task: Option<gpui::Task<()>>,
}

/// The kinds a bookmark follows by name: what a person thinks of as a place in the code. A
/// variable or a field on the line gets a line bookmark.
fn followed(kind: SymbolKind) -> bool {
    matches!(
        kind,
        SymbolKind::FUNCTION
            | SymbolKind::METHOD
            | SymbolKind::CONSTRUCTOR
            | SymbolKind::CLASS
            | SymbolKind::STRUCT
            | SymbolKind::INTERFACE
            | SymbolKind::ENUM
            | SymbolKind::MODULE
            | SymbolKind::NAMESPACE
            | SymbolKind::OBJECT
    )
}

fn step(symbol: &Symbol) -> SymbolStep {
    SymbolStep { name: symbol.name.clone(), kind: symbol_kind_label(symbol.kind).to_string() }
}

/// The symbols from the outermost down to the innermost one holding `row`.
fn chain(symbols: &[Symbol], row: u32) -> Vec<&Symbol> {
    let mut chain = Vec::new();
    let mut level = symbols;
    for index in symbol_at_line(symbols, row).unwrap_or_default() {
        chain.push(&level[index]);
        level = &level[index].children;
    }
    chain
}

/// The path to the innermost followed symbol whose name is on `row`, for a toggle there.
pub(crate) fn symbol_named_on(symbols: &[Symbol], row: u32) -> Option<Vec<SymbolStep>> {
    let chain = chain(symbols, row);
    let last = chain.iter().rposition(|symbol| followed(symbol.kind) && symbol.selection.line == row)?;
    Some(chain[..=last].iter().map(|symbol| step(symbol)).collect())
}

/// The innermost followed symbol holding `row`: the line its name is on, and its path.
pub(crate) fn enclosing_symbol(symbols: &[Symbol], row: u32) -> Option<(u32, Vec<SymbolStep>)> {
    let chain = chain(symbols, row);
    let last = chain.iter().rposition(|symbol| followed(symbol.kind))?;
    Some((chain[last].selection.line, chain[..=last].iter().map(|symbol| step(symbol)).collect()))
}

/// The line the symbol at `path` names itself on now, the one nearest `near` when several match
/// (overloads, or two `impl` blocks with a `new`).
pub(crate) fn find_symbol(symbols: &[Symbol], path: &[SymbolStep], near: u32) -> Option<u32> {
    let (first, rest) = path.split_first()?;
    symbols
        .iter()
        .filter(|symbol| symbol.name == first.name && symbol_kind_label(symbol.kind) == first.kind)
        .filter_map(|symbol| if rest.is_empty() { Some(symbol.selection.line) } else { find_symbol(&symbol.children, rest, near) })
        .min_by_key(|row| row.abs_diff(near))
}

impl Editor {
    fn bookmarkable(&self) -> bool {
        self.path.is_absolute()
    }

    fn caret_row(&self) -> u32 {
        self.document.buffer.line_of(self.document.newest_selection().head) as u32
    }

    /// Runs `then` with the file's symbols (none when there is no server).
    fn with_bookmark_symbols(&mut self, cx: &mut Context<Self>, then: impl FnOnce(&mut Self, &[Symbol], &mut Context<Self>) + 'static) {
        let Some(symbols) = self.document_symbols(cx) else {
            then(self, &[], cx);
            return;
        };
        self.bookmark_symbols.toggle_task = Some(cx.spawn(async move |this, cx| {
            let symbols = symbols.await.flatten().unwrap_or_default();
            this.update(cx, |editor, cx| then(editor, &symbols, cx)).ok();
        }));
    }

    /// Adds a bookmark on the caret's line, or removes the one there. On the line a function's or
    /// class's name is on, the bookmark follows that symbol.
    pub(crate) fn toggle_bookmark(&mut self, _: &crate::ToggleBookmark, _: &mut Window, cx: &mut Context<Self>) {
        if !self.bookmarkable() {
            return;
        }
        let row = self.caret_row();
        let path = self.path.clone();
        if self.bookmarks.read(cx).bookmark_at(&path, row).is_some() {
            self.bookmarks.update(cx, |store, cx| store.toggle_line(&path, row, cx));
            return;
        }
        self.with_bookmark_symbols(cx, move |editor, symbols, cx| {
            let symbol = symbol_named_on(symbols, row);
            editor.bookmarks.update(cx, |store, cx| {
                if store.bookmark_at(&path, row).is_some() {
                    return;
                }
                match symbol {
                    Some(symbol) => store.toggle_symbol(&path, row, symbol, cx),
                    None => store.toggle_line(&path, row, cx),
                };
            });
        });
    }

    /// Bookmarks the function or class the caret is in, wherever in it the caret is; again removes
    /// it.
    pub(crate) fn bookmark_enclosing_symbol(&mut self, _: &crate::BookmarkEnclosingSymbol, _: &mut Window, cx: &mut Context<Self>) {
        if !self.bookmarkable() {
            return;
        }
        let row = self.caret_row();
        let path = self.path.clone();
        self.with_bookmark_symbols(cx, move |editor, symbols, cx| {
            let Some((row, symbol)) = enclosing_symbol(symbols, row) else {
                editor.notice = Some(if symbols.is_empty() { "Bookmarking a function needs the file's language server.".into() } else { "The caret is not in a function or class.".into() });
                cx.notify();
                return;
            };
            editor.bookmarks.update(cx, |store, cx| {
                store.toggle_symbol(&path, row, symbol, cx);
            });
        });
    }

    pub(crate) fn clear_bookmarks(&mut self, _: &crate::ClearBookmarks, _: &mut Window, cx: &mut Context<Self>) {
        let path = self.path.clone();
        self.bookmarks.update(cx, |store, cx| store.clear_lines(&path, cx));
    }

    /// Keeps bookmarks on their code after lines were added or removed.
    pub(crate) fn shift_bookmarks(&mut self, shifts: &[(usize, isize)], cx: &mut Context<Self>) {
        if shifts.is_empty() || self.bookmarks.read(cx).bookmarks_for(&self.path).iter().all(|bookmark| bookmark.row().is_none()) {
            return;
        }
        let path = self.path.clone();
        let shifts = shifts.to_vec();
        self.bookmarks.update(cx, |store, cx| {
            for (from, delta) in shifts {
                store.shift_rows(&path, from as u32, delta as i64, cx);
            }
        });
    }

    /// After the file's symbols changed: once the typing settles, each symbol bookmark looks for its
    /// symbol again, moving to where it is now or going stale when it is gone.
    pub(crate) fn resolve_bookmarks(&mut self, cx: &mut Context<Self>) {
        let has_symbols = self.bookmarks.read(cx).bookmarks_for(&self.path).iter().any(|bookmark| matches!(bookmark.target, BookmarkTarget::Symbol { .. }));
        if !has_symbols {
            return;
        }
        self.bookmark_symbols.resolve_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(RESOLVE_DELAY).await;
            let Ok(Some((symbols, version))) = this.update(cx, |editor, cx| Some((editor.document_symbols(cx)?, editor.document.buffer.version()))) else { return };
            // A server that fails or has no symbols leaves the bookmarks as they are.
            let Some(symbols) = symbols.await.flatten() else { return };
            this.update(cx, |editor, cx| {
                // Typed on since: the symbols are for older text, and newer ones are on the way.
                if editor.document.buffer.version() != version {
                    return;
                }
                let path = editor.path.clone();
                let found: Vec<_> = editor
                    .bookmarks
                    .read(cx)
                    .bookmarks_for(&path)
                    .iter()
                    .filter_map(|bookmark| match &bookmark.target {
                        BookmarkTarget::Symbol { row, path } => Some((bookmark.id, find_symbol(&symbols, path, *row))),
                        _ => None,
                    })
                    .collect();
                editor.bookmarks.update(cx, |store, cx| store.resolve(&path, found, cx));
            })
            .ok();
        }));
    }
}

#[cfg(test)]
mod tests {
    use lsp_client::lsp::Position;

    use super::*;

    fn symbol(name: &str, kind: SymbolKind, lines: (u32, u32), children: Vec<Symbol>) -> Symbol {
        Symbol { name: name.into(), detail: None, kind, lines, selection: Position::new(lines.0, 4), children }
    }

    fn names(path: &[SymbolStep]) -> Vec<&str> {
        path.iter().map(|step| step.name.as_str()).collect()
    }

    /// `struct Editor` (0–20) with `fn new` (2–5) and `fn render` (7–19) holding `let x` (9);
    /// a second `impl Editor` (30–40) with another `fn new` (32–35); `fn main` (50–55).
    fn file() -> Vec<Symbol> {
        vec![
            symbol(
                "Editor",
                SymbolKind::STRUCT,
                (0, 20),
                vec![
                    symbol("new", SymbolKind::METHOD, (2, 5), vec![]),
                    symbol("render", SymbolKind::METHOD, (7, 19), vec![symbol("x", SymbolKind::VARIABLE, (9, 9), vec![])]),
                ],
            ),
            symbol("Editor", SymbolKind::STRUCT, (30, 40), vec![symbol("new", SymbolKind::METHOD, (32, 35), vec![])]),
            symbol("main", SymbolKind::FUNCTION, (50, 55), vec![]),
        ]
    }

    #[test]
    fn a_toggle_on_a_name_follows_that_symbol() {
        let symbols = file();
        assert_eq!(names(&symbol_named_on(&symbols, 7).unwrap()), ["Editor", "render"]);
        assert_eq!(names(&symbol_named_on(&symbols, 50).unwrap()), ["main"]);
        // Inside a body, or on a variable, it is a line bookmark.
        assert_eq!(symbol_named_on(&symbols, 8), None);
        assert_eq!(symbol_named_on(&symbols, 9), None);
        assert_eq!(symbol_named_on(&symbols, 45), None);
    }

    #[test]
    fn the_enclosing_symbol_skips_variables() {
        let symbols = file();
        let (row, path) = enclosing_symbol(&symbols, 9).unwrap();
        assert_eq!((row, names(&path)), (7, vec!["Editor", "render"]));
        assert_eq!(enclosing_symbol(&symbols, 45), None);
    }

    #[test]
    fn a_symbol_is_found_by_name_nearest_where_it_was() {
        let symbols = file();
        let new = symbol_named_on(&symbols, 2).unwrap();
        assert_eq!(find_symbol(&symbols, &new, 3), Some(2));
        // The other `impl Editor`'s `new`, when the bookmark was near it.
        assert_eq!(find_symbol(&symbols, &new, 33), Some(32));
        let render = symbol_named_on(&symbols, 7).unwrap();
        assert_eq!(find_symbol(&symbols, &render, 100), Some(7));
        let gone = vec![SymbolStep { name: "draw".into(), kind: "method".into() }];
        assert_eq!(find_symbol(&symbols, &gone, 7), None);
    }
}
