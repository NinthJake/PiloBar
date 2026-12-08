//! The Wi-Fi section of the control dashboard.
//!
//! The service layer already polls `iwctl station ... get-networks` while the
//! dashboard is open; this file is only the list, the inline passphrase field,
//! the scan/disconnect actions and the connect state. Material 3: list items
//! with a trailing connect action, and a filled text field for the passphrase.

use crate::app::AppState;
use crate::config::{self, glyph};
use crate::model::{NetState, Target};
use crate::ui::components::{self, Button};
use crate::ui::render::font::Family;
use crate::ui::scene::style::Insets;
use crate::ui::scene::{Align, Column, Corners, Frame, Node, Row, TextNode};
use crate::ui::theme;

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

fn hint(text: &str) -> Node {
    let tk = theme::t();
    TextNode::new(text)
        .size(theme::TYPE_BODY_SMALL)
        .tracking(theme::TRACK_BODY)
        .family(Family::Sans)
        .color(tk.on_surface_variant)
        .into()
}

/// The expanded Wi-Fi body (below the header row). `inner` is the body width.
pub fn build(app: &AppState, inner: u32) -> Node {
    let tk = theme::t();
    let n = &app.model.net;
    let mut col = Column::new().gap(8).align(Align::Stretch);

    // The split button carries the value; the body opens with the status.
    let status = if !n.powered {
        "Off".to_string()
    } else if n.connected && n.wired {
        format!("{} · wired", n.iface)
    } else if n.connected {
        format!("{} · connected", n.ssid)
    } else if n.busy {
        "Scanning…".to_string()
    } else {
        "Disconnected".to_string()
    };
    col = col.child(hint(&status));

    let hov = |t: &Target| app.input.hover.as_ref() == Some(t);
    if n.powered {
        let mut actions = Row::new().gap(8).child(components::button(
            Button::Text,
            "Scan",
            Target::DashNetRefresh,
            hov(&Target::DashNetRefresh),
        ));
        if n.connected {
            actions = actions.child(components::button(
                Button::Text,
                "Disconnect",
                Target::DashNetDisconnect,
                hov(&Target::DashNetDisconnect),
            ));
        }
        col = col.child(actions);
    }

    if !n.powered {
        col = col.child(hint("Wi-Fi is off"));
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
                        .size(theme::TYPE_BODY_MEDIUM)
                        .family(Family::Mono)
                        .color(if empty {
                            tk.on_surface_variant
                        } else {
                            tk.on_surface
                        }),
                ),
            )
            .size(inner, 44)
            .insets(Insets::xh(12, 0))
            // M3 filled text field: rounded top corners, square bottom.
            .corners(Corners {
                tl: theme::SHAPE_XS,
                tr: theme::SHAPE_XS,
                bl: 0.0,
                br: 0.0,
            })
            .bg(tk.surface_container_highest)
            .border(1.0, tk.primary);
            col = col.child(
                Column::new()
                    .gap(6)
                    .align(Align::Stretch)
                    .child(
                        TextNode::new(format!("Password · {}", net.ssid))
                            .size(theme::TYPE_LABEL_SMALL)
                            .tracking(theme::TRACK_LABEL)
                            .family(Family::Sans)
                            .color(tk.on_surface_variant),
                    )
                    .child(field)
                    .child(hint("Enter connects · Esc cancels")),
            );
        }
    }

    // Connect progress / failure.
    if n.conn.phase == crate::model::TaskPhase::Running && !n.conn.target.is_empty() {
        col = col.child(
            TextNode::new(format!("Connecting to {}…", n.conn.target))
                .size(theme::TYPE_BODY_SMALL)
                .tracking(theme::TRACK_BODY)
                .family(Family::Sans)
                .color(tk.secondary),
        );
    } else if n.conn.phase == crate::model::TaskPhase::Failed && !n.conn.error.is_empty() {
        col = col.child(
            TextNode::new(crate::panels::elide(
                Family::Sans,
                &n.conn.error,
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

    let all: Vec<(usize, &crate::model::Net)> = n
        .networks
        .iter()
        .enumerate()
        .filter(|(_, net)| !net.ssid.is_empty())
        .collect();
    if all.is_empty() {
        col = col.child(hint(if n.busy {
            "Scanning…"
        } else {
            "No networks in range"
        }));
        return col.into();
    }
    let total = all.len();
    let scroll = app.model.dashboard.wifi_scroll.min(total.saturating_sub(5));
    for (i, net) in all.into_iter().skip(scroll).take(5) {
        let connecting = n.conn.running_for(&net.ssid);
        let status = if net.connected {
            format!("Connected · {}%", net.signal)
        } else if connecting {
            "Connecting…".to_string()
        } else if net.secured && !net.known {
            format!("Secured · {}%", net.signal)
        } else if net.signal > 0 {
            format!("{}%", net.signal)
        } else {
            String::new()
        };
        let leading: Node = TextNode::new(glyph::WIFI)
            .size(config::FONT_SIZE)
            .family(Family::Mono)
            .color(if net.connected {
                tk.primary
            } else {
                tk.on_surface_variant
            })
            .into();
        let trail: Node = if net.connected {
            TextNode::new(glyph::CHECK)
                .size(config::FONT_CAPTION)
                .family(Family::Mono)
                .color(tk.primary)
                .into()
        } else if net.secured && !net.known {
            // The lock opens the passphrase field.
            components::icon_button(app, glyph::LOCK, Target::DashWifiRow(i), false)
        } else {
            components::button(
                Button::Tonal,
                "Connect",
                Target::DashWifiRow(i),
                hov(&Target::DashWifiRow(i)),
            )
        };
        let title = crate::panels::elide(
            Family::Sans,
            &net.ssid,
            inner.saturating_sub(160),
            &app.fonts,
            theme::TYPE_BODY_MEDIUM,
        );
        col = col.child(super::dash_item(
            app,
            inner,
            48,
            Some(leading),
            &title,
            &status,
            Some(trail),
            Target::DashWifiRow(i),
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
        col = col.child(hint(&text));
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
