//! The Bluetooth section of the control dashboard.
//!
//! Paired devices and devices found by the bounded scan, connect/pair
//! actions, the scan controls and the radio's state. BlueZ's confirmation
//! prompt is drawn by the dashboard as a dialog; this file is the list.
//! Material 3: list items, a text-button scan control and secondary text for
//! the bounded scan.

use crate::ui::icons::{self, Bt, Mark};
use crate::app::AppState;
use crate::config;
use crate::model::{BtDevice, BtTaskKind, Target, TaskPhase};
use crate::ui::components::{self, Button};
use crate::ui::render::font::Family;
use crate::ui::scene::{Align, Column, Node, Row, TextNode};
use crate::ui::theme;

fn hint(text: &str) -> Node {
    TextNode::new(text)
        .size(theme::TYPE_BODY_SMALL)
        .tracking(theme::TRACK_BODY)
        .family(Family::Sans)
        .color(theme::t().on_surface_variant)
        .into()
}

fn sub_label(text: &str) -> Node {
    TextNode::new(text)
        .size(theme::TYPE_LABEL_SMALL)
        .tracking(theme::TRACK_LABEL)
        .family(Family::Sans)
        .color(theme::t().on_surface_variant)
        .into()
}

fn device_row(app: &AppState, inner: u32, d: &BtDevice, target: Target) -> Node {
    let tk = theme::t();
    let bt = &app.model.bt;
    let running = bt.conn.running_for(&d.address);
    let status = if running {
        match bt.task_kind {
            BtTaskKind::Pair => "Pairing…",
            BtTaskKind::Disconnect => "Disconnecting…",
            _ => "Connecting…",
        }
        .to_string()
    } else if d.connected {
        d.battery
            .map(|b| format!("Connected · {b}%"))
            .unwrap_or_else(|| "Connected".into())
    } else if d.paired {
        d.battery
            .map(|b| format!("Paired · {b}%"))
            .unwrap_or_else(|| "Paired".into())
    } else {
        "Nearby".to_string()
    };
    let name = if d.name.is_empty() {
        d.address.clone()
    } else {
        d.name.clone()
    };
    let ink = if d.connected {
        tk.success
    } else {
        tk.on_surface_variant
    };
    let mark = Mark::bluetooth(if d.connected {
        Bt::Connected
    } else {
        Bt::On
    });
    let leading = icons::inline(&app.fonts, mark, config::FONT_SIZE, ink);
    let title = crate::panels::elide(
        Family::Sans,
        &name,
        inner.saturating_sub(140),
        &app.fonts,
        theme::TYPE_BODY_MEDIUM,
    );
    super::dash_item(app, inner, 48, Some(leading), &title, &status, None, target)
}

fn scroll_hint(total: usize, scroll: usize, visible: usize, what: &str) -> Node {
    let shown = total.saturating_sub(scroll).min(visible);
    let more = total.saturating_sub(scroll + shown);
    let text = if more > 0 {
        format!("{more} more {what} · scroll")
    } else {
        format!("{} above · scroll", scroll)
    };
    hint(&text)
}

/// The expanded Bluetooth body (below the header row). `inner` is the body
/// width.
pub fn build(app: &AppState, inner: u32) -> Node {
    let tk = theme::t();
    let bt = &app.model.bt;
    let mut col = Column::new().gap(theme::SPACE_SM).align(Align::Stretch);

    // The split button carries the value; the body opens with the status.
    let paired = bt.devices.iter().filter(|d| d.paired).count();
    let status = if !bt.available {
        "Not available".to_string()
    } else if !bt.powered {
        "Off".to_string()
    } else if bt.scanning {
        format!("{paired} paired · scanning")
    } else {
        format!("{paired} paired")
    };
    col = col.child(hint(&status));

    if bt.available && bt.powered {
        let scan_label = if bt.scanning { "Stop scan" } else { "Scan" };
        let mut actions = Row::new().gap(theme::SPACE_SM).child(components::button(
            Button::Text,
            scan_label,
            Target::DashBtScan,
            app.panel_feedback(&Target::DashBtScan),
        ));
        if bt.scanning {
            // The bounded scan runs at most 20 s; its state line uses the
            // secondary role.
            actions = actions.child(
                TextNode::new("Scanning…")
                    .size(theme::TYPE_BODY_SMALL)
                    .tracking(theme::TRACK_BODY)
                    .family(Family::Sans)
                    .color(tk.on_surface_variant),
            );
        }
        col = col.child(actions);
    }

    if !bt.available {
        col = col.child(hint("No Bluetooth adapter"));
        return col.into();
    }
    if !bt.powered {
        col = col.child(hint("Bluetooth is off"));
        return col.into();
    }

    if bt.conn.phase == TaskPhase::Failed && !bt.conn.error.is_empty() {
        col = col.child(
            TextNode::new(crate::panels::elide(
                Family::Sans,
                &bt.conn.error,
                inner,
                &app.fonts,
                theme::TYPE_BODY_SMALL,
            ))
            .size(theme::TYPE_BODY_SMALL)
            .tracking(theme::TRACK_BODY)
            .family(Family::Sans)
            .color(tk.error),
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
        col = col.child(hint("No paired devices"));
    } else {
        col = col.child(sub_label("Paired"));
        for (i, d) in paired.into_iter().skip(pair_scroll).take(4) {
            col = col.child(device_row(app, inner, d, Target::DashBtPairedRow(i)));
        }
        if paired_total > 4 {
            col = col.child(scroll_hint(paired_total, pair_scroll, 4, "paired"));
        }
    }

    if !nearby.is_empty() {
        col = col.child(sub_label("Nearby"));
        for (i, d) in nearby.into_iter().skip(near_scroll).take(4) {
            col = col.child(device_row(app, inner, d, Target::DashBtNearbyRow(i)));
        }
        if nearby_total > 4 {
            col = col.child(scroll_hint(nearby_total, near_scroll, 4, "nearby"));
        }
    } else if bt.scanning {
        col = col.child(
            TextNode::new("Scanning for devices…")
                .size(theme::TYPE_BODY_SMALL)
                .tracking(theme::TRACK_BODY)
                .family(Family::Sans)
                .color(tk.on_surface_variant),
        );
    } else {
        col = col.child(hint("No devices found"));
    }
    col.into()
}
