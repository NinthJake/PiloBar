//! The bar's widgets, built as scene nodes.

use crate::app::AppState;
use crate::config::{self, alpha, glyph, scheme, Widget, BAR_H, ICON_SIZE};
use crate::model::{weekday_string, Panel, Target};
use crate::ui::render::font::Family;
use crate::ui::scene::{Frame, ImageNode, Node, Place, RectNode, Row, Stack, TextNode};

fn hovered(app: &AppState, target: &Target) -> bool {
    app.input.hover.as_ref() == Some(target)
}

fn button(glyph_text: &str, target: Target, active: bool, base: [u8; 4], app: &AppState) -> Node {
    let s = scheme();
    let hov = hovered(app, &target);
    let fg = if active || hov { s.teal } else { base };
    Stack::new()
        .child(RectNode::new().size(26, BAR_H).tag(target))
        .child(RectNode::new().size(20, 26).radius(6.0).bg(if hov {
            alpha(s.steel, 0.25)
        } else {
            [0, 0, 0, 0]
        }))
        .child(
            TextNode::new(glyph_text)
                .size(ICON_SIZE)
                .family(Family::Mono)
                .color(fg),
        )
        .into()
}

fn launcher(app: &AppState) -> Node {
    button(
        glyph::LAUNCHER,
        Target::Launcher,
        app.model.panel == Some(Panel::Launcher),
        scheme().fg,
        app,
    )
}

fn taskbar(app: &AppState) -> Node {
    let s = scheme();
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
        let hov = hovered(app, &Target::Taskbar(g));
        let mut cell = Stack::new()
            .child(RectNode::new().size(30, BAR_H).tag(Target::Taskbar(g)))
            .child(RectNode::new().size(24, 26).radius(6.0).bg(if hov {
                alpha(s.steel, 0.25)
            } else {
                [0, 0, 0, 0]
            }));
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
                cell = cell.child(
                    Frame::new(
                        TextNode::new(letter)
                            .size(config::FONT_CAPTION)
                            .family(Family::Mono)
                            .color(s.fg)
                            .halign(crate::ui::scene::HAlign::Center),
                    )
                    .size(18, 18)
                    .radius(5.0)
                    .bg(alpha(s.steel, 0.22)),
                );
            }
        }
        if active {
            cell = cell.child(
                Frame::new(
                    Place::new(RectNode::new().size(16, 2).radius(1.0).bg(s.teal)).at(7, 27),
                )
                .size(30, BAR_H),
            );
        }
        row = row.child(cell);
    }
    if groups.len() > shown {
        let extra = groups.len() - shown;
        let hov = hovered(app, &Target::TaskbarOverflow);
        row = row.child(
            Stack::new()
                .child(RectNode::new().size(30, BAR_H).tag(Target::TaskbarOverflow))
                .child(RectNode::new().size(24, 26).radius(6.0).bg(if hov {
                    alpha(s.steel, 0.25)
                } else {
                    [0, 0, 0, 0]
                }))
                .child(
                    TextNode::new(format!("+{extra}"))
                        .size(config::FONT_SMALL)
                        .family(Family::Mono)
                        .color(if hov { s.teal } else { s.fg }),
                ),
        );
    }
    row.into()
}

/// Workspace cell width: two 18 px mono digits advance 21.6 px.
const WS_CELL_W: u32 = 26;

fn workspaces(app: &AppState, out_idx: usize) -> Node {
    let s = scheme();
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
    let mut row = Row::new().gap(2);
    for id in ids {
        let is_active = id == active;
        let ws = app.model.comp.workspaces.iter().find(|w| w.id == id);
        let occupied = ws.is_some_and(|w| w.windows > 0);
        let hov = hovered(app, &Target::Workspace(id));
        let color = if is_active {
            s.teal
        } else if ws.is_some_and(|w| w.urgent) {
            s.error
        } else if occupied {
            s.fg
        } else {
            s.muted
        };
        let mut cell = Stack::new()
            .child(RectNode::new().size(WS_CELL_W, BAR_H).tag(Target::Workspace(id)))
            .child(
                TextNode::new(id.to_string())
                    .size(if is_active {
                        config::FONT_TITLE
                    } else if hov {
                        config::FONT_SIZE
                    } else {
                        config::FONT_SMALL
                    })
                    .family(Family::Mono)
                    .color(color),
            );
        if is_active {
            cell = cell.child(
                Frame::new(
                    Place::new(RectNode::new().size(WS_CELL_W, 2).radius(1.0).bg(s.teal)).at(0, 30),
                )
                .size(WS_CELL_W, BAR_H),
            );
        }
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

fn clock(app: &AppState) -> Node {
    let s = scheme();
    let text = clock_text(app);
    let w = app
        .fonts
        .measure(Family::Sans, &text, config::FONT_SIZE, 0.0)
        + 24;
    let hov = hovered(app, &Target::Clock);
    Stack::new()
        .child(RectNode::new().size(w, BAR_H).tag(Target::Clock))
        .child(
            RectNode::new()
                .size(w.saturating_sub(6), 26)
                .radius(6.0)
                .bg(if hov {
                    alpha(s.steel, 0.25)
                } else {
                    [0, 0, 0, 0]
                }),
        )
        .child(
            TextNode::new(text)
                .size(config::FONT_SIZE)
                .family(Family::Sans)
                .color(s.teal),
        )
        .into()
}

fn network(app: &AppState) -> Node {
    let s = scheme();
    let g = if app.model.net.wired {
        glyph::ETHERNET
    } else {
        glyph::WIFI
    };
    let base = if app.model.net.connected {
        s.fg
    } else {
        s.error
    };
    let active = app.model.panel == Some(Panel::Dashboard);
    let hov = hovered(app, &Target::Network);
    let mut stack = Stack::new()
        .child(RectNode::new().size(26, BAR_H).tag(Target::Network))
        .child(RectNode::new().size(20, 26).radius(6.0).bg(if hov {
            alpha(s.steel, 0.25)
        } else {
            [0, 0, 0, 0]
        }))
        .child(
            TextNode::new(g)
                .size(ICON_SIZE)
                .family(Family::Mono)
                .color(if active || hov { s.teal } else { base }),
        );
    if app.model.bt.devices.iter().any(|d| d.connected) {
        stack = stack.child(
            Frame::new(Place::new(RectNode::new().size(5, 5).radius(2.5).bg(s.teal)).at(19, 3))
                .size(26, BAR_H),
        );
    }
    stack.into()
}

fn sound(app: &AppState) -> Node {
    let s = scheme();
    let g = if app.model.audio.muted || app.model.audio.volume <= 0.001 {
        glyph::VOLUME_MUTE
    } else {
        glyph::VOLUME
    };
    button(
        g,
        Target::Sound,
        app.model.panel == Some(Panel::Dashboard),
        s.fg,
        app,
    )
}

fn settings(app: &AppState) -> Node {
    button(
        glyph::SETTINGS,
        Target::Settings,
        app.settings_open(),
        scheme().fg,
        app,
    )
}

fn spacer() -> Node {
    RectNode::new().size(16, BAR_H).into()
}

pub fn widget(app: &AppState, out_idx: usize, w: Widget) -> Option<Node> {
    Some(match w {
        Widget::Launcher => launcher(app),
        Widget::Taskbar => taskbar(app),
        Widget::Workspaces => workspaces(app, out_idx),
        Widget::Clock => clock(app),
        Widget::Network => network(app),
        Widget::Sound => sound(app),
        Widget::Settings => settings(app),
        Widget::Spacer => spacer(),
    })
}

pub fn section(app: &AppState, out_idx: usize, list: &[Widget]) -> Node {
    let mut row = Row::new().gap(4);
    for w in list {
        if let Some(n) = widget(app, out_idx, *w) {
            row = row.child(n);
        }
    }
    row.into()
}
