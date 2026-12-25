//! What Linux desktops need: starting at login, keeping the display awake, and finding out whether
//! the picture can be seen. The window itself is an X11 one, which Wayland desktops show as well.

use std::cell::OnceCell;
use std::io;
use std::path::PathBuf;
use std::sync::mpsc::{Sender, channel};
use std::sync::OnceLock;

use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
use x11rb::connection::Connection;
use x11rb::errors::ReplyError;
use x11rb::protocol::shape::ConnectionExt as _;
use x11rb::protocol::xproto::{AtomEnum, ClientMessageEvent, ConnectionExt as _, EventMask, MapState, PropMode, Window};
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;

use crate::platform::{Rect, WindowId, cut};

/// The name desktops know the program by: its .desktop file, window class and icon.
pub const ID: &str = "stipple";

/// What the window needs from the system, with the Debian and Fedora packages it is in. These are
/// loaded while running, and without one of them opening the window would end in a crash.
const LIBRARIES: [(&str, &str, &str); 6] = [
    ("libX11.so.6", "libx11-6", "libX11"),
    ("libX11-xcb.so.1", "libx11-xcb1", "libX11-xcb"),
    ("libXcursor.so.1", "libxcursor1", "libXcursor"),
    ("libXi.so.6", "libxi6", "libXi"),
    ("libxkbcommon.so.0", "libxkbcommon0", "libxkbcommon"),
    ("libxkbcommon-x11.so.0", "libxkbcommon-x11-0", "libxkbcommon-x11"),
];

/// Explains what is missing if there is no way to open a window here.
pub fn check_desktop() -> Result<(), String> {
    // Safety: these are the system's own libraries, which are about to be loaded anyway.
    let missing: Vec<_> = LIBRARIES.iter().filter(|(file, ..)| unsafe { libloading::Library::new(file) }.is_err()).collect();
    if !missing.is_empty() {
        let list = |part: fn(&(&'static str, &'static str, &'static str)) -> &'static str| {
            missing.iter().map(|m| part(m)).collect::<Vec<_>>().join(" ")
        };
        return Err(format!(
            "Your system is missing something Stipple needs: {}\n\nOn Ubuntu or Debian, install it with:\n  \
             sudo apt install {}\nOn Fedora or AlmaLinux:\n  sudo dnf install {}",
            list(|m| m.0),
            list(|m| m.1),
            list(|m| m.2)
        ));
    }
    if std::env::var_os("DISPLAY").is_none_or(|d| d.is_empty()) {
        return Err("There is no desktop to open a window on. On Wayland, Stipple needs XWayland.".into());
    }
    Ok(())
}

/// Asks the desktop not to blank the screen or lock it.
pub fn keep_awake(on: bool) {
    static REQUESTS: OnceLock<Sender<bool>> = OnceLock::new();
    if !on && REQUESTS.get().is_none() {
        return;
    }
    // The desktop may take its time to answer, so this happens away from the picture. The request
    // lasts as long as the connection it was made on.
    let requests = REQUESTS.get_or_init(|| {
        let (sender, requests) = channel();
        let work = move || {
            let mut held = None;
            for on in requests {
                held = None;
                if on {
                    held = zbus::block_on(inhibit()).inspect_err(|e| log::warn!("could not keep the display awake: {e}")).ok();
                }
            }
            drop(held);
        };
        if let Err(e) = std::thread::Builder::new().name("keep awake".into()).spawn(work) {
            log::warn!("could not keep the display awake: {e}");
        }
        sender
    });
    let _ = requests.send(on);
}

async fn inhibit() -> zbus::Result<zbus::Connection> {
    const NAME: &str = "org.freedesktop.ScreenSaver";
    let bus = zbus::Connection::session().await?;
    let why = ("Stipple", "Showing a visualizer");
    bus.call_method(Some(NAME), "/org/freedesktop/ScreenSaver", Some(NAME), "Inhibit", &why).await?;
    Ok(bus)
}

fn autostart_file() -> Option<PathBuf> {
    Some(crate::settings::config_home()?.join("autostart/stipple.desktop"))
}

pub fn starts_with_system() -> bool {
    autostart_file().is_some_and(|f| f.exists())
}

/// The program that starts at login, if that is turned on.
pub fn login_program() -> Option<PathBuf> {
    let text = std::fs::read_to_string(autostart_file()?).ok()?;
    unquoted(text.lines().find_map(|line| line.strip_prefix("Exec="))?).map(PathBuf::from)
}

pub fn set_starts_with_system(on: bool) -> io::Result<()> {
    let file = autostart_file().ok_or(io::ErrorKind::NotFound)?;
    if !on {
        return std::fs::remove_file(file);
    }
    // An AppImage runs from a temporary folder, but says where the file itself is.
    let program = match std::env::var_os("APPIMAGE") {
        Some(path) => path.into(),
        None => crate::update::program().ok_or(io::ErrorKind::NotFound)?.to_path_buf(),
    };
    // A line break in the path would start a line of its own in the file, which could say anything.
    let program = program.to_str().filter(|p| !p.contains(char::is_control)).ok_or(io::ErrorKind::InvalidData)?;
    std::fs::create_dir_all(file.parent().unwrap())?;
    std::fs::write(file, format!("[Desktop Entry]\nType=Application\nName=Stipple\nIcon={ID}\nExec={}\n", quoted(program)))
}

/// Quotes a path for the Exec line of a .desktop file.
fn quoted(path: &str) -> String {
    let mut out = String::from("\"");
    for c in path.chars() {
        match c {
            // Backslashes are read twice: once as part of a value, once as part of the quotes.
            '\\' => out.push_str(r"\\\\"),
            '"' | '`' | '$' => out.extend([r"\\", c.encode_utf8(&mut [0; 4])]),
            '%' => out.push_str("%%"),
            c => out.push(c),
        }
    }
    out + "\""
}

/// The path in an Exec line that `quoted` made. None for lines that someone else wrote.
fn unquoted(line: &str) -> Option<String> {
    let inner = line.strip_prefix('"')?.strip_suffix('"')?;
    let path = inner.replace(r"\\", r"\");
    let (mut out, mut chars) = (String::new(), path.chars());
    while let Some(c) = chars.next() {
        out.push(match c {
            '\\' | '%' => chars.next()?,
            c => c,
        });
    }
    (quoted(&out) == line).then_some(out)
}

/// Shows a message where someone who didn't start us from a terminal can see it.
pub fn show_error(text: &str) {
    eprintln!("{text}");
    let dialogs: [(&str, &[&str]); 3] = [
        ("zenity", &["--error", "--no-markup", "--title=Stipple", "--text"]),
        ("kdialog", &["--title", "Stipple", "--error"]),
        ("notify-send", &["Stipple"]),
    ];
    for (program, options) in dialogs {
        if std::process::Command::new(program).args(options).arg(text).stderr(std::process::Stdio::null()).status().is_ok() {
            break;
        }
    }
}

x11rb::atom_manager! {
    Atoms: AtomsCookie {
        _NET_CLIENT_LIST_STACKING,
        _NET_CURRENT_DESKTOP,
        _NET_RESTACK_WINDOW,
        _NET_WM_DESKTOP,
        _NET_WM_OPAQUE_REGION,
        _NET_WM_STATE,
        _NET_WM_STATE_ABOVE,
        _NET_WM_STATE_HIDDEN,
        _NET_WM_USER_TIME,
        _NET_WM_WINDOW_OPACITY,
    }
}

struct Desktop {
    x: RustConnection,
    root: Window,
    atoms: Atoms,
}

impl Desktop {
    fn connect() -> Option<Self> {
        let (x, screen) = x11rb::connect(None).ok()?;
        let root = x.setup().roots.get(screen)?.root;
        let atoms = Atoms::new(&x).ok()?.reply().ok()?;
        Some(Self { x, root, atoms })
    }

    /// A window property made of numbers; empty if it isn't set.
    fn property(&self, window: Window, name: u32) -> Result<Vec<u32>, ReplyError> {
        let reply = self.x.get_property(false, window, name, AtomEnum::ANY, 0, 4096)?.reply()?;
        Ok(reply.value32().map(|v| v.collect()).unwrap_or_default())
    }

    /// Where a window's contents are on the screen.
    fn area(&self, window: Window) -> Result<(Rect, u8), ReplyError> {
        let size = self.x.get_geometry(window)?;
        let corner = self.x.translate_coordinates(window, self.root, 0, 0)?;
        let (size, corner) = (size.reply()?, corner.reply()?);
        let (l, t) = (corner.dst_x as i32, corner.dst_y as i32);
        Ok(([l, t, l + size.width as i32, t + size.height as i32], size.depth))
    }

    fn hidden(&self, window: Window) -> Result<bool, ReplyError> {
        if self.property(window, self.atoms._NET_WM_STATE)?.contains(&self.atoms._NET_WM_STATE_HIDDEN) {
            return Ok(true);
        }
        let on = self.property(window, self.atoms._NET_WM_DESKTOP)?;
        let current = self.property(self.root, self.atoms._NET_CURRENT_DESKTOP)?;
        // Windows that are on every desktop have the highest number there is.
        Ok(matches!((&on[..], &current[..]), ([on], [current]) if on != current && *on != u32::MAX))
    }

    /// The parts of a window that one certainly can't see through. When unsure there are none:
    /// drawing for nothing is better than a picture that stands still.
    fn opaque_parts(&self, window: Window) -> Result<Vec<Rect>, ReplyError> {
        let seen = self.x.get_window_attributes(window)?.reply()?.map_state == MapState::VIEWABLE;
        let faded = !self.property(window, self.atoms._NET_WM_WINDOW_OPACITY)?.is_empty();
        if !seen || faded || self.hidden(window)? {
            return Ok(Vec::new());
        }
        let (area, depth) = self.area(window)?;
        if depth != 32 {
            let shaped = self.x.shape_query_extents(window)?.reply()?.bounding_shaped;
            return Ok(if shaped { Vec::new() } else { vec![area] });
        }
        // Windows with rounded corners or shadows say which part of them is solid.
        let [l, t, r, b] = area;
        let parts = self.property(window, self.atoms._NET_WM_OPAQUE_REGION)?;
        let inside = |p: &[u32]| {
            let [x, y, w, h] = [p[0], p[1], p[2], p[3]].map(|n| n as i32);
            let (x, y) = (l.saturating_add(x), t.saturating_add(y));
            [x.max(l), y.max(t), x.saturating_add(w).min(r), y.saturating_add(h).min(b)]
        };
        Ok(parts.chunks_exact(4).map(inside).collect())
    }

    /// The next window in front of ours, leaving out those that are always on top.
    fn in_front(&self, own: Window) -> Result<Option<Window>, ReplyError> {
        let windows = self.property(self.root, self.atoms._NET_CLIENT_LIST_STACKING)?;
        for &window in windows.iter().skip_while(|w| **w != own).skip(1) {
            let state = self.property(window, self.atoms._NET_WM_STATE)?;
            if !state.contains(&self.atoms._NET_WM_STATE_ABOVE) && !self.hidden(window)? {
                return Ok(Some(window));
            }
        }
        Ok(None)
    }

    fn put_behind(&self, own: Window, other: Window) -> Result<(), ReplyError> {
        const FROM_USER: u32 = 2;
        const BELOW: u32 = 1;
        let ask = ClientMessageEvent::new(32, own, self.atoms._NET_RESTACK_WINDOW, [FROM_USER, other, BELOW, 0, 0]);
        let to = EventMask::SUBSTRUCTURE_NOTIFY | EventMask::SUBSTRUCTURE_REDIRECT;
        self.x.send_event(false, self.root, to, ask)?.check()
    }

    /// Zero is how a window says that the user didn't open it.
    fn dont_focus(&self, own: Window) -> Result<(), ReplyError> {
        self.x.change_property32(PropMode::REPLACE, own, self.atoms._NET_WM_USER_TIME, AtomEnum::CARDINAL, &[0])?.check()
    }

    fn covered(&self, own: Window) -> Result<bool, ReplyError> {
        if self.hidden(own)? {
            return Ok(true);
        }
        let mut visible = vec![self.area(own)?.0];
        // From the bottom to the top.
        let windows = self.property(self.root, self.atoms._NET_CLIENT_LIST_STACKING)?;
        if !windows.contains(&own) {
            return Ok(false);
        }
        for &window in windows.iter().rev().take_while(|w| **w != own) {
            // A window can disappear while we look at it.
            for part in self.opaque_parts(window).unwrap_or_default() {
                cut(&mut visible, part);
            }
            if visible.is_empty() {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

fn on_desktop<T>(window: &winit::window::Window, ask: impl FnOnce(&Desktop, Window) -> Result<T, ReplyError>) -> Option<T> {
    thread_local!(static DESKTOP: OnceCell<Option<Desktop>> = const { OnceCell::new() });
    let own = match window.window_handle().map(|h| h.as_raw()) {
        Ok(RawWindowHandle::Xlib(handle)) => handle.window as Window,
        Ok(RawWindowHandle::Xcb(handle)) => handle.window.get(),
        _ => return None,
    };
    DESKTOP.with(|d| ask(d.get_or_init(Desktop::connect).as_ref()?, own).ok())
}

/// True when the window is minimized, on another workspace, or behind other windows. On Wayland
/// desktops only other X11 windows can be seen from here.
pub fn covered(window: &winit::window::Window) -> bool {
    on_desktop(window, Desktop::covered).unwrap_or(false)
}

/// Minimized, or on another workspace.
pub fn put_away(window: &winit::window::Window) -> bool {
    on_desktop(window, Desktop::hidden).unwrap_or(false)
}

/// For before the window is shown: it should leave the keyboard to the window that has it.
pub fn dont_focus(window: &winit::window::Window) {
    on_desktop(window, Desktop::dont_focus);
}

/// The next window in front of ours, if there is one that isn't always on top.
pub fn in_front(window: &winit::window::Window) -> Option<WindowId> {
    on_desktop(window, Desktop::in_front)?.map(WindowId::from)
}

pub fn put_behind(window: &winit::window::Window, other: WindowId) {
    if let Ok(other) = Window::try_from(other) {
        on_desktop(window, |desktop, own| desktop.put_behind(own, other));
    }
}

pub fn window_icon() -> Option<winit::window::Icon> {
    let mut image = png::Decoder::new(io::Cursor::new(include_bytes!("../assets/stipple.png"))).read_info().ok()?;
    let mut pixels = vec![0; image.output_buffer_size()?];
    let info = image.next_frame(&mut pixels).ok()?;
    winit::window::Icon::from_rgba(pixels, info.width, info.height).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_icon_can_be_read() {
        assert!(window_icon().is_some());
    }

    #[test]
    fn paths_survive_a_desktop_file() {
        assert_eq!(quoted("/opt/My Apps/stipple"), r#""/opt/My Apps/stipple""#);
        assert_eq!(quoted(r"/a$b%c\d"), r#""/a\\$b%%c\\\\d""#);
        for path in ["/opt/My Apps/stipple", r"/a$b%c\d", r#"/`"\\%%/x"#] {
            assert_eq!(unquoted(&quoted(path)).as_deref(), Some(path));
        }
        assert_eq!(unquoted("stipple --demo"), None);
    }
}
