//! Sound panel: volume slider, mute, output picker.
//! The legacy popup; M3 roles, a shared slider and list items for outputs.

use crate::app::AppState;
use crate::config::{self, glyph};
use crate::model::Target;
use crate::panels::header;
use crate::ui::components;
use crate::ui::render::font::Family;
use crate::ui::scene::{Align, Column, Node, Row, TextNode};
use crate::ui::theme;

/// The legacy popup: a title over the body.
pub fn build(app: &AppState, inner: u32) -> Node {
    Column::new()
        .gap(theme::SPACE_MD)
        .align(Align::Stretch)
        .child(header("Sound"))
        .child(body(app, inner))
        .child(
            TextNode::new("Scroll the bar icon to adjust · drag the slider")
                .size(theme::TYPE_BODY_SMALL)
                .tracking(theme::TRACK_BODY)
                .family(Family::Sans)
                .color(theme::t().on_surface_variant),
        )
        .into()
}

/// The body alone (volume, mute, outputs): the popup's, and the control
/// center's Sound page.
pub fn body(app: &AppState, inner: u32) -> Node {
    let tk = theme::t();
    let a = &app.model.audio;
    let pct = (a.volume * 100.0).round().clamp(0.0, 100.0) as u32;
    let mute_icon = if a.muted || a.volume <= 0.001 {
        glyph::VOLUME_MUTE
    } else {
        glyph::VOLUME
    };
    let mute = components::icon_button(app, mute_icon, Target::VolMute, a.muted);
    let slider_w = inner.saturating_sub(40 + 2 * theme::SPACE_MD + 46).max(80);
    let slider = components::slider(slider_w, a.volume.clamp(0.0, 1.0), Target::VolSlider);
    let volume_row = Row::new()
        .gap(theme::SPACE_MD)
        .child(mute)
        .child(slider)
        .child(
            TextNode::new(format!("{pct}%"))
                .size(theme::TYPE_LABEL_SMALL)
                .family(Family::Mono)
                .color(if a.muted {
                    tk.on_surface_variant
                } else {
                    tk.on_surface
                }),
        );

    let mut col = Column::new().gap(theme::SPACE_MD).align(Align::Stretch);
    col = col.child(volume_row);

    // Outputs.
    col = col.child(
        TextNode::new("Outputs")
            .size(theme::TYPE_LABEL_SMALL)
            .tracking(theme::TRACK_LABEL)
            .family(Family::Sans)
            .color(tk.on_surface_variant),
    );
    if a.sinks.is_empty() {
        col = col.child(
            TextNode::new("No output list (PipeWire/pactl unavailable)")
                .size(theme::TYPE_BODY_SMALL)
                .tracking(theme::TRACK_BODY)
                .family(Family::Sans)
                .color(tk.on_surface_variant),
        );
    } else {
        for (i, sink) in a.sinks.iter().take(5).enumerate() {
            let leading: Node = TextNode::new(if sink.active {
                glyph::VOLUME
            } else {
                "\u{f10c}"
            })
            .size(config::FONT_SIZE)
            .family(Family::Mono)
            .color(if sink.active {
                tk.on_surface
            } else {
                tk.on_surface_variant
            })
            .into();
            let title = crate::panels::elide(
                Family::Sans,
                &sink.description,
                inner.saturating_sub(150),
                &app.fonts,
                theme::TYPE_BODY_MEDIUM,
            );
            let supporting = crate::panels::elide(
                Family::Mono,
                &sink.name,
                inner.saturating_sub(150),
                &app.fonts,
                theme::TYPE_BODY_SMALL,
            );
            col = col.child(components::list_item(
                app,
                inner,
                Some(leading),
                &title,
                &supporting,
                None,
                Target::VolSink(i),
            ));
        }
    }

    col.into()
}
