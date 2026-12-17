//! The settings sidebar: the Settings window's pages as groups in the
//! dashboard's right-edge surface.
//!
//! It is the dashboard surface in another mode (`DashMode::Settings`): same
//! layer, bar join, slide, exclusive zone, outside-click backdrop and
//! scrolling column. Every page of the window is one expandable group (one
//! open at a time); a search pill on top filters every control; the full
//! window stays one tap away ("All settings…") for what a 404 px column
//! cannot hold. Controls write through the same `settings::` setters the
//! window uses and apply through `AppState::on_settings_changed`.
//!
//! Keyboard: Tab/Shift-Tab and Up/Down move a focus ring over the rows,
//! Left/Right change a slider or step a choice row, Enter/Space presses,
//! typing starts the search, Escape leaves search, then focus, then closes.

use std::process::Command;

use crate::app::input::Key;
use crate::app::AppState;
use crate::config::{self, glyph, Edge};
use crate::model::{ChipGroup, Ctl, DashMode, DispOp, Panel, Target};
use crate::panels::dashboard::{
    group, hits_for, DashScroll, DashboardScene, BODY_PAD, GAP, GROUP_HEAD_H, PAD,
};
use crate::config::Widget;
use crate::settings::{self, Section};
use crate::settings_window::{SliderKey, ToggleKey, CATEGORIES};
use crate::ui::components::{self, Button};
use crate::ui::render::fb::Rect;
use crate::ui::render::font::Family;
use crate::ui::scene::style::Insets;
use crate::ui::scene::{
    self, Align, Column, Corners, Frame, HAlign, Node, Row as SRow, TextNode,
};
use crate::ui::theme::{self, Feedback};

const ROW_H: u32 = 48;
const SEARCH_H: u32 = 40;
/// A Layout widget row; with `SPACE_SM` between rows it is the drag stride.
const LAYOUT_ROW_H: u32 = 40;

// ------------------------------------------------------------------ rows --

/// One control row inside an expanded section.
enum Row {
    Switch(&'static str, ToggleKey),
    Slider(&'static str, SliderKey),
    /// A choice among a few labelled options (one focus stop; Left/Right step).
    Choice(&'static str, ChipGroup, Vec<String>, Option<usize>),
    /// A full-width action with a supporting line.
    Button(String, String, Ctl),
    /// A wrapped row of action chips (label, control, selected).
    Chips(Vec<(String, Ctl, bool)>),
    /// A small heading (a monitor's name).
    Heading(String),
    /// A Layout sub-list header: section, expanded, widget count.
    LayoutHead(Section, bool, usize),
    /// A widget of a Layout list: section, widget, index, list length.
    LayoutItem(Section, Widget, usize, usize),
    Note(String),
}

enum Line {
    Head(usize),
    Row(Row),
}

fn pick(keys: &[&str], cur: &str) -> Option<usize> {
    keys.iter().position(|k| *k == cur)
}

const CHROME: [&str; 3] = ["flush", "centered", "islands"];
const SHAPE: [&str; 3] = ["rounded", "s-curve", "bevel"];
const EDGE: [&str; 2] = ["top", "bottom"];
const MOTION: [&str; 3] = ["lively", "subtle", "off"];
const CLOCK_SHOW: [&str; 4] = ["time", "datetime", "daytime", "daydatetime"];
const SORT: [&str; 3] = ["name", "recent", "frequent"];
const POWER: [&str; 3] = ["power-saver", "balanced", "performance"];

fn labels(l: &[&str]) -> Vec<String> {
    l.iter().map(|s| s.to_string()).collect()
}

/// Options and the current one for a choice group.
fn choice(g: ChipGroup, power: &str) -> (Vec<String>, Option<usize>) {
    settings::with(|s| match g {
        ChipGroup::Chrome => (
            labels(&["Flush", "Centered", "Islands"]),
            pick(&CHROME, &s.chrome),
        ),
        ChipGroup::Shape => (
            labels(&["Rounded", "S-curve", "Bevel"]),
            pick(&SHAPE, &s.shape),
        ),
        ChipGroup::Edge => (labels(&["Top", "Bottom"]), pick(&EDGE, &s.edge)),
        ChipGroup::Motion => (
            labels(&["Lively", "Subtle", "Off"]),
            pick(&MOTION, &s.motion),
        ),
        ChipGroup::Theme => (
            config::THEMES.iter().map(|t| t.name.to_string()).collect(),
            config::THEMES.iter().position(|t| t.id == s.theme),
        ),
        ChipGroup::ClockShow => (
            labels(&["Time", "Date & time", "Day & time", "Day, date & time"]),
            pick(&CLOCK_SHOW, &s.clock_show),
        ),
        ChipGroup::WeekStart => (
            labels(&["Monday", "Sunday"]),
            Some(if s.week_starts_monday { 0 } else { 1 }),
        ),
        ChipGroup::LauncherSort => (
            labels(&["Name", "Recent", "Frequent"]),
            pick(&SORT, &s.launcher_sort),
        ),
        ChipGroup::Power => (
            labels(&["Power saver", "Balanced", "Performance"]),
            pick(&POWER, power),
        ),
    })
}

/// The Layout section: one expandable list per bar section, with the same
/// edits the window's Layout page makes (`settings::{add,remove,move}_widget`).
fn layout_rows(app: &AppState) -> Vec<Row> {
    let d = &app.model.dashboard;
    let mut v = Vec::new();
    for (si, sec) in Section::ALL.iter().copied().enumerate() {
        let items = settings::layout(sec);
        let open = d.set_lay_open & (1 << si) != 0;
        v.push(Row::LayoutHead(sec, open, items.len()));
        if !open {
            continue;
        }
        let len = items.len();
        for (i, w) in items.iter().copied().enumerate() {
            v.push(Row::LayoutItem(sec, w, i, len));
            if d.set_lay_move == Some((sec, w)) {
                v.push(Row::Chips(
                    Section::ALL
                        .iter()
                        .copied()
                        .filter(|t| *t != sec)
                        .map(|t| (format!("Move to {}", t.label()), Ctl::LayoutMoveTo(sec, w, t), false))
                        .collect(),
                ));
            }
        }
        let free: Vec<Widget> = Widget::ALL
            .iter()
            .copied()
            .filter(|w| !items.contains(w))
            .collect();
        if !free.is_empty() {
            let adding = d.set_lay_add == Some(sec);
            v.push(Row::Chips(vec![(
                if adding { "Cancel" } else { "Add widget" }.to_string(),
                Ctl::LayoutAddMenu(sec),
                adding,
            )]));
            if adding {
                v.push(Row::Chips(
                    free.into_iter()
                        .map(|w| (w.label().to_string(), Ctl::LayoutAdd(sec, w), false))
                        .collect(),
                ));
            }
        }
    }
    v.push(Row::Button(
        "Open the full editor".into(),
        "Same lists in the settings window".into(),
        Ctl::EditorPage(4),
    ));
    v
}

fn rows_for(sec: usize, app: &AppState) -> Vec<Row> {
    let d = &app.model.dashboard;
    match sec {
        0 => vec![
            Row::Choice("Chrome", ChipGroup::Chrome, vec![], None),
            Row::Choice("Shape", ChipGroup::Shape, vec![], None),
            Row::Choice("Edge", ChipGroup::Edge, vec![], None),
            Row::Slider("Opacity", SliderKey::Opacity),
            Row::Slider("Rounding", SliderKey::Rounding),
            Row::Switch("Attach to screen edges", ToggleKey::AttachEdges),
            Row::Switch("Auto-hide", ToggleKey::AutoHide),
            Row::Slider("Auto-hide delay", SliderKey::AutoHideDelay),
            Row::Switch("Float over windows", ToggleKey::OverWindows),
        ],
        1 => vec![Row::Choice("Palette", ChipGroup::Theme, vec![], None)],
        2 => vec![
            Row::Switch("24-hour clock", ToggleKey::Clock24),
            Row::Choice("Bar shows", ChipGroup::ClockShow, vec![], None),
            Row::Switch("Short weekday", ToggleKey::ShortDay),
            Row::Choice("Week starts", ChipGroup::WeekStart, vec![], None),
            Row::Switch("Week numbers", ToggleKey::WeekNumbers),
            Row::Switch("Swedish holidays", ToggleKey::Holidays),
            Row::Switch("Holiday name in footer", ToggleKey::HolidayFooter),
        ],
        3 => vec![Row::Choice("Motion", ChipGroup::Motion, vec![], None)],
        4 => layout_rows(app),
        5 => vec![
            Row::Choice("Result order", ChipGroup::LauncherSort, vec![], None),
            Row::Switch("File search", ToggleKey::FileSearch),
        ],
        6 => vec![Row::Choice(
            "Power profile",
            ChipGroup::Power,
            vec![],
            None,
        )],
        7 => {
            let mut v = Vec::new();
            for (i, m) in app.model.comp.monitors.iter().enumerate() {
                let hz = crate::arrange::fmt_hz(m.refresh);
                v.push(Row::Heading(if m.disabled {
                    format!("{} · disabled", m.name)
                } else {
                    format!("{} · {}×{} @ {hz} Hz", m.name, m.w, m.h)
                }));
                let mut chips = vec![(
                    if m.disabled { "Enable" } else { "Enabled" }.to_string(),
                    Ctl::Display(DispOp::Toggle, i),
                    !m.disabled,
                )];
                if !m.disabled {
                    chips.push((
                        format!("{}×{}", m.w, m.h),
                        Ctl::Display(DispOp::Resolution, i),
                        false,
                    ));
                    chips.push((
                        format!("Scale {}×", crate::arrange::fmt_scale(m.scale)),
                        Ctl::Display(DispOp::Scale, i),
                        false,
                    ));
                }
                chips.push(("Reset".into(), Ctl::Display(DispOp::Reset, i), false));
                v.push(Row::Chips(chips));
            }
            v.push(Row::Chips(vec![
                ("Identify".into(), Ctl::Identify, false),
                ("Arrange…".into(), Ctl::Arrange, false),
            ]));
            if !d.set_notice.is_empty() {
                v.push(Row::Note(d.set_notice.clone()));
            }
            v
        }
        8 => {
            let mut v = vec![Row::Chips(vec![
                ("Open file".into(), Ctl::OpenFile, false),
                ("Open folder".into(), Ctl::OpenFolder, false),
                ("Backup".into(), Ctl::Backup, false),
                ("Restore".into(), Ctl::Restore, false),
            ])];
            if d.set_confirm_reset {
                v.push(Row::Note("Reset every setting to its default?".into()));
                v.push(Row::Chips(vec![
                    ("Yes, reset".into(), Ctl::ResetYes, false),
                    ("Cancel".into(), Ctl::ResetNo, false),
                ]));
            } else {
                v.push(Row::Chips(vec![(
                    "Reset defaults".into(),
                    Ctl::ResetAsk,
                    false,
                )]));
            }
            if !d.set_notice.is_empty() {
                v.push(Row::Note(d.set_notice.clone()));
            }
            v
        }
        _ => vec![
            Row::Note(format!("Pilo {}", env!("CARGO_PKG_VERSION"))),
            Row::Note("A Rust Wayland bar for Hyprland.".into()),
        ],
    }
}

/// The text a row is found by.
fn row_terms(r: &Row, app: &AppState) -> Vec<String> {
    match r {
        Row::Switch(l, _) | Row::Slider(l, _) => vec![l.to_string()],
        Row::Choice(l, g, _, _) => {
            let mut v = vec![l.to_string()];
            v.extend(choice(*g, &power_now(app)).0);
            v
        }
        Row::Button(l, s, _) => vec![l.clone(), s.clone()],
        Row::Chips(c) => c.iter().map(|(l, _, _)| l.clone()).collect(),
        Row::LayoutHead(s, _, _) => vec![s.label().to_string(), "widgets".into()],
        Row::LayoutItem(_, w, _, _) => vec![w.label().to_string()],
        Row::Heading(_) | Row::Note(_) => vec![],
    }
}

fn lines(app: &AppState) -> Vec<Line> {
    let d = &app.model.dashboard;
    let q = d.set_query.trim().to_lowercase();
    let mut out = Vec::new();
    if q.is_empty() {
        for sec in 0..CATEGORIES.len() {
            out.push(Line::Head(sec));
            if d.set_open == Some(sec) {
                out.extend(rows_for(sec, app).into_iter().map(Line::Row));
            }
        }
    } else {
        for sec in 0..CATEGORIES.len() {
            // A section's name finds all of its rows.
            let whole = CATEGORIES[sec].0.to_lowercase().contains(&q);
            for r in rows_for(sec, app) {
                if whole
                    || row_terms(&r, app)
                        .iter()
                        .any(|t| t.to_lowercase().contains(&q))
                {
                    out.push(Line::Row(r));
                }
            }
        }
    }
    out
}

/// How a focus stop reacts to the keyboard.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SlotKind {
    Press,
    Slide(SliderKey),
    Step(ChipGroup),
}

#[derive(Clone, Copy, Debug)]
pub struct Slot {
    pub ctl: Ctl,
    pub kind: SlotKind,
}

fn line_slots(l: &Line, app: &AppState) -> Vec<Slot> {
    let press = |ctl| Slot {
        ctl,
        kind: SlotKind::Press,
    };
    match l {
        Line::Head(s) => vec![press(Ctl::Section(*s))],
        Line::Row(r) => match r {
            Row::Switch(_, k) => vec![press(Ctl::Toggle(*k))],
            Row::Slider(_, k) => vec![Slot {
                ctl: Ctl::Slider(*k),
                kind: SlotKind::Slide(*k),
            }],
            Row::Choice(_, g, _, _) => {
                let cur = choice(*g, &power_now(app)).1.unwrap_or(0);
                vec![Slot {
                    ctl: Ctl::Chip(*g, cur),
                    kind: SlotKind::Step(*g),
                }]
            }
            Row::Button(_, _, c) => vec![press(*c)],
            Row::Chips(c) => c.iter().map(|(_, c, _)| press(*c)).collect(),
            Row::LayoutHead(s, _, _) => vec![press(Ctl::LayoutSec(*s))],
            Row::LayoutItem(s, w, i, len) => {
                // Up, down, move-to, remove: each its own focus stop (a
                // missing arrow at the list's end is skipped).
                let mut v = Vec::new();
                if *i > 0 {
                    v.push(press(Ctl::LayoutUp(*s, *w)));
                }
                if i + 1 < *len {
                    v.push(press(Ctl::LayoutDown(*s, *w)));
                }
                v.push(press(Ctl::LayoutMoveMenu(*s, *w)));
                v.push(press(Ctl::LayoutRemove(*s, *w)));
                v
            }
            Row::Heading(_) | Row::Note(_) => vec![],
        },
    }
}

pub fn slots(app: &AppState) -> Vec<Slot> {
    lines(app)
        .iter()
        .flat_map(|l| line_slots(l, app))
        .collect()
}

// ----------------------------------------------------------------- nodes --

fn fb(app: &AppState, ctl: Ctl) -> Feedback {
    app.panel_feedback(&Target::Set(ctl))
}

fn label_text(text: &str, color: config::Rgba) -> TextNode {
    TextNode::new(text)
        .size(theme::TYPE_BODY_MEDIUM)
        .family(Family::Sans)
        .tracking(theme::TRACK_BODY)
        .color(color)
}

fn ring(f: Frame, focused: bool) -> Frame {
    if focused {
        f.border(2.0, theme::t().primary)
    } else {
        f
    }
}

fn slider_text(key: SliderKey) -> (String, f32, &'static str) {
    settings::with(|s| match key {
        SliderKey::Opacity => (
            format!("{:.0}%", s.opacity * 100.0),
            ((s.opacity - 0.3) / 0.7).clamp(0.0, 1.0),
            glyph::THEME,
        ),
        SliderKey::Rounding => (
            format!("{:.0}px", s.rounding),
            (s.rounding / 24.0).clamp(0.0, 1.0),
            glyph::LAYOUT,
        ),
        SliderKey::AutoHideDelay => (
            format!("{:.1}s", s.auto_hide_delay_ms as f32 / 1000.0),
            ((s.auto_hide_delay_ms as f32 - 100.0) / 1900.0).clamp(0.0, 1.0),
            glyph::BOLT,
        ),
    })
}

/// A wrapped row of 32 px chips, `width` px wide.
fn wrap_chips(app: &AppState, width: u32, chips: Vec<(u32, Node)>) -> Node {
    let mut col = Column::new().gap(theme::SPACE_SM).align(Align::Start);
    let mut line = SRow::new().gap(theme::SPACE_SM);
    let mut used = 0u32;
    let mut any = false;
    let _ = app;
    for (w, node) in chips {
        if any && used + theme::SPACE_SM + w > width {
            col = col.child(std::mem::replace(
                &mut line,
                SRow::new().gap(theme::SPACE_SM),
            ));
            used = 0;
        }
        used += w + if used > 0 { theme::SPACE_SM } else { 0 };
        line = line.child(node);
        any = true;
    }
    if any {
        col = col.child(line);
    }
    col.into()
}

fn chip_width(app: &AppState, label: &str) -> u32 {
    app.fonts
        .measure(Family::Sans, label, theme::TYPE_BODY_MEDIUM, theme::TRACK_LABEL)
        + theme::SPACE_MD * 2
        + 4
}

fn row_node(app: &AppState, r: &Row, bw: u32, focus: &mut dyn FnMut(usize) -> Vec<bool>) -> Node {
    let tk = theme::t();
    let power = &power_now(app);
    match r {
        Row::Switch(label, key) => {
            let f = focus(1)[0];
            let ctl = Ctl::Toggle(*key);
            let on = settings::with(|s| match key {
                ToggleKey::AttachEdges => s.attach_edges,
                ToggleKey::AutoHide => s.auto_hide,
                ToggleKey::OverWindows => s.over_windows,
                ToggleKey::Clock24 => s.clock_24h,
                ToggleKey::ShortDay => s.clock_short_day,
                ToggleKey::WeekNumbers => s.week_numbers,
                ToggleKey::Holidays => s.calendar_holidays,
                ToggleKey::HolidayFooter => s.holiday_footer,
                ToggleKey::FileSearch => s.file_search,
            });
            let row = SRow::new()
                .gap(theme::SPACE_MD)
                .child(label_text(label, tk.on_surface))
                .spacer()
                .child(components::switch_feedback(
                    on,
                    if on { 1.0 } else { 0.0 },
                    Target::Set(ctl),
                    fb(app, ctl),
                ));
            let mut fr = Frame::new(row)
                .insets(Insets::xh(theme::SPACE_SM, 0))
                .size(bw, ROW_H)
                .radius(theme::SHAPE_SM)
                .tag(Target::Set(ctl));
            if let Some(c) = fb(app, ctl).veil(tk.on_surface) {
                fr = fr.bg(c);
            }
            ring(fr, f).into()
        }
        Row::Slider(label, key) => {
            let f = focus(1)[0];
            let (text, frac, g) = slider_text(*key);
            components::slider_pill(
                &app.fonts,
                components::SliderPill {
                    width: bw,
                    glyph: g,
                    label,
                    percent: 0,
                    text: Some(&text),
                    frac,
                    muted: false,
                    focused: f,
                    icon_target: None,
                    track: Target::Set(Ctl::Slider(*key)),
                    action: None,
                    hover_icon: false,
                    hover_action: false,
                },
            )
        }
        Row::Choice(label, g, _, _) => {
            let f = focus(1)[0];
            let (opts, cur) = choice(*g, power);
            let chips: Vec<(u32, Node)> = opts
                .iter()
                .enumerate()
                .map(|(i, o)| {
                    let ctl = Ctl::Chip(*g, i);
                    (
                        chip_width(app, o),
                        components::chip_feedback(o, cur == Some(i), Target::Set(ctl), fb(app, ctl)),
                    )
                })
                .collect();
            Column::new()
                .gap(theme::SPACE_XS)
                .align(Align::Start)
                .child(
                    Frame::new(label_text(
                        label,
                        if f { tk.primary } else { tk.on_surface_variant },
                    ))
                    .insets(Insets::xh(theme::SPACE_SM, 0))
                    .size(bw, 24),
                )
                .child(wrap_chips(app, bw, chips))
                .into()
        }
        Row::Button(label, support, ctl) => {
            let f = focus(1)[0];
            let mut col = Column::new().gap(1).child(label_text(label, tk.on_surface));
            if !support.is_empty() {
                col = col.child(
                    TextNode::new(support.as_str())
                        .size(theme::TYPE_BODY_SMALL)
                        .family(Family::Sans)
                        .tracking(theme::TRACK_BODY)
                        .color(tk.on_surface_variant),
                );
            }
            let row = SRow::new().child(col).spacer().child(
                TextNode::new(glyph::CHEVRON_DOWN)
                    .size(config::FONT_SIZE)
                    .family(Family::Mono)
                    .color(tk.on_surface_variant),
            );
            let mut fr = Frame::new(row)
                .insets(Insets::xh(theme::SPACE_SM, 0))
                .size(bw, ROW_H)
                .radius(theme::SHAPE_SM)
                .tag(Target::Set(*ctl));
            if let Some(c) = fb(app, *ctl).veil(tk.on_surface) {
                fr = fr.bg(c);
            }
            ring(fr, f).into()
        }
        Row::Chips(items) => {
            let foc = focus(items.len());
            let chips: Vec<(u32, Node)> = items
                .iter()
                .zip(foc)
                .map(|((label, ctl, sel), f)| {
                    let n = components::chip_feedback(
                        label,
                        *sel,
                        Target::Set(*ctl),
                        if f { Feedback(0.16) } else { fb(app, *ctl) },
                    );
                    (chip_width(app, label), n)
                })
                .collect();
            wrap_chips(app, bw, chips)
        }
        Row::LayoutHead(sec, open, n) => {
            let ctl = Ctl::LayoutSec(*sec);
            let f = focus(1)[0];
            let row = SRow::new()
                .gap(theme::SPACE_SM)
                .child(label_text(sec.label(), tk.on_surface))
                .child(label_text(&format!("· {n}"), tk.on_surface_variant))
                .spacer()
                .child(
                    TextNode::new(if *open { glyph::CHEVRON_UP } else { glyph::CHEVRON_DOWN })
                        .size(config::FONT_SIZE)
                        .family(Family::Mono)
                        .color(tk.on_surface_variant),
                );
            let mut fr = Frame::new(row)
                .insets(Insets::xh(theme::SPACE_SM, 0))
                .size(bw, 40)
                .radius(theme::SHAPE_SM)
                .tag(Target::Set(ctl));
            if let Some(c) = fb(app, ctl).veil(tk.on_surface) {
                fr = fr.bg(c);
            }
            ring(fr, f).into()
        }
        Row::LayoutItem(sec, w, i, len) => {
            let body = Ctl::LayoutDrag(*sec, *w);
            let mut btns = SRow::new().gap(theme::SPACE_XS);
            let mut specs: Vec<(Ctl, &str)> = Vec::new();
            if *i > 0 {
                specs.push((Ctl::LayoutUp(*sec, *w), glyph::CHEVRON_UP));
            }
            if i + 1 < *len {
                specs.push((Ctl::LayoutDown(*sec, *w), glyph::CHEVRON_DOWN));
            }
            specs.push((Ctl::LayoutMoveMenu(*sec, *w), "\u{f061}"));
            specs.push((Ctl::LayoutRemove(*sec, *w), glyph::CLOSE));
            let foc = focus(specs.len());
            for ((ctl, g), f) in specs.into_iter().zip(foc) {
                let mut b = Frame::new(
                    TextNode::new(g)
                        .size(config::FONT_SMALL)
                        .family(Family::Mono)
                        .color(tk.on_surface_variant)
                        .width(28)
                        .halign(HAlign::Center),
                )
                .size(32, 32)
                .radius(theme::SHAPE_FULL)
                .tag(Target::Set(ctl));
                if let Some(c) = fb(app, ctl).veil(tk.on_surface) {
                    b = b.bg(c);
                }
                btns = btns.child(ring(b, f));
            }
            let row = SRow::new()
                .gap(theme::SPACE_SM)
                .child(
                    TextNode::new("\u{2261}")
                        .size(config::FONT_SIZE)
                        .family(Family::Mono)
                        .color(tk.on_surface_variant)
                        .width(20)
                        .halign(HAlign::Center),
                )
                .child(label_text(w.label(), tk.on_surface))
                .spacer()
                .child(btns);
            let mut fr = Frame::new(row)
                .insets(Insets::xh(theme::SPACE_SM, 0))
                .size(bw, LAYOUT_ROW_H)
                .radius(theme::SHAPE_SM)
                .bg(tk.surface_container_highest)
                .tag(Target::Set(body));
            if let Some(c) = fb(app, body).veil(tk.on_surface) {
                fr = fr.bg(c);
            }
            fr.into()
        }
        Row::Heading(t) => Frame::new(
            TextNode::new(crate::panels::elide(
                Family::Sans,
                t,
                bw,
                &app.fonts,
                theme::TYPE_BODY_MEDIUM,
            ))
            .size(theme::TYPE_BODY_MEDIUM)
            .family(Family::Sans)
            .tracking(theme::TRACK_LABEL)
            .color(tk.on_surface_variant),
        )
        .insets(Insets::xh(theme::SPACE_SM, 0))
        .size(bw, 24)
        .into(),
        Row::Note(t) => Frame::new(
            TextNode::new(crate::panels::wrap(
                t,
                bw.saturating_sub(16),
                3,
                &app.fonts,
                theme::TYPE_BODY_SMALL,
            ))
            .size(theme::TYPE_BODY_SMALL)
            .family(Family::Sans)
            .tracking(theme::TRACK_BODY)
            .color(tk.on_surface_variant),
        )
        .insets(Insets::xh(theme::SPACE_SM, 0))
        .size(bw, 0)
        .into(),
    }
}

fn summary(sec: usize, app: &AppState) -> String {
    let _ = &app.model.dashboard;
    match sec {
        0 => settings::with(|s| format!("{} · {}", cap(&s.edge), cap(&s.chrome))),
        1 => config::scheme_for(&settings::theme()).name.to_string(),
        2 => settings::with(|s| if s.clock_24h { "24 h" } else { "12 h" }.to_string()),
        3 => settings::with(|s| cap(&s.motion)),
        5 => settings::with(|s| cap(&s.launcher_sort)),
        6 => power_now(app).replace('-', " "),
        7 => {
            let n = app.model.comp.monitors.len();
            format!("{n} display{}", if n == 1 { "" } else { "s" })
        }
        _ => String::new(),
    }
}

fn cap(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => String::new(),
    }
}

fn head_node(app: &AppState, sec: usize, inner: u32, focused: bool) -> Node {
    let tk = theme::t();
    let open = app.model.dashboard.set_open == Some(sec);
    let ctl = Ctl::Section(sec);
    let (title, g) = (CATEGORIES[sec].0, CATEGORIES[sec].1);
    let sum = crate::panels::elide(
        Family::Sans,
        &summary(sec, app),
        inner.saturating_sub(140),
        &app.fonts,
        theme::TYPE_BODY_SMALL,
    );
    let row = SRow::new()
        .gap(12)
        .child(
            TextNode::new(g)
                .size(config::FONT_SIZE)
                .family(Family::Mono)
                .color(tk.on_surface_variant)
                .width(24)
                .halign(HAlign::Center),
        )
        .child(label_text(title, tk.on_surface))
        .spacer()
        .child(
            TextNode::new(sum)
                .size(theme::TYPE_BODY_SMALL)
                .family(Family::Sans)
                .tracking(theme::TRACK_BODY)
                .color(tk.on_surface_variant),
        )
        .child(
            TextNode::new(if open {
                glyph::CHEVRON_UP
            } else {
                glyph::CHEVRON_DOWN
            })
            .size(config::FONT_SIZE)
            .family(Family::Mono)
            .color(tk.on_surface_variant)
            .width(20)
            .halign(HAlign::Center),
        );
    let mut f = Frame::new(row)
        .insets(Insets::xh(BODY_PAD, 0))
        .size(inner, GROUP_HEAD_H)
        .radius(theme::SHAPE_LG)
        .tag(Target::Set(ctl));
    if let Some(c) = fb(app, ctl).veil(tk.on_surface) {
        f = f.bg(c);
    }
    ring(f, focused).into()
}

fn search_node(app: &AppState, inner: u32) -> Node {
    let tk = theme::t();
    let d = &app.model.dashboard;
    let editing = d.set_search_focus;
    let shown = if d.set_query.is_empty() && !editing {
        "Search settings".to_string()
    } else if editing {
        format!("{}│", d.set_query)
    } else {
        d.set_query.clone()
    };
    let mut row = SRow::new()
        .gap(12)
        .child(
            TextNode::new(glyph::SEARCH)
                .size(config::FONT_SIZE)
                .family(Family::Mono)
                .color(tk.on_surface_variant)
                .width(24)
                .halign(HAlign::Center),
        )
        .child(label_text(
            &crate::panels::elide(
                Family::Sans,
                &shown,
                inner.saturating_sub(100),
                &app.fonts,
                theme::TYPE_BODY_MEDIUM,
            ),
            if d.set_query.is_empty() && !editing {
                tk.on_surface_variant
            } else {
                tk.on_surface
            },
        ))
        .spacer();
    if !d.set_query.is_empty() {
        row = row.child(
            Frame::new(
                TextNode::new(glyph::CLOSE)
                    .size(config::FONT_SIZE)
                    .family(Family::Mono)
                    .color(tk.on_surface_variant)
                    .width(24)
                    .halign(HAlign::Center),
            )
            .size(32, 32)
            .radius(theme::SHAPE_FULL)
            .tag(Target::Set(Ctl::SearchClear)),
        );
    }
    let mut f = Frame::new(row)
        .insets(Insets::xh(14, 0))
        .size(inner, SEARCH_H)
        .radius(theme::SHAPE_FULL)
        .bg(tk.surface_container_high)
        .tag(Target::Set(Ctl::Search));
    if editing {
        f = f.border(2.0, tk.primary);
    }
    f.into()
}

pub fn build(app: &AppState, out_idx: usize) -> Option<DashboardScene> {
    let out = app.outs.get(out_idx)?;
    let (w, h) = out.dashboard.conf?;
    if w == 0 || h == 0 {
        return None;
    }
    let d = &app.model.dashboard;
    let inner = w.saturating_sub(PAD * 2);
    let bw = inner.saturating_sub(BODY_PAD * 2);
    let tk = theme::t();
    let ctx = scene::Ctx { fonts: &app.fonts };
    let edge = settings::edge();

    // Pinned: title + close, the search pill; footer: the full editor.
    let head: Node = SRow::new()
        .gap(theme::SPACE_SM)
        .child(crate::panels::header("Settings"))
        .spacer()
        .child(crate::panels::icon_button(
            glyph::CLOSE,
            Target::ClosePanel,
            false,
            app,
        ))
        .into();
    let head_h = head.measure(&ctx).h;
    let search = search_node(app, inner);
    let viewport_top = PAD + head_h + GAP + SEARCH_H + GAP;
    let foot_h = 40;
    let foot_top = h.saturating_sub(PAD + foot_h);
    let viewport = Rect::new(0, viewport_top, w, foot_top.saturating_sub(GAP + viewport_top));
    let foot: Node = SRow::new()
        .gap(theme::SPACE_SM)
        .child(components::button(
            Button::Tonal,
            "All settings…",
            Target::Set(Ctl::AllSettings),
            fb(app, Ctl::AllSettings),
        ))
        .spacer()
        .child(
            TextNode::new("Full editor")
                .size(theme::TYPE_BODY_SMALL)
                .family(Family::Sans)
                .tracking(theme::TRACK_BODY)
                .color(tk.on_surface_variant),
        )
        .into();

    // The section column.
    let all = lines(app);
    let focus = d.set_focus;
    let mut counter = 0usize;
    let mut take = |n: usize| -> Vec<bool> {
        let v = (0..n).map(|i| focus == Some(counter + i)).collect();
        counter += n;
        v
    };
    let mut col = Column::new().gap(GAP).align(Align::Stretch);
    let searching = !d.set_query.trim().is_empty();
    let mut body: Vec<Node> = Vec::new();
    let mut head_node_cur: Option<Node> = None;
    let flush = |col: Column, head: &mut Option<Node>, body: &mut Vec<Node>| -> Column {
        match head.take() {
            Some(hd) => {
                let b = if body.is_empty() {
                    None
                } else {
                    let mut c = Column::new().gap(theme::SPACE_SM).align(Align::Start);
                    for n in body.drain(..) {
                        c = c.child(n);
                    }
                    Some(Frame::new(c).size(bw, 0).into())
                };
                col.child(group(inner, hd, b))
            }
            None => col,
        }
    };
    for l in &all {
        match l {
            Line::Head(s) => {
                col = flush(col, &mut head_node_cur, &mut body);
                let f = take(1)[0];
                head_node_cur = Some(head_node(app, *s, inner, f));
            }
            Line::Row(r) => {
                let n = row_node(app, r, bw, &mut take);
                body.push(n);
            }
        }
    }
    if searching {
        // One group of matches, with no section header.
        let mut c = Column::new().gap(theme::SPACE_SM).align(Align::Start);
        if body.is_empty() {
            c = c.child(
                Frame::new(label_text("No matching setting", tk.on_surface_variant))
                    .insets(Insets::xh(theme::SPACE_SM, 0))
                    .size(bw, ROW_H),
            );
        }
        for n in body.drain(..) {
            c = c.child(n);
        }
        col = col.child(
            Frame::new(c)
                .insets(Insets {
                    l: BODY_PAD,
                    r: BODY_PAD,
                    t: 10,
                    b: 10,
                })
                .size(inner, 0)
                .radius(theme::SHAPE_LG)
                .bg(tk.surface_container_high),
        );
    } else {
        col = flush(col, &mut head_node_cur, &mut body);
    }
    let sections: Node = col.into();
    let sections_h = sections.measure(&ctx).h;
    d.set_rows.set(counter);

    let scroll_max = sections_h.saturating_sub(viewport.h);
    let mut scroll = d.fixed_scroll.get().min(scroll_max);
    let scrolled = scroll_max > 0;
    let sections_y = if scrolled { 0 } else { viewport_top };
    let mut section_items = scene::layout(
        &sections,
        Rect::new(PAD, sections_y, inner, sections_h),
        &app.fonts,
    );
    // Bring a key-focused row into view.
    if d.set_follow.replace(false) && scrolled {
        if let Some(slot) = focus.and_then(|f| slots(app).get(f).copied()) {
            let want = Target::Set(slot.ctl);
            let r = hits_for(&section_items, false, 0, 0, viewport)
                .into_iter()
                .find(|hit| hit.target == want)
                .map(|hit| hit.rect);
            if let Some(r) = r {
                if r.y < scroll + 8 {
                    scroll = r.y.saturating_sub(8);
                } else if r.bottom() + 8 > scroll + viewport.h {
                    scroll = r.bottom() + 8 - viewport.h;
                }
                scroll = scroll.min(scroll_max);
            }
        }
    }
    d.fixed_scroll.set(scroll);
    d.fixed_scroll_max.set(scroll_max);

    let (tl, bl) = match edge {
        Edge::Top => (0.0, theme::SHAPE_LG),
        Edge::Bottom => (theme::SHAPE_LG, 0.0),
    };
    let card: Node = Frame::new(Node::Spacer)
        .size(w, h)
        .corners(Corners {
            tl,
            bl,
            tr: 0.0,
            br: 0.0,
        })
        .bg(config::alpha(
            tk.surface_container_base(),
            settings::opacity().clamp(0.0, 1.0),
        ))
        .tag(Target::PanelBody)
        .into();
    let mut items = scene::layout(&card, Rect::new(0, 0, w, h), &app.fonts);
    items.append(&mut section_items);
    let fixed_end = items.len();
    items.extend(scene::layout(
        &head,
        Rect::new(PAD, PAD, inner, head_h),
        &app.fonts,
    ));
    items.extend(scene::layout(
        &search,
        Rect::new(PAD, PAD + head_h + GAP, inner, SEARCH_H),
        &app.fonts,
    ));
    items.extend(scene::layout(
        &foot,
        Rect::new(PAD, foot_top, inner, foot_h),
        &app.fonts,
    ));

    let t = app.panel_t.value().clamp(0.0, 1.0);
    let x_off = ((1.0 - t) * w as f32).round() as u32;
    if x_off > 0 {
        scene::translate_items(&mut items, x_off, 0);
    }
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

// --------------------------------------------------------------- actions --

fn power_now(app: &AppState) -> String {
    app.model.dashboard.set_power.clone()
}

impl AppState {
    /// Whether the sidebar is open in its settings mode.
    pub fn settings_side_open(&self) -> bool {
        self.model.panel == Some(Panel::Dashboard)
            && self.model.dashboard.mode == DashMode::Settings
    }

    /// The gear / `pilo toggle settings`: open the settings sidebar, switch
    /// the dashboard to it, or close it when it already shows.
    pub fn toggle_settings_side(&mut self, out_idx: usize) {
        let open = self.model.panel == Some(Panel::Dashboard) && !self.panel_closing;
        if open && self.model.dashboard.mode == DashMode::Settings {
            self.close_panel();
            return;
        }
        if open {
            self.switch_dash_mode(DashMode::Settings);
            return;
        }
        self.model.dashboard.want_settings = true;
        self.toggle_panel(Panel::Dashboard, out_idx, None);
    }

    /// Show another face of the already open sidebar.
    pub fn switch_dash_mode(&mut self, mode: DashMode) {
        let d = &mut self.model.dashboard;
        d.mode = mode;
        d.fixed_scroll.set(0);
        d.set_search_focus = false;
        d.set_focus = None;
        d.slider_focus = None;
        if mode == DashMode::Settings {
            crate::services::power_profile_refresh(&self.services, None);
        }
        self.dirty_all();
    }

    /// Reset the settings face's transient state (on open).
    pub fn reset_settings_side(&mut self) {
        let d = &mut self.model.dashboard;
        d.set_query.clear();
        d.set_search_focus = false;
        d.set_focus = None;
        d.set_confirm_reset = false;
        d.set_notice.clear();
        d.set_lay_add = None;
        d.set_lay_move = None;
        crate::services::power_profile_refresh(&self.services, None);
    }

    fn after_setting(&mut self, old_edge: Edge) {
        if let Some(qh) = self.qh.clone() {
            self.on_settings_changed(settings::edge() != old_edge, &qh);
        }
        self.dirty_all();
    }

    fn apply_choice(&mut self, g: ChipGroup, i: usize) {
        let old_edge = settings::edge();
        match g {
            ChipGroup::Chrome => settings::update(|s| s.chrome = CHROME[i.min(2)].into()),
            ChipGroup::Shape => settings::update(|s| s.shape = SHAPE[i.min(2)].into()),
            ChipGroup::Edge => settings::update(|s| s.edge = EDGE[i.min(1)].into()),
            ChipGroup::Motion => settings::update(|s| s.motion = MOTION[i.min(2)].into()),
            ChipGroup::Theme => {
                if let Some(t) = config::THEMES.get(i) {
                    settings::update(|s| s.theme = t.id.into());
                }
            }
            ChipGroup::ClockShow => {
                settings::update(|s| s.clock_show = CLOCK_SHOW[i.min(3)].into())
            }
            ChipGroup::WeekStart => settings::update(|s| s.week_starts_monday = i == 0),
            ChipGroup::LauncherSort => {
                settings::update(|s| s.launcher_sort = SORT[i.min(2)].into());
                self.refresh_launcher_results();
            }
            ChipGroup::Power => {
                crate::services::power_profile_refresh(&self.services, Some(POWER[i.min(2)]));
                return;
            }
        }
        self.after_setting(old_edge);
    }

    /// A slider pill dragged or nudged to `t` (0..1). Persisted on release.
    pub fn set_slider(&mut self, key: SliderKey, t: f32) {
        let t = t.clamp(0.0, 1.0);
        settings::set(|s| match key {
            SliderKey::Opacity => s.opacity = 0.3 + 0.7 * t,
            SliderKey::Rounding => s.rounding = (t * 24.0).round(),
            SliderKey::AutoHideDelay => s.auto_hide_delay_ms = 100 + (t * 1900.0).round() as u64,
        });
        self.dirty_all();
    }

    fn slider_t(key: SliderKey) -> f32 {
        slider_text(key).1
    }

    fn open_arrange(&mut self) {
        // `pilo toggle arrange` is the full-screen arrange overlay; until it
        // exists the full editor's Displays page is the way in.
        let r = crate::app::control::handle(self, "toggle arrange");
        if r.starts_with("error") {
            self.close_panel();
            self.open_settings_page(7);
        } else if self.model.panel == Some(Panel::Dashboard) {
            self.close_panel();
        }
    }

    /// A layout edit: applied live like the window's Layout page (the bar
    /// reads `settings::layout` every frame).
    fn layout_edit(&mut self, f: impl FnOnce()) {
        f();
        let old_edge = settings::edge();
        self.after_setting(old_edge);
    }

    /// The keyboard focus follows a moved row: onto the same arrow of the
    /// widget in its new place, or the opposite one when that end of the list
    /// has no such arrow (so pressing up repeatedly moves the same widget).
    fn follow_moved(&mut self, same: Ctl, other: Ctl) {
        if self.model.dashboard.set_focus.is_none() {
            return;
        }
        let all = slots(self);
        let pos = all
            .iter()
            .position(|s| s.ctl == same)
            .or_else(|| all.iter().position(|s| s.ctl == other));
        if let Some(i) = pos {
            self.model.dashboard.set_focus = Some(i);
            self.model.dashboard.set_follow.set(true);
        }
    }

    /// Dragging a Layout row: it follows the pointer by whole rows, the
    /// list reordering live; `dy` is the pointer travel since the press.
    pub fn layout_drag_to(&mut self, s: Section, w: Widget, orig: usize, dy: f32) {
        let stride = (LAYOUT_ROW_H + theme::SPACE_SM) as f32;
        let len = settings::layout(s).len();
        if len == 0 {
            return;
        }
        let target = (orig as i32 + (dy / stride).round() as i32).clamp(0, len as i32 - 1) as usize;
        let cur = settings::layout(s).iter().position(|x| *x == w);
        if cur.is_some() && cur != Some(target) {
            settings::move_widget_to(s, w, target);
            self.after_setting(settings::edge());
        }
    }

    /// A click on a settings-sidebar control.
    pub fn set_click(&mut self, ctl: Ctl) {
        let notice = |app: &mut AppState, s: String| {
            if !s.is_empty() {
                app.model.dashboard.set_notice = s;
            }
            app.dirty_all();
        };
        match ctl {
            Ctl::Section(i) => {
                let d = &mut self.model.dashboard;
                d.set_open = if d.set_open == Some(i) { None } else { Some(i) };
                d.set_notice.clear();
                d.set_confirm_reset = false;
                if i == 6 {
                    crate::services::power_profile_refresh(&self.services, None);
                }
                self.dirty_all();
            }
            Ctl::Toggle(k) => {
                let old_edge = settings::edge();
                settings::update(|s| match k {
                    ToggleKey::AttachEdges => s.attach_edges = !s.attach_edges,
                    ToggleKey::AutoHide => s.auto_hide = !s.auto_hide,
                    ToggleKey::OverWindows => s.over_windows = !s.over_windows,
                    ToggleKey::Clock24 => s.clock_24h = !s.clock_24h,
                    ToggleKey::ShortDay => s.clock_short_day = !s.clock_short_day,
                    ToggleKey::WeekNumbers => s.week_numbers = !s.week_numbers,
                    ToggleKey::Holidays => s.calendar_holidays = !s.calendar_holidays,
                    ToggleKey::HolidayFooter => s.holiday_footer = !s.holiday_footer,
                    ToggleKey::FileSearch => s.file_search = !s.file_search,
                });
                self.after_setting(old_edge);
            }
            Ctl::Slider(_) => {}
            Ctl::Chip(g, i) => self.apply_choice(g, i),
            Ctl::Display(op, i) => {
                let s = match op {
                    DispOp::Toggle => crate::arrange::display_toggle_op(self, i),
                    DispOp::Resolution => crate::arrange::display_resolution_op(self, i),
                    DispOp::Scale => crate::arrange::display_scale_op(self, i),
                    DispOp::Reset => crate::arrange::display_reset_op(self, i),
                };
                notice(self, s);
            }
            Ctl::Identify => {
                self.identify_displays();
                notice(self, "Display numbers are on screen for 5 seconds.".into());
            }
            Ctl::Arrange => self.open_arrange(),
            Ctl::OpenFile => {
                let _ = Command::new("xdg-open").arg(settings::path()).spawn();
            }
            Ctl::OpenFolder => {
                if let Some(dir) = settings::path().parent() {
                    let _ = Command::new("xdg-open").arg(dir).spawn();
                }
            }
            Ctl::Backup => {
                let s = if settings::backup() {
                    "Backup written next to settings.json."
                } else {
                    "Backup failed."
                };
                notice(self, s.into());
            }
            Ctl::Restore => {
                let old_edge = settings::edge();
                let s = if settings::restore() {
                    "Settings restored from backup."
                } else {
                    "No readable backup found."
                };
                self.after_setting(old_edge);
                notice(self, s.into());
            }
            Ctl::ResetAsk => {
                self.model.dashboard.set_confirm_reset = true;
                self.dirty_all();
            }
            Ctl::ResetNo => {
                self.model.dashboard.set_confirm_reset = false;
                self.dirty_all();
            }
            Ctl::ResetYes => {
                let old_edge = settings::edge();
                settings::reset();
                self.model.dashboard.set_confirm_reset = false;
                self.after_setting(old_edge);
                notice(self, "Every setting was reset.".into());
            }
            Ctl::Search => {
                self.model.dashboard.set_search_focus = true;
                self.model.dashboard.set_focus = None;
                self.dirty_all();
            }
            Ctl::SearchClear => {
                self.model.dashboard.set_query.clear();
                self.model.dashboard.set_search_focus = true;
                self.model.dashboard.fixed_scroll.set(0);
                self.dirty_all();
            }
            Ctl::AllSettings => {
                self.close_panel();
                self.open_settings();
            }
            Ctl::LayoutSec(s) => {
                let i = Section::ALL.iter().position(|x| *x == s).unwrap_or(0);
                let d = &mut self.model.dashboard;
                d.set_lay_open ^= 1 << i;
                d.set_lay_add = None;
                d.set_lay_move = None;
                self.dirty_all();
            }
            Ctl::LayoutUp(s, w) => {
                self.layout_edit(|| settings::move_widget(s, w, -1));
                self.follow_moved(Ctl::LayoutUp(s, w), Ctl::LayoutDown(s, w));
            }
            Ctl::LayoutDown(s, w) => {
                self.layout_edit(|| settings::move_widget(s, w, 1));
                self.follow_moved(Ctl::LayoutDown(s, w), Ctl::LayoutUp(s, w));
            }
            Ctl::LayoutRemove(s, w) => {
                self.model.dashboard.set_lay_move = None;
                self.layout_edit(|| settings::remove_widget(s, w));
            }
            Ctl::LayoutMoveMenu(s, w) => {
                let d = &mut self.model.dashboard;
                d.set_lay_move = if d.set_lay_move == Some((s, w)) { None } else { Some((s, w)) };
                d.set_lay_add = None;
                self.dirty_all();
            }
            Ctl::LayoutMoveTo(s, w, t) => {
                self.model.dashboard.set_lay_move = None;
                // Show it where it landed.
                if let Some(i) = Section::ALL.iter().position(|x| *x == t) {
                    self.model.dashboard.set_lay_open |= 1 << i;
                }
                self.layout_edit(|| settings::move_widget_across(s, t, w));
            }
            Ctl::LayoutAddMenu(s) => {
                let d = &mut self.model.dashboard;
                d.set_lay_add = if d.set_lay_add == Some(s) { None } else { Some(s) };
                d.set_lay_move = None;
                self.dirty_all();
            }
            Ctl::LayoutAdd(s, w) => {
                self.model.dashboard.set_lay_add = None;
                self.layout_edit(|| settings::add_widget(s, w));
            }
            Ctl::LayoutDrag(..) => {}
            Ctl::EditorPage(p) => {
                self.close_panel();
                self.open_settings_page(p);
            }
        }
    }

    /// Escape in the settings face: leave search, then the focus ring.
    /// Returns whether it consumed the key (otherwise the panel closes).
    pub fn settings_escape(&mut self) -> bool {
        let d = &mut self.model.dashboard;
        if d.set_search_focus {
            d.set_search_focus = false;
            self.dirty_all();
            return true;
        }
        if d.set_focus.is_some() {
            d.set_focus = None;
            self.dirty_all();
            return true;
        }
        false
    }

    fn move_focus(&mut self, forward: bool) {
        let n = self.model.dashboard.set_rows.get();
        if n == 0 {
            return;
        }
        let d = &mut self.model.dashboard;
        d.set_focus = match (d.set_focus, forward) {
            (None, true) => Some(0),
            (None, false) => Some(n - 1),
            (Some(i), true) => (i + 1 < n).then_some(i + 1),
            (Some(0), false) => None,
            (Some(i), false) => Some(i - 1),
        };
        d.set_follow.set(true);
        self.dirty_all();
    }

    /// Keys of the settings face.
    pub fn settings_key(&mut self, key: Key) {
        if self.model.dashboard.set_search_focus {
            match key {
                Key::Enter | Key::Down | Key::Tab => {
                    self.model.dashboard.set_search_focus = false;
                    self.model.dashboard.set_focus = None;
                    self.move_focus(true);
                }
                k => {
                    if Self::edit_text(&mut self.model.dashboard.set_query, k) {
                        self.model.dashboard.fixed_scroll.set(0);
                        self.model.dashboard.set_focus = None;
                        self.dirty_all();
                    }
                }
            }
            return;
        }
        let slot = self
            .model
            .dashboard
            .set_focus
            .and_then(|f| slots(self).get(f).copied());
        match key {
            Key::Tab | Key::Down => self.move_focus(true),
            Key::BackTab | Key::Up => self.move_focus(false),
            Key::Left | Key::Right | Key::PageUp | Key::PageDown => {
                let dir = if matches!(key, Key::Right | Key::PageUp) {
                    1
                } else {
                    -1
                };
                let big = matches!(key, Key::PageUp | Key::PageDown) || self.keyboard.shift();
                match slot.map(|s| s.kind) {
                    Some(SlotKind::Slide(k)) => {
                        let step = if big { 0.10 } else { 0.04 };
                        self.set_slider(k, Self::slider_t(k) + dir as f32 * step);
                        settings::save_now();
                    }
                    Some(SlotKind::Step(g)) => {
                        let (opts, cur) = choice(g, &power_now(self));
                        let n = opts.len() as i32;
                        let cur = cur.unwrap_or(0) as i32;
                        let next = (cur + dir).clamp(0, n - 1) as usize;
                        if next as i32 != cur {
                            self.apply_choice(g, next);
                        }
                    }
                    _ => {}
                }
            }
            Key::Home | Key::End => match slot.map(|s| s.kind) {
                Some(SlotKind::Slide(k)) => {
                    self.set_slider(k, if key == Key::End { 1.0 } else { 0.0 });
                    settings::save_now();
                }
                _ => {
                    let n = self.model.dashboard.set_rows.get();
                    if n > 0 {
                        self.model.dashboard.set_focus =
                            Some(if key == Key::End { n - 1 } else { 0 });
                        self.model.dashboard.set_follow.set(true);
                        self.dirty_all();
                    }
                }
            },
            Key::Enter => {
                if let Some(s) = slot {
                    if s.kind == SlotKind::Press {
                        self.set_click(s.ctl);
                    }
                }
            }
            Key::Text(t) => {
                if t == " " {
                    if let Some(s) = slot {
                        if s.kind == SlotKind::Press {
                            self.set_click(s.ctl);
                        }
                    }
                } else if !t.chars().any(|c| c.is_control()) {
                    // Typing anywhere starts a search.
                    self.model.dashboard.set_search_focus = true;
                    self.model.dashboard.set_focus = None;
                    self.model.dashboard.set_query.push_str(&t);
                    self.model.dashboard.fixed_scroll.set(0);
                    self.dirty_all();
                }
            }
            _ => {}
        }
    }

    /// Drag or click on a settings slider track at pointer `x`.
    pub fn set_slider_at(&mut self, key: SliderKey, rect: Rect, x: f32) {
        let t = (x - rect.x as f32) / rect.w.max(1) as f32;
        self.set_slider(key, t);
    }
}
