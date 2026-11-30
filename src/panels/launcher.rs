//! The app launcher: search field, results, keyboard selection.

use crate::app::AppState;
use crate::config::{self, alpha, glyph, scheme};
use crate::model::{LauncherHit, PowerAction, Target};
use crate::panels::row;
use crate::ui::render::font::Family;
use crate::ui::scene::{Align, Column, Frame, ImageNode, Node, RectNode, Row, Stack, TextNode};

fn power_button(
    glyph_text: &str,
    label: &str,
    target: Target,
    app: &AppState,
    danger: bool,
) -> Node {
    let s = scheme();
    let hov = app.input.hover.as_ref() == Some(&target);
    let gw = app.fonts.measure(Family::Mono, glyph_text, config::FONT_CAPTION, 0.0);
    let lw = app.fonts.measure(Family::Sans, label, config::FONT_MICRO, 0.0);
    let w = gw + lw + 5 + 16;
    Stack::new()
        .child(RectNode::new().size(w, 30).tag(target))
        .child(RectNode::new().size(w, 30).radius(6.0).bg(if hov {
            alpha(if danger { s.error } else { s.steel }, 0.24)
        } else {
            alpha(s.line, 0.55)
        }))
        .child(
            Row::new()
                .gap(5)
                .child(
                    TextNode::new(glyph_text)
                        .size(config::FONT_CAPTION)
                        .family(Family::Mono)
                        .color(if hov && danger {
                            s.error
                        } else if hov {
                            s.teal
                        } else {
                            s.muted
                        }),
                )
                .child(TextNode::new(label).size(config::FONT_MICRO).family(Family::Sans).color(
                    if hov && danger {
                        s.error
                    } else if hov {
                        s.teal
                    } else {
                        s.fg
                    },
                )),
        )
        .into()
}

fn confirm_button(label: &str, target: Target, app: &AppState, danger: bool) -> Node {
    let s = scheme();
    let hov = app.input.hover.as_ref() == Some(&target);
    let w = app.fonts.measure(Family::Sans, label, config::FONT_CAPTION, 0.0) + 20;
    Stack::new()
        .child(RectNode::new().size(w, 28).tag(target))
        .child(RectNode::new().size(w, 28).radius(7.0).bg(if hov {
            alpha(if danger { s.error } else { s.steel }, 0.24)
        } else {
            alpha(s.line, 0.6)
        }))
        .child(
            TextNode::new(label)
                .size(config::FONT_CAPTION)
                .family(Family::Sans)
                .color(if hov && danger {
                    s.error
                } else if hov {
                    s.teal
                } else {
                    s.fg
                }),
        )
        .into()
}

pub fn build(app: &AppState, inner: u32, centered: bool) -> Node {
    let s = scheme();
    let q = &app.model.launcher_query;
    let placeholder = q.is_empty();
    let shown = if placeholder {
        "Search apps, files…".to_string()
    } else {
        q.clone()
    };

    let field =
        Frame::new(
            Row::new()
                .gap(8)
                .child(
                    TextNode::new(glyph::SEARCH)
                        .size(config::FONT_SIZE)
                        .family(Family::Mono)
                        .color(if placeholder {
                            s.muted
                        } else {
                            s.teal
                        }),
                )
                .child(TextNode::new(shown).size(config::FONT_SIZE).family(Family::Sans).color(
                    if placeholder {
                        s.muted
                    } else {
                        s.fg
                    },
                )),
        )
        .size(inner, 40)
        .radius(8.0)
        .bg(alpha(s.line, 0.5));

    let results = &app.model.launcher_results;
    let sel = app.model.launcher_sel.min(results.len().saturating_sub(1));
    let start = if results.len() > 8 {
        sel.saturating_sub(7)
    } else {
        0
    };
    let visible = if centered { 8 } else { 7 };
    let mut col = Column::new().gap(6).align(Align::Stretch).child(field);
    if results.is_empty() {
        col = col.child(
            TextNode::new(if q.is_empty() {
                "No applications found"
            } else {
                "No matches"
            })
            .size(config::FONT_SMALL)
            .family(Family::Sans)
            .color(s.muted),
        );
    }
    for (rank, hit) in results.iter().enumerate().skip(start).take(visible) {
        let selected = rank == sel;
        match hit {
            LauncherHit::App(ai) => {
                let Some(a) = app.model.apps.get(*ai) else {
                    continue;
                };
                let icon = app
                    .icons
                    .get(&a.icon, 26)
                    .or_else(|| app.icons.get(&a.name, 26));
                let mut content = Row::new().gap(10);
                match icon {
                    Some(px) => content = content.child(ImageNode::new(px).size(26).radius(5.0)),
                    None => {
                        let letter = a
                            .name
                            .chars()
                            .next()
                            .unwrap_or('?')
                            .to_uppercase()
                            .to_string();
                        content = content.child(
                            Frame::new(
                                TextNode::new(letter)
                                    .size(config::FONT_SMALL)
                                    .family(Family::Mono)
                                    .color(s.fg)
                                    .halign(crate::ui::scene::HAlign::Center),
                            )
                            .size(26, 26)
                            .radius(5.0)
                            .bg(alpha(s.steel, 0.22)),
                        );
                    }
                }
                content = content.child(
                    Column::new()
                        .gap(0)
                        .child(
                            TextNode::new(a.name.clone())
                                .size(config::FONT_SIZE)
                                .family(Family::Sans)
                                .color(if selected { s.teal } else { s.fg }),
                        )
                        .child(
                            TextNode::new(crate::panels::elide(
                                Family::Sans,
                                &a.comment,
                                inner.saturating_sub(70),
                                &app.fonts,
                                config::FONT_MICRO,
                            ))
                            .size(config::FONT_MICRO)
                            .family(Family::Sans)
                            .color(s.muted)
                            .width(inner.saturating_sub(70)),
                        ),
                );
                col = col.child(row(
                    content,
                    inner,
                    46,
                    selected,
                    Some(Target::Launch(rank)),
                    app,
                ));
            }
            LauncherHit::File(path) => {
                let p = std::path::Path::new(path);
                let name = p
                    .file_name()
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_else(|| path.clone());
                let parent = p
                    .parent()
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_default();
                let content = Row::new()
                    .gap(10)
                    .child(
                        TextNode::new(glyph::FILE)
                            .size(config::FONT_HEAD)
                            .family(Family::Mono)
                            .color(if selected { s.teal } else { s.muted }),
                    )
                    .child(
                        Column::new()
                            .gap(0)
                            .child(
                                TextNode::new(name)
                                    .size(config::FONT_SIZE)
                                    .family(Family::Sans)
                                    .color(if selected { s.teal } else { s.fg }),
                            )
                            .child(
                                TextNode::new(crate::panels::elide(
                                    Family::Mono,
                                    &parent,
                                    inner.saturating_sub(50),
                                    &app.fonts,
                                    config::FONT_MICRO,
                                ))
                                .size(config::FONT_MICRO)
                                .family(Family::Mono)
                                .color(s.muted)
                                .width(inner.saturating_sub(50)),
                            ),
                    );
                col = col.child(row(
                    content,
                    inner,
                    46,
                    selected,
                    Some(Target::Launch(rank)),
                    app,
                ));
            }
        }
    }

    let hint = if centered {
        "Enter open · ↑↓ select · Esc close"
    } else {
        "Enter open · Esc close"
    };
    col = col.child(
        TextNode::new(hint)
            .size(config::FONT_MICRO)
            .family(Family::Sans)
            .color(s.muted),
    );
    col = col.child(RectNode::new().size(inner, 1).bg(alpha(s.line, 0.7)));

    let footer = if let Some(action) = app.model.power_confirm {
        Row::new()
            .gap(8)
            .child(
                TextNode::new(format!("Confirm {}?", action.label()))
                    .size(config::FONT_SMALL)
                    .family(Family::Sans)
                    .color(s.fg),
            )
            .spacer()
            .child(confirm_button("Cancel", Target::PowerCancel, app, false))
            .child(confirm_button("Yes", Target::PowerConfirm, app, true))
    } else {
        Row::new()
            .gap(4)
            .child(power_button(
                glyph::SHUTDOWN,
                "Shutdown",
                Target::Power(PowerAction::Shutdown),
                app,
                true,
            ))
            .child(power_button(
                glyph::REBOOT,
                "Reboot",
                Target::Power(PowerAction::Reboot),
                app,
                false,
            ))
            .child(power_button(
                glyph::SIGNOUT,
                "Sign out",
                Target::PowerLogout,
                app,
                false,
            ))
            .child(power_button(
                glyph::SUSPEND,
                "Suspend",
                Target::Power(PowerAction::Suspend),
                app,
                false,
            ))
    };
    col = col.child(footer);
    col.into()
}
