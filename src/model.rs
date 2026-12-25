//! Shared, display-ready state. Everything here is pure: services fill it,
//! the scene reads it, and unit tests can build it without a compositor.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Which choice row a settings-sidebar chip belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChipGroup {
    Chrome,
    Shape,
    Edge,
    Motion,
    Theme,
    ClockShow,
    WeekStart,
    LauncherSort,
    Power,
}

/// One control of the settings sidebar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ctl {
    /// A group header (index into `settings_groups::Group::ALL`).
    Section(usize),
    Toggle(crate::settings_window::ToggleKey),
    Slider(crate::settings_window::SliderKey),
    Chip(ChipGroup, usize),
    /// Enable or disable monitor `i`.
    DisplayToggle(usize),
    /// Open the full-screen arrange overlay.
    Arrange,
    Search,
    SearchClear,
    AllSettings,
    /// Open the full editor window on a sub-page.
    OpenPage(crate::settings_groups::Page),
    /// Open the window on its reset confirmation.
    OpenReset,
}

/// What the right-edge sidebar shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DashMode {
    #[default]
    Control,
    Settings,
}

/// What a pointer hit refers to. Indices point into the model vectors that
/// produced the current frame.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    Launcher,
    Taskbar(usize),
    TaskbarOverflow,
    Workspace(i32),
    /// Pick a workspace tile in the overview (index into `ws_tiles`).
    WsSelect(usize),
    /// A window card on a workspace tile: tile index, window index.
    WsWindow(usize, usize),
    Clock,
    Network,
    Sound,
    /// A control inside the settings window (its own input routes the click).
    Settings,

    ClosePanel,
    PanelBody,
    CalPrev,
    CalNext,
    CalToday,
    CalDay(i64),

    NetRefresh,
    NetRadio,
    NetDisconnect,
    NetSsid(usize),

    BtRadio,
    BtDevice(usize),
    BtDisconnect(usize),

    VolMute,
    VolSlider,
    VolSink(usize),

    MicMute,
    MicSlider,
    DashWifi,
    DashBt,
    DashBright,
    DashHistory,
    /// A monitor card on the arrange canvas (index into `comp.monitors`).
    ArrangeMon(usize),
    /// Hover of one history row (absolute index into the dashboard history).
    DashHistoryRow(usize),
    DashClearAll,
    /// Clear one history entry (absolute index, not the row on screen).
    DashClearOne(usize),
    /// The trailing `>` action of a sidebar slider pill (0 brightness,
    /// 1 volume, 2 microphone).
    DashSliderAction(usize),

    DashWifiRow(usize),
    DashWifiRadio,
    DashNetRefresh,
    DashNetDisconnect,
    DashBtRadio,
    DashBtScan,
    DashBtPairedRow(usize),
    DashBtNearbyRow(usize),
    DashBtPromptYes,
    DashBtPromptNo,
    /// The second page's back arrow.
    DashPageBack,
    /// The Energy row's chevron.
    DashEnergy,
    /// One power profile choice on the Energy page.
    DashProfile(crate::services::quick::PowerProfile),
    /// One of the dashboard's six quick tiles.
    DashQuick(crate::services::quick::QuickKind),
    /// The sidebar header: rename, Settings, lock, power.
    DashName,
    DashSettings,
    DashLock,
    DashPower,
    /// The header's name field while it is being edited.
    DashNameField,
    /// A control of the settings sidebar (`panels::settings_side`).
    Set(Ctl),

    WinFocus(usize),
    WinClose(usize),
    AppAction(usize, usize),
    QuitApp(usize),
    Power(PowerAction),
    PowerLogout,
    PowerConfirm,
    PowerCancel,

    /// Launch, switch to or open the item at this index of
    /// `launcher_results`.
    Launch(usize),
    /// Item index, then the index into its app's Desktop Entry actions.
    LaunchAction(usize, usize),
    /// Pin or unpin the app at this item index.
    LaunchPin(usize),
    /// Home's "All apps" entry.
    LaunchAll,
    /// Picture, wrapped copy, and the rendered image skew (f32 bits).
    WallPick(usize, isize, u32),
    WallAuto,
    WallShuffle,
    WallInterval,

    NotifClose(usize),
    NotifDefault(usize),
    NotifAction(usize, usize),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum NetBackend {
    #[default]
    Unknown,
    NetworkManager,
    Iwd,
    ConnMan,
    Wpa,
    Generic,
}

impl NetBackend {
    pub fn name(self) -> &'static str {
        match self {
            NetBackend::NetworkManager => "NetworkManager",
            NetBackend::Iwd => "iwd",
            NetBackend::ConnMan => "ConnMan",
            NetBackend::Wpa => "wpa_supplicant",
            NetBackend::Generic => "kernel",
            NetBackend::Unknown => "unknown",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Net {
    pub ssid: String,
    pub signal: i32,
    pub secured: bool,
    pub known: bool,
    pub connected: bool,
}

/// Idle -> running -> failed; a success returns to idle and the live
/// connected state takes over. Shared by the Wi-Fi and Bluetooth rows so the
/// UI has one set of rules for "connecting", "failed" and "stale result".
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TaskPhase {
    #[default]
    Idle,
    Running,
    Failed,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TaskState {
    /// SSID or Bluetooth address the task is for.
    pub target: String,
    pub phase: TaskPhase,
    pub error: String,
}

impl TaskState {
    pub fn start(target: &str) -> Self {
        Self {
            target: target.to_string(),
            phase: TaskPhase::Running,
            error: String::new(),
        }
    }

    pub fn fail(target: &str, error: impl Into<String>) -> Self {
        Self {
            target: target.to_string(),
            phase: TaskPhase::Failed,
            error: error.into(),
        }
    }

    /// A finished task: the connected device list is the source of truth now.
    pub fn succeed() -> Self {
        Self::default()
    }

    pub fn running_for(&self, target: &str) -> bool {
        self.phase == TaskPhase::Running && self.target == target
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct NetState {
    pub backend: NetBackend,
    pub connected: bool,
    pub wired: bool,
    pub powered: bool,
    pub iface: String,
    pub ssid: String,
    pub signal: i32,
    pub detail: String,
    pub networks: Vec<Net>,
    pub busy: bool,
    /// The last connect task (Wi-Fi only; wired has none).
    pub conn: TaskState,
}

impl Default for NetState {
    fn default() -> Self {
        Self {
            backend: NetBackend::Unknown,
            connected: false,
            wired: false,
            powered: true,
            iface: String::new(),
            ssid: String::new(),
            signal: 0,
            detail: String::new(),
            networks: Vec::new(),
            busy: false,
            conn: TaskState::default(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BtDevice {
    pub name: String,
    pub address: String,
    pub connected: bool,
    pub paired: bool,
    /// Battery percentage from `bluetoothctl info`, when BlueZ reports it.
    pub battery: Option<u8>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BtTaskKind {
    #[default]
    None,
    Pair,
    Connect,
    Disconnect,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct BtState {
    pub available: bool,
    pub powered: bool,
    pub adapter: String,
    pub devices: Vec<BtDevice>,
    pub busy: bool,
    /// A bounded scan is running (started when the section opened).
    pub scanning: bool,
    pub conn: TaskState,
    pub task_kind: BtTaskKind,
    /// BlueZ's confirmation text while pairing (passkey / yes-no prompt).
    pub prompt: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sink {
    pub name: String,
    pub description: String,
    pub active: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct AudioState {
    pub volume: f32,
    pub muted: bool,
    pub sink: String,
    pub sinks: Vec<Sink>,
    pub pw: bool,
    /// Default source (microphone): volume 0..1.5, mute and whether a source
    /// was found at all.
    pub mic_volume: f32,
    pub mic_muted: bool,
    pub mic_available: bool,
    /// The source has been looked for: `mic_available` false means none.
    pub mic_known: bool,
}

impl AudioState {
    /// Whether the control center gives the microphone a row: not once it is
    /// known to be missing.
    pub fn mic_shown(&self) -> bool {
        !self.mic_known || self.mic_available
    }
}

impl Default for AudioState {
    fn default() -> Self {
        Self {
            volume: 0.0,
            muted: false,
            sink: String::new(),
            sinks: Vec::new(),
            pw: false,
            mic_volume: 0.0,
            mic_muted: false,
            mic_available: false,
            mic_known: false,
        }
    }
}

/// One notification kept in the dashboard's history (persisted across
/// restarts). `at` is Unix seconds so it survives the process.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct NotifHistory {
    pub id: u32,
    pub app: String,
    pub summary: String,
    pub body: String,
    pub icon: String,
    pub urgency: u8,
    pub at: u64,
}

/// A keyboard focus stop on the control center's root page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DashFocus {
    /// One of the six quick tiles.
    Tile(crate::services::quick::QuickKind),
    /// One of the slider pills (0 brightness, 1 volume, 2 microphone).
    Slider(usize),
}

/// The control center's Tab order on the root: the six tiles in tile order
/// (after the split rows), then the slider pills that exist.
pub fn dash_focus_order(sliders: [bool; 3]) -> Vec<DashFocus> {
    let mut order: Vec<DashFocus> = crate::services::quick::QuickKind::ALL
        .iter()
        .map(|k| DashFocus::Tile(*k))
        .collect();
    for (i, ok) in sliders.iter().enumerate() {
        if *ok {
            order.push(DashFocus::Slider(i));
        }
    }
    order
}

/// The next focus stop from `cur` in `order`: Tab moves forward, BackTab
/// backward; after the last stop the focus leaves the group (`None`).
pub fn dash_focus_next(
    order: &[DashFocus],
    cur: Option<DashFocus>,
    forward: bool,
) -> Option<DashFocus> {
    if order.is_empty() {
        return None;
    }
    match cur.and_then(|c| order.iter().position(|o| *o == c)) {
        None => {
            if forward {
                Some(order[0])
            } else {
                order.last().copied()
            }
        }
        Some(pos) if forward => order.get(pos + 1).copied(),
        Some(0) => None,
        Some(pos) => order.get(pos - 1).copied(),
    }
}

/// Dashboard open state that is not a service: which page is up and where
/// the page slide is, and where the notification history is scrolled.
#[derive(Clone, Debug, Default)]
pub struct DashboardState {
    /// The page stack: the root, and the one page that can sit above it.
    pub pages: PageStack,
    /// The page slide: 0 shows the root, 1 the page above it.
    pub page_t: crate::ui::anim::Tween,
    /// The power button's menu is open on the sidebar.
    pub power_menu: bool,
    /// The header's name field is being edited; this is the typed text.
    pub name_edit: Option<String>,
    pub mode: DashMode,
    /// The next open of the sidebar is the settings one (set by
    /// `pilo toggle settings`, consumed by `toggle_panel`).
    pub want_settings: bool,
    /// The one settings section expanded.
    pub set_open: Option<usize>,
    pub set_query: String,
    pub set_search_focus: bool,
    /// Keyboard focus: index into the rows the sidebar currently shows.
    pub set_focus: Option<usize>,
    pub set_notice: String,
    /// The power profile as last read (copied from the service thread's value).
    pub set_power: String,
    /// How many focusable rows the last layout had (Tab wraps at it).
    pub set_rows: std::cell::Cell<usize>,
    /// Scroll the focused row into view on the next layout.
    pub set_follow: std::cell::Cell<bool>,
    pub wifi_open: bool,
    pub bt_open: bool,
    pub history: Vec<NotifHistory>,
    /// Index of the newest entry shown at the top of the list.
    pub history_scroll: usize,
    /// The one history row (absolute index) expanded to its full body.
    pub history_open: Option<usize>,
    /// How many rows the last dashboard layout fitted; the wheel uses it to
    /// stop the list at the last full page instead of scrolling into blank.
    pub history_rows: std::cell::Cell<usize>,
    /// Scroll of the dashboard's section column (pixels) when it cannot fit;
    /// the history keeps its own pinned viewport.
    pub fixed_scroll: std::cell::Cell<u32>,
    pub fixed_scroll_max: std::cell::Cell<u32>,
    /// Keyboard focus on the sidebar: one of the six quick tiles or one of
    /// the slider pills (0 brightness, 1 volume, 2 microphone), set by Tab
    /// or a click.
    pub focus: Option<DashFocus>,
    /// The quick tiles' eased on/off fill (0 = tonal/off, 1 = primary/on),
    /// in `QuickKind::ALL` order.
    pub quick_t: [crate::ui::anim::Anim; 6],
    /// The header's default name: the account's real name, else the user
    /// name. Read once at start.
    pub default_name: String,
    /// The computer's short hostname, read once at start.
    pub hostname: String,
    /// SSID whose password field is open (not an index: the scan reorders
    /// the list) and what has been typed.
    pub wifi_edit: Option<String>,
    pub wifi_pass: String,
    /// List scroll offsets in rows (BlueZ/Wi-Fi lists can be longer than the
    /// few rows that fit).
    pub wifi_scroll: usize,
    pub bt_pair_scroll: usize,
    pub bt_near_scroll: usize,
    /// Start of the connect attempt, for the "not stuck on connecting" timer.
    pub wifi_since: Option<Instant>,
}

/// A decoded icon (premultiplied ARGB, square-ish `w`×`h`).
#[derive(Clone, Debug)]
pub struct IconPx {
    pub w: u32,
    pub h: u32,
    pub px: Arc<Vec<u32>>,
}

impl PartialEq for IconPx {
    /// Compare identity, not pixels: icons are immutable once decoded, and a
    /// full pixel compare in the per-frame damage diff would be wasteful.
    fn eq(&self, other: &Self) -> bool {
        self.w == other.w && self.h == other.h && Arc::ptr_eq(&self.px, &other.px)
    }
}

/// A Desktop Entry jump-list action (`[Desktop Action …]`): Firefox's
/// "New Private Window", Steam's "Library", etc.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DesktopAction {
    pub id: String,
    pub name: String,
    pub exec: String,
    pub icon: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DesktopApp {
    pub id: String,
    pub name: String,
    pub exec: String,
    pub icon: String,
    pub comment: String,
    pub generic_name: String,
    /// `Keywords=`, still `;`-separated.
    pub keywords: String,
    pub terminal: bool,
    /// Flatpak application id (`X-Flatpak=…`), when this entry is a Flatpak.
    pub flatpak: Option<String>,
    pub actions: Vec<DesktopAction>,
}

/// Running windows grouped by app, with the Desktop Entry that supplies the
/// display name and jump-list actions.
#[derive(Clone, Debug)]
pub struct TaskGroup {
    pub key: String,
    pub name: String,
    pub windows: Vec<usize>,
    pub app: Option<usize>,
}

/// Tiles per row in the launcher's Home grid. The view lays the tiles out
/// with it and the arrow keys step through the grid by it.
pub const LAUNCHER_COLUMNS: usize = 4;

/// Which of the launcher's three faces is up.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LauncherView {
    /// Nothing typed: pinned and recent tiles, then the "All apps" entry.
    #[default]
    Home,
    /// A query: the top hit, other apps, files.
    Results,
    /// The full list, reached from Home's "All apps".
    AllApps,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SectionKind {
    Pinned,
    Recent,
    TopHit,
    /// "Apps": the other hits, the full list, or Home's second grid before
    /// anything has been launched.
    Apps,
    Files,
    /// Home's "All apps" entry; no heading.
    All,
}

/// A headed run of `launcher_results[start..start + len]`. Sections are in
/// order, never empty, and cover the list without gaps.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LauncherSection {
    pub kind: SectionKind,
    pub start: usize,
    pub len: usize,
}

/// An app in the launcher. Its name and Desktop Entry actions are
/// `model.apps[app]`'s.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AppHit {
    pub app: usize,
    /// Matched positions in the name, as ascending `chars()` indices.
    pub matched: Vec<usize>,
    pub running: bool,
    pub pinned: bool,
}

/// One selectable entry; `launcher_sel` indexes the flat list of these.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LauncherItem {
    App(AppHit),
    File(String),
    AllApps,
}

pub struct Toast {
    pub id: u32,
    pub app: String,
    pub summary: String,
    pub body: String,
    pub icon: String,
    pub actions: Vec<(String, String)>,
    pub urgency: u8,
    pub at: Instant,
    pub timeout: Duration,
    pub hovered: bool,
}

impl Toast {
    pub fn expired(&self, now: Instant) -> bool {
        !self.hovered
            && self.timeout > Duration::ZERO
            && now.duration_since(self.at) >= self.timeout
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PowerAction {
    Shutdown,
    Reboot,
    Suspend,
}

/// A control-center page that sits above the root.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DashPage {
    Wifi,
    Bluetooth,
    Sound,
    Energy,
    Vpn,
}

impl DashPage {
    pub fn title(self) -> &'static str {
        match self {
            DashPage::Wifi => "Wi-Fi",
            DashPage::Bluetooth => "Bluetooth",
            DashPage::Sound => "Sound",
            DashPage::Energy => "Energy",
            DashPage::Vpn => "VPN",
        }
    }
}

/// The sidebar's page stack. The root is the bottom and is always there;
/// `page` is the one pushed above it. `leaving` is a page on its way back:
/// the stack is at the root the moment it is popped, and the page only stays
/// listed while its slide runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct PageStack {
    pub page: Option<DashPage>,
    pub leaving: Option<DashPage>,
}

impl PageStack {
    /// Push `page`. A push during a slide simply makes it the page shown.
    pub fn push(&mut self, page: DashPage) {
        self.page = Some(page);
        self.leaving = None;
    }

    /// Pop the page, if one is up. Returns whether there was one.
    pub fn pop(&mut self) -> bool {
        self.leaving = self.page.take();
        self.leaving.is_some()
    }

    /// The page drawn at the second level, if any (the one up, or one
    /// sliding out).
    pub fn upper(&self) -> Option<DashPage> {
        self.page.or(self.leaving)
    }

    /// The slide has come to rest on the root: the leaving page is gone.
    pub fn settled(&mut self) {
        if self.page.is_none() {
            self.leaving = None;
        }
    }

    /// Where a level sits while the slide is at `t` (0 root, 1 page): the
    /// fraction of the sidebar width it is shifted right by.
    pub fn offset(level: u32, t: f32) -> f32 {
        level as f32 - t.clamp(0.0, 1.0)
    }
}

impl PowerAction {
    pub fn label(self) -> &'static str {
        match self {
            PowerAction::Shutdown => "shutdown",
            PowerAction::Reboot => "reboot",
            PowerAction::Suspend => "suspend",
        }
    }
    pub fn command(self) -> &'static str {
        match self {
            PowerAction::Shutdown => "poweroff",
            PowerAction::Reboot => "reboot",
            PowerAction::Suspend => "suspend",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Panel {
    Calendar,
    Network,
    Sound,
    Windows,
    Launcher,
    Wallpaper,
    Workspaces,
    Dashboard,
    /// The full-screen monitor arrangement canvas.
    Arrange,
}

impl Panel {
    pub fn key(self) -> &'static str {
        match self {
            Panel::Calendar => "calendar",
            Panel::Network => "network",
            Panel::Sound => "sound",
            Panel::Windows => "windows",
            Panel::Launcher => "launcher",
            Panel::Wallpaper => "wallpaper",
            Panel::Workspaces => "workspaces",
            Panel::Dashboard => "dashboard",
            Panel::Arrange => "arrange",
        }
    }

    pub fn from_key(s: &str) -> Option<Panel> {
        Some(match s {
            "calendar" => Panel::Calendar,
            "network" => Panel::Network,
            "sound" => Panel::Sound,
            "windows" | "windowsmenu" => Panel::Windows,
            "launcher" => Panel::Launcher,
            "wallpaper" | "wallpapers" => Panel::Wallpaper,
            "workspaces" | "workspace" => Panel::Workspaces,
            "dashboard" | "control" | "controlcenter" => Panel::Dashboard,
            "arrange" | "arrangement" => Panel::Arrange,
            _ => return None,
        })
    }
}

/// One window card inside a workspace tile of the overview.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct WsWindow {
    pub address: String,
    /// Window class (used for the app icon), falling back to the title.
    pub class: String,
    pub title: String,
    /// Client rect relative to its workspace monitor's layout origin, in
    /// logical pixels (what the tile scales from the monitor size).
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    pub floating: bool,
    /// This is the compositor's focused window (`CompState::active`).
    pub focused: bool,
    /// Latest capture preview; `None` until the first frame (a plain themed
    /// rect is drawn in its place).
    pub preview: Option<IconPx>,
}

/// A normal non-empty workspace shown as one tile of the overview. Rebuilt
/// while the panel is open when the compositor state changes, so the tiles
/// follow workspace moves, focus and window layout live.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct WsTile {
    pub id: i32,
    /// The workspace name: "1" for a numbered workspace, its name for a named
    /// one (named workspaces have no id in Hyprland's JSON).
    pub name: String,
    /// The selector the Lua move/focus dispatchers take.
    pub selector: String,
    /// The monitor the workspace belongs to (the one showing it when active).
    pub monitor: String,
    /// Logical size of that monitor, the size the window rects are scaled from.
    pub mon_w: u32,
    pub mon_h: u32,
    /// Mapped windows on the workspace, focused last so it draws on top.
    pub windows: Vec<WsWindow>,
    /// The count Hyprland reports, so hidden windows are still counted.
    pub count: usize,
    /// The monitor showing this workspace right now, if any (it is active).
    pub on: Option<String>,
    /// This workspace is the one shown on the monitor the panel was opened on.
    pub current: bool,
    /// Its picture is a copy taken before the overview was shown and is not
    /// live (the overview would otherwise show itself).
    pub still: bool,
}

impl WsTile {
    /// What the tile shows as its heading: the number, or the name when the
    /// workspace has no number.
    pub fn label(&self) -> String {
        if self.id > 0 {
            self.id.to_string()
        } else {
            self.name.clone()
        }
    }
}

pub struct Model {
    pub clock: String,
    pub date: String,
    pub clock_seconds: bool,
    pub comp: crate::services::compositor::CompState,
    pub net: NetState,
    pub bt: BtState,
    pub audio: AudioState,
    pub brightness: crate::services::brightness::BrightnessState,
    pub dashboard: DashboardState,
    pub toasts: Vec<Toast>,
    pub apps: Vec<DesktopApp>,
    pub launcher_query: String,
    pub launcher_sel: usize,
    pub launcher_view: LauncherView,
    pub launcher_results: Vec<LauncherItem>,
    pub launcher_sections: Vec<LauncherSection>,
    /// The selected item's action chip that has the keyboard, if any.
    pub launcher_action: Option<usize>,
    pub launcher_files: Vec<String>,
    /// Wallpaper picker: the folder listing and the selected index.
    pub wallpapers: Vec<PathBuf>,
    pub wall_sel: usize,
    /// Group keys shown in the window/actions menu (one for an app menu, all
    /// for the overflow menu).
    pub win_groups: Vec<String>,
    /// Workspace overview: the live tiles, the selected one and the monitor
    /// it was opened on (where the choice is moved to).
    pub ws_tiles: Vec<WsTile>,
    pub ws_sel: usize,
    pub ws_monitor: String,
    pub panel: Option<Panel>,
    pub panel_open: bool,
    pub panel_out: usize,
    pub panel_anchor: Option<(f32, f32, f32)>, // center x, width, y (bar-local)
    pub cal_year: i32,
    pub cal_month: u32,
    pub net_sel: Option<usize>,
    pub net_pass: String,
    /// Footer confirmation (shutdown/reboot/suspend): the launcher's and the
    /// control center's power button.
    pub power_confirm: Option<PowerAction>,
}

impl Model {
    pub fn new() -> Self {
        let (y, m, _) = today_ymd();
        Self {
            clock: String::new(),
            date: String::new(),
            clock_seconds: false,
            comp: Default::default(),
            net: NetState::default(),
            bt: BtState::default(),
            audio: AudioState::default(),
            brightness: Default::default(),
            dashboard: DashboardState {
                history: crate::history::load(),
                default_name: account_name(),
                hostname: short_hostname(),
                ..Default::default()
            },
            toasts: Vec::new(),
            apps: Vec::new(),
            launcher_query: String::new(),
            launcher_sel: 0,
            launcher_view: LauncherView::default(),
            launcher_results: Vec::new(),
            launcher_sections: Vec::new(),
            launcher_action: None,
            launcher_files: Vec::new(),
            wallpapers: Vec::new(),
            wall_sel: 0,
            win_groups: Vec::new(),
            ws_tiles: Vec::new(),
            ws_sel: 0,
            ws_monitor: String::new(),
            panel: None,
            panel_open: false,
            panel_out: 0,
            panel_anchor: None,
            cal_year: y,
            cal_month: m,
            net_sel: None,
            net_pass: String::new(),
            power_confirm: None,
        }
    }

    /// Running windows grouped by app, sorted by display name. This is the
    /// taskbar model and the window menu's source.
    pub fn task_groups(&self) -> Vec<TaskGroup> {
        let mut out: Vec<TaskGroup> = Vec::new();
        for (i, c) in self.comp.clients.iter().enumerate() {
            if !c.mapped || c.hidden {
                continue;
            }
            // The settings toplevel belongs to the shell itself, not the
            // running-apps taskbar.
            if c.class == "pilo-settings" {
                continue;
            }
            let key = if c.class.is_empty() {
                "unknown".to_string()
            } else {
                c.class.clone()
            };
            match out.iter_mut().find(|g| g.key == key) {
                Some(g) => g.windows.push(i),
                None => out.push(TaskGroup {
                    key: key.clone(),
                    name: key,
                    windows: vec![i],
                    app: None,
                }),
            }
        }
        for g in &mut out {
            if let Some(ai) = self.app_for_class(&g.key) {
                g.app = Some(ai);
                if let Some(a) = self.apps.get(ai) {
                    if !a.name.is_empty() {
                        g.name = a.name.clone();
                    }
                }
            }
        }
        out.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
        out
    }

    /// Find the Desktop Entry that belongs to a window class, using the same
    /// heuristics as the QML bar: id, name, reverse-DNS suffix, then contains.
    pub fn app_for_class(&self, class: &str) -> Option<usize> {
        let needle = class.trim().trim_end_matches(".desktop").to_lowercase();
        if needle.is_empty() {
            return None;
        }
        let id_of = |a: &DesktopApp| a.id.trim_end_matches(".desktop").to_lowercase();
        if let Some(i) = self.apps.iter().position(|a| id_of(a) == needle) {
            return Some(i);
        }
        if let Some(i) = self
            .apps
            .iter()
            .position(|a| a.name.to_lowercase() == needle)
        {
            return Some(i);
        }
        if let Some(i) = self.apps.iter().position(|a| {
            id_of(a).ends_with(&format!(".{needle}")) || needle.ends_with(&format!(".{}", id_of(a)))
        }) {
            return Some(i);
        }
        // Last resort: a distinctive substring in either direction.
        self.apps.iter().position(|a| {
            let name = a.name.to_lowercase();
            let id = id_of(a);
            (name.len() >= 3 && needle.contains(&name)) || (id.len() >= 3 && needle.contains(&id))
        })
    }

    /// The most recently used window of each running app, by index in
    /// `apps`: what the taskbar groups under it.
    pub fn app_windows(&self) -> std::collections::HashMap<usize, String> {
        let mut used: std::collections::HashMap<usize, (i32, &str)> = Default::default();
        for g in self.task_groups() {
            let Some(app) = g.app else { continue };
            for c in g.windows.iter().filter_map(|&i| self.comp.clients.get(i)) {
                let best = used.entry(app).or_insert((c.focus_history, &c.address));
                if c.focus_history < best.0 {
                    *best = (c.focus_history, &c.address);
                }
            }
        }
        used.into_iter()
            .map(|(app, (_, address))| (app, address.to_string()))
            .collect()
    }

    pub fn active_client(&self) -> Option<&crate::services::compositor::Client> {
        let addr = self.comp.active.as_deref()?;
        self.comp.clients.iter().find(|c| c.address == addr)
    }
}

/// Local (year, month 0-based, day) from libc, no date crate.
pub fn today_ymd() -> (i32, u32, u32) {
    unsafe {
        let t: libc::time_t = libc::time(std::ptr::null_mut());
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&t, &mut tm);
        (
            tm.tm_year + 1900,
            tm.tm_mon.max(0) as u32,
            tm.tm_mday.max(1) as u32,
        )
    }
}

/// The account's real name (the password entry's first field of the comment),
/// else the user name, else `$USER`.
pub fn account_name() -> String {
    unsafe {
        let mut pwd: libc::passwd = std::mem::zeroed();
        let mut buf = vec![0u8; 4096];
        let mut out: *mut libc::passwd = std::ptr::null_mut();
        let rc = libc::getpwuid_r(
            libc::getuid(),
            &mut pwd,
            buf.as_mut_ptr() as *mut libc::c_char,
            buf.len(),
            &mut out,
        );
        if rc == 0 && !out.is_null() {
            let gecos = std::ffi::CStr::from_ptr(pwd.pw_gecos).to_string_lossy();
            let real = gecos.split(',').next().unwrap_or_default().trim();
            if !real.is_empty() {
                return real.to_string();
            }
            let user = std::ffi::CStr::from_ptr(pwd.pw_name).to_string_lossy();
            if !user.is_empty() {
                return user.to_string();
            }
        }
    }
    std::env::var("USER").unwrap_or_default()
}

/// The computer's short hostname (up to the first dot).
pub fn short_hostname() -> String {
    let mut buf = [0u8; 256];
    let host = unsafe {
        if libc::gethostname(buf.as_mut_ptr() as *mut libc::c_char, buf.len() - 1) == 0 {
            std::ffi::CStr::from_ptr(buf.as_ptr() as *const libc::c_char).to_string_lossy()
        } else {
            std::env::var("HOSTNAME").unwrap_or_default().into()
        }
    };
    host.split('.').next().unwrap_or_default().to_string()
}

/// "HH:MM" or "HH:MM:SS" from the same clock the bar shows.
pub fn clock_string(seconds: bool, h24: bool) -> String {
    unsafe {
        let t: libc::time_t = libc::time(std::ptr::null_mut());
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&t, &mut tm);
        let (h, suffix) = if h24 {
            (tm.tm_hour.max(0), "")
        } else {
            let h = tm.tm_hour.max(0) % 12;
            (
                if h == 0 { 12 } else { h },
                if tm.tm_hour >= 12 { " PM" } else { " AM" },
            )
        };
        if seconds {
            format!(
                "{:02}:{:02}:{:02}{suffix}",
                h,
                tm.tm_min.max(0),
                tm.tm_sec.max(0)
            )
        } else {
            format!("{:02}:{:02}{suffix}", h, tm.tm_min.max(0))
        }
    }
}

/// "THU · NOV 27" (or a shorter weekday when configured).
pub fn date_string(short_day: bool) -> String {
    const WD: [&str; 7] = ["SUN", "MON", "TUE", "WED", "THU", "FRI", "SAT"];
    const MO: [&str; 12] = [
        "JAN", "FEB", "MAR", "APR", "MAY", "JUN", "JUL", "AUG", "SEP", "OCT", "NOV", "DEC",
    ];
    unsafe {
        let t: libc::time_t = libc::time(std::ptr::null_mut());
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&t, &mut tm);
        let wd = WD[tm.tm_wday.clamp(0, 6) as usize];
        let mo = MO[tm.tm_mon.clamp(0, 11) as usize];
        if short_day {
            format!("{wd} {mo} {}", tm.tm_mday)
        } else {
            format!("{wd} · {mo} {}", tm.tm_mday)
        }
    }
}

/// Day of week, 0 = Sunday, for a Gregorian date.
pub fn weekday(y: i32, m: u32, d: u32) -> u32 {
    // Sakamoto's algorithm.
    const T: [i32; 12] = [0, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4];
    let y = if m < 3 { y - 1 } else { y };
    let m = m as i32;
    ((y + y / 4 - y / 100 + y / 400 + T[(m - 1) as usize] + d as i32) % 7) as u32
}

pub fn days_in_month(y: i32, m: u32) -> u32 {
    match m {
        0 | 2 | 4 | 6 | 7 | 9 | 11 => 31,
        3 | 5 | 8 | 10 => 30,
        1 if (y % 4 == 0 && y % 100 != 0) || y % 400 == 0 => 29,
        1 => 28,
        _ => 30,
    }
}

/// "Sun" or "Sunday".
pub fn weekday_string(short: bool) -> String {
    const LONG: [&str; 7] = [
        "Sunday",
        "Monday",
        "Tuesday",
        "Wednesday",
        "Thursday",
        "Friday",
        "Saturday",
    ];
    const SHORT: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
    let (y, m, d) = today_ymd();
    let wd = weekday(y, m + 1, d) as usize;
    if short {
        SHORT[wd].to_string()
    } else {
        LONG[wd].to_string()
    }
}

/// "2026-11-29".
pub fn date_iso() -> String {
    let (y, m, d) = today_ymd();
    format!("{y:04}-{:02}-{d:02}", m + 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_connect_task_moves_idle_running_failed_then_idle() {
        let idle = TaskState::default();
        assert_eq!(idle.phase, TaskPhase::Idle);
        assert!(!idle.running_for("home"));

        let running = TaskState::start("home");
        assert_eq!(running.phase, TaskPhase::Running);
        assert!(running.running_for("home"));
        assert!(!running.running_for("other"));

        let failed = TaskState::fail("home", "wrong password");
        assert_eq!(failed.phase, TaskPhase::Failed);
        assert_eq!(failed.target, "home");
        assert_eq!(failed.error, "wrong password");
        assert!(!failed.running_for("home"));

        // A new attempt clears the old error.
        let retry = TaskState::start("home");
        assert_eq!(retry.phase, TaskPhase::Running);
        assert!(retry.error.is_empty());

        // Success is represented by the live connected state.
        assert_eq!(TaskState::succeed(), TaskState::default());
    }

    #[test]
    fn dashboard_tab_order_puts_tiles_before_sliders_and_wraps() {
        use crate::services::quick::QuickKind;
        let order = dash_focus_order([true, false, true]);
        let mut want: Vec<DashFocus> = QuickKind::ALL
            .iter()
            .map(|k| DashFocus::Tile(*k))
            .collect();
        want.push(DashFocus::Slider(0));
        want.push(DashFocus::Slider(2));
        assert_eq!(order, want);

        let mut cur = None;
        for step in 0..8 {
            cur = dash_focus_next(&order, cur, true);
            assert_eq!(cur, Some(order[step]), "forward step {step}");
        }
        assert_eq!(dash_focus_next(&order, cur, true), None, "leaves after the last pill");
        let mut back = dash_focus_next(&order, None, false);
        assert_eq!(back, Some(DashFocus::Slider(2)), "BackTab from none starts at the last pill");
        back = dash_focus_next(&order, back, false);
        assert_eq!(back, Some(DashFocus::Slider(0)));
        for _ in 0..6 {
            back = dash_focus_next(&order, back, false);
        }
        assert_eq!(
            back,
            Some(DashFocus::Tile(QuickKind::Airplane)),
            "the tiles are the first stops after the rows"
        );
        assert_eq!(dash_focus_next(&order, back, false), None);

        // No sliders available: the tiles are the whole order.
        let only_tiles = dash_focus_order([false, false, false]);
        assert_eq!(only_tiles.len(), 6);
        assert_eq!(
            dash_focus_next(&only_tiles, Some(DashFocus::Tile(QuickKind::Shot)), true),
            None
        );
    }

    #[test]
    fn the_dashboard_panel_round_trips_its_ipc_names() {
        assert_eq!(Panel::from_key("dashboard"), Some(Panel::Dashboard));
        assert_eq!(Panel::from_key("control"), Some(Panel::Dashboard));
        assert_eq!(Panel::Dashboard.key(), "dashboard");
        // The old popups stay reachable for IPC even though the bar icons
        // now open the dashboard.
        assert_eq!(Panel::from_key("network"), Some(Panel::Network));
        assert_eq!(Panel::from_key("sound"), Some(Panel::Sound));
        assert_eq!(Panel::from_key("nonsense"), None);
    }
}

#[cfg(test)]
mod app_window_tests {
    use super::*;
    use crate::services::compositor::Client;

    #[test]
    fn a_running_app_is_its_most_recently_used_window() {
        let client = |address: &str, class: &str, focus_history| Client {
            address: address.into(),
            class: class.into(),
            mapped: true,
            focus_history,
            ..Client::default()
        };
        let mut model = Model::new();
        model.apps = ["term", "editor"]
            .map(|n| DesktopApp {
                id: format!("{n}.desktop"),
                name: n.into(),
                exec: "true".into(),
                icon: String::new(),
                comment: String::new(),
                generic_name: String::new(),
                keywords: String::new(),
                terminal: false,
                flatpak: None,
                actions: Vec::new(),
            })
            .into();
        model.comp.clients = vec![
            client("0x1", "term", 4),
            client("0x2", "term", 1),
            client("0x3", "other", 0),
        ];
        let windows = model.app_windows();
        assert_eq!(windows.get(&0).map(String::as_str), Some("0x2"));
        assert_eq!(windows.len(), 1);
    }
}
