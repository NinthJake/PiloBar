//! T30: choosing a picture fills the screen with it.
//!
//! One gesture, in this order and nothing else: the change is committed to the
//! wallpaper layer first, the chosen card grows to the whole output while the
//! chrome and the scrim leave, the layer's crossfade lands underneath the card
//! (the card still covers it), the bar flows in on that one output, and only
//! then does the monitor go back to the workspace it came from and the picker
//! close. The card is never dropped before the layer shows the chosen picture,
//! so there is no seam where it was.
//!
//! The phases are a pure state machine ([`Fill`]) stepped with what the app and
//! the compositor report; [`AppState`] runs the action it returns.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use wayland_protocols_wlr::layer_shell::v1::client::zwlr_layer_surface_v1::KeyboardInteractivity;

use crate::app::surface::FRAME_TIMEOUT;
use crate::app::AppState;
use crate::config;
use crate::model::{IconPx, Panel};
use crate::ui::anim::Anim;
use crate::ui::theme;

/// The phases of one fill, in order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    /// Waiting for the chosen picture at the output's size: it is the card's
    /// source at full screen, and the layer needs the same decode.
    Source,
    /// The card grows to the output rect.
    Grow,
    /// The card covers the output; wait for the layer to show the picture.
    Land,
    /// The bar flows in on the picker's output.
    Bar,
    /// Done: the app gave the monitor back and closed the panel.
    Closed,
}

/// What the app must do after a step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    /// Nothing yet.
    None,
    /// The picture is decoded but the layer has not shown it (a stalled fade):
    /// show it directly, or the card would hand over to the wrong pixels.
    Cut,
    /// Reveal the bar on the picker's output (its slide and its zone).
    Bar,
    /// The layer is under the card: give the monitor back and close.
    Close,
    /// The picture never came (a decode that failed, a held layer): close
    /// without the grow, as any other close path does.
    Abort,
}

/// What the app and the compositor report for one step.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Ready {
    /// The chosen picture is decoded at the output's size.
    pub source: bool,
    /// The wallpaper layer shows the chosen picture: the pixels under the
    /// card are the card's own now.
    pub landed: bool,
    /// The bar's reveal has settled on the picker's output.
    pub bar: bool,
    /// A different picture is now the change on that output (an IPC `next`,
    /// the rotation): the fill has nothing to hand over any more.
    pub superseded: bool,
    /// Motion is on. Off, the whole sequence is one frame.
    pub motion: bool,
    /// The picker's overlay cannot present a frame this loop (its frame
    /// callback is still pending, or it has no Configure yet). The grow
    /// accumulates elapsed time but is only advanced on a loop that paints.
    pub no_frame: bool,
    /// No overlay frame has been committed since the previous step. A Grow
    /// step that already moved must wait for its frame to be painted before
    /// advancing again.
    pub no_paint: bool,
}

/// How long one wait may last before the sequence goes on without what it was
/// waiting for. A decode is well under a second, a fade less than one; a layer
/// held by a fullscreen window is the case this bounds.
pub const WAIT_S: f32 = 4.0;

/// The first Grow step takes one nominal opening slice. When the decode lands
/// after a wait, the main loop may hand the fill the whole wait or a render
/// hitch as one dt; that is not a frame of the grow animation.
const FIRST_GROW_S: f32 = 1.0 / 120.0;
/// Until the card has visibly started moving, each painted frame advances the
/// spring by at most one nominal frame, so a slow paint gap cannot skip the
/// opening frames in painted output.
const OPENING_UNTIL: f32 = 0.20;
const OPENING_STEP_S: f32 = 1.0 / 60.0;

/// One fill: the growing card's progress and the phase it is in.
pub struct Fill {
    phase: Phase,
    grow: Anim,
    /// Seconds spent in the current wait (Source, Land, Bar).
    waited: f32,
    /// How many times the Land wait has asked for a cut in the layer's fade.
    cuts: u8,
    /// The grow changed the value on the last step, so the overlay must be
    /// painted again — the frame that lands changes the value too.
    moved: bool,
    /// The first Grow step has not taken its time slice yet.
    fresh_grow: bool,
    /// Wall time elapsed since the last painted Grow step.
    grow_pending: f32,
    /// A Grow step moved the card and its frame has not been painted yet.
    await_paint: bool,
    /// How long the current move has waited for its paint acknowledgement.
    await_wait: f32,
}

impl Fill {
    pub fn new(motion: bool) -> Self {
        // The card's move is large and brief (~0.5 s): the fast preset with a
        // couple of pixels of tolerance lands there, where the standard one
        // would still be creeping at 0.7 s.
        let s = theme::MOTION_FAST;
        let mut grow = Anim::spring(0.0, s.k, s.zeta)
            .with_eps(0.003)
            .with_vel_eps(0.02);
        if !motion {
            grow.set(1.0);
        } else {
            grow.to(1.0);
        }
        Self {
            phase: Phase::Source,
            grow,
            waited: 0.0,
            cuts: 0,
            moved: false,
            fresh_grow: false,
            grow_pending: 0.0,
            await_paint: false,
            await_wait: 0.0,
        }
    }

    pub fn phase(&self) -> Phase {
        self.phase
    }

    /// The grow's progress, 0..1: the picker scene draws this frame.
    pub fn t(&self) -> f32 {
        self.grow.value().clamp(0.0, 1.0)
    }

    /// Whether the grow changed the value on the last step.
    pub fn take_moved(&mut self) -> bool {
        std::mem::take(&mut self.moved)
    }

    /// Whether the picker's output has stopped being "taken" for the bar: the
    /// bar reserves its strip again from the moment it starts flowing in, so
    /// the workspace switch behind it is already tiled for the bar.
    pub fn bar_shown(&self) -> bool {
        matches!(self.phase, Phase::Bar | Phase::Closed)
    }

    /// Whether the card is off the screen already: the layer landed and the
    /// overlay is gone, while the monitor is still the picker's. From here the
    /// panel is closed and the sequence only has the bar and the restore left.
    pub fn card_off(&self) -> bool {
        matches!(self.phase, Phase::Bar | Phase::Closed)
    }

    pub fn step(&mut self, dt: f32, r: Ready) -> Action {
        self.moved = false;
        if self.phase == Phase::Closed {
            return Action::None;
        }
        if r.superseded {
            // Another change (an IPC next, the rotation) is now what the layer
            // will show: the card's picture is no longer the picture being
            // applied, so there is nothing to hand over — close like a cancel
            // instead of waiting for a landing that can no longer come.
            self.phase = Phase::Closed;
            return Action::Abort;
        }
        if !r.motion {
            // The card is at the output rect, the bar is there and the switch
            // happens now, all in the same frame.
            self.grow.set(1.0);
            self.phase = Phase::Closed;
            return Action::Close;
        }
        self.waited += dt;
        match self.phase {
            Phase::Source => {
                if r.source {
                    self.phase = Phase::Grow;
                    self.waited = 0.0;
                    self.fresh_grow = true;
                    self.grow_pending = 0.0;
                    self.await_paint = false;
                    self.await_wait = 0.0;
                } else if self.waited > WAIT_S {
                    self.phase = Phase::Closed;
                    return Action::Abort;
                }
                Action::None
            }
            Phase::Grow => {
                if r.no_frame {
                    // The spring advances only when its frame can be painted:
                    // otherwise several loop ticks collapse into one skipped
                    // opening frame (the output's frame callback gates paint).
                    // A compositor that never lets a frame through still
                    // releases the gate after the bounded wait.
                    self.grow_pending += dt;
                    if self.grow_pending < FRAME_TIMEOUT.as_secs_f32() {
                        return Action::None;
                    }
                }
                if self.await_paint && r.no_paint {
                    // The previous step's frame is still unpainted (the loop
                    // may step once more after input handling before render):
                    // do not advance twice from one frame. A skipped paint
                    // releases on a bounded wait so growth can never stall.
                    self.grow_pending += dt;
                    self.await_wait += dt;
                    if self.await_wait < FRAME_TIMEOUT.as_secs_f32() {
                        return Action::None;
                    }
                }
                if self.await_paint {
                    self.await_paint = false;
                    self.await_wait = 0.0;
                }
                let grow_dt = if self.fresh_grow {
                    if dt > 0.0 {
                        self.fresh_grow = false;
                        // Discard time accumulated before the first painted
                        // frame; the opening starts at one nominal slice.
                        self.grow_pending = 0.0;
                        FIRST_GROW_S
                    } else {
                        0.0
                    }
                } else {
                    let elapsed = self.grow_pending + dt;
                    self.grow_pending = 0.0;
                    if self.grow.value() < OPENING_UNTIL {
                        elapsed.min(OPENING_STEP_S)
                    } else {
                        elapsed
                    }
                };
                self.moved = self.grow.step(grow_dt);
                if self.moved && self.grow.is_active() {
                    self.await_paint = true;
                    self.await_wait = 0.0;
                }
                if !self.grow.is_active() {
                    // `step` changes the value on the frame the spring lands.
                    self.moved = true;
                    self.grow.set(1.0);
                    self.phase = Phase::Land;
                    self.waited = 0.0;
                }
                Action::None
            }
            Phase::Land => {
                // The card covers the screen and the layer is still fading
                // under it: dropping the card now would show the old picture.
                if r.landed {
                    self.phase = Phase::Bar;
                    self.waited = 0.0;
                    Action::Bar
                } else if self.waited > WAIT_S {
                    if r.source && self.cuts < 2 {
                        // The picture is decoded but the layer has not shown
                        // it: cut straight to it, then look again. Never drop
                        // the card onto pixels that are not its own.
                        self.waited = 0.0;
                        self.cuts += 1;
                        Action::Cut
                    } else {
                        self.phase = Phase::Bar;
                        self.waited = 0.0;
                        Action::Bar
                    }
                } else {
                    Action::None
                }
            }
            Phase::Bar => {
                if r.bar || self.waited > WAIT_S {
                    self.phase = Phase::Closed;
                    Action::Close
                } else {
                    Action::None
                }
            }
            Phase::Closed => Action::None,
        }
    }
}

/// The app's fill: which output and picture, where the chosen card was when
/// the apply started, and the phase machine.
pub struct PickerFill {
    pub out: usize,
    pub path: PathBuf,
    /// The exact window copy the fill draws; the carousel skips only this
    /// index, so other wrapped copies of the same picture stay and fade.
    pub window_index: Option<isize>,
    /// The card's on-screen geometry at the instant of the apply, so a
    /// mid-motion or mid-entrance apply grows from where the card actually is.
    pub start: crate::panels::wallpaper::FillStart,
    pub seq: Fill,
}

/// Whether an Apply may start a fill: the picker is the open panel on that
/// output, no sequence is running, and it is not fading out. A second Apply
/// during a fill and a close that has already started both fall here.
fn may_start(
    active: bool,
    panel: Option<Panel>,
    panel_out: usize,
    out: usize,
    closing: bool,
) -> bool {
    !active && !closing && panel == Some(Panel::Wallpaper) && panel_out == out
}

/// The card index of the picture an apply names, if it is one of the picker's
/// own: only then is there a card to grow. A picture outside the picker's
/// folder has none, so an IPC `set` of it leaves the picker exactly as it was
/// (no fill, nothing half-started).
fn picker_card(wallpapers: &[PathBuf], path: &Path) -> Option<usize> {
    wallpapers.iter().position(|p| p == path)
}

impl AppState {
    /// Enter (or `pilo wallpaper next|set`) on the picker: the change is
    /// already committed to the layer, so the card can grow into it.
    pub fn start_picker_fill(&mut self, out: usize, path: PathBuf, preferred: isize) {
        if !may_start(
            self.picker_fill.is_some(),
            self.model.panel,
            self.model.panel_out,
            out,
            self.panel_closing,
        ) {
            return;
        }
        if !self.picker_screen.is_held() {
            // No takeover to give back (the compositor could not say what the
            // monitor showed): there is nothing to fill into.
            self.close_panel();
            return;
        }
        // The grow starts from the card the user sees: the picture must be one
        // of the picker's, and the first fill frame is that card in the place,
        // size, pan and opacity it has right now — even if the carousel is
        // still travelling to it when Enter is pressed.
        let Some(sel) = picker_card(&self.model.wallpapers, &path) else {
            return;
        };
        let motion = config::motion_on();
        let (sw, sh) = self
            .outs
            .get(out)
            .map(|o| (o.screen_w, o.screen_h))
            .unwrap_or((0, 0));
        let picker = crate::panels::wallpaper::layout(sw, sh);
        let scroll = self.wall_scroll.value();
        let live = motion
            .then(|| {
                self.wall_cards.live_on_stage(
                    sel as isize,
                    self.model.wallpapers.len(),
                    scroll,
                    preferred,
                )
            })
            .flatten();
        // The picker may still be opening (or reopening): capture the card as
        // it is drawn at this panel-tween value, so the first fill frame is
        // that card including its scale, fade, border and shadow.
        let raw = if motion { self.panel_t.value() } else { 1.0 };
        let (window_index, start) = match live {
            Some((index, look)) => (
                Some(index),
                crate::panels::wallpaper::fill_start_entered(
                    &picker,
                    index,
                    scroll,
                    Some(look),
                    raw,
                ),
            ),
            None => (
                None,
                crate::panels::wallpaper::fill_start_entered(
                    &picker,
                    sel as isize,
                    scroll,
                    None,
                    raw,
                ),
            ),
        };
        self.model.wall_sel = sel;
        // Freeze the camera where it was when Enter was pressed (not snapped
        // to the slot): the other cards stay exactly where they were and fade
        // out behind the growing card instead of jumping. The panel tween is
        // frozen too (see `step`), keeping the surround exactly as captured.
        self.wall_scroll.set(scroll);
        self.picker_fill = Some(PickerFill {
            out,
            path,
            window_index,
            start,
            seq: Fill::new(motion),
        });
        self.dirty_all();
        // With motion off the whole sequence is this one call. With motion on
        // the first call leaves the wait (the prefetched picture is already
        // there) and the second moves the card, so the frame Enter is handled
        // in already paints it growing — never a still frame after the press.
        self.step_picker_fill(0.0);
        self.step_picker_fill(1.0 / 60.0);
    }

    /// One step of the fill. Returns whether a sequence is still running.
    pub fn step_picker_fill(&mut self, dt: f32) -> bool {
        let Some(fill) = self.picker_fill.as_ref() else {
            return false;
        };
        // The picker stopped being the open panel another way (another panel
        // replacing it): there is nothing left to sequence. A closed panel is
        // the fill's own doing once the card is off.
        let ours = match self.model.panel {
            Some(Panel::Wallpaper) => self.model.panel_out == fill.out,
            None => fill.seq.card_off(),
            _ => false,
        };
        if !ours {
            self.picker_fill = None;
            return false;
        }
        let out = fill.out;
        let path = fill.path.clone();
        let Some(ws) = self.outs.get(out).map(|o| &o.wall_state) else {
            // The output went away: nothing to fill into and nothing to give
            // back (the takeover is released by the frame loop's own check).
            self.picker_fill = None;
            return false;
        };
        let ready = {
            let landed = ws.shown.as_ref() == Some(&path)
                && ws.blend.is_none()
                && ws.fade.as_ref().is_none_or(|f| !f.is_active());
            // `new_px` is the decode of the change in flight; `shown` covers
            // the case where the picture was already on screen; a preview
            // that landed after Enter is the same picture at the same size.
            let preview = ws
                .preview
                .as_ref()
                .is_some_and(|p| p.path == path && (p.w, p.h) == ws.size);
            let source =
                landed || preview || (ws.want.as_ref() == Some(&path) && ws.new_px.is_some());
            let bar = !self.outs[out].picker_away.is_active()
                && !self.slide.is_active()
                && !self.flare.is_active();
            let overlay = &self.outs[out].overlay;
            let no_frame = overlay.conf_px.is_none()
                || (overlay.frame_cb.is_some()
                    && overlay
                        .frame_at
                        .is_some_and(|t| t.elapsed() <= FRAME_TIMEOUT));
            // A Grow move marks the overlay dirty after stepping; while it
            // stays dirty the move is still unpainted, and once present clears
            // the flag the next step may advance again.
            let no_paint = overlay.change != crate::app::Change::Nothing;
            Ready {
                source,
                landed,
                bar,
                superseded: ws.want.as_ref().is_some_and(|w| w != &path),
                motion: config::motion_on(),
                no_frame,
                no_paint,
            }
        };
        let action = self
            .picker_fill
            .as_mut()
            .map(|f| f.seq.step(dt, ready))
            .unwrap_or(Action::None);
        match action {
            Action::None => {
                let moved = self
                    .picker_fill
                    .as_mut()
                    .is_some_and(|f| f.seq.take_moved());
                if moved {
                    if let Some(o) = self.outs.get_mut(out) {
                        o.overlay.change = crate::app::Change::Full;
                    }
                }
            }
            Action::Cut => {
                // A stalled fade: show the change's picture directly, so the
                // card still hands over to its own pixels. If a blend frame is
                // in flight there is nothing to cut yet; the sequence asks
                // again.
                self.picker_wall_cut(out);
            }
            Action::Bar => {
                // The layer's picture is under the card: the card goes now,
                // in the frame the layer landed (the two are the same pixels),
                // and the bar flows in over the wallpaper.
                self.picker_card_off(out);
                self.picker_bar_in(out);
            }
            Action::Close => self.finish_picker_fill(out, true),
            Action::Abort => self.finish_picker_fill(out, false),
        }
        self.picker_fill.is_some()
    }

    /// A stalled layer fade: forget it and show the change's picture directly
    /// on the next frame, so the card can still hand over to its own pixels.
    /// False when there is nothing to cut to yet (a blend frame in flight).
    fn picker_wall_cut(&mut self, out: usize) -> bool {
        let Some(o) = self.outs.get_mut(out) else {
            return false;
        };
        let ws = &mut o.wall_state;
        if ws.new_px.is_none() || ws.blend.is_some() {
            return false;
        }
        ws.fade = None;
        ws.old_px = None;
        o.wall.change = crate::app::Change::Full;
        self.dirty_all();
        true
    }

    /// The card has become the wallpaper: drop the picker's overlay while the
    /// monitor is still the picker's (its empty named workspace and special
    /// stay until the fill gives them back). The bar can then flow in above
    /// the wallpaper, which a full-screen card would have covered.
    fn picker_card_off(&mut self, out: usize) {
        self.model.panel = None;
        self.panel_closing = false;
        self.model.power_confirm = None;
        self.wall_thumbs.clear();
        self.wall_thumbs_pending.clear();
        for o in &mut self.outs {
            if let Some(layer) = &o.overlay.layer {
                layer.set_keyboard_interactivity(KeyboardInteractivity::None);
            }
        }
        if let Some(o) = self.outs.get_mut(out) {
            o.overlay.change = crate::app::Change::Full;
        }
        self.apply_dashboard_zone();
        self.dirty_all();
    }

    /// Bring the picker's own bar back while the monitor is still the
    /// picker's: it slides in over the empty named workspace with the new
    /// wallpaper, and its zone comes back so the windows behind are already
    /// tiled for it when they arrive.
    fn picker_bar_in(&mut self, out: usize) {
        if let Some(o) = self.outs.get_mut(out) {
            o.picker_away.to(0.0);
            o.bar.change = crate::app::Change::Full;
        }
        self.apply_zones();
        self.dirty_all();
    }

    /// The sequence is over: the monitor goes back (T29's restore, one eval)
    /// and the picker closes in the same frame. `reveal_bar` is false only for
    /// an abort, where the close is the ordinary one.
    pub(crate) fn finish_picker_fill(&mut self, out: usize, reveal_bar: bool) {
        self.picker_fill = None;
        if reveal_bar {
            // The bar is already there in the same frame with motion off.
            if let Some(o) = self.outs.get_mut(out) {
                o.picker_away.set(0.0);
            }
        }
        // The workspace and the special go back before the panel does, so the
        // user's windows never show through a window that is still the
        // picker's.
        self.leave_picker_screen();
        self.close_panel_now();
    }

    /// The chosen picture at the layer's size on `out`, if the layer has it:
    /// the fill's last frame must be exactly these pixels.
    pub fn picker_picture(&self, out: usize, path: &Path) -> Option<IconPx> {
        let o = self.outs.get(out)?;
        let ws = &o.wall_state;
        let (w, h) = ws.size;
        // The picker's prefetch: the same cover-scale of the same picture at
        // the change's size, so it is the change's pixels before it starts.
        if let Some(p) = ws
            .preview
            .as_ref()
            .filter(|p| p.path == path && (p.w, p.h) == (w, h))
        {
            if p.px.len() >= (w * h) as usize {
                return Some(IconPx {
                    w,
                    h,
                    px: p.px.clone(),
                });
            }
        }
        if w == 0 || h == 0 {
            return None;
        }
        let px = fill_source(
            path,
            ws.want.as_deref(),
            ws.new_px.as_ref(),
            ws.shown.as_deref(),
            ws.shown_px.as_ref(),
        )?;
        if px.len() < (w * h) as usize {
            return None;
        }
        Some(IconPx {
            w,
            h,
            px: px.clone(),
        })
    }
}

/// The pixels the fill draws for `path`: the change's own decode when that is
/// the fill's picture, and while it is still coming the same picture that is
/// already on screen — never a different picture's pixels, and never nothing
/// when the picker is applying the picture the monitor already shows.
fn fill_source<'a>(
    path: &Path,
    want: Option<&Path>,
    new_px: Option<&'a Arc<Vec<u32>>>,
    shown: Option<&Path>,
    shown_px: Option<&'a Arc<Vec<u32>>>,
) -> Option<&'a Arc<Vec<u32>>> {
    let shown_is = shown == Some(path);
    let shown_px = shown_px.filter(|_| shown_is);
    if want == Some(path) {
        new_px.or(shown_px)
    } else {
        shown_px
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DT: f32 = 1.0 / 60.0;

    fn ready(source: bool, landed: bool, bar: bool) -> Ready {
        Ready {
            source,
            landed,
            bar,
            motion: true,
            ..Ready::default()
        }
    }

    /// A step with the same report until the phase changes, or `n` steps.
    fn run(f: &mut Fill, r: Ready, n: usize) -> Vec<Action> {
        (0..n).map(|_| f.step(DT, r)).collect()
    }

    #[test]
    fn the_sequence_goes_source_grow_land_bar_close() {
        let mut f = Fill::new(true);
        assert_eq!(f.phase(), Phase::Source);
        // Nothing until the picture is decoded; the picker sits unchanged.
        let seen = run(&mut f, ready(false, false, false), 10);
        assert!(seen.iter().all(|a| *a == Action::None), "{seen:?}");
        assert_eq!(f.phase(), Phase::Source);
        assert_eq!(f.t(), 0.0);
        // The decode arrives: the card grows.
        assert_eq!(f.step(DT, ready(true, false, false)), Action::None);
        assert_eq!(f.phase(), Phase::Grow);
        let mut steps = 0;
        while f.phase() == Phase::Grow && steps < 600 {
            f.step(DT, ready(true, false, false));
            steps += 1;
        }
        assert_eq!(f.phase(), Phase::Land, "the grow ends in under 10 s");
        assert!(
            steps as f32 * DT <= 0.55,
            "the grow settles in ~0.5 s, took {}s",
            steps as f32 * DT
        );
        assert_eq!(f.t(), 1.0, "the card is exactly the output rect");
        // The card covers the screen: the layer has not landed, so nothing
        // may be dropped yet.
        let seen = run(&mut f, ready(true, false, false), 10);
        assert!(seen.iter().all(|a| *a == Action::None), "{seen:?}");
        assert_eq!(f.phase(), Phase::Land);
        // The layer's fade lands: the bar flows in.
        assert_eq!(f.step(DT, ready(true, true, false)), Action::Bar);
        assert_eq!(f.phase(), Phase::Bar);
        // The bar settles: the monitor goes back and the panel closes.
        assert_eq!(f.step(DT, ready(true, true, true)), Action::Close);
        assert_eq!(f.phase(), Phase::Closed);
        // Nothing runs a second time.
        assert_eq!(f.step(DT, ready(true, true, true)), Action::None);
        assert_eq!(f.phase(), Phase::Closed);
    }

    #[test]
    fn the_fill_draws_the_shown_picture_when_that_is_the_one_applied() {
        let a = Arc::new(vec![1u32; 4]);
        let b = Arc::new(vec![2u32; 4]);
        let path = PathBuf::from("/w/a.jpg");
        let other = PathBuf::from("/w/b.jpg");
        // Applying the picture already on screen: its own pixels are the
        // source even before the change's decode exists (the natural Enter on
        // the picker's opening selection).
        let px = fill_source(&path, Some(path.as_path()), None, Some(&path), Some(&a))
            .expect("the shown pixels");
        assert!(Arc::ptr_eq(px, &a));
        // The change's decode wins once it lands.
        let px = fill_source(&path, Some(path.as_path()), Some(&b), Some(&path), Some(&a))
            .expect("the decode");
        assert!(Arc::ptr_eq(px, &b));
        // With no change pending, the shown picture is still the source.
        let px = fill_source(&path, None, None, Some(&path), Some(&a)).expect("the shown pixels");
        assert!(Arc::ptr_eq(px, &a));
        // A change to another picture never draws this one's pixels.
        assert!(fill_source(&other, Some(other.as_path()), None, Some(&path), Some(&a)).is_none());
    }

    #[test]
    fn a_change_that_supersedes_the_fill_closes_it_at_once() {
        // An IPC next or the rotation makes another picture the one the layer
        // will show: waiting for the fill's picture to land would hold a
        // full-screen card on a change that is gone.
        let mut f = Fill::new(true);
        let r = Ready {
            source: true,
            superseded: true,
            motion: true,
            ..Ready::default()
        };
        assert_eq!(f.step(DT, r), Action::Abort);
        assert_eq!(f.phase(), Phase::Closed);
        assert_eq!(f.step(DT, r), Action::None, "and it stays closed");
    }

    #[test]
    fn a_prefetched_picture_moves_the_card_on_the_first_frame() {
        let mut f = Fill::new(true);
        assert_eq!(f.step(0.0, ready(true, false, false)), Action::None);
        assert_eq!(
            f.phase(),
            Phase::Grow,
            "no wait: the picture was already decoded"
        );
        assert_eq!(f.t(), 0.0);
        f.step(1.0 / 60.0, ready(true, false, false));
        assert!(f.t() > 0.0, "the card is moving on the next frame");
        assert!(f.take_moved(), "and that frame is painted");
    }

    #[test]
    fn growth_starts_near_zero_after_a_decode_wait() {
        let mut f = Fill::new(true);
        // A long decode wait leaves the grow animation untouched.
        for _ in 0..40 {
            f.step(1.0 / 120.0, ready(false, false, false));
        }
        assert_eq!(f.t(), 0.0);
        // The decode lands on a step whose dt is the accumulated wait/hitch.
        assert_eq!(f.step(0.19, ready(true, false, false)), Action::None);
        assert_eq!(f.phase(), Phase::Grow);
        assert_eq!(f.t(), 0.0, "the transition frame is still the start pose");
        // The next painted frame consumes at most one frame of spring time,
        // not the accumulated dt that woke the loop.
        assert_eq!(f.step(0.05, ready(true, false, false)), Action::None);
        let first = f.t();
        assert!(first > 0.0 && first < 0.03, "first growth step: {first}");
        assert!(f.take_moved(), "the first growth frame is painted");
        // Thereafter it advances monotonically and lands on the output.
        let mut prev = first;
        let mut frames = 1;
        while f.phase() == Phase::Grow && frames < 200 {
            f.step(DT, ready(true, false, false));
            if f.phase() == Phase::Grow {
                assert!(f.t() >= prev, "monotonic at frame {frames}");
                prev = f.t();
            }
            frames += 1;
        }
        assert_eq!(f.phase(), Phase::Land);
        assert_eq!(f.t(), 1.0);
    }

    #[test]
    fn growth_waits_for_a_painted_frame_and_does_not_skip_its_opening() {
        let waiting = Ready {
            source: true,
            motion: true,
            no_frame: true,
            ..Ready::default()
        };
        let mut f = Fill::new(true);
        // The decode wait runs through loops whose overlay frame is gated.
        for _ in 0..24 {
            f.step(
                0.008,
                Ready {
                    source: false,
                    motion: true,
                    no_frame: true,
                    ..Ready::default()
                },
            );
        }
        // Source arrives while the overlay still cannot paint.
        f.step(
            0.008,
            Ready {
                source: false,
                ..waiting
            },
        );
        for _ in 0..3 {
            f.step(0.008, waiting);
        }
        assert_eq!(f.phase(), Phase::Grow);
        assert_eq!(f.t(), 0.0, "unpainted loops do not advance the spring");
        // The first painted growth frame starts near zero, not after the wait.
        f.step(0.008, ready(true, false, false));
        let first = f.t();
        assert!(first > 0.0 && first < 0.03, "first painted step: {first}");
        assert!(f.take_moved());
        // Between paints the elapsed time is collected, then applied once on
        // the next painted frame, so the animation keeps real-time pacing.
        for _ in 0..3 {
            f.step(0.008, waiting);
            assert_eq!(f.t(), first, "no unpainted advance");
        }
        f.step(0.008, ready(true, false, false));
        let second = f.t();
        assert!(second > first, "the next painted frame moves on");
        assert!(f.take_moved());
        assert_eq!(f.phase(), Phase::Grow);
    }

    #[test]
    fn a_grow_move_is_not_consumed_twice_before_its_frame_is_painted() {
        let mut f = Fill::new(true);
        // Source lands with a prefetched picture during event handling: the
        // transition frame does not move yet.
        assert_eq!(f.step(0.0, ready(true, false, false)), Action::None);
        assert_eq!(f.phase(), Phase::Grow);
        // The second input-path step moves the card once.
        assert_eq!(f.step(1.0 / 60.0, ready(true, false, false)), Action::None);
        let first = f.t();
        assert!(first > 0.0 && first < 0.03, "opening step: {first}");
        assert!(f.take_moved());
        // Before render, the main loop steps the fill again with no new frame
        // committed; the spring must not advance a second time.
        let mut unpainted = ready(true, false, false);
        unpainted.no_paint = true;
        assert_eq!(f.step(0.016, unpainted), Action::None);
        assert_eq!(f.t(), first, "the same move is not counted twice");
        assert!(!f.take_moved());
        // After the frame is committed, the elapsed time advances once.
        assert_eq!(f.step(0.016, ready(true, false, false)), Action::None);
        assert!(f.t() > first);
        assert!(f.take_moved());
    }

    #[test]
    fn paint_ack_survives_repeated_misaligned_wakes() {
        // Vary how many pre-render steps occur after each move; none may
        // consume the move twice, and every painted step advances once.
        for pre_steps in [1usize, 2, 3, 0] {
            let mut f = Fill::new(true);
            assert_eq!(f.step(0.0, ready(true, false, false)), Action::None);
            let mut unpainted = ready(true, false, false);
            unpainted.no_paint = true;
            let mut last = 0.0;
            for _ in 0..6 {
                if pre_steps > 0 {
                    for _ in 0..pre_steps {
                        f.step(0.01, unpainted);
                        if last > 0.0 {
                            assert_eq!(f.t(), last, "pre-render step must not move");
                        }
                    }
                    f.take_moved();
                }
                f.step(0.02, ready(true, false, false));
                let now = f.t();
                assert!(now > last, "painted step advances (pre={pre_steps})");
                last = now;
            }
        }
    }

    #[test]
    fn a_skipped_paint_cannot_stall_the_growth() {
        let mut f = Fill::new(true);
        assert_eq!(f.step(0.0, ready(true, false, false)), Action::None);
        // First move marks the frame awaiting paint.
        assert_eq!(f.step(0.02, ready(true, false, false)), Action::None);
        let first = f.t();
        assert!(first > 0.0);
        assert!(f.await_paint);
        // If the paint never lands, the bounded wait releases the gate.
        let mut unpainted = ready(true, false, false);
        unpainted.no_paint = true;
        let mut elapsed = 0.0;
        let mut released = false;
        while elapsed < 0.2 {
            f.step(0.02, unpainted);
            elapsed += 0.02;
            if f.t() > first {
                released = true;
                break;
            }
        }
        assert!(released, "growth advanced after the paint wait timed out");
        assert!(elapsed >= FRAME_TIMEOUT.as_secs_f32() - 0.01);
        // The frame-callback gate has the same bounded release.
        let mut g = Fill::new(true);
        assert_eq!(g.step(0.0, ready(true, false, false)), Action::None);
        let mut blocked = ready(true, false, false);
        blocked.no_frame = true;
        let mut waited = 0.0;
        while waited < 0.2 && g.t() == 0.0 {
            g.step(0.02, blocked);
            waited += 0.02;
        }
        assert!(g.t() > 0.0, "no-frame gate releases after {waited}s");
    }

    #[test]
    fn slow_painted_frames_cannot_skip_the_opening() {
        let mut f = Fill::new(true);
        assert_eq!(f.step(0.0, ready(true, false, false)), Action::None);
        assert_eq!(f.phase(), Phase::Grow);
        // Each painted frame follows a slow ~70ms paint gap.
        assert_eq!(f.step(0.07, ready(true, false, false)), Action::None);
        let first = f.t();
        assert!(first > 0.0 && first < 0.03, "first painted step: {first}");
        assert_eq!(f.step(0.07, ready(true, false, false)), Action::None);
        let second = f.t();
        assert!(
            second > first && second < 0.11,
            "second opening step: {second}"
        );
        assert_eq!(f.step(0.07, ready(true, false, false)), Action::None);
        let third = f.t();
        assert!(
            third > second && third < 0.22,
            "third opening step: {third}"
        );
    }

    #[test]
    fn motion_off_closes_in_one_step() {
        let mut f = Fill::new(false);
        assert_eq!(f.t(), 1.0, "the card is at the output rect at once");
        let instant = Ready {
            motion: false,
            ..Ready::default()
        };
        assert_eq!(f.step(DT, instant), Action::Close);
        assert_eq!(f.phase(), Phase::Closed);
    }

    #[test]
    fn a_picture_that_never_comes_closes_without_the_grow() {
        let mut f = Fill::new(true);
        let mut steps = 0.0;
        let mut action = Action::None;
        while action == Action::None && steps < 10.0 {
            action = f.step(DT, ready(false, false, false));
            steps += DT;
        }
        assert_eq!(action, Action::Abort, "after {steps}s");
        assert_eq!(f.phase(), Phase::Closed);
        assert!(steps >= WAIT_S, "it waits for the picture first");
    }

    #[test]
    fn a_layer_that_never_lands_asks_for_a_cut_before_dropping_the_card() {
        // The picture is decoded but the layer never shows it (a stalled
        // fade): the sequence asks for a cut twice, then closes anyway.
        let mut f = Fill::new(true);
        f.step(DT, ready(true, false, false));
        assert_eq!(f.phase(), Phase::Grow);
        let mut actions = Vec::new();
        let mut n = 0;
        while n < 20_000 {
            let a = f.step(DT, ready(true, false, false));
            if a != Action::None {
                actions.push(a);
            }
            n += 1;
            if f.phase() == Phase::Bar {
                break;
            }
        }
        assert_eq!(actions, vec![Action::Cut, Action::Cut, Action::Bar]);
        assert_eq!(f.phase(), Phase::Bar);
        assert!(
            n as f32 * DT > 3.0 * WAIT_S - 0.1,
            "three waits, one per attempt: {}s",
            n as f32 * DT
        );
    }

    #[test]
    fn a_layer_with_nothing_to_cut_to_gives_up_after_one_wait() {
        // No decode: there is no picture to cut to, so the card hands over to
        // whatever the layer shows rather than waiting forever.
        let mut f = Fill::new(true);
        f.step(DT, ready(true, false, false));
        let mut action = Action::None;
        let mut n = 0;
        while action == Action::None && n < 10_000 {
            action = f.step(DT, ready(false, false, false));
            n += 1;
        }
        assert_eq!(action, Action::Bar);
        assert!(n as f32 * DT < WAIT_S + 1.0);
    }

    #[test]
    fn the_bar_zone_comes_back_when_the_bar_starts_in() {
        let mut f = Fill::new(true);
        assert!(!f.bar_shown(), "the picker owns the bar's strip");
        assert!(!f.card_off(), "the card still covers the screen");
        // Source → Grow → Land, then the layer lands and the bar is asked in.
        f.step(DT, ready(true, false, false));
        while f.phase() == Phase::Grow {
            f.step(DT, ready(true, false, false));
        }
        assert_eq!(f.step(DT, ready(true, true, false)), Action::Bar);
        assert!(f.bar_shown(), "the bar takes its strip as it flows in");
        assert!(f.card_off(), "and the card is gone by then");
    }

    #[test]
    fn a_picture_outside_the_pickers_folder_has_no_card_to_grow() {
        let list = vec![PathBuf::from("/w/a.jpg"), PathBuf::from("/w/b.jpg")];
        assert_eq!(picker_card(&list, Path::new("/w/b.jpg")), Some(1));
        // `pilo wallpaper set` of a picture the picker does not show: it is
        // applied to the layer, and the picker stays where it was.
        assert_eq!(picker_card(&list, Path::new("/elsewhere/c.jpg")), None);
    }

    #[test]
    fn one_sequence_at_a_time_and_not_while_closing() {
        // Apply on the open picker's output: the one place a fill may start.
        assert!(may_start(false, Some(Panel::Wallpaper), 1, 1, false));
        // A second Apply while the first sequence runs.
        assert!(!may_start(true, Some(Panel::Wallpaper), 1, 1, false));
        // A close that has already started.
        assert!(!may_start(false, Some(Panel::Wallpaper), 1, 1, true));
        // Another panel, another output, nothing open.
        assert!(!may_start(false, Some(Panel::Dashboard), 1, 1, false));
        assert!(!may_start(false, Some(Panel::Wallpaper), 0, 1, false));
        assert!(!may_start(false, None, 1, 1, false));
    }
}
