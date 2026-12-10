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

/// The card and the carousel stage for an output of `sw` x `sh` logical
/// pixels. The card is 80% of the screen, never more: a small logical screen
/// (a 5K panel at scale 4 is 1280x720; a 1280x720 one at scale 2 is 640x360)
/// must hold the whole picker instead of a card that runs off the bottom.
/// The stage is 68% of the card's height, shrunk to the band between the
/// header and the name/footer rows when the screen leaves less room than that,
/// so the carousel look is unchanged wherever it already fitted.
pub struct Picker {
    pub sw: u32,
    pub sh: u32,
    pub card: Rect,
    pub pad: u32,
    pub inner: Rect,
    pub cx: f32,
    /// Vertical centre of the stage (not of the card: the stage shrinks
    /// towards the middle of its band).
    pub cy: f32,
    pub base_h: f32,
    pub base_w: f32,
    pub base_skew: f32,
    pub step: f32,
}

/// The header's two text rows end at `card.y + 74`; the stage starts below.
const STAGE_TOP: f32 = 80.0;
/// The name line hangs 20 px under the stage and is 22 px tall; under it the
/// card's last 64 px hold the footer pills. The stage stops above all of
/// that, so the filename's box never reaches into the footer row.
const STAGE_BOTTOM: f32 = 20.0 + 22.0 + 64.0;

impl Picker {
    /// Height, width and skew of the carousel card `d` slots from the
    /// selected one. The floors scale with the stage: an absolute one would
    /// make the far cards bigger than the near ones on a small screen.
    pub fn size_at(&self, d: f32) -> (u32, u32, i32) {
        let a = d.abs();
        let scale = (1.0 - 0.23 * a).clamp(0.30, 1.0);
        let h = (self.base_h * scale)
            .round()
            .max(self.base_h * 0.18)
            .max(16.0) as u32;
        let w = (self.base_w * scale)
            .round()
            .max(self.base_w * 0.30)
            .max(12.0) as u32;
        let skew = (self.base_skew * scale).round().max(1.0) as i32;
        (h, w, skew)
    }

    /// The selected picture's filename, under the stage. Where the natural
    /// stage still reaches into the footer (a logical height under ~828) the
    /// name is lifted to end on the footer's top edge; everywhere else it
    /// keeps the plain 20 px offset.
    pub fn name_y(&self) -> u32 {
        let under_stage = (self.cy + self.base_h / 2.0 + 20.0) as u32;
        under_stage.min(self.footer_y().saturating_sub(22))
    }

    /// The auto/interval/shuffle row, in the card's last 64 px.
    pub fn footer_y(&self) -> u32 {
        self.card.bottom().saturating_sub(64)
    }
}

pub fn layout(sw: u32, sh: u32) -> Picker {
    // An output that has not been configured yet reports 0: keep the numbers
    // sane without growing past any real screen.
    let (sw, sh) = (sw.max(320), sh.max(240));
    let card_w = ((sw as f32 * 0.80).round() as u32).min(sw);
    let card_h = ((sh as f32 * 0.80).round() as u32).min(sh);
    let card = Rect::new((sw - card_w) / 2, (sh - card_h) / 2, card_w, card_h);
    let pad = (card_w as f32 * 0.025).max(24.0) as u32;
    let inner = Rect::new(
        card.x + pad,
        card.y,
        card.w.saturating_sub(pad * 2),
        card.h,
    );

    let top = card.y as f32 + STAGE_TOP;
    let bottom = card.bottom() as f32 - STAGE_BOTTOM;
    let room = (bottom - top).max(0.0);
    let natural = card_h as f32 * 0.68;
    let base_h = natural.min(room);
    let cy = if room >= natural {
        card.y as f32 + card_h as f32 * 0.5
    } else {
        (top + bottom) / 2.0
    };
    let base_w = base_h * 0.60;
    Picker {
        sw,
        sh,
        card,
        pad,
        inner,
        cx: card.x as f32 + card_w as f32 / 2.0,
        cy,
        base_h,
        base_w,
        base_skew: base_h * 0.10,
        step: base_w * 0.78,
    }
}

pub fn build(app: &AppState, out_idx: usize) -> Option<PanelScene> {
    let out = app.outs.get(out_idx)?;
    let p = layout(out.screen_w, out.screen_h);
    let (sw, sh) = (p.sw, p.sh);
    let tk = theme::t();
    let card = p.card;
    let pad = p.pad;
    let inner = p.inner;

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
    // Tall, slim, slightly slanted panels: the wallpaper fills the height
    // and the mask cuts its sides.
    let (cx, cy) = (p.cx, p.cy);
    let step = p.step;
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
        let (h, w, skew) = p.size_at(d);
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
    let name_y = p.name_y();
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
    let footer_y = p.footer_y();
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
        let p = layout(2560, 1440);
        assert_eq!(p.card, Rect::new(256, 144, 2048, 1152));
        let fade_at = |d: f32| {
            let a = d.abs();
            let (h, w, skew) = p.size_at(d);
            let bbox_w = w + skew as u32;
            let x = (p.cx + offset(d, p.step) - bbox_w as f32 / 2.0).round() as i32;
            let y = (p.cy - h as f32 / 2.0).round() as i32;
            let bbox = Rect::new(x as u32, y as u32, bbox_w, h);
            assert!(
                bbox.x >= p.card.x && bbox.right() <= p.card.right(),
                "the card at d = {d} is fully inside the window"
            );
            (1.0 - 0.28 * a).clamp(0.0, 1.0) * side_fade(bbox, p.card)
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

    #[test]
    fn the_card_and_its_stage_fit_the_logical_screen() {
        // A 5K panel at scale 4 and a 1280x720 one at scale 2 both report a
        // 1280x720 logical output; a 1280x720 panel at scale 2 is 640x360.
        for (sw, sh) in [
            (1280, 720),
            (2560, 1440),
            (640, 360),
            (1024, 600),
            (800, 480),
            (640, 480),
            // Natural stages that still reach the footer row.
            (1280, 750),
            (1280, 800),
            (1366, 768),
            (1280, 828),
        ] {
            let p = layout(sw, sh);
            assert!(
                p.card.x + p.card.w <= sw && p.card.y + p.card.h <= sh,
                "the card fits {sw}x{sh}: {:?}",
                p.card
            );
            // The header's two rows, then the stage, then its name line, then
            // the footer: nothing spills out of the card.
            assert!(
                p.cy - p.base_h / 2.0 >= p.card.y as f32 + 74.0,
                "the stage starts below the header at {sw}x{sh}"
            );
            assert!(
                p.name_y() + 22 <= p.card.bottom(),
                "the filename stays inside the card at {sw}x{sh}"
            );
            assert!(
                p.footer_y() + 40 <= p.card.bottom(),
                "the footer stays inside the card at {sw}x{sh}"
            );
            assert!(
                p.name_y() + 22 <= p.footer_y(),
                "the filename's box clears the pills at {sw}x{sh}"
            );
            assert!(
                p.name_y() as f32 >= p.cy + p.base_h / 2.0,
                "the filename never covers the picture at {sw}x{sh}"
            );
            match (sw, sh) {
                // The reported band: 750 keeps the natural stage, 640x360 is
                // clamped; both end the name on the footer's top edge.
                (1280, 750) => {
                    assert_eq!(p.card, Rect::new(128, 75, 1024, 600));
                    assert_eq!((p.name_y(), p.footer_y()), (589, 611));
                }
                (640, 360) => {
                    assert_eq!(p.card, Rect::new(64, 36, 512, 288));
                    assert_eq!((p.name_y(), p.footer_y()), (238, 260));
                }
                _ => {}
            }
            // The selected picture and its two neighbours are what the card
            // must show; farther ones are dropped when they no longer fit.
            for d in [-1.0, 0.0, 1.0] {
                let (h, w, skew) = p.size_at(d);
                let bbox_w = w + skew as u32;
                let x = (p.cx + offset(d, p.step) - bbox_w as f32 / 2.0).round() as i32;
                let y = (p.cy - h as f32 / 2.0).round() as i32;
                assert!(x >= p.card.x as i32, "card {d} starts inside at {sw}x{sh}");
                assert!(
                    x + bbox_w as i32 <= p.card.right() as i32,
                    "card {d} ends inside at {sw}x{sh}"
                );
                assert!(
                    y >= p.card.y as i32 && y + h as i32 <= p.card.bottom() as i32,
                    "card {d} stays in the card vertically at {sw}x{sh}"
                );
            }
        }
    }

    #[test]
    fn a_normal_screen_keeps_the_unchanged_stage() {
        // The stage keeps its natural 68% wherever the band under the header
        // still holds the name and footer rows (1440p and up); 1280x720 is
        // 6 px short of that and is covered by the fit test as a clamped one.
        for (sw, sh) in [(2560, 1440), (5120, 2880), (1920, 1080)] {
            let p = layout(sw, sh);
            assert!(
                (p.base_h - p.card.h as f32 * 0.68).abs() < 1e-3,
                "the stage keeps its 68% of the card at {sw}x{sh}"
            );
            assert!(
                (p.cy - (p.card.y as f32 + p.card.h as f32 * 0.5)).abs() < 1e-3,
                "the stage stays centred on the card at {sw}x{sh}"
            );
            // The 1x floors only guard a tiny stage: a normal one is bigger.
            let (h, _, _) = p.size_at(3.0);
            assert!(h > 80, "the far card keeps its scaled size at {sw}x{sh}");
            // Tall enough that the name keeps its plain 20 px under the stage.
            assert_eq!(
                p.name_y(),
                (p.cy + p.base_h / 2.0 + 20.0) as u32,
                "the filename keeps its offset at {sw}x{sh}"
            );
        }
    }
}
