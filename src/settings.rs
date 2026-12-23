//! Live settings: the QML `Settings.qml` equivalent.
//!
//! `config.rs` holds the defaults; this store loads `$XDG_STATE_HOME/pilo/
//! settings.json`, imports the old Quickshell settings once when that file is
//! missing, and is the single source the bar, panels and settings window read.
//! Writes are atomic.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{OnceLock, RwLock};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::config::{
    self, Chrome, ClockShow, Edge, Motion, ShapeKind, Widget, CONFIG, LAYOUT_CENTER, LAYOUT_LEFT,
    LAYOUT_RIGHT, THEME,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Section {
    Left,
    Center,
    Right,
}

impl Section {
    pub const ALL: [Section; 3] = [Section::Left, Section::Center, Section::Right];
    pub fn key(self) -> &'static str {
        match self {
            Section::Left => "left",
            Section::Center => "center",
            Section::Right => "right",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Section::Left => "Left",
            Section::Center => "Center",
            Section::Right => "Right",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Layout {
    pub left: Vec<String>,
    pub center: Vec<String>,
    pub right: Vec<String>,
}

impl Default for Layout {
    fn default() -> Self {
        Self {
            left: LAYOUT_LEFT.iter().map(|w| w.key().to_string()).collect(),
            center: LAYOUT_CENTER.iter().map(|w| w.key().to_string()).collect(),
            right: LAYOUT_RIGHT.iter().map(|w| w.key().to_string()).collect(),
        }
    }
}

impl Layout {
    fn get(&self, s: Section) -> &Vec<String> {
        match s {
            Section::Left => &self.left,
            Section::Center => &self.center,
            Section::Right => &self.right,
        }
    }
    fn get_mut(&mut self, s: Section) -> &mut Vec<String> {
        match s {
            Section::Left => &mut self.left,
            Section::Center => &mut self.center,
            Section::Right => &mut self.right,
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Usage {
    pub count: u64,
    pub last: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LaunchSort {
    Name,
    Recent,
    Frequent,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub theme: String,
    pub chrome: String,
    pub shape: String,
    pub edge: String,
    pub opacity: f32,
    pub rounding: f32,
    pub attach_edges: bool,
    pub auto_hide: bool,
    pub auto_hide_delay_ms: u64,
    pub over_windows: bool,
    pub motion: String,
    pub occupied_workspaces: bool,
    pub launcher_centered: bool,
    pub clock_24h: bool,
    pub clock_show: String,
    pub clock_short_day: bool,
    /// The control center header's name; empty means the account's own.
    pub dash_name: String,
    pub week_starts_monday: bool,
    pub week_numbers: bool,
    pub calendar_holidays: bool,
    pub holiday_footer: bool,
    pub launcher_sort: String,
    pub file_search: bool,
    /// Do not disturb: notifications still go to the history, no toast.
    pub dnd: bool,
    pub usage: BTreeMap<String, Usage>,
    /// Pinned launcher apps (desktop ids without `.desktop`), in pin order.
    pub pinned: Vec<String>,
    pub layout: Layout,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            theme: THEME.to_string(),
            chrome: CONFIG.chrome.key().to_string(),
            shape: CONFIG.shape.key().to_string(),
            edge: CONFIG.edge.key().to_string(),
            opacity: CONFIG.opacity,
            rounding: CONFIG.rounding,
            attach_edges: CONFIG.attach_edges,
            auto_hide: CONFIG.auto_hide,
            auto_hide_delay_ms: CONFIG.auto_hide_delay_ms,
            over_windows: CONFIG.over_windows,
            motion: CONFIG.motion.key().to_string(),
            occupied_workspaces: CONFIG.occupied_workspaces,
            launcher_centered: CONFIG.launcher_centered,
            clock_24h: CONFIG.clock_24h,
            clock_show: CONFIG.clock_show.key().to_string(),
            clock_short_day: CONFIG.clock_short_day,
            dash_name: String::new(),
            week_starts_monday: CONFIG.week_starts_monday,
            week_numbers: CONFIG.week_numbers,
            calendar_holidays: CONFIG.calendar_holidays,
            holiday_footer: CONFIG.holiday_footer,
            launcher_sort: "frequent".into(),
            file_search: true,
            dnd: false,
            usage: BTreeMap::new(),
            pinned: Vec::new(),
            layout: Layout {
                left: LAYOUT_LEFT.iter().map(|w| w.key().to_string()).collect(),
                center: LAYOUT_CENTER.iter().map(|w| w.key().to_string()).collect(),
                right: LAYOUT_RIGHT.iter().map(|w| w.key().to_string()).collect(),
            },
        }
    }
}

impl Settings {
    fn validate(&mut self) {
        if !config::THEMES.iter().any(|s| s.id == self.theme) {
            self.theme = THEME.to_string();
        }
        self.chrome = Chrome::from_key(&self.chrome).key().to_string();
        self.shape = ShapeKind::from_key(&self.shape).key().to_string();
        self.edge = Edge::from_key(&self.edge).key().to_string();
        self.opacity = self.opacity.clamp(0.3, 1.0);
        self.rounding = self.rounding.clamp(0.0, 24.0);
        self.auto_hide_delay_ms = self.auto_hide_delay_ms.clamp(100, 2000);
        self.motion = Motion::from_key(&self.motion).key().to_string();
        self.clock_show = ClockShow::from_key(&self.clock_show).key().to_string();
        if !matches!(self.launcher_sort.as_str(), "name" | "recent" | "frequent") {
            self.launcher_sort = "frequent".into();
        }
        for s in Section::ALL {
            let list = self.layout.get_mut(s);
            list.retain(|k| keep_widget_key(k));
            let mut seen = Vec::new();
            list.retain(|k| {
                if seen.contains(k) {
                    false
                } else {
                    seen.push(k.clone());
                    true
                }
            });
        }
    }

    pub fn chrome(&self) -> Chrome {
        Chrome::from_key(&self.chrome)
    }
    pub fn shape(&self) -> ShapeKind {
        ShapeKind::from_key(&self.shape)
    }
    pub fn edge(&self) -> Edge {
        Edge::from_key(&self.edge)
    }
    pub fn motion(&self) -> Motion {
        Motion::from_key(&self.motion)
    }
    pub fn clock_show(&self) -> ClockShow {
        ClockShow::from_key(&self.clock_show)
    }
    pub fn layout(&self, s: Section) -> Vec<Widget> {
        self.layout
            .get(s)
            .iter()
            .filter_map(|k| Widget::from_key(k))
            .collect()
    }
    pub fn launch_sort(&self) -> LaunchSort {
        match self.launcher_sort.as_str() {
            "name" => LaunchSort::Name,
            "recent" => LaunchSort::Recent,
            _ => LaunchSort::Frequent,
        }
    }
}

/// The settings gear was removed from the bar; an old layout key is dropped
/// and the removal logged once per process.
static LEGACY_SETTINGS_WIDGET_LOGGED: AtomicBool = AtomicBool::new(false);

fn keep_widget_key(k: &str) -> bool {
    if k == "settings" {
        if !LEGACY_SETTINGS_WIDGET_LOGGED.swap(true, Ordering::Relaxed) {
            eprintln!("pilo: dropping the removed \"settings\" bar widget from the layout");
        }
        return false;
    }
    Widget::from_key(k).is_some()
}

static STORE: OnceLock<RwLock<Settings>> = OnceLock::new();

fn store() -> &'static RwLock<Settings> {
    STORE.get_or_init(|| RwLock::new(load()))
}

/// Load before the first frame (also the place where the QML file is imported).
pub fn init() {
    let _ = store();
    // Materialize fields added since the file was written (and any QML usage
    // imported on this first load).
    save_now();
}

pub fn with<R>(f: impl FnOnce(&Settings) -> R) -> R {
    let guard = store().read().unwrap_or_else(|e| e.into_inner());
    f(&guard)
}

/// Change settings and persist them. The caller redraws and applies.
pub fn update(f: impl FnOnce(&mut Settings)) {
    set(f);
    save_now();
}

/// Change in memory without writing (slider drags); call `save_now` at the end.
pub fn set(f: impl FnOnce(&mut Settings)) {
    let mut guard = store().write().unwrap_or_else(|e| e.into_inner());
    f(&mut guard);
    guard.validate();
}

pub fn save_now() {
    let guard = store().read().unwrap_or_else(|e| e.into_inner());
    save(&guard);
}

pub fn reset() {
    update(|s| *s = Settings::default());
}

pub fn path() -> PathBuf {
    state_path()
}

pub fn backup_path() -> PathBuf {
    state_path().with_file_name("settings.backup.json")
}

pub fn backup() -> bool {
    let Ok(text) = std::fs::read(state_path()) else {
        return false;
    };
    std::fs::write(backup_path(), text).is_ok()
}

/// Replace the live settings with the backup and reload the store.
pub fn restore() -> bool {
    let Ok(text) = std::fs::read(backup_path()) else {
        return false;
    };
    if std::fs::write(state_path(), text).is_err() {
        return false;
    }
    reload()
}

pub fn reload() -> bool {
    let Ok(text) = std::fs::read_to_string(state_path()) else {
        return false;
    };
    let Ok(mut loaded) = serde_json::from_str::<Settings>(&text) else {
        return false;
    };
    loaded.validate();
    let mut guard = store().write().unwrap_or_else(|e| e.into_inner());
    *guard = loaded;
    true
}

pub fn add_widget(section: Section, w: Widget) {
    update(|s| {
        let list = s.layout.get_mut(section);
        if !list.iter().any(|k| k == w.key()) {
            list.push(w.key().to_string());
        }
    });
}

pub fn remove_widget(section: Section, w: Widget) {
    update(|s| {
        let list = s.layout.get_mut(section);
        list.retain(|k| k != w.key());
    });
}

pub fn move_widget(section: Section, w: Widget, delta: i32) {
    update(|s| {
        let list = s.layout.get_mut(section);
        let Some(pos) = list.iter().position(|k| k == w.key()) else {
            return;
        };
        let target = (pos as i32 + delta).clamp(0, list.len() as i32 - 1) as usize;
        if target != pos {
            list.swap(pos, target);
        }
    });
}

/// Move a widget to an absolute index in its section (the drop of a drag).
pub fn move_widget_to(section: Section, w: Widget, index: usize) {
    update(|s| reorder_widget(s.layout.get_mut(section), w.key(), index));
}

/// Remove `key` and insert it so that it ends up at `index` (clamped to the
/// list). A no-op when the key is absent or already there.
fn reorder_widget(list: &mut Vec<String>, key: &str, index: usize) {
    let Some(pos) = list.iter().position(|k| k == key) else {
        return;
    };
    let target = index.min(list.len().saturating_sub(1));
    if target == pos || list.is_empty() {
        return;
    }
    let item = list.remove(pos);
    list.insert(target, item);
}

/// Move a widget from one section to another (appended), in one saved edit.
pub fn move_widget_across(from: Section, to: Section, w: Widget) {
    if from == to {
        return;
    }
    update(|s| {
        s.layout.get_mut(from).retain(|k| k != w.key());
        let list = s.layout.get_mut(to);
        if !list.iter().any(|k| k == w.key()) {
            list.push(w.key().to_string());
        }
    });
}

pub fn toggle_widget(section: Section, w: Widget) {
    update(|s| {
        let list = s.layout.get_mut(section);
        if let Some(pos) = list.iter().position(|k| k == w.key()) {
            list.remove(pos);
        } else {
            // Keep the registry order (Launcher, Taskbar, … Spacer) instead of
            // appending, so removing and re-adding a widget does not reshuffle
            // the bar.
            let rank = |k: &str| {
                Widget::from_key(k)
                    .and_then(|w| Widget::ALL.iter().position(|x| *x == w))
                    .unwrap_or(usize::MAX)
            };
            let new_rank = rank(w.key());
            let at = list
                .iter()
                .position(|k| rank(k) > new_rank)
                .unwrap_or(list.len());
            list.insert(at, w.key().to_string());
        }
    });
}

// ------------------------------------------------------------ accessors --

pub fn theme() -> String {
    with(|s| s.theme.clone())
}
pub fn chrome() -> Chrome {
    with(|s| s.chrome())
}
pub fn shape() -> ShapeKind {
    with(|s| s.shape())
}
pub fn edge() -> Edge {
    with(|s| s.edge())
}
pub fn opacity() -> f32 {
    with(|s| s.opacity)
}
pub fn rounding() -> f32 {
    with(|s| s.rounding)
}
pub fn attach_edges() -> bool {
    with(|s| s.attach_edges)
}
pub fn auto_hide() -> bool {
    with(|s| s.auto_hide)
}
pub fn auto_hide_delay_ms() -> u64 {
    with(|s| s.auto_hide_delay_ms)
}
pub fn over_windows() -> bool {
    with(|s| s.over_windows)
}
pub fn motion() -> Motion {
    with(|s| s.motion())
}
pub fn occupied_workspaces() -> bool {
    with(|s| s.occupied_workspaces)
}
pub fn launcher_centered() -> bool {
    with(|s| s.launcher_centered)
}
pub fn clock_24h() -> bool {
    with(|s| s.clock_24h)
}
pub fn clock_show() -> ClockShow {
    with(|s| s.clock_show())
}
pub fn clock_short_day() -> bool {
    with(|s| s.clock_short_day)
}
/// The control center header's name; empty means the account's own.
pub fn dash_name() -> String {
    with(|s| s.dash_name.trim().to_string())
}
pub fn set_dash_name(name: &str) {
    update(|s| s.dash_name = name.trim().to_string());
}
pub fn week_starts_monday() -> bool {
    with(|s| s.week_starts_monday)
}
pub fn week_numbers() -> bool {
    with(|s| s.week_numbers)
}
pub fn calendar_holidays() -> bool {
    with(|s| s.calendar_holidays)
}
pub fn holiday_footer() -> bool {
    with(|s| s.holiday_footer)
}
pub fn layout(section: Section) -> Vec<Widget> {
    with(|s| s.layout(section))
}
pub fn launcher_sort() -> LaunchSort {
    with(|s| s.launch_sort())
}
pub fn file_search() -> bool {
    with(|s| s.file_search)
}
pub fn dnd() -> bool {
    with(|s| s.dnd)
}
pub fn usage() -> BTreeMap<String, Usage> {
    with(|s| s.usage.clone())
}

pub fn pinned() -> Vec<String> {
    with(|s| s.pinned.clone())
}

pub fn toggle_pin(id: &str) {
    update(|s| crate::bar::launcher_data::toggle_pin(&mut s.pinned, id));
}

/// Record a launch for the frequent/recent launcher ordering.
pub fn record_launch(id: &str) {
    record(id, 1);
}

/// Record that an open app was switched to: it was used just now, but not
/// launched, so it counts for "recent" and not for "frequent".
pub fn record_use(id: &str) {
    record(id, 0);
}

fn record(id: &str, launches: u64) {
    let last = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    let key = id.trim_end_matches(".desktop").to_string();
    update(|s| {
        let e = s.usage.entry(key).or_default();
        e.count += launches;
        e.last = last;
    });
}

// -------------------------------------------------------------- storage --

fn state_path() -> PathBuf {
    let base = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/state")))
        .unwrap_or_else(|| PathBuf::from("/tmp"));
    base.join("pilo/settings.json")
}

fn load() -> Settings {
    if let Ok(text) = std::fs::read_to_string(state_path()) {
        if let Ok(mut s) = serde_json::from_str::<Settings>(&text) {
            if s.usage.is_empty() {
                if let Some(v) = import_qml() {
                    let imported = from_qml(v);
                    s.usage = imported.usage;
                }
            }
            s.validate();
            return s;
        }
    }
    let mut s = match import_qml() {
        Some(v) => from_qml(v),
        None => Settings::default(),
    };
    s.validate();
    save(&s);
    s
}

fn save(s: &Settings) {
    let path = state_path();
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(text) = serde_json::to_string_pretty(s) {
        let tmp = path.with_extension("json.tmp");
        if std::fs::write(&tmp, text.as_bytes()).is_ok() {
            let _ = std::fs::rename(tmp, path);
        }
    }
}

/// The QML shell stored everything in one settings.json under a per-shell hash.
fn import_qml() -> Option<serde_json::Value> {
    let base = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/state")))?;
    let dir = base.join("quickshell/by-shell");
    for entry in std::fs::read_dir(dir).ok()?.flatten() {
        let p = entry.path().join("settings.json");
        if let Ok(text) = std::fs::read_to_string(p) {
            if let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) {
                if v.get("layout").is_some() || v.get("theme").is_some() {
                    return Some(v);
                }
            }
        }
    }
    None
}

fn from_qml(v: serde_json::Value) -> Settings {
    let mut s = Settings::default();
    let get_str = |k: &str| v.get(k).and_then(|x| x.as_str()).map(str::to_string);
    let get_f = |k: &str| v.get(k).and_then(|x| x.as_f64());
    let get_b = |k: &str| v.get(k).and_then(|x| x.as_bool());
    if let Some(x) = get_str("theme") {
        s.theme = x;
    }
    if let Some(x) = get_str("chrome") {
        s.chrome = x;
    }
    if let Some(x) = get_str("shape") {
        s.shape = x;
    }
    if let Some(x) = get_str("edge") {
        s.edge = x;
    }
    if let Some(x) = get_f("opacity") {
        s.opacity = x as f32;
    }
    if let Some(x) = get_f("rounding") {
        s.rounding = x as f32;
    }
    if let Some(x) = get_b("attachEdges") {
        s.attach_edges = x;
    }
    if let Some(x) = get_b("autoHide") {
        s.auto_hide = x;
    }
    if let Some(x) = get_f("autoHideDelay") {
        s.auto_hide_delay_ms = x as u64;
    }
    if let Some(x) = get_b("overWindows") {
        s.over_windows = x;
    }
    if let Some(x) = get_str("motion") {
        s.motion = x;
    }
    if get_str("workspaceMode").as_deref() == Some("occupied") {
        s.occupied_workspaces = true;
    }
    if let Some(x) = get_str("clockFormat") {
        s.clock_24h = x == "24" || x.is_empty();
    }
    if let Some(x) = get_str("clockShow") {
        s.clock_show = x;
    }
    if let Some(x) = get_str("clockDayFormat") {
        s.clock_short_day = x == "short";
    }
    if let Some(x) = get_str("launcherSort") {
        s.launcher_sort = x;
    }
    if let Some(x) = get_b("fileSearch") {
        s.file_search = x;
    }
    if let Some(u) = v.get("usage").and_then(|u| u.as_object()) {
        for (id, val) in u {
            let count = val.get("count").and_then(|x| x.as_u64()).unwrap_or(0);
            let last = val.get("last").and_then(|x| x.as_u64()).unwrap_or(0);
            s.usage.insert(id.clone(), Usage { count, last });
        }
    }
    if let Some(x) = get_str("calendarWeekStart") {
        s.week_starts_monday = x != "sunday";
    }
    if let Some(x) = get_b("calendarWeekNumbers") {
        s.week_numbers = x;
    }
    if let Some(x) = get_b("calendarHolidayFooter") {
        s.holiday_footer = x;
    }
    if let Some(x) = get_str("holidays") {
        s.calendar_holidays = x != "none" && !x.is_empty();
    }
    if let Some(l) = v.get("layout") {
        let arr = |k: &str| -> Option<Vec<String>> {
            l.get(k)?.as_array().map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str())
                    .filter(|x| keep_widget_key(x))
                    .map(str::to_string)
                    .collect()
            })
        };
        if let Some(x) = arr("left") {
            s.layout.left = x;
        }
        if let Some(x) = arr("center") {
            s.layout.center = x;
        }
        if let Some(x) = arr("right") {
            s.layout.right = x;
        }
    }
    s
}

#[cfg(test)]
mod tests {
    use super::{from_qml, reorder_widget, Section, Settings};
    use crate::config::Widget;

    fn keys(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn a_settings_file_from_before_pins_loads() {
        let s: Settings = serde_json::from_str(r#"{"theme":"x","usage":{}}"#).unwrap();
        assert!(s.pinned.is_empty());
        assert_eq!(s.theme, "x");
    }

    #[test]
    fn reorder_widget_moves_to_an_absolute_index() {
        let mut list = keys(&["a", "b", "c", "d"]);
        reorder_widget(&mut list, "b", 3);
        assert_eq!(list, keys(&["a", "c", "d", "b"]));
        reorder_widget(&mut list, "b", 0);
        assert_eq!(list, keys(&["b", "a", "c", "d"]));
        reorder_widget(&mut list, "b", 0);
        assert_eq!(list, keys(&["b", "a", "c", "d"]));
        reorder_widget(&mut list, "c", 99);
        assert_eq!(list, keys(&["b", "a", "d", "c"]));
        reorder_widget(&mut list, "missing", 1);
        assert_eq!(list, keys(&["b", "a", "d", "c"]));
    }

    #[test]
    fn an_old_layout_names_the_removed_settings_gear_cleanly_drops_it() {
        let mut s: Settings = serde_json::from_str(
            r#"{"layout":{"left":["launcher","settings"],"center":["workspaces"],"right":["clock","settings","network","sound"]}}"#,
        )
        .unwrap();
        s.validate();
        assert_eq!(s.layout.left, keys(&["launcher"]));
        assert_eq!(s.layout.center, keys(&["workspaces"]));
        assert_eq!(s.layout.right, keys(&["clock", "network", "sound"]));
        assert_eq!(
            s.layout(Section::Right),
            vec![Widget::Clock, Widget::Network, Widget::Sound]
        );
        assert!(Widget::from_key("settings").is_none());
    }

    #[test]
    fn the_default_layout_and_widget_list_have_no_settings_gear() {
        let s = Settings::default();
        assert_eq!(
            s.layout(Section::Right),
            vec![Widget::Clock, Widget::Network, Widget::Sound]
        );
        assert!(!Widget::ALL.iter().any(|w| w.key() == "settings"));
        assert!(!Widget::ALL.iter().any(|w| w.label() == "Settings"));
    }

    #[test]
    fn qml_import_drops_the_removed_settings_gear() {
        let v: serde_json::Value =
            serde_json::from_str(r#"{"layout":{"right":["clock","settings","network"]}}"#)
                .unwrap();
        let s = from_qml(v);
        assert_eq!(s.layout.right, keys(&["clock", "network"]));
    }
}
