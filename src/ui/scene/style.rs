//! Style + geometry vocabulary shared by the scene graph and renderers.

use crate::config::Rgba;
use crate::ui::render::fb::Rect;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Size {
    pub w: u32,
    pub h: u32,
}

impl Size {
    pub const fn new(w: u32, h: u32) -> Self {
        Self { w, h }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Insets {
    pub l: u32,
    pub r: u32,
    pub t: u32,
    pub b: u32,
}

impl Insets {
    pub const fn all(v: u32) -> Self {
        Self {
            l: v,
            r: v,
            t: v,
            b: v,
        }
    }
    pub const fn xh(x: u32, y: u32) -> Self {
        Self {
            l: x,
            r: x,
            t: y,
            b: y,
        }
    }
}

/// Per-corner radii, clockwise from the top left.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Corners {
    pub tl: f32,
    pub tr: f32,
    pub br: f32,
    pub bl: f32,
}

impl Corners {
    pub const fn all(r: f32) -> Self {
        Self {
            tl: r,
            tr: r,
            br: r,
            bl: r,
        }
    }
    pub const fn top(r: f32) -> Self {
        Self {
            tl: r,
            tr: r,
            br: 0.0,
            bl: 0.0,
        }
    }
    pub const fn bottom(r: f32) -> Self {
        Self {
            tl: 0.0,
            tr: 0.0,
            br: r,
            bl: r,
        }
    }
    pub fn scaled(self, s: f32) -> Self {
        Self {
            tl: self.tl * s,
            tr: self.tr * s,
            br: self.br * s,
            bl: self.bl * s,
        }
    }
}

/// Visual styling for a rectangle: an optional fill, per-corner radius, and
/// an optional border.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Style {
    pub bg: Option<Rgba>,
    pub radius: Corners,
    pub border: Option<(f32, Rgba)>,
    /// Paint only the leftmost `cut` px of the shape, which keeps the
    /// corners it has at full width (a slider fill inside its rounded track).
    pub cut: Option<f32>,
}

impl Style {
    pub fn bg(mut self, c: Rgba) -> Self {
        self.bg = Some(c);
        self
    }
    pub fn radius(mut self, r: f32) -> Self {
        self.radius = Corners::all(r);
        self
    }
    pub fn corners(mut self, c: Corners) -> Self {
        self.radius = c;
        self
    }
    pub fn border(mut self, width: f32, c: Rgba) -> Self {
        self.border = Some((width, c));
        self
    }
}

/// Cross-axis alignment for a row/column, and alignment inside a stack.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Align {
    #[default]
    Start,
    Center,
    End,
    /// Fill the cross axis (a column row spanning the panel width).
    Stretch,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum HAlign {
    #[default]
    Left,
    Center,
    Right,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum VAlign {
    #[default]
    Top,
    Center,
    Bottom,
}

/// Inset a rect by the given margins.
pub fn inset(r: Rect, m: &Insets) -> Rect {
    Rect::new(
        r.x + m.l,
        r.y + m.t,
        r.w.saturating_sub(m.l + m.r),
        r.h.saturating_sub(m.t + m.b),
    )
}
