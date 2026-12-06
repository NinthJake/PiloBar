//! The Wi-Fi section of the control dashboard.
//!
//! The service layer already polls `iwctl station ... get-networks` while the
//! dashboard is open; this file is only the list, the inline passphrase field,
//! the radio/scan/disconnect actions and the connect state.

use crate::app::AppState;
use crate::config::{self, alpha, glyph, scheme};
use crate::model::{NetState, Target};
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

/// What tapping a network row does. A secured network BlueZ does not know
/// opens the passphrase field; known/open ones connect straight away.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WifiTap {
    Connect,
    Password,
    AlreadyConnected,
}

pub fn tap_action(net: &crate::model::Net) -> WifiTap {
    if net.connected {
        WifiTap::AlreadyConnected
    } else if net.secured && !net.known {
        WifiTap::Password
    } else {
        WifiTap::Connect
    }
}

fn masked(pass: &str) -> String {
    if pass.is_empty() {
        "type the passphrase…".into()
    } else {
        "•".repeat(pass.chars().count().min(32))
    }
}

/// The expanded Wi-Fi body (below the header row).
pub fn build(app: &AppState, inner: u32) -> Node {
    let s = scheme();
    let n = &app.model.net;
    let mut col = Column::new().gap(8).align(Align::Stretch);

    let mut actions = Row::new().gap(6);
    actions = actions.child(pill(
        if n.powered { "Radio on" } else { "Radio off" },
        Target::DashWifiRadio,
        app,
        n.powered,
    ));
    if n.powered {
        actions = actions
            .child(pill("Scan", Target::DashNetRefresh, app, false))
            .child(pill("Disconnect", Target::DashNetDisconnect, app, false));
    }
    col = col.child(actions);

    if !n.powered {
        col = col.child(
            TextNode::new("Wi-Fi is off")
                .size(config::FONT_SMALL)
                .family(Family::Sans)
                .color(s.muted),
        );
        return col.into();
    }

    // Passphrase field for a new/unknown secured network. The target is the
    // SSID, so a scan reordering the list cannot retarget the field.
    if let Some(ssid) = app.model.dashboard.wifi_edit.as_ref() {
        if let Some(net) = n.networks.iter().find(|x| &x.ssid == ssid) {
            let empty = app.model.dashboard.wifi_pass.is_empty();
            let field = Frame::new(
                Row::new().gap(6).child(
                    TextNode::new(masked(&app.model.dashboard.wifi_pass))
                        .size(config::FONT_SMALL)
                        .family(Family::Mono)
                        .color(if empty { s.muted } else { s.fg }),
                ),
            )
            .size(inner, 30)
            .radius(6.0)
            .bg(alpha(s.line, 0.55))
            .border(1.0, alpha(s.teal, 0.55));
            col = col.child(
                Column::new()
                    .gap(4)
                    .align(Align::Stretch)
                    .child(crate::panels::header(&format!("Password · {}", net.ssid)))
                    .child(field)
                    .child(
                        TextNode::new("Enter connects · Esc cancels")
                            .size(config::FONT_MICRO)
                            .family(Family::Sans)
                            .color(s.muted),
                    ),
            );
        }
    }

    // Connect progress / failure.
    if n.conn.phase == crate::model::TaskPhase::Running && !n.conn.target.is_empty() {
        col = col.child(
            TextNode::new(format!("Connecting to {}…", n.conn.target))
                .size(config::FONT_MICRO)
                .family(Family::Sans)
                .color(s.teal),
        );
    } else if n.conn.phase == crate::model::TaskPhase::Failed && !n.conn.error.is_empty() {
        col = col.child(
            TextNode::new(crate::panels::elide(
                Family::Sans,
                &n.conn.error,
                inner,
                &app.fonts,
                config::FONT_MICRO,
            ))
            .size(config::FONT_MICRO)
            .family(Family::Sans)
            .color(s.error),
        );
    }

    if n.networks.is_empty() {
        let text = if n.busy {
            "Scanning…"
        } else {
            "No networks in range"
        };
        col = col.child(
            TextNode::new(text)
                .size(config::FONT_SMALL)
                .family(Family::Sans)
                .color(s.muted),
        );
        return col.into();
    }

    let all: Vec<(usize, &crate::model::Net)> = n
        .networks
        .iter()
        .enumerate()
        .filter(|(_, net)| !net.ssid.is_empty())
        .collect();
    let total = all.len();
    let scroll = app.model.dashboard.wifi_scroll.min(total.saturating_sub(5));
    for (i, net) in all.into_iter().skip(scroll).take(5) {
        let connecting = n.conn.running_for(&net.ssid);
        let status = if net.connected {
            "connected".to_string()
        } else if connecting {
            "connecting…".to_string()
        } else if net.signal > 0 {
            format!("{}%", net.signal)
        } else {
            String::new()
        };
        let color = if net.connected {
            s.teal
        } else if connecting {
            s.teal
        } else {
            s.fg
        };
        let content = Row::new()
            .gap(8)
            .child(
                TextNode::new(if net.secured {
                    glyph::LOCK
                } else {
                    glyph::WIFI
                })
                .size(config::FONT_CAPTION)
                .family(Family::Mono)
                .color(if net.connected { s.teal } else { s.muted }),
            )
            .child(
                TextNode::new(crate::panels::elide(
                    Family::Sans,
                    &net.ssid,
                    inner.saturating_sub(120),
                    &app.fonts,
                    config::FONT_SMALL,
                ))
                .size(config::FONT_SMALL)
                .family(Family::Sans)
                .color(color),
            )
            .spacer()
            .child(
                TextNode::new(status)
                    .size(config::FONT_MICRO)
                    .family(Family::Mono)
                    .color(if net.connected || connecting {
                        s.teal
                    } else {
                        s.muted
                    })
                    .width(86)
                    .halign(HAlign::Right),
            );
        col = col.child(crate::panels::row(
            content,
            inner,
            32,
            net.connected,
            Some(Target::DashWifiRow(i)),
            app,
        ));
    }

    if total > 5 {
        let shown = total.saturating_sub(scroll).min(5);
        let more = total.saturating_sub(scroll + shown);
        let text = if scroll > 0 && more > 0 {
            format!("{more} more below · scroll the list")
        } else if more > 0 {
            format!("{more} more · scroll the list")
        } else {
            format!("{} above · scroll the list", scroll)
        };
        col = col.child(
            TextNode::new(text)
                .size(config::FONT_MICRO)
                .family(Family::Sans)
                .color(s.muted),
        );
    }

    // Radio-off hint at the bottom keeps the list's meaning clear.
    if !n.powered {
        col = col.child(
            TextNode::new("Turn the radio on to connect")
                .size(config::FONT_MICRO)
                .family(Family::Sans)
                .color(s.muted),
        );
    }
    col.into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Net;

    fn net(secured: bool, known: bool, connected: bool) -> Net {
        Net {
            ssid: "test".into(),
            signal: 50,
            secured,
            known,
            connected,
        }
    }

    #[test]
    fn a_new_secured_network_asks_for_a_password_first() {
        assert_eq!(tap_action(&net(true, false, false)), WifiTap::Password);
        assert_eq!(tap_action(&net(true, true, false)), WifiTap::Connect);
        assert_eq!(tap_action(&net(false, false, false)), WifiTap::Connect);
        assert_eq!(
            tap_action(&net(true, true, true)),
            WifiTap::AlreadyConnected
        );
    }
}

/// A tiny, testable summary used by the header row.
pub fn summary(n: &NetState) -> String {
    if !n.powered {
        "Off".into()
    } else if n.connected && !n.wired && !n.ssid.is_empty() {
        format!("{} · {}%", n.ssid, n.signal)
    } else if n.connected && n.wired {
        "Wired".into()
    } else {
        "Disconnected".into()
    }
}
