//! The bar's widgets, built as scene nodes.

use crate::app::AppState;
use crate::config::{self, glyph, Widget, BAR_H};
use crate::model::{weekday_string, Panel, Target};
use crate::ui::anim::Tween;
use crate::ui::components;
use crate::ui::render::font::Family;
use crate::ui::scene::{Frame, ImageNode, Node, Place, RectNode, Row, Stack, TextNode};
use crate::ui::theme;

/// The disc behind a bar button: inside the bar's height, so no edge of the
/// bar cuts it flat (the taskbar's size).
const BAR_DISC: u32 = 28;

/// A round bar button showing one icon glyph, centred on its disc by the ink:
/// the icons are far wider than the advance of the monospace font.
fn status_icon(
    feedback: theme::Feedback,
    glyph: &str,
    target: Target,
    selected: bool,
    base: config::Rgba,
) -> Node {
    components::disc_button(feedback, target, selected, base, BAR_H, BAR_DISC, |ink| {
        let glyph = TextNode::new(glyph)
            .size(config::ICON_SIZE)
            .family(Family::Mono)
            .color(ink)
            .center_ink();
        vec![Frame::new(glyph).size(BAR_H, BAR_H).into()]
    })
}

fn launcher(app: &AppState, idx: usize) -> Node {
    components::disc_button(
        app.bar_feedback(idx, &Target::Launcher),
        Target::Launcher,
        app.model.panel == Some(Panel::Launcher),
        theme::t().on_surface,
        BAR_H,
        BAR_DISC,
        |ink| app.outs[idx].launcher_mark.nodes(BAR_H, ink),
    )
}

fn taskbar(app: &AppState, idx: usize) -> Node {
    let t = theme::t();
    let groups = app.model.task_groups();
    let mut row = Row::new().gap(2);
    let shown = groups.len().min(6);
    for g in 0..shown {
        let group = &groups[g];
        let first = group
            .windows
            .first()
            .and_then(|i| app.model.comp.clients.get(*i));
        let active =
            first.is_some_and(|c| app.model.comp.active.as_deref() == Some(c.address.as_str()));
        let label = group.key.clone();
        let icon = group
            .app
            .and_then(|ai| app.model.apps.get(ai))
            .and_then(|a| app.icons.get(&a.icon, 20))
            .or_else(|| app.icons.get(&label, 20));
        let mut cell = Stack::new().child(RectNode::new().size(30, BAR_H).tag(Target::Taskbar(g)));
        let feedback = app.bar_feedback(idx, &Target::Taskbar(g));
        if let Some(bg) = feedback.veil(t.on_surface) {
            cell = cell.child(
                RectNode::new()
                    .size(28, 28)
                    .radius(theme::SHAPE_FULL)
                    .bg(bg),
            );
        }
        match icon {
            Some(px) => {
                cell = cell.child(ImageNode::new(px).size(20).radius(0.0));
            }
            None => {
                let letter = label
                    .chars()
                    .next()
                    .unwrap_or('?')
                    .to_uppercase()
                    .to_string();
                let chip = Frame::new(
                    TextNode::new(letter)
                        .size(BAR_TEXT)
                        .family(BAR_FACE)
                        .color(t.on_surface)
                        .halign(crate::ui::scene::HAlign::Center),
                )
                .size(18, 18)
                .radius(theme::SHAPE_SM)
                .bg(t.surface_container_high);
                cell = cell.child(chip);
            }
        }
        if active {
            // The focused app's only resting mark: a short accent line.
            cell = cell.child(at(
                RectNode::new()
                    .size(12, 3)
                    .radius(theme::SHAPE_FULL)
                    .bg(t.primary),
                9,
                27,
                30,
            ));
        }
        row = row.child(cell);
    }
    if groups.len() > shown {
        let extra = groups.len() - shown;
        let mut cell =
            Stack::new().child(RectNode::new().size(30, BAR_H).tag(Target::TaskbarOverflow));
        if let Some(bg) = app
            .bar_feedback(idx, &Target::TaskbarOverflow)
            .veil(t.on_surface)
        {
            cell = cell.child(
                RectNode::new()
                    .size(28, 28)
                    .radius(theme::SHAPE_FULL)
                    .bg(bg),
            );
        }
        row = row.child(
            cell.child(
                TextNode::new(format!("+{extra}"))
                    .size(BAR_TEXT)
                    .family(BAR_FACE)
                    .color(t.on_surface),
            ),
        );
    }
    row.into()
}

/// Bar text: the clock's face and size, with digits that all take one advance.
const BAR_TEXT: f32 = theme::TYPE_TITLE_MEDIUM;
const BAR_FACE: Family = Family::SansTabular;

/// An inactive workspace's click cell; the active one is `WS_PILL_EXTRA` wider.
const WS_CELL_W: u32 = 22;
const WS_PILL_EXTRA: u32 = 10;
const WS_GAP: u32 = 1;
/// The active pill: its cell less a pixel a side.
const WS_PILL_W: u32 = WS_CELL_W + WS_PILL_EXTRA - 2;
const WS_PILL_H: u32 = 22;
/// Dot sizes, and how far an empty workspace's dot is from the surface towards
/// the ink. The colour is opaque: a translucent circle is drawn with a rim
/// brighter than its centre.
const WS_DOT_OCCUPIED: u32 = 8;
const WS_DOT_EMPTY: u32 = 6;
const WS_EMPTY_TINT: f32 = 0.35;
/// The clear space over which a dot fades as the pill nears it; touching the
/// pill it is gone, so none is ever seen half cut.
const WS_DOT_FADE: f32 = 4.0;

/// Where one output's active pill is, in cells: 2.5 is half way between the
/// third and fourth dot.
pub struct WsPill {
    ids: Vec<i32>,
    active: i32,
    pos: Tween,
}

impl Default for WsPill {
    fn default() -> Self {
        Self {
            ids: Vec::new(),
            active: 0,
            pos: Tween::out_cubic(0.0, 0.0),
        }
    }
}

impl WsPill {
    /// Follow the row to `ids` and `active`. A switch slides (`dur` 0 is
    /// motion off), and so does a slide already under way when the row changes,
    /// both from where the pill is drawn; the first sight of a row, or a
    /// resting pill's row changing around it, puts it in place at once.
    pub fn sync(&mut self, ids: &[i32], active: i32, dur: f32) {
        if self.ids == ids && self.active == active {
            return;
        }
        let Some(to) = ids.iter().position(|id| *id == active) else {
            // No pill (a named workspace): the next one appears in place.
            self.ids.clear();
            self.active = active;
            return;
        };
        if !self.ids.is_empty() && (self.active != active || self.pos.is_active()) {
            let from = reseat(self.pos.value(), &self.ids, ids);
            self.pos.set(from);
            self.pos.set_duration(dur);
            self.pos.to(to as f32);
        } else {
            self.pos.set(to as f32);
        }
        self.ids = ids.to_vec();
        self.active = active;
    }

    pub fn is_active(&self) -> bool {
        self.pos.is_active()
    }

    /// Advance the slide; true when the pill moved, the landing frame included.
    pub fn step(&mut self, dt: f32) -> bool {
        let before = self.pos.value();
        self.pos.step(dt);
        self.pos.value() != before
    }
}

/// Position `pos` of the row `old` in the row `new`, by the workspaces on
/// either side of it: one that is gone from the row (an empty one, with only
/// occupied ones shown) counts as between its neighbours.
fn reseat(pos: f32, old: &[i32], new: &[i32]) -> f32 {
    let last = old.len() - 1;
    let i = (pos as usize).min(last);
    let seat = |id: i32| match new.iter().position(|n| *n == id) {
        Some(n) => n as f32,
        None => new.iter().filter(|n| **n < id).count() as f32 - 0.5,
    };
    let (a, b) = (seat(old[i]), seat(old[(i + 1).min(last)]));
    (a + (b - a) * (pos - i as f32)).clamp(0.0, (new.len() - 1) as f32)
}

/// How much of a `size`-wide dot at `x` shows beside the pill at `pill_x`.
fn ws_dot_alpha(x: u32, size: u32, pill_x: u32) -> f32 {
    let right = x as i32 - (pill_x + WS_PILL_W) as i32;
    let left = pill_x as i32 - (x + size) as i32;
    (right.max(left) as f32 / WS_DOT_FADE).clamp(0.0, 1.0)
}

/// The workspaces `out_idx`'s row shows, and the one active on it.
pub fn workspace_row(app: &AppState, out_idx: usize) -> (Vec<i32>, i32) {
    let name = &app.outs[out_idx].name;
    let active = app.model.comp.workspace_on(name).unwrap_or(-1);
    let mut ids: Vec<i32> = if crate::settings::occupied_workspaces() {
        let mut v: Vec<i32> = app
            .model
            .comp
            .workspaces
            .iter()
            .filter(|w| w.windows > 0 && w.id >= 1)
            .map(|w| w.id)
            .collect();
        if active >= 1 && !v.contains(&active) {
            v.push(active);
        }
        v.sort();
        v
    } else {
        (1..=10).collect()
    };
    ids.dedup();
    (ids, active)
}

/// The cells' left edges (one more than the cells, the last closing the row's
/// trailing gap) with the pill at `pos`: the cells under it share its extra
/// width, so the row never changes size while it slides.
fn ws_edges(n: usize, pos: Option<f32>) -> Vec<u32> {
    let mut x = 0.0f32;
    let mut edges = vec![0];
    for i in 0..n {
        let weight = pos.map_or(0.0, |p| (1.0 - (i as f32 - p).abs()).max(0.0));
        x += (WS_CELL_W + WS_GAP) as f32 + WS_PILL_EXTRA as f32 * weight;
        edges.push(x.round() as u32);
    }
    edges
}

/// `node` at (`x`, `y`) on a `w`-wide bar-high canvas.
fn at(node: impl Into<Node>, x: u32, y: u32, w: u32) -> Node {
    Frame::new(Place::new(node).at(x as i32, y as i32))
        .size(w, BAR_H)
        .into()
}

fn workspaces(app: &AppState, out_idx: usize) -> Node {
    let t = theme::t();
    let (ids, active) = workspace_row(app, out_idx);
    let here = ids.iter().position(|id| *id == active);
    let pill = &app.outs[out_idx].ws_pill;
    let pos = here.map(|i| {
        if pill.ids == ids && pill.active == active {
            pill.pos.value()
        } else {
            i as f32
        }
    });
    let edges = ws_edges(ids.len(), pos);
    let width = edges[ids.len()].saturating_sub(WS_GAP);
    let pill_x = pos.map(|p| (p * (WS_CELL_W + WS_GAP) as f32).round() as u32 + 1);
    let mut row = Stack::new().child(RectNode::new().size(width, BAR_H));
    for (i, id) in ids.iter().copied().enumerate() {
        let x = edges[i];
        let cell_w = edges[i + 1] - x - WS_GAP;
        let ws = app.model.comp.workspaces.iter().find(|w| w.id == id);
        row = row.child(at(
            RectNode::new()
                .size(cell_w, BAR_H)
                .tag(Target::Workspace(id)),
            x,
            0,
            width,
        ));
        let feedback = app.bar_feedback(out_idx, &Target::Workspace(id));
        if let Some(bg) = feedback.veil(t.on_surface).filter(|_| id != active) {
            row = row.child(at(
                RectNode::new()
                    .size(cell_w, WS_PILL_H)
                    .radius(theme::SHAPE_FULL)
                    .bg(bg),
                x,
                (BAR_H - WS_PILL_H) / 2,
                width,
            ));
        }
        let (size, color) = if ws.is_some_and(|w| w.urgent) {
            (WS_DOT_OCCUPIED, t.error)
        } else if ws.is_some_and(|w| w.windows > 0) {
            (WS_DOT_OCCUPIED, t.on_surface)
        } else {
            (
                WS_DOT_EMPTY,
                theme::mix(t.surface, t.on_surface, WS_EMPTY_TINT),
            )
        };
        let dot_x = x + (cell_w - size) / 2;
        let shown = pill_x.map_or(1.0, |p| ws_dot_alpha(dot_x, size, p));
        if shown > 0.0 {
            row = row.child(at(
                RectNode::new()
                    .size(size, size)
                    .radius(theme::SHAPE_FULL)
                    .bg(config::alpha(color, color[3] as f32 / 255.0 * shown)),
                dot_x,
                (BAR_H - size) / 2,
                width,
            ));
        }
    }
    if let Some(x) = pill_x {
        let feedback = app.bar_feedback(out_idx, &Target::Workspace(active));
        let y = (BAR_H - WS_PILL_H) / 2;
        row = row
            .child(at(
                RectNode::new()
                    .size(WS_PILL_W, WS_PILL_H)
                    .radius(theme::SHAPE_FULL)
                    .bg(feedback.over(t.primary, t.on_primary)),
                x,
                y,
                width,
            ))
            .child(at(
                Frame::new(
                    TextNode::new(active.to_string())
                        .size(BAR_TEXT)
                        .family(BAR_FACE)
                        .color(t.on_primary)
                        .halign(crate::ui::scene::HAlign::Center),
                )
                .size(WS_PILL_W, WS_PILL_H),
                x,
                y,
                width,
            ));
    }
    row.into()
}

fn clock_text(app: &AppState) -> String {
    use config::ClockShow::*;
    match crate::settings::clock_show() {
        Time => app.model.clock.clone(),
        DateTime => format!("{} {}", crate::model::date_iso(), app.model.clock),
        DayTime => format!(
            "{} {}",
            weekday_string(crate::settings::clock_short_day()),
            app.model.clock
        ),
        DayDateTime => format!(
            "{} {} {}",
            weekday_string(crate::settings::clock_short_day()),
            crate::model::date_iso(),
            app.model.clock
        ),
    }
}

fn clock(app: &AppState, idx: usize) -> Node {
    let t = theme::t();
    let text = clock_text(app);
    let w = app
        .fonts
        .measure(BAR_FACE, &text, BAR_TEXT, theme::TRACK_TITLE)
        + 2 * theme::SPACE_MD;
    let mut stack = Stack::new().child(RectNode::new().size(w, BAR_H).tag(Target::Clock));
    if let Some(bg) = app.bar_feedback(idx, &Target::Clock).veil(t.on_surface) {
        stack = stack.child(
            RectNode::new()
                .size(w.saturating_sub(6), 26)
                .radius(theme::SHAPE_FULL)
                .bg(bg),
        );
    }
    stack
        .child(
            TextNode::new(text)
                .size(BAR_TEXT)
                .tracking(theme::TRACK_TITLE)
                .family(BAR_FACE)
                .color(t.on_surface),
        )
        .into()
}

fn network(app: &AppState, idx: usize) -> Node {
    let t = theme::t();
    let g = if app.model.net.wired {
        glyph::ETHERNET
    } else {
        glyph::WIFI
    };
    let base = if app.model.net.connected {
        t.on_surface
    } else {
        t.error
    };
    let selected = app.model.panel == Some(Panel::Dashboard) && !app.settings_side_open();
    let mut node = status_icon(
        app.bar_feedback(idx, &Target::Network),
        g,
        Target::Network,
        selected,
        base,
    );
    if app.model.bt.devices.iter().any(|d| d.connected) {
        node = Stack::new()
            .child(node)
            .child(
                Frame::new(
                    Place::new(
                        RectNode::new()
                            .size(5, 5)
                            .radius(theme::SHAPE_FULL)
                            .bg(t.success),
                    )
                    .at(22, 4),
                )
                .size(32, BAR_H),
            )
            .into();
    }
    node
}

fn sound(app: &AppState, idx: usize) -> Node {
    let g = if app.model.audio.muted || app.model.audio.volume <= 0.001 {
        glyph::VOLUME_MUTE_CROSS
    } else {
        glyph::VOLUME
    };
    status_icon(
        app.bar_feedback(idx, &Target::Sound),
        g,
        Target::Sound,
        app.model.panel == Some(Panel::Dashboard) && !app.settings_side_open(),
        theme::t().on_surface,
    )
}

fn spacer() -> Node {
    RectNode::new().size(theme::SPACE_LG, BAR_H).into()
}

pub fn widget(app: &AppState, out_idx: usize, w: Widget) -> Option<Node> {
    Some(match w {
        Widget::Launcher => launcher(app, out_idx),
        Widget::Taskbar => taskbar(app, out_idx),
        Widget::Workspaces => workspaces(app, out_idx),
        Widget::Clock => clock(app, out_idx),
        Widget::Network => network(app, out_idx),
        Widget::Sound => sound(app, out_idx),
        Widget::Spacer => spacer(),
    })
}

pub fn section(app: &AppState, out_idx: usize, list: &[Widget]) -> Node {
    let mut row = Row::new().gap(theme::SPACE_XS);
    for w in list {
        if let Some(n) = widget(app, out_idx, *w) {
            row = row.child(n);
        }
    }
    row.into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::glyph;
    use crate::ui::render::fb::{Buf, Rect};
    use crate::ui::render::font::{FontSet, Painter};
    use crate::ui::scene::{CpuRenderer, Item};

    fn painter() -> Painter {
        for p in crate::config::MONO_FONTS {
            if let Ok(px) = Painter::new(p) {
                return px;
            }
        }
        panic!("no test font available");
    }

    #[test]
    fn the_pill_holds_its_number_and_the_row_keeps_its_width() {
        let fonts = FontSet::new(painter(), painter());
        let wide = fonts.measure(BAR_FACE, "10", BAR_TEXT, 0.0);
        assert!(wide <= WS_PILL_W, "the pill holds \"10\": {wide}");
        let width = |pos| ws_edges(10, pos)[10] - WS_GAP;
        assert!(
            width(Some(0.0)) <= 240,
            "ten cells fit: {}",
            width(Some(0.0))
        );
        for p in [0.3, 2.5, 4.51, 9.0] {
            assert_eq!(width(Some(p)), width(Some(0.0)), "at {p}");
        }
    }

    #[test]
    fn digits_share_one_advance() {
        let fonts = FontSet::new(painter(), painter());
        let w = |s| fonts.measure(Family::SansTabular, s, BAR_TEXT, 0.0);
        assert_eq!(w("11:11"), w("00:48"));
    }

    #[test]
    fn a_switch_slides_and_motion_off_does_not() {
        let ids = [1, 2, 3, 4];
        let mut pill = WsPill::default();
        pill.sync(&ids, 1, 0.2);
        assert!(!pill.is_active(), "the first sight is in place");
        pill.sync(&ids, 4, 0.2);
        assert_eq!(pill.pos.value(), 0.0);
        assert!(pill.step(0.05) && pill.pos.value() > 0.0);
        while pill.is_active() {
            assert!(pill.step(0.05), "the landing frame counts too");
        }
        assert_eq!(pill.pos.value(), 3.0);
        pill.sync(&ids, 2, 0.0);
        assert_eq!((pill.pos.value(), pill.is_active()), (1.0, false));
    }

    #[test]
    fn leaving_a_workspace_that_drops_out_slides_from_between_its_neighbours() {
        let mut pill = WsPill::default();
        pill.sync(&[1, 2, 5], 2, 0.2);
        pill.sync(&[1, 5], 5, 0.2);
        assert_eq!(pill.pos.value(), 0.5);
        assert_eq!(pill.pos.target(), 1.0);
    }

    #[test]
    fn a_row_that_changes_mid_slide_keeps_the_pill_where_it_is() {
        let mut pill = WsPill::default();
        pill.sync(&[1, 3, 5, 7], 1, 0.2);
        pill.sync(&[1, 3, 5, 7], 7, 0.2);
        pill.step(0.05);
        let p = pill.pos.value();
        assert!(p > 1.0 && p < 3.0, "under way: {p}");
        // A second switch, the empty 1 dropping out of the row with it.
        pill.sync(&[3, 5, 7], 3, 0.2);
        assert_eq!((pill.pos.value(), pill.pos.target()), (p - 1.0, 0.0));
        pill.step(0.02);
        let p = pill.pos.value();
        // The row alone changes: the slide goes on to the same workspace.
        pill.sync(&[2, 3, 5, 7], 3, 0.2);
        assert_eq!((pill.pos.value(), pill.pos.target()), (p + 1.0, 1.0));
        assert!(pill.is_active());
    }

    #[test]
    fn a_dot_the_pill_touches_is_gone_and_resting_neighbours_are_whole() {
        let edges = ws_edges(3, Some(1.0));
        let dot = |i: usize| edges[i] + (edges[i + 1] - edges[i] - WS_GAP - WS_DOT_OCCUPIED) / 2;
        let pill_x = WS_CELL_W + WS_GAP + 1;
        let alpha = |i| ws_dot_alpha(dot(i), WS_DOT_OCCUPIED, pill_x);
        assert_eq!([alpha(0), alpha(1), alpha(2)], [1.0, 0.0, 1.0]);
        assert_eq!(
            ws_dot_alpha(pill_x + WS_PILL_W - 1, WS_DOT_OCCUPIED, pill_x),
            0.0
        );
    }

    /// The button's ink box and its disc, in physical pixels at `scale`.
    fn ink_and_disc(fonts: &FontSet, node: &Node, scale: f32) -> ([i32; 4], Rect) {
        let mut items = crate::ui::scene::layout(node, Rect::new(0, 0, BAR_H, BAR_H), fonts);
        let disc = items
            .iter()
            .find_map(|i| match i {
                Item::Rect { rect, style, .. } if style.bg.is_some() => Some(*rect),
                _ => None,
            })
            .expect("a selected button has a disc");
        items.retain(|i| matches!(i, Item::Text { .. }));
        let side = (BAR_H as f32 * scale).round() as u32;
        let mut px = vec![0u32; (side * side) as usize];
        CpuRenderer::new(fonts).render(
            &items,
            &mut Buf::new(&mut px, side, side, side).with_scale(scale),
        );
        let mut ink = [i32::MAX, i32::MAX, 0, 0];
        for (i, _) in px.iter().enumerate().filter(|(_, p)| **p != 0) {
            let (x, y) = ((i as u32 % side) as i32, (i as u32 / side) as i32);
            ink = [
                ink[0].min(x),
                ink[1].min(y),
                ink[2].max(x + 1),
                ink[3].max(y + 1),
            ];
        }
        (ink, disc)
    }

    #[test]
    fn a_bar_icons_ink_is_centred_on_its_disc() {
        let fonts = FontSet::new(painter(), painter());
        for g in [
            glyph::WIFI,
            glyph::ETHERNET,
            glyph::VOLUME,
            glyph::VOLUME_MUTE_CROSS,
        ] {
            let node = status_icon(Default::default(), g, Target::Sound, true, [255; 4]);
            for scale in [1.0, 1.5, 2.0] {
                let (ink, disc) = ink_and_disc(&fonts, &node, scale);
                let off = |a: i32, b: i32, at: u32, len: u32| {
                    (a + b) as f32 / 2.0 - (at as f32 + len as f32 / 2.0) * scale
                };
                let (dx, dy) = (
                    off(ink[0], ink[2], disc.x, disc.w),
                    off(ink[1], ink[3], disc.y, disc.h),
                );
                assert!(
                    dx.abs() <= 0.5 && dy.abs() <= 0.5,
                    "U+{:04X} at {scale}: ({dx}, {dy}) off, ink {ink:?}",
                    g.chars().next().unwrap() as u32
                );
            }
        }
    }

    #[test]
    fn a_bar_disc_stays_clear_of_the_bars_edges() {
        let fonts = FontSet::new(painter(), painter());
        let node = status_icon(
            Default::default(),
            glyph::WIFI,
            Target::Network,
            true,
            [255; 4],
        );
        let (_, disc) = ink_and_disc(&fonts, &node, 1.0);
        assert_eq!(disc, Rect::new(2, 2, BAR_DISC, BAR_DISC));
    }
}
