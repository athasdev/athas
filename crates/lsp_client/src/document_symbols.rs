//! A file's symbols (`textDocument/documentSymbol`) as a tree, for the outline, the breadcrumbs
//! and bookmarks.

use lsp_types::{DocumentSymbol, DocumentSymbolResponse, Position, SymbolKind};

#[derive(Clone, Debug, PartialEq)]
pub struct Symbol {
    pub name: String,
    pub detail: Option<String>,
    pub kind: SymbolKind,
    /// The whole symbol, 0-based lines.
    pub lines: (u32, u32),
    /// Where its name is (0-based line and UTF-16 column).
    pub selection: Position,
    pub children: Vec<Symbol>,
}

/// Turns a server's answer into a tree. Flat answers nest by range containment.
pub fn symbols_from_response(response: DocumentSymbolResponse) -> Vec<Symbol> {
    match response {
        DocumentSymbolResponse::Nested(symbols) => symbols.into_iter().map(nested).collect(),
        DocumentSymbolResponse::Flat(mut symbols) => {
            symbols.sort_by_key(|symbol| (symbol.location.range.start.line, std::cmp::Reverse(symbol.location.range.end.line)));
            let mut roots: Vec<Symbol> = Vec::new();
            for symbol in symbols {
                let range = symbol.location.range;
                let node = Symbol {
                    name: symbol.name,
                    detail: symbol.container_name,
                    kind: symbol.kind,
                    lines: (range.start.line, range.end.line),
                    selection: range.start,
                    children: Vec::new(),
                };
                insert_contained(&mut roots, node);
            }
            roots
        }
    }
}

fn nested(symbol: DocumentSymbol) -> Symbol {
    let mut children: Vec<Symbol> = symbol.children.unwrap_or_default().into_iter().map(nested).collect();
    children.sort_by_key(|child| child.lines.0);
    Symbol {
        name: symbol.name,
        detail: symbol.detail,
        kind: symbol.kind,
        lines: (symbol.range.start.line, symbol.range.end.line),
        selection: symbol.selection_range.start,
        children,
    }
}

fn insert_contained(siblings: &mut Vec<Symbol>, node: Symbol) {
    if let Some(parent) = siblings.iter_mut().rev().find(|parent| parent.lines.0 <= node.lines.0 && node.lines.1 <= parent.lines.1 && parent.lines != node.lines) {
        insert_contained(&mut parent.children, node);
    } else {
        siblings.push(node);
    }
}

/// The innermost symbol whose lines hold `line` (0-based), as a row path.
pub fn symbol_at_line(symbols: &[Symbol], line: u32) -> Option<Vec<usize>> {
    let (index, symbol) = symbols.iter().enumerate().rfind(|(_, symbol)| symbol.lines.0 <= line && line <= symbol.lines.1)?;
    let mut path = vec![index];
    if let Some(inner) = symbol_at_line(&symbol.children, line) {
        path.extend(inner);
    }
    Some(path)
}

#[cfg(test)]
mod tests {
    use lsp_types::{Location, Range, SymbolInformation, Url};

    use super::*;

    #[allow(deprecated)]
    fn flat(name: &str, kind: SymbolKind, start: u32, end: u32) -> SymbolInformation {
        SymbolInformation {
            name: name.into(),
            kind,
            tags: None,
            deprecated: None,
            location: Location { uri: Url::parse("file:///a.ts").unwrap(), range: Range::new(Position::new(start, 0), Position::new(end, 1)) },
            container_name: None,
        }
    }

    #[test]
    fn flat_symbols_nest_by_range() {
        let symbols = symbols_from_response(DocumentSymbolResponse::Flat(vec![
            flat("helper", SymbolKind::FUNCTION, 12, 14),
            flat("Point", SymbolKind::CLASS, 0, 10),
            flat("norm", SymbolKind::METHOD, 3, 5),
        ]));
        assert_eq!(symbols.iter().map(|symbol| symbol.name.as_str()).collect::<Vec<_>>(), ["Point", "helper"]);
        assert_eq!(symbols[0].children[0].name, "norm");
        assert_eq!(symbol_at_line(&symbols, 4), Some(vec![0, 0]));
        assert_eq!(symbol_at_line(&symbols, 8), Some(vec![0]));
        assert_eq!(symbol_at_line(&symbols, 11), None);
    }
}
