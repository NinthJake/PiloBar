//! Notification toasts: up to four cards in the top-right stack.

use crate::app::surface::Hit;
use crate::app::AppState;
use crate::config::{self, alpha, glyph, scheme};
use crate::model::Target;
use crate::panels::wrap;
use crate::ui::render::font::Family;
use crate::ui::scene::{Align, Column, Frame, ImageNode, Item, RectNode, Row, Stack, TextNode};

pub struct ToastScene {
    pub items: Vec<Item>,
    pub hits: Vec<Hit>,
    pub input: Vec<[i32; 4]>,
}

pub fn build(app: &AppState, _out_idx: usize) -> Option<ToastScene> {
    let s = scheme();
    let subtext = [
        (s.fg[0] as f32 * 0.56 + s.muted[0] as f32 * 0.44) as u8,
        (s.fg[1] as f32 * 0.56 + s.muted[1] as f32 * 0.44) as u8,
        (s.fg[2] as f32 * 0.56 + s.muted[2] as f32 * 0.44) as u8,
        255,
    ];
    let card_w = 364u32;
    let inner = card_w - 20;
    let mut col = Column::new().gap(8).align(Align::Stretch);
    for (i, t) in app.model.toasts.iter().take(4).enumerate() {
        let icon = app.icons.get(&t.icon, 28);
        let mut head = Row::new().gap(8);
        match icon {
            Some(px) => head = head.child(ImageNode::new(px).size(28).radius(6.0)),
            None => {
                head = head.child(
                    Frame::new(
                        TextNode::new(glyph::NOTIFICATIONS)
                            .size(config::FONT_HEAD)
                            .family(Family::Mono)
                            .color(s.teal)
                            .halign(crate::ui::scene::HAlign::Center),
                    )
                    .size(28, 28)
                    .radius(6.0)
                    .bg(alpha(s.steel, 0.18)),
                );
            }
        }
        let title = if t.summary.is_empty() {
            t.app.clone()
        } else {
            t.summary.clone()
        };
        let app_line = if t.app.is_empty() {
            String::new()
        } else {
            t.app.to_uppercase()
        };
        head = head.child(
            Column::new()
                .gap(1)
                .child(
                    TextNode::new(app_line)
                        .size(config::FONT_MICRO)
                        .family(Family::Sans)
                        .tracking(0.6)
                        .color(s.muted),
                )
                .child(
                    TextNode::new(wrap(
                        &title,
                        inner.saturating_sub(70),
                        2,
                        &app.fonts,
                        config::FONT_SIZE,
                    ))
                    .size(config::FONT_SIZE)
                    .family(Family::Sans)
                    .color(s.fg),
                ),
        );
        head = head.spacer();
        let hov_close = app.input.hover.as_ref() == Some(&Target::NotifClose(i));
        head = head.child(
            Stack::new()
                .child(RectNode::new().size(20, 20).tag(Target::NotifClose(i)))
                .child(RectNode::new().size(20, 20).radius(5.0).bg(if hov_close {
                    alpha(s.error, 0.2)
                } else {
                    [0, 0, 0, 0]
                }))
                .child(
                    TextNode::new(glyph::CLOSE)
                        .size(config::FONT_MICRO)
                        .family(Family::Mono)
                        .color(if hov_close {
                            s.error
                        } else {
                            s.muted
                        }),
                ),
        );

        let mut body = Column::new().gap(4).align(Align::Stretch).child(head);
        if !t.body.is_empty() {
            body = body.child(
                TextNode::new(wrap(&t.body, inner, 3, &app.fonts, config::FONT_SMALL))
                    .size(config::FONT_SMALL)
                    .family(Family::Sans)
                    .color(alpha(subtext, 0.95)),
            );
        }
        let actions: Vec<(usize, &(String, String))> = t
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
                row = row.child(
                    Stack::new()
                        .child(
                            RectNode::new()
                                .size(app.fonts.measure(Family::Sans, label, config::FONT_CAPTION, 0.0) + 16, 24)
                                .tag(Target::NotifAction(i, ai)),
                        )
                        .child(
                            RectNode::new()
                                .size(app.fonts.measure(Family::Sans, label, config::FONT_CAPTION, 0.0) + 16, 24)
                                .radius(6.0)
                                .bg(if hov {
                                    alpha(s.teal, 0.2)
                                } else {
                                    alpha(s.line, 0.6)
                                }),
                        )
                        .child(
                            TextNode::new(label.clone())
                                .size(config::FONT_CAPTION)
                                .family(Family::Sans)
                                .color(if hov { s.teal } else { s.fg }),
                        ),
                );
            }
            body = body.child(row);
        }

        let hov = t.hovered;
        let card = Frame::new(body)
            .size(card_w, 0)
            .pad(10)
            .radius(10.0)
            .bg(alpha(s.bg, 0.96))
            .border(
                1.0,
                alpha(
                    if hov { s.teal } else { s.line },
                    if hov { 0.55 } else { 0.9 },
                ),
            )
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
