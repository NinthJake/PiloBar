//! The Bluetooth section of the control dashboard.
//!
//! T14 shows state only; T16 fills [`build`] with the device list.

use crate::app::AppState;
use crate::config::{self, scheme};
use crate::ui::render::font::Family;
use crate::ui::scene::{Column, Node, TextNode};

/// The expanded Bluetooth body (below the header row).
pub fn build(app: &AppState, inner: u32) -> Node {
    let s = scheme();
    let bt = &app.model.bt;
    let status = if !bt.available {
        "No Bluetooth adapter".to_string()
    } else if !bt.powered {
        "Bluetooth is off".to_string()
    } else {
        let connected = bt.devices.iter().filter(|d| d.connected).count();
        format!(
            "Connected to {connected} device{}",
            if connected == 1 { "" } else { "s" }
        )
    };
    let col = Column::new()
        .gap(6)
        .child(
            TextNode::new(crate::panels::elide(
                Family::Sans,
                &status,
                inner,
                &app.fonts,
                config::FONT_SMALL,
            ))
            .size(config::FONT_SMALL)
            .family(Family::Sans)
            .color(if bt.powered { s.fg } else { s.muted }),
        )
        .child(
            TextNode::new(crate::panels::wrap(
                "The paired-device list arrives in the next build (T16).",
                inner,
                2,
                &app.fonts,
                config::FONT_MICRO,
            ))
            .size(config::FONT_MICRO)
            .family(Family::Sans)
            .color(s.muted),
        );
    col.into()
}
