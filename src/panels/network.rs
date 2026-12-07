//! Network panel: backend status, Wi-Fi list, connect / radio / scan.
//! The legacy popup next to the dashboard; the same M3 roles and list items.

use crate::app::AppState;
use crate::config::{self, glyph};
use crate::model::Target;
use crate::panels::header;
use crate::ui::components::{self, Button};
use crate::ui::render::font::Family;
use crate::ui::scene::style::Insets;
use crate::ui::scene::{Align, Column, Corners, Frame, Node, Row, TextNode};
use crate::ui::theme;

pub fn build(app: &AppState, inner: u32) -> Node {
    let tk = theme::t();
    let n = &app.model.net;
    let connected = n.connected;
    let title = if n.wired && connected {
        "Wired".to_string()
    } else if connected && !n.ssid.is_empty() {
        n.ssid.clone()
    } else if connected {
        n.detail.clone()
    } else {
        "Disconnected".into()
    };
    let sub = if n.busy {
        "working…".to_string()
    } else if connected {
        if n.wired {
            n.iface.clone()
        } else {
            format!("{} · {}%", n.iface, n.signal)
        }
    } else {
        n.detail.clone()
    };

    let status = Row::new()
        .gap(12)
        .child(
            Frame::new(
                TextNode::new(if n.wired {
                    glyph::ETHERNET
                } else {
                    glyph::WIFI
                })
                .size(config::FONT_TITLE)
                .family(Family::Mono)
                .color(tk.on_primary_container),
            )
            .size(40, 40)
            .radius(theme::SHAPE_FULL)
            .bg(tk.primary_container),
        )
        .child(
            Column::new()
                .gap(1)
                .child(
                    TextNode::new(title)
                        .size(theme::TYPE_TITLE_MEDIUM)
                        .tracking(theme::TRACK_TITLE)
                        .family(Family::Sans)
                        .color(tk.on_surface),
                )
                .child(
                    TextNode::new(sub)
                        .size(theme::TYPE_LABEL_SMALL)
                        .family(Family::Mono)
                        .color(tk.on_surface_variant),
                ),
        )
        .spacer()
        .child(
            TextNode::new(n.backend.name())
                .size(theme::TYPE_LABEL_SMALL)
                .family(Family::Mono)
                .color(tk.on_surface_variant),
        );

    let hov = |t: &Target| app.input.hover.as_ref() == Some(t);
    let mut actions = Row::new()
        .gap(10)
        .child(components::switch_(
            n.powered,
            if n.powered { 1.0 } else { 0.0 },
            Target::NetRadio,
        ))
        .child(components::button(
            Button::Text,
            "Scan",
            Target::NetRefresh,
            hov(&Target::NetRefresh),
        ));
    if connected {
        actions = actions.child(components::button(
            Button::Text,
            "Disconnect",
            Target::NetDisconnect,
            hov(&Target::NetDisconnect),
        ));
    }

    let mut col = Column::new()
        .gap(12)
        .align(Align::Stretch)
        .child(header("Network"))
        .child(status)
        .child(actions);

    if let Some(sel) = app.model.net_sel {
        if let Some(net) = n.networks.get(sel) {
            let masked: String = "•".repeat(app.model.net_pass.chars().count().min(24));
            let empty = app.model.net_pass.is_empty();
            let field = Frame::new(
                Row::new().gap(6).child(
                    TextNode::new(if masked.is_empty() {
                        "type the passphrase…".to_string()
                    } else {
                        masked
                    })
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
                    .child(
                        TextNode::new("Enter connects · Esc closes")
                            .size(theme::TYPE_BODY_SMALL)
                            .tracking(theme::TRACK_BODY)
                            .family(Family::Sans)
                            .color(tk.on_surface_variant),
                    ),
            );
        }
    }

    col = col.child(sub_label("Wi-Fi"));
    if n.networks.is_empty() {
        col = col.child(hint(if n.busy {
            "Scanning…"
        } else {
            "No networks in range"
        }));
    } else {
        for (i, net) in n.networks.iter().take(8).enumerate() {
            let status = if net.connected {
                "Connected".to_string()
            } else if net.signal > 0 {
                format!("{}%", net.signal)
            } else {
                String::new()
            };
            let leading: Node = TextNode::new(if net.secured {
                glyph::LOCK
            } else {
                glyph::WIFI
            })
            .size(config::FONT_SIZE)
            .family(Family::Mono)
            .color(if net.connected {
                tk.primary
            } else {
                tk.on_surface_variant
            })
            .into();
            let title = crate::panels::elide(
                Family::Sans,
                &net.ssid,
                inner.saturating_sub(140),
                &app.fonts,
                theme::TYPE_BODY_MEDIUM,
            );
            col = col.child(components::list_item(
                app,
                inner,
                Some(leading),
                &title,
                &status,
                None,
                Target::NetSsid(i),
            ));
        }
    }

    // Bluetooth lives here too: the bar's network pip shows its state.
    col = col.child(sub_label("Bluetooth"));
    let bt = &app.model.bt;
    if !bt.available {
        col = col.child(hint("No Bluetooth adapter"));
    } else {
        let head = Row::new()
            .gap(12)
            .child(
                TextNode::new(glyph::BLUETOOTH)
                    .size(config::FONT_SIZE)
                    .family(Family::Mono)
                    .color(if bt.powered {
                        tk.primary
                    } else {
                        tk.on_surface_variant
                    }),
            )
            .child(
                TextNode::new(if bt.adapter.is_empty() {
                    "Bluetooth".to_string()
                } else {
                    bt.adapter.clone()
                })
                .size(theme::TYPE_BODY_MEDIUM)
                .tracking(theme::TRACK_BODY)
                .family(Family::Sans)
                .color(tk.on_surface),
            )
            .spacer()
            .child(components::switch_(
                bt.powered,
                if bt.powered { 1.0 } else { 0.0 },
                Target::BtRadio,
            ));
        col = col.child(Frame::new(head).insets(Insets::xh(16, 0)).size(inner, 52));
        if bt.powered {
            if bt.devices.is_empty() {
                col = col.child(hint("No paired devices"));
            }
            for (i, d) in bt.devices.iter().take(5).enumerate() {
                let leading: Node = TextNode::new(glyph::BLUETOOTH)
                    .size(config::FONT_SIZE)
                    .family(Family::Mono)
                    .color(if d.connected {
                        tk.primary
                    } else {
                        tk.on_surface_variant
                    })
                    .into();
                let title = crate::panels::elide(
                    Family::Sans,
                    &d.name,
                    inner.saturating_sub(150),
                    &app.fonts,
                    theme::TYPE_BODY_MEDIUM,
                );
                col = col.child(components::list_item(
                    app,
                    inner,
                    Some(leading),
                    &title,
                    if d.connected { "Connected" } else { "Paired" },
                    None,
                    Target::BtDevice(i),
                ));
            }
        }
    }

    let hint_text = if n.powered {
        "Click a network to connect · secured new networks ask for a passphrase"
    } else {
        "Wi-Fi is off"
    };
    col = col.child(hint(&crate::panels::wrap(
        hint_text,
        inner,
        3,
        &app.fonts,
        theme::TYPE_BODY_SMALL,
    )));
    col.into()
}

fn sub_label(text: &str) -> Node {
    TextNode::new(text)
        .size(theme::TYPE_LABEL_SMALL)
        .tracking(theme::TRACK_LABEL)
        .family(Family::Sans)
        .color(theme::t().on_surface_variant)
        .into()
}

fn hint(text: &str) -> Node {
    TextNode::new(text)
        .size(theme::TYPE_BODY_SMALL)
        .tracking(theme::TRACK_BODY)
        .family(Family::Sans)
        .color(theme::t().on_surface_variant)
        .into()
}
