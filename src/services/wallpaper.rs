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
        return decode_png(data);
    }
    None
}

/// Row by row, so a large or 16-bit picture is never held twice over. An
/// interlaced one has no rows to hand out and is decoded whole.
fn decode_png(data: &[u8]) -> Option<Image> {
    let mut d = png::Decoder::new(data);
    d.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = d.read_info().ok()?;
    let (w, h) = (reader.info().width, reader.info().height);
    let interlaced = reader.info().interlaced;
    let widen_into = |out: &mut Vec<u8>, row: &[u8], color| match color {
        png::ColorType::Rgba => out.extend_from_slice(row),
        png::ColorType::Rgb => {
            out.extend(row.chunks_exact(3).flat_map(|c| [c[0], c[1], c[2], 255]))
        }
        png::ColorType::GrayscaleAlpha => {
            out.extend(row.chunks_exact(2).flat_map(|c| [c[0], c[0], c[0], c[1]]))
        }
        _ => out.extend(row.iter().flat_map(|&l| [l, l, l, 255])),
    };
    let color = reader.output_color_type().0;
    let len = w as usize * h as usize * 4;
    let mut rgba = Vec::new();
    rgba.try_reserve_exact(len).ok()?;
    if interlaced {
        let mut px = vec![0; reader.output_buffer_size()];
        reader.next_frame(&mut px).ok()?;
        widen_into(&mut rgba, &px, color);
    } else {
        while let Some(row) = reader.next_row().ok()? {
            widen_into(&mut rgba, row.data(), color);
        }
    }
    (rgba.len() == len).then_some(Image { w, h, rgba })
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

/// Where a scaled copy of `path` is kept, keyed by the file as it is now.
fn cache_file(dir: &Path, path: &Path, what: &str) -> Option<PathBuf> {
    use std::hash::{Hash, Hasher};
    let meta = std::fs::metadata(path).ok()?;
    let mut h = std::collections::hash_map::DefaultHasher::new();
    path.hash(&mut h);
    meta.len().hash(&mut h);
    meta.modified().ok()?.hash(&mut h);
    Some(dir.join(format!("{:016x}-{what}.raw", h.finish())))
}

/// Where the picker's scaled copies are kept.
fn cache_dir() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CACHE_HOME")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))?;
    Some(base.join("pilo/thumbs"))
}

/// Write a sharp copy to `cache` in `dir`, keeping the sharp copies there
/// within `cap` as they come.
fn write_sharp(dir: &Path, cache: &Path, sharp: &Pixels, cap: u64) {
    write_copy(cache, sharp);
    trim_sharp(dir, cap);
}

/// Sharp copies are a few MB each, so only the most recently used are kept.
const SHARP_CACHE_BYTES: u64 = 192 << 20;

/// Remove the sharp copies used longest ago until the rest fit in `cap`.
fn trim_sharp(dir: &Path, cap: u64) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut files: Vec<(std::time::SystemTime, u64, PathBuf)> = entries
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().contains("-sharp-"))
        .filter_map(|e| {
            let m = e.metadata().ok()?;
            Some((m.modified().ok()?, m.len(), e.path()))
        })
        .collect();
    files.sort_by(|a, b| b.0.cmp(&a.0));
    let mut total = 0;
    for (_, len, path) in files {
        total += len;
        if total > cap {
            let _ = std::fs::remove_file(path);
        }
    }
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
        *dst.get_unchecked_mut(k) = lerp_px(*old.get_unchecked(k), *new.get_unchecked(k), t);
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

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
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
/// Like a sharp one it is smaller still when the picture itself is.
pub fn soft_size(card: (u32, u32)) -> (u32, u32) {
    ((card.0 / 5).max(1), (card.1 / 5).max(1))
}

/// One pass of a box blur along `lines` rows of `len` pixels, `step` apart,
/// each row starting `line` after the one before.
#[allow(clippy::too_many_arguments)]
fn box_pass(
    src: &[u32],
    dst: &mut [u32],
    r: usize,
    lines: usize,
    len: usize,
    line: usize,
    step: usize,
) {
    let n = 2 * r as u32 + 1;
    for l in 0..lines {
        let at = |i: isize| src[l * line + i.clamp(0, len as isize - 1) as usize * step];
        let mut sum = [0u32; 3];
        for i in -(r as isize)..=r as isize {
            let p = at(i);
            for (c, s) in sum.iter_mut().enumerate() {
                *s += (p >> (8 * c)) & 0xff;
            }
        }
        for i in 0..len {
            dst[l * line + i * step] =
                0xff00_0000 | (sum[2] / n) << 16 | (sum[1] / n) << 8 | (sum[0] / n);
            let (new, old) = (at((i + r + 1) as isize), at(i as isize - r as isize));
            for (c, s) in sum.iter_mut().enumerate() {
                *s = *s + ((new >> (8 * c)) & 0xff) - ((old >> (8 * c)) & 0xff);
            }
        }
    }
}

/// The picker's background from a small copy of the picture: cover-scaled to
/// `w`×`h`, blurred, and darkened by `shade`.
fn backdrop_px(src: &[u32], sw: u32, sh: u32, w: u32, h: u32, shade: u8) -> Vec<u32> {
    let mut a = cover_px(src, sw, sh, w, h);
    if a.is_empty() {
        return a;
    }
    let mut b = a.clone();
    // Three box passes are a near enough Gaussian.
    let r = ((w * 7 + 160) / 320).max(1) as usize;
    let (w, h) = (w as usize, h as usize);
    for _ in 0..3 {
        box_pass(&a, &mut b, r, h, w, w, 1);
        box_pass(&b, &mut a, r, w, h, 1, w);
    }
    let keep = 255 - shade as u32;
    for p in &mut a {
        let ch = |s: u32| ((*p >> s & 0xff) * keep + 127) / 255;
        *p = 0xff00_0000 | ch(16) << 16 | ch(8) << 8 | ch(0);
    }
    a
}

/// `want`'s shape at `img`'s own resolution when the picture is smaller than
/// that: scaling up is left to the drawing, which does it smoothly.
fn native_cap(img: &Image, want: (u32, u32)) -> (u32, u32) {
    let (w, h) = (want.0.max(1) as u64, want.1.max(1) as u64);
    // The widest window of that shape the picture holds.
    let cw = (img.w as u64).min(img.h as u64 * w / h);
    if cw >= w || cw == 0 {
        return (w as u32, h as u32);
    }
    (cw as u32, ((cw * h / w) as u32).max(1))
}

struct Pixels {
    px: Arc<Vec<u32>>,
    w: u32,
    h: u32,
}

fn scaled(img: &Image, size: (u32, u32)) -> Pixels {
    let (w, h) = native_cap(img, size);
    Pixels {
        px: Arc::new(cover_scale(&img.rgba, img.w, img.h, w, h)),
        w,
        h,
    }
}

/// How many pixels of pictures the picker's threads decode at once. A decode
/// holds several bytes a pixel, so four large ones side by side cost hundreds
/// of MB; a picture over the budget is decoded alone.
const DECODE_PIXELS: u64 = 20_000_000;

#[derive(Default)]
struct Budget {
    used: std::sync::Mutex<u64>,
    freed: std::sync::Condvar,
}

/// A decoded picture's share of the budget, given back when it is dropped.
struct Loaded<'a> {
    image: Image,
    _share: Share<'a>,
}

struct Share<'a>(&'a Budget, u64);

impl Budget {
    fn take(&self, pixels: u64) -> Share<'_> {
        let mut used = self.used.lock().unwrap();
        while *used > 0 && *used + pixels > DECODE_PIXELS {
            used = self.freed.wait(used).unwrap();
        }
        *used += pixels;
        Share(self, pixels)
    }

    fn load(&self, path: &Path) -> Option<Loaded<'_>> {
        let data = std::fs::read(path).ok()?;
        let share = self.take(pixels(&data));
        Some(Loaded {
            image: decode(&data)?,
            _share: share,
        })
    }
}

impl Drop for Share<'_> {
    fn drop(&mut self) {
        *self.0.used.lock().unwrap() -= self.1;
        self.0.freed.notify_all();
    }
}

/// The size in pixels the picture's header gives, 0 when it cannot be read.
fn pixels(data: &[u8]) -> u64 {
    if data.starts_with(&[0xFF, 0xD8]) {
        let mut d = zune_jpeg::JpegDecoder::new(data);
        return match d.decode_headers().ok().and_then(|()| d.dimensions()) {
            Some((w, h)) => w as u64 * h as u64,
            None => 0,
        };
    }
    if data.starts_with(b"\x89PNG") && data.len() >= 24 {
        let be = |i: usize| u32::from_be_bytes([data[i], data[i + 1], data[i + 2], data[i + 3]]);
        return be(16) as u64 * be(20) as u64;
    }
    0
}

/// A scaled copy on disk: width and height, then the pixels.
fn read_copy(cache: &Path, want: (u32, u32)) -> Option<Pixels> {
    let bytes = std::fs::read(cache).ok()?;
    let word = |c: &[u8]| u32::from_le_bytes([c[0], c[1], c[2], c[3]]);
    if bytes.len() < 8 {
        return None;
    }
    let (w, h) = (word(&bytes[..4]), word(&bytes[4..8]));
    if w == 0 || h == 0 || w > want.0 || h > want.1 || bytes.len() - 8 != (w * h * 4) as usize {
        return None;
    }
    Some(Pixels {
        px: Arc::new(bytes[8..].chunks_exact(4).map(word).collect()),
        w,
        h,
    })
}

/// Written aside and renamed into place: two threads or a killed pilo never
/// leave half a file under the name that is read.
fn write_copy(cache: &Path, soft: &Pixels) {
    let Some(dir) = cache.parent() else { return };
    let _ = std::fs::create_dir_all(dir);
    let mut bytes = Vec::with_capacity(8 + soft.px.len() * 4);
    for v in [soft.w, soft.h].iter().chain(soft.px.iter()) {
        bytes.extend_from_slice(&v.to_le_bytes());
    }
    let tmp = cache.with_extension(format!("tmp{:?}", std::thread::current().id()));
    if std::fs::write(&tmp, bytes).is_ok() && std::fs::rename(&tmp, cache).is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
}

/// One picture's work: `quick` is the soft copy and the background made from
/// it, else it is the sharp one.
#[derive(Clone)]
struct Task {
    path: PathBuf,
    soft: bool,
    backdrop: bool,
    sharp: bool,
}

#[derive(Default)]
struct Queue {
    tasks: std::collections::VecDeque<Task>,
    /// Being made now.
    busy: std::collections::HashSet<(PathBuf, Kind)>,
    /// Made and not yet taken.
    done: Vec<Ready>,
    stop: bool,
}

struct Work {
    sizes: Sizes,
    cache: Option<PathBuf>,
    budget: Budget,
    queue: std::sync::Mutex<Queue>,
    more: std::sync::Condvar,
    poke: OwnedFd,
}

impl Work {
    fn run(&self) {
        loop {
            let mut task = {
                let mut q = self.queue.lock().unwrap();
                loop {
                    if q.stop {
                        return;
                    }
                    if let Some(task) = q.tasks.pop_front() {
                        for (wanted, kind) in [
                            (task.soft, Kind::Soft),
                            (task.backdrop, Kind::Backdrop),
                            (task.sharp, Kind::Sharp),
                        ] {
                            if wanted {
                                q.busy.insert((task.path.clone(), kind));
                            }
                        }
                        break task;
                    }
                    q = self.more.wait(q).unwrap();
                }
            };
            self.make(&mut task);
        }
    }

    fn give(&self, path: &Path, kind: Kind, pixels: Option<Pixels>) {
        let mut q = self.queue.lock().unwrap();
        q.busy.remove(&(path.to_path_buf(), kind));
        if q.stop {
            return;
        }
        let (px, w, h) = match pixels {
            Some(p) => (Some(p.px), p.w, p.h),
            None => (None, 0, 0),
        };
        q.done.push(Ready {
            path: path.to_path_buf(),
            kind,
            px,
            w,
            h,
        });
        unsafe { libc::write(self.poke.as_raw_fd(), [1u8].as_ptr().cast(), 1) };
    }

    fn make(&self, task: &mut Task) {
        let path = task.path.clone();
        let cached = |what: &str, size: (u32, u32)| {
            let dir = self.cache.as_deref()?;
            cache_file(dir, &path, &format!("{what}-{}x{}", size.0, size.1))
        };
        let mut img: Option<Loaded> = None;
        if task.soft || task.backdrop {
            let size = soft_size(self.sizes.card);
            let cache = cached("soft", size);
            let mut soft = cache.as_deref().and_then(|c| read_copy(c, size));
            if soft.is_none() {
                img = self.budget.load(&path);
                soft = img.as_ref().map(|i| scaled(&i.image, size));
                if let (Some(c), Some(s)) = (cache.as_deref(), soft.as_ref()) {
                    write_copy(c, s);
                }
                // The picture is decoded: its sharp copy is nearly free now,
                // and waiting for its turn would decode it again.
                let mut q = self.queue.lock().unwrap();
                if let Some(k) = q.tasks.iter().position(|t| t.sharp && t.path == path) {
                    q.tasks.remove(k);
                    q.busy.insert((path.clone(), Kind::Sharp));
                    task.sharp = true;
                }
            }
            let backdrop = task.backdrop.then(|| {
                let s = soft.as_ref()?;
                let (w, h) = self.sizes.backdrop;
                let px = backdrop_px(&s.px, s.w, s.h, w, h, self.sizes.shade);
                (!px.is_empty()).then(|| Pixels {
                    px: Arc::new(px),
                    w,
                    h,
                })
            });
            if task.soft {
                self.give(&path, Kind::Soft, soft);
            }
            if let Some(b) = backdrop {
                self.give(&path, Kind::Backdrop, b);
            }
        }
        if task.sharp {
            let cache = cached("sharp", self.sizes.card);
            let mut sharp = cache.as_deref().and_then(|c| {
                let copy = read_copy(c, self.sizes.card)?;
                // Used now: the last to be trimmed.
                if let Ok(f) = std::fs::File::options().write(true).open(c) {
                    let _ = f.set_modified(std::time::SystemTime::now());
                }
                Some(copy)
            });
            if sharp.is_none() {
                if img.is_none() {
                    img = self.budget.load(&path);
                }
                sharp = img.as_ref().map(|i| scaled(&i.image, self.sizes.card));
                if let (Some(c), Some(s)) = (cache.as_deref(), sharp.as_ref()) {
                    if let Some(dir) = self.cache.as_deref() {
                        write_sharp(dir, c, s, SHARP_CACHE_BYTES);
                    }
                }
            }
            self.give(&path, Kind::Sharp, sharp);
        }
    }
}

/// The picker's pictures, made off the frame thread while it is open. It
/// keeps none of them: what [`take`](Self::take) hands out is the caller's.
pub struct Pictures {
    work: Arc<Work>,
    wake: OwnedFd,
}

impl Pictures {
    pub fn spawn(sizes: Sizes) -> Option<Self> {
        Self::spawn_in(sizes, cache_dir())
    }

    /// [`spawn`](Self::spawn) with the copies kept in `cache`.
    fn spawn_in(sizes: Sizes, cache: Option<PathBuf>) -> Option<Self> {
        let mut fds = [0i32; 2];
        if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC | libc::O_NONBLOCK) } != 0 {
            return None;
        }
        let (wake, poke) = unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) };
        let work = Arc::new(Work {
            sizes,
            cache,
            budget: Default::default(),
            queue: Default::default(),
            more: Default::default(),
            poke,
        });
        let count = std::thread::available_parallelism()
            .map_or(1, |n| n.get() / 3)
            .clamp(1, 4);
        let started = (0..count)
            .filter(|&i| {
                let work = work.clone();
                std::thread::Builder::new()
                    .name("pilo-pictures".into())
                    .spawn(move || {
                        // Behind the frame that is being drawn.
                        unsafe { libc::setpriority(libc::PRIO_PROCESS, 0, 5) };
                        if let (0, Some(dir)) = (i, work.cache.as_deref()) {
                            trim_sharp(dir, SHARP_CACHE_BYTES);
                        }
                        work.run()
                    })
                    .is_ok()
            })
            .count();
        (started > 0).then_some(Self { work, wake })
    }

    pub fn fd(&self) -> RawFd {
        self.wake.as_raw_fd()
    }

    /// Ask for what is missing, nearest first. Replaces the queue, so what
    /// has not started and is no longer listed is never made. Every soft copy
    /// and background comes before the first sharp one.
    pub fn want(&self, list: Vec<Want>) {
        let mut q = self.work.queue.lock().unwrap();
        let fresh = |path: &Path, kind: Kind| {
            !q.busy.contains(&(path.to_path_buf(), kind))
                && !q.done.iter().any(|r| r.kind == kind && r.path == path)
        };
        let mut tasks = std::collections::VecDeque::new();
        for w in &list {
            let soft = w.soft && fresh(&w.path, Kind::Soft);
            let backdrop = w.backdrop && fresh(&w.path, Kind::Backdrop);
            if soft || backdrop {
                tasks.push_back(Task {
                    path: w.path.clone(),
                    soft,
                    backdrop,
                    sharp: false,
                });
            }
        }
        for w in &list {
            if w.sharp && fresh(&w.path, Kind::Sharp) {
                tasks.push_back(Task {
                    path: w.path.clone(),
                    soft: false,
                    backdrop: false,
                    sharp: true,
                });
            }
        }
        q.tasks = tasks;
        drop(q);
        self.work.more.notify_all();
    }

    pub fn take(&self) -> Vec<Ready> {
        let mut sink = [0u8; 64];
        while unsafe { libc::read(self.wake.as_raw_fd(), sink.as_mut_ptr().cast(), sink.len()) } > 0
        {
        }
        std::mem::take(&mut self.work.queue.lock().unwrap().done)
    }
}

impl Drop for Pictures {
    fn drop(&mut self) {
        let mut q = self.work.queue.lock().unwrap();
        q.stop = true;
        q.tasks.clear();
        q.done.clear();
        drop(q);
        self.work.more.notify_all();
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
    fn every_kind_of_png_decodes_to_rgba() {
        use png::{BitDepth, ColorType};
        let file = |color, depth, data: &[u8]| {
            let mut out = Vec::new();
            let mut enc = png::Encoder::new(&mut out, 2, 1);
            enc.set_color(color);
            enc.set_depth(depth);
            enc.write_header().unwrap().write_image_data(data).unwrap();
            out
        };
        let rgba = |f: Vec<u8>| decode(&f).unwrap().rgba;
        let deep: Vec<u8> = [1u8, 2, 3, 4, 5, 6].iter().flat_map(|&v| [v, 99]).collect();
        assert_eq!(
            rgba(file(ColorType::Rgb, BitDepth::Sixteen, &deep)),
            [1, 2, 3, 255, 4, 5, 6, 255]
        );
        assert_eq!(
            rgba(file(
                ColorType::GrayscaleAlpha,
                BitDepth::Eight,
                &[7, 8, 9, 10]
            )),
            [7, 7, 7, 8, 9, 9, 9, 10]
        );
        assert_eq!(
            rgba(file(ColorType::Grayscale, BitDepth::Eight, &[7, 9])),
            [7, 7, 7, 255, 9, 9, 9, 255]
        );
    }

    #[test]
    fn garbage_does_not_decode() {
        assert!(decode(b"not an image").is_none());
        assert!(decode(&[0xFF, 0xD8, 0, 0]).is_none());
    }

    fn png(path: &Path, w: u32, h: u32) {
        let file = std::fs::File::create(path).unwrap();
        let mut enc = png::Encoder::new(std::io::BufWriter::new(file), w, h);
        enc.set_color(png::ColorType::Rgb);
        enc.set_depth(png::BitDepth::Eight);
        let data: Vec<u8> = (0..w * h * 3).map(|i| (i % 251) as u8).collect();
        enc.write_header().unwrap().write_image_data(&data).unwrap();
    }

    fn collect(p: &Pictures, n: usize) -> Vec<Ready> {
        let mut got = Vec::new();
        for _ in 0..1000 {
            got.extend(p.take());
            if got.len() >= n {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        got
    }

    #[test]
    fn pictures_come_in_the_asked_sizes_and_small_ones_are_not_blown_up() {
        let dir = std::env::temp_dir().join(format!("pilo-pics-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (big, small, bad) = (
            dir.join("big.png"),
            dir.join("small.png"),
            dir.join("bad.png"),
        );
        png(&big, 800, 600);
        png(&small, 100, 100);
        std::fs::write(&bad, b"x").unwrap();
        let sizes = Sizes {
            card: (400, 200),
            backdrop: (64, 36),
            shade: 176,
        };
        let pictures = Pictures::spawn_in(sizes, Some(dir.join("cache"))).unwrap();
        let all = |path: &PathBuf| Want {
            path: path.clone(),
            soft: true,
            sharp: true,
            backdrop: true,
        };
        for round in 0..2 {
            pictures.want(vec![all(&big), all(&small), all(&bad)]);
            let got = collect(&pictures, 9);
            assert_eq!(got.len(), 9, "round {round}");
            let size = |path: &PathBuf, kind| {
                let r = got
                    .iter()
                    .find(|r| r.kind == kind && &r.path == path)
                    .unwrap();
                assert_eq!(
                    r.px.as_ref().map_or(0, |p| p.len()),
                    (r.w * r.h) as usize,
                    "{kind:?}"
                );
                (r.w, r.h)
            };
            assert_eq!(size(&big, Kind::Soft), (80, 40));
            assert_eq!(size(&big, Kind::Sharp), (400, 200));
            assert_eq!(size(&big, Kind::Backdrop), (64, 36));
            assert_eq!(size(&small, Kind::Sharp), (100, 50));
            assert_eq!(size(&bad, Kind::Sharp), (0, 0));
            assert!(got.iter().filter(|r| r.path == bad).all(|r| r.px.is_none()));
        }
        drop(pictures);
        let sharp = std::fs::read_dir(dir.join("cache"))
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().contains("-sharp-"))
            .count();
        assert_eq!(sharp, 2, "the readable pictures' sharp copies are kept");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_sharp_copies_used_longest_ago_are_trimmed_first() {
        let dir = std::env::temp_dir().join(format!("pilo-trim-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let now = std::time::SystemTime::now();
        for (name, age) in [
            ("a-sharp-1", 30),
            ("b-sharp-1", 10),
            ("c-sharp-1", 20),
            ("d-soft-1", 90),
        ] {
            let path = dir.join(name);
            std::fs::write(&path, [0u8; 100]).unwrap();
            let file = std::fs::File::options().write(true).open(path).unwrap();
            file.set_modified(now - std::time::Duration::from_secs(age))
                .unwrap();
        }
        // Writing one trims too: it is the newest, so it stays.
        let new = dir.join("e-sharp-1");
        let pixels = Pixels {
            px: Arc::new(vec![0; 23]),
            w: 23,
            h: 1,
        };
        write_sharp(&dir, &new, &pixels, 350);
        let mut left: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        left.sort();
        assert_eq!(left, ["b-sharp-1", "c-sharp-1", "d-soft-1", "e-sharp-1"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_picture_over_the_decode_budget_waits_until_it_is_alone() {
        let budget = Budget::default();
        let small = budget.take(1);
        std::thread::scope(|s| {
            let big = s.spawn(|| drop(budget.take(DECODE_PIXELS * 2)));
            std::thread::sleep(std::time::Duration::from_millis(50));
            assert!(!big.is_finished());
            drop(small);
            big.join().unwrap();
        });
    }
}
