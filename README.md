# pilo (Rust)

A fast Wayland bar for Hyprland, ported from the Quickshell/QML Pilo bar to
Rust. No Qt, no QML runtime, no config language: a typed Rust builder DSL, a
CPU `wl_shm` renderer, one `poll()` over every event source, and worker threads
for the system services.

The architecture follows [xiq](https://codeberg.org/pmp/dotfiles/src/branch/main/xiq/ARCHITECTURE.md)
(MIT): scene graph → display list → CPU rasterizer, partial damage, and a
`Renderer` seam that leaves room for wgpu later.

## Build and run

```sh
cd ~/pilobar
cargo build --release          # target dir is ~/.cache/pilo/target
./target/release/pilo          # or ~/.cache/pilo/target/release/pilo
```

The default build (`.cargo/config.toml`) redirects `target/` to
`~/.cache/pilo/target`, so the source tree stays small.

The settings window is a normal toplevel (`app_id=pilo-settings`). Hyprland
tiles it unless you add a float rule:

```lua
hl.window_rule({ name = "pilo-settings", match = { class = "^pilo-settings$" }, float = true })
```

To replace the QML bar, stop the Quickshell instance first (only one process
can own `org.freedesktop.Notifications`):

```sh
kill $(pgrep -x qs)            # or the specific PID from pgrep -ax qs
pilo &
```

Hyprland keybinds can call the built-in client. Spell out `~/.local/bin/pilo`:
Hyprland's exec PATH does not include it. This Hyprland (0.57) takes Lua binds
in `~/.config/hypr/hyprland.lua`, where the user's config has:

```lua
hl.bind("SUPER + Space", hl.dsp.exec_cmd("~/.local/bin/pilo toggle launcher"))
hl.bind("SUPER + Tab",   hl.dsp.exec_cmd("~/.local/bin/pilo toggle workspaces"))
hl.bind("SUPER + W",     hl.dsp.exec_cmd("~/.local/bin/pilo wallpaper picker"))
```

Those are the main pilo panel binds in the user's config; it also wires a bare
SUPER tap (release) to the same launcher. The other panels and actions follow
the same form and can be added as examples, e.g.
`hl.bind("SUPER + C", ... "~/.local/bin/pilo toggle calendar")`,
`hl.bind("SUPER + Escape", ... "~/.local/bin/pilo close")`.

## What works

- One bar per output, top or bottom edge, `exclusiveZone` and auto-hide
  (2px reveal strip; the chrome flare retracts while sliding). Panel enter /
  close animations run on the frame clock, with the card's damage region
  repainted each step.
- Flush, Centered and Islands chrome, with Rounded / S-curve / Bevel
  silhouettes (sampled polygons, flares and per-corner radii).
- Widgets: launcher, taskbar (grouped running apps + custom SVG icons),
  workspaces (all or occupied), clock/date, network + Bluetooth pip, sound,
  spacer. Hover pills, click/wheel actions.
- Anchored panels: calendar (ISO week numbers, today, month navigation),
  network (iwd/NetworkManager/ConnMan/wpa/kernel backends, Wi-Fi list,
  passphrase entry, Bluetooth devices), sound (volume slider, mute, outputs),
  window menu (right-click an app for its windows and Desktop Entry actions
  such as Firefox's private window or Steam's Library), app launcher (see
  below, with a shutdown/reboot/sign-out/suspend footer with confirmation),
  and a workspace switcher (every non-empty
  workspace as a card with its windows; the choice moves to the invoking
  monitor and is focused there).
  Panels open under the widget that opened them, or centered from IPC.
- The launcher. With nothing typed it shows pinned apps, recently used ones
  and an "All apps" entry with the whole list (Esc or Backspace goes back).
  Typing searches names, generic names, keywords and comments, and leads with
  the best match, then other apps and files. Enter or a click switches to an
  app that is already open and starts one that is not; Shift+Enter starts
  another. Right and Left walk the selected app's Desktop Entry actions.
  Ctrl+P or a right click pins and unpins.
  Pinned and recent apps are large icon tiles under a strip of the monitor's
  wallpaper; the best match is a card with its actions as chips. The card's
  height follows its content while the search field stays where it is, and
  the power buttons at the bottom are icons that name themselves on hover.
- A right-edge control dashboard (`pilo toggle dashboard`, and the bar's
  network/sound icons): expandable Wi-Fi (network list, inline passphrase
  field, connect/disconnect, radio and scan) and Bluetooth (paired and nearby
  devices, connect/pair with a BlueZ confirmation prompt, bounded scan,
  radio) sections, volume and microphone sliders with mute, a ddcutil
  brightness slider for the monitor it was opened on (read off the frame
  loop), and a notification history persisted across restarts. It slides in on its own layer surface and steps
  its exclusive zone with the animation, so Hyprland pushes tiled windows
  aside instead of snapping them once at the end.
- A native notification daemon owning `org.freedesktop.Notifications`, with
  up to four toasts, icons, body wrap, action chips, default action, dismiss,
  timeout/pause-on-hover, and `NotificationClosed`/`ActionInvoked` signals.
- A native wallpaper engine: one background layer per output, JPEG/PNG
  decoding and cover-scaling on a worker, crossfades, per-monitor pictures and
  automatic rotation, plus a carousel picker (SUPER+W, or
  `pilo wallpaper picker`): wheel/arrow navigation, tall slanted panels, the
  selected picture large in the middle, neighbours shrinking and fading to the
  sides, bold white frames and a parallax pan inside each frame. State lives in
  `$XDG_STATE_HOME/pilo/wallpaper.json`;
  `pilo wallpaper picker|next|prev|set|auto|interval|dir|status` drives it. hyprpaper
  is no longer needed.
- Control socket and client: `pilo toggle|open|close|volume|brightness|bar|workspace|wallpaper|power|quit|status`
  (`pilo toggle dashboard` opens the sidebar; network and sound stay available as panels).
  Hyprland starts `~/.local/bin/pilo`; its exec PATH does not include
  `~/.local/bin`, so the config spells the path out.
- A native settings window (`pilo toggle settings-window`, or the dashboard
  header's gear) with pages shared with the right-edge settings sidebar
  (`pilo toggle settings`): Appearance, Bar, Clock & calendar, Launcher,
  Displays (visual drag arrangement: drag over other monitors, snap to edges
  and centres, hold for a second to make room), System and Pilo, plus
  settings search and per-section widget ordering (arrows). Settings are saved atomically to
  `~/.local/state/pilo/settings.json`; `config.rs` is the defaults, and the
  old QML settings are imported once.
- Partial damage for the bar; full repaint for the mostly-transparent overlays.

Not yet ported: wallpaper accent picks, drag-to-order (Layout has arrow
ordering),
12-hour custom date patterns, HyprMod/KDE/foot theming side-effects, and GPU
rendering.

## Layout

```
src/
  main.rs       bootstrap, one poll() over Wayland/timer/compositor/services/IPC
  config.rs     every tunable: palette, layout, sizes, motion (recompile to change)
  model.rs      display-ready state + hit targets
  ipc.rs        control socket + client
  notifications.rs  D-Bus notification daemon
  app/          orchestration: surfaces, frame loop, input, IPC handling
  bar/          chrome silhouettes, widgets, icons, launcher data
  panels/       calendar, network, sound, windows, launcher, workspaces, dashboard, settings, toasts
  services/     Hyprland IPC, network backends, audio, Bluetooth, DDC brightness
  ui/           scene graph + builder DSL, CPU renderer, fonts, paths, animation
  wl/           Wayland dispatch, keyboard (xkbcommon), wl_shm buffers
```

Pure layers (`ui/`, chrome geometry, panels, search) are unit-tested without a
compositor.

## Configuration

`src/config.rs` holds the defaults: `CONFIG` (chrome, shape, edge, opacity,
rounding, auto-hide, motion, clock/calendar preferences), `THEME` (one of the
nine Pilo palettes), `LAYOUT_LEFT/CENTER/RIGHT`, and font paths. The live values
are in `~/.local/state/pilo/settings.json`, edited by the settings window; the
old Quickshell settings are imported once if that file is missing. "Reset
defaults" in the window restores `config.rs`. Fonts, sizes and durations remain
compile-time.

## Notes and gotchas

- Hyprland fades new layer namespaces unless they are in the `no_anim` layer
  rules. The bar uses the existing `pilo-bar`, `pilo-popup` and
  `pilo-notifications` namespaces, which the QML setup already marks
  `no_anim`.
- Only one notification daemon can own `org.freedesktop.Notifications`; stop
  `qs -c pilo` before starting pilo if you want the Rust toasts.
- Panels are full-screen overlay layer surfaces (not xdg-popups): the
  transparent backdrop receives outside clicks, and the card body is tagged so
  inside clicks never fall through.
- The dashboard is the exception: it draws on its own fixed-width right-edge
  `Kind::Dashboard` surface so its exclusive zone can be stepped per frame,
  while the overlay underneath is only the click-outside backdrop. Its
  notification history is `$XDG_STATE_HOME/pilo/notifications.json` (100
  entries); DDC reads run on a dedicated thread.
- The bar's partial redraw clears the damaged region first; the overlay is
  repainted in full so a moved/closed panel cannot leave pixels behind.
- Wayland/hotplug: one `Out` per `wl_output`, kept in place when the global
  goes away (an empty slot) and rebuilt when the output returns.

## Performance

Release profile: `opt-level=3`, `lto=fat`, `codegen-units=1`, `panic=abort`,
`strip`. Measured on this machine (2560×1440, one bar per output): ~2.5 MB
binary, ~11 MB RSS with the bar alone, ~25 MB while a full-screen panel is
open (the overlay buffer is freed when it closes), 0.0% CPU at idle after the
first frame.

Idle sits in one blocking `poll()`; the 1 Hz clock tick redraws only when the
shown string changes. Services refresh on slow cadences (5 s audio, 15 s
network, 30 s Bluetooth; 1/2/3 s while the matching panel is open) and only
wake the UI when state changed. Wi-Fi scans and output enumeration run only
while their panel is open.

## Attribution

The Wayland plumbing, CPU rasterizer, scene graph, damage tracking and
animation primitives are adapted from xiq (MIT). See `LICENSE`.
