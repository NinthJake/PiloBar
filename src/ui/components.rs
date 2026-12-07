//! Material 3 components built from the theme tokens.
//!
//! Every builder returns a [`Node`] and takes a [`Target`] where the whole
//! component is one hit area. No colour is written here: everything comes from
//! [`theme::t`](crate::ui::theme::t), so a theme change re-colours the lot.
//! Interaction state is passed in (`hovered`, `selected`, the animated switch
//! `handle`) so the caller keeps ownership of its `Anim`s.
//!
//! The scene graph has no percentage layout, so the builders that paint a
//! full-width row — [`slider`], [`list_item`] and [`divider`] — take their
//! layout width in pixels; the card's inner width is what the panels pass.

use crate::app::AppState;
use crate::config::{self, Rgba};
use crate::model::Target;
use crate::ui::render::font::Family;
use crate::ui::scene::style::Insets;
use crate::ui::scene::{Align, Column, Frame, Node, Place, RectNode, Row, Stack, TextNode};
use crate::ui::theme::{self, Layer};

/// A translucent M3 state layer (for controls that sit on an unknown surface,
/// so the layer is left semi-transparent for the background to show through).
fn veil(c: Rgba, layer: Layer) -> Rgba {
    config::alpha(c, layer.alpha())
}

/// A filled/tonal hover: the state layer composited over the fill.
fn over(fill: Rgba, ink: Rgba) -> Rgba {
    theme::state(ink, Layer::Hover, fill)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    Filled,
    Tonal,
    Outlined,
    Text,
}

/// A 40 px button; `Filled` is the primary action.
pub fn button(kind: Button, label: &str, target: Target, hovered: bool) -> Node {
    let t = theme::t();
    let (fill, ink, border) = match kind {
        Button::Filled => (Some(t.primary), t.on_primary, None),
        Button::Tonal => (Some(t.secondary_container), t.on_secondary_container, None),
        Button::Outlined => (None, t.on_surface, Some(t.outline)),
        Button::Text => (None, t.primary, None),
    };
    let bg = match (fill, hovered) {
        (Some(f), true) => Some(over(f, ink)),
        (Some(f), false) => Some(f),
        (None, true) => Some(veil(ink, Layer::Hover)),
        (None, false) => None,
    };
    let mut f = Frame::new(
        TextNode::new(label)
            .size(theme::TYPE_TITLE_MEDIUM)
            .tracking(theme::TRACK_TITLE)
            .color(ink),
    )
    .insets(Insets::xh(16, 0))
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

/// A 40×40 icon button; `selected` paints it with the primary colour.
pub fn icon_button(app: &AppState, glyph: &str, target: Target, selected: bool) -> Node {
    let base = theme::t().on_surface_variant;
    icon_button_colored(app, glyph, target, selected, base, 40)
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
    icon_button_colored(app, glyph, target, selected, base, size)
}

/// An icon button whose glyph colour is `base` when not selected, so a status
/// icon (the network one) can keep its error/on-surface tint.
pub fn icon_button_colored(
    app: &AppState,
    glyph: &str,
    target: Target,
    selected: bool,
    base: Rgba,
    size: u32,
) -> Node {
    let t = theme::t();
    let hov = app.input.hover.as_ref() == Some(&target);
    let ink = if selected { t.primary } else { base };
    let mut stack = Stack::new().child(RectNode::new().size(size, size).tag(target));
    if hov {
        stack = stack.child(
            RectNode::new()
                .size(size, size)
                .radius(theme::SHAPE_FULL)
                .bg(veil(ink, Layer::Hover)),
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
    let t = theme::t();
    let handle = handle.clamp(0.0, 1.0);
    let size = (16.0 + 8.0 * handle).round() as u32;
    let x = (8.0 + 12.0 * handle).round() as i32;
    let y = ((32 - size) / 2) as i32;
    let track = if on {
        t.primary
    } else {
        t.surface_container_highest
    };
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
    let t = theme::t();
    let frac = frac.clamp(0.0, 1.0);
    let w = width.max(20);
    let active = (w as f32 * frac).round() as u32;
    let thumb_x = ((w - 20) as f32 * frac).round() as i32;
    Frame::new(
        Stack::new()
            .align(Align::Start)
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
    let hovered = app.input.hover.as_ref() == Some(&target);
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
    hovered: bool,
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
    hovered: bool,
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
    let mut row = Row::new().gap(12);
    if let Some(n) = leading {
        row = row.child(n);
    }
    row = row.child(text).spacer();
    if let Some(n) = trailing {
        row = row.child(n);
    }
    let mut f = Frame::new(row)
        .insets(Insets::xh(16, 0))
        .size(width, height)
        .radius(theme::SHAPE_SM)
        .tag(target);
    if hovered {
        f = f.bg(theme::state(t.on_surface, Layer::Hover, t.surface));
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
        .pad(24)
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

/// A 32 px chip; `selected` fills it with the secondary container.
pub fn chip(label: &str, selected: bool, target: Target) -> Node {
    let t = theme::t();
    let (bg, ink, border) = if selected {
        (Some(t.secondary_container), t.on_secondary_container, None)
    } else {
        (None, t.on_surface_variant, Some(t.outline))
    };
    let mut f = Frame::new(
        TextNode::new(label)
            .size(theme::TYPE_BODY_MEDIUM)
            .tracking(theme::TRACK_LABEL)
            .color(ink),
    )
    .insets(Insets::xh(12, 0))
    .size(0, 32)
    .radius(theme::SHAPE_SM)
    .tag(target);
    if let Some(c) = bg {
        f = f.bg(c);
    }
    if let Some(c) = border {
        f = f.border(1.0, c);
    }
    f.into()
}

#[cfg(test)]
mod tests {
    use super::*;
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
