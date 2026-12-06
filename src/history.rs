//! The dashboard's notification history: merging, the cap, relative times and
//! the small state file that keeps it across restarts.
//!
//! Pure functions here so the list rules are testable; the caller saves after
//! a change.

use std::path::PathBuf;

use crate::model::NotifHistory;

/// Keep the newest 100 notifications (the brief's cap).
pub const CAP: usize = 100;

/// Insert `entry` at the front, replacing an entry with the same notification
/// id (a daemon `replaces` update) instead of showing the same notification
/// twice. Returns true when the list changed.
pub fn push(history: &mut Vec<NotifHistory>, entry: NotifHistory) -> bool {
    if entry.id != 0 {
        if let Some(pos) = history.iter().position(|h| h.id == entry.id) {
            history.remove(pos);
        }
    }
    history.insert(0, entry);
    history.truncate(CAP);
    true
}

/// "now", "3m", "2h", "5d", "3w" for the history rows.
pub fn relative_time(now: u64, at: u64) -> String {
    let secs = now.saturating_sub(at);
    if secs < 45 {
        "now".into()
    } else if secs < 60 * 60 {
        format!("{}m", secs / 60)
    } else if secs < 24 * 60 * 60 {
        format!("{}h", secs / 60 / 60)
    } else if secs < 7 * 24 * 60 * 60 {
        format!("{}d", secs / 60 / 60 / 24)
    } else {
        format!("{}w", secs / 60 / 60 / 24 / 7)
    }
}

pub fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn state_path() -> PathBuf {
    let base = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/state")))
        .unwrap_or_else(|| PathBuf::from("/tmp"));
    base.join("pilo/notifications.json")
}

/// Read the saved history. A missing or unreadable file is an empty history.
pub fn load() -> Vec<NotifHistory> {
    let Ok(text) = std::fs::read_to_string(state_path()) else {
        return Vec::new();
    };
    let mut list: Vec<NotifHistory> = serde_json::from_str(&text).unwrap_or_default();
    list.truncate(CAP);
    // The daemon's ids restart at 1 with each process, so a persisted id
    // must not match a new notification and let it replace an old entry.
    for h in &mut list {
        h.id = 0;
    }
    list
}

/// Write the history with the same temp+rename as the settings file.
pub fn save(history: &[NotifHistory]) {
    let path = state_path();
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let capped = &history[..history.len().min(CAP)];
    if let Ok(text) = serde_json::to_string_pretty(capped) {
        let tmp = path.with_extension("json.tmp");
        if std::fs::write(&tmp, text.as_bytes()).is_ok() {
            let _ = std::fs::rename(tmp, path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn n(id: u32, summary: &str) -> NotifHistory {
        NotifHistory {
            id,
            summary: summary.into(),
            ..Default::default()
        }
    }

    #[test]
    fn newest_is_first_and_a_replace_updates_in_place() {
        let mut h = Vec::new();
        push(&mut h, n(1, "one"));
        push(&mut h, n(2, "two"));
        assert_eq!(h[0].summary, "two");
        push(&mut h, n(1, "one again"));
        assert_eq!(h.len(), 2, "a replaces id must not duplicate");
        assert_eq!(h[0].summary, "one again", "the update moves to the front");
        assert_eq!(h[1].summary, "two");
    }

    #[test]
    fn the_history_is_capped_at_the_newest_hundred() {
        let mut h = Vec::new();
        for i in 1..=CAP as u32 + 25 {
            push(&mut h, n(i, &format!("n{i}")));
        }
        assert_eq!(h.len(), CAP);
        assert_eq!(h[0].id, CAP as u32 + 25);
        assert_eq!(h[CAP - 1].id, 26);
    }

    #[test]
    fn relative_times_read_naturally() {
        let now = 10_000_000;
        assert_eq!(relative_time(now, now), "now");
        assert_eq!(relative_time(now, now - 44), "now");
        assert_eq!(relative_time(now, now - 90), "1m");
        assert_eq!(relative_time(now, now - 3 * 3600), "3h");
        assert_eq!(relative_time(now, now - 2 * 86400), "2d");
        assert_eq!(relative_time(now, now - 21 * 86400), "3w");
        // A clock that went backwards must not panic.
        assert_eq!(relative_time(now, now + 500), "now");
    }
}
