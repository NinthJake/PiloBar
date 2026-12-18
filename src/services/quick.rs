//! Quick controls: airplane mode, do not disturb, dark theme, keep awake,
//! night light, region screenshot, and the power profile.
//!
//! The frame loop only reads the cached snapshots (`snapshot()`, `power_state()`)
//! and never runs a command. Commands run on a dedicated `quick` worker thread
//! that wakes the compositor loop through a duplicate of the services wake
//! pipe; the settings window's power reads stay synchronous (as before) but go
//! through the same parsers and cache.
//!
//! - Airplane: iwd's adapter power and Bluetooth (rfkill or bluetoothctl).
//! - Do not disturb: `settings.dnd`; the notification path still records the
//!   history but skips the toast.
//! - Dark theme: toggles between paired dark/light schemes in
//!   `config::THEMES`, else between `THEME` and `THEME_LIGHT`.
//! - Keep awake: `systemd-inhibit --what=idle:sleep:handle-lid-switch … cat`
//!   with the pipe kept open by pilo, so even a crash releases the lock.
//! - Night light: Hyprland's `hyprctl hyprsunset` blue-light filter socket
//!   (`hyprctl getoption`/`eval` has no night-light option on 0.57.2; when no
//!   hyprsunset daemon socket exists the tile is unavailable).
//! - Screenshot: runs the user's `snip-capture area` (the SUPER+P bind's
//!   command: slurp, grim into `$XDG_RUNTIME_DIR/snip`, then snip, which opens
//!   the capture and copies it to the clipboard itself). With no snip-capture
//!   installed it falls back to `grim -g "$(slurp)"`, saved under
//!   `~/Pictures/Screenshots` with a toast (Hyprland 0.57.2's hyprctl has no
//!   screenshot command).

use std::os::fd::{AsRawFd, OwnedFd};
use std::os::unix::fs::{FileTypeExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use crate::config::{self, Scheme};
use crate::settings;

/// Warm tint temperature for night light.
pub const NIGHT_TEMP: u32 = 4500;

/// Local toasts (screenshots) use ids far above the notification daemon's.
const LOCAL_TOAST_BASE: u32 = 0x4000_0000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QuickKind {
    Airplane,
    Dnd,
    Dark,
    Awake,
    Night,
    Shot,
}

impl QuickKind {
    pub const ALL: [QuickKind; 6] = [
        QuickKind::Airplane,
        QuickKind::Dnd,
        QuickKind::Dark,
        QuickKind::Awake,
        QuickKind::Night,
        QuickKind::Shot,
    ];

    pub fn key(self) -> &'static str {
        match self {
            QuickKind::Airplane => "airplane",
            QuickKind::Dnd => "dnd",
            QuickKind::Dark => "dark",
            QuickKind::Awake => "awake",
            QuickKind::Night => "night",
            QuickKind::Shot => "shot",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            QuickKind::Airplane => "Airplane mode",
            QuickKind::Dnd => "Do not disturb",
            QuickKind::Dark => "Dark theme",
            QuickKind::Awake => "Keep awake",
            QuickKind::Night => "Night light",
            QuickKind::Shot => "Screenshot",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QuickState {
    On,
    Off,
    Unavailable,
}

impl QuickState {
    pub fn on(self) -> bool {
        self == QuickState::On
    }
    pub fn available(self) -> bool {
        self != QuickState::Unavailable
    }
}

/// One tile of the quick controls snapshot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QuickTile {
    pub kind: QuickKind,
    pub state: QuickState,
    /// A short line for the dashboard ("rfkill missing", "warm tint 4500 K").
    pub reason: String,
}

impl QuickTile {
    pub fn new(kind: QuickKind, state: QuickState, reason: impl Into<String>) -> Self {
        Self {
            kind,
            state,
            reason: reason.into(),
        }
    }
    pub fn on(&self) -> bool {
        self.state.on()
    }
    pub fn available(&self) -> bool {
        self.state.available()
    }
}

/// The six tiles, always in `QuickKind::ALL` order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QuickSnapshot {
    pub tiles: [QuickTile; 6],
}

impl QuickSnapshot {
    pub fn tile(&self, kind: QuickKind) -> &QuickTile {
        self.tiles
            .iter()
            .find(|t| t.kind == kind)
            .expect("every quick kind has a tile")
    }
}

/// A local toast the service asked the UI to show (the screenshot path).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QuickToast {
    pub id: u32,
    pub summary: String,
    pub body: String,
}

// ------------------------------------------------------------- power --

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PowerProfile {
    PowerSaver,
    Balanced,
    Performance,
}

impl PowerProfile {
    pub const ALL: [PowerProfile; 3] = [
        PowerProfile::PowerSaver,
        PowerProfile::Balanced,
        PowerProfile::Performance,
    ];

    pub fn key(self) -> &'static str {
        match self {
            PowerProfile::PowerSaver => "power-saver",
            PowerProfile::Balanced => "balanced",
            PowerProfile::Performance => "performance",
        }
    }

    /// The profile key with a capital first letter ("Power-saver").
    pub fn title(self) -> &'static str {
        match self {
            PowerProfile::PowerSaver => "Power-saver",
            PowerProfile::Balanced => "Balanced",
            PowerProfile::Performance => "Performance",
        }
    }

    pub fn from_key(s: &str) -> Option<Self> {
        Some(match s {
            "power-saver" => PowerProfile::PowerSaver,
            "balanced" => PowerProfile::Balanced,
            "performance" => PowerProfile::Performance,
            _ => return None,
        })
    }
}

/// The cached `powerprofilesctl` state. `current == None` and empty `choices`
/// is the clean "powerprofilesctl is not available" state.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PowerState {
    pub current: Option<PowerProfile>,
    pub choices: Vec<PowerProfile>,
}

impl PowerState {
    pub fn available(&self) -> bool {
        self.current.is_some() || !self.choices.is_empty()
    }
    pub fn offers(&self, profile: PowerProfile) -> bool {
        self.choices.contains(&profile)
    }
}

// -------------------------------------------------------------- parser --

/// The `PATH` entries `name` could live in, in order.
pub fn path_candidates(name: &str, path_var: &str) -> Vec<PathBuf> {
    path_var
        .split(':')
        .filter(|d| !d.is_empty())
        .map(|d| Path::new(d).join(name))
        .collect()
}

fn is_executable(p: &Path) -> bool {
    std::fs::metadata(p)
        .map(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        .unwrap_or(false)
}

pub fn tool_in_path(name: &str, path_var: &str) -> Option<PathBuf> {
    path_candidates(name, path_var)
        .into_iter()
        .find(|p| is_executable(p))
}

fn has_tool(name: &str) -> bool {
    let path = std::env::var("PATH").unwrap_or_default();
    tool_in_path(name, &path).is_some()
}

/// Where `snip-capture` may live: PATH first (so a shim overrides), then the
/// user's `~/.local/bin/snip-capture`, which is where the Hyprland shortcut
/// runs it from (Hyprland's exec PATH has no `~/.local/bin`).
pub fn snip_capture_candidates(path_var: &str, home: Option<&Path>) -> Vec<PathBuf> {
    let mut out = path_candidates("snip-capture", path_var);
    if let Some(home) = home {
        let p = home.join(".local").join("bin").join("snip-capture");
        if !out.contains(&p) {
            out.push(p);
        }
    }
    out
}

fn snip_capture_tool() -> Option<PathBuf> {
    let path = std::env::var("PATH").unwrap_or_default();
    let home = std::env::var_os("HOME").map(PathBuf::from);
    snip_capture_candidates(&path, home.as_deref())
        .into_iter()
        .find(|p| is_executable(p))
}

/// Parse `iwctl adapter list`: the first adapter name.
pub fn parse_iwd_adapter_list(text: &str) -> Option<String> {
    for line in super::strip_ansi(text).lines() {
        let l = line.trim();
        if l.is_empty() || l.starts_with('-') {
            continue;
        }
        let first = l.split_whitespace().next().unwrap_or("");
        if first.is_empty() || matches!(first, "Name" | "Adapters" | "Devices") {
            continue;
        }
        return Some(first.to_string());
    }
    None
}

/// Parse `iwctl adapter <phy> show`: the `Powered` property as a bool.
pub fn parse_iwd_adapter_show(text: &str) -> Option<bool> {
    for line in super::strip_ansi(text).lines() {
        let t = line.trim().trim_start_matches('*').trim();
        let Some(rest) = t.strip_prefix("Powered") else {
            continue;
        };
        let rest = rest.trim_start_matches(':').trim();
        match rest.split_whitespace().next() {
            Some("on") => return Some(true),
            Some("off") => return Some(false),
            _ => {}
        }
    }
    None
}

/// Parse `rfkill list`: whether Bluetooth is soft blocked (`None` when no
/// Bluetooth entry is listed).
pub fn parse_rfkill_bluetooth(text: &str) -> Option<bool> {
    let t = super::strip_ansi(text);
    let mut found = false;
    let mut in_bt = false;
    let mut blocked = false;
    for line in t.lines() {
        let l = line.trim();
        if l.is_empty() {
            in_bt = false;
            continue;
        }
        let starts_digit = l.chars().next().is_some_and(|c| c.is_ascii_digit());
        if starts_digit && l.contains(':') {
            in_bt = l
                .rsplit(':')
                .next()
                .map(|s| s.trim() == "Bluetooth")
                .unwrap_or(false);
            found |= in_bt;
            continue;
        }
        if in_bt {
            if let Some(rest) = l.strip_prefix("Soft blocked:") {
                blocked |= rest.trim().eq_ignore_ascii_case("yes");
            }
        }
    }
    found.then_some(blocked)
}

/// Parse `bluetoothctl show`: the controller's `Powered` line.
pub fn parse_bluetooth_powered(text: &str) -> Option<bool> {
    for line in super::strip_ansi(text).lines() {
        let t = line.trim();
        let Some(rest) = t.strip_prefix("Powered:") else {
            continue;
        };
        return match rest.trim() {
            "yes" => Some(true),
            "no" => Some(false),
            _ => None,
        };
    }
    None
}

/// The airplane tile state from the two radios. `None` means that radio
/// cannot be controlled; both `None` means unavailable.
pub fn airplane_state(wifi_powered: Option<bool>, bt_blocked: Option<bool>) -> QuickState {
    if wifi_powered.is_none() && bt_blocked.is_none() {
        return QuickState::Unavailable;
    }
    let on = wifi_powered.map_or(true, |p| !p) && bt_blocked.map_or(true, |b| b);
    if on {
        QuickState::On
    } else {
        QuickState::Off
    }
}

/// A short description of the radio state when airplane mode is available.
pub fn airplane_reason(wifi_powered: Option<bool>, bt_blocked: Option<bool>) -> String {
    let wifi = wifi_powered.map(|p| if p { "Wi-Fi on" } else { "Wi-Fi off" });
    let bt = bt_blocked.map(|b| {
        if b {
            "Bluetooth off"
        } else {
            "Bluetooth on"
        }
    });
    match (wifi, bt) {
        (Some(a), Some(b)) => format!("{a}, {b}"),
        (Some(a), None) => a.to_string(),
        (None, Some(b)) => b.to_string(),
        (None, None) => "no radio control".to_string(),
    }
}

/// The commands airplane mode runs, in order. Turning on takes Wi-Fi and
/// Bluetooth down; turning off brings both back up.
pub fn airplane_commands(
    on: bool,
    wifi_phy: Option<&str>,
    has_bluetoothctl: bool,
    has_rfkill: bool,
) -> Vec<Vec<String>> {
    let mut cmds = Vec::new();
    if let Some(phy) = wifi_phy {
        cmds.push(vec![
            "iwctl".into(),
            "adapter".into(),
            phy.into(),
            "set-property".into(),
            "Powered".into(),
            if on { "off" } else { "on" }.into(),
        ]);
    }
    if on {
        if has_bluetoothctl {
            cmds.push(vec![
                "bluetoothctl".into(),
                "power".into(),
                "off".into(),
            ]);
        }
        if has_rfkill {
            cmds.push(vec!["rfkill".into(), "block".into(), "bluetooth".into()]);
        }
    } else {
        if has_rfkill {
            cmds.push(vec!["rfkill".into(), "unblock".into(), "bluetooth".into()]);
        }
        if has_bluetoothctl {
            cmds.push(vec![
                "bluetoothctl".into(),
                "power".into(),
                "on".into(),
            ]);
        }
    }
    cmds
}

/// The hyprsunset socket path for an instance.
pub fn night_socket_path(runtime: &Path, signature: &str) -> PathBuf {
    runtime
        .join("hypr")
        .join(signature)
        .join(".hyprsunset.sock")
}

fn night_socket_available() -> bool {
    let Some(runtime) = std::env::var_os("XDG_RUNTIME_DIR") else {
        return false;
    };
    let Some(sig) = std::env::var("HYPRLAND_INSTANCE_SIGNATURE")
        .ok()
        .filter(|s| !s.is_empty())
    else {
        return false;
    };
    std::fs::metadata(night_socket_path(Path::new(&runtime), &sig))
        .map(|m| m.file_type().is_socket())
        .unwrap_or(false)
}

/// The commands night light runs: a warm temperature on, identity off.
pub fn night_commands(on: bool) -> Vec<Vec<String>> {
    if on {
        vec![vec![
            "hyprctl".into(),
            "hyprsunset".into(),
            "temperature".into(),
            NIGHT_TEMP.to_string(),
        ]]
    } else {
        vec![vec!["hyprctl".into(), "hyprsunset".into(), "identity".into()]]
    }
}

/// Parse `powerprofilesctl get`.
pub fn parse_power_get(text: &str) -> Option<PowerProfile> {
    PowerProfile::from_key(text.trim())
}

/// Parse `powerprofilesctl list`: the profiles it lists, in pilo's fixed
/// order (Battery, Balanced, Performance).
pub fn parse_power_list(text: &str) -> Vec<PowerProfile> {
    let mut seen = Vec::new();
    for line in super::strip_ansi(text).lines() {
        let t = line
            .trim()
            .trim_start_matches('*')
            .trim()
            .trim_end_matches(':')
            .trim();
        if let Some(p) = PowerProfile::from_key(t) {
            if !seen.contains(&p) {
                seen.push(p);
            }
        }
    }
    PowerProfile::ALL
        .iter()
        .copied()
        .filter(|p| seen.contains(p))
        .collect()
}

// -------------------------------------------------------------- themes --

/// Whether a theme id is a dark scheme (unknown ids count as dark).
pub fn is_dark_theme(id: &str) -> bool {
    config::THEMES
        .iter()
        .find(|s| s.id == id)
        .map(|s| s.dark)
        .unwrap_or(true)
}

/// The theme the dark-theme toggle switches to: the paired opposite of the
/// same family, or the default dark/light theme when there is no pair.
pub fn toggled_theme_in<'a>(current: &str, themes: &'a [Scheme]) -> &'a str {
    let cur = themes.iter().find(|s| s.id == current);
    let dark = cur.map(|s| s.dark).unwrap_or(true);
    let want_dark = !dark;
    if let Some(pair) = cur.map(|s| s.pair).filter(|p| !p.is_empty()) {
        if let Some(p) = themes.iter().find(|t| t.id == pair && t.dark == want_dark) {
            return p.id;
        }
    }
    if want_dark {
        config::THEME
    } else {
        config::THEME_LIGHT
    }
}

pub fn toggled_theme(current: &str) -> &'static str {
    toggled_theme_in(current, &config::THEMES)
}

// --------------------------------------------------------- screenshot --

/// The timestamped screenshot name for a local time.
pub fn shot_timestamp(y: i32, mo: u32, d: u32, h: u32, mi: u32, s: u32) -> String {
    format!("Screenshot_{y:04}-{mo:02}-{d:02}_{h:02}-{mi:02}-{s:02}.png")
}

fn local_parts(secs: i64) -> Option<(i32, u32, u32, u32, u32, u32)> {
    let t: libc::time_t = secs as libc::time_t;
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    let p = unsafe { libc::localtime_r(&t, &mut tm) };
    if p.is_null() {
        return None;
    }
    Some((
        tm.tm_year + 1900,
        (tm.tm_mon + 1).max(1) as u32,
        tm.tm_mday.max(1) as u32,
        tm.tm_hour.max(0) as u32,
        tm.tm_min.max(0) as u32,
        tm.tm_sec.max(0) as u32,
    ))
}

/// The timestamped screenshot path for a unix time, made unique against
/// existing files (`-1`, `-2`, … before `.png`).
pub fn shot_path_at(dir: &Path, secs: i64) -> PathBuf {
    let name = match local_parts(secs) {
        Some((y, mo, d, h, mi, s)) => shot_timestamp(y, mo, d, h, mi, s),
        None => "Screenshot.png".to_string(),
    };
    let first = dir.join(&name);
    if !first.exists() {
        return first;
    }
    let stem = name.trim_end_matches(".png");
    let mut n = 1u32;
    loop {
        let p = dir.join(format!("{stem}-{n}.png"));
        if !p.exists() {
            return p;
        }
        n += 1;
    }
}

/// `grim`'s arguments for a slurp geometry and output path.
pub fn grim_args(geometry: &str, path: &Path) -> Vec<String> {
    vec![
        "-g".into(),
        geometry.trim().to_string(),
        path.display().to_string(),
    ]
}

fn screenshot_dir() -> PathBuf {
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    home.join("Pictures").join("Screenshots")
}

// ------------------------------------------------------------ service --

enum Job {
    Refresh,
    Toggle(QuickKind),
    PowerRefresh,
    PowerSet(PowerProfile),
    Quit,
}

struct Inhibitor {
    child: Child,
}

impl Inhibitor {
    fn running(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }

    /// Release the inhibitor: closing the stdin pipe lets `cat` exit on its
    /// own; fall back to killing the wrapper if it lingers.
    fn stop(mut self) {
        drop(self.child.stdin.take());
        for _ in 0..20 {
            match self.child.try_wait() {
                Ok(Some(_)) => return,
                Ok(None) => std::thread::sleep(Duration::from_millis(10)),
                Err(_) => break,
            }
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

struct Data {
    snapshot: QuickSnapshot,
    power: PowerState,
    night_on: bool,
    awake: Option<Inhibitor>,
    toasts: Vec<QuickToast>,
    next_toast: u32,
    revision: u64,
}

struct Global {
    data: Mutex<Data>,
    wake: Mutex<Option<OwnedFd>>,
    tx: Mutex<Option<Sender<Job>>>,
    join: Mutex<Option<std::thread::JoinHandle<()>>>,
}

impl Global {
    fn new() -> Self {
        let dnd = settings::dnd();
        let dark = is_dark_theme(&settings::theme());
        let tiles = QuickKind::ALL.map(|kind| match kind {
            QuickKind::Dnd => QuickTile::new(
                kind,
                if dnd { QuickState::On } else { QuickState::Off },
                if dnd {
                    "notifications go to history only"
                } else {
                    "notifications shown as toasts"
                },
            ),
            QuickKind::Dark => QuickTile::new(
                kind,
                if dark { QuickState::On } else { QuickState::Off },
                if dark {
                    "dark theme active"
                } else {
                    "light theme active"
                },
            ),
            QuickKind::Awake => QuickTile::new(kind, QuickState::Off, "no inhibitor"),
            _ => QuickTile::new(kind, QuickState::Unavailable, "reading…"),
        });
        Self {
            data: Mutex::new(Data {
                snapshot: QuickSnapshot { tiles },
                power: PowerState::default(),
                night_on: false,
                awake: None,
                toasts: Vec::new(),
                next_toast: 0,
                revision: 0,
            }),
            wake: Mutex::new(None),
            tx: Mutex::new(None),
            join: Mutex::new(None),
        }
    }
}

static GLOBAL: OnceLock<Global> = OnceLock::new();

fn global() -> &'static Global {
    GLOBAL.get_or_init(Global::new)
}

fn with_data<T>(g: &Global, f: impl FnOnce(&mut Data) -> T) -> T {
    let mut d = g.data.lock().unwrap_or_else(|e| e.into_inner());
    f(&mut d)
}

fn rev_up(d: &mut Data) {
    d.revision = d.revision.wrapping_add(1);
}

fn wake(g: &Global) {
    if let Ok(w) = g.wake.lock() {
        if let Some(fd) = w.as_ref() {
            let _ = unsafe { libc::write(fd.as_raw_fd(), [1u8].as_ptr() as *const _, 1) };
        }
    }
}

/// Give the service its wake pipe (a duplicate of the services wake pipe)
/// and start its worker thread.
pub fn init(wake: OwnedFd) {
    let g = global();
    if let Ok(mut w) = g.wake.lock() {
        *w = Some(wake);
    }
    ensure_thread(g);
}

fn ensure_thread(g: &'static Global) {
    let mut tx = g.tx.lock().unwrap_or_else(|e| e.into_inner());
    if tx.is_some() {
        return;
    }
    let (s, rx) = mpsc::channel::<Job>();
    let handle = std::thread::Builder::new()
        .name("quick".into())
        .spawn(move || quick_loop(&rx))
        .ok();
    if let Ok(mut j) = g.join.lock() {
        *j = handle;
    }
    *tx = Some(s);
}

fn send(job: Job) {
    let g = global();
    ensure_thread(g);
    let tx = g.tx.lock().ok().and_then(|t| t.clone());
    if let Some(tx) = tx {
        let _ = tx.send(job);
    }
}

/// Queue a refresh of the six tiles and the power profile (off the frame
/// thread). Call on startup and when the dashboard opens.
pub fn refresh() {
    send(Job::Refresh);
}

/// Toggle one quick control off the frame thread.
pub fn toggle(kind: QuickKind) {
    send(Job::Toggle(kind));
}

/// Queue an asynchronous power-profile refresh (off the frame thread).
pub fn request_power_refresh() {
    send(Job::PowerRefresh);
}

/// Set the power profile off the frame thread (the dashboard's Energy page).
pub fn request_power_set(profile: PowerProfile) {
    send(Job::PowerSet(profile));
}

/// The cached six-tile snapshot. Never runs a command.
pub fn snapshot() -> QuickSnapshot {
    with_data(global(), |d| d.snapshot.clone())
}

/// The cached power-profile state. Never runs a command.
pub fn power_state() -> PowerState {
    with_data(global(), |d| d.power.clone())
}

/// Changes whenever the snapshot or a local toast changes.
pub fn revision() -> u64 {
    with_data(global(), |d| d.revision)
}

/// Take the oldest pending local toast (the screenshot result).
pub fn take_toast() -> Option<QuickToast> {
    with_data(global(), |d| {
        if d.toasts.is_empty() {
            None
        } else {
            Some(d.toasts.remove(0))
        }
    })
}

/// Blocking: read `powerprofilesctl get` and `list`, update the cache and
/// return it. Used by the settings window's System page (as before, on the
/// thread that asked, not on every frame).
pub fn refresh_power() -> PowerState {
    let state = read_power_cmds();
    let g = global();
    with_data(g, |d| {
        if d.power != state {
            d.power = state.clone();
            rev_up(d);
        }
    });
    state
}

/// Blocking: run `powerprofilesctl set <profile>`. The caller refreshes.
pub fn set_power(profile: PowerProfile) -> bool {
    Command::new("powerprofilesctl")
        .args(["set", profile.key()])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

fn read_power_cmds() -> PowerState {
    let current = run_stdout("powerprofilesctl", &["get"]).and_then(|s| parse_power_get(&s));
    let choices = run_stdout("powerprofilesctl", &["list"])
        .map(|s| parse_power_list(&s))
        .unwrap_or_default();
    PowerState { current, choices }
}

/// Release the keep-awake inhibitor and stop the worker thread (pilo exit).
pub fn shutdown() {
    let Some(g) = GLOBAL.get() else {
        return;
    };
    let sent = g
        .tx
        .lock()
        .ok()
        .and_then(|t| t.as_ref().map(|tx| tx.send(Job::Quit).is_ok()))
        .unwrap_or(false);
    if sent {
        let handle = g.join.lock().ok().and_then(|mut j| j.take());
        if let Some(h) = handle {
            let _ = h.join();
        }
    }
    stop_awake(g);
}

fn quick_loop(rx: &Receiver<Job>) {
    let g = global();
    while let Ok(job) = rx.recv() {
        match job {
            Job::Quit => {
                stop_awake(g);
                wake(g);
                return;
            }
            Job::Refresh => {
                read_snapshot(g);
                let _ = refresh_power();
                wake(g);
            }
            Job::PowerRefresh => {
                let _ = refresh_power();
                wake(g);
            }
            Job::PowerSet(profile) => {
                let _ = set_power(profile);
                let _ = refresh_power();
                wake(g);
            }
            Job::Toggle(kind) => {
                do_toggle(g, kind);
                wake(g);
            }
        }
    }
    stop_awake(g);
}

fn stop_awake(g: &Global) {
    let inhib = with_data(g, |d| d.awake.take());
    if let Some(i) = inhib {
        i.stop();
    }
}

fn run_stdout(program: &str, args: &[&str]) -> Option<String> {
    let out = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    Some(super::strip_ansi(&String::from_utf8_lossy(&out.stdout)))
}

fn run_argv(argv: &[String]) -> bool {
    let Some((program, rest)) = argv.split_first() else {
        return false;
    };
    Command::new(program)
        .args(rest)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

fn read_snapshot(g: &Global) {
    let dnd = settings::dnd();
    let theme = settings::theme();
    let dark = is_dark_theme(&theme);

    let has_iwctl = has_tool("iwctl");
    let has_btctl = has_tool("bluetoothctl");
    let has_rfkill = has_tool("rfkill");
    let has_grim = has_tool("grim");
    let has_slurp = has_tool("slurp");
    let has_snip_capture = snip_capture_tool().is_some();
    let has_inhibit = has_tool("systemd-inhibit");

    let phy = if has_iwctl {
        run_stdout("iwctl", &["adapter", "list"]).and_then(|t| parse_iwd_adapter_list(&t))
    } else {
        None
    };
    let wifi_powered = phy.as_deref().and_then(|p| {
        run_stdout("iwctl", &["adapter", p, "show"]).and_then(|t| parse_iwd_adapter_show(&t))
    });
    let btctl_powered = if has_btctl {
        run_stdout("bluetoothctl", &["show"]).and_then(|t| parse_bluetooth_powered(&t))
    } else {
        None
    };
    let rfkill_blocked = if has_rfkill {
        run_stdout("rfkill", &["list"]).and_then(|t| parse_rfkill_bluetooth(&t))
    } else {
        None
    };
    let bt_blocked = match (rfkill_blocked, btctl_powered) {
        (Some(true), _) => Some(true),
        (_, Some(false)) => Some(true),
        (Some(false), Some(true)) => Some(false),
        (Some(false), None) => Some(false),
        (None, Some(true)) => Some(false),
        (None, None) => None,
    };
    let wifi_ctrl = wifi_powered.is_some();
    let bt_ctrl = bt_blocked.is_some();

    let airplane = if !wifi_ctrl && !bt_ctrl {
        let mut why = Vec::new();
        if !wifi_ctrl {
            if !has_iwctl {
                why.push("iwctl missing");
            } else if phy.is_none() {
                why.push("no Wi-Fi adapter");
            } else {
                why.push("Wi-Fi state unknown");
            }
        }
        if !bt_ctrl {
            if !has_btctl && !has_rfkill {
                why.push("rfkill missing");
            } else if !has_btctl {
                why.push("no Bluetooth controller");
            } else {
                why.push("bluetoothctl missing");
            }
        }
        if why.is_empty() {
            why.push("no radio control");
        }
        QuickTile::new(QuickKind::Airplane, QuickState::Unavailable, why.join(", "))
    } else {
        let state = airplane_state(wifi_powered, bt_blocked);
        QuickTile::new(
            QuickKind::Airplane,
            state,
            airplane_reason(wifi_powered, bt_blocked),
        )
    };

    let dnd_tile = QuickTile::new(
        QuickKind::Dnd,
        if dnd { QuickState::On } else { QuickState::Off },
        if dnd {
            "notifications go to history only"
        } else {
            "notifications shown as toasts"
        },
    );
    let dark_tile = QuickTile::new(
        QuickKind::Dark,
        if dark { QuickState::On } else { QuickState::Off },
        if dark {
            format!("dark theme: {theme}")
        } else {
            format!("light theme: {theme}")
        },
    );

    // Drop an inhibitor whose child already exited.
    let dead = with_data(g, |d| {
        if d.awake.as_mut().is_some_and(|i| !i.running()) {
            d.awake.take()
        } else {
            None
        }
    });
    if let Some(i) = dead {
        i.stop();
    }
    let awake_on = with_data(g, |d| d.awake.is_some());
    let awake_tile = if !has_inhibit {
        QuickTile::new(
            QuickKind::Awake,
            QuickState::Unavailable,
            "systemd-inhibit missing",
        )
    } else {
        QuickTile::new(
            QuickKind::Awake,
            if awake_on {
                QuickState::On
            } else {
                QuickState::Off
            },
            if awake_on {
                "screen and lid held"
            } else {
                "no inhibitor"
            },
        )
    };

    let night_ok = night_socket_available();
    let night_on = with_data(g, |d| {
        if !night_ok && d.night_on {
            d.night_on = false;
        }
        d.night_on
    });
    let night_tile = if !night_ok {
        QuickTile::new(
            QuickKind::Night,
            QuickState::Unavailable,
            "no night light setting",
        )
    } else {
        QuickTile::new(
            QuickKind::Night,
            if night_on {
                QuickState::On
            } else {
                QuickState::Off
            },
            if night_on {
                format!("warm tint {NIGHT_TEMP} K")
            } else {
                "tint off".to_string()
            },
        )
    };

    let shot_tile = if has_snip_capture || (has_grim && has_slurp) {
        QuickTile::new(QuickKind::Shot, QuickState::Off, "region screenshot")
    } else {
        let why = match (has_grim, has_slurp) {
            (false, false) => "grim/slurp missing",
            (false, true) => "grim missing",
            (true, false) => "slurp missing",
            _ => "screenshot unavailable",
        };
        QuickTile::new(QuickKind::Shot, QuickState::Unavailable, why)
    };

    let snapshot = QuickSnapshot {
        tiles: [
            airplane,
            dnd_tile,
            dark_tile,
            awake_tile,
            night_tile,
            shot_tile,
        ],
    };
    with_data(g, |d| {
        d.snapshot = snapshot;
        rev_up(d);
    });
}

fn do_toggle(g: &Global, kind: QuickKind) {
    match kind {
        QuickKind::Dnd => {
            settings::update(|s| s.dnd = !s.dnd);
            read_snapshot(g);
        }
        QuickKind::Dark => {
            let cur = settings::theme();
            let next = toggled_theme(&cur);
            settings::update(|s| s.theme = next.to_string());
            read_snapshot(g);
        }
        QuickKind::Awake => {
            let existing = with_data(g, |d| d.awake.take());
            if let Some(i) = existing {
                i.stop();
            } else if has_tool("systemd-inhibit") {
                let inhib = spawn_inhibitor();
                with_data(g, |d| d.awake = inhib);
            }
            read_snapshot(g);
        }
        QuickKind::Night => {
            let available = snapshot().tile(QuickKind::Night).available();
            if available && night_socket_available() {
                let next = !with_data(g, |d| d.night_on);
                let ok = night_commands(next)
                    .iter()
                    .all(|cmd| run_argv(cmd));
                with_data(g, |d| d.night_on = ok && next);
            }
            read_snapshot(g);
        }
        QuickKind::Airplane => {
            let tile = snapshot().tile(QuickKind::Airplane).clone();
            if tile.state.available() {
                let turning_on = !tile.on();
                let phy = if has_tool("iwctl") {
                    run_stdout("iwctl", &["adapter", "list"])
                        .and_then(|t| parse_iwd_adapter_list(&t))
                } else {
                    None
                };
                let has_btctl = has_tool("bluetoothctl");
                let has_rfkill = has_tool("rfkill");
                let cmds = airplane_commands(turning_on, phy.as_deref(), has_btctl, has_rfkill);
                for cmd in &cmds {
                    let _ = run_argv(cmd);
                }
            }
            read_snapshot(g);
        }
        QuickKind::Shot => {
            let available = snapshot().tile(QuickKind::Shot).available();
            if available {
                let g = global();
                std::thread::spawn(move || capture_screenshot(g));
            }
        }
    }
}

fn spawn_inhibitor() -> Option<Inhibitor> {
    let child = Command::new("systemd-inhibit")
        .args([
            "--what=idle:sleep:handle-lid-switch",
            "--who=pilo",
            "--why=Keep awake",
            "cat",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    // `cat` waits for EOF on stdin; pilo keeps the pipe open while awake.
    Some(Inhibitor { child })
}

fn capture_screenshot(g: &'static Global) {
    // Hand the region to the user's snip-capture (what SUPER+P runs). It
    // slurps, captures to $XDG_RUNTIME_DIR/snip and execs snip, which opens
    // the capture and copies it to the clipboard itself. It saves nothing
    // under ~/Pictures/Screenshots and a cancelled selection exits quietly,
    // so there is no file to copy and no toast to show.
    if let Some(tool) = snip_capture_tool() {
        let _ = Command::new(tool)
            .arg("area")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        return;
    }
    let Ok(out) = Command::new("slurp")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
    else {
        return;
    };
    if !out.status.success() {
        return;
    }
    let geometry = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if geometry.is_empty() {
        return;
    }
    let dir = screenshot_dir();
    let _ = std::fs::create_dir_all(&dir);
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let path = shot_path_at(&dir, secs);
    let saved = Command::new("grim")
        .args(grim_args(&geometry, &path))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    let (summary, body) = if saved {
        ("Screenshot saved".to_string(), path.display().to_string())
    } else {
        (
            "Screenshot failed".to_string(),
            "Could not save the screenshot".to_string(),
        )
    };
    push_toast(g, &summary, &body);
}

fn push_toast(g: &Global, summary: &str, body: &str) {
    with_data(g, |d| {
        let id = LOCAL_TOAST_BASE.wrapping_add(d.next_toast);
        d.next_toast = d.next_toast.wrapping_add(1);
        d.toasts.push(QuickToast {
            id,
            summary: summary.to_string(),
            body: body.to_string(),
        });
        rev_up(d);
    });
    wake(g);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sv(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn parses_iwd_adapter_and_power() {
        let list = "                                    Adapters\n--------------------------------------------------------------------------------\n  Name      Powered   Vendor\n--------------------------------------------------------------------------------\n  phy0      on        MEDIATEK Corp.\n";
        assert_eq!(parse_iwd_adapter_list(list).as_deref(), Some("phy0"));
        assert_eq!(parse_iwd_adapter_list(""), None);

        let show = "  Settable  Property           Value\n  *         Powered            on\n";
        assert_eq!(parse_iwd_adapter_show(show), Some(true));
        let off = "  Settable  Property           Value\n            Powered            off\n";
        assert_eq!(parse_iwd_adapter_show(off), Some(false));
        assert_eq!(parse_iwd_adapter_show("nothing"), None);
    }

    #[test]
    fn strips_ansi_around_iwd_output() {
        let show = "\x1b[1;90m  Settable  Property  Value\n\x1b[0m  \x1b[1;90m       *\x1b[0m  Powered            on   \n";
        assert_eq!(parse_iwd_adapter_show(show), Some(true));
        let list = "\x1b[1;90m  Name      Powered\n\x1b[0m\x1b[90m----\n\x1b[0m  phy0  on\n";
        assert_eq!(parse_iwd_adapter_list(list).as_deref(), Some("phy0"));
    }

    #[test]
    fn parses_rfkill_bluetooth_blocks() {
        let text = "0: hci0: Bluetooth\n\tSoft blocked: no\n\tHard blocked: no\n1: phy0: Wireless LAN\n\tSoft blocked: no\n\tHard blocked: no\n";
        assert_eq!(parse_rfkill_bluetooth(text), Some(false));
        let blocked = "0: hci0: Bluetooth\n\tSoft blocked: yes\n\tHard blocked: no\n";
        assert_eq!(parse_rfkill_bluetooth(blocked), Some(true));
        let wifi_only = "1: phy0: Wireless LAN\n\tSoft blocked: no\n\tHard blocked: no\n";
        assert_eq!(parse_rfkill_bluetooth(wifi_only), None);
    }

    #[test]
    fn parses_bluetooth_powered() {
        let show = "Controller 00:00:5E:00:53:01 (public)\n\tName: desktop\n\tPowered: no\n\tDiscoverable: no\n";
        assert_eq!(parse_bluetooth_powered(show), Some(false));
        let on = "Controller 00:00:5E:00:53:01 (public)\n\tPowered: yes\n";
        assert_eq!(parse_bluetooth_powered(on), Some(true));
        assert_eq!(
            parse_bluetooth_powered("No default controller available\n"),
            None
        );
    }

    #[test]
    fn airplane_state_is_on_only_when_all_controlled_radios_are_off() {
        assert_eq!(
            airplane_state(Some(true), Some(false)),
            QuickState::Off
        );
        assert_eq!(airplane_state(Some(false), Some(true)), QuickState::On);
        // One radio on is enough to be off.
        assert_eq!(airplane_state(Some(true), Some(true)), QuickState::Off);
        assert_eq!(airplane_state(Some(false), Some(false)), QuickState::Off);
        // A single controllable radio decides on its own.
        assert_eq!(airplane_state(Some(false), None), QuickState::On);
        assert_eq!(airplane_state(None, Some(true)), QuickState::On);
        assert_eq!(airplane_state(None, Some(false)), QuickState::Off);
        assert_eq!(airplane_state(None, None), QuickState::Unavailable);
    }

    #[test]
    fn airplane_commands_take_radios_down_and_back_up() {
        let off = airplane_commands(true, Some("phy0"), true, true);
        assert_eq!(
            off[0],
            sv(&["iwctl", "adapter", "phy0", "set-property", "Powered", "off"])
        );
        assert_eq!(off[1], sv(&["bluetoothctl", "power", "off"]));
        assert_eq!(off[2], sv(&["rfkill", "block", "bluetooth"]));

        let on = airplane_commands(false, Some("phy0"), true, true);
        assert_eq!(
            on[0],
            sv(&["iwctl", "adapter", "phy0", "set-property", "Powered", "on"])
        );
        assert_eq!(on[1], sv(&["rfkill", "unblock", "bluetooth"]));
        assert_eq!(on[2], sv(&["bluetoothctl", "power", "on"]));

        // No iwd adapter: only Bluetooth is touched.
        let only_bt = airplane_commands(true, None, false, true);
        assert_eq!(only_bt, vec![sv(&["rfkill", "block", "bluetooth"])]);
        let only_rfkill = airplane_commands(false, None, false, true);
        assert_eq!(only_rfkill, vec![sv(&["rfkill", "unblock", "bluetooth"])]);
    }

    #[test]
    fn night_light_uses_hyprsunset_socket() {
        let p = night_socket_path(Path::new("/run/user/1000"), "sig");
        assert_eq!(
            p,
            PathBuf::from("/run/user/1000/hypr/sig/.hyprsunset.sock")
        );
        let on = night_commands(true);
        assert_eq!(
            on[0],
            sv(&[
                "hyprctl",
                "hyprsunset",
                "temperature",
                &NIGHT_TEMP.to_string()
            ])
        );
        let off = night_commands(false);
        assert_eq!(off[0], sv(&["hyprctl", "hyprsunset", "identity"]));
    }

    #[test]
    fn parses_power_profile_output() {
        assert_eq!(parse_power_get("balanced\n"), Some(PowerProfile::Balanced));
        assert_eq!(parse_power_get(" power-saver "), Some(PowerProfile::PowerSaver));
        assert_eq!(parse_power_get("unknown"), None);
        let list = "  performance:\n    CpuDriver:\tamd_pstate\n\n* balanced:\n    CpuDriver:\tamd_pstate\n\n  power-saver:\n    CpuDriver:\tamd_pstate\n";
        assert_eq!(
            parse_power_list(list),
            vec![
                PowerProfile::PowerSaver,
                PowerProfile::Balanced,
                PowerProfile::Performance
            ]
        );
        assert_eq!(parse_power_list("nothing here"), Vec::new());
        assert_eq!(PowerProfile::from_key("performance"), Some(PowerProfile::Performance));
        assert_eq!(PowerProfile::Balanced.key(), "balanced");
        assert_eq!(PowerProfile::PowerSaver.title(), "Power-saver");
    }

    #[test]
    fn dark_theme_toggles_between_paired_or_default_schemes() {
        // The paired family round-trips through its own light scheme.
        assert_eq!(toggled_theme("vague"), "vague-light");
        assert_eq!(toggled_theme("vague-light"), "vague");
        assert!(is_dark_theme("vague"));
        assert!(!is_dark_theme("vague-light"));

        // An unpaired dark theme goes to the default light theme and back to
        // the default dark one.
        assert_eq!(toggled_theme("gruvbox"), config::THEME_LIGHT);
        assert_eq!(toggled_theme(config::THEME_LIGHT), config::THEME);
        for s in &config::THEMES {
            assert_eq!(is_dark_theme(s.id), s.dark, "{}", s.id);
            let next = toggled_theme(s.id);
            assert_ne!(is_dark_theme(next), s.dark, "{} toggles polarity", s.id);
        }

        // A custom paired family is preferred over the default pair.
        let mut dark = config::VAGUE;
        dark.id = "family-dark";
        dark.pair = "family-light";
        let mut light = config::VAGUE_LIGHT;
        light.id = "family-light";
        light.pair = "family-dark";
        let themes = [dark, light];
        assert_eq!(toggled_theme_in("family-dark", &themes), "family-light");
        assert_eq!(toggled_theme_in("family-light", &themes), "family-dark");
        // An unpaired light theme falls back to the default dark.
        let mut lone = config::VAGUE_LIGHT;
        lone.id = "lone-light";
        lone.pair = "";
        let themes = [dark, lone];
        assert_eq!(toggled_theme_in("lone-light", &themes), config::THEME);
    }

    #[test]
    fn finds_tools_on_the_search_path() {
        assert_eq!(
            path_candidates("grim", "/usr/bin:/bin:/usr/local/bin"),
            vec![
                PathBuf::from("/usr/bin/grim"),
                PathBuf::from("/bin/grim"),
                PathBuf::from("/usr/local/bin/grim"),
            ]
        );
        assert_eq!(path_candidates("grim", ""), Vec::<PathBuf>::new());
        // /bin/sh exists and is executable on this system.
        assert!(tool_in_path("sh", "/bin").is_some());
        assert!(tool_in_path("definitely-not-a-tool-xyz", "/bin").is_none());
    }

    #[test]
    fn snip_capture_is_looked_up_on_path_then_in_local_bin() {
        let home = Path::new("/home/u");
        let c = snip_capture_candidates("/usr/bin:/bin", Some(home));
        assert_eq!(
            c,
            vec![
                PathBuf::from("/usr/bin/snip-capture"),
                PathBuf::from("/bin/snip-capture"),
                PathBuf::from("/home/u/.local/bin/snip-capture"),
            ]
        );
        // No duplicate when ~/.local/bin is already on PATH.
        let c = snip_capture_candidates("/home/u/.local/bin:/usr/bin", Some(home));
        assert_eq!(
            c,
            vec![
                PathBuf::from("/home/u/.local/bin/snip-capture"),
                PathBuf::from("/usr/bin/snip-capture"),
            ]
        );
        assert_eq!(
            snip_capture_candidates("", None),
            Vec::<PathBuf>::new()
        );
    }

    #[test]
    fn screenshot_names_are_timestamped_and_grim_gets_the_region() {
        assert_eq!(
            shot_timestamp(2026, 12, 18, 9, 5, 7),
            "Screenshot_2026-12-18_09-05-07.png"
        );
        let args = grim_args(" 10,20 300x200 \n", Path::new("/home/u/Pictures/Screenshots/a.png"));
        assert_eq!(
            args,
            sv(&[
                "-g",
                "10,20 300x200",
                "/home/u/Pictures/Screenshots/a.png"
            ])
        );
    }
}
