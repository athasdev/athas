use std::cell::Cell;
use std::rc::Rc;

use crate::scale::px;
use gpui::{
    AnyElement, App, ClickEvent, ElementId, Hsla, InteractiveElement, IntoElement, MouseButton,
    MouseDownEvent, ParentElement, Pixels, RenderOnce, SharedString, StatefulInteractiveElement, Styled,
    Window, canvas, div, prelude::FluentBuilder,
};
use theme::ActiveTheme;

use crate::{Icon, IconName, IconSize, Tooltip, TooltipAnchor, TooltipExt, metrics, typography};

type ClickHandler = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;
type MouseHandler = Rc<dyn Fn(&MouseDownEvent, &mut Window, &mut App)>;

/// A sidebar row's tone (`sidebarListItemVariants`): the warning and error tones fill the row with
/// the soft colour and draw its text in the strong one, such as a failed session.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SidebarListItemTone {
    #[default]
    Default,
    Warning,
    Error,
}

/// One row of a sidebar list: a session, a file, a branch. Rows keep the macOS source-list look:
/// no hover fill on the page plane, and the selected row lifts as a raised pill.
#[derive(IntoElement)]
pub struct SidebarListItem {
    id: ElementId,
    label: SharedString,
    label_highlights: Vec<std::ops::Range<usize>>,
    leading: Option<AnyElement>,
    trailing: Option<AnyElement>,
    hover_trailing: Option<AnyElement>,
    indicator: Option<AnyElement>,
    description: Option<SharedString>,
    /// Dimmed text on the label's line, after it (a branch's upstream, a tag's pre-release).
    detail: Option<SharedString>,
    struck: bool,
    active: bool,
    emphasized: bool,
    tone: SidebarListItemTone,
    on_page: bool,
    forced_hover: bool,
    on_click: Option<ClickHandler>,
    on_secondary: Option<MouseHandler>,
    clipped: Option<Rc<Cell<bool>>>,
    text_tooltip: Option<SharedString>,
    indent: Pixels,
}

impl SidebarListItem {
    pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            label: single_line(label.into()),
            label_highlights: Vec::new(),
            leading: None,
            trailing: None,
            hover_trailing: None,
            indicator: None,
            description: None,
            detail: None,
            struck: false,
            active: false,
            emphasized: false,
            tone: SidebarListItemTone::Default,
            on_page: true,
            forced_hover: false,
            on_click: None,
            on_secondary: None,
            clipped: None,
            text_tooltip: None,
            indent: px(0.),
        }
    }

    /// Room before the leading element, for a row nested in a tree.
    pub fn indent(mut self, indent: Pixels) -> Self {
        self.indent = indent;
        self
    }

    pub fn highlight_matches(mut self, ranges: Vec<std::ops::Range<usize>>) -> Self {
        self.label_highlights = ranges;
        self
    }

    pub fn leading(mut self, element: impl IntoElement) -> Self {
        self.leading = Some(element.into_any_element());
        self
    }

    /// Draws the hover state without the pointer (state galleries and snapshots).
    pub fn force_hover(mut self, hovered: bool) -> Self {
        self.forced_hover = hovered;
        self
    }

    pub fn leading_icon(self, icon: IconName) -> Self {
        self.leading(Icon::new(icon).size(IconSize::XSmall))
    }

    pub fn trailing(mut self, element: impl IntoElement) -> Self {
        self.trailing = Some(element.into_any_element());
        self
    }

    /// Shown in place of `trailing` while the pointer is over the row, such as row actions.
    pub fn hover_trailing(mut self, element: impl IntoElement) -> Self {
        self.hover_trailing = Some(element.into_any_element());
        self
    }

    /// A mark that stays in view while the pointer is over the row, such as an unread dot.
    pub fn indicator(mut self, element: Option<impl IntoElement>) -> Self {
        self.indicator = element.map(IntoElement::into_any_element);
        self
    }

    pub fn description(mut self, description: impl Into<SharedString>) -> Self {
        self.description = Some(single_line(description.into()));
        self
    }

    /// Dimmed text after the label on its own line, giving way first when the row is narrow.
    pub fn detail(mut self, detail: impl Into<SharedString>) -> Self {
        self.detail = Some(single_line(detail.into()));
        self
    }

    /// Strikes the label through, for something gone (a branch whose upstream was deleted).
    pub fn struck(mut self, struck: bool) -> Self {
        self.struck = struck;
        self
    }

    pub fn active(mut self, active: bool) -> Self {
        self.active = active;
        self
    }

    /// The active row while its sidebar has focus: `selected-emphasized`, a fill tinted with the
    /// primary colour (`group-focus-within/sidebar-panel:data-[active=true]:bg-selected-emphasized`).
    pub fn emphasized(mut self, emphasized: bool) -> Self {
        self.emphasized = emphasized;
        self
    }

    pub fn tone(mut self, tone: SidebarListItemTone) -> Self {
        self.tone = tone;
        self
    }

    /// For the same row on the content plane, such as a row on a page: it fills on hover.
    pub fn in_content(mut self) -> Self {
        self.on_page = false;
        self
    }

    pub fn on_click(mut self, handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Rc::new(handler));
        self
    }

    /// A tooltip for the label and its detail in full, there only while they are cut short and
    /// only over them: the rest of the row (its meta, its actions) says other things.
    pub fn text_tooltip(mut self, text: impl Into<SharedString>) -> Self {
        self.text_tooltip = Some(text.into());
        self
    }

    /// Sets `clipped` each frame to whether the label and its detail are cut short.
    #[cfg(test)]
    fn clipped(mut self, clipped: &Rc<Cell<bool>>) -> Self {
        self.clipped = Some(clipped.clone());
        self
    }

    pub fn on_secondary_mouse_down(
        mut self,
        handler: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_secondary = Some(Rc::new(handler));
        self
    }
}

impl RenderOnce for SidebarListItem {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let mark = crate::inspect::mark(crate::inspect::Role::Row, || self.label.clone());
        let theme = cx.theme();
        let colors = &theme.colors;
        let clipped = self.clipped.clone().or_else(|| self.text_tooltip.is_some().then(Rc::default));
        let text_tooltip = self.text_tooltip.clone().zip(clipped.clone());
        // The tooltip opens over the row, centred as a tooltip on the row itself would be.
        let row_anchor = text_tooltip.is_some().then(TooltipAnchor::new);
        let row_probe = row_anchor.as_ref().map(|anchor| anchor.probe().into_any_element());
        let clip_probe = clipped.map(|clipped| {
            let (label, detail) = (self.label.clone(), self.detail.clone().map(single_line));
            let weight = self.description.is_some().then_some(typography::MEDIUM);
            canvas(
                move |bounds, window, _| {
                    let style = window.text_style();
                    let width = |text: SharedString, size: Pixels, weight: Option<gpui::FontWeight>| {
                        let mut run = style.to_run(text.len());
                        run.font.weight = weight.unwrap_or(run.font.weight);
                        window.text_system().shape_line(text, size, &[run], None).width
                    };
                    let mut natural = width(label, style.font_size.to_pixels(window.rem_size()), weight);
                    if let Some(detail) = detail {
                        natural += px(6.) + width(detail, typography::text_caption(), None);
                    }
                    clipped.set(natural > bounds.size.width + px(0.5));
                },
                |_, _, _, _| {},
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full()
        });
        let group = SharedString::from(format!("row-{}", self.id));
        let forced = self.forced_hover && !self.active;
        let toned = match self.tone {
            SidebarListItemTone::Default => None,
            SidebarListItemTone::Warning => Some((colors.warning_soft, colors.warning)),
            SidebarListItemTone::Error => Some((colors.destructive_soft, colors.destructive)),
        };
        let text = match toned {
            Some((_, text)) => text,
            None if self.active || forced => colors.foreground,
            None => colors.muted_foreground,
        };
        let has_hover_trailing = self.hover_trailing.is_some();
        let outline = self.active && theme::accessibility(cx).differentiate_without_color;
        let raised_pill = self.on_page;
        let hover_fill = settings::sidebar_fills_on_hover(cx);
        let fill = sidebar_hover_fill(cx);

        div()
            .id(self.id)
            .role(gpui::Role::ListItem)
            .aria_label(self.label.clone())
            .when_some(self.description.clone(), |this, description| this.aria_description(description))
            .aria_selected(self.active)
            .group(group.clone())
            .flex()
            .w_full()
            .min_w_0()
            .items_center()
            .gap(metrics::chrome_gap())
            .min_h(metrics::list_row())
            .px(metrics::chrome_padding_inline())
            .pl(metrics::chrome_padding_inline() + self.indent)
            .py(px(2.))
            .rounded(metrics::radius_md())
            .text_size(typography::text_sm())
            .line_height(gpui::relative(typography::LEADING_ROW))
            .text_color(text)
            .when_some(toned, |this, (fill, _)| this.bg(fill))
            .when(self.active && toned.is_none(), |this| {
                if self.emphasized {
                    let this = this.bg(colors.selected_emphasized);
                    if raised_pill { this.shadow(theme.shadows.raised_inset.clone()) } else { this }
                } else if raised_pill {
                    this.bg(colors.raised).shadow(theme.shadows.raised_inset.clone())
                } else {
                    this.bg(colors.selected)
                }
            })
            .when(outline, |this| this.border_1().border_color(colors.border_strong))
            .when(forced && !self.on_page && toned.is_none() && hover_fill, |this| this.bg(fill))
            .when(!self.active && toned.is_none(), |this| {
                let hover_fg = colors.foreground;
                this.hover(move |style| {
                    let style = style.text_color(hover_fg);
                    if hover_fill { style.bg(fill) } else { style }
                })
            })
            .children(self.leading.map(|leading| {
                div().flex().flex_none().items_center().justify_center().child(leading)
            }))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .when_some(clip_probe, |this, probe| this.relative().child(probe))
                    .child(
                        div()
                            .flex()
                            .items_baseline()
                            .gap(px(6.))
                            .min_w_0()
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .max_w_full()
                                    .truncate()
                                    .when(self.description.is_some(), |this| {
                                        this.text_color(colors.foreground).font_weight(typography::MEDIUM)
                                    })
                                    .when(self.struck, |this| this.line_through().text_color(colors.subtle_foreground))
                                    .map(|row| {
                                        if self.label_highlights.is_empty() {
                                            return row.child(self.label);
                                        }
                                        let style = gpui::HighlightStyle {
                                            color: Some(colors.foreground),
                                            font_weight: Some(typography::SEMIBOLD),
                                            ..Default::default()
                                        };
                                        row.child(gpui::StyledText::new(self.label)
                                            .with_highlights(self.label_highlights.into_iter().map(|range| (range, style))))
                                    }),
                            )
                            .children(self.detail.map(|detail| {
                                div().min_w_0().truncate().text_size(typography::text_caption()).text_color(colors.subtle_foreground).child(detail)
                            })),
                    )
                    .children(self.description.map(|description| {
                        div()
                            .mt(px(2.))
                            .truncate()
                            .text_color(colors.subtle_foreground)
                            .child(description)
                    }))
                    .map(|this| match text_tooltip {
                        Some((text, clipped)) => this
                            .id("text")
                            .anchored_tooltip(move || {
                                let tooltip = Tooltip::new(text.clone()).enabled(clipped.get());
                                match &row_anchor {
                                    Some(row) => tooltip.over(row),
                                    None => tooltip,
                                }
                            })
                            .into_any_element(),
                        None => this.into_any_element(),
                    })
            )
            .children(self.indicator.map(|indicator| div().flex().flex_none().items_center().child(indicator)))
            .children(self.trailing.map(|trailing| {
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .text_size(typography::text_sm())
                    .text_color(colors.subtle_foreground)
                    .when(has_hover_trailing, |this| this.group_hover(group.clone(), |style| style.invisible()))
                    .child(trailing)
            }))
            .children(self.hover_trailing.map(|actions| {
                div()
                    .absolute()
                    .right(px(4.))
                    .flex()
                    .items_center()
                    .invisible()
                    .group_hover(group.clone(), |style| style.visible())
                    .child(actions)
            }))
            .relative()
            .children(row_probe)
            .when_some(self.on_click, |this, handler| {
                this.on_click(move |event, window, cx| handler(event, window, cx))
            })
            .when_some(self.on_secondary, |this, handler| {
                this.on_mouse_down(MouseButton::Right, move |event, window, cx| handler(event, window, cx))
            })
            .children(mark)
    }
}

pub fn sidebar_hover_fill(cx: &App) -> gpui::Hsla {
    cx.theme().colors.accent.opacity(0.6)
}

pub fn sidebar_row<E: Styled + InteractiveElement>(row: E, active: bool, emphasized: bool, cx: &App) -> E {
    let theme = cx.theme();
    let colors = &theme.colors;
    let foreground = colors.foreground;
    if !active {
        let row = row.text_color(colors.muted_foreground);
        if settings::sidebar_fills_on_hover(cx) {
            let fill = sidebar_hover_fill(cx);
            return row.hover(move |style| style.bg(fill).text_color(foreground));
        }
        return row.hover(move |style| style.text_color(foreground));
    }
    let row = row.text_color(foreground);
    let fill = if emphasized { colors.selected_emphasized } else { colors.raised };
    row.bg(fill).shadow(theme.shadows.raised_inset.clone())
}

/// A list's quiet title, such as "Sessions", with its actions at the end.
#[derive(IntoElement)]
pub struct SectionLabel {
    label: SharedString,
    /// Shown in place of the label, such as a button that switches what the section shows.
    title: Option<AnyElement>,
    trailing: Option<AnyElement>,
}

impl SectionLabel {
    pub fn new(label: impl Into<SharedString>) -> Self {
        Self { label: label.into(), title: None, trailing: None }
    }

    /// A section title that is an element of its own, at the label's place and height.
    pub fn title(title: impl IntoElement) -> Self {
        Self { label: SharedString::default(), title: Some(title.into_any_element()), trailing: None }
    }

    pub fn trailing(mut self, element: impl IntoElement) -> Self {
        self.trailing = Some(element.into_any_element());
        self
    }
}

impl RenderOnce for SectionLabel {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let colors = &cx.theme().colors;
        div()
            .flex()
            .items_center()
            .min_w_0()
            .h(metrics::chrome_control())
            .gap(metrics::chrome_gap())
            .pl(px(6.))
            .pr(px(2.))
            .text_size(typography::text_sm())
            .font_weight(typography::MEDIUM)
            .text_color(colors.muted_foreground)
            .map(|this| match self.title {
                Some(title) => this.child(div().flex().flex_1().min_w_0().items_center().child(title)),
                None => this.child(div().flex_1().min_w_0().truncate().child(self.label)),
            })
            .children(self.trailing.map(|trailing| {
                div().flex().flex_none().items_center().gap(px(2.)).child(trailing)
            }))
    }
}

/// A group of a sidebar list under its caption: a chevron that turns while the group is folded,
/// the title and a count in the caption's quiet type, and the group's actions at the end while
/// the pointer is on the row. The whole row folds the group and takes the rows' hover, on the
/// sidebar's inset. Source Control's "Changes" and GitHub's "PRs" are both this, so a sidebar's
/// groups look and answer alike.
#[derive(IntoElement)]
pub struct SectionHeader {
    id: ElementId,
    label: SharedString,
    count: Option<usize>,
    expanded: bool,
    on_toggle: Option<ClickHandler>,
    trailing: Option<AnyElement>,
}

impl SectionHeader {
    pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>, expanded: bool) -> Self {
        Self { id: id.into(), label: label.into(), count: None, expanded, on_toggle: None, trailing: None }
    }

    /// How many the section holds, quiet after its title.
    pub fn count(mut self, count: usize) -> Self {
        self.count = Some(count);
        self
    }

    pub fn on_toggle(mut self, handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_toggle = Some(Rc::new(handler));
        self
    }

    /// The section's actions, at the row's end while the pointer is on it. A click on one is
    /// its own and does not fold the section.
    pub fn trailing(mut self, element: impl IntoElement) -> Self {
        self.trailing = Some(element.into_any_element());
        self
    }
}

impl RenderOnce for SectionHeader {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let subtle = cx.theme().colors.subtle_foreground;
        let group = SharedString::from(format!("section-{}", self.id));
        div().flex_none().px(metrics::sidebar_inset()).child(
            fold_row(self.id, self.expanded, cx)
                .role(gpui::Role::Button)
                .aria_label(self.label.clone())
                .aria_expanded(self.expanded)
                .children(crate::inspect::mark(crate::inspect::Role::Button, || self.label.clone()))
                .group(group.clone())
                .text_size(typography::text_caption())
                .child(div().min_w_0().truncate().text_color(subtle).child(self.label))
                .children(self.count.map(|count| div().flex_none().text_color(subtle).child(count.to_string())))
                .child(div().flex_1())
                .children(self.trailing.map(|actions| {
                    div()
                        .id("actions")
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap(px(2.))
                        .invisible()
                        .group_hover(group, |style| style.visible())
                        .on_click(|_, _, cx| cx.stop_propagation())
                        .child(actions)
                }))
                .when_some(self.on_toggle, |this, handler| this.on_click(move |event, window, cx| handler(event, window, cx))),
        )
    }
}

/// A folder's row over the files grouped under it in a sidebar list: the fold chevron, the folder
/// open or shut, its path and how many it holds. It folds on a click and takes the rows' hover.
/// Its box is a list row's and it brings no inset of its own, so it lines up with the rows of the
/// list it is put in.
#[derive(IntoElement)]
pub struct FolderRow {
    id: ElementId,
    label: SharedString,
    count: Option<usize>,
    expanded: bool,
    /// Drawn in the folder's place, for a folder that was given one.
    icon: Option<IconName>,
    /// The colour of that glyph, for a folder that was given one.
    accent: Option<Hsla>,
    /// A pin before the count, as a pinned session's row has.
    pinned: bool,
    /// Shown in place of the count, such as what a drop would do.
    note: Option<SharedString>,
    /// The row while something is being dragged on to it: the fold chevron gives way to the
    /// folder, and the label is the foreground colour, as a selected row's is.
    targeted: bool,
    trailing: Option<AnyElement>,
    on_toggle: Option<ClickHandler>,
    on_secondary: Option<MouseHandler>,
    indent: Pixels,
}

impl FolderRow {
    pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>, expanded: bool) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            count: None,
            expanded,
            icon: None,
            accent: None,
            pinned: false,
            note: None,
            targeted: false,
            trailing: None,
            on_toggle: None,
            on_secondary: None,
            indent: px(0.),
        }
    }

    /// Room before the chevron, for a folder nested in a tree.
    pub fn indent(mut self, indent: Pixels) -> Self {
        self.indent = indent;
        self
    }

    pub fn count(mut self, count: usize) -> Self {
        self.count = Some(count);
        self
    }

    /// A glyph in the folder's place, such as the one a session folder was given. Unlike the
    /// folder itself it does not open and shut: the chevron already says that.
    pub fn icon(mut self, icon: Option<IconName>) -> Self {
        self.icon = icon;
        self
    }

    /// The glyph's colour, for a folder that carries one.
    pub fn accent(mut self, accent: Option<Hsla>) -> Self {
        self.accent = accent;
        self
    }

    /// Shows a pin before the count, for a folder kept at the top of its list.
    pub fn pinned(mut self, pinned: bool) -> Self {
        self.pinned = pinned;
        self
    }

    /// A word in the count's place, such as "Move here" while a row is held over the folder.
    pub fn note(mut self, note: impl Into<SharedString>) -> Self {
        self.note = Some(note.into());
        self
    }

    /// Marks the row as what a drop would land in.
    pub fn targeted(mut self, targeted: bool) -> Self {
        self.targeted = targeted;
        self
    }

    /// The folder's actions, at the row's end while the pointer is on it. A click on one is its
    /// own and does not fold the folder.
    pub fn trailing(mut self, element: impl IntoElement) -> Self {
        self.trailing = Some(element.into_any_element());
        self
    }

    pub fn on_toggle(mut self, handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_toggle = Some(Rc::new(handler));
        self
    }

    pub fn on_secondary_mouse_down(mut self, handler: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_secondary = Some(Rc::new(handler));
        self
    }
}

impl RenderOnce for FolderRow {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let colors = &cx.theme().colors;
        let (subtle, muted) = (colors.subtle_foreground, colors.muted_foreground);
        let folder = match self.icon {
            Some(icon) => icon,
            None if self.expanded || self.targeted => IconName::FolderOpen,
            None => IconName::Folder,
        };
        let mark = crate::inspect::mark(crate::inspect::Role::Row, || self.label.clone());
        let group = SharedString::from(format!("folder-{}", self.id));
        let (label_color, icon_color) = match (self.targeted, self.accent) {
            (true, _) => (colors.foreground, colors.primary),
            (false, Some(accent)) => (muted, accent),
            (false, None) => (muted, subtle),
        };
        let note = self.note.clone();
        fold_row(self.id, self.expanded, cx)
            .pl(px(6.) + self.indent)
            .role(gpui::Role::Button)
            .aria_label(self.label.clone())
            .aria_expanded(self.expanded)
            .group(group.clone())
            .child(Icon::new(folder).size(IconSize::XSmall).color(icon_color))
            .child(div().min_w_0().truncate().text_size(typography::text_sm()).text_color(label_color).child(self.label))
            .child(div().flex_1())
            .children(self.pinned.then(|| Icon::new(IconName::Pin).size(IconSize::XSmall).color(subtle)))
            .children(match (note, self.count) {
                (Some(note), _) => Some(div().flex_none().text_size(typography::text_caption()).text_color(colors.primary).child(note)),
                (None, Some(count)) => Some(div().flex_none().text_size(typography::text_caption()).text_color(subtle).child(count.to_string())),
                (None, None) => None,
            })
            .children(self.trailing.map(|actions| {
                div()
                    .id("folder-actions")
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(2.))
                    .invisible()
                    .group_hover(group, |style| style.visible())
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .child(actions)
            }))
            .when_some(self.on_toggle, |this, handler| this.on_click(move |event, window, cx| handler(event, window, cx)))
            .when_some(self.on_secondary, |this, handler| {
                this.on_mouse_down(MouseButton::Right, move |event, window, cx| handler(event, window, cx))
            })
            .children(mark)
    }
}

/// What every row that folds the rows under it starts from, so a section's caption and a
/// folder's row have one box, one hover and one chevron: a list row with the chevron first.
fn fold_row(id: ElementId, expanded: bool, cx: &App) -> gpui::Stateful<gpui::Div> {
    let chevron = if expanded { IconName::ChevronDown } else { IconName::ChevronRight };
    div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(6.))
        .h(metrics::list_row())
        .px(px(6.))
        .rounded(metrics::radius_md())
        .map(|this| sidebar_row(this, false, false, cx))
        .child(Icon::new(chevron).size(IconSize::XSmall).color(cx.theme().colors.subtle_foreground))
}

/// Joins a multi-line label into one line so a row never grows taller than one line of text.
fn single_line(text: SharedString) -> SharedString {
    if !text.contains(['\n', '\r', '\t']) {
        return text;
    }
    text.split_whitespace().collect::<Vec<_>>().join(" ").into()
}

#[cfg(test)]
mod tests {
    use gpui::{Context, Render};

    use super::*;

    const LABEL: &str = "markdown_preview.rs";
    const DETAIL: &str = "crates/editor/src";

    struct Rows {
        text_width: Rc<Cell<Pixels>>,
        short: Rc<Cell<bool>>,
        enough: Rc<Cell<bool>>,
    }

    impl Render for Rows {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            let padding = px(12.);
            let row = |id: &'static str, width: Pixels, clipped: &Rc<Cell<bool>>| {
                div().w(width).child(SidebarListItem::new(id, LABEL).detail(DETAIL).clipped(clipped))
            };
            div()
                .size_full()
                .child(row("short", self.text_width.get() + padding - px(4.), &self.short))
                .child(row("enough", self.text_width.get() + padding + px(4.), &self.enough))
        }
    }

    struct Group {
        toggled: Rc<Cell<usize>>,
        acted: Rc<Cell<usize>>,
    }

    impl Render for Group {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            let (toggled, acted) = (self.toggled.clone(), self.acted.clone());
            let action = div().id("action").size(px(16.)).on_click(move |_, _, _| acted.set(acted.get() + 1));
            div().w(px(300.)).child(SectionHeader::new("group", "Changes", true).count(3).on_toggle(move |_, _, _| toggled.set(toggled.get() + 1)).trailing(action))
        }
    }

    #[gpui::test]
    fn a_section_header_folds_on_its_row_and_not_on_its_actions(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| theme::init(cx, None, theme::Appearance::Dark, false));
        let (toggled, acted) = (Rc::new(Cell::new(0)), Rc::new(Cell::new(0)));
        let (_group, cx) = cx.add_window_view({
            let (toggled, acted) = (toggled.clone(), acted.clone());
            |_, _| Group { toggled, acted }
        });
        cx.run_until_parked();
        let middle = metrics::list_row() / 2.;
        let click = |x: f32, cx: &mut gpui::VisualTestContext| {
            // The actions show once the pointer is on the row.
            cx.simulate_mouse_move(gpui::point(px(x), middle), None, gpui::Modifiers::default());
            cx.run_until_parked();
            cx.simulate_click(gpui::point(px(x), middle), gpui::Modifiers::default());
            cx.run_until_parked();
        };
        click(60., cx);
        assert_eq!((toggled.get(), acted.get()), (1, 0), "on the title");
        click(200., cx);
        assert_eq!((toggled.get(), acted.get()), (2, 0), "on the row's empty part");
        // The 16px action ends 6px inside the row, which ends 8px inside the 300px column.
        click(300. - 8. - 6. - 8., cx);
        assert_eq!((toggled.get(), acted.get()), (2, 1), "on the action");
    }

    struct OneRow {
        width: Rc<Cell<Pixels>>,
    }

    impl Render for OneRow {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            div().w(self.width.get()).child(SidebarListItem::new("row", LABEL).detail(DETAIL).trailing(div().w(px(40.)).child("M")).text_tooltip("the whole path"))
        }
    }

    #[gpui::test]
    fn the_text_tooltip_belongs_to_the_cut_text_and_not_the_rest_of_the_row(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| theme::init(cx, None, theme::Appearance::Dark, false));
        let width = Rc::new(Cell::new(px(200.)));
        let (_row, cx) = cx.add_window_view({
            let width = width.clone();
            |_, _| OneRow { width }
        });
        cx.run_until_parked();
        let asked_at = |x: Pixels, cx: &mut gpui::VisualTestContext| {
            crate::tooltip::BUILT.with_borrow_mut(|built| built.clear());
            // Off the row first, so gpui lets go of the tooltip it had.
            for at in [gpui::point(px(10.), px(300.)), gpui::point(x, px(12.))] {
                cx.simulate_mouse_move(at, None, gpui::Modifiers::default());
                cx.run_until_parked();
            }
            crate::tooltip::BUILT.with_borrow(|built| built.clone())
        };
        assert_eq!(asked_at(px(180.), cx), [], "over the row's meta");
        assert_eq!(asked_at(px(60.), cx), [("the whole path".into(), true)], "over the cut text");

        width.set(px(700.));
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        assert_eq!(asked_at(px(680.), cx), [], "over the row's meta");
        assert_eq!(asked_at(px(60.), cx), [("the whole path".into(), false)], "the text shows in full: nothing to add");
    }

    #[gpui::test]
    fn a_row_reports_whether_its_text_is_cut_short(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| theme::init(cx, None, theme::Appearance::Dark, false));
        let (text_width, short, enough) = (Rc::new(Cell::new(px(0.))), Rc::new(Cell::new(false)), Rc::new(Cell::new(true)));
        let (_rows, cx) = cx.add_window_view({
            let (text_width, short, enough) = (text_width.clone(), short.clone(), enough.clone());
            |_, _| Rows { text_width, short, enough }
        });
        let natural = cx.update(|window, _| {
            let style = window.text_style();
            let width = |text: &'static str, size: Pixels| window.text_system().shape_line(text.into(), size, &[style.to_run(text.len())], None).width;
            width(LABEL, typography::text_sm()) + px(6.) + width(DETAIL, typography::text_caption())
        });
        text_width.set(natural);
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        assert!(short.get(), "4px short of the name and its folder");
        assert!(!enough.get(), "4px to spare");
    }
}
