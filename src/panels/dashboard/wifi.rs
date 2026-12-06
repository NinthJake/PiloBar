//! The Wi-Fi section of the control dashboard.
//!
//! T14 only shows the header state; the network list and connect actions are
//! T16's. [`build`] is the hook: it returns the expanded body and T16 fills it
//! with the list without touching the rest of the dashboard.

use crate::app::AppState;
use crate::config::{self, scheme};
use crate::ui::render::font::Family;
use crate::ui::scene::{Column, Node, TextNode};

/// The expanded Wi-Fi body (below the header row).
pub fn build(app: &AppState, inner: u32) -> Node {
    let s = scheme();
    let n = &app.model.net;
    let status = if n.busy {
        "Working…".to_string()
    } else if n.wired {
        format!("Wired · {}", n.iface)
    } else if n.connected {
        format!("{} · {}%", n.ssid, n.signal)
    } else {
        n.detail.clone()
    };
    let status = if status.is_empty() {
        "Not connected".to_string()
    } else {
        status
    };
    let mut col = Column::new()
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
            .color(if n.connected { s.fg } else { s.muted }),
        )
        .child(
            TextNode::new(crate::panels::wrap(
                "The network list and connect actions arrive in the next build (T16).",
                inner,
                2,
                &app.fonts,
                config::FONT_MICRO,
            ))
            .size(config::FONT_MICRO)
            .family(Family::Sans)
            .color(s.muted),
        );
    // T16 hook: replace the hint below with the network rows.
    let _ = &mut col;
    col.into()
}
