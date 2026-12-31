//! The status icons Pilo draws itself (T12's set): one place for their shapes,
//! stages and morphs. Every surface shows a [`Mark`]; nothing else draws one.
//!
//! Shapes live in an 18×18 box drawn `18/17` of the icon size it replaces, so
//! a mark sits where the font glyph did. They are rasterized from signed
//! distances at the surface's physical resolution, so they stay crisp at any
//! scale. Only the bell's body stays the font's glyph, with marks cut into it.

use crate::config::{glyph, Rgba};
use crate::ui::render::fb::{premul, Buf, Rect};
use crate::ui::render::font::{Family, FontSet};
use crate::ui::scene::{Frame, MarkNode, Node, TextNode};

/// The box is this much larger than the icon size it stands in for.
const BOX: f32 = 18.0 / 17.0;
/// Stroke width in box units.
const LINE: f32 = 1.8;
/// Opacity of a part that is not lit.
pub const UNLIT: f32 = 0.28;
/// Opacity of the whole Wi-Fi fan with no network.
const FADED: f32 = 0.55;
/// How long a change of stage takes, in seconds at full motion.
pub const MORPH: f32 = 0.18;
/// How long each step of a "connecting" animation lasts.
pub const JOIN_STEP_MS: u64 = 300;

/// Which drawing a mark is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Wifi,
    Ethernet,
    Sound,
    Mic,
    Monitor,
    Bluetooth,
    Bell,
    Moon,
    Sun,
}

/// What the parts of a mark look like. Every field can be interpolated, so a
/// change of stage is a morph.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pose {
    /// Lit share of each part: the Wi-Fi dot and two arcs, or the three
    /// sound waves.
    pub lit: [f32; 3],
    /// Height of the microphone's or monitor's fill, in box units.
    pub level: f32,
    /// Opacity of the Wi-Fi fan as a whole.
    pub body: f32,
    /// How far the slash is drawn.
    pub slash: f32,
    /// The "!" badge.
    pub bang: f32,
    /// The dots beside the Bluetooth rune.
    pub dots: [f32; 2],
}

const PLAIN: Pose = Pose {
    lit: [1.0; 3],
    level: 0.0,
    body: 1.0,
    slash: 0.0,
    bang: 0.0,
    dots: [0.0; 2],
};

impl Pose {
    fn lerp(a: Pose, b: Pose, t: f32) -> Pose {
        let f = |a: f32, b: f32| a + (b - a) * t;
        Pose {
            lit: std::array::from_fn(|i| f(a.lit[i], b.lit[i])),
            level: f(a.level, b.level),
            body: f(a.body, b.body),
            slash: f(a.slash, b.slash),
            bang: f(a.bang, b.bang),
            dots: std::array::from_fn(|i| f(a.dots[i], b.dots[i])),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wifi {
    /// The radio is off.
    Off,
    NotConnected,
    /// Connecting; the number is the animation's step.
    Joining(u8),
    Weak,
    Fair,
    Full,
}

/// The stage of the speaker and the microphone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    Muted,
    Zero,
    Low,
    Mid,
    High,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Screen {
    Low,
    Mid,
    High,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bt {
    Off,
    On,
    /// Connecting; the number is the animation's step.
    Joining(u8),
    Connected,
}

/// One drawn icon: what it is and how its parts look right now.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Mark {
    pub kind: Kind,
    pub pose: Pose,
}

impl Mark {
    fn new(kind: Kind, pose: Pose) -> Self {
        Self { kind, pose }
    }

    pub fn wifi(stage: Wifi) -> Self {
        let lit = |n: usize| std::array::from_fn(|i| if i < n { 1.0 } else { 0.0 });
        let pose = match stage {
            Wifi::Off => Pose { slash: 1.0, ..PLAIN },
            Wifi::NotConnected => Pose {
                body: FADED,
                bang: 1.0,
                ..PLAIN
            },
            Wifi::Joining(step) => Pose {
                lit: std::array::from_fn(|i| if i == step as usize % 3 { 1.0 } else { 0.0 }),
                ..PLAIN
            },
            Wifi::Weak => Pose { lit: lit(1), ..PLAIN },
            Wifi::Fair => Pose { lit: lit(2), ..PLAIN },
            Wifi::Full => PLAIN,
        };
        Self::new(Kind::Wifi, pose)
    }

    pub fn ethernet(connected: bool) -> Self {
        let pose = if connected {
            PLAIN
        } else {
            Pose {
                body: FADED,
                bang: 1.0,
                ..PLAIN
            }
        };
        Self::new(Kind::Ethernet, pose)
    }

    pub fn sound(stage: Level) -> Self {
        let waves = match stage {
            Level::Muted | Level::Zero => 0,
            Level::Low => 1,
            Level::Mid => 2,
            Level::High => 3,
        };
        let pose = Pose {
            lit: std::array::from_fn(|i| if i < waves { 1.0 } else { 0.0 }),
            slash: if stage == Level::Muted { 1.0 } else { 0.0 },
            ..PLAIN
        };
        Self::new(Kind::Sound, pose)
    }

    pub fn mic(stage: Level) -> Self {
        let level = match stage {
            Level::Zero => 0.0,
            Level::Low => 4.0,
            Level::Mid => 7.2,
            Level::High | Level::Muted => 11.0,
        };
        let pose = Pose {
            level,
            slash: if stage == Level::Muted { 1.0 } else { 0.0 },
            ..PLAIN
        };
        Self::new(Kind::Mic, pose)
    }

    pub fn monitor(stage: Screen) -> Self {
        let level = match stage {
            Screen::Low => 2.2,
            Screen::Mid => 4.4,
            Screen::High => 6.6,
        };
        Self::new(Kind::Monitor, Pose { level, ..PLAIN })
    }

    pub fn bluetooth(stage: Bt) -> Self {
        let pose = match stage {
            Bt::Off => Pose {
                body: FADED,
                slash: 1.0,
                ..PLAIN
            },
            Bt::On => PLAIN,
            Bt::Joining(step) => Pose {
                dots: if step % 2 == 0 {
                    [1.0, UNLIT]
                } else {
                    [UNLIT, 1.0]
                },
                ..PLAIN
            },
            Bt::Connected => Pose {
                dots: [1.0; 2],
                ..PLAIN
            },
        };
        Self::new(Kind::Bluetooth, pose)
    }

    /// The notification bell; `dnd` strikes it through.
    pub fn bell(dnd: bool) -> Self {
        let slash = if dnd { 1.0 } else { 0.0 };
        Self::new(Kind::Bell, Pose { slash, ..PLAIN })
    }

    /// The bell part way to struck through (the do-not-disturb tile eases).
    pub fn bell_at(slash: f32) -> Self {
        let slash = slash.clamp(0.0, 1.0);
        Self::new(Kind::Bell, Pose { slash, ..PLAIN })
    }

    pub fn moon() -> Self {
        Self::new(Kind::Moon, PLAIN)
    }

    pub fn sun() -> Self {
        Self::new(Kind::Sun, PLAIN)
    }
}

/// What a button, tile or row shows: a font icon, or one of these marks.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Symbol<'a> {
    Glyph(&'a str),
    Mark(Mark),
}

impl<'a> From<&'a str> for Symbol<'a> {
    fn from(g: &'a str) -> Self {
        Symbol::Glyph(g)
    }
}

impl From<Mark> for Symbol<'_> {
    fn from(m: Mark) -> Self {
        Symbol::Mark(m)
    }
}

impl Symbol<'_> {
    /// The icon at `size` in `ink`, its drawing centred in whatever it is
    /// laid out in.
    pub fn node(self, size: f32, ink: Rgba) -> Node {
        match self {
            Symbol::Glyph(g) => TextNode::new(g)
                .size(size)
                .family(Family::Mono)
                .color(ink)
                .center_ink()
                .into(),
            Symbol::Mark(m) => MarkNode::new(m).size(size).color(ink).into(),
        }
    }
}

/// A mark where a row has a font icon in its text: as wide as that icon's
/// advance, so what follows stays where it was.
pub fn inline(fonts: &FontSet, mark: Mark, size: f32, ink: Rgba) -> Node {
    let w = fonts.measure(Family::Mono, glyph::LOCK, size, 0.0);
    Frame::new(Symbol::Mark(mark).node(size, ink))
        .size(w, 0)
        .into()
}

// ---------------------------------------------------------------------------
// Stages from the live values
// ---------------------------------------------------------------------------

/// Signal percentages at which the Wi-Fi fan gains an arc, and how far under
/// one the value has to drop before it loses it again.
const WIFI_STEPS: ([u32; 2], u32) = ([40, 65], 5);
/// The same for volume, microphone and brightness.
const LEVEL_STEPS: ([u32; 2], u32) = ([34, 67], 2);

/// The step `value` is on, coming from step `was`: up at each start, down only
/// once the value is more than `fall` under it.
fn stepped(was: usize, value: u32, starts: &[u32], fall: u32) -> usize {
    let mut n = was.min(starts.len());
    while n < starts.len() && value >= starts[n] {
        n += 1;
    }
    while n > 0 && value < starts[n - 1].saturating_sub(fall) {
        n -= 1;
    }
    n
}

/// The step with no history: a list row's.
fn fresh(value: u32, starts: &[u32]) -> usize {
    stepped(0, value, starts, 0)
}

fn wifi_step(step: usize) -> Wifi {
    [Wifi::Weak, Wifi::Fair, Wifi::Full][step.min(2)]
}

fn level_stage(step: usize, percent: u32, muted: bool) -> Level {
    match (muted, percent) {
        (true, _) => Level::Muted,
        (false, 0) => Level::Zero,
        _ => [Level::Low, Level::Mid, Level::High][step.min(2)],
    }
}

fn screen_step(step: usize) -> Screen {
    [Screen::Low, Screen::Mid, Screen::High][step.min(2)]
}

/// The Wi-Fi fan of a network in a list, by its signal.
pub fn network_mark(signal: i32) -> Mark {
    Mark::wifi(wifi_step(fresh(signal.max(0) as u32, &WIFI_STEPS.0)))
}

/// What the network icon is told.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct NetInput {
    /// The first read has landed.
    pub known: bool,
    pub powered: bool,
    pub wired: bool,
    pub connected: bool,
    pub joining: bool,
    /// 0 while connected means not read yet.
    pub signal: i32,
}

/// The live values the icons are drawn from. `None` is "not read yet".
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Inputs {
    pub net: NetInput,
    pub volume: u32,
    pub muted: bool,
    pub mic_volume: u32,
    pub mic_muted: bool,
    pub brightness: Option<u32>,
    pub bt_powered: bool,
    pub bt_joining: bool,
    pub bt_connected: bool,
    pub dnd: bool,
}

// ---------------------------------------------------------------------------
// The live icons: their drop-back state and morphs
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq)]
struct Tween {
    from: Mark,
    to: Mark,
    t: f32,
}

impl Tween {
    fn at(mark: Mark) -> Self {
        Self {
            from: mark,
            to: mark,
            t: 1.0,
        }
    }

    fn shown(&self) -> Mark {
        if self.t >= 1.0 {
            return self.to;
        }
        // Ease out.
        let e = 1.0 - (1.0 - self.t) * (1.0 - self.t);
        Mark::new(self.to.kind, Pose::lerp(self.from.pose, self.to.pose, e))
    }

    fn head(&mut self, to: Mark, animate: bool) {
        if to == self.to {
            if !animate {
                self.t = 1.0;
            }
            return;
        }
        // A cable instead of the radio is another drawing, not a morph.
        if !animate || to.kind != self.to.kind {
            *self = Self::at(to);
            return;
        }
        *self = Self {
            from: self.shown(),
            to,
            t: 0.0,
        };
    }

    fn step(&mut self, dt: f32) -> bool {
        if self.t >= 1.0 {
            return false;
        }
        self.t = (self.t + dt).min(1.0);
        true
    }
}

const NET: usize = 0;
const SOUND: usize = 1;
const MIC: usize = 2;
const MONITOR: usize = 3;
const BLUETOOTH: usize = 4;
const BELL: usize = 5;

/// What a step moved: any icon at all, and one the bar shows.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Moved {
    pub any: bool,
    pub bar: bool,
}

/// The icons that follow live values. One of each, read by every surface.
#[derive(Clone, Debug)]
pub struct Live {
    inputs: Inputs,
    wifi_step: usize,
    volume_step: usize,
    mic_step: usize,
    screen_step: usize,
    join_step: u64,
    tweens: [Tween; 6],
    started: bool,
}

impl Default for Live {
    fn default() -> Self {
        Self {
            inputs: Inputs::default(),
            wifi_step: 2,
            volume_step: 0,
            mic_step: 0,
            screen_step: 2,
            join_step: 0,
            tweens: [
                Tween::at(Mark::wifi(Wifi::Full)),
                Tween::at(Mark::sound(Level::High)),
                Tween::at(Mark::mic(Level::High)),
                Tween::at(Mark::monitor(Screen::High)),
                Tween::at(Mark::bluetooth(Bt::On)),
                Tween::at(Mark::bell(false)),
            ],
            started: false,
        }
    }
}

impl Live {
    /// Take the live values. With `animate` a changed stage starts a morph;
    /// without it, and on the first call, it is there at once.
    pub fn sync(&mut self, inputs: Inputs, now_ms: u64, animate: bool) {
        self.inputs = inputs;
        self.join_step = now_ms / JOIN_STEP_MS;
        let i = inputs;
        if i.net.connected && !i.net.wired && i.net.signal > 0 {
            self.wifi_step = stepped(
                self.wifi_step,
                i.net.signal as u32,
                &WIFI_STEPS.0,
                WIFI_STEPS.1,
            );
        }
        let (starts, fall) = LEVEL_STEPS;
        self.volume_step = stepped(self.volume_step, i.volume, &starts, fall);
        self.mic_step = stepped(self.mic_step, i.mic_volume, &starts, fall);
        if let Some(b) = i.brightness {
            self.screen_step = stepped(self.screen_step, b, &starts, fall);
        }
        let animate = animate && self.started;
        self.started = true;
        self.head(animate);
    }

    fn head(&mut self, animate: bool) {
        let i = self.inputs;
        let n = i.net;
        let joining = |steps: u64| (self.join_step % steps) as u8;
        let net = if n.wired {
            Mark::ethernet(n.connected)
        } else {
            Mark::wifi(if !n.known {
                Wifi::Full
            } else if !n.powered {
                Wifi::Off
            } else if n.joining {
                Wifi::Joining(joining(3))
            } else if !n.connected {
                Wifi::NotConnected
            } else {
                wifi_step(self.wifi_step)
            })
        };
        let bt = if !i.bt_powered {
            Bt::Off
        } else if i.bt_joining {
            Bt::Joining(joining(2))
        } else if i.bt_connected {
            Bt::Connected
        } else {
            Bt::On
        };
        let marks = [
            net,
            Mark::sound(level_stage(self.volume_step, i.volume, i.muted)),
            Mark::mic(level_stage(self.mic_step, i.mic_volume, i.mic_muted)),
            Mark::monitor(screen_step(self.screen_step)),
            Mark::bluetooth(bt),
            Mark::bell(i.dnd),
        ];
        for (tween, mark) in self.tweens.iter_mut().zip(marks) {
            tween.head(mark, animate);
        }
    }

    fn joining(&self) -> bool {
        let n = self.inputs.net;
        let wifi = n.known && n.powered && !n.wired && n.joining;
        wifi || (self.inputs.bt_powered && self.inputs.bt_joining)
    }

    /// Advance by `dt` seconds of morph time (real time over the motion
    /// scale); `motion` off holds "connecting" still. True when any icon
    /// looks different.
    pub fn step(&mut self, dt: f32, now_ms: u64, motion: bool) -> Moved {
        if motion && self.joining() && now_ms / JOIN_STEP_MS != self.join_step {
            self.join_step = now_ms / JOIN_STEP_MS;
            // What it changes starts a morph, which the step below reports.
            self.head(true);
        }
        let mut moved = Moved::default();
        for (i, t) in self.tweens.iter_mut().enumerate() {
            let stepped = t.step(dt / MORPH);
            moved.any |= stepped;
            moved.bar |= stepped && (i == NET || i == SOUND);
        }
        moved
    }

    /// Whether a morph is under way.
    pub fn morphing(&self) -> bool {
        self.tweens.iter().any(|t| t.t < 1.0)
    }

    /// Ms until the next "connecting" step, while something is connecting.
    pub fn next_step_in(&self, now_ms: u64, motion: bool) -> Option<u64> {
        (motion && self.joining()).then(|| JOIN_STEP_MS - now_ms % JOIN_STEP_MS)
    }

    pub fn network(&self) -> Mark {
        self.tweens[NET].shown()
    }
    pub fn sound(&self) -> Mark {
        self.tweens[SOUND].shown()
    }
    pub fn mic(&self) -> Mark {
        self.tweens[MIC].shown()
    }
    pub fn monitor(&self) -> Mark {
        self.tweens[MONITOR].shown()
    }
    pub fn bluetooth(&self) -> Mark {
        self.tweens[BLUETOOTH].shown()
    }
    pub fn bell(&self) -> Mark {
        self.tweens[BELL].shown()
    }
}

// ---------------------------------------------------------------------------
// Shapes
// ---------------------------------------------------------------------------

type P = (f32, f32);

/// A shape in box units.
#[derive(Clone, Copy, Debug)]
enum Shape {
    Disc(P, f32),
    /// A stroke along a line.
    Line(P, P, f32),
    /// A stroke along part of a circle: centre, radius, from and to angles in
    /// degrees (clockwise from +x), width.
    Arc(P, f32, f32, f32, f32),
    /// A filled rounded rect: x, y, w, h, radius.
    Rect([f32; 4], f32),
    /// The outline of one, with a stroke width.
    Frame([f32; 4], f32, f32),
    /// The part of a filled rounded rect below `top`.
    Fill([f32; 4], f32, f32),
    /// A filled polygon grown by a round stroke.
    Poly(&'static [P], f32),
    /// An open line through the points, with round ends and joins.
    Path(&'static [P], f32),
    Moon,
}

fn len(x: f32, y: f32) -> f32 {
    x.hypot(y)
}

fn line_distance(p: P, a: P, b: P) -> f32 {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let along = (((p.0 - a.0) * dx + (p.1 - a.1) * dy) / (dx * dx + dy * dy).max(1e-6))
        .clamp(0.0, 1.0);
    len(p.0 - a.0 - dx * along, p.1 - a.1 - dy * along)
}

fn arc_distance(p: P, c: P, r: f32, from: f32, to: f32) -> f32 {
    let angle = (p.1 - c.1).atan2(p.0 - c.0).to_degrees();
    if (angle - from).rem_euclid(360.0) <= (to - from).rem_euclid(360.0) {
        return (len(p.0 - c.0, p.1 - c.1) - r).abs();
    }
    let end = |a: f32| {
        let (s, cos) = a.to_radians().sin_cos();
        len(p.0 - c.0 - r * cos, p.1 - c.1 - r * s)
    };
    end(from).min(end(to))
}

fn rect_distance(p: P, [x, y, w, h]: [f32; 4], r: f32) -> f32 {
    let qx = (p.0 - x - w / 2.0).abs() - w / 2.0 + r;
    let qy = (p.1 - y - h / 2.0).abs() - h / 2.0 + r;
    len(qx.max(0.0), qy.max(0.0)) + qx.max(qy).min(0.0) - r
}

fn poly_distance(p: P, points: &[P]) -> f32 {
    let mut d = f32::MAX;
    let mut inside = false;
    let mut b = points[points.len() - 1];
    for &a in points {
        d = d.min(line_distance(p, a, b));
        if (a.1 > p.1) != (b.1 > p.1) && p.0 < (b.0 - a.0) * (p.1 - a.1) / (b.1 - a.1) + a.0 {
            inside = !inside;
        }
        b = a;
    }
    if inside {
        -d
    } else {
        d
    }
}

/// The crescent: the disc of the outer arc less the disc that bites it.
fn moon_distance(p: P) -> f32 {
    const OUTER: (P, f32) = ((9.335, 9.14), 6.3);
    const BITE: (P, f32) = ((13.213, 7.381), 5.4);
    let angle = |c: P, q: P| (q.1 - c.1).atan2(q.0 - c.0).to_degrees();
    let (top, low) = ((10.2, 2.9), (14.6, 12.6));
    let outer = arc_distance(
        p,
        OUTER.0,
        OUTER.1,
        angle(OUTER.0, low),
        angle(OUTER.0, top),
    );
    let bite = arc_distance(p, BITE.0, BITE.1, angle(BITE.0, low), angle(BITE.0, top));
    let edge = outer.min(bite);
    let inside = len(p.0 - OUTER.0 .0, p.1 - OUTER.0 .1) < OUTER.1
        && len(p.0 - BITE.0 .0, p.1 - BITE.0 .1) > BITE.1;
    if inside {
        -edge
    } else {
        edge
    }
}

impl Shape {
    fn distance(&self, p: P) -> f32 {
        match *self {
            Shape::Disc(c, r) => len(p.0 - c.0, p.1 - c.1) - r,
            Shape::Line(a, b, w) => line_distance(p, a, b) - w / 2.0,
            Shape::Arc(c, r, from, to, w) => arc_distance(p, c, r, from, to) - w / 2.0,
            Shape::Rect(rect, r) => rect_distance(p, rect, r),
            Shape::Frame(rect, r, w) => rect_distance(p, rect, r).abs() - w / 2.0,
            Shape::Fill(rect, r, top) => rect_distance(p, rect, r).max(top - p.1),
            Shape::Poly(points, w) => poly_distance(p, points) - w / 2.0,
            Shape::Path(points, w) => {
                let segments = points.windows(2);
                let d = segments.map(|s| line_distance(p, s[0], s[1]));
                d.fold(f32::MAX, f32::min) - w / 2.0
            }
            Shape::Moon => moon_distance(p) - 0.7,
        }
    }
}

/// One step of a drawing, in order.
#[derive(Clone, Copy, Debug)]
enum Op {
    Paint(Shape, f32),
    /// Take away what lies under the shape.
    Cut(Shape, f32),
    /// The kept font glyph, its ink centred on the box.
    Glyph(&'static str),
    /// Fade all that is drawn so far as one, so overlaps do not show.
    Fade(f32),
}

const CONE: &[P] = &[
    (1.6, 6.8),
    (3.4, 6.8),
    (7.0, 3.6),
    (7.0, 14.4),
    (3.4, 11.2),
    (1.6, 11.2),
];

const RUNE: &[P] = &[
    (5.0, 5.4),
    (13.0, 12.6),
    (9.0, 16.0),
    (9.0, 2.0),
    (13.0, 5.4),
    (5.0, 12.6),
];

/// The wires from the network sign's upper box to its lower two.
const BUS: &[P] = &[(4.2, 11.8), (4.2, 9.0), (13.8, 9.0), (13.8, 11.8)];

/// How much wider than a stroke the gap cut around the slash and "!" is.
const GAP: f32 = 4.4;

impl Kind {
    /// Where the drawing is moved so that its full stage's ink is centred in
    /// the box. One offset for all stages, so nothing shifts between them.
    fn offset(self) -> P {
        match self {
            Kind::Wifi => (0.0, -0.6),
            Kind::Sound => (-0.2, 0.0),
            Kind::Mic => (0.0, -0.3),
            Kind::Monitor => (0.0, -0.1),
            Kind::Moon => (0.18, -0.14),
            Kind::Sun | Kind::Ethernet | Kind::Bluetooth | Kind::Bell => (0.0, 0.0),
        }
    }
}

fn ops(mark: Mark) -> Vec<Op> {
    use Op::{Cut, Fade, Glyph, Paint};
    let p = mark.pose;
    let lit = |i: usize| UNLIT + (1.0 - UNLIT) * p.lit[i];
    let mut ops = Vec::with_capacity(16);
    match mark.kind {
        Kind::Wifi => {
            let c = (9.0, 13.8);
            ops.push(Paint(Shape::Disc(c, 1.9), p.body * lit(0)));
            for (i, r) in [(1, 5.0), (2, 9.4)] {
                ops.push(Paint(
                    Shape::Arc(c, r, -140.0, -40.0, LINE),
                    p.body * lit(i),
                ));
            }
        }
        Kind::Sound => {
            ops.push(Paint(Shape::Poly(CONE, LINE), 1.0));
            for (i, r) in [3.8, 6.8, 9.8].into_iter().enumerate() {
                ops.push(Paint(Shape::Arc((7.0, 9.0), r, -42.0, 42.0, LINE), lit(i)));
            }
        }
        Kind::Mic => {
            let capsule = [5.6, 1.0, 6.8, 11.0];
            ops.push(Paint(Shape::Rect(capsule, 3.4), UNLIT));
            if p.level > 0.0 {
                ops.push(Paint(Shape::Fill(capsule, 3.4, 12.0 - p.level), 1.0));
            }
            ops.extend(
                [
                    Shape::Line((3.4, 8.2), (3.4, 8.8), LINE),
                    Shape::Arc((9.0, 8.8), 5.6, 0.0, 180.0, LINE),
                    Shape::Line((14.6, 8.8), (14.6, 8.2), LINE),
                    Shape::Line((9.0, 14.6), (9.0, 16.6), LINE),
                    Shape::Line((6.0, 16.7), (12.0, 16.7), LINE),
                ]
                .map(|s| Paint(s, 1.0)),
            );
        }
        Kind::Monitor => {
            ops.push(Paint(Shape::Frame([1.4, 2.0, 15.2, 11.0], 1.8, LINE), 1.0));
            ops.push(Paint(Shape::Rect([3.6, 4.2, 10.8, 6.6], 0.6), UNLIT));
            ops.push(Paint(
                Shape::Rect([3.6, 10.8 - p.level, 10.8, p.level], 0.6),
                1.0,
            ));
            ops.push(Paint(Shape::Line((9.0, 13.4), (9.0, 15.8), LINE), 1.0));
            ops.push(Paint(Shape::Line((5.8, 16.2), (12.2, 16.2), LINE), 1.0));
        }
        Kind::Sun => {
            ops.push(Paint(Shape::Disc((9.0, 9.0), 3.4), 1.0));
            for i in 0..8 {
                let (s, c) = (i as f32 * 45.0).to_radians().sin_cos();
                let at = |r: f32| (9.0 + r * c, 9.0 + r * s);
                ops.push(Paint(Shape::Line(at(6.0), at(7.6), LINE), 1.0));
            }
        }
        Kind::Moon => ops.push(Paint(Shape::Moon, 1.0)),
        Kind::Ethernet => {
            for [x, y] in [[5.7, 1.2], [0.9, 11.6], [10.5, 11.6]] {
                ops.push(Paint(Shape::Rect([x, y, 6.6, 5.2], 1.2), 1.0));
            }
            ops.push(Paint(Shape::Line((9.0, 6.4), (9.0, 9.0), LINE), 1.0));
            ops.push(Paint(Shape::Path(BUS, LINE), 1.0));
            ops.push(Fade(p.body));
        }
        Kind::Bell => ops.push(Glyph(glyph::NOTIFICATIONS)),
        Kind::Bluetooth => {
            ops.push(Paint(Shape::Path(RUNE, LINE), 1.0));
            ops.push(Fade(p.body));
            for (x, a) in [(1.6, p.dots[0]), (16.4, p.dots[1])] {
                ops.push(Paint(Shape::Disc((x, 9.0), 1.3), a));
            }
        }
    }
    if p.slash > 0.0 {
        let a = (2.5, 2.5);
        let end = 2.5 + 13.0 * p.slash.min(1.0);
        // A gap would cut away the rune's stroke, which the slash runs along.
        if mark.kind != Kind::Bluetooth {
            ops.push(Cut(Shape::Line(a, (end, end), GAP), 1.0));
        }
        ops.push(Paint(Shape::Line(a, (end, end), LINE), 1.0));
    }
    if p.bang > 0.0 {
        let marks = [((15.6, 10.0), (15.6, 13.0)), ((15.6, 16.2), (15.6, 16.21))];
        for (a, b) in marks {
            ops.push(Cut(Shape::Line(a, b, GAP), p.bang));
        }
        for (a, b) in marks {
            ops.push(Paint(Shape::Line(a, b, LINE), p.bang));
        }
    }
    ops
}

// ---------------------------------------------------------------------------
// Drawing
// ---------------------------------------------------------------------------

/// The pixels a mark at `size` centred on `rect` can touch.
/// `dx` shifts the centre; only what would lie left of the buffer is cut.
pub fn bounds(rect: Rect, size: f32, dx: i32) -> Rect {
    // The box, with room for round ends at its edges.
    let half = size * BOX * 0.62;
    let cx = rect.x as f32 + rect.w as f32 / 2.0 + dx as f32;
    let cy = rect.y as f32 + rect.h as f32 / 2.0;
    let x = (cx - half).floor().max(0.0);
    let y = (cy - half).floor().max(0.0);
    Rect::new(
        x as u32,
        y as u32,
        ((cx + half).ceil() - x).max(0.0) as u32,
        ((cy + half).ceil() - y).max(0.0) as u32,
    )
}

/// The coverage of `mark` at `size` px, centred on (`cx`, `cy`), over the
/// pixels of `area`.
fn coverage(fonts: &FontSet, mark: Mark, cx: f32, cy: f32, size: f32, area: Rect) -> Vec<f32> {
    let (w, h) = (area.w as usize, area.h as usize);
    let mut plane = vec![0.0f32; w * h];
    let k = size * BOX / 18.0;
    let (ox, oy) = mark.kind.offset();
    // The pixel position of the box's origin.
    let (left, top) = (cx + (ox - 9.0) * k, cy + (oy - 9.0) * k);
    for op in ops(mark) {
        let (shape, alpha, cut) = match op {
            Op::Paint(s, a) => (s, a, false),
            Op::Cut(s, a) => (s, a, true),
            Op::Fade(a) => {
                plane.iter_mut().for_each(|p| *p *= a);
                continue;
            }
            Op::Glyph(g) => {
                let Some(ch) = g.chars().next() else { continue };
                let Some((gw, gh, cov)) = fonts.glyph_coverage(Family::Mono, ch, size) else {
                    continue;
                };
                let gx = (cx - gw as f32 / 2.0).round() as i32 - area.x as i32;
                let gy = (cy - gh as f32 / 2.0).round() as i32 - area.y as i32;
                for j in 0..gh as i32 {
                    for i in 0..gw as i32 {
                        let (x, y) = (gx + i, gy + j);
                        if x >= 0 && y >= 0 && (x as usize) < w && (y as usize) < h {
                            let a = cov[(j * gw as i32 + i) as usize] as f32 / 255.0;
                            let p = &mut plane[y as usize * w + x as usize];
                            *p += a * (1.0 - *p);
                        }
                    }
                }
                continue;
            }
        };
        if alpha <= 0.0 {
            continue;
        }
        for y in 0..h {
            let v = ((area.y as usize + y) as f32 + 0.5 - top) / k;
            for x in 0..w {
                let u = ((area.x as usize + x) as f32 + 0.5 - left) / k;
                let c = (0.5 - shape.distance((u, v)) * k).clamp(0.0, 1.0) * alpha;
                if c <= 0.0 {
                    continue;
                }
                let p = &mut plane[y * w + x];
                if cut {
                    *p *= 1.0 - c;
                } else {
                    *p += c * (1.0 - *p);
                }
            }
        }
    }
    plane
}

/// Draw `mark` in `color`, centred on `rect`'s centre shifted by `dx`, at the
/// buffer's own resolution (`rect` and `size` are in its pixels).
pub fn draw(
    fonts: &FontSet,
    buf: &mut Buf,
    mark: Mark,
    rect: Rect,
    dx: i32,
    size: f32,
    color: Rgba,
) {
    let area = bounds(rect, size, dx);
    let cx = rect.x as f32 + rect.w as f32 / 2.0 + dx as f32;
    let cy = rect.y as f32 + rect.h as f32 / 2.0;
    let plane = coverage(fonts, mark, cx, cy, size, area);
    let src = premul(color);
    for y in 0..area.h {
        for x in 0..area.w {
            let c = (plane[(y * area.w + x) as usize] * 255.0).round() as u8;
            let (px, py) = (area.x + x, area.y + y);
            if c != 0 && px < buf.w && py < buf.h {
                // Plain alpha, as the design page draws: in linear light the
                // unlit parts would come out far from their 28 %.
                buf.blend_cov(px, py, src, c);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::render::font::Painter;

    fn fonts() -> FontSet {
        let first = |list: &[&str]| {
            list.iter()
                .find_map(|p| Painter::new(p).ok())
                .expect("a test font")
        };
        FontSet::new(
            first(crate::config::MONO_FONTS),
            first(crate::config::SANS_FONTS),
        )
    }

    /// Every stage of every icon.
    fn stages() -> Vec<(String, Mark)> {
        let mut out = Vec::new();
        for s in [
            Wifi::Off,
            Wifi::NotConnected,
            Wifi::Joining(0),
            Wifi::Joining(1),
            Wifi::Joining(2),
            Wifi::Weak,
            Wifi::Fair,
            Wifi::Full,
        ] {
            out.push((format!("wifi {s:?}"), Mark::wifi(s)));
        }
        for s in [Level::Muted, Level::Zero, Level::Low, Level::Mid, Level::High] {
            out.push((format!("sound {s:?}"), Mark::sound(s)));
            out.push((format!("mic {s:?}"), Mark::mic(s)));
        }
        for s in [Screen::Low, Screen::Mid, Screen::High] {
            out.push((format!("monitor {s:?}"), Mark::monitor(s)));
        }
        for s in [Bt::Off, Bt::On, Bt::Joining(0), Bt::Connected] {
            out.push((format!("bluetooth {s:?}"), Mark::bluetooth(s)));
        }
        out.push(("ethernet".into(), Mark::ethernet(true)));
        out.push(("ethernet lost".into(), Mark::ethernet(false)));
        out.push(("bell".into(), Mark::bell(false)));
        out.push(("bell dnd".into(), Mark::bell(true)));
        out.push(("moon".into(), Mark::moon()));
        out.push(("sun".into(), Mark::sun()));
        out
    }

    /// The centre of what a mark draws, and that it stays inside its bounds.
    fn ink_centre(fonts: &FontSet, mark: Mark, scale: f32) -> (f32, f32) {
        let side = (32.0 * scale).round() as u32;
        let rect = Rect::new(0, 0, side, side);
        let size = 17.0 * scale;
        let c = side as f32 / 2.0;
        let plane = coverage(fonts, mark, c, c, size, rect);
        let inside = bounds(rect, size, 0);
        let (mut x0, mut y0, mut x1, mut y1) = (side, side, 0, 0);
        for y in 0..side {
            for x in 0..side {
                if plane[(y * side + x) as usize] < 0.5 / 255.0 {
                    continue;
                }
                assert!(
                    x >= inside.x && x < inside.right() && y >= inside.y && y < inside.bottom(),
                    "{mark:?} draws outside its bounds at {x},{y}"
                );
                (x0, y0) = (x0.min(x), y0.min(y));
                (x1, y1) = (x1.max(x + 1), y1.max(y + 1));
            }
        }
        ((x0 + x1) as f32 / 2.0, (y0 + y1) as f32 / 2.0)
    }

    #[test]
    fn every_full_mark_is_centred_at_every_scale() {
        let fonts = fonts();
        let full = [
            Mark::wifi(Wifi::Full),
            Mark::sound(Level::High),
            Mark::mic(Level::High),
            Mark::monitor(Screen::High),
            Mark::bluetooth(Bt::On),
            Mark::bluetooth(Bt::Connected),
            Mark::ethernet(true),
            Mark::bell(false),
            Mark::moon(),
            Mark::sun(),
        ];
        for scale in [1.0, 1.5, 2.0] {
            let c = (32.0f32 * scale).round() / 2.0;
            for mark in full {
                let (x, y) = ink_centre(&fonts, mark, scale);
                assert!(
                    (x - c).abs() <= 0.5 + 1e-3 && (y - c).abs() <= 0.5 + 1e-3,
                    "{mark:?} at {scale}: ink ({x}, {y}) vs {c}"
                );
            }
            // Every stage is inside its bounds.
            for (_, mark) in stages() {
                ink_centre(&fonts, mark, scale);
            }
        }
    }

    #[test]
    fn stages_of_one_icon_differ_and_no_body_moves() {
        let fonts = fonts();
        let area = Rect::new(0, 0, 32, 32);
        let drawn = |m| coverage(&fonts, m, 16.0, 16.0, 17.0, area);
        let all = stages();
        for (i, (an, a)) in all.iter().enumerate() {
            for (bn, b) in &all[i + 1..] {
                let same_look = *a == *b;
                if a.kind == b.kind && !same_look {
                    assert_ne!(drawn(*a), drawn(*b), "{an} looks like {bn}");
                }
            }
        }
        // The body is where it was in every stage: the offset is the kind's.
        for kind in [Kind::Wifi, Kind::Sound, Kind::Mic, Kind::Monitor] {
            let body = |m: &Mark| format!("{:?}", &ops(*m)[..1]);
            let mut of_kind = all.iter().filter(|(_, m)| m.kind == kind);
            let first = body(&of_kind.next().unwrap().1);
            for (name, m) in of_kind {
                let shape = |s: &str| s.rsplit_once(',').unwrap().0.to_string();
                assert_eq!(shape(&body(m)), shape(&first), "{name}");
            }
        }
    }

    #[test]
    fn steps_drop_back_only_past_their_margin() {
        let (w, fall) = WIFI_STEPS;
        assert_eq!(stepped(0, 39, &w, fall), 0);
        assert_eq!(stepped(0, 40, &w, fall), 1);
        assert_eq!(stepped(1, 35, &w, fall), 1);
        assert_eq!(stepped(1, 34, &w, fall), 0);
        assert_eq!(stepped(2, 60, &w, fall), 2);
        assert_eq!(stepped(2, 59, &w, fall), 1);
        assert_eq!(stepped(2, 0, &w, fall), 0);
        let (l, fall) = LEVEL_STEPS;
        assert_eq!(stepped(0, 34, &l, fall), 1);
        assert_eq!(stepped(1, 32, &l, fall), 1);
        assert_eq!(stepped(1, 31, &l, fall), 0);
        assert_eq!(stepped(1, 67, &l, fall), 2);
        assert_eq!(stepped(2, 65, &l, fall), 2);
        assert_eq!(stepped(2, 64, &l, fall), 1);
        assert_eq!(level_stage(2, 0, false), Level::Zero);
        assert_eq!(level_stage(2, 80, true), Level::Muted);
        // A list row has no history.
        assert_eq!(network_mark(39), Mark::wifi(Wifi::Weak));
        assert_eq!(network_mark(64), Mark::wifi(Wifi::Fair));
        assert_eq!(network_mark(65), Mark::wifi(Wifi::Full));
    }

    fn inputs() -> Inputs {
        Inputs {
            net: NetInput {
                known: true,
                powered: true,
                wired: false,
                connected: true,
                joining: false,
                signal: 80,
            },
            volume: 80,
            mic_volume: 80,
            brightness: Some(80),
            bt_powered: true,
            ..Inputs::default()
        }
    }

    #[test]
    fn live_icons_follow_the_values_with_their_history() {
        let mut live = Live::default();
        let mut i = inputs();
        live.sync(i, 0, true);
        // The first read is there at once.
        assert!(!live.morphing());
        assert_eq!(live.network(), Mark::wifi(Wifi::Full));
        assert_eq!(live.sound(), Mark::sound(Level::High));
        i.net.signal = 61;
        i.volume = 65;
        live.sync(i, 0, false);
        assert_eq!(live.network(), Mark::wifi(Wifi::Full));
        assert_eq!(live.sound(), Mark::sound(Level::High));
        i.net.signal = 59;
        i.volume = 64;
        live.sync(i, 0, false);
        assert_eq!(live.network(), Mark::wifi(Wifi::Fair));
        assert_eq!(live.sound(), Mark::sound(Level::Mid));
        // Connected but not read yet keeps the fan.
        i.net.signal = 0;
        live.sync(i, 0, false);
        assert_eq!(live.network(), Mark::wifi(Wifi::Fair));
        i.net.connected = false;
        live.sync(i, 0, false);
        assert_eq!(live.network(), Mark::wifi(Wifi::NotConnected));
        i.net.powered = false;
        live.sync(i, 0, false);
        assert_eq!(live.network(), Mark::wifi(Wifi::Off));
        i.net.wired = true;
        i.net.connected = true;
        live.sync(i, 0, true);
        assert_eq!(live.network(), Mark::ethernet(true));
        assert!(!live.morphing(), "a change of drawing does not morph");
    }

    #[test]
    fn a_change_morphs_and_then_rests() {
        let mut live = Live::default();
        let mut i = inputs();
        live.sync(i, 0, true);
        assert!(!live.step(0.016, 0, true).any);
        i.muted = true;
        live.sync(i, 0, true);
        assert!(live.morphing());
        assert!(live.step(MORPH / 2.0, 90, true).any);
        let half = live.sound().pose;
        assert!(half.slash > 0.0 && half.slash < 1.0, "{half:?}");
        assert!(half.lit[0] > 0.0 && half.lit[0] < 1.0, "{half:?}");
        assert!(live.step(MORPH, 180, true).any);
        assert_eq!(live.sound(), Mark::sound(Level::Muted));
        assert!(!live.morphing());
        assert!(!live.step(0.016, 200, true).any);
        assert_eq!(live.next_step_in(200, true), None);
        // With motion off it is there at once.
        i.muted = false;
        live.sync(i, 200, false);
        assert_eq!(live.sound(), Mark::sound(Level::High));
        assert!(!live.morphing());
    }

    #[test]
    fn connecting_steps_only_while_connecting() {
        let mut live = Live::default();
        let mut i = inputs();
        i.net.connected = false;
        i.net.joining = true;
        live.sync(i, 600, true);
        assert_eq!(live.network(), Mark::wifi(Wifi::Joining(2)));
        assert_eq!(live.next_step_in(650, true), Some(250));
        assert!(!live.step(0.02, 700, true).any);
        assert!(live.step(0.02, 900, true).any);
        live.step(1.0, 900, true);
        assert_eq!(live.network(), Mark::wifi(Wifi::Joining(0)));
        // Motion off holds it still and asks for no wakeups.
        assert_eq!(live.next_step_in(950, false), None);
        assert!(!live.step(0.02, 1500, false).any);
        i.net.joining = false;
        i.net.connected = true;
        live.sync(i, 1500, false);
        assert_eq!(live.next_step_in(1500, true), None);
    }

    /// `mark` drawn in `ink` over `ground`, in a `w`×32 buffer.
    fn drawn(fonts: &FontSet, mark: Mark, rect: Rect, dx: i32, ink: u8, ground: u8) -> Vec<u8> {
        let mut px = vec![0xff00_0000 | u32::from(ground) * 0x01_0101; 64 * 32];
        let mut buf = Buf::new(&mut px, 64, 32, 64);
        draw(fonts, &mut buf, mark, rect, dx, 17.0, [ink, ink, ink, 255]);
        px.iter().map(|p| (p & 0xff) as u8).collect()
    }

    #[test]
    fn unlit_parts_are_plain_alpha_on_dark_and_light() {
        let fonts = fonts();
        // The monitor's screen above its lit band, a solid unlit area.
        let mark = Mark::monitor(Screen::Low);
        let rect = Rect::new(0, 0, 32, 32);
        let at = 13 * 64 + 16;
        for (ink, ground) in [(255, 0), (0, 255), (211, 30)] {
            let want = f32::from(ground) + (f32::from(ink) - f32::from(ground)) * UNLIT;
            let got = drawn(&fonts, mark, rect, 0, ink, ground)[at];
            assert!(
                (f32::from(got) - want).abs() <= 2.0,
                "{ink} on {ground}: {got}, not {want}"
            );
        }
    }

    #[test]
    fn a_mark_slid_past_the_left_edge_keeps_what_is_still_on_screen() {
        let fonts = fonts();
        let mark = Mark::wifi(Wifi::Full);
        let whole = drawn(&fonts, mark, Rect::new(16, 0, 32, 32), 0, 255, 0);
        for off in [1, 8, 16] {
            // As `shift_x` carries a box `off` past the edge: its centre in dx.
            let cut = drawn(&fonts, mark, Rect::new(0, 0, 0, 32), 16 - off, 255, 0);
            let shift = 16 + off as usize;
            for y in 0..32 {
                for x in 0..64 - shift {
                    assert_eq!(cut[y * 64 + x], whole[y * 64 + x + shift], "{off}: {x},{y}");
                }
            }
        }
    }

    #[test]
    fn only_the_icons_the_bar_shows_move_the_bar() {
        let inputs = Inputs {
            net: NetInput {
                known: true,
                powered: true,
                connected: true,
                signal: 80,
                ..NetInput::default()
            },
            volume: 50,
            mic_volume: 50,
            brightness: Some(50),
            bt_powered: true,
            ..Inputs::default()
        };
        let moved = |change: fn(&mut Inputs)| {
            let mut live = Live::default();
            live.sync(inputs, 0, true);
            let mut next = inputs;
            change(&mut next);
            live.sync(next, 0, true);
            live.step(MORPH / 2.0, 0, true)
        };
        let elsewhere = Moved {
            any: true,
            bar: false,
        };
        assert_eq!(moved(|i| i.mic_muted = true), elsewhere);
        assert_eq!(moved(|i| i.brightness = Some(100)), elsewhere);
        assert_eq!(moved(|i| i.dnd = true), elsewhere);
        assert_eq!(moved(|i| i.bt_connected = true), elsewhere);
        assert!(moved(|i| i.muted = true).bar);
        assert!(moved(|i| i.net.powered = false).bar);

        // A later "connecting" step of Bluetooth is not the bar's either.
        let mut live = Live::default();
        let joining = Inputs {
            bt_joining: true,
            ..inputs
        };
        live.sync(joining, 0, true);
        assert_eq!(live.step(0.02, JOIN_STEP_MS, true), elsewhere);
    }
}
