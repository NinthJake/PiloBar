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
    /// Square thumbnails for the picker, in order.
    Thumbs(Vec<PathBuf>),
}

pub enum Done {
    Full {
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

/// Box-filtered cover scale of RGBA `src` (`sw`×`sh`) to `w`×`h`,
/// premultiplied, opaque.
pub fn cover_scale(src: &[u8], sw: u32, sh: u32, w: u32, h: u32) -> Vec<u32> {
    let mut out = vec![0u32; (w * h) as usize];
    if sw == 0 || sh == 0 || w == 0 || h == 0 {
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
            // Box filter, sampled sparsely for big downscales (≤ 4×4 taps).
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

#[cfg(test)]
mod tests {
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
