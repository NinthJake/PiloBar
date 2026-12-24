//! Frame times of the picker's scrolling, offscreen: what the frame thread does
//! for one overlay frame (build the scene, diff it, repaint the damage into one
//! of two buffers as `Surf::present` does), at the camera's own pace. No
//! compositor. Run by name:
//!
//! `cargo test --release picker_frame_times -- --ignored --nocapture`
//!
//! `PILO_PICKER_SIZE=1280x720` picks another screen.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use crate::model::IconPx;
use crate::panels::wallpaper::{
    camera, layout, opening, scene, Applying, Backdrop, Controls, Picture, View,
};
use crate::ui::render::fb::{Buf, Rect};
use crate::ui::render::font::{FontSet, Painter};
use crate::ui::scene::{damage, CpuRenderer, Item};

const COUNT: usize = 40;

fn fonts() -> FontSet {
    let first = |list: &[&str]| {
        list.iter()
            .find_map(|p| Painter::new(p).ok())
            .expect("a test font")
    };
    FontSet::new(first(crate::config::MONO_FONTS), first(crate::config::SANS_FONTS))
}

/// A picture with detail everywhere, different per `seed`.
fn picture(w: u32, h: u32, seed: u32) -> IconPx {
    let px = (0..h)
        .flat_map(|y| {
            (0..w).map(move |x| {
                let r = (x * 255 / w + seed * 37) & 0xff;
                let g = (y * 255 / h + seed * 91) & 0xff;
                let b = ((x ^ y) + seed * 13) & 0xff;
                0xff00_0000 | (r << 16) | (g << 8) | b
            })
        })
        .collect();
    IconPx {
        w,
        h,
        px: Arc::new(px),
    }
}

/// Selections to make: (at which second, how many steps).
type Script = &'static [(f32, isize)];

const SCRIPTS: [(&str, Script); 3] = [
    ("single step", &[(0.0, 1)]),
    (
        "fast wheel run",
        &[
            (0.0, 1),
            (0.03, 1),
            (0.06, 1),
            (0.09, 1),
            (0.12, 1),
            (0.15, 1),
            (0.18, 1),
            (0.21, 1),
            (0.24, 1),
            (0.27, 1),
        ],
    ),
    (
        "reversal",
        &[(0.0, 1), (0.03, 1), (0.06, 1), (0.14, -1), (0.17, -1), (0.2, -1)],
    ),
];

#[test]
#[ignore = "a benchmark, run by name"]
fn picker_frame_times() {
    let size = std::env::var("PILO_PICKER_SIZE").unwrap_or_else(|_| "2560x1440".into());
    let (sw, sh) = size
        .split_once('x')
        .and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?)))
        .expect("PILO_PICKER_SIZE is WxH");
    let fonts = fonts();
    let g = layout(sw, sh);
    let card = (g.card_w as u32, g.card_h as u32);
    let pictures: Vec<Picture> = (0..COUNT as u32)
        .map(|i| Picture {
            tiny: None,
            soft: Some(picture(card.0 / 5, card.1 / 5, i)),
            soft_t: 1.0,
            sharp: Some(picture(card.0, card.1, i)),
            sharp_t: 1.0,
        })
        .collect();
    let backdrops: Vec<IconPx> = (0..COUNT as u32)
        .map(|i| picture(sw / 8, sh / 8, i))
        .collect();
    let paths: Vec<PathBuf> = (0..COUNT)
        .map(|i| PathBuf::from(format!("/walls/Folder/picture-number-{i}.jpg")))
        .collect();
    let load = std::fs::read_to_string("/proc/loadavg").unwrap_or_default();
    println!(
        "{sw}x{sh}, {} cores, load {}",
        std::thread::available_parallelism().map_or(0, |n| n.get()),
        load.trim()
    );
    let full = Rect::new(0, 0, sw, sh);
    // The same again with every card's sharp copy half way over the soft one.
    let mid: Vec<Picture> = pictures
        .iter()
        .map(|p| Picture {
            sharp_t: 0.5,
            ..p.clone()
        })
        .collect();
    let runs = SCRIPTS
        .iter()
        .map(|&(name, script)| (name.to_string(), script, &pictures))
        .chain(SCRIPTS.iter().map(|&(name, script)| (format!("{name}, fading"), script, &mid)));
    for (name, script, pictures) in runs {
        let mut times = Vec::new();
        let mut painted = Vec::new();
        for _round in 0..3 {
            let mut bufs = [vec![0u32; (sw * sh) as usize], vec![0u32; (sw * sh) as usize]];
            let mut owed = [full, full];
            let mut prev: Vec<Item> = Vec::new();
            let mut cam = camera();
            let (mut sel, mut from, mut to, mut turn) = (0isize, 0usize, 0usize, 1.0f32);
            let mut next = 0;
            let dt = 1.0 / 240.0;
            let mut frame = 0;
            loop {
                let now = frame as f32 * dt;
                while next < script.len() && script[next].0 <= now {
                    sel += script[next].1;
                    cam.to(sel as f32);
                    next += 1;
                }
                if frame > 0 {
                    cam.step(dt);
                    turn = (turn + dt / 0.25).min(1.0);
                }
                let at = sel.rem_euclid(COUNT as isize) as usize;
                if turn >= 1.0 && to != at {
                    (from, to, turn) = (to, at, 0.0);
                }
                let started = Instant::now();
                let picture = |i: usize| pictures[i].clone();
                let built = scene(&View {
                    fonts: &fonts,
                    sw,
                    sh,
                    paths: &paths,
                    root: Path::new("/walls"),
                    sel: at,
                    scroll: cam.value(),
                    raw: 1.0,
                    picture: &picture,
                    backdrop: Some(Backdrop {
                        from: backdrops[from].clone(),
                        to: backdrops[to].clone(),
                        t: super::gallery::stepped(turn),
                        opacity: 1.0,
                    }),
                    controls: Controls::default(),
                    applying: None,
                });
                let changed = if prev.is_empty() {
                    Some(full)
                } else {
                    damage(&prev, &built.items, &fonts)
                };
                if let Some(changed) = changed {
                    let slot = frame % 2;
                    for o in &mut owed {
                        *o = if o.w == 0 {
                            changed
                        } else {
                            Rect::union(*o, changed)
                        };
                    }
                    let repaint = Rect::intersect(owed[slot], full);
                    owed[slot] = Rect::new(0, 0, 0, 0);
                    let mut buf = Buf::new(&mut bufs[slot], sw, sh, sw);
                    let mut clipped = buf.clipped(repaint);
                    if !matches!(built.items.first(), Some(Item::Backdrop { replace: true, .. }))
                    {
                        clipped.fill(0);
                    }
                    CpuRenderer::new(&fonts).render_banded(&built.items, &mut clipped);
                    // The first frame is the open, not a scroll.
                    if frame > 0 {
                        times.push(started.elapsed().as_secs_f64() * 1000.0);
                        painted.push(repaint.w as f64 * repaint.h as f64 / (sw * sh) as f64);
                    }
                }
                prev = built.items;
                frame += 1;
                if next == script.len() && !cam.is_active() && turn >= 1.0 {
                    break;
                }
            }
        }
        times.sort_by(f64::total_cmp);
        let at = |q: f64| times[((times.len() - 1) as f64 * q).round() as usize];
        println!(
            "{name:24} frames {:4}  median {:6.2} ms  p95 {:6.2} ms  max {:6.2} ms  over 4.2 ms {:3.0}%  repaint {:3.0}%",
            times.len(),
            at(0.5),
            at(0.95),
            at(1.0),
            100.0 * times.iter().filter(|&&t| t > 4.2).count() as f64 / times.len() as f64,
            100.0 * painted.iter().sum::<f64>() / painted.len() as f64,
        );
    }
    // The opening, the wallpaper shrinking into its card, and for comparison
    // the plain fade that opens it when there is no card to shrink into.
    let wall = picture(sw, sh, 0);
    for (name, shrink) in [("opening", true), ("plain fade", false)] {
        let mut times = Vec::new();
        for _round in 0..3 {
            let mut bufs = [vec![0u32; (sw * sh) as usize], vec![0u32; (sw * sh) as usize]];
            for frame in 0..=96 {
                let u = frame as f32 / 96.0;
                let (fill, around) = opening(&g, 0.0, u);
                let pictures = |i: usize| pictures[i].clone();
                let started = Instant::now();
                let built = scene(&View {
                    fonts: &fonts,
                    sw,
                    sh,
                    paths: &paths,
                    root: Path::new("/walls"),
                    sel: 0,
                    scroll: 0.0,
                    raw: if shrink { around } else { u },
                    picture: &pictures,
                    backdrop: Some(Backdrop {
                        from: backdrops[0].clone(),
                        to: backdrops[0].clone(),
                        t: 1.0,
                        opacity: 1.0,
                    }),
                    controls: Controls::default(),
                    applying: shrink.then(|| Applying {
                        fill,
                        window_index: Some(0),
                        src: Some(wall.clone()),
                        surround: 1.0,
                        live: true,
                    }),
                });
                // The whole output changes on every frame of it.
                let mut buf = Buf::new(&mut bufs[frame % 2], sw, sh, sw);
                if !matches!(built.items.first(), Some(Item::Backdrop { replace: true, .. }))
                {
                    buf.clipped(full).fill(0);
                }
                CpuRenderer::new(&fonts).render_banded(&built.items, &mut buf);
                times.push(started.elapsed().as_secs_f64() * 1000.0);
            }
        }
        times.sort_by(f64::total_cmp);
        let at = |q: f64| times[((times.len() - 1) as f64 * q).round() as usize];
        println!(
            "{name:24} frames {:4}  median {:6.2} ms  p95 {:6.2} ms  max {:6.2} ms",
            times.len(),
            at(0.5),
            at(0.95),
            at(1.0),
        );
    }
}

/// The sharp copies of the seven cards on the stage landing at once with the
/// camera at rest: the frames until every fade is over.
#[test]
#[ignore = "a benchmark, run by name"]
fn picker_landing_times() {
    use crate::services::wallpaper::{Kind, Ready};
    let (sw, sh) = (2560u32, 1440u32);
    let fonts = fonts();
    let g = layout(sw, sh);
    let card = (g.card_w as u32, g.card_h as u32);
    let paths: Vec<PathBuf> = (0..COUNT)
        .map(|i| PathBuf::from(format!("/walls/Folder/picture-number-{i}.jpg")))
        .collect();
    let stage: Vec<usize> = (-3..=3).map(|j: isize| j.rem_euclid(COUNT as isize) as usize).collect();
    let ready = |i: usize, kind: Kind, w: u32, h: u32| Ready {
        path: paths[i].clone(),
        kind,
        px: Some(picture(w, h, i as u32).px.to_vec().into()),
        w,
        h,
    };
    let bd = picture(sw / 8, sh / 8, 1);
    let mut times = Vec::new();
    let mut area = 0.0;
    for _round in 0..6 {
        let mut gallery = super::gallery::Gallery::default();
        for &i in &stage {
            gallery.keep_for_timing(&paths[i]);
            gallery.receive(ready(i, Kind::Soft, card.0 / 5, card.1 / 5));
        }
        gallery.release(&paths, 0.0, true);
        let mut bufs = [vec![0u32; (sw * sh) as usize], vec![0u32; (sw * sh) as usize]];
        let full = Rect::new(0, 0, sw, sh);
        let mut owed = [full, full];
        let mut prev: Vec<Item> = Vec::new();
        let mut frame = 0;
        loop {
            if frame == 2 {
                for &i in &stage {
                    gallery.receive(ready(i, Kind::Sharp, card.0, card.1));
                }
            }
            if frame > 2 {
                gallery.advance_for_timing(1.0 / 240.0, &g);
            }
            gallery.release(&paths, 0.0, false);
            let started = Instant::now();
            let pictures = |i: usize| gallery.picture(&paths[i]);
            let built = scene(&View {
                fonts: &fonts,
                sw,
                sh,
                paths: &paths,
                root: Path::new("/walls"),
                sel: 0,
                scroll: 0.0,
                raw: 1.0,
                picture: &pictures,
                backdrop: Some(Backdrop {
                    from: bd.clone(),
                    to: bd.clone(),
                    t: 1.0,
                    opacity: 1.0,
                }),
                controls: Controls::default(),
                applying: None,
            });
            let changed = if prev.is_empty() {
                Some(full)
            } else {
                damage(&prev, &built.items, &fonts)
            };
            if let Some(changed) = changed {
                let slot = frame % 2;
                for o in &mut owed {
                    *o = if o.w == 0 {
                        changed
                    } else {
                        Rect::union(*o, changed)
                    };
                }
                let repaint = Rect::intersect(owed[slot], full);
                owed[slot] = Rect::new(0, 0, 0, 0);
                let mut buf = Buf::new(&mut bufs[slot], sw, sh, sw);
                CpuRenderer::new(&fonts).render_banded(&built.items, &mut buf.clipped(repaint));
                if frame > 2 {
                    times.push(started.elapsed().as_secs_f64() * 1000.0);
                    area += repaint.w as f64 * repaint.h as f64 / (sw * sh) as f64;
                }
            }
            prev = built.items;
            frame += 1;
            if frame > 3 && !gallery.is_active() {
                break;
            }
        }
    }
    times.sort_by(f64::total_cmp);
    let at = |q: f64| times[((times.len() - 1) as f64 * q).round() as usize];
    println!(
        "{:24} frames {:4}  median {:6.2} ms  p95 {:6.2} ms  max {:6.2} ms  repaint {:3.0}%",
        "landing at rest",
        times.len(),
        at(0.5),
        at(0.95),
        at(1.0),
        100.0 * area / times.len() as f64,
    );
}

fn real(path: &Path, w: u32, h: u32) -> IconPx {
    use crate::services::wallpaper as walls;
    let data = std::fs::read(path).expect("read wallpaper");
    let img = walls::decode(&data).expect("decode wallpaper");
    IconPx {
        w,
        h,
        px: Arc::new(walls::cover_scale(&img.rgba, img.w, img.h, w, h)),
    }
}

/// A rough stand-in for the prepared background: shrink, average, darken.
fn soft_background(path: &Path, w: u32, h: u32) -> IconPx {
    let tiny = real(path, w / 4, h / 4);
    let (tw, th) = (tiny.w as i64, tiny.h as i64);
    let px = (0..h as i64)
        .flat_map(|y| (0..w as i64).map(move |x| (x, y)))
        .map(|(x, y)| {
            let mut sum = [0u32; 3];
            for dy in -6..=6 {
                for dx in -6..=6 {
                    let at = (y / 4 + dy).clamp(0, th - 1) * tw + (x / 4 + dx).clamp(0, tw - 1);
                    let p = tiny.px[at as usize];
                    for (c, s) in sum.iter_mut().enumerate() {
                        *s += (p >> (c * 8)) & 0xff;
                    }
                }
            }
            sum.iter()
                .enumerate()
                .fold(0xff00_0000, |p, (c, s)| p | ((s * 115 / 255 / 169) << (c * 8)))
        })
        .collect();
    IconPx {
        w,
        h,
        px: Arc::new(px),
    }
}

/// Offscreen stills of the picker over the user's wallpapers, into
/// `$PILO_PICKER_STILLS`.
#[test]
#[ignore = "writes stills; needs the wallpaper folder"]
fn picker_stills() {
    let out = PathBuf::from(std::env::var_os("PILO_PICKER_STILLS").expect("PILO_PICKER_STILLS"));
    std::fs::create_dir_all(&out).unwrap();
    let root = PathBuf::from(std::env::var_os("HOME").unwrap()).join("Pictures/Wallpapers");
    let list = crate::services::wallpaper::list(&root);
    let fonts = fonts();
    for (file, sw, sh, count, sel, controls) in [
        ("rest.png", 2560, 1440, list.len(), 90, 0.0),
        ("controls.png", 2560, 1440, list.len(), 12, 1.0),
        ("mid.png", 2560, 1440, list.len(), 40, 0.0),
        ("720.png", 1280, 720, list.len(), 90, 1.0),
        ("360.png", 640, 360, list.len(), 90, 1.0),
        ("wide.png", 3440, 1440, list.len(), 5, 0.0),
        ("two.png", 1280, 720, 2, 0, 0.0),
        ("none.png", 1280, 720, 0, 0, 0.0),
    ] {
        let paths = &list[..count];
        let g = layout(sw, sh);
        let card = (g.card_w as u32, g.card_h as u32);
        let cache = std::cell::RefCell::new(std::collections::HashMap::new());
        let picture = |i: usize| {
            let sharp = cache
                .borrow_mut()
                .entry(i)
                .or_insert_with(|| real(&paths[i], card.0, card.1))
                .clone();
            Picture {
                soft: None,
                tiny: None,
                soft_t: 1.0,
                sharp: Some(sharp),
                sharp_t: 1.0,
            }
        };
        let backdrop = (count > 0).then(|| {
            let px = soft_background(&paths[sel], sw / 8, sh / 8);
            Backdrop {
                from: px.clone(),
                to: px,
                t: 1.0,
                opacity: 1.0,
            }
        });
        let built = scene(&View {
            fonts: &fonts,
            sw,
            sh,
            paths,
            root: &root,
            sel,
            scroll: sel as f32 + if file == "mid.png" { 0.5 } else { 0.0 },
            raw: 1.0,
            picture: &picture,
            backdrop,
            controls: Controls {
                t: controls,
                auto: true,
                minutes: 5,
                ..Controls::default()
            },
            applying: None,
        });
        let mut px = vec![0xff00_0000u32; (sw * sh) as usize];
        CpuRenderer::new(&fonts).render(&built.items, &mut Buf::new(&mut px, sw, sh, sw));
        let rgb: Vec<u8> = px
            .iter()
            .flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8])
            .collect();
        let file = std::fs::File::create(out.join(file)).expect("create png");
        let mut enc = png::Encoder::new(std::io::BufWriter::new(file), sw, sh);
        enc.set_color(png::ColorType::Rgb);
        enc.set_depth(png::BitDepth::Eight);
        enc.write_header()
            .and_then(|mut w| w.write_image_data(&rgb))
            .expect("write png");
    }
}
