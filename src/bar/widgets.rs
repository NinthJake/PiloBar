//! The bar's widgets, built as scene nodes.

use crate::app::AppState;
use crate::config::{self, glyph, Widget, BAR_H};
use crate::model::{weekday_string, Panel, Target};
use crate::ui::anim::Tween;
use crate::ui::components;
use crate::ui::render::font::Family;
use crate::ui::scene::{Frame, ImageNode, Node, Place, RectNode, Row, Stack, TextNode};
use crate::ui::theme;

fn bar_icon(app: &AppState, idx: usize, glyph: &str, target: Target, selected: bool) -> Node {
    components::icon_button_colored(
        app.bar_feedback(idx, &target),
        glyph,
        target,
        selected,
        theme::t().on_surface,
        BAR_H,
    )
}

fn launcher(app: &AppState, idx: usize) -> Node {
    bar_icon(
        app,
        idx,
        glyph::LAUNCHER,
        Target::Launcher,
        app.model.panel == Some(Panel::Launcher),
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
/// Dot sizes, and how faint an empty workspace's dot is.
const WS_DOT_OCCUPIED: u32 = 8;
const WS_DOT_EMPTY: u32 = 6;
const WS_EMPTY_ALPHA: f32 = 0.35;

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
    /// Follow the row to `ids` and `active`. Only a switch slides (`dur` 0 is
    /// motion off); the first sight of a row, or a row that changes around the
    /// same workspace, puts the pill in place at once.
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
        let known = !self.ids.is_empty();
        if known && self.active != active {
            // The workspace left may be gone from the row (an empty one, with
            // only occupied ones shown): slide from between its neighbours.
            let from = match ids.iter().position(|id| *id == self.active) {
                Some(i) => i as f32,
                None => ids.iter().filter(|id| **id < self.active).count() as f32 - 0.5,
            };
            let from = if self.pos.is_active() && self.ids == ids {
                self.pos.value()
            } else {
                from.clamp(0.0, (ids.len() - 1) as f32)
            };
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
        // A dot fades out as the pill comes over it.
        let cover = pos.map_or(0.0, |p| (1.0 - (i as f32 - p).abs()).max(0.0));
        let (size, color) = if ws.is_some_and(|w| w.urgent) {
            (WS_DOT_OCCUPIED, t.error)
        } else if ws.is_some_and(|w| w.windows > 0) {
            (WS_DOT_OCCUPIED, t.on_surface)
        } else {
            (WS_DOT_EMPTY, config::alpha(t.on_surface, WS_EMPTY_ALPHA))
        };
        if cover < 1.0 {
            row = row.child(at(
                RectNode::new()
                    .size(size, size)
                    .radius(theme::SHAPE_FULL)
                    .bg(config::alpha(color, color[3] as f32 / 255.0 * (1.0 - cover))),
                x + (cell_w - size) / 2,
                (BAR_H - size) / 2,
                width,
            ));
        }
    }
    if let Some(p) = pos {
        let feedback = app.bar_feedback(out_idx, &Target::Workspace(active));
        let x = (p * (WS_CELL_W + WS_GAP) as f32).round() as u32 + 1;
        let y = (BAR_H - WS_PILL_H) / 2;
        row = row
            .child(at(
                RectNode::new()
                    .size(WS_PILL_W, WS_PILL_H)
                    .radius(theme::SHAPE_FULL)
                    .bg(feedback.over(t.secondary_container, t.on_secondary_container)),
                x,
                y,
                width,
            ))
            .child(at(
                Frame::new(
                    TextNode::new(active.to_string())
                        .size(BAR_TEXT)
                        .family(BAR_FACE)
                        .color(t.on_secondary_container)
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
    let w = app.fonts.measure(
        BAR_FACE,
        &text,
        BAR_TEXT,
        theme::TRACK_TITLE,
    ) + 2 * theme::SPACE_MD;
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
    let mut node = components::icon_button_colored(
        app.bar_feedback(idx, &Target::Network),
        g,
        Target::Network,
        selected,
        base,
        BAR_H,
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
                    .at(24, 3),
                )
                .size(32, BAR_H),
            )
            .into();
    }
    node
}

fn sound(app: &AppState, idx: usize) -> Node {
    let g = if app.model.audio.muted || app.model.audio.volume <= 0.001 {
        glyph::VOLUME_MUTE
    } else {
        glyph::VOLUME
    };
    bar_icon(
        app,
        idx,
        g,
        Target::Sound,
        app.model.panel == Some(Panel::Dashboard) && !app.settings_side_open(),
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
    use crate::ui::render::font::{FontSet, Painter};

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
        assert!(width(Some(0.0)) <= 240, "ten cells fit: {}", width(Some(0.0)));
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
}
