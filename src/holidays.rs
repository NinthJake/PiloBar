//! Swedish public holidays (and the de-facto eves the QML bar showed).
//!
//! Dates are pure arithmetic so tests need no TZ or locale. Months are
//! 0-based, matching the calendar model.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Holiday {
    pub month: u32,
    pub day: u32,
    pub name: &'static str,
}

/// Days since 1970-01-01 for a proleptic Gregorian date.
fn days_from_civil(y: i32, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (m as i32 + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d as i32 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era as i64 * 146097 + doe as i64 - 719468
}

fn civil_from_days(z: i64) -> (i32, u32, u32) {
    let z = z + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe as i32 + era as i32 * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// 0 = Sunday … 6 = Saturday.
fn weekday(y: i32, m: u32, d: u32) -> u32 {
    (days_from_civil(y, m, d) + 4).rem_euclid(7) as u32
}

fn add_days(y: i32, m: u32, d: u32, delta: i32) -> (i32, u32, u32) {
    civil_from_days(days_from_civil(y, m, d) + delta as i64)
}

/// First `want` weekday (0=Sun) on or after the given date.
fn weekday_on_or_after(y: i32, m: u32, d: u32, want: u32) -> (i32, u32, u32) {
    let wd = weekday(y, m, d);
    add_days(y, m, d, ((want + 7 - wd) % 7) as i32)
}

/// Anonymous Gregorian computus; returns (month 1-based, day).
fn easter(year: i32) -> (u32, u32) {
    let a = year % 19;
    let b = year / 100;
    let c = year % 100;
    let d = b / 4;
    let e = b % 4;
    let f = (b + 8) / 25;
    let g = (b - f + 1) / 3;
    let h = (19 * a + b - d - g + 15) % 30;
    let i = c / 4;
    let k = c % 4;
    let l = (32 + 2 * e + 2 * i - h - k) % 7;
    let m = (a + 11 * h + 22 * l) / 451;
    let month = ((h + l - 7 * m + 114) / 31) as u32;
    let day = (((h + l - 7 * m + 114) % 31) + 1) as u32;
    (month, day)
}

/// All Swedish dates Pilo marked, including the eves.
pub fn sweden(year: i32) -> Vec<Holiday> {
    let mut out = vec![
        Holiday {
            month: 0,
            day: 1,
            name: "Nyårsdagen",
        },
        Holiday {
            month: 0,
            day: 6,
            name: "Trettondedag jul",
        },
        Holiday {
            month: 4,
            day: 1,
            name: "Första maj",
        },
        Holiday {
            month: 5,
            day: 6,
            name: "Nationaldagen",
        },
        Holiday {
            month: 11,
            day: 24,
            name: "Julafton",
        },
        Holiday {
            month: 11,
            day: 25,
            name: "Juldagen",
        },
        Holiday {
            month: 11,
            day: 26,
            name: "Annandag jul",
        },
        Holiday {
            month: 11,
            day: 31,
            name: "Nyårsafton",
        },
    ];

    let (em, ed) = easter(year);
    let (_, lm, ld) = add_days(year, em, ed, -2); // Good Friday
    out.push(Holiday {
        month: lm - 1,
        day: ld,
        name: "Långfredagen",
    });
    out.push(Holiday {
        month: em - 1,
        day: ed,
        name: "Påskdagen",
    });
    let (_, am, ad) = add_days(year, em, ed, 1); // Easter Monday
    out.push(Holiday {
        month: am - 1,
        day: ad,
        name: "Annandag påsk",
    });
    let (_, km, kd) = add_days(year, em, ed, 39); // Ascension
    out.push(Holiday {
        month: km - 1,
        day: kd,
        name: "Kristi himmelsfärdsdag",
    });

    let (_, mm, md) = weekday_on_or_after(year, 6, 19, 5); // Friday Jun 19–25
    out.push(Holiday {
        month: mm - 1,
        day: md,
        name: "Midsommarafton",
    });
    let (_, sm, sd) = add_days(year, mm, md, 1);
    out.push(Holiday {
        month: sm - 1,
        day: sd,
        name: "Midsommardagen",
    });

    let (_, om, od) = weekday_on_or_after(year, 10, 31, 6); // Saturday Oct 31–Nov 6
    out.push(Holiday {
        month: om - 1,
        day: od,
        name: "Alla helgons dag",
    });

    out.sort_by_key(|h| (h.month, h.day));
    out
}

pub fn name_for(year: i32, month: u32, day: u32) -> Option<&'static str> {
    sweden(year)
        .into_iter()
        .find(|h| h.month == month && h.day == day)
        .map(|h| h.name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn easter_and_derived_dates_2026() {
        assert_eq!(easter(2026), (4, 5));
        assert_eq!(name_for(2026, 3, 3), Some("Långfredagen"));
        assert_eq!(name_for(2026, 3, 5), Some("Påskdagen"));
        assert_eq!(name_for(2026, 3, 6), Some("Annandag påsk"));
        assert_eq!(name_for(2026, 4, 14), Some("Kristi himmelsfärdsdag"));
    }

    #[test]
    fn midsummer_and_all_saints_2026() {
        assert_eq!(name_for(2026, 5, 19), Some("Midsommarafton"));
        assert_eq!(name_for(2026, 5, 20), Some("Midsommardagen"));
        assert_eq!(name_for(2026, 9, 31), Some("Alla helgons dag"));
    }

    #[test]
    fn fixed_dates_and_plain_days() {
        assert_eq!(name_for(2026, 0, 1), Some("Nyårsdagen"));
        assert_eq!(name_for(2026, 11, 25), Some("Juldagen"));
        assert_eq!(name_for(2026, 10, 29), None);
        assert_eq!(weekday(2026, 12, 25), 5); // Christmas Day 2026 is a Friday
    }
}
