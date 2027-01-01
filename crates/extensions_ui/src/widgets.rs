//! Small pieces the catalog and the detail page share: extension icons, badges, progress.

use extensions::{CatalogEntry, ExtensionKind, ExtensionStatus, Operation};
use ui::scale::px;
use gpui::{AnyElement, IntoElement, Pixels, div, prelude::*};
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
        ExtensionKind::Model => IconName::Brain,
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
    if entry.kind == ExtensionKind::Model {
        return crate::local_models::family_label(entry);
    }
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
pub(crate) fn progress_bar(fraction: f32, width: Pixels, _colors: &ThemeColors) -> impl IntoElement {
    // The app's `Progress`, at a width of the row's choosing; a sliver shows from the start, so
    // a download that has begun never reads as one that has not.
    div().flex_none().w(width).child(ui::Progress::new(fraction.clamp(0.04, 1.) * 100.))
}

pub(crate) fn operation_label(operation: Operation) -> String {
    match operation {
        Operation::Installing(fraction) if fraction > 0. => format!("Installing {}%", (fraction * 100.).round() as u32),
        Operation::Installing(_) => "Installing".into(),
        Operation::Uninstalling => "Removing".into(),
    }
}

pub(crate) use util::format::file_size as format_size;

/// What a catalog card or row says it can do, or why it cannot: one control for every kind of
/// integration, so Install, Installed, Update and Too large are the same shape in the same place.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum CardAction {
    Install,
    Update,
    Installed,
    /// Installing, updating or removing, with what the label says.
    Busy(String),
    /// Present but needing a look: a failed install, a missing tool.
    Attention(&'static str),
    /// Cannot be installed here, and why in a word or two: Too large, Licence, Blocked.
    Unavailable(&'static str),
}

/// The control for `action`: an outlined small button whose label, icon and tone say the state.
/// `on_click` runs on Install and Update. The other states open the integration's page
/// like a click on the card.
pub(crate) fn card_action(
    id: impl Into<gpui::SharedString>,
    action: CardAction,
    tooltip: Option<String>,
    on_click: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> AnyElement {
    use ui::{Button, ButtonSize, ButtonTone, ButtonVariant};
    let (label, icon, tone): (String, Option<IconName>, ButtonTone) = match &action {
        CardAction::Install => ("Install".into(), Some(IconName::Download), ButtonTone::Default),
        CardAction::Update => ("Update".into(), Some(IconName::Download), ButtonTone::Accent),
        CardAction::Installed => ("Installed".into(), Some(IconName::Check), ButtonTone::Success),
        CardAction::Busy(label) => (label.clone(), None, ButtonTone::Neutral),
        CardAction::Attention(label) => ((*label).into(), Some(IconName::WarningCircle), ButtonTone::Warning),
        CardAction::Unavailable(label) => ((*label).into(), Some(IconName::Xcircle), ButtonTone::Danger),
    };
    let id = id.into();
    let mut button = Button::new(id.clone(), label).variant(ButtonVariant::Outline).size(ButtonSize::Small).tone(tone);
    button = match (&action, icon) {
        (CardAction::Busy(_), _) => button.leading(ui::Spinner::new(gpui::SharedString::from(format!("{id}-spinner"))).compact().into_any_element()).disabled(true),
        (_, Some(icon)) => button.leading_icon(icon),
        _ => button,
    };
    if let Some(tooltip) = tooltip {
        button = button.tooltip(tooltip);
    }
    if !matches!(action, CardAction::Busy(_)) {
        button = button.on_click(on_click);
    }
    button.into_any_element()
}
