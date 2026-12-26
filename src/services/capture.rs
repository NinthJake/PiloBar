//! Live output capture for the workspace overview, through
//! `wlr-screencopy-unstable-v1` into `wl_shm`.
//!
//! The compositor is asked for a copy only while the workspace panel is open
//! ([`start`] … [`stop`]): one request in flight per output, the next one sent
//! no sooner than [`MIN_INTERVAL`] after the last was sent, so a 240 Hz screen
//! is still copied at most ~30 times a second. A request is answered when the
//! compositor next draws that output. A copy that shows the same pixels as
//! the frame on screen is not published, so the service does not feed itself:
//! a redraw would make the compositor draw and answer the next request. An
//! output at rest is compared once per real change and then waits on the
//! compositor: no timer, no redraw.
//!
//! Everything runs on the frame thread: the protocol events are dispatched
//! there and [`Capture::sync`] is called from `AppState::step`, so a frame
//! that lands marks its overlay dirty in the same loop pass. The view reads
//! [`frame`], [`revision`] and [`preview`] and never blocks.
//!
//! A window's picture is cropped out of the output by its rectangle (logical
//! units, scaled to the output's pixels) and box-filtered to its size in the
//! tile: every source pixel counts with its exact covered area, in fixed
//! point, the inner sums in AVX2. The result is cached per window rectangle
//! and output frame, so nothing is rescaled twice for one frame, and a
//! captured frame itself allocates nothing: its slot is reused.
//!
//! This Hyprland (0.57) reports the whole output as damaged on every copy, so
//! the damage the protocol carries cannot save work here. It is honoured
//! anyway (a compositor that sends less gets less copied, a frame with no
//! damage at all is not published), and what saves the work on this one is
//! that no copy is answered while nothing on the output moves.

use std::os::fd::{AsFd, AsRawFd, FromRawFd, OwnedFd};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use memmap2::MmapMut;
use wayland_client::protocol::wl_buffer::WlBuffer;
use wayland_client::protocol::wl_registry::WlRegistry;
use wayland_client::protocol::wl_shm::{Format, WlShm};
use wayland_client::protocol::wl_shm_pool::WlShmPool;
use wayland_client::{Dispatch, Proxy, QueueHandle, WEnum};
use wayland_protocols_wlr::screencopy::v1::client::zwlr_screencopy_frame_v1::{
    self, ZwlrScreencopyFrameV1,
};
use wayland_protocols_wlr::screencopy::v1::client::zwlr_screencopy_manager_v1::{
    self, ZwlrScreencopyManagerV1,
};

use crate::app::{Change, AppState};
use crate::app::surface::Out;
use crate::wl::shm::BufKey;
use crate::model::IconPx;
use crate::services::compositor::{Client, CompState};

/// At most this often per output, whatever the compositor's frame rate.
pub const MIN_INTERVAL: Duration = Duration::from_millis(33);

/// More damage rectangles in one frame than this mean the whole output.
const MAX_DAMAGE: usize = 64;

const ALPHA: u32 = 0xFF00_0000;

/// One output's pixels, as the compositor copied them: `w`×`h` opaque
/// premultiplied ARGB (0xAARRGGBB) in physical pixels, rows top to bottom.
pub struct Frame {
    pub w: u32,
    pub h: u32,
    pub px: Vec<u32>,
}

/// What cropping and filtering need to know about an output.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct OutInfo {
    /// The monitor's origin in logical layout units (`hyprctl monitors`).
    x: i32,
    y: i32,
    scale: f32,
    /// The pixel size the view draws a whole-output tile at ([`set_tile`]).
    tile: Option<(u32, u32)>,
}

struct Shared {
    on: bool,
    info: Vec<OutInfo>,
    /// Per output, newest last. A slot the view still holds is never written
    /// into; a second one is made only while the first is.
    frames: Vec<Vec<Arc<Frame>>>,
    /// Per output: how many frames have landed.
    rev: Vec<u64>,
    /// The frame each output's preview cache was built at.
    cache_rev: Vec<u64>,
    /// The output whose one copy is taken before the overview is shown and
    /// then kept as it is while the overview is open.
    freeze: Option<usize>,
    frozen: Vec<bool>,
    /// Per output, by window rectangle and address: the output pixels it was
    /// cropped from, and the tile (none when the window is off this output).
    previews: Vec<Vec<(([i32; 4], String), (Option<(u32, u32, u32, u32)>, Option<IconPx>))>>,
}

impl Shared {
    /// Whether `out` is a frozen output whose copy is in flight or has
    /// landed: it is never asked for another.
    fn still(&self, out: usize, in_flight: bool) -> bool {
        self.freeze == Some(out)
            && (in_flight || self.frozen.get(out).copied().unwrap_or(false))
    }
}

static REVISION: AtomicU64 = AtomicU64::new(0);

fn shared() -> &'static Mutex<Shared> {
    static S: OnceLock<Mutex<Shared>> = OnceLock::new();
    S.get_or_init(|| {
        Mutex::new(Shared {
            on: false,
            freeze: None,
            frozen: Vec::new(),
            info: Vec::new(),
            frames: Vec::new(),
            rev: Vec::new(),
            cache_rev: Vec::new(),
            previews: Vec::new(),
        })
    })
}

/// Make room for `n` outputs. Slots are stable, like the app's. `n` is
/// sometimes only one slot's count (`freeze(out)` and `set_tile(out, _)` grow
/// to `out + 1`): those slots are already there, and growing to a smaller
/// count must never drop the slots above it (their tile size, frames, revision
/// and preview cache).
fn grow(s: &mut Shared, n: usize) {
    if s.info.len() < n {
        s.info.resize(n, OutInfo::default());
    }
    if s.frames.len() < n {
        s.frames.resize_with(n, Vec::new);
    }
    if s.rev.len() < n {
        s.rev.resize(n, 0);
    }
    if s.cache_rev.len() < n {
        s.cache_rev.resize(n, u64::MAX);
    }
    if s.previews.len() < n {
        s.previews.resize_with(n, Vec::new);
    }
    if s.frozen.len() < n {
        s.frozen.resize(n, false);
    }
}

/// Whether a start was asked for and not yet stopped.
pub fn is_on() -> bool {
    shared().lock().unwrap().on
}

/// Copy `out` once, now, and then not again until [`unfreeze`]: the picture
/// taken before the overview is shown stays while the overview covers the
/// screen. Call it right after [`start`], before the frame thread's next
/// `AppState::step`.
pub fn freeze(out: usize) {
    let mut s = shared().lock().unwrap();
    grow(&mut s, out + 1);
    s.freeze = Some(out);
    s.frozen[out] = false;
}

/// Copy every output live again.
pub fn unfreeze() {
    clear_freeze(&mut shared().lock().unwrap());
}

fn clear_freeze(s: &mut Shared) {
    s.freeze = None;
    for f in &mut s.frozen {
        *f = false;
    }
}

/// Whether `out` is the frozen output and its copy has landed: what it shows
/// is not live.
pub fn is_frozen(out: usize) -> bool {
    frozen_ready(out)
}

fn frozen_ready(out: usize) -> bool {
    let s = shared().lock().unwrap();
    s.freeze == Some(out) && s.frozen.get(out).copied().unwrap_or(false)
}

/// Changes whenever a new frame lands on any output.
pub fn revision() -> u64 {
    REVISION.load(Ordering::Relaxed)
}

/// Begin copying every connected output. The requests go out on the frame
/// thread's next `AppState::step`.
pub fn start() {
    shared().lock().unwrap().on = true;
}

/// Stop copying. The shared memory and the frames are released on the frame
/// thread's next `AppState::step`.
pub fn stop() {
    let mut s = shared().lock().unwrap();
    if !s.on {
        return;
    }
    s.on = false;
    for f in &mut s.frames {
        f.clear();
    }
    clear_freeze(&mut s);
    for c in &mut s.cache_rev {
        *c = u64::MAX;
    }
    for p in &mut s.previews {
        p.clear();
    }
}

/// The pixel size the view draws a whole-output tile of `out` at. A window's
/// preview is filtered to its share of it.
pub fn set_tile(out: usize, tile: (u32, u32)) {
    let mut s = shared().lock().unwrap();
    grow(&mut s, out + 1);
    if s.info[out].tile != Some(tile) {
        s.info[out].tile = Some(tile);
        s.cache_rev[out] = u64::MAX;
        s.previews[out].clear();
    }
}

/// The newest frame of `out`, if one has landed since [`start`].
pub fn frame(out: usize) -> Option<Arc<Frame>> {
    let s = shared().lock().unwrap();
    s.frames.get(out)?.last().cloned()
}

/// The window's picture from the newest frame of `out`: cropped by its
/// rectangle at the output scale, box-filtered to its size in the tile, and
/// cached until the window's pixels change in a new frame, its rectangle
/// changes or the tile is resized. `None` while nothing was captured, before [`set_tile`], or when
/// no part of the window is on that output.
pub fn preview(out: usize, win: &Client) -> Option<IconPx> {
    let mut s = shared().lock().unwrap();
    if !s.on || out >= s.frames.len() {
        return None;
    }
    let rect = [win.x, win.y, win.w, win.h];
    // A short list, searched without building a key: a lookup allocates
    // nothing.
    if s.cache_rev[out] == s.rev[out] {
        if let Some((_, (_, p))) = s.previews[out].iter().find(|((r, a), _)| *r == rect && a == &win.address) {
            return p.clone();
        }
    }
    let key = (rect, win.address.clone());
    let info = s.info[out];
    let frame = s.frames[out].last();
    let cut = frame.and_then(|f| crop(rect, (info.x, info.y, info.scale), (f.w, f.h)));
    let made = (|| {
        let tile = info.tile?;
        let frame = frame?;
        let (x0, y0, cw, ch) = cut?;
        let (dw, dh) = tile_size((x0, y0, cw, ch), tile, (frame.w, frame.h))?;
        let mut px = vec![0u32; (dw * dh) as usize];
        box_scale(&frame.px, frame.w, x0, y0, cw, ch, dw, dh, &mut px);
        Some(IconPx {
            w: dw,
            h: dh,
            px: Arc::new(px),
        })
    })();
    let list = &mut s.previews[out];
    if let Some(i) = list.iter().position(|(k, _)| *k == key) {
        list.remove(i);
    }
    list.push((key, (cut, made.clone())));
    made
}

/// A window's logical rectangle (global layout units) as pixels of the
/// output whose monitor sits at `(mx, my)` in the layout and is drawn at
/// scale `s`: its rectangle in output pixels, clipped to the `fw`×`fh` frame.
/// `None` when no part of it is on this output.
pub fn crop(
    win: [i32; 4],
    mon: (i32, i32, f32),
    (fw, fh): (u32, u32),
) -> Option<(u32, u32, u32, u32)> {
    let (mx, my, s) = (mon.0 as f32, mon.1 as f32, mon.2);
    if !(s > 0.0) || win[2] <= 0 || win[3] <= 0 {
        return None;
    }
    // Rounded outwards: a window edge that falls between pixels keeps both.
    let l = ((win[0] as f32 - mx) * s).floor() as i64;
    let t = ((win[1] as f32 - my) * s).floor() as i64;
    let r = ((win[0] as f32 - mx + win[2] as f32) * s).ceil() as i64;
    let b = ((win[1] as f32 - my + win[3] as f32) * s).ceil() as i64;
    let (l, t) = (l.max(0), t.max(0));
    let (r, b) = (r.min(fw as i64), b.min(fh as i64));
    if r <= l || b <= t {
        return None;
    }
    Some((l as u32, t as u32, (r - l) as u32, (b - t) as u32))
}

/// The preview's pixel size: the crop's share of the tile, rounded, never
/// more pixels than the source has and never less than one.
pub fn tile_size(
    crop: (u32, u32, u32, u32),
    tile: (u32, u32),
    frame: (u32, u32),
) -> Option<(u32, u32)> {
    let (cw, ch) = (crop.2, crop.3);
    if frame.0 == 0 || frame.1 == 0 || cw == 0 || ch == 0 || tile.0 == 0 || tile.1 == 0 {
        return None;
    }
    let w = ((cw as u64 * tile.0 as u64 + frame.0 as u64 / 2) / frame.0 as u64).clamp(1, cw as u64);
    let h = ((ch as u64 * tile.1 as u64 + frame.1 as u64 / 2) / frame.1 as u64).clamp(1, ch as u64);
    Some((w as u32, h as u32))
}

// ----------------------------------------------------------------- filter --

/// The taps of one destination pixel on one axis: destination `i` of `n`
/// covers the source range `[i*c/n, (i+1)*c/n)` of `c` pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Tap {
    /// The pixels fully under it: `[lo, hi)`.
    lo: u32,
    hi: u32,
    /// A partly covered pixel at the start and at the end: index and weight
    /// in 1/65536.
    p0: Option<(u32, u32)>,
    p1: Option<(u32, u32)>,
}

fn taps(n: u32, c: u32) -> Vec<Tap> {
    (0..n)
        .map(|i| {
            let a = i as u64 * c as u64;
            let b = a + c as u64;
            let (x0, ra) = (a / n as u64, a % n as u64);
            let (x1, rb) = (b / n as u64, b % n as u64);
            let part = |rem: u64| (rem * 65536 / n as u64) as u32;
            Tap {
                lo: x0 as u32 + (ra != 0) as u32,
                hi: x1.min(c as u64) as u32,
                p0: (ra != 0).then_some((x0 as u32, 65536 - part(ra))),
                p1: (rb != 0 && x1 < c as u64).then_some((x1 as u32, part(rb))),
            }
        })
        .collect()
}

/// Box filter: the `cw`×`ch` pixels of `src` at (`x0`, `y0`) — `src` is `sw`
/// pixels wide — averaged into `dw`×`dh` pixels of `dst`; each destination
/// pixel is the area-weighted mean of the source pixels under it, rounded to
/// nearest. It never scales up (`dw` and `dh` are capped at `cw` and `ch`).
/// The result is opaque premultiplied ARGB.
///
/// Two passes, so no source pixel is visited once per destination pixel.
/// Down first: every destination row sums its source rows into one row of
/// per-channel sums (`sum_rows`); across then: every destination pixel sums
/// its part of that row (`sum_cols`). A pixel of the intermediate row is a
/// channel value times the rows under it, in 2^k units (a partly covered row
/// keeps its 16.16 share); a sum across is in 2^(k+16) units of source area.
pub fn box_scale(
    src: &[u32],
    sw: u32,
    x0: u32,
    y0: u32,
    cw: u32,
    ch: u32,
    dw: u32,
    dh: u32,
    dst: &mut [u32],
) {
    if sw == 0
        || cw == 0
        || ch == 0
        || dw == 0
        || dh == 0
        || x0 + cw > sw
        || dst.len() < (dw as usize * dh as usize)
        || (y0 + ch) as usize * sw as usize > src.len()
    {
        return;
    }
    let (dw, dh) = (dw.min(cw), dh.min(ch));
    // A sum is the value times its pixel's source area, in 2^(k+16) units. The
    // mean is it times `dw*dh/(cw*ch)` (each destination pixel's share of the
    // source), rounded to nearest, in 128 bits: a whole output into one
    // pixel overflows 64. A sum is in 2^(k+16) units of a source pixel.
    let share = dw as u128 * dh as u128;
    let xt = taps(dw, cw);
    let yt = taps(dh, ch);
    // The most source rows any destination row sums (its whole rows and up
    // to two part-covered ones).
    let rows = yt.iter().map(|t| t.hi - t.lo + 2).max().unwrap_or(2);
    let mut k = 16u32;
    while ((rows as u64 * 255) << k) >= 1 << 31 {
        k -= 1;
    }
    let area = ((cw as u128 * ch as u128) << 16) << k;
    // One intermediate row: the B, G and R sums of each column.
    let mut row = vec![0u32; cw as usize * 3];
    let row_px = sw as usize;
    let base = unsafe { src.as_ptr().add(y0 as usize * row_px + x0 as usize) };
    let row_p = row.as_mut_ptr();
    for (j, ty) in yt.iter().enumerate() {
        unsafe { sum_rows(base, row_px, ty, k, cw, row_p) };
        let out = &mut dst[j as usize * dw as usize..][..dw as usize];
        for (i, tx) in xt.iter().enumerate() {
            let (b, g, r) = unsafe { sum_cols(row_p, cw, tx) };
            let v = |s: u64| ((s as u128 * share + area / 2) / area) as u32;
            out[i] = ALPHA | v(r) << 16 | v(g) << 8 | v(b);
        }
    }
}

/// Sum the source rows under destination row `t` into `row`: three planes
/// of `cw` values, B, G and R. A whole row counts `2^k`, a partly covered one
/// its 16.16 share of that (to the nearest unit), so a plane is in `2^-k`
/// rows. `k` is at most 16 and is chosen small enough that the sums fit 32
/// bits (`box_scale`).
///
/// # Safety
/// Every row `t` names must have `cw` pixels the caller may read from `base`
/// (rows are `row_px` apart); `row` has room for `3 * cw` values.
#[inline]
unsafe fn sum_rows(base: *const u32, row_px: usize, t: &Tap, k: u32, cw: u32, row: *mut u32) {
    #[cfg(target_arch = "x86_64")]
    if is_x86_avx2() {
        // SAFETY: this function's own contract, and AVX2 was detected.
        return unsafe { sum_rows_avx2(base, row_px, t, k, cw, row) };
    }
    sum_rows_scalar(base, row_px, t, k, cw, row)
}

/// The row pass without vector instructions: the reference the AVX2 one is
/// written against.
///
/// # Safety
/// As `sum_rows`.
unsafe fn sum_rows_scalar(base: *const u32, row_px: usize, t: &Tap, k: u32, cw: u32, row: *mut u32) {
    let cw = cw as usize;
    for x in 0..cw {
        let mut s = [0u64; 3];
        let mut add = |px: u32, k: u64| {
            for (c, s) in s.iter_mut().enumerate() {
                *s += ((px >> (8 * c)) & 0xff) as u64 * k;
            }
        };
        for y in t.lo..t.hi {
            add(*base.add(y as usize * row_px + x), 1 << k);
        }
        // The partly covered rows count their 16.16 share of a row, both
        // together, to the nearest `2^k`-row unit.
        let mut part = [0u64; 3];
        for (y, w) in [t.p0, t.p1].into_iter().flatten() {
            let px = *base.add(y as usize * row_px + x);
            for c in 0..3 {
                part[c] += ((px >> (8 * c)) & 0xff) as u64 * w as u64;
            }
        }
        for c in 0..3 {
            s[c] += (part[c] + (1u64 << (15 - k))) >> (16 - k);
        }
        for c in 0..3 {
            *row.add(c * cw + x) = s[c] as u32;
        }
    }
}

/// Sum the columns under destination pixel `t` in the intermediate `row`
/// (three planes of `cw` values): B, G and R, each in 2^(k+16) units of source
/// area (the row's 2^k and a column's 2^16: a column fully under it counts
/// 65536, a partly covered one the 65536ths of it that are).
///
/// # Safety
/// `row` has three planes of `cw` values, and `t` names no column past `cw`.
#[inline]
unsafe fn sum_cols(row: *const u32, cw: u32, t: &Tap) -> (u64, u64, u64) {
    #[cfg(target_arch = "x86_64")]
    if is_x86_avx2() {
        // SAFETY: this function's own contract, and AVX2 was detected.
        return unsafe { sum_cols_avx2(row, cw, t) };
    }
    sum_cols_scalar(row, cw, t)
}

/// The column pass without vector instructions (the reference).
///
/// # Safety
/// As `sum_cols`.
unsafe fn sum_cols_scalar(row: *const u32, cw: u32, t: &Tap) -> (u64, u64, u64) {
    let mut s = [0u64; 3];
    for c in 0..3 {
        let plane = row.add(c * cw as usize);
        let mut a = 0u64;
        for x in t.lo..t.hi {
            a += *plane.add(x as usize) as u64 * 65536;
        }
        for (x, w) in [t.p0, t.p1].into_iter().flatten() {
            a += *plane.add(x as usize) as u64 * w as u64;
        }
        s[c as usize] = a;
    }
    (s[0], s[1], s[2])
}

#[cfg(target_arch = "x86_64")]
fn is_x86_avx2() -> bool {
    use std::sync::OnceLock;
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::is_x86_feature_detected!("avx2"))
}

#[cfg(not(target_arch = "x86_64"))]
fn is_x86_avx2() -> bool {
    false
}

/// `sum_rows_avx2` for a whole row's weight of `2^$k`: the shifts are
/// literals, as the intrinsics need.
#[cfg(target_arch = "x86_64")]
macro_rules! sum_rows_k {
    ($name:ident, $k:expr) => {
        #[target_feature(enable = "avx2")]
        unsafe fn $name(base: *const u32, row_px: usize, t: &Tap, cw: u32, row: *mut u32) {
            use std::arch::x86_64::*;
            const K: u32 = $k;
            /// Half of a `2^K`-row unit, to round by (0 when exact).
            const ROUND: u32 = if K == 16 { 0 } else { 1u32 << (15 - K) };

            let zero = _mm256_setzero_si256();
            let cw = cw as usize;
            let mut x = 0usize;
            while x + 8 <= cw {
                // The partly covered rows, once, in 32-bit lanes: the channel value
                // times its 16.16 share of a row, both together, rounded to a
                // `2^k`-row unit.
                let mut part = [zero; 4];
                for (y, w) in [t.p0, t.p1].into_iter().flatten() {
                    let v = _mm256_loadu_si256(base.add(y as usize * row_px + x).cast());
                    let lo = _mm256_unpacklo_epi8(v, zero);
                    let hi = _mm256_unpackhi_epi8(v, zero);
                    let kw = _mm256_set1_epi32(w as i32);
                    let w = [
                        _mm256_unpacklo_epi16(lo, zero),
                        _mm256_unpackhi_epi16(lo, zero),
                        _mm256_unpacklo_epi16(hi, zero),
                        _mm256_unpackhi_epi16(hi, zero),
                    ];
                    for (p, w) in part.iter_mut().zip(w) {
                        *p = _mm256_add_epi32(*p, _mm256_mullo_epi32(w, kw));
                    }
                }
                let round = _mm256_set1_epi32(ROUND as i32);
                for p in part.iter_mut() {
                    *p = _mm256_srli_epi32(_mm256_add_epi32(*p, round), (16 - K) as i32);
                }
                // Whole rows, widened 32-bit lanes: one channel pair of two pixels
                // per half.
                let (mut acc0, mut acc1) = (zero, zero);
                let (mut acc2, mut acc3) = (zero, zero);
                // 16-bit lanes hold up to 255 white rows; more come in such groups,
                // each widened into the lanes above.
                let mut y = t.lo;
                while y < t.hi {
                    let end = (y + 255).min(t.hi);
                    let (mut lo, mut hi) = (zero, zero);
                    while y < end {
                        let v = _mm256_loadu_si256(base.add(y as usize * row_px + x).cast());
                        lo = _mm256_add_epi16(lo, _mm256_unpacklo_epi8(v, zero));
                        hi = _mm256_add_epi16(hi, _mm256_unpackhi_epi8(v, zero));
                        y += 1;
                    }
                    // `lo` holds pixels 0,1 and 4,5, `hi` pixels 2,3 and 6,7, a pixel's
                    // channels in its four lanes.
                    acc0 = _mm256_add_epi32(acc0, _mm256_unpacklo_epi16(lo, zero));
                    acc1 = _mm256_add_epi32(acc1, _mm256_unpackhi_epi16(lo, zero));
                    acc2 = _mm256_add_epi32(acc2, _mm256_unpacklo_epi16(hi, zero));
                    acc3 = _mm256_add_epi32(acc3, _mm256_unpackhi_epi16(hi, zero));
                }
                // The transpose to planes, B, G and R of the eight pixels.
                // A whole row counts 2^k (the units the partials are in).
                let acc0 = _mm256_add_epi32(_mm256_slli_epi32(acc0, K as i32), part[0]);
                let acc1 = _mm256_add_epi32(_mm256_slli_epi32(acc1, K as i32), part[1]);
                let acc2 = _mm256_add_epi32(_mm256_slli_epi32(acc2, K as i32), part[2]);
                let acc3 = _mm256_add_epi32(_mm256_slli_epi32(acc3, K as i32), part[3]);
                let t0 = _mm256_unpacklo_epi32(acc0, acc2);
                let t1 = _mm256_unpackhi_epi32(acc0, acc2);
                let t2 = _mm256_unpacklo_epi32(acc1, acc3);
                let t3 = _mm256_unpackhi_epi32(acc1, acc3);
                let b = _mm256_shuffle_epi32(_mm256_unpacklo_epi64(t0, t2), 0xD8);
                let g = _mm256_shuffle_epi32(_mm256_unpackhi_epi64(t0, t2), 0xD8);
                let r = _mm256_shuffle_epi32(_mm256_unpacklo_epi64(t1, t3), 0xD8);
                _mm256_storeu_si256(row.add(x).cast(), b);
                _mm256_storeu_si256(row.add(cw + x).cast(), g);
                _mm256_storeu_si256(row.add(2 * cw + x).cast(), r);
                x += 8;
            }
            // The last few columns, one pixel at a time.
            for x in x..cw {
                let mut s = [0u64; 3];
                let mut add = |px: u32, k: u64| {
                    for (c, s) in s.iter_mut().enumerate() {
                        *s += ((px >> (8 * c)) & 0xff) as u64 * k;
                    }
                };
                for y in t.lo..t.hi {
                    add(*base.add(y as usize * row_px + x), 1u64 << K as u64);
                }
                // The partly covered rows count their 16.16 share of a row, both
                // together, to the nearest `2^k`-row unit.
                let mut part = [0u64; 3];
                for (y, w) in [t.p0, t.p1].into_iter().flatten() {
                    let px = *base.add(y as usize * row_px + x);
                    for c in 0..3 {
                        part[c] += ((px >> (8 * c)) & 0xff) as u64 * w as u64;
                    }
                }
                for c in 0..3 {
                    s[c] += (part[c] + ROUND as u64) >> (16 - K);
                }
                for c in 0..3 {
                    *row.add(c * cw + x) = s[c] as u32;
                }
            }
        }
    };
}

#[cfg(target_arch = "x86_64")]
sum_rows_k!(sum_rows_avx2_0, 0u32);
#[cfg(target_arch = "x86_64")]
sum_rows_k!(sum_rows_avx2_1, 1u32);
#[cfg(target_arch = "x86_64")]
sum_rows_k!(sum_rows_avx2_2, 2u32);
#[cfg(target_arch = "x86_64")]
sum_rows_k!(sum_rows_avx2_3, 3u32);
#[cfg(target_arch = "x86_64")]
sum_rows_k!(sum_rows_avx2_4, 4u32);
#[cfg(target_arch = "x86_64")]
sum_rows_k!(sum_rows_avx2_5, 5u32);
#[cfg(target_arch = "x86_64")]
sum_rows_k!(sum_rows_avx2_6, 6u32);
#[cfg(target_arch = "x86_64")]
sum_rows_k!(sum_rows_avx2_7, 7u32);
#[cfg(target_arch = "x86_64")]
sum_rows_k!(sum_rows_avx2_8, 8u32);
#[cfg(target_arch = "x86_64")]
sum_rows_k!(sum_rows_avx2_9, 9u32);
#[cfg(target_arch = "x86_64")]
sum_rows_k!(sum_rows_avx2_10, 10u32);
#[cfg(target_arch = "x86_64")]
sum_rows_k!(sum_rows_avx2_11, 11u32);
#[cfg(target_arch = "x86_64")]
sum_rows_k!(sum_rows_avx2_12, 12u32);
#[cfg(target_arch = "x86_64")]
sum_rows_k!(sum_rows_avx2_13, 13u32);
#[cfg(target_arch = "x86_64")]
sum_rows_k!(sum_rows_avx2_14, 14u32);
#[cfg(target_arch = "x86_64")]
sum_rows_k!(sum_rows_avx2_15, 15u32);
#[cfg(target_arch = "x86_64")]
sum_rows_k!(sum_rows_avx2_16, 16u32);

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn sum_rows_avx2(base: *const u32, row_px: usize, t: &Tap, k: u32, cw: u32, row: *mut u32) {
    // SAFETY: this function's own contract.
    unsafe {
        match k {
            0 => sum_rows_avx2_0(base, row_px, t, cw, row),
            1 => sum_rows_avx2_1(base, row_px, t, cw, row),
            2 => sum_rows_avx2_2(base, row_px, t, cw, row),
            3 => sum_rows_avx2_3(base, row_px, t, cw, row),
            4 => sum_rows_avx2_4(base, row_px, t, cw, row),
            5 => sum_rows_avx2_5(base, row_px, t, cw, row),
            6 => sum_rows_avx2_6(base, row_px, t, cw, row),
            7 => sum_rows_avx2_7(base, row_px, t, cw, row),
            8 => sum_rows_avx2_8(base, row_px, t, cw, row),
            9 => sum_rows_avx2_9(base, row_px, t, cw, row),
            10 => sum_rows_avx2_10(base, row_px, t, cw, row),
            11 => sum_rows_avx2_11(base, row_px, t, cw, row),
            12 => sum_rows_avx2_12(base, row_px, t, cw, row),
            13 => sum_rows_avx2_13(base, row_px, t, cw, row),
            14 => sum_rows_avx2_14(base, row_px, t, cw, row),
            15 => sum_rows_avx2_15(base, row_px, t, cw, row),
            _ => sum_rows_avx2_16(base, row_px, t, cw, row),
        }
    }
}
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn sum_cols_avx2(row: *const u32, cw: u32, t: &Tap) -> (u64, u64, u64) {
    use std::arch::x86_64::*;
    let mut s = [0u64; 3];
    for c in 0..3 {
        let plane = row.add(c * cw as usize);
        // 64-bit lanes: a whole output into one pixel sums more than 32 bits
        // (every lane of the row is below 2^31, so the sign extends to 0).
        let zero = _mm256_setzero_si256();
        let (mut acc_lo, mut acc_hi) = (zero, zero);
        let (mut x, hi) = (t.lo as usize, t.hi as usize);
        while x + 8 <= hi {
            let v = _mm256_loadu_si256(plane.add(x).cast());
            let sign = _mm256_cmpgt_epi32(zero, v);
            acc_lo = _mm256_add_epi64(acc_lo, _mm256_unpacklo_epi32(v, sign));
            acc_hi = _mm256_add_epi64(acc_hi, _mm256_unpackhi_epi32(v, sign));
            x += 8;
        }
        while x < hi {
            s[c as usize] += *plane.add(x) as u64 * 65536;
            x += 1;
        }
        let a = _mm256_add_epi64(acc_lo, acc_hi);
        // The four lanes into one: both halves pairwise, then the pairs.
        let b = _mm256_add_epi64(a, _mm256_permute2x128_si256(a, a, 1));
        let all = _mm256_add_epi64(b, _mm256_permute4x64_epi64(b, 0x1));
        s[c as usize] += _mm256_extract_epi64(all, 0) as u64 * 65536;
        for (x, w) in [t.p0, t.p1].into_iter().flatten() {
            s[c as usize] += *plane.add(x as usize) as u64 * w as u64;
        }
    }
    (s[0], s[1], s[2])
}

// --------------------------------------------------------------- capture --

/// The frame loop's capture state; the app owns one.
#[derive(Default)]
pub struct Capture {
    manager: Option<ZwlrScreencopyManagerV1>,
    /// The protocol version the manager was bound at.
    version: u32,
    outs: Vec<CapOut>,
    /// Mirrors the shared `on` flag as of the last `sync`.
    live: bool,
}

#[derive(Default)]
struct CapOut {
    /// The request in flight and when it was sent.
    frame: Option<(ZwlrScreencopyFrameV1, Instant)>,
    /// The buffer the request in flight asked for.
    spec: BufSpec,
    /// Its `buffer` event has arrived.
    got: bool,
    /// When the next request may be sent; `None` while stopped.
    next_at: Option<Instant>,
    mem: Option<CapMem>,
    damage: Vec<[i32; 4]>,
    whole: bool,
    /// No frame has landed since the last start: the first copy is whole.
    fresh: bool,
}

#[derive(Clone, Copy, PartialEq, Debug, Default)]
struct BufSpec {
    w: u32,
    h: u32,
    stride: u32,
    format: Option<Format>,
}

/// One output's shared memory, made for one size and format.
struct CapMem {
    _fd: OwnedFd,
    pool: WlShmPool,
    map: MmapMut,
    buf: WlBuffer,
    spec: BufSpec,
}

impl Capture {
    /// `zwlr_screencopy_manager_v1` was announced.
    pub fn bind(
        &mut self,
        registry: &WlRegistry,
        name: u32,
        version: u32,
        qh: &QueueHandle<AppState>,
    ) {
        if self.manager.is_some() {
            return;
        }
        let v = version.min(3).min(ZwlrScreencopyManagerV1::interface().version);
        self.manager = Some(registry.bind::<ZwlrScreencopyManagerV1, _, _>(name, v, qh, ()));
        self.version = v;
    }

    /// Request what is due while capturing, and release everything when not.
    /// Called once per frame loop pass, before anything is drawn.
    pub fn sync(
        &mut self,
        outs: &[Out],
        comp: &Mutex<CompState>,
        shm: Option<&WlShm>,
        qh: &QueueHandle<AppState>,
    ) {
        let now = Instant::now();
        let mut s = shared().lock().unwrap();
        if !s.on {
            if self.live {
                self.release(&mut s);
            }
            return;
        }
        self.live = true;
        grow(&mut s, outs.len());
        self.outs.resize_with(outs.len(), CapOut::default);
        let mons = comp.lock().ok();
        for (i, o) in outs.iter().enumerate() {
            if !o.connected || o.output.is_none() {
                // Gone: its request in flight is dropped, and it waits
                // for a new one to be armed, so nothing is ever due on it.
                self.disconnect_out(i);
                continue;
            }
            let mon = mons
                .as_ref()
                .and_then(|c| c.monitors.iter().find(|m| m.name == o.name));
            s.info[i].x = mon.map_or(0, |m| m.x);
            s.info[i].y = mon.map_or(0, |m| m.y);
            s.info[i].scale = o.sc();
            let co = &mut self.outs[i];
            if s.still(i, co.frame.is_some()) {
                // Frozen: its one copy is in flight or has landed.
                continue;
            }
            // A request is armed only when it can be sent: with no manager
            // or no shared memory it would be due for ever and spin the loop.
            let can = self.manager.is_some() && shm.is_some();
            if can && co.frame.is_none() && co.next_at.is_none() {
                co.next_at = Some(now);
                co.fresh = true;
            }
            let due = co.frame.is_none() && co.next_at.is_some_and(|t| t <= now);
            if !due || !can {
                continue;
            }
            let m = self.manager.as_ref().unwrap();
            // One request in flight: the next goes out only once this is
            // answered, and no sooner than `MIN_INTERVAL` after it was sent.
            co.frame = Some((m.capture_output(0, o.output.as_ref().unwrap(), qh, i), now));
            co.spec = BufSpec::default();
            co.got = false;
            co.damage.clear();
            co.whole = false;
        }
    }

    /// An output that left while capturing: forget its request and buffer,
    /// and disarm it until it is back and a request can be armed again.
    fn disconnect_out(&mut self, i: usize) {
        let version = self.version;
        if self.outs.len() > i {
            let co = &mut self.outs[i];
            if let Some((f, _)) = co.frame.take() {
                if version >= 3 {
                    f.destroy();
                }
            }
            co.mem = None;
            co.next_at = None;
            co.damage.clear();
            co.whole = false;
            co.fresh = false;
            co.got = false;
        }
    }

    fn release(&mut self, s: &mut Shared) {
        self.live = false;
        clear_freeze(s);
        let version = self.version;
        for co in &mut self.outs {
            if let Some((f, _)) = co.frame.take() {
                // Only version 3 has a destructor; earlier ones are just dropped.
                if version >= 3 {
                    f.destroy();
                }
            }
            co.mem = None;
            co.next_at = None;
            co.damage = Vec::new();
            co.fresh = false;
        }
        for f in &mut s.frames {
            f.clear();
        }
        for c in &mut s.cache_rev {
            *c = u64::MAX;
        }
        for p in &mut s.previews {
            p.clear();
        }
    }

    /// How long until a request is due, for the frame loop's poll timeout.
    /// `None` when nothing is due to be requested (not capturing, or every
    /// output's request is already in flight: then the compositor answers).
    pub fn until_due(&self) -> Option<Duration> {
        if !self.live {
            return None;
        }
        let now = Instant::now();
        self.outs
            .iter()
            .enumerate()
            // A frozen output asks for nothing more once its copy landed.
            .filter(|(i, co)| co.frame.is_none() && !frozen_ready(*i))
            .filter_map(|(_, co)| co.next_at)
            .map(|t| t.saturating_duration_since(now))
            .min()
    }

    /// An event of the request in flight on `out`; `proxy` tells which request.
    fn event(
        &mut self,
        proxy: &ZwlrScreencopyFrameV1,
        out: usize,
        ev: zwlr_screencopy_frame_v1::Event,
        shm: Option<&WlShm>,
        qh: &QueueHandle<AppState>,
    ) -> bool {
        let Some(co) = self.outs.get_mut(out) else {
            return false;
        };
        if !co.frame.as_ref().is_some_and(|(f, _)| f == proxy) {
            // Of a request that was cancelled (the panel closed under it).
            return false;
        }
        match ev {
            zwlr_screencopy_frame_v1::Event::Buffer {
                format: WEnum::Value(format),
                width,
                height,
                stride,
            } => {
                // The only layouts the filter and the views read: B, G, R, X
                // bytes, which is 0xAARRGGBB as a `u32`.
                let format = matches!(format, Format::Xrgb8888 | Format::Argb8888).then_some(format);
                co.spec = BufSpec {
                    w: width,
                    h: height,
                    stride,
                    format,
                };
                if self.version >= 3 {
                    co.got = false; // `buffer_done` says when to copy
                } else {
                    co.got = true;
                    Self::copy(self.version, co, shm, qh);
                }
            }
            zwlr_screencopy_frame_v1::Event::Damage { x, y, width, height } => {
                let (w, h) = (co.spec.w, co.spec.h);
                let (x0, y0) = (x.max(0) as u32, y.max(0) as u32);
                let (x1, y1) = ((x + width).min(w), (y + height).min(h));
                if x1 > x0 && y1 > y0 {
                    if co.damage.len() >= MAX_DAMAGE {
                        co.whole = true;
                    } else {
                        co.damage.push([x0 as i32, y0 as i32, (x1 - x0) as i32, (y1 - y0) as i32]);
                    }
                }
            }
            zwlr_screencopy_frame_v1::Event::BufferDone => {
                co.got = true;
                Self::copy(self.version, co, shm, qh);
            }
            zwlr_screencopy_frame_v1::Event::Ready { .. } => {
                let _ = shm;
                let _ = qh;
                Self::land(self.version, co, out);
                return true;
            }
            zwlr_screencopy_frame_v1::Event::Failed => {
                let (_, sent) = co.frame.take().expect("checked above");
                co.next_at = Some(sent + MIN_INTERVAL);
                co.damage.clear();
                co.whole = false;
            }
            _ => {}
        }
        false
    }

    /// The compositor described the buffer: make ours if it is new and ask
    /// for the copy.
    fn copy(version: u32, co: &mut CapOut, shm: Option<&WlShm>, qh: &QueueHandle<AppState>) {
        if !co.got || co.spec.format.is_none() || co.spec.w == 0 || co.spec.h == 0 {
            return;
        }
        let Some(shm) = shm else { return };
        if co.mem.as_ref().is_none_or(|m| m.spec != co.spec) {
            let size = co.spec.stride as usize * co.spec.h as usize;
            // SAFETY: the fd is new (or -1, which fails), and sized before
            // anyone maps it.
            let fd = unsafe { libc::memfd_create(c"pilo-capture".as_ptr(), libc::MFD_CLOEXEC) };
            let fd = if fd < 0 {
                return;
            } else {
                unsafe { OwnedFd::from_raw_fd(fd) }
            };
            if unsafe { libc::ftruncate(fd.as_raw_fd(), size as libc::off_t) } != 0 {
                return;
            }
            // SAFETY: `size` bytes were just added to the file.
            let map = match unsafe { MmapMut::map_mut(fd.as_raw_fd()) } {
                Ok(m) => m,
                Err(_) => return,
            };
            let pool = shm.create_pool(fd.as_fd(), size as i32, qh, ());
            // A buffer nobody listens for; the shared buffer dispatch
            // ignores a release for an id no output has.
            let buf = pool.create_buffer(
                0,
                co.spec.w as i32,
                co.spec.h as i32,
                co.spec.stride as i32,
                co.spec.format.unwrap(),
                qh,
                BufKey {
                    surf: u32::MAX,
                    slot: 0,
                    gen: 0,
                },
            );
            co.mem = Some(CapMem {
                _fd: fd,
                pool,
                map,
                buf,
                spec: co.spec,
            });
        }
        let (frame, _) = co.frame.as_ref().expect("the caller checked the request");
        let frame = frame.clone();
        let buf = &co.mem.as_ref().expect("just made").buf;
        if version >= 2 {
            frame.copy_with_damage(buf);
        } else {
            frame.copy(buf);
        }
    }

    /// The copy is in shared memory: copy what changed into the frame the view
    /// reads and publish it. Returns whether a new frame was published.
    fn land(version: u32, co: &mut CapOut, out: usize) -> bool {
        let (frame, sent) = match co.frame.take() {
            Some(x) => x,
            None => return false,
        };
        if version >= 3 {
            frame.destroy();
        }
        co.next_at = Some(sent + MIN_INTERVAL);
        {
            let mut s = shared().lock().unwrap();
            if s.freeze == Some(out) {
                s.frozen[out] = true;
            }
        }
        let whole = co.fresh || co.whole || version < 2;
        co.fresh = false;
        co.whole = false;
        if !whole && co.damage.is_empty() {
            return false; // nothing on this output changed
        }
        let Some(m) = &co.mem else { return false };
        let (w, h) = (m.spec.w, m.spec.h);
        let stride = m.spec.stride as usize / 4;
        if w == 0 || h == 0 || stride < w as usize {
            return false;
        }
        let rects: &[[i32; 4]] = if whole {
            &[[0, 0, w as i32, h as i32]]
        } else {
            &co.damage
        };
        // SAFETY: the mapping is `stride * h` bytes long and the compositor
        // has finished the copy (`ready` follows it).
        let px = unsafe { std::slice::from_raw_parts(m.map.as_ptr() as *const u32, stride * h as usize) };
        let published = {
            let mut s = shared().lock().unwrap();
            publish(&mut s, out, w, h, px, stride as u32, rects, whole)
        };
        co.damage.clear();
        published
    }
}

/// A rectangle clipped to a `w`×`h` frame: (`x0`, `x1`, `y0`, `y1`).
fn clip_rect([x, y, rw, rh]: [i32; 4], w: u32, h: u32) -> (usize, usize, usize, usize) {
    let (x, y) = (x.max(0) as u32, y.max(0) as u32);
    (
        x as usize,
        (x + rw.max(0) as u32).min(w) as usize,
        y as usize,
        (y + rh.max(0) as u32).min(h) as usize,
    )
}

/// Write the changed rectangles into a frame for `out` and publish it,
/// bumping its revision and the global one. Returns false (and publishes
/// nothing) when the copy shows the same pixels as the frame on display.
///
/// The frame on display (`frames[out]`'s last) is always the base: the copy
/// is compared against it, and a new frame is it written in place (when
/// nobody else holds it) or a whole copy of it with the changes written
/// over, never an older frame with damage on top.
fn publish(
    s: &mut Shared,
    out: usize,
    w: u32,
    h: u32,
    px: &[u32],
    stride: u32,
    rects: &[[i32; 4]],
    whole: bool,
) -> bool {
    if !s.on {
        return false;
    }
    let fill: &[[i32; 4]] = if whole { &[[0, 0, w as i32, h as i32]] } else { rects };
    let all = [0, 0, w as i32, h as i32];
    // The copy's rows of a rectangle: `(y, the row's pixels)`, alpha forced.
    let rows = |r: [i32; 4]| {
        let (x0, x1, y0, y1) = clip_rect(r, w, h);
        (y0..y1).map(move |y| {
            let a = y * stride as usize + x0;
            (y, &px[a..a + (x1 - x0)])
        })
    };
    // The frame on display: `frames[out]`'s last, by index (a clone here
    // would hold it and make the in-place write below impossible).
    let has = s.frames[out].last().is_some_and(|f| f.w == w && f.h == h);
    // Whether a frame holds exactly the copy's pixels in a rectangle.
    let same_rows = |r: [i32; 4], f: &Frame| {
        let (x0, _, _, _) = clip_rect(r, w, h);
        rows(r).all(|(y, src)| {
            let a = y * w as usize + x0;
            f.px[a..a + src.len()]
                .iter()
                .zip(src)
                .all(|(d, p)| *d == *p | ALPHA)
        })
    };
    // The same pixels as the frame on display: nothing to show anew. Without
    // this the service feeds itself at rest (a new frame repaints the
    // overview, which makes the compositor draw, which answers the next
    // request for ever); with it an output at rest costs one copy.
    if has && fill.iter().all(|r| same_rows(*r, &s.frames[out][s.frames[out].len() - 1])) {
        return false;
    }
    // A window whose pixels did not change keeps its tile: the compositor
    // reports the whole output as damaged on every frame, so the service
    // compares each cached window's pixels itself and filters only what moved.
    if has {
        // (the frame on display is read, the list is edited: neither moves)
        let cur = &s.frames[out][s.frames[out].len() - 1];
        let previews = &mut s.previews[out];
        let mut i = 0;
        while i < previews.len() {
            let keep = match previews[i].1 .0 {
                Some((x0, y0, cw, ch)) => same_rows([x0 as i32, y0 as i32, cw as i32, ch as i32], cur),
                None => true,
            };
            if !keep {
                previews.swap_remove(i);
            } else {
                i += 1;
            }
        }
    } else {
        s.previews[out].clear();
    }
    let whole_fill = [all];
    let write = |frame: &mut Frame| {
        for r in if has { fill } else { &whole_fill[..] } {
            let (x0, x1, _, _) = clip_rect(*r, w, h);
            for (y, src) in rows(*r) {
                let a = y * w as usize + x0;
                for (d, p) in frame.px[a..a + (x1 - x0)].iter_mut().zip(src) {
                    *d = *p | ALPHA;
                }
            }
        }
    };
    // Nothing is allocated while nobody holds the frame on display: its
    // buffer is written in place. A view that still holds it gets the copy:
    // a spare slot's buffer (resized to fit) or a new one, filled from the
    // displayed frame and then written over, never an older frame.
    let slots = &mut s.frames[out];
    let last = slots.len().wrapping_sub(1);
    if !has {
        let mut frame = Frame {
            w,
            h,
            px: vec![0; w as usize * h as usize],
        };
        write(&mut frame);
        slots.push(Arc::new(frame));
    } else if let Some(frame) = slots.get_mut(last).and_then(Arc::get_mut) {
        write(frame);
    } else {
        let spare = (0..last)
            .rev()
            .find(|&j| Arc::strong_count(&slots[j]) == 1)
            .map(|j| slots.swap_remove(j));
        let mut frame = match spare {
            Some(f) => Arc::try_unwrap(f).ok().expect("a slot nobody else holds"),
            None => Frame {
                w,
                h,
                px: Vec::new(),
            },
        };
        frame.w = w;
        frame.h = h;
        frame.px.clear();
        // (the last slot is still the one on display: only a spare went)
        frame.px.extend_from_slice(&slots[slots.len() - 1].px);
        write(&mut frame);
        let shown = slots.pop().expect("the frame on display");
        slots.push(shown); // now the spare
        slots.push(Arc::new(frame));
    }
    s.rev[out] += 1;
    s.cache_rev[out] = s.rev[out];
    REVISION.fetch_add(1, Ordering::Relaxed);
    true
}

impl Dispatch<ZwlrScreencopyManagerV1, ()> for AppState {
    fn event(
        _: &mut Self,
        _: &ZwlrScreencopyManagerV1,
        _: zwlr_screencopy_manager_v1::Event,
        _: &(),
        _: &wayland_client::Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ZwlrScreencopyFrameV1, usize> for AppState {
    fn event(
        state: &mut Self,
        proxy: &ZwlrScreencopyFrameV1,
        event: <ZwlrScreencopyFrameV1 as wayland_client::Proxy>::Event,
        data: &usize,
        _conn: &wayland_client::Connection,
        qh: &QueueHandle<Self>,
    ) {
        let shm = state.shm.as_ref();
        let landed = state.cap.event(proxy, *data, event, shm, qh);
        if landed {
            if let Some(o) = state.outs.get_mut(*data) {
                o.overlay.change = Change::Full;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rgb(r: u32, g: u32, b: u32) -> u32 {
        ALPHA | r << 16 | g << 8 | b
    }

    /// A switched-on capture state for output 0, reset before and after.
    fn with_state(f: impl FnOnce(&mut Shared)) {
        let mut s = shared().lock().unwrap();
        grow(&mut s, 1);
        s.on = true;
        s.frames[0].clear();
        s.previews[0].clear();
        s.rev[0] = 0;
        f(&mut s);
        s.on = false;
        s.frames[0].clear();
        s.previews[0].clear();
    }

    #[test]
    fn a_frozen_output_is_copied_once_and_never_again() {
        // `with_state` holds the lock `freeze`/`unfreeze`/`is_frozen` take,
        // so those stay outside it and the state is set between calls.
        freeze(0);
        with_state(|s| {
            grow(s, 2);
            assert!(
                !s.still(0, false),
                "nothing in flight: the one copy is still asked for"
            );
            assert!(s.still(0, true), "nothing more while it is in flight");
        });
        assert!(!is_frozen(0), "not frozen before its copy landed");
        with_state(|s| s.frozen[0] = true);
        assert!(is_frozen(0), "landed: not live");
        with_state(|s| assert!(s.still(0, false), "landed: no further copy"));
        unfreeze();
        assert!(!is_frozen(0), "live again");
        with_state(|s| assert!(!s.still(0, true), "live again"));
        freeze(1);
        with_state(|s| assert!(!s.still(0, true), "another output is not the frozen one"));
        assert!(!is_frozen(0));
        with_state(|s| {
            grow(s, 2);
            s.frozen[1] = true;
        });
        assert!(is_frozen(1));
        unfreeze();
        assert!(!is_frozen(1));
        with_state(|s| s.frozen.truncate(1));
    }

    #[test]
    fn growing_for_a_lower_slot_keeps_every_output_above_it() {
        with_state(|s| {
            // Two outputs in use, the second with a tile, a frame, a preview
            // cache entry and a frozen flag.
            grow(s, 2);
            s.info[1].tile = Some((320, 180));
            s.rev[1] = 7;
            s.cache_rev[1] = 7;
            s.frames[1].push(Arc::new(Frame {
                w: 4,
                h: 2,
                px: vec![ALPHA; 8],
            }));
            s.previews[1].push((([0, 0, 4, 2], "0xw".into()), (Some((0, 0, 4, 2)), None)));
            s.frozen[1] = true;
            // `freeze(0)` and `set_tile(0, _)` grow to slot 1 only: what slot 1
            // holds stays, or the output's previews become placeholders.
            grow(s, 1);
            assert_eq!(
                s.info[1].tile,
                Some((320, 180)),
                "the tile size above slot 0 stays"
            );
            assert_eq!(s.frames[1].len(), 1, "the frame above slot 0 stays");
            assert_eq!(s.rev[1], 7, "the revision above slot 0 stays");
            assert_eq!(s.cache_rev[1], 7, "the preview cache revision stays");
            assert_eq!(s.previews[1].len(), 1, "the cached preview stays");
            assert!(s.frozen[1], "the frozen flag above slot 0 stays");
            // Growing for a new slot keeps the existing ones and starts the
            // new one empty.
            grow(s, 3);
            assert_eq!(s.info[1].tile, Some((320, 180)));
            assert_eq!(s.info[2], OutInfo::default());
            assert!(s.frames[2].is_empty());
            assert_eq!(s.rev[2], 0);
            assert_eq!(s.cache_rev[2], u64::MAX);
            assert!(s.previews[2].is_empty());
            assert!(!s.frozen[2]);
            // Leave the slots above 0 as this test found them.
            s.info[1] = OutInfo::default();
            s.frames[1].clear();
            s.rev[1] = 0;
            s.cache_rev[1] = u64::MAX;
            s.previews[1].clear();
            s.frozen[1] = false;
            s.info.truncate(2);
            s.frames.truncate(2);
            s.rev.truncate(2);
            s.cache_rev.truncate(2);
            s.previews.truncate(2);
            s.frozen.truncate(2);
        });
    }

    #[test]
    fn an_unchanged_copy_is_not_published_and_a_held_frame_is_copied_whole() {
        let (w, h) = (8u32, 4u32);
        let px = vec![0x0010_2030u32; (w * h) as usize];
        let whole = &[[0, 0, w as i32, h as i32]];
        let one: &[[i32; 4]] = &[[0, 0, 1, 1]];
        let two: &[[i32; 4]] = &[[0, 0, 2, 1]];
        // No frame yet: the first copy is published.
        with_state(|s| {
            assert!(publish(s, 0, w, h, &px, w, whole, true));
            let rev = s.rev[0];
            // The same pixels again: nothing, and no revision.
            assert!(!publish(s, 0, w, h, &px, w, whole, true));
            assert_eq!(s.rev[0], rev);
            assert_eq!(s.frames[0].len(), 1);
            // Changed, and nobody holds the frame: the same slot and the
            // same buffer, written in place.
            let arc = Arc::as_ptr(&s.frames[0][0]);
            let buf = s.frames[0][0].px.as_ptr();
            let mut px2 = px.clone();
            px2[0] = 0x00ff_ffff;
            assert!(publish(s, 0, w, h, &px2, w, one, false));
            assert_eq!(s.frames[0].len(), 1);
            assert!(std::ptr::eq(Arc::as_ptr(&s.frames[0][0]), arc), "the same slot");
            assert_eq!(s.frames[0][0].px.as_ptr(), buf, "the same buffer");
            assert_eq!(s.frames[0][0].px[0], ALPHA | 0x00ff_ffff);
            // The view holds the displayed frame while a changed copy lands:
            // the new one is built from the displayed one, not an old slot,
            // and the held frame is untouched.
            let shown = s.frames[0][0].clone();
            let mut px3 = px2.clone();
            px3[1] = 0x00ab_cdef;
            assert!(publish(s, 0, w, h, &px3, w, two, false));
            let new = s.frames[0].last().unwrap().clone();
            assert_eq!(new.px[1], ALPHA | 0x00ab_cdef);
            assert_eq!(new.px[0], ALPHA | 0x00ff_ffff);
            assert_eq!(new.px[2], ALPHA | 0x0010_2030);
            assert_eq!(shown.px[1], ALPHA | 0x0010_2030, "the held frame is untouched");
            assert_eq!(s.frames[0].len(), 2, "a second slot exists while the first is held");
            // Held again: the spare slot's buffer is reused and no third appears.
            drop(shown);
            let spare_buf = s.frames[0].iter().find(|f| !Arc::ptr_eq(f, &new)).unwrap().px.as_ptr();
            let mut px4 = px3.clone();
            px4[3] = 0x00ff_0000;
            let four: &[[i32; 4]] = &[[0, 0, 4, 1]];
            assert!(publish(s, 0, w, h, &px4, w, four, false));
            assert_eq!(s.frames[0].len(), 2);
            let reused = s.frames[0].iter().find(|f| !Arc::ptr_eq(f, &new)).unwrap();
            assert_eq!(reused.px.as_ptr(), spare_buf, "the spare buffer is reused");
            assert_eq!(reused.px[3], ALPHA | 0x00ff_0000);
        });
    }

    /// A source of `w`×`h` from a simple LCG, opaque.
    fn source(w: u32, h: u32) -> Vec<u32> {
        let mut x = 0x1234_5678u32;
        (0..w * h)
            .map(|_| {
                x = x.wrapping_mul(1664525).wrapping_add(1013904223);
                ALPHA | (x >> 8 & 0x00ff_ffff)
            })
            .collect()
    }

    /// The filter in floating point, straight from the definition: every
    /// source pixel's area under a destination pixel.
    fn reference(src: &[u32], sw: u32, crop: (u32, u32, u32, u32), dw: u32, dh: u32) -> Vec<u32> {
        let (x0, y0, cw, ch) = crop;
        let mut out = vec![0u32; (dw * dh) as usize];
        for j in 0..dh {
            for i in 0..dw {
                let mut sum = [0f64; 3];
                for y in 0..ch {
                    let ya = (y as f64).max(j as f64 * ch as f64 / dh as f64);
                    let yb = ((y + 1) as f64).min((j + 1) as f64 * ch as f64 / dh as f64);
                    if yb <= ya {
                        continue;
                    }
                    for x in 0..cw {
                        let xa = (x as f64).max(i as f64 * cw as f64 / dw as f64);
                        let xb = ((x + 1) as f64).min((i + 1) as f64 * cw as f64 / dw as f64);
                        if xb <= xa {
                            continue;
                        }
                        let p = src[(y0 + y) as usize * sw as usize + (x0 + x) as usize];
                        let a = (xb - xa) * (yb - ya);
                        for (c, sh) in [16, 8, 0].into_iter().enumerate() {
                            sum[c] += ((p >> sh) & 0xff) as f64 * a;
                        }
                    }
                }
                let area = cw as f64 * ch as f64 / dw as f64 / dh as f64;
                let px = ALPHA
                    | ((sum[0] / area).round() as u32) << 16
                    | ((sum[1] / area).round() as u32) << 8
                    | (sum[2] / area).round() as u32;
                out[(j * dw + i) as usize] = px;
            }
        }
        out
    }

    #[test]
    fn taps_split_the_source_exactly() {
        // Two pixels over four: two each, no partial ones.
        assert_eq!(
            taps(2, 4),
            vec![
                Tap { lo: 0, hi: 2, p0: None, p1: None },
                Tap { lo: 2, hi: 4, p0: None, p1: None }
            ]
        );
        // Two over three: the middle pixel is half of each.
        assert_eq!(
            taps(2, 3),
            vec![
                Tap { lo: 0, hi: 1, p0: None, p1: Some((1, 32768)) },
                Tap { lo: 2, hi: 3, p0: Some((1, 32768)), p1: None }
            ]
        );
        // Weights of every pixel add up to its whole share.
        for (n, c) in [(7u32, 13u32), (5, 41), (1, 9), (9, 9), (31, 64)] {
            for t in taps(n, c) {
                let w = (t.hi - t.lo) as u64 * 65536
                    + t.p0.map_or(0, |p| p.1 as u64)
                    + t.p1.map_or(0, |p| p.1 as u64);
                assert!((w as i64 - c as i64 * 65536 / n as i64).abs() <= 2, "{t:?}");
                assert!(t.lo <= t.hi && t.hi <= c);
            }
        }
    }

    #[test]
    fn a_flat_source_stays_flat_at_any_size() {
        for (cw, ch, dw, dh) in [(64u32, 64u32, 16u32, 16u32), (100, 7, 13, 7), (9, 9, 1, 1), (50, 50, 49, 49)] {
            let src = vec![rgb(201, 30, 255); (cw * ch) as usize];
            let mut out = vec![0u32; (dw * dh) as usize];
            box_scale(&src, cw, 0, 0, cw, ch, dw, dh, &mut out);
            let bad: Vec<String> = out.iter().filter(|&&p| p != rgb(201, 30, 255)).take(3).map(|p| format!("{p:08x}")).collect();
            assert!(bad.is_empty(), "{cw}x{ch} -> {dw}x{dh}: {bad:?}");
        }
    }

    #[test]
    fn whole_blocks_are_averaged() {
        // 2×2 blocks of four colours, each block one flat colour.
        let src: Vec<u32> = (0..8)
            .flat_map(|y| {
                (0..8).map(move |x| {
                    let (r, g, b) = match (y / 2, x / 2) {
                        (0, 0) => (0, 0, 0),
                        (0, 1) => (255, 0, 0),
                        (1, 0) => (0, 255, 0),
                        _ => (9, 9, 255),
                    };
                    rgb(r, g, b)
                })
            })
            .collect();
        let mut out = vec![0u32; 16];
        box_scale(&src, 8, 0, 0, 8, 8, 4, 4, &mut out);
        assert_eq!(out[0], rgb(0, 0, 0));
        assert_eq!(out[1], rgb(255, 0, 0));
        assert_eq!(out[4], rgb(0, 255, 0));
        assert_eq!(out[15], rgb(9, 9, 255));
    }

    #[test]
    fn a_fractional_pixel_counts_by_its_area() {
        // Three pixels into two: the middle one is half of each result.
        let src = [rgb(0, 0, 0), rgb(0, 0, 255), rgb(0, 0, 0)];
        let mut out = vec![0u32; 2];
        box_scale(&src, 3, 0, 0, 3, 1, 2, 1, &mut out);
        assert_eq!(out, [rgb(0, 0, 85), rgb(0, 0, 85)]);
    }

    #[test]
    fn the_filter_matches_its_definition() {
        let (sw, sh) = (37u32, 23u32);
        let src = source(sw, sh);
        for crop in [(0u32, 0u32, 37u32, 23u32), (5, 7, 29, 15), (3, 2, 34, 21), (0, 0, 1, 23), (36, 22, 1, 1)] {
            for (dw, dh) in [(9u32, 5u32), (37, 1), (1, 23), (36, 22), (2, 2)] {
                if dw > crop.2 || dh > crop.3 {
                    continue;
                }
                let want = reference(&src, sw, crop, dw, dh);
                let mut got = vec![0u32; (dw * dh) as usize];
                box_scale(&src, sw, crop.0, crop.1, crop.2, crop.3, dw, dh, &mut got);
                for (g, w) in got.iter().zip(&want) {
                    for sh in [0, 8, 16] {
                        assert!(
                            ((g >> sh) & 0xff).abs_diff((w >> sh) & 0xff) <= 1,
                            "crop {crop:?} -> {dw}x{dh}: {g:08x} vs {w:08x}"
                        );
                    }
                    assert_eq!(g & ALPHA, ALPHA);
                }
            }
        }
    }

    #[test]
    fn one_to_one_is_a_copy_and_upscaling_is_refused() {
        let src = source(11, 6);
        let mut out = vec![0u32; 66];
        box_scale(&src, 11, 0, 0, 11, 6, 11, 6, &mut out);
        assert_eq!(out, src);
        // Asked for more pixels than it has, it gives what it has (the rest
        // of `dst` is left alone: the caller's `tile_size` never asks).
        let mut out = vec![0u32; 16];
        box_scale(&src, 11, 0, 0, 4, 4, 4, 4, &mut out);
        assert_eq!(&out[..4], &src[..4]);
    }

    #[test]
    fn a_window_is_cropped_in_output_pixels() {
        // The output is 1920×1080 pixels at scale 2, its monitor at (100, 50)
        // in the layout.
        let mon = (100, 50, 2.0);
        let size = (1920u32, 1080u32);
        let win = [120, 60, 300, 200];
        assert_eq!(crop(win, mon, size), Some((40, 20, 600, 400)));
        // Scale 1, the same place.
        assert_eq!(crop(win, (100, 50, 1.0), (960, 540)), Some((20, 10, 300, 200)));
        // Hanging over the top-left corner: only the part on the output.
        assert_eq!(crop([90, 40, 30, 30], mon, size), Some((0, 0, 40, 40)));
        // Hanging over the bottom-right corner.
        assert_eq!(crop([1040, 560, 100, 100], mon, size), Some((1880, 1020, 40, 60)));
        // Off the output entirely, or empty.
        assert_eq!(crop([1200, 60, 30, 30], mon, size), None);
        assert_eq!(crop([120, 60, 0, 30], mon, size), None);
        assert_eq!(crop(win, (100, 50, 0.0), size), None);
        // A window edge between two pixels keeps both of them.
        assert_eq!(crop([100, 50, 1, 1], (100, 50, 0.5), size), Some((0, 0, 1, 1)));
    }

    #[test]
    fn a_preview_is_the_window_share_of_the_tile() {
        // A quarter of a 2560×1440 output in a 400×225 tile.
        let size = (2560u32, 1440u32);
        assert_eq!(tile_size((0, 0, 1280, 720), (400, 225), size), Some((200, 113)));
        // A one-pixel window stays one pixel; rounding goes to nearest.
        assert_eq!(tile_size((0, 0, 1, 1), (400, 225), size), Some((1, 1)));
        assert_eq!(tile_size((0, 0, 3201, 900), (400, 225), size), Some((500, 141)));
        // Never more than the source, never nothing.
        assert_eq!(tile_size((0, 0, 3, 3), (400, 225), (3, 3)), Some((3, 3)));
        assert_eq!(tile_size((0, 0, 0, 3), (400, 225), size), None);
    }

    /// The 16-bit lanes are at their fullest (255 rows of white) and more:
    /// 150 and 300 white rows into one pixel stay white.
    #[test]
    fn white_rows_do_not_wrap_a_lane() {
        let (cw, ch) = (64u32, 300u32);
        let src = vec![rgb(255, 255, 255); (cw * ch) as usize];
        let mut out = vec![0u32; 4];
        box_scale(&src, cw, 0, 0, cw, ch, 2, 2, &mut out);
        assert!(out.iter().all(|&p| p == rgb(255, 255, 255)), "{out:08x?}");
        let mut out = vec![0u32; 1];
        box_scale(&src, cw, 0, 0, cw, ch, 1, 1, &mut out);
        assert_eq!(out[0], rgb(255, 255, 255));
    }
}

#[cfg(test)]
mod timing {
    use super::*;

    /// Not a test of the result: `cargo test capture::timing -- --ignored
    /// --nocapture` prints how long a whole 2560×1440 output takes.
    #[test]
    #[ignore]
    fn a_whole_output_to_a_tile() {
        let (w, h) = (2560u32, 1440u32);
        let src: Vec<u32> = (0..w * h).map(|i| ALPHA | i.wrapping_mul(2654435761) >> 8 & 0xffffff).collect();
        let mut out = vec![0u32; 400 * 225];
        for dw in [400u32, 4] {
            out.fill(0);
            let t = std::time::Instant::now();
            box_scale(&src, w, 0, 0, w, h, dw, dw * 9 / 16, &mut out);
            eprintln!("2560x1440 -> {dw}x{}: {:?}", dw * 9 / 16, t.elapsed());
        }
        let t = std::time::Instant::now();
        let mut frame = vec![0u32; w as usize * h as usize];
        for (d, p) in frame.iter_mut().zip(&src) {
            *d = *p | ALPHA;
        }
        eprintln!("copy a whole output: {:?}", t.elapsed());
    }
}
