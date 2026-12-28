//! Text selected across the transcript with the mouse, the way the browser gives it to Athas.
//!
//! GPUI draws messages as plain text elements, and those carry no selection of their own: the
//! session keeps one selection over the whole transcript instead, and every run of text it
//! draws colours the bytes the selection covers and moves the selection as the mouse drags
//! across it. The diff view does the same over its lines (`git_diff::selection`).

use std::{
    cell::RefCell,
    collections::BTreeMap,
    ops::Range,
};

use gpui::{Context, Div, HighlightStyle, Hsla, KeyBinding, MouseButton, MouseDownEvent, MouseMoveEvent, Pixels, Point, SharedString, TextLayout, actions, prelude::*};

use ui::{Granularity, text_selection::unit_range};

use crate::session_view::SessionView;

actions!(agent, [CopyTranscriptSelection]);

pub(crate) fn bind_keys(cx: &mut gpui::App) {
    let mac = cfg!(target_os = "macos") || (cfg!(target_family = "wasm") && cx.platform_info().os == gpui::OperatingSystem::Mac);
    let copy = if mac { "cmd-c" } else { "ctrl-c" };
    cx.bind_keys([KeyBinding::new(copy, CopyTranscriptSelection, Some("AgentSession"))]);
}

/// Where a run of selectable text sits in the transcript: the entry it belongs to, then its
/// place inside that entry, deepest last. Paths sort in reading order, so a run knows whether
/// it falls between the selection's ends without asking anyone what else is drawn.
#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SpanPath(Vec<u32>);

impl SpanPath {
    /// The root of an entry's runs.
    pub fn entry(index: usize) -> Self {
        Self(vec![index as u32])
    }

    /// The `part`th run (or group of runs) inside this one.
    pub fn child(&self, part: usize) -> Self {
        let mut path = self.0.clone();
        path.push(part as u32);
        Self(path)
    }

    pub fn same_panel(&self, other: &Self) -> bool {
        (self.entry_index() == u32::MAX as usize) == (other.entry_index() == u32::MAX as usize)
    }

    fn entry_index(&self) -> usize {
        self.0.first().copied().unwrap_or_default() as usize
    }
}

/// Element ids are built from paths, which are unique within a transcript.
impl std::fmt::Display for SpanPath {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        for (index, part) in self.0.iter().enumerate() {
            if index > 0 {
                formatter.write_str("-")?;
            }
            write!(formatter, "{part}")?;
        }
        Ok(())
    }
}

/// A place in the transcript's text: a run and a byte offset in it.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct TextPoint {
    pub span: SpanPath,
    pub offset: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextSelection {
    pub anchor: TextPoint,
    pub head: TextPoint,
    /// Whether the mouse is still down.
    pub selecting: bool,
    /// For a double or triple click, what it selects by and the unit it first took: the drag
    /// after it keeps that unit and grows by whole words or runs.
    pub unit: Option<(Granularity, TextPoint, TextPoint)>,
}

impl TextSelection {
    pub fn at(point: TextPoint) -> Self {
        Self { anchor: point.clone(), head: point, selecting: true, unit: None }
    }

    /// The `range` of the run at `span`, taken whole by a double or triple click.
    pub fn units(span: &SpanPath, range: Range<usize>, granularity: Granularity) -> Self {
        let start = TextPoint { span: span.clone(), offset: range.start };
        let end = TextPoint { span: span.clone(), offset: range.end };
        Self { anchor: start.clone(), head: end.clone(), selecting: true, unit: Some((granularity, start, end)) }
    }

    /// Moves the head to `point`; after a double or triple click, to the edge of the unit there,
    /// keeping the first unit selected.
    pub fn drag_to(&mut self, point: TextPoint, drawn: &DrawnRuns) {
        if !self.anchor.span.same_panel(&point.span) { return; }
        let Some((granularity, start, end)) = self.unit.clone() else {
            self.head = point;
            return;
        };
        let range = unit_at(drawn, &point.span, point.offset, granularity).unwrap_or(point.offset..point.offset);
        let here_start = TextPoint { span: point.span.clone(), offset: range.start };
        let here_end = TextPoint { span: point.span, offset: range.end };
        if here_start < start {
            self.anchor = end;
            self.head = here_start;
        } else {
            self.anchor = start;
            self.head = here_end.max(end);
        }
    }

    fn ordered(&self) -> (&TextPoint, &TextPoint) {
        if self.anchor <= self.head { (&self.anchor, &self.head) } else { (&self.head, &self.anchor) }
    }

    pub fn is_empty(&self) -> bool {
        self.anchor == self.head
    }

    /// The bytes selected in the run at `span`, `len` long: all of it when it lies between the
    /// selection's ends, and the part on the selected side when it holds one of them.
    pub fn range_in(&self, span: &SpanPath, len: usize) -> Option<Range<usize>> {
        if self.is_empty() {
            return None;
        }
        let (start, end) = self.ordered();
        if span < &start.span || span > &end.span {
            return None;
        }
        let from = if *span == start.span { start.offset.min(len) } else { 0 };
        let to = if *span == end.span { end.offset.min(len) } else { len };
        (from < to).then_some(from..to)
    }
}

/// The runs of text the transcript has drawn, by entry and then by place in it: what a copy of
/// the selection reads. Drawing an entry again replaces its runs, and entries the list has
/// never drawn have none — to reach one, the user has to scroll it past, which draws it.
pub type DrawnRuns = BTreeMap<usize, BTreeMap<SpanPath, SharedString>>;

/// What drawing a run of text needs to take part in the selection.
#[derive(Clone, Copy)]
pub struct Selecting<'a> {
    selection: Option<&'a TextSelection>,
    drawn: &'a RefCell<DrawnRuns>,
    color: Hsla,
}

impl<'a> Selecting<'a> {
    pub(crate) fn new(selection: Option<&'a TextSelection>, drawn: &'a RefCell<DrawnRuns>, color: Hsla) -> Self {
        Self { selection, drawn, color }
    }

    /// Notes `text` as the run drawn at `path` and returns the bytes of it the selection covers.
    fn run(&self, path: &SpanPath, text: &str) -> Option<Range<usize>> {
        self.drawn.borrow_mut().entry(path.entry_index()).or_default().insert(path.clone(), SharedString::from(text.to_string()));
        let range = self.selection?.range_in(path, text.len())?;
        let range = floor_char(text, range.start)..floor_char(text, range.end);
        (range.start < range.end).then_some(range)
    }

    /// `highlights` for `text` with the selected bytes given the selection's colour. The runs
    /// handed in have to be sorted and must not overlap, as `StyledText` needs them to be, and
    /// what comes back keeps that.
    pub fn highlights(&self, path: &SpanPath, text: &str, highlights: Vec<(Range<usize>, HighlightStyle)>) -> Vec<(Range<usize>, HighlightStyle)> {
        match self.run(path, text) {
            Some(range) => with_selection(highlights, range, self.color),
            None => highlights,
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) enum SelectPhase {
    Start { extend: bool, clicks: usize },
    Drag,
}

/// Lets the text `layout` draws at `path` be selected: pressing starts a selection there (with
/// Shift, extends the one that is there), dragging moves its head, and a second or third click
/// takes the word or the whole run.
pub(crate) fn draggable(container: Div, path: SpanPath, layout: TextLayout, cx: &mut Context<SessionView>) -> Div {
    let (pressed, dragged) = (layout.clone(), layout);
    let drag_path = path.clone();
    container
        .cursor(gpui::CursorStyle::IBeam)
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                let offset = offset_at(&pressed, event.position);
                this.select_text(path.clone(), offset, SelectPhase::Start { extend: event.modifiers.shift, clicks: event.click_count }, window, cx);
            }),
        )
        .on_mouse_move(cx.listener(move |this, event: &MouseMoveEvent, window, cx| {
            if event.pressed_button != Some(MouseButton::Left) {
                return;
            }
            let offset = offset_at(&dragged, event.position);
            this.select_text(drag_path.clone(), offset, SelectPhase::Drag, window, cx);
        }))
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                this.deploy_transcript_menu(event.position, window, cx);
                cx.stop_propagation();
            }),
        )
}

/// The byte of the drawn text under `position`, or the nearest one when the mouse is past its
/// end. The layout is measured: a run only listens for the mouse once it has been drawn.
fn offset_at(layout: &TextLayout, position: Point<Pixels>) -> usize {
    layout.index_for_position(position).unwrap_or_else(|index| index)
}

/// The selected text, one line per run, as the transcript reads it out.
#[cfg(test)]
fn selected_text(drawn: &DrawnRuns, selection: &TextSelection) -> String {
    selected_with_entries(drawn, selection, &[])
}

pub fn selected_with_entries(drawn: &DrawnRuns, selection: &TextSelection, entries: &[crate::thread::Entry]) -> String {
    let (start, end) = selection.ordered();
    let mut lines: Vec<String> = Vec::new();
    if !start.span.same_panel(&end.span) { return String::new(); }
    let mut next = start.span.entry_index();
    for (&index, runs) in drawn.range(start.span.entry_index()..=end.span.entry_index()) {
        if let Some(gap) = entries.get(next..index) {
            for entry in gap {
                match entry {
                    crate::thread::Entry::User(m) => lines.push(m.text.clone()),
                    crate::thread::Entry::Agent(m) => lines.push(crate::follow_ups::visible(&m.text).to_owned()),
                    _ => {}
                }
            }
        }
        next = index.saturating_add(1);
        for (path, text) in runs {
            let Some(range) = selection.range_in(path, text.len()) else { continue };
            let taken = &text[floor_char(text, range.start)..floor_char(text, range.end)];
            lines.push(taken.replace(crate::render::LINK_ICON_SPACE, ""));
        }
    }
    lines.join("\n")
}

/// The unit of `granularity` around `offset` in the run at `path`: a word, or the whole run for
/// a triple click.
pub(crate) fn unit_at(drawn: &DrawnRuns, path: &SpanPath, offset: usize, granularity: Granularity) -> Option<Range<usize>> {
    let text = drawn.get(&path.entry_index())?.get(path)?;
    Some(match granularity {
        Granularity::Line => 0..text.len(),
        granularity => unit_range(text, offset, granularity),
    })
}

/// `highlights` with `selected` coloured over them: the runs it covers keep their styling and
/// gain the selection's background, and the bytes no run covers become one of their own.
fn with_selection(highlights: Vec<(Range<usize>, HighlightStyle)>, selected: Range<usize>, color: Hsla) -> Vec<(Range<usize>, HighlightStyle)> {
    let background = HighlightStyle { background_color: Some(color), ..Default::default() };
    let mut out: Vec<(Range<usize>, HighlightStyle)> = Vec::new();
    // The first byte of the selection no run has covered yet.
    let mut bare = selected.start;
    for (range, style) in highlights {
        let gap = bare..range.start.clamp(bare, selected.end);
        if !gap.is_empty() {
            out.push((gap.clone(), background));
            bare = gap.end;
        }
        for piece in [range.start..range.end.min(selected.start), range.start.max(selected.start)..range.end.min(selected.end), range.start.max(selected.end)..range.end] {
            if piece.is_empty() {
                continue;
            }
            let inside = piece.start >= selected.start && piece.end <= selected.end;
            out.push((piece, if inside { HighlightStyle { background_color: Some(color), ..style } } else { style }));
        }
        bare = bare.max(range.end.min(selected.end));
    }
    if bare < selected.end {
        out.push((bare..selected.end, background));
    }
    out.sort_by_key(|(range, _)| range.start);
    out
}

fn floor_char(text: &str, mut offset: usize) -> usize {
    offset = offset.min(text.len());
    while !text.is_char_boundary(offset) {
        offset -= 1;
    }
    offset
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::Focusable as _;

    fn point(path: &[u32], offset: usize) -> TextPoint {
        TextPoint { span: SpanPath(path.to_vec()), offset }
    }

    fn runs_drawn(runs: &[(&[u32], &str)]) -> DrawnRuns {
        let mut drawn = DrawnRuns::new();
        for (path, text) in runs {
            let path = SpanPath(path.to_vec());
            drawn.entry(path.entry_index()).or_default().insert(path, SharedString::from(text.to_string()));
        }
        drawn
    }

    #[test]
    fn selections_cover_the_runs_between_their_ends() {
        let selection = TextSelection { anchor: point(&[1, 0], 6), head: point(&[3, 0, 2], 4), selecting: false, unit: None };
        assert_eq!(selection.range_in(&SpanPath(vec![1, 0]), 11), Some(6..11));
        assert_eq!(selection.range_in(&SpanPath(vec![2, 0]), 5), Some(0..5));
        assert_eq!(selection.range_in(&SpanPath(vec![3, 0, 2]), 9), Some(0..4));
        assert_eq!(selection.range_in(&SpanPath(vec![3, 0, 3]), 9), None);
        assert_eq!(selection.range_in(&SpanPath(vec![0, 0]), 9), None);
        // Backwards selections read the same.
        let backwards = TextSelection { anchor: selection.head.clone(), head: selection.anchor.clone(), selecting: false, unit: None };
        assert_eq!(backwards.range_in(&SpanPath(vec![2, 0]), 5), Some(0..5));
        assert!(TextSelection::at(point(&[1, 0], 6)).range_in(&SpanPath(vec![1, 0]), 11).is_none());
    }

    #[test]
    fn selection_stops_at_panel_boundary() {
        let mut sel = TextSelection::at(point(&[1, 0], 0));
        sel.drag_to(point(&[u32::MAX, 0], 1), &DrawnRuns::new());
        assert!(sel.is_empty());
        sel.head = point(&[u32::MAX, 0], 1);
        assert_eq!(selected_text(&DrawnRuns::new(), &sel), "");
    }

    #[test]
    fn copying_reads_the_runs_the_selection_covers() {
        let drawn = runs_drawn(&[(&[1, 0], "hello world"), (&[2, 0], "first"), (&[2, 1], "second"), (&[3, 0], "last line")]);
        let selection = TextSelection { anchor: point(&[1, 0], 6), head: point(&[3, 0], 4), selecting: false, unit: None };
        assert_eq!(selected_text(&drawn, &selection), "world\nfirst\nsecond\nlast");
        // An entry the list has not drawn is skipped, not guessed at.
        let partial = runs_drawn(&[(&[1, 0], "hello world"), (&[3, 0], "last line")]);
        assert_eq!(selected_text(&partial, &selection), "world\nlast");
        let entries = vec![crate::thread::Entry::User(crate::thread::UserMessage { text: "middle".into(), ..Default::default() }); 4];
        assert_eq!(selected_with_entries(&partial, &selection, &entries), "world\nmiddle\nlast");
    }

    #[test]
    fn selection_colours_sit_over_the_styles_already_there() {
        let bold = HighlightStyle { font_weight: Some(gpui::FontWeight::BOLD), ..Default::default() };
        let color = gpui::red();
        // "plain **bold** plain", with the selection from inside the bold run to the end.
        let out = with_selection(vec![(6..10, bold)], 8..20, color);
        assert_eq!(out.len(), 3);
        assert_eq!(out[0], (6..8, bold));
        assert_eq!(out[1], (8..10, HighlightStyle { background_color: Some(color), ..bold }));
        assert_eq!(out[2], (10..20, HighlightStyle { background_color: Some(color), ..Default::default() }));
        // Ranges stay sorted and apart, as StyledText needs.
        assert!(out.windows(2).all(|pair| pair[0].0.end <= pair[1].0.start));
        // A selection before and after a styled run leaves it alone but still colours around it.
        let around = with_selection(vec![(6..10, bold)], 0..20, color);
        assert_eq!(around.iter().map(|(range, _)| range.clone()).collect::<Vec<_>>(), vec![0..6, 6..10, 10..20]);
        assert!(around.iter().all(|(_, style)| style.background_color == Some(color)));
        assert_eq!(with_selection(vec![(6..10, bold)], 0..3, color), vec![(0..3, HighlightStyle { background_color: Some(color), ..Default::default() }), (6..10, bold)]);
    }

    #[test]
    fn clicks_take_the_word_or_the_run_under_them() {
        let drawn = runs_drawn(&[(&[1, 0], "hello world"), (&[1, 1], "next run")]);
        assert_eq!(unit_at(&drawn, &SpanPath(vec![1, 0]), 7, Granularity::Word), Some(6..11));
        assert_eq!(unit_at(&drawn, &SpanPath(vec![1, 0]), 2, Granularity::Line), Some(0..11));
        assert_eq!(unit_at(&drawn, &SpanPath(vec![9, 0]), 0, Granularity::Word), None);
    }

    #[test]
    fn dragging_after_a_double_click_takes_whole_words_across_runs() {
        let drawn = runs_drawn(&[(&[1, 0], "hello world"), (&[1, 1], "next run")]);
        let mut selection = TextSelection::units(&SpanPath(vec![1, 0]), 6..11, Granularity::Word);
        // Into the next run: up to the end of the word there.
        selection.drag_to(point(&[1, 1], 1), &drawn);
        assert_eq!((selection.anchor.clone(), selection.head.clone()), (point(&[1, 0], 6), point(&[1, 1], 4)));
        // Back to the left: from the start of "hello" to the end of "world".
        selection.drag_to(point(&[1, 0], 2), &drawn);
        assert_eq!((selection.anchor.clone(), selection.head.clone()), (point(&[1, 0], 11), point(&[1, 0], 0)));
    }

    /// A session nested under a workbench-like root, with a focusable surface of its own beside
    /// it: the focus can sit outside the chat, as it does in the editor or the file tree.
    struct CopyRoot {
        session: gpui::Entity<SessionView>,
        outside: gpui::FocusHandle,
    }

    impl gpui::Render for CopyRoot {
        fn render(&mut self, _: &mut gpui::Window, _: &mut gpui::Context<Self>) -> impl gpui::IntoElement {
            gpui::div().size_full().key_context("OutsideSession").track_focus(&self.outside).child(self.session.clone())
        }
    }

    fn copy_app(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            ui::load_fonts(cx).unwrap();
            settings::init(cx, settings::Settings::default(), None);
            theme::init(cx, None, theme::Appearance::Dark, false);
            ui::init(cx);
            // No installed extensions and no CDN, as the snapshot scenes: the bundled catalog alone.
            extensions::init_with(cx, None, None);
            bind_keys(cx);
        });
    }

    /// The copy keystroke `bind_keys` registers on this platform, so the tests press the same
    /// key the binding hears on Linux and Windows as on macOS.
    fn copy_key(cx: &mut gpui::TestAppContext) -> &'static str {
        cx.update(|cx| {
            if cfg!(target_os = "macos") || (cfg!(target_family = "wasm") && cx.platform_info().os == gpui::OperatingSystem::Mac) { "cmd-c" } else { "ctrl-c" }
        })
    }

    fn select_all_key(cx: &mut gpui::TestAppContext) -> &'static str {
        cx.update(|cx| {
            if cfg!(target_os = "macos") || (cfg!(target_family = "wasm") && cx.platform_info().os == gpui::OperatingSystem::Mac) { "cmd-a" } else { "ctrl-a" }
        })
    }

    fn drawn_selection(session: &mut SessionView) {
        session.drawn_runs.borrow_mut().entry(0).or_default().insert(SpanPath::entry(0), SharedString::from("hello world"));
        session.text_selection = Some(TextSelection {
            anchor: TextPoint { span: SpanPath::entry(0), offset: 0 },
            head: TextPoint { span: SpanPath::entry(0), offset: 11 },
            selecting: false,
            unit: None,
        });
    }

    #[gpui::test]
    fn cmd_c_copies_the_transcript_selection(cx: &mut gpui::TestAppContext) {
        copy_app(cx);
        let info = crate::SessionInfo { id: "copy-focused".into(), title: String::new(), agent: "athas".into(), cwd: None };
        let (session, cx) = cx.add_window_view(|window, cx| SessionView::new(info, window, cx));
        session.update_in(cx, |session, _, _| drawn_selection(session));
        cx.update(|window, cx| {
            let focus = session.read(cx).composer.focus_handle(cx);
            window.focus(&focus, cx);
        });
        let copy = copy_key(cx);
        cx.simulate_keystrokes(copy);
        assert_eq!(cx.read_from_clipboard().and_then(|item| item.text()), Some("hello world".to_string()));
    }

    #[gpui::test]
    fn pressing_the_transcript_takes_the_keyboard_so_cmd_c_copies(cx: &mut gpui::TestAppContext) {
        copy_app(cx);
        let info = crate::SessionInfo { id: "copy-outside".into(), title: String::new(), agent: "athas".into(), cwd: None };
        let (root, cx) = cx.add_window_view(|window, cx| {
            let session = cx.new(|cx| SessionView::new(info, window, cx));
            CopyRoot { session, outside: cx.focus_handle() }
        });
        // The focus starts outside the chat, as it does in the editor or the tree.
        cx.update(|window, cx| {
            let outside = root.read(cx).outside.clone();
            window.focus(&outside, cx);
        });
        let session = cx.read(|cx| root.read(cx).session.clone());
        // Pressing the transcript starts a selection and takes the keyboard for the chat.
        session.update_in(cx, |session, window, cx| {
            session.drawn_runs.borrow_mut().entry(0).or_default().insert(SpanPath::entry(0), SharedString::from("hello world"));
            session.select_text(SpanPath::entry(0), 0, SelectPhase::Start { extend: false, clicks: 1 }, window, cx);
            session.select_text(SpanPath::entry(0), 11, SelectPhase::Drag, window, cx);
        });
        cx.update(|window, cx| {
            let composer = session.read(cx).composer.focus_handle(cx);
            assert!(composer.is_focused(window), "pressing the transcript should focus the chat");
        });
        let copy = copy_key(cx);
        cx.simulate_keystrokes(copy);
        assert_eq!(cx.read_from_clipboard().and_then(|item| item.text()), Some("hello world".to_string()));
    }

    #[gpui::test]
    fn a_draft_selection_does_not_steal_the_transcript_copy(cx: &mut gpui::TestAppContext) {
        copy_app(cx);
        let info = crate::SessionInfo { id: "copy-draft".into(), title: String::new(), agent: "athas".into(), cwd: None };
        let (session, cx) = cx.add_window_view(|window, cx| SessionView::new(info, window, cx));
        session.update_in(cx, |session, window, cx| {
            drawn_selection(session);
            session.composer.update(cx, |composer, cx| composer.set_text("draft text", cx));
            let focus = session.composer.focus_handle(cx);
            window.focus(&focus, cx);
        });
        // The whole draft is selected, as Cmd-A in the composer leaves it.
        let select_all = select_all_key(cx);
        cx.simulate_keystrokes(select_all);
        assert!(cx.read(|cx| session.read(cx).composer.read(cx).has_selection()), "Cmd-A should leave the draft selected");
        // Pressing the transcript starts a selection of its own and takes the keyboard; the
        // draft selection must collapse so it cannot claim Cmd-C ahead of the transcript.
        session.update_in(cx, |session, window, cx| {
            session.select_text(SpanPath::entry(0), 0, SelectPhase::Start { extend: false, clicks: 1 }, window, cx);
            session.select_text(SpanPath::entry(0), 11, SelectPhase::Drag, window, cx);
        });
        assert!(!cx.read(|cx| session.read(cx).composer.read(cx).has_selection()), "starting a transcript selection should collapse the draft selection");
        let copy = copy_key(cx);
        cx.simulate_keystrokes(copy);
        assert_eq!(cx.read_from_clipboard().and_then(|item| item.text()), Some("hello world".to_string()));
    }

    #[gpui::test]
    fn letting_go_of_a_selection_keeps_the_keyboard_for_copy(cx: &mut gpui::TestAppContext) {
        copy_app(cx);
        let info = crate::SessionInfo { id: "copy-release".into(), title: String::new(), agent: "athas".into(), cwd: None };
        let (root, cx) = cx.add_window_view(|window, cx| {
            let session = cx.new(|cx| SessionView::new(info, window, cx));
            CopyRoot { session, outside: cx.focus_handle() }
        });
        cx.update(|window, cx| {
            let outside = root.read(cx).outside.clone();
            window.focus(&outside, cx);
        });
        let session = cx.read(|cx| root.read(cx).session.clone());
        // A drag in progress, then the pointer lets go: the redraw and the quote card run, and
        // the deferred focus must still leave the chat holding the keyboard for Cmd-C.
        session.update_in(cx, |session, window, cx| {
            session.drawn_runs.borrow_mut().entry(0).or_default().insert(SpanPath::entry(0), SharedString::from("hello world"));
            session.text_selection = Some(TextSelection {
                anchor: TextPoint { span: SpanPath::entry(0), offset: 0 },
                head: TextPoint { span: SpanPath::entry(0), offset: 11 },
                selecting: true,
                unit: None,
            });
            session.finish_text_selection(gpui::point(gpui::px(10.), gpui::px(10.)), window, cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            let composer = session.read(cx).composer.focus_handle(cx);
            assert!(composer.is_focused(window), "letting go of a selection should leave the chat focused");
        });
        let copy = copy_key(cx);
        cx.simulate_keystrokes(copy);
        assert_eq!(cx.read_from_clipboard().and_then(|item| item.text()), Some("hello world".to_string()));
    }

    /// A finished reply ending in two suggestions: the chips, a copy button beside each, and
    /// "Do them all" after them.
    fn follow_up_session(cx: &mut gpui::TestAppContext) -> (gpui::Entity<SessionView>, &mut gpui::VisualTestContext) {
        let info = crate::SessionInfo { id: "follow-up-actions".into(), title: String::new(), agent: "athas".into(), cwd: None };
        let (session, cx) = cx.add_window_view(|window, cx| SessionView::new(info, window, cx));
        session.update_in(cx, |session, _, cx| {
            session.transcript.entries.push(crate::thread::Entry::Agent(crate::thread::AgentMessage {
                text: "Done.\n\n[FOLLOW_UP_ACTIONS]\n[{\"label\":\"Add observability\",\"prompt\":\"Add observability to the service.\"},{\"label\":\"Plan dashboards\",\"prompt\":\"Plan the dashboards.\"}]\n[/FOLLOW_UP_ACTIONS]".into(),
                ..Default::default()
            }));
            session.entries_added(0, cx);
            cx.notify();
        });
        cx.run_until_parked();
        (session, cx)
    }

    // `debug_bounds` only records selectors under `debug_assertions` (GPUI's `debug_selector` is
    // a no-op elsewhere), so the pointer-click copy regression runs in debug builds only; the
    // queued-send regression below and `follow_ups`' prompt-order test cover both profiles.
    #[cfg(debug_assertions)]
    #[gpui::test]
    fn each_suggestion_copies_its_prompt_and_do_them_all_is_offered(cx: &mut gpui::TestAppContext) {
        copy_app(cx);
        let (_session, cx) = follow_up_session(cx);
        for (chip, prompt) in [("follow-up-copy-0", "Add observability to the service."), ("follow-up-copy-1", "Plan the dashboards.")] {
            let bounds = cx.debug_bounds(chip).unwrap_or_else(|| panic!("{chip} should be drawn beside its suggestion"));
            cx.simulate_click(bounds.center(), gpui::Modifiers::default());
            assert_eq!(cx.read_from_clipboard().and_then(|item| item.text()), Some(prompt.to_string()));
        }
        assert!(cx.debug_bounds("follow-up-all").is_some(), "suggestions should offer Do them all");
    }

    #[gpui::test]
    fn do_them_all_sends_every_prompt_as_one_message(cx: &mut gpui::TestAppContext) {
        copy_app(cx);
        let (session, cx) = follow_up_session(cx);
        let actions = crate::follow_ups::extract("Done.\n\n[FOLLOW_UP_ACTIONS]\n[{\"label\":\"Add observability\",\"prompt\":\"Add observability to the service.\"},{\"label\":\"Plan dashboards\",\"prompt\":\"Plan the dashboards.\"}]\n[/FOLLOW_UP_ACTIONS]").1;
        // A turn in flight queues sends instead of starting an agent: the combined message can
        // be read without a backend, the same path a click takes while the agent is busy.
        session.update_in(cx, |session, _, cx| {
            session.turn = Some(cx.spawn(async |_, _| {}));
            session.send_all_follow_ups(&actions, cx);
        });
        let queue = cx.read(|cx| session.read(cx).queue.clone());
        assert_eq!(queue.len(), 1);
        assert_eq!(queue[0].text, "Add observability to the service.\n\nPlan the dashboards.");
    }
}
