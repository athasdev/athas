use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use gpui::prelude::*;
use crate::scale::px;
use gpui::{
    AnyElement, AnyView, App, Bounds, Context, Element, GlobalElementId, InspectorElementId, IntoElement, LayoutId,
    ParentElement, Pixels, Point, Render, SharedString, Style, Styled, Task, Window, canvas, div, point, size,
};
use theme::ActiveTheme;

use crate::{Kbd, typography};

/// How long the pointer rests on a control before its tooltip opens (`TooltipProvider delay`).
pub const TOOLTIP_DELAY: Duration = Duration::from_millis(800);
/// gpui's own wait before it builds a tooltip set with plain `.tooltip(...)`.
const GPUI_DELAY: Duration = Duration::from_millis(500);
/// Space between the control and the tooltip (`sideOffset={4}`).
const SIDE_OFFSET: f32 = 4.;
/// How close a tooltip may come to the window's edge before it flips or shifts (`collisionPadding`).
const COLLISION_PADDING: f32 = 8.;

/// Which side of its control a tooltip opens on. Top unless a vertical rail says otherwise
/// (`OverlaySideProvider side="right"` around the activity bar).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TooltipSide {
    #[default]
    Top,
    Bottom,
    Left,
    Right,
}

#[cfg(test)]
thread_local! {
    /// Each tooltip gpui asked for in this test, and whether it may open.
    pub(crate) static BUILT: RefCell<Vec<(SharedString, bool)>> = const { RefCell::new(Vec::new()) };
}

/// What a tooltip keeps of its control from one frame to the next: where it is, and whether a
/// frame has been drawn with the pointer off it since the tooltip last began to wait.
#[derive(Default)]
struct Control {
    bounds: Cell<Option<Bounds<Pixels>>>,
    left: Cell<bool>,
}

/// The control a tooltip belongs to, followed while the control is laid out. Put
/// [`TooltipAnchor::probe`] inside the control and pass the anchor to [`Tooltip::anchor`];
/// [`TooltipExt::anchored_tooltip`] does both.
#[derive(Clone, Default)]
pub struct TooltipAnchor(Rc<RefCell<Option<Rc<Control>>>>);

impl TooltipAnchor {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn bounds(&self) -> Option<Bounds<Pixels>> {
        self.0.borrow().as_ref().and_then(|control| control.bounds.get())
    }

    /// An empty child covering its parent that records the parent's window bounds, and that the
    /// pointer was off them, in state kept under the parent across frames.
    pub fn probe(&self) -> impl IntoElement {
        let anchor = self.0.clone();
        canvas(
            move |bounds, window, _| {
                let control = window.with_global_id("tooltip-anchor".into(), |id, window| {
                    window.with_element_state(id, |control: Option<Rc<Control>>, _| {
                        let control = control.unwrap_or_default();
                        (control.clone(), control)
                    })
                });
                control.bounds.set(Some(bounds));
                if !bounds.contains(&window.mouse_position()) {
                    control.left.set(true);
                }
                *anchor.borrow_mut() = Some(control);
            },
            |_, _, _, _| {},
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full()
    }
}

/// A short label beside the control it names, with the control's shortcut: `rounded-md bg-overlay
/// px-2 py-1 ui-text-chrome text-foreground shadow-popover`, 4px from the control on its side
/// (top by default), centred on it, flipped or shifted 8px inside the window, opened after 800ms.
///
/// Every tooltip waits the full delay. The original opened the next one at once for 400ms after
/// one closed (`timeout`); here that made the same button answer at once or after a wait with
/// no pattern a user could see, so it is gone.
///
/// gpui does not always close a tooltip when the pointer leaves its control: while a tooltip
/// later in the frame is up, it never asks the earlier ones, and their views live on with the
/// wait long over. Back on such a control the tooltip was there at once. An anchored tooltip
/// therefore takes the pointer's leaving from its control ([`Control::left`]) and waits again.
pub struct Tooltip {
    text: SharedString,
    shortcut: Option<SharedString>,
    side: TooltipSide,
    anchor: Option<Rc<Control>>,
    over: Option<Rc<Control>>,
    pointer: Point<Pixels>,
    wait: Duration,
    visible: bool,
    enabled: bool,
    _timer: Option<Task<()>>,
}

impl Tooltip {
    pub fn new(text: impl Into<SharedString>) -> Self {
        Self {
            text: text.into(),
            shortcut: None,
            side: TooltipSide::Top,
            anchor: None,
            over: None,
            pointer: Point::default(),
            // Plain `.tooltip(...)` already waited gpui's 500ms; make up the rest of the 800.
            wait: TOOLTIP_DELAY.saturating_sub(GPUI_DELAY),
            visible: false,
            enabled: true,
            _timer: None,
        }
    }

    pub fn shortcut(mut self, shortcut: Option<SharedString>) -> Self {
        self.shortcut = shortcut;
        self
    }

    pub fn side(mut self, side: TooltipSide) -> Self {
        self.side = side;
        self
    }

    /// The control's bounds; without them the tooltip sits beside the pointer.
    pub fn anchor(mut self, anchor: &TooltipAnchor) -> Self {
        self.anchor = anchor.0.borrow().clone();
        self
    }

    /// Draws the tooltip beside `anchor`'s control in place of its own: for a tooltip that
    /// belongs to part of a row (the pointer must be on that part) and speaks for the row.
    pub fn over(mut self, anchor: &TooltipAnchor) -> Self {
        self.over = anchor.0.borrow().clone();
        self
    }

    pub fn anchor_bounds(mut self, bounds: Option<Bounds<Pixels>>) -> Self {
        self.anchor = bounds.map(|bounds| Rc::new(Control { bounds: Cell::new(Some(bounds)), left: Cell::new(false) }));
        self
    }

    /// `false` keeps the tooltip closed: for one that would only repeat what its control already
    /// shows in full, such as a row's text that is not cut short.
    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    /// How long the tooltip waits after gpui builds it (gpui's own delay comes first).
    pub fn wait(mut self, wait: Duration) -> Self {
        self.wait = wait;
        self
    }

    pub fn build(mut self, window: &mut Window, cx: &mut App) -> AnyView {
        #[cfg(test)]
        BUILT.with_borrow_mut(|built| built.push((self.text.clone(), self.enabled)));
        self.pointer = window.mouse_position();
        cx.new(|cx: &mut Context<Self>| {
            if self.enabled {
                self.begin_wait(cx);
            }
            self
        })
        .into()
    }

    /// Opens after the wait, unless the pointer has left the control by then.
    fn begin_wait(&mut self, cx: &mut Context<Self>) {
        if let Some(control) = &self.anchor {
            control.left.set(false);
        }
        let wait = self.wait;
        self.visible = wait.is_zero();
        self._timer = (!wait.is_zero()).then(|| {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(wait).await;
                this.update(cx, |this, cx| {
                    if !this.pointer_left() {
                        this.visible = true;
                        cx.notify();
                    }
                })
                .ok();
            })
        });
    }

    /// The bounds the tooltip is drawn beside.
    fn target(&self) -> Option<Bounds<Pixels>> {
        self.over.as_ref().or(self.anchor.as_ref()).and_then(|control| control.bounds.get())
    }

    fn pointer_left(&self) -> bool {
        self.anchor.as_ref().is_some_and(|control| control.left.get())
    }

    pub fn text(text: impl Into<SharedString>) -> impl Fn(&mut Window, &mut App) -> AnyView {
        let text = text.into();
        move |window, cx| Tooltip::new(text.clone()).build(window, cx)
    }

    /// The tooltip's box alone, as it draws once open (for galleries and snapshots).
    pub fn bubble(text: impl Into<SharedString>, shortcut: Option<SharedString>, cx: &App) -> AnyElement {
        let theme = cx.theme();
        div()
            .flex()
            .flex_none()
            .items_center()
            .whitespace_nowrap()
            .gap(px(8.))
            .px(px(8.))
            .py(px(4.))
            .rounded(crate::metrics::radius_md())
            .bg(theme.colors.overlay)
            .shadow(theme.shadows.popover.clone())
            .text_size(typography::text_sm())
            .font_family(typography::ui_font())
            .text_color(theme.colors.foreground)
            .child(text.into())
            .children(shortcut.map(Kbd::new))
            .into_any_element()
    }
}

impl Render for Tooltip {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.pointer_left() {
            self.visible = false;
            let back = self.anchor.as_ref().and_then(|control| control.bounds.get()).is_some_and(|bounds| bounds.contains(&window.mouse_position()));
            if back && self.enabled {
                self.begin_wait(cx);
            }
        }
        if !self.visible {
            return div().into_any_element();
        }
        let target = self.target().unwrap_or_else(|| {
            // No control bounds: treat a 20px band around the pointer as the control.
            Bounds::new(point(self.pointer.x, self.pointer.y - px(10.)), size(px(0.), px(20.)))
        });
        // The bubble fades up once the wait is over, rather than snapping in under the pointer.
        let bubble = crate::enter("tooltip-enter", Tooltip::bubble(self.text.clone(), self.shortcut.clone(), cx));
        TooltipPlacement { child: Some(bubble), target, side: self.side }.into_any_element()
    }
}

/// Where a tooltip of `tooltip` size goes beside `target` inside a `viewport`-sized window:
/// on `side`, 4px off, centred, flipped to the other side when it would cross the 8px padding
/// and the other side has room, then shifted back inside the padding.
pub fn tooltip_origin(
    target: Bounds<Pixels>,
    tooltip: gpui::Size<Pixels>,
    viewport: gpui::Size<Pixels>,
    side: TooltipSide,
) -> Point<Pixels> {
    let offset = px(SIDE_OFFSET);
    let pad = px(COLLISION_PADDING);
    let place = |side: TooltipSide| match side {
        TooltipSide::Top => point(target.center().x - tooltip.width / 2., target.top() - offset - tooltip.height),
        TooltipSide::Bottom => point(target.center().x - tooltip.width / 2., target.bottom() + offset),
        TooltipSide::Left => point(target.left() - offset - tooltip.width, target.center().y - tooltip.height / 2.),
        TooltipSide::Right => point(target.right() + offset, target.center().y - tooltip.height / 2.),
    };
    let fits = |side: TooltipSide, origin: Point<Pixels>| match side {
        TooltipSide::Top => origin.y >= pad,
        TooltipSide::Bottom => origin.y + tooltip.height <= viewport.height - pad,
        TooltipSide::Left => origin.x >= pad,
        TooltipSide::Right => origin.x + tooltip.width <= viewport.width - pad,
    };
    let opposite = match side {
        TooltipSide::Top => TooltipSide::Bottom,
        TooltipSide::Bottom => TooltipSide::Top,
        TooltipSide::Left => TooltipSide::Right,
        TooltipSide::Right => TooltipSide::Left,
    };
    let mut origin = place(side);
    if !fits(side, origin) {
        let flipped = place(opposite);
        if fits(opposite, flipped) {
            origin = flipped;
        }
    }
    let clamp = |value: Pixels, length: Pixels, limit: Pixels| {
        let max = (limit - pad - length).max(pad);
        value.max(pad).min(max)
    };
    match side {
        TooltipSide::Top | TooltipSide::Bottom => origin.x = clamp(origin.x, tooltip.width, viewport.width),
        TooltipSide::Left | TooltipSide::Right => origin.y = clamp(origin.y, tooltip.height, viewport.height),
    }
    origin
}

/// Lays its child out at its own size and moves it next to `target` (window coordinates),
/// wherever gpui put the tooltip view.
struct TooltipPlacement {
    child: Option<AnyElement>,
    target: Bounds<Pixels>,
    side: TooltipSide,
}

impl Element for TooltipPlacement {
    type RequestLayoutState = Option<LayoutId>;
    type PrepaintState = ();

    fn id(&self) -> Option<gpui::ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let child_id = self.child.as_mut().map(|child| child.request_layout(window, cx));
        let mut style = Style::default();
        style.position = gpui::Position::Absolute;
        style.display = gpui::Display::Flex;
        let layout_id = window.request_layout(style, child_id, cx);
        (layout_id, child_id)
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        child_id: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let (Some(child), Some(child_id)) = (self.child.as_mut(), *child_id) else { return };
        let child_bounds = window.layout_bounds(child_id);
        let origin = tooltip_origin(self.target, child_bounds.size, window.viewport_size(), self.side);
        let offset = origin - child_bounds.origin;
        let _ = bounds;
        window.with_element_offset(offset, |window| child.prepaint(window, cx));
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        _prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        if let Some(child) = self.child.as_mut() {
            child.paint(window, cx);
        }
    }
}

/// `.tooltip(...)` anchored to the element it is set on, as the original's tooltips are: the
/// element records its bounds while it is laid out, and the tooltip opens 4px off it after 800ms.
pub trait TooltipExt: StatefulInteractiveElement + ParentElement + Sized {
    fn anchored_tooltip(self, tooltip: impl Fn() -> Tooltip + 'static) -> Self {
        let anchor = TooltipAnchor::new();
        let probe = anchor.probe();
        self.child(probe).tooltip_show_delay(Duration::ZERO).tooltip(move |window, cx| {
            tooltip().anchor(&anchor).wait(TOOLTIP_DELAY).build(window, cx)
        })
    }
}

impl<E: StatefulInteractiveElement + ParentElement + Sized> TooltipExt for E {}

#[cfg(test)]
mod tests {
    use super::*;

    type Built = Rc<std::cell::RefCell<Vec<(&'static str, gpui::Entity<Tooltip>)>>>;

    struct Buttons {
        built: Built,
    }

    impl Render for Buttons {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            let button = |name: &'static str| {
                let built = self.built.clone();
                div().id(name).w(gpui::px(100.)).h(gpui::px(30.)).tooltip_show_delay(Duration::ZERO).tooltip(move |window, cx| {
                    let view = Tooltip::new(name).wait(TOOLTIP_DELAY).build(window, cx);
                    built.borrow_mut().push((name, view.clone().downcast::<Tooltip>().unwrap()));
                    view
                })
            };
            div().size_full().child(button("first")).child(button("second"))
        }
    }

    #[gpui::test]
    fn a_tooltip_waits_the_full_delay_right_after_another_showed(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| theme::init(cx, None, theme::Appearance::Dark, false));
        let built = Built::default();
        let (_view, cx) = cx.add_window_view({
            let built = built.clone();
            |_, _| Buttons { built }
        });
        cx.run_until_parked();
        let mut rest_at = |y: f32, wait: Duration| {
            cx.simulate_mouse_move(point(gpui::px(50.), gpui::px(y)), None, gpui::Modifiers::default());
            cx.run_until_parked();
            cx.executor().advance_clock(wait);
            cx.run_until_parked();
            let (name, tooltip) = built.borrow().last().cloned().unwrap();
            (name, tooltip.read_with(cx, |tooltip, _| tooltip.visible))
        };
        assert_eq!(rest_at(10., TOOLTIP_DELAY), ("first", true));
        assert_eq!(rest_at(40., Duration::ZERO), ("second", false));
        assert_eq!(rest_at(41., TOOLTIP_DELAY - Duration::from_millis(1)), ("second", false));
        assert_eq!(rest_at(42., Duration::from_millis(1)), ("second", true));
    }

    type Seen = Rc<std::cell::RefCell<Vec<(&'static str, gpui::WeakEntity<Tooltip>)>>>;

    /// Two controls that share their middle 50px, each with a tooltip as `anchored_tooltip` sets one.
    struct Overlapping {
        seen: Seen,
    }

    impl Render for Overlapping {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            let control = |name: &'static str, left: f32| {
                let (seen, anchor) = (self.seen.clone(), TooltipAnchor::new());
                div().id(name).absolute().top_0().left(gpui::px(left)).w(gpui::px(100.)).h(gpui::px(30.)).child(anchor.probe()).tooltip_show_delay(Duration::ZERO).tooltip(
                    move |window, cx| {
                        let view = Tooltip::new(name).anchor(&anchor).wait(TOOLTIP_DELAY).build(window, cx);
                        seen.borrow_mut().push((name, view.clone().downcast::<Tooltip>().unwrap().downgrade()));
                        view
                    },
                )
            };
            div().size_full().relative().child(control("first", 0.)).child(control("second", 50.))
        }
    }

    #[gpui::test]
    fn a_tooltip_gpui_kept_waits_again_when_the_pointer_returns(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| theme::init(cx, None, theme::Appearance::Dark, false));
        let seen = Seen::default();
        let (_view, cx) = cx.add_window_view({
            let seen = seen.clone();
            |_, _| Overlapping { seen }
        });
        cx.run_until_parked();
        let mut rest_at = |x: f32, wait: Duration| {
            cx.simulate_mouse_move(point(gpui::px(x), gpui::px(10.)), None, gpui::Modifiers::default());
            cx.run_until_parked();
            cx.executor().advance_clock(wait);
            cx.run_until_parked();
            let first: Vec<bool> = seen
                .borrow()
                .iter()
                .filter(|(name, _)| *name == "first")
                .filter_map(|(_, tooltip)| tooltip.upgrade())
                .map(|tooltip| tooltip.read_with(cx, |tooltip, _| tooltip.visible))
                .collect();
            first
        };
        let brief = Duration::from_millis(10);
        assert_eq!(rest_at(20., brief), [false]);
        // Through the shared part onto the second alone: gpui draws the later tooltip and never
        // asks the first whether its control is still under the pointer, so the first lives on.
        rest_at(70., brief);
        assert_eq!(rest_at(130., TOOLTIP_DELAY * 2), [false], "the pointer left its control long ago");
        assert_eq!(rest_at(20., Duration::ZERO), [false], "back on the first: it waits again");
        assert_eq!(rest_at(21., TOOLTIP_DELAY - Duration::from_millis(1)), [false]);
        assert_eq!(rest_at(22., Duration::from_millis(1)), [true]);
    }

    #[test]
    fn a_tooltip_told_to_sits_over_another_control_than_its_own() {
        let text = bounds(40., 100., 120., 20.);
        let row = bounds(8., 96., 300., 28.);
        let row_anchor = TooltipAnchor(Rc::new(RefCell::new(Some(Rc::new(Control { bounds: Cell::new(Some(row)), left: Cell::new(false) })))));
        assert_eq!(Tooltip::new("path").anchor_bounds(Some(text)).target(), Some(text));
        assert_eq!(Tooltip::new("path").anchor_bounds(Some(text)).over(&row_anchor).target(), Some(row));
    }

    fn bounds(x: f32, y: f32, w: f32, h: f32) -> Bounds<Pixels> {
        Bounds::new(point(px(x), px(y)), size(px(w), px(h)))
    }

    #[test]
    fn tooltip_sits_centred_four_pixels_above() {
        let _held = crate::scale::TEST_LOCK.lock().unwrap_or_else(|held| held.into_inner());
        let origin = tooltip_origin(bounds(100., 100., 28., 28.), size(px(60.), px(24.)), size(px(1400.), px(900.)), TooltipSide::Top);
        assert_eq!(origin, point(px(84.), px(72.)));
    }

    #[test]
    fn tooltip_flips_below_at_the_top_edge_and_shifts_inside() {
        let _held = crate::scale::TEST_LOCK.lock().unwrap_or_else(|held| held.into_inner());
        let origin = tooltip_origin(bounds(2., 4., 28., 28.), size(px(60.), px(24.)), size(px(1400.), px(900.)), TooltipSide::Top);
        assert_eq!(origin, point(px(8.), px(36.)));
    }

    #[test]
    fn right_side_tooltip_flips_left_at_the_window_edge() {
        let _held = crate::scale::TEST_LOCK.lock().unwrap_or_else(|held| held.into_inner());
        let origin = tooltip_origin(bounds(1380., 100., 20., 20.), size(px(60.), px(20.)), size(px(1400.), px(900.)), TooltipSide::Right);
        assert_eq!(origin, point(px(1316.), px(100.)));
    }
}
