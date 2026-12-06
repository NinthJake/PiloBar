//! The Bluetooth section of the control dashboard.
//!
//! Paired devices and devices found by the bounded scan, connect/pair
//! actions, BlueZ's confirmation prompt and the radio/scan controls.

use crate::app::AppState;
use crate::config::{self, alpha, glyph, scheme};
use crate::model::{BtDevice, BtTaskKind, Target, TaskPhase};
use crate::ui::render::font::Family;
use crate::ui::scene::{Align, Column, Frame, HAlign, Node, Row, Stack, TextNode};

fn pill(label: &str, target: Target, app: &AppState, active: bool) -> Node {
    let s = scheme();
    let hov = app.input.hover.as_ref() == Some(&target);
    let w = app
        .fonts
        .measure(Family::Sans, label, config::FONT_CAPTION, 0.0)
        + 14;
    Stack::new()
        .child(crate::ui::scene::RectNode::new().size(w, 24).tag(target))
        .child(
            crate::ui::scene::RectNode::new()
                .size(w, 24)
                .radius(6.0)
                .bg(if active {
                    alpha(s.teal, 0.2)
                } else if hov {
                    alpha(s.steel, 0.22)
                } else {
                    alpha(s.line, 0.55)
                }),
        )
        .child(
            TextNode::new(label)
                .size(config::FONT_CAPTION)
                .family(Family::Sans)
                .color(if active || hov { s.teal } else { s.fg }),
        )
        .into()
}

fn device_row(app: &AppState, inner: u32, d: &BtDevice, target: Target) -> Node {
    let s = scheme();
    let bt = &app.model.bt;
    let running = bt.conn.running_for(&d.address);
    let (status, color) = if running {
        (
            match bt.task_kind {
                BtTaskKind::Pair => "pairing…",
                BtTaskKind::Disconnect => "disconnecting…",
                _ => "connecting…",
            }
            .to_string(),
            s.teal,
        )
    } else if d.connected {
        (
            d.battery
                .map(|b| format!("connected · {b}%"))
                .unwrap_or_else(|| "connected".into()),
            s.teal,
        )
    } else if d.paired {
        (
            d.battery
                .map(|b| format!("paired · {b}%"))
                .unwrap_or_else(|| "paired".into()),
            s.muted,
        )
    } else {
        ("nearby".to_string(), s.muted)
    };
    let content = Row::new()
        .gap(8)
        .child(
            TextNode::new(glyph::BLUETOOTH)
                .size(config::FONT_CAPTION)
                .family(Family::Mono)
                .color(if d.connected { s.teal } else { s.muted }),
        )
        .child(
            TextNode::new(crate::panels::elide(
                Family::Sans,
                if d.name.is_empty() {
                    &d.address
                } else {
                    &d.name
                },
                inner.saturating_sub(150),
                &app.fonts,
                config::FONT_SMALL,
            ))
            .size(config::FONT_SMALL)
            .family(Family::Sans)
            .color(if d.connected { s.teal } else { s.fg }),
        )
        .spacer()
        .child(
            TextNode::new(status)
                .size(config::FONT_MICRO)
                .family(Family::Mono)
                .color(color)
                .width(132)
                .halign(HAlign::Right),
        );
    crate::panels::row(content, inner, 32, d.connected, Some(target), app)
}

fn scroll_hint(total: usize, scroll: usize, visible: usize, what: &str) -> Node {
    let shown = total.saturating_sub(scroll).min(visible);
    let more = total.saturating_sub(scroll + shown);
    let text = if more > 0 {
        format!("{more} more {what} · scroll")
    } else {
        format!("{} above · scroll", scroll)
    };
    TextNode::new(text)
        .size(config::FONT_MICRO)
        .family(Family::Sans)
        .color(scheme().muted)
        .into()
}

/// The expanded Bluetooth body (below the header row).
pub fn build(app: &AppState, inner: u32) -> Node {
    let s = scheme();
    let bt = &app.model.bt;
    let mut col = Column::new().gap(8).align(Align::Stretch);

    let mut actions = Row::new().gap(6);
    actions = actions.child(pill(
        if bt.powered { "Radio on" } else { "Radio off" },
        Target::DashBtRadio,
        app,
        bt.powered,
    ));
    if bt.powered {
        actions = actions.child(pill(
            if bt.scanning { "Stop scan" } else { "Scan" },
            Target::DashBtScan,
            app,
            bt.scanning,
        ));
        if bt.scanning {
            actions = actions.child(
                TextNode::new("scanning…")
                    .size(config::FONT_MICRO)
                    .family(Family::Sans)
                    .color(s.teal),
            );
        }
    }
    col = col.child(actions);

    if !bt.available {
        col = col.child(
            TextNode::new("No Bluetooth adapter")
                .size(config::FONT_SMALL)
                .family(Family::Sans)
                .color(s.muted),
        );
        return col.into();
    }
    if !bt.powered {
        col = col.child(
            TextNode::new("Bluetooth is off")
                .size(config::FONT_SMALL)
                .family(Family::Sans)
                .color(s.muted),
        );
        return col.into();
    }

    // BlueZ's confirmation prompt while pairing.
    if let Some(prompt) = bt.prompt.as_ref() {
        col = col.child(
            Frame::new(
                Column::new()
                    .gap(6)
                    .align(Align::Stretch)
                    .child(crate::panels::header("Pairing confirmation"))
                    .child(
                        TextNode::new(crate::panels::wrap(
                            prompt,
                            inner.saturating_sub(12),
                            3,
                            &app.fonts,
                            config::FONT_MICRO,
                        ))
                        .size(config::FONT_MICRO)
                        .family(Family::Sans)
                        .color(s.fg),
                    )
                    .child(
                        Row::new()
                            .gap(6)
                            .child(pill("Confirm", Target::DashBtPromptYes, app, true))
                            .child(pill("Cancel", Target::DashBtPromptNo, app, false)),
                    ),
            )
            .pad(8)
            .radius(6.0)
            .bg(alpha(s.line, 0.25)),
        );
    }

    if bt.conn.phase == TaskPhase::Failed && !bt.conn.error.is_empty() {
        col = col.child(
            TextNode::new(crate::panels::elide(
                Family::Sans,
                &bt.conn.error,
                inner,
                &app.fonts,
                config::FONT_MICRO,
            ))
            .size(config::FONT_MICRO)
            .family(Family::Sans)
            .color(s.error),
        );
    }

    let paired: Vec<(usize, &BtDevice)> = bt
        .devices
        .iter()
        .enumerate()
        .filter(|(_, d)| d.paired)
        .collect();
    let nearby: Vec<(usize, &BtDevice)> = bt
        .devices
        .iter()
        .enumerate()
        .filter(|(_, d)| !d.paired)
        .collect();
    let paired_total = paired.len();
    let nearby_total = nearby.len();
    let pair_scroll = app
        .model
        .dashboard
        .bt_pair_scroll
        .min(paired_total.saturating_sub(4));
    let near_scroll = app
        .model
        .dashboard
        .bt_near_scroll
        .min(nearby_total.saturating_sub(4));

    if paired.is_empty() {
        col = col.child(
            TextNode::new("No paired devices")
                .size(config::FONT_MICRO)
                .family(Family::Sans)
                .color(s.muted),
        );
    } else {
        col = col.child(crate::panels::header("Paired"));
        for (i, d) in paired.into_iter().skip(pair_scroll).take(4) {
            col = col.child(device_row(app, inner, d, Target::DashBtPairedRow(i)));
        }
        if paired_total > 4 {
            col = col.child(scroll_hint(paired_total, pair_scroll, 4, "paired"));
        }
    }

    if !nearby.is_empty() {
        col = col.child(crate::panels::header("Nearby"));
        for (i, d) in nearby.into_iter().skip(near_scroll).take(4) {
            col = col.child(device_row(app, inner, d, Target::DashBtNearbyRow(i)));
        }
        if nearby_total > 4 {
            col = col.child(scroll_hint(nearby_total, near_scroll, 4, "nearby"));
        }
    } else if bt.scanning {
        col = col.child(
            TextNode::new("Scanning for devices…")
                .size(config::FONT_MICRO)
                .family(Family::Sans)
                .color(s.muted),
        );
    } else {
        col = col.child(
            TextNode::new("No devices found")
                .size(config::FONT_MICRO)
                .family(Family::Sans)
                .color(s.muted),
        );
    }
    col.into()
}
