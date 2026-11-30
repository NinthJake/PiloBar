# TODO

## Replace hyprpaper with a native wallpaper engine

Done:

- `services/wallpaper.rs` — recursive folder listing, JPEG/PNG decode with
  the pure-Rust `zune` decoders, cover-scale to each output, worker thread
  woken through a pipe.
- `app/wallpaper.rs` — one background layer surface per output
  (`pilo-wallpaper`), crossfade on change, per-monitor wallpapers, auto
  rotation on one shared timer, state in
  `$XDG_STATE_HOME/pilo/wallpaper.json`.
- IPC: `pilo wallpaper picker|next|prev|set|auto|interval|dir|status`.
- Idle buffers are released once a picture settles (`release_idle`), so a
  wallpaper at rest costs one compositor-held buffer.
- Thumbnails cache under `~/.cache/pilo/thumbs`; the picker only keeps the
  visible pages in memory.
- The picker opens from SUPER+W and `pilo wallpaper picker`: a large
  carousel (80% of the monitor) of tall, slim, slanted panels with the
  selected picture in the middle, smaller faded neighbours to the sides,
  bold white parallelogram frames and a parallax pan. Mouse wheel, arrows,
  Home/End and PageUp/PageDown move it; Enter applies to the focused monitor,
  Esc closes; auto/shuffle/interval controls sit in the footer.
- `hyprland.lua` autostarts `~/.local/bin/pilo` (full path: exec PATH lacks
  `~/.local/bin`) instead of qs, hyprpaper and random-wallpaper;
  matugen-apply's wallpaper call and the old hyprpaper crossfade rule are
  gone.

Remaining:

- Accent picks taken from the wallpaper are still out. The picker's carousel
  is Pilo's own (not xiq's bottom-edge droplet).
- Confirm the bar's compositor blur samples the background layer (it does
  over the picture; the flat translucent bar remains the fallback).
- Lock screen: hyprlock is disabled on this setup; the background is on
  `Layer::Background`, below any future lock surface.
- Folder/interval/shuffle controls live in the picker footer and IPC, not in
  the settings window yet.

Definition of done: hyprpaper is not started, wallpapers fill every output on
login, changing one crossfades, the picker opens from the bar/keybind, and the
rotation state survives a restart without the VRAM growth.

## Remaining settings work

- Layout: drag-to-order (arrow ordering works today).
- Custom 12-hour date patterns.
- KDE/foot theme side-effects.
