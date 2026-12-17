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
/// twice.
pub fn push(history: &mut Vec<NotifHistory>, entry: NotifHistory) {
    if entry.id != 0 {
        if let Some(pos) = history.iter().position(|h| h.id == entry.id) {
            history.remove(pos);
        }
    }
    history.insert(0, entry);
    history.truncate(CAP);
}

/// Drop the entry at `index` (absolute into `history`). A stale index — one
/// from a frame before an entry was added or removed — does nothing.
pub fn remove_at(history: &mut Vec<NotifHistory>, index: usize) {
    if index < history.len() {
        history.remove(index);
    }
}

/// Empty the history. The caller saves afterwards.
pub fn clear(history: &mut Vec<NotifHistory>) {
    history.clear();
}

/// A notification body as plain text: the simple markup tags the
/// specification allows (`<b>`, `<i>`, `<u>`, `<a href>`, `<img>`, `<br>`)
/// are dropped (`<br>` becomes a line break) and the five XML entities and
/// numeric character references are decoded. Carriage returns go too.
pub fn plain(body: &str) -> String {
    let mut out = String::with_capacity(body.len());
    let mut rest = body;
    while let Some(c) = rest.chars().next() {
        if c == '<' {
            if let Some(end) = rest.find('>') {
                let tag = rest[1..end].trim().to_ascii_lowercase();
                let name = tag.trim_start_matches('/');
                let closing = tag.starts_with('/');
                // The spec's markup only: <b> <i> <u> <br>, <a href=…> and
                // <img src=… alt=…>, plus the closing tags. Anything else
                // ("<a few>", "<b and c>") is text.
                let attr = |n: &str| name.strip_prefix(n).filter(|r| r.starts_with(char::is_whitespace));
                let known = !tag.contains('\n')
                    && if closing {
                        matches!(name, "b" | "i" | "u" | "a")
                    } else {
                        matches!(name.trim_end_matches('/').trim(), "b" | "i" | "u" | "br")
                            || attr("a").is_some_and(|r| r.contains("href"))
                            || attr("img").is_some_and(|r| r.contains("src"))
                    };
                if known {
                    if name.trim_end_matches('/').trim() == "br" {
                        out.push('\n');
                    }
                    rest = &rest[end + 1..];
                    continue;
                }
            }
        } else if c == '&' {
            let window = rest.char_indices().nth(12).map_or(rest.len(), |(i, _)| i);
            if let Some(end) = rest[..window].find(';') {
                let ent = &rest[1..end];
                let dec = match ent {
                    "lt" => Some('<'),
                    "gt" => Some('>'),
                    "amp" => Some('&'),
                    "quot" => Some('"'),
                    "apos" => Some('\''),
                    _ => ent
                        .strip_prefix("#x")
                        .or_else(|| ent.strip_prefix("#X"))
                        .and_then(|h| u32::from_str_radix(h, 16).ok())
                        .or_else(|| ent.strip_prefix('#').and_then(|d| d.parse().ok()))
                        .and_then(char::from_u32),
                };
                if let Some(d) = dec {
                    out.push(d);
                    rest = &rest[end + 1..];
                    continue;
                }
            }
        }
        if c != '\r' {
            out.push(c);
        }
        rest = &rest[c.len_utf8()..];
    }
    out
}

/// The first non-empty line of a body, as plain text.
pub fn first_line(body: &str) -> String {
    plain(body)
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("")
        .to_string()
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
    fn remove_at_drops_only_the_chosen_entry() {
        let mut h: Vec<NotifHistory> = (1..=3).map(|i| n(i, &format!("n{i}"))).collect();
        remove_at(&mut h, 1);
        assert_eq!(h.iter().map(|x| x.id).collect::<Vec<_>>(), vec![1, 3]);
        remove_at(&mut h, 0);
        assert_eq!(h.iter().map(|x| x.id).collect::<Vec<_>>(), vec![3]);
        remove_at(&mut h, 0);
        assert!(h.is_empty(), "the last entry can be removed too");
    }

    #[test]
    fn remove_at_ignores_a_stale_index() {
        let mut h = vec![n(1, "one"), n(2, "two")];
        remove_at(&mut h, 2);
        remove_at(&mut h, 7);
        remove_at(&mut h, usize::MAX);
        assert_eq!(h.len(), 2, "a bad index must not touch the list");
    }

    #[test]
    fn clear_empties_the_history() {
        let mut h = vec![n(1, "one"), n(2, "two")];
        clear(&mut h);
        assert!(h.is_empty());
        clear(&mut h);
        assert!(h.is_empty(), "clearing twice is harmless");
    }

    /// A round trip through the real file path, with `XDG_STATE_HOME` pointed
    /// at a throwaway directory so the user's history is never touched.
    #[test]
    fn clearing_persists_an_empty_history() {
        static ENV: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _guard = ENV.lock().unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(format!("pilo-history-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp state dir");
        let old = std::env::var_os("XDG_STATE_HOME");
        std::env::set_var("XDG_STATE_HOME", &dir);

        let mut h = Vec::new();
        push(&mut h, n(0, "one"));
        push(&mut h, n(0, "two"));
        save(&h);
        let loaded = load();
        assert_eq!(loaded.len(), 2, "the saved history loads back");
        assert_eq!(loaded[0].summary, "two");

        clear(&mut h);
        save(&h);
        assert!(load().is_empty(), "an emptied history loads back empty");
        let text =
            std::fs::read_to_string(dir.join("pilo/notifications.json")).expect("saved file");
        assert_eq!(text.trim(), "[]");

        match old {
            Some(v) => std::env::set_var("XDG_STATE_HOME", v),
            None => std::env::remove_var("XDG_STATE_HOME"),
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn plain_decodes_entities_and_strips_simple_tags() {
        assert_eq!(plain("a &gt; b &amp;&amp; c &#65;&#x42;"), "a > b && c AB");
        assert_eq!(plain("<b>bold</b> <a href=\"x\">link</a><br/>next"), "bold link\nnext");
        assert_eq!(plain("1 < 2 & 3"), "1 < 2 & 3", "a bare < or & stays");
        assert_eq!(plain("a<b and c>d"), "a<b and c>d");
        assert_eq!(plain("go <a few> words <p>x</p>"), "go <a few> words <p>x</p>");
        assert_eq!(plain("<img src=\"x\" alt=\"y\"/>z"), "z");
        assert_eq!(plain("Tom & Jérôme ééé"), "Tom & Jérôme ééé");
        assert_eq!(plain("&amp;gt;"), "&gt;", "decoded once");
        assert_eq!(first_line("\n  \n 🔔 pilo\nworkspace 1"), "🔔 pilo");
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
