//! The two soft things under the wallpaper picker's cards: the stretched,
//! already blurred background and the cards' shadows. Both are pure functions
//! of the pixel's position, so rows can be drawn in any order or apart.

use super::fb::{Buf, Rect};

/// Ordered dither, in 256ths of one level.
const BAYER: [[u16; 4]; 4] = [
    [8, 136, 40, 168],
    [200, 72, 232, 104],
    [56, 184, 24, 152],
    [248, 120, 216, 88],
];

/// Source index pair and weight (1..=255, so both halves of the SIMD multiply
/// fit 16 bits) for destination pixel `i` of `n` stretched from `sn`.
fn tap(i: u32, n: u32, sn: u32) -> (u32, u32, u16) {
    let s = ((i as f32 + 0.5) * sn as f32 / n as f32 - 0.5).clamp(0.0, (sn - 1) as f32);
    let a = s as u32;
    (
        a,
        (a + 1).min(sn - 1),
        (((s - a as f32) * 256.0) as u16).clamp(1, 255),
    )
}

/// `src` pictures (`sw`×`sh`, opaque) mixed by `t` (0..=256) and stretched
/// over `rect`, bilinear and dithered, faded to `opacity`.
#[allow(clippy::too_many_arguments)]
pub fn backdrop(
    buf: &mut Buf,
    rect: Rect,
    from: &[u32],
    to: &[u32],
    sw: u32,
    sh: u32,
    t: u32,
    opacity: f32,
    replace: bool,
) {
    let n = sw as usize * sh as usize;
    let keep = (opacity.clamp(0.0, 1.0) * 256.0) as u32;
    let nothing = n == 0 || from.len() < n || to.len() < n || keep == 0;
    if nothing && !replace {
        return;
    }
    let x0 = rect.x.max(buf.x0);
    let x1 = rect.right().min(buf.w);
    let y0 = rect.y.max(buf.y0);
    let y1 = rect.bottom().min(buf.h);
    if x0 >= x1 || y0 >= y1 {
        return;
    }
    let len = (x1 - x0) as usize;
    if nothing {
        for y in y0..y1 {
            let start = ((y - buf.top) * buf.stride + x0) as usize;
            buf.px[start..start + len].fill(0);
        }
        return;
    }
    let cols: Vec<(u32, u32, u16)> = (x0..x1).map(|x| tap(x - rect.x, rect.w, sw)).collect();
    // Each weight four times over, one per channel.
    let weights: Vec<[u16; 4]> = cols.iter().map(|c| [c.2; 4]).collect();
    let t = t.min(256);
    // The source rows these output rows come from, the two pictures mixed
    // once, in 8.8 fixed point. Then each output row is one short lerp.
    let first = tap(y0 - rect.y, rect.h, sh).0 as usize;
    let end = tap(y1 - 1 - rect.y, rect.h, sh).1 as usize + 1;
    let at = first * sw as usize..end * sw as usize;
    let mixed: Vec<[u16; 4]> = from[at.clone()]
        .iter()
        .zip(&to[at])
        .map(|(&f, &g)| {
            std::array::from_fn(|c| {
                let ch = |p: u32| (p >> (8 * c)) & 0xff;
                (ch(f) * (256 - t) + ch(g) * t) as u16
            })
        })
        .collect();
    let mut line = vec![[0u16; 4]; sw as usize];
    let mut row = vec![0u32; len];
    for y in y0..y1 {
        let (a, b, wy) = tap(y - rect.y, rect.h, sh);
        let source = |r: u32| &mixed[(r as usize - first) * sw as usize..][..sw as usize];
        lerp_rows(&mut line, source(a), source(b), wy);
        stretch(
            &mut row,
            &line,
            &cols,
            &weights,
            &BAYER[(y & 3) as usize],
            x0,
        );
        let start = ((y - buf.top) * buf.stride + x0) as usize;
        let dst = &mut buf.px[start..start + len];
        if keep >= 256 {
            dst.copy_from_slice(&row);
        } else if replace {
            for (d, s) in dst.iter_mut().zip(&row) {
                *d = mix(0, *s, keep);
            }
        } else {
            for (d, s) in dst.iter_mut().zip(&row) {
                *d = mix(*d, *s, keep);
            }
        }
    }
}

/// The vertical half: `a` towards `b` by `w` (1..=255, out of 256).
fn lerp_rows(out: &mut [[u16; 4]], a: &[[u16; 4]], b: &[[u16; 4]], w: u16) {
    #[cfg(target_arch = "x86_64")]
    if is_x86_feature_detected!("avx2") {
        use std::arch::x86_64::*;
        // Four source pixels a turn; each product keeps its high half, which
        // is the product over 256 as the weights are scaled by 256.
        #[target_feature(enable = "avx2")]
        unsafe fn run(out: &mut [[u16; 4]], a: &[[u16; 4]], b: &[[u16; 4]], w: u16) -> usize {
            let wa = _mm256_set1_epi16(((256 - w) << 8) as i16);
            let wb = _mm256_set1_epi16((w << 8) as i16);
            let n = out.len().min(a.len()).min(b.len()) / 4 * 4;
            for i in (0..n).step_by(4) {
                let va = _mm256_loadu_si256(a.as_ptr().add(i).cast());
                let vb = _mm256_loadu_si256(b.as_ptr().add(i).cast());
                let v = _mm256_add_epi16(_mm256_mulhi_epu16(va, wa), _mm256_mulhi_epu16(vb, wb));
                _mm256_storeu_si256(out.as_mut_ptr().add(i).cast(), v);
            }
            n
        }
        // SAFETY: the feature was just seen.
        let done = unsafe { run(out, a, b, w) };
        return lerp_rows_scalar(&mut out[done..], &a[done..], &b[done..], w);
    }
    lerp_rows_scalar(out, a, b, w);
}

/// Each half rounded down on its own, as the SIMD one does.
fn lerp_rows_scalar(out: &mut [[u16; 4]], a: &[[u16; 4]], b: &[[u16; 4]], w: u16) {
    for ((o, a), b) in out.iter_mut().zip(a).zip(b) {
        *o = std::array::from_fn(|c| {
            ((a[c] as u32 * (256 - w as u32)) >> 8) as u16 + ((b[c] as u32 * w as u32) >> 8) as u16
        });
    }
}

/// `d` towards `s` by `k` (0..=256), all four premultiplied channels.
#[inline]
fn mix(d: u32, s: u32, k: u32) -> u32 {
    let rb = ((d & 0x00ff00ff) * (256 - k) + (s & 0x00ff00ff) * k) >> 8 & 0x00ff00ff;
    let ag = (((d >> 8) & 0x00ff00ff) * (256 - k) + ((s >> 8) & 0x00ff00ff) * k) & 0xff00ff00;
    rb | ag
}

/// The horizontal half of the bilinear stretch, `x0` being `row`'s first x.
fn stretch(
    row: &mut [u32],
    line: &[[u16; 4]],
    cols: &[(u32, u32, u16)],
    weights: &[[u16; 4]],
    dither: &[u16; 4],
    x0: u32,
) {
    #[cfg(target_arch = "x86_64")]
    if is_x86_feature_detected!("avx2") {
        // SAFETY: the feature was just seen.
        unsafe { stretch_avx2(row, line, cols, weights, dither, x0) };
        return;
    }
    let _ = weights;
    stretch_scalar(row, line, cols, dither, x0, 0);
}

fn stretch_scalar(
    row: &mut [u32],
    line: &[[u16; 4]],
    cols: &[(u32, u32, u16)],
    dither: &[u16; 4],
    x0: u32,
    from: usize,
) {
    for (i, px) in row.iter_mut().enumerate().skip(from) {
        let (a, b, w) = cols[i];
        let d = dither[(x0 as usize + i) & 3] as u32;
        let mut out = 0;
        for c in 0..4 {
            let v = (line[a as usize][c] as u32 * (256 - w as u32) >> 8)
                + (line[b as usize][c] as u32 * w as u32 >> 8);
            out |= ((v + d) >> 8).min(255) << (8 * c);
        }
        *px = out;
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn stretch_avx2(
    row: &mut [u32],
    line: &[[u16; 4]],
    cols: &[(u32, u32, u16)],
    weights: &[[u16; 4]],
    dither: &[u16; 4],
    x0: u32,
) {
    use std::arch::x86_64::*;
    // Dither per pixel, four channels each, long enough to load at any phase.
    let mut pattern = [[0u16; 4]; 8];
    for (i, p) in pattern.iter_mut().enumerate() {
        *p = [dither[i & 3]; 4];
    }
    let full = _mm256_set1_epi16(256);
    let len = row.len();
    let mut i = 0;
    // A run of destination pixels shares its source pair: broadcast it once
    // and let only the weights differ.
    while i + 4 <= len {
        let (a, b, _) = cols[i];
        let va = _mm256_set1_epi64x(std::mem::transmute::<[u16; 4], i64>(line[a as usize]));
        let vb = _mm256_set1_epi64x(std::mem::transmute::<[u16; 4], i64>(line[b as usize]));
        while i + 4 <= len && cols[i].0 == a && cols[i + 3].0 == a && cols[i + 3].1 == b {
            let w = _mm256_loadu_si256(weights.as_ptr().add(i).cast());
            let wa = _mm256_slli_epi16(_mm256_sub_epi16(full, w), 8);
            let wb = _mm256_slli_epi16(w, 8);
            let d = _mm256_loadu_si256(pattern.as_ptr().add((x0 as usize + i) & 3).cast());
            let v = _mm256_add_epi16(_mm256_mulhi_epu16(va, wa), _mm256_mulhi_epu16(vb, wb));
            let v = _mm256_srli_epi16(_mm256_adds_epu16(v, d), 8);
            let out = _mm_packus_epi16(_mm256_castsi256_si128(v), _mm256_extracti128_si256(v, 1));
            _mm_storeu_si128(row.as_mut_ptr().add(i).cast(), out);
            i += 4;
        }
        // The pixels that straddle two source pairs.
        if i + 4 <= len && cols[i].0 == a {
            let end = (i..len).find(|&k| cols[k].0 != a).unwrap_or(len);
            stretch_scalar(&mut row[..end], line, cols, dither, x0, i);
            i = end;
        }
    }
    stretch_scalar(row, line, cols, dither, x0, i);
}

/// The normal distribution's cumulative share, close enough for a shadow.
fn phi(x: f32) -> f32 {
    let t = 1.0 / (1.0 + 0.2316419 * x.abs());
    let d = 0.398_942_3 * (-x * x / 2.0).exp();
    let tail = d
        * t
        * (0.319_381_54
            + t * (-0.356_563_8 + t * (1.781_477_9 + t * (-1.821_255_9 + t * 1.330_274_4))));
    if x >= 0.0 {
        1.0 - tail
    } else {
        tail
    }
}

/// Coverage (0..=256) of a blurred run `len` long, from `-reach` to
/// `len + reach`, one entry a pixel.
fn ramp(len: u32, reach: u32) -> Vec<u32> {
    let sigma = (reach as f32 / 3.0).max(0.5);
    (0..len + 2 * reach)
        .map(|i| {
            let d = i as f32 + 0.5 - reach as f32;
            let c = phi(d / sigma) + phi((len as f32 - d) / sigma) - 1.0;
            (c.clamp(0.0, 1.0) * 256.0).round() as u32
        })
        .collect()
}

/// Both 16-bit lanes over 255, rounded; each holds at most 255 × 255.
#[inline(always)]
fn div255(x: u32) -> u32 {
    let t = x + 0x0080_0080;
    ((t + ((t >> 8) & 0x00ff_00ff)) >> 8) & 0x00ff_00ff
}

/// The colour at alpha `sa` over the premultiplied `d`. `rb` and `ag` are the
/// straight colour with 255 for its alpha, so multiplying by `sa` premultiplies
/// it; no channel's two halves can add past 255, and an opaque `d` stays so.
#[inline(always)]
fn over(d: u32, rb: u32, ag: u32, sa: u32) -> u32 {
    let keep = 255 - sa;
    let lo = div255(rb * sa) + div255((d & 0x00ff_00ff) * keep);
    let hi = div255(ag * sa) + div255(((d >> 8) & 0x00ff_00ff) * keep);
    lo | hi << 8
}

/// One run of a shadow's row: `cov` is the coverage along x, `v` down y.
#[inline(always)]
fn shade_run(
    dst: &mut [u32],
    cov: &[u32],
    v: u32,
    (rb, ag, alpha): (u32, u32, u32),
    dither: &[u16; 4],
    x: usize,
) {
    for (i, (d, &h)) in dst.iter_mut().zip(cov).enumerate() {
        // The alpha in 256ths of a level, dithered to whole ones, so the
        // falloff has no steps.
        let fine = (alpha * ((h * v) >> 4)) >> 4;
        let sa = (fine + dither[(x + i) & 3] as u32) >> 8;
        *d = over(*d, rb, ag, sa);
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn shade_run_avx2(
    dst: &mut [u32],
    cov: &[u32],
    v: u32,
    color: (u32, u32, u32),
    dither: &[u16; 4],
    x: usize,
) {
    shade_run(dst, cov, v, color, dither, x);
}

/// The soft shadow of the slanted box `rect`, shifted down `dy`, fading out
/// over `blur` px. The part the card itself will cover is left alone.
pub fn shadow(buf: &mut Buf, rect: Rect, skew: f32, blur: f32, dy: f32, color: [u8; 4]) {
    let reach = blur.max(0.0).round() as u32;
    let skew = skew.max(0.0);
    let wide = (rect.w as f32 - skew).round().max(0.0) as u32;
    if color[3] == 0 || wide == 0 || rect.h == 0 {
        return;
    }
    let across = ramp(wide, reach);
    let down = ramp(rect.h, reach);
    // Straight colour, premultiplied per pixel by the alpha there.
    let rb = (color[0] as u32) << 16 | color[2] as u32;
    let ag = 0x00ff_0000 | color[1] as u32;
    let alpha = color[3] as u32;
    let shift = dy.round() as i64;
    let top = rect.y as i64 + shift - reach as i64;
    let y_lo = top.max(buf.y0 as i64);
    let y_hi = (top + down.len() as i64).min(buf.h as i64);
    for y in y_lo..y_hi {
        let v = down[(y - top) as usize];
        if v == 0 {
            continue;
        }
        // The slanted sides' left end on this row, of the shifted box and of
        // the card above it.
        let lean = |y: i64| skew * (1.0 - (y as f32 + 0.5 - rect.y as f32) / rect.h as f32);
        let left = (rect.x as f32 + lean(y - shift)).round() as i64 - reach as i64;
        let lo = left.max(buf.x0 as i64);
        let hi = (left + across.len() as i64).min(buf.w as i64);
        if lo >= hi {
            continue;
        }
        let inside = y > rect.y as i64 && y + 1 < rect.bottom() as i64;
        let (skip_lo, skip_hi) = if inside {
            let edge = rect.x as f32 + lean(y);
            (
                (edge.ceil() as i64 + 2).clamp(lo, hi),
                ((edge + wide as f32) as i64 - 2).clamp(lo, hi),
            )
        } else {
            (hi, hi)
        };
        let row = (y as u32 - buf.top) as usize * buf.stride as usize;
        let dither = &BAYER[(y & 3) as usize];
        for (a, b) in [(lo, skip_lo), (skip_hi.max(skip_lo), hi)] {
            if a >= b {
                continue;
            }
            let dst = &mut buf.px[row + a as usize..row + b as usize];
            let cov = &across[(a - left) as usize..(b - left) as usize];
            #[cfg(target_arch = "x86_64")]
            if is_x86_feature_detected!("avx2") {
                // SAFETY: the feature was just seen.
                unsafe { shade_run_avx2(dst, cov, v, (rb, ag, alpha), dither, a as usize) };
                continue;
            }
            shade_run(dst, cov, v, (rb, ag, alpha), dither, a as usize);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::render::fb::Framebuf;

    fn noise(n: usize, seed: u32) -> Vec<u32> {
        let mut s = seed;
        (0..n)
            .map(|_| {
                s = s.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                0xff00_0000 | s >> 8
            })
            .collect()
    }

    #[cfg(target_arch = "x86_64")]
    #[test]
    fn the_simd_stretch_matches_the_scalar_one() {
        if !is_x86_feature_detected!("avx2") {
            return;
        }
        for (sw, n, x0) in [
            (8u32, 131u32, 0u32),
            (320, 2560, 3),
            (33, 33, 1),
            (64, 17, 2),
        ] {
            let line: Vec<[u16; 4]> = noise(sw as usize, sw)
                .iter()
                .map(|p| p.to_le_bytes().map(|b| b as u16 * 256))
                .collect();
            let cols: Vec<_> = (0..n).map(|x| tap(x, n, sw)).collect();
            let weights: Vec<[u16; 4]> = cols.iter().map(|c| [c.2; 4]).collect();
            let mut simd = vec![0; n as usize];
            let mut scalar = simd.clone();
            unsafe { stretch_avx2(&mut simd, &line, &cols, &weights, &BAYER[1], x0) };
            stretch_scalar(&mut scalar, &line, &cols, &BAYER[1], x0, 0);
            assert_eq!(simd, scalar, "{sw} to {n}");
        }
    }

    #[test]
    fn a_flat_backdrop_stays_flat_and_opaque() {
        let mut fb = Framebuf::new(100, 40);
        let src = vec![0xff20_4060; 16 * 9];
        let rect = Rect::new(0, 0, 100, 40);
        backdrop(&mut fb.view(), rect, &src, &src, 16, 9, 77, 1.0, false);
        assert_eq!(fb.count_where(|p| p == 0xff20_4060), 100 * 40);
    }

    #[test]
    fn the_shadow_falls_off_outward_and_spares_the_card() {
        let mut fb = Framebuf::new(200, 160);
        fb.view().fill(0xffff_ffff);
        let card = Rect::new(60, 40, 80, 60);
        shadow(&mut fb.view(), card, 0.0, 30.0, 0.0, [0, 0, 0, 120]);
        let red = |x: u32, y: u32| (fb.pixel(x, y) >> 16) & 0xff;
        assert_eq!(red(100, 70), 255, "under the card nothing is drawn");
        assert_eq!(red(10, 70), 255, "past the reach");
        let steps: Vec<u32> = (30..60).map(|x| red(x, 70)).collect();
        assert!(steps.windows(2).all(|w| w[1] <= w[0] + 1), "{steps:?}");
        assert!(steps[29] < 210 && steps[0] >= 254, "{steps:?}");
    }

    #[test]
    fn a_translucent_shadow_keeps_premultiplied_pixels() {
        let card = Rect::new(60, 40, 80, 60);
        for bg in [0xffff_ffff, 0xff80_8080, 0, 0x8040_2010] {
            for color in [[0, 0, 0, 140], [200, 40, 40, 140], [255, 255, 255, 255]] {
                let mut fb = Framebuf::new(200, 160);
                fb.view().fill(bg);
                shadow(&mut fb.view(), card, 20.0, 34.0, 14.0, color);
                let bad = fb.count_where(|p| {
                    let a = p >> 24;
                    let above = [16, 8, 0].iter().any(|s| (p >> s) & 0xff > a);
                    above || a < bg >> 24
                });
                assert_eq!(bad, 0, "{color:?} on {bg:08x}");
            }
        }
        // A red shadow at about half alpha is half red, not full.
        let mut fb = Framebuf::new(200, 160);
        shadow(&mut fb.view(), card, 0.0, 30.0, 40.0, [255, 0, 0, 128]);
        let p = fb.pixel(100, 120);
        assert_eq!(p >> 24, (p >> 16) & 0xff, "{p:08x}");
        assert!((110..=129).contains(&(p >> 24)), "{p:08x}");
    }
}
