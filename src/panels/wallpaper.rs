//! The wallpaper picker: the whole screen, a blurred and darkened copy of the
//! selected picture behind a wide slanted card with slim slices either side,
//! the name under it, and the rotation controls while the mouse moves.
//!
//! One velocity-carrying spring in slot units ([`camera`]) drives all of it: a
//! card's place, size and dimming are pure functions of its distance from the
//! camera ([`Geometry::slot`]), so a slice widens into the centre card while
//! the old one narrows, the gaps stay exact, and a reversal mid-flight is as
//! smooth as the spring.
//!
//! [`scene`] is pure ([`View`]), so it can be timed and drawn without a
//! compositor; [`build`] fills a `View` from the app.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::app::surface::Hit;
use crate::app::AppState;
use crate::config::{self, Rgba};
use crate::model::{IconPx, Target};
use crate::panels::PanelScene;
use crate::ui::anim::Anim;
use crate::ui::components;
use crate::ui::render::fb::Rect;
use crate::ui::render::font::{Family, FontSet};
use crate::ui::scene::{self, Ctx, HAlign, Item, Node, Row, Style, TextNode, VAlign};
use crate::ui::theme::{self, Feedback};

/// Slices drawn either side of the selected card; a fourth is on its way in or
/// out while the camera moves.
const SLICES: f32 = 3.0;
/// The widest and narrowest shape the selected card takes. Inside this range
/// it has the output's own shape, so the apply is a pure growth.
const ASPECT: (f32, f32) = (1.2, 2.4);
/// How much of the screen's height and width the selected card may take.
const CARD_H: f32 = 0.56;
const CARD_W: f32 = 0.52;
/// The slant's horizontal run per pixel of height.
const SLANT: f32 = 0.07;
/// The controls' tray.
const CONTROLS_H: u32 = 56;
/// The longest piece of a card's slanted side, px.
const SIDE_PIECE: f32 = 96.0;

/// The picker's places on an output of `sw` x `sh` logical pixels.
#[derive(Clone, Copy, Debug)]
pub struct Geometry {
    pub sw: u32,
    pub sh: u32,
    /// The selected card's visible width (along a row) and height.
    pub card_w: f32,
    pub card_h: f32,
    /// A slice's visible width.
    pub slice_w: f32,
    /// The gap between two cards, the same everywhere and at every moment.
    pub gap: f32,
    pub cx: f32,
    pub cy: f32,
    pub caption_y: u32,
    pub caption_h: u32,
    pub controls_y: u32,
}

pub fn layout(sw: u32, sh: u32) -> Geometry {
    // An output that has not been configured yet reports 0.
    let (sw, sh) = (sw.max(320), sh.max(240));
    let (w, h) = (sw as f32, sh as f32);
    let aspect = (w / h).clamp(ASPECT.0, ASPECT.1);
    let caption_h = if sh < 500 { 48 } else { 64 };
    let under = (h * 0.012).round().max(8.0) as u32;
    // Room below the name for the controls, on a small screen too.
    let fits = h - (caption_h + under + 2 * (under + CONTROLS_H + 4)) as f32;
    let card_h = (h * CARD_H).min(w * CARD_W / aspect).min(fits).round();
    let card_w = (card_h * aspect).round();
    let gap = (w * 0.007).round().max(3.0);
    let margin = (w * 0.012).round();
    let skew = card_h * SLANT;
    let slice_w =
        ((w / 2.0 - margin - skew / 2.0 - card_w / 2.0) / SLICES - gap).floor().max(8.0);
    // The stage and the name are balanced on the screen; the controls, which
    // come and go, use the room below.
    let group = card_h as u32 + under + caption_h;
    let top = sh.saturating_sub(group) / 2;
    let caption_y = top + card_h as u32 + under;
    Geometry {
        sw,
        sh,
        card_w,
        card_h,
        slice_w,
        gap,
        cx: w / 2.0,
        cy: top as f32 + card_h / 2.0,
        caption_y,
        caption_h,
        controls_y: caption_y + caption_h + under,
    }
}

/// One card's place at its distance from the camera.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Slot {
    /// Centre of the visible span on the middle row.
    pub cx: f32,
    /// Visible width along a row.
    pub w: f32,
    pub h: f32,
    pub skew: f32,
    /// The picture's opacity over the dark background: 1 for the selected
    /// card, lower for the slices.
    pub opacity: f32,
    /// How much of the selected card's edge it has.
    pub accent: f32,
}

impl Geometry {
    /// The card `d` slots right of the camera. Widths are linear in the
    /// distance through the first slot, so two neighbours' widths always add
    /// up to the same and every gap stays `gap` while they trade places. Past
    /// the last slice a card narrows to nothing at the screen's edge.
    pub fn slot(&self, d: f32) -> Slot {
        let a = d.abs();
        let grow = (1.0 - a).max(0.0);
        let leaving = (a - SLICES).clamp(0.0, 1.0);
        let slice = self.slice_w * (1.0 - leaving);
        let w = slice + (self.card_w - self.slice_w) * grow;
        let first = (self.card_w + self.slice_w) / 2.0 + self.gap;
        let step = self.slice_w + self.gap;
        let off = if a <= 1.0 {
            a * first
        } else {
            first + (a - 1.0) * step - (self.slice_w - slice) / 2.0
        };
        let h = self.card_h * (1.0 - 0.055 * a.min(SLICES));
        Slot {
            cx: self.cx + off.copysign(d),
            w,
            h,
            skew: h * SLANT,
            opacity: 1.0 - 0.14 * a.min(1.0) - 0.06 * (a - 1.0).clamp(0.0, 2.0),
            accent: (1.0 - a * 2.0).max(0.0),
        }
    }

    /// A card's bounding box: the visible span plus the slant's overhang.
    pub fn card_box(&self, s: &Slot) -> Rect {
        let w = s.w + s.skew;
        let x = (s.cx - w / 2.0).round().max(0.0);
        let x1 = (s.cx + w / 2.0).round().min(self.sw as f32);
        let y = (self.cy - s.h / 2.0).round().max(0.0);
        let y1 = (self.cy + s.h / 2.0).round().min(self.sh as f32);
        Rect::new(x as u32, y as u32, (x1 - x).max(0.0) as u32, (y1 - y) as u32)
    }

    /// The scale of edges and shadows.
    fn unit(&self) -> f32 {
        (self.card_h / 800.0).clamp(0.4, 1.6)
    }
}

/// The camera: a velocity-carrying spring in slot units, so a wheel step or an
/// arrow press mid-settle keeps its speed instead of restarting from zero.
/// `MOTION_FAST` settles a step inside 0.6 s with no overshoot.
pub fn camera() -> Anim {
    let s = theme::MOTION_FAST;
    Anim::spring(0.0, s.k, s.zeta)
        .with_eps(0.0005)
        // A slot is a few hundred pixels wide, so a hundredth of one per
        // second is well under a pixel a frame.
        .with_vel_eps(0.01)
}

/// The window indices on the stage at `scroll` with their distances, farthest
/// first so a nearer card's shadow falls on the farther one. The index wraps
/// onto the folder, so a small folder repeats; a single picture is shown once.
fn stage(count: usize, scroll: f32) -> Vec<(isize, f32)> {
    if count == 0 {
        return Vec::new();
    }
    let base = scroll.round() as isize;
    let reach = SLICES as isize + 1;
    let mut out: Vec<(isize, f32)> = (base - reach..=base + reach)
        .map(|k| (k, k as f32 - scroll))
        .filter(|(_, d)| d.abs() < SLICES + 1.0 && (count > 1 || d.abs() < 0.5))
        .collect();
    out.sort_by(|a, b| b.1.abs().total_cmp(&a.1.abs()));
    out
}

/// The copy of picture `picture` on the stage: `preferred` (the one clicked,
/// or the camera's destination) when it is there, else the nearest.
pub fn copy_on_stage(
    count: usize,
    picture: usize,
    scroll: f32,
    preferred: isize,
) -> Option<isize> {
    let same = |k: isize| count > 0 && k.rem_euclid(count as isize) as usize == picture;
    let on = stage(count, scroll);
    if on.iter().any(|&(k, _)| k == preferred && same(k)) {
        return Some(preferred);
    }
    // Sorted farthest first.
    on.iter().rev().find(|&&(k, _)| same(k)).map(|&(k, _)| k)
}

/// How much of the picker's open/close time the outer slots trail the
/// selected card by.
pub const STAGE_STAGGER: f32 = 0.30;

/// A card's share of the picker's open/close animation at `raw` (the panel
/// tween's 0..1 value), for a card `a` slots from the selected one: the centre
/// leads in and lingers out.
pub fn stage_progress(raw: f32, a: f32) -> f32 {
    let raw = raw.clamp(0.0, 1.0);
    let delay = (a.abs().min(3.5) / 3.5) * STAGE_STAGGER;
    ((raw - delay) / (1.0 - delay)).clamp(0.0, 1.0)
}

/// The entrance/exit transform of a card `a` slots out at `raw`: a global
/// scene scale `sc`, a local card scale and an opacity.
///
/// A card is opaque before the background starts to show
/// ([`background_share`]), and on the way out stays opaque until it has gone:
/// half-faded layers over each other darken what neither does alone, and the
/// middle card is the wallpaper's own picture, so a close would dim it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Entrance {
    pub sc: f32,
    pub local: f32,
    pub alpha: f32,
}

impl Entrance {
    pub fn at(raw: f32, a: f32) -> Self {
        let lp = stage_progress(raw, a);
        Self {
            sc: 0.94 + 0.06 * raw.clamp(0.0, 1.15),
            local: 0.94 + 0.06 * lp,
            alpha: (lp * 2.0).min(1.0),
        }
    }

    pub fn scale(self) -> f32 {
        self.sc * self.local
    }
}

/// The scrim's and the backdrop's share of their opacity at `raw` of a plain
/// fade: the second half of it (see [`Entrance`]).
pub fn background_share(raw: f32) -> f32 {
    (raw * 2.0 - 1.0).clamp(0.0, 1.0)
}

/// Scale a rect about a point the way `scene::scale_items_about` does, so the
/// fill's first frame matches an entrance-transformed card to the pixel.
fn scale_rect_about(r: Rect, s: f32, ox: f32, oy: f32) -> Rect {
    if (s - 1.0).abs() < 1e-4 {
        return r;
    }
    let x = ox + (r.x as f32 - ox) * s;
    let y = oy + (r.y as f32 - oy) * s;
    let x1 = ox + (r.right() as f32 - ox) * s;
    let y1 = oy + (r.bottom() as f32 - oy) * s;
    Rect::new(
        x.round().max(0.0) as u32,
        y.round().max(0.0) as u32,
        (x1 - x).round() as u32,
        (y1 - y).round() as u32,
    )
}

/// The parallax: the picture drifts inside its slanted window as it moves.
fn pan_at(d: f32) -> f32 {
    (d * 0.12).clamp(-0.45, 0.45)
}

// ---------------------------------------------------------------- fill --

/// One frame of the apply: the chosen picture growing from its card to the
/// whole output while everything else leaves.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Fill {
    /// The picture's box, the slant's overhang included.
    pub rect: Rect,
    /// The parallelogram's top-edge shift, 0 at the end.
    pub skew: f32,
    /// The parallax pan, easing to the layer's own unshifted cover.
    pub pan: f32,
    /// Rising to fully opaque as the card becomes the wallpaper.
    pub opacity: f32,
    /// The accent edge's strength at the start.
    pub accent: f32,
    /// The shadow and edge scale, the entrance transform included.
    pub unit: f32,
    /// 1 at the start, 0 after the first third: edge, shadow, the other cards,
    /// the name and the controls.
    pub chrome: f32,
    /// The background's share of its opacity.
    pub scrim: f32,
}

/// Where the chosen card is on screen when Enter is pressed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FillStart {
    pub rect: Rect,
    pub skew: f32,
    pub pan: f32,
    pub opacity: f32,
    pub accent: f32,
    pub unit: f32,
}

/// The start of a fill from the card `d` slots from the camera, with the
/// panel's entrance tween at `raw`. A card that is not on the stage starts
/// from the settled selected card.
pub fn fill_start(g: &Geometry, d: Option<f32>, raw: f32) -> FillStart {
    let d = d.filter(|d| d.abs() < SLICES + 0.5).unwrap_or(0.0);
    seat(g, d, raw)
}

/// Whether a card `d` slots from the camera has any width: past the last slice
/// it narrows to nothing over one more slot.
pub fn on_stage(d: f32) -> bool {
    d.abs() < SLICES + 1.0
}

/// The card `d` slots from the camera, as drawn at `raw` of the entrance.
fn seat(g: &Geometry, d: f32, raw: f32) -> FillStart {
    let s = g.slot(d);
    let bbox = g.card_box(&s);
    let e = Entrance::at(raw, d.abs());
    let (ox, oy) = (g.sw as f32 / 2.0, g.cy);
    let cx = bbox.x as f32 + bbox.w as f32 / 2.0;
    let cy = bbox.y as f32 + bbox.h as f32 / 2.0;
    FillStart {
        rect: scale_rect_about(scale_rect_about(bbox, e.sc, ox, oy), e.local, cx, cy),
        skew: s.skew * e.scale(),
        pan: pan_at(d),
        opacity: s.opacity * e.alpha,
        accent: s.accent,
        unit: g.unit() * e.scale(),
    }
}

/// The growth from a captured start to the whole output. The last frame is the
/// exact cover of the output: the wallpaper layer's own picture.
pub fn fill_between(g: &Geometry, start: FillStart, t: f32) -> Fill {
    let t = t.clamp(0.0, 1.0);
    Fill {
        rect: lerp_rect(start.rect, Rect::new(0, 0, g.sw, g.sh), t),
        skew: start.skew * (1.0 - t),
        pan: start.pan * (1.0 - t),
        opacity: start.opacity + (1.0 - start.opacity) * t,
        accent: start.accent,
        unit: start.unit,
        chrome: (1.0 - t * 3.0).clamp(0.0, 1.0),
        scrim: 1.0 - t,
    }
}

fn lerp_rect(a: Rect, b: Rect, t: f32) -> Rect {
    let l = |x: u32, y: u32| (x as f32 + (y as f32 - x as f32) * t).round().max(0.0) as u32;
    Rect::new(l(a.x, b.x), l(a.y, b.y), l(a.w, b.w), l(a.h, b.h))
}

// ------------------------------------------------------------- opening --

/// One moment of the opening, `u` from 0 (the picture is the whole screen) to
/// 1 (the picker at rest): the card `d` slots from the camera as the fill
/// played backwards, and the entrance value of everything around it
/// ([`opening_around`]).
pub fn opening(g: &Geometry, d: f32, u: f32) -> (Fill, f32) {
    let u = u.clamp(0.0, 1.0);
    let seat = seat(g, d.clamp(-SLICES - 1.0, SLICES + 1.0), 1.0);
    // Quick off the screen and easing into the seat.
    let p = 1.0 - (1.0 - (u / 0.75).min(1.0)).powi(2);
    let fill = Fill {
        chrome: p,
        scrim: 1.0,
        ..fill_between(g, seat, 1.0 - p)
    };
    (fill, opening_around(u))
}

/// The entrance value of everything around the shrinking card at `u` of the
/// opening: it starts once the card is well on its way.
pub fn opening_around(u: f32) -> f32 {
    if u >= 1.0 {
        1.0
    } else {
        ((u - 0.4) / 0.6).clamp(0.0, 1.0)
    }
}

// ---------------------------------------------------------------- text --

/// "landscape-abstract_neon.jpg" -> "Landscape abstract neon".
pub fn tidy(path: &Path) -> String {
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let words = stem
        .split(['-', '_', ' '])
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    let mut chars = words.chars();
    chars
        .next()
        .map(|c| c.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}

/// The folder of picture `sel` and its place among that folder's pictures:
/// "MLFW  ·  12 / 80". A picture in the wallpaper folder itself has no folder
/// to name.
pub fn position(paths: &[PathBuf], root: &Path, sel: usize) -> String {
    let Some(parent) = paths.get(sel).and_then(|p| p.parent()) else {
        return String::new();
    };
    let (mut at, mut of) = (0, 0);
    for (i, p) in paths.iter().enumerate() {
        if p.parent() == Some(parent) {
            of += 1;
            at += usize::from(i <= sel);
        }
    }
    match parent.file_name() {
        Some(name) if parent != root => format!("{}  ·  {at} / {of}", name.to_string_lossy()),
        _ => format!("{at} / {of}"),
    }
}

fn text(value: String, size: f32, tracking: f32, color: Rgba) -> Node {
    TextNode::new(value)
        .size(size)
        .tracking(tracking)
        .family(Family::Sans)
        .color(color)
        .halign(HAlign::Center)
        .valign(VAlign::Center)
        .into()
}

fn surface(rect: Rect, color: Rgba) -> Item {
    Item::Rect {
        rect,
        style: Style::default().bg(color).radius(theme::SHAPE_LG),
        tag: Some(Target::PanelBody),
    }
}

// --------------------------------------------------------------- cards --

/// A picture's sources as they are now.
#[derive(Clone, Default)]
pub struct Picture {
    /// A few dozen pixels of the same crop, there before anything is decoded.
    pub tiny: Option<IconPx>,
    /// The small copy of the same crop.
    pub soft: Option<IconPx>,
    /// How far the soft copy has faded in over what stood for it.
    pub soft_t: f32,
    /// The copy at the selected card's size.
    pub sharp: Option<IconPx>,
    /// How far the sharp copy has faded in over the soft one.
    pub sharp_t: f32,
}

fn image(src: IconPx, rect: Rect, pan: f32, skew: f32, opacity: f32) -> Item {
    Item::Image {
        rect,
        radius: 0.0,
        src,
        // A clip keeps the picture on the cover path.
        clip: Some(rect),
        pan,
        skew,
        zoom: 1.0,
        opacity,
        // Every copy of a wallpaper is.
        opaque: true,
        tag: None,
    }
}

fn polygon(points: [(f32, f32); 4], color: Rgba) -> Item {
    Item::Shape {
        points: Arc::new(points.to_vec()),
        color,
        tag: None,
    }
}

/// An anti-aliased edge `t` px either side of the slanted outline, as four
/// thin quads (one large ring would rasterise the whole card). It also covers
/// the whole-pixel stair of the picture's slanted sides.
fn edge(items: &mut Vec<Item>, rect: Rect, skew: f32, t: f32, color: Rgba) {
    if color[3] == 0 || rect.w == 0 {
        return;
    }
    let (x, y, w, h) = (rect.x as f32, rect.y as f32, rect.w as f32, rect.h as f32);
    let run = skew / h;
    // The slanted sides' x at height `yy`, moved `out` px outwards.
    let left = |yy: f32, out: f32| x + skew - run * (yy - y) - out;
    let right = |yy: f32, out: f32| x + w - run * (yy - y) + out;
    let (top, bottom) = (y - t, y + h + t);
    let (inner_top, inner_bottom) = (y + t, y + h - t);
    items.push(polygon(
        [
            (left(top, t), top),
            (right(top, t), top),
            (right(inner_top, t), inner_top),
            (left(inner_top, t), inner_top),
        ],
        color,
    ));
    items.push(polygon(
        [
            (left(inner_bottom, t), inner_bottom),
            (right(inner_bottom, t), inner_bottom),
            (right(bottom, t), bottom),
            (left(bottom, t), bottom),
        ],
        color,
    ));
    // A slanted side is drawn in short pieces: a shape costs its bounding box
    // in every band of rows it crosses, and a whole side's box is tall and
    // wide. They are cut on whole rows, so the joins do not show.
    let pieces = (h / SIDE_PIECE).ceil().max(1.0) as u32;
    let cut = |i: u32| match i {
        0 => inner_top,
        i if i == pieces => inner_bottom,
        i => (inner_top + (inner_bottom - inner_top) * i as f32 / pieces as f32).round(),
    };
    for (side, out) in [(true, t), (false, -t)] {
        let at = |yy: f32, o: f32| if side { left(yy, o) } else { right(yy, -o) };
        for i in 0..pieces {
            let (from, to) = (cut(i), cut(i + 1));
            items.push(polygon(
                [
                    (at(from, out), from),
                    (at(from, -out), from),
                    (at(to, -out), to),
                    (at(to, out), to),
                ],
                color,
            ));
        }
    }
}

fn shadow(rect: Rect, skew: f32, unit: f32, alpha: f32) -> Item {
    Item::Shadow {
        rect,
        skew,
        blur: 34.0 * unit,
        dy: 14.0 * unit,
        color: [0, 0, 0, (alpha * 255.0).round().clamp(0.0, 255.0) as u8],
    }
}

/// The edge's width and colour: the accent on the selected card only.
fn edge_look(accent: f32, unit: f32) -> (f32, Rgba) {
    let tk = theme::t();
    let thin = theme::mix(tk.surface, tk.on_surface, 0.28);
    let t = 0.9 + 0.9 * accent * unit;
    (t, theme::mix(thin, tk.primary, accent))
}

/// The opacities of a soft copy under its sharp one at `t` of the fade, for a
/// card of opacity `op`: together they cover exactly `op` of the background,
/// so a see-through slice keeps its brightness while one becomes the other.
fn crossfade(op: f32, t: f32) -> (f32, f32) {
    let sharp = op * t;
    (op * (1.0 - t) / (1.0 - sharp).max(1e-6), sharp)
}

/// A card with nothing of its picture yet: its own shape in a tonal fill, with
/// a faint picture mark, so that it reads as one still to come.
fn stand_in(items: &mut Vec<Item>, rect: Rect, s: &Slot, opacity: f32) {
    let tk = theme::t();
    let (x, y, w, h) = (rect.x as f32, rect.y as f32, rect.w as f32, rect.h as f32);
    let from = items.len();
    items.push(polygon(
        [
            (x + s.skew, y),
            (x + w, y),
            (x + w - s.skew, y + h),
            (x, y + h),
        ],
        tk.surface_container_high,
    ));
    // Two hills, the mark sized to fit a slice too.
    let u = (s.w * 0.6).min(h * 0.16) / 2.0;
    let (cx, base) = (x + w / 2.0, y + h / 2.0 + u * 0.5);
    let ink = theme::mix(tk.surface_container_high, tk.on_surface, 0.16);
    for (left, peak, right, up) in [(-1.0, -0.35, 0.3, 1.0), (-0.1, 0.45, 1.0, 0.7)] {
        let top = (cx + peak * u, base - up * u);
        items.push(polygon(
            [
                top,
                top,
                (cx + right * u, base),
                (cx + left * u, base),
            ],
            ink,
        ));
    }
    scene::fade_items(&mut items[from..], opacity);
}

/// `alpha` is the card's entrance, taken into the pictures' opacity here: a
/// fade laid over both layers afterwards would break [`crossfade`]'s sum.
fn card(
    items: &mut Vec<Item>,
    g: &Geometry,
    s: &Slot,
    d: f32,
    picture: Picture,
    alpha: f32,
) {
    let rect = g.card_box(s);
    if rect.w == 0 {
        return;
    }
    let unit = g.unit();
    let from = items.len();
    items.push(shadow(rect, s.skew, unit, 0.34 + 0.2 * s.accent));
    scene::fade_items(&mut items[from..], alpha);
    let pan = pan_at(d);
    let sharp_done = picture.sharp.is_some() && picture.sharp_t >= 1.0;
    let op = s.opacity * alpha;
    let t = picture.sharp_t.clamp(0.0, 1.0);
    if !sharp_done {
        // `under` is the opacity left to what is below the sharp copy.
        let under = match picture.sharp {
            Some(_) => crossfade(op, t).0,
            None => op,
        };
        let soft_t = match picture.soft {
            Some(_) => picture.soft_t.clamp(0.0, 1.0),
            None => 0.0,
        };
        let (stand, soft) = crossfade(under, soft_t);
        if soft_t < 1.0 {
            match picture.tiny {
                Some(tiny) => items.push(image(tiny, rect, pan, s.skew, stand)),
                None => stand_in(items, rect, s, stand),
            }
        }
        if let Some(px) = picture.soft {
            items.push(image(px, rect, pan, s.skew, soft));
        }
    }
    let sharp_op = op * t;
    if let Some(sharp) = picture.sharp {
        items.push(image(sharp, rect, pan, s.skew, sharp_op));
    }
    let (t, color) = edge_look(s.accent, unit);
    let from = items.len();
    edge(items, rect, s.skew, t, color);
    scene::fade_items(&mut items[from..], alpha);
}

// ---------------------------------------------------------------- view --

/// The blurred, darkened background: `from` turning into `to`.
#[derive(Clone)]
pub struct Backdrop {
    pub from: IconPx,
    pub to: IconPx,
    pub t: f32,
    /// How far it has come in over the plain scrim.
    pub opacity: f32,
}

/// The rotation controls, while the mouse has them out.
#[derive(Clone, Copy, Default)]
pub struct Controls {
    /// 0 gone, 1 shown.
    pub t: f32,
    pub auto: bool,
    pub shuffle: bool,
    pub minutes: u32,
    pub feedback: [Feedback; 3],
}

/// A card drawn on its own, over everything: the apply growing out of it, or
/// the opening shrinking into it.
pub struct Applying {
    pub fill: Fill,
    /// The window copy that grows; it is not drawn among the cards.
    pub window_index: Option<isize>,
    /// The layer's own decode, or the card's sources until it lands.
    pub src: Option<IconPx>,
    /// How much of everything else is left, on top of the view's `raw`.
    pub surround: f32,
    /// The rest still takes clicks, and so does the card: the opening.
    pub live: bool,
}

/// Everything [`scene`] draws.
pub struct View<'a> {
    pub fonts: &'a FontSet,
    pub sw: u32,
    pub sh: u32,
    pub paths: &'a [PathBuf],
    pub root: &'a Path,
    pub sel: usize,
    pub scroll: f32,
    /// The panel's entrance tween, 1 at rest.
    pub raw: f32,
    pub picture: &'a dyn Fn(usize) -> Picture,
    pub backdrop: Option<Backdrop>,
    pub controls: Controls,
    pub applying: Option<Applying>,
}

pub fn scene(v: &View) -> PanelScene {
    let g = layout(v.sw, v.sh);
    let tk = theme::t();
    let screen = Rect::new(0, 0, g.sw, g.sh);
    let applying = v.applying.as_ref();
    let t = v.raw.clamp(0.0, 1.0);
    // A grow or shrink of the card keeps it opaque over its background, so
    // only the plain fade has to take turns.
    let share = applying.map_or_else(|| background_share(t), |a| t * a.fill.scrim);
    let mut items: Vec<Item> = Vec::new();

    // The background: the blurred picture, over a plain scrim until it has
    // fully arrived.
    let arrived = v.backdrop.as_ref().map_or(0.0, |b| b.opacity);
    if arrived < 1.0 {
        items.push(Item::Rect {
            rect: screen,
            style: Style::default().bg(config::alpha(tk.scrim, config::PICKER_SCRIM * share)),
            tag: None,
        });
    }
    if let Some(b) = &v.backdrop {
        items.push(Item::Backdrop {
            rect: screen,
            from: b.from.clone(),
            to: b.to.clone(),
            t: b.t,
            opacity: b.opacity * share,
            // Nothing is under it once the plain scrim has gone, so the
            // surface need not be cleared for it.
            replace: arrived >= 1.0,
        });
    }
    let front = items.len();

    let mut hits = vec![Hit {
        rect: screen,
        target: Target::ClosePanel,
    }];
    let count = v.paths.len();
    if count == 0 {
        let line = Rect::new(0, g.sh / 2 - 24, g.sw, 24);
        items.extend(scene::layout(
            &text(
                "No wallpapers in this folder".into(),
                theme::TYPE_HEADLINE_SMALL,
                theme::TRACK_TITLE,
                tk.on_surface,
            ),
            line,
            v.fonts,
        ));
        items.extend(scene::layout(
            &text(
                crate::panels::elide_tracked(
                    Family::Sans,
                    &v.root.display().to_string(),
                    g.sw.saturating_sub(64),
                    v.fonts,
                    theme::TYPE_BODY_SMALL,
                    theme::TRACK_BODY,
                ),
                theme::TYPE_BODY_SMALL,
                theme::TRACK_BODY,
                tk.on_surface_variant,
            ),
            Rect::new(0, line.bottom() + 8, g.sw, 20),
            v.fonts,
        ));
        scene::fade_items(&mut items[front..], t);
        return PanelScene { items, hits };
    }
    let sel = v.sel.min(count - 1);
    let entering = v.raw != 1.0;
    let (ox, oy) = (g.sw as f32 / 2.0, g.cy);

    // --------------------------------------------------------------- cards --
    let mut cards: Vec<Item> = Vec::new();
    for (index, d) in stage(count, v.scroll) {
        if applying.is_some_and(|a| a.window_index == Some(index)) {
            continue;
        }
        let i = index.rem_euclid(count as isize) as usize;
        let s = g.slot(d);
        let entrance = Entrance::at(v.raw, d.abs());
        if entrance.alpha <= 0.01 {
            continue;
        }
        let from = cards.len();
        card(&mut cards, &g, &s, d, (v.picture)(i), entrance.alpha);
        if cards.len() == from {
            continue;
        }
        let mut rect = g.card_box(&s);
        let mut skew = s.skew;
        if entering {
            let cx = rect.x as f32 + rect.w as f32 / 2.0;
            let cy = rect.y as f32 + rect.h as f32 / 2.0;
            let own = &mut cards[from..];
            scene::scale_items_about(own, entrance.sc, ox, oy);
            scene::scale_items_about(own, entrance.local, cx, cy);
            rect = scale_rect_about(scale_rect_about(rect, entrance.sc, ox, oy), entrance.local, cx, cy);
            skew *= entrance.scale();
        }
        hits.push(Hit {
            rect,
            target: Target::WallPick(i, index, skew.to_bits()),
        });
    }
    items.append(&mut cards);

    // ------------------------------------------------------------- caption --
    let tail = items.len();
    let max_w = (g.card_w as u32).saturating_sub(48).max(160);
    let name = crate::panels::elide_tracked(
        Family::Sans,
        &tidy(&v.paths[sel]),
        max_w,
        v.fonts,
        theme::TYPE_HEADLINE_SMALL,
        theme::TRACK_TITLE,
    );
    let meta = position(v.paths, v.root, sel);
    let name_w = v.fonts.measure(
        Family::Sans,
        &name,
        theme::TYPE_HEADLINE_SMALL,
        theme::TRACK_TITLE,
    );
    let meta_w = v.fonts.measure(
        Family::Sans,
        &meta,
        theme::TYPE_BODY_SMALL,
        theme::TRACK_BODY,
    );
    let cap_w = (name_w.max(meta_w) + 56).max(220).min(g.sw);
    let caption = Rect::new((g.sw - cap_w) / 2, g.caption_y, cap_w, g.caption_h);
    items.push(surface(
        caption,
        config::alpha(tk.surface_container_low, 0.92),
    ));
    hits.push(Hit {
        rect: caption,
        target: Target::PanelBody,
    });
    let pad = if g.caption_h < 64 { 3 } else { 9 };
    items.extend(scene::layout(
        &text(name, theme::TYPE_HEADLINE_SMALL, theme::TRACK_TITLE, tk.on_surface),
        Rect::new(caption.x, caption.y + pad, caption.w, 26),
        v.fonts,
    ));
    items.extend(scene::layout(
        &text(
            meta,
            theme::TYPE_BODY_SMALL,
            theme::TRACK_BODY,
            tk.on_surface_variant,
        ),
        Rect::new(caption.x, caption.bottom() - pad - 18, caption.w, 18),
        v.fonts,
    ));

    // ------------------------------------------------------------ controls --
    let c = v.controls;
    if c.t > 0.01 {
        let button = |label: String, on: bool, target: Target, fb: Feedback| {
            components::toggle_button(&label, on, target, fb)
        };
        let on_off = |b: bool| if b { "on" } else { "off" };
        let row: Node = Row::new()
            .gap(theme::SPACE_SM)
            .child(button(
                format!("Auto · {}", on_off(c.auto)),
                c.auto,
                Target::WallAuto,
                c.feedback[0],
            ))
            .child(button(
                format!("Interval · {} min", c.minutes),
                false,
                Target::WallInterval,
                c.feedback[1],
            ))
            .child(button(
                format!("Shuffle · {}", on_off(c.shuffle)),
                c.shuffle,
                Target::WallShuffle,
                c.feedback[2],
            ))
            .into();
        let size = row.measure(&Ctx { fonts: v.fonts });
        let pad = theme::SPACE_SM.min(g.sh.saturating_sub(g.controls_y + size.h) / 2);
        let tray = Rect::new(
            g.sw.saturating_sub(size.w + 2 * pad) / 2,
            g.controls_y.min(g.sh.saturating_sub(size.h + 2 * pad)),
            size.w + 2 * pad,
            size.h + 2 * pad,
        );
        let from = items.len();
        items.push(surface(
            tray,
            config::alpha(tk.surface_container_low, 0.92),
        ));
        items.extend(scene::layout(
            &row,
            Rect::new(tray.x + pad, tray.y + pad, size.w, size.h),
            v.fonts,
        ));
        hits.push(Hit {
            rect: tray,
            target: Target::PanelBody,
        });
        for item in &items[from..] {
            if let Some((rect, target)) = tagged(item) {
                if *target != Target::PanelBody {
                    hits.push(Hit {
                        rect,
                        target: target.clone(),
                    });
                }
            }
        }
        scene::fade_items(&mut items[from..], c.t);
    }
    if entering {
        scene::scale_items_about(&mut items[tail..], 0.94 + 0.06 * v.raw.clamp(0.0, 1.15), ox, oy);
        scene::fade_items(&mut items[tail..], t);
    }

    // ---------------------------------------------------------------- fill --
    // The chosen picture grows out of its card to the whole output, drawn last
    // so its final frame is the wallpaper layer's picture underneath.
    if let Some(a) = applying {
        let f = a.fill;
        scene::fade_items(&mut items[front..], a.surround);
        if let Some(src) = a.src.clone() {
            if f.chrome > 0.005 {
                items.push(shadow(
                    f.rect,
                    f.skew,
                    f.unit,
                    (0.34 + 0.2 * f.accent) * f.chrome,
                ));
            }
            items.push(image(src, f.rect, f.pan, f.skew, f.opacity));
            let (w, color) = edge_look(f.accent, f.unit);
            edge(
                &mut items,
                f.rect,
                f.skew,
                w,
                config::alpha(color, f.chrome * f.opacity),
            );
        }
        if !a.live {
            // All a click can do now is stop it.
            hits.truncate(1);
        } else if let Some(index) = a.window_index {
            hits.push(Hit {
                rect: f.rect,
                target: Target::WallPick(
                    index.rem_euclid(count as isize) as usize,
                    index,
                    f.skew.to_bits(),
                ),
            });
        }
    }
    PanelScene { items, hits }
}

fn tagged(item: &Item) -> Option<(Rect, &Target)> {
    match item {
        Item::Rect {
            rect, tag: Some(t), ..
        }
        | Item::Text {
            rect, tag: Some(t), ..
        }
        | Item::Icon {
            rect, tag: Some(t), ..
        } => Some((*rect, t)),
        _ => None,
    }
}

pub fn build(app: &AppState, out_idx: usize) -> Option<PanelScene> {
    let out = app.outs.get(out_idx)?;
    let g = layout(out.screen_w, out.screen_h);
    let motion = config::motion_on();
    // The fill only ever runs on the picker's own output.
    let mut applying = app
        .picker_fill
        .as_ref()
        .filter(|f| f.out == out_idx)
        .map(|f| {
            let gallery = app.gallery.picture(&f.path);
            let fill = fill_between(&g, f.start, f.seq.t());
            Applying {
                fill,
                surround: fill.chrome,
                live: false,
                window_index: f.window_index,
                src: app
                    .picker_picture(out_idx, &f.path)
                    .or(gallery.sharp)
                    .or(gallery.soft),
            }
        });
    let mut raw = if motion { app.panel_t.value() } else { 1.0 };
    if let Some(o) = app.picker_open.as_ref().filter(|o| o.out == out_idx) {
        if applying.is_none() {
            let (fill, around) = opening(&g, o.index as f32 - app.wall_scroll.value(), o.u());
            raw = around;
            applying = Some(Applying {
                fill,
                window_index: Some(o.index),
                src: Some(o.src.clone()),
                surround: 1.0,
                live: true,
            });
        }
    }
    let paths = &app.model.wallpapers;
    let picture = |i: usize| {
        paths
            .get(i)
            .map(|p| app.gallery.picture(p))
            .unwrap_or_default()
    };
    let targets = [Target::WallAuto, Target::WallInterval, Target::WallShuffle];
    Some(scene(&View {
        fonts: &app.fonts,
        sw: out.screen_w,
        sh: out.screen_h,
        paths,
        root: &app.wall.dir,
        sel: app.model.wall_sel,
        scroll: app.wall_scroll.value(),
        raw,
        picture: &picture,
        backdrop: app.gallery.backdrop(),
        controls: Controls {
            t: app.gallery.controls_t(),
            auto: app.wall.auto,
            shuffle: app.wall.shuffle,
            minutes: app.wall.minutes,
            feedback: targets.map(|t| app.panel_feedback(&t)),
        },
        applying,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::render::fb::Buf;
    use crate::ui::render::font::Painter;
    use crate::ui::scene::CpuRenderer;

    fn fonts() -> FontSet {
        let first = |list: &[&str]| {
            list.iter()
                .find_map(|p| Painter::new(p).ok())
                .expect("a test font")
        };
        FontSet::new(first(config::MONO_FONTS), first(config::SANS_FONTS))
    }

    const SCREENS: [(u32, u32); 5] = [
        (2560, 1440),
        (1920, 1080),
        (1280, 720),
        (640, 360),
        (3440, 1440),
    ];

    /// The visible span of the card `d` slots out on the middle row.
    fn span(g: &Geometry, d: f32) -> (f32, f32) {
        let s = g.slot(d);
        (s.cx - s.w / 2.0, s.cx + s.w / 2.0)
    }

    #[test]
    fn a_slice_keeps_its_brightness_while_the_sharp_copy_fades_in() {
        let g = layout(2560, 1440);
        let px = IconPx {
            w: 4,
            h: 4,
            px: Arc::new(vec![0xffc8_c8c8; 16]),
        };
        for d in [0.0, 1.0, 2.0, 3.0] {
            for alpha in [1.0, 0.4] {
                let s = g.slot(d);
                for t in [0.0, 0.5, 0.99, 1.0] {
                    let picture = Picture {
                        tiny: None,
                        soft: Some(px.clone()),
                        soft_t: 1.0,
                        sharp: Some(px.clone()),
                        sharp_t: t,
                    };
                    let mut items = Vec::new();
                    card(&mut items, &g, &s, d, picture, alpha);
                    // What the pictures together leave of the background.
                    let through: f32 = items
                        .iter()
                        .filter_map(|i| match i {
                            Item::Image { opacity, .. } => Some(1.0 - opacity),
                            _ => None,
                        })
                        .product();
                    assert!(
                        (1.0 - through - s.opacity * alpha).abs() < 1e-4,
                        "d={d} alpha={alpha} t={t}: {} for {}",
                        1.0 - through,
                        s.opacity * alpha
                    );
                }
            }
        }
    }

    #[test]
    fn a_card_scrolled_away_during_the_opening_narrows_to_nothing() {
        let g = layout(2560, 1440);
        for d in [4.0, 5.0, -12.0] {
            let (fill, _) = opening(&g, d, 1.0);
            assert!(fill.rect.w as f32 <= fill.skew + 1.0, "{d}: {fill:?}");
        }
        let (fill, _) = opening(&g, 3.0, 1.0);
        assert!(fill.rect.w as f32 > fill.skew + g.slice_w / 2.0);
    }

    #[test]
    fn the_opening_starts_as_the_wallpaper_and_ends_on_the_card() {
        let (sw, sh) = (640u32, 360u32);
        let g = layout(sw, sh);
        let wall = IconPx {
            w: sw,
            h: sh,
            px: Arc::new(
                (0..sw * sh)
                    .map(|i| 0xff00_0000 | i.wrapping_mul(2_654_435_761) >> 8)
                    .collect(),
            ),
        };
        let paths: Vec<PathBuf> = (0..5).map(|i| PathBuf::from(format!("/w/{i}.png"))).collect();
        let picture = |_: usize| Picture::default();
        let fonts = fonts();
        let (fill, around) = opening(&g, 0.0, 0.0);
        let built = scene(&View {
            fonts: &fonts,
            sw,
            sh,
            paths: &paths,
            root: Path::new("/w"),
            sel: 2,
            scroll: 2.0,
            raw: around,
            picture: &picture,
            backdrop: None,
            controls: Controls::default(),
            applying: Some(Applying {
                fill,
                window_index: Some(2),
                src: Some(wall.clone()),
                surround: 1.0,
                live: true,
            }),
        });
        let mut px = vec![0u32; (sw * sh) as usize];
        CpuRenderer::new(&fonts).render(&built.items, &mut Buf::new(&mut px, sw, sh, sw));
        assert_eq!(px, *wall.px);

        let (fill, around) = opening(&g, 0.0, 1.0);
        let seat = fill_start(&g, Some(0.0), 1.0);
        assert_eq!(around, 1.0);
        assert_eq!(
            (fill.rect, fill.skew, fill.pan, fill.opacity, fill.chrome),
            (seat.rect, seat.skew, seat.pan, seat.opacity, 1.0)
        );
    }

    #[test]
    fn the_gaps_stay_exact_while_cards_trade_places() {
        for (sw, sh) in SCREENS {
            let g = layout(sw, sh);
            for step in 0..=20 {
                let t = step as f32 / 20.0;
                for k in -4..3 {
                    let (a, b) = (k as f32 + t, k as f32 + 1.0 + t);
                    if a.abs() >= 4.0 || b.abs() >= 4.0 {
                        continue;
                    }
                    let gap = span(&g, b).0 - span(&g, a).1;
                    assert!(
                        (gap - g.gap).abs() < 0.01,
                        "{sw}x{sh}: gap {gap} between {a} and {b}"
                    );
                }
            }
        }
    }

    #[test]
    fn the_stage_name_and_controls_fit_every_screen() {
        for (sw, sh) in SCREENS {
            let g = layout(sw, sh);
            for d in [-3.0, 0.0, 3.0] {
                let s = g.slot(d);
                let w = s.w + s.skew;
                assert!(s.cx - w / 2.0 >= 0.0, "{sw}x{sh}: slice {d} runs off");
                assert!(s.cx + w / 2.0 <= sw as f32, "{sw}x{sh}: slice {d} runs off");
            }
            assert!(g.slice_w >= 30.0, "{sw}x{sh}: a slice of {}", g.slice_w);
            assert!(g.caption_y + g.caption_h < sh);
            assert!(g.controls_y + CONTROLS_H + 4 <= sh, "{sw}x{sh}: no room for controls");
            // Stage and name, balanced.
            let above = g.cy - g.card_h / 2.0;
            let below = (sh - g.caption_y - g.caption_h) as f32;
            assert!((above - below).abs() <= 2.0, "{sw}x{sh}: {above} {below}");
        }
    }

    #[test]
    fn a_card_past_the_last_slice_is_nothing_at_four_slots() {
        let g = layout(2560, 1440);
        assert_eq!(g.slot(4.0).w, 0.0);
        assert_eq!(g.slot(-4.0).w, 0.0);
    }

    #[test]
    fn the_position_counts_within_the_folder() {
        let paths: Vec<PathBuf> = ["/w/a.jpg", "/w/m/b.jpg", "/w/m/c.jpg", "/w/z.jpg"]
            .iter()
            .map(PathBuf::from)
            .collect();
        let root = Path::new("/w");
        assert_eq!(position(&paths, root, 2), "m  ·  2 / 2");
        assert_eq!(position(&paths, root, 3), "2 / 2");
        assert_eq!(tidy(Path::new("/w/green_sea-one.jpg")), "Green sea one");
    }

    #[test]
    fn a_single_picture_is_shown_once_and_a_small_folder_repeats() {
        assert_eq!(stage(1, 0.0).len(), 1);
        assert_eq!(stage(2, 0.0).len(), 7);
        assert_eq!(stage(2, 0.5).len(), 8);
        assert!(stage(0, 0.0).is_empty());
    }

    #[test]
    fn a_wrapped_selection_finds_its_copy_on_the_stage() {
        assert_eq!(copy_on_stage(3, 0, 0.0, 3), Some(3));
        assert_eq!(copy_on_stage(3, 0, 0.0, 99), Some(0));
        assert_eq!(copy_on_stage(50, 20, 0.0, 20), None);
    }

    #[test]
    fn the_fill_grows_the_card_to_the_whole_output() {
        let g = layout(2560, 1440);
        let start = fill_start(&g, None, 1.0);
        let f0 = fill_between(&g, start, 0.0);
        assert_eq!(f0.rect, g.card_box(&g.slot(0.0)), "the card the user sees");
        assert_eq!((f0.chrome, f0.scrim, f0.pan), (1.0, 1.0, 0.0));
        let end = fill_between(&g, start, 1.0);
        assert_eq!(end.rect, Rect::new(0, 0, g.sw, g.sh));
        assert_eq!((end.skew, end.opacity, end.pan), (0.0, 1.0, 0.0));
        assert_eq!((end.chrome, end.scrim), (0.0, 0.0));
        assert_eq!(fill_between(&g, start, 1.0 / 3.0).chrome, 0.0);
    }

    #[test]
    fn a_fill_mid_entrance_starts_from_the_scaled_faded_card() {
        let g = layout(2560, 1440);
        let full = fill_start(&g, Some(1.0), 1.0);
        let early = fill_start(&g, Some(1.0), 0.3);
        assert!(early.rect.w < full.rect.w && early.opacity < full.opacity);
    }

    #[test]
    fn a_step_mid_settle_keeps_its_speed_and_direction() {
        let mut cam = camera();
        cam.to(1.0);
        for _ in 0..6 {
            cam.step(1.0 / 60.0);
        }
        let v = cam.value();
        cam.to(2.0);
        cam.step(1.0 / 60.0);
        assert!(cam.value() - v > 0.02, "it carried on");
        for _ in 0..120 {
            cam.step(1.0 / 60.0);
        }
        assert_eq!(cam.value(), 2.0);
        assert!(!cam.is_active());
    }

    #[test]
    fn a_fade_never_shows_the_background_through_the_middle_card() {
        for i in 0..=100 {
            let raw = i as f32 / 100.0;
            let through = (1.0 - Entrance::at(raw, 0.0).alpha) * background_share(raw);
            assert_eq!(through, 0.0, "raw={raw}");
        }
        assert_eq!(background_share(1.0), 1.0);
        assert_eq!(Entrance::at(0.0, 0.0).alpha, 0.0);
    }

    #[test]
    fn the_entrance_stagger_leads_from_the_centre_and_ends_at_one() {
        assert_eq!(stage_progress(1.0, 3.0), 1.0);
        assert_eq!(stage_progress(0.0, 0.0), 0.0);
        assert!(stage_progress(0.5, 0.0) > stage_progress(0.5, 2.0));
    }
}
