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

impl SessionView {
    /// Opens `path` in the pane beside the rail, or closes it when it is the one already open.
    pub(crate) fn toggle_changes_file(&mut self, path: &Path, cx: &mut Context<Self>) {
        self.changes_file = (self.changes_file.as_deref() != Some(path)).then(|| path.to_path_buf());
        self.changes_scroll = gpui::ScrollHandle::new();
        cx.notify();
    }

    /// Opens the Changes box on the file the session changed last (the More actions menu and the
    /// snapshot harness).
    pub fn show_changes_panel(&mut self, cx: &mut Context<Self>) {
        let first = crate::summary::changes(&self.transcript).files.first().map(|file| file.path.clone());
        if let Some(path) = first {
            self.changes_file = Some(path);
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
    /// The pane the rail opens beside itself: the chosen file's diff, with the rail acting as
    /// its sidebar. Drawn from the session, which holds the transcript the diff comes from.
    pub(crate) fn render_changes_detail(&mut self, path: &Path, cx: &mut Context<Self>) -> AnyElement {
        let colors = cx.theme().colors.clone();
        let changes = crate::summary::changes(&self.transcript);
        let Some(file) = changes.files.iter().find(|file| file.path == path) else {
            self.changes_file = None;
            return div().into_any_element();
        };
        let (edits, created, additions, deletions) = (file.edits, file.created, file.additions, file.deletions);
        let name = path.file_name().map_or_else(|| path.display().to_string(), |name| name.to_string_lossy().into_owned());
        let folder = path
            .parent()
            .map(|parent| match self.info.cwd.as_deref() {
                Some(root) => parent.strip_prefix(root).unwrap_or(parent).display().to_string(),
                None => parent.display().to_string(),
            })
            .unwrap_or_default();
        let icon = extensions::file_icon(&name, px(13.), cx)
            .unwrap_or_else(|| Icon::new(IconName::File).size(IconSize::XSmall).color(colors.subtle_foreground).into_any_element());

        let (old, new) = self.net_text(path).unwrap_or((None, String::new()));
        let rows = diff::numbered_rows(&diff::diff_rows(old.as_deref().unwrap_or(""), &new));
        let code = rows.iter().map(|row| if let NumberedRow::Line { text, .. } = row { text.as_str() } else { "" }).collect::<Vec<_>>().join("\n");
        let language = path.extension().map(|extension| extension.to_string_lossy().into_owned());
        let spans = crate::render::code_line_spans(language.as_deref(), &code);
        let theme = cx.theme().clone();
        let lines: Vec<AnyElement> = rows.iter().enumerate().map(|(index, row)| changes_line(index, row, &spans, &colors, &theme)).collect();
        let open = path.to_path_buf();
        let edited = if created {
            "New file".to_string()
        } else if edits == 1 {
            "1 edit".to_string()
        } else {
            format!("{edits} edits")
        };
        let scroll = self.changes_scroll.clone();

        div()
            .flex()
            .flex_col()
            .size_full()
            .min_h_0()
            .min_w_0()
            .bg(colors.background)
            .child(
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
                    .child(div().flex_none().child(icon))
                    .child(div().flex_1().min_w_0().truncate().text_size(typography::text_sm()).text_color(colors.foreground).child(name))
                    .when(!folder.is_empty(), |this| {
                        this.child(div().flex_none().max_w(px(140.)).truncate().text_size(typography::text_caption()).text_color(colors.subtle_foreground).child(folder))
                    })
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .gap(px(4.))
                            .text_size(typography::text_caption())
                            .when(additions > 0, |this| this.child(div().text_color(colors.git_added).child(format!("+{additions}"))))
                            .when(deletions > 0, |this| this.child(div().text_color(colors.git_deleted).child(format!("-{deletions}")))),
                    )
                    .child(
                        Button::icon("changes-open-file", IconName::OpenExternal)
                            .size(ButtonSize::XSmall)
                            .tooltip("Open the file in the editor")
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.open_file(open.clone(), cx))),
                    )
                    .child(
                        Button::icon("changes-detail-close", IconName::X)
                            .size(ButtonSize::XSmall)
                            .tooltip("Close")
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.changes_file = None;
                                cx.notify();
                            })),
                    ),
            )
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
                    .child(edited),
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
                    .child(if lines.is_empty() {
                        div()
                            .flex()
                            .min_w_full()
                            .p(px(10.))
                            .font_family(typography::ui_font())
                            .text_color(colors.subtle_foreground)
                            .child("This file ends as it started.")
                    } else {
                        div().flex().flex_col().flex_none().min_w_full().children(lines)
                    }),
            )
            .into_any_element()
    }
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
