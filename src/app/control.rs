//! IPC command handling (the `pilo <command>` client).

use crate::app::AppState;
use crate::model::Panel;
use crate::services;

pub fn handle(app: &mut AppState, line: &str) -> String {
    let mut it = line.split_whitespace();
    let Some(cmd) = it.next() else {
        return "error: empty command".into();
    };
    let rest: Vec<&str> = it.collect();
    match cmd {
        "toggle" => {
            let Some(name) = rest.first() else {
                return "error: toggle needs a panel".into();
            };
            if *name == "settings-window" && app.settings_open() {
                app.close_settings();
                return "ok".into();
            }
            if matches!(*name, "settings-window" | "monitors" | "displays") {
                app.open_settings();
                return "ok".into();
            }
            if *name == "settings" {
                let out = app.focused_output();
                app.toggle_settings_side(out);
                return "ok".into();
            }
            let Some(panel) = Panel::from_key(name) else {
                return format!("error: unknown panel {name}");
            };
            if panel == Panel::Wallpaper {
                // A toggle during the closing fade is a reopen, not another
                // close: the picker still holds the monitor until the fade
                // ends, so `open_wallpaper_picker` only turns the fade back.
                if app.model.panel == Some(Panel::Wallpaper) && !app.panel_closing {
                    app.close_panel();
                    return "ok".into();
                }
                return match app.open_wallpaper_picker() {
                    Ok(()) => "ok".into(),
                    Err(e) => e,
                };
            }
            if panel == Panel::Workspaces {
                if app.model.panel == Some(Panel::Workspaces) && !app.panel_closing {
                    app.close_panel();
                } else {
                    app.open_workspaces();
                }
                return "ok".into();
            }
            let out = app.focused_output();
            if panel == Panel::Windows {
                app.model.win_groups = app.model.task_groups().into_iter().map(|g| g.key).collect();
            }
            app.toggle_panel(panel, out, None);
            "ok".into()
        }
        "open" => {
            let Some(name) = rest.first() else {
                return "error: open needs a panel".into();
            };
            if matches!(*name, "settings-window" | "monitors" | "displays") {
                app.open_settings();
                return "ok".into();
            }
            if *name == "settings" {
                if !app.settings_side_open() || app.panel_closing {
                    let out = app.focused_output();
                    app.toggle_settings_side(out);
                }
                return "ok".into();
            }
            let Some(panel) = Panel::from_key(name) else {
                return format!("error: unknown panel {name}");
            };
            if panel == Panel::Wallpaper {
                return match app.open_wallpaper_picker() {
                    Ok(()) => "ok".into(),
                    Err(e) => e,
                };
            }
            if panel == Panel::Workspaces {
                app.open_workspaces();
                return "ok".into();
            }
            let out = app.focused_output();
            if panel == Panel::Windows {
                app.model.win_groups = app.model.task_groups().into_iter().map(|g| g.key).collect();
            }
            if app.model.panel != Some(panel) {
                app.toggle_panel(panel, out, None);
            }
            "ok".into()
        }
        "close" => {
            app.close_panel();
            app.close_settings();
            "ok".into()
        }
        "wallpaper" => {
            if rest.first() == Some(&"status") {
                return app.wallpaper_status();
            }
            match app.wallpaper_cmd(&rest) {
                Ok(s) => s,
                Err(e) => e,
            }
        }
        "volume" => volume(app, &rest),
        "brightness" => {
            let Some(dir) = rest.first() else {
                return "error: brightness up|down|set".into();
            };
            let amount = match *dir {
                "up" => "+5%",
                "down" => "-5%",
                _ => rest.get(1).copied().unwrap_or("50%"),
            };
            let _ = std::process::Command::new("brightnessctl")
                .args(["set", amount])
                .status();
            "ok".into()
        }
        "bar" => match rest.first().copied().unwrap_or("toggle") {
            "open" => {
                app.open_bar();
                "ok".into()
            }
            "close" => {
                app.hide_bar();
                "ok".into()
            }
            _ => {
                if app.hidden {
                    app.open_bar();
                } else {
                    app.hide_bar();
                }
                "ok".into()
            }
        },
        "power" => {
            match rest.first().copied().unwrap_or("") {
                "off" | "shutdown" => {
                    let _ = std::process::Command::new("systemctl")
                        .arg("poweroff")
                        .spawn();
                }
                "reboot" => {
                    let _ = std::process::Command::new("systemctl")
                        .arg("reboot")
                        .spawn();
                }
                "suspend" => {
                    let _ = std::process::Command::new("systemctl")
                        .arg("suspend")
                        .spawn();
                }
                "logout" | "exit" => services::compositor::exit_session(),
                _ => return "error: power off|reboot|suspend|logout".into(),
            }
            "ok".into()
        }
        "quit" => {
            let Some(name) = rest.first() else {
                return "error: quit needs an app id, name or class".into();
            };
            let needle = name.trim_end_matches(".desktop").to_lowercase();
            let idx = app
                .model
                .apps
                .iter()
                .position(|a| {
                    a.id.trim_end_matches(".desktop").to_lowercase() == needle
                        || a.name.to_lowercase() == needle
                })
                .or_else(|| app.model.app_for_class(name));
            match idx {
                Some(i) => {
                    app.quit_app(i);
                    "ok".into()
                }
                None => format!("error: no application matches {name}"),
            }
        }
        "workspace" => {
            if let Some(Ok(id)) = rest.first().map(|s| s.parse::<i32>()) {
                services::compositor::focus_workspace(id);
                "ok".into()
            } else {
                "error: workspace <id>".into()
            }
        }
        "status" => status(app),
        other => format!("error: unknown command {other}"),
    }
}

fn volume(app: &mut AppState, args: &[&str]) -> String {
    let Some(action) = args.first().copied() else {
        return "error: volume up|down|set|mute".into();
    };
    match action {
        "up" | "down" => {
            let step = if action == "up" { 0.05 } else { -0.05 };
            let v = (app.model.audio.volume + step).clamp(0.0, 1.5);
            app.model.audio.volume = v;
            services::request_volume(v, &app.services);
            app.dirty_all();
            "ok".into()
        }
        "set" => {
            let Some(v) = args.get(1).and_then(|s| s.parse::<f32>().ok()) else {
                return "error: volume set <0..150>".into();
            };
            let v = (v / 100.0).clamp(0.0, 1.5);
            app.model.audio.volume = v;
            services::request_volume(v, &app.services);
            app.dirty_all();
            "ok".into()
        }
        "mute" | "toggle-mute" => {
            services::toggle_mute(&app.services);
            app.model.audio.muted = !app.model.audio.muted;
            app.dirty_all();
            "ok".into()
        }
        "unmute" => {
            if app.model.audio.muted {
                services::toggle_mute(&app.services);
                app.model.audio.muted = false;
                app.dirty_all();
            }
            "ok".into()
        }
        _ => "error: volume up|down|set|mute".into(),
    }
}

fn status(app: &AppState) -> String {
    let net = &app.model.net;
    let audio = &app.model.audio;
    let value = serde_json::json!({
        "panel": app.model.panel.map(|p| p.key()),
        "panel_t": app.panel_t.value(),
        "hidden": app.hidden,
        "workspace": app.model.comp.workspace_on(&app.outs.get(app.focused_output()).map(|o| o.name.clone()).unwrap_or_default()),
        "network": {
            "backend": net.backend.name(),
            "connected": net.connected,
            "wired": net.wired,
            "ssid": net.ssid,
            "signal": net.signal,
            "powered": net.powered,
            "conn": {
                "target": net.conn.target,
                "phase": format!("{:?}", net.conn.phase),
                "error": net.conn.error,
            },
            "networks": net.networks.iter().map(|n| serde_json::json!({
                "ssid": n.ssid,
                "signal": n.signal,
                "secured": n.secured,
                "known": n.known,
                "connected": n.connected,
            })).collect::<Vec<_>>(),
        },
        "bluetooth": {
            "powered": app.model.bt.powered,
            "connected": app.model.bt.devices.iter().filter(|d| d.connected).count(),
            "scanning": app.model.bt.scanning,
            "prompt": app.model.bt.prompt,
            "conn": {
                "target": app.model.bt.conn.target,
                "phase": format!("{:?}", app.model.bt.conn.phase),
                "kind": format!("{:?}", app.model.bt.task_kind),
                "error": app.model.bt.conn.error,
            },
            "devices": app.model.bt.devices.iter().map(|d| serde_json::json!({
                "name": d.name,
                "address": d.address,
                "paired": d.paired,
                "connected": d.connected,
                "battery": d.battery,
            })).collect::<Vec<_>>(),
        },
        "audio": {
            "volume": audio.volume,
            "muted": audio.muted,
            "sink": audio.sink,
            "mic_volume": audio.mic_volume,
            "mic_muted": audio.mic_muted,
            "mic_available": audio.mic_available,
        },
        "brightness": {
            "ready": app.model.brightness.ready,
            "available": app.model.brightness.available,
            "display": app.model.brightness.display,
            "connector": app.model.brightness.connector,
            "percent": app.model.brightness.percent,
            "raw": app.model.brightness.raw,
            "max": app.model.brightness.max,
            "hint": app.model.brightness.hint,
        },
        "dashboard": {
            "page": app
                .model
                .dashboard
                .pages
                .page
                .map(|p| p.title()),
            "page_t": app.model.dashboard.page_t.value(),
            "power_menu": app.model.dashboard.power_menu,
            "history": app.model.dashboard.history.len(),
            "scroll": app.model.dashboard.history_scroll,
        },
        "settings": app.settings_win.as_ref().map(|w| serde_json::json!({
            "open": w.open,
            "conf": w.surf.conf_px,
            "change": format!("{:?}", w.surf.change),
            "prev": w.surf.prev_items.len(),
            "frame": w.surf.frame_cb.is_some(),
            "size": w.size,
            "display_drag": w.drag_state(),
        })),
        "wallpaper": {
            "selected": app.model.wall_sel,
            // The carousel's live position, on its spring: while it moves it
            // is between two slots. At rest it is the copy of `selected` the
            // ring aimed for, which after a wrap is -1 or n, not the index.
            "scroll": app.wall_scroll.value(),
            "auto": app.wall.auto,
            "minutes": app.wall.minutes,
            "next_at": app.wall.next_at,
            "per_monitor": app.wall.per_monitor,
            "current": app.wall.current,
            "monitors": app.wall.monitors,
        },
        "toasts": app.model.toasts.len(),
        // A slot without a live `wl_output` is an internal tombstone that
        // keeps every surface id stable (see `app::outs`); it is not a
        // monitor, so `status` lists connected slots only.
        "outputs": app
            .outs
            .iter()
            .filter_map(|o| {
                output_status(
                    &o.name,
                    o.connected,
                    (o.geom_w, o.geom_h),
                    o.scale,
                    o.bar.surface.is_some(),
                    o.wall.surface.is_some(),
                )
            })
            .collect::<Vec<_>>(),
        "windows": app.model.comp.clients.iter().filter(|c| c.mapped && !c.hidden).count(),
    });
    value.to_string()
}

/// One `outputs` entry for `pilo status`. A disconnected slot keeps its index
/// so surface ids never move, but it is a tombstone, not a monitor: it gets no
/// entry, so an unplug leaves no `{"name":""}` behind.
fn output_status(
    name: &str,
    connected: bool,
    size: (u32, u32),
    scale: f32,
    bar: bool,
    wallpaper: bool,
) -> Option<serde_json::Value> {
    connected.then(|| {
        serde_json::json!({
            "name": name,
            "connected": true,
            "size": [size.0, size.1],
            "scale": scale,
            "bar": bar,
            "wallpaper": wallpaper,
        })
    })
}

#[cfg(test)]
mod tests {
    use super::output_status;

    #[test]
    fn a_disconnected_slot_is_not_an_output() {
        assert_eq!(output_status("", false, (0, 0), 1.0, false, false), None);
    }

    #[test]
    fn a_connected_slot_reports_its_name_and_surfaces() {
        let row = output_status("DP-1", true, (2560, 1440), 1.0, true, true)
            .expect("a connected output is listed");
        assert_eq!(row["name"], "DP-1");
        assert_eq!(row["connected"], true);
        assert_eq!(row["size"], serde_json::json!([2560, 1440]));
        assert_eq!(row["bar"], true);
        assert_eq!(row["wallpaper"], true);
    }
}
