//! The control dashboard: a right-edge sidebar with Wi-Fi/Bluetooth status,
//! volume, microphone, monitor brightness and the notification history.
//!
//! It is built on its own layer surface (`Kind::Dashboard`), not the shared
//! panel overlay: the sidebar is the same width every frame, its content
//! slides in from the right, and its exclusive zone steps with the slide so
//! Hyprland pushes tiled windows instead of them snapping at the end.
//!
//! Material 3: every section is a list group on `surface_container` at
//! `SHAPE_LG` with a 48 px list-item header (status as its supporting line).
//! The "Control" header stays pinned; if the section column is taller than
//! the space above the history, that column scrolls on its own (the scene has
//! no viewport clip, so it is rendered offscreen and blitted) while the
//! history keeps its own viewport.

pub mod bt;
pub mod wifi;

use crate::app::surface::Hit;
use crate::app::AppState;
use crate::config::{self, glyph};
use crate::model::{NotifHistory, Target};
use crate::ui::components::{self, Button};
use crate::ui::render::fb::Rect;
use crate::ui::render::font::Family;
use crate::ui::scene::node::Pad;
use crate::ui::scene::style::Insets;
use crate::ui::scene::{
    self, Align, Column, Corners, Frame, ImageNode, Item, Node, Row, Stack, TextNode,
};
use crate::ui::theme::{self, Layer};

const PAD: u32 = 16;
const GAP: u32 = 8;
/// A group header and every dashboard list row: M3's minimum touch target.
const GROUP_HEAD_H: u32 = 48;
/// The expanded body's horizontal inset.
const BODY_PAD: u32 = 12;
/// One notification row (an M3 list item).
const NOTIF_ROW_H: u32 = 48;
const NOTIF_GAP: u32 = 4;
pub const MAX_NOTIF_ROWS: usize = 9;

fn history_height(rows: usize) -> u32 {
    rows as u32 * NOTIF_ROW_H + NOTIF_GAP * rows.saturating_sub(1) as u32
}

/// How the dashboard's section column is presented when it does not fit.
#[derive(Clone, Copy, Debug)]
pub struct DashScroll {
    /// `items[1..fixed_end]` is the section column, in content coordinates.
    pub fixed_end: usize,
    /// Height of that column.
    pub content_h: u32,
    /// Current scroll in pixels.
    pub scroll: u32,
    /// Where the column is shown (the history keeps everything below).
    pub viewport: Rect,
}

pub struct DashboardScene {
    pub items: Vec<Item>,
    pub hits: Vec<Hit>,
    pub input: Vec<[i32; 4]>,
    pub scroll: Option<DashScroll>,
}

pub fn build(app: &AppState, out_idx: usize) -> Option<DashboardScene> {
    let out = app.outs.get(out_idx)?;
    let (w, h) = out.dashboard.conf?;
    if w == 0 || h == 0 {
        return None;
    }
    let inner = w.saturating_sub(PAD * 2);
    let tk = theme::t();
    let ctx = scene::Ctx { fonts: &app.fonts };

    // Which headers are expanded.
    let wifi_open = app.model.dashboard.wifi_open;
    let bt_open = app.model.dashboard.bt_open;

    // The "Control" row stays pinned; the sections below it scroll if needed.
    let head = head_row(app, inner);
    let head_h = head.measure(&ctx).h;
    let viewport_top = PAD + head_h + GAP;

    let mut sections = Column::new().gap(GAP).align(Align::Stretch);
    sections = sections.child(wifi_group(app, inner, wifi_open));
    sections = sections.child(bt_group(app, inner, bt_open));
    sections = sections.child(volume_group(app, inner));
    sections = sections.child(mic_group(app, inner));
    sections = sections.child(brightness_group(app, inner));
    let sections: Node = sections.into();
    let sections_h = sections.measure(&ctx).h;

    // The history group: one row minimum, the rest of the space when the
    // section column fits.
    // Header + the group body's top/bottom inset (4 + 10).
    let notif_chrome = GROUP_HEAD_H + 14;
    let natural_top = viewport_top + sections_h + GAP;
    let natural_avail = h.saturating_sub(natural_top + PAD + notif_chrome);
    let (rows, top) = if natural_avail >= NOTIF_ROW_H {
        let rows = (((natural_avail + NOTIF_GAP) / (NOTIF_ROW_H + NOTIF_GAP)) as usize)
            .clamp(1, MAX_NOTIF_ROWS);
        (rows, natural_top)
    } else {
        // Pin one history row at the bottom and scroll the section column.
        let notif_h = notif_chrome + NOTIF_ROW_H;
        (1, h.saturating_sub(PAD + notif_h))
    };
    let list_h = history_height(rows);
    app.model.dashboard.history_rows.set(rows);

    let viewport = Rect::new(0, viewport_top, w, top.saturating_sub(GAP + viewport_top));
    let scroll_max = sections_h.saturating_sub(viewport.h);
    let scroll = app.model.dashboard.fixed_scroll.get().min(scroll_max);
    app.model.dashboard.fixed_scroll.set(scroll);
    app.model.dashboard.fixed_scroll_max.set(scroll_max);
    let scrolled = scroll_max > 0;

    let card: Node = Frame::new(Node::Spacer)
        .size(w, h)
        .corners(Corners {
            tl: theme::SHAPE_LG,
            bl: theme::SHAPE_LG,
            tr: 0.0,
            br: 0.0,
        })
        .bg(config::alpha(tk.surface_container_low, 0.97))
        .border(1.0, config::alpha(tk.outline_variant, 0.9))
        .tag(Target::PanelBody)
        .into();
    let mut items = scene::layout(&card, Rect::new(0, 0, w, h), &app.fonts);

    // The section column lives in content coordinates when it scrolls; the
    // renderer lifts it into the viewport from an offscreen buffer.
    let sections_y = if scrolled { 0 } else { viewport_top };
    let mut section_items = scene::layout(
        &sections,
        Rect::new(PAD, sections_y, inner, sections_h),
        &app.fonts,
    );
    items.append(&mut section_items);
    let fixed_end = items.len();

    let mut head_items = scene::layout(&head, Rect::new(PAD, PAD, inner, head_h), &app.fonts);
    items.append(&mut head_items);

    // The notification history is its own pinned group. The wheel viewport
    // goes in before the rows: hits resolve last-match-first, so the rows and
    // their × come after it (T20's rule).
    let notif = notifications_group(app, inner, rows);
    let notif_h = notif.measure(&ctx).h;
    items.push(Item::Rect {
        rect: Rect::new(
            PAD + BODY_PAD,
            top + GROUP_HEAD_H,
            inner.saturating_sub(BODY_PAD * 2),
            list_h,
        ),
        style: Default::default(),
        tag: Some(Target::DashHistory),
    });
    let mut notif_items = scene::layout(&notif, Rect::new(PAD, top, inner, notif_h), &app.fonts);
    items.append(&mut notif_items);

    // BlueZ's pairing prompt is a dialog on the dashboard's own surface. The
    // scrim blocks the page below but answers nothing: only the two buttons
    // reply to bluetoothctl, as before.
    if let Some(dialog) = pairing_dialog(app, w) {
        items.extend(scene::layout(
            &components::scrim(Target::PanelBody),
            Rect::new(0, 0, w, h),
            &app.fonts,
        ));
        let m = dialog.measure(&ctx);
        let dx = w.saturating_sub(m.w) / 2;
        let dy = h.saturating_sub(m.h) / 2;
        items.extend(scene::layout(
            &dialog,
            Rect::new(dx, dy, m.w, m.h),
            &app.fonts,
        ));
    }

    // Slide: content enters from the right edge while the surface keeps its
    // width (so no buffer reallocation and no Configure per frame).
    let t = app.panel_t.value().clamp(0.0, 1.0);
    let x_off = ((1.0 - t) * w as f32).round() as u32;
    if x_off > 0 {
        scene::translate_items(&mut items, x_off, 0);
    }

    let mut hits = Vec::new();
    for (idx, it) in items.iter().enumerate() {
        let Some((rect, target)) = hit_of(it) else {
            continue;
        };
        if scrolled && idx >= 1 && idx < fixed_end {
            // Content coordinates -> the viewport, clipped to it.
            let top_src = rect.y.max(scroll);
            let bottom_src = rect.bottom().min(scroll + viewport.h);
            if bottom_src <= top_src {
                continue;
            }
            let r = Rect::intersect(
                Rect::new(
                    rect.x,
                    viewport.y + (top_src - scroll),
                    rect.w,
                    bottom_src - top_src,
                ),
                viewport,
            );
            if r.w == 0 || r.h == 0 {
                continue;
            }
            hits.push(Hit {
                rect: r,
                target: target.clone(),
            });
        } else {
            hits.push(Hit {
                rect,
                target: target.clone(),
            });
        }
    }
    let visible_w = w.saturating_sub(x_off);
    let input = if visible_w == 0 {
        Vec::new()
    } else {
        vec![[x_off as i32, 0, visible_w as i32, h as i32]]
    };
    let scroll = scrolled.then_some(DashScroll {
        fixed_end,
        content_h: sections_h,
        scroll,
        viewport,
    });
    Some(DashboardScene {
        items,
        hits,
        input,
        scroll,
    })
}

fn header(text: &str) -> Node {
    crate::panels::header(text)
}

fn head_row(app: &AppState, _inner: u32) -> Node {
    let tk = theme::t();
    let mut row = Row::new().gap(10).child(header("Control"));
    let n = app.model.dashboard.history.len();
    if n > 0 {
        row = row.child(
            TextNode::new(format!("{n} notification{}", if n == 1 { "" } else { "s" }))
                .size(theme::TYPE_LABEL_SMALL)
                .family(Family::Sans)
                .tracking(theme::TRACK_LABEL)
                .color(tk.on_surface_variant),
        );
    }
    row = row.spacer().child(crate::panels::icon_button(
        glyph::CLOSE,
        Target::ClosePanel,
        false,
        app,
    ));
    row.into()
}

/// A dashboard list row at the dense height, with hover from the input.
#[allow(clippy::too_many_arguments)]
fn dash_item(
    app: &AppState,
    width: u32,
    height: u32,
    leading: Option<Node>,
    title: &str,
    supporting: &str,
    trailing: Option<Node>,
    target: Target,
) -> Node {
    let hovered = app.input.hover.as_ref() == Some(&target);
    components::list_item_sized(
        width, height, leading, title, supporting, trailing, target, hovered,
    )
}

/// The group header an always-expanded section uses: the same list-item
/// geometry, but with no hover/target because it does not open anything.
fn plain_head(
    app: &AppState,
    inner: u32,
    icon: &str,
    icon_color: config::Rgba,
    title: &str,
    supporting: &str,
    trailing: Option<Node>,
) -> Node {
    let tk = theme::t();
    let mut text = Column::new().gap(1).child(
        TextNode::new(title)
            .size(theme::TYPE_BODY_MEDIUM)
            .tracking(theme::TRACK_BODY)
            .color(tk.on_surface),
    );
    if !supporting.is_empty() {
        text = text.child(
            TextNode::new(crate::panels::elide(
                Family::Sans,
                supporting,
                inner.saturating_sub(100),
                &app.fonts,
                theme::TYPE_BODY_SMALL,
            ))
            .size(theme::TYPE_BODY_SMALL)
            .tracking(theme::TRACK_BODY)
            .color(tk.on_surface_variant),
        );
    }
    let mut row = Row::new().gap(12).child(
        TextNode::new(icon)
            .size(config::FONT_SIZE)
            .family(Family::Mono)
            .color(icon_color)
            .width(24)
            .halign(scene::HAlign::Center),
    );
    row = row.child(text).spacer();
    if let Some(n) = trailing {
        row = row.child(n);
    }
    Frame::new(row)
        .insets(Insets::xh(BODY_PAD, 0))
        .size(inner, GROUP_HEAD_H)
        .into()
}

/// Wrap a header row and an optional body in the M3 group surface.
fn group(inner: u32, head: Node, body: Option<Node>) -> Node {
    let mut col = Column::new().align(Align::Stretch).child(head);
    if let Some(body) = body {
        col = col.child(Pad::new(body).insets(Insets {
            l: BODY_PAD,
            r: BODY_PAD,
            t: 4,
            b: 10,
        }));
    }
    Frame::new(col)
        .size(inner, 0)
        .radius(theme::SHAPE_LG)
        .bg(theme::t().surface_container_base())
        .into()
}

fn switch_handle(app: &AppState, wifi: bool) -> f32 {
    let i = usize::from(!wifi);
    app.dash_switch[i].value()
}

fn chevron(open: bool) -> Node {
    TextNode::new(if open {
        glyph::CHEVRON_UP
    } else {
        glyph::CHEVRON_DOWN
    })
    .size(config::FONT_CAPTION)
    .family(Family::Mono)
    .color(theme::t().on_surface_variant)
    .into()
}

fn wifi_group(app: &AppState, inner: u32, open: bool) -> Node {
    let tk = theme::t();
    let n = &app.model.net;
    let leading: Node = TextNode::new(glyph::WIFI)
        .size(config::FONT_SIZE)
        .family(Family::Mono)
        .color(if n.connected {
            tk.primary
        } else {
            tk.on_surface_variant
        })
        .into();
    let trail = Row::new()
        .gap(8)
        .child(components::switch_(
            n.powered,
            switch_handle(app, true),
            Target::DashWifiRadio,
        ))
        .child(chevron(open));
    let head = dash_item(
        app,
        inner,
        GROUP_HEAD_H,
        Some(leading),
        "Wi-Fi",
        &wifi_status(app),
        Some(trail.into()),
        Target::DashWifi,
    );
    let body = if open {
        Some(wifi::build(app, inner.saturating_sub(BODY_PAD * 2)))
    } else {
        None
    };
    group(inner, head, body)
}

fn bt_group(app: &AppState, inner: u32, open: bool) -> Node {
    let tk = theme::t();
    let bt = &app.model.bt;
    let leading: Node = TextNode::new(glyph::BLUETOOTH)
        .size(config::FONT_SIZE)
        .family(Family::Mono)
        .color(if bt.powered {
            tk.primary
        } else {
            tk.on_surface_variant
        })
        .into();
    let trail = Row::new()
        .gap(8)
        .child(components::switch_(
            bt.powered,
            switch_handle(app, false),
            Target::DashBtRadio,
        ))
        .child(chevron(open));
    let head = dash_item(
        app,
        inner,
        GROUP_HEAD_H,
        Some(leading),
        "Bluetooth",
        &bt_status(app),
        Some(trail.into()),
        Target::DashBt,
    );
    let body = if open {
        Some(bt::build(app, inner.saturating_sub(BODY_PAD * 2)))
    } else {
        None
    };
    group(inner, head, body)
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

/// A one-row slider group: icon, label, M3 slider and value side by side.
fn slider_group(
    app: &AppState,
    inner: u32,
    icon: &str,
    icon_color: config::Rgba,
    mute: Option<Target>,
    muted: bool,
    title: &str,
    value: f32,
    drag: Target,
) -> Node {
    let tk = theme::t();
    let content = inner.saturating_sub(BODY_PAD * 2);
    let pct = (value * 100.0).round().clamp(0.0, 100.0) as u32;
    let mut row = Row::new().gap(8);
    let lead_w = if let Some(mute) = mute {
        row = row.child(components::icon_button(app, icon, mute, muted));
        40
    } else {
        row = row.child(
            TextNode::new(icon)
                .size(config::FONT_CAPTION)
                .family(Family::Mono)
                .color(icon_color)
                .width(24)
                .halign(scene::HAlign::Center),
        );
        24
    };
    row = row.child(
        TextNode::new(title)
            .size(theme::TYPE_BODY_MEDIUM)
            .tracking(theme::TRACK_BODY)
            .color(tk.on_surface)
            .width(84),
    );
    let track_w = content.saturating_sub(lead_w + 84 + 46 + 8 * 3).max(60);
    row = row.child(components::slider(track_w, value.clamp(0.0, 1.0), drag));
    row = row.child(
        TextNode::new(format!("{pct}%"))
            .size(theme::TYPE_LABEL_SMALL)
            .family(Family::Mono)
            .color(tk.on_surface_variant),
    );
    Frame::new(row)
        .insets(Insets::xh(BODY_PAD, 0))
        .size(inner, GROUP_HEAD_H)
        .radius(theme::SHAPE_LG)
        .bg(tk.surface_container_base())
        .into()
}

fn volume_group(app: &AppState, inner: u32) -> Node {
    let tk = theme::t();
    let a = &app.model.audio;
    let icon = if a.muted || a.volume <= 0.001 {
        glyph::VOLUME_MUTE
    } else {
        glyph::VOLUME
    };
    slider_group(
        app,
        inner,
        icon,
        if a.muted {
            tk.on_surface_variant
        } else {
            tk.primary
        },
        Some(Target::VolMute),
        a.muted,
        if a.muted { "Volume (muted)" } else { "Volume" },
        a.volume,
        Target::VolSlider,
    )
}

fn mic_group(app: &AppState, inner: u32) -> Node {
    let tk = theme::t();
    let a = &app.model.audio;
    if !a.mic_available {
        let head = plain_head(
            app,
            inner,
            glyph::MIC,
            tk.on_surface_variant,
            "Microphone",
            "No microphone (PipeWire/pactl)",
            None,
        );
        return group(inner, head, None);
    }
    let icon = if a.mic_muted {
        glyph::VOLUME_MUTE
    } else {
        glyph::MIC
    };
    slider_group(
        app,
        inner,
        icon,
        if a.mic_muted {
            tk.on_surface_variant
        } else {
            tk.primary
        },
        Some(Target::MicMute),
        a.mic_muted,
        if a.mic_muted {
            "Microphone (muted)"
        } else {
            "Microphone"
        },
        a.mic_volume,
        Target::MicSlider,
    )
}

fn brightness_group(app: &AppState, inner: u32) -> Node {
    let tk = theme::t();
    let b = &app.model.brightness;
    if !b.available {
        let hint = if b.hint.is_empty() {
            "Brightness control is not available".to_string()
        } else {
            b.hint.clone()
        };
        let head = plain_head(
            app,
            inner,
            glyph::MONITOR,
            tk.on_surface_variant,
            "Brightness",
            &hint,
            None,
        );
        return group(inner, head, None);
    }
    slider_group(
        app,
        inner,
        glyph::MONITOR,
        tk.primary,
        None,
        false,
        "Brightness",
        b.percent as f32 / 100.0,
        Target::DashBright,
    )
}

fn notifications_group(app: &AppState, inner: u32, rows: usize) -> Node {
    let tk = theme::t();
    let n = app.model.dashboard.history.len();
    let clear = if n > 0 {
        Some(clear_all_button(app))
    } else {
        None
    };
    let supporting = if n == 0 { "No notifications yet" } else { "" };
    let head = plain_head(
        app,
        inner,
        glyph::NOTIFICATIONS,
        if n > 0 {
            tk.primary
        } else {
            tk.on_surface_variant
        },
        "Notifications",
        supporting,
        clear,
    );
    let list = history_list(app, inner.saturating_sub(BODY_PAD * 2), rows);
    group(inner, head, Some(list))
}

/// A small text button; the history is a convenience copy, so clearing needs
/// no confirmation dialog.
fn clear_all_button(app: &AppState) -> Node {
    let hov = app.input.hover.as_ref() == Some(&Target::DashClearAll);
    components::button(Button::Text, "Clear all", Target::DashClearAll, hov)
}

fn history_list(app: &AppState, inner: u32, rows: usize) -> Node {
    let hist = &app.model.dashboard.history;
    let start = app
        .model
        .dashboard
        .history_scroll
        .min(hist.len().saturating_sub(rows));
    let now = crate::history::now_secs();
    let mut col = Column::new().gap(NOTIF_GAP);
    if hist.is_empty() {
        return Column::new().into();
    }
    for (idx, h) in hist.iter().enumerate().skip(start).take(rows) {
        col = col.child(history_row(app, inner, h, now, idx));
    }
    col.into()
}

fn history_row(app: &AppState, inner: u32, h: &NotifHistory, now: u64, index: usize) -> Node {
    let tk = theme::t();
    let hovered = match app.input.hover.as_ref() {
        Some(Target::DashHistoryRow(i)) | Some(Target::DashClearOne(i)) => *i == index,
        _ => false,
    };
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
    let leading: Node = if h.icon.is_empty() {
        icon_chip(tk.primary_container, tk.on_primary_container)
    } else {
        match app.icons.get(&h.icon, 32) {
            Some(px) => ImageNode::new(px).size(32).radius(theme::SHAPE_SM).into(),
            None => icon_chip(tk.primary_container, tk.on_primary_container),
        }
    };
    let supporting = crate::panels::elide(
        Family::Sans,
        &format!("{app_name} · {}", crate::history::relative_time(now, h.at)),
        inner.saturating_sub(120),
        &app.fonts,
        theme::TYPE_BODY_SMALL,
    );
    let title = crate::panels::elide(
        Family::Sans,
        &summary,
        inner.saturating_sub(120),
        &app.fonts,
        theme::TYPE_BODY_MEDIUM,
    );
    let trail = clear_button(app, index, hovered);
    components::list_item_sized(
        inner,
        NOTIF_ROW_H,
        Some(leading),
        &title,
        &supporting,
        Some(trail),
        Target::DashHistoryRow(index),
        hovered,
    )
}

fn icon_chip(bg: config::Rgba, ink: config::Rgba) -> Node {
    Frame::new(
        TextNode::new(glyph::NOTIFICATIONS)
            .size(config::FONT_CAPTION)
            .family(Family::Mono)
            .color(ink)
            .halign(scene::HAlign::Center),
    )
    .size(32, 32)
    .radius(theme::SHAPE_SM)
    .bg(bg)
    .into()
}

/// The per-row ×: 24 px, round hover state, only drawn while the row is
/// hovered. Its hit rect is always present (the row hit reports the hover), so
/// moving into the corner reveals it.
fn clear_button(app: &AppState, index: usize, shown: bool) -> Node {
    let tk = theme::t();
    let hov = app.input.hover.as_ref() == Some(&Target::DashClearOne(index));
    let mut stack = Stack::new().child(
        crate::ui::scene::RectNode::new()
            .size(24, 24)
            .tag(Target::DashClearOne(index)),
    );
    if shown {
        stack = stack
            .child(
                crate::ui::scene::RectNode::new()
                    .size(24, 24)
                    .radius(theme::SHAPE_FULL)
                    .bg(if hov {
                        theme::state(tk.error, Layer::Hover, tk.surface_container)
                    } else {
                        theme::state(tk.on_surface, Layer::Hover, tk.surface_container)
                    }),
            )
            .child(
                TextNode::new(glyph::CLOSE)
                    .size(config::FONT_MICRO)
                    .family(Family::Mono)
                    .color(if hov { tk.error } else { tk.on_surface_variant }),
            );
    }
    stack.into()
}

/// BlueZ's pairing confirmation, as an M3 dialog on the dashboard surface.
fn pairing_dialog(app: &AppState, w: u32) -> Option<Node> {
    let prompt = app.model.bt.prompt.as_ref()?;
    let tk = theme::t();
    let text_w = w.saturating_sub(96);
    let body = Column::new()
        .gap(12)
        .align(Align::Stretch)
        .child(
            TextNode::new("Pairing confirmation")
                .size(theme::TYPE_TITLE_LARGE)
                .tracking(theme::TRACK_TITLE)
                .family(Family::Sans)
                .color(tk.on_surface),
        )
        .child(
            TextNode::new(crate::panels::wrap(
                prompt,
                text_w,
                4,
                &app.fonts,
                theme::TYPE_BODY_MEDIUM,
            ))
            .size(theme::TYPE_BODY_MEDIUM)
            .tracking(theme::TRACK_BODY)
            .family(Family::Sans)
            .color(tk.on_surface_variant),
        )
        .child(buttons(app));
    Some(components::dialog(body))
}

fn buttons(app: &AppState) -> Node {
    let cancel = app.input.hover.as_ref() == Some(&Target::DashBtPromptNo);
    let confirm = app.input.hover.as_ref() == Some(&Target::DashBtPromptYes);
    Row::new()
        .gap(8)
        .spacer()
        .child(components::button(
            Button::Text,
            "Cancel",
            Target::DashBtPromptNo,
            cancel,
        ))
        .child(components::button(
            Button::Filled,
            "Confirm",
            Target::DashBtPromptYes,
            confirm,
        ))
        .into()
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
