//! Defaults for every tunable: palette, sizes, timings, bar layout.
//!
//! The live values come from `settings.json` (edited by the native settings
//! window); `CONFIG`/`THEME`/`LAYOUT_*` below are what a fresh install starts
//! with and what "Reset defaults" restores. Sizes and durations are still
//! compile-time.

pub type Rgba = [u8; 4];

/// Parse `0xRRGGBB` at compile time.
pub const fn rgb(hex: u32) -> Rgba {
    [
        ((hex >> 16) & 0xff) as u8,
        ((hex >> 8) & 0xff) as u8,
        (hex & 0xff) as u8,
        255,
    ]
}

/// Straight-alpha RGBA from a token plus an alpha multiplier.
pub fn alpha(c: Rgba, a: f32) -> Rgba {
    [c[0], c[1], c[2], (a.clamp(0.0, 1.0) * 255.0).round() as u8]
}

/// HSV (hue 0..1, saturation/value 0..1) to straight RGBA.
pub fn hsv(h: f32, s: f32, v: f32) -> Rgba {
    let h = h.rem_euclid(1.0) * 6.0;
    let i = h.floor() as i32;
    let f = h - i as f32;
    let p = v * (1.0 - s);
    let q = v * (1.0 - s * f);
    let t = v * (1.0 - s * (1.0 - f));
    let (r, g, b) = match i % 6 {
        0 => (v, t, p),
        1 => (q, v, p),
        2 => (p, v, t),
        3 => (p, q, v),
        4 => (t, p, v),
        _ => (v, p, q),
    };
    [(r * 255.0) as u8, (g * 255.0) as u8, (b * 255.0) as u8, 255]
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Scheme {
    pub id: &'static str,
    pub name: &'static str,
    /// True for a dark palette, false for a light one.
    pub dark: bool,
    /// The id of this family's counterpart in the other polarity ("" when
    /// the theme has no paired opposite; the default pair is then used).
    pub pair: &'static str,
    pub bg: Rgba,
    pub fg: Rgba,
    pub line: Rgba,
    pub muted: Rgba,
    pub teal: Rgba,
    pub steel: Rgba,
    pub error: Rgba,
    pub warning: Rgba,
    pub plus: Rgba,
}

pub const VAGUE: Scheme = Scheme {
    id: "vague",
    name: "Vague",
    dark: true,
    pair: "vague-light",
    bg: rgb(0x141415),
    fg: rgb(0xcdcdcd),
    line: rgb(0x252530),
    muted: rgb(0x8787a0),
    teal: rgb(0xb4d4cf),
    steel: rgb(0x6e94b2),
    error: rgb(0xd8647e),
    warning: rgb(0xf3be7c),
    plus: rgb(0x7fa563),
};

/// Vague's light counterpart: the default light theme the dark-theme toggle
/// switches to when the current theme has no paired light scheme.
pub const VAGUE_LIGHT: Scheme = Scheme {
    id: "vague-light",
    name: "Vague Light",
    dark: false,
    pair: "vague",
    bg: rgb(0xf2f1ee),
    fg: rgb(0x232329),
    line: rgb(0xd6d5d8),
    muted: rgb(0x66667a),
    teal: rgb(0x1f5c57),
    steel: rgb(0x3f6785),
    error: rgb(0xb03a55),
    warning: rgb(0x96601a),
    plus: rgb(0x4d7a32),
};

pub const GRUVBOX: Scheme = Scheme {
    id: "gruvbox",
    name: "Gruvbox",
    dark: true,
    pair: "",
    bg: rgb(0x282828),
    fg: rgb(0xebdbb2),
    line: rgb(0x3c3836),
    muted: rgb(0xa4988b),
    teal: rgb(0xfabd2f),
    steel: rgb(0x83a598),
    error: rgb(0xfb4934),
    warning: rgb(0xfe8019),
    plus: rgb(0xb8bb26),
};

pub const FROST: Scheme = Scheme {
    id: "frost",
    name: "Frost",
    dark: true,
    pair: "",
    bg: rgb(0x0f1418),
    fg: rgb(0xe6eef4),
    line: rgb(0x1e2830),
    muted: rgb(0x83919c),
    teal: rgb(0x7ab8e0),
    steel: rgb(0x5f8bb0),
    error: rgb(0xd8647e),
    warning: rgb(0xf3be7c),
    plus: rgb(0x7fa563),
};

pub const EVERFOREST: Scheme = Scheme {
    id: "everforest",
    name: "Everforest",
    dark: true,
    pair: "",
    bg: rgb(0x2d353b),
    fg: rgb(0xd3c6aa),
    line: rgb(0x343f44),
    muted: rgb(0xa0aaa3),
    teal: rgb(0xa7c080),
    steel: rgb(0x7fbbb3),
    error: rgb(0xe67e80),
    warning: rgb(0xdbbc7f),
    plus: rgb(0x83c092),
};

pub const ROSE_PINE: Scheme = Scheme {
    id: "rose-pine",
    name: "Rosé Pine",
    dark: true,
    pair: "",
    bg: rgb(0x191724),
    fg: rgb(0xe0def4),
    line: rgb(0x26233a),
    muted: rgb(0x8c89a1),
    teal: rgb(0xc4a7e7),
    steel: rgb(0x31748f),
    error: rgb(0xeb6f92),
    warning: rgb(0xf6c177),
    plus: rgb(0x9ccfd8),
};

pub const CATPPUCCIN: Scheme = Scheme {
    id: "catppuccin",
    name: "Catppuccin",
    dark: true,
    pair: "",
    bg: rgb(0x1e1e2e),
    fg: rgb(0xcdd6f4),
    line: rgb(0x313244),
    muted: rgb(0x8c91a6),
    teal: rgb(0x89b4fa),
    steel: rgb(0xcba6f7),
    error: rgb(0xf38ba8),
    warning: rgb(0xf9e2af),
    plus: rgb(0xa6e3a1),
};

pub const DRACULA: Scheme = Scheme {
    id: "dracula",
    name: "Dracula",
    dark: true,
    pair: "",
    bg: rgb(0x282a36),
    fg: rgb(0xf8f8f2),
    line: rgb(0x44475a),
    muted: rgb(0x909cbf),
    teal: rgb(0xbd93f9),
    steel: rgb(0x8be9fd),
    error: rgb(0xff5555),
    warning: rgb(0xf1fa8c),
    plus: rgb(0x50fa7b),
};

pub const MATERIAL: Scheme = Scheme {
    id: "material",
    name: "Material",
    dark: true,
    pair: "",
    bg: rgb(0x263238),
    fg: rgb(0xeeffff),
    line: rgb(0x314549),
    muted: rgb(0x8fa7b2),
    teal: rgb(0x82aaff),
    steel: rgb(0xc792ea),
    error: rgb(0xf07178),
    warning: rgb(0xffcb6b),
    plus: rgb(0xc3e88d),
};

pub const NORD: Scheme = Scheme {
    id: "nord",
    name: "Nord",
    dark: true,
    pair: "",
    bg: rgb(0x2e3440),
    fg: rgb(0xd8dee9),
    line: rgb(0x3b4252),
    muted: rgb(0x9fa8ba),
    teal: rgb(0x88c0d0),
    steel: rgb(0x81a1c1),
    error: rgb(0xbf616a),
    warning: rgb(0xebcb8b),
    plus: rgb(0xa3be8c),
};

pub const THEMES: [Scheme; 10] = [
    VAGUE,
    VAGUE_LIGHT,
    GRUVBOX,
    FROST,
    EVERFOREST,
    ROSE_PINE,
    CATPPUCCIN,
    DRACULA,
    MATERIAL,
    NORD,
];

/// The default dark scheme id (a fresh install / reset).
pub const THEME: &str = "vague";
/// The default light scheme id: the dark-theme toggle's fallback when the
/// current dark theme has no paired light scheme.
pub const THEME_LIGHT: &str = "vague-light";

pub fn scheme_for(id: &str) -> &'static Scheme {
    THEMES.iter().find(|s| s.id == id).unwrap_or(&VAGUE)
}

pub fn scheme() -> &'static Scheme {
    scheme_for(crate::settings::theme().as_str())
}

// ---------------------------------------------------------------- shape --

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Chrome {
    Flush,
    Centered,
    Islands,
}

impl Chrome {
    pub fn key(self) -> &'static str {
        match self {
            Chrome::Flush => "flush",
            Chrome::Centered => "centered",
            Chrome::Islands => "islands",
        }
    }
    pub fn from_key(s: &str) -> Self {
        match s {
            "centered" => Chrome::Centered,
            "islands" => Chrome::Islands,
            _ => Chrome::Flush,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShapeKind {
    Rounded,
    SCurve,
    Bevel,
}

impl ShapeKind {
    pub fn key(self) -> &'static str {
        match self {
            ShapeKind::Rounded => "rounded",
            ShapeKind::SCurve => "s-curve",
            ShapeKind::Bevel => "bevel",
        }
    }
    pub fn from_key(s: &str) -> Self {
        match s {
            "rounded" => ShapeKind::Rounded,
            "s-curve" => ShapeKind::SCurve,
            _ => ShapeKind::Bevel,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edge {
    Top,
    Bottom,
}

impl Edge {
    pub fn key(self) -> &'static str {
        match self {
            Edge::Top => "top",
            Edge::Bottom => "bottom",
        }
    }
    pub fn from_key(s: &str) -> Self {
        if s == "bottom" {
            Edge::Bottom
        } else {
            Edge::Top
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClockShow {
    Time,
    DateTime,
    DayTime,
    DayDateTime,
}

impl ClockShow {
    pub fn key(self) -> &'static str {
        match self {
            ClockShow::Time => "time",
            ClockShow::DateTime => "datetime",
            ClockShow::DayTime => "daytime",
            ClockShow::DayDateTime => "daydatetime",
        }
    }
    pub fn from_key(s: &str) -> Self {
        match s {
            "datetime" => ClockShow::DateTime,
            "daytime" => ClockShow::DayTime,
            "daydatetime" => ClockShow::DayDateTime,
            _ => ClockShow::Time,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Motion {
    Lively,
    Subtle,
    Off,
}

impl Motion {
    pub fn key(self) -> &'static str {
        match self {
            Motion::Lively => "lively",
            Motion::Subtle => "subtle",
            Motion::Off => "off",
        }
    }
    pub fn from_key(s: &str) -> Self {
        match s {
            "subtle" => Motion::Subtle,
            "off" => Motion::Off,
            _ => Motion::Lively,
        }
    }
}

/// Default look and behavior; live values are in `settings.json`.
pub struct Config {
    pub chrome: Chrome,
    pub shape: ShapeKind,
    pub edge: Edge,
    pub opacity: f32,
    pub rounding: f32,
    pub attach_edges: bool,
    pub auto_hide: bool,
    pub auto_hide_delay_ms: u64,
    pub over_windows: bool,
    pub motion: Motion,
    /// Workspace mode: all 1..10, or only occupied ones.
    pub occupied_workspaces: bool,
    pub week_starts_monday: bool,
    pub week_numbers: bool,
    /// Swedish public holidays in the grid and footer.
    pub calendar_holidays: bool,
    pub holiday_footer: bool,
    pub clock_24h: bool,
    pub clock_show: ClockShow,
    pub clock_short_day: bool,
    pub launcher_centered: bool,
}

pub const CONFIG: Config = Config {
    chrome: Chrome::Flush,
    shape: ShapeKind::Bevel,
    edge: Edge::Top,
    opacity: 0.9,
    rounding: 15.0,
    attach_edges: true,
    auto_hide: false,
    auto_hide_delay_ms: 300,
    over_windows: false,
    motion: Motion::Lively,
    occupied_workspaces: false,
    week_starts_monday: true,
    week_numbers: true,
    calendar_holidays: true,
    holiday_footer: true,
    clock_24h: true,
    clock_show: ClockShow::DayTime,
    clock_short_day: true,
    launcher_centered: true,
};

pub fn motion_scale() -> f32 {
    match crate::settings::motion() {
        Motion::Lively => 1.0,
        Motion::Subtle => 0.6,
        Motion::Off => 0.0,
    }
}

pub fn motion_on() -> bool {
    motion_scale() > 0.01
}

// ---------------------------------------------------------------- sizes --

pub const BAR_H: u32 = 32;
pub const BAR_MARGIN: u32 = 8;
pub const PANEL_RADIUS: f32 = 8.0;
pub const PANEL_W: u32 = 340;
/// The control dashboard's width in layout pixels.
pub const DASH_W: u32 = 404;
/// The settings sidebar is wider than the control dashboard.
pub const SETTINGS_W: u32 = 480;
/// A floating sidebar card keeps this gap from the screen edge and from the
/// bar, so none of its edges is ever cut.
pub const SIDEBAR_GAP: u32 = 8;

/// The type scale, in device pixels at 1x. Six steps about 8-12% apart:
/// badges and units (micro), secondary labels (caption), list subtitles
/// (small), body copy and the bar clock (size), page headers (head) and
/// titles (title). Every text size comes from here.
pub const FONT_MICRO: f32 = 12.0;
pub const FONT_CAPTION: f32 = 13.0;
pub const FONT_SMALL: f32 = 14.0;
pub const FONT_SIZE: f32 = 15.5;
pub const FONT_HEAD: f32 = 16.5;
pub const FONT_TITLE: f32 = 18.0;
/// The display numeral on the Identify overlay, above the body scale.
pub const FONT_HERO: f32 = 64.0;
pub const ICON_SIZE: f32 = 17.0;

pub const DUR_FAST: f32 = 0.16;
pub const DUR_MED: f32 = 0.20;
pub const DUR_GLIDE: f32 = 0.28;
pub const DUR_SLOW: f32 = 0.34;
pub const DUR_CHROME: f32 = 0.38;
pub const DUR_SLIDE: f32 = 0.26;
pub const DUR_REVEAL: f32 = 0.36;

// --------------------------------------------------------------- layout --

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Widget {
    Launcher,
    Taskbar,
    Workspaces,
    Clock,
    Network,
    Sound,
    Settings,
    Spacer,
}

impl Widget {
    pub const ALL: &'static [Widget] = &[
        Widget::Launcher,
        Widget::Taskbar,
        Widget::Workspaces,
        Widget::Clock,
        Widget::Network,
        Widget::Sound,
        Widget::Settings,
        Widget::Spacer,
    ];
    pub fn key(self) -> &'static str {
        match self {
            Widget::Launcher => "launcher",
            Widget::Taskbar => "taskbar",
            Widget::Workspaces => "workspaces",
            Widget::Clock => "clock",
            Widget::Network => "network",
            Widget::Sound => "sound",
            Widget::Settings => "settings",
            Widget::Spacer => "spacer",
        }
    }
    pub fn from_key(s: &str) -> Option<Widget> {
        Some(match s {
            "launcher" => Widget::Launcher,
            "taskbar" => Widget::Taskbar,
            "workspaces" => Widget::Workspaces,
            "clock" => Widget::Clock,
            "network" => Widget::Network,
            "sound" => Widget::Sound,
            "settings" => Widget::Settings,
            "spacer" => Widget::Spacer,
            _ => return None,
        })
    }
    pub fn label(self) -> &'static str {
        match self {
            Widget::Launcher => "Launcher",
            Widget::Taskbar => "Running apps",
            Widget::Workspaces => "Workspaces",
            Widget::Clock => "Clock",
            Widget::Network => "Network & Bluetooth",
            Widget::Sound => "Sound",
            Widget::Settings => "Settings",
            Widget::Spacer => "Spacer",
        }
    }
}

pub const LAYOUT_LEFT: &[Widget] = &[Widget::Launcher, Widget::Taskbar];
pub const LAYOUT_CENTER: &[Widget] = &[Widget::Workspaces];
pub const LAYOUT_RIGHT: &[Widget] = &[
    Widget::Clock,
    Widget::Network,
    Widget::Sound,
    Widget::Settings,
];

// ---------------------------------------------------------------- fonts --

pub const SANS_FONTS: &[&str] = &[
    "/usr/share/fonts/Adwaita/AdwaitaSans-Regular.ttf",
    "/usr/share/fonts/noto/NotoSans-Regular.ttf",
    "/usr/share/fonts/TTF/DejaVuSans.ttf",
];

/// Wallpaper collection folders, relative to `$HOME` (searched recursively);
/// the first one with images is the default.
pub const WALLPAPER_DIRS: &[&str] = &["Pictures/Wallpapers", "Pictures"];
/// Default auto-rotation interval.
pub const WALLPAPER_MINUTES: u32 = 5;

/// The empty named workspace the wallpaper picker puts the invoking monitor
/// on while it is open (`app::picker_screen`): a named workspace has no
/// number, nothing can be on it, and Hyprland destroys it as soon as the
/// picker gives the monitor back. This is only the prefix: each takeover
/// appends its process id (`pilo-picker-<pid>`), so no user workspace is ever
/// called it, and a user workspace or special simply called `picker` or
/// `pilo-picker` must never be one pilo moves, hides or clears.
pub const PICKER_WORKSPACE: &str = "pilo-picker";
/// The picker's full-bleed scrim under the card: black at this alpha, so the
/// real wallpaper layer behind reads as a dimmed picture, the card stays the
/// brightest thing on screen, and no desktop detail is legible.
pub const PICKER_SCRIM: f32 = 0.55;

/// Colour emoji fallback (CBDT/sbix bitmaps); absent means emoji draw as
/// nothing, as before.
pub const EMOJI_FONTS: &[&str] = &[
    "/usr/share/fonts/noto/NotoColorEmoji.ttf",
    "/usr/share/fonts/noto-emoji/NotoColorEmoji.ttf",
    "/usr/share/fonts/google-noto-emoji/NotoColorEmoji.ttf",
];

pub const MONO_FONTS: &[&str] = &[
    "/home/pilo/.local/share/fonts/FiraCodeNerdFont-Regular.ttf",
    "/usr/share/fonts/truetype/firacode/FiraCodeNerdFont-Regular.ttf",
    "/usr/share/fonts/TTF/FiraCodeNerdFont-Regular.ttf",
    "/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf",
];

// ---------------------------------------------------------------- glyphs --

pub mod glyph {
    pub const LAUNCHER: &str = "\u{f00a}";
    pub const WIFI: &str = "\u{f1eb}";
    pub const ETHERNET: &str = "\u{f1e6}";
    pub const BLUETOOTH: &str = "\u{f293}";
    pub const VOLUME: &str = "\u{f028}";
    pub const VOLUME_MUTE: &str = "\u{f026}";
    pub const MIC: &str = "\u{f130}";
    pub const SETTINGS: &str = "\u{f013}";
    pub const SEARCH: &str = "\u{f002}";
    pub const CLOSE: &str = "\u{f00d}";
    pub const LEFT: &str = "\u{f053}";
    pub const RIGHT: &str = "\u{f054}";
    pub const CHEVRON_UP: &str = "\u{f077}";
    pub const CHEVRON_DOWN: &str = "\u{f078}";
    pub const PLUS: &str = "\u{f067}";
    pub const MINUS: &str = "\u{f068}";
    pub const REFRESH: &str = "\u{f021}";
    pub const CALENDAR: &str = "\u{f073}";
    pub const LOCK: &str = "\u{f023}";
    /// The control center header's placeholder avatar, rename pencil and
    /// the VPN row's key.
    pub const USER: &str = "\u{f007}";
    pub const PENCIL: &str = "\u{f040}";
    pub const KEY: &str = "\u{f084}";
    pub const BLUETOOTH_OFF: &str = "\u{f00d}";
    pub const NOTIFICATIONS: &str = "\u{f0f3}";
    pub const SHUTDOWN: &str = "\u{f011}";
    pub const REBOOT: &str = "\u{f021}";
    pub const SIGNOUT: &str = "\u{f08b}";
    pub const SUSPEND: &str = "\u{f186}";
    pub const THEME: &str = "\u{f1fc}";
    pub const BOLT: &str = "\u{f0e7}";
    pub const APPS: &str = "\u{f009}";
    pub const CHECK: &str = "\u{f00c}";
    pub const MONITOR: &str = "\u{f108}";
    pub const LAYOUT: &str = "\u{f00a}";
    pub const FILE: &str = "\u{f15b}";
    /// The control center's quick tiles.
    pub const AIRPLANE: &str = "\u{f072}";
    pub const DND: &str = "\u{f1f6}";
    pub const MOON: &str = "\u{f186}";
    pub const AWAKE: &str = "\u{f0f4}";
    pub const NIGHT: &str = "\u{f185}";
    pub const CAMERA: &str = "\u{f030}";
}
