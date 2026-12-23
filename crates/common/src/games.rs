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

impl Game {
    pub fn is_exe(&self, path: &str) -> bool {
        !self.exe.is_empty() && plain(&self.exe) == plain(path)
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
