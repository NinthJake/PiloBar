//! Material 3 components built from the theme tokens.
//!
//! Every builder returns a [`Node`] and takes a [`Target`] where the whole
//! component is one hit area. No colour is written here: everything comes from
//! [`theme::t`](crate::ui::theme::t), so a theme change re-colours the lot.
//! Controls take the caller's `Feedback` (or a static hover bool), selection
//! and animated handle position. Panel helpers read the shared state layers.
//!
//! The scene graph has no percentage layout, so the builders that paint a
//! full-width row — [`slider`], [`list_item`] and [`divider`] — take their
//! layout width in pixels; the card's inner width is what the panels pass.

use crate::app::AppState;
use crate::config::{self, Rgba};
use crate::model::Target;
use crate::ui::render::font::Family;
use crate::ui::scene::node::ShapeNode;
use crate::ui::scene::style::Insets;
use crate::ui::scene::{
    Align, Column, Corners, Frame, HAlign, Node, Place, RectNode, Row, Stack, TextNode,
};
use crate::ui::theme::{self, Feedback, Layer};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    Filled,
    Tonal,
    Outlined,
    Text,
}

/// A 40 px button; `Filled` is the primary action.
pub fn button(kind: Button, label: &str, target: Target, feedback: impl Into<Feedback>) -> Node {
    let t = theme::t();
    let (fill, ink, border) = match kind {
        Button::Filled => (Some(t.primary), t.on_primary, None),
        Button::Tonal => (Some(t.secondary_container), t.on_secondary_container, None),
        Button::Outlined => (None, t.on_surface, Some(t.outline)),
        Button::Text => (None, t.primary, None),
    };
    let feedback = feedback.into();
    let bg = match fill {
        Some(f) => Some(feedback.over(f, ink)),
        None => feedback.veil(ink),
    };
    let mut f = Frame::new(
        TextNode::new(label)
            .size(theme::TYPE_BODY_MEDIUM)
            .tracking(theme::TRACK_BODY)
            .color(ink),
    )
    .insets(Insets::xh(theme::SPACE_LG, 0))
    .size(0, 40)
    .radius(theme::SHAPE_FULL)
    .tag(target);
    if let Some(c) = bg {
        f = f.bg(c);
    }
    if let Some(c) = border {
        f = f.border(1.0, c);
    }
    f.into()
}

/// A 40×40 icon button; `selected` gives it a tonal indicator pill.
pub fn icon_button(app: &AppState, glyph: &str, target: Target, selected: bool) -> Node {
    let base = theme::t().on_surface_variant;
    icon_button_colored(
        app.panel_feedback(&target),
        glyph,
        target,
        selected,
        base,
        40,
    )
}

/// The same button at another square size (the 32 px bar, a 24 px toast).
pub fn icon_button_size(
    app: &AppState,
    glyph: &str,
    target: Target,
    selected: bool,
    size: u32,
) -> Node {
    let base = theme::t().on_surface_variant;
    icon_button_colored(
        app.panel_feedback(&target),
        glyph,
        target,
        selected,
        base,
        size,
    )
}

/// An icon button whose glyph colour is `base` when not selected, so a status
/// icon (the network one) can keep its error/on-surface tint.
pub fn icon_button_colored(
    feedback: Feedback,
    glyph: &str,
    target: Target,
    selected: bool,
    base: Rgba,
    size: u32,
) -> Node {
    let t = theme::t();
    let ink = if selected {
        t.on_secondary_container
    } else {
        base
    };
    let bg = if selected {
        Some(feedback.over(t.secondary_container, t.on_secondary_container))
    } else {
        feedback.veil(base)
    };
    let mut stack = Stack::new().child(RectNode::new().size(size, size).tag(target));
    if let Some(bg) = bg {
        stack = stack.child(
            RectNode::new()
                .size(size, size)
                .radius(theme::SHAPE_FULL)
                .bg(bg),
        );
    }
    stack
        .child(
            TextNode::new(glyph)
                .size(config::ICON_SIZE)
                .family(Family::Mono)
                .color(ink),
        )
        .into()
}

/// A 52×32 switch; `handle` is the animated 0..1 position (0 = off).
pub fn switch_(on: bool, handle: f32, target: Target) -> Node {
    switch_feedback(on, handle, target, Feedback::default())
}

/// [`switch_`] with explicit interaction feedback (the settings window keeps
/// its own per-control state layers).
pub fn switch_feedback(
    on: bool,
    handle: f32,
    target: Target,
    feedback: impl Into<Feedback>,
) -> Node {
    let t = theme::t();
    let feedback = feedback.into();
    let handle = handle.clamp(0.0, 1.0);
    let size = (16.0 + 8.0 * handle).round() as u32;
    let x = (8.0 + 12.0 * handle).round() as i32;
    let y = ((32 - size) / 2) as i32;
    let track = if on {
        t.primary
    } else {
        t.surface_container_highest
    };
    let track = feedback.over(track, if on { t.on_primary } else { t.on_surface });
    let knob = if on { t.on_primary } else { t.outline };
    let mut f = Frame::new(
        Place::new(
            RectNode::new()
                .size(size, size)
                .radius(theme::SHAPE_FULL)
                .bg(knob),
        )
        .at(x, y),
    )
    .size(52, 32)
    .radius(theme::SHAPE_FULL)
    .bg(track)
    .tag(target);
    if !on {
        f = f.border(2.0, t.outline);
    }
    f.into()
}

/// A slider track `width` px long with the value knob at `frac` (0..1).
pub fn slider(width: u32, frac: f32, target: Target) -> Node {
    slider_feedback(width, frac, target, Feedback::default())
}

/// [`slider`] with explicit interaction feedback.
pub fn slider_feedback(
    width: u32,
    frac: f32,
    target: Target,
    feedback: impl Into<Feedback>,
) -> Node {
    let t = theme::t();
    let feedback = feedback.into();
    let frac = frac.clamp(0.0, 1.0);
    let w = width.max(20);
    let active = (w as f32 * frac).round() as u32;
    let thumb_x = ((w - 20) as f32 * frac).round() as i32;
    let mut stack = Stack::new().align(Align::Start);
    if let Some(veil) = feedback.veil(t.primary) {
        stack = stack.child(
            RectNode::new()
                .size(w, 20)
                .radius(theme::SHAPE_FULL)
                .bg(veil),
        );
    }
    Frame::new(
        stack
            .child(
                RectNode::new()
                    .size(w, 4)
                    .radius(theme::SHAPE_FULL)
                    .bg(t.surface_container_highest),
            )
            .child(
                RectNode::new()
                    .size(active, 4)
                    .radius(theme::SHAPE_FULL)
                    .bg(t.primary),
            )
            .child(
                Place::new(
                    Frame::new(
                        RectNode::new()
                            .size(16, 16)
                            .radius(theme::SHAPE_FULL)
                            .bg(t.primary),
                    )
                    .pad(2)
                    .radius(theme::SHAPE_FULL)
                    .bg(t.surface),
                )
                .at(thumb_x, 0),
            ),
    )
    .size(w, 20)
    .tag(target)
    .into()
}

/// A 40 px M3 split button: the leading segment toggles, the trailing one
/// expands. `open` is the animated chevron position (0 = closed, 1 = open).
/// The label is the current value; it is elided, never allowed to push the
/// trailing segment.
#[allow(clippy::too_many_arguments)]
pub fn split_button(
    app: &AppState,
    glyph: &str,
    label: &str,
    on: bool,
    open: f32,
    leading: Target,
    trailing: Target,
    width: u32,
) -> Node {
    split_button_parts(
        &app.fonts,
        app.panel_feedback(&leading),
        app.panel_feedback(&trailing),
        glyph,
        label,
        on,
        open,
        leading,
        trailing,
        width,
    )
}

#[allow(clippy::too_many_arguments)]
fn split_button_parts(
    fonts: &crate::ui::render::font::FontSet,
    hov_l: Feedback,
    hov_t: Feedback,
    glyph: &str,
    label: &str,
    on: bool,
    open: f32,
    leading: Target,
    trailing: Target,
    width: u32,
) -> Node {
    let t = theme::t();
    let h = 40u32;
    let width = width.max(96);
    let tw = 48u32.min(width.saturating_sub(32));
    let lw = width.saturating_sub(tw);
    let ink = if on { t.on_primary } else { t.on_surface };

    // The label is the current value: elide it inside the leading segment.
    let pad = theme::SPACE_LG;
    let glyph_w = fonts.measure(Family::Mono, glyph, config::FONT_SIZE, 0.0);
    let label = fit(
        fonts,
        label,
        theme::TYPE_BODY_MEDIUM,
        lw.saturating_sub(pad * 2 + glyph_w + theme::SPACE_SM),
    );

    let content = Row::new()
        .gap(theme::SPACE_SM)
        .child(
            TextNode::new(glyph)
                .size(config::FONT_SIZE)
                .family(Family::Mono)
                .color(ink),
        )
        .child(
            TextNode::new(label)
                .size(theme::TYPE_BODY_MEDIUM)
                .tracking(theme::TRACK_TITLE)
                .family(Family::Sans)
                .color(ink),
        );

    let mut stack = Stack::new().align(Align::Start).vertical(Align::Start);
    // The two hit areas exist whether or not their half is hovered.
    stack = stack.child(Place::new(RectNode::new().size(lw, h).tag(leading)).at(0, 0));
    stack = stack.child(Place::new(RectNode::new().size(tw, h).tag(trailing)).at(lw as i32, 0));
    // Per-segment state layers, rounded only on the pill's outer side.
    if let Some(bg) = hov_l.veil(ink) {
        stack = stack.child(
            Place::new(
                RectNode::new()
                    .size(lw, h)
                    .corners(Corners {
                        tl: theme::SHAPE_FULL,
                        bl: theme::SHAPE_FULL,
                        tr: 0.0,
                        br: 0.0,
                    })
                    .bg(bg),
            )
            .at(0, 0),
        );
    }
    if let Some(bg) = hov_t.veil(ink) {
        stack = stack.child(
            Place::new(
                RectNode::new()
                    .size(tw, h)
                    .corners(Corners {
                        tl: 0.0,
                        bl: 0.0,
                        tr: theme::SHAPE_FULL,
                        br: theme::SHAPE_FULL,
                    })
                    .bg(bg),
            )
            .at(lw as i32, 0),
        );
    }
    // A 1 px divider, 8 px in from each edge.
    if lw > 0 {
        stack = stack.child(
            Place::new(RectNode::new().size(1, h - 16).bg(if on {
                config::alpha(t.on_primary, 0.38)
            } else {
                t.outline
            }))
            .at(lw as i32, 8),
        );
    }
    stack = stack
        .child(Place::new(Frame::new(content).insets(Insets::xh(pad, 0)).size(lw, h)).at(0, 0));
    stack = stack.child(
        Place::new(chevron(open, ink)).at(lw as i32 + (tw as i32 - 14) / 2, (h as i32 - 14) / 2),
    );

    let mut f = Frame::new(stack).size(width, h).radius(theme::SHAPE_FULL);
    if on {
        f = f.bg(t.primary);
    } else {
        f = f.bg(t.surface_container_high);
    }
    f.into()
}

/// A 48 px M3 slider row with the icon inside the track's leading inset. The
/// icon can carry the mute action; the value sits at the trailing edge.
#[allow(clippy::too_many_arguments)]
pub fn slider_inset(
    app: &AppState,
    width: u32,
    glyph: &str,
    muted_glyph: &str,
    muted: bool,
    frac: f32,
    track: Target,
    icon_target: Option<Target>,
) -> Node {
    let hot = app.input.hover.as_ref() == Some(&track)
        || icon_target
            .as_ref()
            .is_some_and(|it| app.input.hover.as_ref() == Some(it));
    slider_inset_parts(
        hot,
        width,
        glyph,
        muted_glyph,
        muted,
        frac,
        track,
        icon_target,
    )
}

#[allow(clippy::too_many_arguments)]
fn slider_inset_parts(
    hot: bool,
    width: u32,
    glyph: &str,
    muted_glyph: &str,
    muted: bool,
    frac: f32,
    track: Target,
    icon_target: Option<Target>,
) -> Node {
    let t = theme::t();
    let h = 48u32;
    let lead = 44u32;
    let trail = 44u32;
    let track_w = width.saturating_sub(lead + trail).max(20);
    let frac = frac.clamp(0.0, 1.0);
    let active = (track_w as f32 * frac).round() as u32;
    let thumb_x = ((track_w - 20) as f32 * frac).round() as i32;
    let icon_ink = if muted {
        t.error
    } else if hot && frac > 0.0 {
        t.primary
    } else {
        t.on_surface_variant
    };

    let mut stack = Stack::new().align(Align::Start).vertical(Align::Start);
    if let Some(it) = icon_target {
        stack = stack.child(Place::new(RectNode::new().size(32, 32).tag(it)).at(4, 8));
    }
    stack = stack.child(
        Place::new(
            TextNode::new(if muted { muted_glyph } else { glyph })
                .size(config::FONT_SIZE)
                .family(Family::Mono)
                .color(icon_ink)
                .width(24)
                .halign(HAlign::Center),
        )
        .at(8, 12),
    );
    // The track and its hit area (the drag maps x over this rect).
    stack = stack.child(Place::new(RectNode::new().size(track_w, h).tag(track)).at(lead as i32, 0));
    stack = stack.child(
        Place::new(
            RectNode::new()
                .size(track_w, 4)
                .radius(theme::SHAPE_FULL)
                .bg(t.surface_container_highest),
        )
        .at(lead as i32, 22),
    );
    stack = stack.child(
        Place::new(
            RectNode::new()
                .size(active, 4)
                .radius(theme::SHAPE_FULL)
                .bg(t.primary),
        )
        .at(lead as i32, 22),
    );
    stack = stack.child(
        Place::new(
            Frame::new(
                RectNode::new()
                    .size(16, 16)
                    .radius(theme::SHAPE_FULL)
                    .bg(t.primary),
            )
            .pad(2)
            .radius(theme::SHAPE_FULL)
            .bg(t.surface),
        )
        .at(lead as i32 + thumb_x, 14),
    );
    stack = stack.child(
        Place::new(
            TextNode::new(format!(
                "{}%",
                (frac * 100.0).round().clamp(0.0, 100.0) as u32
            ))
            .size(theme::TYPE_LABEL_SMALL)
            .family(Family::Mono)
            .color(t.on_surface_variant)
            .width(44)
            .halign(HAlign::Right),
        )
        .at((width.saturating_sub(trail)) as i32, 0),
    );

    Frame::new(stack).size(width, h).into()
}

/// The sidebar's slider pill: a full-width 52 px capsule whose value fill is
/// born clipped (its left corners follow the pill, the right edge stays
/// vertical), the leading icon and label sitting inside the fill, faint
/// quarter ticks, a right-aligned percentage and an optional trailing `>`.
pub struct SliderPill<'a> {
    pub width: u32,
    pub glyph: &'a str,
    pub label: &'a str,
    /// The real value shown at the right (may exceed 100 for volume).
    pub percent: u32,
    /// Shown instead of `percent`% (a value that is not a percentage).
    pub text: Option<&'a str>,
    /// The fill's 0..1 position (clamped to 100 %).
    pub frac: f32,
    pub muted: bool,
    pub focused: bool,
    pub icon_target: Option<Target>,
    pub track: Target,
    /// The optional trailing `>` target (never touches the value).
    pub action: Option<Target>,
    pub hover_icon: bool,
    pub hover_action: bool,
}

pub fn slider_pill(fonts: &crate::ui::render::font::FontSet, p: SliderPill) -> Node {
    let t = theme::t();
    let h = 52u32;
    let w = p.width.max(120);
    let frac = p.frac.clamp(0.0, 1.0);
    let fill_w = (w as f32 * frac).round() as u32;
    // The icon and the percentage cross the fill edge, so they use the
    // on-surface ink (on_surface_variant only reaches ~2.1:1 on the tint).
    let icon_ink = if p.muted {
        t.error
    } else if p.hover_icon {
        t.primary
    } else {
        t.on_surface
    };
    // Right edge: 16 pad, the 32 px action (+ its divider and gaps) when
    // present, then the 44 px percentage.
    let action_w = if p.action.is_some() {
        32 + 8 + 1 + 8
    } else {
        0
    };
    let percent_x = w.saturating_sub(16 + 44 + action_w);
    let label_x = 16 + 20 + 8;
    let label_w = percent_x.saturating_sub(8 + label_x);
    let label = fit(fonts, p.label, theme::TYPE_TITLE_MEDIUM, label_w);

    let mut stack = Stack::new().align(Align::Start).vertical(Align::Start);
    // The value fill: left corners follow the pill, the right stays straight.
    if fill_w > 0 {
        // The right edge stays straight in the pill's middle; once it reaches
        // the pill's rounded end it follows the silhouette (there is no clip,
        // so a square corner at 100 % would paint outside the pill).
        let round = (h / 2) as f32;
        // Grows from 0 in the straight middle to the pill's own cap at 100 %.
        let right = (fill_w as f32 - (w as f32 - round)).clamp(0.0, round);
        stack = stack.child(
            Place::new(
                RectNode::new()
                    .size(fill_w, h)
                    .corners(Corners {
                        tl: round,
                        tr: right,
                        br: right,
                        bl: round,
                    })
                    .bg(theme::mix(t.surface_container_high, t.primary, 0.30)),
            )
            .at(0, 0),
        );
        // The handle tick, 6 px inside the fill's right edge; gone at 0 %.
        if fill_w > 8 {
            stack = stack.child(
                Place::new(
                    RectNode::new()
                        .size(2, 18)
                        .bg(config::alpha(t.on_surface, 0.28)),
                )
                .at(fill_w as i32 - 8, (h as i32 - 18) / 2),
            );
        }
    }
    // Faint quarter ticks, drawn above the fill but only where no text sits:
    // the 20 % one can fall under the label and the 80 % one under the
    // percentage, which would make both harder to read.
    let label_end = label_x + fonts.measure(Family::Sans, &label, theme::TYPE_TITLE_MEDIUM, 0.0);
    for pct in [20u32, 40, 60, 80] {
        let x = (w as f32 * pct as f32 / 100.0).round() as u32;
        if x + 4 >= label_x && x <= label_end + 4 {
            continue;
        }
        if x + 4 >= percent_x {
            continue;
        }
        stack = stack.child(
            Place::new(
                RectNode::new()
                    .size(1, 12)
                    .bg(config::alpha(t.on_surface_variant, 0.30)),
            )
            .at(x as i32, (h as i32 - 12) / 2),
        );
    }
    // The whole pill is the track; the icon and action hits come after it.
    stack = stack.child(Place::new(RectNode::new().size(w, h).tag(p.track)).at(0, 0));
    stack = stack.child(
        Place::new(
            Frame::new(
                TextNode::new(p.glyph)
                    .size(config::FONT_SIZE)
                    .family(Family::Mono)
                    .color(icon_ink)
                    .width(20)
                    .halign(HAlign::Center),
            )
            .size(20, h),
        )
        .at(16, 0),
    );
    if let Some(it) = p.icon_target {
        stack = stack.child(Place::new(RectNode::new().size(32, 32).tag(it)).at(10, 10));
    }
    stack = stack.child(
        Place::new(
            Frame::new(
                TextNode::new(label)
                    .size(theme::TYPE_TITLE_MEDIUM)
                    .tracking(theme::TRACK_TITLE)
                    .family(Family::Sans)
                    .color(t.on_surface)
                    .width(label_w),
            )
            .size(label_w, h),
        )
        .at(label_x as i32, 0),
    );
    stack = stack.child(
        Place::new(
            Frame::new(
                TextNode::new(match p.text {
                    Some(t) => t.to_string(),
                    None => format!("{}%", p.percent),
                })
                    .size(theme::TYPE_LABEL_SMALL)
                    .family(Family::Mono)
                    .color(t.on_surface)
                    .width(44)
                    .halign(HAlign::Right),
            )
            .size(44, h),
        )
        .at(percent_x as i32, 0),
    );
    if let Some(action) = p.action {
        // 8 px gap, 1 px divider 20 px tall, 8 px gap, the 32 px action.
        let div_x = w.saturating_sub(16 + 32 + 8 + 1) as i32;
        stack = stack.child(
            Place::new(RectNode::new().size(1, 20).bg(t.outline_variant))
                .at(div_x, (h as i32 - 20) / 2),
        );
        if p.hover_action {
            stack = stack.child(
                Place::new(
                    RectNode::new()
                        .size(32, 32)
                        .radius(theme::SHAPE_FULL)
                        .bg(config::alpha(t.on_surface_variant, Layer::HOVER)),
                )
                .at(w as i32 - 48, 10),
            );
        }
        stack = stack.child(
            Place::new(
                Frame::new(
                    TextNode::new(crate::config::glyph::RIGHT)
                        .size(config::FONT_CAPTION)
                        .family(Family::Mono)
                        .color(if p.hover_action {
                            t.primary
                        } else {
                            t.on_surface
                        }),
                )
                .size(32, h),
            )
            .at(w as i32 - 48, 0),
        );
        stack =
            stack.child(Place::new(RectNode::new().size(32, 32).tag(action)).at(w as i32 - 48, 10));
    }
    // Focus ring at the pill's rim (the content is inset enough not to touch).
    if p.focused {
        stack = stack.child(
            Place::new(
                RectNode::new()
                    .size(w, h)
                    .radius(theme::SHAPE_FULL)
                    .border(2.0, t.primary),
            )
            .at(0, 0),
        );
    }

    Frame::new(stack)
        .size(w, h)
        .radius(theme::SHAPE_FULL)
        .bg(t.surface_container_high)
        .into()
}

/// A down chevron that rotates 180 degrees as `open` goes 0 -> 1, drawn as two
/// thin arms so it can turn on the frame clock (text cannot rotate).
fn chevron(open: f32, color: Rgba) -> Node {
    let w = 12.0f32;
    let h = 7.0f32;
    let thick = 1.8f32;
    let (cx, cy) = (w / 2.0, h / 2.0);
    let angle = std::f32::consts::PI * open.clamp(0.0, 1.0);
    let (sin, cos) = angle.sin_cos();
    let rot = |x: f32, y: f32| {
        let (dx, dy) = (x - cx, y - cy);
        (cx + dx * cos - dy * sin, cy + dx * sin + dy * cos)
    };
    let mut pts: Vec<(f32, f32)> = Vec::with_capacity(8);
    for ax in [0.0f32, w] {
        let (dx, dy) = (cx - ax, h);
        let len = (dx * dx + dy * dy).sqrt().max(0.001);
        let (nx, ny) = (-dy / len * thick / 2.0, dx / len * thick / 2.0);
        pts.push(rot(ax + nx, ny));
        pts.push(rot(cx + nx, h + ny));
        pts.push(rot(cx - nx, h - ny));
        pts.push(rot(ax - nx, -ny));
    }
    let min_x = pts.iter().map(|p| p.0).fold(f32::MAX, f32::min);
    let min_y = pts.iter().map(|p| p.1).fold(f32::MAX, f32::min);
    let max_x = pts.iter().map(|p| p.0).fold(f32::MIN, f32::max);
    let max_y = pts.iter().map(|p| p.1).fold(f32::MIN, f32::max);
    let (bw, bh) = (max_x - min_x, max_y - min_y);
    let tx = (14.0 - bw) / 2.0 - min_x;
    let ty = (14.0 - bh) / 2.0 - min_y;
    let pts: Vec<(f32, f32)> = pts.into_iter().map(|(x, y)| (x + tx, y + ty)).collect();
    ShapeNode::new(pts, 14, 14, color).into()
}

/// Fit `text` to `max_w` at `size`, cutting with a trailing ellipsis.
fn fit(fonts: &crate::ui::render::font::FontSet, text: &str, size: f32, max_w: u32) -> String {
    if fonts.measure(Family::Sans, text, size, 0.0) <= max_w {
        return text.to_string();
    }
    let mut out = text.to_string();
    while !out.is_empty() && fonts.measure(Family::Sans, &format!("{out}…"), size, 0.0) > max_w {
        out.pop();
    }
    format!("{out}…")
}

/// A 52 px list row: leading art, title over supporting text, trailing art.
pub fn list_item(
    app: &AppState,
    width: u32,
    leading: Option<Node>,
    title: &str,
    supporting: &str,
    trailing: Option<Node>,
    target: Target,
) -> Node {
    let hovered = app.panel_feedback(&target);
    list_item_hovered(width, leading, title, supporting, trailing, target, hovered)
}

/// [`list_item`] with the interaction state passed in, for a window that
/// tracks its own hover (the settings toplevel) instead of `app.input.hover`.
pub fn list_item_hovered(
    width: u32,
    leading: Option<Node>,
    title: &str,
    supporting: &str,
    trailing: Option<Node>,
    target: Target,
    hovered: impl Into<Feedback>,
) -> Node {
    list_item_sized(
        width, 52, leading, title, supporting, trailing, target, hovered,
    )
}

/// [`list_item`] at an explicit height (the dashboard's dense 48 px rows).
#[allow(clippy::too_many_arguments)]
pub fn list_item_sized(
    width: u32,
    height: u32,
    leading: Option<Node>,
    title: &str,
    supporting: &str,
    trailing: Option<Node>,
    target: Target,
    hovered: impl Into<Feedback>,
) -> Node {
    let t = theme::t();
    let mut text = Column::new().gap(1).child(
        TextNode::new(title)
            .size(theme::TYPE_BODY_MEDIUM)
            .tracking(theme::TRACK_BODY)
            .color(t.on_surface),
    );
    if !supporting.is_empty() {
        text = text.child(
            TextNode::new(supporting)
                .size(theme::TYPE_BODY_SMALL)
                .tracking(theme::TRACK_BODY)
                .color(t.on_surface_variant),
        );
    }
    let mut row = Row::new().gap(theme::SPACE_MD);
    if let Some(n) = leading {
        row = row.child(n);
    }
    row = row.child(text).spacer();
    if let Some(n) = trailing {
        row = row.child(n);
    }
    let mut f = Frame::new(row)
        .insets(Insets::xh(theme::SPACE_LG, 0))
        .size(width, height)
        .radius(theme::SHAPE_SM)
        .tag(target);
    if let Some(bg) = hovered.into().veil(t.on_surface) {
        f = f.bg(bg);
    }
    f.into()
}

/// A surface card: the container a group of rows sits on.
pub fn card<N: Into<Node>>(child: N) -> Node {
    let t = theme::t();
    Frame::new(child)
        .radius(theme::SHAPE_LG)
        .bg(t.surface_container)
        .into()
}

/// A dialog card, with M3's 24 px padding.
pub fn dialog<N: Into<Node>>(child: N) -> Node {
    let t = theme::t();
    Frame::new(child)
        .pad(theme::SPACE_XL)
        .radius(theme::SHAPE_XL)
        .bg(t.surface_container_high)
        .into()
}

/// The full-surface scrim behind a dialog (its own hit area).
pub fn scrim(target: Target) -> Node {
    RectNode::new()
        .fill()
        .bg(theme::t().scrim)
        .tag(target)
        .into()
}

/// A 1 px horizontal separator `width` px long.
pub fn divider(width: u32) -> Node {
    RectNode::new()
        .size(width, 1)
        .bg(theme::t().outline_variant)
        .into()
}

/// A 40 px quiet pill toggle: selected choices sit on the secondary
/// container with matched ink; unselected ones stay text-only and take a
/// translucent state layer. Used where several footer controls compete with
/// the main content for attention.
pub fn toggle_button(
    label: &str,
    selected: bool,
    target: Target,
    feedback: impl Into<Feedback>,
) -> Node {
    let t = theme::t();
    let feedback = feedback.into();
    let (base, ink) = if selected {
        (Some(t.secondary_container), t.on_secondary_container)
    } else {
        (None, t.on_surface_variant)
    };
    let bg = match base {
        Some(fill) => Some(feedback.over(fill, ink)),
        None => feedback.veil(t.on_surface),
    };
    let mut f = Frame::new(
        TextNode::new(label)
            .size(theme::TYPE_BODY_MEDIUM)
            .tracking(theme::TRACK_BODY)
            .color(ink),
    )
    .insets(Insets::xh(theme::SPACE_LG, 0))
    .size(0, 40)
    .radius(theme::SHAPE_FULL)
    .tag(target);
    if let Some(c) = bg {
        f = f.bg(c);
    }
    f.into()
}

/// A 32 px chip. Some themes have nearly identical neutral and selected
/// fills; mark only the selected choice with an inset stroke in its own ink.
pub fn chip(label: &str, selected: bool, target: Target) -> Node {
    chip_feedback(label, selected, target, Feedback::default())
}

/// [`chip`] with explicit interaction feedback.
pub fn chip_feedback(
    label: &str,
    selected: bool,
    target: Target,
    feedback: impl Into<Feedback>,
) -> Node {
    let t = theme::t();
    let (bg, ink) = if selected {
        (t.secondary_container, t.on_secondary_container)
    } else {
        (t.surface_container_high, t.on_surface_variant)
    };
    let bg = feedback.into().over(bg, ink);
    let mut chip = Frame::new(
        TextNode::new(label)
            .size(theme::TYPE_BODY_MEDIUM)
            .tracking(theme::TRACK_LABEL)
            .color(ink),
    )
    .insets(Insets::xh(theme::SPACE_MD, 0))
    .size(0, 32)
    .radius(theme::SHAPE_SM)
    .tag(target)
    .bg(bg);
    if selected {
        chip = chip.border(1.5, ink);
    }
    chip.into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::render::fb::Rect;
    use crate::ui::render::font::{FontSet, Painter};
    use crate::ui::scene::{layout_at, Ctx, Item};

    fn painter() -> Painter {
        for p in crate::config::SANS_FONTS {
            if let Ok(px) = Painter::new(p) {
                return px;
            }
        }
        panic!("no test font available");
    }

    fn rect_tagged(items: &[Item], t: &Target) -> Option<crate::ui::render::fb::Rect> {
        items.iter().find_map(|i| match i {
            Item::Rect {
                rect, tag: Some(x), ..
            } if x == t => Some(*rect),
            _ => None,
        })
    }

    #[test]
    fn feedback_retints_controls_without_resizing_their_hit_areas() {
        let fonts = FontSet::new(painter(), painter());
        let chip_area = |f: Feedback| {
            let node = chip_feedback("Lively", true, Target::Settings, f);
            let items = layout_at(&node, 90, 32, &fonts);
            let r = rect_tagged(&items, &Target::Settings).expect("chip");
            (r, items)
        };
        let (plain_r, plain) = chip_area(Feedback::default());
        let (hov_r, hovered) = chip_area(Feedback(0.12));
        assert_eq!(plain_r, hov_r);
        assert_ne!(plain, hovered);
        let plain_switch = layout_at(
            &switch_feedback(false, 0.0, Target::Settings, Feedback::default()),
            52,
            32,
            &fonts,
        );
        let hover_switch = layout_at(
            &switch_feedback(false, 0.0, Target::Settings, Feedback(0.08)),
            52,
            32,
            &fonts,
        );
        assert_ne!(plain_switch, hover_switch);
        let plain_slider = layout_at(
            &slider_feedback(180, 0.4, Target::Settings, Feedback::default()),
            180,
            20,
            &fonts,
        );
        let hover_slider = layout_at(
            &slider_feedback(180, 0.4, Target::Settings, Feedback(0.12)),
            180,
            20,
            &fonts,
        );
        assert!(hover_slider.len() > plain_slider.len());
        assert_eq!(
            rect_tagged(&plain_slider, &Target::Settings),
            rect_tagged(&hover_slider, &Target::Settings)
        );
    }

    #[test]
    fn toggle_button_feedback_and_selection_keep_the_same_hit() {
        let fonts = FontSet::new(painter(), painter());
        let build = |selected: bool, feedback: Feedback| {
            let node = toggle_button("Auto · off", selected, Target::Settings, feedback);
            let items = layout_at(&node, 140, 40, &fonts);
            let r = rect_tagged(&items, &Target::Settings).expect("toggle hit");
            (r, items)
        };
        let (plain_r, plain) = build(false, Feedback::default());
        let (hov_r, hov) = build(false, Feedback(0.08));
        let (sel_r, sel) = build(true, Feedback::default());
        let (sel_hov_r, sel_hov) = build(true, Feedback(0.12));
        assert_eq!(plain_r, hov_r);
        assert_eq!(plain_r, sel_r);
        assert_eq!(plain_r, sel_hov_r);
        assert_eq!(plain_r.h, 40);
        assert!(plain_r.w > 0);
        assert_ne!(plain, hov);
        assert_ne!(plain, sel);
        assert_ne!(sel, sel_hov);
    }

    #[test]
    fn split_button_halves_split_the_pill_and_keep_their_own_targets() {
        let fonts = FontSet::new(painter(), painter());
        let node = split_button_parts(
            &fonts,
            Feedback::default(),
            Feedback::default(),
            crate::config::glyph::WIFI,
            "HomeNet",
            true,
            0.0,
            Target::DashWifiRadio,
            Target::DashWifi,
            182,
        );
        let items = layout_at(&node, 182, 40, &fonts);
        let lead = rect_tagged(&items, &Target::DashWifiRadio).expect("leading segment");
        let trail = rect_tagged(&items, &Target::DashWifi).expect("trailing segment");
        assert_eq!((lead.x, lead.y, lead.w, lead.h), (0, 0, 134, 40));
        assert_eq!((trail.x, trail.y, trail.w, trail.h), (134, 0, 48, 40));
        assert_eq!(lead.right(), trail.x, "the halves meet once, no overlap");
    }

    #[test]
    fn a_slider_icon_and_its_track_never_overlap() {
        let fonts = FontSet::new(painter(), painter());
        let node = slider_inset_parts(
            false,
            348,
            crate::config::glyph::VOLUME,
            crate::config::glyph::VOLUME_MUTE,
            false,
            0.0,
            Target::VolSlider,
            Some(Target::VolMute),
        );
        let items = layout_at(&node, 348, 48, &fonts);
        let icon = rect_tagged(&items, &Target::VolMute).expect("icon hit");
        let track = rect_tagged(&items, &Target::VolSlider).expect("track hit");
        assert!(
            icon.right() <= track.x,
            "the icon ends before the track starts"
        );
        assert_eq!((track.x, track.w), (44, 260));
        // At 0 % the thumb still starts at the track, right of the icon.
        let thumb = items
            .iter()
            .find_map(|i| match i {
                Item::Rect { rect, .. } if rect.w == 20 && rect.h == 20 => Some(*rect),
                _ => None,
            })
            .expect("thumb");
        assert!(thumb.x >= track.x);
    }

    fn pill(fonts: &FontSet, frac: f32) -> Node {
        slider_pill(
            fonts,
            SliderPill {
                width: 372,
                glyph: crate::config::glyph::VOLUME,
                label: "Volume",
                percent: 100,
                text: None,
                frac,
                muted: false,
                focused: false,
                icon_target: Some(Target::VolMute),
                track: Target::VolSlider,
                action: Some(Target::DashSliderAction(1)),
                hover_icon: false,
                hover_action: false,
            },
        )
    }

    fn fill_of(
        items: &[Item],
    ) -> Option<(
        crate::ui::scene::style::Corners,
        crate::ui::render::fb::Rect,
    )> {
        let c = theme::mix(theme::t().surface_container_high, theme::t().primary, 0.30);
        items.iter().find_map(|i| match i {
            Item::Rect { rect, style, .. } if style.bg == Some(c) => Some((style.radius, *rect)),
            _ => None,
        })
    }

    #[test]
    fn the_pill_fill_is_clipped_on_its_left_and_the_tick_stays_inside() {
        let fonts = FontSet::new(painter(), painter());
        let items = layout_at(&pill(&fonts, 1.0), 372, 52, &fonts);
        let (corners, rect) = fill_of(&items).expect("the value fill");
        assert_eq!(rect, Rect::new(0, 0, 372, 52));
        assert_eq!(corners.tl, 26.0, "left radius follows the pill");
        assert_eq!(corners.bl, 26.0);
        // At 100 % the fill takes the pill's own cap, not square ears.
        assert_eq!(corners.tr, 26.0);
        assert_eq!(corners.br, 26.0);
        let tick = items
            .iter()
            .find_map(|i| match i {
                Item::Rect { rect, .. } if rect.w == 2 && rect.h == 18 => Some(*rect),
                _ => None,
            })
            .expect("handle tick");
        assert_eq!(tick.x, 364);
        assert!(tick.right() <= 372);
        assert_eq!(
            rect_tagged(&items, &Target::VolSlider),
            Some(Rect::new(0, 0, 372, 52))
        );
        assert_eq!(
            rect_tagged(&items, &Target::DashSliderAction(1)),
            Some(Rect::new(324, 10, 32, 32))
        );
        assert_eq!(
            rect_tagged(&items, &Target::VolMute),
            Some(Rect::new(10, 10, 32, 32))
        );
    }

    #[test]
    fn the_fill_right_corners_grow_only_at_the_pill_end() {
        let fonts = FontSet::new(painter(), painter());
        let half = layout_at(&pill(&fonts, 0.5), 372, 52, &fonts);
        let (corners, rect) = fill_of(&half).expect("half fill");
        assert_eq!(rect.w, 186);
        assert_eq!(corners.tr, 0.0, "straight edge in the middle");
        let tick = half
            .iter()
            .find_map(|i| match i {
                Item::Rect { rect, .. } if rect.w == 2 && rect.h == 18 => Some(*rect),
                _ => None,
            })
            .expect("tick");
        assert_eq!(tick.x, 178);
        assert!(tick.right() <= rect.right());
        let zero = layout_at(&pill(&fonts, 0.0), 372, 52, &fonts);
        assert!(fill_of(&zero).is_none(), "no fill at 0 %");
        // 10 px before the end: the radius is the 26 px cap minus the gap.
        let near = 362.0 / 372.0;
        let almost = layout_at(&pill(&fonts, near), 372, 52, &fonts);
        let (corners, rect) = fill_of(&almost).expect("near-full fill");
        assert_eq!(rect.w, 362);
        assert_eq!(corners.tr, 16.0);
    }

    #[test]
    fn the_quarter_ticks_keep_out_of_the_label_and_percentage() {
        let fonts = FontSet::new(painter(), painter());
        let items = layout_at(&pill(&fonts, 0.0), 372, 52, &fonts);
        let ticks: Vec<Rect> = items
            .iter()
            .filter_map(|i| match i {
                Item::Rect { rect, .. } if rect.w == 1 && rect.h == 12 => Some(*rect),
                _ => None,
            })
            .collect();
        // 20 % (74) sits under "Volume"; 80 % (298) inside the 44 px
        // percentage box at 263..307; only 40 % and 60 % are free.
        assert_eq!(ticks.len(), 2);
        assert_eq!(ticks[0].x, 149);
        assert_eq!(ticks[1].x, 223);
    }

    #[test]
    fn selected_icon_buttons_use_a_tonal_indicator_inside_the_same_hit() {
        let fonts = FontSet::new(painter(), painter());
        let t = theme::t();
        let off = icon_button_colored(
            Feedback::default(),
            "x",
            Target::Sound,
            false,
            t.on_surface_variant,
            32,
        );
        let on = icon_button_colored(
            Feedback::default(),
            "x",
            Target::Sound,
            true,
            t.on_surface_variant,
            32,
        );
        let paint = |node: &Node| {
            layout_at(node, 32, 32, &fonts)
                .into_iter()
                .filter_map(|i| match i {
                    Item::Rect { rect, style, .. } => Some((rect, style.bg)),
                    Item::Text { rect, color, .. } => Some((rect, Some(color))),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        let a = paint(&off);
        let b = paint(&on);
        let hit = |v: &Vec<(Rect, Option<Rgba>)>| {
            v.iter()
                .find(|(r, _)| (r.w, r.h) == (32, 32))
                .map(|x| x.0)
                .unwrap()
        };
        assert_eq!(hit(&a), hit(&b));
        assert!(!a
            .iter()
            .any(|(r, c)| *c == Some(t.secondary_container) && (r.w, r.h) == (32, 32)));
        assert!(b
            .iter()
            .any(|(r, c)| *c == Some(t.secondary_container) && (r.w, r.h) == (32, 32)));
        assert!(b.iter().any(|(_, c)| *c == Some(t.on_secondary_container)));
    }

    #[test]
    fn chip_selection_has_a_distinct_mark_without_moving_the_hit() {
        let fonts = FontSet::new(painter(), painter());
        let paint = |label: &str, selected| {
            let node = chip(label, selected, Target::Settings);
            let size = node.measure(&Ctx { fonts: &fonts });
            let items = layout_at(&node, size.w, size.h, &fonts);
            let text = items
                .iter()
                .find_map(|item| match item {
                    Item::Text { rect, .. } => Some(*rect),
                    _ => None,
                })
                .unwrap();
            assert!(
                text.x >= 2 && text.right() + 2 <= size.w,
                "{label}: {text:?}"
            );
            items
                .into_iter()
                .find_map(|item| match item {
                    Item::Rect {
                        rect,
                        style,
                        tag: Some(Target::Settings),
                    } => Some(((rect, text), style.border)),
                    _ => None,
                })
                .unwrap()
        };
        for label in ["Off", "Top", "Day", "Subtle", "Frequent"] {
            let (off, plain) = paint(label, false);
            let (on, mark) = paint(label, true);
            assert_eq!(off, on);
            assert!(plain.is_none());
            let (_, ink) = mark.expect("selection mark");
            assert!(theme::contrast(ink, theme::t().secondary_container) >= 3.0);
        }
    }

    /// A fixed-height builder (one that passes width 0 to `Frame::size`) must
    /// still paint its whole measured width; width 0 means "from content".
    #[test]
    fn auto_width_builders_paint_their_full_width() {
        let fonts = FontSet::new(painter(), painter());
        let ctx = Ctx { fonts: &fonts };
        let cases = [
            (
                button(Button::Filled, "Apply", Target::Settings, false),
                40,
                Target::Settings,
            ),
            (chip("Wi-Fi", true, Target::Network), 32, Target::Network),
        ];
        for (node, h, target) in cases {
            let m = node.measure(&ctx);
            assert_eq!(m.h, h);
            assert!(m.w > 32, "the label gives the width: {m:?}");
            let items = layout_at(&node, m.w, h, &fonts);
            let bg = items
                .iter()
                .find_map(|i| match i {
                    Item::Rect {
                        rect, tag: Some(t), ..
                    } if *t == target => Some(*rect),
                    _ => None,
                })
                .expect("the component's hit/background rect");
            assert_eq!((bg.w, bg.h), (m.w, h), "background matches the label");
        }
    }
}
