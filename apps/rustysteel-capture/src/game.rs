//! Decides which window is a game, from the folder of its executable. Only the path is read, never the game itself.
use rustysteel_common::{
    config::Capture,
    games::{plain, profile, Game as Profile},
};
use windows::{
    core::{BOOL, PWSTR},
    Win32::{
        Foundation::{CloseHandle, HWND, LPARAM, POINT, RECT, TRUE},
        Graphics::Gdi::{EnumDisplayMonitors, GetMonitorInfoW, MonitorFromPoint, HDC, HMONITOR, MONITORINFOEXW, MONITOR_DEFAULTTOPRIMARY},
        System::Threading::{OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION},
        UI::WindowsAndMessaging::{EnumWindows, GetClientRect, GetForegroundWindow, GetWindowThreadProcessId, IsIconic, IsWindowVisible},
    },
};

pub struct Game {
    pub window: HWND,
    pub pid: u32,
    pub name: String,
    /// File name of the program
    pub exe: String,
}

/// Folders where stores install games, in lower case.
const FOLDERS: [&str; 8] = [
    r"\steamapps\common\",
    r"\riot games\",
    r"\epic games\",
    r"\ubisoft game launcher\games\",
    r"\xboxgames\",
    r"\ea games\",
    r"\gog galaxy\games\",
    r"\battlestate games\",
];
/// Store programs that live in those folders.
const NOT_GAMES: [&str; 10] = [
    r"\riot client\",
    r"\leagueclient",
    r"\epic games\launcher\",
    r"\epic games\epic online services\",
    r"\riot vanguard\",
    r"\steamworks shared\",
    r"\redist",
    // Tools that Steam sells next to its games
    r"\steamapps\common\soundpad\",
    r"\steamapps\common\dsx\",
    r"\steamapps\common\wallpaper_engine\",
];

fn file_name(path: &str) -> &str {
    path.rsplit('\\').next().unwrap_or(path)
}

fn listed(list: &[String], exe: &str) -> bool {
    // Profiles from SteelSeries GG leave the spaces out.
    list.iter().any(|n| plain(n) == plain(exe))
}

/// Games known by folder must have been in front once. Names the user added count at any time.
pub fn is_game(path: &str, in_front: bool, cfg: &Capture, profiles: &[Profile]) -> bool {
    let exe = file_name(path);
    if listed(&cfg.ignored_games, exe) || profiles.iter().any(|p| p.is_launcher(path)) {
        return false;
    }
    if listed(&cfg.extra_games, exe) {
        return true;
    }
    let low = path.to_lowercase();
    let by_folder = FOLDERS.iter().any(|f| low.contains(f)) && !NOT_GAMES.iter().any(|f| low.contains(f));
    in_front && (crate::events::Title::of(exe).is_some() || by_folder || profiles.iter().any(|p| p.owns(path)))
}

/// `VALORANT-Win64-Shipping.exe` becomes `VALORANT`.
pub fn title(path: &str) -> String {
    let exe = file_name(path);
    let mut s = exe.strip_suffix(".exe").or_else(|| exe.strip_suffix(".EXE")).unwrap_or(exe);
    for end in ["-Win64-Shipping", "-WinGDK-Shipping", "_Win64_Shipping", "-Win64"] {
        s = s.strip_suffix(end).unwrap_or(s);
    }
    s.to_string()
}

pub fn process_path(pid: u32) -> Option<String> {
    // SAFETY: the buffer and its length belong together, and the handle is closed here.
    unsafe {
        let p = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut b = [0u16; 1024];
        let mut n = b.len() as u32;
        let r = QueryFullProcessImageNameW(p, PROCESS_NAME_WIN32, PWSTR(b.as_mut_ptr()), &mut n);
        let _ = CloseHandle(p);
        r.ok()?;
        Some(String::from_utf16_lossy(&b[..n as usize]))
    }
}

fn check(window: HWND, in_front: bool, cfg: &Capture, profiles: &[Profile]) -> Option<Game> {
    let mut r = RECT::default();
    let mut pid = 0;
    // SAFETY: a stale window handle only makes these calls fail.
    unsafe {
        if !IsWindowVisible(window).as_bool() || IsIconic(window).as_bool() || GetClientRect(window, &mut r).is_err() {
            return None;
        }
        GetWindowThreadProcessId(window, Some(&mut pid));
    }
    // Smaller windows are launchers and splash screens.
    if r.right < 640 || r.bottom < 360 || pid == 0 {
        return None;
    }
    let path = process_path(pid)?;
    is_game(&path, in_front, cfg, profiles).then(|| Game {
        window,
        pid,
        exe: file_name(&path).to_string(),
        name: profile(profiles, &path, true).map_or_else(|| title(&path), |p| p.name.clone()),
    })
}

/// The game in the window that the user looks at
pub fn in_front(cfg: &Capture, profiles: &[Profile]) -> Option<Game> {
    // SAFETY: no preconditions.
    check(unsafe { GetForegroundWindow() }, true, cfg, profiles)
}

pub fn find(cfg: &Capture, profiles: &[Profile]) -> Option<Game> {
    if let Some(g) = in_front(cfg, profiles) {
        return Some(g);
    }
    if cfg.extra_games.is_empty() {
        return None;
    }
    extern "system" fn each(h: HWND, l: LPARAM) -> BOOL {
        // SAFETY: `l` is the vector below, alive for the whole enumeration.
        unsafe { (*(l.0 as *mut Vec<HWND>)).push(h) };
        TRUE
    }
    let mut all: Vec<HWND> = vec![];
    // SAFETY: the callback only runs during this call.
    let _ = unsafe { EnumWindows(Some(each), LPARAM(&raw mut all as isize)) };
    all.into_iter().find_map(|h| check(h, false, cfg, profiles))
}

/// The screen with this name, else the main one
pub fn screen(name: &str) -> HMONITOR {
    extern "system" fn each(m: HMONITOR, _: HDC, _: *mut RECT, l: LPARAM) -> BOOL {
        // SAFETY: `l` is the vector below, alive for the whole enumeration.
        unsafe { (*(l.0 as *mut Vec<HMONITOR>)).push(m) };
        TRUE
    }
    let mut all: Vec<HMONITOR> = vec![];
    // SAFETY: the callback only runs during the first call, and each struct has its size set.
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(each), LPARAM(&raw mut all as isize));
        let named = all.into_iter().find(|m| {
            let mut i = MONITORINFOEXW::default();
            i.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
            GetMonitorInfoW(*m, (&raw mut i).cast()).as_bool() && String::from_utf16_lossy(&i.szDevice).trim_end_matches('\0') == name
        });
        named.unwrap_or_else(|| MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn supported_games_need_neither_a_store_folder_nor_an_imported_profile() {
        let mut cfg = Capture::default();
        for name in [
            r"D:\Games\Custom\VALORANT-Win64-Shipping.exe",
            "valorant-win64-shipping.EXE",
            "League of Legends.exe",
        ] {
            assert!(is_game(name, true, &cfg, &[]));
            assert!(!is_game(name, false, &cfg, &[]));
        }
        assert!(!is_game(r"D:\Games\VALORANT.exe", true, &cfg, &[]));
        assert!(!is_game("Other-Win64-Shipping.exe", true, &cfg, &[]));
        cfg.ignored_games.push("VALORANT-Win64-Shipping.exe".into());
        assert!(!is_game("valorant-win64-shipping.exe", true, &cfg, &[]));
    }

    #[test]
    fn folders_decide() {
        let c = Capture::default();
        let valorant = r"C:\Riot Games\VALORANT\live\ShooterGame\Binaries\Win64\VALORANT-Win64-Shipping.exe";
        assert!(is_game(valorant, true, &c, &[]));
        assert!(!is_game(valorant, false, &c, &[]));
        assert!(is_game(
            r"D:\SteamLibrary\steamapps\common\Counter-Strike Global Offensive\game\bin\win64\cs2.exe",
            true,
            &c,
            &[]
        ));
        for no in [
            r"C:\Riot Games\League of Legends\LeagueClientUx.exe",
            r"C:\Riot Games\Riot Client\UX\RiotClientUx.exe",
            r"C:\Program Files (x86)\Epic Games\Launcher\Portal\Binaries\Win64\EpicGamesLauncher.exe",
            r"C:\Program Files\Google\Chrome\Application\chrome.exe",
            r"D:\Steam\steamapps\common\wallpaper_engine\wallpaper64.exe",
            r"D:\Steam\steamapps\common\wallpaper_engine\bin\ui32.exe",
            r"D:\Steam\steamapps\common\Soundpad\Soundpad.exe",
            r"D:\Steam\steamapps\common\DSX\DSX.exe",
        ] {
            assert!(!is_game(no, true, &c, &[]), "{no}");
        }
    }

    #[test]
    fn user_lists_win() {
        let c = Capture {
            extra_games: vec!["My.exe".into()],
            ignored_games: vec!["CS2.exe".into()],
            ..Default::default()
        };
        assert!(is_game(r"C:\x\my.EXE", false, &c, &[]));
        let mine = Profile {
            folder: r"D:\Games\Mine".into(),
            ..Default::default()
        };
        assert!(is_game(r"D:\Games\Mine\play.exe", true, &c, &[mine]));
        assert!(!is_game(r"D:\steamapps\common\cs\cs2.exe", true, &c, &[]));
    }

    #[test]
    fn titles() {
        assert_eq!(title(r"C:\a\VALORANT-Win64-Shipping.exe"), "VALORANT");
        assert_eq!(title("cs2.exe"), "cs2");
    }
}
