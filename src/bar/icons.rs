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

const BITMAP_SIZES: [u32; 10] = [16, 22, 24, 32, 48, 64, 96, 128, 256, 512];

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
        let mut bases: Vec<PathBuf> = vec!["/usr/share/icons".into(), "/usr/local/share/icons".into()];
        // Flatpak apps install their icons only into the exports trees.
        bases.push("/var/lib/flatpak/exports/share/icons".into());
        if let Ok(home) = std::env::var("HOME") {
            let home = PathBuf::from(home);
            bases.push(home.join(".local/share/icons"));
            bases.push(home.join(".icons"));
            bases.push(home.join(".local/share/flatpak/exports/share/icons"));
        }
        Self::with_bases(&bases)
    }

    /// A store over the themes found in `bases` (each holds theme folders).
    fn with_bases(bases: &[PathBuf]) -> Self {
        let mut theme_dirs = Vec::new();
        for base in bases {
            if let Ok(rd) = std::fs::read_dir(base) {
                for e in rd.flatten() {
                    if e.path().is_dir() {
                        theme_dirs.push(e.path());
                    }
                }
            }
        }
        Self {
            cache: RefCell::new(HashMap::new()),
            theme_dirs,
        }
    }

    pub fn prefetch(&self, names: &[String], size: u32) {
        for n in names {
            let _ = self.get(n, size);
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
        let path = name.strip_prefix("file://").unwrap_or(name);

        // An absolute path or a bundled asset wins.
        if Path::new(path).is_absolute() && Path::new(path).is_file() {
            return rasterize(Path::new(path), size);
        }
        // Icon names are case-sensitive (`CMakeSetup`) but window classes and
        // app ids often are not, so try the name as written, then lowercased.
        // A name may really end in `.desktop` (`com.bitwarden.desktop`), so
        // the unstripped form comes first.
        let stem = path.strip_suffix(".desktop").unwrap_or(path);
        let mut names: Vec<String> = Vec::new();
        for n in [path, stem] {
            for n in [n.to_string(), n.to_lowercase()] {
                if !names.contains(&n) {
                    names.push(n);
                }
            }
        }
        let lower = stem.to_lowercase();

        for dir in bundled_dirs() {
            for ext in ["svg", "png"] {
                for n in &names {
                    let p = dir.join(format!("{n}.{ext}"));
                    if p.is_file() {
                        return rasterize(&p, size);
                    }
                }
                if let Some(alias) = ALIASES.iter().find(|(k, _)| *k == lower).map(|(_, v)| *v) {
                    let p = dir.join(format!("{alias}.{ext}"));
                    if p.is_file() {
                        return rasterize(&p, size);
                    }
                }
            }
        }
        for alias in aliases_for(&lower) {
            if let Some(p) = self.find_in_themes(alias, size) {
                return rasterize(&p, size);
            }
        }
        for n in &names {
            if let Some(p) = self.find_in_themes(n, size) {
                return rasterize(&p, size);
            }
        }
        // Reverse-DNS wrappers: "org.mozilla.firefox" -> "firefox".
        if let Some(last) = lower.rsplit('.').next() {
            if last != lower {
                if let Some(p) = self.find_in_themes(last, size) {
                    return rasterize(&p, size);
                }
            }
        }
        // The pre-theme fallback, where a few packages still put their icon.
        for n in &names {
            for ext in ["svg", "png"] {
                let p = Path::new("/usr/share/pixmaps").join(format!("{n}.{ext}"));
                if p.is_file() {
                    return rasterize(&p, size);
                }
            }
        }
        None
    }

    /// The best file for `name`: a scalable one, else the smallest bitmap at
    /// least `size` wide, else the largest there is. Monochrome symbolic icons
    /// only when no theme has anything else.
    fn find_in_themes(&self, name: &str, size: u32) -> Option<PathBuf> {
        let mut sizes = BITMAP_SIZES.to_vec();
        sizes.sort_by_key(|&s| (s < size, if s < size { u32::MAX - s } else { s }));
        let mut subs = vec!["scalable/apps".to_string()];
        subs.extend(sizes.iter().map(|s| format!("{s}x{s}/apps")));
        subs.push("apps".to_string());
        for subs in [subs, vec!["symbolic/apps".to_string()]] {
            for dir in &self.theme_dirs {
                for sub in &subs {
                    for ext in ["svg", "png"] {
                        let p = dir.join(sub).join(format!("{name}.{ext}"));
                        if p.is_file() {
                            return Some(p);
                        }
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
    // Each target pixel averages the source box it covers (premultiplied), so
    // a 512 px icon shrunk to a tile keeps its edges; upscaling takes the
    // nearest pixel.
    let mut px = vec![0u32; (size * size) as usize];
    let span = |i: u32, len: u32| {
        let a = (i as u64 * len as u64 / size as u64) as u32;
        let b = ((i as u64 + 1) * len as u64 / size as u64) as u32;
        (a.min(len - 1), b.max(a + 1).min(len))
    };
    for y in 0..size {
        let (y0, y1) = span(y, h);
        for x in 0..size {
            let (x0, x1) = span(x, w);
            let mut sum = [0u64; 4];
            for sy in y0..y1 {
                for sx in x0..x1 {
                    let i = (sy * w + sx) as usize * channels;
                    let (r, g, b, a) = match channels {
                        4 => (buf[i], buf[i + 1], buf[i + 2], buf[i + 3]),
                        3 => (buf[i], buf[i + 1], buf[i + 2], 255),
                        2 => (buf[i], buf[i], buf[i], buf[i + 1]),
                        _ => (buf[i], buf[i], buf[i], 255),
                    };
                    let a = a as u64;
                    sum[0] += a;
                    sum[1] += r as u64 * a / 255;
                    sum[2] += g as u64 * a / 255;
                    sum[3] += b as u64 * a / 255;
                }
            }
            let n = ((x1 - x0) * (y1 - y0)) as u64;
            let [a, r, g, b] = sum.map(|v| (v / n) as u32);
            px[(y * size + x) as usize] = a << 24 | r << 16 | g << 8 | b;
        }
    }
    Some(IconPx {
        w: size,
        h: size,
        px: Arc::new(px),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_png(path: &Path, side: u32) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let file = std::fs::File::create(path).unwrap();
        let mut enc = png::Encoder::new(file, side, side);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        let mut w = enc.write_header().unwrap();
        w.write_image_data(&vec![255u8; (side * side * 4) as usize])
            .unwrap();
    }

    #[test]
    fn finds_flatpak_mixed_case_and_large_only_icons() {
        let root = std::env::temp_dir().join(format!("pilo-icons-{}", std::process::id()));
        let apps = root.join("base/hicolor");
        write_png(&apps.join("128x128/apps/org.example.Vault.desktop.png"), 4);
        write_png(&apps.join("128x128/apps/SampleSetup.png"), 4);
        write_png(&apps.join("512x512/apps/bigonly.png"), 4);
        write_png(&apps.join("32x32/apps/sized.png"), 4);
        write_png(&apps.join("256x256/apps/sized.png"), 4);
        let store = IconStore::with_bases(&[root.join("base")]);
        for name in [
            "org.example.Vault.desktop",
            "SampleSetup",
            "bigonly",
        ] {
            assert!(store.get(name, 26).is_some(), "{name}");
        }
        assert!(store.get("missing-icon", 26).is_none());
        // The smallest bitmap that covers the size wins, else the largest.
        let pick = |size| store.find_in_themes("sized", size).unwrap();
        assert!(pick(26).ends_with("32x32/apps/sized.png"));
        assert!(pick(96).ends_with("256x256/apps/sized.png"));
        assert!(pick(512).ends_with("256x256/apps/sized.png"));
        let _ = std::fs::remove_dir_all(root);
    }
}
