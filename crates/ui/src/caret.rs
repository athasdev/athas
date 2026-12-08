//! The caret every text surface draws. Its shape is the one `editorCursorStyle` names and it
//! blinks unless `editorCursorBlinking` says `solid`, so a field in a dialog, a composer and a
//! block opened for writing in the markdown preview all behave the way the editor's caret does.
//! The editor paints its own (it has the glyph under a block caret to redraw); everything else
//! goes through here.

use gpui::{App, Bounds, Hsla, PaintQuad, Pixels, Point, fill, point, size, transparent_black};

use crate::scale::px;

/// How long the caret rests on each side of a blink, as the editor's does.
pub const BLINK_INTERVAL: std::time::Duration = std::time::Duration::from_millis(530);

/// The width of the bar shapes, and the room a block caret takes where the character under it has
/// none (the end of a line).
fn bar_width() -> Pixels {
    px(1.5)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CaretShape {
    Line,
    Block,
    BlockOutline,
    Underline,
    UnderlineThin,
}

impl CaretShape {
    /// Whether the shape covers the character it sits on, so a caller that can measure one should.
    pub fn covers_character(self) -> bool {
        matches!(self, CaretShape::Block | CaretShape::BlockOutline)
    }
}

/// The shape `editorCursorStyle` asks for. An unknown name is a line, as the editor reads it.
pub fn shape(cx: &App) -> CaretShape {
    match settings::cursor_style(cx) {
        "block" => CaretShape::Block,
        "block-outline" => CaretShape::BlockOutline,
        "underline" => CaretShape::Underline,
        "underline-thin" => CaretShape::UnderlineThin,
        _ => CaretShape::Line,
    }
}

/// Whether the caret blinks. `solid` is the one answer that stops it.
pub fn blinks(cx: &App) -> bool {
    settings::cursor_blinks(cx)
}

/// The caret at `origin` (the top left of the character it sits before) on a row `height` tall.
/// `advance` is the width of that character, for the shapes that cover it; give the row's own
/// character width where there is nothing to measure.
pub fn quad(shape: CaretShape, origin: Point<Pixels>, height: Pixels, advance: Pixels, color: Hsla) -> PaintQuad {
    let cell = advance.max(bar_width());
    match shape {
        // Inset, so a bar does not touch the line above or below it.
        CaretShape::Line => fill(Bounds::new(origin + point(px(0.), px(2.)), size(bar_width(), (height - px(4.)).max(px(2.)))), color),
        CaretShape::Block => fill(Bounds::new(origin, size(cell, height)), color),
        CaretShape::BlockOutline => {
            fill(Bounds::new(origin, size(cell, height)), transparent_black()).border_widths(px(1.)).border_color(color)
        }
        CaretShape::Underline | CaretShape::UnderlineThin => {
            let thickness = if shape == CaretShape::Underline { px(2.) } else { px(1.) };
            fill(Bounds::new(origin + point(px(0.), height - thickness), size(cell, thickness)), color)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_shape_takes_the_room_it_should() {
        let at = point(px(10.), px(20.));
        let colour = gpui::black();
        let line = quad(CaretShape::Line, at, px(18.), px(8.), colour);
        assert_eq!(line.bounds.size.width, px(1.5), "a line is a bar however wide the character is");
        assert_eq!(line.bounds.size.height, px(14.), "and is inset from the row");

        let block = quad(CaretShape::Block, at, px(18.), px(8.), colour);
        assert_eq!(block.bounds.size, size(px(8.), px(18.)), "a block covers the character and the whole row");
        assert_eq!(quad(CaretShape::Block, at, px(18.), px(0.), colour).bounds.size.width, px(1.5), "with room of its own where there is no character");

        let underline = quad(CaretShape::Underline, at, px(18.), px(8.), colour);
        assert_eq!(underline.bounds.origin.y, px(38.) - px(2.), "an underline sits on the baseline of the row");
        assert_eq!(underline.bounds.size.height, px(2.));
        assert_eq!(quad(CaretShape::UnderlineThin, at, px(18.), px(8.), colour).bounds.size.height, px(1.));

        assert!(CaretShape::Block.covers_character() && CaretShape::BlockOutline.covers_character());
        assert!(!CaretShape::Line.covers_character() && !CaretShape::Underline.covers_character());
    }
}
