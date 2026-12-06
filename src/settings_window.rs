//! The native Pilo settings window: a normal xdg-shell toplevel with its own
//! scene, rendered by the same CPU renderer. It edits the live `settings`
//! store; every change is applied to the bar/panels immediately.

use std::process::Command;
use std::time::{Duration, Instant};

use wayland_client::protocol::wl_compositor::WlCompositor;
use wayland_client::protocol::wl_shm::WlShm;
use wayland_client::protocol::wl_surface::WlSurface;
use wayland_client::QueueHandle;
use wayland_protocols::xdg::shell::client::xdg_surface::XdgSurface;
use wayland_protocols::xdg::shell::client::xdg_toplevel::XdgToplevel;
use wayland_protocols::xdg::shell::client::xdg_wm_base::XdgWmBase;

use crate::app::surface::Surf;
use crate::app::AppState;
use crate::app::Change;
use crate::config::{self, alpha, glyph, scheme, Widget};
use crate::services::compositor::Monitor;
use crate::settings::{self, Section};
use crate::ui::render::fb::Rect;
use crate::ui::render::font::{Family, FontSet};
use crate::ui::scene::{self, HAlign, Node, TextNode, VAlign};

/// Surface id used for buffers/frame callbacks of the settings toplevel.
pub const SID: u32 = 0xFFFF_FF00;

const SIDEBAR: u32 = 224;
const ROW_H: u32 = 46;
/// Rows of the Layout page: y of the first one, its height and the pitch.
const WIDGET_ROWS_Y: u32 = 86;
const WIDGET_ROW_H: u32 = 24;
const WIDGET_ROW_STRIDE: u32 = 26;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToggleKey {
    AttachEdges,
    AutoHide,
    OverWindows,
    Clock24,
    ShortDay,
    WeekNumbers,
    Holidays,
    HolidayFooter,
    FileSearch,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SliderKey {
    Opacity,
    Rounding,
    AutoHideDelay,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Category(usize),
    Chrome(usize),
    Shape(usize),
    Edge(usize),
    Motion(usize),
    Theme(usize),
    Toggle(ToggleKey),
    LauncherSort(usize),
    ClockShow(usize),
    WeekStart(usize),
    Slider(SliderKey),
    AddWidget(Section, Widget),
    RemoveWidget(Section, Widget),
    MoveWidget(Section, Widget, i32),
    /// The body of a Layout row: press and drag it to reorder.
    DragWidget(Section, Widget),
    PowerProfile(usize),
    DisplayToggle(usize),
    DisplayResolution(usize),
    DisplayScale(usize),
    DisplayReset(usize),
    DisplayDrag(usize),
    Identify,
    OpenSettings,
    OpenSettingsFolder,
    Backup,
    Restore,
    ResetPrompt,
    ResetConfirm,
    ResetCancel,
    SearchFocus,
    GoTo(usize),
    Close,
}

const CATEGORIES: [(&str, &str); 10] = [
    ("Bar", glyph::LAYOUT),
    ("Theming", glyph::THEME),
    ("Clock / Calendar", glyph::CALENDAR),
    ("Motion", glyph::BOLT),
    ("Layout", glyph::APPS),
    ("Launcher", glyph::SEARCH),
    ("System", glyph::BOLT),
    ("Displays", glyph::MONITOR),
    ("Advanced", glyph::SETTINGS),
    ("About", glyph::SETTINGS),
];

pub struct SettingsWindow {
    pub surf: Surf,
    pub xdg: XdgSurface,
    pub toplevel: XdgToplevel,
    pub open: bool,
    pub pending: Option<(u32, u32)>,
    pub size: (u32, u32),
    pub category: usize,
    pub power_profile: String,
    pub power_performance: bool,
    pub confirm_reset: bool,
    pub notice: String,
    pub search: String,
    pub search_focus: bool,
    pub hover: Option<Action>,
    pub hits: Vec<(Rect, Action)>,
    pressed: Option<(Action, Rect)>,
    drag: Option<(SliderKey, Rect)>,
    display_drag: Option<DisplayDrag>,
    layout_drag: Option<LayoutDrag>,
}

#[derive(Clone, Copy)]
struct CanvasMap {
    area: Rect,
    ox: f32,
    oy: f32,
    scale: f32,
}

impl CanvasMap {
    fn rect(self, x: f32, y: f32, w: f32, h: f32) -> Rect {
        let x0 = self.ox + x * self.scale;
        let y0 = self.oy + y * self.scale;
        let x1 = self.ox + (x + w) * self.scale;
        let y1 = self.oy + (y + h) * self.scale;
        Rect::new(
            x0.round() as u32,
            y0.round() as u32,
            (x1 - x0).round().max(1.0) as u32,
            (y1 - y0).round().max(1.0) as u32,
        )
    }
}

struct DisplayDrag {
    idx: usize,
    start_pointer: (f32, f32),
    start_pos: (i32, i32),
    pos: (i32, i32),
    /// The canvas transform when the drag began; the pointer keeps mapping
    /// through this even if the view zooms out to show monitors making room.
    map: CanvasMap,
    /// Every enabled monitor's position at the start, used to restore them
    /// after a held monitor moves away.
    base: Vec<(usize, (i32, i32))>,
    /// The positions actually drawn, eased toward the current targets.
    shown: Vec<(usize, (f32, f32))>,
    /// When and where the pointer started resting on another display.
    held: Option<(Instant, (i32, i32))>,
    /// Positions that make room for this monitor; empty when nothing is held.
    push: Vec<(usize, (i32, i32))>,
    anim_at: Instant,
}

impl DisplayDrag {
    fn target(&self, i: usize) -> (i32, i32) {
        if i == self.idx {
            return self.pos;
        }
        if let Some((_, p)) = self.push.iter().find(|(oi, _)| *oi == i) {
            return *p;
        }
        if let Some((_, p)) = self.base.iter().find(|(oi, _)| *oi == i) {
            return *p;
        }
        (0, 0)
    }

    fn shown_position(&self, i: usize) -> (f32, f32) {
        if i == self.idx {
            return (self.pos.0 as f32, self.pos.1 as f32);
        }
        self.shown
            .iter()
            .find(|(si, _)| *si == i)
            .map(|(_, p)| *p)
            .unwrap_or((0.0, 0.0))
    }
}

/// A widget row held by the pointer on the Layout page. The drag only starts
/// moving once the pointer has travelled a few pixels, so a plain click on the
/// row body does nothing.
struct LayoutDrag {
    section: Section,
    widget: Widget,
    start: (f32, f32),
    /// The pointer position, used for the floating row.
    pos: (f32, f32),
    /// Absolute index the row would land on if dropped now.
    target: usize,
    moved: bool,
}

impl SettingsWindow {
    pub fn create(comp: &WlCompositor, xdg: &XdgWmBase, qh: &QueueHandle<AppState>) -> Self {
        let surface: WlSurface = comp.create_surface(qh, SID);
        let xs = xdg.get_xdg_surface(&surface, qh, ());
        let top = xs.get_toplevel(qh, ());
        top.set_title("Pilo Settings".into());
        top.set_app_id("pilo-settings".into());
        top.set_min_size(900, 620);
        // Ask for the first Configure; no buffer until `show`.
        surface.commit();
        let mut surf = Surf::default();
        surf.surface = Some(surface);
        surf.scale = 1.0;
        surf.awaiting_conf = true;
        Self {
            surf,
            xdg: xs,
            toplevel: top,
            open: false,
            pending: None,
            size: (960, 660),
            category: 0,
            power_profile: String::new(),
            power_performance: false,
            confirm_reset: false,
            notice: String::new(),
            search: String::new(),
            search_focus: false,
            hover: None,
            hits: Vec::new(),
            pressed: None,
            drag: None,
            display_drag: None,
            layout_drag: None,
        }
    }

    pub fn drag_state(&self) -> Option<(usize, (i32, i32))> {
        self.display_drag.as_ref().map(|d| (d.idx, d.pos))
    }

    pub fn show(&mut self) {
        self.open = true;
        self.search.clear();
        self.search_focus = false;
        if self.power_profile.is_empty() {
            self.refresh_power();
        }
        self.surf.unmapped = false;
        if self.surf.conf_px.is_none() {
            if let Some(s) = &self.surf.surface {
                s.commit();
            }
            self.surf.change = Change::Nothing;
        } else {
            self.surf.change = Change::Full;
        }
    }

    pub fn close(&mut self) {
        self.open = false;
        self.pressed = None;
        self.drag = None;
        self.layout_drag = None;
        self.hover = None;
        self.surf.unmap();
    }

    pub fn configure(&mut self, w: u32, h: u32) {
        let (w, h) = if w == 0 || h == 0 {
            self.pending.unwrap_or((960, 660))
        } else {
            (w, h)
        };
        self.size = (w, h);
        self.xdg.set_window_geometry(0, 0, w as i32, h as i32);
        self.surf.resized(w, h);
        if !self.open {
            self.surf.change = Change::Nothing;
        }
    }

    pub fn render(
        &mut self,
        app: &AppState,
        shm: &WlShm,
        comp: &WlCompositor,
        qh: &QueueHandle<AppState>,
    ) {
        if !self.open {
            return;
        }
        if self.surf.conf_px.is_none() {
            if let Some(s) = &self.surf.surface {
                s.commit();
            }
            self.surf.change = Change::Nothing;
            return;
        }
        if !self.surf.ready() {
            return;
        }
        self.animate_canvas(app);
        let (items, hits) = self.view(app);
        let changed = if self.surf.prev_items.is_empty() {
            None
        } else {
            scene::damage(&self.surf.prev_items, &items, &app.fonts)
        };
        let (w, h) = self.size;
        let committed = self.surf.present(
            shm,
            comp,
            qh,
            SID,
            vec![[0, 0, w as i32, h as i32]],
            changed,
            |buf, clip| {
                let mut clipped = buf.clipped(clip);
                scene::CpuRenderer::new(&app.fonts).render(&items, &mut clipped);
            },
        );
        if committed {
            self.hits = hits;
            self.surf.prev_items = items;
        }
        // A drag keeps the canvas ticking: the dwell timer and the monitors
        // easing apart both need frames even while the pointer is still.
        if self.display_drag.is_some() {
            self.surf.change = Change::Full;
        }
    }

    fn hit_at(&self, x: f32, y: f32) -> Option<(Rect, Action)> {
        self.hits
            .iter()
            .rev()
            .find(|(r, _)| {
                x >= r.x as f32 && x < r.right() as f32 && y >= r.y as f32 && y < r.bottom() as f32
            })
            .copied()
    }

    pub fn on_enter(&mut self, app: &mut AppState, x: f32, y: f32) {
        self.on_motion(app, x, y);
    }

    pub fn on_leave(&mut self) {
        // A pointer leave also ends the settings input (see Input::on_leave),
        // so an unfinished row drag must not survive it.
        let dropped = self.layout_drag.take().is_some_and(|d| d.moved);
        if self.hover.is_some() || dropped {
            self.hover = None;
            self.surf.change = Change::Full;
        }
    }

    pub fn on_motion(&mut self, app: &mut AppState, x: f32, y: f32) {
        if self.display_drag.is_some() {
            self.drag_display_motion(app, x, y);
            return;
        }
        if let Some(mut d) = self.layout_drag.take() {
            d.pos = (x, y);
            if !d.moved {
                let dx = x - d.start.0;
                let dy = y - d.start.1;
                if dx * dx + dy * dy >= 9.0 {
                    d.moved = true;
                }
            }
            if d.moved {
                d.target = layout_target_at(y, settings::layout(d.section).len());
            }
            self.layout_drag = Some(d);
            self.surf.change = Change::Full;
            return;
        }
        if let Some((key, rect)) = self.drag {
            self.apply_slider(app, key, rect, x);
            return;
        }
        let h = self.hit_at(x, y).map(|(_, a)| a);
        if h != self.hover {
            self.hover = h;
            self.surf.change = Change::Full;
        }
    }

    pub fn on_press(&mut self, app: &mut AppState, x: f32, y: f32, button: u32) {
        if button != 0x110 {
            return;
        }
        let Some((rect, action)) = self.hit_at(x, y) else {
            return;
        };
        if let Action::DisplayDrag(i) = action {
            self.start_display_drag(app, i, x, y);
            return;
        }
        if let Action::DragWidget(section, widget) = action {
            let target = settings::layout(section)
                .iter()
                .position(|w| *w == widget)
                .unwrap_or(0);
            self.layout_drag = Some(LayoutDrag {
                section,
                widget,
                start: (x, y),
                pos: (x, y),
                target,
                moved: false,
            });
            return;
        }
        if let Action::Slider(key) = action {
            self.drag = Some((key, rect));
            self.apply_slider(app, key, rect, x);
        } else {
            self.pressed = Some((action, rect));
        }
    }

    pub fn on_release(&mut self, app: &mut AppState, _x: f32, _y: f32, _button: u32) {
        if self.display_drag.is_some() {
            self.finish_display_drag(app);
            return;
        }
        if let Some(d) = self.layout_drag.take() {
            if d.moved {
                settings::move_widget_to(d.section, d.widget, d.target);
                if let Some(qh) = app.qh.clone() {
                    app.on_settings_changed(false, &qh);
                }
            }
            self.surf.change = Change::Full;
            return;
        }
        if let Some((_, rect)) = self.drag {
            settings::save_now();
            self.drag = None;
            let _ = rect;
            if let Some(qh) = app.qh.clone() {
                app.on_settings_changed(false, &qh);
            }
            return;
        }
        let Some((action, _)) = self.pressed.take() else {
            return;
        };
        self.activate(app, action);
    }

    pub fn on_key(&mut self, app: &mut AppState, key: crate::app::input::Key) {
        use crate::app::input::Key;
        if self.search_focus {
            match key {
                Key::Text(t) => {
                    if self.search.chars().count() < 48 {
                        self.search.push_str(&t);
                    }
                }
                Key::Backspace => {
                    self.search.pop();
                }
                Key::BackWord => {
                    while self.search.ends_with(' ') {
                        self.search.pop();
                    }
                    while let Some(c) = self.search.chars().last() {
                        if c.is_whitespace() {
                            break;
                        }
                        self.search.pop();
                    }
                }
                Key::BackAll => self.search.clear(),
                Key::Escape => {
                    self.search.clear();
                    self.search_focus = false;
                }
                Key::Enter => {
                    if let Some((_, cat)) = search_results(&self.search).first().copied() {
                        self.activate(app, Action::GoTo(cat));
                        return;
                    }
                }
                _ => {}
            }
            self.surf.change = Change::Full;
            return;
        }
        if key == Key::Escape {
            self.close();
            app.input.settings = false;
            app.keyboard_surface = None;
            app.dirty_all();
        }
    }

    fn start_display_drag(&mut self, app: &AppState, i: usize, x: f32, y: f32) {
        let Some(m) = app.model.comp.monitors.get(i) else {
            return;
        };
        if m.disabled {
            return;
        }
        let right = self.size.0.saturating_sub(24);
        let Some(map) = canvas_map(app, SIDEBAR + 24, right) else {
            return;
        };
        let base = enabled_positions(app);
        let shown = base
            .iter()
            .map(|(i, (x, y))| (*i, (*x as f32, *y as f32)))
            .collect();
        self.display_drag = Some(DisplayDrag {
            idx: i,
            start_pointer: (x, y),
            start_pos: (m.x, m.y),
            pos: (m.x, m.y),
            map,
            base,
            shown,
            held: None,
            push: Vec::new(),
            anim_at: Instant::now(),
        });
        self.surf.change = Change::Full;
    }

    fn drag_display_motion(&mut self, app: &AppState, x: f32, y: f32) {
        let Some(mut d) = self.display_drag.take() else {
            return;
        };
        let Some(m) = app.model.comp.monitors.get(d.idx) else {
            return;
        };
        let w = (m.w as f32 / m.scale.max(0.1)).max(1.0);
        let h = (m.h as f32 / m.scale.max(0.1)).max(1.0);
        let raw_x = d.start_pos.0 as f32 + (x - d.start_pointer.0) / d.map.scale;
        let raw_y = d.start_pos.1 as f32 + (y - d.start_pointer.1) / d.map.scale;
        let threshold = 11.0 / d.map.scale;
        // Snap to edges and centres, but never push away mid-drag: the held
        // monitor is allowed to pass over the others.
        let (sx, sy) = magnetic(app, d.idx, raw_x, raw_y, w, h, threshold);
        d.pos = (sx, sy);

        let held_rect = monitor_rect_at(app, d.idx, d.pos);
        let overlaps_base = d
            .base
            .iter()
            .any(|(i, p)| *i != d.idx && rects_overlap(monitor_rect_at(app, *i, *p), held_rect));

        if !d.push.is_empty() {
            if overlaps_base {
                // The gap follows the monitor while it is being held there.
                d.push = make_room(app, d.idx, d.pos, &d.base);
            } else {
                // Dragged back out: let the others return to where they were.
                d.push.clear();
                d.held = None;
            }
        } else if overlaps_base {
            let resting = d
                .held
                .is_some_and(|(_, at)| (at.0 - d.pos.0).abs().max((at.1 - d.pos.1).abs()) <= 8);
            if !resting {
                d.held = Some((Instant::now(), d.pos));
            }
        } else {
            d.held = None;
        }

        self.display_drag = Some(d);
        self.surf.change = Change::Full;
    }

    /// Ease displayed positions toward their targets and start making room
    /// once the held monitor has been resting over the layout for a second.
    fn animate_canvas(&mut self, app: &AppState) {
        let Some(mut d) = self.display_drag.take() else {
            return;
        };
        let now = Instant::now();
        if d.push.is_empty() {
            if let Some((since, at)) = d.held {
                if at == d.pos && now.saturating_duration_since(since) >= Duration::from_secs(1) {
                    d.push = make_room(app, d.idx, d.pos, &d.base);
                    d.anim_at = now;
                }
            }
        }
        let dt = now
            .saturating_duration_since(d.anim_at)
            .as_secs_f32()
            .clamp(0.0, 0.05);
        d.anim_at = now;
        let k = 1.0 - (-dt * 22.0).exp();
        let targets: Vec<(f32, f32)> = d
            .shown
            .iter()
            .map(|(i, _)| {
                let t = d.target(*i);
                (t.0 as f32, t.1 as f32)
            })
            .collect();
        let mut moving = false;
        for ((_, p), t) in d.shown.iter_mut().zip(targets) {
            let dx = t.0 - p.0;
            let dy = t.1 - p.1;
            if dx.abs() > 0.35 || dy.abs() > 0.35 {
                p.0 += dx * k;
                p.1 += dy * k;
                if (t.0 - p.0).abs() <= 0.35 {
                    p.0 = t.0;
                }
                if (t.1 - p.1).abs() <= 0.35 {
                    p.1 = t.1;
                }
                moving = true;
            } else {
                p.0 = t.0;
                p.1 = t.1;
            }
        }
        if moving {
            self.surf.change = Change::Full;
        }
        self.display_drag = Some(d);
    }

    fn finish_display_drag(&mut self, app: &mut AppState) {
        let Some(d) = self.display_drag.take() else {
            return;
        };
        let Some(m) = app.model.comp.monitors.get(d.idx).cloned() else {
            return;
        };
        let (w, h) = logical_size(&m);

        // Mid-drag there is no push; snapping the dropped monitor clear is
        // what guarantees the layout cannot keep an overlap.
        let mut pos = if d.push.is_empty() {
            resolve_overlap(app, d.idx, d.pos.0, d.pos.1, w, h)
        } else {
            d.pos
        };

        let mut pushed: Vec<(usize, (i32, i32))> = d
            .push
            .iter()
            .filter(|(i, p)| *i != d.idx && d.base.iter().any(|(bi, bp)| bi == i && bp != p))
            .map(|(i, p)| (*i, *p))
            .collect();

        // A cramped layout can defeat the make-room pass; never commit an
        // arrangement with overlapping monitors — fall back to moving only
        // the dropped one clear.
        let mut proposed = enabled_positions(app);
        for (i, p) in &pushed {
            if let Some(e) = proposed.iter_mut().find(|(ci, _)| ci == i) {
                e.1 = *p;
            }
        }
        if let Some(e) = proposed.iter_mut().find(|(ci, _)| *ci == d.idx) {
            e.1 = pos;
        }
        let overlaps = proposed.iter().enumerate().any(|(a, (i, p))| {
            proposed[a + 1..].iter().any(|(j, q)| {
                rects_overlap(monitor_rect_at(app, *i, *p), monitor_rect_at(app, *j, *q))
            })
        });
        if overlaps {
            pos = resolve_overlap(app, d.idx, d.pos.0, d.pos.1, w, h);
            pushed.clear();
        }

        if pos == d.start_pos && pushed.is_empty() {
            self.surf.change = Change::Full;
            return;
        }

        let mut moved = pushed.clone();
        if pos != d.start_pos {
            moved.push((d.idx, pos));
        }
        // Apply the moves in an order where every destination is already
        // free. Swapping displays briefly overlap, which makes Hyprland warn
        // that the layout is broken long after it is valid, so a cycle parks
        // one display off to the side for the two calls it takes.
        for (i, p) in move_sequence(app, &moved) {
            if let Some(om) = app.model.comp.monitors.get(i) {
                run_monitor(om, &mode_of(om), p, om.scale);
            }
        }
        self.notice = if pushed.is_empty() {
            format!("{} moved to {}x{}.", m.name, pos.0, pos.1)
        } else {
            format!(
                "{} moved to {}x{}; {} display{} made room.",
                m.name,
                pos.0,
                pos.1,
                pushed.len(),
                if pushed.len() == 1 { "" } else { "s" }
            )
        };
        persist_displays();
        app.dirty_all();
        self.surf.change = Change::Full;
    }

    fn apply_slider(&mut self, app: &mut AppState, key: SliderKey, rect: Rect, x: f32) {
        let t = ((x - rect.x as f32) / rect.w.max(1) as f32).clamp(0.0, 1.0);
        settings::set(|s| match key {
            SliderKey::Opacity => s.opacity = 0.3 + 0.7 * t,
            SliderKey::Rounding => s.rounding = (t * 24.0).round(),
            SliderKey::AutoHideDelay => s.auto_hide_delay_ms = 100 + (t * 1900.0).round() as u64,
        });
        app.dirty_all();
        self.surf.change = Change::Full;
    }

    fn activate(&mut self, app: &mut AppState, action: Action) {
        if !matches!(action, Action::SearchFocus | Action::GoTo(_)) {
            self.search_focus = false;
        }
        let old_edge = settings::edge();
        match action {
            Action::Category(i) => {
                self.category = i.min(CATEGORIES.len() - 1);
                self.search.clear();
                self.search_focus = false;
                self.surf.change = Change::Full;
                return;
            }
            Action::Chrome(i) => {
                let keys = ["flush", "centered", "islands"];
                settings::update(|s| s.chrome = keys[i.min(2)].into());
            }
            Action::Shape(i) => {
                let keys = ["rounded", "s-curve", "bevel"];
                settings::update(|s| s.shape = keys[i.min(2)].into());
            }
            Action::Edge(i) => {
                settings::update(|s| {
                    s.edge = if i == 1 {
                        "bottom".into()
                    } else {
                        "top".into()
                    }
                });
            }
            Action::Motion(i) => {
                let keys = ["lively", "subtle", "off"];
                settings::update(|s| s.motion = keys[i.min(2)].into());
            }
            Action::ClockShow(i) => {
                let keys = ["time", "datetime", "daytime", "daydatetime"];
                settings::update(|s| s.clock_show = keys[i.min(3)].into());
            }
            Action::WeekStart(i) => {
                settings::update(|s| s.week_starts_monday = i == 0);
            }
            Action::Theme(i) => {
                if let Some(t) = config::THEMES.get(i) {
                    settings::update(|s| s.theme = t.id.into());
                }
            }
            Action::Toggle(k) => settings::update(|s| match k {
                ToggleKey::AttachEdges => s.attach_edges = !s.attach_edges,
                ToggleKey::AutoHide => s.auto_hide = !s.auto_hide,
                ToggleKey::OverWindows => s.over_windows = !s.over_windows,
                ToggleKey::Clock24 => s.clock_24h = !s.clock_24h,
                ToggleKey::ShortDay => s.clock_short_day = !s.clock_short_day,
                ToggleKey::WeekNumbers => s.week_numbers = !s.week_numbers,
                ToggleKey::Holidays => s.calendar_holidays = !s.calendar_holidays,
                ToggleKey::HolidayFooter => s.holiday_footer = !s.holiday_footer,
                ToggleKey::FileSearch => s.file_search = !s.file_search,
            }),
            Action::Slider(_) => return,
            Action::AddWidget(section, w) => settings::add_widget(section, w),
            Action::RemoveWidget(section, w) => settings::remove_widget(section, w),
            Action::MoveWidget(section, w, delta) => settings::move_widget(section, w, delta),
            Action::DragWidget(_, _) => return,
            Action::LauncherSort(i) => {
                let keys = ["name", "recent", "frequent"];
                settings::update(|s| s.launcher_sort = keys[i.min(2)].into());
                app.refresh_launcher_results();
            }
            Action::PowerProfile(i) => {
                let keys = ["power-saver", "balanced", "performance"];
                if let Some(key) = keys.get(i.min(2)) {
                    let _ = Command::new("powerprofilesctl")
                        .args(["set", key])
                        .stdout(std::process::Stdio::null())
                        .stderr(std::process::Stdio::null())
                        .status();
                    self.refresh_power();
                    self.notice = format!("Profile set to {key} (read back from the daemon).");
                    self.surf.change = Change::Full;
                }
                return;
            }
            Action::DisplayToggle(i) => {
                self.display_toggle(app, i);
                return;
            }
            Action::DisplayResolution(i) => {
                self.display_resolution(app, i);
                return;
            }
            Action::DisplayScale(i) => {
                self.display_scale(app, i);
                return;
            }
            Action::DisplayReset(i) => {
                self.display_reset(app, i);
                return;
            }
            Action::DisplayDrag(_) => return,
            Action::Identify => {
                app.identify_displays();
                self.notice = "Display numbers are on screen for 5 seconds.".into();
                self.surf.change = Change::Full;
                return;
            }
            Action::OpenSettings => {
                let _ = Command::new("xdg-open").arg(settings::path()).spawn();
                return;
            }
            Action::OpenSettingsFolder => {
                if let Some(dir) = settings::path().parent() {
                    let _ = Command::new("xdg-open").arg(dir).spawn();
                }
                return;
            }
            Action::Backup => {
                self.notice = if settings::backup() {
                    "Backup written next to settings.json.".into()
                } else {
                    "Backup failed.".into()
                };
                self.surf.change = Change::Full;
                return;
            }
            Action::Restore => {
                if settings::restore() {
                    if let Some(qh) = app.qh.clone() {
                        app.on_settings_changed(settings::edge() != old_edge, &qh);
                    }
                    self.refresh_power();
                    self.notice = "Settings restored from backup.".into();
                } else {
                    self.notice = "No readable backup found.".into();
                }
                self.surf.change = Change::Full;
                return;
            }
            Action::ResetPrompt => {
                self.category = 8;
                self.confirm_reset = true;
                self.surf.change = Change::Full;
                return;
            }
            Action::ResetConfirm => {
                settings::reset();
                self.confirm_reset = false;
                if let Some(qh) = app.qh.clone() {
                    app.on_settings_changed(settings::edge() != old_edge, &qh);
                }
                self.refresh_power();
                self.notice = "Every setting was reset.".into();
                self.surf.change = Change::Full;
                return;
            }
            Action::ResetCancel => {
                self.confirm_reset = false;
                self.surf.change = Change::Full;
                return;
            }
            Action::SearchFocus => {
                self.search_focus = true;
                self.surf.change = Change::Full;
                return;
            }
            Action::GoTo(i) => {
                self.category = i.min(CATEGORIES.len() - 1);
                self.search.clear();
                self.search_focus = false;
                self.surf.change = Change::Full;
                return;
            }
            Action::Close => {
                self.close();
                app.input.settings = false;
                app.keyboard_surface = None;
                app.dirty_all();
                return;
            }
        }
        let edge_changed = settings::edge() != old_edge;
        if let Some(qh) = app.qh.clone() {
            app.on_settings_changed(edge_changed, &qh);
        }
        self.surf.change = Change::Full;
    }

    // ------------------------------------------------------------ scene --

    fn view(&self, app: &AppState) -> (Vec<scene::Item>, Vec<(Rect, Action)>) {
        let s = scheme();
        let fonts = &app.fonts;
        let (w, h) = self.size;
        let mut items = Vec::new();
        let mut hits = Vec::new();
        items.push(scene::Item::Rect {
            rect: Rect::new(0, 0, w, h),
            style: scene::Style::default().bg(s.bg),
            tag: None,
        });
        items.push(scene::Item::Rect {
            rect: Rect::new(0, 0, SIDEBAR, h),
            style: scene::Style::default().bg(alpha(s.line, 0.35)),
            tag: None,
        });
        items.push(scene::Item::Rect {
            rect: Rect::new(SIDEBAR, 0, 1, h),
            style: scene::Style::default().bg(alpha(s.line, 0.8)),
            tag: None,
        });

        text(
            &mut items,
            fonts,
            "Pilo Settings",
            Rect::new(16, 16, SIDEBAR - 32, 28),
            config::FONT_TITLE,
            s.fg,
            Family::Sans,
            HAlign::Left,
        );
        let field = Rect::new(12, 48, SIDEBAR - 24, 30);
        items.push(scene::Item::Rect {
            rect: field,
            style: scene::Style::default().bg(alpha(s.line, 0.55)).radius(7.0),
            tag: None,
        });
        let field_text = if self.search.is_empty() {
            "Search settings…".to_string()
        } else if self.search_focus {
            format!("{}|", self.search)
        } else {
            self.search.clone()
        };
        text(
            &mut items,
            fonts,
            &field_text,
            Rect::new(field.x + 10, field.y, field.w - 20, field.h),
            config::FONT_MICRO,
            if self.search.is_empty() {
                s.muted
            } else {
                s.fg
            },
            Family::Sans,
            HAlign::Left,
        );
        hits.push((field, Action::SearchFocus));

        if self.search.is_empty() {
            for (i, (label, g)) in CATEGORIES.iter().enumerate() {
                let area = Rect::new(12, 90 + i as u32 * 36, SIDEBAR - 24, 32);
                let selected = self.category == i;
                let hovered = self.hover == Some(Action::Category(i));
                let bg = if selected {
                    alpha(s.teal, 0.88)
                } else if hovered {
                    alpha(s.steel, 0.22)
                } else {
                    [0, 0, 0, 0]
                };
                items.push(scene::Item::Rect {
                    rect: area,
                    style: scene::Style::default().bg(bg).radius(7.0),
                    tag: None,
                });
                text(
                    &mut items,
                    fonts,
                    g,
                    Rect::new(area.x + 10, area.y, 16, area.h),
                    config::FONT_SIZE,
                    if selected { s.bg } else { s.muted },
                    Family::Mono,
                    HAlign::Center,
                );
                text(
                    &mut items,
                    fonts,
                    label,
                    Rect::new(area.x + 34, area.y, area.w - 40, area.h),
                    config::FONT_SMALL,
                    if selected { s.bg } else { s.fg },
                    Family::Sans,
                    HAlign::Left,
                );
                hits.push((area, Action::Category(i)));
            }
        } else {
            let results = search_results(&self.search);
            if results.is_empty() {
                text(
                    &mut items,
                    fonts,
                    "No matches",
                    Rect::new(22, 98, SIDEBAR - 44, 24),
                    config::FONT_MICRO,
                    s.muted,
                    Family::Sans,
                    HAlign::Left,
                );
            }
            for (i, (label, cat)) in results.iter().take(10).enumerate() {
                let area = Rect::new(12, 90 + i as u32 * 32, SIDEBAR - 24, 30);
                let hovered = self.hover == Some(Action::GoTo(*cat));
                items.push(scene::Item::Rect {
                    rect: area,
                    style: scene::Style::default()
                        .bg(if hovered {
                            alpha(s.steel, 0.22)
                        } else {
                            [0, 0, 0, 0]
                        })
                        .radius(6.0),
                    tag: None,
                });
                let cat_name = CATEGORIES[*cat].0;
                let cat_w = fonts
                    .measure(Family::Sans, cat_name, config::FONT_MICRO, 0.0)
                    .min(area.w.saturating_sub(60));
                let cat_x = area.x + area.w.saturating_sub(8 + cat_w);
                let label_w = cat_x.saturating_sub(area.x + 18);
                text(
                    &mut items,
                    fonts,
                    &crate::panels::elide(
                        Family::Sans,
                        label,
                        label_w,
                        fonts,
                        config::FONT_MICRO,
                    ),
                    Rect::new(area.x + 10, area.y, label_w, area.h),
                    config::FONT_MICRO,
                    if hovered { s.teal } else { s.fg },
                    Family::Sans,
                    HAlign::Left,
                );
                text(
                    &mut items,
                    fonts,
                    cat_name,
                    Rect::new(cat_x, area.y, cat_w, area.h),
                    config::FONT_MICRO,
                    s.muted,
                    Family::Sans,
                    HAlign::Right,
                );
                hits.push((area, Action::GoTo(*cat)));
            }
        }
        text(
            &mut items,
            fonts,
            "Esc closes",
            Rect::new(16, h.saturating_sub(28), SIDEBAR - 32, 16),
            config::FONT_MICRO,
            s.muted,
            Family::Sans,
            HAlign::Left,
        );

        let x = SIDEBAR + 24;
        let right = w.saturating_sub(24);
        let title = CATEGORIES[self.category.min(CATEGORIES.len() - 1)].0;
        text(
            &mut items,
            fonts,
            title,
            Rect::new(x, 16, right.saturating_sub(x), 28),
            config::FONT_TITLE,
            s.fg,
            Family::Sans,
            HAlign::Left,
        );

        match self.category {
            0 => self.page_bar(app, &mut items, &mut hits, x, right),
            1 => self.page_theming(app, &mut items, &mut hits, x, right),
            2 => self.page_clock(app, &mut items, &mut hits, x, right),
            3 => self.page_motion(app, &mut items, &mut hits, x, right),
            4 => self.page_layout(app, &mut items, &mut hits, x, right),
            5 => self.page_launcher(app, &mut items, &mut hits, x, right),
            6 => self.page_system(app, &mut items, &mut hits, x, right),
            7 => self.page_displays(app, &mut items, &mut hits, x, right),
            8 => self.page_advanced(app, &mut items, &mut hits, x, right),
            _ => self.page_about(app, &mut items, &mut hits, x, right),
        }
        (items, hits)
    }

    fn refresh_power(&mut self) {
        if let Ok(out) = Command::new("powerprofilesctl").arg("get").output() {
            self.power_profile = String::from_utf8_lossy(&out.stdout).trim().to_string();
        } else {
            self.power_profile.clear();
        }
        self.power_performance = Command::new("powerprofilesctl")
            .arg("list")
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).contains("performance"))
            .unwrap_or(false);
    }

    fn page_launcher(
        &self,
        app: &AppState,
        items: &mut Vec<scene::Item>,
        hits: &mut Vec<(Rect, Action)>,
        x: u32,
        right: u32,
    ) {
        let fonts = &app.fonts;
        let st = settings::with(|s| s.clone());
        let mut y = 60;
        self.label(items, fonts, x, y, "Result order");
        self.segmented(
            items,
            hits,
            fonts,
            right,
            y,
            &[
                ("Name", st.launcher_sort == "name"),
                ("Recent", st.launcher_sort == "recent"),
                ("Frequent", st.launcher_sort == "frequent"),
            ],
            Action::LauncherSort,
        );
        y += ROW_H;

        self.label(items, fonts, x, y, "File search");
        self.toggle(
            items,
            hits,
            fonts,
            right,
            y,
            st.file_search,
            Action::Toggle(ToggleKey::FileSearch),
        );
        y += ROW_H;

        let hint_w = right.saturating_sub(x);
        text(
            items,
            fonts,
            &crate::panels::wrap(
                "App results use the chosen order after fuzzy relevance. File results come from plocate (or fd) while you type (at least two characters) and open with xdg-open.",
                hint_w,
                3,
                fonts,
                config::FONT_MICRO,
            ),
            Rect::new(x, y, hint_w, 54),
            config::FONT_MICRO,
            scheme().muted,
            Family::Sans,
            HAlign::Left,
        );
    }

    fn page_system(
        &self,
        app: &AppState,
        items: &mut Vec<scene::Item>,
        hits: &mut Vec<(Rect, Action)>,
        x: u32,
        right: u32,
    ) {
        let fonts = &app.fonts;
        let y = 60;
        self.label(items, fonts, x, y, "Power profile");
        let mut opts: Vec<(&str, bool)> = vec![
            ("Battery", self.power_profile == "power-saver"),
            ("Balanced", self.power_profile == "balanced"),
        ];
        if self.power_performance {
            opts.push(("Performance", self.power_profile == "performance"));
        }
        self.segmented(items, hits, fonts, right, y, &opts, Action::PowerProfile);
        text(
            items,
            fonts,
            if self.power_profile.is_empty() {
                "powerprofilesctl is not available."
            } else {
                "Reads and writes power-profiles-daemon; the selected profile is the real state."
            },
            Rect::new(x, y + ROW_H, right.saturating_sub(x), 40),
            config::FONT_MICRO,
            scheme().muted,
            Family::Sans,
            HAlign::Left,
        );
    }

    fn page_displays(
        &self,
        app: &AppState,
        items: &mut Vec<scene::Item>,
        hits: &mut Vec<(Rect, Action)>,
        x: u32,
        right: u32,
    ) {
        let fonts = &app.fonts;
        let s = scheme();
        let cw = right.saturating_sub(x);
        self.action_button(
            items,
            hits,
            fonts,
            Rect::new(right.saturating_sub(110), 16, 110, 28),
            "Identify",
            Action::Identify,
            false,
        );
        let monitors = &app.model.comp.monitors;
        if monitors.is_empty() {
            text(
                items,
                fonts,
                "No monitors reported by the compositor.",
                Rect::new(x, 60, cw, 24),
                config::FONT_CAPTION,
                s.muted,
                Family::Sans,
                HAlign::Left,
            );
            return;
        }
        let drag = self.display_drag.as_ref();
        let map = drag.map(|d| d.map).or_else(|| canvas_map(app, x, right));
        if let Some(map) = map {
            items.push(scene::Item::Rect {
                rect: map.area,
                style: scene::Style::default()
                    .bg(alpha(s.line, 0.14))
                    .radius(8.0)
                    .border(1.0, alpha(s.line, 0.55)),
                tag: None,
            });
            // When neighbours make room the layout can grow past the canvas,
            // so the view zooms to fit them — anchored on the monitor being
            // held, which keeps it under the pointer.
            let view = match drag {
                Some(d) if !d.push.is_empty() => drag_view_map(app, d, map.area),
                _ => map,
            };
            let mut cards: Vec<(usize, &Monitor, Rect, bool)> = Vec::new();
            for (i, m) in monitors.iter().enumerate() {
                if m.disabled {
                    continue;
                }
                let (px, py) = drag
                    .map(|d| d.shown_position(i))
                    .unwrap_or((m.x as f32, m.y as f32));
                let (lw, lh) = logical_size(m);
                let r = Rect::intersect(view.rect(px, py, lw, lh), view.area);
                if r.w == 0 || r.h == 0 {
                    continue;
                }
                cards.push((i, m, r, drag.is_some_and(|d| d.idx == i)));
            }
            // The dragged monitor stays on top so it can pass over the rest.
            cards.sort_by_key(|(_, _, _, selected)| *selected);
            for (i, m, r, selected) in cards {
                let hovered = !selected && self.hover == Some(Action::DisplayDrag(i));
                items.push(scene::Item::Rect {
                    rect: r,
                    style: scene::Style::default()
                        // Opaque while dragged so the labels of monitors it
                        // passes over do not show through it.
                        .bg(if selected { s.line } else { alpha(s.line, 0.4) })
                        .radius(4.0)
                        .border(
                            if selected { 2.0 } else { 1.0 },
                            if selected || hovered {
                                s.teal
                            } else {
                                s.muted
                            },
                        ),
                    tag: None,
                });
                let inner = r.w.saturating_sub(8);
                let show_res = r.h >= 34;
                let show_coords = selected && r.h >= 52;
                let lines = 1 + u32::from(show_res) + u32::from(show_coords);
                let block_h = lines * 14;
                let top = if r.h > block_h {
                    r.y + (r.h - block_h) / 2
                } else {
                    r.y + 2
                };
                text(
                    items,
                    fonts,
                    &format!("{}  {}", i + 1, m.name),
                    Rect::new(r.x + 4, top, inner, 14),
                    config::FONT_MICRO,
                    if selected { s.teal } else { s.fg },
                    Family::Sans,
                    HAlign::Center,
                );
                let mut ty = top + 14;
                if show_res {
                    text(
                        items,
                        fonts,
                        &format!("{}×{}", m.w, m.h),
                        Rect::new(r.x + 4, ty, inner, 13),
                        config::FONT_MICRO,
                        s.muted,
                        Family::Mono,
                        HAlign::Center,
                    );
                    ty += 13;
                }
                if show_coords {
                    let (dx, dy) = drag.map(|d| d.pos).unwrap_or((m.x, m.y));
                    text(
                        items,
                        fonts,
                        &format!("{dx},{dy}"),
                        Rect::new(r.x + 4, ty, inner, 13),
                        config::FONT_MICRO,
                        s.teal,
                        Family::Mono,
                        HAlign::Center,
                    );
                }
                hits.push((r, Action::DisplayDrag(i)));
            }
            let hint = if drag.is_some_and(|d| !d.push.is_empty()) {
                "Making room — move the monitor away to undo, or release to keep."
            } else if drag.is_some() {
                "Edges and centres snap · hold over a display for a second to make room."
            } else {
                "Drag a monitor; edges and centres snap. Release to apply."
            };
            text(
                items,
                fonts,
                hint,
                Rect::new(
                    view.area.x + 6,
                    view.area.bottom() + 4,
                    view.area.w.saturating_sub(12),
                    14,
                ),
                config::FONT_MICRO,
                s.muted,
                Family::Sans,
                HAlign::Left,
            );
        }
        for (i, m) in monitors.iter().enumerate() {
            let area = Rect::new(x, 260 + i as u32 * 112, cw, 104);
            items.push(scene::Item::Rect {
                rect: area,
                style: scene::Style::default()
                    .bg(alpha(s.line, if m.disabled { 0.16 } else { 0.28 }))
                    .radius(8.0)
                    .border(1.0, alpha(s.line, 0.6)),
                tag: None,
            });
            let dim = if m.disabled {
                s.muted
            } else {
                s.fg
            };
            text(
                items,
                fonts,
                &m.name,
                Rect::new(area.x + 14, area.y + 10, 150, 20),
                config::FONT_SMALL,
                dim,
                Family::Sans,
                HAlign::Left,
            );
            let desc = if m.description.is_empty() {
                "monitor".to_string()
            } else {
                m.description.clone()
            };
            text(
                items,
                fonts,
                &format!(
                    "{} · {}×{} @ {}Hz · {}×",
                    desc,
                    m.w,
                    m.h,
                    fmt_hz(m.refresh),
                    fmt_scale(m.scale)
                ),
                Rect::new(area.x + 14, area.y + 32, cw.saturating_sub(190), 18),
                config::FONT_MICRO,
                s.muted,
                Family::Mono,
                HAlign::Left,
            );
            self.toggle(
                items,
                hits,
                fonts,
                area.right().saturating_sub(76),
                area.y + 8,
                !m.disabled,
                Action::DisplayToggle(i),
            );
            if m.disabled {
                text(
                    items,
                    fonts,
                    "Disabled",
                    Rect::new(area.x + 14, area.y + 58, 120, 26),
                    config::FONT_CAPTION,
                    s.error,
                    Family::Sans,
                    HAlign::Left,
                );
            } else {
                let res = format!("{}×{} · {}Hz", m.w, m.h, fmt_hz(m.refresh));
                self.action_button(
                    items,
                    hits,
                    fonts,
                    Rect::new(area.x + 14, area.y + 58, 220, 30),
                    &res,
                    Action::DisplayResolution(i),
                    false,
                );
                self.action_button(
                    items,
                    hits,
                    fonts,
                    Rect::new(area.x + 244, area.y + 58, 92, 30),
                    &format!("{}×", fmt_scale(m.scale)),
                    Action::DisplayScale(i),
                    false,
                );
                self.action_button(
                    items,
                    hits,
                    fonts,
                    Rect::new(area.x + 346, area.y + 58, 92, 30),
                    "Reset",
                    Action::DisplayReset(i),
                    false,
                );
            }
        }
        text(
            items,
            fonts,
            &crate::panels::wrap(
                "Drag to arrange; edges and centres snap. Changes apply live and rewrite ~/.config/hypr/monitors.lua. Identify shows the numbers for 5 seconds.",
                cw,
                2,
                fonts,
                config::FONT_MICRO,
            ),
            Rect::new(x, 260 + monitors.len() as u32 * 112 + 6, cw, 36),
            config::FONT_MICRO,
            s.muted,
            Family::Sans,
            HAlign::Left,
        );
    }

    fn page_advanced(
        &self,
        app: &AppState,
        items: &mut Vec<scene::Item>,
        hits: &mut Vec<(Rect, Action)>,
        x: u32,
        right: u32,
    ) {
        let fonts = &app.fonts;
        let s = scheme();
        let st = settings::with(|s| s.clone());
        let mut y = 60;
        self.label(items, fonts, x, y, "Motion");
        self.segmented(
            items,
            hits,
            fonts,
            right,
            y,
            &[
                ("Lively", st.motion == "lively"),
                ("Subtle", st.motion == "subtle"),
                ("Off", st.motion == "off"),
            ],
            Action::Motion,
        );
        y += ROW_H;

        self.label(items, fonts, x, y, "Settings file");
        // Stop short of the Open/Folder buttons on the right.
        let path_x = x + 180;
        let path_w = right
            .saturating_sub(170)
            .saturating_sub(8)
            .saturating_sub(path_x);
        text(
            items,
            fonts,
            &crate::panels::elide(
                Family::Mono,
                &settings::path().display().to_string(),
                path_w,
                fonts,
                config::FONT_MICRO,
            ),
            Rect::new(path_x, y, path_w, ROW_H),
            config::FONT_MICRO,
            s.muted,
            Family::Mono,
            HAlign::Left,
        );
        self.action_button(
            items,
            hits,
            fonts,
            Rect::new(right - 170, y + 8, 80, 28),
            "Open",
            Action::OpenSettings,
            false,
        );
        self.action_button(
            items,
            hits,
            fonts,
            Rect::new(right - 82, y + 8, 82, 28),
            "Folder",
            Action::OpenSettingsFolder,
            false,
        );
        y += ROW_H;

        self.label(items, fonts, x, y, "Backup");
        self.action_button(
            items,
            hits,
            fonts,
            Rect::new(right - 170, y + 8, 80, 28),
            "Backup",
            Action::Backup,
            false,
        );
        self.action_button(
            items,
            hits,
            fonts,
            Rect::new(right - 82, y + 8, 82, 28),
            "Restore",
            Action::Restore,
            true,
        );
        y += ROW_H;

        self.label(items, fonts, x, y, "Reset");
        if self.confirm_reset {
            self.action_button(
                items,
                hits,
                fonts,
                Rect::new(right - 170, y + 8, 80, 28),
                "Cancel",
                Action::ResetCancel,
                false,
            );
            self.action_button(
                items,
                hits,
                fonts,
                Rect::new(right - 82, y + 8, 82, 28),
                "Reset",
                Action::ResetConfirm,
                true,
            );
            text(
                items,
                fonts,
                "Reset every setting to its default?",
                Rect::new(x + 180, y, right.saturating_sub(x + 360), ROW_H),
                config::FONT_CAPTION,
                s.error,
                Family::Sans,
                HAlign::Left,
            );
        } else {
            self.action_button(
                items,
                hits,
                fonts,
                Rect::new(right - 150, y + 8, 150, 28),
                "Reset defaults",
                Action::ResetPrompt,
                true,
            );
        }
        y += ROW_H;

        if !self.notice.is_empty() {
            text(
                items,
                fonts,
                &self.notice,
                Rect::new(x, y + 8, right.saturating_sub(x), 20),
                config::FONT_MICRO,
                s.teal,
                Family::Sans,
                HAlign::Left,
            );
        }
    }

    fn display_toggle(&mut self, app: &mut AppState, i: usize) {
        let Some(m) = app.model.comp.monitors.get(i).cloned() else {
            return;
        };
        if !m.disabled {
            let active = app
                .model
                .comp
                .monitors
                .iter()
                .filter(|m| !m.disabled)
                .count();
            if active <= 1 {
                self.notice = "At least one display must stay enabled.".into();
                self.surf.change = Change::Full;
                return;
            }
        }
        let lua = if m.disabled {
            format!(
                "hl.monitor({{ output = \"{}\", mode = \"{}\", position = \"{}x{}\", scale = \"{}\", disabled = false }})",
                m.name,
                mode_of(&m),
                m.x,
                m.y,
                fmt_scale(m.scale)
            )
        } else {
            format!("hl.monitor({{ output = \"{}\", disabled = true }})", m.name)
        };
        run_hypr_eval(&lua);
        self.notice = format!(
            "{} {}.",
            m.name,
            if m.disabled { "enabled" } else { "disabled" }
        );
        self.surf.change = Change::Full;
        app.dirty_all();
        persist_displays();
    }

    fn display_resolution(&mut self, app: &mut AppState, i: usize) {
        let Some(m) = app.model.comp.monitors.get(i).cloned() else {
            return;
        };
        if m.disabled {
            self.notice = "Enable the display before changing its resolution.".into();
            self.surf.change = Change::Full;
            return;
        }
        let mut res = unique_resolutions(&m.modes);
        if res.is_empty() {
            res.push((m.w.max(1) as u32, m.h.max(1) as u32));
        }
        let cur = res
            .iter()
            .position(|(w, h)| *w == m.w as u32 && *h == m.h as u32)
            .unwrap_or(0);
        let next = res[(cur + 1) % res.len()];
        let mode = mode_for_resolution(&m.modes, next.0, next.1, m.refresh)
            .unwrap_or_else(|| format!("{}x{}@{}", next.0, next.1, fmt_hz(m.refresh)));
        run_monitor(&m, &mode, (m.x, m.y), m.scale);
        self.notice = format!("{} set to {}×{}.", m.name, next.0, next.1);
        self.surf.change = Change::Full;
        app.dirty_all();
        persist_displays();
    }

    fn display_scale(&mut self, app: &mut AppState, i: usize) {
        let Some(m) = app.model.comp.monitors.get(i).cloned() else {
            return;
        };
        if m.disabled {
            self.notice = "Enable the display before changing its scale.".into();
            self.surf.change = Change::Full;
            return;
        }
        let scales = [1.0f32, 1.25, 1.5, 2.0];
        let cur = scales
            .iter()
            .position(|s| (s - m.scale).abs() < 0.01)
            .unwrap_or(0);
        let next = scales[(cur + 1) % scales.len()];
        run_monitor(&m, &mode_of(&m), (m.x, m.y), next);
        self.notice = format!("{} scale set to {}×.", m.name, fmt_scale(next));
        self.surf.change = Change::Full;
        app.dirty_all();
        persist_displays();
    }

    fn display_reset(&mut self, app: &mut AppState, i: usize) {
        let Some(m) = app.model.comp.monitors.get(i).cloned() else {
            return;
        };
        let lua = format!(
            "hl.monitor({{ output = \"{}\", mode = \"preferred\", position = \"auto\", scale = \"auto\" }})",
            m.name
        );
        run_hypr_eval(&lua);
        self.notice = format!("{} reset to its preferred mode.", m.name);
        self.surf.change = Change::Full;
        app.dirty_all();
        persist_displays();
    }

    fn page_bar(
        &self,
        app: &AppState,
        items: &mut Vec<scene::Item>,
        hits: &mut Vec<(Rect, Action)>,
        x: u32,
        right: u32,
    ) {
        let fonts = &app.fonts;
        let s = settings::with(|s| s.clone());
        let mut y = 60;
        self.label(items, fonts, x, y, "Chrome");
        self.segmented(
            items,
            hits,
            fonts,
            right,
            y,
            &[
                ("Flush", s.chrome == "flush"),
                ("Centered", s.chrome == "centered"),
                ("Islands", s.chrome == "islands"),
            ],
            Action::Chrome,
        );
        y += ROW_H;

        self.label(items, fonts, x, y, "Shape");
        self.segmented(
            items,
            hits,
            fonts,
            right,
            y,
            &[
                ("Rounded", s.shape == "rounded"),
                ("S-curve", s.shape == "s-curve"),
                ("Bevel", s.shape == "bevel"),
            ],
            Action::Shape,
        );
        y += ROW_H;

        self.label(items, fonts, x, y, "Edge");
        self.segmented(
            items,
            hits,
            fonts,
            right,
            y,
            &[("Top", s.edge == "top"), ("Bottom", s.edge == "bottom")],
            Action::Edge,
        );
        y += ROW_H;

        self.label(items, fonts, x, y, "Opacity");
        self.slider(
            items,
            hits,
            fonts,
            right,
            y,
            SliderKey::Opacity,
            ((s.opacity - 0.3) / 0.7).clamp(0.0, 1.0),
            &format!("{:.0}%", s.opacity * 100.0),
        );
        y += ROW_H;

        self.label(items, fonts, x, y, "Rounding");
        self.slider(
            items,
            hits,
            fonts,
            right,
            y,
            SliderKey::Rounding,
            (s.rounding / 24.0).clamp(0.0, 1.0),
            &format!("{:.0} px", s.rounding),
        );
        y += ROW_H;

        self.label(items, fonts, x, y, "Attach to screen edges");
        self.toggle(
            items,
            hits,
            fonts,
            right,
            y,
            s.attach_edges,
            Action::Toggle(ToggleKey::AttachEdges),
        );
        y += ROW_H;

        self.label(items, fonts, x, y, "Auto-hide");
        self.toggle(
            items,
            hits,
            fonts,
            right,
            y,
            s.auto_hide,
            Action::Toggle(ToggleKey::AutoHide),
        );
        y += ROW_H;

        self.label(items, fonts, x, y, "Auto-hide delay");
        self.slider(
            items,
            hits,
            fonts,
            right,
            y,
            SliderKey::AutoHideDelay,
            ((s.auto_hide_delay_ms as f32 - 100.0) / 1900.0).clamp(0.0, 1.0),
            &format!("{} ms", s.auto_hide_delay_ms),
        );
        y += ROW_H;

        self.label(items, fonts, x, y, "Float over windows");
        self.toggle(
            items,
            hits,
            fonts,
            right,
            y,
            s.over_windows,
            Action::Toggle(ToggleKey::OverWindows),
        );
    }

    fn page_theming(
        &self,
        app: &AppState,
        items: &mut Vec<scene::Item>,
        hits: &mut Vec<(Rect, Action)>,
        x: u32,
        right: u32,
    ) {
        let cw = right.saturating_sub(x);
        let card_w = (cw.saturating_sub(24)) / 3;
        let card_h = 86;
        for (i, t) in config::THEMES.iter().enumerate() {
            let col = (i % 3) as u32;
            let row = (i / 3) as u32;
            let area = Rect::new(
                x + col * (card_w + 12),
                60 + row * (card_h + 12),
                card_w,
                card_h,
            );
            let selected = settings::theme() == t.id;
            let hovered = self.hover == Some(Action::Theme(i));
            items.push(scene::Item::Rect {
                rect: area,
                style: scene::Style::default().bg(t.bg).radius(8.0).border(
                    if selected { 2.0 } else { 1.0 },
                    if selected {
                        t.teal
                    } else if hovered {
                        alpha(t.teal, 0.55)
                    } else {
                        alpha(t.line, 0.9)
                    },
                ),
                tag: None,
            });
            text(
                items,
                &app.fonts,
                t.name,
                Rect::new(area.x + 12, area.y + 8, card_w.saturating_sub(24), 20),
                config::FONT_CAPTION,
                t.fg,
                Family::Sans,
                HAlign::Left,
            );
            for (j, c) in [t.teal, t.steel, t.error, t.warning].iter().enumerate() {
                items.push(scene::Item::Rect {
                    rect: Rect::new(area.x + 12 + j as u32 * 24, area.y + 44, 18, 18),
                    style: scene::Style::default().bg(*c).radius(4.0),
                    tag: None,
                });
            }
            if selected {
                text(
                    items,
                    &app.fonts,
                    glyph::CHECK,
                    Rect::new(area.right().saturating_sub(28), area.y + 8, 16, 16),
                    config::FONT_CAPTION,
                    t.teal,
                    Family::Mono,
                    HAlign::Center,
                );
            }
            hits.push((area, Action::Theme(i)));
        }
    }

    fn page_clock(
        &self,
        app: &AppState,
        items: &mut Vec<scene::Item>,
        hits: &mut Vec<(Rect, Action)>,
        x: u32,
        right: u32,
    ) {
        let fonts = &app.fonts;
        let s = settings::with(|s| s.clone());
        let mut y = 60;
        self.label(items, fonts, x, y, "24-hour clock");
        self.toggle(
            items,
            hits,
            fonts,
            right,
            y,
            s.clock_24h,
            Action::Toggle(ToggleKey::Clock24),
        );
        y += ROW_H;

        self.label(items, fonts, x, y, "Bar shows");
        self.segmented(
            items,
            hits,
            fonts,
            right,
            y,
            &[
                ("Time", s.clock_show == "time"),
                ("Date", s.clock_show == "datetime"),
                ("Day", s.clock_show == "daytime"),
                ("Both", s.clock_show == "daydatetime"),
            ],
            Action::ClockShow,
        );
        y += ROW_H;

        self.label(items, fonts, x, y, "Short weekday");
        self.toggle(
            items,
            hits,
            fonts,
            right,
            y,
            s.clock_short_day,
            Action::Toggle(ToggleKey::ShortDay),
        );
        y += ROW_H;

        self.label(items, fonts, x, y, "Week starts Monday");
        self.segmented(
            items,
            hits,
            fonts,
            right,
            y,
            &[
                ("Mon", s.week_starts_monday),
                ("Sun", !s.week_starts_monday),
            ],
            Action::WeekStart,
        );
        y += ROW_H;

        self.label(items, fonts, x, y, "Week numbers");
        self.toggle(
            items,
            hits,
            fonts,
            right,
            y,
            s.week_numbers,
            Action::Toggle(ToggleKey::WeekNumbers),
        );
        y += ROW_H;

        self.label(items, fonts, x, y, "Swedish holidays");
        self.toggle(
            items,
            hits,
            fonts,
            right,
            y,
            s.calendar_holidays,
            Action::Toggle(ToggleKey::Holidays),
        );
        y += ROW_H;

        self.label(items, fonts, x, y, "Holiday name in footer");
        self.toggle(
            items,
            hits,
            fonts,
            right,
            y,
            s.holiday_footer,
            Action::Toggle(ToggleKey::HolidayFooter),
        );
    }

    fn page_motion(
        &self,
        app: &AppState,
        items: &mut Vec<scene::Item>,
        hits: &mut Vec<(Rect, Action)>,
        x: u32,
        right: u32,
    ) {
        let fonts = &app.fonts;
        let s = settings::with(|s| s.clone());
        let y = 60;
        self.label(items, fonts, x, y, "Motion");
        self.segmented(
            items,
            hits,
            fonts,
            right,
            y,
            &[
                ("Lively", s.motion == "lively"),
                ("Subtle", s.motion == "subtle"),
                ("Off", s.motion == "off"),
            ],
            Action::Motion,
        );
        text(
            items,
            fonts,
            "Subtle keeps the shape of every animation at 60% of its time; Off snaps.",
            Rect::new(x, y + ROW_H, right.saturating_sub(x), 40),
            config::FONT_MICRO,
            scheme().muted,
            Family::Sans,
            HAlign::Left,
        );
    }

    fn page_layout(
        &self,
        app: &AppState,
        items: &mut Vec<scene::Item>,
        hits: &mut Vec<(Rect, Action)>,
        x: u32,
        right: u32,
    ) {
        let fonts = &app.fonts;
        let s = scheme();
        let cw = right.saturating_sub(x);
        let col_w = (cw.saturating_sub(24)) / 3;
        let mut drag_line: Option<Rect> = None;
        for (i, section) in Section::ALL.iter().enumerate() {
            let cx = x + i as u32 * (col_w + 12);
            text(
                items,
                fonts,
                section.label(),
                Rect::new(cx, 60, col_w, 20),
                config::FONT_CAPTION,
                s.fg,
                Family::Sans,
                HAlign::Left,
            );
            let active = settings::layout(*section);
            let mut y = WIDGET_ROWS_Y;
            for (pos, w) in active.iter().enumerate() {
                let area = Rect::new(cx, y, col_w, WIDGET_ROW_H);
                let hovered = self.hover == Some(Action::DragWidget(*section, *w));
                let held = self
                    .layout_drag
                    .as_ref()
                    .is_some_and(|d| d.moved && d.section == *section && d.widget == *w);
                let bg = if held {
                    alpha(s.line, 0.1)
                } else if hovered {
                    alpha(s.line, 0.34)
                } else {
                    alpha(s.line, 0.2)
                };
                items.push(scene::Item::Rect {
                    rect: area,
                    style: scene::Style::default().bg(bg).radius(5.0),
                    tag: None,
                });
                text(
                    items,
                    fonts,
                    "≡",
                    Rect::new(area.x + 3, area.y, 14, area.h),
                    config::FONT_MICRO,
                    if hovered {
                        alpha(s.teal, 0.85)
                    } else {
                        alpha(s.muted, 0.55)
                    },
                    Family::Mono,
                    HAlign::Center,
                );
                text(
                    items,
                    fonts,
                    w.label(),
                    Rect::new(area.x + 20, area.y, area.w.saturating_sub(80), area.h),
                    config::FONT_MICRO,
                    alpha(s.fg, if held { 0.45 } else { 1.0 }),
                    Family::Sans,
                    HAlign::Left,
                );
                // The row body starts the drag; the arrows and × are pushed
                // after it so they still win the reverse hit search.
                hits.push((area, Action::DragWidget(*section, *w)));
                let up = Rect::new(area.right().saturating_sub(54), area.y + 4, 16, 16);
                let down = Rect::new(area.right().saturating_sub(36), area.y + 4, 16, 16);
                let del = Rect::new(area.right().saturating_sub(18), area.y + 4, 16, 16);
                for (r, g, a, dim) in [
                    (
                        up,
                        glyph::CHEVRON_UP,
                        Action::MoveWidget(*section, *w, -1),
                        pos == 0,
                    ),
                    (
                        down,
                        glyph::CHEVRON_DOWN,
                        Action::MoveWidget(*section, *w, 1),
                        pos + 1 == active.len(),
                    ),
                    (del, glyph::CLOSE, Action::RemoveWidget(*section, *w), false),
                ] {
                    let hov = self.hover == Some(a);
                    text(
                        items,
                        fonts,
                        g,
                        r,
                        config::FONT_MICRO,
                        if hov && a == Action::RemoveWidget(*section, *w) {
                            s.error
                        } else if hov {
                            s.teal
                        } else if dim {
                            alpha(s.muted, 0.35)
                        } else {
                            s.muted
                        },
                        Family::Mono,
                        HAlign::Center,
                    );
                    hits.push((r, a));
                }
                y += WIDGET_ROW_STRIDE;
            }
            // Where a held row will land: the gap between two rows.
            if let Some(d) = self.layout_drag.as_ref() {
                if d.moved && d.section == *section {
                    if let Some(pos) = active.iter().position(|k| *k == d.widget) {
                        if d.target != pos {
                            let gap = if d.target > pos {
                                d.target + 1
                            } else {
                                d.target
                            };
                            let ly = WIDGET_ROWS_Y + gap as u32 * WIDGET_ROW_STRIDE;
                            drag_line = Some(Rect::new(cx, ly.saturating_sub(1), col_w, 2));
                        }
                    }
                }
            }
            let inactive: Vec<Widget> = Widget::ALL
                .iter()
                .copied()
                .filter(|w| !active.contains(w))
                .collect();
            if !inactive.is_empty() {
                y += 6;
                text(
                    items,
                    fonts,
                    "Add",
                    Rect::new(cx, y, col_w, 16),
                    config::FONT_MICRO,
                    s.muted,
                    Family::Sans,
                    HAlign::Left,
                );
                y += 18;
                for w in inactive {
                    let area = Rect::new(cx, y, col_w, 24);
                    let hov = self.hover == Some(Action::AddWidget(*section, w));
                    text(
                        items,
                        fonts,
                        glyph::PLUS,
                        Rect::new(area.x + 4, area.y, 14, area.h),
                        config::FONT_MICRO,
                        if hov { s.teal } else { s.muted },
                        Family::Mono,
                        HAlign::Center,
                    );
                    text(
                        items,
                        fonts,
                        w.label(),
                        Rect::new(area.x + 24, area.y, area.w.saturating_sub(24), area.h),
                        config::FONT_MICRO,
                        if hov { s.teal } else { s.muted },
                        Family::Sans,
                        HAlign::Left,
                    );
                    hits.push((area, Action::AddWidget(*section, w)));
                    y += 24;
                }
            }
        }
        // The held row follows the pointer. The insertion line is drawn last,
        // over both the list and the ghost, so the two never hide each other.
        if let Some(d) = self.layout_drag.as_ref() {
            if d.moved {
                if let Some(col) = Section::ALL.iter().position(|s| *s == d.section) {
                    let gcx = x + col as u32 * (col_w + 12);
                    let n = settings::layout(d.section).len().max(1) as u32;
                    let first = WIDGET_ROWS_Y as f32;
                    let last =
                        first + (n - 1) as f32 * WIDGET_ROW_STRIDE as f32 + WIDGET_ROW_H as f32;
                    let gy = (d.pos.1 - WIDGET_ROW_H as f32 / 2.0)
                        .clamp(first, last - WIDGET_ROW_H as f32)
                        .round() as u32;
                    items.push(scene::Item::Rect {
                        rect: Rect::new(gcx, gy, col_w, WIDGET_ROW_H),
                        style: scene::Style::default()
                            .bg(alpha(s.bg, 0.94))
                            .radius(5.0)
                            .border(1.0, alpha(s.teal, 0.85)),
                        tag: None,
                    });
                    text(
                        items,
                        fonts,
                        "≡",
                        Rect::new(gcx + 3, gy, 14, WIDGET_ROW_H),
                        config::FONT_MICRO,
                        alpha(s.teal, 0.7),
                        Family::Mono,
                        HAlign::Center,
                    );
                    text(
                        items,
                        fonts,
                        d.widget.label(),
                        Rect::new(gcx + 20, gy, col_w.saturating_sub(80), WIDGET_ROW_H),
                        config::FONT_MICRO,
                        s.teal,
                        Family::Sans,
                        HAlign::Left,
                    );
                }
            }
        }
        if let Some(line) = drag_line {
            items.push(scene::Item::Rect {
                rect: line,
                style: scene::Style::default().bg(s.teal).radius(1.0),
                tag: None,
            });
        }
        text(
            items,
            fonts,
            "Drag a row to reorder, or use the arrows; × removes, + adds. The bar updates live.",
            Rect::new(x, WIDGET_ROWS_Y + 8 * WIDGET_ROW_STRIDE + 52, cw, 20),
            config::FONT_MICRO,
            s.muted,
            Family::Sans,
            HAlign::Left,
        );
    }

    fn page_about(
        &self,
        app: &AppState,
        items: &mut Vec<scene::Item>,
        hits: &mut Vec<(Rect, Action)>,
        x: u32,
        right: u32,
    ) {
        let fonts = &app.fonts;
        let s = scheme();
        text(
            items,
            fonts,
            "Pilo 0.1.0 · Rust",
            Rect::new(x, 60, right.saturating_sub(x), 24),
            config::FONT_HEAD,
            s.fg,
            Family::Sans,
            HAlign::Left,
        );
        text(
            items,
            fonts,
            "Settings are applied live and saved atomically.",
            Rect::new(x, 96, right.saturating_sub(x), 20),
            config::FONT_CAPTION,
            s.muted,
            Family::Sans,
            HAlign::Left,
        );
        text(
            items,
            fonts,
            "~/.local/state/pilo/settings.json",
            Rect::new(x, 122, right.saturating_sub(x), 20),
            config::FONT_MICRO,
            s.fg,
            Family::Mono,
            HAlign::Left,
        );
        text(
            items,
            fonts,
            "config.rs holds the defaults; this file overrides them.",
            Rect::new(x, 148, right.saturating_sub(x), 20),
            config::FONT_MICRO,
            s.muted,
            Family::Sans,
            HAlign::Left,
        );
        self.action_button(
            items,
            hits,
            fonts,
            rect(x, 196, 150, 30),
            "Reset defaults",
            Action::ResetPrompt,
            true,
        );
        self.action_button(
            items,
            hits,
            fonts,
            rect(x + 162, 196, 110, 30),
            "Close",
            Action::Close,
            false,
        );
    }

    // --------------------------------------------------------- controls --

    fn label(&self, items: &mut Vec<scene::Item>, fonts: &FontSet, x: u32, y: u32, label: &str) {
        text(
            items,
            fonts,
            label,
            Rect::new(x, y, 300, ROW_H),
            config::FONT_SMALL,
            scheme().fg,
            Family::Sans,
            HAlign::Left,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn segmented(
        &self,
        items: &mut Vec<scene::Item>,
        hits: &mut Vec<(Rect, Action)>,
        fonts: &FontSet,
        right: u32,
        y: u32,
        opts: &[(&str, bool)],
        make: impl Fn(usize) -> Action,
    ) {
        let widths: Vec<u32> = opts
            .iter()
            .map(|(l, _)| fonts.measure(Family::Sans, l, 10.5, 0.0) + 18)
            .collect();
        let total: u32 = widths.iter().sum::<u32>() + 4 * (opts.len() as u32 - 1);
        let mut px = right.saturating_sub(total);
        let py = y + (ROW_H - 26) / 2;
        for (i, ((label, selected), w)) in opts.iter().zip(widths.iter()).enumerate() {
            let area = Rect::new(px, py, *w, 26);
            let action = make(i);
            let hovered = self.hover == Some(action);
            let bg = if *selected {
                alpha(scheme().teal, 0.9)
            } else if hovered {
                alpha(scheme().steel, 0.22)
            } else {
                alpha(scheme().line, 0.55)
            };
            items.push(scene::Item::Rect {
                rect: area,
                style: scene::Style::default().bg(bg).radius(6.0),
                tag: None,
            });
            text(
                items,
                fonts,
                label,
                area,
                config::FONT_MICRO,
                if *selected {
                    scheme().bg
                } else if hovered {
                    scheme().teal
                } else {
                    scheme().fg
                },
                Family::Sans,
                HAlign::Center,
            );
            hits.push((area, action));
            px += w + 4;
        }
    }

    fn toggle(
        &self,
        items: &mut Vec<scene::Item>,
        hits: &mut Vec<(Rect, Action)>,
        fonts: &FontSet,
        right: u32,
        y: u32,
        on: bool,
        action: Action,
    ) {
        let s = scheme();
        let area = Rect::new(right.saturating_sub(40), y + (ROW_H - 22) / 2, 40, 22);
        items.push(scene::Item::Rect {
            rect: area,
            style: scene::Style::default()
                .bg(if on { s.teal } else { alpha(s.line, 0.8) })
                .radius(11.0),
            tag: None,
        });
        items.push(scene::Item::Rect {
            rect: Rect::new(area.x + if on { 22 } else { 2 }, area.y + 3, 16, 16),
            style: scene::Style::default()
                .bg(if on { s.bg } else { s.muted })
                .radius(8.0),
            tag: None,
        });
        let _ = fonts;
        hits.push((Rect::new(area.x - 4, area.y - 4, 48, 30), action));
    }

    #[allow(clippy::too_many_arguments)]
    fn slider(
        &self,
        items: &mut Vec<scene::Item>,
        hits: &mut Vec<(Rect, Action)>,
        fonts: &FontSet,
        right: u32,
        y: u32,
        key: SliderKey,
        value: f32,
        label: &str,
    ) {
        let s = scheme();
        let track_w = 180;
        let area = Rect::new(right.saturating_sub(track_w), y + ROW_H / 2 - 4, track_w, 8);
        text(
            items,
            fonts,
            label,
            Rect::new(area.x.saturating_sub(60), y, 52, ROW_H),
            config::FONT_MICRO,
            s.fg,
            Family::Mono,
            HAlign::Right,
        );
        items.push(scene::Item::Rect {
            rect: area,
            style: scene::Style::default().bg(alpha(s.line, 0.85)).radius(4.0),
            tag: None,
        });
        let fill = (track_w as f32 * value.clamp(0.0, 1.0)).round() as u32;
        items.push(scene::Item::Rect {
            rect: Rect::new(area.x, area.y, fill.max(1), area.h),
            style: scene::Style::default().bg(s.teal).radius(4.0),
            tag: None,
        });
        let knob_x = area.x + fill.saturating_sub(6).min(track_w.saturating_sub(12));
        items.push(scene::Item::Rect {
            rect: Rect::new(knob_x, area.y.saturating_sub(2), 12, 12),
            style: scene::Style::default().bg(s.teal).radius(6.0),
            tag: None,
        });
        hits.push((
            Rect::new(area.x.saturating_sub(8), y, track_w + 16, ROW_H),
            Action::Slider(key),
        ));
    }

    fn action_button(
        &self,
        items: &mut Vec<scene::Item>,
        hits: &mut Vec<(Rect, Action)>,
        fonts: &FontSet,
        area: Rect,
        label: &str,
        action: Action,
        danger: bool,
    ) {
        let s = scheme();
        let hovered = self.hover == Some(action);
        items.push(scene::Item::Rect {
            rect: area,
            style: scene::Style::default()
                .bg(if hovered {
                    alpha(if danger { s.error } else { s.teal }, 0.22)
                } else {
                    alpha(s.line, 0.6)
                })
                .radius(7.0),
            tag: None,
        });
        text(
            items,
            fonts,
            label,
            area,
            config::FONT_CAPTION,
            if hovered && danger {
                s.error
            } else if hovered {
                s.teal
            } else {
                s.fg
            },
            Family::Sans,
            HAlign::Center,
        );
        hits.push((area, action));
    }
}

fn rect(x: u32, y: u32, w: u32, h: u32) -> Rect {
    Rect::new(x, y, w, h)
}

fn text(
    items: &mut Vec<scene::Item>,
    fonts: &FontSet,
    value: &str,
    area: Rect,
    size: f32,
    color: config::Rgba,
    family: Family,
    align: HAlign,
) {
    let node: Node = TextNode::new(value)
        .size(size)
        .family(family)
        .color(color)
        .halign(align)
        .valign(VAlign::Center)
        .into();
    items.extend(scene::layout(&node, area, fonts));
}

/// The row a held Layout widget would land on: the one whose centre is nearest
/// to `y` in a column of `len` rows.
fn layout_target_at(y: f32, len: usize) -> usize {
    if len == 0 {
        return 0;
    }
    let centre = WIDGET_ROWS_Y as f32 + WIDGET_ROW_H as f32 / 2.0;
    let idx = ((y - centre) / WIDGET_ROW_STRIDE as f32).round();
    idx.clamp(0.0, (len - 1) as f32) as usize
}

fn fmt_hz(h: f32) -> String {
    let s = format!("{h:.2}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

fn fmt_scale(s: f32) -> String {
    let v = format!("{s:.3}");
    v.trim_end_matches('0').trim_end_matches('.').to_string()
}

fn mode_of(m: &Monitor) -> String {
    if m.w > 0 && m.h > 0 {
        format!("{}x{}@{}", m.w, m.h, fmt_hz(m.refresh))
    } else {
        "preferred".into()
    }
}

fn unique_resolutions(modes: &[String]) -> Vec<(u32, u32)> {
    let mut out: Vec<(u32, u32)> = Vec::new();
    for mode in modes {
        let Some((wh, _)) = mode.split_once('@') else {
            continue;
        };
        let Some((w, h)) = wh.split_once('x') else {
            continue;
        };
        let (Ok(w), Ok(h)) = (w.parse::<u32>(), h.parse::<u32>()) else {
            continue;
        };
        if !out.contains(&(w, h)) {
            out.push((w, h));
        }
    }
    out.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.cmp(&a.1)));
    out
}

fn mode_for_resolution(modes: &[String], w: u32, h: u32, near: f32) -> Option<String> {
    let mut best: Option<(f32, String)> = None;
    for mode in modes {
        let Some((wh, rest)) = mode.split_once('@') else {
            continue;
        };
        let Some((mw, mh)) = wh.split_once('x') else {
            continue;
        };
        let (Ok(mw), Ok(mh)) = (mw.parse::<u32>(), mh.parse::<u32>()) else {
            continue;
        };
        if mw != w || mh != h {
            continue;
        }
        let hz: f32 = rest.trim_end_matches("Hz").parse().unwrap_or(0.0);
        let dist = (hz - near).abs();
        if best.as_ref().is_none_or(|(d, _)| dist < *d) {
            best = Some((dist, format!("{w}x{h}@{}", rest.trim_end_matches("Hz"))));
        }
    }
    best.map(|(_, m)| m)
}

fn run_hypr_eval(expr: &str) {
    let _ = Command::new("hyprctl")
        .args(["eval", expr])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status();
}

fn run_monitor(m: &Monitor, mode: &str, pos: (i32, i32), scale: f32) {
    let lua = format!(
        "hl.monitor({{ output = \"{}\", mode = \"{}\", position = \"{}x{}\", scale = \"{}\" }})",
        m.name,
        mode,
        pos.0,
        pos.1,
        fmt_scale(scale)
    );
    run_hypr_eval(&lua);
}

fn persist_displays() {
    std::thread::spawn(|| {
        std::thread::sleep(Duration::from_millis(500));
        write_monitor_config();
    });
}

/// Regenerate ~/.config/hypr/monitors.lua from the compositor's live state —
/// the same generated file the QML Displays page wrote.
fn write_monitor_config() {
    let Ok(out) = Command::new("hyprctl")
        .args(["-j", "monitors", "all"])
        .output()
    else {
        return;
    };
    let Ok(v) = serde_json::from_slice::<serde_json::Value>(&out.stdout) else {
        return;
    };
    let Some(arr) = v.as_array() else { return };
    let mut text = String::from(
        "-- Monitor configuration.\n\
         --\n\
         -- Managed by the pilo settings app (Displays). It can be edited by hand;\n\
         -- it is rewritten when monitors are arranged, or their resolution, scale\n\
         -- or refresh rate is changed. hyprland.lua loads it with require().\n\
         --\n\
         -- Fields match hl.monitor(): output, mode (\"WxH@Hz\"), position (\"XxY\"\n\
         -- logical layout coords), scale (\"auto\" or a number), and\n\
         -- disabled = true for outputs switched off in the Displays page.\n\
         return {\n",
    );
    for m in arr {
        let name = m["name"].as_str().unwrap_or("");
        if name.is_empty() {
            continue;
        }
        let disabled = m["disabled"].as_bool().unwrap_or(false);
        let w = m["width"].as_u64().unwrap_or(0);
        let h = m["height"].as_u64().unwrap_or(0);
        let hz = m["refreshRate"].as_f64().unwrap_or(0.0) as f32;
        let x = m["x"].as_i64().unwrap_or(0);
        let y = m["y"].as_i64().unwrap_or(0);
        let scale = m["scale"].as_f64().unwrap_or(1.0) as f32;
        if disabled {
            text.push_str(&format!(
                "    {{ output = \"{name}\", mode = \"preferred\", position = \"0x0\", scale = \"auto\", disabled = true }},\n"
            ));
        } else {
            text.push_str(&format!(
                "    {{ output = \"{name}\", mode = \"{w}x{h}@{}\", position = \"{x}x{y}\", scale = \"{}\" }},\n",
                fmt_hz(hz),
                fmt_scale(scale)
            ));
        }
    }
    text.push_str("}\n");
    if let Some(home) = std::env::var_os("HOME") {
        let path = std::path::PathBuf::from(home).join(".config/hypr/monitors.lua");
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::write(path, text);
    }
}

const SEARCH_INDEX: &[(&str, usize)] = &[
    ("Chrome", 0),
    ("Shape", 0),
    ("Edge", 0),
    ("Opacity", 0),
    ("Rounding", 0),
    ("Attach to screen edges", 0),
    ("Auto-hide", 0),
    ("Auto-hide delay", 0),
    ("Float over windows", 0),
    ("Theme", 1),
    ("Palette", 1),
    ("24-hour clock", 2),
    ("Bar shows", 2),
    ("Short weekday", 2),
    ("Week starts Monday", 2),
    ("Week numbers", 2),
    ("Swedish holidays", 2),
    ("Holiday name in footer", 2),
    ("Motion", 3),
    ("Animations", 3),
    ("Layout", 4),
    ("Widgets", 4),
    ("Launcher", 5),
    ("Sort results", 5),
    ("File search", 5),
    ("System", 6),
    ("Power profile", 6),
    ("Battery", 6),
    ("Balanced", 6),
    ("Performance", 6),
    ("Displays", 7),
    ("Monitors", 7),
    ("Resolution", 7),
    ("Scale", 7),
    ("Refresh rate", 7),
    ("Settings file", 8),
    ("Backup", 8),
    ("Restore", 8),
    ("Reset", 8),
    ("About", 9),
    ("Version", 9),
];

fn search_results(query: &str) -> Vec<(&'static str, usize)> {
    let q = query.to_lowercase();
    if q.is_empty() {
        return Vec::new();
    }
    let mut out: Vec<(&'static str, usize)> = SEARCH_INDEX
        .iter()
        .filter(|(label, _)| label.to_lowercase().contains(&q))
        .copied()
        .collect();
    out.truncate(10);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mon(w: i32, h: i32, hz: f32) -> Monitor {
        Monitor {
            id: 0,
            name: "DP-1".into(),
            description: String::new(),
            x: 0,
            y: 0,
            w,
            h,
            refresh: hz,
            scale: 1.0,
            focused: true,
            active_workspace: 1,
            active_workspace_name: "1".into(),
            disabled: false,
            modes: vec![
                "2560x1440@59.95Hz".into(),
                "2560x1440@120.00Hz".into(),
                "1920x1080@60.00Hz".into(),
            ],
        }
    }

    #[test]
    fn display_formatting_and_modes() {
        assert_eq!(fmt_hz(59.998), "60");
        assert_eq!(fmt_hz(59.951), "59.95");
        assert_eq!(fmt_scale(1.25), "1.25");
        assert_eq!(mode_of(&mon(2560, 1440, 59.998)), "2560x1440@60");
        let res = unique_resolutions(&mon(0, 0, 0.0).modes);
        assert_eq!(res, vec![(2560, 1440), (1920, 1080)]);
        assert_eq!(
            mode_for_resolution(&mon(0, 0, 0.0).modes, 2560, 1440, 60.0).as_deref(),
            Some("2560x1440@59.95")
        );
    }

    #[test]
    fn settings_search_finds_pages() {
        assert!(search_results("disp").iter().any(|(_, c)| *c == 7));
        assert!(search_results("power").iter().any(|(_, c)| *c == 6));
        assert!(search_results("").is_empty());
    }

    #[test]
    fn layout_drag_targets_the_nearest_row() {
        assert_eq!(layout_target_at(0.0, 5), 0);
        assert_eq!(layout_target_at(98.0, 5), 0);
        assert_eq!(layout_target_at(124.0, 5), 1);
        assert_eq!(layout_target_at(202.0, 5), 4);
        assert_eq!(layout_target_at(10_000.0, 5), 4);
        assert_eq!(layout_target_at(98.0, 1), 0);
        assert_eq!(layout_target_at(98.0, 0), 0);
    }
}

fn logical_size(m: &Monitor) -> (f32, f32) {
    (
        (m.w as f32 / m.scale.max(0.1)).max(1.0),
        (m.h as f32 / m.scale.max(0.1)).max(1.0),
    )
}

fn fit_map(app: &AppState, area: Rect, pos: impl Fn(usize) -> (f32, f32)) -> Option<CanvasMap> {
    let mut min_x = f32::MAX;
    let mut min_y = f32::MAX;
    let mut max_x = f32::MIN;
    let mut max_y = f32::MIN;
    for (i, m) in app.model.comp.monitors.iter().enumerate() {
        if m.disabled {
            continue;
        }
        let (x, y) = pos(i);
        let (w, h) = logical_size(m);
        min_x = min_x.min(x);
        min_y = min_y.min(y);
        max_x = max_x.max(x + w);
        max_y = max_y.max(y + h);
    }
    if !min_x.is_finite() || max_x <= min_x || max_y <= min_y {
        return None;
    }
    let bw = max_x - min_x;
    let bh = max_y - min_y;
    let scale = ((area.w as f32 - 16.0) / bw)
        .min((area.h as f32 - 16.0) / bh)
        .max(0.0001);
    let ox = area.x as f32 + (area.w as f32 - bw * scale) / 2.0 - min_x * scale;
    let oy = area.y as f32 + (area.h as f32 - bh * scale) / 2.0 - min_y * scale;
    Some(CanvasMap {
        area,
        ox,
        oy,
        scale,
    })
}

/// Fit the drawn layout into the canvas while keeping the held monitor's
/// centre at the screen point the drag started from.
fn drag_view_map(app: &AppState, d: &DisplayDrag, area: Rect) -> CanvasMap {
    let Some(fit) = fit_map(app, area, |i| d.shown_position(i)) else {
        return d.map;
    };
    let Some(m) = app.model.comp.monitors.get(d.idx) else {
        return fit;
    };
    let (w, h) = logical_size(m);
    let ax = d.pos.0 as f32 + w / 2.0;
    let ay = d.pos.1 as f32 + h / 2.0;
    let anchor_x = d.map.ox + ax * d.map.scale;
    let anchor_y = d.map.oy + ay * d.map.scale;
    CanvasMap {
        area,
        ox: anchor_x - ax * fit.scale,
        oy: anchor_y - ay * fit.scale,
        scale: fit.scale,
    }
}

fn canvas_map(app: &AppState, x: u32, right: u32) -> Option<CanvasMap> {
    fit_map(app, Rect::new(x, 60, right.saturating_sub(x), 180), |i| {
        let m = &app.model.comp.monitors[i];
        (m.x as f32, m.y as f32)
    })
}

fn enabled_positions(app: &AppState) -> Vec<(usize, (i32, i32))> {
    app.model
        .comp
        .monitors
        .iter()
        .enumerate()
        .filter(|(_, m)| !m.disabled)
        .map(|(i, m)| (i, (m.x, m.y)))
        .collect()
}

fn monitor_rect_at(app: &AppState, i: usize, pos: (i32, i32)) -> (f32, f32, f32, f32) {
    let Some(m) = app.model.comp.monitors.get(i) else {
        return (0.0, 0.0, 0.0, 0.0);
    };
    let (w, h) = logical_size(m);
    (pos.0 as f32, pos.1 as f32, w, h)
}

fn rects_overlap(a: (f32, f32, f32, f32), b: (f32, f32, f32, f32)) -> bool {
    a.0 < b.0 + b.2 && a.0 + a.2 > b.0 && a.1 < b.1 + b.3 && a.1 + a.3 > b.1
}

/// The smallest move that takes `a` off `b`, along the side `a` is nearest
/// to. A left neighbour goes left, a right neighbour right, and so on.
fn escape(a: (f32, f32, f32, f32), b: (f32, f32, f32, f32)) -> (i32, i32) {
    let dx = (b.0 + b.2 / 2.0) - (a.0 + a.2 / 2.0);
    let dy = (b.1 + b.3 / 2.0) - (a.1 + a.3 / 2.0);
    if dx.abs() >= dy.abs() {
        if dx >= 0.0 {
            (-((a.0 + a.2 - b.0).ceil() as i32), 0)
        } else {
            ((b.0 + b.2 - a.0).ceil() as i32, 0)
        }
    } else if dy >= 0.0 {
        (0, -((a.1 + a.3 - b.1).ceil() as i32))
    } else {
        (0, (b.1 + b.3 - a.1).ceil() as i32)
    }
}

fn room_layout(
    sizes: &[(usize, (f32, f32))],
    idx: usize,
    pos: (i32, i32),
    base: &[(usize, (i32, i32))],
) -> Vec<(usize, (i32, i32))> {
    let size = |i: usize| {
        sizes
            .iter()
            .find(|(si, _)| *si == i)
            .map(|(_, s)| *s)
            .unwrap_or((1.0, 1.0))
    };
    let rect = |i: usize, p: (i32, i32)| {
        let (w, h) = size(i);
        (p.0 as f32, p.1 as f32, w, h)
    };
    let mut out = base.to_vec();
    let held = rect(idx, pos);
    for _ in 0..8 {
        let mut moved = false;
        for k in 0..out.len() {
            let (i, p) = out[k];
            if i == idx {
                continue;
            }
            let r = rect(i, p);
            if rects_overlap(r, held) {
                let (dx, dy) = escape(r, held);
                out[k].1 = (p.0 + dx, p.1 + dy);
                moved = true;
            }
        }
        for a in 0..out.len() {
            if out[a].0 == idx {
                continue;
            }
            for b in 0..out.len() {
                if a == b || out[b].0 == idx {
                    continue;
                }
                let ra = rect(out[a].0, out[a].1);
                let rb = rect(out[b].0, out[b].1);
                if rects_overlap(ra, rb) {
                    let (dx, dy) = escape(rb, ra);
                    if dx != 0 || dy != 0 {
                        out[b].1 = (out[b].1 .0 + dx, out[b].1 .1 + dy);
                        moved = true;
                    }
                }
            }
        }
        if !moved {
            break;
        }
    }
    out
}

fn move_sequence(app: &AppState, moved: &[(usize, (i32, i32))]) -> Vec<(usize, (i32, i32))> {
    let sizes: Vec<(usize, (f32, f32))> = app
        .model
        .comp
        .monitors
        .iter()
        .enumerate()
        .filter(|(_, m)| !m.disabled)
        .map(|(i, m)| (i, logical_size(m)))
        .collect();
    layout_steps(&sizes, &enabled_positions(app), moved)
}

fn layout_steps(
    sizes: &[(usize, (f32, f32))],
    cur: &[(usize, (i32, i32))],
    moved: &[(usize, (i32, i32))],
) -> Vec<(usize, (i32, i32))> {
    let size = |i: usize| {
        sizes
            .iter()
            .find(|(si, _)| *si == i)
            .map(|(_, s)| *s)
            .unwrap_or((1.0, 1.0))
    };
    let rect = |i: usize, p: (i32, i32)| {
        let (w, h) = size(i);
        (p.0 as f32, p.1 as f32, w, h)
    };
    let clashes = |k: usize, t: (i32, i32), cur: &[(usize, (i32, i32))]| {
        let tr = rect(k, t);
        cur.iter()
            .any(|(j, p)| *j != k && rects_overlap(rect(*j, *p), tr))
    };

    let mut cur = cur.to_vec();
    let mut remaining = moved.to_vec();
    let mut staged: Vec<usize> = Vec::new();
    let mut out = Vec::new();
    while !remaining.is_empty() {
        let mut progress = false;
        let mut idx = 0;
        while idx < remaining.len() {
            let (k, t) = remaining[idx];
            if !clashes(k, t, &cur) {
                out.push((k, t));
                if let Some(e) = cur.iter_mut().find(|(ci, _)| *ci == k) {
                    e.1 = t;
                }
                remaining.remove(idx);
                progress = true;
            } else {
                idx += 1;
            }
        }
        if progress {
            continue;
        }
        // Every remaining destination is occupied by a display that has not
        // moved yet: park the first one beyond the whole layout, then retry.
        let Some(pos) = remaining.iter().position(|(k, _)| !staged.contains(k)) else {
            break;
        };
        let k = remaining[pos].0;
        let mut right = f32::MIN;
        let mut top = f32::MAX;
        for (j, p) in &cur {
            let (w, _h) = size(*j);
            right = right.max(p.0 as f32 + w);
            top = top.min(p.1 as f32);
        }
        for (j, t) in &remaining {
            let (w, _) = size(*j);
            right = right.max(t.0 as f32 + w);
        }
        let stage = (right.ceil() as i32 + 64, top as i32);
        out.push((k, stage));
        if let Some(e) = cur.iter_mut().find(|(ci, _)| *ci == k) {
            e.1 = stage;
        }
        staged.push(k);
    }
    out
}

fn make_room(
    app: &AppState,
    idx: usize,
    pos: (i32, i32),
    base: &[(usize, (i32, i32))],
) -> Vec<(usize, (i32, i32))> {
    let sizes: Vec<(usize, (f32, f32))> = app
        .model
        .comp
        .monitors
        .iter()
        .enumerate()
        .filter(|(_, m)| !m.disabled)
        .map(|(i, m)| (i, logical_size(m)))
        .collect();
    room_layout(&sizes, idx, pos, base)
}

fn snap(value: f32, candidates: &[f32], threshold: f32) -> f32 {
    let mut best = value;
    let mut dist = threshold;
    for c in candidates {
        let d = (*c - value).abs();
        if d < dist {
            dist = d;
            best = *c;
        }
    }
    best
}

fn magnetic(
    app: &AppState,
    idx: usize,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    threshold: f32,
) -> (i32, i32) {
    let mut xs = vec![0.0];
    let mut ys = vec![0.0];
    for (i, o) in app.model.comp.monitors.iter().enumerate() {
        if i == idx || o.disabled {
            continue;
        }
        let (ow, oh) = logical_size(o);
        let ox = o.x as f32;
        let oy = o.y as f32;
        xs.extend([ox, ox + ow, ox - w, ox + ow - w, ox + ow / 2.0 - w / 2.0]);
        ys.extend([oy, oy + oh, oy - h, oy + oh - h, oy + oh / 2.0 - h / 2.0]);
    }
    (
        snap(x, &xs, threshold).round() as i32,
        snap(y, &ys, threshold).round() as i32,
    )
}

fn resolve_overlap(
    app: &AppState,
    idx: usize,
    mut x: i32,
    mut y: i32,
    w: f32,
    h: f32,
) -> (i32, i32) {
    for _ in 0..6 {
        let mut moved = false;
        for (i, o) in app.model.comp.monitors.iter().enumerate() {
            if i == idx || o.disabled {
                continue;
            }
            let (ow, oh) = logical_size(o);
            let (ox, oy) = (o.x, o.y);
            if (x as f32) < ox as f32 + ow
                && (x as f32 + w) > ox as f32
                && (y as f32) < oy as f32 + oh
                && (y as f32 + h) > oy as f32
            {
                let right = (ox as f32 + ow - x as f32).round() as i32;
                let left = (x as f32 + w - ox as f32).round() as i32;
                let down = (oy as f32 + oh - y as f32).round() as i32;
                let up = (y as f32 + h - oy as f32).round() as i32;
                let choice = [(right, 1, 0), (left, -1, 0), (down, 0, 1), (up, 0, -1)]
                    .into_iter()
                    .filter(|(d, _, _)| *d > 0)
                    .min_by_key(|(d, _, _)| *d);
                if let Some((d, dx, dy)) = choice {
                    x += dx * d;
                    y += dy * d;
                    moved = true;
                }
            }
        }
        if !moved {
            break;
        }
    }
    (x, y)
}

#[cfg(test)]
mod snap_tests {
    use super::*;

    #[test]
    fn snaps_only_within_the_threshold() {
        assert_eq!(snap(647.0, &[600.0, 640.0, 0.0], 10.0), 640.0);
        assert_eq!(snap(647.0, &[600.0, 640.0, 0.0], 3.0), 647.0);
        assert_eq!(snap(5.0, &[0.0], 10.0), 0.0);
    }

    #[test]
    fn held_monitor_opens_a_gap_between_neighbours() {
        let sizes = [
            (0, (1000.0, 1000.0)),
            (1, (1000.0, 1000.0)),
            (2, (1000.0, 1000.0)),
        ];
        let base = [(0, (0, 0)), (1, (1000, 0))];
        let out = room_layout(&sizes, 2, (500, 0), &base);
        let pos = |i: usize| out.iter().find(|(oi, _)| *oi == i).unwrap().1;
        assert_eq!(pos(0), (-500, 0));
        assert_eq!(pos(1), (1500, 0));
    }

    #[test]
    fn escape_picks_the_near_side() {
        let held = (2000.0, 0.0, 2560.0, 1440.0);
        let left = (0.0, 0.0, 2560.0, 1440.0);
        let right = (4000.0, 0.0, 2560.0, 1440.0);
        assert_eq!(escape(left, held), (-560, 0));
        assert_eq!(escape(right, held), (560, 0));
    }

    #[test]
    fn move_steps_never_overlap() {
        let sizes = [(0, (1000.0, 1000.0)), (1, (1000.0, 1000.0))];
        let cur = [(0, (0, 0)), (1, (1000, 0))];
        let moved = [(0, (1000, 0)), (1, (0, 0))];
        let steps = layout_steps(&sizes, &cur, &moved);
        let rect = |p: (i32, i32)| (p.0 as f32, p.1 as f32, 1000.0, 1000.0);
        let mut state = cur.to_vec();
        for (i, p) in &steps {
            for (j, q) in &state {
                if j != i {
                    assert!(
                        !rects_overlap(rect(*p), rect(*q)),
                        "moving {i} to {p:?} would overlap {j} at {q:?}"
                    );
                }
            }
            if let Some(e) = state.iter_mut().find(|(si, _)| si == i) {
                e.1 = *p;
            }
        }
        for (i, p) in &moved {
            assert_eq!(state.iter().find(|(si, _)| si == i).unwrap().1, *p);
        }
        assert!(steps.len() > moved.len(), "a swap needs a staging move");
    }

    #[test]
    fn moves_into_free_space_take_one_step() {
        let sizes = [(0, (1000.0, 1000.0)), (1, (1000.0, 1000.0))];
        let cur = [(0, (0, 0)), (1, (2000, 0))];
        let moved = [(0, (1000, 0))];
        assert_eq!(layout_steps(&sizes, &cur, &moved), moved.to_vec());
    }
}
