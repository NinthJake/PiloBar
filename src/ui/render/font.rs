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
use std::rc::Rc;
use std::sync::Arc;

use ab_glyph::{Font, FontArc, PxScale, ScaleFont};

use super::fb::{premul, Buf, Rect};

/// Which typeface family a piece of text uses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Family {
    Mono,
    Sans,
    /// The sans face with every digit on one advance, so a number that changes
    /// never shifts what is around it. The face's `tnum` table is not applied
    /// by `ab_glyph`, so the digits are centred in the widest digit's cell.
    SansTabular,
}

struct Glyph {
    w: u32,
    h: u32,
    xmin: i32, // bitmap left edge relative to pen x
    top: i32,  // bitmap top edge above the baseline (px, screen-down coords)
    adv: f32,
    cov: Arc<Vec<u8>>, // 1 byte coverage per pixel, row-major w*h
    /// Bounds of the glyph's actual ink inside its bitmap: (x0, y0, x1, y1)
    /// half-open in bitmap pixels, `None` when nothing is drawn.
    ink: Option<(u32, u32, u32, u32)>,
    /// A colour glyph (emoji): premultiplied ARGB, w*h, drawn as is instead of
    /// tinting `cov` with the text colour.
    color: Option<Arc<Vec<u32>>>,
}

/// Colour emoji fallback: a CBDT/sbix bitmap font (Noto Color Emoji). Only
/// characters the primary font lacks come here.
pub struct Emoji {
    face: ttf_parser::Face<'static>,
    upem: f32,
}

/// Skin-tone modifiers, variation selectors and the joiner draw nothing and
/// take no room: a sequence shows its base emoji.
fn is_emoji_mark(ch: char) -> bool {
    matches!(ch, '\u{FE0E}' | '\u{FE0F}' | '\u{200D}' | '\u{20E3}' | '\u{1F3FB}'..='\u{1F3FF}')
}

impl Emoji {
    pub fn new(path: &str) -> Result<Self, String> {
        let file = std::fs::File::open(path).map_err(|e| format!("{path}: {e}"))?;
        let map = unsafe { memmap2::Mmap::map(&file) }.map_err(|e| format!("{path}: {e}"))?;
        let bytes: &'static [u8] = &Box::leak(Box::new(map))[..];
        let face = ttf_parser::Face::parse(bytes, 0).map_err(|e| format!("emoji parse: {e}"))?;
        let upem = face.units_per_em() as f32;
        // A font without bitmap strikes is no emoji font.
        let probe = face.glyph_index('\u{1F600}').ok_or("no emoji in font")?;
        face.glyph_raster_image(probe, 128).ok_or("no bitmap strikes")?;
        Ok(Self { face, upem })
    }

    fn has(&self, ch: char) -> bool {
        is_emoji_mark(ch)
            || self
                .face
                .glyph_index(ch)
                .map_or(false, |g| self.face.glyph_raster_image(g, 128).is_some())
    }

    /// The emoji drawn `size` px em, box-filtered down from the strike.
    fn render(&self, ch: char, size: f32) -> Option<Glyph> {
        if is_emoji_mark(ch) {
            return Some(Glyph { w: 0, h: 0, xmin: 0, top: 0, adv: 0.0, cov: Arc::new(Vec::new()), ink: None, color: None });
        }
        let id = self.face.glyph_index(ch)?;
        let img = self.face.glyph_raster_image(id, (size * 2.0).ceil() as u16)?;
        if img.format != ttf_parser::RasterImageFormat::PNG {
            return None;
        }
        let mut dec = png::Decoder::new(std::io::Cursor::new(img.data));
        dec.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
        let mut rd = dec.read_info().ok()?;
        let mut buf = vec![0u8; rd.output_buffer_size()];
        let info = rd.next_frame(&mut buf).ok()?;
        let (iw, ih) = (info.width as usize, info.height as usize);
        let ch_n = match info.color_type {
            png::ColorType::Rgba => 4,
            png::ColorType::Rgb => 3,
            _ => return None,
        };
        let k = size / img.pixels_per_em.max(1) as f32;
        let w = ((iw as f32 * k).round() as usize).max(1);
        let h = ((ih as f32 * k).round() as usize).max(1);
        let mut out = vec![0u32; w * h];
        for dy in 0..h {
            let y0 = dy * ih / h;
            let y1 = (((dy + 1) * ih).div_ceil(h)).clamp(y0 + 1, ih);
            for dx in 0..w {
                let x0 = dx * iw / w;
                let x1 = (((dx + 1) * iw).div_ceil(w)).clamp(x0 + 1, iw);
                let (mut r, mut g, mut b, mut a) = (0u32, 0u32, 0u32, 0u32);
                for sy in y0..y1 {
                    for sx in x0..x1 {
                        let p = &buf[(sy * iw + sx) * ch_n..];
                        let pa = if ch_n == 4 { p[3] as u32 } else { 255 };
                        r += p[0] as u32 * pa;
                        g += p[1] as u32 * pa;
                        b += p[2] as u32 * pa;
                        a += pa;
                    }
                }
                let n = ((y1 - y0) * (x1 - x0)) as u32;
                // Sums are premultiplied by 255; average and rescale.
                out[dy * w + dx] = (a / n) << 24 | (r / n / 255) << 16 | (g / n / 255) << 8 | (b / n / 255);
            }
        }
        let adv = self.face.glyph_hor_advance(id).map_or(w as f32, |a| a as f32 * size / self.upem);
        Some(Glyph {
            w: w as u32,
            h: h as u32,
            xmin: (img.x as f32 * k).round() as i32,
            top: ((img.y as f32 + ih as f32) * k).round() as i32,
            adv,
            cov: Arc::new(Vec::new()),
            ink: None,
            color: Some(Arc::new(out)),
        })
    }
}

pub struct Painter {
    font: FontArc,
    /// Converts a CSS/Qt-style pixel size (the em square) into ab_glyph's
    /// `PxScale`, which instead sets ascent-descent to that many pixels. For
    /// Noto that made every size ~27% smaller than Quickshell's `pixelSize`.
    em_to_scale: f32,
    cache: RefCell<HashMap<(char, u16), Arc<Glyph>>>,
    emoji: Option<Rc<Emoji>>,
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
            emoji: None,
        })
    }

    /// Draw characters this font lacks from `emoji`, in colour.
    pub fn with_emoji(mut self, emoji: Option<Rc<Emoji>>) -> Self {
        self.emoji = emoji;
        self
    }

    fn glyph(&self, ch: char, size: f32) -> Arc<Glyph> {
        let key = (ch, (size * 10.0) as u16);
        if let Some(g) = self.cache.borrow().get(&key) {
            return g.clone();
        }
        let scale = self.scale(size);
        let id = self.font.glyph_id(ch);
        if id.0 == 0 && !ch.is_whitespace() {
            // Not in the font: the emoji font's colour glyph if it has one,
            // else nothing (not the empty "tofu" box).
            let g = Arc::new(
                self.emoji
                    .as_ref()
                    .and_then(|e| e.render(ch, size))
                    .unwrap_or(Glyph {
                        w: 0,
                        h: 0,
                        xmin: 0,
                        top: 0,
                        adv: 0.0,
                        cov: Arc::new(Vec::new()),
                        ink: None,
                        color: None,
                    }),
            );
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

        let mut ink: Option<(u32, u32, u32, u32)> = None;
        for y in 0..h {
            for x in 0..w {
                if cov[(y * w + x) as usize] != 0 {
                    let e = ink.get_or_insert((x, y, x + 1, y + 1));
                    e.0 = e.0.min(x);
                    e.1 = e.1.min(y);
                    e.2 = e.2.max(x + 1);
                    e.3 = e.3.max(y + 1);
                }
            }
        }
        let g = Arc::new(Glyph {
            w,
            h,
            xmin,
            top,
            adv,
            cov: Arc::new(cov),
            ink,
            color: None,
        });
        self.cache.borrow_mut().insert(key, g.clone());
        g
    }

    /// The font can draw `ch`.
    pub fn has(&self, ch: char) -> bool {
        ch.is_whitespace()
            || self.font.glyph_id(ch).0 != 0
            || self.emoji.as_ref().map_or(false, |e| e.has(ch))
    }

    /// `size` is an em size in px (like Qt `font.pixelSize`).
    fn scale(&self, size: f32) -> PxScale {
        PxScale::from(size * self.em_to_scale)
    }

    /// The widest digit's advance.
    fn digit_cell(&self, size: f32) -> f32 {
        ('0'..='9').fold(0.0, |w, c| w.max(self.glyph(c, size).adv))
    }

    /// How far the pen moves past `g`, and how far into that room `g` is drawn.
    fn place(&self, ch: char, g: &Glyph, size: f32, tabular: bool) -> (f32, f32) {
        if tabular && ch.is_ascii_digit() {
            let cell = self.digit_cell(size);
            (cell, (cell - g.adv) / 2.0)
        } else {
            (g.adv, 0.0)
        }
    }

    /// Advance width of `s` in px, plus `tracking` added between glyphs.
    pub fn measure(&self, s: &str, size: f32, tracking: f32) -> u32 {
        self.measure_with(s, size, tracking, false)
    }

    fn measure_with(&self, s: &str, size: f32, tracking: f32, tabular: bool) -> u32 {
        let mut pen = 0.0f32;
        let n = s.chars().count();
        for ch in s.chars() {
            pen += self.place(ch, &self.glyph(ch, size), size, tabular).0 + tracking;
        }
        if n > 0 {
            pen -= tracking; // no trailing tracking
        }
        pen.round() as u32
    }

    /// The box of actual drawn ink for one character, relative to the pen
    /// origin (x) and baseline (y grows down), in pixels: (left, top, right,
    /// bottom). `None` when the glyph draws nothing.
    pub fn ink_box(&self, ch: char, size: f32) -> Option<(f32, f32, f32, f32)> {
        let g = self.glyph(ch, size);
        let (x0, y0, x1, y1) = g.ink?;
        Some((
            (g.xmin + x0 as i32) as f32,
            (-g.top + y0 as i32) as f32,
            (g.xmin + x1 as i32) as f32,
            (-g.top + y1 as i32) as f32,
        ))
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
        self.text_with(b, x, baseline, s, rgba, size, tracking, clip, false)
    }

    #[allow(clippy::too_many_arguments)]
    fn text_with(
        &self,
        b: &mut Buf,
        x: i32,
        baseline: i32,
        s: &str,
        rgba: [u8; 4],
        size: f32,
        tracking: f32,
        clip: Option<Rect>,
        tabular: bool,
    ) {
        let src = premul(rgba);
        let (cx0, cy0, cx1, cy1) = match clip {
            Some(r) => (r.x as i32, r.y as i32, r.right() as i32, r.bottom() as i32),
            None => (0, 0, b.w as i32, b.h as i32),
        };
        let mut pen = x as f32;
        for ch in s.chars() {
            let g = self.glyph(ch, size);
            let (adv, inset) = self.place(ch, &g, size, tabular);
            let gx = (pen + inset).round() as i32 + g.xmin;
            let gy = baseline - g.top;
            if let Some(col) = &g.color {
                draw_color(b, gx, gy, &g, col, rgba[3], (cx0, cy0, cx1, cy1));
                pen += adv + tracking;
                continue;
            }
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
            pen += adv + tracking;
        }
    }
}

/// Composite a premultiplied colour glyph, `alpha` scaling its opacity.
fn draw_color(b: &mut Buf, gx: i32, gy: i32, g: &Glyph, col: &[u32], alpha: u8, clip: (i32, i32, i32, i32)) {
    let (cx0, cy0, cx1, cy1) = clip;
    for j in 0..g.h as i32 {
        let y = gy + j;
        if y < 0 || y < cy0 {
            continue;
        }
        if y >= b.h as i32 || y >= cy1 {
            break;
        }
        for i in 0..g.w as i32 {
            let x = gx + i;
            if x < 0 || x < cx0 {
                continue;
            }
            if x >= b.w as i32 || x >= cx1 {
                break;
            }
            let mut s = col[(j as u32 * g.w + i as u32) as usize];
            if s >> 24 == 0 {
                continue;
            }
            if alpha != 255 {
                let m = alpha as u32;
                s = ((s >> 24) * m / 255) << 24
                    | ((s >> 16 & 0xFF) * m / 255) << 16
                    | ((s >> 8 & 0xFF) * m / 255) << 8
                    | (s & 0xFF) * m / 255;
            }
            b.blend_premul(x as u32, y as u32, s);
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
            Family::Sans | Family::SansTabular => &self.sans,
        }
    }
    pub fn measure(&self, f: Family, s: &str, size: f32, tracking: f32) -> u32 {
        self.pick(f)
            .measure_with(s, size, tracking, f == Family::SansTabular)
    }
    pub fn metrics(&self, f: Family, size: f32) -> (i32, u32) {
        self.pick(f).metrics(size)
    }
    /// Actual ink bounds of one glyph relative to pen/baseline (y down).
    pub fn ink_box(&self, f: Family, ch: char, size: f32) -> Option<(f32, f32, f32, f32)> {
        self.pick(f).ink_box(ch, size)
    }
    /// The coverage bitmap of `ch`'s drawn glyph: width, height and one byte
    /// per pixel, the box [`ink_box`](Self::ink_box) measures.
    pub fn glyph_coverage(&self, f: Family, ch: char, size: f32) -> Option<(u32, u32, Vec<u8>)> {
        let g = self.pick(f).glyph(ch, size);
        let (x0, y0, x1, y1) = g.ink?;
        let (w, h) = (x1 - x0, y1 - y0);
        let cov = (y0..y1)
            .flat_map(|y| g.cov[(y * g.w + x0) as usize..(y * g.w + x1) as usize].to_vec())
            .collect();
        Some((w, h, cov))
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
        self.pick(f).text_with(
            b,
            x,
            baseline,
            s,
            rgba,
            size,
            tracking,
            clip,
            f == Family::SansTabular,
        )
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

    fn with_emoji() -> Option<Painter> {
        let e = crate::config::EMOJI_FONTS.iter().find_map(|p| Emoji::new(p).ok())?;
        Some(painter().with_emoji(Some(Rc::new(e))))
    }

    #[test]
    fn emoji_draw_in_colour_with_an_advance() {
        let Some(p) = with_emoji() else { return };
        let plain = painter();
        assert_eq!(plain.measure("\u{1F600}", 16.0, 0.0), 0);
        let w = p.measure("a\u{1F600}", 16.0, 0.0);
        assert!(w > p.measure("a", 16.0, 0.0) + 10, "{w}");
        // a skin tone or variation selector adds no width
        assert_eq!(p.measure("\u{1F44D}\u{1F3FD}\u{FE0F}", 16.0, 0.0), p.measure("\u{1F44D}", 16.0, 0.0));
        let mut fb = Framebuf::new(60, 30);
        p.text(&mut fb.view(), 2, 22, "\u{1F600}", [255, 255, 255, 255], 16.0, 0.0, None);
        // colour: some inked pixel is not a grey of the white text colour
        let tinted = fb.count_where(|px| {
            let (r, g, b) = (px >> 16 & 0xFF, px >> 8 & 0xFF, px & 0xFF);
            px >> 24 != 0 && (r != g || g != b)
        }) > 20;
        assert!(tinted);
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
