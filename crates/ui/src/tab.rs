use crate::TooltipExt;
use std::rc::Rc;

use crate::scale::px;
use gpui::{
    App, ClickEvent, ElementId, InteractiveElement, IntoElement, ParentElement, RenderOnce,
    SharedString, StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder,
};
use theme::ActiveTheme;

use crate::{Icon, IconName, IconSize, Tooltip, metrics, typography};

type ClickHandler = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;
type MouseHandler = Rc<dyn Fn(&gpui::MouseDownEvent, &mut Window, &mut App)>;

/// An editor tab in a pane header: a pill that lifts while it is the one in front.
#[derive(IntoElement)]
pub struct Tab {
    id: ElementId,
    label: SharedString,
    detail: Option<SharedString>,
    icon: Option<IconName>,
    leading: Option<gpui::AnyElement>,
    indicator: Option<gpui::AnyElement>,
    active: bool,
    dirty: bool,
    pinned: bool,
    preview: bool,
    stretch: bool,
    closable: bool,
    show_close: Option<bool>,
    close_shortcut: Option<SharedString>,
    forced_hover: bool,
    on_click: Option<ClickHandler>,
    on_close: Option<ClickHandler>,
    on_secondary: Option<MouseHandler>,
    on_middle: Option<MouseHandler>,
}

impl Tab {
    pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            detail: None,
            icon: None,
            leading: None,
            indicator: None,
            active: false,
            dirty: false,
            pinned: false,
            preview: false,
            stretch: false,
            closable: true,
            show_close: None,
            close_shortcut: None,
            forced_hover: false,
            on_click: None,
            on_close: None,
            on_secondary: None,
            on_middle: None,
        }
    }

    /// The shortcut the close button's tooltip shows (`closeShortcut`).
    pub fn close_shortcut(mut self, shortcut: Option<SharedString>) -> Self {
        self.close_shortcut = shortcut;
        self
    }

    /// Draws the hover state without the pointer (state galleries and snapshots).
    pub fn force_hover(mut self, hovered: bool) -> Self {
        self.forced_hover = hovered;
        self
    }

    pub fn icon(mut self, icon: IconName) -> Self {
        self.icon = Some(icon);
        self
    }

    /// Something drawn in place of the icon, such as a project's glyph.
    pub fn leading(mut self, element: impl IntoElement) -> Self {
        self.leading = Some(element.into_any_element());
        self
    }

    /// Shown after the label, for state that needs the user (`TabDecoration.indicator`).
    pub fn indicator(mut self, element: impl IntoElement) -> Self {
        self.indicator = Some(element.into_any_element());
        self
    }

    pub fn active(mut self, active: bool) -> Self {
        self.active = active;
        self
    }

    pub fn dirty(mut self, dirty: bool) -> Self {
        self.dirty = dirty;
        self
    }

    /// A pinned tab shows a pin where the close button goes; `on_close` then unpins it.
    pub fn pinned(mut self, pinned: bool) -> Self {
        self.pinned = pinned;
        self
    }

    /// A preview tab, replaced by the next file opened, reads in italics (`TabLabel preview`).
    pub fn preview(mut self, preview: bool) -> Self {
        self.preview = preview;
        self
    }

    /// Dimmed text after the label, such as the folders that tell same-named files apart; it is
    /// cut short before the label is.
    pub fn detail(mut self, detail: Option<SharedString>) -> Self {
        self.detail = detail;
        self
    }

    /// Shares the strip's width with the other stretched tabs, its label centred, as window
    /// tabs do.
    pub fn stretch(mut self) -> Self {
        self.stretch = true;
        self
    }

    /// A tab that cannot be closed, such as the ones that switch a page between its views: no
    /// close button and no room kept for one, so the label sits in the middle of the pill.
    pub fn closable(mut self, closable: bool) -> Self {
        self.closable = closable;
        self
    }

    /// Keeps the close button shown instead of only on hover; by default it shows on the tab in
    /// front (`tabCloseButtonVisibility`).
    pub fn show_close(mut self, show: bool) -> Self {
        self.show_close = Some(show);
        self
    }

    /// The middle button, which closes the tab.
    pub fn on_middle_click(mut self, handler: impl Fn(&gpui::MouseDownEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_middle = Some(Rc::new(handler));
        self
    }

    pub fn on_click(mut self, handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Rc::new(handler));
        self
    }

    /// The tab's context menu.
    pub fn on_secondary_mouse_down(mut self, handler: impl Fn(&gpui::MouseDownEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_secondary = Some(Rc::new(handler));
        self
    }

    pub fn on_close(mut self, handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_close = Some(Rc::new(handler));
        self
    }
}

impl RenderOnce for Tab {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let mark = crate::inspect::mark(crate::inspect::Role::Tab, || self.label.clone());
        let theme = cx.theme();
        let colors = &theme.colors;
        let group = SharedString::from(format!("tab-{}", self.id));
        let text = if self.active { colors.foreground } else { colors.subtle_foreground };
        let close_id = ElementId::Name(format!("{}-close", self.id).into());
        let hover_fg = colors.foreground;
        let hover_bg = colors.segment_track;
        // Translucent, so it shows over the active tab's raised fill as well as a hovered tab's.
        let close_hover = colors.foreground.opacity(0.12);
        let forced = self.forced_hover && !self.active;
        let show_close = self.show_close.unwrap_or(self.active) || self.forced_hover;
        let text = if forced { hover_fg } else { text };

        // `TabItem`: 12px in front, 28px behind for the close button, which sits 4px from the
        // end as an extra-small ghost icon button (20px, subtle, a fill on hover) with 4px
        // between it and the label. Unsaved
        // changes show as an 8px primary dot after the label (`tab-bar-item.tsx`).
        let subtle = colors.subtle_foreground;
        let close_group = group.clone();
        div()
            .id(self.id)
            .role(gpui::Role::Tab)
            .aria_label(self.label.clone())
            .aria_selected(self.active)
            .group(group.clone())
            .relative()
            .flex()
            .items_center()
            .gap(metrics::chrome_gap())
            .h(metrics::tab())
            .when(self.stretch, |this| this.flex_1().min_w_0().justify_center().px(px(20.)))
            .when(!self.stretch && self.closable, |this| this.flex_none().min_w(px(80.)).max_w(metrics::tab_max_width()).pl(px(10.)).pr(px(24.)))
            .when(!self.stretch && !self.closable, |this| this.flex_none().max_w(metrics::tab_max_width()).px(px(10.)))
            // A pill, not a card: the tab strips read as a row of chips, and the curve wants the
            // extra step of inline padding so the label does not sit against it.
            .rounded_full()
            .text_size(typography::text_chrome())
            .text_color(text)
            .when(self.active, |this| {
                this.font_weight(typography::MEDIUM).bg(colors.segment_knob).shadow(theme.shadows.raised_inset.clone())
            })
            .when(self.active && theme::accessibility(cx).differentiate_without_color, |this| this.border_1().border_color(colors.border_strong))
            .when(!self.active, |this| this.hover(move |style| style.text_color(hover_fg).bg(hover_bg)))
            .when(forced, |this| this.bg(hover_bg))
            .children(self.leading)
            .children(self.icon.map(|icon| Icon::new(icon).size(IconSize::XSmall).color(text)))
            .child(match self.detail {
                None => div().min_w_0().when(!self.stretch, |this| this.flex_1()).truncate().when(self.preview, |this| this.italic()).child(self.label),
                Some(detail) => div()
                    .flex()
                    .items_baseline()
                    .gap(px(6.))
                    .min_w_0()
                    .overflow_hidden()
                    .when(!self.stretch, |this| this.flex_1())
                    .when(self.preview, |this| this.italic())
                    .child(div().flex_none().max_w_full().truncate().child(self.label))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .font_weight(gpui::FontWeight::NORMAL)
                            .text_size(typography::text_caption())
                            .text_color(text.opacity(0.6))
                            .child(detail),
                    ),
            })
            .when(self.dirty, |this| this.child(div().flex_none().size(px(8.)).rounded_full().bg(colors.primary)))
            .children(self.indicator)
            .when(self.closable, |this| this.child(
                div()
                    .id(close_id)
                    .absolute()
                    .top(px(2.))
                    .right(px(4.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(20.))
                    .rounded_full()
                    .group("ui-tab-close")
                    .text_color(subtle)
                    .hover(move |style| style.bg(close_hover))
                    .when(!show_close, |this| this.invisible().group_hover(close_group, |style| style.visible()))
                    .child(if self.pinned {
                        Icon::new(IconName::Pin).filled(true).size(IconSize::XSmall).color(colors.primary)
                    } else {
                        Icon::new(IconName::X).size(IconSize::XSmall).color(subtle).group_hover_color("ui-tab-close", hover_fg)
                    })
                    .anchored_tooltip({
                        let pinned = self.pinned;
                        let shortcut = self.close_shortcut.clone();
                        move || Tooltip::new(if pinned { "Unpin tab" } else { "Close" }).shortcut(shortcut.clone())
                    })
                    .when_some(self.on_close, |this, handler| {
                        this.on_click(move |event, window, cx| {
                            cx.stop_propagation();
                            handler(event, window, cx)
                        })
                    }),
            ))
            .when_some(self.on_click, |this, handler| {
                this.on_click(move |event, window, cx| handler(event, window, cx))
            })
            .when_some(self.on_secondary, |this, handler| {
                this.on_mouse_down(gpui::MouseButton::Right, move |event, window, cx| handler(event, window, cx))
            })
            .when_some(self.on_middle, |this, handler| {
                this.on_mouse_down(gpui::MouseButton::Middle, move |event, window, cx| handler(event, window, cx))
            })
            .children(mark)
    }
}

pub fn tab_drop_target<T: 'static>(after: bool, color: gpui::Hsla, accepts: impl Fn(&T) -> bool + 'static) -> gpui::Div {
    div()
        .absolute()
        .top_0()
        .bottom_0()
        .when(after, |half| half.left(gpui::relative(0.5)).right(-(metrics::chrome_gap() / 2.)).border_r_2())
        .when(!after, |half| half.right(gpui::relative(0.5)).left(-(metrics::chrome_gap() / 2.)).border_l_2())
        .border_color(gpui::transparent_black())
        .drag_over::<T>(move |style, dragged, _, _| if accepts(dragged) { style.border_color(color) } else { style })
}
