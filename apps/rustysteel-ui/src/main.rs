//! The window. It holds no state: everything is asked from the main process, and closing it ends this process.
#![windows_subsystem = "windows"]
mod library;

use library::{Details, Library, Listing};
use rustysteel_common::{
    data_dir, instance,
    ipc::{connect, pipe_name, Conn, Request, Response, Role},
    log, logging,
    single::Single,
};
use std::{sync::Mutex, time::Duration};
use tauri::{Manager, State, WebviewWindow};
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

fn text<T>(r: std::io::Result<T>) -> Result<T, String> {
    r.map_err(|e| e.to_string())
}

#[tauri::command(async)]
fn clips(app: tauri::AppHandle, library: State<Library>, link: State<Link>) -> Result<Listing, String> {
    let videos = app.path().video_dir().map_err(|e| e.to_string())?;
    match ask(link, Request::GetConfig)? {
        Response::Config { config } => Ok(library.list(&videos, &config.capture)),
        other => Err(format!("unexpected answer: {other:?}")),
    }
}

#[tauri::command(async)]
fn clip_details(library: State<Library>, id: &str) -> Result<Details, String> {
    text(library.details(id))
}

#[tauri::command(async)]
fn edit_clip(library: State<Library>, id: &str, title: Option<String>, starred: Option<bool>) -> Result<(), String> {
    text(library.edit(id, title, starred))
}

#[tauri::command(async)]
fn delete_clip(library: State<Library>, id: &str) -> Result<(), String> {
    text(library.delete(id))
}

#[tauri::command(async)]
fn reveal_clip(library: State<Library>, id: &str) -> Result<(), String> {
    text(library.reveal(id))
}

#[tauri::command(async)]
fn open_folder(folder: &str) -> Result<(), String> {
    text(library::open_folder(folder))
}

/// Windows' name of each screen, with its size and whether it is the main one
#[tauri::command]
fn screens(window: WebviewWindow) -> Vec<(String, u32, u32, bool)> {
    let main = window.primary_monitor().ok().flatten().and_then(|m| m.name().cloned());
    let all = window.available_monitors().unwrap_or_default();
    all.iter()
        .filter_map(|m| Some((m.name()?.clone(), m.size().width, m.size().height, m.name() == main.as_ref())))
        .collect()
}

#[tauri::command(async)]
fn program_icon(path: &str) -> Result<tauri::ipc::Response, String> {
    text(library::icon(path)).map(tauri::ipc::Response::new)
}

/// The buttons of our own title bar
#[tauri::command]
fn window(window: WebviewWindow, action: &str) -> Result<(), String> {
    let r = match action {
        "minimize" => window.minimize(),
        "maximize" if window.is_maximized().unwrap_or_default() => window.unmaximize(),
        "maximize" => window.maximize(),
        "close" => window.close(),
        // The page is painted, so there is no white flash.
        "show" => window.show().and_then(|()| window.set_focus()),
        "drag" => window.start_dragging(),
        _ => return Err(format!("unknown action {action}")),
    };
    r.map_err(|e| e.to_string())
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
        .manage(Library::default())
        .register_asynchronous_uri_scheme_protocol("clip", |context, request, responder| {
            let app = context.app_handle().clone();
            std::thread::spawn(move || responder.respond(app.state::<Library>().serve(&request)));
        })
        .invoke_handler(tauri::generate_handler![
            ask,
            clips,
            screens,
            clip_details,
            edit_clip,
            delete_clip,
            reveal_clip,
            open_folder,
            program_icon,
            window
        ])
        .run(tauri::generate_context!());
    if let Err(e) = r {
        log!("window: {e}");
    }
}
