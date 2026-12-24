//! Stands in for the main process, so that the recorder can be measured without the installed program noticing:
//! `host <recorder.exe> <folder> <seconds to warm up> <seconds to measure> <ending> [setting=value]... -- <arguments of scene>`.
//! The scene is the game, and this program is the chat. `ending` is one of
//! `stop`: a clip is saved, then the recorder is asked to stop;
//! `close`: the window goes, and a clip is asked for at the same moment;
//! `crash`: the same, but the program of the window is killed.
#[path = "../src/clock.rs"]
mod clock;
mod faint;
mod threads;

use rustysteel_common::{
    config::Config,
    ipc::{pipe_name, Request, Response, Server},
};
use std::{
    io,
    os::windows::io::AsRawHandle,
    path::Path,
    process::{Child, Command},
    sync::{
        atomic::{AtomicBool, Ordering::Relaxed},
        Arc,
    },
    time::{Duration, Instant},
};
use threads::Look;
use windows::{
    core::{w, PCWSTR},
    Win32::{
        Foundation::*,
        UI::WindowsAndMessaging::{FindWindowW, PostMessageW, WM_CLOSE},
    },
};

struct Tidy(Child);
impl Drop for Tidy {
    fn drop(&mut self) {
        let _ = self.0.kill();
    }
}

fn main() -> io::Result<()> {
    let all: Vec<String> = std::env::args().skip(1).collect();
    let cut = all.iter().position(|a| a == "--").expect("-- and what the scene gets");
    let (a, scene) = (&all[..cut], &all[cut + 1..]);
    let folder = Path::new(&a[1]);
    let seconds = |i: usize| Duration::from_secs(a[i].parse().expect("a number"));
    let ending = a[4].as_str();
    let me = std::env::current_exe()?;
    std::env::set_var("RUSTYSTEEL_INSTANCE", format!("host-{}", std::process::id()));
    std::env::set_var("RUSTYSTEEL_DATA", folder);
    std::fs::create_dir_all(folder)?;

    let mut config = serde_json::to_value(Config::default())?;
    let mut set = |key: &str, v: serde_json::Value| config["capture"][key] = v;
    set("save_hotkey", "".into());
    set("clip_dir", folder.display().to_string().into());
    set("extra_games", vec!["scene.exe"].into());
    set("chat_apps", vec![me.file_name().unwrap().to_string_lossy()].into());
    for s in &a[5..] {
        let (k, v) = s.split_once('=').expect("setting=value");
        set(k, serde_json::from_str(v).unwrap_or_else(|_| v.into()));
    }
    let config: Config = serde_json::from_value(config)?;

    let (save, stop, saved) = (
        Arc::new(AtomicBool::new(false)),
        Arc::new(AtomicBool::new(false)),
        Arc::new(AtomicBool::new(false)),
    );
    let mut server = Server::bind(&pipe_name())?;
    let shared = (save.clone(), stop.clone(), saved.clone());
    std::thread::spawn(move || -> io::Result<()> {
        let mut c = server.accept()?;
        while let Some(r) = c.receive::<Request>()? {
            let answer = match r {
                Request::GetConfig => Response::Config {
                    config: config.clone(),
                    revision: 0,
                },
                Request::Poll if shared.0.swap(false, Relaxed) => Response::SaveClip,
                Request::Poll if shared.1.load(Relaxed) => Response::Stop,
                Request::Poll | Request::Hello { .. } => Response::Ok,
                r => {
                    println!("{r:?}");
                    if matches!(r, Request::ClipSaved { .. }) {
                        shared.2.store(true, Relaxed);
                    }
                    Response::Ok
                }
            };
            c.send(&answer)?;
        }
        Ok(())
    });
    std::thread::spawn(|| faint::play(clock::now()));

    let mut game = Tidy(Command::new(me.with_file_name("scene.exe")).args(scene).spawn()?);
    std::thread::sleep(Duration::from_millis(700));
    if game.0.try_wait()?.is_some() {
        return Err(io::Error::other("the scene has ended"));
    }
    let mut recorder = Tidy(Command::new(&a[0]).spawn()?);
    let (pid, handle) = (recorder.0.id(), HANDLE(recorder.0.as_raw_handle()));
    std::thread::sleep(seconds(2));

    let before = Look::at(pid, handle);
    std::thread::sleep(seconds(3));
    if a[3] != "0" {
        before.compare(&Look::at(pid, handle));
    }

    save.store(true, Relaxed);
    if ending == "stop" {
        let until = Instant::now() + Duration::from_secs(20);
        while !saved.load(Relaxed) && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(20));
        }
        stop.store(true, Relaxed);
    } else if ending == "close" {
        // SAFETY: a window that is gone only makes this fail.
        unsafe {
            if let Ok(w) = FindWindowW(w!("RustySteelScene"), PCWSTR::null()) {
                let _ = PostMessageW(Some(w), WM_CLOSE, WPARAM(0), LPARAM(0));
            }
        }
    } else {
        game.0.kill()?;
    }
    let start = Instant::now();
    while recorder.0.try_wait()?.is_none() && start.elapsed() < Duration::from_secs(20) {
        std::thread::sleep(Duration::from_millis(2));
    }
    println!("ended after {:.3} s: {:?}", start.elapsed().as_secs_f64(), recorder.0.try_wait()?);
    Ok(())
}
