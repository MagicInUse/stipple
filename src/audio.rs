//! Gets samples of what the computer is playing into a ring buffer.
//!
//! On Windows, opening an *input* stream on an *output* device makes cpal use WASAPI loopback,
//! so nothing has to be installed and the sound itself is not touched. Capturing a single
//! program goes through `apps.rs` instead.

use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{ErrorKind, SampleFormat};
use serde::{Deserialize, Serialize};

use crate::apps::App;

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
            Source::Output(device) | Source::Input(device) => &device.name,
            Source::App { name, .. } => name,
        }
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
    /// One line about what is being listened to, or why nothing is.
    pub text: String,
}

impl Shared {
    fn new(source: Source) -> Arc<Self> {
        Arc::new(Self {
            ring: Mutex::new(Ring { data: vec![[0.0; 2]; RING], pos: 0, last_write: None }),
            status: Mutex::new(Status { sample_rate: 48_000.0, listening: false, text: String::new() }),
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

    fn ask_to_reopen(&self) {
        *self.reopen.lock().unwrap() = true;
        self.reopen_signal.notify_all();
    }

    /// Waits a while; true means someone asked to open the source again.
    fn reopen_asked(&self) -> bool {
        let guard = self.reopen.lock().unwrap();
        *self.reopen_signal.wait_timeout_while(guard, DEVICE_CHECK, |asked| !*asked).unwrap().0
    }

    fn write(&self, frames: impl Iterator<Item = [f32; 2]>) {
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
                #[cfg(windows)]
                let _ = wasapi::initialize_mta();
                work(&shared);
            })
            .expect("start the audio threads");
    }
    shared
}

/// An open capture. Dropping it stops the sound coming in.
enum Open {
    Device { _stream: cpal::Stream, id: Option<String> },
    #[cfg(windows)]
    App(crate::apps::Capture),
}

fn run(shared: &Arc<Shared>) {
    let mut last_text = String::new();
    loop {
        *shared.reopen.lock().unwrap() = false;
        let source = shared.source.lock().unwrap().clone();
        let (open, status) = match open(shared, &source) {
            Ok((open, sample_rate, text)) => (Some(open), Status { sample_rate, listening: true, text }),
            Err(text) => (None, Status { sample_rate: 48_000.0, listening: false, text }),
        };
        if status.text != last_text {
            log::info!("{}", status.text);
            last_text.clone_from(&status.text);
        }
        *shared.status.lock().unwrap() = status;
        while !shared.reopen_asked() {
            if !open.as_ref().is_some_and(|o| still_right(o, &source)) {
                break;
            }
        }
        drop(open);
        shared.forget_samples();
    }
}

/// Follows the default device when headphones are plugged in, and an app when it restarts.
fn still_right(open: &Open, source: &Source) -> bool {
    match (open, source) {
        (Open::Device { id, .. }, Source::Everything) => {
            let now = default_device().and_then(|d| device_id(&d));
            now.is_none() || now == *id
        }
        // A chosen device reports by itself when it goes away.
        (Open::Device { .. }, _) => true,
        #[cfg(windows)]
        (Open::App(capture), Source::App { exe, .. }) => {
            crate::apps::find(exe, Some(capture.pid)) == Some(capture.pid)
        }
        #[cfg(windows)]
        (Open::App(_), _) => false,
    }
}

fn device_id(device: &cpal::Device) -> Option<String> {
    device.id().ok().map(|id| id.to_string())
}

/// Outputs can only be listened to where the system offers loopback.
const HAS_LOOPBACK: bool = cfg!(any(windows, target_os = "macos"));

fn default_device() -> Option<cpal::Device> {
    let host = cpal::default_host();
    if HAS_LOOPBACK {
        // cpal's default device is a placeholder that Windows activates in a special way.
        // Loopback is documented for real endpoints, so look up the one it stands for.
        let default = host.default_output_device()?;
        let id = device_id(&default);
        let endpoint = host.output_devices().ok()?.find(|d| id.is_some() && device_id(d) == id);
        endpoint.or(Some(default))
    } else {
        // Linux has no loopback on outputs; use the default input, which can be set to a monitor.
        host.default_input_device()
    }
}

fn devices(outputs: bool) -> Vec<cpal::Device> {
    let host = cpal::default_host();
    let found = if outputs { host.output_devices() } else { host.input_devices() };
    found.map(|d| d.collect()).unwrap_or_default()
}

fn open(shared: &Arc<Shared>, source: &Source) -> Result<(Open, f32, String), String> {
    let (device, output) = match source {
        Source::Everything => (default_device().ok_or("No audio output found")?, HAS_LOOPBACK),
        Source::Output(wanted) | Source::Input(wanted) => {
            let output = matches!(source, Source::Output(_));
            let device = devices(output).into_iter().find(|d| device_id(d).as_ref() == Some(&wanted.id));
            (device.ok_or_else(|| format!("{} isn't connected", wanted.name))?, output)
        }
        #[cfg(windows)]
        Source::App { exe, name } => {
            let pid = crate::apps::find(exe, None).ok_or_else(|| format!("Waiting for {name} to open"))?;
            let (frames, ended) = (shared.clone(), shared.clone());
            let capture = crate::apps::Capture::start(
                pid,
                move |block| frames.write(block.iter().copied()),
                move || ended.ask_to_reopen(),
            )
            .map_err(|e| format!("Can't listen to {name}: {e}"))?;
            return Ok((Open::App(capture), crate::apps::RATE as f32, format!("Listening to {name}")));
        }
        #[cfg(not(windows))]
        Source::App { name, .. } => return Err(format!("Can't listen to only {name} on this system")),
    };
    let name = device.to_string();
    let problem = |e: cpal::Error| format!("Can't listen to {name}: {e}");
    let config = if output { device.default_output_config() } else { device.default_input_config() }.map_err(problem)?;
    let sample_rate = config.sample_rate() as f32;
    let stream = stream(shared, &device, config).map_err(|e| format!("Can't listen to {name}: {e}"))?;
    let id = device_id(&device);
    Ok((Open::Device { _stream: stream, id }, sample_rate, format!("Listening to {name}")))
}

fn stream(shared: &Arc<Shared>, device: &cpal::Device, config: cpal::SupportedStreamConfig) -> Result<cpal::Stream, String> {
    let format = config.sample_format();
    let stream_config: cpal::StreamConfig = config.into();
    let channels = stream_config.channels.max(1) as usize;

    let on_error = {
        let shared = shared.clone();
        move |e: cpal::Error| match e.kind() {
            ErrorKind::Xrun | ErrorKind::RealtimeDenied => log::debug!("audio: {e}"),
            _ => {
                log::warn!("audio stream: {e}");
                shared.ask_to_reopen();
            }
        }
    };

    macro_rules! build {
        ($t:ty) => {{
            let shared = shared.clone();
            device.build_input_stream(
                stream_config,
                move |data: &[$t], _: &cpal::InputCallbackInfo| {
                    shared.write(data.chunks_exact(channels).map(|f| {
                        let left = cpal::Sample::to_sample::<f32>(f[0]);
                        let right = f.get(1).map_or(left, |s| cpal::Sample::to_sample::<f32>(*s));
                        [left, right]
                    }));
                },
                on_error,
                None,
            )
        }};
    }
    let stream = match format {
        SampleFormat::F32 => build!(f32),
        SampleFormat::I16 => build!(i16),
        SampleFormat::I24 => build!(cpal::I24),
        SampleFormat::I32 => build!(i32),
        other => return Err(format!("unsupported sample format {other}")),
    }
    .map_err(|e| e.to_string())?;
    stream.play().map_err(|e| e.to_string())?;
    log::info!("{channels} channels, {} Hz, {format}", stream_config.sample_rate);
    Ok(stream)
}

fn keep_list(shared: &Arc<Shared>) {
    loop {
        drop(shared.listing_signal.wait_while(shared.listing.lock().unwrap(), |on| !*on).unwrap());
        let named = |outputs| {
            let list = devices(outputs).into_iter();
            list.filter_map(|d| Some(Device { id: device_id(&d)?, name: d.to_string() })).collect()
        };
        let available = Available {
            ready: true,
            #[cfg(windows)]
            apps: crate::apps::list(),
            #[cfg(not(windows))]
            apps: Vec::new(),
            outputs: if HAS_LOOPBACK { named(true) } else { Vec::new() },
            inputs: named(false),
        };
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
