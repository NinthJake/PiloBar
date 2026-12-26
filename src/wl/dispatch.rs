//! Wayland protocol plumbing: `Dispatch` impls that translate compositor
//! events into state changes on [`AppState`].
//!
//! Adapted from xiq's `wl/dispatch.rs` (MIT).

use wayland_client::globals::GlobalListContents;
use wayland_client::protocol::wl_buffer::{self, WlBuffer};
use wayland_client::protocol::wl_callback::WlCallback;
use wayland_client::protocol::wl_compositor::WlCompositor;
use wayland_client::protocol::wl_keyboard::{self, WlKeyboard};
use wayland_client::protocol::wl_output::{self, WlOutput};
use wayland_client::protocol::wl_pointer::{self, WlPointer};
use wayland_client::protocol::wl_region::WlRegion;
use wayland_client::protocol::wl_seat::{self, WlSeat};
use wayland_client::protocol::wl_shm::WlShm;
use wayland_client::protocol::wl_shm_pool::WlShmPool;
use wayland_client::protocol::wl_surface::WlSurface;
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle, WEnum};
use wayland_protocols::xdg::shell::client::xdg_surface::{self, XdgSurface};
use wayland_protocols::xdg::shell::client::xdg_toplevel::{self, XdgToplevel};
use wayland_protocols::xdg::shell::client::xdg_wm_base::{self, XdgWmBase};
use wayland_protocols_wlr::layer_shell::v1::client::zwlr_layer_shell_v1::ZwlrLayerShellV1;
use wayland_protocols_wlr::layer_shell::v1::client::zwlr_layer_surface_v1::{
    self, ZwlrLayerSurfaceV1,
};

use crate::app::surface::{unsid, Kind, Out};
use crate::app::AppState;
use crate::config;
use crate::wl::shm::BufKey;

fn bindable_ver<T: Proxy>(advertised: u32) -> u32 {
    advertised.min(T::interface().version)
}

impl AppState {
    pub fn on_global(
        &mut self,
        registry: &wayland_client::protocol::wl_registry::WlRegistry,
        name: u32,
        iface: &str,
        version: u32,
        qh: &QueueHandle<Self>,
    ) {
        match iface {
            "wl_compositor" => {
                self.comp = Some(registry.bind(name, bindable_ver::<WlCompositor>(version), qh, ()))
            }
            "wl_shm" => {
                self.shm = Some(registry.bind(name, bindable_ver::<WlShm>(version), qh, ()))
            }
            "zwlr_layer_shell_v1" => {
                self.layer_shell =
                    Some(registry.bind(name, bindable_ver::<ZwlrLayerShellV1>(version), qh, ()))
            }
            "wl_seat" => {
                self.seat = Some(registry.bind(name, bindable_ver::<WlSeat>(version), qh, ()));
            }
            "xdg_wm_base" => {
                self.xdg = Some(registry.bind(name, bindable_ver::<XdgWmBase>(version), qh, ()))
            }
            "wl_output" => {
                // A global can be announced again while the previous binding
                // of that name is still live; bind each one once.
                if self
                    .outs
                    .iter()
                    .any(|o| o.connected && o.global_name == name)
                {
                    return;
                }
                let ver = bindable_ver::<WlOutput>(version);
                let slots: Vec<crate::app::outs::Slot> = self
                    .outs
                    .iter()
                    .map(|o| crate::app::outs::Slot {
                        connected: o.connected,
                        name: o.name.clone(),
                        layers: o.bar.surface.is_some(),
                    })
                    .collect();
                let idx = crate::app::outs::slot_for_global(&slots);
                let output: WlOutput = registry.bind(name, ver, qh, idx as u32);
                if idx == self.outs.len() {
                    self.outs.push(Out::new(output, name, ver));
                } else {
                    // A slot the output used before (or a freed one): the
                    // index stays, so no other output's ids move.
                    self.outs[idx].connect(output, name, ver);
                }
            }
            "zwlr_screencopy_manager_v1" => {
                let qh = qh.clone();
                self.cap.bind(registry, name, version, &qh);
            }
            _ => {}
        }
    }
}

impl Dispatch<wayland_client::protocol::wl_registry::WlRegistry, GlobalListContents> for AppState {
    fn event(
        state: &mut Self,
        proxy: &wayland_client::protocol::wl_registry::WlRegistry,
        event: <wayland_client::protocol::wl_registry::WlRegistry as Proxy>::Event,
        _data: &GlobalListContents,
        _conn: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        match event {
            wayland_client::protocol::wl_registry::Event::Global {
                name,
                interface,
                version,
            } => state.on_global(proxy, name, &interface, version, qh),
            // An output unplugged: drop its binding and layers, keep the slot.
            wayland_client::protocol::wl_registry::Event::GlobalRemove { name } => {
                state.on_global_remove(name)
            }
            _ => {}
        }
    }
}

impl Dispatch<WlOutput, u32> for AppState {
    fn event(
        state: &mut Self,
        _proxy: &WlOutput,
        event: <WlOutput as Proxy>::Event,
        data: &u32,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        let Some(out) = state.outs.get_mut(*data as usize) else {
            return;
        };
        if !out.connected {
            return;
        }
        match event {
            wl_output::Event::Mode {
                flags,
                width,
                height,
                ..
            } => {
                let current =
                    matches!(flags, WEnum::Value(f) if f.contains(wl_output::Mode::Current));
                if current {
                    out.geom_w = width.max(0) as u32;
                    out.geom_h = height.max(0) as u32;
                }
            }
            wl_output::Event::Scale { factor } => {
                let s = factor.max(1) as f32;
                if out.scale != s {
                    out.scale = s;
                    out.dirty_all();
                }
            }
            wl_output::Event::Name { name } => {
                out.name = name;
                out.dirty_all();
                state.on_output_named(*data as usize);
            }
            wl_output::Event::Done => {
                out.dirty_all();
                // Name, mode and scale are in: this is the first moment a
                // layer surface can be made with the real size and scale.
                state.on_output_ready(*data as usize, _qh);
            }
            _ => {}
        }
    }
}

impl Dispatch<ZwlrLayerSurfaceV1, u32> for AppState {
    fn event(
        state: &mut Self,
        proxy: &ZwlrLayerSurfaceV1,
        event: <ZwlrLayerSurfaceV1 as Proxy>::Event,
        data: &u32,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        let (idx, kind) = unsid(*data);
        let Some(out) = state.outs.get_mut(idx) else {
            return;
        };
        match event {
            zwlr_layer_surface_v1::Event::Configure {
                serial,
                width,
                height,
            } => {
                proxy.ack_configure(serial);
                if kind == Kind::Wall {
                    // The background is drawn at one buffer pixel per screen
                    // pixel, regardless of the compositor's output scale.
                    let w = if width > 0 { width } else { out.geom_w };
                    let h = if height > 0 { height } else { out.geom_h };
                    if w == 0 || h == 0 {
                        return;
                    }
                    let surf = out.surf_mut(kind);
                    if surf.unmapped {
                        surf.awaiting_conf = false;
                        return;
                    }
                    surf.awaiting_conf = false;
                    surf.scale = 1.0;
                    if surf.conf_px != Some((w, h)) {
                        surf.resized(w, h);
                    }
                    return;
                }
                let s = out.sc();
                // The bar's stretched Configure carries the output's width;
                // the overlay's carries the full screen.
                // Layer Configures carry surface-local (logical) sizes; the
                // scale is applied to the buffer in `Surf::resized`.
                if kind == Kind::Bar && out.screen_w == 0 && width > 0 {
                    out.screen_w = width;
                }
                if kind == Kind::Overlay && width > 0 && height > 0 {
                    out.screen_w = width;
                    out.screen_h = height;
                }
                // A zero-width Configure takes the output's logical width (the
                // Wall branch above keeps the physical geom for its own
                // surface). `geom_w` is the physical mode width.
                let w = if width > 0 {
                    width
                } else if out.screen_w > 0 {
                    out.screen_w
                } else {
                    (out.geom_w as f32 / s).round() as u32
                };
                let h = if height > 0 { height } else { config::BAR_H };
                if w == 0 || h == 0 {
                    return;
                }
                let surf = out.surf_mut(kind);
                if surf.unmapped {
                    // Acked above; a surface we deliberately unmapped must
                    // not ask for a frame or a buffer.
                    surf.awaiting_conf = false;
                    return;
                }
                surf.awaiting_conf = false;
                surf.scale = s;
                if surf.conf_px != Some((w, h)) {
                    surf.resized(w, h);
                }
                state.dirty_ui(idx);
            }
            zwlr_layer_surface_v1::Event::Closed => {
                // The compositor closed the surface (e.g. its output went
                // away): destroy our objects too, not just the handles.
                out.surf_mut(kind).destroy();
            }
            _ => {}
        }
    }
}

impl Dispatch<WlSurface, u32> for AppState {
    fn event(
        _: &mut Self,
        _: &WlSurface,
        _: <WlSurface as Proxy>::Event,
        _: &u32,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<WlBuffer, BufKey> for AppState {
    fn event(
        state: &mut Self,
        _proxy: &WlBuffer,
        event: <WlBuffer as Proxy>::Event,
        data: &BufKey,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        if let wl_buffer::Event::Release = event {
            if data.surf == crate::settings_window::SID {
                if let Some(w) = state.settings_win.as_mut() {
                    w.surf.release_buffer(data.gen, data.slot);
                }
                return;
            }
            let (idx, kind) = unsid(data.surf);
            if let Some(o) = state.outs.get_mut(idx) {
                o.surf_mut(kind).release_buffer(data.gen, data.slot);
            }
        }
    }
}

impl Dispatch<WlCallback, u32> for AppState {
    fn event(
        state: &mut Self,
        _proxy: &WlCallback,
        _event: <WlCallback as Proxy>::Event,
        data: &u32,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        if *data == crate::settings_window::SID {
            if let Some(w) = state.settings_win.as_mut() {
                w.surf.frame_cb = None;
            }
            return;
        }
        let (idx, kind) = unsid(*data);
        if let Some(o) = state.outs.get_mut(idx) {
            o.surf_mut(kind).frame_cb = None;
        }
    }
}

impl Dispatch<WlSeat, ()> for AppState {
    fn event(
        state: &mut Self,
        seat: &WlSeat,
        event: <WlSeat as Proxy>::Event,
        _data: &(),
        _conn: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if let wl_seat::Event::Capabilities {
            capabilities: WEnum::Value(cap),
        } = event
        {
            if cap.contains(wl_seat::Capability::Pointer) && state.wl_pointer.is_none() {
                state.wl_pointer = Some(seat.get_pointer(qh, ()));
            }
            if cap.contains(wl_seat::Capability::Keyboard) && state.wl_keyboard.is_none() {
                state.wl_keyboard = Some(seat.get_keyboard(qh, ()));
            }
        }
    }
}

impl Dispatch<WlKeyboard, ()> for AppState {
    fn event(
        state: &mut Self,
        _proxy: &WlKeyboard,
        event: <WlKeyboard as Proxy>::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        match event {
            wl_keyboard::Event::Enter { surface, .. } => {
                state.keyboard_surface = surface.data::<u32>().copied();
            }
            wl_keyboard::Event::Keymap {
                format: WEnum::Value(wl_keyboard::KeymapFormat::XkbV1),
                fd,
                size,
            } => {
                state.keyboard.set_keymap(fd, size);
            }
            wl_keyboard::Event::Key {
                key,
                state: WEnum::Value(ks),
                ..
            } => match ks {
                wl_keyboard::KeyState::Pressed => {
                    if let Some(k) = state.keyboard.press(key) {
                        state.on_key(k);
                    }
                }
                wl_keyboard::KeyState::Released => state.keyboard.release(key),
                _ => {}
            },
            wl_keyboard::Event::Modifiers {
                mods_depressed,
                mods_latched,
                mods_locked,
                group,
                ..
            } => {
                state
                    .keyboard
                    .set_modifiers(mods_depressed, mods_latched, mods_locked, group);
            }
            wl_keyboard::Event::RepeatInfo { rate, delay } => {
                state.keyboard.set_repeat(rate, delay)
            }
            wl_keyboard::Event::Leave { .. } => {
                state.keyboard_surface = None;
                state.keyboard.leave();
            }
            _ => {}
        }
    }
}

impl Dispatch<WlPointer, ()> for AppState {
    fn event(
        state: &mut Self,
        _proxy: &WlPointer,
        event: <WlPointer as Proxy>::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        match event {
            wl_pointer::Event::Enter {
                surface,
                surface_x,
                surface_y,
                ..
            } => {
                if let Some(&id) = surface.data::<u32>() {
                    state.on_enter(id, surface_x, surface_y);
                }
            }
            wl_pointer::Event::Leave { surface, .. } => {
                state.on_leave(surface.data::<u32>().copied())
            }
            wl_pointer::Event::Motion {
                surface_x,
                surface_y,
                ..
            } => state.on_motion(surface_x, surface_y),
            wl_pointer::Event::Button {
                button,
                state: WEnum::Value(bs),
                ..
            } => {
                const BTN_LEFT: u32 = 0x110;
                const BTN_RIGHT: u32 = 0x111;
                const BTN_MIDDLE: u32 = 0x112;
                if !matches!(button, BTN_LEFT | BTN_RIGHT | BTN_MIDDLE) {
                    return;
                }
                match bs {
                    wl_pointer::ButtonState::Pressed => state.on_press(button),
                    wl_pointer::ButtonState::Released => state.on_release(button),
                    _ => {}
                }
            }
            wl_pointer::Event::Axis {
                axis: WEnum::Value(wl_pointer::Axis::VerticalScroll),
                value,
                ..
            } => {
                state.on_scroll(value);
            }
            _ => {}
        }
    }
}

impl Dispatch<WlShm, ()> for AppState {
    fn event(
        _: &mut Self,
        _: &WlShm,
        _: <WlShm as Proxy>::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}
impl Dispatch<WlCompositor, ()> for AppState {
    fn event(
        _: &mut Self,
        _: &WlCompositor,
        _: <WlCompositor as Proxy>::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}
impl Dispatch<ZwlrLayerShellV1, ()> for AppState {
    fn event(
        _: &mut Self,
        _: &ZwlrLayerShellV1,
        _: <ZwlrLayerShellV1 as Proxy>::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}
impl Dispatch<WlRegion, ()> for AppState {
    fn event(
        _: &mut Self,
        _: &WlRegion,
        _: <WlRegion as Proxy>::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}
impl Dispatch<WlShmPool, ()> for AppState {
    fn event(
        _: &mut Self,
        _: &WlShmPool,
        _: <WlShmPool as Proxy>::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<XdgWmBase, ()> for AppState {
    fn event(
        _state: &mut Self,
        proxy: &XdgWmBase,
        event: <XdgWmBase as Proxy>::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        if let xdg_wm_base::Event::Ping { serial } = event {
            proxy.pong(serial);
        }
    }
}

impl Dispatch<XdgSurface, ()> for AppState {
    fn event(
        state: &mut Self,
        proxy: &XdgSurface,
        event: <XdgSurface as Proxy>::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        if let xdg_surface::Event::Configure { serial } = event {
            proxy.ack_configure(serial);
            let (w, h) = state
                .settings_win
                .as_ref()
                .map(|w| w.pending.unwrap_or(w.size))
                .unwrap_or((960, 660));
            if let Some(win) = state.settings_win.as_mut() {
                win.configure(w, h);
            }
        }
    }
}

impl Dispatch<XdgToplevel, ()> for AppState {
    fn event(
        state: &mut Self,
        _proxy: &XdgToplevel,
        event: <XdgToplevel as Proxy>::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        match event {
            xdg_toplevel::Event::Configure { width, height, .. } => {
                if let Some(w) = state.settings_win.as_mut() {
                    if width > 0 && height > 0 {
                        w.pending = Some((width as u32, height as u32));
                    }
                }
            }
            xdg_toplevel::Event::Close => state.close_settings(),
            _ => {}
        }
    }
}
