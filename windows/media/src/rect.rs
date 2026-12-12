//! A rectangle in normalised frame coordinates (what part of a picture to draw) or in pixels.

/// A rectangle: x0, y0 (top left) to x1, y1 (bottom right).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x0: f32,
    pub y0: f32,
    pub x1: f32,
    pub y1: f32,
}

impl Rect {
    /// The whole frame (as a source rectangle).
    pub const FULL: Rect = Rect { x0: 0.0, y0: 0.0, x1: 1.0, y1: 1.0 };
    /// The top / bottom half of a frame: the S4's two lenses stacked in one picture.
    pub const TOP: Rect = Rect { x0: 0.0, y0: 0.0, x1: 1.0, y1: 0.5 };
    pub const BOTTOM: Rect = Rect { x0: 0.0, y0: 0.5, x1: 1.0, y1: 1.0 };

    pub fn new(x0: f32, y0: f32, x1: f32, y1: f32) -> Rect { Rect { x0, y0, x1, y1 } }
    pub fn width(&self) -> f32 { self.x1 - self.x0 }
    pub fn height(&self) -> f32 { self.y1 - self.y0 }

    /// The largest rectangle of aspect `w:h` centred in `self` (letterboxing).
    pub fn fit(&self, w: f32, h: f32) -> Rect {
        if w <= 0.0 || h <= 0.0 { return *self; }
        let s = (self.width() / w).min(self.height() / h);
        let (fw, fh) = (w * s, h * s);
        let x = self.x0 + (self.width() - fw) / 2.0;
        let y = self.y0 + (self.height() - fh) / 2.0;
        Rect { x0: x, y0: y, x1: x + fw, y1: y + fh }
    }
}
