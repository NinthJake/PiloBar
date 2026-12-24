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
use crate::panels::wallpaper::{camera, layout, scene, Backdrop, Controls, Picture, View};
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
            soft: Some(picture(card.0 / 5, card.1 / 5, i)),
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
    for (name, script) in SCRIPTS {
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
                        t: turn,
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
                    if !matches!(built.items.first(), Some(Item::Backdrop { opacity, .. }) if *opacity >= 1.0)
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
            "{name:16} frames {:4}  median {:6.2} ms  p95 {:6.2} ms  max {:6.2} ms  over 4.2 ms {:3.0}%  repaint {:3.0}%",
            times.len(),
            at(0.5),
            at(0.95),
            at(1.0),
            100.0 * times.iter().filter(|&&t| t > 4.2).count() as f64 / times.len() as f64,
            100.0 * painted.iter().sum::<f64>() / painted.len() as f64,
        );
    }
}
