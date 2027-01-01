//! Decides which window is a game, from the folder of its executable. Only the path is read, never the game itself.
use rustysteel_common::{
    config::Capture,
    games::{plain, profile, Game as Profile},
};
use windows::{
    core::{BOOL, PWSTR},
    Win32::{
        Foundation::{CloseHandle, HWND, LPARAM, POINT, RECT, TRUE},
        Graphics::Gdi::{
            ClientToScreen, EnumDisplayMonitors, GetMonitorInfoW, MonitorFromPoint, MonitorFromWindow, HDC, HMONITOR, MONITORINFO, MONITORINFOEXW,
            MONITOR_DEFAULTTONULL, MONITOR_DEFAULTTOPRIMARY,
        },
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
    /// A visible foreground window whose owning executable could not be read.
    Unknown,
    Excluded,
    SmallGame,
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
            Self::Unknown => Focus::Unknown,
            Self::Excluded => Focus::Excluded,
            Self::SmallGame => Focus::SmallGame,
        }
    }
}

/// The client area of a window that is there to be seen.
fn shown(window: HWND) -> Option<RECT> {
    let mut r = RECT::default();
    // SAFETY: a stale window handle only makes these calls fail.
    unsafe { (IsWindowVisible(window).as_bool() && !IsIconic(window).as_bool() && GetClientRect(window, &mut r).is_ok()).then_some(r) }
}

fn check(window: HWND, in_front: bool, cfg: &Capture, profiles: &[Profile]) -> Focus<Game> {
    let Some(r) = shown(window) else {
        return Focus::Other;
    };
    let pid = window_pid(window);
    let Some(path) = (pid != 0).then(|| process_path(pid)).flatten() else {
        return Focus::Unknown;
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
        return Focus::SmallGame;
    }
    Focus::Game(Game {
        window,
        pid,
        exe: file_name(&path).to_string(),
        name: profile(profiles, &path, true).map_or_else(|| title(&path), |p| p.name.clone()),
    })
}

fn window_pid(window: HWND) -> u32 {
    let mut pid = 0;
    // SAFETY: the output is initialized; stale window handles simply fail.
    unsafe {
        GetWindowThreadProcessId(window, Some(&mut pid));
    }
    pid
}

/// Desktop-only must distinguish games; mixed/explicit screen capture only
/// needs this check when there are explicit foreground exclusions.
fn needs_screen_classification(cfg: &Capture) -> bool {
    !cfg.games || !cfg.ignored_games.is_empty()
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

/// Only game-only recording may follow a background program. Both sources
/// enabled means a single continuous screen recording, never a second encoder.
#[derive(Debug, PartialEq, Eq)]
pub enum Selection<T> {
    Game(T),
    Desktop,
    Continuous,
    Wait,
}

fn choose<T>(cfg: &Capture, foreground: Focus<T>, background: impl FnOnce() -> Option<T>) -> Selection<T> {
    if !cfg.active() {
        return Selection::Wait;
    }
    if cfg.games && cfg.desktop {
        return if matches!(foreground, Focus::Excluded) || matches!(foreground, Focus::Unknown) && needs_screen_classification(cfg) {
            Selection::Wait
        } else {
            Selection::Continuous
        };
    }
    if let Focus::Game(g) = foreground {
        return if cfg.games { Selection::Game(g) } else { Selection::Wait };
    }
    if cfg.desktop {
        return if matches!(foreground, Focus::Excluded | Focus::SmallGame | Focus::Unknown) {
            Selection::Wait
        } else {
            Selection::Desktop
        };
    }
    background().map_or(Selection::Wait, Selection::Game)
}

pub fn select(cfg: &Capture, profiles: &[Profile]) -> Selection<Game> {
    let target = choose(cfg, foreground(cfg, profiles), || background(cfg, profiles));
    // If a specifically chosen screen is disconnected, wait for it. Never
    // record a different screen just because the user unplugged this one.
    screen_available(target, || !screen(&cfg.screen).0.is_null())
}

fn screen_available<T>(target: Selection<T>, connected: impl FnOnce() -> bool) -> Selection<T> {
    if matches!(target, Selection::Desktop | Selection::Continuous) && !connected() {
        Selection::Wait
    } else {
        target
    }
}

/// The desktop source follows focus changes rather than the lifetime of a game.
/// A different window of the same game process doesn't require a restart.
fn focus_changed<T: PartialEq>(cfg: &Capture, recorded: Option<T>, foreground: Focus<T>) -> bool {
    if !cfg.desktop {
        return false;
    }
    match (recorded, choose(cfg, foreground, || None)) {
        (Some(current), Selection::Game(next)) => current != next,
        (None, Selection::Desktop | Selection::Continuous) => false,
        _ => true,
    }
}

pub fn source_changed(cfg: &Capture, current: Option<&Game>, profiles: &[Profile]) -> bool {
    focus_changed(cfg, current.map(|g| g.pid), foreground(cfg, profiles).map(|g| g.pid))
}

/// The foreground game only contributes status and events if on this monitor.
fn on_screen(game: &Game, screen: HMONITOR) -> bool {
    // SAFETY: stale handles produce a null monitor.
    unsafe { MonitorFromWindow(game.window, MONITOR_DEFAULTTONULL) == screen }
}

pub fn screen_focus(cfg: &Capture, profiles: &[Profile], screen: HMONITOR) -> (bool, Option<Game>) {
    match foreground(cfg, profiles) {
        Focus::Excluded => (true, None),
        Focus::Unknown if needs_screen_classification(cfg) => (true, None),
        Focus::Game(g) if on_screen(&g, screen) => (false, Some(g)),
        _ => (false, None),
    }
}

fn fits_screen(client: RECT, screen: RECT) -> bool {
    client == screen && client.right > client.left && client.bottom > client.top
}

/// HUD OCR needs the whole captured picture to be the game.
pub fn fills_screen(game: &Game, screen: HMONITOR) -> bool {
    let mut client = RECT::default();
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: initialized buffers, stale handles fail.
    unsafe {
        if GetClientRect(game.window, &mut client).is_err() || !GetMonitorInfoW(screen, &mut info).as_bool() {
            return false;
        }
        let mut top = POINT {
            x: client.left,
            y: client.top,
        };
        let mut bottom = POINT {
            x: client.right,
            y: client.bottom,
        };
        if !ClientToScreen(game.window, &mut top).as_bool() || !ClientToScreen(game.window, &mut bottom).as_bool() {
            return false;
        }
        fits_screen(
            RECT {
                left: top.x,
                top: top.y,
                right: bottom.x,
                bottom: bottom.y,
            },
            info.rcMonitor,
        )
    }
}

/// Screen capture is guarded on each frame. The executable is read only when
/// its foreground HWND/PID identity changes or the previous lookup failed.
/// Screen capture still covers all visible content; exclusions concern foreground.
pub struct ScreenGuard(Option<(HWND, u32)>, bool);

impl ScreenGuard {
    pub fn new() -> Self {
        Self(None, false)
    }

    /// A hidden window blocks nothing and is not remembered as the answer for
    /// its program. An unknown visible program blocks while a policy needs its
    /// identity; do not cache the failed lookup as a successful allow.
    fn cached(&mut self, window: HWND, pid: u32, shown: bool, classify: impl FnOnce() -> Option<bool>) -> bool {
        if !shown {
            *self = Self::new();
            return false;
        }
        let identity = (window, pid);
        if self.0 == Some(identity) {
            return self.1;
        }
        *self = Self::new();
        if pid == 0 {
            return true;
        }
        let Some(blocked) = classify() else {
            return true;
        };
        self.0 = Some(identity);
        self.1 = blocked;
        blocked
    }

    /// Mixed or explicit full-screen capture blocks excluded programs. Desktop
    /// only also blocks known games, including ones too small for game capture.
    pub fn blocked(&mut self, cfg: &Capture, profiles: &[Profile]) -> bool {
        // Without an exclusion/recognition policy, identifying a foreground
        // process is unnecessary and a protected process must not stop recording.
        if !needs_screen_classification(cfg) {
            *self = Self::new();
            return false;
        }
        // SAFETY: no preconditions; stale handles fail below.
        let window = unsafe { GetForegroundWindow() };
        let pid = window_pid(window);
        // Query only the HWND's owning PID at capture FPS (not OpenProcess or
        // process path). A reused HWND with a different owner is not a cache hit.
        // A cached allowed foreground stays allowed even if hidden, as before.
        let visible = self.0 == Some((window, pid)) && !self.1 || shown(window).is_some();
        self.cached(window, pid, visible, || {
            process_path(pid).map(|path| screen_blocks_path(&path, cfg, profiles))
        })
    }
}

fn screen_blocks_path(path: &str, cfg: &Capture, profiles: &[Profile]) -> bool {
    listed(&cfg.ignored_games, file_name(path)) || (!cfg.games && is_game(path, true, cfg, profiles))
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
        named.unwrap_or_else(|| {
            if name.is_empty() {
                MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY)
            } else {
                HMONITOR::default()
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn screen_guard_reacts_to_fast_focus_changes_and_caches_unchanged_handles() {
        let mut guard = ScreenGuard::new();
        let (mut a, mut b) = (0u8, 0u8);
        let desktop = HWND((&raw mut a).cast());
        let game = HWND((&raw mut b).cast());
        assert!(!guard.cached(desktop, 1, true, || Some(false)));
        assert!(!guard.cached(desktop, 1, true, || panic!("no process lookup on repeated frames")));
        assert!(guard.cached(game, 2, true, || Some(true)));
        assert!(guard.cached(game, 2, true, || panic!("no repeated lookup")));
        assert!(!guard.cached(desktop, 1, true, || Some(false)));
    }

    #[test]
    fn screen_guard_ignores_a_window_only_while_it_is_not_shown() {
        let mut guard = ScreenGuard::new();
        let mut a = 0u8;
        let game = HWND((&raw mut a).cast());
        // In front before it is visible: no lookup, and no answer that would stay when it appears.
        assert!(!guard.cached(game, 2, false, || panic!("no lookup for a hidden window")));
        assert!(!guard.cached(game, 2, false, || panic!("no lookup for a hidden window")));
        assert!(guard.cached(game, 2, true, || Some(true)));
        assert!(guard.cached(game, 2, true, || panic!("no repeated lookup")));
        // Minimized and restored
        assert!(!guard.cached(game, 2, false, || panic!("no lookup for a minimized window")));
        assert!(guard.cached(game, 2, true, || Some(true)));
        assert!(shown(HWND::default()).is_none());
        assert!(ScreenGuard::new().0.is_none());
    }

    #[test]
    fn screen_guard_blocks_unknown_processes_and_retries_their_identity() {
        let mut guard = ScreenGuard::new();
        let mut a = 0u8;
        let window = HWND((&raw mut a).cast());
        // OpenProcess/QueryFullProcessImageNameW can fail for a visible window.
        // An excluded program must not be cached as allowed during that failure.
        assert!(guard.cached(window, 1, true, || None));
        assert!(guard.0.is_none());
        assert!(guard.cached(window, 1, true, || Some(true)));
        assert!(guard.cached(window, 1, true, || panic!("known excluded identity is cached")));
        // An allowed HWND can be reused by a different, excluded process.
        assert!(!guard.cached(window, 2, true, || Some(false)));
        assert!(!guard.cached(window, 2, true, || panic!("no repeated executable lookup")));
        assert!(guard.cached(window, 3, true, || Some(true)));
        // Failed PID read invalidates the old answer, without opening PID 0.
        assert!(guard.cached(window, 0, true, || panic!("no lookup for PID 0")));
        assert!(guard.0.is_none());
        assert!(!guard.cached(window, 4, true, || Some(false)));
        // Null/hidden foreground windows preserve existing all-screen behavior.
        assert!(!guard.cached(HWND::default(), 0, false, || panic!("no lookup for hidden window")));
        assert!(guard.0.is_none());
    }

    #[test]
    fn unidentified_foreground_waits_only_when_screen_policy_requires_it() {
        let mut cfg = Capture {
            enabled: true,
            games: true,
            desktop: true,
            ignored_games: vec!["private.exe".into()],
            ..Default::default()
        };
        assert!(needs_screen_classification(&cfg));
        assert_eq!(choose::<u32>(&cfg, Focus::Unknown, || None), Selection::Wait);
        assert!(focus_changed::<u32>(&cfg, None, Focus::Unknown));
        assert_eq!(choose::<u32>(&cfg, Focus::Other, || None), Selection::Continuous);
        cfg.ignored_games.clear();
        assert!(!needs_screen_classification(&cfg));
        assert_eq!(choose::<u32>(&cfg, Focus::Unknown, || None), Selection::Continuous);
        assert!(!focus_changed::<u32>(&cfg, None, Focus::Unknown));
        cfg.games = false;
        assert!(needs_screen_classification(&cfg));
        assert_eq!(choose::<u32>(&cfg, Focus::Unknown, || None), Selection::Wait);
        assert_eq!(choose::<u32>(&cfg, Focus::Other, || None), Selection::Desktop);
        cfg.games = true;
        cfg.desktop = false;
        // Game-only can still capture an independently identified background game; never the unknown foreground.
        assert_eq!(choose(&cfg, Focus::Unknown, || Some(42)), Selection::Game(42));
    }

    #[test]
    fn desktop_only_blocks_recognized_games_but_mixed_only_blocks_exclusions() {
        let mut cfg = Capture {
            desktop: true,
            games: false,
            ..Capture::default()
        };
        let game = r"C:\Games\VALORANT-Win64-Shipping.exe";
        let plain = r"C:\Tools\editor.exe";
        assert!(screen_blocks_path(game, &cfg, &[]));
        assert!(!screen_blocks_path(plain, &cfg, &[]));
        cfg.games = true;
        assert!(!screen_blocks_path(game, &cfg, &[]));
        cfg.ignored_games.push("editor.exe".into());
        assert!(screen_blocks_path(plain, &cfg, &[]));
        cfg.games = false;
        assert!(screen_blocks_path(plain, &cfg, &[]));
    }

    #[test]
    fn screen_recording_waits_for_the_chosen_monitor_but_games_are_unaffected() {
        assert_eq!(screen_available::<u32>(Selection::Continuous, || false), Selection::Wait);
        assert_eq!(screen_available::<u32>(Selection::Desktop, || false), Selection::Wait);
        assert_eq!(screen_available::<u32>(Selection::Continuous, || true), Selection::Continuous);
        assert_eq!(
            screen_available(Selection::Game(42), || panic!("game doesn't need a selected screen")),
            Selection::Game(42)
        );
        // A name that cannot possibly be a Windows display name must not
        // resolve to the primary display even on a machine with one.
        assert!(screen("RustySteel test, nonexistent monitor").0.is_null());
        // Empty explicitly means the primary monitor. A headless CI machine
        // has none, so both calls may return the null handle.
        // SAFETY: MonitorFromPoint accepts any initialized POINT, including the origin.
        let primary = unsafe { MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY) };
        assert_eq!(screen(""), primary);
    }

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
                        if !enabled || !games {
                            Selection::Wait
                        } else if desktop {
                            Selection::Continuous
                        } else {
                            Selection::Game(1)
                        }
                    );
                    assert_eq!(
                        choose(&cfg, Focus::Other, || Some(2)),
                        if !enabled {
                            Selection::Wait
                        } else if games && desktop {
                            Selection::Continuous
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
                        if enabled && games && desktop {
                            Selection::Continuous
                        } else if enabled && desktop {
                            Selection::Desktop
                        } else {
                            Selection::Wait
                        }
                    );
                    assert_eq!(
                        choose(&cfg, Focus::Excluded, || Some(2)),
                        if enabled && games && !desktop {
                            Selection::Game(2)
                        } else {
                            Selection::Wait
                        }
                    );
                    assert_eq!(
                        choose::<u32>(&cfg, Focus::SmallGame, || None),
                        if enabled && games && desktop {
                            Selection::Continuous
                        } else {
                            Selection::Wait
                        }
                    );
                }
            }
        }
    }

    #[test]
    fn mixed_screen_does_not_restart_on_alt_tab_or_return() {
        let cfg = Capture {
            desktop: true,
            ..Default::default()
        };
        assert_eq!(choose(&cfg, Focus::Game(1), || None), Selection::Continuous);
        assert_eq!(choose(&cfg, Focus::Other, || Some(1)), Selection::Continuous);
        assert!(!focus_changed::<u32>(&cfg, None, Focus::Other));
        assert!(!focus_changed(&cfg, None, Focus::Game(1)));
        assert!(!focus_changed(&cfg, None, Focus::Game(2)));
        assert!(!focus_changed::<u32>(&cfg, None, Focus::SmallGame));
        assert!(focus_changed::<u32>(&cfg, None, Focus::Excluded));
        let desktop_only = Capture { games: false, ..cfg.clone() };
        assert!(focus_changed(&desktop_only, None, Focus::Game(1)));
        assert!(focus_changed::<u32>(&desktop_only, None, Focus::SmallGame));
        assert!(focus_changed::<u32>(&desktop_only, None, Focus::Excluded));
        let game_only = Capture { desktop: false, ..cfg };
        assert!(!focus_changed(&game_only, Some(1), Focus::Other));
        assert_eq!(choose(&game_only, Focus::Other, || None::<u32>), Selection::Wait);
    }

    #[test]
    fn valorant_ocr_needs_the_whole_selected_monitor() {
        let r = |left, top, right, bottom| RECT { left, top, right, bottom };
        let screen = r(-2560, 0, 0, 1440);
        assert!(fits_screen(screen, screen));
        assert!(!fits_screen(r(-2400, 0, 0, 1440), screen));
        assert!(!fits_screen(r(0, 0, 2560, 1440), screen));
        assert!(!fits_screen(r(0, 0, 0, 0), r(0, 0, 0, 0)));
    }

    #[test]
    fn titles() {
        assert_eq!(title(r"C:\a\VALORANT-Win64-Shipping.exe"), "VALORANT");
        assert_eq!(title("cs2.exe"), "cs2");
    }
}
