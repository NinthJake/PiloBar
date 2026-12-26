#![allow(dead_code)] // ported toolkit primitives kept for the GPU/panel work
//! pilo — a small, fast Wayland bar for Hyprland.
//!
//! The binary is the integration layer: connect to the compositor, run one
//! `poll()` over every event source, drive [`AppState`]. Rendering is pure
//! (scene + CPU rasterizer); services and compositor state live on worker
//! threads that wake this loop through pipes.

mod app;
mod bar;
mod config;
mod file_search;
mod arrange;
mod history;
mod holidays;
mod ipc;
mod model;
mod notifications;
mod panels;
mod services;
mod settings;
mod settings_groups;
mod settings_window;
mod ui;
mod wl;

use std::error::Error;
use std::os::fd::AsRawFd;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use wayland_client::Connection;

use app::AppState;
use ui::render::font::{FontSet, Painter};

static STOP: AtomicBool = AtomicBool::new(false);

fn load_first(paths: &[&str]) -> Option<Painter> {
    paths.iter().find_map(|p| Painter::new(p).ok())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Src {
    Wayland,
    Tick,
    Compositor,
    Services,
    Files,
    Wallpaper,
    Gallery,
    Blend,
    Notifications,
    Control,
}

fn main() -> Result<(), Box<dyn Error>> {
    // `pilo <command>`: act as the client of the running bar.
    let args: Vec<String> = std::env::args().skip(1).collect();
    if !args.is_empty() {
        std::process::exit(ipc::client(&args));
    }

    // The control socket is also the single-instance lock.
    let control = match ipc::Server::bind() {
        Ok(s) => Some(s),
        Err(e) if e.kind() == std::io::ErrorKind::AddrInUse => {
            eprintln!("pilo: {e}; exiting");
            return Ok(());
        }
        Err(e) => {
            eprintln!("pilo: control socket unavailable: {e}");
            None
        }
    };

    unsafe {
        libc::mallopt(libc::M_ARENA_MAX, 2);
        libc::mallopt(libc::M_MMAP_THRESHOLD, 128 * 1024);
        libc::signal(libc::SIGINT, on_sig as *const () as usize);
        libc::signal(libc::SIGTERM, on_sig as *const () as usize);
    }

    let emoji = config::EMOJI_FONTS
        .iter()
        .find_map(|p| ui::render::font::Emoji::new(p).ok())
        .map(std::rc::Rc::new);
    let mono = load_first(config::MONO_FONTS)
        .ok_or("no usable mono font found")?
        .with_emoji(emoji.clone());
    let sans = load_first(config::SANS_FONTS)
        .unwrap_or_else(|| load_first(config::MONO_FONTS).expect("mono font vanished"))
        .with_emoji(emoji);
    let fonts = FontSet::new(mono, sans);

    settings::init();
    let conn = Connection::connect_to_env()?;
    let (globals, mut evq) = wayland_client::globals::registry_queue_init::<AppState>(&conn)?;
    let qh = evq.handle();

    let worker = services::start();
    services::quick::refresh();
    let mut app = AppState::new(fonts, worker);
    app.qh = Some(qh.clone());
    for g in globals.contents().clone_list() {
        app.on_global(globals.registry(), g.name, &g.interface, g.version, &qh);
    }
    // Bindings are only announced on the next roundtrip; that also delivers
    // each output's name and scale before surfaces are made.
    evq.roundtrip(&mut app)?;
    app.setup_surfaces(&qh);

    app.notif = notifications::start();
    if app.notif.is_none() {
        eprintln!("pilo: notification daemon unavailable (is another daemon running?)");
    }

    app.poll_services();
    app.on_tick(
        model::clock_string(false, settings::clock_24h()),
        model::date_string(settings::clock_short_day()),
    );

    let tfd = timerfd_1hz();
    let wl_fd = conn.backend().poll_fd().as_raw_fd();
    let mut last = monotonic_ns();
    let mut dead: Vec<Src> = Vec::new();

    loop {
        if STOP.load(Ordering::Relaxed) {
            break;
        }
        let _ = evq.flush();
        let guard = conn.prepare_read();

        let mut srcs: Vec<(Src, i32, i16)> = vec![
            (Src::Wayland, wl_fd, libc::POLLIN),
            (Src::Tick, tfd, libc::POLLIN),
        ];
        if let Some(fd) = app.comp_fd() {
            srcs.push((Src::Compositor, fd, libc::POLLIN));
        }
        srcs.push((Src::Services, app.service_fd(), libc::POLLIN));
        srcs.push((Src::Files, app.file_fd(), libc::POLLIN));
        if let Some(fd) = app.wall_fd() {
            srcs.push((Src::Wallpaper, fd, libc::POLLIN));
        }
        if let Some(fd) = app.gallery_fd() {
            srcs.push((Src::Gallery, fd, libc::POLLIN));
        }
        if let Some(fd) = app.wall_blend_fd() {
            srcs.push((Src::Blend, fd, libc::POLLIN));
        }
        if let Some(fd) = app.notif_fd() {
            srcs.push((Src::Notifications, fd, libc::POLLIN));
        }
        if let Some(s) = control.as_ref() {
            srcs.push((Src::Control, s.fd(), libc::POLLIN));
        }
        srcs.retain(|(src, _, _)| !dead.contains(src));

        let mut pfds: Vec<libc::pollfd> = srcs
            .iter()
            .map(|&(_, fd, events)| libc::pollfd {
                fd,
                events,
                revents: 0,
            })
            .collect();

        let was_animating = app.any_active();
        let repeating = app.keyboard.repeating();
        let timeout = if repeating {
            8
        } else if was_animating || app.frames_pending() {
            // Frame callbacks wake the poll on the compositor's clock; the
            // timeout only has to keep animations moving, and a waiting
            // change drawing, when no callback is coming (a hidden surface
            // or a withheld frame).
            20
        } else if let Some(ms) = app.next_deadline_ms() {
            ms.min(60_000).max(1)
        } else {
            -1
        };

        let r = unsafe { libc::poll(pfds.as_mut_ptr(), pfds.len() as libc::nfds_t, timeout) };
        if r < 0 {
            let e = std::io::Error::last_os_error();
            if e.raw_os_error() == Some(libc::EINTR) {
                continue;
            }
            return Err(e.into());
        }
        let ready = |s: Src| {
            srcs.iter()
                .zip(&pfds)
                .any(|((src, _, _), p)| *src == s && p.revents != 0)
        };
        if ready(Src::Wayland) {
            if let Some(g) = guard {
                match g.read() {
                    Ok(_) => {}
                    Err(wayland_client::backend::WaylandError::Io(e))
                        if e.kind() == std::io::ErrorKind::WouldBlock => {}
                    Err(e) => {
                        eprintln!("pilo: lost the compositor connection: {e}");
                        break;
                    }
                }
            }
            loop {
                match evq.dispatch_pending(&mut app) {
                    Ok(0) => break,
                    Ok(_) => {}
                    Err(e) => {
                        eprintln!("pilo: dispatch: {e}");
                        break;
                    }
                }
            }
        } else {
            drop(guard);
        }

        if ready(Src::Tick) {
            let mut c: u64 = 0;
            unsafe {
                libc::read(tfd, &mut c as *mut u64 as *mut _, 8);
            }
            app.on_tick(
                model::clock_string(false, settings::clock_24h()),
                model::date_string(settings::clock_short_day()),
            );
        }
        if ready(Src::Compositor) {
            app.on_compositor_event();
        }
        if ready(Src::Services) {
            app.on_services_event();
        }
        if ready(Src::Files) {
            app.on_file_results();
        }
        if ready(Src::Wallpaper) {
            app.on_wall_readable();
        }
        if ready(Src::Gallery) {
            app.on_gallery_readable();
        }
        if ready(Src::Blend) {
            app.on_wall_blend();
        }
        if ready(Src::Notifications) {
            app.drain_notifications();
        }
        if ready(Src::Control) {
            if let Some(c) = control.as_ref() {
                c.serve(|cmd| app.handle_ipc(cmd));
            }
        }
        // A thread that is gone leaves its wake pipe readable for ever, so
        // poll() would never sleep again: stop listening to it. A lost
        // compositor connection ends the loop above instead.
        for (&(src, _, _), p) in srcs.iter().zip(&pfds) {
            if src == Src::Wayland || !hung_up(p.revents) {
                continue;
            }
            if src == Src::Notifications {
                // Its thread has already said why.
                app.notif = None;
            } else {
                eprintln!("pilo: the {src:?} thread stopped");
                dead.push(src);
            }
        }

        if app.keyboard.repeating() {
            for k in app.keyboard.due(Instant::now()) {
                // Holding Ctrl+P must not flip the pin over and over.
                if !(k == app::input::Key::Pin && app.model.panel == Some(model::Panel::Launcher)) {
                    app.on_key(k);
                }
            }
        }

        let now = monotonic_ns();
        let dt = if was_animating {
            (now.saturating_sub(last)) as f32 / 1e9
        } else {
            0.0
        };
        last = now;
        app.step(dt);
        app.render(&qh);
        // A window the launcher switches to, or the workspace chosen in the
        // overview, can only take effect once the compositor has seen the
        // panel give the keyboard up: both wait for a roundtrip first.
        if let Some(action) = app.pending_workspace.take() {
            let _ = evq.roundtrip(&mut app);
            action.dispatch();
        }
        if let Some(window) = app.pending_focus.take() {
            let _ = evq.roundtrip(&mut app);
            services::compositor::focus_window(&window);
        }
        if let Some(dropped) = app.pending_window_drop.take() {
            let _ = evq.roundtrip(&mut app);
            dropped.dispatch();
            // A window swap sends no socket2 line of its own, so the
            // compositor state is asked for explicitly once it has run: the
            // open overview's tiles follow the swapped cards.
            if let Some(b) = app.comp_backend.as_ref() {
                b.refresh_soon();
            }
        }
    }

    services::quick::shutdown();
    Ok(())
}

/// Nothing left to read and nobody left to write.
fn hung_up(revents: i16) -> bool {
    revents & libc::POLLIN == 0 && revents & (libc::POLLHUP | libc::POLLERR | libc::POLLNVAL) != 0
}

extern "C" fn on_sig(_: i32) {
    STOP.store(true, Ordering::SeqCst);
}

fn monotonic_ns() -> u64 {
    unsafe {
        let mut ts: libc::timespec = std::mem::zeroed();
        libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts);
        (ts.tv_sec as u64) * 1_000_000_000 + (ts.tv_nsec as u64)
    }
}

fn timerfd_1hz() -> i32 {
    unsafe {
        let fd = libc::timerfd_create(libc::CLOCK_MONOTONIC, libc::TFD_CLOEXEC);
        let mut its: libc::itimerspec = std::mem::zeroed();
        its.it_interval.tv_sec = 1;
        its.it_value.tv_sec = 1;
        libc::timerfd_settime(fd, 0, &its, std::ptr::null_mut());
        fd
    }
}

#[allow(dead_code)]
fn _unused(_: Instant, _: Duration) {}

#[cfg(test)]
mod tests {
    use super::hung_up;

    /// What a wake pipe reports as its thread writes, exits and is drained.
    #[test]
    fn a_pipe_is_hung_up_only_once_it_is_drained() {
        let mut fds = [0i32; 2];
        assert_eq!(unsafe { libc::pipe(fds.as_mut_ptr()) }, 0);
        let revents = || {
            let mut p = libc::pollfd {
                fd: fds[0],
                events: libc::POLLIN,
                revents: 0,
            };
            unsafe { libc::poll(&mut p, 1, 0) };
            p.revents
        };
        assert!(!hung_up(revents()));
        unsafe { libc::write(fds[1], [1u8].as_ptr().cast(), 1) };
        unsafe { libc::close(fds[1]) };
        assert!(!hung_up(revents()), "the last byte is still to be read");
        let mut b = [0u8; 1];
        unsafe { libc::read(fds[0], b.as_mut_ptr().cast(), 1) };
        assert!(hung_up(revents()));
        unsafe { libc::close(fds[0]) };
    }
}
