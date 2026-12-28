//! The shape of a song: its beat, the first beat of its bars, and where it is loud.

mod store;

#[expect(unused_imports, reason = "the app keeps the shapes of its songs in it")]
pub use store::Shapes;

use std::ops::RangeInclusive;

use serde::{Deserialize, Serialize};

use crate::envelope::{rms, Envelope, PER_SECOND};
use crate::onsets::Curve;

/// From this share of `Grid::head` or `Grid::tail` on a song has a beat there.
pub const HAS_BEAT: f32 = 1.6;
/// From this one on it is steady enough to lie on the beat of another song.
#[cfg_attr(not(test), expect(dead_code, reason = "the choice of a transition goes by it"))]
pub const STEADY: f32 = 2.0;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Grid {
    /// Seconds of a beat.
    pub beat: f64,
    /// A first beat of a bar, the earliest that is not before the song.
    pub first: f64,
    /// Share of the onsets within 30 ms of a beat against chance, in the first and the last 60 s. Between the beats if
    /// more of them lie there. 0 where the beats wander or lie beside this grid.
    pub head: f32,
    pub tail: f32,
}

/// Times in seconds.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Shape {
    pub seconds: f64,
    /// The first sound, wherever the beats lie.
    pub sound_from: f64,
    /// On a beat if there is a grid, as `loud_to`.
    pub loud_from: f64,
    pub loud_to: f64,
    pub grid: Option<Grid>,
}

/// Values a second, in the envelope, in the bass and in the curve of the onsets.
const VALUES: f64 = PER_SECOND as f64;
/// -46 dBFS: what lies below counts as silence.
const SOUND: f32 = 0.005;
const LEAST_SOUND: f64 = 20.0;
/// Seconds at both ends of a song in which the beat is measured.
const END: f64 = 60.0;
/// Beats a minute.
const TEMPI: RangeInclusive<f64> = 60.0..=200.0;
/// An onset this many seconds from a beat lies on it.
const NEAR: f64 = 0.03;
/// The bass tells the beat from the place half a beat beside if it rises by so much more at one of the two.
const BASS_TELLS: f64 = 0.1;
/// A slip of half a beat inside a song is rare: the bass at both ends has to be so much clearer to show one.
const BASS_SHOWS_SLIP: f64 = 0.25;
/// The curve of the onsets rises so many values before a sound begins: 9 ms is the median of 27 measured songs.
const EARLY: f64 = 1.0;
/// Seconds between the beats of a piece and the grid. The curve has a value every 10 ms, so less is hard to tell apart,
/// and real mixes meet within 3 to 8 ms.
const ASIDE: f64 = 0.01;
/// The places tried for a beat are so many values of the curve apart, 2 ms.
const STEP: f64 = 0.2;
/// A beat so little before the first sound is the one that begins with it.
const SLACK: f64 = 0.015;
/// Seconds at each edge of a song that a transition can use, and of the pieces in which their beats are looked at.
const EDGE: f64 = 32.0;
/// A piece is loud from 4 dB below the song's median on.
const LOUD: f32 = 0.631;
/// So many pieces in a row make a loud part.
const LOUD_PIECES: usize = 8;
/// A bar that is 0.2 dB quieter than the one before may belong to a fade, and so many in a row are one.
const FALLS: f32 = 0.977;
const FADE_BARS: usize = 4;

impl Shape {
    /// `bass` as [`Envelope::values`], `hint` a tempo in beats a minute. `None` for less than 20 s of sound.
    #[cfg_attr(not(test), expect(dead_code, reason = "the app asks for it when a song has been loaded"))]
    pub fn of(envelope: &Envelope, onsets: &Curve, bass: &[u8], hint: Option<f32>) -> Option<Self> {
        let values = envelope.values();
        let first_sound = values.iter().position(|&value| rms(value) >= SOUND)? as f64 / VALUES;
        let halves = Pieces::new(envelope, 0.0, 0.5);
        let sounding = halves.levels.iter().filter(|&&level| level >= SOUND).count();
        if (sounding as f64) < LEAST_SOUND / halves.step {
            return None;
        }

        let (loud_from, loud_to) = halves.loud_part(false)?;
        let edges = Edges::new(onsets, bass, first_sound, loud_from, loud_to);
        let pulse = Pulse::of(&edges, hint);
        let pieces = pulse.as_ref().map_or(halves, |pulse| {
            let beats = ((first_sound - SLACK - pulse.place) / pulse.beat).ceil();
            Pieces::new(envelope, pulse.place + beats * pulse.beat, pulse.beat)
        });
        let (loud_from, loud_to) = pieces.loud_part(pulse.is_some())?;
        // serde_json gives numbers with more digits back a little different
        let exact = |time: f64| (time * 1e9).round() / 1e9;
        let shape = Self {
            seconds: values.len() as f64 / VALUES,
            sound_from: exact(first_sound.min(loud_from).max(0.0)),
            loud_from: exact(loud_from.max(0.0)),
            loud_to: exact(loud_to.min(values.len() as f64 / VALUES)),
            grid: pulse.map(|Pulse { beat, shares: [head, tail], .. }| Grid { beat: exact(beat), first: exact(loud_from.rem_euclid(4.0 * beat)), head, tail }),
        };
        Some(shape).filter(Self::makes_sense)
    }

    /// Whether the times fit each other. Those from an old or broken file may not.
    fn makes_sense(&self) -> bool {
        let Self { seconds, sound_from, loud_from, loud_to, grid } = *self;
        let is_in_order = 0.0 <= sound_from && sound_from <= loud_from && loud_from < loud_to && loud_to <= seconds && seconds <= 86_400.0;
        is_in_order && grid.is_none_or(|grid| {
            let is_share = |share: f32| share.is_finite() && share >= 0.0;
            (0.2..=1.5).contains(&grid.beat) && (0.0..=4.0 * grid.beat).contains(&grid.first) && is_share(grid.head) && is_share(grid.tail)
        })
    }
}

/// The levels of a song in pieces of equal length: beats, or half seconds where there is no beat.
struct Pieces {
    from: f64,
    step: f64,
    levels: Vec<f32>,
}

impl Pieces {
    fn new(envelope: &Envelope, from: f64, step: f64) -> Self {
        let values = envelope.values();
        let count = ((values.len() as f64 / VALUES + SLACK - from) / step) as usize;
        let place = |piece: usize| ((from + piece as f64 * step) * VALUES).round() as usize;
        // not `Envelope::level`: it takes in the first value of the next piece, which begins with a beat
        let levels = (0..count).map(|piece| level(values.get(place(piece)..place(piece + 1).min(values.len())).unwrap_or_default()));
        Self { from, step, levels: levels.collect() }
    }

    /// From where the first loud part begins to where the last one ends, or to where the fade that ends it begins.
    /// All that sounds if no part is loud for long enough.
    fn loud_part(&self, has_bars: bool) -> Option<(f64, f64)> {
        let is_sound = |level: &f32| *level >= SOUND;
        let mut sounding: Vec<f32> = self.levels.iter().copied().filter(is_sound).collect();
        sounding.sort_unstable_by(f32::total_cmp);
        let floor = LOUD * sounding.get(sounding.len() / 2)?;
        let is_loud = |level: &f32| *level >= floor;
        let (mut at, mut part) = (0, None);
        for run in self.levels.chunk_by(|a, b| is_loud(a) == is_loud(b)) {
            if run.len() >= LOUD_PIECES && is_loud(&run[0]) {
                let from = part.map_or(at, |(from, _)| from);
                part = Some((from, at + run.len()));
            }
            at += run.len();
        }
        let (from, to) = match part {
            Some(part) => part,
            None => (self.levels.iter().position(is_sound)?, self.levels.iter().rposition(is_sound)? + 1),
        };

        let bars = self.levels[from..].as_chunks::<4>().0.iter().map(|bar| (bar.iter().map(|level| level * level).sum::<f32>() / 4.0).sqrt());
        let to = match fade(&bars.collect::<Vec<_>>(), (to - from) / 4) {
            Some(bar) => from + 4 * bar,
            None if has_bars => to - (to - from) % 4,
            None => to,
        };
        Some((self.from + from as f64 * self.step, self.from + to as f64 * self.step))
    }
}

fn level(values: &[u8]) -> f32 {
    let sum: f32 = values.iter().map(|&value| rms(value).powi(2)).sum();
    (sum / values.len().max(1) as f32).sqrt()
}

/// The first bar of the fade that `bar` belongs to.
fn fade(bars: &[f32], bar: usize) -> Option<usize> {
    let falls = |bar: usize| bar > 0 && bars.get(bar).is_some_and(|&level| level >= SOUND && level < FALLS * bars[bar - 1]);
    let first = (1..=bar).rev().take_while(|&bar| falls(bar)).last()?;
    let count = (first..).take_while(|&bar| falls(bar)).count();
    (count >= FADE_BARS).then_some(first)
}

/// From `time` to the nearest multiple of `step`.
fn distance(time: f64, step: f64) -> f64 {
    (time - (time / step).round() * step).abs()
}

/// What the beat of a song is found from.
struct Edges<'a> {
    whole: Stretch<'a>,
    bass: &'a [u8],
    first_sound: f64,
    /// The first and the last 60 s.
    ends: [Stretch<'a>; 2],
    /// Where a transition into the song and out of it can lie.
    edges: [Stretch<'a>; 2],
    pieces: [Vec<Stretch<'a>>; 2],
}

impl<'a> Edges<'a> {
    fn new(curve: &'a Curve, bass: &'a [u8], first_sound: f64, loud_from: f64, loud_to: f64) -> Self {
        let count = curve.values().len();
        let stretch = |from: f64, to: f64| {
            let to = ((to * VALUES) as usize).min(count);
            Stretch { curve, from: ((from * VALUES) as usize).min(to), to }
        };
        let seconds = count as f64 / VALUES;
        let head = stretch(first_sound, first_sound + EDGE);
        let tail = stretch((loud_to - EDGE).max(first_sound), loud_to);
        let mut heads = head.pieces();
        if loud_from > first_sound + EDGE {
            heads.extend(stretch((loud_from - 16.0).max(first_sound + EDGE), loud_from).pieces());
        }
        Self {
            whole: stretch(0.0, seconds),
            bass,
            first_sound,
            ends: [stretch(0.0, END), stretch((seconds - END).max(0.0), seconds)],
            edges: [head, tail],
            pieces: [heads, tail.pieces()],
        }
    }
}

/// A steady beat. Times in seconds.
struct Pulse {
    beat: f64,
    /// Where one of the beats lies.
    place: f64,
    /// As `Grid::head` and `Grid::tail`.
    shares: [f32; 2],
}

impl Pulse {
    /// `None` unless one end of the song has a beat.
    fn of(edges: &Edges, hint: Option<f32>) -> Option<Self> {
        let around = |tempo: f64, ratios: &[f64]| {
            let tempi = ratios.iter().map(|ratio| ratio * tempo).filter(|tempo| TEMPI.contains(tempo));
            Self::clearest(edges, tempi.map(|tempo| edges.whole.tempo(0.985 * tempo..=1.015 * tempo, |_| 1.0)))
        };
        match hint.map(f64::from).filter(|hint| [0.5, 1.0, 2.0].iter().any(|ratio| TEMPI.contains(&(ratio * hint)))) {
            // half and double can be as clear as the hint, or clearer
            Some(hint) => around(hint, &[1.0]).or_else(|| around(hint, &[0.5, 2.0])),
            None => {
                let middle = |tempo: f64| (-0.5 * ((tempo / 118.0).log2() / 0.7).powi(2)).exp();
                around(edges.whole.tempo(70.0..=180.0, middle), &[1.0, 2.0 / 3.0, 0.75, 4.0 / 3.0, 1.5])
            }
        }
    }

    fn clearest(edges: &Edges, tempi: impl Iterator<Item = f64>) -> Option<Self> {
        let clarity = |period: f64| {
            let chance = 2.0 * NEAR * VALUES / period;
            // how far the shares are above chance, in deviations: a slower beat has the larger share by chance alone
            let clear = |end: &Stretch| (f64::from(end.share(end.place(period), period)) * chance - chance) / (chance * (1.0 - chance)).sqrt();
            edges.ends.iter().map(clear).sum::<f64>()
        };
        let periods = tempi.map(|tempo| 60.0 * VALUES / tempo).map(|period| (period, clarity(period)));
        let (period, _) = periods.max_by(|a, b| a.1.total_cmp(&b.1))?;
        let grids = edges.edges.iter().filter_map(|edge| Self::on_grid(edges, period, edge.place(period)));
        grids.max_by(|a, b| a.shares.iter().sum::<f32>().total_cmp(&b.shares.iter().sum()))
    }

    /// The grid with a beat at `place`, or half a beat beside, and what each end of the song has to do with it.
    fn on_grid(edges: &Edges, period: f64, place: f64) -> Option<Self> {
        let half = period / 2.0;
        let share = |end: usize, place: f64| edges.ends[end].share(place, period);
        let mut are_on = [0, 1].map(|end| lie_on(&edges.edges[end], &edges.pieces[end], place, period));
        let bass = |stretch: &Stretch, tells: f64| stretch.bass_beside(edges.bass, place, period, tells);
        let slip = match [0, 1].map(|end| if are_on[end] { bass(&edges.ends[end], BASS_SHOWS_SLIP) } else { None }) {
            [Some(head), Some(tail)] if head != tail => {
                let better = usize::from(share(1, place).max(share(1, place + half)) > share(0, place).max(share(0, place + half)));
                are_on[1 - better] = false;
                Some([head, tail][better])
            }
            _ => None,
        };
        let heard = match are_on {
            [true, false] => &edges.ends[0],
            [false, true] => &edges.ends[1],
            _ => &edges.whole,
        };
        let is_beside = slip.or_else(|| bass(heard, BASS_TELLS)).or_else(|| bass(&edges.whole, BASS_TELLS)).unwrap_or_else(|| {
            let first = edges.first_sound * VALUES - EARLY;
            distance(first - place - half, period) < distance(first - place, period)
        });
        let place = if is_beside { place + half } else { place };
        let shares = [0, 1].map(|end| if are_on[end] { share(end, place).max(share(end, place + half)) } else { 0.0 });
        let has_beat = shares.iter().any(|&share| share >= HAS_BEAT);
        has_beat.then(|| Self { beat: period / VALUES, place: (place + EARLY) / VALUES, shares })
    }
}

/// Whether the beats of an edge lie on the grid: those of all of it where they are clearest, on the beats of the grid or
/// between them, and those of each piece with a beat of its own on one of the two. One piece must have a beat.
fn lie_on(edge: &Stretch, pieces: &[Stretch], place: f64, period: f64) -> bool {
    let has_beat = |piece: &Stretch, place: f64| piece.share(place, period) >= HAS_BEAT;
    let near = |piece: &Stretch| [place, place + period / 2.0].map(|place| (place, piece.place_near(place, period)));
    let is_close = |(place, own): (f64, f64)| (own - place).abs() <= ASIDE * VALUES;
    let mean = |place: f64| edge.mean(place - edge.from as f64, period);
    let [on, between] = near(edge);
    if !is_close(if mean(on.1) >= mean(between.1) { on } else { between }) {
        return false;
    }
    let mut telling = pieces.iter().filter(|piece| has_beat(piece, piece.place(period))).peekable();
    telling.peek().is_some() && telling.all(|piece| near(piece).into_iter().any(|own| is_close(own) && has_beat(piece, own.1)))
}

/// A part of the curve of the onsets. Times here are in values of the curve.
#[derive(Clone, Copy)]
struct Stretch<'a> {
    curve: &'a Curve,
    from: usize,
    to: usize,
}

impl<'a> Stretch<'a> {
    fn values(&self) -> &'a [f32] {
        &self.curve.values()[self.from..self.to]
    }

    /// The best place for a first beat, in whole values, and the mean of the curve on its beats.
    fn best_place(&self, period: f64) -> (usize, f32) {
        let values = self.values();
        let mut sums = vec![0.0; period as usize];
        let (mut beats, mut rest) = (0_usize, 0);
        let mut place = 0.0_f64;
        while place as usize + 1 < values.len() {
            let (low, high) = (&values[place as usize..], &values[place as usize + 1..]);
            let part = (place - place.floor()) as f32;
            sums.iter_mut().zip(low.iter().zip(high)).for_each(|(sum, (low, high))| *sum += low + (high - low) * part);
            if high.len() < sums.len() {
                rest = high.len();
            } else {
                beats += 1;
            }
            place += period;
        }
        let means = sums.iter().enumerate().map(|(i, sum)| (i, sum / (beats + usize::from(i < rest)).max(1) as f32));
        means.max_by(|a, b| a.1.total_cmp(&b.1)).unwrap_or_default()
    }

    /// The mean of the curve on the beats from `place` on.
    fn mean(&self, place: f64, period: f64) -> f64 {
        let (first, to) = (self.from as f64 + place.rem_euclid(period), self.to as f64);
        let beats = ((to - first) / period).ceil().max(1.0) as usize;
        (0..beats).map(|beat| self.curve.at(first + beat as f64 * period)).sum::<f64>() / beats as f64
    }

    /// The tempo in `range` whose beats fit best, where `wish` weighs them.
    fn tempo(&self, range: RangeInclusive<f64>, wish: impl Fn(f64) -> f64) -> f64 {
        let minutes = (self.to - self.from).max(1) as f64 / VALUES / 60.0;
        // over the whole stretch the beats of two neighbours part by 0.15 of a beat
        let step = 0.15 / minutes;
        let count = ((range.end() - range.start()) / step) as usize;
        let tried = (0..=count).map(|i| {
            let tempo = range.start() + i as f64 * step;
            let (place, mean) = self.best_place(60.0 * VALUES / tempo);
            (tempo, place, f64::from(mean) * wish(tempo))
        });
        let (coarse, place, _) = tried.max_by(|a, b| a.2.total_cmp(&b.2)).unwrap_or((*range.start(), 0, 0.0));
        let near = (-20..=20).flat_map(|i| (-15..=15).map(move |j| (coarse + f64::from(i) * step / 20.0, place as f64 + f64::from(j) * STEP)));
        let fine = near.map(|(tempo, place)| (tempo, self.mean(place, 60.0 * VALUES / tempo)));
        fine.max_by(|a, b| a.1.total_cmp(&b.1)).map_or(coarse, |(tempo, _)| tempo)
    }

    fn pieces(self) -> Vec<Self> {
        let (length, step) = (8 * VALUES as usize, 2 * VALUES as usize);
        let last = self.to.saturating_sub(length).max(self.from);
        (self.from..=last).step_by(step).map(|from| Self { from, to: (from + length).min(self.to), ..self }).collect()
    }

    /// Where one of its beats lies.
    fn place(&self, period: f64) -> f64 {
        self.from as f64 + self.clearest_place(self.best_place(period).0 as f64, 15, period)
    }

    /// As `place`, but no farther than an eighth of a beat from there: some pieces are louder between the beats.
    fn place_near(&self, place: f64, period: f64) -> f64 {
        let own = place - self.from as f64;
        self.from as f64 + self.clearest_place(own, (period / 8.0 / STEP) as i32, period)
    }

    fn clearest_place(&self, around: f64, steps: i32, period: f64) -> f64 {
        let places = (-steps..=steps).map(|i| around + f64::from(i) * STEP);
        places.max_by(|&a, &b| self.mean(a, period).total_cmp(&self.mean(b, period))).unwrap_or(around)
    }

    /// The part of the onsets that lies near a beat, against chance.
    fn share(&self, place: f64, period: f64) -> f32 {
        let near = NEAR * VALUES;
        let (mut on, mut all) = (0.0, 0.0);
        for (at, &value) in (self.from..).zip(self.values()) {
            let value = f64::from(value.max(0.0));
            all += value;
            if distance(at as f64 - place, period) <= near {
                on += value;
            }
        }
        let chance = 2.0 * near / period;
        if all > 0.0 { (on / all / chance) as f32 } else { 0.0 }
    }

    /// Whether the bass begins half a beat beside. `None` if the two places are less than `tells` apart.
    fn bass_beside(&self, bass: &[u8], place: f64, period: f64, tells: f64) -> Option<bool> {
        let (here, there) = (self.rise(bass, place, period), self.rise(bass, place + period / 2.0, period));
        let apart = here.abs_diff(there) as f64 / here.max(there).max(1) as f64;
        (apart >= tells).then_some(there > here)
    }

    /// How much louder the bass is just after the beats than just before them.
    fn rise(&self, bass: &[u8], place: f64, period: f64) -> u64 {
        const AROUND: usize = 6;
        let sum = |values: &[u8]| values.iter().map(|&value| u64::from(value)).sum::<u64>();
        let first = self.from as f64 + (place + EARLY - self.from as f64).rem_euclid(period);
        let places = (0..).map(|beat| (first + f64::from(beat) * period).round() as usize);
        let places = places.take_while(|place| place + AROUND <= bass.len().min(self.to)).filter(|&place| place >= AROUND);
        places.map(|place| sum(&bass[place..place + AROUND]).saturating_sub(sum(&bass[place - AROUND..place]))).sum()
    }
}

#[cfg(test)]
mod tests {
    use std::f64::consts::TAU;
    use std::path::Path;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::{Duration, Instant};

    use anyhow::{bail, Result};

    use super::*;
    use crate::envelope::{BassCollector, Collector, Loaded, Loader};
    use crate::model::Track;
    use crate::onsets;
    use crate::tidal::TidalClient;
    use crate::transition::{key_of, mix, Kind, Mix, Side};

    const RATE: u32 = 22_050;

    /// So many beats that sound alike. The bass may lie beside the beat, by a part of it.
    #[derive(Clone, Copy)]
    struct Part {
        beats: f64,
        volume: f64,
        clicks: f64,
        hats: f64,
        bass: f64,
        bass_at: f64,
        noise: f64,
        is_fading: bool,
        /// Each beat may be longer or shorter by so many seconds.
        wander: f64,
    }

    const LOUD: Part = Part { beats: 0.0, volume: 1.0, clicks: 0.3, hats: 0.0, bass: 0.4, bass_at: 0.0, noise: 0.05, is_fading: false, wander: 0.0 };
    const SILENCE: Part = Part { volume: 0.0, ..LOUD };
    const NOISE: Part = Part { clicks: 0.0, bass: 0.0, noise: 0.3, ..LOUD };

    fn dice(seed: u64) -> impl FnMut() -> f64 {
        let mut state = seed;
        move || {
            state = state.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            (state >> 11) as f64 / (1_u64 << 52) as f64 - 1.0
        }
    }

    /// Without anything that would count as bass.
    fn click(t: f64) -> f64 {
        (-t / 0.015).exp() * [900.0, 1700.0, 2900.0].iter().map(|hz| (TAU * hz * t).sin()).sum::<f64>() / 2.0
    }

    /// One channel, and where the beats are.
    fn song(parts: &[Part], bpm: f64, rate: u32, seed: u64) -> (Vec<f32>, Vec<f64>) {
        let (beat, rate) = (60.0 / bpm, f64::from(rate));
        let seconds = parts.iter().map(|part| part.beats).sum::<f64>() * beat;
        let mut samples = vec![0.0; (seconds * rate) as usize];
        let (mut noise, mut steps) = (dice(7), dice(seed));
        let (mut from, mut beats) = (0.0, Vec::new());
        for part in parts {
            let seconds = part.beats * beat;
            let gain = |at: f64| part.volume * if part.is_fading { (1.0 - (at - from) / seconds).max(0.0) } else { 1.0 };
            let mut add = |at: f64, length: f64, of: &mut dyn FnMut(f64) -> f64| {
                let start = (at * rate).round() as usize;
                for (i, sample) in samples.iter_mut().skip(start).take((length * rate) as usize).enumerate() {
                    let t = i as f64 / rate;
                    *sample += gain(at + t) * of(t);
                }
            };
            add(from, seconds, &mut |_| part.noise * noise());
            let mut at = from;
            for _ in 0..part.beats.ceil() as usize {
                beats.push(at);
                add(at, 0.05, &mut |t| part.clicks * click(t));
                add(at + 0.5 * beat, 0.05, &mut |t| part.hats * click(t));
                add(at + part.bass_at * beat, 0.2, &mut |t| part.bass * (-t / 0.08).exp() * (TAU * 60.0 * t).sin());
                at += beat + part.wander * steps();
            }
            from += seconds;
        }
        (samples.into_iter().map(|sample| sample as f32).collect(), beats)
    }

    struct Heard {
        envelope: Envelope,
        onsets: Curve,
        bass: Vec<u8>,
    }

    impl Heard {
        fn new(rate: u32, stereo: &[f32]) -> Self {
            let (mut envelope, mut onsets, mut bass) = (Collector::default(), onsets::Collector::new(), BassCollector::default());
            for packet in stereo.chunks(8192) {
                envelope.push(rate, packet);
                onsets.push(rate, packet);
                bass.push(rate, packet);
            }
            let seconds = stereo.len() as f64 / 2.0 / f64::from(rate);
            Self { envelope: envelope.finish(seconds).expect("a song"), onsets: onsets.finish().expect("a curve"), bass: bass.finish() }
        }

        fn shape(&self, hint: Option<f32>) -> Option<Shape> {
            Shape::of(&self.envelope, &self.onsets, &self.bass, hint)
        }
    }

    fn heard(parts: &[Part], bpm: f64) -> Heard {
        let stereo: Vec<f32> = song(parts, bpm, RATE, 7).0.into_iter().flat_map(|sample| [sample; 2]).collect();
        Heard::new(RATE, &stereo)
    }

    /// What `each` makes of the numbers below `count`, on several threads.
    fn all<T: Send>(count: usize, each: impl Fn(usize) -> T + Sync) -> Vec<T> {
        let next = AtomicUsize::new(0);
        let work = || std::iter::from_fn(|| Some(next.fetch_add(1, Ordering::Relaxed)).filter(|&i| i < count)).map(|i| (i, each(i))).collect::<Vec<_>>();
        let threads = std::thread::available_parallelism().map_or(4, usize::from).min(8);
        let mut done = std::thread::scope(|scope| {
            let workers: Vec<_> = (0..threads).map(|_| scope.spawn(work)).collect();
            workers.into_iter().flat_map(|worker| worker.join().expect("a worker")).collect::<Vec<_>>()
        });
        done.sort_by_key(|(i, _)| *i);
        done.into_iter().map(|(_, made)| made).collect()
    }

    /// How far a time is from the nearest place that lies whole steps from `from`.
    fn off(time: f64, from: f64, step: f64) -> f64 {
        let steps = (time - from) / step;
        ((steps - steps.round()) * step).abs()
    }

    #[test]
    fn the_beat_is_found_with_a_hint() {
        for bpm in [86.0_f64, 111.0, 172.0] {
            let beat = 60.0 / bpm;
            // the song begins between two values of the curve
            let lead = 1.007 / beat;
            let beats = (180.0 / beat).floor();
            let heard = heard(&[Part { beats: lead, ..SILENCE }, Part { beats, ..LOUD }], bpm);
            for hint in [bpm, bpm * 0.99] {
                let shape = heard.shape(Some(hint as f32)).expect("a shape");
                let grid = shape.grid.expect("a grid");
                assert!((grid.beat / beat - 1.0).abs() < 2e-4, "{bpm}: a beat of {} and not {beat}", grid.beat);
                assert!(off(grid.first, 1.007, 4.0 * beat) < 0.005, "{bpm}: from {}", grid.first);
                assert!((0.0..4.0 * grid.beat).contains(&grid.first), "{bpm}: from {}", grid.first);
                assert!(grid.head > STEADY && grid.tail > STEADY, "{bpm}: {} and {}", grid.head, grid.tail);
                assert_eq!(serde_json::from_str::<Shape>(&serde_json::to_string(&shape).unwrap()).unwrap(), shape);
                assert!((shape.sound_from - 1.007).abs() < 0.01 && (shape.loud_from - 1.007).abs() < 0.01, "{bpm}: {shape:?}");
            }
        }
    }

    #[test]
    fn without_a_hint_it_is_the_beat_its_half_or_its_double() {
        for hint in [None, Some(f32::NAN), Some(0.0), Some(-111.0), Some(1e9)] {
            let grid = heard(&[Part { beats: 300.0, ..LOUD }], 111.0).shape(hint).and_then(|shape| shape.grid).expect("a grid");
            let ratio = grid.beat * 111.0 / 60.0;
            assert!([0.5, 1.0, 2.0].iter().any(|wanted| (ratio / wanted - 1.0).abs() < 1e-3), "{ratio} beats with {hint:?}");
        }
    }

    #[test]
    fn bars_are_counted_back_from_the_loud_entry() {
        let heard = heard(&[Part { beats: 30.0, volume: 0.3, ..LOUD }, Part { beats: 300.0, ..LOUD }], 111.0);
        let shape = heard.shape(Some(111.0)).expect("a shape");
        let grid = shape.grid.expect("a grid");
        assert!((shape.loud_from / grid.beat - 30.0).abs() < 0.02, "{shape:?}");
        let bars = (shape.loud_from - grid.first) / grid.beat / 4.0;
        assert!((bars - bars.round()).abs() < 1e-6 && bars > 6.5, "{bars} bars in {shape:?}");
        assert!(shape.sound_from < 0.01, "{shape:?}");
    }

    #[test]
    fn a_fade_ends_the_loud_part_where_it_begins() {
        let beat = 60.0 / 111.0;
        let parts = [Part { beats: 30.0, volume: 0.3, ..LOUD }, Part { beats: 448.0, ..LOUD }, Part { beats: 18.0 / beat, is_fading: true, ..LOUD }];
        let heard = heard(&parts, 111.0);
        let shape = heard.shape(Some(111.0)).expect("a shape");
        assert!((shape.loud_to / beat - 478.0).abs() < 0.1, "until beat {} in {shape:?}", shape.loud_to / beat);
    }

    #[test]
    fn a_song_that_just_ends_is_loud_until_the_last_bar() {
        for (beats, wanted) in [(320.0, 320.0), (322.0, 320.0)] {
            let heard = heard(&[Part { beats, ..LOUD }, Part { beats: 12.0, volume: 0.1, ..LOUD }], 111.0);
            let shape = heard.shape(Some(111.0)).expect("a shape");
            let until = shape.loud_to * 111.0 / 60.0;
            assert!((until - wanted).abs() < 0.1, "until beat {until} and not {wanted}");
        }
    }

    #[test]
    fn a_short_loud_passage_does_not_count() {
        let quiet = Part { beats: 40.0, volume: 0.3, ..LOUD };
        let heard = heard(&[quiet, Part { beats: 5.0, ..LOUD }, quiet, Part { beats: 300.0, ..LOUD }, quiet, Part { beats: 5.0, ..LOUD }, quiet], 111.0);
        let shape = heard.shape(Some(111.0)).expect("a shape");
        let (from, to) = (shape.loud_from * 111.0 / 60.0, shape.loud_to * 111.0 / 60.0);
        assert!((from - 85.0).abs() < 0.1 && (to - 385.0).abs() < 0.1, "from beat {from} to {to}");
    }

    #[test]
    fn without_a_loud_part_everything_that_sounds_counts() {
        // the first sound is not on a beat
        let mut parts = vec![Part { beats: 4.3, ..SILENCE }, Part { beats: 0.3, volume: 0.04, ..NOISE }];
        (0..40).for_each(|_| parts.extend([Part { beats: 5.0, ..LOUD }, Part { beats: 3.0, volume: 0.3, ..LOUD }]));
        parts.push(Part { beats: 20.0, ..SILENCE });
        let shape = heard(&parts, 111.0).shape(Some(111.0)).expect("a shape");
        let grid = shape.grid.expect("a grid");
        for (time, wanted) in [(shape.sound_from, 4.3), (shape.loud_from, 4.6), (shape.loud_to, 324.6), (grid.first, 0.6)] {
            assert!((time / grid.beat - wanted).abs() < 0.03, "beat {} and not {wanted} in {shape:?}", time / grid.beat);
        }
    }

    #[test]
    fn the_beat_lies_on_the_bass() {
        let hats = Part { clicks: 0.05, hats: 0.6, ..LOUD };
        for (bass_at, wanted) in [(0.0, 0.0), (0.5, 0.5)] {
            let grid = heard(&[Part { beats: 300.0, bass_at, ..hats }], 111.0).shape(Some(111.0)).and_then(|shape| shape.grid).expect("a grid");
            assert!(off(grid.first, wanted * grid.beat, grid.beat) < 0.02, "{grid:?} with the bass at {bass_at}");
        }
    }

    #[test]
    fn without_bass_the_first_sound_decides() {
        let hats = Part { bass: 0.0, clicks: 0.4, hats: 0.4, noise: 0.01, ..LOUD };
        let grid = heard(&[Part { beats: 2.0, ..SILENCE }, Part { beats: 300.0, ..hats }], 111.0).shape(Some(111.0)).and_then(|shape| shape.grid).expect("a grid");
        assert!(off(grid.first, 0.0, grid.beat) < 0.02, "{grid:?}");
    }

    #[test]
    fn what_has_no_steady_beat_gets_no_grid() {
        let wandering = Part { beats: 400.0, wander: 0.06, ..LOUD };
        for (what, part) in [("noise", Part { beats: 400.0, ..NOISE }), ("a wandering beat", wandering)] {
            let heard = heard(&[part], 111.0);
            for hint in [Some(111.0), Some(90.0), None] {
                let shape = heard.shape(hint).expect("a shape");
                assert_eq!(shape.grid, None, "{what} with {hint:?}");
                assert!(shape.loud_to - shape.loud_from > 200.0, "{what}: {shape:?}");
            }
        }
    }

    /// The place of a piece is where most of its beats are, so a few in a row can still lie farther away.
    #[test]
    fn where_an_end_is_steady_its_beats_lie_on_the_grid() {
        const WANDERS: [f64; 5] = [0.01, 0.02, 0.03, 0.04, 0.06];
        const SEEDS: usize = 24;
        let rate = 8000;
        let steady = all(WANDERS.len() * SEEDS, |i| {
            let part = Part { beats: 260.0, wander: WANDERS[i / SEEDS], ..LOUD };
            let (samples, beats) = song(&[part], 111.0, rate, 100 + i as u64);
            let stereo: Vec<f32> = samples.into_iter().flat_map(|sample| [sample; 2]).collect();
            let seconds = stereo.len() as f64 / 2.0 / f64::from(rate);
            let beats: Vec<f64> = beats.into_iter().filter(|beat| beat + 0.5 < seconds).collect();
            let Some(grid) = Heard::new(rate, &stereo).shape(Some(111.0)).and_then(|shape| shape.grid) else { return Vec::new() };
            let ends = [(grid.head, &beats[..32]), (grid.tail, &beats[beats.len() - 32..])];
            let offs = ends.into_iter().filter(|(share, _)| *share >= STEADY).map(|(_, beats)| {
                let mut offs: Vec<f64> = beats.iter().map(|beat| off(*beat, grid.first, grid.beat)).collect();
                offs.sort_by(f64::total_cmp);
                (offs[16], offs[31])
            });
            offs.collect()
        });
        for (wander, ends) in WANDERS.iter().zip(steady.chunks(SEEDS)) {
            println!("{wander}: median and farthest beat of the steady ends, of {}: {:.3?}", 2 * SEEDS, ends.concat());
        }
        assert!(steady.iter().flatten().all(|(median, _)| *median < 0.025));
        let wandering = steady[SEEDS..].concat().len();
        assert!(wandering * 20 <= 2 * (WANDERS.len() - 1) * SEEDS, "{wandering} ends");
    }

    #[test]
    fn after_a_slip_a_steady_end_still_lies_on_the_grid() {
        let part = Part { beats: 200.0, ..LOUD };
        let beat = 60.0 / 111.0;
        for slip in [0.038, 0.27] {
            for (first, second) in [(part, Part { noise: 0.2, ..part }), (Part { noise: 0.2, ..part }, part)] {
                let parts = [first, Part { beats: 1.0 - slip / beat, ..SILENCE }, second];
                let (_, beats) = song(&parts, 111.0, RATE, 7);
                let grid = heard(&parts, 111.0).shape(Some(111.0)).and_then(|shape| shape.grid).expect("a grid");
                assert!(grid.head.max(grid.tail) >= STEADY, "{slip} s left out: {grid:?}");
                for (share, beats) in [(grid.head, &beats[..32]), (grid.tail, &beats[beats.len() - 32..])] {
                    let farthest = beats.iter().map(|at| off(*at, grid.first, grid.beat)).fold(0.0, f64::max);
                    assert!(share == 0.0 || farthest < 0.02, "{slip} s left out: {farthest} s in {grid:?}");
                }
            }
        }
    }

    #[test]
    fn the_beat_lies_on_the_bass_of_the_only_end_on_the_grid() {
        let part = |beats: f64| Part { beats, ..LOUD };
        for (first, second) in [(270.0, 130.0), (130.0, 270.0)] {
            for slip in [0.42, 0.45, 0.55, 0.58] {
                let parts = [part(first), Part { beats: 1.0 - slip, ..SILENCE }, part(second)];
                let (_, beats) = song(&parts, 111.0, RATE, 7);
                let grid = heard(&parts, 111.0).shape(Some(111.0)).and_then(|shape| shape.grid).expect("a grid");
                assert!((grid.head == 0.0) != (grid.tail == 0.0), "{first} beats, {slip} left out: {grid:?}");
                let beats = if grid.head > 0.0 { &beats[..32] } else { &beats[beats.len() - 32..] };
                let farthest = beats.iter().map(|at| off(*at, grid.first, grid.beat)).fold(0.0, f64::max);
                assert!(farthest < 0.02, "{first} beats, {slip} left out: {farthest} s in {grid:?}");
            }
        }
    }

    #[test]
    fn without_bass_at_the_only_end_on_the_grid_that_of_the_whole_song_decides() {
        for beats in [120.0, 130.0, 140.0, 150.0] {
            let intro = Part { beats, bass: 0.0, noise: 0.2, ..LOUD };
            let parts = [Part { beats: 0.5, ..NOISE }, intro, Part { beats: 270.0, ..LOUD }, Part { beats: 130.0, ..NOISE }];
            let grid = heard(&parts, 111.0).shape(Some(111.0)).and_then(|shape| shape.grid).expect("a grid");
            assert!(grid.head >= HAS_BEAT && grid.tail == 0.0, "an intro of {beats} beats: {grid:?}");
            assert!(off(grid.first, 0.5 * grid.beat, grid.beat) < 0.02, "an intro of {beats} beats: {grid:?}");
        }
    }

    #[test]
    fn only_clear_bass_at_both_ends_shows_a_slip_of_half_a_beat() {
        let bass = |beats: f64, bass: f64| Part { beats, clicks: 0.0, noise: 0.0, bass, bass_at: 0.5, ..LOUD };
        let without_bass = Part { beats: 200.0, bass: 0.0, ..LOUD };
        let weak = [bass(200.0, 0.0), bass(200.0, 0.54)];
        let clear = [bass(200.0, 0.0), bass(200.0, 0.4)];
        for (what, beats, between, is_slip) in [
            ("a little more bass between the beats", [Part { beats: 200.0, ..LOUD }, Part { beats: 200.0, ..LOUD }], weak, false),
            ("bass between the beats only", [Part { beats: 200.0, ..LOUD }, without_bass], clear, true),
        ] {
            let [beats, between] = [beats, between].map(|parts| song(&parts, 111.0, RATE, 7).0);
            let stereo: Vec<f32> = beats.iter().zip(&between).flat_map(|(a, b)| [a + b; 2]).collect();
            let grid = Heard::new(RATE, &stereo).shape(Some(111.0)).and_then(|shape| shape.grid).expect("a grid");
            let (least, most) = (grid.head.min(grid.tail), grid.head.max(grid.tail));
            assert!(most >= STEADY && if is_slip { least == 0.0 } else { least >= STEADY }, "{what}: {grid:?}");
            assert!(is_slip || off(grid.first, 0.0, grid.beat) < 0.01, "{what}: {grid:?}");
        }
    }

    #[test]
    fn a_weak_lean_of_the_bass_at_one_end_does_not_move_the_beat() {
        let bass = |beats: f64, bass: f64| Part { beats, clicks: 0.0, noise: 0.0, bass, bass_at: 0.5, ..LOUD };
        for between in [[bass(130.0, 0.54), bass(270.0, 0.4)], [bass(270.0, 0.4), bass(130.0, 0.54)]] {
            let [beats, between] = [&[Part { beats: 400.0, ..LOUD }][..], &between[..]].map(|parts| song(parts, 111.0, RATE, 7).0);
            let stereo: Vec<f32> = beats.iter().zip(&between).flat_map(|(a, b)| [a + b; 2]).collect();
            let grid = Heard::new(RATE, &stereo).shape(Some(111.0)).and_then(|shape| shape.grid).expect("a grid");
            assert!(grid.head >= STEADY && grid.tail >= STEADY && off(grid.first, 0.0, grid.beat) < 0.01, "{grid:?}");
        }
    }

    #[test]
    fn a_song_may_begin_between_two_beats() {
        let beat = 60.0 / 111.0;
        for lead in [0.3, 0.55, 0.7, 0.9, 0.95] {
            let shape = heard(&[Part { beats: lead, ..NOISE }, Part { beats: 300.0, ..LOUD }], 111.0).shape(Some(111.0)).expect("a shape");
            let grid = shape.grid.expect("a grid");
            assert_eq!(shape.sound_from, 0.0, "{lead}");
            assert!((shape.loud_from - lead * beat).abs() < 0.006 && (grid.first - lead * beat).abs() < 0.006, "{lead}: {shape:?}");
        }
        // a beat just before the song counts as its beginning
        let stereo: Vec<f32> = song(&[Part { beats: 300.0, ..LOUD }], 111.0, RATE, 7).0.into_iter().skip(RATE as usize / 125).flat_map(|sample| [sample; 2]).collect();
        let shape = Heard::new(RATE, &stereo).shape(Some(111.0)).expect("a shape");
        assert_eq!((shape.sound_from, shape.loud_from), (0.0, 0.0));
        assert!(off(shape.grid.expect("a grid").first, -0.008, beat) < 0.006, "{shape:?}");
    }

    #[test]
    fn a_piece_without_drums_says_nothing() {
        let (song, pad, piece) = (Part { beats: 312.0, ..LOUD }, Part { beats: 30.0, ..NOISE }, Part { beats: 30.0, ..LOUD });
        for (what, parts) in [
            ("first", vec![pad, song]),
            ("last", vec![song, pad]),
            ("second", vec![piece, pad, song]),
            ("last but one", vec![song, pad, piece]),
        ] {
            let grid = heard(&parts, 111.0).shape(Some(111.0)).and_then(|shape| shape.grid).expect("a grid");
            assert!(grid.head > STEADY && grid.tail > STEADY, "without drums in the {what} piece: {grid:?}");
        }
    }

    #[test]
    fn an_end_with_only_the_weaker_onsets_on_the_grid_has_no_share() {
        let slip = 0.06 * 111.0 / 60.0;
        let beats = [Part { beats: 200.0, ..LOUD }, Part { beats: 1.0 - slip, ..SILENCE }, Part { beats: 200.0, ..LOUD }];
        let between = [Part { beats: 1.0 - slip, ..SILENCE }, Part { beats: 400.0, clicks: 0.0, bass: 0.0, hats: 0.2, ..LOUD }];
        let [beats, between] = [&beats[..], &between[..]].map(|parts| song(parts, 111.0, RATE, 7).0);
        let stereo: Vec<f32> = beats.iter().zip(&between).flat_map(|(a, b)| [a + b; 2]).collect();
        let grid = Heard::new(RATE, &stereo).shape(Some(111.0)).and_then(|shape| shape.grid).expect("a grid");
        assert!(grid.head.max(grid.tail) >= STEADY && grid.head.min(grid.tail) == 0.0, "{grid:?}");
    }

    #[test]
    fn a_piece_with_onsets_only_between_the_beats_keeps_them() {
        let grid = heard(&[Part { beats: 30.0, clicks: 0.0, bass: 0.0, hats: 0.3, ..LOUD }, Part { beats: 300.0, ..LOUD }], 111.0).shape(Some(111.0)).and_then(|shape| shape.grid);
        assert!(grid.is_some_and(|grid| grid.head >= STEADY && grid.tail >= STEADY), "{grid:?}");
    }

    #[test]
    fn an_edge_with_beats_too_weak_to_tell_has_no_share() {
        let grid = heard(&[Part { beats: 300.0, ..LOUD }, Part { beats: 66.0, clicks: 0.1, noise: 0.5, ..NOISE }], 111.0).shape(Some(111.0)).and_then(|shape| shape.grid);
        assert!(grid.is_some_and(|grid| grid.head >= STEADY && grid.tail == 0.0), "{grid:?}");
    }

    #[test]
    fn beats_that_slip_just_before_a_late_loud_part_count() {
        let quiet = Part { volume: 0.3, ..LOUD };
        let slipped = [Part { beats: 64.0, ..quiet }, Part { beats: 0.2, ..SILENCE }, Part { beats: 30.0, ..quiet }, Part { beats: 0.8, ..SILENCE }, Part { beats: 300.0, ..LOUD }];
        for (parts, is_steady) in [(&slipped[..], false), (&[Part { beats: 95.0, ..quiet }, slipped[4]][..], true)] {
            let grid = heard(parts, 111.0).shape(Some(111.0)).and_then(|shape| shape.grid).expect("a grid");
            assert!(grid.tail >= STEADY && if is_steady { grid.head >= STEADY } else { grid.head == 0.0 }, "{grid:?}");
        }
    }

    #[test]
    fn a_wrong_hint_makes_no_wrong_beat() {
        let shape = heard(&[Part { beats: 400.0, ..LOUD }], 111.0).shape(Some(120.0)).expect("a shape");
        assert!(shape.grid.is_none_or(|grid| (grid.beat * 111.0 / 60.0 - 1.0).abs() < 1e-3), "{shape:?}");
    }

    #[test]
    fn an_end_that_lies_elsewhere_has_no_share() {
        let song = Part { beats: 200.0, ..LOUD };
        // a quarter of a beat is left out in the middle
        let shape = heard(&[song, Part { beats: 0.75, ..SILENCE }, Part { noise: 0.2, ..song }], 111.0).shape(Some(111.0)).expect("a shape");
        let grid = shape.grid.expect("a grid");
        assert!(grid.head > STEADY && grid.tail == 0.0, "{grid:?}");
        assert!(off(grid.first, 0.0, grid.beat) < 0.02, "{grid:?}");
    }

    #[test]
    fn a_song_with_little_to_hear_has_no_shape() {
        let second = 111.0 / 60.0;
        for (what, parts) in [
            ("silence", vec![Part { beats: 60.0 * second, ..SILENCE }]),
            ("10 s of sound", vec![Part { beats: 10.0 * second, ..LOUD }]),
            ("10 s of sound in a minute", vec![Part { beats: 25.0 * second, ..SILENCE }, Part { beats: 10.0 * second, ..LOUD }, Part { beats: 25.0 * second, ..SILENCE }]),
            ("one click", vec![Part { beats: 1.0, noise: 0.0, ..LOUD }, Part { beats: 60.0 * second, ..SILENCE }]),
        ] {
            assert_eq!(heard(&parts, 111.0).shape(Some(111.0)), None, "{what}");
        }
    }

    #[test]
    fn a_curve_or_bass_that_is_too_short_does_no_harm() {
        let Heard { envelope, onsets, bass } = heard(&[Part { beats: 200.0, ..LOUD }], 111.0);
        for hint in [Some(111.0), None] {
            for seconds in [0.0, 0.01, 0.02, 0.5, 5.0] {
                let shape = Shape::of(&envelope, &Curve::with_beginnings(&[], seconds), &bass, hint).expect("a shape");
                assert_eq!(shape.grid, None);
            }
            for bass in [&[][..], &bass[..1], &bass[..500]] {
                assert!(Shape::of(&envelope, &onsets, bass, hint).expect("a shape").grid.is_some());
            }
        }
    }

    /// Decoded songs, which are not in the repository: `list.tsv` in the folder `OXYTIDE_SONGS` has for each its
    /// number, the hint, the title and the tempo, `none` or the tempo and the only end that has a beat (`140 head`), and
    /// may have the seconds of a beat. `<number>.f32` has its samples, 44.1 kHz stereo.
    #[test]
    #[ignore = "needs songs in OXYTIDE_SONGS"]
    fn measured_songs() {
        let folder = std::env::var("OXYTIDE_SONGS").expect("OXYTIDE_SONGS");
        let list = std::fs::read_to_string(Path::new(&folder).join("list.tsv")).expect("list.tsv");
        let songs: Vec<Vec<&str>> = list.lines().map(|line| line.split('\t').collect()).collect();
        let measure = |song: &[&str]| {
            let [number, hint, title, tempo, ref place @ ..] = *song else { panic!("four or five columns and not {song:?}") };
            let place = place.first().filter(|place| !place.is_empty()).map(|place| place.parse::<f64>().expect("a place"));
            let bytes = std::fs::read(Path::new(&folder).join(format!("{number}.f32"))).expect("the samples");
            let stereo: Vec<f32> = bytes.as_chunks::<4>().0.iter().map(|&sample| f32::from_le_bytes(sample)).collect();
            let heard = Heard::new(44_100, &stereo);
            let began = Instant::now();
            let shape = heard.shape(Some(hint.parse().expect("a hint"))).expect("a shape");
            let took = began.elapsed();
            let began = Instant::now();
            let unaided = heard.shape(None).and_then(|shape| shape.grid).map_or(0.0, |grid| 60.0 / grid.beat);
            let took_unaided = began.elapsed();
            let has_beats = |wanted: [bool; 2], tempo: &str| {
                shape.grid.is_some_and(|grid| (60.0 / grid.beat - tempo.parse::<f64>().expect("a tempo")).abs() <= 0.1 && [grid.head, grid.tail].map(|share| share >= HAS_BEAT) == wanted)
            };
            let is_right = match tempo.split_once(' ') {
                _ if tempo == "none" => shape.grid.is_none(),
                None => has_beats([true; 2], tempo),
                Some((tempo, end)) => has_beats([end == "head", end == "tail"], tempo),
            };
            let is_right = is_right && place.is_none_or(|place| shape.grid.is_some_and(|grid| off(place, grid.first, grid.beat) <= 0.015));
            let grid = shape.grid.map_or("no grid".into(), |grid| format!("{:7.3} first {:.3} head {:.2} tail {:.2}", 60.0 / grid.beat, grid.first, grid.head, grid.tail));
            let Shape { seconds, sound_from, loud_from, loud_to, .. } = shape;
            let line = format!(
                "{number} {title:<24.24} {tempo:>11} {grid:<46} loud {sound_from:.2} {loud_from:.2}..{loud_to:.2} of {seconds:.2} | without a hint {unaided:.2} | {took:.0?} {took_unaided:.0?}{}",
                if is_right { "" } else { " WRONG" }
            );
            println!("{line}");
            is_right
        };
        let right = all(songs.len(), |i| measure(&songs[i])).into_iter().filter(|&is_right| is_right).count();
        assert_eq!(right, songs.len(), "so many are right");
        assert!(right > 0, "no songs");
    }

    /// A song from TIDAL and what the app would know about it.
    struct Analysed {
        track: Track,
        shape: Option<Shape>,
        /// Beats a minute.
        without_hint: Option<f64>,
        loading: Duration,
        shaping: Duration,
    }

    const COLUMNS: &str = "id\ttitle\ttidal_tempo\ttempo\ttempo_without_hint\tfirst\thead\ttail\tsound_from\tloud_from\tloud_to\tseconds\tkey\tloading_ms\tshape_ms";

    impl Analysed {
        async fn new(client: &mut TidalClient, id: u64) -> Result<Self> {
            let track = client.track(id).await?;
            let stream = client.envelope_info(id).await?;
            let mut loader = Loader::default();
            let began = Instant::now();
            loader.load(id, stream.source, stream.codec, f64::from(track.duration), true);
            let loaded = loop {
                if let Some(loaded) = loader.take() {
                    break loaded;
                }
                if began.elapsed() > Duration::from_secs(300) {
                    bail!(NotLoaded("it did not arrive within 5 minutes"));
                }
                tokio::time::sleep(Duration::from_millis(2)).await;
            };
            let loading = began.elapsed();
            let (envelope, onsets, bass) = match loaded {
                Loaded::Done { envelope, onsets: Some(onsets), bass, .. } => (envelope, onsets, bass),
                Loaded::Done { .. } => bail!("it has no onsets"),
                Loaded::Failed { is_lost: true, .. } => bail!(NotLoaded("the connection was lost while it loaded")),
                Loaded::Failed { .. } => bail!(NotLoaded("the loader failed, RUST_LOG=oxytide::envelope=warn says why")),
            };
            let began = Instant::now();
            let shape = Shape::of(&envelope, &onsets, &bass, track.bpm);
            let shaping = began.elapsed();
            let without_hint = Shape::of(&envelope, &onsets, &bass, None).and_then(|shape| shape.grid).map(|grid| 60.0 / grid.beat);
            Ok(Self { track, shape, without_hint, loading, shaping })
        }

        fn title(&self) -> String {
            self.track.title.split_whitespace().collect::<Vec<_>>().join(" ")
        }

        /// In the order of `COLUMNS`. Empty where nothing is known.
        fn row(&self) -> String {
            let number = |value: Option<f64>, digits: usize| value.map(|value| format!("{value:.digits$}")).unwrap_or_default();
            let (shape, grid) = (self.shape, self.shape.and_then(|shape| shape.grid));
            let key = [&self.track.key, &self.track.key_scale].into_iter().flatten().flat_map(|part| part.split_whitespace()).collect::<Vec<_>>();
            let ms = |time: Duration| number(Some(time.as_secs_f64() * 1000.0), 1);
            [
                self.track.id.to_string(),
                self.title(),
                number(self.track.bpm.map(f64::from), 2),
                number(grid.map(|grid| 60.0 / grid.beat), 3),
                number(self.without_hint, 3),
                number(grid.map(|grid| grid.first), 3),
                number(grid.map(|grid| grid.head.into()), 2),
                number(grid.map(|grid| grid.tail.into()), 2),
                number(shape.map(|shape| shape.sound_from), 3),
                number(shape.map(|shape| shape.loud_from), 3),
                number(shape.map(|shape| shape.loud_to), 3),
                number(shape.map(|shape| shape.seconds), 2),
                key.join(" "),
                ms(self.loading),
                ms(self.shaping),
            ]
            .join("\t")
        }

        /// Without lyrics, so nobody sings. `None` if one of the two has no shape.
        fn mix_into(&self, new: &Self, fallback: f32) -> Option<Mix> {
            let [old, new] = [self, new].map(|song| {
                let key = key_of(song.track.key.as_deref(), song.track.key_scale.as_deref());
                song.shape.as_ref().map(|shape| Side { shape, key, sung: &[] })
            });
            Some(mix(old?, new?, fallback))
        }
    }

    /// In small letters, without what is in brackets and without anything but letters and digits. A name that has nothing
    /// else keeps what is in its brackets, or all of it.
    fn bare(name: &str) -> String {
        let mut depth = 0_usize;
        let is_outside = |letter: &char| {
            match letter {
                '(' | '[' | '{' => depth += 1,
                ')' | ']' | '}' => depth = depth.saturating_sub(1),
                _ => return depth == 0,
            }
            false
        };
        let name = name.trim().to_lowercase();
        let letters = |name: &str| name.chars().filter(|letter| letter.is_alphanumeric()).collect::<String>();
        let outside = letters(&name.chars().filter(is_outside).collect::<String>());
        [outside, letters(&name)].into_iter().find(|name| !name.is_empty()).unwrap_or(name)
    }

    /// The first one with this title that is by this artist, alone or with others.
    fn first_match<'a>(tracks: &'a [Track], artist: &str, title: &str) -> Option<&'a Track> {
        let (artist, title) = (bare(artist), bare(title));
        tracks.iter().find(|track| {
            let is_by = bare(&track.artist_name()) == artist || track.artist_list().iter().any(|one| bare(&one.name) == artist);
            is_by && bare(&track.title) == title
        })
    }

    /// The loader does not hand on why, which can be a refusal by the server that has the audio.
    #[derive(Debug, thiserror::Error)]
    #[error("{0}")]
    struct NotLoaded(&'static str);

    /// How many songs or searches in a row TIDAL has refused or the loader has failed on. After two nothing more is
    /// asked for.
    #[derive(Default)]
    struct Failures(u8);

    impl Failures {
        fn are_enough(&self) -> bool {
            self.0 >= 2
        }

        fn note(&mut self, error: Option<&anyhow::Error>) {
            use crate::tidal::{is_session_expired, plays_elsewhere, refusal};
            // the client names the status of a 401, and of a 403 about one song, only in the text
            let has_status = |e: &anyhow::Error| e.chain().any(|e| ["HTTP 401", "HTTP 403", "HTTP 429"].iter().any(|status| e.to_string().starts_with(status)));
            match error.filter(|e| e.is::<NotLoaded>() || refusal(e).is_some() || is_session_expired(e) || plays_elsewhere(e) || has_status(e)) {
                Some(e) => {
                    self.0 += 1;
                    if self.are_enough() {
                        println!("STOPPED: two in a row were refused or did not load. The last one: {}", crate::http::describe(e).replace('\n', " "));
                    }
                }
                None => self.0 = 0,
            }
        }
    }

    /// The ids of the songs in `list`, each a line with artist, tab and title.
    async fn find(client: &mut TidalClient, list: &str, pause: Duration, failures: &mut Failures) -> Vec<String> {
        let mut ids = Vec::new();
        for line in list.lines().map(str::trim).filter(|line| !line.is_empty()) {
            if failures.are_enough() {
                break;
            }
            let Some((artist, title)) = line.split_once('\t') else {
                println!("NOT FOUND {line}: no tab between artist and title");
                continue;
            };
            let results = client.search(&format!("{artist} {title}")).await;
            failures.note(results.as_ref().err());
            match results {
                Ok(results) => match first_match(&results.tracks, artist, title) {
                    Some(track) => {
                        println!("found {} {} - {}", track.id, track.artist_name(), track.title);
                        ids.push(track.id.to_string());
                    }
                    None => println!("NOT FOUND {artist} - {title}: none of {} tracks matches", results.tracks.len()),
                },
                Err(e) => println!("NOT FOUND {artist} - {title}: {}", crate::http::describe(&e).replace('\n', " ")),
            }
            tokio::time::sleep(pause).await;
        }
        ids
    }

    /// One song after the other. `each` gets every song that could be loaded, as soon as it is there.
    async fn analyse(client: &mut TidalClient, ids: &str, pause: Duration, failures: &mut Failures, mut each: impl FnMut(&Analysed)) -> Vec<Analysed> {
        let mut known = std::collections::HashSet::new();
        let ids: Vec<&str> = ids.split(',').map(str::trim).filter(|id| !id.is_empty() && known.insert(*id)).collect();
        let mut songs = Vec::new();
        for (i, id) in ids.iter().enumerate() {
            if failures.are_enough() {
                break;
            }
            if i > 0 {
                tokio::time::sleep(pause).await;
            }
            let song = match id.parse() {
                Ok(id) => {
                    let song = Analysed::new(client, id).await;
                    failures.note(song.as_ref().err());
                    song
                }
                Err(_) => Err(anyhow::anyhow!("this is no track id")),
            };
            let place = format!("{}/{} {id}", i + 1, ids.len());
            match song {
                Ok(song) => {
                    let grid = song.shape.and_then(|shape| shape.grid);
                    let found = grid.map_or("no grid".into(), |grid| format!("{:.2} head {:.2} tail {:.2}", 60.0 / grid.beat, grid.head, grid.tail));
                    println!("{place} {}: {found}, loaded in {:.0?}", song.title(), song.loading);
                    each(&song);
                    songs.push(song);
                }
                Err(e) => println!("{place} FAILED: {}", crate::http::describe(&e).replace('\n', " ")),
            }
        }
        songs
    }

    /// What every song gets with the one after it, and what all of them would get with each other.
    fn summary(songs: &[Analysed], fallback: f32) -> Vec<String> {
        let mut lines: Vec<String> = songs
            .windows(2)
            .map(|pair| {
                let titles = format!("{} -> {}", pair[0].title(), pair[1].title());
                match pair[0].mix_into(&pair[1], fallback) {
                    Some(Mix { kind, leave, enter, length, tempo, .. }) => {
                        format!("{titles}: {kind:?} leave {leave:.2} enter {enter:.2} length {length:.2} speed {:.4}", tempo.speed)
                    }
                    None => format!("{titles}: one of them has no shape"),
                }
            })
            .collect();

        let pairs = (0..songs.len()).flat_map(|old| (0..songs.len()).filter(move |&new| new != old).map(move |new| (old, new)));
        let kinds: Vec<Option<Kind>> = pairs.map(|(old, new)| songs[old].mix_into(&songs[new], fallback).map(|mix| mix.kind)).collect();
        let count = |wanted: Option<Kind>| kinds.iter().filter(|&&kind| kind == wanted).count();
        let counts = [Kind::Blend, Kind::Rise, Kind::Drop, Kind::Echo, Kind::Crossfade].map(|kind| format!("{kind:?} {}", count(Some(kind))));
        lines.push(format!("{} ordered pairs: {}, without a shape {}", kinds.len(), counts.join(", "), count(None)));

        let has_beat = |song: &Analysed| song.shape.and_then(|shape| shape.grid).map_or([false; 2], |grid| [grid.head, grid.tail].map(|share| share >= HAS_BEAT));
        let beats: Vec<[bool; 2]> = songs.iter().map(has_beat).collect();
        let songs_with = |is_wanted: fn(&[bool; 2]) -> bool| beats.iter().filter(|ends| is_wanted(ends)).count();
        let (head, tail) = (songs_with(|ends| ends[0]), songs_with(|ends| ends[1]));
        let (both, none) = (songs_with(|ends| ends[0] && ends[1]), songs_with(|ends| !ends[0] && !ends[1]));
        lines.push(format!("{} songs, with a beat: at the head {head}, at the tail {tail}, at both {both} (counted in head and tail too), at none {none}", songs.len()));
        lines
    }

    fn analysed(id: u64, title: &str, bpm: f64, [head, tail]: [f32; 2]) -> Analysed {
        let grid = Grid { beat: 60.0 / bpm, first: 0.5, head, tail };
        let shape = Shape { seconds: 240.0, sound_from: 0.02, loud_from: 0.5, loud_to: 0.5 + 440.0 * grid.beat, grid: Some(grid) };
        let track = Track { id, title: title.into(), bpm: Some(120.0), key: Some("FSharp".into()), key_scale: Some("MINOR".into()), ..Track::default() };
        Analysed { track, shape: Some(shape), without_hint: Some(60.0), loading: Duration::from_micros(812_340), shaping: Duration::from_micros(5_060) }
    }

    #[test]
    fn a_song_makes_a_line_of_the_table() {
        let song = analysed(7, "A\tsong\nof two", 120.0, [2.345, 0.0]);
        assert_eq!(song.row(), "7\tA song of two\t120.00\t120.000\t60.000\t0.500\t2.35\t0.00\t0.020\t0.500\t220.500\t240.00\tFSharp MINOR\t812.3\t5.1");
        let track = Track { id: 8, title: "Noise".into(), ..Track::default() };
        let unknown = Analysed { track, shape: None, without_hint: None, ..song };
        assert_eq!(unknown.row(), "8\tNoise\t\t\t\t\t\t\t\t\t\t\t\t812.3\t5.1");
        for row in [unknown.row(), analysed(7, "A", 120.0, [2.0; 2]).row()] {
            assert_eq!(row.split('\t').count(), COLUMNS.split('\t').count());
        }
    }

    #[test]
    fn every_ordered_pair_is_counted_once() {
        let mut songs = vec![
            analysed(1, "Steady", 120.0, [3.0; 2]),
            analysed(2, "Steady too", 120.0, [3.0; 2]),
            analysed(3, "Only its head", 120.0, [3.0, 0.0]),
            analysed(4, "Only its tail", 120.0, [0.0, 3.0]),
        ];
        songs.push(Analysed { shape: Some(Shape { grid: None, ..songs[0].shape.unwrap() }), ..analysed(5, "No beat", 120.0, [0.0; 2]) });
        let lines = summary(&songs, 6.0);
        assert_eq!(lines.len(), 6);
        assert!(lines[0].starts_with("Steady -> Steady too: Blend leave ") && lines[0].ends_with(" length 16.00 speed 1.0000"), "{}", lines[0]);
        assert_eq!(lines[2], "Only its head -> Only its tail: Crossfade leave 214.50 enter 0.02 length 6.00 speed 1.0000");
        // out of 1, 2 and 4 into 1, 2 and 3 there is a blend, out of 3 and 5 no beat to go by
        assert_eq!(lines[4], "20 ordered pairs: Blend 7, Rise 0, Drop 0, Echo 5, Crossfade 8, without a shape 0");
        assert_eq!(lines[5], "5 songs, with a beat: at the head 3, at the tail 3, at both 2 (counted in head and tail too), at none 1");

        songs[4].shape = None;
        let lines = summary(&songs, 6.0);
        assert_eq!(lines[3], "Only its tail -> No beat: one of them has no shape");
        assert_eq!(lines[4], "20 ordered pairs: Blend 7, Rise 0, Drop 0, Echo 2, Crossfade 3, without a shape 8");
    }

    #[test]
    fn songs_that_cannot_be_loaded_do_not_end_the_run() {
        use crate::tidal::test_server::{client, playback_info, serve};
        let (samples, _) = song(&[Part { beats: 111.0, ..LOUD }], 111.0, RATE, 7);
        let mut wav = crate::audio::test_wav(RATE, 60.0);
        for (frame, sample) in wav[44..].as_chunks_mut::<4>().0.iter_mut().zip(samples) {
            let [low, high] = ((sample * 32_767.0) as i16).to_le_bytes();
            *frame = [low, high, low, high];
        }
        let (file, _) = crate::audio::test_server(std::sync::Arc::new(wav), true);
        let (address, seen) = serve(move |line| match line {
            _ if line.contains("/tracks/2") => (404, "{}".into()),
            _ if line.contains("/playbackinfopostpaywall") => (200, playback_info(&file, "NONE")),
            // the file is shorter than TIDAL says
            _ if line.contains("/tracks/3") => (200, r#"{"id": 3, "title": "Cut", "duration": 200}"#.into()),
            _ => (200, r#"{"id": 1, "title": "Whole", "duration": 60, "bpm": 111, "key": "C", "keyScale": "MAJOR"}"#.into()),
        });
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let mut rows = Vec::new();
        let songs = runtime.block_on(analyse(&mut client(&address), "2, x, 3, 1, 1,2", Duration::ZERO, &mut Failures::default(), |song| rows.push(song.row())));
        assert_eq!(songs.iter().map(|song| song.track.id).collect::<Vec<_>>(), [1]);
        assert!(rows.len() == 1 && rows[0].starts_with("1\tWhole\t111.00\t"), "{rows:?}");
        assert!(songs[0].shape.and_then(|shape| shape.grid).is_some_and(|grid| grid.head >= STEADY && grid.tail >= STEADY));
        let seen = seen.lock().unwrap();
        assert!(seen.iter().all(|line| line.starts_with("GET ")), "{seen:?}");
        assert_eq!(seen.iter().filter(|line| line.contains("audioquality=LOW")).count(), 2, "{seen:?}");
    }

    #[test]
    fn a_song_is_found_by_its_artist_and_title() {
        let track = |id: u64, artists: &[&str], title: &str| {
            let artists: Vec<_> = artists.iter().map(|name| serde_json::json!({ "id": id, "name": name })).collect();
            serde_json::from_value::<Track>(serde_json::json!({ "id": id, "title": title, "artists": artists })).unwrap()
        };
        let tracks = [
            track(1, &["Somebody Else"], "Night Drive"),
            track(2, &["The Made-Ups"], "Night Drive Home"),
            track(3, &["Guest", "The Made-Ups"], "Night Drive (feat. Guest) [Live]"),
            track(4, &["The Made-Ups"], "Night Drive"),
            track(5, &["Salt", "Sand"], "Don't Stop!"),
            track(6, &["Élan"], "(Intro)"),
            track(7, &["Élan"], "?"),
        ];
        for (artist, title, wanted) in [
            ("the made ups", "NIGHT DRIVE", Some(3)),
            ("The Made-Ups (Band)", "Night-Drive (Radio Edit)", Some(3)),
            ("Somebody Else", "Night Drive", Some(1)),
            ("Salt & Sand", "Dont stop", Some(5)),
            ("Sand", "Don\u{2019}t Stop", Some(5)),
            ("élan", "Intro", Some(6)),
            ("Élan", "?", Some(7)),
            ("Élan", "!", None),
            ("Élan", "Outro", None),
            ("The Made", "Night Drive", None),
            ("The Made-Ups", "Night", None),
        ] {
            assert_eq!(first_match(&tracks, artist, title).map(|track| track.id), wanted, "{artist} - {title}");
        }
    }

    #[test]
    fn names_that_are_not_found_do_not_end_the_search() {
        use crate::tidal::test_server::{client, serve};
        let (address, seen) = serve(|line| match line {
            _ if line.contains("Broken") => (404, "{}".into()),
            _ => (200, r#"{"tracks": {"items": [{"id": 9, "title": "Other"}, {"id": 7, "title": "Song (Live)", "artists": [{"id": 1, "name": "Band"}]}]}}"#.into()),
        });
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let list = "Broken\tSong\r\nno tab\n\nBand\tMissing\nBand\tSong\n";
        let (pause, began) = (Duration::from_millis(20), Instant::now());
        assert_eq!(runtime.block_on(find(&mut client(&address), list, pause, &mut Failures::default())), ["7"]);
        assert!(began.elapsed() >= 3 * pause, "one after each search");
        let seen = seen.lock().unwrap();
        assert!(seen.len() == 3 && seen.iter().all(|line| line.starts_with("GET /v2/search?")), "{seen:?}");
    }

    #[test]
    fn two_refusals_in_a_row_end_the_run() {
        use crate::tidal::test_server::{client, playback_info, serve};
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        for (status, body) in [(401, "{}"), (403, "{}"), (403, r#"{"subStatus": 4005}"#), (429, "{}")] {
            let (address, seen) = serve(move |line| if line.contains("missing") || line.contains("/tracks/9") { (404, "{}".into()) } else { (status, body.into()) });
            let asked = |what: &str| seen.lock().unwrap().iter().filter(|line| line.contains(what)).count();
            let mut client = client(&address);
            // without it a 401 is not followed by a renewal and a second try
            client.set_tokens(&crate::tidal::Tokens::default());

            let mut failures = Failures::default();
            runtime.block_on(analyse(&mut client, "1,9,2,3,4", Duration::ZERO, &mut failures, |_| {}));
            assert!(failures.are_enough(), "{status}");
            assert_eq!(["/1?", "/9?", "/2?", "/3?", "/4?"].map(asked), [1, 1, 1, 1, 0], "{status}");

            let mut failures = Failures::default();
            let found = runtime.block_on(find(&mut client, "a\tb\na\tmissing\na\tb\na\tb\na\tb", Duration::ZERO, &mut failures));
            runtime.block_on(analyse(&mut client, "5", Duration::ZERO, &mut failures, |_| {}));
            assert!(found.is_empty() && failures.are_enough(), "{status}");
            assert_eq!(["/search?", "/5?"].map(asked), [4, 0], "{status}");
        }

        // the server that has the audio refuses
        let (audio, fetched) = serve(|_| (429, String::new()));
        let (address, seen) = serve(move |line| match line {
            _ if line.contains("/playbackinfopostpaywall") => (200, playback_info(&format!("{audio}/song"), "NONE")),
            _ => (200, r#"{"id": 1, "title": "Song", "duration": 60}"#.into()),
        });
        let mut failures = Failures::default();
        runtime.block_on(analyse(&mut client(&address), "1,2,3,4", Duration::ZERO, &mut failures, |_| {}));
        assert!(failures.are_enough());
        // two requests for each of two songs
        assert_eq!((seen.lock().unwrap().len(), fetched.lock().unwrap().len()), (4, 2));
    }

    /// What the app would make of songs from TIDAL, one after the other. `OXYTIDE_OUT` is a file for the table:
    /// `OXYTIDE_TRACKS=1,2,3 OXYTIDE_OUT=/tmp/shapes.tsv cargo test live_shapes -- --ignored --nocapture`
    /// `OXYTIDE_FIND` is a file with songs to search for, each a line with artist, tab and title. With both, the ids
    /// come first.
    #[test]
    #[ignore = "needs the network and a TIDAL sign-in"]
    fn live_shapes() {
        use std::io::Write;
        let _ = env_logger::builder().is_test(true).try_init();
        let (ids, list) = (std::env::var("OXYTIDE_TRACKS").ok(), std::env::var_os("OXYTIDE_FIND"));
        assert!(ids.is_some() || list.is_some(), "needs OXYTIDE_TRACKS (track ids, comma separated) or OXYTIDE_FIND (a file, each line artist, tab, title)");
        let list = list.map(|path| std::fs::read_to_string(path).expect("OXYTIDE_FIND: a file")).unwrap_or_default();
        let path = std::env::var_os("OXYTIDE_OUT").expect("OXYTIDE_OUT: a file for the table, outside the repository");
        let mut table = std::fs::File::create(path).expect("OXYTIDE_OUT: a file");
        let mut write = |line: &str| writeln!(table, "{line}").expect("a line of the table");
        write(COLUMNS);
        let cfg = crate::config::Settings::load();
        let tokens = crate::tidal::Tokens { access_token: cfg.access_token.clone(), refresh_token: cfg.refresh_token.clone(), user_id: cfg.user_id, ..Default::default() };
        let mut client = TidalClient::new(cfg.country_code.clone()).unwrap();
        client.set_tokens(&tokens);
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let pause = Duration::from_millis(500);
        let mut failures = Failures::default();
        let songs = runtime.block_on(async {
            let mut ids: Vec<String> = ids.into_iter().collect();
            ids.extend(find(&mut client, &list, pause, &mut failures).await);
            analyse(&mut client, &ids.join(","), pause, &mut failures, |song| write(&song.row())).await
        });
        println!("Lyrics are left out: with them the app may choose another place or an Echo.");
        for line in summary(&songs, cfg.crossfade_secs) {
            println!("{line}");
        }
        assert!(!failures.are_enough(), "it stopped early, see above");
        assert!(!songs.is_empty(), "no song could be loaded");
    }
}
