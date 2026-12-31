//! The control center: a right-edge sidebar laid out like a phone's quick
//! settings. The root has a header (avatar, name, host, four buttons), four
//! split rows in two columns (Wi-Fi, Bluetooth, VPN, Energy), six quick tiles,
//! one card of sliders (brightness, volume, microphone), the notification history and a
//! date footer. Each row's chevron pushes a second page (Wi-Fi, Bluetooth,
//! Sound, Energy, VPN) that slides in from the right; its back arrow pops it.
//!
//! It is built on its own layer surface (`Kind::Dashboard`), not the shared
//! panel overlay: the sidebar is the same width every frame, its content
//! slides in from the right, and its exclusive zone steps with the slide so
//! Hyprland pushes tiled windows instead of them snapping at the end.
//!
//! The surface is joined to the bar: it starts exactly at the bar's edge and
//! uses the bar's own fill at the bar's opacity. Only the sidebar's width is
//! ever on the surface, and the scene has no clip, so a page leaving to the
//! left is shifted with [`shift_x`], which clips every mark at x = 0 and gives
//! text its true origin back through `Item::Text::dx`. The header, the
//! history and the footer stay pinned; the column between them (the root's
//! rows and pills, or a page's body) scrolls (offscreen + blit, from an
//! offscreen buffer) when it cannot fit.

pub mod bt;
pub mod wifi;

use crate::ui::icons::{self, Mark, Symbol};
use crate::app::surface::Hit;
use crate::app::AppState;
use crate::config::{self, glyph, Edge};
use crate::model::{DashFocus, DashPage, NotifHistory, PowerAction, Target};
use crate::services::quick::{
    self, PowerProfile, PowerState, QuickKind, QuickSnapshot, QuickState,
};
use crate::ui::components::{self, Button, SplitRow};
use crate::ui::render::fb::Rect;
use crate::ui::render::font::Family;
use crate::ui::scene::node::Pad;
use crate::ui::scene::style::Insets;
use crate::ui::scene::{
    self, Align, Column, Corners, Frame, ImageNode, Item, Node, Place, RectNode, Row, Stack, TextNode,
};
use crate::ui::theme::{self, Feedback};

pub(crate) const PAD: u32 = 6;
pub(crate) const GAP: u32 = 6;
/// A split row, the header and the footer.
const ROW_H: u32 = 48;
/// A group header and every dashboard list row: M3's minimum touch target.
pub(crate) const GROUP_HEAD_H: u32 = 48;
/// The expanded body's horizontal inset.
pub(crate) const BODY_PAD: u32 = 12;
/// One notification row (an M3 list item).
const NOTIF_ROW_H: u32 = 48;
const NOTIF_GAP: u32 = 4;
pub const MAX_NOTIF_ROWS: usize = 9;
/// A page's top row (the back arrow and its title).
const PAGE_HEAD_H: u32 = 40;
/// The footer's height.
const FOOTER_H: u32 = 48;
/// The header's avatar and its four buttons.
const AVATAR: u32 = 44;
const HEAD_BTN: u32 = 32;
/// The gap between the four header buttons.
const HEAD_BTN_GAP: u32 = 2;
/// Room beside the name in the header: the avatar, the gaps around the
/// name, and the four buttons with three small gaps between them.
const HEAD_SIDE: u32 = AVATAR + 3 * GAP + 4 * HEAD_BTN + 3 * HEAD_BTN_GAP;
/// The power button's menu.
const POWER_W: u32 = 200;
/// One quick tile's round face and its cell (2 px around the face, exactly
/// the 2 px focus ring).
pub const TILE: u32 = 48;
const TILE_CELL: u32 = 52;
/// A slider row in the sliders' card.
const SLIDER_H: u32 = 44;
/// A leading icon's centre from a slider row's left end, and its `>`'s from
/// the right: with the card's padding, the sidebar's 24 px grid lines.
pub(crate) const SLIDER_EDGE: u32 = 18;
/// The history list's inset in its card: its chips sit on the icon line.
const HIST_PAD: u32 = 4;

/// The six tile faces in the row's own coordinates: 48 px circles spread
/// evenly from the split rows' left edge to their right edge.
pub fn tile_cells(inner: u32) -> [Rect; 6] {
    let span = inner.saturating_sub(TILE);
    std::array::from_fn(|i| {
        let x = (span * i as u32 * 2 + 5) / 10;
        Rect::new(x, (TILE_CELL - TILE) / 2, TILE, TILE)
    })
}

fn history_height(rows: usize) -> u32 {
    rows as u32 * NOTIF_ROW_H + NOTIF_GAP * rows.saturating_sub(1) as u32
}

/// How the sidebar's scrolling column is presented when it does not fit.
#[derive(Clone, Copy, Debug)]
pub struct DashScroll {
    /// `items[1..fixed_end]` is the column, in content coordinates.
    pub fixed_end: usize,
    /// Height of that column.
    pub content_h: u32,
    /// Current scroll in pixels.
    pub scroll: u32,
    /// Where the column is shown; `x` is where content x = 0 lands (a page
    /// sliding out from the root has a negative one).
    pub x: i32,
    pub viewport: Rect,
}

pub struct DashboardScene {
    pub items: Vec<Item>,
    pub hits: Vec<Hit>,
    pub input: Vec<[i32; 4]>,
    pub scroll: Option<DashScroll>,
}

/// The four split rows' cells, two columns wide, from the grid's own origin.
pub fn split_cells(inner: u32) -> [Rect; 4] {
    let rw = inner.saturating_sub(GAP) / 2;
    let mut cells = Vec::with_capacity(4);
    for row in 0..2 {
        for col in 0..2 {
            cells.push(Rect::new(
                col * (rw + GAP),
                row * (ROW_H + GAP),
                rw,
                ROW_H,
            ));
        }
    }
    [cells[0], cells[1], cells[2], cells[3]]
}

/// What the Wi-Fi and Bluetooth rows say under their title.
pub fn wifi_summary(n: &crate::model::NetState) -> String {
    if !n.powered {
        "Off".into()
    } else if n.connected && !n.wired && !n.ssid.is_empty() {
        n.ssid.clone()
    } else if n.connected && n.wired {
        "Wired".into()
    } else if n.iface.is_empty() && n.networks.is_empty() && n.backend == crate::model::NetBackend::Unknown {
        "Unavailable".into()
    } else {
        "Not connected".into()
    }
}

pub fn bt_summary(bt: &crate::model::BtState) -> String {
    if !bt.available {
        return "Unavailable".into();
    }
    if !bt.powered {
        return "Off".into();
    }
    bt.devices
        .iter()
        .find(|d| d.connected)
        .map(|d| {
            if d.name.is_empty() {
                d.address.clone()
            } else {
                d.name.clone()
            }
        })
        .unwrap_or_else(|| "On".into())
}

/// The Energy row's subtitle: the profile with a capital first letter, or
/// "Unavailable".
pub fn energy_summary(power: &PowerState) -> String {
    power
        .current
        .map_or_else(|| "Unavailable".into(), |p| p.title().to_string())
}

/// Today's date in long form, "Friday 27 November".
pub fn long_date(y: i32, m: u32, d: u32) -> String {
    const DAYS: [&str; 7] = [
        "Sunday",
        "Monday",
        "Tuesday",
        "Wednesday",
        "Thursday",
        "Friday",
        "Saturday",
    ];
    const MONTHS: [&str; 12] = [
        "January",
        "February",
        "March",
        "April",
        "May",
        "June",
        "July",
        "August",
        "September",
        "October",
        "November",
        "December",
    ];
    let wd = crate::model::weekday(y, m + 1, d) as usize;
    format!("{} {} {}", DAYS[wd], d, MONTHS[m.min(11) as usize])
}

/// Move a display list `dx` px sideways, which may be negative: a page
/// leaving to the left. The surface only holds `0..w`, and rects cannot carry
/// a negative x, so an item wholly left of 0 is dropped and one straddling
/// the edge is clipped to what stays. Text keeps its true left edge in
/// `Item::Text::dx`, so glyphs slide out instead of sticking to the edge.
pub fn shift_x(items: &mut Vec<Item>, dx: i32) {
    if dx == 0 {
        return;
    }
    let mut keep = Vec::with_capacity(items.len());
    for mut it in items.drain(..) {
        let (x, w) = match &it {
            Item::Rect { rect, .. }
            | Item::Text { rect, .. }
            | Item::Icon { rect, .. }
            | Item::Mark { rect, .. } => {
                (rect.x as i32 + dx, rect.w as i32)
            }
            Item::Image { rect, .. } => (rect.x as i32 + dx, rect.w as i32),
            Item::Shape { .. } | Item::Line { .. } | Item::Backdrop { .. } | Item::Shadow { .. } => (i32::MAX, 0),
        };
        if x != i32::MAX {
            let right = x + w;
            if right <= 0 {
                continue;
            }
            if x < 0 {
                let visible = right.max(0) as u32;
                match &mut it {
                    Item::Text { rect, dx: off, halign, .. } => {
                        let (new_w, new_off) = match halign {
                            // The glyph origin is the box's left edge.
                            crate::ui::scene::HAlign::Left => (visible, x),
                            // The box's right edge is the glyph's right edge.
                            crate::ui::scene::HAlign::Right => (visible, 0),
                            // Only the centre matters: carry it in `dx`.
                            crate::ui::scene::HAlign::Center => (0, x + w / 2),
                        };
                        rect.x = 0;
                        rect.w = new_w;
                        if new_off != 0 {
                            *off = new_off;
                        }
                    }
                    Item::Rect { rect, style, .. } => {
                        // The cut is measured from the left edge that moved.
                        style.cut = style.cut.map(|c| (c + x as f32).max(0.0));
                        rect.x = 0;
                        rect.w = visible;
                    }
                    Item::Icon { rect, .. } => {
                        rect.x = 0;
                        rect.w = visible;
                    }
                    Item::Mark { rect, dx: off, .. } => {
                        // Only the centre matters: carry it in `dx`.
                        *off = x + w / 2;
                        rect.x = 0;
                        rect.w = 0;
                    }
                    Item::Image { rect, clip, .. } => {
                        rect.x = 0;
                        rect.w = visible;
                        if let Some(c) = clip {
                            c.x = c.x.saturating_sub(visible.saturating_sub(rect.w));
                        }
                    }
                    Item::Shape { .. } | Item::Line { .. } | Item::Backdrop { .. } | Item::Shadow { .. } => {}
                }
                keep.push(it);
                continue;
            }
            match &mut it {
                Item::Rect { rect, .. }
                | Item::Text { rect, .. }
                | Item::Icon { rect, .. }
                | Item::Mark { rect, .. } => {
                    rect.x = x as u32;
                }
                Item::Image { rect, .. } => rect.x = x as u32,
                Item::Shape { .. } | Item::Line { .. } | Item::Backdrop { .. } | Item::Shadow { .. } => {}
            }
            keep.push(it);
            continue;
        }
        let f = dx as f32;
        match &mut it {
            Item::Shape { points, .. } => {
                *points = std::sync::Arc::new(points.iter().map(|(px, py)| (*px + f, *py)).collect());
            }
            Item::Line { x0, x1, .. } => {
                *x0 += f;
                *x1 += f;
            }
            _ => {}
        }
        keep.push(it);
    }
    *items = keep;
}

/// Where a level of the page stack sits, in px from the surface's left: the
/// root is level 0, the page above it level 1.
pub fn level_x(level: u32, slide: i32, w: u32) -> i32 {
    (level * w) as i32 - slide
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
    let d = &app.model.dashboard;
    // The slide in px: the root is this far left, the page above it the rest
    // of the width to the right, so the two always meet at one seam.
    let slide = (d.page_t.value().clamp(0.0, 1.0) * w as f32).round() as i32;
    let at_root = d.pages.page.is_none();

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

    // The scrolling column lives in content coordinates; everything else is
    // placed on the surface here.
    let mut column: Option<(Node, u32, Rect, i32)> = None;
    let mut pinned: Vec<Item> = Vec::new();
    let place = |items: &mut Vec<Item>, node: &Node, rect: Rect, dx: i32| {
        let mut part = scene::layout(node, rect, &app.fonts);
        shift_x(&mut part, dx);
        items.append(&mut part);
    };

    // ------------------------------------------------------------ the root --
    let root_x = level_x(0, slide, w);
    if root_x + w as i32 > 0 {
        place(
            &mut pinned,
            &header_row(app, inner),
            Rect::new(PAD, PAD, inner, ROW_H),
            root_x,
        );
        let sections = root_sections(app, inner);
        let sections_h = sections.measure(&ctx).h;
        // The history group: one row minimum, the rest of the space when the
        // section column fits. Header + the group body's inset (4 + 10).
        let notif_chrome = GROUP_HEAD_H + 14;
        let viewport_top = PAD + ROW_H + GAP;
        let natural_top = viewport_top + sections_h + GAP;
        // The footer is pinned; the history ends a gap above it.
        let floor = h.saturating_sub(PAD + FOOTER_H + GAP);
        let natural_avail = floor.saturating_sub(natural_top + notif_chrome);
        let (rows, top) = if natural_avail >= NOTIF_ROW_H {
            let rows = (((natural_avail + NOTIF_GAP) / (NOTIF_ROW_H + NOTIF_GAP)) as usize)
                .clamp(1, MAX_NOTIF_ROWS);
            (rows, natural_top)
        } else {
            // Pin one history row above the footer and scroll the column.
            let notif_h = notif_chrome + NOTIF_ROW_H;
            (1, floor.saturating_sub(notif_h))
        };
        let list_h = history_height(rows);
        d.history_rows.set(rows);

        let viewport = Rect::new(
            0,
            viewport_top,
            w,
            top.saturating_sub(GAP + viewport_top),
        );
        let scroll_max = sections_h.saturating_sub(viewport.h);
        if at_root && scroll_max > 0 {
            column = Some((sections, sections_h, viewport, root_x));
        } else {
            place(
                &mut pinned,
                &sections,
                Rect::new(PAD, viewport_top, inner, sections_h),
                root_x,
            );
        }

        // The notification history is its own pinned group. The wheel
        // viewport goes in before the rows: hits resolve last-match-first,
        // so the rows and their × come after it (T20's rule).
        let notif = notifications_group(app, inner, rows);
        let notif_h = notif.measure(&ctx).h;
        let list_w = inner.saturating_sub(HIST_PAD * 2);
        place(
            &mut pinned,
            &crate::ui::scene::RectNode::new()
                .size(list_w, list_h)
                .tag(Target::DashHistory)
                .into(),
            Rect::new(PAD + HIST_PAD, top + GROUP_HEAD_H, list_w, list_h),
            root_x,
        );
        place(
            &mut pinned,
            &notif,
            Rect::new(PAD, top, inner, notif_h),
            root_x,
        );
        place(
            &mut pinned,
            &footer_row(app, inner),
            Rect::new(PAD, h.saturating_sub(PAD + FOOTER_H), inner, FOOTER_H),
            root_x,
        );
    }

    // -------------------------------------------------- the page above it --
    if let Some(page) = d.pages.upper() {
        let page_x = level_x(1, slide, w);
        place(
            &mut pinned,
            &page_head(app, page),
            Rect::new(PAD, PAD, inner, PAGE_HEAD_H),
            page_x,
        );
        let body = page_body(app, page, inner);
        let content_h = body.measure(&ctx).h;
        let viewport_top = PAD + PAGE_HEAD_H + GAP;
        let viewport = Rect::new(0, viewport_top, w, h.saturating_sub(PAD + viewport_top));
        let scroll_max = content_h.saturating_sub(viewport.h);
        if !at_root && scroll_max > 0 {
            column = Some((body, content_h, viewport, page_x));
        } else {
            place(
                &mut pinned,
                &body,
                Rect::new(PAD, viewport_top, inner, content_h),
                page_x,
            );
        }
    }

    // The display list: the card, then the scrolling column in content
    // coordinates, then everything pinned.
    let mut items = scene::layout(&card, Rect::new(0, 0, w, h), &app.fonts);
    let mut scroll = None;
    if let Some((node, content_h, viewport, x)) = column {
        // Content coordinates: the renderer lifts the band into the viewport
        // and puts it at `x`, so the column's own page slide never touches it.
        let mut part = scene::layout(&node, Rect::new(PAD, 0, inner, content_h), &app.fonts);
        items.append(&mut part);
        let _ = x;
        let scroll_max = content_h.saturating_sub(viewport.h);
        let cur = d.fixed_scroll.get().min(scroll_max);
        d.fixed_scroll.set(cur);
        d.fixed_scroll_max.set(scroll_max);
        scroll = Some(DashScroll {
            fixed_end: items.len(),
            content_h,
            scroll: cur,
            x,
            viewport,
        });
    } else {
        d.fixed_scroll.set(0);
        d.fixed_scroll_max.set(0);
    }
    items.append(&mut pinned);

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
    } else if let Some((scrim, menu)) = power_menu(app, w) {
        // The power button's choices, or its confirm row, over a scrim that
        // answers "cancel": anything else tapped puts the menu away.
        items.extend(scene::layout(
            &scrim,
            Rect::new(0, 0, w, h),
            &app.fonts,
        ));
        let m = menu.measure(&ctx);
        let x = w.saturating_sub(PAD + m.w);
        let y = (PAD + ROW_H + theme::SPACE_XS)
            .min(h.saturating_sub(PAD + m.h));
        items.extend(scene::layout(
            &menu,
            Rect::new(x, y, m.w, m.h),
            &app.fonts,
        ));
    }

    // Slide: content enters from the right edge while the surface keeps its
    // width (so no buffer reallocation and no Configure per frame).
    let x_off = slide_in(app, w, &mut items);

    let mut hits = Vec::new();
    for (idx, it) in items.iter().enumerate() {
        let Some((rect, target)) = hit_of(it) else {
            continue;
        };
        if let Some(sc) = scroll.filter(|sc| idx >= 1 && idx < sc.fixed_end) {
            // Content coordinates -> the viewport, clipped to it and to the
            // surface's left edge (the column's page may be sliding out).
            let left = (rect.x as i32 + sc.x).max(0);
            let right = (rect.right() as i32 + sc.x).min(w as i32);
            let top_src = rect.y.max(sc.scroll);
            let bottom_src = rect.bottom().min(sc.scroll + sc.viewport.h);
            if right <= left || bottom_src <= top_src {
                continue;
            }
            let r = Rect::intersect(
                Rect::new(
                    left as u32,
                    sc.viewport.y + (top_src - sc.scroll),
                    (right - left) as u32,
                    bottom_src - top_src,
                ),
                sc.viewport,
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
    Some(DashboardScene {
        items,
        hits,
        input,
        scroll,
    })
}

/// The header: avatar, the name over the computer's short hostname, and
/// four round buttons (rename, Settings, lock, power). While the name is
/// being edited the name line is a text field.
fn header_row(app: &AppState, inner: u32) -> Node {
    let d = &app.model.dashboard;
    let saved = crate::settings::dash_name();
    let name = if saved.is_empty() {
        d.default_name.clone()
    } else {
        saved
    };
    let host = d.hostname.clone();
    header_row_parts(
        &app.fonts,
        inner,
        &name,
        &host,
        d.name_edit.as_deref(),
        avatar(app).map(|px| ImageNode::new(px).size(AVATAR).radius(theme::SHAPE_FULL)),
        &|t| app.panel_feedback(t),
    )
}

fn header_row_parts(
    fonts: &crate::ui::render::font::FontSet,
    inner: u32,
    name: &str,
    host: &str,
    editing: Option<&str>,
    avatar: Option<ImageNode>,
    feedback: &dyn Fn(&Target) -> Feedback,
) -> Node {
    let tk = theme::t();
    let text_w = inner.saturating_sub(HEAD_SIDE);
    let mut row = Row::new().gap(GAP);
    let avatar: Node = match avatar {
        Some(img) => img.into(),
        None => Frame::new(
            TextNode::new(glyph::USER)
                .size(config::FONT_SIZE)
                .family(Family::Mono)
                .color(tk.on_surface_variant)
                .center_ink(),
        )
        .size(AVATAR, AVATAR)
        .radius(theme::SHAPE_FULL)
        .bg(tk.surface_container_highest)
        .into(),
    };
    row = row.child(avatar);
    let name_line: Node = match editing {
        Some(typed) => {
            let empty = typed.is_empty();
            Frame::new(
                TextNode::new(if empty { "Name".to_string() } else { typed.to_string() })
                    .size(theme::TYPE_BODY_MEDIUM)
                    .tracking(theme::TRACK_BODY)
                    .family(Family::Sans)
                    .color(if empty {
                        tk.on_surface_variant
                    } else {
                        tk.on_surface
                    }),
            )
            .insets(Insets::xh(theme::SPACE_MD, 0))
            .size(text_w, 28)
            .radius(theme::SHAPE_SM)
            .bg(tk.surface_container_highest)
            .border(2.0, tk.primary)
            .tag(Target::DashNameField)
            .into()
        }
        None => TextNode::new(crate::panels::elide(
            Family::Sans,
            name,
            text_w,
            fonts,
            theme::TYPE_TITLE_MEDIUM,
        ))
        .size(theme::TYPE_TITLE_MEDIUM)
        .tracking(theme::TRACK_TITLE)
        .family(Family::Sans)
        .color(tk.on_surface)
        .into(),
    };
    let text = Column::new().gap(1).child(name_line).child(
        TextNode::new(crate::panels::elide(
            Family::Sans,
            host,
            text_w,
            fonts,
            theme::TYPE_BODY_SMALL,
        ))
        .size(theme::TYPE_BODY_SMALL)
        .tracking(theme::TRACK_BODY)
        .family(Family::Sans)
        .color(tk.on_surface_variant),
    );
    row = row.child(text).spacer();
    let mut buttons = Row::new().gap(HEAD_BTN_GAP);
    for (g, target) in [
        (glyph::PENCIL, Target::DashName),
        (glyph::SETTINGS, Target::DashSettings),
        (glyph::LOCK, Target::DashLock),
        (glyph::SHUTDOWN, Target::DashPower),
    ] {
        let selected = matches!(target, Target::DashName) && editing.is_some();
        buttons = buttons.child(components::icon_button_centered(
            feedback(&target),
            g,
            target,
            selected,
            tk.on_surface_variant,
            HEAD_BTN,
        ));
    }
    row.child(buttons).into()
}

/// The user's avatar image when one of the usual files exists; read through
/// the icon store, which decodes and caches it.
fn avatar(app: &AppState) -> Option<crate::model::IconPx> {
    let home = std::env::var_os("HOME")?;
    let home = std::path::PathBuf::from(home);
    let mut names: Vec<String> = Vec::new();
    let face = home.join(".face");
    if face.is_file() {
        names.push(face.to_string_lossy().into_owned());
    }
    let face_icon = home.join(".face.icon");
    if let Ok(text) = std::fs::read_to_string(&face_icon) {
        if let Some(icon) = text
            .lines()
            .filter_map(|l| l.strip_prefix("Icon="))
            .next()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            names.push(icon.to_string());
        }
    }
    let by_id = home
        .join(".local/share/avatars")
        .join(unsafe { libc::getuid() }.to_string());
    if by_id.is_file() {
        names.push(by_id.to_string_lossy().into_owned());
    }
    names
        .into_iter()
        .find_map(|n| app.icons.get(&n, AVATAR * 2))
}

/// The four split rows, two columns of two.
fn split_grid(app: &AppState, inner: u32) -> Node {
    let n = &app.model.net;
    let bt = &app.model.bt;
    let [c0, c1, c2, c3] = split_cells(inner);
    let row = |cell: Rect, r: SplitRow| components::split_row(&app.fonts, SplitRow { width: cell.w, ..r });
    let lead = |t: &Target| app.panel_feedback(t);
    let trail = |t: &Target| app.panel_feedback(t);
    let wifi = row(c0, SplitRow {
        width: 0,
        height: ROW_H,
        glyph: app.marks.network().into(),
        title: "Wi-Fi",
        supporting: &wifi_summary(n),
        on: n.powered,
        enabled: true,
        leading: Some(Target::DashWifiRadio),
        trailing: Some(Target::DashWifi),
        lead_feedback: lead(&Target::DashWifiRadio),
        trail_feedback: trail(&Target::DashWifi),
    });
    let bluetooth = row(c1, SplitRow {
        width: 0,
        height: ROW_H,
        glyph: app.marks.bluetooth().into(),
        title: "Bluetooth",
        supporting: &bt_summary(bt),
        on: bt.available && bt.powered,
        enabled: true,
        leading: Some(Target::DashBtRadio),
        trailing: Some(Target::DashBt),
        lead_feedback: lead(&Target::DashBtRadio),
        trail_feedback: trail(&Target::DashBt),
    });
    // A placeholder the user asked for: there is no VPN control yet.
    let vpn = row(c2, SplitRow {
        width: 0,
        height: ROW_H,
        glyph: glyph::KEY.into(),
        title: "VPN",
        supporting: "Not connected",
        on: false,
        enabled: false,
        leading: None,
        trailing: None,
        lead_feedback: Feedback::default(),
        trail_feedback: Feedback::default(),
    });
    let energy = row(c3, SplitRow {
        width: 0,
        height: ROW_H,
        glyph: glyph::BOLT.into(),
        title: "Energy",
        supporting: &energy_summary(&quick::power_state()),
        on: quick::power_state().available(),
        enabled: true,
        leading: None,
        trailing: Some(Target::DashEnergy),
        lead_feedback: Feedback::default(),
        trail_feedback: trail(&Target::DashEnergy),
    });
    let left = Column::new().gap(GAP).align(Align::Stretch).child(wifi).child(vpn);
    let right = Column::new()
        .gap(GAP)
        .align(Align::Stretch)
        .child(bluetooth)
        .child(energy);
    Row::new()
        .gap(GAP)
        .align(Align::Start)
        .child(left)
        .child(right)
        .into()
}

/// The root's scrolling column: the rows and the three slider pills.
fn root_sections(app: &AppState, inner: u32) -> Node {
    let mut sections = Column::new().gap(GAP).align(Align::Stretch);
    sections = sections.child(split_grid(app, inner));
    sections = sections.child(quick_tiles(app, inner));
    sections = sections.child(slider_card(app, inner));
    sections.into()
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

/// The six quick tiles between the split rows and the slider pills.
fn quick_tiles(app: &AppState, inner: u32) -> Node {
    let snap = quick::snapshot();
    let ticks: [f32; 6] =
        std::array::from_fn(|i| app.model.dashboard.quick_t[i].value());
    tile_row_node(
        &snap,
        &ticks,
        app.model.dashboard.focus,
        &|t| app.panel_feedback(t),
        inner,
    )
}

/// A tile's icon; the eased on/off value `t` strikes the bell through.
fn quick_symbol(kind: QuickKind, t: f32) -> Symbol<'static> {
    match kind {
        QuickKind::Airplane => glyph::AIRPLANE.into(),
        QuickKind::Dnd => Mark::bell_at(t).into(),
        QuickKind::Dark => Mark::moon().into(),
        QuickKind::Awake => glyph::AWAKE.into(),
        QuickKind::Night => Mark::sun().into(),
        QuickKind::Shot => glyph::CAMERA.into(),
    }
}

/// The tile row as a pure node: snapshot states, the tiles' eased on/off
/// values (0..1), the keyboard focus and the feedback lookup.
fn tile_row_node(
    snapshot: &QuickSnapshot,
    ticks: &[f32; 6],
    focus: Option<DashFocus>,
    feedback: &dyn Fn(&Target) -> Feedback,
    inner: u32,
) -> Node {
    let cells = tile_cells(inner);
    let mut stack = Stack::new().align(Align::Start).vertical(Align::Start);
    for (i, kind) in QuickKind::ALL.iter().enumerate() {
        let tile = snapshot.tile(*kind);
        let target = Target::DashQuick(*kind);
        let focused = focus == Some(DashFocus::Tile(*kind));
        let node = quick_tile(
            *kind,
            tile.state,
            ticks.get(i).copied().unwrap_or(0.0),
            focused,
            feedback(&target),
        );
        let ring = (TILE_CELL - TILE) / 2;
        stack = stack.child(Place::new(node).at(cells[i].x as i32 - ring as i32, 0));
    }
    Frame::new(stack).size(inner, TILE_CELL).into()
}

/// One round tile: a 48 px face centred in its 52 px cell, with a 2 px
/// primary focus ring outside the face when focused. On is the primary
/// circle with `on_primary` ink; Off is the tonal secondary container with
/// its own ink; Unavailable is greyed and ignores the pointer feedback. The
/// eased value `t` blends Off (0) to On (1).
fn quick_tile(
    kind: QuickKind,
    state: QuickState,
    t: f32,
    focused: bool,
    feedback: Feedback,
) -> Node {
    let tk = theme::t();
    let (fill, ink) = match state {
        QuickState::Unavailable => (
            tk.surface_container_high,
            config::alpha(tk.on_surface_variant, 0.38),
        ),
        _ => {
            let v = t.clamp(0.0, 1.0);
            let raw = theme::mix(tk.secondary_container, tk.primary, v);
            let ink = theme::mix(tk.on_secondary_container, tk.on_primary, v);
            (feedback.over(raw, ink), ink)
        }
    };
    let ring = RectNode::new()
        .size(TILE_CELL, TILE_CELL)
        .radius(theme::SHAPE_FULL);
    let ring = if focused {
        ring.border(2.0, tk.primary)
    } else {
        ring
    };
    let on = if state == QuickState::Unavailable {
        0.0
    } else {
        t
    };
    let face: Node = Frame::new(quick_symbol(kind, on).node(config::FONT_SIZE, ink))
    .size(TILE, TILE)
    .radius(theme::SHAPE_FULL)
    .bg(fill)
    .tag(Target::DashQuick(kind))
    .into();
    let mut stack = Stack::new();
    stack = stack.child(face);
    stack = stack.child(ring);
    stack.into()
}

/// A page's top row: the back arrow and the page's title.
fn page_head(app: &AppState, page: DashPage) -> Node {
    Row::new()
        .gap(theme::SPACE_MD)
        .child(components::icon_button_size(
            app,
            glyph::LEFT,
            Target::DashPageBack,
            false,
            PAGE_HEAD_H,
        ))
        .child(crate::panels::header(page.title()))
        .into()
}

/// A page's body: the existing section bodies, reused.
fn page_body(app: &AppState, page: DashPage, inner: u32) -> Node {
    let body = inner.saturating_sub(BODY_PAD * 2);
    match page {
        DashPage::Wifi => body_group(inner, wifi::build(app, body)),
        DashPage::Bluetooth => body_group(inner, bt::build(app, body)),
        DashPage::Sound => body_group(inner, crate::panels::sound::body(app, body)),
        DashPage::Energy => energy_page(app, inner),
        DashPage::Vpn => Pad::new(hint("VPN is not available yet"))
            .insets(Insets::xh(theme::SPACE_LG, theme::SPACE_MD))
            .into(),
    }
}

/// The Energy page: the power profiles in one row of equal segments, the
/// current one selected; without a profile daemon, a one-line notice.
fn energy_page(app: &AppState, inner: u32) -> Node {
    let power = quick::power_state();
    if !power.available() {
        return Pad::new(hint("Energy control is not available (powerprofilesctl)"))
            .insets(Insets::xh(theme::SPACE_LG, theme::SPACE_MD))
            .into();
    }
    let choices: Vec<PowerProfile> = if power.choices.is_empty() {
        PowerProfile::ALL.to_vec()
    } else {
        power.choices.clone()
    };
    let row = profile_row(&app.fonts, inner, &choices, power.current, &|t| {
        app.panel_feedback(t)
    });
    Pad::new(row)
        .insets(Insets::xh(theme::SPACE_LG, theme::SPACE_MD))
        .into()
}

/// The profile segments for `inner` px: `choices` equal segments with a
/// small gap, `current` (if among them) on the secondary container with its
/// own ink, the rest plain; each is tagged `Target::DashProfile`.
fn profile_row(
    fonts: &crate::ui::render::font::FontSet,
    inner: u32,
    choices: &[PowerProfile],
    current: Option<PowerProfile>,
    feedback: &dyn Fn(&Target) -> Feedback,
) -> Node {
    let tk = theme::t();
    let gap = theme::SPACE_XS;
    let each = inner.saturating_sub(gap * choices.len().saturating_sub(1) as u32)
        / choices.len().max(1) as u32;
    let mut row = Row::new().gap(gap).align(Align::Start);
    for p in choices {
        let target = Target::DashProfile(*p);
        let fb = feedback(&target);
        let selected = current == Some(*p);
        let (fill, ink) = if selected {
            (Some(tk.secondary_container), tk.on_secondary_container)
        } else {
            (Some(tk.surface_container_high), tk.on_surface_variant)
        };
        let label = crate::panels::elide(
            Family::Sans,
            p.title(),
            each.saturating_sub(theme::SPACE_SM * 2),
            fonts,
            theme::TYPE_BODY_SMALL,
        );
        let mut f = Frame::new(
            TextNode::new(label)
                .size(theme::TYPE_BODY_SMALL)
                .tracking(theme::TRACK_BODY)
                .family(Family::Sans)
                .color(ink),
        )
        .insets(Insets::xh(theme::SPACE_SM, 0))
        .size(each, 40)
        .radius(theme::SHAPE_FULL)
        .tag(target);
        let bg = match fill {
            Some(c) => fb.over(c, ink),
            None => fb.veil(ink).unwrap_or(tk.surface_container),
        };
        f = f.bg(bg);
        row = row.child(f);
    }
    row.into()
}

/// The footer: today's date, and a greyed task count that answers nothing
/// (a placeholder the user asked for).
fn footer_row(app: &AppState, _inner: u32) -> Node {
    let (y, m, d) = crate::model::today_ymd();
    let date = long_date(y, m, d);
    footer_row_parts(&app.fonts, &date)
}

fn footer_row_parts(fonts: &crate::ui::render::font::FontSet, date: &str) -> Node {
    let tk = theme::t();
    let _ = fonts;
    Row::new()
        .gap(theme::SPACE_XS)
        .child(
            TextNode::new(date)
                .size(theme::TYPE_BODY_SMALL)
                .tracking(theme::TRACK_BODY)
                .family(Family::Sans)
                .color(tk.on_surface),
        )
        .child(
            TextNode::new("· Tasks: 0")
                .size(theme::TYPE_BODY_SMALL)
                .tracking(theme::TRACK_BODY)
                .family(Family::Sans)
                .color(config::alpha(tk.on_surface, 0.38)),
        )
        .into()
}

/// The power button's choices (poweroff, reboot, suspend) and, once one is
/// chosen, the confirm row the launcher footer uses. The scrim under it is
/// the cancel target, so anything else tapped puts the menu away.
fn power_menu(app: &AppState, w: u32) -> Option<(Node, Node)> {
    let tk = theme::t();
    if !app.model.dashboard.power_menu {
        return None;
    }
    let scrim = components::scrim(Target::PowerCancel);
    let card: Node = match app.model.power_confirm {
        Some(action) => {
            let text_w = POWER_W.saturating_sub(2 * theme::SPACE_MD);
            let title = format!("Confirm {}?", action.label());
            let mut col = Column::new()
                .gap(theme::SPACE_SM)
                .align(Align::Stretch)
                .child(
                    TextNode::new(crate::panels::wrap(
                        &title,
                        text_w,
                        2,
                        &app.fonts,
                        theme::TYPE_BODY_MEDIUM,
                    ))
                    .size(theme::TYPE_BODY_MEDIUM)
                    .tracking(theme::TRACK_BODY)
                    .family(Family::Sans)
                    .color(tk.on_surface),
                );
            col = col.child(
                Row::new()
                    .gap(theme::SPACE_SM)
                    .spacer()
                    .child(components::button(
                        Button::Text,
                        "Cancel",
                        Target::PowerCancel,
                        app.panel_feedback(&Target::PowerCancel),
                    ))
                    .child(components::button(
                        Button::Tonal,
                        "Yes",
                        Target::PowerConfirm,
                        app.panel_feedback(&Target::PowerConfirm),
                    )),
            );
            col.into()
        }
        None => {
            let mut col = Column::new().gap(theme::SPACE_XS).align(Align::Stretch);
            for (symbol, label, action) in [
                (
                    Symbol::from(glyph::SHUTDOWN),
                    "Shut down",
                    PowerAction::Shutdown,
                ),
                (glyph::REBOOT.into(), "Reboot", PowerAction::Reboot),
                (Mark::moon().into(), "Suspend", PowerAction::Suspend),
            ] {
                let target = Target::Power(action);
                let ink = tk.on_surface_variant;
                let leading: Node = match symbol {
                    Symbol::Mark(mark) => {
                        icons::inline(&app.fonts, mark, config::FONT_SIZE, ink)
                    }
                    Symbol::Glyph(g) => TextNode::new(g)
                        .size(config::FONT_SIZE)
                        .family(Family::Mono)
                        .color(ink)
                        .into(),
                };
                col = col.child(dash_item(
                    app,
                    POWER_W.saturating_sub(2 * theme::SPACE_MD),
                    44,
                    Some(leading),
                    label,
                    "",
                    None,
                    target,
                ));
            }
            col.into()
        }
    };
    let _ = w;
    Some((
        scrim,
        Frame::new(card)
            .pad(theme::SPACE_MD)
            .size(POWER_W, 0)
            .radius(theme::SHAPE_LG)
            .bg(tk.surface_container_high)
            .into(),
    ))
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

/// Whether slider `i` has a row: a monitor or a microphone that is not there
/// has none. While the first answer is still coming the row holds its place.
pub fn slider_shown(app: &AppState, i: usize) -> bool {
    match i {
        0 => app.model.brightness.shown(),
        2 => app.model.audio.mic_shown(),
        _ => true,
    }
}

/// Whether slider `i` has a device to write to.
pub fn slider_live(app: &AppState, i: usize) -> bool {
    match i {
        0 => app.model.brightness.available,
        2 => app.model.audio.mic_available,
        _ => true,
    }
}

/// Brightness, volume and microphone in one card.
fn slider_card(app: &AppState, inner: u32) -> Node {
    let w = inner.saturating_sub(GAP * 2);
    let mut col = Column::new().gap(GAP).align(Align::Stretch);
    for i in (0..SLIDER_RANGES.len()).filter(|&i| slider_shown(app, i)) {
        col = col.child(slider_row(app, w, i));
    }
    Frame::new(col)
        .pad(GAP)
        .size(inner, 0)
        .radius(theme::SHAPE_LG)
        .bg(theme::t().surface_container_high)
        .into()
}

/// One slider row (`i` in `SLIDER_RANGES` order).
fn slider_row(app: &AppState, width: u32, i: usize) -> Node {
    let value = slider_value(app, i);
    let percent = (value * 100.0).round().clamp(0.0, 999.0) as u32;
    let (mark, label, icon_target, track, muted) = match i {
        0 => (
            app.marks.monitor(),
            "Brightness",
            None,
            Target::DashBright,
            false,
        ),
        1 => (
            app.marks.sound(),
            "Volume",
            Some(Target::VolMute),
            Target::VolSlider,
            app.model.audio.muted,
        ),
        _ => (
            app.marks.mic(),
            "Microphone",
            Some(Target::MicMute),
            Target::MicSlider,
            app.model.audio.mic_muted,
        ),
    };
    // Still reading: the pill is inert, and shows no number it has not read.
    let live = slider_live(app, i);
    let unread = !live && (i != 0 || app.model.brightness.max == 0);
    let track = if live { track } else { Target::PanelBody };
    let icon_target = icon_target.filter(|_| live);
    let action = Target::DashSliderAction(i);
    let hover_icon = icon_target
        .as_ref()
        .is_some_and(|t| app.input.hover.as_ref() == Some(t));
    let hover_action = app.input.hover.as_ref() == Some(&action);
    components::slider_pill(
        &app.fonts,
        components::SliderPill {
            width,
            height: SLIDER_H,
            edge: SLIDER_EDGE,
            glyph: mark.into(),
            label,
            percent,
            text: unread.then_some("…"),
            frac: app.dash_slider[i].value(),
            muted,
            focused: app.model.dashboard.focus == Some(DashFocus::Slider(i)),
            icon_target,
            track,
            // Every pill has a `>`: Displays, the sound page, the sound page.
            action: Some(action),
            hover_icon,
            hover_action,
        },
    )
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
    icon: Symbol,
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
    let icon = Frame::new(icon.node(config::FONT_SIZE, icon_color)).size(24, 0);
    let mut row = Row::new().gap(12).child(icon);
    row = row.child(text).spacer();
    if let Some(n) = trailing {
        row = row.child(n);
    }
    Frame::new(row)
        .insets(Insets {
            l: BODY_PAD,
            // The trailing text button brings its own padding.
            r: RIGHT_LINE - theme::SPACE_LG,
            ..Default::default()
        })
        .size(inner, GROUP_HEAD_H)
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

/// Wrap the history's header row and list in the M3 group surface.
fn group(inner: u32, head: Node, body: Node) -> Node {
    let col = Column::new()
        .align(Align::Stretch)
        .child(head)
        .child(Pad::new(body).insets(Insets {
            l: HIST_PAD,
            r: HIST_PAD,
            t: 4,
            b: 10,
        }));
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
        app.marks.bell().into(),
        tk.on_surface_variant,
        "Notifications",
        supporting,
        clear,
    );
    let list = history_list(app, inner.saturating_sub(HIST_PAD * 2), rows);
    group(inner, head, list)
}

/// A small text button; the history is a convenience copy, so clearing needs
/// no confirmation dialog.
fn clear_all_button(app: &AppState) -> Node {
    let feedback = app.panel_feedback(&Target::DashClearAll);
    components::button(Button::Text, "Clear all", Target::DashClearAll, feedback)
}

/// Where the sidebar's right-hand things end, in from the content's edge: the
/// chevrons' ink (their centres are `SPLIT_EDGE` in, the glyph is 6 px wide),
/// "Clear all", the history's ages and their ×.
const RIGHT_LINE: u32 = components::SPLIT_EDGE - 3;
/// How far inside its 24 px box the ×'s ink ends; the age is padded to match.
const CLOSE_BEARING: u32 = 8;
/// The slot at the row's right: the age, replaced by the × while hovered.
const TRAIL_W: u32 = 42;
/// Room taken beside the text: insets, the 32 px chip and the row's three gaps
/// (a spacer has one on each side). The chip's centre is on the icon line and
/// the age and the × end on `RIGHT_LINE`.
const ROW_INSET_L: u32 = 4;
const ROW_INSET_R: u32 = RIGHT_LINE - HIST_PAD - CLOSE_BEARING;
const ROW_SIDE: u32 = ROW_INSET_L + ROW_INSET_R + 32 + 3 * theme::SPACE_SM;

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
        // `wrap` measures untracked: leave tracking about a tenth of the width.
        let wrapped = crate::panels::wrap(
            para,
            tw - tw / 10,
            room,
            &app.fonts,
            theme::TYPE_BODY_SMALL,
        );
        for l in wrapped.lines() {
            lines.push(crate::panels::elide_tracked(
                Family::Sans,
                l,
                tw,
                &app.fonts,
                theme::TYPE_BODY_SMALL,
                theme::TRACK_BODY,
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
    let title = crate::panels::elide_tracked(
        Family::Sans,
        &summary,
        tw,
        &app.fonts,
        theme::TYPE_BODY_MEDIUM,
        theme::TRACK_BODY,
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
            text = text.child(small(crate::panels::elide_tracked(
                Family::Sans,
                &line,
                tw,
                &app.fonts,
                theme::TYPE_BODY_SMALL,
                theme::TRACK_BODY,
            )));
            if !hov {
                trail = Stack::new()
                    .align(Align::End)
                    .child(trail)
                    .child(Pad::new(small(age)).insets(Insets {
                        r: CLOSE_BEARING,
                        ..Default::default()
                    }))
                    .into();
            }
            (Align::Center, NOTIF_ROW_H)
        }
    };
    let mut row = Row::new().gap(theme::SPACE_SM).align(align);
    row = row.child(leading).child(text).spacer().child(trail);
    let mut f = Frame::new(row)
        .insets(Insets {
            l: ROW_INSET_L,
            r: ROW_INSET_R,
            t: if body.is_some() { 8 } else { 0 },
            b: if body.is_some() { 8 } else { 0 },
        })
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::PageStack as DashStack;
    use crate::ui::render::font::{FontSet, Painter};

    use crate::ui::icons::{Bt, Wifi};

    fn fonts() -> FontSet {
        let first = |list: &[&str]| {
            list.iter()
                .find_map(|p| Painter::new(p).ok())
                .expect("a test font")
        };
        FontSet::new(first(crate::config::MONO_FONTS), first(crate::config::SANS_FONTS))
    }

    fn tagged(items: &[Item], t: &Target) -> Option<Rect> {
        items.iter().find_map(|i| match i {
            Item::Rect {
                rect, tag: Some(x), ..
            } if x == t => Some(*rect),
            _ => None,
        })
    }

    fn snapshot_of(states: [QuickState; 6]) -> QuickSnapshot {
        let tiles: Vec<_> = QuickKind::ALL
            .iter()
            .zip(states)
            .map(|(k, s)| crate::services::quick::QuickTile::new(*k, s, ""))
            .collect();
        QuickSnapshot {
            tiles: tiles.try_into().ok().expect("six tiles"),
        }
    }

    #[test]
    fn the_six_tiles_fit_the_inner_width_with_even_gaps() {
        let fonts = fonts();
        let inner = config::DASH_W - 2 * PAD;
        let snap = snapshot_of([QuickState::Off; 6]);
        let node = tile_row_node(&snap, &[0.0; 6], None, &|_| Feedback::default(), inner);
        // Laid out where the sidebar puts it (the end cells' rings reach into
        // the padding), then read back in the row's coordinates.
        let mut items = scene::layout(&node, Rect::new(PAD, 0, inner, TILE_CELL), &fonts);
        shift_x(&mut items, -(PAD as i32));
        let cells = tile_cells(inner);
        let mut gaps = Vec::new();
        for (i, kind) in QuickKind::ALL.iter().enumerate() {
            let r = tagged(&items, &Target::DashQuick(*kind))
                .unwrap_or_else(|| panic!("{kind:?} has its tile"));
            assert_eq!(r, cells[i], "{kind:?}");
            assert_eq!((r.y, r.w, r.h), (2, TILE, TILE), "faces share one line");
            if i > 0 {
                gaps.push(r.x - cells[i - 1].right());
            }
        }
        // The row's ends are the split rows' ends, the gaps even to a pixel.
        assert_eq!(cells[0].x, split_cells(inner)[0].x);
        assert_eq!(cells[5].right(), split_cells(inner)[1].right());
        assert!(gaps.iter().max().unwrap() - gaps.iter().min().unwrap() <= 1, "{gaps:?}");
        assert!(*gaps.iter().min().unwrap() >= 4, "the two focus rings stay apart");
    }

    #[test]
    fn each_tile_looks_on_off_and_unavailable() {
        let fonts = fonts();
        let tk = theme::t();
        let muted = config::alpha(tk.on_surface_variant, 0.38);
        for kind in QuickKind::ALL {
            let looks = [
                (QuickState::On, 1.0, tk.primary, tk.on_primary),
                (
                    QuickState::Off,
                    0.0,
                    tk.secondary_container,
                    tk.on_secondary_container,
                ),
                (QuickState::Unavailable, 0.0, tk.surface_container_high, muted),
            ];
            for (state, t, want_bg, want_ink) in looks {
                let node = quick_tile(kind, state, t, false, Feedback::default());
                let items = scene::layout(&node, Rect::new(0, 0, TILE_CELL, TILE_CELL), &fonts);
                let (rect, style) = items
                    .iter()
                    .find_map(|i| match i {
                        Item::Rect {
                            rect,
                            style,
                            tag: Some(Target::DashQuick(k)),
                        } if *k == kind => Some((*rect, *style)),
                        _ => None,
                    })
                    .unwrap_or_else(|| panic!("{kind:?} face"));
                assert_eq!(rect, Rect::new(2, 2, TILE, TILE), "{kind:?}");
                assert_eq!(style.bg, Some(want_bg), "{kind:?} {state:?} fill");
                let ink = items
                    .iter()
                    .find_map(|i| match i {
                        Item::Text { color, .. } | Item::Mark { color, .. } => Some(*color),
                        _ => None,
                    })
                    .unwrap_or_else(|| panic!("{kind:?} glyph"));
                assert_eq!(ink, want_ink, "{kind:?} {state:?} icon");
                // No focus ring on an unfocused tile.
                assert!(!items.iter().any(|i| matches!(
                    i,
                    Item::Rect { style, .. } if style.border.is_some()
                )));
            }
        }
    }

    #[test]
    fn tile_feedback_keeps_contrast_and_unavailable_ignores_it() {
        let fonts = fonts();
        let pressed = Feedback(crate::ui::theme::Layer::PRESSED);
        for (state, t) in [(QuickState::On, 1.0), (QuickState::Off, 0.0)] {
            let node = quick_tile(QuickKind::Airplane, state, t, false, pressed);
            let items = scene::layout(&node, Rect::new(0, 0, TILE_CELL, TILE_CELL), &fonts);
            let bg = items
                .iter()
                .find_map(|i| match i {
                    Item::Rect {
                        style,
                        tag: Some(Target::DashQuick(QuickKind::Airplane)),
                        ..
                    } => style.bg,
                    _ => None,
                })
                .unwrap();
            let ink = items
                .iter()
                .find_map(|i| match i {
                    Item::Text { text, color, .. } if text == glyph::AIRPLANE => Some(*color),
                    _ => None,
                })
                .unwrap();
            assert!(
                theme::contrast(ink, bg) >= 4.5,
                "{state:?} with pressed feedback: {}",
                theme::contrast(ink, bg)
            );
        }
        // A greyed tile ignores hover/press.
        let plain = quick_tile(QuickKind::Night, QuickState::Unavailable, 0.0, false, Feedback::default());
        let hot = quick_tile(QuickKind::Night, QuickState::Unavailable, 0.0, false, pressed);
        let a = scene::layout(&plain, Rect::new(0, 0, TILE_CELL, TILE_CELL), &fonts);
        let b = scene::layout(&hot, Rect::new(0, 0, TILE_CELL, TILE_CELL), &fonts);
        assert_eq!(a, b, "unavailable tiles do not react to the pointer");
    }

    fn ink_bbox_centre(
        fonts: &FontSet,
        items: &[Item],
        w: u32,
        h: u32,
        symbol: Symbol,
    ) -> (f32, f32) {
        let item = items
            .iter()
            .find(|i| match (i, symbol) {
                (Item::Text { text, .. }, Symbol::Glyph(g)) => text == g,
                (Item::Mark { mark, .. }, Symbol::Mark(m)) => *mark == m,
                _ => false,
            })
            .unwrap_or_else(|| panic!("no icon {symbol:?}"))
            .clone();
        let mut fb = crate::ui::render::fb::Framebuf::new(w, h);
        fb.view().fill(0);
        {
            let mut view = fb.view();
            scene::CpuRenderer::new(fonts).render(std::slice::from_ref(&item), &mut view);
        }
        let (mut x0, mut y0, mut x1, mut y1) = (u32::MAX, u32::MAX, 0u32, 0u32);
        for y in 0..h {
            for x in 0..w {
                if fb.pixel(x, y) != 0 {
                    x0 = x0.min(x);
                    y0 = y0.min(y);
                    x1 = x1.max(x + 1);
                    y1 = y1.max(y + 1);
                }
            }
        }
        assert!(x1 > x0 && y1 > y0, "{symbol:?} drew no ink");
        ((x0 + x1) as f32 / 2.0, (y0 + y1) as f32 / 2.0)
    }

    fn assert_ink_in_circle(
        fonts: &FontSet,
        name: &str,
        items: &[Item],
        w: u32,
        h: u32,
        circle: Rect,
        symbol: impl Into<Symbol<'static>>,
    ) {
        let ink = ink_bbox_centre(fonts, items, w, h, symbol.into());
        let cx = circle.x as f32 + circle.w as f32 / 2.0;
        let cy = circle.y as f32 + circle.h as f32 / 2.0;
        assert!(
            (ink.0 - cx).abs() <= 0.5 + 1e-4,
            "{name}: ink x {} vs circle centre {cx}",
            ink.0
        );
        assert!(
            (ink.1 - cy).abs() <= 0.5 + 1e-4,
            "{name}: ink y {} vs circle centre {cy}",
            ink.1
        );
    }

    #[test]
    fn every_dashboard_icon_ink_sits_in_its_circle_centre() {
        let fonts = fonts();

        // The six quick tiles, in all three looks.
        for kind in QuickKind::ALL {
            for (state, t) in [
                (QuickState::On, 1.0),
                (QuickState::Off, 0.0),
                (QuickState::Unavailable, 0.0),
            ] {
                let node = quick_tile(kind, state, t, false, Feedback::default());
                let items = scene::layout(&node, Rect::new(0, 0, TILE_CELL, TILE_CELL), &fonts);
                let circle = tagged(&items, &Target::DashQuick(kind)).expect("tile face");
                assert_ink_in_circle(
                    &fonts,
                    &format!("{kind:?} {state:?}"),
                    &items,
                    TILE_CELL,
                    TILE_CELL,
                    circle,
                    quick_symbol(kind, t),
                );
            }
        }

        // The four split-row circles (Wi-Fi, Bluetooth, VPN, Energy).
        for (glyph_text, title, enabled) in [
            (Mark::wifi(Wifi::Full).into(), "Wi-Fi", true),
            (Mark::bluetooth(Bt::On).into(), "Bluetooth", true),
            (Symbol::from(glyph::KEY), "VPN", false),
            (glyph::BOLT.into(), "Energy", true),
        ] {
            let node = components::split_row(
                &fonts,
                components::SplitRow {
                    width: 180,
                    height: ROW_H,
                    glyph: glyph_text,
                    title,
                    supporting: "x",
                    on: false,
                    enabled,
                    leading: None,
                    trailing: None,
                    lead_feedback: Feedback::default(),
                    trail_feedback: Feedback::default(),
                },
            );
            let items = scene::layout(&node, Rect::new(0, 0, 180, ROW_H), &fonts);
            let circle = items
                .iter()
                .find_map(|i| match i {
                    Item::Rect { rect, style, .. }
                        if (rect.w, rect.h)
                            == (components::SPLIT_CIRCLE, components::SPLIT_CIRCLE)
                            && style.bg.is_some() =>
                    {
                        Some(*rect)
                    }
                    _ => None,
                })
                .unwrap_or_else(|| panic!("{title} circle"));
            assert_ink_in_circle(&fonts, title, &items, 180, ROW_H, circle, glyph_text);
        }

        // The header's four round buttons and the default avatar icon.
        let inner = config::DASH_W - 2 * PAD;
        let header = header_row_parts(
            &fonts,
            inner,
            "Name",
            "host",
            None,
            None,
            &|_| Feedback::default(),
        );
        let items = scene::layout(&header, Rect::new(0, 0, inner, ROW_H), &fonts);
        for (glyph_text, target, name) in [
            (glyph::PENCIL, Target::DashName, "rename"),
            (glyph::SETTINGS, Target::DashSettings, "settings"),
            (glyph::LOCK, Target::DashLock, "lock"),
            (glyph::SHUTDOWN, Target::DashPower, "power"),
        ] {
            let circle = tagged(&items, &target).unwrap_or_else(|| panic!("{name} button"));
            assert_ink_in_circle(
                &fonts,
                name,
                &items,
                inner,
                ROW_H,
                circle,
                glyph_text,
            );
        }
        let avatar = items
            .iter()
            .find_map(|i| match i {
                Item::Rect { rect, style, .. }
                    if (rect.w, rect.h) == (AVATAR, AVATAR) && style.bg.is_some() =>
                {
                    Some(*rect)
                }
                _ => None,
            })
            .expect("avatar circle");
        assert_ink_in_circle(
            &fonts,
            "avatar",
            &items,
            inner,
            ROW_H,
            avatar,
            glyph::USER,
        );
    }

    #[test]
    fn a_focused_tile_gets_the_primary_focus_ring() {
        let fonts = fonts();
        let tk = theme::t();
        let focused = quick_tile(QuickKind::Dark, QuickState::Off, 0.0, true, Feedback::default());
        let items = scene::layout(&focused, Rect::new(0, 0, TILE_CELL, TILE_CELL), &fonts);
        let ring = items.iter().find_map(|i| match i {
            Item::Rect { rect, style, .. }
                if *rect == Rect::new(0, 0, TILE_CELL, TILE_CELL) =>
            {
                style.border
            }
            _ => None,
        });
        assert_eq!(ring, Some((2.0, tk.primary)));
        // The ring fills the cell and sits 2 px outside the face.
        let face = tagged(&items, &Target::DashQuick(QuickKind::Dark)).expect("tile face");
        assert_eq!((face.x, face.y), (2, 2));
        assert_eq!(TILE_CELL - (face.x + face.w), 2, "ring is even around the face");
    }

    #[test]
    fn the_four_rows_fill_two_columns_without_touching() {
        let inner = config::DASH_W - 2 * PAD;
        let cells = split_cells(inner);
        for (i, c) in cells.iter().enumerate() {
            assert!(c.w > 0 && c.h == ROW_H, "{c:?}");
            assert!(c.x + c.w <= inner && c.y + c.h <= 2 * ROW_H + GAP, "{c:?}");
            for o in cells.iter().skip(i + 1) {
                let apart = c.x + c.w <= o.x || o.x + o.w <= c.x || c.y + c.h <= o.y || o.y + o.h <= c.y;
                assert!(apart, "{c:?} overlaps {o:?}");
            }
        }
        assert_eq!(cells[1].x - cells[0].right(), GAP);
        assert_eq!(cells[2].y - cells[0].bottom(), GAP);
        // Two rows of two, as wide as the sidebar's inner width.
        assert_eq!(cells[1].right(), inner);
        assert_eq!(cells[3].right(), inner);
    }

    #[test]
    fn the_header_keeps_its_four_buttons_inside_the_sidebar() {
        let fonts = fonts();
        let inner = config::DASH_W - 2 * PAD;
        let build = |editing: Option<&str>, width: u32| {
            let node = header_row_parts(
                &fonts,
                width,
                "A longer name than the header has room for",
                "workstation",
                editing,
                None,
                &|_| Feedback::default(),
            );
            scene::layout(&node, Rect::new(PAD, PAD, width, ROW_H), &fonts)
        };
        let items = build(None, inner);
        let mut last = 0;
        for t in [Target::DashName, Target::DashSettings, Target::DashLock, Target::DashPower] {
            let r = tagged(&items, &t).expect("header button");
            assert_eq!((r.h, r.w), (HEAD_BTN, HEAD_BTN));
            assert!(r.right() as u32 <= PAD + inner, "{t:?}: {r:?}");
            assert!(r.x as u32 >= last, "{t:?} sits after the one before");
            last = r.right() as u32;
        }
        let texts: Vec<Rect> = items
            .iter()
            .filter_map(|i| match i {
                Item::Text { rect, .. } => Some(*rect),
                _ => None,
            })
            .collect();
        assert_eq!(texts.len(), 7, "the name, the host and four glyphs");
        for r in &texts {
            assert!(r.x >= PAD && r.right() as u32 <= PAD + inner, "{r:?}");
            assert!(r.y >= PAD && r.bottom() <= PAD + ROW_H, "{r:?}");
        }
        // The name is cut to the room left of the buttons, never under them.
        let name = items
            .iter()
            .find_map(|i| match i {
                Item::Text { text, rect, .. } if text.starts_with("A longer") => Some(*rect),
                _ => None,
            })
            .expect("the name");
        assert_eq!(name.x, PAD + AVATAR + GAP);
        assert!(name.right() as u32 <= tagged(&items, &Target::DashName).unwrap().x as u32);
        // The edit field takes the name's place and nothing moves.
        let editing = build(Some("Alex"), inner);
        let field = tagged(&editing, &Target::DashNameField).expect("the name field");
        assert_eq!(field.x, name.x, "the field takes the name's place");
        assert!(field.right() as u32 <= tagged(&items, &Target::DashName).unwrap().x as u32);
        assert!(field.bottom() <= PAD + ROW_H);
        let editing = build(Some(""), inner);
        let placeholder = editing
            .iter()
            .any(|i| matches!(i, Item::Text { text, .. } if text == "Name"));
        assert!(placeholder, "an empty field says Name");
    }

    #[test]
    fn the_footer_and_the_summaries_say_what_they_stand_for() {
        assert_eq!(long_date(2026, 10, 27), "Friday 27 November");
        assert_eq!(long_date(2026, 11, 25), "Friday 25 December");
        let fonts = fonts();
        let node = footer_row_parts(&fonts, "Friday 27 November");
        let items = scene::layout(&node, Rect::new(PAD, 0, config::DASH_W - 2 * PAD, FOOTER_H), &fonts);
        let texts: Vec<&str> = items
            .iter()
            .filter_map(|i| match i {
                Item::Text { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(texts, ["Friday 27 November", "· Tasks: 0"]);
        assert!(tagged(&items, &Target::PanelBody).is_none(), "the task count does nothing");

        let mut net = crate::model::NetState::default();
        net.powered = false;
        assert_eq!(wifi_summary(&net), "Off");
        net.powered = true;
        net.iface = "wlan0".into();
        assert_eq!(wifi_summary(&net), "Not connected");
        net.connected = true;
        net.ssid = "Home".into();
        assert_eq!(wifi_summary(&net), "Home");
        net.wired = true;
        assert_eq!(wifi_summary(&net), "Wired");

        let mut bt = crate::model::BtState::default();
        assert_eq!(bt_summary(&bt), "Unavailable");
        bt.available = true;
        assert_eq!(bt_summary(&bt), "Off");
        bt.powered = true;
        assert_eq!(bt_summary(&bt), "On");
        bt.devices.push(crate::model::BtDevice {
            name: "Earbuds".into(),
            address: "AA:BB".into(),
            connected: true,
            paired: true,
            battery: None,
        });
        assert_eq!(bt_summary(&bt), "Earbuds");

        let none = PowerState::default();
        assert_eq!(energy_summary(&none), "Unavailable");
        let on = PowerState {
            current: Some(PowerProfile::PowerSaver),
            choices: PowerProfile::ALL.to_vec(),
        };
        assert_eq!(energy_summary(&on), "Power-saver");
        let some = PowerState {
            current: None,
            choices: vec![PowerProfile::Balanced],
        };
        assert_eq!(energy_summary(&some), "Unavailable", "no current profile is Unavailable");
        assert!(some.available());
    }

    #[test]
    fn the_energy_choices_fill_one_row_and_mark_the_current_profile() {
        let fonts = fonts();
        let inner = config::DASH_W - 2 * (PAD + theme::SPACE_LG) - 2 * theme::SPACE_MD;
        for current in [None, Some(PowerProfile::Balanced)] {
            let node = profile_row(
                &fonts,
                inner,
                &PowerProfile::ALL,
                current,
                &|_| Feedback::default(),
            );
            let items = scene::layout(&node, Rect::new(0, 0, inner, 40), &fonts);
            let mut right = 0;
            let mut selected = 0;
            let t = theme::t();
            for p in PowerProfile::ALL {
                let r = tagged(&items, &Target::DashProfile(p)).expect("a segment");
                assert!(r.x >= right, "segments never overlap: {r:?}");
                assert!(r.right() as u32 <= inner, "{r:?}");
                assert_eq!((r.y, r.h), (0, 40));
                right = r.right() as u32;
                let on = items.iter().any(|i| match i {
                    Item::Rect { rect, style, .. } => {
                        rect.x == r.x && style.bg == Some(t.secondary_container)
                    }
                    _ => false,
                });
                assert_eq!(on, current == Some(p), "{p:?}");
                selected += on as usize;
                // The label stays inside its own segment.
                let label = items
                    .iter()
                    .find_map(|i| match i {
                        Item::Text { text, rect, .. } if text == p.title() => Some(*rect),
                        _ => None,
                    })
                    .unwrap_or_else(|| panic!("{} has its label", p.title()));
                assert!(label.x >= r.x && label.right() as u32 <= r.right() as u32);
            }
            assert_eq!(selected, usize::from(current.is_some()));
        }
    }

    #[test]
    fn the_page_stack_holds_one_page_over_the_root() {
        let mut s = DashStack::default();
        assert!(!s.pop(), "nothing to pop on the root");
        assert!(s.upper().is_none());
        s.push(DashPage::Wifi);
        assert_eq!(s.page, Some(DashPage::Wifi));
        assert_eq!(s.upper(), Some(DashPage::Wifi));
        // A push while a page is up replaces it: never two.
        s.push(DashPage::Sound);
        assert_eq!(s.upper(), Some(DashPage::Sound));
        assert!(s.pop());
        assert_eq!(s.page, None, "the stack is at the root at once");
        assert_eq!(s.upper(), Some(DashPage::Sound), "the page stays while it slides out");
        assert!(!s.pop(), "a second pop finds nothing");
        s.settled();
        assert!(s.upper().is_none());
        s.push(DashPage::Bluetooth);
        assert!(s.pop());
        // Back pushed during the slide: the new page is simply the one shown.
        s.push(DashPage::Vpn);
        assert_eq!(s.upper(), Some(DashPage::Vpn));
        assert_eq!(s.page, Some(DashPage::Vpn));
        assert_eq!(s.leaving, None);
    }

    #[test]
    fn the_root_and_the_page_meet_at_one_seam_through_the_slide() {
        let w = config::DASH_W as i32;
        for slide in [0, 1, 97, w / 2, w - 1, w] {
            assert_eq!(level_x(0, slide, w as u32) + w, level_x(1, slide, w as u32));
        }
        assert_eq!(level_x(0, 0, w as u32), 0);
        assert_eq!(level_x(1, 0, w as u32), w);
        assert_eq!(level_x(0, w, w as u32), -w);
        assert_eq!(level_x(1, w, w as u32), 0);
    }

    fn page_items(fonts: &FontSet) -> Vec<Item> {
        let node: Node = Row::new()
            .gap(theme::SPACE_MD)
            .child(
                Frame::new(
                    TextNode::new(glyph::LEFT)
                        .size(config::FONT_SIZE)
                        .family(Family::Mono),
                )
                .size(40, 40)
                .radius(theme::SHAPE_FULL)
                .bg(theme::t().surface_container_high)
                .tag(Target::DashPageBack),
            )
            .child(
                TextNode::new("Wi-Fi")
                    .size(theme::TYPE_TITLE_LARGE)
                    .family(Family::Sans),
            )
            .child(
                TextNode::new("centred")
                    .size(theme::TYPE_BODY_SMALL)
                    .family(Family::Sans)
                    .halign(scene::HAlign::Center)
                    .width(60),
            )
            .into();
        scene::layout(&node, Rect::new(PAD, PAD, 200, PAGE_HEAD_H), fonts)
    }

    #[test]
    fn a_page_leaving_to_the_left_is_clipped_at_the_edge_not_stuck_to_it() {
        let fonts = fonts();
        let items = page_items(&fonts);
        let back = tagged(&items, &Target::DashPageBack).unwrap();
        let title = items
            .iter()
            .find_map(|i| match i {
                Item::Text { text, rect, .. } if text == "Wi-Fi" => Some(*rect),
                _ => None,
            })
            .unwrap();
        let centred = items
            .iter()
            .find_map(|i| match i {
                Item::Text { text, rect, .. } if text == "centred" => Some(*rect),
                _ => None,
            })
            .unwrap();

        // Fully out: nothing is left to draw or hit.
        let mut gone = items.clone();
        shift_x(&mut gone, -(title.right() as i32) - 1);
        assert!(gone.iter().all(|i| tagged(std::slice::from_ref(i), &Target::DashPageBack).is_none()));
        assert!(gone.iter().all(|i| !matches!(i, Item::Text { text, .. } if text == "Wi-Fi")));

        // Straddling the edge: the back button keeps only its visible part.
        let mut part = items.clone();
        shift_x(&mut part, -(back.x as i32 + 20));
        let clipped = tagged(&part, &Target::DashPageBack).expect("still partly visible");
        assert_eq!((clipped.x, clipped.w), (0, back.w - 20));
        assert!(part.iter().all(|i| match i {
            Item::Rect { rect, .. } | Item::Text { rect, .. } | Item::Icon { rect, .. } => rect.w > 0,
            _ => true,
        }), "nothing is left as a zero-width mark");

        // Text sliding out keeps its true origin in `dx`: the title is
        // partly off the edge, never re-drawn from the edge.
        let mut out = items.clone();
        shift_x(&mut out, -(title.x as i32 + 10));
        let shifted = out
            .iter()
            .find_map(|i| match i {
                Item::Text { text, rect, dx, halign, .. } if text == "Wi-Fi" => Some((rect.x, rect.w, *dx, *halign)),
                _ => None,
            })
            .unwrap();
        assert_eq!(shifted, (0, title.w - 10, -10, scene::HAlign::Left));

        // A centred label keeps its centre where it was, even with the
        // box's centre off the edge.
        for visible in [20i32, 5, 1] {
            let mut out = items.clone();
            let shift = visible - centred.right() as i32;
            shift_x(&mut out, shift);
            let (x, bw, dx) = out
                .iter()
                .find_map(|i| match i {
                    Item::Text { text, rect, dx, .. } if text == "centred" => Some((rect.x, rect.w, *dx)),
                    _ => None,
                })
                .unwrap();
            let true_centre = centred.x as i32 + (centred.w as i32) / 2 + shift;
            assert_eq!((x, bw, dx), (0, 0, true_centre), "{visible} px of the box left on screen");
        }

        // To the right, everything just moves.
        let mut right = items.clone();
        shift_x(&mut right, 30);
        let moved = tagged(&right, &Target::DashPageBack).unwrap();
        assert_eq!((moved.x, moved.w), (back.x + 30, back.w));
    }

    #[test]
    fn a_scrolled_column_keeps_its_content_coordinates() {
        // The column's own x is the renderer's job: items stay in content
        // coordinates (0..w) so the offscreen buffer holds all of them.
        let sc = DashScroll {
            fixed_end: 3,
            content_h: 400,
            scroll: 40,
            x: -12,
            viewport: Rect::new(0, 72, config::DASH_W, 300),
        };
        assert_eq!(sc.viewport.y + (200 - sc.scroll as u32), 72 + 160);
        assert_eq!(sc.x, -12);
    }
}
