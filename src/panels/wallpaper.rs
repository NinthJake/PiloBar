//! The wallpaper carousel: a large centred stage with the selected picture
//! in the middle, neighbours shrinking and fading into the sides. Scrolling
//! moves the band and pans each picture slightly (parallax); the white frame
//! masks the edges of the photos.

use std::path::Path;
use std::sync::Arc;

use crate::app::surface::Hit;
use crate::app::AppState;
use crate::config::{self, alpha, glyph, scheme, Rgba};
use crate::model::Target;
use crate::panels::PanelScene;
use crate::ui::render::fb::Rect;
use crate::ui::render::font::{Family, FontSet};
use crate::ui::scene::{self, Frame, HAlign, Item, Node, RectNode, Row, Stack, TextNode, VAlign};

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

fn fit(text: &str, width: u32, size: f32, family: Family, app: &AppState) -> String {
    if app.fonts.measure(family, text, size, 0.0) <= width {
        return text.to_string();
    }
    let mut out = text.to_string();
    while !out.is_empty() && app.fonts.measure(family, &format!("{out}…"), size, 0.0) > width {
        out.pop();
    }
    format!("{out}…")
}

fn expand(r: Rect, d: u32) -> Rect {
    Rect::new(
        r.x.saturating_sub(d),
        r.y.saturating_sub(d),
        r.w + d * 2,
        r.h + d * 2,
    )
}

fn put_text(
    items: &mut Vec<Item>,
    app: &AppState,
    value: &str,
    area: Rect,
    size: f32,
    color: Rgba,
    family: Family,
    align: HAlign,
) {
    let node: Node = TextNode::new(value)
        .size(size)
        .family(family)
        .color(color)
        .halign(align)
        .valign(VAlign::Center)
        .width(area.w)
        .into();
    items.extend(scene::layout(&node, area, &app.fonts));
}

fn chip(app: &AppState, label: &str, target: Target, active: bool) -> Stack {
    let s = scheme();
    let hov = app.input.hover == Some(target.clone());
    let w = app.fonts.measure(Family::Sans, label, config::FONT_MICRO, 0.0) + 22;
    Stack::new()
        .child(RectNode::new().size(w, 30).tag(target))
        .child(
            Frame::new(
                TextNode::new(label)
                    .size(config::FONT_MICRO)
                    .family(Family::Sans)
                    .color(if active || hov { s.teal } else { s.fg }),
            )
            .size(w, 30)
            .radius(7.0)
            .bg(if active {
                alpha(s.teal, 0.14)
            } else if hov {
                alpha(s.steel, 0.2)
            } else {
                alpha(s.line, 0.6)
            }),
        )
}

fn tagged(item: &Item) -> Option<(Rect, &Target)> {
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

pub fn build(app: &AppState, out_idx: usize) -> Option<PanelScene> {
    let out = app.outs.get(out_idx)?;
    let (sw, sh) = (out.screen_w.max(640), out.screen_h.max(480));
    let s = scheme();
    let card_w = (sw as f32 * 0.80).round() as u32;
    let card_h = (sh as f32 * 0.80).round() as u32;
    let card = Rect::new(
        sw.saturating_sub(card_w) / 2,
        sh.saturating_sub(card_h) / 2,
        card_w,
        card_h,
    );
    let pad = (card_w as f32 * 0.025).max(24.0) as u32;
    let inner = Rect::new(card.x + pad, card.y, card.w.saturating_sub(pad * 2), card.h);

    let mut items: Vec<Item> = Vec::new();
    // Backdrop: clicking outside the card closes the picker.
    items.push(Item::Rect {
        rect: Rect::new(0, 0, sw, sh),
        style: scene::Style::default(),
        tag: Some(Target::ClosePanel),
    });
    // The large window.
    items.push(Item::Rect {
        rect: card,
        style: scene::Style::default()
            .bg(alpha(s.bg, 0.98))
            .radius(24.0)
            .border(1.5, alpha(s.line, 0.95)),
        tag: Some(Target::PanelBody),
    });

    let count = app.model.wallpapers.len();
    if count == 0 {
        put_text(
            &mut items,
            app,
            "No wallpapers in this folder",
            Rect::new(inner.x, card.y + card.h / 2, inner.w, 30),
            config::FONT_HEAD,
            s.muted,
            Family::Sans,
            HAlign::Center,
        );
        let mut hits = Vec::new();
        for it in &items {
            if let Some((rect, target)) = tagged(it) {
                hits.push(Hit {
                    rect,
                    target: target.clone(),
                });
            }
        }
        return Some(PanelScene { items, hits });
    }
    let sel = app.model.wall_sel.min(count - 1);
    let current_name = app
        .wall
        .current_for(&out.name)
        .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
        .unwrap_or_else(|| "—".into());

    put_text(
        &mut items,
        app,
        "WALLPAPERS",
        Rect::new(inner.x, card.y + 26, inner.w.saturating_sub(180), 30),
        config::FONT_TITLE,
        s.fg,
        Family::Sans,
        HAlign::Left,
    );
    put_text(
        &mut items,
        app,
        &format!("{} / {count}", sel + 1),
        Rect::new(inner.right().saturating_sub(180), card.y + 26, 180, 30),
        config::FONT_CAPTION,
        s.muted,
        Family::Mono,
        HAlign::Right,
    );
    put_text(
        &mut items,
        app,
        &fit(
            &current_name,
            inner.w.saturating_sub(360),
            config::FONT_CAPTION,
            Family::Mono,
            app,
        ),
        Rect::new(inner.x, card.y + 54, inner.w.saturating_sub(360), 20),
        config::FONT_CAPTION,
        s.muted,
        Family::Mono,
        HAlign::Left,
    );
    put_text(
        &mut items,
        app,
        "Scroll or ← → to browse · Enter to apply · Esc to close",
        Rect::new(inner.x, card.y + 54, inner.w, 20),
        config::FONT_MICRO,
        s.muted,
        Family::Sans,
        HAlign::Right,
    );

    // ---------------------------------------------------------- carousel --
    let scroll = app.wall_scroll.value();
    let cx = card.x as f32 + card.w as f32 / 2.0;
    let cy = card.y as f32 + card.h as f32 * 0.50;
    // Tall, slim, slightly slanted panels: the wallpaper fills the height
    // and the mask cuts its sides.
    let base_h = card.h as f32 * 0.68;
    let base_w = base_h * 0.60;
    let base_skew = base_h * 0.10;
    let step = base_w * 0.78;
    let base = scroll.round() as isize;
    let mut slots: Vec<(f32, usize)> = Vec::new();
    for j in -3..=3 {
        let i = (base + j).rem_euclid(count as isize) as usize;
        if slots.iter().any(|(_, si)| *si == i) {
            continue;
        }
        slots.push(((base + j) as f32 - scroll, i));
    }
    // Far cards first; the selected one lands on top.
    slots.sort_by(|a, b| b.0.abs().total_cmp(&a.0.abs()));

    for (d, i) in slots {
        let Some(px) = app.wall_thumbs.get(&app.model.wallpapers[i]) else {
            continue;
        };
        let a = d.abs();
        let scale = (1.0 - 0.23 * a).clamp(0.30, 1.0);
        let h = (base_h * scale).round().max(80.0) as u32;
        let w = (base_w * scale).round().max(40.0) as u32;
        let skew = (base_skew * scale).round().max(1.0) as i32;
        let bbox_w = w + skew as u32;
        let centre = cx + d * step;
        let x = (centre - bbox_w as f32 / 2.0).round() as i32;
        let y = (cy - h as f32 / 2.0).round() as i32;
        if x < 0 || y < 0 {
            continue;
        }
        let bbox = Rect::new(x as u32, y as u32, bbox_w, h);
        // Shapes have no clip of their own: a panel half outside the card
        // would paint its white frame onto the desktop. Keep complete panels
        // only; the carousel still has ±2 visible.
        if bbox.x < card.x
            || bbox.y < card.y
            || bbox.right() > card.right()
            || bbox.bottom() > card.bottom()
        {
            continue;
        }
        let opacity = (1.0 - 0.28 * a).clamp(0.0, 1.0);
        if opacity <= 0.01 {
            continue;
        }
        let border = if a < 0.5 { 6.0 } else { 4.0 };
        let white = [255, 255, 255, (opacity * 235.0) as u8];
        // White parallelogram frame behind the picture.
        let (bx, by) = (x as f32, y as f32);
        let (bw, bh) = (w as f32, h as f32);
        let (sk, b) = (skew as f32, border);
        items.push(Item::Shape {
            points: Arc::new(vec![
                (bx - b, by + bh + b),
                (bx + bw + b, by + bh + b),
                (bx + sk + bw + b, by - b),
                (bx + sk - b, by - b),
            ]),
            color: white,
            tag: None,
        });
        let clip = Rect::intersect(bbox, card);
        items.push(Item::Image {
            rect: bbox,
            radius: 0.0,
            src: px.clone(),
            clip: Some(clip),
            pan: (d * 0.7).clamp(-1.0, 1.0),
            skew: sk,
            opacity,
            tag: None,
        });
        // Invisible hit target over the visible part; the centre wins last.
        items.push(Item::Rect {
            rect: clip,
            style: scene::Style::default(),
            tag: Some(Target::WallPick(i)),
        });
    }

    let name = app
        .model
        .wallpapers
        .get(sel)
        .map(|p| file_name(p))
        .unwrap_or_default();
    let name_y = (cy + base_h / 2.0 + 20.0) as u32;
    put_text(
        &mut items,
        app,
        &fit(
            &name,
            card.w.saturating_sub(pad * 2),
            config::FONT_SIZE,
            Family::Sans,
            app,
        ),
        Rect::new(card.x + pad, name_y, card.w.saturating_sub(pad * 2), 22),
        config::FONT_SIZE,
        s.fg,
        Family::Sans,
        HAlign::Center,
    );

    // ------------------------------------------------------------ footer --
    let auto = if app.wall.auto {
        "Auto · on"
    } else {
        "Auto · off"
    };
    let shuffle = if app.wall.shuffle {
        "Shuffle · on"
    } else {
        "Shuffle · off"
    };
    let row = Row::new()
        .gap(8)
        .child(chip(app, auto, Target::WallAuto, app.wall.auto))
        .child(chip(
            app,
            &format!("Interval · {} min", app.wall.minutes),
            Target::WallInterval,
            false,
        ))
        .child(chip(app, shuffle, Target::WallShuffle, app.wall.shuffle))
        .spacer()
        .child(
            TextNode::new("Wheel or arrows move the carousel")
                .size(config::FONT_MICRO)
                .family(Family::Sans)
                .color(s.muted),
        );
    let footer_y = card.bottom().saturating_sub(64);
    let row: Node = row.into();
    items.extend(scene::layout(
        &row,
        Rect::new(card.x + pad, footer_y, card.w.saturating_sub(pad * 2), 30),
        &app.fonts,
    ));

    // Open animation (the panel tween also fades the pictures via opacity).
    if config::motion_on() {
        let raw = app.panel_t.value();
        let t = raw.clamp(0.0, 1.0);
        let sc = 0.94 + 0.06 * raw.clamp(0.0, 1.15);
        scene::scale_items_about(
            &mut items,
            sc,
            card.x as f32 + card.w as f32 / 2.0,
            card.y as f32 + card.h as f32 / 2.0,
        );
        scene::fade_items(&mut items, t);
    }

    let mut hits: Vec<Hit> = Vec::new();
    for it in &items {
        if let Some((rect, target)) = tagged(it) {
            hits.push(Hit {
                rect,
                target: target.clone(),
            });
        }
    }
    Some(PanelScene { items, hits })
}
