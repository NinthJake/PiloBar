//! The app launcher: search field, results, keyboard selection.

use crate::app::AppState;
use crate::config::glyph;
use crate::model::{LauncherItem, PowerAction, Target};
use crate::panels::row;
use crate::ui::components;
use crate::ui::render::font::Family;
use crate::ui::scene::{
    Align, Column, Ctx, Frame, ImageNode, Node, RectNode, Row, Stack, TextNode,
};
use crate::ui::theme;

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
    let feedback = app.panel_feedback(&target);
    let gw = app
        .fonts
        .measure(Family::Mono, glyph_text, theme::TYPE_BODY_SMALL, 0.0);
    let lw = app
        .fonts
        .measure(Family::Sans, label, theme::TYPE_LABEL_SMALL, 0.0);
    let w = gw + lw + theme::SPACE_XS + 2 * theme::SPACE_SM;
    let ink = if danger { t.error } else { t.primary };
    let mut stack = Stack::new().child(RectNode::new().size(w, 30).tag(target));
    if let Some(bg) = feedback.veil(ink) {
        stack = stack.child(RectNode::new().size(w, 30).radius(theme::SHAPE_FULL).bg(bg));
    }
    stack
        .child(
            Row::new()
                .gap(theme::SPACE_XS)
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

/// First result row drawn so the selected one is inside the window.
fn window_start(sel: usize, len: usize, visible: usize) -> usize {
    if visible == 0 || len <= visible {
        0
    } else {
        sel.min(len - 1).saturating_sub(visible - 1)
    }
}

const CARD_GAP: u32 = 6;
const ROW_H: u32 = 46;

/// Total height of the launcher column for `rows` result rows: field, rows,
/// hint, divider, footer, plus one gap between each pair of children.
fn column_height(rows: usize, chrome_h: u32, empty_h: u32) -> u32 {
    let has_empty = empty_h > 0;
    let children = 4 + rows + usize::from(has_empty);
    chrome_h + rows as u32 * ROW_H + empty_h + CARD_GAP * (children as u32 - 1)
}

/// The most result rows that fit the card's content height, capped at the
/// caller's list window (8 centred, 7 anchored, one less while confirming).
fn fit_visible_rows(max_rows: usize, avail_h: u32, chrome_h: u32) -> usize {
    let mut rows = max_rows;
    while rows > 0 && column_height(rows, chrome_h, 0) > avail_h {
        rows -= 1;
    }
    rows
}

pub fn build(app: &AppState, inner: u32, centered: bool, avail_h: Option<u32>) -> Node {
    let t = theme::t();
    let q = &app.model.launcher_query;
    let placeholder = q.is_empty();
    let shown = if placeholder {
        "Search apps, files…".to_string()
    } else {
        q.clone()
    };

    let field: Node = Frame::new(
        Row::new()
            .gap(theme::SPACE_SM)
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
    .bg(t.surface_container_high)
    .into();

    let results = &app.model.launcher_results;
    let sel = app.model.launcher_sel.min(results.len().saturating_sub(1));
    let mut max_rows = if centered { 8 } else { 7 };
    // The confirm row's 40 px buttons are 10 px taller than the compact power
    // row and the launcher card's height is fixed (560 centred, 520 anchored):
    // keep one result row back while a power confirmation is showing so
    // Cancel/Yes stay inside the card.
    if app.model.power_confirm.is_some() {
        max_rows -= 1;
    }

    let hint = if centered {
        "Enter open · ↑↓ select · Esc close"
    } else {
        "Enter open · Esc close"
    };
    let hint_node: Node = TextNode::new(hint)
        .size(theme::TYPE_LABEL_SMALL)
        .family(Family::Sans)
        .tracking(theme::TRACK_LABEL)
        .color(t.on_surface_variant)
        .into();
    let divider: Node = RectNode::new().size(inner, 1).bg(t.outline_variant).into();
    let empty_node: Option<Node> = results.is_empty().then(|| {
        TextNode::new(if q.is_empty() {
            "No applications found"
        } else {
            "No matches"
        })
        .size(theme::TYPE_BODY_MEDIUM)
        .family(Family::Sans)
        .color(t.on_surface_variant)
        .into()
    });
    let footer: Node = if let Some(action) = app.model.power_confirm {
        let cancel = components::button(
            components::Button::Text,
            "Cancel",
            Target::PowerCancel,
            app.panel_feedback(&Target::PowerCancel),
        );
        let yes = components::button(
            components::Button::Tonal,
            "Yes",
            Target::PowerConfirm,
            app.panel_feedback(&Target::PowerConfirm),
        );
        Row::new()
            .gap(theme::SPACE_SM)
            .child(
                TextNode::new(format!("Confirm {}?", action.label()))
                    .size(theme::TYPE_BODY_MEDIUM)
                    .family(Family::Sans)
                    .color(t.on_surface),
            )
            .spacer()
            .child(cancel)
            .child(yes)
            .into()
    } else {
        Row::new()
            .gap(theme::SPACE_XS)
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
            .into()
    };
    let ctx = Ctx { fonts: &app.fonts };
    let chrome_h = field.measure(&ctx).h
        + hint_node.measure(&ctx).h
        + divider.measure(&ctx).h
        + footer.measure(&ctx).h;
    let visible = match avail_h {
        Some(avail) => fit_visible_rows(max_rows, avail, chrome_h),
        None => max_rows,
    };
    let start = window_start(sel, results.len(), visible);
    let mut col = Column::new()
        .gap(CARD_GAP)
        .align(Align::Stretch)
        .child(field);
    if let Some(empty) = empty_node {
        col = col.child(empty);
    }
    for (rank, hit) in results.iter().enumerate().skip(start).take(visible) {
        let selected = rank == sel;
        match hit {
            LauncherItem::AllApps => {}
            LauncherItem::App(hit) => {
                let Some(a) = app.model.apps.get(hit.app) else {
                    continue;
                };
                let icon = app
                    .icons
                    .get(&a.icon, 26)
                    .or_else(|| app.icons.get(&a.name, 26));
                let mut content = Row::new().gap(theme::SPACE_SM);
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
                                    .color(t.on_surface_variant)
                                    .halign(crate::ui::scene::HAlign::Center),
                            )
                            .size(26, 26)
                            .radius(theme::SHAPE_SM)
                            .bg(t.surface_container_highest),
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
            LauncherItem::File(path) => {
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
                    .gap(theme::SPACE_SM)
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

    col = col.child(hint_node);
    col = col.child(divider);
    col = col.child(footer);
    col.into()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn painter() -> crate::ui::render::font::Painter {
        for p in crate::config::SANS_FONTS {
            if let Ok(px) = crate::ui::render::font::Painter::new(p) {
                return px;
            }
        }
        panic!("no test font available");
    }

    #[test]
    fn launcher_rows_fit_fixed_and_constrained_cards() {
        let fonts = crate::ui::render::font::FontSet::new(painter(), painter());
        let ctx = Ctx { fonts: &fonts };
        let hint: Node = TextNode::new("Enter open · ↑↓ select · Esc close")
            .size(theme::TYPE_LABEL_SMALL)
            .family(Family::Sans)
            .tracking(theme::TRACK_LABEL)
            .into();
        let chrome = 56 + hint.measure(&ctx).h + 1 + 30;
        // Full centered (560) and anchored (520) cards keep their row budgets.
        let centered_avail = 560 - (theme::SPACE_LG + theme::SPACE_SM);
        let centered = fit_visible_rows(8, centered_avail, chrome);
        let anchored = fit_visible_rows(7, 520 - 32, chrome);
        assert_eq!(centered, 8, "chrome {chrome}");
        assert_eq!(anchored, 7, "chrome {chrome}");
        assert!(column_height(centered, chrome, 0) <= centered_avail);
        assert!(column_height(anchored, chrome, 0) <= 520 - 32);
        // A constrained logical screen (640×360) clamps the card to 320:
        // less rows are picked and the hint/footer still fit inside.
        let avail = 320 - (theme::SPACE_LG + theme::SPACE_SM);
        let constrained = fit_visible_rows(8, avail, chrome);
        assert!(constrained >= 1 && constrained < 8);
        assert!(column_height(constrained, chrome, 0) <= avail);
        assert!(column_height(constrained + 1, chrome, 0) > avail);
    }

    #[test]
    fn the_selected_result_stays_inside_the_drawn_window() {
        // While the power confirm is up the list shows one row less: the 8th
        // match (sel = 7 over 9 results) must scroll into view.
        assert_eq!(window_start(7, 9, 7), 1);
        assert_eq!(window_start(7, 9, 8), 0);
        assert_eq!(window_start(8, 9, 8), 1);
        assert_eq!(window_start(8, 9, 7), 2);
        assert_eq!(window_start(0, 9, 7), 0);
        // Shorter than the window, or empty: always start at the top.
        assert_eq!(window_start(3, 5, 8), 0);
        assert_eq!(window_start(0, 0, 8), 0);
    }
}
