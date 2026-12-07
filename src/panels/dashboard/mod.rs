//! The control dashboard: a right-edge sidebar with Wi-Fi/Bluetooth status,
//! volume, microphone, monitor brightness and the notification history.
//!
//! It is built on its own layer surface (`Kind::Dashboard`), not the shared
//! panel overlay: the sidebar is the same width every frame, its content
//! slides in from the right, and its exclusive zone steps with the slide so
//! Hyprland pushes tiled windows instead of them snapping at the end.

pub mod bt;
pub mod wifi;

use crate::app::surface::Hit;
use crate::app::AppState;
use crate::config::{self, alpha, glyph, scheme, PANEL_RADIUS};
use crate::model::{NotifHistory, Target};
use crate::ui::render::fb::Rect;
use crate::ui::render::font::Family;
use crate::ui::scene::{
    self, Align, Column, Corners, Frame, ImageNode, Item, Node, RectNode, Row, Stack, TextNode,
};

const PAD: u32 = 16;
const GAP: u32 = 10;
/// One notification row: app+time, summary, two body lines and padding.
const NOTIF_ROW_H: u32 = 80;
const NOTIF_GAP: u32 = 6;
pub const MAX_NOTIF_ROWS: usize = 9;

fn history_height(rows: usize) -> u32 {
    rows as u32 * NOTIF_ROW_H + NOTIF_GAP * rows.saturating_sub(1) as u32
}

pub struct DashboardScene {
    pub items: Vec<Item>,
    pub hits: Vec<Hit>,
    pub input: Vec<[i32; 4]>,
}

pub fn build(app: &AppState, out_idx: usize) -> Option<DashboardScene> {
    let out = app.outs.get(out_idx)?;
    let (w, h) = out.dashboard.conf?;
    if w == 0 || h == 0 {
        return None;
    }
    let inner = w.saturating_sub(PAD * 2);
    let s = scheme();
    let ctx = scene::Ctx { fonts: &app.fonts };

    // Which headers are expanded.
    let wifi_open = app.model.dashboard.wifi_open;
    let bt_open = app.model.dashboard.bt_open;

    let mut fixed = Column::new().gap(GAP).align(Align::Stretch);
    fixed = fixed.child(head_row(app, inner));
    fixed = fixed.child(section_header(
        app,
        inner,
        "Wi-Fi",
        wifi_status(app),
        wifi_open,
        Target::DashWifi,
    ));
    if wifi_open {
        fixed = fixed.child(wifi::build(app, inner));
    }
    fixed = fixed.child(section_header(
        app,
        inner,
        "Bluetooth",
        bt_status(app),
        bt_open,
        Target::DashBt,
    ));
    if bt_open {
        fixed = fixed.child(bt::build(app, inner));
    }
    fixed = fixed
        .child(volume_row(app, inner))
        .child(mic_row(app, inner))
        .child(brightness_section(app, inner))
        .child(notif_header(app));

    let fixed: Node = fixed.into();
    let fixed_h = fixed.measure(&ctx).h;
    let top = PAD + fixed_h + GAP;
    let available = h.saturating_sub(top + PAD);
    let rows =
        (((available + NOTIF_GAP) / (NOTIF_ROW_H + NOTIF_GAP)) as usize).clamp(1, MAX_NOTIF_ROWS);
    let list_h = history_height(rows);
    app.model.dashboard.history_rows.set(rows);

    let card: Node = Frame::new(fixed)
        .size(w, h)
        .pad(PAD)
        .corners(Corners {
            tl: PANEL_RADIUS,
            bl: PANEL_RADIUS,
            tr: 0.0,
            br: 0.0,
        })
        .bg(alpha(s.bg, 0.97))
        .border(1.0, alpha(s.line, 0.9))
        .tag(Target::PanelBody)
        .into();
    let mut items = scene::layout(&card, Rect::new(0, 0, w, h), &app.fonts);

    let list = history_list(app, inner, rows);
    let mut hist_items = scene::layout(&list, Rect::new(PAD, top, inner, list_h), &app.fonts);
    items.append(&mut hist_items);
    // The history viewport is the wheel target; a transparent rect on top of
    // the rows keeps every entry inside it hoverable. The per-row hits and
    // their clear buttons are ranked after it below, because hit_at takes the
    // last match.
    items.push(Item::Rect {
        rect: Rect::new(PAD, top, inner, list_h),
        style: Default::default(),
        tag: Some(Target::DashHistory),
    });

    // Slide: content enters from the right edge while the surface keeps its
    // width (so no buffer reallocation and no Configure per frame).
    let t = app.panel_t.value().clamp(0.0, 1.0);
    let x_off = ((1.0 - t) * w as f32).round() as u32;
    if x_off > 0 {
        scene::translate_items(&mut items, x_off, 0);
    }

    let mut hits = Vec::new();
    for it in &items {
        if let Some((rect, target)) = hit_of(it) {
            hits.push(Hit {
                rect,
                target: target.clone(),
            });
        }
    }
    // The transparent viewport sits above the rows in `items`, so it would
    // otherwise swallow every hit inside the list: a row and its × have to
    // come after it. sort_by_key is stable, so the drawing order of the rest
    // is untouched.
    hits.sort_by_key(|h| match &h.target {
        Target::DashHistoryRow(_) => 1,
        Target::DashClearOne(_) => 2,
        _ => 0,
    });
    let visible_w = w.saturating_sub(x_off);
    let input = if visible_w == 0 {
        Vec::new()
    } else {
        vec![[x_off as i32, 0, visible_w as i32, h as i32]]
    };
    Some(DashboardScene { items, hits, input })
}

fn header(text: &str) -> Node {
    crate::panels::header(text)
}

fn head_row(app: &AppState, _inner: u32) -> Node {
    let mut row = Row::new().gap(8).child(header("Control"));
    row = row.spacer().child(crate::panels::icon_button(
        glyph::CLOSE,
        Target::ClosePanel,
        false,
        app,
    ));
    row.into()
}

/// The Notifications header: the count and "Clear all" (only while there is
/// something to clear).
fn notif_header(app: &AppState) -> Node {
    let s = scheme();
    let n = app.model.dashboard.history.len();
    let mut row = Row::new().gap(8).child(header("Notifications"));
    if n > 0 {
        row = row
            .spacer()
            .child(
                TextNode::new(format!("{n} notification{}", if n == 1 { "" } else { "s" }))
                    .size(config::FONT_MICRO)
                    .family(Family::Mono)
                    .color(s.muted),
            )
            .child(clear_all_button(app));
    }
    row.into()
}

/// A small text button; the history is a convenience copy, so clearing needs
/// no confirmation dialog.
fn clear_all_button(app: &AppState) -> Node {
    let s = scheme();
    let hov = app.input.hover.as_ref() == Some(&Target::DashClearAll);
    Frame::new(
        TextNode::new("Clear all")
            .size(config::FONT_MICRO)
            .family(Family::Sans)
            .color(if hov { s.error } else { s.muted }),
    )
    .insets(crate::ui::scene::style::Insets::xh(8, 2))
    .radius(6.0)
    .bg(if hov {
        alpha(s.error, 0.16)
    } else {
        [0, 0, 0, 0]
    })
    .tag(Target::DashClearAll)
    .into()
}

fn status_text(text: String, color: config::Rgba) -> Node {
    TextNode::new(text)
        .size(config::FONT_MICRO)
        .family(Family::Sans)
        .color(color)
        .into()
}

fn section_header(
    app: &AppState,
    inner: u32,
    label: &str,
    status: String,
    open: bool,
    target: Target,
) -> Node {
    let s = scheme();
    let chev = if open {
        glyph::CHEVRON_UP
    } else {
        glyph::CHEVRON_DOWN
    };
    let content = Row::new()
        .gap(8)
        .child(header(label))
        .spacer()
        .child(status_text(status, s.muted))
        .child(
            TextNode::new(chev)
                .size(config::FONT_CAPTION)
                .family(Family::Mono)
                .color(s.muted),
        );
    crate::panels::row(content, inner, 34, false, Some(target), app)
}

fn wifi_status(app: &AppState) -> String {
    let n = &app.model.net;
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

fn bt_status(app: &AppState) -> String {
    let bt = &app.model.bt;
    if !bt.available {
        "Not available".into()
    } else if !bt.powered {
        "Off".into()
    } else {
        let connected = bt.devices.iter().filter(|d| d.connected).count();
        format!("On · {connected} connected")
    }
}

/// A slider row: mute button, track, percentage. `drag` is the slider target.
fn slider_row(
    app: &AppState,
    inner: u32,
    icon: &str,
    muted: bool,
    value: f32,
    drag: Target,
    mute: Option<Target>,
    enabled: bool,
) -> Node {
    let s = scheme();
    let pct = (value * 100.0).round().clamp(0.0, 100.0) as u32;
    let slider_w = inner.saturating_sub(92);
    let fill_w = (slider_w as f32 * value.clamp(0.0, 1.0)).round() as u32;
    let color = if !enabled {
        s.muted
    } else if muted {
        s.muted
    } else {
        s.teal
    };
    let track = Frame::new(
        crate::ui::scene::Place::new(RectNode::new().size(fill_w, 6).radius(3.0).bg(color))
            .at(0, 0),
    )
    .size(slider_w, 8)
    .radius(3.0)
    .bg(alpha(s.line, 0.9));
    let track = if enabled { track.tag(drag) } else { track };
    let mut row = Row::new().gap(10);
    if let Some(mute) = mute {
        row = row.child(crate::panels::icon_button(icon, mute, muted, app));
    } else {
        row = row.child(
            TextNode::new(icon)
                .size(config::FONT_CAPTION)
                .family(Family::Mono)
                .color(if muted { s.muted } else { s.teal })
                .width(26),
        );
    }
    row = row.child(track).child(
        TextNode::new(format!("{pct}%"))
            .size(config::FONT_SMALL)
            .family(Family::Mono)
            .color(if enabled { s.fg } else { s.muted }),
    );
    row.into()
}

fn volume_row(app: &AppState, inner: u32) -> Node {
    let a = &app.model.audio;
    let icon = if a.muted || a.volume <= 0.001 {
        glyph::VOLUME_MUTE
    } else {
        glyph::VOLUME
    };
    Column::new()
        .gap(6)
        .child(header("Volume"))
        .child(slider_row(
            app,
            inner,
            icon,
            a.muted,
            a.volume,
            Target::VolSlider,
            Some(Target::VolMute),
            true,
        ))
        .into()
}

fn mic_row(app: &AppState, inner: u32) -> Node {
    let a = &app.model.audio;
    if !a.mic_available {
        return Column::new()
            .gap(6)
            .child(header("Microphone"))
            .child(status_text(
                "No microphone (PipeWire/pactl)".into(),
                scheme().muted,
            ))
            .into();
    }
    Column::new()
        .gap(6)
        .child(header("Microphone"))
        .child(slider_row(
            app,
            inner,
            if a.mic_muted {
                glyph::VOLUME_MUTE
            } else {
                glyph::MIC
            },
            a.mic_muted,
            a.mic_volume,
            Target::MicSlider,
            Some(Target::MicMute),
            true,
        ))
        .into()
}

fn brightness_section(app: &AppState, inner: u32) -> Node {
    let s = scheme();
    let b = &app.model.brightness;
    let mut col = Column::new().gap(6).child(header("Brightness"));
    if !b.available {
        let hint = if b.hint.is_empty() {
            "Brightness control is not available".to_string()
        } else {
            b.hint.clone()
        };
        col = col.child(status_text(
            crate::panels::elide(Family::Sans, &hint, inner, &app.fonts, config::FONT_MICRO),
            s.muted,
        ));
        return col.into();
    }
    let label = if b.connector.is_empty() {
        "Brightness".to_string()
    } else {
        b.connector.clone()
    };
    col = col.child(
        Row::new()
            .gap(6)
            .child(
                TextNode::new(crate::panels::elide(
                    Family::Mono,
                    &label,
                    inner.saturating_sub(60),
                    &app.fonts,
                    config::FONT_MICRO,
                ))
                .size(config::FONT_MICRO)
                .family(Family::Mono)
                .color(s.muted),
            )
            .spacer(),
    );
    col.child(slider_row(
        app,
        inner,
        glyph::MONITOR,
        false,
        b.percent as f32 / 100.0,
        Target::DashBright,
        None,
        true,
    ))
    .into()
}

fn history_list(app: &AppState, inner: u32, rows: usize) -> Node {
    let s = scheme();
    let hist = &app.model.dashboard.history;
    let start = app
        .model
        .dashboard
        .history_scroll
        .min(hist.len().saturating_sub(rows));
    let now = crate::history::now_secs();
    let mut col = Column::new().gap(NOTIF_GAP);
    if hist.is_empty() {
        return Column::new()
            .child(status_text("No notifications yet".into(), s.muted))
            .into();
    }
    for (idx, h) in hist.iter().enumerate().skip(start).take(rows) {
        col = col.child(history_row(app, inner, h, now, idx));
    }
    col.into()
}

fn history_row(app: &AppState, inner: u32, h: &NotifHistory, now: u64, index: usize) -> Node {
    let s = scheme();
    // The clear button keeps its own column so the row does not reflow when
    // it appears: icon (26) + three gaps (8) + button (24), plus the frame's
    // 6 px padding on both sides and a little slack.
    let text_w = inner.saturating_sub(88);
    let hovered = match app.input.hover.as_ref() {
        Some(Target::DashHistoryRow(i)) | Some(Target::DashClearOne(i)) => *i == index,
        _ => false,
    };
    let icon = if h.icon.is_empty() {
        None
    } else {
        app.icons.get(&h.icon, 26)
    };
    let mut left = Row::new().gap(8);
    match icon {
        Some(px) => left = left.child(ImageNode::new(px).size(26).radius(5.0)),
        None => {
            left = left.child(
                Frame::new(
                    TextNode::new(glyph::NOTIFICATIONS)
                        .size(config::FONT_CAPTION)
                        .family(Family::Mono)
                        .color(s.teal)
                        .halign(scene::HAlign::Center),
                )
                .size(26, 26)
                .radius(5.0)
                .bg(alpha(s.steel, 0.18)),
            );
        }
    }
    let app_name = if h.app.is_empty() {
        "Notification".to_string()
    } else {
        h.app.clone()
    };
    let summary = if h.summary.is_empty() {
        h.body.clone()
    } else {
        h.summary.clone()
    };
    let mut column = Column::new().gap(2).child(
        Row::new()
            .gap(6)
            .child(
                TextNode::new(crate::panels::elide(
                    Family::Sans,
                    &app_name,
                    text_w.saturating_sub(60),
                    &app.fonts,
                    config::FONT_MICRO,
                ))
                .size(config::FONT_MICRO)
                .family(Family::Sans)
                .color(s.muted),
            )
            .spacer()
            .child(
                TextNode::new(crate::history::relative_time(now, h.at))
                    .size(config::FONT_MICRO)
                    .family(Family::Mono)
                    .color(s.muted),
            ),
    );
    column = column.child(
        TextNode::new(crate::panels::elide(
            Family::Sans,
            &summary,
            text_w,
            &app.fonts,
            config::FONT_SMALL,
        ))
        .size(config::FONT_SMALL)
        .family(Family::Sans)
        .color(if h.urgency >= 2 { s.error } else { s.fg }),
    );
    if !h.body.is_empty() && h.body != summary {
        column = column.child(
            TextNode::new(crate::panels::wrap(
                &h.body,
                text_w,
                2,
                &app.fonts,
                config::FONT_MICRO,
            ))
            .size(config::FONT_MICRO)
            .family(Family::Sans)
            .color(s.muted),
        );
    }
    left = left
        .child(column)
        .spacer()
        .child(clear_button(app, index, hovered));
    Frame::new(left)
        .size(inner, NOTIF_ROW_H)
        .pad(6)
        .radius(6.0)
        .bg(if hovered {
            alpha(s.line, 0.28)
        } else {
            alpha(s.line, 0.18)
        })
        .tag(Target::DashHistoryRow(index))
        .into()
}

/// The per-row ×: 24 px, round hover state, only drawn while the row is
/// hovered. Its hit rect is always present (the row hit reports the hover), so
/// moving into the corner reveals it.
fn clear_button(app: &AppState, index: usize, shown: bool) -> Node {
    let s = scheme();
    let hov = app.input.hover.as_ref() == Some(&Target::DashClearOne(index));
    let mut stack = Stack::new().child(
        RectNode::new()
            .size(24, 24)
            .tag(Target::DashClearOne(index)),
    );
    if shown {
        stack = stack
            .child(RectNode::new().size(24, 24).radius(12.0).bg(if hov {
                alpha(s.error, 0.22)
            } else {
                alpha(s.steel, 0.25)
            }))
            .child(
                TextNode::new(glyph::CLOSE)
                    .size(config::FONT_MICRO)
                    .family(Family::Mono)
                    .color(if hov { s.error } else { s.muted }),
            );
    }
    stack.into()
}

fn hit_of(item: &Item) -> Option<(Rect, &Target)> {
    match item {
        Item::Rect {
            rect, tag: Some(t), ..
        }
        | Item::Text {
            rect, tag: Some(t), ..
        }
        | Item::Icon {
            rect, tag: Some(t), ..
        }
        | Item::Image {
            rect, tag: Some(t), ..
        } => Some((*rect, t)),
        _ => None,
    }
}
