use std::rc::Rc;

use crate::scale::px;
use gpui::{App, ElementId, IntoElement, ParentElement, RenderOnce, Styled, Window, div, prelude::*,};
use theme::ActiveTheme;

type ChangeHandler = Rc<dyn Fn(bool, &mut Window, &mut App)>;

/// An on/off switch: a 28×16 track with a white knob, the accent while on (`ui/switch.tsx`).
#[derive(IntoElement)]
pub struct Switch {
    id: ElementId,
    checked: bool,
    label: Option<gpui::SharedString>,
    disabled: bool,
    on_change: Option<ChangeHandler>,
}

impl Switch {
    pub fn new(id: impl Into<ElementId>, checked: bool) -> Self {
        Self { id: id.into(), checked, label: None, disabled: false, on_change: None }
    }

    pub fn label(mut self, label: impl Into<gpui::SharedString>) -> Self {
        self.label = Some(label.into());
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn on_change(mut self, handler: impl Fn(bool, &mut Window, &mut App) + 'static) -> Self {
        self.on_change = Some(Rc::new(handler));
        self
    }
}

impl RenderOnce for Switch {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let colors = &theme.colors;
        let checked = self.checked;
        let mark = crate::inspect::mark(crate::inspect::Role::Switch, || self.label.clone().unwrap_or_else(|| self.id.to_string().into()));
        div()
            .id(self.id)
            .role(gpui::Role::Switch)
            .when_some(self.label, |this, label| this.aria_label(label))
            .aria_toggled(if checked { gpui::Toggled::True } else { gpui::Toggled::False })
            .flex()
            .flex_none()
            .items_center()
            .w(px(28.))
            .h(px(16.))
            .p(px(2.))
            .rounded_full()
            .bg(if checked { colors.primary } else { colors.selected })
            .border_1()
            .border_color(if checked { colors.primary } else { colors.divider })
            .when(self.disabled, |this| this.opacity(0.5))
            .child(
                div()
                    .size(px(12.))
                    .ml(if checked { px(10.) } else { px(-1.) })
                    .rounded_full()
                    .bg(colors.knob)
                    .shadow(theme.shadows.raised.clone()),
            )
            .when_some(self.on_change.filter(|_| !self.disabled), |this, handler| {
                this.on_click(move |_, window, cx| handler(!checked, window, cx))
            })
            .children(mark)
    }
}
