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
    if std::env::args().any(|a| a == "--quit") {
        return;
    }
    let _ = logging::init(&dir, "main");
    log!("starting {}", env!("CARGO_PKG_VERSION"));
    let (config, warning) = Config::load(&dir);
    if let Some(w) = warning {
        log!("{w}");
    }
    let server = match Server::bind(&pipe_name()) {
        Ok(s) => s,
        Err(e) => return log!("cannot open the pipe: {e}"),
    };
    if let Err(e) = autostart::apply(config.general.start_with_windows) {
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
