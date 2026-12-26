//! Pointer and keyboard input: hit testing, hover, clicks, launcher typing.

use std::time::Instant;

use crate::app::surface::{unsid, Hit, Kind};
use crate::app::AppState;
use crate::model::{DashFocus, DashPage, Panel, Target};
use crate::services;
use crate::services::compositor;
use crate::ui::render::fb::Rect;
use crate::ui::theme::{Feedback, Layer, StateLayers};

#[derive(Clone, Debug, PartialEq)]
pub enum Key {
    Text(String),
    Enter,
    Escape,
    Backspace,
    Delete,
    Left,
    Right,
    Up,
    Down,
    Tab,
    BackTab,
    Home,
    End,
    PageUp,
    PageDown,
    BackWord,
    BackAll,
    /// Ctrl+P: pin in the launcher, Up anywhere else.
    Pin,
}

#[derive(Default)]
pub struct Input {
    /// Surface under the pointer: output index + kind.
    pub active: Option<(usize, Kind)>,
    /// Pointer position in that surface's coordinates.
    pub pos: (f32, f32),
    pub hover: Option<Target>,
    layers: StateLayers<(usize, Kind, Target)>,
    pub pressed: Option<(Target, Rect, u32, (f32, f32))>,
    /// A slider is dragged: updates follow motion, not clicks.
    pub dragging_volume: bool,
    pub dragging_mic: bool,
    pub dragging_brightness: bool,
    /// A settings-sidebar slider is dragged.
    pub dragging_set: Option<crate::settings_window::SliderKey>,
    /// The pointer is on the settings toplevel.
    pub settings: bool,
}

impl Input {
    /// The launcher's list was replaced: its targets are indices into the old
    /// one, so neither the hover nor a fading veil may carry over. The next
    /// committed frame says what is under the pointer now.
    pub(crate) fn forget_launcher_entries(&mut self) {
        fn entry(t: &Target) -> bool {
            matches!(
                t,
                Target::Launch(_)
                    | Target::LaunchAction(..)
                    | Target::LaunchPin(_)
                    | Target::LaunchAll
            )
        }
        if self.hover.as_ref().is_some_and(entry) {
            self.hover = None;
        }
        self.layers.retain(|(_, _, t)| !entry(t));
    }

    /// A frame committed on `surface` may have moved something else under a
    /// still pointer, so the hover has to be read again from its hits.
    pub(crate) fn follows(&self, surface: (usize, Kind), panel: Option<Panel>) -> bool {
        let moves = match surface.1 {
            Kind::Dashboard => true,
            Kind::Overlay => panel == Some(Panel::Launcher),
            _ => false,
        };
        moves && self.active == Some(surface)
    }
}

fn contains(r: Rect, x: f32, y: f32) -> bool {
    x >= r.x as f32 && x < r.right() as f32 && y >= r.y as f32 && y < r.bottom() as f32
}

fn pick_hit(hits: &[Hit], x: f32, y: f32, scale: f32) -> Option<&Hit> {
    hits.iter().rev().find(|h| {
        let r = h.rect;
        if !contains(r, x, y) {
            return false;
        }
        let Target::WallPick(_, _, bits) = h.target else {
            return true;
        };
        // Match blit_cover's scanline mask. A transparent corner lets the
        // next image in reverse paint order receive the click.
        let px = |v: u32| (v as f32 * scale).round();
        let skew = f32::from_bits(bits) * scale;
        let t = ((y * scale).floor() - px(r.y) + 0.5) / (px(r.bottom()) - px(r.y));
        let left = px(r.x) + skew * (1.0 - t);
        let width = (px(r.right()) - px(r.x) - skew).max(1.0);
        let column = (x * scale).floor();
        column >= left.floor() && column < left + width
    })
}

fn same_target(a: &Target, b: &Target) -> bool {
    match (a, b) {
        // A moving card can change skew between press and release.
        (Target::WallPick(i, k, _), Target::WallPick(j, l, _)) => i == j && k == l,
        _ => a == b,
    }
}

#[derive(Debug, PartialEq)]
enum LauncherEdit {
    Changed,
    Erase,
    Ignored,
}

#[test]
fn erasing_an_empty_launcher_query_is_not_an_edit() {
    let mut q = String::from("a");
    let back = Key::Backspace;
    assert_eq!(AppState::launcher_edit(&mut q, &back), LauncherEdit::Changed);
    assert_eq!(q, "");
    for k in [Key::Backspace, Key::BackWord, Key::BackAll] {
        assert_eq!(AppState::launcher_edit(&mut q, &k), LauncherEdit::Erase);
    }
    assert_eq!(AppState::launcher_edit(&mut q, &Key::Down), LauncherEdit::Ignored);
}

#[test]
fn edit_text_accepts_a_typed_space() {
    let mut s = String::from("My Home");
    assert!(AppState::edit_text(&mut s, &Key::Text(" ".into())));
    assert_eq!(s, "My Home ");
}

#[test]
fn a_new_launcher_list_drops_the_old_hover_and_reads_it_again() {
    let mut input = Input {
        active: Some((0, Kind::Overlay)),
        hover: Some(Target::Launch(2)),
        ..Input::default()
    };
    let old = (0, Kind::Overlay, Target::Launch(2));
    let other = (0, Kind::Bar, Target::Launcher);
    for key in [&old, &other] {
        let hover = Some((key.clone(), Layer::Hover));
        input.layers.step(hover, 1.0, 0.0, |_| {});
        assert!(input.layers.get(key).0 > 0.0);
        if key == &old {
            input.forget_launcher_entries();
            assert_eq!(input.hover, None);
            assert_eq!(input.layers.get(key).0, 0.0, "no veil on the new index 2");
        }
    }
    input.forget_launcher_entries();
    assert!(
        input.layers.get(&other).0 > 0.0,
        "the bar's is not the list's"
    );

    assert!(input.follows((0, Kind::Overlay), Some(Panel::Launcher)));
    assert!(!input.follows((1, Kind::Overlay), Some(Panel::Launcher)));
    assert!(!input.follows((0, Kind::Overlay), Some(Panel::Calendar)));
    input.active = None;
    assert!(!input.follows((0, Kind::Overlay), Some(Panel::Launcher)));
}

#[test]
fn slanted_picker_corners_pass_clicks_to_the_visible_copy() {
    use crate::panels::wallpaper::layout;
    let g = layout(1920, 1080);
    let hits = [-1isize, 1, 0].map(|index| {
        let slot = g.slot(index as f32);
        Hit {
            rect: g.card_box(&slot),
            target: Target::WallPick(index.unsigned_abs(), index, slot.skew.to_bits()),
        }
    });
    // Inside the centre card's box but outside its slant: its top left and
    // bottom right corners belong to the neighbours reaching under them.
    let (centre, side) = (hits[2].rect, hits[0].rect);
    let left = (centre.x as f32 + 8.0, side.y as f32 + 4.0);
    let right = (centre.right() as f32 - 8.0, side.bottom() as f32 - 4.0);
    assert!(contains(centre, left.0, left.1));
    for scale in [1.0, 2.0, 4.0] {
        assert_eq!(pick_hit(&hits, left.0, left.1, scale), Some(&hits[0]));
        assert_eq!(pick_hit(&hits, right.0, right.1, scale), Some(&hits[1]));
        let inside = pick_hit(&hits, centre.x as f32 + 90.0, g.cy, scale);
        assert_eq!(inside, Some(&hits[2]));
    }
    assert!(same_target(&hits[0].target, &Target::WallPick(1, -1, 0)));
    assert!(!same_target(&hits[0].target, &hits[1].target));
}

impl AppState {
    pub fn bar_feedback(&self, idx: usize, target: &Target) -> Feedback {
        self.input.layers.get(&(idx, Kind::Bar, target.clone()))
    }

    pub fn panel_feedback(&self, target: &Target) -> Feedback {
        let kind = if self.model.panel == Some(Panel::Dashboard) {
            Kind::Dashboard
        } else {
            Kind::Overlay
        };
        self.input
            .layers
            .get(&(self.model.panel_out, kind, target.clone()))
    }

    pub fn toast_feedback(&self, out_idx: usize, target: &Target) -> Feedback {
        self.input
            .layers
            .get(&(out_idx, Kind::Toasts, target.clone()))
    }

    pub(super) fn feedback_active(&self) -> bool {
        self.input.layers.active()
    }

    pub(super) fn step_feedback(&mut self, dt: f32, scale: f32) {
        let current =
            self.input
                .active
                .zip(self.input.hover.as_ref())
                .and_then(|((idx, kind), target)| {
                    let picker_footer = matches!(
                        target,
                        Target::WallAuto | Target::WallShuffle | Target::WallInterval
                    );
                    if matches!(target, Target::ClosePanel | Target::PanelBody)
                        || (kind == Kind::Overlay
                            && self.model.panel == Some(Panel::Wallpaper)
                            && !picker_footer)
                    {
                        return None;
                    }
                    let pressed = self.input.pressed.as_ref().is_some_and(|p| &p.0 == target);
                    Some((
                        (idx, kind, target.clone()),
                        if pressed {
                            Layer::Pressed
                        } else {
                            Layer::Hover
                        },
                    ))
                });
        self.input
            .layers
            .step(current, dt, scale, |(idx, kind, _)| {
                if let Some(out) = self.outs.get_mut(*idx).filter(|o| o.connected) {
                    let surf = out.surf_mut(*kind);
                    if surf.conf.is_some() && !surf.unmapped {
                        surf.change = crate::app::Change::Full;
                    }
                }
            });
    }

    fn hits_for(&self, idx: usize, kind: Kind) -> &[Hit] {
        let Some(out) = self.outs.get(idx) else {
            return &[];
        };
        match kind {
            Kind::Bar => &out.bar_hits,
            Kind::Overlay => &out.overlay_hits,
            Kind::Toasts => &out.toast_hits,
            Kind::Dashboard => &out.dashboard_hits,
            Kind::Identify | Kind::Wall => &[],
        }
    }

    fn hit_at(&self, idx: usize, kind: Kind, x: f32, y: f32) -> Option<Hit> {
        let scale = self.outs.get(idx)?.overlay.scale;
        pick_hit(self.hits_for(idx, kind), x, y, scale).cloned()
    }

    fn active_hit(&self) -> Option<Hit> {
        let (idx, kind) = self.input.active?;
        self.hit_at(idx, kind, self.input.pos.0, self.input.pos.1)
    }

    pub(crate) fn update_hover(&mut self) {
        let hit = self.active_hit().map(|h| h.target);
        if hit != self.input.hover {
            self.input.hover = hit.clone();
            if let Some((idx, kind)) = self.input.active {
                match kind {
                    Kind::Bar => {
                        if let Some(o) = self.outs.get_mut(idx) {
                            o.bar.change = crate::app::Change::Full;
                        }
                    }
                    Kind::Overlay => {
                        if let Some(o) = self.outs.get_mut(idx) {
                            o.overlay.change = crate::app::Change::Full;
                        }
                    }
                    Kind::Toasts => self.update_toast_hover(),
                    Kind::Dashboard => {
                        if let Some(o) = self.outs.get_mut(idx) {
                            o.dashboard.change = crate::app::Change::Full;
                        }
                    }
                    Kind::Identify | Kind::Wall => {}
                }
            }
        }
    }

    fn update_toast_hover(&mut self) {
        let hovered = match self.input.hover {
            Some(Target::NotifClose(i))
            | Some(Target::NotifDefault(i))
            | Some(Target::NotifAction(i, _)) => Some(i),
            _ => None,
        };
        let mut changed = false;
        for (i, t) in self.model.toasts.iter_mut().enumerate() {
            let want = hovered == Some(i);
            if t.hovered != want {
                t.hovered = want;
                // Pausing restarts the full timeout when the pointer leaves.
                if !want {
                    t.at = Instant::now();
                }
                changed = true;
            }
        }
        if changed {
            self.dirty_all();
        }
    }

    pub fn on_enter(&mut self, id: u32, x: f64, y: f64) {
        if id == crate::settings_window::SID {
            self.input.settings = true;
            self.input.pos = (x as f32, y as f32);
            if let Some(mut w) = self.settings_win.take() {
                w.on_enter(self, x as f32, y as f32);
                self.settings_win = Some(w);
            }
            return;
        }
        let (idx, kind) = unsid(id);
        self.input.active = Some((idx, kind));
        self.input.pos = (x as f32, y as f32);
        match kind {
            Kind::Bar => {
                // While the picker owns a screen, a hover must not bring the
                // bar back: `leave_picker_screen` puts back exactly the bar
                // state that was there (reveal if it was up, hidden if not).
                if !self.picker_screen.hides_bar() {
                    self.reveal();
                }
                // The visit takes over from `bar open`: leaving hides again.
                self.bar_held = false;
                self.hide_at = None;
            }
            Kind::Overlay => {
                self.hide_at = None;
            }
            Kind::Toasts => {
                self.update_toast_hover();
            }
            Kind::Dashboard => {
                self.hide_at = None;
            }
            Kind::Identify => {
                self.hide_at = None;
            }
            Kind::Wall => {}
        }
        self.update_hover();
    }

    pub fn on_leave(&mut self, id: Option<u32>) {
        let Some(id) = id else { return };
        if id == crate::settings_window::SID {
            self.input.settings = false;
            if let Some(mut w) = self.settings_win.take() {
                w.on_leave();
                self.settings_win = Some(w);
            }
            return;
        }
        let (idx, kind) = unsid(id);
        if self.input.active == Some((idx, kind)) {
            self.input.active = None;
            self.input.hover = None;
            self.input.dragging_volume = false;
            self.input.dragging_mic = false;
            self.input.dragging_brightness = false;
            if self.input.dragging_set.take().is_some() {
                crate::settings::save_now();
            }
            if kind == Kind::Overlay {
                // The pointer left the overview with a card held: cancel the
                // drag instead of leaving its ghost behind.
                self.cancel_ws_drag();
            }
        }
        match kind {
            Kind::Bar => self.schedule_hide(),
            Kind::Dashboard => {
                // The pointer left the sidebar: treat it like leaving a panel.
                self.schedule_hide();
            }
            Kind::Overlay => {
                if idx == self.model.panel_out {
                    self.gallery.left();
                }
                // Moving from the panel to the bar is normal; only schedule
                // hiding when the pointer is really gone.
                self.schedule_hide();
            }
            Kind::Toasts => {
                for t in &mut self.model.toasts {
                    t.hovered = false;
                    t.at = Instant::now();
                }
                self.dirty_all();
            }
            Kind::Identify | Kind::Wall => {}
        }
    }

    pub fn on_motion(&mut self, x: f64, y: f64) {
        if self.input.settings {
            self.input.pos = (x as f32, y as f32);
            if let Some(mut w) = self.settings_win.take() {
                w.on_motion(self, x as f32, y as f32);
                self.settings_win = Some(w);
            }
            return;
        }
        self.input.pos = (x as f32, y as f32);
        self.gallery_pointer(self.input.pos);
        if self.input.dragging_volume {
            if let Some((Target::VolSlider, rect, _, _)) = self.input.pressed {
                let v = ((x as f32 - rect.x as f32) / rect.w.max(1) as f32).clamp(0.0, 1.0);
                self.model.audio.volume = v;
                services::request_volume(v, &self.services);
                self.dirty_all();
            }
        }
        if self.input.dragging_mic {
            if let Some((Target::MicSlider, rect, _, _)) = self.input.pressed {
                let v = ((x as f32 - rect.x as f32) / rect.w.max(1) as f32).clamp(0.0, 1.0);
                self.model.audio.mic_volume = v;
                services::request_mic_volume(v, &self.services);
                self.dirty_all();
            }
        }
        if let Some(k) = self.input.dragging_set {
            if let Some((Target::Set(_), rect, _, _)) = self.input.pressed {
                self.set_slider_at(k, rect, x as f32);
            }
        }
        if self.input.dragging_brightness {
            if let Some((Target::DashBright, rect, _, _)) = self.input.pressed {
                let p = (((x as f32 - rect.x as f32) / rect.w.max(1) as f32) * 100.0)
                    .clamp(0.0, 100.0) as u32;
                self.model.brightness.percent = p;
                services::brightness_set(&self.services, p, false);
                self.dirty_all();
            }
        }
        if self.arrange_drag.is_some() {
            self.arrange_motion(x as f32, y as f32);
        }
        if self.ws_drag.is_some() {
            self.ws_drag_motion(x as f32, y as f32);
        }
        self.update_hover();
    }

    pub fn on_press(&mut self, button: u32) {
        if let Some((_, Kind::Identify)) = self.input.active {
            self.identify_until = None;
            self.dirty_all();
            return;
        }
        if self.input.settings {
            if let Some(mut w) = self.settings_win.take() {
                w.on_press(self, self.input.pos.0, self.input.pos.1, button);
                self.settings_win = Some(w);
            }
            return;
        }
        if let Some(hit) = self.active_hit() {
            if let Target::ArrangeMon(i) = hit.target {
                if self.arrange_press(i, self.input.pos.0, self.input.pos.1) {
                    self.input.pressed = None;
                    return;
                }
            }
            if self.model.panel != Some(Panel::Dashboard)
                || self.model.dashboard.pages.page.is_none()
            {
                let next = if let Some(i) = Self::slider_focus_index(&hit.target) {
                    Some(DashFocus::Slider(i))
                } else if let Some(kind) = Self::quick_focus_kind(&hit.target) {
                    // An unavailable tile is greyed out and does nothing.
                    crate::services::quick::snapshot()
                        .tile(kind)
                        .available()
                        .then_some(DashFocus::Tile(kind))
                } else {
                    None
                };
                if let Some(next) = next {
                    if self.model.dashboard.focus != Some(next) {
                        self.model.dashboard.focus = Some(next);
                        self.dirty_all();
                    }
                }
            }
            self.input.pressed = Some((hit.target.clone(), hit.rect, button, self.input.pos));
            if button == 0x110 {
                if let Target::WsWindow(ti, wi) = &hit.target {
                    if self.model.panel == Some(Panel::Workspaces) && !self.panel_closing {
                        self.ws_drag = crate::panels::workspaces::begin_drag(
                            self,
                            *ti,
                            *wi,
                            self.input.pos.0,
                            self.input.pos.1,
                        );
                    }
                }
            }
            self.input.dragging_volume = matches!(hit.target, Target::VolSlider);
            self.input.dragging_mic = matches!(hit.target, Target::MicSlider);
            self.input.dragging_brightness = matches!(hit.target, Target::DashBright);
            self.input.dragging_set = match hit.target {
                Target::Set(crate::model::Ctl::Slider(k)) => Some(k),
                _ => None,
            };
            if let Some(k) = self.input.dragging_set {
                let x = self.input.pos.0;
                self.set_slider_at(k, hit.rect, x);
            }
            if self.input.dragging_volume {
                let v = ((self.input.pos.0 - hit.rect.x as f32) / hit.rect.w.max(1) as f32)
                    .clamp(0.0, 1.0);
                self.model.audio.volume = v;
                services::request_volume(v, &self.services);
                self.dirty_all();
            }
            if self.input.dragging_mic {
                let v = ((self.input.pos.0 - hit.rect.x as f32) / hit.rect.w.max(1) as f32)
                    .clamp(0.0, 1.0);
                self.model.audio.mic_volume = v;
                services::request_mic_volume(v, &self.services);
                self.dirty_all();
            }
            if self.input.dragging_brightness {
                let p = (((self.input.pos.0 - hit.rect.x as f32) / hit.rect.w.max(1) as f32)
                    * 100.0)
                    .clamp(0.0, 100.0) as u32;
                self.model.brightness.percent = p;
                services::brightness_set(&self.services, p, false);
                self.dirty_all();
            }
        } else {
            self.input.pressed = None;
        }
    }

    pub fn on_release(&mut self, button: u32) {
        if self.input.settings {
            if let Some(mut w) = self.settings_win.take() {
                w.on_release(self, self.input.pos.0, self.input.pos.1, button);
                self.settings_win = Some(w);
            }
            return;
        }
        if self.arrange_release() {
            self.input.pressed = None;
            return;
        }
        // Only the left button ends a card drag; another button's release
        // leaves it held until the left button comes up.
        if button == 0x110 && self.ws_drag_release() {
            self.input.pressed = None;
            return;
        }
        let released = self.active_hit();
        let pressed = self.input.pressed.take();
        self.input.dragging_volume = false;
        self.input.dragging_mic = false;
        self.input.dragging_brightness = false;
        if self.input.dragging_set.take().is_some() {
            crate::settings::save_now();
        }
        if let (Some((target, rect, button, _)), Some(hit)) = (pressed, released) {
            if same_target(&hit.target, &target) {
                self.click(target, rect, button);
            }
        }
    }

    pub fn on_scroll(&mut self, value: f64) {
        if self.input.settings {
            // The settings window's drawer scrolls with the wheel when the
            // window is too short for every page.
            if let Some(w) = self.settings_win.as_mut() {
                w.on_scroll(value);
            }
            return;
        }
        let up = value < 0.0;
        if self.model.panel == Some(Panel::Wallpaper) {
            self.wall_nav(if up { -1 } else { 1 });
            return;
        }
        if self.model.panel == Some(Panel::Workspaces) {
            let nav = if up {
                crate::panels::workspaces::Nav::Up
            } else {
                crate::panels::workspaces::Nav::Down
            };
            self.ws_nav(nav);
            return;
        }
        let history_hover = matches!(
            self.input.hover,
            Some(Target::DashHistory)
                | Some(Target::DashHistoryRow(_))
                | Some(Target::DashClearOne(_))
        );
        if history_hover {
            let n = self.model.dashboard.history.len();
            if n > 0 {
                let rows = self.model.dashboard.history_rows.get().max(1);
                // The open row pins where the list starts, so scrolling
                // closes it instead of moving a hidden offset.
                self.model.dashboard.history_open = None;
                let max = n.saturating_sub(rows) as i32;
                let cur = self.model.dashboard.history_scroll as i32;
                let step = if up { -1 } else { 1 };
                self.model.dashboard.history_scroll = (cur + step).clamp(0, max) as usize;
                self.dirty_all();
            }
            return;
        }
        // The Wi-Fi/Bluetooth sections scroll their rows with the wheel.
        let step = if up { -1 } else { 1 };
        match self.input.hover {
            Some(Target::DashWifiRow(_)) => {
                let n = self
                    .model
                    .net
                    .networks
                    .iter()
                    .filter(|n| !n.ssid.is_empty())
                    .count();
                let cur = self.model.dashboard.wifi_scroll as i32;
                self.model.dashboard.wifi_scroll =
                    (cur + step).clamp(0, n.saturating_sub(5) as i32) as usize;
                self.dirty_all();
                return;
            }
            Some(Target::DashBtPairedRow(_)) => {
                let n = self.model.bt.devices.iter().filter(|d| d.paired).count();
                let cur = self.model.dashboard.bt_pair_scroll as i32;
                self.model.dashboard.bt_pair_scroll =
                    (cur + step).clamp(0, n.saturating_sub(4) as i32) as usize;
                self.dirty_all();
                return;
            }
            Some(Target::DashBtNearbyRow(_)) => {
                let n = self.model.bt.devices.iter().filter(|d| !d.paired).count();
                let cur = self.model.dashboard.bt_near_scroll as i32;
                self.model.dashboard.bt_near_scroll =
                    (cur + step).clamp(0, n.saturating_sub(4) as i32) as usize;
                self.dirty_all();
                return;
            }
            _ => {}
        }
        // Anything else in the dashboard scrolls its section column when the
        // column is taller than the space above the pinned history.
        if self.model.panel == Some(Panel::Dashboard)
            && self.input.active.is_some_and(|(_, k)| k == Kind::Dashboard)
        {
            let max = self.model.dashboard.fixed_scroll_max.get();
            if max > 0 {
                let cur = self.model.dashboard.fixed_scroll.get() as i32;
                let step = if up { -40 } else { 40 };
                self.model
                    .dashboard
                    .fixed_scroll
                    .set((cur + step).clamp(0, max as i32) as u32);
                self.dirty_all();
            }
            return;
        }
        match self.input.hover.clone() {
            Some(Target::Sound) => {
                let step = if up { 0.05 } else { -0.05 };
                let v = (self.model.audio.volume + step).clamp(0.0, 1.5);
                self.model.audio.volume = v;
                services::request_volume(v, &self.services);
                self.dirty_all();
            }
            Some(Target::CalPrev)
            | Some(Target::CalNext)
            | Some(Target::CalToday)
            | Some(Target::CalDay(_)) => {
                self.shift_month(if up { -1 } else { 1 });
            }
            _ if self.model.panel == Some(Panel::Calendar) => {
                self.shift_month(if up { -1 } else { 1 });
            }
            _ if self.model.panel == Some(Panel::Launcher) => self.launcher_step(!up),
            _ => {}
        }
    }

    fn shift_month(&mut self, delta: i32) {
        let mut y = self.model.cal_year;
        let mut m = self.model.cal_month as i32 + delta;
        while m < 0 {
            m += 12;
            y -= 1;
        }
        while m > 11 {
            m -= 12;
            y += 1;
        }
        self.model.cal_year = y;
        self.model.cal_month = m as u32;
        self.dirty_all();
    }

    fn is_quit_action(a: &crate::model::DesktopAction) -> bool {
        let s = format!("{} {}", a.id, a.name).to_lowercase();
        s.contains("quit") || s.contains("exit")
    }

    fn is_steam(a: &crate::model::DesktopApp) -> bool {
        a.id.trim_end_matches(".desktop")
            .eq_ignore_ascii_case("steam")
            || a.name.eq_ignore_ascii_case("steam")
    }

    pub fn native_quit_available(&self, ai: usize) -> bool {
        self.model.apps.get(ai).is_some_and(|a| {
            a.flatpak.is_some() || a.actions.iter().any(Self::is_quit_action) || Self::is_steam(a)
        })
    }

    pub fn quit_app(&mut self, ai: usize) {
        let Some(app) = self.model.apps.get(ai).cloned() else {
            return;
        };
        if let Some(id) = app.flatpak.as_ref() {
            // Flatpak-native stop: terminates the whole sandbox, not one window.
            let _ = std::process::Command::new("flatpak")
                .args(["kill", id])
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status();
        } else if let Some(action) = app.actions.iter().find(|a| Self::is_quit_action(a)) {
            crate::bar::launcher_data::launch_action(&app, action);
        } else if Self::is_steam(&app) {
            let _ = std::process::Command::new("steam")
                .arg("-shutdown")
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn();
        } else {
            // No native command: close this app's windows normally.
            let addrs: Vec<String> = self
                .model
                .comp
                .clients
                .iter()
                .filter(|c| c.mapped && self.model.app_for_class(&c.class) == Some(ai))
                .map(|c| c.address.clone())
                .collect();
            for a in addrs {
                compositor::close_window(&a);
            }
        }
        self.close_panel();
    }

    fn anchor_for(&self, rect: Rect) -> (f32, f32, f32) {
        (
            rect.x as f32 + rect.w as f32 / 2.0,
            rect.w as f32,
            rect.y as f32,
        )
    }

    /// The pill a dashboard target belongs to (0 brightness, 1 volume,
    /// 2 microphone).
    fn slider_focus_index(t: &Target) -> Option<usize> {
        match t {
            Target::DashBright | Target::DashSliderAction(0) => Some(0),
            Target::VolSlider | Target::VolMute | Target::DashSliderAction(1) => Some(1),
            Target::MicSlider | Target::MicMute | Target::DashSliderAction(2) => Some(2),
            _ => None,
        }
    }

    /// The quick tile a dashboard target belongs to.
    fn quick_focus_kind(t: &Target) -> Option<crate::services::quick::QuickKind> {
        match t {
            Target::DashQuick(kind) => Some(*kind),
            _ => None,
        }
    }

    /// A history entry that is still on screen as a toast is closed through the
    /// normal path, so the sending app gets its `CloseNotification`. A toast
    /// that already expired is simply not there: no second close.
    fn close_history_toast(&mut self, id: u32) {
        if id == 0 {
            return;
        }
        if let Some(pos) = self.model.toasts.iter().position(|t| t.id == id) {
            crate::notifications::close(id);
            self.model.toasts.remove(pos);
        }
    }

    // ------------------------------------------------ the sidebar's pages --

    /// Push a page over the control center's root; it slides in from the
    /// right while the root leaves to the left.
    pub(crate) fn dash_push_page(&mut self, page: DashPage) {
        let d = &mut self.model.dashboard;
        d.pages.push(page);
        d.fixed_scroll.set(0);
        d.focus = None;
        d.power_menu = false;
        self.model.power_confirm = None;
        if page == DashPage::Bluetooth {
            services::bt_scan_start(&self.services);
        }
        self.dash_slide_to(1.0);
        self.dirty_all();
    }

    /// Pop the page over the root (the slide plays reversed). Returns
    /// whether there was one.
    pub(crate) fn dash_pop_page(&mut self) -> bool {
        let d = &mut self.model.dashboard;
        if !d.pages.pop() {
            return false;
        }
        if d.pages.leaving == Some(DashPage::Bluetooth) {
            services::bt_scan_stop(&self.services);
        }
        d.fixed_scroll.set(0);
        d.focus = None;
        self.dash_slide_to(0.0);
        self.dirty_all();
        true
    }

    /// One step of the page slide and the quick tiles' state easing on the
    /// frame clock. Returns whether the sidebar must be painted again.
    pub(super) fn dash_step(&mut self, dt: f32) -> bool {
        let d = &mut self.model.dashboard;
        // A tween that lands changes its value on the frame it settles, and
        // `step` reports false there: that frame must still be painted, or
        // the surface keeps the one before, with the page a sliver off its
        // seat.
        let before = d.page_t.value();
        let mut moved = d.page_t.step(dt);
        moved |= d.page_t.value() != before;
        if !d.page_t.is_active() && d.pages.page.is_none() && d.pages.leaving.is_some() {
            // Back on the root: the page that was leaving is gone.
            d.pages.settled();
            moved = true;
        }
        // The six quick tiles ease between tonal/off and primary/on with the
        // dashboard's brief state change; while the sidebar is closed they
        // are simply settled so nothing keeps the loop awake.
        if self.model.panel == Some(Panel::Dashboard) {
            let snap = crate::services::quick::snapshot();
            let scale = crate::config::motion_scale();
            for (i, kind) in crate::services::quick::QuickKind::ALL.iter().enumerate() {
                let target = if snap.tile(*kind).on() { 1.0 } else { 0.0 };
                moved |= d.quick_t[i].follow(target, dt, scale);
            }
        } else {
            for a in &mut d.quick_t {
                a.set(a.value());
            }
        }
        moved
    }

    fn dash_slide_to(&mut self, target: f32) {
        let d = &mut self.model.dashboard;
        let scale = crate::config::motion_scale();
        crate::ui::theme::Transition::Panel.drive(&mut d.page_t, target, scale);
        // With motion off the first frame already shows the destination.
        let _ = d.page_t.step(0.0);
    }

    /// The sidebar opens on its root, with nothing left over from the last
    /// time (the page, the power menu and the name field).
    pub(crate) fn dash_reset(&mut self) {
        let snap = crate::services::quick::snapshot();
        let d = &mut self.model.dashboard;
        d.pages = Default::default();
        d.page_t.set(0.0);
        d.power_menu = false;
        d.name_edit = None;
        d.focus = None;
        // Opening the sidebar must not animate stale tile states: start at
        // the current snapshot and ease only later changes.
        for (i, kind) in crate::services::quick::QuickKind::ALL.iter().enumerate() {
            d.quick_t[i] = crate::ui::theme::spring(crate::ui::theme::Motion::Fast);
            d.quick_t[i].set(if snap.tile(*kind).on() { 1.0 } else { 0.0 });
        }
    }

    /// Escape on the control center: put the power menu away, or go back
    /// one page. Returns whether something was dismissed.
    fn dash_dismiss(&mut self) -> bool {
        let d = &mut self.model.dashboard;
        if d.power_menu || self.model.power_confirm.is_some() {
            d.power_menu = false;
            self.model.power_confirm = None;
            self.dirty_all();
            return true;
        }
        self.dash_pop_page()
    }

    /// Save the name typed in the header; an empty one means the default.
    fn dash_name_commit(&mut self) {
        let typed = self.model.dashboard.name_edit.take();
        self.dirty_all();
        let Some(typed) = typed else {
            return;
        };
        let name = typed.trim().to_string();
        if name != crate::settings::dash_name() {
            crate::settings::set_dash_name(&name);
            crate::settings::save_now();
        }
    }

    pub fn click(&mut self, target: Target, rect: Rect, button: u32) {
        let idx = self.focused_output();
        const BTN_RIGHT: u32 = 0x111;
        // A click on the bar while the dashboard is open dismisses it; the
        // overlay backdrop catches the window/desktop clicks.
        let on_bar = self
            .input
            .active
            .is_some_and(|(_, k)| k == crate::app::surface::Kind::Bar);
        if on_bar
            && self.model.panel == Some(Panel::Dashboard)
            && !self.panel_closing
            && !matches!(target, Target::Network | Target::Sound)
        {
            self.close_panel();
        }
        if button == BTN_RIGHT {
            match target {
                Target::Launch(i) | Target::LaunchPin(i) => self.pin_item(i),
                Target::Taskbar(g) => {
                    let groups = self.model.task_groups();
                    if let Some(group) = groups.get(g) {
                        self.model.win_groups = vec![group.key.clone()];
                    }
                    let anchor = Some(self.anchor_for(rect));
                    self.toggle_panel(Panel::Windows, idx, anchor);
                }
                Target::TaskbarOverflow => {
                    self.model.win_groups = self
                        .model
                        .task_groups()
                        .into_iter()
                        .map(|g| g.key)
                        .collect();
                    let anchor = Some(self.anchor_for(rect));
                    self.toggle_panel(Panel::Windows, idx, anchor);
                }
                Target::NotifClose(i) | Target::NotifDefault(i) | Target::NotifAction(i, _) => {
                    if let Some(t) = self.model.toasts.get(i) {
                        crate::notifications::close(t.id);
                    }
                    if i < self.model.toasts.len() {
                        self.model.toasts.remove(i);
                    }
                    self.dirty_all();
                }
                Target::ClosePanel => self.close_panel(),
                _ => {}
            }
            return;
        }
        match target {
            Target::Launcher => {
                let anchor = Some(self.anchor_for(rect));
                self.toggle_panel(Panel::Launcher, idx, anchor);
            }
            Target::Taskbar(g) => {
                let groups = self.model.task_groups();
                if let Some(group) = groups.get(g) {
                    if group.windows.len() == 1 {
                        if let Some(c) = self.model.comp.clients.get(group.windows[0]) {
                            compositor::focus_window(&c.address);
                        }
                    } else {
                        self.model.win_groups = vec![group.key.clone()];
                        let anchor = Some(self.anchor_for(rect));
                        self.toggle_panel(Panel::Windows, idx, anchor);
                    }
                }
            }
            Target::TaskbarOverflow => {
                self.model.win_groups = self
                    .model
                    .task_groups()
                    .into_iter()
                    .map(|g| g.key)
                    .collect();
                let anchor = Some(self.anchor_for(rect));
                self.toggle_panel(Panel::Windows, idx, anchor);
            }
            Target::Workspace(id) => compositor::focus_workspace(id),
            Target::WsSelect(i) => {
                if i < self.model.ws_tiles.len() {
                    self.model.ws_sel = i;
                    self.apply_workspace_selection();
                }
            }
            Target::WsWindow(ti, _) => {
                if ti < self.model.ws_tiles.len() {
                    self.model.ws_sel = ti;
                    self.apply_workspace_selection();
                }
            }
            Target::Clock => {
                let anchor = Some(self.anchor_for(rect));
                self.toggle_panel(Panel::Calendar, idx, anchor);
            }
            // The two bar icons open the shared control dashboard; the old
            // network/sound popups remain reachable through IPC.
            Target::Network | Target::Sound => {
                if self.model.panel == Some(Panel::Dashboard)
                    && self.model.panel_out == idx
                    && !self.panel_closing
                {
                    if self.model.dashboard.mode == crate::model::DashMode::Settings {
                        // The settings face gives way to the control one.
                        self.switch_dash_mode(crate::model::DashMode::Control);
                    } else {
                        self.close_panel();
                    }
                } else {
                    self.toggle_panel(Panel::Dashboard, idx, None);
                }
            }
            // Settings window controls carry this tag; that window handles
            // their clicks itself, never the bar.
            Target::Settings => {}
            Target::Set(ctl) => self.set_click(ctl),
            Target::ClosePanel => self.close_panel(),
            Target::PanelBody => {}
            Target::CalPrev => self.shift_month(-1),
            Target::CalNext => self.shift_month(1),
            Target::CalToday => {
                let (y, m, _) = crate::model::today_ymd();
                self.model.cal_year = y;
                self.model.cal_month = m;
                self.dirty_all();
            }
            Target::CalDay(day) => {
                // Clicking a day moves the selection; the bar clock already
                // shows today, so this is purely a visual affordance.
                let _ = day;
            }
            Target::NetRefresh => {
                self.model.net.busy = true;
                services::net_scan();
                self.dirty_all();
            }
            Target::NetRadio => {
                let on = !self.model.net.powered;
                self.model.net.powered = on;
                services::net_radio(&self.services, on);
                self.dirty_all();
            }
            Target::NetDisconnect => {
                services::net_disconnect(&self.services);
                self.dirty_all();
            }
            Target::NetSsid(i) => {
                let Some(n) = self.model.net.networks.get(i).cloned() else {
                    return;
                };
                if n.connected {
                    self.model.net_sel = None;
                } else if n.secured && !n.known {
                    self.model.net_sel = Some(i);
                    self.model.net_pass.clear();
                } else {
                    services::net_connect(&self.services, n.ssid, None);
                    self.model.net.busy = true;
                }
                self.dirty_all();
            }
            Target::BtRadio => {
                let on = !self.model.bt.powered;
                self.model.bt.powered = on;
                services::bt_power(&self.services, on);
                self.dirty_all();
            }
            Target::BtDevice(i) => {
                if let Some(d) = self.model.bt.devices.get(i).cloned() {
                    if d.connected {
                        services::bt_disconnect(&self.services, d.address);
                    } else {
                        services::bt_connect(&self.services, d.address);
                    }
                    self.dirty_all();
                }
            }
            Target::BtDisconnect(i) => {
                if let Some(d) = self.model.bt.devices.get(i).cloned() {
                    services::bt_disconnect(&self.services, d.address);
                    self.dirty_all();
                }
            }
            Target::VolMute => {
                services::toggle_mute(&self.services);
                self.model.audio.muted = !self.model.audio.muted;
                self.dirty_all();
            }
            Target::VolSlider => {}
            Target::MicMute => {
                services::toggle_mic_mute(&self.services);
                self.model.audio.mic_muted = !self.model.audio.mic_muted;
                self.dirty_all();
            }
            Target::MicSlider => {}
            // A row's chevron pushes the row's page over the root.
            Target::DashWifi => self.dash_push_page(DashPage::Wifi),
            Target::DashBt => self.dash_push_page(DashPage::Bluetooth),
            Target::DashEnergy => self.dash_push_page(DashPage::Energy),
            Target::DashPageBack => {
                self.dash_pop_page();
            }
            // The quick-controls service sets it off the frame thread and
            // the sidebar repaints when its state comes back.
            Target::DashProfile(p) => services::quick::request_power_set(p),
            // A greyed-out tile answers nothing; the rest toggle their control.
            Target::DashQuick(kind) => {
                if crate::services::quick::snapshot().tile(kind).available() {
                    services::quick::toggle(kind);
                }
            }
            // The pencil opens the name field; while it is open it saves.
            Target::DashName => {
                if self.model.dashboard.name_edit.is_some() {
                    self.dash_name_commit();
                } else {
                    let saved = crate::settings::dash_name();
                    let name = if saved.is_empty() {
                        self.model.dashboard.default_name.clone()
                    } else {
                        saved
                    };
                    self.model.dashboard.name_edit = Some(name);
                    self.dirty_all();
                }
            }
            Target::DashNameField => {}
            // The header's gear switches the open sidebar to its Settings face.
            Target::DashSettings => {
                self.switch_dash_mode(crate::model::DashMode::Settings);
            }
            Target::DashLock => compositor::lock_session(),
            Target::DashPower => {
                let d = &mut self.model.dashboard;
                d.power_menu = !d.power_menu;
                self.model.power_confirm = None;
                self.dirty_all();
            }
            Target::DashBright => {
                // The drag moved it; a click without motion writes the value
                // it landed on, on release.
                services::brightness_set(&self.services, self.model.brightness.percent, true);
            }
            Target::DashHistory | Target::ArrangeMon(_) => {}
            Target::DashHistoryRow(i) => {
                // One row open at a time; the same row again closes it.
                let d = &mut self.model.dashboard;
                if i < d.history.len() {
                    d.history_open = if d.history_open == Some(i) {
                        None
                    } else {
                        Some(i)
                    };
                    self.dirty_all();
                }
            }
            Target::DashSliderAction(i) => match i {
                // Brightness: the Settings window on its Displays page.
                0 => {
                    self.close_panel();
                    self.open_settings_page(crate::settings_groups::Page::Displays);
                }
                // Volume and microphone: the sidebar's Sound page.
                1 | 2 => self.dash_push_page(DashPage::Sound),
                _ => {}
            },
            Target::DashClearAll => {
                let ids: Vec<u32> = self
                    .model
                    .dashboard
                    .history
                    .iter()
                    .map(|h| h.id)
                    .filter(|id| *id != 0)
                    .collect();
                for id in ids {
                    self.close_history_toast(id);
                }
                crate::history::clear(&mut self.model.dashboard.history);
                self.model.dashboard.history_open = None;
                self.model.dashboard.history_scroll = 0;
                crate::history::save(&self.model.dashboard.history);
                self.dirty_all();
            }
            Target::DashClearOne(i) => {
                // `i` is absolute in the history, not the row drawn at
                // `history_scroll`; the UI adds that offset.
                if i < self.model.dashboard.history.len() {
                    let id = self.model.dashboard.history[i].id;
                    crate::history::remove_at(&mut self.model.dashboard.history, i);
                    self.model.dashboard.history_open = None;
                    self.close_history_toast(id);
                    let rows = self.model.dashboard.history_rows.get().max(1);
                    let max = self.model.dashboard.history.len().saturating_sub(rows);
                    self.model.dashboard.history_scroll =
                        self.model.dashboard.history_scroll.min(max);
                    crate::history::save(&self.model.dashboard.history);
                    self.dirty_all();
                }
            }
            Target::DashWifiRow(i) => {
                let Some(net) = self.model.net.networks.get(i).cloned() else {
                    return;
                };
                match crate::panels::dashboard::wifi::tap_action(&net) {
                    crate::panels::dashboard::wifi::WifiTap::AlreadyConnected => {}
                    crate::panels::dashboard::wifi::WifiTap::Password => {
                        self.model.dashboard.wifi_edit = Some(net.ssid.clone());
                        self.model.dashboard.wifi_pass.clear();
                    }
                    crate::panels::dashboard::wifi::WifiTap::Connect => {
                        self.model.dashboard.wifi_edit = None;
                        self.model.net.conn = crate::model::TaskState::start(&net.ssid);
                        self.model.dashboard.wifi_since = Some(Instant::now());
                        services::net_connect(&self.services, net.ssid, None);
                    }
                }
                self.dirty_all();
            }
            Target::DashWifiRadio => {
                let on = !self.model.net.powered;
                self.model.net.powered = on;
                if !on {
                    self.model.dashboard.wifi_edit = None;
                    self.model.dashboard.wifi_pass.clear();
                    self.model.dashboard.wifi_since = None;
                }
                services::net_radio(&self.services, on);
                self.dirty_all();
            }
            Target::DashNetRefresh => {
                self.model.net.busy = true;
                services::net_scan();
                self.dirty_all();
            }
            Target::DashNetDisconnect => {
                self.model.dashboard.wifi_since = None;
                self.model.dashboard.wifi_edit = None;
                services::net_disconnect(&self.services);
                self.dirty_all();
            }
            Target::DashBtRadio => {
                let on = !self.model.bt.powered;
                self.model.bt.powered = on;
                if !on {
                    services::bt_scan_stop(&self.services);
                }
                services::bt_power(&self.services, on);
                self.dirty_all();
            }
            Target::DashBtScan => {
                if self.model.bt.scanning {
                    services::bt_scan_stop(&self.services);
                } else {
                    services::bt_scan_start(&self.services);
                }
                self.dirty_all();
            }
            Target::DashBtPairedRow(i) | Target::DashBtNearbyRow(i) => {
                let Some(d) = self.model.bt.devices.get(i).cloned() else {
                    return;
                };
                if d.paired {
                    if d.connected {
                        services::bt_disconnect(&self.services, d.address);
                    } else {
                        services::bt_connect(&self.services, d.address);
                    }
                } else {
                    services::bt_pair(&self.services, d.address);
                }
                self.dirty_all();
            }
            Target::DashBtPromptYes => {
                services::bt_prompt_answer(&self.services, true);
                self.dirty_all();
            }
            Target::DashBtPromptNo => {
                services::bt_prompt_answer(&self.services, false);
                self.dirty_all();
            }
            Target::VolSink(i) => {
                if let Some(s) = self.model.audio.sinks.get(i).cloned() {
                    self.model.audio.sink = s.name.clone();
                    for x in &mut self.model.audio.sinks {
                        x.active = x.name == s.name;
                    }
                    services::set_default_sink(&self.services, s.name);
                    self.dirty_all();
                }
            }
            Target::WinFocus(i) => {
                if let Some(c) = self.model.comp.clients.get(i) {
                    compositor::focus_window(&c.address);
                }
                self.close_panel();
            }
            Target::WinClose(i) => {
                if let Some(c) = self.model.comp.clients.get(i).cloned() {
                    let same = self
                        .model
                        .comp
                        .clients
                        .iter()
                        .filter(|x| x.mapped && !x.hidden && x.class == c.class)
                        .count();
                    if same <= 1 {
                        if let Some(ai) = self.model.app_for_class(&c.class) {
                            if self.native_quit_available(ai) {
                                self.quit_app(ai);
                                return;
                            }
                        }
                    }
                    compositor::close_window(&c.address);
                }
                self.dirty_all();
            }
            Target::QuitApp(ai) => {
                self.quit_app(ai);
            }
            Target::Power(action) => {
                self.model.power_confirm = Some(action);
                self.dirty_all();
            }
            Target::PowerLogout => {
                compositor::exit_session();
                self.close_panel();
            }
            Target::PowerConfirm => {
                if let Some(action) = self.model.power_confirm.take() {
                    let _ = std::process::Command::new("systemctl")
                        .arg(action.command())
                        .spawn();
                }
                self.close_panel();
            }
            Target::PowerCancel => {
                self.model.power_confirm = None;
                self.model.dashboard.power_menu = false;
                self.dirty_all();
            }
            Target::AppAction(app_i, action_i) => {
                if let Some(app) = self.model.apps.get(app_i) {
                    if let Some(action) = app.actions.get(action_i) {
                        crate::bar::launcher_data::launch_action(app, action);
                    }
                }
                self.close_panel();
            }
            Target::Launch(i) => {
                if let Some(hit) = self.model.launcher_results.get(i).cloned() {
                    self.launch_hit(hit, false);
                }
            }
            Target::LaunchAll => {
                self.launch_hit(crate::model::LauncherItem::AllApps, false);
            }
            Target::LaunchAction(i, action) => self.launch_item_action(i, action),
            Target::LaunchPin(i) => self.pin_item(i),
            Target::WallPick(i, index, _) => {
                if i < self.model.wallpapers.len() {
                    if i == self.model.wall_sel {
                        self.wall_apply_selected(index);
                    } else {
                        self.wall_select_copy(i, index as f32);
                    }
                }
            }
            Target::WallAuto => self.wall_auto_toggle(),
            Target::WallShuffle => self.wall_shuffle_toggle(),
            Target::WallInterval => self.wall_interval_next(),
            Target::NotifClose(i) => {
                if let Some(t) = self.model.toasts.get(i) {
                    crate::notifications::close(t.id);
                }
                if i < self.model.toasts.len() {
                    self.model.toasts.remove(i);
                }
                self.dirty_all();
            }
            Target::NotifDefault(i) => {
                if let Some(t) = self.model.toasts.get(i) {
                    if let Some((key, _)) = t
                        .actions
                        .iter()
                        .find(|(k, _)| k == "default")
                        .or_else(|| t.actions.first())
                    {
                        crate::notifications::invoke(t.id, key);
                    }
                }
                if i < self.model.toasts.len() {
                    let t = self.model.toasts.remove(i);
                    crate::notifications::close(t.id);
                }
                self.dirty_all();
            }
            Target::NotifAction(i, a) => {
                if let Some(t) = self.model.toasts.get(i) {
                    if let Some((key, _)) = t.actions.get(a) {
                        crate::notifications::invoke(t.id, key);
                    }
                }
                if i < self.model.toasts.len() {
                    self.model.toasts.remove(i);
                }
                self.dirty_all();
            }
        }
    }

    pub fn on_key(&mut self, mut key: Key) {
        let in_settings_window = self.keyboard_surface == Some(crate::settings_window::SID);
        if key == Key::Pin && (in_settings_window || self.model.panel != Some(Panel::Launcher)) {
            key = Key::Up;
        }
        if self.keyboard_surface == Some(crate::settings_window::SID) {
            if let Some(mut w) = self.settings_win.take() {
                w.on_key(self, key);
                self.settings_win = Some(w);
            }
            return;
        }
        if key == Key::Escape {
            // Escape leaves the name field, the password field, the power menu,
            // a page or the slider focus; only after that does it close.
            if self.model.panel == Some(Panel::Dashboard)
                && self.model.dashboard.name_edit.is_some()
            {
                self.model.dashboard.name_edit = None;
                self.dirty_all();
                return;
            }
            if self.model.panel == Some(Panel::Dashboard)
                && self.model.dashboard.wifi_edit.is_some()
            {
                self.model.dashboard.wifi_edit = None;
                self.model.dashboard.wifi_pass.clear();
                self.dirty_all();
                return;
            }
            if self.settings_side_open() && self.settings_escape() {
                return;
            }
            // Then the power menu, a page above the root (Escape goes back
            // one page first), and the slider focus.
            if self.model.panel == Some(Panel::Dashboard) && self.dash_dismiss() {
                return;
            }
            if self.model.panel == Some(Panel::Dashboard)
                && self.model.dashboard.focus.is_some()
            {
                self.model.dashboard.focus = None;
                self.dirty_all();
                return;
            }
            if self.arrange_cancel() {
                return;
            }
            if self.ws_drag.is_some() {
                self.cancel_ws_drag();
                return;
            }
            // The launcher's power confirm goes first: it covers the rest.
            if self.model.panel == Some(Panel::Launcher) && self.model.power_confirm.take().is_some()
            {
                self.dirty_all();
                return;
            }
            // In the launcher it leaves the action chips, then "All apps".
            if self.model.panel == Some(Panel::Launcher) && self.model.launcher_action.is_some() {
                self.model.launcher_action = None;
                self.dirty_all();
                return;
            }
            if self.model.panel == Some(Panel::Launcher) && self.launcher_home() {
                self.dirty_all();
                return;
            }
            if self.model.panel.is_some() {
                self.close_panel();
            }
            return;
        }
        match self.model.panel {
            Some(Panel::Launcher) => self.launcher_key(key),
            Some(Panel::Wallpaper) => self.wallpaper_key(key),
            Some(Panel::Workspaces) => self.workspaces_key(key),
            Some(Panel::Dashboard) => self.dashboard_key(key),
            Some(Panel::Network) if self.model.net_sel.is_some() => self.network_key(key),
            _ => {}
        }
    }

    /// The dashboard only takes text while its Wi-Fi passphrase field is
    /// open; everything else goes through the targets.
    fn dashboard_key(&mut self, key: Key) {
        if self.model.dashboard.mode == crate::model::DashMode::Settings {
            self.settings_key(key);
            return;
        }
        // The header's name field: Enter saves, anything else types.
        if let Some(mut typed) = self.model.dashboard.name_edit.clone() {
            if key == Key::Enter {
                self.dash_name_commit();
            } else if Self::edit_text(&mut typed, &key) {
                typed.truncate(48);
                self.model.dashboard.name_edit = Some(typed);
                self.dirty_all();
            }
            return;
        }
        if let Some(ssid) = self.model.dashboard.wifi_edit.clone() {
            match key {
                Key::Enter => {
                    let pass = self.model.dashboard.wifi_pass.clone();
                    self.model.net.conn = crate::model::TaskState::start(&ssid);
                    self.model.dashboard.wifi_since = Some(Instant::now());
                    services::net_connect(&self.services, ssid, Some(pass));
                    self.model.dashboard.wifi_edit = None;
                    self.model.dashboard.wifi_pass.clear();
                    self.dirty_all();
                }
                k => {
                    if Self::edit_text(&mut self.model.dashboard.wifi_pass, &k) {
                        self.dirty_all();
                    }
                }
            }
            return;
        }
        // The quick tiles and the slider pills take keyboard focus while the
        // root page is the one shown; a page above it has no tab order of its
        // own.
        if !self.model.dashboard.pages.page.is_none() {
            return;
        }
        let shift = self.keyboard.shift();
        match key {
            Key::Tab => self.dash_focus_step(true),
            Key::BackTab => self.dash_focus_step(false),
            // Space stays a typed character everywhere; on the dashboard root
            // (after the name and passphrase fields have returned above) it
            // toggles the focused quick tile.
            Key::Text(t) if t == " " => self.dash_activate_focus(),
            Key::Left | Key::Down => self.slider_nudge(-1.0, shift),
            Key::Right | Key::Up => self.slider_nudge(1.0, shift),
            Key::PageUp => self.slider_nudge(1.0, true),
            Key::PageDown => self.slider_nudge(-1.0, true),
            Key::Home => self.slider_edge(false),
            Key::End => self.slider_edge(true),
            _ => {}
        }
    }

    /// Whether a slider has a row to focus (a brightness or microphone with no
    /// device has none).
    fn slider_can_focus(&self, i: usize) -> bool {
        crate::panels::dashboard::slider_shown(self, i)
    }

    /// Tab/Shift-Tab through the six quick tiles and then the available
    /// slider pills, leaving the group after the last stop.
    fn dash_focus_step(&mut self, forward: bool) {
        let order = crate::model::dash_focus_order([
            self.slider_can_focus(0),
            self.slider_can_focus(1),
            self.slider_can_focus(2),
        ]);
        let cur = self.model.dashboard.focus;
        let next = crate::model::dash_focus_next(&order, cur, forward);
        if next != cur {
            self.model.dashboard.focus = next;
            self.dirty_all();
        }
    }

    /// Space on a focused quick tile toggles its control; a greyed-out tile
    /// answers nothing.
    fn dash_activate_focus(&mut self) {
        let Some(DashFocus::Tile(kind)) = self.model.dashboard.focus else {
            return;
        };
        if crate::services::quick::snapshot().tile(kind).available() {
            services::quick::toggle(kind);
        }
    }

    /// Arrow/Page nudges of the focused pill: one step, or 10 % with
    /// Shift/PageUp/PageDown.
    fn slider_nudge(&mut self, dir: f32, big: bool) {
        let Some(DashFocus::Slider(i)) = self.model.dashboard.focus else {
            return;
        };
        if !crate::panels::dashboard::slider_live(self, i) {
            return;
        }
        let r = crate::panels::dashboard::SLIDER_RANGES[i.min(2)];
        let step = if big { 0.10 } else { r.step };
        let cur = crate::panels::dashboard::slider_value(self, i);
        crate::panels::dashboard::set_slider_value(self, i, cur + dir * step);
        self.dirty_all();
    }

    /// Home/End.
    fn slider_edge(&mut self, max: bool) {
        let Some(DashFocus::Slider(i)) = self.model.dashboard.focus else {
            return;
        };
        if !crate::panels::dashboard::slider_live(self, i) {
            return;
        }
        let r = crate::panels::dashboard::SLIDER_RANGES[i.min(2)];
        crate::panels::dashboard::set_slider_value(self, i, if max { r.max } else { r.min });
        self.dirty_all();
    }

    fn workspaces_key(&mut self, key: Key) {
        use crate::panels::workspaces::Nav;
        let nav = match key {
            Key::Left => Nav::Left,
            Key::Right => Nav::Right,
            Key::Up => Nav::Up,
            Key::Down => Nav::Down,
            Key::BackTab => Nav::Left,
            Key::Tab => Nav::Right,
            Key::PageUp => Nav::PageUp,
            Key::PageDown => Nav::PageDown,
            Key::Home => Nav::Home,
            Key::End => Nav::End,
            Key::Enter => {
                self.apply_workspace_selection();
                return;
            }
            _ => return,
        };
        self.ws_nav(nav);
    }

    fn wallpaper_key(&mut self, key: Key) {
        // The apply sequence is not interrupted by the picker's own keys: only
        // Escape (handled before this) can stop it.
        if self.picker_fill.is_some() {
            return;
        }
        let n = self.model.wallpapers.len();
        if n == 0 {
            return;
        }
        match key {
            Key::Left => self.wall_nav(-1),
            Key::Right => self.wall_nav(1),
            Key::Up => self.wall_nav(-4),
            Key::Down => self.wall_nav(4),
            Key::PageUp => self.wall_nav(-12),
            Key::PageDown => self.wall_nav(12),
            Key::Home => self.wall_select(0),
            Key::End => self.wall_select(n - 1),
            Key::Enter => self.wall_apply_selected(self.wall_scroll.target() as isize),
            _ => {}
        }
    }

    pub(crate) fn edit_text(s: &mut String, key: &Key) -> bool {
        match key {
            Key::Text(t) => {
                s.push_str(&t);
                true
            }
            Key::Backspace => {
                s.pop();
                true
            }
            Key::BackWord => {
                while s.ends_with(' ') {
                    s.pop();
                }
                while let Some(c) = s.chars().last() {
                    if c.is_whitespace() {
                        break;
                    }
                    s.pop();
                }
                true
            }
            Key::BackAll => {
                s.clear();
                true
            }
            _ => false,
        }
    }

    /// What a key does to the launcher's query. Erasing an empty one edits
    /// nothing, which is how Backspace leaves "All apps".
    fn launcher_edit(query: &mut String, key: &Key) -> LauncherEdit {
        let erase = matches!(key, Key::Backspace | Key::BackWord | Key::BackAll);
        if erase && query.is_empty() {
            LauncherEdit::Erase
        } else if Self::edit_text(query, key) {
            LauncherEdit::Changed
        } else {
            LauncherEdit::Ignored
        }
    }

    /// Leave "All apps" for Home; false when not on it.
    fn launcher_home(&mut self) -> bool {
        use crate::model::LauncherView;
        if self.model.launcher_view != LauncherView::AllApps {
            return false;
        }
        self.reset_launcher(LauncherView::Home);
        true
    }

    fn launcher_select(&mut self, sel: usize) {
        self.model.launcher_sel = sel;
        self.model.launcher_action = None;
        self.dirty_all();
    }

    /// One entry on or back in the flat list, wrapping at both ends.
    fn launcher_step(&mut self, forward: bool) {
        let n = self.model.launcher_results.len();
        if n > 0 {
            let step = if forward { 1 } else { n - 1 };
            self.launcher_select((self.model.launcher_sel + step) % n);
        }
    }

    /// Up or Down: a row of Home's grids, else one entry of the list.
    fn launcher_vertical(&mut self, down: bool) {
        if self.model.launcher_view == crate::model::LauncherView::Home {
            let sel = crate::bar::launcher_data::grid_step(
                &self.model.launcher_sections,
                self.model.launcher_sel,
                down,
                crate::model::LAUNCHER_COLUMNS,
            );
            self.launcher_select(sel);
        } else {
            self.launcher_step(down);
        }
    }

    /// Left or Right: a tile of Home's grid, else into and out of the
    /// selected app's action chips.
    fn launcher_horizontal(&mut self, right: bool) {
        if self.model.launcher_view == crate::model::LauncherView::Home {
            self.launcher_step(right);
            return;
        }
        let chips = match self.model.launcher_results.get(self.model.launcher_sel) {
            Some(crate::model::LauncherItem::App(hit)) => self
                .model
                .apps
                .get(hit.app)
                .map_or(0, |a| a.actions.len()),
            _ => 0,
        };
        self.model.launcher_action = match (self.model.launcher_action, right) {
            (None, true) => (chips > 0).then_some(0),
            (Some(a), true) => Some((a + 1).min(chips.saturating_sub(1))),
            (Some(a), false) => a.checked_sub(1),
            (None, false) => None,
        };
        self.dirty_all();
    }

    /// Pin or unpin the app at `item` in the launcher's list.
    fn pin_item(&mut self, item: usize) {
        let Some(crate::model::LauncherItem::App(hit)) = self.model.launcher_results.get(item)
        else {
            return;
        };
        let Some(app) = self.model.apps.get(hit.app) else {
            return;
        };
        crate::settings::toggle_pin(&app.id);
        self.refresh_launcher_results();
        self.dirty_all();
    }

    fn launcher_key(&mut self, key: Key) {
        match key {
            Key::Enter => {
                let sel = self.model.launcher_sel;
                if let Some(action) = self.model.launcher_action {
                    self.launch_item_action(sel, action);
                } else if let Some(hit) = self.model.launcher_results.get(sel).cloned() {
                    let new = self.keyboard.shift();
                    self.launch_hit(hit, new);
                }
            }
            Key::Pin => self.pin_item(self.model.launcher_sel),
            Key::Down => self.launcher_vertical(true),
            Key::Up => self.launcher_vertical(false),
            Key::Right => self.launcher_horizontal(true),
            Key::Left => self.launcher_horizontal(false),
            Key::Tab => self.launcher_step(true),
            Key::BackTab => self.launcher_step(false),
            Key::Home => self.launcher_select(0),
            Key::End => {
                self.launcher_select(self.model.launcher_results.len().saturating_sub(1))
            }
            k => match Self::launcher_edit(&mut self.model.launcher_query, &k) {
                LauncherEdit::Changed => {
                    // Another query: its files are unknown and it starts at
                    // the top.
                    self.model.launcher_files.clear();
                    self.request_file_search();
                    self.reset_launcher(self.model.launcher_view);
                    self.dirty_all();
                }
                LauncherEdit::Erase => {
                    if self.launcher_home() {
                        self.dirty_all();
                    }
                }
                LauncherEdit::Ignored => {}
            },
        }
    }

    fn network_key(&mut self, key: Key) {
        match key {
            Key::Enter => {
                if let Some(i) = self.model.net_sel {
                    if let Some(n) = self.model.net.networks.get(i).cloned() {
                        let pass = if n.secured && !n.known {
                            Some(self.model.net_pass.clone())
                        } else {
                            None
                        };
                        services::net_connect(&self.services, n.ssid, pass);
                        self.model.net.busy = true;
                        self.model.net_sel = None;
                        self.model.net_pass.clear();
                        self.dirty_all();
                    }
                }
            }
            k => {
                if Self::edit_text(&mut self.model.net_pass, &k) {
                    self.dirty_all();
                }
            }
        }
    }
}
