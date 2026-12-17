//! Monitor arrangement shared by the settings window's Displays page and the
//! full-screen arrange overlay: the canvas transform, the drag state machine
//! (snapping, hold-to-make-room, gap placement), the never-overlapping
//! commit, the ordered `hyprctl eval` apply and the monitors.lua rewrite.

use std::process::Command;
use std::time::{Duration, Instant};

use crate::app::AppState;
use crate::services::compositor::Monitor;
use crate::ui::render::fb::Rect;

#[derive(Clone, Copy)]
pub struct CanvasMap {
    pub area: Rect,
    pub ox: f32,
    pub oy: f32,
    pub scale: f32,
}

impl CanvasMap {
    pub fn rect(self, x: f32, y: f32, w: f32, h: f32) -> Rect {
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

pub struct DisplayDrag {
    pub idx: usize,
    /// The dragged monitor's name: the index shifts when an earlier output
    /// unplugs, the name does not.
    pub name: String,
    pub start_pointer: (f32, f32),
    pub start_pos: (i32, i32),
    pub pos: (i32, i32),
    /// The canvas transform when the drag began; the pointer keeps mapping
    /// through this even if the view zooms out to show monitors making room.
    pub map: CanvasMap,
    /// Every enabled monitor's position at the start, used to restore them
    /// after a held monitor moves away.
    pub base: Vec<(usize, (i32, i32))>,
    /// The positions actually drawn, eased toward the current targets.
    pub shown: Vec<(usize, (f32, f32))>,
    /// When and where the pointer started resting on another display.
    pub held: Option<(Instant, (i32, i32))>,
    /// Positions that make room for this monitor; empty when nothing is held.
    pub push: Vec<(usize, (i32, i32))>,
    pub anim_at: Instant,
}

impl DisplayDrag {
    pub fn target(&self, i: usize) -> (i32, i32) {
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

    pub fn shown_position(&self, i: usize) -> (f32, f32) {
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

pub fn fmt_hz(h: f32) -> String {
    let s = format!("{h:.2}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

pub fn fmt_scale(s: f32) -> String {
    let v = format!("{s:.3}");
    v.trim_end_matches('0').trim_end_matches('.').to_string()
}

pub fn mode_of(m: &Monitor) -> String {
    if m.w > 0 && m.h > 0 {
        format!("{}x{}@{}", m.w, m.h, fmt_hz(m.refresh))
    } else {
        "preferred".into()
    }
}

pub fn run_hypr_eval(expr: &str) {
    let _ = Command::new("hyprctl")
        .args(["eval", expr])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status();
}

pub fn run_monitor(m: &Monitor, mode: &str, pos: (i32, i32), scale: f32) {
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

pub fn persist_displays() {
    std::thread::spawn(|| {
        std::thread::sleep(Duration::from_millis(500));
        write_monitor_config();
    });
}

/// Regenerate ~/.config/hypr/monitors.lua from the compositor's live state —
/// the same generated file the QML Displays page wrote.
pub fn write_monitor_config() {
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

pub fn logical_size(m: &Monitor) -> (f32, f32) {
    (
        (m.w as f32 / m.scale.max(0.1)).max(1.0),
        (m.h as f32 / m.scale.max(0.1)).max(1.0),
    )
}

pub fn fit_map(app: &AppState, area: Rect, pos: impl Fn(usize) -> (f32, f32)) -> Option<CanvasMap> {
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
pub fn drag_view_map(app: &AppState, d: &DisplayDrag, area: Rect) -> CanvasMap {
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

pub fn enabled_positions(app: &AppState) -> Vec<(usize, (i32, i32))> {
    app.model
        .comp
        .monitors
        .iter()
        .enumerate()
        .filter(|(_, m)| !m.disabled)
        .map(|(i, m)| (i, (m.x, m.y)))
        .collect()
}

pub fn monitor_rect_at(app: &AppState, i: usize, pos: (i32, i32)) -> (f32, f32, f32, f32) {
    let Some(m) = app.model.comp.monitors.get(i) else {
        return (0.0, 0.0, 0.0, 0.0);
    };
    let (w, h) = logical_size(m);
    (pos.0 as f32, pos.1 as f32, w, h)
}

pub fn rects_overlap(a: (f32, f32, f32, f32), b: (f32, f32, f32, f32)) -> bool {
    a.0 < b.0 + b.2 && a.0 + a.2 > b.0 && a.1 < b.1 + b.3 && a.1 + a.3 > b.1
}

/// The smallest move that takes `a` off `b`, along the side `a` is nearest
/// to. A left neighbour goes left, a right neighbour right, and so on.
pub fn escape(a: (f32, f32, f32, f32), b: (f32, f32, f32, f32)) -> (i32, i32) {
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

pub fn room_layout(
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

pub fn move_sequence(app: &AppState, moved: &[(usize, (i32, i32))]) -> Vec<(usize, (i32, i32))> {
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

pub fn layout_steps(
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

pub fn make_room(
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

pub fn snap(value: f32, candidates: &[f32], threshold: f32) -> f32 {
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

pub fn magnetic(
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

pub fn resolve_overlap(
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

pub fn unique_resolutions(modes: &[String]) -> Vec<(u32, u32)> {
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

pub fn mode_for_resolution(modes: &[String], w: u32, h: u32, near: f32) -> Option<String> {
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

/// The display edits, shared by the window and the settings sidebar. Each
/// returns the one-line notice to show (empty when nothing changed).
pub fn display_toggle_op(app: &mut AppState, i: usize) -> String {
    let Some(m) = app.model.comp.monitors.get(i).cloned() else {
        return String::new();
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
            return "At least one display must stay enabled.".into();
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
    let notice = format!(
        "{} {}.",
        m.name,
        if m.disabled { "enabled" } else { "disabled" }
    );
    app.dirty_all();
    persist_displays();
    notice
}

pub fn display_resolution_op(app: &mut AppState, i: usize) -> String {
    let Some(m) = app.model.comp.monitors.get(i).cloned() else {
        return String::new();
    };
    if m.disabled {
        return "Enable the display before changing its resolution.".into();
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
    let notice = format!("{} set to {}×{}.", m.name, next.0, next.1);
    app.dirty_all();
    persist_displays();
    notice
}

pub fn display_scale_op(app: &mut AppState, i: usize) -> String {
    let Some(m) = app.model.comp.monitors.get(i).cloned() else {
        return String::new();
    };
    if m.disabled {
        return "Enable the display before changing its scale.".into();
    }
    let scales = [1.0f32, 1.25, 1.5, 2.0];
    let cur = scales
        .iter()
        .position(|s| (s - m.scale).abs() < 0.01)
        .unwrap_or(0);
    let next = scales[(cur + 1) % scales.len()];
    run_monitor(&m, &mode_of(&m), (m.x, m.y), next);
    let notice = format!("{} scale set to {}×.", m.name, fmt_scale(next));
    app.dirty_all();
    persist_displays();
    notice
}

pub fn display_reset_op(app: &mut AppState, i: usize) -> String {
    let Some(m) = app.model.comp.monitors.get(i).cloned() else {
        return String::new();
    };
    let lua = format!(
        "hl.monitor({{ output = \"{}\", mode = \"preferred\", position = \"auto\", scale = \"auto\" }})",
        m.name
    );
    run_hypr_eval(&lua);
    let notice = format!("{} reset to its preferred mode.", m.name);
    app.dirty_all();
    persist_displays();
    notice
}

#[cfg(test)]
mod snap_tests {
    use super::*;

    #[test]
    pub fn snaps_only_within_the_threshold() {
        assert_eq!(snap(647.0, &[600.0, 640.0, 0.0], 10.0), 640.0);
        assert_eq!(snap(647.0, &[600.0, 640.0, 0.0], 3.0), 647.0);
        assert_eq!(snap(5.0, &[0.0], 10.0), 0.0);
    }

    #[test]
    pub fn held_monitor_opens_a_gap_between_neighbours() {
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
    pub fn escape_picks_the_near_side() {
        let held = (2000.0, 0.0, 2560.0, 1440.0);
        let left = (0.0, 0.0, 2560.0, 1440.0);
        let right = (4000.0, 0.0, 2560.0, 1440.0);
        assert_eq!(escape(left, held), (-560, 0));
        assert_eq!(escape(right, held), (560, 0));
    }

    #[test]
    pub fn move_steps_never_overlap() {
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
    pub fn moves_into_free_space_take_one_step() {
        let sizes = [(0, (1000.0, 1000.0)), (1, (1000.0, 1000.0))];
        let cur = [(0, (0, 0)), (1, (2000, 0))];
        let moved = [(0, (1000, 0))];
        assert_eq!(layout_steps(&sizes, &cur, &moved), moved.to_vec());
    }
}

impl DisplayDrag {
    /// Begin dragging monitor `i` from pointer `(x, y)` over the canvas `map`.
    pub fn start(app: &AppState, i: usize, x: f32, y: f32, map: CanvasMap) -> Option<Self> {
        let m = app.model.comp.monitors.get(i)?;
        if m.disabled {
            return None;
        }
        let base = enabled_positions(app);
        let shown = base
            .iter()
            .map(|(i, (x, y))| (*i, (*x as f32, *y as f32)))
            .collect();
        Some(DisplayDrag {
            idx: i,
            name: m.name.clone(),
            start_pointer: (x, y),
            start_pos: (m.x, m.y),
            pos: (m.x, m.y),
            map,
            base,
            shown,
            held: None,
            push: Vec::new(),
            anim_at: Instant::now(),
        })
    }

    /// The dragged monitor is no longer at its index (unplugged, or an
    /// earlier one was and the list shifted).
    pub fn gone(&self, app: &AppState) -> bool {
        app.model
            .comp
            .monitors
            .get(self.idx)
            .is_none_or(|m| m.name != self.name)
    }

    pub fn motion(&mut self, app: &AppState, x: f32, y: f32) {
        let d = self;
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
    }

    /// Ease displayed positions toward their targets and start making room
    /// once the held monitor has been resting over the layout for a second.
    /// True while something is still moving (the surface must repaint).
    pub fn animate(&mut self, app: &AppState) -> bool {
        let d = self;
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
        moving
    }

    /// Drop: resolve overlaps, apply the moves in an order that never
    /// overlaps, and schedule the monitors.lua rewrite. Returns the notice
    /// to show, or `None` when nothing moved.
    pub fn finish(self, app: &AppState) -> Option<String> {
        let d = self;
        if d.gone(app) {
            return None;
        }
        let m = app.model.comp.monitors.get(d.idx).cloned()?;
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
            return None;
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
        persist_displays();
        Some(if pushed.is_empty() {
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
        })
    }
}
