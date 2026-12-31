//! Talking to the system: network backends, audio, Bluetooth.
//!
//! Pilo's QML build supports NetworkManager, iwd, ConnMan, wpa_supplicant and
//! a read-only kernel fallback; PipeWire/pactl/ALSA; BlueZ. That surface is
//! preserved here. A worker refreshes state on a slow cadence and wakes the
//! compositor loop through a pipe; nothing is polled by the renderer.

mod audio_events;
pub mod brightness;
pub mod capture;
pub mod compositor;
pub mod quick;
pub mod wallpaper;

use std::collections::HashSet;
use std::io::{BufRead, BufReader, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Condvar, Mutex};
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
    /// The sidebar's connector, then every connected output's.
    Refresh(String, Vec<String>),
    Set {
        percent: u32,
        force: bool,
        at: Instant,
    },
}

/// Wakes a service thread that sleeps until its next deadline. A kick that
/// comes before the thread waits is remembered, so none is lost.
#[derive(Default)]
pub struct Kick {
    kicked: Mutex<bool>,
    cv: Condvar,
}

impl Kick {
    pub fn kick(&self) {
        *self.kicked.lock().unwrap_or_else(|e| e.into_inner()) = true;
        self.cv.notify_one();
    }

    /// Sleep until kicked or, with a deadline, until it passes.
    fn wait(&self, deadline: Option<Instant>) {
        let mut kicked = self.kicked.lock().unwrap_or_else(|e| e.into_inner());
        while !*kicked {
            let Some(at) = deadline else {
                kicked = self.cv.wait(kicked).unwrap_or_else(|e| e.into_inner());
                continue;
            };
            let left = at.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            kicked = self
                .cv
                .wait_timeout(kicked, left)
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
        *kicked = false;
    }
}

/// How long a volume or microphone slider rests before it is written.
const VOLUME_SETTLE: Duration = Duration::from_millis(70);
/// The same for brightness, whose DDC writes are slow.
const BRIGHTNESS_SETTLE: Duration = Duration::from_millis(150);
/// Audio events this close together are answered by one read.
const AUDIO_EVENT_SETTLE: Duration = Duration::from_millis(100);
/// How long a Wi-Fi connect may run before its row and icon give up on it.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(12);

/// What the worker still owes the latest Wi-Fi connect.
#[derive(Default)]
pub struct Connect {
    /// When it started, while its timeout can still matter.
    since: Option<Instant>,
    /// A connect command returned: read the network now.
    ended: bool,
    /// The SSID whose command succeeded; its task ends with that read.
    joined: Option<String>,
}

pub struct Shared {
    /// Wakes the audio/network/Bluetooth worker.
    pub kick: Kick,
    /// Wakes the DDC thread.
    pub brightness_kick: Kick,
    pub state: Mutex<Snapshot>,
    pub pending_volume: Mutex<Option<(f32, Instant)>>,
    pub pending_mic: Mutex<Option<(f32, Instant)>>,
    /// When the first audio event not yet read for arrived.
    pub audio_event: Mutex<Option<Instant>>,
    pub pending_brightness: Mutex<Option<BrightnessCmd>>,
    pub connect: Mutex<Connect>,
    /// The power profile last read from `powerprofilesctl` (a Python CLI,
    /// ~350 ms a call, so only ever read on a thread).
    pub power: Mutex<String>,
    /// The services wake pipe's write end, duplicated for service threads
    /// (DDC reads, Bluetooth scan/pair) that wake the UI on their own.
    pub wake: OwnedFd,
    /// stdin of the interactive `bluetoothctl` while a pair is in progress,
    /// so the dashboard can answer BlueZ's confirm prompt.
    pub bt_stdin: Mutex<Option<std::process::ChildStdin>>,
    /// Addresses BlueZ reported as newly discovered by the current bounded
    /// scan; only these are shown as "nearby" (the cache keeps old devices).
    pub bt_found: Mutex<HashSet<String>>,
    pub bt_scan: AtomicBool,
    pub fast_net: AtomicBool,
    pub fast_audio: AtomicBool,
    pub fast_bt: AtomicBool,
}

impl Shared {
    pub fn snapshot(&self) -> Snapshot {
        self.state.lock().map(|s| s.clone()).unwrap_or_default()
    }

    /// Whether the worker state still equals the UI's copy, without cloning
    /// it (the per-frame check runs much more often than the state changes).
    pub fn matches(
        &self,
        net: &NetState,
        bt: &BtState,
        audio: &AudioState,
        brightness: &BrightnessState,
    ) -> bool {
        self.state
            .lock()
            .map(|s| {
                s.net == *net
                    && s.bt == *bt
                    && s.audio == *audio
                    && s.brightness == *brightness
            })
            .unwrap_or(false)
    }
}

pub struct Worker {
    pub shared: Arc<Shared>,
    pub fd: OwnedFd,
    stop: Arc<AtomicBool>,
    audio_events: audio_events::Slot,
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        audio_events::end(&self.audio_events);
        self.shared.kick.kick();
        self.shared.brightness_kick.kick();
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
        kick: Kick::default(),
        brightness_kick: Kick::default(),
        state: Mutex::new(Snapshot::default()),
        pending_volume: Mutex::new(None),
        pending_mic: Mutex::new(None),
        audio_event: Mutex::new(None),
        pending_brightness: Mutex::new(None),
        connect: Mutex::default(),
        power: Mutex::new(String::new()),
        wake: duplicate(&write),
        bt_stdin: Mutex::new(None),
        bt_found: Mutex::new(HashSet::new()),
        bt_scan: AtomicBool::new(false),
        fast_net: AtomicBool::new(false),
        fast_audio: AtomicBool::new(false),
        fast_bt: AtomicBool::new(false),
    });
    // The quick-controls worker wakes this loop through its own duplicate of
    // the services pipe.
    quick::init(duplicate(&write));

    // Prime synchronously so the first frame shows real values.
    {
        let mut snap = Snapshot::default();
        snap.audio = read_audio(true);
        snap.net = read_net(&snap.net, true);
        snap.bt = read_bt(false, &HashSet::new());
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

    let events = audio_events::Slot::default();
    let (sh, sp, slot) = (shared.clone(), stop.clone(), events.clone());
    std::thread::Builder::new()
        .name("audio-events".into())
        .spawn(move || {
            audio_events::watch(audio_events::subscribe_command(), &slot, &sp, || {
                audio_changed(&sh)
            })
        })
        .expect("audio events thread");

    Worker {
        shared,
        fd: read,
        stop,
        audio_events: events,
    }
}

/// Have the worker read audio again shortly. Only the first event of a burst
/// wakes it.
fn audio_changed(shared: &Shared) {
    if let Ok(mut at) = shared.audio_event.lock() {
        if at.is_none() {
            *at = Some(Instant::now());
            shared.kick.kick();
        }
    }
}

/// When the pending audio event is due to be read.
fn audio_event_due(shared: &Shared) -> Option<Instant> {
    let at = *shared.audio_event.lock().ok()?;
    at.map(|at| at + AUDIO_EVENT_SETTLE)
}

fn worker_loop(shared: Arc<Shared>, wake: &mut OwnedFd, stop: Arc<AtomicBool>) {
    let mut last_audio = Instant::now();
    let mut last_net = Instant::now();
    let mut last_bt = Instant::now();

    loop {
        // Sleep until a settling slider or the next periodic read is due, or
        // something changes what is due.
        let settling = [&shared.pending_volume, &shared.pending_mic]
            .into_iter()
            .filter_map(|p| p.lock().ok()?.as_ref().map(|&(_, at)| at + VOLUME_SETTLE));
        let reads = [
            last_audio + audio_every(&shared),
            last_net + net_every(&shared),
            last_bt + bt_every(&shared),
        ];
        let event = audio_event_due(&shared);
        let timeout = connect_deadline(&shared);
        shared
            .kick
            .wait(settling.chain(reads).chain(event).chain(timeout).min());
        if stop.load(Ordering::Relaxed) {
            return;
        }

        let mut changed = expire_connect(&shared, Instant::now());

        // Debounced slider writes: one process per settle, not per pixel.
        if let Some(v) = take_settled(&shared.pending_volume, &shared.state, |a| &mut a.volume) {
            set_volume(v);
            last_audio = Instant::now();
        }

        // The microphone slider uses the same settle window.
        if let Some(v) = take_settled(&shared.pending_mic, &shared.state, |a| &mut a.mic_volume) {
            set_mic_volume(v);
            last_audio = Instant::now();
        }

        let fast_audio = shared.fast_audio.load(Ordering::Relaxed);
        let event = audio_event_due(&shared).is_some_and(|due| due <= Instant::now());
        if event || last_audio.elapsed() >= audio_every(&shared) {
            last_audio = Instant::now();
            // Cleared before the read, so what changes during it is read again.
            if let Ok(mut at) = shared.audio_event.lock() {
                *at = None;
            }
            let next = read_audio(fast_audio);
            if let Ok(mut s) = shared.state.lock() {
                changed |= take_audio(&mut s.audio, next, fast_audio);
            }
        }

        let fast_net = shared.fast_net.load(Ordering::Relaxed);
        let (ended, joined) = take_ended(&shared);
        if ended || last_net.elapsed() >= net_every(&shared) {
            last_net = Instant::now();
            let mut prev = NetState::default();
            if let Ok(s) = shared.state.lock() {
                prev = s.net.clone();
            }
            let read = read_net(&prev, fast_net);
            if let Ok(mut s) = shared.state.lock() {
                // Merged with the state as it is now: a connect may have
                // started, failed or timed out during the read.
                let next = merge_net(&s.net, read, joined.as_deref());
                if s.net != next {
                    s.net = next;
                    changed = true;
                }
            }
        }

        if last_bt.elapsed() >= bt_every(&shared) {
            last_bt = Instant::now();
            let fast = shared.fast_bt.load(Ordering::Relaxed);
            let found = shared
                .bt_found
                .lock()
                .map(|f| f.clone())
                .unwrap_or_default();
            let mut next = read_bt(fast, &found);
            if let Ok(mut s) = shared.state.lock() {
                // The task/scan fields are owned by the pair and scan threads,
                // not by this poll.
                next.conn = s.bt.conn.clone();
                next.task_kind = s.bt.task_kind;
                next.prompt = s.bt.prompt.clone();
                next.scanning = s.bt.scanning;
                if s.bt != next {
                    s.bt = next;
                    changed = true;
                }
            }
        }

        if changed {
            notify(wake);
        }
    }
}

/// A slider's value once it has rested. It is in the state before it stops
/// being pending, so the UI, which holds its own value while one is pending,
/// never sees the old one in between: a step counted from that would be lost.
fn take_settled(
    pending: &Mutex<Option<(f32, Instant)>>,
    state: &Mutex<Snapshot>,
    field: fn(&mut AudioState) -> &mut f32,
) -> Option<f32> {
    let mut pending = pending.lock().ok()?;
    let &(value, at) = pending.as_ref()?;
    if at.elapsed() < VOLUME_SETTLE {
        return None;
    }
    if let Ok(mut s) = state.lock() {
        *field(&mut s.audio) = value;
    }
    *pending = None;
    Some(value)
}

/// Put a read into the state; true when anything in it differs.
fn take_audio(state: &mut AudioState, mut next: AudioState, full: bool) -> bool {
    if !full {
        // Keep the last output list; it is only read while the sound panel is
        // open.
        next.sinks = state.sinks.clone();
        if next.sink.is_empty() {
            next.sink = state.sink.clone();
        }
        for sink in &mut next.sinks {
            sink.active = !next.sink.is_empty() && sink.name == next.sink;
        }
    }
    if *state == next {
        return false;
    }
    *state = next;
    true
}

fn audio_every(shared: &Shared) -> Duration {
    let fast = shared.fast_audio.load(Ordering::Relaxed);
    Duration::from_secs(if fast { 1 } else { 5 })
}

fn net_every(shared: &Shared) -> Duration {
    let fast = shared.fast_net.load(Ordering::Relaxed);
    Duration::from_secs(if fast { 2 } else { 15 })
}

fn bt_every(shared: &Shared) -> Duration {
    let fast = shared.fast_bt.load(Ordering::Relaxed);
    Duration::from_secs(if fast { 3 } else { 30 })
}

/// The DDC/CI thread. Reads and writes block for hundreds of milliseconds
/// (detect + getvcp together can be ~1.4 s), so they never share the audio
/// and network worker. Slider writes are coalesced and only sent once the
/// drag has been quiet for 150 ms; a release forces them immediately.
fn brightness_loop(shared: Arc<Shared>, stop: Arc<AtomicBool>) {
    loop {
        let due = shared.pending_brightness.lock().ok().and_then(|p| {
            p.as_ref().map(|cmd| match cmd {
                BrightnessCmd::Set {
                    force: false, at, ..
                } => *at + BRIGHTNESS_SETTLE,
                _ => Instant::now(),
            })
        });
        shared.brightness_kick.wait(due);
        if stop.load(Ordering::Relaxed) {
            return;
        }
        let cmd = shared.pending_brightness.lock().ok().and_then(|mut p| {
            let ready = match p.as_ref() {
                Some(BrightnessCmd::Refresh(..)) => true,
                Some(BrightnessCmd::Set { force, at, .. }) => {
                    *force || at.elapsed() >= BRIGHTNESS_SETTLE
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
            BrightnessCmd::Refresh(connector, outputs) => {
                let (mut next, detect) = read_brightness(&connector);
                if let Ok(mut s) = shared.state.lock() {
                    next.learn(&s.brightness, detect.as_deref(), &outputs);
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
            notify(&shared.wake);
        }
    }
}

/// Read the power profile (after setting it, when `set` is given) off the
/// frame thread and wake the UI with the answer.
pub fn power_profile_refresh(shared: &Arc<Shared>, set: Option<&'static str>) {
    let sh = shared.clone();
    let _ = std::thread::Builder::new()
        .name("pilo-power".into())
        .spawn(move || {
            if let Some(p) = set {
                let _ = Command::new("powerprofilesctl")
                    .args(["set", p])
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .status();
            }
            let now = run("powerprofilesctl", &["get"]).unwrap_or_default();
            if let Ok(mut p) = sh.power.lock() {
                *p = now.trim().to_string();
            }
            notify(&sh.wake);
        });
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

pub(crate) fn strip_ansi(s: &str) -> String {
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
    st.mic_known = true;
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
    shared.kick.kick();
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
    shared.kick.kick();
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

/// Read one display's brightness for the dashboard. Runs `ddcutil detect` and
/// then `getvcp`; the DDC thread absorbs the ~1.3 s.
///
/// Always re-detects: `ddcutil` numbers displays in i2c-bus order over what
/// is currently plugged in, so unplugging a lower-bus monitor renumbers the
/// rest. A cached number would then read (and write) the wrong screen while
/// `getvcp` still succeeds. The number in the state is only reused for slider
/// writes during the same open, never to skip this detect.
fn read_brightness(connector: &str) -> (BrightnessState, Option<String>) {
    let mut st = BrightnessState {
        connector: connector.to_string(),
        ready: true,
        ..BrightnessState::default()
    };
    let Some(detect) = run("ddcutil", &["detect"]) else {
        st.hint = "ddcutil is not available".into();
        // Not installed is an answer (no monitor has a brightness); a detect
        // that ran and failed is not.
        let missing = Command::new("ddcutil")
            .arg("--version")
            .output()
            .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound);
        return (st, missing.then(String::new));
    };
    let Some(display) = brightness::parse_detect(&detect, connector) else {
        st.hint = format!("no DDC/CI display for {connector}");
        return (st, Some(detect));
    };
    st.display = display;
    let Some((raw, max)) = run(
        "ddcutil",
        &["-d", &display.to_string(), "getvcp", "10", "--brief"],
    )
    .and_then(|out| brightness::parse_vcp(&out)) else {
        st.hint = "this display did not answer DDC/CI".into();
        return (st, Some(detect));
    };
    st.available = true;
    st.raw = raw;
    st.max = max;
    st.percent = brightness::percent_from_raw(raw, max);
    (st, Some(detect))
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
pub fn brightness_refresh(shared: &Shared, connector: &str, outputs: Vec<String>) {
    if connector.is_empty() {
        return;
    }
    // Show "reading…" instead of a stale value from another monitor until
    // the worker answers.
    if let Ok(mut s) = shared.state.lock() {
        s.brightness.reading(connector);
    }
    if let Ok(mut p) = shared.pending_brightness.lock() {
        *p = Some(BrightnessCmd::Refresh(connector.to_string(), outputs));
    }
    shared.brightness_kick.kick();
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
    shared.brightness_kick.kick();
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
    let backend = if prev.backend != NetBackend::Unknown && !full {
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
    keep_signal(prev, &mut st);
    st
}

/// A read put together with the connect task, which belongs to the connect
/// threads and not to the read: it is carried over from `now`, and retired
/// once the link came up or `joined` says its command succeeded.
fn merge_net(now: &NetState, mut st: NetState, joined: Option<&str>) -> NetState {
    st.busy = now.busy;
    st.conn = now.conn.clone();
    // A link that came up is the truth even if the attempt was already
    // marked Failed by the UI timeout (a slow association): retire the row's
    // error instead of leaving "Timed out connecting" under a connected row.
    let up = st.connected
        && !now.conn.target.is_empty()
        && st.ssid == now.conn.target
        && now.conn.phase != crate::model::TaskPhase::Idle;
    if up || joined.is_some_and(|ssid| now.conn.running_for(ssid)) {
        st.conn = crate::model::TaskState::succeed();
        st.busy = false;
    }
    st
}

/// A signal that could not be read keeps the last one read for the same link,
/// rather than showing none.
fn keep_signal(prev: &NetState, st: &mut NetState) {
    if !st.connected || st.ssid.is_empty() || st.signal != 0 || prev.signal == 0 {
        return;
    }
    // Without its access point NetworkManager only gives the profile's name,
    // which need not be the SSID.
    let same_profile =
        st.backend == NetBackend::NetworkManager && !st.wired && prev.detail == st.detail;
    if prev.backend != st.backend || prev.iface != st.iface {
        return;
    }
    if same_profile {
        st.ssid = prev.ssid.clone();
    }
    if prev.ssid == st.ssid {
        st.signal = prev.signal;
    }
}

fn nm_running() -> bool {
    run("nmcli", &["-t", "-f", "RUNNING", "general"])
        .is_some_and(|out| out.trim().eq_ignore_ascii_case("running"))
}

fn detect_net() -> NetBackend {
    // NetworkManager may use iwd as its Wi-Fi backend; in that case iwctl
    // still lists the station, but NetworkManager owns the connection and a
    // direct iwctl connect is aborted. Prefer NetworkManager when it runs.
    if nm_running() {
        return NetBackend::NetworkManager;
    }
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
    if run("connmanctl", &["state"]).is_some() {
        return NetBackend::ConnMan;
    }
    if run("wpa_cli", &["status"]).is_some() {
        return NetBackend::Wpa;
    }
    NetBackend::Generic
}

/// The fields of a line of `nmcli -t` or `-g`, which writes a ':' inside a
/// value as "\:" and a '\' as "\\".
fn nm_fields(line: &str) -> Vec<String> {
    let mut fields = vec![String::new()];
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        let c = match c {
            ':' => {
                fields.push(String::new());
                continue;
            }
            '\\' => chars.next(),
            c => Some(c),
        };
        if let Some(field) = fields.last_mut() {
            field.extend(c);
        }
    }
    fields
}

/// The names of the Wi-Fi profiles in `nmcli -t -f NAME,TYPE connection show`.
fn parse_nm_wifi_names(list: &str) -> Vec<String> {
    list.lines()
        .filter_map(|line| {
            let mut fields = nm_fields(line).into_iter();
            let name = fields.next()?;
            (fields.next()? == "802-11-wireless" && !name.is_empty()).then_some(name)
        })
        .collect()
}

/// Saved Wi-Fi profiles as (connection name, SSID).
fn nm_wifi_profiles() -> Vec<(String, String)> {
    let mut out = Vec::new();
    let Some(list) = run("nmcli", &["-t", "-f", "NAME,TYPE", "connection", "show"]) else {
        return out;
    };
    for name in parse_nm_wifi_names(&list) {
        if let Some(ssid) = run(
            "nmcli",
            &["-g", "802-11-wireless.ssid", "connection", "show", &name],
        ) {
            let ssid = nm_fields(ssid.trim_end_matches('\n')).join(":");
            if !ssid.is_empty() {
                out.push((name, ssid));
            }
        }
    }
    out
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

    // `get-networks` lists what was last seen, without scanning; a station
    // that shows no RSSI has its signal there.
    if full || (st.connected && st.signal == 0) {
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
        if detect_net() == NetBackend::NetworkManager {
            let _ = Command::new("nmcli")
                .args(["dev", "wifi", "rescan"])
                .stderr(Stdio::null())
                .status();
        } else if let Some(dev) = iwd_device() {
            let _ = Command::new("iwctl")
                .args(["station", &dev, "scan"])
                .stderr(Stdio::null())
                .status();
            std::thread::sleep(Duration::from_secs(2));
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

/// Run a command and return (success, combined output). The connect paths
/// report the backend's reason on failure instead of spinning.
/// Run a command with `input` on stdin (passphrases go here, never argv).
fn output_with_stdin(cmd: &str, args: &[&str], input: &str) -> (bool, String) {
    use std::process::Child;
    let mut child: Child = match Command::new(cmd)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
    {
        Ok(c) => c,
        Err(_) => return (false, String::new()),
    };
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(input.as_bytes());
        let _ = stdin.flush();
    }
    match child.wait_with_output() {
        Ok(o) => {
            let mut text = String::from_utf8_lossy(&o.stdout).into_owned();
            text.push_str(&String::from_utf8_lossy(&o.stderr));
            (o.status.success(), strip_ansi(&text))
        }
        Err(_) => (false, String::new()),
    }
}

fn output_of(cmd: &str, args: &[&str]) -> (bool, String) {
    let out = Command::new(cmd).args(args).stdin(Stdio::null()).output();
    match out {
        Ok(o) => {
            let mut text = String::from_utf8_lossy(&o.stdout).into_owned();
            text.push_str(&String::from_utf8_lossy(&o.stderr));
            (o.status.success(), strip_ansi(&text))
        }
        Err(_) => (false, String::new()),
    }
}

/// Quote one argument for `script -c`'s shell (single quotes are the only
/// character that needs escaping).
fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// The command `script -c` runs for an iwd connect. The passphrase is *not*
/// part of it: it goes on stdin so it never shows in argv/cmdline.
fn iwd_connect_command(dev: &str, ssid: &str) -> String {
    format!(
        "iwctl station {} connect {}",
        shell_quote(dev),
        shell_quote(ssid)
    )
}

pub fn net_connect(shared: &Arc<Shared>, ssid: String, passphrase: Option<String>) {
    if let Ok(mut s) = shared.state.lock() {
        s.net.conn = crate::model::TaskState::start(&ssid);
        s.net.busy = true;
    }
    if let Ok(mut c) = shared.connect.lock() {
        c.since = Some(Instant::now());
    }
    // The worker has a new deadline to sleep until.
    shared.kick.kick();
    let sh = shared.clone();
    spawn(move || {
        let pass = passphrase.clone();
        let (ok, mut detail) = if detect_net() == NetBackend::NetworkManager {
            match passphrase.as_ref() {
                Some(p) => output_with_stdin(
                    "nmcli",
                    &["--ask", "dev", "wifi", "connect", ssid.as_str()],
                    &format!("{p}\n"),
                ),
                None => match nm_wifi_profiles()
                    .into_iter()
                    .find(|(_, saved)| saved == &ssid)
                {
                    Some((name, _)) => output_of("nmcli", &["connection", "up", "id", &name]),
                    None => {
                        output_of("nmcli", &["dev", "wifi", "connect", ssid.as_str()])
                    }
                },
            }
        } else if let Some(dev) = iwd_device() {
            match passphrase.as_ref() {
                // iwctl's passphrase prompt only appears on a TTY; `script`
                // gives it a pty and forwards our stdin. The passphrase is on
                // stdin, never in argv: no `--passphrase` here.
                Some(p) => {
                    let command = iwd_connect_command(&dev, &ssid);
                    // `script` is the pty that makes iwctl's prompt
                    // answerable without putting the passphrase in argv. If
                    // it is missing, say so instead of "check the password".
                    if Command::new("script").arg("--version").output().is_err() {
                        (
                            false,
                            "The 'script' utility is missing, so the Wi-Fi passphrase cannot be entered safely".into(),
                        )
                    } else {
                        output_with_stdin(
                            "script",
                            &["-qec", command.as_str(), "/dev/null"],
                            &format!("{p}\n"),
                        )
                    }
                }
                None => output_of("iwctl", &["station", &dev, "connect", &ssid]),
            }
        } else {
            match passphrase.as_ref() {
                Some(p) => output_with_stdin(
                    "nmcli",
                    &["--ask", "dev", "wifi", "connect", ssid.as_str()],
                    &format!("{p}\n"),
                ),
                None => output_of("nmcli", &["dev", "wifi", "connect", ssid.as_str()]),
            }
        };
        // `script` echoes the typed passphrase; never let it become the row
        // error or linger in shared state.
        if let Some(p) = pass.as_ref() {
            if !p.is_empty() {
                detail = detail.replace(p, "***");
            }
        }
        connect_ended(&sh, &ssid, ok, &detail);
    });
}

/// A connect command returned: a failure goes on its row at once, and the
/// worker reads the network now rather than at its next poll.
fn connect_ended(shared: &Shared, ssid: &str, ok: bool, detail: &str) {
    let mut failed = false;
    let mut latest = false;
    if let Ok(mut s) = shared.state.lock() {
        latest = s.net.conn.target == ssid;
        if !ok && s.net.conn.running_for(ssid) {
            let low = detail.to_lowercase();
            let reason = if low.contains("operation aborted")
                || low.contains("authentication")
                || low.contains("wrong")
                || low.contains("invalid passphrase")
            {
                "Wrong password or connection failed".to_string()
            } else {
                detail
                    .lines()
                    .map(str::trim)
                    // `script` echoes the typed passphrase on the first
                    // line; the scrub turned it into ***, which is not a
                    // useful reason.
                    .find(|l| !l.is_empty() && !l.contains("***"))
                    .unwrap_or("Could not connect; check the password.")
                    .to_string()
            };
            s.net.conn = crate::model::TaskState::fail(ssid, reason);
            s.net.busy = false;
            failed = true;
        }
    }
    if let Ok(mut c) = shared.connect.lock() {
        c.ended = true;
        // An older attempt's end leaves the newer one its timeout.
        if latest {
            c.since = None;
            c.joined = ok.then(|| ssid.to_string());
        }
    }
    shared.kick.kick();
    if failed {
        notify(&shared.wake);
    }
}

/// Whether a connect command returned since the last read, and the SSID it
/// joined if it succeeded.
fn take_ended(shared: &Shared) -> (bool, Option<String>) {
    shared
        .connect
        .lock()
        .map(|mut c| (std::mem::take(&mut c.ended), c.joined.take()))
        .unwrap_or_default()
}

/// When the running connect is to be given up on.
fn connect_deadline(shared: &Shared) -> Option<Instant> {
    let since = shared.connect.lock().ok()?.since;
    since.map(|since| since + CONNECT_TIMEOUT)
}

/// Fail a connect that has run too long; true when the state changed.
fn expire_connect(shared: &Shared, now: Instant) -> bool {
    if !connect_deadline(shared).is_some_and(|due| due <= now) {
        return false;
    }
    if let Ok(mut c) = shared.connect.lock() {
        c.since = None;
    }
    let Ok(mut s) = shared.state.lock() else {
        return false;
    };
    if s.net.conn.phase != crate::model::TaskPhase::Running {
        return false;
    }
    let target = s.net.conn.target.clone();
    s.net.conn = crate::model::TaskState::fail(&target, "Timed out connecting");
    s.net.busy = false;
    true
}

pub fn net_disconnect(shared: &Arc<Shared>) {
    if let Ok(mut s) = shared.state.lock() {
        s.net.conn = crate::model::TaskState::succeed();
        s.net.busy = false;
    }
    spawn(|| {
        if detect_net() == NetBackend::NetworkManager {
            if let Some(out) = run(
                "nmcli",
                &["-t", "-f", "NAME,TYPE", "connection", "show", "--active"],
            ) {
                for name in parse_nm_wifi_names(&out) {
                    let _ = Command::new("nmcli")
                        .args(["connection", "down", &name])
                        .stderr(Stdio::null())
                        .status();
                }
            }
        } else if let Some(dev) = iwd_device() {
            let _ = Command::new("iwctl")
                .args(["station", &dev, "disconnect"])
                .stderr(Stdio::null())
                .status();
        }
    });
}

pub fn net_radio(shared: &Shared, on: bool) {
    if let Ok(mut s) = shared.state.lock() {
        s.net.powered = on;
        if !on {
            s.net.conn = crate::model::TaskState::succeed();
            s.net.busy = false;
        }
    }
    spawn(move || {
        if detect_net() == NetBackend::NetworkManager {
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
        let parts = nm_fields(line);
        if parts.len() < 4 {
            continue;
        }
        let (name, ty, state, conn) = (&parts[0], &parts[1], &parts[2], &parts[3]);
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
        // The bar's icon needs the signal of the link only: what
        // NetworkManager already knows, never a scan.
        if !st.ssid.is_empty() {
            let list = run(
                "nmcli",
                &[
                    "-t",
                    "-f",
                    NM_AP_FIELDS,
                    "dev",
                    "wifi",
                    "list",
                    "--rescan",
                    "no",
                ],
            );
            let active = list
                .as_deref()
                .and_then(|l| parse_nm_access_points(l).into_iter().find(|n| n.connected));
            if let Some(ap) = active {
                st.signal = ap.signal;
                st.ssid = ap.ssid;
            }
        }
        return;
    }
    if let Some(wifi) = run("nmcli", &["-t", "-f", NM_AP_FIELDS, "dev", "wifi"]) {
        let saved: Vec<String> = nm_wifi_profiles().into_iter().map(|(_, s)| s).collect();
        for mut ap in parse_nm_access_points(&wifi) {
            ap.known = ap.connected || saved.contains(&ap.ssid);
            if ap.connected {
                st.signal = ap.signal;
                st.ssid = ap.ssid.clone();
                st.connected = true;
            }
            st.networks.push(ap);
        }
    }
}

const NM_AP_FIELDS: &str = "IN-USE,SSID,SIGNAL,SECURITY";

/// The access points in `nmcli -t -f NM_AP_FIELDS dev wifi`, hidden ones left
/// out. Only the one in use is marked known.
fn parse_nm_access_points(list: &str) -> Vec<Net> {
    list.lines()
        .filter_map(|line| {
            let p = nm_fields(line);
            if p.len() < 4 || p[1].is_empty() {
                return None;
            }
            let connected = p[0].trim() == "*";
            Some(Net {
                ssid: p[1].clone(),
                signal: p[2].parse().unwrap_or(0),
                secured: p[3] != "--" && !p[3].is_empty(),
                known: connected,
                connected,
            })
        })
        .collect()
}

/// The signal from `wpa_cli signal_poll`, as a percentage.
fn parse_wpa_signal(poll: &str) -> Option<i32> {
    let rssi: i32 = poll
        .lines()
        .find_map(|l| l.strip_prefix("RSSI="))?
        .trim()
        .parse()
        .ok()?;
    Some((100 + rssi).clamp(0, 100))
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
    if st.connected {
        if let Some(signal) = run("wpa_cli", &["signal_poll"])
            .as_deref()
            .and_then(parse_wpa_signal)
        {
            st.signal = signal;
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

/// `bluetoothctl devices` lines are "Device AA:BB:CC:DD:EE:FF Name"; the
/// name may contain spaces and be missing.
fn bt_device_line(line: &str) -> Option<(String, String)> {
    let t: Vec<&str> = line.trim().splitn(3, ' ').collect();
    if t.len() < 2 || t[0] != "Device" {
        return None;
    }
    Some((t[1].to_string(), t.get(2).unwrap_or(&"").to_string()))
}

/// Read the battery percentage from `bluetoothctl info`: BlueZ prints
/// "Battery Percentage: 0x64 (100)".
fn parse_bt_battery(text: &str) -> Option<u8> {
    let line = text
        .lines()
        .find(|l| l.to_lowercase().contains("battery percentage"))?;
    let rest = line.split(':').nth(1)?.trim();
    if let (Some(a), Some(b)) = (rest.find('('), rest.find(')')) {
        if b > a + 1 {
            return rest[a + 1..b].trim().parse::<u8>().ok();
        }
    }
    let hex = rest.trim().trim_start_matches("0x");
    u8::from_str_radix(hex, 16).ok()
}

/// BlueZ addresses use upper-case colon-separated hex; accept the common
/// lower-case/hyphenless forms and canonicalise them for comparisons.
pub fn normalize_mac(s: &str) -> String {
    let hex: String = s
        .chars()
        .filter(|c| c.is_ascii_hexdigit())
        .map(|c| c.to_ascii_uppercase())
        .collect();
    if hex.len() == 12 {
        hex.as_bytes()
            .chunks(2)
            .map(|c| std::str::from_utf8(c).unwrap_or(""))
            .collect::<Vec<_>>()
            .join(":")
    } else {
        s.trim().to_ascii_uppercase()
    }
}

/// Connected first, then paired, then nearby; names case-insensitively.
fn sort_bt_devices(devices: &mut [BtDevice]) {
    devices.sort_by(|a, b| {
        b.connected
            .cmp(&a.connected)
            .then(b.paired.cmp(&a.paired))
            .then(a.name.to_lowercase().cmp(&b.name.to_lowercase()))
            .then(a.address.cmp(&b.address))
    });
}

fn read_bt(full: bool, found: &HashSet<String>) -> BtState {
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
            if let Some((address, name)) = bt_device_line(line) {
                devices.push(BtDevice {
                    address,
                    name,
                    connected: false,
                    paired: true,
                    battery: None,
                });
            }
        }
    }
    if let Some(conn) = run("bluetoothctl", &["devices", "Connected"]) {
        for line in conn.lines() {
            if let Some((address, name)) = bt_device_line(line) {
                if let Some(d) = devices.iter_mut().find(|d| d.address == address) {
                    d.connected = true;
                } else {
                    devices.push(BtDevice {
                        address,
                        name,
                        connected: true,
                        paired: true,
                        battery: None,
                    });
                }
            }
        }
    }
    if full {
        // "nearby" = known to BlueZ but not paired. Only read the full list
        // (and battery info) while the dashboard needs it.
        if let Some(all) = run("bluetoothctl", &["devices"]) {
            for line in all.lines() {
                if let Some((address, name)) = bt_device_line(line) {
                    // BlueZ's `devices` is a cache of everything ever seen;
                    // only show what the current bounded scan discovered.
                    if found.contains(&normalize_mac(&address))
                        && !devices.iter().any(|d| d.address == address)
                    {
                        devices.push(BtDevice {
                            address,
                            name,
                            connected: false,
                            paired: false,
                            battery: None,
                        });
                    }
                }
            }
        }
        // Battery is only meaningful for a live connection, and each `info`
        // is a process; don't run one per paired device every poll.
        for d in devices.iter_mut().filter(|d| d.paired && d.connected) {
            if let Some(info) = run("bluetoothctl", &["info", &d.address]) {
                d.battery = parse_bt_battery(&info);
            }
        }
    }
    sort_bt_devices(&mut devices);
    st.devices = devices;
    st
}

pub fn bt_connect(shared: &Arc<Shared>, addr: String) {
    let addr = normalize_mac(&addr);
    if let Ok(mut s) = shared.state.lock() {
        s.bt.conn = crate::model::TaskState::start(&addr);
        s.bt.task_kind = crate::model::BtTaskKind::Connect;
        if let Some(d) = s.bt.devices.iter_mut().find(|d| d.address == addr) {
            d.connected = true;
        }
    }
    let sh = shared.clone();
    spawn(move || {
        let (ok, _) = output_of("bluetoothctl", &["connect", &addr]);
        if let Ok(mut s) = sh.state.lock() {
            let is_ours = s.bt.conn.running_for(&addr);
            if let Some(d) = s.bt.devices.iter_mut().find(|d| d.address == addr) {
                d.connected = ok;
            }
            if is_ours {
                s.bt.conn = if ok {
                    crate::model::TaskState::succeed()
                } else {
                    crate::model::TaskState::fail(&addr, "Could not connect")
                };
            }
        }
        notify(&sh.wake);
    });
}

pub fn bt_disconnect(shared: &Arc<Shared>, addr: String) {
    let addr = normalize_mac(&addr);
    if let Ok(mut s) = shared.state.lock() {
        s.bt.conn = crate::model::TaskState::start(&addr);
        s.bt.task_kind = crate::model::BtTaskKind::Disconnect;
        if let Some(d) = s.bt.devices.iter_mut().find(|d| d.address == addr) {
            d.connected = false;
        }
    }
    let sh = shared.clone();
    spawn(move || {
        let (ok, _) = output_of("bluetoothctl", &["disconnect", &addr]);
        if let Ok(mut s) = sh.state.lock() {
            let is_ours = s.bt.conn.running_for(&addr);
            if let Some(d) = s.bt.devices.iter_mut().find(|d| d.address == addr) {
                d.connected = !ok;
            }
            if is_ours {
                s.bt.conn = if ok {
                    crate::model::TaskState::succeed()
                } else {
                    crate::model::TaskState::fail(&addr, "Could not disconnect")
                };
            }
        }
        notify(&sh.wake);
    });
}

/// Pair, trust and connect a nearby device. An interactive `bluetoothctl`
/// registers a KeyboardDisplay agent, so a confirmation prompt can be shown
/// in the dashboard and answered from there.
pub fn bt_pair(shared: &Arc<Shared>, addr: String) {
    let addr = normalize_mac(&addr);
    if let Ok(mut s) = shared.state.lock() {
        if s.bt.conn.phase == crate::model::TaskPhase::Running {
            return;
        }
        s.bt.conn = crate::model::TaskState::start(&addr);
        s.bt.task_kind = crate::model::BtTaskKind::Pair;
        s.bt.prompt = None;
    }
    let sh = shared.clone();
    spawn(move || {
        let result = pair_session(&sh, &addr);
        if let Ok(mut s) = sh.state.lock() {
            if s.bt.conn.running_for(&addr) {
                s.bt.conn = match result {
                    Ok(()) => crate::model::TaskState::succeed(),
                    Err(e) => crate::model::TaskState::fail(&addr, e),
                };
                s.bt.prompt = None;
            }
        }
        *sh.bt_stdin.lock().unwrap_or_else(|e| e.into_inner()) = None;
        notify(&sh.wake);
    });
}

/// The interactive part of pairing. Returns once BlueZ reports success or
/// failure, or after 25 s.
fn pair_session(shared: &Arc<Shared>, addr: &str) -> Result<(), String> {
    let mut child = Command::new("bluetoothctl")
        .args(["--agent", "KeyboardDisplay"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| "Could not start bluetoothctl".to_string())?;
    let Some(mut stdin) = child.stdin.take() else {
        return Err("Could not talk to bluetoothctl".into());
    };
    let Some(stdout) = child.stdout.take() else {
        return Err("Could not read bluetoothctl".into());
    };
    let _ = writeln!(stdin, "pair {addr}");
    let _ = stdin.flush();
    // Keep stdin in Shared while BlueZ may ask for a confirmation; the
    // dashboard writes "yes"/"no" there.
    *shared.bt_stdin.lock().unwrap_or_else(|e| e.into_inner()) = Some(stdin);
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if tx.send(line).is_err() {
                break;
            }
        }
    });
    let started = Instant::now();
    let mut outcome: Option<Result<(), String>> = None;
    while outcome.is_none() {
        match rx.recv_timeout(Duration::from_millis(200)) {
            Ok(line) => {
                let low = line.to_lowercase();
                if low.contains("confirm passkey")
                    || low.contains("(yes/no)")
                    || low.contains("request confirmation")
                {
                    if let Ok(mut s) = shared.state.lock() {
                        s.bt.prompt = Some(line.trim().to_string());
                    }
                    notify(&shared.wake);
                } else if low.contains("pairing successful") || low.contains("already paired") {
                    outcome = Some(Ok(()));
                } else if low.contains("failed to pair")
                    || low.contains("authenticationfailed")
                    || low.contains("authentication failed")
                    || low.contains("not available")
                {
                    outcome = Some(Err("Pairing failed".into()));
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if started.elapsed() > Duration::from_secs(25) {
                    outcome = Some(Err("Pairing timed out".into()));
                }
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                outcome = Some(Err("Pairing ended unexpectedly".into()));
            }
        }
    }
    let mut stdin = shared
        .bt_stdin
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .take();
    if let Some(s) = stdin.as_mut() {
        let _ = writeln!(s, "quit");
        let _ = s.flush();
    }
    drop(stdin);
    let _ = child.kill();
    let _ = child.wait();
    let outcome = outcome.unwrap_or_else(|| Err("Pairing failed".into()));
    if outcome.is_ok() {
        let _ = output_of("bluetoothctl", &["trust", addr]);
        let (ok, detail) = output_of("bluetoothctl", &["connect", addr]);
        if !ok {
            let reason = detail
                .lines()
                .map(str::trim)
                .find(|l| !l.is_empty())
                .unwrap_or("Paired, but could not connect");
            return Err(reason.to_string());
        }
    }
    outcome
}

/// Answer BlueZ's confirmation prompt.
pub fn bt_prompt_answer(shared: &Shared, accept: bool) {
    if let Ok(mut s) = shared.bt_stdin.lock() {
        if let Some(stdin) = s.as_mut() {
            let _ = writeln!(stdin, "{}", if accept { "yes" } else { "no" });
            let _ = stdin.flush();
        }
    }
    if let Ok(mut s) = shared.state.lock() {
        s.bt.prompt = None;
    }
}

/// `[NEW] Device AA:BB:CC:DD:EE:FF Name` (or a `[CHG]` update while the scan
/// is running) from a `scan on` session. `bluetoothctl` 5.88 colours these
/// lines even when stdout is a pipe, and the escape that colours the tag eats
/// its opening bracket, so a real line reads `NEW] Device …` once stripped.
fn parse_scan_device(line: &str) -> Option<String> {
    let clean = strip_ansi(line);
    let t = clean.trim();
    let t = t.strip_prefix('[').unwrap_or(t);
    let t = t
        .strip_prefix("NEW]")
        .or_else(|| t.strip_prefix("CHG]"))?
        .trim();
    let rest = t.strip_prefix("Device ")?;
    let addr = rest.split_whitespace().next()?;
    Some(normalize_mac(addr))
}

/// A bounded discovery scan: 20 s at most, not left running in the
/// background. Started when the Bluetooth section opens. Only addresses the
/// scan reports as NEW are recorded, so BlueZ's older cache does not show up
/// as "nearby".
pub fn bt_scan_start(shared: &Arc<Shared>) {
    if shared.bt_scan.swap(true, Ordering::SeqCst) {
        return;
    }
    if let Ok(mut f) = shared.bt_found.lock() {
        f.clear();
    }
    if let Ok(mut s) = shared.state.lock() {
        s.bt.scanning = true;
        s.bt.prompt = None;
    }
    let sh = shared.clone();
    spawn(move || {
        if let Ok(mut child) = Command::new("bluetoothctl")
            .args(["--timeout", "20", "scan", "on"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
        {
            if let Some(out) = child.stdout.take() {
                for line in BufReader::new(out).lines().map_while(Result::ok) {
                    if let Some(addr) = parse_scan_device(&line) {
                        if let Ok(mut f) = sh.bt_found.lock() {
                            f.insert(addr);
                        }
                    }
                }
            }
            let _ = child.wait();
        }
        sh.bt_scan.store(false, Ordering::SeqCst);
        if let Ok(mut s) = sh.state.lock() {
            s.bt.scanning = false;
        }
        notify(&sh.wake);
    });
}

pub fn bt_scan_stop(shared: &Arc<Shared>) {
    if !shared.bt_scan.swap(false, Ordering::SeqCst) {
        return;
    }
    if let Ok(mut s) = shared.state.lock() {
        s.bt.scanning = false;
    }
    let sh = shared.clone();
    spawn(move || {
        let _ = Command::new("bluetoothctl")
            .args(["scan", "off"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        notify(&sh.wake);
    });
}

pub fn bt_power(shared: &Arc<Shared>, on: bool) {
    if let Ok(mut s) = shared.state.lock() {
        s.bt.powered = on;
        if !on {
            s.bt.conn = crate::model::TaskState::succeed();
            s.bt.scanning = false;
            for d in &mut s.bt.devices {
                d.connected = false;
            }
        }
    }
    let sh = shared.clone();
    spawn(move || {
        let _ = Command::new("bluetoothctl")
            .args(["power", if on { "on" } else { "off" }])
            .stderr(Stdio::null())
            .status();
        notify(&sh.wake);
    });
}

/// Ask the worker for fast refreshes while a panel is open.
pub fn set_fast(shared: &Shared, net: bool, audio: bool, bt: bool) {
    // Called every frame: only a change is worth waking the worker for.
    let changed = [
        (&shared.fast_net, net),
        (&shared.fast_audio, audio),
        (&shared.fast_bt, bt),
    ]
    .map(|(flag, on)| flag.swap(on, Ordering::Relaxed) != on);
    if changed.contains(&true) {
        shared.kick.kick();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_kick_before_the_wait_is_not_lost() {
        let kick = Kick::default();
        kick.kick();
        let started = Instant::now();
        kick.wait(Some(started + Duration::from_secs(5)));
        kick.wait(Some(Instant::now() + Duration::from_millis(20)));
        let took = started.elapsed();
        assert!(took >= Duration::from_millis(20), "second wait times out");
        assert!(took < Duration::from_secs(1), "first wait returns at once");
    }

    #[test]
    fn a_kick_wakes_a_wait_without_a_deadline() {
        let kick = Arc::new(Kick::default());
        let other = kick.clone();
        let t = std::thread::spawn(move || other.wait(None));
        kick.kick();
        t.join().unwrap();
    }

    #[test]
    fn any_audio_difference_counts_as_a_change() {
        let base = AudioState {
            volume: 0.5,
            mic_volume: 0.5,
            mic_available: true,
            mic_known: true,
            ..AudioState::default()
        };
        let mut state = base.clone();
        assert!(!take_audio(&mut state, base.clone(), false));
        for change in [
            |a: &mut AudioState| a.mic_volume = 0.7,
            |a: &mut AudioState| a.mic_muted = true,
            |a: &mut AudioState| a.mic_available = false,
            |a: &mut AudioState| a.volume = 0.7,
        ] {
            let mut state = base.clone();
            let mut next = base.clone();
            change(&mut next);
            assert!(take_audio(&mut state, next.clone(), false));
            assert!(state == next);
        }
    }

    #[test]
    fn a_light_read_keeps_the_outputs_and_moves_the_active_mark() {
        let sink = |name: &str, active| Sink {
            name: name.into(),
            description: name.into(),
            active,
        };
        let mut state = AudioState {
            sink: "a".into(),
            sinks: vec![sink("a", true), sink("b", false)],
            ..AudioState::default()
        };
        let next = AudioState {
            sink: "b".into(),
            ..AudioState::default()
        };
        assert!(take_audio(&mut state, next, false));
        let active: Vec<bool> = state.sinks.iter().map(|s| s.active).collect();
        assert_eq!(active, [false, true]);
    }

    #[test]
    fn nmcli_colons_and_backslashes_stay_in_their_field() {
        assert_eq!(nm_fields(r"*:Home\:5G \\ net:78:WPA2"), [
            "*",
            r"Home:5G \ net",
            "78",
            "WPA2"
        ]);
        assert_eq!(nm_fields(" ::0:"), [" ", "", "0", ""]);
    }

    #[test]
    fn access_points_are_read_with_their_whole_name() {
        let list = " :Other:40:--\n*:My\\:Net:78:WPA2\n ::20:WPA2\n";
        let found = parse_nm_access_points(list);
        let read: Vec<_> = found
            .iter()
            .map(|n| (n.ssid.as_str(), n.signal, n.secured, n.connected))
            .collect();
        assert_eq!(
            read,
            [("Other", 40, false, false), ("My:Net", 78, true, true)]
        );
    }

    #[test]
    fn saved_profile_names_keep_their_colons() {
        let list = "Home\\: upstairs:802-11-wireless\nWired connection 1:802-3-ethernet\n";
        assert_eq!(parse_nm_wifi_names(list), ["Home: upstairs"]);
    }

    #[test]
    fn a_settled_value_is_in_the_state_before_it_stops_being_pending() {
        let state = Mutex::new(Snapshot::default());
        let pending = Mutex::new(Some((0.5, Instant::now())));
        assert_eq!(take_settled(&pending, &state, |a| &mut a.volume), None);
        assert!(pending.lock().unwrap().is_some());

        let settled = Instant::now().checked_sub(VOLUME_SETTLE).unwrap();
        *pending.lock().unwrap() = Some((0.5, settled));
        assert_eq!(take_settled(&pending, &state, |a| &mut a.volume), Some(0.5));
        assert!(pending.lock().unwrap().is_none());
        assert_eq!(state.lock().unwrap().audio.volume, 0.5);
    }

    #[test]
    fn wpa_signal_poll_is_read_as_a_percentage() {
        assert_eq!(parse_wpa_signal("RSSI=-55\nLINKSPEED=866\n"), Some(45));
        assert_eq!(parse_wpa_signal("FAIL\n"), None);
    }

    #[test]
    fn a_failed_signal_read_keeps_the_last_of_the_same_link() {
        let link = |backend, ssid: &str, signal, detail: &str| NetState {
            backend,
            connected: true,
            iface: "wlan0".into(),
            ssid: ssid.into(),
            signal,
            detail: detail.into(),
            ..NetState::default()
        };
        let kept = |prev: &NetState, mut st: NetState| {
            keep_signal(prev, &mut st);
            (st.signal, st.ssid)
        };
        let nm = NetBackend::NetworkManager;
        let prev = link(nm, "Home", 70, "Home 1");
        // The failed read knows only the profile's name.
        assert_eq!(kept(&prev, link(nm, "Home 1", 0, "Home 1")), (70, "Home".into()));
        assert_eq!(kept(&prev, link(nm, "Cafe", 0, "Cafe")), (0, "Cafe".into()));
        assert_eq!(kept(&prev, link(nm, "Home", 55, "Home 1")), (55, "Home".into()));
        let iwd = NetBackend::Iwd;
        let prev = link(iwd, "Home", 70, "connected");
        assert_eq!(kept(&prev, link(iwd, "Home", 0, "connected")), (70, "Home".into()));
        assert_eq!(kept(&prev, link(iwd, "Cafe", 0, "connected")), (0, "Cafe".into()));
        let mut down = link(iwd, "Home", 0, "disconnected");
        down.connected = false;
        assert_eq!(kept(&prev, down).0, 0);
    }

    fn test_shared() -> (Shared, OwnedFd) {
        let (read, write) = wake_pipe();
        let shared = Shared {
            kick: Kick::default(),
            brightness_kick: Kick::default(),
            state: Mutex::new(Snapshot::default()),
            pending_volume: Mutex::new(None),
            pending_mic: Mutex::new(None),
            audio_event: Mutex::new(None),
            pending_brightness: Mutex::new(None),
            connect: Mutex::default(),
            power: Mutex::new(String::new()),
            wake: write,
            bt_stdin: Mutex::new(None),
            bt_found: Mutex::new(HashSet::new()),
            bt_scan: AtomicBool::new(false),
            fast_net: AtomicBool::new(false),
            fast_audio: AtomicBool::new(false),
            fast_bt: AtomicBool::new(false),
        };
        (shared, read)
    }

    fn connecting(ssid: &str) -> Shared {
        let (shared, _) = test_shared();
        shared.state.lock().unwrap().net.conn = crate::model::TaskState::start(ssid);
        shared.state.lock().unwrap().net.busy = true;
        shared.connect.lock().unwrap().since = Some(Instant::now());
        shared
    }

    fn joined_to(ssid: &str) -> NetState {
        NetState {
            connected: !ssid.is_empty(),
            ssid: ssid.into(),
            ..NetState::default()
        }
    }

    #[test]
    fn a_returned_connect_is_read_at_once_and_shows_its_result() {
        use crate::model::TaskPhase;
        // Success ends the task, even when the read names the link otherwise.
        let sh = connecting("Home");
        connect_ended(&sh, "Home", true, "");
        assert_eq!(connect_deadline(&sh), None);
        let (ended, joined) = take_ended(&sh);
        assert!(ended);
        let now = sh.snapshot().net;
        let next = merge_net(&now, joined_to("Home 1"), joined.as_deref());
        assert_eq!((next.conn.phase, next.busy), (TaskPhase::Idle, false));
        assert_eq!(take_ended(&sh), (false, None));

        // Failure is on the row already, and the read keeps it.
        let sh = connecting("Home");
        connect_ended(&sh, "Home", false, "Error: no network\n");
        let now = sh.snapshot().net;
        assert_eq!(now.conn.error, "Error: no network");
        assert!(!now.busy);
        let (ended, joined) = take_ended(&sh);
        assert_eq!((ended, joined.as_deref()), (true, None));
        assert_eq!(merge_net(&now, joined_to("Cafe"), None).conn, now.conn);
    }

    #[test]
    fn a_read_does_not_undo_what_happened_while_it_ran() {
        let sh = connecting("Home");
        assert!(expire_connect(&sh, Instant::now() + CONNECT_TIMEOUT));
        // The read was begun while the task was still running.
        let next = merge_net(&sh.snapshot().net, joined_to(""), None);
        assert_eq!(next.conn.error, "Timed out connecting");
        // A link that comes up later is the truth.
        let next = merge_net(&next, joined_to("Home"), None);
        assert_eq!(next.conn, crate::model::TaskState::succeed());
    }

    #[test]
    fn a_hung_connect_times_out_once() {
        let sh = connecting("Home");
        assert!(!expire_connect(&sh, Instant::now()));
        assert!(connect_deadline(&sh).is_some());
        let later = Instant::now() + CONNECT_TIMEOUT;
        assert!(expire_connect(&sh, later));
        assert_eq!(connect_deadline(&sh), None);
        assert!(!expire_connect(&sh, later));
        assert!(!sh.snapshot().net.busy);
    }

    #[test]
    fn an_older_connect_ending_leaves_the_newer_one_running() {
        let sh = connecting("Cafe");
        connect_ended(&sh, "Home", true, "");
        assert!(connect_deadline(&sh).is_some());
        assert_eq!(take_ended(&sh), (true, None));
        assert!(sh.snapshot().net.conn.running_for("Cafe"));
    }

    #[test]
    fn matches_compares_the_worker_state_without_cloning() {
        let (shared, read) = test_shared();
        drop(read);
        let snap = Snapshot::default();
        assert!(shared.matches(&snap.net, &snap.bt, &snap.audio, &snap.brightness));
        if let Ok(mut s) = shared.state.lock() {
            s.net.ssid = "changed".into();
        }
        assert!(!shared.matches(&snap.net, &snap.bt, &snap.audio, &snap.brightness));
        let next = shared.snapshot();
        assert_eq!(next.net.ssid, "changed");
    }

    #[test]
    fn the_iwd_command_never_contains_the_passphrase() {
        let cmd = iwd_connect_command("wlan0", "My Home");
        assert_eq!(cmd, "iwctl station 'wlan0' connect 'My Home'");
        // The passphrase travels on stdin in net_connect; if it were put in
        // the command this assertion would catch it.
        assert!(!cmd.contains("hunter2"));
        assert_eq!(shell_quote("O'Brien"), "'O'\\''Brien'");
    }

    #[test]
    fn bluetooth_addresses_normalise_to_bluez_form() {
        assert_eq!(normalize_mac("aa:bb:cc:dd:ee:ff"), "AA:BB:CC:DD:EE:FF");
        assert_eq!(normalize_mac("AA-BB-CC-DD-EE-FF"), "AA:BB:CC:DD:EE:FF");
        assert_eq!(normalize_mac("aabbccddeeff"), "AA:BB:CC:DD:EE:FF");
        assert_eq!(normalize_mac("not-a-mac"), "NOT-A-MAC");
    }

    #[test]
    fn bluez_battery_percentage_parses_both_forms() {
        let info =
            "Device AA:BB:CC:DD:EE:FF\n\tName: Headphones\n\tBattery Percentage: 0x64 (100)\n";
        assert_eq!(parse_bt_battery(info), Some(100));
        let info = "Battery Percentage: 0x37 (55)\n";
        assert_eq!(parse_bt_battery(info), Some(55));
        let info = "Battery Percentage: 0x2a\n";
        assert_eq!(parse_bt_battery(info), Some(42));
        assert_eq!(parse_bt_battery("Name: No battery\n"), None);
        assert_eq!(parse_bt_battery("Battery Percentage: garbage\n"), None);
    }

    #[test]
    fn only_new_scan_lines_are_taken_as_nearby() {
        assert_eq!(
            parse_scan_device("[NEW] Device aa:bb:cc:dd:ee:ff Headphones"),
            Some("AA:BB:CC:DD:EE:FF".into())
        );
        assert_eq!(
            parse_scan_device("[NEW] Device AA:BB:CC:DD:EE:FF"),
            Some("AA:BB:CC:DD:EE:FF".into())
        );
        assert_eq!(
            parse_scan_device("[CHG] Device AA:BB:CC:DD:EE:FF RSSI: -60"),
            Some("AA:BB:CC:DD:EE:FF".into())
        );
        assert_eq!(parse_scan_device("[DEL] Device AA:BB:CC:DD:EE:FF"), None);
    }

    #[test]
    fn coloured_scan_lines_still_name_the_device() {
        // bluetoothctl 5.88 wraps the tag in an SGR sequence even on a pipe,
        // so the line has no literal "[NEW]" in it.
        assert_eq!(
            parse_scan_device("\u{1b}[0;92mNEW\u{1b}[0m] Device 7C:66:EF:51:A5:57 DualSense"),
            Some("7C:66:EF:51:A5:57".into())
        );
        assert_eq!(
            parse_scan_device("\u{1b}[0;93mCHG\u{1b}[0m] Device AA:BB:CC:DD:EE:FF RSSI: -60"),
            Some("AA:BB:CC:DD:EE:FF".into())
        );
        assert_eq!(
            parse_scan_device("\u{1b}[0;91mDEL\u{1b}[0m] Device AA:BB:CC:DD:EE:FF"),
            None
        );
    }

    #[test]
    fn bluetooth_devices_sort_connected_paired_then_name() {
        let d = |name: &str, connected: bool, paired: bool| BtDevice {
            name: name.into(),
            address: format!("AA:BB:CC:DD:EE:{:02X}", name.len()),
            connected,
            paired,
            battery: None,
        };
        let mut v = vec![
            d("zulu", false, false),
            d("Alpha", false, true),
            d("mike", true, true),
            d("bravo", false, true),
        ];
        sort_bt_devices(&mut v);
        let names: Vec<&str> = v.iter().map(|d| d.name.as_str()).collect();
        assert_eq!(names, ["mike", "Alpha", "bravo", "zulu"]);
    }

    #[test]
    fn a_bluetooth_device_line_keeps_names_with_spaces() {
        assert_eq!(
            bt_device_line("Device AA:BB:CC:DD:EE:FF Arctis Nova Pro"),
            Some(("AA:BB:CC:DD:EE:FF".into(), "Arctis Nova Pro".into()))
        );
        assert_eq!(
            bt_device_line("Device AA:BB:CC:DD:EE:FF"),
            Some(("AA:BB:CC:DD:EE:FF".into(), String::new()))
        );
        assert_eq!(bt_device_line("not a device"), None);
    }
}
