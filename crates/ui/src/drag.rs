use crate::{Icon, IconName, IconSize, metrics, scale::px, typography};
use gpui::{
    App, AppContext as _, Context, IntoElement, ParentElement, Render, ScrollHandle, Styled,
    Window, div,
};
use theme::ActiveTheme;

pub fn drag_preview(
    label: impl Into<gpui::SharedString>,
    icon: Option<IconName>,
    cx: &App,
) -> gpui::Div {
    let colors = &cx.theme().colors;
    div()
        .mt(metrics::control_md())
        .flex()
        .items_center()
        .gap(metrics::chrome_gap())
        .px(metrics::space_md())
        .py(metrics::space_sm())
        .rounded(metrics::radius_md())
        .bg(colors.overlay)
        .border_1()
        .border_color(colors.border)
        .shadow(cx.theme().shadows.popover.clone())
        .text_size(typography::text_sm())
        .text_color(colors.foreground)
        .children(icon.map(|icon| {
            Icon::new(icon)
                .size(IconSize::XSmall)
                .color(colors.subtle_foreground)
        }))
        .child(div().max_w(px(260.)).truncate().child(label.into()))
}

#[derive(Clone)]
pub struct DraggedSelection {
    pub path: std::path::PathBuf,
    pub first: usize,
    pub last: usize,
    pub location: (u32, Option<u32>),
    text: std::rc::Rc<std::cell::OnceCell<String>>,
}

impl DraggedSelection {
    pub fn new(
        path: std::path::PathBuf,
        first: usize,
        last: usize,
        location: (u32, Option<u32>),
    ) -> Self {
        Self {
            path,
            first,
            last,
            location,
            text: Default::default(),
        }
    }

    pub fn capture(&self, text: String, cx: &mut App) -> gpui::Entity<Self> {
        self.text.set(text).ok();
        cx.new(|_| self.clone())
    }

    pub fn text(&self) -> &str {
        self.text.get().map_or("", String::as_str)
    }
}

impl Render for DraggedSelection {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let name = self.path.file_name().unwrap_or_default().to_string_lossy();
        drag_preview(
            format!("{name}:{}–{}", self.first, self.last),
            Some(IconName::FileCode),
            cx,
        )
    }
}

fn step(distance: f32, size: f32) -> f32 {
    let edge = (size / 3.).min(32.);
    if edge <= 0. || !(0.0..=size).contains(&distance) {
        return 0.;
    }
    let speed = |d: f32| 12. * (1. - d / edge).max(0.);
    speed(distance) - speed(size - distance)
}

pub fn drag_scroll(handle: &ScrollHandle, horizontal: bool) -> impl IntoElement + use<> {
    let handle = handle.clone();
    gpui::canvas(
        |_, _, _| (),
        move |_, _, window, cx| {
            if !cx.has_active_drag() {
                return;
            }
            let bounds = handle.bounds();
            let point = window.mouse_position();
            if !bounds.contains(&point) {
                return;
            }
            let mut offset = handle.offset();
            let max = handle.max_offset();
            let (d, size, value, limit) = if horizontal {
                (
                    point.x - bounds.left(),
                    bounds.size.width,
                    &mut offset.x,
                    max.x,
                )
            } else {
                (
                    point.y - bounds.top(),
                    bounds.size.height,
                    &mut offset.y,
                    max.y,
                )
            };
            *value = (*value + gpui::px(step(d.into(), size.into()))).clamp(-limit, gpui::px(0.));
            if offset != handle.offset() {
                handle.set_offset(offset);
                window.on_next_frame(|window, _| window.refresh());
            }
        },
    )
    .absolute()
    .inset_0()
}

#[test]
fn scroll_only_inside_the_edge_bands() {
    for y in [-1., 50., 101.] {
        assert_eq!(step(y, 100.), 0.);
    }
    assert!(step(1., 100.) > step(20., 100.));
    assert_eq!(step(5., 100.), -step(95., 100.));
}
