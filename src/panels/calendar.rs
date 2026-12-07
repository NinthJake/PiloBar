//! Calendar panel: month grid with week numbers and today highlight.

use crate::app::AppState;
use crate::config::{self, glyph};
use crate::holidays;
use crate::model::{days_in_month, today_ymd, weekday, Target};
use crate::panels::icon_button;
use crate::settings;
use crate::ui::render::font::Family;
use crate::ui::scene::{Align, Column, Frame, HAlign, Node, Place, RectNode, Row, Stack, TextNode};
use crate::ui::theme::{self, Layer};

fn month_name(m: u32) -> &'static str {
    const N: [&str; 12] = [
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
    N[(m as usize).min(11)]
}

fn text_button(label: &str, target: Target, app: &AppState) -> Node {
    let t = theme::t();
    let w = app
        .fonts
        .measure(Family::Sans, label, theme::TYPE_BODY_MEDIUM, 0.0)
        + 16;
    let hov = app.input.hover.as_ref() == Some(&target);
    let mut stack = Stack::new().child(RectNode::new().size(w, 24).tag(target));
    if hov {
        stack = stack.child(
            RectNode::new()
                .size(w, 24)
                .radius(theme::SHAPE_FULL)
                .bg(config::alpha(t.primary, Layer::Hover.alpha())),
        );
    }
    stack
        .child(
            TextNode::new(label)
                .size(theme::TYPE_BODY_MEDIUM)
                .family(Family::Sans)
                .color(t.primary),
        )
        .into()
}

pub fn build(app: &AppState, inner: u32) -> Node {
    let t = theme::t();
    let (ty, tm, td) = today_ymd();
    let (y, m) = (app.model.cal_year, app.model.cal_month.min(11));
    let today = (ty, tm, td) == (y, m, td);

    let header_row = Row::new()
        .gap(6)
        .child(icon_button(glyph::LEFT, Target::CalPrev, false, app))
        .child(
            TextNode::new(format!("{} {}", month_name(m), y))
                .size(theme::TYPE_TITLE_LARGE)
                .family(Family::Sans)
                .tracking(theme::TRACK_TITLE)
                .color(t.on_surface),
        )
        .spacer()
        .child(text_button("Today", Target::CalToday, app))
        .child(icon_button(glyph::RIGHT, Target::CalNext, false, app));

    let week_numbers = settings::week_numbers();
    let monday = settings::week_starts_monday();
    let cols = if week_numbers { 8 } else { 7 };
    let cell_w = inner / cols as u32;

    let mut wd_names: Vec<&str> = if monday {
        vec!["Mo", "Tu", "We", "Th", "Fr", "Sa", "Su"]
    } else {
        vec!["Su", "Mo", "Tu", "We", "Th", "Fr", "Sa"]
    };
    let mut wd_row = Row::new().gap(0);
    if week_numbers {
        wd_row = wd_row.child(
            TextNode::new("Wk")
                .size(theme::TYPE_LABEL_SMALL)
                .family(Family::Mono)
                .color(t.on_surface_variant)
                .width(cell_w)
                .halign(HAlign::Center),
        );
    }
    for d in wd_names.drain(..) {
        wd_row = wd_row.child(
            TextNode::new(d)
                .size(theme::TYPE_LABEL_SMALL)
                .family(Family::Mono)
                .tracking(theme::TRACK_LABEL)
                .color(t.on_surface_variant)
                .width(cell_w)
                .halign(HAlign::Center),
        );
    }

    let first_wd = weekday(y, m + 1, 1);
    let offset = if monday { (first_wd + 6) % 7 } else { first_wd } as u32;
    let dim = days_in_month(y, m);
    let prev_dim = if m == 0 { 31 } else { days_in_month(y, m - 1) };
    let total = offset + dim;
    let weeks = ((total + 6) / 7).max(5);
    let mut grid = Column::new().gap(2);

    for w in 0..weeks {
        let mut r = Row::new().gap(0);
        if week_numbers {
            let week_no = iso_week_of_cell(y, m, 1 - offset as i32 + (w * 7) as i32);
            r = r.child(
                TextNode::new(week_no.to_string())
                    .size(theme::TYPE_LABEL_SMALL)
                    .family(Family::Mono)
                    .color(t.on_surface_variant)
                    .width(cell_w)
                    .halign(HAlign::Center),
            );
        }
        for c in 0..7u32 {
            let idx = w * 7 + c;
            let day = idx as i32 - offset as i32 + 1;
            let (cy, cm, cd) = cell_date(y, m, day);
            let (shown, dimmed, is_today) = if day < 1 {
                (prev_dim as i32 + day, true, false)
            } else if day > dim as i32 {
                (day - dim as i32, true, false)
            } else {
                (day, false, today && day == td as i32)
            };
            let holiday = if settings::calendar_holidays() {
                holidays::name_for(cy, cm, cd)
            } else {
                None
            };
            let code = date_code(cy, cm, cd);
            let target = Target::CalDay(code);
            let hov = app.input.hover.as_ref() == Some(&target);
            let color = if dimmed {
                t.on_surface_variant
            } else {
                t.on_surface
            };
            let inner_w = cell_w.saturating_sub(2);
            let mut cell = Stack::new().child(
                RectNode::new()
                    .size(inner_w, 24)
                    .tag(target)
                    .radius(theme::SHAPE_FULL),
            );
            if hov {
                // The only "selected" day pilo has is the one under the
                // pointer (a day click is a no-op): the M3 hover state layer.
                cell = cell.child(
                    RectNode::new()
                        .size(inner_w, 24)
                        .radius(theme::SHAPE_FULL)
                        .bg(theme::state(
                            t.on_surface,
                            Layer::Hover,
                            t.surface_container_low,
                        )),
                );
            }
            if is_today {
                // Today is marked with M3's date-picker ring.
                cell = cell.child(
                    RectNode::new()
                        .size(inner_w, 24)
                        .radius(theme::SHAPE_FULL)
                        .border(1.0, t.outline),
                );
            }
            cell = cell.child(
                TextNode::new(shown.to_string())
                    .size(config::FONT_CAPTION)
                    .family(Family::Mono)
                    .color(color),
            );
            if holiday.is_some() {
                cell = cell.child(
                    Frame::new(
                        Place::new(
                            RectNode::new()
                                .size(4, 4)
                                .radius(theme::SHAPE_FULL)
                                .bg(t.tertiary),
                        )
                        .at((inner_w / 2) as i32 - 2, 20),
                    )
                    .size(inner_w, 24),
                );
            }
            r = r.child(cell);
        }
        grid = grid.child(r);
    }

    let footer_text = if settings::holiday_footer() {
        match app.input.hover.as_ref() {
            Some(Target::CalDay(code)) => {
                let (hy, hm, hd) = decode_date(*code);
                if settings::calendar_holidays() {
                    holidays::name_for(hy, hm, hd).unwrap_or("").to_string()
                } else {
                    String::new()
                }
            }
            _ => {
                if settings::calendar_holidays() {
                    holidays::name_for(ty, tm, td)
                        .map(str::to_string)
                        .unwrap_or_else(|| "Scroll or use the arrows to change month".into())
                } else {
                    "Scroll or use the arrows to change month".into()
                }
            }
        }
    } else {
        String::new()
    };
    let footer = TextNode::new(footer_text)
        .size(theme::TYPE_BODY_SMALL)
        .family(Family::Sans)
        .tracking(theme::TRACK_BODY)
        .color(t.on_surface_variant);

    let date_of = |y: i32, _: u32, d: u32| (y, d);
    let _ = date_of;

    let mut col = Column::new()
        .gap(8)
        .align(Align::Stretch)
        .child(header_row)
        .child(wd_row)
        .child(grid);
    if settings::holiday_footer() {
        col = col.child(footer);
    }
    col.into()
}

/// Normalize a cell (which may be in the previous/next month) to a date.
fn cell_date(y: i32, m: u32, day: i32) -> (i32, u32, u32) {
    let (mut yy, mut mm, mut dd) = (y, m, day);
    while dd < 1 {
        if mm == 0 {
            mm = 11;
            yy -= 1;
        } else {
            mm -= 1;
        }
        dd += days_in_month(yy, mm) as i32;
    }
    while dd > days_in_month(yy, mm) as i32 {
        dd -= days_in_month(yy, mm) as i32;
        mm += 1;
        if mm > 11 {
            mm = 0;
            yy += 1;
        }
    }
    (yy, mm, dd as u32)
}

fn date_code(y: i32, m0: u32, d: u32) -> i64 {
    y as i64 * 10_000 + (m0 as i64 + 1) * 100 + d as i64
}

fn decode_date(code: i64) -> (i32, u32, u32) {
    let y = (code / 10_000) as i32;
    let m0 = ((code / 100) % 100).clamp(1, 12) as u32 - 1;
    let d = (code % 100).clamp(1, 31) as u32;
    (y, m0, d)
}

/// ISO week number (weeks start Monday; week 1 contains Jan 4).
fn iso_week(y: i32, m: u32, d: u32) -> u32 {
    let ordinal = day_of_year(y, m, d);
    let wd = weekday(y, m + 1, d); // 0 = Sunday
    let iso_wd = if wd == 0 { 7 } else { wd };
    let week = (ordinal as i32 - iso_wd as i32 + 10) / 7;
    if week < 1 {
        iso_week(y - 1, 11, 31)
    } else if week > 52 {
        let jan1 = weekday(y + 1, 1, 1);
        let leap = (y % 4 == 0 && y % 100 != 0) || y % 400 == 0;
        if week == 53 && (jan1 == 4 || (leap && jan1 == 3)) {
            53
        } else {
            1
        }
    } else {
        week as u32
    }
}

/// A grid cell can fall in the previous or next month; normalize it first.
fn iso_week_of_cell(y: i32, m: u32, day: i32) -> u32 {
    let (mut yy, mut mm, mut dd) = (y, m, day);
    while dd < 1 {
        if mm == 0 {
            mm = 11;
            yy -= 1;
        } else {
            mm -= 1;
        }
        dd += days_in_month(yy, mm) as i32;
    }
    while dd > days_in_month(yy, mm) as i32 {
        dd -= days_in_month(yy, mm) as i32;
        mm += 1;
        if mm > 11 {
            mm = 0;
            yy += 1;
        }
    }
    iso_week(yy, mm, dd as u32)
}

fn day_of_year(y: i32, m: u32, d: u32) -> u32 {
    let mut n = d;
    for mm in 0..m {
        n += days_in_month(y, mm);
    }
    n
}
