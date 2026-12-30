//! The diff view: one file's changes (working tree, index, a commit) or many (a whole commit, a
//! stash, two refs compared), unified or side by side, with hunk actions on working and staged
//! diffs. After Athas's `git-diff-viewer`, `git-diff-header` and `git-diff-hunk-header`.

use ui::CardFill as _;
use std::{collections::HashSet, ops::Range, path::PathBuf, rc::Rc, sync::Arc};

use ui::scale::px;
use gpui::{
    Anchor, AnyElement, App, ClickEvent, Context, ElementId, Entity, EventEmitter, FocusHandle, Focusable, HighlightStyle,
    Hsla, KeyBinding, ListOffset, MouseButton, Pixels, Point, Render, SharedString, StyledText, Subscription, Window,
    actions, div, img, list, point, prelude::*, relative,
};
use multibuffer::{Entry, Header, Multibuffer, Section, Tone};
use regex::{Regex, RegexBuilder};
use theme::{ActiveTheme, ThemeColors};
use ui::{
    Button, ButtonSize, ButtonTone, ButtonVariant, IconName, InputAppearance, MenuEntry, MenuItem, OpenMenu, TextInput,
    TextInputEvent, typography,
};

use crate::{
    git::{self, HunkAction},
    model::{self, Cell, Expand, FileContent, FileDiff, FileStatus, Folds, ImageSide, Layout, LineKind, Notice, Row},
    selection::{TextPoint, TextSelection},
    target::DiffTarget,
    widgets::{diff_numbers, display_text, fill_message, status_badge, visible_whitespace},
};

actions!(git_diff, [NextHunk, PreviousHunk, ToggleLayout, Reload, Find, FindNext, FindPrevious, CopySelection, SelectAllLines]);

const KEY_CONTEXT: &str = "GitDiffView";
fn line_height() -> Pixels { px(20.) }
fn number_width() -> Pixels { px(44.) }

pub(crate) fn init(cx: &mut App) {
    ui::bind_keys_once(cx, "git_diff", bind_keys);
}

fn bind_keys(cx: &mut App) {
    let context = Some(KEY_CONTEXT);
    cx.bind_keys([
        KeyBinding::new("alt-down", NextHunk, context),
        KeyBinding::new("alt-up", PreviousHunk, context),
    ]);
    let mac = cfg!(target_os = "macos") || (cfg!(target_family = "wasm") && cx.platform_info().os == gpui::OperatingSystem::Mac);
    let (find, next, previous) = if mac { ("cmd-f", "cmd-g", "cmd-shift-g") } else { ("ctrl-f", "ctrl-g", "ctrl-shift-g") };
    cx.bind_keys([KeyBinding::new(find, Find, context), KeyBinding::new(next, FindNext, context), KeyBinding::new(previous, FindPrevious, context)]);
    let (copy, all) = if mac { ("cmd-c", "cmd-a") } else { ("ctrl-c", "ctrl-a") };
    cx.bind_keys([KeyBinding::new(copy, CopySelection, context), KeyBinding::new(all, SelectAllLines, context)]);
}

#[derive(Clone, Copy)]
enum SelectPhase {
    Start { extend: bool },
    Drag,
}

enum State {
    Loading,
    Failed(SharedString),
    Ready,
}

/// A match of the diff search: a row, the side of a split row (0 for the left or only one) and
/// the byte range in that cell's text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FindMatch {
    pub row: usize,
    pub side: u8,
    pub range: Range<usize>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FindOptions {
    pub case_sensitive: bool,
    pub whole_word: bool,
    pub regex: bool,
}

/// The pattern a search runs; `None` for an empty query, `Some(Err)` for an invalid expression.
pub fn find_regex(query: &str, options: FindOptions) -> Option<Result<Regex, regex::Error>> {
    if query.is_empty() {
        return None;
    }
    let pattern = if options.regex { query.to_string() } else { regex::escape(query) };
    let pattern = if options.whole_word { format!(r"\b(?:{pattern})\b") } else { pattern };
    Some(RegexBuilder::new(&pattern).case_insensitive(!options.case_sensitive).build())
}

/// Every match of `regex` among the rows' lines (`multi-diff-search`); a split row's unchanged
/// line counts once.
pub fn find_matches(rows: &[Row], regex: &Regex) -> Vec<FindMatch> {
    let mut out = Vec::new();
    let mut push = |row: usize, side: u8, cell: &Cell| {
        out.extend(regex.find_iter(&cell.text).filter(|found| !found.is_empty()).map(|found| FindMatch { row, side, range: found.range() }));
    };
    for (index, row) in rows.iter().enumerate() {
        match row {
            Row::Line { cell, .. } => push(index, 0, cell),
            Row::Split { left, right, .. } => {
                if let Some(left) = left {
                    push(index, 0, left);
                }
                if let Some(right) = right
                    && right.kind != LineKind::Context
                {
                    push(index, 1, right);
                }
            }
            _ => {}
        }
    }
    out
}

struct FindBar {
    input: Entity<TextInput>,
    query: String,
    options: FindOptions,
    matches: Vec<FindMatch>,
    current: Option<usize>,
    invalid: bool,
    _subscription: Subscription,
}

pub struct DiffView {
    root: PathBuf,
    /// The repository's status as last seen (`workbench_api::Repositories`): a new one means
    /// the files changed under the diff.
    repository_generation: Option<u64>,
    target: DiffTarget,
    focus_handle: FocusHandle,
    state: State,
    files: Vec<FileDiff>,
    patch: bool,
    layout: Layout,
    compact: bool,
    folds: Folds,
    rows: Vec<Row>,
    hunk_rows: Vec<usize>,
    /// The first changed row of each hunk, where its actions show.
    action_rows: Vec<usize>,
    /// The first row of the hunk navigation last went to.
    current_hunk: Option<usize>,
    /// The hunk under the pointer, which shows its actions.
    hovered_hunk: Option<(usize, usize)>,
    multibuffer: Multibuffer<Self>,
    /// Each file's rows among `rows`.
    file_ranges: Vec<Range<usize>>,
    /// For a whole working tree diff, whether each file is its staged side.
    sides: Vec<bool>,
    /// The open files with unsaved changes the last load showed in place of the disk.
    unsaved: Vec<workbench_api::UnsavedFile>,
    /// Reads again once typing in an open file pauses.
    unsaved_check: Option<gpui::Task<()>>,
    show_whitespace: bool,
    /// How far the lines' text is moved left under their line numbers. Lines do not wrap, so
    /// this is the only way to the end of one wider than the view.
    scroll_x: Pixels,
    /// The widest line's overhang past its cell at the last render; `scroll_x` stays under it.
    max_scroll_x: Pixels,
    /// The widest line of `rows`, in columns.
    widest_line: usize,
    image_zoom: f32,
    /// Syntax colours per file, filled in the background after a load.
    syntax: Vec<crate::highlight::FileSyntax>,
    find: Option<FindBar>,
    github_url: Option<String>,
    /// The subject and author of a commit diff.
    commit: Option<(SharedString, SharedString, String)>,
    /// Bumped per load, so a late result of an older load is dropped.
    generation: usize,
    /// Counts the colourings begun, so only the latest one's result is taken.
    syntax_generation: usize,
    busy: bool,
    error: Option<SharedString>,
    open_menu: Option<OpenMenu>,
    /// Text selected in the lines with the mouse.
    text_selection: Option<TextSelection>,
    _subscriptions: Vec<gpui::Subscription>,
}

impl EventEmitter<()> for DiffView {}

/// Whether `target` shows the working tree, which an open file's unsaved text stands in for.
fn shows_working_side(target: &DiffTarget) -> bool {
    matches!(target, DiffTarget::Working { .. } | DiffTarget::WorkingTree { .. })
}

/// The files `target` shows, with each file's side for a whole working tree diff, open files
/// showing their unsaved text.
fn load_with_unsaved(root: &std::path::Path, target: &DiffTarget, unsaved: &[workbench_api::UnsavedFile]) -> anyhow::Result<(Vec<bool>, Vec<FileDiff>)> {
    let (mut sides, mut files) = match target {
        DiffTarget::WorkingTree { scope } => git::load_working_tree(root, *scope)?.into_iter().unzip(),
        target => (Vec::new(), git::load(root, target)?),
    };
    git::overlay_unsaved(root, target, &mut files, &mut sides, unsaved)?;
    Ok((sides, files))
}

impl Focusable for DiffView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

/// The layout the `gitDefaultDiffView` setting asks for.
fn saved_layout(cx: &App) -> Layout {
    if cx.has_global::<settings::SettingsStore>() {
        Layout::from_setting(&settings::get(cx).git_default_diff_view)
    } else {
        Layout::Unified
    }
}

impl DiffView {
    pub fn new(root: PathBuf, target: DiffTarget, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self::build(root, target, None, window, cx)
    }

    pub fn from_patch(root: PathBuf, key: String, files: Vec<FileDiff>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self::build(root, DiffTarget::FileSet { key, title: "Changed files".into() }, Some(files), window, cx)
    }

    pub fn replace_patch(&mut self, files: Vec<FileDiff>, cx: &mut Context<Self>) {
        self.files = files;
        self.state = State::Ready;
        self.syntax.clear();
        self.rebuild();
        self.highlight(cx);
        cx.notify();
    }

    fn build(root: PathBuf, target: DiffTarget, patch: Option<Vec<FileDiff>>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        init(cx);
        let mut subscriptions = Vec::new();
        // The working tree, the index, a branch and the stash list change behind the view's back:
        // read them again whenever the window comes back to the front or the repository moves.
        // A commit's diff and the in-memory ones never change.
        if target.is_editable() || matches!(target, DiffTarget::Compare { .. } | DiffTarget::Stash { .. }) {
            subscriptions.push(cx.observe_window_activation(window, |this, window, cx| {
                if window.is_window_active() {
                    this.load(cx);
                }
            }));
            subscriptions.push(cx.observe_global::<workbench_api::Repositories>(|this, cx| {
                let generation = workbench_api::repository_state(cx, &this.root).map(|(_, state)| state.generation);
                if generation != this.repository_generation {
                    this.repository_generation = generation;
                    this.load(cx);
                }
            }));
        }
        if shows_working_side(&target) {
            subscriptions.push(cx.observe_global::<workbench_api::BufferEdits>(|this, cx| this.follow_unsaved(cx)));
        }
        let repository_generation = workbench_api::repository_state(cx, &root).map(|(_, state)| state.generation);
        let mut view = Self {
            root,
            repository_generation,
            target,
            focus_handle: cx.focus_handle(),
            state: State::Loading,
            files: Vec::new(),
            patch: patch.is_some(),
            layout: saved_layout(cx),
            compact: false,
            folds: Folds::default(),
            rows: Vec::new(),
            hunk_rows: Vec::new(),
            action_rows: Vec::new(),
            current_hunk: None,
            hovered_hunk: None,
            multibuffer: Multibuffer::new("git-diff", true, |this: &mut Self| &mut this.multibuffer, window, cx),
            file_ranges: Vec::new(),
            sides: Vec::new(),
            unsaved: Vec::new(),
            unsaved_check: None,
            show_whitespace: false,
            scroll_x: px(0.),
            max_scroll_x: px(0.),
            widest_line: 0,
            image_zoom: 1.,
            syntax: Vec::new(),
            find: None,
            github_url: None,
            commit: None,
            generation: 0,
            syntax_generation: 0,
            busy: false,
            error: None,
            open_menu: None,
            text_selection: None,
            _subscriptions: subscriptions,
        };
        if let Some(files) = patch {
            view.replace_patch(files, cx);
        } else {
            view.load(cx);
            view.load_details(cx);
        }
        view
    }

    /// The commit subject and author, and the GitHub link, for the pane header.
    fn load_details(&mut self, cx: &mut Context<Self>) {
        let (root, target) = (self.root.clone(), self.target.clone());
        let task = cx.background_spawn(async move {
            let commit = match &target {
                DiffTarget::Commit { commit } => git::commit_details(&root, commit).ok().map(|details| (details.summary, details.author.name, details.author.email)),
                _ => None,
            };
            (commit, git::github_url(&root, &target))
        });
        cx.spawn(async move |this, cx| {
            let (commit, github_url) = task.await;
            this.update(cx, |this, cx| {
                this.commit = commit.map(|(summary, author, email)| (summary.into(), author.into(), email));
                this.github_url = github_url;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub fn compact(mut self) -> Self {
        self.compact = true;
        self.multibuffer.set_navigator_open(false);
        self
    }

    pub fn target(&self) -> &DiffTarget {
        &self.target
    }

    pub fn files(&self) -> &[FileDiff] {
        &self.files
    }

    pub fn layout(&self) -> Layout {
        self.layout
    }

    fn multi_file(&self) -> bool {
        self.target.path().is_none()
    }

    /// The diff a file's hunks belong to: a whole working tree diff stages and unstages each file
    /// as its own working or staged diff would.
    fn file_target(&self, file: usize) -> DiffTarget {
        match (&self.target, self.files.get(file), self.sides.get(file)) {
            (DiffTarget::WorkingTree { .. }, Some(diff), Some(&staged)) => {
                if staged { DiffTarget::Staged { path: diff.path.clone() } } else { DiffTarget::Working { path: diff.path.clone() } }
            }
            _ => self.target.clone(),
        }
    }

    /// The open files with unsaved changes the working side shows instead of the disk.
    fn unsaved_files(&self, cx: &App) -> Vec<workbench_api::UnsavedFile> {
        if shows_working_side(&self.target) { workbench_api::unsaved_files(&self.root, cx) } else { Vec::new() }
    }

    /// Reads the diff again when an open file's unsaved text changed, once typing pauses.
    fn follow_unsaved(&mut self, cx: &mut Context<Self>) {
        self.unsaved_check = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(std::time::Duration::from_millis(200)).await;
            this.update(cx, |this, cx| {
                if this.unsaved_files(cx) != this.unsaved {
                    this.load(cx);
                }
            })
            .ok();
        }));
    }

    /// Reads the diff again, keeping folds and the scroll position.
    pub fn load(&mut self, cx: &mut Context<Self>) {
        if self.patch { return; }
        self.generation += 1;
        let generation = self.generation;
        let (root, target) = (self.root.clone(), self.target.clone());
        self.unsaved = self.unsaved_files(cx);
        let unsaved = self.unsaved.clone();
        let task = cx.background_spawn(async move { load_with_unsaved(&root, &target, &unsaved) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| {
                if this.generation != generation {
                    return;
                }
                match result {
                    Ok((sides, files)) => {
                        if files != this.files || sides != this.sides || !matches!(this.state, State::Ready) {
                            this.files = files;
                            this.sides = sides;
                            this.state = State::Ready;
                            this.rebuild();
                            this.highlight(cx);
                        }
                    }
                    Err(error) => this.state = State::Failed(format!("{error:#}").into()),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Colours the files' lines in the background.
    fn highlight(&mut self, cx: &mut Context<Self>) {
        // Its own count, not the load's: a reload that finds the same files starts no colouring,
        // and must not make the one on its way out of date.
        self.syntax_generation += 1;
        let generation = self.syntax_generation;
        let files = self.files.clone();
        let task = cx.background_spawn(async move { files.iter().map(crate::highlight::file_syntax).collect::<Vec<_>>() });
        cx.spawn(async move |this, cx| {
            let syntax = task.await;
            this.update(cx, |this, cx| {
                if this.syntax_generation == generation {
                    this.syntax = syntax;
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    /// A line's syntax colours: removed lines from the old side, the rest from the new.
    fn syntax_colors(&self, file: usize, cell: &Cell, old_side: bool, cx: &App) -> Vec<(Range<usize>, Hsla)> {
        let old_side = old_side || cell.kind == LineKind::Removed;
        let Some(spans) = self.syntax.get(file).and_then(|syntax| syntax.line(old_side, if old_side { cell.old } else { cell.new })) else {
            return Vec::new();
        };
        let theme = cx.theme();
        spans.iter().map(|(range, kind)| (range.clone(), kind.color(theme))).collect()
    }

    fn rebuild(&mut self) {
        self.text_selection = None;
        self.rows = model::build_rows(&self.files, self.layout, &self.folds, false);
        self.widest_line = widest_line(&self.rows);
        self.hunk_rows = model::hunk_rows(&self.rows);
        self.action_rows = model::action_rows(&self.rows);
        self.file_ranges = (0..self.files.len()).map(|_| 0..0).collect();
        let mut start = 0;
        while start < self.rows.len() {
            let file = self.rows[start].file();
            let end = start + self.rows[start..].iter().take_while(|row| row.file() == file).count();
            if let Some(range) = self.file_ranges.get_mut(file) {
                *range = start..end;
            }
            start = end;
        }
        let sections = self.files.iter().enumerate().map(|(index, file)| self.section(index, file)).collect();
        self.multibuffer.set_sections(sections, false);
        if self.current_hunk.is_some_and(|row| !self.hunk_rows.contains(&row)) {
            self.current_hunk = None;
        }
        self.refresh_find();
    }

    fn section(&self, index: usize, file: &FileDiff) -> Section {
        let side = match (&self.target, self.sides.get(index)) {
            (DiffTarget::WorkingTree { .. }, Some(true)) => "staged:",
            (DiffTarget::WorkingTree { .. }, Some(false)) => "unstaged:",
            _ => "",
        };
        let mut readings = Vec::new();
        if file.additions > 0 {
            readings.push((SharedString::from(format!("+{}", file.additions)), Tone::Added));
        }
        if file.deletions > 0 {
            readings.push((SharedString::from(format!("-{}", file.deletions)), Tone::Deleted));
        }
        let mut trailing = readings.clone();
        if side == "staged:" {
            readings.insert(0, ("Staged".into(), Tone::Subtle));
        }
        if let Some(old) = &file.old_path {
            trailing.insert(0, (format!("from {old}").into(), Tone::Subtle));
        }
        Section {
            key: format!("{side}{}:{index}", file.path).into(),
            path: file.path.clone().into(),
            icon_path: None,
            tone: match file.status {
                FileStatus::Added => Tone::Added,
                FileStatus::Deleted => Tone::Deleted,
                FileStatus::Renamed => Tone::Renamed,
                FileStatus::Modified => Tone::Modified,
            },
            metadata: readings,
            trailing,
            rows: self.file_ranges.get(index).map_or(0, |range| range.len()),
        }
    }

    /// The list entry that shows a row, when its file is open.
    fn entry_of_row(&self, row: usize) -> Option<usize> {
        let file = self.rows.get(row)?.file();
        let range = self.file_ranges.get(file)?;
        self.multibuffer.index_of(file, row - range.start)
    }

    fn row_of_entry(&self, entry: usize) -> Option<usize> {
        match self.multibuffer.entry(entry)? {
            Entry::Row(file, row) => Some(self.file_ranges.get(file)?.start + row),
            Entry::Header(file) => self.file_ranges.get(file).map(|range| range.start),
            Entry::Footer => None,
        }
    }

    /// Opens a row's file if it is collapsed and scrolls the row into view.
    fn reveal(&mut self, row: usize, to_top: bool) {
        let Some(file) = self.rows.get(row).map(Row::file) else { return };
        let start = self.file_ranges[file].start;
        self.multibuffer.set_collapsed(file, false);
        if let Some(entry) = self.entry_of_row(row) {
            if to_top {
                self.multibuffer.list().scroll_to(ListOffset { item_ix: entry, offset_in_item: px(0.) });
            } else {
                self.multibuffer.reveal_row(file, row - start);
            }
        }
    }

    pub fn set_layout(&mut self, layout: Layout, cx: &mut Context<Self>) {
        if self.layout == layout {
            return;
        }
        self.layout = layout;
        // Remembered for the next diff, as Athas keeps `gitDefaultDiffView`.
        if cx.has_global::<settings::SettingsStore>() {
            settings::update(cx, |settings| settings.git_default_diff_view = layout.setting().to_string());
        }
        let hunk = self.current_hunk.and_then(|row| self.hunk_at(row));
        self.rebuild();
        self.current_hunk = hunk.and_then(|hunk| self.row_of_hunk(hunk));
        cx.notify();
    }

    fn hunk_at(&self, row: usize) -> Option<(usize, usize)> {
        let row = self.rows.get(row)?;
        Some((row.file(), row.hunk()?))
    }

    fn row_of_hunk(&self, (file, hunk): (usize, usize)) -> Option<usize> {
        self.hunk_rows.iter().copied().find(|&row| self.hunk_at(row) == Some((file, hunk)))
    }

    /// Moves to the next (or previous) hunk and scrolls it to the top.
    pub fn step_hunk(&mut self, forward: bool, cx: &mut Context<Self>) {
        let from = self.current_hunk.or_else(|| {
            // Without a current hunk, start from what is on screen.
            let top = self.multibuffer.list().logical_scroll_top().item_ix;
            let row = self.row_of_entry(top)?;
            (top > 0).then(|| if forward { row.saturating_sub(1) } else { row })
        });
        if let Some(row) = model::step_hunk(&self.hunk_rows, from, forward) {
            self.current_hunk = Some(row);
            self.reveal(row, true);
            cx.notify();
        }
    }

    fn toggle(&mut self, change: impl FnOnce(&mut Folds), cx: &mut Context<Self>) {
        change(&mut self.folds);
        self.rebuild();
        cx.notify();
    }

    fn set_all_files_collapsed(&mut self, collapsed: bool, cx: &mut Context<Self>) {
        self.multibuffer.set_all_collapsed(collapsed);
        cx.notify();
    }

    // Search.

    fn toggle_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.find.is_some() {
            self.close_find(window, cx);
            return;
        }
        let input = cx.new(|cx| TextInput::new(window, cx).placeholder("Search changes").appearance(InputAppearance::Bare).leading_icon(IconName::Search));
        let subscription = cx.subscribe_in(&input, window, |this, _, event: &TextInputEvent, window, cx| match event {
            TextInputEvent::Changed(text) => {
                if let Some(find) = &mut this.find {
                    find.query = text.to_string();
                    find.current = None;
                }
                this.refresh_find();
                this.step_find(true, cx);
            }
            TextInputEvent::Confirmed => this.step_find(true, cx),
            TextInputEvent::Cancelled => this.close_find(window, cx),
            _ => {}
        });
        input.update(cx, |input, cx| input.focus(window, cx));
        self.find = Some(FindBar { input, query: String::new(), options: FindOptions::default(), matches: Vec::new(), current: None, invalid: false, _subscription: subscription });
        cx.notify();
    }

    /// Opens the search on `query` and goes to its first match.
    pub fn search_for(&mut self, query: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.find.is_none() {
            self.toggle_find(window, cx);
        }
        if let Some(find) = &self.find {
            find.input.update(cx, |input, cx| input.set_text(query.to_string(), cx));
        }
    }

    fn close_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.find = None;
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    fn refresh_find(&mut self) {
        let Some(find) = &mut self.find else { return };
        match find_regex(&find.query, find.options) {
            None => {
                find.matches.clear();
                find.invalid = false;
            }
            Some(Err(_)) => {
                find.matches.clear();
                find.invalid = true;
            }
            Some(Ok(regex)) => {
                find.matches = find_matches(&self.rows, &regex);
                find.invalid = false;
            }
        }
        if find.current.is_some_and(|current| current >= find.matches.len()) {
            find.current = None;
        }
    }

    fn step_find(&mut self, forward: bool, cx: &mut Context<Self>) {
        let Some(find) = &mut self.find else { return };
        let count = find.matches.len();
        if count == 0 {
            cx.notify();
            return;
        }
        let next = match (find.current, forward) {
            (None, true) => 0,
            (None, false) => count - 1,
            (Some(current), true) => (current + 1) % count,
            (Some(current), false) => (current + count - 1) % count,
        };
        find.current = Some(next);
        let row = find.matches[next].row;
        self.reveal(row, false);
        cx.notify();
    }

    fn set_find_option(&mut self, change: fn(&mut FindOptions), cx: &mut Context<Self>) {
        if let Some(find) = &mut self.find {
            change(&mut find.options);
            find.current = None;
        }
        self.refresh_find();
        self.step_find(true, cx);
    }

    /// The search highlights in one side of a row: the ranges and whether each is the current.
    fn find_ranges(&self, row: usize, side: u8) -> Vec<(Range<usize>, bool)> {
        let Some(find) = &self.find else { return Vec::new() };
        let start = find.matches.partition_point(|found| found.row < row);
        find.matches[start..]
            .iter()
            .enumerate()
            .take_while(|(_, found)| found.row == row)
            .filter(|(_, found)| found.side == side)
            .map(|(offset, found)| (found.range.clone(), find.current == Some(start + offset)))
            .collect()
    }

    fn open_file(&self, file: usize, line: Option<u32>, cx: &mut App) {
        let Some(file) = self.files.get(file) else { return };
        workbench_api::open_file(cx, self.root.join(&file.path), line);
    }

    /// The commit a commit diff shows, whose files open as they were then.
    fn commit_hash(&self) -> Option<&str> {
        match &self.target {
            DiffTarget::Commit { commit } | DiffTarget::CommitFile { commit, .. } => Some(commit),
            _ => None,
        }
    }

    /// Where a pull request's file is in the project, for a diff read from its patch.
    fn patch_file(&self, file: usize) -> Option<PathBuf> {
        if !self.patch { return None; }
        model::repo_path(&self.root, &self.files.get(file)?.path)
    }

    fn open_file_at_commit(&self, file: usize, cx: &mut App) {
        let (Some(commit), Some(file)) = (self.commit_hash(), self.files.get(file)) else { return };
        crate::open_file_at_commit(cx, Some(&self.root), commit, &file.path);
    }

    fn on_find(&mut self, _: &Find, window: &mut Window, cx: &mut Context<Self>) {
        self.toggle_find(window, cx);
    }

    fn on_find_next(&mut self, _: &FindNext, _: &mut Window, cx: &mut Context<Self>) {
        self.step_find(true, cx);
    }

    fn on_find_previous(&mut self, _: &FindPrevious, _: &mut Window, cx: &mut Context<Self>) {
        self.step_find(false, cx);
    }

    fn run_hunk_action(&mut self, file: usize, hunk: usize, action: HunkAction, cx: &mut Context<Self>) {
        let Some(diff) = self.files.get(file).cloned() else { return };
        let Some(hunk) = diff.hunks().get(hunk).cloned() else { return };
        let unsaved = self.unsaved_files(cx).into_iter().find(|file| file.relative == diff.path);
        match (action, unsaved) {
            (HunkAction::Discard, Some(file)) => self.discard_unsaved(file, hunk, cx),
            (HunkAction::Stage, Some(file)) => self.run(move |root| git::apply_hunk(&root, &diff, &hunk, action, Some(&file.text)), cx),
            _ => self.run(move |root| git::apply_hunk(&root, &diff, &hunk, action, None), cx),
        }
    }

    /// Discards a hunk of a file with unsaved changes in its editor, as an edit that can be undone
    /// there; the file on disk is left alone.
    fn discard_unsaved(&mut self, file: workbench_api::UnsavedFile, hunk: model::Hunk, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.error = None;
        cx.notify();
        let (root, relative, text) = (self.root.clone(), file.relative.clone(), file.text.clone());
        let task = cx.background_spawn(async move { git::revert_unsaved_hunk(&root, &relative, &text, &hunk) });
        cx.spawn(async move |this, cx| {
            let reverted = task.await;
            this.update(cx, |this, cx| {
                this.busy = false;
                let unchanged = this.unsaved_files(cx).contains(&file);
                match reverted {
                    Ok(text) if unchanged && workbench_api::write_buffer_text(&file.path, &text, cx) => {}
                    Ok(_) => this.error = Some("The file changed since this diff was shown. It was read again; try once more.".into()),
                    Err(error) => this.error = Some(format!("{error:#}").into()),
                }
                this.load(cx);
            })
            .ok();
        })
        .detach();
    }

    fn set_file_staged(&mut self, file: usize, staged: bool, cx: &mut Context<Self>) {
        let Some(diff) = self.files.get(file).cloned() else { return };
        self.run(move |root| git::set_file_staged(&root, &diff, staged), cx);
    }

    /// Runs a change to the repository off the UI thread, then reads the diff again.
    fn run(&mut self, work: impl FnOnce(PathBuf) -> anyhow::Result<()> + Send + 'static, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.error = None;
        cx.notify();
        let root = self.root.clone();
        let task = cx.background_spawn(async move { work(root) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| {
                this.busy = false;
                if let Err(error) = result {
                    this.error = Some(format!("{error:#}").into());
                }
                this.load(cx);
                workbench_api::touch_repository(&this.root, cx);
            })
            .ok();
        })
        .detach();
    }

    fn confirm_discard(&mut self, file: usize, hunk: usize, position: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        // In an editor with unsaved changes the discard is an edit that can be undone there.
        if self.files.get(file).is_some_and(|diff| self.unsaved_files(cx).iter().any(|unsaved| unsaved.relative == diff.path)) {
            self.run_hunk_action(file, hunk, HunkAction::Discard, cx);
            return;
        }
        let this = cx.entity().downgrade();
        let entries = vec![
            MenuEntry::Label("Discard this hunk? This can't be undone.".into()),
            MenuItem::new("Discard hunk")
                .icon(IconName::Trash)
                .destructive()
                .on_select(move |_, cx| {
                    this.update(cx, |this, cx| this.run_hunk_action(file, hunk, HunkAction::Discard, cx)).ok();
                })
                .into(),
        ];
        self.open_menu = Some(OpenMenu::new("discard-hunk", entries, position, Anchor::TopRight, window, cx, |this: &mut Self, _| {
            this.open_menu = None
        }));
        cx.notify();
    }

    fn on_next_hunk(&mut self, _: &NextHunk, _: &mut Window, cx: &mut Context<Self>) {
        self.step_hunk(true, cx);
    }

    fn on_previous_hunk(&mut self, _: &PreviousHunk, _: &mut Window, cx: &mut Context<Self>) {
        self.step_hunk(false, cx);
    }

    fn on_toggle_layout(&mut self, _: &ToggleLayout, _: &mut Window, cx: &mut Context<Self>) {
        let next = if self.layout == Layout::Unified { Layout::Split } else { Layout::Unified };
        self.set_layout(next, cx);
    }

    fn on_reload(&mut self, _: &Reload, _: &mut Window, cx: &mut Context<Self>) {
        self.load(cx);
    }

    fn on_copy_selection(&mut self, _: &CopySelection, _: &mut Window, cx: &mut Context<Self>) {
        let Some(selection) = self.text_selection.filter(|selection| !selection.is_empty()) else { return };
        cx.write_to_clipboard(gpui::ClipboardItem::new_string(crate::selection::selected_text(&self.rows, &selection)));
    }

    fn on_select_all_lines(&mut self, _: &SelectAllLines, _: &mut Window, cx: &mut Context<Self>) {
        self.text_selection = crate::selection::select_all(&self.rows);
        cx.notify();
    }

    /// Starts, extends (with shift) or drags the text selection to `drawn`, a byte of the text
    /// drawn in `row`'s cell on `side`.
    fn select_text(&mut self, row: usize, side: u8, drawn: usize, phase: SelectPhase, cx: &mut Context<Self>) {
        let Some(cell) = crate::selection::cell_at(&self.rows, row, side) else { return };
        let raw = cell.text.strip_suffix('\r').unwrap_or(&cell.text);
        let point = TextPoint { row, offset: crate::selection::raw_offset(raw, drawn, self.show_whitespace) };
        match phase {
            SelectPhase::Start { extend: true } if self.text_selection.is_some_and(|selection| selection.side == side) => {
                if let Some(selection) = &mut self.text_selection {
                    selection.head = point;
                    selection.selecting = true;
                }
            }
            SelectPhase::Start { .. } => self.text_selection = Some(TextSelection::at(side, point)),
            SelectPhase::Drag => match &mut self.text_selection {
                Some(selection) if selection.selecting && selection.side == side => selection.head = point,
                _ => return,
            },
        }
        cx.notify();
    }

    fn totals(&self) -> (usize, usize) {
        self.files.iter().fold((0, 0), |(added, removed), file| (added + file.additions, removed + file.deletions))
    }

    // Drawing.

    fn render_header(&self, colors: &ThemeColors, cx: &mut Context<Self>) -> Header {
        let (additions, deletions) = self.totals();
        let title: AnyElement = match (self.target.path(), self.files.first()) {
            (Some(path), file) => {
                let (name, dir) = match path.rsplit_once('/') {
                    Some((dir, name)) => (name.to_string(), dir.to_string()),
                    None => (path.to_string(), String::new()),
                };
                div()
                    .flex()
                    .min_w_0()
                    .items_center()
                    .gap(ui::metrics::space_md())
                    .children(file.map(|file| status_badge(file.status, colors)))
                    .child(div().flex_none().font_weight(typography::MEDIUM).text_color(colors.foreground).child(name))
                    .when(!dir.is_empty(), |this| this.child(div().min_w_0().truncate().text_color(colors.subtle_foreground).child(dir)))
                    .children(file.and_then(|file| file.old_path.clone()).map(|old| {
                        div().min_w_0().truncate().text_color(colors.subtle_foreground).child(format!("← {old}"))
                    }))
                    .when_some(self.side_label(), |this, label| this.child(div().flex_none().text_color(colors.subtle_foreground).child(label)))
                    .into_any_element()
            }
            (None, _) => match &self.commit {
                Some((summary, author, email)) => div()
                    .flex()
                    .min_w_0()
                    .items_center()
                    .gap(ui::metrics::space())
                    .child(ui::Avatar::new(author).size(px(18.)).image(crate::avatar::author_avatar(email, cx)))
                    .child(div().min_w_0().truncate().child(summary.clone()))
                    .into_any_element(),
                None => div().min_w_0().truncate().child(self.target.title()).into_any_element(),
            },
        };

        let hunk_count = self.hunk_rows.len();
        let position = self.current_hunk.and_then(|row| self.hunk_rows.iter().position(|&hunk| hunk == row));
        let mut actions: Vec<AnyElement> = Vec::new();
        if !self.compact && hunk_count > 0 {
            actions.push(
                div()
                    .px(ui::metrics::space_sm())
                    .text_size(typography::text_caption())
                    .text_color(colors.subtle_foreground)
                    .child(match position {
                        Some(index) => format!("{} of {}", index + 1, model_plural(hunk_count, "hunk")),
                        None => model_plural(hunk_count, "hunk"),
                    })
                    .into_any_element(),
            );
            actions.push(
                Button::icon("diff-prev-hunk", IconName::ChevronUp)
                    .size(ButtonSize::Small)
                    .tooltip("Previous hunk")
                    .shortcut("⌥↑")
                    .on_click(cx.listener(|this, _, _, cx| this.step_hunk(false, cx)))
                    .into_any_element(),
            );
            actions.push(
                Button::icon("diff-next-hunk", IconName::ChevronDown)
                    .size(ButtonSize::Small)
                    .tooltip("Next hunk")
                    .shortcut("⌥↓")
                    .on_click(cx.listener(|this, _, _, cx| this.step_hunk(true, cx)))
                    .into_any_element(),
            );
            actions.push(separator(colors));
        }
        if !self.compact && self.multi_file() && self.files.len() > 1 {
            actions.push(
                Button::icon("diff-expand-all", IconName::ArrowsOut)
                    .size(ButtonSize::Small)
                    .tooltip("Expand all")
                    .on_click(cx.listener(|this, _, _, cx| this.set_all_files_collapsed(false, cx)))
                    .into_any_element(),
            );
            actions.push(
                Button::icon("diff-collapse-all", IconName::ArrowsIn)
                    .size(ButtonSize::Small)
                    .tooltip("Collapse all")
                    .on_click(cx.listener(|this, _, _, cx| this.set_all_files_collapsed(true, cx)))
                    .into_any_element(),
            );
            actions.push(separator(colors));
        }
        for (layout, icon, tooltip) in [(Layout::Unified, IconName::Rows, "Unified view"), (Layout::Split, IconName::Columns, "Split view")] {
            actions.push(
                Button::icon(SharedString::from(format!("diff-layout-{}", layout.setting())), icon)
                    .size(ButtonSize::Small)
                    .active(self.layout == layout)
                    .tooltip(tooltip)
                    .on_click(cx.listener(move |this, _, _, cx| this.set_layout(layout, cx)))
                    .into_any_element(),
            );
        }
        actions.push(
            Button::icon("diff-search", IconName::Search)
                .size(ButtonSize::Small)
                .active(self.find.is_some())
                .tooltip("Search changes")
                .on_click(cx.listener(|this, _, window, cx| this.toggle_find(window, cx)))
                .into_any_element(),
        );
        actions.push(
            Button::icon("diff-actions", IconName::Dots)
                .size(ButtonSize::Small)
                .tooltip("Diff actions")
                .on_click(cx.listener(|this, event: &ClickEvent, window, cx| {
                    let position = event.position();
                    this.show_actions_menu(point(position.x, position.y + px(8.)), window, cx)
                }))
                .into_any_element(),
        );
        if let (Some(_), Some(file)) = (self.target.path(), self.files.first()) {
            actions.push(separator(colors));
            match self.target {
                DiffTarget::Working { .. } => actions.push(
                    Button::new("diff-stage-file", "Stage file")
                        .leading_icon(IconName::Plus)
                        .size(ButtonSize::Small)
                        .disabled(self.busy)
                        .on_click(cx.listener(|this, _, _, cx| this.set_file_staged(0, true, cx)))
                        .into_any_element(),
                ),
                DiffTarget::Staged { .. } => actions.push(
                    Button::new("diff-unstage-file", "Unstage file")
                        .leading_icon(IconName::Minus)
                        .size(ButtonSize::Small)
                        .disabled(self.busy)
                        .on_click(cx.listener(|this, _, _, cx| this.set_file_staged(0, false, cx)))
                        .into_any_element(),
                ),
                _ => {}
            }
            if file.status != model::FileStatus::Deleted {
                actions.push(
                    Button::icon("diff-open-file", IconName::FileText)
                        .size(ButtonSize::Small)
                        .tooltip("Open file")
                        .on_click(cx.listener(|this, _, _, cx| this.open_file(0, None, cx)))
                        .into_any_element(),
                );
            }
        }
        // No Reload: a working-tree or index diff follows the repository and the window coming
        // back to the front (`build`), and a commit's diff never changes.

        if self.compact {
            let title = div().flex().min_w_0().overflow_hidden().children(diff_numbers(additions, deletions, colors)).into_any_element();
            return Header { icon: None, title, detail: None, actions };
        }
        let mut detail = div().flex().items_center().gap(ui::metrics::space());
        if let DiffTarget::Commit { commit } = &self.target {
            detail = detail.child(div().font_family(typography::MONO_FONT).child(crate::target::short_hash(commit).to_string()));
        }
        if self.multi_file() {
            // A file staged and edited again is listed once in each group, and counted once.
            let count = self.files.iter().map(|file| &file.path).collect::<HashSet<_>>().len();
            detail = detail.child(format!("{count} changed file{}", if count == 1 { "" } else { "s" }));
        }
        let detail = detail.children(diff_numbers(additions, deletions, colors));
        Header {
            icon: Some(if matches!(self.target, DiffTarget::Commit { .. } | DiffTarget::CommitFile { .. }) { IconName::GitCommit } else { IconName::GitBranch }),
            title,
            detail: Some(detail.into_any_element()),
            actions,
        }
    }

    fn show_actions_menu(&mut self, position: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let this = cx.entity().downgrade();
        let mut entries: Vec<MenuEntry> = Vec::new();
        let active = self.multibuffer.top_section().or_else(|| (self.files.len() == 1).then_some(0));
        if let (Some(commit), Some(file)) = (self.commit_hash(), active.filter(|&file| self.files.get(file).is_some_and(|file| file.status != model::FileStatus::Deleted))) {
            let view = this.clone();
            entries.push(
                MenuItem::new(format!("Open file at {}", crate::target::short_hash(commit)))
                    .on_select(move |_, cx| {
                        view.update(cx, |this, cx| this.open_file_at_commit(file, cx)).ok();
                    })
                    .into(),
            );
        }
        if let Some(url) = self.github_url.clone() {
            entries.push(MenuItem::new("View on GitHub").icon(IconName::Github).external().on_select(move |_, cx| cx.open_url(&url)).into());
        }
        entries.push(
            MenuItem::new(if self.show_whitespace { "Hide whitespace" } else { "Show whitespace" })
                .on_select(move |_, cx| {
                    this.update(cx, |this, cx| {
                        this.show_whitespace = !this.show_whitespace;
                        cx.notify();
                    })
                    .ok();
                })
                .into(),
        );
        self.open_menu = Some(OpenMenu::new("diff-actions", entries, position, Anchor::TopRight, window, cx, |this: &mut Self, _| this.open_menu = None));
        cx.notify();
    }

    fn side_label(&self) -> Option<String> {
        match &self.target {
            DiffTarget::Working { .. } => Some("Working tree".into()),
            DiffTarget::Staged { .. } => Some("Staged".into()),
            DiffTarget::CommitFile { commit, .. } => Some(format!("at {}", crate::target::short_hash(commit))),
            _ => None,
        }
    }

    fn render_entry(&mut self, index: usize, cx: &mut Context<Self>) -> AnyElement {
        match self.multibuffer.entry(index) {
            Some(Entry::Header(file)) => {
                let mut header = self.render_file_header(file, cx);
                if let Some(title) = self.group_title(file, cx) {
                    header = div().flex().flex_col().w_full().child(title).child(header).into_any_element();
                }
                let header = self.multibuffer.separated(file, header, cx);
                div().w_full().on_mouse_move(self.track_hunk(None, cx)).child(header).into_any_element()
            }
            Some(Entry::Row(file, row)) => match self.file_ranges.get(file) {
                Some(range) => self.render_row(range.start + row, cx),
                None => div().into_any_element(),
            },
            _ => div().into_any_element(),
        }
    }

    fn render_row(&mut self, index: usize, cx: &mut Context<Self>) -> AnyElement {
        let colors = cx.theme().colors.clone();
        let Some(row) = self.rows.get(index).cloned() else { return div().into_any_element() };
        match row {
            Row::File { .. } => div().into_any_element(),
            Row::Gap { file, gap, lines } => self.render_gap(file, gap, lines, &colors, cx),
            Row::Line { file, hunk, cell } => self.render_unified_line(index, file, hunk, &cell, &colors, cx),
            Row::Split { file, hunk, left, right } => self.render_split_line(index, file, hunk, left.as_ref(), right.as_ref(), &colors, cx),
            Row::Notice { file, notice } => self.render_notice(file, notice, &colors, cx),
        }
    }

    /// A file's multibuffer header; its name opens the file when the diff's new side is on disk.
    fn group_title(&self, file: usize, cx: &App) -> Option<AnyElement> {
        if !matches!(self.target, DiffTarget::WorkingTree { .. }) {
            return None;
        }
        let staged = *self.sides.get(file)?;
        if file > 0 && self.sides.get(file - 1) == Some(&staged) {
            return None;
        }
        let colors = &cx.theme().colors;
        let count = self.sides.iter().filter(|&&side| side == staged).count();
        Some(
            div()
                .flex()
                .items_center()
                .gap(ui::metrics::space())
                .h(px(28.))
                .px(ui::metrics::space_lg())
                .bg(colors.background)
                .font_family(typography::ui_font())
                .text_size(typography::text_sm())
                .font_weight(typography::MEDIUM)
                .text_color(colors.muted_foreground)
                .child(if staged { "Staged Changes" } else { "Changes" })
                .child(div().text_color(colors.subtle_foreground).child(count.to_string()))
                .into_any_element(),
        )
    }

    fn render_file_header(&self, index: usize, cx: &mut Context<Self>) -> AnyElement {
        let Some(file) = self.files.get(index) else { return div().into_any_element() };
        let deleted = file.status == model::FileStatus::Deleted;
        let open: Option<multibuffer::OpenHandler<Self>> = if !deleted && self.target.is_editable() {
            Some(Rc::new(move |this: &mut Self, _: &mut Window, cx: &mut Context<Self>| this.open_file(index, None, cx)))
        } else if !deleted && self.commit_hash().is_some() {
            Some(Rc::new(move |this: &mut Self, _: &mut Window, cx: &mut Context<Self>| this.open_file_at_commit(index, cx)))
        } else if let Some(path) = self.patch_file(index).filter(|_| !deleted) {
            Some(Rc::new(move |_: &mut Self, _: &mut Window, cx: &mut Context<Self>| workbench_api::open_file(cx, path.clone(), None)))
        } else {
            None
        };
        let mut actions = Vec::new();
        // A rename with no edits has no hunk to stage or unstage; the file is the unit.
        if let (DiffTarget::WorkingTree { .. }, Some(&staged)) = (&self.target, self.sides.get(index))
            && file.hunks().is_empty()
        {
            let (id, icon, label, tone) =
                if staged { ("unstage-file", IconName::Minus, "Unstage", ButtonTone::Danger) } else { ("stage-file", IconName::Plus, "Stage", ButtonTone::Success) };
            actions.push(
                Button::new(SharedString::from(format!("{id}-{index}")), label)
                    .leading_icon(icon)
                    .size(ButtonSize::XSmall)
                    .variant(ButtonVariant::Ghost)
                    .tone(tone)
                    .disabled(self.busy)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.set_file_staged(index, !staged, cx)
                    }))
                    .into_any_element(),
            );
        }
        let header = self.multibuffer.render_header(index, actions, open, cx);
        if deleted { return header; }
        if let Some(hash) = self.commit_hash() {
            let title = crate::commit_file::title(hash, &file.path);
            let id = crate::file_at_commit_id(Some(&self.root), hash, &file.path);
            let drag = ui::DraggedResource::new(crate::FILE_AT_COMMIT_KIND, id, title.clone(), title, IconName::GitCommit);
            return div().id(("diff-file-drag", index)).on_drag(drag, |drag, _, _, cx| drag.preview(cx)).child(header).into_any_element();
        }
        let path = if self.target.is_editable() { Some(self.root.join(&file.path)) } else { self.patch_file(index) };
        let Some(path) = path else { return header };
        div().id(("diff-file-drag", index))
            .on_drag(ui::DraggedEntry::file(&path), ui::DraggedEntry::preview)
            .child(header).into_any_element()
    }

    /// A hunk's actions, over the right end of its first changed row while the pointer is on
    /// the hunk or navigation went to it: the hunk has no header of its own to carry them.
    fn render_hunk_actions(&self, row: usize, file_index: usize, hunk_index: usize, tint: Option<Hsla>, colors: &ThemeColors, cx: &mut Context<Self>) -> Option<AnyElement> {
        let current = self.current_hunk.and_then(|first| self.hunk_at(first)) == Some((file_index, hunk_index));
        let shown = self.hovered_hunk == Some((file_index, hunk_index)) || current;
        if !shown || self.action_rows.binary_search(&row).is_err() {
            return None;
        }
        let file = self.files.get(file_index)?;
        let hunk = file.hunks().get(hunk_index)?;
        let line = hunk.first_changed_line();
        let file_target = self.file_target(file_index);
        let button = |id: &str, icon: IconName, tooltip: String| {
            Button::icon(SharedString::from(format!("{id}-{file_index}-{hunk_index}")), icon).size(ButtonSize::XSmall).tooltip(tooltip).disabled(self.busy)
        };
        let mut actions: Vec<AnyElement> = Vec::new();
        if git::allows(&file_target, file, HunkAction::Stage) {
            actions.push(
                button("stage-hunk", IconName::Plus, "Stage hunk".into())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.run_hunk_action(file_index, hunk_index, HunkAction::Stage, cx)
                    }))
                    .into_any_element(),
            );
        }
        if git::allows(&file_target, file, HunkAction::Unstage) {
            actions.push(
                button("unstage-hunk", IconName::Minus, "Unstage hunk".into())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.run_hunk_action(file_index, hunk_index, HunkAction::Unstage, cx)
                    }))
                    .into_any_element(),
            );
        }
        if git::allows(&file_target, file, HunkAction::Discard) {
            actions.push(
                button("discard-hunk", IconName::ArrowCounterClockwise, "Discard hunk".into())
                    .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                        cx.stop_propagation();
                        let position = event.position();
                        this.confirm_discard(file_index, hunk_index, point(position.x, position.y + px(8.)), window, cx)
                    }))
                    .into_any_element(),
            );
        }
        if file.status != model::FileStatus::Deleted && matches!(file_target, DiffTarget::Working { .. } | DiffTarget::Staged { .. }) {
            actions.push(
                button("open-hunk", IconName::FileText, format!("Open at line {line}"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.open_file(file_index, Some(line), cx);
                    }))
                    .into_any_element(),
            );
        }
        if actions.is_empty() {
            return None;
        }
        // Opaque, in the line's own colour, so the code under it does not show through.
        Some(
            div()
                .absolute()
                .top_0()
                .right(px(8.))
                .h(line_height())
                .bg(colors.background)
                .child(div().flex().items_center().h_full().px(ui::metrics::space_xs()).when_some(tint, |this, tint| this.bg(tint)).children(actions))
                .into_any_element(),
        )
    }

    /// Which hunk the pointer is on, followed as it moves rather than as rows slide under it:
    /// a scroll would otherwise flash each hunk's actions in turn.
    fn track_hunk(&self, hunk: Option<(usize, usize)>, cx: &mut Context<Self>) -> impl Fn(&gpui::MouseMoveEvent, &mut Window, &mut App) + 'static {
        cx.listener(move |this, _: &gpui::MouseMoveEvent, _, cx| {
            if this.hovered_hunk != hunk {
                this.hovered_hunk = hunk;
                cx.notify();
            }
        })
    }

    /// A row of the diff: a row of a hunk shows the hunk's actions while the pointer is on it.
    #[allow(clippy::too_many_arguments)]
    fn hunk_row(&self, base: gpui::Div, row: usize, file: usize, hunk: Option<usize>, tint: Option<Hsla>, colors: &ThemeColors, cx: &mut Context<Self>) -> AnyElement {
        base.relative()
            .on_mouse_move(self.track_hunk(hunk.map(|hunk| (file, hunk)), cx))
            .children(hunk.and_then(|hunk| self.render_hunk_actions(row, file, hunk, tint, colors, cx)))
            .into_any_element()
    }

    /// Unchanged lines still folded: how many, the code they lead into, and buttons that show
    /// them from either end, `EXPAND_STEP` at a time. A click elsewhere on the row shows them all.
    fn render_gap(&self, file: usize, gap: usize, lines: u32, colors: &ThemeColors, cx: &mut Context<Self>) -> AnyElement {
        let hunks = self.files.get(file).map_or(&[][..], |file| file.hunks());
        let unfolds = self.files.get(file).is_some_and(|file| file.has_text());
        let context = hunks.get(gap).map(|hunk| hunk.context().to_string()).filter(|context| !context.is_empty());
        let (down, up) = (unfolds && gap > 0, unfolds && gap < hunks.len());
        let step = model::EXPAND_STEP.min(lines);
        let track = self.track_hunk(None, cx);
        let expand = |id: &str, icon: IconName, tooltip: String, expand: Expand| {
            Button::icon(SharedString::from(format!("{id}-{file}-{gap}")), icon)
                .size(ButtonSize::XSmall)
                .tooltip(tooltip)
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.toggle(|folds| folds.expand(file, gap, expand), cx)
                }))
        };
        let (accent, hover) = (colors.accent, colors.foreground);
        div()
            .id(SharedString::from(format!("gap-{file}-{gap}")))
            .on_mouse_move(track)
            .flex()
            .items_center()
            .gap(ui::metrics::space_md())
            .w_full()
            .h(px(28.))
            .bg(colors.surface)
            .text_size(typography::text_caption())
            .text_color(colors.subtle_foreground)
            .when(unfolds, |this| this.hover(move |style| style.bg(accent).text_color(hover)))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .w(number_width())
                    .items_center()
                    .justify_center()
                    .when(down, |this| this.child(expand("gap-down", IconName::ChevronDown, format!("Show {step} more below"), Expand::Down)))
                    .when(up, |this| this.child(expand("gap-up", IconName::ChevronUp, format!("Show {step} more above"), Expand::Up))),
            )
            .child(div().flex_none().child(format!("{} unchanged {}", lines, if lines == 1 { "line" } else { "lines" })))
            .children(context.map(|context| div().flex_1().min_w_0().truncate().font_family(typography::MONO_FONT).text_color(colors.muted_foreground).child(context)))
            .when(unfolds, |this| {
                this.tooltip(ui::Tooltip::text(format!("Show all {lines} lines")))
                    .on_click(cx.listener(move |this, _, _, cx| this.toggle(|folds| folds.expand(file, gap, Expand::All), cx)))
            })
            .into_any_element()
    }

    /// The line number in the gutter; clicking opens the file there.
    fn number(&self, id: ElementId, file: usize, value: Option<u32>, open_at: Option<u32>, colors: &ThemeColors, cx: &mut Context<Self>) -> AnyElement {
        let hover = colors.foreground;
        let clickable = open_at.is_some() && self.can_open_lines(file);
        div()
            .id(id)
            .flex_none()
            .w(number_width())
            .pr(ui::metrics::space_md())
            .text_right()
            .text_color(colors.subtle_foreground)
            .children(value.map(|value| value.to_string()))
            .when(clickable, |this| {
                this.hover(move |style| style.text_color(hover)).on_click(cx.listener(move |this, _, _, cx| this.open_file(file, open_at, cx)))
            })
            .into_any_element()
    }

    /// Lines open the file in the working tree, which matches the diff's new side only for
    /// working and staged diffs.
    fn can_open_lines(&self, file: usize) -> bool {
        self.target.is_editable() && self.files.get(file).is_some_and(|file| file.status != model::FileStatus::Deleted)
    }

    /// A line's fill, its changed words' fill and the colour of the bar that marks a change.
    fn line_colors(kind: LineKind, colors: &ThemeColors) -> (Option<Hsla>, Hsla, Option<Hsla>) {
        match kind {
            LineKind::Added => (Some(colors.git_added.opacity(0.12)), colors.git_added.opacity(0.32), Some(colors.git_added)),
            LineKind::Removed => (Some(colors.git_deleted.opacity(0.12)), colors.git_deleted.opacity(0.32), Some(colors.git_deleted)),
            _ => (None, colors.accent, None),
        }
    }

    fn change_bar(color: Option<Hsla>) -> gpui::Div {
        div().flex_none().w(px(16.)).h_full().children(color.map(|color| div().w(px(3.)).h_full().bg(color)))
    }

    #[allow(clippy::too_many_arguments)]
    fn text(&self, row: usize, side: u8, cell: &Cell, word_bg: Hsla, found: Vec<(Range<usize>, bool)>, syntax: Vec<(Range<usize>, Hsla)>, colors: &ThemeColors, cx: &mut Context<Self>) -> AnyElement {
        let raw = cell.text.strip_suffix('\r').unwrap_or(&cell.text);
        let selected = self.text_selection.and_then(|selection| selection.range_in(row, side, raw.len()));
        let found_ranges: Vec<Range<usize>> = found.iter().map(|(range, _)| range.clone()).collect();
        let draw = |ranges: &[Range<usize>]| if self.show_whitespace { visible_whitespace(raw, ranges) } else { display_text(raw, ranges) };
        let (text, ranges) = draw(&cell.words);
        let (_, found_ranges) = draw(&found_ranges);
        let mut highlights: Vec<_> = ranges.into_iter().map(|range| (range, HighlightStyle { background_color: Some(word_bg), ..Default::default() })).collect();
        if !found_ranges.is_empty() {
            let currents: Vec<bool> = found.iter().filter(|(range, _)| !range.is_empty()).map(|(_, current)| *current).collect();
            let found: Vec<_> = found_ranges
                .into_iter()
                .zip(currents)
                .map(|(range, current)| (range, HighlightStyle { background_color: Some(colors.warning.opacity(if current { 0.7 } else { 0.3 })), ..Default::default() }))
                .collect();
            highlights = merge_highlights(highlights, found);
        }
        if !syntax.is_empty() {
            let syntax: Vec<(Range<usize>, Hsla)> =
                syntax.into_iter().filter_map(|(range, color)| draw(std::slice::from_ref(&range)).1.into_iter().next().map(|range| (range, color))).collect();
            highlights = crate::highlight::layer(&syntax, &highlights);
        }
        if let Some(selected) = selected {
            let selected = draw(std::slice::from_ref(&selected)).1;
            let selected = selected.into_iter().map(|range| (range, HighlightStyle { background_color: Some(colors.selection), ..Default::default() })).collect();
            highlights = merge_highlights(highlights, selected);
        }
        let text = if text.is_empty() { " ".to_string() } else { text };
        let styled = StyledText::new(text).with_highlights(highlights);
        let (down, moved) = (styled.layout().clone(), styled.layout().clone());
        let styled = div().flex_none().relative().left(-self.scroll_x).child(styled);
        div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .items_center()
            .overflow_hidden()
            .pr(ui::metrics::space_xl())
            .text_color(colors.foreground)
            .cursor(gpui::CursorStyle::IBeam)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| {
                    let drawn = down.index_for_position(event.position).unwrap_or_else(|index| index);
                    this.select_text(row, side, drawn, SelectPhase::Start { extend: event.modifiers.shift }, cx);
                }),
            )
            .on_mouse_move(cx.listener(move |this, event: &gpui::MouseMoveEvent, _, cx| {
                if event.pressed_button != Some(MouseButton::Left) {
                    return;
                }
                let drawn = moved.index_for_position(event.position).unwrap_or_else(|index| index);
                this.select_text(row, side, drawn, SelectPhase::Drag, cx);
            }))
            .child(styled)
            .into_any_element()
    }

    /// How far the widest line runs past the cell its text is drawn in, in a list `viewport` wide.
    fn text_overhang(&self, viewport: Pixels, window: &Window) -> Pixels {
        let text_system = window.text_system();
        let size = typography::text_sm();
        let column = text_system.advance(text_system.resolve_font(&gpui::font(typography::MONO_FONT)), size, 'm').map(|advance| advance.width).unwrap_or(size * 0.6);
        let sign = px(16.);
        let cell = match self.layout {
            Layout::Unified => viewport - number_width() * 2. - sign,
            Layout::Split => (viewport - px(1.)) / 2. - number_width() - sign,
        };
        let padding = px(16.);
        (column * self.widest_line as f32 + padding - cell).max(px(0.))
    }

    fn on_wheel(&mut self, event: &gpui::ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.max_scroll_x <= px(0.) {
            return;
        }
        let Some(delta) = sideways(event.delta.pixel_delta(line_height()), event.modifiers.shift) else { return };
        cx.stop_propagation();
        let next = (self.scroll_x - delta).clamp(px(0.), self.max_scroll_x);
        if next != self.scroll_x {
            self.scroll_x = next;
            cx.notify();
        }
    }

    fn line_base(colors: &ThemeColors) -> gpui::Div {
        div()
            .flex()
            .items_center()
            .h(line_height())
            .w_full()
            .font_family(typography::MONO_FONT)
            .text_size(typography::text_sm())
            .line_height(relative(1.5))
            .whitespace_nowrap()
            .text_color(colors.foreground)
    }

    fn render_unified_line(&self, row: usize, file: usize, hunk: Option<usize>, cell: &Cell, colors: &ThemeColors, cx: &mut Context<Self>) -> AnyElement {
        let (bg, word_bg, bar) = Self::line_colors(cell.kind, colors);
        let open_at = cell.new.or(cell.old);
        let line = Self::line_base(colors)
            .when_some(bg, |this, bg| this.bg(bg))
            .child(self.number(ElementId::NamedInteger("old".into(), row as u64), file, cell.old, open_at, colors, cx))
            .child(self.number(ElementId::NamedInteger("new".into(), row as u64), file, cell.new, open_at, colors, cx))
            .child(Self::change_bar(bar))
            .child(self.text(row, 0, cell, word_bg, self.find_ranges(row, 0), self.syntax_colors(file, cell, false, cx), colors, cx));
        self.hunk_row(line, row, file, hunk, bg, colors, cx)
    }

    #[allow(clippy::too_many_arguments)]
    fn render_split_line(&self, row: usize, file: usize, hunk: Option<usize>, left: Option<&Cell>, right: Option<&Cell>, colors: &ThemeColors, cx: &mut Context<Self>) -> AnyElement {
        let side = |this: &Self, id: &'static str, cell: Option<&Cell>, old_side: bool, cx: &mut Context<Self>| -> AnyElement {
            let half = div().flex().flex_1().min_w_0().h_full().items_center().overflow_hidden();
            match cell {
                Some(cell) => {
                    let (bg, word_bg, bar) = Self::line_colors(cell.kind, colors);
                    let number = if old_side { cell.old } else { cell.new };
                    let open_at = if old_side { None } else { cell.new };
                    half.when_some(bg, |this, bg| this.bg(bg))
                        .child(this.number(ElementId::NamedInteger(id.into(), row as u64), file, number, open_at, colors, cx))
                        .child(Self::change_bar(bar))
                        .child(this.text(row, if old_side { 0 } else { 1 }, cell, word_bg, this.find_ranges(row, if old_side { 0 } else { 1 }), this.syntax_colors(file, cell, old_side, cx), colors, cx))
                        .into_any_element()
                }
                None => half.bg(colors.surface.opacity(0.6)).into_any_element(),
            }
        };
        let line = Self::line_base(colors)
            .child(side(self, "left", left, true, cx))
            .child(div().flex_none().w(px(1.)).h_full().bg(colors.divider))
            .child(side(self, "right", right, false, cx));
        let tint = match right {
            Some(cell) => Self::line_colors(cell.kind, colors).0,
            None => Some(colors.surface.opacity(0.6)),
        };
        self.hunk_row(line, row, file, hunk, tint, colors, cx)
    }

    fn render_notice(&self, file: usize, notice: Notice, colors: &ThemeColors, cx: &mut Context<Self>) -> AnyElement {
        let message = |text: &str| {
            div()
                .flex()
                .items_center()
                .justify_center()
                .w_full()
                .h(px(56.))
                .text_size(typography::text_sm())
                .text_color(colors.subtle_foreground)
                .child(text.to_string())
                .into_any_element()
        };
        match notice {
            Notice::Binary => message("Binary file not shown"),
            Notice::Unavailable => message("GitHub did not provide a patch for this file"),
            Notice::NoContent => message("No content changes"),
            Notice::Truncated => message(&format!("Diff truncated after {} lines to keep the view responsive", model::MAX_LINES)),
            Notice::Image => match self.files.get(file).map(|file| (&file.content, file.path.clone())) {
                Some((FileContent::Image { old, new }, path)) => div()
                    .flex()
                    .flex_col()
                    .child(self.render_zoom_bar(colors, cx))
                    .child(render_image_diff(&path, old.as_ref(), new.as_ref(), self.image_zoom, colors))
                    .into_any_element(),
                _ => message("Image not available"),
            },
        }
    }
}

/// The widest line among `rows` in monospace columns: a tab is the four it is drawn as, and a
/// character outside ASCII counts as two so a line of full-width text is never left cut short.
fn widest_line(rows: &[Row]) -> usize {
    let columns = |cell: &Cell| cell.text.trim_end_matches('\r').chars().map(|ch| if ch == '\t' { 4 } else if ch.is_ascii() { 1 } else { 2 }).sum::<usize>();
    rows.iter()
        .map(|row| match row {
            Row::Line { cell, .. } => columns(cell),
            Row::Split { left, right, .. } => left.iter().chain(right).map(columns).max().unwrap_or(0),
            _ => 0,
        })
        .max()
        .unwrap_or(0)
}

/// How far a wheel event moves the text sideways: a swipe more across than along, or the wheel
/// with Shift held. `None` for a vertical one, which is the list's.
fn sideways(delta: Point<Pixels>, shift: bool) -> Option<Pixels> {
    if shift && delta.x == px(0.) {
        return (delta.y != px(0.)).then_some(delta.y);
    }
    (delta.x.abs() > delta.y.abs()).then_some(delta.x)
}

/// Word highlights with search highlights over them: where they overlap the search one wins, as
/// StyledText needs ranges that do not overlap.
fn merge_highlights(words: Vec<(Range<usize>, HighlightStyle)>, found: Vec<(Range<usize>, HighlightStyle)>) -> Vec<(Range<usize>, HighlightStyle)> {
    let mut out: Vec<(Range<usize>, HighlightStyle)> = Vec::new();
    for (range, style) in words {
        let mut pieces = vec![range];
        for (cut, _) in &found {
            pieces = pieces
                .into_iter()
                .flat_map(|piece| {
                    let before = piece.start..piece.end.min(cut.start);
                    let after = piece.start.max(cut.end)..piece.end;
                    [before, after].into_iter().filter(|part| part.start < part.end)
                })
                .collect();
        }
        out.extend(pieces.into_iter().map(|piece| (piece, style)));
    }
    out.extend(found);
    out.sort_by_key(|(range, _)| range.start);
    out
}

fn separator(colors: &ThemeColors) -> AnyElement {
    div().flex_none().w(px(1.)).h(px(16.)).mx(ui::metrics::space_sm()).bg(colors.divider).into_any_element()
}

fn model_plural(count: usize, word: &str) -> String {
    format!("{count} {word}{}", if count == 1 { "" } else { "s" })
}

fn format_bytes(bytes: usize) -> String {
    util::format::file_size(bytes as u64)
}

impl DiffView {
    /// Zoom out, the zoom level and zoom in over an image diff (`ImageDiffViewer`).
    fn render_zoom_bar(&self, colors: &ThemeColors, cx: &mut Context<Self>) -> AnyElement {
        let zoom = self.image_zoom;
        div()
            .flex()
            .items_center()
            .justify_end()
            .gap(ui::metrics::space_sm())
            .px(ui::metrics::space_lg())
            .pt(ui::metrics::space_md())
            .child(
                Button::icon("diff-image-zoom-out", IconName::ZoomOut)
                    .size(ButtonSize::Small)
                    .variant(ButtonVariant::Ghost)
                    .tooltip("Zoom out")
                    .disabled(zoom <= model::MIN_IMAGE_ZOOM)
                    .on_click(cx.listener(|this, _, _, cx| this.set_image_zoom(this.image_zoom - model::IMAGE_ZOOM_STEP, cx))),
            )
            .child(
                div()
                    .min_w(px(40.))
                    .text_center()
                    .text_size(typography::text_caption())
                    .text_color(colors.subtle_foreground)
                    .child(format!("{}%", (zoom * 100.).round())),
            )
            .child(
                Button::icon("diff-image-zoom-in", IconName::ZoomIn)
                    .size(ButtonSize::Small)
                    .variant(ButtonVariant::Ghost)
                    .tooltip("Zoom in")
                    .disabled(zoom >= model::MAX_IMAGE_ZOOM)
                    .on_click(cx.listener(|this, _, _, cx| this.set_image_zoom(this.image_zoom + model::IMAGE_ZOOM_STEP, cx))),
            )
            .into_any_element()
    }

    fn set_image_zoom(&mut self, zoom: f32, cx: &mut Context<Self>) {
        self.image_zoom = model::clamp_image_zoom(zoom);
        self.multibuffer.list().remeasure();
        cx.notify();
    }
}

fn zoomed_image(image: Arc<gpui::Image>, size: Option<(u32, u32)>, zoom: f32) -> AnyElement {
    let image = img(image).flex_none().object_fit(gpui::ObjectFit::Contain);
    match size {
        Some(size) => {
            let (width, height) = model::image_display_size(size, zoom);
            image.w(px(width)).h(px(height)).into_any_element()
        }
        None => image.max_w_full().max_h(px(model::IMAGE_MAX_HEIGHT * zoom)).into_any_element(),
    }
}

/// Before and after, side by side, with their sizes; as Athas's `git-diff-image`.
fn render_image_diff(path: &str, old: Option<&ImageSide>, new: Option<&ImageSide>, zoom: f32, colors: &ThemeColors) -> AnyElement {
    let format = git::image_format(path);
    let panel = |label: &'static str, side: Option<&ImageSide>, tone: Hsla| {
        let body: AnyElement = match (side, format) {
            (Some(side), Some(format)) => {
                let image = Arc::new(gpui::Image::from_bytes(format, side.bytes.as_ref().clone()));
                div()
                    .flex()
                    .flex_1()
                    .min_h(px(120.))
                    .items_center()
                    .justify_center()
                    .relative()
                    .p(ui::metrics::space_lg())
                    .child(ui::checkerboard(colors))
                    .overflow_hidden()
                    .child(zoomed_image(image, side.size, zoom))
                    .into_any_element()
            }
            _ => div()
                .flex()
                .flex_1()
                .min_h(px(120.))
                .items_center()
                .justify_center()
                .text_size(typography::text_sm())
                .text_color(colors.subtle_foreground)
                .child(if side.is_none() { "None" } else { "Preview not available" })
                .into_any_element(),
        };
        let detail = side.map(|side| match side.size {
            Some((width, height)) => format!("{width} × {height} · {}", format_bytes(side.bytes.len())),
            None => format_bytes(side.bytes.len()),
        });
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .rounded(ui::metrics::radius_lg())
            .border_1()
            .border_color(colors.divider)
            .overflow_hidden()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(ui::metrics::space_md())
                    .h(px(28.))
                    .px(px(10.))
                    .border_b_1()
                    .border_color(colors.divider)
                    .text_size(typography::text_caption())
                    .child(div().font_weight(typography::MEDIUM).text_color(tone).child(label))
                    .children(detail.map(|detail| div().text_color(colors.subtle_foreground).child(detail))),
            )
            .child(body)
    };
    div()
        .flex()
        .gap(ui::metrics::space_lg())
        .p(ui::metrics::space_lg())
        .child(panel("Before", old, colors.git_deleted))
        .child(panel("After", new, colors.git_added))
        .into_any_element()
}

impl Render for DiffView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors.clone();
        let container = div()
            .id("git-diff-view")
            .key_context(KEY_CONTEXT)
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::on_next_hunk))
            .on_action(cx.listener(Self::on_previous_hunk))
            .on_action(cx.listener(Self::on_toggle_layout))
            .on_action(cx.listener(Self::on_reload))
            .on_action(cx.listener(Self::on_find))
            .on_action(cx.listener(Self::on_find_next))
            .on_action(cx.listener(Self::on_find_previous))
            .on_action(cx.listener(Self::on_copy_selection))
            .on_action(cx.listener(Self::on_select_all_lines))
            .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, _| {
                if let Some(selection) = &mut this.text_selection {
                    selection.selecting = false;
                }
            }))
            // Not when something inside took the click's focus (the file filter, the file list): that
            // would take it straight back.
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, window, cx| {
                if !window.default_prevented() {
                    window.focus(&this.focus_handle, cx)
                }
            }))
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .min_h_0()
            .card_fill(cx)
            .font_family(typography::ui_font())
            .text_color(colors.foreground);
        let error = self.error.clone().map(|error| {
            div()
                .flex()
                .items_center()
                .gap(ui::metrics::space_md())
                .px(ui::metrics::space_lg())
                .py(ui::metrics::space())
                .bg(colors.destructive_soft)
                .text_size(typography::text_sm())
                .text_color(colors.destructive)
                .child(div().flex_1().min_w_0().child(error))
                .child(Button::icon("diff-error-close", IconName::X).size(ButtonSize::XSmall).on_click(cx.listener(|this, _, _, cx| {
                    this.error = None;
                    cx.notify();
                })))
        });
        let body = match &self.state {
            State::Loading => fill_message("Loading diff…", None, IconName::GitDiff, None),
            State::Failed(error) => fill_message(
                "Could not read the diff",
                Some(error.clone()),
                IconName::WarningCircle,
                Some(Button::new("diff-retry", "Retry").size(ButtonSize::Small).on_click(cx.listener(|this, _, _, cx| this.load(cx))).into_any_element()),
            ),
            State::Ready => {
                let header = self.render_header(&colors, cx);
                let body = if self.files.is_empty() {
                    fill_message(
                        "No changes",
                        Some(match &self.target {
                            DiffTarget::Working { .. } => "This file has no unstaged changes.".into(),
                            DiffTarget::Staged { .. } => "This file has no staged changes.".into(),
                            DiffTarget::WorkingTree { scope } => format!("No {}.", scope.empty_label()).into(),
                            _ => "Nothing changed.".into(),
                        }),
                        IconName::CheckCircle,
                        None,
                    )
                } else {
                    let state = self.multibuffer.list().clone();
                    // Not before the list has a width: its first layout would send the text home.
                    let viewport = state.viewport_bounds().size.width;
                    if viewport > px(0.) {
                        self.max_scroll_x = self.text_overhang(viewport, window);
                        self.scroll_x = self.scroll_x.clamp(px(0.), self.max_scroll_x);
                    }
                    ui::with_scrollbar(
                        list(state.clone(), cx.processor(|this, index: usize, _window, cx| this.render_entry(index, cx))).flex_1().size_full(),
                        ui::Scrollbar::list("diff-scrollbar", &state),
                    )
                    .size_full()
                    .id("diff-rows")
                    .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                        if !*hovered && this.hovered_hunk.take().is_some() {
                            cx.notify();
                        }
                    }))
                    // Over the list, so it hears the wheel before the list does and can keep a
                    // sideways swipe from also moving the list by its slight vertical part.
                    .child(div().absolute().top_0().left_0().size_full().on_scroll(cx.listener(Self::on_wheel)))
                    .into_any_element()
                };
                let sticky = self.multibuffer.sticky_section().map(|file| self.render_file_header(file, cx));
                let overlay = self.render_find(&colors, cx);
                let surface = self.multibuffer.render(Some(header), body, sticky, overlay, cx);
                let banner = crate::diff_banner(&self.target, cx).map(|banner| banner(&self.target, window, cx));
                div().flex().flex_col().size_full().min_h_0().children(error).children(banner).child(surface).into_any_element()
            }
        };
        container.child(div().flex().flex_col().flex_1().min_h_0().child(body)).children(self.open_menu.as_ref().map(|menu| menu.render()))
    }
}

impl DiffView {
    /// The search popover over the top right of the diff.
    fn render_find(&self, colors: &ThemeColors, cx: &mut Context<Self>) -> Option<AnyElement> {
        let find = self.find.as_ref()?;
        let theme = cx.theme().clone();
        let label = if find.query.is_empty() {
            None
        } else if find.invalid {
            Some("Invalid expression".to_string())
        } else if find.matches.is_empty() {
            Some("No results".to_string())
        } else {
            Some(match find.current {
                Some(current) => format!("{} of {}", current + 1, find.matches.len()),
                None => format!("{} results", find.matches.len()),
            })
        };
        let warn = find.invalid || (!find.query.is_empty() && find.matches.is_empty());
        let option = |id: &'static str, icon: IconName, tooltip: &'static str, active: bool, change: fn(&mut FindOptions), cx: &mut Context<Self>| {
            Button::icon(id, icon).size(ButtonSize::XSmall).active(active).tooltip(tooltip).on_click(cx.listener(move |this, _, _, cx| this.set_find_option(change, cx)))
        };
        let can_step = !find.matches.is_empty();
        Some(
            div()
                .absolute()
                .top(px(8.))
                .right(px(16.))
                .flex()
                .items_center()
                .gap(ui::metrics::space_xs())
                .w(px(420.))
                .max_w_full()
                .h(px(32.))
                .pl(ui::metrics::space_md())
                .pr(ui::metrics::space_sm())
                .rounded(ui::metrics::radius_lg())
                .bg(colors.overlay)
                .border_1()
                .border_color(colors.border)
                .shadow(theme.shadows.popover.clone())
                .text_size(typography::text_sm())
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        // Shift-Enter goes back a match, as the original's search field.
                        .capture_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                            let keystroke = &event.keystroke;
                            if keystroke.key == "enter" && keystroke.modifiers.shift && !keystroke.modifiers.platform {
                                cx.stop_propagation();
                                this.step_find(false, cx);
                            }
                        }))
                        .child(find.input.clone()),
                )
                .children(label.map(|label| div().flex_none().px(ui::metrics::space_sm()).text_size(typography::text_caption()).text_color(if warn { colors.warning } else { colors.subtle_foreground }).child(label)))
                .child(option("diff-find-case", IconName::CaseSensitive, "Match case", find.options.case_sensitive, |options| options.case_sensitive = !options.case_sensitive, cx))
                .child(option("diff-find-word", IconName::Text, "Match whole word", find.options.whole_word, |options| options.whole_word = !options.whole_word, cx))
                .child(option("diff-find-regex", IconName::BracketsCurly, "Use regular expression", find.options.regex, |options| options.regex = !options.regex, cx))
                .child(Button::icon("diff-find-previous", IconName::ChevronUp).size(ButtonSize::XSmall).disabled(!can_step).tooltip("Previous match").on_click(cx.listener(|this, _, _, cx| this.step_find(false, cx))))
                .child(Button::icon("diff-find-next", IconName::ChevronDown).size(ButtonSize::XSmall).disabled(!can_step).tooltip("Next match").on_click(cx.listener(|this, _, _, cx| this.step_find(true, cx))))
                .child(Button::icon("diff-find-close", IconName::X).size(ButtonSize::XSmall).tooltip("Close").on_click(cx.listener(|this, _, window, cx| this.close_find(window, cx))))
                .into_any_element(),
        )
    }
}


#[cfg(test)]
mod tests {
    use super::*;

    fn cell(kind: LineKind, text: &str) -> Cell {
        Cell { kind, old: Some(1), new: Some(1), text: text.into(), words: Vec::new() }
    }

    #[test]
    fn finds_matches_with_the_search_options() {
        let rows = vec![
            Row::Gap { file: 0, gap: 0, lines: 4 },
            Row::Line { file: 0, hunk: Some(0), cell: cell(LineKind::Removed, "let Value = value;") },
            Row::Split { file: 0, hunk: Some(0), left: Some(cell(LineKind::Context, "value")), right: Some(cell(LineKind::Context, "value")) },
            Row::Split { file: 0, hunk: Some(0), left: None, right: Some(cell(LineKind::Added, "values")) },
        ];
        let found = |query: &str, options: FindOptions| find_matches(&rows, &find_regex(query, options).unwrap().unwrap());
        let plain = found("value", FindOptions::default());
        assert_eq!(
            plain,
            [
                FindMatch { row: 1, side: 0, range: 4..9 },
                FindMatch { row: 1, side: 0, range: 12..17 },
                FindMatch { row: 2, side: 0, range: 0..5 },
                FindMatch { row: 3, side: 1, range: 0..5 },
            ]
        );
        assert_eq!(found("Value", FindOptions { case_sensitive: true, ..Default::default() }).len(), 1);
        assert_eq!(found("value", FindOptions { whole_word: true, ..Default::default() }).len(), 3);
        assert_eq!(found("val.e", FindOptions::default()).len(), 0);
        assert_eq!(found("val.e", FindOptions { regex: true, ..Default::default() }).len(), 4);
        assert!(find_regex("(", FindOptions { regex: true, ..Default::default() }).unwrap().is_err());
        assert!(find_regex("", FindOptions::default()).is_none());
    }

    #[test]
    fn a_sideways_swipe_or_the_wheel_with_shift_moves_the_text() {
        let delta = |x: f32, y: f32| gpui::point(px(x), px(y));
        assert_eq!(sideways(delta(-30., 4.), false), Some(px(-30.)));
        assert_eq!(sideways(delta(4., -30.), false), None);
        assert_eq!(sideways(delta(0., -30.), true), Some(px(-30.)));
        assert_eq!(sideways(delta(0., 0.), true), None);
    }

    #[test]
    fn the_widest_line_counts_tabs_as_drawn_and_both_sides_of_a_split() {
        let rows = vec![
            Row::Gap { file: 0, gap: 0, lines: 4 },
            Row::Line { file: 0, hunk: Some(0), cell: cell(LineKind::Added, "\tlet a = 1;\r") },
            Row::Split { file: 0, hunk: Some(0), left: Some(cell(LineKind::Context, "short")), right: Some(cell(LineKind::Context, "a much longer right side")) },
        ];
        assert_eq!(widest_line(&rows), 24);
        assert_eq!(widest_line(&rows[..2]), 14);
    }

    fn git(dir: &std::path::Path, args: &[&str]) {
        assert!(std::process::Command::new("git").args(args).current_dir(dir).status().unwrap().success(), "git {args:?}");
    }

    #[gpui::test]
    fn long_lines_scroll_sideways_and_the_list_keeps_its_place(cx: &mut gpui::TestAppContext) {
        cx.executor().allow_parking();
        let dir = tempfile::tempdir().unwrap();
        git(dir.path(), &["init", "-q", "-b", "main"]);
        git(dir.path(), &["config", "user.name", "Test"]);
        git(dir.path(), &["config", "user.email", "test@example.com"]);
        git(dir.path(), &["config", "commit.gpgsign", "false"]);
        let lines = |long: &str| (0..200).map(|index| if index % 10 == 0 { format!("{long} {index}\n") } else { format!("line {index}\n") }).collect::<String>();
        std::fs::write(dir.path().join("a.txt"), lines("short")).unwrap();
        git(dir.path(), &["add", "."]);
        git(dir.path(), &["commit", "-q", "-m", "Start"]);
        std::fs::write(dir.path().join("a.txt"), lines(&"wide ".repeat(400))).unwrap();
        cx.update(|cx| {
            theme::init(cx, None, theme::Appearance::Dark, false);
            ui::init(cx);
        });
        let root = dir.path().to_path_buf();
        let (view, cx) = cx.add_window_view(|window, cx| DiffView::new(root, DiffTarget::Working { path: "a.txt".into() }, window, cx));
        for _ in 0..500 {
            cx.run_until_parked();
            if view.read_with(cx, |view, _| matches!(view.state, State::Ready) && !view.rows.is_empty()) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        let wheel = |x: f32, y: f32, shift: bool, cx: &mut gpui::VisualTestContext| {
            cx.simulate_event(gpui::ScrollEvent {
                position: gpui::point(px(400.), px(400.)),
                delta: gpui::ScrollDelta::Pixels(gpui::point(px(x), px(y))),
                modifiers: gpui::Modifiers { shift, ..Default::default() },
                ..Default::default()
            });
            cx.run_until_parked();
            view.read_with(cx, |view, _| (view.scroll_x, view.multibuffer.list().logical_scroll_top().item_ix))
        };
        let (overhang, start) = view.read_with(cx, |view, _| (view.max_scroll_x, view.multibuffer.list().logical_scroll_top().item_ix));
        assert!(overhang > px(1000.), "a 2000-column line runs far past the view: {overhang:?}");

        assert_eq!(wheel(-120., -8., false, cx), (px(120.), start), "a sideways swipe moves the text and not the list");
        assert_eq!(wheel(0., -40., true, cx), (px(160.), start), "so does the wheel with Shift");
        let (x, top) = wheel(0., -200., false, cx);
        assert_eq!(x, px(160.));
        assert!(top > start, "the wheel alone still scrolls the list");
        assert_eq!(wheel(100000., 0., false, cx).0, px(0.));
        assert_eq!(wheel(-100000., 0., false, cx).0, overhang);
    }

    #[gpui::test]
    fn a_reload_that_finds_nothing_new_keeps_the_colours_on_their_way(cx: &mut gpui::TestAppContext) {
        cx.executor().allow_parking();
        let dir = tempfile::tempdir().unwrap();
        git(dir.path(), &["init", "-q", "-b", "main"]);
        git(dir.path(), &["config", "user.name", "Test"]);
        git(dir.path(), &["config", "user.email", "test@example.com"]);
        git(dir.path(), &["config", "commit.gpgsign", "false"]);
        std::fs::write(dir.path().join("a.rs"), "fn one() {}\n").unwrap();
        git(dir.path(), &["add", "."]);
        git(dir.path(), &["commit", "-q", "-m", "Start"]);
        std::fs::write(dir.path().join("a.rs"), "fn one() {}\nfn two() -> u8 { 2 }\n").unwrap();
        cx.update(|cx| {
            theme::init(cx, None, theme::Appearance::Dark, false);
            ui::init(cx);
        });
        let root = dir.path().to_path_buf();
        let (view, cx) = cx.add_window_view(|window, cx| DiffView::new(root, DiffTarget::Working { path: "a.rs".into() }, window, cx));
        let coloured = |cx: &mut gpui::VisualTestContext| view.read_with(cx, |view, _| view.syntax.first().is_some_and(|syntax| !syntax.new.is_empty()));
        let settle = |cx: &mut gpui::VisualTestContext, done: &dyn Fn(&mut gpui::VisualTestContext) -> bool| {
            for _ in 0..300 {
                cx.run_until_parked();
                if done(cx) {
                    return true;
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            false
        };
        assert!(settle(cx, &coloured), "the first load colours the file");

        // The colours are being worked out again when the window comes back to the front and
        // the diff is read once more, to find the same files.
        view.update(cx, |view, cx| {
            view.syntax.clear();
            view.highlight(cx);
            view.load(cx);
        });
        assert!(settle(cx, &coloured), "the colours arrive although a reload began meanwhile");
    }

    #[gpui::test]
    fn shows_and_discards_into_the_unsaved_text_of_an_open_file(cx: &mut gpui::TestAppContext) {
        cx.executor().allow_parking();
        let dir = tempfile::tempdir().unwrap();
        git(dir.path(), &["init", "-q", "-b", "main"]);
        git(dir.path(), &["config", "user.name", "Test"]);
        git(dir.path(), &["config", "user.email", "test@example.com"]);
        git(dir.path(), &["config", "commit.gpgsign", "false"]);
        let saved = "one\ntwo\nthree\n";
        std::fs::write(dir.path().join("a.txt"), saved).unwrap();
        git(dir.path(), &["add", "."]);
        git(dir.path(), &["commit", "-q", "-m", "Start"]);
        let editor = Rc::new(std::cell::RefCell::new("one\n2\nthree\n".to_string()));
        let path = dir.path().join("a.txt");
        cx.update(|cx| {
            theme::init(cx, None, theme::Appearance::Dark, false);
            ui::init(cx);
            let (listed, written, open) = (editor.clone(), editor.clone(), path.clone());
            workbench_api::set_unsaved_files(cx, move |_, _| {
                let text = listed.borrow().clone();
                (text != saved).then(|| workbench_api::UnsavedFile { path: open.clone(), relative: "a.txt".into(), text }).into_iter().collect()
            });
            workbench_api::set_buffer_text_writer(cx, move |path, text, cx| {
                *written.borrow_mut() = text.to_string();
                workbench_api::BufferEdits::changed(path, cx);
                true
            });
        });
        let root = dir.path().to_path_buf();
        let (view, cx) = cx.add_window_view(|window, cx| DiffView::new(root, DiffTarget::Working { path: "a.txt".into() }, window, cx));
        let settle = |cx: &mut gpui::VisualTestContext, done: &dyn Fn(&mut gpui::VisualTestContext) -> bool| {
            for _ in 0..300 {
                cx.executor().advance_clock(std::time::Duration::from_millis(250));
                cx.run_until_parked();
                if done(cx) {
                    return true;
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            false
        };
        let counts = |cx: &mut gpui::VisualTestContext| view.read_with(cx, |view, _| view.files.iter().map(|file| (file.additions, file.deletions)).collect::<Vec<_>>());
        assert!(settle(cx, &|cx| counts(cx) == [(1, 1)]), "the typed line shows though the disk has none: {:?}", counts(cx));

        *editor.borrow_mut() = "one\n2\nthree\nfour\n".into();
        cx.update(|_, cx| workbench_api::BufferEdits::changed(&path, cx));
        assert!(settle(cx, &|cx| counts(cx) == [(2, 1)]), "typing more reads the diff again: {:?}", counts(cx));

        view.update(cx, |view, cx| view.run_hunk_action(0, 0, HunkAction::Discard, cx));
        assert!(settle(cx, &|cx| counts(cx).is_empty()), "discarding puts the editor back: {:?}", counts(cx));
        assert_eq!(*editor.borrow(), saved);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), saved, "the disk is left alone");
        assert!(view.read_with(cx, |view, _| view.error.is_none()));
    }

    #[test]
    fn search_highlights_cut_through_word_highlights() {
        let style = HighlightStyle::default();
        let merged = merge_highlights(vec![(0..10, style)], vec![(3..5, style)]);
        assert_eq!(merged.into_iter().map(|(range, _)| range).collect::<Vec<_>>(), [0..3, 3..5, 5..10]);
    }
}
