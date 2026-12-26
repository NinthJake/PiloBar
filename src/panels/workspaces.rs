//! The workspace overview (`pilo toggle workspaces`): one tile per normal
//! non-empty Hyprland workspace in a grid sized to the invoking output. A tile
//! is a scaled picture of that workspace's tiling — every window is a card at
//! its tiled position with the live capture preview, its icon and its title.
//! Choosing a tile (Enter or a click) focuses that workspace on the invoking
//! monitor, swapping with the workspace it replaces when the chosen one is
//! active on another monitor. A window card can be dragged from its tile and
//! dropped on another tile to move that window to the target workspace, or
//! dropped on another card of its own tile to swap the two windows there.
//!
//! All layout and drag maths is pure (tile grid, card rects, hit testing,
//! selection order, drag threshold, drop target and decision) and unit
//! tested below; [`build`] only draws the model.

use std::sync::Arc;

use crate::app::surface::Hit;
use crate::app::AppState;
use crate::config::{self, Rgba};
use crate::model::{IconPx, Target, WsTile, WsWindow};
use crate::panels::PanelScene;
use crate::services::compositor::{self, CompState, Monitor};
use crate::ui::render::fb::Rect;
use crate::ui::render::font::Family;
use crate::ui::scene::{self, Corners, HAlign, Item, Style, TextNode, VAlign};
use crate::ui::theme;

pub const TITLE: &str = "Workspaces";
const HINT: &str = "Arrows select · Enter/click opens/swaps · Drag to move; onto a card in the same tile to swap · Esc close";
const DEFAULT_ASPECT: f32 = 16.0 / 10.0;
const FALLBACK_MON: (u32, u32) = (1920, 1080);

// ------------------------------------------------------------- the model --

fn logical_monitor(m: &Monitor) -> (u32, u32) {
    let s = m.scale.max(0.1);
    (
        ((m.w.max(1) as f32 / s).round() as u32).max(1),
        ((m.h.max(1) as f32 / s).round() as u32).max(1),
    )
}

/// Aspect ratio of the invoking monitor's logical size (what the tile grid
/// is laid out with); 16:10 when the monitor is unknown.
pub fn monitor_aspect(comp: &CompState, monitor: &str) -> f32 {
    comp.monitors
        .iter()
        .find(|m| m.name == monitor && !m.disabled)
        .map(|m| {
            let (w, h) = logical_monitor(m);
            w as f32 / h.max(1) as f32
        })
        .unwrap_or(DEFAULT_ASPECT)
}

/// The overview's model: every normal non-empty workspace ordered by id, with
/// its windows (mapped, focused last), its monitor's logical size (what the
/// card rects scale from) and the monitor currently showing it. `monitor` is
/// the invoking output: the workspace active there is flagged `current`.
pub fn tiles(comp: &CompState, monitor: &str) -> Vec<WsTile> {
    let mut out: Vec<WsTile> = comp
        .workspaces
        .iter()
        .filter(|w| {
            // Normal workspaces only (special ones have `type: special` and
            // live under a `special:` name), and an empty workspace gets no
            // tile.
            !w.special && w.windows > 0
        })
        .map(|w| {
            let on = comp
                .monitors
                .iter()
                .find(|m| {
                    !m.disabled
                        && !m.active_workspace_name.is_empty()
                        && m.active_workspace_name == w.name
                        && (w.monitor.is_empty() || m.name == w.monitor)
                })
                .map(|m| m.name.clone())
                .or_else(|| (w.active && !w.monitor.is_empty()).then(|| w.monitor.clone()));
            let shown_by = on.as_deref().unwrap_or(&w.monitor);
            let mon = comp
                .monitors
                .iter()
                .find(|m| m.name == shown_by)
                .or_else(|| comp.monitors.iter().find(|m| m.name == w.monitor));
            let (mon_w, mon_h) = mon.map(logical_monitor).unwrap_or(FALLBACK_MON);
            let (mx, my) = mon.map(|m| (m.x, m.y)).unwrap_or((0, 0));
            let mut windows: Vec<WsWindow> = comp
                .clients
                .iter()
                .filter(|c| w.holds(c) && c.mapped && !c.hidden)
                .map(|c| WsWindow {
                    address: c.address.clone(),
                    class: c.app_name().to_string(),
                    title: if c.title.is_empty() {
                        c.app_name().to_string()
                    } else {
                        c.title.clone()
                    },
                    // Client positions are layout coordinates: relative to the
                    // workspace monitor they become the tile picture.
                    x: c.x.saturating_sub(mx),
                    y: c.y.saturating_sub(my),
                    w: c.w,
                    h: c.h,
                    floating: c.floating,
                    focused: comp.active.as_deref() == Some(c.address.as_str()),
                    preview: None,
                })
                .collect();
            // Stable order; the focused window is drawn last, on top.
            windows.sort_by(|a, b| {
                (a.focused, a.title.to_lowercase(), &a.address).cmp(&(
                    b.focused,
                    b.title.to_lowercase(),
                    &b.address,
                ))
            });
            WsTile {
                id: w.id,
                name: w.name.clone(),
                selector: compositor::workspace_selector(w.id, &w.name),
                monitor: w.monitor.clone(),
                mon_w,
                mon_h,
                windows,
                count: w.windows,
                current: on.as_deref() == Some(monitor),
                still: false,
                on,
            }
        })
        .collect();
    out.sort_by(|a, b| (a.id, &a.name).cmp(&(b.id, &b.name)));
    out
}

/// What applying the selected tile does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Apply {
    /// Already shown on the invoking monitor: just focus it.
    Focus,
    /// Bring it to the invoking monitor (it is already there hidden, or not
    /// active anywhere).
    Move,
    /// It is active on another monitor: swap it with this selector of the
    /// invoking monitor (`compositor::swap_workspace_into`).
    Swap(String),
}

/// Decide how to apply a tile. `active_on` is the monitor showing the chosen
/// workspace right now (`None` when it is not active on any monitor);
/// `workspace_monitor` is the monitor it belongs to; `old` is the invoking
/// monitor's active workspace selector (a `name:<name>` selector for named
/// workspaces, which is why it stays an `Option` rather than an id).
pub fn decide(
    active_on: Option<&str>,
    workspace_monitor: &str,
    invoking: &str,
    old: Option<&str>,
    selector: &str,
) -> Apply {
    if invoking.is_empty() {
        return Apply::Focus;
    }
    match active_on {
        Some(m) if m == invoking => Apply::Focus,
        Some(_) => match old {
            Some(old) if old != selector => Apply::Swap(old.to_string()),
            _ => Apply::Move,
        },
        None => {
            // Already on the invoking monitor (hidden): focusing switches to
            // it there. Elsewhere (or unknown monitor): move it over.
            if !workspace_monitor.is_empty() && workspace_monitor == invoking {
                Apply::Focus
            } else {
                Apply::Move
            }
        }
    }
}

// -------------------------------------------------------------- drag maths --

/// Pointer travel (logical pixels) before a press on a window card starts a
/// drag; below it the release is still a click.
pub const DRAG_THRESHOLD: f32 = 6.0;

/// Whether the pointer has moved far enough from `start` to begin a drag.
pub fn drag_started(start: (f32, f32), pos: (f32, f32)) -> bool {
    let dx = pos.0 - start.0;
    let dy = pos.1 - start.1;
    dx * dx + dy * dy >= DRAG_THRESHOLD * DRAG_THRESHOLD
}

/// One window card being dragged in the overview.
#[derive(Clone, Debug)]
pub struct WsDrag {
    /// The source tile's workspace selector: dropping back on it does nothing.
    pub source_selector: String,
    /// The dragged window as it looked when the drag began (the ghost card).
    pub window: WsWindow,
    pub address: String,
    /// Press point inside the card, so the ghost keeps the grab offset.
    pub grab: (f32, f32),
    pub start: (f32, f32),
    pub pos: (f32, f32),
    /// Card size (the same as the card in its tile).
    pub size: (u32, u32),
    /// Threshold crossed: the ghost is drawn and the release is a drop.
    pub started: bool,
}

/// What dropping a dragged window does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DropDecision {
    /// Released back on its own tile's empty space (or outside the tile
    /// grid): nothing.
    Noop,
    /// Move the window to `selector`. `focus` is set when the target is the
    /// workspace active on the invoking monitor: the window is focused there
    /// after the move.
    Move { selector: String, focus: bool },
    /// Swap the dragged window with the card of the window at `address` in
    /// the same workspace (their places in the tiling layout).
    Swap { address: String },
}

/// What a drag is over: another workspace tile, or another window card on
/// the source tile (index into `ws_tiles`, index into its `windows`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DropTarget {
    Tile(usize),
    Card(usize, usize),
}

/// Pick the tile under `(x, y)` for a drop. Gaps between tiles are not
/// targets.
pub fn drop_target(tiles: &[Rect], x: f32, y: f32) -> Option<usize> {
    tiles.iter().position(|r| contains(*r, x, y))
}

/// Decide what a drop onto a tile does. `target_selector` is `None` outside
/// the tile grid; `target_active_on` is the monitor showing the target
/// workspace right now (`None` when it is not active). A tile active on
/// another monitor only receives the window: workspaces never swap here.
pub fn decide_drop(
    source_selector: &str,
    target_selector: Option<&str>,
    target_active_on: Option<&str>,
    invoking: &str,
) -> DropDecision {
    let Some(target) = target_selector else {
        return DropDecision::Noop;
    };
    if target == source_selector {
        return DropDecision::Noop;
    }
    let focus = !invoking.is_empty() && target_active_on == Some(invoking);
    DropDecision::Move {
        selector: target.to_string(),
        focus,
    }
}

/// The valid target under a drag: `None` before the threshold is crossed,
/// outside the tiles, over the source tile's empty space, or over the dragged
/// card itself. Over another tile it is the tile; over another card of the
/// source tile it is that card (topmost card wins, like a click).
pub fn hover_target(
    drag: &WsDrag,
    tiles: &[WsTile],
    tile_rects: &[Rect],
    invoking: &str,
) -> Option<DropTarget> {
    if !drag.started {
        return None;
    }
    let ti = drop_target(tile_rects, drag.pos.0, drag.pos.1)?;
    let tile = tiles.get(ti)?;
    if tile.selector == drag.source_selector {
        let tr = *tile_rects.get(ti)?;
        for (wi, w) in tile.windows.iter().enumerate().rev() {
            let r = window_rect(w, tr, tile.mon_w, tile.mon_h);
            if !contains(r, drag.pos.0, drag.pos.1) {
                continue;
            }
            if w.address == drag.address {
                return None;
            }
            return Some(DropTarget::Card(ti, wi));
        }
        return None;
    }
    match decide_drop(
        &drag.source_selector,
        Some(&tile.selector),
        tile.on.as_deref(),
        invoking,
    ) {
        DropDecision::Move { .. } => Some(DropTarget::Tile(ti)),
        DropDecision::Noop | DropDecision::Swap { .. } => None,
    }
}

/// Decide what releasing a dragged card over `target` does against the live
/// tiles: another tile moves the window there (as before), another card of
/// the source tile swaps the two windows, anything else does nothing.
pub fn decide_target_drop(
    drag: &WsDrag,
    target: Option<DropTarget>,
    tiles: &[WsTile],
    invoking: &str,
) -> DropDecision {
    match target {
        None => DropDecision::Noop,
        Some(DropTarget::Tile(ti)) => {
            let Some(tile) = tiles.get(ti) else {
                return DropDecision::Noop;
            };
            decide_drop(
                &drag.source_selector,
                Some(&tile.selector),
                tile.on.as_deref(),
                invoking,
            )
        }
        Some(DropTarget::Card(ti, wi)) => {
            let Some(tile) = tiles.get(ti) else {
                return DropDecision::Noop;
            };
            if tile.selector != drag.source_selector {
                return DropDecision::Noop;
            }
            let Some(w) = tile.windows.get(wi) else {
                return DropDecision::Noop;
            };
            if w.address == drag.address {
                return DropDecision::Noop;
            }
            DropDecision::Swap {
                address: w.address.clone(),
            }
        }
    }
}

/// The rect the drop highlight covers for `target`: the tile or the target
/// card (same size as its drawn card). `None` when the target is stale.
pub fn target_rect(target: DropTarget, tiles: &[WsTile], tile_rects: &[Rect]) -> Option<Rect> {
    match target {
        DropTarget::Tile(ti) => tile_rects.get(ti).copied(),
        DropTarget::Card(ti, wi) => {
            let tr = *tile_rects.get(ti)?;
            let tile = tiles.get(ti)?;
            let w = tile.windows.get(wi)?;
            let r = window_rect(w, tr, tile.mon_w, tile.mon_h);
            (r.w > 0 && r.h > 0).then_some(r)
        }
    }
}

/// Whether the pointer is inside the overlay surface `w` x `h`. With a
/// button held the compositor keeps pointer focus on the surface and sends
/// motion past its edge instead of `wl_pointer.leave`, so a drag treats
/// out-of-bounds motion as leaving and cancels there.
pub fn pointer_in_surface(pos: (f32, f32), w: u32, h: u32) -> bool {
    pos.0 >= 0.0 && pos.1 >= 0.0 && pos.0 < w as f32 && pos.1 < h as f32
}

/// The floating card's rect at the pointer: the original card size with the
/// press offset kept, clamped inside the screen.
pub fn ghost_rect(
    pos: (f32, f32),
    grab: (f32, f32),
    size: (u32, u32),
    sw: u32,
    sh: u32,
) -> Rect {
    let x = (pos.0 - grab.0).round().max(0.0) as u32;
    let y = (pos.1 - grab.1).round().max(0.0) as u32;
    Rect::new(
        x.min(sw.saturating_sub(size.0)),
        y.min(sh.saturating_sub(size.1)),
        size.0,
        size.1,
    )
}

/// Snapshot a card for a drag from the current overview layout: which
/// workspace it leaves, the window as drawn, its card size and where inside
/// the card the pointer pressed. `None` when the card is not drawn.
pub fn begin_drag(app: &AppState, ti: usize, wi: usize, x: f32, y: f32) -> Option<WsDrag> {
    let out = app.outs.get(app.model.panel_out)?;
    let (sw, sh) = (out.screen_w.max(1), out.screen_h.max(1));
    let tiles = &app.model.ws_tiles;
    let aspect = monitor_aspect(&app.model.comp, &app.model.ws_monitor);
    let layout = overview_layout(sw, sh, tiles.len(), aspect);
    let tr = *layout.tiles.get(ti)?;
    let tile = tiles.get(ti)?;
    let w = tile.windows.get(wi)?;
    let card = window_rect(w, tr, tile.mon_w, tile.mon_h);
    if card.w == 0 || card.h == 0 {
        return None;
    }
    Some(WsDrag {
        source_selector: tile.selector.clone(),
        window: w.clone(),
        address: w.address.clone(),
        size: (card.w, card.h),
        grab: (x - card.x as f32, y - card.y as f32),
        start: (x, y),
        pos: (x, y),
        started: false,
    })
}

// ------------------------------------------------------------ layout maths --

/// Where the overview's card, header, hint and tiles sit on an output.
#[derive(Clone, Debug, PartialEq)]
pub struct OverviewLayout {
    pub card: Rect,
    pub title: Rect,
    pub hint: Rect,
    pub grid: Rect,
    /// One rect per tile, ordered row-major (the model's workspace order).
    pub tiles: Vec<Rect>,
    pub cols: usize,
    /// Tile size (the whole-output picture of one workspace); `0` when empty.
    pub tile_w: u32,
    pub tile_h: u32,
}

/// Grid of `n` tiles with `aspect` (width / height) inside `area`, separated
/// by `gap`, centred in the area. Picks the column count that gives the
/// largest tile; tiles are row-major.
pub fn tile_grid(area: Rect, n: usize, aspect: f32, gap: u32) -> (Vec<Rect>, usize, u32, u32) {
    if n == 0 || area.w == 0 || area.h == 0 {
        return (Vec::new(), 0, 0, 0);
    }
    let aspect = aspect.clamp(0.4, 4.0);
    let mut best: Option<(usize, u32, u32)> = None;
    for cols in 1..=n {
        let rows = n.div_ceil(cols);
        let gaps_w = gap.saturating_mul(cols as u32 - 1);
        let gaps_h = gap.saturating_mul(rows as u32 - 1);
        if gaps_w >= area.w || gaps_h >= area.h {
            continue;
        }
        let avail_w = area.w - gaps_w;
        let avail_h = area.h - gaps_h;
        let w_from_w = avail_w / cols as u32;
        let h_from_w = (w_from_w as f32 / aspect).floor().max(1.0) as u32;
        let h_max = avail_h / rows as u32;
        let (tw, th) = if h_from_w <= h_max {
            (w_from_w, h_from_w)
        } else {
            (
                (h_max as f32 * aspect).floor().max(1.0) as u32,
                h_max.max(1),
            )
        };
        if tw == 0 || th == 0 {
            continue;
        }
        let better = match best {
            None => true,
            Some((_, bw, bh)) => {
                let area_new = tw as u64 * th as u64;
                let area_old = bw as u64 * bh as u64;
                area_new > area_old
            }
        };
        if better {
            best = Some((cols, tw, th));
        }
    }
    let (cols, tw, th) = best.unwrap_or_else(|| (1, area.w.max(1), (area.h / n as u32).max(1)));
    let rows = n.div_ceil(cols);
    let block_w = (tw.saturating_mul(cols as u32)).saturating_add(gap.saturating_mul(cols as u32 - 1));
    let block_h = (th.saturating_mul(rows as u32)).saturating_add(gap.saturating_mul(rows as u32 - 1));
    let ox = area.x + area.w.saturating_sub(block_w) / 2;
    let oy = area.y + area.h.saturating_sub(block_h) / 2;
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        let col = i % cols;
        let row = i / cols;
        let x = ox + (col as u32).saturating_mul(tw + gap);
        let y = oy + (row as u32).saturating_mul(th + gap);
        out.push(Rect::new(x, y, tw, th));
    }
    (out, cols, tw, th)
}

/// The overview's layout on an `sw`×`sh` output showing `n` tiles of `aspect`.
pub fn overview_layout(sw: u32, sh: u32, n: usize, aspect: f32) -> OverviewLayout {
    let sw = sw.max(1);
    let sh = sh.max(1);
    let margin = (sh / 28).clamp(8, 28);
    let card = Rect::new(
        margin,
        margin,
        sw.saturating_sub(2 * margin).max(1),
        sh.saturating_sub(2 * margin).max(1),
    );
    let pad = (sh / 48).clamp(6, 20).min(card.w / 4).min(card.h / 4);
    let header_h = (sh / 24).clamp(20, 40).min(card.h / 4);
    let footer_h = (sh / 36).clamp(14, 26).min(card.h / 4);
    let inner_w = card.w.saturating_sub(2 * pad);
    let title_y = card.y + pad;
    let title = Rect::new(card.x + pad, title_y, inner_w, header_h);
    let hint_y = card.bottom().saturating_sub(pad + footer_h);
    let hint = Rect::new(card.x + pad, hint_y, inner_w, footer_h);
    let grid_y = title_y + header_h;
    let grid_h = hint_y.saturating_sub(grid_y);
    let grid = Rect::new(card.x + pad, grid_y, inner_w, grid_h);
    let gap = (sh / 90).clamp(4, 16);
    let (tiles, cols, tile_w, tile_h) = tile_grid(grid, n, aspect, gap);
    OverviewLayout {
        card,
        title,
        hint,
        grid,
        tiles,
        cols,
        tile_w,
        tile_h,
    }
}

/// A window's card rect inside a tile: its client rect scaled from the
/// workspace monitor's logical size (`mw`×`mh`) into the `tile` picture,
/// clamped to the monitor and rounded to whole pixels. Every card leaves a
/// 1 px seam on its right and bottom edges (unless it covers the whole tile)
/// so gaps between tiled windows never collapse below a pixel.
pub fn window_rect(w: &WsWindow, tile: Rect, mw: u32, mh: u32) -> Rect {
    let mw = mw.max(1);
    let mh = mh.max(1);
    if tile.w == 0 || tile.h == 0 || w.w <= 0 || w.h <= 0 {
        return Rect::new(tile.x, tile.y, 0, 0);
    }
    let sx = tile.w as f32 / mw as f32;
    let sy = tile.h as f32 / mh as f32;
    let cx = |v: i64| v.clamp(0, mw as i64) as f32;
    let cy = |v: i64| v.clamp(0, mh as i64) as f32;
    let x0 = (cx(w.x as i64) * sx).round() as u32;
    let y0 = (cy(w.y as i64) * sy).round() as u32;
    let x1 = (cx(w.x as i64 + w.w as i64) * sx).round() as u32;
    let y1 = (cy(w.y as i64 + w.h as i64) * sy).round() as u32;
    let x0 = x0.min(tile.w);
    let y0 = y0.min(tile.h);
    let mut cw = x1.min(tile.w).saturating_sub(x0);
    let mut ch = y1.min(tile.h).saturating_sub(y0);
    if cw == 0 && x0 < tile.w {
        cw = 1;
    }
    if ch == 0 && y0 < tile.h {
        ch = 1;
    }
    // A visible seam unless the card is the whole tile (fullscreen).
    let gap = if cw > 3 && ch > 3 && (cw < tile.w || ch < tile.h) {
        1
    } else {
        0
    };
    Rect::new(
        tile.x + x0,
        tile.y + y0,
        cw.saturating_sub(gap),
        ch.saturating_sub(gap),
    )
}

/// What lies under a point: a card on a tile (tile index, window index) or
/// the tile itself. Windows are tested in reverse draw order (the focused
/// card is drawn last and wins), then the tile.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WsHit {
    Tile(usize),
    Window(usize, usize),
}

fn contains(r: Rect, x: f32, y: f32) -> bool {
    r.w > 0 && r.h > 0 && x >= r.x as f32 && x < r.right() as f32 && y >= r.y as f32 && y < r.bottom() as f32
}

pub fn hit_test(tiles: &[(Rect, Vec<Rect>)], x: f32, y: f32) -> Option<WsHit> {
    for (ti, (tr, wins)) in tiles.iter().enumerate() {
        if !contains(*tr, x, y) {
            continue;
        }
        for (wi, wr) in wins.iter().enumerate().rev() {
            if contains(*wr, x, y) {
                return Some(WsHit::Window(ti, wi));
            }
        }
        return Some(WsHit::Tile(ti));
    }
    None
}

/// Keyboard/wheel movement across the tile grid.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Nav {
    Left,
    Right,
    Up,
    Down,
    PageUp,
    PageDown,
    Home,
    End,
}

/// Selection order: rows are `cols` wide, ordered like the tiles. Left/Right
/// wrap across the whole sequence; Up/Down wrap within the column; Home/End
/// jump to the ends. An empty overview selects nothing (0).
pub fn select_nav(sel: usize, nav: Nav, cols: usize, n: usize) -> usize {
    if n == 0 {
        return 0;
    }
    let sel = sel.min(n - 1);
    let cols = cols.max(1).min(n);
    match nav {
        Nav::Home => 0,
        Nav::End => n - 1,
        Nav::Left => (sel + n - 1) % n,
        Nav::Right => (sel + 1) % n,
        Nav::Up => {
            if sel >= cols {
                sel - cols
            } else {
                let mut last = sel;
                let mut i = sel + cols;
                while i < n {
                    last = i;
                    i += cols;
                }
                last
            }
        }
        Nav::Down => {
            if sel + cols < n {
                sel + cols
            } else {
                let col = sel % cols;
                if col < n {
                    col
                } else {
                    sel
                }
            }
        }
        Nav::PageUp => sel.saturating_sub(cols),
        Nav::PageDown => (sel + cols).min(n - 1),
    }
}

// ----------------------------------------------------------------- drawing --

/// The soft-shadow scale for a tile: larger tiles get proportionally bigger
/// shadows, tiny tiles a smaller stack (like the picker's cards).
fn shadow_unit(tile_h: u32) -> f32 {
    (tile_h as f32 / 480.0).clamp(0.45, 1.6)
}

/// A card's soft shadow stack: three expanding, slightly dropped quads cut to
/// the screen (shapes have no clip of their own), fading with the tile. They
/// sit under the tile and give it the picker cards' floating look without a
/// blur pass.
const SHADOW_LAYERS: [(f32, f32); 3] = [(4.0, 0.10), (9.0, 0.055), (15.0, 0.03)];

fn clip_to_rect(points: &[(f32, f32)], r: Rect) -> Vec<(f32, f32)> {
    let (x0, x1) = (r.x as f32, r.right() as f32);
    let (y0, y1) = (r.y as f32, r.bottom() as f32);
    let mut out = points.to_vec();
    for edge in 0..4u8 {
        let mut next = Vec::with_capacity(out.len() + 2);
        for (i, a) in out.iter().enumerate() {
            let b = &out[(i + 1) % out.len()];
            let va = match edge {
                0 => a.0 - x0,
                1 => x1 - a.0,
                2 => a.1 - y0,
                _ => y1 - a.1,
            };
            let vb = match edge {
                0 => b.0 - x0,
                1 => x1 - b.0,
                2 => b.1 - y0,
                _ => y1 - b.1,
            };
            let ina = va >= 0.0;
            let inb = vb >= 0.0;
            if inb {
                if !ina {
                    let t = va / (va - vb);
                    next.push((a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t));
                }
                next.push(*b);
            } else if ina {
                let t = va / (va - vb);
                next.push((a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t));
            }
        }
        out = next;
        if out.is_empty() {
            break;
        }
    }
    out
}

/// Push the shadow stack for a tile rect, clipped to the screen; `opacity`
/// fades with the overview entrance.
#[allow(clippy::too_many_arguments)]
fn push_shadow(
    items: &mut Vec<Item>,
    screen: Rect,
    tile: Rect,
    opacity: f32,
    depth: f32,
    unit: f32,
) {
    let bx = tile.x as f32;
    let by = tile.y as f32;
    let (bw, bh) = (tile.w as f32, tile.h as f32);
    for (e, alpha) in SHADOW_LAYERS {
        let e = e * unit;
        let dy = e * 1.25;
        let pts = [
            (bx - e, by - e + dy),
            (bx + bw + e, by - e + dy),
            (bx + bw + e, by + bh + e + dy),
            (bx - e, by + bh + e + dy),
        ];
        let clipped = clip_to_rect(&pts, screen);
        if clipped.len() < 3 {
            continue;
        }
        items.push(Item::Shape {
            points: Arc::new(clipped),
            color: [
                0,
                0,
                0,
                (alpha * opacity * depth * 255.0).round().clamp(0.0, 255.0) as u8,
            ],
            tag: None,
        });
    }
}

#[allow(clippy::too_many_arguments)]
fn label(
    items: &mut Vec<Item>,
    app: &AppState,
    text: &str,
    area: Rect,
    size: f32,
    color: Rgba,
    family: Family,
    align: HAlign,
) {
    let node = TextNode::new(text)
        .size(size)
        .family(family)
        .color(color)
        .halign(align)
        .valign(VAlign::Center)
        .into();
    items.extend(scene::layout(&node, area, &app.fonts));
}

fn window_icon(app: &AppState, class: &str, size: u32) -> Option<IconPx> {
    let icon = app
        .model
        .app_for_class(class)
        .and_then(|ai| app.model.apps.get(ai))
        .and_then(|a| app.icons.get(&a.icon, size))
        .or_else(|| app.icons.get(class, size));
    icon
}

/// One window card: themed placeholder fill, the capture preview (or the
/// plain fill until it lands), border, and the icon + title bar. The item
/// sequence is fixed (preview Some or None occupies the same slot) so a
/// preview landing only damages the card's rect.
fn window_card(
    body: &mut Vec<Item>,
    app: &AppState,
    w: &WsWindow,
    rect: Rect,
    target: Option<Target>,
    t: &theme::Tokens,
) {
    if rect.w == 0 || rect.h == 0 {
        return;
    }
    let feedback = target
        .as_ref()
        .map(|t| app.panel_feedback(t))
        .unwrap_or_default();
    let radius = theme::SHAPE_SM.min(rect.h as f32 / 3.0).min(rect.w as f32 / 3.0);
    let fill = feedback.over(
        if w.focused {
            t.surface_container_highest
        } else {
            t.surface_container_high
        },
        t.on_surface,
    );

    // 1. Themed base fill (also what shows where a preview is missing).
    body.push(Item::Rect {
        rect,
        style: Style::default().bg(fill).radius(radius),
        tag: target.clone(),
    });

    // 2. Preview blit, or the plain themed rect standing in for it — always
    //    one item so indices (and damage matching) never shift when it lands.
    match &w.preview {
        Some(px) => body.push(Item::Image {
            rect,
            radius,
            src: px.clone(),
            clip: None,
            pan: 0.0,
            skew: 0.0,
            zoom: 1.0,
            opacity: 1.0,
            opaque: false,
            tag: None,
        }),
        None => body.push(Item::Rect {
            rect,
            style: Style::default()
                .bg(feedback.over(t.surface_container_highest, t.on_surface))
                .radius(radius),
            tag: None,
        }),
    }

    // 3. Border: the focused window's card is highlighted.
    body.push(Item::Rect {
        rect,
        style: Style::default().radius(radius).border(
            if w.focused { 2.0 } else { 1.0 },
            if w.focused {
                t.primary
            } else {
                t.outline_variant
            },
        ),
        tag: None,
    });

    // 4-7. Icon and title bar along the bottom, always the same four items.
    let bar_h = rect.h.min(if rect.h >= 150 { 24 } else { 20 });
    let bar = Rect::new(
        rect.x,
        rect.bottom().saturating_sub(bar_h),
        rect.w,
        bar_h,
    );
    let bar_radius = radius.min(bar_h as f32 / 2.0);
    body.push(Item::Rect {
        rect: bar,
        style: Style::default()
            .bg(config::alpha(
                t.surface_container_lowest,
                if w.focused { 0.94 } else { 0.82 },
            ))
            .corners(Corners::bottom(bar_radius)),
        tag: None,
    });
    let tiny = bar_h < 10 || rect.w < 14;
    let icon_sz = if tiny {
        0
    } else {
        bar_h.saturating_sub(5).clamp(8, 14)
    };
    let icon_rect = Rect::new(
        bar.x + 4,
        bar.y + (bar_h.saturating_sub(icon_sz)) / 2,
        icon_sz,
        icon_sz,
    );
    let icon = if tiny {
        None
    } else {
        window_icon(app, &w.class, icon_sz)
    };
    match &icon {
        Some(px) => body.push(Item::Image {
            rect: icon_rect,
            radius: 2.0,
            src: px.clone(),
            clip: None,
            pan: 0.0,
            skew: 0.0,
            zoom: 1.0,
            opacity: 1.0,
            opaque: false,
            tag: None,
        }),
        None => body.push(Item::Rect {
            rect: icon_rect,
            style: Style::default()
                .bg(t.surface_container_highest)
                .radius(if icon_sz > 0 { 2.0 } else { 0.0 }),
            tag: None,
        }),
    }
    let letter = if icon.is_none() && icon_sz >= 8 {
        w.class
            .chars()
            .next()
            .unwrap_or('?')
            .to_uppercase()
            .to_string()
    } else {
        String::new()
    };
    label(
        body,
        app,
        &letter,
        icon_rect,
        (icon_sz as f32 * 0.72).clamp(8.0, 10.0),
        t.on_surface_variant,
        Family::Mono,
        HAlign::Center,
    );
    let text_x = if icon_sz > 0 {
        icon_rect.right() + 4
    } else {
        bar.x + 4
    };
    let text_w = bar.right().saturating_sub(text_x + 4);
    let title_size = if bar_h >= 18 { theme::TYPE_LABEL_SMALL } else { 9.5 };
    let title = if bar_h >= 9 && text_w >= 12 {
        super::elide(Family::Sans, &w.title, text_w, &app.fonts, title_size)
    } else {
        String::new()
    };
    label(
        body,
        app,
        &title,
        Rect::new(text_x, bar.y, text_w, bar_h),
        title_size,
        if w.focused {
            t.on_surface
        } else {
            t.on_surface_variant
        },
        Family::Sans,
        HAlign::Left,
    );
}

/// One workspace tile: rounded floating card background, window cards at
/// their scaled tiled positions, and its label/count/active chips on top. The
/// tile keeps no grey outline; the selected/active primary ring stays. Six
/// fixed chip items per tile keep damage matching stable when a chip changes.
fn tile(
    body: &mut Vec<Item>,
    app: &AppState,
    tile: &WsTile,
    rect: Rect,
    ti: usize,
    selected: bool,
    t: &theme::Tokens,
) {
    let feedback = app.panel_feedback(&Target::WsSelect(ti));
    let base = if selected {
        t.surface_container_high
    } else {
        t.surface_container
    };
    let mut style = Style::default()
        .bg(feedback.over(base, t.on_surface))
        .radius(theme::SHAPE_LG);
    if selected {
        style = style.border(2.0, t.primary);
    } else if tile.on.is_some() {
        style = style.border(1.0, t.primary);
    }
    body.push(Item::Rect {
        rect,
        style,
        tag: Some(Target::WsSelect(ti)),
    });

    for (wi, w) in tile.windows.iter().enumerate() {
        let r = window_rect(w, rect, tile.mon_w, tile.mon_h);
        window_card(body, app, w, r, Some(Target::WsWindow(ti, wi)), t);
    }

    // Chips sit above the picture so the label stays readable over previews.
    let ch = (rect.h / 5).clamp(16, 24).min(rect.h);
    let cy = rect.y + 6.min(rect.h.saturating_sub(ch));
    let pad_x = 6;
    let label_size = if rect.w >= 300 {
        theme::TYPE_TITLE_MEDIUM
    } else {
        theme::TYPE_BODY_SMALL
    };
    let count_size = theme::TYPE_LABEL_SMALL;
    let active = tile.on.is_some();
    let active_text = if !active {
        String::new()
    } else if tile.current && tile.still {
        if rect.w >= 220 {
            "not live".to_string()
        } else {
            "still".to_string()
        }
    } else if tile.current {
        if rect.w >= 220 {
            "active here".to_string()
        } else {
            "here".to_string()
        }
    } else if rect.w >= 300 && !tile.monitor.is_empty() {
        format!("active · {}", tile.monitor)
    } else {
        "active".to_string()
    };
    let active_text_w = if active {
        app.fonts
            .measure(Family::Sans, &active_text, count_size, theme::TRACK_LABEL)
    } else {
        0
    };
    let active_w = if active {
        active_text_w + 2 * pad_x
    } else {
        0
    };
    let max_left = rect
        .w
        .saturating_sub(12 + active_w + if active { 6 } else { 0 });
    let count_full = if tile.count == 1 {
        "1 window".to_string()
    } else {
        format!("{} windows", tile.count)
    };
    let count_w_full = app
        .fonts
        .measure(Family::Sans, &count_full, count_size, theme::TRACK_LABEL);
    let gap = 6;
    let label_max = max_left
        .saturating_sub(2 * pad_x + count_w_full + gap)
        .max(1);
    let label_text = super::elide(
        Family::Mono,
        &tile.label(),
        label_max,
        &app.fonts,
        label_size,
    );
    let label_w = app.fonts.measure(Family::Mono, &label_text, label_size, 0.0);
    let show_count = 2 * pad_x + label_w + gap + count_w_full <= max_left;
    let count_text = if show_count { count_full } else { String::new() };
    let count_w = if show_count { count_w_full } else { 0 };
    let chip_w = (2 * pad_x + label_w + if show_count { gap + count_w } else { 0 })
        .min(max_left)
        .max(2 * pad_x);
    let chip = Rect::new(rect.x + 6, cy, chip_w, ch);

    // 1. Left chip background (also the tile's hit over a fullscreen card).
    body.push(Item::Rect {
        rect: chip,
        style: Style::default()
            .bg(config::alpha(t.surface_container_lowest, 0.88))
            .radius(theme::SHAPE_SM),
        tag: Some(Target::WsSelect(ti)),
    });
    // 2. Workspace label.
    label(
        body,
        app,
        &label_text,
        Rect::new(chip.x + pad_x, cy, label_w.max(1), ch),
        label_size,
        t.on_surface,
        Family::Mono,
        HAlign::Left,
    );
    // 3. Window count.
    label(
        body,
        app,
        &count_text,
        Rect::new(
            chip.x + pad_x + label_w + gap,
            cy,
            count_w.max(1),
            ch,
        ),
        count_size,
        t.on_surface_variant,
        Family::Sans,
        HAlign::Left,
    );
    // 4. Active marker background (invisible when not active).
    let active_rect = Rect::new(
        rect.right().saturating_sub(6 + active_w),
        cy,
        active_w,
        ch,
    );
    body.push(Item::Rect {
        rect: active_rect,
        style: if active {
            Style::default().bg(t.primary_container).radius(theme::SHAPE_FULL)
        } else {
            Style::default()
        },
        tag: if active {
            Some(Target::WsSelect(ti))
        } else {
            None
        },
    });
    // 5. Active marker text (which monitor shows the workspace).
    label(
        body,
        app,
        &active_text,
        Rect::new(active_rect.x + pad_x, cy, active_text_w.max(1), ch),
        count_size,
        t.on_primary_container,
        Family::Sans,
        HAlign::Left,
    );
}

pub fn build(app: &AppState, out_idx: usize) -> Option<PanelScene> {
    let out = app.outs.get(out_idx)?;
    let (sw, sh) = (out.screen_w.max(1), out.screen_h.max(1));
    let t = theme::t();
    let tiles = &app.model.ws_tiles;
    let aspect = monitor_aspect(&app.model.comp, &app.model.ws_monitor);
    let layout = overview_layout(sw, sh, tiles.len(), aspect);

    // The click-outside scrim sits under the whole overview and stays out of
    // the entrance transform; everything else fades/scales with panel_t.
    let mut items: Vec<Item> = vec![Item::Rect {
        rect: Rect::new(0, 0, sw, sh),
        style: Style::default().bg(t.scrim),
        tag: Some(Target::ClosePanel),
    }];
    let mut body: Vec<Item> = Vec::new();
    // The overview has no panel background: the title, hint and tiles float
    // straight on the dimmed backdrop. Keep a transparent PanelBody over the
    // content bounds so clicks between the bare items do not fall through to
    // the close scrim; a click outside these bounds still closes.
    body.push(Item::Rect {
        rect: layout.card,
        style: Style::default(),
        tag: Some(Target::PanelBody),
    });
    label(
        &mut body,
        app,
        TITLE,
        layout.title,
        theme::TYPE_TITLE_LARGE,
        t.on_surface,
        Family::Sans,
        HAlign::Left,
    );
    let count_text = match tiles.len() {
        0 => "no workspaces".to_string(),
        1 => "1 workspace".to_string(),
        n => format!("{n} workspaces"),
    };
    label(
        &mut body,
        app,
        &count_text,
        layout.title,
        theme::TYPE_LABEL_SMALL,
        t.on_surface_variant,
        Family::Sans,
        HAlign::Right,
    );
    label(
        &mut body,
        app,
        HINT,
        layout.hint,
        theme::TYPE_LABEL_SMALL,
        t.on_surface_variant,
        Family::Sans,
        HAlign::Left,
    );
    if tiles.is_empty() {
        label(
            &mut body,
            app,
            "No open windows",
            layout.grid,
            theme::TYPE_BODY_MEDIUM,
            t.on_surface_variant,
            Family::Sans,
            HAlign::Center,
        );
    }
    let sel = app.model.ws_sel.min(tiles.len().saturating_sub(1));
    // All tile shadows go under every tile so no shadow darkens a neighbour's
    // rounded card; the tile/card item sequences stay fixed after them.
    if layout.tile_h > 0 {
        let screen = Rect::new(0, 0, sw, sh);
        let unit = shadow_unit(layout.tile_h);
        for &rect in &layout.tiles {
            push_shadow(&mut body, screen, rect, 1.0, 1.0, unit);
        }
    }
    for (ti, tile_model) in tiles.iter().enumerate() {
        if let Some(&rect) = layout.tiles.get(ti) {
            tile(&mut body, app, tile_model, rect, ti, ti == sel, &t);
        }
    }
    // The drop highlight and the dragged card go after every tile, so the
    // ghost is drawn over everything else and the fixed item sequence below
    // it never shifts while dragging. Both carry no hit target.
    if let Some(drag) = app.ws_drag.as_ref().filter(|d| d.started) {
        let target = hover_target(drag, tiles, &layout.tiles, &app.model.ws_monitor);
        let hi = target
            .and_then(|t| target_rect(t, tiles, &layout.tiles))
            .unwrap_or_else(|| Rect::new(0, 0, 0, 0));
        body.push(Item::Rect {
            rect: hi,
            style: if target.is_some() {
                Style::default()
                    .bg(config::alpha(t.primary, 0.14))
                    .radius(theme::SHAPE_LG)
                    .border(3.0, t.primary)
            } else {
                Style::default()
            },
            tag: None,
        });
        let ghost = ghost_rect(drag.pos, drag.grab, drag.size, sw, sh);
        window_card(&mut body, app, &drag.window, ghost, None, &t);
        if ghost.w > 0 && ghost.h > 0 {
            let radius = theme::SHAPE_SM
                .min(ghost.h as f32 / 3.0)
                .min(ghost.w as f32 / 3.0);
            body.push(Item::Rect {
                rect: ghost,
                style: Style::default().radius(radius).border(2.0, t.primary),
                tag: None,
            });
        }
    }
    super::entrance(app, &mut body, layout.card, true);
    items.append(&mut body);

    let mut hits = Vec::new();
    for it in &items {
        if let Some((rect, target)) = super::hit_of(it) {
            hits.push(Hit {
                rect,
                target: target.clone(),
            });
        }
    }
    Some(PanelScene { items, hits })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::compositor::{Client, Workspace};

    fn mon(name: &str, x: i32, y: i32, w: i32, h: i32, scale: f32, ws: &str) -> Monitor {
        Monitor {
            name: name.into(),
            x,
            y,
            w,
            h,
            scale,
            active_workspace_name: ws.into(),
            active_workspace: ws.parse().unwrap_or(0),
            ..Monitor::default()
        }
    }

    fn ws(id: i32, name: &str, monitor: &str, windows: usize) -> Workspace {
        Workspace {
            id,
            name: name.into(),
            monitor: monitor.into(),
            active: false,
            urgent: false,
            windows,
            special: name.starts_with("special"),
        }
    }

    fn client(addr: &str, class: &str, title: &str, workspace: i32) -> Client {
        Client {
            address: addr.into(),
            class: class.into(),
            title: title.into(),
            workspace,
            workspace_name: workspace.to_string(),
            mapped: true,
            ..Client::default()
        }
    }

    fn named_client(addr: &str, class: &str, title: &str, workspace: &str) -> Client {
        Client {
            address: addr.into(),
            class: class.into(),
            title: title.into(),
            workspace: 0,
            workspace_name: workspace.into(),
            mapped: true,
            ..Client::default()
        }
    }

    fn state(workspaces: Vec<Workspace>, clients: Vec<Client>) -> CompState {
        CompState {
            workspaces,
            clients,
            ..CompState::default()
        }
    }

    #[test]
    fn only_non_empty_normal_workspaces_get_tiles() {
        let comp = state(
            vec![
                ws(1, "1", "DP-1", 2),
                ws(2, "2", "DP-1", 0),
                ws(3, "3", "DP-2", 1),
                ws(-99, "special:magic", "DP-1", 4),
            ],
            vec![
                client("0xa", "foot", "shell", 1),
                client("0xb", "firefox", "news", 1),
                client("0xc", "steam", "game", 3),
            ],
        );
        let tiles = tiles(&comp, "DP-1");
        assert_eq!(
            tiles.iter().map(|t| t.id).collect::<Vec<_>>(),
            [1, 3],
            "empty and special workspaces are left out, order is by id"
        );
        assert_eq!(tiles[0].windows.len(), 2);
        assert_eq!(tiles[0].count, 2);
        assert_eq!(
            tiles[0].windows[0].title, "news",
            "windows are title-sorted"
        );
        assert_eq!(tiles[1].windows[0].class, "steam");
    }

    #[test]
    fn the_active_workspace_of_each_monitor_is_marked() {
        let mon_dp1 = mon("DP-1", 0, 0, 2560, 1440, 1.0, "1");
        let mon_dp2 = mon("DP-2", 2560, 0, 1920, 1080, 1.0, "3");
        let mut on_dp1 = ws(1, "1", "DP-1", 1);
        on_dp1.active = true;
        let mut on_dp2 = ws(3, "3", "DP-2", 1);
        on_dp2.active = true;
        let hidden_here = ws(5, "5", "DP-1", 1);
        let mut comp = state(
            vec![on_dp1, ws(2, "2", "HDMI-A-1", 1), on_dp2, hidden_here],
            vec![
                client("0xa", "foot", "a", 1),
                client("0xb", "foot", "b", 2),
                client("0xc", "foot", "c", 3),
                client("0xd", "foot", "d", 5),
            ],
        );
        comp.monitors = vec![mon_dp1, mon_dp2];
        let on = tiles(&comp, "DP-1");
        let one = on.iter().find(|t| t.id == 1).unwrap();
        let three = on.iter().find(|t| t.id == 3).unwrap();
        let five = on.iter().find(|t| t.id == 5).unwrap();
        assert!(one.current, "active on the invoking monitor");
        assert_eq!(one.on.as_deref(), Some("DP-1"));
        assert!(
            !three.current && three.on.as_deref() == Some("DP-2"),
            "active on another monitor is marked, not current"
        );
        assert!(!five.current && five.on.is_none(), "a hidden workspace is not active");
        assert_eq!(
            on.iter().filter(|t| t.current).count(),
            1,
            "only one workspace is shown on the invoking monitor"
        );
        // Viewed from DP-2 the current marker follows the invoking monitor.
        let on2 = tiles(&comp, "DP-2");
        assert!(on2.iter().find(|t| t.id == 3).unwrap().current);
        assert!(!on2.iter().find(|t| t.id == 1).unwrap().current);
    }

    #[test]
    fn client_rects_are_relative_to_the_workspace_monitor() {
        let comp = CompState {
            workspaces: vec![ws(1, "1", "DP-2", 1)],
            clients: vec![Client {
                address: "0xa".into(),
                class: "foot".into(),
                title: "term".into(),
                workspace: 1,
                workspace_name: "1".into(),
                mapped: true,
                x: 2660,
                y: 100,
                w: 1280,
                h: 720,
                ..Client::default()
            }],
            monitors: vec![
                mon("DP-1", 0, 0, 2560, 1440, 1.0, "1"),
                // 4K at scale 2: 1920x1080 logical, origin 2560.
                mon("DP-2", 2560, 0, 3840, 2160, 2.0, "1"),
            ],
            ..CompState::default()
        };
        let t = &tiles(&comp, "DP-1")[0];
        assert_eq!((t.mon_w, t.mon_h), (1920, 1080));
        assert_eq!((t.windows[0].x, t.windows[0].y), (100, 100));
        assert_eq!((t.windows[0].w, t.windows[0].h), (1280, 720));
    }

    #[test]
    fn focused_window_is_flagged_and_listed_last() {
        let mut a = client("0xa", "foot", "aaa", 1);
        a.focus_history = 2;
        let mut b = client("0xb", "firefox", "zzz", 1);
        b.focus_history = 0;
        let comp = CompState {
            workspaces: vec![ws(1, "1", "DP-1", 2)],
            clients: vec![a, b],
            active: Some("0xb".into()),
            ..CompState::default()
        };
        let t = &tiles(&comp, "DP-1")[0];
        assert_eq!(t.windows.len(), 2);
        assert!(
            t.windows[1].focused && !t.windows[0].focused,
            "focused is last (drawn on top) and flagged"
        );
        assert_eq!(t.windows[1].address, "0xb");
    }

    #[test]
    fn named_workspaces_are_normal_workspaces() {
        // Hyprland's JSON has no id for a named workspace; the tile must carry
        // its name and a `name:` selector the dispatchers understand.
        let comp = state(
            vec![ws(0, "code", "DP-1", 1)],
            vec![named_client("0xa", "foot", "editor", "code")],
        );
        let tiles = tiles(&comp, "DP-1");
        assert_eq!(tiles.len(), 1);
        assert_eq!(tiles[0].id, 0);
        assert_eq!(tiles[0].label(), "code");
        assert_eq!(tiles[0].selector, "name:code");
        assert_eq!(tiles[0].windows[0].title, "editor");
        assert_eq!(
            compositor::workspace_selector(2, "2"),
            "2",
            "numbered workspaces keep their numeric selector"
        );
    }

    #[test]
    fn two_named_workspaces_do_not_share_windows() {
        let comp = state(
            vec![
                ws(0, "alpha", "DP-1", 1),
                ws(0, "beta", "DP-1", 1),
                ws(3, "3", "HDMI-A-1", 1),
            ],
            vec![
                named_client("0xa", "foot", "in alpha", "alpha"),
                named_client("0xb", "firefox", "in beta", "beta"),
                client("0xc", "steam", "in three", 3),
            ],
        );
        let tiles = tiles(&comp, "DP-1");
        assert_eq!(tiles.len(), 3);
        let alpha = tiles.iter().find(|t| t.name == "alpha").unwrap();
        let beta = tiles.iter().find(|t| t.name == "beta").unwrap();
        let three = tiles.iter().find(|t| t.id == 3).unwrap();
        assert_eq!(alpha.windows.len(), 1);
        assert_eq!(alpha.windows[0].title, "in alpha");
        assert_eq!(alpha.count, 1);
        assert_eq!(beta.windows[0].title, "in beta");
        assert_eq!(three.windows[0].title, "in three");
    }

    #[test]
    fn hidden_windows_are_not_listed_but_still_counted() {
        let mut hidden = client("0xb", "discord", "secret", 1);
        hidden.hidden = true;
        let comp = state(
            vec![ws(1, "1", "DP-1", 2)],
            vec![client("0xa", "foot", "shell", 1), hidden],
        );
        let tiles = tiles(&comp, "DP-1");
        assert_eq!(tiles[0].windows.len(), 1);
        assert_eq!(tiles[0].count, 2, "the tile still says two windows");
    }

    #[test]
    fn the_apply_decision_swaps_when_active_elsewhere() {
        // Active on another monitor: swap with the invoking monitor's current
        // workspace, including a named one.
        assert_eq!(
            decide(Some("HDMI-A-1"), "HDMI-A-1", "DP-1", Some("name:code"), "2"),
            Apply::Swap("name:code".into())
        );
        assert_eq!(
            decide(Some("HDMI-A-1"), "HDMI-A-1", "DP-1", Some("1"), "2"),
            Apply::Swap("1".into())
        );
        // Active elsewhere with nothing to swap back: plain move.
        assert_eq!(
            decide(Some("HDMI-A-1"), "HDMI-A-1", "DP-1", None, "2"),
            Apply::Move
        );
        // Already active on the invoking monitor: just focus it.
        assert_eq!(
            decide(Some("DP-1"), "DP-1", "DP-1", Some("1"), "1"),
            Apply::Focus
        );
        // Inactive on the invoking monitor (hidden): focus it there.
        assert_eq!(
            decide(None, "DP-1", "DP-1", Some("1"), "3"),
            Apply::Focus
        );
        // Inactive elsewhere: bring it over without swapping.
        assert_eq!(
            decide(None, "HDMI-A-1", "DP-1", Some("1"), "2"),
            Apply::Move
        );
        // No invoking monitor to swap with.
        assert_eq!(decide(Some("DP-1"), "DP-1", "", Some("1"), "1"), Apply::Focus);
    }

    fn rect_inside(inner: Rect, outer: Rect) -> bool {
        inner.x >= outer.x
            && inner.y >= outer.y
            && inner.right() <= outer.right()
            && inner.bottom() <= outer.bottom()
    }

    fn overlap(a: Rect, b: Rect) -> bool {
        a.x < b.right() && b.x < a.right() && a.y < b.bottom() && b.y < a.bottom()
    }

    #[test]
    fn the_grid_fits_the_output_and_orders_tiles_row_major() {
        for (sw, sh) in [(2560, 1440), (1920, 1080), (1280, 720), (640, 360)] {
            for n in 1..=7usize {
                for aspect in [16.0 / 9.0, 16.0 / 10.0, 4.0 / 3.0, 0.5] {
                    let l = overview_layout(sw, sh, n, aspect);
                    assert_eq!(l.tiles.len(), n, "{sw}x{sh} n={n}");
                    assert!(l.cols >= 1 && l.cols <= n);
                    assert!(l.tile_w > 0 && l.tile_h > 0);
                    assert!(
                        rect_inside(l.card, Rect::new(0, 0, sw, sh)),
                        "card inside output at {sw}x{sh}"
                    );
                    assert!(
                        rect_inside(l.title, l.card),
                        "title inside content bounds at {sw}x{sh}"
                    );
                    assert!(
                        rect_inside(l.hint, l.card),
                        "hint inside content bounds at {sw}x{sh}"
                    );
                    assert!(
                        l.title.bottom() <= l.grid.y && l.grid.bottom() <= l.hint.y,
                        "title is above the grid and hint below it at {sw}x{sh}"
                    );
                    assert!(
                        rect_inside(l.grid, l.card),
                        "grid inside card at {sw}x{sh}"
                    );
                    for (i, r) in l.tiles.iter().enumerate() {
                        assert_eq!((r.w, r.h), (l.tile_w, l.tile_h));
                        assert!(
                            rect_inside(*r, l.grid),
                            "tile {i} inside grid at {sw}x{sh} n={n} aspect={aspect}"
                        );
                        for other in &l.tiles[i + 1..] {
                            assert!(!overlap(*r, *other), "tiles overlap at {sw}x{sh} n={n}");
                        }
                        // Row-major order: y never decreases, x increases in a row.
                        if i > 0 {
                            let prev = l.tiles[i - 1];
                            assert!(r.y >= prev.y);
                            if r.y == prev.y {
                                assert!(r.x > prev.x);
                            }
                        }
                    }
                    let got = l.tile_w as f32 / l.tile_h as f32;
                    assert!(
                        (got - aspect).abs() < 0.12,
                        "tile aspect {got} vs {aspect} at {sw}x{sh} n={n}"
                    );
                }
            }
        }
        let empty = overview_layout(1920, 1080, 0, 16.0 / 9.0);
        assert!(empty.tiles.is_empty());
        assert_eq!(empty.tile_w, 0);
        assert_eq!(empty.cols, 0);
        assert!(rect_inside(empty.grid, empty.card));
    }

    #[test]
    fn a_single_tile_uses_the_grid_and_aspect() {
        let l = overview_layout(1920, 1080, 1, 16.0 / 9.0);
        assert_eq!(l.tiles.len(), 1);
        assert_eq!(l.cols, 1);
        let t = l.tiles[0];
        assert!(t.w > 800 && t.h > 450, "one tile gets most of the output: {t:?}");
        assert!(rect_inside(t, l.grid));
    }

    #[test]
    fn tile_shadows_are_soft_layers_clipped_to_the_screen() {
        let screen = Rect::new(0, 0, 1000, 800);
        let tile = Rect::new(100, 100, 400, 225);
        let mut items = Vec::new();
        push_shadow(&mut items, screen, tile, 1.0, 1.0, shadow_unit(tile.h));
        assert_eq!(items.len(), SHADOW_LAYERS.len());
        let mut alphas = Vec::new();
        for it in &items {
            match it {
                Item::Shape {
                    points,
                    color,
                    tag,
                } => {
                    assert!(tag.is_none(), "shadows do not take clicks");
                    assert!(color[3] > 0);
                    alphas.push(color[3]);
                    for &(x, y) in points.iter() {
                        assert!(
                            x >= 0.0 && x <= 1000.0 && y >= 0.0 && y <= 800.0,
                            "shadow point ({x},{y}) outside the screen"
                        );
                    }
                }
                _ => panic!("a shadow layer is a shape"),
            }
        }
        alphas.sort_unstable();
        alphas.dedup();
        assert_eq!(alphas.len(), SHADOW_LAYERS.len(), "distinct soft layers");

        // A tile at the screen edge has its shadow clipped to the output.
        let mut edge = Vec::new();
        push_shadow(&mut edge, screen, Rect::new(0, 0, 400, 225), 1.0, 1.0, 1.0);
        assert!(!edge.is_empty());
        for it in &edge {
            if let Item::Shape { points, .. } = it {
                for &(x, y) in points.iter() {
                    assert!(x >= 0.0 && y >= 0.0, "clipped at the top-left edge");
                    assert!(x <= 1000.0 && y <= 800.0);
                }
            }
        }
        assert!(shadow_unit(225) < shadow_unit(700));
    }

    #[test]
    fn window_cards_scale_from_the_monitor_and_keep_a_pixel_gap() {
        let tile = Rect::new(0, 0, 400, 225);
        let full = WsWindow {
            x: 0,
            y: 0,
            w: 2560,
            h: 1440,
            ..WsWindow::default()
        };
        assert_eq!(
            window_rect(&full, tile, 2560, 1440),
            tile,
            "a fullscreen window covers the whole tile picture"
        );
        // Two side-by-side windows with a 4 px Hyprland gap between them:
        // at this scale the raw gap rounds to 0 px; the seam keeps 1 px.
        let left = WsWindow {
            x: 0,
            y: 0,
            w: 1278,
            h: 1440,
            ..WsWindow::default()
        };
        let right = WsWindow {
            x: 1282,
            y: 0,
            w: 1278,
            h: 1440,
            ..WsWindow::default()
        };
        let l = window_rect(&left, tile, 2560, 1440);
        let r = window_rect(&right, tile, 2560, 1440);
        assert!(l.x == 0 && l.y == 0);
        assert!(rect_inside(l, tile) && rect_inside(r, tile));
        assert!(
            r.x >= l.right() + 1,
            "at least a 1 px gap: left={l:?} right={r:?}"
        );
        // Half-screen layouts land on the right halves.
        let half = WsWindow {
            x: 1280,
            y: 0,
            w: 1280,
            h: 1440,
            ..WsWindow::default()
        };
        let h = window_rect(&half, tile, 2560, 1440);
        assert_eq!(h.x, 200);
        assert!(h.w >= 198 && h.w <= 200);
        assert_eq!(h.h, 224, "the seam only trims off a partial tile edge");
    }

    #[test]
    fn window_cards_are_clamped_to_the_monitor() {
        let tile = Rect::new(10, 20, 192, 108);
        let off = WsWindow {
            x: -500,
            y: -500,
            w: 200,
            h: 200,
            ..WsWindow::default()
        };
        let r = window_rect(&off, tile, 1920, 1080);
        assert_eq!(r.x, tile.x);
        assert_eq!(r.y, tile.y);
        assert!(rect_inside(r, tile));
        let outside = WsWindow {
            x: 5000,
            y: 5000,
            w: 100,
            h: 100,
            ..WsWindow::default()
        };
        let z = window_rect(&outside, tile, 1920, 1080);
        assert_eq!((z.w, z.h), (0, 0), "fully off the monitor draws nothing");
        // A floating window hanging off the right edge is clipped.
        let edge = WsWindow {
            x: 1880,
            y: 1040,
            w: 200,
            h: 100,
            ..WsWindow::default()
        };
        let e = window_rect(&edge, tile, 1920, 1080);
        assert!(rect_inside(e, tile) && e.w >= 1 && e.h >= 1);
    }

    #[test]
    fn hit_testing_prefers_the_top_card_then_the_tile() {
        let tile0 = Rect::new(0, 0, 400, 300);
        let tile1 = Rect::new(420, 0, 400, 300);
        // Later windows are drawn on top (focused last).
        let under = Rect::new(10, 10, 200, 150);
        let over = Rect::new(100, 100, 200, 150);
        let tiles = vec![(tile0, vec![under, over]), (tile1, vec![])];
        assert_eq!(hit_test(&tiles, 150.0, 150.0), Some(WsHit::Window(0, 1)));
        assert_eq!(hit_test(&tiles, 20.0, 20.0), Some(WsHit::Window(0, 0)));
        assert_eq!(hit_test(&tiles, 390.0, 290.0), Some(WsHit::Tile(0)));
        assert_eq!(hit_test(&tiles, 500.0, 50.0), Some(WsHit::Tile(1)));
        assert_eq!(
            hit_test(&tiles, 410.0, 50.0),
            None,
            "the gap between tiles is not a target"
        );
        assert_eq!(hit_test(&tiles, 900.0, 50.0), None);
        assert_eq!(
            hit_test(&[(tile0, vec![Rect::new(10, 10, 0, 0)])], 10.0, 10.0),
            Some(WsHit::Tile(0)),
            "zero-size cards are ignored"
        );
    }

    #[test]
    fn selection_follows_the_grid_order() {
        // 5 tiles in a 3-column grid:
        // 0 1 2
        // 3 4
        let cols = 3;
        let n = 5;
        assert_eq!(select_nav(0, Nav::Right, cols, n), 1);
        assert_eq!(select_nav(2, Nav::Right, cols, n), 3);
        assert_eq!(select_nav(4, Nav::Right, cols, n), 0, "wraps at the end");
        assert_eq!(select_nav(0, Nav::Left, cols, n), 4, "wraps at the start");
        assert_eq!(select_nav(3, Nav::Left, cols, n), 2);
        assert_eq!(select_nav(1, Nav::Down, cols, n), 4);
        assert_eq!(select_nav(4, Nav::Down, cols, n), 1, "wraps to the top row");
        assert_eq!(select_nav(2, Nav::Down, cols, n), 2, "no tile below: stays");
        assert_eq!(select_nav(2, Nav::Up, cols, n), 2, "no tile above");
        assert_eq!(select_nav(1, Nav::Up, cols, n), 4, "wraps to the bottom row");
        assert_eq!(select_nav(3, Nav::Up, cols, n), 0);
        assert_eq!(select_nav(4, Nav::Up, cols, n), 1);
        assert_eq!(select_nav(0, Nav::PageDown, cols, n), 3);
        assert_eq!(select_nav(3, Nav::PageUp, cols, n), 0);
        assert_eq!(select_nav(2, Nav::PageDown, cols, n), 4, "clamps at the end");
        assert_eq!(select_nav(3, Nav::Home, cols, n), 0);
        assert_eq!(select_nav(0, Nav::End, cols, n), 4);
        assert_eq!(select_nav(0, Nav::Right, 1, 1), 0, "a single tile stays");
        assert_eq!(select_nav(2, Nav::Right, cols, 0), 0, "empty selects nothing");
    }

    #[test]
    fn a_drag_starts_only_after_the_threshold() {
        let start = (100.0, 100.0);
        assert!(!drag_started(start, (100.0, 100.0)));
        assert!(!drag_started(start, (102.0, 102.0)));
        assert!(!drag_started(start, (105.5, 100.0)), "still a click just below");
        assert!(drag_started(start, (106.0, 100.0)), "exactly the threshold starts");
        assert!(drag_started(start, (100.0, 93.0)), "negative direction counts");
        assert!(!drag_started(start, (104.0, 104.0)), "diagonal is Euclidean");
        assert!(drag_started(start, (105.0, 105.0)), "diagonal distance counts");
    }

    #[test]
    fn dropping_picks_the_tile_under_the_pointer() {
        let tiles = vec![
            Rect::new(10, 20, 100, 80),
            Rect::new(120, 20, 100, 80),
            Rect::new(10, 110, 100, 80),
        ];
        assert_eq!(drop_target(&tiles, 10.0, 20.0), Some(0), "top-left edge is inside");
        assert_eq!(drop_target(&tiles, 109.0, 99.0), Some(0), "inside a tile");
        assert_eq!(drop_target(&tiles, 120.0, 20.0), Some(1));
        assert_eq!(drop_target(&tiles, 50.0, 150.0), Some(2));
        assert_eq!(drop_target(&tiles, 110.0, 50.0), None, "the gap is not a target");
        assert_eq!(drop_target(&tiles, 250.0, 50.0), None, "outside every tile");
        assert_eq!(drop_target(&[], 10.0, 20.0), None);
    }

    #[test]
    fn the_drop_decision_moves_without_swapping_and_focuses_only_the_invoking_tiles() {
        // Dropped back where it came from: nothing.
        assert_eq!(
            decide_drop("2", Some("2"), Some("DP-1"), "DP-1"),
            DropDecision::Noop
        );
        // Dropped outside every tile: nothing.
        assert_eq!(
            decide_drop("2", None, None, "DP-1"),
            DropDecision::Noop
        );
        // Dropped on the workspace active on the invoking monitor: move and
        // focus the window there.
        assert_eq!(
            decide_drop("2", Some("1"), Some("DP-1"), "DP-1"),
            DropDecision::Move {
                selector: "1".into(),
                focus: true
            }
        );
        // Dropped on a workspace active on another monitor: just move it
        // (no swap, no focus).
        assert_eq!(
            decide_drop("1", Some("3"), Some("HDMI-A-1"), "DP-1"),
            DropDecision::Move {
                selector: "3".into(),
                focus: false
            }
        );
        // Dropped on an inactive workspace: just move it.
        assert_eq!(
            decide_drop("1", Some("5"), None, "DP-1"),
            DropDecision::Move {
                selector: "5".into(),
                focus: false
            }
        );
        // Named workspace selectors compare and move like numbered ones.
        assert_eq!(
            decide_drop("name:code", Some("name:code"), Some("DP-1"), "DP-1"),
            DropDecision::Noop
        );
        assert_eq!(
            decide_drop("name:code", Some("1"), Some("DP-1"), "DP-1"),
            DropDecision::Move {
                selector: "1".into(),
                focus: true
            }
        );
        // No invoking monitor to recognise: only move.
        assert_eq!(
            decide_drop("2", Some("1"), Some("DP-1"), ""),
            DropDecision::Move {
                selector: "1".into(),
                focus: false
            }
        );
    }

    fn drag_over_tiles() -> (Vec<WsTile>, Vec<Rect>, WsDrag) {
        let win = |addr: &str, x: i32| WsWindow {
            address: addr.into(),
            x,
            y: 0,
            w: 500,
            h: 1000,
            ..WsWindow::default()
        };
        let tiles = vec![
            WsTile {
                selector: "1".into(),
                on: Some("DP-1".into()),
                ..WsTile::default()
            },
            WsTile {
                selector: "2".into(),
                on: Some("DP-1".into()),
                mon_w: 1000,
                mon_h: 1000,
                windows: vec![win("0xa", 0), win("0xb", 500)],
                ..WsTile::default()
            },
            WsTile {
                selector: "3".into(),
                on: Some("HDMI-A-1".into()),
                ..WsTile::default()
            },
        ];
        let rects = vec![
            Rect::new(0, 0, 100, 100),
            Rect::new(110, 0, 100, 100),
            Rect::new(220, 0, 100, 100),
        ];
        let drag = WsDrag {
            source_selector: "2".into(),
            window: WsWindow::default(),
            address: "0xa".into(),
            grab: (10.0, 10.0),
            start: (130.0, 50.0),
            pos: (50.0, 50.0),
            size: (50, 50),
            started: false,
        };
        (tiles, rects, drag)
    }

    #[test]
    fn the_hover_target_skips_the_source_empty_space_and_pre_threshold_drags() {
        let (tiles, rects, mut drag) = drag_over_tiles();
        assert_eq!(
            hover_target(&drag, &tiles, &rects, "DP-1"),
            None,
            "not dragged past the threshold yet"
        );
        drag.started = true;
        drag.pos = (50.0, 50.0);
        assert_eq!(
            hover_target(&drag, &tiles, &rects, "DP-1"),
            Some(DropTarget::Tile(0)),
            "the invoking monitor's tile is a target"
        );
        drag.pos = (130.0, 50.0);
        assert_eq!(
            hover_target(&drag, &tiles, &rects, "DP-1"),
            None,
            "the dragged card itself is not a target"
        );
        drag.pos = (159.5, 50.0);
        assert_eq!(
            hover_target(&drag, &tiles, &rects, "DP-1"),
            None,
            "the seam (empty space) of the source tile is not a target"
        );
        drag.pos = (180.0, 50.0);
        assert_eq!(
            hover_target(&drag, &tiles, &rects, "DP-1"),
            Some(DropTarget::Card(1, 1)),
            "another card on the source tile is the swap target"
        );
        drag.pos = (270.0, 50.0);
        assert_eq!(
            hover_target(&drag, &tiles, &rects, "DP-1"),
            Some(DropTarget::Tile(2)),
            "a tile active on another monitor is a target"
        );
        drag.pos = (105.0, 50.0);
        assert_eq!(
            hover_target(&drag, &tiles, &rects, "DP-1"),
            None,
            "the gap is no target"
        );
        // A card on another tile still targets that tile, not a single card.
        drag.pos = (50.0, 50.0);
        let mut with_card = tiles.clone();
        with_card[0].mon_w = 1000;
        with_card[0].mon_h = 1000;
        with_card[0].windows.push(WsWindow {
            address: "0xc".into(),
            x: 0,
            y: 0,
            w: 1000,
            h: 1000,
            ..WsWindow::default()
        });
        assert_eq!(
            hover_target(&drag, &with_card, &rects, "DP-1"),
            Some(DropTarget::Tile(0)),
            "another tile is highlighted as a whole tile"
        );
    }

    #[test]
    fn the_target_drop_swaps_on_another_card_of_the_source_tile() {
        let (mut tiles, _rects, drag) = drag_over_tiles();
        tiles[0].windows.push(WsWindow {
            address: "0xc".into(),
            ..WsWindow::default()
        });
        assert_eq!(
            decide_target_drop(&drag, None, &tiles, "DP-1"),
            DropDecision::Noop
        );
        assert_eq!(
            decide_target_drop(&drag, Some(DropTarget::Card(1, 1)), &tiles, "DP-1"),
            DropDecision::Swap {
                address: "0xb".into()
            }
        );
        assert_eq!(
            decide_target_drop(&drag, Some(DropTarget::Card(1, 0)), &tiles, "DP-1"),
            DropDecision::Noop,
            "dropping on its own card does nothing"
        );
        assert_eq!(
            decide_target_drop(&drag, Some(DropTarget::Card(0, 0)), &tiles, "DP-1"),
            DropDecision::Noop,
            "a card on another tile is not a swap"
        );
        assert_eq!(
            decide_target_drop(&drag, Some(DropTarget::Tile(0)), &tiles, "DP-1"),
            DropDecision::Move {
                selector: "1".into(),
                focus: true
            },
            "another tile still moves the window there"
        );
        assert_eq!(
            decide_target_drop(&drag, Some(DropTarget::Tile(2)), &tiles, "DP-1"),
            DropDecision::Move {
                selector: "3".into(),
                focus: false
            },
            "a tile active on another monitor is a move-only drop"
        );
        assert_eq!(
            decide_target_drop(&drag, Some(DropTarget::Tile(1)), &tiles, "DP-1"),
            DropDecision::Noop,
            "the source tile itself is a no-op"
        );
        assert_eq!(
            decide_target_drop(&drag, Some(DropTarget::Card(9, 0)), &tiles, "DP-1"),
            DropDecision::Noop,
            "a stale target does nothing"
        );
    }

    #[test]
    fn the_highlight_rect_covers_the_target_tile_or_card() {
        let (tiles, rects, _) = drag_over_tiles();
        assert_eq!(
            target_rect(DropTarget::Tile(0), &tiles, &rects),
            Some(rects[0])
        );
        assert_eq!(
            target_rect(DropTarget::Card(1, 1), &tiles, &rects),
            Some(Rect::new(160, 0, 49, 99)),
            "the card's own drawn rect (with its 1 px seam)"
        );
        assert_eq!(target_rect(DropTarget::Tile(7), &tiles, &rects), None);
        assert_eq!(target_rect(DropTarget::Card(1, 7), &tiles, &rects), None);
        assert_eq!(
            target_rect(DropTarget::Card(0, 0), &tiles, &rects),
            None,
            "a tile with no windows has no card to highlight"
        );
    }

    #[test]
    fn the_hint_names_the_same_tile_swap_and_fits_small_outputs() {
        assert!(HINT.contains("same tile"));
        assert!(HINT.contains("swap"));
        let first = |list: &[&str]| {
            list.iter()
                .find_map(|p| crate::ui::render::font::Painter::new(p).ok())
                .expect("a test font")
        };
        let fonts = crate::ui::render::font::FontSet::new(
            first(crate::config::MONO_FONTS),
            first(crate::config::SANS_FONTS),
        );
        for (sw, sh) in [
            (640, 360),
            (800, 600),
            (1280, 720),
            (1920, 1080),
            (2560, 1440),
        ] {
            for n in [0, 4, 7] {
                let l = overview_layout(sw, sh, n, 16.0 / 9.0);
                let w = fonts.measure(Family::Sans, HINT, theme::TYPE_LABEL_SMALL, 0.0);
                assert!(
                    w <= l.hint.w,
                    "hint is {w}px wide, footer is {}px at {sw}x{sh}",
                    l.hint.w
                );
                let node: crate::ui::scene::Node = TextNode::new(HINT)
                    .size(theme::TYPE_LABEL_SMALL)
                    .family(Family::Sans)
                    .halign(HAlign::Left)
                    .valign(VAlign::Center)
                    .into();
                let items = scene::layout(&node, l.hint, &fonts);
                let bounds = items
                    .first()
                    .map(|i| scene::item_bounds(i, &fonts))
                    .expect("the hint draws");
                assert!(
                    rect_inside(bounds, l.card),
                    "hint bounds {bounds:?} spill out of the card {:?} at {sw}x{sh} n={n}",
                    l.card
                );
            }
        }
    }

    #[test]
    fn the_ghost_follows_the_pointer_inside_the_screen() {
        let size = (80, 60);
        let grab = (20.0, 15.0);
        let r = ghost_rect((200.0, 150.0), grab, size, 1000, 800);
        assert_eq!(r, Rect::new(180, 135, 80, 60));
        let moved = ghost_rect((250.0, 185.0), grab, size, 1000, 800);
        assert_eq!((moved.x, moved.y), (r.x + 50, r.y + 35));
        assert_eq!((moved.w, moved.h), size);
        // Kept inside the output at the edges.
        assert_eq!(
            ghost_rect((5.0, 5.0), grab, size, 1000, 800),
            Rect::new(0, 0, 80, 60)
        );
        assert_eq!(
            ghost_rect((995.0, 795.0), grab, size, 1000, 800),
            Rect::new(920, 740, 80, 60)
        );
    }

    #[test]
    fn drag_motion_outside_the_surface_cancels_like_a_leave() {
        // The logical 640 x 360 nested output; a held button keeps sending
        // motion at x up to 760 instead of a leave.
        assert!(pointer_in_surface((0.0, 0.0), 640, 360));
        assert!(pointer_in_surface((639.9, 359.9), 640, 360));
        assert!(pointer_in_surface((320.0, 180.0), 640, 360));
        assert!(!pointer_in_surface((640.0, 180.0), 640, 360), "right edge is out");
        assert!(!pointer_in_surface((760.0, 180.0), 640, 360), "far past the edge");
        assert!(!pointer_in_surface((100.0, 360.0), 640, 360), "bottom edge is out");
        assert!(!pointer_in_surface((-0.1, 100.0), 640, 360), "left is out");
        assert!(!pointer_in_surface((100.0, -1.0), 640, 360), "top is out");
        assert!(!pointer_in_surface((320.0, 180.0), 0, 0), "no surface");
    }
}
