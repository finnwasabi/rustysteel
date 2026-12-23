//! What each thread of a process costs
use crate::clock;
use std::{collections::HashMap, time::Duration};
use windows::{
    Wdk::System::Threading::{NtQueryInformationThread, THREADINFOCLASS},
    Win32::{
        Foundation::*,
        System::{
            Diagnostics::ToolHelp::*,
            ProcessStatus::*,
            Threading::*,
            WindowsProgramming::{QueryProcessCycleTime, QueryThreadCycleTime},
        },
    },
};

/// Name and cycles of every thread of a process, by id. Cycles are exact, while the times of Windows go in steps of 15.625 ms.
fn list(pid: u32) -> HashMap<u32, (String, u64)> {
    let mut all = HashMap::new();
    // SAFETY: handles are closed here, and every buffer has the size it is said to have.
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD | TH32CS_SNAPMODULE, pid) else {
            return all;
        };
        let mut modules = vec![];
        let mut m = MODULEENTRY32W {
            dwSize: size_of::<MODULEENTRY32W>() as u32,
            ..Default::default()
        };
        let mut more = Module32FirstW(snap, &mut m).is_ok();
        while more {
            let name = String::from_utf16_lossy(&m.szModule);
            modules.push((m.modBaseAddr as usize, m.modBaseSize as usize, name.trim_end_matches('\0').to_string()));
            more = Module32NextW(snap, &mut m).is_ok();
        }
        let mut t = THREADENTRY32 {
            dwSize: size_of::<THREADENTRY32>() as u32,
            ..Default::default()
        };
        let mut more = Thread32First(snap, &mut t).is_ok();
        while more {
            if t.th32OwnerProcessID == pid {
                if let Ok(h) = OpenThread(THREAD_QUERY_INFORMATION, false, t.th32ThreadID) {
                    let mut cycles = 0;
                    let _ = QueryThreadCycleTime(h, &mut cycles);
                    let mut name = GetThreadDescription(h).ok().and_then(|p| p.to_string().ok()).unwrap_or_default();
                    if name.is_empty() {
                        let mut at = 0usize;
                        // 9: where the thread started
                        let _ = NtQueryInformationThread(
                            h,
                            THREADINFOCLASS(9),
                            (&raw mut at).cast(),
                            size_of::<usize>() as u32,
                            std::ptr::null_mut(),
                        );
                        name = modules
                            .iter()
                            .find(|m| at >= m.0 && at < m.0 + m.1)
                            .map_or_else(|| format!("{at:x}"), |m| format!("[{}+{:x}]", m.2, at - m.0));
                    }
                    all.insert(t.th32ThreadID, (name, cycles));
                    let _ = CloseHandle(h);
                }
            }
            more = Thread32Next(snap, &mut t).is_ok();
        }
        let _ = CloseHandle(snap);
    }
    all
}

/// Cycles, processor time in 100 ns units and private bytes of a process
fn whole(p: HANDLE) -> (u64, i64, usize) {
    let (mut cycles, mut made, mut ended, mut kernel, mut user) = Default::default();
    let mut memory = PROCESS_MEMORY_COUNTERS_EX::default();
    // SAFETY: the handle is alive and every result has its own place.
    unsafe {
        let _ = QueryProcessCycleTime(p, &mut cycles);
        let _ = GetProcessTimes(p, &mut made, &mut ended, &mut kernel, &mut user);
        let _ = GetProcessMemoryInfo(p, (&raw mut memory).cast(), size_of_val(&memory) as u32);
    }
    let time = |t: FILETIME| (t.dwHighDateTime as i64) << 32 | t.dwLowDateTime as i64;
    (cycles, time(kernel) + time(user), memory.PrivateUsage)
}

/// Cycles in a second: the counter that Windows uses for them
fn speed() -> f64 {
    // SAFETY: only reads a counter.
    let tick = || unsafe { std::arch::x86_64::_rdtsc() };
    let (a, start) = (tick(), clock::now());
    std::thread::sleep(Duration::from_millis(500));
    (tick() - a) as f64 * clock::SECOND as f64 / (clock::now() - start) as f64
}

/// A process at one moment
pub struct Look {
    time: i64,
    all: (u64, i64, usize),
    threads: HashMap<u32, (String, u64)>,
}

impl Look {
    pub fn at(pid: u32, process: HANDLE) -> Self {
        Self {
            time: clock::now(),
            all: whole(process),
            threads: list(pid),
        }
    }

    pub fn compare(&self, last: &Self) {
        let (speed, took) = (speed(), (last.time - self.time) as f64 / clock::SECOND as f64);
        let share = |cycles: u64| cycles as f64 / speed / took * 100.0;
        println!(
            "cpu {:.3} % of a core ({:.3} % by time), private {} bytes",
            share(last.all.0 - self.all.0),
            (last.all.1 - self.all.1) as f64 / clock::SECOND as f64 / took * 100.0,
            last.all.2
        );
        let old = |id| self.threads.get(id).map_or(0, |b| b.1);
        let mut rows: Vec<_> = last.threads.iter().map(|(id, (name, c))| (share(c - old(id)), name)).collect();
        rows.sort_by(|a, b| b.0.total_cmp(&a.0));
        for (s, name) in rows.iter().filter(|r| r.0 > 0.02) {
            println!("  {s:7.3} {name}");
        }
    }
}
