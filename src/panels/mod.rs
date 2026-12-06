//! Panels: calendar, network, sound, windows, launcher, settings — plus the
//! notification toasts. Panels are pure scene builders, hosted by the overlay.

pub mod calendar;
pub mod dashboard;
pub mod launcher;
pub mod network;
pub mod sound;
pub mod toasts;
pub mod wallpaper;
pub mod windows;
pub mod workspaces;

use crate::app::surface::Hit;
use crate::app::AppState;
use crate::config::{self, alpha, scheme, PANEL_RADIUS};
use crate::model::{Panel, Target};
use crate::ui::render::fb::Rect;
use crate::ui::render::font::{Family, FontSet};
use crate::ui::scene::{self, Ctx, Frame, Item, Node, Style};

pub struct PanelScene {
    pub items: Vec<Item>,
    pub hits: Vec<Hit>,
}

pub fn card_style() -> Style {
    let s = scheme();
    Style::default()
        .bg(alpha(s.bg, 0.94))
        .radius(PANEL_RADIUS)
        .border(1.0, alpha(s.line, 0.9))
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
    }
}

pub fn header(text: &str) -> Node {
    crate::ui::scene::TextNode::new(text.to_uppercase())
        .size(config::FONT_CAPTION)
        .family(Family::Sans)
        .tracking(0.8)
        .color(scheme().muted)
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
    if fonts.measure(family, text, size, 0.0) <= max_w {
        return text.to_string();
    }
    let mut out = text.to_string();
    while !out.is_empty() && fonts.measure(family, &format!("{out}…"), size, 0.0) > max_w {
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

/// A left-aligned list row with hover/selected fill and a tag.
pub fn row(
    content: impl Into<Node>,
    inner: u32,
    height: u32,
    selected: bool,
    tag: Option<Target>,
    app: &AppState,
) -> Node {
    let content: Node = content.into();
    let s = scheme();
    let hov = tag
        .as_ref()
        .is_some_and(|t| app.input.hover.as_ref() == Some(t));
    let bg = if selected {
        alpha(s.teal, 0.16)
    } else if hov {
        alpha(s.steel, 0.18)
    } else {
        [0, 0, 0, 0]
    };
    let mut f = Frame::new(content).size(inner, height).radius(6.0).bg(bg);
    if let Some(t) = tag {
        f = f.tag(t);
    }
    f.into()
}

pub fn icon_button(glyph_text: &str, target: Target, active: bool, app: &AppState) -> Node {
    let s = scheme();
    let hov = app.input.hover.as_ref() == Some(&target);
    crate::ui::scene::Stack::new()
        .child(crate::ui::scene::RectNode::new().size(26, 26).tag(target))
        .child(
            crate::ui::scene::RectNode::new()
                .size(22, 22)
                .radius(5.0)
                .bg(if hov {
                    alpha(s.steel, 0.25)
                } else {
                    [0, 0, 0, 0]
                }),
        )
        .child(
            crate::ui::scene::TextNode::new(glyph_text)
                .size(config::FONT_SIZE)
                .family(Family::Mono)
                .color(if active || hov { s.teal } else { s.fg }),
        )
        .into()
}

pub fn build(app: &AppState, out_idx: usize) -> Option<PanelScene> {
    let panel = app.model.panel?;
    if panel == Panel::Wallpaper {
        return wallpaper::build(app, out_idx);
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
    let inner = w.saturating_sub(32);
    let content = match panel {
        Panel::Calendar => calendar::build(app, inner),
        Panel::Network => network::build(app, inner),
        Panel::Sound => sound::build(app, inner),
        Panel::Windows => windows::build(app, inner),
        Panel::Launcher => launcher::build(app, inner, centered),
        Panel::Wallpaper => unreachable!("the carousel is built above"),
        Panel::Workspaces => workspaces::build(app, inner),
        Panel::Dashboard => unreachable!("the dashboard has its own surface"),
    };
    let card: Node = Frame::new(content)
        .size(w, fixed_h.unwrap_or(0))
        .pad(16)
        .radius(PANEL_RADIUS)
        .bg(alpha(scheme().bg, 0.94))
        .border(1.0, alpha(scheme().line, 0.9))
        .tag(Target::PanelBody)
        .into();

    let ctx = Ctx { fonts: &app.fonts };
    let measured = card.measure(&ctx);
    let out = app.outs.get(out_idx)?;
    let screen_h = out.screen_h.max(config::BAR_H);
    let h = fixed_h
        .unwrap_or(measured.h)
        .min(screen_h.saturating_sub(20))
        .max(40);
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
        // Keep the OutBack overshoot in the scale (the opacity stops at 1).
        let s = 0.88 + 0.12 * raw.clamp(0.0, 1.15);
        let cx = x as f32 + w as f32 / 2.0;
        let edge = if crate::settings::edge() == config::Edge::Top {
            y as f32
        } else {
            y as f32 + h as f32
        };
        scene::scale_items_about(&mut card_items, s, cx, edge);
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
