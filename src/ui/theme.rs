//! Material 3 tokens: colour roles, shape, type and motion.
//!
//! Pilo keeps each theme's own palette. The roles below only *re-arrange* the
//! colours a [`crate::config::Scheme`] already has — mixes of `bg`, `fg`,
//! `line`, `muted` and the accents — so they never introduce a new palette and
//! a theme change re-derives everything. [`of`] is pure, [`t`] reads the
//! current theme each call, caching the roles of each built-in scheme.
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
//! [`Transition`] drives bounded state and surface changes. For continuous
//! values use spring presets: [`MOTION_STANDARD`] for most changes,
//! [`MOTION_EMPHASIZED`] for a large surface arriving (slightly under-damped,
//! the one place a little overshoot is wanted), [`MOTION_FAST`] for state
//! layers and toggles, [`MOTION_SLOW`] for a panel's own glide. [`spring`]
//! builds the `Anim` for a role.

use crate::config::{self, Rgba, Scheme};
use crate::ui::anim::{Anim, Ease, Tween};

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

/// One state layer per control. Apply to the real fill, or leave translucent
/// when a parent supplies the surface. Never resize the hit area for feedback.
#[derive(Clone, Copy, Debug, Default)]
pub struct Feedback(pub f32);

impl From<bool> for Feedback {
    fn from(hovered: bool) -> Self {
        Self(if hovered { Layer::HOVER } else { 0.0 })
    }
}

impl Feedback {
    pub fn veil(self, ink: Rgba) -> Option<Rgba> {
        (self.0 > 0.0).then(|| config::alpha(ink, self.0))
    }

    pub fn over(self, fill: Rgba, ink: Rgba) -> Rgba {
        mix(fill, ink, self.0)
    }
}

/// The pointer's current control and any still fading out. A reversal
/// retargets the same tween, even across an intervening hover on another row.
pub struct StateLayers<K>(Vec<(K, Tween)>);

impl<K> Default for StateLayers<K> {
    fn default() -> Self {
        Self(Vec::new())
    }
}

impl<K: PartialEq + Clone> StateLayers<K> {
    pub fn get(&self, key: &K) -> Feedback {
        Feedback(
            self.0
                .iter()
                .find(|(k, _)| k == key)
                .map_or(0.0, |(_, a)| a.value()),
        )
    }

    /// Drop layers at once, without a fade: their keys now name other things.
    pub fn retain(&mut self, mut keep: impl FnMut(&K) -> bool) {
        self.0.retain(|(k, _)| keep(k));
    }

    pub fn active(&self) -> bool {
        self.0.iter().any(|(_, a)| a.is_active())
    }

    pub fn step(
        &mut self,
        current: Option<(K, Layer)>,
        dt: f32,
        scale: f32,
        mut dirty: impl FnMut(&K),
    ) {
        if let Some((key, _)) = &current {
            if !self.0.iter().any(|(k, _)| k == key) {
                self.0.push((key.clone(), Tween::default()));
            }
        }
        self.0.retain_mut(|(key, anim)| {
            let alpha = current
                .as_ref()
                .filter(|(k, _)| k == key)
                .map_or(0.0, |(_, layer)| layer.alpha());
            let before = anim.value();
            Transition::State.drive(anim, alpha, scale);
            anim.step(dt);
            if anim.value() != before {
                dirty(key);
            }
            anim.is_active() || alpha > 0.0
        });
    }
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
    // Secondary is the selection/action fill. Keep its tint unless even
    // full-strength text would miss AA under the pressed layer (Everforest).
    let mut weight = 0.20;
    let mut secondary_container = mix(s.bg, s.steel, weight);
    let pressed = |fill| state(s.fg, Layer::Pressed, fill);
    while weight > 0.0 && contrast(s.fg, pressed(secondary_container)) < 4.5 {
        weight = (weight - 0.01).max(0.0);
        secondary_container = mix(s.bg, s.steel, weight);
    }
    let tertiary_container = mix(s.warning, s.bg, 0.82);
    let error_container = mix(s.error, s.bg, 0.80);
    // Dark surfaces step lighter as they rise (lowest is below the base,
    // bright above the top); light surfaces step slightly darker and the
    // "lowest"/"bright" ends go toward white instead.
    let (lowest, dim, low, high, highest, bright) = if s.dark {
        (
            mix(s.bg, BLACK, 0.10),
            mix(s.bg, BLACK, 0.18),
            mix(s.bg, s.fg, 0.03),
            mix(s.bg, s.fg, 0.08),
            mix(s.bg, s.fg, 0.11),
            mix(s.bg, s.fg, 0.16),
        )
    } else {
        const WHITE: Rgba = [255, 255, 255, 255];
        (
            mix(s.bg, WHITE, 0.55),
            mix(s.bg, BLACK, 0.20),
            mix(s.bg, s.fg, 0.03),
            mix(s.bg, s.fg, 0.08),
            mix(s.bg, s.fg, 0.11),
            mix(s.bg, WHITE, 0.85),
        )
    };
    Tokens {
        surface: s.bg,
        surface_container_lowest: lowest,
        surface_container_low: low,
        surface_container: mix(s.bg, s.fg, 0.05),
        surface_container_high: high,
        surface_container_highest: highest,
        surface_bright: bright,
        surface_dim: dim,
        on_surface: s.fg,
        // Supporting labels also sit on elevated rows, not just the base.
        on_surface_variant: on_container(s, s.muted, mix(s.bg, s.fg, 0.11), 0.0),
        outline: mix(s.line, s.fg, 0.22),
        outline_variant: s.line,

        primary: s.teal,
        on_primary: on(s, s.teal),
        primary_container,
        on_primary_container: on_container(s, s.teal, primary_container, 0.40),
        secondary: s.steel,
        secondary_container,
        on_secondary_container: on_container(s, s.steel, pressed(secondary_container), 0.40),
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

/// Read the live theme id; derive the fixed schemes' contrast pairs once.
pub fn t() -> Tokens {
    static ROLES: std::sync::OnceLock<[Tokens; config::THEMES.len()]> = std::sync::OnceLock::new();
    let roles = ROLES.get_or_init(|| config::THEMES.map(|s| of(&s)));
    let idx = crate::settings::with(|settings| {
        config::THEMES
            .iter()
            .position(|s| s.id == settings.theme)
            .unwrap_or(0)
    });
    roles[idx]
}

// Logical pixels. Compact bar cells and touch target sizes are independent.
pub const SPACE_XS: u32 = 4;
pub const SPACE_SM: u32 = 8;
pub const SPACE_MD: u32 = 12;
pub const SPACE_LG: u32 = 16;
pub const SPACE_XL: u32 = 24;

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

#[derive(Clone, Copy, Debug)]
pub enum Transition {
    State,
    Panel,
    Sidebar,
}

impl Transition {
    pub fn duration(self, scale: f32) -> f32 {
        scale
            * match self {
                Self::State => 0.12,
                Self::Panel => config::DUR_MED,
                Self::Sidebar => config::DUR_SLOW,
            }
    }

    pub fn drive(self, tween: &mut Tween, target: f32, scale: f32) {
        tween.set_duration(self.duration(scale));
        tween.set_ease(Ease::OutCubic);
        tween.to(target);
    }
}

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
    fn feedback_reverses_from_live_opacity_and_paints_the_last_frame() {
        let mut layers = StateLayers::default();
        let hover = Some((1, Layer::Hover));
        layers.step(hover, 0.03, 1.0, |_| {});
        let live = layers.get(&1).0;
        assert!(live > 0.0 && live < Layer::HOVER);
        layers.step(Some((2, Layer::Hover)), 0.02, 1.0, |_| {});
        let fading = layers.get(&1).0;
        assert!(fading > 0.0 && fading < live);
        let press = Some((1, Layer::Pressed));
        layers.step(press, 0.0, 1.0, |_| {});
        assert_eq!(layers.get(&1).0, fading);
        for _ in 0..4 {
            layers.step(press, 0.04, 1.0, |_| {});
        }
        assert!(!layers.active());
        assert_eq!(layers.get(&1).0, Layer::PRESSED);
        assert_eq!(layers.get(&2).0, 0.0);
        layers.step(None, 0.05, 1.0, |_| {});
        layers.step(None, 0.05, 1.0, |_| {});
        let mut painted = Vec::new();
        layers.step(None, 0.03, 1.0, |k| painted.push(*k));
        assert_eq!(painted, [1]);
        assert!(!layers.active());
        assert_eq!(layers.get(&1).0, 0.0);
    }

    #[test]
    fn reversing_panel_and_disabling_live_motion_do_not_restart() {
        let mut panel = Tween::default();
        Transition::Panel.drive(&mut panel, 1.0, 1.0);
        panel.step(0.04);
        let live = panel.value();
        Transition::Panel.drive(&mut panel, 0.0, 0.6);
        assert_eq!(panel.value(), live);
        panel.step(0.03);
        assert!(panel.value() > 0.0 && panel.value() < live);
        Transition::Panel.drive(&mut panel, 1.0, 0.0);
        assert_eq!(panel.value(), 1.0);
        assert!(!panel.is_active());
        let mut control = spring(Motion::Fast);
        assert!(control.follow(1.0, 0.03, 1.0));
        assert!(control.follow(0.0, 0.0, 0.0));
        assert_eq!(control.value(), 0.0);
        assert!(!control.is_active());
    }

    #[test]
    fn control_text_survives_elevation_and_pressed_feedback() {
        for t in all() {
            assert!(contrast(t.on_surface_variant, t.surface_container_highest) >= 4.5);
            for (fill, ink) in [
                (t.surface_container, t.on_surface),
                (t.secondary_container, t.on_secondary_container),
                (t.primary, t.on_primary),
            ] {
                let pressed = Feedback(Layer::PRESSED).over(fill, ink);
                assert!(
                    contrast(ink, pressed) >= 4.5,
                    "{ink:?} on {pressed:?}: {}",
                    contrast(ink, pressed)
                );
            }
        }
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
        let l = |c: Rgba| luminance(c);
        for s in &config::THEMES {
            let tk = of(s);
            if s.dark {
                assert!(l(tk.surface_dim) < l(tk.surface_container_lowest));
                assert!(l(tk.surface_container_lowest) < l(tk.surface));
                assert!(l(tk.surface) < l(tk.surface_container_low));
                assert!(l(tk.surface_container_low) < l(tk.surface_container));
                assert!(l(tk.surface_container) < l(tk.surface_container_high));
                assert!(l(tk.surface_container_high) < l(tk.surface_container_highest));
                assert!(l(tk.surface_container_highest) < l(tk.surface_bright));
            } else {
                // Light: dim is darkest, raised containers darken as they
                // rise, then lowest/bright go toward white.
                assert!(l(tk.surface_dim) < l(tk.surface_container_highest));
                assert!(l(tk.surface_container_highest) < l(tk.surface_container_high));
                assert!(l(tk.surface_container_high) < l(tk.surface_container));
                assert!(l(tk.surface_container) < l(tk.surface_container_low));
                assert!(l(tk.surface_container_low) < l(tk.surface));
                assert!(l(tk.surface) < l(tk.surface_container_lowest));
                assert!(l(tk.surface_container_lowest) < l(tk.surface_bright));
            }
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
