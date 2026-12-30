//! The bar's launcher mark, "Two orbits": a pill and a dot over a dot and a
//! pill. Opening swings all four half way round the centre, the dots first on
//! a tight inner ring, the pills after them stretched into dashes on a wide
//! one, and they morph back. The mark is point-symmetric, so open has the
//! shape of rest and only the colour and disc tell them apart.
//!
//! The geometry is pure, in px of an 18 px box centred on (9, 9).

use crate::ui::anim::Anim;
use crate::ui::scene::{Node, ShapeNode};

/// The box the mark is laid out in.
const BOX: f32 = 18.0;
const CENTRE: f32 = BOX / 2.0;
/// Pressed: the whole mark this much smaller.
const PRESS: f32 = 0.14;
/// Degrees a hovered mark leans.
const HINT: f32 = 11.0;
/// Segments per rounded corner.
const ARC: usize = 18;

/// One piece of the first form, by its centre.
struct Rest {
    cx: f32,
    cy: f32,
    w: f32,
    h: f32,
    pill: bool,
}

const fn piece(cx: f32, cy: f32, w: f32, pill: bool) -> Rest {
    Rest {
        cx,
        cy,
        w,
        h: 6.0,
        pill,
    }
}

const REST: [Rest; 4] = [
    piece(5.5, 5.0, 9.0, true),
    piece(14.0, 5.0, 6.0, false),
    piece(4.0, 13.0, 6.0, false),
    piece(12.5, 13.0, 9.0, true),
];

/// A rounded rect by its centre, turned by `deg` about it.
#[derive(Clone, Copy, Debug)]
pub struct Part {
    pub cx: f32,
    pub cy: f32,
    pub w: f32,
    pub h: f32,
    pub r: f32,
    pub deg: f32,
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

fn smooth(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// The mark `p` of the way open (0 rest, 1 open; a spring's overshoot carries
/// on round the ring), hovered by `hover` and pressed by `press` (0..1).
pub fn pose(p: f32, hover: f32, press: f32) -> [Part; 4] {
    // Extra turn: the overshoot, and the hover lean, which fades out on the way.
    let past = if p < 0.0 { p } else { (p - 1.0).max(0.0) };
    let extra = 180.0 * past + HINT * hover * (1.0 - smooth(0.0, 0.2, p) - smooth(0.8, 1.0, p));
    // How far changed from the first form: there and back again.
    let m = smooth(0.0, 0.36, p) * (1.0 - smooth(0.64, 1.0, p));
    let s = 1.0 - PRESS * press;
    REST.each_ref().map(|e| {
        let (dx, dy) = (e.cx - CENTRE, e.cy - CENTRE);
        let r0 = dx.hypot(dy);
        let a0 = dy.atan2(dx).to_degrees();
        // The dots go first.
        let t = if e.pill {
            smooth(0.1, 0.92, p)
        } else {
            smooth(0.0, 0.76, p)
        };
        let a = (a0 + 180.0 * t + extra).to_radians();
        let (rad, w, h, deg) = if e.pill {
            // Turned to lie along the ring while changed.
            let lie = (a0 + 90.0 + 270.0) % 180.0 - 90.0;
            (
                lerp(r0, 8.2, m),
                lerp(e.w, 8.4, m),
                lerp(e.h, 2.8, m),
                180.0 * t + lie * m + extra * m,
            )
        } else {
            let size = lerp(e.w, 3.6, m);
            (lerp(r0, 2.7, m), size, size, 0.0)
        };
        Part {
            cx: CENTRE + s * rad * a.cos(),
            cy: CENTRE + s * rad * a.sin(),
            w: s * w,
            h: s * h,
            r: s * w.min(h) / 2.0,
            deg,
        }
    })
}

/// The outline of a part, as a closed polygon.
pub fn outline(p: &Part) -> Vec<(f32, f32)> {
    let (hw, hh) = (p.w / 2.0, p.h / 2.0);
    let r = p.r.min(hw).min(hh).max(0.0);
    let (sin, cos) = p.deg.to_radians().sin_cos();
    let mut out = Vec::with_capacity(4 * (ARC + 1));
    for (sx, sy, from) in [
        (-1.0, -1.0, 180.0_f32),
        (1.0, -1.0, 270.0),
        (1.0, 1.0, 0.0),
        (-1.0, 1.0, 90.0),
    ] {
        for i in 0..=ARC {
            let q = (from + 90.0 * i as f32 / ARC as f32).to_radians();
            let x = sx * (hw - r) + r * q.cos();
            let y = sy * (hh - r) + r * q.sin();
            out.push((p.cx + x * cos - y * sin, p.cy + x * sin + y * cos));
        }
    }
    out
}

/// One bar's mark in motion: each value is a spring that keeps its velocity
/// when turned round.
#[derive(Clone, Copy)]
pub struct Mark {
    open: Anim,
    hover: Anim,
    press: Anim,
}

impl Default for Mark {
    fn default() -> Self {
        let fast = Anim::spring(0.0, 340.0, 1.0);
        Self {
            open: Anim::spring(0.0, 120.0, 0.84),
            hover: fast,
            press: fast,
        }
    }
}

impl Mark {
    pub fn active(&self) -> bool {
        self.open.is_active() || self.hover.is_active() || self.press.is_active()
    }

    /// Head for the given state. `scale` is the motion setting's; with motion
    /// off (0) nothing travels. True when the drawing changed, the landing
    /// frame included.
    pub fn follow(&mut self, open: bool, hover: bool, press: bool, dt: f32, scale: f32) -> bool {
        let to = |on: bool| f32::from(u8::from(on && scale > 0.0));
        let mut moved = self.open.follow(to(open), dt, scale);
        moved |= self.hover.follow(to(hover), dt, scale);
        moved |= self.press.follow(to(press), dt, scale);
        moved
    }

    /// The mark as it is now, centred in a `cell` px square.
    pub fn nodes(&self, cell: u32, ink: crate::config::Rgba) -> Vec<Node> {
        let origin = (cell as f32 - BOX) / 2.0;
        pose(self.open.value(), self.hover.value(), self.press.value())
            .iter()
            .map(|part| {
                let points = outline(part)
                    .into_iter()
                    .map(|(x, y)| (x + origin, y + origin))
                    .collect();
                ShapeNode::new(points, cell, cell, ink).into()
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Parts as sorted `[cx, cy, w, h]`, turned to 0..180 so that two ways of
    /// drawing one shape compare equal.
    fn shape(parts: [Part; 4]) -> Vec<[f32; 5]> {
        let mut v: Vec<[f32; 5]> = parts
            .iter()
            .map(|p| {
                let deg = p.deg.rem_euclid(180.0);
                let deg = if deg > 179.99 { 0.0 } else { deg };
                [p.cx, p.cy, p.w, p.h, deg]
            })
            .collect();
        v.sort_by(|a, b| (a[1], a[0]).partial_cmp(&(b[1], b[0])).unwrap());
        v
    }

    fn assert_same(a: [Part; 4], b: [Part; 4]) {
        for (a, b) in shape(a).iter().zip(shape(b).iter()) {
            for (x, y) in a.iter().zip(b) {
                assert!((x - y).abs() < 1e-3, "{a:?} != {b:?}");
            }
        }
    }

    #[test]
    fn rest_is_the_first_form_on_whole_pixels() {
        let want = [
            [1.0, 2.0, 9.0, 6.0],
            [11.0, 2.0, 6.0, 6.0],
            [1.0, 10.0, 6.0, 6.0],
            [8.0, 10.0, 9.0, 6.0],
        ];
        for (p, w) in pose(0.0, 0.0, 0.0).iter().zip(want) {
            let got = [p.cx - p.w / 2.0, p.cy - p.h / 2.0, p.w, p.h];
            for (g, w) in got.iter().zip(w) {
                assert!((g - w).abs() < 1e-3, "{got:?} != {w}");
            }
            assert_eq!(p.r, 3.0);
        }
    }

    #[test]
    fn open_is_identical_to_rest() {
        assert_same(pose(1.0, 0.0, 0.0), pose(0.0, 0.0, 0.0));
    }

    #[test]
    fn every_piece_travels_half_a_turn() {
        let angle = |p: &Part| (p.cy - CENTRE).atan2(p.cx - CENTRE).to_degrees();
        let mut last = pose(0.0, 0.0, 0.0).map(|p| angle(&p));
        let mut travel = [0.0_f32; 4];
        for i in 1..=200 {
            let now = pose(i as f32 / 200.0, 0.0, 0.0).map(|p| angle(&p));
            for k in 0..4 {
                let step = (now[k] - last[k] + 540.0) % 360.0 - 180.0;
                assert!(step >= -1e-3, "piece {k} turned back");
                travel[k] += step;
            }
            last = now;
        }
        for t in travel {
            assert!((t - 180.0).abs() < 0.01, "{travel:?}");
        }
    }

    fn segment(p: (f32, f32), a: (f32, f32), b: (f32, f32)) -> f32 {
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let len = dx * dx + dy * dy;
        let t = if len > 0.0 {
            (((p.0 - a.0) * dx + (p.1 - a.1) * dy) / len).clamp(0.0, 1.0)
        } else {
            0.0
        };
        (p.0 - a.0 - t * dx).hypot(p.1 - a.1 - t * dy)
    }

    fn inside(p: (f32, f32), poly: &[(f32, f32)]) -> bool {
        let mut odd = false;
        for (i, a) in poly.iter().enumerate() {
            let b = poly[(i + 1) % poly.len()];
            if (a.1 > p.1) != (b.1 > p.1) && p.0 < a.0 + (p.1 - a.1) / (b.1 - a.1) * (b.0 - a.0) {
                odd = !odd;
            }
        }
        odd
    }

    /// The distance between two outlines, negative when they overlap.
    fn gap(a: &[(f32, f32)], b: &[(f32, f32)]) -> f32 {
        let mut d = f32::MAX;
        for (p, q) in [(a, b), (b, a)] {
            for &v in p {
                if inside(v, q) {
                    return -1.0;
                }
                for i in 0..q.len() {
                    d = d.min(segment(v, q[i], q[(i + 1) % q.len()]));
                }
            }
        }
        d
    }

    #[test]
    fn nothing_collides_or_leaves_the_cell_anywhere() {
        // Past both ends for the spring's overshoot, and every mix of hover
        // and press, as a turn-round midway can meet any of them.
        for i in -20..=220 {
            let p = i as f32 / 200.0;
            for (hover, press) in [(0.0, 0.0), (0.5, 0.0), (1.0, 0.0), (1.0, 1.0)] {
                let parts = pose(p, hover, press).map(|part| outline(&part));
                for (i, a) in parts.iter().enumerate() {
                    for &(x, y) in a {
                        let reach = (x - CENTRE).abs().max((y - CENTRE).abs());
                        assert!(reach < 16.0, "reach {reach} at p={p}");
                    }
                    for b in &parts[i + 1..] {
                        let g = gap(a, b);
                        assert!(g > 0.3, "gap {g} at p={p} hover={hover} press={press}");
                    }
                }
            }
        }
    }

    fn drawn(m: &Mark) -> [Part; 4] {
        pose(m.open.value(), m.hover.value(), m.press.value())
    }

    /// The farthest any piece's centre moved.
    fn moved(a: [Part; 4], b: [Part; 4]) -> f32 {
        a.iter()
            .zip(&b)
            .map(|(a, b)| (a.cx - b.cx).hypot(a.cy - b.cy))
            .fold(0.0, f32::max)
    }

    #[test]
    fn turning_round_midway_does_not_jump_and_comes_to_rest() {
        let mut m = Mark::default();
        let dt = 1.0 / 240.0;
        let mut frames = 0;
        for _ in 0..40 {
            m.follow(true, false, false, dt, 1.0);
        }
        assert!(m.open.value() > 0.1 && m.open.value() < 0.9);
        let before = drawn(&m);
        m.follow(false, false, false, dt, 1.0);
        assert!(moved(before, drawn(&m)) < 0.8);
        while m.active() {
            let before = drawn(&m);
            m.follow(false, false, false, dt, 1.0);
            assert!(moved(before, drawn(&m)) < 0.8);
            frames += 1;
            assert!(frames < 960, "never settles");
        }
        assert_same(drawn(&m), pose(0.0, 0.0, 0.0));
        assert!(!m.follow(false, false, false, dt, 1.0), "moves at rest");
    }

    #[test]
    fn the_landing_frame_reports_a_change() {
        let mut m = Mark::default();
        let mut last = drawn(&m);
        for _ in 0..600 {
            let changed = m.follow(true, false, false, 1.0 / 60.0, 1.0);
            let now = drawn(&m);
            assert!(changed || moved(last, now) == 0.0);
            last = now;
        }
        assert_eq!(m.open.value(), 1.0);
    }

    #[test]
    fn motion_off_moves_nothing() {
        let mut m = Mark::default();
        assert!(!m.follow(true, true, true, 0.016, 0.0));
        assert!(!m.active());
    }

    #[test]
    fn the_mark_sits_in_the_middle_of_its_cell() {
        let nodes = Mark::default().nodes(32, [255; 4]);
        let (mut lo, mut hi) = ((f32::MAX, f32::MAX), (f32::MIN, f32::MIN));
        for n in &nodes {
            let Node::Shape(s) = n else {
                panic!("not a shape")
            };
            for &(x, y) in s.points.iter() {
                lo = (lo.0.min(x), lo.1.min(y));
                hi = (hi.0.max(x), hi.1.max(y));
            }
        }
        assert!((lo.0 + hi.0 - 32.0).abs() < 1e-3, "{lo:?} {hi:?}");
        assert!((lo.1 + hi.1 - 32.0).abs() < 1e-3, "{lo:?} {hi:?}");
    }
}
