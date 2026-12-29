//! The visual effects. A scene is a [`Look`] (how the previous picture moves, fades and is
//! coloured) plus the lines and dots it draws from the music each frame. Looks can be blended,
//! so changing scene melts one picture into the next.

use std::f32::consts::{PI, TAU};

use bytemuck::{Pod, Zeroable};

use crate::analysis::{Analysis, N, reach};
use crate::gpu::Frame;
use crate::style::{Colors, Ink, Motion};

/// Matches `Look` in shader.wgsl.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct Look {
    /// Growth, turn and centre swirl of the old picture per 1/60 s.
    pub zoom: f32,
    pub rotate: f32,
    pub swirl: f32,
    pub decay: f32,
    pub drift: [f32; 2],
    pub warp: f32,
    pub warp_scale: f32,
    pub fade: f32,
    pub blur: f32,
    /// Upward draught and fuel along the bottom, for fire and haze.
    pub rise: f32,
    pub fuel: f32,
    /// 0 shows the drawn colours, 1 maps brightness through the palette.
    pub palette_mix: f32,
    pub palette_bands: f32,
    pub gain: f32,
    pub fold: f32,
    pub bars: f32,
    /// 1 lets the palette drift and wrap around, 0 pins it from dark to bright.
    pub cycling: f32,
    pub vignette: f32,
    pub hole: f32,
    /// How often the palette repeats from left to right.
    pub across: f32,
    /// 0 colours the bars with the three below, 1 with the palette: upwards, or with `bar_across`
    /// from left to right.
    pub bar_mix: f32,
    pub bar_across: f32,
    pub pad: f32,
    pub palette: [[f32; 4]; 5],
    pub bar_low: [f32; 4],
    pub bar_high: [f32; 4],
    pub bar_peak: [f32; 4],
}

impl Look {
    const fn base() -> Self {
        Self {
            zoom: 1.0,
            rotate: 0.0,
            swirl: 0.0,
            decay: 0.96,
            drift: [0.0; 2],
            warp: 0.0,
            warp_scale: 3.0,
            fade: 0.0015,
            blur: 0.05,
            rise: 0.0,
            fuel: 0.0,
            palette_mix: 0.0,
            palette_bands: 1.0,
            gain: 1.4,
            fold: 0.0,
            bars: 0.0,
            cycling: 1.0,
            vignette: 0.25,
            hole: 0.0,
            across: 0.0,
            bar_mix: 0.0,
            bar_across: 0.0,
            pad: 0.0,
            palette: [[0.0; 4]; 5],
            bar_low: [0.0; 4],
            bar_high: [0.0; 4],
            bar_peak: [0.0; 4],
        }
    }

    fn blend(&self, to: &Look, t: f32) -> Look {
        const FLOATS: usize = size_of::<Look>() / 4;
        let a: &[f32; FLOATS] = bytemuck::cast_ref(self);
        let b: &[f32; FLOATS] = bytemuck::cast_ref(to);
        let mixed: [f32; FLOATS] = std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t);
        bytemuck::cast(mixed)
    }
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct Vertex {
    at: [f32; 2],
    local: [f32; 2],
    half_length: f32,
    color: [f32; 3],
}

/// Collects lines and dots. y runs -1..1 upwards, x is -aspect..aspect.
struct Pen<'a> {
    out: &'a mut Vec<Vertex>,
    /// Fades the strokes of a scene that is coming or going.
    strength: f32,
}

type P = [f32; 2];
pub type Rgb = [f32; 3];

impl Pen<'_> {
    fn line(&mut self, a: P, b: P, radius: f32, color: Rgb) {
        let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
        let length = (dx * dx + dy * dy).sqrt();
        let (ux, uy) = if length > 1e-6 { (dx / length, dy / length) } else { (1.0, 0.0) };
        let half = length * 0.5 / radius;
        let mid = [(a[0] + b[0]) * 0.5, (a[1] + b[1]) * 0.5];
        let color = color.map(|c| c * self.strength);
        let corner = |x: f32, y: f32| {
            let along = x * (half + 1.0);
            Vertex {
                at: [mid[0] + (ux * along - uy * y) * radius, mid[1] + (uy * along + ux * y) * radius],
                local: [along, y],
                half_length: half,
                color,
            }
        };
        let [a, b, c, d] = [corner(-1.0, -1.0), corner(1.0, -1.0), corner(1.0, 1.0), corner(-1.0, 1.0)];
        self.out.extend([a, b, c, a, c, d]);
    }

    fn dot(&mut self, at: P, radius: f32, color: Rgb) {
        self.line(at, at, radius, color);
    }

    fn path(&mut self, points: impl Iterator<Item = (P, Rgb)>, radius: f32) {
        let mut last: Option<P> = None;
        for (p, color) in points {
            if let Some(from) = last {
                self.line(from, p, radius, color);
            }
            last = Some(p);
        }
    }
}

const fn rgb(hex: u32) -> [f32; 4] {
    [
        ((hex >> 16) & 255) as f32 / 255.0,
        ((hex >> 8) & 255) as f32 / 255.0,
        (hex & 255) as f32 / 255.0,
        1.0,
    ]
}

const fn palette(stops: [u32; 5]) -> [[f32; 4]; 5] {
    [rgb(stops[0]), rgb(stops[1]), rgb(stops[2]), rgb(stops[3]), rgb(stops[4])]
}

fn polar(angle: f32, r: f32) -> P {
    [angle.cos() * r, angle.sin() * r]
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Serialize, serde::Deserialize)]
pub enum Scene {
    Equalizer,
    Haze,
    Bonfire,
    Waveform,
    Loops,
    Tunnel,
    Mirrors,
    Whirlpool,
    Orbits,
    Vines,
    SoftLights,
    Fireflies,
    Starburst,
    Waterfall,
    Vectorscope,
    Epicycles,
    Spirograph,
    Sunflower,
    Attractor,
}

/// Menu groups.
pub const GROUPS: [(&str, &[Scene]); 5] = [
    ("Levels", &[Scene::Equalizer, Scene::Haze, Scene::Bonfire, Scene::Waveform, Scene::Waterfall]),
    ("Loops", &[Scene::Loops]),
    (
        "Curves",
        &[Scene::Vectorscope, Scene::Epicycles, Scene::Spirograph, Scene::Sunflower, Scene::Attractor],
    ),
    (
        "Patterns",
        &[Scene::Tunnel, Scene::Mirrors, Scene::Whirlpool, Scene::Orbits, Scene::Vines],
    ),
    ("Drifting", &[Scene::SoftLights, Scene::Fireflies, Scene::Starburst]),
];

pub fn all() -> impl Iterator<Item = Scene> {
    GROUPS.iter().flat_map(|(_, scenes)| scenes.iter().copied())
}

impl Scene {
    pub fn name(self) -> &'static str {
        match self {
            Scene::Equalizer => "Equalizer",
            Scene::Haze => "Blue haze",
            Scene::Bonfire => "Bonfire",
            Scene::Waveform => "Waveform",
            Scene::Loops => "Loops",
            Scene::Tunnel => "Tunnel",
            Scene::Mirrors => "Mirrors",
            Scene::Whirlpool => "Whirlpool",
            Scene::Orbits => "Orbits",
            Scene::Vines => "Vines",
            Scene::SoftLights => "Soft lights",
            Scene::Fireflies => "Fireflies",
            Scene::Starburst => "Starburst",
            Scene::Waterfall => "Waterfall",
            Scene::Vectorscope => "Vectorscope",
            Scene::Epicycles => "Epicycles",
            Scene::Spirograph => "Spirograph",
            Scene::Sunflower => "Sunflower",
            Scene::Attractor => "Attractor",
        }
    }

    fn look(self, a: &Analysis, s: &State) -> Look {
        let t = s.flow;
        let base = Look::base();
        match self {
            Scene::Equalizer => Look {
                decay: 0.8,
                bars: 1.0,
                vignette: 0.0,
                bar_low: rgb(0x0a7d1c),
                bar_high: rgb(0xb8ff4a),
                bar_peak: rgb(0xcfe8ff),
                ..base
            },
            Scene::Haze => Look {
                decay: 0.982,
                fade: 0.0022,
                blur: 0.22,
                rise: 0.0065,
                fuel: 0.8,
                bars: 1.0,
                cycling: 0.0,
                palette_mix: 1.0,
                palette_bands: 1.0,
                gain: 1.0,
                vignette: 0.0,
                palette: palette([0x02101f, 0x0b4a86, 0x2f9bd8, 0xa9e6ff, 0xf2fdff]),
                bar_low: rgb(0x0a3f9c),
                bar_high: rgb(0x7fdcff),
                bar_peak: rgb(0xeafaff),
                ..base
            },
            Scene::Bonfire => Look {
                decay: 0.972,
                fade: 0.0052,
                blur: 0.14,
                rise: 0.0165,
                fuel: 1.5,
                cycling: 0.0,
                palette_mix: 1.0,
                palette_bands: 0.95,
                gain: 1.5,
                vignette: 0.0,
                palette: palette([0x240000, 0xb01800, 0xff6a00, 0xffc62e, 0xfffbd0]),
                ..base
            },
            Scene::Waveform => Look { decay: 0.62, blur: 0.0, gain: 2.2, vignette: 0.0, ..base },
            Scene::Loops => Look {
                zoom: 1.006 + 0.010 * a.bass + s.morph[0] * 0.006,
                rotate: s.morph[1] * 0.012,
                swirl: s.morph[2] * 0.045,
                decay: 0.968,
                fade: 0.0012,
                warp: 0.0012 + 0.002 * s.morph[3].abs(),
                warp_scale: 2.6,
                gain: 2.5,
                ..base
            },
            Scene::Tunnel => Look {
                zoom: 1.014 + 0.012 * a.bass,
                rotate: 0.007 + 0.008 * (t * 0.21).sin(),
                swirl: 0.035 * (t * 0.13).sin(),
                decay: 0.980,
                fade: 0.0020,
                blur: 0.10,
                palette_mix: 1.0,
                palette_bands: 1.7,
                gain: 1.5,
                palette: palette([0x10003a, 0x5a16c8, 0xff2f9e, 0xffb13d, 0x24d6ff]),
                ..base
            },
            Scene::Mirrors => Look {
                zoom: 1.007 + 0.008 * a.bass,
                rotate: 0.010 * (t * 0.17).sin(),
                warp: 0.0022,
                warp_scale: 3.4,
                decay: 0.976,
                fade: 0.0015,
                fold: 1.0,
                palette_mix: 0.45,
                palette_bands: 1.4,
                gain: 1.6,
                palette: palette([0x001a4d, 0x00b7a8, 0xffe14a, 0xff4f5e, 0x7a2bff]),
                ..base
            },
            Scene::Whirlpool => Look {
                zoom: 0.983 - 0.006 * a.bass,
                rotate: 0.006,
                swirl: 0.055 + 0.02 * a.beat,
                decay: 0.986,
                fade: 0.0008,
                blur: 0.16,
                hole: 1.0,
                palette_mix: 1.0,
                palette_bands: 1.1,
                gain: 1.5,
                vignette: 0.45,
                palette: palette([0x0b0218, 0x4a1a9e, 0xe8441e, 0xffb347, 0xfff4d6]),
                ..base
            },
            Scene::Orbits => Look {
                zoom: 1.004 + 0.004 * a.bass,
                rotate: -0.005 + 0.006 * (t * 0.11).cos(),
                warp: 0.0016,
                warp_scale: 2.0,
                decay: 0.980,
                fade: 0.0010,
                gain: 2.3,
                ..base
            },
            Scene::Vines => Look {
                zoom: 1.010,
                rotate: 0.004 * (t * 0.19).sin(),
                warp: 0.0055 + 0.002 * a.mid,
                warp_scale: 2.2 + (t * 0.09).sin(),
                decay: 0.982,
                fade: 0.0016,
                palette_mix: 1.0,
                palette_bands: 2.1,
                gain: 1.3,
                palette: palette([0x001a06, 0x0b7a1e, 0x9dff2a, 0x0c5a4a, 0xe6ff7a]),
                ..base
            },
            Scene::SoftLights => Look {
                zoom: 1.0015,
                rotate: 0.0015,
                warp: 0.0048,
                warp_scale: 1.7,
                decay: 0.990,
                fade: 0.0004,
                blur: 0.35,
                palette_mix: 0.5,
                palette_bands: 0.9,
                gain: 2.6,
                vignette: 0.55,
                palette: palette([0x04103a, 0x1c4fb8, 0x36c5c9, 0x9a7bff, 0xf5a8e0]),
                ..base
            },
            Scene::Fireflies => Look {
                zoom: 1.002,
                rotate: 0.0012,
                decay: 0.945,
                blur: 0.06,
                gain: 3.0,
                vignette: 0.4,
                ..base
            },
            Scene::Starburst => Look {
                zoom: 1.020 + 0.010 * a.bass,
                rotate: 0.004,
                decay: 0.925,
                fade: 0.002,
                gain: 1.7,
                ..base
            },
            // The sound of the last seconds falls down the screen and cools off on the way.
            Scene::Waterfall => Look {
                drift: [0.0, -FALL],
                decay: 0.9972,
                fade: 0.0002,
                blur: 0.0,
                palette_mix: 1.0,
                palette_bands: 0.95,
                cycling: 0.0,
                gain: 1.5,
                vignette: 0.0,
                palette: palette([0x06021c, 0x4b1590, 0xe0325e, 0xffa22e, 0xfff6c8]),
                ..base
            },
            Scene::Vectorscope => Look {
                zoom: 1.006 + 0.003 * a.bass,
                rotate: 0.006 * (t * 0.23).sin(),
                decay: 0.955,
                fade: 0.0025,
                blur: 0.08,
                gain: 1.7,
                vignette: 0.3,
                ..base
            },
            Scene::Epicycles => Look { zoom: 1.004 + 0.003 * a.bass, decay: 0.90, gain: 2.0, ..base },
            Scene::Spirograph => Look {
                zoom: 1.006 + 0.004 * a.bass,
                rotate: -0.004,
                decay: 0.945,
                gain: 1.9,
                ..base
            },
            Scene::Sunflower => Look { zoom: 1.004, decay: 0.90, gain: 2.2, vignette: 0.3, ..base },
            Scene::Attractor => Look {
                decay: 0.984,
                fade: 0.0008,
                blur: 0.02,
                palette_mix: 1.0,
                palette_bands: 1.1,
                cycling: 0.35,
                gain: 1.6,
                palette: palette([0x07123f, 0x1f6fd1, 0x35e0c2, 0xf7e27a, 0xffffff]),
                ..base
            },
        }
    }
}

/// How far the waterfall falls per 1/60 s. It takes six seconds to the bottom.
const FALL: f32 = 2.0 / 360.0;

/// Gears of the spirograph: how often the small wheel goes around inside the big one until the
/// curve closes, and how many points the curve has then.
const GEARS: [(f32, f32); 8] = [(3.0, 8.0), (5.0, 12.0), (3.0, 7.0), (5.0, 14.0), (4.0, 9.0), (3.0, 10.0), (5.0, 11.0), (4.0, 15.0)];

/// Numbers that only grow lose their small steps after days, and then the picture stands still. So
/// `flow` and `spin` start over here, where nothing shows of it as long as they are only used in
/// angles, times a number with at most three decimals.
const TURNS: f32 = TAU * 1000.0;
/// The same for places on the colour wheel, times a number with at most three decimals.
const TINTS: f32 = 1000.0;
/// And for places in the palette, times one with at most two, which is what `cycling` has.
const CYCLES: f32 = 100.0;

struct Firefly {
    at: P,
    speed: P,
    hue: f32,
    size: f32,
    band: f32,
}

/// The vectorscope draws a closed curve through this many points...
const KNOTS: usize = 16;
/// ...and this many of them, each one following the one before.
const RIBBONS: usize = 3;
/// How many shapes a beat can leave around the vectorscope at once.
const DOODLES: usize = 7;
/// How long one of them stays, in seconds.
const DOODLE_LIFE: f32 = 2.2;

/// A small shape that pops up on a beat.
#[derive(Clone, Copy)]
struct Doodle {
    at: P,
    kind: usize,
    turn: f32,
    size: f32,
    place: f32,
    age: f32,
}

/// What the scenes remember from frame to frame.
struct State {
    time: f32,
    flow: f32,
    cycle: f32,
    /// Like `flow`, for colours. It has its own speed.
    tint: f32,
    /// Slow random values in -1..1 that pick a new target every few beats.
    morph: [f32; 6],
    morph_to: [f32; 6],
    until_morph: f32,
    spin: f32,
    fold_count: f32,
    fireflies: Vec<Firefly>,
    /// The gears before and now, and how far the change has come, 0..1.
    gears: [usize; 2],
    gear_change: f32,
    /// How much the vectorscope enlarges what differs between left and right, and then everything.
    stretch: P,
    ribbons: [[P; KNOTS]; RIBBONS],
    /// Where a spring is that beats set off, and how fast it moves.
    spring: P,
    doodles: Vec<Doodle>,
    doodled: usize,
    /// Where the attractor has got to.
    wanderer: P,
    random: u32,
}

impl State {
    fn random(&mut self) -> f32 {
        self.random ^= self.random << 13;
        self.random ^= self.random >> 17;
        self.random ^= self.random << 5;
        (self.random >> 8) as f32 / (1 << 24) as f32
    }

    /// `color_dt` is the time that passes for colours.
    fn advance(&mut self, a: &Analysis, dt: f32, color_dt: f32) {
        let pace = 0.25 + 0.9 * a.volume + 0.5 * a.beat;
        self.time = (self.time + dt) % 3600.0;
        self.flow = (self.flow + dt * pace) % TURNS;
        self.spin = (self.spin + dt * (0.2 + 0.5 * a.mid)) % TURNS;
        self.tint = (self.tint + color_dt * pace) % TINTS;
        self.cycle = (self.cycle + color_dt * (0.02 + 0.10 * a.volume)) % CYCLES;
        self.until_morph -= dt;
        if self.until_morph < 0.0 && (a.on_beat || self.until_morph < -4.0) {
            self.until_morph = 5.0 + 6.0 * self.random();
            for i in 0..self.morph_to.len() {
                self.morph_to[i] = self.random() * 2.0 - 1.0;
            }
            // Never the same gear twice in a row.
            let step = 1 + ((self.morph_to[5] * 0.5 + 0.5) * (GEARS.len() - 1) as f32) as usize % (GEARS.len() - 1);
            self.gears = [self.gears[1], (self.gears[1] + step) % GEARS.len()];
            self.gear_change = 0.0;
        }
        self.gear_change = (self.gear_change + dt / 2.5).min(1.0);
        for (value, to) in self.morph.iter_mut().zip(self.morph_to) {
            *value += (to - *value) * (1.0 - (-dt / 1.4).exp());
        }
    }
}

/// Plays one scene, and the outgoing one while they blend.
pub struct Stage {
    pub scene: Scene,
    previous: Option<(Scene, f32)>,
    state: State,
    strokes: Vec<Vertex>,
}

const BLEND_SECONDS: f32 = 1.6;

impl Stage {
    pub fn new(scene: Scene, seed: u32) -> Self {
        let mut state = State {
            time: 0.0,
            flow: 0.0,
            cycle: 0.0,
            tint: 0.0,
            morph: [0.0; 6],
            morph_to: [0.0; 6],
            until_morph: 0.0,
            spin: 0.0,
            fold_count: 8.0,
            fireflies: Vec::new(),
            gears: [1, 0],
            gear_change: 1.0,
            stretch: [2.0, 0.8],
            ribbons: [[[0.0; 2]; KNOTS]; RIBBONS],
            spring: [0.0; 2],
            doodles: Vec::new(),
            // So that they start somewhere else each time.
            doodled: (seed % 100) as usize,
            wanderer: [0.1; 2],
            random: seed | 1,
        };
        for i in 0..260 {
            let angle = state.random() * TAU;
            let r = state.random().sqrt() * 1.2;
            let hue = state.random();
            let size = 0.5 + state.random();
            state.fireflies.push(Firefly {
                at: polar(angle, r),
                speed: [0.0; 2],
                hue,
                size,
                band: i as f32 / 260.0,
            });
        }
        Self { scene, previous: None, state, strokes: Vec::new() }
    }

    pub fn go_to(&mut self, scene: Scene) {
        if scene != self.scene {
            self.previous = Some((self.scene, 0.0));
            self.scene = scene;
            if scene == Scene::Mirrors {
                self.state.fold_count = [6.0, 8.0, 10.0, 12.0][(self.state.random() * 4.0) as usize % 4];
            }
        }
    }

    pub fn neighbour(&self, step: isize) -> Scene {
        let scenes: Vec<Scene> = all().collect();
        let here = scenes.iter().position(|&s| s == self.scene).unwrap_or(0) as isize;
        scenes[(here + step).rem_euclid(scenes.len() as isize) as usize]
    }

    /// One of these scenes, but not the one that is on. None if there is no other.
    pub fn random_other(&mut self, from: impl IntoIterator<Item = Scene>) -> Option<Scene> {
        let others: Vec<Scene> = from.into_iter().filter(|&s| s != self.scene).collect();
        let pick = (self.state.random() * others.len() as f32) as usize;
        others.get(pick.min(others.len().saturating_sub(1))).copied()
    }

    pub fn frame(
        &mut self,
        a: &Analysis,
        size: [f32; 2],
        dt: f32,
        brightness: f32,
        motion: &Motion,
        colors: &Colors,
    ) -> (Frame, &[Vertex]) {
        let pace = dt * motion.speed;
        self.state.advance(a, pace, dt * colors.speed);
        let ink = colors.ink();
        let looks = |scene: Scene, state: &State| {
            let mut look = scene.look(a, state);
            motion.steer(&mut look);
            ink.dress(&mut look);
            look
        };
        let aspect = size[0] / size[1];
        let mut look = looks(self.scene, &self.state);
        let mut strength = 1.0;
        self.strokes.clear();
        if let Some((from, progress)) = self.previous {
            let progress = progress + dt / BLEND_SECONDS;
            let t = progress.min(1.0);
            let t = t * t * (3.0 - 2.0 * t);
            look = looks(from, &self.state).blend(&look, t);
            strength = t;
            draw(from, a, &mut self.state, &ink, aspect, pace, &mut Pen { out: &mut self.strokes, strength: 1.0 - t });
            self.previous = (progress < 1.0).then_some((from, progress));
        }
        draw(self.scene, a, &mut self.state, &ink, aspect, pace, &mut Pen { out: &mut self.strokes, strength });

        let frame = Frame {
            size,
            time: self.state.time,
            dt,
            bass: a.bass,
            mid: a.mid,
            treble: a.treble,
            volume: a.volume,
            beat: a.beat,
            flow: self.state.flow,
            bar_count: (size[0] / size[1] * 36.0).round().clamp(12.0, 128.0),
            brightness,
            fold_count: self.state.fold_count,
            cycle: self.state.cycle,
            pad: [0.0; 2],
            look,
        };
        (frame, &self.strokes)
    }
}

/// A waveform bent into a closed ring, with the ends eased together.
fn ring(wave: &[f32], points: usize, at: impl Fn(f32, f32) -> P) -> impl Iterator<Item = P> {
    (0..=points).map(move |i| {
        let x = i as f32 / points as f32;
        let v = wave[((x * (N - 1) as f32) as usize).min(N - 1)];
        // The first stretch starts from the last value so the ring closes.
        let ease = (x * 6.0).min(1.0);
        at(x, wave[N - 1] + (v - wave[N - 1]) * ease)
    })
}

/// Clifford's attractor: sines and cosines of one point give the next, and though it never comes
/// back to the same one, all of them together make a shape.
fn jump([x, y]: P, [a, b, c, d]: [f32; 4]) -> P {
    [(a * y).sin() + c * (a * x).cos(), (b * x).sin() + d * (b * y).cos()]
}

/// The shape changes with these settings, moved by two sets of values in -1..1. Elsewhere it often
/// shrinks to a few points. Around this place, and with the ones `beside` it, it always fills the picture.
fn clifford(slow: [f32; 4], fast: [f32; 4]) -> [f32; 4] {
    std::array::from_fn(|i| [-1.46, 1.77, 1.06, 0.66][i] + 0.10 * slow[i] + 0.05 * fast[i])
}

/// Settings close by, at 0..1 of the way through a small range.
fn beside([a, b, c, d]: [f32; 4], at: f32) -> [f32; 4] {
    let off = 0.12 * (at - 0.5);
    [a + off, b - off, c + off, d + off]
}

/// Left against right, turned so that what both play goes up and down and what differs goes sideways.
/// Drawn point by point that is a nervous scribble, so this follows only the big movements of the
/// sound, as fat ribbons that swing after them.
fn vectorscope(a: &Analysis, s: &mut State, ink: &Ink, aspect: f32, dt: f32, life: f32, pen: &mut Pen) {
    let [left, right] = &a.wave;
    let wide = aspect.min(1.45);
    let tall = aspect.min(1.0);

    // The big movements: every knot is the average of the sound around it. The slope from the first
    // to the last value is taken out, so that the curve closes.
    let slope = [left, right].map(|wave| wave[N - 1] - wave[0]);
    let level = |wave: &[f32], slope: f32, i: usize| wave[i] - slope * (i as f32 / (N - 1) as f32 - 0.5);
    const STEP: usize = N / KNOTS;
    let mut knots = [[0.0f32; 2]; KNOTS];
    for (k, knot) in knots.iter_mut().enumerate() {
        let mut weights = 0.0;
        for j in 0..STEP * 6 {
            let i = (k * STEP + N + j - STEP * 3) % N;
            let weight = 0.5 - 0.5 * (j as f32 / (STEP * 6) as f32 * TAU).cos();
            let (l, r) = (level(left, slope[0], i), level(right, slope[1], i));
            knot[0] += (r - l) * weight;
            knot[1] += (l + r) * weight;
            weights += weight;
        }
        *knot = knot.map(|v| v / weights);
    }
    let size = |axis: usize, knots: &[P]| (knots.iter().map(|k| k[axis] * k[axis]).sum::<f32>() / KNOTS as f32).sqrt().max(1e-3);
    let ease = 1.0 - (-dt / 0.6).exp();
    // Most music differs little between left and right, so that part is enlarged, up to a point.
    let want = (size(1, &knots) / size(0, &knots)).min(6.0);
    s.stretch[0] += (want - s.stretch[0]) * ease;
    // One voice in the middle would be a line. Set against itself a moment later it is a loop.
    let shape: [P; KNOTS] = std::array::from_fn(|k| {
        let later = knots[(k + KNOTS / 4) % KNOTS][1];
        [knots[k][0] * s.stretch[0] * 0.65 + later * 0.75, knots[k][1]]
    });
    let want = (0.32 * a.force.sqrt() / size(1, &shape)).min(4.0);
    s.stretch[1] += (want - s.stretch[1]) * ease;

    // A beat makes everything bounce.
    if a.on_beat {
        s.spring[1] += 3.2 * a.force.sqrt();
    }
    let steps = (dt * 120.0).ceil().max(1.0);
    for _ in 0..steps as usize {
        let dt = dt / steps;
        s.spring[1] -= (s.spring[0] * 260.0 + s.spring[1] * 13.0) * dt;
        s.spring[0] += s.spring[1] * dt;
    }
    let bounce = 1.0 + s.spring[0].clamp(-0.5, 0.8);

    // The first ribbon goes after the sound, and the others after the one before.
    for ribbon in 0..RIBBONS {
        let ease = 1.0 - (-dt / [0.34, 0.10, 0.12][ribbon]).exp();
        for k in 0..KNOTS {
            let to = match ribbon {
                // Around a ring, so that there is always an opening in the middle.
                0 => {
                    let ring = polar(k as f32 / KNOTS as f32 * TAU, 0.24);
                    [0, 1].map(|axis| shape[k][axis] * s.stretch[1] + ring[axis])
                }
                _ => s.ribbons[ribbon - 1][k],
            };
            for axis in 0..2 {
                s.ribbons[ribbon][k][axis] += (to[axis] - s.ribbons[ribbon][k][axis]) * ease;
            }
        }
    }

    let tint = s.tint * 0.02;
    let (sin, cos) = (0.22 * (s.flow * 0.31).sin()).sin_cos();
    // What sticks out is bent back in before the edge.
    let bend = |v: f32, edge: f32| v / (1.0 + (v / edge).powi(4)).powf(0.25);
    const PARTS: usize = 11;
    for (ribbon, knots) in s.ribbons.iter().enumerate().rev() {
        let back = ribbon as f32;
        let grow = bounce * (1.15 - 0.36 * back);
        let knot = |k: usize| knots[k % KNOTS];
        let at = |i: usize| {
            let (k, t) = (i / PARTS + KNOTS, (i % PARTS) as f32 / PARTS as f32);
            let (a, b, c, d) = (knot(k - 1), knot(k), knot(k + 1), knot(k + 2));
            let [x, y]: P = std::array::from_fn(|n| {
                let (a, b, c, d) = (a[n], b[n], c[n], d[n]);
                b + 0.5 * t * (c - a + t * (2.0 * a - 5.0 * b + 4.0 * c - d + t * (3.0 * (b - c) + d - a)))
            });
            [bend((x * cos - y * sin) * wide * grow, aspect * 0.9), bend((x * sin + y * cos) * tall * grow, 0.88)]
        };
        let radius = (0.042 - 0.008 * back) * (1.0 + 0.2 * a.beat.min(1.5));
        let color = |i: usize| {
            let along = (i as f32 / (KNOTS * PARTS) as f32 * TAU).sin();
            ink.at(tint + 0.30 * back + 0.13 * along, 0.85, (1.0 - 0.05 * back) * life)
        };
        pen.path((0..=KNOTS * PARTS).map(|i| (at(i), color(i))), radius);
    }

    // And leaves a shape next to them, each time somewhere else around the middle.
    s.doodles.retain_mut(|d| {
        d.age += dt;
        d.age < DOODLE_LIFE
    });
    if a.on_beat && s.doodles.len() < DOODLES {
        let angle = s.doodled as f32 * 2.399_963 + 0.6;
        let far = 0.80 + 0.12 * s.random();
        let size = 0.085 + 0.045 * s.random();
        let turn = s.random() * TAU;
        s.doodles.push(Doodle {
            at: [angle.cos() * far * (aspect - 0.12), angle.sin() * far * 0.92],
            kind: s.doodled,
            turn,
            size: size * tall,
            place: s.doodled as f32 * 0.19,
            age: 0.0,
        });
        s.doodled = (s.doodled + 1) % 100;
    }
    for d in &s.doodles {
        // It pops up a little too big, and shrinks away at the end.
        let pop = 1.0 - (-d.age * 9.0).exp() * (d.age * 16.0).cos();
        let out = ((DOODLE_LIFE - d.age) / 0.7).min(1.0);
        let size = d.size * pop * out * (0.8 + 0.2 * bounce);
        let turn = d.turn + 0.5 * (d.age * 2.6).sin();
        let color = ink.at(tint + d.place, 0.80, 0.95 * out * life);
        let (sin, cos) = turn.sin_cos();
        // The corners of every shape fall on one of these points.
        pen.path((0..=40).map(|i| {
            let p = doodle(d.kind, i as f32 / 40.0).map(|v| v * size);
            ([d.at[0] + p[0] * cos - p[1] * sin, d.at[1] + p[0] * sin + p[1] * cos], color)
        }), 0.014 * tall);
    }
}

/// The outline of a shape about 1 in size, for 0..1 along it.
fn doodle(kind: usize, x: f32) -> P {
    // Straight from corner to corner.
    let corners = |count: usize, corner: &dyn Fn(usize) -> P| {
        let i = ((x * count as f32) as usize).min(count - 1);
        let (from, to, t) = (corner(i), corner(i + 1), x * count as f32 - i as f32);
        [from[0] + (to[0] - from[0]) * t, from[1] + (to[1] - from[1]) * t]
    };
    match kind % 5 {
        0 => polar(x * TAU * 2.2, 0.08 + 0.92 * x),
        1 => corners(10, &|i| polar(i as f32 / 10.0 * TAU + PI / 2.0, if i % 2 == 0 { 1.1 } else { 0.5 })),
        2 => [2.4 * x - 1.2, 0.38 * (x * TAU * 2.0).sin()],
        3 => polar(x * TAU, 0.75 + 0.2 * (x * TAU * 5.0).cos()),
        _ => corners(5, &|i| [i as f32 * 0.5 - 1.25, if i % 2 == 0 { -0.45 } else { 0.45 }]),
    }
}

fn draw(scene: Scene, a: &Analysis, s: &mut State, ink: &Ink, aspect: f32, dt: f32, pen: &mut Pen) {
    let t = s.flow;
    let tint = s.tint;
    let [left, right] = &a.wave;
    // Strokes fade away with the music instead of leaving a static line on screen.
    let life = (a.volume * 6.0).min(1.0);
    match scene {
        Scene::Equalizer | Scene::Haze | Scene::Bonfire => {}
        Scene::Waveform => {
                        let points = (0..N).map(|i| {
                let x = i as f32 / (N - 1) as f32 * 2.0 - 1.0;
                ([x * aspect * 1.01, (left[i] + right[i]) * 0.72], ink.instead_of([0.16, 1.0, 0.30], x * 0.4 + tint * 0.05))
            });
            pen.path(points, 0.011);
        }
        Scene::Loops => {
            // Three ribbons whose shape drifts between a ring, a line and a figure of eight.
            for k in 0..3 {
                let kf = k as f32;
                let wave = if k == 1 { right } else { left };
                let bend = s.morph[(k + 2) % 6];
                let turn = s.spin * [0.6, -0.8, 0.45][k] + kf * TAU / 3.0;
                let size = 0.30 + 0.12 * kf + 0.12 * s.morph[(k + 3) % 6] + 0.12 * a.beat;
                let centre = polar(t * [0.31, -0.23, 0.17][k] + kf * 2.1, 0.32 * s.morph[(k + 4) % 6]);
                let tone = tint * 0.05 + kf * 0.23;
                let (sin, cos) = turn.sin_cos();
                let points = ring(wave, 200, |x, v| {
                    let angle = x * TAU;
                    let r = size + v * 0.30;
                    let round = [angle.cos() * r, angle.sin() * r];
                    let eight = [angle.sin() * (size * 2.2), (angle * 2.0).sin() * size * 0.8 + v * 0.35];
                    let m = (bend * 1.5 + 0.5).clamp(0.0, 1.0);
                    let p = [round[0] + (eight[0] - round[0]) * m, round[1] + (eight[1] - round[1]) * m];
                    [p[0] * cos - p[1] * sin + centre[0], p[0] * sin + p[1] * cos + centre[1]]
                });
                let points = points.enumerate().map(|(i, p)| {
                    (p, ink.at(tone + (i as f32 / 200.0 * TAU).sin() * 0.12, 0.85, 0.9 * life))
                });
                pen.path(points, 0.009 + 0.006 * a.beat);
            }
            // Sparks thrown outwards on treble.
            for i in 0..10 {
                let angle = i as f32 / 10.0 * TAU + s.spin * 1.3;
                let (v, push) = a.push(0.55 + 0.04 * i as f32);
                let r = 0.25 + push * 0.9;
                pen.dot(polar(angle, r), 0.012 + 0.03 * push, ink.at(tint * 0.05 + 0.5, 0.35, v * 1.6 * life));
            }
        }
        Scene::Tunnel => {
            let points = ring(left, 220, |x, v| polar(x * TAU + s.spin, 0.16 + 0.10 * a.bass + v * 0.20));
            pen.path(points.map(|p| (p, [1.3 * life; 3])), 0.013);
            for i in 0..5 {
                let (v, push) = a.push(0.1 + 0.18 * i as f32);
                let angle = i as f32 / 5.0 * TAU - s.spin * 1.7;
                pen.dot(polar(angle, 0.42), 0.02 + 0.06 * push, [v * 1.5 * life; 3]);
            }
        }
        Scene::Mirrors => {
            for i in 0..7 {
                let k = i as f32;
                let (v, push) = a.push(0.06 + 0.14 * k);
                let at = |t: f32| {
                    [
                        (t * (0.37 + 0.05 * k) + k * 1.9).sin() * 0.75 + 0.25,
                        (t * (0.29 + 0.07 * k) + k * 0.8).cos() * 0.45,
                    ]
                };
                pen.line(at(t), at(t + 0.35), 0.012 + 0.05 * push, ink.at(k / 7.0 + tint * 0.03, 0.8, (0.15 + 1.2 * v) * life));
            }
            let points = (0..160).map(|i| {
                let x = i as f32 / 159.0;
                ([x * 1.6, left[i * 3] * 0.35], ink.at(x + tint * 0.06, 0.6, 0.9 * life))
            });
            pen.path(points, 0.008);
        }
        Scene::Whirlpool => {
            let rim = 1.02 + 0.1 * a.beat;
            let points = ring(left, 260, |x, v| polar(x * TAU - s.spin * 0.5, rim + v * 0.30));
            pen.path(points.map(|p| (p, [1.1 * life; 3])), 0.024);
            for i in 0..24 {
                let (v, push) = a.push(i as f32 / 24.0);
                let angle = i as f32 / 24.0 * TAU + s.spin * 0.8;
                pen.dot(polar(angle, 0.75 + 0.45 * push), 0.012 + 0.045 * push, [v * 1.8 * life; 3]);
            }
        }
        Scene::Orbits => {
            for i in 0..9 {
                let k = i as f32;
                let (v, push) = a.push(0.03 + 0.105 * k);
                let orbit = t * (0.55 - 0.05 * k) * if i % 2 == 0 { 1.0 } else { -1.0 } + k * 0.7;
                let centre = [
                    orbit.cos() * (0.20 + 0.065 * k) * aspect.min(1.6),
                    (orbit * 1.3).sin() * (0.15 + 0.07 * k),
                ];
                let r = 0.07 + 0.36 * push;
                let color = ink.at(k / 9.0 + tint * 0.04, 0.85, (0.15 + 1.1 * v) * life);
                pen.path((0..=40).map(|j| {
                    let p = polar(j as f32 / 40.0 * TAU, r);
                    ([p[0] + centre[0], p[1] + centre[1]], color)
                }), 0.010 + 0.008 * a.beat);
            }
        }
        Scene::Vines => {
            for (wave, y, tilt) in [(left, 0.22, 0.25), (right, -0.22, -0.25)] {
                let tilt = tilt * (t * 0.3).sin();
                let points = (0..200).map(|i| {
                    let x = i as f32 / 199.0 * 2.0 - 1.0;
                    let taper = 1.0 - x * x * 0.8;
                    let v = wave[i * 5 / 2] * 0.45 * taper;
                    ([x * aspect * 0.85, y + v + x * tilt], [1.0 * life; 3])
                });
                pen.path(points, 0.016);
            }
        }
        Scene::SoftLights => {
            for i in 0..6 {
                let k = i as f32;
                let (v, push) = a.push(0.04 + 0.13 * k);
                let at = [
                    (t * (0.13 + 0.021 * k) + k * 2.4).sin() * aspect * 0.8,
                    (t * (0.17 - 0.013 * k) + k * 1.3).cos() * 0.75,
                ];
                pen.dot(at, 0.32 + 0.45 * push, ink.at(0.5 + 0.07 * k + 0.05 * (TAU * tint * 0.032).sin(), 0.75, (0.10 + 0.8 * v) * life));
            }
        }
        Scene::Fireflies => {
            let kick = if a.on_beat { 0.45 * a.force.sqrt() } else { 0.0 };
            for f in &mut s.fireflies {
                let [x, y] = f.at;
                let r = (x * x + y * y).sqrt().max(0.05);
                let (v, push) = a.push(f.band * 0.95);
                // Orbit the centre, get pushed out by beats, and drift home again.
                let pull = (r - (0.18 + 0.75 * f.hue)) * 2.6;
                let around = 0.55 + 0.9 * push;
                let sway = [(y * 3.0 + t * 0.8 + f.hue * 6.0).sin(), (x * 3.0 - t * 0.7 + f.hue * 9.0).cos()];
                let want = [
                    -y / r * around - x / r * pull + sway[0] * 0.25,
                    x / r * around - y / r * pull + sway[1] * 0.25,
                ];
                let ease = 1.0 - (-dt * 2.2).exp();
                for axis in 0..2 {
                    f.speed[axis] += (want[axis] * (0.15 + a.volume) - f.speed[axis]) * ease;
                    f.speed[axis] += f.at[axis] / r * kick * f.size * (0.4 + push);
                    f.at[axis] += f.speed[axis] * dt;
                }
                let color = ink.at(f.band * 0.45 + tint * 0.03, 0.7, (0.12 + 1.5 * v) * (0.25 + 0.75 * life));
                let squash = (aspect / 1.2).clamp(0.6, 1.5);
                pen.dot([f.at[0] * squash, f.at[1]], (0.010 + 0.026 * push) * (0.6 + f.size), color);
            }
        }
        Scene::Starburst => {
            const COUNT: usize = 96;
            let inner = 0.20 + 0.06 * a.beat;
            for i in 0..COUNT {
                // Mirrored left to right, bass at the top.
                let side = if i % 2 == 0 { 1.0 } else { -1.0 };
                let x = (i / 2) as f32 / (COUNT / 2 - 1) as f32;
                let (v, push) = a.push(x * 0.95);
                let angle = PI / 2.0 + side * x * PI + (t * 0.15).sin() * 0.4;
                let color = ink.at(x * 0.65 + tint * 0.04, 0.85, (0.15 + 1.1 * v) * life);
                pen.line(polar(angle, inner), polar(angle, inner + 0.02 + push * 0.75), 0.012, color);
            }
            let points = ring(right, 160, |x, v| polar(x * TAU + PI / 2.0, inner * 0.8 + v * 0.07));
            pen.path(points.map(|p| (p, ink.at(tint * 0.04 + 0.5, 0.4, 0.9 * life))), 0.008);
        }
        Scene::Waterfall => {
            const COLUMNS: usize = 220;
            // One frame has to reach the next, also at 30 fps.
            let radius = (FALL * dt * 60.0 * 1.6).max(0.012);
            let x = |i: usize| (i as f32 / COLUMNS as f32 * 2.0 - 1.0) * aspect;
            for i in 0..COLUMNS {
                // There is nothing to push here but the light, and not so far that it goes out.
                let v = reach(a.band((i as f32 + 0.5) / COLUMNS as f32), a.force.sqrt());
                pen.line([x(i), 0.985], [x(i + 1), 0.985], radius, [v.powf(1.6) * 1.8 * life; 3]);
            }
        }
        Scene::Vectorscope => vectorscope(a, s, ink, aspect, dt, life, pen),
        Scene::Epicycles => {
            const ARMS: usize = 10;
            const POINTS: usize = 420;
            // Arm k turns k times as fast as the first one, every other one backwards.
            let arms: [(f32, f32, f32); ARMS] = std::array::from_fn(|i| {
                let k = i as f32 + 1.0;
                let speed = if i % 2 == 0 { k } else { -k };
                let length = 0.58 / k * (0.35 + 1.1 * a.push(0.04 + 0.085 * i as f32).1);
                (speed, length, k * 0.9 + s.morph[i % 6] * 1.4)
            });
            let turn = s.spin * 0.30;
            // Stretched out in one line they would reach too far, which they hardly ever are.
            let size = (1.2 / arms.iter().map(|arm| arm.1).sum::<f32>()).min(1.0);
            let wide = size * (aspect / 1.2).clamp(0.6, 1.3);
            let joint = |at: f32, count: usize| {
                let [x, y] = arms[..count].iter().fold([0.0, 0.0], |[x, y], (speed, length, phase)| {
                    let p = polar(at * speed + phase, *length);
                    [x + p[0], y + p[1]]
                });
                [x * wide, y * size]
            };
            // The curve the arms are drawing, brightest where they have just been.
            pen.path((0..=POINTS).map(|i| {
                let x = i as f32 / POINTS as f32;
                (joint(turn - x * TAU, ARMS), ink.at(x * 0.7 + tint * 0.05, 0.8, (0.32 + 0.95 * (1.0 - x).powi(2)) * life))
            }), 0.010);
            for (i, &(_, length, _)) in arms.iter().enumerate() {
                let (from, to) = (joint(turn, i), joint(turn, i + 1));
                pen.path((0..=32).map(|j| {
                    let p = polar(j as f32 / 32.0 * TAU, length);
                    ([from[0] + p[0] * wide, from[1] + p[1] * size], [0.13 * life; 3])
                }), 0.004);
                pen.line(from, to, 0.006, [0.5 * life; 3]);
            }
            pen.dot(joint(turn, ARMS), 0.020 + 0.014 * a.beat, [0.9 * life; 3]);
        }
        Scene::Spirograph => {
            const POINTS: usize = 760;
            let change = s.gear_change * s.gear_change * (3.0 - 2.0 * s.gear_change);
            // The curve of a pen that sits on a wheel rolling around inside a ring. Further from the
            // middle of the wheel it makes loops, closer it makes waves.
            let pen_at = |(rounds, points): (f32, f32), angle: f32, reach: f32| {
                let wheel = rounds / points;
                let arm = wheel * reach;
                let (p, q) = (polar(rounds * angle, 1.0 - wheel), polar((points - rounds) * angle, arm));
                let size = 0.92 / (1.0 - wheel + arm);
                [(p[0] + q[0]) * size, (p[1] - q[1]) * size]
            };
            // A big one, and a small one inside that turns the other way.
            for (gears, size, turn, reach, tone) in [
                (s.gears, 1.0, s.spin * 0.30, 1.0 + 0.55 * a.bass.min(2.0), 0.0),
                ([s.gears[1], s.gears[0]], 0.42, -s.spin * 0.45, 0.8 + 0.6 * a.mid.min(2.0), 0.45),
            ] {
                let (sin, cos) = turn.sin_cos();
                let points = POINTS as f32 * if size < 1.0 { 0.75 } else { 1.0 };
                pen.path((0..=points as usize).map(|i| {
                    let x = i as f32 / points;
                    let (from, to) = (pen_at(GEARS[gears[0]], x * TAU, reach), pen_at(GEARS[gears[1]], x * TAU, reach));
                    let p = [from[0] + (to[0] - from[0]) * change, from[1] + (to[1] - from[1]) * change];
                    let v = a.band((x * 5.0).fract() * 0.9);
                    let color = ink.at(x + tone + tint * 0.06, 0.8, (0.20 + 0.95 * v) * life);
                    ([(p[0] * cos - p[1] * sin) * size, (p[0] * sin + p[1] * cos) * size], color)
                }), 0.0055 + 0.003 * a.beat);
            }
        }
        Scene::Sunflower => {
            const SEEDS: usize = 420;
            // Every seed sits a golden angle further. A hair more or less winds up the spirals.
            let golden = 2.399_963 + s.morph[0] * 0.0022;
            for i in 0..SEEDS {
                let x = (i as f32 + 0.5) / SEEDS as f32;
                let (v, push) = a.push(x * 0.95);
                let r = 0.95 * x.sqrt() * (1.0 + 0.03 * a.beat);
                let color = ink.at(0.02 + 0.38 * x + tint * 0.03, 0.85, (0.22 + 1.5 * v) * life);
                pen.dot(polar(i as f32 * golden + s.spin * 0.20, r), 0.016 + 0.030 * push, color);
            }
        }
        Scene::Attractor => {
            const BUNDLES: usize = 6;
            const DOTS: usize = 250;
            let bass = (a.bass - a.force).clamp(-1.0, 1.0);
            let settings = clifford([s.morph[1], s.morph[2], s.morph[3], s.morph[4]], [(t * 0.23).sin(), (t * 0.19).cos(), bass, (t * 0.31).sin()]);
            let wide = 0.42 * (aspect / 1.2).clamp(0.6, 1.5);
            for bundle in 0..BUNDLES {
                let settings = beside(settings, bundle as f32 / (BUNDLES - 1) as f32);
                for i in 0..DOTS {
                    let [x, y] = s.wanderer;
                    s.wanderer = jump(s.wanderer, settings);
                    let far = ((s.wanderer[0] - x).powi(2) + (s.wanderer[1] - y).powi(2)).sqrt();
                    let (v, push) = a.push((i % 50) as f32 / 50.0);
                    let light = (0.10 + 0.17 * far.min(3.0) + 0.7 * v) * life;
                    pen.dot([s.wanderer[0] * wide, s.wanderer[1] * 0.50], 0.0042 + 0.004 * push * a.force, [light; 3]);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analysis::HISTORY;
    use crate::audio::{DEMO_RATE, DemoTrack};

    /// Plays the demo track, then silence, and gives every frame to `see`.
    fn play(scene: Scene, fps: usize, aspect: f32, motion: Motion, mut see: impl FnMut(bool, &[Vertex])) {
        let (mut track, mut samples, mut audio) = (DemoTrack::new(), vec![[0.0; 2]; HISTORY], Analysis::new());
        let mut stage = Stage::new(scene, 3);
        (audio.force, audio.speed) = (motion.force, motion.speed);
        for frame in 0..fps * 10 {
            let playing = frame < fps * 7;
            if playing {
                track.fill(&mut samples, DEMO_RATE as usize / fps);
            } else {
                samples.fill([0.0; 2]);
            }
            audio.update(&samples, DEMO_RATE, 1.0 / fps as f32);
            let (_, strokes) = stage.frame(&audio, [900.0 * aspect, 900.0], 1.0 / fps as f32, 1.0, &motion, &Colors::default());
            see(playing || frame < fps * 9, strokes);
        }
    }

    #[test]
    fn scenes_draw_a_sane_amount_and_stop_with_the_music() {
        for scene in all() {
            let (least, most) = (*Motion::RANGE.start(), *Motion::RANGE.end());
            for (fps, aspect, motion) in [
                (60, 16.0 / 9.0, Motion::default()),
                (30, 1.08, Motion { speed: least, distance: most, force: least }),
                (30, 0.5, Motion { speed: most, distance: least, force: most }),
            ] {
                play(scene, fps, aspect, motion, |heard, strokes| {
                    // Six corners each, and two scenes can blend.
                    assert!(strokes.len() <= 6 * 2000, "{} draws {} strokes", scene.name(), strokes.len() / 6);
                    let sane = |v: &Vertex| v.at.iter().chain(&v.local).chain(&v.color).all(|x| x.is_finite());
                    assert!(strokes.iter().all(sane), "{} draws nonsense", scene.name());
                    // The waveform is a flat line in silence, and fireflies still glow a little.
                    let dark = |v: &Vertex| v.color.iter().all(|&c| c < 0.05);
                    assert!(heard || scene == Scene::Waveform || strokes.iter().all(dark), "{} stays lit in silence", scene.name());
                });
            }
        }
    }

    #[test]
    fn nothing_jumps_when_the_clocks_start_over() {
        let (mut track, mut samples, mut audio) = (DemoTrack::new(), vec![[0.0; 2]; HISTORY], Analysis::new());
        for _ in 0..60 {
            track.fill(&mut samples, 800);
            audio.update(&samples, DEMO_RATE, 1.0 / 60.0);
        }
        let numbers = |scene: Scene, turns: f32, tints: f32| {
            let mut stage = Stage::new(scene, 3);
            (stage.state.flow, stage.state.spin, stage.state.tint) = (1.5 + turns, 0.7 + turns, 3.3 + tints);
            stage.state.morph = [0.3, -0.6, 0.8, -0.2, 0.5, -0.9];
            let mut out = Vec::new();
            draw(scene, &audio, &mut stage.state, &Colors::default().ink(), 1.6, 1.0 / 60.0, &mut Pen { out: &mut out, strength: 1.0 });
            let look = scene.look(&audio, &stage.state);
            let mut numbers: Vec<f32> = bytemuck::cast_slice(&[look]).to_vec();
            // The middle of each line. Its corners depend on its direction, which a dot hardly has.
            numbers.extend(out.chunks(6).flat_map(|q| [0, 1].map(|i| (q[0].at[i] + q[2].at[i]) * 0.5)));
            numbers.extend(out.iter().flat_map(|v| v.color));
            numbers
        };
        // The attractor is chaos: the smallest difference leads elsewhere, but to the same shape.
        for scene in all().filter(|&s| s != Scene::Attractor) {
            for (a, b) in numbers(scene, 0.0, 0.0).iter().zip(numbers(scene, TURNS, TINTS)) {
                assert!((a - b).abs() < 0.02, "{} jumps from {a} to {b}", scene.name());
            }
        }
    }

    #[test]
    fn the_vectorscope_swings_instead_of_jumping() {
        const RIBBON: usize = 6 * 11 * KNOTS;
        for (aspect, force, most) in [(16.0 / 9.0, 1.0, 0.16), (0.5, 4.0, 0.32)] {
            let mut last: Vec<P> = Vec::new();
            play(Scene::Vectorscope, 60, aspect, Motion { force, ..Motion::default() }, |_, strokes| {
                let middle = |q: &[Vertex]| [0, 1].map(|i| (q[0].at[i] + q[2].at[i]) * 0.5);
                let now: Vec<P> = strokes[..RIBBON * RIBBONS].chunks(6).map(middle).collect();
                assert!(now.iter().all(|p| p[0].abs() <= aspect && p[1].abs() <= 1.0), "it leaves the picture");
                for (a, b) in last.iter().zip(&now) {
                    let far = ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2)).sqrt();
                    assert!(far < most, "it jumps by {far} at once");
                }
                last = now;
            });
        }
    }

    #[test]
    fn the_attractor_always_fills_the_picture() {
        let mut state = Stage::new(Scene::Attractor, 5).state;
        for _ in 0..3000 {
            let mut values = || std::array::from_fn(|_| state.random() * 2.0 - 1.0);
            let settings = clifford(values(), values());
            let (mut point, mut seen) = ([0.1; 2], std::collections::HashSet::new());
            for i in 0..6 * 460 {
                point = jump(point, beside(settings, (i / 460) as f32 / 5.0));
                seen.insert(point.map(|v| (v * 20.0) as i32));
            }
            assert!(seen.len() > 450, "only {} places with {settings:?}", seen.len());
        }
    }

    #[test]
    fn the_spirograph_closes_and_changes_gears() {
        assert!(GEARS.iter().all(|&(rounds, points)| rounds.fract() == 0.0 && points.fract() == 0.0 && rounds < points));
        let mut stage = Stage::new(Scene::Spirograph, 9);
        let (audio, mut used) = (Analysis::new(), std::collections::HashSet::new());
        for _ in 0..60 * 120 {
            stage.state.advance(&audio, 1.0 / 60.0, 1.0 / 60.0);
            assert_ne!(stage.state.gears[0], stage.state.gears[1]);
            used.insert(stage.state.gears[1]);
        }
        assert!(used.len() >= 4, "only {} gears in two minutes", used.len());
    }
}
