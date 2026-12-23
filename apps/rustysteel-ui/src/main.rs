//! The window. It holds no state: everything is asked from the main process, and closing it ends this process.
#![windows_subsystem = "windows"]
use rustysteel_common::{
    data_dir, instance,
    ipc::{connect, pipe_name, Conn, Request, Response, Role},
    log, logging,
    single::Single,
};
use std::{sync::Mutex, time::Duration};
use windows::{
    core::w,
    Win32::UI::WindowsAndMessaging::{FindWindowW, SetForegroundWindow, ShowWindow, SW_RESTORE},
};

struct Link(Mutex<Option<Conn>>);

/// Sends one request to the main process. A lost connection is opened again on the next call.
#[tauri::command(async)]
fn ask(link: tauri::State<Link>, request: Request) -> Result<Response, String> {
    let mut slot = link.0.lock().unwrap_or_else(|e| e.into_inner());
    let run = |slot: &mut Option<Conn>| -> std::io::Result<Response> {
        if slot.is_none() {
            let mut c = connect(&pipe_name(), Duration::from_millis(500))?;
            c.ask(&Request::Hello {
                role: Role::Ui,
                pid: std::process::id(),
            })?;
            *slot = Some(c);
        }
        slot.as_mut().expect("set above").ask(&request)
    };
    run(&mut slot).map_err(|e| {
        *slot = None;
        e.to_string()
    })
}

fn main() {
    let _ = logging::init(&data_dir(), "ui");
    let guard = Single::acquire(&format!("RustySteelGG-ui{}", instance()));
    if let Ok(None) = guard {
        // SAFETY: plain window calls, a stale handle only makes them fail.
        unsafe {
            if let Ok(h) = FindWindowW(None, w!("RustySteel GG")) {
                let _ = ShowWindow(h, SW_RESTORE);
                let _ = SetForegroundWindow(h);
            }
        }
        return;
    }
    let r = tauri::Builder::default()
        .manage(Link(Mutex::new(None)))
        .invoke_handler(tauri::generate_handler![ask])
        .run(tauri::generate_context!());
    if let Err(e) = r {
        log!("window: {e}");
    }
}
