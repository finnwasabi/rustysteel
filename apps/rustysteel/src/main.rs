//! Main process: tray icon, settings, and the owner of the capture and UI processes.
#![windows_subsystem = "windows"]
mod app;
mod autostart;
mod channels;
mod children;
mod chime;
mod keys;
mod moments;
mod overlay;
mod programs;
mod routes;
mod sound;
mod switcher;
mod tray;

use rustysteel_audio::{device::Com, takeover};
use rustysteel_common::{
    config::Config,
    data_dir, instance,
    ipc::{connect, pipe_name, Request, Server},
    log, logging, named,
    single::Single,
};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

/// Longest wait for a repair that is under way
const PATIENCE: Duration = Duration::from_secs(15);

/// Asks the program that has the name to open its window. A repair has the name too but does not answer, so then this waits
/// until it is done, and takes over.
fn wait_for_turn(name: &str, pipe: &str, longest: Duration) -> Option<Single> {
    let start = Instant::now();
    while start.elapsed() < longest {
        if let Ok(mut c) = connect(pipe, Duration::from_millis(200)) {
            let _ = c.ask(&Request::OpenUi);
            return None;
        }
        if let Ok(Some(turn)) = Single::acquire(name) {
            return Some(turn);
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    None
}

fn main() {
    let dir = data_dir();
    // Started by ourselves with the rights of an administrator, next to the app that waits for it.
    if let Some(what) = std::env::args().skip_while(|a| a != channels::DRIVER).nth(1) {
        let _ = logging::init(&dir, "driver");
        std::process::exit(channels::run(&what, std::env::args_os().next_back().map(Into::into).unwrap_or(dir)));
    }
    let (name, has) = (format!("RustySteelGG{}", instance()), |what: &str| std::env::args().any(|a| a == what));
    let (quit, repair) = (has("--quit"), has(autostart::REPAIR));
    let mut guard = Single::acquire(&name);
    if let Ok(None) = guard {
        if repair {
            return; // whoever runs plays the channels
        }
        if quit {
            // For the installer
            let _ = connect(&pipe_name(), Duration::from_secs(2)).and_then(|mut c| c.ask(&Request::Quit));
            return;
        }
        // Already running, so this opens the window.
        guard = match wait_for_turn(&name, &pipe_name(), PATIENCE) {
            Some(g) => Ok(Some(g)),
            None => return,
        };
    }
    let _ = logging::init(&dir, "main");
    if quit || repair {
        if guard.is_err() {
            return; // one that runs as administrator
        }
        // Nobody to quit. After a crash Sonar's effect may still be off, and an uninstall is the last chance to put it back.
        // Right after signing in, the sound of Windows may not be ready yet.
        for _ in 0..5 {
            if !takeover::taken(&dir) {
                break;
            }
            match Com::new() {
                Ok(_com) => sound::give_back(&dir),
                Err(e) => log!("cannot give the channels back: {e}"),
            }
            if takeover::taken(&dir) {
                std::thread::sleep(Duration::from_secs(1));
            }
        }
        // Windows takes its own entry out before it starts a repair, and wants nobody to write there meanwhile.
        if quit {
            autostart::Rescue::default().keep(takeover::taken(&dir), false);
        }
        return;
    }
    log!("starting {}", env!("CARGO_PKG_VERSION"));
    autostart::after_a_crash();
    let (config, warning) = Config::load(&dir);
    let known = warning.is_none();
    if let Some(w) = &warning {
        log!("{w}");
    }
    let server = match Server::bind(&pipe_name()) {
        Ok(s) => s,
        Err(e) => return log!("cannot open the pipe: {e}"),
    };
    // Without the settings nobody knows what the user wants.
    if let Err(e) = if known {
        autostart::apply(config.general.start_with_windows)
    } else {
        Ok(())
    } {
        log!("autostart: {e}");
    }
    let copy = dir.clone();
    named("driver copy", move || match rustysteel_audio::driver::keep(&copy) {
        Ok(true) => log!("kept a copy of the driver of the channels"),
        Ok(false) => {}
        Err(e) => log!("no copy of the driver: {e}"),
    });
    let app = Arc::new(app::App::new(dir, config, warning.and_then(|w| w.lines().next().map(String::from))));
    app.take_exclusions();
    app.serve(server);
    app.apply_sound();
    app.clone().follow_games();
    app.clone().bring_moments();
    let watcher = app.clone().supervise_capture();
    if let Err(e) = tray::run(&app) {
        log!("tray: {e}");
    }
    app.stop();
    app.stop_sound();
    app.save_volume();
    let _ = watcher.join();
    log!("stopped");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_start_waits_for_a_repair_but_not_for_a_running_app() {
        let name = format!("rustysteel-turn-{}", std::process::id());
        let pipe = format!(r"\\.\pipe\{name}");
        let other = Single::acquire(&name).unwrap().unwrap();
        assert!(wait_for_turn(&name, &pipe, Duration::from_millis(300)).is_none(), "not for ever");
        let (n, p) = (name.clone(), pipe.clone());
        let start = std::thread::spawn(move || wait_for_turn(&n, &p, Duration::from_secs(10)).is_some());
        std::thread::sleep(Duration::from_millis(500));
        assert!(!start.is_finished());
        drop(other); // the repair is done
        assert!(start.join().unwrap());

        let mut server = Server::bind(&pipe).unwrap();
        let app = std::thread::spawn(move || {
            let mut c = server.accept().unwrap();
            let asked = c.receive::<Request>().unwrap();
            c.send(&rustysteel_common::ipc::Response::Ok).unwrap();
            asked
        });
        assert!(wait_for_turn(&name, &pipe, Duration::from_secs(10)).is_none());
        assert_eq!(app.join().unwrap(), Some(Request::OpenUi));
    }
}
