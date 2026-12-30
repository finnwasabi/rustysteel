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

#[derive(Debug, PartialEq, Eq)]
enum Focus<T> {
    Game(T),
    Other,
    Excluded,
}

impl<T> Focus<T> {
    fn game(self) -> Option<T> {
        match self {
            Self::Game(g) => Some(g),
            _ => None,
        }
    }

    fn map<U>(self, f: impl FnOnce(T) -> U) -> Focus<U> {
        match self {
            Self::Game(g) => Focus::Game(f(g)),
            Self::Other => Focus::Other,
            Self::Excluded => Focus::Excluded,
        }
    }
}

fn check(window: HWND, in_front: bool, cfg: &Capture, profiles: &[Profile]) -> Focus<Game> {
    let mut r = RECT::default();
    let mut pid = 0;
    // SAFETY: a stale window handle only makes these calls fail.
    unsafe {
        if !IsWindowVisible(window).as_bool() || IsIconic(window).as_bool() || GetClientRect(window, &mut r).is_err() {
            return Focus::Other;
        }
        GetWindowThreadProcessId(window, Some(&mut pid));
    }
    let Some(path) = process_path(pid).filter(|_| pid != 0) else {
        return Focus::Other;
    };
    // An explicit exclusion must not become a desktop recording by accident.
    if listed(&cfg.ignored_games, file_name(&path)) {
        return Focus::Excluded;
    }
    if !is_game(&path, in_front, cfg, profiles) {
        return Focus::Other;
    }
    // Smaller windows are not suitable game capture targets. Do not start a
    // screen recording of a recognised game just because its window is small.
    if r.right < 640 || r.bottom < 360 {
        return Focus::Excluded;
    }
    Focus::Game(Game {
        window,
        pid,
        exe: file_name(&path).to_string(),
        name: profile(profiles, &path, true).map_or_else(|| title(&path), |p| p.name.clone()),
    })
}

fn foreground(cfg: &Capture, profiles: &[Profile]) -> Focus<Game> {
    // SAFETY: no preconditions.
    check(unsafe { GetForegroundWindow() }, true, cfg, profiles)
}

/// The game in the window that the user looks at
pub fn in_front(cfg: &Capture, profiles: &[Profile]) -> Option<Game> {
    foreground(cfg, profiles).game()
}

fn background(cfg: &Capture, profiles: &[Profile]) -> Option<Game> {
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
    all.into_iter().find_map(|h| check(h, false, cfg, profiles).game())
}

/// Only game-only recording may follow a background program. With desktop
/// recording enabled, the foreground decides which source is allowed.
#[derive(Debug, PartialEq, Eq)]
pub enum Selection<T> {
    Game(T),
    Desktop,
    Wait,
}

fn choose<T>(cfg: &Capture, foreground: Focus<T>, background: impl FnOnce() -> Option<T>) -> Selection<T> {
    if !cfg.active() {
        return Selection::Wait;
    }
    if let Focus::Game(g) = foreground {
        return if cfg.games { Selection::Game(g) } else { Selection::Wait };
    }
    if cfg.desktop {
        return if matches!(foreground, Focus::Excluded) {
            Selection::Wait
        } else {
            Selection::Desktop
        };
    }
    background().map_or(Selection::Wait, Selection::Game)
}

pub fn select(cfg: &Capture, profiles: &[Profile]) -> Selection<Game> {
    choose(cfg, foreground(cfg, profiles), || background(cfg, profiles))
}

/// The desktop source follows focus changes rather than the lifetime of a game.
/// A different window of the same game process doesn't require a restart.
fn focus_changed<T: PartialEq>(cfg: &Capture, recorded: Option<T>, foreground: Focus<T>) -> bool {
    if !cfg.desktop {
        return false;
    }
    match (recorded, choose(cfg, foreground, || None)) {
        (Some(current), Selection::Game(next)) => current != next,
        (None, Selection::Desktop) => false,
        _ => true,
    }
}

pub fn source_changed(cfg: &Capture, current: Option<&Game>, profiles: &[Profile]) -> bool {
    focus_changed(cfg, current.map(|g| g.pid), foreground(cfg, profiles).map(|g| g.pid))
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
    fn source_selection_respects_both_toggles_and_master_pause() {
        for enabled in [false, true] {
            for games in [false, true] {
                for desktop in [false, true] {
                    let cfg = Capture {
                        enabled,
                        games,
                        desktop,
                        ..Default::default()
                    };
                    assert_eq!(
                        choose(&cfg, Focus::Game(1), || panic!("foreground game has priority")),
                        if enabled && games { Selection::Game(1) } else { Selection::Wait }
                    );
                    assert_eq!(
                        choose(&cfg, Focus::Other, || Some(2)),
                        if !enabled {
                            Selection::Wait
                        } else if desktop {
                            Selection::Desktop
                        } else if games {
                            Selection::Game(2)
                        } else {
                            Selection::Wait
                        }
                    );
                    assert_eq!(
                        choose::<u32>(&cfg, Focus::Other, || None),
                        if enabled && desktop { Selection::Desktop } else { Selection::Wait }
                    );
                    assert_eq!(
                        choose(&cfg, Focus::Excluded, || Some(2)),
                        if enabled && games && !desktop {
                            Selection::Game(2)
                        } else {
                            Selection::Wait
                        }
                    );
                }
            }
        }
    }

    #[test]
    fn alt_tab_and_return_follow_the_foreground_only_with_desktop_enabled() {
        let cfg = Capture {
            desktop: true,
            ..Default::default()
        };
        // Valorant can remain running and be manually listed. The desktop still wins on Alt+Tab.
        assert!(focus_changed(&cfg, Some(1), Focus::Other));
        assert_eq!(choose(&cfg, Focus::Other, || Some(1)), Selection::Desktop);
        assert!(!focus_changed::<u32>(&cfg, None, Focus::Other));
        assert!(focus_changed(&cfg, None, Focus::Game(1)));
        assert_eq!(choose(&cfg, Focus::Game(1), || None), Selection::Game(1));
        assert!(!focus_changed(&cfg, Some(1), Focus::Game(1)));
        assert!(focus_changed(&cfg, Some(1), Focus::Game(2)));
        // Desktop-only must stop when a recognised game takes focus.
        let desktop_only = Capture { games: false, ..cfg.clone() };
        assert!(focus_changed(&desktop_only, None, Focus::Game(1)));
        assert_eq!(choose(&desktop_only, Focus::Game(1), || None), Selection::Wait);
        assert!(focus_changed::<u32>(&desktop_only, None, Focus::Excluded));
        assert_eq!(choose::<u32>(&desktop_only, Focus::Excluded, || None), Selection::Wait);
        // Game-only keeps the existing window capture on Alt+Tab, never the desktop.
        let game_only = Capture { desktop: false, ..cfg };
        assert!(!focus_changed(&game_only, Some(1), Focus::Other));
        assert_eq!(choose(&game_only, Focus::Other, || None::<u32>), Selection::Wait);
    }

    #[test]
    fn titles() {
        assert_eq!(title(r"C:\a\VALORANT-Win64-Shipping.exe"), "VALORANT");
        assert_eq!(title("cs2.exe"), "cs2");
    }
}
