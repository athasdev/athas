//! What makes the Markdown field behave like Athas's rich editor (`github-markdown-editor.tsx`,
//! `github-markdown-editor-controls.tsx`): the text styled as it is typed, the formatting toolbar
//! over a selection, and the `/` block commands.

use std::ops::Range;

use ui::scale::px;
use gpui::{FontStyle, FontWeight, HighlightStyle, StrikethroughStyle, UnderlineStyle};
use theme::ThemeColors;
use ui::{IconName, TextAreaSpan};

/// A styled piece of Markdown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Span {
    /// `#`, `>`, `-`, `**`, the brackets of a link: drawn quietly.
    Marker,
    Heading,
    Strong,
    Emphasis,
    Strikethrough,
    Code,
    Quote,
    LinkText,
    LinkUrl,
    ListMarker,
}

fn style(span: Span, colors: &ThemeColors) -> HighlightStyle {
    let mut style = HighlightStyle::default();
    match span {
        Span::Marker => style.color = Some(colors.subtle_foreground),
        Span::Heading => style.font_weight = Some(FontWeight::BOLD),
        Span::Strong => style.font_weight = Some(FontWeight::SEMIBOLD),
        Span::Emphasis => style.font_style = Some(FontStyle::Italic),
        Span::Strikethrough => style.strikethrough = Some(StrikethroughStyle { thickness: px(1.), color: None }),
        // The same fill the renderer draws a run of code on, so a block opened for writing keeps
        // the code in it looking like code.
        Span::Code => {
            style.color = Some(colors.foreground);
            style.background_color = Some(colors.field);
        }
        Span::Quote => {
            style.color = Some(colors.muted_foreground);
            style.font_style = Some(FontStyle::Italic);
        }
        Span::LinkText => {
            style.color = Some(colors.primary);
            style.underline = Some(UnderlineStyle { thickness: px(1.), color: Some(colors.primary.opacity(0.5)), wavy: false });
        }
        Span::LinkUrl => style.color = Some(colors.subtle_foreground),
        Span::ListMarker => style.color = Some(colors.primary),
    }
    style
}

/// How much larger a heading line is drawn than the body text.
pub fn line_scale(line: &str) -> f32 {
    let hashes = line.trim_start().bytes().take_while(|byte| *byte == b'#').count();
    if !line.trim_start()[hashes..].starts_with(' ') {
        return 1.;
    }
    match hashes {
        1 => 1.7,
        2 => 1.35,
        3 => 1.15,
        _ => 1.,
    }
}

/// The styles of `text` for the field, never overlapping. A marker away from `caret` is drawn
/// almost out of sight: the line reads as what it says, and the markers come back the moment
/// the caret is on them -- the live preview an editor of Markdown is written in.
pub fn highlights(text: &str, caret: Range<usize>, colors: &ThemeColors) -> Vec<TextAreaSpan> {
    let written = written_lines(text, caret);
    spans(text)
        .into_iter()
        .map(|(range, span)| {
            let mut style = style(span, colors);
            if span == Span::Marker && !(range.start >= written.start && range.end <= written.end) {
                style.color = Some(colors.subtle_foreground.opacity(0.18));
            }
            TextAreaSpan::new(range, style).code(span == Span::Code)
        })
        .collect()
}

/// The pieces of `text` the field draws nothing for: the markers and link targets away from
/// `caret`, so a line reads as what it says and comes back whole the moment the caret is on it.
/// A marker that is a line of its own (a `---` rule) is left alone -- folding it would leave a
/// blank line where a rule was written.
pub fn folds(text: &str, caret: Range<usize>) -> Vec<Range<usize>> {
    let written = written_lines(text, caret);
    let mut out: Vec<Range<usize>> = spans(text)
        .into_iter()
        .filter(|(range, span)| {
            matches!(span, Span::Marker | Span::LinkUrl)
                && !(range.start >= written.start && range.end <= written.end)
                && line_of(text, range.start) != *range
        })
        .map(|(range, _)| range)
        .collect();
    // A fence's own ``` lines are not code to read: they go, and the line break with them, so
    // the block reads as the code it holds.
    let mut at = 0;
    for line in text.split('\n') {
        let (start, end) = (at, at + line.len());
        at = end + 1;
        let trimmed = line.trim_start();
        if !trimmed.starts_with("```") && !trimmed.starts_with("~~~") {
            continue;
        }
        if start <= written.end && end >= written.start {
            continue;
        }
        out.push(match end < text.len() {
            true => start..end + 1,
            false => start.saturating_sub(1)..end,
        });
    }
    out.sort_by_key(|fold| fold.start);
    out
}

/// The line `at` falls on, without its newline.
fn line_of(text: &str, at: usize) -> Range<usize> {
    let at = at.min(text.len());
    let start = text[..at].rfind('\n').map_or(0, |end| end + 1);
    let end = text[at..].find('\n').map_or(text.len(), |end| at + end);
    start..end
}

/// The lines `caret` touches, from the start of the first to the end of the last.
fn written_lines(text: &str, caret: Range<usize>) -> Range<usize> {
    let start = caret.start.min(text.len());
    let end = caret.end.min(text.len());
    let from = text[..start].rfind('\n').map_or(0, |at| at + 1);
    let to = text[end..].find('\n').map_or(text.len(), |at| end + at);
    from..to
}

/// The Markdown spans of `text`, sorted and never overlapping.
pub fn spans(text: &str) -> Vec<(Range<usize>, Span)> {
    let mut out = Vec::new();
    let mut offset = 0;
    let mut in_fence = false;
    for line in text.split('\n') {
        let start = offset;
        offset += line.len() + 1;
        let trimmed = line.trim_start();
        let indent = line.len() - trimmed.len();
        if trimmed.starts_with("```") {
            in_fence = !in_fence;
            out.push((start..start + line.len(), Span::Code));
            continue;
        }
        if in_fence {
            if !line.is_empty() {
                out.push((start..start + line.len(), Span::Code));
            }
            continue;
        }
        let hashes = trimmed.bytes().take_while(|byte| *byte == b'#').count();
        if (1..=6).contains(&hashes) && trimmed[hashes..].starts_with(' ') {
            let marker_end = start + indent + hashes + 1;
            out.push((start + indent..marker_end, Span::Marker));
            if marker_end < start + line.len() {
                out.push((marker_end..start + line.len(), Span::Heading));
            }
            continue;
        }
        if matches!(trimmed, "---" | "***" | "___") {
            out.push((start..start + line.len(), Span::Marker));
            continue;
        }
        let mut body = start + indent;
        if let Some(rest) = trimmed.strip_prefix('>') {
            let marker = if rest.starts_with(' ') { 2 } else { 1 };
            out.push((body..body + marker, Span::Marker));
            body += marker;
            if body < start + line.len() {
                out.push((body..start + line.len(), Span::Quote));
            }
            continue;
        }
        let list_marker = ["- [ ] ", "- [x] ", "- [X] ", "- ", "* ", "+ "]
            .iter()
            .find(|marker| trimmed.starts_with(**marker))
            .map(|marker| marker.len())
            .or_else(|| {
                let digits = trimmed.bytes().take_while(u8::is_ascii_digit).count();
                (digits > 0 && trimmed[digits..].starts_with(". ")).then_some(digits + 2)
            });
        if let Some(length) = list_marker {
            out.push((body..body + length, Span::ListMarker));
            body += length;
        }
        inline_spans(&text[body..start + line.len()], body, &mut out);
    }
    out
}

/// Code, links, strong, emphasis and strikethrough inside one line.
fn inline_spans(line: &str, base: usize, out: &mut Vec<(Range<usize>, Span)>) {
    let bytes = line.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        let rest = &line[index..];
        let at = base + index;
        if rest.starts_with('`')
            && let Some(close) = rest[1..].find('`')
        {
            // The ticks are markers of their own, so a field that folds markers draws the code
            // without them -- as the page draws it.
            out.push((at..at + 1, Span::Marker));
            if close > 0 {
                out.push((at + 1..at + close + 1, Span::Code));
            }
            out.push((at + close + 1..at + close + 2, Span::Marker));
            index += close + 2;
            continue;
        }
        if rest.starts_with('[')
            && let Some(close) = rest.find("](")
            && let Some(end) = rest[close + 2..].find(')')
            && !rest[1..close].contains('\n')
        {
            let url_start = close + 2;
            out.push((at..at + 1, Span::Marker));
            if close > 1 {
                out.push((at + 1..at + close, Span::LinkText));
            }
            out.push((at + close..at + url_start, Span::Marker));
            if end > 0 {
                out.push((at + url_start..at + url_start + end, Span::LinkUrl));
            }
            out.push((at + url_start + end..at + url_start + end + 1, Span::Marker));
            index += url_start + end + 1;
            continue;
        }
        let mut matched = false;
        for (marker, span) in [("**", Span::Strong), ("__", Span::Strong), ("~~", Span::Strikethrough), ("*", Span::Emphasis), ("_", Span::Emphasis)] {
            if !rest.starts_with(marker) || rest[marker.len()..].starts_with(' ') {
                continue;
            }
            let inner = &rest[marker.len()..];
            if let Some(close) = inner.find(marker).filter(|close| *close > 0) {
                let length = marker.len();
                out.push((at..at + length, Span::Marker));
                out.push((at + length..at + length + close, span));
                out.push((at + length + close..at + 2 * length + close, Span::Marker));
                index += 2 * length + close;
                matched = true;
                break;
            }
        }
        if !matched {
            index += rest.chars().next().map_or(1, char::len_utf8);
        }
    }
}

/// Bold, italic, strikethrough or code over a selection: wraps it in `marker`, or unwraps it
/// when the markers are already there. Returns the new text and selection.
pub fn toggle_wrap(text: &str, selection: Range<usize>, marker: &str) -> (String, Range<usize>) {
    let (start, end) = (selection.start.min(text.len()), selection.end.min(text.len()));
    let length = marker.len();
    let inner = &text[start..end];
    if inner.len() >= 2 * length && inner.starts_with(marker) && inner.ends_with(marker) {
        let unwrapped = &inner[length..inner.len() - length];
        return (format!("{}{unwrapped}{}", &text[..start], &text[end..]), start..start + unwrapped.len());
    }
    if start >= length && text[..start].ends_with(marker) && text[end..].starts_with(marker) {
        return (format!("{}{inner}{}", &text[..start - length], &text[end + length..]), start - length..end - length);
    }
    (format!("{}{marker}{inner}{marker}{}", &text[..start], &text[end..]), start + length..end + length)
}

/// A link over the selection: `[selection](url)` with `url` selected to type over.
pub fn make_link(text: &str, selection: Range<usize>) -> (String, Range<usize>) {
    let (start, end) = (selection.start.min(text.len()), selection.end.min(text.len()));
    let label = &text[start..end];
    let url_start = start + label.len() + 3;
    (format!("{}[{label}](url){}", &text[..start], &text[end..]), url_start..url_start + 3)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlockCommand {
    Paragraph,
    Heading(u8),
    Quote,
    BulletList,
    NumberedList,
    TaskList,
    CodeBlock,
    Divider,
    Table,
}

pub struct CommandDefinition {
    pub command: BlockCommand,
    pub label: &'static str,
    pub group: &'static str,
    pub icon: IconName,
    keywords: &'static [&'static str],
}

/// The `/` commands (`GITHUB_MARKDOWN_COMMANDS`).
pub const COMMANDS: &[CommandDefinition] = &[
    CommandDefinition { command: BlockCommand::Paragraph, label: "text", group: "basic blocks", icon: IconName::Text, keywords: &["paragraph", "plain", "text"] },
    CommandDefinition { command: BlockCommand::Heading(1), label: "heading 1", group: "basic blocks", icon: IconName::Text, keywords: &["h1", "title", "heading"] },
    CommandDefinition { command: BlockCommand::Heading(2), label: "heading 2", group: "basic blocks", icon: IconName::Text, keywords: &["h2", "subtitle", "heading"] },
    CommandDefinition { command: BlockCommand::Heading(3), label: "heading 3", group: "basic blocks", icon: IconName::Text, keywords: &["h3", "subheading", "heading"] },
    CommandDefinition { command: BlockCommand::Quote, label: "quote", group: "basic blocks", icon: IconName::ChatBubbleText, keywords: &["blockquote", "citation", "quote"] },
    CommandDefinition { command: BlockCommand::BulletList, label: "bulleted list", group: "lists", icon: IconName::List, keywords: &["bullet", "unordered", "list"] },
    CommandDefinition { command: BlockCommand::NumberedList, label: "numbered list", group: "lists", icon: IconName::List, keywords: &["number", "numbered", "ordered", "list"] },
    CommandDefinition { command: BlockCommand::TaskList, label: "task list", group: "lists", icon: IconName::ListChecks, keywords: &["todo", "task", "check", "checkbox", "list"] },
    CommandDefinition { command: BlockCommand::CodeBlock, label: "code block", group: "insert", icon: IconName::CodeBlock, keywords: &["code", "fence", "snippet", "pre", "syntax"] },
    CommandDefinition { command: BlockCommand::Divider, label: "divider", group: "insert", icon: IconName::Minus, keywords: &["divider", "separator", "rule", "horizontal"] },
    CommandDefinition { command: BlockCommand::Table, label: "table", group: "insert", icon: IconName::Table, keywords: &["table", "grid", "columns", "rows"] },
];

/// The commands matching what follows the `/` (`filterGitHubMarkdownCommands`).
pub fn filter_commands(query: &str) -> Vec<&'static CommandDefinition> {
    let query = query.trim().trim_start_matches('/').to_lowercase();
    COMMANDS
        .iter()
        .filter(|command| query.is_empty() || std::iter::once(&command.label).chain(command.keywords).any(|candidate| candidate.contains(&query)))
        .collect()
}

/// A `/` typed at the start of a line or after a space, and what follows it up to the cursor:
/// the range to replace and the query.
pub fn slash_query(text: &str, cursor: usize) -> Option<(Range<usize>, String)> {
    let before = text.get(..cursor)?;
    let slash = before.rfind('/')?;
    let query = &before[slash + 1..];
    if query.len() > 40 || query.chars().any(char::is_whitespace) || query.contains('/') {
        return None;
    }
    let preceded = before[..slash].chars().next_back().is_none_or(char::is_whitespace);
    preceded.then(|| (slash..cursor, query.to_string()))
}

fn line_bounds(text: &str, at: usize) -> Range<usize> {
    let start = text[..at].rfind('\n').map_or(0, |index| index + 1);
    let end = text[at..].find('\n').map_or(text.len(), |index| at + index);
    start..end
}

/// The line's text without a heading, quote or list prefix.
fn strip_block_prefix(line: &str) -> &str {
    let trimmed = line.trim_start();
    let hashes = trimmed.bytes().take_while(|byte| *byte == b'#').count();
    if (1..=6).contains(&hashes) && trimmed[hashes..].starts_with(' ') {
        return &trimmed[hashes + 1..];
    }
    for prefix in ["> ", ">", "- [ ] ", "- [x] ", "- ", "* ", "+ "] {
        if let Some(rest) = trimmed.strip_prefix(prefix) {
            return rest;
        }
    }
    let digits = trimmed.bytes().take_while(u8::is_ascii_digit).count();
    if digits > 0 && trimmed[digits..].starts_with(". ") {
        return &trimmed[digits + 2..];
    }
    trimmed
}

/// Runs a `/` command: the `/query` goes, then the line becomes the block, or the block is
/// inserted on a line of its own. Returns the new text and where the cursor goes.
pub fn apply_command(text: &str, slash: Range<usize>, command: BlockCommand) -> (String, usize) {
    let text = format!("{}{}", &text[..slash.start], &text[slash.end.min(text.len())..]);
    let line = line_bounds(&text, slash.start);
    let content = strip_block_prefix(&text[line.clone()]).to_string();
    let (before, after) = (&text[..line.start], &text[line.end..]);
    let prefix = match command {
        BlockCommand::Paragraph => Some(String::new()),
        BlockCommand::Heading(level) => Some(format!("{} ", "#".repeat(level as usize))),
        BlockCommand::Quote => Some("> ".into()),
        BlockCommand::BulletList => Some("- ".into()),
        BlockCommand::NumberedList => Some("1. ".into()),
        BlockCommand::TaskList => Some("- [ ] ".into()),
        _ => None,
    };
    if let Some(prefix) = prefix {
        let cursor = line.start + prefix.len() + content.len();
        return (format!("{before}{prefix}{content}{after}"), cursor);
    }
    let lead = if content.trim().is_empty() { String::new() } else { format!("{content}\n") };
    let (block, cursor_in_block) = match command {
        BlockCommand::CodeBlock => ("```text\n\n```".to_string(), 8),
        BlockCommand::Divider => ("---\n".to_string(), 4),
        _ => {
            let table = "|  |  |  |\n| --- | --- | --- |\n|  |  |  |\n|  |  |  |".to_string();
            (table, 2)
        }
    };
    let cursor = line.start + lead.len() + cursor_in_block;
    (format!("{before}{lead}{block}{after}"), cursor)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(text: &str) -> Vec<(&str, Span)> {
        spans(text).into_iter().map(|(range, span)| (&text[range], span)).collect()
    }

    #[test]
    fn markers_take_no_room_off_the_line_being_written_on() {
        let text = "## Title\nA **word** and [a link](https://athas.dev)";
        // On the heading, the second line's markers and the link's target are folded away.
        let away = folds(text, 3..3);
        let drawn: Vec<&str> = away.iter().map(|range| &text[range.clone()]).collect();
        assert_eq!(drawn, vec!["**", "**", "[", "](", "https://athas.dev", ")"]);
        // With the caret on that line, nothing of it is folded -- only the heading's `## `.
        let away = folds(text, text.len()..text.len());
        let drawn: Vec<&str> = away.iter().map(|range| &text[range.clone()]).collect();
        assert_eq!(drawn, vec!["## "]);
    }

    #[test]
    fn a_fences_own_lines_go_with_the_line_break_after_them() {
        // What a block's field holds: the fence on its own. Each delimiter goes with a line
        // break, so no blank line is left where it was.
        let text = "```rust\nfn main() {}\n```";
        let at = text.find("fn main").unwrap();
        let away = folds(text, at..at);
        let drawn: Vec<&str> = away.iter().map(|range| &text[range.clone()]).collect();
        assert_eq!(drawn, vec!["```rust\n", "\n```"]);
        // The line the caret is on is where it is written: that one stays.
        let away = folds(text, 0..0);
        let drawn: Vec<&str> = away.iter().map(|range| &text[range.clone()]).collect();
        assert_eq!(drawn, vec!["\n```"]);
    }

    #[test]
    fn a_rule_is_a_marker_that_is_a_line_and_is_left_alone() {
        let text = "Before\n\n---\n\nAfter";
        assert!(folds(text, 0..0).is_empty());
    }

    #[test]
    fn markers_fade_off_the_line_being_written_on() {
        let colors = theme::ThemeRegistry::builtin(theme::ThemeOptions::default()).themes()[0].colors.clone();
        let text = "## Title\nA **word** here";
        let quiet = colors.subtle_foreground.opacity(0.18);
        // The caret is on the heading, so its `## ` is drawn as a marker and the `**` below is not.
        let on_heading = highlights(text, 3..3, &colors);
        assert_eq!(on_heading[0].style.color, Some(colors.subtle_foreground));
        assert!(on_heading.iter().any(|span| span.style.color == Some(quiet)));
        // Move to the second line and the two swap over.
        let on_body = highlights(text, text.len()..text.len(), &colors);
        assert_eq!(on_body[0].style.color, Some(quiet));
        assert!(!on_body.iter().skip(2).any(|span| span.style.color == Some(quiet)));
    }

    #[test]
    fn styles_markdown() {
        assert_eq!(kinds("## Title"), vec![("## ", Span::Marker), ("Title", Span::Heading)]);
        assert_eq!(kinds("> said"), vec![("> ", Span::Marker), ("said", Span::Quote)]);
        assert_eq!(
            kinds("- a **b** _c_ `d` ~~e~~"),
            vec![
                ("- ", Span::ListMarker),
                ("**", Span::Marker),
                ("b", Span::Strong),
                ("**", Span::Marker),
                ("_", Span::Marker),
                ("c", Span::Emphasis),
                ("_", Span::Marker),
                ("`", Span::Marker), ("d", Span::Code), ("`", Span::Marker),
                ("~~", Span::Marker),
                ("e", Span::Strikethrough),
                ("~~", Span::Marker),
            ]
        );
        assert_eq!(kinds("[x](u)"), vec![("[", Span::Marker), ("x", Span::LinkText), ("](", Span::Marker), ("u", Span::LinkUrl), (")", Span::Marker)]);
        assert_eq!(kinds("```\nlet a\n```").len(), 3);
        assert!(kinds("2 * 3 * 4").is_empty() || kinds("2 * 3 * 4").iter().all(|(_, span)| *span != Span::Emphasis));
        let all = spans("# a\n- [ ] b **c**\n1. d");
        assert!(all.windows(2).all(|pair| pair[0].0.end <= pair[1].0.start));
    }

    #[test]
    fn wraps_and_unwraps() {
        assert_eq!(toggle_wrap("a b c", 2..3, "**"), ("a **b** c".to_string(), 4..5));
        assert_eq!(toggle_wrap("a **b** c", 4..5, "**"), ("a b c".to_string(), 2..3));
        assert_eq!(toggle_wrap("a **b** c", 2..7, "**"), ("a b c".to_string(), 2..3));
        assert_eq!(make_link("see docs", 4..8), ("see [docs](url)".to_string(), 11..14));
    }

    #[test]
    fn slash_commands() {
        assert_eq!(slash_query("/he", 3), Some((0..3, "he".into())));
        assert_eq!(slash_query("a /", 3), Some((2..3, String::new())));
        assert_eq!(slash_query("a/b", 3), None);
        assert_eq!(slash_query("/a b", 4), None);
        assert_eq!(filter_commands("head").len(), 3);
        assert_eq!(filter_commands("/list").len(), 3);
        assert_eq!(filter_commands("").len(), COMMANDS.len());
        assert_eq!(apply_command("Title /h1", 6..9, BlockCommand::Heading(1)), ("# Title ".to_string(), 8));
        assert_eq!(apply_command("- item\n/quote", 7..13, BlockCommand::Quote), ("- item\n> ".to_string(), 9));
        assert_eq!(apply_command("## x /text", 5..10, BlockCommand::Paragraph), ("x ".to_string(), 2));
        assert_eq!(apply_command("/code", 0..5, BlockCommand::CodeBlock), ("```text\n\n```".to_string(), 8));
        let (table, _) = apply_command("/table", 0..6, BlockCommand::Table);
        assert_eq!(table.lines().count(), 4);
    }
}
