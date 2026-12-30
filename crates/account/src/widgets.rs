//! Small pieces the account, sharing and team views share: settings-style sections and rows, a
//! badge, a meter and a dialog frame, drawn as `settings_ui` and `src/ui` draw them.

use ui::scale::px;
use gpui::{AnyElement, App, Div, Hsla, IntoElement, ParentElement, SharedString, Styled, div, prelude::*,};
use theme::ActiveTheme;
use ui::{metrics, typography};

/// A titled group of rows on a raised card, like a Settings section.
pub fn section(title: Option<&str>, rows: Vec<AnyElement>, cx: &App) -> AnyElement {
    section_with(title.map(|title| SharedString::from(title.to_string())), None, None, rows, cx)
}

/// A section with a note beside its title and actions at the end of the title row. The Account
/// and Team pages both draw their sections through this, so they cannot drift apart.
pub fn section_with(title: Option<SharedString>, description: Option<SharedString>, actions: Option<AnyElement>, rows: Vec<AnyElement>, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let rows = rows.into_iter().enumerate().map(|(index, row)| {
        div()
            .relative()
            .when(index > 0, |this| {
                this.child(div().absolute().top_0().left(metrics::space_md()).right(metrics::space_md()).h(px(1.)).bg(theme.colors.divider))
            })
            .child(row)
    });
    let heading = (title.is_some() || actions.is_some()).then(|| {
        div()
            .flex()
            .items_center()
            .justify_between()
            .px(metrics::space_lg())
            .child(
                div()
                    .flex()
                    .items_baseline()
                    .gap(metrics::space_md())
                    .children(title.map(|title| {
                        div().text_size(typography::text_sm()).font_weight(typography::MEDIUM).text_color(theme.colors.muted_foreground).child(title)
                    }))
                    .children(description.map(|description| div().text_size(typography::text_sm()).text_color(theme.colors.subtle_foreground).child(description))),
            )
            .children(actions)
    });
    div()
        .flex()
        .flex_col()
        .gap(metrics::space_md())
        .children(heading)
        .child(ui::Card::new().variant(ui::CardVariant::Subtle).layout(ui::CardLayout::Flush).children(rows))
        .into_any_element()
}

/// One row: a label with an optional description, and the controls on the right. The
/// description is the Settings page's own size, so a row here reads like a row there.
pub fn row(label: impl Into<SharedString>, description: Option<SharedString>, controls: impl IntoElement, cx: &App) -> AnyElement {
    let colors = &cx.theme().colors;
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap(metrics::space_2xl())
        .min_h(px(44.))
        .py(px(10.))
        .px(metrics::space_lg())
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .gap(metrics::space_xs())
                .child(div().text_size(typography::text_sm()).text_color(colors.foreground).child(label.into()))
                .children(description.map(|description| {
                    div().text_size(typography::text_sm()).text_color(colors.subtle_foreground).child(description)
                })),
        )
        .child(div().flex().flex_none().items_center().gap(metrics::space()).child(controls))
        .into_any_element()
}

/// A quiet label in a pill, such as a plan or a review state.
pub fn badge(label: impl Into<SharedString>, tone: Option<Hsla>, _cx: &App) -> ui::Badge {
    // The app's `Badge`: a capsule like every other, in the tone's colour when it has one.
    match tone {
        Some(tone) => ui::Badge::new(label).label_color(tone),
        None => ui::Badge::new(label),
    }
}

/// A thin bar filled to `fraction` (0 to 1).
pub fn meter(fraction: f32, _cx: &App) -> Div {
    let tone = if fraction >= 0.9 { ui::ProgressTone::Warning } else { ui::ProgressTone::Accent };
    div().w_full().child(ui::Progress::new(fraction.clamp(0., 1.) * 100.).tone(tone))
}

/// The card a dialog floats in: title row, body, then the footer's buttons.
pub fn dialog(title: impl Into<SharedString>, body: impl IntoElement, footer: Vec<AnyElement>, cx: &App) -> Div {
    let theme = cx.theme();
    ui::overlay_surface(cx)
        .w(px(520.))
        .max_w_full()
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .h(metrics::pane_header())
                .px(px(20.))
                .text_size(typography::text_base())
                .font_weight(typography::SEMIBOLD)
                .child(title.into()),
        )
        .child(div().flex().flex_col().gap(metrics::space_lg()).px(px(20.)).pb(metrics::space_xl()).child(body))
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .justify_end()
                .gap(metrics::space_md())
                .px(px(20.))
                .py(metrics::space_lg())
                .border_t_1()
                .border_color(theme.colors.divider)
                .children(footer),
        )
}

/// A field's label above its control, with an optional hint under it.
pub fn field(label: impl Into<SharedString>, control: impl IntoElement, hint: Option<SharedString>, cx: &App) -> AnyElement {
    let colors = &cx.theme().colors;
    div()
        .flex()
        .flex_col()
        .gap(metrics::space())
        .child(div().text_size(typography::text_sm()).font_weight(typography::MEDIUM).text_color(colors.foreground).child(label.into()))
        .child(control)
        .children(hint.map(|hint| div().text_size(typography::text_caption()).text_color(colors.subtle_foreground).child(hint)))
        .into_any_element()
}

/// A line of error text.
pub fn error_text(message: impl Into<SharedString>, cx: &App) -> AnyElement {
    div().text_size(typography::text_sm()).text_color(cx.theme().colors.destructive).child(message.into()).into_any_element()
}

/// "5m ago", "3h ago", "2d ago", or the date, for an ISO timestamp.
pub fn relative_time(timestamp: Option<&str>) -> String {
    let Some(time) = timestamp.and_then(|value| chrono::DateTime::parse_from_rfc3339(value).ok()) else { return String::new() };
    let seconds = (chrono::Utc::now().timestamp() - time.timestamp()).max(0);
    match seconds {
        0..60 => "just now".into(),
        60..3_600 => format!("{}m ago", seconds / 60),
        3_600..86_400 => format!("{}h ago", seconds / 3_600),
        86_400..2_592_000 => format!("{}d ago", seconds / 86_400),
        _ => time.format("%Y-%m-%d").to_string(),
    }
}
