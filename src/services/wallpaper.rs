//! Wallpaper images, off the main thread: listing the folder(s), decoding a
//! wallpaper cover-scaled to a screen, and handing the pixels back through a
//! pipe so the compositor loop can wake without polling.
//!
//! Adapted from xiq's `services/wallpaper.rs` (MIT), trimmed to the
//! background surface Pilo draws itself.

use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;

use memmap2::MmapMut;
use zune_core::colorspace::ColorSpace;
use zune_core::options::DecoderOptions;

/// Picker thumbnail size (3:5, tall and slim like the carousel panels).
pub const THUMB_W: u32 = 360;
pub const THUMB_H: u32 = 600;

pub enum Job {
    /// Decode `path` cover-scaled to `w`×`h` for output `out`.
    Full {
        path: PathBuf,
        w: u32,
        h: u32,
        out: usize,
    },
    /// Decode `path` at `w`×`h` for the picker to press Enter on without
    /// waiting (T30). Same work as `Full`, kept apart so it never disturbs the
    /// change the layer has in flight.
    Preview {
        path: PathBuf,
        w: u32,
        h: u32,
        out: usize,
    },
    /// Square thumbnails for the picker, in order.
    Thumbs(Vec<PathBuf>),
    /// Cover-scale the middle of a picture already decoded (the one on
    /// screen) to the launcher's strip. `key` comes back with it.
    Strip {
        src: Arc<Vec<u32>>,
        sw: u32,
        sh: u32,
        w: u32,
        h: u32,
        key: (usize, u32, u32),
    },
}

pub enum Done {
    Full {
        path: PathBuf,
        out: usize,
        px: Option<Arc<Vec<u32>>>,
        w: u32,
        h: u32,
    },
    Preview {
        path: PathBuf,
        out: usize,
        px: Option<Arc<Vec<u32>>>,
        w: u32,
        h: u32,
    },
    Thumb {
        path: PathBuf,
        px: Option<Arc<Vec<u32>>>,
    },
    Strip {
        key: (usize, u32, u32),
        px: Vec<u32>,
    },
}

pub struct Loader {
    tx: Sender<Job>,
    rx: Receiver<Done>,
    wake: OwnedFd,
}

/// Image files under `dir`, recursively (collections are folders), sorted by
/// path. Hidden folders and files are skipped.
pub fn list(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    walk(dir, &mut out, 0);
    out.sort();
    out
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>, depth: u32) {
    if depth > 6 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with('.') {
            continue;
        }
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_dir() {
            walk(&path, out, depth + 1);
        } else if kind.is_file() {
            let ext = path
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or_default()
                .to_ascii_lowercase();
            if matches!(ext.as_str(), "jpg" | "jpeg" | "png") {
                out.push(path);
            }
        }
    }
}

/// A decoded picture, straight (non-premultiplied) RGBA8.
pub struct Image {
    pub w: u32,
    pub h: u32,
    pub rgba: Vec<u8>,
}

/// Decode JPEG or PNG (sniffed by magic bytes) to RGBA8.
pub fn decode(data: &[u8]) -> Option<Image> {
    if data.starts_with(&[0xFF, 0xD8]) {
        let opts = DecoderOptions::default().jpeg_set_out_colorspace(ColorSpace::RGBA);
        let mut d = zune_jpeg::JpegDecoder::new_with_options(data, opts);
        let px = d.decode().ok()?;
        let (w, h) = d.dimensions()?;
        return (px.len() == w * h * 4).then(|| Image {
            w: w as u32,
            h: h as u32,
            rgba: px,
        });
    }
    if data.starts_with(b"\x89PNG") {
        let opts = DecoderOptions::default()
            .png_set_strip_to_8bit(true)
            .png_set_add_alpha_channel(true);
        let mut d = zune_png::PngDecoder::new_with_options(data, opts);
        let px = d.decode_raw().ok()?;
        let (w, h) = d.get_dimensions()?;
        let rgba = match d.get_colorspace()? {
            ColorSpace::RGBA => px,
            ColorSpace::RGB => px
                .chunks_exact(3)
                .flat_map(|c| [c[0], c[1], c[2], 255])
                .collect(),
            ColorSpace::LumaA => px
                .chunks_exact(2)
                .flat_map(|c| [c[0], c[0], c[0], c[1]])
                .collect(),
            ColorSpace::Luma => px.iter().flat_map(|&l| [l, l, l, 255]).collect(),
            _ => return None,
        };
        return (rgba.len() == w * h * 4).then(|| Image {
            w: w as u32,
            h: h as u32,
            rgba,
        });
    }
    None
}

/// Scale `img` to a `size`×`size` square, cropping the longer side to the
/// centre, premultiplied. Area-averaging, so downscaled art stays smooth.
pub fn cover_square(img: &Image, size: u32) -> Vec<u32> {
    let side = img.w.min(img.h) as f32;
    let (cx, cy) = ((img.w as f32 - side) / 2.0, (img.h as f32 - side) / 2.0);
    let step = side / size as f32;
    let mut out = vec![0u32; (size * size) as usize];
    for dy in 0..size {
        let sy0 = cy + dy as f32 * step;
        let (y0, y1) = (
            sy0 as u32,
            ((sy0 + step).ceil() as u32).clamp(sy0 as u32 + 1, img.h),
        );
        for dx in 0..size {
            let sx0 = cx + dx as f32 * step;
            let (x0, x1) = (
                sx0 as u32,
                ((sx0 + step).ceil() as u32).clamp(sx0 as u32 + 1, img.w),
            );
            let mut acc = [0u32; 4];
            let mut n = 0u32;
            for y in y0..y1.min(img.h) {
                for x in x0..x1.min(img.w) {
                    let i = ((y * img.w + x) * 4) as usize;
                    for c in 0..4 {
                        acc[c] += img.rgba[i + c] as u32;
                    }
                    n += 1;
                }
            }
            let n = n.max(1);
            let rgba = [
                (acc[0] / n) as u8,
                (acc[1] / n) as u8,
                (acc[2] / n) as u8,
                (acc[3] / n) as u8,
            ];
            out[(dy * size + dx) as usize] = crate::ui::render::fb::premul(rgba);
        }
    }
    out
}

fn thumb_cache(path: &Path) -> Option<PathBuf> {
    use std::hash::{Hash, Hasher};
    let meta = std::fs::metadata(path).ok()?;
    let mut h = std::collections::hash_map::DefaultHasher::new();
    path.hash(&mut h);
    meta.len().hash(&mut h);
    meta.modified().ok()?.hash(&mut h);
    let base = std::env::var_os("XDG_CACHE_HOME")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))?;
    Some(base.join(format!(
        "pilo/thumbs/{:016x}-{THUMB_W}x{THUMB_H}.raw",
        h.finish()
    )))
}

fn thumb(path: &Path) -> Option<Arc<Vec<u32>>> {
    let cache = thumb_cache(path);
    if let Some(bytes) = cache.as_ref().and_then(|c| std::fs::read(c).ok()) {
        if bytes.len() == (THUMB_W * THUMB_H * 4) as usize {
            return Some(Arc::new(
                bytes
                    .chunks_exact(4)
                    .map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]]))
                    .collect(),
            ));
        }
    }
    let img = decode(&std::fs::read(path).ok()?)?;
    let px = cover_scale(&img.rgba, img.w, img.h, THUMB_W, THUMB_H);
    if let Some(c) = cache {
        if let Some(dir) = c.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let bytes: Vec<u8> = px.iter().flat_map(|p| p.to_le_bytes()).collect();
        let _ = std::fs::write(c, bytes);
    }
    Some(Arc::new(px))
}

/// The middle of the opaque premultiplied `src` (`sw`×`sh`) that has the
/// shape of `w`×`h`, box-filtered down to it. Empty for a short buffer.
pub fn cover_px(src: &[u32], sw: u32, sh: u32, w: u32, h: u32) -> Vec<u32> {
    if sw == 0 || sh == 0 || w == 0 || h == 0 || src.len() < (sw as usize * sh as usize) {
        return Vec::new();
    }
    let (cw, ch) = if sw as u64 * h as u64 > sh as u64 * w as u64 {
        (((sh as u64 * w as u64 / h as u64) as u32).max(1), sh)
    } else {
        (sw, ((sw as u64 * h as u64 / w as u64) as u32).max(1))
    };
    let (ox, oy) = ((sw - cw) / 2, (sh - ch) / 2);
    let span = |i: u32, len: u32, out: u32| {
        let a = (i as u64 * len as u64 / out as u64) as u32;
        let b = ((i as u64 + 1) * len as u64 / out as u64) as u32;
        a.min(len - 1)..b.max(a + 1).min(len)
    };
    let mut out = Vec::with_capacity(w as usize * h as usize);
    for y in 0..h {
        let rows = span(y, ch, h);
        for x in 0..w {
            let cols = span(x, cw, w);
            let mut sum = [0u32; 3];
            for sy in rows.clone() {
                let line = ((oy + sy) * sw + ox) as usize;
                for &p in &src[line + cols.start as usize..line + cols.end as usize] {
                    sum[0] += (p >> 16) & 0xff;
                    sum[1] += (p >> 8) & 0xff;
                    sum[2] += p & 0xff;
                }
            }
            let n = (rows.len() * cols.len()) as u32;
            out.push(0xff00_0000 | (sum[0] / n) << 16 | (sum[1] / n) << 8 | (sum[2] / n));
        }
    }
    out
}

/// Box-filtered cover scale of RGBA `src` (`sw`×`sh`) to `w`×`h`,
/// premultiplied, opaque.
///
/// The source spans are the same as they always were, but they are computed
/// once per row and per column instead of per pixel: the inner loop is then
/// plain integer work, which is most of the cost of a wallpaper change.
pub fn cover_scale(src: &[u8], sw: u32, sh: u32, w: u32, h: u32) -> Vec<u32> {
    let mut out = vec![0u32; (w * h) as usize];
    if sw == 0 || sh == 0 || w == 0 || h == 0 || src.len() < (sw * sh * 4) as usize {
        return out;
    }
    // Source window with the target's aspect, centred.
    let (sa, ta) = (sw as f64 / sh as f64, w as f64 / h as f64);
    let (cw, ch) = if sa > ta {
        ((sh as f64 * ta) as u32, sh)
    } else {
        (sw, (sw as f64 / ta) as u32)
    };
    let (ox, oy) = ((sw - cw) / 2, (sh - ch) / 2);
    let (kx, ky) = (cw as f64 / w as f64, ch as f64 / h as f64);
    let cols: Vec<(u32, u32, u32)> = (0..w)
        .map(|x| {
            let x0 = ox + (x as f64 * kx) as u32;
            let x1 = (ox + ((x + 1) as f64 * kx).ceil() as u32)
                .min(ox + cw)
                .max(x0 + 1);
            (x0, x1, ((x1 - x0) / 4).max(1))
        })
        .collect();
    let rows: Vec<(u32, u32, u32)> = (0..h)
        .map(|y| {
            let y0 = oy + (y as f64 * ky) as u32;
            let y1 = (oy + ((y + 1) as f64 * ky).ceil() as u32)
                .min(oy + ch)
                .max(y0 + 1);
            (y0, y1, ((y1 - y0) / 4).max(1))
        })
        .collect();
    let row = |y: u32, line: &mut [u32]| {
        let (y0, y1, sty) = rows[y as usize];
        for (x, px) in line.iter_mut().enumerate() {
            let (x0, x1, stx) = cols[x];
            let (mut r, mut g, mut b, mut n) = (0u32, 0u32, 0u32, 0u32);
            let mut sy = y0;
            while sy < y1 {
                let base = (sy.min(sh - 1) * sw) as usize;
                let mut sx = x0;
                while sx < x1 {
                    // Box filter, sampled sparsely for big downscales (≤ 4×4 taps).
                    let i = (base + sx.min(sw - 1) as usize) * 4;
                    r += src[i] as u32;
                    g += src[i + 1] as u32;
                    b += src[i + 2] as u32;
                    n += 1;
                    sx += stx;
                }
                sy += sty;
            }
            *px = 0xFF00_0000 | (r / n) << 16 | (g / n) << 8 | (b / n);
        }
    };
    // A full-output scale is worth spreading over cores: the change then takes
    // a fraction of the wall time it used to, next to whatever is rendering.
    let workers = if (w as u64 * h as u64) >= 1 << 19 {
        threads().min(h as usize)
    } else {
        1
    };
    if workers <= 1 || h == 1 {
        for (y, line) in out.chunks_mut(w as usize).enumerate() {
            row(y as u32, line);
        }
    } else {
        let per = h.div_ceil(workers as u32);
        std::thread::scope(|s| {
            for (chunk, ys) in out
                .chunks_mut((per * w) as usize)
                .zip((0..h).step_by(per as usize))
            {
                let row = &row;
                s.spawn(move || {
                    for (k, line) in chunk.chunks_mut(w as usize).enumerate() {
                        row(ys + k as u32, line);
                    }
                });
            }
        });
    }
    out
}

/// How many threads to spread one worker job over, leaving the machines that
/// matter (the compositor, whatever is on screen) their cores.
fn threads() -> usize {
    std::thread::available_parallelism()
        .map(|n| n.get().saturating_sub(1).clamp(1, 4))
        .unwrap_or(1)
}

/// Packed lerp of opaque premultiplied pixels, t in 0..=256.
pub const fn lerp_px(a: u32, b: u32, t: u32) -> u32 {
    let rb = ((a & 0x00ff00ff) * (256 - t) + (b & 0x00ff00ff) * t) >> 8 & 0x00ff00ff;
    let g = (((a >> 8) & 0xff) * (256 - t) + ((b >> 8) & 0xff) * t) >> 8 & 0xff;
    0xFF00_0000 | rb | g << 8
}

/// Blend premultiplied ARGB `old` towards `new` by `t` (0..=256) into `dst`.
/// Written to be safe to call on any thread: the picture pixels are read-only
/// and `dst` is a disjoint slice of the target buffer.
pub fn blend_into(dst: &mut [u32], old: &[u32], new: &[u32], t: u32) {
    let n = dst.len().min(old.len()).min(new.len());
    if n == 0 {
        return;
    }
    let (dst, old, new) = (&mut dst[..n], &old[..n], &new[..n]);
    #[cfg(target_arch = "x86_64")]
    {
        // SSE2 is baseline on x86-64, and this is the hot loop of a fade.
        unsafe { blend_sse2(dst, old, new, t) };
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        for (k, p) in dst.iter_mut().enumerate() {
            *p = lerp_px(old[k], new[k], t);
        }
    }
}

#[cfg(target_arch = "x86_64")]
#[inline]
unsafe fn blend_sse2(dst: &mut [u32], old: &[u32], new: &[u32], t: u32) {
    use std::arch::x86_64::*;
    let ti = _mm_set1_epi16(t as i16);
    let si = _mm_set1_epi16(256 - t as i16);
    let zero = _mm_setzero_si128();
    let mut k = 0usize;
    let n = dst.len();
    while k + 8 <= n {
        // Four pixels per 16-byte load; each is B,G,R,A bytes. Unpacking to
        // u16 lanes lets the multiply stay exact: the two weights sum to 256.
        let one = |a: __m128i, b: __m128i| -> __m128i {
            let a = _mm_unpacklo_epi8(a, zero);
            let b = _mm_unpacklo_epi8(b, zero);
            _mm_srli_epi16(
                _mm_add_epi16(_mm_mullo_epi16(a, si), _mm_mullo_epi16(b, ti)),
                8,
            )
        };
        let hi = |a: __m128i, b: __m128i| -> __m128i {
            let a = _mm_unpackhi_epi8(a, zero);
            let b = _mm_unpackhi_epi8(b, zero);
            _mm_srli_epi16(
                _mm_add_epi16(_mm_mullo_epi16(a, si), _mm_mullo_epi16(b, ti)),
                8,
            )
        };
        let a0 = _mm_loadu_si128(old.as_ptr().add(k).cast());
        let b0 = _mm_loadu_si128(new.as_ptr().add(k).cast());
        let a1 = _mm_loadu_si128(old.as_ptr().add(k + 4).cast());
        let b1 = _mm_loadu_si128(new.as_ptr().add(k + 4).cast());
        let p0 = _mm_packus_epi16(one(a0, b0), hi(a0, b0));
        let p1 = _mm_packus_epi16(one(a1, b1), hi(a1, b1));
        _mm_storeu_si128(dst.as_mut_ptr().add(k).cast(), p0);
        _mm_storeu_si128(dst.as_mut_ptr().add(k + 4).cast(), p1);
        k += 8;
    }
    while k < n {
        *dst.get_unchecked_mut(k) =
            lerp_px(*old.get_unchecked(k), *new.get_unchecked(k), t);
        k += 1;
    }
}

/// One fade frame for the blend thread: the pixels of the two pictures, and a
/// reserved shm slot to paint them into.
pub struct BlendJob {
    pub out: usize,
    pub token: u64,
    /// Bumped whenever a surface allocates new buffers, so a stale frame can
    /// never be committed into the wrong slot.
    pub gen: u64,
    pub slot: usize,
    /// The slot's mapping (kept alive here, so an unplug cannot free it
    /// under the painter) and the slot's offset in pixels.
    pub mem: Arc<MmapMut>,
    pub off_px: usize,
    pub w: u32,
    pub h: u32,
    pub old: Arc<Vec<u32>>,
    pub new: Arc<Vec<u32>>,
    pub t: u32,
}

pub struct BlendDone {
    pub out: usize,
    pub token: u64,
    pub gen: u64,
    pub slot: usize,
}

/// The fade painter: its own thread, so a slow decode in [`Loader`] never
/// stalls a crossfade and the frame loop only commits what it painted.
pub struct Blender {
    tx: Sender<BlendJob>,
    rx: Receiver<BlendDone>,
    wake: OwnedFd,
}

impl Blender {
    pub fn spawn() -> Option<Self> {
        let mut fds = [0i32; 2];
        if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC | libc::O_NONBLOCK) } != 0 {
            return None;
        }
        let (wake, wake_w) =
            unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) };
        let (tx, jobs) = channel::<BlendJob>();
        let (done_tx, rx) = channel();
        std::thread::Builder::new()
            .name("pilo-blend".into())
            .spawn(move || {
                let poke = || unsafe { libc::write(wake_w.as_raw_fd(), [1u8].as_ptr().cast(), 1) };
                for job in jobs {
                    let n = (job.w as usize * job.h as usize)
                        .min(job.old.len())
                        .min(job.new.len());
                    let row = job.w as usize;
                    // SAFETY: the slot was handed over untouched by the frame
                    // loop and the mapping stays alive through `job.mem`; the
                    // chunks below are disjoint rows of the same buffer.
                    let base = job.mem.as_ptr() as usize + job.off_px * 4;
                    let parts = threads().min(job.h as usize).max(1);
                    let per = job.h.div_ceil(parts as u32) as usize;
                    let paint = |y0: usize, y1: usize| {
                        for y in y0..y1 {
                            let a = y * row;
                            let b = (a + row).min(n);
                            if a >= b {
                                break;
                            }
                            let dst = unsafe {
                                std::slice::from_raw_parts_mut((base + a * 4) as *mut u32, b - a)
                            };
                            blend_into(dst, &job.old[a..b], &job.new[a..b], job.t);
                        }
                    };
                    if parts <= 1 {
                        paint(0, job.h as usize);
                    } else {
                        use std::sync::atomic::{AtomicUsize, Ordering};
                        let next = AtomicUsize::new(0);
                        std::thread::scope(|s| {
                            for _ in 0..parts {
                                s.spawn(|| loop {
                                    let y = next.fetch_add(per, Ordering::Relaxed);
                                    if y >= job.h as usize {
                                        break;
                                    }
                                    paint(y, (y + per).min(job.h as usize));
                                });
                            }
                        });
                    }
                    if done_tx
                        .send(BlendDone {
                            out: job.out,
                            token: job.token,
                            gen: job.gen,
                            slot: job.slot,
                        })
                        .is_err()
                    {
                        break;
                    }
                    poke();
                }
            })
            .ok()?;
        Some(Self { tx, rx, wake })
    }

    pub fn fd(&self) -> RawFd {
        self.wake.as_raw_fd()
    }

    /// Hand a frame to the painter. Returns false when the thread is gone
    /// (it failed to start or died), so the caller can show the picture
    /// directly instead of waiting for a frame that will never land.
    pub fn send(&self, job: BlendJob) -> bool {
        self.tx.send(job).is_ok()
    }

    pub fn take(&self) -> Vec<BlendDone> {
        let mut sink = [0u8; 64];
        while unsafe { libc::read(self.wake.as_raw_fd(), sink.as_mut_ptr().cast(), sink.len()) } > 0
        {
        }
        self.rx.try_iter().collect()
    }
}

impl Loader {
    pub fn spawn() -> Option<Self> {
        let mut fds = [0i32; 2];
        if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC | libc::O_NONBLOCK) } != 0 {
            return None;
        }
        let (wake, wake_w) =
            unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) };
        let (tx, jobs) = channel::<Job>();
        let (done_tx, rx) = channel();
        std::thread::Builder::new()
            .name("pilo-wallpaper".into())
            .spawn(move || {
                let poke = || unsafe { libc::write(wake_w.as_raw_fd(), [1u8].as_ptr().cast(), 1) };
                for job in jobs {
                    match job {
                        Job::Full { path, w, h, out } => {
                            let px = std::fs::read(&path)
                                .ok()
                                .and_then(|bytes| decode(&bytes))
                                .map(|img| Arc::new(cover_scale(&img.rgba, img.w, img.h, w, h)));
                            if done_tx
                                .send(Done::Full {
                                    path,
                                    out,
                                    px,
                                    w,
                                    h,
                                })
                                .is_err()
                            {
                                break;
                            }
                            poke();
                        }
                        Job::Preview { path, w, h, out } => {
                            let px = std::fs::read(&path)
                                .ok()
                                .and_then(|bytes| decode(&bytes))
                                .map(|img| Arc::new(cover_scale(&img.rgba, img.w, img.h, w, h)));
                            if done_tx
                                .send(Done::Preview {
                                    path,
                                    out,
                                    px,
                                    w,
                                    h,
                                })
                                .is_err()
                            {
                                break;
                            }
                            poke();
                        }
                        Job::Strip {
                            src,
                            sw,
                            sh,
                            w,
                            h,
                            key,
                        } => {
                            let px = cover_px(&src, sw, sh, w, h);
                            if done_tx.send(Done::Strip { key, px }).is_err() {
                                break;
                            }
                            poke();
                        }
                        Job::Thumbs(paths) => {
                            for path in paths {
                                let px = thumb(&path);
                                if done_tx.send(Done::Thumb { path, px }).is_err() {
                                    return;
                                }
                                poke();
                            }
                        }
                    }
                }
            })
            .ok()?;
        Some(Self { tx, rx, wake })
    }

    pub fn fd(&self) -> RawFd {
        self.wake.as_raw_fd()
    }

    pub fn send(&self, job: Job) {
        let _ = self.tx.send(job);
    }

    pub fn take(&self) -> Vec<Done> {
        let mut sink = [0u8; 64];
        while unsafe { libc::read(self.wake.as_raw_fd(), sink.as_mut_ptr().cast(), sink.len()) } > 0
        {
        }
        self.rx.try_iter().collect()
    }
}

// ---------------------------------------------------- picker pictures ------

/// The sizes the picker draws at, fixed for one opening.
#[derive(Clone, Copy, Debug)]
pub struct Sizes {
    /// The selected card; slices show its middle.
    pub card: (u32, u32),
    /// What a [`Kind::Backdrop`] is made at (small: it is stretched).
    pub backdrop: (u32, u32),
    /// Black over the blurred picture, 0..=255.
    pub shade: u8,
}

/// What is still missing of one picture.
#[derive(Clone, Debug)]
pub struct Want {
    pub path: PathBuf,
    pub soft: bool,
    pub sharp: bool,
    pub backdrop: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Soft,
    Sharp,
    Backdrop,
}

/// One prepared picture; `px` is `None` when the file cannot be read.
pub struct Ready {
    pub path: PathBuf,
    pub kind: Kind,
    pub px: Option<Arc<Vec<u32>>>,
    pub w: u32,
    pub h: u32,
}

/// What a [`Kind::Soft`] comes back as: the card's crop, a fifth of its size.
pub fn soft_size(card: (u32, u32)) -> (u32, u32) {
    ((card.0 / 5).max(1), (card.1 / 5).max(1))
}

/// The picker's pictures, made off the frame thread while it is open.
pub struct Pictures {
    sizes: Sizes,
    wake: OwnedFd,
    poke: OwnedFd,
    done: std::sync::Mutex<Vec<Ready>>,
}

impl Pictures {
    pub fn spawn(sizes: Sizes) -> Option<Self> {
        let mut fds = [0i32; 2];
        if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC | libc::O_NONBLOCK) } != 0 {
            return None;
        }
        let (wake, poke) = unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) };
        Some(Self {
            sizes,
            wake,
            poke,
            done: Default::default(),
        })
    }

    pub fn fd(&self) -> RawFd {
        self.wake.as_raw_fd()
    }

    /// Ask for what is missing, nearest first. Replaces the queue.
    pub fn want(&self, list: Vec<Want>) {
        let _ = (self.sizes, list);
        unsafe { libc::write(self.poke.as_raw_fd(), [1u8].as_ptr().cast(), 1) };
    }

    pub fn take(&self) -> Vec<Ready> {
        let mut sink = [0u8; 64];
        while unsafe { libc::read(self.wake.as_raw_fd(), sink.as_mut_ptr().cast(), sink.len()) } > 0
        {
        }
        std::mem::take(&mut *self.done.lock().unwrap())
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_strip_is_the_middle_of_the_picture_in_its_own_shape() {
        // 4x4, one colour per row; a 2x1 strip is the two middle rows.
        let src: Vec<u32> = [10u32, 20, 40, 80]
            .iter()
            .flat_map(|&v| [0xff00_0000 | v; 4])
            .collect();
        assert_eq!(super::cover_px(&src, 4, 4, 2, 1), vec![0xff00_001e; 2]);
        assert!(super::cover_px(&src[..3], 4, 4, 2, 1).is_empty());
    }

    use super::*;

    #[test]
    fn cover_scale_crops_to_aspect_and_averages() {
        // 4x2 source: left half black, right half white -> 2x2 crops the
        // middle: one black, one white column.
        let mut src = vec![0u8; 4 * 2 * 4];
        for y in 0..2 {
            for x in 2..4 {
                let i = (y * 4 + x) * 4;
                src[i..i + 4].copy_from_slice(&[255, 255, 255, 255]);
            }
        }
        let out = cover_scale(&src, 4, 2, 2, 2);
        assert_eq!(out, [0xFF000000, 0xFFFFFFFF, 0xFF000000, 0xFFFFFFFF]);
    }

    /// The filter as it was written before the spans were hoisted out of the
    /// pixel loop: the pixels must not change, only the cost.
    fn cover_scale_reference(src: &[u8], sw: u32, sh: u32, w: u32, h: u32) -> Vec<u32> {
        let mut out = vec![0u32; (w * h) as usize];
        let (sa, ta) = (sw as f64 / sh as f64, w as f64 / h as f64);
        let (cw, ch) = if sa > ta {
            ((sh as f64 * ta) as u32, sh)
        } else {
            (sw, (sw as f64 / ta) as u32)
        };
        let (ox, oy) = ((sw - cw) / 2, (sh - ch) / 2);
        let (kx, ky) = (cw as f64 / w as f64, ch as f64 / h as f64);
        for y in 0..h {
            let y0 = oy + (y as f64 * ky) as u32;
            let y1 = (oy + ((y + 1) as f64 * ky).ceil() as u32)
                .min(oy + ch)
                .max(y0 + 1);
            for x in 0..w {
                let x0 = ox + (x as f64 * kx) as u32;
                let x1 = (ox + ((x + 1) as f64 * kx).ceil() as u32)
                    .min(ox + cw)
                    .max(x0 + 1);
                let (stx, sty) = (((x1 - x0) / 4).max(1), ((y1 - y0) / 4).max(1));
                let (mut r, mut g, mut b, mut n) = (0u32, 0u32, 0u32, 0u32);
                let mut sy = y0;
                while sy < y1 {
                    let mut sx = x0;
                    while sx < x1 {
                        let i = ((sy.min(sh - 1) * sw + sx.min(sw - 1)) * 4) as usize;
                        r += src[i] as u32;
                        g += src[i + 1] as u32;
                        b += src[i + 2] as u32;
                        n += 1;
                        sx += stx;
                    }
                    sy += sty;
                }
                out[(y * w + x) as usize] = 0xFF00_0000 | (r / n) << 16 | (g / n) << 8 | (b / n);
            }
        }
        out
    }

    #[test]
    fn cover_scale_is_pixel_identical_to_the_reference() {
        // A source with a gradient and one odd aspect, scaled both down
        // (parallel path) and up (single path).
        let (sw, sh) = (97u32, 61u32);
        let mut src = vec![0u8; (sw * sh * 4) as usize];
        for y in 0..sh {
            for x in 0..sw {
                let i = ((y * sw + x) * 4) as usize;
                src[i] = (x * 7 % 256) as u8;
                src[i + 1] = (y * 11 % 256) as u8;
                src[i + 2] = ((x + y) * 3 % 256) as u8;
                src[i + 3] = 255;
            }
        }
        for (w, h) in [(1024u32, 576u32), (64, 64), (1, 1), (40, 17)] {
            assert_eq!(
                cover_scale(&src, sw, sh, w, h),
                cover_scale_reference(&src, sw, sh, w, h),
                "{w}x{h}"
            );
        }
    }

    #[test]
    fn blend_into_matches_the_packed_lerp() {
        let old: Vec<u32> = (0..37u32)
            .map(|k| 0xFF00_0000 | (k.wrapping_mul(0x0103_0507) & 0x00FF_FFFF))
            .collect();
        let new: Vec<u32> = (0..37u32)
            .map(|k| 0xFF00_0000 | (k.wrapping_mul(0x0111_1B27) & 0x00FF_FFFF))
            .collect();
        let mut dst = vec![0u32; old.len()];
        for t in [0u32, 1, 37, 128, 200, 255, 256] {
            blend_into(&mut dst, &old, &new, t);
            for k in 0..old.len() {
                assert_eq!(dst[k], lerp_px(old[k], new[k], t), "t={t} k={k}");
            }
        }
        // The whole buffer, in eight-pixel steps plus the tail.
        let (old, new) = (vec![0xFF102030u32; 256], vec![0xFFE0D0C0u32; 256]);
        let mut dst = vec![0u32; 256];
        blend_into(&mut dst, &old, &new, 128);
        assert!(dst.iter().all(|p| *p == lerp_px(old[0], new[0], 128)));
    }

    #[test]
    fn the_blend_thread_paints_a_frame_into_the_slot() {
        let (w, h) = (7u32, 5u32);
        let n = (w * h) as usize;
        let mem = Arc::new(memmap2::MmapMut::map_anon(n * 4).unwrap());
        let bl = Blender::spawn().expect("blend thread");
        bl.send(BlendJob {
            out: 2,
            token: 9,
            gen: 1,
            slot: 1,
            mem: mem.clone(),
            off_px: 0,
            w,
            h,
            old: Arc::new(vec![0xFF00_0000; n]),
            new: Arc::new(vec![0xFFFF_FFFF; n]),
            t: 128,
        });
        let mut done = Vec::new();
        for _ in 0..400 {
            done = bl.take();
            if !done.is_empty() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!(done.len(), 1, "the frame came back");
        let (d, slot) = (done[0].out, done[0].slot);
        assert_eq!((d, done[0].token, slot), (2, 9, 1));
        let px: Vec<u32> = mem[..n * 4]
            .chunks_exact(4)
            .map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]]))
            .collect();
        let want = lerp_px(0xFF00_0000, 0xFFFF_FFFF, 128);
        assert!(px.iter().all(|p| *p == want), "every pixel blended");
    }

    #[test]
    fn lists_images_recursively_and_ignores_others() {
        let dir = std::env::temp_dir().join(format!("pilo-wp-test-{}", std::process::id()));
        let sub = dir.join("collection");
        std::fs::create_dir_all(&sub).unwrap();
        for f in ["b.png", "a.JPG", "notes.txt"] {
            std::fs::write(dir.join(f), b"x").unwrap();
        }
        std::fs::write(sub.join("c.jpeg"), b"x").unwrap();
        std::fs::write(dir.join(".hidden.jpg"), b"x").unwrap();
        let names: Vec<String> = list(&dir)
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, ["a.JPG", "b.png", "c.jpeg"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn garbage_does_not_decode() {
        assert!(decode(b"not an image").is_none());
        assert!(decode(&[0xFF, 0xD8, 0, 0]).is_none());
    }
}
