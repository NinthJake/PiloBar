//! The bar: chrome geometry, section placement, and the scene items.
//!
//! The flush bar is docked to the output edge and draws its 2 px rule along
//! that edge. The dashboard is a right-edge surface on the overlay layer, so
//! it sits above the bar but starts exactly at the bar's docked edge (no
//! overlap); while it is open the rule therefore stops where the sidebar
//! begins, so no line divides the two joined surfaces. Floating chrome
//! (centred capsules and islands) never meets the edge-to-edge sidebar, so it
//! keeps its gap and its whole rule.

pub mod chrome;
pub mod icons;
pub mod launcher_mark;
pub mod launcher_data;
pub mod widgets;

use std::sync::Arc;

use crate::app::surface::Hit;
use crate::app::AppState;
use crate::config::{self, alpha, Chrome, Edge, ShapeKind, BAR_H};
use crate::model::{Panel, Target};
use crate::settings::{self, Section};
use crate::ui::render::fb::Rect;
use crate::ui::scene::{self, Corners, Item, Node, Style};
use crate::ui::theme;

pub struct BarScene {
    pub items: Vec<Item>,
    pub hits: Vec<Hit>,
    pub input: Vec<[i32; 4]>,
    /// Where the bar itself is drawn: the strip, the capsule or the islands.
    /// The sidebar's backdrop leaves exactly this out.
    pub solid: Vec<[i32; 4]>,
}

impl BarScene {
    fn empty() -> Self {
        Self {
            items: Vec::new(),
            hits: Vec::new(),
            input: Vec::new(),
            solid: Vec::new(),
        }
    }
}

fn corner(docked: bool, side: bool, rounding: f32, attach: bool) -> f32 {
    if !attach || (!docked && !side) {
        rounding
    } else {
        0.0
    }
}

fn shape_items(
    items: &mut Vec<Item>,
    kind: ShapeKind,
    x: f32,
    w: f32,
    h: f32,
    radius: f32,
    corners: Corners,
    flare: f32,
    on_top: bool,
    dock_l: bool,
    dock_r: bool,
    color: config::Rgba,
    tag: Option<Target>,
) {
    if w <= 0.0 {
        return;
    }
    let (pts, reach) = chrome::outline(kind, w, h, radius, corners, flare, on_top, dock_l, dock_r);
    if pts.is_empty() {
        return;
    }
    let dx = x - reach;
    let points: Vec<(f32, f32)> = pts.into_iter().map(|(px, py)| (px + dx, py)).collect();
    items.push(Item::Shape {
        points: Arc::new(points),
        color,
        tag,
    });
}

fn push_section(
    items: &mut Vec<Item>,
    node: &Node,
    area: Rect,
    fonts: &crate::ui::render::font::FontSet,
) {
    let mut v = scene::layout(node, area, fonts);
    items.append(&mut v);
}

fn item_tag_rect(item: &Item) -> Option<(Rect, &Target)> {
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

/// Shift the display list by a signed offset, dropping anything fully outside.
fn shift(items: Vec<Item>, hits: Vec<Hit>, dx: i32, dy: i32) -> (Vec<Item>, Vec<Hit>) {
    if dx == 0 && dy == 0 {
        return (items, hits);
    }
    let mut out = Vec::with_capacity(items.len());
    for it in items {
        let shifted = shift_item(it, dx, dy);
        if let Some(it) = shifted {
            out.push(it);
        }
    }
    let hits = hits
        .into_iter()
        .filter_map(|h| {
            let x = h.rect.x as i32 + dx;
            let y = h.rect.y as i32 + dy;
            if x < 0 || y < 0 {
                return None;
            }
            Some(Hit {
                rect: Rect::new(x as u32, y as u32, h.rect.w, h.rect.h),
                target: h.target,
            })
        })
        .collect();
    (out, hits)
}

fn shift_rect(r: Rect, dx: i32, dy: i32) -> Option<Rect> {
    let x = r.x as i32 + dx;
    let y = r.y as i32 + dy;
    let x1 = r.right() as i32 + dx;
    let y1 = r.bottom() as i32 + dy;
    if x1 <= 0 || y1 <= 0 {
        return None;
    }
    let x = x.max(0);
    let y = y.max(0);
    Some(Rect::new(
        x as u32,
        y as u32,
        (x1 - x).max(0) as u32,
        (y1 - y).max(0) as u32,
    ))
}

fn shift_item(mut it: Item, dx: i32, dy: i32) -> Option<Item> {
    match &mut it {
        Item::Rect { rect, .. }
        | Item::Text { rect, .. }
        | Item::Icon { rect, .. }
        | Item::Image { rect, .. }
        | Item::Backdrop { rect, .. }
        | Item::Shadow { rect, .. }
        | Item::Mark { rect, .. } => {
            *rect = shift_rect(*rect, dx, dy)?;
        }
        Item::Shape { points, .. } => {
            let moved: Vec<(f32, f32)> = points
                .iter()
                .map(|(x, y)| (x + dx as f32, y + dy as f32))
                .collect();
            if moved.iter().all(|(_, y)| *y < 0.0) {
                return None;
            }
            *points = Arc::new(moved);
        }
        Item::Line { x0, y0, x1, y1, .. } => {
            *x0 += dx as f32;
            *x1 += dx as f32;
            *y0 += dy as f32;
            *y1 += dy as f32;
        }
    }
    Some(it)
}

/// The bar's slide and whether it accepts only the reveal strip. Auto-hide and
/// the wallpaper picker's per-output away slide are two sources for one
/// position, so they are maxed (the two never fight) and `hidden` follows
/// either: a monitor the picker did not take keeps its own bar and strip.
fn bar_away(auto_hidden: bool, auto_slide: f32, picker_away: f32) -> (f32, bool) {
    let away = picker_away.clamp(0.0, 1.0);
    let slide = auto_slide.clamp(0.0, 1.0).max(away);
    (slide, auto_hidden || away > 0.5)
}

/// Width of the flush bar's docked rule: the whole bar, or only up to the
/// dashboard (anchored at the right edge) while it is open.
fn flush_rule_width(w: u32, sidebar: Option<u32>) -> u32 {
    match sidebar {
        Some(sw) => w.saturating_sub(sw),
        None => w,
    }
}

pub fn build(app: &AppState, idx: usize) -> BarScene {
    let out = &app.outs[idx];
    let w = if out.screen_w > 0 {
        out.screen_w
    } else if let Some((cw, _)) = out.bar.conf {
        cw
    } else {
        return BarScene::empty();
    };
    let h = BAR_H;
    if w == 0 {
        return BarScene::empty();
    }
    let tokens = theme::t();
    let chrome = settings::chrome();
    let shape = settings::shape();
    let on_top = settings::edge() == Edge::Top;
    // The wallpaper picker takes its own monitor's bar away (`picker_away`),
    // never another output's.
    let (slide, hidden) = bar_away(
        settings::auto_hide() && app.hidden,
        app.slide.value(),
        out.picker_away.value(),
    );
    let flare = app.flare.value().clamp(0.0, 1.2);
    let opacity = settings::opacity().clamp(0.0, 1.0);
    let rounding = settings::rounding();
    let attach = settings::attach_edges();

    let left_node = widgets::section(app, idx, &settings::layout(Section::Left));
    let center_node = widgets::section(app, idx, &settings::layout(Section::Center));
    let right_node = widgets::section(app, idx, &settings::layout(Section::Right));
    let ctx = scene::Ctx { fonts: &app.fonts };
    let left_rw = left_node.measure(&ctx).w;
    let center_rw = center_node.measure(&ctx).w;
    let right_rw = right_node.measure(&ctx).w;

    let islands = chrome == Chrome::Islands;
    let pad = if islands {
        theme::SPACE_MD
    } else {
        theme::SPACE_LG
    };
    let base_left = left_rw + pad;
    let base_center = center_rw + pad;
    let base_right = right_rw + pad;

    let shape_radius = rounding.min(h as f32 / 2.0);
    let shape_depth = match chrome {
        Chrome::Flush => 0.0,
        _ => match shape {
            ShapeKind::Bevel => h as f32,
            ShapeKind::SCurve => shape_radius,
            ShapeKind::Rounded => 0.0,
        },
    };
    let overhang = shape_depth * flare;
    let side_inset = if islands && !attach { overhang } else { 0.0 };

    let max_side = ((w as f32 - base_center as f32) / 2.0 - 6.0 - side_inset).max(0.0) as u32;
    let left_gw = base_left.min(max_side);
    let center_gw = base_center;
    let right_gw = base_right.min(max_side);

    let center_x = (w.saturating_sub(center_gw)) / 2;
    let (left_x, right_x) = match chrome {
        Chrome::Flush | Chrome::Islands => (
            side_inset.round() as u32,
            w.saturating_sub(right_gw)
                .saturating_sub(side_inset.round() as u32),
        ),
        Chrome::Centered => (
            center_x.saturating_sub(left_gw + 4),
            center_x + center_gw + 4,
        ),
    };

    let mut items: Vec<Item> = Vec::new();
    // M3 surface role at the user's bar opacity; silhouettes stay pilo's.
    let bg = alpha(tokens.surface_container_base(), opacity);
    // The dashboard surface sits above the bar (overlay layer) but its margins
    // start it at the bar's docked edge, so the bar's own rule would divide
    // them. It is always docked to the same edge as the bar.
    let sidebar_open = app.model.panel == Some(Panel::Dashboard) && app.model.panel_out == idx;

    match chrome {
        Chrome::Flush => {
            // A plain full-width block, square, with the 2px rule on the
            // docked edge (QML's flushRule).
            items.push(Item::Rect {
                rect: Rect::new(0, 0, w, h),
                style: Style::default().bg(bg),
                tag: None,
            });
            let y = if on_top { h - 2 } else { 0 };
            // The fill above still spans the whole bar; only the rule stops
            // at the sidebar so the two surfaces read as one.
            let rule_w = flush_rule_width(w, sidebar_open.then(|| app.sidebar_w()));
            if rule_w > 0 {
                items.push(Item::Rect {
                    rect: Rect::new(0, y, rule_w, 2),
                    style: Style::default().bg(alpha(tokens.outline_variant, opacity)),
                    tag: None,
                });
            }
        }
        Chrome::Centered => {
            let x = left_x as f32;
            let cw = (right_x + right_gw).saturating_sub(left_x) as f32;
            let corners = Corners {
                tl: corner(on_top, false, rounding, attach),
                tr: corner(on_top, false, rounding, attach),
                br: corner(!on_top, false, rounding, attach),
                bl: corner(!on_top, false, rounding, attach),
            };
            shape_items(
                &mut items,
                shape,
                x,
                cw,
                h as f32,
                shape_radius,
                corners,
                flare,
                on_top,
                true,
                true,
                bg,
                None,
            );
        }
        Chrome::Islands => {
            let left_corners = Corners {
                tl: corner(on_top, true, rounding, attach),
                tr: corner(on_top, false, rounding, attach),
                br: corner(!on_top, false, rounding, attach),
                bl: corner(!on_top, true, rounding, attach),
            };
            let center_corners = Corners {
                tl: corner(on_top, false, rounding, attach),
                tr: corner(on_top, false, rounding, attach),
                br: corner(!on_top, false, rounding, attach),
                bl: corner(!on_top, false, rounding, attach),
            };
            let right_corners = Corners {
                tl: corner(on_top, false, rounding, attach),
                tr: corner(on_top, true, rounding, attach),
                br: corner(!on_top, true, rounding, attach),
                bl: corner(!on_top, false, rounding, attach),
            };
            shape_items(
                &mut items,
                shape,
                left_x as f32,
                left_gw as f32,
                h as f32,
                shape_radius,
                left_corners,
                flare,
                on_top,
                !attach,
                true,
                bg,
                None,
            );
            shape_items(
                &mut items,
                shape,
                center_x as f32,
                center_gw as f32,
                h as f32,
                shape_radius,
                center_corners,
                flare,
                on_top,
                true,
                true,
                bg,
                None,
            );
            shape_items(
                &mut items,
                shape,
                right_x as f32,
                right_gw as f32,
                h as f32,
                shape_radius,
                right_corners,
                flare,
                on_top,
                true,
                !attach,
                bg,
                None,
            );
        }
    }

    // Section content. 4px between widgets; 8px inside each island.
    push_section(
        &mut items,
        &left_node,
        Rect::new(
            left_x + theme::SPACE_SM,
            0,
            left_gw.saturating_sub(2 * theme::SPACE_SM),
            h,
        ),
        &app.fonts,
    );
    push_section(
        &mut items,
        &center_node,
        Rect::new(center_x, 0, center_gw, h),
        &app.fonts,
    );
    push_section(
        &mut items,
        &right_node,
        Rect::new(
            right_x + theme::SPACE_SM,
            0,
            right_gw.saturating_sub(2 * theme::SPACE_SM),
            h,
        ),
        &app.fonts,
    );

    // Hits: every tagged item, in paint order (later = on top).
    let mut hits: Vec<Hit> = Vec::new();
    for it in &items {
        if let Some((rect, target)) = item_tag_rect(it) {
            hits.push(Hit {
                rect,
                target: target.clone(),
            });
        }
    }

    // Auto-hide slide, or the picker taking this output's bar away.
    let dy = (slide * (h + 2) as f32).round() as i32;
    let signed = if on_top { -dy } else { dy };
    let (items, hits) = shift(items, hits, 0, signed);

    let input = if hidden {
        let y = if on_top { 0 } else { h as i32 - 2 };
        vec![[0, y, w as i32, 2]]
    } else if chrome == Chrome::Centered {
        // Empty sides of a centered capsule pass clicks through to windows.
        let x = left_x as i32;
        let right = (right_x + right_gw) as i32;
        vec![[x, 0, (right - x).max(1), h as i32]]
    } else {
        vec![[0, 0, w as i32, h as i32]]
    };

    let span = |x: u32, gw: u32| [x as i32, 0, gw as i32, h as i32];
    let solid = match chrome {
        Chrome::Flush => vec![span(0, w)],
        Chrome::Centered => vec![span(left_x, (right_x + right_gw).saturating_sub(left_x))],
        Chrome::Islands => vec![
            span(left_x, left_gw),
            span(center_x, center_gw),
            span(right_x, right_gw),
        ],
    };

    BarScene {
        items,
        hits,
        input,
        solid,
    }
}

/// The input region of a full-screen backdrop that leaves the bar clickable:
/// everything but `solid`, the bar's drawn parts (left to right, x and width
/// in the bar strip). The empty stretches of the strip belong to the backdrop.
pub fn around_bar(solid: &[[i32; 4]], sw: i32, sh: i32, on_top: bool) -> Vec<[i32; 4]> {
    let bar = BAR_H as i32;
    let y = if on_top { 0 } else { sh - bar };
    let body = if on_top { bar } else { 0 };
    let mut out = vec![[0, body, sw, (sh - bar).max(0)]];
    let mut x = 0;
    for &[from, _, w, _] in solid {
        if from > x {
            out.push([x, y, from - x, bar]);
        }
        x = x.max(from + w);
    }
    if sw > x {
        out.push([x, y, sw - x, bar]);
    }
    out
}

/// Whether a point of a full-screen surface `sh` high lies on `solid`, the
/// bar's drawn parts, which are given in the bar strip.
pub fn on_bar(solid: &[[i32; 4]], sh: i32, on_top: bool, x: i32, y: i32) -> bool {
    let y = if on_top { y } else { y - (sh - BAR_H as i32) };
    solid
        .iter()
        .any(|&[l, t, w, h]| x >= l && x < l + w && y >= t && y < t + h)
}

#[cfg(test)]
mod tests {
    use super::{around_bar, bar_away, flush_rule_width, on_bar};
    use crate::config::BAR_H;

    #[test]
    fn the_backdrop_takes_the_bar_strip_around_the_bar_only() {
        let bar = BAR_H as i32;
        // A full strip leaves the backdrop only the screen below it.
        assert_eq!(
            around_bar(&[[0, 0, 800, bar]], 800, 600, true),
            [[0, bar, 800, 600 - bar]]
        );
        // Islands: the gaps between them close the sidebar.
        let islands = [[0, 0, 100, bar], [350, 0, 100, bar], [700, 0, 100, bar]];
        assert_eq!(
            around_bar(&islands, 800, 600, true)[1..],
            [[100, 0, 250, bar], [450, 0, 250, bar]]
        );
        // A centred capsule on a bottom bar: both empty sides.
        assert_eq!(
            around_bar(&[[300, 0, 200, bar]], 800, 600, false),
            [
                [0, 0, 800, 600 - bar],
                [0, 600 - bar, 300, bar],
                [500, 600 - bar, 300, bar]
            ]
        );
    }

    #[test]
    fn a_point_is_on_the_bar_at_the_bars_own_edge() {
        let bar = BAR_H as i32;
        let solid = [[300, 0, 200, bar]];
        assert!(on_bar(&solid, 600, true, 300, 0));
        assert!(!on_bar(&solid, 600, true, 299, 0));
        assert!(!on_bar(&solid, 600, true, 400, 599));
        assert!(on_bar(&solid, 600, false, 400, 600 - bar));
        assert!(on_bar(&solid, 600, false, 400, 599));
        assert!(!on_bar(&solid, 600, false, 400, 599 - bar));
        assert!(!on_bar(&solid, 600, false, 400, 0));
    }

    use crate::config::DASH_W;

    #[test]
    fn the_picker_takes_only_its_own_outputs_bar_away() {
        // A monitor the picker did not take: the auto-hide slide alone.
        assert_eq!(bar_away(false, 0.0, 0.0), (0.0, false));
        assert_eq!(bar_away(true, 1.0, 0.0), (1.0, true));
        // The picker's own output, mid-slide: the away slide is the position
        // even though the global auto-hide slide says "in place", and the
        // reveal strip is gone once it is more than half out.
        assert_eq!(bar_away(false, 0.0, 0.75), (0.75, true));
        assert_eq!(bar_away(false, 0.0, 0.4), (0.4, false));
        // Easing back in: the two never fight, whichever is larger wins.
        assert_eq!(bar_away(true, 1.0, 0.2), (1.0, true));
        assert_eq!(bar_away(false, 0.0, 0.0), (0.0, false));
    }

    #[test]
    fn the_flush_rule_stops_where_the_sidebar_begins() {
        // Closed: the rule spans the bar exactly as before.
        assert_eq!(flush_rule_width(2560, None), 2560);
        // Open: it ends at screen_w - DASH_W, the sidebar's left edge.
        assert_eq!(flush_rule_width(2560, Some(DASH_W)), 2560 - DASH_W);
        // A bar narrower than the sidebar draws no rule at all.
        assert_eq!(flush_rule_width(DASH_W, Some(DASH_W)), 0);
        assert_eq!(flush_rule_width(DASH_W - 10, Some(DASH_W)), 0);
    }
}
