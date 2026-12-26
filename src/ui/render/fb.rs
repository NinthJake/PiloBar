//! Premultiplied-ARGB framebuffer primitives.
//!
//! This is the lowest layer of the renderer and is pure: no Wayland, no
//! allocation in the hot path. Pixels are `0xAARRGGBB` premultiplied, which
//! is what `wl_shm` `ARGB8888` requires. Everything here is unit-testable
//! without a compositor.
//!
//! Foundational primitive library — some ops exist for API completeness
//! before callers need them, so dead-code lints are muted.

use std::sync::OnceLock;

/// A premultiplied ARGB pixel: `0xAARRGGBB`.
pub type Premul = u32;

/// An integer rectangle in surface coordinates. Used for layout and damage.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Rect {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

impl Rect {
    pub const fn new(x: u32, y: u32, w: u32, h: u32) -> Self {
        Self { x, y, w, h }
    }
    pub const fn right(&self) -> u32 {
        self.x + self.w
    }
    pub const fn bottom(&self) -> u32 {
        self.y + self.h
    }
    /// The overlap of two rects (empty -> zero size at `a`'s corner).
    pub fn intersect(a: Rect, b: Rect) -> Rect {
        let x = a.x.max(b.x);
        let y = a.y.max(b.y);
        let r = a.right().min(b.right()).max(x);
        let bo = a.bottom().min(b.bottom()).max(y);
        Rect::new(x, y, r - x, bo - y)
    }

    /// The smallest rect covering both (their union bounding box).
    pub fn union(a: Rect, b: Rect) -> Rect {
        let x = a.x.min(b.x);
        let y = a.y.min(b.y);
        let r = a.right().max(b.right());
        let bo = a.bottom().max(b.bottom());
        Rect::new(x, y, r - x, bo - y)
    }
}

/// Convert plain RGBA to premultiplied ARGB.
pub const fn premul(rgba: [u8; 4]) -> Premul {
    let [r, g, b, a] = rgba;
    (a as Premul) << 24
        | (r as Premul * a as Premul / 255) << 16
        | (g as Premul * a as Premul / 255) << 8
        | (b as Premul * a as Premul / 255)
}

#[cfg(test)]
/// Pack plain RGBA as a *straight* (non-premultiplied) color at full alpha.
/// This is the source form [`Buf::blend_cov`] expects: raw channels with
/// alpha 255, letting a separate coverage byte carry the effective alpha.
pub const fn straight(rgba: [u8; 4]) -> Premul {
    let [r, g, b, _] = rgba;
    0xFF << 24 | (r as Premul) << 16 | (g as Premul) << 8 | b as Premul
}

/// A mutable view into one rectangular region of a framebuffer.
///
/// Obtained either from an owned [`Framebuf`] (tests, offscreen) or by
/// wrapping a `wl_shm` mapping (production). `stride` is in pixels.
/// `r` (layout coordinates) at scale `s`, rounded outward to whole pixels.
pub fn scale_rect_out(r: Rect, s: f32) -> Rect {
    if (s - 1.0).abs() < 1e-4 {
        return r;
    }
    let x0 = (r.x as f32 * s).floor() as u32;
    let y0 = (r.y as f32 * s).floor() as u32;
    let x1 = (r.right() as f32 * s).ceil() as u32;
    let y1 = (r.bottom() as f32 * s).ceil() as u32;
    Rect::new(x0, y0, x1 - x0, y1 - y0)
}

/// `r` (pixels) back in layout coordinates at scale `s`, rounded outward.
pub fn unscale_rect_out(r: Rect, s: f32) -> Rect {
    if (s - 1.0).abs() < 1e-4 {
        return r;
    }
    let x0 = (r.x as f32 / s).floor() as u32;
    let y0 = (r.y as f32 / s).floor() as u32;
    let x1 = (r.right() as f32 / s).ceil() as u32;
    let y1 = (r.bottom() as f32 / s).ceil() as u32;
    Rect::new(x0, y0, x1 - x0, y1 - y0)
}

pub struct Buf<'a> {
    pub px: &'a mut [u32],
    /// Exclusive right/bottom bound of what may be drawn (the surface size,
    /// or a clip rect's right/bottom).
    pub w: u32,
    pub h: u32,
    pub stride: u32,
    /// Inclusive left/top bound of what may be drawn (0, or a clip's origin).
    pub x0: u32,
    pub y0: u32,
    /// UI scale: the pixels are this many times the layout's coordinates.
    /// `clipped` / `shift_up` take layout coordinates and the scene
    /// renderer scales what it draws; primitives work in pixels (the
    /// renderer hands them an unscaled view).
    pub s: f32,
    /// The row `px` starts at: 0 except in a band of [`Buf::bands`].
    pub top: u32,
}

/// Reusable per-blit tap tables (no allocation per frame).
struct CoverTaps {
    x0: Vec<i32>,
    x1: Vec<i32>,
    wx: Vec<i32>,
    rows: Vec<(u32, u32, u32)>,
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn cover_lerp8(
    a: std::arch::x86_64::__m256i,
    b: std::arch::x86_64::__m256i,
    w: std::arch::x86_64::__m256i,
) -> std::arch::x86_64::__m256i {
    use std::arch::x86_64::*;
    let mask = _mm256_set1_epi32(0x00ff00ff);
    let ag_mask = _mm256_set1_epi32(0xff00ff00u32 as i32);
    let inv = _mm256_sub_epi32(_mm256_set1_epi32(256), w);
    let a_rb = _mm256_and_si256(a, mask);
    let b_rb = _mm256_and_si256(b, mask);
    let rb = _mm256_srli_epi32(
        _mm256_add_epi32(_mm256_mullo_epi32(a_rb, inv), _mm256_mullo_epi32(b_rb, w)),
        8,
    );
    let rb = _mm256_and_si256(rb, mask);
    let a_ag = _mm256_and_si256(_mm256_srli_epi32(a, 8), mask);
    let b_ag = _mm256_and_si256(_mm256_srli_epi32(b, 8), mask);
    let ag = _mm256_and_si256(
        _mm256_add_epi32(_mm256_mullo_epi32(a_ag, inv), _mm256_mullo_epi32(b_ag, w)),
        ag_mask,
    );
    _mm256_or_si256(rb, ag)
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn blend4_avx(
    c: std::arch::x86_64::__m128i,
    d: std::arch::x86_64::__m128i,
    cov_v: std::arch::x86_64::__m128i,
) -> std::arch::x86_64::__m128i {
    use std::arch::x86_64::*;
    let zero = _mm_setzero_si128();
    let one = _mm_set1_epi16(1);
    let c257 = _mm_set1_epi16(257);
    let c255 = _mm_set1_epi16(255);
    let apply = |cc: __m128i, dd: __m128i| -> __m128i {
        let mul = |x: __m128i, k: __m128i| -> __m128i {
            let p = _mm_add_epi16(_mm_mullo_epi16(x, k), one);
            _mm_mulhi_epu16(p, c257)
        };
        let sc = mul(cc, cov_v);
        let sa = _mm_shufflehi_epi16(_mm_shufflelo_epi16(sc, 0xFF), 0xFF);
        let inv = _mm_sub_epi16(c255, sa);
        let db = mul(dd, inv);
        _mm_add_epi16(sc, db)
    };
    let lo = apply(_mm_unpacklo_epi8(c, zero), _mm_unpacklo_epi8(d, zero));
    let hi = apply(_mm_unpackhi_epi8(c, zero), _mm_unpackhi_epi8(d, zero));
    _mm_packus_epi16(lo, hi)
}

/// Blend 4 opaque premultiplied source pixels (`c` alpha 255) over `d` with
/// a constant coverage `cov`: `out = c*cov/255 + d*(255-cov)/255` per channel.
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn blend4_opaque_avx(
    c: std::arch::x86_64::__m128i,
    d: std::arch::x86_64::__m128i,
    cov_v: std::arch::x86_64::__m128i,
    inv_v: std::arch::x86_64::__m128i,
) -> std::arch::x86_64::__m128i {
    use std::arch::x86_64::*;
    let zero = _mm_setzero_si128();
    let one = _mm_set1_epi16(1);
    let c257 = _mm_set1_epi16(257);
    let mul = |x: __m128i, k: __m128i| -> __m128i {
        let p = _mm_add_epi16(_mm_mullo_epi16(x, k), one);
        _mm_mulhi_epu16(p, c257)
    };
    let half = |cc: __m128i, dd: __m128i| -> __m128i {
        let sc = mul(cc, cov_v);
        let db = mul(dd, inv_v);
        _mm_add_epi16(sc, db)
    };
    let lo = half(_mm_unpacklo_epi8(c, zero), _mm_unpacklo_epi8(d, zero));
    let hi = half(_mm_unpackhi_epi8(c, zero), _mm_unpackhi_epi8(d, zero));
    _mm_packus_epi16(lo, hi)
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
#[allow(clippy::too_many_arguments)]
unsafe fn blit_cover_avx2(
    dst: &mut [u32],
    stride: usize,
    buf_x0: u32,
    buf_y0: u32,
    buf_w: u32,
    buf_h: u32,
    buf_top: u32,
    r: Rect,
    clip: Option<Rect>,
    src: &[u32],
    sw: u32,
    taps: &CoverTaps,
    eff: u8,
    skew: f32,
    window: f32,
) {
    use std::arch::x86_64::*;
    let y_lo = r.y.max(buf_y0).max(clip.map_or(0, |c| c.y));
    let y_hi = r
        .bottom()
        .min(buf_h)
        .min(clip.map_or(u32::MAX, |c| c.bottom()));
    let x_lo_base = r.x.max(buf_x0).max(clip.map_or(0, |c| c.x));
    let x_hi_base = r
        .right()
        .min(buf_w)
        .min(clip.map_or(u32::MAX, |c| c.right()));
    if x_lo_base >= x_hi_base {
        return;
    }
    let has_skew = skew.abs() > 1e-4;
    let cov_v = _mm_set1_epi16(eff as i16);
    // A row's columns: the window leans, so they move along it.
    let span = |y: u32| {
        if !has_skew {
            return (x_lo_base, x_hi_base);
        }
        let t = ((y - r.y) as f32 + 0.5) / r.h as f32;
        let x0f = r.x as f32 + skew.max(0.0) * (1.0 - t);
        (
            x_lo_base.max(x0f as u32),
            x_hi_base.min((x0f + window).ceil() as u32),
        )
    };
    if y_lo >= y_hi {
        return;
    }
    // Each source row is stretched along x once and kept for the output rows
    // that share it, over every column any of them shows.
    let (first, last) = (span(y_lo), span(y_hi - 1));
    let from = first.0.min(last.0);
    let to = first.1.max(last.1).max(from);
    let mut kept = [vec![0u32; r.w as usize], vec![0u32; r.w as usize]];
    let mut which = [u32::MAX; 2];
    for y in y_lo..y_hi {
        let ry = (y - r.y) as usize;
        let (sy0, sy1, wy) = *taps.rows.get_unchecked(ry);
        let (x_lo, x_hi) = span(y);
        if x_lo >= x_hi {
            continue;
        }
        for sy in [sy0, sy1] {
            let slot = (sy & 1) as usize;
            if which[slot] != sy {
                which[slot] = sy;
                let cols = (from - r.x) as usize..(to - r.x) as usize;
                stretch_row(
                    &mut kept[slot],
                    &src[sy as usize * sw as usize..],
                    taps,
                    cols,
                );
            }
        }
        let row0 = kept[(sy0 & 1) as usize].as_ptr();
        let row1 = kept[(sy1 & 1) as usize].as_ptr();
        let len = (x_hi - x_lo) as usize;
        let xi0 = (x_lo - r.x) as usize;
        let dst_row = dst
            .as_mut_ptr()
            .add((y - buf_top) as usize * stride + x_lo as usize);
        let wy_v = _mm256_set1_epi32(wy as i32);
        let mut i = 0usize;
        while i + 8 <= len {
            let top = _mm256_loadu_si256(row0.add(xi0 + i).cast());
            let bot = _mm256_loadu_si256(row1.add(xi0 + i).cast());
            let px8 = cover_lerp8(top, bot, wy_v);
            let lo_src = _mm256_castsi256_si128(px8);
            let hi_src = _mm256_extracti128_si256(px8, 1);
            let alpha_mask = _mm256_set1_epi32(0xFF00_0000u32 as i32);
            let opaque = _mm256_movemask_epi8(_mm256_cmpeq_epi8(
                _mm256_and_si256(px8, alpha_mask),
                alpha_mask,
            )) == -1;
            if opaque && eff == 255 {
                _mm_storeu_si128(dst_row.add(i) as *mut __m128i, lo_src);
                _mm_storeu_si128(dst_row.add(i + 4) as *mut __m128i, hi_src);
                i += 8;
                continue;
            }
            let dlo = _mm_loadu_si128(dst_row.add(i) as *const __m128i);
            let dhi = _mm_loadu_si128(dst_row.add(i + 4) as *const __m128i);
            let (olo, ohi) = if opaque {
                let inv_v = _mm_set1_epi16((255 - eff) as i16);
                (
                    blend4_opaque_avx(lo_src, dlo, cov_v, inv_v),
                    blend4_opaque_avx(hi_src, dhi, cov_v, inv_v),
                )
            } else {
                (
                    blend4_avx(lo_src, dlo, cov_v),
                    blend4_avx(hi_src, dhi, cov_v),
                )
            };
            _mm_storeu_si128(dst_row.add(i) as *mut __m128i, olo);
            _mm_storeu_si128(dst_row.add(i + 4) as *mut __m128i, ohi);
            i += 8;
        }
        while i < len {
            let c = lerp_px(*row0.add(xi0 + i), *row1.add(xi0 + i), wy);
            let mut one = [*dst_row.add(i)];
            blend_cov_slice(&mut one, c, eff);
            *dst_row.add(i) = one[0];
            i += 1;
        }
    }
}

/// The horizontal half of the cover blit for one source row: fills `out` over
/// the destination columns `cols`.
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn stretch_row(
    out: &mut [u32],
    row: &[u32],
    taps: &CoverTaps,
    cols: std::ops::Range<usize>,
) {
    use std::arch::x86_64::*;
    let src = row.as_ptr() as *const i32;
    let mut i = cols.start;
    while i + 8 <= cols.end {
        let idx0 = _mm256_loadu_si256(taps.x0.as_ptr().add(i).cast());
        let idx1 = _mm256_loadu_si256(taps.x1.as_ptr().add(i).cast());
        let wv = _mm256_loadu_si256(taps.wx.as_ptr().add(i).cast());
        let a = _mm256_i32gather_epi32(src, idx0, 4);
        let b = _mm256_i32gather_epi32(src, idx1, 4);
        _mm256_storeu_si256(out.as_mut_ptr().add(i).cast(), cover_lerp8(a, b, wv));
        i += 8;
    }
    for i in i..cols.end {
        out[i] = lerp_px(
            row[taps.x0[i] as usize],
            row[taps.x1[i] as usize],
            taps.wx[i] as u32,
        );
    }
}

/// The packed bilinear lerp the renderer uses (weights 0..=256).
#[inline(always)]
fn lerp_px(a: Premul, b: Premul, w: u32) -> Premul {
    let rb = ((a & 0x00ff00ff) * (256 - w) + (b & 0x00ff00ff) * w) >> 8 & 0x00ff00ff;
    let ag = (((a >> 8) & 0x00ff00ff) * (256 - w) + ((b >> 8) & 0x00ff00ff) * w) & 0xff00ff00;
    rb | ag
}

impl<'a> Buf<'a> {
    #[inline]
    /// A view over the whole of `px` (`w`×`h`, row stride `stride`).
    pub fn new(px: &'a mut [u32], w: u32, h: u32, stride: u32) -> Self {
        Self {
            px,
            w,
            h,
            stride,
            x0: 0,
            y0: 0,
            s: 1.0,
            top: 0,
        }
    }

    /// The drawable rows cut into at most `n` views of their own, each still
    /// in surface coordinates, so threads can draw them side by side.
    pub fn bands(&mut self, n: u32) -> Vec<Buf<'_>> {
        let rows = self.h.saturating_sub(self.y0);
        let per = rows.div_ceil(n.max(1)).max(1);
        let stride = self.stride as usize;
        let skip = (self.y0.saturating_sub(self.top) as usize * stride).min(self.px.len());
        let mut rest = &mut self.px[skip..];
        let mut out = Vec::new();
        let mut y = self.y0;
        while y < self.h {
            let end = (y + per).min(self.h);
            // The last row may stop short of the stride.
            let take = ((end - y) as usize * stride).min(rest.len());
            let (px, tail) = std::mem::take(&mut rest).split_at_mut(take);
            rest = tail;
            out.push(Buf {
                px,
                w: self.w,
                h: end,
                stride: self.stride,
                x0: self.x0,
                y0: y,
                s: self.s,
                top: y,
            });
            y = end;
        }
        out
    }

    /// The same view at UI scale `s`.
    pub fn with_scale(mut self, s: f32) -> Self {
        self.s = if s > 0.0 { s } else { 1.0 };
        self
    }

    /// The same view, unscaled (pixel coordinates).
    pub fn unscaled(&mut self) -> Buf<'_> {
        Buf {
            px: &mut *self.px,
            w: self.w,
            h: self.h,
            stride: self.stride,
            x0: self.x0,
            y0: self.y0,
            s: 1.0,
            top: self.top,
        }
    }

    /// A view of the same pixels where drawing is confined to `r` (within
    /// the current bounds). Coordinates stay surface-absolute.
    pub fn clipped(&mut self, r: Rect) -> Buf<'_> {
        let r = scale_rect_out(r, self.s);
        Buf {
            px: &mut *self.px,
            w: r.right().min(self.w),
            h: r.bottom().min(self.h),
            stride: self.stride,
            x0: r.x.max(self.x0),
            y0: r.y.max(self.y0),
            s: self.s,
            top: self.top,
        }
    }

    /// The drawable area as a rect.
    #[cfg(test)]
    pub fn bounds(&self) -> Rect {
        Rect::new(
            self.x0,
            self.y0,
            self.w.saturating_sub(self.x0),
            self.h.saturating_sub(self.y0),
        )
    }

    fn idx(&self, x: u32, y: u32) -> Option<usize> {
        if x >= self.x0 && y >= self.y0 && x < self.w && y < self.h {
            Some(((y - self.top) * self.stride + x) as usize)
        } else {
            None
        }
    }

    #[cfg(test)]
    #[inline]
    pub fn get(&self, x: u32, y: u32) -> Option<Premul> {
        self.idx(x, y).map(|i| self.px[i])
    }

    pub fn fill(&mut self, c: Premul) {
        self.fill_rect(0, 0, self.w, self.h, c);
    }

    /// Source-over fill of an anti-aliased rounded rectangle. `c` is
    /// premultiplied and may be translucent — it is *blended* onto what is
    /// already there (unlike [`fill_round_rect`], which overwrites).
    pub fn blend_round_rect(&mut self, r: Rect, radius: f32, c: Premul) {
        self.round_rect_with(r, radius, |b, x, y, cov| {
            b.blend_cov(r.x + x, r.y + y, c, cov)
        });
    }

    /// Blit premultiplied pixels (`r.w`×`r.h`, row-major) into `r` with
    /// rounded corners (anti-aliased mask), source-over.
    /// Draw square image `px` (`size`², premultiplied) as a disc of radius
    /// `r` centred at (cx, cy), turned by `angle` radians: bilinear
    /// sampling, anti-aliased rim.
    #[allow(clippy::too_many_arguments)]
    pub fn blit_disc(
        &mut self,
        cx: f32,
        cy: f32,
        r: f32,
        angle: f32,
        px: &[u32],
        size: u32,
        alpha: f32,
    ) {
        if px.len() < (size * size) as usize || r <= 0.0 || alpha <= 0.0 {
            return;
        }
        let (sin, cos) = angle.sin_cos();
        let k = size as f32 / (2.0 * r); // source px per screen px
        let half = size as f32 / 2.0;
        let x0 = ((cx - r - 1.0).floor().max(self.x0 as f32)) as u32;
        let y0 = ((cy - r - 1.0).floor().max(self.y0 as f32)) as u32;
        let x1 = ((cx + r + 1.0).ceil() as u32).min(self.w);
        let y1 = ((cy + r + 1.0).ceil() as u32).min(self.h);
        let last = size as i32 - 1;
        // Packed fixed-point lerp of two premultiplied pixels (two channels
        // per 32-bit multiply), weight 0..=256.
        let lerp = |a: u32, b: u32, w: u32| -> u32 {
            let rb = ((a & 0x00ff00ff) * (256 - w) + (b & 0x00ff00ff) * w) >> 8 & 0x00ff00ff;
            let ag =
                (((a >> 8) & 0x00ff00ff) * (256 - w) + ((b >> 8) & 0x00ff00ff) * w) & 0xff00ff00;
            rb | ag
        };
        for y in y0..y1 {
            let dy = y as f32 + 0.5 - cy;
            for x in x0..x1 {
                let dx = x as f32 + 0.5 - cx;
                let d2 = dx * dx + dy * dy;
                let rr = r + 0.5;
                if d2 >= rr * rr {
                    continue;
                }
                // Coverage: full inside, a 1 px ramp at the rim.
                let cov = if d2 <= (r - 0.5).max(0.0).powi(2) {
                    1.0
                } else {
                    (rr - d2.sqrt()).clamp(0.0, 1.0)
                };
                // Rotate back into the image, then sample bilinearly.
                let sx = (cos * dx + sin * dy) * k + half - 0.5;
                let sy = (-sin * dx + cos * dy) * k + half - 0.5;
                let (fx, fy) = (sx.floor(), sy.floor());
                let (wx, wy) = (((sx - fx) * 256.0) as u32, ((sy - fy) * 256.0) as u32);
                let (ix, iy) = (fx as i32, fy as i32);
                let (x0i, x1i) = (ix.clamp(0, last) as usize, (ix + 1).clamp(0, last) as usize);
                let (y0i, y1i) = (
                    iy.clamp(0, last) as usize * size as usize,
                    (iy + 1).clamp(0, last) as usize * size as usize,
                );
                let top = lerp(px[y0i + x0i], px[y0i + x1i], wx);
                let bot = lerp(px[y1i + x0i], px[y1i + x1i], wx);
                self.blend_cov(
                    x,
                    y,
                    lerp(top, bot, wy),
                    (cov * alpha.min(1.0) * 255.0) as u8,
                );
            }
        }
    }

    /// `px` (`sw`×`sh`) cover-cropped into `r` with rounded corners,
    /// bilinear, optionally clipped to a card and panned for the carousel.
    /// `zoom` leaves spare pixels for the pan (1.12 for the carousel); 1.0 is
    /// the exact cover. `opacity` fades the picture into the panel behind it.
    #[allow(clippy::too_many_arguments)]
    pub fn blit_cover(
        &mut self,
        r: Rect,
        radius: f32,
        clip: Option<Rect>,
        px: &[u32],
        sw: u32,
        sh: u32,
        pan: f32,
        skew: f32,
        zoom: f32,
        opacity: f32,
    ) {
        if r.w == 0 || r.h == 0 || sw == 0 || sh == 0 || px.len() < (sw * sh) as usize {
            return;
        }
        if opacity <= 0.0 {
            return;
        }
        // `min` is the cover scale (the source window fits inside the image),
        // never `max`, which would sample past the edge and smear the last
        // column. A little extra zoom leaves spare pixels on every side for
        // the parallax to pan through; a zoom of 1 is the exact cover.
        let k = (sw as f32 / r.w as f32).min(sh as f32 / r.h as f32) / zoom.clamp(0.1, 4.0);
        let spare_x = (sw as f32 - r.w as f32 * k).max(0.0);
        let spare_y = (sh as f32 - r.h as f32 * k).max(0.0);
        let ox = spare_x / 2.0 + pan.clamp(-1.0, 1.0) * spare_x / 2.0;
        let oy = spare_y / 2.0;
        // A positive skew shifts the top edge right, leaving a parallelogram
        // window one card-width wide inside the bounding rect.
        let window = (r.w as f32 - skew.max(0.0)).max(1.0);
        // Source positions and weights are the same down a column / along a
        // row: work them out once, not per pixel. Reused thread-local buffers
        // keep the blit allocation-free.
        thread_local! {
            static TAPS: std::cell::RefCell<CoverTaps> = std::cell::RefCell::new(CoverTaps {
                x0: Vec::new(),
                x1: Vec::new(),
                wx: Vec::new(),
                rows: Vec::new(),
            });
        }
        let keep = (opacity.clamp(0.0, 1.0) * 256.0) as u32;
        if radius <= 0.0 {
            TAPS.with(|cell| {
                let mut guard = cell.borrow_mut();
                let taps = &mut *guard;
                taps.x0.clear();
                taps.x1.clear();
                taps.wx.clear();
                taps.rows.clear();
                taps.x0.reserve(r.w as usize);
                taps.x1.reserve(r.w as usize);
                taps.wx.reserve(r.w as usize);
                for i in 0..r.w {
                    let s = (ox + (i as f32 + 0.5) * k - 0.5).max(0.0);
                    let f = s.floor();
                    let a = (f as u32).min(sw - 1);
                    taps.x0.push(a as i32);
                    taps.x1.push(a.saturating_add(1).min(sw - 1) as i32);
                    taps.wx.push(((s - f) * 256.0) as i32);
                }
                taps.rows.reserve(r.h as usize);
                for i in 0..r.h {
                    let s = (oy + (i as f32 + 0.5) * k - 0.5).max(0.0);
                    let f = s.floor();
                    let a = (f as u32).min(sh - 1);
                    taps.rows
                        .push((a, a.saturating_add(1).min(sh - 1), ((s - f) * 256.0) as u32));
                }
                let eff = ((255u32 * keep) >> 8) as u8;
                #[cfg(target_arch = "x86_64")]
                if is_x86_feature_detected!("avx2") {
                    unsafe {
                        blit_cover_avx2(
                            self.px,
                            self.stride as usize,
                            self.x0,
                            self.y0,
                            self.w,
                            self.h,
                            self.top,
                            r,
                            clip,
                            px,
                            sw,
                            taps,
                            eff,
                            skew,
                            window,
                        );
                    }
                    return;
                }
                // Portable scalar path.
                let y_lo = r.y.max(self.y0).max(clip.map_or(0, |c| c.y));
                let y_hi = r
                    .bottom()
                    .min(self.h)
                    .min(clip.map_or(u32::MAX, |c| c.bottom()));
                let x_lo_base = r.x.max(self.x0).max(clip.map_or(0, |c| c.x));
                let x_hi_base = r
                    .right()
                    .min(self.w)
                    .min(clip.map_or(u32::MAX, |c| c.right()));
                if x_lo_base >= x_hi_base {
                    return;
                }
                let has_skew = skew.abs() > 1e-4;
                for y in y_lo..y_hi {
                    let ry = (y - r.y) as usize;
                    let (sy0, sy1, wy) = taps.rows[ry];
                    let src_row0 = &px[sy0 as usize * sw as usize..];
                    let src_row1 = &px[sy1 as usize * sw as usize..];
                    let mut x_lo = x_lo_base;
                    let mut x_hi = x_hi_base;
                    if has_skew {
                        let t = (ry as f32 + 0.5) / r.h as f32;
                        let x0f = r.x as f32 + skew.max(0.0) * (1.0 - t);
                        x_lo = x_lo.max(x0f as u32);
                        x_hi = x_hi.min((x0f + window).ceil() as u32);
                        if x_lo >= x_hi {
                            continue;
                        }
                    }
                    let xi0 = (x_lo - r.x) as usize;
                    let len = (x_hi - x_lo) as usize;
                    let dst_start = (y - self.top) as usize * self.stride as usize + x_lo as usize;
                    let dst = &mut self.px[dst_start..dst_start + len];
                    for (i, d) in dst.iter_mut().enumerate() {
                        let x0 = taps.x0[xi0 + i] as usize;
                        let x1 = taps.x1[xi0 + i] as usize;
                        let wx = taps.wx[xi0 + i] as u32;
                        let top = lerp_px(src_row0[x0], src_row0[x1], wx);
                        let bot = lerp_px(src_row1[x0], src_row1[x1], wx);
                        let c = lerp_px(top, bot, wy);
                        let mut one = [*d];
                        blend_cov_slice(&mut one, c, eff);
                        *d = one[0];
                    }
                }
            });
            return;
        }
        let taps = |n: u32, o: f32, last: u32| -> Vec<(u32, u32, u32)> {
            (0..n)
                .map(|i| {
                    let s = (o + (i as f32 + 0.5) * k - 0.5).max(0.0);
                    let f = s.floor();
                    let a = (f as u32).min(last);
                    (a, (a + 1).min(last), ((s - f) * 256.0) as u32)
                })
                .collect()
        };
        let cols = taps(r.w, ox, sw - 1);
        let rows = taps(r.h, oy, sh - 1);
        let lerp = |a: u32, b: u32, w: u32| -> u32 {
            let rb = ((a & 0x00ff00ff) * (256 - w) + (b & 0x00ff00ff) * w) >> 8 & 0x00ff00ff;
            let ag =
                (((a >> 8) & 0x00ff00ff) * (256 - w) + ((b >> 8) & 0x00ff00ff) * w) & 0xff00ff00;
            rb | ag
        };
        self.round_rect_with(r, radius, |b, x, y, cov| {
            let ax = r.x + x;
            let ay = r.y + y;
            if skew.abs() > 1e-4 {
                let t = (y as f32 + 0.5) / r.h as f32;
                let x0 = r.x as f32 + skew.max(0.0) * (1.0 - t);
                if ax < x0 as u32 || ax as f32 >= x0 + window {
                    return;
                }
            }
            if let Some(c) = clip {
                if ax < c.x || ay < c.y || ax >= c.right() || ay >= c.bottom() {
                    return;
                }
            }
            let (x0, x1, wx) = cols[x as usize];
            let (y0, y1, wy) = rows[y as usize];
            let (r0, r1) = ((y0 * sw) as usize, (y1 * sw) as usize);
            let top = lerp(px[r0 + x0 as usize], px[r0 + x1 as usize], wx);
            let bot = lerp(px[r1 + x0 as usize], px[r1 + x1 as usize], wx);
            let c = lerp(top, bot, wy);
            b.blend_cov(ax, ay, c, (cov as u32 * keep >> 8) as u8);
        });
    }

    /// A colour wheel (see `Item::Wheel`), anti-aliased at the rim.
    pub fn wheel(&mut self, cx: f32, cy: f32, r: f32, value: f32) {
        let x0 = ((cx - r - 1.0).floor().max(self.x0 as f32)) as u32;
        let y0 = ((cy - r - 1.0).floor().max(self.y0 as f32)) as u32;
        let x1 = ((cx + r + 1.0).ceil() as u32).min(self.w);
        let y1 = ((cy + r + 1.0).ceil() as u32).min(self.h);
        for y in y0..y1 {
            for x in x0..x1 {
                let (dx, dy) = (x as f32 + 0.5 - cx, y as f32 + 0.5 - cy);
                let d = (dx * dx + dy * dy).sqrt();
                let cov = (r + 0.5 - d).clamp(0.0, 1.0);
                if cov <= 0.0 {
                    continue;
                }
                let hue = dx.atan2(-dy) / std::f32::consts::TAU;
                let [cr, cg, cb, _] = crate::config::hsv(hue, (d / r).min(1.0), value);
                let p = 0xFF00_0000 | (cr as u32) << 16 | (cg as u32) << 8 | cb as u32;
                self.blend_cov(x, y, p, (cov * 255.0) as u8);
            }
        }
    }

    /// Draw `px` (a `sw`×`sh` image) into `r` with rounded corners. Exactly
    /// `r`-sized pixels are copied; any other size is resampled to fit.
    /// The source size is always given: guessing it from the pixel count
    /// could not tell a 387×205 picture from a 384×202 rect, and the old
    /// aspect guess silently drew nothing when the count did not divide.
    pub fn blit_rounded(&mut self, r: Rect, radius: f32, px: &[u32], sw: u32, sh: u32) {
        // Only a source of exactly the rect's shape is copied as it is: the
        // same pixel count can be another shape (2×8 into 4×4).
        if sw == r.w && sh == r.h && px.len() == (sw * sh) as usize {
            self.round_rect_with(r, radius, |b, x, y, cov| {
                b.blend_cov(r.x + x, r.y + y, px[(y * r.w + x) as usize], cov)
            });
            return;
        }
        if r.w == 0 || r.h == 0 || sw == 0 || sh == 0 || px.len() != (sw * sh) as usize {
            return;
        }
        let (kx, ky) = (sw as f32 / r.w as f32, sh as f32 / r.h as f32);
        // Bilinear (smooth at any size; nearest pixel looked jagged).
        let lerp = |a: u32, b: u32, t: u32| -> u32 {
            let rb = ((a & 0x00ff00ff) * (256 - t) + (b & 0x00ff00ff) * t) >> 8 & 0x00ff00ff;
            let ag =
                (((a >> 8) & 0x00ff00ff) * (256 - t) + ((b >> 8) & 0x00ff00ff) * t) & 0xff00ff00;
            rb | ag
        };
        let at = |x: u32, y: u32| px[(y.min(sh - 1) * sw + x.min(sw - 1)) as usize];
        self.round_rect_with(r, radius, |b, x, y, cov| {
            let fx = ((x as f32 + 0.5) * kx - 0.5).max(0.0);
            let fy = ((y as f32 + 0.5) * ky - 0.5).max(0.0);
            let (x0, y0) = (fx as u32, fy as u32);
            let (tx, ty) = (
                ((fx - x0 as f32) * 256.0) as u32,
                ((fy - y0 as f32) * 256.0) as u32,
            );
            let top = lerp(at(x0, y0), at(x0 + 1, y0), tx);
            let bot = lerp(at(x0, y0 + 1), at(x0 + 1, y0 + 1), tx);
            b.blend_cov(r.x + x, r.y + y, lerp(top, bot, ty), cov);
        });
    }

    /// Visit every covered pixel of a rounded rect with its AA coverage.
    /// The distance field is only evaluated inside the four corner squares;
    /// everything else is fully covered. Rows outside the buffer are skipped
    /// up front, so drawing into a height-clipped view costs only what shows.
    fn round_rect_with(
        &mut self,
        r: Rect,
        radius: f32,
        mut f: impl FnMut(&mut Self, u32, u32, u8),
    ) {
        if r.w == 0 || r.h == 0 {
            return;
        }
        let (hw, hh) = (r.w as f32 / 2.0, r.h as f32 / 2.0);
        let rad = radius.max(0.0).min(hw).min(hh);
        let rc = rad.ceil() as u32;
        // Only rows inside the drawable area (clip) are visited.
        let y_start = self.y0.saturating_sub(r.y).min(r.h);
        let y_end = r.h.min(self.h.saturating_sub(r.y));
        for y in y_start..y_end {
            let corner_row = y < rc || y >= r.h - rc;
            for x in 0..r.w {
                let cov = if corner_row && (x < rc || x >= r.w - rc) {
                    // Signed distance from the pixel center to the rounded box.
                    let qx = (x as f32 + 0.5 - hw).abs() - (hw - rad);
                    let qy = (y as f32 + 0.5 - hh).abs() - (hh - rad);
                    let d = qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - rad;
                    ((0.5 - d).clamp(0.0, 1.0) * 255.0).round() as u8
                } else {
                    255
                };
                if cov > 0 {
                    f(self, x, y, cov);
                }
            }
        }
    }

    /// Source-over copy of `src`'s `src_rect` (physical pixels) to
    /// (`dst_x`, `dst_y`). Used by the dashboard to blit a scrolled section
    /// column rendered into an offscreen buffer (the scene graph has no
    /// viewport clip of its own).
    pub fn blit_over(&mut self, dst_x: i32, dst_y: i32, src: &Buf, src_rect: Rect) {
        if src_rect.w == 0 || src_rect.h == 0 {
            return;
        }
        for row in 0..src_rect.h {
            let dy = dst_y + row as i32;
            if dy < self.y0 as i32 || dy as u32 >= self.h {
                continue;
            }
            let sy = src_rect.y + row;
            if sy >= src.h {
                break;
            }
            for col in 0..src_rect.w {
                let dx = dst_x + col as i32;
                if dx < self.x0 as i32 || dx as u32 >= self.w {
                    continue;
                }
                let sx = src_rect.x + col;
                if sx >= src.w {
                    break;
                }
                let sp = src.px[(sy * src.stride + sx) as usize];
                let sa = sp >> 24;
                if sa == 0 {
                    continue;
                }
                let di = ((dy as u32 - self.top) * self.stride + dx as u32) as usize;
                let dp = self.px[di];
                let inv = 255 - sa;
                let blend = |s: u32, d: u32| (s + (d * inv) / 255).min(255);
                let a = blend(sa, dp >> 24);
                let r = blend((sp >> 16) & 0xFF, (dp >> 16) & 0xFF);
                let g = blend((sp >> 8) & 0xFF, (dp >> 8) & 0xFF);
                let b = blend(sp & 0xFF, dp & 0xFF);
                self.px[di] = (a << 24) | (r << 16) | (g << 8) | b;
            }
        }
    }

    /// Overwrite a rectangle with an opaque premultiplied color (clipped).
    pub fn fill_rect(&mut self, x: u32, y: u32, w: u32, h: u32, c: Premul) {
        let x1 = x.max(self.x0).min(self.w);
        let y1 = y.max(self.y0).min(self.h);
        let x2 = (x + w).min(self.w).max(x1);
        let y2 = (y + h).min(self.h).max(y1);
        for row in y1..y2 {
            let s = ((row - self.top) * self.stride + x1) as usize;
            let e = ((row - self.top) * self.stride + x2) as usize;
            for p in &mut self.px[s..e] {
                *p = c;
            }
        }
    }

    #[cfg(test)]
    /// Source-over blend of a plain RGBA color onto one pixel.
    #[inline]
    pub fn blend(&mut self, x: u32, y: u32, rgba: [u8; 4]) {
        self.blend_cov(x, y, straight(rgba), rgba[3]);
    }

    /// Slide the whole image up by `rows` lines: rows pushed past the top are
    /// dropped, vacated rows at the bottom become transparent. Used for the
    /// notch reveal slide, because negative layer-shell margins are not
    /// portable (niri clamps them to zero).
    pub fn shift_up(&mut self, rows: u32) {
        let rows = ((rows as f32 * self.s).round() as u32).min(self.h);
        if rows == 0 {
            return;
        }
        let keep = self.h - rows;
        for y in 0..keep {
            let d = (y * self.stride) as usize;
            let s = ((y + rows) * self.stride) as usize;
            let w = self.w as usize;
            self.px.copy_within(s..s + w, d);
        }
        for y in keep..self.h {
            let d = (y * self.stride) as usize;
            let w = self.w as usize;
            self.px[d..d + w].fill(0);
        }
    }

    /// Source-over of a premultiplied pixel (a colour glyph).
    #[inline]
    pub fn blend_premul(&mut self, x: u32, y: u32, src: Premul) {
        let Some(i) = self.idx(x, y) else { return };
        let sa = src >> 24;
        if sa == 255 {
            self.px[i] = src;
            return;
        }
        let d = self.px[i];
        let inv = 255 - sa;
        let ch = |sh: u32| ((src >> sh & 0xFF) + (d >> sh & 0xFF) * inv / 255).min(255);
        self.px[i] = ch(24) << 24 | ch(16) << 16 | ch(8) << 8 | ch(0);
    }

    /// Source-over with an extra coverage multiplier (anti-aliased glyph
    /// pixels). `src` is a premultiplied color at full alpha; `cov` scales it.
    #[inline]
    pub fn blend_cov(&mut self, x: u32, y: u32, src: Premul, cov: u8) {
        let a = src >> 24;
        // Fast path: fully covered opaque source simply replaces the pixel.
        if cov == 255 && a == 255 {
            if let Some(i) = self.idx(x, y) {
                self.px[i] = src;
            }
            return;
        }
        let sa = a * cov as u32 / 255;
        if sa == 0 {
            return;
        }
        let Some(i) = self.idx(x, y) else { return };
        let d = self.px[i];
        let inv = 255 - sa;
        let da = d >> 24;
        let oa = sa + da * inv / 255;
        let or_ = (src >> 16 & 0xFF) * cov as u32 / 255 + (d >> 16 & 0xFF) * inv / 255;
        let og = (src >> 8 & 0xFF) * cov as u32 / 255 + (d >> 8 & 0xFF) * inv / 255;
        let ob = (src & 0xFF) * cov as u32 / 255 + (d & 0xFF) * inv / 255;
        self.px[i] = oa << 24 | or_ << 16 | og << 8 | ob;
    }

    /// Source-over of glyph coverage in **linear light**.
    ///
    /// Glyph coverage is the fraction of a pixel the outline covers, so it is
    /// a fraction of *light*, not of the sRGB-encoded value. [`blend_cov`]
    /// blends it straight in sRGB, where a half-covered white pixel comes out
    /// at 128 instead of the 188 that half the light encodes to; on a dark bar
    /// that is exactly the "thin, faint stems" look of unhinted 1x text. Here
    /// coverage is applied with the sRGB transfer functions (16-bit tables), so
    /// the antialiased edge of a glyph keeps the light it should and small text
    /// gains weight without moving a single glyph or advance.
    ///
    /// Text sits on cards that are 94–96 % opaque, so a translucent
    /// destination is blended as if the card were opaque (its antialiased alpha
    /// is still respected when the result is premultiplied); over a near-black
    /// card that is within a few percent, and it keeps the path division-free.
    #[inline]
    pub fn blend_text(&mut self, x: u32, y: u32, src: Premul, cov: u8) {
        let a = src >> 24;
        // Fast path: fully covered opaque source simply replaces the pixel.
        if cov == 255 && a == 255 {
            if let Some(i) = self.idx(x, y) {
                self.px[i] = src;
            }
            return;
        }
        let sa = a * cov as u32 / 255;
        if sa == 0 {
            return;
        }
        let Some(i) = self.idx(x, y) else { return };
        let (dec, enc) = srgb_tables();
        let d = self.px[i];
        let inv = 255 - sa;
        let da = d >> 24;
        // `src` is premultiplied; recover the straight colour it carries.
        let (sr, sg, sb) = if a == 255 {
            (src >> 16 & 0xFF, src >> 8 & 0xFF, src & 0xFF)
        } else {
            (
                (src >> 16 & 0xFF) * 255 / a,
                (src >> 8 & 0xFF) * 255 / a,
                (src & 0xFF) * 255 / a,
            )
        };
        let lr = (dec[sr as usize] as u32 * sa + dec[(d >> 16 & 0xFF) as usize] as u32 * inv) / 255;
        let lg = (dec[sg as usize] as u32 * sa + dec[(d >> 8 & 0xFF) as usize] as u32 * inv) / 255;
        let lb = (dec[sb as usize] as u32 * sa + dec[(d & 0xFF) as usize] as u32 * inv) / 255;
        let oa = sa + da * inv / 255;
        let (or_, og, ob) = if oa == 255 {
            (
                enc[lr as usize] as u32,
                enc[lg as usize] as u32,
                enc[lb as usize] as u32,
            )
        } else {
            // Re-premultiply by the true composite alpha.
            (
                enc[lr as usize] as u32 * oa / 255,
                enc[lg as usize] as u32 * oa / 255,
                enc[lb as usize] as u32 * oa / 255,
            )
        };
        self.px[i] = oa << 24 | or_ << 16 | og << 8 | ob;
    }

    /// Source-over of an anti-aliased shape's coverage in **linear light**.
    ///
    /// For a filled shape rim (the analytic circle path): `cov` is the fraction
    /// of the pixel the shape covers, so it mixes the *light* of the two things
    /// seen in that pixel: the destination as it is, and the destination with
    /// `src` fully over it. A half-covered bright circle on a dark card must
    /// encode to 132, not the 104 an sRGB mix gives, or the rim reads as a
    /// hard dark step.
    ///
    /// The source's own alpha is composited first, in sRGB like every fully
    /// covered pixel ([`blend_cov`]), and only then weighted by coverage.
    /// Folding it into the linear-light weight instead gave a translucent
    /// circle a rim far brighter than its centre.
    ///
    /// The stored channels are premultiplied, straight colour × alpha, so both
    /// ends are un-premultiplied before linearising and weighted by their
    /// alpha, which keeps translucent panels free of a halo.
    #[inline]
    pub fn blend_cov_linear(&mut self, x: u32, y: u32, src: Premul, cov: u8) {
        let a = src >> 24;
        if cov == 255 && a == 255 {
            if let Some(i) = self.idx(x, y) {
                self.px[i] = src;
            }
            return;
        }
        if cov == 0 || a == 0 {
            return;
        }
        let Some(i) = self.idx(x, y) else { return };
        let (dec, enc) = srgb_tables();
        let d = self.px[i];
        let da = d >> 24;
        // The pixel as it would be if the shape covered all of it.
        let full = if a == 255 {
            src
        } else {
            let inv = 255 - a;
            let ch = |sh: u32| (src >> sh & 0xFF) + (d >> sh & 0xFF) * inv / 255;
            ch(24) << 24 | ch(16) << 16 | ch(8) << 8 | ch(0)
        };
        let fa = full >> 24;
        let wf = fa * cov as u32 / 255;
        let wd = da * (255 - cov as u32) / 255;
        let oa = wf + wd;
        if oa == 0 {
            return;
        }
        // Premultiplied sRGB back to straight colour, to be linearised.
        let straight = |p: u32, pa: u32| -> (u32, u32, u32) {
            let (r, g, b) = (p >> 16 & 0xFF, p >> 8 & 0xFF, p & 0xFF);
            match pa {
                255 => (r, g, b),
                0 => (0, 0, 0),
                _ => {
                    let rec = |c: u32| ((c * 255 + pa / 2) / pa).min(255);
                    (rec(r), rec(g), rec(b))
                }
            }
        };
        let (sr, sg, sb) = straight(full, fa);
        let (dr, dg, db) = straight(d, da);
        let mix =
            |s: u32, ds: u32| -> u32 { dec[s as usize] as u32 * wf + dec[ds as usize] as u32 * wd };
        let index = |l: u32| (l / oa).min(65535) as usize;
        let (lr, lg, lb) = (index(mix(sr, dr)), index(mix(sg, dg)), index(mix(sb, db)));
        let (or_, og, ob) = if oa == 255 {
            (enc[lr] as u32, enc[lg] as u32, enc[lb] as u32)
        } else {
            (
                enc[lr] as u32 * oa / 255,
                enc[lg] as u32 * oa / 255,
                enc[lb] as u32 * oa / 255,
            )
        };
        self.px[i] = oa << 24 | or_ << 16 | og << 8 | ob;
    }
}

/// Source-over one premultiplied pixel slice with a constant coverage value,
/// using the exact arithmetic of [`Buf::blend_cov`].
#[inline]
fn blend_cov_slice(span: &mut [u32], src: Premul, cov: u8) {
    let a = src >> 24;
    let cov = cov as u32;
    if cov == 255 && a == 255 {
        for p in span.iter_mut() {
            *p = src;
        }
        return;
    }
    let sa = a * cov / 255;
    if sa == 0 {
        return;
    }
    let inv = 255 - sa;
    let sr = (src >> 16 & 0xFF) * cov / 255;
    let sg = (src >> 8 & 0xFF) * cov / 255;
    let sb = (src & 0xFF) * cov / 255;
    for p in span.iter_mut() {
        let d = *p;
        let da = d >> 24;
        let oa = sa + da * inv / 255;
        let or_ = sr + (d >> 16 & 0xFF) * inv / 255;
        let og = sg + (d >> 8 & 0xFF) * inv / 255;
        let ob = sb + (d & 0xFF) * inv / 255;
        *p = oa << 24 | or_ << 16 | og << 8 | ob;
    }
}

/// sRGB transfer tables: 8-bit channel → linear light (0..=65535), and linear
/// light → 8-bit channel. Built once; 64 KiB, which the bar's RSS can ignore.
fn srgb_tables() -> &'static ([u16; 256], [u8; 65536]) {
    static TABLES: OnceLock<([u16; 256], [u8; 65536])> = OnceLock::new();
    TABLES.get_or_init(|| {
        let mut decode = [0u16; 256];
        for (i, d) in decode.iter_mut().enumerate() {
            let c = i as f32 / 255.0;
            let lin = if c <= 0.04045 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            };
            *d = (lin * 65535.0).round() as u16;
        }
        let mut encode = [0u8; 65536];
        for (i, e) in encode.iter_mut().enumerate() {
            let lin = i as f32 / 65535.0;
            let c = if lin <= 0.0031308 {
                lin * 12.92
            } else {
                1.055 * lin.powf(1.0 / 2.4) - 0.055
            };
            *e = (c * 255.0).round().clamp(0.0, 255.0) as u8;
        }
        (decode, encode)
    })
}

#[cfg(test)]
#[derive(Clone, PartialEq)]
/// An owned, CPU-only framebuffer — used by tests and any offscreen pass.
/// Wrapping `wl_shm` memory in a [`Buf`] is how production renders; this type
/// lets the exact same drawing code run headless.
pub struct Framebuf {
    pub w: u32,
    pub h: u32,
    pub stride: u32,
    data: Vec<u32>,
}
#[cfg(test)]
impl Framebuf {
    pub fn new(w: u32, h: u32) -> Self {
        Self {
            w,
            h,
            stride: w,
            data: vec![0; (w * h) as usize],
        }
    }

    pub fn view(&mut self) -> Buf<'_> {
        Buf::new(&mut self.data, self.w, self.h, self.stride)
    }

    pub fn pixel(&self, x: u32, y: u32) -> Premul {
        self.data[(y * self.stride + x) as usize]
    }

    /// Count pixels matching a predicate — handy for "did anything draw here".
    pub fn count_where(&self, f: impl Fn(Premul) -> bool) -> u32 {
        self.data.iter().copied().filter(|p| f(*p)).count() as u32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn premul_scales_channels_by_alpha() {
        // Fully opaque: channels unchanged.
        assert_eq!(premul([10, 20, 30, 255]), 0xFF0A141E);
        // Fully transparent: everything zero.
        assert_eq!(premul([10, 20, 30, 0]), 0);
        // Half alpha: channels halved, alpha preserved.
        let p = premul([200, 100, 50, 128]);
        assert_eq!(p >> 24, 128);
        assert_eq!((p >> 16) & 0xFF, 200 * 128 / 255);
    }

    #[test]
    fn blit_rounded_resamples_a_preview_that_is_not_the_rect_size() {
        // A preview is sized from the window's share of the whole-output
        // tile, which can be a pixel or two off the card rect after the seam
        // and scale rounding (387x205 into 384x202). The source's size is
        // given, so it is resampled to fill the card instead of being
        // dropped to the base fill.
        let mut dst = Framebuf::new(8, 4);
        dst.view().fill(0xFF_00_00_FF); // opaque blue base
        let src = vec![0xFF_FF_00_00u32; 9 * 5]; // opaque red 9x5
        dst.view()
            .blit_rounded(Rect::new(0, 0, 8, 4), 0.0, &src, 9, 5);
        assert_eq!(dst.pixel(0, 0), 0xFF_FF_00_00, "filled, not left blank");
        assert_eq!(dst.pixel(7, 3), 0xFF_FF_00_00);
        assert_eq!(dst.count_where(|p| p == 0xFF_FF_00_00), 8 * 4);
        // An exact size is still copied pixel for pixel.
        let mut half = Framebuf::new(2, 1);
        half.view().fill(0xFF_00_00_FF);
        let exact = vec![0xFF_12_34_56; 2];
        half.view()
            .blit_rounded(Rect::new(0, 0, 2, 1), 0.0, &exact, 2, 1);
        assert_eq!(half.pixel(0, 0), 0xFF_12_34_56);
        assert_eq!(half.pixel(1, 0), 0xFF_12_34_56);
        // An equal-area source of another shape (4x4 left-green/right-red
        // into 2x8) is resampled, not copied with the rect's stride: a copy
        // would read index 1*2+0 = source (2,0), red, at dest (0,1) where the
        // source's left half is green.
        let mut shape = Framebuf::new(2, 8);
        shape.view().fill(0xFF_00_00_FF);
        let mut wide = vec![0xFF_00_FF_00u32; 16]; // 4x4
        for y in 0..4 {
            for x in 0..4 {
                wide[y * 4 + x] = if x < 2 { 0xFF_00_FF_00 } else { 0xFF_FF_00_00 };
            }
        }
        shape.view().blit_rounded(Rect::new(0, 0, 2, 8), 0.0, &wide, 4, 4);
        assert_eq!(
            shape.pixel(0, 1),
            0xFF_00_FF_00,
            "left column resampled, not stride-copied"
        );
        assert_eq!(shape.pixel(1, 1), 0xFF_FF_00_00);
        // A count that is not sw*sh draws nothing rather than reading past.
        let mut bad = Framebuf::new(2, 1);
        bad.view().fill(0xFF_00_00_FF);
        let short = vec![0xFF_FF_00_00; 3];
        bad.view()
            .blit_rounded(Rect::new(0, 0, 2, 1), 0.0, &short, 2, 2);
        assert_eq!(bad.pixel(0, 0), 0xFF_00_00_FF);
    }

    #[test]
    fn blit_over_copies_opaque_pixels_and_blends_alpha() {
        let mut src = Framebuf::new(2, 2);
        // Opaque red, and a half-alpha green (premultiplied, as drawn).
        src.view().fill_rect(0, 0, 1, 1, premul([255, 0, 0, 255]));
        src.view().fill_rect(1, 0, 1, 1, premul([0, 255, 0, 128]));
        let mut dst = Framebuf::new(2, 2);
        dst.view().fill(0xFF_00_00_FF); // opaque blue
        {
            let mut sb = src.view();
            let sb = sb.unscaled();
            dst.view().blit_over(0, 0, &sb, Rect::new(0, 0, 2, 1));
        }
        assert_eq!(dst.pixel(0, 0), 0xFF_FF_00_00, "opaque src wins");
        let px = dst.pixel(1, 0);
        assert_eq!(px >> 24, 0xFF, "alpha blends to opaque over opaque");
        // 50% green over blue: g = 128, b = 127 (premultiplied math).
        assert!(((px >> 8) & 0xFF) >= 127 && ((px >> 8) & 0xFF) <= 128);
        assert!((px & 0xFF) <= 128);
        assert_eq!(dst.pixel(0, 1), 0xFF_00_00_FF, "outside the source band");
    }

    #[test]
    fn blend_cov_linear_weights_light_not_srgb() {
        // Half-covered white over black: half the light encodes to 188, not
        // the 128 an sRGB blend gives.
        let mut fb = Framebuf::new(4, 4);
        fb.view().fill(0xFF_00_00_00);
        fb.view().blend_cov_linear(0, 0, 0xFFFF_FFFF, 128);
        let p = fb.pixel(0, 0);
        let r = (p >> 16) & 0xFF;
        assert!((187..=189).contains(&r), "linear-light half coverage: {r}");
        fb.view().blend_cov(1, 0, 0xFFFF_FFFF, 128);
        let q = fb.pixel(1, 0);
        assert_eq!((q >> 16) & 0xFF, 128, "sRGB blend stays 128");
        // Full coverage still replaces the pixel exactly.
        fb.view().blend_cov_linear(2, 0, 0xFF12_3456, 255);
        assert_eq!(fb.pixel(2, 0), 0xFF12_3456);
    }

    #[test]
    fn blend_cov_linear_keeps_translucent_destination() {
        // A panel pixel at opacity 0.9: a tiny rim coverage must leave the
        // destination near itself, not scale it by its alpha (a dark halo).
        let bg = premul([232, 216, 210, 230]);
        let mut fb = Framebuf::new(2, 1);
        fb.view().fill(bg);
        let before = fb.pixel(0, 0);
        fb.view()
            .blend_cov_linear(0, 0, premul([255, 255, 255, 255]), 5);
        let p = fb.pixel(0, 0);
        assert_eq!(p >> 24, 230, "composite alpha keeps the panel alpha");
        for sh in [16usize, 8, 0] {
            let b = ((before >> sh) & 0xFF) as i32;
            let a = ((p >> sh) & 0xFF) as i32;
            assert!(a >= b, "channel moves toward the light source: {b} -> {a}");
            assert!(
                a - b <= 3,
                "no dark halo from premultiplied dest: {b} -> {a}"
            );
        }
        // Half coverage over the translucent dest: linear-light mix weighted
        // by the panel's alpha, straight 232 -> toward white.
        let mut fb2 = Framebuf::new(1, 1);
        fb2.view().fill(bg);
        fb2.view()
            .blend_cov_linear(0, 0, premul([255, 255, 255, 255]), 128);
        let q = fb2.pixel(0, 0);
        // Half coverage of white raises the composite alpha to 242 and the
        // premultiplied red from 209 to about 232 (straight ≈ 245 × 242/255).
        let sr = ((q >> 16) & 0xFF) as i32;
        assert!(
            (228..=235).contains(&sr),
            "half-covered translucent dest premul red {sr} (expected ~232)"
        );
    }

    #[test]
    fn fill_rect_is_clipped_to_bounds() {
        let mut fb = Framebuf::new(4, 4);
        fb.view().fill_rect(2, 2, 10, 10, 0xFF_FF_00_00);
        // Inside the rect.
        assert_eq!(fb.pixel(2, 2), 0xFF_FF_00_00);
        assert_eq!(fb.pixel(3, 3), 0xFF_FF_00_00);
        // Outside stays zero (no panic, clipped).
        assert_eq!(fb.pixel(1, 1), 0);
    }

    #[test]
    fn blend_opaque_overwrites() {
        let mut fb = Framebuf::new(2, 2);
        fb.view().fill(0xFF_00_00_00); // opaque black
        fb.view().blend(0, 0, [255, 0, 0, 255]); // opaque red
        assert_eq!(fb.pixel(0, 0), 0xFF_FF_00_00);
    }

    #[test]
    fn blend_50pct_grays_toward_source() {
        let mut fb = Framebuf::new(1, 1);
        fb.view().fill(0xFF_00_00_00); // opaque black dest
        fb.view().blend(0, 0, [255, 255, 255, 128]); // half-white source
        let p = fb.pixel(0, 0);
        let r = (p >> 16) & 0xFF;
        // 255 premul by 128/255 ≈ 128, plus dest contribution ≈ 128.
        assert!((120..=135).contains(&r), "got {r}");
        assert_eq!(p >> 24, 255); // stays opaque
    }

    #[test]
    fn cover_blit_masks_outside_the_clip() {
        let mut fb = Framebuf::new(10, 10);
        fb.view().fill(0xFF_00_00_00);
        let white = vec![0xFF_FF_FF_FFu32; 4 * 4];
        fb.view().blit_cover(
            Rect::new(0, 0, 10, 10),
            0.0,
            Some(Rect::new(3, 3, 4, 4)),
            &white,
            4,
            4,
            0.0,
            0.0,
            1.12,
            1.0,
        );
        assert_eq!(
            fb.pixel(1, 1),
            0xFF_00_00_00,
            "outside the mask stays clear"
        );
        assert_ne!(fb.pixel(5, 5), 0xFF_00_00_00, "inside the mask is drawn");
    }

    #[test]
    fn cover_blit_pan_moves_the_source() {
        // 8x4 half green / half red; a pan should move the split.
        let mut src = vec![0xFF_00_FF_00u32; 8 * 4];
        for y in 0..4 {
            for x in 4..8 {
                src[y * 8 + x] = 0xFF_FF_00_00;
            }
        }
        let sample = |pan: f32| {
            let mut fb = Framebuf::new(8, 4);
            fb.view().fill(0xFF_00_00_00);
            fb.view().blit_cover(
                Rect::new(0, 0, 8, 4),
                0.0,
                None,
                &src,
                8,
                4,
                pan,
                0.0,
                1.12,
                1.0,
            );
            fb.pixel(4, 2)
        };
        assert_ne!(sample(-0.9), sample(0.9), "pan must shift the picture");
    }

    #[test]
    fn cover_blit_skew_cuts_a_parallelogram() {
        let mut fb = Framebuf::new(10, 10);
        fb.view().fill(0xFF_00_00_00);
        let white = vec![0xFF_FF_FF_FFu32; 4 * 4];
        fb.view().blit_cover(
            Rect::new(0, 0, 10, 10),
            0.0,
            None,
            &white,
            4,
            4,
            0.0,
            4.0,
            1.12,
            1.0,
        );
        assert_eq!(
            fb.pixel(1, 1),
            0xFF_00_00_00,
            "top-left is outside the slant"
        );
        assert_ne!(fb.pixel(1, 8), 0xFF_00_00_00, "bottom-left is inside");
    }

    #[test]
    fn cover_blit_fades_by_opacity() {
        let mut fb = Framebuf::new(10, 10);
        fb.view().fill(0xFF_00_00_00);
        let white = vec![0xFF_FF_FF_FFu32; 4 * 4];
        fb.view().blit_cover(
            Rect::new(0, 0, 10, 10),
            0.0,
            None,
            &white,
            4,
            4,
            0.0,
            0.0,
            1.12,
            0.5,
        );
        let p = fb.pixel(5, 5);
        let r = (p >> 16) & 0xFF;
        assert!((110..=145).contains(&r), "half opacity, got {r}");
    }

    /// The original per-pixel cover blit, kept as the reference for the
    /// fast/AVX2 path: same taps, same packed lerp, same `blend_cov`.
    #[allow(clippy::too_many_arguments)]
    fn reference_cover_blit(
        fb: &mut Framebuf,
        r: Rect,
        clip: Option<Rect>,
        px: &[u32],
        sw: u32,
        sh: u32,
        pan: f32,
        skew: f32,
        zoom: f32,
        opacity: f32,
    ) {
        let k = (sw as f32 / r.w as f32).min(sh as f32 / r.h as f32) / zoom.clamp(0.1, 4.0);
        let spare_x = (sw as f32 - r.w as f32 * k).max(0.0);
        let spare_y = (sh as f32 - r.h as f32 * k).max(0.0);
        let ox = spare_x / 2.0 + pan.clamp(-1.0, 1.0) * spare_x / 2.0;
        let oy = spare_y / 2.0;
        let window = (r.w as f32 - skew.max(0.0)).max(1.0);
        let taps = |n: u32, o: f32, last: u32| -> Vec<(u32, u32, u32)> {
            (0..n)
                .map(|i| {
                    let s = (o + (i as f32 + 0.5) * k - 0.5).max(0.0);
                    let f = s.floor();
                    let a = (f as u32).min(last);
                    (a, (a + 1).min(last), ((s - f) * 256.0) as u32)
                })
                .collect()
        };
        let cols = taps(r.w, ox, sw - 1);
        let rows = taps(r.h, oy, sh - 1);
        let keep = (opacity.clamp(0.0, 1.0) * 256.0) as u32;
        let lerp = |a: u32, b: u32, w: u32| -> u32 {
            let rb = ((a & 0x00ff00ff) * (256 - w) + (b & 0x00ff00ff) * w) >> 8 & 0x00ff00ff;
            let ag =
                (((a >> 8) & 0x00ff00ff) * (256 - w) + ((b >> 8) & 0x00ff00ff) * w) & 0xff00ff00;
            rb | ag
        };
        for y in 0..r.h {
            for x in 0..r.w {
                let ax = r.x + x;
                let ay = r.y + y;
                if skew.abs() > 1e-4 {
                    let t = (y as f32 + 0.5) / r.h as f32;
                    let x0 = r.x as f32 + skew.max(0.0) * (1.0 - t);
                    if ax < x0 as u32 || ax as f32 >= x0 + window {
                        continue;
                    }
                }
                if let Some(c) = clip {
                    if ax < c.x || ay < c.y || ax >= c.right() || ay >= c.bottom() {
                        continue;
                    }
                }
                let (x0, x1, wx) = cols[x as usize];
                let (y0, y1, wy) = rows[y as usize];
                let (r0, r1) = ((y0 * sw) as usize, (y1 * sw) as usize);
                let top = lerp(px[r0 + x0 as usize], px[r0 + x1 as usize], wx);
                let bot = lerp(px[r1 + x0 as usize], px[r1 + x1 as usize], wx);
                let c = lerp(top, bot, wy);
                fb.view().blend_cov(ax, ay, c, ((255 * keep) >> 8) as u8);
            }
        }
    }

    #[test]
    fn cover_blit_fast_path_matches_the_scalar_reference() {
        let (sw, sh) = (16u32, 12u32);
        let opaque: Vec<u32> = (0..sw * sh)
            .map(|i| {
                let x = i % sw;
                let y = i / sw;
                0xFF00_0000
                    | ((x * 13 + y * 5) & 0xFF) << 16
                    | ((y * 17 + x * 3) & 0xFF) << 8
                    | ((x * y + 40) & 0xFF)
            })
            .collect();
        let translucent: Vec<u32> = (0..sw * sh)
            .map(|i| {
                let x = i % sw;
                let y = i / sw;
                let a = (60 + (x * 9 + y * 7) % 196) as u32;
                let r = ((x * 13 + y * 5) % 256) as u32 * a / 255;
                let g = ((y * 17 + x * 3) % 256) as u32 * a / 255;
                let b = ((x * y + 40) % 256) as u32 * a / 255;
                a << 24 | r << 16 | g << 8 | b
            })
            .collect();
        struct Case {
            r: Rect,
            clip: Option<Rect>,
            pan: f32,
            skew: f32,
            zoom: f32,
            opacity: f32,
        }
        let cases = [
            Case {
                r: Rect::new(3, 2, 20, 14),
                clip: Some(Rect::new(5, 3, 12, 10)),
                pan: -0.7,
                skew: 2.5,
                zoom: 1.12,
                opacity: 0.72,
            },
            Case {
                r: Rect::new(0, 0, 30, 18),
                clip: None,
                pan: 0.0,
                skew: 0.0,
                zoom: 1.0,
                opacity: 1.0,
            },
            Case {
                r: Rect::new(4, 1, 17, 22),
                clip: Some(Rect::new(0, 0, 32, 24)),
                pan: 0.9,
                skew: 4.0,
                zoom: 1.12,
                opacity: 1.0,
            },
            Case {
                r: Rect::new(2, 2, 19, 13),
                clip: None,
                pan: -1.0,
                skew: 1.0,
                zoom: 1.3,
                opacity: 0.2,
            },
        ];
        for src in [&opaque, &translucent] {
            for case in &cases {
                let (pw, ph) = (40u32, 30u32);
                let bg = |fb: &mut Framebuf| {
                    for y in 0..ph {
                        for x in 0..pw {
                            fb.view()
                                .blend(x, y, [(x * 5) as u8, (y * 7) as u8, 90, 255]);
                        }
                    }
                };
                let mut fast = Framebuf::new(pw, ph);
                bg(&mut fast);
                let mut reference = fast.clone();
                reference_cover_blit(
                    &mut reference,
                    case.r,
                    case.clip,
                    src,
                    sw,
                    sh,
                    case.pan,
                    case.skew,
                    case.zoom,
                    case.opacity,
                );
                fast.view().blit_cover(
                    case.r,
                    0.0,
                    case.clip,
                    src,
                    sw,
                    sh,
                    case.pan,
                    case.skew,
                    case.zoom,
                    case.opacity,
                );
                for y in 0..ph {
                    for x in 0..pw {
                        assert_eq!(
                            fast.pixel(x, y),
                            reference.pixel(x, y),
                            "cover blit differs at ({x}, {y}) pan={} skew={} opacity={}",
                            case.pan,
                            case.skew,
                            case.opacity
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn blend_cov_zero_is_noop() {
        let mut fb = Framebuf::new(1, 1);
        fb.view().fill(0xAA_11_22_33);
        fb.view().blend_cov(0, 0, 0xFF_FF_FF_FF, 0);
        assert_eq!(fb.pixel(0, 0), 0xAA_11_22_33);
    }

    #[test]
    fn gamma_blend_keeps_half_the_light() {
        // Half coverage of white over black is half the light, i.e. sRGB 188,
        // not the 128 a straight sRGB blend gives.
        let mut fb = Framebuf::new(1, 1);
        fb.view().fill(0xFF_00_00_00);
        fb.view().blend_text(0, 0, 0xFF_FF_FF_FF, 128);
        let lit = (fb.pixel(0, 0) >> 16) & 0xFF;
        assert!((184..=192).contains(&lit), "half light got {lit}");

        let mut old = Framebuf::new(1, 1);
        old.view().fill(0xFF_00_00_00);
        old.view().blend_cov(0, 0, 0xFF_FF_FF_FF, 128);
        let straight = (old.pixel(0, 0) >> 16) & 0xFF;
        assert!(straight < 132, "straight sRGB blend got {straight}");
        assert!(lit > straight + 50, "gamma blend must add real light");
    }

    #[test]
    fn gamma_blend_full_coverage_is_the_source() {
        let mut fb = Framebuf::new(1, 1);
        fb.view().fill(0xFF_20_20_20);
        fb.view().blend_text(0, 0, 0xFF_CD_CD_CD, 255);
        assert_eq!(fb.pixel(0, 0), 0xFF_CD_CD_CD);
    }

    #[test]
    fn gamma_blend_dark_text_on_light_thins() {
        // The same law the other way: a dark stroke over a light card keeps the
        // light it should, so its edges are lighter (thinner) than the sRGB
        // blend would make them. No light theme is affected in the bar today,
        // but text over an inverted card must not gain a halo.
        let mut fb = Framebuf::new(1, 1);
        fb.view().fill(0xFF_FF_FF_FF);
        fb.view().blend_text(0, 0, 0xFF_00_00_00, 128);
        let lit = (fb.pixel(0, 0) >> 16) & 0xFF;
        assert!((184..=192).contains(&lit), "half light got {lit}");
    }

    #[test]
    fn gamma_blend_keeps_translucent_dest_alpha() {
        // Text over a 50 % card: full coverage becomes opaque, partial coverage
        // ends between the two alphas, and the colour never exceeds its alpha.
        let mut fb = Framebuf::new(1, 1);
        fb.view().fill(premul([128, 128, 128, 128]));
        fb.view().blend_text(0, 0, 0xFF_FF_FF_FF, 64);
        let p = fb.pixel(0, 0);
        let a = p >> 24;
        assert!((130..=200).contains(&a), "composite alpha {a}");
        let r = (p >> 16) & 0xFF;
        assert!(r <= a, "premultiplied colour {r} exceeds alpha {a}");
        fb.view().blend_text(0, 0, 0xFF_FF_FF_FF, 255);
        assert_eq!(fb.pixel(0, 0), 0xFF_FF_FF_FF);
    }

    #[test]
    fn shift_up_moves_content_and_clears_bottom() {
        let mut fb = Framebuf::new(2, 4);
        fb.view().fill_rect(0, 2, 2, 2, 0xFF_AA_BB_CC); // bottom half colored
        fb.view().shift_up(2); // rows 2..4 -> 0..2
        assert_eq!(fb.pixel(1, 0), 0xFF_AA_BB_CC, "content slid up");
        assert_eq!(fb.pixel(0, 1), 0xFF_AA_BB_CC);
        assert_eq!(fb.pixel(0, 2), 0, "vacated rows are clear");
        assert_eq!(fb.pixel(0, 3), 0);
        // Overshifting clears everything without panicking.
        fb.view().shift_up(99);
        assert_eq!(fb.count_where(|p| p != 0), 0);
    }

    #[test]
    fn translucent_round_rect_blends_over_opaque() {
        let mut fb = Framebuf::new(10, 10);
        fb.view().fill(0xFF_10_10_10); // opaque background
        fb.view()
            .blend_round_rect(Rect::new(0, 0, 10, 10), 3.0, premul([255, 255, 255, 0x38]));
        let p = fb.pixel(5, 5);
        assert_eq!(p >> 24, 0xFF, "must stay opaque, not punch a hole");
        assert!((p >> 16 & 0xFF) > 0x10, "must lighten toward white");
    }

    #[test]
    fn out_of_bounds_get_is_none() {
        let fb = Framebuf::new(2, 2);
        // Build a read-only view via a fresh mutable one.
        let mut fb2 = Framebuf::new(2, 2);
        let b = fb2.view();
        assert!(b.get(5, 0).is_none());
        assert!(b.get(0, 0).is_some());
        let _ = fb;
    }
}
