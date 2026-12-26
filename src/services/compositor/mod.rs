//! Compositor state from Hyprland's IPC sockets.
//!
//! `.socket2.sock` carries event lines; after a burst we re-query the JSON
//! state on `.socket.sock` (one query per drained batch, as xiq does). The
//! worker wakes the UI through a pipe.

use std::collections::HashSet;
use std::io::{BufRead, BufReader, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::Value;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Client {
    pub address: String,
    pub class: String,
    pub title: String,
    pub workspace: i32,
    /// Workspace name: named workspaces all report id 0, so their windows are
    /// only distinguishable by this.
    pub workspace_name: String,
    pub monitor: String,
    /// Hyprland gives the client its monitor *id* (a number), not the name.
    pub monitor_id: i64,
    pub mapped: bool,
    pub hidden: bool,
    pub floating: bool,
    /// Hyprland's fullscreen state: 0 none, 1 maximised, 2 fullscreen,
    /// 3 both. A non-zero value means the window covers its output.
    pub fullscreen: i32,
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    pub pid: i32,
    /// `focusHistoryID`: 0 is the window focused last, higher is longer ago.
    pub focus_history: i32,
}

impl Client {
    pub fn app_name(&self) -> &str {
        if self.class.is_empty() {
            &self.title
        } else {
            &self.class
        }
    }

    /// Whether this client sits on the workspace `m` is showing. Hyprland's
    /// `mapped`, `hidden` and `visible` flags stay true for a window on a
    /// background workspace, and for a special workspace the monitor is not
    /// showing, so "on screen" is a workspace question.
    pub fn shown_on(&self, m: &Monitor) -> bool {
        // The default special workspace is named just "special"; the others
        // are "special:<name>" (the same test Workspace::special makes).
        if self.workspace_name.starts_with("special") {
            return m.special_workspace == self.workspace_name;
        }
        if !self.workspace_name.is_empty() {
            return m.active_workspace_name == self.workspace_name;
        }
        self.workspace > 0 && m.active_workspace == self.workspace
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Workspace {
    pub id: i32,
    pub name: String,
    pub monitor: String,
    pub active: bool,
    pub urgent: bool,
    pub windows: usize,
    /// A special (scratchpad) workspace, which the switcher leaves out.
    pub special: bool,
}

impl Workspace {
    /// Whether `c` lives in this workspace. Hyprland gives named workspaces no
    /// id at all (they all read as 0), so those are told apart by name.
    pub fn holds(&self, c: &Client) -> bool {
        c.workspace == self.id && (self.id > 0 || c.workspace_name == self.name)
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Monitor {
    pub id: i64,
    pub name: String,
    pub description: String,
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    pub refresh: f32,
    pub scale: f32,
    pub focused: bool,
    pub active_workspace: i32,
    /// Name of the active workspace: numeric workspaces are named "1", named
    /// ones keep their name (their JSON carries no id).
    pub active_workspace_name: String,
    /// The special workspace this monitor shows right now ("special:name"),
    /// empty when it shows none. Only that special workspace's windows are on
    /// screen; the others stay mapped and not hidden.
    pub special_workspace: String,
    pub disabled: bool,
    /// "2560x1440@59.95Hz" strings from hyprctl.
    pub modes: Vec<String>,
}

/// The name of the monitor with `id`, as Hyprland's workspaces name it. A
/// client reports its monitor as a number, so this is how a window's row gets
/// the same name the workspace switcher compares.
pub fn monitor_name(monitors: &[Monitor], id: i64) -> &str {
    monitors
        .iter()
        .find(|m| m.id == id)
        .map_or("", |m| m.name.as_str())
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct CompState {
    pub workspaces: Vec<Workspace>,
    pub clients: Vec<Client>,
    pub monitors: Vec<Monitor>,
    pub active: Option<String>,
    pub focused_monitor: Option<String>,
    /// Addresses of the windows that asked for attention and have not been
    /// seen since. Hyprland only announces this (no `-j` listing carries it),
    /// so it is built from the events and kept across queries.
    pub urgent: HashSet<String>,
}

impl CompState {
    /// One socket2 line, `name>>data`; the addresses there come without "0x".
    fn urgency_event(&mut self, line: &str) {
        let Some((name, data)) = line.trim_end().split_once(">>") else {
            return;
        };
        let address = format!("0x{data}");
        match name {
            "urgent" => {
                self.urgent.insert(address);
            }
            "activewindowv2" | "closewindow" => {
                self.urgent.remove(&address);
            }
            _ => {}
        }
    }

    /// Mark the workspaces holding an urgent window. A window on a workspace
    /// some monitor shows has been seen, so it stops being urgent: otherwise
    /// it would turn red again on leaving.
    fn settle_urgency(&mut self) {
        let Self {
            urgent,
            clients,
            monitors,
            workspaces,
            ..
        } = self;
        for c in clients.iter() {
            if monitors.iter().any(|m| !m.disabled && c.shown_on(m)) {
                urgent.remove(&c.address);
            }
        }
        for w in workspaces {
            w.urgent = clients
                .iter()
                .any(|c| urgent.contains(&c.address) && w.holds(c));
        }
    }

    /// A visible window covering `monitor` completely: a wallpaper change
    /// behind it is invisible, so it is worth holding until the window is
    /// gone. Only a window on the workspace the monitor shows counts: a
    /// background workspace or a special one the monitor is not showing is
    /// still mapped (and not `hidden`), but nobody sees it. Clients carry the
    /// monitor *id*, so the name is resolved through `monitors`.
    pub fn fullscreen_on(&self, monitor: &str) -> bool {
        if monitor.is_empty() {
            return false;
        }
        let mon = self.monitors.iter().find(|m| m.name == monitor);
        let id = mon.map(|m| m.id);
        self.clients.iter().any(|c| {
            (c.monitor == monitor || id == Some(c.monitor_id))
                && c.mapped
                && !c.hidden
                && c.fullscreen != 0
                && mon.is_some_and(|m| c.shown_on(m))
        })
    }

    pub fn workspace_on(&self, monitor: &str) -> Option<i32> {
        self.monitors
            .iter()
            .find(|m| m.name == monitor)
            .map(|m| m.active_workspace)
    }

    /// The selector a dispatcher needs for the workspace shown on `monitor`:
    /// a number for numbered workspaces, `name:<name>` for named ones (which
    /// have no id in Hyprland's JSON).
    pub fn active_workspace_selector(&self, monitor: &str) -> Option<String> {
        let m = self.monitors.iter().find(|m| m.name == monitor)?;
        if m.active_workspace_name.is_empty() {
            return None;
        }
        Some(workspace_selector(
            m.active_workspace,
            &m.active_workspace_name,
        ))
    }
}

/// The workspace selector Hyprland's Lua dispatchers take.
pub fn workspace_selector(id: i32, name: &str) -> String {
    if id > 0 {
        id.to_string()
    } else {
        format!("name:{name}")
    }
}

pub struct Backend {
    pub state: Arc<Mutex<CompState>>,
    pub fd: OwnedFd,
    /// A second handle on the event socket, to end the reader on drop.
    events: UnixStream,
    /// A second handle on the wake pipe's write end, for `refresh_soon`.
    wake: OwnedFd,
}

impl Backend {
    /// Re-read the compositor off the UI thread shortly from now and wake the
    /// loop. A monitor move sends no event line of its own, so without this
    /// the state would stay stale until some other event arrived.
    pub fn refresh_soon(&self) {
        let Ok(wake) = self.wake.try_clone() else {
            return;
        };
        let state = self.state.clone();
        let _ = std::thread::Builder::new()
            .name("hyprland-refresh".into())
            .spawn(move || {
                std::thread::sleep(Duration::from_millis(120));
                query(&state);
                let _ = unsafe { libc::write(wake.as_raw_fd(), [1u8].as_ptr() as *const _, 1) };
            });
    }
}

impl Drop for Backend {
    fn drop(&mut self) {
        let _ = self.events.shutdown(std::net::Shutdown::Both);
    }
}

/// Wake pipe: write a byte, the UI's poll() sees the read end readable.
fn wake_pipe() -> (OwnedFd, OwnedFd) {
    let mut fds = [0i32; 2];
    unsafe {
        libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC | libc::O_NONBLOCK);
        (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1]))
    }
}

pub fn detect() -> Option<Backend> {
    let sig = std::env::var("HYPRLAND_INSTANCE_SIGNATURE").ok()?;
    let runtime = std::env::var("XDG_RUNTIME_DIR")
        .unwrap_or_else(|_| format!("/run/user/{}", unsafe { libc::getuid() }));
    let dir = PathBuf::from(runtime).join("hypr").join(&sig);
    let event_path = dir.join(".socket2.sock");
    if !event_path.exists() {
        eprintln!(
            "pilo: Hyprland socket2 not found at {}",
            event_path.display()
        );
        return None;
    }
    let stream = match UnixStream::connect(&event_path) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("pilo: cannot connect to {}: {e}", event_path.display());
            return None;
        }
    };
    let events = stream.try_clone().ok()?;

    let state = Arc::new(Mutex::new(CompState::default()));
    let (read, write) = wake_pipe();

    let wake_for_refresh = write.try_clone().ok()?;
    let st = state.clone();
    // Prime the state before the first frame.
    query(&st);
    std::thread::Builder::new()
        .name("hyprland".into())
        .spawn(move || run(stream, st, write))
        .ok()?;

    Some(Backend {
        state,
        fd: read,
        events,
        wake: wake_for_refresh,
    })
}

/// Whether an event line is a screencast one (`screencast>>`, `screencastv2>>`):
/// one per screen copy by any client, saying nothing about windows.
fn is_screencast_event(line: &[u8]) -> bool {
    line.starts_with(b"screencast")
}

/// The events are queried for once the socket has been quiet this long.
const QUIET: Duration = Duration::from_millis(60);
/// A stream that never goes quiet (a title rewritten every few ms, screencast
/// events) is queried this long after its first unqueried event.
const MAX_WAIT: Duration = Duration::from_millis(150);

/// When to re-query after events: the end of a burst, but never later than
/// [`MAX_WAIT`] after its first event. Nothing is due while idle.
#[derive(Default)]
struct Pending {
    /// The first and the latest event not yet queried for.
    since: Option<(Instant, Instant)>,
}

impl Pending {
    fn event(&mut self, now: Instant) {
        let first = self.since.map_or(now, |(first, _)| first);
        self.since = Some((first, now));
    }

    /// How long until a query is due; `None` while there is nothing to query.
    fn wait(&self, now: Instant) -> Option<Duration> {
        let (first, latest) = self.since?;
        Some(
            (latest + QUIET)
                .min(first + MAX_WAIT)
                .saturating_duration_since(now),
        )
    }

    fn take_due(&mut self, now: Instant) -> bool {
        let due = self.wait(now) == Some(Duration::ZERO);
        if due {
            self.since = None;
        }
        due
    }
}

fn run(stream: UnixStream, state: Arc<Mutex<CompState>>, wake: OwnedFd) {
    let mut reader = BufReader::new(stream);
    // Bytes, not a String: a read that times out mid-line keeps what it has,
    // even when it stops inside a character.
    let mut line = Vec::new();
    let mut pending = Pending::default();
    loop {
        if pending.take_due(Instant::now()) {
            query(&state);
            let _ = unsafe { libc::write(wake.as_raw_fd(), [1u8].as_ptr() as *const _, 1) };
        }
        // No timeout while idle. A zero one is refused, hence the floor.
        let timeout = pending
            .wait(Instant::now())
            .map(|d| d.max(Duration::from_millis(1)));
        let _ = reader.get_ref().set_read_timeout(timeout);
        match reader.read_until(b'\n', &mut line) {
            Ok(0) => break,
            Ok(_) => {
                let screencast = is_screencast_event(&line);
                if let Ok(mut s) = state.lock() {
                    s.urgency_event(&String::from_utf8_lossy(&line));
                }
                line.clear();
                // Every screencopy capture (`screencast>>`, `screencastv2>>`)
                // is one screencast event, so at ~30 a second per output they
                // would keep the query running; they say nothing about windows
                // or workspaces.
                if !screencast {
                    pending.event(Instant::now());
                }
            }
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock
                        | std::io::ErrorKind::TimedOut
                        | std::io::ErrorKind::Interrupted
                ) => {}
            Err(_) => break,
        }
    }
}

fn hypr_json(args: &[&str]) -> Option<Value> {
    let out = Command::new("hyprctl")
        .args(args)
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    serde_json::from_slice(&out.stdout).ok()
}

/// Every monitor's name, the workspace selector it shows right now and the
/// special workspace it has open (empty when none).
///
/// Read live rather than from [`CompState`]: the picker's restore must put
/// back what the monitor really showed, and a polled copy can be a second
/// old right when the user has just switched.
pub fn monitor_screens() -> Option<Vec<(String, String, String)>> {
    let Value::Array(ms) = hypr_json(&["-j", "monitors", "all"])? else {
        return None;
    };
    Some(
        ms.iter()
            .filter_map(|m| {
                let name = m["name"].as_str()?;
                let ws_name = m["activeWorkspace"]["name"].as_str().unwrap_or_default();
                let id = m["activeWorkspace"]["id"].as_i64().unwrap_or(0) as i32;
                if ws_name.is_empty() && id == 0 {
                    return None;
                }
                Some((
                    name.to_string(),
                    workspace_selector(id, ws_name),
                    m["specialWorkspace"]["name"]
                        .as_str()
                        .unwrap_or_default()
                        .to_string(),
                ))
            })
            .collect(),
    )
}

/// The workspace a monitor shows, as the selector a dispatcher takes, and the
/// special workspace it already has open (empty when none).
pub fn monitor_screen(name: &str) -> Option<(String, String)> {
    monitor_screens()?
        .into_iter()
        .find(|(m, _, _)| m == name)
        .map(|(_, ws, special)| (ws, special))
}

/// The lowest numbered workspace that already belongs to `monitor`: where a
/// monitor the picker left on its empty workspace goes back to.
pub fn first_normal_workspace(monitor: &str) -> Option<String> {
    let Value::Array(ws) = hypr_json(&["-j", "workspaces"])? else {
        return None;
    };
    lowest_normal(&Value::Array(ws), monitor)
}

/// [`first_normal_workspace`]'s rule, over a `hyprctl -j workspaces` listing:
/// the lowest positive id on that monitor (named and special workspaces have
/// negative ids, so they are never where a monitor goes back to).
fn lowest_normal(listing: &Value, monitor: &str) -> Option<String> {
    let Value::Array(ws) = listing else {
        return None;
    };
    ws.iter()
        .filter(|w| w["monitor"].as_str() == Some(monitor))
        .filter_map(|w| w["id"].as_i64())
        .filter(|id| *id > 0)
        .min()
        .map(|id| id.to_string())
}

fn query(state: &Arc<Mutex<CompState>>) {
    let workspaces = hypr_json(&["-j", "workspaces"]);
    let clients = hypr_json(&["-j", "clients"]);
    let monitors = hypr_json(&["-j", "monitors", "all"]);
    let active = hypr_json(&["-j", "activewindow"]);
    let mut next = CompState::default();

    if let Some(Value::Array(ms)) = monitors {
        for m in ms {
            let scale = m["scale"].as_f64().unwrap_or(1.0) as f32;
            let modes = m["availableModes"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(|v| v.as_str())
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default();
            next.monitors.push(Monitor {
                id: m["id"].as_i64().unwrap_or(-1),
                name: m["name"].as_str().unwrap_or("").to_string(),
                description: m["description"].as_str().unwrap_or("").to_string(),
                x: m["x"].as_i64().unwrap_or(0) as i32,
                y: m["y"].as_i64().unwrap_or(0) as i32,
                w: m["width"].as_i64().unwrap_or(0) as i32,
                h: m["height"].as_i64().unwrap_or(0) as i32,
                refresh: m["refreshRate"].as_f64().unwrap_or(0.0) as f32,
                scale,
                focused: m["focused"].as_bool().unwrap_or(false),
                active_workspace: m["activeWorkspace"]["id"].as_i64().unwrap_or(0) as i32,
                active_workspace_name: m["activeWorkspace"]["name"]
                    .as_str()
                    .unwrap_or("")
                    .to_string(),
                special_workspace: m["specialWorkspace"]["name"]
                    .as_str()
                    .unwrap_or("")
                    .to_string(),
                disabled: m["disabled"].as_bool().unwrap_or(false),
                modes,
            });
        }
    }
    for m in &next.monitors {
        if m.focused {
            next.focused_monitor = Some(m.name.clone());
        }
    }

    if let Some(Value::Array(ws)) = workspaces {
        // A workspace is active when the monitor showing it names it; named
        // workspaces share id 0 and have no id at all in Hyprland's JSON.
        let active_names: Vec<String> = next
            .monitors
            .iter()
            .filter(|m| !m.disabled)
            .map(|m| m.active_workspace_name.clone())
            .filter(|n| !n.is_empty())
            .collect();
        for w in ws {
            let id = w["id"].as_i64().unwrap_or(0) as i32;
            let name = w["name"].as_str().unwrap_or("").to_string();
            next.workspaces.push(Workspace {
                special: w["type"].as_str() == Some("special") || name.starts_with("special"),
                id,
                active: active_names.contains(&name),
                name,
                monitor: w["monitor"].as_str().unwrap_or("").to_string(),
                urgent: false,
                windows: w["windows"].as_u64().unwrap_or(0) as usize,
            });
        }
    }

    if let Some(Value::Array(cs)) = clients {
        for c in cs {
            let monitor_id = c["monitor"].as_i64().unwrap_or(-1);
            // Hyprland reports a client's monitor as an id; keep a string
            // too, in case an older compositor reports the name directly.
            let monitor = c["monitor"]
                .as_str()
                .map(str::to_string)
                .unwrap_or_else(|| monitor_name(&next.monitors, monitor_id).to_string());
            next.clients.push(Client {
                address: c["address"].as_str().unwrap_or("").to_string(),
                class: c["class"].as_str().unwrap_or("").to_string(),
                title: c["title"].as_str().unwrap_or("").to_string(),
                workspace: c["workspace"]["id"].as_i64().unwrap_or(0) as i32,
                workspace_name: c["workspace"]["name"].as_str().unwrap_or("").to_string(),
                monitor,
                monitor_id,
                mapped: c["mapped"].as_bool().unwrap_or(true),
                hidden: c["hidden"].as_bool().unwrap_or(false),
                floating: c["floating"].as_bool().unwrap_or(false),
                fullscreen: c["fullscreen"]
                    .as_i64()
                    .unwrap_or(0)
                    .max(c["fullscreenClient"].as_i64().unwrap_or(0))
                    as i32,
                x: c["at"][0].as_i64().unwrap_or(0) as i32,
                y: c["at"][1].as_i64().unwrap_or(0) as i32,
                w: c["size"][0].as_i64().unwrap_or(0) as i32,
                h: c["size"][1].as_i64().unwrap_or(0) as i32,
                pid: c["pid"].as_i64().unwrap_or(0) as i32,
                focus_history: c["focusHistoryID"].as_i64().unwrap_or(i64::from(i32::MAX)) as i32,
            });
        }
    }

    // Mark occupied workspaces and count windows.
    for w in &mut next.workspaces {
        w.windows = next
            .clients
            .iter()
            .filter(|c| w.holds(c) && c.mapped)
            .count();
    }

    if let Some(Value::Object(a)) = active {
        if let Some(addr) = a.get("address").and_then(Value::as_str) {
            if !addr.is_empty() {
                next.active = Some(addr.to_string());
            }
        }
    }

    if let Ok(mut s) = state.lock() {
        // Taken under the lock: events keep arriving during a query.
        next.urgent = std::mem::take(&mut s.urgent);
        next.settle_urgency();
        *s = next;
    }
}

/// Run a Lua dispatcher through hyprctl (Hyprland 0.56+ rejects the classic
/// dispatcher syntax).
pub fn dispatch(expr: String) {
    let _ = Command::new("hyprctl")
        .arg("dispatch")
        .arg(expr)
        .stderr(Stdio::null())
        .status();
}

pub fn focus_workspace(id: i32) {
    focus_workspace_sel(&id.to_string());
}

/// Focus a workspace by selector (a number or `name:<name>`).
pub fn focus_workspace_sel(selector: &str) {
    dispatch(format!("hl.dsp.focus({{ workspace = {selector:?} }})"));
}

/// Move a workspace to `monitor` and focus it there. The Lua
/// `hl.dsp.workspace.move` dispatcher only moves; the focus dispatcher then
/// raises the workspace (now on the target monitor).
pub fn move_workspace_to_monitor(selector: &str, monitor: &str) {
    dispatch(format!(
        "hl.dsp.workspace.move({{ workspace = {selector:?}, monitor = {monitor:?} }})"
    ));
    focus_workspace_sel(selector);
}

/// Bring workspace `selector` to `monitor`, send the workspace it replaces
/// (`old`) back to `old_monitor`, and focus the selected one there.
/// Hyprland's `workspace.move` does not swap on its own: without the second
/// move the invoking monitor keeps both workspaces and the other monitor is
/// left on a new empty one. Focusing the old workspace first makes it the
/// visible one on its monitor; the last focus keeps the selection on the
/// invoking screen.
pub fn swap_workspace_into(selector: &str, monitor: &str, old: &str, old_monitor: &str) {
    dispatch(format!(
        "hl.dsp.workspace.move({{ workspace = {selector:?}, monitor = {monitor:?} }})"
    ));
    dispatch(format!(
        "hl.dsp.workspace.move({{ workspace = {old:?}, monitor = {old_monitor:?} }})"
    ));
    focus_workspace_sel(old);
    focus_workspace_sel(selector);
}

pub fn focus_window(addr: &str) {
    dispatch(format!("hl.dsp.focus({{ window = \"address:{addr}\" }})"));
}

/// Move one window to workspace `selector` without following it: the focused
/// workspace, the active window and the monitor layout stay as they are.
pub fn move_window_to_workspace(addr: &str, selector: &str) {
    dispatch(format!(
        "hl.dsp.window.move({{ window = \"address:{addr}\", workspace = {selector:?}, follow = false }})"
    ));
}

/// Swap two windows in place: Hyprland exchanges their places in the tiling
/// layout tree, so the rest of the layout stays where it is. Both windows
/// keep their workspace.
pub fn swap_windows(addr: &str, other: &str) {
    dispatch(format!(
        "hl.dsp.window.swap({{ window = \"address:{addr}\", with = \"address:{other}\" }})"
    ));
}

/// Log out of Hyprland (the Lua dispatcher; the classic form is rejected).
pub fn exit_session() {
    dispatch("hl.dsp.exit()".into());
}

/// Lock the session: ask logind to lock it (`loginctl lock-session`), the
/// signal a lock screen listens for. Hyprland 0.57.2 has no lock dispatcher
/// here (`hl.dsp` lists neither `hyprlock` nor `lock`), so this is the
/// supported way; nothing happens while no lock screen is running.
pub fn lock_session() {
    // This session when its id is known, else every session of the user.
    let mut cmd = Command::new("loginctl");
    match std::env::var("XDG_SESSION_ID") {
        Ok(id) if !id.is_empty() => cmd.args(["lock-session", &id]),
        _ => cmd.arg("lock-sessions"),
    };
    let _ = cmd
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .stdin(Stdio::null())
        .spawn();
}

pub fn close_window(addr: &str) {
    dispatch(format!(
        "hl.dsp.window.close({{ window = \"address:{addr}\" }})"
    ));
}

/// `hyprctl keyword` still uses the legacy parser; `eval` is for config.
pub fn eval(expr: String) {
    let _ = Command::new("hyprctl")
        .arg("eval")
        .arg(expr)
        .stderr(Stdio::null())
        .status();
}

#[allow(dead_code)]
pub fn write_line(stream: &mut std::os::unix::net::UnixStream, s: &str) -> std::io::Result<()> {
    stream.write_all(s.as_bytes())?;
    stream.write_all(b"\n")
}

#[cfg(test)]
mod tests {
    #[test]
    fn screencast_events_are_told_from_the_rest() {
        use super::is_screencast_event;
        assert!(is_screencast_event(b"screencast>>1,monitor\n"));
        assert!(is_screencast_event(b"screencastv2>>1,monitor,WAYLAND-1,0\n"));
        assert!(!is_screencast_event(b"activewindowv2>>address\n"));
        assert!(!is_screencast_event(b"\n"));
    }

    use super::*;

    fn state() -> CompState {
        let m = |id: i64, name: &str| Monitor {
            id,
            name: name.into(),
            active_workspace: 1,
            active_workspace_name: "1".into(),
            ..Default::default()
        };
        let c = |monitor_id: i64, fullscreen: i32, mapped: bool| Client {
            monitor_id,
            workspace: 1,
            workspace_name: "1".into(),
            fullscreen,
            mapped,
            ..Default::default()
        };
        CompState {
            monitors: vec![m(0, "DP-1"), m(2, "DP-2")],
            clients: vec![c(0, 0, true), c(2, 2, true), c(2, 3, false)],
            ..Default::default()
        }
    }

    #[test]
    fn a_fullscreen_client_holds_only_its_own_output() {
        let s = state();
        assert!(!s.fullscreen_on("DP-1"));
        assert!(s.fullscreen_on("DP-2"));
        assert!(!s.fullscreen_on("HDMI-A-1"));
        assert!(!s.fullscreen_on(""), "no name, no hold");
    }

    #[test]
    fn an_unmapped_fullscreen_client_does_not_hold() {
        let mut s = state();
        s.clients[1].mapped = false;
        assert!(!s.fullscreen_on("DP-2"));
    }

    #[test]
    fn a_hidden_fullscreen_client_does_not_hold() {
        let mut s = state();
        s.clients[1].hidden = true;
        assert!(!s.fullscreen_on("DP-2"), "hidden means not rendered");
    }

    #[test]
    fn a_fullscreen_client_on_a_background_workspace_does_not_hold() {
        let mut s = state();
        s.clients[1].workspace = 2;
        s.clients[1].workspace_name = "2".into();
        assert!(!s.fullscreen_on("DP-2"), "nobody sees that workspace");
    }

    #[test]
    fn a_fullscreen_client_on_a_special_workspace_holds_only_while_shown() {
        let mut s = state();
        s.clients[1].workspace = 0;
        s.clients[1].workspace_name = "special:minimized".into();
        assert!(!s.fullscreen_on("DP-2"), "the monitor shows no special");
        s.monitors[1].special_workspace = "special:minimized".into();
        assert!(s.fullscreen_on("DP-2"), "the special workspace is shown");
    }

    #[test]
    fn a_fullscreen_client_on_the_default_special_workspace_holds_while_shown() {
        let mut s = state();
        s.clients[1].workspace = 0;
        s.clients[1].workspace_name = "special".into();
        assert!(!s.fullscreen_on("DP-2"), "the monitor shows no special");
        s.monitors[1].special_workspace = "special".into();
        assert!(
            s.fullscreen_on("DP-2"),
            "the default special workspace is shown"
        );
    }

    #[test]
    fn a_clients_monitor_id_resolves_to_the_monitors_name() {
        let s = state();
        assert_eq!(monitor_name(&s.monitors, 0), "DP-1");
        assert_eq!(monitor_name(&s.monitors, 2), "DP-2");
        assert_eq!(monitor_name(&s.monitors, 99), "", "unknown id, no name");
    }

    #[test]
    fn the_first_normal_workspace_is_the_lowest_numbered_one_it_owns() {
        // Shaped like `hyprctl -j workspaces`: named and special workspaces
        // carry negative ids and never count.
        let listing = serde_json::json!([
            { "id": 5, "name": "5", "monitor": "DP-1" },
            { "id": 3, "name": "3", "monitor": "DP-1" },
            { "id": -98, "name": "pilo-picker", "monitor": "DP-1" },
            { "id": 1, "name": "1", "monitor": "DP-2" },
            { "id": 2, "name": "2" }
        ]);
        assert_eq!(lowest_normal(&listing, "DP-1").as_deref(), Some("3"));
        assert_eq!(
            lowest_normal(&listing, "DP-3"),
            None,
            "an unplugged monitor owns nothing: the caller falls back to 1"
        );
        assert_eq!(
            lowest_normal(&serde_json::json!({ "not": "a list" }), "DP-1"),
            None
        );
    }

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    /// Feed events `every` ms apart for `total` ms, returning when queries ran.
    fn queries(every: u64, total: u64) -> Vec<u64> {
        let start = Instant::now();
        let mut p = Pending::default();
        let mut ran = Vec::new();
        for t in 0..total {
            if p.take_due(start + ms(t)) {
                ran.push(t);
            }
            if t % every == 0 {
                p.event(start + ms(t));
            }
        }
        ran
    }

    #[test]
    fn an_idle_listener_waits_for_nothing() {
        let mut p = Pending::default();
        assert_eq!(p.wait(Instant::now()), None);
        assert!(!p.take_due(Instant::now()));
    }

    #[test]
    fn a_burst_is_queried_once_after_it_goes_quiet() {
        let start = Instant::now();
        let mut p = Pending::default();
        for t in [0, 5, 10] {
            p.event(start + ms(t));
        }
        assert!(!p.take_due(start + ms(69)));
        assert!(p.take_due(start + ms(70)));
        assert_eq!(p.wait(start + ms(70)), None, "and not again");
    }

    #[test]
    fn a_constant_stream_is_queried_at_the_maximum_wait() {
        assert_eq!(queries(30, 500), [150, 300, 450]);
        let ran = queries(1, 1000);
        assert_eq!(ran.len(), 6, "not once per event: {ran:?}");
    }

    /// Workspace 1 is shown on DP-1; "a" and "b" are on 2 and 3.
    fn urgent_state() -> CompState {
        let w = |id: i32| Workspace {
            id,
            name: id.to_string(),
            ..Default::default()
        };
        let c = |address: &str, workspace: i32| Client {
            address: address.into(),
            workspace,
            workspace_name: workspace.to_string(),
            ..Default::default()
        };
        CompState {
            workspaces: vec![w(1), w(2), w(3)],
            clients: vec![c("0xa", 2), c("0xb", 3)],
            monitors: state().monitors,
            ..Default::default()
        }
    }

    fn urgent_ids(s: &mut CompState) -> Vec<i32> {
        s.settle_urgency();
        s.workspaces
            .iter()
            .filter(|w| w.urgent)
            .map(|w| w.id)
            .collect()
    }

    #[test]
    fn an_urgent_window_marks_its_workspace_until_focused_or_closed() {
        for end in ["activewindowv2>>a\n", "closewindow>>a\n"] {
            let mut s = urgent_state();
            s.urgency_event("urgent>>a\n");
            assert_eq!(urgent_ids(&mut s), [2]);
            assert_eq!(urgent_ids(&mut s), [2], "and survives a re-query");
            s.urgency_event("activewindowv2>>b\n");
            assert_eq!(urgent_ids(&mut s), [2], "another window's focus");
            s.urgency_event(end);
            assert_eq!(urgent_ids(&mut s), [0; 0], "{end}");
        }
    }

    #[test]
    fn urgency_follows_a_moved_window() {
        let mut s = urgent_state();
        s.urgency_event("urgent>>a");
        s.clients[0].workspace = 3;
        s.clients[0].workspace_name = "3".into();
        assert_eq!(urgent_ids(&mut s), [3]);
    }

    #[test]
    fn a_window_on_a_shown_workspace_leaves_no_mark_behind() {
        let mut s = urgent_state();
        s.urgency_event("urgent>>a");
        s.monitors[0].active_workspace = 2;
        s.monitors[0].active_workspace_name = "2".into();
        assert_eq!(urgent_ids(&mut s), [0; 0]);
        s.monitors[0].active_workspace = 1;
        s.monitors[0].active_workspace_name = "1".into();
        assert_eq!(urgent_ids(&mut s), [0; 0], "leaving does not bring it back");
    }
}
