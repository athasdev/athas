//! The pane the session's rail opens beside itself when a Changes row is clicked: that file's
//! diff, with the rail -- Environment, Context, Changes, Running -- standing as its sidebar.
//!
//! The pane is part of the same floating island, so reading a change never costs the
//! conversation its tab or the boxes their place; the rail stays where it is and the row that
//! is open fills. What the pane shows is the file's net change: its state before the session's
//! first edit against what the last one left, the same reading the Changes rows count their
//! `+`/`-` from.

use std::path::Path;

use gpui::{AnyElement, ClickEvent, Context, IntoElement, ParentElement, SharedString, Styled, div, prelude::*};
use theme::ActiveTheme;
use ui::{Button, ButtonSize, Icon, IconName, IconSize, WithScrollbar as _, scale::px, typography};

use crate::{
    SessionView,
    diff::{self, LineKind, NumberedRow},
};

const ROW_HEIGHT: f32 = 18.;

/// What the pane beside the rail is showing: one file's net change, or every one of them under
/// each other. The totals in the Changes box open the second; a row opens the first.
#[derive(Clone, PartialEq)]
pub(crate) enum ChangesPane {
    All,
    File(std::path::PathBuf),
}

#[derive(Clone, PartialEq)]
pub(crate) enum SidePane {
    Terminal(usize),
    Command(String),
    Context,
    Subagent(String),
    Changes(ChangesPane),
    Resource(SideResource, gpui::AnyView),
}

#[derive(Clone, PartialEq)]
pub(crate) enum SideResource {
    Repository(std::path::PathBuf),
    Server(String),
    PullRequest(i64),
}

impl SideResource {
    pub(crate) fn selected(&self, pane: &Option<SidePane>) -> bool {
        matches!(pane, Some(SidePane::Resource(resource, _)) if resource == self)
    }

    pub(crate) fn title(&self) -> String {
        match self {
            Self::Repository(_) => "Uncommitted Changes".into(),
            Self::Server(url) => url.trim_start_matches("http://").trim_start_matches("https://").trim_end_matches('/').to_string(),
            Self::PullRequest(number) => format!("Pull request #{number}"),
        }
    }
}

impl SidePane {
    fn file(&self) -> Option<&Path> {
        match self {
            Self::Changes(ChangesPane::File(path)) => Some(path),
            _ => None,
        }
    }
}

impl SideResource {
    fn toggle(self, current: &Option<SidePane>, cwd: Option<&Path>, window: &mut gpui::Window, cx: &mut gpui::App) -> Option<SidePane> {
        if self.selected(current) {
            return None;
        }
        let view = match &self {
            SideResource::Repository(root) => {
                let target = git_diff::DiffTarget::WorkingTree { scope: git_diff::Scope::All };
                cx.new(|cx| git_diff::DiffView::new(root.clone(), target, window, cx).compact()).into()
            }
            SideResource::Server(url) => cx.new(|cx| browser_view::BrowserPage::embedded(url.clone(), window, cx)).into(),
            SideResource::PullRequest(number) => {
                let root = cwd?.to_owned();
                github_panel::open_resource("github-pr", &number.to_string(), root, window, cx)?
            }
        };
        Some(SidePane::Resource(self, view))
    }
}

impl SessionView {
    pub(crate) fn toggle_resource(&mut self, resource: SideResource, window: &mut gpui::Window, cx: &mut Context<Self>) {
        let pane = resource.toggle(&self.side_pane, self.info.cwd.as_deref(), window, cx);
        self.set_side_pane(pane, cx);
    }

    pub(crate) fn render_side_detail(&mut self, pane: SidePane, window: &mut gpui::Window, cx: &mut Context<Self>) -> AnyElement {
        let (resource, view) = match pane {
            SidePane::Terminal(id) => return self.render_session_terminal(id, cx),
            SidePane::Command(id) => return self.render_command_panel(&id, cx),
            SidePane::Context => return self.render_context_panel(cx),
            SidePane::Subagent(id) => return self.render_subagent_panel(&id, window, cx),
            SidePane::Changes(changes) => return self.render_changes_detail(&changes, cx),
            SidePane::Resource(resource, view) => (resource, view),
        };
        let colors = cx.theme().colors.clone();
        let mut header = self.tools_header(resource.title(), cx);
        if let SideResource::Server(url) = &resource {
            if let Some(source) = self.dev_servers.sources.get(url).cloned() {
                header = header.child(Button::icon("server-log", IconName::TerminalWindow).size(ButtonSize::XSmall).tooltip("Show server output")
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| match &source {
                        SidePane::Terminal(id) => this.toggle_terminal(*id, window, cx),
                        SidePane::Command(_) => this.toggle_tool(source.clone(), cx),
                        _ => {}
                    })));
            }
            let url = url.clone();
            header = header.child(Button::icon("server-copy", IconName::Copy).size(ButtonSize::XSmall).tooltip("Copy server URL")
                .on_click(move |_, _, cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string(url.clone()))));
        }
        let header = header.child(self.changes_close_button(cx));
        div()
            .flex()
            .flex_col()
            .size_full()
            .min_h_0()
            .min_w_0()
            .overflow_hidden()
            .bg(colors.background)
            .child(header)
            .child(div().flex().flex_1().min_h_0().min_w_0().overflow_hidden().child(view))
            .into_any_element()
    }
}

impl SessionView {
    /// Opens `path` in the pane beside the rail, or closes it when it is the one already open.
    pub(crate) fn toggle_changes_file(&mut self, path: &Path, cx: &mut Context<Self>) {
        let open = self.side_pane.as_ref().and_then(SidePane::file) == Some(path);
        self.set_side_pane((!open).then(|| SidePane::Changes(ChangesPane::File(path.to_path_buf()))), cx);
    }

    /// Opens every change in that same pane, or closes it when it is the one already open. The
    /// totals read as the sum of the rows under them, so they open what the rows open.
    pub(crate) fn toggle_all_changes(&mut self, cx: &mut Context<Self>) {
        let open = self.side_pane == Some(SidePane::Changes(ChangesPane::All));
        self.set_side_pane((!open).then_some(SidePane::Changes(ChangesPane::All)), cx);
    }

    pub(crate) fn set_side_pane(&mut self, pane: Option<SidePane>, cx: &mut Context<Self>) {
        self.clear_subagent_panel();
        #[cfg(not(target_family = "wasm"))]
        if let Some(SidePane::Subagent(id)) = &pane {
            self.subagent_panel.reset_task(id);
        }
        self.tools.command_watch = None;
        if let Some(SidePane::Command(id)) = &pane {
            self.watch_command(id.clone(), cx);
        }
        self.tools.present(&pane, cx);
        self.side_pane = pane;
        self.changes_scroll = gpui::ScrollHandle::new();
        cx.notify();
    }

    /// Opens the pane on every change at once (the snapshot harness).
    pub fn show_all_changes(&mut self, cx: &mut Context<Self>) {
        if crate::summary::changes(&self.transcript).files.is_empty() {
            return;
        }
        self.set_side_pane(Some(SidePane::Changes(ChangesPane::All)), cx);
        crate::dock_view::reveal_box("changes", cx);
        cx.notify();
    }

    /// Opens the Changes box on the file the session changed last (the More actions menu and the
    /// snapshot harness).
    pub fn show_changes_panel(&mut self, cx: &mut Context<Self>) {
        let first = crate::summary::changes(&self.transcript).files.first().map(|file| file.path.clone());
        if let Some(path) = first {
            self.set_side_pane(Some(SidePane::Changes(ChangesPane::File(path))), cx);
            crate::dock_view::reveal_box("changes", cx);
            cx.notify();
        }
    }

    /// One file's two sides: what it held before the session's first edit to it, and what the
    /// last edit left. Only the open file is walked for, so this costs nothing per frame beyond
    /// a pass over the tool calls.
    fn net_text(&self, path: &Path) -> Option<(Option<String>, String)> {
        let mut net: Option<(Option<String>, String)> = None;
        for entry in &self.transcript.entries {
            let crate::thread::Entry::ToolCall(call) = entry else { continue };
            for (changed, old, new) in call.diffs() {
                if changed.as_path() != path {
                    continue;
                }
                match &mut net {
                    Some((_, current)) => *current = new.to_string(),
                    None => net = Some((old.map(str::to_string), new.to_string())),
                }
            }
        }
        net
    }
}

impl SessionView {
    /// The pane the rail opens beside itself: the chosen file's diff, or every file's one after
    /// another, with the rail acting as its sidebar. Drawn from the session, which holds the
    /// transcript the diffs come from.
    pub(crate) fn render_changes_detail(&mut self, pane: &ChangesPane, cx: &mut Context<Self>) -> AnyElement {
        let colors = cx.theme().colors.clone();
        let changes = crate::summary::changes(&self.transcript);
        let files: Vec<_> = match pane {
            ChangesPane::All => changes.files.iter().cloned().collect(),
            ChangesPane::File(path) => match changes.files.iter().find(|file| &file.path == path) {
                Some(file) => vec![file.clone()],
                // The file left the summary (the session was compacted): the pane has nothing to
                // show, so it closes rather than standing there empty.
                None => {
                    self.side_pane = None;
                    return div().into_any_element();
                }
            },
        };
        let header = match pane {
            ChangesPane::All => self.render_all_header(&changes, &colors, cx),
            ChangesPane::File(path) => self.render_file_header(path, files.first(), &colors, cx),
        };
        let caption = match pane {
            ChangesPane::All => {
                let edits: usize = files.iter().map(|file| file.edits).sum();
                format!("{} {} · {edits} {}", files.len(), if files.len() == 1 { "file" } else { "files" }, if edits == 1 { "edit" } else { "edits" })
            }
            ChangesPane::File(_) => match files.first() {
                Some(file) if file.created => "New file".to_string(),
                Some(file) if file.edits == 1 => "1 edit".to_string(),
                Some(file) => format!("{} edits", file.edits),
                None => String::new(),
            },
        };
        // Every file under each other, each with the strip naming it: the pane reads as the list
        // the totals stand for, in the order the Changes box lists it.
        let named = matches!(pane, ChangesPane::All);
        let mut body: Vec<AnyElement> = Vec::new();
        for (index, file) in files.iter().enumerate() {
            if named {
                body.push(self.render_file_strip(index, file, &colors, cx));
            }
            body.extend(self.render_file_lines(&file.path, &colors, cx));
        }
        let scroll = self.changes_scroll.clone();

        div()
            .flex()
            .flex_col()
            .size_full()
            .min_h_0()
            .min_w_0()
            .bg(colors.background)
            .child(header)
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .h(px(22.))
                    .px(px(10.))
                    .bg(colors.surface)
                    .border_b_1()
                    .border_color(colors.divider)
                    .text_size(typography::text_caption())
                    .text_color(colors.subtle_foreground)
                    .child(caption),
            )
            .child(
                div()
                    .id("changes-diff")
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .overflow_scroll()
                    .scrollbar_with(&scroll)
                    .font_family(typography::MONO_FONT)
                    .text_size(typography::text_caption())
                    .line_height(px(ROW_HEIGHT))
                    .child(if body.is_empty() {
                        div()
                            .flex()
                            .min_w_full()
                            .p(px(10.))
                            .font_family(typography::ui_font())
                            .text_color(colors.subtle_foreground)
                            .child("This file ends as it started.")
                    } else {
                        div().flex().flex_col().flex_none().min_w_full().children(body)
                    }),
            )
            .into_any_element()
    }

    /// The header over one file's diff: its icon, name and folder, its counts, and the buttons.
    fn render_file_header(&self, path: &Path, file: Option<&crate::summary::FileChange>, colors: &theme::ThemeColors, cx: &mut Context<Self>) -> AnyElement {
        let name = path.file_name().map_or_else(|| path.display().to_string(), |name| name.to_string_lossy().into_owned());
        let folder = self.changes_folder(path);
        let icon = extensions::file_icon(&name, px(13.), cx)
            .unwrap_or_else(|| Icon::new(IconName::File).size(IconSize::XSmall).color(colors.subtle_foreground).into_any_element());
        let (additions, deletions) = file.map_or((0, 0), |file| (file.additions, file.deletions));
        let open = path.to_path_buf();
        self.changes_header(colors)
            .id("changes-file-drag")
            .on_drag(ui::DraggedEntry::file(path), ui::DraggedEntry::preview)
            .child(div().flex_none().child(icon))
            .child(div().flex_1().min_w_0().truncate().text_size(typography::text_sm()).text_color(colors.foreground).child(name))
            .when(!folder.is_empty(), |this| {
                this.child(div().flex_none().max_w(px(140.)).truncate().text_size(typography::text_caption()).text_color(colors.subtle_foreground).child(folder))
            })
            .child(diff_counts(additions, deletions, colors))
            .child(
                Button::icon("changes-open-file", IconName::OpenExternal)
                    .size(ButtonSize::XSmall)
                    .tooltip("Open the file in the editor")
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.open_file(open.clone(), cx))),
            )
            .child(self.changes_close_button(cx))
            .into_any_element()
    }

    /// The header over every file at once: what the Changes box's totals say, and the way out to
    /// the review page, which is the place to keep or undo a change rather than read it.
    fn render_all_header(&self, changes: &crate::summary::Changes, colors: &theme::ThemeColors, cx: &mut Context<Self>) -> AnyElement {
        let count = changes.files.len();
        self.changes_header(colors)
            .child(div().flex_none().child(Icon::new(IconName::GitDiff).size(IconSize::XSmall).color(colors.subtle_foreground)))
            .child(div().flex_1().min_w_0().truncate().text_size(typography::text_sm()).text_color(colors.foreground).child("All changes"))
            .child(
                div()
                    .flex_none()
                    .text_size(typography::text_caption())
                    .text_color(colors.subtle_foreground)
                    .child(format!("{count} {}", if count == 1 { "file" } else { "files" })),
            )
            .child(diff_counts(changes.additions, changes.deletions, colors))
            .child(
                Button::icon("changes-review-all", IconName::ListChecks)
                    .size(ButtonSize::XSmall)
                    .tooltip("Review all changes")
                    .on_click(|_, window, cx| window.dispatch_action(Box::new(crate::review::ReviewAgentChanges), cx)),
            )
            .child(self.changes_close_button(cx))
            .into_any_element()
    }

    pub(crate) fn changes_header(&self, colors: &theme::ThemeColors) -> gpui::Div {
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(6.))
            .h(px(32.))
            .pl(px(10.))
            .pr(px(4.))
            .border_b_1()
            .border_color(colors.divider)
    }

    pub(crate) fn changes_close_button(&self, cx: &mut Context<Self>) -> impl IntoElement {
        Button::icon("changes-detail-close", IconName::X).size(ButtonSize::XSmall).tooltip("Close").on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
            this.set_side_pane(None, cx);
        }))
    }

    /// The strip naming a file in the all-files pane: a click opens it on its own.
    fn render_file_strip(&self, index: usize, file: &crate::summary::FileChange, colors: &theme::ThemeColors, cx: &mut Context<Self>) -> AnyElement {
        let path = file.path.clone();
        let name = path.file_name().map_or_else(|| path.display().to_string(), |name| name.to_string_lossy().into_owned());
        let folder = self.changes_folder(&path);
        let click = path.clone();
        div()
            .id(("changes-file-strip", index))
            .role(gpui::Role::Button)
            .aria_label(SharedString::from(name.to_string()))
            .on_drag(ui::DraggedEntry::file(&path), ui::DraggedEntry::preview)
            .flex()
            .min_w_full()
            .items_center()
            .gap(px(6.))
            .h(px(24.))
            .px(px(10.))
            .when(index > 0, |this| this.mt(px(8.)))
            .bg(colors.surface)
            .border_b_1()
            .border_color(colors.divider)
            .font_family(typography::ui_font())
            .text_size(typography::text_caption())
            .text_color(colors.muted_foreground)
            .hover(|style| style.text_color(colors.foreground))
            .tooltip(ui::Tooltip::text("Open this file on its own"))
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.toggle_changes_file(&click, cx)))
            .child(div().flex_none().truncate().text_color(colors.foreground).child(name))
            .when(!folder.is_empty(), |this| this.child(div().flex_none().min_w_0().max_w(px(180.)).truncate().child(folder)))
            .child(div().flex_1())
            .child(diff_counts(file.additions, file.deletions, colors))
            .into_any_element()
    }

    /// One file's diff rows, syntax-highlighted.
    fn render_file_lines(&self, path: &Path, colors: &theme::ThemeColors, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let (old, new) = self.net_text(path).unwrap_or((None, String::new()));
        let rows = diff::numbered_rows(&diff::shared_rows(old.as_deref().unwrap_or(""), &new));
        let code = rows.iter().map(|row| if let NumberedRow::Line { text, .. } = row { text.as_str() } else { "" }).collect::<Vec<_>>().join("\n");
        let language = path.extension().map(|extension| extension.to_string_lossy().into_owned());
        let spans = crate::render::code_line_spans(language.as_deref(), &code);
        let theme = cx.theme().clone();
        rows.iter().enumerate().map(|(index, row)| changes_line(index, row, &spans, colors, &theme)).collect()
    }

    /// A changed file's folder, as the rail's rows name it: inside the session's project.
    fn changes_folder(&self, path: &Path) -> String {
        path.parent()
            .map(|parent| match self.info.cwd.as_deref() {
                Some(root) => parent.strip_prefix(root).unwrap_or(parent).display().to_string(),
                None => parent.display().to_string(),
            })
            .unwrap_or_default()
    }
}

/// A file's `+`/`-`, in the tones the rest of the app counts changes in.
fn diff_counts(additions: usize, deletions: usize, colors: &theme::ThemeColors) -> impl IntoElement {
    div()
        .flex()
        .flex_none()
        .gap(px(4.))
        .text_size(typography::text_caption())
        .when(additions > 0, |this| this.child(div().text_color(colors.git_added).child(format!("+{additions}"))))
        .when(deletions > 0, |this| this.child(div().text_color(colors.git_deleted).child(format!("-{deletions}"))))
}

/// One line of the diff, cut for a rail: a single line number, then the marker and the code. The
/// review page has room for both sides' numbers; this does not.
fn changes_line(index: usize, row: &NumberedRow, spans: &crate::render::LineSpans, colors: &theme::ThemeColors, theme: &theme::Theme) -> AnyElement {
    match row {
        NumberedRow::Header(range) => div()
            .flex()
            .min_w_full()
            .h(px(ROW_HEIGHT))
            .bg(colors.surface)
            .text_color(colors.subtle_foreground)
            // Indented to the code column, so a hunk's heading lines up with its lines.
            .child(div().flex_none().pl(px(46.)).pr(px(8.)).whitespace_nowrap().child(SharedString::from(format!("@@ {range}"))))
            .into_any_element(),
        NumberedRow::Line { kind, text, old, new } => {
            let (marker, tint) = match kind {
                LineKind::Added => ("+", Some(colors.git_added)),
                LineKind::Removed => ("-", Some(colors.git_deleted)),
                LineKind::Context => (" ", None),
            };
            div()
                .relative()
                .flex()
                .min_w_full()
                .h(px(ROW_HEIGHT))
                .when_some(tint, |this, tint| this.bg(tint.opacity(0.12)).child(div().absolute().left_0().top_0().bottom_0().w(px(2.)).bg(tint)))
                .child(
                    div()
                        .w(px(34.))
                        .flex_none()
                        .pr(px(8.))
                        .flex()
                        .justify_end()
                        .text_color(colors.subtle_foreground)
                        .child(new.or(*old).map(|number| number.to_string()).unwrap_or_default()),
                )
                .child(div().w(px(12.)).flex_none().flex().justify_center().text_color(tint.unwrap_or(colors.subtle_foreground)).child(marker))
                .child(
                    div()
                        .flex_none()
                        .pr(px(10.))
                        .whitespace_nowrap()
                        .text_color(colors.foreground)
                        .child(crate::inline_edit::styled_code_line(text, spans.get(index).map(Vec::as_slice).unwrap_or_default(), theme)),
                )
                .into_any_element()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn server_replaces_file_in_place_and_toggles_closed(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            theme::init(cx, None, theme::Appearance::Dark, false);
            ui::init(cx);
        });
        let (_, cx) = cx.add_window_view(|_, _| gpui::EmptyView);
        cx.update(|window, cx| {
            let file = Some(SidePane::Changes(ChangesPane::File("app.rs".into())));
            let url = "http://localhost:5173/preview?q=1";
            let server = SideResource::Server(url.into());
            let pane = server.clone().toggle(&file, None, window, cx);
            assert!(server.selected(&pane));
            let Some(SidePane::Resource(_, view)) = &pane else { panic!("missing server pane") };
            let page = view.clone().downcast::<browser_view::BrowserPage>().ok().unwrap();
            assert_eq!(page.read(cx).url(), url);
            assert!(server.toggle(&pane, None, window, cx).is_none());
        });
    }
}
