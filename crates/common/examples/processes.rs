//! What it costs to ask which programs run: the kept table, and a snapshot of Windows each time.
use rustysteel_common::processes;
use std::time::{Duration, Instant};
use windows::Win32::{
    Foundation::CloseHandle,
    System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS},
};

fn snapshot() -> usize {
    let mut n = 0;
    // SAFETY: the entry has its size set, and the snapshot is closed here.
    unsafe {
        let all = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0).expect("a snapshot");
        let mut e = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut more = Process32FirstW(all, &mut e).is_ok();
        while more {
            n += String::from_utf16_lossy(&e.szExeFile).eq_ignore_ascii_case("x") as usize + 1;
            more = Process32NextW(all, &mut e).is_ok();
        }
        let _ = CloseHandle(all);
    }
    n
}

fn table() -> usize {
    let mut n = 0;
    processes::each(|name, _| {
        n += name.eq_ignore_ascii_case("x") as usize + 1;
        true
    });
    n
}

fn measure(what: &str, mut f: impl FnMut() -> usize) {
    let mut times: Vec<Duration> = vec![];
    let mut n = 0;
    for _ in 0..200 {
        let t = Instant::now();
        n = f();
        times.push(t.elapsed());
    }
    times.sort();
    println!("{what}: {n} processes, median {:?}, slowest {:?}", times[100], times[199]);
}

fn main() {
    let t = Instant::now();
    table();
    println!("table, first time: {:?}", t.elapsed());
    measure("table", table);
    measure("table, all names again", || {
        processes::doubt();
        table()
    });
    measure("exists", || processes::exists(std::process::id()) as usize);
    measure("snapshot", snapshot);
}
