//! The wallpaper carousel: a large centred stage with the selected picture
//! in the middle, neighbours shrinking and fading into the sides. Scrolling
//! moves the band and pans each picture slightly (parallax); the white frame
//! masks the edges of the photos.
//!
//! The band is not rigid: the camera is a velocity-carrying spring (a second
//! wheel step mid-settle keeps its speed) and every card follows its own
//! damped size, fade and pan, so the strip stretches and gathers while it
//! moves. At rest each card is exactly what the static layout gives.

use std::path::Path;
use std::sync::Arc;

use crate::app::surface::Hit;
use crate::app::AppState;
use crate::config::{self, Rgba};
use crate::model::Target;
use crate::panels::PanelScene;
use crate::ui::anim::Anim;
use crate::ui::components;
use crate::ui::render::fb::Rect;
use crate::ui::render::font::Family;
use crate::ui::scene::{self, HAlign, Item, Node, Row, TextNode, VAlign};
use crate::ui::theme;

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

fn fit(text: &str, width: u32, size: f32, family: Family, app: &AppState) -> String {
    if app.fonts.measure(family, text, size, 0.0) <= width {
        return text.to_string();
    }
    let mut out = text.to_string();
    while !out.is_empty() && app.fonts.measure(family, &format!("{out}…"), size, 0.0) > width {
        out.pop();
    }
    format!("{out}…")
}

fn expand(r: Rect, d: u32) -> Rect {
    Rect::new(
        r.x.saturating_sub(d),
        r.y.saturating_sub(d),
        r.w + d * 2,
        r.h + d * 2,
    )
}

/// Horizontal displacement of a card `d` slots from the selected one. The
/// nearest pair keeps the full `step`; the per-slot step shrinks to 0.55 by the
/// third slot and stays there, so distant cards gather behind the neighbours
/// instead of spreading out linearly.
pub fn offset(d: f32, step: f32) -> f32 {
    let f = distance_factor(d.abs());
    if d < 0.0 {
        -step * f
    } else {
        step * f
    }
}

/// Integral of the per-slot spacing: 1 per slot up to the first, then easing
/// down to 0.55 per slot by the third.
fn distance_factor(a: f32) -> f32 {
    if a <= 1.0 {
        a
    } else if a <= 3.0 {
        let t = a - 1.0;
        1.0 + t - 0.1125 * t * t
    } else {
        2.55 + 0.55 * (a - 3.0)
    }
}

/// Fade a card out towards the window's sides. The band is a fraction of the
/// window width on each side; at the edge the card is gone, a band inside it
/// is fully opaque. Smoothstep, so the cards emerge from the side instead of
/// sitting at a constant partial opacity in the middle of the window.
pub fn side_fade(bbox: Rect, card: Rect) -> f32 {
    let band = (card.w as f32 * 0.22).max(60.0);
    let edge = bbox
        .x
        .saturating_sub(card.x)
        .min(card.right().saturating_sub(bbox.right())) as f32;
    let t = (edge / band).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[allow(clippy::too_many_arguments)]
fn put_text(
    items: &mut Vec<Item>,
    app: &AppState,
    value: &str,
    area: Rect,
    size: f32,
    tracking: f32,
    color: Rgba,
    family: Family,
    align: HAlign,
) {
    let node: Node = TextNode::new(value)
        .size(size)
        .tracking(tracking)
        .family(family)
        .color(color)
        .halign(align)
        .valign(VAlign::Center)
        .width(area.w)
        .into();
    items.extend(scene::layout(&node, area, &app.fonts));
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
        }
        | Item::Image {
            rect, tag: Some(t), ..
        } => Some((*rect, t)),
        _ => None,
    }
}

/// The card and the carousel stage for an output of `sw` x `sh` logical
/// pixels. The card is 80% of the screen, never more: a small logical screen
/// (a 5K panel at scale 4 is 1280x720; a 1280x720 one at scale 2 is 640x360)
/// must hold the whole picker instead of a card that runs off the bottom.
/// The stage is 68% of the card's height, shrunk to the band between the
/// header and the name/footer rows when the screen leaves less room than that,
/// so the carousel look is unchanged wherever it already fitted.
pub struct Picker {
    pub sw: u32,
    pub sh: u32,
    pub card: Rect,
    pub pad: u32,
    pub inner: Rect,
    pub cx: f32,
    /// Vertical centre of the stage (not of the card: the stage shrinks
    /// towards the middle of its band).
    pub cy: f32,
    pub base_h: f32,
    pub base_w: f32,
    pub base_skew: f32,
    pub step: f32,
}

/// The header's two text rows end at `card.y + 74`; the stage starts below.
const STAGE_TOP: f32 = 80.0;
/// The name line hangs 20 px under the stage and is 22 px tall; under it the
/// card's last 64 px hold the footer pills. The stage stops above all of
/// that, so the filename's box never reaches into the footer row.
const STAGE_BOTTOM: f32 = 20.0 + 22.0 + 64.0;

impl Picker {
    /// Height, width and skew of the carousel card `d` slots from the
    /// selected one. The floors scale with the stage: an absolute one would
    /// make the far cards bigger than the near ones on a small screen.
    pub fn size_at(&self, d: f32) -> (u32, u32, i32) {
        let a = d.abs();
        let scale = (1.0 - 0.23 * a).clamp(0.30, 1.0);
        let h = (self.base_h * scale)
            .round()
            .max(self.base_h * 0.18)
            .max(16.0) as u32;
        let w = (self.base_w * scale)
            .round()
            .max(self.base_w * 0.30)
            .max(12.0) as u32;
        let skew = (self.base_skew * scale).round().max(1.0) as i32;
        (h, w, skew)
    }

    /// The selected picture's filename, under the stage. Where the natural
    /// stage still reaches into the footer (a logical height under ~828) the
    /// name is lifted to end on the footer's top edge; everywhere else it
    /// keeps the plain 20 px offset.
    pub fn name_y(&self) -> u32 {
        let under_stage = (self.cy + self.base_h / 2.0 + 20.0) as u32;
        under_stage.min(self.footer_y().saturating_sub(22))
    }

    /// The auto/interval/shuffle row, in the card's last 64 px.
    pub fn footer_y(&self) -> u32 {
        self.card.bottom().saturating_sub(64)
    }
}

pub fn layout(sw: u32, sh: u32) -> Picker {
    // An output that has not been configured yet reports 0: keep the numbers
    // sane without growing past any real screen.
    let (sw, sh) = (sw.max(320), sh.max(240));
    let card_w = ((sw as f32 * 0.80).round() as u32).min(sw);
    let card_h = ((sh as f32 * 0.80).round() as u32).min(sh);
    let card = Rect::new((sw - card_w) / 2, (sh - card_h) / 2, card_w, card_h);
    let pad = (card_w as f32 * 0.025).max(24.0) as u32;
    let inner = Rect::new(card.x + pad, card.y, card.w.saturating_sub(pad * 2), card.h);

    let top = card.y as f32 + STAGE_TOP;
    let bottom = card.bottom() as f32 - STAGE_BOTTOM;
    let room = (bottom - top).max(0.0);
    let natural = card_h as f32 * 0.68;
    let base_h = natural.min(room);
    let cy = if room >= natural {
        card.y as f32 + card_h as f32 * 0.5
    } else {
        (top + bottom) / 2.0
    };
    let base_w = base_h * 0.60;
    Picker {
        sw,
        sh,
        card,
        pad,
        inner,
        cx: card.x as f32 + card_w as f32 / 2.0,
        cy,
        base_h,
        base_w,
        base_skew: base_h * 0.10,
        step: base_w * 0.78,
    }
}

// ------------------------------------------------------------ carousel --

/// The stage holds seven cards: the selected picture and three either side.
pub const SLOTS: usize = 7;

/// The carousel camera: a velocity-carrying spring in slot units, so a wheel
/// step or an arrow press mid-settle keeps its speed instead of restarting
/// from zero. `MOTION_FAST` settles a step inside 0.6 s with no overshoot; the
/// position lands exactly on the slot and the tail it stops on is a fraction
/// of a pixel of travel.
pub fn camera() -> Anim {
    let s = theme::MOTION_FAST;
    Anim::spring(0.0, s.k, s.zeta)
        .with_eps(0.0005)
        // A slot is a few hundred pixels wide, so a hundredth of one per
        // second is well under a pixel a frame.
        .with_vel_eps(0.01)
}

/// What a card shows: its size, its fade and its parallax pan.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Look {
    pub w: f32,
    pub h: f32,
    pub opacity: f32,
    pub pan: f32,
}

/// How much of the picker's open/close time the outer slots trail the
/// selected card by (at |d| = 3.5). The selected card leads on the way in and
/// lingers on the way out; the neighbours follow or leave earlier, so the
/// stage gathers and scatters instead of moving as one flat sheet.
pub const STAGE_STAGGER: f32 = 0.30;

/// A card's share of the picker's open/close animation at `raw` (the panel
/// tween's 0..1 value), for a card `a` slots from the selected one. At rest
/// (`raw = 1`) every card is at 1; `raw = 0` every card is at 0. The radial
/// delay makes the centre lead in and linger out.
pub fn stage_progress(raw: f32, a: f32) -> f32 {
    let raw = raw.clamp(0.0, 1.0);
    let delay = (a.abs().min(3.5) / 3.5) * STAGE_STAGGER;
    ((raw - delay) / (1.0 - delay)).clamp(0.0, 1.0)
}

/// The entrance/exit transform for a card `a` slots out at the panel tween's
/// `raw`: a global scene scale `sc`, a local card scale `local` and an
/// opacity `alpha`. Shared by `build` and the apply fill's start capture, so
/// an Enter during the opening/reopening fade grows from exactly the card
/// that was on screen.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Entrance {
    pub sc: f32,
    pub local: f32,
    pub alpha: f32,
}

impl Entrance {
    pub const NONE: Self = Self {
        sc: 1.0,
        local: 1.0,
        alpha: 1.0,
    };

    pub fn at(raw: f32, a: f32) -> Self {
        let sc = 0.94 + 0.06 * raw.clamp(0.0, 1.15);
        let lp = stage_progress(raw, a);
        Self {
            sc,
            local: 0.94 + 0.06 * lp,
            alpha: lp,
        }
    }

    /// The combined uniform scale of the two passes.
    pub fn scale(self) -> f32 {
        self.sc * self.local
    }
}

/// Scale a rect about a point the way `scene::scale_items_about` does (same
/// rounding), so the fill's first frame can match an entrance-transformed
/// card to the pixel.
fn scale_rect_about(r: Rect, s: f32, ox: f32, oy: f32) -> Rect {
    if (s - 1.0).abs() < 1e-4 {
        return r;
    }
    let x = ox + (r.x as f32 - ox) * s;
    let y = oy + (r.y as f32 - oy) * s;
    let x1 = ox + (r.right() as f32 - ox) * s;
    let y1 = oy + (r.bottom() as f32 - oy) * s;
    Rect::new(
        x.round() as u32,
        y.round() as u32,
        (x1 - x).round() as u32,
        (y1 - y).round() as u32,
    )
}

/// The soft-shadow scale for an output: larger screens get proportionally
/// bigger shadows, tiny logical screens a smaller stack.
fn shadow_unit(p: &Picker) -> f32 {
    (p.base_h / 780.0).clamp(0.45, 1.6)
}

/// A card's soft shadow stack: three expanding, slightly dropped quads cut to
/// the picker window (shapes have no clip of their own), fading with the card
/// and stronger for the nearer cards. They sit under the frame and give the
/// stage depth without a blur pass.
const SHADOW_LAYERS: [(f32, f32); 3] = [(4.0, 0.10), (9.0, 0.055), (15.0, 0.03)];

fn clip_to_rect(points: &[(f32, f32)], r: Rect) -> Vec<(f32, f32)> {
    let (x0, x1) = (r.x as f32, r.right() as f32);
    let (y0, y1) = (r.y as f32, r.bottom() as f32);
    let mut out = points.to_vec();
    for edge in 0..4u8 {
        let mut next = Vec::with_capacity(out.len() + 2);
        for (i, a) in out.iter().enumerate() {
            let b = &out[(i + 1) % out.len()];
            let va = match edge {
                0 => a.0 - x0,
                1 => x1 - a.0,
                2 => a.1 - y0,
                _ => y1 - a.1,
            };
            let vb = match edge {
                0 => b.0 - x0,
                1 => x1 - b.0,
                2 => b.1 - y0,
                _ => y1 - b.1,
            };
            let ina = va >= 0.0;
            let inb = vb >= 0.0;
            if inb {
                if !ina {
                    let t = va / (va - vb);
                    next.push((a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t));
                }
                next.push(*b);
            } else if ina {
                let t = va / (va - vb);
                next.push((a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t));
            }
        }
        out = next;
        if out.is_empty() {
            break;
        }
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn push_shadow(
    items: &mut Vec<Item>,
    window: Rect,
    bx: f32,
    by: f32,
    bw: f32,
    bh: f32,
    sk: f32,
    opacity: f32,
    depth: f32,
    unit: f32,
) {
    for (e, alpha) in SHADOW_LAYERS {
        let e = e * unit;
        let dy = e * 1.25;
        let pts = [
            (bx + sk - e, by - e + dy),
            (bx + sk + bw + e, by - e + dy),
            (bx + bw + e, by + bh + e + dy),
            (bx - e, by + bh + e + dy),
        ];
        let clipped = clip_to_rect(&pts, window);
        if clipped.len() < 3 {
            continue;
        }
        items.push(Item::Shape {
            points: Arc::new(clipped),
            color: [
                0,
                0,
                0,
                (alpha * opacity * depth * 255.0).round().clamp(0.0, 255.0) as u8,
            ],
            tag: None,
        });
    }
}

/// The fade a card `d` slots out has: it fades with the distance from the
/// centre and towards the window's sides (the card's own rect decides).
fn fade_at(d: f32, bbox: Rect, card: Rect) -> f32 {
    (1.0 - 0.28 * d.abs()).clamp(0.0, 1.0) * side_fade(bbox, card)
}

fn pan_at(d: f32) -> f32 {
    (d * 0.7).clamp(-1.0, 1.0)
}

/// Where a card goes, given the size it has been followed to. The bbox keeps
/// the skew's extra width on the right, exactly as the parallelogram mask
/// does; `x`/`y` are signed because a card near the edge can start outside
/// the window (the scene has no clip, so such a card is not drawn at all).
#[derive(Clone, Copy, Debug)]
pub struct CardBox {
    pub x: i32,
    pub y: i32,
    /// Width including the skew's overhang.
    pub w: u32,
    pub h: u32,
    pub skew: i32,
}

impl CardBox {
    /// The picture's width, without the skew's overhang.
    pub fn pic_w(&self) -> u32 {
        self.w.saturating_sub(self.skew.max(0) as u32)
    }

    /// The rect the card fills; only meaningful once `x`/`y` are on screen.
    pub fn rect(&self) -> Rect {
        Rect::new(self.x.max(0) as u32, self.y.max(0) as u32, self.w, self.h)
    }
}

pub fn card_box(p: &Picker, d: f32, w: f32, h: f32) -> CardBox {
    let (_, _, skew) = p.size_at(d);
    let pic_w = w.max(0.0).round() as u32;
    let pic_h = h.max(0.0).round() as u32;
    let bbox_w = pic_w + skew.max(0) as u32;
    let centre = p.cx + offset(d, p.step);
    let x = (centre - bbox_w as f32 / 2.0).round() as i32;
    let y = (p.cy - h / 2.0).round() as i32;
    CardBox {
        x,
        y,
        w: bbox_w,
        h: pic_h,
        skew,
    }
}

/// The look the static layout gives a card `d` slots out — what every card
/// settles back to, and what the picker shows with motion off.
pub fn static_look(p: &Picker, d: f32) -> Look {
    let (h, w, _) = p.size_at(d);
    let bbox = card_box(p, d, w as f32, h as f32).rect();
    Look {
        w: w as f32,
        h: h as f32,
        opacity: fade_at(d, bbox, p.card),
        pan: pan_at(d),
    }
}

/// The seven cards on the stage: each one's picture index and its distance
/// from the selected slot (in slots, -3.5..=3.5).
fn window(scroll: f32) -> [(isize, f32); SLOTS] {
    let base = scroll.round() as isize;
    let mut out = [(0isize, 0.0f32); SLOTS];
    for (k, slot) in out.iter_mut().enumerate() {
        let index = base + k as isize - SLOTS as isize / 2;
        *slot = (index, index as f32 - scroll);
    }
    out
}

/// The cards to draw on the stage for `count` wallpapers at `scroll`:
/// `(distance, picture index, window index)`. A folder of two or more pictures
/// draws every one of the seven window copies, so a small folder's wrapped
/// copies slide continuously across each other instead of one copy swapping
/// sides at the midpoint. Only a single-picture folder (where seven copies
/// would fill the stage with the same picture) keeps just the copy nearest
/// the centre.
fn stage_slots(count: usize, scroll: f32) -> Vec<(f32, usize, isize)> {
    if count == 0 {
        return Vec::new();
    }
    let all: Vec<(f32, usize, isize)> = window(scroll)
        .into_iter()
        .map(|(index, d)| (d, index.rem_euclid(count as isize) as usize, index))
        .collect();
    if count > 1 {
        return all;
    }
    all.into_iter()
        .min_by(|a, b| a.0.abs().total_cmp(&b.0.abs()))
        .into_iter()
        .collect()
}

/// One card's followed values. Each eases towards the target the static
/// layout gives the card it currently shows, so a card grows into its size as
/// it nears the centre instead of jumping between sizes when the ring rolls.
#[derive(Clone, Copy, Debug)]
struct Card {
    /// The picture this entry follows. The ring hands an entry to the next
    /// picture when it rolls; the entry keeps its current look and velocity
    /// and retargets its springs (the pan's sign crosses while off-stage).
    index: isize,
    w: Anim,
    h: Anim,
    opacity: Anim,
    pan: Anim,
}

impl Card {
    fn new() -> Self {
        let s = theme::MOTION_STANDARD;
        // A fiftieth of a pixel (and half a pixel a second) is invisible, and
        // lets the loop sleep.
        let px = Anim::spring(0.0, s.k, s.zeta)
            .with_eps(0.02)
            .with_vel_eps(0.5);
        let unit = Anim::spring(0.0, s.k, s.zeta).with_vel_eps(0.005);
        Self {
            // No picture is at `isize::MIN`, so a fresh entry snaps on its
            // first advance.
            index: isize::MIN,
            w: px,
            h: px,
            opacity: unit,
            pan: unit,
        }
    }

    fn place(&mut self, index: isize, look: Look) {
        self.index = index;
        self.w.set(look.w);
        self.h.set(look.h);
        self.opacity.set(look.opacity);
        self.pan.set(look.pan);
    }

    fn look(&self) -> Look {
        Look {
            w: self.w.value(),
            h: self.h.value(),
            opacity: self.opacity.value(),
            pan: self.pan.value(),
        }
    }

    fn is_active(&self) -> bool {
        self.w.is_active() || self.h.is_active() || self.opacity.is_active() || self.pan.is_active()
    }
}

/// The followed values of the cards on the stage.
///
/// The stage shows seven *consecutive* picture indices, and seven consecutive
/// integers have seven distinct residues modulo seven, so one entry per
/// residue follows exactly one picture for as long as it is on the stage: an
/// entry never changes hands while its card is visible. When the ring rolls,
/// the picture leaving at `-3` and the one arriving at `+3` share a residue
/// (both at |d| = 3.5, where the look is the same apart from the pan's sign),
/// and the entry keeps its look and velocity while the springs retarget.
///
/// A fixed array, stepped in place: no per-frame allocation.
#[derive(Clone, Copy, Debug)]
pub struct Carousel {
    cards: [Card; SLOTS],
}

impl Default for Carousel {
    fn default() -> Self {
        Self {
            cards: [Card::new(); SLOTS],
        }
    }
}

impl Carousel {
    fn entry(index: isize) -> usize {
        index.rem_euclid(SLOTS as isize) as usize
    }

    /// The look picture `index` has been followed to.
    pub fn look(&self, index: isize) -> Look {
        self.cards[Self::entry(index)].look()
    }

    /// The copy of picture `picture` (modulo `count`) that is currently one
    /// of the seven cards on the stage, with the look it has been followed
    /// to, if its entry has not been handed over to another picture. The
    /// apply fill starts from this exact card.
    pub fn live_on_stage(
        &self,
        picture: isize,
        count: usize,
        scroll: f32,
        preferred: isize,
    ) -> Option<(isize, Look)> {
        if count == 0 {
            return None;
        }
        let mut best: Option<(f32, isize, Look)> = None;
        for (index, d) in window(scroll) {
            if index.rem_euclid(count as isize) != picture.rem_euclid(count as isize) {
                continue;
            }
            let c = &self.cards[Self::entry(index)];
            if c.index != index {
                continue;
            }
            // A click identifies a particular wrapped copy. Enter targets
            // the destination slot; fall back to the nearest copy if absent.
            if index == preferred {
                return Some((index, c.look()));
            }
            if best.is_none_or(|(ad, _, _)| d.abs() < ad) {
                best = Some((d.abs(), index, c.look()));
            }
        }
        best.map(|(_, index, look)| (index, look))
    }

    /// Snap every card to the static layout at `scroll`: the picker opened
    /// and must show the unchanged look on its first frame.
    pub fn snap(&mut self, p: &Picker, scroll: f32) {
        for (index, d) in window(scroll) {
            let look = static_look(p, d);
            self.cards[Self::entry(index)].place(index, look);
        }
    }

    /// Follow the layout at `scroll` for `dt`. Returns true while any card
    /// changed this frame — including a card that has just landed on its
    /// target: the frame that settles must be painted, or the surface keeps
    /// the last half-settled frame (a sub-pixel offset can be the rounding of
    /// a card's top edge by one pixel).
    pub fn advance(&mut self, p: &Picker, scroll: f32, dt: f32, motion: bool) -> bool {
        let mut moved = false;
        for (index, d) in window(scroll) {
            let (h, w, _) = p.size_at(d);
            let c = &mut self.cards[Self::entry(index)];
            let before = c.look();
            if c.index != index {
                // The ring rolled: this entry hands over from the picture
                // leaving at one edge (|d| = 3.5) to the one arriving at the
                // other. Both ends have the same size and fade; keeping the
                // current look and velocity and retargeting the springs lets
                // the pan sign cross while the card is still off-stage instead
                // of snapping the entry's values. A fresh entry (or any jump
                // that is not a one-slot ring roll) is placed outright.
                if c.index != isize::MIN && (c.index - index).abs() == SLOTS as isize {
                    c.index = index;
                } else {
                    c.place(index, static_look(p, d));
                }
            }
            if motion {
                c.w.to(w as f32);
                c.h.to(h as f32);
                c.w.step(dt);
                c.h.step(dt);
            } else {
                c.w.set(w as f32);
                c.h.set(h as f32);
            }
            // The fade follows the card's own rect: one still growing fades
            // like the card it shows now.
            let bbox = card_box(p, d, c.w.value(), c.h.value()).rect();
            let fade = fade_at(d, bbox, p.card);
            if motion {
                c.opacity.to(fade);
                c.pan.to(pan_at(d));
                c.opacity.step(dt);
                c.pan.step(dt);
                // `moved` is decided by the values at the end of the frame.
            } else {
                c.opacity.set(fade);
                c.pan.set(pan_at(d));
            }
            moved |= c.look() != before;
        }
        moved
    }

    /// Whether any card is still moving (the frame loop must keep going).
    pub fn is_active(&self) -> bool {
        self.cards.iter().any(Card::is_active)
    }
}

/// The picker's full-bleed scrim: the output, edge to edge, at
/// [`config::PICKER_SCRIM`] over `ink`. It doubles as the click-outside
/// backdrop, so a click anywhere off the card closes the picker. `share`
/// scales its alpha: the fill fades it out as the card covers the screen.
pub fn scrim(sw: u32, sh: u32, ink: Rgba, share: f32) -> Item {
    Item::Rect {
        rect: Rect::new(0, 0, sw, sh),
        style: scene::Style::default().bg(config::alpha(
            ink,
            config::PICKER_SCRIM * share.clamp(0.0, 1.0),
        )),
        tag: Some(Target::ClosePanel),
    }
}

/// The carousel's cover zoom: the extra 12% that leaves pixels for the pan.
pub const CARD_ZOOM: f32 = 1.12;

/// One frame of the picker's fill (T30): the chosen picture growing from its
/// card to the whole output while the chrome and the scrim leave.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Fill {
    /// The picture's box, the skew's overhang included — the carousel's own
    /// box at `t = 0`, so the first frame is the card exactly as it was.
    pub rect: Rect,
    /// The parallelogram's top-edge shift, 0 at the end.
    pub skew: f32,
    /// The cover zoom: the card's [`CARD_ZOOM`] settles to the exact cover,
    /// so the last frame is the wallpaper layer's own picture to the pixel.
    pub zoom: f32,
    /// The parallax pan the card had when Enter was pressed, easing to 0
    /// (the layer's own unshifted cover) by the end.
    pub pan: f32,
    /// The card's opacity when Enter was pressed, rising to fully opaque as it
    /// becomes the wallpaper.
    pub opacity: f32,
    /// The frame's border width at the start (the card's own 6 px for the
    /// selected one, 4 px for a neighbour, scaled by the entrance transform).
    pub border: f32,
    /// The soft-shadow strength of the card this fill grew from.
    pub depth: f32,
    /// The soft-shadow scale (already multiplied by the entrance transform).
    pub shadow_unit: f32,
    /// 1 at the start, 0 after the first third: the card panel, its frame,
    /// the header and footer, the name and the other cards.
    pub chrome: f32,
    /// The scrim's share of its usual alpha.
    pub scrim: f32,
}

/// Where the chosen card actually is on screen when Enter is pressed: its
/// box, slant, pan, opacity, frame width and shadow at that instant,
/// including the picker's entrance scale/fade when it is still opening.
/// Capturing this instead of assuming the settled centre card is what makes
/// an apply mid-motion or mid-entrance start without a jump.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FillStart {
    pub rect: Rect,
    pub skew: f32,
    pub pan: f32,
    pub opacity: f32,
    pub border: f32,
    pub depth: f32,
    pub shadow_unit: f32,
}

/// Transform a card's box into its rendered geometry under `entrance`,
/// matching `build`'s two `scale_items_about` passes (including their
/// rounding) and scaling the slant, frame border and shadow with it.
#[allow(clippy::too_many_arguments)]
fn entered_start(
    p: &Picker,
    bbox: Rect,
    skew: f32,
    pan: f32,
    opacity: f32,
    a: f32,
    raw: f32,
) -> FillStart {
    let e = Entrance::at(raw, a);
    let ox = p.card.x as f32 + p.card.w as f32 / 2.0;
    let oy = p.card.y as f32 + p.card.h as f32 / 2.0;
    let cx = bbox.x as f32 + bbox.w as f32 / 2.0;
    let cy = bbox.y as f32 + bbox.h as f32 / 2.0;
    let rect = scale_rect_about(scale_rect_about(bbox, e.sc, ox, oy), e.local, cx, cy);
    let total = e.scale();
    FillStart {
        rect,
        skew: skew * total,
        pan,
        opacity: opacity.clamp(0.0, 1.0) * e.alpha,
        border: (if a < 0.5 { 6.0 } else { 4.0 }) * total,
        depth: (1.0 - 0.16 * a).clamp(0.35, 1.0),
        shadow_unit: shadow_unit(p) * total,
    }
}

/// The start of a fill for picture `index` when the camera is at `scroll`
/// and `live` is the look the stage followed that card to, with no entrance
/// transform (the picker is fully open). A card that is not on the stage (or
/// would be clipped at the window edge) falls back to the settled centre
/// card, which is what the picker shows when it is at rest on the selection.
pub fn fill_start(p: &Picker, index: isize, scroll: f32, live: Option<Look>) -> FillStart {
    fill_start_entered(p, index, scroll, live, 1.0)
}

/// The same, for a picker whose entrance/exit tween is at `raw` (0..1):
/// the fill starts from the card as it is actually drawn at that moment.
pub fn fill_start_entered(
    p: &Picker,
    index: isize,
    scroll: f32,
    live: Option<Look>,
    raw: f32,
) -> FillStart {
    if let Some(look) = live {
        let d = index as f32 - scroll;
        let a = d.abs();
        let box_ = card_box(p, d, look.w, look.h);
        if box_.x >= 0 && box_.y >= 0 {
            let bbox = box_.rect();
            if bbox.x >= p.card.x
                && bbox.y >= p.card.y
                && bbox.right() <= p.card.right()
                && bbox.bottom() <= p.card.bottom()
            {
                return entered_start(
                    p,
                    bbox,
                    box_.skew.max(0) as f32,
                    look.pan,
                    look.opacity,
                    a,
                    raw,
                );
            }
        }
    }
    let (h, w, skew) = p.size_at(0.0);
    entered_start(
        p,
        card_box(p, 0.0, w as f32, h as f32).rect(),
        skew.max(0) as f32,
        0.0,
        1.0,
        0.0,
        raw,
    )
}

/// The pure grow from a captured start to the whole output. The rect keeps
/// the picture's cover mapping at every step (no stretch, no letterbox); the
/// skew, pan and zoom ease to the layer's exact cover, so the last frame is
/// the wallpaper layer's own picture to the pixel.
pub fn fill_between(p: &Picker, start: FillStart, t: f32) -> Fill {
    let t = t.clamp(0.0, 1.0);
    let to = Rect::new(0, 0, p.sw, p.sh);
    Fill {
        rect: lerp_rect(start.rect, to, t),
        skew: start.skew * (1.0 - t),
        zoom: CARD_ZOOM + (1.0 - CARD_ZOOM) * t,
        pan: start.pan * (1.0 - t),
        opacity: start.opacity + (1.0 - start.opacity) * t,
        border: start.border,
        depth: start.depth,
        shadow_unit: start.shadow_unit,
        chrome: (1.0 - t * 3.0).clamp(0.0, 1.0),
        scrim: 1.0 - t,
    }
}

/// The pure grow from the settled selected card: `t` 0..1.
pub fn fill_at(p: &Picker, t: f32) -> Fill {
    fill_between(p, fill_start(p, 0, 0.0, None), t)
}

fn lerp_rect(a: Rect, b: Rect, t: f32) -> Rect {
    let l = |x: u32, y: u32| (x as f32 + (y as f32 - x as f32) * t).round().max(0.0) as u32;
    Rect::new(l(a.x, b.x), l(a.y, b.y), l(a.w, b.w), l(a.h, b.h))
}

pub fn build(app: &AppState, out_idx: usize) -> Option<PanelScene> {
    let out = app.outs.get(out_idx)?;
    let p = layout(out.screen_w, out.screen_h);
    let (sw, sh) = (p.sw, p.sh);
    let tk = theme::t();
    let card = p.card;
    let pad = p.pad;
    let inner = p.inner;
    // The fill (T30) only ever runs on the picker's own output.
    let fill = app.picker_fill.as_ref().filter(|f| f.out == out_idx);
    let geom = fill.map(|f| fill_between(&p, f.start, f.seq.t()));
    // The picker's open/exit transform: the chrome scales about the card, the
    // cards are staggered by their distance from the selection, and the scrim
    // only fades (never shrinks, which would leave an unpainted border). It
    // keeps applying while a fill runs, so an apply during the opening (or a
    // reopen) fade never snaps the surrounding cards or chrome; the fill's
    // own start already carries the chosen card's entrance transform.
    let rest = config::motion_on();
    let raw = app.panel_t.value();
    let t = raw.clamp(0.0, 1.0);
    let sc = 0.94 + 0.06 * raw.clamp(0.0, 1.15);

    let mut items: Vec<Item> = Vec::new();
    // Full-bleed scrim under the picker: the real wallpaper layer is behind
    // the output, so the picker only dims it — the card stays the brightest
    // thing on screen, and the desktop's detail is no longer legible. It is
    // also the click-outside backdrop that closes the picker.
    let scrim_share = geom.map_or(1.0, |f| f.scrim) * if rest { t } else { 1.0 };
    items.push(scrim(sw, sh, tk.scrim, scrim_share));
    let chrome_from = items.len();
    // The large window uses the same tonal panel surface as every other
    // panel: no outline around the card, the low container separates it.
    items.push(Item::Rect {
        rect: card,
        style: scene::Style::default()
            .bg(config::alpha(tk.surface_container_low, 0.97))
            .radius(theme::SHAPE_LG),
        tag: Some(Target::PanelBody),
    });

    let count = app.model.wallpapers.len();
    if count == 0 {
        put_text(
            &mut items,
            app,
            "No wallpapers in this folder",
            Rect::new(inner.x, card.y + card.h / 2, inner.w, 30),
            theme::TYPE_TITLE_MEDIUM,
            theme::TRACK_TITLE,
            tk.on_surface_variant,
            Family::Sans,
            HAlign::Center,
        );
        let mut hits = Vec::new();
        for it in &items {
            if let Some((rect, target)) = tagged(it) {
                hits.push(Hit {
                    rect,
                    target: target.clone(),
                });
            }
        }
        return Some(PanelScene { items, hits });
    }
    let sel = app.model.wall_sel.min(count - 1);
    let current_name = app
        .wall
        .current_for(&out.name)
        .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
        .unwrap_or_else(|| "—".into());

    put_text(
        &mut items,
        app,
        "Wallpapers",
        Rect::new(inner.x, card.y + 26, inner.w.saturating_sub(180), 30),
        theme::TYPE_TITLE_LARGE,
        theme::TRACK_TITLE,
        tk.on_surface,
        Family::Sans,
        HAlign::Left,
    );
    put_text(
        &mut items,
        app,
        &format!("{} / {count}", sel + 1),
        Rect::new(inner.right().saturating_sub(180), card.y + 26, 180, 30),
        theme::TYPE_LABEL_SMALL,
        theme::TRACK_LABEL,
        tk.on_surface_variant,
        Family::Mono,
        HAlign::Right,
    );
    put_text(
        &mut items,
        app,
        &fit(
            &current_name,
            inner.w.saturating_sub(360),
            theme::TYPE_LABEL_SMALL,
            Family::Mono,
            app,
        ),
        Rect::new(inner.x, card.y + 54, inner.w.saturating_sub(360), 20),
        theme::TYPE_LABEL_SMALL,
        theme::TRACK_LABEL,
        tk.on_surface_variant,
        Family::Mono,
        HAlign::Left,
    );
    put_text(
        &mut items,
        app,
        "Scroll or ← → to browse · Enter to apply · Esc to close",
        Rect::new(inner.x, card.y + 54, inner.w, 20),
        theme::TYPE_BODY_SMALL,
        theme::TRACK_BODY,
        tk.on_surface_variant,
        Family::Sans,
        HAlign::Right,
    );
    let chrome_end = items.len();

    // ---------------------------------------------------------- carousel --
    let scroll = app.wall_scroll.value();
    let motion = config::motion_on();
    let shadow_unit = shadow_unit(&p);
    // Tall, slim, slightly slanted panels: the wallpaper fills the height
    // and the mask cuts its sides.
    let mut slots = stage_slots(count, scroll);
    // Far cards first; the selected one lands on top.
    slots.sort_by(|a, b| b.0.abs().total_cmp(&a.0.abs()));

    for (d, i, index) in slots {
        // The fill draws the chosen card itself, last and full-size; other
        // copies of the same picture (a small folder wraps them) stay and
        // fade with the chrome.
        if fill.is_some_and(|fl| fl.window_index == Some(index)) {
            continue;
        }
        let Some(px) = app.wall_thumbs.get(&app.model.wallpapers[i]).cloned() else {
            continue;
        };
        let a = d.abs();
        // Each card shows the size, fade and pan it has been followed to; at
        // rest those are exactly the static layout's values.
        let look = if motion {
            app.wall_cards.look(index)
        } else {
            static_look(&p, d)
        };
        let box_ = card_box(&p, d, look.w, look.h);
        if box_.x < 0 || box_.y < 0 {
            continue;
        }
        let bbox = box_.rect();
        // Shapes have no clip of their own: a panel half outside the card
        // would paint its white frame onto the desktop. Keep complete panels
        // only; the side fade below takes the outermost ones to zero.
        if bbox.x < card.x
            || bbox.y < card.y
            || bbox.right() > card.right()
            || bbox.bottom() > card.bottom()
        {
            continue;
        }
        // On the way in the centre card leads and outer cards follow; on the
        // way out outer cards leave first. At rest this is exactly 1.
        let entrance = if rest {
            Entrance::at(raw, a)
        } else {
            Entrance::NONE
        };
        let opacity = look.opacity;
        if opacity * entrance.alpha <= 0.01 {
            continue;
        }
        let border = if a < 0.5 { 6.0 } else { 4.0 };
        // The parallelogram frame is the theme's ink at the old white alpha;
        // pure white would blind a light-accent theme.
        let frame = config::alpha(tk.on_surface, opacity * 235.0 / 255.0);
        // Frame behind the picture.
        let (bx, by) = (bbox.x as f32, bbox.y as f32);
        let (bw, bh) = (box_.pic_w() as f32, bbox.h as f32);
        let (sk, b) = (box_.skew as f32, border);
        let mut ci: Vec<Item> = Vec::new();
        let depth = (1.0 - 0.16 * a).clamp(0.35, 1.0);
        push_shadow(
            &mut ci,
            card,
            bx,
            by,
            bw,
            bh,
            sk,
            opacity,
            depth,
            shadow_unit,
        );
        ci.push(Item::Shape {
            points: Arc::new(vec![
                (bx - b, by + bh + b),
                (bx + bw + b, by + bh + b),
                (bx + sk + bw + b, by - b),
                (bx + sk - b, by - b),
            ]),
            color: frame,
            tag: None,
        });
        let clip = Rect::intersect(bbox, card);
        ci.push(Item::Image {
            rect: bbox,
            radius: 0.0,
            src: px,
            clip: Some(clip),
            pan: look.pan,
            skew: sk,
            zoom: CARD_ZOOM,
            opacity,
            tag: None,
        });
        if rest {
            let ox = card.x as f32 + card.w as f32 / 2.0;
            let oy = card.y as f32 + card.h as f32 / 2.0;
            scene::scale_items_about(&mut ci, entrance.sc, ox, oy);
            let cx = bbox.x as f32 + bbox.w as f32 / 2.0;
            let cy = bbox.y as f32 + bbox.h as f32 / 2.0;
            scene::scale_items_about(&mut ci, entrance.local, cx, cy);
            if entrance.alpha < 1.0 {
                scene::fade_items(&mut ci, entrance.alpha);
            }
        }
        // Use the image itself after both entrance transforms, so its hit
        // mask has the same rounded bounds and scaled slant as the pixels.
        if let Some(Item::Image { tag, skew, .. }) = ci.last_mut() {
            *tag = Some(Target::WallPick(i, index, skew.to_bits()));
        }
        items.extend(ci);
    }

    let tail_from = items.len();
    let name = app
        .model
        .wallpapers
        .get(sel)
        .map(|p| file_name(p))
        .unwrap_or_default();
    let name_y = p.name_y();
    put_text(
        &mut items,
        app,
        &fit(
            &name,
            card.w.saturating_sub(pad * 2),
            config::FONT_SIZE,
            Family::Sans,
            app,
        ),
        Rect::new(card.x + pad, name_y, card.w.saturating_sub(pad * 2), 22),
        theme::TYPE_TITLE_MEDIUM,
        theme::TRACK_TITLE,
        tk.on_surface,
        Family::Sans,
        HAlign::Center,
    );

    // ------------------------------------------------------------ footer --
    let auto = if app.wall.auto {
        "Auto · on"
    } else {
        "Auto · off"
    };
    let shuffle = if app.wall.shuffle {
        "Shuffle · on"
    } else {
        "Shuffle · off"
    };
    let interval = format!("Interval · {} min", app.wall.minutes);
    let row = Row::new()
        .gap(theme::SPACE_SM)
        .child(components::toggle_button(
            auto,
            app.wall.auto,
            Target::WallAuto,
            app.panel_feedback(&Target::WallAuto),
        ))
        .child(components::toggle_button(
            &interval,
            false,
            Target::WallInterval,
            app.panel_feedback(&Target::WallInterval),
        ))
        .child(components::toggle_button(
            shuffle,
            app.wall.shuffle,
            Target::WallShuffle,
            app.panel_feedback(&Target::WallShuffle),
        ))
        .spacer()
        .child({
            let label_w = |text: &str| {
                app.fonts
                    .measure(Family::Sans, text, theme::TYPE_TITLE_MEDIUM, 0.0)
                    + 32
            };
            let buttons = label_w(auto) + label_w(&interval) + label_w(shuffle) + 16;
            let text = "Wheel or arrows move the carousel";
            let avail = card.w.saturating_sub(pad * 2 + buttons);
            TextNode::new(fit(text, avail, theme::TYPE_BODY_SMALL, Family::Sans, app))
                .size(theme::TYPE_BODY_SMALL)
                .tracking(theme::TRACK_BODY)
                .family(Family::Sans)
                .color(tk.on_surface_variant)
        });
    let footer_y = p.footer_y();
    let row: Node = row.into();
    items.extend(scene::layout(
        &row,
        Rect::new(card.x + pad, footer_y, card.w.saturating_sub(pad * 2), 40),
        &app.fonts,
    ));
    let tail_end = items.len();

    // -------------------------------------------------------------- fill --
    // The chosen picture grows out of its card to the whole output: the card
    // panel and everything around it have faded by the first third, and the
    // picture is drawn last and full-size, so its last frame is exactly the
    // wallpaper layer's picture underneath it.
    if let (Some(fl), Some(f)) = (fill, geom) {
        scene::fade_items(&mut items[1..], f.chrome);
        // The layer's own decode of the chosen picture is the source: at full
        // size those are the layer's pixels, and the same (unzoomed) cover
        // window makes the hand-over invisible. The 3:5 thumbnail only stands
        // in on the first frame, before the decode arrives.
        let src = app
            .picker_picture(out_idx, &fl.path)
            .or_else(|| app.wall_thumbs.get(&fl.path).cloned());
        if let Some(px) = src {
            let (bx, by) = (f.rect.x as f32, f.rect.y as f32);
            // The frame hugs the picture, not the skew's overhang.
            let bw = f.rect.w as f32 - f.skew;
            let bh = f.rect.h as f32;
            let b = f.border;
            // The chosen card's own shadow continues under the growing
            // picture and fades out with the rest of the chrome, so the first
            // fill frame is the card exactly as it was (shadow included).
            let shadow_opacity = f.opacity * f.chrome;
            if shadow_opacity > 0.005 {
                push_shadow(
                    &mut items,
                    card,
                    bx,
                    by,
                    bw,
                    bh,
                    f.skew,
                    shadow_opacity,
                    f.depth,
                    f.shadow_unit,
                );
            }
            items.push(Item::Shape {
                points: Arc::new(vec![
                    (bx - b, by + bh + b),
                    (bx + bw + b, by + bh + b),
                    (bx + f.skew + bw + b, by - b),
                    (bx + f.skew - b, by - b),
                ]),
                color: config::alpha(tk.on_surface, f.chrome * f.opacity * 235.0 / 255.0),
                tag: None,
            });
            items.push(Item::Image {
                rect: f.rect,
                radius: 0.0,
                src: px,
                // A clip keeps the picture on the cover path, where the zoom
                // is honoured; the rect is its own clip, so it masks nothing.
                clip: Some(f.rect),
                pan: f.pan,
                skew: f.skew,
                zoom: f.zoom,
                opacity: f.opacity,
                tag: None,
            });
        }
    }

    // The coordinated entrance/exit: the card panel, header, name and footer
    // scale/fade together while the carousel cards already took their radial
    // stagger above. The scrim only faded in place.
    if rest {
        let ox = card.x as f32 + card.w as f32 / 2.0;
        let oy = card.y as f32 + card.h as f32 / 2.0;
        for (a, b) in [(chrome_from, chrome_end), (tail_from, tail_end)] {
            if a < b {
                scene::scale_items_about(&mut items[a..b], sc, ox, oy);
                scene::fade_items(&mut items[a..b], t);
            }
        }
    }

    let mut hits: Vec<Hit> = Vec::new();
    for it in &items {
        if let Some((rect, target)) = tagged(it) {
            hits.push(Hit {
                rect,
                target: target.clone(),
            });
        }
    }
    // While the fill runs the only thing a click can do is stop it: the
    // chrome's buttons are fading and the picture is not a target.
    if fill.is_some() {
        hits.retain(|h| matches!(h.target, Target::ClosePanel));
    }
    Some(PanelScene { items, hits })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The look the carousel had before it moved on springs: the size, place,
    /// fade and pan are pure functions of the distance from the centre.
    fn old_layout(p: &Picker, d: f32) -> (Rect, f32, f32, i32) {
        let a = d.abs();
        let (h, w, skew) = p.size_at(d);
        let bbox_w = w + skew as u32;
        let centre = p.cx + offset(d, p.step);
        let x = (centre - bbox_w as f32 / 2.0).round() as i32;
        let y = (p.cy - h as f32 / 2.0).round() as i32;
        let bbox = Rect::new(x as u32, y as u32, bbox_w, h);
        let opacity = (1.0 - 0.28 * a).clamp(0.0, 1.0) * side_fade(bbox, p.card);
        (bbox, opacity, (d * 0.7).clamp(-1.0, 1.0), skew)
    }

    fn assert_is_the_old_look(p: &Picker, c: &Carousel, d: f32, index: isize) {
        let (bbox, opacity, pan, skew) = old_layout(p, d);
        let look = c.look(index);
        let placed = card_box(p, d, look.w, look.h).rect();
        assert_eq!(placed, bbox, "rect at d = {d}");
        assert_eq!(card_box(p, d, look.w, look.h).skew, skew, "skew at d = {d}");
        assert_eq!(look.opacity, opacity, "opacity at d = {d}");
        assert_eq!(look.pan, pan, "pan at d = {d}");
    }

    #[test]
    fn the_fill_grows_the_card_to_the_whole_output() {
        let p = layout(2560, 1440);
        let (h, w, skew) = p.size_at(0.0);
        let start = card_box(&p, 0.0, w as f32, h as f32).rect();
        let f0 = fill_at(&p, 0.0);
        assert_eq!(f0.rect, start, "frame zero is the card the user sees");
        assert_eq!(f0.skew, skew as f32);
        assert_eq!(f0.zoom, CARD_ZOOM, "the carousel's cover, unchanged");
        assert_eq!((f0.chrome, f0.scrim), (1.0, 1.0));
        let half = fill_at(&p, 0.5);
        assert!(half.rect.x < start.x && half.rect.y < start.y);
        assert!(half.rect.right() > start.right() && half.rect.bottom() > start.bottom());
        assert!(
            half.rect.w < p.sw && half.rect.h < p.sh,
            "half-way the card is still inside the output"
        );
        assert!(half.skew < f0.skew && half.skew > 0.0, "the slant leaves");
        let end = fill_at(&p, 1.0);
        assert_eq!(
            end.rect,
            Rect::new(0, 0, p.sw, p.sh),
            "the output, edge to edge"
        );
        assert_eq!(end.skew, 0.0, "no parallelogram left to mask");
        assert_eq!(end.zoom, 1.0, "the exact cover: the layer's own pixels");
        assert_eq!((end.chrome, end.scrim), (0.0, 0.0), "picture only");
    }

    /// `blit_cover`'s source window at zoom 1, as a reference: the `min` of
    /// the two ratios, so the window fills the destination and is cropped
    /// inside the source.
    fn cover_window(sw: u32, sh: u32, dw: u32, dh: u32) -> (f32, f32) {
        let k = (sw as f32 / dw as f32).min(sh as f32 / dh as f32);
        (dw as f32 * k, dh as f32 * k)
    }

    #[test]
    fn the_fill_ends_on_the_layers_own_picture_with_no_bars() {
        let p = layout(1920, 1080);
        let end = fill_at(&p, 1.0);
        assert_eq!((end.rect.w, end.rect.h), (p.sw, p.sh));
        // The layer decodes the picture at the output's size: at zoom 1 the
        // window is that whole buffer, so the card's last frame is the same
        // pixels the layer paints.
        assert_eq!(
            cover_window(3840, 2160, end.rect.w, end.rect.h),
            (3840.0, 2160.0)
        );
        // Whatever the picture's aspect, the window is inside the source and
        // maps onto the whole output without distortion: cover, never
        // letterbox and never stretch.
        for (sw, sh) in [(4000u32, 2000u32), (2000, 4000), (1000, 1000)] {
            let (w, h) = cover_window(sw, sh, end.rect.w, end.rect.h);
            assert!(
                w <= sw as f32 + 0.5 && h <= sh as f32 + 0.5,
                "{sw}x{sh}: the window {w}x{h} runs past the source"
            );
            let (sx, sy) = (end.rect.w as f32 / w, end.rect.h as f32 / h);
            assert!((sx - sy).abs() < 1e-4, "{sw}x{sh}: distorted");
        }
    }

    #[test]
    fn the_chrome_is_gone_after_the_first_third_of_the_fill() {
        let p = layout(2560, 1440);
        assert_eq!(fill_at(&p, 1.0 / 3.0).chrome, 0.0);
        assert!(fill_at(&p, 0.2).chrome > 0.0);
        assert!(fill_at(&p, 0.5).scrim > 0.0, "the scrim goes with the move");
    }

    #[test]
    fn the_camera_settles_on_the_slot_quickly_and_exactly() {
        let p = layout(2560, 1440);
        let mut cam = camera();
        cam.to(1.0);
        let mut t = 0.0;
        let mut peak = 0.0f32;
        while cam.is_active() && t < 5.0 {
            cam.step(1.0 / 60.0);
            t += 1.0 / 60.0;
            peak = peak.max(cam.value());
        }
        assert!(!cam.is_active(), "the camera comes to rest");
        assert_eq!(cam.value(), 1.0, "it rests exactly on the slot");
        assert!(t <= 0.6, "a step settles within 0.6 s, took {t}s");
        assert!(
            (peak - 1.0) * p.step <= 2.0,
            "overshoot stays under a couple of pixels: {} slots",
            peak - 1.0
        );
    }

    #[test]
    fn a_step_mid_settle_keeps_its_speed_and_direction() {
        let mut cam = camera();
        cam.to(1.0);
        for _ in 0..10 {
            cam.step(1.0 / 60.0);
        }
        let before = cam.value();
        let speed = cam.velocity();
        assert!(speed > 1.0, "it is already moving: {speed} slots/s");
        // A second wheel step while the first is still settling.
        cam.to(2.0);
        assert_eq!(cam.value(), before, "a retarget never jumps");
        assert_eq!(cam.velocity(), speed, "the speed is carried over");
        let mut last = before;
        for _ in 0..120 {
            cam.step(1.0 / 60.0);
            assert!(
                cam.value() >= last - 1e-6,
                "no reverse blip: {} after {}",
                cam.value(),
                last
            );
            last = cam.value();
        }
        assert!(!cam.is_active(), "and it settles");
        assert_eq!(cam.value(), 2.0, "on the slot it was sent to");
    }

    #[test]
    fn the_scrim_covers_the_whole_output_with_the_config_alpha() {
        // The scene is in logical pixels and the surface's buffer is those
        // times the output scale, so an output-sized rect is edge to edge at
        // every scale.
        for (sw, sh) in [(2560, 1440), (1280, 720), (640, 360), (1920, 1080)] {
            let item = scrim(sw, sh, [0, 0, 0, 255], 1.0);
            let Item::Rect { rect, style, tag } = item else {
                panic!("the scrim is a rect");
            };
            assert_eq!(rect, Rect::new(0, 0, sw, sh), "at {sw}x{sh}");
            assert_eq!(
                tag,
                Some(Target::ClosePanel),
                "the scrim is the click-outside backdrop"
            );
            let bg = style.bg.expect("the scrim paints");
            assert_eq!(
                bg[3],
                (config::PICKER_SCRIM * 255.0).round() as u8,
                "its alpha is the config value"
            );
            assert_eq!(&bg[..3], &[0, 0, 0], "black over the wallpaper");
        }
    }

    #[test]
    fn a_snapped_carousel_is_the_old_static_layout() {
        for (sw, sh) in [(2560, 1440), (640, 360), (1280, 750)] {
            let p = layout(sw, sh);
            let mut c = Carousel::default();
            for scroll in [0.0, 7.0] {
                c.snap(&p, scroll);
                let base = scroll as isize;
                for index in base - 3..=base + 3 {
                    assert_is_the_old_look(&p, &c, index as f32 - scroll, index);
                }
            }
        }
    }

    #[test]
    fn a_wheel_run_settles_back_onto_the_static_layout() {
        let p = layout(2560, 1440);
        let mut cam = camera();
        let mut c = Carousel::default();
        c.snap(&p, 0.0);
        // Four steps, each a few frames after the last: the camera keeps its
        // speed, the cards keep following their own look.
        let mut frames = 0;
        for target in 1..=4 {
            for _ in 0..6 {
                cam.step(1.0 / 60.0);
                c.advance(&p, cam.value(), 1.0 / 60.0, true);
                frames += 1;
            }
            cam.to(target as f32);
        }
        loop {
            cam.step(1.0 / 60.0);
            let moved = c.advance(&p, cam.value(), 1.0 / 60.0, true);
            frames += 1;
            assert!(frames < 600, "the picker goes quiet");
            if !cam.is_active() && !moved {
                break;
            }
        }
        assert_eq!(cam.value(), 4.0, "the camera rests on its slot");
        assert!(!c.is_active());
        // Never at rest off-slot, and at rest exactly what the old layout
        // drew: each card is the picture it shows, at its distance.
        for index in 1..=7 {
            assert_is_the_old_look(&p, &c, index as f32 - 4.0, index);
        }
    }

    #[test]
    fn a_settled_picker_asks_for_no_more_frames() {
        // The app sleeps on `!cam.is_active() && !advance(...)`: once the
        // camera and every card are still, a frame must ask for nothing, so
        // the settling frame costs exactly one repaint and then the picker
        // idles.
        fn frame(cam: &mut Anim, c: &mut Carousel, p: &Picker) -> bool {
            let before = cam.value();
            let mut moved = cam.step(1.0 / 60.0);
            moved |= cam.value() != before;
            moved | c.advance(p, cam.value(), 1.0 / 60.0, true)
        }
        let p = layout(2560, 1440);
        let mut cam = camera();
        let mut c = Carousel::default();
        c.snap(&p, 0.0);
        cam.to(1.0);
        let mut frames = 0;
        while frame(&mut cam, &mut c, &p) {
            frames += 1;
            assert!(frames < 300, "the carousel settles");
        }
        assert!(!cam.is_active() && !c.is_active(), "nothing is left moving");
        assert!(
            !frame(&mut cam, &mut c, &p),
            "a settled picker asks for no further frames"
        );
        for index in -2..=2 {
            assert_is_the_old_look(&p, &c, index as f32 - 1.0, index);
        }
    }

    #[test]
    fn every_frame_that_changes_a_card_is_painted() {
        // A card that lands exactly on its target still changes on that
        // frame: if the frame isn't painted, the surface keeps the last
        // half-settled one, where a sub-pixel size offset can round a card's
        // top edge a whole pixel the other way (seen on a live output).
        let p = layout(2560, 1440);
        let mut cam = camera();
        let mut c = Carousel::default();
        c.snap(&p, 0.0);
        cam.to(1.0);
        let mut frames = 0;
        loop {
            cam.step(1.0 / 60.0);
            let before: Vec<Look> = (-3..=4).map(|i| c.look(i)).collect();
            let moved = c.advance(&p, cam.value(), 1.0 / 60.0, true);
            let after: Vec<Look> = (-3..=4).map(|i| c.look(i)).collect();
            frames += 1;
            assert!(frames < 300, "the carousel settles");
            if after != before {
                assert!(moved, "a frame that changed a card must be painted");
            }
            if !moved && !cam.is_active() {
                break;
            }
        }
        for index in -2..=2 {
            assert_is_the_old_look(&p, &c, index as f32 - 1.0, index);
        }
    }

    #[test]
    fn a_card_entering_the_stage_takes_over_without_a_jump() {
        let p = layout(2560, 1440);
        let mut c = Carousel::default();
        c.snap(&p, 0.0);
        // Just before the ring rolls at scroll 0.5, the picture leaving at -3
        // and the one arriving at +4 share the entry at residue 4 (both at
        // |d| = 3.5).
        for _ in 0..2 {
            c.advance(&p, 0.499, 1.0 / 60.0, true);
        }
        let before = c.look(-3);
        assert!(before.pan < -0.9, "the leaver pans left: {}", before.pan);
        // Roll one frame across the boundary. The entry changes hands
        // without snapping its values: the pan crosses over through the
        // spring while the card is still off-stage.
        c.advance(&p, 0.501, 1.0 / 60.0, true);
        let after = c.look(4);
        assert!(
            (after.pan - before.pan).abs() < 0.1,
            "the handover jumps the pan: {} -> {}",
            before.pan,
            after.pan
        );
        assert!(
            (after.w - before.w).abs() < 1.0 && (after.h - before.h).abs() < 1.0,
            "the handover jumps the size: {:?} -> {:?}",
            before,
            after
        );
        // Held at that scroll, the spring finishes retargeting to the
        // arriving picture's own look (pan positive, at the static layout).
        for _ in 0..120 {
            c.advance(&p, 0.501, 1.0 / 60.0, true);
        }
        assert_is_the_old_look(&p, &c, 4.0 - 0.501, 4);
        assert!(!c.is_active(), "the arriving card settles");
    }

    #[test]
    fn a_reversal_mid_flight_retargets_without_a_jump_and_settles() {
        let mut cam = camera();
        cam.to(2.0);
        for _ in 0..8 {
            cam.step(1.0 / 60.0);
        }
        let value = cam.value();
        let speed = cam.velocity();
        assert!(
            value > 0.1 && speed > 1.0,
            "it is under way: {value} @ {speed}"
        );
        // Reverse before the first step settles: the retarget keeps both the
        // position and the carried speed, so the next frames ease back
        // instead of teleporting or stopping dead.
        cam.to(-1.0);
        assert_eq!(cam.value(), value);
        assert_eq!(cam.velocity(), speed);
        let mut last = value;
        let mut frames = 0;
        while cam.is_active() && frames < 600 {
            cam.step(1.0 / 60.0);
            assert!(
                (cam.value() - last).abs() < 0.5,
                "a frame jumps {} slots after {}",
                (cam.value() - last).abs(),
                last
            );
            last = cam.value();
            frames += 1;
        }
        assert!(!cam.is_active(), "the reversed run settles");
        assert_eq!(cam.value(), -1.0, "on the new target");
    }

    #[test]
    fn the_entrance_stagger_leads_from_the_centre_and_ends_at_one() {
        for a in [0.0, 0.5, 1.0, 2.0, 3.5] {
            assert_eq!(stage_progress(0.0, a), 0.0);
            assert_eq!(stage_progress(1.0, a), 1.0);
            assert_eq!(stage_progress(2.0, a), 1.0, "overshoot is clamped");
        }
        let mid = 0.5;
        let centre = stage_progress(mid, 0.0);
        assert_eq!(centre, mid);
        let mut prev = centre;
        for a in [0.0, 0.5, 1.0, 2.0, 3.5] {
            let p = stage_progress(mid, a);
            assert!(p <= prev + 1e-6, "outer cards trail the centre");
            prev = p;
        }
        assert!(
            stage_progress(mid, 3.5) < mid - 0.1,
            "the far slots visibly lag at half way"
        );
        // Played backwards (the close fade), the same delay makes outer
        // cards reach zero first while the selected card lingers.
        assert!(stage_progress(0.2, 3.5) < stage_progress(0.2, 0.0));
    }

    #[test]
    fn a_small_folder_slides_every_wrapped_copy_across_the_midpoints() {
        // Two or more pictures draw all seven window copies, so a wrapped
        // copy never swaps sides or disappears at an equal-distance midpoint;
        // every surviving window index moves by exactly the scroll step.
        for count in 2usize..=SLOTS {
            let n = 400;
            let from = -1.5f32;
            let step = 3.0 / n as f32;
            let mut prev = stage_slots(count, from);
            assert_eq!(prev.len(), SLOTS);
            for k in 1..=n {
                let scroll = from + k as f32 * step;
                let cur = stage_slots(count, scroll);
                assert_eq!(cur.len(), SLOTS, "count {count} at {scroll}");
                for (d, _, index) in &cur {
                    if let Some((pd, _, _)) = prev.iter().find(|(_, _, pi)| pi == index) {
                        assert!(
                            (d - pd).abs() <= step + 1e-4,
                            "count {count}: window index {index} jumped {pd} -> {d} at scroll {scroll}"
                        );
                    }
                }
                // Every picture stays represented on the stage as well.
                for i in 0..count.min(SLOTS) {
                    assert!(
                        cur.iter().any(|(_, si, _)| *si == i),
                        "count {count}: picture {i} vanished at scroll {scroll}"
                    );
                }
                prev = cur;
            }
        }
        // A single picture has only one card, at the centre.
        let one = stage_slots(1, 0.0);
        assert_eq!(one.len(), 1);
        assert_eq!(one[0].1, 0);
        assert_eq!(one[0].0, 0.0);
    }

    #[test]
    fn any_folder_size_rests_with_the_selected_picture_in_the_middle() {
        for count in (1..=SLOTS).chain([30]) {
            // The camera rests on any copy of the selection, also past a wrap.
            for rest in -2 * count as isize..=2 * count as isize {
                let selected = rest.rem_euclid(count as isize) as usize;
                let middle: Vec<usize> = stage_slots(count, rest as f32)
                    .into_iter()
                    .filter(|(d, _, _)| *d == 0.0)
                    .map(|(_, i, _)| i)
                    .collect();
                assert_eq!(middle, [selected], "count {count} at {rest}");
            }
        }
    }

    #[test]
    fn clip_to_rect_keeps_a_quad_inside_the_window() {
        let window = Rect::new(0, 0, 100, 100);
        let outside = [(0.0, 0.0), (105.0, 0.0), (105.0, 100.0), (0.0, 100.0)];
        let clipped = clip_to_rect(&outside, window);
        assert!(clipped.len() >= 3);
        for (x, y) in &clipped {
            assert!((0.0..=100.0).contains(x) && (0.0..=100.0).contains(y));
            assert!(*x <= 100.0 && *y <= 100.0, "vertex ({x},{y}) escaped");
        }
        // A quad passing through the left edge keeps only its inside part.
        let crossing = [(-15.0, 10.0), (105.0, 10.0), (105.0, 90.0), (-15.0, 90.0)];
        let clipped = clip_to_rect(&crossing, window);
        assert_eq!(clipped.len(), 4);
        for (x, y) in &clipped {
            assert!((0.0..=100.0).contains(x) && (0.0..=100.0).contains(y));
        }
        assert!(clipped.iter().any(|(x, _)| (*x - 0.0).abs() < 1e-4));
        assert!(clipped.iter().any(|(x, _)| (*x - 100.0).abs() < 1e-4));
    }

    #[test]
    fn an_entrance_time_fill_starts_from_the_scaled_faded_card() {
        let p = layout(2560, 1440);
        let d = 0.3f32;
        let scroll = 3.7f32;
        let index = 4isize;
        let live = static_look(&p, d);
        let raw = 0.5f32;
        let start = fill_start_entered(&p, index, scroll, Some(live), raw);
        let e = Entrance::at(raw, d.abs());
        assert!(e.scale() < 1.0 && e.alpha < 1.0, "mid-entrance");
        let box_ = card_box(&p, d, live.w, live.h);
        let total = e.scale();
        assert!(
            (start.skew - box_.skew as f32 * total).abs() < 1e-4,
            "the slant scales with the card"
        );
        assert!(
            (start.opacity - live.opacity * e.alpha).abs() < 1e-4,
            "the start opacity carries the entrance fade"
        );
        assert!(
            (start.border - 6.0 * total).abs() < 1e-4,
            "the selected frame border scales with the card"
        );
        assert!(
            (start.shadow_unit - shadow_unit(&p) * total).abs() < 1e-4,
            "the shadow scales with the card"
        );
        // A neighbour's 4 px frame is kept too.
        let far_d = 0.6f32;
        let far = static_look(&p, far_d);
        let start_far = fill_start_entered(&p, 4, 3.4, Some(far), raw);
        let far_total = Entrance::at(raw, far_d).scale();
        assert!((start_far.border - 4.0 * far_total).abs() < 1e-4);
        // At rest the fill start is the unscaled card.
        let settled = fill_start_entered(&p, index, scroll, Some(live), 1.0);
        let start_rest = fill_start(&p, index, scroll, Some(live));
        assert_eq!(settled, start_rest);
        assert!((settled.opacity - live.opacity).abs() < 1e-5);
        assert!((settled.border - 6.0).abs() < 1e-4);
        assert!((settled.skew - box_.skew.max(0) as f32).abs() < 1e-3);
        let f0 = fill_between(&p, start, 0.0);
        assert_eq!(f0.rect, start.rect);
        assert_eq!(f0.skew, start.skew);
        assert_eq!(f0.opacity, start.opacity);
        assert_eq!(f0.border, start.border);
        assert_eq!(f0.shadow_unit, start.shadow_unit);
    }

    #[test]
    fn a_wrapped_selection_finds_its_live_copy_on_the_stage() {
        let p = layout(2560, 1440);
        let mut c = Carousel::default();
        c.snap(&p, -1.0);
        let (index, look) = c
            .live_on_stage(2, 3, -1.0, -1)
            .expect("picture 2 is the copy at index -1");
        assert_eq!(index, -1);
        let want = static_look(&p, 0.0);
        assert_eq!(look.w, want.w);
        assert_eq!(look.h, want.h);
        // Its own copy, not some other picture's entry.
        assert_eq!(c.live_on_stage(0, 3, -1.0, 9).map(|(i, _)| i), Some(0));
        // Both neighbours are the same picture; a click on the right
        // must grow that copy, even while the left one is closer.
        c.snap(&p, -0.2);
        for side in [-1, 1] {
            assert_eq!(c.live_on_stage(1, 2, -0.2, side).unwrap().0, side);
        }
    }

    #[test]
    fn a_mid_motion_fill_starts_from_the_live_card_and_ends_on_the_output() {
        let p = layout(2560, 1440);
        let d = 0.45f32;
        let scroll = 3.55f32;
        let index = 4isize;
        let live = static_look(&p, d);
        let start = fill_start(&p, index, scroll, Some(live));
        let box_ = card_box(&p, d, live.w, live.h);
        assert_eq!(
            start.rect,
            box_.rect(),
            "the first frame is the live card's box"
        );
        assert_eq!(start.skew, box_.skew.max(0) as f32);
        assert_eq!(start.pan, live.pan);
        assert_eq!(start.opacity, live.opacity);
        let f0 = fill_between(&p, start, 0.0);
        assert_eq!(f0.rect, start.rect);
        assert_eq!(f0.skew, start.skew);
        assert_eq!(f0.pan, start.pan);
        assert_eq!(f0.opacity, start.opacity);
        assert_eq!(f0.zoom, CARD_ZOOM);
        assert_eq!((f0.chrome, f0.scrim), (1.0, 1.0));
        let half = fill_between(&p, start, 0.5);
        assert!(half.rect.x < start.rect.x && half.rect.y < start.rect.y);
        assert!(half.rect.right() > start.rect.right());
        assert!(half.pan.abs() < start.pan.abs());
        let end = fill_between(&p, start, 1.0);
        assert_eq!(end.rect, Rect::new(0, 0, p.sw, p.sh));
        assert_eq!(
            (end.skew, end.pan, end.zoom, end.opacity),
            (0.0, 0.0, 1.0, 1.0)
        );
        assert_eq!((end.chrome, end.scrim), (0.0, 0.0));
        // A card that is not on the stage (or would be clipped at the window
        // edge) falls back to the settled centre card.
        let settled = fill_start(&p, 0, 0.0, None);
        assert_eq!(fill_start(&p, 4, 0.0, None), settled);
        assert_eq!(fill_start(&p, index, scroll, None), settled);
        let off_edge = static_look(&p, 3.4);
        assert_eq!(
            fill_start(&p, 3, 3.0 - 3.4, Some(off_edge)),
            settled,
            "a clipped live card falls back instead of popping at the edge"
        );
    }

    #[test]
    fn with_motion_off_every_value_is_set_in_one_frame() {
        let p = layout(2560, 1440);
        let mut c = Carousel::default();
        c.snap(&p, 0.0);
        let moved = c.advance(&p, 2.0, 1.0 / 60.0, false);
        assert!(moved, "the jump still has to be painted");
        for index in -1..=5 {
            assert_is_the_old_look(&p, &c, index as f32 - 2.0, index);
        }
        assert!(
            !c.advance(&p, 2.0, 1.0 / 60.0, false),
            "and nothing eases after it"
        );
    }

    #[test]
    fn spacing_gathers_far_cards_without_moving_the_nearest_pair() {
        let step = 300.0;
        assert_eq!(offset(0.0, step), 0.0);
        assert!((offset(1.0, step) - step).abs() < 1e-3);
        assert!((offset(-1.0, step) + step).abs() < 1e-3);

        let offs: Vec<f32> = [1.0, 1.5, 2.0, 2.5, 3.0, 3.5]
            .iter()
            .map(|d| offset(*d, step))
            .collect();
        for pair in offs.windows(2) {
            assert!(pair[1] > pair[0], "offset grows with distance");
        }
        let deltas: Vec<f32> = offs.windows(2).map(|p| p[1] - p[0]).collect();
        for pair in deltas.windows(2) {
            assert!(
                pair[1] <= pair[0] + 1e-4,
                "the per-slot step shrinks with distance"
            );
        }
        assert!(
            offset(3.0, step) - offset(2.0, step) <= step * 0.7 + 1e-3,
            "the third slot is at most 0.7 of the nearest step"
        );
    }

    #[test]
    fn a_card_is_gone_at_the_window_edge_and_opaque_a_band_inside() {
        let card = Rect::new(256, 144, 2048, 1152);
        let band = (card.w as f32 * 0.22) as u32;
        assert_eq!(
            side_fade(Rect::new(card.x, 300, 400, 700), card),
            0.0,
            "flush with the left edge"
        );
        assert!(
            (side_fade(Rect::new(card.x + band, 300, 400, 700), card) - 1.0).abs() < 1e-3,
            "a full band inside"
        );
        let mut last = 0.0;
        for inset in [0u32, 40, 90, 180, 270, 360, 440, band] {
            let f = side_fade(Rect::new(card.x + inset, 300, 400, 700), card);
            assert!(f >= last - 1e-6, "fade is monotonic in the inset");
            last = f;
        }
        assert!((last - 1.0).abs() < 1e-3);
    }

    #[test]
    fn opacity_falls_off_from_the_centre_to_the_window_edge() {
        let p = layout(2560, 1440);
        assert_eq!(p.card, Rect::new(256, 144, 2048, 1152));
        let fade_at = |d: f32| {
            let a = d.abs();
            let (h, w, skew) = p.size_at(d);
            let bbox_w = w + skew as u32;
            let x = (p.cx + offset(d, p.step) - bbox_w as f32 / 2.0).round() as i32;
            let y = (p.cy - h as f32 / 2.0).round() as i32;
            let bbox = Rect::new(x as u32, y as u32, bbox_w, h);
            assert!(
                bbox.x >= p.card.x && bbox.right() <= p.card.right(),
                "the card at d = {d} is fully inside the window"
            );
            (1.0 - 0.28 * a).clamp(0.0, 1.0) * side_fade(bbox, p.card)
        };
        assert!(fade_at(0.0) > 0.99, "the selected card is opaque");
        assert!(
            (0.6..0.8).contains(&fade_at(1.0)),
            "the nearest pair keeps the old fade: {}",
            fade_at(1.0)
        );
        let f2 = fade_at(2.0);
        assert!(f2 > 0.0 && f2 < 0.3, "further cards are nearly gone: {f2}");
        let vals: Vec<f32> = [0.0, 0.5, 1.0, 1.5, 2.0, 2.5]
            .iter()
            .map(|d| fade_at(*d))
            .collect();
        for pair in vals.windows(2) {
            assert!(pair[1] <= pair[0] + 1e-6, "opacity falls towards the edge");
        }
        assert!(
            *vals.last().unwrap() < 0.1,
            "the outermost card is nearly gone at the edge"
        );
    }

    #[test]
    fn the_card_and_its_stage_fit_the_logical_screen() {
        // A 5K panel at scale 4 and a 1280x720 one at scale 2 both report a
        // 1280x720 logical output; a 1280x720 panel at scale 2 is 640x360.
        for (sw, sh) in [
            (1280, 720),
            (2560, 1440),
            (640, 360),
            (1024, 600),
            (800, 480),
            (640, 480),
            // Natural stages that still reach the footer row.
            (1280, 750),
            (1280, 800),
            (1366, 768),
            (1280, 828),
        ] {
            let p = layout(sw, sh);
            assert!(
                p.card.x + p.card.w <= sw && p.card.y + p.card.h <= sh,
                "the card fits {sw}x{sh}: {:?}",
                p.card
            );
            // The header's two rows, then the stage, then its name line, then
            // the footer: nothing spills out of the card.
            assert!(
                p.cy - p.base_h / 2.0 >= p.card.y as f32 + 74.0,
                "the stage starts below the header at {sw}x{sh}"
            );
            assert!(
                p.name_y() + 22 <= p.card.bottom(),
                "the filename stays inside the card at {sw}x{sh}"
            );
            assert!(
                p.footer_y() + 40 <= p.card.bottom(),
                "the footer stays inside the card at {sw}x{sh}"
            );
            assert!(
                p.name_y() + 22 <= p.footer_y(),
                "the filename's box clears the pills at {sw}x{sh}"
            );
            assert!(
                p.name_y() as f32 >= p.cy + p.base_h / 2.0,
                "the filename never covers the picture at {sw}x{sh}"
            );
            match (sw, sh) {
                // The reported band: 750 keeps the natural stage, 640x360 is
                // clamped; both end the name on the footer's top edge.
                (1280, 750) => {
                    assert_eq!(p.card, Rect::new(128, 75, 1024, 600));
                    assert_eq!((p.name_y(), p.footer_y()), (589, 611));
                }
                (640, 360) => {
                    assert_eq!(p.card, Rect::new(64, 36, 512, 288));
                    assert_eq!((p.name_y(), p.footer_y()), (238, 260));
                }
                _ => {}
            }
            // The selected picture and its two neighbours are what the card
            // must show; farther ones are dropped when they no longer fit.
            for d in [-1.0, 0.0, 1.0] {
                let (h, w, skew) = p.size_at(d);
                let bbox_w = w + skew as u32;
                let x = (p.cx + offset(d, p.step) - bbox_w as f32 / 2.0).round() as i32;
                let y = (p.cy - h as f32 / 2.0).round() as i32;
                assert!(x >= p.card.x as i32, "card {d} starts inside at {sw}x{sh}");
                assert!(
                    x + bbox_w as i32 <= p.card.right() as i32,
                    "card {d} ends inside at {sw}x{sh}"
                );
                assert!(
                    y >= p.card.y as i32 && y + h as i32 <= p.card.bottom() as i32,
                    "card {d} stays in the card vertically at {sw}x{sh}"
                );
            }
        }
    }

    #[test]
    fn a_normal_screen_keeps_the_unchanged_stage() {
        // The stage keeps its natural 68% wherever the band under the header
        // still holds the name and footer rows (1440p and up); 1280x720 is
        // 6 px short of that and is covered by the fit test as a clamped one.
        for (sw, sh) in [(2560, 1440), (5120, 2880), (1920, 1080)] {
            let p = layout(sw, sh);
            assert!(
                (p.base_h - p.card.h as f32 * 0.68).abs() < 1e-3,
                "the stage keeps its 68% of the card at {sw}x{sh}"
            );
            assert!(
                (p.cy - (p.card.y as f32 + p.card.h as f32 * 0.5)).abs() < 1e-3,
                "the stage stays centred on the card at {sw}x{sh}"
            );
            // The 1x floors only guard a tiny stage: a normal one is bigger.
            let (h, _, _) = p.size_at(3.0);
            assert!(h > 80, "the far card keeps its scaled size at {sw}x{sh}");
            // Tall enough that the name keeps its plain 20 px under the stage.
            assert_eq!(
                p.name_y(),
                (p.cy + p.base_h / 2.0 + 20.0) as u32,
                "the filename keeps its offset at {sw}x{sh}"
            );
        }
    }
}
