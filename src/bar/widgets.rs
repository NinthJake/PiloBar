//! The bar's widgets, built as scene nodes.

use crate::app::AppState;
use crate::config::{self, glyph, Widget, BAR_H};
use crate::model::{weekday_string, Panel, Target};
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
        theme::t().on_surface_variant,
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
        if active {
            cell = cell.child(
                RectNode::new()
                    .size(28, 28)
                    .radius(theme::SHAPE_FULL)
                    .bg(feedback.over(t.secondary_container, t.on_secondary_container)),
            );
        } else if let Some(bg) = feedback.veil(t.on_surface) {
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
                let (ink, bg) = if active {
                    (t.on_secondary_container, None)
                } else {
                    (t.on_surface, Some(t.surface_container_high))
                };
                let mut chip = Frame::new(
                    TextNode::new(letter)
                        .size(theme::TYPE_BODY_SMALL)
                        .tracking(theme::TRACK_BODY)
                        .family(Family::Mono)
                        .color(ink)
                        .halign(crate::ui::scene::HAlign::Center),
                )
                .size(18, 18)
                .radius(theme::SHAPE_SM);
                if let Some(c) = bg {
                    chip = chip.bg(c);
                }
                cell = cell.child(chip);
            }
        }
        if active {
            // A shape cue on the indicator pill: in low-contrast themes the
            // selected fill alone barely separates from the bar, and icons are
            // not tinted.
            cell = cell.child(
                Frame::new(
                    Place::new(
                        RectNode::new()
                            .size(4, 3)
                            .radius(theme::SHAPE_FULL)
                            .bg(t.on_secondary_container),
                    )
                    .at(13, 27),
                )
                .size(30, BAR_H),
            );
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
                    .size(theme::TYPE_BODY_MEDIUM)
                    .family(Family::Mono)
                    .color(t.on_surface),
            ),
        );
    }
    row.into()
}

/// Workspace cell width: two 18 px mono digits advance 21.6 px and the
/// active cell's pill has to hold them, so the cell is that and no more; the
/// row's 1 px gap is what keeps neighbouring cells off each other. Ten cells
/// take 229 px.
const WS_CELL_W: u32 = 22;
/// Gap between workspace cells: enough to read as separate pills, tight
/// enough that the numerals sit close together.
const WS_GAP: u32 = 1;

fn workspaces(app: &AppState, out_idx: usize) -> Node {
    let t = theme::t();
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
    let mut row = Row::new().gap(WS_GAP);
    for id in ids {
        let is_active = id == active;
        let ws = app.model.comp.workspaces.iter().find(|w| w.id == id);
        let occupied = ws.is_some_and(|w| w.windows > 0);
        let feedback = app.bar_feedback(out_idx, &Target::Workspace(id));
        let color = if is_active {
            t.on_secondary_container
        } else if ws.is_some_and(|w| w.urgent) {
            t.error
        } else if occupied {
            t.on_surface
        } else {
            t.on_surface_variant
        };
        let size = if is_active {
            theme::TYPE_HEADLINE_SMALL
        } else {
            theme::TYPE_BODY_MEDIUM
        };
        let mut cell = Stack::new().child(
            RectNode::new()
                .size(WS_CELL_W, BAR_H)
                .tag(Target::Workspace(id)),
        );
        let bg = if is_active {
            Some(feedback.over(t.secondary_container, t.on_secondary_container))
        } else {
            feedback.veil(t.on_surface)
        };
        if let Some(bg) = bg {
            // M3 navigation-bar idiom: the indicator pill carries the active
            // cell, replacing the old 2 px teal underline.
            cell = cell.child(
                RectNode::new()
                    .size(WS_CELL_W, 28)
                    .radius(theme::SHAPE_FULL)
                    .bg(bg),
            );
        }
        cell = cell.child(
            TextNode::new(id.to_string())
                .size(size)
                .family(Family::Mono)
                .color(color),
        );
        row = row.child(cell);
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
        Family::Sans,
        &text,
        theme::TYPE_TITLE_MEDIUM,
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
                .size(theme::TYPE_TITLE_MEDIUM)
                .tracking(theme::TRACK_TITLE)
                .family(Family::Sans)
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

fn settings(app: &AppState, idx: usize) -> Node {
    bar_icon(
        app,
        idx,
        glyph::SETTINGS,
        Target::Settings,
        app.settings_open() || app.settings_side_open(),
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
        Widget::Settings => settings(app, out_idx),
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
    fn the_workspace_row_is_tight_and_the_active_pill_holds_its_number() {
        let fonts = FontSet::new(painter(), painter());
        // The widest numeral the row shows is the active "10" at the
        // headline size; the pill is only as wide as the cell, so it must
        // hold that advance.
        let wide = fonts.measure(Family::Mono, "10", theme::TYPE_HEADLINE_SMALL, 0.0);
        assert!(
            wide <= WS_CELL_W,
            "the active pill holds \"10\": {wide} > {WS_CELL_W}"
        );
        // The row tightened from the old 26 + 2 pitch, and ten cells still
        // fit the band the bar gives the widget.
        assert!(WS_CELL_W + WS_GAP < 28, "the pitch came down from 28 px");
        assert!(
            10 * WS_CELL_W + 9 * WS_GAP <= 240,
            "ten cells fit in 240 px: {}",
            10 * WS_CELL_W + 9 * WS_GAP
        );
    }
}
