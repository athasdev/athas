//! The markdown preview (`features/editor/markdown` in Athas): the buffer drawn by the app's
//! shared markdown renderer, and editable where it is drawn. Clicking a paragraph, heading, list
//! or table opens the markdown it was written as in a field with the same `/` block commands and
//! formatting keys the GitHub composer has; ticking a task box writes the tick straight back to
//! the buffer. Every edit goes through the editor's document, so undo, save, git and the language
//! server see it as any other typing.
//!
//! It is its own view, so the workbench can open it in a tab beside the editor; the editor also
//! shows it in place of the text, or next to it, as the preview mode asks.

use ui::CardFill as _;
use std::{
    cell::Cell,
    collections::{HashMap, HashSet},
    ops::Range,
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
};

use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, FocusHandle, Font, Hsla, ImageSource, IntoElement, ParentElement as _, Render, ScrollHandle,
    SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, TextRun, Window, div, prelude::FluentBuilder as _, relative,
    InteractiveElement as _, KeyDownEvent,
};
use markdown::{Block, BlockKind, Handlers, MarkdownField, MarkdownStyle, Renderer, extension_for_language};
use theme::{ActiveTheme, Theme};
use ui::scale::px;
use ui::{Button, ButtonVariant, Icon, IconName, IconSize, InputAppearance, TextInput, TextInputEvent, TooltipExt as _, WithScrollbar, metrics, typography};

use crate::{
    Editor,
    document::Target,
    history::EditKind,
    remote_image::{RemoteImage, remote_image},
    syntax::{self, SyntaxState},
};

/// Text runs for a code block, highlighted with the editor's grammars.
pub(crate) fn code_runs(language: Option<&str>, code: &str, mono: &Font, foreground: Hsla, theme: &Theme) -> Vec<TextRun> {
    let extension = extension_for_language(language.unwrap_or_default());
    let config = syntax::language_for_path(Path::new(&format!("snippet.{extension}")));
    let rope = ropey::Rope::from_str(code);
    let mut state = SyntaxState::new(config.clone());
    if let Some(language) = config.ts_language() {
        state.tree = syntax::parse(&language, &rope, None);
    }
    let spans = state.highlights(&rope, 0..code.len());
    let run = |len: usize, font: Font, color: Hsla| TextRun { len, font, color, background_color: None, underline: None, strikethrough: None };
    let mut runs = Vec::new();
    let mut at = 0;
    for (range, kind) in spans {
        if range.start < at || range.end > code.len() {
            continue;
        }
        if range.start > at {
            runs.push(run(range.start - at, mono.clone(), foreground));
        }
        runs.push(run(range.len(), Font { weight: kind.weight(), style: kind.style(false), ..mono.clone() }, kind.color(theme)));
        at = range.end;
    }
    if at < code.len() {
        runs.push(run(code.len() - at, mono.clone(), foreground));
    }
    runs
}

/// Highlights code fences with the editor's grammars, for the shared renderer.
fn code_highlighter(cx: &App) -> Rc<dyn Fn(Option<&str>, &str, &Font, Hsla) -> Vec<TextRun>> {
    let theme = cx.theme().clone();
    Rc::new(move |language, code, mono, foreground| code_runs(language, code, mono, foreground, &theme))
}

/// The document's style, with the mono family the editor is set to.
fn preview_style(cx: &App) -> MarkdownStyle {
    MarkdownStyle { mono_font: SharedString::from(settings::get(cx).font_family.clone()), ..MarkdownStyle::document() }
}

/// How a block is drawn, so the field standing in for it is drawn the same way: opening a block
/// must not move the page or change the block's type.
#[derive(Clone)]
struct BlockLook {
    size: gpui::Pixels,
    weight: gpui::FontWeight,
    leading: gpui::Pixels,
    /// Written in the editor's font, as a code fence is.
    mono: bool,
    /// The space a heading keeps above itself, and the rule a top-level one is drawn under.
    top: gpui::Pixels,
    rule: bool,
    /// The filled box a code fence sits in.
    boxed: bool,
    /// The bar a quote is drawn down the left of.
    quoted: bool,
    /// How far in the field sits, so a list's markers fall roughly where the rendered list
    /// draws its bullets and the text after them keeps the rendered text column.
    indent: gpui::Pixels,
}

impl BlockLook {
    /// How the block written as `text` is drawn, from the marker it opens with. This is read
    /// from what is in the field rather than from the parsed document, so typing `## ` draws
    /// the line as a heading there and then.
    fn of(text: &str, style: &MarkdownStyle) -> Self {
        let line = text.lines().next().unwrap_or_default();
        let hashes = line.bytes().take_while(|byte| *byte == b'#').count();
        if (1..=6).contains(&hashes) && line[hashes..].starts_with(' ') {
            let level = hashes as u8;
            let size = style.heading(level);
            return Self {
                size,
                weight: typography::SEMIBOLD,
                leading: size * markdown::HEADING_LEADING,
                top: px(if level <= 2 { 12. } else { 6. }),
                rule: style.heading_rules && level <= 2,
                ..Self::body(style)
            };
        }
        if line.trim_start().starts_with("```") || line.trim_start().starts_with("~~~") {
            return Self { size: style.code_size, leading: style.code_size * 1.5, mono: true, boxed: true, ..Self::body(style) };
        }
        if line.trim_start().starts_with('>') {
            return Self { quoted: true, ..Self::body(style) };
        }
        // A rendered list sets its items apart; the field's lines keep the same rhythm, so a
        // list of five does not shrink by twenty pixels when it is opened.
        if list_marker(line).is_some() {
            let bullet = line.trim_start().starts_with(['-', '*', '+']);
            return Self {
                leading: style.text_size * style.leading + px(4.),
                indent: px(if bullet { 14. } else { 6. }),
                ..Self::body(style)
            };
        }
        Self::body(style)
    }

    /// Whether two looks draw the same, so a keystroke that changes nothing redraws nothing.
    fn same_as(&self, other: &Self) -> bool {
        self.size == other.size
            && self.weight == other.weight
            && self.leading == other.leading
            && self.mono == other.mono
            && self.indent == other.indent
            && self.top == other.top
            && self.rule == other.rule
            && self.boxed == other.boxed
            && self.quoted == other.quoted
    }

    /// A block of body text: the page's own type, nothing around it.
    fn body(style: &MarkdownStyle) -> Self {
        Self {
            size: style.text_size,
            weight: gpui::FontWeight::NORMAL,
            leading: style.text_size * style.leading,
            mono: false,
            top: px(0.),
            rule: false,
            boxed: false,
            quoted: false,
            indent: px(0.),
        }
    }
}

/// A block opened for editing: where its markdown was in the buffer, and the field holding it.
struct BlockEdit {
    /// The block this field stands in for, as the document was parsed: what the page draws the
    /// field in place of.
    anchor: Range<usize>,
    /// The buffer range the field replaces when it is committed: the block without the blank
    /// line that follows it.
    source: Range<usize>,
    field: Entity<MarkdownField>,
    /// The text the field opened with; an unchanged block writes nothing back.
    original: String,
    /// What a block appended past the last one needs before it: written only with the block, so
    /// one opened and left empty leaves the buffer as it was.
    lead: &'static str,
    /// What a block inserted before another needs after it, for the same reason.
    tail: &'static str,
    /// The marker the block opens with, kept out of the field and written back with it: a
    /// heading is written in heading type, so the `## ` in front of it is noise. Only a block
    /// of one line hides its marker -- in a list of several, the bullets are the list.
    prefix: String,
    /// How the block is drawn, so the field reads as the block rather than as a box opened
    /// over it.
    look: BlockLook,
    _subscriptions: Vec<Subscription>,
}

pub struct MarkdownPreview {
    editor: Entity<Editor>,
    /// Blocks for a buffer version and length (a loaded file starts again at version 0).
    cache: Option<((usize, usize), Arc<Vec<Block>>)>,
    scroll: ScrollHandle,
    focus_handle: FocusHandle,
    find: Option<PreviewFind>,
    /// A block to bring into view (an `#anchor` link, the current match), and where the last
    /// frame drew it.
    reveal: Option<usize>,
    reveal_bounds: Rc<Cell<Option<gpui::Bounds<gpui::Pixels>>>>,
    /// Frames waited for the block to reveal to be drawn; a block that no longer exists (the
    /// document shrank, the query changed) is given up on instead of redrawing forever.
    reveal_frames: u8,
    /// The block being written in, if any.
    editing: Option<BlockEdit>,
    /// A block's handle menu, while it is open.
    menu: Option<ui::OpenMenu>,
    /// The headings whose sections are shut, by where the heading starts in the document.
    folded: HashSet<usize>,
    /// Where in the document the next block opened puts its caret: where the click landed,
    /// rather than at the end of the block.
    caret: Option<usize>,
    /// Draws the document without letting it be written in, whatever the buffer allows.
    read_only: bool,
    /// A write made since the document was last drawn: where it ended, in the coordinates the
    /// drawn blocks were parsed in, and how many bytes it added or removed. A click that arrives
    /// against those blocks -- the one that moved focus out of a field and committed it -- is
    /// carried over the write before it is used.
    shift: Option<(usize, isize)>,
    /// Where each block sat on the page the last time it was drawn: what lets a long document
    /// draw the blocks around the viewport and leave the rest as the space they took.
    geometry: Rc<std::cell::RefCell<Geometry>>,
}

/// The page as it was last laid out, so the next frame can tell what is on screen without
/// building it. It is dropped whenever the page would lay out differently -- the document
/// changed, a section folded, the window is a different width -- and the frame after that
/// measures everything again.
#[derive(Default)]
pub(crate) struct Geometry {
    /// The page's width when the rows were measured.
    width: f32,
    /// Each block's top and height on the page, for the blocks that have been drawn.
    rows: Vec<Option<(f32, f32)>>,
}

impl Geometry {
    /// Forgets what was measured: the page is about to lay out differently.
    fn clear(&mut self, blocks: usize) {
        self.width = 0.;
        self.rows.clear();
        self.rows.resize(blocks, None);
    }

    fn note(&mut self, index: usize, width: f32, top: f32, height: f32) {
        if (self.width - width).abs() > 0.5 {
            let blocks = self.rows.len();
            self.clear(blocks);
            self.width = width;
        }
        if let Some(slot) = self.rows.get_mut(index) {
            *slot = Some((top, height));
        }
    }
}

/// Find in the preview (`SearchPopover` over `markdown-preview.tsx`): matches of the query in the
/// rendered text, case-insensitive, with the current one marked and scrolled to.
struct PreviewFind {
    input: Entity<TextInput>,
    current: usize,
    _subscription: Subscription,
}

impl gpui::EventEmitter<MarkdownEdited> for MarkdownPreview {}

pub struct MarkdownEdited;

impl MarkdownPreview {
    pub fn page_column() -> gpui::Div {
        div().flex().flex_col().max_w(px(markdown::PAGE_WIDTH)).pl(px(BLOCK_GUTTER)).pr(metrics::space_2xl())
    }

    /// A library owns the Markdown and decides when to persist it. The editor owns only the draft.
    pub fn embedded(text: &str, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let editor = cx.new(|cx| Editor::embedded_markdown(text, window, cx));
        Self::new(editor, cx)
    }

    pub fn finish_edit(&mut self, cx: &mut Context<Self>) -> String {
        self.commit_edit(cx);
        self.editor.read(cx).text()
    }


    /// A preview of `editor`'s buffer that follows its edits.
    pub fn new(editor: Entity<Editor>, cx: &mut Context<Self>) -> Self {
        cx.observe(&editor, |_, _, cx| cx.notify()).detach();
        Self {
            editor,
            cache: None,
            scroll: ScrollHandle::new(),
            focus_handle: cx.focus_handle(),
            find: None,
            reveal: None,
            reveal_bounds: Rc::default(),
            reveal_frames: 0,
            editing: None,
            menu: None,
            folded: HashSet::new(),
            caret: None,
            read_only: false,
            shift: None,
            geometry: Rc::default(),
        }
    }

    /// Whether clicking a block opens it for editing.
    fn editable(&self, cx: &App) -> bool {
        !self.read_only && !self.editor.read(cx).document.read_only
    }

    /// Draws the document without letting it be written in (a preview of someone else's file).
    pub fn read_only(mut self) -> Self {
        self.read_only = true;
        self
    }

    /// Opens Find over the preview, or focuses it again with its text selected.
    pub fn open_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.find.is_none() {
            let input = cx.new(|cx| TextInput::new(window, cx).appearance(InputAppearance::Field).placeholder("Find in Markdown preview"));
            let subscription = cx.subscribe_in(&input, window, |this, _, event: &TextInputEvent, window, cx| match event {
                TextInputEvent::Changed(_) => {
                    if let Some(find) = &mut this.find {
                        find.current = 0;
                    }
                    this.reveal_current(cx);
                }
                TextInputEvent::Confirmed => {
                    let back = window.modifiers().shift;
                    this.step_find(if back { -1 } else { 1 }, cx);
                }
                TextInputEvent::Cancelled => this.close_find(window, cx),
                _ => {}
            });
            self.find = Some(PreviewFind { input, current: 0, _subscription: subscription });
        }
        if let Some(find) = &self.find {
            find.input.update(cx, |input, cx| {
                input.focus(window, cx);
                input.select_all_text(cx);
            });
        }
        cx.notify();
    }

    fn close_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.find = None;
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    fn query(&self, cx: &App) -> String {
        self.find.as_ref().map(|find| find.input.read(cx).text().to_string()).unwrap_or_default()
    }

    /// Matches per block, in the order the blocks draw them.
    fn match_counts(&mut self, cx: &App) -> Vec<usize> {
        let query = self.query(cx);
        self.blocks(cx).iter().map(|block| markdown::block_matches(block, &query)).collect()
    }

    fn step_find(&mut self, direction: isize, cx: &mut Context<Self>) {
        let total: usize = self.match_counts(cx).iter().sum();
        if total == 0 {
            return;
        }
        if let Some(find) = &mut self.find {
            find.current = (find.current as isize + direction).rem_euclid(total as isize) as usize;
        }
        self.reveal_current(cx);
    }

    /// Scrolls the current match's block into view.
    fn reveal_current(&mut self, cx: &mut Context<Self>) {
        let current = self.find.as_ref().map_or(0, |find| find.current);
        let mut seen = 0;
        for (index, count) in self.match_counts(cx).into_iter().enumerate() {
            if current < seen + count {
                self.reveal = Some(index);
                self.reveal_frames = 0;
                break;
            }
            seen += count;
        }
        cx.notify();
    }

    /// Follows an `#anchor` link: the heading whose slug (GitHub's, as `#setup` for "Setup") it
    /// names.
    fn follow_anchor(&mut self, anchor: &str, cx: &mut Context<Self>) {
        let anchor = anchor.trim_start_matches('#').to_lowercase();
        let blocks = self.blocks(cx);
        let mut seen: HashMap<String, usize> = HashMap::new();
        let target = blocks.iter().position(|block| {
            let BlockKind::Heading { text, .. } = &block.kind else { return false };
            let base = markdown::slug(&text.text);
            let count = seen.entry(base.clone()).or_insert(0);
            let id = if *count == 0 { base } else { format!("{base}-{count}") };
            *count += 1;
            id == anchor
        });
        if let Some(index) = target {
            self.reveal = Some(index);
            self.reveal_frames = 0;
            cx.notify();
        }
    }

    pub fn editor(&self) -> &Entity<Editor> {
        &self.editor
    }

    /// The tab title: "Preview README.md".
    pub fn title(&self, cx: &gpui::App) -> String {
        let path = self.editor.read(cx).path();
        format!("Preview {}", path.file_name().and_then(|name| name.to_str()).unwrap_or("markdown"))
    }

    fn blocks(&mut self, cx: &gpui::App) -> Arc<Vec<Block>> {
        let editor = self.editor.read(cx);
        let version = (editor.buffer_version(), editor.document.buffer.len());
        if let Some((cached, blocks)) = &self.cache
            && *cached == version
        {
            return blocks.clone();
        }
        let blocks = Arc::new(markdown::parse(&editor.text()));
        self.geometry.borrow_mut().clear(blocks.len());
        self.cache = Some((version, blocks.clone()));
        blocks
    }

    // Writing.

    /// Carries a range taken from the blocks last drawn over a write made since.
    fn moved(&self, range: Range<usize>) -> Range<usize> {
        moved(self.shift, range)
    }

    /// Replaces `range` in the buffer, as one undo step.
    fn write(&mut self, range: Range<usize>, text: String, cx: &mut Context<Self>) {
        let end = range.start + text.len();
        let delta = text.len() as isize - range.len() as isize;
        self.shift = Some((range.end, delta));
        // A folded heading is remembered by where it starts, so a write above it carries the
        // fold along rather than dropping it on the block that moved into its place.
        if delta != 0 {
            self.folded = self
                .folded
                .iter()
                .map(|start| match *start >= range.end {
                    true => start.saturating_add_signed(delta),
                    false => *start,
                })
                .collect();
        }
        self.editor.update(cx, |editor, cx| {
            editor.update_document(cx, |document| {
                let len = document.buffer.len();
                let range = range.start.min(len)..range.end.min(len);
                document.apply_edits(vec![(range, text)], vec![Target::Exact { anchor: end, head: end }], EditKind::Other);
            });
        });
        self.cache = None;
        cx.emit(MarkdownEdited);
        cx.notify();
    }

    /// Opens the markdown a block was written as, in a field where it sits.
    fn edit_block(&mut self, source: Range<usize>, at: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        if !self.editable(cx) {
            return;
        }
        // Finishing the block that was open -- which clicking this one did, by moving focus out
        // of its field -- can have moved this one further down the buffer.
        self.commit_edit(cx);
        let source = self.moved(source);
        self.caret = at.map(|at| self.moved(at..at).start);
        self.open_block(source, "", window, cx);
    }

    /// Opens a field over `source`, a range of the buffer as it is now rather than as the blocks
    /// last drawn had it.
    fn open_block(&mut self, source: Range<usize>, lead: &'static str, window: &mut Window, cx: &mut Context<Self>) {
        self.open_block_between(source, lead, "", window, cx);
    }

    /// The same, for a block that needs a blank line after it as well as before: one inserted at
    /// the top of the page, which has nothing in front of it to carry the gap.
    fn open_block_between(&mut self, source: Range<usize>, lead: &'static str, tail: &'static str, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.editor.read(cx).text();
        let anchor = source.start.min(text.len())..source.end.min(text.len());
        // The trailing newlines a block's range carries belong between blocks, not in the field.
        let source = block_text(&text, anchor.clone());
        let written = text[source.clone()].to_string();
        let style = preview_style(cx);
        let look = BlockLook::of(&written, &style);
        let prefix = hidden_prefix(&written).to_string();
        let body = written[prefix.len()..].to_string();
        let original = written;
        let font = look.mono.then(|| style.mono_font.clone());
        let rows = body.lines().count().max(1);
        let field = cx.new(|cx| {
            let field = MarkdownField::new("markdown-block", "Write, or press / for blocks", rows.min(20), None, cx)
                .typography(look.size, look.leading, font, cx)
                .code_font(style.mono_font.clone(), cx)
                .folding(cx);
            field.area().update(cx, |area, cx| area.set_text(body, cx));
            field
        });
        let subscriptions = vec![
            cx.subscribe_in(&field, window, |this, _, event: &markdown::FieldEvent, window, cx| match event {
                markdown::FieldEvent::Submit => {
                    this.commit_edit(cx);
                    window.focus(&this.focus_handle, cx);
                }
                // Escape leaves the block rather than undoing it: what is in the field is what
                // is on the page, and a page does not throw a paragraph away for being left.
                markdown::FieldEvent::Cancel => {
                    this.commit_edit(cx);
                    window.focus(&this.focus_handle, cx);
                }
                markdown::FieldEvent::Changed => {
                    cx.emit(MarkdownEdited);
                    this.relook(window, cx);
                    cx.notify();
                }
            }),
            // Clicking away is as good as finishing: the field is the block, not a dialog.
            cx.on_focus_out(&gpui::Focusable::focus_handle(&field, cx), window, |this, _, _, cx| {
                this.commit_edit(cx);
            }),
        ];
        let caret = self.caret.take().map(|caret| caret.saturating_sub(source.start + prefix.len()));
        self.editing = Some(BlockEdit { anchor, source, field: field.clone(), original, lead, tail, prefix, look, _subscriptions: subscriptions });
        field.update(cx, |field, cx| match caret {
            Some(caret) => field.focus_at(caret, window, cx),
            None => field.focus_at_end(window, cx),
        });
        cx.notify();
    }

    /// Draws the open block in the type it has become: typing `## ` at the start of a line
    /// makes that line a heading there and then. A marker typed into a block that has none goes
    /// the way the one it opened with went -- out of the field and into the prefix -- so the
    /// line is a heading rather than a line reading `## `.
    fn relook(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(edit) = self.editing.as_ref() else { return };
        let (field, prefix) = (edit.field.clone(), edit.prefix.clone());
        let typed = field.read(cx).text(cx);
        let style = preview_style(cx);
        if prefix.is_empty() {
            let taken = hidden_prefix(&typed).to_string();
            if !taken.is_empty() {
                let caret = field.read(cx).area().read(cx).selected_range().start.saturating_sub(taken.len());
                set_field_text(&field, typed[taken.len()..].to_string(), caret, window, cx);
                if let Some(edit) = self.editing.as_mut() {
                    edit.prefix = taken;
                }
                self.relook(window, cx);
                return;
            }
        }
        let look = BlockLook::of(&format!("{prefix}{typed}"), &style);
        if self.editing.as_ref().is_some_and(|edit| look.same_as(&edit.look)) {
            return;
        }
        let font = look.mono.then(|| style.mono_font.clone());
        field.update(cx, |field, cx| field.set_typography(look.size, look.leading, font, cx));
        if let Some(edit) = self.editing.as_mut() {
            edit.look = look;
        }
    }

    /// Writes what was typed back where the block was.
    fn commit_edit(&mut self, cx: &mut Context<Self>) {
        let Some(edit) = self.editing.take() else { return };
        let Some(text) = block_write(edit.lead, &edit.prefix, edit.tail, &edit.original, edit.field.read(cx).text(cx)) else {
            cx.notify();
            return;
        };
        if text.is_empty() {
            let range = removal(&self.editor.read(cx).text(), edit.source);
            self.write(range, String::new(), cx);
        } else {
            self.write(edit.source, text, cx);
        }
    }

    /// Ticks or clears a task box, rewriting the `[ ]` it was drawn from.
    fn toggle_task(&mut self, source: Range<usize>, checked: bool, cx: &mut Context<Self>) {
        if !self.editable(cx) {
            return;
        }
        self.commit_edit(cx);
        let source = self.moved(source);
        let text = self.editor.read(cx).text();
        let Some((at, box_text)) = task_box(&text, source, checked) else { return };
        self.write(at, box_text.to_string(), cx);
    }

    /// The keys that make a page of blocks read as one document to write in: Enter ends a block
    /// and starts the next, Backspace on an empty one takes it away and goes back to the one
    /// before. Shift-Enter stays inside the block, as a line break.
    fn block_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(edit) = self.editing.as_ref() else { return };
        let keys = &event.keystroke;
        let plain = !keys.modifiers.shift && !keys.modifiers.alt;
        let command = keys.modifiers.platform || keys.modifiers.control;
        // The slash menu owns Enter and Tab while it is up; the page gets them back when it
        // closes.
        if edit.field.read(cx).slash_open() {
            return;
        }
        let (text, caret) = {
            let field = edit.field.read(cx);
            (field.text(cx), field.area().read(cx).selected_range())
        };
        let (source, anchor) = (edit.source.clone(), edit.anchor.clone());
        let field = edit.field.clone();
        let prefix = edit.prefix.clone();
        let line = line_at(&text, caret.start);
        // The first line is read with the marker the field is not showing, so Enter in a quote
        // carries the quote on.
        let marker = match line.start {
            0 => list_marker(&format!("{prefix}{}", &text[line.clone()])),
            _ => list_marker(&text[line.clone()]),
        };
        // An image on the clipboard is written beside the document and drawn where the caret is;
        // a file on it becomes a link to that file. Anything else is the words it is, and the
        // field pastes them itself.
        if keys.key == "v" && command && !keys.modifiers.shift && self.paste_files(&field, &text, caret.start, window, cx) {
            cx.stop_propagation();
            return;
        }
        match keys.key.as_str() {
            "0" | "1" | "2" | "3" | "4" | "5" | "6" if command && keys.modifiers.alt && !text.contains('\n') => {
                cx.stop_propagation();
                let level = keys.key.parse::<usize>().unwrap_or(0);
                if let Some(edit) = &mut self.editing {
                    let marker = "#".repeat(level);
                    edit.prefix = if level == 0 || prefix.trim_end() == marker { String::new() } else { format!("{marker} ") };
                }
                self.relook(window, cx);
                cx.emit(MarkdownEdited);
                cx.notify();
            }
            // Enter inside a list carries the list on: the line after opens with the marker this
            // one was written with, numbered on from it. An item left empty ends the list
            // instead -- the second Enter is how a list is got out of.
            "enter" if plain && !command && marker.is_some() => {
                cx.stop_propagation();
                let (next, empty) = marker.unwrap();
                if !empty {
                    let mut whole = text.clone();
                    whole.replace_range(caret.clone(), &format!("\n{next}"));
                    let at = caret.start + 1 + next.len();
                    set_field_text(&field, whole, at, window, cx);
                } else {
                    let kept = text[..line.start].trim_end_matches('\n').to_string();
                    let rest = text[line.end..].trim_start_matches('\n').to_string();
                    if kept.is_empty() && rest.is_empty() {
                        // The list was this one item: it becomes the empty paragraph it reads as.
                        set_field_text(&field, String::new(), 0, window, cx);
                    } else {
                        let whole = if rest.is_empty() { kept } else { format!("{kept}\n{rest}") };
                        set_field_text(&field, whole, 0, window, cx);
                        self.commit_edit(cx);
                        self.insert_after(source, window, cx);
                    }
                }
            }
            // Command-Enter ticks the task the caret is on; anywhere else it ends the block.
            "enter" if command && !keys.modifiers.shift && text[line.clone()].trim_start().starts_with("- [") => {
                cx.stop_propagation();
                let written = &text[line.clone()];
                let ticked = match written.contains("- [ ]") {
                    true => written.replacen("- [ ]", "- [x]", 1),
                    false => written.replacen("- [x]", "- [ ]", 1).replacen("- [X]", "- [ ]", 1),
                };
                let whole = format!("{}{ticked}{}", &text[..line.start], &text[line.end..]);
                set_field_text(&field, whole, caret.start, window, cx);
            }
            // Tab walks a table cell by cell, as a table is written in.
            "tab" if !command && !keys.modifiers.alt && text[line.clone()].trim_start().starts_with('|') => {
                cx.stop_propagation();
                if let Some(at) = next_cell(&text, caret.start, keys.modifiers.shift) {
                    set_field_text(&field, text.clone(), at, window, cx);
                }
            }
            "tab" if !command && !keys.modifiers.alt && !caret.is_empty() && (marker.is_some() || text.trim_start().starts_with("```")) => {
                cx.stop_propagation();
                let (range, replacement) = shift_lines(&text, caret, keys.modifiers.shift);
                let selected = range.start..range.start + replacement.len();
                field.read(cx).area().clone().update(cx, |area, cx| {
                    area.replace_range(range, &replacement, cx);
                    area.select_range(selected, cx);
                });
            }
            // Tab inside a fence is two spaces, as it is in the editor.
            "tab" if !command && !keys.modifiers.alt && text.trim_start().starts_with("```") => {
                cx.stop_propagation();
                let written = &text[line.clone()];
                let rewritten = match keys.modifiers.shift {
                    true => written.strip_prefix("  ").map(str::to_string),
                    false => Some(format!("  {written}")),
                };
                if let Some(rewritten) = rewritten {
                    let shift = rewritten.len() as isize - written.len() as isize;
                    let whole = format!("{}{}{}", &text[..line.start], rewritten, &text[line.end..]);
                    let at = (caret.start as isize + shift).max(line.start as isize) as usize;
                    set_field_text(&field, whole, at, window, cx);
                }
            }
            // Tab takes the item under the caret in a level, Shift-Tab takes it back out.
            "tab" if !command && !keys.modifiers.alt && marker.is_some() => {
                cx.stop_propagation();
                let written = &text[line.clone()];
                let rewritten = if keys.modifiers.shift {
                    written.strip_prefix("  ").map(str::to_string)
                } else {
                    Some(format!("  {written}"))
                };
                if let Some(rewritten) = rewritten {
                    let shift = rewritten.len() as isize - written.len() as isize;
                    let whole = format!("{}{}{}", &text[..line.start], rewritten, &text[line.end..]);
                    let at = (caret.start as isize + shift).max(line.start as isize) as usize;
                    set_field_text(&field, whole, at, window, cx);
                }
            }
            // At the end of a block that is one line, Enter is the end of the block. Inside a
            // list or a code block it is a line of its own, and Command-Enter ends it.
            "enter" if (plain && !command && caret.start == text.len() && !text.contains('\n')) || (command && !keys.modifiers.shift) => {
                cx.stop_propagation();
                self.commit_edit(cx);
                self.insert_after(source, window, cx);
            }
            // At the top or bottom line of a block, the arrows step into the block beside it, so
            // the page is walked as one document rather than block by block with the mouse.
            "up" if plain && !command && !text[..caret.start.min(text.len())].contains('\n') => {
                let previous = self.block_before(&anchor, cx);
                if let Some(previous) = previous {
                    cx.stop_propagation();
                    self.commit_edit(cx);
                    let previous = self.moved(previous);
                    self.open_block(previous, "", window, cx);
                }
            }
            "down" if plain && !command && !text[caret.end.min(text.len())..].contains('\n') => {
                let next = self.block_after(&anchor, cx);
                if let Some(next) = next {
                    cx.stop_propagation();
                    self.commit_edit(cx);
                    let next = self.moved(next);
                    self.open_block(next, "", window, cx);
                }
            }
            // Backspace against a hidden marker takes the marker off rather than the block: the
            // first one makes a heading a paragraph, the second joins it to the block above.
            "backspace" if plain && !command && caret == (0..0) && !prefix.is_empty() => {
                cx.stop_propagation();
                if let Some(edit) = self.editing.as_mut() {
                    edit.prefix = String::new();
                }
                self.relook(window, cx);
                cx.notify();
            }
            // A block can be worked on without reaching for its grip.
            "d" if command && !keys.modifiers.shift => {
                cx.stop_propagation();
                self.commit_edit(cx);
                let source = self.moved(source);
                self.duplicate_block(source, cx);
                window.focus(&self.focus_handle, cx);
            }
            "up" | "down" if command && keys.modifiers.shift => {
                cx.stop_propagation();
                let delta = if keys.key == "up" { -1 } else { 1 };
                let index = self.block_index(&anchor, cx);
                self.commit_edit(cx);
                if let Some(index) = index {
                    self.move_block(index, delta, cx);
                }
                window.focus(&self.focus_handle, cx);
            }
            "backspace" | "delete" if command && keys.modifiers.shift => {
                cx.stop_propagation();
                self.editing = None;
                self.delete_block(source, cx);
                window.focus(&self.focus_handle, cx);
            }
            "backspace" if plain && !command && text.is_empty() && caret == (0..0) => {
                cx.stop_propagation();
                let previous = self.block_before(&anchor, cx);
                self.editing = None;
                self.delete_block(source, cx);
                match previous {
                    Some(previous) => {
                        let previous = self.moved(previous);
                        self.open_block(previous, "", window, cx);
                    }
                    None => window.focus(&self.focus_handle, cx),
                }
            }
            _ => {}
        }
    }

    /// Where `anchor` sits among the blocks drawn.
    fn block_index(&mut self, anchor: &Range<usize>, cx: &mut Context<Self>) -> Option<usize> {
        self.blocks(cx).iter().position(|block| &block.source == anchor)
    }

    /// The block drawn after `anchor`, for Down to step into.
    fn block_after(&mut self, anchor: &Range<usize>, cx: &mut Context<Self>) -> Option<Range<usize>> {
        let blocks = self.blocks(cx);
        let index = blocks.iter().position(|block| &block.source == anchor)?;
        blocks.get(index + 1).map(|block| block.source.clone())
    }

    /// The block drawn before `anchor`, for Backspace to step back into.
    fn block_before(&mut self, anchor: &Range<usize>, cx: &mut Context<Self>) -> Option<Range<usize>> {
        let blocks = self.blocks(cx);
        let index = blocks.iter().position(|block| &block.source == anchor)?;
        blocks.get(index.checked_sub(1)?).map(|block| block.source.clone())
    }

    /// What a paste of something other than words puts in the field: an image written beside
    /// the document, or a link to each file on the clipboard. `false` when the clipboard holds
    /// neither, so the paste goes through as the words it is.
    fn paste_files(&mut self, field: &Entity<MarkdownField>, text: &str, at: usize, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(entries) = cx.read_from_clipboard().map(|item| item.into_entries().collect::<Vec<_>>()) else { return false };
        let base = self.editor.read(cx).path().parent().map(Path::to_path_buf).unwrap_or_default();
        let written: Vec<String> = entries
            .iter()
            .filter_map(|entry| match entry {
                gpui::ClipboardEntry::ExternalPaths(paths) => {
                    Some(paths.paths().iter().map(|path| image_or_link(path, &base)).collect::<Vec<_>>().join(" "))
                }
                gpui::ClipboardEntry::Image(image) => self.write_image(image, cx),
                gpui::ClipboardEntry::String(_) => None,
            })
            .collect();
        if written.is_empty() {
            return false;
        }
        let written = written.join(" ");
        let mut whole = text.to_string();
        whole.insert_str(at.min(whole.len()), &written);
        set_field_text(field, whole, at + written.len(), window, cx);
        true
    }

    /// Writes a pasted image into a folder named after the document, as Markdown editors do, and
    /// gives back the image's Markdown. `None` where there is no disk to write to.
    #[cfg(not(target_arch = "wasm32"))]
    fn write_image(&self, image: &gpui::Image, cx: &App) -> Option<String> {
        if self.editor.read(cx).is_untitled() {
            return None;
        }
        let path = self.editor.read(cx).path().to_path_buf();
        let (dir, stem) = (path.parent()?, path.file_stem()?.to_string_lossy().to_string());
        let folder = dir.join(format!("{stem}.assets"));
        std::fs::create_dir_all(&folder).ok()?;
        let extension = image_extension(image.format);
        let written = (1..1000).map(|number| folder.join(format!("pasted-{number}.{extension}"))).find(|candidate| !candidate.exists())?;
        std::fs::write(&written, &image.bytes).ok()?;
        let name = written.file_name()?.to_string_lossy();
        Some(format!("![]({stem}.assets/{name})"))
    }

    #[cfg(target_arch = "wasm32")]
    fn write_image(&self, _: &gpui::Image, _: &App) -> Option<String> {
        None
    }

    /// Files dropped on the page are written in where they landed: an image as an image, and
    /// anything else as a link to it, named after the file.
    fn drop_paths(&mut self, after: Option<Range<usize>>, paths: &gpui::ExternalPaths, cx: &mut Context<Self>) {
        if !self.editable(cx) {
            return;
        }
        let base = self.editor.read(cx).path().parent().map(Path::to_path_buf).unwrap_or_default();
        let written: Vec<String> = paths.paths().iter().map(|path| image_or_link(path, &base)).collect();
        if written.is_empty() {
            return;
        }
        self.commit_edit(cx);
        let text = self.editor.read(cx).text();
        let at = match after {
            Some(source) => block_text(&text, self.moved(source)).end.min(text.len()),
            None => append_point(&text).0,
        };
        let lead = if at == 0 { "" } else { "\n\n" };
        self.write(at..at, format!("{lead}{}", written.join("\n\n")), cx);
    }

    /// Opens an empty block under `source` (the `+` beside a block).
    fn insert_after(&mut self, source: Range<usize>, window: &mut Window, cx: &mut Context<Self>) {
        if !self.editable(cx) {
            return;
        }
        self.commit_edit(cx);
        let source = self.moved(source);
        let text = self.editor.read(cx).text();
        let at = block_text(&text, source).end.min(text.len());
        self.open_block(at..at, "\n\n", window, cx);
    }

    /// Opens an empty block over the one at `index`, or at the top of the page when it is the
    /// first.
    fn insert_before(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if !self.editable(cx) {
            return;
        }
        self.commit_edit(cx);
        match index.checked_sub(1).and_then(|before| self.blocks(cx).get(before).map(|block| block.source.clone())) {
            Some(before) => self.insert_after(before, window, cx),
            None => {
                let start = self.blocks(cx).first().map(|block| block.source.start).unwrap_or(0);
                self.open_block_between(start..start, "", "\n\n", window, cx);
            }
        }
    }

    /// Writes `block` in place of the one at `source`, keeping the blank line after it.
    fn replace_block(&mut self, source: Range<usize>, block: String, cx: &mut Context<Self>) {
        let text = self.editor.read(cx).text();
        let range = block_text(&text, self.moved(source));
        self.write(range, block, cx);
    }

    /// Turns a block into another kind, swapping the markers it opens with: a heading for a
    /// paragraph, a list for a quote. The words are kept; only what leads them changes.
    fn turn_into(&mut self, source: Range<usize>, lead: &'static str, cx: &mut Context<Self>) {
        if !self.editable(cx) {
            return;
        }
        self.commit_edit(cx);
        let text = self.editor.read(cx).text();
        let range = block_text(&text, self.moved(source.clone()));
        let block = text.get(range.clone()).unwrap_or_default().to_string();
        self.replace_block(source, retype(&block, lead), cx);
    }

    fn duplicate_block(&mut self, source: Range<usize>, cx: &mut Context<Self>) {
        if !self.editable(cx) {
            return;
        }
        self.commit_edit(cx);
        let text = self.editor.read(cx).text();
        let range = block_text(&text, self.moved(source));
        let block = text.get(range.clone()).unwrap_or_default().to_string();
        self.write(range.end..range.end, format!("\n\n{block}"), cx);
    }

    fn delete_block(&mut self, source: Range<usize>, cx: &mut Context<Self>) {
        if !self.editable(cx) {
            return;
        }
        self.commit_edit(cx);
        let source = self.moved(source);
        let source = self.with_section(source, cx);
        let range = removal(&self.editor.read(cx).text(), source);
        self.write(range, String::new(), cx);
    }

    /// `source` grown over the section it covers, when it is a heading whose section is shut:
    /// taking away what the page is drawing as one thing takes all of it.
    fn with_section(&mut self, source: Range<usize>, cx: &mut Context<Self>) -> Range<usize> {
        if !self.folded.contains(&source.start) {
            return source;
        }
        let units = self.units(cx);
        let blocks = self.blocks(cx);
        let Some(index) = blocks.iter().position(|block| block.source == source) else { return source };
        match units.iter().find(|unit| unit.start == index) {
            Some(unit) => source.start..blocks[unit.end - 1].source.end,
            None => source,
        }
    }

    /// What the page moves and takes away in one piece: a block, or -- for a heading whose
    /// section is shut -- the heading with everything it is covering. Dragging a folded heading
    /// away and leaving its paragraphs behind is not what the page shows happening.
    fn units(&mut self, cx: &mut Context<Self>) -> Vec<Range<usize>> {
        let blocks = self.blocks(cx);
        units(&blocks, &self.folded)
    }

    /// Moves the unit the block at `from` belongs to where `to` sits. Only the span the two
    /// bound is rewritten, joined back in the new order, so nothing outside the move is touched.
    fn move_block_to(&mut self, from: usize, to: usize, cx: &mut Context<Self>) {
        if !self.editable(cx) || from == to {
            return;
        }
        self.commit_edit(cx);
        let units = self.units(cx);
        let at = |block: usize| units.iter().position(|unit| unit.contains(&block));
        let (Some(from), Some(to)) = (at(from), at(to)) else { return };
        if from == to {
            return;
        }
        let blocks = self.blocks(cx);
        let text = self.editor.read(cx).text();
        let span_of = |unit: &Range<usize>| {
            block_text(&text, blocks[unit.start].source.clone()).start..block_text(&text, blocks[unit.end - 1].source.clone()).end
        };
        let (first, last) = (from.min(to), from.max(to));
        let span = span_of(&units[first]).start..span_of(&units[last]).end;
        let mut moved: Vec<String> = units[first..=last].iter().filter_map(|unit| text.get(span_of(unit)).map(str::to_string)).collect();
        if moved.len() != last - first + 1 {
            return;
        }
        let block = moved.remove(from - first);
        moved.insert(to - first, block);
        self.write(span, moved.join("\n\n"), cx);
    }

    /// Swaps a unit with the one before or after it. The two are rewritten together, so the
    /// blank line between them is kept whichever way they move.
    fn move_block(&mut self, index: usize, delta: isize, cx: &mut Context<Self>) {
        if !self.editable(cx) {
            return;
        }
        self.commit_edit(cx);
        let units = self.units(cx);
        let Some(here) = units.iter().position(|unit| unit.contains(&index)) else { return };
        let Some(other) = here.checked_add_signed(delta).filter(|other| *other < units.len()) else { return };
        let blocks = self.blocks(cx);
        let text = self.editor.read(cx).text();
        let span_of = |unit: &Range<usize>| {
            block_text(&text, blocks[unit.start].source.clone()).start..block_text(&text, blocks[unit.end - 1].source.clone()).end
        };
        let (first, second) = if delta < 0 { (other, here) } else { (here, other) };
        let (above, below) = (span_of(&units[first]), span_of(&units[second]));
        let (Some(first_text), Some(second_text)) = (text.get(above.clone()), text.get(below.clone())) else { return };
        let between = text.get(above.end..below.start).unwrap_or("\n\n").to_string();
        let swapped = format!("{second_text}{between}{first_text}");
        self.write(above.start..below.end, swapped, cx);
    }

    /// Adds a paragraph at the end of the document and opens it (clicking the page below the
    /// last block, as a Notion page starts a new line).
    fn append_block(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.editable(cx) || self.editing.is_some() {
            self.commit_edit(cx);
            return;
        }
        let (at, lead) = append_point(&self.editor.read(cx).text());
        self.open_block(at..at, lead, window, cx);
    }

    /// What the renderer can call back into: links, images, task boxes and opening a block.
    fn handlers(&self, base_dir: PathBuf, remote: HashMap<String, RemoteImage>, cx: &mut Context<Self>) -> Handlers {
        let weak = cx.weak_entity();
        let anchors = weak.clone();
        let links_dir = base_dir.clone();
        let on_link = Rc::new(move |url: &str, _: &mut Window, cx: &mut App| {
            if markdown::is_web(url) {
                cx.open_url(url);
            } else if let Some(anchor) = url.strip_prefix('#') {
                let anchor = anchor.to_string();
                anchors.update(cx, |this, cx| this.follow_anchor(&anchor, cx)).ok();
            } else {
                // A file link opens in Athas (`handleFileSelect`), trying `.md` after it.
                let root = workbench_api::projects(cx).active.map(PathBuf::from);
                if let Some(path) = resolve_link(url, &links_dir, root.as_deref()) {
                    workbench_api::open_file(cx, path, None);
                }
            }
        });
        let images_dir = base_dir;
        let image = Rc::new(move |url: &str| -> Option<ImageSource> {
            if url.contains("://") {
                return match remote.get(url) {
                    Some(RemoteImage::Ready(image)) => Some(ImageSource::Image(image.clone())),
                    _ => None,
                };
            }
            Some(ImageSource::from(images_dir.join(url)))
        });
        let tasks = weak.clone();
        let on_toggle_task = Rc::new(move |source: Range<usize>, checked: bool, _: &mut Window, cx: &mut App| {
            tasks.update(cx, |this, cx| this.toggle_task(source, checked, cx)).ok();
        });
        let editable = self.editable(cx);
        let blocks = weak;
        let on_activate_block = editable.then(|| {
            Rc::new(move |source: Range<usize>, at: Option<usize>, window: &mut Window, cx: &mut App| {
                blocks.update(cx, |this, cx| this.edit_block(source, at, window, cx)).ok();
            }) as Rc<dyn Fn(Range<usize>, Option<usize>, &mut Window, &mut App)>
        });
        Handlers {
            on_link: Some(on_link),
            code_runs: Some(code_highlighter(cx)),
            image: Some(image),
            on_toggle_task: editable.then_some(on_toggle_task as Rc<dyn Fn(Range<usize>, bool, &mut Window, &mut App)>),
            on_activate_block,
        }
    }

    fn render_find_bar(&self, total: usize, current: usize, query: &str, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
        let find = self.find.as_ref()?;
        let theme = cx.theme().clone();
        let colors = &theme.colors;
        let label = if query.is_empty() {
            None
        } else if total == 0 {
            Some("No results".to_string())
        } else {
            Some(format!("{} of {total}", current + 1))
        };
        let weak = cx.weak_entity();
        let step = move |direction: isize| {
            let weak = weak.clone();
            move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut App| {
                weak.update(cx, |this, cx| this.step_find(direction, cx)).ok();
            }
        };
        let weak = cx.weak_entity();
        Some(
            div()
                .absolute()
                .top(px(8.))
                .right(px(8.))
                .w(px(320.))
                .p(metrics::space_md())
                .flex()
                .flex_col()
                .gap(metrics::space())
                .rounded(metrics::radius_lg())
                .bg(colors.overlay)
                .shadow(theme.shadows.popover.clone())
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(metrics::space())
                        .child(div().flex_1().min_w_0().child(find.input.clone()))
                        .children(label.map(|label| div().flex_none().text_size(typography::text_sm()).text_color(colors.subtle_foreground).child(label)))
                        .child(Button::icon("markdown-find-close", IconName::X).variant(ButtonVariant::Ghost).tooltip("Close search").on_click(
                            move |_, window, cx| {
                                weak.update(cx, |this, cx| this.close_find(window, cx)).ok();
                            },
                        )),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_end()
                        .gap(metrics::space_sm())
                        .child(
                            Button::icon("markdown-find-previous", IconName::ArrowUp)
                                .variant(ButtonVariant::Ghost)
                                .tooltip("Previous match")
                                .disabled(total == 0)
                                .on_click(step(-1)),
                        )
                        .child(
                            Button::icon("markdown-find-next", IconName::ArrowDown)
                                .variant(ButtonVariant::Ghost)
                                .tooltip("Next match")
                                .disabled(total == 0)
                                .on_click(step(1)),
                        ),
                ),
        )
    }

    /// The field that stands in for the block being written in.
    /// The handles Notion keeps beside a block: `+` opens an empty one under it, and the grip
    /// opens what can be done to it. They show while the pointer is on the block and take no
    /// room when it is not, so the page reads as the document until you reach for it.
    fn render_block_handles(&self, index: usize, source: Range<usize>, fold: Option<usize>, cx: &mut Context<Self>) -> AnyElement {
        let colors = cx.theme().colors.clone();
        let group = gpui::SharedString::from(format!("markdown-block-{index}"));
        let (plus, grip) = (source.clone(), source);
        let button = |id: (&'static str, usize), icon: IconName| {
            div()
                .id(id)
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(px(20.))
                .rounded(metrics::radius_md())
                .text_color(colors.subtle_foreground)
                .hover(move |style| style.bg(colors.accent).text_color(colors.foreground))
                .child(Icon::new(icon).size(IconSize::XSmall))
        };
        // A shut section keeps its chevron: it is the only sign the page goes on below.
        let shut = fold.is_some_and(|start| self.folded.contains(&start));
        let hidden = group.clone();
        div()
            .flex()
            .flex_none()
            .w(px(BLOCK_GUTTER))
            .items_center()
            .justify_end()
            .gap(px(1.))
            .pr(metrics::space_sm())
            .children(fold.map(|start| {
                button(("markdown-block-fold", index), if shut { IconName::ChevronRight } else { IconName::ChevronDown })
                    .when(!shut, |this| this.invisible().group_hover(hidden.clone(), |style| style.visible()))
                    .anchored_tooltip(|| ui::Tooltip::new("Fold this section"))
                    .on_click(cx.listener(move |this, _: &gpui::ClickEvent, _, cx| {
                        if !this.folded.remove(&start) {
                            this.folded.insert(start);
                        }
                        this.forget_geometry();
                        cx.notify();
                    }))
            }))
            .invisible()
            .group_hover(group, |style| style.visible())
            .child(
                button(("markdown-block-add", index), IconName::Plus)
                    .anchored_tooltip(|| ui::Tooltip::new("Add a block below"))
                    .on_click(cx.listener(move |this, _: &gpui::ClickEvent, window, cx| this.insert_after(plus.clone(), window, cx))),
            )
            .child(
                button(("markdown-block-grip", index), IconName::GripVertical)
                    .cursor(gpui::CursorStyle::OpenHand)
                    .anchored_tooltip(|| ui::Tooltip::new("Drag to move, click for actions"))
                    .on_drag(DraggedBlock { owner: cx.entity_id(), index }, |drag, _, _, cx| cx.new(|_| *drag))
                    .on_click(cx.listener(move |this, event: &gpui::ClickEvent, window, cx| {
                        this.deploy_block_menu(index, grip.clone(), event.position(), window, cx)
                    })),
            )
            .into_any_element()
    }

    /// Shuts or opens every heading's section at once.
    fn fold_all(&mut self, shut: bool, cx: &mut Context<Self>) {
        self.folded = match shut {
            false => HashSet::new(),
            true => self
                .blocks(cx)
                .iter()
                .filter(|block| matches!(block.kind, BlockKind::Heading { .. }))
                .map(|block| block.source.start)
                .collect(),
        };
        self.forget_geometry();
        cx.notify();
    }

    /// The page will lay out differently from the last frame, so what was measured of it is of
    /// no use: every block is drawn again, and measured again, on the next frame.
    fn forget_geometry(&self) {
        let blocks = self.geometry.borrow().rows.len();
        self.geometry.borrow_mut().clear(blocks);
    }

    /// What can be done to a block: what it is, a copy of it, where it sits, and taking it away.
    fn deploy_block_menu(&mut self, index: usize, source: Range<usize>, position: gpui::Point<gpui::Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let weak = cx.weak_entity();
        let last = self.blocks(cx).len().saturating_sub(1);
        let mut entries: Vec<ui::MenuEntry> = BLOCK_KINDS
            .into_iter()
            .map(|(label, lead)| {
                let (weak, source) = (weak.clone(), source.clone());
                ui::MenuItem::new(label)
                    .on_select(move |_, cx| {
                        weak.update(cx, |this, cx| this.turn_into(source.clone(), lead, cx)).ok();
                    })
                    .into()
            })
            .collect();
        entries.push(ui::MenuEntry::Separator);
        if self.blocks(cx).get(index).is_some_and(|block| matches!(block.kind, BlockKind::Heading { .. })) {
            let all = weak.clone();
            let shut = !self.folded.is_empty();
            entries.push(
                ui::MenuItem::new(if shut { "Unfold every section" } else { "Fold every section" })
                    .icon(if shut { IconName::ChevronDown } else { IconName::ChevronRight })
                    .on_select(move |_, cx| {
                        all.update(cx, |this, cx| this.fold_all(!shut, cx)).ok();
                    })
                    .into(),
            );
            entries.push(ui::MenuEntry::Separator);
        }
        let above = weak.clone();
        let above_index = index;
        entries.push(
            ui::MenuItem::new("Add block above")
                .icon(IconName::Plus)
                .on_select(move |window, cx| {
                    above.update(cx, |this, cx| this.insert_before(above_index, window, cx)).ok();
                })
                .into(),
        );
        for (label, delta, enabled) in [("Move up", -1isize, index > 0), ("Move down", 1, index < last)] {
            let weak = weak.clone();
            entries.push(
                ui::MenuItem::new(label)
                    .disabled(!enabled)
                    .on_select(move |_, cx| {
                        weak.update(cx, |this, cx| this.move_block(index, delta, cx)).ok();
                    })
                    .into(),
            );
        }
        let (copy, remove) = (weak.clone(), weak);
        let (copy_source, remove_source) = (source.clone(), source);
        entries.push(
            ui::MenuItem::new("Duplicate")
                .icon(IconName::Copy)
                .on_select(move |_, cx| {
                    copy.update(cx, |this, cx| this.duplicate_block(copy_source.clone(), cx)).ok();
                })
                .into(),
        );
        entries.push(ui::MenuEntry::Separator);
        entries.push(
            ui::MenuItem::new("Delete")
                .icon(IconName::Trash)
                .destructive()
                .on_select(move |_, cx| {
                    remove.update(cx, |this, cx| this.delete_block(remove_source.clone(), cx)).ok();
                })
                .into(),
        );
        self.menu = Some(ui::OpenMenu::new("markdown-block-menu", entries, position, gpui::Anchor::TopLeft, window, cx, |this: &mut Self, _| this.menu = None));
        cx.notify();
    }

    fn render_block_edit(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let Some(edit) = &self.editing else { return div().into_any_element() };
        let field = edit.field.clone();
        let bar = field.update(cx, |field, cx| field.format_bar(cx).map(IntoElement::into_any_element));
        // No box over the block and no rule under it: the field is the block, in the type the
        // block is drawn in, so writing in a heading is writing in heading type. The caret is
        // the only sign that this one is open -- anything else reads as a form over the page.
        let look = edit.look.clone();
        let colors = cx.theme().colors.clone();
        div()
            .flex()
            .flex_col()
            .gap(metrics::space_xs())
            .mt(look.top)
            .pl(look.indent)
            .text_size(look.size)
            .line_height(look.leading)
            .font_weight(look.weight)
            .when(look.rule, |this| this.pb(metrics::space()).border_b_1().border_color(colors.border))
            .when(look.boxed, |this| this.px(metrics::space_lg()).py(px(10.)).rounded(metrics::radius_md()).bg(colors.field))
            .when(look.quoted, |this| this.pl(metrics::space_lg()).border_l_2().border_color(colors.border).text_color(colors.muted_foreground))
            .capture_key_down(cx.listener(Self::block_key))
            .children(bar.map(|bar| div().flex().justify_end().child(bar)))
            .child(field.update(cx, |field, cx| field.bare(cx).into_any_element()))
            .into_any_element()
    }
}

impl Render for MarkdownPreview {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // The blocks below are parsed from the buffer as it is now, so nothing drawn from here on
        // needs carrying over an earlier write.
        self.shift = None;
        let blocks = self.blocks(cx);
        let colors = cx.theme().colors.clone();
        let base_dir = self.editor.read(cx).path().parent().map(Path::to_path_buf).unwrap_or_default();
        let mut remote = HashMap::new();
        for block in blocks.iter() {
            if let BlockKind::Image { src, .. } = &block.kind
                && src.starts_with("http")
                && src.contains("://")
            {
                remote.insert(src.clone(), remote_image(src, cx));
            }
        }
        let query = self.query(cx);
        let total: usize = if query.is_empty() { 0 } else { self.match_counts(cx).iter().sum() };
        if let Some(find) = &mut self.find {
            find.current = find.current.min(total.saturating_sub(1));
        }
        let current = self.find.as_ref().map_or(0, |find| find.current);
        // A block to reveal is measured on one frame and scrolled to the top on the next.
        if self.reveal.is_some() {
            if let Some(bounds) = self.reveal_bounds.take() {
                let viewport = self.scroll.bounds();
                let offset = self.scroll.offset();
                let top = (bounds.top() - viewport.top() - offset.y - px(12.)).max(px(0.));
                self.scroll.set_offset(gpui::point(offset.x, -top));
                self.reveal = None;
                self.reveal_frames = 0;
            } else if self.reveal_frames < 3 {
                self.reveal_frames += 1;
                window.request_animation_frame();
            } else {
                self.reveal = None;
                self.reveal_frames = 0;
            }
        }
        let reveal = self.reveal;
        let reveal_bounds = self.reveal_bounds.clone();
        let editing = self.editing.as_ref().map(|edit| edit.anchor.clone());
        let editable = self.editable(cx);
        let owner = cx.entity_id();
        let handlers = self.handlers(base_dir, remote, cx);
        let renderer = Renderer::new("markdown-preview", preview_style(cx))
            .with(handlers)
            .finding((!query.is_empty()).then(|| markdown::Find::new(query.clone(), current)));
        let edit_field = editing.is_some().then(|| self.render_block_edit(cx));
        let find_bar = self.render_find_bar(total, current, &query, cx).map(IntoElement::into_any_element);
        let mut edit_field = edit_field;
        let gap = px(14. * markdown::PREVIEW_FLOW);
        // What the page is showing, in its own coordinates, with a viewport of slack above and
        // below so scrolling runs into blocks that are already drawn. A block measured outside
        // it is left as the space it took: a long document is thousands of blocks, and building
        // every one of them on every frame is what made a README too heavy to scroll.
        let scroll_top = -f32::from(self.scroll.offset().y);
        let viewport = self.scroll.bounds();
        let viewport_top = f32::from(viewport.top());
        let viewport_height = f32::from(viewport.size.height).max(1.);
        let window_top = scroll_top - viewport_height;
        let window_bottom = scroll_top + viewport_height * 2.;
        {
            let mut geometry = self.geometry.borrow_mut();
            if geometry.rows.len() != blocks.len() {
                geometry.clear(blocks.len());
            }
        }
        let measured = |index: usize| self.geometry.borrow().rows.get(index).copied().flatten();
        let rows: Vec<(Option<u8>, usize, AnyElement)> = blocks
            .iter()
            .enumerate()
            .map(|(index, block)| {
                let level = match &block.kind {
                    BlockKind::Heading { level, .. } => Some(*level),
                    _ => None,
                };
                let start = block.source.start;
                // The block being written in is drawn as the field that holds it.
                if editing.as_ref() == Some(&block.source)
                    && let Some(field) = edit_field.take()
                {
                    return (level, start, field);
                }
                // A heading left out is still a heading: the fold below it hangs off the row's
                // level and where it starts, not off the element. The block being revealed is
                // drawn wherever it is, because the scroll to it is measured from the row.
                if reveal != Some(index)
                    && let Some((top, height)) = measured(index)
                    && (top + height < window_top || top > window_bottom)
                {
                    return (level, start, div().h(px(height)).into_any_element());
                }
                let element = renderer.block(block, cx);
                let bounds = reveal_bounds.clone();
                let geometry = self.geometry.clone();
                // Each drawn row says where it sat and how tall it was, so the next frame knows
                // what it can leave out.
                let measure = gpui::canvas(
                    move |area, _, _| {
                        let top = f32::from(area.origin.y) - viewport_top + scroll_top;
                        geometry.borrow_mut().note(index, f32::from(area.size.width), top, f32::from(area.size.height));
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full();
                let handles = editable.then(|| self.render_block_handles(index, block.source.clone(), level.map(|_| start), cx));
                let dropped = block.source.clone();
                // The gutter is part of the row, reaching back into the page's left padding, so
                // the pointer never leaves the block on its way to the handles.
                let row = div()
                    .relative()
                    .group(gpui::SharedString::from(format!("markdown-block-{index}")))
                    .flex()
                    .items_start()
                    .ml(px(-BLOCK_GUTTER))
                    .id(("markdown-block-row", index))
                    .drag_over::<DraggedBlock>(move |style, drag, _, cx| {
                        if editable && drag.owner == owner && drag.index != index { style.bg(cx.theme().colors.primary_soft) } else { style }
                    })
                    .on_drop(cx.listener(move |this, drag: &DraggedBlock, _, cx| {
                        if drag.owner == owner {
                            this.move_block_to(drag.index, index, cx);
                        }
                    }))
                    .when(editable, |row| {
                        let internal = dropped.clone();
                        row.drag_over::<ui::DraggedEntry>(|style, _, _, cx| style.bg(cx.theme().colors.primary_soft))
                            .on_drop(cx.listener(move |this, drag: &ui::DraggedEntry, _, cx| this.drop_paths(Some(internal.clone()), &drag.external_paths(), cx)))
                            .drag_over::<gpui::ExternalPaths>(|style, _, _, cx| style.bg(cx.theme().colors.primary_soft))
                            .on_drop(cx.listener(move |this, paths: &gpui::ExternalPaths, _, cx| this.drop_paths(Some(dropped.clone()), paths, cx)))
                    })
                    .children(handles)
                    .child(div().flex_1().min_w_0().child(element))
                    .child(measure)
                    .when(reveal == Some(index), |this| {
                        this.child(gpui::canvas(move |area, _, _| bounds.set(Some(area)), |_, _, _, _| {}).absolute().size_full())
                    })
                    .into_any_element();
                (level, start, row)
            })
            .collect();
        // What a heading folds is what follows it until the next heading of its own level or
        // above -- one section of the document, opening with the motion every section has.
        // Nothing is folded while Find is running: a match the page is hiding is a match that
        // cannot be found.
        let folded = if query.is_empty() { self.folded.clone() } else { HashSet::new() };
        let mut rows = rows.into_iter().peekable();
        let gathered = fold_headings(&mut rows, 0, &folded, gap, window, cx);
        let page = Self::page_column()
            .gap(gap)
            .min_h_full()
            .py(px(20.))
            .children(gathered)
            // A block opened past the last one (an empty document, a new paragraph) draws there.
            .children(edit_field)
            // An empty document is still a page to write on: it says so, and clicking anywhere
            // below the last block starts a paragraph there.
            .when(blocks.is_empty() && editable && editing.is_none(), |this| {
                this.child(
                    div()
                        .id("markdown-empty")
                        .cursor_text()
                        .text_color(colors.subtle_foreground)
                        .child("Write, or press / for blocks")
                        .on_click(cx.listener(|this, _, window, cx| this.append_block(window, cx))),
                )
            })
            .when(editable, |this| {
                this.child(
                    div()
                        .id("markdown-append")
                        .flex_1()
                        .min_h(px(80.))
                        .cursor_text()
                        .drag_over::<gpui::ExternalPaths>(|style, _, _, cx| style.bg(cx.theme().colors.primary_soft))
                        .on_drop(cx.listener(|this, paths: &gpui::ExternalPaths, _, cx| this.drop_paths(None, paths, cx)))
                        .drag_over::<ui::DraggedEntry>(|style, _, _, cx| style.bg(cx.theme().colors.primary_soft))
                        .on_drop(cx.listener(|this, drag: &ui::DraggedEntry, _, cx| this.drop_paths(None, &drag.external_paths(), cx)))
                        .on_click(cx.listener(|this, _, window, cx| this.append_block(window, cx))),
                )
            });
        div()
            .id("markdown-preview-root")
            .relative()
            .size_full()
            .key_context("MarkdownPreview")
            .capture_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                let key = &event.keystroke;
                if key.key == "z" && (key.modifiers.platform || key.modifiers.control) && !key.modifiers.alt && this.find.is_none() && this.editable(cx) {
                    cx.stop_propagation();
                    this.commit_edit(cx);
                    this.editor.update(cx, |editor, cx| editor.update_document(cx, |doc| {
                        if key.modifiers.shift { doc.redo(); } else { doc.undo(); }
                    }));
                    this.cache = None;
                    this.folded.clear();
                    window.focus(&this.focus_handle, cx);
                    cx.notify();
                }
            }))
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(|this, _: &crate::Find, window, cx| this.open_find(window, cx)))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" && this.find.is_some() {
                    this.close_find(window, cx);
                    cx.stop_propagation();
                }
            }))
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    if !this.focus_handle.contains_focused(window, cx) && this.editing.is_none() {
                        window.focus(&this.focus_handle, cx);
                    }
                }),
            )
            .child(
                div()
                    .id("markdown-preview")
                    .size_full()
                    .overflow_y_scroll()
                    .card_fill(cx)
                    .text_color(colors.foreground)
                    .font_family(typography::ui_font())
                    .text_size(px(14.))
                    .line_height(relative(markdown::PREVIEW_LEADING))
                    .child(page)
                    .scrollbar_with(&self.scroll),
            )
            .children(find_bar)
            .children(self.menu.as_ref().map(|menu| menu.render()))
    }
}

impl gpui::Focusable for MarkdownPreview {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

/// A range taken from the blocks last drawn, carried over a write made since: `shift` is where
/// that write ended, in those blocks' coordinates, and how many bytes it added or removed.
fn moved(shift: Option<(usize, isize)>, range: Range<usize>) -> Range<usize> {
    match shift {
        Some((at, difference)) if range.start >= at => range.start.saturating_add_signed(difference)..range.end.saturating_add_signed(difference),
        _ => range,
    }
}

/// The `[ ]` inside a task marker's source, and what ticking or clearing it writes there. The
/// marker a parser reports is `[ ]` or `[x]`, sometimes with the space after it.
fn task_box(text: &str, source: Range<usize>, checked: bool) -> Option<(Range<usize>, &'static str)> {
    if source.end > text.len() {
        return None;
    }
    let marker = text.get(source.clone())?;
    let open = marker.find('[')?;
    let close = marker[open..].find(']').map(|at| open + at)?;
    Some((source.start + open..source.start + close + 1, if checked { "[x]" } else { "[ ]" }))
}

/// What committing a field writes over its block, or nothing when it is as it opened. Newlines at
/// either end are dropped: a block opens without them (`block_text`), so blank lines typed there
/// would land in the file but never show in the field again.
fn block_write(lead: &str, prefix: &str, tail: &str, original: &str, typed: String) -> Option<String> {
    let typed = typed.trim_matches('\n');
    // The marker the field is not showing is part of what was written: a paragraph the `## ` was
    // taken out in front of is a changed block even when its words are the ones it opened with.
    let whole = format!("{prefix}{typed}");
    if whole == original {
        return None;
    }
    // A block written out of is a block gone, marker and all: emptying a heading does not leave
    // its `## ` behind.
    if typed.is_empty() {
        return Some(String::new());
    }
    Some(format!("{lead}{whole}{tail}"))
}

/// The marker a block of one line is opened without: a heading's hashes or a quote's bar, which
/// the field draws as type rather than as text. A block of several lines keeps its markers --
/// in a list of three, the bullets are the list.
fn hidden_prefix(block: &str) -> &str {
    if block.contains('\n') {
        return "";
    }
    let hashes = block.bytes().take_while(|byte| *byte == b'#').count();
    if (1..=6).contains(&hashes) && block[hashes..].starts_with(' ') {
        return &block[..hashes + 1];
    }
    // A callout's `> [!NOTE]` says which callout it is: that stays in the field.
    if let Some(rest) = block.strip_prefix("> ")
        && !rest.starts_with("[!")
    {
        return &block[..2];
    }
    ""
}

// The newlines that end the file belong to the file, not to its last block: a block appended
// goes in before them and an emptied last block leaves them, so the two undo each other.

/// Where a block appended past the last one goes, and the blank line it needs before it.
fn append_point(text: &str) -> (usize, &'static str) {
    let content_end = text.trim_end_matches('\n').len();
    (content_end, if content_end == 0 { "" } else { "\n\n" })
}

/// What emptying a block removes: the block with the blank lines that set it apart, the ones
/// after it or, for the last block, the ones before it.
fn removal(text: &str, source: Range<usize>) -> Range<usize> {
    let bytes = text.as_bytes();
    let mut end = source.end.min(text.len());
    while end < text.len() && bytes[end] == b'\n' {
        end += 1;
    }
    if end < text.len() {
        return source.start..end;
    }
    let mut start = source.start.min(source.end);
    while start > 0 && bytes[start - 1] == b'\n' {
        start -= 1;
    }
    start..source.end.min(text.len())
}

/// What the page moves and takes away in one piece: a block, or -- for a heading whose section
/// is shut -- the heading with everything it is covering. A section the page is drawing as one
/// thing moves and goes as one thing.
fn units(blocks: &[Block], folded: &HashSet<usize>) -> Vec<Range<usize>> {
    let mut out: Vec<Range<usize>> = Vec::new();
    let mut index = 0;
    while index < blocks.len() {
        let mut end = index + 1;
        if let BlockKind::Heading { level, .. } = &blocks[index].kind
            && folded.contains(&blocks[index].source.start)
        {
            while blocks.get(end).is_some_and(|next| !matches!(&next.kind, BlockKind::Heading { level: under, .. } if under <= level)) {
                end += 1;
            }
        }
        out.push(index..end);
        index = end;
    }
    out
}

/// What a pasted image is saved as.
fn image_extension(format: gpui::ImageFormat) -> &'static str {
    match format {
        gpui::ImageFormat::Jpeg => "jpg",
        gpui::ImageFormat::Webp => "webp",
        gpui::ImageFormat::Gif => "gif",
        gpui::ImageFormat::Svg => "svg",
        gpui::ImageFormat::Bmp => "bmp",
        gpui::ImageFormat::Tiff => "tiff",
        _ => "png",
    }
}

/// A dropped file as markdown: an image as an image, anything else as a link, written relative
/// to the document when it sits beside it.
fn image_or_link(path: &Path, base: &Path) -> String {
    let shown = path.file_stem().map(|name| name.to_string_lossy().to_string()).unwrap_or_default();
    let target = path.strip_prefix(base).unwrap_or(path).to_string_lossy().replace(' ', "%20");
    match ui::image_kinds::is_image(path) {
        true => format!("![{shown}]({target})"),
        false => format!("[{shown}]({target})"),
    }
}

/// Writes `text` into an open field and puts the caret at `caret`.
fn set_field_text(field: &Entity<MarkdownField>, text: String, caret: usize, window: &mut Window, cx: &mut App) {
    field.update(cx, |field, cx| {
        field.area().update(cx, |area, cx| {
            let caret = caret.min(text.len());
            area.set_text(text, cx);
            area.select_range(caret..caret, cx);
            area.focus(window, cx);
        });
    });
}

/// Gathers what each heading folds: the rows after it until the next heading of its own level
/// or above, under the one disclosure motion every section in the app opens with.
fn fold_headings(
    rows: &mut std::iter::Peekable<std::vec::IntoIter<(Option<u8>, usize, AnyElement)>>,
    under: u8,
    folded: &HashSet<usize>,
    gap: gpui::Pixels,
    window: &mut Window,
    cx: &mut App,
) -> Vec<AnyElement> {
    let mut out = Vec::new();
    while let Some((level, _, _)) = rows.peek() {
        if under > 0 && level.is_some_and(|level| level <= under) {
            break;
        }
        let Some((level, start, element)) = rows.next() else { break };
        out.push(element);
        let Some(level) = level else { continue };
        let amount = ui::disclosure_frame(("markdown-heading", start), !folded.contains(&start), window, cx);
        // The rows under it are taken whether or not they are drawn: a shut section still ends
        // where it ends.
        let body = fold_headings(rows, level, folded, gap, window, cx);
        if amount > 0. {
            let body = div().flex().flex_col().gap(gap).children(body);
            out.extend(ui::disclosure_body(("markdown-heading", start), amount, body, window, cx));
        }
    }
    out
}

/// The cell after (or before) `at` in a pipe table: just past the bar that opens it.
fn next_cell(text: &str, at: usize, back: bool) -> Option<usize> {
    let at = at.min(text.len());
    let start = match back {
        false => at + text[at..].find('|')? + 1,
        // Two bars back: past the one that opens the cell the caret is in, then past the one
        // before it.
        true => text[..text[..at].rfind('|')?].rfind('|')? + 1,
    };
    Some(start + usize::from(text[start..].starts_with(' ')))
}

fn shift_lines(text: &str, selection: Range<usize>, outdent: bool) -> (Range<usize>, String) {
    let start = line_at(text, selection.start).start;
    let end = if selection.end > start && text[..selection.end].ends_with('\n') {
        selection.end - 1
    } else {
        line_at(text, selection.end).end
    };
    let replacement = text[start..end].split('\n').map(|line| {
        if line.starts_with("```") {
            line.to_owned()
        } else if outdent {
            line.strip_prefix("  ").or_else(|| line.strip_prefix([' ', '\t'])).unwrap_or(line).to_owned()
        } else {
            format!("  {line}")
        }
    }).collect::<Vec<_>>().join("\n");
    (start..end, replacement)
}

/// The line `at` falls on, without its newline.
fn line_at(text: &str, at: usize) -> Range<usize> {
    let at = at.min(text.len());
    let start = text[..at].rfind('\n').map_or(0, |end| end + 1);
    let end = text[at..].find('\n').map_or(text.len(), |end| at + end);
    start..end
}

/// The marker a list line is written with, as the line after it would open, and whether this one
/// was left empty. `None` for a line that is not a list item: Enter there is Enter.
fn list_marker(line: &str) -> Option<(String, bool)> {
    let indent = &line[..line.len() - line.trim_start().len()];
    let rest = line.trim_start();
    for bullet in ["- ", "* ", "+ ", "> "] {
        if let Some(body) = rest.strip_prefix(bullet) {
            // A task box carries on as an unticked one, however this line was ticked.
            if let Some(task) = body.strip_prefix("[ ] ").or_else(|| body.strip_prefix("[x] ")).or_else(|| body.strip_prefix("[X] ")) {
                return Some((format!("{indent}{bullet}[ ] "), task.trim().is_empty()));
            }
            return Some((format!("{indent}{bullet}"), body.trim().is_empty()));
        }
    }
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    // A list number is nine digits at most, the same as the parser reads: past that the line is
    // a sentence that opens with a figure.
    if digits.is_empty() || digits.len() > 9 {
        return None;
    }
    let after = &rest[digits.len()..];
    let dot = [". ", ") "].into_iter().find(|dot| after.starts_with(*dot))?;
    let body = &after[dot.len()..];
    let number = digits.parse::<usize>().ok()?;
    Some((format!("{indent}{}{dot}", number + 1), body.trim().is_empty()))
}

/// The markers a block can be turned into, in the order the handle's menu offers them.
/// A block being dragged by its grip, to drop on the block it should sit at.
#[derive(Clone, Copy)]
struct DraggedBlock { owner: gpui::EntityId, index: usize }

impl Render for DraggedBlock {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        ui::drag_preview("Move block", Some(ui::IconName::GripVertical), cx)
    }
}

/// The room the block handles sit in, to the left of every block.
const BLOCK_GUTTER: f32 = 70.;

const BLOCK_KINDS: [(&str, &str); 9] = [
    ("Text", ""),
    ("Heading 1", "# "),
    ("Heading 2", "## "),
    ("Heading 3", "### "),
    ("Bulleted list", "- "),
    ("Numbered list", "1. "),
    ("To-do", "- [ ] "),
    ("Quote", "> "),
    ("Code", "```\n"),
];

/// `block` with its leading marker swapped for `lead`. Every line is retyped, so a list stays a
/// list of the same length when it becomes a quote and back.
fn retype(block: &str, lead: &str) -> String {
    // Code fences are the one marker that wraps rather than leads, so they come off first and go
    // back on last.
    let unfenced = block.trim_start_matches("```").trim_start_matches('\n').trim_end_matches("```").trim_end_matches('\n');
    let fenced = unfenced.len() != block.len();
    if lead == "```\n" {
        return format!("```\n{}\n```", if fenced { unfenced.to_string() } else { strip_lead(block) });
    }
    let stripped = if fenced { unfenced.to_string() } else { strip_lead(block) };
    if lead.is_empty() {
        return stripped;
    }
    stripped
        .lines()
        .enumerate()
        .map(|(index, line)| match lead {
            // A numbered list counts; the others repeat their marker.
            "1. " => format!("{}. {line}", index + 1),
            lead => format!("{lead}{line}"),
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// `block` without whatever markers lead its lines.
fn strip_lead(block: &str) -> String {
    block
        .lines()
        .map(|line| {
            let line = line.trim_start_matches(|char: char| char == '#' || char == '>').trim_start();
            let line = line.strip_prefix("- [ ] ").or_else(|| line.strip_prefix("- [x] ")).unwrap_or(line);
            let line = line.strip_prefix("- ").or_else(|| line.strip_prefix("* ")).unwrap_or(line);
            match line.split_once(". ") {
                Some((number, rest)) if !number.is_empty() && number.chars().all(|char| char.is_ascii_digit()) => rest,
                _ => line,
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// The markdown a block opens for writing: its source without the blank line after it.
fn block_text(text: &str, source: Range<usize>) -> Range<usize> {
    let source = source.start.min(text.len())..source.end.min(text.len());
    let trimmed = text[source.clone()].trim_end_matches('\n');
    source.start..source.start + trimmed.len()
}

/// Where the preview is drawn for a markdown file's editor.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PreviewMode {
    /// In place of the text: what a markdown file opens as.
    #[default]
    Full,
    /// Beside the text, following it as it is typed.
    Split,
}

/// The preview shown inside the editor pane.
pub(crate) struct PreviewPane {
    pub preview: Entity<MarkdownPreview>,
    pub mode: PreviewMode,
}

/// The file a relative link in the preview points at (`resolvePath`): beside the document, or
/// from the project's root for a link starting with `/`; `name.md` when `name` is missing.
fn resolve_link(url: &str, base: &std::path::Path, root: Option<&std::path::Path>) -> Option<std::path::PathBuf> {
    let href = url.split(['#', '?']).next().unwrap_or_default();
    if href.is_empty() {
        return None;
    }
    let decoded = href.replace("%20", " ");
    let target = match decoded.strip_prefix('/') {
        Some(rooted) => root.map_or_else(|| std::path::PathBuf::from(&decoded), |root| root.join(rooted)),
        None => base.join(&decoded),
    };
    if target.exists() {
        return Some(target);
    }
    let with_md = if decoded.ends_with(".md") { target } else { std::path::PathBuf::from(format!("{}.md", target.display())) };
    with_md.exists().then_some(with_md)
}

impl Editor {
    /// A preview of this editor's buffer, for the workbench to open beside it (in a tab).
    pub fn markdown_preview(&self, cx: &mut Context<Self>) -> Entity<MarkdownPreview> {
        let editor = cx.entity();
        cx.new(|cx| MarkdownPreview::new(editor, cx))
    }

    /// Whether the file is markdown (the preview action applies).
    pub fn is_markdown(&self) -> bool {
        self.document.syntax.language.name == "Markdown"
    }

    /// Whether the rendered document is what the pane shows.
    pub fn previewing(&self) -> bool {
        self.preview.as_ref().is_some_and(|pane| pane.mode == PreviewMode::Full)
    }

    pub(crate) fn open_preview_pane(&mut self, mode: PreviewMode, cx: &mut Context<Self>) {
        let preview = self.markdown_preview(cx);
        self.preview = Some(PreviewPane { preview, mode });
        cx.notify();
    }

    /// Swaps the rendered document for the markdown it was written as, and back, in every
    /// markdown file: the choice is the `markdownPreview` setting.
    pub fn toggle_markdown_source(&mut self, cx: &mut Context<Self>) {
        if !self.is_markdown() || self.always_rendered {
            return;
        }
        let preview = !self.previewing();
        // This file may differ from the setting (Go to Line stepped out of the preview), so it
        // switches itself rather than waiting for a setting that might not change.
        self.show_markdown_as_preview(preview, cx);
        settings::update(cx, |settings| settings.markdown_preview = preview);
    }

    /// Shows the rendered document whatever the `markdownPreview` setting says, for a pane that
    /// is a reference rather than a file being worked on -- a skill's instructions, say. The
    /// setting is the editor's own choice; a view that only ever reads the document must not
    /// turn into source because the user once pressed the toggle in a file somewhere else.
    pub fn show_markdown_rendered(&mut self, cx: &mut Context<Self>) {
        self.always_rendered = true;
        if self.is_markdown() && !self.previewing() && self.preview.is_none() {
            self.open_preview_pane(PreviewMode::Full, cx);
        }
    }

    /// Shows the rendered document or the source; a preview beside the text stays.
    pub(crate) fn show_markdown_as_preview(&mut self, preview: bool, cx: &mut Context<Self>) {
        if !self.is_markdown() || self.always_rendered || self.preview.as_ref().is_some_and(|pane| pane.mode == PreviewMode::Split) {
            return;
        }
        match (preview, self.previewing()) {
            (true, false) => self.open_preview_pane(PreviewMode::Full, cx),
            (false, true) => self.preview = None,
            _ => {}
        }
        cx.notify();
    }

    /// Shows or hides the rendered markdown to the right of the text. From the full document it
    /// opens the text beside it, rather than closing what the file opened as.
    pub(crate) fn toggle_markdown_preview(&mut self, _: &crate::ToggleMarkdownPreview, _: &mut Window, cx: &mut Context<Self>) {
        let showing = self.preview.take().map(|pane| pane.mode);
        if showing != Some(PreviewMode::Split) && self.is_markdown() {
            self.open_preview_pane(PreviewMode::Split, cx);
        }
        cx.notify();
    }

    /// The preview beside the text, when it is shown that way.
    pub(crate) fn render_preview_pane(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let pane = self.preview.as_ref().filter(|pane| pane.mode == PreviewMode::Split)?;
        Some(div().flex_none().w(relative(0.5)).h_full().border_l_1().border_color(cx.theme().colors.divider).child(pane.preview.clone()).into_any_element())
    }

    /// The preview in place of the text, when the file opened as a document.
    pub(crate) fn render_full_preview(&self) -> Option<AnyElement> {
        let pane = self.preview.as_ref().filter(|pane| pane.mode == PreviewMode::Full)?;
        Some(div().flex().flex_1().min_h_0().size_full().child(pane.preview.clone()).into_any_element())
    }
}

/// Rendered markdown without the preview's page: notebook cells and outputs.
pub(crate) fn markdown_element(markdown: &str, base_dir: PathBuf, cx: &gpui::App) -> AnyElement {
    let images_dir = base_dir;
    let handlers = Handlers {
        code_runs: Some(code_highlighter(cx)),
        image: Some(Rc::new(move |url: &str| (!url.contains("://")).then(|| ImageSource::from(images_dir.join(url))))),
        ..Handlers::default()
    };
    let blocks = markdown::parse(markdown);
    Renderer::new("markdown-cell", preview_style(cx)).with(handlers).document(&blocks, cx)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ticking_a_task_rewrites_the_box_it_was_drawn_from() {
        let text = "- [ ] todo\n- [x] done\n";
        let blocks = markdown::parse(text);
        let BlockKind::List { items, .. } = &blocks[0].kind else { panic!("{blocks:?}") };
        let first = items[0].check_source.clone().unwrap();
        assert_eq!(task_box(text, first.clone(), true), Some((2..5, "[x]")));
        assert_eq!(&text[2..5], "[ ]");
        let second = items[1].check_source.clone().unwrap();
        assert_eq!(task_box(text, second, false), Some((13..16, "[ ]")));
        assert_eq!(task_box(text, 100..200, true), None, "a stale range writes nothing");
    }

    #[test]
    fn shift_only_selected_lines_and_preserve_fences() {
        let text = "- bir\n- üç\n- son";
        let (range, shifted) = shift_lines(text, 1..text.find("- son").unwrap(), false);
        assert_eq!(&text[range], "- bir\n- üç");
        assert_eq!(shifted, "  - bir\n  - üç");
        assert_eq!(shift_lines(&shifted, 0..shifted.len(), true).1, "- bir\n- üç");
        assert_eq!(shift_lines("```\na\n```", 0..9, false).1, "```\n  a\n```");
    }

    #[test]
    fn a_block_opens_without_the_blank_line_after_it() {
        let text = "# Title\n\nA paragraph.\n\n- one\n- two\n";
        let blocks = markdown::parse(text);
        let opened = |index: usize| text[block_text(text, blocks[index].source.clone())].to_string();
        assert_eq!(opened(0), "# Title");
        assert_eq!(opened(1), "A paragraph.");
        assert_eq!(opened(2), "- one\n- two");
    }

    #[test]
    fn a_block_appended_and_left_empty_writes_nothing() {
        assert_eq!(block_write("\n", "", "", "", String::new()), None);
        assert_eq!(block_write("\n", "", "", "", "More.".into()).as_deref(), Some("\nMore."));
        assert_eq!(block_write("", "", "", "A paragraph.", "A paragraph.".into()), None);
    }

    #[test]
    fn blank_lines_typed_at_a_blocks_edges_are_not_written() {
        assert_eq!(block_write("", "", "", "A paragraph.", "A paragraph.\n\n".into()), None);
        assert_eq!(block_write("", "", "", "A paragraph.", "\nA paragraph.".into()), None);
        assert_eq!(block_write("\n", "", "", "", "\n".into()), None);
        assert_eq!(block_write("", "", "", "One.", "One.\n\nTwo.\n".into()).as_deref(), Some("One.\n\nTwo."));
        assert_eq!(block_write("", "", "", "```\ncode\n```", "```\ncode\n\n```".into()).as_deref(), Some("```\ncode\n\n```"));
        // A block inserted at the top carries the blank line after it, having nothing in front
        // of it to carry one before.
        assert_eq!(block_write("", "", "\n\n", "", "First.".into()).as_deref(), Some("First.\n\n"));
    }

    #[test]
    fn an_emptied_block_takes_its_blank_lines_with_it() {
        let emptied = |text: &str, index: usize| {
            let blocks = markdown::parse(text);
            let range = removal(text, block_text(text, blocks[index].source.clone()));
            let mut text = text.to_string();
            text.replace_range(range, "");
            text
        };
        let text = "# Title\n\nA paragraph.\n\n- one\n- two\n";
        assert_eq!(emptied(text, 0), "A paragraph.\n\n- one\n- two\n");
        assert_eq!(emptied(text, 1), "# Title\n\n- one\n- two\n");
        assert_eq!(emptied(text, 2), "# Title\n\nA paragraph.\n");
        assert_eq!(emptied("One.\n\nTwo.", 1), "One.");
        assert_eq!(emptied("Only.\n", 0), "\n");
    }

    #[test]
    fn a_block_appended_then_emptied_leaves_the_file_as_it_was() {
        for original in ["A\n\n", "A\n", "A", "", "\n"] {
            let (at, lead) = append_point(original);
            let mut text = original.to_string();
            text.insert_str(at, &format!("{lead}More."));
            let source = at + lead.len()..at + lead.len() + "More.".len();
            assert_eq!(markdown::parse(&text).last().map(|block| block_text(&text, block.source.clone())), Some(source.clone()), "{original:?}");
            text.replace_range(removal(&text, source), "");
            assert_eq!(text, original, "{original:?}");
        }
    }

    #[test]
    fn a_click_against_the_last_frame_is_carried_over_a_write_since() {
        let shrank = Some((20, -6));
        assert_eq!(moved(shrank, 30..40), 24..34, "a block after the write moves back by what it lost");
        assert_eq!(moved(shrank, 5..10), 5..10, "a block before it stays where it was");
        assert_eq!(moved(Some((20, 4)), 30..40), 34..44, "and forward by what a longer one added");
        assert_eq!(moved(None, 30..40), 30..40, "nothing was written since the blocks were drawn");
    }

    #[test]
    fn a_block_keeps_its_words_when_it_is_turned_into_another_kind() {
        assert_eq!(retype("Ship it", "# "), "# Ship it");
        assert_eq!(retype("# Ship it", "> "), "> Ship it");
        // A list counts itself, and every line keeps its marker.
        assert_eq!(retype("- one\n- two", "1. "), "1. one\n2. two");
        assert_eq!(retype("1. one\n2. two", "- "), "- one\n- two");
        assert_eq!(retype("- [x] done", ""), "done");
        assert_eq!(retype("## Heading", "```\n"), "```\nHeading\n```");
        // Turning a code block back into text takes its fences off.
        assert_eq!(retype("```\nlet x = 1;\n```", ""), "let x = 1;");
    }

    #[test]
    fn a_block_moved_keeps_the_ones_it_passed() {
        // What `move_block_to` writes over the span the two blocks bound: the blocks between
        // them, in the new order.
        let reorder = |blocks: &[&str], from: usize, to: usize| {
            let (first, last) = (from.min(to), from.max(to));
            let mut moved: Vec<String> = blocks[first..=last].iter().map(|block| block.to_string()).collect();
            let block = moved.remove(from - first);
            moved.insert(to - first, block);
            moved.join("\n\n")
        };
        assert_eq!(reorder(&["a", "b", "c"], 2, 0), "c\n\na\n\nb");
        assert_eq!(reorder(&["a", "b", "c"], 0, 2), "b\n\nc\n\na");
        assert_eq!(reorder(&["a", "b", "c", "d"], 1, 2), "c\n\nb");
    }

    #[test]
    fn a_list_line_says_what_the_line_after_it_opens_with() {
        assert_eq!(list_marker("- a"), Some(("- ".to_string(), false)));
        assert_eq!(list_marker("  * "), Some(("  * ".to_string(), true)));
        assert_eq!(list_marker("3. third"), Some(("4. ".to_string(), false)));
        assert_eq!(list_marker("- [x] done"), Some(("- [ ] ".to_string(), false)));
        assert_eq!(list_marker("> quoted"), Some(("> ".to_string(), false)));
        assert_eq!(list_marker("just a sentence"), None);
        // Nine digits is as long as a list number goes; past that it is a sentence.
        assert_eq!(list_marker("1234567890. not a list"), None);
    }

    #[test]
    fn a_caret_lands_where_the_word_was_written_however_it_was_marked_up() {
        let source = "Hello **bold** world";
        let blocks = markdown::parse(source);
        let markdown::BlockKind::Paragraph(inline) = &blocks[0].kind else { panic!("not a paragraph") };
        assert_eq!(inline.text, "Hello bold world");
        // The drawn text has lost the `**`, so the same word is further along in the source.
        assert_eq!(inline.source_at(0), Some(0));
        assert_eq!(inline.source_at(6), Some(8));
        assert_eq!(inline.source_at(11), Some(15));
    }

    #[test]
    fn a_shut_section_moves_and_goes_as_one_thing() {
        let source = "# One\n\nunder one\n\n## Two\n\nunder two\n\n# Three\n\nlast";
        let blocks = markdown::parse(source);
        // Nothing folded: every block stands on its own.
        assert_eq!(units(&blocks, &HashSet::new()), vec![0..1, 1..2, 2..3, 3..4, 4..5, 5..6]);
        // `# One` shut takes its paragraph, the `## Two` under it and that one's paragraph --
        // everything up to the next heading of its own level.
        let folded = HashSet::from([blocks[0].source.start]);
        assert_eq!(units(&blocks, &folded), vec![0..4, 4..5, 5..6]);
        // `## Two` shut stops at `# Three`, which is above it.
        let folded = HashSet::from([blocks[2].source.start]);
        assert_eq!(units(&blocks, &folded), vec![0..1, 1..2, 2..4, 4..5, 5..6]);
    }

    #[test]
    fn tab_walks_a_table_cell_by_cell() {
        let row = "| one | two | three |";
        // From the first cell's text to the second's, past the bar and the space after it.
        assert_eq!(next_cell(row, 2, false), Some(8));
        assert_eq!(next_cell(row, 8, false), Some(14));
        assert_eq!(next_cell(row, 14, true), Some(8));
        assert_eq!(next_cell(row, 2, true), None);
    }

    #[test]
    fn a_block_of_one_line_hides_the_marker_it_is_drawn_from() {
        assert_eq!(hidden_prefix("## Title"), "## ");
        assert_eq!(hidden_prefix("> said"), "> ");
        // Several lines keep their markers: in a list of three, the bullets are the list.
        assert_eq!(hidden_prefix("- one\n- two"), "");
        // A callout says which callout it is; that is not noise.
        assert_eq!(hidden_prefix("> [!NOTE] careful"), "");
        assert_eq!(hidden_prefix("#hashtag"), "");
        assert_eq!(hidden_prefix("A paragraph."), "");
        // The marker goes back on with what was written, and goes away with it.
        assert_eq!(block_write("", "## ", "", "## Title", "Title".into()), None);
        assert_eq!(block_write("", "## ", "", "## Title", "Renamed".into()).as_deref(), Some("## Renamed"));
        assert_eq!(block_write("", "## ", "", "## Title", String::new()).as_deref(), Some(""));
        // The marker typed into a paragraph is the change, whatever the words did.
        assert_eq!(block_write("", "## ", "", "Title", "Title".into()).as_deref(), Some("## Title"));
    }

    #[test]
    fn a_dropped_file_is_written_as_what_it_is() {
        let base = Path::new("/docs");
        assert_eq!(image_or_link(Path::new("/docs/shot.PNG"), base), "![shot](shot.PNG)");
        assert_eq!(image_or_link(Path::new("/docs/notes/plan.md"), base), "[plan](notes/plan.md)");
        // A file from outside the document's folder keeps its whole path, spaces and all.
        assert_eq!(image_or_link(Path::new("/other/my file.pdf"), base), "[my file](/other/my%20file.pdf)");
    }

    #[test]
    fn links_resolve_beside_the_document_or_from_the_root() {
        let dir = tempfile::tempdir().unwrap();
        let docs = dir.path().join("docs");
        std::fs::create_dir_all(&docs).unwrap();
        std::fs::write(docs.join("guide.md"), "").unwrap();
        std::fs::write(dir.path().join("README.md"), "").unwrap();
        assert_eq!(resolve_link("guide.md#setup", &docs, None), Some(docs.join("guide.md")));
        assert_eq!(resolve_link("guide", &docs, None), Some(docs.join("guide.md")), "the .md fallback");
        assert_eq!(resolve_link("/README.md", &docs, Some(dir.path())), Some(dir.path().join("README.md")));
        assert_eq!(resolve_link("missing.md", &docs, None), None);
        assert_eq!(resolve_link("#top", &docs, None), None);
    }
}
