//! Listening through cpal, for everything but Linux.
//!
//! On Windows, opening an *input* stream on an *output* device makes cpal use WASAPI loopback,
//! so nothing has to be installed and the sound itself is not touched. Capturing a single
//! program goes through `apps.rs` instead.

use std::sync::{Arc, Mutex};
use std::time::Instant;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{ErrorKind, SampleFormat};

use crate::audio::{Available, Device, Line, Shared, Source};
use crate::mix::{Mix, Resampler, Voice};

/// An open capture. Dropping it stops the sound coming in.
pub enum Open {
    Device { _stream: cpal::Stream, id: Option<String> },
    /// The default output, and the default microphone if there is one that works.
    WithVoice { _output: cpal::Stream, _microphone: Option<cpal::Stream>, ids: [Option<String>; 2] },
    #[cfg(windows)]
    App { capture: crate::apps::Capture, checks: std::cell::Cell<u32> },
}

/// How many checks of an app go by between the thorough ones.
#[cfg(windows)]
const LOOK_AGAIN_EVERY: u32 = 5;

/// Follows the default device when headphones are plugged in, and an app when it restarts.
pub fn still_right(open: &Open, source: &Source) -> bool {
    match (open, source) {
        (Open::Device { id, .. }, Source::Everything) => {
            let now = default_id(HAS_LOOPBACK);
            now.is_none() || now == *id
        }
        (Open::WithVoice { ids: [output, microphone], .. }, _) => {
            let now = default_id(HAS_LOOPBACK);
            (now.is_none() || now == *output) && default_id(false) == *microphone
        }
        // A chosen device reports by itself when it goes away.
        (Open::Device { .. }, _) => true,
        #[cfg(windows)]
        (Open::App { capture, checks }, Source::App { exe, .. }) => {
            // Whether another process of the app has started to play means going through every
            // process and everything that has sound open, so that is looked up less often.
            checks.set(checks.get() + 1);
            match crate::apps::running(capture.pid) {
                Some(false) => false,
                Some(true) if !checks.get().is_multiple_of(LOOK_AGAIN_EVERY) => true,
                _ => crate::apps::find(exe, Some(capture.pid)) == Some(capture.pid),
            }
        }
        #[cfg(windows)]
        (Open::App { .. }, _) => false,
    }
}

fn device_id(device: &cpal::Device) -> Option<String> {
    device.id().ok().map(|id| id.to_string())
}

/// Outputs can only be listened to where the system offers loopback.
const HAS_LOOPBACK: bool = cfg!(any(windows, target_os = "macos"));

/// The id of the default output or microphone. It is the one `default_device` and
/// `default_microphone` end up with, without going through every device to get there.
fn default_id(output: bool) -> Option<String> {
    let host = cpal::default_host();
    let device = if output { host.default_output_device() } else { host.default_input_device() };
    device.and_then(|d| device_id(&d))
}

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
        host.default_input_device()
    }
}

fn default_microphone() -> Option<cpal::Device> {
    let default = cpal::default_host().default_input_device()?;
    let id = device_id(&default);
    // A placeholder as well.
    let endpoint = devices(false).into_iter().find(|d| id.is_some() && device_id(d) == id);
    endpoint.or(Some(default))
}

fn devices(outputs: bool) -> Vec<cpal::Device> {
    let host = cpal::default_host();
    let found = if outputs { host.output_devices() } else { host.input_devices() };
    found.map(|d| d.collect()).unwrap_or_default()
}

pub fn open(shared: &Arc<Shared>, source: &Source) -> Result<(Open, f32, Line), Line> {
    let (device, output) = match source {
        Source::EverythingAndVoice => return with_voice(shared, source),
        Source::Everything => (default_device().ok_or("No audio output found")?, HAS_LOOPBACK),
        Source::Output(wanted) | Source::Input(wanted) => {
            let output = matches!(source, Source::Output(_));
            let device = devices(output).into_iter().find(|d| device_id(d).as_ref() == Some(&wanted.id));
            (device.ok_or_else(|| Line::new(source, &wanted.name, |n| format!("{n} isn't connected")))?, output)
        }
        #[cfg(windows)]
        Source::App { exe, name } => {
            let pid = crate::apps::find(exe, None).ok_or_else(|| Line::new(source, name, |n| format!("Waiting for {n} to open")))?;
            let (frames, ended) = (shared.clone(), shared.clone());
            let capture = crate::apps::Capture::start(
                pid,
                move |block| frames.write(block.iter().copied()),
                move || ended.ask_to_reopen(),
            )
            .map_err(|e| Line::new(source, name, |n| format!("Can't listen to {n}: {e}")))?;
            let line = Line::new(source, name, |n| format!("Listening to {n}"));
            return Ok((Open::App { capture, checks: Default::default() }, crate::apps::RATE as f32, line));
        }
        #[cfg(not(windows))]
        Source::App { name, .. } => {
            return Err(Line::new(source, name, |n| format!("Can't listen to only {n} on this system")));
        }
    };
    let name = device.to_string();
    let problem = |e: String| Line::new(source, &name, |n| format!("Can't listen to {n}: {e}"));
    let config = config(&device, output).map_err(problem)?;
    let sample_rate = config.sample_rate() as f32;
    let frames = shared.clone();
    let stream = stream(shared, &device, config, move |block| frames.write(block.iter().copied())).map_err(problem)?;
    let id = device_id(&device);
    let line = Line::new(source, &name, |n| format!("Listening to {n}"));
    Ok((Open::Device { _stream: stream, id }, sample_rate, line))
}

/// What the computer plays and the microphone together. A missing or forbidden microphone is no reason
/// to hear nothing.
fn with_voice(shared: &Arc<Shared>, source: &Source) -> Result<(Open, f32, Line), Line> {
    const PLAYED: u32 = 0;
    const SAID: u32 = 1;

    let device = default_device().ok_or("No audio output found")?;
    let name = device.to_string();
    let problem = |e: String| Line::new(&Source::Everything, &name, |n| format!("Can't listen to {n}: {e}"));
    let played = config(&device, HAS_LOOPBACK).map_err(problem)?;
    let rate = played.sample_rate() as f32;
    // Their clocks differ, so sooner or later one of them is this far ahead.
    let mix = Arc::new(Mutex::new(Mix::new(rate as usize / 25)));
    let into_mix = |stream| {
        let (mix, shared) = (mix.clone(), shared.clone());
        move |block: &[[f32; 2]]| {
            // Held until it is written, so that the pieces stay in order.
            let mut mix = mix.lock().unwrap();
            let now = Instant::now();
            mix.add(stream, block, now);
            shared.write(mix.take(now).into_iter());
        }
    };
    let output = stream(shared, &device, played, into_mix(PLAYED)).map_err(problem)?;

    let microphone = default_microphone();
    let opened = microphone.as_ref().ok_or_else(|| "no microphone found".to_string()).and_then(|device| {
        let config = config(device, false)?;
        let mut resampler = Resampler::new(config.sample_rate() as f32, rate);
        let mut voice = Voice::new(rate);
        let add = into_mix(SAID);
        let (mut resampled, mut heard) = (Vec::new(), Vec::new());
        stream(shared, device, config, move |block| {
            resampled.clear();
            heard.clear();
            resampler.pass(block, &mut resampled);
            voice.pass(&resampled, &mut heard);
            add(&heard);
        })
    });
    let line = match (&opened, &microphone) {
        (Ok(_), Some(microphone)) => Line::new(source, &format!("{name} and {microphone}"), |n| format!("Listening to {n}")),
        (Ok(_), None) => unreachable!("only a microphone can be opened"),
        (Err(why), _) => Line::without_microphone(&name, why),
    };
    let ids = [device_id(&device), microphone.as_ref().and_then(device_id)];
    Ok((Open::WithVoice { _output: output, _microphone: opened.ok(), ids }, rate, line))
}

fn config(device: &cpal::Device, output: bool) -> Result<cpal::SupportedStreamConfig, String> {
    if output { device.default_output_config() } else { device.default_input_config() }.map_err(|e| e.to_string())
}

fn stream(
    shared: &Arc<Shared>,
    device: &cpal::Device,
    config: cpal::SupportedStreamConfig,
    mut frames: impl FnMut(&[[f32; 2]]) + Send + 'static,
) -> Result<cpal::Stream, String> {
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
            let mut block = Vec::new();
            device.build_input_stream(
                stream_config,
                move |data: &[$t], _: &cpal::InputCallbackInfo| {
                    block.clear();
                    block.extend(data.chunks_exact(channels).map(|f| {
                        let left = cpal::Sample::to_sample::<f32>(f[0]);
                        let right = f.get(1).map_or(left, |s| cpal::Sample::to_sample::<f32>(*s));
                        [left, right]
                    }));
                    frames(&block);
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

/// Windows needs this on every thread that asks for sound devices.
pub fn prepare_thread() {
    #[cfg(windows)]
    let _ = wasapi::initialize_mta();
}

pub fn available() -> Available {
    let named = |outputs| {
        let list = devices(outputs).into_iter();
        list.filter_map(|d| Some(Device { id: device_id(&d)?, name: d.to_string() })).collect()
    };
    Available {
        ready: true,
        #[cfg(windows)]
        apps: crate::apps::list(),
        #[cfg(not(windows))]
        apps: Vec::new(),
        outputs: if HAS_LOOPBACK { named(true) } else { Vec::new() },
        inputs: named(false),
    }
}
