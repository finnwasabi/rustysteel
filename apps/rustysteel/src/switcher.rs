//! Notices which game is running, so that its preset can be used.
use crate::programs;
use rustysteel_common::games::Game;
use windows::Win32::{
    Foundation::{CloseHandle, HWND, LPARAM, TRUE},
    System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS},
    UI::WindowsAndMessaging::{EnumWindows, GetForegroundWindow, GetWindowTextLengthW, GetWindowThreadProcessId, IsWindowVisible},
};

/// The program that a game was seen in
#[derive(Debug, Clone, PartialEq)]
pub struct Seen {
    /// `Game::exe`
    pub game: String,
    pid: u32,
    path: String,
}

/// The game in front, or else the one from before while it still runs, or else any that runs.
/// So looking at another window during a game changes nothing. The last step goes through every process, only with `search`.
pub fn look(games: &[Game], before: Option<&Seen>, search: bool) -> Option<Seen> {
    if games.is_empty() {
        return None;
    }
    // SAFETY: no preconditions.
    let pid = process(unsafe { GetForegroundWindow() });
    if let Some(path) = programs::path(pid) {
        if let Some(g) = games.iter().find(|g| g.owns(&path)) {
            let game = g.exe.clone();
            return Some(Seen { game, pid, path });
        }
    }
    let runs = |s: &&Seen| games.iter().any(|g| g.exe == s.game) && programs::path(s.pid).as_ref() == Some(&s.path);
    before.filter(runs).cloned().or_else(|| search.then(|| running(games)).flatten())
}

fn process(window: HWND) -> u32 {
    let mut pid = 0;
    // SAFETY: a stale window only makes this fail.
    unsafe { GetWindowThreadProcessId(window, Some(&mut pid)) };
    pid
}

/// Whether SteelSeries Sonar runs. It and this program must not both handle the sound.
pub fn sonar_runs() -> bool {
    let mut runs = false;
    processes(|name, _| {
        runs = name.eq_ignore_ascii_case("SteelSeriesSonar.exe");
        !runs
    });
    runs
}

fn squeezed(name: &str) -> String {
    name.replace(' ', "").to_lowercase()
}

fn running(games: &[Game]) -> Option<Seen> {
    // Most programs are ruled out by their name alone, which costs next to nothing.
    let names: Vec<String> = games
        .iter()
        .map(|g| squeezed(g.exe.rsplit(['\\', '/']).next().unwrap_or_default()))
        .collect();
    let mut found = None;
    processes(|name, pid| {
        if names.contains(&squeezed(name)) {
            found = programs::path(pid).and_then(|path| {
                let game = games.iter().find(|g| g.is_exe(&path))?.exe.clone();
                Some(Seen { game, pid, path })
            });
        }
        found.is_none()
    });
    found
}

/// Tells the file name and number of every process, until `each` answers false.
pub fn processes(mut each: impl FnMut(&str, u32) -> bool) {
    // SAFETY: the entry has its size set, and the snapshot is closed here.
    unsafe {
        let Ok(all) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return;
        };
        let mut e = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut more = Process32FirstW(all, &mut e).is_ok();
        while more {
            let end = e.szExeFile.iter().position(|c| *c == 0).unwrap_or(e.szExeFile.len());
            more = each(&String::from_utf16_lossy(&e.szExeFile[..end]), e.th32ProcessID) && Process32NextW(all, &mut e).is_ok();
        }
        let _ = CloseHandle(all);
    }
}

pub fn exists(pid: u32) -> bool {
    let mut found = false;
    processes(|_, p| {
        found = p == pid;
        !found
    });
    found
}

/// Programs that have a window now, as games that could be added
pub fn candidates() -> Vec<Game> {
    extern "system" fn each(h: HWND, l: LPARAM) -> windows::core::BOOL {
        // SAFETY: `l` is the list below, alive for the whole enumeration.
        unsafe {
            if IsWindowVisible(h).as_bool() && GetWindowTextLengthW(h) > 0 {
                (*(l.0 as *mut Vec<u32>)).push(process(h));
            }
        }
        TRUE
    }
    let mut pids: Vec<u32> = vec![];
    // SAFETY: the callback only runs during this call.
    let _ = unsafe { EnumWindows(Some(each), LPARAM(&raw mut pids as isize)) };
    pids.sort_unstable();
    pids.dedup();
    let windows = std::env::var("SystemRoot").unwrap_or_default().to_lowercase();
    let mut all: Vec<Game> = vec![];
    for pid in pids {
        let (Some(exe), Some(name)) = (programs::path(pid), programs::name(pid)) else {
            continue;
        };
        if !exe.to_lowercase().starts_with(&windows) && all.iter().all(|g| g.exe != exe) {
            all.push(Game {
                name,
                exe,
                ..Game::default()
            });
        }
    }
    all.sort_by_key(|g| g.name.to_lowercase());
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_a_running_program_and_notices_its_end() {
        let exe = std::env::current_exe().unwrap().display().to_string();
        let me = Game {
            exe: exe.to_lowercase().replace('\\', "/"),
            ..Game::default()
        };
        let seen = running(std::slice::from_ref(&me)).unwrap();
        assert_eq!(seen.game, me.exe);
        let ended = Seen {
            pid: u32::MAX,
            ..seen.clone()
        };
        assert_eq!(look(&[me], Some(&ended), true).unwrap(), seen);
        assert_eq!(look(&[Game::default()], Some(&ended), true), None);
        // Without the search only the window in front and the game from before count.
        assert_eq!(look(&[Game::default()], None, false), None);
    }
}
