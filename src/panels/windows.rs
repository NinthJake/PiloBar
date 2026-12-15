//! Per-app window menu: focus/close windows and run the application's
//! Desktop Entry actions (Firefox's private window, Steam's Library, …).

use crate::app::AppState;
use crate::config::glyph;
use crate::model::{Target, TaskGroup};
use crate::panels::{elide, header, row};
use crate::ui::render::font::Family;
use crate::ui::scene::{Align, Column, Frame, ImageNode, Node, RectNode, Row, Stack, TextNode};
use crate::ui::theme;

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
                    .color(t.on_surface_variant)
                    .halign(crate::ui::scene::HAlign::Center),
            )
            .size(size, size)
            .radius(theme::SHAPE_XS)
            .bg(t.surface_container_highest)
            .into()
        }
    }
}

/// The × that closes one window: 24 px, error ink and an error state layer.
fn close_button(app: &AppState, ci: usize) -> Node {
    let t = theme::t();
    let target = Target::WinClose(ci);
    let feedback = app.panel_feedback(&target);
    let mut stack = Stack::new().child(RectNode::new().size(24, 24).tag(target));
    if let Some(bg) = feedback.veil(t.error) {
        stack = stack.child(
            RectNode::new()
                .size(24, 24)
                .radius(theme::SHAPE_FULL)
                .bg(bg),
        );
    }
    stack
        .child(
            TextNode::new(glyph::CLOSE)
                .size(theme::TYPE_LABEL_SMALL)
                .family(Family::Mono)
                .color(theme::mix(t.on_surface_variant, t.error, feedback.0 / 0.08)),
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
        .gap(theme::SPACE_XS)
        .align(Align::Stretch)
        .child(header(&elide(
            Family::Sans,
            &title,
            inner,
            &app.fonts,
            theme::TYPE_TITLE_LARGE,
        )));

    if selected.is_empty() {
        col = col.child(
            TextNode::new("No windows")
                .size(theme::TYPE_BODY_MEDIUM)
                .family(Family::Sans)
                .color(t.on_surface_variant),
        );
    }

    for (gi, group) in selected.iter().enumerate() {
        let mut body = Column::new().gap(2).align(Align::Stretch);
        if !single {
            body = body.child(
                TextNode::new(elide(
                    Family::Sans,
                    &group.name,
                    inner,
                    &app.fonts,
                    theme::TYPE_LABEL_SMALL,
                ))
                .size(theme::TYPE_LABEL_SMALL)
                .family(Family::Sans)
                .tracking(theme::TRACK_LABEL)
                .color(t.on_surface_variant)
                .width(inner)
                .clip(),
            );
        }

        for &ci in group.windows.iter().take(7) {
            let Some(c) = app.model.comp.clients.get(ci) else {
                continue;
            };
            let active = app.model.comp.active.as_deref() == Some(c.address.as_str());
            // The text column is pinned to the space left of the close button:
            // a long unbreakable title (a path, a URL) elides instead of
            // widening the row and pushing the × off the card.
            let text_w = inner.saturating_sub(70);
            let title = elide(
                Family::Sans,
                if c.title.is_empty() {
                    c.app_name()
                } else {
                    &c.title
                },
                text_w,
                &app.fonts,
                theme::TYPE_TITLE_MEDIUM,
            );
            let meta = if c.monitor.is_empty() {
                format!("ws {}", c.workspace)
            } else {
                format!("ws {}  ·  {}", c.workspace, c.monitor)
            };
            let meta = elide(
                Family::Mono,
                &meta,
                text_w,
                &app.fonts,
                theme::TYPE_BODY_SMALL,
            );
            let ink = if active {
                t.on_secondary_container
            } else {
                t.on_surface
            };
            let text = Column::new()
                .gap(2)
                .child(
                    TextNode::new(title)
                        .size(theme::TYPE_TITLE_MEDIUM)
                        .family(Family::Sans)
                        .tracking(theme::TRACK_TITLE)
                        .color(ink)
                        .width(text_w)
                        .clip(),
                )
                .child(
                    TextNode::new(meta)
                        .size(theme::TYPE_BODY_SMALL)
                        .family(Family::Mono)
                        .color(if active {
                            t.on_secondary_container
                        } else {
                            t.on_surface_variant
                        })
                        .width(text_w)
                        .clip(),
                );
            let content = Row::new()
                .gap(theme::SPACE_SM)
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
                                .gap(theme::SPACE_SM)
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
                            .gap(theme::SPACE_SM)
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

        // Rows sit directly on the panel surface; the per-group card was a
        // second container that only added a tonal seam (T35).
        if gi > 0 {
            col = col.child(RectNode::new().size(inner, 1).bg(t.outline_variant));
        }
        col = col.child(body);
    }

    let native_quit = single
        && selected
            .first()
            .and_then(|g| g.app)
            .is_some_and(|ai| app.native_quit_available(ai));
    let hint = if native_quit {
        "Click to focus · × closes · last window quits · Quit stops the app"
    } else if single {
        "Click a window to focus · × closes · actions launch"
    } else {
        "Click a window to focus · × closes"
    };
    col = col.child(
        TextNode::new(elide(
            Family::Sans,
            hint,
            inner,
            &app.fonts,
            theme::TYPE_LABEL_SMALL,
        ))
        .size(theme::TYPE_LABEL_SMALL)
        .family(Family::Sans)
        .color(t.on_surface_variant)
        .width(inner)
        .clip(),
    );
    col.into()
}
