//! Finds the programs that play sound, and captures just one of them (Windows 10 2004 or later).
//!
//! Programs are remembered by the name of their exe, not by process id, so a choice survives the
//! program being closed and opened again. Browsers and many other programs play sound from a child
//! process; Windows can capture a whole process tree, so we look for the top of that tree.

use std::collections::HashMap;

#[derive(Clone, Debug, PartialEq)]
pub struct App {
    /// File name of the exe, such as `Spotify.exe`.
    pub exe: String,
    /// Name to show, such as `Spotify`.
    pub name: String,
}

#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Clone, Debug)]
struct Process {
    parent: u32,
    exe: String,
}

/// Apps built on WebView2 play sound from this shared helper; the app is what started it.
const WEB_VIEW: &str = "msedgewebview2.exe";
/// Parents that say nothing about which app a process belongs to.
const LAUNCHERS: [&str; 3] = ["explorer.exe", "svchost.exe", "services.exe"];

/// The topmost process of the program that `pid` belongs to.
#[cfg_attr(not(windows), allow(dead_code))]
fn owner(processes: &HashMap<u32, Process>, pid: u32) -> Option<u32> {
    let mut top = pid;
    let mut exe = &processes.get(&pid)?.exe;
    // Process ids get reused, so a chain of parents could in theory loop.
    for _ in 0..32 {
        let Some((parent, process)) = processes.get(&top).and_then(|p| Some((p.parent, processes.get(&p.parent)?)))
        else {
            break;
        };
        let same = process.exe.eq_ignore_ascii_case(exe);
        let hosts_web_view = exe.eq_ignore_ascii_case(WEB_VIEW)
            && !LAUNCHERS.iter().any(|l| process.exe.eq_ignore_ascii_case(l));
        if parent == top || !(same || hosts_web_view) {
            break;
        }
        top = parent;
        exe = &process.exe;
    }
    Some(top)
}

/// Which process to capture for `exe`: stay with `current` while it is a good choice, otherwise
/// prefer a process known to play sound over one that is merely running.
#[cfg_attr(not(windows), allow(dead_code))]
fn choose(processes: &HashMap<u32, Process>, playing: &[u32], exe: &str, current: Option<u32>) -> Option<u32> {
    let is_it = |pid: &u32| processes.get(pid).is_some_and(|p| p.exe.eq_ignore_ascii_case(exe));
    let current = current.filter(is_it);
    let mut playing: Vec<u32> = playing.iter().filter_map(|&pid| owner(processes, pid)).filter(is_it).collect();
    if current.is_some_and(|c| playing.contains(&c)) {
        return current;
    }
    playing.sort_unstable();
    playing.first().copied().or(current).or_else(|| {
        let mut tops: Vec<u32> = processes.keys().copied().filter(|p| is_it(p) && owner(processes, *p) == Some(*p)).collect();
        tops.sort_unstable();
        tops.first().copied()
    })
}

/// The part of a block of version information that starts `offset` bytes in. The lengths in there
/// were written by whoever built the program, so anything past the end of the block is left out.
#[cfg_attr(not(windows), allow(dead_code))]
fn part(block: &[u16], offset: usize, length: usize) -> Option<&[u16]> {
    let rest = block.get(offset / 2..).filter(|_| offset.is_multiple_of(2))?;
    Some(&rest[..length.min(rest.len())])
}

#[cfg(windows)]
pub use imp::*;

#[cfg(windows)]
mod imp {
    use std::collections::{HashMap, VecDeque};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::mpsc;
    use std::thread::JoinHandle;

    use wasapi::{AudioClient, DeviceEnumerator, Direction, SampleType, SessionState, StreamMode, WaveFormat};
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE, STILL_ACTIVE};
    use windows_sys::Win32::Storage::FileSystem::{GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
    };
    use windows_sys::Win32::System::Threading::{
        GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
    };

    use super::{App, Process, choose, owner, part};

    pub const RATE: u32 = 48_000;

    fn text(wide: &[u16]) -> String {
        String::from_utf16_lossy(&wide[..wide.iter().position(|&c| c == 0).unwrap_or(wide.len())])
    }

    fn processes() -> HashMap<u32, Process> {
        let mut found = HashMap::new();
        unsafe {
            let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
            if snapshot == INVALID_HANDLE_VALUE {
                return found;
            }
            let mut entry: PROCESSENTRY32W = std::mem::zeroed();
            entry.dwSize = size_of::<PROCESSENTRY32W>() as u32;
            let mut more = Process32FirstW(snapshot, &mut entry);
            while more != 0 {
                let process = Process { parent: entry.th32ParentProcessID, exe: text(&entry.szExeFile) };
                found.insert(entry.th32ProcessID, process);
                more = Process32NextW(snapshot, &mut entry);
            }
            CloseHandle(snapshot);
        }
        found
    }

    /// Ids of processes that have sound open on any output, as the volume mixer sees it.
    fn playing() -> Vec<u32> {
        let mut pids = Vec::new();
        let Ok(devices) = DeviceEnumerator::new().and_then(|e| e.get_device_collection(Direction::Render)) else {
            return pids;
        };
        for device in devices.into_iter().flatten() {
            let Ok(sessions) = device.get_iaudiosessionmanager().and_then(|m| m.get_audiosessionenumerator()) else {
                continue;
            };
            for i in 0..sessions.get_count().unwrap_or(0) {
                let Ok(session) = sessions.get_session(i) else { continue };
                if let (Ok(state), Ok(pid)) = (session.get_state(), session.get_process_id())
                    && state != SessionState::Expired
                    && pid != 0
                    && pid != std::process::id()
                    && !pids.contains(&pid)
                {
                    pids.push(pid);
                }
            }
        }
        pids
    }

    /// The programs that have sound open. Needs COM on the calling thread.
    pub fn list() -> Vec<App> {
        let processes = processes();
        let mut apps: Vec<App> = Vec::new();
        for pid in playing().into_iter().filter_map(|pid| owner(&processes, pid)) {
            let exe = &processes[&pid].exe;
            if !apps.iter().any(|a| a.exe.eq_ignore_ascii_case(exe)) {
                let name = description(pid).unwrap_or_else(|| exe.trim_end_matches(".exe").to_string());
                apps.push(App { exe: exe.clone(), name });
            }
        }
        apps.sort_by_key(|a| a.name.to_lowercase());
        apps
    }

    pub fn find(exe: &str, current: Option<u32>) -> Option<u32> {
        choose(&processes(), &playing(), exe, current)
    }

    /// Whether the process is still there. None where Windows doesn't let us ask.
    pub fn running(pid: u32) -> Option<bool> {
        unsafe {
            let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if process.is_null() {
                return None;
            }
            let mut code = 0;
            let ok = GetExitCodeProcess(process, &mut code);
            CloseHandle(process);
            (ok != 0).then_some(code == STILL_ACTIVE as u32)
        }
    }

    /// The product description stored in the exe, such as "Google Chrome".
    fn description(pid: u32) -> Option<String> {
        let mut path = [0u16; 1024];
        unsafe {
            let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if process.is_null() {
                return None;
            }
            let mut length = path.len() as u32 - 1;
            let ok = QueryFullProcessImageNameW(process, 0, path.as_mut_ptr(), &mut length);
            CloseHandle(process);
            if ok == 0 {
                return None;
            }

            let size = GetFileVersionInfoSizeW(path.as_ptr(), std::ptr::null_mut());
            // u32 elements keep the block aligned for the values read from it.
            let mut info = vec![0u32; (size as usize).div_ceil(4)];
            if size == 0 || GetFileVersionInfoW(path.as_ptr(), 0, size, info.as_mut_ptr().cast()) == 0 {
                return None;
            }
            // Where a value starts and how long Windows says it is. The unit depends on the value.
            let query = |key: &str| {
                let key: Vec<u16> = key.encode_utf16().chain([0]).collect();
                let (mut at, mut length) = (std::ptr::null_mut(), 0u32);
                let found = VerQueryValueW(info.as_ptr().cast(), key.as_ptr(), &mut at, &mut length) != 0;
                let offset = (at as usize).checked_sub(info.as_ptr() as usize)?;
                (found && length > 0).then_some((offset, length as usize))
            };
            let block: &[u16] = bytemuck::cast_slice(&info);
            // This length is in bytes: one language and code page pair takes four.
            let (offset, bytes) = query("\\VarFileInfo\\Translation")?;
            let &[language, page, ..] = part(block, offset, bytes / 2)? else { return None };
            // This one is in characters.
            let (offset, characters) = query(&format!("\\StringFileInfo\\{language:04x}{page:04x}\\FileDescription"))?;
            Some(text(part(block, offset, characters)?).trim().to_string()).filter(|name| !name.is_empty())
        }
    }

    /// Captures one program until dropped.
    pub struct Capture {
        pub pid: u32,
        stop: Arc<AtomicBool>,
        thread: Option<JoinHandle<()>>,
    }

    impl Capture {
        /// `frames` receives stereo samples at [`RATE`]; `ended` runs if the stream breaks off.
        pub fn start(
            pid: u32,
            frames: impl FnMut(&[[f32; 2]]) + Send + 'static,
            ended: impl FnOnce() + Send + 'static,
        ) -> Result<Self, String> {
            let stop = Arc::new(AtomicBool::new(false));
            let (ready, started) = mpsc::channel();
            let thread_stop = stop.clone();
            let thread = std::thread::Builder::new()
                .name("app audio".into())
                .spawn(move || {
                    let _ = wasapi::initialize_mta();
                    match capture(pid, &thread_stop, &ready, frames) {
                        Ok(()) => {}
                        Err(e) => {
                            log::warn!("app audio: {e}");
                            // Reaches `start` only if the stream had not begun yet.
                            let _ = ready.send(Err(e.to_string()));
                            ended();
                        }
                    }
                })
                .map_err(|e| e.to_string())?;
            let capture = Self { pid, stop, thread: Some(thread) };
            started.recv().unwrap_or_else(|_| Err("the capture thread stopped".into()))?;
            Ok(capture)
        }
    }

    impl Drop for Capture {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Relaxed);
            if let Some(thread) = self.thread.take() {
                let _ = thread.join();
            }
        }
    }

    fn capture(
        pid: u32,
        stop: &AtomicBool,
        ready: &mpsc::Sender<Result<(), String>>,
        mut frames: impl FnMut(&[[f32; 2]]),
    ) -> Result<(), wasapi::WasapiError> {
        let format = WaveFormat::new(32, 32, SampleType::Float, RATE as usize, 2, None);
        let mut client = AudioClient::new_application_loopback_client(pid, true)?;
        let mode = StreamMode::EventsShared { autoconvert: true, buffer_duration_hns: 0 };
        client.initialize_client(&format, Direction::Capture, mode, None)?;
        let event = client.set_get_eventhandle()?;
        let reader = client.get_audiocaptureclient()?;
        client.start_stream()?;
        let _ = ready.send(Ok(()));

        let mut bytes = VecDeque::new();
        let mut block = Vec::new();
        while !stop.load(Ordering::Relaxed) {
            // No packets arrive while the program is silent, so a timeout is normal.
            if event.wait_for_event(100).is_err() {
                continue;
            }
            while reader.get_next_packet_size()?.unwrap_or(0) > 0 {
                let info = reader.read_from_device_to_deque(&mut bytes)?;
                if info.flags.silent {
                    bytes.iter_mut().for_each(|b| *b = 0);
                }
                block.clear();
                block.extend(bytes.make_contiguous().chunks_exact(8).map(|f| {
                    [f32::from_le_bytes([f[0], f[1], f[2], f[3]]), f32::from_le_bytes([f[4], f[5], f[6], f[7]])]
                }));
                bytes.clear();
                frames(&block);
            }
        }
        client.stop_stream()
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn programs_say_what_they_are_called() {
            // The test program itself carries the description from build.rs.
            assert_eq!(description(std::process::id()).as_deref(), Some("Stipple music visualizer"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn processes(list: &[(u32, u32, &str)]) -> HashMap<u32, Process> {
        list.iter().map(|&(pid, parent, exe)| (pid, Process { parent, exe: exe.into() })).collect()
    }

    #[test]
    fn browser_sound_leads_to_the_main_process() {
        let p = processes(&[(1, 0, "explorer.exe"), (10, 1, "chrome.exe"), (11, 10, "chrome.exe"), (12, 11, "Chrome.exe")]);
        assert_eq!(owner(&p, 12), Some(10));
        assert_eq!(owner(&p, 99), None);
    }

    #[test]
    fn web_view_sound_belongs_to_the_app_around_it() {
        let p = processes(&[
            (1, 0, "explorer.exe"),
            (20, 1, "ms-teams.exe"),
            (21, 20, "msedgewebview2.exe"),
            (22, 21, "msedgewebview2.exe"),
            (30, 1, "msedgewebview2.exe"),
        ]);
        assert_eq!(owner(&p, 22), Some(20));
        assert_eq!(owner(&p, 30), Some(30));
    }

    #[test]
    fn looping_parents_end() {
        let p = processes(&[(5, 6, "a.exe"), (6, 5, "a.exe"), (7, 7, "b.exe")]);
        assert!(owner(&p, 5).is_some());
        assert_eq!(owner(&p, 7), Some(7));
    }

    #[test]
    fn follows_an_app_through_a_restart() {
        let first = processes(&[(10, 1, "Spotify.exe"), (11, 10, "Spotify.exe")]);
        assert_eq!(choose(&first, &[11], "spotify.exe", None), Some(10));
        // Paused, with its sound closed: stay with it.
        assert_eq!(choose(&first, &[], "Spotify.exe", Some(10)), Some(10));
        assert_eq!(choose(&processes(&[(1, 0, "explorer.exe")]), &[], "Spotify.exe", Some(10)), None);
        let second = processes(&[(40, 1, "Spotify.exe"), (41, 40, "Spotify.exe")]);
        assert_eq!(choose(&second, &[], "Spotify.exe", Some(10)), Some(40));
    }

    #[test]
    fn version_information_is_not_read_past_its_end() {
        let block = [10, 11, 12, 13];
        assert_eq!(part(&block, 2, 2), Some(&block[1..3]));
        assert_eq!(part(&block, 4, 100), Some(&block[2..]));
        assert_eq!(part(&block, 8, 1), Some(&block[4..]));
        assert_eq!(part(&block, 10, 1), None);
        assert_eq!(part(&block, 3, 1), None);
    }

    #[test]
    fn prefers_the_copy_that_plays() {
        let p = processes(&[(10, 1, "game.exe"), (20, 1, "game.exe")]);
        assert_eq!(choose(&p, &[20], "game.exe", None), Some(20));
        assert_eq!(choose(&p, &[20], "game.exe", Some(10)), Some(20));
        assert_eq!(choose(&p, &[10, 20], "game.exe", Some(20)), Some(20));
    }
}
