//! The workspace switcher: every non-empty Hyprland workspace as a card, with
//! its windows; selecting a card moves that workspace to the monitor the panel
//! was opened on and focuses it there.

use crate::app::AppState;
use crate::model::{Target, WsCard, WsWindow};
use crate::panels::{elide, header};
use crate::services::compositor::CompState;
use crate::ui::render::font::Family;
use crate::ui::scene::style::Insets;
use crate::ui::scene::{Align, Column, Frame, ImageNode, Node, Row, TextNode};
use crate::ui::theme::{self, Layer};

/// Card grid: two 290 px cards plus the 10 px gap fit the 600 px inner width.
pub const CARD_W: u32 = 290;
pub const CARD_H: u32 = 150;
const CARD_GAP: u32 = 10;
const COLUMNS: usize = 2;
const WINDOW_LINES: usize = 3;

/// The switcher's model: normal non-empty workspaces ordered by id. The
/// workspace currently on `monitor` is flagged; its monitor name is compared
/// exactly as Hyprland reports it.
pub fn cards(comp: &CompState, monitor: &str) -> Vec<WsCard> {
    let mut cards: Vec<WsCard> = comp
        .workspaces
        .iter()
        .filter(|w| {
            // Normal workspaces only (special ones have `type: special` and
            // live under a `special:` name), and an empty workspace should not
            // take a card.
            !w.special && w.windows > 0
        })
        .map(|w| {
            let mut windows: Vec<WsWindow> = comp
                .clients
                .iter()
                .filter(|c| w.holds(c) && c.mapped && !c.hidden)
                .map(|c| WsWindow {
                    class: c.app_name().to_string(),
                    title: if c.title.is_empty() {
                        c.app_name().to_string()
                    } else {
                        c.title.clone()
                    },
                })
                .collect();
            windows.sort_by(|a, b| a.title.to_lowercase().cmp(&b.title.to_lowercase()));
            WsCard {
                id: w.id,
                name: w.name.clone(),
                selector: crate::services::compositor::workspace_selector(w.id, &w.name),
                monitor: w.monitor.clone(),
                windows,
                count: w.windows,
                current: w.monitor == monitor && w.active,
            }
        })
        .collect();
    cards.sort_by(|a, b| (a.id, &a.name).cmp(&(b.id, &b.name)));
    cards
}

/// Move the selection by `delta`, wrapping at both ends (the launcher and the
/// wallpaper picker wrap too).
pub fn step(sel: usize, delta: isize, n: usize) -> usize {
    if n == 0 {
        return 0;
    }
    (sel as isize + delta).rem_euclid(n as isize) as usize
}

/// What applying a card does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Apply {
    /// The workspace is already the one shown on the invoking monitor.
    Focus,
    /// Bring it to the invoking monitor (it is already there, or there is no
    /// workspace on the invoking monitor to swap back).
    Move,
    /// Swap it with this workspace selector of the invoking monitor.
    Swap(String),
}

/// Choose how to apply the card `selector`: `current` means it is the
/// workspace active on the invoking monitor, `old` is that monitor's workspace
/// selector at open (a `name:<name>` selector for named workspaces, which is
/// why it stays an `Option` rather than an id).
pub fn decide(
    card_monitor: &str,
    invoking: &str,
    current: bool,
    old: Option<&str>,
    selector: &str,
) -> Apply {
    if current || invoking.is_empty() {
        Apply::Focus
    } else if card_monitor.is_empty()
        || card_monitor == invoking
        || old.is_none()
        || old == Some(selector)
    {
        Apply::Move
    } else {
        Apply::Swap(old.expect("checked just above").to_string())
    }
}

fn window_icon(app: &AppState, w: &WsWindow) -> Node {
    let icon = app
        .model
        .app_for_class(&w.class)
        .and_then(|ai| app.model.apps.get(ai))
        .and_then(|a| app.icons.get(&a.icon, 16))
        .or_else(|| app.icons.get(&w.class, 16));
    let t = theme::t();
    match icon {
        Some(px) => ImageNode::new(px).size(16).radius(theme::SHAPE_XS).into(),
        None => {
            let letter = w
                .class
                .chars()
                .next()
                .unwrap_or('?')
                .to_uppercase()
                .to_string();
            Frame::new(
                TextNode::new(letter)
                    .size(theme::TYPE_LABEL_SMALL)
                    .family(Family::Mono)
                    .color(t.on_primary_container)
                    .halign(crate::ui::scene::HAlign::Center),
            )
            .size(16, 16)
            .radius(theme::SHAPE_XS)
            .bg(t.primary_container)
            .into()
        }
    }
}

fn card(app: &AppState, c: &WsCard, selected: bool, idx: usize) -> Node {
    let t = theme::t();
    let hov = app.input.hover.as_ref() == Some(&Target::WsSelect(idx));
    let bg = if hov {
        theme::state(t.on_surface, Layer::Hover, t.surface_container_high)
    } else {
        t.surface_container_high
    };

    let chip = Frame::new(
        TextNode::new(c.label())
            .size(theme::TYPE_TITLE_MEDIUM)
            .family(Family::Mono)
            .color(t.on_primary_container),
    )
    .insets(Insets::xh(8, 4))
    .radius(theme::SHAPE_SM)
    .bg(t.primary_container);
    let count = if c.count == 1 {
        "1 window".to_string()
    } else {
        format!("{} windows", c.count)
    };
    let badge = Frame::new(
        TextNode::new(count)
            .size(theme::TYPE_LABEL_SMALL)
            .family(Family::Sans)
            .tracking(theme::TRACK_LABEL)
            .color(t.on_secondary_container),
    )
    .insets(Insets::xh(8, 2))
    .radius(theme::SHAPE_FULL)
    .bg(t.secondary_container);
    let mut top = Row::new()
        .gap(8)
        .align(Align::Center)
        .child(chip)
        .child(badge)
        .spacer();
    if c.current {
        top = top.child(
            TextNode::new("current")
                .size(theme::TYPE_LABEL_SMALL)
                .family(Family::Sans)
                .tracking(theme::TRACK_LABEL)
                .color(t.on_surface_variant),
        );
    }

    let title_w = CARD_W - 24 - 16 - 6;
    let mut body = Column::new().gap(2).child(top);
    for w in c.windows.iter().take(WINDOW_LINES) {
        body = body.child(
            Row::new()
                .gap(6)
                .align(Align::Center)
                .child(window_icon(app, w))
                .child(
                    TextNode::new(elide(
                        Family::Sans,
                        &w.title,
                        title_w,
                        &app.fonts,
                        theme::TYPE_LABEL_SMALL,
                    ))
                    .size(theme::TYPE_LABEL_SMALL)
                    .family(Family::Sans)
                    .color(t.on_surface),
                ),
        );
    }
    if c.count > WINDOW_LINES {
        body = body.child(
            TextNode::new(format!("+{} more", c.count - WINDOW_LINES))
                .size(theme::TYPE_LABEL_SMALL)
                .family(Family::Sans)
                .color(t.on_surface_variant),
        );
    }

    let mut f = Frame::new(body)
        .size(CARD_W, CARD_H)
        .pad(12)
        .radius(theme::SHAPE_LG)
        .bg(bg)
        .tag(Target::WsSelect(idx));
    if selected {
        f = f.border(2.0, t.primary);
    }
    f.into()
}

pub fn build(app: &AppState, _inner: u32) -> Node {
    let t = theme::t();
    let cards = &app.model.ws_cards;
    let sel = app.model.ws_sel.min(cards.len().saturating_sub(1));
    let mut col = Column::new()
        .gap(8)
        .align(Align::Stretch)
        .child(header("Workspaces"));
    if cards.is_empty() {
        col = col.child(
            TextNode::new("No open windows")
                .size(theme::TYPE_BODY_MEDIUM)
                .family(Family::Sans)
                .color(t.on_surface_variant),
        );
    }
    for (ci, chunk) in cards.chunks(COLUMNS).enumerate() {
        let base = ci * COLUMNS;
        let mut row = Row::new().gap(CARD_GAP);
        for (j, c) in chunk.iter().enumerate() {
            let idx = base + j;
            row = row.child(card(app, c, idx == sel, idx));
        }
        col = col.child(row);
    }
    col = col.child(
        TextNode::new("← → select · Enter moves it here and focuses · Esc close")
            .size(theme::TYPE_LABEL_SMALL)
            .family(Family::Sans)
            .color(t.on_surface_variant),
    );
    col.into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::compositor::{Client, Workspace};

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

    fn client(class: &str, title: &str, workspace: i32) -> Client {
        Client {
            class: class.into(),
            title: title.into(),
            workspace,
            workspace_name: workspace.to_string(),
            mapped: true,
            ..Client::default()
        }
    }

    fn named_client(class: &str, title: &str, workspace: &str) -> Client {
        Client {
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
    fn only_non_empty_normal_workspaces_get_cards() {
        let comp = state(
            vec![
                ws(1, "1", "DP-1", 2),
                ws(2, "2", "DP-1", 0),
                ws(3, "3", "DP-2", 1),
                ws(-99, "special:magic", "DP-1", 4),
            ],
            vec![
                client("foot", "shell", 1),
                client("firefox", "news", 1),
                client("steam", "game", 3),
            ],
        );
        let cards = cards(&comp, "DP-1");
        assert_eq!(
            cards.iter().map(|c| c.id).collect::<Vec<_>>(),
            [1, 3],
            "empty and special workspaces are left out, order is by id"
        );
        assert_eq!(cards[0].windows.len(), 2);
        assert_eq!(cards[0].count, 2);
        assert_eq!(
            cards[0].windows[0].title, "news",
            "windows are title-sorted"
        );
        assert_eq!(cards[1].windows[0].class, "steam");
    }

    #[test]
    fn the_workspace_on_the_invoking_monitor_is_marked() {
        let mut shown = ws(1, "1", "DP-1", 1);
        shown.active = true;
        let mut hidden_here = ws(5, "5", "DP-1", 1);
        hidden_here.active = false;
        let comp = state(
            vec![
                shown,
                ws(2, "2", "HDMI-A-1", 1),
                ws(3, "3", "DP-2", 1),
                hidden_here,
            ],
            vec![
                client("foot", "a", 1),
                client("foot", "b", 2),
                client("foot", "c", 3),
                client("foot", "d", 5),
            ],
        );
        let on_dp1 = cards(&comp, "DP-1");
        assert!(
            on_dp1.iter().find(|c| c.id == 1).unwrap().current,
            "the active workspace on the invoking monitor is the current one"
        );
        assert!(
            !on_dp1.iter().find(|c| c.id == 5).unwrap().current,
            "a hidden workspace on the same monitor is not current"
        );
        assert_eq!(
            on_dp1.iter().filter(|c| c.current).count(),
            1,
            "only one workspace is shown on a monitor"
        );
        assert!(cards(&comp, "DP-9").iter().all(|c| !c.current));
    }

    #[test]
    fn selection_wraps_at_both_ends() {
        assert_eq!(step(0, -1, 3), 2);
        assert_eq!(step(2, 1, 3), 0);
        assert_eq!(step(1, 1, 3), 2);
        assert_eq!(step(1, -1, 3), 0);
        assert_eq!(step(0, 0, 3), 0);
        assert_eq!(step(0, 1, 0), 0, "an empty switcher selects nothing");
    }

    #[test]
    fn the_apply_decision_swaps_with_a_named_workspace() {
        // A named workspace on the invoking monitor has no numeric id; it must
        // still be swapped back, not mistaken for "no workspace".
        assert_eq!(
            decide("HDMI-A-1", "DP-1", false, Some("name:code"), "2"),
            Apply::Swap("name:code".into())
        );
        assert_eq!(
            decide("HDMI-A-1", "DP-1", false, Some("1"), "2"),
            Apply::Swap("1".into())
        );
        // A monitor with nothing to swap back: plain move.
        assert_eq!(decide("HDMI-A-1", "DP-1", false, None, "2"), Apply::Move);
        // Already on the invoking monitor (hidden or shown): just focus it.
        assert_eq!(
            decide("DP-1", "DP-1", false, Some("1"), "name:code"),
            Apply::Move
        );
        assert_eq!(decide("DP-1", "DP-1", true, Some("1"), "1"), Apply::Focus);
        // Selecting the same workspace that would be swapped back: move/focus.
        assert_eq!(
            decide("HDMI-A-1", "DP-1", false, Some("name:code"), "name:code"),
            Apply::Move
        );
    }

    #[test]
    fn named_workspaces_are_normal_workspaces() {
        // Hyprland's JSON has no id for a named workspace; the card must carry
        // its name and a `name:` selector the dispatchers understand.
        let comp = state(
            vec![ws(0, "code", "DP-1", 1)],
            vec![named_client("foot", "editor", "code")],
        );
        let cards = cards(&comp, "DP-1");
        assert_eq!(cards.len(), 1);
        assert_eq!(cards[0].id, 0);
        assert_eq!(cards[0].label(), "code");
        assert_eq!(cards[0].selector, "name:code");
        assert_eq!(cards[0].windows[0].title, "editor");
        assert_eq!(
            crate::services::compositor::workspace_selector(2, "2"),
            "2",
            "numbered workspaces keep their numeric selector"
        );
    }

    #[test]
    fn two_named_workspaces_do_not_share_windows() {
        // Both named workspaces read as id 0; their windows must follow the
        // workspace name, not the id. A numbered workspace alongside keeps
        // matching by id.
        let comp = state(
            vec![
                ws(0, "alpha", "DP-1", 1),
                ws(0, "beta", "DP-1", 1),
                ws(3, "3", "HDMI-A-1", 1),
            ],
            vec![
                named_client("foot", "in alpha", "alpha"),
                named_client("firefox", "in beta", "beta"),
                client("steam", "in three", 3),
            ],
        );
        let cards = cards(&comp, "DP-1");
        assert_eq!(cards.len(), 3);
        let alpha = cards.iter().find(|c| c.name == "alpha").unwrap();
        let beta = cards.iter().find(|c| c.name == "beta").unwrap();
        let three = cards.iter().find(|c| c.id == 3).unwrap();
        assert_eq!(alpha.windows.len(), 1);
        assert_eq!(alpha.windows[0].title, "in alpha");
        assert_eq!(alpha.count, 1);
        assert_eq!(beta.windows.len(), 1);
        assert_eq!(beta.windows[0].title, "in beta");
        assert_eq!(beta.count, 1);
        assert_eq!(three.windows.len(), 1);
        assert_eq!(three.windows[0].title, "in three");
        assert_eq!(three.count, 1);
    }

    #[test]
    fn hidden_windows_are_not_listed_but_still_counted() {
        let mut hidden = client("discord", "secret", 1);
        hidden.hidden = true;
        let comp = state(
            vec![ws(1, "1", "DP-1", 2)],
            vec![client("foot", "shell", 1), hidden],
        );
        let cards = cards(&comp, "DP-1");
        assert_eq!(cards[0].windows.len(), 1);
        assert_eq!(cards[0].count, 2, "the card still says two windows");
    }
}
