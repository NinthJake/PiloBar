//! The app launcher's face: the wallpaper strip, the search field, Home's
//! tiles, the results led by their best match and the full list, above a
//! footer of power buttons.
//!
//! The search field never moves on screen: the card grows and shrinks around
//! it. What it shows is a run of blocks (heading, tile row, hero, list row);
//! when they do not all fit, the run containing the selection is drawn.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::sync::{Arc, Weak};

use crate::app::surface::Hit;
use crate::app::AppState;
use crate::config::{self, alpha, glyph};
use crate::model::{
    AppHit, IconPx, LauncherItem, LauncherView, Panel, PowerAction, SectionKind, Target,
    LAUNCHER_COLUMNS,
};
use crate::panels::PanelScene;
use crate::services::wallpaper::{Job, Loader};
use crate::ui::anim::Anim;
use crate::ui::components;
use crate::ui::render::fb::Rect;
use crate::ui::render::font::{Family, FontSet};
use crate::ui::scene::style::Insets;
use crate::ui::scene::{
    self, Frame, HAlign, ImageNode, Item, Node, RectNode, Row, Style, TextNode,
};
use crate::ui::theme;

const CARD_W: u32 = 680;
const ANCHORED_W: u32 = 460;
const MAX_H: u32 = 660;
const PAD: u32 = theme::SPACE_LG;
/// The strip's distance from the card's edges.
const INSET: u32 = 8;
const STRIP_H: u32 = 96;
/// Card height below which the strip is left out: the list needs the room.
const STRIP_MIN_H: u32 = 480;
const GAP: u32 = 8;
const BLOCK_GAP: u32 = 4;
/// Divider, gap and the 40 px footer, with the gap above them.
const FOOT_H: u32 = GAP + 1 + GAP + 40;
const HEADING_H: u32 = 22;
const ROW_H: u32 = 40;
const HERO_ICON: u32 = 56;
const CHIP_H: u32 = 32;
const TILE_GAP: u32 = 8;
/// Raster sizes are twice the drawn ones, so scale 2 stays sharp.
const HERO_PX: u32 = HERO_ICON * 2;
pub const ROW_ICON_PX: u32 = 52;
/// Stagger of the entrance, per item, and each item's own duration.
const STAGGER: f32 = 0.018;
const RISE: f32 = 0.12;
const STAGGER_ITEMS: usize = 8;
const OPEN_DONE: f32 = STAGGER * STAGGER_ITEMS as f32 + RISE;

/// Where the card sits on one screen, apart from what it holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Geometry {
    pub x: u32,
    pub w: u32,
    /// The search field's top: fixed, whatever the card holds.
    pub field_y: u32,
    pub field_h: u32,
    pub tile_h: u32,
    /// Card height above the field with the strip, or without (`PAD`).
    pub strip_above: u32,
    /// The field sits above the footer (a bar on the bottom edge).
    pub bottom: bool,
    max_h: u32,
    screen_h: u32,
    top: u32,
}

impl Geometry {
    /// `anchor` is the bar widget's x when the launcher hangs from the bar.
    pub fn new(sw: u32, sh: u32, anchor: Option<f32>, bottom_edge: bool) -> Self {
        let field_h = if sh < 480 { 48 } else { 56 };
        let tile_h = if sh < 480 { 84 } else { 96 };
        let bar = config::BAR_H + 6;
        let (w, max_h, top) = match anchor {
            None => {
                let max_h = MAX_H.min(sh.saturating_sub(40));
                (
                    CARD_W.min(sw.saturating_sub(40)),
                    max_h,
                    sh.saturating_sub(max_h) / 2,
                )
            }
            Some(_) => {
                let max_h = MAX_H.min(sh.saturating_sub(bar + 14));
                (ANCHORED_W.min(sw.saturating_sub(16)), max_h, bar)
            }
        };
        let x = match anchor {
            None => sw.saturating_sub(w) / 2,
            Some(cx) => crate::app::panel_x(Some(cx), sw.max(w + 16), w),
        };
        let strip_above = if max_h >= STRIP_MIN_H {
            INSET + STRIP_H + INSET
        } else {
            PAD
        };
        let bottom = bottom_edge && anchor.is_some();
        let field_y = if bottom {
            sh.saturating_sub(bar + PAD + FOOT_H + field_h)
        } else {
            top + strip_above
        };
        Self {
            x,
            w,
            field_y,
            field_h,
            tile_h,
            strip_above,
            bottom,
            max_h,
            screen_h: sh,
            top,
        }
    }

    pub fn inner(&self) -> u32 {
        self.w.saturating_sub(2 * PAD)
    }

    /// Height the blocks may take. Home stays inside the largest card; the
    /// lists, which have no strip, may use the strip's room below the field.
    pub fn room(&self, home: bool) -> u32 {
        let above = if home { self.strip_above } else { PAD };
        let below = self.field_h + GAP + FOOT_H + PAD;
        if self.bottom {
            return self.max_h.saturating_sub(above + below);
        }
        let mut limit = self.field_y.saturating_sub(above) + self.max_h;
        if !home {
            limit = limit.min(self.screen_h.saturating_sub(20));
        }
        limit
            .min(self.top + self.max_h + if home { 0 } else { self.strip_above })
            .saturating_sub(self.field_y + below)
    }

    /// The card for `strip` (0..1 of the strip shown) and `content` px of
    /// blocks.
    pub fn card(&self, strip: f32, content: f32) -> Rect {
        let above = PAD + ((self.strip_above - PAD) as f32 * strip.clamp(0.0, 1.0)).round() as u32;
        let content = content.max(0.0).round() as u32;
        let below = self.field_h + FOOT_H + PAD;
        let (above, below) = if self.bottom {
            (above + content + GAP, below)
        } else {
            (above, below + GAP + content)
        };
        let y = self.field_y.saturating_sub(above);
        Rect::new(self.x, y, self.w, self.field_y - y + below)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlockKind {
    Heading(&'static str),
    /// `len` tiles from item `start`.
    Tiles {
        start: usize,
        len: usize,
    },
    Hero(usize),
    Row(usize),
    All(usize),
    Empty,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Block {
    pub kind: BlockKind,
    pub h: u32,
}

impl Block {
    fn holds(&self, item: usize) -> bool {
        match self.kind {
            BlockKind::Tiles { start, len } => (start..start + len).contains(&item),
            BlockKind::Hero(i) | BlockKind::Row(i) | BlockKind::All(i) => i == item,
            BlockKind::Heading(_) | BlockKind::Empty => false,
        }
    }
}

pub fn height(blocks: &[Block]) -> u32 {
    blocks.iter().map(|b| b.h).sum::<u32>() + BLOCK_GAP * blocks.len().saturating_sub(1) as u32
}

/// The run of blocks to draw in `room`: from the top while the selected one
/// fits there, else ending at it. A heading is never left last.
pub fn window(blocks: &[Block], sel: usize, room: u32) -> std::ops::Range<usize> {
    if blocks.is_empty() {
        return 0..0;
    }
    let at = blocks.iter().position(|b| b.holds(sel)).unwrap_or(0);
    let mut start = 0;
    while start < at && height(&blocks[start..=at]) > room {
        start += 1;
    }
    let mut end = at + 1;
    while end < blocks.len() && height(&blocks[start..=end]) <= room {
        end += 1;
    }
    while end > at + 1 && matches!(blocks[end - 1].kind, BlockKind::Heading(_)) {
        end -= 1;
    }
    start..end
}

/// Lay chips of `widths` into lines of `max_w`: (line, x) per chip.
fn chip_places(widths: &[u32], max_w: u32) -> Vec<(u32, u32)> {
    let (mut line, mut x) = (0, 0);
    widths
        .iter()
        .map(|&w| {
            if x > 0 && x + w > max_w {
                line += 1;
                x = 0;
            }
            let place = (line, x);
            x += w + GAP;
            place
        })
        .collect()
}

fn chip_widths(app: &AppState, item: usize) -> Vec<u32> {
    let Some(LauncherItem::App(hit)) = app.model.launcher_results.get(item) else {
        return Vec::new();
    };
    let Some(entry) = app.model.apps.get(hit.app) else {
        return Vec::new();
    };
    entry
        .actions
        .iter()
        .map(|a| {
            app.fonts.measure(
                Family::Sans,
                &a.name,
                theme::TYPE_BODY_MEDIUM,
                theme::TRACK_LABEL,
            ) + 2 * theme::SPACE_MD
        })
        .collect()
}

/// How many lines the chips of `item` take wrapped into `max_w`.
fn chip_lines(app: &AppState, item: usize, max_w: u32) -> u32 {
    chip_places(&chip_widths(app, item), max_w)
        .last()
        .map_or(0, |&(line, _)| line + 1)
}

fn lines_h(lines: u32) -> u32 {
    (lines * (CHIP_H + GAP)).saturating_sub(GAP)
}

/// The chip lines that go into `h`; never less than one.
fn lines_in(h: u32) -> u32 {
    ((h + GAP) / (CHIP_H + GAP)).max(1)
}

/// The first chip line drawn when `max` fit: the focused chip's stays in.
fn first_line(focused: Option<u32>, max: u32) -> u32 {
    focused.map_or(0, |line| (line + 1).saturating_sub(max))
}

/// What the hero takes around its chips: padding, name and description.
const HERO_FIXED: u32 = 2 * theme::SPACE_MD + 24 + 18 + GAP;

/// The hero with `lines` of chips, cut to what `room` holds.
fn hero_h(lines: u32, room: u32) -> u32 {
    if lines == 0 {
        return HERO_ICON.max(24 + 18) + 2 * theme::SPACE_MD;
    }
    HERO_FIXED + lines_h(lines.min(lines_in(room.saturating_sub(HERO_FIXED))))
}

/// A list row opened on `lines` of chips, cut the same way.
fn row_h(lines: u32, room: u32) -> u32 {
    if lines == 0 {
        return ROW_H;
    }
    ROW_H + GAP + lines_h(lines.min(lines_in(room.saturating_sub(ROW_H + GAP))))
}

/// Width the hero's text and chips have, right of its icon.
fn hero_text_w(inner: u32) -> u32 {
    inner.saturating_sub(HERO_ICON + 3 * theme::SPACE_MD)
}

fn row_chip_w(inner: u32) -> u32 {
    inner.saturating_sub(ROW_ICON_PX / 2 + 3 * theme::SPACE_SM)
}

fn blocks(app: &AppState, geo: &Geometry) -> Vec<Block> {
    let model = &app.model;
    let view = model.launcher_view;
    let inner = geo.inner();
    // No block may be taller than this: the window cannot cut one.
    let room = geo.room(view == LauncherView::Home);
    let mut out: Vec<Block> = Vec::new();
    let mut push = |kind, h| out.push(Block { kind, h });
    for s in &model.launcher_sections {
        let range = s.start..s.start + s.len;
        match s.kind {
            SectionKind::All => push(BlockKind::All(s.start), ROW_H),
            SectionKind::TopHit => {
                let lines = chip_lines(app, s.start, hero_text_w(inner));
                push(BlockKind::Hero(s.start), hero_h(lines, room));
            }
            kind => {
                let title = match kind {
                    SectionKind::Pinned => "Pinned",
                    SectionKind::Recent => "Recent",
                    SectionKind::Files => "Files",
                    _ if view == LauncherView::AllApps => "All apps",
                    _ => "Apps",
                };
                push(BlockKind::Heading(title), HEADING_H);
                if view == LauncherView::Home {
                    for start in range.clone().step_by(LAUNCHER_COLUMNS) {
                        let len = LAUNCHER_COLUMNS.min(range.end - start);
                        push(BlockKind::Tiles { start, len }, geo.tile_h);
                    }
                } else {
                    for i in range {
                        // The row whose chips have the keyboard opens up to
                        // show them.
                        let open = i == model.launcher_sel && model.launcher_action.is_some();
                        let lines = if open {
                            chip_lines(app, i, row_chip_w(inner))
                        } else {
                            0
                        };
                        push(BlockKind::Row(i), row_h(lines, room));
                    }
                }
            }
        }
    }
    if model.launcher_results.is_empty() {
        push(BlockKind::Empty, ROW_H);
    }
    out
}

struct Plan {
    geo: Geometry,
    blocks: Vec<Block>,
    home: bool,
}

fn plan(app: &AppState, out_idx: usize) -> Option<Plan> {
    let out = app.outs.get(out_idx)?;
    let geo = Geometry::new(
        out.screen_w,
        out.screen_h.max(config::BAR_H),
        app.model.panel_anchor.map(|(cx, _, _)| cx),
        crate::settings::edge() == config::Edge::Bottom,
    );
    let home = app.model.launcher_view == LauncherView::Home;
    let all = blocks(app, &geo);
    let shown = window(&all, app.model.launcher_sel, geo.room(home));
    Some(Plan {
        geo,
        blocks: all[shown].to_vec(),
        home,
    })
}

/// The selected entry's rect, relative to the top left of the blocks.
fn selection(blocks: &[Block], sel: usize, inner: u32) -> Option<Rect> {
    let mut y = 0;
    for b in blocks {
        if b.holds(sel) {
            return Some(match b.kind {
                BlockKind::Tiles { start, .. } => {
                    let w = tile_w(inner);
                    Rect::new((sel - start) as u32 * (w + TILE_GAP), y, w, b.h)
                }
                _ => Rect::new(0, y, inner, b.h),
            });
        }
        y += b.h + BLOCK_GAP;
    }
    None
}

fn tile_w(inner: u32) -> u32 {
    let n = LAUNCHER_COLUMNS as u32;
    inner.saturating_sub(TILE_GAP * (n - 1)) / n
}

/// The launcher's motion and its strip picture.
#[derive(Default)]
pub struct LauncherLook {
    open: bool,
    /// Seconds since it opened, for the entrance stagger.
    since: f32,
    /// 0..1: how much of the strip shows.
    strip: Anim,
    content: Anim,
    /// The highlight: x, y, w, h, relative to the blocks.
    mark: [Anim; 4],
    /// Which list the highlight is gliding over.
    list: u64,
    scale: f32,
    wall: Option<Strip>,
}

/// A decoded picture and its size.
type Source = (Arc<Vec<u32>>, (u32, u32));

struct Strip {
    /// The picture asked for: its buffer's address and the strip's size.
    key: (usize, u32, u32),
    /// Keeps that address from being handed to a later picture, without
    /// keeping the pixels.
    _source: Weak<Vec<u32>>,
    px: Option<IconPx>,
}

impl LauncherLook {
    pub fn active(&self) -> bool {
        self.open
            && (self.since < OPEN_DONE
                || self.strip.is_active()
                || self.content.is_active()
                || self.mark.iter().any(Anim::is_active))
    }

    /// Advance; true when what is drawn changed, the landing frame included.
    pub fn step(&mut self, dt: f32) -> bool {
        if !self.open || self.scale <= 0.0 {
            return false;
        }
        let dt = dt / self.scale;
        let mut moved = false;
        if self.since < OPEN_DONE {
            self.since = (self.since + dt.min(0.05)).min(OPEN_DONE);
            moved = true;
        }
        for a in [&mut self.strip, &mut self.content]
            .into_iter()
            .chain(&mut self.mark)
        {
            let before = a.value();
            a.step(dt);
            moved |= a.value() != before;
        }
        moved
    }

    /// Entrance progress of the `i`th item, 0..1.
    fn entered(&self, i: usize) -> f32 {
        let t = (self.since - i.min(STAGGER_ITEMS) as f32 * STAGGER) / RISE;
        1.0 - (1.0 - t.clamp(0.0, 1.0)).powi(3)
    }

    /// The strip's pixels landed; false when they are no longer wanted.
    pub fn strip_ready(&mut self, key: (usize, u32, u32), px: Vec<u32>) -> bool {
        match &mut self.wall {
            Some(s) if s.key == key => {
                s.px = Some(IconPx {
                    w: key.1,
                    h: key.2,
                    px: Arc::new(px),
                });
                true
            }
            _ => false,
        }
    }

    /// Ask for the strip of `source` (its pixels and their size) at
    /// `w`×`h`, once per picture and size.
    fn want_strip(&mut self, loader: Option<&Loader>, source: Option<Source>, w: u32, h: u32) {
        let (Some(loader), Some((src, (sw, sh)))) = (loader, source) else {
            self.wall = None;
            return;
        };
        let key = (Arc::as_ptr(&src) as usize, w, h);
        if self.wall.as_ref().is_some_and(|s| s.key == key) {
            return;
        }
        // The old picture stays up until the new one is scaled.
        let px = self.wall.take().and_then(|s| s.px);
        self.wall = Some(Strip {
            key,
            _source: Arc::downgrade(&src),
            px,
        });
        loader.send(Job::Strip {
            src,
            sw,
            sh,
            w,
            h,
            key,
        });
    }
}

/// Physical size of the strip on an output of `scale`, rounded the way the
/// renderer rounds rects.
fn physical(at: u32, len: u32, scale: f32) -> u32 {
    (((at + len) as f32 * scale).round() - (at as f32 * scale).round()) as u32
}

impl AppState {
    /// Point the launcher's motion at what it shows now. Runs before every
    /// frame; releases everything once the launcher is gone.
    pub(crate) fn sync_launcher(&mut self) {
        let shown = self.model.panel == Some(Panel::Launcher);
        let Some(plan) = shown.then(|| plan(self, self.model.panel_out)).flatten() else {
            self.launcher_look = LauncherLook::default();
            return;
        };
        let scale = config::motion_scale();
        let mut hasher = DefaultHasher::new();
        self.model.launcher_query.hash(&mut hasher);
        (self.model.launcher_view as u8).hash(&mut hasher);
        let list = hasher.finish();
        let geo = plan.geo;
        let out = &self.outs[self.model.panel_out];
        let px_scale = out.overlay.scale.max(1.0);
        let wall = &out.wall_state;
        let strip = plan.home && geo.strip_above > PAD;
        let strip_w = geo.w.saturating_sub(2 * INSET);
        // Asked for once the launcher is on Home; kept while it is open.
        if strip {
            let source = wall.shown_px.clone().map(|px| (px, wall.size));
            let w = physical(geo.x + INSET, strip_w, px_scale);
            let h = (STRIP_H as f32 * px_scale).round() as u32;
            self.launcher_look
                .want_strip(self.wall_loader.as_ref(), source, w, h);
        }
        let look = &mut self.launcher_look;
        let fresh = !look.open;
        let jump = fresh || scale <= 0.0;
        if fresh {
            look.open = true;
            look.since = 0.0;
            let px = |v: f32| Anim::spring(v, 900.0, 1.0).with_eps(0.4).with_vel_eps(12.0);
            look.strip = Anim::spring(0.0, 900.0, 1.0)
                .with_eps(0.004)
                .with_vel_eps(0.1);
            look.content = px(0.0);
            look.mark = [px(0.0), px(0.0), px(0.0), px(0.0)];
        }
        if scale <= 0.0 {
            look.since = OPEN_DONE;
        }
        look.scale = scale;
        let put = |a: &mut Anim, v: f32, jump: bool| {
            if jump {
                a.set(v);
            } else {
                a.to(v);
            }
        };
        put(&mut look.strip, f32::from(u8::from(strip)), jump);
        put(&mut look.content, height(&plan.blocks) as f32, jump);
        if let Some(r) = selection(&plan.blocks, self.model.launcher_sel, geo.inner()) {
            // A new list has nothing to glide from.
            let jump = jump || look.list != list;
            for (a, v) in look.mark.iter_mut().zip([r.x, r.y, r.w, r.h]) {
                put(a, v as f32, jump);
            }
        }
        look.list = list;
    }
}

/// The launcher's overlay scene: the click-outside backdrop and the card.
pub fn scene(app: &AppState, out_idx: usize) -> Option<PanelScene> {
    let out = app.outs.get(out_idx)?;
    let plan = plan(app, out_idx)?;
    let geo = plan.geo;
    let look = &app.launcher_look;
    let t = theme::t();
    let fonts = &app.fonts;
    let card = geo.card(look.strip.value(), look.content.value());

    let mut items = vec![Item::Rect {
        rect: Rect::new(0, 0, out.screen_w.max(1), out.screen_h.max(1)),
        style: Style::default(),
        tag: Some(Target::ClosePanel),
    }];
    let mut drawn: Vec<Item> = Vec::new();
    let put = |out: &mut Vec<Item>, node: Node, rect: Rect| {
        out.append(&mut scene::layout(&node, rect, fonts));
    };
    put(
        &mut drawn,
        RectNode::new()
            .radius(theme::SHAPE_LG)
            .bg(alpha(t.surface_container_low, 0.97))
            .tag(Target::PanelBody)
            .into(),
        card,
    );

    // ------------------------------------------------------------ strip --
    let above = geo.field_y - card.y;
    let strip_room = if geo.bottom {
        above.saturating_sub(look.content.value().max(0.0).round() as u32 + GAP)
    } else {
        above
    };
    let strip_h = strip_room.saturating_sub(2 * INSET).min(STRIP_H);
    if strip_h > 0 && look.strip.value() > 0.0 {
        let full = Rect::new(card.x + INSET, card.y + INSET, card.w - 2 * INSET, STRIP_H);
        let shown = Rect::new(full.x, full.y, full.w, strip_h);
        match look.wall.as_ref().and_then(|s| s.px.clone()) {
            Some(src) => drawn.push(Item::Image {
                rect: full,
                radius: theme::SHAPE_MD,
                src,
                clip: Some(shown),
                pan: 0.0,
                skew: 0.0,
                zoom: 1.0,
                opacity: 1.0,
                opaque: false,
                tag: None,
            }),
            None => put(
                &mut drawn,
                RectNode::new()
                    .radius(theme::SHAPE_MD)
                    .bg(t.surface_container_high)
                    .into(),
                shown,
            ),
        }
    }

    // ------------------------------------------------------------ field --
    put(
        &mut drawn,
        field(app, geo.inner(), geo.field_h),
        Rect::new(card.x + PAD, geo.field_y, geo.inner(), geo.field_h),
    );

    // ----------------------------------------------------------- blocks --
    let content_top = if geo.bottom {
        geo.field_y.saturating_sub(GAP + height(&plan.blocks))
    } else {
        geo.field_y + geo.field_h + GAP
    };
    // What the card has not grown to yet is left out: the scene has no clip.
    let visible = if geo.bottom {
        // Not the card's top: on Home the strip is up there while it grows.
        let grown = look.content.value().max(0.0).round() as u32;
        geo.field_y.saturating_sub(GAP + grown)..geo.field_y
    } else {
        content_top..card.bottom().saturating_sub(PAD + FOOT_H - GAP)
    };
    let x = card.x + PAD;
    let inner = geo.inner();
    let mut back: Vec<Item> = Vec::new();
    let mut front: Vec<Item> = Vec::new();
    let mut y = content_top;
    let mut nth = 0usize;
    for block in &plan.blocks {
        let rect = Rect::new(x, y, inner, block.h);
        let (mut under, mut over) = (Vec::new(), Vec::new());
        match block.kind {
            BlockKind::Tiles { start, len } => {
                let w = tile_w(inner);
                for k in 0..len {
                    let at = Rect::new(x + k as u32 * (w + TILE_GAP), y, w, block.h);
                    let (mut under, mut over) = (Vec::new(), Vec::new());
                    tile(app, start + k, at, &mut under, &mut over);
                    enter(look, nth, &mut under);
                    enter(look, nth, &mut over);
                    nth += 1;
                    clip_rows(&mut under, &visible);
                    clip_rows(&mut over, &visible);
                    back.append(&mut under);
                    front.append(&mut over);
                }
            }
            BlockKind::Heading(title) => put(
                &mut over,
                TextNode::new(title)
                    .size(theme::TYPE_LABEL_SMALL)
                    .tracking(theme::TRACK_LABEL)
                    .color(t.on_surface_variant)
                    .into(),
                Rect::new(x + theme::SPACE_SM, y, inner - theme::SPACE_SM, block.h),
            ),
            BlockKind::Hero(i) => hero(app, i, rect, &mut under, &mut over),
            BlockKind::Row(i) => list_row(app, i, rect, &mut under, &mut over),
            BlockKind::All(i) => all_row(app, i, rect, &mut under, &mut over),
            BlockKind::Empty => put(
                &mut over,
                TextNode::new(if app.model.launcher_query.is_empty() {
                    "No applications found"
                } else {
                    "No matches"
                })
                .size(theme::TYPE_BODY_MEDIUM)
                .color(t.on_surface_variant)
                .halign(HAlign::Center)
                .into(),
                rect,
            ),
        }
        if !matches!(block.kind, BlockKind::Tiles { .. }) {
            enter(look, nth, &mut under);
            enter(look, nth, &mut over);
            nth += 1;
            clip_rows(&mut under, &visible);
            clip_rows(&mut over, &visible);
            back.append(&mut under);
            front.append(&mut over);
        }
        y += block.h + BLOCK_GAP;
    }
    drawn.append(&mut back);
    if selection(&plan.blocks, app.model.launcher_sel, inner).is_some() {
        let [mx, my, mw, mh] = look.mark.map(|a| a.value().max(0.0).round() as u32);
        let mut mark = Vec::new();
        let feedback = app.panel_feedback(&Target::Launch(app.model.launcher_sel));
        put(
            &mut mark,
            RectNode::new()
                .radius(theme::SHAPE_MD)
                .bg(feedback.over(t.secondary_container, t.on_secondary_container))
                .into(),
            Rect::new(x + mx, content_top + my, mw, mh),
        );
        enter(look, 0, &mut mark);
        clip_rows(&mut mark, &visible);
        drawn.append(&mut mark);
    }
    drawn.append(&mut front);

    // ----------------------------------------------------------- footer --
    let foot = card.bottom().saturating_sub(PAD + 40);
    put(
        &mut drawn,
        RectNode::new().bg(t.outline_variant).into(),
        Rect::new(x, foot.saturating_sub(GAP + 1), inner, 1),
    );
    put(
        &mut drawn,
        footer(app, inner),
        Rect::new(x, foot, inner, 40),
    );

    crate::panels::entrance(app, &mut drawn, card, app.model.panel_anchor.is_none());
    items.append(&mut drawn);
    let hits: Vec<Hit> = items
        .iter()
        .filter_map(crate::panels::hit_of)
        .map(|(rect, target)| Hit {
            rect,
            target: target.clone(),
        })
        .collect();
    Some(PanelScene { items, hits })
}

/// Fade and lift the items of the `i`th entry on open.
fn enter(look: &LauncherLook, i: usize, items: &mut [Item]) {
    let p = look.entered(i);
    if p < 1.0 {
        scene::translate_items(items, 0, ((1.0 - p) * 10.0).round() as u32);
        scene::fade_items(items, p);
    }
}

/// Drop what reaches outside `rows`; a drawn-over hit goes with it.
fn clip_rows(items: &mut Vec<Item>, rows: &std::ops::Range<u32>) {
    items.retain(|it| match it {
        Item::Rect { rect, .. }
        | Item::Text { rect, .. }
        | Item::Icon { rect, .. }
        | Item::Image { rect, .. }
        | Item::Backdrop { rect, .. }
        | Item::Shadow { rect, .. } => rect.y >= rows.start && rect.bottom() <= rows.end,
        Item::Shape { .. } | Item::Line { .. } => true,
    });
}

fn field(app: &AppState, inner: u32, h: u32) -> Node {
    let t = theme::t();
    let q = &app.model.launcher_query;
    let text_w = inner.saturating_sub(64);
    // The end of a long query is what is being typed.
    let mut shown = q.as_str();
    while app
        .fonts
        .measure(Family::Sans, shown, theme::TYPE_TITLE_MEDIUM, 0.0)
        > text_w
    {
        let mut chars = shown.chars();
        chars.next();
        shown = chars.as_str();
    }
    let (shown, ink) = if q.is_empty() {
        ("Search apps, files…", t.on_surface_variant)
    } else {
        (shown, t.on_surface)
    };
    Frame::new(
        Row::new()
            .gap(theme::SPACE_SM)
            .child(
                TextNode::new(glyph::SEARCH)
                    .size(theme::TYPE_TITLE_MEDIUM)
                    .family(Family::Mono)
                    .color(t.on_surface_variant),
            )
            .child(
                TextNode::new(shown)
                    .size(theme::TYPE_TITLE_MEDIUM)
                    .color(ink),
            ),
    )
    .insets(Insets::xh(theme::SPACE_LG, 0))
    .size(inner, h)
    .radius(theme::SHAPE_FULL)
    .bg(t.surface_container_high)
    .into()
}

fn node(out: &mut Vec<Item>, fonts: &FontSet, node: impl Into<Node>, rect: Rect) {
    out.append(&mut scene::layout(&node.into(), rect, fonts));
}

/// An entry's hit rect and hover veil.
fn base(
    app: &AppState,
    target: Target,
    rect: Rect,
    rest: Option<config::Rgba>,
    out: &mut Vec<Item>,
) {
    let t = theme::t();
    if let Some(bg) = rest {
        node(
            out,
            &app.fonts,
            RectNode::new().radius(theme::SHAPE_MD).bg(bg),
            rect,
        );
    }
    let mut hit = RectNode::new().radius(theme::SHAPE_MD).tag(target.clone());
    if let Some(veil) = app.panel_feedback(&target).veil(t.on_surface) {
        hit = hit.bg(veil);
    }
    node(out, &app.fonts, hit, rect);
}

/// An app's icon at `size`, or its initial on a chip.
fn app_icon(app: &AppState, index: usize, size: u32, px: u32, out: &mut Vec<Item>, at: (u32, u32)) {
    let t = theme::t();
    let Some(a) = app.model.apps.get(index) else {
        return;
    };
    let rect = Rect::new(at.0, at.1, size, size);
    match app
        .icons
        .get(&a.icon, px)
        .or_else(|| app.icons.get(&a.name, px))
    {
        Some(src) => node(
            out,
            &app.fonts,
            ImageNode::new(src).size(size).radius(0.0),
            rect,
        ),
        None => {
            node(
                out,
                &app.fonts,
                RectNode::new()
                    .radius(theme::SHAPE_SM)
                    .bg(t.surface_container_highest),
                rect,
            );
            let letter: String = a
                .name
                .chars()
                .take(1)
                .flat_map(char::to_uppercase)
                .collect();
            node(
                out,
                &app.fonts,
                TextNode::new(letter)
                    .size(size as f32 * 0.5)
                    .family(Family::Mono)
                    .color(t.on_surface_variant)
                    .halign(HAlign::Center),
                rect,
            );
        }
    }
}

/// `name` cut to `max_w` with the `matched` characters underlined, in primary
/// ink except on the selection, where primary would not read. A theme's
/// primary is often too close to the text's ink to mark a letter by itself.
#[allow(clippy::too_many_arguments)]
fn marked_name(
    app: &AppState,
    name: &str,
    matched: &[usize],
    selected: bool,
    size: f32,
    rect: Rect,
    out: &mut Vec<Item>,
) -> u32 {
    let t = theme::t();
    let ink = if selected {
        t.on_secondary_container
    } else {
        t.on_surface
    };
    let shown = crate::panels::elide(Family::Sans, name, rect.w, &app.fonts, size);
    let mut runs: Vec<(String, bool)> = Vec::new();
    for (i, c) in shown.chars().enumerate() {
        let hit = c != '…' && matched.binary_search(&i).is_ok();
        match runs.last_mut() {
            Some((run, was)) if *was == hit => run.push(c),
            _ => runs.push((c.to_string(), hit)),
        }
    }
    let mut before = String::new();
    let mut x = rect.x;
    for (run, hit) in runs {
        before.push_str(&run);
        // Measured from the start, so rounding does not add up.
        let end = rect.x + app.fonts.measure(Family::Sans, &before, size, 0.0);
        let w = end.saturating_sub(x);
        node(
            out,
            &app.fonts,
            TextNode::new(run)
                .size(size)
                .color(if hit && !selected { t.primary } else { ink }),
            Rect::new(x, rect.y, w, rect.h),
        );
        if hit {
            node(
                out,
                &app.fonts,
                RectNode::new().bg(if selected { ink } else { t.primary }),
                Rect::new(x, rect.bottom().saturating_sub(2), w, 2),
            );
        }
        x = end;
    }
    x - rect.x
}

fn quiet(selected: bool) -> config::Rgba {
    let t = theme::t();
    if selected {
        t.on_secondary_container
    } else {
        t.on_surface_variant
    }
}

fn dot(app: &AppState, x: u32, y: u32, selected: bool, out: &mut Vec<Item>) {
    let t = theme::t();
    node(
        out,
        &app.fonts,
        RectNode::new().radius(theme::SHAPE_FULL).bg(if selected {
            t.on_secondary_container
        } else {
            t.primary
        }),
        Rect::new(x, y, 6, 6),
    );
}

fn file_parts(path: &str) -> (String, String) {
    let p = std::path::Path::new(path);
    let name = p
        .file_name()
        .map_or_else(|| path.to_string(), |s| s.to_string_lossy().into_owned());
    let parent = p
        .parent()
        .map_or_else(String::new, |s| s.to_string_lossy().into_owned());
    (name, parent)
}

fn tile(app: &AppState, i: usize, at: Rect, under: &mut Vec<Item>, over: &mut Vec<Item>) {
    let Some(LauncherItem::App(hit)) = app.model.launcher_results.get(i) else {
        return;
    };
    let Some(a) = app.model.apps.get(hit.app) else {
        return;
    };
    let selected = i == app.model.launcher_sel;
    base(app, Target::Launch(i), at, None, under);
    let icon = if at.h < 90 { 40 } else { 48 };
    app_icon(
        app,
        hit.app,
        icon,
        96,
        over,
        (at.x + at.w.saturating_sub(icon) / 2, at.y + 10),
    );
    let max = at.w.saturating_sub(8);
    let name = crate::panels::elide(
        Family::Sans,
        &a.name,
        max,
        &app.fonts,
        theme::TYPE_LABEL_SMALL,
    );
    node(
        over,
        &app.fonts,
        TextNode::new(name)
            .size(theme::TYPE_LABEL_SMALL)
            .color(if selected {
                theme::t().on_secondary_container
            } else {
                theme::t().on_surface
            })
            .halign(HAlign::Center),
        Rect::new(at.x + 4, at.y + icon + 14, max, 18),
    );
    if hit.running {
        dot(
            app,
            at.x + at.w / 2 - 3,
            at.bottom().saturating_sub(9),
            selected,
            over,
        );
    }
}

/// Action chips of `item`, wrapped into `area`; the lines that do not fit are
/// left out, scrolled so that the focused chip shows.
fn chips(app: &AppState, item: usize, area: Rect, out: &mut Vec<Item>) {
    let Rect { x, y, w: max_w, h } = area;
    let Some(LauncherItem::App(hit)) = app.model.launcher_results.get(item) else {
        return;
    };
    let Some(a) = app.model.apps.get(hit.app) else {
        return;
    };
    let widths = chip_widths(app, item);
    let selected = item == app.model.launcher_sel;
    let places = chip_places(&widths, max_w);
    let max = lines_in(h);
    let focus = app.model.launcher_action.filter(|_| selected);
    let first = first_line(focus.and_then(|n| places.get(n)).map(|p| p.0), max);
    for (n, ((action, &w), (line, dx))) in a.actions.iter().zip(&widths).zip(places).enumerate() {
        if !(first..first + max).contains(&line) {
            continue;
        }
        let target = Target::LaunchAction(item, n);
        let focused = selected && app.model.launcher_action == Some(n);
        let label = crate::panels::elide_tracked(
            Family::Sans,
            &action.name,
            max_w.saturating_sub(2 * theme::SPACE_MD),
            &app.fonts,
            theme::TYPE_BODY_MEDIUM,
            theme::TRACK_LABEL,
        );
        let chip =
            components::chip_feedback(&label, focused, target.clone(), app.panel_feedback(&target));
        node(
            out,
            &app.fonts,
            chip,
            Rect::new(
                x + dx,
                y + (line - first) * (CHIP_H + GAP),
                w.min(max_w),
                CHIP_H,
            ),
        );
    }
}

fn hero(app: &AppState, i: usize, at: Rect, under: &mut Vec<Item>, over: &mut Vec<Item>) {
    let t = theme::t();
    let Some(item) = app.model.launcher_results.get(i) else {
        return;
    };
    let selected = i == app.model.launcher_sel;
    base(app, Target::Launch(i), at, Some(t.surface_container), under);
    let tx = at.x + 2 * theme::SPACE_MD + HERO_ICON;
    let text_w = hero_text_w(at.w);
    let icon_at = (at.x + theme::SPACE_MD, at.y + theme::SPACE_MD);
    let top = at.y + theme::SPACE_MD;
    let (name, desc, matched): (String, String, &[usize]) = match item {
        LauncherItem::App(hit @ AppHit { app: index, .. }) => {
            let Some(a) = app.model.apps.get(*index) else {
                return;
            };
            app_icon(app, *index, HERO_ICON, HERO_PX, over, icon_at);
            if hit.running {
                dot(
                    app,
                    icon_at.0 + HERO_ICON / 2 - 3,
                    icon_at.1 + HERO_ICON + 4,
                    selected,
                    over,
                );
            }
            let desc = if a.comment.is_empty() {
                &a.generic_name
            } else {
                &a.comment
            };
            (a.name.clone(), desc.clone(), &hit.matched)
        }
        LauncherItem::File(path) => {
            let (name, parent) = file_parts(path);
            node(
                over,
                &app.fonts,
                TextNode::new(glyph::FILE)
                    .size(32.0)
                    .family(Family::Mono)
                    .color(quiet(selected))
                    .center_ink(),
                Rect::new(icon_at.0, icon_at.1, HERO_ICON, HERO_ICON),
            );
            (name, parent, &[])
        }
        LauncherItem::AllApps => return,
    };
    let pin = match item {
        LauncherItem::App(hit) => Some(hit.pinned),
        _ => None,
    };
    let name_w = text_w.saturating_sub(if pin.is_some() { 32 } else { 0 });
    marked_name(
        app,
        &name,
        matched,
        selected,
        theme::TYPE_HEADLINE_SMALL,
        Rect::new(tx, top, name_w, 24),
        over,
    );
    node(
        over,
        &app.fonts,
        TextNode::new(crate::panels::elide(
            Family::Sans,
            &desc,
            text_w,
            &app.fonts,
            theme::TYPE_BODY_SMALL,
        ))
        .size(theme::TYPE_BODY_SMALL)
        .color(quiet(selected)),
        Rect::new(tx, top + 24, text_w, 18),
    );
    let y = top + 24 + 18 + GAP;
    let h = at.bottom().saturating_sub(theme::SPACE_MD + y);
    chips(app, i, Rect::new(tx, y, text_w, h), over);
    if let Some(pinned) = pin {
        node(
            over,
            &app.fonts,
            components::icon_button_size(app, glyph::PIN, Target::LaunchPin(i), pinned, 28),
            Rect::new(at.right().saturating_sub(36), at.y + 8, 28, 28),
        );
    }
}

fn list_row(app: &AppState, i: usize, at: Rect, under: &mut Vec<Item>, over: &mut Vec<Item>) {
    let Some(item) = app.model.launcher_results.get(i) else {
        return;
    };
    let selected = i == app.model.launcher_sel;
    base(app, Target::Launch(i), at, None, under);
    let icon = ROW_ICON_PX / 2;
    let icon_at = (at.x + theme::SPACE_SM, at.y + (ROW_H - icon) / 2);
    let tx = icon_at.0 + icon + theme::SPACE_SM;
    let end = at.right().saturating_sub(theme::SPACE_MD);
    let line = |x: u32, w: u32| Rect::new(x, at.y + (ROW_H - 22) / 2, w, 22);
    let (name, desc, matched, running): (String, String, &[usize], bool) = match item {
        LauncherItem::App(hit) => {
            let Some(a) = app.model.apps.get(hit.app) else {
                return;
            };
            app_icon(app, hit.app, icon, ROW_ICON_PX, over, icon_at);
            (a.name.clone(), a.comment.clone(), &hit.matched, hit.running)
        }
        LauncherItem::File(path) => {
            let (name, parent) = file_parts(path);
            node(
                over,
                &app.fonts,
                TextNode::new(glyph::FILE)
                    .size(theme::TYPE_TITLE_LARGE)
                    .family(Family::Mono)
                    .color(quiet(selected))
                    .center_ink(),
                Rect::new(icon_at.0, icon_at.1, icon, icon),
            );
            (name, parent, &[], false)
        }
        LauncherItem::AllApps => return,
    };
    let room = end.saturating_sub(tx + if running { 14 } else { 0 });
    // The name has the row; the description takes what it leaves.
    let used = marked_name(
        app,
        &name,
        matched,
        selected,
        theme::TYPE_BODY_MEDIUM,
        line(tx, room),
        over,
    );
    let rest = room.saturating_sub(used + theme::SPACE_MD);
    if rest > 60 && !desc.is_empty() {
        node(
            over,
            &app.fonts,
            TextNode::new(crate::panels::elide(
                Family::Sans,
                &desc,
                rest,
                &app.fonts,
                theme::TYPE_LABEL_SMALL,
            ))
            .size(theme::TYPE_LABEL_SMALL)
            .color(quiet(selected)),
            line(tx + used + theme::SPACE_MD, rest),
        );
    }
    if running {
        dot(
            app,
            end.saturating_sub(6),
            at.y + ROW_H / 2 - 3,
            selected,
            over,
        );
    }
    if at.h > ROW_H {
        let h = at.h - ROW_H - GAP;
        chips(
            app,
            i,
            Rect::new(tx, at.y + ROW_H, row_chip_w(at.w), h),
            over,
        );
    }
}

fn all_row(app: &AppState, i: usize, at: Rect, under: &mut Vec<Item>, over: &mut Vec<Item>) {
    let selected = i == app.model.launcher_sel;
    base(app, Target::Launch(i), at, None, under);
    node(
        over,
        &app.fonts,
        TextNode::new("All apps  ›")
            .size(theme::TYPE_BODY_MEDIUM)
            .color(quiet(selected))
            .halign(HAlign::Center),
        at,
    );
}

/// The power buttons, or the confirmation of one. The buttons sit on the left
/// and Yes on the right, so a double click never confirms.
fn footer(app: &AppState, inner: u32) -> Node {
    let t = theme::t();
    if let Some(action) = app.model.power_confirm {
        let cancel = components::button(
            components::Button::Text,
            "Cancel",
            Target::PowerCancel,
            app.panel_feedback(&Target::PowerCancel),
        );
        let yes = components::button(
            components::Button::Tonal,
            "Yes",
            Target::PowerConfirm,
            app.panel_feedback(&Target::PowerConfirm),
        );
        return Row::new()
            .gap(theme::SPACE_SM)
            .child(
                TextNode::new(format!("Confirm {}?", action.label()))
                    .size(theme::TYPE_BODY_MEDIUM)
                    .color(t.on_surface),
            )
            .spacer()
            .child(cancel)
            .child(yes)
            .into();
    }
    let buttons = [
        (
            glyph::SHUTDOWN,
            "Shut down",
            Target::Power(PowerAction::Shutdown),
        ),
        (glyph::REBOOT, "Reboot", Target::Power(PowerAction::Reboot)),
        (glyph::SIGNOUT, "Sign out", Target::PowerLogout),
        (
            glyph::SUSPEND,
            "Suspend",
            Target::Power(PowerAction::Suspend),
        ),
    ];
    let mut row = Row::new().gap(theme::SPACE_XS);
    let mut named = None;
    for (glyph_text, label, target) in buttons {
        let ink = if target == Target::Power(PowerAction::Shutdown) {
            t.error
        } else {
            t.primary
        };
        if app.input.hover.as_ref() == Some(&target) {
            named = Some(label);
        }
        row = row.child(power_button(app, glyph_text, target, ink));
    }
    let text = match named {
        Some(name) => name,
        None if inner >= 520 => "Enter open · Shift+Enter new window · Ctrl+P pin",
        None => "Enter open · Ctrl+P pin",
    };
    row.spacer()
        .child(
            TextNode::new(text)
                .size(theme::TYPE_LABEL_SMALL)
                .tracking(theme::TRACK_LABEL)
                .color(if named.is_some() {
                    t.on_surface
                } else {
                    t.on_surface_variant
                }),
        )
        .into()
}

fn power_button(app: &AppState, glyph_text: &str, target: Target, ink: config::Rgba) -> Node {
    let mut face = RectNode::new()
        .size(40, 40)
        .radius(theme::SHAPE_FULL)
        .tag(target.clone());
    if let Some(bg) = app.panel_feedback(&target).veil(ink) {
        face = face.bg(bg);
    }
    scene::Stack::new()
        .child(face)
        .child(
            Frame::new(
                TextNode::new(glyph_text)
                    .size(theme::TYPE_TITLE_LARGE)
                    .family(Family::Mono)
                    .color(ink)
                    .center_ink(),
            )
            .size(40, 40),
        )
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn block(kind: BlockKind, h: u32) -> Block {
        Block { kind, h }
    }

    /// Pinned: two rows of tiles; Recent: one; the All apps entry.
    fn home(tile_h: u32) -> Vec<Block> {
        let tiles = |start| BlockKind::Tiles { start, len: 4 };
        vec![
            block(BlockKind::Heading("Pinned"), HEADING_H),
            block(tiles(0), tile_h),
            block(tiles(4), tile_h),
            block(BlockKind::Heading("Recent"), HEADING_H),
            block(tiles(8), tile_h),
            block(BlockKind::All(12), ROW_H),
        ]
    }

    #[test]
    fn the_card_fits_every_screen_and_the_field_stays_put() {
        for (sw, sh) in [(3840, 2160), (1920, 1080), (1280, 720), (640, 360)] {
            for anchor in [None, Some(20.0)] {
                for bottom in [false, true] {
                    let g = Geometry::new(sw, sh, anchor, bottom);
                    for (strip, home) in [(1.0, true), (0.0, false)] {
                        let card = g.card(strip, g.room(home) as f32);
                        assert!(
                            card.bottom() <= sh,
                            "{sw}x{sh} {anchor:?} {bottom} {card:?}"
                        );
                        assert!(card.x + card.w <= sw);
                        // Grown, shrunk or empty, the field is inside it.
                        for c in [card, g.card(strip, 0.0)] {
                            assert!(c.y <= g.field_y);
                            assert!(c.bottom() >= g.field_y + g.field_h);
                        }
                    }
                }
            }
        }
        // The strip is the first thing a small screen gives up.
        assert!(Geometry::new(1920, 1080, None, false).strip_above > PAD);
        assert_eq!(Geometry::new(640, 360, None, false).strip_above, PAD);
    }

    #[test]
    fn home_fits_whole_on_a_large_screen_and_scrolls_on_a_small_one() {
        let big = Geometry::new(1920, 1080, None, false);
        let blocks = home(big.tile_h);
        assert_eq!(window(&blocks, 0, big.room(true)), 0..blocks.len());

        let small = Geometry::new(640, 360, None, false);
        let blocks = home(small.tile_h);
        let room = small.room(true);
        for sel in 0..13 {
            let shown = window(&blocks, sel, room);
            assert!(height(&blocks[shown.clone()]) <= room, "{sel} {shown:?}");
            assert!(blocks[shown.clone()].iter().any(|b| b.holds(sel)), "{sel}");
            assert!(!matches!(blocks[shown.end - 1].kind, BlockKind::Heading(_)));
        }
    }

    #[test]
    fn the_highlight_sits_on_the_selected_tile_or_row() {
        let blocks = home(96);
        let w = tile_w(648);
        assert!(4 * w + 3 * TILE_GAP <= 648);
        let second = selection(&blocks, 5, 648).unwrap();
        assert_eq!(second.x, w + TILE_GAP);
        assert_eq!(second.y, HEADING_H + 96 + 2 * BLOCK_GAP);
        assert_eq!(selection(&blocks, 12, 648).unwrap().w, 648);
        assert!(selection(&blocks, 13, 648).is_none());
    }

    #[test]
    fn a_block_with_many_chip_lines_is_cut_to_the_room() {
        for anchor in [None, Some(20.0)] {
            for bottom in [false, true] {
                let g = Geometry::new(640, 360, anchor, bottom);
                let room = g.room(false);
                for lines in 0..12 {
                    for h in [hero_h(lines, room), row_h(lines, room)] {
                        assert!(h <= room, "{anchor:?} {bottom} {lines}: {h} > {room}");
                        let blocks = [block(BlockKind::Hero(0), h)];
                        let shown = window(&blocks, 0, room);
                        let card = g.card(0.0, height(&blocks[shown]) as f32);
                        assert!(card.bottom() <= 360, "{card:?}");
                    }
                }
            }
        }
        // The line with the focused chip is one of those drawn.
        for max in 1..4 {
            for line in 0..9 {
                let first = first_line(Some(line), max);
                assert!((first..first + max).contains(&line));
            }
        }
    }

    #[test]
    fn chips_wrap_to_new_lines() {
        assert_eq!(
            chip_places(&[100, 100, 100], 220),
            vec![(0, 0), (0, 108), (1, 0)]
        );
        // One wider than the line keeps a line of its own.
        assert_eq!(chip_places(&[300, 50], 220), vec![(0, 0), (1, 0)]);
    }

    #[test]
    fn the_entrance_ends_for_every_item() {
        let look = LauncherLook {
            since: OPEN_DONE,
            ..LauncherLook::default()
        };
        assert_eq!(look.entered(0), 1.0);
        assert_eq!(look.entered(100), 1.0);
    }
}
