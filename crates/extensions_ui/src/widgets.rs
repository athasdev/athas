//! Small pieces the catalog and the detail page share: extension icons, badges, progress.

use extensions::{CatalogEntry, ExtensionKind, ExtensionStatus, Operation};
use ui::scale::px;
use gpui::{AnyElement, IntoElement, Pixels, div, prelude::*, relative};
use theme::ThemeColors;
use ui::{Icon, IconName, IconSize, metrics};

pub(crate) fn kind_icon(kind: ExtensionKind) -> IconName {
    match kind {
        ExtensionKind::Language => IconName::Code,
        ExtensionKind::Theme => IconName::Palette,
        ExtensionKind::IconTheme => IconName::Files,
        ExtensionKind::Integration => IconName::PuzzlePiece,
        ExtensionKind::Mcp => IconName::PlugsConnected,
        ExtensionKind::Skill => IconName::Lightbulb,
        ExtensionKind::Agent => IconName::TerminalWindow,
        ExtensionKind::Sandbox => IconName::Cube,
    }
}

/// The extension's icon on a raised tile; its kind's icon when it has none.
pub(crate) fn extension_icon(entry: &CatalogEntry, size: Pixels, colors: &ThemeColors) -> AnyElement {
    let glyph = size * 0.6;
    let inner: AnyElement = match &entry.icon {
        Some(icon) => icon.render(glyph, colors.foreground),
        None => Icon::new(kind_icon(entry.kind)).size(IconSize::Custom(glyph)).color(colors.muted_foreground).into_any_element(),
    };
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(size)
        .rounded(if size > px(40.) { metrics::radius_lg() + px(2.) } else { metrics::radius_lg() })
        .bg(colors.raised)
        // The tile is what the mark stands on, and on a page with no card under it that is all
        // that holds the mark together: `divider` is too faint to be the only line on the page.
        .border_1()
        .border_color(colors.border)
        .child(inner)
        .into_any_element()
}

#[derive(Clone, Copy)]
pub(crate) enum Tone {
    Neutral,
    Success,
    Accent,
    Warning,
    Danger,
}

pub(crate) fn badge(label: &'static str, tone: Tone, _colors: &ThemeColors) -> impl IntoElement {
    ui::Badge::new(label).tone(match tone {
        Tone::Neutral => ui::Tone::Neutral,
        Tone::Success => ui::Tone::Success,
        Tone::Accent => ui::Tone::Info,
        Tone::Warning => ui::Tone::Warning,
        Tone::Danger => ui::Tone::Danger,
    })
}

pub(crate) fn version_label(entry: &CatalogEntry, status: &ExtensionStatus) -> String {
    let mut label = entry.manifest.publisher.clone();
    let catalog = match entry.manifest.agents().next() {
        Some(agent) => agent.install_version(),
        None => Some(entry.manifest.version.as_str()),
    };
    if let Some(version) = status.installed_version.as_deref().or(catalog) {
        let source = if status.installed && status.installed_version.is_none() { "Catalog " } else { "" };
        label.push_str(&format!(" · {source}v{version}"));
    } else if status.external {
        label.push_str(" · Installed outside Athas");
    }
    if let Some(update) = &status.update_version {
        label.push_str(&format!(" → v{update}"));
    }
    label
}

/// The badge a catalog row shows for an extension's state, if any.
pub(crate) fn status_badge(status: &ExtensionStatus, colors: &ThemeColors) -> Option<AnyElement> {
    let (label, tone) = if status.error.is_some() {
        ("Failed", Tone::Danger)
    } else if status.can_update() {
        ("Update", Tone::Accent)
    } else if status.installed && !status.enabled {
        ("Disabled", Tone::Neutral)
    } else if status.external {
        ("Local", Tone::Neutral)
    } else if status.installed {
        ("Installed", Tone::Success)
    } else if status.blocked {
        ("Blocked", Tone::Warning)
    } else if status.unavailable.is_some() {
        ("Unavailable", Tone::Neutral)
    } else {
        return None;
    };
    Some(badge(label, tone, colors).into_any_element())
}

/// A thin bar filled to `fraction`.
pub(crate) fn progress_bar(fraction: f32, width: Pixels, colors: &ThemeColors) -> impl IntoElement {
    div()
        .flex_none()
        .w(width)
        .h(px(4.))
        .rounded_full()
        .bg(colors.segment_track)
        .child(div().h_full().rounded_full().bg(colors.primary).w(relative(fraction.clamp(0.04, 1.))))
}

pub(crate) fn operation_label(operation: Operation) -> String {
    match operation {
        Operation::Installing(fraction) if fraction > 0. => format!("Installing {}%", (fraction * 100.).round() as u32),
        Operation::Installing(_) => "Installing".into(),
        Operation::Uninstalling => "Removing".into(),
    }
}

pub(crate) use util::format::file_size as format_size;
