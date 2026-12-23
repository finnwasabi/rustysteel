//! Main process: tray icon, settings, and the owner of the capture and UI processes.
#![windows_subsystem = "windows"]
mod app;
mod autostart;
mod children;
mod chime;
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
    log, logging,
    single::Single,
};
use std::{sync::Arc, time::Duration};

fn main() {
    let dir = data_dir();
    let guard = Single::acquire(&format!("RustySteelGG{}", instance()));
    if let Ok(None) = guard {
        // Already running. `--quit` is for the installer, anything else opens the window.
        let req = if std::env::args().any(|a| a == "--quit") {
            Request::Quit
        } else {
            Request::OpenUi
        };
        let _ = connect(&pipe_name(), Duration::from_secs(2)).and_then(|mut c| c.ask(&req));
        return;
    }
    let _ = logging::init(&dir, "main");
    if std::env::args().any(|a| a == "--quit") {
        // Nobody to quit. After a crash Sonar's effect may still be off, and an uninstall is the last chance to put it back.
        if takeover::taken(&dir) {
            match Com::new().map_err(std::io::Error::from).and_then(|_com| takeover::give_back(&dir)) {
                Ok(n) => log!("gave {n} channels back to Sonar"),
                Err(e) => log!("cannot give the channels back: {e}"),
            }
        }
        return;
    }
    log!("starting {}", env!("CARGO_PKG_VERSION"));
    let (config, warning) = Config::load(&dir);
    let known = warning.is_none();
    if let Some(w) = warning {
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
    let app = Arc::new(app::App::new(dir, config));
    app.serve(server);
    app.apply_sound();
    app.clone().follow_games();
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
