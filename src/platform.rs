//! The few things that need the operating system directly.

/// Shows a web page in the browser, or a folder.
pub fn open(target: &std::ffi::OsStr) {
    let program = if cfg!(windows) { "explorer" } else { "xdg-open" };
    if let Err(e) = std::process::Command::new(program).arg(target).spawn() {
        log::warn!("could not open a page or folder: {e}");
    }
}

/// The icon as RGBA, with its width and height.
pub fn icon_pixels() -> Option<(Vec<u8>, u32, u32)> {
    let mut image = png::Decoder::new(std::io::Cursor::new(include_bytes!("../assets/stipple.png"))).read_info().ok()?;
    let mut pixels = vec![0; image.output_buffer_size()?];
    let info = image.next_frame(&mut pixels).ok()?;
    Some((pixels, info.width, info.height))
}

/// Starting at login needs the full path of the program, which is wrong once its folder has moved.
/// A path that still leads to a program may be another copy of Stipple, so that one stays.
pub fn follow_move() -> std::io::Result<()> {
    match login_program() {
        Some(program) if !program.exists() => {
            log::info!("Stipple has moved, so starting at login has to follow");
            set_starts_with_system(true)
        }
        _ => Ok(()),
    }
}

/// Left, top, right, bottom.
#[cfg(any(windows, target_os = "linux", test))]
pub type Rect = [i32; 4];

/// Cuts `cover` out of every rectangle in `parts`.
#[cfg(any(windows, target_os = "linux", test))]
pub fn cut(parts: &mut Vec<Rect>, cover: Rect) {
    let [cl, ct, cr, cb] = cover;
    *parts = parts
        .iter()
        .flat_map(|&[l, t, r, b]| {
            let (top, bottom) = (ct.clamp(t, b), cb.clamp(t, b));
            [[l, t, r, top], [l, bottom, r, b], [l, top, cl.clamp(l, r), bottom], [cr.clamp(l, r), top, r, bottom]]
        })
        .filter(|&[l, t, r, b]| l < r && t < b)
        .collect();
}

/// Tells the windows of all programs apart, as a number that another program understands.
pub type WindowId = u64;

#[cfg(windows)]
mod imp {
    use windows_sys::Win32::Foundation::{HWND, POINT, RECT};
    use windows_sys::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute};
    use windows_sys::Win32::Graphics::Gdi::{ClientToScreen, CreateRectRgn, DeleteObject, GetWindowRgn, RGN_ERROR};
    use windows_sys::Win32::System::LibraryLoader::{LOAD_LIBRARY_SEARCH_SYSTEM32, SetDefaultDllDirectories};
    use windows_sys::Win32::System::Power::{
        ES_CONTINUOUS, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED, SetThreadExecutionState,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GW_HWNDPREV, GWL_EXSTYLE, GetClientRect, GetLayeredWindowAttributes, GetWindow, GetWindowLongW, IsIconic,
        IsWindowVisible, LWA_ALPHA, MB_ICONERROR, MB_OK, MessageBoxW, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
        SetWindowPos, WS_EX_LAYERED, WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOPMOST, WS_EX_TRANSPARENT,
    };
    use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use winit::window::Window;
    use winreg::RegKey;
    use winreg::enums::HKEY_CURRENT_USER;

    use super::WindowId;

    const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
    const RUN_NAME: &str = "Stipple";

    /// Has Windows look only in its own folder for the libraries that are loaded by name from here
    /// on, such as the ones for graphics. Otherwise it starts with the folder the program is in, and
    /// whoever can write there, in a downloads folder for one, could leave a library with the right
    /// name. What Windows loads before the program runs is not covered by this.
    pub fn only_system_libraries() {
        unsafe { SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32) };
    }

    pub fn keep_awake(on: bool) {
        let flags = if on { ES_CONTINUOUS | ES_DISPLAY_REQUIRED | ES_SYSTEM_REQUIRED } else { ES_CONTINUOUS };
        unsafe { SetThreadExecutionState(flags) };
    }

    pub fn starts_with_system() -> bool {
        login_program().is_some()
    }

    /// The program that starts at login, if that is turned on.
    pub fn login_program() -> Option<std::path::PathBuf> {
        let key = RegKey::predef(HKEY_CURRENT_USER).open_subkey(RUN_KEY).ok()?;
        let command: String = key.get_value(RUN_NAME).ok()?;
        Some(command.trim_matches('"').into())
    }

    pub fn set_starts_with_system(on: bool) -> std::io::Result<()> {
        let (key, _) = RegKey::predef(HKEY_CURRENT_USER).create_subkey(RUN_KEY)?;
        if on {
            key.set_value(RUN_NAME, &format!("\"{}\"", crate::update::program().ok_or(std::io::ErrorKind::NotFound)?.display()))
        } else {
            key.delete_value(RUN_NAME)
        }
    }

    fn handle(window: &Window) -> Option<HWND> {
        match window.window_handle().ok()?.as_raw() {
            RawWindowHandle::Win32(handle) => Some(handle.hwnd.get() as HWND),
            _ => None,
        }
    }

    /// Minimized, or on another virtual desktop.
    pub fn put_away(window: &Window) -> bool {
        handle(window).is_some_and(|own| unsafe { IsIconic(own) != 0 } || cloaked(own))
    }

    /// winit takes care of this when it creates the window.
    pub fn dont_focus(_window: &Window) {}

    /// The next window in front of ours. Leaves out those that are always on top, because going
    /// behind one of them would put ours on top as well.
    pub fn in_front(window: &Window) -> Option<WindowId> {
        let topmost = |w| unsafe { GetWindowLongW(w, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST != 0 };
        let mut above = handle(window)?;
        for _ in 0..1000 {
            above = unsafe { GetWindow(above, GW_HWNDPREV) };
            if above.is_null() || topmost(above) {
                return None;
            }
            if unsafe { IsWindowVisible(above) != 0 && IsIconic(above) == 0 } && !cloaked(above) {
                return Some(above as usize as WindowId);
            }
        }
        None
    }

    pub fn put_behind(window: &Window, other: WindowId) {
        let Some(own) = handle(window) else { return };
        let other = other as usize as HWND;
        // It may have closed meanwhile.
        if unsafe { IsWindowVisible(other) } != 0 {
            unsafe { SetWindowPos(own, other, 0, 0, 0, 0, SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE) };
        }
    }

    /// True when other windows hide all of the picture, or it is on another virtual desktop.
    pub fn covered(window: &Window) -> bool {
        let Some(own) = handle(window) else { return false };
        if cloaked(own) {
            return true;
        }
        let mut client = RECT::default();
        let mut corner = POINT::default();
        if unsafe { GetClientRect(own, &mut client) == 0 || ClientToScreen(own, &mut corner) == 0 } {
            return false;
        }
        let mut visible = vec![[corner.x, corner.y, corner.x + client.right, corner.y + client.bottom]];
        // Walk the windows in front of ours. The limit is in case they are reordered meanwhile.
        let mut above = own;
        for _ in 0..1000 {
            above = unsafe { GetWindow(above, GW_HWNDPREV) };
            if above.is_null() {
                break;
            }
            if let Some(r) = opaque_area(above) {
                super::cut(&mut visible, r);
                if visible.is_empty() {
                    return true;
                }
            }
        }
        false
    }

    /// Hidden by the system although it counts as visible, as on another virtual desktop.
    fn cloaked(window: HWND) -> bool {
        let mut cloaked = 0u32;
        let result = unsafe { DwmGetWindowAttribute(window, DWMWA_CLOAKED as u32, (&raw mut cloaked).cast(), 4) };
        result == 0 && cloaked != 0
    }

    /// The area a window hides, or None if one could see through it. When unsure it is None:
    /// drawing for nothing is better than a picture that stands still.
    fn opaque_area(window: HWND) -> Option<super::Rect> {
        unsafe {
            if IsWindowVisible(window) == 0 || IsIconic(window) != 0 || cloaked(window) {
                return None;
            }
            let style = GetWindowLongW(window, GWL_EXSTYLE) as u32;
            if style & (WS_EX_TRANSPARENT | WS_EX_NOREDIRECTIONBITMAP) != 0 {
                return None;
            }
            if style & WS_EX_LAYERED != 0 {
                let (mut alpha, mut flags) = (0, 0);
                let known = GetLayeredWindowAttributes(window, std::ptr::null_mut(), &mut alpha, &mut flags) != 0;
                if !known || flags != LWA_ALPHA || alpha != 255 {
                    return None;
                }
            }
            let region = CreateRectRgn(0, 0, 0, 0);
            let shaped = GetWindowRgn(window, region) != RGN_ERROR;
            DeleteObject(region);
            if shaped {
                return None;
            }
            // Unlike GetWindowRect this leaves out the invisible resize borders.
            let mut r = RECT::default();
            let size = size_of::<RECT>() as u32;
            let result = DwmGetWindowAttribute(window, DWMWA_EXTENDED_FRAME_BOUNDS as u32, (&raw mut r).cast(), size);
            (result == 0).then_some([r.left, r.top, r.right, r.bottom])
        }
    }

    pub fn window_icon() -> Option<winit::window::Icon> {
        use winit::platform::windows::IconExtWindows;
        // build.rs embeds the icon as resource 1.
        winit::window::Icon::from_resource(1, None).ok()
    }

    pub fn show_error(text: &str) {
        let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
        let (text, title) = (wide(text), wide("Stipple"));
        unsafe { MessageBoxW(std::ptr::null_mut(), text.as_ptr(), title.as_ptr(), MB_OK | MB_ICONERROR) };
    }
}

#[cfg(target_os = "linux")]
use crate::linux as imp;

#[cfg(not(any(windows, target_os = "linux")))]
mod imp {
    pub fn keep_awake(_on: bool) {}

    pub fn starts_with_system() -> bool {
        false
    }

    pub fn login_program() -> Option<std::path::PathBuf> {
        None
    }

    pub fn set_starts_with_system(_on: bool) -> std::io::Result<()> {
        Err(std::io::ErrorKind::Unsupported.into())
    }

    pub fn covered(_window: &winit::window::Window) -> bool {
        false
    }

    pub fn put_away(_window: &winit::window::Window) -> bool {
        false
    }

    pub fn dont_focus(_window: &winit::window::Window) {}

    pub fn in_front(_window: &winit::window::Window) -> Option<super::WindowId> {
        None
    }

    pub fn put_behind(_window: &winit::window::Window, _other: super::WindowId) {}

    pub fn window_icon() -> Option<winit::window::Icon> {
        None
    }

    pub fn show_error(text: &str) {
        eprintln!("{text}");
    }
}

pub use imp::*;

#[cfg(test)]
mod tests {
    use super::*;

    fn left(covers: &[Rect]) -> i32 {
        let mut parts = vec![[0, 0, 100, 100]];
        for &c in covers {
            cut(&mut parts, c);
        }
        parts.iter().map(|[l, t, r, b]| (r - l) * (b - t)).sum()
    }

    #[test]
    fn covering_windows_add_up() {
        assert_eq!(left(&[[200, 0, 300, 100]]), 10_000);
        assert_eq!(left(&[[25, 25, 75, 75]]), 7_500);
        assert_eq!(left(&[[-10, -10, 60, 110], [50, -10, 110, 110]]), 0);
        assert_eq!(left(&[[0, 0, 100, 99], [0, 0, 99, 100]]), 1);
    }
}
