//! Wallpapers: one background layer surface per output, cover-scaled by the
//! wallpaper worker and crossfaded when the picture changes, plus the shared
//! auto-rotation timer and the `pilo wallpaper …` commands.
//!
//! Adapted from xiq's `app/wallpaper.rs` (MIT), for Hyprland: Pilo draws the
//! background itself and hyprpaper is no longer started.

use std::collections::BTreeMap;
use std::os::fd::RawFd;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use wayland_client::protocol::wl_compositor::WlCompositor;
use wayland_client::protocol::wl_shm::WlShm;
use wayland_client::QueueHandle;
use wayland_protocols_wlr::layer_shell::v1::client::zwlr_layer_surface_v1::KeyboardInteractivity;

use crate::app::surface::{sid, Kind};
use crate::app::{AppState, Change};
use crate::config;
use crate::model::{IconPx, Panel};
use crate::services::wallpaper::{self, Done, Job};
use crate::ui::anim::{Ease, Tween};

const FADE_S: f32 = 0.9;
/// Fade frames are full-screen blends painted on the wallpaper blend thread;
/// 30 fps is plenty and every frame costs memory bandwidth.
const FADE_FRAME: Duration = Duration::from_millis(33);
/// Release the idle shm pages once the last frame has settled.
const REST_AFTER: Duration = Duration::from_millis(800);
/// While a fullscreen window holds a rotation, look again this often.
const HOLD_RETRY: Duration = Duration::from_secs(1);
/// Auto-rotate choices (minutes).
pub const INTERVALS: [u32; 5] = [1, 3, 5, 15, 30];

/// Saved wallpaper state (`$XDG_STATE_HOME/pilo/wallpaper.json`).
#[derive(Clone, Debug)]
pub struct WallSettings {
    pub dir: PathBuf,
    pub current: Option<PathBuf>,
    pub auto: bool,
    pub minutes: u32,
    pub shuffle: bool,
    /// Each monitor its own wallpaper (on one shared rotation timer).
    pub per_monitor: bool,
    /// Per monitor (by output name), when `per_monitor`.
    pub monitors: BTreeMap<String, PathBuf>,
    /// When rotation next changes the wallpaper (unix seconds).
    pub next_at: Option<u64>,
}

impl Default for WallSettings {
    fn default() -> Self {
        Self {
            dir: default_dir(),
            current: None,
            auto: true,
            minutes: crate::config::WALLPAPER_MINUTES,
            shuffle: true,
            // Matches the old random-wallpaper.sh: one independent picture
            // per monitor, rotated together.
            per_monitor: true,
            monitors: BTreeMap::new(),
            next_at: None,
        }
    }
}

/// One monitor's wallpaper state.
#[derive(Default)]
pub struct WallOut {
    /// What's on screen.
    pub shown: Option<PathBuf>,
    /// The pixels of `shown`. Kept so the next change can fade from them
    /// without a second full decode of a picture that is already on screen.
    pub shown_px: Option<Arc<Vec<u32>>>,
    /// The change in progress.
    pub want: Option<PathBuf>,
    pub old_px: Option<Arc<Vec<u32>>>,
    pub new_px: Option<Arc<Vec<u32>>>,
    /// The picker's prefetched decode of the picture it has selected, at this
    /// output's size (T30): pressing Enter starts the fill from it instead of
    /// waiting for the change's own decode.
    pub preview: Option<WallPreview>,
    /// The change has a picture on screen to fade from.
    pub need_old: bool,
    /// The picture the worker is decoding right now (also set when that decode
    /// failed, so a broken file is not retried every frame).
    pub asked: Option<PathBuf>,
    pub fade: Option<Tween>,
    pub fade_frame: Option<Instant>,
    /// A fade frame the blend thread is painting, and the shm slot it owns.
    pub blend: Option<BlendInFlight>,
    /// Release the buffers once the last frame is shown.
    pub drop_at: Option<Instant>,
    /// Size the decode was for.
    pub size: (u32, u32),
}

/// A decoded picture the picker can grow into at once.
pub struct WallPreview {
    pub path: PathBuf,
    pub w: u32,
    pub h: u32,
    pub px: Arc<Vec<u32>>,
}

/// Settle an output's state on the picture a finished change put on screen.
/// `shown` is the final frame's picture when a blend landed; for a direct cut
/// it is `None` and the pending change is the picture.
///
/// A change requested while the final frame was painted keeps its `want`: the
/// frame that landed is the older picture, so `shown`/`shown_px` must describe
/// that one or the next change has nothing to fade from.
fn settle_wall_change(o: &mut WallOut, shown: Option<(PathBuf, Arc<Vec<u32>>)>) {
    match shown {
        Some((path, px)) => {
            let current = o.want.as_ref() == Some(&path);
            o.shown = Some(path);
            o.shown_px = Some(px);
            if current {
                o.want = None;
                o.new_px = None;
                o.asked = None;
                o.fade = None;
                o.fade_frame = None;
                o.need_old = false;
                o.old_px = None;
            } else {
                // A newer change is still pending: it fades from the picture
                // that actually landed, not the one request_wall saw before
                // this frame.
                o.old_px = o.shown_px.clone().filter(|_| o.need_old);
            }
        }
        None => {
            o.shown = o.want.take();
            o.shown_px = o.new_px.take();
            o.old_px = None;
            o.fade = None;
            o.fade_frame = None;
            o.need_old = false;
            o.asked = None;
        }
    }
}

/// A fade frame handed to the blend thread.
pub struct BlendInFlight {
    pub token: u64,
    pub slot: usize,
    pub gen: u64,
    /// The frame that lands the new picture: the change is finished once it
    /// is on screen.
    pub final_frame: bool,
    /// The picture the final frame paints. It is what is on screen when the
    /// frame lands, even if a new change was requested mid-fade, so the next
    /// change still has pixels to fade from.
    pub shown: Option<(PathBuf, Arc<Vec<u32>>)>,
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn state_file() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_STATE_HOME")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/state")))?;
    Some(base.join("pilo/wallpaper.json"))
}

fn default_dir() -> PathBuf {
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_default();
    let candidates: Vec<PathBuf> = crate::config::WALLPAPER_DIRS
        .iter()
        .map(|d| home.join(d))
        .collect();
    candidates
        .iter()
        .find(|d| !wallpaper::list(d).is_empty())
        .cloned()
        .unwrap_or_else(|| home.join(crate::config::WALLPAPER_DIRS[0]))
}

impl WallSettings {
    pub fn load() -> Self {
        let v: serde_json::Value = state_file()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default();
        let mut s = Self::default();
        if let Some(d) = v["dir"].as_str().map(PathBuf::from) {
            if d.is_dir() {
                s.dir = d;
            }
        }
        s.current = v["current"]
            .as_str()
            .map(PathBuf::from)
            .filter(|p| p.is_file());
        s.auto = v["auto"].as_bool().unwrap_or(s.auto);
        s.minutes = v["minutes"]
            .as_u64()
            .map(|m| m as u32)
            .filter(|m| INTERVALS.contains(m))
            .unwrap_or(s.minutes);
        s.shuffle = v["shuffle"].as_bool().unwrap_or(s.shuffle);
        s.per_monitor = v["per_monitor"].as_bool().unwrap_or(s.per_monitor);
        s.monitors = v["monitors"]
            .as_object()
            .into_iter()
            .flatten()
            .filter_map(|(k, p)| Some((k.clone(), PathBuf::from(p.as_str()?))))
            .filter(|(_, p)| p.is_file())
            .collect();
        s.next_at = v["next_at"].as_u64();
        s
    }

    /// What monitor `name` shows.
    pub fn current_for(&self, name: &str) -> Option<PathBuf> {
        if self.per_monitor {
            if let Some(p) = self.monitors.get(name) {
                return Some(p.clone());
            }
        }
        self.current.clone()
    }

    pub fn save(&self) {
        let Some(path) = state_file() else { return };
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let v = serde_json::json!({
            "dir": self.dir,
            "current": self.current,
            "auto": self.auto,
            "minutes": self.minutes,
            "shuffle": self.shuffle,
            "per_monitor": self.per_monitor,
            "monitors": self.monitors,
            "next_at": self.next_at,
        });
        let tmp = path.with_extension("json.tmp");
        if std::fs::write(&tmp, v.to_string()).is_ok() {
            let _ = std::fs::rename(tmp, path);
        }
    }
}

/// The copy of picture `i` the carousel aims for, nearest the place `cur` the
/// camera targets now: the ring wraps, so stepping from the first picture to
/// the last slides one place left instead of across the whole folder.
fn wrap_target(i: usize, n: usize, cur: f32) -> f32 {
    let mut target = i as f32;
    target += ((cur - target) / n as f32).round() * n as f32;
    target
}

/// Keep the input direction when the two copies are equally close.
fn step_target(n: usize, cur: f32, delta: isize) -> f32 {
    let step = delta % n as isize;
    let step = if step.abs() * 2 > n as isize {
        step - step.signum() * n as isize
    } else {
        step
    };
    cur + step as f32
}

/// Deterministic-enough pick for shuffle (no rand crate): time-seeded, with
/// `salt` keeping monitors picking at the same instant apart.
fn pick_other(n: usize, not: Option<usize>, salt: u64) -> usize {
    if n <= 1 {
        return 0;
    }
    let t = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos() as u64);
    let mut x = t ^ 0x9E37_79B9_7F4A_7C15 ^ salt.wrapping_mul(0xD1B5_4A32_D192_ED03);
    x ^= x >> 33;
    x = x.wrapping_mul(0xff51_afd7_ed55_8ccd);
    x ^= x >> 33;
    let mut i = (x % n as u64) as usize;
    if Some(i) == not {
        i = (i + 1) % n;
    }
    i
}

impl AppState {
    pub fn wall_fd(&self) -> Option<RawFd> {
        self.wall_loader.as_ref().map(|l| l.fd())
    }

    /// The fade painter's wake pipe.
    pub fn wall_blend_fd(&self) -> Option<RawFd> {
        self.wall_blend.as_ref().map(|b| b.fd())
    }

    /// Decoded pictures arrived from the worker.
    pub fn on_wall_readable(&mut self) {
        let Some(loader) = self.wall_loader.as_ref() else {
            return;
        };
        for done in loader.take() {
            match done {
                Done::Full {
                    path,
                    out,
                    px,
                    w,
                    h,
                } => {
                    let ready = {
                        let Some(o) = self.outs.get_mut(out).map(|o| &mut o.wall_state) else {
                            continue;
                        };
                        if o.size != (w, h) {
                            continue; // stale (the monitor changed size since)
                        }
                        if o.asked.as_ref() != Some(&path) || o.new_px.is_some() {
                            continue; // not what this output is waiting for any more
                        }
                        let n = (w as usize) * (h as usize);
                        if px.as_ref().is_some_and(|p| p.len() >= n) {
                            o.asked = None;
                            o.new_px = px;
                        }
                        // A failed decode keeps `asked` set: the picture stays
                        // pending, but a broken file is not retried every frame.
                        if o.need_old && o.old_px.as_ref().is_none_or(|p| p.len() < n) {
                            // No cached old picture at this size: cut instead.
                            o.need_old = false;
                            o.old_px = None;
                        }
                        o.new_px.is_some() && (!o.need_old || o.old_px.is_some())
                    };
                    if ready {
                        self.begin_wall_fade(out);
                    }
                }
                Done::Strip { key, px } => {
                    if px.len() == (key.1 * key.2) as usize
                        && self.launcher_look.strip_ready(key, px)
                    {
                        if let Some(o) = self.outs.get_mut(self.model.panel_out) {
                            o.overlay.change = Change::Full;
                        }
                    }
                }
                Done::Preview {
                    path,
                    out,
                    px,
                    w,
                    h,
                } => {
                    // A failed preview keeps its marker: asking again on the
                    // next step would loop app and worker over a corrupt
                    // picture, which is what `asked` prevents on the Full path.
                    // A new selection or size makes a new key.
                    let got = px.is_some();
                    if got
                        && self
                            .wall_preview_asked
                            .as_ref()
                            .is_some_and(|(o, p, pw, ph)| {
                                *o == out && *p == path && *pw == w && *ph == h
                            })
                    {
                        self.wall_preview_asked = None;
                    }
                    // A change entered while this prefetch was decoding waits
                    // on it instead of decoding the picture twice: the preview
                    // becomes the change's own picture.
                    let started = {
                        let Some(o) = self.outs.get_mut(out) else {
                            continue;
                        };
                        let p = &mut o.wall_state;
                        let waiting = p.want.as_ref() == Some(&path)
                            && p.size == (w, h)
                            && p.new_px.is_none()
                            && p.asked.as_ref() == Some(&path);
                        if waiting {
                            match px {
                                Some(px) => {
                                    p.new_px = Some(px);
                                    p.asked = None;
                                    p.new_px.is_some() && (!p.need_old || p.old_px.is_some())
                                }
                                None => false,
                            }
                        } else {
                            // Only while the picker is open on a monitor of
                            // that size: a preview is memory the picker asked
                            // for.
                            if o.wall.conf_px == Some((w, h))
                                && self.model.panel == Some(Panel::Wallpaper)
                                && self.model.panel_out == out
                            {
                                if let Some(px) = px {
                                    p.preview = Some(WallPreview { path, w, h, px });
                                }
                            }
                            false
                        }
                    };
                    if started {
                        self.begin_wall_fade(out);
                    }
                }
                Done::Thumb { path, px } => {
                    self.wall_thumbs_pending.remove(&path);
                    if let Some(px) = px {
                        if self.model.panel == Some(Panel::Wallpaper) {
                            self.wall_thumbs.insert(
                                path,
                                IconPx {
                                    w: crate::services::wallpaper::THUMB_W,
                                    h: crate::services::wallpaper::THUMB_H,
                                    px,
                                },
                            );
                            self.dirty_all();
                        }
                    }
                }
            }
        }
    }

    /// The picker's overlay is only rebuilt when marked, so anything its header
    /// shows that changes under it must call this.
    fn dirty_picker(&mut self) {
        if self.model.panel == Some(Panel::Wallpaper) {
            self.dirty_ui(self.model.panel_out);
        }
    }

    /// Set the wallpaper on one monitor (per-monitor mode) or everywhere, and
    /// remember it. Does not touch the rotation timer.
    fn apply_wallpaper(&mut self, path: PathBuf, out: Option<usize>) {
        let targets: Vec<usize> = match out.filter(|_| self.wall.per_monitor) {
            Some(i) => vec![i],
            None => (0..self.outs.len()).collect(),
        };
        if let Some(i) = out.filter(|_| self.wall.per_monitor) {
            if let Some(o) = self.outs.get(i) {
                if !o.name.is_empty() {
                    self.wall.monitors.insert(o.name.clone(), path.clone());
                }
            }
        } else {
            self.wall.current = Some(path.clone());
        }
        for i in targets {
            if let Some(o) = self.outs.get_mut(i) {
                o.wall_state.want = Some(path.clone());
            }
            self.request_wall(i);
        }
        // The header names the monitor's current picture, which a rotation or
        // an IPC change can move under the picker. The selection stays put.
        self.dirty_picker();
    }

    /// `pilo wallpaper set`, the bar/picker: remember it and restart the
    /// countdown.
    pub fn set_wallpaper(&mut self, path: PathBuf, out: Option<usize>) {
        if !path.is_file() {
            return;
        }
        self.apply_wallpaper(path, out);
        self.restart_wall_timer();
    }

    /// Next / previous wallpaper (IPC and rotation): on one monitor, or all —
    /// each stepping from its own picture when they differ.
    pub fn step_wallpaper(&mut self, dir: i32, out: Option<usize>) {
        let paths = wallpaper::list(&self.wall.dir);
        if paths.is_empty() {
            return;
        }
        let pos = |p: Option<PathBuf>| p.and_then(|c| paths.iter().position(|x| *x == c));
        let pick = |cur: Option<usize>, salt: u64| {
            if self.wall.shuffle && dir > 0 {
                pick_other(paths.len(), cur, salt)
            } else {
                match cur {
                    Some(c) => (c as i32 + dir).rem_euclid(paths.len() as i32) as usize,
                    None => 0,
                }
            }
        };
        if !self.wall.per_monitor {
            let i = pick(pos(self.wall.current.clone()), 0);
            self.apply_wallpaper(paths[i].clone(), None);
            self.restart_wall_timer();
            return;
        }
        let targets: Vec<usize> = match out {
            Some(i) => vec![i],
            None => (0..self.outs.len()).collect(),
        };
        let mut taken: Vec<usize> = Vec::new();
        let mut picks = Vec::new();
        for i in targets {
            let Some(o) = self.outs.get(i) else { continue };
            let mut k = pick(pos(self.wall.current_for(&o.name)), i as u64 + 1);
            if self.wall.shuffle && dir > 0 && paths.len() > taken.len() {
                while taken.contains(&k) {
                    k = (k + 1) % paths.len();
                }
            }
            taken.push(k);
            picks.push((i, k));
        }
        for (i, k) in picks {
            self.apply_wallpaper(paths[k].clone(), Some(i));
        }
        self.restart_wall_timer();
    }

    /// Give every monitor a picture the first time, before the timer runs.
    fn seed_wallpapers(&mut self) {
        let paths = wallpaper::list(&self.wall.dir);
        if paths.is_empty() {
            self.wall_seeded = true;
            return;
        }
        let mut seeded = false;
        if !self.wall.per_monitor {
            if self.wall.current.is_none() {
                let i = pick_other(paths.len(), None, 0);
                self.apply_wallpaper(paths[i].clone(), None);
                seeded = true;
            }
        } else {
            let mut used: Vec<usize> = Vec::new();
            for i in 0..self.outs.len() {
                let name = self.outs[i].name.clone();
                if name.is_empty() {
                    continue;
                }
                if self.wall.monitors.get(&name).is_some_and(|p| p.is_file()) {
                    continue;
                }
                let cur = paths
                    .iter()
                    .position(|x| self.wall.monitors.get(&name) == Some(x));
                let mut k = pick_other(paths.len(), cur, i as u64 + 1);
                while taken_has(&used, k) && used.len() < paths.len() {
                    k = (k + 1) % paths.len();
                }
                used.push(k);
                self.apply_wallpaper(paths[k].clone(), Some(i));
                seeded = true;
            }
        }
        self.wall_seeded = true;
        if seeded || self.wall.next_at.is_none() {
            self.restart_wall_timer();
        }
    }

    /// Pick a picture for an output that appeared after the startup seeding.
    /// Per-monitor mode remembers it for the monitor's name, so an unplug and
    /// replug gets the same picture back.
    fn pick_wallpaper_for(&mut self, i: usize) -> Option<PathBuf> {
        let paths = wallpaper::list(&self.wall.dir);
        if paths.is_empty() {
            return None;
        }
        if !self.wall.per_monitor {
            let k = pick_other(paths.len(), None, i as u64 + 1);
            self.wall.current = Some(paths[k].clone());
            self.wall.save();
            return Some(paths[k].clone());
        }
        let name = self.outs.get(i).map(|o| o.name.clone()).unwrap_or_default();
        let mut used: Vec<usize> = Vec::new();
        for p in self.wall.monitors.values() {
            if let Some(k) = paths.iter().position(|x| x == p) {
                used.push(k);
            }
        }
        let cur = paths
            .iter()
            .position(|x| self.wall.monitors.get(&name) == Some(x));
        let mut k = pick_other(paths.len(), cur, i as u64 + 1);
        while taken_has(&used, k) && used.len() < paths.len() {
            k = (k + 1) % paths.len();
        }
        let path = paths[k].clone();
        if !name.is_empty() {
            self.wall.monitors.insert(name, path.clone());
            self.wall.save();
        }
        Some(path)
    }

    /// Ask the worker for what output `i` needs (once its size is known).
    ///
    /// The picture that is already on screen is kept in memory, so a change
    /// only decodes the new one — the fade blends from `shown_px`.
    fn request_wall(&mut self, i: usize) {
        let Some((w, h)) = self.outs.get(i).and_then(|o| o.wall.conf_px) else {
            return;
        };
        let Some(want) = self.outs.get(i).and_then(|o| o.wall_state.want.clone()) else {
            return;
        };
        let Some(loader) = self.wall_loader.as_ref() else {
            return;
        };
        let held = self.wall_held(i);
        {
            let o = &mut self.outs[i].wall_state;
            o.size = (w, h);
            o.new_px = None;
            o.asked = None;
            o.need_old = o.shown.as_ref().is_some_and(|s| *s != want)
                && o.shown_px.as_ref().is_some_and(|p| p.len() >= (w * h) as usize);
            o.old_px = o.shown_px.clone().filter(|_| o.need_old);
        }
        // A visible fullscreen window hides the picture: hold the change, it is
        // applied as soon as that window leaves fullscreen (see
        // `step_wallpaper_anim`). Nothing is dropped.
        if held {
            return;
        }
        // The picture is already on screen at this size: applying it again is
        // a no-op that needs no decode, and the fill can hand the card over to
        // the pixels that are already there.
        let shown_here = self.outs[i].wall_state.shown.as_ref() == Some(&want)
            && self.outs[i]
                .wall_state
                .shown_px
                .as_ref()
                .is_some_and(|p| p.len() >= (w * h) as usize);
        if shown_here {
            let o = &mut self.outs[i].wall_state;
            o.new_px = o.shown_px.clone();
            o.need_old = false;
            o.old_px = None;
            self.begin_wall_fade(i);
            return;
        }
        // The picker already decoded exactly this picture at this size: use
        // that buffer as the change's picture instead of decoding it again,
        // and start the fade now (T30's Enter starts moving at once).
        let reused = {
            let o = &mut self.outs[i].wall_state;
            match o.preview.take() {
                Some(p) if p.path == want && (p.w, p.h) == (w, h) => {
                    o.new_px = Some(p.px);
                    true
                }
                other => {
                    o.preview = other;
                    false
                }
            }
        };
        if reused {
            self.begin_wall_fade(i);
            return;
        }
        // The same picture is being decoded for the picker right now: wait for
        // that job rather than queueing a second decode of it. The Preview
        // handler puts it in `new_px` when it lands.
        let previewing = self
            .wall_preview_asked
            .as_ref()
            .is_some_and(|(o, p, pw, ph)| *o == i && *p == want && (*pw, *ph) == (w, h));
        if previewing {
            self.outs[i].wall_state.asked = Some(want);
            return;
        }
        self.outs[i].wall_state.asked = Some(want.clone());
        loader.send(Job::Full {
            path: want,
            w,
            h,
            out: i,
        });
    }

    /// The change's picture is decoded: start its crossfade from what is on
    /// screen, or let the render cut to it when there is nothing to fade from.
    fn begin_wall_fade(&mut self, i: usize) {
        let started = {
            let o = &mut self.outs[i].wall_state;
            let ready = o.new_px.is_some() && (!o.need_old || o.old_px.is_some());
            if ready {
                let mut t = Tween::new(0.0, FADE_S);
                t.to(1.0);
                o.fade = o.need_old.then_some(t);
                o.fade_frame = None;
            }
            ready
        };
        if started {
            self.outs[i].wall.change = Change::Full;
        }
    }

    /// The picker has come to rest on a picture: decode it once on the worker
    /// at the picker's output size, so Enter grows the card at once instead of
    /// waiting for the change to fetch it (T30). The carousel still moving
    /// means no prefetch, so a run of wheel steps never decodes every stop.
    pub fn step_wall_preview(&mut self) {
        if self.model.panel != Some(Panel::Wallpaper) || self.picker_fill.is_some() {
            if self.model.panel != Some(Panel::Wallpaper) {
                self.drop_wall_preview();
            }
            return;
        }
        if self.wall_scroll.is_active() || self.wall_cards.is_active() {
            return;
        }
        let out = self.model.panel_out;
        let Some(path) = self.model.wallpapers.get(self.model.wall_sel).cloned() else {
            return;
        };
        let Some((w, h)) = self.outs.get(out).and_then(|o| o.wall.conf_px) else {
            return;
        };
        // The picture is already on screen at this size: Enter has its pixels
        // (`shown_px`) and there is nothing to prefetch.
        let shown_here = self.outs.get(out).is_some_and(|o| {
            o.wall_state.shown.as_ref() == Some(&path)
                && o.wall_state
                    .shown_px
                    .as_ref()
                    .is_some_and(|p| p.len() >= (w * h) as usize)
        });
        if shown_here {
            return;
        }
        let have = self.outs.get(out).is_some_and(|o| {
            o.wall_state
                .preview
                .as_ref()
                .is_some_and(|p| p.path == path && p.w == w && p.h == h)
        });
        let asking = self
            .wall_preview_asked
            .as_ref()
            .is_some_and(|(o, p, pw, ph)| *o == out && *p == path && *pw == w && *ph == h);
        if have || asking {
            return;
        }
        let Some(loader) = self.wall_loader.as_ref() else {
            return;
        };
        loader.send(Job::Preview {
            path: path.clone(),
            w,
            h,
            out,
        });
        self.wall_preview_asked = Some((out, path, w, h));
    }

    /// Forget the picker's prefetched picture: it is a full-size buffer the
    /// picker asked for and only the open picker uses.
    fn drop_wall_preview(&mut self) {
        self.wall_preview_asked = None;
        for o in &mut self.outs {
            o.wall_state.preview = None;
        }
    }

    /// A window covering output `i` completely: a change there is invisible.
    fn wall_held(&self, i: usize) -> bool {
        self.outs
            .get(i)
            .is_some_and(|o| o.connected && self.model.comp.fullscreen_on(&o.name))
    }

    /// Any output is held, so the shared rotation waits.
    fn wall_rotation_held(&self) -> bool {
        (0..self.outs.len()).any(|i| self.wall_held(i))
    }

    fn restart_wall_timer(&mut self) {
        let secs = self.wall.minutes.max(1) as u64 * 60;
        self.wall_next_at = self
            .wall
            .auto
            .then(|| Instant::now() + Duration::from_secs(secs));
        self.wall.next_at = self.wall.auto.then(|| unix_now() + secs);
        self.wall.save();
    }

    /// Per frame: fades, the rotation deadline, releasing the idle buffers.
    pub fn step_wallpaper_anim(&mut self, dt: f32) -> bool {
        let mut moved = false;
        let now = Instant::now();
        let mut resume: Vec<usize> = Vec::new();
        for i in 0..self.outs.len() {
            let held = self.wall_held(i);
            let out = &mut self.outs[i];
            let surf = &mut out.wall;
            let o = &mut out.wall_state;
            if let Some(t) = o.fade.as_mut() {
                moved |= t.step(dt);
            }
            // A change held by a fullscreen window resumes here, as soon as
            // the compositor says the window is gone. The picture stays in
            // `want` meanwhile, so it is not dropped.
            if !held
                && o.new_px.is_none()
                && o.blend.is_none()
                && o.want.is_some()
                && o.asked.as_ref() != o.want.as_ref()
            {
                resume.push(i);
            }
            let release = o.drop_at.is_some_and(|t| now >= t);
            if release {
                o.drop_at = None;
            }
            if release {
                match surf.buffers.as_ref() {
                    Some(b) if b.free_slot().is_some() => b.release_idle(),
                    Some(_) => o.drop_at = Some(now + Duration::from_millis(500)),
                    None => {}
                }
            }
        }
        for i in resume {
            self.request_wall(i);
        }

        if self.wall.auto && self.wall_next_at.is_none() {
            let full = self.wall.minutes.max(1) as u64 * 60;
            match self.wall.next_at {
                Some(at) if at > unix_now() && at - unix_now() <= full => {
                    let left = (at - unix_now()).max(2);
                    self.wall_next_at = Some(now + Duration::from_secs(left));
                }
                Some(at) if at <= unix_now() => {
                    self.wall_next_at = Some(now + Duration::from_secs(2));
                }
                _ => self.restart_wall_timer(),
            }
        }
        if self.wall_next_at.is_some_and(|t| now >= t) {
            if self.wall_rotation_held() {
                // The picture behind a fullscreen window is invisible, and
                // the change would cost whatever is rendering frames: hold
                // the rotation, keep looking, and rotate as soon as it can be
                // seen again.
                self.wall_next_at = Some(now + HOLD_RETRY);
            } else {
                self.step_wallpaper(1, None);
                // With no picture to step to, the deadline is still in the
                // past, which would keep the loop awake.
                if self.wall_next_at.is_some_and(|t| now >= t) {
                    self.restart_wall_timer();
                }
            }
        }
        moved
    }

    pub fn wallpaper_active(&self) -> bool {
        self.outs.iter().any(|o| {
            o.wall_state.fade.as_ref().is_some_and(|f| f.is_active())
                || o.wall_state.blend.is_some()
                || o.wall_state.drop_at.is_some()
        })
    }

    /// A fade frame the blend thread finished: attach and commit it. The frame
    /// loop does nothing else for the fade — no pixel work, no damage diffing.
    pub fn on_wall_blend(&mut self) {
        let Some(blender) = self.wall_blend.as_ref() else {
            return;
        };
        let done = blender.take();
        for d in done {
            let Some(out) = self.outs.get_mut(d.out) else {
                continue;
            };
            let current = out
                .wall_state
                .blend
                .as_ref()
                .is_some_and(|b| b.token == d.token);
            if !current {
                // The fade moved on or was cut short: hand the slot back.
                out.wall.release_raw(d.gen, d.slot);
                continue;
            }
            let landed = out.wall_state.blend.take();
            let fin = landed.as_ref().is_some_and(|b| b.final_frame);
            let shown = landed.and_then(|b| b.shown);
            match self.qh.as_ref() {
                Some(qh) => {
                    self.outs[d.out]
                        .wall
                        .commit_raw(d.gen, d.slot, qh, sid(d.out, Kind::Wall));
                }
                None => self.outs[d.out].wall.release_raw(d.gen, d.slot),
            }
            // The last frame is the picture itself: the change is over, even
            // if the commit was stale (the surface must not wedge).
            if fin {
                self.finish_wall_change(d.out, shown);
            }
        }
    }

    /// The new picture is on screen: remember it as what the monitor shows and
    /// let the idle shm pages go after a moment. `shown` is the picture the
    /// final frame painted when a blend landed; without it (a direct cut) the
    /// pending change is the new picture.
    fn finish_wall_change(&mut self, i: usize, shown: Option<(PathBuf, Arc<Vec<u32>>)>) {
        settle_wall_change(&mut self.outs[i].wall_state, shown);
        self.outs[i].wall_state.drop_at = Some(Instant::now() + REST_AFTER);
    }

    /// Output `i`'s background surface: keep it sized to the output, show the
    /// picture (or the crossfade). Called from the frame renderer.
    pub fn render_wallpapers(
        &mut self,
        shm: &WlShm,
        comp: &WlCompositor,
        qh: &QueueHandle<AppState>,
    ) {
        if !self.wall_seeded {
            self.seed_wallpapers();
        }
        let now = Instant::now();
        for i in 0..self.outs.len() {
            let Some((w, h)) = self.outs[i].wall.conf_px else {
                continue;
            };
            // First time (or the output changed size): (re)decode for it.
            if self.outs[i].wall_state.size != (w, h) {
                let name = self.outs[i].name.clone();
                let want = self.outs[i]
                    .wall_state
                    .want
                    .clone()
                    .or_else(|| self.outs[i].wall_state.shown.clone())
                    .or_else(|| self.wall.current_for(&name))
                    // A monitor that appeared after the startup seeding has
                    // no picture of its own yet: pick one now.
                    .or_else(|| self.pick_wallpaper_for(i));
                if let Some(p) = want {
                    self.outs[i].wall_state.shown = None; // no fade into a new size
                    self.outs[i].wall_state.shown_px = None;
                    self.outs[i].wall_state.want = Some(p);
                    self.request_wall(i);
                }
                self.outs[i].wall.change = Change::Nothing;
                continue;
            }

            let (new, old, tt, fading) = {
                let o = &self.outs[i].wall_state;
                let Some(new) = o.new_px.clone() else {
                    self.outs[i].wall.change = Change::Nothing;
                    continue;
                };
                let fading = o.fade.as_ref().is_some_and(|f| f.is_active());
                let t = o.fade.as_ref().map_or(1.0, |f| f.value());
                (
                    new,
                    o.old_px.clone(),
                    (t.clamp(0.0, 1.0) * 256.0) as u32,
                    fading,
                )
            };
            let n = (w * h) as usize;
            if new.len() < n {
                self.outs[i].wall.change = Change::Nothing;
                continue;
            }
            if fading {
                self.step_wall_fade(i, shm, comp, qh, &new, old.as_ref(), tt, false, now);
                continue;
            }
            // Not fading any more: show the picture itself. A frame still
            // being painted must land first, or its slot would stay reserved.
            if self.outs[i].wall_state.blend.is_some() {
                // Keep the loop ticking so a frame that never lands (a busy
                // compositor) cannot leave the change half done.
                self.outs[i].wall.change = Change::Full;
                continue;
            }
            if self.outs[i].wall_state.fade.is_some() {
                // The fade's last frame is a plain copy of the new picture —
                // painted on the blend thread too, so the frame loop only
                // commits it and the change is finished when it lands.
                self.step_wall_fade(i, shm, comp, qh, &new, Some(&new), 256, true, now);
                continue;
            }
            let committed = self.outs[i].wall.present(
                shm,
                comp,
                qh,
                sid(i, Kind::Wall),
                vec![],
                None,
                |b, _clip| {
                    b.px[..n].copy_from_slice(&new[..n]);
                },
            );
            if committed {
                self.finish_wall_change(i, None);
            }
        }
    }

    /// One fade frame: reserve a slot, hand the two pictures and the opacity
    /// to the blend thread, and let `on_wall_blend` commit it when it lands.
    #[allow(clippy::too_many_arguments)]
    fn step_wall_fade(
        &mut self,
        i: usize,
        shm: &WlShm,
        comp: &WlCompositor,
        qh: &QueueHandle<AppState>,
        new: &Arc<Vec<u32>>,
        old: Option<&Arc<Vec<u32>>>,
        t: u32,
        last: bool,
        now: Instant,
    ) {
        let o = &self.outs[i].wall_state;
        // One frame in flight at a time, and at most 30 a second: every frame
        // is a full-output memory pass, so more of them buys nothing.
        if o.blend.is_some()
            || (!last && o.fade_frame.is_some_and(|f| now.duration_since(f) < FADE_FRAME))
        {
            return;
        }

        let Some(old) = old else {
            // Nothing to fade from (no cached picture): cut straight to it.
            if let Some(f) = self.outs[i].wall_state.fade.as_mut() {
                f.set(1.0);
            }
            return;
        };
        // Without a blend thread the frame can never land: show the picture
        // directly instead of leaving the change half done.
        if self.wall_blend.is_none() {
            self.cut_to_wall(i, shm, comp, qh, new);
            return;
        }
        let Some(r) = self.outs[i]
            .wall
            .begin_raw(shm, comp, qh, sid(i, Kind::Wall))
        else {
            // Both buffers are still with the compositor: leave the wall
            // marked dirty so the loop comes back for this frame.
            self.outs[i].wall.change = Change::Full;
            return;
        };
        self.wall_blend_token += 1;
        let token = self.wall_blend_token;
        let shown = if last {
            self.outs[i]
                .wall_state
                .want
                .clone()
                .map(|p| (p, new.clone()))
        } else {
            None
        };
        let job = crate::services::wallpaper::BlendJob {
            out: i,
            token,
            gen: r.gen,
            slot: r.slot,
            mem: r.mem,
            off_px: r.off_px,
            w: r.w,
            h: r.h,
            old: old.clone(),
            new: new.clone(),
            t,
        };
        let sent = self.wall_blend.as_ref().is_some_and(|b| b.send(job));
        if !sent {
            // The thread died: free the slot and show the picture directly.
            self.outs[i].wall.release_raw(r.gen, r.slot);
            self.cut_to_wall(i, shm, comp, qh, new);
            return;
        }
        self.outs[i].wall_state.blend = Some(BlendInFlight {
            token,
            slot: r.slot,
            gen: r.gen,
            final_frame: last,
            shown,
        });
        self.outs[i].wall_state.fade_frame = Some(now);
    }

    /// Show `new` without a blend: the fallback when the blend thread is
    /// missing or gone, so a change can never wedge half done.
    fn cut_to_wall(
        &mut self,
        i: usize,
        shm: &WlShm,
        comp: &WlCompositor,
        qh: &QueueHandle<AppState>,
        new: &Arc<Vec<u32>>,
    ) {
        let Some((w, h)) = self.outs[i].wall.conf_px else {
            return;
        };
        let n = (w * h) as usize;
        if new.len() < n {
            return;
        }
        let committed = self.outs[i].wall.present(
            shm,
            comp,
            qh,
            sid(i, Kind::Wall),
            vec![],
            None,
            |b, _clip| b.px[..n].copy_from_slice(&new[..n]),
        );
        if committed {
            self.finish_wall_change(i, None);
        } else {
            // No free slot yet: leave the wall dirty so the loop retries.
            self.outs[i].wall.change = Change::Full;
        }
    }

    /// The output the compositor has focused (not the one under the
    /// pointer, which may be on another screen while running IPC).
    fn focused_out(&self) -> usize {
        self.model
            .comp
            .focused_monitor
            .as_ref()
            .and_then(|n| self.outs.iter().position(|o| &o.name == n))
            .unwrap_or(0)
    }

    /// The wallpaper picker: list the folder, select what the focused
    /// monitor shows, and open the panel.
    pub fn open_wallpaper_picker(&mut self) -> Result<(), String> {
        // The apply sequence is finishing the picker itself: it cannot be
        // reopened on top of it.
        if self.picker_fill.is_some() {
            return Ok(());
        }
        // A toggle that lands while the picker is still fading out reopens it
        // where it is: the takeover is held until the fade's last frame, so
        // the monitor is still the picker's — nothing is captured again and
        // the card never shrinks to nothing and back.
        if self.model.panel == Some(Panel::Wallpaper) && self.panel_closing {
            self.reopen_wallpaper_picker();
            return Ok(());
        }
        let paths = wallpaper::list(&self.wall.dir);
        if paths.is_empty() {
            return Err(format!(
                "error: no wallpapers in {}",
                self.wall.dir.display()
            ));
        }
        let out = self.focused_out();
        let name = self
            .outs
            .get(out)
            .map(|o| o.name.clone())
            .unwrap_or_default();
        let current = self.wall.current_for(&name);
        self.model.wallpapers = paths;
        self.model.wall_sel = current
            .and_then(|c| self.model.wallpapers.iter().position(|p| *p == c))
            .unwrap_or(0);
        self.wall_scroll.set(self.model.wall_sel as f32);
        // The cards start on today's static look: the picker's first frame
        // must be the unchanged one.
        let (sw, sh) = self
            .outs
            .get(out)
            .map(|o| (o.screen_w, o.screen_h))
            .unwrap_or((0, 0));
        self.wall_cards.snap(
            &crate::panels::wallpaper::layout(sw, sh),
            self.wall_scroll.value(),
        );
        if self.model.panel != Some(Panel::Wallpaper) {
            // A prefetched picture belongs to the previous picker session.
            self.drop_wall_preview();
            // The picker takes the monitor: its own special workspace over an
            // empty named one behind it, and this output's bar away — only
            // this one, since the other monitors keep their bars. All of it is
            // put back by `leave_picker_screen` when the picker closes.
            let bar_hidden = self.hidden;
            self.picker_screen.capture(&name, bar_hidden);
            self.toggle_panel(Panel::Wallpaper, out, None);
            // `toggle_panel` always reveals the global bar. A bar that was
            // auto-hidden when the picker opened is put back straight away:
            // otherwise every other monitor's bar slides in, and the picker's
            // own would slide half in under its own away slide.
            if bar_hidden && self.picker_screen.is_held() {
                self.hidden = true;
                self.slide.set(1.0);
                self.flare.set(0.0);
                self.hide_at = None;
            }
            if self.picker_screen.is_held() {
                if let Some(o) = self.outs.get_mut(out) {
                    o.picker_away.to(1.0);
                    o.bar.change = Change::Full;
                }
                self.apply_zones();
            }
        }
        self.request_wall_thumbs();
        Ok(())
    }

    /// Turn the closing fade back where it is, for a toggle that lands while
    /// the picker is still fading out. The takeover never left (it is released
    /// at the fade's last frame), so the monitor and the bar stay exactly as
    /// the open left them; only the fade and the keyboard come back.
    fn reopen_wallpaper_picker(&mut self) {
        self.panel_closing = false;
        self.hide_after_panel = false;
        self.panel_t.set_ease(Ease::OutCubic);
        self.panel_t
            .set_duration(config::motion_scale() * config::DUR_GLIDE);
        self.panel_t.to(1.0);
        // A close takes the keyboard away from the overlay for the fade; the
        // picker is the panel again, so it takes it back (Escape, the arrows
        // and the wheel are the picker's).
        for (i, out) in self.outs.iter().enumerate() {
            if let Some(layer) = &out.overlay.layer {
                layer.set_keyboard_interactivity(if i == self.model.panel_out {
                    KeyboardInteractivity::Exclusive
                } else {
                    KeyboardInteractivity::None
                });
            }
            if let Some(s) = &out.overlay.surface {
                s.commit();
            }
        }
        // The close dropped the thumbnails; the cards need them back before
        // the panel is at full size again.
        self.request_wall_thumbs();
        self.dirty_all();
    }

    /// Ask for thumbnails around the selection (the picker only keeps a
    /// window of them in memory; the rest live in the disk cache).
    pub fn request_wall_thumbs(&mut self) {
        let Some(loader) = self.wall_loader.as_ref() else {
            return;
        };
        let n = self.model.wallpapers.len();
        if n == 0 {
            return;
        }
        let base = self.wall_scroll.target().round() as isize;
        let mut batch = Vec::new();
        for j in -4..=5 {
            let i = (base + j).rem_euclid(n as isize) as usize;
            let p = &self.model.wallpapers[i];
            if self.wall_thumbs.contains_key(p) || self.wall_thumbs_pending.contains(p) {
                continue;
            }
            self.wall_thumbs_pending.insert(p.clone());
            batch.push(p.clone());
        }
        if !batch.is_empty() {
            loader.send(Job::Thumbs(batch));
        }
    }

    pub fn wall_nav(&mut self, delta: isize) {
        // The apply sequence is not interrupted by the picker's own wheel: the
        // card is already growing into the chosen picture.
        if self.picker_fill.is_some() {
            return;
        }
        let n = self.model.wallpapers.len();
        if n == 0 {
            return;
        }
        let target = step_target(n, self.wall_scroll.target(), delta);
        self.wall_select_copy((target as isize).rem_euclid(n as isize) as usize, target);
    }

    /// Select `i` and ease the carousel toward it.
    pub fn wall_select(&mut self, i: usize) {
        let n = self.model.wallpapers.len();
        if n == 0 {
            return;
        }
        let i = i.min(n - 1);
        // The carousel wraps: aim for the copy of this index nearest the
        // current position, so stepping from the first picture to the last
        // slides one place left instead of across the whole folder.
        let target = wrap_target(i, n, self.wall_scroll.target());
        self.wall_select_copy(i, target);
    }

    pub(super) fn wall_select_copy(&mut self, i: usize, target: f32) {
        if i == self.model.wall_sel && (self.wall_scroll.target() - target).abs() < 0.01 {
            return;
        }
        self.model.wall_sel = i;
        if config::motion_on() {
            // The camera keeps the speed it already has, so a step pressed
            // mid-settle carries on instead of restarting from rest.
            self.wall_scroll.to(target);
        } else {
            self.wall_scroll.set(target);
        }
        self.request_wall_thumbs();
        self.dirty_all();
    }

    pub fn wall_apply_selected(&mut self, index: isize) {
        if self.picker_fill.is_some() {
            return;
        }
        let Some(path) = self.model.wallpapers.get(self.model.wall_sel).cloned() else {
            return;
        };
        let out = self.model.panel_out;
        // Commit the change first: the layer decodes and fades to the picture
        // while the card grows into it, so the pixels under the card are the
        // card's own by the time it is full screen.
        self.set_wallpaper(path.clone(), Some(out));
        self.start_picker_fill(out, path, index);
        self.dirty_all();
    }

    /// A `pilo wallpaper next|set` that lands on the picker's own output fills
    /// the screen like Enter does; the picture that was applied is the card
    /// that grows, so the selection follows it.
    fn picker_fill_from_cmd(&mut self, out: usize) {
        if self.picker_fill.is_some() {
            return;
        }
        if self.model.panel != Some(Panel::Wallpaper) || self.model.panel_out != out {
            return;
        }
        let Some(path) = self.outs.get(out).and_then(|o| o.wall_state.want.clone()) else {
            return;
        };
        self.start_picker_fill(out, path, self.wall_scroll.target() as isize);
    }

    pub fn wall_auto_toggle(&mut self) {
        self.wall.auto = !self.wall.auto;
        self.restart_wall_timer();
        self.dirty_all();
    }

    pub fn wall_shuffle_toggle(&mut self) {
        self.wall.shuffle = !self.wall.shuffle;
        self.wall.save();
        self.dirty_all();
    }

    pub fn wall_interval_next(&mut self) {
        let i = INTERVALS
            .iter()
            .position(|m| *m == self.wall.minutes)
            .unwrap_or(2);
        self.wall.minutes = INTERVALS[(i + 1) % INTERVALS.len()];
        self.restart_wall_timer();
        self.dirty_all();
    }

    /// `pilo wallpaper …`.
    pub fn wallpaper_cmd(&mut self, args: &[&str]) -> Result<String, String> {
        let action = args.first().copied().unwrap_or("status");
        let focused = self.focused_out();
        match action {
            "next" => {
                self.step_wallpaper(1, Some(focused));
                self.picker_fill_from_cmd(focused);
            }
            "prev" => {
                self.step_wallpaper(-1, Some(focused));
                self.picker_fill_from_cmd(focused);
            }
            "set" => {
                if args.len() < 2 {
                    return Err("error: wallpaper set <path>".into());
                }
                let raw = args[1..].join(" ");
                let raw = raw.trim();
                let expanded = if let Some(rest) = raw.strip_prefix("~/") {
                    PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(rest)
                } else {
                    PathBuf::from(raw)
                };
                if !expanded.is_file() {
                    return Err(format!("error: no such file: {}", expanded.display()));
                }
                self.set_wallpaper(expanded, Some(focused));
                self.picker_fill_from_cmd(focused);
            }
            "auto" => {
                let was = self.wall.auto;
                match args.get(1).copied() {
                    Some("on") => self.wall.auto = true,
                    Some("off") => self.wall.auto = false,
                    Some("") | None => self.wall.auto = !self.wall.auto,
                    Some(other) => return Err(format!("error: auto on|off, not {other}")),
                }
                self.restart_wall_timer();
                if self.wall.auto != was {
                    self.dirty_picker();
                }
            }
            "interval" => {
                let Some(minutes) = args.get(1).and_then(|m| m.parse::<u32>().ok()) else {
                    return Err("error: wallpaper interval <1|3|5|15|30>".into());
                };
                if !INTERVALS.contains(&minutes) {
                    return Err("error: wallpaper interval <1|3|5|15|30>".into());
                }
                let changed = self.wall.minutes != minutes;
                self.wall.minutes = minutes;
                self.restart_wall_timer();
                if changed {
                    self.dirty_picker();
                }
            }
            "dir" => {
                if args.len() < 2 {
                    return Err("error: wallpaper dir <folder>".into());
                }
                let raw = args[1..].join(" ");
                let expanded = if let Some(rest) = raw.trim().strip_prefix("~/") {
                    PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(rest)
                } else {
                    PathBuf::from(raw)
                };
                if !expanded.is_dir() {
                    return Err(format!("error: not a folder: {}", expanded.display()));
                }
                self.wall.dir = expanded;
                self.wall.monitors.clear();
                self.wall.current = None;
                self.wall_seeded = false;
                self.drop_wall_preview();
                self.wall.save();
                for i in 0..self.outs.len() {
                    self.outs[i].wall_state.want = None;
                    self.outs[i].wall_state.shown = None;
                    self.outs[i].wall_state.size = (0, 0);
                    self.outs[i].wall.change = Change::Full;
                }
            }
            "picker" => {
                self.open_wallpaper_picker()?;
                return Ok("ok".into());
            }
            "status" => {}
            other => {
                return Err(format!(
                    "error: wallpaper next|prev|set|auto|interval|dir|status, not {other}"
                ))
            }
        }
        Ok(self
            .wall
            .current_for(
                &self
                    .outs
                    .get(self.focused_output())
                    .map(|o| o.name.clone())
                    .unwrap_or_default(),
            )
            .map(|p| p.display().to_string())
            .unwrap_or_default())
    }

    pub fn wallpaper_status(&self) -> String {
        serde_json::json!({
            "dir": self.wall.dir,
            "current": self.wall.current,
            "auto": self.wall.auto,
            "minutes": self.wall.minutes,
            "shuffle": self.wall.shuffle,
            "per_monitor": self.wall.per_monitor,
            "monitors": self.wall.monitors,
            "next_at": self.wall.next_at,
        })
        .to_string()
    }
}

fn taken_has(v: &[usize], k: usize) -> bool {
    v.contains(&k)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fade_lerps_opaque_pixels() {
        use crate::services::wallpaper::lerp_px;
        assert_eq!(lerp_px(0xFF000000, 0xFFFFFFFF, 0), 0xFF000000);
        assert_eq!(lerp_px(0xFF000000, 0xFFFFFFFF, 256), 0xFFFFFFFF);
        let mid = lerp_px(0xFF000000, 0xFFFFFFFF, 128);
        assert!(((mid >> 16) & 255).abs_diff(128) <= 1 && (mid >> 24) == 255);
    }

    #[test]
    fn the_carousel_wraps_to_the_nearest_copy() {
        // On the first of ten: the last is one place to the left.
        assert_eq!(wrap_target(9, 10, 0.0), -1.0);
        assert_eq!(wrap_target(1, 10, 0.0), 1.0);
        // On the last: the first is one place to the right.
        assert_eq!(wrap_target(0, 10, 9.0), 10.0);
        // Mid-run the target it already has decides, not the settled one, so
        // a second step keeps travelling the same way round the ring.
        assert_eq!(wrap_target(9, 10, -3.0), -1.0);
        assert_eq!(wrap_target(0, 10, 12.0), 10.0);
        // And a plain move inside the ring stays where it is.
        assert_eq!(wrap_target(4, 10, 2.0), 4.0);
        assert_eq!(wrap_target(1, 1, 0.0), 0.0);
        for n in 2..=7 {
            for dir in [-1, 1] {
                let next = step_target(n, 0.0, dir);
                assert_eq!(next, dir as f32);
                assert_eq!(step_target(n, next, -dir), 0.0);
            }
        }
        assert_eq!(step_target(1, 0.0, 1), 0.0);
    }

    #[test]
    fn shuffle_never_repeats_the_current_one() {
        for _ in 0..50 {
            assert_ne!(pick_other(5, Some(2), 0), 2);
            assert_ne!(pick_other(5, Some(2), 7), 2);
        }
        assert_eq!(pick_other(1, Some(0), 3), 0);
    }

    #[test]
    fn each_monitor_falls_back_to_the_shared_one() {
        let mut w = WallSettings {
            current: Some("/w/a.jpg".into()),
            per_monitor: false,
            ..Default::default()
        };
        w.monitors.insert("OUT-A".into(), "/w/b.jpg".into());
        assert_eq!(w.current_for("OUT-A"), Some("/w/a.jpg".into()));
        w.per_monitor = true;
        assert_eq!(w.current_for("OUT-A"), Some("/w/b.jpg".into()));
        assert_eq!(w.current_for("OUT-B"), Some("/w/a.jpg".into()));
    }

    #[test]
    fn a_change_during_the_final_frame_keeps_the_picture_on_screen() {
        let old = Arc::new(vec![0xFFAA0000u32; 4]);
        let stale = Arc::new(vec![0xFF00CC00u32; 4]);
        let painted = Arc::new(vec![0xFF00BB00u32; 4]);
        let mut o = WallOut {
            shown: Some("old.jpg".into()),
            shown_px: Some(old),
            want: Some("next.jpg".into()),
            need_old: true,
            old_px: Some(stale),
            ..Default::default()
        };
        // The frame lands painting "painted.jpg", not the newer want.
        settle_wall_change(&mut o, Some(("painted.jpg".into(), painted.clone())));
        assert_eq!(o.shown, Some(PathBuf::from("painted.jpg")));
        assert_eq!(
            o.shown_px.as_deref(),
            Some(&*painted),
            "the pixels on screen are kept for the next fade"
        );
        assert_eq!(
            o.old_px.as_deref(),
            Some(&*painted),
            "the next fade starts from the picture that landed"
        );
        assert_eq!(
            o.want,
            Some(PathBuf::from("next.jpg")),
            "the newer change stays pending"
        );
    }

    #[test]
    fn the_final_frame_settles_the_change_it_painted() {
        let px = Arc::new(vec![0xFF112233u32; 4]);
        let mut o = WallOut {
            shown: Some("old.jpg".into()),
            want: Some("new.jpg".into()),
            new_px: Some(px.clone()),
            fade: Some(Tween::new(0.0, 1.0)),
            need_old: true,
            ..Default::default()
        };
        settle_wall_change(&mut o, Some(("new.jpg".into(), px.clone())));
        assert_eq!(o.shown, Some(PathBuf::from("new.jpg")));
        assert_eq!(o.shown_px.as_deref(), Some(&*px));
        assert!(o.want.is_none());
        assert!(o.new_px.is_none());
        assert!(o.fade.is_none());
    }
}
