//! The hotkeys in the settings: whether each can be read, and whether two things want the same one.
use rustysteel_common::{
    config::{Channel, Config},
    hotkey,
};
use std::io;

/// Every hotkey, with what it is for
fn all(c: &mut Config) -> Vec<(String, &mut String)> {
    fn channel<'a>(name: &str, c: &'a mut Channel) -> [(String, &'a mut String); 5] {
        [
            (format!("{name} volume up"), &mut c.up),
            (format!("{name} volume down"), &mut c.down),
            (format!("{name} mute"), &mut c.mute),
            (format!("{name} next device"), &mut c.next_output),
            (format!("{name} previous device"), &mut c.previous_output),
        ]
    }
    let (r, s) = (&mut c.capture, &mut c.sound);
    let mut keys: Vec<_> = [
        ("saving a clip", &mut r.save_hotkey),
        ("recording on or off", &mut r.hotkey),
        ("the desktop on or off", &mut r.desktop_hotkey),
        ("the microphone in clips", &mut r.mic_hotkey),
        ("Master volume up", &mut s.master_up),
        ("Master volume down", &mut s.master_down),
        ("Master mute", &mut s.master_mute),
        ("the next device", &mut s.next_output),
        ("the previous device", &mut s.previous_output),
    ]
    .into_iter()
    .map(|(what, key)| (what.to_string(), key))
    .collect();
    for (name, c) in [
        ("Game", &mut s.game),
        ("Mic", &mut s.mic),
        ("Chat", &mut s.chat),
        ("Media", &mut s.media),
        ("Aux", &mut s.aux),
    ] {
        keys.extend(channel(name, c));
    }
    keys.push(("the voice changer".into(), &mut s.voice.key));
    keys.push(("stopping all sounds".into(), &mut c.board.stop_key));
    keys.extend(c.board.sounds.iter_mut().map(|n| (format!("the sound {}", n.name), &mut n.key)));
    keys.push(("the desktop preset".into(), &mut s.profiles.desktop_key));
    keys.extend(s.profiles.games.iter_mut().map(|g| (format!("the preset of {}", g.name), &mut g.key)));
    keys
}

/// `Ctrl+Alt+S` and `alt + ctrl + s` are one key.
fn same(a: &str, b: &str) -> bool {
    hotkey::parse(a).is_some_and(|k| hotkey::parse(b) == Some(k))
}

/// Refuses keys that cannot be read, and one key for two things. What was in the settings already is let through, or an old
/// file would make every other setting impossible to save.
pub fn check(old: &Config, new: &Config) -> io::Result<()> {
    let (mut old, mut new) = (old.clone(), new.clone());
    let (old, new) = (all(&mut old), all(&mut new));
    for (_, key) in new.iter().filter(|k| !k.1.is_empty()) {
        if hotkey::parse(key).is_none() && !old.iter().any(|k| k.1 == *key) {
            return Err(io::Error::other(format!("not a hotkey: {key}")));
        }
        let uses: Vec<_> = new.iter().filter(|k| same(k.1, key)).map(|k| k.0.as_str()).collect();
        if uses.len() > old.iter().filter(|k| same(k.1, key)).count().max(1) {
            return Err(io::Error::other(format!("{key} cannot be the key for {}", uses.join(" and for "))));
        }
    }
    Ok(())
}

/// Drops the keys that came in from elsewhere where another thing has the same one, so that the rest can be saved.
pub fn settle(old: &Config, new: &mut Config) {
    let mut old = old.clone();
    let old = all(&mut old);
    let mut new = all(new);
    for i in (0..new.len()).rev() {
        let came = old.get(i).is_none_or(|o| o.1 != new[i].1);
        if came && new.iter().enumerate().any(|(j, k)| j != i && same(k.1, new[i].1)) {
            new[i].1.clear();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustysteel_common::games::Game;

    #[test]
    fn one_key_is_for_one_thing() {
        let old = Config::default();
        let mut new = old.clone();
        new.sound.mic.mute = "alt + s".into();
        let e = check(&old, &new).unwrap_err().to_string();
        assert!(e.contains("saving a clip") && e.contains("Mic mute"), "{e}");
        new.capture.save_hotkey = "Alt+F9".into(); // both at once is fine
        check(&old, &new).unwrap();
        new.capture.mic_hotkey = "Alt+Foo".into();
        assert!(check(&old, &new).is_err());
    }

    #[test]
    fn an_old_file_with_two_of_a_kind_can_still_be_changed() {
        let mut old = Config::default();
        old.sound.chat.mute = "Alt+S".into();
        old.capture.hotkey = "nonsense".into();
        let mut new = old.clone();
        new.general.theme = "dark".into();
        check(&old, &new).unwrap();
        new.sound.media.mute = "Alt+S".into(); // but not a third one
        assert!(check(&old, &new).is_err());
        new.sound.media.mute.clear();
        new.sound.chat.mute.clear();
        check(&old, &new).unwrap();
        assert!(check(&new, &old).is_err());
    }

    #[test]
    fn keys_from_elsewhere_give_way() {
        let old = Config::default();
        let mut new = old.clone();
        new.sound.game.mute = "Alt+S".into();
        new.sound.chat.mute = "F9".into();
        new.sound.media.mute = "F9".into();
        new.sound.profiles.games = vec![Game {
            key: "F8".into(),
            ..Game::default()
        }];
        settle(&old, &mut new);
        let s = &new.sound;
        assert_eq!((s.game.mute.as_str(), s.chat.mute.as_str(), s.media.mute.as_str()), ("", "F9", ""));
        assert_eq!((new.capture.save_hotkey.as_str(), s.profiles.games[0].key.as_str()), ("Alt+S", "F8"));
        check(&old, &new).unwrap();
    }
}
