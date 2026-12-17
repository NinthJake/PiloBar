//! A tiny animation layer: values that ease toward a target, driven by a
//! monotonic frame clock.
//!
//! Design goals:
//! - Any property can be an [`Anim`] (f32). Widgets read `.value` each frame.
//! - The event loop runs at ~60 FPS *only while something is animating*, then
//!   falls back to blocking (idle CPU ~= 0). See `AppState::any_active`.
//! - Critically-damped spring: smooth, slightly "slick" settle, no jitter,
//!   guaranteed to finish (so the loop always returns to idle).

/// A single animated scalar with a critically-damped spring toward `target`.
#[derive(Clone, Copy, Debug)]
pub struct Anim {
    value: f32,
    target: f32,
    vel: f32,
    /// Stiffness (higher = faster). ~200-400 feels snappy.
    k: f32,
    /// Damping ratio; 1.0 = critically damped (no overshoot).
    zeta: f32,
    /// Settle tolerance (value units): 0.0005 suits 0..1 values; pixel-valued
    /// springs use ~0.02 px so the loop doesn't redraw invisible motion.
    eps: f32,
    /// Settle tolerance for the *speed* (value units per second). A value can
    /// still be a fraction of a pixel off while it travels less than a pixel
    /// per frame; stopping then is invisible, and it keeps a long tail of
    /// microscopic frames off the loop clock.
    vel_eps: f32,
}

impl Default for Anim {
    fn default() -> Self {
        Self::new(0.0)
    }
}

impl Anim {
    pub fn new(v: f32) -> Self {
        Self {
            value: v,
            target: v,
            vel: 0.0,
            k: 260.0,
            zeta: 1.0,
            eps: 0.0005,
            vel_eps: 0.0005,
        }
    }

    /// Same, with a custom spring: `k` stiffness, `zeta` damping ratio
    /// (< 1 overshoots a little, like Qt's SpringAnimation with damping < 1).
    pub fn spring(v: f32, k: f32, zeta: f32) -> Self {
        Self {
            k,
            zeta,
            ..Self::new(v)
        }
    }

    /// Change stiffness mid-flight (keeps value and velocity), e.g. to make
    /// one edge of a stretching shape lead and the other trail.
    pub fn set_stiffness(&mut self, k: f32) {
        self.k = k;
    }

    pub fn value(&self) -> f32 {
        self.value
    }

    pub fn target(&self) -> f32 {
        self.target
    }

    /// Current speed, in value units per second. A spring keeps it across a
    /// retarget, which is what makes a second wheel step mid-settle carry on.
    pub fn velocity(&self) -> f32 {
        self.vel
    }

    /// Animate toward a new target.
    pub fn to(&mut self, target: f32) {
        self.target = target;
    }

    /// Jump instantly (no animation), e.g. on first layout.
    pub fn set(&mut self, v: f32) {
        self.value = v;
        self.target = v;
        self.vel = 0.0;
    }

    /// Settle tolerance for this value's units (see `eps`). The speed's
    /// tolerance follows it unless [`with_vel_eps`](Self::with_vel_eps) says
    /// otherwise.
    pub fn with_eps(mut self, eps: f32) -> Self {
        self.eps = eps;
        self.vel_eps = eps;
        self
    }

    /// Settle tolerance for the speed, in value units per second, when it
    /// should differ from the position's: a value that is a fraction of a
    /// pixel off but travelling less than a pixel per frame is at rest.
    pub fn with_vel_eps(mut self, vel_eps: f32) -> Self {
        self.vel_eps = vel_eps;
        self
    }

    pub fn is_active(&self) -> bool {
        (self.value - self.target).abs() > self.eps || self.vel.abs() > self.vel_eps
    }

    /// Settings-aware control motion. Report the settling frame as damage
    /// too. Pass zero while directly manipulating a value.
    pub fn follow(&mut self, target: f32, dt: f32, scale: f32) -> bool {
        let before = self.value;
        if scale > 0.0 {
            self.to(target);
            self.step(dt / scale);
        } else {
            self.set(target);
        }
        self.value != before
    }

    /// Advance by `dt` seconds. Returns true if still animating.
    pub fn step(&mut self, dt: f32) -> bool {
        if !self.is_active() {
            self.value = self.target;
            self.vel = 0.0;
            return false;
        }
        // Clamp dt so a stalled loop can't blow up the integration.
        let dt = dt.min(0.05);
        // Semi-implicit Euler on a damped spring: a = -k(x - target) - c*v,
        // with c = 2*zeta*sqrt(k) for critical damping at zeta = 1.
        let c = 2.0 * self.zeta * self.k.sqrt();
        let steps = (dt / 0.004).ceil().max(1.0) as i32;
        let h = dt / steps as f32;
        for _ in 0..steps {
            let a = -self.k * (self.value - self.target) - c * self.vel;
            self.vel += a * h;
            self.value += self.vel * h;
        }
        if self.is_active() {
            true
        } else {
            // Land on the target on the frame it settles: a resting value is
            // then exactly what `set` would give, with no residual offset.
            self.value = self.target;
            self.vel = 0.0;
            false
        }
    }
}

/// Easing curves used by the QML (`Easing.InOutCubic`, `Easing.OutCubic`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Ease {
    /// Slow-fast-slow, gently: its top speed is ~1.6× the average (cubic's
    /// is 3×), so each frame moves about half as far mid-way — unrolls and
    /// slides look smooth even at modest frame rates.
    #[default]
    InOutSine,
    OutCubic,
    InCubic,
    OutQuad,
    /// Qt's `OutBack` with a 1.15 overshoot.
    OutBack,
    /// Qt's `InOutBack` with a 1.15 overshoot.
    InOutBack,
}

impl Ease {
    pub fn apply(self, t: f32) -> f32 {
        match self {
            Ease::InOutSine => (1.0 - (std::f32::consts::PI * t).cos()) / 2.0,
            Ease::OutCubic => 1.0 - (1.0 - t).powi(3),
            Ease::InCubic => t * t * t,
            Ease::OutQuad => 1.0 - (1.0 - t) * (1.0 - t),
            Ease::OutBack => {
                let s = 1.15 * 1.70158;
                let t = t - 1.0;
                1.0 + (s + 1.0) * t * t * t + s * t * t
            }
            Ease::InOutBack => {
                let s = 1.15 * 1.70158;
                let t = t * 2.0;
                if t < 1.0 {
                    0.5 * (t * t * ((s + 1.0) * t - s))
                } else {
                    let t = t - 2.0;
                    0.5 * (t * t * ((s + 1.0) * t + s) + 2.0)
                }
            }
        }
    }
}

/// A fixed-duration tween — QML `NumberAnimation { duration; easing.type }`
/// (the droplet panel unroll, workspace pill width, level fills).
/// Retargeting mid-flight restarts from the current value.
#[derive(Clone, Copy, Debug)]
pub struct Tween {
    from: f32,
    to: f32,
    value: f32,
    /// Progress 0..=1.
    t: f32,
    dur: f32,
    ease: Ease,
}

impl Tween {
    /// InOutSine over `dur_s` seconds. Zero duration disables motion.
    pub fn new(v: f32, dur_s: f32) -> Self {
        Self {
            from: v,
            to: v,
            value: v,
            t: 1.0,
            dur: dur_s.max(0.0),
            ease: Ease::InOutSine,
        }
    }

    /// OutCubic over `dur_s` seconds (QML `Behavior` on width/color).
    pub fn out_cubic(v: f32, dur_s: f32) -> Self {
        Self {
            ease: Ease::OutCubic,
            ..Self::new(v, dur_s)
        }
    }

    /// A tween with an explicit curve.
    pub fn eased(v: f32, dur_s: f32, ease: Ease) -> Self {
        Self {
            ease,
            ..Self::new(v, dur_s)
        }
    }

    pub fn set_ease(&mut self, ease: Ease) {
        self.ease = ease;
    }

    pub fn set_duration(&mut self, dur_s: f32) {
        self.dur = dur_s.max(0.0);
        if self.dur == 0.0 {
            self.set(self.to);
        }
    }

    /// Jump to `v` with no animation (e.g. while dragging a slider, where
    /// any lag behind the pointer feels wrong).
    pub fn set(&mut self, v: f32) {
        self.from = v;
        self.to = v;
        self.value = v;
        self.t = 1.0;
    }

    pub fn value(&self) -> f32 {
        self.value
    }

    pub fn target(&self) -> f32 {
        self.to
    }

    pub fn to(&mut self, target: f32) {
        if self.dur == 0.0 || target == self.value {
            self.set(target);
        } else if target != self.to {
            self.from = self.value;
            self.to = target;
            self.t = 0.0;
        }
    }

    pub fn is_active(&self) -> bool {
        self.t < 1.0
    }

    pub fn step(&mut self, dt: f32) -> bool {
        if self.t >= 1.0 {
            return false;
        }
        // Like the springs: one late frame can't skip a big chunk.
        let dt = dt.min(0.05);
        self.t = (self.t + dt / self.dur).min(1.0);
        self.value = if self.is_active() {
            self.from + (self.to - self.from) * self.ease.apply(self.t)
        } else {
            self.to
        };
        self.is_active()
    }
}

impl Default for Tween {
    fn default() -> Self {
        Self::new(0.0, 0.32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settles_to_target_and_stops() {
        let mut a = Anim::new(0.0);
        a.to(1.0);
        let mut active = true;
        let mut frames = 0;
        while active && frames < 1000 {
            active = a.step(1.0 / 60.0);
            frames += 1;
        }
        assert!(!active, "must eventually settle");
        assert!(
            (a.value() - 1.0).abs() < 0.001,
            "lands on target, got {}",
            a.value()
        );
        assert!(frames < 120, "settles within ~2s, took {frames} frames");
    }

    #[test]
    fn idle_when_no_target_change() {
        let a = Anim::new(5.0);
        assert!(!a.is_active());
    }

    #[test]
    fn move_then_settle_not_active_after_done() {
        let mut a = Anim::new(0.0);
        assert!(!a.is_active());
        a.to(10.0);
        assert!(a.is_active());
        for _ in 0..600 {
            a.step(1.0 / 60.0);
        }
        assert!(!a.is_active());
        assert_eq!(a.value(), 10.0);
    }

    #[test]
    fn critically_damped_spring_never_overshoots() {
        let mut a = Anim::spring(0.0, 200.0, 1.0);
        a.to(1.0);
        for _ in 0..600 {
            a.step(1.0 / 60.0);
            assert!(a.value() <= 1.0 + 1e-4, "overshot: {}", a.value());
        }
    }

    #[test]
    fn tween_finishes_on_time_and_eases() {
        let mut t = Tween::new(0.0, 0.32);
        t.to(1.0);
        let frames = |t: &mut Tween, n: usize| {
            (0..n).for_each(|_| {
                t.step(0.04);
            })
        };
        frames(&mut t, 2);
        assert!(t.value() < 0.25, "InOutCubic starts slow: {}", t.value());
        frames(&mut t, 2);
        assert!((t.value() - 0.5).abs() < 1e-4, "halfway at half time");
        frames(&mut t, 5);
        assert_eq!(t.value(), 1.0);
        assert!(!t.is_active());
    }

    #[test]
    fn one_late_frame_cannot_skip_the_animation() {
        let mut t = Tween::new(0.0, 0.32);
        t.to(1.0);
        t.step(2.0); // e.g. the first frame after the loop sat idle
        assert!(t.value() < 0.1, "a huge dt is capped: {}", t.value());
    }

    #[test]
    fn out_cubic_front_loads_motion() {
        let mut t = Tween::out_cubic(0.0, 0.2);
        t.to(1.0);
        t.step(0.05); // a quarter of the time
        assert!(
            t.value() > 0.55,
            "OutCubic is mostly done early: {}",
            t.value()
        );
        for _ in 0..4 {
            t.step(0.05);
        }
        assert_eq!(t.value(), 1.0);
    }

    #[test]
    fn snap_jumps_immediately() {
        let mut a = Anim::new(0.0);
        a.set(3.0);
        assert_eq!(a.value(), 3.0);
        assert!(!a.is_active());
    }
}
