//! Main process: tray icon, settings, and the owner of the capture and UI processes.
#![windows_subsystem = "windows"]
mod app;
mod autostart;
mod channels;
mod children;
mod chime;
mod gg;
mod keys;
mod moments;
mod overlay;
mod programs;
mod routes;
mod screen_record;
mod sound;
mod switcher;
mod tray;
mod update;
mod web;

use autostart::Duty;
use rustysteel_audio::{device::Com, takeover};
use rustysteel_common::{
    config::Config,
    data_dir, instance,
    ipc::{connect, pipe_name, Request, Response, Server},
    log, logging, named, patiently,
    single::Single,
};
use std::{
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};
use windows::{
    core::{w, HSTRING},
    Win32::{
        Foundation::E_ACCESSDENIED,
        UI::WindowsAndMessaging::{MessageBoxW, MB_ICONINFORMATION, MB_OK, MB_SETFOREGROUND},
    },
};

/// Longest wait for one that is about to end. It may still have a long clip to write, see `app::time_to_stop`.
const PATIENCE: Duration = Duration::from_secs(80);

/// Asks the program that has the name to open its window. A repair has the name too but does not answer, and one that is closing
/// says no, so then this waits until it is gone, and takes over.
fn wait_for_turn(name: &str, pipe: &str, longest: Duration) -> Option<Single> {
    let start = Instant::now();
    while start.elapsed() < longest {
        if let Ok(mut c) = connect(pipe, Duration::from_millis(200)) {
            if let Ok(Response::Ok) = c.ask(&Request::OpenUi) {
                return None;
            }
        }
        if let Ok(Some(turn)) = Single::acquire(name) {
            return Some(turn);
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    None
}

/// Gives back the channels that a run before this one has left behind. Right after signing in, the sound of Windows may not be
/// ready yet, so this is tried `times`. In between a `polite` repair lets others go first. False when one of them came, who sees
/// to it then.
fn repair_channels(dir: &Path, name: &str, mut turn: Option<Single>, times: u32, polite: bool) -> bool {
    for n in 0..times {
        if !takeover::taken(dir) {
            break;
        }
        if n > 0 {
            if polite {
                drop(turn.take());
            }
            std::thread::sleep(Duration::from_secs(1));
            if polite {
                turn = Single::acquire(name).ok().flatten();
                if turn.is_none() {
                    return false;
                }
            }
        }
        match Com::new() {
            Ok(_com) => sound::give_back(dir),
            Err(e) => log!("cannot give the channels back: {e}"),
        }
    }
    true
}

/// Uninstall must retain the executable and recovery entry when a known journal remains, or we cannot check it.
fn uninstall_clean(mut pending: impl FnMut() -> std::io::Result<bool>, repair: impl FnOnce()) -> std::io::Result<()> {
    if pending()? {
        repair();
        if pending()? {
            return Err(std::io::Error::other("audio recovery is still pending"));
        }
    }
    Ok(())
}

/// Says why nothing happens: a program with more rights than this one neither answers it nor lets it look.
fn tell_of_the_other() {
    // SAFETY: the HSTRING text and static title stay alive for the MessageBoxW call.
    unsafe {
        let text = HSTRING::from(rustysteel_common::locale::text(
            rustysteel_common::locale::system_language(),
            "native.error.admin_running",
            "RustySteel is already running as administrator. Quit it from its icon next to the clock, then start it again.",
            &[],
        ));
        MessageBoxW(None, &text, w!("RustySteel"), MB_OK | MB_ICONINFORMATION | MB_SETFOREGROUND);
    }
}

fn main() {
    let dir = data_dir();
    // Started by ourselves with the rights of an administrator, next to the app that waits for it.
    if let Some(what) = std::env::args().skip_while(|a| a != channels::DRIVER).nth(1) {
        let _ = logging::init(&dir, "driver");
        std::process::exit(channels::run(&what, std::env::args_os().next_back().map(Into::into).unwrap_or(dir)));
    }
    let (name, has) = (format!("RustySteelGG{}", instance()), |what: &str| std::env::args().any(|a| a == what));
    let guards = std::env::args().skip_while(|a| a != autostart::GUARD).nth(1).and_then(|p| p.parse().ok());
    if let Some(pid) = guards {
        match autostart::guard(pid, &name, &dir) {
            Duty::Nothing => return,
            Duty::Restart if autostart::start_again().is_ok() => return,
            // So at least there is sound
            Duty::Repair | Duty::Restart => {}
        }
    }
    let (quit, repair) = (has("--quit"), has(autostart::REPAIR) || guards.is_some());
    let mut guard = Single::acquire(&name);
    if has("--quit-clean") {
        // Called only after the uninstall has asked the app to quit. The mutex is proof that nobody plays the channels now.
        // Unlike --quit, a busy or inaccessible mutex is not success. Keep it held until the final journal check.
        let Ok(Some(_turn)) = guard else {
            std::process::exit(1);
        };
        let _ = logging::init(&dir, "main");
        let result = uninstall_clean(
            || takeover::recovery_pending(&dir),
            || {
                repair_channels(&dir, &name, None, 5, false);
            },
        );
        if let Err(e) = result {
            // On failure, keep the usual sign-in repair available. A clean uninstall removes it itself.
            autostart::Rescue::default().write(true, false);
            log!("cannot finish audio recovery before uninstalling: {e}");
            std::process::exit(1);
        }
        return;
    }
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
        if guards.is_some() {
            log!("the app has ended without giving the channels back");
        }
        // Nobody to quit. After a crash Sonar's effect may still be off, and an uninstall is the last chance to put it back.
        // An installer waits for `--quit`, so that one is quick.
        if !repair_channels(&dir, &name, guard.ok().flatten(), if quit { 5 } else { 60 }, !quit) {
            return;
        }
        // Windows takes its own entry out before it starts a repair. When that did not help, it has to try again next time.
        let left = takeover::taken(&dir);
        if quit || guards.is_some() || left {
            autostart::Rescue::default().write(left, false);
        }
        return;
    }
    if guard.as_ref().is_err_and(|e| e.code() == E_ACCESSDENIED) {
        log!("one that runs as administrator is there already");
        return tell_of_the_other();
    }
    log!("starting {}", env!("CARGO_PKG_VERSION"));
    autostart::after_a_crash();
    let (config, warning) = Config::load(&dir);
    let known = warning.is_none();
    if let Some(w) = &warning {
        log!("{w}");
    }
    // The pipe of one that has just quit is gone a moment after its name.
    let server = match patiently(|| Server::bind(&pipe_name())) {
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
    if let Err(e) = rustysteel_audio::presets::start(&dir.join("presets")) {
        log!("no presets to start with: {e}");
    }
    let updated = update::done(&dir, env!("CARGO_PKG_VERSION"));
    // Windows makes a new headset the default by itself. Only who has put the notice about it away wants it to stay that way.
    if known && !config.general.own_default {
        takeover::forget_own(&dir);
    }
    let app = Arc::new(app::App::new(dir, config, warning.and_then(|w| w.lines().next().map(String::from))));
    app.take_exclusions();
    app.serve(server);
    app.apply_sound();
    app.clone().follow_games();
    app.clone().follow_direct();
    app.clone().bring_moments();
    app.clone().follow_updates();
    if let Some(window) = updated {
        app.tell_updated(window);
    }
    // The installer and Start menu ask for the window. Sign-in and silent updates still start in the tray.
    if has("--open") && updated != Some(true) {
        if let Err(e) = app.open_ui() {
            log!("cannot open the window: {e}");
            // SAFETY: the HSTRING text and static title stay alive for the MessageBoxW call.
            unsafe {
                MessageBoxW(
                    None,
                    &HSTRING::from(rustysteel_common::locale::message(
                        &app.config().general,
                        "native.error.window",
                        "RustySteel started, but its window could not be opened. Try Open RustySteel from the icon next to the clock.",
                        &[],
                    )),
                    w!("RustySteel"),
                    MB_OK | MB_ICONINFORMATION | MB_SETFOREGROUND,
                );
            }
        }
    }
    app.clone().recover_screen_recordings();
    let watcher = app.clone().supervise_capture();
    if let Err(e) = tray::run(&app) {
        log!("tray: {e}");
    }
    app.stop();
    app.stop_sound();
    app.save_volume(true);
    let _ = watcher.join();
    log!("stopped");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uninstall_needs_no_repair_when_clean() {
        assert!(uninstall_clean(|| Ok(false), || panic!("no recovery needed")).is_ok());
    }

    #[test]
    fn uninstall_checks_that_repair_really_finished() {
        let pending = std::cell::Cell::new(true);
        assert!(uninstall_clean(|| Ok(pending.get()), || pending.set(false)).is_ok());
        pending.set(true);
        assert!(uninstall_clean(|| Ok(pending.get()), || {}).is_err());
    }

    #[test]
    fn uninstall_refuses_an_unreadable_recovery_state() {
        let unknown = || std::io::Error::from(std::io::ErrorKind::PermissionDenied);
        let result = uninstall_clean(|| Err(unknown()), || panic!("the state could not be checked"));
        assert_eq!(result.unwrap_err().kind(), std::io::ErrorKind::PermissionDenied);
        let checked = std::cell::Cell::new(false);
        let result = uninstall_clean(|| if checked.replace(true) { Err(unknown()) } else { Ok(true) }, || {});
        assert_eq!(result.unwrap_err().kind(), std::io::ErrorKind::PermissionDenied);
    }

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
            c.send(&Response::Ok).unwrap();
            asked
        });
        assert!(wait_for_turn(&name, &pipe, Duration::from_secs(10)).is_none());
        assert_eq!(app.join().unwrap(), Some(Request::OpenUi));
    }

    #[test]
    fn a_start_outlasts_one_that_is_closing() {
        let name = format!("rustysteel-closing-{}", std::process::id());
        let pipe = format!(r"\\.\pipe\{name}");
        let other = Single::acquire(&name).unwrap().unwrap();
        let mut server = Server::bind(&pipe).unwrap();
        let start = std::thread::spawn(move || wait_for_turn(&name, &pipe, Duration::from_secs(10)).is_some());
        let mut c = server.accept().unwrap();
        assert_eq!(c.receive::<Request>().unwrap(), Some(Request::OpenUi));
        let message = "closing".into();
        c.send(&Response::Error { message }).unwrap();
        drop((c, server, other));
        assert!(start.join().unwrap());
    }
}
