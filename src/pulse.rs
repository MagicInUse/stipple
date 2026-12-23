//! Listening on Linux, by talking to the sound server the way desktop programs do.
//!
//! PulseAudio and PipeWire both answer this protocol. Every output has a "monitor", a copy of what
//! it plays, and a monitor can be narrowed down to a single playing stream. So nothing has to be
//! installed or rerouted here either, and the sound itself is not touched.

use std::collections::{HashMap, VecDeque};
use std::ffi::{CStr, CString};
use std::io::{self, Cursor, Read};
use std::os::unix::net::UnixStream;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use pulseaudio::protocol::{
    self, AuthParams, AuthReply, ChannelMap, Command, CommandReply, CreateRecordStreamReply, GetSinkInfo,
    GetSourceInfo, Prop, Props, RecordStreamParams, SampleFormat, SampleSpec, ServerInfo, SetClientNameReply, SinkInfo,
    SinkInfoList, SinkInputInfo, SinkInputInfoList, SourceInfo, SourceInfoList, SubscriptionMask,
    stream::{BufferAttr, StreamFlags},
};

use crate::apps::App;
use crate::audio::{Available, Device, Line, Shared, Source};
use crate::mix::{Mix, Voice};

const RATE: u32 = 48_000;
const FRAME: usize = 8;
/// Sound is asked for in pieces this long.
const PIECE: u32 = RATE / 100;
/// How long the capture thread sleeps at most before it looks whether it should stop.
const TICK: Duration = Duration::from_millis(100);
/// How far the streams of an app may be apart, in frames.
const APP_WITHIN: usize = RATE as usize / 10;
/// The same for the microphone and what is played. Their clocks differ, so sooner or later they are.
const TOGETHER_WITHIN: usize = RATE as usize / 25;
const ANSWER_WITHIN: Duration = Duration::from_secs(3);
const REFUSED_WITHIN: Duration = Duration::from_millis(300);

/// An open capture. Dropping it stops the sound coming in.
pub struct Open {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Drop for Open {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

pub fn prepare_thread() {}

/// The capture thread asks to be opened again by itself when something changes.
pub fn still_right(open: &Open, _: &Source) -> bool {
    open.thread.as_ref().is_some_and(|t| !t.is_finished())
}

pub fn open(shared: &Arc<Shared>, source: &Source) -> Result<(Open, f32, Line), Line> {
    let mut server = Server::connect()?;
    let failed = |e: Problem| Line::new(source, source.name(), |n| format!("Can't listen to {n}: {e}"));
    server.subscribe().map_err(failed)?;
    let listening = |name: &str| Line::new(source, name, |n| format!("Listening to {n}"));
    let (feed, line) = match source {
        Source::Everything | Source::EverythingAndVoice => {
            let sink = server.default_sink().map_err(failed)?.ok_or("No audio output found")?;
            let name = label(sink.description.as_deref(), &sink.name);
            server.record_output(sink.monitor_source_name.clone()).map_err(failed)?;
            if *source == Source::Everything {
                (Feed::Default(sink.name), listening(&name))
            } else {
                let microphone = server.default_microphone().map_err(failed)?;
                let (channel, line) = match &microphone {
                    None => (None, Line::without_microphone(&name, "no microphone found")),
                    Some(found) => match server.record_input(found.name.clone()) {
                        Ok(channel) => {
                            let both = format!("{name} and {}", label(found.description.as_deref(), &found.name));
                            (Some(channel), listening(&both))
                        }
                        Err(Problem::Refused(e)) => (None, Line::without_microphone(&name, &e.to_string())),
                        Err(e) => return Err(failed(e)),
                    },
                };
                let talk = Talk { channel, voice: Voice::new(RATE as f32), mix: Mix::new(TOGETHER_WITHIN) };
                (Feed::DefaultAndVoice { output: sink.name, microphone: microphone.map(|m| m.name), talk }, line)
            }
        }
        Source::Output(device) | Source::Input(device) => {
            let missing = |e: Problem| match e {
                Problem::Refused(protocol::PulseError::NoEntity) => {
                    Line::new(source, &device.name, |n| format!("{n} isn't connected"))
                }
                e => failed(e),
            };
            let id = CString::new(device.id.as_str()).map_err(|e| e.to_string())?;
            if matches!(source, Source::Output(_)) {
                let monitor = server.sink(id).map_err(missing)?.monitor_source_name;
                server.record_output(monitor).map_err(failed)?;
            } else {
                let name = server.source(id).map_err(missing)?.name;
                server.record_input(name).map_err(failed)?;
            }
            (Feed::Device, listening(&device.name))
        }
        Source::App { exe, name } => {
            let mut streams = AppStreams { app: exe.clone(), mix: Mix::new(APP_WITHIN), channels: HashMap::new() };
            streams.follow(&mut server).map_err(failed)?;
            (Feed::App(streams), listening(name))
        }
    };

    let stop = Arc::new(AtomicBool::new(false));
    let thread = std::thread::Builder::new()
        .name("capture".into())
        .spawn({
            let (shared, stop) = (shared.clone(), stop.clone());
            move || {
                if let Err(e) = capture(&mut server, feed, &shared, &stop) {
                    log::warn!("audio: {e}");
                }
                // Nothing is being heard any more, so have it opened again unless that was the point.
                if !stop.load(Ordering::Relaxed) {
                    shared.ask_to_reopen();
                }
            }
        })
        .map_err(|e| e.to_string())?;
    Ok((Open { stop, thread: Some(thread) }, RATE as f32, line))
}

pub fn available() -> Available {
    let found = Server::connect().and_then(|mut s| s.available().map_err(|e| e.to_string()));
    found.unwrap_or_else(|e| {
        log::warn!("could not list what can be listened to: {e}");
        Available { ready: true, ..Default::default() }
    })
}

enum Feed {
    /// The default output, by name.
    Default(CString),
    /// The default output and microphone, by name.
    DefaultAndVoice { output: CString, microphone: Option<CString>, talk: Talk },
    Device,
    App(AppStreams),
}

/// Runs until told to stop, or until something else should be opened.
fn capture(server: &mut Server, mut feed: Feed, shared: &Shared, stop: &AtomicBool) -> Result<(), Problem> {
    while !stop.load(Ordering::Relaxed) {
        let Some(message) = server.next(TICK)? else { continue };
        match message {
            Message::Sound { channel, frames } => match &mut feed {
                Feed::App(streams) => {
                    streams.mix.add(channel, &frames, Instant::now());
                    shared.write(streams.mix.take(Instant::now()).into_iter());
                }
                Feed::DefaultAndVoice { talk, .. } => shared.write(talk.add(channel, frames).into_iter()),
                _ => shared.write(frames.into_iter()),
            },
            Message::Changed => {
                // One change is usually announced several times over.
                server.forget_changes();
                match &mut feed {
                    Feed::Default(name) => {
                        if server.default_sink()?.is_some_and(|now| now.name != *name) {
                            return Ok(());
                        }
                    }
                    Feed::DefaultAndVoice { output, microphone, .. } => {
                        let moved = server.default_sink()?.is_some_and(|now| now.name != *output);
                        if moved || server.default_microphone()?.map(|m| m.name) != *microphone {
                            return Ok(());
                        }
                    }
                    Feed::Device => {}
                    Feed::App(streams) => streams.follow(server)?,
                }
            }
            Message::Ended(channel) => match &mut feed {
                Feed::App(streams) => {
                    streams.forget(channel);
                    streams.follow(server)?;
                }
                _ => return Ok(()),
            },
        }
    }
    Ok(())
}

/// What the computer plays and the microphone, as they come in.
struct Talk {
    /// The microphone's.
    channel: Option<u32>,
    voice: Voice,
    mix: Mix,
}

impl Talk {
    fn add(&mut self, channel: u32, mut frames: Vec<[f32; 2]>) -> Vec<[f32; 2]> {
        if Some(channel) == self.channel {
            let heard = std::mem::take(&mut frames);
            self.voice.pass(&heard, &mut frames);
        }
        let now = Instant::now();
        self.mix.add(channel, &frames, now);
        self.mix.take(now)
    }
}

/// The streams one app is playing right now. A browser has one for every tab with sound.
struct AppStreams {
    app: String,
    mix: Mix,
    /// Our channel for each of the app's streams, by the server's number for that stream.
    channels: HashMap<u32, u32>,
}

impl AppStreams {
    /// Starts listening to streams that appeared and drops the ones that are gone.
    fn follow(&mut self, server: &mut Server) -> Result<(), Problem> {
        let playing: Vec<u32> =
            server.streams()?.iter().filter(|s| app_of(s).is_some_and(|a| a.exe == self.app)).map(|s| s.index).collect();
        let gone: Vec<u32> = self.channels.keys().copied().filter(|s| !playing.contains(s)).collect();
        for stream in gone {
            let channel = self.channels.remove(&stream).unwrap();
            self.mix.remove(channel);
            server.stop_recording(channel)?;
        }
        for stream in playing {
            if self.channels.contains_key(&stream) {
                continue;
            }
            match server.record_stream(stream) {
                Ok(channel) => {
                    self.channels.insert(stream, channel);
                }
                // It may have ended in the meantime.
                Err(Problem::Refused(e)) => log::info!("could not listen to a stream of the app: {e}"),
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }

    fn forget(&mut self, channel: u32) {
        self.channels.retain(|_, c| *c != channel);
        self.mix.remove(channel);
    }
}

/// Programs that run other programs; the name an app gives itself says more than theirs.
const HOSTS: [&str; 9] =
    ["electron", "java", "python", "python3", "wine-preloader", "wine64-preloader", "wine", "wine64", "node"];
/// Names that come from a sound library instead of the app.
const VAGUE: [&str; 4] = ["chromium", "webrtc voiceengine", "audio stream", "playback"];

/// The app a stream belongs to. `exe` is what it is remembered by.
fn app_of(stream: &SinkInputInfo) -> Option<App> {
    let get = |prop| text(stream.props.get(prop)?).filter(|t| !t.is_empty());
    name_app(get(Prop::ApplicationName), get(Prop::ApplicationProcessBinary))
}

fn name_app(name: Option<String>, binary: Option<String>) -> Option<App> {
    let name = name.map(|n| match n.strip_prefix("ALSA plug-in [").and_then(|n| n.strip_suffix(']')) {
        Some(inner) => inner.to_string(),
        None => n,
    });
    let hosted = binary.as_ref().is_some_and(|b| HOSTS.contains(&b.to_lowercase().as_str()));
    let exe = if hosted { name.clone().or(binary) } else { binary.or(name.clone()) }?;
    let vague = |n: &String| VAGUE.contains(&n.to_lowercase().as_str()) && !exe.to_lowercase().contains("chromium");
    let name = name.filter(|n| !vague(n)).unwrap_or_else(|| {
        let mut letters = exe.chars();
        letters.next().map(|first| first.to_uppercase().chain(letters).collect()).unwrap_or_default()
    });
    Some(App { exe, name })
}

fn text(bytes: &[u8]) -> Option<String> {
    let bytes = bytes.strip_suffix(&[0]).unwrap_or(bytes);
    Some(std::str::from_utf8(bytes).ok()?.trim().to_string())
}

fn label(description: Option<&CStr>, name: &CStr) -> String {
    description.filter(|d| !d.is_empty()).unwrap_or(name).to_string_lossy().into_owned()
}

#[derive(Debug)]
enum Problem {
    Refused(protocol::PulseError),
    Lost(String),
}

impl std::fmt::Display for Problem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Problem::Refused(e) => write!(f, "{e}"),
            Problem::Lost(e) => write!(f, "the sound server went away ({e})"),
        }
    }
}

impl From<io::Error> for Problem {
    fn from(e: io::Error) -> Self {
        Problem::Lost(e.to_string())
    }
}

impl From<protocol::ProtocolError> for Problem {
    fn from(e: protocol::ProtocolError) -> Self {
        Problem::Lost(e.to_string())
    }
}

enum Message {
    Sound { channel: u32, frames: Vec<[f32; 2]> },
    /// Something started or stopped playing, or another output became the default.
    Changed,
    /// The server closed one of our recordings.
    Ended(u32),
}

/// A connection to the sound server, used by one thread.
struct Server {
    socket: UnixStream,
    version: u16,
    sequence: u32,
    received: Vec<u8>,
    /// Messages that came in while waiting for an answer.
    early: VecDeque<Message>,
}

impl Server {
    fn connect() -> Result<Self, String> {
        let path = pulseaudio::socket_path_from_env().ok_or("No sound server found. Stipple needs PipeWire or PulseAudio.")?;
        let unreachable = |e: Problem| format!("Can't reach the sound server: {e}");
        let socket = UnixStream::connect(path).map_err(|e| unreachable(e.into()))?;
        let version = protocol::MAX_VERSION;
        let mut server = Self { socket, version, sequence: 0, received: Vec::new(), early: VecDeque::new() };
        server.greet().map_err(unreachable)?;
        Ok(server)
    }

    fn greet(&mut self) -> Result<(), Problem> {
        let cookie = pulseaudio::cookie_path_from_env().and_then(|p| std::fs::read(p).ok()).unwrap_or_default();
        let auth = AuthParams { version: self.version, supports_shm: false, supports_memfd: false, cookie };
        let reply: AuthReply = self.ask(Command::Auth(auth))?;
        self.version = self.version.min(reply.version);
        let mut about = Props::new();
        about.set(Prop::ApplicationName, c"Stipple");
        about.set(Prop::ApplicationIconName, c"stipple");
        about.set(Prop::ApplicationProcessId, CString::new(std::process::id().to_string()).unwrap());
        self.ask::<SetClientNameReply>(Command::SetClientName(about))?;
        Ok(())
    }

    fn send(&mut self, command: &Command) -> Result<u32, Problem> {
        self.sequence += 1;
        protocol::write_command_message(&mut self.socket, self.sequence, command, self.version)?;
        Ok(self.sequence)
    }

    fn ask<T: CommandReply>(&mut self, command: Command) -> Result<T, Problem> {
        let answer = self.answer(command)?;
        Ok(protocol::read_reply_message::<T>(&mut Cursor::new(answer), self.version)?.1)
    }

    /// Sends a command and waits for the packet that answers it.
    fn answer(&mut self, command: Command) -> Result<Vec<u8>, Problem> {
        self.answer_within(command, ANSWER_WITHIN)?.ok_or_else(|| Problem::Lost("no answer".into()))
    }

    /// The same, but None if there is no answer in time.
    fn answer_within(&mut self, command: Command, wait: Duration) -> Result<Option<Vec<u8>>, Problem> {
        let sequence = self.send(&command)?;
        let until = Instant::now() + wait;
        loop {
            let Some(packet) = self.packet(until.saturating_duration_since(Instant::now()))? else { return Ok(None) };
            if packet.channel == u32::MAX {
                match self.read_command(&packet.bytes) {
                    Some((n, Command::Reply)) if n == sequence => return Ok(Some(packet.bytes)),
                    Some((n, Command::Error(e))) if n == sequence => return Err(Problem::Refused(e)),
                    _ => {}
                }
            }
            if let Some(message) = self.understand(packet) {
                self.early.push_back(message);
            }
        }
    }

    /// Commands this library doesn't know are of no interest to us.
    fn read_command(&self, bytes: &[u8]) -> Option<(u32, Command)> {
        protocol::read_command_message(&mut Cursor::new(bytes), self.version).ok()
    }

    fn understand(&self, packet: Packet) -> Option<Message> {
        if packet.channel != u32::MAX {
            let samples = packet.bytes[protocol::DESCRIPTOR_SIZE..].chunks_exact(FRAME);
            let number = |b: &[u8]| f32::from_le_bytes(b.try_into().unwrap());
            let frames = samples.map(|f| [number(&f[..4]), number(&f[4..])]).collect();
            return Some(Message::Sound { channel: packet.channel, frames });
        }
        match self.read_command(&packet.bytes)?.1 {
            Command::SubscribeEvent(_) => Some(Message::Changed),
            Command::RecordStreamKilled(channel) => Some(Message::Ended(channel)),
            // Only a recording of a sleeping output is still waiting for its answer.
            Command::Error(_) => Some(Message::Ended(u32::MAX)),
            _ => None,
        }
    }

    /// The next thing the server has to say, or None if it stays quiet for `wait`.
    fn next(&mut self, wait: Duration) -> Result<Option<Message>, Problem> {
        let until = Instant::now() + wait;
        loop {
            if let Some(message) = self.early.pop_front() {
                return Ok(Some(message));
            }
            let Some(packet) = self.packet(until.saturating_duration_since(Instant::now()))? else { return Ok(None) };
            let message = self.understand(packet);
            self.early.extend(message);
        }
    }

    fn forget_changes(&mut self) {
        self.early.retain(|m| !matches!(m, Message::Changed));
    }

    fn packet(&mut self, wait: Duration) -> Result<Option<Packet>, Problem> {
        // A timeout of zero would mean to wait forever.
        self.socket.set_read_timeout(Some(wait.max(Duration::from_millis(1))))?;
        loop {
            if let Some(packet) = split_packet(&mut self.received)? {
                return Ok(Some(packet));
            }
            let mut buffer = [0; 16 * 1024];
            match self.socket.read(&mut buffer) {
                Ok(0) => return Err(Problem::Lost("it closed the connection".into())),
                Ok(n) => self.received.extend_from_slice(&buffer[..n]),
                Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) => return Ok(None),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e.into()),
            }
        }
    }

    fn subscribe(&mut self) -> Result<(), Problem> {
        self.answer(Command::Subscribe(SubscriptionMask::SERVER | SubscriptionMask::SINK_INPUT)).map(drop)
    }

    fn default_sink(&mut self) -> Result<Option<SinkInfo>, Problem> {
        let Some(name) = self.ask::<ServerInfo>(Command::GetServerInfo)?.default_sink_name else { return Ok(None) };
        match self.sink(name) {
            Ok(sink) => Ok(Some(sink)),
            Err(Problem::Refused(_)) => Ok(None),
            Err(e) => Err(e),
        }
    }

    fn default_microphone(&mut self) -> Result<Option<SourceInfo>, Problem> {
        let Some(name) = self.ask::<ServerInfo>(Command::GetServerInfo)?.default_source_name else { return Ok(None) };
        match self.source(name) {
            // Without a microphone the default is a copy of an output.
            Ok(source) => Ok(Some(source).filter(|s| s.monitor_of_sink_name.is_none())),
            Err(Problem::Refused(_)) => Ok(None),
            Err(e) => Err(e),
        }
    }

    fn sink(&mut self, name: CString) -> Result<SinkInfo, Problem> {
        self.ask(Command::GetSinkInfo(GetSinkInfo { index: None, name: Some(name) }))
    }

    fn source(&mut self, name: CString) -> Result<SourceInfo, Problem> {
        self.ask(Command::GetSourceInfo(GetSourceInfo { index: None, name: Some(name) }))
    }

    /// Everything that is being played, one entry per stream.
    fn streams(&mut self) -> Result<Vec<SinkInputInfo>, Problem> {
        self.ask::<SinkInputInfoList>(Command::GetSinkInputInfoList)
    }

    /// Starts recording everything on an output, given the name of its copy.
    fn record_output(&mut self, name: Option<CString>) -> Result<(), Problem> {
        // PipeWire answers only once the output is awake, which can take until the next song. The sound
        // then comes by itself. A refusal is there at once.
        self.answer_within(self.recording(name, None, true), REFUSED_WITHIN).map(drop)
    }

    /// Starts recording what one playing stream adds to its output.
    fn record_stream(&mut self, stream: u32) -> Result<u32, Problem> {
        Ok(self.ask::<CreateRecordStreamReply>(self.recording(None, Some(stream), true))?.channel)
    }

    /// Starts recording a microphone. It has to stay awake for us, as nobody else may be using it.
    fn record_input(&mut self, name: CString) -> Result<u32, Problem> {
        Ok(self.ask::<CreateRecordStreamReply>(self.recording(Some(name), None, false))?.channel)
    }

    fn recording(&self, source: Option<CString>, only: Option<u32>, may_sleep: bool) -> Command {
        let mut about = Props::new();
        about.set(Prop::MediaName, c"Visualizer");
        if may_sleep {
            // PipeWire's way to let the sound hardware sleep when nothing plays. We run all day.
            about.set_bytes(c"node.passive", c"true".to_bytes_with_nul());
        }
        let params = RecordStreamParams {
            sample_spec: SampleSpec { format: SampleFormat::Float32Le, channels: 2, sample_rate: RATE },
            channel_map: ChannelMap::stereo(),
            source_index: None,
            source_name: source,
            buffer_attr: BufferAttr { fragment_size: PIECE * FRAME as u32, ..Default::default() },
            flags: StreamFlags {
                adjust_latency: true,
                // PulseAudio's way to let the sound hardware sleep.
                no_inhibit_auto_suspend: may_sleep,
                // Another program's choice of input must not become ours.
                no_move: true,
                ..Default::default()
            },
            direct_on_input_index: only,
            props: about,
            ..Default::default()
        };
        Command::CreateRecordStream(params)
    }

    fn stop_recording(&mut self, channel: u32) -> Result<(), Problem> {
        match self.answer(Command::DeleteRecordStream(channel)) {
            // The server already did it.
            Ok(_) | Err(Problem::Refused(_)) => Ok(()),
            Err(e) => Err(e),
        }
    }

    fn available(&mut self) -> Result<Available, Problem> {
        let mut apps: Vec<App> = Vec::new();
        for app in self.streams()?.iter().filter_map(app_of) {
            if !apps.iter().any(|a| a.exe == app.exe) {
                apps.push(app);
            }
        }
        apps.sort_by_key(|a| a.name.to_lowercase());
        let device = |name: &CStr, about: Option<&CStr>| Device { id: name.to_string_lossy().into(), name: label(about, name) };
        let outputs = self.ask::<SinkInfoList>(Command::GetSinkInfoList)?;
        let inputs = self.ask::<SourceInfoList>(Command::GetSourceInfoList)?;
        Ok(Available {
            ready: true,
            apps,
            outputs: outputs.iter().map(|s| device(&s.name, s.description.as_deref())).collect(),
            inputs: inputs
                .iter()
                .filter(|s| s.monitor_of_sink_name.is_none())
                .map(|s| device(&s.name, s.description.as_deref()))
                .collect(),
        })
    }
}

struct Packet {
    /// u32::MAX for commands, otherwise the recording the samples belong to.
    channel: u32,
    /// Including the header.
    bytes: Vec<u8>,
}

/// Takes one complete packet off the front of `received`, if there is one.
fn split_packet(received: &mut Vec<u8>) -> Result<Option<Packet>, Problem> {
    if received.len() < protocol::DESCRIPTOR_SIZE {
        return Ok(None);
    }
    let header = protocol::read_descriptor(&mut Cursor::new(&received[..]))?;
    let length = header.length as usize;
    if length > protocol::MAX_MEMBLOCKQ_LENGTH {
        return Err(Problem::Lost("it sent something odd".into()));
    }
    let end = protocol::DESCRIPTOR_SIZE + length;
    if received.len() < end {
        return Ok(None);
    }
    Ok(Some(Packet { channel: header.channel, bytes: received.drain(..end).collect() }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn named(name: &str, binary: &str) -> (String, String) {
        let some = |s: &str| (!s.is_empty()).then(|| s.to_string());
        name_app(some(name), some(binary)).map(|a| (a.exe, a.name)).unwrap()
    }

    #[test]
    fn apps_get_sensible_names() {
        let pair = |a: &str, b: &str| (a.to_string(), b.to_string());
        assert_eq!(named("Firefox", "firefox"), pair("firefox", "Firefox"));
        assert_eq!(named("WEBRTC VoiceEngine", "Discord"), pair("Discord", "Discord"));
        assert_eq!(named("Chromium", "spotify"), pair("spotify", "Spotify"));
        assert_eq!(named("Chromium", "chromium-browser"), pair("chromium-browser", "Chromium"));
        assert_eq!(named("ALSA plug-in [mplayer]", ""), pair("mplayer", "mplayer"));
        assert_eq!(named("Game.exe", "wine64-preloader"), pair("Game.exe", "Game.exe"));
        assert_eq!(name_app(None, None), None);
    }

    #[test]
    fn packets_are_split_only_when_complete() {
        let mut whole = Vec::new();
        protocol::write_command_message(&mut whole, 7, &Command::GetServerInfo, 35).unwrap();
        let mut received = whole[..10].to_vec();
        assert!(split_packet(&mut received).unwrap().is_none());
        received.extend_from_slice(&whole[10..]);
        received.extend_from_slice(&[1, 2, 3]);
        assert_eq!(split_packet(&mut received).unwrap().unwrap().bytes, whole);
        assert_eq!(received, [1, 2, 3]);
    }

    /// These need a sound server that nobody is listening to, with two silent outputs:
    /// `pactl load-module module-null-sink sink_name=quiet_a`, and the same for `quiet_b`.
    /// Then `cargo test -- --ignored --test-threads=1`.
    mod live {
        use super::*;
        use std::io::Write;
        use std::process::{Child, Stdio};

        const LOW: f32 = 440.0;
        const HIGH: f32 = 3000.0;

        fn pactl(args: &[&str]) {
            assert!(std::process::Command::new("pactl").args(args).status().unwrap().success());
        }

        struct Player(Child);

        impl Drop for Player {
            fn drop(&mut self) {
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }

        /// Plays a tone into a silent output, pretending to be `app`. It begins with a moment of silence,
        /// because a microphone takes what it hears first for the background.
        fn play(app: &str, pitch: f32, output: &str) -> Player {
            let mut child = std::process::Command::new("pacat")
                .args(["--playback", "--raw", "--format=float32le", "--rate=48000", "--channels=2", "--latency-msec=50"])
                .arg(format!("--device={output}"))
                .env("PULSE_PROP", format!("application.name={app} application.process.binary={app}"))
                .stdin(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()
                .unwrap();
            let mut input = child.stdin.take().unwrap();
            std::thread::spawn(move || {
                let wave = |i: u32| 0.4 * (std::f32::consts::TAU * pitch * (i % RATE) as f32 / RATE as f32).sin();
                for i in 0.. {
                    let sample = if i < RATE / 3 { 0.0 } else { wave(i) }.to_le_bytes();
                    if input.write_all(&[sample, sample].concat()).is_err() {
                        break;
                    }
                }
            });
            Player(child)
        }

        /// How loud the two tones are in what was heard last.
        fn heard(shared: &Shared) -> [f32; 2] {
            let mut samples = vec![[0.0; 2]; 4800];
            shared.latest(&mut samples);
            [LOW, HIGH].map(|pitch| {
                let turn = |i: usize| std::f32::consts::TAU * pitch * i as f32 / RATE as f32;
                let (sin, cos) = samples.iter().enumerate().fold((0.0, 0.0), |(s, c), (i, f)| {
                    (s + f[0] * turn(i).sin(), c + f[0] * turn(i).cos())
                });
                (sin * sin + cos * cos).sqrt() * 2.0 / samples.len() as f32
            })
        }

        #[track_caller]
        fn expect(shared: &Shared, low: bool, high: bool) {
            let mut last = [0.0; 2];
            // Wait for it, then make sure it stays that way.
            let until = Instant::now() + Duration::from_secs(4);
            let mut right = 0;
            while Instant::now() < until && right < 8 {
                std::thread::sleep(Duration::from_millis(50));
                last = heard(shared);
                right = if [last[0] > 0.2, last[1] > 0.2] == [low, high] && last.iter().all(|l| *l > 0.2 || *l < 0.02) { right + 1 } else { 0 };
            }
            assert!(right >= 8, "wanted {low} {high}, heard {last:?}, {:?}", shared.status());
        }

        #[test]
        #[ignore]
        fn everything_follows_the_default_output() {
            pactl(&["set-default-sink", "quiet_a"]);
            let shared = crate::audio::start(Source::Everything);
            let low = play("alpha", LOW, "quiet_a");
            expect(&shared, true, false);
            // Some servers take what plays along to the new default, so start afresh there.
            pactl(&["set-default-sink", "quiet_b"]);
            drop(low);
            expect(&shared, false, false);
            let high = play("beta", HIGH, "quiet_b");
            let _low = play("alpha", LOW, "quiet_a");
            expect(&shared, false, true);
            shared.listen_to(Source::Output(Device { id: "quiet_a".into(), name: "A".into() }));
            expect(&shared, true, false);
            shared.listen_to(Source::Everything);
            expect(&shared, false, true);
            drop(high);
            expect(&shared, false, false);
        }

        /// Needs a pretend microphone as well, which picks up what is played to `room`:
        /// `pactl load-module module-null-sink sink_name=room` and
        /// `pactl load-module module-remap-source source_name=mic master=room.monitor`.
        #[test]
        #[ignore]
        fn the_microphone_joins_in() {
            pactl(&["set-default-sink", "quiet_a"]);
            pactl(&["set-default-source", "mic"]);
            let shared = crate::audio::start(Source::EverythingAndVoice);
            expect(&shared, false, false);
            assert!(!shared.status().incomplete, "{:?}", shared.status());
            let voice = play("somebody", HIGH, "room");
            expect(&shared, false, true);
            let music = play("alpha", LOW, "quiet_a");
            expect(&shared, true, true);
            drop(voice);
            expect(&shared, true, false);
            drop(music);
            expect(&shared, false, false);

            // A microphone must not be put to sleep while we listen to it.
            std::thread::sleep(Duration::from_secs(8));
            let voice = play("somebody", HIGH, "room");
            expect(&shared, false, true);

            // Without one, the computer is still heard, and a new one is picked up.
            pactl(&["set-default-source", "quiet_b.monitor"]);
            let _music = play("alpha", LOW, "quiet_a");
            expect(&shared, true, false);
            assert!(shared.status().incomplete, "{:?}", shared.status());
            drop(voice);
            pactl(&["set-default-source", "mic"]);
            expect(&shared, true, false);
            let _voice = play("somebody", HIGH, "room");
            expect(&shared, true, true);

            shared.listen_to(Source::Input(Device { id: "mic".into(), name: "Mic".into() }));
            expect(&shared, false, true);
        }

        /// Outputs go to sleep after a few seconds without sound.
        #[test]
        #[ignore]
        fn a_sleeping_output_can_be_listened_to() {
            pactl(&["set-default-sink", "quiet_a"]);
            std::thread::sleep(Duration::from_secs(7));
            let shared = crate::audio::start(Source::Everything);
            std::thread::sleep(Duration::from_secs(1));
            assert!(shared.status().listening, "{:?}", shared.status());
            let _low = play("alpha", LOW, "quiet_a");
            expect(&shared, true, false);
        }

        #[test]
        #[ignore]
        fn one_app_is_heard_alone() {
            pactl(&["set-default-sink", "quiet_a"]);
            let _other = play("beta", HIGH, "quiet_a");
            let shared = crate::audio::start(Source::App { exe: "alpha".into(), name: "Alpha".into() });
            expect(&shared, false, false);
            let first = play("alpha", LOW, "quiet_a");
            expect(&shared, true, false);
            let mut apps: Vec<String> = available().apps.into_iter().map(|a| a.exe).collect();
            apps.sort();
            assert_eq!(apps, ["alpha", "beta"]);
            // A second stream of the same app joins in, even on another output.
            let second = play("alpha", HIGH, "quiet_b");
            expect(&shared, true, true);
            drop(first);
            expect(&shared, false, true);
            drop(second);
            expect(&shared, false, false);
            let _again = play("alpha", LOW, "quiet_a");
            expect(&shared, true, false);
        }
    }
}
