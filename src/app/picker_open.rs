//! T5: the picker opens as the reverse of choosing. The monitor's own picture
//! shrinks from the whole output into its card, and the slices, name and
//! background come in around it. A close on the way turns the same spring back,
//! so the card grows to the screen again and the panel goes there.
//!
//! [`PickerOpen`] is only the clock and the pixels; where things are at a given
//! moment is [`crate::panels::wallpaper::opening`].

use std::path::PathBuf;

use crate::app::AppState;
use crate::config;
use crate::model::{IconPx, Panel};
use crate::ui::anim::Anim;

/// The spring under the whole opening, about half a second.
const STIFFNESS: f32 = 180.0;
/// The longest step one painted frame advances it, so a late first frame (the
/// layer's Configure, a slow decode on the main loop) is not skipped over.
const MAX_STEP_S: f32 = 1.0 / 30.0;

pub struct PickerOpen {
    pub out: usize,
    /// The card, in carousel space, that the screen shrinks into.
    pub index: isize,
    /// The wallpaper layer's own pixels.
    pub src: IconPx,
    u: Anim,
    /// An apply asked for on the way in: it runs once the card is in its seat.
    queued: Option<(PathBuf, isize)>,
}

impl PickerOpen {
    pub fn new(out: usize, index: isize, src: IconPx) -> Self {
        let mut u = Anim::spring(0.0, STIFFNESS, 1.0)
            .with_eps(0.002)
            .with_vel_eps(0.02);
        u.to(1.0);
        Self {
            out,
            index,
            src,
            u,
            queued: None,
        }
    }

    /// 0 the whole screen, 1 the picker at rest.
    pub fn u(&self) -> f32 {
        self.u.value().clamp(0.0, 1.0)
    }

    pub fn is_active(&self) -> bool {
        self.u.is_active()
    }

    /// The card is in its seat and the picker is all there.
    pub fn arrived(&self) -> bool {
        self.u.target() == 1.0 && !self.u.is_active()
    }

    pub fn reverse(&mut self) {
        self.u.to(0.0);
        self.queued = None;
    }

    pub fn resume(&mut self) {
        self.u.to(1.0);
    }

    /// True when the value changed, the landing frame included.
    fn step(&mut self, dt: f32) -> bool {
        let before = self.u.value();
        self.u
            .step(dt.min(MAX_STEP_S) / config::motion_scale().max(0.01));
        self.u.value() != before
    }
}

impl AppState {
    /// Start the opening, if the monitor's picture is one of the picker's cards
    /// and its pixels are at hand. Otherwise the picker opens as any panel does.
    pub(super) fn start_picker_open(&mut self, out: usize, current: Option<PathBuf>) {
        self.picker_open = None;
        if !config::motion_on() || !self.picker_screen.is_held() {
            return;
        }
        let Some(current) = current else {
            return;
        };
        let Some(index) = self.model.wallpapers.iter().position(|p| *p == current) else {
            return;
        };
        let Some(src) = self.picker_picture(out, &current) else {
            return;
        };
        // The opening is the whole entrance: the panel tween stays at rest.
        self.panel_t.set(1.0);
        self.picker_open = Some(PickerOpen::new(out, index as isize, src));
    }

    /// An apply that lands while the card is still on its way waits for it.
    /// True when it was taken.
    pub(super) fn queue_on_picker_open(&mut self, path: &std::path::Path, index: isize) -> bool {
        match self.picker_open.as_mut() {
            Some(o) if !o.arrived() => {
                o.queued = Some((path.to_path_buf(), index));
                true
            }
            _ => {
                self.picker_open = None;
                false
            }
        }
    }

    pub(super) fn step_picker_open(&mut self, dt: f32) {
        let Some(open) = self.picker_open.as_mut() else {
            return;
        };
        let out = open.out;
        if self.model.panel != Some(Panel::Wallpaper)
            || self.model.panel_out != out
            || !config::motion_on()
        {
            self.picker_open = None;
            return;
        }
        // Nothing painted yet: the whole-screen frame has to be seen first.
        if self
            .outs
            .get(out)
            .is_none_or(|o| o.overlay.prev_items.is_empty())
        {
            return;
        }
        let mut changed = open.step(dt);
        if open.u.target() == 0.0 {
            if !open.is_active() {
                // Back to the screen it came from: the close completes.
                self.picker_open = None;
            }
        } else if open.arrived() {
            if let Some((path, index)) = open.queued.take() {
                self.picker_open = None;
                self.start_picker_fill(out, path, index);
                return;
            }
            // Hand the card to the carousel once its own sharp copy is there,
            // or it would turn soft on arrival.
            let sharp = self
                .model
                .wallpapers
                .get(open.index as usize)
                .map(|p| self.gallery.picture(p))
                .is_some_and(|p| p.sharp.is_some() && p.sharp_t >= 1.0);
            if sharp {
                self.picker_open = None;
                changed = true;
            }
        }
        if changed {
            if let Some(o) = self.outs.get_mut(out) {
                o.overlay.change = crate::app::Change::Full;
            }
        }
    }
}
