//! The appearance picker at the top of Appearance > Theme, also the welcome's first step
//! (`appearance/appearance-choices.tsx`, `theme-previews.tsx`): the color scheme and, where the
//! platform has the material, the interface style as segmented controls, and the themes as a tight grid of swatches, each drawn in the
//! theme's own editor colors.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;

use ui::scale::px;
use gpui::{AnyElement, App, Hsla, ScrollHandle, SharedString, div, prelude::*};
use theme::{ActiveTheme, Theme};
use ui::{Icon, IconName, IconSize, Tabs, TabsTrigger, metrics, typography};

#[derive(Clone, Copy, PartialEq)]
enum Scheme {
    Auto,
    Light,
    Dark,
}

impl Scheme {
    fn value(self) -> &'static str {
        match self {
            Scheme::Auto => "auto",
            Scheme::Light => "light",
            Scheme::Dark => "dark",
        }
    }

    fn from_value(value: &str) -> Option<Self> {
        match value {
            "auto" => Some(Scheme::Auto),
            "light" => Some(Scheme::Light),
            "dark" => Some(Scheme::Dark),
            _ => None,
        }
    }
}

fn is_dark(id: &str, cx: &App) -> bool {
    theme::registry(cx).get(id).is_some_and(|theme| theme.appearance.is_dark())
}

fn current_scheme(cx: &App) -> Scheme {
    let settings = settings::saved(cx);
    if settings.sync_system_theme {
        Scheme::Auto
    } else if is_dark(&settings.theme, cx) {
        Scheme::Dark
    } else {
        Scheme::Light
    }
}

/// Picking light or dark stops following the system and keeps the theme when it already fits,
/// else takes the preferred theme of that appearance (`getColorSchemeUpdates`).
fn set_scheme(scheme: Scheme, cx: &mut App) {
    let current = settings::saved(cx).clone();
    let theme_dark = is_dark(&current.theme, cx);
    settings::update(cx, |settings| match scheme {
        Scheme::Auto => settings.sync_system_theme = true,
        Scheme::Light | Scheme::Dark => {
            let wants_dark = scheme == Scheme::Dark;
            settings.sync_system_theme = false;
            if theme_dark != wants_dark {
                settings.theme = if wants_dark { current.auto_theme_dark.clone() } else { current.auto_theme_light.clone() };
            }
        }
    });
}

const SWATCH_WIDTH: f32 = 148.;

fn editor_preview(theme: &Theme) -> gpui::Div {
    let colors = &theme.colors;
    let syntax = |key: &str| colors.syntax.get(key).copied().unwrap_or(colors.foreground);
    let line = |width, color| div().h(metrics::space_sm()).w(width).rounded_full().bg(color);
    let code = |indent, a, b| div().flex().gap(metrics::space_sm()).pl(indent).child(a).child(b);
    div()
        .flex().overflow_hidden().rounded(metrics::radius()).border_1().border_color(colors.divider)
        .child(div().flex().flex_col().bg(colors.surface).p(metrics::space()).gap(metrics::space_sm())
            .child(line(metrics::space_2xl(), colors.subtle_foreground))
            .child(line(metrics::space_xl(), colors.muted_foreground))
            .child(line(metrics::space::page(), colors.subtle_foreground)))
        .child(div().flex().flex_1().flex_col().bg(colors.background).p(metrics::space()).gap(metrics::space_sm())
            .child(code(px(0.), line(metrics::space_xl(), syntax("keyword")), line(metrics::space_2xl(), syntax("function"))))
            .child(code(metrics::space_md(), line(metrics::space_2xl(), syntax("variable")), line(metrics::space::broad(), syntax("string"))))
            .child(code(metrics::space_md(), line(metrics::space_xl(), syntax("keyword")), line(metrics::space::page(), syntax("variable")))))
}

/// One theme, drawn in its own colours. `install` is the extension to fetch first when the theme
/// is one the catalog offers but nothing has downloaded yet; picking it installs it and switches
/// to it in one go, so a theme is chosen the same way whether or not it is here already.
fn theme_swatch(theme: &Theme, key: &'static str, active: bool, install: Option<String>, cx: &App) -> AnyElement {
    let app = &cx.theme().colors;
    let colors = &theme.colors;
    let id = theme.id.clone();
    let pending = install.is_some();
    let hover_border = app.border_strong;
    div()
        .id(SharedString::from(format!("theme-swatch-{key}-{}", theme.id)))
        .role(gpui::Role::Button)
        .aria_label(theme.name.clone())
        .aria_selected(active)
        .flex_none()
        .w(px(SWATCH_WIDTH))
        .p(metrics::space_xs())
        .rounded(metrics::radius_lg() + px(2.))
        .border_1()
        .border_color(if active { app.primary } else { gpui::transparent_black() })
        .when(!active, |this| this.hover(move |style| style.border_color(hover_border)))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(metrics::space())
                .px(metrics::space())
                .py(metrics::space())
                .rounded(metrics::radius_lg())
                .overflow_hidden()
                .bg(colors.background)
                .border_1()
                .border_color(app.divider)
                .child(editor_preview(theme))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(metrics::space_sm())
                        .h(px(14.))
                        .text_size(typography::text_caption())
                        .text_color(colors.foreground)
                        .when(active, |this| this.font_weight(typography::MEDIUM))
                        .child(div().min_w_0().truncate().child(theme.name.clone()))
                        .when(active, |this| this.child(Icon::new(IconName::Check).size(IconSize::XSmall).color(theme.own_primary())))
                        // Not downloaded yet: the same glyph the catalog installs by.
                        .when(pending, |this| this.child(Icon::new(IconName::Download).size(IconSize::XSmall).color(colors.muted_foreground))),
                )
        )
        .on_click(move |_, _, cx| {
            let id = id.clone();
            let Some(extension) = install.clone() else {
                settings::update(cx, |settings| {
                    settings.set(key, id.into()).ok();
                });
                return;
            };
            // The theme only exists in the registry once its extension is in: ask for it after.
            let task = extensions::install(&extension, cx);
            cx.spawn(async move |cx| {
                if task.await.is_ok() {
                    cx.update(|cx| {
                        settings::update(cx, |settings| {
                            settings.set(key, id.into()).ok();
                        });
                    });
                }
            })
            .detach();
        })
        .into_any_element()
}

thread_local! {
    /// Where each strip is scrolled to, kept between frames and between openings of the page.
    /// `theme_choices` is a free function -- the welcome step reaches it through a global -- so
    /// there is no view to hang a handle on, and a strip that forgot its offset would jump back
    /// to its first theme on every redraw. The flag is whether the chosen theme has been
    /// scrolled into view yet, which only wants doing once.
    static STRIPS: RefCell<HashMap<&'static str, (ScrollHandle, bool)>> = RefCell::new(HashMap::new());
}

/// The swatches of one appearance, under a caption when both are shown.
///
/// One row, scrolled sideways: there are more themes than fit, and dumping them all as a grid
/// pushed everything else on the page off the screen.
fn theme_grid(caption: Option<(IconName, &'static str)>, key: &'static str, dark: bool, plane: Hsla, cx: &App) -> AnyElement {
    let value = settings::saved(cx).get(key).and_then(|value| value.as_str().map(str::to_string)).unwrap_or_default();
    let muted = cx.theme().colors.muted_foreground;
    let mut entries: Vec<(Arc<Theme>, Option<String>)> =
        theme::registry(cx).themes().iter().filter(|theme| theme.appearance.is_dark() == dark).map(|theme| (theme.clone(), None)).collect();
    // Then the ones the catalog offers. Colour themes are picked here and nowhere else now, so
    // the ones that are not installed have to be here to be found at all.
    entries.extend(
        extensions::get(cx)
            .catalog_themes(settings::get(cx), cx)
            .into_iter()
            .filter(|(_, theme)| theme.appearance.is_dark() == dark)
            .map(|(extension, theme)| (theme, Some(extension))),
    );
    let active = entries.iter().position(|(theme, _)| theme.id == value);
    let swatches: Vec<AnyElement> = entries.iter().map(|(theme, install)| theme_swatch(theme, key, theme.id == value, install.clone(), cx)).collect();

    let (scroll, reveal) = STRIPS.with(|strips| {
        let mut strips = strips.borrow_mut();
        let entry = strips.entry(key).or_insert_with(|| (ScrollHandle::new(), false));
        let reveal = !entry.1;
        entry.1 = true;
        (entry.0.clone(), reveal)
    });
    // The theme in use is the one you came to look at: bring it into view the first time, then
    // leave the strip wherever the user puts it.
    if reveal && let Some(index) = active {
        scroll.scroll_to_item(index);
    }

    let strip = div()
        .id(SharedString::from(format!("theme-strip-{key}")))
        .flex()
        .min_w_0()
        .w_full()
        .items_center()
        .gap(metrics::space_sm())
        .overflow_x_scroll()
        .restrict_scroll_to_axis()
        .track_scroll(&scroll)
        .children(swatches);
    div()
        .flex()
        .items_center()
        .gap(metrics::space_md())
        .min_w_0()
        .children(caption.map(|(icon, label)| {
            div()
                .flex()
                .items_center()
                .flex_none()
                .gap(metrics::space_sm())
                .px(metrics::space_xs())
                .text_size(typography::text_sm())
                .text_color(muted)
                .child(Icon::new(icon).size(IconSize::Custom(px(13.))).color(muted))
                .child(label)
        }))
        .child(ui::faded_scroll_x(strip, &scroll, plane).flex_1().min_w_0())
        .into_any_element()
}

/// The welcome's first step sits directly on the content plane.
pub fn theme_choices(cx: &App) -> AnyElement {
    theme_choices_on(cx.theme().colors.background, cx)
}

pub(super) fn theme_choices_on(plane: Hsla, cx: &App) -> AnyElement {
    let settings = settings::saved(cx).clone();
    let scheme = current_scheme(cx);

    let schemes = Tabs::new(
        "appearance-scheme",
        vec![
            TabsTrigger::new(Scheme::Auto.value(), "Auto").icon(IconName::Monitor),
            TabsTrigger::new(Scheme::Light.value(), "Light").icon(IconName::Sun),
            TabsTrigger::new(Scheme::Dark.value(), "Dark").icon(IconName::Moon),
        ],
        scheme.value(),
    )
    // A page's own navigation, so the taller rung: the rows under it are page rows, not chrome.
    .size(ui::TabsSize::Medium)
    // In the sidebar the three schemes are wider than the card: they run onto a second row
    // rather than past its edge.
    .wrap()
    .on_change(|value, _, cx| {
        if let Some(scheme) = Scheme::from_value(value) {
            set_scheme(scheme, cx);
        }
    });

    let mut top = div().flex().flex_wrap().items_center().justify_between().gap(metrics::space_sm()).child(schemes);
    // Glass needs the blurred window material, which only macOS draws reliably: Windows' acrylic
    // brought older integrated graphics down (#854).
    if cfg!(target_os = "macos") {
        let styles = Tabs::new(
            "appearance-style",
            vec![TabsTrigger::new("classic", "Classic"), TabsTrigger::new("glass", "Glass")],
            if settings.window_transparency { "glass" } else { "classic" },
        )
        .size(ui::TabsSize::Medium)
        .wrap()
        .on_change(|value, _, cx| {
            let glass = value.as_ref() == "glass";
            settings::update(cx, |settings| settings.window_transparency = glass);
        });
        top = top.child(styles);
    }
    let mut rows = vec![top.into_any_element()];
    if settings.sync_system_theme {
        rows.push(theme_grid(Some((IconName::Sun, "Light")), "autoThemeLight", false, plane, cx));
        rows.push(theme_grid(Some((IconName::Moon, "Dark")), "autoThemeDark", true, plane, cx));
    } else {
        rows.push(theme_grid(None, "theme", is_dark(&settings.theme, cx), plane, cx));
    }
    div().flex().flex_col().gap(metrics::space_md()).p(metrics::space_md()).children(rows).into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{ScrollDelta, ScrollEvent, ScrollSource, TouchPhase, point, size};

    #[gpui::test]
    fn theme_strip_and_page_scroll_independently(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            settings::init(cx, settings::Settings { sync_system_theme: true, ..Default::default() }, None);
            extensions::init_with(cx, None, None);
            theme::init(cx, None, theme::Appearance::Dark, false);
        });
        let (view, cx) = cx.add_window_view(|window, cx| crate::SettingsView::new(Some("appearance"), window, cx));
        cx.simulate_resize(size(px(900.), px(540.)));
        cx.run_until_parked();
        let page = view.read_with(cx, |view, _| view.scroll.clone());
        let strip = STRIPS.with(|strips| strips.borrow()["autoThemeDark"].0.clone());
        let position = strip.bounds().center();
        cx.simulate_mouse_move(position, None, Default::default());
        let scroll = |x, y| ScrollEvent {
            position,
            delta: ScrollDelta::Pixels(point(px(x), px(y))),
            modifiers: Default::default(),
            touch_phase: TouchPhase::Started,
            source: ScrollSource::Pointer,
        };

        let start = strip.offset().x;
        cx.simulate_event(scroll(-48., 0.));
        assert!(strip.offset().x < start);
        assert_eq!(page.offset().y, px(0.));
        cx.simulate_event(scroll(-24., -2.));
        assert_eq!(page.offset().y, px(0.));
        let horizontal = strip.offset().x;
        cx.simulate_event(scroll(0., -48.));
        assert!(page.offset().y < px(0.));
        assert_eq!(strip.offset().x, horizontal);
    }
}
