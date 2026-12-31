//! The retained scene graph: a `Node` tree, a fluent builder DSL, and a
//! single-pass layout that emits a flat [`Item`] display list.
//!
//! Layout is flex-like: `Row`/`Column` share leftover main-axis space among
//! `Spacer`s; `Stack` overlays children; `Frame` paints a background and pads
//! its child. Leaves (`Rect`, `Text`, `Icon`, `Image`) carry the drawing.

use std::sync::Arc;

use crate::ui::icons::Mark;
use crate::config::Rgba;
use crate::model::{IconPx, Target};
use crate::ui::render::fb::Rect;
use crate::ui::render::font::{Family, FontSet};
use crate::ui::render::path::Icon;
use crate::ui::scene::style::{inset, Align, Corners, HAlign, Insets, Size, Style, VAlign};

/// A layout context: the only thing layout needs from outside is text metrics.
pub struct Ctx<'a> {
    pub fonts: &'a FontSet,
}

/// A positioned drawing primitive emitted by layout.
#[derive(Clone, Debug, PartialEq)]
pub enum Item {
    Rect {
        rect: Rect,
        style: Style,
        tag: Option<Target>,
    },
    /// A filled polygon in surface coordinates (bar chrome silhouettes).
    Shape {
        points: Arc<Vec<(f32, f32)>>,
        color: Rgba,
        tag: Option<Target>,
    },
    Text {
        rect: Rect,
        text: String,
        color: Rgba,
        size: f32,
        family: Family,
        tracking: f32,
        halign: HAlign,
        valign: VAlign,
        clip: bool,
        /// A signed shift of the glyph origins, for a rect clipped to the
        /// surface's left edge by a page sliding out (its x cannot be < 0).
        dx: i32,
        /// Center a single glyph by its drawn ink rather than its advance box.
        ink_center: bool,
        tag: Option<Target>,
    },
    Icon {
        rect: Rect,
        icon: Icon,
        color: Rgba,
        tag: Option<Target>,
    },
    /// One of Pilo's own status icons, drawn centred on `rect` in place of a
    /// font icon of `size`.
    Mark {
        rect: Rect,
        mark: Mark,
        size: f32,
        color: Rgba,
        /// A signed shift, as `Text::dx`.
        dx: i32,
        tag: Option<Target>,
    },
    Image {
        rect: Rect,
        radius: f32,
        src: IconPx,
        /// Optional destination clip (a card edge masking the picture).
        clip: Option<Rect>,
        /// Horizontal source pan in -1..1 for the carousel parallax.
        pan: f32,
        /// Horizontal top-edge shift in pixels: the parallelogram slant.
        skew: f32,
        /// Extra cover zoom: 1.12 leaves the carousel spare pixels to pan
        /// through, 1.0 is the exact cover (the picker's fill ends on the
        /// wallpaper layer's own picture, so the two must not differ).
        zoom: f32,
        /// 0..1, multiplied into the blend coverage.
        opacity: f32,
        tag: Option<Target>,
        /// `src` has no see-through pixel, so at full opacity nothing drawn
        /// before this shows through it (the banded renderer skips that).
        opaque: bool,
    },
    Line {
        x0: f32,
        y0: f32,
        x1: f32,
        y1: f32,
        width: f32,
        color: Rgba,
    },
    /// The picker's background: two small prepared pictures (already blurred
    /// and shaded), mixed by `t` (0 = `from`) and stretched over `rect`.
    /// With `replace` it writes as over an empty buffer, whatever is there.
    Backdrop {
        rect: Rect,
        from: IconPx,
        to: IconPx,
        t: f32,
        opacity: f32,
        replace: bool,
    },
    /// The soft shadow of the slanted box `rect` (`rect` and `skew` as in
    /// [`Item::Image`]), shifted down `dy` and fading out over `blur` px.
    /// Nothing is drawn well inside the box: the card goes on top.
    Shadow {
        rect: Rect,
        skew: f32,
        blur: f32,
        dy: f32,
        color: Rgba,
    },
}

#[derive(Clone)]
pub enum Node {
    Rect(RectNode),
    Shape(ShapeNode),
    Text(TextNode),
    Icon(IconNode),
    Mark(MarkNode),
    Image(ImageNode),
    Row(Row),
    Column(Column),
    Stack(Stack),
    Spacer,
    Pad(Pad),
    Frame(Frame),
    Place(Place),
}

impl Node {
    pub fn measure(&self, ctx: &Ctx) -> Size {
        match self {
            Node::Spacer => Size::new(0, 0),
            Node::Rect(r) => r.size.unwrap_or(Size::new(0, 0)),
            Node::Shape(s) => s.size,
            Node::Text(t) => {
                let lines: Vec<&str> = t.text.split('\n').collect();
                let w = t.width.unwrap_or_else(|| {
                    lines
                        .iter()
                        .map(|l| ctx.fonts.measure(t.family, l, t.size, t.tracking))
                        .max()
                        .unwrap_or(0)
                });
                let (_, lh) = ctx.fonts.metrics(t.family, t.size);
                Size::new(w, lh * lines.len().max(1) as u32)
            }
            Node::Icon(i) => Size::new(i.size, i.size),
            Node::Mark(m) => {
                let s = m.size.ceil() as u32;
                Size::new(s, s)
            }
            Node::Image(i) => Size::new(i.size, i.size),
            Node::Row(r) => {
                let mut w = 0;
                let mut h = 0;
                for c in &r.children {
                    let s = c.measure(ctx);
                    w += s.w;
                    h = h.max(s.h);
                }
                w += r.gap * r.children.len().saturating_sub(1) as u32;
                Size { w, h }
            }
            Node::Column(c) => {
                let mut w = 0;
                let mut h = 0;
                for ch in &c.children {
                    let s = ch.measure(ctx);
                    h += s.h;
                    w = w.max(s.w);
                }
                h += c.gap * c.children.len().saturating_sub(1) as u32;
                Size { w, h }
            }
            Node::Stack(s) => {
                let mut w = 0;
                let mut h = 0;
                for c in &s.children {
                    let m = c.measure(ctx);
                    w = w.max(m.w);
                    h = h.max(m.h);
                }
                Size { w, h }
            }
            Node::Pad(p) => {
                let s = p.child.measure(ctx);
                Size::new(s.w + p.insets.l + p.insets.r, s.h + p.insets.t + p.insets.b)
            }
            Node::Frame(f) => {
                let s = f.child.measure(ctx);
                let w = (s.w + f.insets.l + f.insets.r).max(f.size.map_or(0, |z| z.w));
                let h = match f.size {
                    Some(z) if z.h > 0 => z.h,
                    _ => s.h + f.insets.t + f.insets.b,
                };
                Size::new(w, h)
            }
            Node::Place(p) => p.child.measure(ctx),
        }
    }

    /// Position this node inside `area`, appending drawables to `out`.
    pub fn layout(&self, area: Rect, ctx: &Ctx, out: &mut Vec<Item>) {
        match self {
            Node::Spacer => {}
            Node::Rect(r) => {
                let rect = match r.size {
                    Some(s) => Rect::new(area.x, area.y, s.w.min(area.w), s.h.min(area.h)),
                    None => area,
                };
                out.push(Item::Rect {
                    rect,
                    style: r.style,
                    tag: r.tag.clone(),
                });
            }
            Node::Shape(s) => {
                let dx = area.x as f32;
                let dy = area.y as f32;
                let points: Vec<(f32, f32)> =
                    s.points.iter().map(|(x, y)| (x + dx, y + dy)).collect();
                out.push(Item::Shape {
                    points: Arc::new(points),
                    color: s.color,
                    tag: s.tag.clone(),
                });
            }
            Node::Text(t) => out.push(Item::Text {
                rect: match t.width {
                    Some(w) => Rect::new(area.x, area.y, w.min(area.w), area.h),
                    None => area,
                },
                text: t.text.clone(),
                color: t.color,
                size: t.size,
                family: t.family,
                tracking: t.tracking,
                halign: t.halign,
                valign: t.valign,
                clip: t.clip,
                dx: 0,
                ink_center: t.ink_center,
                tag: t.tag.clone(),
            }),
            // The mark is centred on all of its area, so no rounding of its
            // own box moves it.
            Node::Mark(m) => out.push(Item::Mark {
                rect: area,
                mark: m.mark,
                size: m.size,
                color: m.color,
                dx: 0,
                tag: m.tag.clone(),
            }),
            Node::Icon(i) => {
                let s = i.size.min(area.w).min(area.h);
                let x = area.x + (area.w - s) / 2;
                let y = area.y + (area.h - s) / 2;
                out.push(Item::Icon {
                    rect: Rect::new(x, y, s, s),
                    icon: i.icon,
                    color: i.color,
                    tag: i.tag.clone(),
                });
            }
            Node::Image(i) => {
                let s = i.size.min(area.w).min(area.h);
                out.push(Item::Image {
                    rect: Rect::new(area.x + (area.w - s) / 2, area.y + (area.h - s) / 2, s, s),
                    radius: i.radius,
                    src: i.src.clone(),
                    clip: None,
                    pan: 0.0,
                    skew: 0.0,
                    zoom: 1.12,
                    opacity: 1.0,
                    opaque: false,
                    tag: i.tag.clone(),
                });
            }
            Node::Pad(p) => p.child.layout(inset(area, &p.insets), ctx, out),
            Node::Frame(f) => {
                let m = self.measure(ctx);
                let w = match f.size {
                    Some(z) if z.w > 0 => z.w,
                    _ => m.w,
                }
                .min(area.w);
                let h = match f.size {
                    Some(z) if z.h > 0 => z.h,
                    _ => m.h,
                }
                .min(area.h);
                let rect = Rect::new(area.x, area.y, w, h);
                out.push(Item::Rect {
                    rect,
                    style: f.style,
                    tag: f.tag.clone(),
                });
                f.child.layout(inset(rect, &f.insets), ctx, out);
            }
            Node::Place(p) => {
                let m = p.child.measure(ctx);
                let x = area.x as i32 + p.dx;
                let y = area.y as i32 + p.dy;
                let rect = Rect::new(x.max(0) as u32, y.max(0) as u32, m.w, m.h);
                p.child.layout(rect, ctx, out);
            }
            Node::Stack(s) => {
                for c in &s.children {
                    let m = c.measure(ctx);
                    let w = m.w.min(area.w);
                    let h = m.h.min(area.h);
                    let x = match s.align {
                        Align::Start | Align::Stretch => area.x,
                        Align::Center => area.x + (area.w - w) / 2,
                        Align::End => area.x + area.w - w,
                    };
                    let y = match s.vertical {
                        Align::Start | Align::Stretch => area.y,
                        Align::Center => area.y + (area.h - h) / 2,
                        Align::End => area.y + area.h - h,
                    };
                    c.layout(Rect::new(x, y, w.max(1), h.max(1)), ctx, out);
                }
            }
            Node::Row(r) => layout_line(&r.children, r.gap, r.align, area, false, ctx, out),
            Node::Column(c) => layout_line(&c.children, c.gap, c.align, area, true, ctx, out),
        }
    }
}

fn layout_line(
    children: &[Node],
    gap: u32,
    align: Align,
    area: Rect,
    vertical: bool,
    ctx: &Ctx,
    out: &mut Vec<Item>,
) {
    let sizes: Vec<_> = children.iter().map(|c| c.measure(ctx)).collect();
    let fixed_main: u32 = children
        .iter()
        .zip(&sizes)
        .filter(|(c, _)| !matches!(c, Node::Spacer))
        .map(|(_, s)| if vertical { s.h } else { s.w })
        .sum();
    let gaps = gap * children.len().saturating_sub(1) as u32;
    let spacers = children
        .iter()
        .filter(|c| matches!(c, Node::Spacer))
        .count() as u32;
    let area_main = if vertical { area.h } else { area.w };
    let area_cross = if vertical { area.w } else { area.h };
    let leftover = area_main.saturating_sub(fixed_main + gaps);
    let per_spacer = if spacers > 0 { leftover / spacers } else { 0 };

    let mut cursor = if vertical { area.y } else { area.x };
    for (child, s) in children.iter().zip(&sizes) {
        let is_spacer = matches!(child, Node::Spacer);
        let child_main = if is_spacer {
            per_spacer
        } else if vertical {
            s.h
        } else {
            s.w
        };
        let child_cross = if align == Align::Stretch {
            area_cross
        } else if vertical {
            s.w
        } else {
            s.h
        };
        let cross_off = match align {
            Align::Start | Align::Stretch => 0,
            Align::Center => area_cross.saturating_sub(child_cross) / 2,
            Align::End => area_cross.saturating_sub(child_cross),
        };
        if !is_spacer {
            let placed = if vertical {
                Rect::new(
                    area.x + cross_off,
                    cursor,
                    child_cross.max(1),
                    child_main.max(1),
                )
            } else {
                Rect::new(
                    cursor,
                    area.y + cross_off,
                    child_main.max(1),
                    child_cross.max(1),
                )
            };
            child.layout(placed, ctx, out);
        }
        cursor += child_main + gap;
    }
}

// ---------------------------------------------------------------- builders --

#[derive(Clone)]
pub struct RectNode {
    pub size: Option<Size>,
    pub style: Style,
    pub tag: Option<Target>,
}

impl RectNode {
    pub fn new() -> Self {
        Self {
            size: None,
            style: Style::default(),
            tag: None,
        }
    }
    pub fn size(mut self, w: u32, h: u32) -> Self {
        self.size = Some(Size::new(w, h));
        self
    }
    pub fn w(mut self, w: u32) -> Self {
        let h = self.size.map_or(0, |s| s.h);
        self.size = Some(Size::new(w, h));
        self
    }
    pub fn h(mut self, h: u32) -> Self {
        let w = self.size.map_or(0, |s| s.w);
        self.size = Some(Size::new(w, h));
        self
    }
    pub fn fill(mut self) -> Self {
        self.size = None;
        self
    }
    pub fn bg(mut self, c: Rgba) -> Self {
        self.style = self.style.bg(c);
        self
    }
    pub fn radius(mut self, r: f32) -> Self {
        self.style = self.style.radius(r);
        self
    }
    pub fn corners(mut self, c: Corners) -> Self {
        self.style = self.style.corners(c);
        self
    }
    /// See [`Style::cut`].
    pub fn cut(mut self, px: f32) -> Self {
        self.style.cut = Some(px);
        self
    }
    pub fn border(mut self, w: f32, c: Rgba) -> Self {
        self.style = self.style.border(w, c);
        self
    }
    pub fn tag(mut self, t: Target) -> Self {
        self.tag = Some(t);
        self
    }
}

#[derive(Clone)]
pub struct ShapeNode {
    pub points: Arc<Vec<(f32, f32)>>,
    pub size: Size,
    pub color: Rgba,
    pub tag: Option<Target>,
}

impl ShapeNode {
    pub fn new(points: Vec<(f32, f32)>, w: u32, h: u32, color: Rgba) -> Self {
        Self {
            points: Arc::new(points),
            size: Size::new(w, h),
            color,
            tag: None,
        }
    }
    pub fn tag(mut self, t: Target) -> Self {
        self.tag = Some(t);
        self
    }
}

#[derive(Clone)]
pub struct TextNode {
    pub text: String,
    pub size: f32,
    pub color: Rgba,
    pub family: Family,
    pub tracking: f32,
    pub halign: HAlign,
    pub valign: VAlign,
    pub clip: bool,
    pub width: Option<u32>,
    /// Center a single glyph by its drawn ink instead of its advance/line box
    /// (round icon buttons and tiles).
    pub ink_center: bool,
    pub tag: Option<Target>,
}

impl TextNode {
    pub fn new(s: impl Into<String>) -> Self {
        Self {
            text: s.into(),
            size: crate::config::FONT_SIZE,
            color: crate::config::scheme().fg,
            family: Family::Sans,
            tracking: 0.0,
            halign: HAlign::Left,
            valign: VAlign::Center,
            clip: false,
            width: None,
            ink_center: false,
            tag: None,
        }
    }
    pub fn size(mut self, s: f32) -> Self {
        self.size = s;
        self
    }
    pub fn color(mut self, c: Rgba) -> Self {
        self.color = c;
        self
    }
    pub fn family(mut self, f: Family) -> Self {
        self.family = f;
        self
    }
    pub fn tracking(mut self, t: f32) -> Self {
        self.tracking = t;
        self
    }
    pub fn halign(mut self, a: HAlign) -> Self {
        self.halign = a;
        self
    }
    pub fn valign(mut self, a: VAlign) -> Self {
        self.valign = a;
        self
    }
    pub fn clip(mut self) -> Self {
        self.clip = true;
        self
    }
    pub fn width(mut self, w: u32) -> Self {
        self.width = Some(w);
        self
    }
    /// Center the glyph's drawn ink (not its advance or line box) in the
    /// text rect, so an icon sits in the middle of its circle.
    pub fn center_ink(mut self) -> Self {
        self.halign = HAlign::Center;
        self.valign = VAlign::Center;
        self.ink_center = true;
        self
    }
    pub fn tag(mut self, t: Target) -> Self {
        self.tag = Some(t);
        self
    }
}

#[derive(Clone)]
pub struct MarkNode {
    pub mark: Mark,
    pub size: f32,
    pub color: Rgba,
    pub tag: Option<Target>,
}

impl MarkNode {
    pub fn new(mark: Mark) -> Self {
        Self {
            mark,
            size: crate::config::ICON_SIZE,
            color: crate::config::scheme().fg,
            tag: None,
        }
    }
    pub fn size(mut self, s: f32) -> Self {
        self.size = s;
        self
    }
    pub fn color(mut self, c: Rgba) -> Self {
        self.color = c;
        self
    }
}

impl From<MarkNode> for Node {
    fn from(n: MarkNode) -> Node {
        Node::Mark(n)
    }
}

#[derive(Clone)]
pub struct IconNode {
    pub icon: Icon,
    pub size: u32,
    pub color: Rgba,
    pub tag: Option<Target>,
}

impl IconNode {
    pub fn new(icon: Icon) -> Self {
        Self {
            icon,
            size: crate::config::ICON_SIZE as u32,
            color: crate::config::scheme().fg,
            tag: None,
        }
    }
    pub fn size(mut self, s: u32) -> Self {
        self.size = s;
        self
    }
    pub fn color(mut self, c: Rgba) -> Self {
        self.color = c;
        self
    }
    pub fn tag(mut self, t: Target) -> Self {
        self.tag = Some(t);
        self
    }
}

#[derive(Clone)]
pub struct ImageNode {
    pub src: IconPx,
    pub size: u32,
    pub radius: f32,
    pub tag: Option<Target>,
}

impl ImageNode {
    pub fn new(src: IconPx) -> Self {
        Self {
            src,
            size: 20,
            radius: 4.0,
            tag: None,
        }
    }
    pub fn size(mut self, s: u32) -> Self {
        self.size = s;
        self
    }
    pub fn radius(mut self, r: f32) -> Self {
        self.radius = r;
        self
    }
    pub fn tag(mut self, t: Target) -> Self {
        self.tag = Some(t);
        self
    }
}

#[derive(Clone)]
pub struct Row {
    pub children: Vec<Node>,
    pub gap: u32,
    pub align: Align,
}

impl Row {
    pub fn new() -> Self {
        Self {
            children: Vec::new(),
            gap: 0,
            align: Align::Center,
        }
    }
    pub fn gap(mut self, g: u32) -> Self {
        self.gap = g;
        self
    }
    pub fn align(mut self, a: Align) -> Self {
        self.align = a;
        self
    }
    pub fn child<N: Into<Node>>(mut self, n: N) -> Self {
        self.children.push(n.into());
        self
    }
    pub fn spacer(self) -> Self {
        self.child(Node::Spacer)
    }
}

#[derive(Clone)]
pub struct Column {
    pub children: Vec<Node>,
    pub gap: u32,
    pub align: Align,
}

impl Column {
    pub fn new() -> Self {
        Self {
            children: Vec::new(),
            gap: 0,
            align: Align::Start,
        }
    }
    pub fn gap(mut self, g: u32) -> Self {
        self.gap = g;
        self
    }
    pub fn align(mut self, a: Align) -> Self {
        self.align = a;
        self
    }
    pub fn child<N: Into<Node>>(mut self, n: N) -> Self {
        self.children.push(n.into());
        self
    }
}

#[derive(Clone)]
pub struct Stack {
    pub children: Vec<Node>,
    pub align: Align,
    pub vertical: Align,
}

impl Stack {
    pub fn new() -> Self {
        Self {
            children: Vec::new(),
            align: Align::Center,
            vertical: Align::Center,
        }
    }
    pub fn align(mut self, a: Align) -> Self {
        self.align = a;
        self
    }
    pub fn vertical(mut self, a: Align) -> Self {
        self.vertical = a;
        self
    }
    pub fn child<N: Into<Node>>(mut self, n: N) -> Self {
        self.children.push(n.into());
        self
    }
}

#[derive(Clone)]
pub struct Pad {
    pub insets: Insets,
    pub child: Box<Node>,
}

impl Pad {
    pub fn new<N: Into<Node>>(child: N) -> Self {
        Self {
            insets: Insets::default(),
            child: Box::new(child.into()),
        }
    }
    pub fn all(mut self, v: u32) -> Self {
        self.insets = Insets::all(v);
        self
    }
    pub fn xh(mut self, x: u32, y: u32) -> Self {
        self.insets = Insets::xh(x, y);
        self
    }
    pub fn insets(mut self, i: Insets) -> Self {
        self.insets = i;
        self
    }
}

/// A background rectangle with a padded child — the panel-card / pill wrapper.
#[derive(Clone)]
pub struct Frame {
    pub child: Box<Node>,
    pub style: Style,
    pub insets: Insets,
    pub size: Option<Size>,
    pub tag: Option<Target>,
}

impl Frame {
    pub fn new<N: Into<Node>>(child: N) -> Self {
        Self {
            child: Box::new(child.into()),
            style: Style::default(),
            insets: Insets::default(),
            size: None,
            tag: None,
        }
    }
    /// Fix the card's width (and height when `h > 0`).
    pub fn size(mut self, w: u32, h: u32) -> Self {
        self.size = Some(Size::new(w, h));
        self
    }
    pub fn pad(mut self, v: u32) -> Self {
        self.insets = Insets::all(v);
        self
    }
    pub fn insets(mut self, i: Insets) -> Self {
        self.insets = i;
        self
    }
    pub fn bg(mut self, c: Rgba) -> Self {
        self.style = self.style.bg(c);
        self
    }
    pub fn radius(mut self, r: f32) -> Self {
        self.style = self.style.radius(r);
        self
    }
    pub fn corners(mut self, c: Corners) -> Self {
        self.style = self.style.corners(c);
        self
    }
    pub fn border(mut self, w: f32, c: Rgba) -> Self {
        self.style = self.style.border(w, c);
        self
    }
    pub fn tag(mut self, t: Target) -> Self {
        self.tag = Some(t);
        self
    }
}

#[derive(Clone)]
pub struct Place {
    pub child: Box<Node>,
    pub dx: i32,
    pub dy: i32,
}

impl Place {
    pub fn new<N: Into<Node>>(child: N) -> Self {
        Self {
            child: Box::new(child.into()),
            dx: 0,
            dy: 0,
        }
    }
    pub fn at(mut self, x: i32, y: i32) -> Self {
        self.dx = x;
        self.dy = y;
        self
    }
}

// Conversions: builders -> Node, so `.child(builder)` works.
macro_rules! node_from {
    ($($t:ty => $v:ident),* $(,)?) => {$(
        impl From<$t> for Node { fn from(v: $t) -> Self { Node::$v(v) } }
    )*};
}
node_from!(
    RectNode => Rect, ShapeNode => Shape, TextNode => Text, IconNode => Icon,
    ImageNode => Image, Row => Row, Column => Column, Stack => Stack, Pad => Pad, Frame => Frame, Place => Place,
);
