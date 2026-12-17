//! Notification toasts: a stack of up to four cards at the top (or bottom)
//! right.
//!
//! The stack never clips: the layer's band is measured against each card
//! (`Node::measure`, like the dashboard's rows) and only the newest cards that
//! fit are kept, oldest dropped. Four normal cards (one-line title, two-line
//! body, an action row) fit the 604 px band the 620 px layer leaves; taller
//! ones push the older cards out. There is always one card.

use crate::app::surface::Hit;
use crate::app::AppState;
use crate::config::glyph;
use crate::model::Target;
use crate::panels::wrap;
use crate::ui::components;
use crate::ui::render::font::Family;
use crate::ui::scene::{Align, Column, Frame, ImageNode, Item, RectNode, Row, Stack, TextNode};
use crate::ui::theme;

pub struct ToastScene {
    pub items: Vec<Item>,
    pub hits: Vec<Hit>,
    pub input: Vec<[i32; 4]>,
}

pub fn build(app: &AppState, out_idx: usize) -> Option<ToastScene> {
    let t = theme::t();
    let card_w = 364u32;
    let inner = card_w - 2 * theme::SPACE_MD;
    // 8 px margin above and below the stack (the layer is 16 px taller).
    let band_h = app.outs[out_idx].toast_size.1.saturating_sub(16);
    let ctx = crate::ui::scene::Ctx { fonts: &app.fonts };
    let mut col = Column::new().gap(theme::SPACE_SM).align(Align::Stretch);
    let mut used = 0;
    let mut shown = 0;
    for (i, tst) in app.model.toasts.iter().take(4).enumerate() {
        let icon = app.icons.get(&tst.icon, 28);
        let mut head = Row::new().gap(theme::SPACE_SM);
        match icon {
            Some(px) => head = head.child(ImageNode::new(px).size(28).radius(theme::SHAPE_SM)),
            None => {
                head = head.child(
                    Frame::new(
                        TextNode::new(glyph::NOTIFICATIONS)
                            .size(crate::config::FONT_HEAD)
                            .family(Family::Mono)
                            .color(t.on_surface_variant)
                            .halign(crate::ui::scene::HAlign::Center),
                    )
                    .size(28, 28)
                    .radius(theme::SHAPE_SM)
                    .bg(t.surface_container_highest),
                );
            }
        }
        let title = if tst.summary.is_empty() {
            tst.app.clone()
        } else {
            crate::history::plain(&tst.summary)
        };
        let app_line = if tst.app.is_empty() {
            String::new()
        } else {
            tst.app.to_uppercase()
        };
        head = head.child(
            Column::new()
                .gap(1)
                .child(
                    TextNode::new(app_line)
                        .size(theme::TYPE_LABEL_SMALL)
                        .family(Family::Sans)
                        .tracking(theme::TRACK_LABEL)
                        .color(t.on_surface_variant),
                )
                .child(
                    TextNode::new(wrap(
                        &title,
                        inner.saturating_sub(70),
                        2,
                        &app.fonts,
                        theme::TYPE_TITLE_MEDIUM,
                    ))
                    .size(theme::TYPE_TITLE_MEDIUM)
                    .family(Family::Sans)
                    .tracking(theme::TRACK_TITLE)
                    .color(t.on_surface),
                ),
        );
        head = head.spacer();
        let close_target = Target::NotifClose(i);
        let close_fb = app.toast_feedback(out_idx, &close_target);
        let mut close = Stack::new().child(RectNode::new().size(24, 24).tag(close_target));
        if let Some(bg) = close_fb.veil(t.error) {
            close = close.child(
                RectNode::new()
                    .size(24, 24)
                    .radius(theme::SHAPE_FULL)
                    .bg(bg),
            );
        }
        head = head.child(
            close.child(
                TextNode::new(glyph::CLOSE)
                    .size(theme::TYPE_LABEL_SMALL)
                    .family(Family::Mono)
                    .color(theme::mix(t.on_surface_variant, t.error, close_fb.0 / 0.08)),
            ),
        );

        let mut body = Column::new()
            .gap(theme::SPACE_XS)
            .align(Align::Stretch)
            .child(head);
        let plain_body = crate::history::plain(&tst.body);
        if !plain_body.trim().is_empty() {
            body = body.child(
                TextNode::new(wrap(
                    &plain_body,
                    inner,
                    3,
                    &app.fonts,
                    theme::TYPE_BODY_MEDIUM,
                ))
                .size(theme::TYPE_BODY_MEDIUM)
                .family(Family::Sans)
                .tracking(theme::TRACK_BODY)
                .color(t.on_surface_variant),
            );
        }
        let actions: Vec<(usize, &(String, String))> = tst
            .actions
            .iter()
            .enumerate()
            .filter(|(_, (k, _))| k != "default")
            .take(3)
            .collect();
        if !actions.is_empty() {
            let mut row = Row::new().gap(theme::SPACE_SM);
            for (ai, (_, label)) in actions {
                let target = Target::NotifAction(i, ai);
                let feedback = app.toast_feedback(out_idx, &target);
                row = row.child(components::button(
                    components::Button::Text,
                    label,
                    target,
                    feedback,
                ));
            }
            body = body.child(row);
        }

        let card_fb = app.toast_feedback(out_idx, &Target::NotifDefault(i));
        let card: crate::ui::scene::Node = Frame::new(body)
            .size(card_w, 0)
            .pad(theme::SPACE_MD)
            .radius(theme::SHAPE_LG)
            .bg(card_fb.over(t.surface_container_high, t.on_surface))
            .tag(Target::NotifDefault(i))
            .into();
        // Keep the newest cards that fit; the first one is always shown.
        let h = card.measure(&ctx).h;
        let gap = if shown == 0 { 0 } else { theme::SPACE_SM };
        if shown > 0 && used + gap + h > band_h {
            break;
        }
        used += gap + h;
        shown += 1;
        col = col.child(card);
    }

    let root: crate::ui::scene::Node = col.into();
    let items = crate::ui::scene::layout(
        &root,
        crate::ui::render::fb::Rect::new(8, 8, card_w, band_h),
        &app.fonts,
    );
    let mut hits = Vec::new();
    for it in &items {
        if let Some((rect, target)) = hit_of(it) {
            hits.push(Hit {
                rect,
                target: target.clone(),
            });
        }
    }
    // Only the cards take input; the empty stack is click-through. Use one
    // rect per card (the union of its targets is the card itself).
    let input: Vec<[i32; 4]> = hits
        .iter()
        .filter(|h| matches!(h.target, Target::NotifDefault(_)))
        .map(|h| {
            [
                h.rect.x as i32,
                h.rect.y as i32,
                h.rect.w as i32,
                h.rect.h as i32,
            ]
        })
        .collect();
    Some(ToastScene { items, hits, input })
}

fn hit_of(item: &Item) -> Option<(crate::ui::render::fb::Rect, &Target)> {
    match item {
        Item::Rect {
            rect, tag: Some(t), ..
        }
        | Item::Text {
            rect, tag: Some(t), ..
        }
        | Item::Icon {
            rect, tag: Some(t), ..
        }
        | Item::Image {
            rect, tag: Some(t), ..
        } => Some((*rect, t)),
        _ => None,
    }
}
