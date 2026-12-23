//! Gets samples of what the computer is playing into a ring buffer.
//!
//! The listening itself is done by `pulse.rs` on Linux and by `devices.rs` everywhere else.

use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::apps::App;
#[cfg(not(target_os = "linux"))]
use crate::devices as system;
#[cfg(target_os = "linux")]
use crate::pulse as system;

pub const RING: usize = 1 << 14;

/// Loopback delivers no packets at all while nothing is playing, so samples older than this
/// are treated as silence instead of being shown as a frozen picture.
const STALE: Duration = Duration::from_millis(120);
const DEVICE_CHECK: Duration = Duration::from_secs(2);
const LIST_REFRESH: Duration = Duration::from_millis(1500);

/// What to listen to.
#[derive(Clone, PartialEq, Debug, Default, Serialize, Deserialize)]
pub enum Source {
    /// Whatever the default output device plays.
    #[default]
    Everything,
    /// The same, together with the default microphone.
    EverythingAndVoice,
    Output(Device),
    Input(Device),
    App { exe: String, name: String },
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Device {
    pub id: String,
    pub name: String,
}

impl Source {
    pub fn name(&self) -> &str {
        match self {
            Source::Everything => "everything you hear",
            Source::EverythingAndVoice => "everything you hear & say",
            Source::Output(device) | Source::Input(device) => &device.name,
            Source::App { name, .. } => name,
        }
    }

    /// What the log says instead of a name.
    fn kind(&self) -> &'static str {
        match self {
            Source::Everything => "the default output",
            Source::EverythingAndVoice => "the default output and microphone",
            Source::Output(_) => "a chosen output",
            Source::Input(_) => "a chosen input",
            Source::App { .. } => "one app",
        }
    }
}

/// A line about the source. The screen names the app or device; the log doesn't, because people
/// attach it to public issues.
pub struct Line {
    shown: String,
    logged: String,
    incomplete: bool,
}

impl Line {
    /// `words` puts a name into the sentence.
    pub fn new(source: &Source, name: &str, words: impl Fn(&str) -> String) -> Self {
        Self { shown: words(name), logged: words(source.kind()), incomplete: false }
    }

    /// For when the computer is heard, but `why` the microphone isn't.
    pub fn without_microphone(output: &str, why: &str) -> Self {
        let line = Self::new(&Source::Everything, output, |n| format!("Listening to {n}, but not to you: {why}"));
        Self { incomplete: true, ..line }
    }
}

/// For lines that name nothing.
impl<T: Into<String>> From<T> for Line {
    fn from(text: T) -> Self {
        let shown = text.into();
        Self { logged: shown.clone(), shown, incomplete: false }
    }
}

/// What can be picked right now.
#[derive(Clone, Debug, Default)]
pub struct Available {
    pub ready: bool,
    pub apps: Vec<App>,
    pub outputs: Vec<Device>,
    pub inputs: Vec<Device>,
}

struct Ring {
    data: Vec<[f32; 2]>,
    pos: usize,
    last_write: Option<Instant>,
}

pub struct Shared {
    ring: Mutex<Ring>,
    status: Mutex<Status>,
    source: Mutex<Source>,
    /// Set to make the audio thread look at the source again.
    reopen: Mutex<bool>,
    reopen_signal: Condvar,
    available: Mutex<Available>,
    /// Whether the menu is open and wants `available` kept fresh.
    listing: Mutex<bool>,
    listing_signal: Condvar,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Status {
    pub sample_rate: f32,
    pub listening: bool,
    /// Listening, but not to all that was asked for.
    pub incomplete: bool,
    /// One line about what is being listened to, or why nothing is.
    pub text: String,
}

impl Shared {
    fn new(source: Source) -> Arc<Self> {
        Arc::new(Self {
            ring: Mutex::new(Ring { data: vec![[0.0; 2]; RING], pos: 0, last_write: None }),
            status: Mutex::new(Status { sample_rate: 48_000.0, listening: false, incomplete: false, text: String::new() }),
            source: Mutex::new(source),
            reopen: Mutex::new(false),
            reopen_signal: Condvar::new(),
            available: Mutex::default(),
            listing: Mutex::new(false),
            listing_signal: Condvar::new(),
        })
    }

    pub fn status(&self) -> Status {
        self.status.lock().unwrap().clone()
    }

    /// Switches to another source; the audio thread picks it up right away.
    pub fn listen_to(&self, source: Source) {
        *self.source.lock().unwrap() = source;
        self.ask_to_reopen();
    }

    pub fn available(&self) -> Available {
        self.available.lock().unwrap().clone()
    }

    /// Keeps the list of sources fresh while `on`. Looking them up takes a moment, so it
    /// happens on its own thread and only while somebody is looking.
    pub fn keep_listing(&self, on: bool) {
        let mut listing = self.listing.lock().unwrap();
        if on && !*listing {
            self.listing_signal.notify_all();
        }
        *listing = on;
    }

    pub fn ask_to_reopen(&self) {
        *self.reopen.lock().unwrap() = true;
        self.reopen_signal.notify_all();
    }

    /// Waits a while; true means someone asked to open the source again.
    fn reopen_asked(&self) -> bool {
        let guard = self.reopen.lock().unwrap();
        *self.reopen_signal.wait_timeout_while(guard, DEVICE_CHECK, |asked| !*asked).unwrap().0
    }

    pub fn write(&self, frames: impl Iterator<Item = [f32; 2]>) {
        let mut ring = self.ring.lock().unwrap();
        for frame in frames {
            let pos = ring.pos;
            ring.data[pos] = frame;
            ring.pos = (pos + 1) % RING;
        }
        ring.last_write = Some(Instant::now());
    }

    fn forget_samples(&self) {
        let mut ring = self.ring.lock().unwrap();
        ring.data.fill([0.0; 2]);
        ring.last_write = None;
    }

    /// Copies the newest samples into `out`, oldest first. Returns false (and zeros) when
    /// nothing has arrived recently.
    pub fn latest(&self, out: &mut [[f32; 2]]) -> bool {
        let ring = self.ring.lock().unwrap();
        if ring.last_write.is_none_or(|t| t.elapsed() > STALE) {
            out.fill([0.0; 2]);
            return false;
        }
        let start = ring.pos + RING - out.len();
        for (i, slot) in out.iter_mut().enumerate() {
            *slot = ring.data[(start + i) % RING];
        }
        true
    }
}

/// Starts listening on background threads that live as long as the program.
pub fn start(source: Source) -> Arc<Shared> {
    let shared = Shared::new(source);
    for (name, work) in [("audio", run as fn(&Arc<Shared>)), ("audio list", keep_list)] {
        let shared = shared.clone();
        std::thread::Builder::new()
            .name(name.into())
            .spawn(move || {
                system::prepare_thread();
                work(&shared);
            })
            .expect("start the audio threads");
    }
    shared
}

fn run(shared: &Arc<Shared>) {
    let mut last_text = String::new();
    loop {
        *shared.reopen.lock().unwrap() = false;
        let source = shared.source.lock().unwrap().clone();
        let (open, sample_rate, line) = match system::open(shared, &source) {
            Ok((open, sample_rate, line)) => (Some(open), sample_rate, line),
            Err(line) => (None, 48_000.0, line),
        };
        let status = Status { sample_rate, listening: open.is_some(), incomplete: line.incomplete, text: line.shown };
        if status.text != last_text {
            log::info!("{}", line.logged);
            last_text.clone_from(&status.text);
        }
        *shared.status.lock().unwrap() = status;
        while !shared.reopen_asked() {
            if !open.as_ref().is_some_and(|o| system::still_right(o, &source)) {
                break;
            }
        }
        drop(open);
        shared.forget_samples();
    }
}

fn keep_list(shared: &Arc<Shared>) {
    loop {
        drop(shared.listing_signal.wait_while(shared.listing.lock().unwrap(), |on| !*on).unwrap());
        let available = system::available();
        *shared.available.lock().unwrap() = available;
        std::thread::sleep(LIST_REFRESH);
    }
}

/// A small synthetic track (kick, bass, hats, chords), used for the offline renderer and
/// `--demo` so the visuals can be checked without any sound playing.
pub struct DemoTrack {
    sample: u64,
    noise: u32,
    phases: [f32; 6],
}

pub const DEMO_RATE: f32 = 48_000.0;

impl DemoTrack {
    pub fn new() -> Self {
        Self { sample: 0, noise: 0x1234_5678, phases: [0.0; 6] }
    }

    fn next(&mut self) -> [f32; 2] {
        use std::f32::consts::TAU;
        let t = self.sample as f32 / DEMO_RATE;
        self.sample += 1;
        self.noise ^= self.noise << 13;
        self.noise ^= self.noise >> 17;
        self.noise ^= self.noise << 5;
        let noise = self.noise as f32 / u32::MAX as f32 * 2.0 - 1.0;

        let beat = t * 124.0 / 60.0;
        let since_beat = beat.fract() * 60.0 / 124.0;
        let kick = (TAU * (48.0 * since_beat + 5.0 * (1.0 - (-since_beat * 28.0).exp()))).sin()
            * (-since_beat * 7.0).exp();
        let since_hat = ((beat * 2.0 + 0.5) % 1.0) * 30.0 / 124.0;
        let hat = noise * (-since_hat * 45.0).exp() * 0.22;
        let since_snare = ((beat + 1.0) % 2.0) * 60.0 / 124.0;
        let snare = noise * (-since_snare * 16.0).exp() * 0.3;

        let bar = (beat / 4.0) as usize % 4;
        let root = [55.0, 43.65, 65.41, 49.0][bar];
        let step = (beat * 2.0) as usize;
        let arp = [4.0, 6.0, 8.0, 9.0, 12.0, 9.0, 8.0, 6.0][step % 8] * [1.0, 2.0][(step / 8) % 2];
        let since_step = (beat * 2.0).fract() * 30.0 / 124.0;
        let freqs = [root, root * 4.0, root * 5.0, root * 6.0, root * arp, root * arp * 2.01];
        for (phase, f) in self.phases.iter_mut().zip(freqs) {
            *phase = (*phase + f / DEMO_RATE).fract();
        }
        let saw = |p: f32| 2.0 * p - 1.0;
        let duck = 1.0 - 0.75 * (-since_beat * 9.0).exp();
        let bass = saw(self.phases[0]) * 0.28 * duck;
        let swell = 0.6 + 0.4 * (t * 0.7).sin();
        let pad: f32 = self.phases[1..4].iter().map(|p| (p * TAU).sin()).sum::<f32>() * 0.09 * swell * duck;
        let pluck = ((self.phases[4] * TAU).sin() + 0.5 * saw(self.phases[5])) * (-since_step * 9.0).exp() * 0.2;
        let pan = (t * 0.9).sin() * 0.5;
        let mid = kick * 0.7 + bass + snare;
        [
            (mid + pad + pluck * (1.0 - pan) + hat * 0.8) * 0.5,
            (mid + pad * 0.8 + pluck * (1.0 + pan) + hat) * 0.5,
        ]
    }

    /// Pushes `frames` new samples in at the end; the length stays the same.
    pub fn fill(&mut self, history: &mut Vec<[f32; 2]>, frames: usize) {
        let length = history.len();
        history.extend((0..frames).map(|_| self.next()));
        history.drain(..history.len() - length);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_shown_but_not_logged() {
        let source = Source::App { exe: "Secret.exe".into(), name: "Secret".into() };
        let line = Line::new(&source, source.name(), |n| format!("Listening to {n}"));
        assert_eq!((&*line.shown, &*line.logged), ("Listening to Secret", "Listening to one app"));
        let line = Line::without_microphone("Secret", "there is none");
        assert!(line.shown.contains("Secret") && !line.logged.contains("Secret"));
    }
}
