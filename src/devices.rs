//! Listening through cpal, for everything but Linux.
//!
//! On Windows, opening an *input* stream on an *output* device makes cpal use WASAPI loopback,
//! so nothing has to be installed and the sound itself is not touched. Capturing a single
//! program goes through `apps.rs` instead.

use std::sync::Arc;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{ErrorKind, SampleFormat};

use crate::audio::{Available, Device, Line, Shared, Source};

/// An open capture. Dropping it stops the sound coming in.
pub enum Open {
    Device { _stream: cpal::Stream, id: Option<String> },
    #[cfg(windows)]
    App(crate::apps::Capture),
}

/// Follows the default device when headphones are plugged in, and an app when it restarts.
pub fn still_right(open: &Open, source: &Source) -> bool {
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
        host.default_input_device()
    }
}

fn devices(outputs: bool) -> Vec<cpal::Device> {
    let host = cpal::default_host();
    let found = if outputs { host.output_devices() } else { host.input_devices() };
    found.map(|d| d.collect()).unwrap_or_default()
}

pub fn open(shared: &Arc<Shared>, source: &Source) -> Result<(Open, f32, Line), Line> {
    let (device, output) = match source {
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
            return Ok((Open::App(capture), crate::apps::RATE as f32, line));
        }
        #[cfg(not(windows))]
        Source::App { name, .. } => {
            return Err(Line::new(source, name, |n| format!("Can't listen to only {n} on this system")));
        }
    };
    let name = device.to_string();
    let problem = |e: String| Line::new(source, &name, |n| format!("Can't listen to {n}: {e}"));
    let config = if output { device.default_output_config() } else { device.default_input_config() }.map_err(|e| problem(e.to_string()))?;
    let sample_rate = config.sample_rate() as f32;
    let stream = stream(shared, &device, config).map_err(problem)?;
    let id = device_id(&device);
    let line = Line::new(source, &name, |n| format!("Listening to {n}"));
    Ok((Open::Device { _stream: stream, id }, sample_rate, line))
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
