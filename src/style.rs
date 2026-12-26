//! What people can change about every scene: how it moves and which colours it has.
//!
//! Without changes a scene looks exactly as it was made. The rest works on what a scene says about
//! itself: [`Motion`] adjusts its [`Look`], and [`Ink`] stands in for the colours it asks for.

use serde::{Deserialize, Serialize};

use crate::scenes::{Look, Rgb};
use crate::settings::lenient;

/// Each of these is 1 for how the scene was made.
#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Motion {
    /// How fast everything moves, like fast forward and slow motion.
    pub speed: f32,
    /// How far things travel before they have faded.
    pub distance: f32,
    /// How hard the music pushes.
    pub force: f32,
}

impl Default for Motion {
    fn default() -> Self {
        Self { speed: 1.0, distance: 1.0, force: 1.0 }
    }
}

impl Motion {
    pub const RANGE: std::ops::RangeInclusive<f32> = 0.25..=4.0;

    /// Everything in a look is per 1/60 s. Fading goes along with the speed, because a slower
    /// picture would otherwise be gone before it got anywhere.
    pub fn steer(&self, look: &mut Look) {
        let Motion { speed, distance, .. } = *self;
        look.zoom = look.zoom.powf(speed);
        for value in [&mut look.rotate, &mut look.swirl, &mut look.warp, &mut look.rise, &mut look.blur] {
            *value *= speed;
        }
        look.drift = look.drift.map(|v| v * speed);
        look.decay = look.decay.powf(speed / distance);
        look.fade *= speed / distance;
    }

    fn tidy(&mut self) {
        for value in [&mut self.speed, &mut self.distance, &mut self.force] {
            *value = value.clamp(*Self::RANGE.start(), *Self::RANGE.end());
        }
    }
}

/// A place on the colour wheel, all in 0..1. Kept like this because a gray has no hue to go back to.
#[derive(Clone, Copy, PartialEq, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Tone {
    pub hue: f32,
    pub saturation: f32,
    pub value: f32,
}

impl Tone {
    pub fn rgb(self) -> Rgb {
        hue(self.hue, self.saturation, self.value)
    }

    pub fn from_rgb([r, g, b]: Rgb) -> Self {
        let (high, low) = (r.max(g).max(b), r.min(g).min(b));
        let range = high - low;
        let hue = match range {
            0.0 => 0.0,
            _ if high == r => (g - b) / range,
            _ if high == g => 2.0 + (b - r) / range,
            _ => 4.0 + (r - g) / range,
        };
        Self { hue: (hue / 6.0).rem_euclid(1.0), saturation: if high > 0.0 { range / high } else { 0.0 }, value: high }
    }

    pub fn hex(self) -> String {
        let [r, g, b] = self.rgb().map(|c| (c * 255.0).round() as u8);
        format!("#{r:02x}{g:02x}{b:02x}")
    }

    pub fn from_hex(text: &str) -> Option<Self> {
        let text = text.trim();
        let text = text.strip_prefix('#').unwrap_or(text);
        if text.len() != 6 || !text.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        Some(Self::from_number(u32::from_str_radix(text, 16).ok()?))
    }

    fn from_number(hex: u32) -> Self {
        Self::from_rgb([16, 8, 0].map(|shift| ((hex >> shift) & 255) as f32 / 255.0))
    }

    fn turned(self, by: f32) -> Self {
        Self { hue: (self.hue + by).rem_euclid(1.0), ..self }
    }

    /// Towards white above 0, towards black below.
    fn lighter(self, by: f32) -> Self {
        if by < 0.0 {
            return Self { value: self.value * (1.0 + by), ..self };
        }
        Self { hue: self.hue, ..Self::from_rgb(self.rgb().map(|c| c + (1.0 - c) * by)) }
    }

    fn tidy(&mut self) {
        self.hue = self.hue.rem_euclid(1.0);
        self.saturation = self.saturation.clamp(0.0, 1.0);
        self.value = self.value.clamp(0.0, 1.0);
    }
}

pub fn hue(h: f32, saturation: f32, value: f32) -> Rgb {
    [0.0, 2.0 / 3.0, 1.0 / 3.0].map(|offset| {
        let k = ((h + offset).rem_euclid(1.0) * 6.0 - 3.0).abs() - 1.0;
        value * (1.0 - saturation + saturation * k.clamp(0.0, 1.0))
    })
}

/// Where the colours come from.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub enum Paint {
    /// Every scene has its own.
    #[default]
    Scene,
    Single,
    /// Colours that go together, from one on the wheel.
    Harmony,
    Rainbow,
    Palette,
}

impl Paint {
    pub const ALL: [(Paint, &str, &str); 5] = [
        (Paint::Scene, "Original", "Every scene in its own colors"),
        (Paint::Single, "One color", "Shades of a color you pick"),
        (Paint::Harmony, "Color wheel", "Colors that go together, from one you pick"),
        (Paint::Rainbow, "Rainbow", "All colors, side by side and one after the other"),
        (Paint::Palette, "Palettes", "Ready-made ones, and your own"),
    ];
}

/// How far the other colours are around the wheel.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub enum Harmony {
    Similar,
    #[default]
    Opposite,
    Split,
    Triangle,
    Square,
    Around,
}

impl Harmony {
    pub const ALL: [(Harmony, &str); 6] = [
        (Harmony::Similar, "Neighbors"),
        (Harmony::Opposite, "Opposites"),
        (Harmony::Split, "Split opposites"),
        (Harmony::Triangle, "Triangle"),
        (Harmony::Square, "Square"),
        (Harmony::Around, "All around"),
    ];

    /// How far to turn from the picked colour, and how much lighter to get.
    fn steps(self) -> [(f32, f32); STOPS] {
        match self {
            Harmony::Similar => [(-0.12, 0.0), (-0.06, 0.0), (0.0, 0.0), (0.06, 0.0), (0.12, 0.0)],
            Harmony::Opposite => [(0.0, 0.0), (0.0, 0.4), (0.5, 0.0), (0.5, 0.4), (0.5, -0.4)],
            Harmony::Split => [(0.0, 0.0), (0.0, 0.4), (5.0 / 12.0, 0.0), (0.5, 0.6), (7.0 / 12.0, 0.0)],
            Harmony::Triangle => [(0.0, 0.0), (0.0, 0.4), (1.0 / 3.0, 0.0), (1.0 / 3.0, 0.4), (2.0 / 3.0, 0.0)],
            Harmony::Square => [(0.0, 0.0), (0.0, 0.4), (0.25, 0.0), (0.5, 0.0), (0.75, 0.0)],
            Harmony::Around => [(0.0, 0.0), (0.2, 0.0), (0.4, 0.0), (0.6, 0.0), (0.8, 0.0)],
        }
    }

    /// The colours themselves, without the lighter and darker ones in between. The picked one first.
    pub fn corners(self, from: Tone) -> Vec<Tone> {
        let mut turns: Vec<f32> = self.steps().iter().filter(|(_, light)| *light == 0.0).map(|(turn, _)| *turn).collect();
        turns.sort_by(|a, b| a.abs().total_cmp(&b.abs()));
        turns.into_iter().map(|turn| from.turned(turn)).collect()
    }
}

/// How many colours a palette has.
pub const STOPS: usize = 5;

#[derive(Clone, PartialEq, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Palette {
    pub name: String,
    pub tones: [Tone; STOPS],
}

const READY: [(&str, [u32; STOPS]); 15] = [
    ("Sunset", [0x2b1055, 0xb5179e, 0xf72585, 0xff8c42, 0xffd166]),
    ("Ocean", [0x03254c, 0x1167b1, 0x2a9df4, 0x37d5d6, 0xd0f4ff]),
    ("Aurora", [0x0b3d4a, 0x00c896, 0x7dffb2, 0x5b7cfa, 0xb15cff]),
    ("Forest", [0x0b2e13, 0x2d6a4f, 0x74c69d, 0xb5c94c, 0xf1e9a5]),
    ("Embers", [0x3a0503, 0xa4161a, 0xe85d04, 0xfaa307, 0xffe8a3]),
    ("Neon", [0x3b00ff, 0xff00c8, 0x00f0ff, 0x39ff14, 0xfaff00]),
    ("Candy", [0xff5fa2, 0xffb3d1, 0x9be7ff, 0xc8a2ff, 0xfff1a8]),
    ("Autumn", [0x4a1c10, 0x9c3d12, 0xd9822b, 0xe9b44c, 0x7a8b3a]),
    ("Berry", [0x240046, 0x5a189a, 0x9d4edd, 0xe0479e, 0xffc2e2]),
    ("Peacock", [0x04364a, 0x007a87, 0x12c2a9, 0xf2c14e, 0x3a4fd8]),
    ("Ice", [0x123a63, 0x4a90d9, 0x9ad4f5, 0xd6f0ff, 0xffffff]),
    ("Gold", [0x3b2503, 0x8a5a0a, 0xd4a017, 0xf6d55c, 0xfff6d6]),
    ("Pastel", [0xffadad, 0xffd6a5, 0xcaffbf, 0xa0c4ff, 0xd9b8ff]),
    ("Cherry", [0x2b0a12, 0x7d1128, 0xd7263d, 0xff8fa3, 0xffe5ec]),
    ("Moonlight", [0x1c2333, 0x4c5a78, 0x8b9bbd, 0xc5d0e6, 0xffffff]),
];

/// The palettes that come with Stipple.
pub fn ready() -> impl Iterator<Item = Palette> {
    READY.iter().map(make)
}

fn make((name, colors): &(&str, [u32; STOPS])) -> Palette {
    Palette { name: (*name).into(), tones: colors.map(Tone::from_number) }
}

/// Which palette is in use.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub enum Pick {
    Ready(String),
    Own(usize),
}

impl Default for Pick {
    fn default() -> Self {
        Pick::Ready(READY[0].0.into())
    }
}

/// Enough for anyone, and it keeps a broken file from filling the menu.
pub const MOST_PALETTES: usize = 100;
pub const LONGEST_NAME: usize = 30;

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Colors {
    #[serde(deserialize_with = "lenient")]
    pub paint: Paint,
    /// The colour on the wheel, for one colour and for what goes with it.
    pub tone: Tone,
    #[serde(deserialize_with = "lenient")]
    pub harmony: Harmony,
    #[serde(deserialize_with = "lenient")]
    pub pick: Pick,
    pub own: Vec<Palette>,
    /// Turns all colours around the wheel, -0.5..0.5.
    pub turn: f32,
    /// 0 is black and white, 1 leaves the colours as they are.
    pub vividness: f32,
    /// How fast colours change by themselves. 0 stands still.
    pub speed: f32,
}

impl Default for Colors {
    fn default() -> Self {
        Self {
            paint: Paint::Scene,
            tone: Tone { hue: 0.55, saturation: 0.85, value: 1.0 },
            harmony: Harmony::default(),
            pick: Pick::default(),
            own: Vec::new(),
            turn: 0.0,
            vividness: 1.0,
            speed: 1.0,
        }
    }
}

impl Colors {
    pub const MOST_VIVID: f32 = 2.0;
    pub const FASTEST: f32 = 3.0;

    pub fn palette(&self) -> Palette {
        match &self.pick {
            Pick::Own(i) => self.own.get(*i).cloned(),
            Pick::Ready(name) => READY.iter().find(|(known, _)| known == name).map(make),
        }
        .unwrap_or_else(|| ready().next().unwrap())
    }

    /// The colours in use, in order. None where every scene has its own.
    pub fn tones(&self) -> Option<[Tone; STOPS]> {
        let shade = |(turn, light): (f32, f32)| self.tone.turned(turn).lighter(light);
        Some(match self.paint {
            Paint::Scene => return None,
            Paint::Single => [-0.7, -0.35, 0.0, 0.35, 0.7].map(|light| shade((0.0, light))),
            Paint::Harmony => self.harmony.steps().map(shade),
            // Not evenly around the wheel, because that has a lot of green.
            Paint::Rainbow => [0.0, 0.11, 0.36, 0.57, 0.80].map(|hue| Tone { hue, saturation: 0.9, value: 1.0 }),
            Paint::Palette => self.palette().tones,
        })
    }

    /// The wheel already has a handle to turn where the colours come from it.
    pub fn can_turn(&self) -> bool {
        matches!(self.paint, Paint::Scene | Paint::Palette)
    }

    pub fn ink(&self) -> Ink {
        let mut ink = Ink {
            stops: None,
            rising: [[0.0; 3]; STOPS],
            rainbow: self.paint == Paint::Rainbow,
            turn: if self.can_turn() { self.turn } else { 0.0 },
            vividness: self.vividness,
        };
        if let Some(tones) = self.tones() {
            let stops = tones.map(|tone| ink.tune(tone.rgb()));
            ink.rising = stops;
            ink.rising.sort_by(|a, b| light(*a).total_cmp(&light(*b)));
            ink.stops = Some(stops);
        }
        ink
    }

    /// After reading a file that anyone could have edited.
    fn tidy(&mut self) {
        self.tone.tidy();
        self.turn = self.turn.clamp(-0.5, 0.5);
        self.vividness = self.vividness.clamp(0.0, Self::MOST_VIVID);
        self.speed = self.speed.clamp(0.0, Self::FASTEST);
        self.own.truncate(MOST_PALETTES);
        for palette in &mut self.own {
            palette.name = palette.name.chars().take(LONGEST_NAME).collect();
            palette.tones.iter_mut().for_each(Tone::tidy);
        }
        if matches!(self.pick, Pick::Own(i) if i >= self.own.len()) {
            self.pick = Pick::default();
        }
    }
}

pub fn tidy(motion: &mut Motion, colors: &mut Colors) {
    motion.tidy();
    colors.tidy();
}

fn light([r, g, b]: Rgb) -> f32 {
    0.30 * r + 0.59 * g + 0.11 * b
}

/// The chosen colours, worked out for one frame.
pub struct Ink {
    /// The chosen colours in order, or none for those of the scene.
    stops: Option<[Rgb; STOPS]>,
    /// The same from dark to light.
    rising: [Rgb; STOPS],
    rainbow: bool,
    turn: f32,
    vividness: f32,
}

impl Ink {
    /// Turns a colour around the wheel and makes it more or less vivid.
    fn tune(&self, color: Rgb) -> Rgb {
        let color = if self.turn == 0.0 { color } else { Tone::from_rgb(color).turned(self.turn).rgb() };
        self.enliven(color)
    }

    fn enliven(&self, color: Rgb) -> Rgb {
        if self.vividness == 1.0 {
            return color;
        }
        // By eye alone a pure blue would get nearly black.
        let gray = (light(color) + color[0].max(color[1]).max(color[2])) * 0.5;
        color.map(|c| (gray + (c - gray) * self.vividness).max(0.0))
    }

    /// For a line or dot that asks for a place on the wheel. Chosen colours take the place of the
    /// wheel, so what had different colours still does.
    pub fn at(&self, place: f32, saturation: f32, value: f32) -> Rgb {
        let Some(stops) = self.stops.filter(|_| !self.rainbow) else {
            return self.enliven(hue(place + self.turn, saturation, value));
        };
        let x = place.rem_euclid(1.0) * STOPS as f32;
        let (i, t) = (x as usize % STOPS, x.fract());
        let (from, to) = (stops[i], stops[(i + 1) % STOPS]);
        let t = t * t * (3.0 - 2.0 * t);
        let color: Rgb = std::array::from_fn(|c| from[c] + (to[c] - from[c]) * t);
        let high = color[0].max(color[1]).max(color[2]);
        // The dark end of a palette is for the background. A line in it would be hard to see.
        let lift = value * (0.6 / high.max(0.02)).max(1.0);
        // Scenes ask for 0.85 when they mean a full colour.
        let pale = 1.0 - (saturation / 0.85).min(1.0);
        color.map(|c| (c + (high - c) * pale) * lift)
    }

    /// For a line that has one colour of its own.
    pub fn instead_of(&self, color: Rgb, place: f32) -> Rgb {
        if self.stops.is_some() { self.at(place, 0.85, 1.0) } else { self.tune(color) }
    }

    /// Gives a look the chosen colours.
    pub fn dress(&self, look: &mut Look) {
        let solid = |[r, g, b]: Rgb| [r, g, b, 1.0];
        let Some(stops) = self.stops else {
            for color in look.palette.iter_mut().chain([&mut look.bar_low, &mut look.bar_high, &mut look.bar_peak]) {
                let [r, g, b, a] = *color;
                let [r, g, b] = self.tune([r, g, b]);
                *color = [r, g, b, a];
            }
            return;
        };
        // Flames and bars go from dark to light, whatever order the palette is in.
        let rises = look.cycling == 0.0 || look.bars > 0.0;
        look.palette = if rises && !self.rainbow { self.rising } else { stops }.map(solid);
        look.bar_mix = 1.0;
        let top = self.rising[STOPS - 1];
        look.bar_peak = solid(top.map(|c| c + (1.0 - c) * 0.4));
        if self.rainbow {
            look.bar_across = 1.0;
            if look.cycling == 0.0 {
                // From dark to bright would be a flame of mostly one colour.
                look.across = 1.0;
                look.palette_bands = 0.3;
            }
            look.cycling = 1.0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colors_survive_the_wheel_and_hex() {
        for text in ["#000000", "#ffffff", "#808080", "#ff0000", "#12c2a9", "#3a4fd8", "#fffbd0"] {
            assert_eq!(Tone::from_hex(text).unwrap().hex(), text);
        }
        assert_eq!(Tone::from_hex(" 12C2A9 ").unwrap().hex(), "#12c2a9");
        for text in ["", "#12c2a", "#12c2a99", "#12c2ag", "#+1c2a9", "ärger"] {
            assert_eq!(Tone::from_hex(text), None, "{text}");
        }
    }

    #[test]
    fn a_harmony_starts_with_the_picked_color() {
        let tone = Tone { hue: 0.3, saturation: 0.7, value: 0.9 };
        for ((harmony, name), count) in Harmony::ALL.into_iter().zip([5, 2, 3, 3, 4, 5]) {
            let corners = harmony.corners(tone);
            assert_eq!(corners[0], tone, "{name}");
            assert_eq!(corners.len(), count, "{name}");
        }
    }

    #[test]
    fn black_and_white_has_no_color() {
        for (paint, ..) in Paint::ALL {
            let ink = Colors { paint, vividness: 0.0, ..Default::default() }.ink();
            for i in 0..20 {
                let [r, g, b] = ink.at(i as f32 / 20.0, 0.85, 1.0);
                assert!((r - g).abs() < 1e-5 && (g - b).abs() < 1e-5 && r > 0.2, "{paint:?} {r} {g} {b}");
            }
        }
    }

    #[test]
    fn one_color_stays_that_color() {
        let colors = Colors { paint: Paint::Single, tone: Tone { hue: 0.9, saturation: 0.8, value: 1.0 }, ..Default::default() };
        for i in 0..50 {
            let tone = Tone::from_rgb(colors.ink().at(i as f32 / 50.0, 0.85, 1.0));
            assert!((tone.hue - 0.9).abs() < 0.01 && tone.value >= 0.6, "{tone:?}");
        }
    }

    #[test]
    fn a_palette_that_is_gone_leaves_a_picture() {
        let mut colors = Colors { paint: Paint::Palette, pick: Pick::Own(3), ..Default::default() };
        assert_eq!(colors.palette().name, READY[0].0);
        colors.tidy();
        assert_eq!(colors.pick, Pick::default());
        colors.pick = Pick::Ready("From a later version".into());
        assert_eq!(colors.palette().name, READY[0].0);
    }
}
