//! DDC/CI brightness for the dashboard: the pure parts (reading `ddcutil`
//! output, mapping VCP values to a percentage) live here so they can be tested
//! without a monitor. The worker runs the slow commands off the frame loop.

use std::collections::BTreeMap;

/// What the dashboard shows for the monitor the sidebar is on.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BrightnessState {
    /// A read has finished (an answer, not "still reading").
    pub ready: bool,
    /// The display answered and supports VCP 0x10.
    pub available: bool,
    /// `ddcutil` display number (what `-d` takes), 0 when unknown.
    pub display: u32,
    /// DRM connector the state belongs to ("DP-1").
    pub connector: String,
    /// 0..=100, the slider position.
    pub percent: u32,
    pub raw: u32,
    pub max: u32,
    /// Short row hint when unavailable.
    pub hint: String,
    /// What earlier reads learned: whether each connector has a brightness to
    /// set. It says whether the row is there while the next read runs.
    pub known: BTreeMap<String, bool>,
}

impl BrightnessState {
    /// Begin a read for `connector`: keep the old value visible but mark the
    /// row as not ready, so the slider shows "reading…" instead of a stale
    /// percentage from another monitor.
    pub fn reading(&mut self, connector: &str) {
        if self.connector != connector {
            self.percent = 0;
            self.raw = 0;
            self.max = 0;
        }
        self.connector = connector.to_string();
        self.ready = false;
        self.available = false;
        self.hint = "reading brightness…".into();
    }

    /// Whether the control center gives this monitor a brightness row: the
    /// answer when there is one, the last answer while reading again, and yes
    /// for a monitor never asked about.
    pub fn shown(&self) -> bool {
        if self.ready {
            self.available
        } else {
            self.known.get(&self.connector) != Some(&false)
        }
    }

    /// Take over what `old` knew and add this finished read: `detect` lists
    /// every monitor at once, so each of `outputs` is learned before its first
    /// read. A listed monitor that once failed to answer stays unlearnt until
    /// read again.
    pub fn learn(&mut self, old: &BrightnessState, detect: Option<&str>, outputs: &[String]) {
        self.known = old.known.clone();
        // A failed detect says nothing about any monitor.
        let Some(detect) = detect else { return };
        for name in outputs {
            match parse_detect(detect, name) {
                None => {
                    self.known.insert(name.clone(), false);
                }
                Some(_) => {
                    self.known.entry(name.clone()).or_insert(true);
                }
            }
        }
        self.known.insert(self.connector.clone(), self.available);
    }
}

/// Find the `ddcutil` display number whose DRM connector is `connector`.
/// `ddcutil detect` prints blocks like:
///
/// ```text
/// Display 2
///    I2C bus:  /dev/i2c-5
///    DRM_connector:           card0-DP-1
/// ```
pub fn parse_detect(text: &str, connector: &str) -> Option<u32> {
    if connector.is_empty() {
        return None;
    }
    let mut display: Option<u32> = None;
    for line in text.lines() {
        let t = line.trim();
        if let Some(rest) = t.strip_prefix("Display ") {
            display = rest
                .split_whitespace()
                .next()
                .and_then(|n| n.parse::<u32>().ok());
        }
        let key = t
            .strip_prefix("DRM_connector:")
            .or_else(|| t.strip_prefix("DRM connector:"));
        if let Some(rest) = key {
            let found = rest.trim();
            let matches = found == connector
                || found.ends_with(&format!("-{connector}"))
                || found.ends_with(&format!("/{connector}"));
            if matches {
                return display;
            }
        }
    }
    None
}

/// Read current and maximum from `ddcutil getvcp 10 --brief`
/// ("VCP 10 C 30 100"). Also accepts the verbose form; the last two numbers
/// are the current and maximum values in both.
pub fn parse_vcp(text: &str) -> Option<(u32, u32)> {
    let nums: Vec<u32> = text
        .split_whitespace()
        .filter_map(|w| {
            let n = w.trim_matches(|c: char| !c.is_ascii_digit());
            n.parse::<u32>().ok()
        })
        .collect();
    let current = *nums.get(nums.len().checked_sub(2)?)?;
    let max = *nums.last()?;
    if max == 0 || current > max {
        return None;
    }
    Some((current, max))
}

/// VCP value -> 0..=100. `max` 0 is treated as 100.
pub fn percent_from_raw(raw: u32, max: u32) -> u32 {
    let max = if max == 0 { 100 } else { max };
    ((raw as f32 / max as f32) * 100.0)
        .round()
        .clamp(0.0, 100.0) as u32
}

/// 0..=100 -> VCP value, rounded to the display's range.
pub fn raw_from_percent(percent: u32, max: u32) -> u32 {
    let max = if max == 0 { 100 } else { max };
    let p = percent.min(100) as f32 / 100.0;
    (p * max as f32).round().clamp(0.0, max as f32) as u32
}

#[cfg(test)]
mod tests {
    use super::*;

    const DETECT: &str = "\
Display 1
   I2C bus:  /dev/i2c-4
   DRM_connector:           card0-DP-1
   EDID synopsis:
      Mfg id:               MSI - Microstep

Display 2
   I2C bus:  /dev/i2c-5
   DRM_connector:           card0-HDMI-A-1
   VCP version:         2.1
";

    #[test]
    fn a_connector_maps_to_its_display_number() {
        assert_eq!(parse_detect(DETECT, "DP-1"), Some(1));
        assert_eq!(parse_detect(DETECT, "HDMI-A-1"), Some(2));
        assert_eq!(parse_detect(DETECT, "DP-2"), None);
        assert_eq!(parse_detect(DETECT, ""), None);
    }

    #[test]
    fn a_connector_name_only_matches_a_whole_segment() {
        // "DP-1" must not match "card0-HDMI-A-11".
        let text = "Display 3\n   DRM_connector: card0-HDMI-A-11\n";
        assert_eq!(parse_detect(text, "HDMI-A-1"), None);
        assert_eq!(parse_detect(text, "HDMI-A-11"), Some(3));
    }

    #[test]
    fn vcp_brief_and_verbose_forms_parse() {
        assert_eq!(parse_vcp("VCP 10 C 30 100\n"), Some((30, 100)));
        assert_eq!(
            parse_vcp("VCP code 0x10 (Brightness): current value = 30, max value = 100"),
            Some((30, 100))
        );
        assert_eq!(parse_vcp("VCP 10 CN 0 80"), Some((0, 80)));
        assert_eq!(parse_vcp("garbage"), None);
        assert_eq!(parse_vcp("VCP 10 C 120 100"), None);
    }

    #[test]
    fn percent_and_raw_round_trip() {
        assert_eq!(percent_from_raw(30, 100), 30);
        assert_eq!(percent_from_raw(0, 0), 0);
        assert_eq!(percent_from_raw(128, 255), 50);
        assert_eq!(raw_from_percent(50, 255), 128);
        assert_eq!(raw_from_percent(100, 80), 80);
        assert_eq!(raw_from_percent(0, 80), 0);
        assert_eq!(raw_from_percent(100, 0), 100);
        for p in [0, 1, 17, 50, 73, 100] {
            let raw = raw_from_percent(p, 100);
            assert!((percent_from_raw(raw, 100) as i32 - p as i32).abs() <= 1);
        }
    }

    #[test]
    fn a_row_is_hidden_only_once_the_monitor_is_known_to_have_none() {
        let outputs = ["DP-1".to_string(), "DP-9".to_string()];
        let mut st = BrightnessState::default();
        assert!(st.shown(), "never asked: the row holds its place");
        st.reading("DP-1");
        assert!(st.shown(), "still reading");
        // One read's detect teaches every output.
        let mut next = BrightnessState {
            ready: true,
            available: true,
            connector: "DP-1".into(),
            ..Default::default()
        };
        next.learn(&st, Some(DETECT), &outputs);
        assert!(next.shown());
        next.reading("DP-9");
        assert!(!next.shown(), "known to have none while reading again");
        next.reading("DP-1");
        assert!(next.shown());
        // A monitor detect lists that does not answer is absent from then on.
        let mut dead = BrightnessState {
            ready: true,
            connector: "DP-1".into(),
            ..Default::default()
        };
        dead.learn(&next, Some(DETECT), &outputs);
        assert!(!dead.shown());
        dead.reading("DP-1");
        assert!(!dead.shown());
        // A failed detect leaves what is remembered alone.
        let mut failed = BrightnessState {
            ready: true,
            connector: "DP-1".into(),
            ..Default::default()
        };
        failed.learn(&st, None, &outputs);
        assert_eq!(failed.known, st.known);
        let mut after = BrightnessState {
            ready: true,
            connector: "DP-1".into(),
            ..Default::default()
        };
        after.learn(&next, None, &outputs);
        assert_eq!(after.known, next.known);
        after.reading("DP-1");
        assert!(after.shown(), "one failure does not hide a known row");
    }
}
