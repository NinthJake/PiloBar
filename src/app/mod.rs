//! Orchestration: surface set-up, the frame loop, panel state, IPC.

pub mod arrange_panel;
pub mod control;
pub mod gallery;
pub mod input;
pub mod outs;
#[cfg(test)]
mod picker_timing;
pub mod picker_fill;
pub mod picker_open;
pub mod picker_screen;
pub mod render;
pub mod surface;
pub mod wallpaper;

use std::collections::HashMap;
use std::os::fd::AsRawFd;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use wayland_client::protocol::wl_compositor::WlCompositor;
use wayland_client::protocol::wl_keyboard::WlKeyboard;
use wayland_client::protocol::wl_output::WlOutput;
use wayland_client::protocol::wl_pointer::WlPointer;
use wayland_client::protocol::wl_seat::WlSeat;
use wayland_client::protocol::wl_shm::WlShm;
use wayland_client::protocol::wl_surface::WlSurface;
use wayland_client::QueueHandle;
use wayland_protocols::xdg::shell::client::xdg_wm_base::XdgWmBase;
use wayland_protocols_wlr::layer_shell::v1::client::zwlr_layer_shell_v1::{
    Layer, ZwlrLayerShellV1,
};
use wayland_protocols_wlr::layer_shell::v1::client::zwlr_layer_surface_v1::{
    Anchor, KeyboardInteractivity,
};

use crate::config::{self, Edge};
use crate::model::{Model, Panel, Target};
use crate::services::compositor::{self, CompState};
use crate::services::{self, Shared, Worker};
use crate::ui::anim::{Anim, Ease, Tween};
use crate::ui::render::font::FontSet;
use crate::ui::theme::{self, Motion, Transition};

use surface::{sid, Kind, Out, Surf};

use picker_fill::PickerFill;
use picker_screen::Takeover;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Change {
    #[default]
    Nothing,
    Full,
}

/// A workspace focus/move/swap chosen in the overview, run once the
/// compositor has seen the exclusive layer give the keyboard up. Hyprland
/// ignores focus dispatches while an exclusive layer still holds it, and the
/// `set_keyboard_interactivity(None)` sent by `close_panel` only reaches it on
/// the next roundtrip.
pub struct PendingWorkspace {
    pub action: crate::panels::workspaces::Apply,
    pub selector: String,
    pub monitor: String,
    /// The monitor the chosen workspace was active on (the swap's other side).
    pub other: String,
}

impl PendingWorkspace {
    pub fn dispatch(&self) {
        use crate::panels::workspaces::Apply;
        match &self.action {
            Apply::Focus => compositor::focus_workspace_sel(&self.selector),
            Apply::Move => compositor::move_workspace_to_monitor(&self.selector, &self.monitor),
            Apply::Swap(old) => compositor::swap_workspace_into(
                &self.selector,
                &self.monitor,
                old,
                &self.other,
            ),
        }
    }
}

/// A window changed from its overview card: dropping on another workspace
/// tile moves the window by address (focusing it there when the drop is on
/// the invoking monitor's own workspace), dropping on another card of the
/// same tile swaps the two windows in place. The dispatch waits for a
/// roundtrip after the frame (and, for a focusing drop, after the overview
/// releases the keyboard by closing).
pub enum PendingWindowDrop {
    Move {
        address: String,
        selector: String,
        focus: bool,
    },
    Swap {
        address: String,
        other: String,
    },
}

impl PendingWindowDrop {
    pub fn dispatch(&self) {
        match self {
            PendingWindowDrop::Move {
                address,
                selector,
                focus,
            } => {
                compositor::move_window_to_workspace(address, selector);
                if *focus {
                    compositor::focus_window(address);
                }
            }
            PendingWindowDrop::Swap { address, other } => {
                compositor::swap_windows(address, other);
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ToastView {
    pub id: u32,
    pub app: String,
    pub summary: String,
    pub body: String,
    pub icon: crate::model::IconPx,
    pub actions: Vec<(String, String)>,
    pub urgency: u8,
    pub hovered: bool,
    pub age: std::time::Duration,
    pub timeout: std::time::Duration,
}

pub struct AppState {
    pub comp: Option<WlCompositor>,
    pub shm: Option<WlShm>,
    pub xdg: Option<XdgWmBase>,
    pub layer_shell: Option<ZwlrLayerShellV1>,
    pub seat: Option<WlSeat>,
    pub wl_pointer: Option<WlPointer>,
    pub wl_keyboard: Option<WlKeyboard>,
    pub keyboard_surface: Option<u32>,
    pub qh: Option<QueueHandle<AppState>>,
    pub settings_win: Option<crate::settings_window::SettingsWindow>,

    pub fonts: FontSet,
    /// The live status icons: their drop-back state and morphs.
    pub marks: crate::ui::icons::Live,
    pub outs: Vec<Out>,
    /// `setup_surfaces` has run: outputs that appear later build their own
    /// layers as soon as their `Done` arrives.
    pub surfaces_up: bool,
    pub model: Model,
    pub input: input::Input,
    pub keyboard: crate::wl::keyboard::Keyboard,

    pub services: Arc<Shared>,
    pub worker: Worker,
    pub comp_backend: Option<compositor::Backend>,
    pub comp_state: Arc<Mutex<CompState>>,
    /// The overview's live output capture; it holds buffers only while the
    /// workspace panel is open.
    pub cap: services::capture::Capture,

    pub start: Instant,
    pub hidden: bool,
    pub hide_at: Option<Instant>,
    /// `pilo bar open` asked for the bar: auto-hide leaves it out until the
    /// pointer visits it or it is closed.
    pub bar_held: bool,
    pub slide: Tween,
    pub flare: Tween,
    pub panel_t: Tween,
    pub panel_closing: bool,
    /// The picker's opening while it runs.
    pub picker_open: Option<picker_open::PickerOpen>,
    /// `pilo bar close` met an open dashboard: the bar follows once the
    /// sidebar has closed, so the join is never left without its bar.
    pub hide_after_panel: bool,
    /// The sidebar sliders' displayed fill (0..1), eased to the model.
    pub dash_slider: [Anim; 3],

    pub toast_out: usize,
    pub identify_until: Option<Instant>,
    pub icons: crate::bar::icons::IconStore,
    pub launcher_look: crate::panels::launcher::LauncherLook,
    pub launcher: crate::bar::launcher_data::LauncherData,
    pub notif: Option<crate::notifications::Daemon>,
    pub file_search: crate::file_search::FileSearch,
    /// A window to focus once the launcher has let go of the keyboard.
    pub pending_focus: Option<String>,
    /// A workspace dispatch waiting for the overview's keyboard release.
    pub pending_workspace: Option<PendingWorkspace>,
    /// A window dropped from the overview, waiting for its roundtrip.
    pub pending_window_drop: Option<PendingWindowDrop>,
    /// A window card being dragged in the overview.
    pub ws_drag: Option<crate::panels::workspaces::WsDrag>,
    pub wall: wallpaper::WallSettings,
    pub wall_loader: Option<crate::services::wallpaper::Loader>,
    /// The fade painter: blends run there, the frame loop only commits.
    pub wall_blend: Option<crate::services::wallpaper::Blender>,
    pub wall_blend_token: u64,
    pub wall_next_at: Option<Instant>,
    pub wall_seeded: bool,
    /// The open picker's pictures, background and controls.
    pub gallery: gallery::Gallery,
    /// Continuous carousel position (selected index, on a velocity-carrying
    /// spring: a wheel step mid-settle keeps its speed).
    pub wall_scroll: Anim,
    /// The monitor the picker took over, while it owns one: the empty
    /// workspace it put behind the picker and the bar it hid. Holding it in
    /// one place is what makes the restore run once.
    pub picker_screen: Takeover,
    /// The apply sequence (T30): the chosen card growing to the output, the
    /// layer landing under it, the bar, then the monitor going back.
    pub picker_fill: Option<PickerFill>,
    /// The monitor being dragged on the arrange canvas, and its last result.
    pub arrange_drag: Option<crate::arrange::DisplayDrag>,
    pub arrange_notice: String,
    /// A picker prefetch the worker is decoding, so it is asked for once:
    /// (output, picture, width, height).
    pub wall_preview_asked: Option<(usize, PathBuf, u32, u32)>,
    /// Last quick-controls revision seen, to repaint when a tile changes.
    pub quick_rev: u64,
    /// Last capture revision seen by the workspace overview, and the physical
    /// tile pixel size last handed to `capture::set_tile` for each output.
    pub ws_capture_rev: u64,
    /// Until when the overview's first frame is held back on the output it
    /// was opened on, so that output's frozen copy is taken first.
    pub ws_hold: Option<Instant>,
    pub ws_tile: HashMap<usize, (u32, u32)>,
    /// Offscreen pixels for the dashboard's scrolled section column.
    pub dash_off: Vec<u32>,
}

impl AppState {
    pub fn new(fonts: FontSet, worker: Worker) -> Self {
        let backend = compositor::detect();
        let comp_arc = backend
            .as_ref()
            .map(|b| b.state.clone())
            .unwrap_or_else(|| Arc::new(Mutex::new(CompState::default())));
        let mut model = Model::new();
        if let Ok(s) = comp_arc.lock() {
            model.comp = s.clone();
        }
        let launcher = crate::bar::launcher_data::LauncherData::load();
        model.apps = launcher.apps.clone();
        let shared = worker.shared.clone();
        let mut app = Self {
            comp: None,
            shm: None,
            xdg: None,
            layer_shell: None,
            seat: None,
            wl_pointer: None,
            wl_keyboard: None,
            keyboard_surface: None,
            qh: None,
            settings_win: None,
            fonts,
            marks: Default::default(),
            outs: Vec::new(),
            surfaces_up: false,
            model,
            input: input::Input::default(),
            keyboard: Default::default(),
            services: shared,
            worker,
            comp_backend: backend,
            comp_state: comp_arc,
            cap: services::capture::Capture::default(),
            start: Instant::now(),
            hidden: false,
            hide_at: None,
            bar_held: false,
            slide: Tween::out_cubic(0.0, config::DUR_SLIDE),
            flare: Tween::eased(1.0, config::DUR_REVEAL, Ease::OutBack),
            panel_t: Tween::out_cubic(1.0, config::DUR_MED),
            panel_closing: false,
            picker_open: None,
            hide_after_panel: false,
            dash_slider: [theme::spring(Motion::Fast); 3],
            toast_out: 0,
            identify_until: None,
            icons: crate::bar::icons::IconStore::new(),
            launcher_look: Default::default(),
            launcher,
            notif: None,
            file_search: crate::file_search::FileSearch::new(),
            pending_focus: None,
            pending_workspace: None,
            pending_window_drop: None,
            ws_drag: None,
            wall: wallpaper::WallSettings::load(),
            wall_loader: crate::services::wallpaper::Loader::spawn(),
            wall_blend: crate::services::wallpaper::Blender::spawn(),
            wall_blend_token: 0,
            wall_next_at: None,
            wall_seeded: false,
            gallery: Default::default(),
            wall_scroll: crate::panels::wallpaper::camera(),
            picker_screen: Takeover::default(),
            picker_fill: None,
            arrange_drag: None,
            arrange_notice: String::new(),
            wall_preview_asked: None,
            quick_rev: 0,
            ws_capture_rev: 0,
            ws_hold: None,
            ws_tile: HashMap::new(),
            dash_off: Vec::new(),
        };
        // A previous pilo may have been killed while the picker owned a
        // monitor: put that monitor back before anything is drawn.
        app.apply_motion();
        picker_screen::recover();
        app
    }

    pub fn notif_fd(&self) -> Option<i32> {
        use std::os::fd::AsRawFd;
        self.notif.as_ref().map(|n| n.fd.as_raw_fd())
    }

    pub fn drain_notifications(&mut self) {
        let Some((fd, shared)) = self
            .notif
            .as_ref()
            .map(|n| (n.fd.as_raw_fd(), n.shared.clone()))
        else {
            return;
        };
        let mut b = [0u8; 64];
        let _ = unsafe { libc::read(fd, b.as_mut_ptr() as *mut _, b.len()) };
        let closed = crate::notifications::take_closed(&shared);
        if !closed.is_empty() {
            self.model.toasts.retain(|t| !closed.contains(&t.id));
            self.dirty_all();
        }
        let raw = crate::notifications::take_incoming(&shared);
        if raw.is_empty() {
            return;
        }
        for r in raw {
            let ms = if r.timeout_ms < 0 {
                if r.urgency == 0 {
                    3500
                } else {
                    6000
                }
            } else {
                r.timeout_ms as u64
            };
            let timeout = if ms == 0 || r.urgency >= 2 {
                std::time::Duration::ZERO
            } else {
                std::time::Duration::from_millis(ms)
            };
            let icon = r.icon.trim_start_matches("image://icon/").to_string();
            // Keep a persisted copy for the dashboard history. Corner toasts
            // still own their own lifetime; CloseNotification only closes a
            // toast, it never removes the history entry.
            let entry = crate::model::NotifHistory {
                id: r.id,
                app: r.app.clone(),
                summary: r.summary.clone(),
                body: r.body.clone(),
                icon: icon.clone(),
                urgency: r.urgency,
                at: crate::history::now_secs(),
            };
            crate::history::push(&mut self.model.dashboard.history, entry);
            // Indices shifted; a row open by index would point at another.
            self.model.dashboard.history_open = None;
            crate::history::save(&self.model.dashboard.history);
            // Rasterize the history icon now, off the first dashboard frame.
            let _ = self.icons.get(&icon, 26);
            // Do not disturb: history keeps the entry, no toast is shown.
            if crate::settings::dnd() {
                continue;
            }
            let toast = crate::model::Toast {
                id: r.id,
                app: r.app,
                summary: r.summary,
                body: r.body,
                icon,
                actions: r.actions,
                urgency: r.urgency,
                at: Instant::now(),
                timeout,
                hovered: false,
            };
            if let Some(slot) = self.model.toasts.iter_mut().find(|t| t.id == toast.id) {
                *slot = toast;
            } else {
                self.model.toasts.insert(0, toast);
                self.model.toasts.truncate(4);
            }
        }
        self.dirty_all();
    }

    pub fn file_fd(&self) -> i32 {
        self.file_search.fd()
    }

    pub fn on_file_results(&mut self) {
        let Some(files) = self.file_search.take() else {
            return;
        };
        if self.model.panel != Some(Panel::Launcher)
            || self.model.launcher_query.chars().count() < 2
        {
            return;
        }
        self.model.launcher_files = files;
        self.refresh_launcher_results();
        self.dirty_all();
    }

    /// Ask for the query's files; what is already listed stays until the
    /// answer lands.
    pub fn request_file_search(&mut self) {
        if self.files_wanted() {
            self.file_search.request(&self.model.launcher_query);
        } else {
            self.model.launcher_files.clear();
        }
    }

    /// Act on a launcher entry: an open app is switched to unless `new` asks
    /// for another instance.
    pub fn launch_hit(&mut self, hit: crate::model::LauncherItem, new: bool) {
        use crate::model::LauncherItem;
        match hit {
            LauncherItem::App(hit) => {
                if let Some(app) = self.model.apps.get(hit.app).cloned() {
                    match self.model.app_windows().remove(&hit.app).filter(|_| !new) {
                        Some(window) => {
                            self.pending_focus = Some(window);
                            crate::settings::record_use(&app.id);
                        }
                        None => {
                            crate::bar::launcher_data::launch(&app);
                            crate::settings::record_launch(&app.id);
                        }
                    }
                }
            }
            LauncherItem::AllApps => {
                self.reset_launcher(crate::model::LauncherView::AllApps);
                self.dirty_all();
                return;
            }
            LauncherItem::File(path) => {
                let _ = std::process::Command::new("xdg-open")
                    .arg(path)
                    .stdin(std::process::Stdio::null())
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .spawn();
            }
        }
        self.close_panel();
    }

    /// Run a Desktop Entry action of the app at `item` in the launcher's list.
    pub fn launch_item_action(&mut self, item: usize, action: usize) {
        let Some(crate::model::LauncherItem::App(hit)) = self.model.launcher_results.get(item)
        else {
            return;
        };
        let Some(app) = self.model.apps.get(hit.app) else {
            return;
        };
        let Some(action) = app.actions.get(action) else {
            return;
        };
        crate::bar::launcher_data::launch_action(app, action);
        crate::settings::record_launch(&app.id);
        self.close_panel();
    }

    pub fn service_fd(&self) -> i32 {
        use std::os::fd::AsRawFd;
        self.worker.fd.as_raw_fd()
    }

    pub fn comp_fd(&self) -> Option<i32> {
        use std::os::fd::AsRawFd;
        self.comp_backend.as_ref().map(|b| b.fd.as_raw_fd())
    }

    pub fn poll_services(&mut self) {
        self.sync_services();
        // The power profile arrives from its own thread: repaint on a change.
        let power = self.services.power.lock().map(|p| p.clone()).unwrap_or_default();
        if power != self.model.dashboard.set_power {
            self.model.dashboard.set_power = power;
            self.dirty_all();
        }
        self.sync_comp();
    }

    pub fn sync_comp(&mut self) {
        let old_focus = self.model.comp.focused_monitor.clone();
        let changed = if let Ok(s) = self.comp_state.lock() {
            if self.model.comp != *s {
                self.model.comp = s.clone();
                true
            } else {
                false
            }
        } else {
            false
        };
        if changed {
            if let Some(w) = self.settings_win.as_mut() {
                w.surf.change = Change::Full;
            }
            if self.model.comp.focused_monitor != old_focus {
                if let Some(name) = self.model.comp.focused_monitor.clone() {
                    if let Some(i) = self.outs.iter().position(|o| o.connected && o.name == name) {
                        self.toast_out = i;
                    }
                }
            }
            // The overview follows the compositor live while it is open (its
            // tiles, focused card and active markers are all snapshot state).
            if self.model.panel == Some(Panel::Workspaces) && !self.panel_closing {
                self.refresh_workspaces();
            }
            // The dashboard is NOT dismissed here. The overlay backdrop owns
            // outside clicks (and the bar icon toggles it); closing on a
            // compositor focus change made the panel vanish when focus moved
            // without a click (a notification, a tool, a window closing).
            self.dirty_all();
            self.refresh_launcher_icons();
            // Which apps are running can have changed.
            if self.model.panel == Some(Panel::Launcher) {
                self.refresh_launcher_results();
            }
        }
    }

    pub fn on_compositor_event(&mut self) {
        // Drain the wake byte, then copy the worker's state.
        let mut b = [0u8; 64];
        let _ = unsafe {
            libc::read(
                self.comp_fd().unwrap_or(-1),
                b.as_mut_ptr() as *mut _,
                b.len(),
            )
        };
        self.sync_comp();
    }

    pub fn on_services_event(&mut self) {
        let mut b = [0u8; 64];
        let _ = unsafe { libc::read(self.service_fd(), b.as_mut_ptr() as *mut _, b.len()) };
        self.poll_services();
        self.poll_quick();
    }

    /// Repaint when a quick control changed, and show the screenshot toast.
    fn poll_quick(&mut self) {
        let rev = crate::services::quick::revision();
        let mut changed = rev != self.quick_rev;
        if changed {
            self.quick_rev = rev;
        }
        while let Some(t) = crate::services::quick::take_toast() {
            let toast = crate::model::Toast {
                id: t.id,
                app: "pilo".into(),
                summary: t.summary,
                body: t.body,
                icon: String::new(),
                actions: Vec::new(),
                urgency: 1,
                at: Instant::now(),
                timeout: std::time::Duration::from_millis(6000),
                hovered: false,
            };
            self.model.toasts.insert(0, toast);
            self.model.toasts.truncate(4);
            changed = true;
        }
        if changed {
            self.dirty_all();
            if let Some(w) = self.settings_win.as_mut() {
                w.surf.change = Change::Full;
            }
        }
    }

    pub fn dirty_all(&mut self) {
        for o in &mut self.outs {
            o.dirty_all();
        }
    }

    pub fn dirty_ui(&mut self, idx: usize) {
        if let Some(o) = self.outs.get_mut(idx) {
            o.dirty_all();
        }
    }

    /// A snapshot of the slots as the pure identity rules see them.
    fn slot_view(&self) -> Vec<outs::Slot> {
        self.outs
            .iter()
            .map(|o| outs::Slot {
                connected: o.connected,
                name: o.name.clone(),
                layers: o.bar.surface.is_some(),
            })
            .collect()
    }

    /// The compositor can announce one physical output twice (a boot-time
    /// re-enumeration): both globals get a slot before either name is known.
    /// Now that `idx` has a name, disconnect any other connected slot claiming
    /// the same monitor, so exactly one slot draws a bar and a wallpaper.
    /// Returns true when `idx` itself was the duplicate and is gone.
    fn resolve_duplicate_output(&mut self, idx: usize) -> bool {
        loop {
            let Some(drop) = outs::duplicate_to_drop(&self.slot_view(), idx) else {
                return false;
            };
            if drop == idx {
                self.drop_output(idx);
                return true;
            }
            // The discarded slot is normally the empty duplicate. If it had
            // already picked a picture for the name, the surviving output
            // keeps it rather than the wallpaper vanishing with the slot.
            if self.outs[idx].wall_state.shown.is_none() && self.outs[idx].wall_state.want.is_none()
            {
                self.outs[idx].wall_state = std::mem::take(&mut self.outs[drop].wall_state);
            }
            self.drop_output(drop);
        }
    }

    /// The workspace overview: open on the monitor the compositor has focused
    /// (same rule as the wallpaper picker) with a live snapshot of every
    /// non-empty workspace. Starting the capture worker is paired with
    /// `stop_workspaces` once the panel is really gone (after its fade).
    pub fn open_workspaces(&mut self) {
        // Pick up anything the compositor worker saw since the last frame.
        self.sync_comp();
        let out = self
            .model
            .comp
            .focused_monitor
            .as_ref()
            .and_then(|n| self.outs.iter().position(|o| o.connected && &o.name == n))
            .unwrap_or(0);
        let name = self
            .outs
            .get(out)
            .map(|o| o.name.clone())
            .unwrap_or_default();
        let was_open = self.model.panel == Some(Panel::Workspaces);
        if !was_open {
            self.begin_ws_capture(out);
            self.ws_drag = None;
            self.ws_tile.clear();
            self.ws_capture_rev = crate::services::capture::revision();
            self.model.ws_monitor = name.clone();
            self.model.ws_tiles = crate::panels::workspaces::tiles(&self.model.comp, &name);
            self.mark_still();
            self.model.ws_sel = self
                .model
                .ws_tiles
                .iter()
                .position(|t| t.current)
                .unwrap_or(0);
            self.toggle_panel(Panel::Workspaces, out, None);
        } else {
            self.model.ws_monitor = name;
            if self.panel_closing {
                // A toggle during the close fade reopens the overview it still
                // holds the tiles for instead of starting a second capture.
                self.toggle_panel(Panel::Workspaces, out, None);
            }
        }
        self.refresh_workspaces();
        self.model.ws_sel = self.model.ws_sel.min(self.model.ws_tiles.len().saturating_sub(1));
        self.dirty_overlay();
    }

    /// Mark only the overview's overlay dirty (the bar and other surfaces
    /// have not changed).
    pub fn dirty_overlay(&mut self) {
        if let Some(o) = self.outs.get_mut(self.model.panel_out) {
            o.overlay.change = Change::Full;
        }
    }

    /// Rebuild the overview's tiles from the live compositor state, keeping
    /// the selection on the same workspace when it still exists.
    pub fn refresh_workspaces(&mut self) {
        let monitor = self.model.ws_monitor.clone();
        let old_sel = self.model.ws_sel;
        let old_key = self
            .model
            .ws_tiles
            .get(old_sel)
            .map(|t| t.selector.clone());
        self.model.ws_tiles = crate::panels::workspaces::tiles(&self.model.comp, &monitor);
        self.mark_still();
        self.model.ws_sel = old_key
            .and_then(|k| self.model.ws_tiles.iter().position(|t| t.selector == k))
            .unwrap_or_else(|| old_sel.min(self.model.ws_tiles.len().saturating_sub(1)));
        self.sync_ws_capture();
    }

    /// How long the overview's first frame may wait for its output's frozen
    /// copy (the compositor answers a copy when it next draws).
    const WS_HOLD: std::time::Duration = std::time::Duration::from_millis(250);

    /// Start capturing for the overview opened on `out`: one copy of that
    /// output before anything of the overview is on it, then none more.
    fn begin_ws_capture(&mut self, out: usize) {
        services::capture::start();
        services::capture::freeze(out);
        self.ws_hold = Some(Instant::now() + Self::WS_HOLD);
    }

    /// Whether `out`'s overlay must stay unmapped and uncommitted while the
    /// frozen copy of the overview's output is taken: anything the overlay
    /// commits before the compositor answers the copy lands in the copy.
    /// The renderer must not push an overlay job for it either (`Change` is
    /// not what decides an overlay frame).
    pub fn overlay_held(&self, out: usize) -> bool {
        self.model.panel == Some(Panel::Workspaces)
            && self.ws_hold.is_some_and(|dead| {
                out == self.model.panel_out
                    && Instant::now() < dead
                    && !services::capture::is_frozen(out)
            })
    }

    /// Mark the tiles whose monitor shows a frozen copy. Returns whether any
    /// tile changed, so a copy that lands after the hold still flips its chip.
    fn mark_still(&mut self) -> bool {
        let Self { outs, model, .. } = self;
        let mut changed = false;
        // No temporary list: this runs every overview step.
        for t in &mut model.ws_tiles {
            let still = t
                .on
                .as_ref()
                .and_then(|n| outs.iter().position(|o| o.connected && &o.name == n))
                .is_some_and(services::capture::is_frozen);
            if t.still != still {
                t.still = still;
                changed = true;
            }
        }
        changed
    }

    /// Tell the capture worker the tile picture size the overview draws at
    /// (only when it changes) and pull the current previews into the model.
    fn sync_ws_capture(&mut self) {
        if self.model.panel != Some(Panel::Workspaces) {
            return;
        }
        let out_idx = self.model.panel_out;
        let Some((sw, sh, scale)) = self
            .outs
            .get(out_idx)
            .map(|o| (o.screen_w.max(1), o.screen_h.max(1), o.sc()))
        else {
            return;
        };
        let aspect =
            crate::panels::workspaces::monitor_aspect(&self.model.comp, &self.model.ws_monitor);
        let layout = crate::panels::workspaces::overview_layout(
            sw,
            sh,
            self.model.ws_tiles.len(),
            aspect,
        );
        if layout.tile_w > 0 && layout.tile_h > 0 {
            // Capture's tile is the pixel size the whole-output picture is
            // filtered to: the overview draws it on this output's buffer, so
            // its physical pixels are the logical tile times this scale.
            let tile = (
                ((layout.tile_w as f32 * scale).round() as u32).max(1),
                ((layout.tile_h as f32 * scale).round() as u32).max(1),
            );
            // A preview comes from the output showing the tile's workspace;
            // each queried output needs its tile size set before preview().
            let mut queried: Vec<usize> = Vec::new();
            for tile in &self.model.ws_tiles {
                let Some(name) = tile.on.as_deref() else {
                    continue;
                };
                if let Some(i) = self
                    .outs
                    .iter()
                    .position(|o| o.connected && o.name == name)
                {
                    if !queried.contains(&i) {
                        queried.push(i);
                    }
                }
            }
            for i in queried {
                if self.ws_tile.get(&i) != Some(&tile) {
                    crate::services::capture::set_tile(i, tile);
                    self.ws_tile.insert(i, tile);
                }
            }
        }
        self.fetch_ws_previews();
    }

    /// Copy the latest captured previews into the overview's window cards.
    /// Only a tile whose workspace is shown on a connected output has a
    /// frame to crop from (from that output, not the invoking one); a hidden
    /// workspace keeps the plain placeholder. Cheap until the capture
    /// revision moves; the frames stay owned by the capture worker and only
    /// their `Arc` is shared.
    fn fetch_ws_previews(&mut self) {
        if self.model.panel != Some(Panel::Workspaces) {
            return;
        }
        let Self { outs, model, .. } = self;
        let crate::model::Model { comp, ws_tiles, .. } = model;
        for tile in ws_tiles.iter_mut() {
            let source = tile
                .on
                .as_deref()
                .and_then(|name| outs.iter().position(|o| o.connected && o.name == name));
            for w in tile.windows.iter_mut() {
                w.preview = source.and_then(|out_idx| {
                    comp.clients
                        .iter()
                        .find(|c| c.address == w.address)
                        .and_then(|c| crate::services::capture::preview(out_idx, c))
                });
            }
        }
    }

    /// Stop the capture worker and drop the previews once the overview is
    /// gone (its close fade is over, or it closed instantly).
    fn stop_workspaces(&mut self) {
        crate::services::capture::stop();
        self.ws_tile.clear();
        for tile in &mut self.model.ws_tiles {
            for w in &mut tile.windows {
                w.preview = None;
            }
        }
        self.model.ws_tiles.clear();
        self.model.ws_sel = 0;
        self.ws_drag = None;
    }

    /// Move the overview's selection across the tile grid and redraw.
    pub fn ws_nav(&mut self, nav: crate::panels::workspaces::Nav) {
        let n = self.model.ws_tiles.len();
        if n == 0 {
            return;
        }
        let (sw, sh) = self
            .outs
            .get(self.model.panel_out)
            .map(|o| (o.screen_w.max(1), o.screen_h.max(1)))
            .unwrap_or((1920, 1080));
        let aspect =
            crate::panels::workspaces::monitor_aspect(&self.model.comp, &self.model.ws_monitor);
        let layout = crate::panels::workspaces::overview_layout(sw, sh, n, aspect);
        let sel = crate::panels::workspaces::select_nav(self.model.ws_sel, nav, layout.cols, n);
        if sel != self.model.ws_sel {
            self.model.ws_sel = sel;
            self.dirty_overlay();
        }
    }

    /// Cancel an in-progress card drag (Escape, closing the overview, the
    /// pointer leaving the surface) and repaint the ghost/highlight away.
    pub fn cancel_ws_drag(&mut self) {
        if self.ws_drag.take().is_some() {
            // The press that began the drag must not turn the next release
            // into a click on the stale card target.
            self.input.pressed = None;
            self.dirty_overlay();
        }
    }

    /// A drag motion: after the threshold the ghost follows the pointer and
    /// the overlay repaints; below it nothing is drawn yet. Motion past the
    /// overlay's bounds cancels the drag like a pointer leave (a held button
    /// keeps pointer focus on the surface, so no leave arrives).
    pub fn ws_drag_motion(&mut self, x: f32, y: f32) {
        if self.ws_drag.is_none() {
            return;
        }
        let Some((sw, sh)) = self
            .outs
            .get(self.model.panel_out)
            .map(|o| (o.screen_w.max(1), o.screen_h.max(1)))
        else {
            self.cancel_ws_drag();
            return;
        };
        if !crate::panels::workspaces::pointer_in_surface((x, y), sw, sh) {
            self.cancel_ws_drag();
            return;
        }
        let Some(d) = self.ws_drag.as_mut() else {
            return;
        };
        d.pos = (x, y);
        if !d.started && crate::panels::workspaces::drag_started(d.start, d.pos) {
            d.started = true;
        }
        if d.started {
            self.dirty_overlay();
        }
    }

    /// A release ending a drag candidate. Returns `true` when the threshold
    /// was crossed (the release is a drop); `false` leaves an unmoved press
    /// to the ordinary click path.
    pub fn ws_drag_release(&mut self) -> bool {
        let Some(drag) = self.ws_drag.take() else {
            return false;
        };
        if !drag.started {
            return false;
        }
        self.dirty_overlay();
        self.finish_ws_drop(&drag);
        true
    }

    /// Run the drop decision for a dropped card from the live compositor
    /// state. Dropping on the source tile's empty space or outside the tiles
    /// does nothing; another card of the source tile swaps the two windows;
    /// a move to the invoking monitor's active workspace closes the overview
    /// so the window can be focused there after the move.
    fn finish_ws_drop(&mut self, drag: &crate::panels::workspaces::WsDrag) {
        use crate::panels::workspaces::{decide_target_drop, hover_target, DropDecision};
        self.sync_comp();
        let out_idx = self.model.panel_out;
        let Some((sw, sh)) = self
            .outs
            .get(out_idx)
            .map(|o| (o.screen_w.max(1), o.screen_h.max(1)))
        else {
            return;
        };
        let monitor = self.model.ws_monitor.clone();
        let tiles = &self.model.ws_tiles;
        let aspect = crate::panels::workspaces::monitor_aspect(&self.model.comp, &monitor);
        let layout = crate::panels::workspaces::overview_layout(sw, sh, tiles.len(), aspect);
        let target = hover_target(drag, tiles, &layout.tiles, &monitor);
        let decision = decide_target_drop(drag, target, tiles, &monitor);
        match decision {
            DropDecision::Noop => {}
            DropDecision::Move { selector, focus } => {
                self.pending_window_drop = Some(PendingWindowDrop::Move {
                    address: drag.address.clone(),
                    selector,
                    focus,
                });
                if focus {
                    self.close_panel();
                }
            }
            DropDecision::Swap { address } => {
                self.pending_window_drop = Some(PendingWindowDrop::Swap {
                    address: drag.address.clone(),
                    other: address,
                });
            }
        }
    }

    /// Take the selected tile: its workspace comes to the monitor the panel
    /// was opened on and is focused there; when it is active on another
    /// monitor the two swap places (as the panel has always done). The whole
    /// decision is read from the live compositor state.
    pub fn apply_workspace_selection(&mut self) {
        self.sync_comp();
        let Some(tile) = self.model.ws_tiles.get(self.model.ws_sel).cloned() else {
            return;
        };
        let monitor = self.model.ws_monitor.clone();
        let old = self.model.comp.active_workspace_selector(&monitor);
        let action = crate::panels::workspaces::decide(
            tile.on.as_deref(),
            &tile.monitor,
            &monitor,
            old.as_deref(),
            &tile.selector,
        );
        let other = tile.on.clone().unwrap_or_default();
        let selector = tile.selector.clone();
        // The overview holds keyboard focus exclusively until the close has
        // gone through a roundtrip; run the dispatch from the frame loop
        // (like the launcher's pending focus) once the compositor has seen it.
        self.pending_workspace = Some(PendingWorkspace {
            action,
            selector,
            monitor,
            other,
        });
        self.close_panel();
    }

    pub fn on_output_named(&mut self, idx: usize) {
        if self.resolve_duplicate_output(idx) {
            // A second global named the same monitor: this slot is gone and
            // must not become the toast output or a panel anchor.
            return;
        }
        let name = self
            .outs
            .get(idx)
            .map(|o| o.name.clone())
            .unwrap_or_default();
        let focused = self.model.comp.focused_monitor.clone();
        if focused.as_deref() == Some(name.as_str()) || self.toast_out == idx {
            self.toast_out = idx;
        }
        self.dirty_ui(idx);
    }

    /// Create one layer surface per output. Call after the initial roundtrip,
    /// when the globals and outputs are known. Outputs that appear later get
    /// theirs from [`AppState::on_output_ready`].
    pub fn setup_surfaces(&mut self, qh: &QueueHandle<Self>) {
        for i in 0..self.outs.len() {
            if self.outs[i].connected {
                self.create_layers(i, qh);
            }
        }
        // The bar maps immediately; the overlay and toasts commit lazily.
        for out in &self.outs {
            if let Some(s) = &out.bar.surface {
                s.commit();
            }
        }
        self.surfaces_up = true;
        // Read brightness once at startup for the focused monitor, off the
        // frame loop (ddcutil takes ~650 ms per display).
        let i = self.focused_output();
        if let Some(name) = self.outs.get(i).map(|o| o.name.clone()) {
            let outputs = self.output_names();
            services::brightness_refresh(&self.services, &name, outputs);
        }
        // Decode the visible history icons once, so the first dashboard open
        // does not stall on SVG/PNG rasterization.
        for h in self
            .model
            .dashboard
            .history
            .iter()
            .take(crate::panels::dashboard::MAX_NOTIF_ROWS)
        {
            if !h.icon.is_empty() {
                let _ = self.icons.get(&h.icon, 26);
            }
        }
    }

    /// The full layer set for one (connected) output. `make_layer` asks for a
    /// Configure, so nothing is drawn until the compositor reports the real
    /// size and the surface's scale.
    pub fn create_layers(&mut self, i: usize, qh: &QueueHandle<Self>) {
        let (Some(comp), Some(shell)) = (self.comp.clone(), self.layer_shell.clone()) else {
            return;
        };
        let top = crate::settings::edge() == Edge::Top;
        let zone = if crate::settings::over_windows() {
            -1
        } else {
            config::BAR_H as i32
        };
        let Some(out) = self.outs.get_mut(i) else {
            return;
        };
        let Some(output) = out.output.as_ref() else {
            return;
        };

        out.bar = make_layer(
            &comp,
            &shell,
            output,
            qh,
            sid(i, Kind::Bar),
            Kind::Bar,
            Layer::Top,
            "pilo-bar",
            0,
            config::BAR_H,
            if top { Anchor::Top } else { Anchor::Bottom } | Anchor::Left | Anchor::Right,
            zone,
            KeyboardInteractivity::None,
            (0, 0, 0, 0),
        );
        out.bar_zone = zone;

        out.overlay = make_layer(
            &comp,
            &shell,
            output,
            qh,
            sid(i, Kind::Overlay),
            Kind::Overlay,
            Layer::Overlay,
            "pilo-popup",
            0,
            0,
            Anchor::Top | Anchor::Bottom | Anchor::Left | Anchor::Right,
            -1,
            KeyboardInteractivity::OnDemand,
            (0, 0, 0, 0),
        );

        out.overlay.unmapped = true;
        // 620 leaves a 604 px stack band with 8 px margins: four normal toast
        // cards (one-line title, two-line body, 40 px action row) need ~572 px.
        // Taller cards are dropped, never clipped, so this is the sensible
        // ceiling; bar margin 40 + 620 = 660 still fits a 1280x720 output.
        let (tw, th) = (380u32, 620u32);
        out.toast_size = (tw, th);
        out.toasts = make_layer(
            &comp,
            &shell,
            output,
            qh,
            sid(i, Kind::Toasts),
            Kind::Toasts,
            Layer::Overlay,
            "pilo-notifications",
            tw,
            th,
            if top {
                Anchor::Top | Anchor::Right
            } else {
                Anchor::Bottom | Anchor::Right
            },
            -1,
            KeyboardInteractivity::None,
            (
                if top { config::BAR_H as i32 + 6 } else { 0 },
                8,
                if top { 0 } else { config::BAR_H as i32 + 6 },
                8,
            ),
        );
        out.toasts.unmapped = true;
        out.identify = make_layer(
            &comp,
            &shell,
            output,
            qh,
            sid(i, Kind::Identify),
            Kind::Identify,
            Layer::Overlay,
            "pilo-identify",
            0,
            0,
            Anchor::Top | Anchor::Bottom | Anchor::Left | Anchor::Right,
            -1,
            KeyboardInteractivity::None,
            (0, 0, 0, 0),
        );
        out.identify.unmapped = true;

        // The desktop background. It is under everything and ignores
        // exclusive zones; its picture is drawn by the wallpaper code.
        out.wall = make_layer(
            &comp,
            &shell,
            output,
            qh,
            sid(i, Kind::Wall),
            Kind::Wall,
            Layer::Background,
            "pilo-wallpaper",
            0,
            0,
            Anchor::Top | Anchor::Bottom | Anchor::Left | Anchor::Right,
            -1,
            KeyboardInteractivity::None,
            (0, 0, 0, 0),
        );

        // The control dashboard: a right-edge strip of its own, on the same
        // popup namespace as the panels. It is always the same width; only
        // the content slides and the exclusive zone grows with the slide, so
        // the compositor moves windows instead of us resizing the surface.
        out.dashboard = make_layer(
            &comp,
            &shell,
            output,
            qh,
            sid(i, Kind::Dashboard),
            Kind::Dashboard,
            Layer::Overlay,
            "pilo-popup",
            config::DASH_W,
            0,
            Anchor::Top | Anchor::Right | Anchor::Bottom,
            0,
            KeyboardInteractivity::OnDemand,
            dashboard_margins(zone),
        );
        out.dashboard.unmapped = true;
        out.dashboard_zone = 0;
    }

    /// One of the outputs reported its first `Done` (name, mode and scale are
    /// in). An output that appeared after startup gets its layer set here, so
    /// the first buffer already has the real scale; the surfaces take their
    /// size from the first Configure (which the compositor sends even when the
    /// output reports no current mode).
    pub fn on_output_ready(&mut self, idx: usize, qh: &QueueHandle<Self>) {
        if !self.surfaces_up {
            return; // `setup_surfaces` is about to cover it
        }
        let Some(out) = self.outs.get_mut(idx) else {
            return;
        };
        if !out.connected || out.bar.surface.is_some() {
            return;
        }
        if out.name.is_empty() {
            // wl_output < 4 has no name; keep the output addressable.
            out.name = format!("output-{}", idx + 1);
        }
        // Safety net for a duplicate whose name arrived out of order: never
        // build a second layer set for a monitor another slot already serves.
        if self.resolve_duplicate_output(idx) {
            return;
        }
        self.create_layers(idx, qh);
        // The wallpaper is picked when the wall surface's first Configure
        // gives it a size (`render_wallpapers`).
    }

    /// `wl_registry.global_remove`: if it is one of our outputs, tear its
    /// layers down and leave every other output untouched.
    pub fn on_global_remove(&mut self, name: u32) {
        let Some(idx) = self
            .outs
            .iter()
            .position(|o| o.connected && o.global_name == name)
        else {
            return;
        };
        self.drop_output(idx);
    }

    fn drop_output(&mut self, idx: usize) {
        if self.input.active.is_some_and(|(i, _)| i == idx) {
            self.input.active = None;
            self.input.hover = None;
            self.input.pressed = None;
            self.input.dragging_volume = false;
        }
        if self
            .keyboard_surface
            .is_some_and(|sid| sid >> 4 == idx as u32)
        {
            self.keyboard_surface = None;
            self.keyboard.leave();
        }
        // A panel on the vanished screen goes away with it.
        if let Some(panel) = self.model.panel.filter(|_| self.model.panel_out == idx) {
            self.model.panel = None;
            self.panel_closing = false;
            self.model.power_confirm = None;
            if panel == Panel::Wallpaper {
                self.gallery.close();
            }
            self.schedule_hide();
        }
        if let Some(out) = self.outs.get_mut(idx) {
            out.disconnect();
        }
        if self.toast_out == idx {
            // The vanished output was the toast one: fall back to any other.
            if let Some(other) = self.outs.iter().position(|o| o.connected) {
                self.toast_out = other;
            }
        }
        self.dirty_all();
    }

    pub fn bar_zone(&self) -> i32 {
        if crate::settings::over_windows() || (crate::settings::auto_hide() && self.hidden) {
            -1
        } else {
            config::BAR_H as i32
        }
    }

    pub fn any_active(&self) -> bool {
        self.slide.is_active()
            || self.marks.morphing()
            || self.feedback_active()
            || self.flare.is_active()
            || self.panel_t.is_active()
            || self.launcher_look.active()
            || self.picker_fill.is_some()
            || self.picker_open.as_ref().is_some_and(|o| o.is_active())
            || self.arrange_drag.is_some()
            || self.wallpaper_active()
            || self.wall_scroll.is_active()
            || self.outs.iter().any(|o| o.picker_away.is_active())
            || self.outs.iter().any(|o| o.ws_pill.is_active())
            || self.outs.iter().any(|o| o.launcher_mark.active())
            || (self.model.panel == Some(Panel::Wallpaper) && self.gallery.is_active())
            || self.model.dashboard.page_t.is_active()
            || self.dash_slider.iter().any(|a| a.is_active())
            || self.model.dashboard.quick_t.iter().any(|a| a.is_active())
            || self.settings_win.as_ref().is_some_and(|w| w.anim_active())
    }

    /// A surface has a change waiting to be drawn.
    pub fn frames_pending(&self) -> bool {
        if let Some(w) = &self.settings_win {
            if w.open && w.surf.pending() {
                return true;
            }
        }
        self.outs.iter().any(|o| {
            [
                &o.bar,
                &o.overlay,
                &o.toasts,
                &o.identify,
                &o.wall,
                &o.dashboard,
            ]
            .iter()
            .any(|s| s.pending())
        })
    }

    /// Milliseconds until the next state deadline (hide timer, toast expiry).
    pub fn next_deadline_ms(&self) -> Option<i32> {
        let now = Instant::now();
        let mut soon: Option<Instant> = None;
        // Only a hide that `step` would act on: one left waiting behind an
        // open panel is in the past, and would never let the loop block.
        if crate::settings::auto_hide() && !self.hidden && self.model.panel.is_none() {
            soon = self.hide_at;
        }
        if let Some(at) = self.identify_until {
            soon = Some(soon.map_or(at, |s| s.min(at)));
        }
        let elapsed = self.start.elapsed().as_millis() as u64;
        if let Some(ms) = self.marks.next_step_in(elapsed, config::motion_on()) {
            let at = now + std::time::Duration::from_millis(ms);
            soon = Some(soon.map_or(at, |s| s.min(at)));
        }
        if let Some(since) = self.model.dashboard.wifi_since {
            if self.model.panel == Some(Panel::Dashboard) {
                let at = since + std::time::Duration::from_secs(12);
                soon = Some(soon.map_or(at, |s| s.min(at)));
            }
        }
        // Only while the picker is up: `step` acts on it nowhere else.
        if let Some(at) = self.gallery.deadline() {
            if self.model.panel == Some(Panel::Wallpaper) {
                soon = Some(soon.map_or(at, |s| s.min(at)));
            }
        }
        if let Some(at) = self.wall_next_at {
            soon = Some(soon.map_or(at, |s| s.min(at)));
        }
        // A capture request waits for its turn, never longer than the poll.
        if let Some(at) = self.ws_hold {
            if self.overlay_held(self.model.panel_out) {
                soon = Some(soon.map_or(at, |s| s.min(at)));
            }
        }
        if let Some(d) = self.cap.until_due() {
            let at = now + d;
            soon = Some(soon.map_or(at, |s| s.min(at)));
        }
        for o in &self.outs {
            if let Some(at) = o.wall_state.drop_at {
                soon = Some(soon.map_or(at, |s| s.min(at)));
            }
        }
        for t in &self.model.toasts {
            if t.hovered || t.timeout.is_zero() {
                continue;
            }
            let at = t.at + t.timeout;
            soon = Some(soon.map_or(at, |s| s.min(at)));
        }
        soon.map(|at| at.saturating_duration_since(now).as_millis().min(60_000) as i32 + 1)
    }

    /// Point every output's workspace pill at what its row shows now.
    pub fn sync_ws_pills(&mut self) {
        let dur = config::DUR_GLIDE * config::motion_scale();
        for i in 0..self.outs.len() {
            let (ids, active) = crate::bar::widgets::workspace_row(self, i);
            self.outs[i].ws_pill.sync(&ids, active, dur);
        }
    }

    /// Every bar's launcher icon follows the launcher, however it opened or
    /// closed (a close turns it back at once, not when the fade is over), and
    /// its own pointer. A step that changes it redraws the bar, which damages
    /// only the icon's cell.
    fn step_launcher_marks(&mut self, dt: f32, scale: f32) {
        let open = self.model.panel == Some(Panel::Launcher) && !self.panel_closing;
        let target = Some(Target::Launcher);
        for (i, out) in self.outs.iter_mut().enumerate() {
            let hover = self.input.active == Some((i, Kind::Bar)) && self.input.hover == target;
            let press = hover && self.input.pressed.as_ref().map(|p| &p.0) == target.as_ref();
            if out.launcher_mark.follow(open, hover, press, dt, scale) {
                out.bar.change = Change::Full;
            }
        }
    }

    /// The live values the status icons are drawn from.
    fn icon_inputs(&self) -> crate::ui::icons::Inputs {
        use crate::model::{BtTaskKind, NetBackend, TaskPhase};
        let (net, bt, audio) = (&self.model.net, &self.model.bt, &self.model.audio);
        let percent = |v: f32| (v.max(0.0) * 100.0).round() as u32;
        let brightness = &self.model.brightness;
        crate::ui::icons::Inputs {
            net: crate::ui::icons::NetInput {
                known: net.backend != NetBackend::Unknown,
                powered: net.powered,
                wired: net.wired,
                connected: net.connected,
                joining: net.conn.phase == TaskPhase::Running
                    && !(net.connected && net.ssid == net.conn.target),
                signal: net.signal,
            },
            volume: percent(audio.volume),
            muted: audio.muted,
            mic_volume: percent(audio.mic_volume),
            mic_muted: audio.mic_muted,
            brightness: (brightness.ready && brightness.available).then_some(brightness.percent),
            bt_powered: bt.available && bt.powered,
            bt_joining: bt.conn.phase == TaskPhase::Running
                && matches!(bt.task_kind, BtTaskKind::Connect | BtTaskKind::Pair),
            bt_connected: bt.devices.iter().any(|d| d.connected),
            dnd: crate::settings::dnd(),
        }
    }

    /// Hand the icons what the model says now; a changed stage starts its
    /// morph on the next step.
    pub fn sync_icons(&mut self) {
        let inputs = self.icon_inputs();
        let now = self.start.elapsed().as_millis() as u64;
        self.marks.sync(inputs, now, config::motion_on());
    }

    /// Move the icons' morphs, and mark what shows them.
    fn step_icons(&mut self, dt: f32, scale: f32) {
        let now = self.start.elapsed().as_millis() as u64;
        let moved = self.marks.step(dt / scale.max(0.01), now, scale > 0.0);
        if !moved.any {
            return;
        }
        if moved.bar {
            for out in &mut self.outs {
                out.bar.change = Change::Full;
            }
        }
        if let Some(out) = self.outs.get_mut(self.model.panel_out) {
            out.overlay.change = Change::Full;
            out.dashboard.change = Change::Full;
        }
    }

    /// Advance animations. `dt` is 0 on the first frame after an idle wake.
    pub fn step(&mut self, dt: f32) {
        // The overview captures while it is the panel, close fade included,
        // and lets go of every buffer the moment it is not (any way it ended:
        // a close, another panel, its output unplugging).
        let overview = self.model.panel == Some(Panel::Workspaces);
        if overview != services::capture::is_on() {
            if overview {
                let out = self.model.panel_out;
                self.begin_ws_capture(out);
            } else {
                services::capture::stop();
                self.ws_hold = None;
            }
        }
        if let (Some(shm), Some(qh)) = (self.shm.as_ref(), self.qh.as_ref()) {
            self.cap
                .sync(&self.outs, &self.comp_state, Some(shm), qh);
        }
        // The overview's first frame waits (at most `WS_HOLD`) for the copy
        // of the output it is opened on, so that copy shows the screen
        // without the overview. Until then that output's overlay is held
        // (`overlay_held`, enforced in the renderer); its bar is redrawn, for
        // the compositor to draw and answer the copy.
        let scale = config::motion_scale();
        self.step_feedback(dt, scale);
        self.step_icons(dt, scale);
        let bar_moving = self.slide.is_active() || self.flare.is_active();
        let panel_moving = self.panel_t.is_active();
        self.slide.step(dt);
        self.flare.step(dt);
        // While the picker's fill runs, the panel tween is held where the fill
        // captured it: the surround keeps the exact entrance transform the
        // chosen card grew out of (and fades out behind it) instead of moving
        // while the card is fixed to its captured start.
        if self.picker_fill.is_none() {
            self.panel_t.step(dt);
        }
        if self.launcher_look.step(dt) {
            if let Some(o) = self.outs.get_mut(self.model.panel_out) {
                o.overlay.change = Change::Full;
            }
        }
        self.arrange_step();
        self.step_picker_open(dt);
        self.step_wallpaper_anim(dt);
        // The picker's apply sequence (T30) rides the same clock: it reads the
        // wallpaper layer's state, so it steps after the fades.
        let filling = self.step_picker_fill(dt);
        if let Some(w) = self.settings_win.as_mut() {
            w.step(dt);
        }
        // The control center's page slide runs on the same frame clock; the
        // sidebar has to be marked dirty while it moves.
        let mut dash_moved = self.dash_step(dt);
        // The sliders' fills ease to the model with a fast spring; with
        // motion off they jump.
        let fracs = [
            (self.model.brightness.percent as f32 / 100.0).clamp(0.0, 1.0),
            self.model.audio.volume.clamp(0.0, 1.0),
            self.model.audio.mic_volume.clamp(0.0, 1.0),
        ];
        let dragging = [
            self.input.dragging_brightness,
            self.input.dragging_volume,
            self.input.dragging_mic,
        ];
        for ((anim, target), direct) in self.dash_slider.iter_mut().zip(fracs).zip(dragging) {
            dash_moved |= anim.follow(target, dt, if direct { 0.0 } else { scale });
        }
        if dash_moved && self.model.panel == Some(Panel::Dashboard) {
            if let Some(o) = self.outs.get_mut(self.model.panel_out) {
                if o.dashboard.conf.is_some() {
                    o.dashboard.change = Change::Full;
                }
            }
        }
        // A spring lands exactly on its target on the frame it settles; that
        // frame changes the value and must still be painted, or the surface
        // keeps the last frame, whose sub-pixel offset can round a card's
        // edge the other way.
        let cam_before = self.wall_scroll.value();
        let mut wall_moved = self.wall_scroll.step(dt);
        wall_moved |= self.wall_scroll.value() != cam_before;
        if wall_moved {
            if let Some(o) = self.outs.get_mut(self.model.panel_out) {
                o.overlay.change = Change::Full;
            }
        }
        self.gallery_step(dt);
        // The picker comes to rest on a picture: fetch its full-size decode
        // now, so Enter can grow the card at once (T30).
        self.step_wall_preview();

        // The overview repaints only when the capture worker publishes a new
        // frame; at rest nothing here marks its surface dirty.
        if self.model.panel == Some(Panel::Workspaces) && !self.panel_closing {
            let rev = crate::services::capture::revision();
            if rev != self.ws_capture_rev {
                self.ws_capture_rev = rev;
                self.fetch_ws_previews();
                self.dirty_overlay();
            }
        }

        self.step_launcher_marks(dt, scale);
        self.sync_ws_pills();
        for out in &mut self.outs {
            if out.ws_pill.step(dt) {
                out.bar.change = Change::Full;
            }
        }

        // Tweens are driven here, so the surfaces they move must be marked
        // dirty on every step — otherwise a frame lands mid-animation and
        // nothing redraws until an unrelated event arrives.
        if bar_moving {
            for out in &mut self.outs {
                out.bar.change = Change::Full;
            }
        }
        for out in &mut self.outs {
            // The settling frame changes the value too, so it is painted.
            let before = out.picker_away.value();
            if out.picker_away.step(dt) || out.picker_away.value() != before {
                out.bar.change = Change::Full;
            }
        }
        // A frozen entrance still reports active. Only the fill itself
        // damages its output while it grows, never while waiting for decode.
        if !filling && panel_moving {
            let dash = self.model.panel == Some(Panel::Dashboard);
            for out in &mut self.outs {
                if dash {
                    // The overlay is only the static click-outside backdrop;
                    // the sidebar itself is the surface that slides.
                    if out.dashboard.conf.is_some() {
                        out.dashboard.change = Change::Full;
                    }
                } else {
                    out.overlay.change = Change::Full;
                }
            }
        }
        // The dashboard reserves its width as it slides: the reserved strip
        // steps with the tween, so tiled windows are pushed/let back.
        self.apply_dashboard_zone();

        if crate::settings::auto_hide() && !self.hidden {
            if let Some(at) = self.hide_at {
                if Instant::now() >= at && self.model.panel.is_none() {
                    self.hidden = true;
                    self.slide.to(1.0);
                    self.flare.to(0.0);
                    self.hide_at = None;
                    self.dirty_all();
                    self.apply_zones();
                }
            }
        }

        // The picker only owns its monitor while it is the open panel: every
        // close that is not its own fade — another panel replacing it, motion
        // off, the output unplugging — gives the workspace and the bar back at
        // once. The picker's fade keeps the takeover until its last frame (a
        // toggle then reopens it untouched), which is the release below. While
        // the fill runs, the sequence owns the takeover: it drops the card
        // before the monitor is given back.
        if self.picker_fill.is_none()
            && self.picker_screen.is_held()
            && self.model.panel != Some(Panel::Wallpaper)
        {
            self.leave_picker_screen();
        }

        if self.panel_closing && !self.panel_t.is_active() && self.picker_open.is_none() {
            let was_wallpaper = self.model.panel == Some(Panel::Wallpaper);
            let was_workspaces = self.model.panel == Some(Panel::Workspaces);
            self.model.panel = None;
            self.panel_closing = false;
            if was_wallpaper {
                // The close fade has painted its last frame: the cards can go.
                self.gallery.close();
            }
            if was_workspaces {
                self.stop_workspaces();
            }
            // The last step of the close restores the monitor in the same
            // frame the panel goes away, not on the next loop iteration
            // (which can be up to a second later when nothing else is dirty).
            // This is the only release for the picker's own fade.
            self.leave_picker_screen();
            self.apply_dashboard_zone();
            self.dirty_all();
            if self.hide_after_panel {
                self.hide_after_panel = false;
                self.hide_bar_now();
            } else {
                // The bar is on its own again: resume auto-hide on the normal
                // delay instead of waiting for the pointer to visit it.
                self.schedule_hide();
            }
        }

        // A connect that never resolves must not leave the row spinning: the
        // worker's iwctl/nmlci call has no timeout of its own.
        if self.model.panel == Some(Panel::Dashboard) {
            if let Some(since) = self.model.dashboard.wifi_since {
                let running = self.model.net.conn.phase == crate::model::TaskPhase::Running;
                if !running || self.model.net.connected {
                    self.model.dashboard.wifi_since = None;
                } else if since.elapsed() >= std::time::Duration::from_secs(12) {
                    services::net_connect_timeout(&self.services);
                    self.model.dashboard.wifi_since = None;
                    self.dirty_all();
                }
            }
        }

        if self.identify_until.is_some_and(|t| Instant::now() >= t) {
            self.identify_until = None;
            self.dirty_all();
        }

        // Expire notifications.
        let now = Instant::now();
        let before = self.model.toasts.len();
        let expired: Vec<u32> = self
            .model
            .toasts
            .iter()
            .filter(|t| t.expired(now))
            .map(|t| t.id)
            .collect();
        self.model.toasts.retain(|t| !expired.contains(&t.id));
        for id in expired {
            crate::notifications::expire(id);
        }
        if self.model.toasts.len() != before {
            self.dirty_all();
        }

        // Fast service refresh only while a panel needs it.
        let panel = self.model.panel;
        services::set_fast(
            &self.services,
            matches!(panel, Some(Panel::Network | Panel::Dashboard)),
            matches!(panel, Some(Panel::Sound | Panel::Dashboard)),
            matches!(panel, Some(Panel::Network | Panel::Dashboard)),
        );
        // The overview's first frame waits (at most `WS_HOLD`) for the copy
        // of the output it is opened on, so that copy shows the screen
        // without the overview. Until then that output's overlay is held
        // (`overlay_held`, enforced in the renderer); its bar is redrawn, for
        // the compositor to draw and answer the copy.
        if self.model.panel == Some(Panel::Workspaces) {
            let mut dirty = false;
            if let Some(dead) = self.ws_hold {
                let out = self.model.panel_out;
                if services::capture::is_frozen(out) || Instant::now() >= dead {
                    self.ws_hold = None;
                    // The fade may have run its course while held: show it now.
                    dirty = true;
                } else if let Some(o) = self.outs.get_mut(out) {
                    o.overlay.change = Change::Nothing;
                    o.bar.change = Change::Full;
                }
            }
            // A frozen copy that lands after `WS_HOLD` still marks its tile
            // (and repaints the chip): the hold only bounds the first wait.
            // One call per step, only once the hold is over.
            if self.ws_hold.is_none() && self.mark_still() {
                dirty = true;
            }
            if dirty {
                self.dirty_overlay();
            }
        } else {
            self.ws_hold = None;
        }
    }

    pub fn apply_zones(&mut self) {
        let zone = self.bar_zone();
        // The picker takes only its own output's strip: every other monitor
        // keeps the bar's zone. Once the fill's bar phase starts, that output
        // stops being taken for the bar — the bar reserves its strip again
        // while the picker still owns the workspace, so the switch behind it
        // is already tiled for the bar.
        let picker = self
            .picker_screen
            .screen()
            .map(|s| s.monitor.as_str())
            .filter(|m| !self.picker_bar_is_in(m));
        for out in &mut self.outs {
            let zone = out_zone(picker, &out.name, zone);
            if out.bar_zone == zone {
                continue;
            }
            if let Some(layer) = &out.bar.layer {
                layer.set_exclusive_zone(zone);
            }
            if let Some(s) = &out.bar.surface {
                s.commit();
            }
            out.bar_zone = zone;
            out.bar.change = Change::Full;
            // The dashboard's own margin makes up what the bar no longer
            // reserves (over_windows / auto-hidden).
            let m = dashboard_margins(zone);
            if let Some(layer) = &out.dashboard.layer {
                layer.set_margin(m.0, m.1, m.2, m.3);
            }
            if let Some(s) = &out.dashboard.surface {
                s.commit();
            }
        }
    }

    /// Step the dashboard's exclusive zone with the slide. Wayland exclusive
    /// zones are integers and Hyprland re-tiles on every commit; changing it
    /// per frame is what makes the tiled windows follow the edge instead of
    /// snapping once at the end.
    pub fn apply_dashboard_zone(&mut self) {
        let open = self.model.panel == Some(Panel::Dashboard);
        let t = self.panel_t.value().clamp(0.0, 1.0);
        // The compositor adds the anchored edge's margin (a floating card's
        // gap to the screen) to the exclusive zone itself, so the zone is the
        // width alone: the windows then sit exactly as far from the card as
        // they do from a flush sidebar.
        let full = self.sidebar_w();
        for (i, out) in self.outs.iter_mut().enumerate() {
            let zone = if open && self.model.panel_out == i {
                (t * full as f32).round() as i32
            } else {
                0
            };
            if out.dashboard_zone == zone {
                continue;
            }
            if let Some(layer) = &out.dashboard.layer {
                layer.set_exclusive_zone(zone);
            }
            if let Some(s) = &out.dashboard.surface {
                // The zone only takes effect on commit; the next present will
                // commit again with the frame.
                s.commit();
            }
            out.dashboard_zone = zone;
        }
    }

    /// The picker's fill has begun bringing its own output's bar back (T30):
    /// from then the bar reserves its strip again, though the picker still
    /// owns the workspace.
    fn picker_bar_is_in(&self, monitor: &str) -> bool {
        self.picker_fill.as_ref().is_some_and(|f| {
            f.seq.bar_shown() && self.outs.get(f.out).is_some_and(|o| o.name == monitor)
        })
    }

    /// The picker no longer owns its monitor: give the workspace back exactly
    /// once, and let the bar in again if it was there before. Every close path
    /// ends up here — Escape, an outside click, `pilo close`, another panel
    /// replacing the picker, or the output going away.
    pub fn leave_picker_screen(&mut self) {
        let Some(restore) = self.picker_screen.release(|r| {
            if let Some(c) = picker_screen::chunk(&r.monitor, &r.calls) {
                compositor::eval(c);
            }
        }) else {
            return;
        };
        // Only the picker's own output had its bar away: it comes back with
        // the usual slide, or not at all if the bar was hidden when the picker
        // opened.
        let bar_hidden = !restore.reveal_bar;
        if let Some(out) = self.outs.iter_mut().find(|o| o.name == restore.monitor) {
            if bar_hidden {
                out.picker_away.set(0.0);
            } else {
                out.picker_away.to(0.0);
            }
            out.bar.change = Change::Full;
        }
        if bar_hidden {
            // The bar was auto-hidden when the picker opened, and opening
            // revealed it: put that back, so every monitor is hidden again as
            // it was. Only a revealed bar is eased back in.
            self.hidden = true;
            self.slide.set(1.0);
            self.flare.set(0.0);
            self.hide_at = None;
        }
        self.apply_zones();
        self.dirty_all();
    }

    /// IPC `pilo bar open`/`bar toggle`: reveal the bar and keep it out.
    pub fn open_bar(&mut self) {
        self.reveal();
        self.bar_held = true;
        self.hide_at = None;
    }

    /// A panel's full-screen overlay covers the bar, and unmapping it under a
    /// still pointer sends the bar no Enter: until the pointer moves, its last
    /// place on the overlay is what says it rests on the bar.
    fn pointer_on_bar(&self) -> bool {
        match self.input.active {
            Some((_, Kind::Bar)) => true,
            Some((i, Kind::Overlay)) => {
                let (x, y) = self.input.pos;
                crate::bar::on_bar(
                    &crate::bar::build(self, i).solid,
                    self.outs[i].screen_h as i32,
                    crate::settings::edge() == crate::config::Edge::Top,
                    x as i32,
                    y as i32,
                )
            }
            _ => false,
        }
    }

    pub fn reveal(&mut self) {
        self.hide_after_panel = false;
        if !self.hidden {
            return;
        }
        self.hidden = false;
        self.slide.set_ease(Ease::OutCubic);
        self.slide.to(0.0);
        self.flare.set_ease(Ease::OutBack);
        self.flare.to(1.0);
        self.hide_at = None;
        self.apply_zones();
        self.dirty_all();
    }

    /// IPC `pilo bar close`/`bar toggle`. The bar and the dashboard are one
    /// unit: if the dashboard is open it closes first and the bar follows once
    /// the sidebar is gone, so the join is never shown without its bar.
    pub fn hide_bar(&mut self) {
        if !crate::settings::auto_hide() {
            return;
        }
        if self.model.panel == Some(Panel::Dashboard) {
            self.close_panel();
            if self.model.panel.is_none() {
                self.hide_bar_now();
            } else {
                self.hide_after_panel = true;
            }
            return;
        }
        self.hide_bar_now();
    }

    fn hide_bar_now(&mut self) {
        self.bar_held = false;
        self.hidden = true;
        self.slide.to(1.0);
        self.flare.to(0.0);
        self.apply_zones();
        self.dirty_all();
    }

    pub fn schedule_hide(&mut self) {
        if !crate::settings::auto_hide()
            || self.model.panel.is_some()
            || self.bar_held
            || self.pointer_on_bar()
        {
            return;
        }
        self.hide_at = Some(
            Instant::now()
                + std::time::Duration::from_millis(crate::settings::auto_hide_delay_ms()),
        );
    }

    // ---------------------------------------------------------- panels --

    pub fn toggle_panel(&mut self, panel: Panel, out_idx: usize, anchor: Option<(f32, f32, f32)>) {
        if panel == Panel::Dashboard
            && self.model.panel == Some(Panel::Dashboard)
            && !self.panel_closing
            && !self.model.dashboard.want_settings
            && self.model.dashboard.mode == crate::model::DashMode::Settings
        {
            // The control dashboard asked for while the settings face shows:
            // switch faces instead of closing.
            self.switch_dash_mode(crate::model::DashMode::Control);
            return;
        }
        if self.model.panel == Some(panel) && !self.panel_closing {
            self.close_panel();
            return;
        }
        if self.model.panel == Some(Panel::Dashboard) && panel != Panel::Dashboard {
            services::bt_scan_stop(&self.services);
        }
        if self.model.panel == Some(Panel::Wallpaper) && panel != Panel::Wallpaper {
            // Another panel replaced the picker without a close fade: its
            // thumbnails are no longer used.
            self.gallery.close();
        }
        if self.model.panel == Some(Panel::Workspaces) && panel != Panel::Workspaces {
            // Another panel replaced the overview: stop capturing at once.
            self.stop_workspaces();
        }
        let reversing = self.panel_closing
            && self.model.panel == Some(panel)
            && self.model.panel_out == out_idx;
        self.model.panel = Some(panel);
        self.model.panel_out = out_idx;
        self.model.panel_anchor = anchor;
        self.panel_closing = false;
        self.hide_after_panel = false;
        if !reversing {
            self.panel_t.set(0.0);
        }
        self.panel_transition()
            .drive(&mut self.panel_t, 1.0, config::motion_scale());
        if panel == Panel::Wallpaper {
            self.panel_t
                .set_duration(config::motion_scale() * config::DUR_GLIDE);
            self.panel_t.set_ease(Ease::OutBack);
        }
        let was_hidden = self.hidden;
        self.hidden = false;
        if panel == Panel::Dashboard {
            // The sidebar is joined to the bar: it must never appear beside a
            // bar that is still sliding in, so the reveal is a snap and the
            // bar's strip is reserved again at once.
            self.slide.set(0.0);
            self.flare.set(1.0);
            if was_hidden {
                self.apply_zones();
                // A snap has no tween to dirty the bars frame by frame.
                for out in &mut self.outs {
                    out.bar.change = Change::Full;
                }
            }
        } else {
            self.slide.to(0.0);
            self.flare.to(1.0);
        }
        self.hide_at = None;
        if let Some(out) = self.outs.get_mut(out_idx) {
            out.anchor = anchor;
            out.overlay.change = Change::Full;
        }
        // The launcher gets immediate keyboard focus; other panels take it on
        // demand (clicking a text field).
        let kb = if matches!(
            panel,
            Panel::Launcher | Panel::Wallpaper | Panel::Workspaces | Panel::Arrange
        ) {
            KeyboardInteractivity::Exclusive
        } else {
            KeyboardInteractivity::OnDemand
        };
        for (i, out) in self.outs.iter().enumerate() {
            if let Some(layer) = &out.overlay.layer {
                layer.set_keyboard_interactivity(if i == out_idx {
                    kb
                } else {
                    KeyboardInteractivity::None
                });
            }
            if panel == Panel::Dashboard {
                if let Some(layer) = &out.dashboard.layer {
                    layer.set_keyboard_interactivity(if i == out_idx {
                        KeyboardInteractivity::OnDemand
                    } else {
                        KeyboardInteractivity::None
                    });
                }
            }
            if let Some(s) = &out.overlay.surface {
                s.commit();
            }
        }
        if panel == Panel::Launcher {
            // Apps can be installed while the bar runs, so read the desktop
            // entries again each time the launcher opens.
            self.reload_apps();
            self.model.launcher_query.clear();
            self.model.power_confirm = None;
            self.model.launcher_files.clear();
            self.reset_launcher(crate::model::LauncherView::Home);
        }
        if panel == Panel::Windows && self.model.win_groups.is_empty() {
            self.model.win_groups = self
                .model
                .task_groups()
                .into_iter()
                .map(|g| g.key)
                .collect();
        }
        if panel == Panel::Dashboard {
            let settings = std::mem::take(&mut self.model.dashboard.want_settings);
            self.model.dashboard.mode = if settings {
                crate::model::DashMode::Settings
            } else {
                crate::model::DashMode::Control
            };
            if settings {
                self.reset_settings_side();
            }
            self.apply_dashboard_edge();
        }
        if panel == Panel::Dashboard {
            // Start the history at the newest entry and read the brightness
            // of the monitor this sidebar was invoked from.
            self.model.dashboard.history_scroll = 0;
            self.model.dashboard.history_open = None;
            self.model.dashboard.fixed_scroll.set(0);
            self.model.dashboard.wifi_scroll = 0;
            self.model.dashboard.bt_pair_scroll = 0;
            self.model.dashboard.bt_near_scroll = 0;
            self.model.dashboard.wifi_edit = None;
            self.model.dashboard.wifi_pass.clear();
            self.model.dashboard.wifi_since = None;
            // It opens on its root page, with nothing left open from before.
            self.dash_reset();
            // The quick controls' snapshot is read at startup only: read it
            // again now that the sidebar is open.
            services::quick::refresh();
            self.dash_slider[0].set((self.model.brightness.percent as f32 / 100.0).clamp(0.0, 1.0));
            self.dash_slider[1].set(self.model.audio.volume.clamp(0.0, 1.0));
            self.dash_slider[2].set(self.model.audio.mic_volume.clamp(0.0, 1.0));
            let connector = self
                .outs
                .get(out_idx)
                .map(|o| o.name.clone())
                .unwrap_or_default();
            let outputs = self.output_names();
            services::brightness_refresh(&self.services, &connector, outputs);
        }
        self.apply_dashboard_zone();
        self.dirty_all();
    }

    fn output_names(&self) -> Vec<String> {
        self.outs
            .iter()
            .filter(|o| o.connected)
            .map(|o| o.name.clone())
            .collect()
    }

    pub fn close_panel(&mut self) {
        if self.model.panel.is_none() {
            return;
        }
        self.ws_drag = None;
        // A close during the fill's sequence cancels it: the picker goes now
        // and the committed wallpaper lands when it lands (no grow, no bar
        // reveal) — the same instant close any other path gets.
        if let Some(fill) = self.picker_fill.as_ref() {
            let out = fill.out;
            self.finish_picker_fill(out, false);
            return;
        }
        // The picker keeps its monitor until the fade is over: the takeover
        // is released where `panel` becomes `None` (the frame loop's
        // completion), so a toggle that lands mid-fade reopens the picker
        // instead of handing the screen back and taking it again. Every other
        // way the picker stops being the panel (another panel replacing it,
        // motion off, the output unplugging) is covered by the frame loop's
        // own check.
        self.model.power_confirm = None;
        if self.model.panel == Some(Panel::Dashboard) {
            services::bt_scan_stop(&self.services);
            self.model.dashboard.wifi_edit = None;
            self.model.dashboard.wifi_pass.clear();
            self.model.dashboard.wifi_since = None;
            self.model.dashboard.power_menu = false;
            self.model.dashboard.name_edit = None;
        }
        // The picker keeps its thumbnails through the close fade: the cards
        // fade and scale out with the chrome (and a toggle mid-fade reopens
        // them without a reload or a flash). They are dropped when the fade
        // completes, or at once on an instant close below.
        if !config::motion_on() {
            self.close_panel_now();
            return;
        }
        // A choice made on the way in is already the wallpaper: close onto it
        // at once, as during the apply.
        if self.picker_open_replaced() {
            self.close_panel_now();
            return;
        }
        self.panel_closing = true;
        match self.picker_open.as_mut() {
            // Closed on the way in: the opening runs backwards from here.
            Some(open) if !open.arrived() => open.reverse(),
            _ => {
                self.picker_open = None;
                self.panel_transition()
                    .drive(&mut self.panel_t, 0.0, config::motion_scale());
                if self.model.panel == Some(Panel::Wallpaper) {
                    self.panel_t
                        .set_duration(config::motion_scale() * config::DUR_GLIDE);
                }
            }
        }
        for out in &mut self.outs {
            out.overlay.change = Change::Full;
            if out.dashboard.conf.is_some() {
                out.dashboard.change = Change::Full;
            }
            if let Some(layer) = &out.overlay.layer {
                layer.set_keyboard_interactivity(KeyboardInteractivity::None);
            }
            if let Some(layer) = &out.dashboard.layer {
                layer.set_keyboard_interactivity(KeyboardInteractivity::None);
            }
            if let Some(s) = &out.overlay.surface {
                s.commit();
            }
        }
        self.schedule_hide();
        self.dirty_all();
    }

    /// The panel goes away in this frame, with no close fade: motion off, and
    /// the end of the picker's fill, where the card has already become the
    /// wallpaper and must not be faded out over the old one.
    pub(crate) fn close_panel_now(&mut self) {
        let was_workspaces = self.model.panel == Some(Panel::Workspaces);
        self.ws_drag = None;
        self.model.panel = None;
        self.panel_closing = false;
        if was_workspaces {
            self.stop_workspaces();
        }
        // A fill freezes the panel tween at the entrance value it captured;
        // the panel is gone now, so settle it instead of leaving it active.
        self.panel_t.set(1.0);
        self.picker_open = None;
        self.gallery.close();
        self.apply_dashboard_zone();
        self.dirty_all();
        if self.hide_after_panel {
            self.hide_after_panel = false;
            self.hide_bar_now();
        }
        self.schedule_hide();
    }

    pub fn panel_rect(&self, out_idx: usize, w: u32, h: u32) -> (u32, u32) {
        let Some(out) = self.outs.get(out_idx) else {
            return (8, 8);
        };
        let sw = out.screen_w.max(w + 16);
        let sh = out.screen_h.max(h + 16);
        let anchor = self.model.panel_anchor.map(|(cx, _, _)| cx);
        let x = panel_x(anchor, sw, w);
        // The panel overlay spans the whole screen, so clear the bar's strip
        // (QML's popup overlay starts below the bar and adds 6px inside it).
        let y = if crate::settings::edge() == Edge::Top {
            config::BAR_H + 6
        } else {
            sh.saturating_sub(h + config::BAR_H + 6)
        };
        (x, y)
    }

    /// Re-reads the desktop entries so an app installed while the bar runs
    /// (a Flatpak install, an editor writing a .desktop file) shows up the
    /// next time the launcher opens instead of only after a restart.
    pub fn reload_apps(&mut self) {
        self.launcher = crate::bar::launcher_data::LauncherData::load();
        self.model.apps = self.launcher.apps.clone();
        self.refresh_launcher_icons();
    }

    /// Rebuild the launcher's list from the query and view, keeping the
    /// selected entry when it is still there.
    pub fn refresh_launcher_results(&mut self) {
        use crate::model::LauncherView;
        let typed = !self.model.launcher_query.is_empty();
        self.model.launcher_view = match self.model.launcher_view {
            _ if typed => LauncherView::Results,
            LauncherView::AllApps => LauncherView::AllApps,
            _ => LauncherView::Home,
        };
        let windows = self.model.app_windows();
        let (items, sections) = crate::bar::launcher_data::Listing {
            apps: &self.model.apps,
            query: &self.model.launcher_query,
            view: self.model.launcher_view,
            files: &self.model.launcher_files,
            files_wanted: self.files_wanted(),
            sort: crate::settings::launcher_sort(),
            usage: &crate::settings::usage(),
            pinned: &crate::settings::pinned(),
            running: &|app| windows.contains_key(&app),
        }
        .build();
        let chosen = self.model.launcher_results.get(self.model.launcher_sel);
        let sel = crate::bar::launcher_data::reselect(&items, chosen);
        let kept = items
            .get(sel)
            .zip(chosen)
            .is_some_and(|(a, b)| crate::bar::launcher_data::same_entry(a, b));
        if !kept {
            self.model.launcher_action = None;
        }
        self.model.launcher_sel = sel;
        self.model.launcher_results = items;
        self.model.launcher_sections = sections;
    }

    /// Start a view from its top: the old selection is not carried over.
    pub fn reset_launcher(&mut self, view: crate::model::LauncherView) {
        self.input.forget_launcher_entries();
        self.model.launcher_view = view;
        self.model.launcher_results.clear();
        self.model.launcher_sel = 0;
        self.model.launcher_action = None;
        self.refresh_launcher_results();
    }

    fn files_wanted(&self) -> bool {
        crate::settings::file_search() && self.model.launcher_query.chars().count() >= 2
    }

    pub fn refresh_launcher_icons(&mut self) {
        let mut names: Vec<String> = Vec::new();
        for c in &self.model.comp.clients {
            names.push(c.class.clone());
        }
        for a in &self.model.apps {
            names.push(a.icon.clone());
            names.push(a.name.clone());
        }
        self.icons
            .prefetch(&names, crate::panels::launcher::ROW_ICON_PX);
    }

    pub fn on_tick(&mut self, clock: String, date: String) {
        if self.model.clock != clock || self.model.date != date {
            self.model.clock = clock;
            self.model.date = date;
            self.dirty_all();
        }
    }

    pub fn handle_ipc(&mut self, cmd: &str) -> String {
        control::handle(self, cmd)
    }

    pub fn identify_active(&self) -> bool {
        self.identify_until.is_some_and(|t| Instant::now() < t)
    }

    pub fn identify_displays(&mut self) {
        self.identify_until = Some(Instant::now() + std::time::Duration::from_secs(5));
        self.dirty_all();
    }

    pub fn settings_open(&self) -> bool {
        self.settings_win.as_ref().is_some_and(|w| w.open)
    }

    pub fn open_settings(&mut self) {
        let (Some(qh), Some(comp), Some(xdg)) =
            (self.qh.clone(), self.comp.clone(), self.xdg.clone())
        else {
            return;
        };
        if self.settings_win.is_none() {
            self.settings_win = Some(crate::settings_window::SettingsWindow::create(
                &comp, &xdg, &qh,
            ));
        }
        if let Some(w) = self.settings_win.as_mut() {
            w.show();
        }
        self.dirty_all();
    }

    /// Open the Settings window on a page (the dashboard's brightness row).
    pub fn open_settings_page(&mut self, page: crate::settings_groups::Page) {
        let (Some(qh), Some(comp), Some(xdg)) =
            (self.qh.clone(), self.comp.clone(), self.xdg.clone())
        else {
            return;
        };
        if self.settings_win.is_none() {
            self.settings_win = Some(crate::settings_window::SettingsWindow::create(
                &comp, &xdg, &qh,
            ));
        }
        if let Some(w) = self.settings_win.as_mut() {
            w.show_page(page);
        }
        self.dirty_all();
    }

    /// Open the window on its reset confirmation.
    pub fn open_settings_reset(&mut self) {
        self.open_settings_page(crate::settings_groups::Page::Files);
        if let Some(w) = self.settings_win.as_mut() {
            w.confirm_reset = true;
        }
        self.dirty_all();
    }

    pub fn close_settings(&mut self) {
        if let Some(w) = self.settings_win.as_mut() {
            w.close();
        }
        self.input.settings = false;
        self.keyboard_surface = None;
        self.dirty_all();
    }

    /// Apply a settings edit: reveal the bar if auto-hide was turned off,
    /// reserve space again, optionally rebuild the bar for a new edge.
    pub fn on_settings_changed(&mut self, edge_changed: bool, qh: &QueueHandle<Self>) {
        if !crate::settings::auto_hide() {
            self.bar_held = false;
            self.hidden = false;
            self.slide.to(0.0);
            self.flare.to(1.0);
            self.hide_at = None;
        }
        if edge_changed {
            self.recreate_bars(qh);
        }
        // The edge or the chrome decides how the sidebar sits against the bar.
        self.apply_dashboard_edge();
        self.apply_zones();
        self.apply_motion();
        self.dirty_all();
        if let Some(w) = self.settings_win.as_mut() {
            w.surf.change = Change::Full;
        }
        let clock = crate::model::clock_string(false, crate::settings::clock_24h());
        let date = crate::model::date_string(crate::settings::clock_short_day());
        self.on_tick(clock, date);
        if self.model.panel == Some(Panel::Launcher) {
            self.request_file_search();
            self.refresh_launcher_results();
        }
    }

    /// The open sidebar's width: the settings face is wider than the
    /// dashboard, and neither may exceed the narrowest screen.
    pub fn sidebar_w(&self) -> u32 {
        let want = if self.model.dashboard.mode == crate::model::DashMode::Settings {
            config::SETTINGS_W
        } else {
            config::DASH_W
        };
        let narrow = self
            .outs
            .iter()
            .filter(|o| o.connected && o.screen_w > 0)
            .map(|o| o.screen_w)
            .min()
            .unwrap_or(want);
        want.min(narrow.saturating_sub(2 * config::SIDEBAR_GAP).max(240))
    }

    /// Re-seat the sidebar against the bar: width, margins (after an edge,
    /// chrome or face change).
    pub fn apply_dashboard_edge(&mut self) {
        let m = dashboard_margins(self.bar_zone());
        let w = self.sidebar_w();
        for out in &mut self.outs {
            if let Some(layer) = &out.dashboard.layer {
                layer.set_size(w, 0);
                layer.set_margin(m.0, m.1, m.2, m.3);
            }
            if let Some(s) = &out.dashboard.surface {
                s.commit();
            }
        }
    }

    fn panel_transition(&self) -> Transition {
        if self.model.panel == Some(Panel::Dashboard) {
            Transition::Sidebar
        } else {
            Transition::Panel
        }
    }

    pub fn apply_motion(&mut self) {
        let s = config::motion_scale();
        self.slide.set_duration(config::DUR_SLIDE * s);
        self.flare.set_duration(config::DUR_REVEAL * s);
        let dur = if self.model.panel == Some(Panel::Wallpaper) {
            config::DUR_GLIDE * s
        } else {
            self.panel_transition().duration(s)
        };
        self.panel_t.set_duration(dur);
    }

    /// Recreate the bar layer surfaces, e.g. after the docked edge changes.
    pub fn recreate_bars(&mut self, qh: &QueueHandle<Self>) {
        let (Some(comp), Some(shell)) = (self.comp.clone(), self.layer_shell.clone()) else {
            return;
        };
        let top = crate::settings::edge() == Edge::Top;
        let zone = if crate::settings::over_windows() {
            -1
        } else {
            config::BAR_H as i32
        };
        for (i, out) in self.outs.iter_mut().enumerate() {
            if !out.connected {
                continue;
            }
            if let Some(l) = &out.bar.layer {
                l.destroy();
            }
            if let Some(s) = &out.bar.surface {
                s.destroy();
            }
            out.bar = Surf::default();
            out.bar_zone = -1;
            let Some(output) = out.output.as_ref() else {
                continue;
            };
            out.bar = make_layer(
                &comp,
                &shell,
                output,
                qh,
                sid(i, Kind::Bar),
                Kind::Bar,
                Layer::Top,
                "pilo-bar",
                0,
                config::BAR_H,
                if top { Anchor::Top } else { Anchor::Bottom } | Anchor::Left | Anchor::Right,
                zone,
                KeyboardInteractivity::None,
                (0, 0, 0, 0),
            );
            out.bar_zone = zone;
            if let Some(s) = &out.bar.surface {
                s.commit();
            }
        }
    }

    pub fn focused_output(&self) -> usize {
        if let Some((idx, _)) = self.input.active {
            return idx;
        }
        let focused = self.model.comp.focused_monitor.clone();
        if let Some(name) = focused {
            if let Some(i) = self.outs.iter().position(|o| o.connected && o.name == name) {
                return i;
            }
        }
        self.outs
            .iter()
            .position(|o| {
                o.connected
                    && o.name
                        == self
                            .model
                            .comp
                            .monitors
                            .iter()
                            .find(|m| m.focused)
                            .map(|m| m.name.clone())
                            .unwrap_or_default()
            })
            .or_else(|| self.outs.iter().position(|o| o.connected))
            .unwrap_or(0)
    }
}

/// The x of a `w`-wide panel card centred on the bar icon at `anchor`
/// (output-local px), kept 8 px inside an `sw`-wide output. An icon near
/// either edge clamps the card instead of letting it hang off the output.
pub(crate) fn panel_x(anchor: Option<f32>, sw: u32, w: u32) -> u32 {
    let x = match anchor {
        Some(cx) => (cx - w as f32 / 2.0).round() as i32,
        None => (sw as i32 - w as i32) / 2,
    };
    x.clamp(8, (sw as i32 - w as i32 - 8).max(8)) as u32
}

/// The exclusive zone one output takes: the picker's own output reserves
/// nothing while it owns the screen (the picker is the whole surface and
/// covers the bar), every other monitor keeps the bar's zone.
fn out_zone(picker: Option<&str>, out: &str, bar_zone: i32) -> i32 {
    match picker {
        Some(monitor) if monitor == out => -1,
        _ => bar_zone,
    }
}

/// The sidebar's margins (top, right, bottom, left). Joined to a flush bar it
/// starts exactly at `BAR_H` (top edge) or ends there (bottom edge), with no
/// gap and no overlap. The compositor already offsets a top/bottom-anchored
/// layer surface by the bar's exclusive zone, so the margin only makes up the
/// difference when the bar reserves nothing (`over_windows`, auto-hidden).
/// Next to a floating bar (centred or islands chrome) it is a card with a
/// gap from the screen edge and from the bar. Margins are surface-local
/// (logical) pixels; the zone is logical too.
fn dashboard_margins(zone: i32) -> (i32, i32, i32, i32) {
    let m = (config::BAR_H as i32 - zone.max(0)).max(0);
    let g = if sidebar_floating() {
        config::SIDEBAR_GAP as i32
    } else {
        0
    };
    match crate::settings::edge() {
        Edge::Top => (m + g, g, g, 0),
        Edge::Bottom => (g, g, m + g, 0),
    }
}

/// Whether the sidebar is a separate floating card: any bar that is not the
/// flush full-width block.
pub fn sidebar_floating() -> bool {
    crate::settings::chrome() != config::Chrome::Flush
}

#[allow(clippy::too_many_arguments)]
fn make_layer(
    comp: &WlCompositor,
    shell: &ZwlrLayerShellV1,
    output: &WlOutput,
    qh: &QueueHandle<AppState>,
    id: u32,
    _kind: Kind,
    layer: Layer,
    namespace: &str,
    w: u32,
    h: u32,
    anchor: Anchor,
    zone: i32,
    kb: KeyboardInteractivity,
    margins: (i32, i32, i32, i32),
) -> Surf {
    let surface = comp.create_surface(qh, id);
    let ls = shell.get_layer_surface(&surface, Some(output), layer, namespace.to_string(), qh, id);
    ls.set_anchor(anchor);
    ls.set_size(w, h);
    ls.set_exclusive_zone(zone);
    ls.set_keyboard_interactivity(kb);
    ls.set_margin(margins.0, margins.1, margins.2, margins.3);
    // No buffer yet: the commit asks for a Configure.
    surface.commit();
    Surf {
        surface: Some(surface),
        layer: Some(ls),
        scale: 1.0,
        awaiting_conf: true,
        ..Surf::default()
    }
}

/// The list of surfaces that should be visible right now.
pub fn overlay_wanted(app: &AppState, idx: usize) -> bool {
    app.model.panel.is_some() && app.model.panel_out == idx
}

/// The dashboard has its own right-edge layer surface, not the overlay.
pub fn dashboard_wanted(app: &AppState, idx: usize) -> bool {
    app.model.panel == Some(Panel::Dashboard) && app.model.panel_out == idx
}

pub fn toasts_wanted(app: &AppState, idx: usize) -> bool {
    !app.model.toasts.is_empty() && app.toast_out == idx
}

#[allow(dead_code)]
fn _unused(_: &WlSurface) {}

#[cfg(test)]
mod panel_placement_tests {
    use super::{out_zone, panel_x};

    #[test]
    fn the_picker_takes_only_its_own_outputs_bar_zone() {
        // The picker covers its output edge to edge, so that one bar reserves
        // nothing; every other monitor keeps the bar it had.
        assert_eq!(out_zone(Some("DP-1"), "DP-1", 32), -1);
        assert_eq!(out_zone(Some("DP-1"), "HDMI-A-1", 32), 32);
        assert_eq!(
            out_zone(Some("DP-1"), "HDMI-A-1", -1),
            -1,
            "an already auto-hidden bar stays hidden"
        );
        assert_eq!(out_zone(None, "DP-1", 32), 32, "no picker, every bar stays");
    }

    #[test]
    fn the_panel_card_never_leaves_the_output_sideways() {
        // The leftmost taskbar icon: the card would start at -110 unclamped.
        assert_eq!(panel_x(Some(50.0), 2560, 320), 8);
        // The rightmost one: it would end past the edge unclamped.
        assert_eq!(panel_x(Some(2540.0), 2560, 320), 2232);
        // Centred on a middle icon, and the unanchored case.
        assert_eq!(panel_x(Some(1280.0), 2560, 320), 1120);
        assert_eq!(panel_x(None, 2560, 320), 1120);
        // Even an output narrower than the card gets the 8 px left margin.
        assert_eq!(panel_x(Some(100.0), 300, 320), 8);
    }
}
