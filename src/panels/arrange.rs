//! The full-screen monitor arrangement overlay (`pilo toggle arrange`): a
//! scrim, a large canvas of every enabled monitor and the same drag behaviour
//! as the settings window's Displays page — the logic lives in
//! `crate::arrange`, this only draws it and routes the pointer.

use crate::app::surface::Hit;
use crate::app::AppState;
use crate::arrange::{drag_view_map, fit_map, logical_size, CanvasMap};
use crate::model::Target;
use crate::panels::PanelScene;
use crate::ui::render::fb::Rect;
use crate::ui::render::font::Family;
use crate::ui::scene::{self, HAlign, Item, Node, Style, TextNode, VAlign};
use crate::ui::theme;

/// The card that holds the title, the canvas and the hint.
fn card_rect(sw: u32, sh: u32) -> Rect {
    let w = (sw * 86 / 100).min(1600).max(sw.min(320));
    let h = (sh * 80 / 100).min(1000).max(sh.min(240));
    Rect::new(sw.saturating_sub(w) / 2, sh.saturating_sub(h) / 2, w, h)
}

/// Where the monitors are drawn, inside the card.
pub fn canvas_area(sw: u32, sh: u32) -> Rect {
    let c = card_rect(sw, sh);
    let pad = 24;
    Rect::new(
        c.x + pad,
        c.y + 72,
        c.w.saturating_sub(pad * 2),
        c.h.saturating_sub(72 + 56),
    )
}

/// The canvas transform for the current monitor positions.
pub fn rest_map(app: &AppState, out_idx: usize) -> Option<CanvasMap> {
    let out = app.outs.get(out_idx)?;
    let area = canvas_area(out.screen_w.max(1), out.screen_h.max(1));
    fit_map(app, area, |i| {
        let m = &app.model.comp.monitors[i];
        (m.x as f32, m.y as f32)
    })
}

fn label(
    items: &mut Vec<Item>,
    app: &AppState,
    value: &str,
    area: Rect,
    size: f32,
    color: crate::config::Rgba,
    family: Family,
    align: HAlign,
) {
    let node: Node = TextNode::new(value)
        .size(size)
        .family(family)
        .color(color)
        .halign(align)
        .valign(VAlign::Center)
        .into();
    items.extend(scene::layout(&node, area, &app.fonts));
}

pub fn build(app: &AppState, out_idx: usize) -> Option<PanelScene> {
    let out = app.outs.get(out_idx)?;
    let (sw, sh) = (out.screen_w.max(1), out.screen_h.max(1));
    let tk = theme::t();
    let screen = Rect::new(0, 0, sw, sh);
    let mut items: Vec<Item> = Vec::new();
    // The click-outside backdrop is also the dimming scrim.
    items.extend(scene::layout(
        &crate::ui::components::scrim(Target::ClosePanel),
        screen,
        &app.fonts,
    ));
    let card = card_rect(sw, sh);
    items.push(Item::Rect {
        rect: card,
        style: Style::default()
            .bg(tk.surface_container)
            .radius(theme::SHAPE_XL),
        tag: Some(Target::PanelBody),
    });
    label(
        &mut items,
        app,
        "Arrange displays",
        Rect::new(card.x + 24, card.y + 20, card.w.saturating_sub(48), 36),
        theme::TYPE_TITLE_LARGE,
        tk.on_surface,
        Family::Sans,
        HAlign::Left,
    );
    let area = canvas_area(sw, sh);
    items.push(Item::Rect {
        rect: area,
        style: Style::default()
            .bg(tk.surface_container_low)
            .radius(theme::SHAPE_LG),
        tag: Some(Target::PanelBody),
    });

    let monitors = &app.model.comp.monitors;
    let drag = app.arrange_drag.as_ref();
    let rest = drag.map(|d| d.map).or_else(|| rest_map(app, out_idx));
    let mut hits: Vec<Hit> = Vec::new();
    if let Some(map) = rest {
        // When neighbours make room the layout can grow past the canvas, so
        // the view zooms to fit them, anchored on the held monitor.
        let view = match drag {
            Some(d) if !d.push.is_empty() => drag_view_map(app, d, area),
            _ => map,
        };
        let mut cards: Vec<(usize, Rect, bool)> = Vec::new();
        for (i, m) in monitors.iter().enumerate() {
            if m.disabled {
                continue;
            }
            let (px, py) = drag
                .map(|d| d.shown_position(i))
                .unwrap_or((m.x as f32, m.y as f32));
            let (lw, lh) = logical_size(m);
            let r = Rect::intersect(view.rect(px, py, lw, lh), area);
            if r.w == 0 || r.h == 0 {
                continue;
            }
            cards.push((i, r, drag.is_some_and(|d| d.idx == i)));
        }
        // The dragged monitor stays on top so it can pass over the rest.
        cards.sort_by_key(|(_, _, selected)| *selected);
        for (i, r, selected) in cards {
            let m = &monitors[i];
            let hovered = !selected && app.input.hover == Some(Target::ArrangeMon(i));
            items.push(Item::Rect {
                rect: r,
                style: Style::default()
                    .bg(if selected || hovered {
                        tk.surface_container_highest
                    } else {
                        tk.surface_container_high
                    })
                    .radius(theme::SHAPE_SM)
                    .border(
                        if selected { 2.0 } else { 1.0 },
                        if selected || hovered {
                            tk.primary
                        } else {
                            tk.outline_variant
                        },
                    ),
                tag: Some(Target::ArrangeMon(i)),
            });
            let inner = r.w.saturating_sub(8);
            let show_res = r.h >= 40;
            let show_coords = selected && r.h >= 60;
            let lines = 1 + u32::from(show_res) + u32::from(show_coords);
            let block_h = lines * 18;
            let top = if r.h > block_h {
                r.y + (r.h - block_h) / 2
            } else {
                r.y + 2
            };
            label(
                &mut items,
                app,
                &format!("{}  {}", i + 1, m.name),
                Rect::new(r.x + 4, top, inner, 18),
                theme::TYPE_BODY_MEDIUM,
                if selected { tk.primary } else { tk.on_surface },
                Family::Sans,
                HAlign::Center,
            );
            let mut ty = top + 18;
            if show_res {
                label(
                    &mut items,
                    app,
                    &format!("{}×{}", m.w, m.h),
                    Rect::new(r.x + 4, ty, inner, 18),
                    theme::TYPE_LABEL_SMALL,
                    tk.on_surface_variant,
                    Family::Mono,
                    HAlign::Center,
                );
                ty += 18;
            }
            if show_coords {
                let (dx, dy) = drag.map(|d| d.pos).unwrap_or((m.x, m.y));
                label(
                    &mut items,
                    app,
                    &format!("{dx},{dy}"),
                    Rect::new(r.x + 4, ty, inner, 18),
                    theme::TYPE_LABEL_SMALL,
                    tk.primary,
                    Family::Mono,
                    HAlign::Center,
                );
            }
        }
    } else {
        label(
            &mut items,
            app,
            "No monitors reported by the compositor.",
            area,
            theme::TYPE_BODY_MEDIUM,
            tk.on_surface_variant,
            Family::Sans,
            HAlign::Center,
        );
    }
    let hint = if drag.is_some_and(|d| !d.push.is_empty()) {
        "Making room — move the monitor away to undo, or release to keep."
    } else if drag.is_some() {
        "Edges and centres snap · hold over a display for a second to make room."
    } else if !app.arrange_notice.is_empty() {
        app.arrange_notice.as_str()
    } else {
        "Drag a monitor; edges and centres snap. Release to apply · Esc closes."
    };
    label(
        &mut items,
        app,
        hint,
        Rect::new(
            card.x + 24,
            card.bottom().saturating_sub(48),
            card.w.saturating_sub(48),
            32,
        ),
        theme::TYPE_BODY_MEDIUM,
        tk.on_surface_variant,
        Family::Sans,
        HAlign::Left,
    );

    let t = app.panel_t.value().clamp(0.0, 1.0);
    if crate::config::motion_on() {
        scene::fade_items(&mut items, t);
    }
    for it in &items {
        if let Some((rect, target)) = super::hit_of(it) {
            hits.push(Hit {
                rect,
                target: target.clone(),
            });
        }
    }
    Some(PanelScene { items, hits })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_canvas_sits_inside_the_card_on_any_screen() {
        for (sw, sh) in [(2560, 1440), (1280, 720), (640, 360), (320, 240)] {
            let card = card_rect(sw, sh);
            let c = canvas_area(sw, sh);
            assert!(card.x + card.w <= sw && card.y + card.h <= sh, "{sw}x{sh}");
            assert!(c.x >= card.x && c.y >= card.y, "{sw}x{sh}");
            assert!(c.x + c.w <= card.x + card.w, "{sw}x{sh}");
            assert!(c.y + c.h <= card.y + card.h, "{sw}x{sh}");
        }
    }
}
