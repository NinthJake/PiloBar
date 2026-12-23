//! The freedesktop notification daemon and its small D-Bus command queue.
//!
//! Pilo owns `org.freedesktop.Notifications`; toasts are drawn by the shell.
//! The worker thread owns the bus connection; the UI gets new notifications
//! through a queue + wake pipe and asks for Close/Action through a second
//! queue with a wake pipe of its own; the thread sleeps until the bus or that
//! pipe has something for it.

use std::collections::HashMap;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use dbus::blocking::Connection;
use dbus::channel::{BusType, Channel, MatchingReceiver, Sender};
use dbus::message::MatchRule;
use dbus::Message;

#[derive(Clone, Debug)]
pub struct RawNotif {
    pub id: u32,
    pub app: String,
    pub summary: String,
    pub body: String,
    pub icon: String,
    pub actions: Vec<(String, String)>,
    pub urgency: u8,
    pub timeout_ms: i32,
    pub replaces: u32,
}

#[derive(Clone, Debug)]
pub enum Cmd {
    Close(u32),
    Expire(u32),
    Invoke(u32, String),
}

#[derive(Default)]
pub struct Shared {
    pub incoming: Mutex<Vec<RawNotif>>,
    /// Notifications the sender withdrew: the UI drops them too.
    pub closed: Mutex<Vec<u32>>,
    pub commands: Mutex<Vec<Cmd>>,
    /// Write end of the pipe that says `commands` or `stop` changed.
    wake_daemon: Mutex<Option<OwnedFd>>,
    pub next_id: Mutex<u32>,
}

static SHARED: OnceLock<Arc<Shared>> = OnceLock::new();

impl Shared {
    fn wake_daemon(&self) {
        if let Ok(fd) = self.wake_daemon.lock() {
            if let Some(fd) = fd.as_ref() {
                let _ = unsafe { libc::write(fd.as_raw_fd(), [1u8].as_ptr() as *const _, 1) };
            }
        }
    }

    fn push(&self, cmd: Cmd) {
        // With the thread gone nobody would ever drain the queue.
        if self.wake_daemon.lock().is_ok_and(|w| w.is_none()) {
            return;
        }
        if let Ok(mut q) = self.commands.lock() {
            q.push(cmd);
        }
        self.wake_daemon();
    }

    /// The thread is ending: forget what was queued for it.
    fn daemon_gone(&self) {
        if let Ok(mut w) = self.wake_daemon.lock() {
            *w = None;
        }
        if let Ok(mut q) = self.commands.lock() {
            q.clear();
        }
    }
}

pub struct Daemon {
    pub fd: OwnedFd,
    pub shared: Arc<Shared>,
    stop: Arc<AtomicBool>,
}

impl Drop for Daemon {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        self.shared.wake_daemon();
    }
}

fn wake_pipe() -> (OwnedFd, OwnedFd) {
    let mut fds = [0i32; 2];
    unsafe {
        libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC | libc::O_NONBLOCK);
        (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1]))
    }
}

pub fn start() -> Option<Daemon> {
    let shared = SHARED.get_or_init(|| Arc::new(Shared::default())).clone();
    let (read, write) = wake_pipe();
    let stop = Arc::new(AtomicBool::new(false));
    let (woken, wake_daemon) = wake_pipe();
    if let Ok(mut w) = shared.wake_daemon.lock() {
        *w = Some(wake_daemon);
    }
    let sh = shared.clone();
    let sp = stop.clone();
    std::thread::Builder::new()
        .name("notifications".into())
        .spawn(move || {
            if let Err(e) = run(sh.clone(), write, woken, sp) {
                eprintln!("pilo: notification daemon: {e}");
                sh.daemon_gone();
            }
        })
        .ok()?;
    Some(Daemon {
        fd: read,
        shared,
        stop,
    })
}

fn run(
    shared: Arc<Shared>,
    mut wake: OwnedFd,
    woken: OwnedFd,
    stop: Arc<AtomicBool>,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let mut channel = Channel::get_private(BusType::Session)?;
    channel.set_watch_enabled(true);
    let conn = Connection::from(channel);
    let reply = conn.request_name("org.freedesktop.Notifications", false, false, false)?;
    if reply as u32 == 2 {
        eprintln!("pilo: another notification daemon owns org.freedesktop.Notifications");
    }

    let rule = MatchRule::new_method_call();
    let sh = shared.clone();
    conn.start_receive(
        rule.clone(),
        Box::new(move |msg: Message, conn: &Connection| {
            if let Err(e) = handle(&sh, conn, &msg, &mut wake) {
                eprintln!("pilo: notification call: {e}");
            }
            true
        }),
    );

    while !stop.load(Ordering::Relaxed) {
        // Empty both queues before sleeping: a call's handler can queue a
        // command, and flushing a reply can read more calls off the socket,
        // which then no longer shows on it.
        loop {
            while conn.process(Duration::ZERO)? {}
            drain_commands(&shared, &conn)?;
            if !conn.channel().has_messages_to_send() {
                break;
            }
            conn.channel().flush();
        }
        wait_for_work(conn.channel().watch().fd, woken.as_raw_fd());
        if !conn.channel().is_connected() {
            return Err("lost the session bus".into());
        }
    }
    Ok(())
}

/// Block until the bus or the wake pipe is readable, and empty the pipe.
fn wait_for_work(bus: i32, woken: i32) {
    let mut fds = [bus, woken].map(|fd| libc::pollfd {
        fd,
        events: libc::POLLIN,
        revents: 0,
    });
    // An interrupted poll just goes round the loop again.
    unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, -1) };
    let mut buf = [0u8; 64];
    while unsafe { libc::read(woken, buf.as_mut_ptr() as *mut _, buf.len()) } > 0 {}
}

fn drain_commands(
    shared: &Shared,
    conn: &Connection,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let cmds: Vec<Cmd> = shared
        .commands
        .lock()
        .map(|mut c| c.drain(..).collect())
        .unwrap_or_default();
    for cmd in cmds {
        match cmd {
            Cmd::Close(id) => signal_closed(conn, id, 2)?,
            Cmd::Expire(id) => signal_closed(conn, id, 1)?,
            Cmd::Invoke(id, key) => {
                signal_action(conn, id, &key)?;
                signal_closed(conn, id, 2)?;
            }
        }
    }
    Ok(())
}

fn signal_closed(
    conn: &Connection,
    id: u32,
    reason: u32,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let msg = Message::new_signal(
        "/org/freedesktop/Notifications",
        "org.freedesktop.Notifications",
        "NotificationClosed",
    )?
    .append2(id, reason);
    let _ = conn.send(msg);
    Ok(())
}

fn signal_action(
    conn: &Connection,
    id: u32,
    key: &str,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let msg = Message::new_signal(
        "/org/freedesktop/Notifications",
        "org.freedesktop.Notifications",
        "ActionInvoked",
    )?
    .append2(id, key);
    let _ = conn.send(msg);
    Ok(())
}

fn handle(
    shared: &Shared,
    conn: &Connection,
    msg: &Message,
    wake: &mut OwnedFd,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let member = msg.member().map(|m| m.to_string()).unwrap_or_default();
    let iface = msg.interface().map(|i| i.to_string()).unwrap_or_default();
    if iface != "org.freedesktop.Notifications" {
        return Ok(());
    }
    match member.as_str() {
        "Notify" => {
            let mut it = msg.iter_init();
            // `Iter::get` reads the current argument; `next` advances.
            let app: String = it.get().unwrap_or_default();
            it.next();
            let replaces: u32 = it.get().unwrap_or(0);
            it.next();
            let app_icon: String = it.get().unwrap_or_default();
            it.next();
            let summary: String = it.get().unwrap_or_default();
            it.next();
            let body: String = it.get().unwrap_or_default();
            it.next();
            let raw_actions: Vec<String> = it.get().unwrap_or_default();
            it.next();
            let hints: HashMap<String, dbus::arg::Variant<Box<dyn dbus::arg::RefArg>>> =
                it.get().unwrap_or_default();
            it.next();
            let timeout_ms: i32 = it.get().unwrap_or(-1);

            let id = if replaces != 0 {
                replaces
            } else {
                let mut n = shared.next_id.lock().unwrap_or_else(|e| e.into_inner());
                *n = n.wrapping_add(1).max(1);
                *n
            };
            let mut actions = Vec::new();
            for pair in raw_actions.chunks(2) {
                if pair.len() == 2 {
                    actions.push((pair[0].clone(), pair[1].clone()));
                }
            }
            let urgency = hints.get("urgency").and_then(|v| v.0.as_u64()).unwrap_or(1) as u8;
            let mut icon = app_icon;
            if icon.is_empty() {
                if let Some(v) = hints.get("image-path").or_else(|| hints.get("image_path")) {
                    if let Some(s) = v.0.as_str() {
                        icon = s.to_string();
                    }
                }
            }
            let n = RawNotif {
                id,
                app,
                summary,
                body,
                icon,
                actions,
                urgency,
                timeout_ms,
                replaces,
            };
            if let Ok(mut q) = shared.incoming.lock() {
                q.push(n);
            }
            let reply = msg.method_return().append1(id);
            let _ = conn.send(reply);
            let _ = unsafe { libc::write(wake.as_raw_fd(), [1u8].as_ptr() as *const _, 1) };
        }
        "CloseNotification" => {
            // Real clients send `u`; gdbus guesses `i` from the literal.
            let id: u32 = msg
                .get1::<u32>()
                .or_else(|| msg.get1::<i32>().map(|v| v.max(0) as u32))
                .unwrap_or(0);
            if let Ok(mut q) = shared.closed.lock() {
                q.push(id);
            }
            if let Ok(mut q) = shared.commands.lock() {
                q.push(Cmd::Close(id));
            }
            let _ = conn.send(msg.method_return());
            let _ = unsafe { libc::write(wake.as_raw_fd(), [1u8].as_ptr() as *const _, 1) };
        }
        "GetCapabilities" => {
            let caps = vec![
                "body".to_string(),
                "actions".to_string(),
                "image".to_string(),
            ];
            let _ = conn.send(msg.method_return().append1(caps));
        }
        "GetServerInformation" => {
            let _ = conn.send(
                msg.method_return()
                    .append3("pilo", "pilo", "0.1")
                    .append1("1.2"),
            );
        }
        _ => {
            let _ = conn.send(msg.method_return());
        }
    }
    Ok(())
}

pub fn expire(id: u32) {
    if let Some(sh) = SHARED.get() {
        sh.push(Cmd::Expire(id));
    }
}

pub fn close(id: u32) {
    if let Some(sh) = SHARED.get() {
        sh.push(Cmd::Close(id));
    }
}

pub fn invoke(id: u32, key: &str) {
    if let Some(sh) = SHARED.get() {
        sh.push(Cmd::Invoke(id, key.to_string()));
    }
}

/// UI side: pull everything the daemon received since the last frame.
pub fn take_incoming(shared: &Shared) -> Vec<RawNotif> {
    shared
        .incoming
        .lock()
        .map(|mut q| q.drain(..).collect())
        .unwrap_or_default()
}

pub fn take_closed(shared: &Shared) -> Vec<u32> {
    shared
        .closed
        .lock()
        .map(|mut q| q.drain(..).collect())
        .unwrap_or_default()
}
