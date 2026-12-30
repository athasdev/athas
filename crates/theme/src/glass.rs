//! Glass: the window's chrome (the title strip, the rail, the sidebar) is a tinted pane over the
//! desktop blurred behind it, while the content islands keep the theme's opaque background.
//!
//! How much of the desktop comes through is not one number for every theme. Each theme's tint
//! is solved from its own contrast: the pane is made just opaque enough that its text keeps most
//! of the contrast it has on the theme's own surface over a wallpaper that works against it
//! (a bright one behind a dark theme, a dark one behind a light theme). A crisp, high-contrast
//! theme can afford a clear pane; a soft, low-contrast one (Solarized, the pastel themes) gets a
//! denser one so its muted text still reads. Increase contrast asks for more of it again.
//!
//! The interaction tokens become tints of the foreground, so a hover, a selected row and a
//! hairline read the same over any wallpaper instead of laying the theme's opaque greys on it.

use std::sync::Arc;

use gpui::{App, Global, Hsla, Rgba};

use crate::{
    GlobalTheme, Theme,
    color::{TRANSPARENT, contrast, mix},
};

#[derive(Default)]
struct WindowGlass(bool);

impl Global for WindowGlass {}

/// Whether the windows are see-through: the setting is on, the system does not ask to reduce
/// transparency, and the platform has the material.
pub fn glass(cx: &App) -> bool {
    cx.try_global::<WindowGlass>().is_some_and(|glass| glass.0)
}

/// Sets whether the windows are see-through; true when it changed.
pub fn set_glass(cx: &mut App, on: bool) -> bool {
    let changed = glass(cx) != on;
    cx.set_global(WindowGlass(on));
    changed
}

/// Makes `theme` the one the workbench draws with, with the glass tokens when glass is on.
pub fn activate(theme: Arc<Theme>, cx: &mut App) {
    let increase_contrast = crate::accessibility(cx).increase_contrast;
    let theme = if glass(cx) { Arc::new(theme.glassed(increase_contrast)) } else { theme };
    cx.set_global(GlobalTheme(theme));
}

/// The wallpaper each appearance is tested against: a bright, blurred one behind a dark theme,
/// a dark one behind a light theme. Not pure white or black -- the blur averages a wallpaper
/// out, and a pane solved for paper-white would leave nothing to see through.
fn adverse_backdrop(dark: bool) -> Rgba {
    let v = if dark { 0.72 } else { 0.22 };
    Rgba { r: v, g: v, b: v, a: 1. }
}

/// The share of the theme's own text contrast the pane keeps over the adverse wallpaper.
const KEEP: f32 = 0.62;
const KEEP_INCREASED: f32 = 0.85;
/// The clearest and the densest the pane is allowed to be, per appearance. Light vibrancy lets
/// the wallpaper through more strongly, so light panes start denser.
const DARK_RANGE: (f32, f32) = (0.5, 0.9);
const LIGHT_RANGE: (f32, f32) = (0.55, 0.92);

/// The contrast the chrome's text keeps over the adverse wallpaper whatever the theme, unless
/// the theme's own surface gives it less: a share alone let a soft theme's labels sink to 2.5:1.
/// The body text reads at 4.5:1; the muted ink, which the title bar's tabs and buttons are
/// drawn in, at 4:1.
pub(crate) const FOREGROUND_FLOOR: f32 = 4.5;
pub(crate) const MUTED_FLOOR: f32 = 4.;

/// The least opaque tint of `surface` over which every text colour keeps its share of the
/// contrast it has on `surface` itself, and its floor, over the adverse wallpaper.
pub(crate) fn solve_tint(surface: Rgba, text: &[(Rgba, f32)], dark: bool, increase_contrast: bool) -> f32 {
    let surface = Rgba { a: 1., ..surface };
    let backdrop = adverse_backdrop(dark);
    let keep = if increase_contrast { KEEP_INCREASED } else { KEEP };
    let (low, high) = if dark { DARK_RANGE } else { LIGHT_RANGE };
    let low = if increase_contrast { (low + 0.15).min(high) } else { low };
    let reads = |alpha: f32| {
        let pane = mix(surface, alpha, backdrop);
        text.iter().all(|&(ink, floor)| {
            let own = contrast(ink, surface);
            contrast(ink, pane) >= (keep * own).max(own.min(floor))
        })
    };
    let mut alpha = low;
    while alpha < high && !reads(alpha) {
        alpha += 0.01;
    }
    alpha.min(high)
}

fn tint(color: Hsla, amount: f32) -> Hsla {
    mix(Rgba::from(color), amount, TRANSPARENT).into()
}

/// The light along the glass: a sheen down from the top edge and a hairline rim, as a pane of
/// glass catches the light at its edge. Stronger on light glass, where a faint one disappears.
#[derive(Clone, Copy, Debug)]
pub struct GlassLight {
    /// The sheen at the top edge; it falls off to nothing down the window.
    pub sheen: Hsla,
    /// The rim just inside the window's edge.
    pub rim: Hsla,
}

impl Theme {
    /// The theme with the glass tokens.
    pub fn glassed(&self, increase_contrast: bool) -> Theme {
        let dark = self.appearance.is_dark();
        let base = &self.colors;
        let surface = Rgba::from(base.surface);
        let alpha = solve_tint(surface, &[(base.foreground.into(), FOREGROUND_FLOOR), (base.muted_foreground.into(), MUTED_FLOOR)], dark, increase_contrast);
        let (border, border_strong, hover, active) = if dark { (0.12, 0.28, 0.08, 0.14) } else { (0.12, 0.28, 0.06, 0.11) };
        let (border, border_strong) = if increase_contrast { (0.3, 0.5) } else { (border, border_strong) };

        let mut theme = self.clone();
        let colors = &mut theme.colors;
        let pane = tint(Rgba { a: 1., ..surface }.into(), alpha);
        colors.window = pane;
        // A fill of the surface on the chrome (a panel, a tool's body) is the same pane, so it
        // does not sit on the glass as an opaque box.
        colors.surface = pane;
        colors.accent = tint(base.foreground, hover);
        colors.selected = tint(base.foreground, active);
        colors.selected_emphasized = tint(base.primary, if dark { 0.24 } else { 0.18 });
        colors.border = tint(base.foreground, border);
        colors.divider = tint(colors.border, 0.72);
        colors.border_strong = tint(base.foreground, border_strong);
        theme
    }

    /// The light along the glass, for the window's chrome when glass is on.
    pub fn glass_light(&self) -> GlassLight {
        let white = |a: f32| Hsla::from(Rgba { r: 1., g: 1., b: 1., a });
        if self.appearance.is_dark() {
            GlassLight { sheen: white(0.05), rim: white(0.09) }
        } else {
            GlassLight { sheen: white(0.4), rim: white(0.55) }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ThemeOptions, ThemeRegistry};

    #[test]
    fn glass_tints_the_chrome_and_keeps_the_islands() {
        let registry = ThemeRegistry::builtin(ThemeOptions::default());
        for id in ["athas-dark", "athas-light"] {
            let theme = registry.get(id).unwrap();
            assert_eq!(theme.colors.window, theme.colors.surface, "{id}: opaque without glass");
            let glass = theme.glassed(false);
            assert_eq!(glass.colors.background, theme.colors.background, "{id}: the content stays opaque");
            assert!(glass.colors.window.a < 1., "{id}");
            assert!(glass.colors.accent.a < 0.2, "{id}");
            assert!(glass.colors.border.a < 0.2, "{id}");
        }
    }

    /// The pane is solved per theme: every built-in theme keeps its text readable over the
    /// wallpaper that works against it, and the themes do not all land on one alpha.
    #[test]
    fn every_theme_keeps_its_text_over_an_adverse_wallpaper() {
        let registry = ThemeRegistry::builtin(ThemeOptions::default());
        let mut alphas = Vec::new();
        for theme in registry.themes() {
            let dark = theme.appearance.is_dark();
            let glass = theme.glassed(false);
            let alpha = glass.colors.window.a;
            let (low, high) = if dark { DARK_RANGE } else { LIGHT_RANGE };
            assert!((low - 0.001..=high + 0.001).contains(&alpha), "{}: {alpha}", theme.id);
            let pane = mix(Rgba { a: 1., ..Rgba::from(glass.colors.window) }, alpha, adverse_backdrop(dark));
            let surface = Rgba { a: 1., ..Rgba::from(theme.colors.surface) };
            let own = contrast(theme.colors.foreground.into(), surface);
            let ratio = contrast(theme.colors.foreground.into(), pane);
            if alpha < high {
                assert!(ratio >= KEEP * own - 0.01, "{}: {ratio:.2} of {own:.2}", theme.id);
            }
            alphas.push((alpha * 100.).round() as i32);
        }
        alphas.sort_unstable();
        alphas.dedup();
        assert!(alphas.len() > 3, "the tint follows each theme's contrast: {alphas:?}");
    }

    /// The muted ink, which the title bar's tabs and buttons are drawn in, reads at its floor
    /// over the adverse wallpaper on every theme whose own surface gives it that much.
    #[test]
    fn the_chrome_ink_keeps_its_floor() {
        let registry = ThemeRegistry::builtin(ThemeOptions::default());
        for theme in registry.themes() {
            let dark = theme.appearance.is_dark();
            let glass = theme.glassed(false);
            let alpha = glass.colors.window.a;
            let (_, high) = if dark { DARK_RANGE } else { LIGHT_RANGE };
            if alpha >= high - 0.001 {
                continue;
            }
            let surface = Rgba { a: 1., ..Rgba::from(theme.colors.surface) };
            let pane = mix(surface, alpha, adverse_backdrop(dark));
            for (ink, floor) in [(theme.colors.foreground, FOREGROUND_FLOOR), (theme.colors.muted_foreground, MUTED_FLOOR)] {
                let own = contrast(ink.into(), surface);
                let ratio = contrast(ink.into(), pane);
                assert!(ratio >= own.min(floor) - 0.01, "{}: {ratio:.2} under {floor}", theme.id);
            }
        }
    }

    #[test]
    fn increase_contrast_makes_the_pane_denser() {
        let registry = ThemeRegistry::builtin(ThemeOptions::default());
        for theme in registry.themes() {
            let normal = theme.glassed(false).colors.window.a;
            let increased = theme.glassed(true).colors.window.a;
            assert!(increased >= normal, "{}: {increased} < {normal}", theme.id);
        }
    }
}
