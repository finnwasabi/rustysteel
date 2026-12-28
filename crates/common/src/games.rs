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

impl Game {
    pub fn is_exe(&self, path: &str) -> bool {
        if self.exe.is_empty() {
            return false;
        }
        let (saved, running) = (plain(&self.exe), plain(path));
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
        let folder = plain(&self.folder);
        let inside = || !folder.is_empty() && plain(path).starts_with(&format!("{}\\", folder.trim_end_matches('\\')));
        self.is_exe(path) || (inside() && !self.is_launcher(path))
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
