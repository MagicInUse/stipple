#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod analysis;
mod app;
mod apps;
mod audio;
#[cfg(not(target_os = "linux"))]
mod devices;
mod gpu;
#[cfg(target_os = "linux")]
mod linux;
mod offline;
mod platform;
#[cfg(target_os = "linux")]
mod pulse;
mod scenes;
mod settings;

use std::io::Write;
use std::sync::Mutex;

/// Writes to stipple.log in the config folder, started afresh on every run.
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
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().is_some_and(|a| a == "--render") {
        if let Err(e) = offline::run(&args[1..]) {
            eprintln!("{e}");
            std::process::exit(1);
        }
        return;
    }

    let file = settings::folder().and_then(|f| {
        std::fs::create_dir_all(&f).ok()?;
        std::fs::File::create(f.join("stipple.log")).ok()
    });
    let _ = log::set_boxed_logger(Box::new(Log(Mutex::new(file))));
    log::set_max_level(log::LevelFilter::Info);
    log::info!("Stipple {}", env!("CARGO_PKG_VERSION"));
    std::panic::set_hook(Box::new(|info| {
        log::error!("{info}");
        platform::show_error(&format!("Stipple ran into a problem and has to close.\n\n{info}"));
    }));

    if let Err(problem) = app::run(args.iter().any(|a| a == "--demo")) {
        log::error!("{problem}");
        platform::show_error(&format!("Stipple could not start.\n\n{problem}"));
        std::process::exit(1);
    }
}
