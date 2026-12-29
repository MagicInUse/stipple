//! The window: timing, keyboard, what is drawn over the picture, and resting when nothing plays.

use std::sync::Arc;
use std::time::{Duration, Instant};

use egui::{Align2, Color32, FontId, Sense, ViewportId};
use winit::application::ApplicationHandler;
use winit::dpi::{PhysicalPosition, PhysicalSize};
use winit::event::{ElementState, MouseButton, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{Key, NamedKey};
use winit::window::{Fullscreen, ResizeDirection, Window, WindowId, WindowLevel};

use crate::analysis::{Analysis, HISTORY, approach};
use crate::audio::{self, Available, DEMO_RATE, DemoTrack};
use crate::customize::Panel;
use crate::gpu::{self, Gpu, Renderer};
use crate::help::{self, Help};
use crate::menu::{self, Action, Bar, Menu, news_text};
use crate::platform;
use crate::scenes::{self, Scene, Stage};
use crate::settings::{Card, Pool, Quality, Settings, Updates};
use crate::update::{self, Answer, News, Updater};

/// Silence this long starts the fade to black.
const QUIET_AFTER: f32 = 6.0;
/// How often to listen for music while the screen is dark.
const DARK_CHECK: Duration = Duration::from_millis(100);
/// How often to look up the refresh rate, which changes when the window moves to another monitor.
const REFRESH_CHECK: Duration = Duration::from_secs(2);
/// How often to check whether other windows hide the picture.
const COVERED_CHECK: Duration = Duration::from_millis(500);
const CURSOR_HIDES_AFTER: Duration = Duration::from_millis(2500);
const NAME_SHOWS_FOR: Duration = Duration::from_millis(2200);
/// Messages in the middle leave after a while, so they don't burn in or keep the screen lit.
const HINT_SHOWS_FOR: Duration = Duration::from_secs(20);
const FAVORITE_SHOWS_FOR: Duration = Duration::from_secs(4);
const NEWS_SHOWS_FOR: Duration = Duration::from_secs(12);
/// Until there is an answer, which can take a while where the internet is slow.
const LOOKING_SHOWS_FOR: Duration = Duration::from_secs(120);
/// Without an answer the notices of the first start leave too, and come back with the pointer.
const NOTICE_SHOWS_FOR: Duration = Duration::from_secs(60);
/// The second click of a double click on a notice must not answer the next one, or go full screen.
const NOTICE_PAUSE: Duration = Duration::from_secs(1);
/// Without music for this long, the panel for changing scenes gets something to show.
const PREVIEW_AFTER: f32 = 1.5;
/// Panels and menus close when nobody has touched Stipple for this long. Left open they would burn
/// in, and keep the picture from going dark and new versions from starting.
const PANEL_SHOWS_FOR: Duration = Duration::from_secs(5 * 60);
const EDGE: f64 = 7.0;
/// Restarting for a new version waits until nothing has played, and nobody has touched Stipple, for
/// this long, so that hardly anyone notices.
const QUIET_MOMENT: Duration = Duration::from_secs(60);
/// Where it never gets quiet, a short gap in the picture after a day is better than no updates.
const QUIET_ENOUGH_AFTER: Duration = Duration::from_secs(24 * 60 * 60);
/// How often to look whether the graphics driver is back, at first and when it takes long.
const RECOVER_EVERY: Duration = Duration::from_secs(1);
const RECOVER_EVERY_LATER: Duration = Duration::from_secs(60);
/// Graphics that fail again this soon count as failing in a row. Stipple may be what upsets the
/// driver then, and each time can freeze the whole screen for seconds, so it doesn't go on forever.
const STEADY_AFTER: Duration = Duration::from_secs(120);
const LOSSES_IN_A_ROW: u32 = 3;
/// How often to try with the same window before opening a new one.
const TRIES_PER_WINDOW: u32 = 3;

/// Starting again as a new version.
#[derive(Clone, Copy)]
pub enum Restart {
    /// The user asked for it.
    Asked,
    /// Nobody did, so the new window must not get in anyone's way. It only takes the keyboard if
    /// the old one had it, and goes behind the window that was in front of the old one.
    ByItself { focus: bool, behind: Option<platform::WindowId> },
}

/// `began` says whether this start is such a restart. Returns the restart to do next, if any.
pub fn run(demo: bool, began: Option<Restart>) -> Result<Option<Restart>, String> {
    let no_start = |e: String| format!("Stipple could not start.\n\n{e}");
    #[cfg(target_os = "linux")]
    crate::linux::check_desktop().map_err(no_start)?;
    let events = EventLoop::new().map_err(|e| no_start(e.to_string()))?;
    let mut app = App { demo, began, screen: None, problem: None };
    events.run_app(&mut app).map_err(|e| e.to_string())?;
    match app.problem {
        Some(problem) => Err(problem),
        None => Ok(app.screen.and_then(|s| s.restart)),
    }
}

struct App {
    demo: bool,
    began: Option<Restart>,
    screen: Option<Screen>,
    problem: Option<String>,
}

enum Feed {
    Live(Arc<audio::Shared>),
    Demo(DemoTrack),
}

struct Screen {
    settings: Settings,
    feed: Feed,
    samples: Vec<[f32; 2]>,
    audio: Analysis,
    stage: Stage,
    egui: egui_winit::State,
    /// None while waiting for the graphics driver to come back.
    graphics: Option<Graphics>,
    config: wgpu::SurfaceConfiguration,
    software: bool,
    backend: wgpu::Backends,
    card: Card,
    window: Arc<Window>,

    last_frame: Instant,
    next_frame: Instant,
    last_shuffle: Instant,
    last_pointer: Instant,
    /// The last click, key, movement of the pointer, or change of the window's place or focus.
    last_used: Instant,
    pointer: PhysicalPosition<f64>,
    cursor_shown: bool,
    menu_open: bool,
    bar: Bar,
    panel: Panel,
    help: Help,
    about_open: bool,
    icon: Option<egui::TextureHandle>,
    small_icon: Option<egui::TextureHandle>,
    /// Plays, without a sound, while the panel is open and nothing else does.
    preview: Option<(DemoTrack, Vec<[f32; 2]>)>,
    quiet_for: f32,
    /// Settings changed since they were saved, which waits while something is dragged.
    unsaved: bool,
    name_until: Instant,
    /// 1 while awake, falls to 0 when it goes dark in silence.
    lit: f32,
    heard_anything: bool,
    status: String,
    hint_until: Instant,
    minimized: bool,
    /// Refresh rate of the monitor, and when to ask the system about it again.
    refresh: f32,
    refresh_until: Instant,
    /// The last run of the interface drew something, so it has to run again to clear it.
    ui_visible: bool,
    covered: bool,
    covered_until: Instant,
    awake_requested: bool,
    graphics_since: Instant,
    losses: u32,
    recover_tries: u32,
    recover_at: Instant,
    starts_with_system: bool,
    updater: Option<Updater>,
    news: Option<News>,
    news_since: Instant,
    /// The news still has to be shown on the picture, which waits until that is lit.
    news_is_new: bool,
    /// What is new, or what came of looking for it.
    message: String,
    message_until: Instant,
    /// The choice on the question about updates, before it is confirmed.
    choice: Updates,
    notice_until: Instant,
    restart: Option<Restart>,
    /// This start was a restart that nobody asked for.
    unasked: bool,
    /// The window to stay behind, until the first picture is drawn.
    behind: Option<platform::WindowId>,
}

/// What a new user has to know or decide, one at a time.
#[derive(Clone, Copy, PartialEq)]
enum Notice {
    Flashing,
    Updates,
}

impl ApplicationHandler for App {
    fn resumed(&mut self, events: &ActiveEventLoop) {
        if self.screen.is_none() {
            match Screen::open(events, self.demo, self.began) {
                Ok(screen) => self.screen = Some(screen),
                Err(problem) => {
                    self.problem = Some(format!("Stipple could not start.\n\n{problem}"));
                    events.exit();
                }
            }
        }
    }

    fn window_event(&mut self, events: &ActiveEventLoop, id: WindowId, event: WindowEvent) {
        if let Some(screen) = &mut self.screen
            && screen.window.id() == id
            && screen.on_event(event)
        {
            events.exit();
        }
    }

    fn about_to_wait(&mut self, events: &ActiveEventLoop) {
        if let Some(screen) = &mut self.screen {
            if let Err(problem) = screen.recover(events) {
                self.problem = Some(problem);
                events.exit();
                return;
            }
            let now = Instant::now();
            if now >= screen.next_frame {
                screen.window.request_redraw();
                events.set_control_flow(ControlFlow::Wait);
            } else {
                events.set_control_flow(ControlFlow::WaitUntil(screen.next_frame));
            }
        }
    }

    fn exiting(&mut self, _: &ActiveEventLoop) {
        if let Some(screen) = &mut self.screen {
            platform::keep_awake(false);
            screen.remember_window();
            screen.settings.maximized = !screen.settings.fullscreen && screen.window.is_maximized();
            // Closed before there was a picture, for example while covered. That says nothing about the card.
            if let Some((_, begun)) = &mut screen.settings.card_on_trial {
                *begun = false;
            }
            screen.settings.save();
            if let Some(updater) = &screen.updater {
                updater.settle();
            }
        }
    }
}

fn level(on_top: bool) -> WindowLevel {
    if on_top { WindowLevel::AlwaysOnTop } else { WindowLevel::Normal }
}

/// Everything that is made with the graphics device. After a loss all of it has to go before a new
/// device can draw to the same window: Windows only frees the window when nothing is left that
/// refers to the old pictures in it.
struct Graphics {
    surface: wgpu::Surface<'static>,
    renderer: Renderer,
    egui_renderer: egui_wgpu::Renderer,
    still: Option<Still>,
    gpu: Gpu,
}

/// The interface as it was drawn last. Its buffers are still on the GPU, so while nothing changes in
/// the menu bar and the open panels it can be drawn again as it is.
///
/// Besides less work, that matters because `egui_wgpu` makes two buffers and throws them away every
/// time it runs, and an Intel driver loses memory with each (see `Renderer::uploads`).
struct Still {
    jobs: Vec<egui::ClippedPrimitive>,
    screen: egui_wgpu::ScreenDescriptor,
    shows: Shows,
    /// When egui wants to run again by itself, for example for a blinking cursor.
    until: Option<Instant>,
}

/// What the interface shows that can change without a click or key.
#[derive(Clone, Copy, PartialEq)]
struct Shows {
    scene: Scene,
    preview: bool,
    /// How visible the menu bar is, up to `BAR_STEPS`.
    bar: u32,
    /// The Customize panel, the help and the About window.
    open: [bool; 3],
}

/// The menu bar fades with the picture in this many steps, because each is a run of the interface.
const BAR_STEPS: u32 = 12;

fn start_graphics(
    events: &ActiveEventLoop,
    window: &Arc<Window>,
    backends: wgpu::Backends,
    card: Card,
    software: bool,
) -> Result<(Graphics, wgpu::SurfaceConfiguration), String> {
    let instance = gpu::instance(backends, Some(events.owned_display_handle()));
    let surface = instance.create_surface(window.clone()).map_err(|e| e.to_string())?;
    let (gpu, adapter) = Gpu::new(&instance, Some(&surface), card)?;
    if gpu.software && !software {
        return Err("only draws in software".into());
    }
    let size = window.inner_size();
    let mut config = surface
        .get_default_config(&adapter, size.width.max(1), size.height.max(1))
        .ok_or("the graphics adapter cannot draw to this window")?;
    // The shaders work in display (gamma) values, so avoid a second conversion.
    let formats = surface.get_capabilities(&adapter).formats;
    config.format = formats.iter().copied().find(|f| !f.is_srgb()).unwrap_or(config.format);
    config.present_mode = wgpu::PresentMode::AutoVsync;
    config.desired_maximum_frame_latency = 1;

    // A driver that rejects a shader should lead to the next backend, not a crash.
    let scope = gpu.device.push_error_scope(wgpu::ErrorFilter::Validation);
    let internal = gpu.device.push_error_scope(wgpu::ErrorFilter::Internal);
    surface.configure(&gpu.device, &config);
    let renderer = Renderer::new(&gpu, config.format);
    // This one ends the program if it can't fill its buffers.
    if gpu.is_lost() {
        return Err("the graphics device was lost right away".into());
    }
    let egui_renderer = egui_wgpu::Renderer::new(&gpu.device, config.format, Default::default());
    let errors = [pollster::block_on(internal.pop()), pollster::block_on(scope.pop())];
    if let Some(error) = errors.into_iter().flatten().next() {
        return Err(error.to_string());
    }
    if gpu.is_lost() {
        return Err("the graphics device was lost soon".into());
    }
    Ok((Graphics { surface, renderer, egui_renderer, still: None, gpu }, config))
}

/// Whether to accept drawing in software, for each round of trying.
///
/// Linux often has a Vulkan that computes everything on the processor, also where OpenGL could use
/// the graphics chip. That is only better than nothing.
const ROUNDS: &[bool] = if cfg!(target_os = "linux") { &[false, true] } else { &[true] };

fn find_graphics(
    events: &ActiveEventLoop,
    window: &Arc<Window>,
    backends: &[wgpu::Backends],
    cards: &[Card],
    rounds: &[bool],
) -> Result<(Graphics, wgpu::SurfaceConfiguration), String> {
    let mut problems = Vec::new();
    for &software in rounds {
        for &backends in backends {
            // The other card comes before the other way of drawing, which is the riskier change.
            for &card in cards {
                match start_graphics(events, window, backends, card, software) {
                    Ok(graphics) => return Ok(graphics),
                    Err(e) => {
                        log::warn!("{backends:?}, {card:?}: {e}");
                        problems.push(format!("{backends:?}: {e}"));
                    }
                }
            }
        }
    }
    Err(problems.join("\n"))
}

/// The menu and the messages.
fn start_interface(window: &Window, gpu: &Gpu) -> egui_winit::State {
    let context = egui::Context::default();
    context.set_theme(egui::Theme::Dark);
    egui_winit::State::new(
        context,
        ViewportId::ROOT,
        window,
        Some(window.scale_factor() as f32),
        None,
        Some(gpu.device.limits().max_texture_dimension_2d as usize),
    )
}

fn resize_icon(edge: ResizeDirection) -> egui::CursorIcon {
    match edge {
        ResizeDirection::North => egui::CursorIcon::ResizeNorth,
        ResizeDirection::NorthEast => egui::CursorIcon::ResizeNorthEast,
        ResizeDirection::East => egui::CursorIcon::ResizeEast,
        ResizeDirection::SouthEast => egui::CursorIcon::ResizeSouthEast,
        ResizeDirection::South => egui::CursorIcon::ResizeSouth,
        ResizeDirection::SouthWest => egui::CursorIcon::ResizeSouthWest,
        ResizeDirection::West => egui::CursorIcon::ResizeWest,
        ResizeDirection::NorthWest => egui::CursorIcon::ResizeNorthWest,
    }
}

/// Whether the system draws the title bar.
fn decorated(settings: &Settings) -> bool {
    settings.title_bar && !(menu::ONE_ROW && settings.menu_bar)
}

/// A title bar of our own gets the shadow and round corners that the system gives to windows with
/// its title bar. Without any title bar the picture stays bare.
fn frame_like_others(_window: &Window, _settings: &Settings) {
    #[cfg(windows)]
    {
        use winit::platform::windows::{CornerPreference, WindowExtWindows};
        let own = _settings.title_bar && !decorated(_settings);
        _window.set_undecorated_shadow(own);
        _window.set_corner_preference(if own { CornerPreference::Round } else { CornerPreference::Default });
    }
}

/// A window as it was left, not shown yet. `focus` says whether it takes the keyboard when it is.
fn make_window(events: &ActiveEventLoop, settings: &Settings, focus: bool) -> Result<Arc<Window>, String> {
    let mut attributes = Window::default_attributes()
        .with_title("Stipple")
        .with_window_icon(platform::window_icon())
        .with_inner_size(PhysicalSize::new(settings.size[0], settings.size[1]))
        .with_min_inner_size(PhysicalSize::new(160, 90))
        .with_decorations(decorated(settings))
        .with_window_level(level(settings.always_on_top))
        .with_theme(Some(winit::window::Theme::Dark))
        .with_active(focus)
        .with_visible(false);
    #[cfg(target_os = "linux")]
    {
        use winit::platform::x11::WindowAttributesExtX11;
        attributes = attributes.with_name(crate::linux::ID, crate::linux::ID);
    }
    // Only go back to a spot that is still on a connected monitor.
    let on_a_monitor = |[x, y]: [i32; 2]| {
        events.available_monitors().any(|m| {
            let (p, s) = (m.position(), m.size());
            x + 80 > p.x && x < p.x + s.width as i32 - 40 && y + 10 > p.y && y < p.y + s.height as i32 - 40
        })
    };
    if let Some(p) = settings.position.filter(|&p| on_a_monitor(p)) {
        attributes = attributes.with_position(PhysicalPosition::new(p[0], p[1]));
    }
    let window = Arc::new(events.create_window(attributes).map_err(|e| e.to_string())?);
    frame_like_others(&window, settings);
    if settings.fullscreen {
        window.set_fullscreen(Some(Fullscreen::Borderless(None)));
    }
    if !focus {
        platform::dont_focus(&window);
    }
    Ok(window)
}

impl Screen {
    fn open(events: &ActiveEventLoop, demo: bool, began: Option<Restart>) -> Result<Self, String> {
        let (unasked, focus, behind) = match began {
            Some(Restart::ByItself { focus, behind }) => (true, focus, behind),
            _ => (false, true, None),
        };
        let mut settings = Settings::load();
        // A card picked in the menu gets one start to show a picture. Until it has, the file keeps
        // the card that worked, so that one that brings Stipple down can't do it twice.
        let (card, card_failed) = match settings.card_on_trial {
            Some((card, false)) => {
                settings.card_on_trial = Some((card, true));
                settings.save();
                (card, false)
            }
            Some((_, true)) => {
                log::warn!("the graphics card picked last did not get to a picture, so the one before stays");
                settings.card_on_trial = None;
                settings.save();
                (settings.card, true)
            }
            None => (settings.card, false),
        };
        let window = make_window(events, &settings, focus)?;
        let (graphics, config) = find_graphics(events, &window, &gpu::backends(), card.order(), ROUNDS)?;
        let egui = start_interface(&window, &graphics.gpu);
        window.set_visible(true);
        if settings.maximized && !settings.fullscreen {
            window.set_maximized(true);
        }
        if let Some(other) = behind {
            platform::put_behind(&window, other);
        }

        let now = Instant::now();
        // Whoever didn't ask for a restart shouldn't find a lit screen or messages because of it.
        let greet_until = |time: Duration| if unasked { now } else { now + time };
        let mut audio = Analysis::new();
        if unasked {
            audio.silent_for = QUIET_AFTER + 0.1;
        }
        let seed = std::time::UNIX_EPOCH.elapsed().map_or(1, |d| d.subsec_nanos());
        Ok(Self {
            stage: Stage::new(settings.scene, seed),
            // The demo is for trying out scenes, which should not replace the program being worked on.
            updater: if demo { None } else { Updater::start(settings.updates()) },
            feed: if demo { Feed::Demo(DemoTrack::new()) } else { Feed::Live(audio::start(settings.source.clone())) },
            settings,
            samples: vec![[0.0; 2]; HISTORY],
            audio,
            egui,
            software: graphics.gpu.software,
            backend: graphics.gpu.backend,
            card: graphics.gpu.card,
            graphics: Some(graphics),
            config,
            window,
            last_frame: now,
            next_frame: now,
            last_shuffle: now,
            last_pointer: if unasked { now.checked_sub(CURSOR_HIDES_AFTER).unwrap_or(now) } else { now },
            last_used: now,
            pointer: PhysicalPosition::default(),
            cursor_shown: true,
            menu_open: false,
            bar: Bar::default(),
            panel: Panel::default(),
            help: Help::default(),
            about_open: false,
            icon: None,
            small_icon: None,
            preview: None,
            quiet_for: 0.0,
            unsaved: false,
            name_until: greet_until(NAME_SHOWS_FOR),
            lit: if unasked { 0.0 } else { 1.0 },
            heard_anything: false,
            status: String::new(),
            hint_until: greet_until(HINT_SHOWS_FOR),
            minimized: false,
            refresh: 60.0,
            refresh_until: now,
            ui_visible: true,
            covered: false,
            covered_until: now,
            awake_requested: false,
            graphics_since: now,
            losses: 0,
            recover_tries: 0,
            recover_at: now,
            starts_with_system: platform::starts_with_system(),
            news: None,
            news_since: now,
            news_is_new: false,
            message: if card_failed { "That graphics card didn't work here, so Stipple went back.".into() } else { String::new() },
            message_until: if card_failed { now + NEWS_SHOWS_FOR } else { now },
            choice: Updates::Never,
            notice_until: greet_until(NOTICE_SHOWS_FOR),
            restart: None,
            unasked,
            behind,
        })
    }

    /// Returns true when the program should end.
    fn on_event(&mut self, event: WindowEvent) -> bool {
        // Egui must not see this one: a button at the edge would take it for a click.
        if matches!(event, WindowEvent::MouseInput { state: ElementState::Pressed, button: MouseButton::Left, .. })
            && let Some(edge) = self.edge_under_pointer()
        {
            self.touched();
            let _ = self.window.drag_resize_window(edge);
            return false;
        }
        let taken = self.egui.on_window_event(&self.window, &event).consumed;
        // Typing and scrolling in the panel is use too.
        if taken && matches!(event, WindowEvent::KeyboardInput { .. } | WindowEvent::MouseWheel { .. }) {
            self.last_used = Instant::now();
        }
        match event {
            WindowEvent::CloseRequested => return true,
            WindowEvent::Resized(size) => {
                // Windows leaves a window without a title bar a small size when it is put away. It
                // reports the size again when the window comes back, which not every system does.
                self.minimized = size.width == 0 || size.height == 0 || cfg!(windows) && self.window.is_minimized() == Some(true);
                if !self.minimized {
                    self.config.width = size.width;
                    self.config.height = size.height;
                    if let Some(graphics) = &self.graphics {
                        graphics.surface.configure(&graphics.gpu.device, &self.config);
                    }
                    self.remember_window();
                    self.next_frame = Instant::now();
                }
            }
            WindowEvent::Moved(_) => {
                self.last_used = Instant::now();
                self.remember_window();
            }
            // Bringing the window to the front is use too, even before the first click or key.
            WindowEvent::Focused(_) => {
                self.last_used = Instant::now();
                self.bar.leave();
            }
            WindowEvent::CursorMoved { position, .. } => {
                // Windows repeats this event while the pointer rests; only real movement counts.
                if (position.x - self.pointer.x).abs() + (position.y - self.pointer.y).abs() > 1.0 {
                    self.pointer = position;
                    self.last_pointer = Instant::now();
                    self.last_used = self.last_pointer;
                    self.show_cursor(true);
                }
            }
            WindowEvent::MouseInput { state: ElementState::Pressed, .. } => self.touched(),
            // Alt that was already down when the window got the keyboard is not meant for it.
            WindowEvent::KeyboardInput { event, is_synthetic, .. } if event.logical_key == Key::Named(NamedKey::Alt) => {
                if !event.repeat && !is_synthetic {
                    self.last_used = Instant::now();
                    self.next_frame = self.last_used;
                    self.bar.alt(event.state == ElementState::Pressed);
                }
            }
            WindowEvent::KeyboardInput { event, .. } if event.state == ElementState::Pressed => {
                self.last_used = Instant::now();
                self.next_frame = self.last_used;
                self.bar.other_input();
                let opens_menu = matches!(event.logical_key.as_ref(), Key::Character(key) if self.bar.letter(key));
                // The arrows move around in an open menu, and Esc closes only that.
                if opens_menu || taken || self.menu_open {
                    return false;
                }
                match event.logical_key.as_ref() {
                    Key::Named(NamedKey::ArrowRight) => self.go_to(self.stage.neighbour(1)),
                    Key::Named(NamedKey::ArrowLeft) => self.go_to(self.stage.neighbour(-1)),
                    Key::Named(NamedKey::Space) if self.bar.alt_is_down() => self.window_menu(egui::pos2(0.0, self.bar_height())),
                    Key::Named(NamedKey::Space) if !event.repeat => self.go_to_random(),
                    Key::Named(NamedKey::F11 | NamedKey::Enter) | Key::Character("f" | "F") if !event.repeat => {
                        self.toggle_fullscreen();
                    }
                    Key::Character("s" | "S") if !event.repeat => {
                        let before = self.settings.clone();
                        self.settings.toggle_favorite(self.stage.scene);
                        self.apply(&before);
                        self.settings.save();
                    }
                    Key::Character("c" | "C") if !event.repeat => self.panel.open = !self.panel.open,
                    Key::Named(NamedKey::F1) if !event.repeat => self.help.open = !self.help.open,
                    Key::Named(NamedKey::Escape) if self.about_open => self.about_open = false,
                    Key::Named(NamedKey::Escape) if self.help.open => self.help.open = false,
                    Key::Named(NamedKey::Escape) if self.panel.open => self.panel.open = false,
                    Key::Named(NamedKey::Escape) if self.settings.fullscreen => self.toggle_fullscreen(),
                    _ => {}
                }
            }
            WindowEvent::RedrawRequested => return self.redraw(),
            _ => {}
        }
        false
    }

    /// A button of the mouse went down.
    fn touched(&mut self) {
        self.last_pointer = Instant::now();
        self.last_used = self.last_pointer;
        self.next_frame = self.last_pointer;
        self.bar.other_input();
    }

    fn remember_window(&mut self) {
        if self.settings.fullscreen || self.window.is_maximized() || self.window.is_minimized() == Some(true) {
            return;
        }
        if let Ok(p) = self.window.outer_position() {
            self.settings.position = Some([p.x, p.y]);
        }
        let size = self.window.inner_size();
        if size.width > 0 && size.height > 0 {
            self.settings.size = [size.width, size.height];
        }
    }

    fn go_to(&mut self, scene: Scene) {
        self.stage.go_to(scene);
        self.settings.scene = scene;
        self.settings.save();
        self.last_shuffle = Instant::now();
        self.name_until = self.last_shuffle + NAME_SHOWS_FOR;
    }

    /// From the favorites while it plays those, else from all scenes.
    fn go_to_random(&mut self) {
        let scene = match self.settings.shuffles() {
            Some(Pool::Favorites) => self.stage.random_other(self.settings.favorites.iter().copied()),
            _ => self.stage.random_other(scenes::all()),
        };
        // The only favorite may be on already.
        self.go_to(scene.unwrap_or(self.stage.scene));
    }

    fn toggle_fullscreen(&mut self) {
        self.remember_window();
        self.settings.fullscreen = !self.settings.fullscreen;
        self.window.set_fullscreen(self.settings.fullscreen.then_some(Fullscreen::Borderless(None)));
        self.settings.save();
    }

    fn panels(&self) -> [bool; 3] {
        [self.panel.open, self.help.open, self.about_open]
    }

    /// Whether the menu bar has a place of its own above the picture. Otherwise it is drawn over the
    /// picture, and only while the pointer moves.
    fn bar_has_place(&self) -> bool {
        let height = self.config.height as f32 / self.egui.egui_ctx().pixels_per_point();
        self.settings.menu_bar && self.settings.title_bar && !self.settings.fullscreen && (menu::ONE_ROW || height >= menu::ROOM)
    }

    fn bar_is_title(&self) -> bool {
        menu::ONE_ROW && self.bar_has_place()
    }

    /// In whole pixels, so that the picture begins right below it.
    fn bar_height(&self) -> f32 {
        let scale = self.egui.egui_ctx().pixels_per_point();
        let height = if self.bar_is_title() { menu::TITLE_HEIGHT } else { menu::HEIGHT };
        (height * scale).round() / scale
    }

    /// How many rows of the window that takes from the picture.
    fn bar_rows(&self) -> u32 {
        if self.bar_has_place() { (self.bar_height() * self.egui.egui_ctx().pixels_per_point()).round() as u32 } else { 0 }
    }

    fn window_menu(&self, at: egui::Pos2) {
        let scale = self.egui.egui_ctx().pixels_per_point();
        self.window.show_window_menu(PhysicalPosition::new((at.x * scale) as i32, (at.y * scale) as i32));
    }

    /// How visible the menu bar is, up to `BAR_STEPS`. It goes dark together with the picture.
    fn bar_visible(&self, now: Instant) -> u32 {
        let used = self.menu_open || now - self.last_pointer < CURSOR_HIDES_AFTER;
        if self.bar.active || self.settings.menu_bar && used {
            BAR_STEPS
        } else if self.bar_has_place() {
            (self.lit * BAR_STEPS as f32).round() as u32
        } else {
            0
        }
    }

    fn show_cursor(&mut self, show: bool) {
        if show != self.cursor_shown {
            self.window.set_cursor_visible(show);
            self.cursor_shown = show;
        }
    }

    /// Without a title bar the system gives no resize borders, so provide them.
    fn edge_under_pointer(&self) -> Option<ResizeDirection> {
        if decorated(&self.settings) || self.settings.fullscreen || self.menu_open {
            return None;
        }
        let edge = EDGE * self.window.scale_factor();
        let (w, h) = (self.config.width as f64, self.config.height as f64);
        let PhysicalPosition { x, y } = self.pointer;
        // The buttons and menus at the top need the room.
        let top = if self.bar_is_title() { edge * 0.6 } else { edge };
        let found = match (x < edge, x > w - edge, y < top, y > h - edge) {
            (true, _, true, _) => ResizeDirection::NorthWest,
            (_, true, true, _) => ResizeDirection::NorthEast,
            (true, _, _, true) => ResizeDirection::SouthWest,
            (_, true, _, true) => ResizeDirection::SouthEast,
            (true, ..) => ResizeDirection::West,
            (_, true, ..) => ResizeDirection::East,
            (_, _, true, _) => ResizeDirection::North,
            (_, _, _, true) => ResizeDirection::South,
            _ => return None,
        };
        (!self.window.is_maximized()).then_some(found)
    }

    fn drag(&mut self) {
        let _ = self.window.drag_window();
        self.release_pointer();
    }

    /// The system swallows the button release after a window drag, so tell egui about it.
    fn release_pointer(&mut self) {
        let scale = self.window.scale_factor();
        let pos = egui::pos2((self.pointer.x / scale) as f32, (self.pointer.y / scale) as f32);
        self.egui.egui_input_mut().events.push(egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: Default::default(),
        });
    }

    fn listen(&mut self, dt: f32) {
        let rate = match &mut self.feed {
            Feed::Live(shared) => {
                shared.latest(&mut self.samples);
                shared.status().sample_rate
            }
            Feed::Demo(track) => {
                track.fill(&mut self.samples, (DEMO_RATE * dt) as usize);
                DEMO_RATE
            }
        };
        let quiet = self.samples.iter().flatten().all(|v| v.abs() < 0.001);
        self.quiet_for = if quiet { self.quiet_for + dt } else { 0.0 };
        (self.audio.force, self.audio.speed) = (self.settings.motion.force, self.settings.motion.speed);
        if self.panel.open && self.quiet_for > PREVIEW_AFTER {
            let (track, samples) = self.preview.get_or_insert_with(|| (DemoTrack::new(), vec![[0.0; 2]; HISTORY]));
            track.fill(samples, (DEMO_RATE * dt) as usize);
            self.audio.update(samples, DEMO_RATE, dt);
            return;
        }
        self.preview = None;
        self.audio.update(&self.samples, rate, dt);
        self.heard_anything |= self.audio.silent_for == 0.0;
    }

    /// Starts the graphics afresh after the driver restarted or was updated, which can take a while.
    fn recover(&mut self, events: &ActiveEventLoop) -> Result<(), String> {
        let now = Instant::now();
        if !self.is_lost() || now < self.recover_at {
            return Ok(());
        }
        if self.graphics.take().is_some() {
            self.losses = if now - self.graphics_since < STEADY_AFTER { self.losses + 1 } else { 1 };
            self.recover_tries = 0;
            log::warn!("the graphics device was lost");
            if self.losses > LOSSES_IN_A_ROW {
                return Err("Stipple has to close, because the graphics driver keeps failing while it draws. \
                            A newer graphics driver may help."
                    .into());
            }
            // Give the driver a moment to finish what it is doing.
            self.recover_at = now + RECOVER_EVERY;
            self.next_frame = self.recover_at;
            return Ok(());
        }
        // While a driver is replaced there is only drawing in software. Wait for the real thing
        // rather than being stuck with that.
        // Another way of drawing is no choice either: it may be one that crashes here.
        let rounds = if self.software { ROUNDS } else { &[false] };
        if self.recover_tries == TRIES_PER_WINDOW {
            self.replace_window(events)?;
        }
        match find_graphics(events, &self.window, &[self.backend], &[self.card], rounds) {
            Ok((graphics, config)) => {
                self.egui = start_interface(&self.window, &graphics.gpu);
                self.software = graphics.gpu.software;
                (self.graphics, self.config) = (Some(graphics), config);
                self.menu_open = false;
                self.bar.leave();
                (self.icon, self.small_icon) = (None, None);
                self.ui_visible = true;
                self.graphics_since = now;
                self.next_frame = now;
                log::info!("the graphics are back");
            }
            Err(_) => {
                self.recover_tries += 1;
                self.recover_at = now + if self.recover_tries < 60 { RECOVER_EVERY } else { RECOVER_EVERY_LATER };
                self.next_frame = self.recover_at;
            }
        }
        Ok(())
    }

    fn is_lost(&self) -> bool {
        self.graphics.as_ref().is_none_or(|g| g.gpu.is_lost())
    }

    /// The old window may stay taken by the lost device. A new one never is.
    fn replace_window(&mut self, events: &ActiveEventLoop) -> Result<(), String> {
        log::info!("the graphics can't come back in this window, so here is a new one");
        self.remember_window();
        let in_front = platform::in_front(&self.window);
        let window = make_window(events, &self.settings, self.window.has_focus())?;
        if self.settings.fullscreen {
            window.set_fullscreen(Some(Fullscreen::Borderless(self.window.current_monitor())));
        }
        window.set_maximized(self.window.is_maximized());
        window.set_visible(true);
        if self.minimized {
            window.set_minimized(true);
        }
        if let Some(other) = in_front {
            platform::put_behind(&window, other);
        }
        self.behind = in_front;
        self.window = window;
        self.cursor_shown = true;
        Ok(())
    }

    /// Returns true when the program should end.
    fn redraw(&mut self) -> bool {
        let now = Instant::now();
        if self.is_lost() {
            self.next_frame = self.recover_at;
            return false;
        }
        let dt = (now - self.last_frame).as_secs_f32().clamp(0.001, 0.1);
        self.last_frame = now;
        if now - self.last_used > PANEL_SHOWS_FOR {
            (self.panel.open, self.help.open, self.about_open) = (false, false, false);
            self.bar.leave();
            if self.menu_open {
                egui::Popup::close_all(self.egui.egui_ctx());
            }
        }
        self.listen(dt);

        let quiet = self.audio.silent_for > QUIET_AFTER && self.settings.fade_when_quiet;
        self.lit = approach(self.lit, if quiet { 0.0 } else { 1.0 }, dt, 0.12, 1.2);
        let awake = self.settings.keep_awake && self.audio.silent_for < 300.0;
        if awake != self.awake_requested {
            platform::keep_awake(awake);
            self.awake_requested = awake;
        }

        self.hear_about_updates(now);
        if self.may_restart(now) {
            log::info!("restarting as the new version");
            self.restart = Some(Restart::ByItself { focus: self.window.has_focus(), behind: platform::in_front(&self.window) });
            return true;
        }

        let pointer_active = now - self.last_pointer < CURSOR_HIDES_AFTER;
        let in_use = self.menu_open || self.bar.active || self.panels().contains(&true);
        if !pointer_active && !in_use {
            self.show_cursor(false);
        }
        let needs_ui = pointer_active || in_use || now < self.name_until || now < self.message_until || self.notice(now).is_some() || self.hint().is_some();
        let dark = self.lit < 0.004;
        if !self.settings.pause_when_covered || self.minimized {
            self.covered = false;
        } else if self.covered || now >= self.covered_until {
            self.covered_until = now + COVERED_CHECK;
            self.covered = platform::covered(&self.window);
        }
        self.schedule(now, self.covered || dark && !needs_ui);
        let asleep = dark && !needs_ui && self.lit == 0.0 && !self.ui_visible;
        if self.minimized || self.covered || asleep {
            // Covered rarely lasts, and what comes back then should be the picture as it was.
            if (self.minimized || asleep)
                && let Some(graphics) = &mut self.graphics
            {
                graphics.renderer.rest(&graphics.gpu);
            }
            return false;
        }
        if dark {
            // Draw one last, fully black frame before going to sleep, and one after a message leaves.
            self.lit = 0.0;
        }

        let shuffle = self.settings.shuffle_seconds as u64;
        if self.panel.open {
            // Not while someone is working on what this scene looks like.
            self.last_shuffle = now;
        } else if shuffle > 0 && !dark {
            let waited = (now - self.last_shuffle).as_secs();
            if waited > shuffle + 5 || (waited >= shuffle && self.audio.on_beat) {
                self.go_to_random();
            }
        }
        self.draw(dt, needs_ui)
    }

    fn hear_about_updates(&mut self, now: Instant) {
        let Some(updater) = &self.updater else { return };
        let news = updater.news();
        if news != self.news {
            self.news = news;
            self.news_since = now;
            // A restart that comes by itself needs no message.
            let restarts = self.settings.updates() == Updates::Full && matches!(news, Some(News::Installed(_)));
            self.news_is_new = !restarts;
        }
        // Whoever asked is looking, but otherwise a dark screen stays dark: the news can wait for the music.
        if let Some(answer) = updater.answer() {
            self.message = match (answer, news) {
                (Answer::Failed, _) => "Stipple could not look for a new version. Are you online?".into(),
                (Answer::Found, Some(news)) => news_text(news, self.settings.menu_bar),
                _ => format!("Stipple {} is the newest version.", update::CURRENT),
            };
            self.message_until = now + NEWS_SHOWS_FOR;
            self.news_is_new = false;
        } else if self.news_is_new && self.lit > 0.9 && !self.covered && !self.minimized {
            self.message = news.map(|news| news_text(news, self.settings.menu_bar)).unwrap_or_default();
            self.message_until = now + NEWS_SHOWS_FOR;
            self.news_is_new = false;
        }
    }

    /// Whether to restart as the new version without being asked.
    fn may_restart(&self, now: Instant) -> bool {
        self.settings.updates() == Updates::Full
            && matches!(self.news, Some(News::Installed(_)))
            && !self.menu_open
            && !self.bar.active
            && !self.panels().contains(&true)
            && is_quiet_moment(self.audio.silent_for, now - self.last_used, now - self.news_since)
            // From there the new window would come up in front of the user.
            && !self.minimized
            && !platform::put_away(&self.window)
    }

    fn quality(&self) -> Quality {
        if self.software { Quality::Saver } else { self.settings.quality }
    }

    fn schedule(&mut self, now: Instant, asleep: bool) {
        if asleep || self.minimized {
            self.next_frame = now + DARK_CHECK;
            return;
        }
        if now >= self.refresh_until {
            self.refresh_until = now + REFRESH_CHECK;
            self.refresh = self
                .window
                .current_monitor()
                .and_then(|m| m.refresh_rate_millihertz())
                .map_or(60.0, |mhz| mhz as f32 / 1000.0);
        }
        self.next_frame = match self.quality().fps_limit() {
            // Vsync already paces us; a timer on top would only cause stutter.
            None => now,
            Some(limit) if self.refresh < limit * 1.15 => now,
            Some(limit) => {
                let step = Duration::from_secs_f32(1.0 / limit);
                // Keep to a steady grid unless we have fallen behind.
                if self.next_frame + step > now { self.next_frame + step } else { now + step }
            }
        };
    }

    /// The message for the middle of the screen, if there is something to say.
    fn hint(&mut self) -> Option<String> {
        let Feed::Live(shared) = &self.feed else { return None };
        let status = shared.status();
        let now = Instant::now();
        if status.text != self.status {
            // After a restart that nobody asked for, the first one says what was so before it.
            let known = self.unasked && self.status.is_empty();
            self.status.clone_from(&status.text);
            if !known {
                self.hint_until = now + HINT_SHOWS_FOR;
            }
            self.heard_anything = false;
        }
        let looked_at = now < self.hint_until || now - self.last_pointer < CURSOR_HIDES_AFTER;
        if status.text.is_empty() || !looked_at || self.preview.is_some() {
            return None;
        }
        if status.listening && self.heard_anything {
            // Sound alone doesn't show that the microphone is missing, so say it, but only once.
            return (status.incomplete && now < self.hint_until).then_some(status.text);
        }
        let options = if self.settings.menu_bar { "pick something else under Listen" } else { "right-click for options" };
        Some(if status.listening { format!("{}\nPlay something, or {options}", status.text) } else { status.text })
    }

    fn just_answered(&self, now: Instant) -> bool {
        now + NOTICE_SHOWS_FOR < self.notice_until + NOTICE_PAUSE
    }

    fn notice(&self, now: Instant) -> Option<Notice> {
        if now >= self.notice_until && now - self.last_pointer >= CURSOR_HIDES_AFTER {
            None
        } else if !self.settings.knows_flashing {
            Some(Notice::Flashing)
        } else if self.updater.is_some()
            && self.settings.updates.is_none()
            && !self.just_answered(now)
        {
            Some(Notice::Updates)
        } else {
            None
        }
    }

    fn draw(&mut self, dt: f32, needs_ui: bool) -> bool {
        use wgpu::CurrentSurfaceTexture as Next;
        let lines = self.quality().lines();
        let top = self.bar_rows();
        let Some(graphics) = &mut self.graphics else { return false };
        let surface_texture = match graphics.surface.get_current_texture() {
            Next::Success(t) | Next::Suboptimal(t) => t,
            Next::Outdated => {
                graphics.surface.configure(&graphics.gpu.device, &self.config);
                return false;
            }
            // Validation errors end the program, except those that come from a lost device.
            Next::Lost | Next::Validation => {
                graphics.gpu.give_up();
                return false;
            }
            Next::Timeout | Next::Occluded => {
                self.next_frame = Instant::now() + DARK_CHECK;
                return false;
            }
        };
        let view = surface_texture.texture.create_view(&Default::default());
        let mut encoder = graphics.renderer.start(&graphics.gpu);
        let size = [self.config.width as f32, (self.config.height - top) as f32];
        let brightness = self.settings.brightness * self.lit;
        let (frame, strokes) = self.stage.frame(&self.audio, size, dt, brightness, &self.settings.motion, &self.settings.colors);
        graphics.renderer.draw(&graphics.gpu, &mut encoder, &view, top, &frame, strokes, &self.audio, lines);

        // Input still has to reach egui while nothing of it is on screen.
        let run_ui = needs_ui || self.ui_visible || self.bar_visible(Instant::now()) > 0 || !self.egui.egui_input().events.is_empty();
        let actions = if run_ui && !self.draw_still(&mut encoder, &view) { self.draw_ui(&mut encoder, &view) } else { Vec::new() };
        let Some(Graphics { gpu, renderer, .. }) = &mut self.graphics else { return false };
        renderer.submit(gpu, encoder);
        self.window.pre_present_notify();
        gpu.queue.present(surface_texture);
        if let Some((card, true)) = self.settings.card_on_trial {
            // It draws, so it stays.
            self.settings.card = card;
            self.settings.card_on_trial = None;
            self.settings.save();
        }
        // Again, because some systems only bring the window up by now.
        if let Some(other) = self.behind.take() {
            platform::put_behind(&self.window, other);
        }

        let mut quit = false;
        for action in actions {
            match action {
                Action::Go(scene) => self.go_to(scene),
                Action::Step(step) => self.go_to(self.stage.neighbour(step)),
                Action::Random => self.go_to_random(),
                Action::Fullscreen => self.toggle_fullscreen(),
                Action::Customize => self.panel.open = true,
                Action::Help(topic) => self.help = Help { open: true, topic },
                Action::About => self.about_open = true,
                Action::LookForUpdates => {
                    if let Some(updater) = &self.updater {
                        updater.look();
                        self.message = "Looking for a new version…".into();
                        self.message_until = Instant::now() + LOOKING_SHOWS_FOR;
                    }
                }
                Action::Restart => {
                    self.restart = Some(Restart::Asked);
                    quit = true;
                }
                Action::Drag => self.drag(),
                Action::Minimize => self.window.set_minimized(true),
                Action::Maximize => self.window.set_maximized(!self.window.is_maximized()),
                Action::WindowMenu(at) => self.window_menu(at),
                Action::Quit => quit = true,
            }
        }
        quit
    }

    /// Whether the menu bar and panels are all there is to draw. Everything else comes and goes by itself.
    fn is_still(&mut self) -> bool {
        let now = Instant::now();
        !self.menu_open
            && !self.bar.active
            && now >= self.name_until
            && now >= self.message_until
            && self.notice(now).is_none()
            && self.hint().is_none()
    }

    fn shows(&self) -> Shows {
        Shows { scene: self.stage.scene, preview: self.preview.is_some(), bar: self.bar_visible(Instant::now()), open: self.panels() }
    }

    /// Draws the interface again as it was, if nothing about it has changed. Returns whether it did.
    fn draw_still(&mut self, encoder: &mut wgpu::CommandEncoder, view: &wgpu::TextureView) -> bool {
        let now = Instant::now();
        let same = self.is_still() && self.egui.egui_input().events.is_empty();
        let shows = self.shows();
        let size = [self.config.width, self.config.height];
        let Some(Graphics { egui_renderer, still, .. }) = &mut self.graphics else { return false };
        match still {
            Some(s) if same && s.shows == shows && s.screen.size_in_pixels == size && s.until.is_none_or(|t| now < t) => {
                egui_renderer.render(&mut interface_pass(encoder, view), &s.jobs, &s.screen);
                true
            }
            _ => {
                *still = None;
                false
            }
        }
    }

    fn draw_ui(&mut self, encoder: &mut wgpu::CommandEncoder, view: &wgpu::TextureView) -> Vec<Action> {
        let still_now = self.is_still();
        // Taken before anything is drawn, so that what changes on the way is drawn the next time.
        let shows = self.shows();
        let input = self.egui.take_egui_input(&self.window);
        let context = self.egui.egui_ctx().clone();
        let before = self.settings.clone();
        let hint = self.hint();
        let name_left = self.name_until.saturating_duration_since(Instant::now()).as_secs_f32();
        let message_left = self.message_until.saturating_duration_since(Instant::now()).as_secs_f32();
        let news = self.news;
        let can_update = self.updater.is_some();
        let notice = self.notice(Instant::now()).filter(|_| !self.menu_open);
        let just_answered = self.just_answered(Instant::now());
        let can_drag = !self.settings.fullscreen && self.edge_under_pointer().is_none();
        let available = match &self.feed {
            Feed::Live(shared) if self.menu_open => Some(shared.available()),
            _ => None,
        };
        let mut actions = Vec::new();
        let mut drag = false;
        let mut menu_open = false;
        let bar_opacity = shows.bar as f32 / BAR_STEPS as f32;
        let bar_height = self.bar_height();
        let title = self.bar_is_title().then(|| menu::Title {
            icon: self.small_icon.get_or_insert_with(|| context.load_texture("small icon", help::icon_image(3), egui::TextureOptions::LINEAR)).id(),
            maximized: self.window.is_maximized(),
        });
        let drawn_with = self.graphics.as_ref().map(|g| g.gpu.description()).unwrap_or_default();
        let nothing = Available::default();
        let (bar, help, about_open, icon) = (&mut self.bar, &mut self.help, &mut self.about_open, &mut self.icon);
        let (settings, starts_with_system, scene) =
            (&mut self.settings, &mut self.starts_with_system, self.stage.scene);
        let (message, choice, panel, preview) = (&self.message, &mut self.choice, &mut self.panel, self.preview.is_some());
        let live = matches!(self.feed, Feed::Live(_));

        let mut output = context.run_ui(input, |ui| {
            let window = ui.max_rect();
            let whole = ui.interact(window, ui.scope_id().with("picture"), Sense::click_and_drag());
            if whole.double_clicked() && !just_answered {
                actions.push(Action::Fullscreen);
            }
            drag |= can_drag && whole.drag_started_by(egui::PointerButton::Primary);
            let mut menu = Menu {
                settings: &mut *settings,
                starts_with_system,
                available: live.then_some(available.as_ref().unwrap_or(&nothing)),
                scene,
                can_update,
                news,
                actions: std::mem::take(&mut actions),
                chosen: false,
            };
            menu_open = whole.context_menu(|ui| menu.right_click(ui)).is_some();
            let (above, mut area) = window.split_top_bottom_at_y(window.top() + bar_height);
            if bar_opacity > 0.0 {
                menu_open |= bar.show(ui, above, bar_opacity, title, &mut menu);
            }
            actions = menu.actions;
            if !settings.menu_bar && bar_opacity == 0.0 {
                area = window;
            }
            // From here on everything stays clear of the bar.
            let ui = &mut ui.new_child(egui::UiBuilder::new().max_rect(area));

            if panel.open {
                panel.show(ui, settings, scene == Scene::Equalizer, preview);
            }
            if help.open {
                help.show(ui);
            }
            if *about_open {
                help::about(ui, about_open, icon, &drawn_with);
            } else {
                *icon = None;
            }
            match notice {
                Some(Notice::Flashing) => flashing(ui, &mut settings.knows_flashing),
                Some(Notice::Updates) => question(ui, choice, &mut settings.updates),
                None => {}
            }

            let painter = ui.painter();
            if message_left > 0.0 {
                let alpha = (message_left * 2.0).min(1.0);
                let at = area.left_top() + egui::vec2(20.0, 18.0);
                let font = FontId::proportional(16.0);
                painter.text(at + egui::vec2(1.0, 1.5), Align2::LEFT_TOP, message, font.clone(), Color32::BLACK.gamma_multiply(alpha));
                painter.text(at, Align2::LEFT_TOP, message, font, Color32::WHITE.gamma_multiply(alpha));
            }
            if let Some(hint) = &hint {
                let gray = Color32::from_gray(150);
                let mut text = egui::text::LayoutJob::simple(hint.clone(), FontId::proportional(18.0), gray, area.width() * 0.9);
                text.halign = egui::Align::Center;
                let text = painter.layout_job(text);
                painter.galley(area.center() - egui::vec2(0.0, text.size().y * 0.5), text, gray);
            }
            if name_left > 0.0 {
                let alpha = (name_left * 2.0).min(1.0);
                let at = area.left_bottom() + egui::vec2(20.0, -18.0);
                let font = FontId::proportional(22.0);
                painter.text(at + egui::vec2(1.0, 1.5), Align2::LEFT_BOTTOM, scene.name(), font.clone(), Color32::BLACK.gamma_multiply(alpha));
                painter.text(at, Align2::LEFT_BOTTOM, scene.name(), font, Color32::WHITE.gamma_multiply(alpha));
            }
        });
        self.menu_open = menu_open;
        if let Feed::Live(shared) = &self.feed {
            shared.keep_listing(menu_open);
        }
        if self.settings != before {
            self.apply(&before);
            self.unsaved = true;
            // Another card means starting everything that draws afresh, which a restart does best.
            if self.settings.card_on_trial != before.card_on_trial && self.settings.card_on_trial.is_some() {
                actions.push(Action::Restart);
            }
        }
        // A slider changes something every frame, which is too often to write a file.
        if self.unsaved && !context.input(|i| i.pointer.any_down()) {
            self.settings.save();
            self.unsaved = false;
        }
        if drag {
            self.drag();
        }

        // Only egui may set the pointer's icon: it remembers the last one and skips setting it again.
        if let Some(edge) = self.edge_under_pointer() {
            output.platform_output.cursor_icon = resize_icon(edge);
        }
        self.egui.handle_platform_output(&self.window, output.platform_output);
        let again = output.viewport_output.get(&ViewportId::ROOT).map_or(Duration::ZERO, |v| v.repaint_delay);
        let jobs = context.tessellate(output.shapes, output.pixels_per_point);
        self.ui_visible = !jobs.is_empty();
        let screen = egui_wgpu::ScreenDescriptor {
            size_in_pixels: [self.config.width, self.config.height],
            pixels_per_point: output.pixels_per_point,
        };
        let mut textures = output.textures_delta;
        let Some(Graphics { gpu, egui_renderer, still, .. }) = &mut self.graphics else { return actions };
        for (id, deltas) in &textures.set {
            for delta in deltas {
                egui_renderer.update_texture(&gpu.device, &gpu.queue, *id, delta);
            }
        }
        egui_renderer.update_buffers(&gpu.device, &gpu.queue, encoder, &jobs, &screen);
        egui_renderer.render(&mut interface_pass(encoder, view), &jobs, &screen);
        for id in &textures.free {
            egui_renderer.free_texture(id);
        }
        textures.clear();
        *still = (still_now && !menu_open).then(|| Still { jobs, screen, shows, until: Instant::now().checked_add(again) });
        actions
    }

    /// Carries out settings changed in the menu.
    fn apply(&mut self, before: &Settings) {
        if self.settings.source != before.source
            && let Feed::Live(shared) = &self.feed
        {
            shared.listen_to(self.settings.source.clone());
        }
        if self.settings.always_on_top != before.always_on_top {
            self.window.set_window_level(level(self.settings.always_on_top));
        }
        if (self.settings.title_bar, self.settings.menu_bar) != (before.title_bar, before.menu_bar) {
            self.window.set_decorations(decorated(&self.settings));
            frame_like_others(&self.window, &self.settings);
        }
        if before.menu_bar && !self.settings.menu_bar {
            self.message = "To get to the menus, press Alt or right-click the picture.".into();
            self.message_until = Instant::now() + NEWS_SHOWS_FOR;
        } else if !before.menu_bar && self.settings.menu_bar {
            self.message_until = Instant::now();
        }
        if self.settings.updates != before.updates
            && let Some(updater) = &self.updater
        {
            updater.turn(self.settings.updates());
            if self.settings.updates() == Updates::Never {
                self.message_until = Instant::now();
            }
        }
        if self.settings.knows_flashing != before.knows_flashing {
            self.notice_until = Instant::now() + NOTICE_SHOWS_FOR;
        }
        if self.settings.favorites != before.favorites {
            let scene = self.stage.scene;
            let (is, was) = (self.settings.favorites.contains(&scene), before.favorites.contains(&scene));
            // The stars in the menu speak for themselves, and are about other scenes too.
            if is != was {
                self.message = format!("{} {} your favorites.", scene.name(), if is { "is now one of" } else { "is no longer one of" });
                self.message_until = Instant::now() + FAVORITE_SHOWS_FOR;
            }
        }
        if self.settings.shuffle_seconds != before.shuffle_seconds {
            self.last_shuffle = Instant::now();
        }
    }
}

fn interface_pass(encoder: &mut wgpu::CommandEncoder, view: &wgpu::TextureView) -> wgpu::RenderPass<'static> {
    encoder
        .begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("menu"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store },
            })],
            ..Default::default()
        })
        .forget_lifetime()
}

/// A panel at the top of the picture.
fn panel(ui: &mut egui::Ui, title: &str, text: &str, buttons: impl FnOnce(&mut egui::Ui)) {
    let room = ui.max_rect().width() - 40.0;
    let below_bar = ui.max_rect().top() - ui.ctx().content_rect().top();
    egui::Area::new(egui::Id::unique("notice")).anchor(Align2::CENTER_TOP, egui::vec2(0.0, below_bar + 16.0)).show(ui.ctx(), |ui| {
        egui::Frame::popup(ui.style()).show(ui, |ui| {
            ui.set_max_width(room.clamp(120.0, 340.0));
            ui.strong(title);
            ui.label(text);
            buttons(ui);
        });
    });
}

/// Warns once about the scenes that flash.
fn flashing(ui: &mut egui::Ui, known: &mut bool) {
    let text = "Tunnel, Whirlpool, Waveform and other scenes can flash quickly with the music. \
                That can trigger seizures in people with photosensitive epilepsy.";
    panel(ui, "Some scenes flash", text, |ui| *known |= ui.button("OK").clicked());
}

/// Asks once how new versions should get here. What applies without an answer is selected.
fn question(ui: &mut egui::Ui, choice: &mut Updates, answer: &mut Option<Updates>) {
    let text = "Stipple gets new versions from GitHub and goes online for nothing else. You can change this under Help > Updates.";
    panel(ui, "How should Stipple update?", text, |ui| {
        for (updates, label) in Updates::ALL {
            ui.radio_value(choice, updates, label);
        }
        if ui.button("OK").clicked() {
            *answer = Some(*choice);
        }
    });
}

/// Whether hardly anyone would notice a restart now. All of these are how long something is ago or
/// has lasted: the silence, the last use of Stipple, and the arrival of the new version.
fn is_quiet_moment(silent_for: f32, used: Duration, ready: Duration) -> bool {
    used >= QUIET_MOMENT && (silent_for >= QUIET_MOMENT.as_secs_f32() || ready >= QUIET_ENOUGH_AFTER)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restarts_wait_for_a_quiet_moment() {
        let (second, minute, day) = (Duration::from_secs(1), QUIET_MOMENT, QUIET_ENOUGH_AFTER);
        assert!(is_quiet_moment(60.0, minute, second));
        assert!(!is_quiet_moment(59.0, minute, second));
        assert!(!is_quiet_moment(60.0, second, second));
        // It never gets quiet.
        assert!(!is_quiet_moment(0.0, minute, day - second));
        assert!(is_quiet_moment(0.0, minute, day));
        assert!(!is_quiet_moment(0.0, second, day));
    }
}
