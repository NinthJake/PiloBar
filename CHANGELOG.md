# Changelog

All notable changes to the pilo bar. Implemented feature requests and review
fixes are recorded here; active ideas live in `FEATURE_REQUESTS.md`.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/).

## [Unreleased]

### Added

- **Bar micro-tactility** — bar buttons now grow their hover pill in from
  `scale: 0.82` (`OutBack`) and squash to `0.93` on press with the glyph
  following (`1.06` on hover, `0.94` pressed); `IconButton`, `ActionButton` and
  the clock do the same. The active workspace number swells to `1.1` with a
  spring while the others sit at `0.96`, and the active underline does a short
  stretch-and-settle after each switch instead of jumping width.
- **Motion setting and shared motion tokens** — every animation now runs on
  `Theme.durFast/Med/Glide/Slow/Chrome/Slide/Reveal` and two easings, all scaled
  by a new **Settings → Advanced → Motion** choice: **Lively** (as designed),
  **Subtle** (same motion at 60% length) or **Off** (every duration is 0, so
  everything snaps to its end state). `Theme.motionOn` lets code skip the work
  entirely when motion is off.
- **Staggered reveals** — a `RowReveal` helper fades a row in from
  `scale: 0.97` after a delay proportional to its position. Settings pages
  cascade row by row, and the network, Bluetooth, sound and window-menu lists
  (plus launcher results and search hits) settle in when they appear instead of
  popping. Rows created later — scrolling a long list — stay still.
- **Launcher selection glide** — the result list uses one highlight that
  travels between rows (`highlightFollowsCurrentItem`) rather than each row
  lighting up on its own, so hovering and the arrow keys make the selection
  glide.
- **Calendar month slide** — changing month slides the grid 22px out and back
  in from the opposite side (direction follows the arrow/wheel) and crossfades
  the month header with it.
- **Auto-hide flare flourish** — with **Auto-hide** on and a shaped bar
  (**S-curve** or **Bevel**), the chrome's flare now animates with the slide:
  the cove/bevel collapses toward a plain block as the bar slips off its edge and
  blooms back (with a short spring overshoot) once it has landed. Centered and
  Islands bars reserve the shrinking flare in their island inset, so nothing is
  clipped mid-animation.
- **Shape morph animation** — changing **Shape** between **Rounded**,
  **S-curve**, and **Bevel** now morphs the bar's silhouette instead of snapping.
  `widgets/BarShape.qml` samples every silhouette into a 42-vertex polygon with
  an identical segment structure and interpolates vertex-for-vertex over 340 ms
  (`InOutCubic`), so the flat edge grows into a cove, a cove straightens into a
  bevel and vice versa. The bar surfaces (flush/centered block and the three
  islands) are now a single `BarShape` each — Rounded included — so nothing has
  to crossfade, and corner radii/rounding changes glide with them.
- **Bar chrome morph & split animations** — switching **Chrome** among **Flush**,
  **Centered**, and **Islands** in `Bar.qml` now plays physical transitions:
  **Flush ↔ Centered** smoothly contracts/expands the bar surface between full
  screen width and the centered capsule while sliding the left and right widget
  groups inward/outward with an `OutBack` spring overshoot and morphing the
  corner radii and bottom border rule; **Centered ↔ Islands** splits the unified
  capsule into three islands that shoot out to the screen edges (or snap back
  together into the center); **Flush ↔ Islands** physically rips the bar apart
  at two midpoint seams (`leftSeamX` / `rightSeamX`) — the three islands themselves
  extend across the full width in Flush mode and tear back to their content bounds
  with an `InOutBack` elastic recoil, pulling a concave liquid hourglass meniscus
  and criss-cross sewing threads (`leftSeamTendrils` / `rightSeamTendrils`) taut
  across the tearing gap before snapping (and reversing to sew the seams shut when
  combining back into Flush). The squash pulse scales from the docked screen edge
  (`transformOrigin`), so the bar stays attached to the monitor instead of
  opening a 1px gap at the top.
- **Window & panel grow/shrink animations** — Hyprland desktop windows (`lookandfeel.lua` + `hyprland.lua`) now spawn with a snappy spring-overshoot scale animation (`popin 78%` with custom `popOut` bezier `{0.16, 1.08, 0.30, 1.0}`) and shrink away cleanly on close (`popin 82%` with `smoothOut` bezier), paired with fluid window moves (`fluidMove`) and smooth fades (`smoothFade`). In Pilo, all panels (`PanelCard.qml` / `Panels.qml`), the centered and anchored `AppLauncher`, `NotificationCard` toasts, `Dropdown` popups, and the display `Identify` overlay now grow into existence with a subtle `OutBack` spring overshoot and shrink+fade out on close before unmapping.
- **Disable displays from Settings** — each display card has an **Enabled**
  switch. Disabling writes `disabled = true` through `hl.monitor`/`hyprctl eval`,
  hides that output from the arrangement canvas, keeps its card so it can be
  re-enabled, and persists the disabled state in `monitors.lua`. Re-enabling
  restores the stored mode, position, and scale; the last active display cannot
  be disabled. Reset re-enables all displays.
- **Distro-neutral networking** — a new `Network.qml` singleton sits between
  the network UI and the system stack. NetworkManager keeps using
  `Quickshell.Networking`; iwd gets Wi-Fi list/connect/disconnect/toggle/scan
  through `iwctl`; ConnMan gets status/list/scan/power/known-network control
  through `connmanctl`; wpa_supplicant gets status/list/scan/connect through
  `wpa_cli`; anything else gets accurate read-only connected/interface state
  from `/proc/net/route` and `/sys/class/net` (covering systemd-networkd,
  dhcpcd, netctl, etc.). The network widget no longer reports a false
  disconnect on Arch with iwd + systemd-networkd, and no network manager is
  installed, replaced, or reconfigured. The bar icon turns error-red while
  disconnected and the panel shows the real SSID, signal, scan control, and
  backend-specific status.
- **Bluetooth and audio fallbacks** — `BluetoothManager.qml` prefers
  Quickshell/BlueZ and falls back to `bluetoothctl` for adapter power and
  paired-device connect/disconnect. `Audio.qml` prefers native PipeWire, then
  PulseAudio through `pactl` (including pipewire-pulse), then ALSA through
  `amixer`; it also owns the `PwObjectTracker` now. The sound panel shows the
  active backend and both facades keep the existing UI and controls.
- **Native notifications** — pilo now implements
  `org.freedesktop.Notifications` itself (`Notifications.qml` +
  `notifications/NotificationCard.qml`), replacing mako. Themed toasts show the
  app icon, summary, plain-text body, attached images, and action buttons. They
  latch to the focused monitor, stack newest-first (max four), pause on hover,
  honour millisecond server timeouts, keep critical notifications until
  dismissed, and fall back from low/normal urgency to 3.5s/6s. Clicking the card
  invokes its default action or dismisses it; right-click, the close button, or
  a normal action dismiss it through the server. Missing themed icons fall back
  to the bell glyph instead of Qt's magenta placeholder. The Hyprland autostart
  no longer starts mako, and `mako` is removed from the piloarch package list.
- **Theming** — a `Themes.qml` registry of colour schemes and a **Theming**
  category in the settings app. Each scheme is previewed as a card (its own
  colours) and picking one repaints the bar live; the choice is persisted as
  `Settings.theme` and restored on login. Built-ins: **Vague** (default, the
  bar's original palette), **Gruvbox**, **Frost**, **Everforest**,
  **Rosé Pine**, **Catppuccin** (Mocha), **Dracula**, **Material**, **Nord**.
- **KDE apps (Dolphin) theme with the bar** — `KdeTheme.qml` generates a KDE
  colour scheme under `~/.local/share/color-schemes/Pilo-<theme>.colors` from the
  active theme and applies it with `plasma-apply-colorscheme`, which rewrites
  `~/.config/kdeglobals` and notifies the session. KDE needs more colour roles
  than the bar's tokens, so the scheme derives window/view/button/selection/
  tooltip backgrounds and the foreground roles from the palette. Dolphin follows
  (verified).
- **foot terminal themes with the bar** — `FootTheme.qml` generates
  `~/.config/foot/colors.ini` (gitignored) from the active theme and sends
  running foot instances `SIGUSR1` to reload. `foot.ini` includes the file from
  its `[main]` section and keeps only the structural options (`alpha`, `blur`)
  in `[colors-dark]`. The 16-colour ANSI palette maps the bar tokens (black=line,
  red=error, green=plus, yellow=warning, blue=steel, magenta=accent, cyan=a
  lightened steel, white=fg), with selection and cursor on the accent.
- **kitty terminal themes with the bar** — `FootTheme.qml` now also writes
  `~/.config/kitty/colors.conf` and sends running kitty instances `SIGUSR1` to
  reload. `kitty.conf` includes that file and mirrors foot's non-colour setup:
  FiraCode Nerd Font 14, 10k scrollback, beam cursor with 500 ms blink, 0.85
  background opacity, Wayland background blur, no window decorations, and
  right-click clipboard paste.
- **Settings app** — a standalone `FloatingWindow` (`SettingsWindow.qml`),
  opened from the gear or `qs -c pilo ipc call pilo toggle settings`. A
  searchable category sidebar holds **Bar**, **Displays**, **Widgets**,
  **Launcher**, **Calendar**, **System**, and **Advanced**; searching jumps to
  the matching setting. Edits apply to the bar live. Advanced shows the settings
  file location and can export/import a backup or reset everything to defaults.
- **Displays page** — a to-scale canvas lays the monitors out at their real
  (logical) resolution and drags them in 2D. Edges and corners snap while
  dragging; dropping a display over others pushes them out of the way so
  nothing ever overlaps, and the preview keeps a small readability gap. Each
  monitor has resolution and refresh-rate dropdowns plus scale pill buttons. Changes apply live
  and persist to `~/.config/hypr/monitors.lua`, which `hyprland.lua` loads.
- **Identify** — flashes a large number, output name, and resolution on each
  screen (`pilo-identify` layer surface) so a card in the Displays page is
  unambiguous. It hides after 5s or on click.
- **Movable bar widgets** — a registry (`BarWidgets.qml`) plus a stored
  `layout` setting drive what appears in the Left, Center, and Right sections.
  The Widgets category edits it with a bottom palette of available widgets, a
  `+` menu on each column, and drag-and-drop to add, reorder, move between
  columns, or remove (drag a row back to the palette).
- **Bar spacer** widget, plus shared settings controls (`SettingRow`,
  `IconButton`, `TextField`).
- **Custom app icons** — the running-apps taskbar and its window menu use a
  per-app SVG from `assets/icons/<class>.svg` when one exists (matched by window
  class, or the last dotted segment of it), and fall back to the desktop-entry
  icon otherwise.
- **Centered chrome** — a content-sized rounded bar centered on the screen with
  the three sections grouped together, flush against the docked edge. Replaces
  the old Pill mode.
- **Rounding** — a corner-radius slider for the Centered and Islands chrome.
  It applies to corners that touch no screen edge, and to every corner while
  **Attach to screen edges** is off.
- **Shape** — a Bar setting choosing how the Centered and Islands chrome meets
  the docked screen edge: **Rounded** (the previous look), **S-curve** (a concave
  cove at the edge, convex away from it), or **Bevel** (a straight flare that
  blends smoothly into a rounded outer corner; the fillet is scaled to match a
  plain rounded corner).
  S-curve and Bevel are drawn in Centered and Islands; the **Attach to screen
  edges** toggle squares off the left/right screen-edge corners.
- **Attach to screen edges** — replaces the old **Round all corners** toggle.
  When on (default), the corners that meet a screen edge are square, so the bar
  merges with the edge. With S-curve/Bevel this squares only the left/right
  edge corners, keeping the shape along the top; turn it off to shape/round them
  too.
- **Auto-hide** — a Bar setting that slides the bar off its docked edge and
  reveals it when the pointer touches that edge. The hide delay is adjustable
  (0.1–2s); the reveal trigger is a thin strip on the edge (`pilo-trigger`).
- **Over windows** — a Bar setting that keeps the bar floating over windows
  instead of reserving screen space for it. It works on its own, with or without
  Auto-hide.
- IPC: `toggle monitors` / `toggle displays` opens the settings window on the
  Displays page.
- **Clock / Calendar settings** — the old Calendar category is now **Clock /
  Calendar**. The bar clock gains a time format (24-hour, 12-hour AM/PM, or a
  custom Qt pattern such as `HH:mm:ss`), a choice of contents (clock; date +
  clock; day + clock; day + date + clock), a date-format picker (presets plus a
  custom pattern), and a day-name length (full or short). The calendar gains a
  first-day-of-week choice (Monday/Sunday), ISO week numbers, and a holiday-name
  footer toggle. `ClockFormat.qml` builds the bar string and switches to
  second precision when a custom pattern contains `s`.

### Changed

- **Typography and Settings window layout** — UI prose across the bar, panels,
  notifications, and Settings window now uses a proportional sans-serif
  (`Adwaita Sans` via `Theme.fontFamily`), while numeric readouts, workspace
  numbers, and icons keep monospace (`FiraCode Nerd Font` via
  `Theme.monoFontFamily` / `Theme.iconFontFamily`). A new derived
  `Theme.subtext` token (blended from each theme's `fg` and `muted`) improves
  secondary-text contrast without altering any theme palette. In
  `SettingsWindow.qml`, `SettingRow` is now a surface card with breathing room,
  clearer hierarchy, and refined control styling (`ActionButton`, `Segmented`,
  `Dropdown`, `TextField`, `Pills`).
- **Hyprland look and feel moved to HyprMod** — the inner/outer gap, border
  size, window rounding, and blur controls are gone from **Theming**, along
  with their `Settings.hypr*` keys and the `HyprTheme.qml` singleton. Pilo no
  longer writes `~/.config/hypr/lookandfeel.lua` or live-applies compositor
  colours, so it cannot fight HyprMod's `hyprland-gui.lua`. The **Look and
  feel** section now has an **Open HyprMod** button (detected on `PATH` or at
  `~/.local/bin/hyprmod`). Pilo's theme still drives the bar, KDE apps, and the
  foot terminal. An existing `lookandfeel.lua` is left untouched as a static
  base config.
- The **Calendar** settings category is renamed **Clock / Calendar** (same
  internal key).
- Chrome modes are now **Flush**, **Centered**, and **Islands**; the old Pill
  mode was removed. A stored `pill` value migrates to `centered` on load.
- Settings rows that don't apply (e.g. Hide delay) are now dimmed and disabled
  instead of hidden, and explain why in a tooltip when clicked.
- The Islands **Gap** setting was removed; islands always sit flush against the
  screen edge, so a shaped or rounded bar never floats away from it.
- Monitor configuration moved out of the bar into the settings app; the
  Monitors bar widget and `MonitorsPanel` were removed. Stored layout entries
  for widgets that no longer exist are migrated out on load.
- Panels now anchor generically: the opening widget passes itself to
  `Panels.toggle()`, and every anchored panel is positioned from that anchor.
  Panels opened over IPC center on the screen.
- Left and Right bar sections are capped to the space around the centred group
  and clip overflow, so a section can never overlap the workspaces.
- The gear opens the settings app instead of the old single-column settings
  panel; `panels/SettingsPanel.qml` was removed.
- The opacity slider now ranges 50–100% (was 60–100%).
- The Displays page lays each monitor out as a box in a wrapping, responsive
  grid (aiming for ~280px boxes) with the resolution and refresh-rate dropdowns
  and scale pills, instead of a full-width list. The arrangement canvas scales
  every display to fit, so it works with many screens.

### Fixed

- The bar's drawn surface now lines up with its widgets again: `BarShape` builds
  its outline with one bar-height of padding on each side (so a flare is never
  clipped) and the drawing item is offset back by that padding. Without the
  offset the whole surface sat one bar height (32px) to the right, so a Centered
  bar's launcher icon hung outside the capsule and the right end overhung it.
- Rounded chrome is rounded on both sides again. The right edge of the shared
  outline fell through to a straight segment instead of the corner arc, which
  chamfered the Centered bar's bottom-right corner (and the same corner of the
  outer islands).
- Running-app custom icons now match beyond the exact window class. Matching
  also accepts reverse-DNS filenames, desktop-entry ids/icons, and wrapper
  aliases, so `org.mozilla.firefox.svg` applies to the `firefox` window and the
  renamed `discord.svg` applies to Discord/Vesktop (`vesktop`,
  `com.discordapp.Discord`, PTB, and Canary). Firefox and Discord now show the
  bundled white icons instead of falling back to their colourful system icons.
- Dolphin and other KDE apps now follow the bar's theme without Plasma.
  `KdeTheme` falls back to `scripts/kde-apply-colorscheme.sh` when
  `plasma-apply-colorscheme` is absent (it ships with `plasma-workspace`),
  writing the generated scheme into `kdeglobals` with `kwriteconfig6`. KDE apps
  still need `plasma-integration` for the KDE platform theme.
- Display numbers no longer follow the left-to-right arrangement. `Display 1`,
  `Display 2`, etc. are now tied to the output name via a stable sort, so
  dragging a monitor never renumbers the others and the number shown by
  **Identify** always matches the same settings card.
- Dragging a display between two others in **Settings → Displays** no longer
  scatters or throws monitors into another row. The drop resolver now keeps the
  dragged display fixed, follows the drag axis (so a full horizontal overlap no
  longer picks the shorter vertical axis), and shifts each side as a group only
  by the overlap needed. Inserting a display between touching monitors now
  slots it in instead of producing a large vertical or cascading displacement.
- Changing the bar edge (Settings -> Bar -> Edge) no longer leaves the bar
  stuck at full opacity until a restart. Re-anchoring a live layer surface on
  Hyprland leaves it without a fresh configure, so it stops repainting; the bar
  window is now recreated when the edge changes so it gets a fresh surface.
- Widgets settings columns are equal width (the add-chip `Flow` no longer
  drives the column width).
- An overfull bar section clips at its inner edge instead of overlapping the
  centre.
- Layout migration is guarded on `FileView.loaded`, so a hot reload can't
  rewrite the settings file from the adapter's defaults.
- The Displays refresh dropdown now shows the current mode. The reported rate is
  matched to the nearest available mode key (e.g. 239.95799 → "239.96");
  previously the rounded value matched no option and the picker was blank.

## [0.1.0] — Initial bar

- Three-section bar on every screen: launcher and running-app icons (left),
  workspaces 1–10 (centre), clock, network/Bluetooth, sound, and settings
  (right).
- Anchored panels and a centered launcher from a single overlay per screen.
- Clock calendar with Swedish holidays, application/file launcher, and the
  original bar settings (chrome, edge, opacity, gap, workspaces, holidays,
  launcher sort, file search, power profile).
