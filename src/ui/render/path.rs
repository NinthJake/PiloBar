//! Anti-aliased path rasterizer for the notch silhouette.
//!
//! The notch is one closed outline: a rounded bar with a clock bump hanging
//! below center. Where the bump meets the bar the profile is convex corner →
//! straight → **concave 90° fillet** → straight bump side (the "90 straight
//! -90" shoulder), NOT a single smooth S-curve. We build that outline (arcs
//! flattened to segments) and fill it with an anti-aliased polygon rasterizer
//! that matches `ab_glyph_rasterizer`'s coverage (font-rs scan conversion).
//!
//! Pure + testable: rasterizes into any [`Buf`].

use super::fb::{premul, Buf, Rect};

/// One point of the outline.
type P = (f32, f32);

/// Append a quarter/short arc from `a` to `b` around `center`, sampling `steps`
/// segments, to `out`. Works for both convex (center inside) and concave
/// (center outside) corners — the center location sets the curvature direction.
fn arc(out: &mut Vec<P>, center: P, a: P, b: P, steps: usize) {
    let (cx, cy) = center;
    let a0 = (a.1 - cy).atan2(a.0 - cx);
    let a1 = (b.1 - cy).atan2(b.0 - cx);
    // Take the short way around (<= 180°).
    let mut d = a1 - a0;
    while d > std::f32::consts::PI {
        d -= 2.0 * std::f32::consts::PI;
    }
    while d < -std::f32::consts::PI {
        d += 2.0 * std::f32::consts::PI;
    }
    let r = (a.0 - cx).hypot(a.1 - cy);
    for i in 1..=steps {
        let t = a0 + d * (i as f32 / steps as f32);
        out.push((cx + r * t.cos(), cy + r * t.sin()));
    }
}

/// Build the closed notch outline (bar smooth-shouldered into bump) in surface
/// coordinates. `r` = convex corner radius, `f` = concave fillet radius at the
/// bump shoulders, `s` = concave fillet where the bar's ends flare into the
/// screen top (the top edge extends `s` past the bar on each side).
fn notch_outline(bar: Rect, bump: Rect, r: f32, f: f32, s: f32) -> Vec<P> {
    let (bx, by, bw, bh) = (bar.x as f32, bar.y as f32, bar.w as f32, bar.h as f32);
    let (px, py, pw, ph) = (bump.x as f32, bump.y as f32, bump.w as f32, bump.h as f32);
    let f = f.max(0.0);
    // Bump corners keep their full radius (the bump never shrinks).
    let rp = r.max(0.0).min(pw / 2.0).min(ph / 2.0);
    // The bar keeps its real corner radius too: when only part of it is on
    // screen (sliding up while collapsing), we draw the visible part of the
    // *real* shape hanging below the screen edge (`by`), blended into that
    // edge by `s` fillets tangent to the edge and to the bar's sides — or to
    // its rounded corners once those are all that is left. So it slides away
    // behind the edge with smooth curves, tapering out instead of ending as a
    // hard full-width strip. Fully on screen this is the plain flared bar.
    let r = r.max(0.0).min(bw / 2.0);
    let s = s.max(0.0).min(bx);

    let bl = px; // bump left
    let br = px + pw; // bump right
    let bottom = by + bh; // bar bottom == bump top
    let bump_bottom = py + ph;
    let steps = 8;
    let mut o: Vec<P> = Vec::new();

    // Right: edge fillet, side, bottom-right corner (ends on the bottom).
    hang_side(&mut o, bx + bw, by, bottom, r, s, 1.0, steps);
    o.push((br + f, bottom)); // straight along bar bottom to right shoulder
    arc(
        &mut o,
        (br + f, bottom + f),
        (br + f, bottom),
        (br, bottom + f),
        steps,
    ); // concave fillet
    o.push((br, bump_bottom - rp)); // down bump right side
    arc(
        &mut o,
        (br - rp, bump_bottom - rp),
        (br, bump_bottom - rp),
        (br - rp, bump_bottom),
        steps,
    ); // bump BR convex
    o.push((bl + rp, bump_bottom)); // bump bottom
    arc(
        &mut o,
        (bl + rp, bump_bottom - rp),
        (bl + rp, bump_bottom),
        (bl, bump_bottom - rp),
        steps,
    ); // bump BL convex
    o.push((bl, bottom + f)); // up bump left side
    arc(
        &mut o,
        (bl - f, bottom + f),
        (bl, bottom + f),
        (bl - f, bottom),
        steps,
    ); // concave fillet
       // Left: bottom-left corner, side, edge fillet (mirrored, walked upward).
    let mut left = Vec::new();
    hang_side(&mut left, bx, by, bottom, r, s, -1.0, steps);
    o.extend(left.into_iter().rev());
    // The polygon closes along the screen edge back to the right fillet.
    o
}

/// Fill the notch silhouette into `buf` with anti-aliasing. `color` is plain
/// RGBA; `alpha` (0..=255) is a global multiplier (for fade animations).
#[allow(clippy::too_many_arguments)]
pub fn fill_notch(
    buf: &mut Buf,
    bar: Rect,
    bump: Rect,
    radius: f32,
    fillet: f32,
    side: f32,
    color: [u8; 4],
    alpha: u8,
) {
    let outline = notch_outline(bar, bump, radius, fillet, side);
    let mut c = color;
    c[3] = (c[3] as u32 * alpha as u32 / 255) as u8;
    fill_outline(buf, &outline, c);
}

/// Fill a droplet pill (Notch.qml `PillShape`): top edge at `y` spanning
/// `x - fil ..= x + w + fil`, concave `fil` fillets curving down into the
/// sides, sides down to `y + ext`, bottom corners rounded by `rad`. While
/// `ext` is shorter than `fil + rad`, both shrink in proportion, so as `ext`
/// grows from 0 the pill "rolls out" of the edge with its curves forming
/// smoothly. (Clamping each to `ext` alone — as Droplet.qml does — makes the
/// side edges run back *up* between the two curves early in the roll: a
/// self-crossing outline that rasterizes as jagged spikes.)
#[allow(clippy::too_many_arguments)]
pub fn fill_droplet(
    buf: &mut Buf,
    x: f32,
    y: f32,
    w: f32,
    ext: f32,
    fil: f32,
    rad: f32,
    color: [u8; 4],
) {
    if let Some(o) = droplet_outline(x, y, w, ext, fil, rad) {
        fill_outline(buf, &o, color);
    }
}

/// The same droplet attached to a *bottom* edge at `bottom`, growing
/// upward by `ext` (the launcher, which hangs from the screen's bottom).
#[allow(clippy::too_many_arguments)]
pub fn fill_rising(
    buf: &mut Buf,
    x: f32,
    bottom: f32,
    w: f32,
    ext: f32,
    fil: f32,
    rad: f32,
    color: [u8; 4],
) {
    if let Some(o) = droplet_outline(x, bottom, w, ext, fil, rad) {
        // Mirror vertically about the attach edge.
        let o: Vec<P> = o
            .into_iter()
            .map(|(px, py)| (px, 2.0 * bottom - py))
            .collect();
        fill_outline(buf, &o, color);
    }
}

/// A droplet detaching from its edge: with `fil` > 0 it's [`fill_droplet`]
/// at full height; at `fil` = 0 the top corners round by `top_r` (a free
/// card). Animating `fil` down then `top_r` up peels it off the edge.
#[allow(clippy::too_many_arguments)]
pub fn fill_card(
    buf: &mut Buf,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    fil: f32,
    top_r: f32,
    rad: f32,
    color: [u8; 4],
) {
    if fil > 0.01 {
        return fill_droplet(buf, x, y, w, h, fil, rad, color);
    }
    if h < 0.5 || w < 1.0 {
        return;
    }
    let rad = rad.min(w / 2.0).min(h / 2.0).max(0.0);
    let tr = top_r.min(w / 2.0).min(h - rad).max(0.0);
    let (l, r, b) = (x, x + w, y + h);
    let steps = 8;
    let mut o: Vec<P> = vec![(l + tr, y), (r - tr, y)];
    arc(&mut o, (r - tr, y + tr), (r - tr, y), (r, y + tr), steps); // top-right
    o.push((r, b - rad));
    arc(
        &mut o,
        (r - rad, b - rad),
        (r, b - rad),
        (r - rad, b),
        steps,
    ); // bottom-right
    o.push((l + rad, b));
    arc(
        &mut o,
        (l + rad, b - rad),
        (l + rad, b),
        (l, b - rad),
        steps,
    ); // bottom-left
    o.push((l, y + tr));
    arc(&mut o, (l + tr, y + tr), (l, y + tr), (l + tr, y), steps); // top-left
    fill_outline(buf, &o, color);
}

/// See `Item::Graph`. Draw into a buffer clipped to `rect`.
#[allow(clippy::too_many_arguments)]
pub fn fill_graph(
    buf: &mut Buf,
    rect: Rect,
    values: &[f32],
    step: f32,
    shift: f32,
    line: [u8; 4],
    fill: [u8; 4],
) {
    if values.len() < 2 || rect.w == 0 || rect.h == 0 {
        return;
    }
    let (top, bottom) = (rect.y as f32 + 1.5, (rect.y + rect.h) as f32);
    let right = (rect.x + rect.w) as f32 + shift;
    let n = values.len();
    let pts: Vec<P> = values
        .iter()
        .enumerate()
        .map(|(i, v)| {
            (
                right - (n - 1 - i) as f32 * step,
                bottom - v.clamp(0.0, 1.0) * (bottom - top),
            )
        })
        .collect();
    let mut area = pts.clone();
    area.push((pts[n - 1].0, bottom + 2.0));
    area.push((pts[0].0, bottom + 2.0));
    fill_outline(buf, &area, fill);
    // The stroke: a ribbon 1.6 px thick along the curve.
    let mut rib: Vec<P> = pts.iter().map(|&(x, y)| (x, y - 0.8)).collect();
    rib.extend(pts.iter().rev().map(|&(x, y)| (x, y + 0.8)));
    fill_outline(buf, &rib, line);
}

/// See `Item::Line`: a capsule from (x0, y0) to (x1, y1).
pub fn fill_line(buf: &mut Buf, x0: f32, y0: f32, x1: f32, y1: f32, width: f32, color: [u8; 4]) {
    let (dx, dy) = (x1 - x0, y1 - y0);
    let len = (dx * dx + dy * dy).sqrt().max(1e-3);
    let (ux, uy) = (dx / len, dy / len); // along
    let (px, py) = (-uy, ux); // across
    let hw = width / 2.0;
    let mut o: Vec<P> = Vec::with_capacity(20);
    for k in 0..=8 {
        let (s, c) = (std::f32::consts::PI * k as f32 / 8.0).sin_cos();
        o.push((x1 + hw * (px * c + ux * s), y1 + hw * (py * c + uy * s)));
    }
    for k in 0..=8 {
        let (s, c) = (std::f32::consts::PI * k as f32 / 8.0).sin_cos();
        o.push((x0 - hw * (px * c + ux * s), y0 - hw * (py * c + uy * s)));
    }
    fill_outline(buf, &o, color);
}

/// See `Item::Rays`.
pub fn fill_rays(
    buf: &mut Buf,
    cx: f32,
    cy: f32,
    r0: f32,
    width: f32,
    lens: &[f32],
    color: [u8; 4],
) {
    let n = lens.len();
    let hw = width / 2.0;
    for (i, &len) in lens.iter().enumerate() {
        let a = std::f32::consts::TAU * i as f32 / n as f32;
        let (dx, dy) = (a.sin(), -a.cos()); // outward
        let (px, py) = (-dy, dx); // across
        let (x0, y0) = (cx + dx * r0, cy + dy * r0);
        let len = len.max(0.0);
        let (x1, y1) = (x0 + dx * len, y0 + dy * len);
        // A capsule: side, round cap out, side back, round cap in.
        let mut o: Vec<P> = Vec::with_capacity(20);
        for k in 0..=8 {
            let t = std::f32::consts::PI * k as f32 / 8.0;
            let (s, c) = t.sin_cos();
            o.push((x1 + hw * (px * c + dx * s), y1 + hw * (py * c + dy * s)));
        }
        for k in 0..=8 {
            let t = std::f32::consts::PI * k as f32 / 8.0;
            let (s, c) = t.sin_cos();
            o.push((x0 - hw * (px * c + dx * s), y0 - hw * (py * c + dy * s)));
        }
        fill_outline(buf, &o, color);
    }
}

/// See `Item::Arc`.
#[allow(clippy::too_many_arguments)]
pub fn fill_arc(
    buf: &mut Buf,
    cx: f32,
    cy: f32,
    r: f32,
    width: f32,
    start: f32,
    sweep: f32,
    color: [u8; 4],
) {
    let sweep = sweep.clamp(0.0, std::f32::consts::TAU);
    if sweep < 0.01 || width <= 0.0 {
        return;
    }
    let (ro, ri, hw) = (r + width / 2.0, r - width / 2.0, width / 2.0);
    let at = |a: f32, rr: f32| (cx + rr * a.sin(), cy - rr * a.cos());
    let n = ((sweep * r / 3.0).ceil() as usize).clamp(8, 160);
    let full = sweep > std::f32::consts::TAU - 0.01;
    let mut o: Vec<P> = (0..=n)
        .map(|k| at(start + sweep * k as f32 / n as f32, ro))
        .collect();
    if full {
        // A closed ring: outer circle, then the inner one the other way.
        o.extend(
            (0..=n)
                .rev()
                .map(|k| at(start + sweep * k as f32 / n as f32, ri)),
        );
        return fill_outline(buf, &o, color);
    }
    // Round end cap at the far end, inner edge back, cap at the start.
    let end = start + sweep;
    let (ex, ey) = at(end, r);
    for k in 1..8 {
        let a = end + std::f32::consts::PI * k as f32 / 8.0;
        o.push((ex + hw * a.sin(), ey - hw * a.cos()));
    }
    o.extend(
        (0..=n)
            .rev()
            .map(|k| at(start + sweep * k as f32 / n as f32, ri)),
    );
    let (sx, sy) = at(start, r);
    for k in 1..8 {
        let a = start + std::f32::consts::PI + std::f32::consts::PI * k as f32 / 8.0;
        o.push((sx + hw * a.sin(), sy - hw * a.cos()));
    }
    fill_outline(buf, &o, color);
}

/// See `Item::SideDrop`: the droplet outline turned 90° — its attach edge
/// is the vertical line x = `edge`, it grows leftward by `ext`.
#[allow(clippy::too_many_arguments)]
pub fn fill_side_drop(
    buf: &mut Buf,
    edge: f32,
    top: f32,
    h: f32,
    ext: f32,
    fil: f32,
    rad: f32,
    color: [u8; 4],
    left: bool,
) {
    if let Some(o) = droplet_outline(0.0, 0.0, h, ext, fil, rad) {
        // (u along the edge, v away from it) -> screen.
        let dir = if left { 1.0 } else { -1.0 };
        let o: Vec<P> = o
            .into_iter()
            .map(|(u, v)| (edge + dir * v, top + u))
            .collect();
        fill_outline(buf, &o, color);
    }
}

fn droplet_outline(x: f32, y: f32, w: f32, ext: f32, fil: f32, rad: f32) -> Option<Vec<P>> {
    if ext < 0.5 || w < 1.0 {
        return None;
    }
    let mut fil = fil.max(0.0);
    let mut rad = rad.min(w / 2.0).max(0.0);
    if fil + rad > ext {
        let k = ext / (fil + rad);
        fil *= k;
        rad *= k;
    }
    let (l, r, b) = (x, x + w, y + ext);
    let steps = 8;
    let mut o: Vec<P> = vec![(l - fil, y), (r + fil, y)];
    arc(
        &mut o,
        (r + fil, y + fil),
        (r + fil, y),
        (r, y + fil),
        steps,
    ); // right concave
    o.push((r, b - rad));
    arc(
        &mut o,
        (r - rad, b - rad),
        (r, b - rad),
        (r - rad, b),
        steps,
    ); // bottom-right
    o.push((l + rad, b));
    arc(
        &mut o,
        (l + rad, b - rad),
        (l + rad, b),
        (l, b - rad),
        steps,
    ); // bottom-left
    o.push((l, y + fil));
    arc(
        &mut o,
        (l - fil, y + fil),
        (l, y + fil),
        (l - fil, y),
        steps,
    ); // left concave
    Some(o)
}

/// Fill a closed polygon with AA coverage. Rasterizes only its bounding box,
/// so small shapes stay cheap.
///
/// The box gets a 2px margin and is deliberately *not* clipped to the
/// buffer: `ab_glyph_rasterizer` accumulates coverage along its flat array,
/// so an edge lying exactly on the last column spills into the next row and
/// leaves the interior partly transparent. Pixels outside the buffer are
/// simply skipped when blending.
/// One side of a hanging pill: the concave fillet from the edge line into
/// the pill's side, then down the side and around the bottom corner to the
/// bottom point. `dir` = +1 for the right side, -1 for the left (mirrored).
///
/// The fillet is a circle of radius `f` tangent to the edge line `y = e`
/// (from below) and to the pill's boundary: to the straight side while that
/// still reaches below the edge, otherwise externally tangent to the corner
/// circle (center distance `r + f`). The two cases meet continuously, so the
/// blend stays smooth however far the pill has slid in.
fn hang_side(
    o: &mut Vec<P>,
    side_x: f32,
    e: f32,
    bottom: f32,
    r: f32,
    f: f32,
    dir: f32,
    steps: usize,
) {
    let (xc, yc) = (side_x - dir * r, bottom - r); // corner circle center
    let bottom_pt = (xc, bottom);
    if e + f <= yc {
        // Straight side reaches below the edge: plain quarter fillet.
        let cf = (side_x + dir * f, e + f);
        o.push((cf.0, e));
        arc(o, cf, (cf.0, e), (side_x, e + f), steps);
        o.push((side_x, yc));
        arc(o, (xc, yc), (side_x, yc), bottom_pt, steps);
    } else {
        let dy = e + f - yc;
        let d2 = (r + f) * (r + f) - dy * dy;
        let cx = xc + dir * d2.max(0.0).sqrt();
        let cf = (cx, e + f);
        // Tangent point: on the corner circle toward the fillet center.
        let k = r / (r + f);
        let t = (xc + (cf.0 - xc) * k, yc + (cf.1 - yc) * k);
        o.push((cx, e));
        arc(o, cf, (cx, e), t, steps);
        arc(o, (xc, yc), t, bottom_pt, steps);
    }
}

/// Fill the visible part of a pill (`w` × `pill_h`, bottom corners `r`)
/// that hangs `h` px below a horizontal edge at `y = e` and is hidden
/// behind it above — e.g. the now-playing droplet sliding into the bar or
/// out of the screen edge. Concave fillets of radius `f` blend it into the
/// edge. `h` is fractional on purpose: the last sliver fades out through
/// anti-aliasing instead of popping from a hard 1px strip to nothing.
#[allow(clippy::too_many_arguments)]
pub fn fill_hanging_pill(
    buf: &mut Buf,
    x: f32,
    e: f32,
    w: f32,
    h: f32,
    pill_h: f32,
    r: f32,
    f: f32,
    color: [u8; 4],
) {
    if h <= 0.0 || w < 1.0 {
        return;
    }
    let h = h.min(pill_h);
    let r = r.max(0.0).min(w / 2.0).min(pill_h / 2.0);
    let f = f.max(0.0);
    let bottom = e + h;
    let steps = 10;
    let mut right = Vec::new();
    hang_side(&mut right, x + w, e, bottom, r, f, 1.0, steps);
    let mut left = Vec::new();
    hang_side(&mut left, x, e, bottom, r, f, -1.0, steps);
    // Outline: right side top->bottom, then the left side bottom->top.
    let mut o = right;
    o.extend(left.into_iter().rev());
    fill_outline(buf, &o, color);
}

pub fn fill_outline(buf: &mut Buf, outline: &[P], color: [u8; 4]) {
    if outline.len() < 3 {
        return;
    }
    let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    for &(x, y) in outline {
        x0 = x0.min(x);
        y0 = y0.min(y);
        x1 = x1.max(x);
        y1 = y1.max(y);
    }
    // Skip shapes entirely outside the drawable area (buffer or clip).
    if x1 < buf.x0 as f32 || y1 < buf.y0 as f32 || x0 > buf.w as f32 || y0 > buf.h as f32 {
        return;
    }
    const M: f32 = 2.0;
    let ox = (x0 - M).floor();
    let oy = (y0 - M).floor();
    let w = ((x1 + M).ceil() - ox) as usize;
    let h = ((y1 + M).ceil() - oy) as usize;
    raster_blend(buf, outline, ox, oy, w, h, color);
}

/// Fill a horizontal stadium (fully rounded pill) at float coordinates, so
/// it can move and stretch by sub-pixel amounts without stepping.
pub fn fill_pill(buf: &mut Buf, x: f32, y: f32, w: f32, h: f32, color: [u8; 4]) {
    if w <= 0.0 || h <= 0.0 {
        return;
    }
    let r = (h / 2.0).min(w / 2.0);
    let (l, rgt, cy) = (x + r, x + w - r, y + h / 2.0);
    let steps = 10;
    let mut o: Vec<P> = vec![(l, y), (rgt, y)];
    // right cap: top -> bottom around (rgt, cy)
    for i in 1..=steps {
        let t = -std::f32::consts::FRAC_PI_2 + std::f32::consts::PI * i as f32 / steps as f32;
        o.push((rgt + r * t.cos(), cy + r * t.sin()));
    }
    o.push((l, y + h));
    // left cap: bottom -> top around (l, cy)
    for i in 1..=steps {
        let t = std::f32::consts::FRAC_PI_2 + std::f32::consts::PI * i as f32 / steps as f32;
        o.push((l + r * t.cos(), cy + r * t.sin()));
    }
    fill_outline(buf, &o, color);
}

/// Small vector icons for the media controls (no icon font needed).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    Play,
    Pause,
    Prev,
    Next,
    /// Two beamed eighth notes (the "no album art" placeholder, ♫).
    Notes,
    /// A checkmark (menus; fonts may lack ✓).
    Check,
    /// A bell (a notification without an icon).
    Bell,
    /// A speaker with sound waves (volume), and struck through (muted).
    Speaker,
    SpeakerMuted,
    /// A sun (screen brightness).
    Sun,
    /// Wi-Fi (arcs over a dot), and a wired network (three linked boxes).
    Wifi,
    Ethernet,
    /// A lightning bolt (charging).
    Bolt,
}

/// A band of a ring (radii `r0`..`r1`) between angles `a0`..`a1` (radians,
/// y down: -π/2 points up), as one polygon.
fn arc_band(cx: f32, cy: f32, r0: f32, r1: f32, a0: f32, a1: f32) -> Vec<P> {
    const N: usize = 14;
    let at = |r: f32, t: f32| (cx + r * t.cos(), cy + r * t.sin());
    let mut v: Vec<P> = (0..=N)
        .map(|i| at(r1, a0 + (a1 - a0) * i as f32 / N as f32))
        .collect();
    v.extend(
        (0..=N)
            .rev()
            .map(|i| at(r0, a0 + (a1 - a0) * i as f32 / N as f32)),
    );
    v
}

/// A bar of width `t` from `a` to `b`, as one polygon.
fn stroke(a: P, b: P, t: f32) -> Vec<P> {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let l = (dx * dx + dy * dy).sqrt().max(1e-3);
    let (nx, ny) = (-dy / l * t / 2.0, dx / l * t / 2.0);
    vec![
        (a.0 + nx, a.1 + ny),
        (b.0 + nx, b.1 + ny),
        (b.0 - nx, b.1 - ny),
        (a.0 - nx, a.1 - ny),
    ]
}

/// A full circle polygon.
fn circle(cx: f32, cy: f32, r: f32) -> Vec<P> {
    (0..24)
        .map(|i| {
            let t = i as f32 / 24.0 * std::f32::consts::TAU;
            (cx + r * t.cos(), cy + r * t.sin())
        })
        .collect()
}

fn rect_poly(x: f32, y: f32, w: f32, h: f32) -> Vec<P> {
    vec![(x, y), (x + w, y), (x + w, y + h), (x, y + h)]
}

/// Draw `icon` fitted into the square box at (`x`,`y`) of side `s`.
pub fn fill_icon(buf: &mut Buf, icon: Icon, x: f32, y: f32, s: f32, color: [u8; 4]) {
    let polys: Vec<Vec<P>> = match icon {
        Icon::Play => vec![vec![
            (x + s * 0.18, y),
            (x + s * 0.18, y + s),
            (x + s * 0.95, y + s * 0.5),
        ]],
        Icon::Bell => {
            let p = |a: f32, b: f32| (x + s * a, y + s * b);
            vec![
                vec![
                    p(0.12, 0.76),
                    p(0.22, 0.62),
                    p(0.24, 0.40),
                    p(0.30, 0.24),
                    p(0.42, 0.14),
                    p(0.50, 0.12),
                    p(0.58, 0.14),
                    p(0.70, 0.24),
                    p(0.76, 0.40),
                    p(0.78, 0.62),
                    p(0.88, 0.76),
                ],
                circle(x + s * 0.5, y + s * 0.86, s * 0.09),
            ]
        }
        Icon::Speaker | Icon::SpeakerMuted => {
            let p = |a: f32, b: f32| (x + s * a, y + s * b);
            let mut v = vec![vec![
                p(0.04, 0.36),
                p(0.24, 0.36),
                p(0.5, 0.12),
                p(0.5, 0.88),
                p(0.24, 0.64),
                p(0.04, 0.64),
            ]];
            if icon == Icon::Speaker {
                let q = std::f32::consts::FRAC_PI_4;
                v.push(arc_band(
                    x + s * 0.5,
                    y + s * 0.5,
                    s * 0.17,
                    s * 0.26,
                    -q,
                    q,
                ));
                v.push(arc_band(
                    x + s * 0.5,
                    y + s * 0.5,
                    s * 0.34,
                    s * 0.43,
                    -q,
                    q,
                ));
            } else {
                // An × right of the cone: one cross-shaped polygon (no
                // overlap, so a translucent colour stays even).
                let (cx, cy, r, t) = (x + s * 0.78, y + s * 0.5, s * 0.17, s * 0.06);
                let rot = |dx: f32, dy: f32| {
                    let k = std::f32::consts::FRAC_1_SQRT_2;
                    (cx + (dx - dy) * k, cy + (dx + dy) * k)
                };
                v.push(
                    [
                        (t, -r),
                        (t, -t),
                        (r, -t),
                        (r, t),
                        (t, t),
                        (t, r),
                        (-t, r),
                        (-t, t),
                        (-r, t),
                        (-r, -t),
                        (-t, -t),
                        (-t, -r),
                    ]
                    .iter()
                    .map(|&(a, b)| rot(a, b))
                    .collect(),
                );
            }
            v
        }
        Icon::Sun => {
            let (cx, cy) = (x + s * 0.5, y + s * 0.5);
            let mut v = vec![circle(cx, cy, s * 0.2)];
            for k in 0..8 {
                let t = k as f32 * std::f32::consts::FRAC_PI_4;
                let (c, sn) = (t.cos(), t.sin());
                v.push(stroke(
                    (cx + c * s * 0.32, cy + sn * s * 0.32),
                    (cx + c * s * 0.47, cy + sn * s * 0.47),
                    s * 0.1,
                ));
            }
            v
        }
        Icon::Wifi => {
            let (cx, cy) = (x + s * 0.5, y + s * 0.86);
            let (a0, a1) = (
                -3.0 * std::f32::consts::FRAC_PI_4,
                -std::f32::consts::FRAC_PI_4,
            );
            vec![
                circle(cx, cy - s * 0.02, s * 0.09),
                arc_band(cx, cy, s * 0.24, s * 0.34, a0, a1),
                arc_band(cx, cy, s * 0.46, s * 0.56, a0, a1),
                arc_band(cx, cy, s * 0.68, s * 0.78, a0, a1),
            ]
        }
        Icon::Ethernet => vec![
            rect_poly(x + s * 0.34, y + s * 0.06, s * 0.32, s * 0.28),
            rect_poly(x + s * 0.45, y + s * 0.34, s * 0.1, s * 0.12),
            rect_poly(x + s * 0.14, y + s * 0.46, s * 0.72, s * 0.09),
            rect_poly(x + s * 0.14, y + s * 0.55, s * 0.09, s * 0.11),
            rect_poly(x + s * 0.77, y + s * 0.55, s * 0.09, s * 0.11),
            rect_poly(x + s * 0.03, y + s * 0.66, s * 0.31, s * 0.28),
            rect_poly(x + s * 0.66, y + s * 0.66, s * 0.31, s * 0.28),
        ],
        Icon::Bolt => {
            let p = |a: f32, b: f32| (x + s * a, y + s * b);
            vec![vec![
                p(0.62, 0.0),
                p(0.14, 0.58),
                p(0.46, 0.58),
                p(0.36, 1.0),
                p(0.86, 0.4),
                p(0.54, 0.4),
            ]]
        }
        Icon::Check => {
            // Two strokes of width t: short down-right, long up-right.
            let t = s * 0.15;
            let (a, b, c) = (
                (x + s * 0.08, y + s * 0.52),
                (x + s * 0.38, y + s * 0.82),
                (x + s * 0.94, y + s * 0.2),
            );
            let d = t / std::f32::consts::SQRT_2;
            vec![vec![
                (a.0 - d, a.1 + d),
                (a.0 + d, a.1 - d),
                (b.0, b.1 - 2.0 * d),
                (c.0 - d, c.1 - d),
                (c.0 + d, c.1 + d),
                (b.0, b.1 + 2.0 * d),
            ]]
        }
        Icon::Pause => vec![
            rect_poly(x + s * 0.15, y, s * 0.26, s),
            rect_poly(x + s * 0.59, y, s * 0.26, s),
        ],
        Icon::Next => vec![
            vec![(x, y), (x, y + s), (x + s * 0.78, y + s * 0.5)],
            rect_poly(x + s * 0.8, y, s * 0.18, s),
        ],
        Icon::Prev => vec![
            vec![(x + s, y), (x + s, y + s), (x + s * 0.22, y + s * 0.5)],
            rect_poly(x + s * 0.02, y, s * 0.18, s),
        ],
        Icon::Notes => {
            let r = s * 0.13;
            let st = s * 0.07; // stem width
            let (lx, rx) = (x + s * 0.2, x + s * 0.72);
            let (ly, ry) = (y + s * 0.8, y + s * 0.7);
            vec![
                circle(lx, ly, r),
                circle(rx, ry, r),
                rect_poly(lx + r - st, y + s * 0.22, st, ly - (y + s * 0.22)),
                rect_poly(rx + r - st, y + s * 0.12, st, ry - (y + s * 0.12)),
                // beam
                vec![
                    (lx + r - st, y + s * 0.22),
                    (rx + r, y + s * 0.12),
                    (rx + r, y + s * 0.24),
                    (lx + r - st, y + s * 0.34),
                ],
            ]
        }
    };
    for p in polys {
        fill_outline(buf, &p, color);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::render::fb::Framebuf;

    // The rasterizer samples pixel centers, so a fully-interior pixel lands at
    // coverage ~254, not exactly 255. "Filled" means high alpha + bright.
    fn filled(p: u32) -> bool {
        p >> 24 > 250 && (p & 0x00FF_FFFF) > 0x00FA_FA_FA
    }

    fn notch_fb(w: u32, h: u32) -> Framebuf {
        let mut fb = Framebuf::new(w, h);
        let bar = Rect::new(0, 0, w, 40);
        let bump = Rect::new(w / 2 - 15, 40, 30, 20);
        fill_notch(
            &mut fb.view(),
            bar,
            bump,
            10.0,
            6.0,
            0.0,
            [255, 255, 255, 255],
            255,
        );
        fb
    }

    #[test]
    fn bar_and_bump_are_filled() {
        let fb = notch_fb(120, 60);
        assert!(filled(fb.pixel(60, 20)), "bar center filled");
        assert!(filled(fb.pixel(60, 50)), "bump center filled");
    }

    #[test]
    fn outside_is_clear() {
        let fb = notch_fb(120, 60);
        assert_eq!(fb.pixel(0, 59), 0, "beside the bump is clear");
    }

    #[test]
    fn top_is_square_bottom_is_rounded() {
        let fb = notch_fb(120, 60);
        // Top-left corner is flush/square -> filled at the very corner.
        assert!(
            filled(fb.pixel(0, 0)),
            "top-left is square (attached to edge)"
        );
        // Bar bottom-left corner is rounded -> the exact corner pixel is clear.
        assert_eq!(fb.pixel(0, 39), 0, "bar bottom-left corner rounded away");
    }

    #[test]
    fn side_fillets_flare_into_the_top_edge() {
        // Bar inset by 10px; 8px concave fillets flare its top corners outward.
        let mut fb = Framebuf::new(140, 60);
        let bar = Rect::new(10, 0, 120, 40);
        let bump = Rect::new(55, 40, 30, 20);
        fill_notch(
            &mut fb.view(),
            bar,
            bump,
            10.0,
            6.0,
            8.0,
            [255, 255, 255, 255],
            255,
        );
        assert!(filled(fb.pixel(8, 0)), "top edge extends past the bar end");
        assert_eq!(fb.pixel(3, 6), 0, "concave: below the flare is clear");
        assert_eq!(fb.pixel(0, 0), 0, "nothing beyond the fillet");
        assert!(filled(fb.pixel(131, 0)), "right flare mirrors the left");
    }

    #[test]
    fn droplet_hangs_with_flared_top() {
        let mut fb = Framebuf::new(100, 40);
        fill_droplet(
            &mut fb.view(),
            30.0,
            0.0,
            40.0,
            32.0,
            12.0,
            18.0,
            [255, 255, 255, 255],
        );
        assert!(filled(fb.pixel(50, 16)), "body filled");
        assert!(filled(fb.pixel(24, 0)), "top flares past the left side");
        assert_eq!(fb.pixel(20, 10), 0, "concave: under the flare is clear");
        assert_eq!(fb.pixel(30, 31), 0, "bottom-left corner rounded away");
        assert_eq!(fb.pixel(50, 35), 0, "nothing below the extension");
    }

    #[test]
    fn icons_draw_inside_their_box() {
        for icon in [
            Icon::Play,
            Icon::Pause,
            Icon::Prev,
            Icon::Next,
            Icon::Notes,
            Icon::Check,
            Icon::Bell,
        ] {
            let mut fb = Framebuf::new(40, 40);
            fill_icon(&mut fb.view(), icon, 10.0, 10.0, 20.0, [255, 255, 255, 255]);
            assert!(fb.count_where(|p| p != 0) > 40, "{icon:?} has ink");
            for (x, y) in [(5, 5), (35, 35), (5, 35), (35, 5)] {
                assert_eq!(fb.pixel(x, y), 0, "{icon:?} stays in its box");
            }
        }
    }

    #[test]
    fn droplet_filling_its_whole_surface_is_solid() {
        // The panel case: flares reach x = 0 and x = width exactly.
        let (w, h) = (434u32, 300u32);
        let mut fb = Framebuf::new(w, h);
        fill_droplet(
            &mut fb.view(),
            12.0,
            0.0,
            (w - 24) as f32,
            h as f32,
            12.0,
            18.0,
            [255, 255, 255, 255],
        );
        for (x, y) in [
            (w / 2, 5),
            (w / 2, h / 2),
            (20, h / 2),
            (w - 20, h / 2),
            (w / 2, h - 3),
        ] {
            assert!(
                filled(fb.pixel(x, y)),
                "hole at ({x},{y}): {:08x}",
                fb.pixel(x, y)
            );
        }
    }

    #[test]
    fn early_rollout_has_no_spikes() {
        // Every row of a partly unrolled droplet must be one contiguous run
        // of ink: a self-crossing outline leaves holes or stray spans.
        for ext in [1.0f32, 3.0, 6.0, 10.0, 17.0, 25.0, 31.0] {
            let mut fb = Framebuf::new(120, 40);
            fill_droplet(
                &mut fb.view(),
                20.0,
                0.0,
                80.0,
                ext,
                12.0,
                18.0,
                [255, 255, 255, 255],
            );
            for y in 0..ext.ceil() as u32 {
                let ink: Vec<u32> = (0..120).filter(|&x| fb.pixel(x, y) >> 24 > 8).collect();
                if let (Some(&a), Some(&b)) = (ink.first(), ink.last()) {
                    assert_eq!(ink.len() as u32, b - a + 1, "gap in row {y} at ext {ext}");
                }
            }
            for y in ext.ceil() as u32 + 1..40 {
                assert!(
                    (0..120).all(|x| fb.pixel(x, y) == 0),
                    "ink below the edge at ext {ext}, row {y}"
                );
            }
        }
    }

    #[test]
    fn pill_is_round_and_subpixel() {
        let mut fb = Framebuf::new(40, 10);
        fill_pill(&mut fb.view(), 5.0, 2.0, 22.0, 6.0, [255, 255, 255, 255]);
        assert!(filled(fb.pixel(16, 5)), "body filled");
        assert!(
            fb.pixel(5, 2) >> 24 < 16,
            "rounded cap: corner (nearly) clear"
        );
        // Half-pixel shift changes edge coverage (sub-pixel motion).
        let mut fb2 = Framebuf::new(40, 10);
        fill_pill(&mut fb2.view(), 5.5, 2.0, 22.0, 6.0, [255, 255, 255, 255]);
        assert_ne!(fb.pixel(27, 5) >> 24, fb2.pixel(27, 5) >> 24);
    }

    /// Sum of alpha over the buffer.
    fn ink(fb: &Framebuf) -> u64 {
        let mut s = 0;
        for y in 0..fb.h {
            for x in 0..fb.w {
                s += (fb.pixel(x, y) >> 24) as u64;
            }
        }
        s
    }

    fn hang(h: f32) -> Framebuf {
        let mut fb = Framebuf::new(360, 40);
        fill_hanging_pill(
            &mut fb.view(),
            30.0,
            0.0,
            300.0,
            h,
            32.0,
            18.0,
            12.0,
            [255, 255, 255, 255],
        );
        fb
    }

    #[test]
    fn hanging_pill_matches_the_droplet_when_fully_out() {
        let fb = hang(32.0);
        assert!(filled(fb.pixel(180, 16)), "body");
        assert!(fb.pixel(25, 0) >> 24 > 128, "left flare on the edge");
        assert!(fb.pixel(334, 0) >> 24 > 128, "right flare on the edge");
        assert_eq!(fb.pixel(20, 8), 0, "concave under the flare");
        assert_eq!(fb.pixel(31, 31), 0, "rounded bottom corner");
    }

    #[test]
    fn sliding_in_shrinks_smoothly_to_nothing() {
        // No hard frame: the visible amount falls steadily with h and the
        // last sliver is faint, never a full-strength full-width line.
        let full_row = 300 * 255;
        let mut prev = ink(&hang(32.0));
        let mut h = 32.0f32;
        while h > 0.0 {
            h -= 0.25;
            let now = ink(&hang(h.max(0.0)));
            assert!(now <= prev, "grew while sliding in at h={h}");
            assert!(
                prev - now < full_row as u64 / 2,
                "jump of {} at h={h}",
                prev - now
            );
            prev = now;
        }
        assert_eq!(prev, 0, "gone at h=0");
        let sliver = ink(&hang(0.5));
        assert!(
            sliver < full_row as u64 / 2,
            "half-pixel sliver is faint: {sliver}"
        );
        // Every row is one contiguous run at every depth (no spikes).
        for h in [0.5f32, 1.0, 2.5, 5.0, 9.0, 14.0, 18.0, 23.0, 29.0] {
            let fb = hang(h);
            for y in 0..h.ceil() as u32 {
                let row: Vec<u32> = (0..360).filter(|&x| fb.pixel(x, y) >> 24 > 8).collect();
                if let (Some(&a), Some(&b)) = (row.first(), row.last()) {
                    assert_eq!(row.len() as u32, b - a + 1, "gap in row {y} at h {h}");
                }
            }
        }
    }

    #[test]
    fn rising_droplet_mirrors_the_hanging_one() {
        let mut down = Framebuf::new(100, 40);
        fill_droplet(
            &mut down.view(),
            30.0,
            0.0,
            40.0,
            32.0,
            12.0,
            18.0,
            [255, 255, 255, 255],
        );
        let mut up = Framebuf::new(100, 40);
        fill_rising(
            &mut up.view(),
            30.0,
            40.0,
            40.0,
            32.0,
            12.0,
            18.0,
            [255, 255, 255, 255],
        );
        for y in 0..40 {
            for x in 0..100 {
                // Same coverage up to AA rounding (mirroring reverses the
                // outline's winding, so accumulation order differs).
                let (a, b) = (up.pixel(x, 39 - y), down.pixel(x, y));
                for sh in [0, 8, 16, 24] {
                    let d = ((a >> sh) & 0xff) as i32 - ((b >> sh) & 0xff) as i32;
                    assert!(d.abs() <= 2, "({x},{y}) not mirrored: {a:08x} vs {b:08x}");
                }
            }
        }
    }

    #[test]
    fn droplet_with_zero_extension_draws_nothing() {
        let mut fb = Framebuf::new(100, 40);
        fill_droplet(
            &mut fb.view(),
            30.0,
            0.0,
            40.0,
            0.0,
            12.0,
            18.0,
            [255, 255, 255, 255],
        );
        assert_eq!(fb.count_where(|p| p != 0), 0);
    }

    #[test]
    fn bar_slides_behind_the_edge_smoothly() {
        // The bar (12..128, bottom at 44) slides up: only `vis` rows remain
        // below the screen edge. Its part above the bump only shrinks, rows
        // stay gap-free, and the bump below is untouched.
        let render = |vis: u32| {
            let mut fb = Framebuf::new(140, 80);
            let bar = Rect::new(12, 44 - vis, 116, vis);
            let bump = Rect::new(50, 44, 40, 30);
            fill_notch(
                &mut fb.view(),
                bar,
                bump,
                18.0,
                12.0,
                12.0,
                [255, 255, 255, 255],
                255,
            );
            fb
        };
        let bar_ink = |fb: &Framebuf| -> u64 {
            (0..44)
                .flat_map(|y| (0..140).map(move |x| (x, y)))
                .map(|(x, y)| (fb.pixel(x, y) >> 24) as u64)
                .sum()
        };
        let full = render(44);
        assert!(
            full.pixel(5, 0) >> 24 > 128,
            "fully shown: flare on the top edge"
        );
        assert!(filled(full.pixel(70, 22)), "bar body");
        let mut prev = bar_ink(&full);
        for vis in (0..44).rev() {
            let fb = render(vis);
            let now = bar_ink(&fb);
            assert!(now <= prev, "bar grew while sliding away at vis {vis}");
            prev = now;
            for y in 44 - vis..44 {
                let row: Vec<u32> = (0..140).filter(|&x| fb.pixel(x, y) >> 24 > 8).collect();
                if let (Some(&a), Some(&b)) = (row.first(), row.last()) {
                    assert_eq!(row.len() as u32, b - a + 1, "gap in row {y} at vis {vis}");
                }
            }
            assert!(filled(fb.pixel(70, 60)), "bump intact at vis {vis}");
            assert_eq!(
                fb.pixel(50, 73),
                0,
                "bump keeps its corner radius at vis {vis}"
            );
        }
    }


    #[test]
    fn shoulder_is_filled_not_gapped() {
        // The concave fillet region between bar bottom and bump side must be
        // covered (no transparent notch cut into the bar at the join).
        let fb = notch_fb(120, 60);
        assert_ne!(fb.pixel(45, 41), 0, "shoulder region filled");
    }

    /// Reference coverage from the crate the renderer used before (font-rs
    /// scan conversion); the fast rasterizer must match it bit for bit.
    fn ab_glyph_coverage(outline: &[P], ox: f32, oy: f32, w: usize, h: usize) -> Vec<u32> {
        use ab_glyph_rasterizer::{point, Rasterizer};
        let mut rz = Rasterizer::new(w, h);
        for i in 0..outline.len() {
            let a = outline[i];
            let b = outline[(i + 1) % outline.len()];
            rz.draw_line(point(a.0 - ox, a.1 - oy), point(b.0 - ox, b.1 - oy));
        }
        let mut out = vec![0u32; w * h];
        rz.for_each_pixel_2d(|x, y, v| {
            out[y as usize * w + x as usize] = (v.clamp(0.0, 1.0) * 255.0) as u32;
        });
        out
    }

    fn fast_coverage(outline: &[P], ox: f32, oy: f32, w: usize, h: usize) -> Vec<u32> {
        let mut rz = FastRaster::default();
        rz.reset(w, h);
        for i in 0..outline.len() {
            let a = outline[i];
            let b = outline[(i + 1) % outline.len()];
            rz.draw_line((a.0 - ox, a.1 - oy), (b.0 - ox, b.1 - oy));
        }
        let mut out = vec![0u32; w * h];
        let mut acc = 0.0f32;
        for y in 0..h {
            for x in 0..w {
                acc += rz.a[y * w + x];
                out[y * w + x] = cov_of(acc);
            }
        }
        out
    }

    #[test]
    fn fast_rasterizer_matches_ab_glyph_coverage() {
        // A rounded card outline (arcs flattened) and a shadow/frame quad
        // with fractional coordinates, both in their own 2 px padded grid.
        let cases: Vec<Vec<P>> = vec![
            round_rect_outline(10.0, 8.0, 400.0, 150.0, [28.0; 4]),
            vec![
                (12.3, 7.7),
                (430.2, 7.9),
                (418.9, 320.4),
                (0.4, 320.1),
            ],
            vec![(2.5, 2.5), (33.25, 2.75), (30.0, 40.5), (1.0, 38.0)],
        ];
        for outline in &cases {
            let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
            for &(x, y) in outline {
                x0 = x0.min(x);
                y0 = y0.min(y);
                x1 = x1.max(x);
                y1 = y1.max(y);
            }
            let ox = (x0 - 2.0).floor();
            let oy = (y0 - 2.0).floor();
            let w = ((x1 + 2.0).ceil() - ox) as usize;
            let h = ((y1 + 2.0).ceil() - oy) as usize;
            let fast = fast_coverage(outline, ox, oy, w, h);
            let reference = ab_glyph_coverage(outline, ox, oy, w, h);
            assert_eq!(fast, reference, "coverage differs for {w}x{h} polygon");
        }
    }

    #[test]
    fn fast_outline_render_matches_ab_glyph_and_blend_cov() {
        use crate::ui::render::fb::{premul, Framebuf};
        let outline = vec![
            (12.3, 7.7),
            (430.2, 7.9),
            (418.9, 320.4),
            (0.4, 320.1),
        ];
        let (ox, oy) = (-2.0f32, 5.0f32);
        let (w, h) = (434usize, 318usize);
        let color = [0, 0, 0, 26];
        let coverage = ab_glyph_coverage(&outline, ox, oy, w, h);
        let mut reference = Framebuf::new(64, 48);
        for y in 0..48 {
            for x in 0..64 {
                reference
                    .view()
                    .blend(x, y, [(x * 5) as u8, (y * 4) as u8, 120, 160]);
            }
        }
        let mut fast = reference.clone();
        let src = premul(color);
        let (oxi, oyi) = (ox as i32, oy as i32);
        for y in 0..h {
            for x in 0..w {
                let cov = coverage[y * w + x];
                if cov != 0 {
                    reference
                        .view()
                        .blend_cov((oxi + x as i32) as u32, (oyi + y as i32) as u32, src, cov as u8);
                }
            }
        }
        fill_polygon(&mut fast.view(), &outline, color);
        for y in 0..48 {
            for x in 0..64 {
                assert_eq!(
                    fast.pixel(x, y),
                    reference.pixel(x, y),
                    "outline render differs at ({x}, {y})"
                );
            }
        }
    }

    #[test]
    fn fast_span_fill_matches_blend_cov() {
        use crate::ui::render::fb::premul;
        let color = [200, 100, 50, 160];
        let mut fb = Framebuf::new(32, 12);
        for y in 0..12 {
            for x in 0..32 {
                fb.view().blend(
                    x,
                    y,
                    [(20 + x * 3) as u8, (30 + y * 11) as u8, 40, 255],
                );
            }
        }
        let mut reference = fb.clone();
        for y in 2..10 {
            for x in 3..29 {
                reference.view().blend_cov(x, y, premul(color), 255);
            }
        }
        fill_round_rect(&mut fb.view(), Rect::new(3, 2, 26, 8), [0.0; 4], color);
        for y in 0..12 {
            for x in 0..32 {
                assert_eq!(
                    fb.pixel(x, y),
                    reference.pixel(x, y),
                    "plain rect fill differs at ({x}, {y})"
                );
            }
        }
    }

    /// Exact area coverage of the circle centred at (cx, cy) with radius `r`
    /// inside pixel (x, y), by supersampling.
    fn circle_coverage(x: u32, y: u32, cx: f64, cy: f64, r: f64) -> f64 {
        const N: u32 = 32;
        let mut inside = 0;
        for sy in 0..N {
            for sx in 0..N {
                let dx = x as f64 + (sx as f64 + 0.5) / N as f64 - cx;
                let dy = y as f64 + (sy as f64 + 0.5) / N as f64 - cy;
                if dx * dx + dy * dy <= r * r {
                    inside += 1;
                }
            }
        }
        inside as f64 / (N * N) as f64
    }

    fn srgb_decode(v: u8) -> f64 {
        let c = v as f64 / 255.0;
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    }

    fn srgb_encode(l: f64) -> f64 {
        let c = if l <= 0.0031308 {
            l * 12.92
        } else {
            1.055 * l.powf(1.0 / 2.4) - 0.055
        };
        c * 255.0
    }

    #[test]
    fn full_circle_rim_is_analytic_and_linear_light() {
        let bg = [28u8, 28, 29, 255];
        let fg = [179u8, 211, 206, 255];
        let mut fb = Framebuf::new(48, 48);
        fb.view().fill(premul(bg));
        fill_round_rect(&mut fb.view(), Rect::new(0, 0, 48, 48), [9999.0; 4], fg);
        let mut max_err = 0.0f64;
        let mut worst = (0u32, 0u32, 0.0f64, 0.0f64, 0.0f64);
        let mut edge = 0;
        for y in 0..48 {
            for x in 0..48 {
                let c = circle_coverage(x, y, 24.0, 24.0, 24.0);
                let p = fb.pixel(x, y);
                if c <= 0.0 {
                    assert_eq!(p, premul(bg), "pixel ({x},{y}) outside the circle");
                    continue;
                }
                if c >= 1.0 {
                    assert_eq!(p, premul(fg), "pixel ({x},{y}) inside the circle");
                    continue;
                }
                edge += 1;
                for (i, sh) in [(0, 16usize), (1, 8), (2, 0)] {
                    let want = srgb_encode(
                        srgb_decode(bg[i]) * (1.0 - c) + srgb_decode(fg[i]) * c,
                    );
                    let got = ((p >> sh) & 0xFF) as f64;
                    let e = (got - want).abs();
                    if e > max_err {
                        max_err = e;
                        worst = (x, y, c, got, want);
                    }
                }
            }
        }
        assert!(edge > 100, "rim has edge pixels ({edge})");
        assert!(
            max_err <= 2.5,
            "circle rim differs from analytic linear-light AA by {max_err:.1}/255 at ({},{}) c={:.3} got={} want={:.1}",
            worst.0,
            worst.1,
            worst.2,
            worst.3,
            worst.4
        );
        // A half-covered bright-rim pixel must not be the dark sRGB midpoint.
        let half = fb.pixel(0, 24);
        assert!(
            ((half >> 16) & 0xFF) >= 125,
            "half-covered rim pixel is {} (linear light ~132, sRGB ~104)",
            (half >> 16) & 0xFF
        );
    }

    #[test]
    fn translucent_circle_rim_stays_between_centre_and_ground() {
        let dark = [27u8, 27, 28];
        let light = [224u8, 224, 226];
        for (ground, ink) in [(dark, light), (light, dark)] {
            for alpha in [20u8, 89, 128, 200, 254] {
                for d in [5u32, 6, 7, 8, 32] {
                    for border in [None, Some(2.0)] {
                        let mut fb = Framebuf::new(d, d);
                        let bg = premul([ground[0], ground[1], ground[2], 255]);
                        fb.view().fill(bg);
                        let color = [ink[0], ink[1], ink[2], alpha];
                        let r = Rect::new(0, 0, d, d);
                        match border {
                            None => fill_round_rect(&mut fb.view(), r, [9999.0; 4], color),
                            Some(w) => {
                                fill_round_rect_border(&mut fb.view(), r, [9999.0; 4], w, color)
                            }
                        }
                        // What a fully covered pixel comes out as.
                        let mut solid = Framebuf::new(1, 1);
                        solid.view().fill(bg);
                        solid.view().blend_cov(0, 0, premul(color), 255);
                        let full = solid.pixel(0, 0);
                        for y in 0..d {
                            for x in 0..d {
                                let p = fb.pixel(x, y);
                                for sh in [16, 8, 0] {
                                    let ch = |v: u32| (v >> sh) & 0xFF;
                                    let (lo, hi) =
                                        (ch(bg).min(ch(full)), ch(bg).max(ch(full)));
                                    assert!(
                                        (lo..=hi).contains(&ch(p)),
                                        "{d} px alpha {alpha} border {border:?} ({x},{y}): {} outside {lo}..={hi}",
                                        ch(p)
                                    );
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn full_circle_coverage_matches_its_area_at_odd_and_even_diameters() {
        for d in 1u32..=48 {
            let r = d as f32 / 2.0;
            let mut total = 0.0f64;
            for y in 0..d {
                for x in 0..d {
                    let (px, py) = (x as f32 - r, y as f32 - r);
                    let got = circle_rect_area(r, px, py, px + 1.0, py + 1.0) as f64;
                    let mirror = |mx: u32, my: u32| {
                        let (px, py) = (mx as f32 - r, my as f32 - r);
                        circle_rect_area(r, px, py, px + 1.0, py + 1.0) as f64
                    };
                    for m in [mirror(d - 1 - x, y), mirror(x, d - 1 - y), mirror(y, x)] {
                        assert!((got - m).abs() < 1e-3, "{d} px ({x},{y}): {got} vs {m}");
                    }
                    // Supersampling is good to about half a percent.
                    let want = circle_coverage(x, y, r as f64, r as f64, r as f64);
                    assert!(
                        (got - want).abs() < 0.008,
                        "{d} px ({x},{y}): coverage {got:.4}, area {want:.4}"
                    );
                    total += got;
                }
            }
            let area = std::f64::consts::PI * (r as f64) * (r as f64);
            assert!(
                (total - area).abs() < area * 1e-3,
                "{d} px: covers {total:.4}, area {area:.4}"
            );
        }
    }

    #[test]
    fn full_circle_is_symmetric() {
        let mut fb = Framebuf::new(48, 48);
        fb.view().fill(0);
        fill_round_rect(
            &mut fb.view(),
            Rect::new(0, 0, 48, 48),
            [9999.0; 4],
            [255, 255, 255, 255],
        );
        for y in 0..48 {
            for x in 0..48 {
                let p = fb.pixel(x, y);
                assert_eq!(p, fb.pixel(47 - x, y), "mirror x at ({x},{y})");
                assert_eq!(p, fb.pixel(x, 47 - y), "mirror y at ({x},{y})");
            }
        }
    }

    #[test]
    fn full_circle_ring_is_an_annulus() {
        let mut fb = Framebuf::new(56, 56);
        fb.view().fill(premul([28, 28, 29, 255]));
        fill_round_rect_border(
            &mut fb.view(),
            Rect::new(0, 0, 56, 56),
            [9999.0; 4],
            2.0,
            [255, 255, 255, 255],
        );
        assert_eq!(fb.pixel(28, 28), premul([28, 28, 29, 255]), "hole stays clear");
        assert_eq!(fb.pixel(1, 28), 0xFFFF_FFFF, "ring body is solid white");
        assert_eq!(fb.pixel(28, 54), 0xFFFF_FFFF, "bottom ring body");
        // A pixel on the outer rim is partially covered, not hard-edged.
        let rim = fb.pixel(48, 8);
        let r = ((rim >> 16) & 0xFF) as u32;
        assert!(r > 30 && r < 250, "outer rim partial coverage, got {r}");
        for y in 0..56 {
            for x in 0..56 {
                assert_eq!(fb.pixel(x, y), fb.pixel(55 - x, y), "mirror x ({x},{y})");
                assert_eq!(fb.pixel(x, y), fb.pixel(x, 55 - y), "mirror y ({x},{y})");
            }
        }
    }

    #[test]
    fn non_circle_rounded_rects_keep_the_polygon_path() {
        // A stadium and a card keep the exact outline rasterizer they had.
        for (rect, radii) in [
            (Rect::new(0, 0, 100, 36), [9999.0; 4]),
            (Rect::new(0, 0, 120, 80), [12.0; 4]),
        ] {
            let color = [200u8, 100, 50, 180];
            let mut fast = Framebuf::new(rect.w, rect.h);
            fast.view().fill(premul([20, 30, 40, 255]));
            let mut reference = fast.clone();
            fill_round_rect(&mut fast.view(), rect, radii, color);
            let o = round_rect_outline(
                rect.x as f32,
                rect.y as f32,
                rect.w as f32,
                rect.h as f32,
                radii,
            );
            fill_outline(&mut reference.view(), &o, color);
            for y in 0..rect.h {
                for x in 0..rect.w {
                    assert_eq!(
                        fast.pixel(x, y),
                        reference.pixel(x, y),
                        "non-circle rounded rect changed at ({x},{y})"
                    );
                }
            }
        }
    }
}

// ---------------------------------------------------------------- rounded --

/// Build a rounded rectangle outline. `radii` = [top-left, top-right,
/// bottom-right, bottom-left], clamped to half the box.
fn round_rect_outline(x: f32, y: f32, w: f32, h: f32, radii: [f32; 4]) -> Vec<P> {
    if w <= 0.0 || h <= 0.0 {
        return Vec::new();
    }
    let m = (w / 2.0).min(h / 2.0);
    let [tl, tr, br, bl] = radii.map(|r| r.max(0.0).min(m));
    let steps = 6;
    let mut o: Vec<P> = Vec::new();
    o.push((x + tl, y));
    if tr > 0.0 {
        arc(
            &mut o,
            (x + w - tr, y + tr),
            (x + w - tr, y),
            (x + w, y + tr),
            steps,
        );
    } else {
        o.push((x + w, y));
    }
    if br > 0.0 {
        arc(
            &mut o,
            (x + w - br, y + h - br),
            (x + w, y + h - br),
            (x + w - br, y + h),
            steps,
        );
    } else {
        o.push((x + w, y + h));
    }
    if bl > 0.0 {
        arc(
            &mut o,
            (x + bl, y + h - bl),
            (x + bl, y + h),
            (x, y + h - bl),
            steps,
        );
    } else {
        o.push((x, y + h));
    }
    if tl > 0.0 {
        arc(&mut o, (x + tl, y + tl), (x, y + tl), (x + tl, y), steps);
    } else {
        o.push((x, y));
    }
    o
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
#[allow(clippy::too_many_arguments)]
unsafe fn blend_span_avx2(span: &mut [u32], sa: u32, sr: u32, sg: u32, sb: u32) {
    use std::arch::x86_64::*;
    let inv = 255 - sa;
    let n = span.len();
    let mut k = 0usize;
    let zero = _mm256_setzero_si256();
    let one = _mm256_set1_epi16(1);
    let inv_v = _mm256_set1_epi16(inv as i16);
    let sc = _mm256_set1_epi64x(
        (sb as i64) | (sg as i64) << 16 | (sr as i64) << 32 | (sa as i64) << 48,
    );
    let src_px = _mm256_set1_epi32((sa << 24 | sr << 16 | sg << 8 | sb) as i32);
    let c257 = _mm256_set1_epi16(257);
    let div255 = |x: __m256i| -> __m256i {
        let p = _mm256_add_epi16(_mm256_mullo_epi16(x, inv_v), one);
        _mm256_mulhi_epu16(p, c257)
    };
    while k + 8 <= n {
        let v = _mm256_loadu_si256(span.as_ptr().add(k).cast());
        if _mm256_testz_si256(v, v) != 0 {
            _mm256_storeu_si256(span.as_mut_ptr().add(k).cast(), src_px);
            k += 8;
            continue;
        }
        let lo = _mm256_unpacklo_epi8(v, zero);
        let hi = _mm256_unpackhi_epi8(v, zero);
        let rl = _mm256_add_epi16(sc, div255(lo));
        let rh = _mm256_add_epi16(sc, div255(hi));
        let out = _mm256_packus_epi16(rl, rh);
        _mm256_storeu_si256(span.as_mut_ptr().add(k).cast(), out);
        k += 8;
    }
    while k < n {
        let d = span[k];
        if d == 0 {
            span[k] = sa << 24 | sr << 16 | sg << 8 | sb;
        } else {
            let da = d >> 24;
            let oa = sa + da * inv / 255;
            let or_ = sr + (d >> 16 & 0xFF) * inv / 255;
            let og = sg + (d >> 8 & 0xFF) * inv / 255;
            let ob = sb + (d & 0xFF) * inv / 255;
            span[k] = oa << 24 | or_ << 16 | og << 8 | ob;
        }
        k += 1;
    }
}

/// Source-over one premultiplied sRGB span in place: every pixel becomes
/// `src + dst * inv / 255` per channel (alpha included), with `src` already
/// premultiplied and scaled by coverage and `inv = 255 - src.a`. This is
/// exactly what [`Buf::blend_cov`] computes per pixel; SSE2 does four pixels
/// at a time with 16-bit lanes (the division by 255 is the exact
/// `(x + 1 + (x >> 8)) >> 8` for 0..=65025).
#[allow(clippy::too_many_arguments)]
#[inline]
fn blend_span_px(span: &mut [u32], sa: u32, sr: u32, sg: u32, sb: u32) {
    #[cfg(target_arch = "x86_64")]
    if is_x86_feature_detected!("avx2") {
        unsafe { blend_span_avx2(span, sa, sr, sg, sb) };
        return;
    }
    let inv = 255 - sa;
    let n = span.len();
    let mut k = 0usize;
    #[cfg(target_arch = "x86_64")]
    unsafe {
        use std::arch::x86_64::*;
        let zero = _mm_setzero_si128();
        let one = _mm_set1_epi16(1);
        let inv_v = _mm_set1_epi16(inv as i16);
        let sc = _mm_setr_epi16(
            sb as i16, sg as i16, sr as i16, sa as i16, sb as i16, sg as i16, sr as i16,
            sa as i16,
        );
        let c257 = _mm_set1_epi16(257);
        let div255 = |x: __m128i| -> __m128i {
            let p = _mm_add_epi16(_mm_mullo_epi16(x, inv_v), one);
            _mm_mulhi_epu16(p, c257)
        };
        let src_px = _mm_set1_epi32((sa << 24 | sr << 16 | sg << 8 | sb) as i32);
        while k + 4 <= n {
            let v = _mm_loadu_si128(span.as_ptr().add(k).cast());
            let eq = _mm_cmpeq_epi8(v, zero);
            if _mm_movemask_epi8(eq) == 0xffff {
                // All four destinations are clear (the common case for the
                // picker scrim over a freshly cleared buffer): source over
                // zero is just the premultiplied source colour.
                _mm_storeu_si128(span.as_mut_ptr().add(k).cast(), src_px);
                k += 4;
                continue;
            }
            let lo = _mm_unpacklo_epi8(v, zero);
            let hi = _mm_unpackhi_epi8(v, zero);
            let rl = _mm_add_epi16(sc, div255(lo));
            let rh = _mm_add_epi16(sc, div255(hi));
            let out = _mm_packus_epi16(rl, rh);
            _mm_storeu_si128(span.as_mut_ptr().add(k).cast(), out);
            k += 4;
        }
    }
    while k < n {
        let d = span[k];
        if d == 0 {
            span[k] = sa << 24 | sr << 16 | sg << 8 | sb;
        } else {
            let da = d >> 24;
            let oa = sa + da * inv / 255;
            let or_ = sr + (d >> 16 & 0xFF) * inv / 255;
            let og = sg + (d >> 8 & 0xFF) * inv / 255;
            let ob = sb + (d & 0xFF) * inv / 255;
            span[k] = oa << 24 | or_ << 16 | og << 8 | ob;
        }
        k += 1;
    }
}

/// Blend a fully covered horizontal span of `row` with the color (cov 255).
#[inline]
fn blend_span(px: &mut [u32], stride: usize, row: u32, x0: u32, x1: u32, color: [u8; 4]) {
    if x0 >= x1 {
        return;
    }
    let src = premul(color);
    let a = src >> 24;
    let sr = (src >> 16) & 0xFF;
    let sg = (src >> 8) & 0xFF;
    let sb = src & 0xFF;
    let start = row as usize * stride + x0 as usize;
    let end = row as usize * stride + x1 as usize;
    let span = &mut px[start..end];
    if a == 255 {
        span.fill(src);
        return;
    }
    blend_span_px(span, a, sr, sg, sb);
}

/// Fill a rounded rectangle with per-corner radii. Axis-aligned rectangles
/// take a direct span blend; rounded ones rasterize the same polygon outline
/// as before (fast rasterizer, constant-coverage spans blended in bulk).
pub fn fill_round_rect(buf: &mut Buf, r: Rect, radii: [f32; 4], color: [u8; 4]) {
    if r.w == 0 || r.h == 0 || color[3] == 0 {
        return;
    }
    let m = (r.w as f32 / 2.0).min(r.h as f32 / 2.0);
    let [tl, tr, br, bl] = radii.map(|x| x.max(0.0).min(m));
    if tl <= 0.0 && tr <= 0.0 && br <= 0.0 && bl <= 0.0 {
        let x0 = r.x.max(buf.x0).min(buf.w);
        let x1 = r.right().min(buf.w).max(x0);
        let y0 = r.y.max(buf.y0).min(buf.h);
        let y1 = r.bottom().min(buf.h).max(y0);
        let stride = buf.stride as usize;
        for y in y0..y1 {
            blend_span(&mut buf.px, stride, y, x0, x1, color);
        }
        return;
    }
    if let Some(rad) = full_circle_radius(r.w, r.h, radii) {
        fill_circle(buf, r.x as f32 + rad, r.y as f32 + rad, rad, color);
        return;
    }
    let o = round_rect_outline(r.x as f32, r.y as f32, r.w as f32, r.h as f32, radii);
    fill_outline(buf, &o, color);
}

/// A square whose four corner radii reach half its side is a full circle.
/// Those take the analytic circle path: the polygon outline's quarter arcs
/// are flattened to 6 segments (a 24-gon), whose chord sits up to 0.205 px
/// inside a 48 px circle and up to 0.154 px inside a 36 px one — a visibly
/// faceted rim at 1x. Everything else stays on the polygon path unchanged.
fn full_circle_radius(w: u32, h: u32, radii: [f32; 4]) -> Option<f32> {
    if w != h || w == 0 {
        return None;
    }
    let r = w as f32 / 2.0;
    let c = radii.map(|x| x.max(0.0).min(r));
    (c[0] == r && c[1] == r && c[2] == r && c[3] == r).then_some(r)
}

/// Antiderivative of the upper half-circle `sqrt(r² - x²)`: the area under
/// it from 0 to `x` (for `|x| <= r`).
#[inline]
fn circle_quad(r: f32, x: f32) -> f32 {
    let x = x.clamp(-r, r);
    let s = (r * r - x * x).max(0.0).sqrt();
    0.5 * (x * s + r * r * (x / r).clamp(-1.0, 1.0).asin())
}

/// Exact area of the disk of radius `r` centred at the origin inside the
/// rectangle `[x0, x1] × [y0, y1]`. Between the x where the circle meets
/// `y0`, `y1` or `±r`, the rectangle's vertical overlap is either a constant
/// or `±sqrt(r² - x²)`, so each piece integrates in closed form.
fn circle_rect_area(r: f32, x0: f32, y0: f32, x1: f32, y1: f32) -> f32 {
    let xa = x0.max(-r);
    let xb = x1.min(r);
    if xb <= xa {
        return 0.0;
    }
    let mut bp = [0.0f32; 12];
    let mut n = 0usize;
    bp[n] = xa;
    n += 1;
    let mut add = |v: f32| {
        if v > xa && v < xb {
            bp[n] = v;
            n += 1;
        }
    };
    add(-r);
    add(r);
    for y in [y0, y1] {
        if y.abs() < r {
            let t = (r * r - y * y).sqrt();
            add(-t);
            add(t);
        }
    }
    bp[n] = xb;
    n += 1;
    bp[..n].sort_by(|a, b| a.partial_cmp(b).unwrap());
    let mut area = 0.0f32;
    for i in 0..n - 1 {
        let (a, b) = (bp[i], bp[i + 1]);
        if b <= a {
            continue;
        }
        let mid = 0.5 * (a + b);
        let s = (r * r - mid * mid).max(0.0).sqrt();
        let top = y1.min(s);
        let bot = y0.max(-s);
        if top <= bot {
            continue;
        }
        // top is y1 (constant) unless the circle is lower; bottom is y0
        // (constant) unless the circle's lower arc is higher.
        let top_s = y1 >= 0.0 && s <= y1;
        let bot_s = y0 <= 0.0 && -s >= y0;
        let c = (if top_s { 0.0 } else { y1 }) - (if bot_s { 0.0 } else { y0 });
        let k = if top_s { 1.0 } else { 0.0 } + if bot_s { 1.0 } else { 0.0 };
        area += c * (b - a) + k * (circle_quad(r, b) - circle_quad(r, a));
    }
    area.clamp(0.0, (x1 - x0) * (y1 - y0))
}

#[inline]
fn blend_circle_pixel(buf: &mut Buf, x: u32, y: u32, src: u32, cov: f32) {
    if cov <= 0.0 {
        return;
    }
    let c = (cov.min(1.0) * 255.0).round() as u8;
    if c >= 255 {
        buf.blend_cov(x, y, src, 255);
    } else if c > 0 {
        buf.blend_cov_linear(x, y, src, c);
    }
}

/// Fill a full circle with exact analytic pixel coverage, with the partial
/// rim composited in linear light (see `Buf::blend_cov_linear`). Fully
/// covered pixels keep the exact solid blend of the old path.
fn fill_circle(buf: &mut Buf, cx: f32, cy: f32, r: f32, color: [u8; 4]) {
    if r <= 0.0 || color[3] == 0 {
        return;
    }
    let src = premul(color);
    // A pixel can touch the circle if its centre is within r plus half a
    // pixel diagonal, and is fully inside only within r minus that.
    const HALF_DIAG: f32 = std::f32::consts::FRAC_1_SQRT_2;
    let outer = r + HALF_DIAG;
    let outer2 = outer * outer;
    let inner = (r - HALF_DIAG).max(0.0);
    let inner2 = inner * inner;
    let y0 = ((cy - outer).floor() as i64).max(buf.y0 as i64);
    let y1 = ((cy + outer).ceil() as i64).min(buf.h as i64);
    for y in y0..y1 {
        let dy = y as f32 + 0.5 - cy;
        let rem = outer2 - dy * dy;
        if rem <= 0.0 {
            continue;
        }
        let half = rem.sqrt();
        let xa = ((cx - half - 0.5).floor() as i64).max(buf.x0 as i64);
        let xb = ((cx + half - 0.5).ceil() as i64).min(buf.w as i64);
        let inside_rem = inner2 - dy * dy;
        for x in xa..xb {
            let dx = x as f32 + 0.5 - cx;
            if inside_rem > 0.0 && dx * dx <= inside_rem {
                buf.blend_cov(x as u32, y as u32, src, 255);
                continue;
            }
            let cov = circle_rect_area(
                r,
                x as f32 - cx,
                y as f32 - cy,
                x as f32 + 1.0 - cx,
                y as f32 + 1.0 - cy,
            );
            blend_circle_pixel(buf, x as u32, y as u32, src, cov);
        }
    }
}

/// Fill a circular ring between `r_out` and `r_in` (a full-circle border),
/// with the same exact coverage and linear-light rim blend.
#[allow(clippy::too_many_arguments)]
fn fill_circle_ring(buf: &mut Buf, cx: f32, cy: f32, r_out: f32, r_in: f32, color: [u8; 4]) {
    if r_out <= 0.0 || color[3] == 0 {
        return;
    }
    if r_in <= 0.0 {
        fill_circle(buf, cx, cy, r_out, color);
        return;
    }
    let src = premul(color);
    const HALF_DIAG: f32 = std::f32::consts::FRAC_1_SQRT_2;
    let outer = r_out + HALF_DIAG;
    let y0 = ((cy - outer).floor() as i64).max(buf.y0 as i64);
    let y1 = ((cy + outer).ceil() as i64).min(buf.h as i64);
    let inner = r_in - HALF_DIAG;
    let inner2 = inner.max(0.0) * inner.max(0.0);
    for y in y0..y1 {
        let dy = y as f32 + 0.5 - cy;
        let rem = outer * outer - dy * dy;
        if rem <= 0.0 {
            continue;
        }
        let half = rem.sqrt();
        let xa = ((cx - half - 0.5).floor() as i64).max(buf.x0 as i64);
        let xb = ((cx + half - 0.5).ceil() as i64).min(buf.w as i64);
        let hole = inner2 - dy * dy;
        for x in xa..xb {
            let dx = x as f32 + 0.5 - cx;
            // Far enough inside the hole that the inner disk covers the pixel.
            if hole > 0.0 && dx * dx <= hole {
                continue;
            }
            let (px0, py0) = (x as f32 - cx, y as f32 - cy);
            let (px1, py1) = (x as f32 + 1.0 - cx, y as f32 + 1.0 - cy);
            let cov = circle_rect_area(r_out, px0, py0, px1, py1)
                - circle_rect_area(r_in, px0, py0, px1, py1);
            blend_circle_pixel(buf, x as u32, y as u32, src, cov);
        }
    }
}

/// Fill a rounded-rectangle border of `width` px (a ring, so the inside stays
/// transparent / keeps whatever is behind it).
pub fn fill_round_rect_border(buf: &mut Buf, r: Rect, radii: [f32; 4], width: f32, color: [u8; 4]) {
    if r.w == 0 || r.h == 0 || color[3] == 0 || width <= 0.0 {
        return;
    }
    let w = width.min(r.w as f32 / 2.0).min(r.h as f32 / 2.0);
    if let Some(rad) = full_circle_radius(r.w, r.h, radii) {
        fill_circle_ring(
            buf,
            r.x as f32 + rad,
            r.y as f32 + rad,
            rad,
            rad - w,
            color,
        );
        return;
    }
    let outer = round_rect_outline(r.x as f32, r.y as f32, r.w as f32, r.h as f32, radii);
    let inner = round_rect_outline(
        r.x as f32 + w,
        r.y as f32 + w,
        r.w as f32 - 2.0 * w,
        r.h as f32 - 2.0 * w,
        radii.map(|x| (x - w).max(0.0)),
    );
    let mut ring = outer;
    // Reverse the hole so the nonzero fill rule cuts it out.
    ring.extend(inner.into_iter().rev());
    fill_outline(buf, &ring, color);
}

/// Fill an arbitrary closed polygon.
pub fn fill_polygon(buf: &mut Buf, points: &[(f32, f32)], color: [u8; 4]) {
    if points.len() < 3 || color[3] == 0 {
        return;
    }
    fill_outline(buf, points, color);
}

/// Straight-edge coverage rasterizer in the same scan-conversion as
/// `ab_glyph_rasterizer` (font-rs): edge coverage accumulated into a flat f32
/// grid, pixels taken from the running sum. Owned here so the pixel walk can
/// skip untouched cells and blend whole constant-coverage runs at once.
struct FastRaster {
    w: usize,
    h: usize,
    a: Vec<f32>,
    words: usize,
    bits: Vec<u64>,
}

impl Default for FastRaster {
    fn default() -> Self {
        Self {
            w: 0,
            h: 0,
            a: Vec::new(),
            words: 0,
            bits: Vec::new(),
        }
    }
}

impl FastRaster {
    /// Prepare a `w` x `h` grid, clearing only the cells the previous grid
    /// wrote (the rest of the array is already zero). Reuses the buffers.
    fn reset(&mut self, w: usize, h: usize) {
        let words = (w + 63) / 64;
        if self.w > 0 && self.h > 0 && self.words > 0 {
            for (wi, &word) in self.bits.iter().enumerate() {
                let mut bits = word;
                let y = wi / self.words;
                let wword = wi - y * self.words;
                while bits != 0 {
                    let x = (wword * 64 + bits.trailing_zeros() as usize) as usize;
                    if x < self.w && y < self.h {
                        self.a[y * self.w + x] = 0.0;
                    }
                    bits &= bits - 1;
                }
            }
            let tail_from = self.w * self.h;
            for v in self.a.iter_mut().skip(tail_from).take(4) {
                *v = 0.0;
            }
        }
        let need_a = w * h + 4;
        if self.a.len() < need_a {
            self.a.resize(need_a, 0.0);
        }
        let need_bits = h * words;
        self.bits.clear();
        self.bits.resize(need_bits, 0);
        self.w = w;
        self.h = h;
        self.words = words;
    }

    #[inline(always)]
    fn add(&mut self, idx: isize, v: f32) {
        if idx < 0 || idx as usize >= self.a.len() {
            return;
        }
        let i = idx as usize;
        self.a[i] += v;
        if i < self.w * self.h {
            let y = i / self.w;
            let x = i - y * self.w;
            self.bits[y * self.words + (x >> 6)] |= 1u64 << (x & 63);
        }
    }

    fn draw_line(&mut self, p0: (f32, f32), p1: (f32, f32)) {
        if (p0.1 - p1.1).abs() <= f32::EPSILON {
            return;
        }
        let (dir, p0, p1) = if p0.1 < p1.1 {
            (1.0f32, p0, p1)
        } else {
            (-1.0f32, p1, p0)
        };
        let dxdy = (p1.0 - p0.0) / (p1.1 - p0.1);
        let mut x = p0.0;
        let y0 = p0.1 as usize;
        if p0.1 < 0.0 {
            x -= p0.1 * dxdy;
        }
        let height = self.h as usize;
        let end_y = height.min(p1.1.ceil() as usize);
        for y in y0..end_y {
            let linestart = y * self.w;
            let dy = ((y + 1) as f32).min(p1.1) - (y as f32).max(p0.1);
            let xnext = x + dxdy * dy;
            let d = dy * dir;
            let (x0, x1) = if x < xnext { (x, xnext) } else { (xnext, x) };
            let x0floor = x0.floor();
            let x0i = x0floor as i32;
            let x1ceil = x1.ceil();
            let x1i = x1ceil as i32;
            let linestart_x0i = linestart as isize + x0i as isize;
            if linestart_x0i < 0 {
                continue;
            }
            if x1i <= x0i + 1 {
                let xmf = 0.5 * (x + xnext) - x0floor;
                self.add(linestart_x0i, d - d * xmf);
                self.add(linestart_x0i + 1, d * xmf);
            } else {
                let s = (x1 - x0).recip();
                let x0f = x0 - x0floor;
                let a0 = 0.5 * s * (1.0 - x0f) * (1.0 - x0f);
                let x1f = x1 - x1ceil + 1.0;
                let am = 0.5 * s * x1f * x1f;
                self.add(linestart_x0i, d * a0);
                if x1i == x0i + 2 {
                    self.add(linestart_x0i + 1, d * (1.0 - a0 - am));
                } else {
                    let a1 = s * (1.5 - x0f);
                    self.add(linestart_x0i + 1, d * (a1 - a0));
                    for xi in x0i + 2..x1i - 1 {
                        self.add(linestart as isize + xi as isize, d * s);
                    }
                    let a2 = a1 + (x1i - x0i - 3) as f32 * s;
                    self.add(
                        linestart as isize + (x1i - 1) as isize,
                        d * (1.0 - a2 - am),
                    );
                }
                self.add(linestart as isize + x1i as isize, d * am);
            }
            x = xnext;
        }
    }
}

#[inline(always)]
fn cov_of(acc: f32) -> u32 {
    (acc.abs().clamp(0.0, 1.0) * 255.0) as u32
}

/// Blend a run of pixels with one coverage value, using the exact arithmetic
/// of [`Buf::blend_cov`] (equivalent to calling it per pixel).
#[allow(clippy::too_many_arguments)]
#[inline]
fn blend_run(
    px: &mut [u32],
    stride: usize,
    row: u32,
    x0: u32,
    x1: u32,
    a: u32,
    sr: u32,
    sg: u32,
    sb: u32,
    cov: u32,
) {
    if x0 >= x1 || cov == 0 {
        return;
    }
    let start = row as usize * stride + x0 as usize;
    let end = row as usize * stride + x1 as usize;
    let span = &mut px[start..end];
    if cov == 255 {
        if a == 255 {
            span.fill(0xFF << 24 | sr << 16 | sg << 8 | sb);
            return;
        }
        blend_span_px(span, a, sr, sg, sb);
        return;
    }
    let sa = a * cov / 255;
    if sa == 0 {
        return;
    }
    blend_span_px(span, sa, sr * cov / 255, sg * cov / 255, sb * cov / 255);
}

/// Rasterize `outline` on a grid of `w` x `h` cells whose top-left is
/// `(ox, oy)` in surface coordinates and blend it into `buf`. The coverage
/// grid is owned by a reused scratch rasterizer, so a frame allocates nothing
/// per shape.
#[allow(clippy::too_many_arguments)]
fn raster_blend(
    buf: &mut Buf,
    outline: &[P],
    ox: f32,
    oy: f32,
    w: usize,
    h: usize,
    color: [u8; 4],
) {
    if w == 0 || h == 0 {
        return;
    }
    let oxi = ox as i32;
    let oyi = oy as i32;
    let bx0 = buf.x0 as i32;
    let bx1 = buf.w as i32;
    let by0 = buf.y0 as i32;
    let by1 = buf.h as i32;
    thread_local! {
        static SCRATCH: std::cell::RefCell<FastRaster> =
            std::cell::RefCell::new(FastRaster::default());
    }
    SCRATCH.with(|cell| {
        let mut guard = cell.borrow_mut();
        let rz = &mut *guard;
        rz.reset(w, h);
        for i in 0..outline.len() {
            let (ax, ay) = outline[i];
            let (bx, by) = outline[(i + 1) % outline.len()];
            rz.draw_line((ax - ox, ay - oy), (bx - ox, by - oy));
        }
        let src = premul(color);
        let a = src >> 24;
        let sr = (src >> 16) & 0xFF;
        let sg = (src >> 8) & 0xFF;
        let sb = src & 0xFF;
        let stride = buf.stride as usize;
        let px = &mut buf.px[..];
        let mut acc = 0.0f32;
        let words = rz.words;
        for y in 0..h {
            let gy = oyi + y as i32;
            let in_rows = gy >= by0 && gy < by1;
            let row_off = y * w;
            let row_bits = &rz.bits[y * words..(y + 1) * words];
            let mut run_start = 0usize;
            let mut cov = cov_of(acc);
            if in_rows {
                let mut flush = |rs: usize, xe: usize, cov: u32| {
                    if xe > rs {
                        let gx0 = (oxi + rs as i32).max(bx0);
                        let gx1 = (oxi + xe as i32).min(bx1);
                        if gx0 < gx1 {
                            blend_run(
                                px,
                                stride,
                                gy as u32,
                                gx0 as u32,
                                gx1 as u32,
                                a,
                                sr,
                                sg,
                                sb,
                                cov,
                            );
                        }
                    }
                };
                for (wi, &word) in row_bits.iter().enumerate() {
                    let mut bits = word;
                    while bits != 0 {
                        let tz = bits.trailing_zeros() as usize;
                        let x = wi * 64 + tz;
                        if x < w {
                            flush(run_start, x, cov);
                            acc += rz.a[row_off + x];
                            cov = cov_of(acc);
                            run_start = x;
                        }
                        bits &= bits - 1;
                    }
                }
                flush(run_start, w, cov);
            } else {
                // Still advance the running sum over this row's touched
                // cells so the next visible row sees the same accumulator.
                for (wi, &word) in row_bits.iter().enumerate() {
                    let mut bits = word;
                    while bits != 0 {
                        let tz = bits.trailing_zeros() as usize;
                        let x = wi * 64 + tz;
                        if x < w {
                            acc += rz.a[row_off + x];
                        }
                        bits &= bits - 1;
                    }
                }
            }
        }
    });
}
