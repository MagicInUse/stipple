//! Puts sounds that arrive separately together: the streams of one app, or what the computer plays
//! and the microphone.

use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};

/// Adds up streams that arrive separately, each under a number of its own.
pub struct Mix {
    /// Streams start at different times and their clocks differ a little. A stream that is ahead waits
    /// for the others with this many frames at most, so it also bounds how late the picture can be.
    most: usize,
    waiting: HashMap<u32, (VecDeque<[f32; 2]>, Instant)>,
}

impl Mix {
    /// A stream that has been quiet for this long doesn't hold up the others.
    const PATIENCE: Duration = Duration::from_millis(60);

    pub fn new(most: usize) -> Self {
        Self { most, waiting: HashMap::new() }
    }

    pub fn add(&mut self, stream: u32, frames: &[[f32; 2]], now: Instant) {
        let (queue, heard) = self.waiting.entry(stream).or_insert_with(|| (VecDeque::new(), now));
        *heard = now;
        queue.extend(frames);
        let extra = queue.len().saturating_sub(self.most);
        queue.drain(..extra);
    }

    /// What every stream that is still playing has delivered by now.
    pub fn take(&mut self, now: Instant) -> Vec<[f32; 2]> {
        self.waiting.retain(|_, (queue, heard)| !queue.is_empty() || now - *heard < Self::PATIENCE);
        let active = self.waiting.values().filter(|(_, heard)| now - *heard < Self::PATIENCE);
        let ready = active.map(|(queue, _)| queue.len()).min().unwrap_or(0);
        let mut sum = vec![[0.0; 2]; ready];
        for (queue, _) in self.waiting.values_mut() {
            for (out, frame) in sum.iter_mut().zip(queue.drain(..ready.min(queue.len()))) {
                out[0] += frame[0];
                out[1] += frame[1];
            }
        }
        sum
    }

    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pub fn remove(&mut self, stream: u32) {
        self.waiting.remove(&stream);
    }
}

/// Makes a microphone fit to be shown together with music.
///
/// The hiss of a microphone never ends, so on its own it would keep the picture from ever going dark.
/// It is only let through while it is well above its own background. And speech is recorded much
/// quieter than music is played, so it is brought to a similar level.
pub struct Voice {
    /// Frames looked at together, a hundredth of a second.
    window: usize,
    pending: Vec<[f32; 2]>,
    /// How loud the background is.
    floor: f32,
    /// How loud the voice is, while there is one.
    level: f32,
    /// Windows left until it closes again.
    open_for: u32,
    gain: f32,
}

impl Voice {
    /// The least background to reckon with, about -70 dB.
    const LEAST_FLOOR: f32 = 0.000_3;
    /// The background may be louder than thought, so the guess goes up by about 2 dB a second. Every
    /// pause between words brings it back down.
    const FLOOR_RISE: f32 = 1.002_3;
    /// 12 dB above the background counts as a voice.
    const ABOVE_FLOOR: f32 = 4.0;
    /// Keeps the ends of words and short pauses.
    const STAYS_OPEN: u32 = 40;
    const WANTED_LEVEL: f32 = 0.12;
    const MOST_GAIN: f32 = 10.0;

    pub fn new(rate: f32) -> Self {
        let window = (rate / 100.0).max(1.0) as usize;
        Self { window, pending: Vec::new(), floor: 1.0, level: Self::WANTED_LEVEL, open_for: 0, gain: 0.0 }
    }

    /// Takes what the microphone delivered and appends what should be shown of it to `out`. Silence
    /// comes out as silence, so the two stay in step.
    pub fn pass(&mut self, frames: &[[f32; 2]], out: &mut Vec<[f32; 2]>) {
        self.pending.extend_from_slice(frames);
        let whole = self.pending.len() - self.pending.len() % self.window;
        for start in (0..whole).step_by(self.window) {
            let window = &self.pending[start..start + self.window];
            let power: f32 = window.iter().map(|f| (f[0] * f[0] + f[1] * f[1]) * 0.5).sum();
            let loud = (power / self.window as f32).sqrt();
            // A driver that delivers nonsense counts as silent.
            let loud = if loud.is_finite() { loud } else { 0.0 };

            self.floor = loud.min(self.floor * Self::FLOOR_RISE).max(Self::LEAST_FLOOR);
            if loud > self.floor * Self::ABOVE_FLOOR {
                self.open_for = Self::STAYS_OPEN;
                let speed = if loud > self.level { 0.3 } else { 0.01 };
                self.level += (loud - self.level) * speed;
            } else {
                self.open_for = self.open_for.saturating_sub(1);
            }

            let target = if self.open_for > 0 { (Self::WANTED_LEVEL / self.level).clamp(1.0, Self::MOST_GAIN) } else { 0.0 };
            // Opens within a window, closes over several. A jump would show up as a click.
            let next = if target >= self.gain { target } else { (self.gain - 0.1 * self.gain.max(1.0)).max(target) };
            for (i, frame) in window.iter().enumerate() {
                let gain = self.gain + (next - self.gain) * (i + 1) as f32 / self.window as f32;
                out.push(frame.map(|s| if gain > 0.0 && s.is_finite() { s * gain } else { 0.0 }));
            }
            self.gain = next;
        }
        self.pending.drain(..whole);
    }
}

/// Brings one stream to the sample rate of another by drawing straight lines between samples. Good
/// enough to look at.
#[cfg_attr(target_os = "linux", allow(dead_code))]
pub struct Resampler {
    /// Input frames per output frame.
    step: f64,
    /// Where the next output frame lies, counted from `last`.
    at: f64,
    last: [f32; 2],
}

#[cfg_attr(target_os = "linux", allow(dead_code))]
impl Resampler {
    pub fn new(from: f32, to: f32) -> Self {
        Self { step: f64::from(from) / f64::from(to), at: 1.0, last: [0.0; 2] }
    }

    pub fn pass(&mut self, frames: &[[f32; 2]], out: &mut Vec<[f32; 2]>) {
        for &frame in frames {
            while self.at <= 1.0 {
                let part = self.at as f32;
                out.push([0, 1].map(|c| self.last[c] + (frame[c] - self.last[c]) * part));
                self.at += self.step;
            }
            self.at -= 1.0;
            self.last = frame;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: f32 = 48_000.0;

    #[test]
    fn streams_are_added_up() {
        let now = Instant::now();
        let mut mix = Mix::new(4800);
        mix.add(1, &[[0.25, 0.0]; 10], now);
        assert_eq!(mix.take(now), vec![[0.25, 0.0]; 10]);
        mix.add(1, &[[0.25, 0.0]; 10], now);
        mix.add(2, &[[0.5, 1.0]; 4], now);
        assert_eq!(mix.take(now), vec![[0.75, 1.0]; 4]);
        mix.add(2, &[[0.5, 1.0]; 6], now);
        assert_eq!(mix.take(now), vec![[0.75, 1.0]; 6]);
    }

    #[test]
    fn a_silent_stream_does_not_hold_up_the_others() {
        let start = Instant::now();
        let mut mix = Mix::new(4800);
        mix.add(1, &[[1.0; 2]; 2], start);
        assert_eq!(mix.take(start).len(), 2);
        let later = start + Mix::PATIENCE;
        mix.add(2, &[[0.5; 2]; 8], later);
        assert_eq!(mix.take(later), vec![[0.5; 2]; 8]);
    }

    #[test]
    fn a_faster_clock_does_not_make_the_picture_late() {
        let now = Instant::now();
        let mut mix = Mix::new(100);
        for _ in 0..1000 {
            mix.add(1, &[[1.0; 2]; 11], now);
            mix.add(2, &[[1.0; 2]; 10], now);
            assert_eq!(mix.take(now).len(), 10);
        }
        assert!(mix.waiting[&1].0.len() <= 100);
    }

    fn tone(hz: f32, level: f32, seconds: f32, rate: f32) -> Vec<[f32; 2]> {
        let wave = |i: usize| level * 2f32.sqrt() * (std::f32::consts::TAU * hz * i as f32 / rate).sin();
        (0..(seconds * rate) as usize).map(|i| [wave(i); 2]).collect()
    }

    fn loudness(frames: &[[f32; 2]]) -> f32 {
        (frames.iter().map(|f| f[0] * f[0]).sum::<f32>() / frames.len() as f32).sqrt()
    }

    fn hiss(level: f32, seconds: f32) -> Vec<[f32; 2]> {
        let mut noise = 0x1234_5678u32;
        (0..(seconds * RATE) as usize)
            .map(|_| {
                noise ^= noise << 13;
                noise ^= noise >> 17;
                noise ^= noise << 5;
                [(noise as f32 / u32::MAX as f32 * 2.0 - 1.0) * level * 3f32.sqrt(); 2]
            })
            .collect()
    }

    /// Passes it in uneven pieces, the way devices deliver.
    fn heard(voice: &mut Voice, frames: &[[f32; 2]]) -> Vec<[f32; 2]> {
        let mut out = Vec::new();
        for piece in frames.chunks(441) {
            voice.pass(piece, &mut out);
        }
        out
    }

    #[test]
    fn a_quiet_room_is_silent() {
        for level in [0.0, 0.000_2, 0.003, 0.02] {
            let mut voice = Voice::new(RATE);
            let out = heard(&mut voice, &hiss(level, 5.0));
            assert!(out.iter().all(|f| *f == [0.0; 2]), "background of {level}");
        }
    }

    #[test]
    fn a_microphone_that_is_switched_on_goes_quiet_again() {
        let mut voice = Voice::new(RATE);
        heard(&mut voice, &hiss(0.0, 1.0));
        let out = heard(&mut voice, &hiss(0.003, 10.0));
        assert_eq!(loudness(&out[out.len() - 4800..]), 0.0);
    }

    #[test]
    fn speech_is_let_through_and_lifted() {
        let mut voice = Voice::new(RATE);
        heard(&mut voice, &hiss(0.001, 1.0));
        // Words of a third of a second with short pauses, at a usual level for a microphone.
        for _ in 0..20 {
            heard(&mut voice, &tone(220.0, 0.03, 0.3, RATE));
            heard(&mut voice, &hiss(0.001, 0.1));
        }
        let word = heard(&mut voice, &tone(220.0, 0.03, 0.3, RATE));
        assert!((0.09..0.15).contains(&loudness(&word)), "{}", loudness(&word));
        let after = heard(&mut voice, &hiss(0.001, 2.0));
        assert_eq!(loudness(&after[48_000..]), 0.0);
    }

    #[test]
    fn loud_speech_is_not_made_louder_and_nonsense_does_no_harm() {
        let mut voice = Voice::new(RATE);
        heard(&mut voice, &[[f32::NAN; 2]; 4800]);
        heard(&mut voice, &tone(220.0, 0.3, 0.5, RATE));
        let out = heard(&mut voice, &tone(220.0, 0.3, 0.5, RATE));
        assert!((loudness(&out[1000..]) - 0.3).abs() < 0.01, "{}", loudness(&out[1000..]));
    }

    #[test]
    fn other_sample_rates_keep_their_pitch() {
        for from in [16_000.0, 44_100.0, 48_000.0, 96_000.0] {
            let mut resampler = Resampler::new(from, RATE);
            let mut out = Vec::new();
            for piece in tone(440.0, 0.2, 1.0, from).chunks(441) {
                resampler.pass(piece, &mut out);
            }
            assert!(out.len().abs_diff(48_000) <= 2, "{from}: {} frames", out.len());
            let rises = out.windows(2).filter(|w| w[0][0] <= 0.0 && w[1][0] > 0.0).count();
            assert!(rises.abs_diff(440) <= 1, "{from}: {rises} Hz");
            assert!((loudness(&out) - 0.2).abs() < 0.01, "{from}: {}", loudness(&out));
        }
    }
}
