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

/// An editor tab in a pane header: a pill that lifts while it is the one in front. With
/// [`Tab::chrome`] it is a title-bar tab instead, as a browser draws them: the one in front is
/// cut from the content below and opens into it, the others lie flat on the title bar.
#[derive(IntoElement)]
pub struct Tab {
    id: ElementId,
    chrome: bool,
    separator: bool,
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
            chrome: false,
            separator: false,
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

    /// Draws the tab as a title-bar tab standing on the content below (see [`Tab`]). Put the
    /// strip in a row as tall as `metrics::pane_header()`, its tabs at the bottom, over a line
    /// in `divider` that the tab in front covers.
    pub fn chrome(mut self, chrome: bool) -> Self {
        self.chrome = chrome;
        self
    }

    /// A title-bar tab's thin rule at its end, between two tabs neither of which is in front.
    pub fn separator(mut self, separator: bool) -> Self {
        self.separator = separator;
        self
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
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        if self.chrome {
            return self.render_chrome(window, cx).into_any_element();
        }
        let mark = crate::inspect::mark(crate::inspect::Role::Tab, || self.label.clone());
        let theme = cx.theme();
        let colors = &theme.colors;
        let group = SharedString::from(format!("tab-{}", self.id));
        let text = if self.active { colors.foreground } else { colors.muted_foreground };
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
        let subtle = colors.muted_foreground;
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
                // No heavier weight in front: a wider label would resize the tab when picked.
                this.bg(colors.segment_knob).shadow(theme.shadows.raised_inset.clone())
            })
            // With the outline on, every tab keeps room for it, so the picked one does not grow.
            .when(theme::accessibility(cx).differentiate_without_color, |this| {
                this.border_1().border_color(if self.active { colors.border_strong } else { gpui::transparent_black() })
            })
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
            .into_any_element()
    }
}

impl Tab {
    /// The label, its detail, the dirty dot and the indicator, as both shapes lay them out.
    fn label_row(&mut self, text: gpui::Hsla, cx: &App) -> Vec<gpui::AnyElement> {
        let colors = &cx.theme().colors;
        let mut row: Vec<gpui::AnyElement> = Vec::new();
        row.extend(self.leading.take());
        row.extend(self.icon.map(|icon| Icon::new(icon).size(IconSize::XSmall).color(text).into_any_element()));
        let label = self.label.clone();
        row.push(match self.detail.take() {
            None => div().min_w_0().flex_1().truncate().when(self.preview, |this| this.italic()).child(label).into_any_element(),
            Some(detail) => div()
                .flex()
                .items_baseline()
                .gap(px(6.))
                .min_w_0()
                .flex_1()
                .overflow_hidden()
                .when(self.preview, |this| this.italic())
                .child(div().flex_none().max_w_full().truncate().child(label))
                .child(div().min_w_0().truncate().font_weight(gpui::FontWeight::NORMAL).text_size(typography::text_caption()).text_color(text.opacity(0.6)).child(detail))
                .into_any_element(),
        });
        if self.dirty {
            row.push(div().flex_none().size(px(8.)).rounded_full().bg(colors.primary).into_any_element());
        }
        row.extend(self.indicator.take());
        row
    }

    fn render_chrome(mut self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let mark = crate::inspect::mark(crate::inspect::Role::Tab, || self.label.clone());
        let theme = cx.theme();
        let colors = theme.colors.clone();
        let border = theme::accessibility(cx).differentiate_without_color;
        let group = SharedString::from(format!("tab-{}", self.id));
        let radius = metrics::chrome_tab_radius();
        let height = metrics::chrome_tab();
        // The tab in front is the content's colour and is outlined like the content's card; the
        // others lie on the title bar and only take a fill while hovered.
        let content = colors.background;
        let line = colors.divider;
        // The tabs behind take the title bar's own ink, `ButtonVariant::Chrome`'s: the muted one,
        // which the glass pane is solved to keep readable.
        let text = if self.active { colors.foreground } else { colors.muted_foreground };
        let forced = self.forced_hover && !self.active;
        let show_close = self.show_close.unwrap_or(self.active) || self.forced_hover;
        let hover_fg = colors.foreground;
        // A hovered tab behind is a hovered chrome button: the same fill, height and capsule.
        let hover_bg = colors.accent;
        let close_hover = colors.foreground.opacity(0.12);
        let subtle = colors.muted_foreground;
        let close_id = ElementId::Name(format!("{}-close", self.id).into());
        let close_group = group.clone();
        let closable = self.closable;
        let active = self.active;
        let row = self.label_row(if forced { hover_fg } else { text }, cx);

        let close = closable.then(|| {
            div()
                .id(close_id)
                .flex_none()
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
                .when_some(self.on_close.clone(), |this, handler| {
                    this.on_click(move |event, window, cx| {
                        cx.stop_propagation();
                        handler(event, window, cx)
                    })
                })
        });

        // What the tab shows, the same for both states: a hovered tab behind gets its fill as a
        // rounded plate inside the tab, as a browser's do, so it never touches the line below.
        let face = div()
            .flex()
            .items_center()
            .gap(metrics::chrome_gap())
            .size_full()
            .min_w_0()
            .pl(px(10.))
            .pr(if closable { px(6.) } else { px(10.) })
            .children(row)
            .children(close);
        let plate = div()
            .flex()
            .flex_1()
            .min_w_0()
            .my((height - metrics::control_md()) / 2.)
            .mx(px(2.))
            .rounded(metrics::control_md() / 2.)
            .when(!active, |this| this.group_hover(group.clone(), move |style| style.bg(hover_bg)))
            .when(forced, |this| this.bg(hover_bg))
            .child(face);

        // The tab in front: an outlined top with rounded corners, and a foot as tall as the
        // curve that covers the strip's line, flanked by two curves that turn the line up into
        // the tab's sides.
        // Each curve is the corner of the square outside a quarter circle centred on its top
        // outer corner. It is drawn as a ring cut off by the square, not as a content-coloured
        // square under a page-coloured one: with glass on the page is see-through, so a covering
        // square showed the content's square through it.
        let foot_curve = |left: bool| {
            // Where the circle's centre is, from the square's left edge.
            let centre = if left { px(0.) } else { radius };
            div()
                .absolute()
                .bottom_0()
                .size(radius)
                .when(left, |this| this.left(-radius))
                .when(!left, |this| this.right(-radius))
                .overflow_hidden()
                // The content fill: a ring from the curve out past the square's far corner.
                .child(
                    div()
                        .absolute()
                        .left(centre - radius * 2.)
                        .top(-radius * 2.)
                        .size(radius * 4.)
                        .rounded(radius * 2.)
                        .border(radius)
                        .border_color(content),
                )
                // The strip's line, turning up into the tab's side along the curve.
                .child(
                    div()
                        .absolute()
                        .left(centre - radius - px(1.))
                        .top(-radius - px(1.))
                        .size(radius * 2. + px(2.))
                        .rounded(radius + px(1.))
                        .border_1()
                        .border_color(line),
                )
        };

        div()
            .id(self.id)
            .role(gpui::Role::Tab)
            .aria_label(self.label.clone())
            .aria_selected(active)
            .group(group)
            .relative()
            .flex()
            .flex_col()
            .h(height)
            .when(self.stretch, |this| this.flex_1().min_w_0())
            .when(!self.stretch, |this| this.flex_none().min_w(px(96.)).max_w(px(220.)))
            .text_size(typography::text_chrome())
            .text_color(text)
            // One weight for both states: a heavier label in front is wider, so picking a tab
            // resized it and shifted every tab after it.
            .when(!active, |this| this.hover(move |style| style.text_color(hover_fg)))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .rounded_t(radius)
                    // The outline is there in both states, clear behind: drawn only in front, it
                    // made the picked tab 2px wider and shifted every tab after it.
                    .border_t_1()
                    .border_l_1()
                    .border_r_1()
                    .border_color(gpui::transparent_black())
                    .when(active, |this| this.bg(content).border_color(line))
                    .when(active && border, |this| this.border_color(colors.border_strong))
                    .child(plate),
            )
            .when(active, |this| {
                // Covers the last `radius` of the sides as well as the line, so the sides end
                // where the curves take over.
                this.child(div().flex_none().h(radius).mt(-radius).bg(content))
                    .child(foot_curve(true))
                    .child(foot_curve(false))
            })
            // The rule between two tabs behind, which a hovered tab hides as a browser's does.
            .when(self.separator && !active, |this| {
                this.child(
                    div()
                        .absolute()
                        .right(px(-0.5))
                        .top(px(10.))
                        .bottom(px(10.))
                        .w(px(1.))
                        .bg(line),
                )
            })
            .when_some(self.on_click, |this, handler| this.on_click(move |event, window, cx| handler(event, window, cx)))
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

#[cfg(all(test, target_os = "macos"))]
mod chrome_foot_curve_tests {
    //! Headless pixel regressions for the active title-bar tab's foot curve: it must flare into the
    //! card uncut, stay clipped sideways by the strip, and fade with the tab entry. A deferred draw
    //! (escapes the clip, ignores ancestor opacity) fails both.
    use crate::{Tab, metrics};
    use gpui::{
        App, AppContext, HeadlessAppContext, InteractiveElement, ParentElement, Render, ScrollHandle,
        StatefulInteractiveElement, Styled, Window, div, point, px, size,
    };
    use std::sync::Arc;
    use theme::Appearance;

    struct FootScene {
        scroll: ScrollHandle,
        opacity: f32,
    }

    impl Render for FootScene {
        fn render(&mut self, _: &mut Window, _cx: &mut gpui::Context<Self>) -> impl gpui::IntoElement {
            // Bright plane so the content-coloured curve stands out; strip laid out as the workbench's.
            div().size_full().bg(gpui::rgb(0xFFFFFF)).child(
                div()
                    .h(metrics::pane_header() + px(2.))
                    .w(px(300.))
                    .ml(px(20.))
                    .child(
                        div()
                            .id("foot-scroll")
                            .flex()
                            .h_full()
                            .w_full()
                            .self_start()
                            .items_end()
                            .px(metrics::chrome_tab_radius())
                            .pb(px(1.))
                            .overflow_x_scroll()
                            .track_scroll(&self.scroll)
                            .child(
                                div().opacity(self.opacity).child(
                                    Tab::new("foot-tab", "Session").chrome(true).active(true),
                                ),
                            )
                            // Trailing tabs make the strip scrollable past the active tab's foot.
                            .children((0..4).map(|i| {
                                Tab::new(gpui::ElementId::Name(format!("tail-{i}").into()), "Another session")
                                    .chrome(true)
                            })),
                    ),
            )
        }
    }

    fn capture(opacity: f32, scroll_x: f32) -> image::RgbaImage {
        // AppleTextSystem + Metal headless renderer build off the main thread (MacPlatform cannot).
        let text_system = std::sync::Arc::new(gpui_apple::AppleTextSystem::new());
        let mut cx = HeadlessAppContext::with_platform(text_system, Arc::new(crate::Assets), || {
            gpui_platform::current_headless_renderer()
        });
        cx.update(|cx| {
            crate::load_fonts(cx).unwrap();
            crate::init(cx);
            theme::init(cx, None, Appearance::Dark, false);
        });
        let scroll = ScrollHandle::new();
        let window = cx
            .open_window(size(px(400.), px(400.)), |_, cx| {
                cx.new(|_| FootScene { scroll: scroll.clone(), opacity })
            })
            .unwrap();
        cx.run_until_parked();
        scroll.set_offset(point(px(-scroll_x), px(0.)));
        cx.update_window(window.into(), |_, window, _| window.refresh()).unwrap();
        cx.run_until_parked();
        cx.capture_screenshot(window.into()).unwrap()
    }

    /// Whether any pixel in the box is dark (the content-coloured curve/tab over the bright plane).
    fn has_dark(img: &image::RgbaImage, x0: u32, x1: u32, y0: u32, y1: u32) -> bool {
        (y0..y1).any(|y| (x0..x1).any(|x| {
            let p = img.get_pixel(x, y);
            p[0] < 100 && p[1] < 100 && p[2] < 100
        }))
    }

    #[test]
    fn foot_curve_fades_with_the_tab_entry() {
        let _held = crate::scale::TEST_LOCK.lock().unwrap_or_else(|h| h.into_inner());
        crate::scale::set_zoom_for_test(1.0);
        // Left of the tab body (left edge at 28 logical): curve only. A deferred draw paints it
        // opaque at both opacities, making the frames identical here.
        let full = capture(1.0, 0.0);
        let faded = capture(0.5, 0.0);
        let s = full.width() / 400; // headless capture scale
        let region = |img: &image::RgbaImage| -> Vec<[u8; 4]> {
            (24 * s..42 * s).flat_map(|y| (20 * s..28 * s).map(move |x| img.get_pixel(x, y).0)).collect()
        };
        assert!(has_dark(&full, 20 * s, 28 * s, 24 * s, 42 * s), "the foot curve did not render at full opacity");
        assert_ne!(region(&full), region(&faded), "the foot curve ignored the tab's entry opacity (deferred?)");
    }

    #[test]
    fn foot_curve_stays_clipped_sideways_when_scrolled_past_the_edge() {
        let _held = crate::scale::TEST_LOCK.lock().unwrap_or_else(|h| h.into_inner());
        crate::scale::set_zoom_for_test(1.0);
        // Scroll the active tab's foot past the strip's leading edge (x=20 logical); the clip must
        // still bound it.
        let scrolled = capture(1.0, 12.0);
        let s = scrolled.width() / 400;
        assert!(!has_dark(&scrolled, 4 * s, 20 * s, 24 * s, 38 * s), "the foot curve painted outside the strip's horizontal clip (deferred?)");
    }

    #[test]
    fn foot_curve_stays_on_the_card_edge_at_zoom() {
        let _held = crate::scale::TEST_LOCK.lock().unwrap_or_else(|h| h.into_inner());
        crate::scale::set_zoom_for_test(3.0);
        let img = capture(1.0, 0.0);
        crate::scale::set_zoom_for_test(1.0);
        // The clearance is an unscaled pixel, so the flare must still reach the card edge at 300%.
        // Zoom-scaled padding would lift the tab short of it, leaving a white seam.
        let s = img.width() / 400;
        let z = 3.0;
        let tab_left = (20.0 + 8.0 * z) as u32;
        let edge = (40.0 * z + 1.0) as u32;
        assert!(has_dark(&img, 20 * s, tab_left * s, (edge - 1) * s, (edge + 1) * s),
            "the foot curve lifted off the card edge at 300% zoom (scaled padding?)");
    }
}
