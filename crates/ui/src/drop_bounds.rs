use gpui::{Bounds, IntoElement, Pixels, Point, Styled, Window, canvas};
use std::{cell::Cell, rc::Rc};

#[derive(Clone, Default)]
pub struct DropBounds(Rc<Cell<Bounds<Pixels>>>);

impl DropBounds {
    pub fn measure(&self) -> impl IntoElement + use<> {
        let bounds = self.0.clone();
        canvas(move |area, _, _| bounds.set(area), |_, _, _, _| {}).absolute().inset_0()
    }

    pub fn hit(&self, window: &Window) -> Option<(Point<Pixels>, Bounds<Pixels>)> {
        let bounds = self.0.get();
        let point = window.mouse_position();
        (bounds.size.width > Pixels::ZERO && bounds.size.height > Pixels::ZERO && bounds.contains(&point)).then_some((point, bounds))
    }
}
