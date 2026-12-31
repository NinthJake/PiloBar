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
- The bar's launcher icon is drawn, not a glyph: `src/bar/launcher_mark.rs`
  ("Two orbits", pure `pose` in an 18 px box centred in the 32 px cell).
  Opening swings the two dots, then the two pills, half way round the centre;
  open has the shape of rest. Each bar has its own `Out::launcher_mark`
  springs (open, hover lean, press shrink); `step_launcher_marks` heads them
  from the model, so every way of opening or closing plays it (a close turns
  it at once, during the fade), and marks only a bar whose mark moved. Colour
  and disc stay `icon_button_content`'s. Motion off: no travel.
- Round bar buttons (`components::disc_button`) draw a 28 px disc
  (`BAR_DISC`) in the 32 px cell: a full-height one is cut flat by the bar's
  edge. Icon glyphs there are centred by drawn ink (`center_ink`), because
  Nerd Font icons are up to twice as wide as their advance.
- The status icons that show a state (Wi-Fi, ethernet, sound, microphone,
  monitor brightness, Bluetooth, bell, moon, sun) are drawn by
  `src/ui/icons.rs`, not by a font glyph; no panel keeps its own shapes or
  thresholds. A `Mark` is a `Kind` and a `Pose` (lit parts, level, slash, "!",
  side dots), made by one constructor per icon from a stage; `Symbol` is a
  glyph or a mark, so a button or row takes either, and `icons::inline` puts a
  mark in a row's text as wide as a font icon. Unlit parts are at `UNLIT`
  (28 %), mixed as plain alpha (`blend_cov`, not text's linear light, which
  shows 28 % as half on dark). Each mark is centred by its own `Kind::offset`, the same for every
  stage, so nothing shifts sideways between stages.
  - Live icons are `AppState::marks` (`icons::Live`): drop-back thresholds
    and one morph tween per icon, shared by every bar and panel showing it.
    `sync_icons` heads them before each render, `step_icons` advances them on
    the frame clock and marks what shows them (the bars only for network and
    sound), and only "connecting" schedules
    a wakeup (300 ms steps). Motion off switches in one frame. List rows use
    the constructors (`network_mark(signal)`) with no history.
  - Ethernet is the network sign (three boxes); Bluetooth the bare rune with
    side dots, and when off the slash lies over the faded rune with no gap,
    only there. The bell is still the font glyph.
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
  `pilo wallpaper picker`): the whole output, no panel. Behind everything the
  selected picture blurred and darkened (`Item::Backdrop`, turning to the next
  one; the plain scrim until the first is ready), a wide slanted card with the
  output's shape and three slim slices either side, the tidied name with
  "folder · i / n" (counted within that folder) under it. One velocity-carrying
  spring, `wall_scroll`, drives all of it: `Geometry::slot(d)` gives a card's
  place, width, height and dimming from its distance alone, with widths linear
  through the first slot so two neighbours always add up to the same and every
  gap stays exact while they trade places. A small folder repeats; one picture
  is shown once; an empty folder opens too and says so. Auto, interval and
  shuffle appear on mouse movement, stay while the pointer is over them and go
  again (`Gallery::moved`); keys do not bring them out. `panels::wallpaper::scene`
  is pure (`View`), so stills and timing need no compositor. While it is open the picker owns the invoking
  monitor (`app::picker_screen`): that output switches to an empty named
  workspace, `pilo-picker-<pid>` (`config::PICKER_WORKSPACE` is the prefix,
  plus the process id, so no user workspace — not `picker`, not even exactly
  `pilo-picker` — is ever moved), which takes the user's windows away. A
  special workspace the user had open is put away with it and shown again on
  close. The picker shows none of its own: Hyprland dims a monitor that shows
  one (`decoration:dim_special`, 0.2 by default), a brightness step. Only that output's bar goes: its own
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
  monitor only when it shows a workspace with the `pilo-picker-` prefix (only
  a crash leaves one) — back to its lowest numbered workspace; a special with
  that prefix is cleared. Each transition is *one* `hyprctl eval` (a called
  function holding `local m = hl.get_monitor(…); …`), so no frame can render
  between the special and the workspace.
  Opening is that grow reversed (`app::picker_open`, `panels::wallpaper::
  opening`): the first frame is the wallpaper layer's own pixels over the whole
  output, which shrink into the card's live seat; the rest fades in from u 0.4.
  A spring drives it, so Esc or a toggle midway turns it round with its
  velocity (`PickerOpen::reverse`/`resume`) and the reversed end drops the
  picker with no further fade. An apply asked for before arrival is queued and
  run on arrival; if the layer has meanwhile been given another picture, a
  close goes at once instead of growing the old pixels back. The card keeps the
  layer's pixels until the gallery's sharp copy has faded in, has failed, or
  the card has been scrolled off the stage. With motion off, no takeover, a current picture outside
  the folder, a wallpaper change still under way or no layer pixels, the picker
  fades in as before. The plain fade takes turns: the cards are opaque
  before the scrim and backdrop show and stay so until they have gone
  (`background_share`), because half-faded layers darken the middle card, which
  is the wallpaper's own picture.
  Choosing a picture — Enter, a click on the selected card, or
  `pilo wallpaper next|set` while the picker is open — runs `app::picker_fill`:
  the change is committed to the layer first, then the selected card grows to
  the output rect (`panels::wallpaper::fill_between`: edge, other cards, name and
  controls gone in the first third, the slant closing, the background leaving,
  the pan easing to none), drawn from **the layer's own decode** (the card's
  copy only until it lands). The picker prefetches the selected picture as soon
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
  The open picker's pictures are `app::gallery::Gallery`: for each picture
  within 5 of the selection a soft copy (a fifth of the card), for those within
  4 a sharp one (the card's size), and backgrounds next to the selection, all
  from `services::wallpaper::Pictures`, whose fd the main loop polls. It is
  made on open and dropped on close. Once everything near is there and the
  camera rests, it asks for the soft copy of each picture it has no tiny copy
  of, `SWEEP` at a time, nearest first, and keeps only that. Scrolling replaces
  that queue.
  - A card is never blank: until its soft copy is there it shows the tiny copy
    (48 px wide, `Gallery::tiny`, kept for as long as pilo runs), or with none
    a tonal fill with a picture mark; soft and sharp each fade in over it.
  - Soft and sharp copies are kept in `~/.cache/pilo/thumbs`, so a warm open
    decodes no picture; sharp ones are a few MB each and trimmed on open to
    `SHARP_CACHE_BYTES`, the longest unused first.
  - The threads decode at most `DECODE_PIXELS` at once (a larger picture goes
    alone), and PNGs are read row by row: 4 large decodes side by side, or one
    16-bit 8K PNG read whole, cost hundreds of MB.
  Landing sharp copies fade one part of the stage at a time (soft ones never
  wait, as a card without one shows only a stand-in; `Gallery::release`:
  the middle card, then the left slices, then the right), because a frame
  repaints the box around what changes; before the opening shows any card
  they are simply there. An `Item::Image` marked `opaque` at full opacity lets
  `render_banded` skip what it covers, and an arrived `Item::Backdrop`
  (`replace`) writes as over nothing, so the surface is not cleared first.
  The soft and sharp copies of a see-through slice share its opacity
  (`panels::wallpaper::crossfade`), entrance alpha included, so the fade
  between them does not change its brightness. The controls only react to
  motion over the picker's own overlay.
  `panels::wallpaper::layout` sizes everything from the output's **logical**
  size, and on a small one the card gives up height so the controls still fit
  under the name (640x360).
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
- **Picker cards are `Item::Image` with `clip`, `pan` and `skew`** (`zoom`
  1.0, so the selected card shows nearly all of the picture). The blit cuts the
  slanted sides at whole pixels, so the anti-aliased edge (four thin `Shape`
  quads, not one ring, which would rasterise the whole card) must cover them.
  Cards are kept on screen: `Item` rects are unsigned, so a card past the last
  slice narrows to nothing instead of sliding off. `wall_scroll` is an index in
  carousel space and wraps by choosing the nearest copy of the index, so
  first/last are neighbours instead of a long spin.
- **Time the picker offscreen:**
  `cargo test --release picker_frame_times -- --ignored --nocapture`, and
  `picker_stills` with `PILO_PICKER_STILLS=<dir>` for pictures of it
  (`src/app/picker_timing.rs`).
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
- **The scene has no clip, so a slider fill is its track's shape, cut.**
  `Style::cut` paints only the leftmost px of a rect that keeps the track's own
  size and corners. A narrower rect of its own has its radius clamped to half
  its width and pokes out of the rounded cap, and near full its outline does
  not match the track's either. The pill's handle tick sits 6 px inside the
  fill's right edge and is left out below 11 px, where the cap cannot hold it.
  The whole pill is the drag target so the fill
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
- **The bar's Wi-Fi, volume and microphone values are live with every panel
  closed.** The light network poll (15 s) still reads the link's signal from
  what the backend already knows (`nmcli … list --rescan no`, `wpa_cli
  signal_poll`, iwd's RSSI), never scanning; a read that fails keeps the last
  value of the same link (`keep_signal`). Outside audio changes come from a
  `pactl subscribe` child (`services/audio_events.rs`): only sink, source and
  server events count (pilo's own reads are clients, so reacting to those
  would loop), bursts are answered by one read `AUDIO_EVENT_SETTLE` later, the
  child has `PR_SET_PDEATHSIG` and is restarted with backoff, and the 1 s / 5 s
  poll stays as the fallback. Service state reaches the model only through
  `AppState::sync_services`, which is what marks the repaint.
  A volume or mic write is put in the state before it stops being pending
  (`take_settled`), and pending is asked before the state is copied, so a
  repeated step is never counted from the old value. All `nmcli -t`/`-g`
  output is read with `nm_fields`: it escapes ':' and '\\' inside values.
- **The Wi-Fi passphrase never goes in argv.** iwctl only prompts for it on
  a TTY, so the iwd path of `net_connect` runs `script -qec "iwctl station
  <dev> connect <ssid>" /dev/null` (a pty) and writes the passphrase on stdin;
  no `--passphrase` argument exists to show in `/proc/<pid>/cmdline`. `script`
  echoes the typed passphrase, so the captured output has it replaced with
  `***` before it can become the row's error. The command runs off the frame
  thread, and a task that never resolves is failed after 12 s by the services
  worker (`expire_connect`), sidebar open or not; a returned command makes the
  worker read the network at once (`connect_ended`), and a slow link that
  comes up after the timeout retires the Failed row. A read is merged with the
  task as it is when the read is done (`merge_net`), never the copy from
  before it. The passphrase field is keyed by SSID, not list
  index, because the 2 s scan poll reorders the list. nmcli uses `--ask` with
  the password on stdin for the same reason. **NetworkManager is preferred
  over iwd whenever it is running**: with `wifi.backend=iwd`, `iwctl station
  list` still shows the station, but NetworkManager owns the connection and a
  direct iwctl connect is rejected ("Operation aborted"), which pilo used to
  show as "Wrong password or connection failed". Every network action
  (`net_scan`, `net_connect`, `net_disconnect`, `net_radio`) selects its
  backend with `detect_net()` — not by checking whether `iwctl` can see a
  station — and `read_net` re-detects on a full read. A saved NetworkManager
  profile marks its SSID `known` in `read_nm`, so a tap reconnects it with
  `nmcli connection up` instead of asking for the password again.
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
