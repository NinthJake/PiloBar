//! Notification toasts: up to four cards in the top-right stack.

use crate::app::surface::Hit;
use crate::app::AppState;
use crate::config::glyph;
use crate::model::Target;
use crate::panels::wrap;
use crate::ui::components;
use crate::ui::render::font::Family;
use crate::ui::scene::{Align, Column, Frame, ImageNode, Item, RectNode, Row, Stack, TextNode};
use crate::ui::theme::{self, Layer};

pub struct ToastScene {
    pub items: Vec<Item>,
    pub hits: Vec<Hit>,
    pub input: Vec<[i32; 4]>,
}

pub fn build(app: &AppState, _out_idx: usize) -> Option<ToastScene> {
    let t = theme::t();
    let card_w = 364u32;
    let inner = card_w - 20;
    let mut col = Column::new().gap(8).align(Align::Stretch);
    for (i, tst) in app.model.toasts.iter().take(4).enumerate() {
        let icon = app.icons.get(&tst.icon, 28);
        let mut head = Row::new().gap(8);
        match icon {
            Some(px) => head = head.child(ImageNode::new(px).size(28).radius(theme::SHAPE_SM)),
            None => {
                head = head.child(
                    Frame::new(
                        TextNode::new(glyph::NOTIFICATIONS)
                            .size(crate::config::FONT_HEAD)
                            .family(Family::Mono)
                            .color(t.on_primary_container)
                            .halign(crate::ui::scene::HAlign::Center),
                    )
                    .size(28, 28)
                    .radius(theme::SHAPE_SM)
                    .bg(t.primary_container),
                );
            }
        }
        let title = if tst.summary.is_empty() {
            tst.app.clone()
        } else {
            tst.summary.clone()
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
        let hov_close = app.input.hover.as_ref() == Some(&Target::NotifClose(i));
        let mut close = Stack::new().child(RectNode::new().size(24, 24).tag(Target::NotifClose(i)));
        if hov_close {
            close = close.child(RectNode::new().size(24, 24).radius(theme::SHAPE_FULL).bg(
                theme::state(t.error, Layer::Hover, t.surface_container_high),
            ));
        }
        head = head.child(
            close.child(
                TextNode::new(glyph::CLOSE)
                    .size(theme::TYPE_LABEL_SMALL)
                    .family(Family::Mono)
                    .color(if hov_close {
                        t.error
                    } else {
                        t.on_surface_variant
                    }),
            ),
        );

        let mut body = Column::new().gap(4).align(Align::Stretch).child(head);
        if !tst.body.is_empty() {
            body = body.child(
                TextNode::new(wrap(
                    &tst.body,
                    inner,
                    3,
                    &app.fonts,
                    theme::TYPE_BODY_SMALL,
                ))
                .size(theme::TYPE_BODY_SMALL)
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
            let mut row = Row::new().gap(6);
            for (ai, (_, label)) in actions {
                let hov = app.input.hover.as_ref() == Some(&Target::NotifAction(i, ai));
                row = row.child(components::button(
                    components::Button::Text,
                    label,
                    Target::NotifAction(i, ai),
                    hov,
                ));
            }
            body = body.child(row);
        }

        let bg = if tst.hovered {
            theme::state(t.on_surface, Layer::Hover, t.surface_container_high)
        } else {
            t.surface_container_high
        };
        let card = Frame::new(body)
            .size(card_w, 0)
            .pad(10)
            .radius(theme::SHAPE_LG)
            .bg(bg)
            .tag(Target::NotifDefault(i));
        col = col.child(card);
    }

    let root: crate::ui::scene::Node = col.into();
    let items = crate::ui::scene::layout(
        &root,
        crate::ui::render::fb::Rect::new(8, 8, card_w, 524),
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
