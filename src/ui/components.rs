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

use crate::ui::icons::Symbol;
use crate::app::AppState;
use crate::config::{self, Rgba};
use crate::model::Target;
use crate::ui::render::font::Family;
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

/// [`icon_button`] showing a [`Symbol`], centred in the button.
pub fn icon_button_symbol(
    app: &AppState,
    symbol: Symbol,
    target: Target,
    selected: bool,
) -> Node {
    let base = theme::t().on_surface_variant;
    let feedback = app.panel_feedback(&target);
    icon_button_content(feedback, target, selected, base, 40, |ink| {
        vec![Frame::new(symbol.node(config::ICON_SIZE, ink))
            .size(40, 40)
            .into()]
    })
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
    icon_button_colored_with(feedback, glyph, target, selected, base, size, false)
}

/// Like [`icon_button_colored`], but the glyph is centred by its drawn ink in
/// the round button (the control center's header buttons).
pub fn icon_button_centered(
    feedback: Feedback,
    glyph: &str,
    target: Target,
    selected: bool,
    base: Rgba,
    size: u32,
) -> Node {
    icon_button_colored_with(feedback, glyph, target, selected, base, size, true)
}

fn icon_button_colored_with(
    feedback: Feedback,
    glyph: &str,
    target: Target,
    selected: bool,
    base: Rgba,
    size: u32,
    ink_center: bool,
) -> Node {
    icon_button_content(feedback, target, selected, base, size, |ink| {
        let glyph_node = TextNode::new(glyph)
            .size(config::ICON_SIZE)
            .family(Family::Mono)
            .color(ink);
        vec![if ink_center {
            // The frame gives the glyph the whole button rect, so centring its
            // ink lands exactly on the circle's centre (the Stack centres the
            // frame itself, whose measure is the full button size).
            Frame::new(glyph_node.center_ink()).size(size, size).into()
        } else {
            glyph_node.into()
        }]
    })
}

/// The icon button's target, disc and state layers, around whatever `content`
/// draws in the button's ink.
pub fn icon_button_content(
    feedback: Feedback,
    target: Target,
    selected: bool,
    base: Rgba,
    size: u32,
    content: impl FnOnce(Rgba) -> Vec<Node>,
) -> Node {
    disc_button(feedback, target, selected, base, size, size, content)
}

/// [`icon_button_content`] with a disc smaller than the button: the target
/// stays `size`, the disc and its state layers are `disc` wide in its middle
/// (the bar, whose full-height disc would be cut flat by the bar's edge).
pub fn disc_button(
    feedback: Feedback,
    target: Target,
    selected: bool,
    base: Rgba,
    size: u32,
    disc: u32,
    content: impl FnOnce(Rgba) -> Vec<Node>,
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
                .size(disc, disc)
                .radius(theme::SHAPE_FULL)
                .bg(bg),
        );
    }
    for node in content(ink) {
        stack = stack.child(node);
    }
    stack.into()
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
                    .size(w, 4)
                    .radius(theme::SHAPE_FULL)
                    .bg(t.primary)
                    .cut(active as f32),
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

/// A control-center row: a filled circle with the icon, two lines of text
/// and a `>` at the right end. The leading part (the circle and the text) is
/// `leading`'s hit area and the last [`SPLIT_TRAIL_W`] px are `trailing`'s;
/// a row with no targets (a placeholder) answers nothing and lets the click
/// through to the surface behind. The text is elided, never allowed to reach
/// the chevron.
pub struct SplitRow<'a> {
    pub width: u32,
    pub height: u32,
    pub glyph: Symbol<'a>,
    pub title: &'a str,
    pub supporting: &'a str,
    /// The radio is on: the circle takes the primary fill.
    pub on: bool,
    /// A greyed placeholder: the row keeps its place but reads as inert.
    pub enabled: bool,
    pub leading: Option<Target>,
    pub trailing: Option<Target>,
    pub lead_feedback: Feedback,
    pub trail_feedback: Feedback,
}

/// The trailing chevron's hit area, at the row's right end.
pub const SPLIT_TRAIL_W: u32 = 36;
/// The leading icon's circle, and the inset it sits in.
pub const SPLIT_CIRCLE: u32 = 36;
const SPLIT_INSET: u32 = 6;
/// The chevron's centre from the row's right end: as far in as the circle's
/// centre is from the left.
pub const SPLIT_EDGE: u32 = SPLIT_INSET + SPLIT_CIRCLE / 2;

pub fn split_row(fonts: &crate::ui::render::font::FontSet, r: SplitRow) -> Node {
    let t = theme::t();
    let w = r.width.max(SPLIT_CIRCLE + SPLIT_INSET * 2 + SPLIT_TRAIL_W);
    let h = r.height.max(SPLIT_CIRCLE + SPLIT_INSET * 2);
    let ink = if r.enabled { t.on_surface } else { config::alpha(t.on_surface, 0.38) };
    let sub_ink = if r.enabled {
        t.on_surface_variant
    } else {
        config::alpha(t.on_surface_variant, 0.38)
    };
    let circle_x = SPLIT_INSET as i32;
    let circle_y = (h - SPLIT_CIRCLE) / 2;
    let text_x = SPLIT_INSET + SPLIT_CIRCLE + theme::SPACE_SM;
    let text_w = w.saturating_sub(text_x + SPLIT_TRAIL_W + theme::SPACE_XS);
    let (title, sub) = (
        fit(fonts, r.title, theme::TYPE_BODY_MEDIUM, text_w),
        fit(fonts, r.supporting, theme::TYPE_BODY_SMALL, text_w),
    );
    let fill = if r.enabled {
        t.surface_container_high
    } else {
        t.surface_container
    };

    let mut stack = Stack::new().align(Align::Start).vertical(Align::Start);
    // The two hit areas exist whether or not their half is hovered.
    let lead_w = w - SPLIT_TRAIL_W;
    if let Some(target) = r.leading {
        stack = stack.child(Place::new(RectNode::new().size(lead_w, h).tag(target)).at(0, 0));
    }
    if let Some(target) = r.trailing {
        stack = stack.child(
            Place::new(RectNode::new().size(SPLIT_TRAIL_W, h).tag(target)).at(lead_w as i32, 0),
        );
    }
    // Per-part state layers: the leading part is rounded on the left, the
    // trailing one on the right, so the two never make a seam across the pill.
    if let Some(bg) = r.lead_feedback.veil(t.on_surface) {
        stack = stack.child(
            Place::new(
                RectNode::new()
                    .size(lead_w, h)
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
    if let Some(bg) = r.trail_feedback.veil(t.on_surface) {
        stack = stack.child(
            Place::new(
                RectNode::new()
                    .size(SPLIT_TRAIL_W, h)
                    .corners(Corners {
                        tl: 0.0,
                        bl: 0.0,
                        tr: theme::SHAPE_FULL,
                        br: theme::SHAPE_FULL,
                    })
                    .bg(bg),
            )
            .at(lead_w as i32, 0),
        );
    }
    // The icon's circle: the primary fill while the radio is on.
    let (circle_bg, circle_ink) = if !r.enabled {
        (t.surface_container_highest, sub_ink)
    } else if r.on {
        (t.primary, t.on_primary)
    } else {
        (t.surface_container_highest, t.on_surface_variant)
    };
    stack = stack.child(
        Place::new(
            Frame::new(r.glyph.node(config::FONT_SIZE, circle_ink))
            .size(SPLIT_CIRCLE, SPLIT_CIRCLE)
            .radius(theme::SHAPE_FULL)
            .bg(circle_bg),
        )
        .at(circle_x, circle_y as i32),
    );
    let mut text = Column::new().gap(1).child(
        TextNode::new(title)
            .size(theme::TYPE_BODY_MEDIUM)
            .tracking(theme::TRACK_BODY)
            .family(Family::Sans)
            .color(ink),
    );
    if !sub.is_empty() {
        text = text.child(
            TextNode::new(sub)
                .size(theme::TYPE_BODY_SMALL)
                .tracking(theme::TRACK_BODY)
                .family(Family::Sans)
                .color(sub_ink),
        );
    }
    // A Row centres its children across the row's full height.
    stack = stack.child(
        Place::new(
            Frame::new(Row::new().child(text)).size(text_w, h),
        )
        .at(text_x as i32, 0),
    );
    let chevron_ink = if r.enabled { ink } else { sub_ink };
    stack = stack.child(
        Place::new(
            Frame::new(
                TextNode::new(crate::config::glyph::RIGHT)
                    .size(config::FONT_CAPTION)
                    .family(Family::Mono)
                    .color(chevron_ink)
                    .width(20)
                    .center_ink(),
            )
            .size(20, h),
        )
        .at(w as i32 - SPLIT_EDGE as i32 - 10, 0),
    );

    Frame::new(stack)
        .size(w, h)
        .radius(theme::SHAPE_FULL)
        .bg(fill)
        .into()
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
/// the capsule itself up to the value (the right edge stays vertical), the
/// leading icon and label sitting inside the fill, faint quarter ticks, a
/// right-aligned percentage and an optional trailing `>`.
pub struct SliderPill<'a> {
    pub width: u32,
    pub height: u32,
    /// The icon's centre from the left edge, and the `>`'s from the right.
    pub edge: u32,
    pub glyph: Symbol<'a>,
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
    let h = p.height;
    let w = p.width.max(120);
    let button_y = (h.saturating_sub(32) / 2) as i32;
    let action_x = w.saturating_sub(p.edge + 16) as i32;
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
    // Right edge: the 32 px action (+ its divider and gaps) when present,
    // else the margin the icon's ink has on the left; then the percentage.
    let right = if p.action.is_some() {
        p.edge + 16 + 8 + 1 + 8
    } else {
        p.edge.saturating_sub(10)
    };
    let percent_x = w.saturating_sub(right + 44);
    let label_x = p.edge + 24;
    let label_w = percent_x.saturating_sub(8 + label_x);
    let label = fit(fonts, p.label, theme::TYPE_TITLE_MEDIUM, label_w);

    let mut stack = Stack::new().align(Align::Start).vertical(Align::Start);
    // The value fill is the pill's own shape cut at `fill_w` (the scene has no
    // clip): a rect of its own cannot follow the outline, narrow or near full.
    if fill_w > 0 {
        stack = stack.child(
            Place::new(
                RectNode::new()
                    .size(w, h)
                    .radius(theme::SHAPE_FULL)
                    .cut(fill_w as f32)
                    .bg(theme::mix(t.surface_container_high, t.primary, 0.30)),
            )
            .at(0, 0),
        );
        // The handle tick, 6 px inside the fill's right edge. Gone near 0 %,
        // where the pill's cap is too narrow to hold it.
        if fill_w >= 11 {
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
            Frame::new(p.glyph.node(config::FONT_SIZE, icon_ink))
            .size(20, h),
        )
        .at(p.edge as i32 - 10, 0),
    );
    if let Some(it) = p.icon_target {
        stack = stack.child(
            Place::new(RectNode::new().size(32, 32).tag(it)).at(p.edge as i32 - 16, button_y),
        );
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
        let div_x = action_x - 8 - 1;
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
                .at(action_x, button_y),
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
                        })
                        .width(32)
                        .center_ink(),
                )
                .size(32, h),
            )
            .at(action_x, 0),
        );
        stack = stack
            .child(Place::new(RectNode::new().size(32, 32).tag(action)).at(action_x, button_y));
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

/// Fit `text` to `max_w` at `size`, cutting with a trailing ellipsis.
fn fit(fonts: &crate::ui::render::font::FontSet, text: &str, size: f32, max_w: u32) -> String {
    if fonts.measure(Family::Sans, text, size, 0.0) <= max_w {
        return text.to_string();
    }
    let mut out = text.to_string();
    while !out.is_empty() && fonts.measure(Family::Sans, &format!("{out}…"), size, 0.0) > max_w {
        out.pop();
    }
    if out.is_empty() && fonts.measure(Family::Sans, "…", size, 0.0) > max_w {
        return String::new();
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

    fn row(fonts: &FontSet, width: u32, enabled: bool) -> Vec<Item> {
        let node = split_row(
            fonts,
            SplitRow {
                width,
                height: 48,
                glyph: crate::config::glyph::LOCK.into(),
                title: "Wi-Fi",
                supporting: "Not connected",
                on: true,
                enabled,
                leading: Some(Target::DashWifiRadio),
                trailing: Some(Target::DashWifi),
                lead_feedback: Feedback::default(),
                trail_feedback: Feedback::default(),
            },
        );
        layout_at(&node, width, 48, &fonts)
    }

    #[test]
    fn a_split_row_keeps_its_two_hit_areas_apart_and_inside_the_row() {
        let fonts = FontSet::new(painter(), painter());
        for width in [184u32, 96, 300] {
            let items = row(&fonts, width, true);
            let lead = rect_tagged(&items, &Target::DashWifiRadio).expect("leading part");
            let trail = rect_tagged(&items, &Target::DashWifi).expect("trailing part");
            assert_eq!((lead.x, lead.y, lead.h), (0, 0, 48));
            assert_eq!(trail.right(), width, "the chevron ends at the row's edge");
            assert_eq!(trail.w, SPLIT_TRAIL_W);
            assert_eq!(lead.right(), trail.x, "the parts meet once, no overlap");
            // The text stops short of the chevron, and every mark stays in the row.
            let mut text_right = 0;
            for it in &items {
                let r = match it {
                    Item::Rect { rect, .. } | Item::Text { rect, .. } | Item::Icon { rect, .. } => *rect,
                    _ => continue,
                };
                assert!(r.right() <= width && r.bottom() <= 48, "{r:?}");
                if matches!(it, Item::Text { .. }) && r.x < trail.x {
                    // The title and the subtitle; the chevron is the trail.
                    text_right = text_right.max(r.right());
                }
            }
            assert!(text_right <= trail.x, "{width}: text reaches {text_right}");
        }
    }

    #[test]
    fn a_placeholder_row_has_no_hit_and_is_greyed() {
        let fonts = FontSet::new(painter(), painter());
        let node = split_row(
            &fonts,
            SplitRow {
                width: 184,
                height: 48,
                glyph: crate::config::glyph::LOCK.into(),
                title: "VPN",
                supporting: "Not connected",
                on: false,
                enabled: false,
                leading: None,
                trailing: None,
                lead_feedback: Feedback(0.12),
                trail_feedback: Feedback(0.12),
            },
        );
        let items = layout_at(&node, 184, 48, &fonts);
        assert!(items.iter().all(|i| !matches!(i, Item::Rect { tag: Some(_), .. })));
        let live = row(&fonts, 184, true);
        let inks = |list: &[Item]| -> Vec<Rgba> {
            list.iter()
                .filter_map(|i| match i {
                    Item::Text { color, .. } => Some(*color),
                    _ => None,
                })
                .collect()
        };
        let (live, grey) = (inks(&live), inks(&items));
        assert_eq!(live.len(), grey.len());
        assert!(live.iter().zip(&grey).all(|(a, b)| a != b));
    }

    #[test]
    fn a_slider_icon_and_its_track_never_overlap() {
        let fonts = FontSet::new(painter(), painter());
        let node = slider_inset_parts(
            false,
            348,
            crate::config::glyph::KEY,
            crate::config::glyph::LOCK,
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
                height: 52,
                edge: 18,
                glyph: crate::config::glyph::KEY.into(),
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
    fn a_full_pill_fill_is_the_pill_and_the_tick_stays_inside() {
        let fonts = FontSet::new(painter(), painter());
        let items = layout_at(&pill(&fonts, 1.0), 372, 52, &fonts);
        let (corners, rect) = fill_of(&items).expect("the value fill");
        assert_eq!(rect, Rect::new(0, 0, 372, 52));
        assert_eq!(
            corners,
            crate::ui::scene::style::Corners::all(theme::SHAPE_FULL)
        );
        assert_eq!(cut_of(&items), Some(372.0));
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
            Some(Rect::new(338, 10, 32, 32))
        );
        assert_eq!(
            rect_tagged(&items, &Target::VolMute),
            Some(Rect::new(2, 10, 32, 32))
        );
    }

    #[test]
    fn the_pill_fill_is_cut_at_the_value_and_gone_at_zero() {
        let fonts = FontSet::new(painter(), painter());
        let half = layout_at(&pill(&fonts, 0.5), 372, 52, &fonts);
        let (_, rect) = fill_of(&half).expect("half fill");
        assert_eq!(rect.w, 372, "the pill's own shape");
        assert_eq!(cut_of(&half), Some(186.0), "painted to the value");
        let tick = half
            .iter()
            .find_map(|i| match i {
                Item::Rect { rect, .. } if rect.w == 2 && rect.h == 18 => Some(*rect),
                _ => None,
            })
            .expect("tick");
        assert_eq!(tick.x, 178);
        assert!(tick.right() <= 186);
        let zero = layout_at(&pill(&fonts, 0.0), 372, 52, &fonts);
        assert!(fill_of(&zero).is_none(), "no fill at 0 %");
    }

    fn cut_of(items: &[Item]) -> Option<f32> {
        items.iter().find_map(|i| match i {
            Item::Rect { style, .. } => style.cut,
            _ => None,
        })
    }

    /// The alpha of `items` painted solid, alone, at scale `s`.
    fn coverage(fonts: &FontSet, items: &[Item], s: f32, w: u32, h: u32) -> Vec<u8> {
        let mut solid = items.to_vec();
        crate::ui::scene::map_colors(&mut solid, |_| [255, 255, 255, 255]);
        let mut px = vec![0u32; (w * h) as usize];
        let mut buf = crate::ui::render::fb::Buf {
            px: &mut px,
            w,
            h,
            stride: w,
            x0: 0,
            y0: 0,
            s,
            top: 0,
        };
        crate::ui::scene::CpuRenderer::new(fonts).render(&solid, &mut buf);
        px.iter().map(|p| (p >> 24) as u8).collect()
    }

    /// No pixel of `fill` is covered more than the same pixel of `track`, and
    /// the `tick` only touches pixels the track all but fills.
    fn assert_inside(fonts: &FontSet, track: &Item, fill: &Item, tick: Option<&Item>, what: &str) {
        for s in [1.0f32, 1.5, 2.0] {
            let (w, h) = ((400.0 * s) as u32, (70.0 * s) as u32);
            let one = |i: &Item| coverage(fonts, std::slice::from_ref(i), s, w, h);
            let outline = one(track);
            let filled = one(fill);
            let ticked = tick.map(one);
            for (i, o) in outline.iter().enumerate() {
                let (x, y) = (i as u32 % w, i as u32 / w);
                let f = filled[i];
                assert!(f <= *o, "{what} fill at scale {s}: ({x},{y}) {f} over {o}");
                let t = ticked.as_ref().map_or(0, |t| t[i]);
                assert!(
                    t == 0 || *o >= 250,
                    "{what} tick at scale {s}: ({x},{y}) on {o}"
                );
            }
        }
    }

    #[test]
    fn a_slider_fill_and_its_tick_stay_inside_the_track_at_every_value() {
        let fonts = FontSet::new(painter(), painter());
        let t = theme::t();
        let tint = theme::mix(t.surface_container_high, t.primary, 0.30);
        let tick = config::alpha(t.on_surface, 0.28);
        for (width, height) in [(372u32, 52u32), (372, 44), (184, 52)] {
            for fill_w in 0..=width {
                let node = slider_pill(
                    &fonts,
                    SliderPill {
                        width,
                        height,
                        edge: 18,
                        glyph: crate::config::glyph::KEY.into(),
                        label: "Volume",
                        percent: 0,
                        text: None,
                        frac: fill_w as f32 / width as f32,
                        muted: false,
                        focused: false,
                        icon_target: None,
                        track: Target::VolSlider,
                        action: None,
                        hover_icon: false,
                        hover_action: false,
                    },
                );
                // An odd origin, so scaling has to round.
                let area = Rect::new(7, 3, width, height);
                let placed = crate::ui::scene::layout(&node, area, &fonts);
                // As placed, and half way out of a sliding page.
                for shift in [0i32, -20] {
                    let mut items = placed.clone();
                    crate::panels::dashboard::shift_x(&mut items, shift);
                    let painted = |c: Rgba| {
                        items[1..]
                            .iter()
                            .find(|i| matches!(i, Item::Rect { style, .. } if style.bg == Some(c)))
                    };
                    let what = format!("{width}x{height} fill {fill_w} shift {shift}");
                    match painted(tint) {
                        Some(fill) => {
                            // The slide rounds the cut-off pill again at the
                            // surface's edge, so the tick is checked at rest.
                            let tick = painted(tick).filter(|_| shift == 0);
                            assert_inside(&fonts, &items[0], fill, tick, &what)
                        }
                        None => assert_eq!(fill_w, 0, "{what}: no fill"),
                    }
                }
            }
        }
        // The thin track slider: its value bar against its track bar.
        for i in 0..=180u32 {
            let node = slider(180, i as f32 / 180.0, Target::VolSlider);
            let items = layout_at(&node, 180, 20, &fonts);
            let bar = |c: Rgba| {
                items
                    .iter()
                    .find(|i| matches!(i, Item::Rect { style, .. } if style.bg == Some(c)))
                    .expect("a bar")
            };
            let track = bar(t.surface_container_highest);
            let what = format!("track slider {i}");
            assert_inside(&fonts, track, bar(t.primary), None, &what);
        }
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
