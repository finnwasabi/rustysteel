//! Finds out what happened in VALORANT by looking at the picture that is recorded anyway: the kill feed at the top right, where
//! the player's own lines have a yellow frame, and the bar at the top with the living team mates and the score.
//! The feed looks the same with every weapon skin and in every language. Nothing here touches the game.
use crate::{
    clock::SECOND,
    events::{Event, Kind},
};

/// The picture is scaled so that the HUD has the size it has at 1080p. This part of it is looked at, from the top of the screen.
pub const HEIGHT: u32 = 330;
/// Left of the middle of the screen
pub const LEFT: u32 = 520;
/// Looks a second. A line stays for about five seconds.
pub const RATE: i64 = 4;

/// Pixels as B, G, R, X. The right edge is the right edge of the screen.
pub struct View<'a> {
    pub data: &'a [u8],
    pub stride: usize,
    pub width: usize,
    /// How far the colours of thin lines have run, see `soft`
    pub soft: i32,
}

/// A game that runs below 1080p is enlarged for the look, and its thin lines and numbers lose contrast. By how much, from the
/// size of the game's picture compared with 1080p: 0 from there up, 30 at 720p, which is the most that was tried.
pub fn soft(scale: f32) -> i32 {
    ((1.0 - scale) * 90.0).round().clamp(0.0, 30.0) as i32
}

/// A line of the kill feed: its left end and where the victim's side starts
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Line {
    left: i32,
    edge: i32,
    headshot: bool,
    /// `View::soft`
    soft: i32,
}

impl Line {
    /// The left end of a line that has run comes and goes with what is behind it.
    fn same(&self, o: &Line) -> bool {
        (self.left - o.left).abs() <= 3 + self.soft.max(o.soft) / 2 && (self.edge - o.edge).abs() <= 3
    }
}

/// The white pixels around a number, less their mean, scaled to length 1
type Digits = Vec<f32>;

#[derive(Debug, Default, Clone)]
pub struct Seen {
    /// Kills by the player, oldest first
    pub kills: Vec<Line>,
    /// The player's own death is in the feed.
    pub died: bool,
    /// Living players of the own team, when the bar can be read
    pub allies: Option<u8>,
    /// Own score and the other one
    pub scores: [Option<Digits>; 2],
}

type Rgb = [i32; 3];

// The last argument is `View::soft`.
fn red([r, g, b]: Rgb, soft: i32) -> bool {
    r > 145 - soft && r - g > 50 - soft / 2 && r - b > 50 - soft / 2
}
fn teal([r, g, b]: Rgb, soft: i32) -> bool {
    g > 135 - soft && g - r > 20 - soft / 3 && g - b > 2 && b - r > -110
}
fn yellow([r, g, b]: Rgb, soft: i32) -> bool {
    r > 140 - soft && g > 145 - soft && r.min(g) - b > 30 - soft / 3 && (r - g).abs() < 50
}
fn white([r, g, b]: Rgb, soft: i32) -> bool {
    r.min(g).min(b) > 170 - soft
}

impl View<'_> {
    fn at(&self, x: i32, y: i32) -> Rgb {
        if x < 0 || y < 0 || x as usize >= self.width {
            return [0; 3];
        }
        let i = y as usize * self.stride + x as usize * 4;
        self.data.get(i..i + 3).map_or([0; 3], |p| [p[2] as i32, p[1] as i32, p[0] as i32])
    }

    /// Mean over a small area
    fn mean(&self, x: std::ops::Range<i32>, y: std::ops::Range<i32>) -> Rgb {
        let mut sum = [0; 3];
        let n = (x.len() * y.len()).max(1) as i32;
        for y in y {
            for x in x.clone() {
                let p = self.at(x, y);
                (0..3).for_each(|i| sum[i] += p[i]);
            }
        }
        sum.map(|s| s / n)
    }

    /// The frame of a line is two pixels thick, at its top and at its bottom.
    fn frame(&self, x: i32, y: i32) -> (Rgb, Rgb) {
        (self.mean(x..x + 1, y..y + 2), self.mean(x..x + 1, y + 32..y + 34))
    }

    /// The frame is brighter than what it is around.
    fn framed(&self, x: std::ops::Range<i32>, y: i32) -> bool {
        let row = |y| self.mean(x.clone(), y..y + 2)[0];
        row(y).min(row(y + 32)) - row(y + 3).max(row(y + 29)) >= 14
    }

    /// A kill by the player: red at the right, then a frame that turns from teal to yellow, then a yellow portrait.
    fn kill(&self, y: i32) -> Option<Line> {
        let right = self.width as i32 - 20;
        // The victim's portrait may cover the frame further right.
        let soft = self.soft;
        let both = |x: i32, is: fn(Rgb, i32) -> bool| {
            let (a, b) = self.frame(x, y);
            is(a, soft) && is(b, soft)
        };
        let edge = (right - 100..right - 80)
            .rev()
            .find(|x| both(*x, red) && both(*x - 1, red) && both(*x - 2, red));
        let mut edge = edge?;
        while both(edge, red) {
            edge -= 1;
        }
        // The arrow between the sides is a few pixels of both colours.
        let from = (1..14).map(|i| edge - i).find(|x| both(*x, teal))?;
        let own = |p: Rgb, soft: i32| teal(p, soft) || yellow(p, soft) || (p[1] > 140 - soft && p[1] - p[2] > 12 - soft / 5 && p[1] - p[0] > -30);
        let (mut left, mut miss) = (from, 0);
        let mut x = from;
        while x > 0 && miss < 5 {
            if both(x, own) {
                left = x;
                miss = 0;
            } else {
                miss += 1;
            }
            x -= 1;
        }
        let length = from - left;
        if !(150..620).contains(&length) {
            return None;
        }
        // Yellow at the left end, in the frame and behind the portrait
        let yellows = (0..50).filter(|i| both(left + 2 + i, yellow)).count();
        if yellows < 40 || !yellow(self.mean(left + 4..left + 10, y + 7..y + 27), 0) {
            return None;
        }
        // A line can be seen through, so a yellow wall behind a team mate's line looks alike. That has no frame that is brighter.
        if !self.framed(left + 60..left + length * 6 / 10, y) {
            return None;
        }
        Some(Line {
            left,
            edge,
            headshot: self.headshot(edge, y),
            soft,
        })
    }

    /// The headshot sign is the last one before the arrow: a ring with four spokes and nothing in its middle.
    fn headshot(&self, edge: i32, y: i32) -> bool {
        let is = |x: i32, dy: i32| white(self.at(x, y + 17 + dy), self.soft) as usize;
        // Its centre is about 24 pixels from the edge, and always on the middle line.
        (edge - 30..=edge - 12).any(|c| {
            let spokes = (6..=10).map(|r| [is(c - r, 0), is(c + r, 0), is(c, -r), is(c, r)]);
            let spokes = spokes.fold([0; 4], |a, b| std::array::from_fn(|i| a[i] + b[i]));
            let hole: usize = (-2..=2).flat_map(|a| (-2..=2).map(move |b| (a, b))).map(|(a, b)| is(c + a, b)).sum();
            // Above and below the flat spokes there is nothing, but a gun would go on there.
            let gaps: usize = (5..=11).map(|r| is(c - r, -3) + is(c + r, -3) + is(c - r, 3) + is(c + r, 3)).sum();
            let ring = [(-1, -1), (1, -1), (-1, 1), (1, 1)]
                .iter()
                .filter(|(a, b)| (5..=7).any(|r| is(c + a * r, b * r) == 1))
                .count();
            spokes.iter().all(|s| *s >= 3) && hole <= 4 && gaps <= 3 && ring >= 3
        })
    }

    /// The player's death, the other way round: from the right a frame that turns from yellow to teal, then the arrow and red.
    /// Not softer for a small picture, because then the deaths of team mates count too.
    fn death(&self, y: i32) -> bool {
        let right = self.width as i32 - 20;
        let both = |x: i32, is: fn(Rgb) -> bool| {
            let (a, b) = self.frame(x, y);
            is(a) && is(b)
        };
        let own = |p: Rgb| p[1] > 140 && p[1] - p[2] > 12;
        if !yellow(self.mean(right - 8..right - 2, y + 7..y + 27), 0) || (2..70).filter(|i| both(right - i, |p| yellow(p, 0))).count() < 45 {
            return false;
        }
        // A yellow wall goes on and on, but a line has another side.
        let (mut edge, mut miss) = (right - 70, 0);
        let mut x = edge;
        while x > right - 620 && miss < 5 {
            if both(x, own) {
                edge = x;
                miss = 0;
            } else {
                miss += 1;
            }
            x -= 1;
        }
        edge < right - 95
            && self.framed(edge + (right - edge) * 4 / 10..right - 60, y)
            && (1..48).any(|i| (0..3).all(|n| both(edge - i - n, |p| red(p, 0))))
    }

    /// Bars with the health of the own team, counted from the middle. `None` when the picture behind is as bright as the bars.
    fn allies(&self) -> Option<u8> {
        let slot = |i: i32| 190 + LEFT as i32 - 420 - 66 * i;
        let filled = |i: i32| {
            let p = self.mean(slot(i) - 17..slot(i) - 13, 78..81);
            p[0].min(p[1]).min(p[2]) > 228 || (p[0] > 200 && p[0] - p[1] > 85 && p[0] - p[2] > 75)
        };
        let beside = |i: i32| {
            let p = self.mean(slot(i) - 29..slot(i) - 24, 78..81);
            p[0].min(p[1]).min(p[2]) < 215 && p[0] - p[1] < 85
        };
        let all: Vec<bool> = (0..5).map(filled).collect();
        let n = all.iter().take_while(|f| **f).count();
        let clean = all[n..].iter().all(|f| !f) && (0..5).all(beside);
        (n > 0 && clean).then_some(n as u8)
    }

    fn digits(&self, centre: i32) -> Option<Digits> {
        let area = (38..64).flat_map(|y| (centre - 17..centre + 17).map(move |x| (x, y)));
        let all: Vec<i32> = area.map(|(x, y)| self.at(x, y).into_iter().min().unwrap_or(0)).collect();
        let mut sorted = all.clone();
        sorted.sort_unstable();
        // The numbers are white. Before a bright sky nobody can read them.
        let (behind, bright) = (sorted[all.len() / 2], sorted[all.len() * 97 / 100]);
        if behind > 185 - self.soft || bright < 225 - self.soft {
            return None;
        }
        let edge = behind + (bright - behind) * 6 / 10;
        let mut mask: Digits = all.iter().map(|v| (*v > edge) as u8 as f32).collect();
        let n = mask.iter().sum::<f32>();
        if !(40.0..300.0).contains(&n) {
            return None;
        }
        let mean = n / mask.len() as f32;
        let size = (n * (1.0 - mean)).sqrt();
        mask.iter_mut().for_each(|v| *v = (*v - mean) / size);
        Some(mask)
    }

    pub fn read(&self) -> Seen {
        let mut seen = Seen::default();
        if self.width < 1000 || self.data.len() < self.stride * HEIGHT as usize {
            return seen;
        }
        for y in (0..6).map(|i| 96 + 39 * i) {
            match self.kill(y) {
                Some(l) => seen.kills.push(l),
                None => seen.died |= self.death(y),
            }
        }
        seen.allies = self.allies();
        let middle = LEFT as i32;
        seen.scores = [self.digits(middle - 137), self.digits(middle + 138)];
        seen
    }
}

fn alike(a: &Digits, b: &Digits) -> f32 {
    a.iter().zip(b).map(|(a, b)| a * b).sum()
}

#[derive(Default)]
struct Score {
    now: Option<Digits>,
    /// Another number that has been there for some looks
    next: Option<(Digits, u32)>,
}

impl Score {
    /// True when the number has changed for good.
    fn look(&mut self, seen: &Option<Digits>) -> bool {
        let Some(d) = seen else { return false };
        let Some(now) = &mut self.now else {
            // Only a number that stays is worth remembering.
            match &mut self.next {
                Some((n, count)) if alike(n, d) > 0.85 => {
                    *count += 1;
                    if *count >= 4 {
                        self.now = self.next.take().map(|n| n.0);
                    }
                }
                _ => self.next = Some((d.clone(), 1)),
            }
            return false;
        };
        let same = alike(now, d);
        if same > 0.8 {
            self.next = None;
            *now = d.clone();
            return false;
        }
        match &mut self.next {
            Some((n, count)) if alike(n, d) > 0.85 => {
                *count += 1;
                if *count >= 4 && same < 0.7 {
                    self.now = self.next.take().map(|n| n.0);
                    return true;
                }
            }
            _ => self.next = Some((d.clone(), 1)),
        }
        false
    }
}

/// Follows the rounds of a match.
#[derive(Default)]
pub struct Watch {
    /// With the times of the first and the last look at them
    lines: Vec<(Line, i64, i64)>,
    /// Lines from the last look that are not counted yet, because they may still be moving
    fresh: Vec<Line>,
    /// Times of the kills in this round
    round: Vec<i64>,
    /// When the player was last seen as the victim of the newest line
    dead: Option<i64>,
    alone: u32,
    /// Looks in this round that could read the bar of the own team. Modes without rounds have none.
    bar: u32,
    /// Somebody of the own team has fallen in this round, and since then so many looks have seen all five.
    fallen: bool,
    full: u32,
    /// When the player's death was last in the feed, and in how many looks
    death: Option<(i64, u32)>,
    over: Option<i64>,
    scores: [Score; 2],
}

impl Watch {
    /// A newly selected screen game may already have old lines in its HUD.
    /// Seed the baseline rather than claim they happened in this recording.
    pub fn prime(&mut self, time: i64, seen: &Seen) {
        self.lines = seen.kills.iter().map(|l| (*l, time, time)).collect();
        if seen.died {
            self.dead = Some(time);
            self.death = Some((time, 2));
        }
        let _ = self.look(time, seen);
    }

    pub fn look(&mut self, time: i64, seen: &Seen) -> Vec<Event> {
        let mut out = vec![];
        // The next round starts seven seconds after the last one ended, and nobody can shoot for half a minute.
        let since = self.round.last().map_or(i64::MAX, |t| time - t);
        // The score cannot be read before a bright sky, but then the whole team is back. Somebody who was brought back in the
        // middle of a round looks the same, so the player must also have been quiet for as long as it takes to buy.
        let back = self.fallen && self.full >= RATE as u32 && since > 30 * SECOND;
        if back || self.over.is_some_and(|t| time - t > 8 * SECOND) || !self.round.is_empty() && since > 100 * SECOND {
            self.over = None;
            self.round.clear();
            self.dead = None;
            self.alone = 0;
            self.bar = 0;
            self.fallen = false;
            self.full = 0;
        }
        if seen.died {
            self.dead = Some(time);
            // The line stays for some seconds and can be hidden for a while. One look alone is not believed.
            let looks = self.death.filter(|d| time - d.0 < 7 * SECOND).map_or(1, |d| d.1 + 1);
            self.death = Some((time, looks));
            if looks == 2 {
                out.push(Event::new(Kind::Death, time));
            }
        }
        match seen.allies {
            Some(5) => (self.bar, self.full) = (self.bar + 1, self.full + 1),
            Some(_) => (self.bar, self.full, self.fallen) = (self.bar + 1, 0, true),
            None => {}
        }
        // Without rounds, as in Deathmatch, many kills in a row are nothing special.
        let rounds = self.bar >= RATE as u32 && self.scores.iter().all(|s| s.now.is_some());

        // A line stays for five or six seconds, but smoke, flashes and lines that move up can hide it for a while.
        self.lines.retain(|(_, first, last)| time - first < 7 * SECOND || time - last < SECOND);
        let mut from = 0;
        let mut fresh = vec![];
        for l in &seen.kills {
            if let Some(i) = (from..self.lines.len()).find(|i| self.lines[*i].0.same(l)) {
                self.lines[i].2 = time;
                from = i + 1;
            } else if self.fresh.iter().any(|f| f.same(l)) {
                self.lines.push((*l, time, time));
                from = self.lines.len();
                self.round.push(time);
                // Somebody who shoots again has been brought back. Fire that was left behind burns on for a few seconds.
                if self.dead.is_some_and(|t| time - t > 8 * SECOND) {
                    self.dead = None;
                }
                let n = self.round.len();
                let first = |n: usize| self.round[self.round.len() - n];
                out.push(Event::new(Kind::Kill, time));
                if l.headshot {
                    out.push(Event::new(Kind::Headshot, time));
                }
                if !rounds {
                    continue;
                }
                if (3..5).contains(&n) {
                    out.push(Event::since(Kind::Kills(n as u8), first(n), time));
                } else if n == 5 {
                    out.push(Event::since(Kind::Ace, first(5), time));
                }
            } else {
                fresh.push(*l);
            }
        }
        self.fresh = fresh;

        if self.over.is_none() {
            match seen.allies {
                Some(1) => self.alone += 1,
                Some(_) => self.alone = 0,
                None => {}
            }
        }
        let [own, other] = &mut self.scores;
        let (won, lost) = (own.look(&seen.scores[0]), other.look(&seen.scores[1]));
        if won != lost && self.over.is_none() {
            self.over = Some(time);
            if won {
                out.push(Event::new(Kind::RoundWon, time));
                // More than a moment alone, or the others fell when the round was already won
                if self.alone > 6 && self.dead.is_none() {
                    out.push(Event::since(Kind::Clutch, self.round.first().copied().unwrap_or(time), time));
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const W: usize = 1480;
    const YELLOW: Rgb = [228, 234, 120];
    const TEAL: Rgb = [100, 194, 170];
    const RED: Rgb = [237, 91, 88];

    /// A made up screen, drawn from the measures of the real one
    struct Screen(Vec<u8>);

    impl Screen {
        fn new(behind: Rgb) -> Self {
            let mut s = Self(vec![0; W * HEIGHT as usize * 4]);
            s.fill(0..W as i32, 0..HEIGHT as i32, behind);
            s
        }

        fn fill(&mut self, x: std::ops::Range<i32>, y: std::ops::Range<i32>, [r, g, b]: Rgb) {
            for y in y {
                for x in x.clone() {
                    let i = (y as usize * W + x as usize) * 4;
                    self.0[i..i + 3].copy_from_slice(&[b as u8, g as u8, r as u8]);
                }
            }
        }

        /// The killer at the left, the victim at the right. Lines of the player have a frame, and yellow behind the portrait.
        fn line(&mut self, n: i32, left: i32, edge: i32, own: bool, headshot: bool) {
            let (y, right) = (96 + 39 * n, W as i32 - 20);
            self.fill(left..edge, y..y + 34, [70, 150, 130]);
            if own {
                for x in left..edge {
                    let c = if x < left + 60 { YELLOW } else { TEAL };
                    self.fill(x..x + 1, y..y + 2, c);
                    self.fill(x..x + 1, y + 32..y + 34, c);
                }
                self.fill(left..left + 50, y + 2..y + 32, YELLOW);
            }
            self.fill(edge..right, y..y + 34, RED);
            if headshot {
                let c = edge - 17;
                for r in 4..12 {
                    for (a, b) in [(-r, 0), (r - 1, 0), (0, -r), (0, r - 1)] {
                        self.fill(c + a..c + a + 1 + (a == 0) as i32, y + 16 + b..y + 17 + b + (b == 0) as i32, [255; 3]);
                    }
                }
                for (a, b) in [(-8, -7), (6, -7), (-8, 6), (6, 6)] {
                    self.fill(c + a..c + a + 3, y + 16 + b..y + 18 + b, [255; 3]);
                }
            }
        }

        /// The death of the player or of a team mate, killed by the other team
        fn fallen(&mut self, n: i32, own: bool) {
            let (y, right) = (96 + 39 * n, W as i32 - 20);
            self.fill(1100..1300, y..y + 34, RED);
            self.fill(1300..right, y..y + 34, [70, 150, 130]);
            for x in 1300..right {
                let c = if own && x > right - 70 { YELLOW } else { TEAL };
                self.fill(x..x + 1, y..y + 2, c);
                self.fill(x..x + 1, y + 32..y + 34, c);
            }
            self.fill(right - 45..right, y + 2..y + 32, if own { YELLOW } else { TEAL });
        }

        fn read(&self) -> Seen {
            View {
                data: &self.0,
                stride: W * 4,
                width: W,
                soft: 0,
            }
            .read()
        }
    }

    #[test]
    fn only_lines_of_the_player_count() {
        for behind in [[20, 24, 30], [150, 120, 90], [90, 130, 200], [250, 250, 250]] {
            let mut s = Screen::new(behind);
            s.line(0, 1040, 1300, true, true);
            s.line(1, 1040, 1300, false, true); // a team mate
            s.line(2, 1000, 1290, true, false);
            let seen = s.read();
            let found: Vec<_> = seen.kills.iter().map(|l| l.headshot).collect();
            assert_eq!(found, [true, false], "before {behind:?}");
        }
        assert!(Screen::new(YELLOW).read().kills.is_empty());
        assert!(Screen::new(RED).read().kills.is_empty());
    }

    #[test]
    fn only_the_players_death_counts() {
        for behind in [[20, 24, 30], [150, 120, 90], [218, 186, 154], [250, 250, 250]] {
            let mut s = Screen::new(behind);
            s.fallen(0, false);
            assert!(!s.read().died, "a team mate before {behind:?}");
            s.fallen(1, true);
            let seen = s.read();
            assert!(seen.died && seen.kills.is_empty(), "before {behind:?}");
        }
        // A bright wall with something red at its left
        let mut s = Screen::new([218, 186, 140]);
        s.fill(0..1250, 0..HEIGHT as i32, RED);
        assert!(!s.read().died);
    }

    #[test]
    fn a_picture_that_is_too_small_is_left_alone() {
        let v = View {
            data: &[0; 100],
            stride: W * 4,
            width: W,
            soft: 0,
        };
        assert!(v.read().kills.is_empty());
    }

    fn seen(lines: &[i32]) -> Seen {
        Seen {
            kills: lines
                .iter()
                .map(|l| Line {
                    left: 1000 - 20 * l,
                    edge: 1300 - 10 * l,
                    headshot: false,
                    soft: 0,
                })
                .collect(),
            allies: Some(4),
            scores: [Some(vec![1.0]), Some(vec![1.0])],
            ..Seen::default()
        }
    }

    fn kinds(all: &[Event]) -> Vec<Kind> {
        all.iter().map(|e| e.kind).filter(|k| *k != Kind::Kill).collect()
    }

    #[test]
    fn five_kills_in_a_round_are_an_ace() {
        let mut w = Watch::default();
        let mut all = vec![];
        for look in 0..60i64 {
            // A new line every two seconds, each stays for five
            let lines: Vec<i32> = (0..5).filter(|n| (n * 8..n * 8 + 20).contains(&(look as i32))).collect();
            all.extend(w.look(look * SECOND / RATE, &seen(&lines)));
        }
        assert_eq!(kinds(&all), [Kind::Kills(3), Kind::Kills(4), Kind::Ace]);
        assert_eq!(all.iter().filter(|e| e.kind == Kind::Kill).count(), 5);
        let ace = all.last().unwrap();
        assert_eq!((ace.start, ace.time), (SECOND / RATE, 33 * SECOND / RATE));
    }

    #[test]
    fn without_rounds_there_is_no_ace() {
        let mut w = Watch::default();
        let mut all = vec![];
        for look in 0..60i64 {
            let lines: Vec<i32> = (0..5).filter(|n| (n * 8..n * 8 + 20).contains(&(look as i32))).collect();
            let deathmatch = Seen {
                allies: None,
                ..seen(&lines)
            };
            all.extend(w.look(look * SECOND / RATE, &deathmatch));
        }
        assert_eq!(all.len(), 5);
        assert!(kinds(&all).is_empty());
    }

    #[test]
    fn kills_of_the_last_round_do_not_count_when_the_team_is_back() {
        // Two kills, then one 45 seconds later, while the score cannot be read
        let run = |later: u8| {
            let mut w = Watch::default();
            let mut all = vec![];
            for look in 0..220i64 {
                let lines: &[i32] = match look {
                    4..24 => &[1],
                    24..44 => &[2],
                    200..220 => &[3],
                    _ => &[],
                };
                let mut s = seen(lines);
                s.allies = Some(if look < 60 { 3 } else { later });
                all.extend(w.look(look * SECOND / RATE, &s));
            }
            kinds(&all)
        };
        assert!(run(5).is_empty());
        assert_eq!(run(3), [Kind::Kills(3)]);
    }

    #[test]
    fn a_death_is_told_once() {
        let mut w = Watch::default();
        let mut all = vec![];
        for look in 0..100i64 {
            let died = (10..30).contains(&look) && look != 15 || look == 60;
            all.extend(w.look(look * SECOND / RATE, &Seen { died, ..seen(&[]) }));
        }
        assert_eq!(all, [Event::new(Kind::Death, 11 * SECOND / RATE)]);
    }

    #[test]
    fn only_a_small_picture_is_read_more_softly() {
        assert_eq!([4.0 / 3.0, 1.0, 900.0 / 1080.0, 720.0 / 1080.0, 0.5].map(soft), [0, 0, 15, 30, 30]);
        // The score, as grey as it gets when a picture of 720p is enlarged
        let mut s = Screen::new([40; 3]);
        s.fill(LEFT as i32 - 140..LEFT as i32 - 134, 42..60, [205; 3]);
        let read = |soft| {
            let v = View {
                data: &s.0,
                stride: W * 4,
                width: W,
                soft,
            };
            v.read().scores[0].is_some()
        };
        assert!(!read(0) && read(30));
    }

    #[test]
    fn a_mixed_screen_focus_session_does_not_announce_existing_kills() {
        let mut watch = Watch::default();
        watch.prime(0, &seen(&[1]));
        assert!(watch.look(SECOND, &seen(&[1])).is_empty());
        assert!(watch.look(2 * SECOND, &seen(&[1, 2])).is_empty());
        assert!(watch.look(3 * SECOND, &seen(&[1, 2])).iter().any(|e| e.kind == Kind::Kill));
        // Returning after focus loss gets a new baseline, not the old kill feed.
        let mut next = Watch::default();
        next.prime(4 * SECOND, &seen(&[1, 2]));
        assert!(next.look(5 * SECOND, &seen(&[1, 2])).is_empty());
    }

    #[test]
    fn a_line_seen_only_once_is_not_believed() {
        let mut w = Watch::default();
        assert!(w.look(0, &seen(&[1])).is_empty());
        assert!(w.look(SECOND, &seen(&[])).is_empty());
        assert!(w.look(2 * SECOND, &seen(&[1])).is_empty());
    }
}
