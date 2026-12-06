//! Talking to the system: network backends, audio, Bluetooth.
//!
//! Pilo's QML build supports NetworkManager, iwd, ConnMan, wpa_supplicant and
//! a read-only kernel fallback; PipeWire/pactl/ALSA; BlueZ. That surface is
//! preserved here. A worker refreshes state on a slow cadence and wakes the
//! compositor loop through a pipe; nothing is polled by the renderer.

pub mod brightness;
pub mod compositor;
pub mod wallpaper;

use std::io::Write;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::model::{AudioState, BtDevice, BtState, Net, NetBackend, NetState, Sink};
use brightness::BrightnessState;

#[derive(Clone, Default, PartialEq)]
pub struct Snapshot {
    pub net: NetState,
    pub bt: BtState,
    pub audio: AudioState,
    pub brightness: BrightnessState,
}

/// A brightness read (on open/startup) or a slider write.
pub enum BrightnessCmd {
    Refresh(String),
    Set {
        percent: u32,
        force: bool,
        at: Instant,
    },
}

pub struct Shared {
    pub state: Mutex<Snapshot>,
    pub pending_volume: Mutex<Option<(f32, Instant)>>,
    pub pending_mic: Mutex<Option<(f32, Instant)>>,
    pub pending_brightness: Mutex<Option<BrightnessCmd>>,
    /// The services wake pipe's write end, duplicated for the DDC thread so
    /// its slow reads can wake the UI without touching the worker loop.
    pub brightness_wake: OwnedFd,
    pub fast_net: AtomicBool,
    pub fast_audio: AtomicBool,
    pub fast_bt: AtomicBool,
}

impl Shared {
    pub fn snapshot(&self) -> Snapshot {
        self.state.lock().map(|s| s.clone()).unwrap_or_default()
    }
}

pub struct Worker {
    pub shared: Arc<Shared>,
    pub fd: OwnedFd,
    stop: Arc<AtomicBool>,
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

fn wake_pipe() -> (OwnedFd, OwnedFd) {
    let mut fds = [0i32; 2];
    unsafe {
        libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC | libc::O_NONBLOCK);
        (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1]))
    }
}

fn notify(wake: &OwnedFd) {
    let _ = unsafe { libc::write(wake.as_raw_fd(), [1u8].as_ptr() as *const _, 1) };
}

fn duplicate(fd: &OwnedFd) -> OwnedFd {
    let raw = unsafe { libc::dup(fd.as_raw_fd()) };
    assert!(raw >= 0, "dup failed");
    unsafe { OwnedFd::from_raw_fd(raw) }
}

pub fn start() -> Worker {
    let (read, mut write) = wake_pipe();
    let stop = Arc::new(AtomicBool::new(false));
    let shared = Arc::new(Shared {
        state: Mutex::new(Snapshot::default()),
        pending_volume: Mutex::new(None),
        pending_mic: Mutex::new(None),
        pending_brightness: Mutex::new(None),
        brightness_wake: duplicate(&write),
        fast_net: AtomicBool::new(false),
        fast_audio: AtomicBool::new(false),
        fast_bt: AtomicBool::new(false),
    });

    // Prime synchronously so the first frame shows real values.
    {
        let mut snap = Snapshot::default();
        snap.audio = read_audio(true);
        let net = read_net(&snap.net, true);
        snap.net = net;
        snap.bt = read_bt();
        if let Ok(mut s) = shared.state.lock() {
            *s = snap;
        }
    }

    let sh = shared.clone();
    let sp = stop.clone();
    std::thread::Builder::new()
        .name("services".into())
        .spawn(move || worker_loop(sh, &mut write, sp))
        .expect("services thread");

    // DDC/CI has its own thread: a read is ~650 ms and a detect+read two
    // processes, and neither may hold up the audio/network worker.
    let sh = shared.clone();
    let sp = stop.clone();
    std::thread::Builder::new()
        .name("brightness".into())
        .spawn(move || brightness_loop(sh, sp))
        .expect("brightness thread");

    Worker {
        shared,
        fd: read,
        stop,
    }
}

fn worker_loop(shared: Arc<Shared>, wake: &mut OwnedFd, stop: Arc<AtomicBool>) {
    let mut last_audio = Instant::now();
    let mut last_net = Instant::now();
    let mut last_bt = Instant::now();
    let mut last_vol_set = Instant::now();

    loop {
        if stop.load(Ordering::Relaxed) {
            return;
        }
        std::thread::sleep(Duration::from_millis(100));

        let mut changed = false;

        // Debounced slider writes: one process per settle, not per pixel.
        let pending = shared.pending_volume.lock().ok().and_then(|mut p| {
            if p.as_ref()
                .is_some_and(|(_, t)| t.elapsed() >= Duration::from_millis(70))
            {
                p.take()
            } else {
                None
            }
        });
        if let Some((v, _)) = pending {
            set_volume(v);
            if let Ok(mut s) = shared.state.lock() {
                s.audio.volume = v;
            }
            last_vol_set = Instant::now();
            last_audio = last_vol_set;
        }

        // The microphone slider uses the same settle window.
        let pending_mic = shared.pending_mic.lock().ok().and_then(|mut p| {
            if p.as_ref()
                .is_some_and(|(_, t)| t.elapsed() >= Duration::from_millis(70))
            {
                p.take()
            } else {
                None
            }
        });
        if let Some((v, _)) = pending_mic {
            set_mic_volume(v);
            if let Ok(mut s) = shared.state.lock() {
                s.audio.mic_volume = v;
            }
            last_audio = Instant::now();
        }

        let fast_audio = shared.fast_audio.load(Ordering::Relaxed);
        let audio_every = if fast_audio { 1 } else { 5 };
        if last_audio.elapsed() >= Duration::from_secs(audio_every) {
            last_audio = Instant::now();
            let mut next = read_audio(fast_audio);
            if let Ok(mut s) = shared.state.lock() {
                if !fast_audio {
                    // Keep the last output list; it is only read while the
                    // sound panel is open.
                    next.sinks = s.audio.sinks.clone();
                    if next.sink.is_empty() {
                        next.sink = s.audio.sink.clone();
                    }
                }
                if s.audio.volume != next.volume
                    || s.audio.muted != next.muted
                    || s.audio.sink != next.sink
                    || s.audio.sinks != next.sinks
                {
                    s.audio = next;
                    changed = true;
                }
            }
        }

        let fast_net = shared.fast_net.load(Ordering::Relaxed);
        let net_every = if fast_net { 2 } else { 15 };
        if last_net.elapsed() >= Duration::from_secs(net_every) {
            last_net = Instant::now();
            let mut prev = NetState::default();
            if let Ok(s) = shared.state.lock() {
                prev = s.net.clone();
            }
            let next = read_net(&prev, fast_net);
            if let Ok(mut s) = shared.state.lock() {
                if s.net != next {
                    s.net = next;
                    changed = true;
                }
            }
        }

        let bt_every = if shared.fast_bt.load(Ordering::Relaxed) {
            3
        } else {
            30
        };
        if last_bt.elapsed() >= Duration::from_secs(bt_every) {
            last_bt = Instant::now();
            let next = read_bt();
            if let Ok(mut s) = shared.state.lock() {
                if s.bt != next {
                    s.bt = next;
                    changed = true;
                }
            }
        }

        if changed {
            notify(wake);
        }
        let _ = last_vol_set;
    }
}

/// The DDC/CI thread. Reads and writes block for hundreds of milliseconds
/// (detect + getvcp together can be ~1.4 s), so they never share the audio
/// and network worker. Slider writes are coalesced and only sent once the
/// drag has been quiet for 150 ms; a release forces them immediately.
fn brightness_loop(shared: Arc<Shared>, stop: Arc<AtomicBool>) {
    loop {
        if stop.load(Ordering::Relaxed) {
            return;
        }
        std::thread::sleep(Duration::from_millis(30));
        let cmd = shared.pending_brightness.lock().ok().and_then(|mut p| {
            let ready = match p.as_ref() {
                Some(BrightnessCmd::Refresh(_)) => true,
                Some(BrightnessCmd::Set { force, at, .. }) => {
                    *force || at.elapsed() >= Duration::from_millis(150)
                }
                None => false,
            };
            if ready {
                p.take()
            } else {
                None
            }
        });
        let Some(cmd) = cmd else { continue };
        let changed = match cmd {
            BrightnessCmd::Refresh(connector) => {
                let prior = shared
                    .state
                    .lock()
                    .map(|s| s.brightness.clone())
                    .unwrap_or_default();
                let next = read_brightness(&connector, &prior);
                if let Ok(mut s) = shared.state.lock() {
                    if s.brightness != next {
                        s.brightness = next;
                        true
                    } else {
                        false
                    }
                } else {
                    false
                }
            }
            BrightnessCmd::Set { percent, .. } => write_brightness(&shared, percent),
        };
        if changed {
            notify(&shared.brightness_wake);
        }
    }
}

fn run(cmd: &str, args: &[&str]) -> Option<String> {
    let out = Command::new(cmd)
        .args(args)
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn run_stdin(cmd: &str, args: &[&str], input: &str) -> Option<String> {
    let mut child = Command::new(cmd)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(input.as_bytes());
    }
    let out = child.wait_with_output().ok()?;
    Some(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn strip_ansi(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut esc = false;
    for c in s.chars() {
        if esc {
            if c.is_ascii_alphabetic() {
                esc = false;
            }
        } else if c == '\x1b' {
            esc = true;
        } else {
            out.push(c);
        }
    }
    out
}

fn spawn<F: FnOnce() + Send + 'static>(f: F) {
    std::thread::spawn(f);
}

// --------------------------------------------------------------- audio --

fn read_audio(full: bool) -> AudioState {
    let mut st = AudioState::default();
    if let Some(v) = run("wpctl", &["get-volume", "@DEFAULT_AUDIO_SINK@"]) {
        st.pw = true;
        parse_wpctl_volume(&v, &mut st.volume, &mut st.muted);
    } else if let Some(v) = run("pactl", &["get-sink-volume", "@DEFAULT_SINK@"]) {
        parse_pactl_volume(&v, &mut st.volume);
        if let Some(m) = run("pactl", &["get-sink-mute", "@DEFAULT_SINK@"]) {
            st.muted = m.contains("yes");
        }
    } else if let Some(v) = run("amixer", &["get", "Master"]) {
        parse_amixer(&v, &mut st.volume, &mut st.muted);
    }

    // Default source (microphone), same backends.
    if let Some(v) = run("wpctl", &["get-volume", "@DEFAULT_AUDIO_SOURCE@"]) {
        st.mic_available = true;
        parse_wpctl_volume(&v, &mut st.mic_volume, &mut st.mic_muted);
    } else if let Some(v) = run("pactl", &["get-source-volume", "@DEFAULT_SOURCE@"]) {
        st.mic_available = true;
        parse_pactl_volume(&v, &mut st.mic_volume);
        if let Some(m) = run("pactl", &["get-source-mute", "@DEFAULT_SOURCE@"]) {
            st.mic_muted = m.contains("yes");
        }
    } else if let Some(v) = run("amixer", &["get", "Capture"]) {
        st.mic_available = true;
        parse_amixer(&v, &mut st.mic_volume, &mut st.mic_muted);
    }

    if let Some(name) = run("pactl", &["get-default-sink"]) {
        st.sink = name.trim().to_string();
    }
    if full {
        if let Some(list) = run("pactl", &["list", "short", "sinks"]) {
            for line in list.lines() {
                let mut it = line.split('\t');
                let _id = it.next();
                let name = it.next().unwrap_or("").trim();
                if name.is_empty() {
                    continue;
                }
                st.sinks.push(Sink {
                    name: name.to_string(),
                    description: pretty_sink(name),
                    active: false,
                });
            }
        }
        if let Some(desc) = run("pactl", &["list", "sinks"]) {
            let mut name = String::new();
            for line in desc.lines() {
                let line = line.trim();
                if let Some(v) = line.strip_prefix("Name: ") {
                    name = v.to_string();
                } else if let Some(v) = line.strip_prefix("Description: ") {
                    if let Some(s) = st.sinks.iter_mut().find(|s| s.name == name) {
                        s.description = v.to_string();
                    }
                }
            }
        }
    }
    for s in &mut st.sinks {
        s.active = !st.sink.is_empty() && s.name == st.sink;
    }
    st
}

fn parse_wpctl_volume(s: &str, volume: &mut f32, muted: &mut bool) {
    let line = s.lines().next().unwrap_or("");
    if let Some(v) = line.strip_prefix("Volume: ") {
        let v = v.split_whitespace().next().unwrap_or("0");
        *volume = v.parse::<f32>().unwrap_or(0.0);
    }
    *muted = line.contains("[MUTED]");
}

fn parse_pactl_volume(s: &str, volume: &mut f32) {
    if let Some(p) = s.find('%') {
        let before = &s[..p];
        let num: String = before
            .chars()
            .rev()
            .take_while(|c| c.is_ascii_digit())
            .collect::<String>()
            .chars()
            .rev()
            .collect();
        *volume = num.parse::<f32>().unwrap_or(0.0) / 100.0;
    }
}

fn parse_amixer(s: &str, volume: &mut f32, muted: &mut bool) {
    if let Some(p) = s.find('%') {
        let before = &s[..p];
        let num: String = before
            .chars()
            .rev()
            .take_while(|c| c.is_ascii_digit())
            .collect::<String>()
            .chars()
            .rev()
            .collect();
        *volume = num.parse::<f32>().unwrap_or(0.0) / 100.0;
    }
    *muted = s.contains("[off]");
}

fn pretty_sink(name: &str) -> String {
    let mut s = name.replace("alsa_output.", "").replace("alsa_input.", "");
    if let Some(p) = s.find(".analog-stereo") {
        s.truncate(p);
    }
    s.replace('_', " ")
}

fn set_volume(v: f32) {
    let pct = (v.clamp(0.0, 1.5) * 100.0).round() as i32;
    if Command::new("wpctl")
        .arg("get-volume")
        .arg("@DEFAULT_AUDIO_SINK@")
        .output()
        .is_ok()
    {
        let _ = Command::new("wpctl")
            .args(["set-volume", "@DEFAULT_AUDIO_SINK@", &format!("{pct}%")])
            .stderr(Stdio::null())
            .status();
    } else if Command::new("pactl").arg("--version").output().is_ok() {
        let _ = Command::new("pactl")
            .args(["set-sink-volume", "@DEFAULT_SINK@", &format!("{pct}%")])
            .stderr(Stdio::null())
            .status();
    } else {
        let _ = Command::new("amixer")
            .args(["sset", "Master", &format!("{pct}%")])
            .stderr(Stdio::null())
            .status();
    }
}

pub fn request_volume(v: f32, shared: &Shared) {
    if let Ok(mut p) = shared.pending_volume.lock() {
        *p = Some((v, Instant::now()));
    }
}

fn set_mic_volume(v: f32) {
    let pct = (v.clamp(0.0, 1.5) * 100.0).round() as i32;
    if Command::new("wpctl")
        .arg("get-volume")
        .arg("@DEFAULT_AUDIO_SOURCE@")
        .output()
        .is_ok_and(|o| o.status.success())
    {
        let _ = Command::new("wpctl")
            .args(["set-volume", "@DEFAULT_AUDIO_SOURCE@", &format!("{pct}%")])
            .stderr(Stdio::null())
            .status();
    } else if Command::new("pactl").arg("--version").output().is_ok() {
        let _ = Command::new("pactl")
            .args(["set-source-volume", "@DEFAULT_SOURCE@", &format!("{pct}%")])
            .stderr(Stdio::null())
            .status();
    } else {
        let _ = Command::new("amixer")
            .args(["sset", "Capture", &format!("{pct}%")])
            .stderr(Stdio::null())
            .status();
    }
}

pub fn request_mic_volume(v: f32, shared: &Shared) {
    if let Ok(mut p) = shared.pending_mic.lock() {
        *p = Some((v, Instant::now()));
    }
}

pub fn toggle_mic_mute(shared: &Shared) {
    if let Ok(mut s) = shared.state.lock() {
        s.audio.mic_muted = !s.audio.mic_muted;
    }
    spawn(|| {
        if Command::new("wpctl")
            .arg("get-volume")
            .arg("@DEFAULT_AUDIO_SOURCE@")
            .output()
            .is_ok_and(|o| o.status.success())
        {
            let _ = Command::new("wpctl")
                .args(["set-mute", "@DEFAULT_AUDIO_SOURCE@", "toggle"])
                .stderr(Stdio::null())
                .status();
        } else if Command::new("pactl").arg("--version").output().is_ok() {
            let _ = Command::new("pactl")
                .args(["set-source-mute", "@DEFAULT_SOURCE@", "toggle"])
                .stderr(Stdio::null())
                .status();
        } else {
            let _ = Command::new("amixer")
                .args(["sset", "Capture", "toggle"])
                .stderr(Stdio::null())
                .status();
        }
    });
}

// ---------------------------------------------------------- brightness --

/// Read one display's brightness for the dashboard. Runs `ddcutil detect` (or
/// the cached display number) and then `getvcp`; the DDC thread absorbs the
/// ~650 ms.
fn read_brightness(connector: &str, prior: &BrightnessState) -> BrightnessState {
    let mut st = BrightnessState {
        connector: connector.to_string(),
        ready: true,
        ..BrightnessState::default()
    };
    // The display number is stable while the connector is: re-detecting on
    // every open costs a second `ddcutil` process for nothing.
    let cached = (prior.connector == connector && prior.display != 0).then_some(prior.display);
    let mut display = cached;
    if display.is_none() {
        let Some(detect) = run("ddcutil", &["detect"]) else {
            st.hint = "ddcutil is not available".into();
            return st;
        };
        display = brightness::parse_detect(&detect, connector);
    }
    let Some(display) = display else {
        st.hint = format!("no DDC/CI display for {connector}");
        return st;
    };
    st.display = display;
    let read = |d: u32| {
        run(
            "ddcutil",
            &["-d", &d.to_string(), "getvcp", "10", "--brief"],
        )
        .and_then(|out| brightness::parse_vcp(&out))
    };
    let mut vcp = read(display);
    if vcp.is_none() && cached.is_some() {
        // A stale display number: detect once more before giving up.
        if let Some(detect) = run("ddcutil", &["detect"]) {
            if let Some(d) = brightness::parse_detect(&detect, connector) {
                st.display = d;
                vcp = read(d);
            }
        }
    }
    let Some((raw, max)) = vcp else {
        st.hint = "brightness is not supported on this display".into();
        return st;
    };
    st.available = true;
    st.raw = raw;
    st.max = max;
    st.percent = brightness::percent_from_raw(raw, max);
    st
}

/// Send a slider value to the display. Returns true when the state changed.
fn write_brightness(shared: &Shared, percent: u32) -> bool {
    let (display, max) = match shared.state.lock() {
        Ok(s) if s.brightness.available => (s.brightness.display, s.brightness.max),
        _ => return false,
    };
    let raw = brightness::raw_from_percent(percent, max);
    let _ = Command::new("ddcutil")
        .args(["-d", &display.to_string(), "setvcp", "10", &raw.to_string()])
        .stderr(Stdio::null())
        .status();
    if let Ok(mut s) = shared.state.lock() {
        if s.brightness.available {
            s.brightness.raw = raw;
            s.brightness.percent = brightness::percent_from_raw(raw, max);
            return true;
        }
    }
    false
}

/// Ask for a fresh read of the display under `connector` (startup and open).
pub fn brightness_refresh(shared: &Shared, connector: &str) {
    if connector.is_empty() {
        return;
    }
    // Show "reading…" instead of a stale value from another monitor until
    // the worker answers.
    if let Ok(mut s) = shared.state.lock() {
        s.brightness.reading(connector);
    }
    if let Ok(mut p) = shared.pending_brightness.lock() {
        *p = Some(BrightnessCmd::Refresh(connector.to_string()));
    }
}

/// Queue a slider value. `force` writes immediately (pointer released);
/// otherwise the worker waits for the drag to settle.
pub fn brightness_set(shared: &Shared, percent: u32, force: bool) {
    // Optimistic local value: the next service snapshot must not yank the
    // slider back to the old brightness while the debounced write is in
    // flight (the UI thread never waits for ddcutil).
    if let Ok(mut s) = shared.state.lock() {
        if s.brightness.available {
            let max = s.brightness.max;
            let raw = brightness::raw_from_percent(percent, max);
            s.brightness.raw = raw;
            s.brightness.percent = brightness::percent_from_raw(raw, max);
        }
    }
    if let Ok(mut p) = shared.pending_brightness.lock() {
        *p = Some(BrightnessCmd::Set {
            percent,
            force,
            at: Instant::now(),
        });
    }
}

pub fn toggle_mute(shared: &Shared) {
    if let Ok(mut s) = shared.state.lock() {
        s.audio.muted = !s.audio.muted;
    }
    spawn(|| {
        if Command::new("wpctl")
            .arg("get-volume")
            .arg("@DEFAULT_AUDIO_SINK@")
            .output()
            .is_ok_and(|o| o.status.success())
        {
            let _ = Command::new("wpctl")
                .args(["set-mute", "@DEFAULT_AUDIO_SINK@", "toggle"])
                .stderr(Stdio::null())
                .status();
        } else if Command::new("pactl").arg("--version").output().is_ok() {
            let _ = Command::new("pactl")
                .args(["set-sink-mute", "@DEFAULT_SINK@", "toggle"])
                .status();
        } else {
            let _ = Command::new("amixer")
                .args(["sset", "Master", "toggle"])
                .status();
        }
    });
}

pub fn set_default_sink(shared: &Shared, name: String) {
    if let Ok(mut s) = shared.state.lock() {
        s.audio.sink = name.clone();
        for sink in &mut s.audio.sinks {
            sink.active = sink.name == name;
        }
    }
    spawn(move || {
        let _ = Command::new("pactl")
            .args(["set-default-sink", &name])
            .stderr(Stdio::null())
            .status();
    });
}

// ------------------------------------------------------------- network --

fn read_net(prev: &NetState, full: bool) -> NetState {
    let backend = if prev.backend != NetBackend::Unknown {
        prev.backend
    } else {
        detect_net()
    };
    let mut st = NetState {
        backend,
        ..NetState::default()
    };
    match backend {
        NetBackend::Iwd => read_iwd(&mut st, full),
        NetBackend::NetworkManager => read_nm(&mut st, full),
        NetBackend::ConnMan => read_connman(&mut st, full),
        NetBackend::Wpa => read_wpa(&mut st, full),
        _ => read_generic(&mut st),
    }
    if !full {
        // The bar only needs the current link; keep lists from the last open.
        st.networks = prev.networks.clone();
    }
    st
}

fn detect_net() -> NetBackend {
    if let Some(out) = run("iwctl", &["station", "list"]) {
        let text = strip_ansi(&out);
        if text.lines().any(|l| {
            let t = l.trim();
            !t.is_empty()
                && !t.starts_with('-')
                && !t.starts_with("Name")
                && !t.starts_with("Devices")
        }) {
            return NetBackend::Iwd;
        }
    }
    if let Some(out) = run("nmcli", &["-t", "-f", "RUNNING", "general"]) {
        if out.trim().eq_ignore_ascii_case("running") {
            return NetBackend::NetworkManager;
        }
    }
    if run("connmanctl", &["state"]).is_some() {
        return NetBackend::ConnMan;
    }
    if run("wpa_cli", &["status"]).is_some() {
        return NetBackend::Wpa;
    }
    NetBackend::Generic
}

fn read_iwd(st: &mut NetState, full: bool) {
    let list = strip_ansi(&run("iwctl", &["station", "list"]).unwrap_or_default());
    let dev = list
        .lines()
        .map(str::trim)
        .filter(|l| {
            !l.is_empty()
                && !l.starts_with('-')
                && !l.starts_with("Name")
                && !l.starts_with("Devices")
        })
        .filter_map(|l| l.split_whitespace().next())
        .next()
        .unwrap_or("")
        .to_string();
    if dev.is_empty() {
        st.detail = "no wireless station".into();
        return;
    }
    st.iface = dev.clone();
    st.wired = false;

    let show = strip_ansi(&run("iwctl", &["station", &dev, "show"]).unwrap_or_default());
    let state = prop(&show, "State").unwrap_or_default();
    if let Some(v) = prop(&show, "Connected network") {
        if v != "not connected" && !v.is_empty() {
            st.ssid = v;
        }
    }
    st.connected = state == "connected" && !st.ssid.is_empty();
    st.detail = if state.is_empty() {
        "idle".into()
    } else {
        state
    };
    if let Some(rssi) = prop(&show, "RSSI").and_then(|v| {
        v.split_whitespace()
            .next()
            .and_then(|n| n.parse::<i32>().ok())
    }) {
        st.signal = (100 + rssi).clamp(0, 100);
    }

    let adapter = strip_ansi(&run("iwctl", &["adapter", "list"]).unwrap_or_default());
    if let Some(phy) = adapter
        .lines()
        .map(str::trim)
        .find(|l| {
            !l.is_empty()
                && !l.starts_with('-')
                && !l.starts_with("Name")
                && !l.starts_with("Adapters")
        })
        .and_then(|l| l.split_whitespace().next())
    {
        let show = strip_ansi(&run("iwctl", &["adapter", phy, "show"]).unwrap_or_default());
        st.powered = prop(&show, "Powered").is_some_and(|v| v == "on");
    }

    if full {
        if let Some(nets) = run("iwctl", &["station", &dev, "get-networks", "rssi-dbms"]) {
            st.networks = parse_iwd_networks(&strip_ansi(&nets), &st.ssid);
        } else if let Some(nets) = run("iwctl", &["station", &dev, "get-networks"]) {
            st.networks = parse_iwd_networks(&strip_ansi(&nets), &st.ssid);
        }
    }
    if st.connected && st.signal == 0 {
        if let Some(n) = st.networks.iter().find(|n| n.ssid == st.ssid) {
            st.signal = n.signal;
        }
    }
}

/// Read a padded `iwctl` property line ("State   connected" or "State: x").
fn prop(text: &str, key: &str) -> Option<String> {
    for line in text.lines() {
        let t = line.trim();
        // Table rows may carry a "*" in the Settable column before the key.
        let t = t.strip_prefix('*').map(str::trim_start).unwrap_or(t);
        let Some(rest) = t.strip_prefix(key) else {
            continue;
        };
        let Some(next) = rest.chars().next() else {
            continue;
        };
        if next == ':' {
            return Some(rest[1..].trim().to_string());
        }
        if next.is_whitespace() {
            let v = rest.trim();
            if !v.is_empty() {
                return Some(v.to_string());
            }
        }
    }
    None
}

fn parse_iwd_networks(text: &str, connected: &str) -> Vec<Net> {
    let mut out = Vec::new();
    for line in text.lines() {
        let mut t = line.trim();
        if let Some(rest) = t.strip_prefix('>') {
            t = rest.trim_start();
        }
        if t.is_empty()
            || t.starts_with('-')
            || t.starts_with("Network name")
            || t.starts_with("Networks")
        {
            continue;
        }
        let toks: Vec<&str> = t.split_whitespace().collect();
        if toks.len() < 2 {
            continue;
        }
        // SSID may contain spaces: the security token is one of these.
        let sec_idx = toks
            .iter()
            .position(|w| matches!(*w, "psk" | "open" | "8021x" | "wep" | "none"));
        let Some(i) = sec_idx else { continue };
        let ssid = toks[..i].join(" ");
        if ssid.is_empty() {
            continue;
        }
        let secured = toks[i] != "open" && toks[i] != "none";
        // Signal is a run of '*' or a dBm number in the next columns.
        let mut signal = 0;
        for w in toks.iter().skip(i + 1) {
            if w.chars().all(|c| c == '*') && !w.is_empty() {
                signal = (w.len() as i32 * 100 / 4).min(100);
                break;
            }
            if let Ok(db) = w.parse::<i32>() {
                if (-10_000..=0).contains(&db) {
                    let db = if db < -100 { db / 100 } else { db };
                    signal = (100 + db).clamp(0, 100);
                    break;
                }
            }
        }
        out.push(Net {
            ssid: ssid.clone(),
            signal,
            secured,
            known: true,
            connected: !connected.is_empty() && ssid == connected,
        });
    }
    // Known-network info, when available.
    if let Some(known) = run("iwctl", &["known-networks", "list"]) {
        let known = strip_ansi(&known);
        for n in &mut out {
            n.known = known
                .lines()
                .any(|l| l.split_whitespace().next() == Some(n.ssid.as_str()));
        }
    }
    out.sort_by(|a, b| b.signal.cmp(&a.signal));
    out
}

pub fn net_scan() {
    spawn(|| {
        if let Some(dev) = iwd_device() {
            let _ = Command::new("iwctl")
                .args(["station", &dev, "scan"])
                .stderr(Stdio::null())
                .status();
            std::thread::sleep(Duration::from_secs(2));
        } else {
            let _ = Command::new("nmcli")
                .args(["dev", "wifi", "rescan"])
                .stderr(Stdio::null())
                .status();
        }
    });
}

fn iwd_device() -> Option<String> {
    let list = strip_ansi(&run("iwctl", &["station", "list"])?);
    list.lines()
        .map(str::trim)
        .find(|l| {
            !l.is_empty()
                && !l.starts_with('-')
                && !l.starts_with("Name")
                && !l.starts_with("Devices")
        })
        .and_then(|l| l.split_whitespace().next())
        .map(str::to_string)
}

pub fn net_connect(ssid: String, passphrase: Option<String>) {
    spawn(move || {
        if let Some(dev) = iwd_device() {
            // --passphrase and --dont-ask are iwctl *global* options, before
            // the command. Without --dont-ask a secured network makes iwctl
            // wait on a terminal prompt.
            let mut args: Vec<String> = vec!["--dont-ask".into()];
            if let Some(p) = passphrase.as_ref() {
                args.push("--passphrase".into());
                args.push(p.clone());
            }
            args.extend(["station".into(), dev, "connect".into(), ssid.clone()]);
            let _ = Command::new("iwctl")
                .args(&args)
                .stderr(Stdio::null())
                .status();
        } else {
            let mut cmd = Command::new("nmcli");
            cmd.args(["dev", "wifi", "connect", &ssid]);
            if let Some(p) = passphrase {
                cmd.args(["password", &p]);
            }
            let _ = cmd.stderr(Stdio::null()).status();
        }
    });
}

pub fn net_disconnect() {
    spawn(|| {
        if let Some(dev) = iwd_device() {
            let _ = Command::new("iwctl")
                .args(["station", &dev, "disconnect"])
                .stderr(Stdio::null())
                .status();
        } else if let Some(out) = run(
            "nmcli",
            &["-t", "-f", "NAME,TYPE", "connection", "show", "--active"],
        ) {
            for line in out.lines() {
                let name = line.split(':').next().unwrap_or("");
                if !name.is_empty() && line.contains("wireless") {
                    let _ = Command::new("nmcli")
                        .args(["connection", "down", name])
                        .stderr(Stdio::null())
                        .status();
                }
            }
        }
    });
}

pub fn net_radio(shared: &Shared, on: bool) {
    if let Ok(mut s) = shared.state.lock() {
        s.net.powered = on;
    }
    spawn(move || {
        if run("nmcli", &["general"]).is_some() && iwd_device().is_none() {
            let _ = Command::new("nmcli")
                .args(["radio", "wifi", if on { "on" } else { "off" }])
                .status();
        } else if iwd_device().is_some() {
            let list = strip_ansi(&run("iwctl", &["adapter", "list"]).unwrap_or_default());
            if let Some(phy) = list
                .lines()
                .map(str::trim)
                .find(|l| {
                    !l.is_empty()
                        && !l.starts_with('-')
                        && !l.starts_with("Name")
                        && !l.starts_with("Adapters")
                })
                .and_then(|l| l.split_whitespace().next())
            {
                let _ = run(
                    "iwctl",
                    &[
                        "adapter",
                        phy,
                        "set-property",
                        "Powered",
                        if on { "on" } else { "off" },
                    ],
                );
            }
        }
    });
}

fn read_nm(st: &mut NetState, full: bool) {
    let dev = run(
        "nmcli",
        &["-t", "-f", "DEVICE,TYPE,STATE,CONNECTION", "device"],
    )
    .unwrap_or_default();
    for line in dev.lines() {
        let parts: Vec<&str> = line.split(':').collect();
        if parts.len() < 4 {
            continue;
        }
        let (name, ty, state, conn) = (parts[0], parts[1], parts[2], parts[3]);
        if state == "connected" {
            st.connected = true;
            st.iface = name.to_string();
            st.detail = conn.to_string();
            if ty == "wifi" {
                st.wired = false;
                st.ssid = conn.to_string();
            } else if ty == "ethernet" {
                st.wired = true;
            }
        }
    }
    st.powered = run("nmcli", &["radio", "wifi"]).is_some_and(|s| s.trim() == "enabled");
    if !full {
        return;
    }
    if let Some(wifi) = run(
        "nmcli",
        &["-t", "-f", "IN-USE,SSID,SIGNAL,SECURITY", "dev", "wifi"],
    ) {
        for line in wifi.lines() {
            let p: Vec<&str> = line.split(':').collect();
            if p.len() < 4 {
                continue;
            }
            let ssid = p[1].to_string();
            if ssid.is_empty() {
                continue;
            }
            st.networks.push(Net {
                ssid: ssid.clone(),
                signal: p[2].parse().unwrap_or(0),
                secured: p[3] != "--" && !p[3].is_empty(),
                known: p[0] == "*",
                connected: p[0] == "*",
            });
            if p[0] == "*" {
                st.signal = p[2].parse().unwrap_or(0);
                st.ssid = ssid;
                st.connected = true;
            }
        }
    }
}

fn read_connman(st: &mut NetState, full: bool) {
    let state = run("connmanctl", &["state"]).unwrap_or_default();
    st.connected = state.contains("online");
    st.detail = state.trim().replace("State = ", "");
    if !full {
        return;
    }
    if let Some(wifi) = run("connmanctl", &["services"]) {
        for line in wifi.lines() {
            let t = line.trim();
            if t.is_empty() {
                continue;
            }
            let connected = t.starts_with('*');
            let t2 = t
                .trim_start_matches('*')
                .trim_start_matches(|c: char| c.is_ascii_uppercase());
            let mut it = t2.split_whitespace();
            let ssid = it.next().unwrap_or("").to_string();
            if ssid.is_empty() {
                continue;
            }
            st.networks.push(Net {
                ssid: ssid.clone(),
                signal: 0,
                secured: t.contains("psk"),
                known: t.contains("psk"),
                connected,
            });
            if connected {
                st.ssid = ssid;
            }
        }
    }
}

fn read_wpa(st: &mut NetState, full: bool) {
    let status = run("wpa_cli", &["status"]).unwrap_or_default();
    for line in status.lines() {
        if let Some(v) = line.strip_prefix("ssid=") {
            st.ssid = v.to_string();
        }
        if let Some(v) = line.strip_prefix("wpa_state=") {
            st.connected = v == "COMPLETED";
            st.detail = v.to_string();
        }
    }
    if !full {
        return;
    }
    if let Some(scan) = run("wpa_cli", &["scan_results"]) {
        for line in scan.lines().skip(1) {
            let mut it = line.split('\t');
            let _bssid = it.next();
            let _freq = it.next();
            let sig = it
                .next()
                .and_then(|s| s.parse::<i32>().ok())
                .unwrap_or(-100);
            let flags = it.next().unwrap_or("");
            let ssid = it.next().unwrap_or("").trim();
            if ssid.is_empty() {
                continue;
            }
            st.networks.push(Net {
                ssid: ssid.to_string(),
                signal: (100 + sig).clamp(0, 100),
                secured: flags.contains("WPA") || flags.contains("RSN") || flags.contains("WEP"),
                known: false,
                connected: ssid == st.ssid,
            });
        }
    }
}

fn read_generic(st: &mut NetState) {
    let route = std::fs::read_to_string("/proc/net/route").unwrap_or_default();
    let mut iface = String::new();
    for line in route.lines().skip(1) {
        let f: Vec<&str> = line.split_whitespace().collect();
        if f.len() > 3 && f[1] == "00000000" && f[3] != "0000" {
            iface = f[0].to_string();
            break;
        }
    }
    if iface.is_empty() {
        st.detail = "no default route".into();
        return;
    }
    st.iface = iface.clone();
    st.wired = true;
    let wireless = std::path::Path::new(&format!("/sys/class/net/{iface}/wireless")).exists();
    if wireless {
        st.wired = false;
        if let Some(ssid) = run("iwgetid", &["-r", &iface]) {
            st.ssid = ssid.trim().to_string();
        }
    }
    let state =
        std::fs::read_to_string(format!("/sys/class/net/{iface}/operstate")).unwrap_or_default();
    st.connected = state.trim() == "up";
    st.detail = state.trim().to_string();
    st.networks.clear();
}

// ----------------------------------------------------------- bluetooth --

fn read_bt() -> BtState {
    let mut st = BtState::default();
    let Some(show) = run("bluetoothctl", &["show"]) else {
        return st;
    };
    st.available = show.contains("Controller");
    st.powered = show.lines().any(|l| l.trim() == "Powered: yes");
    for line in show.lines() {
        if let Some(v) = line.trim().strip_prefix("Name: ") {
            st.adapter = v.to_string();
        }
    }
    let mut devices = Vec::new();
    if let Some(paired) = run("bluetoothctl", &["devices", "Paired"]) {
        for line in paired.lines() {
            let t: Vec<&str> = line.splitn(3, ' ').collect();
            if t.len() == 3 && t[0] == "Device" {
                devices.push(BtDevice {
                    address: t[1].to_string(),
                    name: t[2].to_string(),
                    connected: false,
                    paired: true,
                });
            }
        }
    }
    if let Some(conn) = run("bluetoothctl", &["devices", "Connected"]) {
        for line in conn.lines() {
            let t: Vec<&str> = line.splitn(3, ' ').collect();
            if t.len() == 3 && t[0] == "Device" {
                if let Some(d) = devices.iter_mut().find(|d| d.address == t[1]) {
                    d.connected = true;
                } else {
                    devices.push(BtDevice {
                        address: t[1].to_string(),
                        name: t[2].to_string(),
                        connected: true,
                        paired: true,
                    });
                }
            }
        }
    }
    devices.sort_by(|a, b| b.connected.cmp(&a.connected).then(a.name.cmp(&b.name)));
    st.devices = devices;
    st
}

pub fn bt_connect(shared: &Shared, addr: String) {
    if let Ok(mut s) = shared.state.lock() {
        if let Some(d) = s.bt.devices.iter_mut().find(|d| d.address == addr) {
            d.connected = true;
        }
    }
    spawn(move || {
        let _ = Command::new("bluetoothctl")
            .args(["connect", &addr])
            .stderr(Stdio::null())
            .status();
    });
}

pub fn bt_disconnect(shared: &Shared, addr: String) {
    if let Ok(mut s) = shared.state.lock() {
        if let Some(d) = s.bt.devices.iter_mut().find(|d| d.address == addr) {
            d.connected = false;
        }
    }
    spawn(move || {
        let _ = Command::new("bluetoothctl")
            .args(["disconnect", &addr])
            .stderr(Stdio::null())
            .status();
    });
}

pub fn bt_power(shared: &Shared, on: bool) {
    if let Ok(mut s) = shared.state.lock() {
        s.bt.powered = on;
    }
    spawn(move || {
        let _ = Command::new("bluetoothctl")
            .args(["power", if on { "on" } else { "off" }])
            .stderr(Stdio::null())
            .status();
    });
}

/// Ask the worker for fast refreshes while a panel is open.
pub fn set_fast(shared: &Shared, net: bool, audio: bool, bt: bool) {
    shared.fast_net.store(net, Ordering::Relaxed);
    shared.fast_audio.store(audio, Ordering::Relaxed);
    shared.fast_bt.store(bt, Ordering::Relaxed);
}
