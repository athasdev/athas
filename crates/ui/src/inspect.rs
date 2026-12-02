//! Controls by name, and where each was painted this frame: what the dev bridge lists
//! (`athas-cli dev describe`) and what it clicks when asked for a control by its name.
//!
//! Off until [`enable`] is called, which only a development build with the dev bridge does. A
//! component then adds one invisible child that records its box, as an occluder does.

use std::{
    collections::HashMap,
    sync::atomic::{AtomicBool, Ordering},
};

use gpui::{AnyElement, App, Bounds, Global, Hitbox, HitboxBehavior, IntoElement, Pixels, SharedString, Styled, Window, WindowId, canvas};

static ENABLED: AtomicBool = AtomicBool::new(false);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Button,
    MenuItem,
    Tab,
    Row,
    Input,
    Checkbox,
    Switch,
}

impl Role {
    pub fn as_str(self) -> &'static str {
        match self {
            Role::Button => "button",
            Role::MenuItem => "menu_item",
            Role::Tab => "tab",
            Role::Row => "row",
            Role::Input => "input",
            Role::Checkbox => "checkbox",
            Role::Switch => "switch",
        }
    }
}

#[derive(Clone)]
pub struct Mark {
    pub role: Role,
    pub name: SharedString,
    /// The part of the control inside what clips it: a row scrolled half out of its list reports
    /// the half that shows.
    pub bounds: Bounds<Pixels>,
    hitbox: Hitbox,
}

impl Mark {
    /// Whether a press at the middle of the control would reach it: nothing floating over it,
    /// no dialog in front. True only for the frame the mark was recorded in.
    pub fn is_reachable(&self, window: &Window) -> bool {
        self.hitbox.is_hovered_at(self.bounds.center(), window)
    }
}

#[derive(Default)]
struct Marks(HashMap<WindowId, Vec<Mark>>);

impl Global for Marks {}

pub fn enable() {
    ENABLED.store(true, Ordering::Relaxed);
}

pub fn is_enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

/// Forgets the last frame's marks of `window`. Called with [`crate::occlusion::begin_frame`], so
/// only windows that start frames keep marks.
pub(crate) fn begin_frame(window: &Window, cx: &mut App) {
    if is_enabled() {
        cx.default_global::<Marks>().0.insert(window.window_handle().window_id(), Vec::new());
    }
}

/// A child that records its parent's box under `name`, or nothing while inspection is off. The
/// name is asked for only when it is on.
pub fn mark(role: Role, name: impl FnOnce() -> SharedString) -> Option<AnyElement> {
    if !is_enabled() {
        return None;
    }
    let name = name();
    if name.trim().is_empty() {
        return None;
    }
    Some(canvas(move |bounds, window, cx| record(role, name, bounds, window, cx), |_, _, _, _| {}).absolute().inset_0().into_any_element())
}

fn record(role: Role, name: SharedString, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
    let visible = bounds.intersect(&window.content_mask().bounds);
    if visible.size.width <= Pixels::ZERO || visible.size.height <= Pixels::ZERO {
        return;
    }
    let id = window.window_handle().window_id();
    if !cx.try_global::<Marks>().is_some_and(|marks| marks.0.contains_key(&id)) {
        return;
    }
    // Its own hitbox, above the control's: asking whether it is hit at a point is how GPUI
    // itself decides what is under the pointer, overlays and all. It listens to nothing.
    let hitbox = window.insert_hitbox(bounds, HitboxBehavior::Normal);
    if let Some(marks) = cx.global_mut::<Marks>().0.get_mut(&id) {
        marks.push(Mark { role, name, bounds: visible, hitbox });
    }
}

/// The controls painted in `window`'s last frame, in paint order: what floats comes last.
pub fn marks(window: &Window, cx: &App) -> Vec<Mark> {
    cx.try_global::<Marks>().and_then(|marks| marks.0.get(&window.window_handle().window_id()).cloned()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    //! One test: the switch is process-wide, and a second test running beside this one would
    //! see marks appear and disappear under it.

    use gpui::{Render, canvas, deferred, div, prelude::*};

    use super::*;
    use crate::scale::px;

    struct Root;

    impl Render for Root {
        fn render(&mut self, _: &mut gpui::Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
            div()
                .size_full()
                .child(canvas(|_, window, cx| crate::occlusion::begin_frame(window, cx), |_, _, _, _| {}).absolute().size_0())
                .child(div().absolute().left(px(20.)).top(px(20.)).child(crate::Button::new("save", "Save")))
                .child(div().absolute().left(px(20.)).top(px(120.)).child(crate::Button::icon("more", crate::IconName::X).tooltip("More actions")))
                .child(div().absolute().left(px(220.)).top(px(20.)).child(crate::Button::new("covered", "Covered")))
                // A row scrolled half out of the box that clips it.
                .child(div().absolute().left(px(20.)).top(px(200.)).w(px(100.)).h(px(10.)).overflow_hidden().child(div().h(px(20.)).w_full().child(crate::Button::new("clipped", "Clipped"))))
                .child(deferred(div().absolute().left(px(200.)).top(px(0.)).w(px(200.)).h(px(100.)).occlude().child(crate::Button::new("on-top", "On top"))))
        }
    }

    #[gpui::test]
    fn controls_are_listed_by_name_with_what_covers_them(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| theme::init(cx, None, theme::Appearance::Dark, false));
        let (_root, cx) = cx.add_window_view(|_, _| Root);
        cx.run_until_parked();
        assert!(cx.update(|window, cx| marks(window, cx)).is_empty(), "nothing is recorded until inspection is on");
        assert!(mark(Role::Button, || "Save".into()).is_none());

        enable();
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        let found: Vec<(String, &str, bool, Bounds<Pixels>)> = cx.update(|window, cx| {
            marks(window, cx).iter().map(|mark| (mark.name.to_string(), mark.role.as_str(), mark.is_reachable(window), mark.bounds)).collect()
        });
        let named = |name: &str| found.iter().find(|(found, ..)| found == name).unwrap_or_else(|| panic!("{name} is not listed in {found:?}"));

        assert_eq!(found.iter().map(|(name, ..)| name.as_str()).collect::<Vec<_>>(), ["Save", "More actions", "Covered", "Clipped", "On top"], "paint order, floating UI last");
        assert!(found.iter().all(|(_, role, ..)| *role == "button"));
        assert!(named("Save").2 && named("More actions").2 && named("On top").2);
        assert!(!named("Covered").2, "a control under floating UI is listed, and not reachable");
        assert_eq!(named("Save").3.origin, gpui::point(px(20.), px(20.)));
        assert_eq!(named("Clipped").3.size.height, px(10.), "only the part that shows");
        assert!(mark(Role::Button, || "  ".into()).is_none(), "a control without a name is not listed");
    }
}
