//! Sections that open and close: `ui/accordion.tsx` and `ui/collapsible.tsx`. The owner keeps
//! which are open and flips them in `on_toggle`.
//!
//! Every one of them opens the same way, through [`disclosure`]: the body grows to its own
//! height and fades in, and folds back the same way. A section that appears and disappears
//! between two frames reads as a redraw; this reads as the section opening, and it is the same
//! movement everywhere -- the rail's boxes, a panel's sections, an accordion on a page.

use std::{cell::Cell, rc::Rc, time::Duration};

use crate::scale::px;
use gpui::{AnyElement, App, ClickEvent, ElementId, IntoElement, Pixels, RenderOnce, SharedString, Window, canvas, div, prelude::*,};
use theme::ActiveTheme;

use crate::{Icon, IconName, IconSize, Transition, metrics, typography};

type ToggleHandler = Rc<dyn Fn(bool, &mut Window, &mut App)>;

/// How long a section takes to open or close. A shade quicker than a pane's motion: a section is
/// a smaller move, and it is usually one of several on the way to something else.
pub const DISCLOSURE_MOTION: Duration = Duration::from_millis(160);

/// A section's motion, kept per section id between frames: how far open it is, and the height its
/// body last measured.
struct Disclosure {
    motion: Transition,
    /// Written by the body's own measurement, read on the next frame. A plain cell, not the
    /// entity's state: a notify from inside a paint would redraw the window over and over.
    height: Rc<Cell<Pixels>>,
}

/// How far open a section is this frame: 0 shut, 1 open, and in between while it moves. Call it
/// where you decide whether to build the body at all -- a section whose rows cost something to
/// build skips them while this is 0 -- and give what it returns to [`disclosure_body`].
///
/// `id` is the section's, and has to be stable: the motion is kept under it between frames.
pub fn disclosure_frame(id: impl Into<ElementId>, open: bool, window: &mut Window, cx: &mut App) -> f32 {
    state(id, open, window, cx).update(cx, |state, _| state.motion.frame(open, window))
}

/// The body of a section, with the standard motion on it, at the openness [`disclosure_frame`]
/// gave. `None` while the section is shut -- give it to `children`, not `child`, so a shut
/// section adds no row and no gap to the column it is in.
///
/// The body is measured by a canvas inside it, so the first frame of an opening it has never
/// drawn before is spent measuring, clipped to nothing -- after that it knows the height to grow
/// to. Fully open it takes no height of its own, so a body that grows while it is open (a row
/// arriving) is not clipped to the height it had when it opened.
pub fn disclosure_body(id: impl Into<ElementId>, amount: f32, body: impl IntoElement, window: &mut Window, cx: &mut App) -> Option<AnyElement> {
    if amount <= 0.001 {
        return None;
    }
    let height = state(id, amount >= 1., window, cx).read(cx).height.clone();
    let measured = height.get();
    let settled = amount >= 1.;
    let measure = height.clone();
    div()
        .flex()
        .flex_col()
        .min_w_0()
        // Open, it is the body and nothing else. On the way, it is a window on to the body: the
        // body keeps its own height inside (`flex_none`), the window grows into it.
        .when(!settled, |this| this.flex_none().overflow_hidden().opacity(amount).h(measured * amount))
        .child(
            div().relative().flex().flex_col().flex_none().min_w_0().child(body).child(
                canvas(
                    move |bounds, window, _| {
                        if measure.get() != bounds.size.height {
                            measure.set(bounds.size.height);
                            window.refresh();
                        }
                    },
                    |_, _: (), _, _| {},
                )
                .absolute()
                .size_full(),
            ),
        )
        .into_any_element()
        .into()
}

/// The mark on a section's trigger: one chevron that turns a quarter clockwise as the section
/// opens, at the openness [`disclosure_frame`] gave. Two glyphs swapped at the halfway point
/// read as a flicker; one that turns is the same movement the body is making.
pub fn disclosure_chevron(amount: f32, color: gpui::Hsla) -> Icon {
    Icon::new(IconName::ChevronRight).size(IconSize::XSmall).color(color).rotation(0.25 * amount.clamp(0., 1.))
}

/// Both halves at once, for a section whose body is already built.
pub fn disclosure(id: impl Into<ElementId>, open: bool, body: impl IntoElement, window: &mut Window, cx: &mut App) -> Option<AnyElement> {
    let id = id.into();
    let amount = disclosure_frame(id.clone(), open, window, cx);
    disclosure_body(id, amount, body, window, cx)
}

fn state(id: impl Into<ElementId>, open: bool, window: &mut Window, cx: &mut App) -> gpui::Entity<Disclosure> {
    window.use_keyed_state((id.into(), "disclosure"), cx, |_, _| Disclosure {
        motion: Transition::new(open).duration(DISCLOSURE_MOTION),
        height: Rc::new(Cell::new(px(0.))),
    })
}

/// An accordion header (`AccordionTrigger`): the label and a chevron that turns down when open,
/// with an optional action at the far end.
#[derive(IntoElement)]
pub struct AccordionTrigger {
    name: Option<gpui::SharedString>,
    plane: crate::Plane,
    id: ElementId,
    label: AnyElement,
    open: bool,
    disabled: bool,
    action: Option<AnyElement>,
    on_toggle: Option<ToggleHandler>,
}

impl AccordionTrigger {
    pub fn new(id: impl Into<ElementId>, label: impl IntoElement) -> Self {
        Self { name: None, plane: crate::Plane::Content, id: id.into(), label: label.into_any_element(), open: false, disabled: false, action: None, on_toggle: None }
    }

    pub fn named(id: impl Into<ElementId>, label: impl Into<gpui::SharedString>) -> Self {
        let label = label.into();
        let mut trigger = Self::new(id, label.clone());
        trigger.name = Some(label);
        trigger
    }

    /// Names a trigger whose label is not plain text.
    pub fn aria_label(mut self, name: impl Into<SharedString>) -> Self {
        self.name = Some(name.into());
        self
    }

    pub fn plane(mut self, plane: crate::Plane) -> Self {
        self.plane = plane;
        self
    }

    pub fn open(mut self, open: bool) -> Self {
        self.open = open;
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn action(mut self, action: impl IntoElement) -> Self {
        self.action = Some(action.into_any_element());
        self
    }

    /// Called with the state it should become.
    pub fn on_toggle(mut self, handler: impl Fn(bool, &mut Window, &mut App) + 'static) -> Self {
        self.on_toggle = Some(Rc::new(handler));
        self
    }
}

impl RenderOnce for AccordionTrigger {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let colors = cx.theme().colors.clone();
        let open = self.open;
        let chevron = Icon::new(if open { IconName::ChevronDown } else { IconName::ChevronRight }).size(IconSize::XSmall).color(colors.subtle_foreground);
        let (hover_bg, hover_text) = (colors.accent, colors.foreground);
        div()
            .flex()
            .w_full()
            .min_w_0()
            .items_center()
            .justify_between()
            .gap(metrics::chrome_gap_tight())
            .bg(crate::plane_color(self.plane, cx))
            .child(
                div()
                    .id(self.id)
                    .when_some(self.name, |trigger, name| {
                        trigger.relative().role(gpui::Role::Button).aria_label(name.clone()).aria_expanded(open)
                            .children(crate::inspect::mark(crate::inspect::Role::Button, || name))
                    })
                    .flex()
                    .max_w_full()
                    .h(metrics::tab())
                    .items_center()
                    .gap(metrics::chrome_gap_tight())
                    .px(px(8.))
                    .rounded(metrics::radius_md())
                    .font_family(typography::ui_font())
                    .font_weight(typography::MEDIUM)
                    .text_size(typography::text_chrome())
                    .text_color(colors.muted_foreground)
                    .when(self.disabled, |this| this.opacity(0.5))
                    .when(!self.disabled, |this| this.hover(move |style| style.bg(hover_bg).text_color(hover_text)))
                    .child(div().min_w_0().truncate().child(self.label))
                    .child(chevron)
                    .when_some(self.on_toggle.filter(|_| !self.disabled), |this, handler| this.on_click(move |_: &ClickEvent, window, cx| handler(!open, window, cx))),
            )
            .children(self.action.map(|action| div().flex().flex_none().items_center().child(action)))
    }
}

/// One accordion section: its trigger and, while open, its content.
#[derive(IntoElement)]
pub struct AccordionItem {
    id: ElementId,
    trigger: AccordionTrigger,
    open: bool,
    children: Vec<AnyElement>,
}

impl AccordionItem {
    pub fn new(id: impl Into<ElementId>, label: impl IntoElement) -> Self {
        let id = id.into();
        Self { id: id.clone(), trigger: AccordionTrigger::new(id, label), open: false, children: Vec::new() }
    }

    pub fn aria_label(mut self, name: impl Into<SharedString>) -> Self {
        self.trigger = self.trigger.aria_label(name);
        self
    }

    pub fn open(mut self, open: bool) -> Self {
        self.open = open;
        self.trigger = self.trigger.open(open);
        self
    }

    pub fn action(mut self, action: impl IntoElement) -> Self {
        self.trigger = self.trigger.action(action);
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.trigger = self.trigger.disabled(disabled);
        self
    }

    pub fn on_toggle(mut self, handler: impl Fn(bool, &mut Window, &mut App) + 'static) -> Self {
        self.trigger = self.trigger.on_toggle(handler);
        self
    }
}

impl ParentElement for AccordionItem {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}

impl RenderOnce for AccordionItem {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let body = div().flex().flex_col().gap(px(4.)).text_size(typography::text_sm()).children(self.children);
        div().flex().flex_col().min_w_0().child(self.trigger).children(disclosure(self.id, self.open, body, window, cx))
    }
}

/// A column of [`AccordionItem`]s.
#[derive(IntoElement, Default)]
pub struct Accordion {
    gap: Option<gpui::Pixels>,
    children: Vec<AnyElement>,
}

impl Accordion {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn gap(mut self, gap: gpui::Pixels) -> Self {
        self.gap = Some(gap);
        self
    }
}

impl ParentElement for Accordion {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}

impl RenderOnce for Accordion {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        div().flex().flex_col().w_full().when_some(self.gap, |this, gap| this.gap(gap)).children(self.children)
    }
}

/// A trigger that shows or hides the content under it (`Collapsible`), unstyled.
#[derive(IntoElement)]
pub struct Collapsible {
    id: ElementId,
    open: bool,
    trigger: Option<AnyElement>,
    children: Vec<AnyElement>,
    on_open_change: Option<ToggleHandler>,
}

impl Collapsible {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self { id: id.into(), open: false, trigger: None, children: Vec::new(), on_open_change: None }
    }

    pub fn open(mut self, open: bool) -> Self {
        self.open = open;
        self
    }

    pub fn trigger(mut self, trigger: impl IntoElement) -> Self {
        self.trigger = Some(trigger.into_any_element());
        self
    }

    pub fn on_open_change(mut self, handler: impl Fn(bool, &mut Window, &mut App) + 'static) -> Self {
        self.on_open_change = Some(Rc::new(handler));
        self
    }
}

impl ParentElement for Collapsible {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}

impl RenderOnce for Collapsible {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let open = self.open;
        let id = self.id;
        let body = div().flex().flex_col().min_w_0().children(self.children);
        div()
            .flex()
            .flex_col()
            .children(self.trigger.map(|trigger| {
                div()
                    .id(id.clone())
                    .child(trigger)
                    .when_some(self.on_open_change, |this, handler| this.on_click(move |_: &ClickEvent, window, cx| handler(!open, window, cx)))
            }))
            .children(disclosure(id, open, body, window, cx))
    }
}
