//! Scene graph facade: build a tree with the DSL, lay it out to a display
//! list, and render that list with the CPU backend.

pub mod node;
pub mod style;

pub use node::{
    Column, Ctx, Frame, ImageNode, Item, MarkNode, Node, Place, RectNode, Row, ShapeNode, Stack, TextNode,
};
pub use style::{Align, Corners, HAlign, Style, VAlign};

use crate::config::Rgba;
use crate::ui::render::fb::{Buf, Rect};
use crate::ui::render::font::{Family, FontSet};
use crate::ui::render::{pool, soft};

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
        other => item_extent(other),
    };
    pad(r, AA_PAD)
}

/// The box `item` draws in, unpadded; for text only the box it was given.
fn item_extent(item: &Item) -> Rect {
    match item {
        Item::Text { rect, .. } => *rect,
        Item::Rect { rect, .. }
        | Item::Image { rect, .. }
        | Item::Icon { rect, .. }
        | Item::Backdrop { rect, .. } => *rect,
        Item::Mark { rect, size, dx, .. } => {
            let b = crate::ui::icons::bounds(*rect, *size);
            Rect::new((b.x as i32 + dx).max(0) as u32, b.y, b.w, b.h)
        }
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
    }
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

    /// [`render`](Self::render) with the rows split across CPU cores: the
    /// same pixels. Text is drawn by the caller's thread (the font caches are
    /// its own), so each run of other items between two texts is shared out.
    pub fn render_banded(&self, items: &[Item], buf: &mut Buf) {
        if (buf.s - 1.0).abs() > 1e-4 {
            let mut scaled = items.to_vec();
            scale_items(&mut scaled, buf.s);
            return self.render_banded(&scaled, &mut buf.unscaled());
        }
        let hidden = hidden(items);
        let mut rest = items;
        while !rest.is_empty() {
            let run = rest
                .iter()
                .position(|i| matches!(i, Item::Text { .. } | Item::Mark { .. }))
                .unwrap_or(rest.len());
            if run == 0 {
                self.render(&rest[..1], buf);
                rest = &rest[1..];
            } else {
                // How many of this run's items lie under the opaque one.
                let at = items.len() - rest.len();
                let (core, under) = hidden.map_or((Rect::new(0, 0, 0, 0), 0), |(i, core)| {
                    (core, i.saturating_sub(at).min(run))
                });
                draw_shared(&rest[..run], under, core, buf);
                rest = &rest[run..];
            }
        }
    }

    pub fn render(&self, items: &[Item], buf: &mut Buf) {
        if (buf.s - 1.0).abs() > 1e-4 {
            let mut scaled = items.to_vec();
            scale_items(&mut scaled, buf.s);
            return self.render(&scaled, &mut buf.unscaled());
        }
        for item in items {
            match item {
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
                Item::Mark {
                    rect,
                    mark,
                    size,
                    color,
                    dx,
                    ..
                } => crate::ui::icons::draw(self.fonts, buf, *mark, *rect, *dx, *size, *color),
                other => draw(other, buf),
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
                if let Some((left, top, right, bottom)) = self.fonts.ink_box(family, ch, size) {
                    // The ink box is relative to the pen origin and baseline;
                    // put its centre on the rect's centre (rounding to the
                    // pixel grid leaves at most half a pixel).
                    let cx = r.x as f32 + r.w as f32 / 2.0;
                    let cy = r.y as f32 + r.h as f32 / 2.0;
                    let x = (cx - (left + right) / 2.0).round() as i32 + dx;
                    let baseline = (cy - (top + bottom) / 2.0).round() as i32;
                    self.fonts
                        .text(b, family, x, baseline, text, color, size, tracking, clip);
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

/// Below this many pixels of boxes, sharing a run out costs more than it saves.
const SHARE_FROM: u64 = 200_000;

/// The opaque picture that hides most of what is under it: its place in the
/// list and the box it is sure to fill. Below [`SHARE_FROM`] pixels, skipping
/// what is under it saves nothing worth the cut.
fn hidden(items: &[Item]) -> Option<(usize, Rect)> {
    items
        .iter()
        .enumerate()
        .filter_map(|(i, item)| match item {
            Item::Image {
                rect,
                radius,
                src,
                clip,
                skew,
                opacity,
                opaque: true,
                ..
            } if *opacity >= 1.0
                && *radius <= 0.0
                && src.w > 0
                && src.h > 0
                && src.px.len() >= (src.w * src.h) as usize =>
            {
                // The slanted sides' run, and a pixel for their rounding.
                let side = skew.abs().ceil() as u32 + 1;
                let core = Rect::new(
                    rect.x + side,
                    rect.y,
                    rect.w.saturating_sub(2 * side),
                    rect.h,
                );
                let core = clip.map_or(core, |c| Rect::intersect(core, c));
                Some((i, core))
            }
            _ => None,
        })
        .filter(|(_, core)| area(*core) >= SHARE_FROM)
        .max_by_key(|(_, core)| area(*core))
}

fn area(r: Rect) -> u64 {
    r.w as u64 * r.h as u64
}

/// Draw `items` in order, leaving `core` out of the first `under` of them: a
/// later item covers it.
fn draw_holed(items: &[Item], rows: &[(u32, u32)], under: usize, core: Rect, buf: &mut Buf) {
    let each = |items: &[Item], rows: &[(u32, u32)], buf: &mut Buf| {
        for (item, &(y0, y1)) in items.iter().zip(rows) {
            if y0 < buf.h && y1 > buf.y0 {
                draw(item, buf);
            }
        }
    };
    let view = Rect::new(
        buf.x0,
        buf.y0,
        buf.w.saturating_sub(buf.x0),
        buf.h.saturating_sub(buf.y0),
    );
    let core = Rect::intersect(core, view);
    if under == 0 || core.w == 0 || core.h == 0 {
        return each(items, rows, buf);
    }
    // Above it, below it, and either side of it.
    for part in [
        Rect::new(view.x, view.y, view.w, core.y - view.y),
        Rect::new(view.x, core.bottom(), view.w, view.bottom() - core.bottom()),
        Rect::new(view.x, core.y, core.x - view.x, core.h),
        Rect::new(core.right(), core.y, view.right() - core.right(), core.h),
    ] {
        if part.w > 0 && part.h > 0 {
            each(&items[..under], &rows[..under], &mut buf.clipped(part));
        }
    }
    each(&items[under..], &rows[under..], buf);
}

/// Draw `items`, none of them text, a band of rows to a thread.
fn draw_shared(items: &[Item], under: usize, core: Rect, buf: &mut Buf) {
    let total: u64 = items
        .iter()
        .map(|i| {
            let r = Rect::intersect(
                item_extent(i),
                Rect::new(
                    buf.x0,
                    buf.y0,
                    buf.w.saturating_sub(buf.x0),
                    buf.h.saturating_sub(buf.y0),
                ),
            );
            r.w as u64 * r.h as u64
        })
        .sum();
    let threads = pool::threads();
    // The rows each item can touch, so a band passes over the rest. A pixel
    // of slack for soft edges.
    let rows: Vec<(u32, u32)> = items
        .iter()
        .map(|i| {
            let r = item_extent(i);
            (r.y.saturating_sub(2), r.bottom().saturating_add(2))
        })
        .collect();
    if total < SHARE_FROM || threads <= 1 {
        draw_holed(items, &rows, under, core, buf);
        return;
    }
    // More bands than threads: rows differ in what they cost.
    let bands: Vec<_> = buf
        .bands(threads as u32 * 3)
        .into_iter()
        .map(std::sync::Mutex::new)
        .collect();
    pool::run(bands.len(), &|i| {
        let mut band = bands[i].lock().unwrap();
        draw_holed(items, &rows, under, core, &mut band);
    });
}

fn draw(item: &Item, buf: &mut Buf) {
    match item {
        Item::Rect { rect, style, .. } => draw_rect(buf, *rect, style),
        Item::Shape { points, color, .. } => {
            crate::ui::render::path::fill_polygon(buf, points, *color)
        }
        Item::Text { .. } | Item::Mark { .. } => {
            unreachable!("text and marks are drawn by the renderer itself")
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
            if clip.is_none() && pan.abs() < 1e-4 && skew.abs() < 1e-4 && *opacity >= 0.999 {
                buf.blit_rounded(*rect, *radius, &src.px, src.w, src.h);
            } else {
                buf.blit_cover(
                    *rect, *radius, *clip, &src.px, src.w, src.h, *pan, *skew, *zoom, *opacity,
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
            rect,
            from,
            to,
            t,
            opacity,
            replace,
        } => {
            // Two pictures of one size are mixed; else the newer one stands.
            let from = if (from.w, from.h) == (to.w, to.h) {
                &from.px
            } else {
                &to.px
            };
            let t = (t.clamp(0.0, 1.0) * 256.0).round() as u32;
            soft::backdrop(buf, *rect, from, &to.px, to.w, to.h, t, *opacity, *replace)
        }
        Item::Shadow {
            rect,
            skew,
            blur,
            dy,
            color,
        } => soft::shadow(buf, *rect, *skew, *blur, *dy, *color),
    }
}

fn draw_rect(b: &mut Buf, r: Rect, s: &Style) {
    match s.cut.map(|c| c.round()) {
        Some(c) if c < r.w as f32 => {
            let part = Rect::new(r.x, r.y, c.max(0.0) as u32, r.h);
            fill_rect(&mut b.clipped(part), r, s)
        }
        _ => fill_rect(b, r, s),
    }
}

fn fill_rect(b: &mut Buf, r: Rect, s: &Style) {
    if r.w == 0 || r.h == 0 {
        return;
    }
    let radii = [s.radius.tl, s.radius.tr, s.radius.br, s.radius.bl];
    if let Some(bg) = s.bg {
        if bg[3] > 0 {
            crate::ui::render::path::fill_round_rect(b, r, radii, bg);
        }
    }
    if let Some((width, color)) = s.border {
        if width > 0.0 && color[3] > 0 {
            crate::ui::render::path::fill_round_rect_border(b, r, radii, width, color);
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
            | Item::Mark { color, .. }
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
            | Item::Mark { rect, .. }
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
                style.cut = style.cut.map(|c| c * s);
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
            Item::Mark { rect, size, dx, .. } => {
                r(rect);
                *size *= s;
                *dx = (*dx as f32 * s).round() as i32;
            }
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
                style.cut = style.cut.map(|c| c * s);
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
            Item::Mark { rect, size, .. } => {
                *rect = scale_rect_about(*rect, s, ox, oy);
                *size *= s;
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

#[cfg(test)]
mod banded_tests {
    use super::*;
    use crate::model::IconPx;
    use crate::ui::render::fb::Framebuf;
    use crate::ui::scene::style::Corners;
    use std::sync::Arc;

    fn picture(w: u32, h: u32, k: u32) -> IconPx {
        let px = (0..w * h)
            .map(|i| 0xff00_0000 | (i.wrapping_mul(k).wrapping_add(i / w * 97) & 0x00ff_ffff))
            .collect();
        IconPx {
            w,
            h,
            px: Arc::new(px),
        }
    }

    /// Every kind of item but text, overlapping and crossing band edges.
    fn scene() -> Vec<Item> {
        let screen = Rect::new(0, 0, 900, 700);
        let image = |rect: Rect, radius: f32, skew: f32, opacity: f32, clip| Item::Image {
            rect,
            radius,
            src: picture(320, 200, 2_654_435),
            clip,
            pan: 0.3,
            skew,
            zoom: 1.0,
            opacity,
            opaque: true,
            tag: None,
        };
        let style = |radius: f32| Style {
            bg: Some([40, 90, 200, 150]),
            radius: Corners {
                tl: radius,
                tr: radius,
                br: radius,
                bl: radius,
            },
            border: Some((2.0, [255, 255, 255, 200])),
            ..Style::default()
        };
        vec![
            Item::Backdrop {
                rect: screen,
                from: picture(80, 45, 7_777_777),
                to: picture(80, 45, 1_234_567),
                t: 0.4,
                opacity: 1.0,
                replace: false,
            },
            Item::Shadow {
                rect: Rect::new(120, 90, 500, 400),
                skew: 40.0,
                blur: 36.0,
                dy: 10.0,
                color: [0, 0, 0, 140],
            },
            image(Rect::new(120, 90, 500, 400), 0.0, 40.0, 1.0, Some(screen)),
            image(Rect::new(560, 120, 200, 380), 0.0, 36.0, 0.6, Some(screen)),
            image(Rect::new(20, 420, 260, 250), 18.0, 0.0, 0.9, None),
            image(Rect::new(300, 500, 100, 100), 9.0, 0.0, 1.0, None),
            Item::Shape {
                points: Arc::new(vec![
                    (100.5, 40.25),
                    (860.0, 90.0),
                    (700.0, 650.5),
                    (90.0, 500.0),
                ]),
                color: [250, 180, 40, 90],
                tag: None,
            },
            Item::Rect {
                rect: Rect::new(40, 30, 700, 110),
                style: style(24.0),
                tag: None,
            },
            Item::Rect {
                rect: Rect::new(700, 300, 120, 120),
                style: style(60.0),
                tag: None,
            },
            Item::Rect {
                rect: Rect::new(10, 200, 880, 20),
                style: style(0.0),
                tag: None,
            },
            Item::Icon {
                rect: Rect::new(640, 560, 90, 90),
                icon: crate::ui::render::path::Icon::Play,
                color: [255, 255, 255, 230],
                tag: None,
            },
            Item::Line {
                x0: 5.0,
                y0: 690.0,
                x1: 880.0,
                y1: 8.0,
                width: 5.0,
                color: [10, 220, 120, 255],
            },
            Item::Shadow {
                rect: Rect::new(300, 300, 300, 200),
                skew: 0.0,
                blur: 20.0,
                dy: -6.0,
                color: [30, 0, 60, 200],
            },
        ]
    }

    fn fonts() -> FontSet {
        FontSet::new(
            crate::load_first(crate::config::MONO_FONTS).expect("mono font"),
            crate::load_first(crate::config::SANS_FONTS).expect("sans font"),
        )
    }

    fn same(a: &Framebuf, b: &Framebuf, what: &str) {
        let diff = (0..a.h)
            .flat_map(|y| (0..a.w).map(move |x| (x, y)))
            .find(|&(x, y)| a.pixel(x, y) != b.pixel(x, y));
        assert_eq!(diff, None, "{what}");
    }

    #[test]
    fn banded_drawing_makes_the_same_pixels() {
        let fonts = fonts();
        let mut items = scene();
        items.insert(
            8,
            Item::Text {
                rect: Rect::new(60, 50, 600, 60),
                text: "Banded and plain".into(),
                color: [255; 4],
                size: 34.0,
                family: Family::Sans,
                tracking: 0.0,
                halign: HAlign::Left,
                valign: VAlign::Center,
                clip: false,
                dx: 0,
                ink_center: false,
                tag: None,
            },
        );
        let r = CpuRenderer::new(&fonts);
        for (scale, clip) in [
            (1.0, None),
            (2.0, None),
            (1.0, Some(Rect::new(70, 33, 700, 601))),
        ] {
            let (w, h) = ((900.0 * scale) as u32, (700.0 * scale) as u32);
            let mut plain = Framebuf::new(w, h);
            let mut banded = Framebuf::new(w, h);
            for (fb, shared) in [(&mut plain, false), (&mut banded, true)] {
                let mut view = fb.view().with_scale(scale);
                let mut view = match clip {
                    Some(c) => view.clipped(c),
                    None => view,
                };
                if shared {
                    r.render_banded(&items, &mut view);
                } else {
                    r.render(&items, &mut view);
                }
            }
            same(&plain, &banded, &format!("scale {scale} clip {clip:?}"));
        }
    }

    #[test]
    fn leaving_out_what_a_picture_covers_makes_the_same_pixels() {
        let fonts = fonts();
        let r = CpuRenderer::new(&fonts);
        let screen = Rect::new(0, 0, 900, 700);
        for (rect, skew, replace, opacity) in [
            (Rect::new(120, 90, 640, 480), 40.0, true, 0.6),
            (Rect::new(33, 11, 801, 603), 0.0, true, 1.0),
            (Rect::new(0, 0, 900, 700), 0.0, true, 0.0),
            (Rect::new(101, 57, 697, 511), 37.3, false, 1.0),
        ] {
            let mut items = scene();
            if let Item::Backdrop {
                replace: r,
                opacity: o,
                ..
            } = &mut items[0]
            {
                (*r, *o) = (replace, opacity);
            }
            items.push(Item::Image {
                rect,
                radius: 0.0,
                src: picture(320, 200, 99),
                clip: Some(screen),
                pan: 0.2,
                skew,
                zoom: 1.0,
                opacity: 1.0,
                opaque: true,
                tag: None,
            });
            items.extend_from_slice(&scene()[1..3]);
            assert!(hidden(&items).is_some());
            for clip in [None, Some(Rect::new(70, 33, 700, 601))] {
                let mut plain = Framebuf::new(900, 700);
                let mut banded = Framebuf::new(900, 700);
                for (fb, shared) in [(&mut plain, false), (&mut banded, true)] {
                    fb.view().px.fill(0x8012_3456);
                    let mut view = fb.view();
                    let mut view = match clip {
                        Some(c) => view.clipped(c),
                        None => view,
                    };
                    if shared {
                        r.render_banded(&items, &mut view);
                    } else {
                        r.render(&items, &mut view);
                    }
                }
                same(&plain, &banded, &format!("{rect:?} skew {skew} clip {clip:?}"));
            }
        }
    }

    #[test]
    fn any_number_of_bands_makes_the_same_pixels() {
        let items = scene();
        let mut plain = Framebuf::new(900, 700);
        items.iter().for_each(|i| draw(i, &mut plain.view()));
        for n in [2, 3, 13, 64, 700] {
            let mut cut = Framebuf::new(900, 700);
            let mut view = cut.view();
            for mut band in view.bands(n) {
                items.iter().for_each(|i| draw(i, &mut band));
            }
            same(&plain, &cut, &format!("{n} bands"));
        }
    }
}
