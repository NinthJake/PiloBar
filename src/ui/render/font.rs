//! Font rasterization + glyph cache on top of `ab_glyph`.
//!
//! `ab_glyph` rasterizes on demand and holds only the font bytes, so a font
//! costs ~its file size in memory (a few hundred KB) rather than the ~10 MB
//! `fontdue` precomputes per face. Glyphs are cached once per (char, size).
//!
//! [`FontSet`] holds the two families the notch bar uses (mono for the clock,
//! proportional for title/date) and dispatches by [`Family`].

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;

use ab_glyph::{Font, FontArc, PxScale, ScaleFont};

use super::fb::{premul, Buf, Rect};

/// Which typeface family a piece of text uses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Family {
    Mono,
    Sans,
}

struct Glyph {
    w: u32,
    h: u32,
    xmin: i32, // bitmap left edge relative to pen x
    top: i32,  // bitmap top edge above the baseline (px, screen-down coords)
    adv: f32,
    cov: Arc<Vec<u8>>, // 1 byte coverage per pixel, row-major w*h
}

pub struct Painter {
    font: FontArc,
    /// Converts a CSS/Qt-style pixel size (the em square) into ab_glyph's
    /// `PxScale`, which instead sets ascent-descent to that many pixels. For
    /// Noto that made every size ~27% smaller than Quickshell's `pixelSize`.
    em_to_scale: f32,
    cache: RefCell<HashMap<(char, u16), Arc<Glyph>>>,
}

impl Painter {
    pub fn new(path: &str) -> Result<Self, String> {
        // Memory-mapped, not read onto the heap: the pages are shared,
        // file-backed and only the tables actually used become resident.
        // Fonts live for the whole process, so the map is leaked on purpose
        // (package updates replace font files by rename, so a mapped old
        // version stays valid).
        let file = std::fs::File::open(path).map_err(|e| format!("{path}: {e}"))?;
        let map = unsafe { memmap2::Mmap::map(&file) }.map_err(|e| format!("{path}: {e}"))?;
        let bytes: &'static [u8] = &Box::leak(Box::new(map))[..];
        let font = FontArc::new(
            ab_glyph::FontRef::try_from_slice(bytes).map_err(|e| format!("font parse: {e}"))?,
        );
        let em_to_scale = match font.units_per_em() {
            Some(upem) if upem > 0.0 => font.height_unscaled() / upem,
            _ => 1.0,
        };
        Ok(Self {
            font,
            em_to_scale,
            cache: RefCell::new(HashMap::new()),
        })
    }

    fn glyph(&self, ch: char, size: f32) -> Arc<Glyph> {
        let key = (ch, (size * 10.0) as u16);
        if let Some(g) = self.cache.borrow().get(&key) {
            return g.clone();
        }
        let scale = self.scale(size);
        let id = self.font.glyph_id(ch);
        if id.0 == 0 && !ch.is_whitespace() {
            // Not in the font: drawn as nothing (not the empty "tofu" box).
            let g = Arc::new(Glyph {
                w: 0,
                h: 0,
                xmin: 0,
                top: 0,
                adv: 0.0,
                cov: Arc::new(Vec::new()),
            });
            self.cache.borrow_mut().insert(key, g.clone());
            return g;
        }
        let adv = self.font.as_scaled(scale).h_advance(id);

        let (w, h, xmin, top, cov) = match self.font.outline_glyph(id.with_scale(scale)) {
            Some(o) => {
                let b = o.px_bounds();
                let xmin = b.min.x.floor() as i32;
                let w = (b.max.x - b.min.x).ceil().max(0.0) as u32;
                let h = (b.max.y - b.min.y).ceil().max(0.0) as u32;
                let top = (-b.min.y).ceil() as i32; // px above baseline to bitmap top
                let mut cov = vec![0u8; (w as usize) * (h as usize)];
                o.draw(|x, y, v| {
                    if (x as u32) < w && (y as u32) < h {
                        cov[(y as usize) * w as usize + x as usize] =
                            (v.clamp(0.0, 1.0) * 255.0).round() as u8;
                    }
                });
                (w, h, xmin, top, cov)
            }
            None => (0, 0, 0, 0, Vec::new()),
        };

        let g = Arc::new(Glyph {
            w,
            h,
            xmin,
            top,
            adv,
            cov: Arc::new(cov),
        });
        self.cache.borrow_mut().insert(key, g.clone());
        g
    }

    /// The font can draw `ch`.
    pub fn has(&self, ch: char) -> bool {
        ch.is_whitespace() || self.font.glyph_id(ch).0 != 0
    }

    /// `size` is an em size in px (like Qt `font.pixelSize`).
    fn scale(&self, size: f32) -> PxScale {
        PxScale::from(size * self.em_to_scale)
    }

    /// Advance width of `s` in px, plus `tracking` added between glyphs.
    pub fn measure(&self, s: &str, size: f32, tracking: f32) -> u32 {
        let mut pen = 0.0f32;
        let n = s.chars().count();
        for ch in s.chars() {
            pen += self.glyph(ch, size).adv + tracking;
        }
        if n > 0 {
            pen -= tracking; // no trailing tracking
        }
        pen.round() as u32
    }

    /// (ascent, line_height) in px for a given point size, for baseline math.
    /// Uses the scaled metrics (ascent_unscaled is in font units, not px).
    pub fn metrics(&self, size: f32) -> (i32, u32) {
        let sf = self.font.as_scaled(self.scale(size));
        let ascent = sf.ascent();
        let descent = sf.descent();
        (ascent.round() as i32, (ascent - descent).ceil() as u32)
    }

    /// Draw `text` with its pen at `x`, baseline at `baseline`, adding `tracking`
    /// px between glyphs. Pixels outside `clip` (if given) are skipped.
    #[allow(clippy::too_many_arguments)]
    pub fn text(
        &self,
        b: &mut Buf,
        x: i32,
        baseline: i32,
        s: &str,
        rgba: [u8; 4],
        size: f32,
        tracking: f32,
        clip: Option<Rect>,
    ) {
        let src = premul(rgba);
        let (cx0, cy0, cx1, cy1) = match clip {
            Some(r) => (r.x as i32, r.y as i32, r.right() as i32, r.bottom() as i32),
            None => (0, 0, b.w as i32, b.h as i32),
        };
        let mut pen = x as f32;
        for ch in s.chars() {
            let g = self.glyph(ch, size);
            let gx = pen.round() as i32 + g.xmin;
            let gy = baseline - g.top;
            for j in 0..g.h {
                let y = gy + j as i32;
                if y >= b.h as i32 || y >= cy1 {
                    break;
                }
                if y < 0 || y < cy0 {
                    continue; // rows above the surface/clip are skipped, not smeared
                }
                let y = y as u32;
                let row = (j * g.w) as usize;
                for i in 0..g.w {
                    let x = gx + i as i32;
                    if x < 0 || x < cx0 {
                        continue;
                    }
                    if x as u32 >= b.w || x >= cx1 {
                        break;
                    }
                    let cov = g.cov[row + i as usize];
                    if cov != 0 {
                        // Glyph coverage is a fraction of light: composite it in
                        // linear light, or small text comes out thin and faint
                        // on the dark bar (see `Buf::blend_text`).
                        b.blend_text(x as u32, y, src, cov);
                    }
                }
            }
            pen += g.adv + tracking;
        }
    }
}

/// The two families the bar uses, selected per [`Family`].
pub struct FontSet {
    mono: Painter,
    sans: Painter,
}

impl FontSet {
    pub fn new(mono: Painter, sans: Painter) -> Self {
        Self { mono, sans }
    }
    fn pick(&self, f: Family) -> &Painter {
        match f {
            Family::Mono => &self.mono,
            Family::Sans => &self.sans,
        }
    }
    pub fn measure(&self, f: Family, s: &str, size: f32, tracking: f32) -> u32 {
        self.pick(f).measure(s, size, tracking)
    }
    pub fn metrics(&self, f: Family, size: f32) -> (i32, u32) {
        self.pick(f).metrics(size)
    }
    /// `s` shortened with a trailing "…" so it fits `max_w` px (QML
    /// `elide: Text.ElideRight`). Returned unchanged if it already fits.
    pub fn elide(&self, f: Family, s: &str, size: f32, max_w: u32) -> String {
        // Characters the font lacks are dropped (and the gap they leave).
        let p = self.pick(f);
        let cleaned: String;
        let s = if s.chars().all(|c| p.has(c)) {
            s
        } else {
            cleaned = s
                .chars()
                .filter(|c| p.has(*c))
                .collect::<String>()
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ");
            &cleaned
        };
        if self.measure(f, s, size, 0.0) <= max_w {
            return s.to_string();
        }
        let mut chars: Vec<char> = s.chars().collect();
        while !chars.is_empty() {
            chars.pop();
            let cand: String = chars.iter().collect::<String>().trim_end().to_string() + "\u{2026}";
            if self.measure(f, &cand, size, 0.0) <= max_w {
                return cand;
            }
        }
        String::new()
    }
    pub fn text(
        &self,
        b: &mut Buf,
        f: Family,
        x: i32,
        baseline: i32,
        s: &str,
        rgba: [u8; 4],
        size: f32,
        tracking: f32,
        clip: Option<Rect>,
    ) {
        self.pick(f)
            .text(b, x, baseline, s, rgba, size, tracking, clip)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::render::fb::Framebuf;

    fn painter() -> Painter {
        for p in crate::config::MONO_FONTS {
            if let Ok(px) = Painter::new(p) {
                return px;
            }
        }
        panic!("no test font available");
    }

    #[test]
    fn measure_is_positive_and_monotonic() {
        let p = painter();
        let one = p.measure("x", 14.0, 0.0);
        let two = p.measure("xx", 14.0, 0.0);
        assert!(one > 0, "a glyph must have advance width");
        assert!(two > one, "two glyphs advance further than one");
    }

    #[test]
    fn tracking_adds_width() {
        let p = painter();
        let tight = p.measure("abcd", 14.0, 0.0);
        let loose = p.measure("abcd", 14.0, 3.0);
        assert!(loose > tight, "letter-spacing must widen the run");
    }

    #[test]
    fn text_produces_ink_in_its_region() {
        let p = painter();
        let mut fb = Framebuf::new(60, 24);
        fb.view().fill(0xFF_00_00_00);
        p.text(
            &mut fb.view(),
            4,
            18,
            "xiq",
            [255, 255, 255, 255],
            14.0,
            0.0,
            None,
        );
        let lit = fb.count_where(|px| (px >> 24) == 0xFF && (px & 0x00FF_FFFF) > 0);
        assert!(lit > 20, "expected visible glyph pixels, got {lit}");
    }

    #[test]
    fn small_text_keeps_its_light() {
        // At 10 px an "l" stem is one pixel column: coverage blending in sRGB
        // leaves it around half the text colour, linear light keeps most of it.
        let p = painter();
        let mut fb = Framebuf::new(40, 20);
        fb.view().fill(0xFF_14_14_15);
        p.text(
            &mut fb.view(),
            4,
            15,
            "l",
            [205, 205, 205, 255],
            10.0,
            0.0,
            None,
        );
        let mut max = 0u32;
        let mut strong = 0u32;
        for y in 0..20 {
            for x in 0..40 {
                let v = (fb.pixel(x, y) >> 16) & 0xFF;
                if v > 0x30 {
                    max = max.max(v);
                    if v > 0xB4 {
                        strong += 1;
                    }
                }
            }
        }
        eprintln!("10px stem: max {max}, near-full ink px {strong}");
        // A straight sRGB blend would cap this stem near 0x9F; linear light
        // has to keep it above 0xB0 or the fix is not reaching the glyphs.
        assert!(
            max >= 0xB0,
            "stem should keep most of the text colour: {max}"
        );
        assert!(strong >= 1, "expected an inked stem column, got {strong}");
    }

    #[test]
    fn size_is_em_size_like_qt_pixel_size() {
        // A monospace advance is ~0.6 em; with ascent-descent scaling (the old
        // bug) Noto/DejaVu came out ~0.45 em.
        let p = painter();
        let adv = p.measure("0", 20.0, 0.0) as f32;
        assert!((11.0..=13.5).contains(&adv), "advance at 20px em = {adv}");
    }

    #[test]
    fn clip_rect_bounds_the_ink() {
        let p = painter();
        let mut fb = Framebuf::new(60, 24);
        p.text(
            &mut fb.view(),
            4,
            18,
            "xiq",
            [255, 255, 255, 255],
            14.0,
            0.0,
            Some(Rect::new(0, 0, 60, 12)),
        );
        for y in 12..24 {
            for x in 0..60 {
                assert_eq!(fb.pixel(x, y), 0, "ink below the clip at ({x},{y})");
            }
        }
        assert!(fb.count_where(|px| px != 0) > 0, "ink above the clip line");
    }

    #[test]
    fn elide_fits_and_marks() {
        let f = FontSet::new(painter(), painter());
        let long = "a fairly long song title that will not fit";
        let e = f.elide(Family::Mono, long, 13.0, 100);
        assert!(e.ends_with('\u{2026}'), "{e}");
        assert!(f.measure(Family::Mono, &e, 13.0, 0.0) <= 100);
        assert_eq!(f.elide(Family::Mono, "short", 13.0, 100), "short");
    }

    #[test]
    fn glyph_cache_reuses_entries() {
        let p = painter();
        let mut fb = Framebuf::new(40, 24);
        p.text(
            &mut fb.view(),
            0,
            18,
            "a",
            [255, 255, 255, 255],
            14.0,
            0.0,
            None,
        );
        p.text(
            &mut fb.view(),
            0,
            18,
            "a",
            [255, 255, 255, 255],
            14.0,
            0.0,
            None,
        );
        assert_eq!(p.cache.borrow().len(), 1);
    }
}
