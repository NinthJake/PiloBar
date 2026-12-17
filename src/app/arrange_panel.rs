//! Pointer and clock handling for the arrange overlay (`Panel::Arrange`).
//! The drag itself is `crate::arrange::DisplayDrag`, shared with the settings
//! window's Displays page.

use crate::app::{AppState, Change};
use crate::arrange::DisplayDrag;
use crate::model::Panel;

impl AppState {
    fn arrange_open(&self) -> bool {
        self.model.panel == Some(Panel::Arrange) && !self.panel_closing
    }

    fn arrange_dirty(&mut self) {
        let idx = self.model.panel_out;
        if let Some(o) = self.outs.get_mut(idx) {
            o.overlay.change = Change::Full;
        }
    }

    /// A press on a monitor card starts its drag. True when it did.
    pub fn arrange_press(&mut self, i: usize, x: f32, y: f32) -> bool {
        if !self.arrange_open() {
            return false;
        }
        let Some(map) = crate::panels::arrange::rest_map(self, self.model.panel_out) else {
            return false;
        };
        self.arrange_notice.clear();
        self.arrange_drag = DisplayDrag::start(self, i, x, y, map);
        self.arrange_dirty();
        self.arrange_drag.is_some()
    }

    pub fn arrange_motion(&mut self, x: f32, y: f32) {
        if let Some(mut d) = self.arrange_drag.take() {
            // The monitor unplugged mid-drag: the index may now be another.
            if d.gone(self) {
                self.arrange_dirty();
                return;
            }
            d.motion(self, x, y);
            self.arrange_drag = Some(d);
            self.arrange_dirty();
        }
    }

    /// Drop the held monitor. True when a drag was in progress.
    pub fn arrange_release(&mut self) -> bool {
        let Some(d) = self.arrange_drag.take() else {
            return false;
        };
        if let Some(done) = d.finish(self) {
            self.arrange_notice = done.notice.clone();
            self.commit_dropped(&done);
        }
        self.arrange_dirty();
        true
    }

    /// Show a drop's layout at once, in the shared compositor state too (the
    /// frame loop would otherwise put the old positions back on its next
    /// sync), and ask for the real state to confirm it. A monitor move sends
    /// no event of its own, so the confirmation is requested explicitly.
    pub fn commit_dropped(&mut self, done: &crate::arrange::Dropped) {
        let apply = |monitors: &mut Vec<crate::services::compositor::Monitor>| {
            for (i, (x, y)) in &done.moved {
                if let Some(m) = monitors.get_mut(*i) {
                    m.x = *x;
                    m.y = *y;
                }
            }
        };
        if let Ok(mut s) = self.comp_state.lock() {
            apply(&mut s.monitors);
        }
        apply(&mut self.model.comp.monitors);
        if let Some(b) = self.comp_backend.as_ref() {
            b.refresh_soon();
        }
        self.dirty_all();
    }

    /// Escape cancels a drag in progress; true when it did.
    pub fn arrange_cancel(&mut self) -> bool {
        if self.arrange_drag.take().is_some() {
            self.arrange_dirty();
            return true;
        }
        false
    }

    /// Frame-clock step: ease the cards and start making room after a hold.
    pub fn arrange_step(&mut self) {
        if self.model.panel != Some(Panel::Arrange) {
            self.arrange_drag = None;
            self.arrange_notice.clear();
            return;
        }
        if let Some(mut d) = self.arrange_drag.take() {
            if d.gone(self) {
                self.arrange_dirty();
                return;
            }
            let moving = d.animate(self);
            self.arrange_drag = Some(d);
            if moving {
                self.arrange_dirty();
            }
        }
    }
}
