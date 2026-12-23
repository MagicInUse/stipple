//! The visual effects. A scene is a [`Look`] (how the previous picture moves, fades and is
//! coloured) plus the lines and dots it draws from the music each frame. Looks can be blended,
//! so changing scene melts one picture into the next.

use std::f32::consts::{PI, TAU};

use bytemuck::{Pod, Zeroable};

use crate::analysis::{Analysis, N};
use crate::gpu::Frame;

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
type Rgb = [f32; 3];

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

fn hue(h: f32, saturation: f32, value: f32) -> Rgb {
    [0.0, 2.0 / 3.0, 1.0 / 3.0].map(|offset| {
        let k = ((h + offset).rem_euclid(1.0) * 6.0 - 3.0).abs() - 1.0;
        value * (1.0 - saturation + saturation * k.clamp(0.0, 1.0))
    })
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
}

/// Menu groups.
pub const GROUPS: [(&str, &[Scene]); 4] = [
    ("Levels", &[Scene::Equalizer, Scene::Haze, Scene::Bonfire, Scene::Waveform]),
    ("Loops", &[Scene::Loops]),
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
        }
    }
}

struct Firefly {
    at: P,
    speed: P,
    hue: f32,
    size: f32,
    band: f32,
}

/// What the scenes remember from frame to frame.
struct State {
    time: f32,
    flow: f32,
    cycle: f32,
    /// Slow random values in -1..1 that pick a new target every few beats.
    morph: [f32; 6],
    morph_to: [f32; 6],
    until_morph: f32,
    spin: f32,
    fold_count: f32,
    fireflies: Vec<Firefly>,
    random: u32,
}

impl State {
    fn random(&mut self) -> f32 {
        self.random ^= self.random << 13;
        self.random ^= self.random >> 17;
        self.random ^= self.random << 5;
        (self.random >> 8) as f32 / (1 << 24) as f32
    }

    fn advance(&mut self, a: &Analysis, dt: f32) {
        self.time = (self.time + dt) % 3600.0;
        self.flow += dt * (0.25 + 0.9 * a.volume + 0.5 * a.beat);
        self.cycle = (self.cycle + dt * (0.02 + 0.10 * a.volume)).fract();
        self.spin += dt * (0.2 + 0.5 * a.mid);
        self.until_morph -= dt;
        if self.until_morph < 0.0 && (a.on_beat || self.until_morph < -4.0) {
            self.until_morph = 5.0 + 6.0 * self.random();
            for i in 0..self.morph_to.len() {
                self.morph_to[i] = self.random() * 2.0 - 1.0;
            }
        }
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
            morph: [0.0; 6],
            morph_to: [0.0; 6],
            until_morph: 0.0,
            spin: 0.0,
            fold_count: 8.0,
            fireflies: Vec::new(),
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

    pub fn random_other(&mut self) -> Scene {
        let others: Vec<Scene> = all().filter(|&s| s != self.scene).collect();
        others[(self.state.random() * others.len() as f32) as usize % others.len()]
    }

    pub fn frame(&mut self, a: &Analysis, size: [f32; 2], dt: f32, brightness: f32) -> (Frame, &[Vertex]) {
        self.state.advance(a, dt);
        let aspect = size[0] / size[1];
        let mut look = self.scene.look(a, &self.state);
        let mut strength = 1.0;
        self.strokes.clear();
        if let Some((from, progress)) = self.previous {
            let progress = progress + dt / BLEND_SECONDS;
            let t = progress.min(1.0);
            let t = t * t * (3.0 - 2.0 * t);
            look = from.look(a, &self.state).blend(&look, t);
            strength = t;
            draw(from, a, &mut self.state, aspect, dt, &mut Pen { out: &mut self.strokes, strength: 1.0 - t });
            self.previous = (progress < 1.0).then_some((from, progress));
        }
        draw(self.scene, a, &mut self.state, aspect, dt, &mut Pen { out: &mut self.strokes, strength });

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

fn draw(scene: Scene, a: &Analysis, s: &mut State, aspect: f32, dt: f32, pen: &mut Pen) {
    let t = s.flow;
    let [left, right] = &a.wave;
    // Strokes fade away with the music instead of leaving a static line on screen.
    let life = (a.volume * 6.0).min(1.0);
    match scene {
        Scene::Equalizer | Scene::Haze | Scene::Bonfire => {}
        Scene::Waveform => {
            let color = [0.16, 1.0, 0.30];
            let points = (0..N).map(|i| {
                let x = i as f32 / (N - 1) as f32 * 2.0 - 1.0;
                ([x * aspect * 1.01, (left[i] + right[i]) * 0.72], color)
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
                let tone = t * 0.05 + kf * 0.23;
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
                    (p, hue(tone + (i as f32 / 200.0 * TAU).sin() * 0.12, 0.85, 0.9 * life))
                });
                pen.path(points, 0.009 + 0.006 * a.beat);
            }
            // Sparks thrown outwards on treble.
            for i in 0..10 {
                let angle = i as f32 / 10.0 * TAU + s.spin * 1.3;
                let v = a.band(0.55 + 0.04 * i as f32);
                let r = 0.25 + v * 0.9;
                pen.dot(polar(angle, r), 0.012 + 0.03 * v, hue(t * 0.05 + 0.5, 0.35, v * 1.6 * life));
            }
        }
        Scene::Tunnel => {
            let points = ring(left, 220, |x, v| polar(x * TAU + s.spin, 0.16 + 0.10 * a.bass + v * 0.20));
            pen.path(points.map(|p| (p, [1.3 * life; 3])), 0.013);
            for i in 0..5 {
                let v = a.band(0.1 + 0.18 * i as f32);
                let angle = i as f32 / 5.0 * TAU - s.spin * 1.7;
                pen.dot(polar(angle, 0.42), 0.02 + 0.06 * v, [v * 1.5 * life; 3]);
            }
        }
        Scene::Mirrors => {
            for i in 0..7 {
                let k = i as f32;
                let v = a.band(0.06 + 0.14 * k);
                let at = |t: f32| {
                    [
                        (t * (0.37 + 0.05 * k) + k * 1.9).sin() * 0.75 + 0.25,
                        (t * (0.29 + 0.07 * k) + k * 0.8).cos() * 0.45,
                    ]
                };
                pen.line(at(t), at(t + 0.35), 0.012 + 0.05 * v, hue(k / 7.0 + t * 0.03, 0.8, (0.15 + 1.2 * v) * life));
            }
            let points = (0..160).map(|i| {
                let x = i as f32 / 159.0;
                ([x * 1.6, left[i * 3] * 0.35], hue(x + t * 0.06, 0.6, 0.9 * life))
            });
            pen.path(points, 0.008);
        }
        Scene::Whirlpool => {
            let rim = 1.02 + 0.1 * a.beat;
            let points = ring(left, 260, |x, v| polar(x * TAU - s.spin * 0.5, rim + v * 0.30));
            pen.path(points.map(|p| (p, [1.1 * life; 3])), 0.024);
            for i in 0..24 {
                let v = a.band(i as f32 / 24.0);
                let angle = i as f32 / 24.0 * TAU + s.spin * 0.8;
                pen.dot(polar(angle, 0.75 + 0.45 * v), 0.012 + 0.045 * v, [v * 1.8 * life; 3]);
            }
        }
        Scene::Orbits => {
            for i in 0..9 {
                let k = i as f32;
                let v = a.band(0.03 + 0.105 * k);
                let orbit = t * (0.55 - 0.05 * k) * if i % 2 == 0 { 1.0 } else { -1.0 } + k * 0.7;
                let centre = [
                    orbit.cos() * (0.20 + 0.065 * k) * aspect.min(1.6),
                    (orbit * 1.3).sin() * (0.15 + 0.07 * k),
                ];
                let r = 0.07 + 0.36 * v;
                let color = hue(k / 9.0 + t * 0.04, 0.85, (0.15 + 1.1 * v) * life);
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
                let v = a.band(0.04 + 0.13 * k);
                let at = [
                    (t * (0.13 + 0.021 * k) + k * 2.4).sin() * aspect * 0.8,
                    (t * (0.17 - 0.013 * k) + k * 1.3).cos() * 0.75,
                ];
                pen.dot(at, 0.32 + 0.45 * v, hue(0.5 + 0.07 * k + 0.05 * (t * 0.2).sin(), 0.75, (0.10 + 0.8 * v) * life));
            }
        }
        Scene::Fireflies => {
            let kick = if a.on_beat { 0.45 } else { 0.0 };
            for f in &mut s.fireflies {
                let [x, y] = f.at;
                let r = (x * x + y * y).sqrt().max(0.05);
                let v = a.band(f.band * 0.95);
                // Orbit the centre, get pushed out by beats, and drift home again.
                let pull = (r - (0.18 + 0.75 * f.hue)) * 2.6;
                let around = 0.55 + 0.9 * v;
                let sway = [(y * 3.0 + t * 0.8 + f.hue * 6.0).sin(), (x * 3.0 - t * 0.7 + f.hue * 9.0).cos()];
                let want = [
                    -y / r * around - x / r * pull + sway[0] * 0.25,
                    x / r * around - y / r * pull + sway[1] * 0.25,
                ];
                let ease = 1.0 - (-dt * 2.2).exp();
                for axis in 0..2 {
                    f.speed[axis] += (want[axis] * (0.15 + a.volume) - f.speed[axis]) * ease;
                    f.speed[axis] += f.at[axis] / r * kick * f.size * (0.4 + v);
                    f.at[axis] += f.speed[axis] * dt;
                }
                let color = hue(f.band * 0.45 + t * 0.03, 0.7, (0.12 + 1.5 * v) * (0.25 + 0.75 * life));
                let squash = (aspect / 1.2).clamp(0.6, 1.5);
                pen.dot([f.at[0] * squash, f.at[1]], (0.010 + 0.026 * v) * (0.6 + f.size), color);
            }
        }
        Scene::Starburst => {
            const COUNT: usize = 96;
            let inner = 0.20 + 0.06 * a.beat;
            for i in 0..COUNT {
                // Mirrored left to right, bass at the top.
                let side = if i % 2 == 0 { 1.0 } else { -1.0 };
                let x = (i / 2) as f32 / (COUNT / 2 - 1) as f32;
                let v = a.band(x * 0.95);
                let angle = PI / 2.0 + side * x * PI + (t * 0.15).sin() * 0.4;
                let color = hue(x * 0.65 + t * 0.04, 0.85, (0.15 + 1.1 * v) * life);
                pen.line(polar(angle, inner), polar(angle, inner + 0.02 + v * 0.75), 0.012, color);
            }
            let points = ring(right, 160, |x, v| polar(x * TAU + PI / 2.0, inner * 0.8 + v * 0.07));
            pen.path(points.map(|p| (p, hue(t * 0.04 + 0.5, 0.4, 0.9 * life))), 0.008);
        }
    }
}
