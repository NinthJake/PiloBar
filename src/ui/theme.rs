//! Material 3 tokens: colour roles, shape, type and motion.
//!
//! Pilo keeps each theme's own palette. The roles below only *re-arrange* the
//! colours a [`crate::config::Scheme`] already has — mixes of `bg`, `fg`,
//! `line`, `muted` and the accents — so they never introduce a new palette and
//! a theme change re-derives everything. [`of`] is pure, [`t`] reads the
//! current theme each call (cheap arithmetic, no cache: the theme can change
//! while pilo runs).
//!
//! ## Shape
//!
//! M3 corner sizes, in layout pixels. Mapping for the surfaces that adopt M3:
//! list rows, menu items and chips → [`SHAPE_SM`]–[`SHAPE_MD`]; controls
//! (buttons, icon buttons, cells) → [`SHAPE_FULL`] or [`SHAPE_MD`]; cards and
//! panels → [`SHAPE_LG`]; dialogs → [`SHAPE_XL`]; switches, sliders and pills
//! → [`SHAPE_FULL`]. `config::PANEL_RADIUS` is left alone here; those call
//! sites move over in the later phases.
//!
//! ## Type
//!
//! The M3 roles map onto the existing six sizes — no size is changed, T8 tuned
//! them — and add M3 tracking:
//!
//! | M3 role | const | size |
//! |---|---|---|
//! | label-small | [`TYPE_LABEL_SMALL`] | 12 |
//! | body-small | [`TYPE_BODY_SMALL`] | 13 |
//! | body-medium | [`TYPE_BODY_MEDIUM`] | 14 |
//! | title-medium | [`TYPE_TITLE_MEDIUM`] | 15.5 |
//! | title-large | [`TYPE_TITLE_LARGE`] | 16.5 |
//! | headline-small | [`TYPE_HEADLINE_SMALL`] | 18 |
//! | display-large | [`TYPE_DISPLAY_LARGE`] | 64 |
//!
//! Tracking: labels [`TRACK_LABEL`], body [`TRACK_BODY`], titles
//! [`TRACK_TITLE`] (feed [`crate::ui::scene::TextNode::tracking`]).
//!
//! ## Motion
//!
//! Pilo's animation layer is a critically-damped spring
//! ([`crate::ui::anim::Anim`]), not bezier curves, so the M3 motion roles are
//! spring presets rather than durations: [`MOTION_STANDARD`] for most changes,
//! [`MOTION_EMPHASIZED`] for a large surface arriving (slightly under-damped,
//! the one place a little overshoot is wanted), [`MOTION_FAST`] for state
//! layers and toggles, [`MOTION_SLOW`] for a panel's own glide. [`spring`]
//! builds the `Anim` for a role.

use crate::config::{self, Rgba, Scheme};
use crate::ui::anim::Anim;

// --------------------------------------------------------------- colour --

const BLACK: Rgba = [0, 0, 0, 255];

/// Blend `a` toward `b` by `t` in straight sRGB, per channel (the same blend
/// the existing `alpha` overlays produce).
pub fn mix(a: Rgba, b: Rgba, t: f32) -> Rgba {
    let t = t.clamp(0.0, 1.0);
    let ch = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    [
        ch(a[0], b[0]),
        ch(a[1], b[1]),
        ch(a[2], b[2]),
        ch(a[3], b[3]),
    ]
}

/// WCAG relative luminance of a colour's RGB channels.
pub fn luminance(c: Rgba) -> f32 {
    fn lin(v: u8) -> f32 {
        let v = v as f32 / 255.0;
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    }
    0.2126 * lin(c[0]) + 0.7152 * lin(c[1]) + 0.0722 * lin(c[2])
}

/// WCAG contrast ratio between two colours (1.0 … 21.0).
pub fn contrast(a: Rgba, b: Rgba) -> f32 {
    let (la, lb) = (luminance(a), luminance(b));
    let (hi, lo) = if la >= lb { (la, lb) } else { (lb, la) };
    (hi + 0.05) / (lo + 0.05)
}

/// The theme's text colour for a role fill: whichever of `bg`/`fg` contrasts
/// more with `c`. `bg` is normally the dark one, `fg` the light one.
pub fn on(s: &Scheme, c: Rgba) -> Rgba {
    if contrast(c, s.fg) >= contrast(c, s.bg) {
        s.fg
    } else {
        s.bg
    }
}

/// An M3 state layer: the opacity an interaction layer is drawn at.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layer {
    Hover,
    Focus,
    Pressed,
    Dragged,
}

impl Layer {
    pub const HOVER: f32 = 0.08;
    pub const FOCUS: f32 = 0.10;
    pub const PRESSED: f32 = 0.12;
    pub const DRAGGED: f32 = 0.16;

    pub fn alpha(self) -> f32 {
        match self {
            Layer::Hover => Self::HOVER,
            Layer::Focus => Self::FOCUS,
            Layer::Pressed => Self::PRESSED,
            Layer::Dragged => Self::DRAGGED,
        }
    }
}

/// An M3 state layer composited over `under` (`on` at the layer's opacity).
pub fn state(on: Rgba, layer: Layer, under: Rgba) -> Rgba {
    mix(under, on, layer.alpha())
}

/// An on-container ink: the accent mixed into the text colour at `tint`,
/// nudged further toward `fg` only when the theme's accent would miss WCAG AA
/// body text (4.5:1) on that container — Gruvbox's red is the one that does.
fn on_container(s: &Scheme, accent: Rgba, container: Rgba, tint: f32) -> Rgba {
    let mut t = tint;
    loop {
        let ink = mix(accent, s.fg, t);
        if contrast(ink, container) >= 4.5 || t >= 1.0 {
            return ink;
        }
        t = (t + 0.01).min(1.0);
    }
}

/// Every M3 colour role pilo uses, derived from one theme.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tokens {
    pub surface: Rgba,
    pub surface_container_lowest: Rgba,
    /// M3's plain `surface-container` (the "base" step of the ramp).
    pub surface_container: Rgba,
    pub surface_container_low: Rgba,
    pub surface_container_high: Rgba,
    pub surface_container_highest: Rgba,
    pub surface_bright: Rgba,
    pub surface_dim: Rgba,
    pub on_surface: Rgba,
    pub on_surface_variant: Rgba,
    pub outline: Rgba,
    pub outline_variant: Rgba,

    pub primary: Rgba,
    pub on_primary: Rgba,
    pub primary_container: Rgba,
    pub on_primary_container: Rgba,
    pub secondary: Rgba,
    pub secondary_container: Rgba,
    pub on_secondary_container: Rgba,
    pub tertiary: Rgba,
    pub tertiary_container: Rgba,
    pub on_tertiary_container: Rgba,
    pub error: Rgba,
    pub error_container: Rgba,
    pub on_error_container: Rgba,
    /// M3 has no success role; the theme's green stands in.
    pub success: Rgba,
    pub scrim: Rgba,
    pub shadow: Rgba,
}

impl Tokens {
    /// The ramp's "base" step, M3's plain `surface-container`.
    pub const fn surface_container_base(self) -> Rgba {
        self.surface_container
    }
}

/// Derive the M3 roles from a theme. Pure.
pub fn of(s: &Scheme) -> Tokens {
    let primary_container = mix(s.teal, s.bg, 0.78);
    let secondary_container = mix(s.steel, s.bg, 0.80);
    let tertiary_container = mix(s.warning, s.bg, 0.82);
    let error_container = mix(s.error, s.bg, 0.80);
    Tokens {
        surface: s.bg,
        surface_container_lowest: mix(s.bg, BLACK, 0.10),
        surface_container_low: mix(s.bg, s.fg, 0.03),
        surface_container: mix(s.bg, s.fg, 0.05),
        surface_container_high: mix(s.bg, s.fg, 0.08),
        surface_container_highest: mix(s.bg, s.fg, 0.11),
        surface_bright: mix(s.bg, s.fg, 0.16),
        surface_dim: mix(s.bg, BLACK, 0.18),
        on_surface: s.fg,
        on_surface_variant: s.muted,
        outline: mix(s.line, s.fg, 0.22),
        outline_variant: s.line,

        primary: s.teal,
        on_primary: on(s, s.teal),
        primary_container,
        on_primary_container: on_container(s, s.teal, primary_container, 0.40),
        secondary: s.steel,
        secondary_container,
        on_secondary_container: on_container(s, s.steel, secondary_container, 0.40),
        tertiary: s.warning,
        tertiary_container,
        on_tertiary_container: on_container(s, s.warning, tertiary_container, 0.35),
        error: s.error,
        error_container,
        on_error_container: on_container(s, s.error, error_container, 0.35),
        success: s.plus,
        scrim: config::alpha(BLACK, 0.32),
        shadow: config::alpha(BLACK, 0.30),
    }
}

/// The current theme's tokens (cheap; re-derive whenever the theme changes).
pub fn t() -> Tokens {
    of(config::scheme())
}

// ---------------------------------------------------------------- shape --

pub const SHAPE_NONE: f32 = 0.0;
pub const SHAPE_XS: f32 = 4.0;
pub const SHAPE_SM: f32 = 8.0;
pub const SHAPE_MD: f32 = 12.0;
pub const SHAPE_LG: f32 = 16.0;
pub const SHAPE_XL: f32 = 28.0;
pub const SHAPE_FULL: f32 = 9999.0;

// ----------------------------------------------------------------- type --

pub const TYPE_LABEL_SMALL: f32 = config::FONT_MICRO;
pub const TYPE_BODY_SMALL: f32 = config::FONT_CAPTION;
pub const TYPE_BODY_MEDIUM: f32 = config::FONT_SMALL;
pub const TYPE_TITLE_MEDIUM: f32 = config::FONT_SIZE;
pub const TYPE_TITLE_LARGE: f32 = config::FONT_HEAD;
pub const TYPE_HEADLINE_SMALL: f32 = config::FONT_TITLE;
pub const TYPE_DISPLAY_LARGE: f32 = config::FONT_HERO;

pub const TRACK_LABEL: f32 = 0.5;
pub const TRACK_BODY: f32 = 0.25;
pub const TRACK_TITLE: f32 = 0.0;

// --------------------------------------------------------------- motion --

/// A spring preset: stiffness `k` and damping ratio `zeta`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spring {
    pub k: f32,
    pub zeta: f32,
}

/// Most changes: a panel resizing, a row appearing.
pub const MOTION_STANDARD: Spring = Spring {
    k: 260.0,
    zeta: 1.0,
};
/// A large surface arriving; the only role that overshoots a little.
pub const MOTION_EMPHASIZED: Spring = Spring {
    k: 190.0,
    zeta: 0.92,
};
/// State layers, toggles: small and quick.
pub const MOTION_FAST: Spring = Spring {
    k: 340.0,
    zeta: 1.0,
};
/// A slow glide, e.g. the dashboard's exclusive zone.
pub const MOTION_SLOW: Spring = Spring {
    k: 150.0,
    zeta: 1.0,
};

/// An M3 motion role, expressed as a spring.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Motion {
    Standard,
    Emphasized,
    Fast,
    Slow,
}

impl Motion {
    pub fn preset(self) -> Spring {
        match self {
            Motion::Standard => MOTION_STANDARD,
            Motion::Emphasized => MOTION_EMPHASIZED,
            Motion::Fast => MOTION_FAST,
            Motion::Slow => MOTION_SLOW,
        }
    }
}

/// A zeroed `Anim` for a motion role; retarget it with `.to(…)`.
pub fn spring(role: Motion) -> Anim {
    let s = role.preset();
    Anim::spring(0.0, s.k, s.zeta)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all() -> impl Iterator<Item = Tokens> {
        config::THEMES.iter().map(of)
    }

    #[test]
    fn text_pairs_readable_in_every_theme() {
        for tk in all() {
            assert!(
                contrast(tk.on_surface, tk.surface) >= 4.5,
                "on-surface {:?} on surface {:?} is {}",
                tk.on_surface,
                tk.surface,
                contrast(tk.on_surface, tk.surface)
            );
            assert!(
                contrast(tk.on_surface_variant, tk.surface) >= 4.5,
                "on-surface-variant {:?} on surface {:?} is {}",
                tk.on_surface_variant,
                tk.surface,
                contrast(tk.on_surface_variant, tk.surface)
            );
        }
    }

    #[test]
    fn accent_pairs_readable_in_every_theme() {
        for tk in all() {
            let pairs = [
                ("primary", tk.primary, tk.on_primary, 3.0),
                (
                    "primary-container",
                    tk.primary_container,
                    tk.on_primary_container,
                    4.5,
                ),
                (
                    "secondary-container",
                    tk.secondary_container,
                    tk.on_secondary_container,
                    4.5,
                ),
                (
                    "tertiary-container",
                    tk.tertiary_container,
                    tk.on_tertiary_container,
                    4.5,
                ),
                (
                    "error-container",
                    tk.error_container,
                    tk.on_error_container,
                    4.5,
                ),
            ];
            for (name, bg, fg, want) in pairs {
                let got = contrast(fg, bg);
                assert!(
                    got >= want,
                    "{name}: {fg:?} on {bg:?} is {got}, want >= {want}"
                );
            }
        }
    }

    #[test]
    fn mix_hits_its_endpoints() {
        let a = config::rgb(0x102030);
        let b = config::rgb(0x405060);
        assert_eq!(mix(a, b, 0.0), a);
        assert_eq!(mix(a, b, 1.0), b);
        assert_eq!(mix(a, b, 0.5), config::rgb(0x283848));
        assert_eq!(mix(a, a, 0.7), a);
    }

    #[test]
    fn on_picks_the_higher_contrast() {
        for s in &config::THEMES {
            let c = s.teal;
            let chosen = on(s, c);
            let other = if chosen == s.fg { s.bg } else { s.fg };
            assert!(
                contrast(c, chosen) >= contrast(c, other),
                "{}: on() picked a worse colour",
                s.name
            );
            assert!(chosen == s.bg || chosen == s.fg);
        }
    }

    #[test]
    fn state_layers_use_the_m3_alphas() {
        let s = &config::VAGUE;
        assert_eq!(state(s.fg, Layer::Hover, s.bg), mix(s.bg, s.fg, 0.08));
        assert_eq!(state(s.fg, Layer::Focus, s.bg), mix(s.bg, s.fg, 0.10));
        assert_eq!(state(s.fg, Layer::Pressed, s.bg), mix(s.bg, s.fg, 0.12));
        assert_eq!(state(s.fg, Layer::Dragged, s.bg), mix(s.bg, s.fg, 0.16));
        assert!(Layer::HOVER < Layer::FOCUS);
        assert!(Layer::FOCUS < Layer::PRESSED);
        assert!(Layer::PRESSED < Layer::DRAGGED);
    }

    #[test]
    fn container_ramp_is_monotone() {
        for tk in all() {
            let l = |c: Rgba| luminance(c);
            assert!(l(tk.surface_dim) < l(tk.surface_container_lowest));
            assert!(l(tk.surface_container_lowest) < l(tk.surface));
            assert!(l(tk.surface) < l(tk.surface_container_low));
            assert!(l(tk.surface_container_low) < l(tk.surface_container));
            assert!(l(tk.surface_container) < l(tk.surface_container_high));
            assert!(l(tk.surface_container_high) < l(tk.surface_container_highest));
            assert!(l(tk.surface_container_highest) < l(tk.surface_bright));
        }
    }

    #[test]
    fn shape_scale_is_ordered() {
        let shapes = [
            SHAPE_NONE, SHAPE_XS, SHAPE_SM, SHAPE_MD, SHAPE_LG, SHAPE_XL, SHAPE_FULL,
        ];
        assert!(shapes.windows(2).all(|w| w[0] < w[1]));
    }

    #[test]
    fn type_scale_is_ordered() {
        let sizes = [
            TYPE_LABEL_SMALL,
            TYPE_BODY_SMALL,
            TYPE_BODY_MEDIUM,
            TYPE_TITLE_MEDIUM,
            TYPE_TITLE_LARGE,
            TYPE_HEADLINE_SMALL,
            TYPE_DISPLAY_LARGE,
        ];
        assert!(sizes.windows(2).all(|w| w[0] < w[1]));
        assert_eq!(TYPE_TITLE_MEDIUM, config::FONT_SIZE);
        assert_eq!(TYPE_DISPLAY_LARGE, config::FONT_HERO);
    }

    #[test]
    fn motion_roles_are_springs_in_order() {
        assert!(MOTION_FAST.k > MOTION_STANDARD.k);
        assert!(MOTION_STANDARD.k > MOTION_EMPHASIZED.k);
        assert!(MOTION_EMPHASIZED.k > MOTION_SLOW.k);
        assert!((MOTION_EMPHASIZED.zeta - 0.92).abs() < 1e-6);
        for role in [
            Motion::Standard,
            Motion::Emphasized,
            Motion::Fast,
            Motion::Slow,
        ] {
            let a = spring(role);
            assert!(!a.is_active(), "{role:?} starts at rest");
            assert_eq!(a.value(), 0.0);
        }
    }
}
