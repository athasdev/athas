//! An image opened to look at: the picture itself over the session, as large as the pane
//! allows, until a click or the close button takes it away.
//!
//! A thumbnail in a sent prompt, and an image attached to the next one, are 64 and 16 pixels
//! wide; a screenshot is unreadable at that size. Opening it in a tab would mean writing a
//! pasted image to disk first, so it opens here instead.

use std::sync::Arc;

use gpui::{AnyElement, ClickEvent, Context, prelude::*};
use theme::ActiveTheme as _;
use ui::{Button, ButtonSize, ButtonVariant, IconName, metrics, scale::px, typography};

use crate::session_view::SessionView;

/// The image a session is showing, and what it is called.
pub(crate) struct ImagePreview {
    pub(crate) name: String,
    pub(crate) image: Arc<gpui::Image>,
}

impl SessionView {
    pub(crate) fn open_image_preview(&mut self, name: impl Into<String>, image: Arc<gpui::Image>, cx: &mut Context<Self>) {
        self.image_preview = Some(ImagePreview { name: name.into(), image });
        cx.notify();
    }

    pub(crate) fn close_image_preview(&mut self, cx: &mut Context<Self>) {
        if self.image_preview.take().is_some() {
            cx.notify();
        }
    }

    pub(crate) fn render_image_preview(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let preview = self.image_preview.as_ref()?;
        let colors = cx.theme().colors.clone();
        let name = preview.name.clone();
        Some(
            gpui::deferred(
                gpui::div()
                    .id("image-preview")
                    .absolute()
                    .inset_0()
                    .bg(colors.scrim)
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(px(8.))
                    .p(px(24.))
                    .occlude()
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.close_image_preview(cx)))
                    .child(
                        gpui::div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(gpui::div().min_w_0().truncate().text_size(typography::text_sm()).text_color(colors.foreground).child(name))
                            .child(
                                Button::icon("close-image-preview", IconName::X)
                                    .variant(ButtonVariant::Ghost)
                                    .size(ButtonSize::Small)
                                    .tooltip("Close")
                                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.close_image_preview(cx))),
                            ),
                    )
                    .child(
                        gpui::div()
                            .flex()
                            .min_h_0()
                            .min_w_0()
                            .overflow_hidden()
                            .rounded(metrics::radius_lg())
                            .border_1()
                            .border_color(colors.border)
                            .child(gpui::img(preview.image.clone()).max_w_full().max_h_full().object_fit(gpui::ObjectFit::Contain)),
                    ),
            )
            .with_priority(2)
            .into_any_element(),
        )
    }
}
