//! The fade at a scrolling area's clipped edge.
//!
//! A list that runs past its box gives nothing away: the last row is cut mid-height if you are
//! lucky, and sits flush with the edge if you are not. The scrollbar only appears while you are
//! already scrolling, so before you touch it there is nothing to say the list goes on.
//!
//! So whichever edge is hiding something fades into the surface behind it. Flat when everything
//! fits -- the fade is the sign that there is more, and it is the same sign everywhere.
//!
//! Glass is the one surface a fade cannot be painted on: the plane is a see-through tint, and a
//! band of the same tint laid over it doubles it into a darker stripe that stops in a hard edge.
//! There a clipped edge says so with a hairline in the divider colour instead, as the system's
//! own scroll edges do, and a sideways strip fades its items (`side_fade_opacity`).

use gpui::{Div, Hsla, IntoElement, ParentElement, ScrollHandle, Styled, div, linear_color_stop, linear_gradient, prelude::*};

use crate::scale::px;

/// How far the fade reaches in. Deep enough to read as a fade rather than a line, shallow enough
/// that it hints at the edge without hiding a row: at a row's depth it read as padding.
const DEPTH: f32 = 8.;

/// How far a sideways fade reaches in, the depth the centre's tab strip fades at.
const SIDE_DEPTH: f32 = 24.;

/// A pixel of slack: a list scrolled to its very end lands a hair short often enough that an
/// exact comparison leaves the fade on over nothing.
const SLACK: f32 = 1.;

/// Wraps a scrolling element so whichever edge hides content fades into `plane`, the colour of
/// the surface it sits on.
///
/// The wrapper does the positioning, so the element passed in keeps its own `overflow_y_scroll`,
/// its scroll handle and its scrollbar. The fades take no pointer events: they are unidentified
/// divs, which GPUI does not hit-test.
pub fn faded_scroll(content: impl IntoElement, handle: &ScrollHandle, plane: Hsla, cx: &gpui::App) -> Div {
    // `offset().y` is 0 at the top and goes negative as the content rises; `max_offset().y` is
    // how far it can go. Both are 0 before the first layout, which reads as "nothing hidden" --
    // the right answer for a frame that has not measured anything yet.
    faded_vertical(content, -handle.offset().y, handle.max_offset().y, plane, cx)
}

/// The same for a `list`, which only knows the rows it has measured.
pub fn faded_list_scroll(content: impl IntoElement, state: &gpui::ListState, plane: Hsla, cx: &gpui::App) -> Div {
    faded_vertical(content, -state.scroll_px_offset_for_scrollbar().y, state.max_offset_for_scrollbar().y, plane, cx)
}

fn faded_vertical(content: impl IntoElement, scrolled: gpui::Pixels, furthest: gpui::Pixels, plane: Hsla, cx: &gpui::App) -> Div {
    // No `flex_1` and no height of its own: the wrapper takes whatever shape the caller gives
    // it, so a panel that fills and a popup that grows to a maximum both keep theirs.
    div().relative().flex().flex_col().min_h_0().min_w_0().child(content).children(edge_fades(scrolled, furthest, plane, cx))
}

/// The fades themselves, for a `relative` parent that already holds the scrolling element -- an
/// element that builds its own wrapper (`ScrollArea`) adds these rather than wrapping again.
/// Empty while everything fits, so the fade stays the sign that there is more.
pub fn edge_fades(scrolled: gpui::Pixels, furthest: gpui::Pixels, plane: Hsla, cx: &gpui::App) -> Vec<Div> {
    let line = edge_line(plane, cx);
    let mut fades = Vec::new();
    if scrolled > px(SLACK) {
        fades.push(fade(plane, line, true));
    }
    if scrolled < furthest - px(SLACK) {
        fades.push(fade(plane, line, false));
    }
    fades
}

/// The hairline a clipped edge draws over a see-through plane in place of a fade; `None` where
/// the plane is opaque and the fade can be painted.
pub(crate) fn edge_line(plane: Hsla, cx: &gpui::App) -> Option<Hsla> {
    see_through(plane).then(|| theme::ActiveTheme::theme(cx).colors.divider)
}

/// How tall a fade's box is. The fade itself is `DEPTH` deep; the rest of the box is clear and is
/// there for the corners: GPUI holds a corner to half its box, so a box as shallow as the fade
/// turned a 4px corner inside the card's 10px one and painted past its curve.
fn band_height() -> gpui::Pixels {
    px(DEPTH).max(crate::metrics::island_radius() * 2.)
}

/// The fade's colours over a box `height` tall: solid at the edge, clear by `DEPTH` in.
pub(crate) fn fade_fill(angle: f32, plane: Hsla, height: gpui::Pixels) -> gpui::Background {
    let end = (px(DEPTH) / height.max(gpui::px(1.))).min(1.);
    linear_gradient(angle, linear_color_stop(plane, 0.), linear_color_stop(Hsla { a: 0., ..plane }, end))
}

/// Where the fades go for a painted area, and which way each one points: the box of what is on
/// screen, how far it has scrolled and how far it can. Empty while everything fits.
pub(crate) fn edge_bounds(
    viewport: gpui::Bounds<gpui::Pixels>,
    scrolled: gpui::Pixels,
    furthest: gpui::Pixels,
) -> Vec<(gpui::Bounds<gpui::Pixels>, f32)> {
    let depth = band_height().min(viewport.size.height);
    let mut edges = Vec::new();
    if scrolled > px(SLACK) {
        edges.push((gpui::Bounds::new(viewport.origin, gpui::size(viewport.size.width, depth)), 180.));
    }
    if scrolled < furthest - px(SLACK) {
        let origin = gpui::point(viewport.origin.x, viewport.origin.y + viewport.size.height - depth);
        edges.push((gpui::Bounds::new(origin, gpui::size(viewport.size.width, depth)), 0.));
    }
    edges
}

/// What a scrolling area fades into. Nearly always a [`crate::Plane`] -- the workbench's
/// surfaces are those three -- so a caller names its plane and the fade follows the theme; a box
/// with a fill of its own (a field) names the colour, and a surface a fade would spoil (a code
/// block, an image) says `None`. Both `Plane` and `Hsla` convert into it, so the usual call
/// reads `.scrollbar_on(Plane::Overlay, window, cx)`.
#[derive(Clone, Copy, Default, PartialEq)]
pub enum FadePlane {
    #[default]
    Content,
    Plane(crate::Plane),
    Color(Hsla),
    None,
}

impl From<crate::Plane> for FadePlane {
    fn from(plane: crate::Plane) -> Self {
        Self::Plane(plane)
    }
}

impl From<Hsla> for FadePlane {
    fn from(color: Hsla) -> Self {
        Self::Color(color)
    }
}

impl FadePlane {
    /// The colour to fade into, or nothing where the surface asked for no fade.
    pub fn color(self, cx: &gpui::App) -> Option<Hsla> {
        match self {
            Self::None => None,
            Self::Content => Some(plane_color(crate::Plane::Content, cx)),
            Self::Plane(plane) => Some(plane_color(plane, cx)),
            Self::Color(color) => Some(color),
        }
    }
}

/// The colour a scrolling area fades into, by the plane it sits on.
pub fn plane_color(plane: crate::Plane, cx: &gpui::App) -> Hsla {
    let colors = &theme::ActiveTheme::theme(cx).colors;
    match plane {
        crate::Plane::Content => colors.background,
        // The window plane: the same as the surface, or the glass tint of it with glass on.
        crate::Plane::Page => colors.window,
        crate::Plane::Overlay => colors.overlay,
    }
}

/// The same for an area that scrolls sideways, fading its left and right edges. A strip of tabs
/// is the thing that scrolls this way, and a tab is wider than a row is tall, so the fade here
/// reaches further in than the vertical one.
pub fn faded_scroll_x(content: impl IntoElement, handle: &ScrollHandle, plane: Hsla) -> Div {
    let scrolled = -handle.offset().x;
    let furthest = handle.max_offset().x;
    let before = scrolled > px(SLACK);
    let after = scrolled < furthest - px(SLACK);
    let clear = Hsla { a: 0., ..plane };
    // Over glass the strip fades its items instead: see `side_fade_opacity`.
    let painted = !see_through(plane);
    div()
        .relative()
        .flex()
        .min_h_0()
        .min_w_0()
        .overflow_hidden()
        .child(content)
        .when(painted && before, |this| this.child(side_fade(plane, clear, true)))
        .when(painted && after, |this| this.child(side_fade(plane, clear, false)))
}

/// Whether `plane` lets the desktop through (the chrome with glass on). A fade cannot be painted
/// over it: a band of the plane's tint laid on the same tint doubles it, a darker stripe that
/// stops in a hard edge where the band does.
pub fn see_through(plane: Hsla) -> bool {
    plane.a < 1.
}

/// How opaque the strip's item `index` is drawn over a see-through plane, where
/// [`faded_scroll_x`] paints no fade: the item cut off at a clipped edge goes faint, the further
/// past the edge the fainter, so the strip still says there is more. 1 for an item clear of both
/// edges, and for every item while everything fits. Read from the strip's last layout.
pub fn side_fade_opacity(handle: &ScrollHandle, index: usize) -> f32 {
    let Some(item) = handle.bounds_for_item(index) else { return 1. };
    let viewport = handle.bounds();
    let scrolled = -handle.offset().x;
    let furthest = handle.max_offset().x;
    // The item's place in the visible box: layout bounds do not carry the scroll offset.
    let left = item.left() - viewport.left() - scrolled;
    let right = left + item.size.width;
    let depth = px(SIDE_DEPTH);
    let mut past = gpui::Pixels::ZERO;
    if scrolled > px(SLACK) {
        past = past.max(depth - left);
    }
    if scrolled < furthest - px(SLACK) {
        past = past.max(right - (viewport.size.width - depth));
    }
    if past <= gpui::Pixels::ZERO {
        return 1.;
    }
    let share = (past / (item.size.width + depth)).clamp(0., 1.);
    1. - share * 0.8
}

/// Solid against the edge it sits on, clear by the time it is `DEPTH` in; over glass, the
/// hairline along the edge instead.
fn fade(plane: Hsla, line: Option<Hsla>, top: bool) -> Div {
    if let Some(line) = line {
        // Clear of a rounded card's corners, which the line would otherwise cut across.
        let inset = crate::metrics::island_radius();
        return div()
            .absolute()
            .left(inset)
            .right(inset)
            .h(gpui::px(1.))
            .map(|this| if top { this.top_0() } else { this.bottom_0() })
            .bg(line);
    }
    let angle = if top { 180. } else { 0. };
    div()
        .absolute()
        .left_0()
        .right_0()
        .h(band_height())
        .map(|this| if top { this.top_0() } else { this.bottom_0() })
        // Content masks are square: an unrounded fade paints past the arc of a card's corner.
        .map(|this| if top { this.rounded_t(crate::metrics::island_radius()) } else { this.rounded_b(crate::metrics::island_radius()) })
        .bg(fade_fill(angle, plane, band_height()))
}

fn side_fade(plane: Hsla, clear: Hsla, left: bool) -> Div {
    let angle = if left { 90. } else { 270. };
    div()
        .absolute()
        .top_0()
        .bottom_0()
        .w(px(SIDE_DEPTH))
        .map(|this| if left { this.left_0() } else { this.right_0() })
        .bg(linear_gradient(angle, linear_color_stop(plane, 0.), linear_color_stop(clear, 1.)))
}

/// The same for a `uniform_list`, which keeps its scroll state one layer in.
pub fn faded_uniform_scroll(content: impl IntoElement, handle: &gpui::UniformListScrollHandle, plane: Hsla, cx: &gpui::App) -> Div {
    let base = handle.0.borrow().base_handle.clone();
    faded_scroll(content, &base, plane, cx)
}
