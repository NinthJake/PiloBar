//! What the open wallpaper picker holds: the pictures made for it, the
//! background's turn from one to the next, and the rotation controls that the
//! mouse brings out. All of it is dropped when the picker closes.

use std::collections::{HashMap, HashSet};
use std::os::fd::RawFd;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use crate::config;
use crate::model::{IconPx, Panel};
use crate::panels::wallpaper::{
    layout, on_stage, opening_around, Backdrop, Geometry, Picture,
};
use crate::services::wallpaper::{cover_px, soft_size, Kind, Pictures, Ready, Sizes, Want};
use crate::ui::anim::{Ease, Tween};

use super::{AppState, Change};

/// Pictures kept (and asked for) either side of the selection.
const KEEP: isize = 5;
/// How far from the selection sharp copies are made: what is on screen and one
/// more. Those are the costly ones.
const SHARP: isize = 4;
/// Width of the copy of each picture kept for as long as pilo runs, shown
/// until the soft one is there (about 5 KB each).
const TINY_W: u32 = 48;
/// Far pictures asked for at once when everything near is there.
const SWEEP: usize = 4;
/// The sharp copy fading in over the soft one.
const SHARP_S: f32 = 0.16;
/// The background turning into the next selection's.
const BACKDROP_S: f32 = 0.25;
/// The background's turn is shown in this many steps (about 30 a second): a
/// step repaints the whole output, so the cards' frames between them stay
/// cheap, and on a blurred picture the steps do not show.
const BACKDROP_STEPS: f32 = 8.0;
const CONTROLS_S: f32 = 0.18;
/// How long the controls stay after the mouse last moved.
const CONTROLS_HOLD: Duration = Duration::from_millis(2200);
/// Black over the blurred background, 0..=255.
const SHADE: u8 = 140;
/// The background is prepared this many times smaller than the output; it is
/// blurred, so nothing is lost.
const BACKDROP_DIV: u32 = 8;

#[derive(Default)]
struct Entry {
    soft: Option<IconPx>,
    /// The soft copy coming in over what stood for it.
    soft_fade: Option<Tween>,
    /// What stood for it when it landed: the tiny copy made from it then is
    /// not to take that place under its own fade.
    under: Option<IconPx>,
    sharp: Option<IconPx>,
    fade: Option<Tween>,
    backdrop: Option<IconPx>,
    /// Kinds that cannot be read, not to be asked for again.
    failed: [bool; 3],
}

struct Turn {
    from: (PathBuf, IconPx),
    to: (PathBuf, IconPx),
    t: Tween,
}

pub struct Gallery {
    pictures: Option<Pictures>,
    sizes: Option<Sizes>,
    entries: HashMap<PathBuf, Entry>,
    turn: Option<Turn>,
    /// The first background coming in over the plain scrim.
    arrive: Tween,
    controls: Tween,
    controls_until: Option<Instant>,
    pointer: Option<(f32, f32)>,
    /// What was last asked for, so a step that changes nothing asks nothing.
    asked: Vec<(PathBuf, bool, bool, bool)>,
    /// The pictures kept in memory, as of the last request.
    keep: HashSet<PathBuf>,
    /// A tiny copy of every picture whose soft copy has been made, `None` for
    /// one that cannot be read. Outlives the picker: a card is this until its
    /// soft copy is back, and the sweep has nothing left to do.
    tiny: HashMap<PathBuf, Option<IconPx>>,
}

impl Default for Gallery {
    fn default() -> Self {
        Self {
            pictures: None,
            sizes: None,
            entries: HashMap::new(),
            turn: None,
            arrive: Tween::out_cubic(0.0, BACKDROP_S),
            controls: Tween::out_cubic(0.0, CONTROLS_S),
            controls_until: None,
            pointer: None,
            asked: Vec::new(),
            keep: HashSet::new(),
            tiny: HashMap::new(),
        }
    }
}

fn tiny(r: &Ready) -> Option<IconPx> {
    let src = r.px.as_ref()?;
    let h = (TINY_W * r.h / r.w.max(1)).max(1);
    let px = cover_px(src, r.w, r.h, TINY_W, h);
    (!px.is_empty()).then(|| IconPx {
        w: TINY_W,
        h,
        px: px.into(),
    })
}

pub(super) fn stepped(t: f32) -> f32 {
    (t * BACKDROP_STEPS).floor() / BACKDROP_STEPS
}

fn tween(dur: f32) -> Tween {
    let mut t = Tween::eased(0.0, dur * config::motion_scale(), Ease::OutCubic);
    if config::motion_on() {
        t.to(1.0);
    } else {
        t.set(1.0);
    }
    t
}

/// A sharp copy's fade as it lands: at nothing until [`Gallery::release`] lets
/// it run (at once with motion off).
fn waiting_tween() -> Tween {
    let mut t = Tween::eased(0.0, SHARP_S * config::motion_scale(), Ease::OutCubic);
    if !config::motion_on() {
        t.set(1.0);
    }
    t
}

fn waits(t: &Tween) -> bool {
    t.target() == 0.0 && t.value() == 0.0
}

impl Gallery {
    pub fn fd(&self) -> Option<RawFd> {
        self.pictures.as_ref().map(|p| p.fd())
    }

    pub fn picture(&self, path: &std::path::Path) -> Picture {
        let e = self.entries.get(path);
        let done = |f: &Option<Tween>| f.as_ref().map_or(1.0, |f| f.value());
        let tiny = match e {
            Some(e) if e.soft.is_some() => e.under.clone(),
            _ => self.tiny.get(path).cloned().flatten(),
        };
        Picture {
            tiny,
            soft: e.and_then(|e| e.soft.clone()),
            soft_t: e.map_or(1.0, |e| done(&e.soft_fade)),
            sharp: e.and_then(|e| e.sharp.clone()),
            sharp_t: e.map_or(1.0, |e| done(&e.fade)),
        }
    }

    #[cfg(test)]
    pub(super) fn keep_for_timing(&mut self, path: &std::path::Path) {
        self.keep.insert(path.to_path_buf());
    }

    #[cfg(test)]
    pub(super) fn advance_for_timing(&mut self, dt: f32, g: &Geometry) {
        self.step(dt, Instant::now(), g);
    }

    /// The sharp copy cannot be read, so none is coming.
    pub fn sharp_failed(&self, path: &std::path::Path) -> bool {
        self.entries.get(path).is_some_and(|e| e.failed[1])
    }

    pub fn backdrop(&self) -> Option<Backdrop> {
        self.turn.as_ref().map(|turn| Backdrop {
            from: turn.from.1.clone(),
            to: turn.to.1.clone(),
            t: stepped(turn.t.value()),
            opacity: stepped(self.arrive.value()),
        })
    }

    pub fn controls_t(&self) -> f32 {
        self.controls.value()
    }

    pub fn is_active(&self) -> bool {
        self.arrive.is_active()
            || self.controls.is_active()
            || self.turn.as_ref().is_some_and(|t| t.t.is_active())
            || self
                .entries
                .values()
                .flat_map(|e| [&e.fade, &e.soft_fade])
                .any(|f| f.as_ref().is_some_and(|f| f.is_active()))
    }

    pub fn deadline(&self) -> Option<Instant> {
        self.controls_until
    }

    /// Forget everything: the pictures' memory goes with it.
    pub fn close(&mut self) {
        let tiny = std::mem::take(&mut self.tiny);
        *self = Self {
            tiny,
            ..Self::default()
        };
    }

    /// Start for an output whose card is `sizes.card` physical pixels. A change
    /// of size starts over.
    fn open(&mut self, sizes: Sizes) {
        let same = self
            .sizes
            .as_ref()
            .is_some_and(|s| s.card == sizes.card && s.backdrop == sizes.backdrop);
        if same && self.pictures.is_some() {
            return;
        }
        self.close();
        self.pictures = Pictures::spawn(Sizes {
            card: sizes.card,
            backdrop: sizes.backdrop,
            shade: sizes.shade,
        });
        self.sizes = Some(sizes);
    }

    /// The mouse moved to `pos`: bring the controls out.
    pub fn moved(&mut self, pos: (f32, f32), now: Instant) -> bool {
        let moved = self
            .pointer
            .is_some_and(|(x, y)| (x - pos.0).abs() + (y - pos.1).abs() >= 1.0);
        self.pointer = Some(pos);
        if !moved {
            return false;
        }
        self.controls_until = Some(now + CONTROLS_HOLD);
        if self.controls.target() == 1.0 {
            return false;
        }
        if config::motion_on() {
            self.controls.to(1.0);
        } else {
            self.controls.set(1.0);
        }
        true
    }

    /// The pointer left the picker: it is on nothing until it moves again.
    pub fn left(&mut self) {
        self.pointer = None;
    }

    fn pointer_on_controls(&self, g: &Geometry) -> bool {
        self.pointer.is_some_and(|(x, y)| {
            (x - g.cx).abs() <= 260.0
                && y >= g.controls_y as f32 - 4.0
                && y <= g.controls_y as f32 + 64.0
        })
    }

    /// Advance the fades; true when something drawn changed.
    fn step(&mut self, dt: f32, now: Instant, g: &Geometry) -> bool {
        let mut moved = false;
        if self.controls_until.is_some_and(|at| now >= at) {
            if self.pointer_on_controls(g) {
                self.controls_until = Some(now + CONTROLS_HOLD);
            } else {
                self.controls_until = None;
                if config::motion_on() {
                    self.controls.to(0.0);
                } else {
                    self.controls.set(0.0);
                }
                moved = true;
            }
        }
        let mut advance = |t: &mut Tween| {
            let before = t.value();
            // The landing frame changes the value too.
            moved |= t.step(dt) || t.value() != before;
        };
        advance(&mut self.controls);
        advance(&mut self.arrive);
        if let Some(turn) = self.turn.as_mut() {
            advance(&mut turn.t);
        }
        let fades = self
            .entries
            .values_mut()
            .flat_map(|e| [e.fade.as_mut(), e.soft_fade.as_mut()]);
        for fade in fades.flatten() {
            advance(fade);
        }
        moved
    }

    /// Start waiting sharp fades, one part of the stage at a time: the middle card
    /// first, then the slices left of it, then those right of it. A frame
    /// repaints the box around what changes, so fading them all together
    /// repaints most of the screen. Off the stage there is nothing to see and
    /// nothing to wait for. While any fade waits, one is running, so the
    /// frames that start the next keep coming. Soft copies never wait (a card
    /// with none shows only a stand-in), and sharp ones wait for them.
    ///
    /// With `unseen`, no card is drawn yet: what has landed is simply there.
    pub(super) fn release(&mut self, paths: &[PathBuf], scroll: f32, unseen: bool) {
        let n = paths.len() as isize;
        let mut turn: HashMap<&PathBuf, usize> = HashMap::new();
        if n > 0 && !unseen {
            let base = scroll.round() as isize;
            for k in base - 4..=base + 4 {
                let d = k as f32 - scroll;
                if !on_stage(d) {
                    continue;
                }
                let part = if d.abs() < 0.5 {
                    0
                } else if d < 0.0 {
                    1
                } else {
                    2
                };
                // A small folder shows a picture twice: the earlier part counts.
                let at = turn.entry(&paths[k.rem_euclid(n) as usize]).or_insert(part);
                *at = (*at).min(part);
            }
        }
        for (path, e) in &mut self.entries {
            if !turn.contains_key(path) {
                for fade in [&mut e.fade, &mut e.soft_fade].into_iter().flatten() {
                    fade.set(1.0);
                }
            }
        }
        let running = self
            .entries
            .values()
            .flat_map(|e| [&e.fade, &e.soft_fade])
            .any(|f| f.as_ref().is_some_and(|f| f.is_active()));
        let waiting = |e: &Entry| e.fade.as_ref().is_some_and(waits);
        let next = (!running)
            .then(|| {
                self.entries
                    .iter()
                    .filter(|(_, e)| waiting(e))
                    .filter_map(|(p, _)| turn.get(p).copied())
                    .min()
            })
            .flatten();
        for (path, e) in &mut self.entries {
            if let Some(fade) = e.fade.as_mut().filter(|f| waits(f)) {
                if turn.get(path).copied() == next {
                    fade.to(1.0);
                }
            }
        }
    }

    /// Turn the background towards `path`'s once it is ready. A turn under way
    /// finishes first, so the background never jumps.
    fn follow(&mut self, path: &PathBuf) -> bool {
        let Some(px) = self.entries.get(path).and_then(|e| e.backdrop.clone()) else {
            return false;
        };
        let to = (path.clone(), px);
        match self.turn.as_mut() {
            None => {
                self.turn = Some(Turn {
                    from: to.clone(),
                    to,
                    t: Tween::new(1.0, BACKDROP_S),
                });
                self.arrive = tween(BACKDROP_S);
                true
            }
            Some(turn) if !turn.t.is_active() && turn.to.0 != to.0 => {
                turn.from = turn.to.clone();
                turn.to = to;
                turn.t = tween(BACKDROP_S);
                true
            }
            Some(_) => false,
        }
    }

    /// Keep and ask for the pictures around `base` (and `seen`, where the
    /// camera is now), nearest first. Once those are all there and `rest`,
    /// the rest of the folder's soft copies are made for the disk cache,
    /// nearest first, and not kept.
    fn request(&mut self, paths: &[PathBuf], base: isize, seen: isize, sel: usize, rest: bool) {
        let n = paths.len() as isize;
        if n == 0 || self.pictures.is_none() {
            return;
        }
        let at = |k: isize| &paths[k.rem_euclid(n) as usize];
        let near: Vec<isize> = (0..=KEEP)
            .flat_map(|j| [base + j, base - j])
            .chain((-4..=4).map(|j| seen + j))
            .collect();
        let keep: HashSet<&PathBuf> = near.iter().map(|&k| at(k)).collect();
        self.entries.retain(|p, _| keep.contains(p));
        self.keep = keep.into_iter().cloned().collect();
        let mut listed = HashSet::new();
        let mut list = Vec::new();
        for &k in &near {
            let p = at(k);
            if !listed.insert(p) {
                continue;
            }
            let e = self.entries.get(p);
            let have = |i: usize, some: bool| some || e.is_some_and(|e| e.failed[i]);
            let soft = !have(0, e.is_some_and(|e| e.soft.is_some()));
            let by_base = (-SHARP..=SHARP).any(|j| at(base + j) == p);
            let sharp = by_base && !have(1, e.is_some_and(|e| e.sharp.is_some()));
            // Backgrounds only for where the selection is or may go next.
            let by_sel =
                (-1..=1).any(|j| at(sel as isize + j) == p) || (-1..=1).any(|j| at(base + j) == p);
            let backdrop = by_sel && !have(2, e.is_some_and(|e| e.backdrop.is_some()));
            if soft || sharp || backdrop {
                list.push((p.clone(), soft, sharp, backdrop));
            }
        }
        if list.is_empty() && rest {
            list = (KEEP..=n / 2 + 1)
                .flat_map(|j| [base + j, base - j])
                .map(at)
                .filter(|p| !self.keep.contains(*p) && !self.tiny.contains_key(*p))
                .fold(
                    Vec::new(),
                    |mut far: Vec<(PathBuf, bool, bool, bool)>, p| {
                        if far.len() < SWEEP && far.iter().all(|f| &f.0 != p) {
                            far.push((p.clone(), true, false, false));
                        }
                        far
                    },
                );
        }
        if list == self.asked {
            return;
        }
        self.asked = list.clone();
        if let Some(pictures) = self.pictures.as_ref() {
            pictures.want(
                list.into_iter()
                    .map(|(path, soft, sharp, backdrop)| Want {
                        path,
                        soft,
                        sharp,
                        backdrop,
                    })
                    .collect(),
            );
        }
    }

    /// Take what the worker made; true when a picture that is kept landed.
    fn take(&mut self) -> bool {
        let Some(pictures) = self.pictures.as_ref() else {
            return false;
        };
        let mut any = false;
        for r in pictures.take() {
            any |= self.receive(r);
        }
        any
    }

    /// One picture from the worker; true when it is kept.
    pub(super) fn receive(&mut self, r: Ready) -> bool {
        let small = (r.kind == Kind::Soft && !self.tiny.contains_key(&r.path))
            .then(|| (r.path.clone(), tiny(&r)));
        let kept = self.keep.contains(&r.path);
        if kept {
            self.put(r);
        }
        // After `put`, which notes what stands for the picture until now.
        if let Some((path, small)) = small {
            self.tiny.insert(path, small);
        }
        kept
    }

    fn put(&mut self, r: Ready) {
        let stood = self.tiny.get(&r.path).cloned().flatten();
        let i = match r.kind {
            Kind::Soft => 0,
            Kind::Sharp => 1,
            Kind::Backdrop => 2,
        };
        let e = self.entries.entry(r.path).or_default();
        let Some(px) = r.px.filter(|px| px.len() >= (r.w * r.h) as usize) else {
            e.failed[i] = true;
            return;
        };
        let px = IconPx { w: r.w, h: r.h, px };
        match r.kind {
            Kind::Soft => {
                // Unless the sharp copy already covers it.
                let covered =
                    e.sharp.is_some() && e.fade.as_ref().is_none_or(|f| f.value() >= 1.0);
                e.soft_fade = (e.soft.is_none() && !covered).then(|| {
                    let mut t = waiting_tween();
                    t.to(1.0);
                    t
                });
                e.under = stood;
                e.soft = Some(px);
            }
            Kind::Sharp => {
                // It fades in over whatever stands for it now.
                e.fade = e.sharp.is_none().then(waiting_tween);
                e.sharp = Some(px);
            }
            Kind::Backdrop => e.backdrop = Some(px),
        }
    }
}

impl AppState {
    /// Ready the picker's pictures for the output it is on.
    pub(super) fn gallery_open(&mut self, out: usize) {
        let Some(o) = self.outs.get(out) else {
            return;
        };
        let (sw, sh) = (o.screen_w, o.screen_h);
        let (pw, ph) = o.wall.conf_px.unwrap_or((sw, sh));
        let g = layout(sw, sh);
        let scale = if sw > 0 { pw as f32 / sw as f32 } else { 1.0 };
        let card = (
            (g.card_w * scale).round() as u32,
            (g.card_h * scale).round() as u32,
        );
        debug_assert!(soft_size(card).0 > 0);
        self.gallery.open(Sizes {
            card,
            backdrop: ((pw / BACKDROP_DIV).max(1), (ph / BACKDROP_DIV).max(1)),
            shade: SHADE,
        });
        self.gallery_request();
    }

    pub(super) fn gallery_request(&mut self) {
        let base = self.wall_scroll.target().round() as isize;
        let seen = self.wall_scroll.value().round() as isize;
        let rest = !self.wall_scroll.is_active() && self.picker_fill.is_none();
        self.gallery.request(
            &self.model.wallpapers,
            base,
            seen,
            self.model.wall_sel,
            rest,
        );
    }

    pub fn gallery_fd(&self) -> Option<RawFd> {
        self.gallery.fd()
    }

    pub fn on_gallery_readable(&mut self) {
        let landed = self.gallery.take();
        if landed {
            self.gallery_release();
            self.gallery_follow();
            self.gallery_mark();
        }
        self.gallery_request();
    }

    fn gallery_release(&mut self) {
        // Early in the opening the cards around the shrinking wallpaper are
        // not there yet (`panels::wallpaper::opening`).
        let unseen = self.picker_open.as_ref().is_some_and(|o| {
            o.out == self.model.panel_out && opening_around(o.u()) <= 0.0
        });
        self.gallery
            .release(&self.model.wallpapers, self.wall_scroll.value(), unseen);
    }

    fn gallery_follow(&mut self) -> bool {
        self.model
            .wallpapers
            .get(self.model.wall_sel)
            .is_some_and(|p| self.gallery.follow(p))
    }

    fn gallery_mark(&mut self) {
        if let Some(o) = self.outs.get_mut(self.model.panel_out) {
            o.overlay.change = Change::Full;
        }
    }

    pub(super) fn gallery_step(&mut self, dt: f32) {
        if self.model.panel != Some(Panel::Wallpaper) {
            return;
        }
        let Some(o) = self.outs.get(self.model.panel_out) else {
            return;
        };
        let g = layout(o.screen_w, o.screen_h);
        let mut moved = self.gallery.step(dt, Instant::now(), &g);
        self.gallery_release();
        moved |= self.gallery_follow();
        if self.picker_fill.is_none() {
            self.gallery_request();
        }
        if moved {
            self.gallery_mark();
        }
    }

    /// The pointer moved over the picker.
    pub(super) fn gallery_pointer(&mut self, pos: (f32, f32)) {
        // Only over the picker itself: another surface's motion (a bar on a
        // second monitor) is in that surface's coordinates.
        if self.model.panel == Some(Panel::Wallpaper)
            && self.input.active == Some((self.model.panel_out, super::Kind::Overlay))
            && self.picker_fill.is_none()
            && self.gallery.moved(pos, Instant::now())
        {
            self.gallery_mark();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fades_run_middle_first_and_one_side_at_a_time() {
        if !config::motion_on() {
            return;
        }
        let paths: Vec<PathBuf> = (0..20).map(|i| PathBuf::from(format!("{i}.png"))).collect();
        let mut gallery = Gallery::default();
        // The selection is 10; 17 is off the stage.
        for i in [8, 9, 10, 11, 12, 17] {
            gallery.keep.insert(paths[i].clone());
            gallery.receive(Ready {
                path: paths[i].clone(),
                kind: Kind::Sharp,
                px: Some(vec![0xffc0_c0c0; 64 * 36].into()),
                w: 64,
                h: 36,
            });
        }
        let g = layout(1920, 1080);
        let shown = |gallery: &Gallery| {
            [8, 9, 10, 11, 12, 17].map(|i| gallery.picture(&paths[i]).sharp_t)
        };
        let run = |gallery: &mut Gallery| {
            gallery.release(&paths, 10.0, false);
            let during = shown(gallery);
            while gallery.is_active() {
                gallery.step(0.02, Instant::now(), &g);
            }
            during
        };
        assert_eq!(run(&mut gallery), [0.0, 0.0, 0.0, 0.0, 0.0, 1.0]);
        assert_eq!(shown(&gallery), [0.0, 0.0, 1.0, 0.0, 0.0, 1.0]);
        run(&mut gallery);
        assert_eq!(shown(&gallery), [1.0, 1.0, 1.0, 0.0, 0.0, 1.0]);
        run(&mut gallery);
        assert_eq!(shown(&gallery), [1.0; 6]);
    }

    #[test]
    fn a_soft_copy_never_waits_its_turn() {
        if !config::motion_on() {
            return;
        }
        let paths: Vec<PathBuf> = (0..20).map(|i| PathBuf::from(format!("{i}.png"))).collect();
        let mut gallery = Gallery::default();
        let land = |gallery: &mut Gallery, i: usize, kind| {
            gallery.keep.insert(paths[i].clone());
            gallery.receive(Ready {
                path: paths[i].clone(),
                kind,
                px: Some(vec![0xffc0_c0c0; 64 * 36].into()),
                w: 64,
                h: 36,
            });
        };
        let g = layout(1920, 1080);
        // The middle card has its turn coming; the far right one has nothing.
        land(&mut gallery, 10, Kind::Sharp);
        land(&mut gallery, 12, Kind::Soft);
        gallery.release(&paths, 10.0, false);
        gallery.step(0.02, Instant::now(), &g);
        assert!(gallery.picture(&paths[12]).soft_t > 0.0);
        assert_eq!(gallery.picture(&paths[10]).sharp_t, 0.0);
        while gallery.is_active() {
            gallery.step(0.02, Instant::now(), &g);
        }
        gallery.release(&paths, 10.0, false);
        gallery.step(0.02, Instant::now(), &g);
        assert!(gallery.picture(&paths[10]).sharp_t > 0.0);
    }

    #[test]
    fn what_stood_for_a_picture_stays_under_its_soft_copy() {
        let path = PathBuf::from("a.png");
        let mut gallery = Gallery::default();
        gallery.keep.insert(path.clone());
        let soft = || Ready {
            path: path.clone(),
            kind: Kind::Soft,
            px: Some(vec![0xffc0_c0c0; 64 * 36].into()),
            w: 64,
            h: 36,
        };
        assert!(gallery.receive(soft()));
        // It was the stand-in, so the stand-in is what it fades in over.
        let picture = gallery.picture(&path);
        assert!(picture.soft.is_some() && picture.tiny.is_none());
        assert!(!config::motion_on() || picture.soft_t < 1.0);
        // Scrolled away and back: the tiny copy stands for it, then stays.
        gallery.entries.clear();
        assert!(gallery.picture(&path).tiny.is_some());
        assert!(gallery.receive(soft()));
        assert!(gallery.picture(&path).tiny.is_some());
    }
}

#[cfg(test)]
mod measure {
    use super::*;

    fn status(key: &str) -> u64 {
        let s = std::fs::read_to_string("/proc/self/status").unwrap();
        let line = s.lines().find(|l| l.starts_with(key)).unwrap();
        line.split_whitespace()
            .nth(1)
            .unwrap()
            .parse::<u64>()
            .unwrap()
            / 1024
    }

    fn cpu() -> f64 {
        let mut u: libc::rusage = unsafe { std::mem::zeroed() };
        unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut u) };
        let s = |t: libc::timeval| t.tv_sec as f64 + t.tv_usec as f64 * 1e-6;
        s(u.ru_utime) + s(u.ru_stime)
    }

    /// `XDG_CACHE_HOME=<empty dir> PILO_WALLS=<folder> cargo test --release
    /// picker_open_cost -- --ignored --nocapture`, twice for cold and warm.
    #[test]
    #[ignore = "a measurement, run by name"]
    fn picker_open_cost() {
        unsafe {
            libc::mallopt(libc::M_ARENA_MAX, 2);
            libc::mallopt(libc::M_MMAP_THRESHOLD, 128 * 1024);
        }
        let dir = PathBuf::from(std::env::var_os("PILO_WALLS").expect("PILO_WALLS"));
        let paths = crate::services::wallpaper::list(&dir);
        let g = layout(2560, 1440);
        let (start, cpu0) = (Instant::now(), cpu());
        let mut gallery = Gallery::default();
        gallery.open(Sizes {
            card: (g.card_w as u32, g.card_h as u32),
            backdrop: (320, 180),
            shade: SHADE,
        });
        let mut near = None;
        loop {
            gallery.request(&paths, 0, 0, 0, true);
            if near.is_none()
                && gallery
                    .entries
                    .values()
                    .filter(|e| e.sharp.is_some())
                    .count()
                    >= 9
            {
                near = Some((start.elapsed(), cpu() - cpu0));
            }
            if gallery.asked.is_empty() && near.is_some() {
                break;
            }
            let mut p = libc::pollfd {
                fd: gallery.fd().unwrap(),
                events: libc::POLLIN,
                revents: 0,
            };
            unsafe { libc::poll(&mut p, 1, 200) };
            gallery.take();
            assert!(start.elapsed().as_secs() < 120);
        }
        println!(
            "{} pictures, card {}x{}: near {near:?}; all {:?}, cpu {:.2} s, peak {} MB, now {} MB",
            paths.len(),
            g.card_w,
            g.card_h,
            start.elapsed(),
            cpu() - cpu0,
            status("VmHWM"),
            status("VmRSS"),
        );
    }
}
