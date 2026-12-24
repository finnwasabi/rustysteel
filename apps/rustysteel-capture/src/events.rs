//! What can happen in a game that is worth a clip, and the clip that comes of it.
use crate::clock::SECOND;
use rustysteel_common::{clips::Mark, config::AutoClip};
use std::collections::VecDeque;

/// How much is kept before and after what happened
const BEFORE: i64 = 10 * SECOND;
const AFTER: i64 = 5 * SECOND;
/// Room that a clip gets at least, however short the clips are that a key saves
pub const LEAST: i64 = BEFORE + AFTER;
/// Things that follow each other this quickly share a clip.
const JOIN: i64 = 8 * SECOND;
/// The picture has to be kept this much longer than a clip, because a clip is written when nothing more came.
pub const WAIT: i64 = JOIN + 2 * SECOND;

/// Later ones are worth more, and give the clip its name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    /// The player's own. No rule clips it, it is only marked.
    Death,
    RoundWon,
    Kill,
    Headshot,
    LowHealth,
    Victory,
    /// By the size: from two in League of Legends, three or four in a round of VALORANT
    Kills(u8),
    Steal(&'static str),
    Clutch,
    Ace,
}

impl Kind {
    /// For the note of a clip. The page knows these.
    fn id(self) -> &'static str {
        match self {
            Self::Death => "death",
            Self::RoundWon => "round",
            Self::Kill => "kill",
            Self::Headshot => "headshot",
            Self::LowHealth => "low_health",
            Self::Victory => "victory",
            Self::Kills(_) => "kills",
            Self::Steal(_) => "steal",
            Self::Clutch => "clutch",
            Self::Ace => "ace",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Title {
    Valorant,
    League,
}

impl Title {
    pub fn of(exe: &str) -> Option<Self> {
        match exe.to_ascii_lowercase().as_str() {
            "valorant-win64-shipping.exe" => Some(Self::Valorant),
            "league of legends.exe" => Some(Self::League),
            _ => None,
        }
    }

    /// The name of the switch in the settings
    fn rule(self, kind: Kind) -> &'static str {
        match (self, kind) {
            (Self::Valorant, Kind::Ace) => "valorant_ace",
            (Self::Valorant, Kind::Clutch) => "valorant_clutch",
            (Self::Valorant, Kind::Kills(_)) => "valorant_three_kills",
            (Self::Valorant, Kind::Headshot) => "valorant_headshot",
            (Self::Valorant, Kind::Kill) => "valorant_kill",
            (Self::Valorant, Kind::RoundWon) => "valorant_round",
            (Self::League, Kind::Kills(_)) => "league_multikill",
            (Self::League, Kind::Steal(_)) => "league_steal",
            (Self::League, Kind::LowHealth) => "league_low_health",
            (Self::League, Kind::Kill) => "league_kill",
            (Self::League, Kind::Victory) => "league_win",
            _ => "",
        }
    }

    fn name(self, kind: Kind) -> String {
        match (self, kind) {
            (Self::Valorant, Kind::Kills(n)) => format!("{n} kills"),
            (_, Kind::Kills(n)) => ["Double kill", "Triple kill", "Quadra kill", "Penta kill"][(n.clamp(2, 5) - 2) as usize].into(),
            (_, Kind::Steal(what)) => format!("{what} steal"),
            (_, Kind::LowHealth) => "Low health kill".into(),
            (_, Kind::RoundWon) => "Round won".into(),
            (_, other) => format!("{other:?}"),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Event {
    pub kind: Kind,
    /// When it began, such as the first of three kills
    pub start: i64,
    pub time: i64,
}

impl Event {
    pub fn new(kind: Kind, time: i64) -> Self {
        Self { kind, start: time, time }
    }
    pub fn since(kind: Kind, start: i64, time: i64) -> Self {
        Self { kind, start, time }
    }
}

/// What happened lately, so that every clip can say what is in it, whoever asked for it
pub struct Recent {
    title: Title,
    all: VecDeque<Event>,
    keep: i64,
}

impl Recent {
    /// `keep` has to be longer than the picture is kept, because a clip is asked about when it is written.
    pub fn new(title: Title, keep: i64) -> Self {
        Self {
            title,
            all: VecDeque::new(),
            keep,
        }
    }

    pub fn add(&mut self, e: Event) {
        while self.all.front().is_some_and(|old| e.time - old.time > self.keep) {
            self.all.pop_front();
        }
        self.all.push_back(e);
    }

    /// Everything from `start` up to, but not including, `end`, oldest first
    fn within(&self, start: i64, end: i64) -> impl Iterator<Item = &Event> {
        self.all.iter().filter(move |e| (start..end).contains(&e.time))
    }

    /// The same for the user, with times from `start` on. A kill is left out when there is more to say about it.
    pub fn marks(&self, start: i64, end: i64) -> Vec<Mark> {
        let more = |k: Kind| matches!(k, Kind::Headshot | Kind::LowHealth | Kind::Kills(_));
        self.within(start, end)
            .filter(|e| e.kind != Kind::Kill || !self.within(e.time, e.time + 1).any(|o| more(o.kind)))
            .map(|e| Mark {
                kind: e.kind.id().into(),
                name: self.title.name(e.kind),
                time: ((e.time - start) as f64 / SECOND as f64 * 100.0).round() / 100.0,
            })
            .collect()
    }
}

/// A clip to write
#[derive(Debug, Clone, PartialEq)]
pub struct Plan {
    pub start: i64,
    pub end: i64,
    pub title: String,
}

/// Turns what happens into clips.
pub struct Director {
    title: Title,
    /// Longest clip
    most: i64,
    /// Start, last thing that happened, and the kinds
    open: Option<(i64, i64, Vec<Kind>)>,
    /// Where the last clip ended
    done: i64,
}

impl Director {
    pub fn new(title: Title, most: i64) -> Self {
        Self {
            title,
            most: most.max(LEAST),
            open: None,
            done: i64::MIN,
        }
    }

    /// The clip that is ready because of a new event, when that one does not fit into it any more
    pub fn add(&mut self, e: &Event, rules: &AutoClip) -> Option<Plan> {
        if !rules.enabled || !rules.rules.iter().any(|r| r == self.title.rule(e.kind)) {
            return None;
        }
        let mut start = e.start - BEFORE;
        if !matches!(e.kind, Kind::Ace | Kind::Clutch) {
            start = start.max(self.done.saturating_sub(AFTER)); // seen already in the last clip
        }
        start = start.max(e.time + AFTER - self.most);
        let mut ready = None;
        if let Some((from, _, _)) = &self.open {
            if e.time + AFTER - from > self.most && e.start > *from + BEFORE {
                ready = self.close();
            }
        }
        match &mut self.open {
            Some((from, last, kinds)) => {
                *from = (*from).min(start).max(e.time + AFTER - self.most);
                *last = e.time;
                kinds.push(e.kind);
            }
            None => self.open = Some((start, e.time, vec![e.kind])),
        }
        ready
    }

    /// The clip that is ready because nothing followed. With `now` at the end of time, whatever there is.
    pub fn ready(&mut self, now: i64) -> Option<Plan> {
        let (_, last, _) = self.open.as_ref()?;
        if now.saturating_sub(*last) < JOIN {
            return None;
        }
        self.close()
    }

    fn close(&mut self) -> Option<Plan> {
        let (start, last, kinds) = self.open.take()?;
        self.done = last + AFTER;
        let best = kinds.iter().max().copied()?;
        let mut title = self.title.name(best);
        // How many kills an ace has is no news, but for a clutch it is.
        if best == Kind::Clutch {
            if let Some(n) = kinds.iter().filter(|k| matches!(k, Kind::Kills(_))).max() {
                title = format!("{title}, {}", self.title.name(*n));
            }
        }
        Some(Plan {
            start,
            end: self.done,
            title,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rules(names: &[&str]) -> AutoClip {
        AutoClip {
            enabled: true,
            rules: names.iter().map(|n| n.to_string()).collect(),
            ..AutoClip::default()
        }
    }
    const S: i64 = SECOND;

    #[test]
    fn kills_that_follow_each_other_share_a_clip() {
        let r = rules(&["valorant_kill", "valorant_three_kills"]);
        let mut d = Director::new(Title::Valorant, 60 * S);
        for t in [100, 105, 111] {
            assert_eq!(d.ready(t * S), None);
            assert_eq!(d.add(&Event::new(Kind::Kill, t * S), &r), None);
        }
        assert_eq!(d.add(&Event::since(Kind::Kills(3), 100 * S, 111 * S), &r), None);
        assert_eq!(d.ready(118 * S), None);
        let p = d.ready(119 * S).unwrap();
        assert_eq!((p.start, p.end, p.title.as_str()), (90 * S, 116 * S, "3 kills"));
        assert_eq!(d.ready(i64::MAX), None);
        // The next one does not show the last one again.
        d.add(&Event::new(Kind::Kill, 121 * S), &r);
        assert_eq!(d.ready(i64::MAX).unwrap().start, 111 * S);
    }

    #[test]
    fn switched_off_rules_do_nothing() {
        let mut d = Director::new(Title::Valorant, 60 * S);
        d.add(&Event::new(Kind::Kill, S), &rules(&["valorant_ace", "league_kill"]));
        let off = AutoClip {
            enabled: false,
            ..rules(&["valorant_kill"])
        };
        d.add(&Event::new(Kind::Kill, S), &off);
        assert_eq!(d.ready(i64::MAX), None);
    }

    #[test]
    fn a_clip_is_never_longer_than_the_picture_that_is_kept() {
        let r = rules(&["valorant_kill", "valorant_ace"]);
        let mut d = Director::new(Title::Valorant, 30 * S);
        let mut all = vec![];
        for t in (100..160).step_by(6) {
            all.extend(d.add(&Event::new(Kind::Kill, t * S), &r));
        }
        d.add(&Event::since(Kind::Ace, 100 * S, 154 * S), &r);
        all.extend(d.ready(i64::MAX));
        assert!(all.len() > 1 && all.iter().all(|p| p.end - p.start <= 30 * S), "{all:?}");
        assert_eq!(all.last().unwrap().title, "Ace");
    }

    #[test]
    fn a_clip_knows_what_is_in_it() {
        let mut r = Recent::new(Title::Valorant, 60 * S);
        for (kind, t) in [
            (Kind::Kill, 10),
            (Kind::Death, 20),
            (Kind::Kill, 65),
            (Kind::Headshot, 65),
            (Kind::Clutch, 75),
        ] {
            r.add(Event::new(kind, t * S));
        }
        let kinds = |a: i64, b: i64| r.within(a * S, b * S).map(|e| e.kind).collect::<Vec<_>>();
        assert_eq!(
            kinds(0, 75),
            [Kind::Death, Kind::Kill, Kind::Headshot],
            "the first is too old, the last is after the end"
        );
        assert_eq!(kinds(65, 76), [Kind::Kill, Kind::Headshot, Kind::Clutch]);
        assert!(kinds(21, 65).is_empty());
        r.add(Event::since(Kind::Kills(3), 10 * S, 75 * S));
        let marks = r.marks(15 * S, 76 * S);
        let marks: Vec<_> = marks.iter().map(|m| (m.kind.as_str(), m.name.as_str(), m.time)).collect();
        assert_eq!(
            marks,
            [
                ("death", "Death", 5.0),
                ("headshot", "Headshot", 50.0),
                ("clutch", "Clutch", 60.0),
                ("kills", "3 kills", 60.0)
            ],
            "from the start of the clip, and the headshot stands for its kill"
        );
    }

    #[test]
    fn a_death_makes_no_clip() {
        let all = AutoClip::default().rules;
        let mut d = Director::new(Title::Valorant, 60 * S);
        d.add(
            &Event::new(Kind::Death, S),
            &AutoClip {
                enabled: true,
                rules: all,
                keep: 0,
            },
        );
        assert_eq!(d.ready(i64::MAX), None);
    }

    #[test]
    fn names() {
        let r = rules(&[
            "valorant_clutch",
            "valorant_three_kills",
            "league_multikill",
            "league_steal",
            "league_kill",
        ]);
        let mut d = Director::new(Title::Valorant, 60 * S);
        d.add(&Event::since(Kind::Kills(4), S, 9 * S), &r);
        d.add(&Event::new(Kind::Clutch, 10 * S), &r);
        assert_eq!(d.ready(i64::MAX).unwrap().title, "Clutch, 4 kills");
        let mut d = Director::new(Title::League, 60 * S);
        for k in [Kind::Kill, Kind::Kills(2), Kind::Kill, Kind::Kills(5)] {
            d.add(&Event::new(k, S), &r);
        }
        assert_eq!(d.ready(i64::MAX).unwrap().title, "Penta kill");
        d.add(&Event::new(Kind::Steal("Baron"), 99 * S), &r);
        assert_eq!(d.ready(i64::MAX).unwrap().title, "Baron steal");
    }
}
