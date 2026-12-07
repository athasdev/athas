use std::time::Duration;

use gpui::Window;
use web_time::Instant;

/// How long a pane takes to open or close. Short enough that the keystroke still feels direct,
/// long enough to read as movement rather than a redraw.
pub const PANE_MOTION: Duration = Duration::from_millis(180);

/// A 0-to-1 value that eases toward a target across frames: a pane's openness, for a sidebar or
/// a bottom pane that slides instead of appearing.
///
/// `gpui`'s `with_animation` plays once when an element is first drawn, which suits a toast
/// arriving but not a pane that opens and closes over and over. This keeps the value in the view
/// instead and asks for the next frame while it is still moving, so a toggle mid-flight turns
/// around from where it is rather than snapping to the end first.
pub struct Transition {
    value: f32,
    target: f32,
    /// Where this run started from, and when.
    from: f32,
    started: Option<Instant>,
    duration: Duration,
}

impl Transition {
    /// A transition resting at its end: `open` is where it already is, not somewhere to move to.
    pub fn new(open: bool) -> Self {
        let value = if open { 1. } else { 0. };
        Self { value, target: value, from: value, started: None, duration: PANE_MOTION }
    }

    pub fn duration(mut self, duration: Duration) -> Self {
        self.duration = duration;
        self
    }

    /// This frame's value, after easing it toward `open`. While it is still moving it asks the
    /// window for another frame, so a view only has to call this where it lays the pane out.
    pub fn frame(&mut self, open: bool, window: &mut Window) -> f32 {
        let target = if open { 1. } else { 0. };
        if target != self.target {
            self.target = target;
            self.from = self.value;
            self.started = Some(Instant::now());
        }
        let Some(started) = self.started else {
            return self.value;
        };
        let elapsed = started.elapsed().as_secs_f32();
        // A turn mid-flight has less ground to cover, so it takes proportionally less time: the
        // pane keeps one speed whichever way it is going.
        let span = self.duration.as_secs_f32() * (self.target - self.from).abs();
        let delta = if span <= f32::EPSILON { 1. } else { (elapsed / span).clamp(0., 1.) };
        if delta >= 1. {
            self.value = self.target;
            self.started = None;
        } else {
            self.value = self.from + (self.target - self.from) * ease_out(delta);
            window.request_animation_frame();
        }
        self.value
    }

    /// The value as it stands, without advancing it: for a second place in the same frame that
    /// needs the number `frame` already worked out.
    pub fn value(&self) -> f32 {
        self.value
    }

    /// Whether the pane is drawn at all: open, or still on its way out.
    pub fn visible(&self) -> bool {
        self.value > 0.001
    }
}

/// `ease_out_quint`, as the toasts use: fast away from the keystroke, settling into place.
fn ease_out(delta: f32) -> f32 {
    1. - (1. - delta).powi(5)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn eases_out_from_both_ends() {
        assert_eq!(ease_out(0.), 0.);
        assert_eq!(ease_out(1.), 1.);
        // Most of the distance is covered in the first half: that is what makes it read as fast.
        assert!(ease_out(0.5) > 0.9);
    }

    #[test]
    fn starts_at_rest() {
        let open = Transition::new(true);
        assert_eq!(open.value(), 1.);
        assert!(open.visible());
        let shut = Transition::new(false);
        assert_eq!(shut.value(), 0.);
        assert!(!shut.visible());
    }
}
