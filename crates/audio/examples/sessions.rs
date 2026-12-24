//! How soon Windows tells that a program starts or stops to use a device. The program is this one, started again as
//! `sessions play <id>`: it plays nothing but silence, on the channel called `SteelSeries Sonar - Media` or on the device
//! whose name is given.
use rustysteel_audio::device::{self, Com, Programs};
use std::{
    io::{BufRead, BufReader, Write},
    process::{Command, Stdio},
    time::{Duration, Instant},
};
use windows::{
    core::{Result, HSTRING},
    Win32::{
        Media::Audio::{
            IAudioClient, IAudioRenderClient, IMMDeviceEnumerator, MMDeviceEnumerator, AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED,
        },
        System::Com::{CoCreateInstance, CoTaskMemFree, CLSCTX_ALL},
    },
};

/// Starts at the first line on the standard input, stops at the second, starts again at the third.
fn play(id: &str) -> Result<()> {
    let mut lines = std::io::stdin().lines();
    let mut next = || lines.next().is_some();
    next();
    // SAFETY: plain COM calls. The format is freed once, and the buffer is released untouched.
    unsafe {
        let all: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let c: IAudioClient = all.GetDevice(&HSTRING::from(id))?.Activate(CLSCTX_ALL, None)?;
        let f = c.GetMixFormat()?;
        c.Initialize(AUDCLNT_SHAREMODE_SHARED, 0, 1_000_000, 0, f, None)?;
        CoTaskMemFree(Some(f.cast()));
        let (out, size) = (c.GetService::<IAudioRenderClient>()?, c.GetBufferSize()?);
        out.GetBuffer(size)?;
        out.ReleaseBuffer(size, AUDCLNT_BUFFERFLAGS_SILENT.0 as u32)?;
        for _ in 0..3 {
            c.Start()?;
            println!("start");
            next();
            c.Stop()?;
            println!("stop");
            next();
        }
        // The session ends with its last stream, and comes back with another one.
        drop((c, out));
        std::thread::sleep(std::time::Duration::from_millis(1500));
        let c: IAudioClient = all.GetDevice(&HSTRING::from(id))?.Activate(CLSCTX_ALL, None)?;
        let f = c.GetMixFormat()?;
        c.Initialize(AUDCLNT_SHAREMODE_SHARED, 0, 1_000_000, 0, f, None)?;
        CoTaskMemFree(Some(f.cast()));
        c.Start()?;
        println!("start with a new stream");
        next();
    }
    Ok(())
}

fn main() -> Result<()> {
    let _com = Com::new()?;
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let [what, id] = &args[..] {
        assert_eq!(what, "play");
        return play(id);
    }
    let name = args.first().map_or("SteelSeries Sonar - Media", |a| a);
    let id = device::list()?.into_iter().find(|d| d.name == name).expect("the device is there").id;
    let mut programs = Programs::watched(&id)?;
    println!("{:?}, woken: {}", programs.list()?, programs.wakes());
    #[expect(clippy::zombie_processes, reason = "it ends with its input")]
    let mut child = Command::new(std::env::current_exe().expect("a path"))
        .args(["play", &id])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("itself");
    let mut tell = child.stdin.take().expect("piped");
    let mut told = BufReader::new(child.stdout.take().expect("piped")).lines();
    for _ in 0..6 {
        std::thread::sleep(Duration::from_millis(500));
        programs.list()?; // the session is there before its sound
        std::thread::park_timeout(Duration::ZERO); // forget the wakes until now
        let t = Instant::now();
        let _ = tell.write_all(b"\n");
        std::thread::park_timeout(Duration::from_secs(3));
        let woken = t.elapsed();
        let what = told.next().and_then(|l| l.ok()).unwrap_or_default();
        let active = programs.list()?.contains(&(child.id(), true));
        println!("{what}: woken after {woken:?}, active: {active}");
    }
    // As the microphone does: listed after every wake, and at the latest after three seconds.
    let (t, mut wakes) = (Instant::now(), 0);
    let _ = tell.write_all(b"\n");
    while t.elapsed() < Duration::from_secs(6) && !programs.list()?.contains(&(child.id(), true)) {
        std::thread::park_timeout(Duration::from_secs(3));
        wakes += 1;
    }
    println!(
        "{}: seen after {:?} and {wakes} wakes",
        told.next().and_then(|l| l.ok()).unwrap_or_default(),
        t.elapsed()
    );
    drop(tell);
    let _ = child.wait();
    std::thread::sleep(Duration::from_millis(500));
    println!("in the end: {:?}, woken: {}", programs.list()?, programs.wakes());
    let t = Instant::now();
    for _ in 0..100 {
        programs.list()?;
    }
    println!("one list: {:?}", t.elapsed() / 100);
    drop(programs);
    let t = Instant::now();
    for _ in 0..100 {
        Programs::watched(&id)?.list()?;
    }
    println!("opened, listed and closed: {:?}", t.elapsed() / 100);
    Ok(())
}
