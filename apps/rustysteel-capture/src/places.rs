//! Where the programs play, which decides what each track records so that everything is in a clip once.
use crate::audio::{self, Source};
use rustysteel_audio::device::{self, Com};
use rustysteel_common::{config::Capture, log};
use std::{
    sync::{
        atomic::{AtomicBool, Ordering::Relaxed},
        Arc,
    },
    time::Duration,
};

const GAME: u32 = 1;
const CHAT: u32 = 3;
const MEDIA: u32 = 4;
const AUX: u32 = 5;
/// Stands for every device that is no channel
const REAL: u32 = 0;
/// Between two looks. Each one costs a few milliseconds.
const PAUSE: Duration = Duration::from_secs(5);

/// Names of the tracks and of the devices of the channels
const fn channel(n: u32) -> (&'static str, &'static str) {
    match n {
        GAME => ("Game", "SteelSeries Sonar - Gaming"),
        CHAT => ("Chat", "SteelSeries Sonar - Chat"),
        MEDIA => ("Media", "SteelSeries Sonar - Media"),
        _ => ("Aux", "SteelSeries Sonar - Aux"),
    }
}

/// What Windows said last. A program that makes no sound now is where it was before.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Places {
    /// Programs play on a channel when nobody told them otherwise.
    channels: bool,
    chat: Option<u32>,
    game: Option<u32>,
}

impl Places {
    fn look(self, cfg: &Capture, game: Option<u32>) -> windows::core::Result<Self> {
        let _com = Com::new()?;
        let (all, default) = (device::list()?, device::default()?);
        let number = |d: &device::Device| {
            let on = |n: &u32| d.is_virtual() && d.name == channel(*n).1;
            [GAME, CHAT, MEDIA, AUX].into_iter().find(on).unwrap_or(REAL)
        };
        let (mut chat, mut played) = (vec![], vec![]);
        for d in &all {
            // A device can go while it is being asked.
            for (pid, _) in device::sessions(&d.id).unwrap_or_default().into_iter().filter(|s| s.1) {
                if game == Some(pid) {
                    played.push(number(d));
                } else if device::program(pid).is_some_and(|p| cfg.chat_apps.iter().any(|c| c.eq_ignore_ascii_case(&p))) {
                    chat.push(number(d));
                }
            }
        }
        let place = |now: &[u32], before: Option<u32>| before.filter(|b| now.contains(b)).or(now.first().copied()).or(before);
        Ok(Self {
            channels: all.iter().any(|d| d.id == default && d.is_virtual()),
            chat: place(&chat, self.chat),
            game: place(&played, self.game),
        })
    }

    /// The tracks beside the microphone. `game` is the process that is played. Their number and names stay the same while it is.
    fn tracks(&self, cfg: &Capture, game: Option<u32>) -> Vec<(&'static str, Source)> {
        let whole = |n: u32| Source::Channel(channel(n).1);
        let chat = Source::Named(cfg.chat_apps.clone());
        let sources = match game {
            // What is recorded by its channel must not be recorded by its program as well.
            Some(pid) if cfg.media => {
                let apart = |n| if self.game == Some(n) { Source::Nothing } else { whole(n) };
                let chat = if matches!(self.chat, Some(MEDIA | AUX)) { Source::Nothing } else { chat };
                vec![Source::Process(pid), chat, apart(MEDIA), apart(AUX)]
            }
            Some(pid) => vec![Source::Process(pid), chat],
            // The programs play into the channels, and a mixer plays that again. All of what is heard would have both.
            None if self.channels => {
                let chat = if self.chat == Some(REAL) { chat } else { whole(CHAT) };
                vec![whole(GAME), chat, whole(MEDIA), whole(AUX)]
            }
            None => {
                // On a channel it is heard through the mixer already.
                let chat = if matches!(self.chat, None | Some(REAL)) { chat } else { Source::Nothing };
                vec![Source::Rest(cfg.chat_apps.clone()), chat, Source::Nothing, Source::Nothing]
            }
        };
        [GAME, CHAT, MEDIA, AUX].map(|n| channel(n).0).into_iter().zip(sources).collect()
    }
}

/// The tracks of a clip beside the microphone. Each goes on with the right source when a program moves to another device.
pub fn follow(cfg: &Capture, game: Option<u32>, stop: &Arc<AtomicBool>) -> Vec<(&'static str, audio::Shared)> {
    let look = move |cfg: &Capture, before: Places| before.look(cfg, game).unwrap_or(before);
    let mut now = look(cfg, Places::default());
    let all: Vec<_> = now.tracks(cfg, game).into_iter().map(|(name, s)| (name, audio::shared(s))).collect();
    let (cfg, stop, shared) = (cfg.clone(), stop.clone(), all.clone());
    crate::named("places", move || {
        while !stop.load(Relaxed) {
            std::thread::park_timeout(PAUSE);
            let next = look(&cfg, now);
            if next == now {
                continue;
            }
            log!("programs play elsewhere now: {next:?}");
            now = next;
            for ((_, to), (_, source)) in shared.iter().zip(now.tracks(&cfg, game)) {
                *to.lock().unwrap_or_else(|e| e.into_inner()) = source;
            }
        }
    });
    all
}

#[cfg(test)]
mod tests {
    use super::*;
    use Source::{Channel, Named, Nothing, Process, Rest};

    #[test]
    fn no_sound_is_on_two_tracks() {
        let cfg = Capture {
            chat_apps: vec!["Discord.exe".into()],
            media: true,
            ..Capture::default()
        };
        let named = || Named(cfg.chat_apps.clone());
        let is = |channels, chat, played, game: Option<u32>, wanted: [Source; 4]| {
            let p = Places {
                channels,
                chat,
                game: played,
            };
            let all = p.tracks(&cfg, game);
            assert_eq!(all.iter().map(|t| t.0).collect::<Vec<_>>(), ["Game", "Chat", "Media", "Aux"]);
            assert_eq!(all.into_iter().map(|t| t.1).collect::<Vec<_>>(), wanted, "{p:?}");
        };
        let on = |n: u32| Channel(channel(n).1);
        for channels in [true, false] {
            for chat in [None, Some(REAL), Some(GAME), Some(CHAT)] {
                is(channels, chat, Some(GAME), Some(7), [Process(7), named(), on(MEDIA), on(AUX)]);
            }
        }
        is(true, Some(AUX), Some(MEDIA), Some(7), [Process(7), Nothing, Nothing, on(AUX)]);
        // The desktop
        is(true, None, None, None, [GAME, CHAT, MEDIA, AUX].map(on));
        is(true, Some(REAL), None, None, [on(GAME), named(), on(MEDIA), on(AUX)]);
        let rest = || Rest(cfg.chat_apps.clone());
        is(false, Some(REAL), None, None, [rest(), named(), Nothing, Nothing]);
        is(false, Some(CHAT), None, None, [rest(), Nothing, Nothing, Nothing]);
        // Without them the other channels are not asked for.
        let less = Capture { media: false, ..cfg.clone() };
        let p = Places {
            channels: true,
            chat: Some(MEDIA),
            game: None,
        };
        assert_eq!(p.tracks(&less, Some(7)), [("Game", Process(7)), ("Chat", named())]);
    }

    #[test]
    #[ignore = "asks this PC"]
    fn finds_what_plays_here() {
        let cfg = Capture::default();
        let t = std::time::Instant::now();
        let p = Places::default().look(&cfg, None).unwrap();
        println!("{p:?} after {:?}", t.elapsed());
    }
}
