//! Per-app window menu: focus/close windows and run the application's
//! Desktop Entry actions (Firefox's private window, Steam's Library, …).

use crate::app::AppState;
use crate::config::glyph;
use crate::model::{Target, TaskGroup};
use crate::panels::{header, row, wrap};
use crate::ui::render::font::Family;
use crate::ui::scene::{Align, Column, Frame, ImageNode, Node, RectNode, Row, Stack, TextNode};
use crate::ui::theme::{self, Layer};

/// The app's icon for a list row's leading slot (a letter chip without one).
fn group_icon(app: &AppState, group: &TaskGroup, size: u32) -> Node {
    let t = theme::t();
    let icon = group
        .app
        .and_then(|ai| app.model.apps.get(ai))
        .and_then(|a| app.icons.get(&a.icon, size))
        .or_else(|| app.icons.get(&group.key, size))
        .or_else(|| app.icons.get(&group.name, size));
    match icon {
        Some(px) => ImageNode::new(px).size(size).radius(theme::SHAPE_XS).into(),
        None => {
            let letter = group
                .name
                .chars()
                .next()
                .unwrap_or('?')
                .to_uppercase()
                .to_string();
            Frame::new(
                TextNode::new(letter)
                    .size(theme::TYPE_BODY_SMALL)
                    .family(Family::Mono)
                    .color(t.on_primary_container)
                    .halign(crate::ui::scene::HAlign::Center),
            )
            .size(size, size)
            .radius(theme::SHAPE_XS)
            .bg(t.primary_container)
            .into()
        }
    }
}

/// The × that closes one window: 24 px, error ink and an error state layer.
fn close_button(app: &AppState, ci: usize) -> Node {
    let t = theme::t();
    let hov = app.input.hover.as_ref() == Some(&Target::WinClose(ci));
    let mut stack = Stack::new().child(RectNode::new().size(24, 24).tag(Target::WinClose(ci)));
    if hov {
        stack = stack.child(RectNode::new().size(24, 24).radius(theme::SHAPE_FULL).bg(
            theme::state(t.error, Layer::Hover, t.surface_container_base()),
        ));
    }
    stack
        .child(
            TextNode::new(glyph::CLOSE)
                .size(theme::TYPE_LABEL_SMALL)
                .family(Family::Mono)
                .color(if hov { t.error } else { t.on_surface_variant }),
        )
        .into()
}

pub fn build(app: &AppState, inner: u32) -> Node {
    let t = theme::t();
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
                .size(theme::TYPE_BODY_MEDIUM)
                .family(Family::Sans)
                .color(t.on_surface_variant),
        );
    }

    for group in &selected {
        let mut body = Column::new().gap(2).align(Align::Stretch);
        if !single {
            body = body.child(
                TextNode::new(group.name.clone())
                    .size(theme::TYPE_LABEL_SMALL)
                    .family(Family::Sans)
                    .tracking(theme::TRACK_LABEL)
                    .color(t.on_surface_variant),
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
                inner.saturating_sub(70),
                1,
                &app.fonts,
                theme::TYPE_TITLE_MEDIUM,
            );
            let meta = if c.monitor.is_empty() {
                format!("ws {}", c.workspace)
            } else {
                format!("ws {}  ·  {}", c.workspace, c.monitor)
            };
            let ink = if active {
                t.on_secondary_container
            } else {
                t.on_surface
            };
            let text = Column::new()
                .gap(1)
                .child(
                    TextNode::new(title)
                        .size(theme::TYPE_TITLE_MEDIUM)
                        .family(Family::Sans)
                        .tracking(theme::TRACK_TITLE)
                        .color(ink),
                )
                .child(
                    TextNode::new(meta)
                        .size(theme::TYPE_BODY_SMALL)
                        .family(Family::Mono)
                        .color(if active {
                            t.on_secondary_container
                        } else {
                            t.on_surface_variant
                        }),
                );
            let content = Row::new()
                .gap(6)
                .child(group_icon(app, group, 20))
                .child(text)
                .spacer()
                .child(close_button(app, ci));
            body = body.child(row(
                content,
                inner,
                48,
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
                        body = body.child(
                            TextNode::new("Actions")
                                .size(theme::TYPE_LABEL_SMALL)
                                .family(Family::Sans)
                                .tracking(theme::TRACK_LABEL)
                                .color(t.on_surface_variant),
                        );
                        for (action_i, action) in entry.actions.iter().enumerate() {
                            let target = Target::AppAction(ai, action_i);
                            let content = Row::new()
                                .gap(8)
                                .child(
                                    TextNode::new(glyph::RIGHT)
                                        .size(theme::TYPE_LABEL_SMALL)
                                        .family(Family::Mono)
                                        .color(t.on_surface_variant),
                                )
                                .child(
                                    TextNode::new(action.name.clone())
                                        .size(theme::TYPE_BODY_SMALL)
                                        .family(Family::Sans)
                                        .color(t.on_surface),
                                )
                                .spacer();
                            body = body.child(row(content, inner, 30, false, Some(target), app));
                        }
                    }
                    if app.native_quit_available(ai) {
                        let target = Target::QuitApp(ai);
                        let content = Row::new()
                            .gap(8)
                            .child(
                                TextNode::new(glyph::SHUTDOWN)
                                    .size(theme::TYPE_LABEL_SMALL)
                                    .family(Family::Mono)
                                    .color(t.error),
                            )
                            .child(
                                TextNode::new(format!("Quit {}", group.name))
                                    .size(theme::TYPE_BODY_SMALL)
                                    .family(Family::Sans)
                                    .color(t.error),
                            )
                            .spacer();
                        body = body.child(row(content, inner, 32, false, Some(target), app));
                    }
                }
            }
        }

        // One surface per app group (no padding: the rows keep their width and
        // hit targets).
        col = col.child(
            Frame::new(body)
                .radius(theme::SHAPE_LG)
                .bg(t.surface_container_base()),
        );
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
        .size(theme::TYPE_LABEL_SMALL)
        .family(Family::Sans)
        .color(t.on_surface_variant),
    );
    col.into()
}
