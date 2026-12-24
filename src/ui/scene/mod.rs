//! Scene graph facade: build a tree with the DSL, lay it out to a display
//! list, and render that list with the CPU backend.

pub mod node;
pub mod style;

pub use node::{Column, Ctx, Frame, ImageNode, Item, Node, Place, RectNode, Row, Stack, TextNode};
pub use style::{Align, Corners, HAlign, Style, VAlign};

use crate::config::Rgba;
use crate::ui::render::fb::{Buf, Rect};
use crate::ui::render::font::{Family, FontSet};

/// Lay out `root` into a display list filling `area`.
pub fn layout(root: &Node, area: Rect, fonts: &FontSet) -> Vec<Item> {
    let ctx = Ctx { fonts };
    let mut items = Vec::new();
    root.layout(area, &ctx, &mut items);
    items
}

/// Convenience for surfaces whose origin is (0, 0).
pub fn layout_at(root: &Node, w: u32, h: u32, fonts: &FontSet) -> Vec<Item> {
    layout(root, Rect::new(0, 0, w, h), fonts)
}

/// Anti-aliasing / rounding slack added around every item's bounds.
const AA_PAD: u32 = 2;

fn rect_f(x0: f32, y0: f32, x1: f32, y1: f32) -> Rect {
    let (x0, y0) = (x0.floor().max(0.0) as u32, y0.floor().max(0.0) as u32);
    let (x1, y1) = (x1.ceil().max(0.0) as u32, y1.ceil().max(0.0) as u32);
    Rect::new(x0, y0, x1.saturating_sub(x0), y1.saturating_sub(y0))
}

fn pad(r: Rect, p: u32) -> Rect {
    Rect::new(
        r.x.saturating_sub(p),
        r.y.saturating_sub(p),
        r.w + 2 * p,
        r.h + 2 * p,
    )
}

/// Every pixel `item` can touch, padded for anti-aliasing. Text is measured
/// exactly as the renderer places it.
pub fn item_bounds(item: &Item, fonts: &FontSet) -> Rect {
    let r = match item {
        Item::Rect { rect, .. }
        | Item::Image { rect, .. }
        | Item::Icon { rect, .. }
        | Item::Backdrop { rect, .. } => *rect,
        Item::Shadow {
            rect,
            skew,
            blur,
            dy,
            ..
        } => {
            let (x, y) = (rect.x as f32, rect.y as f32);
            // The slanted sides run on past the box by their slope.
            let reach = blur + skew.abs() * (blur / rect.h.max(1) as f32);
            rect_f(
                x - reach,
                y + dy - blur,
                x + rect.w as f32 + reach,
                y + rect.h as f32 + dy + blur,
            )
        }
        Item::Shape { points, .. } => {
            if points.is_empty() {
                Rect::new(0, 0, 0, 0)
            } else {
                let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
                for (x, y) in points.iter() {
                    x0 = x0.min(*x);
                    y0 = y0.min(*y);
                    x1 = x1.max(*x);
                    y1 = y1.max(*y);
                }
                rect_f(x0, y0, x1, y1)
            }
        }
        Item::Text {
            rect,
            text,
            size,
            family,
            tracking,
            halign: _,
            valign,
            clip,
            ink_center: _,
            ..
        } => {
            if *clip {
                *rect
            } else {
                let (_, line) = fonts.metrics(*family, *size);
                let lines: Vec<&str> = text.split('\n').collect();
                let total = line * lines.len().max(1) as u32;
                let tw = lines
                    .iter()
                    .map(|l| fonts.measure(*family, l, *size, *tracking))
                    .max()
                    .unwrap_or(0);
                let top = match valign {
                    VAlign::Top => rect.y,
                    VAlign::Center => rect.y + rect.h.saturating_sub(total) / 2,
                    VAlign::Bottom => rect.y + rect.h.saturating_sub(total),
                };
                Rect::union(*rect, Rect::new(rect.x, top, tw, total))
            }
        }
        Item::Line {
            x0,
            y0,
            x1,
            y1,
            width,
            ..
        } => {
            let e = width / 2.0 + 1.0;
            rect_f(
                x0.min(*x1) - e,
                y0.min(*y1) - e,
                x0.max(*x1) + e,
                y0.max(*y1) + e,
            )
        }
    };
    pad(r, AA_PAD)
}

/// The region that differs between two display lists: the union of the bounds
/// of every changed item (old and new). `None` = identical frames.
pub fn damage(prev: &[Item], cur: &[Item], fonts: &FontSet) -> Option<Rect> {
    let mut acc: Option<Rect> = None;
    let mut add = |r: Rect| acc = Some(acc.map_or(r, |a| Rect::union(a, r)));
    let common = prev.len().min(cur.len());
    for i in 0..common {
        if prev[i] != cur[i] {
            add(item_bounds(&prev[i], fonts));
            add(item_bounds(&cur[i], fonts));
        }
    }
    for it in prev[common..].iter().chain(&cur[common..]) {
        add(item_bounds(it, fonts));
    }
    acc
}

/// The CPU backend: walks an [`Item`] list and rasterizes into a framebuffer.
pub struct CpuRenderer<'a> {
    fonts: &'a FontSet,
}

impl<'a> CpuRenderer<'a> {
    pub fn new(fonts: &'a FontSet) -> Self {
        Self { fonts }
    }

    /// [`render`](Self::render) with the rows split across CPU cores.
    pub fn render_banded(&self, items: &[Item], buf: &mut Buf) {
        self.render(items, buf)
    }

    pub fn render(&self, items: &[Item], buf: &mut Buf) {
        if (buf.s - 1.0).abs() > 1e-4 {
            let mut scaled = items.to_vec();
            scale_items(&mut scaled, buf.s);
            return self.render(&scaled, &mut buf.unscaled());
        }
        for item in items {
            match item {
                Item::Rect { rect, style, .. } => self.rect(buf, *rect, style),
                Item::Shape { points, color, .. } => {
                    crate::ui::render::path::fill_polygon(buf, points, *color)
                }
                Item::Text {
                    rect,
                    text,
                    color,
                    size,
                    family,
                    tracking,
                    halign,
                    valign,
                    clip,
                    dx,
                    ink_center,
                    ..
                } => {
                    let clip = clip.then_some(*rect);
                    self.text(
                        buf,
                        *rect,
                        text,
                        *color,
                        *size,
                        *family,
                        *tracking,
                        *halign,
                        *valign,
                        clip,
                        *dx,
                        *ink_center,
                    )
                }
                Item::Icon {
                    rect, icon, color, ..
                } => crate::ui::render::path::fill_icon(
                    buf,
                    *icon,
                    rect.x as f32,
                    rect.y as f32,
                    rect.w.min(rect.h) as f32,
                    *color,
                ),
                Item::Image {
                    rect,
                    radius,
                    src,
                    clip,
                    pan,
                    skew,
                    zoom,
                    opacity,
                    ..
                } => {
                    if clip.is_none() && pan.abs() < 1e-4 && skew.abs() < 1e-4 && *opacity >= 0.999
                    {
                        buf.blit_rounded(*rect, *radius, &src.px);
                    } else {
                        buf.blit_cover(
                            *rect, *radius, *clip, &src.px, src.w, src.h, *pan, *skew, *zoom,
                            *opacity,
                        );
                    }
                }
                Item::Line {
                    x0,
                    y0,
                    x1,
                    y1,
                    width,
                    color,
                } => crate::ui::render::path::fill_line(buf, *x0, *y0, *x1, *y1, *width, *color),
                Item::Backdrop {
                    rect, to, opacity, ..
                } => buf.blit_cover(
                    *rect,
                    0.0,
                    Some(*rect),
                    &to.px,
                    to.w,
                    to.h,
                    0.0,
                    0.0,
                    1.0,
                    *opacity,
                ),
                Item::Shadow {
                    rect,
                    skew,
                    dy,
                    color,
                    ..
                } => {
                    let (x, y) = (rect.x as f32, rect.y as f32 + dy);
                    let (w, h) = (rect.w as f32, rect.h as f32);
                    crate::ui::render::path::fill_polygon(
                        buf,
                        &[
                            (x + skew, y),
                            (x + w, y),
                            (x + w - skew, y + h),
                            (x, y + h),
                        ],
                        *color,
                    )
                }
            }
        }
    }

    fn rect(&self, b: &mut Buf, r: Rect, s: &Style) {
        if r.w == 0 || r.h == 0 {
            return;
        }
        if let Some(bg) = s.bg {
            if bg[3] > 0 {
                crate::ui::render::path::fill_round_rect(
                    b,
                    r,
                    [s.radius.tl, s.radius.tr, s.radius.br, s.radius.bl],
                    bg,
                );
            }
        }
        if let Some((width, color)) = s.border {
            if width > 0.0 && color[3] > 0 {
                crate::ui::render::path::fill_round_rect_border(
                    b,
                    r,
                    [s.radius.tl, s.radius.tr, s.radius.br, s.radius.bl],
                    width,
                    color,
                );
            }
        }
    }

    fn text(
        &self,
        b: &mut Buf,
        r: Rect,
        text: &str,
        color: Rgba,
        size: f32,
        family: Family,
        tracking: f32,
        halign: HAlign,
        valign: VAlign,
        clip: Option<Rect>,
        dx: i32,
        ink_center: bool,
    ) {
        if ink_center && !text.contains('\n') {
            let mut chars = text.chars();
            if let (Some(ch), None) = (chars.next(), chars.next()) {
                if let Some((left, top, right, bottom)) =
                    self.fonts.ink_box(family, ch, size)
                {
                    // The ink box is relative to the pen origin and baseline;
                    // put its centre on the rect's centre (rounding to the
                    // pixel grid leaves at most half a pixel).
                    let cx = r.x as f32 + r.w as f32 / 2.0;
                    let cy = r.y as f32 + r.h as f32 / 2.0;
                    let x = (cx - (left + right) / 2.0).round() as i32 + dx;
                    let baseline = (cy - (top + bottom) / 2.0).round() as i32;
                    self.fonts.text(
                        b, family, x, baseline, text, color, size, tracking, clip,
                    );
                    return;
                }
            }
        }
        let (ascent, line) = self.fonts.metrics(family, size);
        let lines: Vec<&str> = text.split('\n').collect();
        let total = line * lines.len().max(1) as u32;
        let extra = r.h.saturating_sub(total);
        let top = match valign {
            VAlign::Top => r.y,
            VAlign::Center => r.y + extra / 2,
            VAlign::Bottom => r.y + extra,
        };
        for (i, l) in lines.iter().enumerate() {
            let tw = self.fonts.measure(family, l, size, tracking);
            let x = match halign {
                HAlign::Left => r.x,
                HAlign::Center => r.x + r.w.saturating_sub(tw) / 2,
                HAlign::Right => r.x + r.w.saturating_sub(tw),
            };
            let baseline = top as i32 + ascent + (i as i32) * line as i32;
            self.fonts.text(
                b,
                family,
                x as i32 + dx,
                baseline,
                l,
                color,
                size,
                tracking,
                clip,
            );
        }
    }
}

/// Re-colour the marks of a display list (for fade-out or pressed states).
pub fn map_colors(items: &mut [Item], f: impl Fn(Rgba) -> Rgba) {
    for it in items {
        match it {
            Item::Text { color, .. }
            | Item::Shape { color, .. }
            | Item::Icon { color, .. }
            | Item::Line { color, .. }
            | Item::Shadow { color, .. } => *color = f(*color),
            Item::Rect { style, .. } => {
                style.bg = style.bg.map(&f);
                style.border = style.border.map(|(w, c)| (w, f(c)));
            }
            Item::Image { .. } | Item::Backdrop { .. } => {}
        }
    }
}

/// Move a display list by (`dx`, `dy`) px.
pub fn translate_items(items: &mut [Item], dx: u32, dy: u32) {
    if dx == 0 && dy == 0 {
        return;
    }
    let (fx, fy) = (dx as f32, dy as f32);
    let r = |rc: &mut Rect| {
        rc.x += dx;
        rc.y += dy;
    };
    for it in items {
        match it {
            Item::Rect { rect, .. }
            | Item::Text { rect, .. }
            | Item::Icon { rect, .. }
            | Item::Backdrop { rect, .. }
            | Item::Shadow { rect, .. } => r(rect),
            Item::Image { rect, clip, .. } => {
                r(rect);
                if let Some(c) = clip {
                    r(c);
                }
            }
            Item::Shape { points, .. } => {
                *points =
                    std::sync::Arc::new(points.iter().map(|(x, y)| (x + fx, y + fy)).collect());
            }
            Item::Line { x0, y0, x1, y1, .. } => {
                *x0 += fx;
                *x1 += fx;
                *y0 += fy;
                *y1 += fy;
            }
        }
    }
}

/// Scale a display list by `s` about the origin.
pub fn scale_items(items: &mut [Item], s: f32) {
    if (s - 1.0).abs() < 1e-4 {
        return;
    }
    let r = |rc: &mut Rect| {
        let (x, y) = ((rc.x as f32 * s).round(), (rc.y as f32 * s).round());
        let (x1, y1) = (
            ((rc.x + rc.w) as f32 * s).round(),
            ((rc.y + rc.h) as f32 * s).round(),
        );
        *rc = Rect::new(x as u32, y as u32, (x1 - x) as u32, (y1 - y) as u32);
    };
    for it in items {
        match it {
            Item::Rect { rect, style, .. } => {
                r(rect);
                style.radius = style.radius.scaled(s);
                if let Some((w, _)) = &mut style.border {
                    *w *= s;
                }
            }
            Item::Shape { points, .. } => {
                *points = std::sync::Arc::new(points.iter().map(|(x, y)| (x * s, y * s)).collect());
            }
            Item::Text {
                rect,
                size,
                tracking,
                dx,
                ..
            } => {
                r(rect);
                *size *= s;
                *tracking *= s;
                *dx = (*dx as f32 * s).round() as i32;
            }
            Item::Icon { rect, .. } | Item::Backdrop { rect, .. } => r(rect),
            Item::Shadow {
                rect,
                skew,
                blur,
                dy,
                ..
            } => {
                r(rect);
                *skew *= s;
                *blur *= s;
                *dy *= s;
            }
            Item::Image {
                rect,
                radius,
                clip,
                skew,
                ..
            } => {
                r(rect);
                *radius *= s;
                *skew *= s;
                if let Some(c) = clip {
                    r(c);
                }
            }
            Item::Line {
                x0,
                y0,
                x1,
                y1,
                width,
                ..
            } => {
                for v in [x0, y0, x1, y1, width] {
                    *v *= s;
                }
            }
        }
    }
}

/// Scale a list about an arbitrary point (a panel's transform origin).
pub fn scale_items_about(items: &mut [Item], s: f32, ox: f32, oy: f32) {
    if (s - 1.0).abs() < 1e-4 {
        return;
    }
    translate_items(items, 0, 0);
    for it in items.iter_mut() {
        match it {
            Item::Rect { rect, style, .. } => {
                let x = ox + (rect.x as f32 - ox) * s;
                let y = oy + (rect.y as f32 - oy) * s;
                let x1 = ox + (rect.right() as f32 - ox) * s;
                let y1 = oy + (rect.bottom() as f32 - oy) * s;
                *rect = Rect::new(
                    x.round() as u32,
                    y.round() as u32,
                    (x1 - x).round() as u32,
                    (y1 - y).round() as u32,
                );
                style.radius = style.radius.scaled(s);
                if let Some((w, _)) = &mut style.border {
                    *w *= s;
                }
            }
            Item::Shape { points, .. } => {
                *points = std::sync::Arc::new(
                    points
                        .iter()
                        .map(|(x, y)| (ox + (x - ox) * s, oy + (y - oy) * s))
                        .collect(),
                );
            }
            Item::Text {
                rect,
                size,
                tracking,
                ..
            } => {
                let x = ox + (rect.x as f32 - ox) * s;
                let y = oy + (rect.y as f32 - oy) * s;
                let x1 = ox + (rect.right() as f32 - ox) * s;
                let y1 = oy + (rect.bottom() as f32 - oy) * s;
                *rect = Rect::new(
                    x.round() as u32,
                    y.round() as u32,
                    (x1 - x).round() as u32,
                    (y1 - y).round() as u32,
                );
                *size *= s;
                *tracking *= s;
            }
            Item::Backdrop { rect, .. } => *rect = scale_rect_about(*rect, s, ox, oy),
            Item::Shadow {
                rect,
                skew,
                blur,
                dy,
                ..
            } => {
                *rect = scale_rect_about(*rect, s, ox, oy);
                *skew *= s;
                *blur *= s;
                *dy *= s;
            }
            Item::Icon { rect, .. } => {
                let x = ox + (rect.x as f32 - ox) * s;
                let y = oy + (rect.y as f32 - oy) * s;
                let x1 = ox + (rect.right() as f32 - ox) * s;
                let y1 = oy + (rect.bottom() as f32 - oy) * s;
                *rect = Rect::new(
                    x.round() as u32,
                    y.round() as u32,
                    (x1 - x).round() as u32,
                    (y1 - y).round() as u32,
                );
            }
            Item::Image {
                rect,
                radius,
                clip,
                skew,
                ..
            } => {
                let scale = |rc: &mut Rect| {
                    let x = ox + (rc.x as f32 - ox) * s;
                    let y = oy + (rc.y as f32 - oy) * s;
                    let x1 = ox + (rc.right() as f32 - ox) * s;
                    let y1 = oy + (rc.bottom() as f32 - oy) * s;
                    *rc = Rect::new(
                        x.round() as u32,
                        y.round() as u32,
                        (x1 - x).round() as u32,
                        (y1 - y).round() as u32,
                    );
                };
                scale(rect);
                *radius *= s;
                *skew *= s;
                if let Some(c) = clip {
                    scale(c);
                }
            }
            Item::Line {
                x0,
                y0,
                x1,
                y1,
                width,
                ..
            } => {
                for v in [x0, y0, x1, y1, width] {
                    *v *= s;
                }
            }
        }
    }
}

fn scale_rect_about(rc: Rect, s: f32, ox: f32, oy: f32) -> Rect {
    let x = ox + (rc.x as f32 - ox) * s;
    let y = oy + (rc.y as f32 - oy) * s;
    let x1 = ox + (rc.right() as f32 - ox) * s;
    let y1 = oy + (rc.bottom() as f32 - oy) * s;
    Rect::new(
        x.round() as u32,
        y.round() as u32,
        (x1 - x).round() as u32,
        (y1 - y).round() as u32,
    )
}

/// Apply opacity to every item (panel fades).
pub fn fade_items(items: &mut [Item], a: f32) {
    let a = a.clamp(0.0, 1.0);
    map_colors(items, |c| {
        [c[0], c[1], c[2], (c[3] as f32 * a).round() as u8]
    });
    for it in items {
        if let Item::Image { opacity, .. } | Item::Backdrop { opacity, .. } = it {
            *opacity *= a;
        }
    }
}
