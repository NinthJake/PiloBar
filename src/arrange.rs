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
    pub fn a_stranded_monitor_slides_back_against_the_drop() {
        let sizes = [
            (0, (1000.0, 1000.0)),
            (1, (1000.0, 1000.0)),
            (2, (1000.0, 1000.0)),
        ];
        // 0 and 1 side by side; 2 was dropped well clear of them.
        let layout = [(0, (0, 0)), (1, (1000, 0)), (2, (2600, 0))];
        assert_eq!(pieces(&sizes, &layout).len(), 2);
        let out = close_gaps(&sizes, &layout, 1);
        assert_eq!(pieces(&sizes, &out).len(), 1);
        assert_eq!(out.iter().find(|(i, _)| *i == 2).unwrap().1, (2000, 0));
        assert_eq!(out.iter().find(|(i, _)| *i == 1).unwrap().1, (1000, 0));
    }

    #[test]
    pub fn a_diagonal_stray_shares_a_border_not_a_corner() {
        let sizes = [(0, (1000.0, 1000.0)), (1, (1000.0, 1000.0))];
        let layout = [(0, (0, 0)), (1, (1500, 1500))];
        let out = close_gaps(&sizes, &layout, 0);
        assert_eq!(pieces(&sizes, &out).len(), 1);
    }

    #[test]
    pub fn a_corner_contact_is_slid_into_a_shared_border() {
        // The T55 case: 1600x900 dropped at 1600,900 against a 1600x900
        // monitor at 3200,0 — one corner touches, no border is shared.
        let sizes = [(0, (1600.0, 900.0)), (1, (1600.0, 900.0))];
        let layout = [(0, (1600, 900)), (1, (3200, 0))];
        assert_eq!(pieces(&sizes, &layout).len(), 2, "a corner is not a link");
        let out = close_gaps(&sizes, &layout, 0);
        assert_eq!(pieces(&sizes, &out).len(), 1);
    }

    #[test]
    pub fn normalise_puts_the_top_left_at_the_origin() {
        let mut l = [(0, (3200, 400)), (1, (4800, 900))];
        normalise(&mut l);
        assert_eq!(l, [(0, (0, 0)), (1, (1600, 500))]);
    }

    #[test]
    pub fn a_connected_layout_is_left_alone() {
        let sizes = [(0, (1000.0, 1000.0)), (1, (1000.0, 1000.0))];
        let layout = [(0, (0, 0)), (1, (1000, 400))];
        assert_eq!(close_gaps(&sizes, &layout, 0), layout.to_vec());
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

    /// Drop: resolve overlaps, close any gap the drop opened, apply the moves
    /// in an order that never overlaps, and schedule the monitors.lua rewrite.
    /// Returns what happened, or `None` when nothing moved.
    pub fn finish(self, app: &AppState) -> Option<Dropped> {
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
        let layout = |pos: (i32, i32), pushed: &[(usize, (i32, i32))]| {
            let mut proposed = enabled_positions(app);
            for (i, p) in pushed {
                if let Some(e) = proposed.iter_mut().find(|(ci, _)| ci == i) {
                    e.1 = *p;
                }
            }
            if let Some(e) = proposed.iter_mut().find(|(ci, _)| *ci == d.idx) {
                e.1 = pos;
            }
            proposed
        };
        let mut proposed = layout(pos, &pushed);
        let overlaps = proposed.iter().enumerate().any(|(a, (i, p))| {
            proposed[a + 1..].iter().any(|(j, q)| {
                rects_overlap(monitor_rect_at(app, *i, *p), monitor_rect_at(app, *j, *q))
            })
        });
        if overlaps {
            pos = resolve_overlap(app, d.idx, d.pos.0, d.pos.1, w, h);
            pushed.clear();
            proposed = layout(pos, &pushed);
        }

        if pos == d.start_pos && pushed.is_empty() {
            return None;
        }

        // Every monitor must share a stretch of border with the rest (the
        // pointer cannot cross a gap or a bare corner): slide stranded pieces
        // back against the dropped monitor's piece.
        let sizes: Vec<(usize, (f32, f32))> = app
            .model
            .comp
            .monitors
            .iter()
            .enumerate()
            .filter(|(_, m)| !m.disabled)
            .map(|(i, m)| (i, logical_size(m)))
            .collect();
        if pieces(&sizes, &proposed).len() > 1 {
            proposed = close_gaps(&sizes, &proposed, d.idx);
        }
        let current = enabled_positions(app);
        let diff = |layout: &[(usize, (i32, i32))]| -> Vec<(usize, (i32, i32))> {
            layout
                .iter()
                .filter(|(i, p)| current.iter().any(|(ci, cp)| ci == i && cp != p))
                .copied()
                .collect()
        };
        // What the user did, before the layout is re-centred on the origin.
        let others = diff(&proposed).iter().filter(|(i, _)| *i != d.idx).count();
        // Keep the layout's top-left at 0,0 so positions never drift.
        normalise(&mut proposed);
        let moved = diff(&proposed);
        let final_pos = proposed
            .iter()
            .find(|(i, _)| *i == d.idx)
            .map_or(pos, |(_, p)| *p);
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
        Some(Dropped {
            notice: if others == 0 {
                format!("{} moved to {}x{}.", m.name, final_pos.0, final_pos.1)
            } else {
                format!(
                    "{} moved to {}x{}; {} display{} made room.",
                    m.name,
                    final_pos.0,
                    final_pos.1,
                    others,
                    if others == 1 { "" } else { "s" }
                )
            },
            moved,
        })
    }
}

/// Shift a layout so its top-left corner is at 0,0.
pub fn normalise(layout: &mut [(usize, (i32, i32))]) {
    let min_x = layout.iter().map(|(_, p)| p.0).min().unwrap_or(0);
    let min_y = layout.iter().map(|(_, p)| p.1).min().unwrap_or(0);
    for (_, p) in layout.iter_mut() {
        p.0 -= min_x;
        p.1 -= min_y;
    }
}

/// What a drop did: the line to show and every monitor's committed position.
pub struct Dropped {
    pub notice: String,
    pub moved: Vec<(usize, (i32, i32))>,
}

fn touching(a: (f32, f32, f32, f32), b: (f32, f32, f32, f32)) -> bool {
    let x_over = a.0 < b.0 + b.2 - 0.5 && b.0 < a.0 + a.2 - 0.5;
    let y_over = a.1 < b.1 + b.3 - 0.5 && b.1 < a.1 + a.3 - 0.5;
    let x_edge = (a.0 + a.2 - b.0).abs() <= 0.5 || (b.0 + b.2 - a.0).abs() <= 0.5;
    let y_edge = (a.1 + a.3 - b.1).abs() <= 0.5 || (b.1 + b.3 - a.1).abs() <= 0.5;
    (x_edge && y_over) || (y_edge && x_over)
}

/// The layout's connected pieces: monitors whose edges share a stretch of
/// border are one piece. Each piece lists indices into `pos`.
pub fn pieces(sizes: &[(usize, (f32, f32))], pos: &[(usize, (i32, i32))]) -> Vec<Vec<usize>> {
    let size = |i: usize| {
        sizes
            .iter()
            .find(|(si, _)| *si == i)
            .map(|(_, s)| *s)
            .unwrap_or((1.0, 1.0))
    };
    let rect = |k: usize| {
        let (i, p) = pos[k];
        let (w, h) = size(i);
        (p.0 as f32, p.1 as f32, w, h)
    };
    let mut seen = vec![false; pos.len()];
    let mut out = Vec::new();
    for start in 0..pos.len() {
        if seen[start] {
            continue;
        }
        let mut piece = vec![start];
        seen[start] = true;
        let mut at = 0;
        while at < piece.len() {
            let a = piece[at];
            at += 1;
            for b in 0..pos.len() {
                if !seen[b] && touching(rect(a), rect(b)) {
                    seen[b] = true;
                    piece.push(b);
                }
            }
        }
        out.push(piece);
    }
    out
}

/// Slide every piece that is not the `anchor`'s against it, along the axis
/// that closes the gap, so the layout is one piece again. A piece that cannot
/// move without overlapping something stays where it is.
pub fn close_gaps(
    sizes: &[(usize, (f32, f32))],
    pos: &[(usize, (i32, i32))],
    anchor: usize,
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
    let mut cur = pos.to_vec();
    for _ in 0..8 {
        let ps = pieces(sizes, &cur);
        if ps.len() < 2 {
            break;
        }
        let Some(main) = ps.iter().position(|p| p.iter().any(|&k| cur[k].0 == anchor)) else {
            break;
        };
        let mut progressed = false;
        for (pi, piece) in ps.iter().enumerate() {
            if pi == main {
                continue;
            }
            // The closest pair across the two pieces.
            let mut best: Option<(f32, usize, usize)> = None;
            for &a in piece {
                for &b in &ps[main] {
                    let (ra, rb) = (rect(cur[a].0, cur[a].1), rect(cur[b].0, cur[b].1));
                    let gx = (ra.0 - (rb.0 + rb.2)).max(rb.0 - (ra.0 + ra.2)).max(0.0);
                    let gy = (ra.1 - (rb.1 + rb.3)).max(rb.1 - (ra.1 + ra.3)).max(0.0);
                    let d = gx + gy;
                    if best.is_none_or(|(bd, _, _)| d < bd) {
                        best = Some((d, a, b));
                    }
                }
            }
            let Some((_, a, b)) = best else { continue };
            let (ra, rb) = (rect(cur[a].0, cur[a].1), rect(cur[b].0, cur[b].1));
            let dx = if ra.0 >= rb.0 + rb.2 {
                -(ra.0 - (rb.0 + rb.2))
            } else if rb.0 >= ra.0 + ra.2 {
                rb.0 - (ra.0 + ra.2)
            } else {
                0.0
            }
            .round() as i32;
            let dy = if ra.1 >= rb.1 + rb.3 {
                -(ra.1 - (rb.1 + rb.3))
            } else if rb.1 >= ra.1 + ra.3 {
                rb.1 - (ra.1 + ra.3)
            } else {
                0.0
            }
            .round() as i32;
            // Closing the gap alone can leave only a corner touching, so
            // also try lining the two up along the shared edge.
            let top = (rb.1 - ra.1).round() as i32;
            let bottom = ((rb.1 + rb.3) - (ra.1 + ra.3)).round() as i32;
            let left = (rb.0 - ra.0).round() as i32;
            let right = ((rb.0 + rb.2) - (ra.0 + ra.2)).round() as i32;
            let mut candidates: Vec<(i32, i32)> = vec![(dx, dy)];
            for ay in [top, bottom] {
                candidates.push((dx, ay));
            }
            for ax in [left, right] {
                candidates.push((ax, dy));
            }
            let shifted = |t: (i32, i32)| (ra.0 + t.0 as f32, ra.1 + t.1 as f32, ra.2, ra.3);
            candidates.retain(|t| touching(shifted(*t), rb));
            candidates.sort_by_key(|(x, y)| x.abs() + y.abs());
            for (tx, ty) in candidates {
                let mut next = cur.clone();
                for &k in piece {
                    next[k].1 = (next[k].1 .0 + tx, next[k].1 .1 + ty);
                }
                let clash = next.iter().enumerate().any(|(i, (si, sp))| {
                    next[i + 1..].iter().any(|(sj, sq)| {
                        rects_overlap(rect(*si, *sp), rect(*sj, *sq))
                    })
                });
                if !clash {
                    cur = next;
                    progressed = true;
                    break;
                }
            }
            if progressed {
                break; // re-evaluate the pieces from the new layout
            }
        }
        if !progressed {
            break;
        }
    }
    cur
}
