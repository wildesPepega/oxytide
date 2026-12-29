//! Which transition two songs get, where it lies and how it sounds.

use super::{Curve, Kind, Mix, Plan, Repeat, Tempo, Voice};
use crate::beat::{Grid, Shape, HAS_BEAT, STEADY};
use crate::lyrics::Line;

#[derive(Clone, Copy)]
pub struct Side<'a> {
    pub shape: &'a Shape,
    /// (0‥11 from C, whether it is minor)
    pub key: Option<(u8, bool)>,
    /// From when to when somebody sings.
    pub sung: &'a [(f64, f64)],
}

/// So many seconds are left out at most, at the end of the old song and at the beginning of the new one.
const LEFT_OUT: f64 = 30.0;
const SKIPPED: f64 = 20.0;
/// The faster tempo is at most so many times the slower one.
const APART: f64 = 1.08;
/// A beat and the sound or the line that begins with it can be measured this many seconds apart.
const SLACK: f64 = 0.015;
/// Seconds of a beat where no song has one.
pub(super) const BEAT: f64 = 0.5;
/// Sums of times differ by less.
pub(super) const ROUNDING: f64 = 1e-6;

/// `fallback`: the length set for the crossfade.
pub fn mix(old: Side, new: Side, fallback: f32) -> Mix {
    let shapes = [old, new].map(|side| in_order(side.shape));
    let [old, new] = [Side { shape: &shapes[0], ..old }, Side { shape: &shapes[1], ..new }];
    // the analysis looks for the beat of the last bars only where the loud part ends
    let has_beat = |grid: &Grid| grid.tail >= HAS_BEAT && old.shape.seconds - old.shape.loud_to <= LEFT_OUT;
    let Some(grid) = old.shape.grid.filter(has_beat) else {
        return crossfade(old.shape, new.shape, fallback);
    };
    let echo = echo(old.shape, &grid, new.shape);
    let wanted = on_the_beat(&old, &grid, &new).or_else(|| under_the_end(old.shape, &grid, new.shape));
    let free = |mix| at_free_place(mix, &old, &grid, &new);
    wanted.and_then(free).or_else(|| free(echo)).unwrap_or(echo)
}

/// The shape with its times inside the song and in their order.
pub(super) fn in_order(shape: &Shape) -> Shape {
    // no longer than a day, as in `Shape::of`
    let seconds = if (0.0..=86_400.0).contains(&shape.seconds) { shape.seconds } else { 0.0 };
    let from = |time: f64, earliest: f64| time.max(earliest).min(seconds);
    let sound_from = from(shape.sound_from, 0.0);
    let loud_from = from(shape.loud_from, sound_from);
    let is_grid = |grid: &Grid| (0.2..=1.5).contains(&grid.beat) && (0.0..=4.0 * grid.beat).contains(&grid.first);
    Shape { seconds, sound_from, loud_from, loud_to: from(shape.loud_to, loud_from), grid: shape.grid.filter(is_grid) }
}

/// Where a transition lies: `leave`, `length` and `enter` of `Mix`.
#[derive(Clone, Copy)]
pub(super) struct Place {
    pub leave: f64,
    pub length: f64,
    pub enter: f64,
}

/// The transition of this kind with its curves, its takeover and its repeats. `beat`: the seconds of one in the old song.
pub(super) fn of_kind(kind: Kind, Place { leave, length, enter }: Place, beat: f64, tempo: Tempo) -> Mix {
    let mut mix = Mix { kind, leave, length, takeover: 0.5, old: Voice::PLAIN, new: Voice::PLAIN, repeat: None, enter, tempo };
    match kind {
        Kind::Blend => {
            let half_a_beat = (beat / 2.0 / length) as f32;
            let (from, to) = (0.5 - half_a_beat, 0.5 + half_a_beat);
            mix.old.volume = Curve::new(&[(0.0, 1.0), (0.5, 1.0), (0.65, 0.891), (0.8, 0.588), (0.9, 0.309), (1.0, 0.0)]);
            mix.old.bass = Curve::new(&[(0.0, 1.0), (from, 1.0), (to, 0.0), (1.0, 0.0)]);
            mix.new.volume = Curve::new(&[(0.0, 0.0), (0.1, 0.309), (0.2, 0.588), (0.35, 0.891), (0.5, 1.0), (1.0, 1.0)]);
            mix.new.bass = Curve::new(&[(0.0, 0.0), (from, 0.0), (to, 1.0), (1.0, 1.0)]);
        }
        Kind::Rise => {
            mix.takeover = 0.6;
            mix.old.volume = Curve::new(&[(0.0, 1.0), (1.0, 0.75)]);
            mix.old.filter = Curve::new(&[(0.0, 0.0), (1.0, 1.0)]);
            mix.new.volume = Curve::new(&[(0.0, 0.0), (0.2, 0.426), (0.4, 0.771), (0.55, 0.935), (0.714, 1.0), (1.0, 1.0)]);
            mix.new.filter = Curve::new(&[(0.0, -1.0), (0.95, 0.0), (1.0, 0.0)]);
        }
        Kind::Drop => {
            mix.takeover = 1.0;
            let eight_beats = (8.0 * beat / length).min(1.0) as f32;
            mix.old.volume = Curve::new(&[(0.0, 1.0), (1.0, 0.55)]);
            mix.old.filter = Curve::new(&[(0.0, 0.0), (1.0 - eight_beats, 0.0), (1.0, 0.73)]);
            mix.new.volume = Curve::new(&[(0.0, 0.0), (0.25, 1.6), (1.0, 1.6)]);
            mix.new.bass = Curve::flat(0.0);
            mix.repeat = Some(Repeat { every: beat, level: 0.3 });
        }
        Kind::Echo => {
            mix.takeover = 0.0;
            mix.repeat = Some(Repeat { every: beat, level: 0.6 });
        }
        Kind::Crossfade | Kind::Fade => {
            let gains = [0.0, 0.2, 0.4, 0.6, 0.8, 1.0].map(|place| (place, super::equal_power(place)));
            // the cosine of a quarter turn is a little below 0
            mix.old.volume = Curve::new(&gains.map(|(place, (old, _))| (place, old.max(0.0))));
            mix.new.volume = Curve::new(&gains.map(|(place, (_, new))| (place, new)));
        }
    }
    mix
}

/// What is heard of two songs that follow each other as `plan` says, in the form of a mix.
pub fn as_planned(plan: Plan) -> Mix {
    of_kind(Kind::Crossfade, Place { leave: plan.start_at, length: plan.fade.into(), enter: 0.0 }, BEAT, Tempo::SAME)
}

/// How fast the new song runs with its beats on those of the old one, half and double counted. Without a speed that fits:
/// how many times the slower tempo the faster one is.
pub(super) fn matched(old: &Grid, new: &Grid) -> Result<f64, f64> {
    let speeds = [1.0, 2.0, 0.5].map(|times| times * new.beat / old.beat);
    let apart = |speed: f64| speed.max(1.0 / speed);
    let nearest = speeds.map(apart).into_iter().fold(f64::INFINITY, f64::min);
    speeds.into_iter().find(|&speed| apart(speed) <= APART).ok_or(nearest)
}

/// At `speed` for the overlap, then back to the song's own tempo over 8 bars.
pub(super) fn back_after(length: f64, speed: f64, new: &Grid) -> Tempo {
    Tempo { speed, hold: length, glide: 32.0 * new.beat }
}

/// Blend or Rise. `None` without two steady beats that fit, without room for 4 bars, or if the new song would begin after
/// its first line.
fn on_the_beat(old: &Side, grid: &Grid, new: &Side) -> Option<Mix> {
    let new_grid = new.shape.grid.filter(|new| new.head >= STEADY && grid.tail >= STEADY)?;
    let speed = matched(grid, &new_grid).ok()?;
    let has_fitting_keys = old.key.zip(new.key).is_some_and(|(old, new)| fit(old, new));
    let kind = if has_fitting_keys { Kind::Blend } else { Kind::Rise };
    let end = nearest_bar(grid, old.shape.loud_to);
    let loud_from = nearest_bar(&new_grid, new.shape.loud_from);
    let sound_from = new.shape.sound_from;
    let first_line = new.sung.iter().map(|line| line.0).fold(f64::INFINITY, f64::min);
    let can_enter = |enter: &f64| *enter >= (sound_from - SLACK).max(0.0) && *enter <= (first_line.max(sound_from) + SLACK).min(SKIPPED);

    [8.0, 4.0].into_iter().find_map(|bars| {
        let length = bars * 4.0 * grid.beat;
        let leave = end - length;
        let places = [loud_from - length * speed, first_from(&new_grid, sound_from, 4.0), first_from(&new_grid, sound_from, 1.0)];
        let enter = places.into_iter().find(can_enter)?;
        let has_room = leave >= old.shape.seconds / 2.0 && enter + length * speed <= new.shape.seconds / 2.0;
        // the last bar can end a few ms after the file
        let length = length.min(old.shape.seconds - leave);
        has_room.then(|| of_kind(kind, Place { leave, length, enter }, grid.beat, back_after(length, speed, &new_grid)))
    })
}

/// Drop. `None` without a quiet intro of the right length and a beat that ends it.
fn under_the_end(old: &Shape, grid: &Grid, new: &Shape) -> Option<Mix> {
    let length = new.loud_from - new.sound_from;
    let has_beat = new.grid.is_some_and(|new| new.head >= HAS_BEAT);
    if !has_beat || !(3.0..=20.0).contains(&length) || new.sound_from > SKIPPED {
        return None;
    }
    let place = Place { leave: old.loud_to - length, length, enter: new.sound_from };
    Some(of_kind(Kind::Drop, place, grid.beat, Tempo::SAME))
}

fn echo(old: &Shape, grid: &Grid, new: &Shape) -> Mix {
    of_kind(Kind::Echo, Place { leave: old.loud_to, length: 0.0, enter: new.sound_from.min(SKIPPED) }, grid.beat, Tempo::SAME)
}

fn crossfade(old: &Shape, new: &Shape, fallback: f32) -> Mix {
    let end = if old.seconds - old.loud_to > LEFT_OUT { old.seconds } else { old.loud_to };
    let enter = new.sound_from.min(SKIPPED);
    let wanted = if fallback.is_finite() { f64::from(fallback.max(0.0)) } else { 0.0 };
    let length = wanted.min(old.seconds / 3.0).min(new.seconds / 3.0).min(end).min(new.seconds - enter);
    of_kind(Kind::Crossfade, Place { leave: end - length, length, enter }, BEAT, Tempo::SAME)
}

/// The transition, or the same up to four bars later or earlier, where it does not disturb the singing.
fn at_free_place(mix: Mix, old: &Side, grid: &Grid, new: &Side) -> Option<Mix> {
    let earliest = if matches!(mix.kind, Kind::Blend | Kind::Rise) { old.shape.seconds / 2.0 } else { 0.0 };
    let places = [0.0, 1.0, 2.0, 3.0, 4.0, -1.0, -2.0, -3.0, -4.0].map(|bars| mix.leave + bars * 4.0 * grid.beat);
    let is_free = |leave: &f64| {
        let end = leave + mix.length;
        let is_in_song = *leave >= earliest && (-ROUNDING..=LEFT_OUT + ROUNDING).contains(&(old.shape.seconds - end));
        let is_cut = old.sung.iter().any(|&(from, to)| from < end && end < to);
        is_in_song && !is_cut && sung_by_both(&Mix { leave: *leave, ..mix }, old.sung, new.sung) <= grid.beat
    };
    places.into_iter().find(is_free).map(|leave| Mix { leave, ..mix })
}

/// Seconds of the overlap in which both songs are sung.
fn sung_by_both(mix: &Mix, old: &[(f64, f64)], new: &[(f64, f64)]) -> f64 {
    let heard = |time: f64| mix.leave + (time - mix.enter) / mix.tempo.speed;
    let new = new.iter().map(|&(from, to)| (heard(from).max(mix.leave), heard(to).min(mix.leave + mix.length)));
    new.flat_map(|(from, to)| old.iter().map(move |line| (to.min(line.1) - from.max(line.0)).max(0.0))).sum()
}

fn nearest_bar(grid: &Grid, time: f64) -> f64 {
    let bar = 4.0 * grid.beat;
    grid.first + ((time - grid.first) / bar).round() * bar
}

/// The first beat from `time` on, of those that lie `beats` apart and have a first beat of a bar among them.
fn first_from(grid: &Grid, time: f64, beats: f64) -> f64 {
    let step = beats * grid.beat;
    let earliest = (time - SLACK).max(0.0);
    (grid.first + ((earliest - grid.first) / step).ceil() * step).max(0.0)
}

/// The major key with the same notes, 0‥11 from C.
pub(super) fn major((tonic, is_minor): (u8, bool)) -> u8 {
    (tonic % 12 + if is_minor { 3 } else { 0 }) % 12
}

/// Whether two keys are equal, relative (A minor and C major) or a fifth apart.
fn fit(old: (u8, bool), new: (u8, bool)) -> bool {
    let apart = (major(old) + 12 - major(new)) % 12;
    apart == 0 || old.1 == new.1 && matches!(apart, 5 | 7)
}

/// From names as "FSharp" or "Eb" and "MAJOR" or "MINOR". Other scales are not known.
pub fn key_of(key: Option<&str>, scale: Option<&str>) -> Option<(u8, bool)> {
    let mut letters = key?.trim().chars();
    let tonic = match letters.next()?.to_ascii_uppercase() {
        'C' => 0,
        'D' => 2,
        'E' => 4,
        'F' => 5,
        'G' => 7,
        'A' => 9,
        'B' => 11,
        _ => return None,
    };
    let up = match letters.as_str().to_ascii_lowercase().as_str() {
        "" => 0,
        "#" | "sharp" => 1,
        "b" | "flat" => 11,
        _ => return None,
    };
    let is_minor = match scale?.trim().to_ascii_lowercase().as_str() {
        "major" => false,
        "minor" => true,
        _ => return None,
    };
    Some(((tonic + up) % 12, is_minor))
}

/// From when to when somebody sings. Without times for the words a line ends when they can have been sung, because
/// `Line::end` is where the next one begins.
pub fn sung(lines: &[Line]) -> Vec<(f64, f64)> {
    let end = |line: &Line| match line.sung.as_ref().and_then(|words| words.last()) {
        Some(word) => word.1,
        None => line.end.min(line.start + 1.0 + 0.4 * line.words.len() as f64),
    };
    lines.iter().filter(|line| !line.words.is_empty()).map(|line| (line.start, end(line))).collect()
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    const LONG_INTRO: Shape = Shape {
        seconds: 277.0,
        sound_from: 0.097,
        loud_from: 16.31,
        loud_to: 258.44,
        grid: Some(Grid { beat: 60.0 / 111.01, first: 1.177, head: 1.73, tail: 2.08 }),
    };
    const SHORT_INTRO: Shape = Shape {
        seconds: 230.2,
        sound_from: 0.0,
        loud_from: 8.34,
        loud_to: 228.80,
        grid: Some(Grid { beat: 60.0 / 172.0, first: 1.363, head: 2.82, tail: 2.51 }),
    };
    pub const C_MAJOR: Option<(u8, bool)> = Some((0, false));
    pub const FALLBACK: f32 = 6.0;
    pub const FIRST: f64 = 0.02;

    /// Steady, 240 s long, loud from its bar `intro` on until about 10 s before its end.
    pub fn song(bpm: f64, intro: f64) -> Shape {
        let beat = 60.0 / bpm;
        let bar = 4.0 * beat;
        Shape {
            seconds: 240.0,
            sound_from: FIRST,
            loud_from: FIRST + intro * bar,
            loud_to: FIRST + (230.0 / bar).floor() * bar,
            grid: Some(Grid { beat, first: FIRST, head: 3.0, tail: 3.0 }),
        }
    }

    /// As `shape`, with other shares of its beat at its beginning and its end.
    fn with_shares(shape: Shape, head: f32, tail: f32) -> Shape {
        Shape { grid: shape.grid.map(|grid| Grid { head, tail, ..grid }), ..shape }
    }

    fn quiet_for(seconds: f64) -> Shape {
        Shape { loud_from: FIRST + seconds, ..song(100.0, 0.0) }
    }

    fn side<'a>(shape: &'a Shape, sung: &'a [(f64, f64)]) -> Side<'a> {
        Side { shape, key: C_MAJOR, sung }
    }

    fn mixed(old: &Shape, new: &Shape) -> Mix {
        mix(side(old, &[]), side(new, &[]), FALLBACK)
    }

    fn sung_mix(old: &Shape, sung: &[(f64, f64)], new: &Shape, new_sung: &[(f64, f64)]) -> Mix {
        mix(side(old, sung), side(new, new_sung), FALLBACK)
    }

    fn near(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-3
    }

    /// Seconds from `time` to the nearest place that is `beats` beats from another, counted from `first`.
    pub fn off(shape: &Shape, time: f64, beats: f64) -> f64 {
        let grid = shape.grid.unwrap();
        let step = beats * grid.beat;
        let place = (time - grid.first).rem_euclid(step);
        place.min(step - place)
    }

    #[test]
    fn a_quiet_intro_ends_where_the_loud_part_of_the_old_song_ends() {
        for (old, new) in [(LONG_INTRO, SHORT_INTRO), (SHORT_INTRO, LONG_INTRO)] {
            let mix = mixed(&old, &new);
            assert_eq!((mix.kind, mix.enter, mix.takeover, mix.tempo), (Kind::Drop, new.sound_from, 1.0, Tempo::SAME));
            let loud = mix.leave + new.loud_from - mix.enter;
            assert!((loud - old.loud_to).abs() < 0.01, "loud at {loud}");
            assert!((mix.leave + mix.length - loud).abs() < 1e-9);
        }
    }

    #[test]
    fn what_is_known_decides_the_kind() {
        let old = song(120.0, 0.0);
        let steady = |bpm| song(bpm, 10.0);
        let loud_at_once = |bpm| song(bpm, 0.0);
        let at_end = |tail| with_shares(old, 3.0, tail);
        let cases = [
            ("the same tempo", old, steady(120.0), Kind::Blend),
            ("7.9 % faster", old, steady(120.0 * 1.079), Kind::Blend),
            ("8.1 % faster", old, loud_at_once(120.0 * 1.081), Kind::Echo),
            ("7.9 % slower", old, steady(120.0 / 1.079), Kind::Blend),
            ("8.1 % slower", old, loud_at_once(120.0 / 1.081), Kind::Echo),
            ("half the tempo", song(172.0, 0.0), steady(88.0), Kind::Blend),
            ("double the tempo", song(88.0, 0.0), steady(172.0), Kind::Blend),
            ("a third more", old, loud_at_once(160.0), Kind::Echo),
            ("no steady beat in the new song", old, with_shares(loud_at_once(120.0), 1.99, 3.0), Kind::Echo),
            ("no steady beat in the old song", at_end(1.99), loud_at_once(120.0), Kind::Echo),
            ("no beat at the end of the old song", at_end(1.59), steady(120.0), Kind::Crossfade),
            ("an end that lies elsewhere", at_end(0.0), steady(120.0), Kind::Crossfade),
            ("no beat in the old song", Shape { grid: None, ..old }, steady(120.0), Kind::Crossfade),
            ("no beat in the new song", old, Shape { grid: None, ..loud_at_once(120.0) }, Kind::Echo),
            ("an intro of 2.9 s", old, quiet_for(2.9), Kind::Echo),
            ("an intro of 3.1 s", old, quiet_for(3.1), Kind::Drop),
            ("an intro of 19.9 s", old, quiet_for(19.9), Kind::Drop),
            ("an intro of 20.1 s", old, quiet_for(20.1), Kind::Echo),
            ("a quiet intro with just a beat", old, with_shares(quiet_for(8.0), 1.6, 3.0), Kind::Drop),
            ("a quiet intro with less than a beat", old, with_shares(quiet_for(8.0), 1.59, 3.0), Kind::Echo),
            ("a quiet intro beside the grid", old, with_shares(quiet_for(8.0), 0.0, 3.0), Kind::Echo),
            ("a quiet intro without a grid", old, Shape { grid: None, ..quiet_for(8.0) }, Kind::Echo),
        ];
        for (what, old, new, kind) in cases {
            assert_eq!(mixed(&old, &new).kind, kind, "{what}");
        }
    }

    #[test]
    fn keys_that_fit_make_a_blend_and_all_others_a_rise() {
        let shape = song(120.0, 10.0);
        let kind = |old, new| mix(Side { key: old, ..side(&shape, &[]) }, Side { key: new, ..side(&shape, &[]) }, FALLBACK).kind;
        let (a_minor, e_minor, g_major, f_major, d_major) = (Some((9, true)), Some((4, true)), Some((7, false)), Some((5, false)), Some((2, false)));
        for (old, new) in [(C_MAJOR, C_MAJOR), (C_MAJOR, a_minor), (C_MAJOR, g_major), (C_MAJOR, f_major), (a_minor, e_minor), (e_minor, g_major)] {
            assert_eq!([kind(old, new), kind(new, old)], [Kind::Blend; 2], "{old:?} {new:?}");
        }
        for (old, new) in [(C_MAJOR, None), (None, None), (C_MAJOR, d_major), (C_MAJOR, e_minor), (C_MAJOR, Some((0, true))), (a_minor, g_major)] {
            assert_eq!([kind(old, new), kind(new, old)], [Kind::Rise; 2], "{old:?} {new:?}");
        }
    }

    #[test]
    fn the_beats_lie_on_each_other() {
        for (old_bpm, new_bpm, intro) in [(120.0, 126.0, 10.0), (120.0, 126.0, 0.0), (126.0, 120.0, 3.0), (172.0, 88.0, 5.0), (88.0, 172.0, 17.0)] {
            let (old, mut new) = (song(old_bpm, 2.0), song(new_bpm, intro));
            // sound and beats before the first beat of a bar
            new.sound_from = 0.0;
            new.grid.as_mut().unwrap().first += 1.3;
            new.loud_from += 1.3;
            // 8 bars before the end of the loud part lie in the first half of this one
            let bar = 240.0 / old_bpm;
            let loud_to = FIRST + ((20.0 / bar).ceil() + 11.0) * bar;
            let short = Shape { seconds: loud_to + 20.0, loud_to, ..old };
            for (old, bars) in [(old, 8.0), (short, 4.0)] {
                let mix = mixed(&old, &new);
                assert!(mix.kind == Kind::Blend && near(mix.length, bars * bar), "{old_bpm} into {new_bpm}, {bars} bars: {mix:?}");
                assert!((mix.tempo.speed - 1.0).abs() <= 0.08);
                for heard in [0.0, mix.length / 2.0, mix.length] {
                    let asides = [off(&old, mix.leave + heard, 4.0), off(&new, mix.enter + mix.tempo.passed(heard), 4.0)];
                    assert!(asides.iter().all(|&aside| aside < 1e-3), "{old_bpm} into {new_bpm}, {bars} bars, after {heard}: {asides:?}");
                }
            }
        }
    }

    #[test]
    fn a_blend_ends_with_the_last_loud_bar_and_the_bar_that_gets_loud() {
        let (old, new) = (song(120.0, 0.0), song(126.0, 10.0));
        let mix = mixed(&old, &new);
        assert!(near(mix.length, 16.0) && near(mix.leave + mix.length, old.loud_to), "{mix:?}");
        assert!(near(mix.enter + mix.tempo.passed(mix.length), new.loud_from), "{mix:?}");
        assert_eq!((mix.takeover, mix.tempo.hold, mix.repeat), (0.5, mix.length, None));
        assert!(near(mix.tempo.speed, 120.0 / 126.0) && near(mix.tempo.glide, 32.0 * 60.0 / 126.0));

        // there is no room for 8 bars before the loud part, or they would leave out more than 20 s
        for new in [song(126.0, 7.0), song(126.0, 0.0), song(126.0, 19.0)] {
            assert!(near(mixed(&old, &new).enter, FIRST), "{new:?}");
        }
        let rise = super::mix(Side { key: None, ..side(&old, &[]) }, side(&new, &[]), FALLBACK);
        assert_eq!((rise.kind, rise.leave, rise.length, rise.enter, rise.tempo), (Kind::Rise, mix.leave, mix.length, mix.enter, mix.tempo));
        assert_eq!(rise.takeover, 0.6);
    }

    #[test]
    fn places_beside_the_grid_are_moved_to_it() {
        let (old, new) = (song(120.0, 0.0), song(126.0, 10.0));
        let beside = mixed(&Shape { loud_to: old.loud_to - 0.012, ..old }, &Shape { loud_from: new.loud_from + 0.012, ..new });
        let on = mixed(&old, &new);
        assert!(near(beside.leave, on.leave) && near(beside.enter, on.enter), "{beside:?}");

        // the last bar ends 10 ms after the file
        let cut = Shape { seconds: old.loud_to - 0.01, loud_to: old.loud_to - 0.01, ..old };
        let mix = mixed(&cut, &new);
        assert!(near(mix.leave, on.leave) && mix.leave + mix.length <= cut.seconds + 1e-9, "{mix:?}");
        // the first bar begins 10 ms before the file
        let grid = Grid { first: 8.0 / 4.2 - 0.01, ..new.grid.unwrap() };
        let early = Shape { sound_from: 0.0, loud_from: 0.0, grid: Some(grid), ..new };
        let mix = mixed(&old, &early);
        assert!(mix.kind == Kind::Blend && near(mix.enter, grid.first), "{mix:?}");
        // the first sound is measured 8 ms after the bar that begins with it
        let measured = Shape { sound_from: FIRST + 0.008, ..song(126.0, 5.0) };
        assert!(near(mixed(&old, &measured).enter, FIRST));
    }

    #[test]
    fn a_song_that_is_loud_to_its_end_is_not_left_early() {
        // `a - b + b` is more than `a` for a few of these
        for step in 0..1000 {
            let seconds = 200.1 + 0.07 * f64::from(step);
            let old = Shape { seconds, loud_to: seconds, ..song(120.0, 0.0) };
            let mix = mixed(&old, &quiet_for(5.0 + 0.013 * f64::from(step)));
            assert!(mix.kind == Kind::Drop && near(mix.leave + mix.length, seconds), "{mix:?}");
        }
    }

    #[test]
    fn songs_without_room_for_8_bars_get_4_or_another_kind() {
        let old = song(80.0, 0.0);
        let short = |seconds| Shape { seconds, loud_to: FIRST + 60.0, ..song(80.0, 0.0) };
        let roomy = mixed(&short(70.0), &old);
        assert!(roomy.kind == Kind::Blend && near(roomy.length, 24.0), "{roomy:?}");
        let tight = mixed(&short(80.0), &old);
        assert!(tight.kind == Kind::Blend && near(tight.length, 12.0) && near(tight.leave, FIRST + 48.0), "{tight:?}");
        let tight = mixed(&old, &Shape { seconds: 40.0, ..short(40.0) });
        assert!(tight.kind == Kind::Blend && near(tight.length, 12.0), "{tight:?}");
        assert_eq!(mixed(&old, &short(20.0)).kind, Kind::Echo);
        assert_eq!(mixed(&old, &Shape { loud_from: FIRST + 6.0, ..short(20.0) }).kind, Kind::Drop);
    }

    #[test]
    fn an_echo_cuts_on_the_beat_and_repeats_it() {
        let (old, new) = (song(120.0, 0.0), song(150.0, 0.0));
        let mix = mixed(&old, &new);
        assert_eq!((mix.kind, mix.leave, mix.length, mix.takeover, mix.enter), (Kind::Echo, old.loud_to, 0.0, 0.0, FIRST));
        assert_eq!((mix.repeat, mix.tempo), (Some(Repeat { every: 0.5, level: 0.6 }), Tempo::SAME));
        assert_eq!((mix.old, mix.new), (Voice::PLAIN, Voice::PLAIN));
        let late = Shape { sound_from: 25.0, loud_from: 25.0, ..new };
        assert_eq!((mixed(&old, &late).kind, mixed(&old, &late).enter), (Kind::Echo, 20.0));
    }

    #[test]
    fn a_crossfade_begins_before_the_old_song_fades_out() {
        let new = Shape { sound_from: 1.5, loud_from: 2.0, grid: None, ..song(120.0, 0.0) };
        let old = |loud_to| Shape { loud_to, grid: None, ..song(120.0, 0.0) };
        let mix = mixed(&old(215.0), &new);
        assert_eq!((mix.kind, mix.leave, mix.length, mix.enter, mix.takeover), (Kind::Crossfade, 209.0, 6.0, 1.5, 0.5));
        assert_eq!((mix.repeat, mix.tempo), (None, Tempo::SAME));
        assert_eq!(mixed(&old(209.0), &new).leave, 234.0);
        let short = Shape { seconds: 12.0, loud_to: 12.0, ..new };
        assert_eq!([mixed(&old(215.0), &short).length, mixed(&short, &new).length], [4.0; 2]);
        // a beat is looked for only before the end of the loud part
        assert_eq!(mixed(&Shape { loud_to: 208.02, ..song(120.0, 0.0) }, &song(120.0, 10.0)).kind, Kind::Crossfade);
    }

    fn values(curve: Curve, places: &[f32]) -> Vec<f32> {
        places.iter().map(|&place| (curve.at(place) * 1000.0).round() / 1000.0).collect()
    }

    #[test]
    fn each_kind_has_its_curves() {
        let (old, new) = (song(120.0, 0.0), song(120.0, 10.0));
        let blend = mixed(&old, &new);
        assert_eq!(values(blend.old.volume, &[0.0, 0.5, 0.65, 0.8, 0.9, 1.0]), [1.0, 1.0, 0.891, 0.588, 0.309, 0.0]);
        assert_eq!(values(blend.new.volume, &[0.0, 0.1, 0.2, 0.35, 0.5, 1.0]), [0.0, 0.309, 0.588, 0.891, 1.0, 1.0]);
        // the bass changes hands within one of the 32 beats
        let around = [0.0, 0.5 - 1.0 / 64.0, 0.5, 0.5 + 1.0 / 64.0, 1.0];
        assert_eq!(values(blend.old.bass, &around), [1.0, 1.0, 0.5, 0.0, 0.0]);
        assert_eq!(values(blend.new.bass, &around), [0.0, 0.0, 0.5, 1.0, 1.0]);
        assert_eq!([blend.old.filter, blend.new.filter], [Voice::PLAIN.filter; 2]);

        let rise = mix(Side { key: None, ..side(&old, &[]) }, side(&new, &[]), FALLBACK);
        assert_eq!(values(rise.old.volume, &[0.0, 0.5, 1.0]), [1.0, 0.875, 0.75]);
        assert_eq!(values(rise.old.filter, &[0.0, 0.5, 1.0]), [0.0, 0.5, 1.0]);
        assert_eq!(values(rise.new.volume, &[0.0, 0.2, 0.4, 0.55, 0.714, 1.0]), [0.0, 0.426, 0.771, 0.935, 1.0, 1.0]);
        assert_eq!(values(rise.new.filter, &[0.0, 0.475, 0.95, 1.0]), [-1.0, -0.5, 0.0, 0.0]);
        assert_eq!([rise.old.bass, rise.new.bass], [Voice::PLAIN.bass; 2]);

        // eight beats of the old song are 4 s
        let drop = mixed(&old, &quiet_for(16.0));
        assert_eq!(values(drop.old.volume, &[0.0, 1.0]), [1.0, 0.55]);
        assert_eq!(values(drop.old.filter, &[0.0, 0.75, 0.875, 1.0]), [0.0, 0.0, 0.365, 0.73]);
        assert_eq!(values(drop.new.volume, &[0.0, 0.125, 0.25, 1.0]), [0.0, 0.8, 1.6, 1.6]);
        assert_eq!((drop.new.bass, drop.repeat), (Curve::flat(0.0), Some(Repeat { every: 0.5, level: 0.3 })));
        assert_eq!(values(mixed(&old, &quiet_for(3.1)).old.filter, &[0.0, 0.5, 1.0]), [0.0, 0.365, 0.73]);

        let fade = mixed(&Shape { grid: None, ..old }, &new);
        assert_eq!(values(fade.old.volume, &[0.0, 0.2, 0.4, 0.6, 0.8, 1.0]), [1.0, 0.951, 0.809, 0.588, 0.309, 0.0]);
        assert_eq!(values(fade.new.volume, &[0.0, 0.2, 0.4, 0.6, 0.8, 1.0]), [0.0, 0.309, 0.588, 0.809, 0.951, 1.0]);
    }

    /// Bars that a line of the old song from `from` to `to`, counted in bars from its end, moves the transition by.
    fn moved(new: &Shape, sung: &[(f64, f64)]) -> (Kind, f64) {
        let old = song(120.0, 0.0);
        let sung: Vec<_> = sung.iter().map(|&(from, to)| (old.loud_to + 2.0 * from, old.loud_to + 2.0 * to)).collect();
        let mix = sung_mix(&old, &sung, new, &[]);
        (mix.kind, (mix.leave + mix.length - old.loud_to) / 2.0)
    }

    #[test]
    fn a_line_over_the_end_moves_it_by_whole_bars() {
        let kinds = [(song(120.0, 10.0), Kind::Blend), (quiet_for(8.0), Kind::Drop), (song(150.0, 0.0), Kind::Echo)];
        for (new, kind) in kinds {
            for (sung, bars) in [
                (&[][..], 0.0),
                (&[(-3.0, -0.1), (0.1, 2.0)], 0.0),
                (&[(-0.5, 0.5)], 1.0),
                (&[(-1.5, 1.5), (1.6, 2.5)], 3.0),
                (&[(-0.5, 3.9)], 4.0),
                (&[(-0.5, 4.5)], -1.0),
                (&[(-1.5, 0.5), (0.5, 4.5)], -2.0),
                (&[(-3.5, 4.5)], -4.0),
            ] {
                let (got, by) = moved(&new, sung);
                assert!(got == kind && near(by, bars), "{kind:?} {sung:?}: {got:?} moved by {by}");
            }
            let (got, by) = moved(&new, &[(-4.5, 4.5)]);
            assert!(got == Kind::Echo && near(by, 0.0), "{kind:?}: {got:?} moved by {by}");
        }
    }

    #[test]
    fn a_moved_end_stays_inside_the_song_and_leaves_out_no_more_than_30_s() {
        let old = song(120.0, 0.0);
        let line = [(old.loud_to - 1.0, old.loud_to + 1.0)];
        let ends = Shape { seconds: old.loud_to + 1.0, ..old };
        let late = Shape { seconds: old.loud_to + 29.0, ..old };
        let over = [(old.loud_to - 1.0, old.loud_to + 20.0)];
        for new in [song(120.0, 10.0), quiet_for(8.0), song(150.0, 0.0)] {
            let mix = sung_mix(&ends, &line, &new, &[]);
            assert!(near(mix.leave + mix.length, old.loud_to - 2.0), "{mix:?}");
            let mix = sung_mix(&late, &over, &new, &[]);
            assert!(mix.kind == Kind::Echo && near(mix.leave, old.loud_to), "{mix:?}");
        }
    }

    #[test]
    fn two_voices_do_not_overlap() {
        let (old, new) = (song(120.0, 0.0), song(120.0, 10.0));
        // both sing from the middle of the overlap on, for `seconds`
        let both = |seconds: f64, new: &Shape| {
            let mix = mixed(&old, new);
            let (from, enters) = (mix.leave + 4.0, mix.enter + 4.0);
            sung_mix(&old, &[(from, from + seconds)], new, &[(enters, enters + 2.0)])
        };
        assert_eq!([both(0.4, &new).kind, both(0.4, &quiet_for(16.0)).kind], [Kind::Blend, Kind::Drop]);
        // one bar later the old line is over before the new one begins
        let moved = both(1.9, &new);
        assert!(moved.kind == Kind::Blend && near(moved.leave + moved.length, old.loud_to + 2.0), "{moved:?}");

        // four bars and more on both sides
        let sings = [(old.loud_to - 40.0, old.loud_to - 0.1)];
        for new in [new, quiet_for(16.0)] {
            let start = mixed(&old, &new).enter;
            let mix = sung_mix(&old, &sings, &new, &[(start + 0.1, start + 15.0)]);
            assert!(mix.kind == Kind::Echo && near(mix.leave, old.loud_to), "{mix:?}");
        }
    }

    #[test]
    fn the_new_song_begins_before_its_first_line() {
        let (old, new) = (song(120.0, 0.0), song(120.0, 10.0));
        let enter = mixed(&old, &new).enter;
        assert!(near(enter, FIRST + 4.0));
        let with_line = |new: &Shape, from: f64| sung_mix(&old, &[], new, &[(from + 9.0, from + 10.0), (from, from + 1.0)]);
        assert!(near(with_line(&new, enter + 0.1).enter, enter));
        let earlier = with_line(&new, enter - 0.1);
        assert!(earlier.kind == Kind::Blend && near(earlier.enter, FIRST), "{earlier:?}");

        // the first bar begins after the line, a beat before it does not
        let mut upbeat = new;
        upbeat.sound_from = 0.0;
        upbeat.grid.as_mut().unwrap().first = 1.02;
        upbeat.loud_from += 1.0;
        let mix = with_line(&upbeat, 0.8);
        assert!(mix.kind == Kind::Blend && near(mix.enter, FIRST), "{mix:?}");
        // not even a beat
        upbeat.grid.as_mut().unwrap().first = 1.3;
        let quiet = with_line(&Shape { loud_from: 15.3, ..upbeat }, 0.1);
        assert_eq!((quiet.kind, quiet.enter), (Kind::Drop, 0.0));
        let loud = with_line(&Shape { loud_from: 1.3, ..upbeat }, 0.1);
        assert_eq!((loud.kind, loud.enter), (Kind::Echo, 0.0));

        // the line and the bar that begin together are measured a few ms apart
        upbeat.grid.as_mut().unwrap().first = 0.005;
        let mix = with_line(&Shape { loud_from: 0.005, ..upbeat }, 0.0);
        assert!(mix.kind == Kind::Blend && near(mix.enter, 0.005), "{mix:?}");
        assert!(near(with_line(&new, enter - 0.01).enter, enter));
        assert!(near(with_line(&new, enter - 0.02).enter, FIRST));
        // a line cannot be heard before the first sound
        assert_eq!(with_line(&new, 0.0).kind, Kind::Blend);
    }

    #[test]
    fn keys_are_read_as_tidal_writes_them() {
        let known = [
            ("C", "MAJOR", (0, false)),
            ("D", "MAJOR", (2, false)),
            ("Eb", "MINOR", (3, true)),
            ("FSharp", "MAJOR", (6, false)),
            ("F#", "MAJOR", (6, false)),
            ("BFlat", "minor", (10, true)),
            ("B", "MINOR", (11, true)),
            ("Cb", "MAJOR", (11, false)),
            ("B#", "MAJOR", (0, false)),
        ];
        for (key, scale, wanted) in known {
            assert_eq!(key_of(Some(key), Some(scale)), Some(wanted), "{key} {scale}");
        }
        for (key, scale) in [("H", "MAJOR"), ("", "MAJOR"), ("Dx", "MAJOR"), ("♯", "MAJOR"), ("UNKNOWN", "MAJOR"), ("D", "DORIAN"), ("D", "")] {
            assert_eq!(key_of(Some(key), Some(scale)), None, "{key} {scale}");
        }
        assert_eq!([key_of(None, Some("MAJOR")), key_of(Some("D"), None)], [None; 2]);
    }

    #[test]
    fn a_line_is_sung_no_longer_than_its_words_take() {
        let line = |start: f64, end: f64, text: &str| Line { start, end, words: text.split_whitespace().map(str::to_string).collect(), sung: None };
        let words = Line { sung: Some(vec![(20.0, 20.4), (20.5, 26.0)]), ..line(20.0, 40.0, "one two") };
        let lines = [line(1.0, 2.5, "one two three four"), line(5.0, 15.0, "one two three four five"), line(15.0, 20.0, ""), words];
        assert_eq!(sung(&lines), [(1.0, 2.5), (5.0, 8.0), (20.0, 26.0)]);
        assert!(sung(&[]).is_empty());
    }

    pub struct Dice(pub u64);

    impl Dice {
        /// 0‥1
        pub fn roll(&mut self) -> f64 {
            self.0 = self.0.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            (self.0 >> 40) as f64 / (1_u64 << 24) as f64
        }

        pub fn between(&mut self, from: f64, to: f64) -> f64 {
            from + (to - from) * self.roll()
        }

        pub fn odd(&mut self) -> f64 {
            [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, -1.0, 0.0, 1e-9, 1e300, -1e300][(self.roll() * 8.0) as usize]
        }

        /// As the analysis gives it, now and then for a very short song.
        pub fn song(&mut self) -> Shape {
            let seconds = if self.roll() < 0.1 { self.between(0.0, 60.0) } else { self.between(60.0, 400.0) };
            let bpm = [self.between(60.0, 200.0), self.between(116.0, 124.0)][usize::from(self.roll() < 0.5)];
            let bar = 240.0 / bpm;
            let first = self.between(0.0, bar);
            let bars = ((seconds - first) / bar).max(0.0);
            let from = (self.roll() * self.roll() * bars.min(20.0)).floor();
            let to = (bars - (self.roll() * 18.0).floor()).max(from + 1.0).floor();
            let on = |bars: f64| (first + bars * bar).min(seconds);
            let [head, tail] = [(); 2].map(|()| if self.roll() < 0.1 { 0.0 } else { self.between(1.5, 5.0) as f32 });
            let grid = (self.roll() < 0.95).then_some(Grid { beat: bar / 4.0, first, head, tail });
            Shape { seconds, sound_from: self.between(0.0, on(from)), loud_from: on(from), loud_to: on(to), grid }
        }

        pub fn broken(&mut self) -> Shape {
            let Shape { mut seconds, mut sound_from, mut loud_from, mut loud_to, mut grid } = self.song();
            if self.roll() < 0.3 {
                (loud_from, loud_to) = (loud_to, loud_from);
            }
            for time in [&mut seconds, &mut sound_from, &mut loud_from, &mut loud_to] {
                if self.roll() < 0.25 {
                    *time = self.odd();
                }
            }
            if let Some(grid) = &mut grid {
                for time in [&mut grid.beat, &mut grid.first] {
                    if self.roll() < 0.2 {
                        *time = self.odd();
                    }
                }
                for share in [&mut grid.head, &mut grid.tail] {
                    if self.roll() < 0.1 {
                        *share = self.odd() as f32;
                    }
                }
            }
            Shape { seconds, sound_from, loud_from, loud_to, grid }
        }

        fn lines(&mut self, seconds: f64) -> Vec<(f64, f64)> {
            let count = (self.roll() * 40.0) as usize * usize::from(self.roll() < 0.7);
            let line = |dice: &mut Self| {
                let from = dice.roll() * seconds;
                (from, from + dice.between(0.5, 6.0))
            };
            (0..count).map(|_| if self.roll() < 0.02 { (self.odd(), self.odd()) } else { line(self) }).collect()
        }
    }

    pub fn numbers(mix: &Mix) -> impl Iterator<Item = f64> {
        let voices = [mix.old, mix.new];
        let curves = voices.into_iter().flat_map(|voice| [voice.volume, voice.bass, voice.filter]);
        let points = curves.flat_map(|curve| curve.points).flat_map(|(place, value)| [place, value].map(f64::from));
        let repeat = mix.repeat.map_or([0.0; 2], |repeat| [repeat.every, f64::from(repeat.level)]);
        let places = [mix.leave, mix.length, f64::from(mix.takeover), mix.enter, mix.tempo.speed, mix.tempo.hold, mix.tempo.glide];
        points.chain(repeat).chain(places)
    }

    #[test]
    fn no_shape_gives_a_transition_that_cannot_be_played() {
        const EDGE: f64 = 1e-6;
        let mut dice = Dice(3);
        let mut kinds = [0; 5];
        for round in 0..20_000 {
            let is_broken = round % 4 == 0;
            let [old, new] = [(); 2].map(|()| if is_broken { dice.broken() } else { dice.song() });
            let [old_sung, new_sung] = [&old, &new].map(|shape| dice.lines(shape.seconds));
            let key = |dice: &mut Dice| (dice.roll() < 0.8).then(|| ((dice.roll() * 12.0) as u8, dice.roll() < 0.5));
            let fallback = if is_broken { dice.odd() as f32 } else { FALLBACK };
            let sides = [Side { shape: &old, key: key(&mut dice), sung: &old_sung }, Side { shape: &new, key: key(&mut dice), sung: &new_sung }];
            let mix = mix(sides[0], sides[1], fallback);
            let what = format!("round {round}: {old:?} {new:?} {mix:?}");
            kinds[mix.kind as usize] += usize::from(!is_broken);

            assert!(numbers(&mix).all(f64::is_finite), "{what}");
            let [old_seconds, new_seconds] = [&old, &new].map(|shape| if shape.seconds > 0.0 && shape.seconds < 1e5 { shape.seconds } else { 0.0 });
            let end = mix.leave + mix.length;
            assert!(mix.length >= 0.0 && (0.0..=old_seconds).contains(&mix.leave) && end <= old_seconds * (1.0 + 1e-12) + EDGE, "{what}");
            assert!((0.0..=new_seconds.min(20.0)).contains(&mix.enter), "{what}");
            assert!(mix.enter + mix.tempo.passed(mix.length) <= new_seconds + EDGE, "{what}");
            assert!(old_seconds - end <= 30.0 + EDGE, "{what}");
            assert!((mix.tempo.speed - 1.0).abs() <= 0.08 && (0.0..=1.0).contains(&mix.takeover), "{what}");
            if !matches!(mix.kind, Kind::Crossfade | Kind::Echo) {
                assert!(!old_sung.iter().any(|&(from, to)| from < end - EDGE && end + EDGE < to), "{what}");
            }
            if matches!(mix.kind, Kind::Blend | Kind::Rise) {
                assert!(off(&old, mix.leave, 4.0) < 1e-3 && off(&new, mix.enter, 1.0) < 1e-3, "{what}");
                assert!(mix.leave >= old_seconds / 2.0 && mix.enter + mix.tempo.passed(mix.length) <= new_seconds / 2.0 + EDGE, "{what}");
                let first_line = new_sung.iter().map(|line| line.0).fold(f64::INFINITY, f64::min);
                assert!(is_broken || mix.enter <= first_line.max(new.sound_from) + 0.015 + EDGE, "{what}");
                // unless the end of the file cuts the last bar short
                assert!(off(&old, end, 4.0) > 1e-3 || off(&new, mix.enter + mix.tempo.passed(mix.length), 1.0) < 1e-3, "{what}");
            }
        }
        assert!(kinds.iter().all(|&count| count > 100), "{kinds:?}");
    }
}
