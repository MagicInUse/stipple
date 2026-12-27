#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod analysis;
mod app;
mod apps;
mod audio;
mod customize;
#[cfg(not(target_os = "linux"))]
mod devices;
mod gpu;
mod help;
#[cfg(target_os = "linux")]
mod linux;
mod menu;
mod mix;
mod offline;
mod platform;
#[cfg(target_os = "linux")]
mod pulse;
mod scenes;
mod settings;
mod style;
mod update;

use std::io::Write;
use std::sync::Mutex;

use app::Restart;

/// Tells the new version that nobody asked for the restart. What follows is the window to stay
/// behind, or that this one had the keyboard.
const BY_ITSELF: &str = "--restarted-by-itself=";
const FOCUS: &str = "focus";

/// Writes to stipple.log in the config folder. The log of the run before stays next to it, because
/// after a crash people start Stipple again before they look for the log.
struct Log(Mutex<Option<std::fs::File>>);

impl log::Log for Log {
    fn enabled(&self, m: &log::Metadata) -> bool {
        m.level() <= if m.target().starts_with("stipple") { log::Level::Info } else { log::Level::Warn }
    }

    fn log(&self, record: &log::Record) {
        if self.enabled(record.metadata()) {
            let line = format!("{:5} {}: {}", record.level(), record.target(), record.args());
            if cfg!(debug_assertions) {
                eprintln!("{line}");
            }
            if let Ok(mut file) = self.0.lock()
                && let Some(file) = file.as_mut()
            {
                let _ = writeln!(file, "{line}");
            }
        }
    }

    fn flush(&self) {}
}

fn main() {
    #[cfg(windows)]
    platform::only_system_libraries();
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().is_some_and(|a| a == "--render") {
        if let Err(e) = offline::run(&args[1..]) {
            eprintln!("{e}");
            std::process::exit(1);
        }
        return;
    }
    // The updater asks a new version this before it puts it in place.
    if args.first().is_some_and(|a| a == "--version") {
        println!("{}", update::CURRENT);
        return;
    }
    update::program();

    let file = settings::folder().and_then(|f| {
        std::fs::create_dir_all(&f).ok()?;
        let _ = std::fs::rename(f.join("stipple.log"), f.join("stipple.previous.log"));
        std::fs::File::create(f.join("stipple.log")).ok()
    });
    let _ = log::set_boxed_logger(Box::new(Log(Mutex::new(file))));
    log::set_max_level(log::LevelFilter::Info);
    log::info!("Stipple {}", update::CURRENT);
    std::panic::set_hook(Box::new(|info| {
        log::error!("{info}");
        platform::show_error(&format!("Stipple ran into a problem and has to close.\n\n{info}"));
    }));

    if let Err(e) = platform::follow_move() {
        log::warn!("could not correct starting at login: {e}");
    }

    let mut began = None;
    args.retain(|arg| {
        let place = arg.strip_prefix(BY_ITSELF);
        if let Some(place) = place {
            began = Some(Restart::ByItself { focus: place == FOCUS, behind: place.parse().ok() });
        }
        place.is_none()
    });
    match app::run(args.iter().any(|a| a == "--demo"), began) {
        Ok(None) => {}
        Ok(Some(restart)) => {
            if let Restart::ByItself { focus, behind } = restart {
                let place = if focus { FOCUS.into() } else { behind.map_or_else(String::new, |window| window.to_string()) };
                args.push(format!("{BY_ITSELF}{place}"));
            }
            if let Err(e) = update::restart(&args) {
                log::error!("could not start again: {e}");
                platform::show_error(&format!("Stipple could not start again by itself. Please open it once more.\n\n{e}"));
            }
        }
        Err(problem) => {
            log::error!("{problem}");
            platform::show_error(&problem);
            std::process::exit(1);
        }
    }
}
