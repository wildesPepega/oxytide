//! A transition that is changed by hand.

use super::mix::{back_after, in_order, of_kind, Place, ROUNDING};
use super::own::Own;
use super::{mix, Curve, Kind, Mix, Side, Tempo};
use crate::beat::{Grid, Shape};

pub const LENGTHS: [u8; 4] = [2, 4, 8, 16];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Deck {
    Old,
    New,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lane {
    Volume,
    Bass,
    Filter,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Refused {
    NoBeat,
    /// In percent.
    TempoApart(f32),
    NoRoom,
}

/// `fallback`: the length set for the crossfade.
#[derive(Clone, Copy)]
pub struct Pair<'a> {
    pub old: Side<'a>,
    pub new: Side<'a>,
    pub fallback: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Draft {
    pub mix: Mix,
    /// Untouched: what `mix` chooses for the pair.
    pub is_auto: bool,
    pub bars: u8,
    pub has_own_curves: bool,
}

/// By hand the overlap lies after this share of the old song, and ends before this share of the new one.
const LEAVE_FROM: f64 = 0.5;
const ENTER_TO: f64 = 0.5;
/// The old song sounds for so many seconds at least.
const LEAST: f64 = 2.0;

impl From<&Own> for Draft {
    fn from(own: &Own) -> Self {
        Self::kept(own.mix, own.bars, own.has_own_curves)
    }
}

impl Pair<'_> {
    fn shapes(&self) -> [Shape; 2] {
        [self.old, self.new].map(|side| in_order(side.shape))
    }
}

impl Draft {
    pub fn automatic(pair: &Pair) -> Self {
        let mix = mix(pair.old, pair.new, pair.fallback);
        let mut draft = Self { mix, is_auto: true, bars: LENGTHS[0], has_own_curves: false };
        let bars = mix.length / (4.0 * beat(&pair.shapes()));
        let mut lengths = LENGTHS;
        lengths.sort_by(|a, b| (f64::from(*a) - bars).abs().total_cmp(&(f64::from(*b) - bars).abs()));
        draft.bars = lengths.into_iter().find(|&bars| draft.in_place(pair, bars).is_some()).unwrap_or(lengths[0]);
        draft
    }

    pub fn kept(mix: Mix, bars: u8, has_own_curves: bool) -> Self {
        let bars = LENGTHS.into_iter().min_by_key(|length| length.abs_diff(bars)).unwrap_or(LENGTHS[0]);
        Self { mix, is_auto: false, bars, has_own_curves }
    }

    pub fn may(&self, pair: &Pair, kind: Kind) -> Result<(), Refused> {
        self.made(pair, kind, self.bars).map(|_| ())
    }

    pub fn may_last(&self, pair: &Pair, bars: u8) -> bool {
        LENGTHS.contains(&bars) && self.made(pair, self.mix.kind, bars).is_ok()
    }

    pub fn choose(&mut self, pair: &Pair, kind: Kind) -> Result<(), Refused> {
        self.mix = self.made(pair, kind, self.bars)?;
        self.is_auto = false;
        self.has_own_curves = false;
        Ok(())
    }

    pub fn last(&mut self, pair: &Pair, bars: u8) -> bool {
        if !self.may_last(pair, bars) {
            return false;
        }
        let Ok(mut mix) = self.made(pair, self.mix.kind, bars) else { return false };
        if self.has_own_curves {
            (mix.old, mix.new) = (self.mix.old, self.mix.new);
        }
        self.mix = mix;
        self.is_auto = false;
        self.bars = bars;
        true
    }

    /// Where the overlap ends in the old song, or which second of the new one is reached then.
    pub fn anchor(&self, deck: Deck) -> f64 {
        anchor(&self.mix, deck)
    }

    /// Puts that place at `second`: on the nearest beat of the song, or right there if `is_free`.
    pub fn slide(&mut self, pair: &Pair, deck: Deck, second: f64, is_free: bool) {
        if second.is_nan() {
            return;
        }
        let shapes = pair.shapes();
        let mut mix = self.mix;
        if self.is_auto && mix.kind != Kind::Crossfade {
            mix = self.in_place(pair, self.bars).unwrap_or(mix);
        }
        let rooms = rooms(&shapes, &mix);
        if !rooms.iter().all(|(from, to)| from <= to) {
            return;
        }
        let land = |mix: &mut Mix, side: Deck, second: f64, is_free: bool| {
            let (shape, room) = match side {
                Deck::Old => (&shapes[0], rooms[0]),
                Deck::New => (&shapes[1], rooms[1]),
            };
            let beats = shape.grid.filter(|_| !is_free).map(Beats::from);
            put(mix, side, landed(beats, room, second, anchor(mix, side)));
        };
        let (other, other_room) = match deck {
            Deck::Old => (Deck::New, rooms[1]),
            Deck::New => (Deck::Old, rooms[0]),
        };
        let was_together = is_together(&shapes, &mix);
        land(&mut mix, deck, second, is_free);
        // An automatic transition can lie outside of the limits in the other song too. Or its last bar is cut short by the
        // end of the file, and both songs are beside their beats.
        let now = anchor(&mix, other);
        if !is_in(other_room, now) || was_together && !is_free && !is_together(&shapes, &mix) {
            land(&mut mix, other, now, false);
        }
        if was_together && !is_free && !is_together(&shapes, &mix) {
            return;
        }
        self.mix = mix;
        self.is_auto = false;
    }

    pub fn step(&mut self, pair: &Pair, deck: Deck, beats: i32) {
        let shapes = pair.shapes();
        let own = match deck {
            Deck::Old => shapes[0].grid,
            Deck::New => shapes[1].grid,
        };
        let beat = own.map_or_else(|| beat(&shapes), |grid| grid.beat);
        self.slide(pair, deck, self.anchor(deck) + f64::from(beats) * beat, false);
    }

    pub fn curve(&self, deck: Deck, lane: Lane) -> Curve {
        let voice = match deck {
            Deck::Old => self.mix.old,
            Deck::New => self.mix.new,
        };
        match lane {
            Lane::Volume => voice.volume,
            Lane::Bass => voice.bass,
            Lane::Filter => voice.filter,
        }
    }

    /// A cut has no overlap in which its curves could be heard, so they cannot be changed, here and below.
    pub fn set_point(&mut self, deck: Deck, lane: Lane, index: usize, (place, value): (f32, f32)) {
        let mut points = self.curve(deck, lane).points().to_vec();
        if self.mix.length <= 0.0 || index >= points.len() || place.is_nan() || value.is_nan() {
            return;
        }
        let from = if index == 0 { 0.0 } else { points[index - 1].0 };
        let to = points.get(index + 1).map_or(1.0, |next| next.0);
        points[index] = (place.max(from).min(to), lane.limited(value));
        self.set_curve(deck, lane, &points);
    }

    pub fn add_point(&mut self, deck: Deck, lane: Lane, (place, value): (f32, f32)) -> bool {
        let mut points = self.curve(deck, lane).points().to_vec();
        if self.mix.length <= 0.0 || points.len() >= Curve::MOST || place.is_nan() || value.is_nan() {
            return false;
        }
        points.push((place.clamp(0.0, 1.0), lane.limited(value)));
        self.set_curve(deck, lane, &points);
        true
    }

    pub fn remove_point(&mut self, deck: Deck, lane: Lane, index: usize) -> bool {
        let mut points = self.curve(deck, lane).points().to_vec();
        if self.mix.length <= 0.0 || points.len() < 2 || index >= points.len() {
            return false;
        }
        points.remove(index);
        self.set_curve(deck, lane, &points);
        true
    }

    fn set_curve(&mut self, deck: Deck, lane: Lane, points: &[(f32, f32)]) {
        let voice = match deck {
            Deck::Old => &mut self.mix.old,
            Deck::New => &mut self.mix.new,
        };
        let curve = match lane {
            Lane::Volume => &mut voice.volume,
            Lane::Bass => &mut voice.bass,
            Lane::Filter => &mut voice.filter,
        };
        *curve = Curve::new(points);
        self.is_auto = false;
        self.has_own_curves = true;
    }

    /// This transition with so many bars, if its places have room for them where they are.
    fn in_place(&self, pair: &Pair, bars: u8) -> Option<Mix> {
        let mix = self.made(pair, self.mix.kind, bars).ok()?;
        let [old, new] = rooms(&pair.shapes(), &mix);
        (is_in(old, self.anchor(Deck::Old)) && is_in(new, self.anchor(Deck::New))).then_some(mix)
    }

    /// The transition of this kind and length that ends at the places where this one does, or as near as it has room.
    fn made(&self, pair: &Pair, kind: Kind, bars: u8) -> Result<Mix, Refused> {
        let shapes = pair.shapes();
        let grids = shapes[0].grid.zip(shapes[1].grid);
        let matched = |(old, new): (Grid, Grid)| mix::matched(&old, &new).map(|speed| (speed, old, new));
        let on_the_beat = match kind {
            Kind::Blend | Kind::Rise => {
                let too_far = |times: f64| Refused::TempoApart(((times - 1.0) * 100.0) as f32);
                Some(matched(grids.ok_or(Refused::NoBeat)?).map_err(too_far)?)
            }
            Kind::Fade | Kind::Crossfade => grids.and_then(|grids| matched(grids).ok()),
            Kind::Drop if shapes[0].grid.is_none() => return Err(Refused::NoBeat),
            Kind::Drop | Kind::Echo => None,
        };
        // a crossfade that lasts whole bars is a Fade
        let kind = if kind == Kind::Crossfade { Kind::Fade } else { kind };
        let beat = beat(&shapes);
        let length = if kind == Kind::Echo { 0.0 } else { f64::from(bars) * 4.0 * beat };

        let [mut end, mut reached] = [Deck::Old, Deck::New].map(|deck| self.anchor(deck));
        let tempo = on_the_beat.map_or(Tempo::SAME, |(speed, _, new)| back_after(length, speed, &new));
        let mut mix = of_kind(kind, Place { leave: 0.0, length, enter: 0.0 }, beat, tempo);
        let [old_room, new_room] = rooms(&shapes, &mix);
        if [old_room, new_room].iter().any(|(from, to)| from > to) {
            return Err(Refused::NoRoom);
        }
        let was_matched = self.mix.tempo != Tempo::SAME;
        let [old_beats, new_beats] = shapes.map(|shape| shape.grid.map(Beats::from));
        if let Some((speed, old, new)) = on_the_beat {
            let has_room = is_in(new_room, reached);
            // from one tempo each to one for both, the old song goes to a beat of its own, or the next slide to a beat would
            // take the two apart
            if !was_matched || !is_in(old_room, end) {
                let beats = if was_matched && has_room { Beats::on(&new, reached, &old, 1.0 / speed) } else { Beats::from(old) };
                end = beats.nearest(old_room, end).ok_or(Refused::NoRoom)?;
            }
            if !was_matched || !has_room {
                reached = Beats::on(&old, end, &new, speed).nearest(new_room, reached).ok_or(Refused::NoRoom)?;
            }
        } else {
            for (anchor, room, beats) in [(&mut end, old_room, old_beats), (&mut reached, new_room, new_beats)] {
                if !is_in(room, *anchor) {
                    *anchor = landed(beats, room, *anchor, *anchor);
                }
            }
        }
        put(&mut mix, Deck::Old, end);
        put(&mut mix, Deck::New, reached);
        Ok(mix)
    }
}

impl Lane {
    fn limited(self, value: f32) -> f32 {
        match self {
            Self::Volume => value.clamp(0.0, 2.0),
            Self::Bass => value.clamp(0.0, 1.0),
            Self::Filter => value.clamp(-1.0, 1.0),
        }
    }
}

/// Seconds of a beat, a quarter of the bars that lengths are counted in.
fn beat(shapes: &[Shape; 2]) -> f64 {
    shapes[0].grid.or(shapes[1].grid).map_or(mix::BEAT, |grid| grid.beat)
}

fn anchor(mix: &Mix, deck: Deck) -> f64 {
    match deck {
        Deck::Old => mix.leave + mix.length,
        Deck::New => mix.enter + mix.tempo.passed(mix.length),
    }
}

fn put(mix: &mut Mix, deck: Deck, anchor: f64) {
    match deck {
        Deck::Old => mix.leave = anchor - mix.length,
        Deck::New => mix.enter = (anchor - mix.tempo.passed(mix.length)).max(0.0),
    }
}

/// From where to where the anchors can lie.
fn rooms(shapes: &[Shape; 2], mix: &Mix) -> [(f64, f64); 2] {
    let [old, new] = shapes.map(|shape| shape.seconds);
    // the engine plays no transition that begins at the very end
    let is_cut = mix.length <= 2.0 * ROUNDING;
    let last_beat = |grid: Grid| grid.first + (((old - ROUNDING - grid.first) / grid.beat).ceil() - 1.0) * grid.beat;
    let to = if is_cut { shapes[0].grid.map_or(old - mix::BEAT, last_beat) } else { old };
    [((LEAVE_FROM * old).max(LEAST) + mix.length, to), (mix.tempo.passed(mix.length), ENTER_TO * new)]
}

fn is_in((from, to): (f64, f64), anchor: f64) -> bool {
    (from - ROUNDING..=to + ROUNDING).contains(&anchor)
}

/// Whether the tempo is matched and the beats lie on each other, within 1 ms.
fn is_together(shapes: &[Shape; 2], mix: &Mix) -> bool {
    let Some((old, new)) = shapes[0].grid.zip(shapes[1].grid).filter(|_| mix.tempo != Tempo::SAME) else { return false };
    let Beats { one, apart } = Beats::on(&old, anchor(mix, Deck::Old), &new, mix.tempo.speed);
    let beats = (anchor(mix, Deck::New) - one) / apart;
    (beats - beats.round()).abs() * apart < 0.001
}

/// Places that lie `apart` seconds from each other. One of them is `one`.
#[derive(Clone, Copy)]
struct Beats {
    one: f64,
    apart: f64,
}

impl From<Grid> for Beats {
    fn from(grid: Grid) -> Self {
        Self { one: grid.first, apart: grid.beat }
    }
}

impl Beats {
    /// Where `song`, which runs at `speed` against the other one, can be with the beats of both on each other while the
    /// other one is at `at`.
    fn on(other: &Grid, at: f64, song: &Grid, speed: f64) -> Self {
        let beats = (at - other.first) / other.beat;
        let one = song.first + (beats - beats.round()) * other.beat * speed;
        // with half the tempo a beat of the other song lies between two of this one
        Self { one, apart: song.beat.min(other.beat * speed) }
    }

    /// The one nearest to `second` inside the room.
    fn nearest(self, (from, to): (f64, f64), second: f64) -> Option<f64> {
        let earliest = ((from - ROUNDING - self.one) / self.apart).ceil();
        let latest = ((to + ROUNDING - self.one) / self.apart).floor();
        let wanted = ((second.clamp(from, to) - self.one) / self.apart).round();
        (earliest <= latest).then(|| self.one + wanted.clamp(earliest, latest) * self.apart)
    }
}

/// The beat nearest to `second` inside the room. `now` if there is none inside.
fn landed(beats: Option<Beats>, room: (f64, f64), second: f64, now: f64) -> f64 {
    match beats {
        Some(beats) => beats.nearest(room, second).unwrap_or(now.clamp(room.0, room.1)),
        None => second.clamp(room.0, room.1),
    }
}

/// The shape with a bar beginning on the beat nearest to `first`. Unchanged without a grid, or if its beat is more than 1 %
/// away from `beat`.
pub fn with_first(shape: Shape, first: f64, beat: f64) -> Shape {
    let fits = |grid: &Grid| beat > 0.0 && (grid.beat - beat).abs() <= 0.01 * beat;
    let Some(mut grid) = shape.grid.filter(fits) else { return shape };
    let beats = ((first - grid.first) / grid.beat).round();
    if !beats.is_finite() {
        return shape;
    }
    grid.first += beats.rem_euclid(4.0) * grid.beat;
    let bar = 4.0 * grid.beat;
    if grid.first >= bar - ROUNDING {
        grid.first = (grid.first - bar).max(0.0);
    }
    Shape { grid: Some(grid), ..shape }
}

/// 6 and 'B' for B flat major.
pub fn on_camelot_wheel(key: (u8, bool)) -> (u8, char) {
    ((mix::major(key) * 7 + 7) % 12 + 1, if key.1 { 'A' } else { 'B' })
}

/// "6B" for B flat major.
pub fn camelot(key: (u8, bool)) -> String {
    let (number, letter) = on_camelot_wheel(key);
    format!("{number}{letter}")
}

/// "B flat major", spelled as it is usually written.
pub fn key_name((tonic, is_minor): (u8, bool)) -> String {
    const MAJOR: [&str; 12] = ["C", "D flat", "D", "E flat", "E", "F", "F sharp", "G", "A flat", "A", "B flat", "B"];
    const MINOR: [&str; 12] = ["C", "C sharp", "D", "E flat", "E", "F", "F sharp", "G", "G sharp", "A", "B flat", "B"];
    let (names, scale) = if is_minor { (MINOR, "minor") } else { (MAJOR, "major") };
    format!("{} {scale}", names[usize::from(tonic % 12)])
}

#[cfg(test)]
mod tests {
    use super::super::mix::tests::{numbers, off, song, Dice, C_MAJOR, FALLBACK, FIRST};
    use super::super::{Repeat, Voice};
    use super::*;

    const KINDS: [Kind; 6] = [Kind::Blend, Kind::Rise, Kind::Drop, Kind::Echo, Kind::Crossfade, Kind::Fade];
    const DECKS: [Deck; 2] = [Deck::Old, Deck::New];
    const LANES: [Lane; 3] = [Lane::Volume, Lane::Bass, Lane::Filter];

    fn pair<'a>(old: &'a Shape, new: &'a Shape) -> Pair<'a> {
        let side = |shape| Side { shape, key: C_MAJOR, sung: &[] };
        Pair { old: side(old), new: side(new), fallback: FALLBACK }
    }

    fn without_grid(shape: Shape) -> Shape {
        Shape { grid: None, ..shape }
    }

    fn anchors(draft: &Draft) -> [f64; 2] {
        DECKS.map(|deck| draft.anchor(deck))
    }

    fn assert_near(a: [f64; 2], b: [f64; 2], what: &str) {
        assert!((a[0] - b[0]).abs() < 1e-6 && (a[1] - b[1]).abs() < 1e-6, "{what}: {a:?}, not {b:?}");
    }

    #[test]
    fn a_draft_begins_with_the_automatic_transition() {
        let (old, quiet) = (song(120.0, 0.0), Shape { loud_from: FIRST + 11.0, ..song(100.0, 0.0) });
        let cases = [(song(126.0, 10.0), Kind::Blend, 8), (quiet, Kind::Drop, 4), (song(150.0, 0.0), Kind::Echo, 2)];
        for (new, kind, bars) in cases {
            let pair = pair(&old, &new);
            let draft = Draft::automatic(&pair);
            assert_eq!(draft, Draft { mix: mix(pair.old, pair.new, FALLBACK), is_auto: true, bars, has_own_curves: false });
            assert_eq!(draft.mix.kind, kind);
        }
        let kept = Draft::kept(Draft::automatic(&pair(&old, &quiet)).mix, 16, true);
        assert_eq!((kept.is_auto, kept.bars, kept.has_own_curves), (false, 16, true));
    }

    #[test]
    fn every_automatic_mix_comes_back_from_the_disk() {
        let old = song(120.0, 0.0);
        let mut mixes = Vec::new();
        for new in [song(126.0, 10.0), Shape { loud_from: FIRST + 8.0, ..song(100.0, 0.0) }, song(150.0, 0.0)] {
            mixes.push(mix(pair(&old, &new).old, pair(&old, &new).new, FALLBACK));
            mixes.push(mix(Side { key: None, ..pair(&old, &new).old }, pair(&old, &new).new, FALLBACK));
        }
        mixes.push(Draft::automatic(&pair(&without_grid(old), &old)).mix);
        for kind in [Kind::Blend, Kind::Rise, Kind::Drop, Kind::Echo, Kind::Crossfade] {
            assert!(mixes.iter().any(|mix| mix.kind == kind), "{kind:?}");
        }
        let mut dice = Dice(11);
        for _ in 0..2000 {
            let (old, new) = (dice.song(), dice.song());
            mixes.push(Draft::automatic(&pair(&old, &new)).mix);
        }
        for mix in mixes {
            let json = serde_json::to_string(&mix).unwrap();
            assert_eq!(serde_json::from_str::<Mix>(&json).unwrap(), mix, "{json}");
        }
    }

    #[test]
    fn matched_kinds_lay_the_beats_on_each_other_at_every_length() {
        for (old_bpm, new_bpm) in [(120.0, 126.0), (126.0, 120.0), (172.0, 88.0), (88.0, 172.0)] {
            let (old, new) = (song(old_bpm, 0.0), song(new_bpm, 10.0));
            let pair = pair(&old, &new);
            let mut draft = Draft::automatic(&pair);
            draft.slide(&pair, Deck::New, 70.0, false);
            let before = anchors(&draft);
            for kind in [Kind::Blend, Kind::Rise, Kind::Fade] {
                for bars in LENGTHS {
                    // on the way over a kind that keeps both tempos
                    draft.choose(&pair, Kind::Echo).unwrap();
                    draft.choose(&pair, kind).unwrap();
                    assert!(draft.last(&pair, bars), "{kind:?} {bars}");
                    assert_near(anchors(&draft), before, "the places");
                    let mix = draft.mix;
                    assert_eq!((mix.kind, draft.bars, mix.tempo.hold), (kind, bars, mix.length));
                    assert!((mix.length - f64::from(bars) * 240.0 / old_bpm).abs() < 1e-9);
                    assert!((mix.tempo.glide - 32.0 * 60.0 / new_bpm).abs() < 1e-9);
                    for heard in [0.0, mix.length / 2.0, mix.length] {
                        let asides = [off(&old, mix.leave + heard, 1.0), off(&new, mix.enter + mix.tempo.passed(heard), 1.0)];
                        assert!(asides.iter().all(|aside| *aside < 1e-3), "{old_bpm} into {new_bpm}, {kind:?}, {bars} bars, after {heard}: {asides:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn beats_are_laid_on_each_other_where_the_automatic_transition_did_not() {
        // the first sound lies beside the beat, and the crossfade ends anywhere
        let old = Shape { seconds: 239.13, loud_to: 200.0, ..song(120.0, 0.0) };
        let new = Shape { sound_from: 9.3, loud_from: 9.3, ..song(126.0, 0.0) };
        let pair = pair(&old, &new);
        let mut draft = Draft::automatic(&pair);
        assert_eq!(draft.mix.kind, Kind::Crossfade);
        let before = anchors(&draft);
        assert!(draft.last(&pair, 4));
        let mix = draft.mix;
        assert_eq!(mix.kind, Kind::Fade);
        // the old song goes to its nearest beat, half a beat away at most
        assert!((before[0] - draft.anchor(Deck::Old)).abs() <= 0.25 && off(&old, draft.anchor(Deck::Old), 1.0) < 1e-6);
        assert!((draft.anchor(Deck::New) - before[1]).abs() <= 60.0 / 126.0 / 2.0 + 1e-9);
        let phase = |shape: &Shape, time: f64| (time - shape.grid.unwrap().first) / shape.grid.unwrap().beat;
        for heard in [0.0, mix.length] {
            let apart = phase(&old, mix.leave + heard) - phase(&new, mix.enter + mix.tempo.passed(heard));
            assert!((apart - apart.round()).abs() < 1e-3, "{apart}");
        }
        // a place chosen with Alt beside the beat stays there
        draft.slide(&pair, Deck::New, 20.123, true);
        assert!(draft.last(&pair, 2) && (draft.anchor(Deck::New) - 20.123).abs() < 1e-9);
    }

    #[test]
    fn a_kind_that_does_not_fit_says_why() {
        let old = song(120.0, 0.0);
        let all = |old: &Shape, new: &Shape| {
            let pair = pair(old, new);
            let draft = Draft::kept(Mix { leave: 180.0, enter: 60.0, length: 0.0, ..Draft::automatic(&pair).mix }, 8, false);
            [Kind::Fade, Kind::Blend, Kind::Rise, Kind::Drop, Kind::Echo].map(|kind| {
                let mut chosen = draft;
                assert_eq!(chosen.choose(&pair, kind), draft.may(&pair, kind));
                assert!(draft.may(&pair, kind).is_ok() || chosen == draft, "a refused kind changes nothing");
                (draft.may(&pair, kind), chosen.mix.tempo == Tempo::SAME)
            })
        };
        let [fade, blend, rise, drop, echo] = all(&old, &song(131.0, 0.0));
        for (refused, _) in [blend, rise] {
            assert!(matches!(refused, Err(Refused::TempoApart(percent)) if (percent - 9.2).abs() < 0.1), "{refused:?}");
        }
        assert_eq!([fade, drop, echo], [(Ok(()), true); 3]);

        assert_eq!(all(&song(172.0, 0.0), &song(88.0, 0.0)).map(|kind| kind.0), [Ok(()); 5]);
        assert!(!all(&old, &song(120.0, 0.0))[0].1, "a fade at one tempo is on the beat too");

        let none = Err(Refused::NoBeat);
        assert_eq!(all(&without_grid(old), &old).map(|kind| kind.0), [Ok(()), none, none, none, Ok(())]);
        assert_eq!(all(&old, &without_grid(old)).map(|kind| kind.0), [Ok(()), none, none, Ok(()), Ok(())]);
    }

    #[test]
    fn a_length_without_room_is_refused() {
        let (old, long) = (Shape { seconds: 40.0, loud_to: FIRST + 38.0, ..song(120.0, 0.0) }, song(120.0, 40.0));
        let pair = pair(&old, &long);
        let mut draft = Draft::kept(Draft::automatic(&pair).mix, 16, false);
        draft.slide(&pair, Deck::New, 60.0, false);
        let before = draft;
        assert_eq!(draft.may(&pair, Kind::Fade), Err(Refused::NoRoom));
        assert_eq!(draft.choose(&pair, Kind::Fade), Err(Refused::NoRoom));
        assert!(!draft.may_last(&pair, 16) && !draft.last(&pair, 16) && !draft.last(&pair, 3));
        assert_eq!(draft, before);
        assert!(draft.may_last(&pair, 8) && draft.last(&pair, 8));
    }

    /// By how much of a beat of the old song the beats lie beside each other, at the start and at the end.
    fn clash(old: &Shape, new: &Shape, mix: &Mix) -> f64 {
        let (old, new) = (old.grid.unwrap(), new.grid.unwrap());
        // of two beats at half or double the tempo the closer ones are looked at
        let step = new.beat.min(old.beat * mix.tempo.speed);
        let aside = |heard: f64| {
            let beats = (mix.leave + heard - old.first) / old.beat;
            let place = new.first + (beats - beats.round()) * old.beat * mix.tempo.speed;
            let steps = (mix.enter + mix.tempo.passed(heard) - place) / step;
            (steps - steps.round()).abs() * step
        };
        aside(0.0).max(aside(mix.length))
    }

    #[test]
    fn an_echo_at_the_start_of_the_new_song_can_become_every_other_kind() {
        for (old_bpm, new_bpm) in [(120.0, 126.0), (172.0, 88.0), (88.0, 172.0), (120.0, 150.0)] {
            let (old, steady) = (song(old_bpm, 0.0), song(new_bpm, 0.0));
            // not steady enough to be mixed on the beat without being asked
            let new = Shape { sound_from: 0.0, loud_from: 0.0, grid: Some(Grid { head: 1.0, first: 0.313, ..steady.grid.unwrap() }), ..steady };
            let pair = pair(&old, &new);
            let auto = Draft::automatic(&pair);
            assert_eq!((auto.mix.kind, auto.mix.enter), (Kind::Echo, 0.0));
            for bars in LENGTHS {
                for kind in [Kind::Fade, Kind::Blend, Kind::Rise, Kind::Drop] {
                    let mut draft = auto;
                    assert!(draft.last(&pair, bars) && draft.mix.enter == 0.0);
                    let what = format!("{old_bpm} into {new_bpm}, {kind:?}, {bars} bars");
                    if new_bpm == 150.0 && matches!(kind, Kind::Blend | Kind::Rise) {
                        assert!(matches!(draft.choose(&pair, kind), Err(Refused::TempoApart(_))), "{what}");
                        continue;
                    }
                    assert_eq!((draft.may(&pair, kind), draft.choose(&pair, kind)), (Ok(()), Ok(())), "{what}");
                    assert!((0.0..60.0 / new_bpm).contains(&draft.mix.enter), "{what}: {}", draft.mix.enter);
                    assert!((draft.anchor(Deck::Old) - auto.anchor(Deck::Old)).abs() < 1e-9, "{what}");
                    if draft.mix.tempo == Tempo::SAME {
                        assert!(off(&new, draft.anchor(Deck::New), 1.0) < 1e-6, "{what}");
                    } else {
                        assert!(clash(&old, &new, &draft.mix) < 1e-3, "{what}");
                    }
                    for longer in LENGTHS {
                        assert!(draft.may_last(&pair, longer) && draft.last(&pair, longer), "{what}, then {longer}");
                        assert!(draft.mix.tempo == Tempo::SAME || clash(&old, &new, &draft.mix) < 1e-3, "{what}, then {longer}");
                    }
                }
            }
        }
    }

    #[test]
    fn beats_stay_on_each_other_until_alt_takes_them_apart() {
        let old = Shape { seconds: 239.13, loud_to: 200.0, ..song(120.0, 0.0) };
        let new = Shape { sound_from: 9.3, loud_from: 9.3, ..song(126.0, 0.0) };
        // its last bar ends 138 ms after the file
        let cut = Shape { seconds: FIRST + 229.862, loud_to: FIRST + 229.862, ..song(120.0, 0.0) };
        let early = song(126.0, 10.0);
        for (old, new, beats) in [(&old, &new, [0.5, 60.0 / 126.0]), (&cut, &early, [0.5, 60.0 / 126.0])] {
            let pair = pair(old, new);
            let auto = Draft::automatic(&pair);
            for is_chosen in [true, false] {
                let mut draft = auto;
                if is_chosen {
                    draft.choose(&pair, Kind::Blend).unwrap();
                } else if auto.mix.kind != Kind::Blend {
                    continue;
                }
                for (deck, beat) in DECKS.into_iter().zip(beats) {
                    for by in [-1, 1, -4] {
                        let mut moved = draft;
                        moved.step(&pair, deck, by);
                        assert!(clash(old, new, &moved.mix) < 1e-3, "{deck:?} by {by}: {}", clash(old, new, &moved.mix));
                        let mut slid = draft;
                        slid.slide(&pair, deck, draft.anchor(deck) + 1.3 * f64::from(by) * beat, false);
                        assert!(clash(old, new, &slid.mix) < 1e-3, "{deck:?} by {by}: {}", clash(old, new, &slid.mix));
                    }
                }
            }
        }

        let pair = pair(&old, &new);
        for deck in DECKS {
            let mut draft = Draft::automatic(&pair);
            draft.choose(&pair, Kind::Blend).unwrap();
            draft.step(&pair, Deck::Old, -20);
            let other = if deck == Deck::Old { Deck::New } else { Deck::Old };
            let stays = draft.anchor(other);
            draft.slide(&pair, deck, draft.anchor(deck) + 0.12, true);
            assert!(clash(&old, &new, &draft.mix) > 0.1 && draft.anchor(other) == stays);
            let mut also = draft;
            also.step(&pair, other, 1);
            assert!(clash(&old, &new, &also.mix) > 0.1 && also.anchor(deck) == draft.anchor(deck), "the other song leaves it");
            draft.step(&pair, deck, 1);
            assert!(clash(&old, &new, &draft.mix) < 1e-3 && draft.anchor(other) == stays);
        }
    }

    #[test]
    fn a_slow_song_moves_by_a_quarter_of_its_beat_at_most() {
        let (old, new) = (song(172.0, 0.0), song(88.0, 0.0));
        let pair = pair(&old, &new);
        let beat = 60.0 / 88.0;
        for part in [0.1, 0.3, 0.45, 0.55, 0.8] {
            let mut draft = Draft::automatic(&pair);
            draft.choose(&pair, Kind::Drop).unwrap();
            draft.slide(&pair, Deck::New, FIRST + (50.0 + part) * beat, true);
            let before = draft.anchor(Deck::New);
            draft.choose(&pair, Kind::Blend).unwrap();
            assert!((draft.anchor(Deck::New) - before).abs() <= beat / 4.0 + 1e-6, "{part}");
            assert!(clash(&old, &new, &draft.mix) < 1e-3, "{part}");
        }
    }

    #[test]
    fn a_room_without_a_fitting_beat_is_refused() {
        let old = Shape { seconds: 40.0, loud_to: 38.0, ..song(193.0, 0.0) };
        let pair_new = song(193.0, 40.0);
        let pair = pair(&old, &pair_new);
        let mut draft = Draft::automatic(&pair);
        draft.slide(&pair, Deck::New, 60.0, false);
        draft.choose(&pair, Kind::Blend).unwrap();
        draft.slide(&pair, Deck::Old, 35.0, false);
        assert!(draft.last(&pair, 8));
        // 16 bars leave the anchor 0.1 s, between two beats
        let mut before = draft;
        assert!(!draft.may_last(&pair, 16) && !draft.last(&pair, 16));
        assert_eq!(draft, before);
        assert!(before.last(&pair, 4));
    }

    #[test]
    fn without_alt_matched_beats_always_lie_on_each_other() {
        let mut dice = Dice(9);
        let mut matched = 0;
        for round in 0..20_000 {
            let [old, new] = [(); 2].map(|()| if round % 5 == 0 { dice.broken() } else { dice.song() });
            let pair = pair(&old, &new);
            let shapes = pair.shapes();
            let mut draft = Draft::automatic(&pair);
            for _ in 0..30 {
                let before = draft;
                let pick = |dice: &mut Dice, count: usize| (dice.roll() * count as f64) as usize;
                let deck = DECKS[pick(&mut dice, 2)];
                let edit = pick(&mut dice, 4);
                match edit {
                    0 => _ = draft.choose(&pair, KINDS[pick(&mut dice, 6)]),
                    1 => _ = draft.last(&pair, LENGTHS[pick(&mut dice, 4)]),
                    2 => draft.slide(&pair, deck, dice.between(-20.0, 420.0), false),
                    _ => draft.step(&pair, deck, [1, -1, 4, -4][pick(&mut dice, 4)]),
                }
                if draft.mix.tempo != Tempo::SAME {
                    matched += 1;
                    let apart = clash(&shapes[0], &shapes[1], &draft.mix);
                    assert!(apart < 1e-3, "round {round}, edit {edit} {deck:?}, {apart}: {old:?} {new:?} {before:?} {draft:?}");
                }
            }
        }
        assert!(matched > 50_000, "{matched}");
    }

    #[test]
    fn a_place_moves_no_further_than_the_length_needs() {
        let (old, new) = (song(120.0, 0.0), song(126.0, 10.0));
        let pair = pair(&old, &new);
        let mut draft = Draft::automatic(&pair);
        draft.slide(&pair, Deck::New, 40.0, false);
        // beside the beats of both songs, but on each other
        draft.slide(&pair, Deck::Old, 136.12, true);
        draft.slide(&pair, Deck::New, draft.anchor(Deck::New) + 0.1 * draft.mix.tempo.speed, true);
        draft.slide(&pair, Deck::Old, 136.12, true);
        let before = anchors(&draft);
        assert!(clash(&old, &new, &draft.mix) < 1e-3, "{:?}", draft.mix);
        assert!(draft.last(&pair, 16));
        let [end, reached] = anchors(&draft);
        assert!((152.0..152.5).contains(&end) && (reached - before[1]).abs() < 1e-9, "{end} {reached}");
        assert!(clash(&old, &new, &draft.mix) < 1e-3, "{end}");

        // to the edge where there is no beat
        let (old, new) = (without_grid(old), without_grid(new));
        let none = Pair { old: Side { shape: &old, ..pair.old }, new: Side { shape: &new, ..pair.new }, ..pair };
        let mut draft = Draft::kept(Mix { leave: 100.0, length: 4.0, enter: 1.0, tempo: Tempo::SAME, ..draft.mix }, 4, false);
        draft.choose(&none, Kind::Fade).unwrap();
        assert_near(anchors(&draft), [128.0, 8.0], "the edges");
    }

    #[test]
    fn a_cut_lies_before_the_end_of_the_old_song() {
        let new = song(150.0, 0.0);
        let on_beat = Shape { seconds: FIRST + 230.0, loud_to: FIRST + 230.0, ..song(120.0, 0.0) };
        let between = Shape { seconds: FIRST + 230.2, loud_to: FIRST + 230.0, ..on_beat };
        for (old, last) in [(on_beat, FIRST + 229.5), (between, FIRST + 230.0), (without_grid(on_beat), FIRST + 229.5)] {
            let pair = pair(&old, &new);
            for is_free in [false, true] {
                let mut draft = Draft::automatic(&pair);
                draft.slide(&pair, Deck::Old, old.seconds, is_free);
                draft.choose(&pair, Kind::Echo).unwrap();
                assert!((draft.mix.leave - last).abs() < 1e-6, "{}, not {last}", draft.mix.leave);
                draft.slide(&pair, Deck::Old, 500.0, is_free);
                assert!((draft.mix.leave - last).abs() < 1e-6, "{}, not {last}", draft.mix.leave);
            }
        }
        // there is no overlap in which a curve could be heard
        let pair = pair(&on_beat, &new);
        let auto = Draft::automatic(&pair);
        let mut draft = auto;
        draft.set_point(Deck::Old, Lane::Volume, 0, (0.0, 0.5));
        assert!(!draft.add_point(Deck::Old, Lane::Volume, (0.5, 0.5)) && draft == auto && auto.mix.kind == Kind::Echo);
    }

    #[test]
    fn a_slide_stops_at_beats_and_at_the_limits() {
        let (old, new) = (song(120.0, 0.0), song(126.0, 10.0));
        let pair = pair(&old, &new);
        let auto = Draft::automatic(&pair);
        let cases = [(Deck::Old, 0.5, 120.0 + auto.mix.length, 240.0), (Deck::New, 60.0 / 126.0, auto.mix.tempo.passed(auto.mix.length), 120.0)];
        for (deck, beat, from, to) in cases {
            let other = if deck == Deck::Old { Deck::New } else { Deck::Old };
            let at = auto.anchor(deck);
            let slid = |second: f64, is_free: bool| {
                let mut draft = auto;
                draft.slide(&pair, deck, second, is_free);
                assert!(!draft.is_auto && (draft.anchor(other) - auto.anchor(other)).abs() < 1e-9);
                assert!((draft.mix.length - auto.mix.length).abs() < 1e-9 && draft.mix.kind == auto.mix.kind);
                draft.anchor(deck)
            };
            let near = |a: f64, b: f64| assert!((a - b).abs() < 1e-6, "{deck:?}: {a}, not {b}");
            near(slid(at + 3.3 * beat, false), at + 3.0 * beat);
            near(slid(at + 3.3 * beat, true), at + 3.3 * beat);
            for (past, limit) in [(-500.0, from), (f64::NEG_INFINITY, from), (500.0, to), (f64::INFINITY, to)] {
                near(slid(past, true), limit);
                let on_beat = slid(past, false);
                assert!((from - 1e-6..=to + 1e-6).contains(&on_beat) && (on_beat - limit).abs() < beat, "{deck:?}: {on_beat}");
                assert!(((on_beat - FIRST) / beat - ((on_beat - FIRST) / beat).round()).abs() < 1e-6);
            }
            let mut draft = auto;
            draft.step(&pair, deck, 1);
            near(draft.anchor(deck), at + beat);
            draft.step(&pair, deck, -4);
            near(draft.anchor(deck), at - 3.0 * beat);
            draft.step(&pair, deck, i32::MAX);
            near(draft.anchor(deck), slid(500.0, false));

            let mut same = auto;
            same.slide(&pair, deck, f64::NAN, true);
            assert_eq!(same, auto);
        }
    }

    #[test]
    fn a_song_without_a_beat_slides_freely() {
        let (old, new) = (without_grid(song(120.0, 0.0)), song(126.0, 10.0));
        let pair = pair(&old, &new);
        let auto = Draft::automatic(&pair);
        let mut draft = auto;
        draft.slide(&pair, Deck::Old, 201.234, false);
        assert_eq!((draft.mix.kind, draft.mix.length, draft.is_auto), (Kind::Crossfade, 6.0, false));
        assert!((draft.anchor(Deck::Old) - 201.234).abs() < 1e-9);
        // a step is a beat of the other song
        draft.step(&pair, Deck::Old, 2);
        assert!((draft.anchor(Deck::Old) - 201.234 - 120.0 / 126.0).abs() < 1e-9);

        assert!(draft.last(&pair, 4));
        assert_eq!((draft.mix.kind, draft.mix.takeover, draft.mix.tempo), (Kind::Fade, 0.5, Tempo::SAME));
        assert_eq!((draft.mix.old, draft.mix.new), (auto.mix.old, auto.mix.new));
        assert!((draft.mix.length - 16.0 * 60.0 / 126.0).abs() < 1e-9);
        let new = without_grid(new);
        let none = Pair { new: Side { shape: &new, ..pair.new }, ..pair };
        assert!(draft.last(&none, 4) && draft.mix.length == 8.0);
    }

    #[test]
    fn the_first_slide_makes_the_length_whole_bars() {
        let old = song(120.0, 0.0);
        for (intro, bars, length) in [(11.0, 4, 8.0), (14.5, 4, 8.0), (17.0, 8, 16.0), (3.5, 2, 3.5)] {
            let new = Shape { loud_from: FIRST + intro, ..song(100.0, 0.0) };
            let pair = pair(&old, &new);
            let auto = Draft::automatic(&pair);
            let mut draft = auto;
            draft.slide(&pair, Deck::Old, old.loud_to, false);
            assert_eq!((draft.mix.kind, draft.bars), (Kind::Drop, bars), "{intro}");
            assert!((draft.mix.length - length).abs() < 1e-9, "{intro}: {}", draft.mix.length);
            assert_near(anchors(&draft), anchors(&auto), "the places");
        }
    }

    #[test]
    fn kinds_by_hand_sound_like_the_automatic_ones() {
        let (old, new) = (song(120.0, 0.0), song(126.0, 10.0));
        let pair = pair(&old, &new);
        let mut draft = Draft::automatic(&pair);
        let blend = draft.mix;
        let rise = mix(Side { key: None, ..pair.old }, pair.new, FALLBACK);
        draft.choose(&pair, Kind::Rise).unwrap();
        assert_eq!((draft.mix.old, draft.mix.new, draft.mix.takeover), (rise.old, rise.new, 0.6));
        draft.choose(&pair, Kind::Blend).unwrap();
        assert_eq!((draft.mix.old, draft.mix.new, draft.mix.takeover), (blend.old, blend.new, 0.5));
        draft.choose(&pair, Kind::Drop).unwrap();
        assert_eq!((draft.mix.takeover, draft.mix.repeat, draft.mix.length), (1.0, Some(Repeat { every: 0.5, level: 0.3 }), 16.0));
        assert_eq!((draft.mix.new.bass, draft.mix.tempo), (Curve::flat(0.0), Tempo::SAME));
        draft.choose(&pair, Kind::Echo).unwrap();
        assert_eq!((draft.mix.length, draft.mix.repeat, draft.bars), (0.0, Some(Repeat { every: 0.5, level: 0.6 }), 8));
        assert_eq!((draft.mix.old, draft.mix.new), (Voice::PLAIN, Voice::PLAIN));
    }

    #[test]
    fn a_changed_point_makes_the_curves_one_s_own() {
        let (old, new) = (song(120.0, 0.0), song(126.0, 10.0));
        let pair = pair(&old, &new);
        let auto = Draft::automatic(&pair);
        let mut draft = auto;
        draft.set_point(Deck::Old, Lane::Volume, 1, (0.4, 0.9));
        assert_eq!(draft.curve(Deck::Old, Lane::Volume).points()[1], (0.4, 0.9));
        assert_eq!((draft.mix.kind, draft.is_auto, draft.has_own_curves), (Kind::Blend, false, true));
        assert_eq!((draft.mix.leave, draft.mix.enter, draft.mix.new), (auto.mix.leave, auto.mix.enter, auto.mix.new));

        // not past its neighbours at 0 and 0.65, and not out of the range of the lane
        draft.set_point(Deck::Old, Lane::Volume, 1, (0.9, 7.0));
        assert_eq!(draft.curve(Deck::Old, Lane::Volume).points()[1], (0.65, 2.0));
        draft.set_point(Deck::Old, Lane::Volume, 1, (-3.0, -7.0));
        assert_eq!(draft.curve(Deck::Old, Lane::Volume).points()[1], (0.0, 0.0));
        draft.set_point(Deck::New, Lane::Filter, 0, (2.0, -7.0));
        assert_eq!(draft.curve(Deck::New, Lane::Filter).points(), [(1.0, -1.0)]);

        let before = draft;
        assert!(!draft.add_point(Deck::Old, Lane::Volume, (0.5, 0.5)), "a seventh");
        assert!(!draft.remove_point(Deck::New, Lane::Filter, 0), "the last");
        assert!(!draft.remove_point(Deck::Old, Lane::Volume, 6) && !draft.add_point(Deck::New, Lane::Filter, (f32::NAN, 0.0)));
        draft.set_point(Deck::Old, Lane::Volume, 6, (0.5, 0.5));
        draft.set_point(Deck::Old, Lane::Volume, 1, (0.5, f32::NAN));
        assert_eq!(draft, before);

        assert!(draft.add_point(Deck::New, Lane::Filter, (0.25, 3.0)));
        assert_eq!(draft.curve(Deck::New, Lane::Filter).points(), [(0.25, 1.0), (1.0, -1.0)]);
        assert!(draft.remove_point(Deck::New, Lane::Filter, 1));
        assert_eq!(draft.curve(Deck::New, Lane::Filter).points(), [(0.25, 1.0)]);

        let own = draft.mix.new;
        assert!(draft.last(&pair, 4) && draft.mix.new == own && draft.has_own_curves);
        draft.choose(&pair, Kind::Blend).unwrap();
        assert!(!draft.has_own_curves && draft.mix.new.filter == Curve::flat(0.0));
    }

    #[test]
    fn no_edit_makes_a_transition_that_cannot_be_played() {
        const EDGE: f64 = 2e-6;
        let mut dice = Dice(5);
        let mut placed = 0;
        for round in 0..20_000 {
            let is_broken = round % 3 == 0;
            let [old, new] = [(); 2].map(|()| if is_broken { dice.broken() } else { dice.song() });
            let fallback = if is_broken { dice.odd() as f32 } else { FALLBACK };
            let pair = Pair { fallback, ..pair(&old, &new) };
            let mut draft = Draft::automatic(&pair);
            let mut is_placed = false;
            for _ in 0..30 {
                let before = draft;
                let pick = |dice: &mut Dice, count: usize| (dice.roll() * count as f64) as usize;
                let (deck, lane) = (DECKS[pick(&mut dice, 2)], LANES[pick(&mut dice, 3)]);
                let (index, kind, bars) = (pick(&mut dice, 7), KINDS[pick(&mut dice, 6)], LENGTHS[pick(&mut dice, 4)]);
                let is_odd = dice.roll() < 0.1;
                let second = if is_odd { dice.odd() } else { dice.between(-20.0, 420.0) };
                let point = if is_odd { (dice.odd() as f32, dice.odd() as f32) } else { (dice.between(-0.2, 1.2) as f32, dice.between(-2.0, 3.0) as f32) };
                let edit = pick(&mut dice, 7);
                match edit {
                    0 => assert_eq!(draft.may(&pair, kind), draft.choose(&pair, kind)),
                    1 => assert_eq!(draft.may_last(&pair, bars), draft.last(&pair, bars)),
                    2 => draft.slide(&pair, deck, second, dice.roll() < 0.3),
                    3 => draft.step(&pair, deck, [1, -1, 4, -4, i32::MIN, i32::MAX][pick(&mut dice, 6)]),
                    4 => draft.set_point(deck, lane, index, point),
                    5 => _ = draft.add_point(deck, lane, point),
                    _ => _ = draft.remove_point(deck, lane, index),
                }
                is_placed |= edit < 4 && draft != before;
                let what = format!("round {round}, edit {edit} {deck:?} {second}: {old:?} {new:?} {before:?} {draft:?}");
                let mix = draft.mix;
                assert!(numbers(&mix).all(f64::is_finite), "{what}");
                let [old_seconds, new_seconds] = [&old, &new].map(|shape| if shape.seconds > 0.0 && shape.seconds < 1e5 { shape.seconds } else { 0.0 });
                let (end, reached) = (mix.leave + mix.length, mix.enter + mix.tempo.passed(mix.length));
                assert!(mix.leave >= 0.0 && mix.length >= 0.0 && mix.enter >= 0.0 && end <= old_seconds + EDGE && reached <= new_seconds + EDGE, "{what}");
                assert!((mix.tempo.speed - 1.0).abs() <= 0.08 + 1e-9, "{what}");
                assert!(draft.is_auto || mix.leave < old_seconds, "{what}");
                if edit == 0 && draft != before && before.mix.tempo == Tempo::SAME && mix.tempo != Tempo::SAME {
                    let shapes = pair.shapes();
                    assert!(clash(&shapes[0], &shapes[1], &mix) < 1e-3, "{what}");
                }
                if is_placed {
                    placed += 1;
                    assert!(mix.leave + EDGE >= (old_seconds / 2.0).max(2.0) && reached <= new_seconds / 2.0 + EDGE, "{what}");
                }
                for (deck, lane) in DECKS.into_iter().flat_map(|deck| LANES.map(|lane| (deck, lane))) {
                    let curve = draft.curve(deck, lane);
                    let range = match lane {
                        Lane::Volume => 0.0..=2.0,
                        Lane::Bass => 0.0..=1.0,
                        Lane::Filter => -1.0..=1.0,
                    };
                    assert!(!curve.points().is_empty() && curve.points().is_sorted_by(|a, b| a.0 <= b.0), "{what}");
                    assert!(curve.points().iter().all(|(place, value)| (0.0..=1.0).contains(place) && range.contains(value)), "{what}");
                }
            }
        }
        assert!(placed > 200_000, "{placed}");
    }

    #[test]
    fn the_first_beat_moves_the_bars() {
        let shape = Shape { grid: Some(Grid { beat: 0.5, first: 0.75, head: 2.0, tail: 3.0 }), ..song(120.0, 4.0) };
        let first = |at: f64, beat: f64| with_first(shape, at, beat).grid.unwrap().first;
        for (at, wanted) in [(1.25, 1.25), (1.4, 1.25), (0.75, 0.75), (2.25, 0.25), (0.2, 0.25), (101.25, 1.25), (-0.3, 1.75)] {
            assert!((first(at, 0.5) - wanted).abs() < 1e-9, "{at}: {}", first(at, 0.5));
        }
        let moved = with_first(shape, 1.25, 0.5);
        assert_eq!(moved, Shape { grid: moved.grid, ..shape });
        assert_eq!(moved.grid, Some(Grid { first: 1.25, ..shape.grid.unwrap() }));
        assert_eq!(first(1.25, 0.5 * 1.009), 1.25);
        assert_eq!(first(1.25, 0.5 * 1.012), 0.75);
        for (at, beat) in [(1e308, 0.5), (-1e308, 0.5), (f64::NAN, 0.5), (f64::INFINITY, 0.5), (1.25, f64::NAN), (1.25, 0.0)] {
            assert_eq!(with_first(shape, at, beat), shape);
        }
        assert_eq!(with_first(without_grid(shape), 1.25, 0.5), without_grid(shape));
    }

    #[test]
    fn keys_are_named_as_on_the_camelot_wheel() {
        let named = [((10, false), "6B"), ((7, true), "6A"), ((0, false), "8B"), ((9, true), "8A"), ((4, false), "12B"), ((8, true), "1A"), ((11, false), "1B")];
        for (key, name) in named {
            assert_eq!(camelot(key), name);
        }
        let in_words = [((10, false), "B flat major"), ((8, true), "G sharp minor"), ((6, false), "F sharp major"), ((9, true), "A minor")];
        for (key, name) in in_words {
            assert_eq!(key_name(key), name);
        }
    }
}
