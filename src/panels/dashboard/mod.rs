//! The control dashboard: a right-edge sidebar with Wi-Fi/Bluetooth split
//! buttons, brightness/volume/microphone sliders and the notification history.
//!
//! It is built on its own layer surface (`Kind::Dashboard`), not the shared
//! panel overlay: the sidebar is the same width every frame, its content
//! slides in from the right, and its exclusive zone steps with the slide so
//! Hyprland pushes tiled windows instead of them snapping at the end.
//!
//! Material 3: the two radios are split buttons on one line (leading toggles
//! the radio, trailing expands), the sliders keep their icon inside the track
//! and every section on a `SHAPE_LG` surface. The surface is joined to the
//! bar: it starts exactly at the bar's edge and uses the bar's own fill at the
//! bar's opacity. The "Control" header and the split buttons stay pinned; the
//! column below them scrolls (offscreen + blit, the scene has no clip) when it
//! cannot fit above the pinned history.

pub mod bt;
pub mod wifi;

use crate::app::surface::Hit;
use crate::app::AppState;
use crate::config::{self, glyph, Edge};
use crate::model::{NotifHistory, Target};
use crate::ui::components::{self, Button};
use crate::ui::render::fb::Rect;
use crate::ui::render::font::Family;
use crate::ui::scene::node::Pad;
use crate::ui::scene::style::Insets;
use crate::ui::scene::{
    self, Align, Column, Corners, Frame, ImageNode, Item, Node, Row, Stack, TextNode,
};
use crate::ui::theme::{self, Feedback};

pub(crate) const PAD: u32 = 16;
pub(crate) const GAP: u32 = 8;
/// The split-button row.
const SPLIT_H: u32 = 40;
/// A group header and every dashboard list row: M3's minimum touch target.
pub(crate) const GROUP_HEAD_H: u32 = 48;
/// The expanded body's horizontal inset.
pub(crate) const BODY_PAD: u32 = 12;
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

/// The card's corners. Joined to a flush bar only the corners away from the
/// bar are rounded and the fill is the bar's own, so the join has no seam; a
/// floating card (centred/islands bar) is rounded all round.
pub(crate) fn card_corners(edge: Edge) -> Corners {
    let r = theme::SHAPE_LG;
    if crate::app::sidebar_floating() {
        return Corners {
            tl: r,
            tr: r,
            bl: r,
            br: r,
        };
    }
    let (tl, bl) = match edge {
        Edge::Top => (0.0, r),
        Edge::Bottom => (r, 0.0),
    };
    Corners {
        tl,
        bl,
        tr: 0.0,
        br: 0.0,
    }
}

/// Slide the content in from the right edge while the surface keeps its
/// width (so no buffer reallocation and no Configure per frame). A floating
/// card also travels its gap to the screen edge and fades, so no edge of it
/// is ever cut. Returns the x offset the content is shifted by.
pub(crate) fn slide_in(app: &AppState, w: u32, items: &mut Vec<Item>) -> u32 {
    let t = app.panel_t.value().clamp(0.0, 1.0);
    let floating = crate::app::sidebar_floating();
    let travel = w + if floating { config::SIDEBAR_GAP } else { 0 };
    let x_off = ((1.0 - t) * travel as f32).round() as u32;
    if x_off > 0 {
        scene::translate_items(items, x_off, 0);
    }
    if floating && config::motion_on() {
        scene::fade_items(items, t);
    }
    x_off
}

pub fn build(app: &AppState, out_idx: usize) -> Option<DashboardScene> {
    if app.model.dashboard.mode == crate::model::DashMode::Settings {
        return crate::panels::settings_side::build(app, out_idx);
    }
    let out = app.outs.get(out_idx)?;
    let (w, h) = out.dashboard.conf?;
    if w == 0 || h == 0 {
        return None;
    }
    let inner = w.saturating_sub(PAD * 2);
    let tk = theme::t();
    let ctx = scene::Ctx { fonts: &app.fonts };
    let edge = crate::settings::edge();

    // The "Control" row and the split buttons stay pinned; the column below
    // them scrolls if needed.
    let head = head_row(app, inner);
    let head_h = head.measure(&ctx).h;
    let split = split_row(app, inner);
    let viewport_top = PAD + head_h + GAP + SPLIT_H + GAP;

    let mut sections = Column::new().gap(GAP).align(Align::Stretch);
    if app.model.dashboard.wifi_open {
        sections = sections.child(body_group(
            inner,
            wifi::build(app, inner.saturating_sub(BODY_PAD * 2)),
        ));
    }
    if app.model.dashboard.bt_open {
        sections = sections.child(body_group(
            inner,
            bt::build(app, inner.saturating_sub(BODY_PAD * 2)),
        ));
    }
    if app.model.brightness.available {
        sections = sections.child(slider_pill_row(app, inner, 0));
    } else {
        let b = &app.model.brightness;
        let hint = if b.hint.is_empty() {
            "Brightness control is not available"
        } else {
            b.hint.as_str()
        };
        sections = sections.child(unavailable_row(
            app,
            inner,
            0,
            glyph::MONITOR,
            "Brightness",
            hint,
        ));
    }
    sections = sections.child(slider_pill_row(app, inner, 1));
    if app.model.audio.mic_available {
        sections = sections.child(slider_pill_row(app, inner, 2));
    } else {
        sections = sections.child(unavailable_row(
            app,
            inner,
            2,
            glyph::MIC,
            "Microphone",
            "No microphone (PipeWire/pactl)",
        ));
    }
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

    // Joined to the bar: only the corners away from the bar are rounded, and
    // the fill is the bar's own so the join has no seam.
    let card: Node = Frame::new(Node::Spacer)
        .size(w, h)
        .corners(card_corners(edge))
        .bg(config::alpha(
            tk.surface_container_base(),
            crate::settings::opacity().clamp(0.0, 1.0),
        ))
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
    let mut split_items = scene::layout(
        &split,
        Rect::new(PAD, PAD + head_h + GAP, inner, SPLIT_H),
        &app.fonts,
    );
    items.append(&mut split_items);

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
    let x_off = slide_in(app, w, &mut items);

    let hits = hits_for(&items, scrolled, fixed_end, scroll, viewport);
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

/// The pointer targets of a sidebar scene. The scrolling column
/// (`items[1..fixed_end]`) is in content coordinates and is clipped to
/// `viewport`.
pub(crate) fn hits_for(
    items: &[Item],
    scrolled: bool,
    fixed_end: usize,
    scroll: u32,
    viewport: Rect,
) -> Vec<Hit> {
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
    hits
}

fn header(text: &str) -> Node {
    crate::panels::header(text)
}

fn head_row(app: &AppState, _inner: u32) -> Node {
    let tk = theme::t();
    let mut row = Row::new().gap(theme::SPACE_SM).child(header("Control"));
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

/// The two radio split buttons on one line.
fn split_row(app: &AppState, inner: u32) -> Node {
    let bw = inner.saturating_sub(GAP) / 2;
    Row::new()
        .gap(GAP)
        .child(wifi_button(app, bw))
        .child(bt_button(app, bw))
        .into()
}

fn wifi_button(app: &AppState, width: u32) -> Node {
    let n = &app.model.net;
    // The label is the current value: the SSID in use, else the radio's name.
    let label = if n.connected && !n.wired && !n.ssid.is_empty() {
        n.ssid.clone()
    } else {
        "Wi-Fi".to_string()
    };
    components::split_button(
        app,
        glyph::WIFI,
        &label,
        n.powered,
        app.dash_open[0].value(),
        Target::DashWifiRadio,
        Target::DashWifi,
        width,
    )
}

fn bt_button(app: &AppState, width: u32) -> Node {
    let bt = &app.model.bt;
    let label = bt
        .devices
        .iter()
        .find(|d| d.connected)
        .map(|d| {
            if d.name.is_empty() {
                d.address.clone()
            } else {
                d.name.clone()
            }
        })
        .unwrap_or_else(|| "Bluetooth".to_string());
    components::split_button(
        app,
        glyph::BLUETOOTH,
        &label,
        bt.powered,
        app.dash_open[1].value(),
        Target::DashBtRadio,
        Target::DashBt,
        width,
    )
}

/// An expanded Wi-Fi/Bluetooth body on its own group surface.
fn body_group(inner: u32, body: Node) -> Node {
    Frame::new(body)
        .insets(Insets {
            l: BODY_PAD,
            r: BODY_PAD,
            t: 6,
            b: 10,
        })
        .size(inner, 0)
        .radius(theme::SHAPE_LG)
        .bg(theme::t().surface_container_high)
        .into()
}

/// The sidebar sliders, in visual and focus order: brightness, volume,
/// microphone. One range struct keeps the keyboard and the drag on the same
/// semantics (volume may exceed 100 %; the fill clamps at 100 %).
#[derive(Clone, Copy, Debug)]
pub struct SliderRange {
    pub min: f32,
    pub max: f32,
    pub step: f32,
}

pub const SLIDER_RANGES: [SliderRange; 3] = [
    SliderRange {
        min: 0.0,
        max: 1.0,
        step: 0.02,
    },
    SliderRange {
        min: 0.0,
        max: 1.5,
        step: 0.02,
    },
    SliderRange {
        min: 0.0,
        max: 1.0,
        step: 0.02,
    },
];

pub fn slider_value(app: &AppState, i: usize) -> f32 {
    match i {
        0 => app.model.brightness.percent as f32 / 100.0,
        1 => app.model.audio.volume,
        2 => app.model.audio.mic_volume,
        _ => 0.0,
    }
}

/// Write one slider's value through the same service path the drag uses.
pub fn set_slider_value(app: &mut AppState, i: usize, v: f32) {
    let r = SLIDER_RANGES[i.min(2)];
    let v = v.clamp(r.min, r.max);
    match i {
        0 => {
            let p = (v * 100.0).round().clamp(0.0, 100.0) as u32;
            app.model.brightness.percent = p;
            crate::services::brightness_set(&app.services, p, false);
        }
        1 => {
            app.model.audio.volume = v;
            crate::services::request_volume(v, &app.services);
        }
        2 => {
            app.model.audio.mic_volume = v;
            crate::services::request_mic_volume(v, &app.services);
        }
        _ => {}
    }
}

/// One slider pill (`i` in `SLIDER_RANGES` order).
fn slider_pill_row(app: &AppState, inner: u32, i: usize) -> Node {
    let value = slider_value(app, i);
    let percent = (value * 100.0).round().clamp(0.0, 999.0) as u32;
    let (glyph, muted_glyph, label, icon_target, track, muted) = match i {
        0 => (
            glyph::MONITOR,
            glyph::MONITOR,
            "Brightness",
            None,
            Target::DashBright,
            false,
        ),
        1 => (
            glyph::VOLUME,
            glyph::VOLUME_MUTE,
            "Volume",
            Some(Target::VolMute),
            Target::VolSlider,
            app.model.audio.muted,
        ),
        _ => (
            glyph::MIC,
            glyph::VOLUME_MUTE,
            "Microphone",
            Some(Target::MicMute),
            Target::MicSlider,
            app.model.audio.mic_muted,
        ),
    };
    let action = Target::DashSliderAction(i);
    let hover_icon = icon_target
        .as_ref()
        .is_some_and(|t| app.input.hover.as_ref() == Some(t));
    let hover_action = app.input.hover.as_ref() == Some(&action);
    components::slider_pill(
        &app.fonts,
        components::SliderPill {
            width: inner,
            glyph: if muted { muted_glyph } else { glyph },
            label,
            percent,
            text: None,
            frac: app.dash_slider[i].value(),
            muted,
            focused: app.model.dashboard.slider_focus == Some(i),
            icon_target,
            track,
            action: Some(action),
            hover_icon,
            hover_action,
        },
    )
}

/// A 32 px `>` button with its own hover layer.
fn more_button(app: &AppState, target: Target) -> Node {
    let tk = theme::t();
    let feedback = app.panel_feedback(&target);
    let mut stack = Stack::new().align(Align::Start).vertical(Align::Start);
    stack = stack.child(crate::ui::scene::RectNode::new().size(32, 32).tag(target));
    if let Some(bg) = feedback.veil(tk.on_surface_variant) {
        stack = stack.child(
            crate::ui::scene::RectNode::new()
                .size(32, 32)
                .radius(theme::SHAPE_FULL)
                .bg(bg),
        );
    }
    stack = stack.child(
        TextNode::new(glyph::RIGHT)
            .size(config::FONT_CAPTION)
            .family(Family::Mono)
            .color(theme::mix(
                tk.on_surface_variant,
                tk.on_surface,
                feedback.0 / 0.08,
            )),
    );
    stack.into()
}

/// An unavailable brightness/microphone keeps its row, without a pill but
/// still with its `>` (the Settings Displays page, or the sound panel).
fn unavailable_row(
    app: &AppState,
    inner: u32,
    i: usize,
    icon: &str,
    title: &str,
    hint: &str,
) -> Node {
    let tk = theme::t();
    let head = plain_head(
        app,
        inner,
        icon,
        tk.on_surface_variant,
        title,
        hint,
        Some(more_button(app, Target::DashSliderAction(i))),
    );
    group(inner, head, None)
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
    let hovered = app.panel_feedback(&target);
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
pub(crate) fn group(inner: u32, head: Node, body: Option<Node>) -> Node {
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
        .bg(theme::t().surface_container_high)
        .into()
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
        tk.on_surface_variant,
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
    let feedback = app.panel_feedback(&Target::DashClearAll);
    components::button(Button::Text, "Clear all", Target::DashClearAll, feedback)
}

/// The slot at the row's right: the age, replaced by the × while hovered.
const TRAIL_W: u32 = 36;
/// Room taken beside the text: insets, the 32 px chip and the row's three gaps
/// (a spacer has one on each side).
const ROW_SIDE: u32 = 32 + 32 + 3 * 12;

/// The open row's wrapped body and its height. The body is wrapped over the
/// text column (a long word is elided) and cut to what the list can hold.
fn expanded_body(app: &AppState, inner: u32, h: &NotifHistory, list_h: u32) -> (String, u32) {
    let tw = inner.saturating_sub(ROW_SIDE + TRAIL_W).max(40);
    let (_, lt) = app.fonts.metrics(Family::Sans, theme::TYPE_BODY_MEDIUM);
    let (_, ls) = app.fonts.metrics(Family::Sans, theme::TYPE_BODY_SMALL);
    let fixed = 8 + lt + 1 + ls + 4 + 8;
    let max_lines = (list_h.saturating_sub(fixed) / ls.max(1)).max(1) as usize;
    let plain = crate::history::plain(&h.body);
    let mut lines: Vec<String> = Vec::new();
    for para in plain.lines() {
        let room = max_lines - lines.len();
        if room == 0 {
            break;
        }
        if para.trim().is_empty() {
            continue;
        }
        let wrapped = crate::panels::wrap(para, tw, room, &app.fonts, theme::TYPE_BODY_SMALL);
        for l in wrapped.lines() {
            lines.push(crate::panels::elide(
                Family::Sans,
                l,
                tw,
                &app.fonts,
                theme::TYPE_BODY_SMALL,
            ));
        }
    }
    if lines.is_empty() {
        lines.push(String::new());
    }
    let height = (fixed + ls * lines.len() as u32).clamp(NOTIF_ROW_H, list_h.max(NOTIF_ROW_H));
    (lines.join("\n"), height)
}

fn history_list(app: &AppState, inner: u32, rows: usize) -> Node {
    let hist = &app.model.dashboard.history;
    if hist.is_empty() {
        return Column::new().into();
    }
    let list_h = history_height(rows);
    let open = app.model.dashboard.history_open.filter(|&o| o < hist.len());
    let mut start = app
        .model
        .dashboard
        .history_scroll
        .min(hist.len().saturating_sub(if open.is_some() { 1 } else { rows }));
    let mut open_row = None;
    if let Some(o) = open {
        let (body, eh) = expanded_body(app, inner, &hist[o], list_h);
        // Scroll just far enough that the open row is whole in the list.
        let before = (list_h.saturating_sub(eh) + NOTIF_GAP) / (NOTIF_ROW_H + NOTIF_GAP);
        start = start.max(o.saturating_sub(before as usize));
        open_row = Some((o, body, eh));
    }
    let now = crate::history::now_secs();
    let mut col = Column::new().gap(NOTIF_GAP);
    let mut used = 0u32;
    for (idx, h) in hist.iter().enumerate().skip(start) {
        let (node, rh) = match &open_row {
            Some((o, body, eh)) if *o == idx => {
                (history_row(app, inner, h, now, idx, Some(body)), *eh)
            }
            _ => (history_row(app, inner, h, now, idx, None), NOTIF_ROW_H),
        };
        let need = used + rh + if used > 0 { NOTIF_GAP } else { 0 };
        if need > list_h && used > 0 {
            break;
        }
        used = need;
        col = col.child(node);
    }
    col.into()
}

/// One history row. Collapsed: the summary over the body's first line, the
/// age at the right. Open (`body` given): the whole wrapped body.
fn history_row(
    app: &AppState,
    inner: u32,
    h: &NotifHistory,
    now: u64,
    index: usize,
    body: Option<&str>,
) -> Node {
    let tk = theme::t();
    let row_target = Target::DashHistoryRow(index);
    let row_fb = app.panel_feedback(&row_target);
    let clear_target = Target::DashClearOne(index);
    let clear_fb = app.panel_feedback(&clear_target);
    let hovered = Feedback(row_fb.0.max(clear_fb.0));
    let app_name = if h.app.is_empty() {
        "Notification".to_string()
    } else {
        h.app.clone()
    };
    let first = crate::history::first_line(&h.body);
    let no_summary = h.summary.is_empty();
    let summary = if no_summary {
        first.clone()
    } else {
        crate::history::plain(&h.summary)
    };
    let age = crate::history::relative_time(now, h.at);
    let leading: Node = if h.icon.is_empty() {
        icon_chip(tk.surface_container_highest, tk.on_surface_variant)
    } else {
        match app.icons.get(&h.icon, 32) {
            Some(px) => ImageNode::new(px).size(32).radius(theme::SHAPE_SM).into(),
            None => icon_chip(tk.surface_container_highest, tk.on_surface_variant),
        }
    };
    let tw = inner.saturating_sub(ROW_SIDE + TRAIL_W);
    let title = crate::panels::elide(
        Family::Sans,
        &summary,
        tw,
        &app.fonts,
        theme::TYPE_BODY_MEDIUM,
    );
    let mut text = Column::new().gap(1).child(
        TextNode::new(title)
            .size(theme::TYPE_BODY_MEDIUM)
            .tracking(theme::TRACK_BODY)
            .color(tk.on_surface),
    );
    let small = |t: String| {
        TextNode::new(t)
            .size(theme::TYPE_BODY_SMALL)
            .tracking(theme::TRACK_BODY)
            .color(tk.on_surface_variant)
    };
    let hov = hovered.0 > 0.0;
    let mut trail = clear_button(index, hov, clear_fb);
    let (align, height) = match body {
        Some(body) => {
            text = text.child(small(format!("{app_name} · {age}")));
            if !body.is_empty() {
                text = text.child(Pad::new(small(body.to_string())).insets(Insets {
                    t: 4,
                    ..Default::default()
                }));
            }
            let (_, ls) = app.fonts.metrics(Family::Sans, theme::TYPE_BODY_SMALL);
            let (_, lt) = app.fonts.metrics(Family::Sans, theme::TYPE_BODY_MEDIUM);
            let n = body.lines().count().max(1) as u32;
            (Align::Start, 8 + lt + 1 + ls + 4 + ls * n + 8)
        }
        None => {
            let line = if first.is_empty() || no_summary {
                format!("{app_name} · {age}")
            } else {
                first
            };
            text = text.child(small(crate::panels::elide(
                Family::Sans,
                &line,
                tw,
                &app.fonts,
                theme::TYPE_BODY_SMALL,
            )));
            if !hov {
                trail = Stack::new()
                    .child(trail)
                    .child(small(age).halign(scene::HAlign::Center))
                    .into();
            }
            (Align::Center, NOTIF_ROW_H)
        }
    };
    let mut row = Row::new().gap(theme::SPACE_MD).align(align);
    row = row.child(leading).child(text).spacer().child(trail);
    let mut f = Frame::new(row)
        .insets(Insets::xh(theme::SPACE_LG, if body.is_some() { 8 } else { 0 }))
        .size(inner, height.max(NOTIF_ROW_H))
        .radius(theme::SHAPE_SM)
        .tag(Target::DashHistoryRow(index));
    // An open row keeps at least the resting hover veil.
    let veil = if body.is_some() {
        Feedback(hovered.0.max(0.08))
    } else {
        hovered
    };
    if let Some(bg) = veil.veil(tk.on_surface) {
        f = f.bg(bg);
    }
    f.into()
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
fn clear_button(index: usize, shown: bool, feedback: Feedback) -> Node {
    let tk = theme::t();
    let mut stack = Stack::new().child(
        crate::ui::scene::RectNode::new()
            .size(24, 24)
            .tag(Target::DashClearOne(index)),
    );
    if shown {
        if let Some(bg) = feedback.veil(tk.error) {
            stack = stack.child(
                crate::ui::scene::RectNode::new()
                    .size(24, 24)
                    .radius(theme::SHAPE_FULL)
                    .bg(bg),
            );
        }
        stack = stack.child(
            TextNode::new(glyph::CLOSE)
                .size(config::FONT_MICRO)
                .family(Family::Mono)
                .color(theme::mix(
                    tk.on_surface_variant,
                    tk.error,
                    feedback.0 / 0.08,
                )),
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
    let cancel = app.panel_feedback(&Target::DashBtPromptNo);
    let confirm = app.panel_feedback(&Target::DashBtPromptYes);
    Row::new()
        .gap(theme::SPACE_SM)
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
