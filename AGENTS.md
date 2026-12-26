# pilo (Rust) — agent notes

A Rust port of the Quickshell/QML Pilo bar, built on xiq's architecture
(see `README.md`). Source is the project: `src/config.rs` is the whole
configuration, `src/bar/` the chrome/widgets, `src/panels/` the panels,
`src/services/` the system access, `src/app/` the frame loop.

## Run / iterate

- Build: `cargo build --release`. Target dir is `~/.cache/pilo/target`
  (`.cargo/config.toml`); the binary is
  `~/.cache/pilo/target/release/pilo`.
- Run: `pilo` (it takes the control socket at
  `$XDG_RUNTIME_DIR/pilo-$WAYLAND_DISPLAY.sock`). A second instance exits.
- Hyprland autostarts `~/.local/bin/pilo` itself now; `hl.exec_cmd("pilo")`
  fails because the exec PATH does not include `~/.local/bin`, so the config
  spells the path out. The QML shell and pilo cannot both own
  `org.freedesktop.Notifications`; stop `qs -c pilo` before starting pilo for
  Rust toasts.
- Installed bind (`~/.config/hypr/hyprland.lua`, the same file as
  `~/.config/fedup/dotfiles/hypr/hyprland.lua`): `hl.bind("SUPER + Tab",
  hl.dsp.exec_cmd("~/.local/bin/pilo toggle workspaces"))`. The binary under
  `~/.local/bin/pilo` is the release build from this worktree; restart only
  that process after installing (`cp` into the run binary fails with "Text
  file busy", write a temp name and `mv`).
- IPC: `pilo toggle <launcher|calendar|network|sound|windows|workspaces|dashboard|settings>`,
  `pilo close`, `pilo volume up|down|set|mute|toggle-mute`,
  `pilo bar open|close|toggle`, `pilo workspace <id>`,
  `pilo wallpaper picker|next|prev|set|auto|interval|dir|status`, `pilo status`.
- The launcher (`Panel::Launcher`): `bar::launcher_data` holds the pure
  parts (search, `Listing::build`, `grid_step`, `reselect`, pins) and
  `panels::launcher` only draws `model.launcher_view` (Home, Results,
  AllApps), `launcher_sections` over the one flat `launcher_results`,
  `launcher_sel` and `launcher_action` (the action chip with the keyboard).
  `AppState::refresh_launcher_results` keeps the selected entry across a
  rebuild (late file results, a pin, a window opening);
  `reset_launcher(view)` starts a view from its top, so call that when the
  query changes. File results cap the apps at 8 as soon as a query is long
  enough to search files, so their arrival moves nothing above them.
  - Search ranks a name match over generic name over keywords over comment.
    Only the name matches scattered letters; `AppHit::matched` are its
    `chars()` positions.
  - "Running" is `Model::app_windows`: the taskbar's grouping, the window
    with the lowest `focusHistoryID` per app. Switching records a use
    (`Usage::last`, so Recent) but no launch (`count`, so not Frequent).
    The focus is dispatched from the main loop, after a roundtrip
    (`AppState::pending_focus`): Hyprland ignores it while the launcher still
    holds the keyboard exclusively.
  - `settings.json`'s `pinned` lists desktop ids without `.desktop`, in pin
    order; an uninstalled app's pin is kept and not shown.
  - Ctrl+P is `Key::Pin`, which `on_key` turns back into Up outside the
    launcher. Home's arrows step the grid by `model::LAUNCHER_COLUMNS`,
    which the view must lay out with.
  - The view (`panels::launcher`) is a run of blocks (heading, tile row,
    hero, list row, "All apps"). The search field never moves on screen:
    `Geometry::new` fixes its `y` per screen and `Geometry::card` grows the
    card around it (upward from it on a bottom-edge anchored bar). When the
    blocks do not fit, `window` draws the run holding the selection.
    No block is taller than `Geometry::room`: the chips of the hero and of an
    opened row are cut to the lines that fit, scrolled to the focused one.
  - The wallpaper strip shows on Home only, and is left out under
    `STRIP_MIN_H`. Its pixels are the monitor's `WallOut::shown_px` scaled on
    the wallpaper worker (`Job::Strip`), keyed by that buffer and the size;
    a plain tonal rect stands in until it lands. No text is drawn over it.
  - `LauncherLook` holds the motion (height, strip, gliding highlight,
    staggered entrance) and the strip. `sync_launcher` sets its targets
    before every render, `step` advances it and marks the overlay, landing
    frame included, and it is dropped when the panel closes. The scene has
    no clip, so what the card has not grown to yet is left out of the items,
    hits and all.
  - Power buttons sit on the left and the confirm's Yes on the right, so a
    double click cannot confirm.
- The workspace overview (`Panel::Workspaces`, `src/panels/workspaces.rs`,
  `pilo toggle workspaces`) is a full-screen panel on the invoking output: a
  dimmed click-outside scrim with the tiles floating straight on it (no outer
  panel). The bare `Workspaces` title sits above the tile grid and the key
  hint below it. The grid has one tile per normal non-empty workspace ordered
  by id, each tile a rounded dark card (no grey outline; selected/active keep
  a primary ring) with a soft drop shadow stack (`push_shadow` in
  `workspaces.rs`, clipped to the output) like the wallpaper picker's cards.
  Each tile is a scaled picture of its workspace (every window a card at its
  tiled position, scaled from its monitor's logical size with a 1 px seam; the
  focused window's card is highlighted). A transparent `PanelBody` rect over
  `layout.card` absorbs clicks on the bare title, hint and gaps between tiles
  so a click outside the content bounds is still what closes the overview;
  the entrance transform still scales/fades every item about that rect. The
  tile grid, card rects, hit testing and keyboard selection are pure functions
  with unit tests in `workspaces.rs` (`tile_grid`, `overview_layout`,
  `window_rect`, `hit_test`, `select_nav`, `decide`, plus drag `drag_started`,
  `drop_target`, `hover_target`, `decide_drop`, `decide_target_drop`,
  `target_rect`, `ghost_rect`, `pointer_in_surface`). Arrows
  move the selection across the grid, Enter or a click on a tile/window
  opens it, Escape closes. A window card can be dragged onto another tile to
  move that window there, or onto another card of its own tile to swap the
  two windows in place: a press becomes a drag after `DRAG_THRESHOLD` (6 px)
  of movement so a shorter release is still a click; the ghost card follows
  the pointer after every tile with the original size and grab offset and a
  primary ring, and the valid target under the pointer gets a primary
  highlight (`target_rect`: the whole target tile, or the target card inside
  the source tile). On drop `decide_target_drop` uses the live compositor
  state: the source tile's empty space or header (anything not a card) or
  outside the tiles does nothing; another card of the source tile swaps the
  two windows by one `hl.dsp.window.swap` (Hyprland refuses the swap while
  either window is fullscreen); the invoking monitor's active workspace
  tile moves the window and then focuses it; any other tile (inactive, or
  active on another monitor) only moves the window by one
  `hl.dsp.window.move({ window = address, workspace = selector, follow = false })`
  with no swap. The drop waits for a roundtrip after the frame in
  `main.rs` (`PendingWindowDrop`) before dispatching. The focusing drop closes
  the overview first so Hyprland has the exclusive keyboard released before
  the focus dispatch; a move-only drop or swap keeps the overview open and
  its tiles follow the compositor. Escape or the pointer leaving the surface
  cancels a drag, clearing the press so no click fires on release; while a
  button is held Hyprland sends motion past the surface's edge instead of
  `wl_pointer.leave`, so out-of-bounds motion cancels there too. Selecting
  moves that workspace to the invoking monitor and focuses it; when it is
  active on another monitor the invoking monitor's workspace is moved back so
  the two swap. Hyprland's Lua `hl.dsp.workspace.move` only moves (and does
  not swap), so `compositor::swap_workspace_into` issues move, move-back,
  focus, focus. While open the tiles follow the live compositor state
  (`refresh_workspaces`), and each card draws the live capture preview from
  `services/capture` (window icon + title over it, a plain themed rect until
  the first frame). `capture::start` runs on open, `stop` once the close fade
  is over (or on an instant close/replacement), `set_tile` gets the tile
  picture size, and `capture::revision` is polled in `step` so the overlay is
  dirtied only when a new capture frame lands or compositor state changes;
  the item sequence per tile/card is fixed so a landing preview damages only
  that card.
  - The workspace active on the invoking monitor would show the overview
    itself: Hyprland 0.57.2 cannot leave one layer out of a monitor copy
    (only the `noScreenShare` rule, which paints black), so that one tile is
    a frozen copy. `begin_ws_capture` calls `capture::start` and then
    `capture::freeze(out)`: the service copies that output once, marks it
    landed in `land` (`capture::is_frozen`), and asks for nothing more for it
    until `capture::unfreeze` (`Shared::still` in `sync`; `until_due`
    ignores it), so the still tile costs no wakeups and allocates nothing.
    `begin_ws_capture` also sets `ws_hold`: for at most `WS_HOLD`
    (250 ms) the overlay on that output is not mapped or committed at all
    (`AppState::overlay_held`, checked first in the renderer's overlay
    branch — `overlay.change` does not gate an overlay job — and
    `next_deadline_ms` wakes at the deadline). Only the bar is redrawn, so
    the compositor draws and answers the copy before anything of the
    overview can reach it; sending `capture_output` in the same dispatch as
    an overlay commit put the overview in the copy. On release `mark_still`
    sets `WsTile.still` and the overlay is dirtied; `step` calls it every
    overview frame too, so a copy answered after `WS_HOLD` still flips the
    chip. The tile's chip reads "not live" ("still" on a narrow tile).
    - A tile preview's pixels come from the window's share of the
      whole-output tile, which can miss the drawn card rect by a pixel or two
      after the 1 px seam and scale rounding (387×205 into 384×202). The
      scene's `blit_rounded` takes the source's `w`×`h` (from `IconPx`)
      explicitly and resamples; inferring the size from the pixel count drew
      nothing ("silently returned") for most cards.
- The control dashboard (`Panel::Dashboard`, `src/panels/dashboard/`,
  `pilo toggle dashboard`) is the bar's network/sound icons' right-edge
  sidebar, laid out like a phone's quick settings. Its root page, top to
  bottom: a header (the user's avatar from `~/.face`, `~/.face.icon` or
  `~/.local/share/avatars/<uid>`, else an icon chip; the real or user name
  over the short hostname; four round buttons: pencil, gear, lock, power),
  four split rows in two columns (`components::split_row`: a filled circle
  with the icon, two lines of text and a `>`; the leading part toggles the
  radio, the chevron opens the row's page) for Wi-Fi, Bluetooth, VPN (a greyed
  placeholder that answers nothing) and Energy, one card of slider pills
  (`components::slider_pill`: fill clipped to the pill, handle tick, quarter
  ticks, percentage, and a trailing `>` (brightness opens the Settings window
  on Displays; volume and microphone push the Sound page), the notification
  history (`$XDG_STATE_HOME/pilo/notifications.json`, cap 100) and a footer
  with today's date and a greyed `Tasks: 0`. Between the split rows and the
  slider card is a row of six 48 px quick tiles (airplane, do not
  disturb, dark theme, keep awake, night light, screenshot), the outer faces
  on the split rows' left and right edges and the gaps even to a pixel
  (`panels::dashboard::tile_cells`), reading `quick::snapshot()` every frame: On
  is the primary circle with `on_primary` ink, Off the tonal secondary
  container, Unavailable greyed and ignoring presses. Each tile eases between
  states on the frame clock (`DashboardState::quick_t`, fast spring) and the
  focused tile gets a 2 px primary ring; a click or Space on the focused tile
  calls `quick::toggle(kind)` and pointer feedback goes through
  `panel_feedback` with the pressed-contrast rule. Round icon glyphs (tiles,
  split-row circles, header buttons, default avatar) use
  `TextNode::center_ink()` so the drawn ink, not the advance/line box, is
  centred in the circle.
  - One grid for both sidebar faces: leading icons centre 24 px
    (`components::SPLIT_EDGE`) from the content's left edge and every `>` or
    chevron 24 px from its right edge. The chevrons' ink ends 21 px in
    (`RIGHT_LINE`), and "Clear all", the history's ages and their × end there
    too. Text drawn with tracking is cut with `panels::elide_tracked`, or it
    overruns its column and pushes the age off the line. The slider card (`slider_card`) pads by
    `GAP` around 44 px pills, so it passes `edge: SLIDER_EDGE` (18) to
    `slider_pill`; settings' slider pills use the same edge.
  - A slider row without a device is left out of the card and the focus order
    (`slider_shown`; the volume row always stays). A row not read yet keeps its
    place, inert with "…", so nothing moves when the read lands
    (`slider_live` says whether it takes input). Microphone presence is
    `AudioState::mic_shown()`. A DDC read takes ~650 ms, so
    `BrightnessState::shown()` remembers per connector what `ddcutil detect`
    listed for every output (`learn`), starting with the startup read; while a
    read is in flight the last answer decides. A `detect` that fails teaches
    nothing (`learn` keeps what it knew); a missing `ddcutil` is an answer.
  - The pencil turns the name into a field; Enter or the pencil again saves it
    in `settings.json` as `dash_name` (empty means the account's name again),
    Escape discards it. The gear switches the open sidebar to its Settings
    face (the same as `pilo toggle settings`). The power button opens the power
    confirm the launcher footer uses
    (shut down, reboot, suspend; Yes runs `systemctl`, anything else cancels).
  - **Locking uses `loginctl lock-session`** (`compositor::lock_session`):
    this Hyprland 0.57.2 has no lock dispatcher (`hl.dsp` lists neither
    `hyprlock` nor `lock`), so logind's Lock signal is the supported way, and
    a lock screen must be running to act on it (none is installed here).
  - The sidebar is a page stack (`model::PageStack`): a row's chevron or a
    slider's `>` (volume and microphone) pushes one page over the root (Wi-Fi,
    Bluetooth, Sound, Energy, VPN; the Wi-Fi and Bluetooth bodies are the
    existing `wifi`/`bt` sections, Sound is `sound::body`), and its back arrow
    pops it. Only one page sits above the root. The page slides in from the
    right while the root leaves to the left, back plays reversed, on the frame
    clock (`app::dash_step` in `src/app/input.rs` marks the surface dirty);
    with motion off it switches in one frame. The scene has no clip and rects
    cannot be negative, so a leaving page goes through `shift_x`, which drops
    what is gone, clips what straddles x = 0 and keeps text's true origin in
    `Item::Text::dx`. Escape leaves the name field, the passphrase field, the
    power menu and then a page before it closes the sidebar; Tab and the
    arrows only work on the root page, where Tab/Shift-Tab walk the six quick
    tiles and then the available slider pills (`model::dash_focus_order`,
    `DashFocus::Tile`/`Slider`), Space toggles a focused tile and the arrows
    nudge a focused slider.
  - Energy reads the quick-controls service: the row shows the current
    profile (`quick::power_state()`, "Unavailable" without powerprofilesctl)
    and its page one choice per offered profile, the current one selected;
    a choice goes through `quick::request_power_set` and the sidebar repaints
    when the service's revision moves. The service's snapshot is read at
    startup only, so opening the sidebar queues `quick::refresh()`.
  - The sidebar is joined to the bar: it starts at the bar's edge and uses the
    bar's own fill and opacity with no top border, rounded only on the corners
    away from the bar. With a centred or islands bar it is a floating card
    (`app::sidebar_floating()`) that keeps the bar's gap and fades in as it
    slides. It has its own `Kind::Dashboard` layer surface (namespace
    `pilo-popup`), as wide as the face being shown (`sidebar_w`: `DASH_W`
    for Control, `SETTINGS_W` for Settings, capped to the narrowest screen
    minus `2 * SIDEBAR_GAP`); its content slides in and its exclusive zone
    steps with the tween so Hyprland pushes tiled windows as it opens. Only
    one dashboard exists at a time (`model.panel` + `panel_out`),
    like other panels. The layer takes on-demand keyboard while open:
    Tab/Shift-Tab move focus through the quick tiles and the available slider
    pills, Space toggles a focused tile, arrows/PageUp/PageDown/Home/End
    change the focused slider value, Escape releases the focus first and
    closes on a second press. The network/sound panels stay reachable over IPC.
- The arrange overlay (`Panel::Arrange`, `src/panels/arrange.rs`,
  `pilo toggle arrange`) is a full-screen scrim and a large canvas of every
  enabled monitor on the focused output's overlay. The drag logic is shared
  with the settings window's Displays page in `src/arrange.rs`
  (`DisplayDrag::{start,motion,animate,finish}`: magnetic snapping, hold a
  second to make room, never-overlapping commit, ordered `hyprctl eval`
  moves with parking for swaps, `monitors.lua` rewrite); the window and the
  overlay only draw it and feed it the pointer (`app/arrange_panel.rs`). Esc
  cancels a drag first and closes second; a click outside the card closes.
- The settings sidebar is the dashboard surface in another face
  (`model.dashboard.mode == DashMode::Settings`, `src/panels/settings_side.rs`):
  `pilo toggle settings` and the dashboard header's gear open it (the bar's
  network/sound icons or `toggle dashboard` switch it back to Control),
  `pilo toggle settings-window` and the footer's "All settings…" open the
  window. The
  seven groups are one card, a list with thin dividers. The
  structure is `src/settings_groups.rs`, shared with the window: seven
  `Group`s (Appearance, Bar, Clock & calendar, Launcher, Displays, System,
  Pilo), each with sub-`Page`s (the window's heading tabs), and one
  `CONTROLS` table (label → page) that both searches read. The sidebar always
  opens with every group collapsed (one open at a time), has a search pill
  over every control (labels not inline become a "Label ↗" button into the
  window's page), and controls are `Target::Set(Ctl)`. Deep editors are
  buttons that open the window on a sub-page (`Ctl::OpenPage`): Bar's "Widget
  layout… ↗" (Layout), Displays' "Configure… ↗", Pilo's file/backup/reset
  (`Ctl::OpenReset` opens the reset prompt). Displays' "Arrange…" runs
  `toggle arrange`; its monitor chips toggle a monitor. Keyboard: Tab/Up/Down
  move a focus ring over `slots()`, Left/Right step a choice or nudge a
  slider, Enter/Space press, typing searches, Escape leaves search, then
  focus, then closes. The window's Layout editor has drag, up/down, a "→"
  move-to-next-section button and ×. Adding an inline sidebar row needs its
  label in `CONTROLS` (a test checks it).
- Wallpapers are drawn by Pilo itself: `src/services/wallpaper.rs` lists and
  decodes images on a worker, `src/app/wallpaper.rs` owns one background
  layer per output, the crossfade, per-monitor pictures and the shared
  rotation timer. State is `$XDG_STATE_HOME/pilo/wallpaper.json`; default
  folder is the first of `config::WALLPAPER_DIRS` with images, searched
  recursively. hyprpaper and `random-wallpaper.sh` must not run: two
  background layers would fight over the desktop. The picker is the
  `Panel::Wallpaper` carousel (`src/panels/wallpaper.rs`, SUPER+W or
  `pilo wallpaper picker`): 3:5 portrait thumbnails from the worker, a large
  stage of tall slanted panels with the selected picture centre, smaller
  faded neighbours and a white parallelogram frame. Mouse wheel and arrows
  move `wall_scroll`, a velocity-carrying spring (a second step mid-settle
  keeps its speed); pictures pan inside their skewed masks for parallax, and
  each card follows its own damped size, fade and pan
  (`panels::wallpaper::Carousel`, seven slots keyed by picture index modulo
  7) so the band stretches and gathers. At rest every card is exactly the
  static layout again. While it is open the picker owns the invoking
  monitor (`app::picker_screen`): that output shows a special workspace and
  sits on an empty named one under it, both named `pilo-picker-<pid>`
  (`config::PICKER_WORKSPACE` is the prefix, plus the process id, so no user
  workspace or special — not `picker`, not even exactly `pilo-picker` — is
  ever moved or cleared). Both are
  needed — Hyprland draws the active workspace *below* a shown special, so the
  special alone leaves the user's windows on screen and the empty named
  workspace is what takes them away. Only that output's bar goes: its own
  `Out::picker_away` slide (maxed with the auto-hide slide) takes it away and
  its exclusive zone to -1, while every other monitor keeps its bar, its strip
  and its input. A bar that was auto-hidden before the picker opened is put
  back hidden at once (opening a panel normally reveals the global bar) and a
  hover does not reveal it again while the picker holds a screen. A full-bleed
  scrim (`config::PICKER_SCRIM`, black over the
  real wallpaper layer) is the click-outside backdrop. `PickerScreen::capture`
  reads the monitor live (`hyprctl -j monitors`) on open, including a special
  workspace the user already had shown; `set_special_workspace` takes the
  *bare* name (`special:foo` is `foo`, `special_arg`). The takeover is written
  down in `$XDG_STATE_HOME/pilo/picker.json` while it is in force — including
  the name it made — and `close_panel` gives the
  monitor back only once its fade is over (the release sits where `panel`
  becomes `None`, so a toggle during the fade reopens the picker with the
  takeover untouched): `leave_picker_screen` releases the
  `Takeover` once — the file is dropped only after the dispatchers — restoring
  the workspace and then the special and sliding the
  bar back in only if it was revealed. `picker_screen::recover` runs once at
  startup: a monitor a killed pilo left on the name the file recorded comes
  back from that file, exactly as the user had
  it; only with no usable file does the stateless rule apply, and it moves a
  monitor only when it shows the picker's workspace *and* its special, both
  with the `pilo-picker-` prefix (a crash
  leaves both, a clean close neither, so a user workspace of that name is
  never touched) — back to its lowest numbered workspace, special cleared.
  Each transition is *one* `hyprctl eval` (a called function holding
  `local m = hl.get_monitor(…); m:set_special_workspace(…); m:set_workspace(…)`),
  so no frame can render between the special and the workspace.
  Choosing a picture — Enter, a click on the selected card, or
  `pilo wallpaper next|set` while the picker is open — runs `app::picker_fill`:
  the change is committed to the layer first, then the selected card grows to
  the output rect (`panels::wallpaper::fill_at`: chrome and scrim gone in the
  first third, the slant closing, the cover zoom easing from the carousel's
  1.12 to the exact cover), drawn from **the layer's own decode** — never the
  3:5 thumbnail blown up. The picker prefetches the selected picture as soon
  as the carousel comes to rest (`Job::Preview` into `WallOut::preview`), so
  Enter starts the grow at once; an applied preview becomes the change's
  `new_px` (no second decode) and is dropped with the picker. Applying the
  picture the monitor already shows uses its `shown_px` and decodes nothing.
  The card is not dropped until the layer shows the chosen
  picture, then it goes in that same frame (the pixels are the layer's), the
  bar flows in on that one output with its exclusive zone, and only once it
  settles does the monitor go back (T29's restore) and the picker go quiet. A
  bar that was auto-hidden stays hidden: an apply never reveals it (T29's
  rule). Only a `set` of a picture outside the picker's folder has no card to
  grow, so it leaves the picker as it was. A close during the sequence cancels
  it to the ordinary instant close; a change that replaces the fill's picture
  (an IPC next, the rotation) cancels it the same way; motion off does the
  whole thing in one frame.
  Only the nearest thumbnails are kept in memory (`~/.cache/pilo/thumbs`
  holds the rest).
  `panels::wallpaper::layout` sizes the card from the output's **logical**
  size (80%, never more) and shrinks the 0.68-of-the-card stage to the band
  between the header and the name/footer rows, so a small logical screen (a
  5K panel at scale 4 is 1280x720; a 1280x720 one at scale 2 is 640x360)
  still holds the whole card. A floor on the sizing size would overflow it.
- A wallpaper change decodes **one** picture, not two: `WallOut::shown_px`
  keeps what is on screen (one full-size buffer per output) and the fade
  blends from it. The crossfade is painted by the `pilo-blend` thread
  (`services::wallpaper::Blender`): the loop reserves a shm slot
  (`Surf::begin_raw`), the painter blends SSE2 rows straight into it
  (`services::wallpaper::blend_into`), and `on_wall_blend` only attaches and
  commits (`Surf::commit_raw`). One frame in flight per output, one per
  `FADE_FRAME` (33 ms); the fade's last frame goes through the same path as a
  t=256 copy. While a fullscreen client is on the workspace an output shows
  (`CompState::fullscreen_on`: mapped, not hidden, `fullscreen != 0`, and
  `Client::shown_on` compares its workspace with the monitor's
  `activeWorkspace`/`specialWorkspace`) both the rotation and a pending change
  are held and applied when the client leaves fullscreen: the picture behind it
  is invisible and the change is pure cost.
- A fade frame's ownership has three guards. A `wl_buffer.release` carries the
  buffer generation it was made for (`BufKey.gen`), and only the current set
  may free a slot; otherwise a late release after a resize frees the blend
  thread's reserved slot. If the blend thread is missing or its send fails, the
  change cuts straight to the picture (`cut_to_wall`) instead of waiting
  forever. The final frame carries the picture it paints (the `shown` field of
  `BlendInFlight`), so a change requested while it is in flight keeps
  `shown`/`shown_px` on the picture that landed and the next change still
  fades.
- Quick controls live in `src/services/quick.rs`: airplane mode (iwd adapter
  power plus rfkill/bluetoothctl), do not disturb (`settings.dnd`: new
  notifications still enter the history but no toast), dark theme (switches
  between paired `config::THEMES` schemes via `Scheme::pair`, else `THEME` /
  `THEME_LIGHT`), keep awake (`systemd-inhibit --what=idle:sleep:handle-lid-switch
  … cat`, the stdin pipe held by pilo so a crash releases it; the tile is
  Unavailable without systemd-inhibit), night light (`hyprctl hyprsunset`'s
  warm-filter socket; Unavailable when no hyprsunset daemon runs, and this
  Hyprland has no night-light option in `getoption`), region screenshot
  (runs the user's `snip-capture area` — the SUPER+P bind's tool: slurp, grim
  into `$XDG_RUNTIME_DIR/snip`, then snip, which opens the capture and copies
  it to the clipboard itself, so nothing is saved under `~/Pictures/Screenshots`
  and there is no toast; `snip-capture` is looked up on PATH then
  `~/.local/bin/snip-capture`. With no snip-capture installed the tile falls
  back to `grim -g "$(slurp)"` under `~/Pictures/Screenshots` plus a local
  toast; this Hyprland's hyprctl has no screenshot command) and the power profile
  (`powerprofilesctl get/list/set`, also used by the settings window's System
  page). Reads are cached: the frame loop only reads `quick::snapshot()`,
  `quick::power_state()`, `quick::revision()` and `quick::take_toast()`;
  `quick::refresh()`, `quick::toggle(kind)`, `quick::request_power_refresh()`
  and `quick::request_power_set(profile)` queue work on the `quick` thread and
  wake the loop through the services pipe, while the settings window calls
  the blocking `quick::refresh_power()` / `quick::set_power(profile)`. Call
  `quick::refresh()` when the dashboard opens; `quick::shutdown()` at exit
  releases the inhibitor. `Scheme::dark` picks the surface-ramp direction in
  `theme::of` (light themes darken raised containers and send lowest/bright
  toward white).
- Settings are live now: `~/.local/state/pilo/settings.json`, edited by the
  native window. `config.rs` is only the defaults; a missing file is imported
  once from the QML `quickshell/by-shell/*/settings.json`.
- The settings window is an xdg-shell toplevel (`app_id=pilo-settings`);
  `pilo toggle settings-window` and the sidebar's "All settings…" open it;
  `pilo toggle settings` and the dashboard header's gear open the settings
  sidebar instead. The bar has no settings gear widget (an old
  `settings` layout key in `settings.json` is dropped on load). Its pages
  are the seven shared `settings_groups::Group`s and their sub-`Page`s (as
  in the settings-sidebar note), plus search and arrow-based layout ordering.
  It is excluded from the taskbar. Hyprland tiles it unless a float rule
  matches the class.
- Displays actions go through `hyprctl eval` with `hl.monitor({...})` — on
  this Hyprland `hyprctl keyword monitor` answers "unknown request". The page
  has a visual canvas: monitors can be dragged over each other, edges and
  centres snap, and holding a monitor over the layout for a second makes the
  others ease apart (moving it away eases them back). On drop the monitor is
  put in the gap, or nudged clear if it was never held long enough, so the
  committed layout never overlaps. Multi-monitor moves are applied into free
  space (a display is parked off to the side when two would swap). Drops
  regenerate `~/.config/hypr/monitors.lua` after a short delay. Identify
  shows numbered cards on every output for 5 s (its own `Kind::Identify`
  layer surfaces). Outputs follow the compositor: a monitor that appears
  after startup gets its layers, and an unplug is just a removed slot.

## Hard gotchas

- **Check selection contrast with the pressed layer on.** Everforest's 20%
  steel fill gives even full foreground only about 4.02:1 under a 12% state
  layer. Use `theme::t()`'s secondary container and matching ink together:
  `theme::of` chooses their tint for the pressed case. For pointer feedback
  use `app.bar_feedback(output, &target)` or `app.panel_feedback(&target)`;
  apply `over` to a known fill or `veil` once over a transparent row.
- **An empty bar scene can be the final frame.** Sliding a top bar fully
  offscreen drops every item. Use `Surf::ready()` to schedule the bar, never
  `prev_items.is_empty()` — Configure already requests a full draw, and a
  buffer release alone must not trigger another transparent frame.
- **The wallpaper surface is `Kind::Wall` at buffer scale 1.** Its layer
  Configure is the physical output size, so the dispatch branch forces
  `surf.scale = 1` instead of the output scale and falls back to
  `geom_w/geom_h` when a full-screen anchor configures 0. It uses the
  `pilo-wallpaper` namespace; a wallpaper at rest keeps one compositor-held
  buffer and `release_idle` punches the other shm slot. A fade frame holds a
  slot **reserved** (`ShmBuffers::reserve`: busy, mapping handed to the
  painter), so `present` can never draw into it while another thread paints;
  `Surf::gen` is bumped whenever the buffers are replaced and a frame that
  comes back with an old gen is dropped, never committed into a slot that now
  means something else. Every reserved slot is released or committed, so the
  two-slot pool cannot leak.
- **`pilo wallpaper` targets the compositor-focused output**, not the one
  under the pointer: IPC can run while the pointer is on another screen.
- **Carousel pictures are `Item::Image` with `clip`, `pan` and `opacity`.**
  `blit_cover` uses the **minimum** source/destination ratio (cover, never
  `max`, which samples past the edge and smears the last column) divided by a
  1.12 zoom; that leaves spare pixels for the pan. A positive `skew` shifts
  each row's window right towards the top, making the parallelogram mask;
  the white frame is a `Shape` polygon behind the picture. Panels are kept
  entirely inside the card because `Shape` has no clip of its own. `wall_scroll` is an index in carousel space and
  wraps by choosing the nearest copy of the index, so first/last are
  neighbours instead of a long spin.
- **Hyprland's exec PATH has no `~/.local/bin`.** Autostart/keybinds use
  `~/.local/bin/pilo` (a bare `pilo` prints "command not found").
- **Layer namespaces must stay `pilo-bar`, `pilo-popup`,
  `pilo-notifications`.** Hyprland's `fadeLayers` otherwise fades overlays in
  over ~4 s; the QML config already marks these `no_anim`.
- **A layer surface committed without a buffer gets a new Configure.** If you
  unmap and react to every Configure, you get a configure/unmap loop at
  thousands of Hz. `Surf::unmapped` makes the dispatcher ack and ignore
  Configure while a surface is intentionally hidden; `request_map` clears it.
- **Animate on the frame clock.** `step()` advances the tweens; every surface
  they move must be marked dirty in the same step (`bar` for slide/flare,
  `overlay` for `panel_t`, `dashboard` when the dashboard is the open panel).
  Without that the first frame lands mid-animation and the panel freezes until
  an unrelated pointer event arrives.
- **Every panel close re-arms auto-hide.** `schedule_hide` refuses while the
  pointer is on the bar or after `pilo bar open` (`bar_held`, until the pointer
  visits or the bar is closed). A full-screen overlay unmapping under a still
  pointer sends the bar no Enter, so `pointer_on_bar` reads the pointer's last
  place on the overlay too.
- **The dashboard is seated by the bar's exclusive zone, not by its margin.**
  A top/bottom-anchored layer is already placed below/above the bar's zone, so
  `dashboard_margins(zone)` adds `BAR_H - max(0, zone)` on the bar side: 0
  while the bar reserves `BAR_H`, `BAR_H` when it reserves nothing
  (`over_windows`, auto-hidden). With a floating bar (`sidebar_floating()`,
  any non-flush chrome) the anchored edge, right and other side also get
  `SIDEBAR_GAP`, so the card keeps its gap from the screen edge and the bar.
  Adding `BAR_H` unconditionally doubled the gap (y=64 on a 32 px bar).
  Margins are surface-local/logical; buffers are logical x scale. The
  exclusive zone is the sidebar width alone, not margin plus width: the
  compositor adds the anchored edge's margin itself.
- **The scene has no clip, so the slider pill's fill is born clipped.** The
  fill is a `w*frac` rect whose left corners follow the pill and whose right
  edge stays square; a plain rect would show a square corner at 0-100 %. The
  handle tick is drawn 6 px inside the fill's right edge (it disappears at 0 %
  and stays inside at 100 %). The whole pill is the drag target so the fill
  tracks the pointer; the icon mute hit and the trailing `>` are appended
  after it, so they win and never start a drag or change the value.
- **The loop sleeps unless something is moving or can be drawn.** A surface
  counts as waiting (`Surf::pending`) only when it has a change *and* a
  Configure: `dirty_all` and the tweens mark unmapped surfaces too, and
  nothing clears such a mark. An owed frame callback does not count either
  (it wakes the poll itself). With the loop asleep, `next_deadline_ms` must
  only name deadlines `step()` will act on; one left in the past is a 1 ms
  spin. The 1 Hz clock timer is the only wakeup at rest.
- **The dashboard's exclusive zone is stepped per frame.**
  `apply_dashboard_zone` commits the dashboard layer with the slide so
  Hyprland re-tiles windows; it runs from `step()`.
- **The picker's card is on a higher layer than the bar.** The overlay is
  `Layer::Overlay` and the bar `Layer::Top`, so a full-screen card covers the
  bar: the bar can only be seen flowing in once the card is dropped. The fill
  drops it on the frame the wallpaper layer lands under it (the same pixels),
  then reveals the bar, so the order stays grow → card gone → bar → switch.
- **The dashboard needs the overlay backdrop to dismiss on an outside click.**
  Its 404 px surface only receives events inside its input region, so
  `panels::build` gives `Panel::Dashboard` a full-screen transparent
  `ClosePanel` scene on the overlay beneath it. While open, a click outside
  closes the dashboard instead of reaching the window (same as other panels).
  The backdrop's input region is the screen minus the bar's drawn parts
  (`BarScene::solid`: strip, capsule or islands), so bar icons still switch
  faces and a click on an empty stretch of the strip closes.
  The sidebar's own input region is the visible strip, which slides. Focus is
  deliberately not a close trigger: `sync_comp` used to compare the active
  window against the one at open, which made the panel vanish when a
  notification or tool took focus without a click (T18 removed it).
- **The Wi-Fi passphrase never goes in argv.** iwctl only prompts for it on
  a TTY, so `net_connect` runs `script -qec "iwctl station <dev> connect
  <ssid>" /dev/null` (a pty) and writes the passphrase on stdin; no
  `--passphrase` argument exists to show in `/proc/<pid>/cmdline`. `script`
  echoes the typed passphrase, so the captured output has it replaced with
  `***` before it can become the row's error. The command runs off the frame
  thread, and a task that never resolves is failed by the UI's 12 s timer
  (`net_connect_timeout`); a slow link that comes up afterwards retires the
  Failed row in `read_net`. The passphrase field is keyed by SSID, not list
  index, because the 2 s scan poll reorders the list. nmcli uses `--ask` with
  the password on stdin for the same reason.
- **Bluetooth scan is bounded and pairing is interactive.** The section's
  scan is `bluetoothctl --timeout 20 scan on` on its own thread; closing the
  section/panel or the radio sends `scan off`. Pairing runs an interactive
  `bluetoothctl --agent KeyboardDisplay` child, keeps its stdin in
  `Shared::bt_stdin`, and turns a "confirm passkey"/yes-no line into a
  dashboard prompt answered by `bt_prompt_answer` (the pair thread also
  trusts and connects on success, with a 25 s cap). Paired-device battery is
  parsed from `bluetoothctl info` only in the fast (dashboard-open) poll;
  `read_bt` replaces the device list but the worker preserves the task,
  scan and prompt fields owned by those threads. "Nearby" is not BlueZ's
  whole unpaired cache: the scan thread parses `[NEW]`/`[CHG] Device …`
  lines (after `strip_ansi` — 5.88 colours them even on a pipe) into
  `Shared::bt_found` and only those addresses are shown, so a
  stale cache entry cannot be tapped. Battery `info` runs only for paired
  connected devices. Wi-Fi/Bluetooth lists show 5/4 rows and scroll with the
  wheel when longer.
- **A dead thread's wake pipe is hung up, not quiet.** `poll()` reports
  `POLLHUP` on it for ever, so the main loop drops a source that is hung up
  with nothing left to read (`hung_up` in `src/main.rs`); for notifications
  that also drops the daemon (session bus lost, or none at start).
- **Service threads sleep until their next deadline.** The services worker
  and the DDC thread wait on a `services::Kick`, the notification thread in
  `poll()` on the bus and its command pipe. Anything that changes what is due
  (a pending slider value, a fast-refresh flag, a queued D-Bus command, stop)
  must kick after writing it, or it waits for the next periodic read; a
  `sleep` or timeout tick in one of these loops costs idle wakeups.
- **DDC brightness is its own thread.** `services/brightness_loop` handles
  `pending_brightness` (detect + `getvcp 10`, then `setvcp`) and wakes the UI
  through a dup of the services pipe. A read is ~650 ms each; never run it on
  the audio/network worker or the frame loop. Every open re-runs `detect`
  because ddcutil numbers displays in i2c-bus order and renumbers them when a
  lower-bus monitor is unplugged; the number from that detect is reused only
  for slider writes during the same open. The notification history file is
  `$XDG_STATE_HOME/pilo/notifications.json` (cap 100); loaded entries have
  their daemon ids cleared because ids restart with each process.
- **Overlays are mostly transparent.** `present()` clears the damaged region
  before drawing. Partial damage is safe for the overlay because the damage
  union follows the card during scale/fade and includes the old position; the
  bar also uses it.
- **dbus-rs `Iter::get` does not advance.** Call `it.next()` after each field
  when reading `Notify` arguments. `CloseNotification` from `gdbus` may send
  `i` instead of `u`; accept both.
- **Power actions are confirmed.** The launcher footer sets
  `model.power_confirm`; only the Yes button runs `systemctl poweroff|reboot|
  suspend`. Sign out is immediate (`hl.dsp.exit()`). `pilo power …` is the
  IPC equivalent for keybinds.
- **Holidays are Swedish and pure.** `src/holidays.rs` computes Easter and the
  movable feasts; `config.calendar_holidays` gates dots/colours and
  `config.holiday_footer` gates the footer name. Calendar targets encode the
  date as `yyyy*10000 + (m+1)*100 + d`, so the footer can resolve a hovered
  cell.
- **Quit uses the app's native stop.** Closing the last window of an app (or its
  Quit row) uses `flatpak kill <X-Flatpak id>` for Flatpak apps, a Desktop
  Entry action named Quit/Exit, or `steam -shutdown`; other apps fall back to
  closing their windows. `pilo quit <app>` is available for keybinds and for
  apps hidden to the tray. Vesktop is `dev.vencord.Vesktop` (Flatpak).
- **Taskbar menus are per app.** Right-clicking an icon (or left-clicking an
  app with several windows) opens only that app's windows plus its Desktop
  Entry `Actions=` jump list (Firefox private window, Steam Library). The
  overflow chip opens all apps and shows no actions.
- **Settings changes must be applied, not just saved.** `AppState::
  on_settings_changed` reveals the bar / reapplies the exclusive zone, calls
  `apply_motion`, dirties every layer, and (only for an edge change) rebuilds
  the bar layer surfaces with `recreate_bars`. Theme and layout are read every
  frame, so they need no rebuild.
- **The settings toplevel is not a layer surface.** Its buffers/frame
  callbacks use `settings_window::SID`; buffer-release and Configure handling
  branch on it. Pointer/keyboard events route to it while the pointer is on it
  or `keyboard_surface` is its SID. `wl_keyboard::Enter` is what makes Escape
  work — it was missing at first.
- **The bar's input region is a mask.** Centered chrome only accepts clicks on
  the capsule; auto-hidden bars accept the 2 px reveal strip. Panel cards are
  tagged `PanelBody` so clicks on empty card space don't fall through to the
  backdrop.
- **Wayland surfaces own their buffers.** `Surf::unmap` frees them (RSS drops
  from ~25 MB to ~11 MB when a panel closes).
- **Hyprland dispatchers are Lua.** Use
  `hyprctl dispatch 'hl.dsp.focus({ workspace = N })'`; window focus/close use
  `hl.dsp.focus({ window = "address:0x…" })` / `hl.dsp.window.close({...})`.
- **`hidden` is not "off screen".** Hyprland reports `mapped`, `hidden` and
  `visible` true for a window on a background workspace, or on a special
  workspace (`special` or `special:<name>`) the monitor is not showing;
  `CWindow::hidden` is only set for real hidden windows. On-screen is
  `Client::shown_on` against the monitor's `activeWorkspace`/`specialWorkspace`
  from `monitors -j`.
- **Urgency exists only as an event.** No `-j` listing on 0.57.2 carries it,
  so `CompState::urgent` is built from socket2 `urgent>>address` (no `0x`) and
  dropped on `activewindowv2`/`closewindow` or once the window's workspace is
  on a monitor; a window urgent before pilo started is unknown. The listener
  queries 60 ms after a burst and at most 150 ms after its first event, and
  blocks while idle.
- **`clients -j` gives a client's monitor as a number, not a name.** `query()`
  resolves it through the monitor list (`monitor_name`) into `Client.monitor`,
  the exact name the workspace switcher compares; `Client.monitor_id` keeps
  the number for `fullscreen_on`.
- **Hyprland warns about transient monitor overlaps.** Applying two positions
  that cross each other can emit a delayed "monitor layout is set up
  incorrectly" notification even when the final layout is valid. Move each
  display into free space, and park one past the layout when two would swap.
- **Outputs are slots, not a compact list.** `outs[i]` owns `sid(i, kind)`,
  so a `wl_registry.global_remove` for a `wl_output` leaves an empty
  tombstone (`Out::disconnect`: layers destroyed, `connected = false`) and a
  returning output reuses the first free slot (`on_global`). Never remove an
  `Out` from the middle of `outs`: every surface id, `toast_out`,
  `model.panel_out` and wallpaper index would point at the wrong monitor.
  `pilo status` lists connected slots only, so a tombstone never shows as an
  empty monitor.
  Layers for an output that appears after startup are made on its first `Done`
  (`on_output_ready`), never at bind time, so the first buffer already has the
  output's scale; size comes from the first Configure.

## Test

- `cargo test` covers the pure layers: scene layout/damage, rasterizer, fonts,
  chrome outlines, fuzzy search, ISO weeks.
- Live: `grim -o <MONITOR>` for screenshots; `ydotool mousemove -a` is
  inaccurate with pointer acceleration, use relative moves (`-x/-y` without
  `-a`). `wtype 'text'` types into the launcher (it holds keyboard focus).
- Do not kill `qs` with `pkill -x qs` if other Quickshell instances may run;
  use its PID.

## Attribution

The Wayland plumbing, CPU rasterizer, scene graph, damage and animation
primitives are adapted from xiq (MIT). Keep `LICENSE` with the project.
