//! What shows while something loads: `ui/spinner.tsx`, `ui/skeleton.tsx`, `ui/shimmer.tsx` and
//! `ui/thinking-orb.tsx`.

use std::time::Duration;

use crate::scale::px;
use gpui::{
    Animation, AnimationExt as _, App, ElementId, Hsla, IntoElement, Pixels, RenderOnce, SharedString, StyleRefinement,
    TimedTransformation, Transformation, Window, canvas, div, prelude::*, svg,
};
use theme::ActiveTheme;
use unicode_segmentation::UnicodeSegmentation;

use crate::typography;

/// The ring, three quarters of it from the top round clockwise, with a 2px stroke at each size.
const RING: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16"><path d="M8 1A7 7 0 1 1 1 8" fill="none" stroke="black" stroke-width="2"/></svg>"#;
const RING_COMPACT: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="12" height="12" viewBox="0 0 12 12"><path d="M6 1A5 5 0 1 1 1 6" fill="none" stroke="black" stroke-width="2"/></svg>"#;

/// A ring with one quarter open, turning once a second (`Spinner`); with `show_label` the label
/// follows it.
#[derive(IntoElement)]
pub struct Spinner {
    id: ElementId,
    label: SharedString,
    show_label: bool,
    compact: bool,
    color: Option<Hsla>,
}

impl Spinner {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self { id: id.into(), label: "Loading".into(), show_label: false, compact: false, color: None }
    }

    pub fn label(mut self, label: impl Into<SharedString>) -> Self {
        self.label = label.into();
        self
    }

    pub fn show_label(mut self) -> Self {
        self.show_label = true;
        self
    }

    /// 12px instead of 16px.
    pub fn compact(mut self) -> Self {
        self.compact = true;
        self
    }

    pub fn color(mut self, color: Hsla) -> Self {
        self.color = Some(color);
        self
    }
}

impl RenderOnce for Spinner {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let colors = &cx.theme().colors;
        let color = self.color.unwrap_or(if self.show_label { colors.muted_foreground } else { colors.foreground });
        let size = if self.compact { px(12.) } else { px(16.) };
        // The scene turns the ring as it presents, so a spinner never re-renders the view it is in.
        let ring = svg()
            .flex_none()
            .size(size)
            .data(if self.compact { RING_COMPACT } else { RING })
            .text_color(color)
            .with_timed_transformation(TimedTransformation::rotation(Duration::from_secs(1), Transformation::default()))
            .id(self.id);
        if !self.show_label {
            return ring.into_any_element();
        }
        div()
            .flex()
            .items_center()
            .gap(px(8.))
            .font_family(typography::ui_font())
            .text_size(typography::text_sm())
            .text_color(colors.muted_foreground)
            .child(ring)
            .child(self.label)
            .into_any_element()
    }
}

/// A placeholder block for content still loading, pulsing; size it with the `Styled` methods.
#[derive(IntoElement)]
pub struct Skeleton {
    id: ElementId,
    style: StyleRefinement,
}

impl Skeleton {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self { id: id.into(), style: StyleRefinement::default() }
    }
}

impl Styled for Skeleton {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

impl RenderOnce for Skeleton {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let mut block = div().rounded(crate::metrics::radius_md()).bg(cx.theme().colors.accent);
        *block.style() = block.style().clone().refined(self.style);
        if theme::accessibility(cx).reduce_motion {
            return block.into_any_element();
        }
        block.with_animation(
            self.id,
            Animation::new(Duration::from_secs(2)).repeat().with_easing(gpui::pulsating_between(0.5, 1.)),
            |this, delta| this.opacity(delta),
        )
        .into_any_element()
    }
}

/// Text with a bright band sweeping across it (`Shimmer`), for "Thinking…" or a running tool's
/// label. Inactive, it is plain text.
#[derive(IntoElement)]
pub struct Shimmer {
    id: ElementId,
    text: SharedString,
    active: bool,
    duration: Duration,
    plane: crate::Plane,
}

impl Shimmer {
    pub fn new(id: impl Into<ElementId>, text: impl Into<SharedString>) -> Self {
        Self { id: id.into(), text: text.into(), active: true, duration: Duration::from_secs(2), plane: crate::Plane::Content }
    }

    /// The plane the text sits on: the sweep dims the text with its colour.
    pub fn plane(mut self, plane: crate::Plane) -> Self {
        self.plane = plane;
        self
    }

    pub fn active(mut self, active: bool) -> Self {
        self.active = active;
        self
    }

    /// How long one sweep takes.
    pub fn duration(mut self, duration: Duration) -> Self {
        self.duration = duration;
        self
    }
}

fn shimmer_weights(text: &str, delta: f32) -> impl Iterator<Item = (std::ops::Range<usize>, f32)> + '_ {
    let count = text.graphemes(true).count() as f32;
    let radius = (count * 0.3).max(3.);
    let center = -radius + delta * (count + 2. * radius);
    text.grapheme_indices(true).enumerate().filter_map(move |(i, (start, grapheme))| {
        let distance = (i as f32 + 0.5 - center).abs() / radius;
        if distance >= 1. {
            return None;
        }
        let t = 1. - distance;
        Some((start..start + grapheme.len(), t * t * (3. - 2. * t)))
    })
}

/// The bytes the sweep brightens when it is `delta` of the way across `text`.
pub fn shimmer_band(text: &str, delta: f32) -> Option<std::ops::Range<usize>> {
    shimmer_weights(text, delta).map(|(range, _)| range).reduce(|first, last| first.start..last.end)
}

/// The veil the sweep slides over the text: opaque but for a soft gap, which passes over the text
/// as the veil moves. It is `VEIL_SPAN` text widths wide with the gap's middle at its middle, so it
/// covers the text wherever the gap is, from just before the text to just past it.
const VEIL: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="260" height="10" viewBox="0 0 260 10" preserveAspectRatio="none"><defs><linearGradient id="g" x1="0" x2="260" gradientUnits="userSpaceOnUse"><stop offset="0.385" stop-color="black"/><stop offset="0.442" stop-color="black" stop-opacity="0.55"/><stop offset="0.5" stop-color="black" stop-opacity="0"/><stop offset="0.558" stop-color="black" stop-opacity="0.55"/><stop offset="0.615" stop-color="black"/></linearGradient></defs><rect width="260" height="10" fill="url(#g)"/></svg>"#;
/// The veil's width, in widths of the text.
const VEIL_SPAN: f32 = 2.6;
/// The gap's width, in widths of the text (the stops at 0.385 and 0.615 of the veil).
const VEIL_GAP: f32 = 0.6;
/// How far the veil travels in one sweep, in widths of the text: the gap starts just before the
/// text and ends just past it.
const VEIL_TRAVEL: f32 = 1. + VEIL_GAP;

/// How strongly the veil, in the plane's colour, covers the bright text so that it reads as the
/// dim text colour.
fn veil_alpha(bright: Hsla, dim: Hsla, plane: Hsla) -> f32 {
    let span = bright.l - plane.l;
    if span.abs() < 0.01 {
        return 0.5;
    }
    ((bright.l - dim.l) / span).clamp(0.2, 0.9)
}

impl RenderOnce for Shimmer {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let colors = &cx.theme().colors;
        if !self.active {
            return div().child(self.text).into_any_element();
        }
        let base = colors.subtle_foreground;
        if theme::accessibility(cx).reduce_motion {
            return div().text_color(base).child(self.text).into_any_element();
        }
        let bright = colors.foreground;
        let plane = crate::scroll_fade::plane_color(self.plane, cx);
        // The text's width, measured as it paints: the veil moves in pixels. A width that changes
        // refreshes the window once; the sweep itself never re-renders the view.
        let measured = window.use_keyed_state(self.id.clone(), cx, |_, _| Pixels::ZERO);
        let width = *measured.read(cx);
        let measure = canvas(
            move |bounds, window, cx| {
                if measured.read(cx).ne(&bounds.size.width) {
                    measured.update(cx, |width, _| *width = bounds.size.width);
                    window.refresh();
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0();
        // A row of one, so the text's box is as wide as the text rather than the line it is on;
        // it still shrinks, and truncates, inside a narrower line.
        let fit = |text: gpui::Div| div().flex().min_w_0().child(text.relative().min_w_0().overflow_hidden());
        if width <= Pixels::ZERO {
            return fit(div().text_color(base).child(self.text).child(measure)).into_any_element();
        }
        let veil = svg()
            .absolute()
            .top_0()
            .bottom_0()
            // The gap's middle starts half a gap before the text.
            .left(-width * (VEIL_SPAN / 2. + VEIL_GAP / 2.))
            .w(width * VEIL_SPAN)
            .data(VEIL)
            .text_color(plane.opacity(veil_alpha(bright, base, plane)))
            .with_timed_transformation(
                TimedTransformation::new(self.duration).to(Transformation::translate(gpui::point(width * VEIL_TRAVEL, Pixels::ZERO))),
            );
        fit(div().text_color(bright).child(self.text).child(veil).child(measure)).into_any_element()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ThinkingOrbState {
    #[default]
    Idle,
    Working,
}

/// The agent's orb (`ThinkingOrb`): the `thinking-orbs` dotted artwork in the primary colour, a
/// morphing ring while idle and particles on tilted orbits while it works.
#[derive(IntoElement)]
pub struct ThinkingOrb {
    id: ElementId,
    state: ThinkingOrbState,
    size: Pixels,
    color: Option<Hsla>,
}

impl ThinkingOrb {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self { id: id.into(), state: ThinkingOrbState::Idle, size: px(20.), color: None }
    }

    pub fn state(mut self, state: ThinkingOrbState) -> Self {
        self.state = state;
        self
    }

    pub fn size(mut self, size: Pixels) -> Self {
        self.size = size;
        self
    }

    pub fn color(mut self, color: Hsla) -> Self {
        self.color = Some(color);
        self
    }
}

impl RenderOnce for ThinkingOrb {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let color = self.color.unwrap_or(cx.theme().colors.primary);
        let mode = if self.state == ThinkingOrbState::Working { crate::orb::OrbMode::Orbits } else { crate::orb::OrbMode::Ring };
        let preset = crate::orb::preset(mode, f32::from(self.size));
        let still = theme::accessibility(cx).reduce_motion;
        // A long period keeps the time continuous; reduced motion holds the library's still frame.
        const PERIOD: f32 = 3600.;
        div().flex_none().size(self.size).with_animation(self.id, Animation::new(Duration::from_secs_f32(PERIOD)).repeat(), move |this, delta| {
            let t = if still { 0.6 } else { delta * PERIOD } * preset.speed;
            this.child(
                canvas(
                    |_, _, _| {},
                    move |bounds, _, window, _| {
                        let scale = bounds.size.width / px(preset.size);
                        for dot in crate::orb::dots(&preset, t) {
                            let alpha = crate::orb::coverage(&dot);
                            if alpha < 0.02 {
                                continue;
                            }
                            let radius = px(dot.radius.max(0.3)) * scale;
                            let center = bounds.origin + gpui::point(px(dot.x) * scale, px(dot.y) * scale);
                            window.paint_quad(gpui::fill(gpui::Bounds::centered_at(center, gpui::size(radius * 2., radius * 2.)), color.opacity(alpha)).corner_radii(radius));
                        }
                    },
                )
                .size_full(),
            )
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{shimmer_band, shimmer_weights};

    #[test]
    fn shimmer_fades_smoothly_on_both_sides() {
        let weights: Vec<_> = shimmer_weights("abcde", 0.5).map(|(_, weight)| weight).collect();
        assert!(0. < weights[0] && weights[0] < weights[1] && weights[1] < weights[2]);
        assert_eq!(weights[2], 1.);
        assert_eq!(weights[0], weights[4]);
        assert_eq!(weights[1], weights[3]);
    }

    #[test]
    fn shimmer_keeps_combining_marks_and_emoji_together() {
        let text = "I\u{307}👩‍💻";
        let parts: Vec<_> = shimmer_weights(text, 0.5).map(|(range, _)| &text[range]).collect();
        assert_eq!(parts, ["I\u{307}", "👩‍💻"]);
    }

    #[test]
    fn the_band_sweeps_from_before_the_start_to_past_the_end() {
        let text = "Thinking about it";
        assert_eq!(shimmer_band(text, 0.), None);
        let middle = shimmer_band(text, 0.5).unwrap();
        assert!(middle.start > 0 && middle.end < text.len());
        assert_eq!(shimmer_band(text, 1.), None);
        assert_eq!(shimmer_band("", 0.5), None);
        assert!(shimmer_band("é😀abc", 0.5).is_some_and(|band| "é😀abc".get(band).is_some()));
    }
}
