//! The wallpaper carousel: a large centred stage with the selected picture
//! in the middle, neighbours shrinking and fading into the sides. Scrolling
//! moves the band and pans each picture slightly (parallax); the white frame
//! masks the edges of the photos.

use std::path::Path;
use std::sync::Arc;

use crate::app::surface::Hit;
use crate::app::AppState;
use crate::config::{self, Rgba};
use crate::model::Target;
use crate::panels::PanelScene;
use crate::ui::components::{self, Button};
use crate::ui::render::fb::Rect;
use crate::ui::render::font::Family;
use crate::ui::scene::{self, HAlign, Item, Node, Row, TextNode, VAlign};
use crate::ui::theme;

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

/// Horizontal displacement of a card `d` slots from the selected one. The
/// nearest pair keeps the full `step`; the per-slot step shrinks to 0.55 by the
/// third slot and stays there, so distant cards gather behind the neighbours
/// instead of spreading out linearly.
pub fn offset(d: f32, step: f32) -> f32 {
    let f = distance_factor(d.abs());
    if d < 0.0 {
        -step * f
    } else {
        step * f
    }
}

/// Integral of the per-slot spacing: 1 per slot up to the first, then easing
/// down to 0.55 per slot by the third.
fn distance_factor(a: f32) -> f32 {
    if a <= 1.0 {
        a
    } else if a <= 3.0 {
        let t = a - 1.0;
        1.0 + t - 0.1125 * t * t
    } else {
        2.55 + 0.55 * (a - 3.0)
    }
}

/// Fade a card out towards the window's sides. The band is a fraction of the
/// window width on each side; at the edge the card is gone, a band inside it
/// is fully opaque. Smoothstep, so the cards emerge from the side instead of
/// sitting at a constant partial opacity in the middle of the window.
pub fn side_fade(bbox: Rect, card: Rect) -> f32 {
    let band = (card.w as f32 * 0.22).max(60.0);
    let edge = bbox
        .x
        .saturating_sub(card.x)
        .min(card.right().saturating_sub(bbox.right())) as f32;
    let t = (edge / band).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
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
    let tk = theme::t();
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
            .bg(config::alpha(tk.surface_container_low, 0.98))
            .radius(theme::SHAPE_XL)
            .border(1.0, tk.outline_variant),
        tag: Some(Target::PanelBody),
    });

    let count = app.model.wallpapers.len();
    if count == 0 {
        put_text(
            &mut items,
            app,
            "No wallpapers in this folder",
            Rect::new(inner.x, card.y + card.h / 2, inner.w, 30),
            theme::TYPE_TITLE_MEDIUM,
            tk.on_surface_variant,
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
        theme::TYPE_TITLE_LARGE,
        tk.on_surface,
        Family::Sans,
        HAlign::Left,
    );
    put_text(
        &mut items,
        app,
        &format!("{} / {count}", sel + 1),
        Rect::new(inner.right().saturating_sub(180), card.y + 26, 180, 30),
        theme::TYPE_LABEL_SMALL,
        tk.on_surface_variant,
        Family::Mono,
        HAlign::Right,
    );
    put_text(
        &mut items,
        app,
        &fit(
            &current_name,
            inner.w.saturating_sub(360),
            theme::TYPE_LABEL_SMALL,
            Family::Mono,
            app,
        ),
        Rect::new(inner.x, card.y + 54, inner.w.saturating_sub(360), 20),
        theme::TYPE_LABEL_SMALL,
        tk.on_surface_variant,
        Family::Mono,
        HAlign::Left,
    );
    put_text(
        &mut items,
        app,
        "Scroll or ← → to browse · Enter to apply · Esc to close",
        Rect::new(inner.x, card.y + 54, inner.w, 20),
        theme::TYPE_LABEL_SMALL,
        tk.on_surface_variant,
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
        let centre = cx + offset(d, step);
        let x = (centre - bbox_w as f32 / 2.0).round() as i32;
        let y = (cy - h as f32 / 2.0).round() as i32;
        if x < 0 || y < 0 {
            continue;
        }
        let bbox = Rect::new(x as u32, y as u32, bbox_w, h);
        // Shapes have no clip of their own: a panel half outside the card
        // would paint its white frame onto the desktop. Keep complete panels
        // only; the side fade below takes the outermost ones to zero.
        if bbox.x < card.x
            || bbox.y < card.y
            || bbox.right() > card.right()
            || bbox.bottom() > card.bottom()
        {
            continue;
        }
        let opacity = (1.0 - 0.28 * a).clamp(0.0, 1.0) * side_fade(bbox, card);
        if opacity <= 0.01 {
            continue;
        }
        let border = if a < 0.5 { 6.0 } else { 4.0 };
        // The parallelogram frame is the theme's ink at the old white alpha;
        // pure white would blind a light-accent theme.
        let frame = config::alpha(tk.on_surface, opacity * 235.0 / 255.0);
        // Frame behind the picture.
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
            color: frame,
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
        theme::TYPE_TITLE_MEDIUM,
        tk.on_surface,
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
    let hov = |t: &Target| app.input.hover.as_ref() == Some(t);
    let row = Row::new()
        .gap(8)
        .child(components::button(
            if app.wall.auto {
                Button::Tonal
            } else {
                Button::Text
            },
            auto,
            Target::WallAuto,
            hov(&Target::WallAuto),
        ))
        .child(components::button(
            Button::Text,
            &format!("Interval · {} min", app.wall.minutes),
            Target::WallInterval,
            hov(&Target::WallInterval),
        ))
        .child(components::button(
            if app.wall.shuffle {
                Button::Tonal
            } else {
                Button::Text
            },
            shuffle,
            Target::WallShuffle,
            hov(&Target::WallShuffle),
        ))
        .spacer()
        .child({
            let label_w = |text: &str| {
                app.fonts
                    .measure(Family::Sans, text, theme::TYPE_TITLE_MEDIUM, 0.0)
                    + 32
            };
            let buttons = label_w(auto)
                + label_w(&format!("Interval · {} min", app.wall.minutes))
                + label_w(shuffle)
                + 16;
            let text = "Wheel or arrows move the carousel";
            let avail = card.w.saturating_sub(pad * 2 + buttons);
            TextNode::new(fit(text, avail, theme::TYPE_LABEL_SMALL, Family::Sans, app))
                .size(theme::TYPE_LABEL_SMALL)
                .family(Family::Sans)
                .color(tk.on_surface_variant)
        });
    let footer_y = card.bottom().saturating_sub(64);
    let row: Node = row.into();
    items.extend(scene::layout(
        &row,
        Rect::new(card.x + pad, footer_y, card.w.saturating_sub(pad * 2), 40),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spacing_gathers_far_cards_without_moving_the_nearest_pair() {
        let step = 300.0;
        assert_eq!(offset(0.0, step), 0.0);
        assert!((offset(1.0, step) - step).abs() < 1e-3);
        assert!((offset(-1.0, step) + step).abs() < 1e-3);

        let offs: Vec<f32> = [1.0, 1.5, 2.0, 2.5, 3.0, 3.5]
            .iter()
            .map(|d| offset(*d, step))
            .collect();
        for pair in offs.windows(2) {
            assert!(pair[1] > pair[0], "offset grows with distance");
        }
        let deltas: Vec<f32> = offs.windows(2).map(|p| p[1] - p[0]).collect();
        for pair in deltas.windows(2) {
            assert!(
                pair[1] <= pair[0] + 1e-4,
                "the per-slot step shrinks with distance"
            );
        }
        assert!(
            offset(3.0, step) - offset(2.0, step) <= step * 0.7 + 1e-3,
            "the third slot is at most 0.7 of the nearest step"
        );
    }

    #[test]
    fn a_card_is_gone_at_the_window_edge_and_opaque_a_band_inside() {
        let card = Rect::new(256, 144, 2048, 1152);
        let band = (card.w as f32 * 0.22) as u32;
        assert_eq!(
            side_fade(Rect::new(card.x, 300, 400, 700), card),
            0.0,
            "flush with the left edge"
        );
        assert!(
            (side_fade(Rect::new(card.x + band, 300, 400, 700), card) - 1.0).abs() < 1e-3,
            "a full band inside"
        );
        let mut last = 0.0;
        for inset in [0u32, 40, 90, 180, 270, 360, 440, band] {
            let f = side_fade(Rect::new(card.x + inset, 300, 400, 700), card);
            assert!(f >= last - 1e-6, "fade is monotonic in the inset");
            last = f;
        }
        assert!((last - 1.0).abs() < 1e-3);
    }

    #[test]
    fn opacity_falls_off_from_the_centre_to_the_window_edge() {
        let card = Rect::new(256, 144, 2048, 1152);
        let cx = card.x as f32 + card.w as f32 / 2.0;
        let cy = card.y as f32 + card.h as f32 / 2.0;
        let base_h = card.h as f32 * 0.68;
        let base_w = base_h * 0.6;
        let base_skew = base_h * 0.10;
        let step = base_w * 0.78;
        let fade_at = |d: f32| {
            let a = d.abs();
            let scale = (1.0 - 0.23 * a).clamp(0.30, 1.0);
            let h = (base_h * scale).round().max(80.0) as u32;
            let w = (base_w * scale).round().max(40.0) as u32;
            let skew = (base_skew * scale).round().max(1.0) as i32;
            let bbox_w = w + skew as u32;
            let x = (cx + offset(d, step) - bbox_w as f32 / 2.0).round() as i32;
            let y = (cy - h as f32 / 2.0).round() as i32;
            let bbox = Rect::new(x as u32, y as u32, bbox_w, h);
            assert!(
                bbox.x >= card.x && bbox.right() <= card.right(),
                "the card at d = {d} is fully inside the window"
            );
            (1.0 - 0.28 * a).clamp(0.0, 1.0) * side_fade(bbox, card)
        };
        assert!(fade_at(0.0) > 0.99, "the selected card is opaque");
        assert!(
            (0.6..0.8).contains(&fade_at(1.0)),
            "the nearest pair keeps the old fade: {}",
            fade_at(1.0)
        );
        let f2 = fade_at(2.0);
        assert!(f2 > 0.0 && f2 < 0.3, "further cards are nearly gone: {f2}");
        let vals: Vec<f32> = [0.0, 0.5, 1.0, 1.5, 2.0, 2.5]
            .iter()
            .map(|d| fade_at(*d))
            .collect();
        for pair in vals.windows(2) {
            assert!(pair[1] <= pair[0] + 1e-6, "opacity falls towards the edge");
        }
        assert!(
            *vals.last().unwrap() < 0.1,
            "the outermost card is nearly gone at the edge"
        );
    }
}
