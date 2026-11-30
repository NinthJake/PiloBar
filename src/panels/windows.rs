//! Per-app window menu: focus/close windows and run the application's
//! Desktop Entry actions (Firefox's private window, Steam's Library, …).

use crate::app::AppState;
use crate::config::{self, alpha, glyph, scheme};
use crate::model::{Target, TaskGroup};
use crate::panels::{header, row, wrap};
use crate::ui::render::font::Family;
use crate::ui::scene::{Align, Column, Node, RectNode, Row, Stack, TextNode};

pub fn build(app: &AppState, inner: u32) -> Node {
    let s = scheme();
    let groups = app.model.task_groups();
    let selected: Vec<TaskGroup> = if app.model.win_groups.is_empty() {
        groups
    } else {
        groups
            .into_iter()
            .filter(|g| app.model.win_groups.iter().any(|k| *k == g.key))
            .collect()
    };
    let single = selected.len() == 1;
    let title = if single {
        selected[0].name.clone()
    } else {
        format!(
            "Windows · {}",
            selected.iter().map(|g| g.windows.len()).sum::<usize>()
        )
    };

    let mut col = Column::new()
        .gap(4)
        .align(Align::Stretch)
        .child(header(&title));

    if selected.is_empty() {
        col = col.child(
            TextNode::new("No windows")
                .size(config::FONT_SMALL)
                .color(s.muted),
        );
    }

    for group in &selected {
        if !single {
            col = col.child(
                TextNode::new(group.name.clone())
                    .size(config::FONT_SMALL)
                    .family(Family::Sans)
                    .color(s.fg),
            );
        }

        for &ci in group.windows.iter().take(7) {
            let Some(c) = app.model.comp.clients.get(ci) else {
                continue;
            };
            let active = app.model.comp.active.as_deref() == Some(c.address.as_str());
            let title = wrap(
                if c.title.is_empty() {
                    c.app_name()
                } else {
                    &c.title
                },
                inner.saturating_sub(110),
                1,
                &app.fonts,
                config::FONT_CAPTION,
            );
            let meta = if c.monitor.is_empty() {
                format!("ws {}", c.workspace)
            } else {
                format!("ws {}  ·  {}", c.workspace, c.monitor)
            };
            let text = Column::new()
                .gap(1)
                .child(
                    TextNode::new(title)
                        .size(config::FONT_CAPTION)
                        .family(Family::Sans)
                        .color(if active { s.teal } else { s.fg }),
                )
                .child(
                    TextNode::new(meta)
                        .size(config::FONT_MICRO)
                        .family(Family::Mono)
                        .color(s.muted),
                );
            let close_hover = app.input.hover.as_ref() == Some(&Target::WinClose(ci));
            let close = Stack::new()
                .child(RectNode::new().size(20, 20).tag(Target::WinClose(ci)))
                .child(RectNode::new().size(20, 20).radius(5.0).bg(if close_hover {
                    alpha(s.error, 0.2)
                } else {
                    [0, 0, 0, 0]
                }))
                .child(
                    TextNode::new(glyph::CLOSE)
                        .size(config::FONT_MICRO)
                        .family(Family::Mono)
                        .color(if close_hover {
                            s.error
                        } else {
                            s.muted
                        }),
                );
            let content = Row::new().gap(4).child(text).spacer().child(close);
            col = col.child(row(
                content,
                inner,
                40,
                active,
                Some(Target::WinFocus(ci)),
                app,
            ));
        }

        // Jump-list actions belong to the app, so show them only when the
        // menu is about one app (right-clicking its taskbar icon).
        if single {
            if let Some(ai) = group.app {
                if let Some(entry) = app.model.apps.get(ai) {
                    if !entry.actions.is_empty() {
                        col = col.child(
                            TextNode::new("Actions")
                                .size(config::FONT_MICRO)
                                .family(Family::Sans)
                                .tracking(0.7)
                                .color(s.muted),
                        );
                        for (action_i, action) in entry.actions.iter().enumerate() {
                            let target = Target::AppAction(ai, action_i);
                            let hov = app.input.hover.as_ref() == Some(&target);
                            let content = Row::new()
                                .gap(8)
                                .child(
                                    TextNode::new(glyph::RIGHT)
                                        .size(config::FONT_MICRO)
                                        .family(Family::Mono)
                                        .color(if hov { s.teal } else { s.muted }),
                                )
                                .child(
                                    TextNode::new(action.name.clone())
                                        .size(config::FONT_SMALL)
                                        .family(Family::Sans)
                                        .color(if hov { s.teal } else { s.fg }),
                                )
                                .spacer();
                            col = col.child(row(content, inner, 30, false, Some(target), app));
                        }
                    }
                    if app.native_quit_available(ai) {
                        let target = Target::QuitApp(ai);
                        let hov = app.input.hover.as_ref() == Some(&target);
                        let content = Row::new()
                            .gap(8)
                            .child(
                                TextNode::new(glyph::SHUTDOWN)
                                    .size(config::FONT_MICRO)
                                    .family(Family::Mono)
                                    .color(if hov { s.error } else { s.muted }),
                            )
                            .child(
                                TextNode::new(format!("Quit {}", group.name))
                                    .size(config::FONT_SMALL)
                                    .family(Family::Sans)
                                    .color(if hov { s.error } else { s.fg }),
                            )
                            .spacer();
                        col = col.child(row(content, inner, 32, false, Some(target), app));
                    }
                }
            }
        }
    }

    let native_quit = single
        && selected
            .first()
            .and_then(|g| g.app)
            .is_some_and(|ai| app.native_quit_available(ai));
    col = col.child(
        TextNode::new(if native_quit {
            "Click to focus · × closes · last window quits · Quit stops the app"
        } else if single {
            "Click a window to focus · × closes · actions launch"
        } else {
            "Click a window to focus · × closes"
        })
        .size(config::FONT_MICRO)
        .family(Family::Sans)
        .color(s.muted),
    );
    col.into()
}
