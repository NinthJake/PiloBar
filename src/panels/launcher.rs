//! The app launcher: search field, results, keyboard selection.

use crate::app::AppState;
use crate::config::{self, glyph};
use crate::model::{LauncherHit, PowerAction, Target};
use crate::panels::row;
use crate::ui::components;
use crate::ui::render::font::Family;
use crate::ui::scene::{Align, Column, Frame, ImageNode, Node, RectNode, Row, Stack, TextNode};
use crate::ui::theme::{self, Layer};

/// An M3 text button, compact enough for the launcher's footer: transparent,
/// primary ink (error for the destructive power action), state-layer hover.
fn power_button(
    glyph_text: &str,
    label: &str,
    target: Target,
    app: &AppState,
    danger: bool,
) -> Node {
    let t = theme::t();
    let hov = app.input.hover.as_ref() == Some(&target);
    let gw = app
        .fonts
        .measure(Family::Mono, glyph_text, theme::TYPE_BODY_SMALL, 0.0);
    let lw = app
        .fonts
        .measure(Family::Sans, label, theme::TYPE_LABEL_SMALL, 0.0);
    let w = gw + lw + 5 + 16;
    let ink = if danger { t.error } else { t.primary };
    let mut stack = Stack::new().child(RectNode::new().size(w, 30).tag(target));
    if hov {
        stack = stack.child(
            RectNode::new()
                .size(w, 30)
                .radius(theme::SHAPE_FULL)
                .bg(config::alpha(ink, Layer::Hover.alpha())),
        );
    }
    stack
        .child(
            Row::new()
                .gap(5)
                .child(
                    TextNode::new(glyph_text)
                        .size(theme::TYPE_BODY_SMALL)
                        .family(Family::Mono)
                        .color(ink),
                )
                .child(
                    TextNode::new(label)
                        .size(theme::TYPE_LABEL_SMALL)
                        .family(Family::Sans)
                        .color(ink),
                ),
        )
        .into()
}

pub fn build(app: &AppState, inner: u32, centered: bool) -> Node {
    let t = theme::t();
    let q = &app.model.launcher_query;
    let placeholder = q.is_empty();
    let shown = if placeholder {
        "Search apps, files…".to_string()
    } else {
        q.clone()
    };

    let field = Frame::new(
        Row::new()
            .gap(8)
            .child(
                TextNode::new(glyph::SEARCH)
                    .size(theme::TYPE_TITLE_MEDIUM)
                    .family(Family::Mono)
                    .color(t.on_surface_variant),
            )
            .child(
                TextNode::new(shown)
                    .size(theme::TYPE_TITLE_MEDIUM)
                    .family(Family::Sans)
                    .color(if placeholder {
                        t.on_surface_variant
                    } else {
                        t.on_surface
                    }),
            ),
    )
    .size(inner, 56)
    .radius(theme::SHAPE_FULL)
    .bg(t.surface_container_high);

    let results = &app.model.launcher_results;
    let sel = app.model.launcher_sel.min(results.len().saturating_sub(1));
    let start = if results.len() > 8 {
        sel.saturating_sub(7)
    } else {
        0
    };
    let mut visible = if centered { 8 } else { 7 };
    // The confirm row's 40 px buttons are 10 px taller than the power row, and
    // the centred launcher card's height is fixed: keep one result row back
    // while a power confirmation is showing so Cancel/Yes stay inside it.
    if centered && app.model.power_confirm.is_some() {
        visible -= 1;
    }
    let mut col = Column::new().gap(6).align(Align::Stretch).child(field);
    if results.is_empty() {
        col = col.child(
            TextNode::new(if q.is_empty() {
                "No applications found"
            } else {
                "No matches"
            })
            .size(theme::TYPE_BODY_MEDIUM)
            .family(Family::Sans)
            .color(t.on_surface_variant),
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
                    Some(px) => {
                        content = content.child(ImageNode::new(px).size(26).radius(theme::SHAPE_SM))
                    }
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
                                    .size(theme::TYPE_BODY_MEDIUM)
                                    .family(Family::Mono)
                                    .color(t.on_primary_container)
                                    .halign(crate::ui::scene::HAlign::Center),
                            )
                            .size(26, 26)
                            .radius(theme::SHAPE_SM)
                            .bg(t.primary_container),
                        );
                    }
                }
                content = content.child(
                    Column::new()
                        .gap(0)
                        .child(
                            TextNode::new(a.name.clone())
                                .size(theme::TYPE_TITLE_MEDIUM)
                                .family(Family::Sans)
                                .color(if selected {
                                    t.on_secondary_container
                                } else {
                                    t.on_surface
                                }),
                        )
                        .child(
                            TextNode::new(crate::panels::elide(
                                Family::Sans,
                                &a.comment,
                                inner.saturating_sub(70),
                                &app.fonts,
                                theme::TYPE_LABEL_SMALL,
                            ))
                            .size(theme::TYPE_LABEL_SMALL)
                            .family(Family::Sans)
                            .color(if selected {
                                t.on_secondary_container
                            } else {
                                t.on_surface_variant
                            })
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
                            .size(theme::TYPE_TITLE_LARGE)
                            .family(Family::Mono)
                            .color(if selected {
                                t.on_secondary_container
                            } else {
                                t.on_surface_variant
                            }),
                    )
                    .child(
                        Column::new()
                            .gap(0)
                            .child(
                                TextNode::new(name)
                                    .size(theme::TYPE_TITLE_MEDIUM)
                                    .family(Family::Sans)
                                    .color(if selected {
                                        t.on_secondary_container
                                    } else {
                                        t.on_surface
                                    }),
                            )
                            .child(
                                TextNode::new(crate::panels::elide(
                                    Family::Mono,
                                    &parent,
                                    inner.saturating_sub(50),
                                    &app.fonts,
                                    theme::TYPE_LABEL_SMALL,
                                ))
                                .size(theme::TYPE_LABEL_SMALL)
                                .family(Family::Mono)
                                .color(if selected {
                                    t.on_secondary_container
                                } else {
                                    t.on_surface_variant
                                })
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
            .size(theme::TYPE_LABEL_SMALL)
            .family(Family::Sans)
            .tracking(theme::TRACK_LABEL)
            .color(t.on_surface_variant),
    );
    col = col.child(RectNode::new().size(inner, 1).bg(t.outline_variant));

    let footer = if let Some(action) = app.model.power_confirm {
        let cancel = components::button(
            components::Button::Text,
            "Cancel",
            Target::PowerCancel,
            app.input.hover.as_ref() == Some(&Target::PowerCancel),
        );
        let yes = components::button(
            components::Button::Tonal,
            "Yes",
            Target::PowerConfirm,
            app.input.hover.as_ref() == Some(&Target::PowerConfirm),
        );
        Row::new()
            .gap(8)
            .child(
                TextNode::new(format!("Confirm {}?", action.label()))
                    .size(theme::TYPE_BODY_MEDIUM)
                    .family(Family::Sans)
                    .color(t.on_surface),
            )
            .spacer()
            .child(cancel)
            .child(yes)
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
