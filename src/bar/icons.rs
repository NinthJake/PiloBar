//! Icon lookup and rasterization: bundled app icons, freedesktop themes,
//! PNG or SVG, decoded once and cached.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::model::IconPx;

#[derive(Default)]
pub struct IconStore {
    cache: RefCell<HashMap<(String, u32), Option<IconPx>>>,
    theme_dirs: Vec<PathBuf>,
}

const ALIASES: &[(&str, &str)] = &[
    ("firefox", "org.mozilla.firefox"),
    ("org.mozilla.firefox", "firefox"),
    ("vesktop", "discord"),
    ("dev.vencord.vesktop", "discord"),
    ("discord", "discord"),
    ("code", "vscode"),
    ("cursor", "cursor"),
    ("foot", "foot"),
    ("steam", "steam"),
];

impl IconStore {
    pub fn new() -> Self {
        let mut theme_dirs = Vec::new();
        for base in ["/usr/share/icons", "/usr/local/share/icons"] {
            if let Ok(rd) = std::fs::read_dir(base) {
                for e in rd.flatten() {
                    if e.path().is_dir() {
                        theme_dirs.push(e.path());
                    }
                }
            }
        }
        if let Ok(home) = std::env::var("HOME") {
            for base in [
                format!("{home}/.local/share/icons"),
                format!("{home}/.icons"),
            ] {
                if let Ok(rd) = std::fs::read_dir(base) {
                    for e in rd.flatten() {
                        if e.path().is_dir() {
                            theme_dirs.push(e.path());
                        }
                    }
                }
            }
        }
        Self {
            cache: RefCell::new(HashMap::new()),
            theme_dirs,
        }
    }

    pub fn prefetch(&self, names: &[String]) {
        for n in names {
            let _ = self.get(n, 24);
        }
    }

    pub fn get(&self, name: &str, size: u32) -> Option<IconPx> {
        let key = (name.to_string(), size);
        if let Some(v) = self.cache.borrow().get(&key) {
            return v.clone();
        }
        let icon = self.load(name, size);
        self.cache.borrow_mut().insert(key, icon.clone());
        icon
    }

    fn load(&self, name: &str, size: u32) -> Option<IconPx> {
        let name = name.trim();
        if name.is_empty() {
            return None;
        }
        let clean = name
            .strip_prefix("file://")
            .unwrap_or(name)
            .strip_suffix(".desktop")
            .unwrap_or(name);

        // An absolute path or a bundled asset wins.
        if Path::new(clean).is_absolute() && Path::new(clean).is_file() {
            return rasterize(Path::new(clean), size);
        }
        // Icon files are lowercase; reverse-DNS app ids often are not.
        let lower = clean.to_lowercase();
        let clean = lower.as_str();
        for dir in bundled_dirs() {
            for ext in ["svg", "png"] {
                for candidate in [
                    clean.to_string(),
                    format!("{clean}.{ext}"),
                    format!("{clean}.desktop.{ext}"),
                ] {
                    let p = dir.join(format!("{candidate}"));
                    if p.is_file() {
                        return rasterize(&p, size);
                    }
                }
                if let Some(alias) = ALIASES.iter().find(|(k, _)| *k == clean).map(|(_, v)| *v) {
                    let p = dir.join(format!("{alias}.{ext}"));
                    if p.is_file() {
                        return rasterize(&p, size);
                    }
                }
            }
        }
        for alias in aliases_for(clean) {
            if let Some(p) = self.find_in_themes(alias) {
                return rasterize(&p, size);
            }
        }
        if let Some(p) = self.find_in_themes(clean) {
            return rasterize(&p, size);
        }
        // Reverse-DNS wrappers: "org.mozilla.firefox" -> "firefox".
        if let Some(last) = clean.rsplit('.').next() {
            if last != clean {
                if let Some(p) = self.find_in_themes(last) {
                    return rasterize(&p, size);
                }
            }
        }
        None
    }

    fn find_in_themes(&self, name: &str) -> Option<PathBuf> {
        for dir in &self.theme_dirs {
            for sub in [
                "scalable/apps",
                "48x48/apps",
                "64x64/apps",
                "32x32/apps",
                "24x24/apps",
                "symbolic/apps",
                "apps",
            ] {
                for ext in ["svg", "png"] {
                    let p = dir.join(sub).join(format!("{name}.{ext}"));
                    if p.is_file() {
                        return Some(p);
                    }
                }
            }
        }
        None
    }
}

fn bundled_dirs() -> Vec<PathBuf> {
    let mut v = vec![PathBuf::from("/home/pilo/pilobar/assets/icons")];
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            v.push(dir.join("../assets/icons"));
            v.push(dir.join("assets/icons"));
        }
    }
    if let Ok(home) = std::env::var("HOME") {
        v.push(PathBuf::from(home).join(".config/quickshell/pilo/assets/icons"));
    }
    v
}

fn aliases_for(name: &str) -> Vec<&str> {
    ALIASES
        .iter()
        .filter(|(k, _)| *k == name)
        .map(|(_, v)| *v)
        .collect()
}

fn rasterize(path: &Path, size: u32) -> Option<IconPx> {
    let bytes = std::fs::read(path).ok()?;
    // An avatar file (`~/.face`) has no extension: go by its magic bytes.
    let ext = if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        "png"
    } else {
        path.extension().and_then(|s| s.to_str()).unwrap_or("")
    };
    if ext.eq_ignore_ascii_case("png") {
        decode_png(&bytes, size)
    } else {
        decode_svg(&bytes, size)
    }
}

fn decode_svg(bytes: &[u8], size: u32) -> Option<IconPx> {
    let opt = resvg::usvg::Options::default();
    let tree = resvg::usvg::Tree::from_data(bytes, &opt).ok()?;
    let mut pm = resvg::tiny_skia::Pixmap::new(size, size)?;
    let (w, h) = (tree.size().width(), tree.size().height());
    if w <= 0.0 || h <= 0.0 {
        return None;
    }
    let s = (size as f32 / w).min(size as f32 / h);
    let tx = (size as f32 - w * s) / 2.0;
    let ty = (size as f32 - h * s) / 2.0;
    let ts = resvg::tiny_skia::Transform::from_translate(tx, ty).pre_scale(s, s);
    resvg::render(&tree, ts, &mut pm.as_mut());
    let mut px = Vec::with_capacity((size * size) as usize);
    for p in pm.data().chunks_exact(4) {
        let a = p[3] as u32;
        px.push(
            a << 24
                | ((p[0] as u32 * a / 255) << 16)
                | ((p[1] as u32 * a / 255) << 8)
                | (p[2] as u32 * a / 255),
        );
    }
    Some(IconPx {
        w: size,
        h: size,
        px: Arc::new(px),
    })
}

fn decode_png(bytes: &[u8], size: u32) -> Option<IconPx> {
    let mut decoder = png::Decoder::new(bytes);
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info().ok()?;
    let mut buf = vec![0; reader.output_buffer_size()];
    let info = reader.next_frame(&mut buf).ok()?;
    let w = info.width;
    let h = info.height;
    if w == 0 || h == 0 {
        return None;
    }
    let channels = match info.color_type {
        png::ColorType::Rgba => 4,
        png::ColorType::Rgb => 3,
        png::ColorType::GrayscaleAlpha => 2,
        png::ColorType::Grayscale => 1,
        png::ColorType::Indexed => return None,
    };
    // Nearest-neighbour downscale into a square, transparent padded canvas.
    let mut px = vec![0u32; (size * size) as usize];
    for y in 0..size {
        for x in 0..size {
            let sy = ((y as f32 / size as f32) * h as f32) as u32;
            let sx = ((x as f32 / size as f32) * w as f32) as u32;
            let i = ((sy.min(h - 1) * w + sx.min(w - 1)) as usize) * channels;
            let (r, g, b, a) = match channels {
                4 => (buf[i], buf[i + 1], buf[i + 2], buf[i + 3]),
                3 => (buf[i], buf[i + 1], buf[i + 2], 255),
                2 => (buf[i], buf[i], buf[i], buf[i + 1]),
                _ => (buf[i], buf[i], buf[i], 255),
            };
            let a = a as u32;
            px[(y * size + x) as usize] = a << 24
                | ((r as u32 * a / 255) << 16)
                | ((g as u32 * a / 255) << 8)
                | (b as u32 * a / 255);
        }
    }
    Some(IconPx {
        w: size,
        h: size,
        px: Arc::new(px),
    })
}
