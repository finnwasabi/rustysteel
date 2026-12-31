//! The window. It holds no state: everything is asked from the main process, and closing it ends this process.
#![windows_subsystem = "windows"]
mod carry;
mod editor;
mod export_state;
mod levels;
mod library;
mod media_requests;
mod monitor_previews;
mod noises;
mod replace;
mod share;

use editor::{Exports, Made, Purpose};
use library::{Details, Library, Listing, Patch};
use rustysteel_common::{
    clips, data_dir, instance,
    ipc::{connect, pipe_name, Conn, Request, Response, Role},
    log, logging, named,
    single::Single,
};
use std::{
    path::Path,
    sync::{
        atomic::{AtomicBool, Ordering::Relaxed},
        Mutex,
    },
    time::Duration,
};
use tauri::{Manager, State, WebviewWindow};
use webview2_com::Microsoft::Web::WebView2::Win32::{
    ICoreWebView2_19, COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW, COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL,
};
use windows::{
    core::{w, Interface},
    Win32::UI::WindowsAndMessaging::{FindWindowW, IsIconic, IsWindowVisible, SetForegroundWindow, ShowWindow, SW_RESTORE, SW_SHOWNOACTIVATE},
};

struct Link(Mutex<Option<Conn>>);

/// Sends one request to the main process. A lost connection is opened again on the next call.
#[tauri::command(async)]
fn ask(link: tauri::State<Link>, request: Request) -> Result<Response, String> {
    let mut slot = link.0.lock().unwrap_or_else(|e| e.into_inner());
    let run = |slot: &mut Option<Conn>| -> std::io::Result<Response> {
        if slot.is_none() {
            let mut c = connect(&pipe_name(), Duration::from_millis(500))
                .map_err(|_| std::io::Error::other("RustySteel does not answer. Start it again."))?;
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

/// Local catalog and the display language, available before any page is rendered.
#[tauri::command(async)]
fn locale_catalog(link: State<Link>) -> serde_json::Value {
    use rustysteel_common::locale;
    let language = match ask(link, Request::GetConfig) {
        Ok(Response::Config { config, .. }) => locale::configured(&config.general),
        _ => locale::system_language(),
    };
    serde_json::json!({ "catalog": locale::catalog(), "language": language })
}

fn text<T>(r: std::io::Result<T>) -> Result<T, String> {
    r.map_err(|e| e.to_string())
}

#[tauri::command(async)]
fn clips(app: tauri::AppHandle, library: State<Library>, link: State<Link>) -> Result<Listing, String> {
    let videos = app.path().video_dir().map_err(|e| e.to_string())?;
    match ask(link, Request::GetConfig)? {
        Response::Config { config, .. } => Ok(library.list(&videos, &config.capture)),
        other => Err(format!("unexpected answer: {other:?}")),
    }
}

#[tauri::command(async)]
fn clip_details(library: State<Library>, id: &str) -> Result<Details, String> {
    text(library.details(id))
}

#[tauri::command(async)]
fn edit_clip(library: State<Library>, id: &str, what: Patch) -> Result<(), String> {
    text(library.edit(id, what))
}

#[tauri::command(async)]
fn delete_clip(library: State<Library>, id: &str) -> Result<(), String> {
    text(library.delete(id))
}

#[tauri::command(async)]
fn reveal_clip(library: State<Library>, id: &str) -> Result<(), String> {
    text(library.reveal(id))
}

/// Fails with a reason when clips cannot be kept in this folder. With `create` it is made when it is missing.
#[tauri::command(async)]
fn check_folder(folder: &str, create: bool) -> Result<(), String> {
    text(library::check_folder(folder, create))
}

#[tauri::command(async)]
fn open_folder(folder: &str) -> Result<(), String> {
    text(library::open_folder(folder))
}

#[tauri::command(async)]
fn open_logs() -> Result<(), String> {
    text(library::open_folder(&data_dir().join("logs").to_string_lossy()))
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

#[tauri::command(async)]
fn clip_tracks(library: State<Library>, id: &str) -> Result<editor::Tracks, String> {
    text(library.path(id).and_then(|p| editor::tracks(&p)))
}

#[tauri::command(async)]
fn clip_loudness(library: State<Library>, id: &str, from: f64, to: f64) -> Result<Vec<Option<f64>>, String> {
    text(library.path(id).and_then(|p| editor::loudness(&p, from, to)))
}

/// The body is the file, the header `kind` its ending.
#[tauri::command(async)]
fn add_sticker(request: tauri::ipc::Request) -> Result<String, String> {
    text(editor::add_sticker(header(&request, "kind"), body(&request)?))
}

fn header<'a>(request: &'a tauri::ipc::Request, name: &str) -> &'a str {
    request.headers().get(name).and_then(|v| v.to_str().ok()).unwrap_or_default()
}

fn body<'a>(request: &'a tauri::ipc::Request) -> Result<&'a [u8], String> {
    match request.body() {
        tauri::ipc::InvokeBody::Raw(b) => Ok(b),
        _ => Err("no data".into()),
    }
}

/// Saves a picture of a clip and puts it on the clipboard. The body are its rows, the headers `width`, `height` and `clip`.
#[tauri::command(async)]
fn snapshot(window: WebviewWindow, library: State<Library>, request: tauri::ipc::Request) -> Result<String, String> {
    let number = |n| header(&request, n).parse().unwrap_or_default();
    let (size, rows) = ((number("width"), number("height")), body(&request)?);
    let clip = text(library.path(header(&request, "clip")))?;
    let name = clip.file_stem().unwrap_or_default().to_string_lossy();
    let (path, png) = text(share::pictures().and_then(|p| editor::snapshot(&p, &name, size, rows)))?;
    let owner = window.hwnd().map_err(|e| e.to_string())?;
    share::copy_picture(owner, &png, size, rows).map_err(|e| e.to_string())?;
    library.add(&path);
    Ok(library::id(&path))
}

/// Whether two paths are one file, also when they are written differently. When Windows cannot tell, they are.
fn same(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => true,
    }
}

/// The file that this job made before, to share it again.
#[tauri::command(async)]
fn prepared(library: State<Library>, mut job: rustysteel_media::export::Job) -> Result<Option<Made>, String> {
    text(editor::resolve(&library, &mut job))?;
    let done = text(editor::prepared(&data_dir(), &job))?;
    Ok(done.map(|d| {
        library.add(&d.path);
        editor::made(d)
    }))
}

/// Makes a new file out of clips. `progress` hears how far it is, from 0 to 1.
#[tauri::command(async)]
fn export_clip(
    app: tauri::AppHandle,
    mut job: rustysteel_media::export::Job,
    purpose: Purpose,
    name: &str,
    progress: tauri::ipc::Channel<f64>,
) -> Result<Option<Made>, String> {
    let library = app.state::<Library>();
    text(editor::resolve(&library, &mut job))?;
    let videos = app.path().video_dir().map_err(|e| e.to_string())?;
    let config = match ask(app.state(), Request::GetConfig)? {
        Response::Config { config, .. } => config,
        other => return Err(format!("unexpected answer: {other:?}")),
    };
    let folder = library::folder(&videos, &config.capture);
    let mut replaced = None;
    job.out = match purpose {
        Purpose::Trim | Purpose::Montage => editor::free_name(&folder, name, "mp4"),
        Purpose::Share => editor::free_name(&folder.join("Shared"), name, "mp4"),
        Purpose::Export => {
            let owner = app.get_webview_window("main").and_then(|w| w.hwnd().ok()).unwrap_or_default();
            match text(library::save_as(owner, &videos, name))? {
                Some(path) if path.exists() => {
                    if job.parts.iter().any(|p| same(&p.path, &path)) {
                        return Err("The clip itself cannot be replaced. Choose another name.".into());
                    }
                    // Written next to it, so the old one is only gone when the new one is good.
                    let name = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
                    let free = editor::free_name(path.parent().unwrap_or(&videos), &name, "mp4");
                    replaced = Some(path);
                    free
                }
                Some(path) => path,
                None => return Ok(None),
            }
        }
    };
    let mut done = text(app.state::<Exports>().run(&job, |p| {
        let _ = progress.send(p);
    }))?;
    if let Some(old) = replaced {
        // The dialog asked already. The bin keeps the old file.
        if let Err(e) = replace::file(&done.path, &old, clips::recycle) {
            if done.path.is_file() {
                library.add(&done.path);
            }
            return Err(e.to_string());
        }
        done.path = old;
    }
    library.add(&done.path);
    // There may be notes about a deleted clip that had this name.
    let metadata_error = |e: std::io::Error| {
        format!(
            "The video was saved at {}, but its library details could not be saved: {e}",
            done.path.display()
        )
    };
    library::forget(&done.path).map_err(metadata_error)?;
    match purpose {
        Purpose::Trim => library::annotate(&done.path, Patch::trimmed()).map_err(metadata_error)?,
        // The file is good, even when it has to be made anew the next time.
        Purpose::Share => editor::remember(&data_dir(), &job, &done).unwrap_or_else(|e| log!("prepared file not noted: {e}")),
        _ => {}
    }
    Ok(Some(editor::made(done)))
}

/// Asks for a sound file. Nothing when the user does not want one.
#[tauri::command(async)]
fn pick_music(window: WebviewWindow) -> Result<Option<String>, String> {
    let owner = window.hwnd().map_err(|e| e.to_string())?;
    text(library::pick_music(owner)).map(|p| p.map(|p| p.display().to_string()))
}

/// Asks for sounds for the soundboard, and keeps a copy of each.
#[tauri::command(async)]
fn pick_sounds(window: WebviewWindow) -> Result<noises::Brought, String> {
    let owner = window.hwnd().map_err(|e| e.to_string())?;
    text(library::pick_sounds(owner)).map(|p| noises::files(&p))
}

/// The body is the file, the header `name` its name in the way of an address.
#[tauri::command(async)]
fn drop_sound(request: tauri::ipc::Request) -> Result<noises::Brought, String> {
    text(noises::dropped(&plain(header(&request, "name")), body(&request)?))
}

/// Undoes `encodeURIComponent`, because a header takes no other letters.
fn plain(text: &str) -> String {
    let mut out = vec![];
    let mut rest = text.as_bytes();
    while let [first, tail @ ..] = rest {
        let code = tail
            .get(..2)
            .and_then(|h| str::from_utf8(h).ok())
            .and_then(|h| u8::from_str_radix(h, 16).ok());
        match code {
            Some(c) if *first == b'%' => {
                out.push(c);
                rest = &tail[2..];
            }
            _ => {
                out.push(*first);
                rest = tail;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[tauri::command]
fn stop_export(exports: State<Exports>) {
    exports.stop();
}

#[tauri::command(async)]
fn copy_clip(window: WebviewWindow, library: State<Library>, id: &str) -> Result<(), String> {
    let owner = window.hwnd().map_err(|e| e.to_string())?;
    share::copy_file(owner, &text(library.path(id))?).map_err(|e| e.to_string())
}

/// Called while the mouse button is down on a clip. Answers when it was dropped, and whether somebody took it. The body is the card
/// that hangs from the mouse, as rows of red, green, blue and alpha. The headers are the clip `id`, the size of the card, where it is
/// held, and the place in the page that it comes from, in pixels of the screen.
#[tauri::command]
async fn drag_clip(window: WebviewWindow, library: State<'_, Library>, request: tauri::ipc::Request<'_>) -> Result<bool, String> {
    let path = text(library.path(header(&request, "id")))?;
    let number = |n| header(&request, n).parse::<f32>().ok().filter(|v| v.is_finite()).unwrap_or_default();
    let mut card = carry::Card::new(number("width") as usize, number("height") as usize, body(&request)?).ok_or("no picture of the clip")?;
    let origin = window.inner_position().map_err(|e| e.to_string())?;
    card.grab = (number("grab-x").clamp(0.0, 1.0), number("grab-y").clamp(0.0, 1.0));
    card.home = (origin.x as f32 + number("left"), origin.y as f32 + number("top"), number("wide").max(1.0));
    card.still = header(&request, "still") == "true";
    let (tell, told) = std::sync::mpsc::channel();
    window
        .run_on_main_thread(move || {
            let _ = tell.send(share::drag(&path, card).map_err(|e| e.to_string()));
        })
        .map_err(|e| e.to_string())?;
    let Some((taken, gone)) = told.recv().map_err(|e| e.to_string())?? else {
        return Ok(false);
    };
    let _ = gone.join();
    Ok(taken)
}

#[tauri::command(async)]
fn open_clip(library: State<Library>, id: &str) -> Result<(), String> {
    text(library.path(id).and_then(|p| share::open(&p.as_os_str().into())))
}

#[tauri::command(async)]
fn open_site(site: &str) -> Result<(), String> {
    text(share::open_site(site))
}

/// Something that only the page knows, for the log
#[tauri::command]
fn note(text: &str) {
    log!("{}", text.replace(['\r', '\n'], " "));
}

/// The buttons of our own title bar
#[tauri::command]
fn window(window: WebviewWindow, exports: State<Exports>, action: &str) -> Result<(), String> {
    let r = match action {
        "minimize" => window.minimize(),
        "maximize" if window.is_maximized().unwrap_or_default() => window.unmaximize(),
        "maximize" => window.maximize(),
        "close" => window.close(),
        // The user was asked, and does not want to wait for the export.
        "leave" => {
            exports.stop();
            farewell(&window);
            Ok(())
        }
        "gone" => window.destroy(),
        // Tests run while someone works at this PC: out of sight and without taking the keyboard.
        "show" if std::env::var_os("RUSTYSTEEL_UNSEEN").is_some() => window
            .set_position(tauri::PhysicalPosition::new(-20_000, 0))
            .and_then(|()| window.hwnd())
            .map(|h| {
                // SAFETY: the window is ours and alive.
                let _ = unsafe { ShowWindow(h, SW_SHOWNOACTIVATE) };
            }),
        "show" => window.show().map(|()| {
            // A visible window is already shown. Windows may decline focus;
            // that must not cause startup to attempt another show or disappear.
            if let Err(e) = window.set_focus() {
                log!("focusing the window: {e}");
            }
        }),
        "drag" => window.start_dragging(),
        _ => return Err(format!("unknown action {action}")),
    };
    r.map_err(|e| e.to_string())
}

/// Tells WebView2 to give memory back while nobody sees the page, or to stop that. The page goes on, so an export and what it
/// plays do too.
fn save_memory(window: &WebviewWindow, on: bool) {
    let level = if on {
        COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW
    } else {
        COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL
    };
    let asked = window.with_webview(move |view| {
        // SAFETY: plain calls on the thread of the window. A WebView2 that is too old for this says so.
        let done = unsafe {
            view.controller()
                .CoreWebView2()
                .and_then(|v| v.cast::<ICoreWebView2_19>())
                .and_then(|v| v.SetMemoryUsageTargetLevel(level))
        };
        if let Err(e) = done {
            log!("memory of the page: {e}");
        }
    });
    if let Err(e) = asked {
        log!("memory of the page: {e}");
    }
}

/// Lets the page save what was changed a moment ago, and closes the window then. A page that hangs is not waited for.
fn farewell(window: &WebviewWindow) {
    let _ = window.eval("dispatchEvent(new Event('closing'))");
    let window = window.clone();
    named("farewell", move || {
        std::thread::sleep(Duration::from_millis(1500));
        let _ = window.destroy();
    });
}

fn main() {
    if std::env::args().nth(1).as_deref() == Some("--export") {
        return rustysteel_media::export::serve(std::io::stdin(), std::io::stdout());
    }
    let _ = logging::init(&data_dir(), "ui");
    let guard = Single::acquire(&format!("RustySteelGG-ui{}", instance()));
    if let Ok(None) = guard {
        // SAFETY: plain window calls, a stale handle only makes them fail.
        unsafe {
            if let Ok(h) = FindWindowW(w!("Tauri Window"), w!("RustySteel")) {
                // A second tray click can arrive before the first page is ready.
                if !IsWindowVisible(h).as_bool() || std::env::var_os("RUSTYSTEEL_UNSEEN").is_some() {
                    return;
                }
                if IsIconic(h).as_bool() {
                    let _ = ShowWindow(h, SW_RESTORE);
                }
                let _ = SetForegroundWindow(h);
            }
        }
        return;
    }
    named("tidy", || {
        editor::tidy();
        noises::tidy();
    });
    let r = tauri::Builder::default()
        .setup(|app| {
            // Match the CSS ground colour on both the HWND and the WebView2 controller at creation.
            let light = std::env::var("RUSTYSTEEL_UI_THEME").as_deref() == Ok("light");
            let shade = if light { 237 } else { 23 };
            let preference = match std::env::var("RUSTYSTEEL_UI_THEME_PREFERENCE").as_deref() {
                Ok("light") => "light",
                Ok("dark") => "dark",
                Ok("") => "",
                _ if light => "light",
                _ => "dark",
            };
            tauri::WebviewWindowBuilder::from_config(app, &app.config().app.windows[0])?
                .background_color(tauri::window::Color(shade, shade, shade, 255))
                .initialization_script(format!("window.rustySteelLight = {light}; window.rustySteelTheme = {preference:?}"))
                .build()?;
            Ok(())
        })
        .manage(Link(Mutex::new(None)))
        .manage(Library::default())
        .manage(Exports::default())
        .manage(levels::Turn::default())
        .manage(media_requests::Requests::default())
        .on_window_event(|window, event| {
            // Native focus loss (Alt+Tab, lock, hide) disposes thumbnails;
            // no polling, and focusing again never requests another snapshot.
            if matches!(event, tauri::WindowEvent::Focused(false)) {
                if let Some(page) = window.get_webview_window(window.label()) {
                    let _ = page.eval("dispatchEvent(new Event('monitor-preview-clear'))");
                }
            }
            if let tauri::WindowEvent::Resized(_) = event {
                // Minimising is a change of size, too. The page has nothing to draw then.
                static AWAY: AtomicBool = AtomicBool::new(false);
                let away = window.is_minimized().unwrap_or_default();
                if AWAY.swap(away, Relaxed) != away {
                    if let Some(page) = window.get_webview_window(window.label()) {
                        save_memory(&page, away);
                        let _ = page.eval(format!("dispatchEvent(new CustomEvent('away', {{ detail: {away} }}))"));
                    }
                }
            }
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                let Some(page) = window.get_webview_window(window.label()) else { return };
                api.prevent_close();
                if window.state::<Exports>().busy() {
                    // Quit in the tray asks this too, whatever the window is doing.
                    let _ = window.unminimize().and_then(|()| window.set_focus());
                    let _ = page.eval("dispatchEvent(new Event('leave'))");
                } else {
                    farewell(&page);
                }
            }
        })
        .register_asynchronous_uri_scheme_protocol("clip", |context, request, responder| {
            let app = context.app_handle().clone();
            let requests = context.app_handle().state::<media_requests::Requests>();
            requests.answer(request, move |r| app.state::<Library>().serve(r), move |answer| responder.respond(answer));
        })
        .invoke_handler(tauri::generate_handler![
            locale_catalog,
            ask,
            levels::levels,
            levels::no_levels,
            clips,
            screens,
            monitor_previews::monitor_previews,
            monitor_previews::cancel_monitor_previews,
            clip_details,
            edit_clip,
            delete_clip,
            reveal_clip,
            check_folder,
            open_folder,
            open_logs,
            program_icon,
            clip_tracks,
            clip_loudness,
            add_sticker,
            snapshot,
            prepared,
            export_clip,
            pick_music,
            pick_sounds,
            drop_sound,
            stop_export,
            copy_clip,
            drag_clip,
            open_clip,
            open_site,
            note,
            window
        ])
        .run(tauri::generate_context!());
    if let Err(e) = r {
        log!("window: {e}");
    }
}
