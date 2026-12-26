//! Turns raw samples into what the scenes react to: a log-frequency spectrum with falling peaks,
//! a steady waveform, bass/mid/treble relative to the recent average, and beats.

use std::sync::Arc;

use rustfft::num_complex::Complex32;
use rustfft::{Fft, FftPlanner};

/// Points along the spectrum and the waveform.
pub const N: usize = 512;
pub const HISTORY: usize = 4096;
const SHORT: usize = 1024;

const LOW_HZ: f32 = 35.0;
const HIGH_HZ: f32 = 16_000.0;
/// Below this level the input counts as silence.
const SILENCE_RMS: f32 = 0.000_25;

/// What a point of the spectrum reads from the two transforms.
#[derive(Clone, Copy)]
struct Band {
    from: f32,
    to: f32,
    /// How much of it comes from the short transform.
    short: f32,
    tilt: f32,
}

pub struct Analysis {
    long: Arc<dyn Fft<f32>>,
    short: Arc<dyn Fft<f32>>,
    /// Thousands of cosines and logarithms that come out the same every frame, so they are kept.
    long_window: Vec<f32>,
    short_window: Vec<f32>,
    bands: Vec<Band>,
    bands_rate: f32,
    buffer: Vec<Complex32>,
    long_mag: Vec<f32>,
    short_mag: Vec<f32>,

    /// Automatic gain so quiet and loud sources fill the screen alike.
    level: f32,
    heard_for: f32,
    average: [f32; 3],
    bass_fast: f32,
    since_beat: f32,
    peak_speed: Vec<f32>,
    peak_hold: Vec<f32>,

    /// The spectrum as it sounds, for finding beats. The one below falls at the chosen speed.
    heard: Vec<f32>,

    /// How hard the music pushes and how fast things move, see `Motion`. They are 1 by default.
    pub force: f32,
    pub speed: f32,
    pub spectrum: Vec<f32>,
    pub peaks: Vec<f32>,
    pub wave: [Vec<f32>; 2],
    /// Around the force when a band is at its recent average, higher when it jumps out.
    pub bass: f32,
    pub mid: f32,
    pub treble: f32,
    /// Overall loudness after gain, 0..1.
    pub volume: f32,
    /// Jumps to the force on a beat and decays.
    pub beat: f32,
    /// True only on the frame a beat is found.
    pub on_beat: bool,
    pub silent_for: f32,
}

impl Analysis {
    pub fn new() -> Self {
        let mut planner = FftPlanner::new();
        Self {
            long: planner.plan_fft_forward(HISTORY),
            short: planner.plan_fft_forward(SHORT),
            long_window: window(HISTORY),
            short_window: window(SHORT),
            bands: Vec::new(),
            bands_rate: 0.0,
            buffer: Vec::new(),
            long_mag: vec![0.0; HISTORY / 2],
            short_mag: vec![0.0; SHORT / 2],
            level: 0.1,
            heard_for: 0.0,
            average: [0.0; 3],
            bass_fast: 0.0,
            since_beat: 1.0,
            peak_speed: vec![0.0; N],
            peak_hold: vec![0.0; N],
            heard: vec![0.0; N],
            force: 1.0,
            speed: 1.0,
            spectrum: vec![0.0; N],
            peaks: vec![0.0; N],
            wave: [vec![0.0; N], vec![0.0; N]],
            bass: 0.0,
            mid: 0.0,
            treble: 0.0,
            volume: 0.0,
            beat: 0.0,
            on_beat: false,
            silent_for: 0.0,
        }
    }

    /// `samples` holds the newest [`HISTORY`] frames, oldest first.
    pub fn update(&mut self, samples: &[[f32; 2]], rate: f32, dt: f32) {
        assert_eq!(samples.len(), HISTORY);
        let recent = &samples[HISTORY - SHORT..];
        let rms = (recent.iter().map(|s| (s[0] * s[0] + s[1] * s[1]) * 0.5).sum::<f32>() / SHORT as f32).sqrt();
        let silent = rms.is_nan() || rms <= SILENCE_RMS;
        self.silent_for = if silent { self.silent_for + dt } else { 0.0 };

        if !silent {
            // Settle quickly on a new source, then only follow slowly to keep the dynamics.
            self.heard_for += dt;
            let speed = match self.heard_for < 1.5 {
                true => 5.0,
                false if rms > self.level => 1.5,
                false => 0.15,
            };
            self.level += (rms - self.level) * (1.0 - (-dt * speed).exp());
            self.level = self.level.max(0.004);
        } else if self.silent_for > 2.0 {
            self.heard_for = 0.0;
        }
        let gain = if silent { 0.0 } else { 0.2 / self.level };
        self.volume = approach(self.volume, (rms * gain * 2.5).min(1.0), dt, 0.03, 0.2);

        self.update_wave(samples, gain);
        self.update_spectrum(samples, rate, gain, dt);
        self.update_beat(dt, silent);
    }

    fn update_wave(&mut self, samples: &[[f32; 2]], gain: f32) {
        // Start at a rising zero crossing so a steady tone stands still.
        const STEP: usize = 2;
        let span = N * STEP;
        let last_start = HISTORY - span - STEP;
        let mono = |i: usize| samples[i][0] + samples[i][1];
        let start = (last_start - 1200..last_start)
            .rev()
            .filter(|&i| mono(i) <= 0.0 && mono(i + 1) > 0.0)
            .max_by(|&a, &b| {
                let slope = |i: usize| mono(i + 12) - mono(i);
                slope(a).total_cmp(&slope(b))
            })
            .unwrap_or(last_start);
        for (channel, wave) in self.wave.iter_mut().enumerate() {
            for (i, out) in wave.iter_mut().enumerate() {
                let at = start + i * STEP;
                let v = (samples[at][channel] + samples[at + 1][channel]) * 0.5 * gain * self.force;
                *out = v / (1.0 + v.abs() * 0.6);
            }
        }
    }

    fn magnitudes(fft: &dyn Fft<f32>, window: &[f32], buffer: &mut Vec<Complex32>, samples: &[[f32; 2]], out: &mut [f32]) {
        let n = samples.len();
        buffer.clear();
        buffer.extend(samples.iter().zip(window).map(|(s, window)| Complex32::new((s[0] + s[1]) * 0.5 * window, 0.0)));
        fft.process(buffer);
        for (m, c) in out.iter_mut().zip(buffer.iter()) {
            *m = c.norm() * 4.0 / n as f32;
        }
    }

    fn update_spectrum(&mut self, samples: &[[f32; 2]], rate: f32, gain: f32, dt: f32) {
        Self::magnitudes(&*self.long, &self.long_window, &mut self.buffer, samples, &mut self.long_mag);
        Self::magnitudes(&*self.short, &self.short_window, &mut self.buffer, &samples[HISTORY - SHORT..], &mut self.short_mag);

        if rate != self.bands_rate {
            self.bands = bands(rate);
            self.bands_rate = rate;
        }
        // The same as `approach`, with its two speeds worked out once for all points.
        let (rise, fall) = (1.0 - (-dt / 0.018).exp(), 1.0 - (-dt / 0.13).exp());
        let slow_fall = 1.0 - (-dt * self.speed / 0.13).exp();
        for (i, band) in self.bands.iter().enumerate() {
            let long = strongest(&self.long_mag, band.from, band.to, rate / HISTORY as f32);
            let short = strongest(&self.short_mag, band.from, band.to, rate / SHORT as f32);
            let magnitude = long + (short - long) * band.short;

            let db = 20.0 * (magnitude * gain + 1e-7).log10() + band.tilt;
            let target = ((db + 46.0) / 42.0).clamp(0.0, 1.0);
            let target = target * target * (3.0 - 2.0 * target);
            self.heard[i] += (target - self.heard[i]) * if target > self.heard[i] { rise } else { fall };
            self.spectrum[i] += (target - self.spectrum[i]) * if target > self.spectrum[i] { rise } else { slow_fall };

            let value = self.spectrum[i];
            if value >= self.peaks[i] {
                self.peaks[i] = value;
                self.peak_speed[i] = 0.0;
                self.peak_hold[i] = 0.35;
            } else if self.peak_hold[i] > 0.0 {
                self.peak_hold[i] -= dt * self.speed;
            } else {
                self.peak_speed[i] += 1.6 * dt * self.speed;
                self.peaks[i] = (self.peaks[i] - self.peak_speed[i] * dt * self.speed).max(value);
            }
        }
    }

    fn update_beat(&mut self, dt: f32, silent: bool) {
        let mean = |r: std::ops::Range<usize>| {
            let n = r.len() as f32;
            self.heard[r].iter().map(|v| v * v).sum::<f32>() / n
        };
        let now = [mean(0..110), mean(150..330), mean(350..N)];
        let mut relative = [0.0; 3];
        for i in 0..3 {
            self.average[i] += (now[i] - self.average[i]) * (1.0 - (-dt / 2.5).exp());
            relative[i] = if silent { 0.0 } else { (now[i] / (self.average[i] + 0.01)).min(3.0) };
        }
        let before = self.bass_fast;
        self.bass_fast = approach(self.bass_fast, relative[0], dt, 0.01, 0.12);
        self.bass = approach(self.bass, relative[0] * self.force, dt, 0.02, 0.15);
        self.mid = approach(self.mid, relative[1] * self.force, dt, 0.03, 0.15);
        self.treble = approach(self.treble, relative[2] * self.force, dt, 0.02, 0.12);

        self.since_beat += dt;
        let rise = (self.bass_fast - before) / dt.max(1e-3);
        self.on_beat = !silent && self.since_beat > 0.24 && self.bass_fast > 1.12 && rise > 3.5;
        if self.on_beat {
            self.since_beat = 0.0;
            self.beat = self.force;
        } else {
            self.beat *= (-dt / 0.16).exp();
        }
    }

    /// Spectrum value at 0..1 from bass to treble.
    pub fn band(&self, at: f32) -> f32 {
        let x = at.clamp(0.0, 1.0) * (N - 1) as f32;
        let i = x as usize;
        let next = (i + 1).min(N - 1);
        self.spectrum[i] + (self.spectrum[next] - self.spectrum[i]) * x.fract()
    }

    /// The same, for how bright something is, and then for how far it is pushed.
    pub fn push(&self, at: f32) -> (f32, f32) {
        let level = self.band(at);
        (level, reach(level, self.force))
    }
}

/// How far a level of 0..1 reaches with some force. It never gets past 1, so that things that are
/// pushed harder still fit in the picture.
pub fn reach(level: f32, force: f32) -> f32 {
    if force == 1.0 { level } else { 1.0 - (1.0 - level.clamp(0.0, 1.0)).powf(force) }
}

/// A Hann window: it fades a stretch of sound in and out, so that its ends don't show up as noise.
fn window(length: usize) -> Vec<f32> {
    (0..length).map(|i| 0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / length as f32).cos()).collect()
}

/// The points of the spectrum for a sample rate, evenly spaced by pitch.
fn bands(rate: f32) -> Vec<Band> {
    let ratio = (HIGH_HZ.min(rate * 0.45) / LOW_HZ).ln();
    let hz = |i: f32| LOW_HZ * (ratio * i / N as f32).exp();
    (0..N)
        .map(|i| {
            let centre = hz(i as f32 + 0.5);
            Band {
                from: hz(i as f32 - 1.0),
                to: hz(i as f32 + 2.0),
                // The long window tells bass notes apart, the short one keeps treble snappy.
                short: ((centre / 400.0).log2() / 2.0).clamp(0.0, 1.0),
                // Music has less energy per band the higher it goes; tilt it level.
                tilt: 3.2 * (centre / 300.0).log2(),
            }
        })
        .collect()
}

/// Moves towards a target with separate rise and fall times, independent of frame rate.
pub fn approach(from: f32, to: f32, dt: f32, rise: f32, fall: f32) -> f32 {
    let time = if to > from { rise } else { fall };
    from + (to - from) * (1.0 - (-dt / time).exp())
}

fn strongest(mags: &[f32], from: f32, to: f32, bin_hz: f32) -> f32 {
    let (a, b) = (from / bin_hz, to / bin_hz);
    let at = |x: f32| {
        let i = x as usize;
        let lo = mags.get(i).copied().unwrap_or(0.0);
        let hi = mags.get(i + 1).copied().unwrap_or(0.0);
        lo + (hi - lo) * x.fract()
    };
    let mut best = at((a + b) * 0.5);
    for i in a.ceil() as usize..=(b as usize).min(mags.len() - 1) {
        best = best.max(mags[i]);
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::{DEMO_RATE, DemoTrack};

    fn tone(hz: f32, level: f32) -> Vec<[f32; 2]> {
        (0..HISTORY)
            .map(|i| [(std::f32::consts::TAU * hz * i as f32 / 48_000.0).sin() * level; 2])
            .collect()
    }

    fn settle(samples: &[[f32; 2]]) -> Analysis {
        let mut a = Analysis::new();
        for _ in 0..600 {
            a.update(samples, 48_000.0, 1.0 / 60.0);
        }
        a
    }

    fn loudest(a: &Analysis) -> f32 {
        let i = (0..N).max_by(|&x, &y| a.spectrum[x].total_cmp(&a.spectrum[y])).unwrap();
        LOW_HZ * ((HIGH_HZ / LOW_HZ).ln() * i as f32 / N as f32).exp()
    }

    #[test]
    fn tones_land_on_their_frequency() {
        for hz in [60.0, 250.0, 1000.0, 6000.0] {
            let found = loudest(&settle(&tone(hz, 0.02)));
            assert!((found / hz).log2().abs() < 0.25, "{hz} Hz showed up at {found} Hz");
        }
    }

    #[test]
    fn quiet_and_loud_sources_look_alike() {
        let quiet = settle(&tone(440.0, 0.03));
        let loud = settle(&tone(440.0, 0.9));
        let top = |a: &Analysis| a.spectrum.iter().copied().fold(0.0, f32::max);
        assert!((top(&quiet) - top(&loud)).abs() < 0.1);
    }

    #[test]
    fn silence_settles_to_nothing() {
        let mut a = settle(&tone(440.0, 0.5));
        for _ in 0..300 {
            a.update(&vec![[0.0; 2]; HISTORY], 48_000.0, 1.0 / 60.0);
        }
        assert!(a.silent_for > 4.9);
        assert!(a.spectrum.iter().chain(&a.peaks).chain(&a.wave[0]).all(|v| v.abs() < 0.01));
        assert!(a.bass < 0.01 && !a.on_beat);
    }

    #[test]
    fn finds_the_beat_of_the_demo_track() {
        let mut track = DemoTrack::new();
        let mut samples = vec![[0.0; 2]; HISTORY];
        let mut a = Analysis::new();
        let mut beats = 0;
        for frame in 0..60 * 20 {
            track.fill(&mut samples, 800);
            a.update(&samples, DEMO_RATE, 1.0 / 60.0);
            if frame >= 600 {
                beats += a.on_beat as i32;
            }
        }
        // 124 beats a minute for ten seconds is about 21.
        assert!((17..=25).contains(&beats), "found {beats} beats");
    }
}
