//! Network panel: backend status, Wi-Fi list, connect / radio / scan.

use crate::app::AppState;
use crate::config::{self, alpha, glyph, scheme};
use crate::model::Target;
use crate::panels::{header, row};
use crate::ui::render::font::Family;
use crate::ui::scene::{Align, Column, Frame, HAlign, Node, RectNode, Row, Stack, TextNode};

fn text_button(label: &str, target: Target, app: &AppState, active: bool) -> Node {
    let s = scheme();
    let hov = app.input.hover.as_ref() == Some(&target);
    let w = app
        .fonts
        .measure(Family::Sans, label, config::FONT_CAPTION, 0.0)
        + 14;
    Stack::new()
        .child(RectNode::new().size(w, 24).tag(target))
        .child(RectNode::new().size(w, 24).radius(6.0).bg(if active {
            alpha(s.teal, 0.2)
        } else if hov {
            alpha(s.steel, 0.22)
        } else {
            alpha(s.line, 0.55)
        }))
        .child(
            TextNode::new(label)
                .size(config::FONT_CAPTION)
                .family(Family::Sans)
                .color(if active || hov { s.teal } else { s.fg }),
        )
        .into()
}

pub fn build(app: &AppState, inner: u32) -> Node {
    let s = scheme();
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
        .gap(10)
        .child(
            Stack::new()
                .child(
                    RectNode::new()
                        .size(36, 36)
                        .radius(8.0)
                        .bg(alpha(s.line, 0.5)),
                )
                .child(
                    TextNode::new(if n.wired {
                        glyph::ETHERNET
                    } else {
                        glyph::WIFI
                    })
                    .size(config::FONT_TITLE)
                    .family(Family::Mono)
                    .color(if connected { s.teal } else { s.error }),
                ),
        )
        .child(
            Column::new()
                .gap(1)
                .child(
                    TextNode::new(title)
                        .size(config::FONT_HEAD)
                        .family(Family::Sans)
                        .color(if connected { s.fg } else { s.muted }),
                )
                .child(
                    TextNode::new(sub)
                        .size(config::FONT_MICRO)
                        .family(Family::Mono)
                        .color(s.muted),
                ),
        )
        .spacer()
        .child(
            TextNode::new(n.backend.name())
                .size(config::FONT_MICRO)
                .family(Family::Mono)
                .color(s.muted),
        );

    let mut actions = Row::new().gap(6).child(text_button(
        if n.powered { "Radio on" } else { "Radio off" },
        Target::NetRadio,
        app,
        n.powered,
    ));
    if connected {
        actions = actions.child(text_button("Disconnect", Target::NetDisconnect, app, false));
    }
    actions = actions.child(text_button("Scan", Target::NetRefresh, app, false));

    let mut col = Column::new()
        .gap(10)
        .align(Align::Stretch)
        .child(header("Network"))
        .child(status)
        .child(actions);

    if let Some(sel) = app.model.net_sel {
        if let Some(net) = n.networks.get(sel) {
            let masked: String = "•".repeat(app.model.net_pass.chars().count().min(24));
            let field = Frame::new(
                Row::new().gap(6).child(
                    TextNode::new(if masked.is_empty() {
                        "type the passphrase…".to_string()
                    } else {
                        masked
                    })
                    .size(config::FONT_SMALL)
                    .family(Family::Mono)
                    .color(if app.model.net_pass.is_empty() {
                        s.muted
                    } else {
                        s.fg
                    }),
                ),
            )
            .size(inner, 30)
            .radius(6.0)
            .bg(alpha(s.line, 0.55));
            col = col.child(
                Column::new()
                    .gap(4)
                    .align(Align::Stretch)
                    .child(header(&format!("Password · {}", net.ssid)))
                    .child(field)
                    .child(
                        TextNode::new("Enter connects · Esc closes")
                            .size(config::FONT_MICRO)
                            .family(Family::Sans)
                            .color(s.muted),
                    ),
            );
        }
    }

    col = col.child(header("Wi-Fi"));
    if n.networks.is_empty() {
        col = col.child(
            TextNode::new(if n.busy {
                "Scanning…"
            } else {
                "No networks in range"
            })
            .size(config::FONT_SMALL)
            .color(s.muted),
        );
    } else {
        for (i, net) in n.networks.iter().take(8).enumerate() {
            let selected = net.connected;
            let hov = app.input.hover.as_ref() == Some(&Target::NetSsid(i));
            let color = if selected {
                s.teal
            } else if hov {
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
                    .color(if selected { s.teal } else { s.muted }),
                )
                .child(
                    TextNode::new(crate::panels::elide(
                        Family::Sans,
                        &net.ssid,
                        inner.saturating_sub(110),
                        &app.fonts,
                        config::FONT_SMALL,
                    ))
                    .size(config::FONT_SMALL)
                        .family(Family::Sans)
                        .color(color),
                )
                .spacer()
                .child(
                    TextNode::new(if net.connected {
                        "connected".to_string()
                    } else if net.signal > 0 {
                        format!("{}%", net.signal)
                    } else {
                        String::new()
                    })
                    .size(config::FONT_MICRO)
                    .family(Family::Mono)
                    .color(if selected {
                        s.teal
                    } else {
                        s.muted
                    })
                    .width(64)
                    .halign(HAlign::Right),
                );
            col = col.child(row(
                content,
                inner,
                30,
                selected || app.model.net_sel == Some(i),
                Some(Target::NetSsid(i)),
                app,
            ));
        }
    }

    // Bluetooth lives here too: the bar's network pip shows its state.
    col = col.child(header("Bluetooth"));
    let bt = &app.model.bt;
    if !bt.available {
        col = col.child(
            TextNode::new("No Bluetooth adapter")
                .size(config::FONT_SMALL)
                .color(s.muted),
        );
    } else {
        let row_head = Row::new()
            .gap(8)
            .child(
                TextNode::new(glyph::BLUETOOTH)
                    .size(config::FONT_SIZE)
                    .family(Family::Mono)
                    .color(if bt.powered { s.teal } else { s.muted }),
            )
            .child(
                TextNode::new(if bt.adapter.is_empty() {
                    "Bluetooth".to_string()
                } else {
                    bt.adapter.clone()
                })
                .size(config::FONT_SMALL)
                .family(Family::Sans)
                .color(if bt.powered { s.fg } else { s.muted }),
            )
            .spacer()
            .child(text_button(
                if bt.powered { "On" } else { "Off" },
                Target::BtRadio,
                app,
                bt.powered,
            ));
        col = col.child(row_head);
        if bt.powered {
            if bt.devices.is_empty() {
                col = col.child(
                    TextNode::new("No paired devices")
                        .size(config::FONT_MICRO)
                        .family(Family::Sans)
                        .color(s.muted),
                );
            }
            for (i, d) in bt.devices.iter().take(5).enumerate() {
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
                            &d.name,
                            inner.saturating_sub(120),
                            &app.fonts,
                            config::FONT_SMALL,
                        ))
                        .size(config::FONT_SMALL)
                            .family(Family::Sans)
                            .color(if d.connected { s.teal } else { s.fg }),
                    )
                    .spacer()
                    .child(
                        TextNode::new(if d.connected { "connected" } else { "paired" })
                            .size(config::FONT_MICRO)
                            .family(Family::Mono)
                            .color(if d.connected {
                                s.teal
                            } else {
                                s.muted
                            })
                            .width(72)
                            .halign(HAlign::Right),
                    );
                col = col.child(row(
                    content,
                    inner,
                    30,
                    d.connected,
                    Some(Target::BtDevice(i)),
                    app,
                ));
            }
        }
    }

    let hint = if n.powered {
        "Click a network to connect · secured new networks ask for a passphrase"
    } else {
        "Wi-Fi is off"
    };
    col = col.child(
        TextNode::new(crate::panels::wrap(
            hint,
            inner,
            3,
            &app.fonts,
            config::FONT_MICRO,
        ))
        .size(config::FONT_MICRO)
        .family(Family::Sans)
        .color(s.muted),
    );
    col.into()
}
