//! Sound panel: volume slider, mute, output picker.

use crate::app::AppState;
use crate::config::{self, alpha, glyph, scheme};
use crate::model::Target;
use crate::panels::{header, icon_button, row};
use crate::ui::render::font::Family;
use crate::ui::scene::{Align, Column, Frame, Node, Place, RectNode, Row, TextNode};

pub fn build(app: &AppState, inner: u32) -> Node {
    let s = scheme();
    let a = &app.model.audio;
    let pct = (a.volume * 100.0).round().clamp(0.0, 100.0) as u32;

    let mute = icon_button(
        if a.muted || a.volume <= 0.001 {
            glyph::VOLUME_MUTE
        } else {
            glyph::VOLUME
        },
        Target::VolMute,
        a.muted,
        app,
    );
    let slider_w = inner.saturating_sub(120);
    let fill_w = (slider_w as f32 * a.volume.clamp(0.0, 1.0)).round() as u32;
    let slider = Frame::new(
        Place::new(RectNode::new().size(fill_w, 6).radius(3.0).bg(if a.muted {
            s.muted
        } else {
            s.teal
        }))
        .at(0, 0),
    )
    .size(slider_w, 8)
    .radius(3.0)
    .bg(alpha(s.line, 0.9))
    .tag(Target::VolSlider);

    let volume_row = Row::new().gap(10).child(mute).child(slider).child(
        TextNode::new(format!("{pct}%"))
            .size(config::FONT_SMALL)
            .family(Family::Mono)
            .color(if a.muted { s.muted } else { s.fg }),
    );

    let mut col = Column::new()
        .gap(10)
        .align(Align::Stretch)
        .child(header("Sound"))
        .child(volume_row);

    // Outputs.
    col = col.child(header("Outputs"));
    if a.sinks.is_empty() {
        col = col.child(
            TextNode::new("No output list (PipeWire/pactl unavailable)")
                .size(config::FONT_SMALL)
                .color(s.muted),
        );
    } else {
        for (i, sink) in a.sinks.iter().take(5).enumerate() {
            let selected = sink.active;
            let content = Row::new()
                .gap(8)
                .child(
                    TextNode::new(if selected { glyph::VOLUME } else { "\u{f10c}" })
                        .size(config::FONT_SMALL)
                        .family(Family::Mono)
                        .color(if selected { s.teal } else { s.muted }),
                )
                .child(
                    TextNode::new(crate::panels::elide(
                        Family::Sans,
                        &sink.description,
                        inner.saturating_sub(150),
                        &app.fonts,
                        config::FONT_SMALL,
                    ))
                    .size(config::FONT_SMALL)
                        .family(Family::Sans)
                        .color(if selected { s.teal } else { s.fg }),
                )
                .spacer()
                .child(
                    TextNode::new(crate::panels::elide(
                        Family::Mono,
                        &sink.name,
                        120,
                        &app.fonts,
                        config::FONT_MICRO,
                    ))
                    .size(config::FONT_MICRO)
                    .family(Family::Mono)
                    .color(s.muted)
                    .width(120)
                        .halign(crate::ui::scene::HAlign::Right),
                );
            col = col.child(row(
                content,
                inner,
                32,
                selected,
                Some(Target::VolSink(i)),
                app,
            ));
        }
    }

    let hint = TextNode::new("Scroll the bar icon to adjust · drag the slider")
        .size(config::FONT_MICRO)
        .family(Family::Sans)
        .color(s.muted);
    col = col.child(hint);
    col.into()
}
