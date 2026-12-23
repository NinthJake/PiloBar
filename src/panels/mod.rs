//! Panels: calendar, network, sound, windows, launcher, settings — plus the
//! notification toasts. Panels are pure scene builders, hosted by the overlay.

pub mod arrange;
pub mod calendar;
pub mod dashboard;
pub mod launcher;
pub mod network;
pub mod settings_side;
pub mod sound;
pub mod toasts;
pub mod wallpaper;
pub mod windows;
pub mod workspaces;

use crate::app::surface::Hit;
use crate::app::AppState;
use crate::config::{self, alpha};
use crate::model::{Panel, Target};
use crate::ui::render::fb::Rect;
use crate::ui::render::font::{Family, FontSet};
use crate::ui::scene::{self, Ctx, Frame, Item, Node, Style};
use crate::ui::theme;

pub struct PanelScene {
    pub items: Vec<Item>,
    pub hits: Vec<Hit>,
}

pub fn inner_width(panel: Panel) -> u32 {
    match panel {
        Panel::Calendar => 340,
        Panel::Network => 340,
        Panel::Sound => 380,
        Panel::Windows => 320,
        Panel::Launcher => 460,
        Panel::Wallpaper => 846,
        Panel::Workspaces => workspaces::CARD_W * 2 + 10 + 32,
        Panel::Dashboard => config::DASH_W,
        Panel::Arrange => 0,
    }
}

/// A panel's title, in M3's headline voice.
pub fn header(text: &str) -> Node {
    let t = theme::t();
    crate::ui::scene::TextNode::new(text)
        .size(theme::TYPE_TITLE_LARGE)
        .family(Family::Sans)
        .tracking(theme::TRACK_TITLE)
        .color(t.on_surface)
        .into()
}

pub fn body(text: impl Into<String>, size: f32, color: config::Rgba) -> Node {
    crate::ui::scene::TextNode::new(text)
        .size(size)
        .family(Family::Sans)
        .color(color)
        .into()
}

/// One line fitted to `max_w`, cut at a character with a trailing ellipsis.
pub fn elide(family: Family, text: &str, max_w: u32, fonts: &FontSet, size: f32) -> String {
    elide_tracked(family, text, max_w, fonts, size, 0.0)
}

/// `elide` for text drawn with letter tracking, which widens every character.
pub fn elide_tracked(
    family: Family,
    text: &str,
    max_w: u32,
    fonts: &FontSet,
    size: f32,
    tracking: f32,
) -> String {
    if fonts.measure(family, text, size, tracking) <= max_w {
        return text.to_string();
    }
    let mut out = text.to_string();
    while !out.is_empty() && fonts.measure(family, &format!("{out}…"), size, tracking) > max_w {
        out.pop();
    }
    while out.ends_with(' ') {
        out.pop();
    }
    format!("{out}…")
}

pub fn wrap(text: &str, max_w: u32, max_lines: usize, fonts: &FontSet, size: f32) -> String {
    if max_lines == 0 {
        return String::new();
    }
    let mut lines: Vec<String> = Vec::new();
    let mut cur = String::new();
    for word in text.split_whitespace() {
        let candidate = if cur.is_empty() {
            word.to_string()
        } else {
            format!("{cur} {word}")
        };
        if fonts.measure(Family::Sans, &candidate, size, 0.0) <= max_w || cur.is_empty() {
            cur = candidate;
        } else {
            lines.push(std::mem::take(&mut cur));
            if lines.len() == max_lines {
                break;
            }
            cur = word.to_string();
        }
    }
    if lines.len() < max_lines && !cur.is_empty() {
        lines.push(cur);
    }
    if lines.len() == max_lines {
        // Ellipsize the last line if text remains.
        let consumed: usize = lines.iter().map(|l| l.split_whitespace().count()).sum();
        if text.split_whitespace().count() > consumed {
            let last = lines.last_mut().unwrap();
            while fonts.measure(Family::Sans, &format!("{last}…"), size, 0.0) > max_w
                && last.len() > 1
            {
                last.pop();
            }
            last.push('…');
        }
    }
    lines.join("\n")
}

/// A left-aligned M3 list row: selected rows sit on the secondary container,
/// hovered ones take a state layer over the panel surface.
pub fn row(
    content: impl Into<Node>,
    inner: u32,
    height: u32,
    selected: bool,
    tag: Option<Target>,
    app: &AppState,
) -> Node {
    let content: Node = content.into();
    let t = theme::t();
    let feedback = tag
        .as_ref()
        .map(|t| app.panel_feedback(t))
        .unwrap_or_default();
    let bg = if selected {
        Some(feedback.over(t.secondary_container, t.on_secondary_container))
    } else {
        feedback.veil(t.on_surface)
    };
    let mut f = Frame::new(content)
        .size(inner, height)
        .radius(theme::SHAPE_MD);
    if let Some(c) = bg {
        f = f.bg(c);
    }
    if let Some(t) = tag {
        f = f.tag(t);
    }
    f.into()
}

/// A 32 px icon button for panel headers (the M3 icon-button style).
pub fn icon_button(glyph_text: &str, target: Target, active: bool, app: &AppState) -> Node {
    crate::ui::components::icon_button_size(app, glyph_text, target, active, 32)
}

pub fn build(app: &AppState, out_idx: usize) -> Option<PanelScene> {
    let panel = app.model.panel?;
    if panel == Panel::Wallpaper {
        return wallpaper::build(app, out_idx);
    }
    if panel == Panel::Arrange {
        return arrange::build(app, out_idx);
    }
    if panel == Panel::Dashboard {
        // The dashboard draws on its own right-edge surface; the overlay is
        // only the full-screen click-outside backdrop beneath it. Layer-shell
        // has no pointer grab, so this is what makes an outside click dismiss
        // the sidebar (and why windows are click-through-blocked while open).
        let out = app.outs.get(out_idx)?;
        let rect = Rect::new(0, 0, out.screen_w.max(1), out.screen_h.max(1));
        let items = vec![Item::Rect {
            rect,
            style: Style::default(),
            tag: Some(Target::ClosePanel),
        }];
        let hits = vec![Hit {
            rect,
            target: Target::ClosePanel,
        }];
        return Some(PanelScene { items, hits });
    }
    let out = app.outs.get(out_idx)?;
    let screen_h = out.screen_h.max(config::BAR_H);
    let centered = panel == Panel::Launcher && app.model.panel_anchor.is_none();
    let (w, fixed_h) = if panel == Panel::Launcher {
        if centered {
            let (_, _, w, h) = app.launcher_rect(out_idx);
            (w, Some(h))
        } else {
            (460, Some(520))
        }
    } else {
        (inner_width(panel), None)
    };
    let card_h = fixed_h.map(|h| h.min(screen_h.saturating_sub(20)).max(40));
    let inner = w.saturating_sub(2 * theme::SPACE_LG);
    // Top padding plus an 8 px bottom margin: the launcher's fixed card lets
    // its last row sit in the bottom padding, as the 8-row layout always did.
    let launcher_avail = card_h.map(|h| h.saturating_sub(theme::SPACE_LG + theme::SPACE_SM));
    let content = match panel {
        Panel::Calendar => calendar::build(app, inner),
        Panel::Network => network::build(app, inner),
        Panel::Sound => sound::build(app, inner),
        Panel::Windows => windows::build(app, inner),
        Panel::Launcher => launcher::build(app, inner, centered, launcher_avail),
        Panel::Wallpaper => unreachable!("the carousel is built above"),
        Panel::Workspaces => workspaces::build(app, inner),
        Panel::Dashboard => unreachable!("the dashboard has its own surface"),
        Panel::Arrange => unreachable!("the arrange canvas is built above"),
    };
    let t = theme::t();
    let card: Node = Frame::new(content)
        .size(w, fixed_h.unwrap_or(0))
        .pad(theme::SPACE_LG)
        .radius(theme::SHAPE_LG)
        .bg(alpha(t.surface_container_low, 0.97))
        .tag(Target::PanelBody)
        .into();

    let ctx = Ctx { fonts: &app.fonts };
    let measured = card.measure(&ctx);
    let h = card_h.unwrap_or(measured.h.min(screen_h.saturating_sub(20)).max(40));
    let (x, y) = if centered {
        let (x, y, _, _) = app.launcher_rect(out_idx);
        (x, y)
    } else if panel == Panel::Workspaces {
        // An Alt-Tab-like switcher: centred on the invoking screen.
        let sw = out.screen_w.max(w + 16);
        let sh = out.screen_h.max(h + 16);
        ((sw - w) / 2, sh.saturating_sub(h) / 2)
    } else {
        app.panel_rect(out_idx, w, h)
    };

    let mut items: Vec<Item> = Vec::new();
    // Backdrop first: it is the click-outside target, drawn under the card.
    items.push(Item::Rect {
        rect: Rect::new(0, 0, out.screen_w.max(1), out.screen_h.max(1)),
        style: Style::default(),
        tag: Some(Target::ClosePanel),
    });
    let mut card_items = scene::layout(&card, Rect::new(x, y, w, h), &app.fonts);

    let raw = app.panel_t.value();
    let t = raw.clamp(0.0, 1.0);
    if config::motion_on() {
        let s = 0.94 + 0.06 * t;
        let mid_x = x as f32 + w as f32 / 2.0;
        let (cx, cy) = if centered || panel == Panel::Workspaces {
            (mid_x, y as f32 + h as f32 / 2.0)
        } else {
            let anchor = app.model.panel_anchor.map_or(mid_x, |(anchor, _, _)| {
                anchor.clamp(x as f32, (x + w) as f32)
            });
            let edge = if crate::settings::edge() == config::Edge::Top {
                y
            } else {
                y + h
            };
            (anchor, edge as f32)
        };
        scene::scale_items_about(&mut card_items, s, cx, cy);
        scene::fade_items(&mut card_items, t);
    }
    items.append(&mut card_items);

    let mut hits = Vec::new();
    for it in &items {
        if let Some((rect, target)) = hit_of(it) {
            hits.push(Hit {
                rect,
                target: target.clone(),
            });
        }
    }
    Some(PanelScene { items, hits })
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
