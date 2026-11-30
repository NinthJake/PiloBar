//! Bar chrome silhouettes: Rounded, S-curve and Bevel.
//!
//! Ported from Pilo's `widgets/BarShape.qml`: every silhouette is sampled into
//! a polygon with the same segment structure, in "body space" whose body is
//! `0..w` and whose flare reaches to `-reach .. w + reach`.

use crate::config::ShapeKind;
use crate::ui::scene::Corners;

const SEG_PROFILE: usize = 12;
const SEG_FILLET: usize = 8;

fn line(out: &mut Vec<(f32, f32)>, x0: f32, y0: f32, x1: f32, y1: f32, n: usize) {
    for i in 1..=n {
        let t = i as f32 / n as f32;
        out.push((x0 + (x1 - x0) * t, y0 + (y1 - y0) * t));
    }
}

/// SVG-style endpoint arc (large-arc = 0), excluding the start point.
#[allow(clippy::too_many_arguments)]
fn arc(
    out: &mut Vec<(f32, f32)>,
    x1: f32,
    y1: f32,
    x2: f32,
    y2: f32,
    r: f32,
    sweep: bool,
    n: usize,
) {
    let dx = (x1 - x2) / 2.0;
    let dy = (y1 - y2) / 2.0;
    let d2 = dx * dx + dy * dy;
    if r <= 0.01 || d2 < 1e-8 {
        return line(out, x1, y1, x2, y2, n);
    }
    let mut rr = r * r;
    let mut r = r;
    if d2 > rr {
        rr = d2;
        r = d2.sqrt();
    }
    let f = (if sweep { 1.0 } else { -1.0 }) * ((rr - d2) / d2).max(0.0).sqrt();
    let cx = (x1 + x2) / 2.0 + f * dy;
    let cy = (y1 + y2) / 2.0 - f * dx;
    let a1 = (y1 - cy).atan2(x1 - cx);
    let a2 = (y2 - cy).atan2(x2 - cx);
    let mut d = a2 - a1;
    if sweep && d < 0.0 {
        d += std::f32::consts::TAU;
    } else if !sweep && d > 0.0 {
        d -= std::f32::consts::TAU;
    }
    for i in 1..=n {
        let a = a1 + d * i as f32 / n as f32;
        out.push((cx + r * a.cos(), cy + r * a.sin()));
    }
}

/// Sample a silhouette. `flare` 0..1.2 scales the cove/bevel (auto-hide).
/// `radius` is the corner rounding; `radii` carries per-corner radii before
/// the docked-edge rules are applied. The returned points are in drawing
/// space: shift by `-reach` in x to place the body at `0..w`.
#[allow(clippy::too_many_arguments)]
pub fn outline(
    kind: ShapeKind,
    w: f32,
    h: f32,
    radius: f32,
    radii: Corners,
    flare: f32,
    on_top: bool,
    dock_l: bool,
    dock_r: bool,
) -> (Vec<(f32, f32)>, f32) {
    let reach = h.max(0.0);
    if w <= 0.0 || h <= 0.0 || reach <= 0.0 {
        return (Vec::new(), reach);
    }
    let flare = flare.clamp(0.0, 1.2);
    let cove = radius.min(h / 2.0) * flare;
    let o = match kind {
        ShapeKind::Bevel => h * flare,
        ShapeKind::SCurve => cove,
        ShapeKind::Rounded => 0.0,
    };

    // The free (non-docked) edge is the bottom for a top bar.
    let mut fl = if on_top { radii.bl } else { radii.tl };
    let mut fr = if on_top { radii.br } else { radii.tr };
    if kind == ShapeKind::Bevel {
        fl = if dock_l {
            (fl * 2.4142136).min(h) * flare
        } else {
            0.0
        };
        fr = if dock_r {
            (fr * 2.4142136).min(h) * flare
        } else {
            0.0
        };
    }
    const K: f32 = 0.2928932;
    const M: f32 = 0.4142136;

    let mut pts: Vec<(f32, f32)> = Vec::new();
    pts.push((if dock_l && o > 0.0 { -o } else { 0.0 }, 0.0));

    // Left edge: docked corner down to the free edge.
    match kind {
        ShapeKind::Bevel if dock_l => {
            let fx = -fl * K;
            let fy = h - fl * K;
            let x0 = pts[0].0;
            line(&mut pts, x0, 0.0, fx, fy, SEG_PROFILE);
            arc(&mut pts, fx, fy, fl * M, h, fl, false, SEG_FILLET);
        }
        ShapeKind::SCurve if dock_l && o > 0.0 => {
            let n_arc = (SEG_PROFILE as f32 * 0.62).round() as usize;
            arc(&mut pts, -o, 0.0, 0.0, cove, cove, true, n_arc);
            line(&mut pts, 0.0, cove, 0.0, h - fl, SEG_PROFILE - n_arc);
            arc(&mut pts, 0.0, h - fl, fl, h, fl, false, SEG_FILLET);
        }
        _ => {
            line(&mut pts, 0.0, 0.0, 0.0, h - fl, SEG_PROFILE);
            arc(&mut pts, 0.0, h - fl, fl, h, fl, false, SEG_FILLET);
        }
    }

    // Free edge.
    pts.push((w - if kind == ShapeKind::Bevel { fr * M } else { fr }, h));

    // Right edge: free edge back up to the docked corner.
    match kind {
        ShapeKind::Bevel if dock_r => {
            let fx = w + fr * K;
            let fy = h - fr * K;
            arc(&mut pts, w - fr * M, h, fx, fy, fr, false, SEG_FILLET);
            line(&mut pts, fx, fy, w + o, 0.0, SEG_PROFILE);
        }
        ShapeKind::SCurve if dock_r && o > 0.0 => {
            let n_line = (SEG_PROFILE as f32 * 0.38).round() as usize;
            arc(&mut pts, w - fr, h, w, h - fr, fr, false, SEG_FILLET);
            line(&mut pts, w, h - fr, w, cove, n_line);
            arc(
                &mut pts,
                w,
                cove,
                w + o,
                0.0,
                cove,
                true,
                SEG_PROFILE - n_line,
            );
        }
        _ => {
            arc(&mut pts, w - fr, h, w, h - fr, fr, false, SEG_FILLET);
            line(&mut pts, w, h - fr, w, 0.0, SEG_PROFILE);
        }
    }

    if !on_top {
        for p in &mut pts {
            p.1 = h - p.1;
        }
    }
    for p in &mut pts {
        p.0 += reach;
    }
    (pts, reach)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn outlines_stay_inside_the_drawing_box() {
        for kind in [ShapeKind::Rounded, ShapeKind::SCurve, ShapeKind::Bevel] {
            let (pts, reach) = outline(
                kind,
                300.0,
                32.0,
                15.0,
                Corners {
                    tl: 0.0,
                    tr: 0.0,
                    br: 12.0,
                    bl: 12.0,
                },
                1.0,
                true,
                true,
                true,
            );
            assert!(!pts.is_empty());
            for (x, y) in pts {
                assert!(
                    x >= -0.01 && x <= 300.0 + 2.0 * reach + 0.01,
                    "{kind:?}: x {x}"
                );
                assert!(y >= -0.01 && y <= 32.01, "{kind:?}: y {y}");
            }
        }
    }

    #[test]
    fn flare_retracts_to_a_plain_block() {
        let (a, _) = outline(
            ShapeKind::Bevel,
            100.0,
            32.0,
            0.0,
            Corners::default(),
            1.0,
            true,
            true,
            true,
        );
        let (b, _) = outline(
            ShapeKind::Bevel,
            100.0,
            32.0,
            0.0,
            Corners::default(),
            0.0,
            true,
            true,
            true,
        );
        let min_a = a.iter().map(|p| p.0).fold(f32::MAX, f32::min);
        let min_b = b.iter().map(|p| p.0).fold(f32::MAX, f32::min);
        assert!(
            min_a < min_b,
            "flare reaches further out: {min_a} vs {min_b}"
        );
    }
}
