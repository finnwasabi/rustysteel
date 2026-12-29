//! Which game a program belongs to, and the preset that goes with it.
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Game {
    pub name: String,
    /// Full path of the program, which also tells the games apart
    pub exe: String,
    /// Everything in here belongs to the game, except for the launchers. Empty means only `exe` does.
    pub folder: String,
    pub launchers: Vec<String>,
    /// Id of the preset for the Game channel. Empty changes nothing.
    pub preset: String,
    /// Chooses this game's preset by hand. Empty means none.
    pub key: String,
}

/// SteelSeries GG writes `c:/games/riotgames/x.exe` for `C:\Games\Riot Games\x.exe`, so none of that may count.
pub fn plain(path: &str) -> String {
    path.chars()
        .filter(|c| !c.is_whitespace())
        .map(|c| if c == '/' { '\\' } else { c })
        .collect::<String>()
        .to_lowercase()
}

fn new_version(a: &str, b: &str) -> bool {
    let hash = |s: &str| s.len() >= 8 && s.bytes().all(|c| c.is_ascii_hexdigit());
    fn number(s: &str) -> bool {
        s.contains('.') && s.split('.').all(|n| !n.is_empty() && n.bytes().all(|c| c.is_ascii_digit()))
    }
    // Store folders keep the name and everything after the version, including the publisher.
    fn store(folder: &str) -> Option<(&str, &str)> {
        let (name, tail) = folder.split_once('_')?;
        let (version, rest) = tail.split_once('_')?;
        (!name.is_empty() && number(version) && !rest.is_empty()).then_some((name, rest))
    }

    if let Some(id) = store(a) {
        return store(b) == Some(id);
    }
    if let (Some(x), Some(y)) = (a.strip_prefix("version-"), b.strip_prefix("version-")) {
        return hash(x) && hash(y);
    }
    if let (Some(x), Some(y)) = (a.strip_prefix("app-"), b.strip_prefix("app-")) {
        return number(x) && number(y);
    }
    false
}

/// An exact path always wins. Only follow an update if it points to one profile.
pub fn profile<'a>(games: &'a [Game], path: &str, foreground: bool) -> Option<&'a Game> {
    let running = plain(path);
    let mut fallback = None;
    let mut ambiguous = false;
    for game in games.iter().filter(|g| !g.exe.is_empty()) {
        let saved = plain(&game.exe);
        if saved == running {
            return Some(game);
        }
        if !ambiguous && Game::same_exe(&saved, &running) {
            ambiguous = fallback.replace(game).is_some();
        }
    }
    if ambiguous {
        return None;
    }
    if foreground && fallback.is_none() {
        return games.iter().find(|g| g.in_folder(path));
    }
    fallback
}

impl Game {
    pub fn is_exe(&self, path: &str) -> bool {
        !self.exe.is_empty() && Self::same_exe(&plain(&self.exe), &plain(path))
    }

    fn same_exe(saved: &str, running: &str) -> bool {
        let (mut a, mut b) = (saved.split('\\'), running.split('\\'));
        if a.next_back() != b.next_back() {
            return false;
        }
        loop {
            match (a.next(), b.next()) {
                (Some(x), Some(y)) if x == y => continue,
                (Some(x), Some(y)) => return new_version(x, y) && a.eq(b),
                (None, None) => return true,
                _ => return false,
            }
        }
    }

    pub fn is_launcher(&self, path: &str) -> bool {
        let path = plain(path);
        self.launchers.iter().any(|l| path.ends_with(&format!("\\{}", plain(l))))
    }

    /// For the program whose window is in front. Many games start one program and then play in another.
    pub fn owns(&self, path: &str) -> bool {
        self.is_exe(path) || self.in_folder(path)
    }

    fn in_folder(&self, path: &str) -> bool {
        let folder = plain(&self.folder);
        !folder.is_empty() && plain(path).starts_with(&format!("{}\\", folder.trim_end_matches('\\'))) && !self.is_launcher(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn game(exe: &str) -> Game {
        Game {
            exe: exe.into(),
            ..Game::default()
        }
    }

    #[test]
    fn exact_paths_win_in_either_order() {
        let mut games = [game("c:/games/app-1.0/game.exe"), game("c:/games/app-2.0/game.exe")];
        for foreground in [false, true] {
            for _ in 0..2 {
                let found = profile(&games, r"C:\Games\App-2.0\Game.exe", foreground);
                assert_eq!(found.map(|g| g.exe.as_str()), Some("c:/games/app-2.0/game.exe"));
                games.reverse();
            }
        }
    }

    #[test]
    fn only_one_profile_can_follow_an_update() {
        let games = [game("c:/games/app-1.0/game.exe"), game("c:/games/app-2.0/game.exe")];
        let path = "c:/games/app-3.0/game.exe";
        for foreground in [false, true] {
            assert_eq!(profile(&games, path, foreground), None);
            assert_eq!(profile(&games[..1], path, foreground), Some(&games[0]));
        }
    }

    #[test]
    fn a_folder_cannot_override_or_break_a_tie_between_executables() {
        let mut folder = game("c:/games/other.exe");
        folder.folder = "c:/games".into();
        let games = [folder, game("c:/games/app-1.0/game.exe"), game("c:/games/app-2.0/game.exe")];
        assert_eq!(profile(&games, &games[2].exe, true), Some(&games[2]));
        assert_eq!(profile(&games, "c:/games/app-3.0/game.exe", true), None);
        assert_eq!(profile(&games, "c:/games/helper.exe", true), Some(&games[0]));
        assert_eq!(profile(&games, "c:/games/helper.exe", false), None);
    }

    #[test]
    fn an_update_can_change_one_folder() {
        assert!(game("c:/version-1234abcd/bin/game.exe").is_exe(r"C:\version-ABCD56789\bin\Game.exe"));
        assert!(game("c:/games/app-1.2/game.exe").is_exe("c:/games/app-2.0.1/game.exe"));
        assert!(game("c:/game_1.0_x64__pub/game.exe").is_exe("c:/game_1.1_x64__pub/game.exe"));
    }

    #[test]
    fn the_same_file_name_does_not_make_it_the_same_game() {
        assert!(!game("c:/League of Legends/game.exe").is_exe("c:/League of Legends 2/game.exe"));
        let store = game("c:/game_1.0_x64__pub/game.exe");
        assert!(!store.is_exe("c:/other_1.1_x64__pub/game.exe"));
        assert!(!store.is_exe("c:/game_1.1_x64__other/game.exe"));
        let app = game("c:/app-1.0/game.exe");
        assert!(!app.is_exe("c:/app-1.1/other.exe"));
        assert!(!app.is_exe("d:/app-1.1/game.exe"));
        assert!(!app.is_exe("c:/app-beta/game.exe"));
        assert!(!app.is_exe("c:/app-1.1/bin/game.exe"));
        assert!(!game("c:/app-1.0/app-1.0/game.exe").is_exe("c:/app-1.1/app-1.1/game.exe"));
    }

    #[test]
    fn the_client_of_a_game_is_not_the_game() {
        let lol = Game {
            exe: "c:/games/riotgames/leagueoflegends/game/leagueoflegends.exe".into(),
            folder: "c:/games/riotgames/leagueoflegends/".into(),
            launchers: vec!["LeagueClient.exe".into(), "LeagueClientUx.exe".into()],
            ..Game::default()
        };
        let folder = r"C:\Games\Riot Games\League of Legends";
        assert!(lol.is_exe(&format!(r"{folder}\Game\League of Legends.exe")));
        assert!(lol.owns(&format!(r"{folder}\Game\Other.exe")));
        assert!(!lol.owns(&format!(r"{folder}\LeagueClientUx.exe")));
        assert!(!lol.owns(r"C:\Games\Riot Games\League of Legends 2\Game.exe"));
        assert!(!lol.owns(r"C:\Games\Riot Games\VALORANT\live\VALORANT.exe"));
        assert!(!Game::default().owns("") && !Game::default().owns(r"C:\a.exe"));
    }
}
