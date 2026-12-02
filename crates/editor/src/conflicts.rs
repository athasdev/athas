//! Merge conflict blocks (`<<<<<<<` … `=======` … `>>>>>>>`, with diff3's `|||||||` base): a lens
//! row above each block to keep one side or both, and the two sides tinted apart.

use std::ops::Range;

use gpui::Context;

use crate::{
    Editor,
    buffer::Buffer,
    code_lens::{CodeLens, LensAction},
    history::EditKind,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Resolution {
    Current,
    Incoming,
    Both,
}

impl Resolution {
    const ALL: [Resolution; 3] = [Resolution::Current, Resolution::Incoming, Resolution::Both];

    fn title(self) -> &'static str {
        match self {
            Resolution::Current => "Accept Current Change",
            Resolution::Incoming => "Accept Incoming Change",
            Resolution::Both => "Accept Both Changes",
        }
    }
}

/// One block, by line: its `<<<<<<<`, `|||||||` (diff3 only), `=======` and `>>>>>>>` markers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Conflict {
    pub start: usize,
    pub base: Option<usize>,
    pub separator: usize,
    pub end: usize,
}

impl Conflict {
    pub fn current(&self) -> Range<usize> {
        self.start + 1..self.base.unwrap_or(self.separator)
    }

    pub fn incoming(&self) -> Range<usize> {
        self.separator + 1..self.end
    }

    pub fn base_lines(&self) -> Option<Range<usize>> {
        self.base.map(|base| base + 1..self.separator)
    }

    pub fn markers(&self) -> impl Iterator<Item = usize> {
        [Some(self.start), self.base, Some(self.separator), Some(self.end)].into_iter().flatten()
    }
}

#[derive(Default)]
pub(crate) struct ConflictState {
    pub blocks: Vec<Conflict>,
    pub lenses: Vec<CodeLens>,
}

fn is_marker(line: &str, marker: &str) -> bool {
    line.strip_prefix(marker).is_some_and(|rest| rest.is_empty() || rest.starts_with(char::is_whitespace))
}

/// The complete blocks among `lines` (index and text without its line break). Lines that can't be
/// markers may be left out. An unclosed block is dropped, and a `<<<<<<<` inside one starts over.
pub(crate) fn parse(lines: impl IntoIterator<Item = (usize, String)>) -> Vec<Conflict> {
    let mut blocks = Vec::new();
    let mut open: Option<(usize, Option<usize>, Option<usize>)> = None;
    for (line, text) in lines {
        let text = text.trim_end_matches(['\n', '\r']);
        if is_marker(text, "<<<<<<<") {
            open = Some((line, None, None));
            continue;
        }
        let Some((start, base, separator)) = open.as_mut() else { continue };
        match *separator {
            None if base.is_none() && is_marker(text, "|||||||") => *base = Some(line),
            None if text.trim_end() == "=======" => *separator = Some(line),
            Some(separator) if is_marker(text, ">>>>>>>") => {
                blocks.push(Conflict { start: *start, base: *base, separator, end: line });
                open = None;
            }
            _ => {}
        }
    }
    blocks
}

/// The whole block, markers included, and the text that replaces it.
fn resolution_edit(buffer: &Buffer, block: &Conflict, resolution: Resolution) -> (Range<usize>, String) {
    let text_of = |lines: Range<usize>| buffer.slice(buffer.line_start(lines.start)..buffer.line_start(lines.end));
    let text = match resolution {
        Resolution::Current => text_of(block.current()),
        Resolution::Incoming => text_of(block.incoming()),
        Resolution::Both => text_of(block.current()) + &text_of(block.incoming()),
    };
    let end = if block.end + 1 < buffer.line_count() { buffer.line_start(block.end + 1) } else { buffer.len() };
    (buffer.line_start(block.start)..end, text)
}

impl Editor {
    pub(crate) fn refresh_conflicts(&mut self) {
        let buffer = &self.document.buffer;
        let candidates = buffer
            .rope()
            .lines()
            .enumerate()
            .filter(|(_, line)| matches!(line.chars().next(), Some('<' | '|' | '=' | '>')))
            .map(|(index, line)| (index, line.to_string()));
        let blocks = parse(candidates);
        if blocks == self.conflicts.blocks {
            return;
        }
        self.conflicts.lenses = blocks
            .iter()
            .enumerate()
            .flat_map(|(index, block)| {
                let offset = buffer.line_start(block.start);
                Resolution::ALL.map(|resolution| CodeLens { offset, title: resolution.title().into(), action: LensAction::Conflict { index, resolution } })
            })
            .collect();
        self.conflicts.blocks = blocks;
    }

    /// Replaces the block with the side (or both sides) the lens keeps, as one undo step.
    pub(crate) fn resolve_conflict(&mut self, index: usize, resolution: Resolution, cx: &mut Context<Self>) {
        let Some(block) = self.conflicts.blocks.get(index) else { return };
        let (range, text) = resolution_edit(&self.document.buffer, block, resolution);
        self.update_document(cx, |document| {
            document.select_range(range.clone());
            document.insert_plain(&text, EditKind::Other);
            document.set_cursor(range.start);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(text: &str) -> Vec<(usize, String)> {
        text.lines().map(str::to_string).enumerate().collect()
    }

    #[test]
    fn finds_two_way_and_diff3_blocks() {
        let text = "a\n<<<<<<< HEAD\nours\n=======\ntheirs\n>>>>>>> feature\nb\n<<<<<<< HEAD\nours\n||||||| base\nold\n=======\n>>>>>>> other\n";
        assert_eq!(
            parse(lines(text)),
            vec![
                Conflict { start: 1, base: None, separator: 3, end: 5 },
                Conflict { start: 7, base: Some(9), separator: 11, end: 12 },
            ]
        );
        let diff3 = &parse(lines(text))[1];
        assert_eq!((diff3.current(), diff3.base_lines(), diff3.incoming()), (8..9, Some(10..11), 12..12));
    }

    #[test]
    fn each_lens_keeps_its_side_without_the_markers() {
        let text = "a\n<<<<<<< HEAD\nport = 8080\n||||||| base\nport = 3000\n=======\nport = 4000\n>>>>>>> feature\nb\n";
        let buffer = Buffer::new(text);
        let block = &parse(lines(text))[0];
        let resolved = |resolution| {
            let (range, replacement) = resolution_edit(&buffer, block, resolution);
            format!("{}{replacement}{}", &text[..range.start], &text[range.end..])
        };
        assert_eq!(resolved(Resolution::Current), "a\nport = 8080\nb\n");
        assert_eq!(resolved(Resolution::Incoming), "a\nport = 4000\nb\n");
        assert_eq!(resolved(Resolution::Both), "a\nport = 8080\nport = 4000\nb\n");

        let unterminated = "<<<<<<< HEAD\nours\n=======\ntheirs\n>>>>>>> feature";
        let block = &parse(lines(unterminated))[0];
        let (range, replacement) = resolution_edit(&Buffer::new(unterminated), block, Resolution::Incoming);
        assert_eq!((range, replacement.as_str()), (0..unterminated.len(), "theirs\n"));
    }

    #[test]
    fn ignores_lookalikes_and_unclosed_blocks() {
        assert!(parse(lines("<<<<<<<<< too long\n=======\n>>>>>>> x\n")).is_empty());
        assert!(parse(lines("<<<<<<< HEAD\nours\n=======\ntheirs\n")).is_empty());
        assert!(parse(lines("<<<<<<< HEAD\n>>>>>>> no separator\n")).is_empty());
        assert_eq!(
            parse(lines("<<<<<<< stray\n<<<<<<< HEAD\n=======\n>>>>>>> x\n")),
            vec![Conflict { start: 1, base: None, separator: 2, end: 3 }]
        );
    }
}
