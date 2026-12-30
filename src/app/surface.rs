//! Layer surfaces: which surface is which (`Kind`, `sid`), and `Surf` —
//! buffers, frame pacing, input region, presenting a frame.
//!
//! Ported from xiq's `app/surface.rs` (MIT), trimmed to Pilo's three surface
//! kinds and extended with per-surface hit lists.

use std::os::fd::AsRawFd;
use std::time::{Duration, Instant};

use wayland_client::protocol::wl_callback::WlCallback;
use wayland_client::protocol::wl_compositor::WlCompositor;
use wayland_client::protocol::wl_output::WlOutput;
use wayland_client::protocol::wl_shm::WlShm;
use wayland_client::protocol::wl_surface::WlSurface;
use wayland_client::QueueHandle;
use wayland_protocols_wlr::layer_shell::v1::client::zwlr_layer_surface_v1::ZwlrLayerSurfaceV1;

use crate::app::{AppState, Change};
use crate::model::Target;
use crate::ui::anim::Tween;
use crate::ui::render::fb::{Buf, Rect};
use crate::ui::scene::Item;
use crate::wl::shm::ShmBuffers;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Bar,
    /// Panels + launcher: one full-screen overlay per output.
    Overlay,
    /// The notification stack (top-right, content-sized).
    Toasts,
    /// Full-screen display identity card.
    Identify,
    /// The background picture, one per output.
    Wall,
    /// The right-edge control dashboard: a full-height strip of its own.
    Dashboard,
}

impl Kind {
    pub fn code(self) -> usize {
        match self {
            Kind::Bar => 0,
            Kind::Overlay => 1,
            Kind::Toasts => 2,
            Kind::Identify => 3,
            Kind::Wall => 4,
            Kind::Dashboard => 5,
        }
    }
    pub fn from_code(c: usize) -> Kind {
        match c {
            1 => Kind::Overlay,
            2 => Kind::Toasts,
            3 => Kind::Identify,
            4 => Kind::Wall,
            5 => Kind::Dashboard,
            _ => Kind::Bar,
        }
    }
}

/// Surface user-data id: output index plus a 4-bit kind code.
pub fn sid(out: usize, kind: Kind) -> u32 {
    (out as u32) << 4 | kind.code() as u32
}

pub fn unsid(id: u32) -> (usize, Kind) {
    ((id >> 4) as usize, Kind::from_code((id & 15) as usize))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hit {
    pub rect: Rect,
    pub target: Target,
}

/// Per-buffer-slot damage bookkeeping for partial redraws.
#[derive(Default)]
pub struct Damage {
    pending: Vec<Option<Rect>>,
}

impl Damage {
    pub fn reset(&mut self, slots: usize, full: Rect) {
        self.pending = vec![Some(full); slots];
    }

    pub fn frame(&mut self, slot: usize, changed: Rect) -> Rect {
        // A zero-area change is a no-op frame (the overlay's spring tail):
        // it must not be unioned into pending rects, because a zero rect at
        // the origin would stretch every pending damage box to (0, 0).
        let changed = (changed.w > 0 && changed.h > 0).then_some(changed);
        let repaint = match (self.pending.get(slot).copied().flatten(), changed) {
            (Some(p), Some(c)) => Rect::union(p, c),
            (Some(p), None) => p,
            (None, Some(c)) => c,
            (None, None) => Rect::new(0, 0, 0, 0),
        };
        for (i, p) in self.pending.iter_mut().enumerate() {
            if i == slot {
                *p = None;
            } else if let Some(c) = changed {
                *p = Some(p.map_or(c, |q| Rect::union(q, c)));
            }
        }
        repaint
    }
}

/// One layer surface and everything needed to present frames on it.
#[derive(Default)]
pub struct Surf {
    pub surface: Option<WlSurface>,
    pub layer: Option<ZwlrLayerSurfaceV1>,
    /// Acked size from the last Configure, in layout coordinates.
    pub conf: Option<(u32, u32)>,
    /// The same in pixels (what the buffers are).
    pub conf_px: Option<(u32, u32)>,
    pub scale: f32,
    pub buffers: Option<ShmBuffers>,
    pub frame_cb: Option<WlCallback>,
    pub frame_at: Option<Instant>,
    pub change: Change,
    pub input: Option<Vec<[i32; 4]>>,
    pub damage: Damage,
    /// Display list of the last committed frame (partial-redraw diffing).
    pub prev_items: Vec<Item>,
    /// Committed without a buffer to (re)map; waiting for the Configure.
    pub awaiting_conf: bool,
    /// Intentionally unmapped: Configure events are acked but ignored, so a
    /// commit without a buffer cannot start a configure/unmap loop.
    pub unmapped: bool,
    /// Bumped whenever `buffers` is replaced: a frame painted for an older set
    /// of buffers is then recognised as stale instead of landing in a slot
    /// that now means something else.
    pub gen: u64,
    /// The next frame's scene starts with something opaque over the whole
    /// surface, so `present` has nothing to clear.
    pub opaque: bool,
}

impl std::fmt::Debug for Surf {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Surf")
            .field("conf_px", &self.conf_px)
            .field("scale", &self.scale)
            .field("change", &self.change)
            .finish()
    }
}

/// Layout -> compositor (pixel) units at scale `s`.
pub fn up(v: u32, s: f32) -> u32 {
    (v as f32 * s).round() as u32
}

pub fn upi(v: i32, s: f32) -> i32 {
    (v as f32 * s).round() as i32
}

/// If the compositor withholds a frame callback this long (e.g. the output is
/// off), draw anyway so state never gets stuck.
pub const FRAME_TIMEOUT: Duration = Duration::from_millis(100);

impl Surf {
    pub fn ready(&self) -> bool {
        self.change != Change::Nothing
            && (self.frame_cb.is_none()
                || self.frame_at.is_none_or(|t| t.elapsed() > FRAME_TIMEOUT))
    }

    /// Has a change it can draw, so the loop must not block. A surface
    /// without a Configure cannot draw (the Configure marks it again), so a
    /// mark left on one is not work. A frame callback that is merely owed is
    /// not work either: it wakes the poll itself.
    pub fn pending(&self) -> bool {
        self.change != Change::Nothing && self.conf.is_some()
    }

    /// Unmap (attach no buffer) and free the buffers.
    pub fn unmap(&mut self) {
        if let Some(s) = &self.surface {
            s.attach(None, 0, 0);
            s.commit();
        }
        let (surface, layer, scale, gen) =
            (self.surface.take(), self.layer.take(), self.scale, self.gen);
        *self = Surf {
            surface,
            layer,
            scale,
            gen,
            unmapped: true,
            change: Change::Nothing,
            ..Default::default()
        };
    }

    /// Unmapped and about to show: commit without a buffer once so the
    /// compositor sends the Configure that allows mapping.
    pub fn request_map(&mut self) -> bool {
        if self.conf.is_some() {
            return false;
        }
        self.unmapped = false;
        if !self.awaiting_conf {
            if let Some(s) = &self.surface {
                s.commit();
                self.awaiting_conf = true;
            }
        }
        self.change = Change::Nothing;
        true
    }

    pub fn resized(&mut self, w: u32, h: u32) {
        let s = self.sc();
        // Layer and toplevel Configures carry the surface-local (logical)
        // size. The buffer is that size in physical pixels, and `present`
        // declares `scale` as the buffer scale so the compositor maps it
        // back onto the logical surface. (Scale 1, e.g. the wallpaper and
        // the settings window, keeps buffer == logical.)
        self.conf = Some((w, h));
        self.conf_px = Some(((w as f32 * s).round() as u32, (h as f32 * s).round() as u32));
        self.change = Change::Full;
        self.prev_items.clear();
        self.input = None;
    }

    pub fn reset(&mut self) {
        *self = Surf {
            scale: self.scale,
            gen: self.gen,
            ..Surf::default()
        };
    }

    /// Destroy the layer surface and its `wl_surface` on the compositor, then
    /// forget them. `reset` alone only drops our handles, which leaves the
    /// objects alive on the server.
    pub fn destroy(&mut self) {
        if let Some(layer) = self.layer.take() {
            layer.destroy();
        }
        if let Some(surface) = self.surface.take() {
            surface.destroy();
        }
        self.reset();
    }

    pub fn sc(&self) -> f32 {
        if self.scale > 0.0 {
            self.scale
        } else {
            1.0
        }
    }

    /// Draw and commit a frame. `changed` is the region that differs from the
    /// previous frame (`None` = everything). `draw` gets the region it must
    /// repaint in this buffer. Returns whether a frame was committed.
    pub fn present(
        &mut self,
        shm: &WlShm,
        comp: &WlCompositor,
        qh: &QueueHandle<AppState>,
        id: u32,
        input: Vec<[i32; 4]>,
        changed: Option<Rect>,
        draw: impl FnOnce(&mut Buf, Rect),
    ) -> bool {
        let Some((w, h)) = self.conf_px else {
            self.change = Change::Nothing;
            return false;
        };
        let Some((lw, lh)) = self.conf else {
            self.change = Change::Nothing;
            return false;
        };
        let s = self.sc();
        let Some(surface) = self.surface.clone() else {
            return false;
        };
        let full = Rect::new(0, 0, w, h);
        let changed_px = changed.map(|r| crate::ui::render::fb::scale_rect_out(r, s));
        if self.buffers.as_ref().is_none_or(|b| b.w != w || b.h != h) {
            match ShmBuffers::alloc_n(shm, w, h, qh, id, 2, self.gen.wrapping_add(1)) {
                Ok(b) => {
                    self.damage.reset(b.slots(), full);
                    self.buffers = Some(b);
                    self.gen = self.gen.wrapping_add(1);
                }
                Err(e) => {
                    eprintln!("pilo: shm alloc failed: {e}");
                    self.change = Change::Nothing;
                    return false;
                }
            }
        }
        let buffers = self.buffers.as_mut().unwrap();
        let Some(slot) = buffers.free_slot() else {
            return false;
        };
        let changed_px = Rect::intersect(changed_px.unwrap_or(full), full);
        let repaint = Rect::intersect(self.damage.frame(slot, changed_px), full);
        let clip = crate::ui::render::fb::unscale_rect_out(repaint, s);
        // The surface is transparent outside its shapes: clear the repaint
        // region before drawing, or pixels from the previous frame (an old
        // panel that moved or closed) stay visible.
        if !std::mem::take(&mut self.opaque) {
            let mut clear = buffers.view(slot).with_scale(s);
            clear.clipped(clip).fill(0);
        }
        draw(&mut buffers.view(slot).with_scale(s), clip);
        let wl = buffers.buffer(slot).clone();

        if self.input.as_ref() != Some(&input) {
            let region = comp.create_region(qh, ());
            for r in input.iter().filter(|r| r[2] > 0 && r[3] > 0) {
                region.add(r[0], r[1], r[2], r[3]);
            }
            surface.set_input_region(Some(&region));
            region.destroy();
            self.input = Some(input);
        }
        // The scene is logical: the surface declares how many device pixels
        // its buffer carries, and damage is in surface-local (logical) units.
        surface.set_buffer_scale(s.round() as i32);
        surface.attach(Some(&wl), 0, 0);
        let damage = changed.unwrap_or(Rect::new(0, 0, lw, lh));
        if damage.w > 0 && damage.h > 0 {
            surface.damage(
                damage.x as i32,
                damage.y as i32,
                damage.w as i32,
                damage.h as i32,
            );
        }
        if self.frame_cb.is_none() {
            self.frame_cb = Some(surface.frame(qh, id));
        }
        self.frame_at = Some(Instant::now());
        surface.commit();
        self.change = Change::Nothing;
        true
    }

    /// Reserve a free shm slot for a frame that another thread paints (the
    /// wallpaper fade). The slot's mapping travels with the reservation, so
    /// the painter keeps it alive even if the surface is torn down meanwhile;
    /// the frame loop only has to [`commit_raw`](Self::commit_raw) it.
    pub fn begin_raw(
        &mut self,
        shm: &WlShm,
        comp: &WlCompositor,
        qh: &QueueHandle<AppState>,
        id: u32,
    ) -> Option<RawSlot> {
        let (w, h) = self.conf_px?;
        let surface = self.surface.clone()?;
        if self.buffers.as_ref().is_none_or(|b| b.w != w || b.h != h) {
            let b = match ShmBuffers::alloc_n(shm, w, h, qh, id, 2, self.gen.wrapping_add(1)) {
                Ok(b) => b,
                Err(e) => {
                    eprintln!("pilo: shm alloc failed: {e}");
                    return None;
                }
            };
            self.damage.reset(b.slots(), Rect::new(0, 0, w, h));
            self.buffers = Some(b);
            self.gen = self.gen.wrapping_add(1);
        }
        // A raw frame is painted edge to edge, so it needs no input region —
        // but the surface must still have the empty one the wallpaper wants,
        // or the desktop background would swallow every click.
        if self.input.is_none() {
            let region = comp.create_region(qh, ());
            surface.set_input_region(Some(&region));
            region.destroy();
            self.input = Some(Vec::new());
        }
        let buffers = self.buffers.as_mut()?;
        let slot = buffers.free_slot()?;
        let (mem, off_px) = buffers.reserve(slot)?;
        Some(RawSlot {
            slot,
            gen: self.gen,
            mem,
            off_px,
            w,
            h,
        })
    }

    /// Attach and commit a slot [`begin_raw`](Self::begin_raw) reserved and a
    /// worker painted. Returns false if the reservation went stale (the
    /// surface was resized or torn down in the meantime); the slot is handed
    /// back either way, so it can never stay reserved for good.
    pub fn commit_raw(
        &mut self,
        gen: u64,
        slot: usize,
        qh: &QueueHandle<AppState>,
        id: u32,
    ) -> bool {
        let done = self.commit_raw_inner(gen, slot, qh, id);
        if !done {
            self.release_raw(gen, slot);
        }
        done
    }

    fn commit_raw_inner(
        &mut self,
        gen: u64,
        slot: usize,
        qh: &QueueHandle<AppState>,
        id: u32,
    ) -> bool {
        if gen != self.gen {
            return false;
        }
        let Some((w, h)) = self.conf_px else {
            return false;
        };
        let Some(surface) = self.surface.clone() else {
            return false;
        };
        let Some(buffers) = self.buffers.as_ref() else {
            return false;
        };
        if buffers.w != w || buffers.h != h || slot >= buffers.slots() {
            return false;
        }
        // The wall surface is scale 1 and always painted in full: one damage
        // rect for the whole output.
        let wl = buffers.buffer(slot).clone();
        surface.attach(Some(&wl), 0, 0);
        surface.damage(0, 0, w as i32, h as i32);
        if self.frame_cb.is_none() {
            self.frame_cb = Some(surface.frame(qh, id));
        }
        self.frame_at = Some(Instant::now());
        surface.commit();
        self.change = Change::Nothing;
        true
    }

    /// Give a reserved slot back unused (a stale frame).
    pub fn release_raw(&mut self, gen: u64, slot: usize) {
        if gen != self.gen {
            return;
        }
        if let Some(b) = self.buffers.as_mut() {
            b.mark_free(slot);
        }
    }

    /// Handle a `wl_buffer.release` for a shm slot. Only the buffer set that
    /// is current may free a slot: a late release from a set replaced by a
    /// resize would otherwise free that index in the new set, which can be
    /// the blend thread's reserved slot.
    pub fn release_buffer(&mut self, gen: u64, slot: usize) {
        if gen != self.gen {
            return;
        }
        if let Some(b) = self.buffers.as_mut() {
            b.mark_free(slot);
        }
    }
}

/// A shm slot reserved for another thread to paint.
pub struct RawSlot {
    pub slot: usize,
    pub gen: u64,
    /// The slot's shared mapping, and where the slot starts in it.
    pub mem: std::sync::Arc<memmap2::MmapMut>,
    pub off_px: usize,
    pub w: u32,
    pub h: u32,
}

pub struct Out {
    pub name: String,
    /// Registry name of this output's `wl_output` global (0 when disconnected).
    pub global_name: u32,
    /// The bound `wl_output`, while the compositor advertises it.
    pub output: Option<WlOutput>,
    /// Version the `wl_output` was bound at (0 when disconnected).
    pub ver: u32,
    /// False between `wl_registry.global_remove` and the output's return. The
    /// slot stays in `AppState::outs` so surface ids never move.
    pub connected: bool,
    pub geom_w: u32,
    pub geom_h: u32,
    pub screen_w: u32,
    pub screen_h: u32,
    pub scale: f32,
    pub bar: Surf,
    pub overlay: Surf,
    pub toasts: Surf,
    pub identify: Surf,
    /// The desktop background picture.
    pub wall: Surf,
    /// The right-edge control dashboard.
    pub dashboard: Surf,
    /// Per-output wallpaper state (what is shown, what is decoding, the fade).
    pub wall_state: crate::app::wallpaper::WallOut,
    /// The bar's exclusive zone last sent (0 = overlay / hidden).
    pub bar_zone: i32,
    /// This output's own bar slide for the wallpaper picker (0 = in place,
    /// 1 = away). The picker takes only its own monitor's bar, so it cannot
    /// use the global auto-hide slide.
    pub picker_away: Tween,
    /// The bar's active-workspace pill on this output, for its slide.
    pub ws_pill: crate::bar::widgets::WsPill,
    /// This bar's launcher icon.
    pub launcher_mark: crate::bar::launcher_mark::Mark,
    /// The dashboard's exclusive zone last sent (0 = closed).
    pub dashboard_zone: i32,
    /// Pointer targets from the last frame, in surface coordinates.
    pub bar_hits: Vec<Hit>,
    pub overlay_hits: Vec<Hit>,
    pub toast_hits: Vec<Hit>,
    pub dashboard_hits: Vec<Hit>,
    /// The panel anchor: center x, widget width, and widget y (bar-local).
    pub anchor: Option<(f32, f32, f32)>,
    /// Toast surface extent last requested.
    pub toast_size: (u32, u32),
}

impl Out {
    pub fn new(output: WlOutput, global_name: u32, ver: u32) -> Self {
        Self {
            name: String::new(),
            global_name,
            output: Some(output),
            ver,
            connected: true,
            geom_w: 0,
            geom_h: 0,
            screen_w: 0,
            screen_h: 0,
            scale: 1.0,
            bar: Surf::default(),
            overlay: Surf::default(),
            toasts: Surf::default(),
            identify: Surf::default(),
            wall: Surf::default(),
            dashboard: Surf::default(),
            wall_state: Default::default(),
            bar_zone: -1,
            picker_away: Tween::out_cubic(0.0, crate::config::DUR_SLIDE),
            ws_pill: Default::default(),
            launcher_mark: Default::default(),
            dashboard_zone: 0,
            bar_hits: Vec::new(),
            overlay_hits: Vec::new(),
            toast_hits: Vec::new(),
            dashboard_hits: Vec::new(),
            anchor: None,
            toast_size: (0, 0),
        }
    }

    pub fn sc(&self) -> f32 {
        if self.scale > 0.0 {
            self.scale
        } else {
            1.0
        }
    }

    pub fn surf_mut(&mut self, kind: Kind) -> &mut Surf {
        match kind {
            Kind::Bar => &mut self.bar,
            Kind::Overlay => &mut self.overlay,
            Kind::Toasts => &mut self.toasts,
            Kind::Identify => &mut self.identify,
            Kind::Wall => &mut self.wall,
            Kind::Dashboard => &mut self.dashboard,
        }
    }

    pub fn surf(&self, kind: Kind) -> &Surf {
        match kind {
            Kind::Bar => &self.bar,
            Kind::Overlay => &self.overlay,
            Kind::Toasts => &self.toasts,
            Kind::Identify => &self.identify,
            Kind::Wall => &self.wall,
            Kind::Dashboard => &self.dashboard,
        }
    }

    pub fn dirty_all(&mut self) {
        self.bar.change = Change::Full;
        self.overlay.change = Change::Full;
        self.toasts.change = Change::Full;
        self.identify.change = Change::Full;
        self.dashboard.change = Change::Full;
    }

    /// The compositor removed this output's global: tear its layers down and
    /// leave the slot as an empty placeholder. Keeping the slot (instead of
    /// removing it from `outs`) keeps every other output's surface ids and
    /// wallpaper where they are; `connect` fills it again on return.
    pub fn disconnect(&mut self) {
        for kind in [
            Kind::Bar,
            Kind::Overlay,
            Kind::Toasts,
            Kind::Identify,
            Kind::Wall,
            Kind::Dashboard,
        ] {
            self.surf_mut(kind).destroy();
        }
        // v3+ has a destructor that frees the object on the compositor too;
        // older versions only have the local handle to drop.
        if let Some(output) = self.output.take() {
            if self.ver >= 3 {
                output.release();
            }
        }
        self.ver = 0;
        self.global_name = 0;
        self.connected = false;
        self.name.clear();
        self.geom_w = 0;
        self.geom_h = 0;
        self.screen_w = 0;
        self.screen_h = 0;
        self.scale = 1.0;
        self.bar_zone = -1;
        // The name is gone, so the picker's release cannot find this slot by
        // it: an output that comes back into it must not return with its bar
        // still away.
        self.picker_away.set(0.0);
        self.ws_pill = Default::default();
        self.dashboard_zone = 0;
        self.bar_hits.clear();
        self.overlay_hits.clear();
        self.toast_hits.clear();
        self.dashboard_hits.clear();
        self.anchor = None;
        self.toast_size = (0, 0);
        // Drops the decoded pictures; a return seeds the output afresh.
        self.wall_state = Default::default();
    }

    /// The output is back: fill the slot with a fresh binding.
    pub fn connect(&mut self, output: WlOutput, global_name: u32, ver: u32) {
        *self = Out::new(output, global_name, ver);
    }
}

/// Rounded rectangle as a union of row rects (for hit regions if needed).
pub fn rounded_rects(x: i32, y: i32, w: i32, h: i32, rt: f32, rb: f32) -> Vec<[i32; 4]> {
    if w <= 0 || h <= 0 {
        return Vec::new();
    }
    let inset = |r: f32, row: i32| -> i32 {
        let dy = r - (row as f32 + 0.5);
        (r - (r * r - dy * dy).max(0.0).sqrt()).ceil() as i32
    };
    let (rt, rb) = (
        rt.min(h as f32 / 2.0).max(0.0),
        rb.min(h as f32 / 2.0).max(0.0),
    );
    let (nt, nb) = (rt.ceil() as i32, rb.ceil() as i32);
    let mut v = Vec::new();
    for row in 0..nt {
        let i = inset(rt, row);
        v.push([x + i, y + row, w - 2 * i, 1]);
    }
    if h - nt - nb > 0 {
        v.push([x, y + nt, w, h - nt - nb]);
    }
    for row in 0..nb {
        let i = inset(rb, nb - 1 - row);
        v.push([x + i, y + h - nb + row, w - 2 * i, 1]);
    }
    v.retain(|r| r[2] > 0);
    v
}

/// Read a buffer release's owner id (used by dispatch).
pub fn buffer_owner(data: &crate::wl::shm::BufKey) -> (usize, Kind) {
    unsid(data.surf)
}

#[allow(dead_code)]
fn _assert_fd<T: AsRawFd>() {}

#[cfg(test)]
mod scale_tests {
    use super::Surf;

    /// The dashboard layer's open -> Escape close -> reopen cycle: closing
    /// attaches nothing and forgets the Configure, so a reopen has to ask for
    /// a fresh one before it can draw again.
    #[test]
    fn a_closed_layer_asks_for_a_configure_again_when_reopened() {
        use crate::app::Change;
        let mut s = Surf::default();
        s.scale = 2.0;
        s.resized(404, 688);
        assert_eq!(s.conf, Some((404, 688)));
        assert_eq!(s.conf_px, Some((808, 1376)));
        assert!(!s.unmapped);
        s.unmap(); // Escape closes the sidebar
        assert!(s.unmapped);
        assert_eq!(s.conf, None);
        assert_eq!(s.conf_px, None);
        assert!(
            s.request_map(),
            "a reopen must ask the compositor for a Configure"
        );
        assert!(!s.unmapped);
        assert!(s.conf.is_none());
        s.resized(404, 688); // the compositor's Configure arrives
        assert_eq!(s.conf, Some((404, 688)));
        assert_eq!(s.conf_px, Some((808, 1376)));
        assert_eq!(s.change, Change::Full, "the reopened layer draws");
    }

    /// The loop blocks unless a surface is pending, so a mark on a surface
    /// that cannot draw (never mapped, or unmapped again) must not count.
    #[test]
    fn a_mark_on_a_surface_without_a_configure_is_not_pending() {
        use crate::app::Change;

        let mut s = Surf {
            change: Change::Full,
            ..Surf::default()
        };
        assert!(!s.pending());
        s.resized(10, 10);
        assert!(s.pending());
        s.change = Change::Nothing;
        assert!(!s.pending());
        s.unmap();
        s.change = Change::Full;
        assert!(!s.pending());
    }

    /// The invariant the 2x bug broke: a Configure is logical, the buffer is
    /// logical x output scale, so the compositor maps it back one-to-one.
    #[test]
    fn the_buffer_is_the_logical_size_times_the_output_scale() {
        for s in [1.0f32, 2.0] {
            let mut surf = Surf::default();
            surf.scale = s;
            surf.resized(1920, 1080);
            assert_eq!(surf.conf, Some((1920, 1080)), "Configure size is logical");
            assert_eq!(
                surf.conf_px,
                Some(((1920.0 * s).round() as u32, (1080.0 * s).round() as u32)),
                "buffer is the logical size x {s}"
            );
        }
    }

    #[test]
    fn a_zero_area_change_never_stretches_pending_damage_to_the_origin() {
        use super::{Damage, Rect};
        let card = Rect::new(700, 327, 1100, 800);
        let mut d = Damage {
            pending: vec![Some(card), None],
        };
        // No-op frame on slot 0: repaints exactly the card delta, clears slot
        // 0, and leaves slot 1's pending damage untouched.
        let r = d.frame(0, Rect::new(0, 0, 0, 0));
        assert_eq!(r, card);
        assert_eq!(d.pending[0], None);
        assert_eq!(d.pending[1], None);
        // Next no-op on slot 1: empty repaint, still no origin stretch.
        let r = d.frame(1, Rect::new(0, 0, 0, 0));
        assert_eq!(r, Rect::new(0, 0, 0, 0));
        assert_eq!(d.pending[1], None);
        // A real change still unions and propagates to the other slot.
        let delta = Rect::new(10, 20, 30, 40);
        let r = d.frame(0, delta);
        assert_eq!(r, delta);
        assert_eq!(d.pending[0], None);
        assert_eq!(d.pending[1], Some(delta));
        // A no-op frame on slot 1 while a delta is pending repaints the delta
        // (no stretch to the origin) and clears slot 1.
        let r = d.frame(1, Rect::new(0, 0, 0, 0));
        assert_eq!(r, delta);
        assert_eq!(d.pending[1], None);
        assert_eq!(d.pending[0], None);
    }

    #[test]
    fn scale_one_keeps_the_buffer_and_the_scene_the_same_size() {
        let mut surf = Surf::default();
        surf.resized(380, 620);
        assert_eq!(surf.conf, Some((380, 620)));
        assert_eq!(surf.conf_px, Some((380, 620)));
    }
}
