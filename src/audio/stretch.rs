use std::f64::consts::PI;
use std::ops::RangeInclusive;

use crate::transition::Tempo;

/// Seconds the song may be away from the place where the tempo puts it.
const REACH: f64 = 0.012;
/// Seconds the song may be away from it for good, once it has its own tempo again. A held note finds its next wave there.
const SETTLED: f64 = 0.005;
/// Seconds in which one place of the song gives way to another.
const FADE: f64 = 0.010;
/// Seconds ahead in which the least audible moment for that is looked for.
const CHOICE: f64 = 0.4;
/// Seconds that a jump wins at least.
const SHORTEST: f64 = 0.0015;
/// Seconds between two moments, two places and two samples that are compared: 4 ms, 8 and 4 frames at 44.1 kHz.
const MOMENTS: f64 = 0.004;
const PLACES: f64 = 8.0 / 44_100.0;
const APART: f64 = 4.0 / 44_100.0;
/// Seconds of a block whose loudness is measured. A hit is louder over 4 blocks than over the 12 before.
const BLOCK: f64 = 0.001;
const BEFORE: usize = 12;
const AFTER: usize = 4;

/// Changes the tempo of interleaved stereo and keeps the pitch: the song is played as it is, and jumps now and then by a
/// few milliseconds, where it sounds the same before and after and no drum is hit.
pub struct Stretch {
    tempo: Tempo,
    rate: f64,
    /// These in frames.
    reach: usize,
    settled: usize,
    fade: usize,
    choice: usize,
    shortest: usize,
    moments: usize,
    places: usize,
    apart: usize,
    block: usize,
    /// What is still needed of the song, from frame `base` on.
    buffer: Vec<f32>,
    base: usize,
    /// Frames handed on.
    heard: usize,
    /// The frame of the song that follows without a jump.
    next: usize,
    end: Option<End>,
    is_untouched: bool,
}

#[derive(Clone, Copy, Debug)]
struct Jump {
    /// How many frames are heard before it.
    at: usize,
    /// The frame of the song to which it goes.
    to: usize,
    /// From there on the song stays as it is.
    is_last: bool,
}

/// Where the song runs at its own tempo again.
#[derive(Clone, Copy)]
struct End {
    at: usize,
    /// How many frames the song is ahead of what was heard by then.
    ahead: isize,
    /// From here on the song can already run as it does after the end.
    meets: usize,
}

impl Stretch {
    pub fn new(rate: u32, tempo: Tempo) -> Self {
        let tempo = tempo.limited();
        let rate = f64::from(rate.max(1));
        let frames = |seconds: f64| ((seconds * rate).round() as usize).max(1);
        let end = tempo.hold + tempo.glide;
        let mut stretch = Self {
            tempo,
            rate,
            reach: frames(REACH),
            settled: frames(SETTLED),
            fade: frames(FADE),
            choice: frames(CHOICE),
            shortest: frames(SHORTEST),
            moments: frames(MOMENTS),
            places: frames(PLACES),
            apart: frames(APART),
            block: frames(BLOCK),
            buffer: Vec::new(),
            base: 0,
            heard: 0,
            next: 0,
            end: None,
            is_untouched: tempo.speed == 1.0 || end == 0.0,
        };
        if end.is_finite() {
            let at = (end * rate).ceil() as usize;
            let ahead = ((tempo.passed(end) - end) * rate).round() as isize;
            let is_near = |heard: usize| (stretch.place(heard) - heard as f64 - ahead as f64).abs() <= (stretch.reach - stretch.settled.min(stretch.reach)) as f64;
            // before that, a slowed song would have to begin before its first frame
            let least = ahead.min(0).unsigned_abs();
            stretch.end = Some(End { at, ahead, meets: first(0, at, is_near).max(least) });
        }
        stretch
    }

    /// Hands on what is ready. Once the tempo is the song's own again, samples pass unchanged.
    pub fn push(&mut self, stereo: &[f32], out: &mut Vec<f32>) {
        // in small pieces, so that the buffer stays small
        for piece in stereo.chunks(self.fade * 2) {
            if self.is_untouched {
                out.extend_from_slice(piece);
            } else {
                self.buffer.extend_from_slice(piece);
                while self.advance(false, out) {}
            }
        }
    }

    /// The rest of the song.
    pub fn finish(&mut self, out: &mut Vec<f32>) {
        while self.advance(true, out) {}
        if !self.is_untouched {
            self.pass_on(out);
        }
    }

    /// Where the tempo puts the song after so many frames.
    fn place(&self, heard: usize) -> f64 {
        self.tempo.passed(heard as f64 / self.rate) * self.rate
    }

    fn available(&self) -> usize {
        self.base + self.buffer.len() / 2
    }

    /// Takes the next step, if everything it could need is there. `is_all`: nothing more comes.
    fn advance(&mut self, is_all: bool, out: &mut Vec<f32>) -> bool {
        if self.is_untouched {
            return false;
        }
        let jump = if self.is_in_place() { None } else { self.plan(is_all, out) };
        let Some(jump) = jump else {
            if self.is_in_place() {
                self.pass_on(out);
            }
            return false;
        };
        self.play_to(jump.at, out);
        self.jump(jump.to, out);
        if jump.is_last {
            self.pass_on(out);
        }
        !jump.is_last
    }

    /// The song already runs as it does after the end.
    fn is_in_place(&self) -> bool {
        self.end.is_some_and(|end| self.heard >= end.meets && self.next.abs_diff(self.heard.saturating_add_signed(end.ahead)) <= self.settled)
    }

    /// Hands on the song as it is until so many frames are heard, as far as it is there.
    fn play_to(&mut self, heard: usize, out: &mut Vec<f32>) {
        let count = heard.saturating_sub(self.heard).min(self.available() - self.next);
        out.extend_from_slice(self.frames(self.next, count).as_flattened());
        self.go_on(self.next + count, count);
    }

    fn jump(&mut self, to: usize, out: &mut Vec<f32>) {
        let (old, new) = (self.frames(self.next, self.fade), self.frames(to, self.fade));
        // Two sounds that are not alike add up to less. The more unlike they are, the more that is made up for.
        let mut alike = likeness(old, new, 1).clamp(-0.5, 1.0);
        let began = out.len();
        loop {
            for (i, (old, new)) in old.iter().zip(new).enumerate() {
                let share = 0.5 - 0.5 * (PI * i as f64 / self.fade as f64).cos();
                let power = (1.0 - share).powi(2) + share.powi(2) + 2.0 * alike * share * (1.0 - share);
                out.extend([0, 1].map(|side| ((f64::from(old[side]) * (1.0 - share) + f64::from(new[side]) * share) / power.sqrt()) as f32));
            }
            if alike == 1.0 || out[began..].iter().all(|sample| sample.abs() <= 1.0) {
                break;
            }
            // that would be clipped at the output: with 1 nothing is made up for
            alike = if alike < 0.9 { f64::midpoint(alike, 1.0) } else { 1.0 };
            out.truncate(began);
        }
        self.go_on(to + self.fade, self.fade);
    }

    fn go_on(&mut self, next: usize, heard: usize) {
        self.next = next;
        self.heard += heard;
        // a jump goes back by two reaches at most, and hits are looked for before it
        let keep = 2 * (self.reach + self.places) + (BEFORE + AFTER + 2) * self.block;
        let unneeded = self.next.saturating_sub(keep).saturating_sub(self.base);
        self.buffer.drain(..unneeded * 2);
        self.base += unneeded;
    }

    fn frames(&self, from: usize, count: usize) -> &[[f32; 2]] {
        self.buffer[(from - self.base) * 2..][..count * 2].as_chunks().0
    }

    /// The rest of the buffer; what comes after it needs none.
    fn pass_on(&mut self, out: &mut Vec<f32>) {
        out.extend_from_slice(&self.buffer[(self.next - self.base) * 2..]);
        self.buffer = Vec::new();
        self.is_untouched = true;
    }

    /// The last moment for a jump, before the song is too far from its place.
    fn latest(&self) -> usize {
        let is_slower = self.tempo.speed < 1.0;
        let is_too_far = |heard: usize| {
            let away = (self.next + (heard - self.heard)) as f64 - self.place(heard);
            if is_slower { away > self.reach as f64 } else { away < -(self.reach as f64) }
        };
        let end = self.end.map_or(usize::MAX, |end| end.at.max(self.heard));
        let mut far = self.reach;
        while self.heard.saturating_add(far) < end && !is_too_far(self.heard.saturating_add(far)) && far < 1 << 40 {
            far *= 2;
        }
        first(self.heard, self.heard.saturating_add(far).min(end), is_too_far).saturating_sub(self.fade + 1).max(self.heard)
    }

    /// Chooses the next jump. `None` if more of the song is needed or none is left.
    fn plan(&mut self, is_all: bool, out: &mut Vec<f32>) -> Option<Jump> {
        let latest = self.latest();
        let last = self.end.filter(|end| {
            let from = end.meets.max(self.heard);
            latest + self.fade + 1 >= end.at || latest >= from.saturating_add(self.choice / 2)
        });
        let (from, to) = match last {
            Some(end) => {
                let from = end.meets.max(self.heard);
                (from, latest.min(from.saturating_add(self.choice)).max(from))
            }
            None => (latest.saturating_sub(self.choice).max(self.heard), latest),
        };
        // So close to the end of a song there is little to choose from, and nobody hears that it runs on for a moment.
        if is_all && self.available() < self.next + (latest - self.heard) + 10 * self.fade {
            return None;
        }
        self.play_to(from, out);
        let ahead = 2 * (self.reach + self.places) + self.fade + (AFTER + 2) * self.block;
        let needed = |heard: usize| self.next + (heard - self.heard) + ahead;
        if self.is_in_place() || self.heard < from || self.available() < needed(from) || self.available() < needed(to) && !is_all {
            return None;
        }
        let to = to.min(from + self.available() - needed(from));
        let search = Search { song: self, hits: self.hits(to), from, to };
        Some(match last {
            Some(end) => search.last(end),
            None => search.next(),
        })
    }

    /// By how many dB each block from the first one in the buffer on is louder than what comes before it. High sounds count
    /// more, because drums have them.
    fn hits(&self, to: usize) -> Hits {
        let first = self.base.div_ceil(self.block);
        let end = (self.next + (to - self.heard) + 2 * (self.reach + self.places) + self.fade) / self.block + AFTER + 1;
        let end = end.min(self.available() / self.block).max(first);
        let song = self.frames(self.base, self.available() - self.base);
        let power = |block: usize| {
            let from = (block * self.block - self.base).max(1);
            let to = ((block + 1) * self.block - self.base).max(from);
            let steps = song[from - 1..to].windows(2).map(|pair| (pair[1][0] - pair[0][0]).powi(2) + (pair[1][1] - pair[0][1]).powi(2));
            f64::from(steps.sum::<f32>()) + 1e-6
        };
        let powers: Vec<f64> = (first..end).map(power).collect();
        let mean = |powers: &[f64]| powers.iter().sum::<f64>() / powers.len() as f64;
        let rise = |i: usize| if i == 0 { 0.0 } else { 10.0 * (mean(&powers[i..(i + AFTER).min(powers.len())]) / mean(&powers[i.saturating_sub(BEFORE)..i])).log10() };
        Hits { first, rises: (0..powers.len()).map(rise).collect() }
    }
}

struct Hits {
    first: usize,
    rises: Vec<f64>,
}

/// The jumps that can begin after `from` to `to` heard frames.
struct Search<'a> {
    song: &'a Stretch,
    hits: Hits,
    from: usize,
    to: usize,
}

impl Search<'_> {
    fn moments(&self) -> impl Iterator<Item = usize> {
        (self.from..=self.to).step_by(self.song.moments)
    }

    /// The frame that follows at that moment without a jump.
    fn follows(&self, at: usize) -> usize {
        self.song.next + (at - self.song.heard)
    }

    /// Where a jump can go: what is there of the song.
    fn places(&self) -> RangeInclusive<usize> {
        self.song.base..=self.song.available() - self.song.fade
    }

    /// How much a jump is heard: 0 not at all. What lies between both places is lost or heard twice, so no hit may be there.
    fn cost(&self, old: usize, new: usize) -> f64 {
        let Stretch { fade, block, apart, .. } = *self.song;
        if !self.places().contains(&new) {
            return f64::INFINITY;
        }
        let blocks = [old.min(new) / block, (old.max(new) + fade) / block + 2].map(|block| block.saturating_sub(self.hits.first).min(self.hits.rises.len()));
        let hit = self.hits.rises[blocks[0].saturating_sub(AFTER)..blocks[1]].iter().fold(0.0, |a: f64, b| a.max(*b));
        let alike = likeness(self.song.frames(old, fade), self.song.frames(new, fade), 2 * apart);
        // opposite sounds cancel each other
        1.0 - alike + 2.0 * (-alike).max(0.0) + 0.05 * (hit - 3.0).max(0.0) + 0.02
    }

    /// The place close to `new` that is most like the one at `old`.
    fn nearest(&self, old: usize, new: usize) -> usize {
        let Stretch { fade, places, apart, .. } = *self.song;
        let alike = |new: &usize| likeness(self.song.frames(old, fade), self.song.frames(*new, fade), apart);
        let near = new.saturating_sub(places)..=new + places;
        near.filter(|new| self.places().contains(new)).max_by(|a, b| alike(a).total_cmp(&alike(b))).unwrap_or(new)
    }

    /// The jump that is heard least for what it wins.
    fn next(&self) -> Jump {
        let Stretch { reach, shortest, places, .. } = *self.song;
        let is_slower = self.song.tempo.speed < 1.0;
        let jumps = self.moments().flat_map(|at| {
            let (old, place) = (self.follows(at), self.song.place(at));
            let most = if is_slower { old as f64 - place } else { place - old as f64 } + reach as f64;
            let lengths = (shortest..=most.clamp(0.0, 2.0 * reach as f64) as usize).step_by(places);
            lengths.filter_map(move |length| Some((at, length, if is_slower { old.checked_sub(length)? } else { old + length })))
        });
        self.best(jumps.map(|(at, length, to)| (self.cost(self.follows(at), to) / (length as f64 / reach as f64).powf(0.7), at, to)), false)
    }

    /// To where the song runs as it does after `end`.
    fn last(&self, end: End) -> Jump {
        let Stretch { settled, places, .. } = *self.song;
        let jumps = self.moments().flat_map(|at| {
            let own = at.saturating_add_signed(end.ahead);
            (own.saturating_sub(settled)..=own + settled).step_by(places).map(move |to| (at, to, to.abs_diff(own)))
        });
        self.best(jumps.map(|(at, to, beside)| (self.cost(self.follows(at), to) + 0.1 * beside as f64 / settled as f64, at, to)), true)
    }

    fn best(&self, jumps: impl Iterator<Item = (f64, usize, usize)>, is_last: bool) -> Jump {
        let possible = jumps.filter(|(cost, ..)| cost.is_finite());
        let (_, at, to) = possible.min_by(|a, b| a.0.total_cmp(&b.0)).unwrap_or((0.0, self.to, self.follows(self.to)));
        Jump { at, to: self.nearest(self.follows(at), to), is_last }
    }
}

/// 1 for the same sound, 0 for sounds that have nothing in common, -1 for the opposite one. Both sides are compared and not
/// their sum, in which a sound in opposite phase is missing.
fn likeness(a: &[[f32; 2]], b: &[[f32; 2]], apart: usize) -> f64 {
    let (mut both, mut old, mut new) = (0.0f32, 0.0f32, 0.0f32);
    for (a, b) in a.iter().zip(b).step_by(apart) {
        both += a[0] * b[0] + a[1] * b[1];
        old += a[0] * a[0] + a[1] * a[1];
        new += b[0] * b[0] + b[1] * b[1];
    }
    // silence is like silence
    const HUSH: f64 = 1e-6;
    (f64::from(both) + HUSH) / ((f64::from(old) + HUSH) * (f64::from(new) + HUSH)).sqrt()
}

/// The first number from `from` on for which it holds, or `to`. It has to hold for all after that one.
fn first(from: usize, to: usize, holds: impl Fn(usize) -> bool) -> usize {
    let (mut from, mut to) = (from, to);
    while from < to {
        let middle = from + (to - from) / 2;
        if holds(middle) { to = middle } else { from = middle + 1 }
    }
    from
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::f64::consts::TAU;

    const RATE: u32 = 44_100;

    /// The second at which this place of the song is heard.
    fn heard(tempo: Tempo, place: f64) -> f64 {
        let (mut from, mut to) = (0.0, 2.0 * place + 1.0);
        for _ in 0..80 {
            let middle = f64::midpoint(from, to);
            if tempo.passed(middle) < place { from = middle } else { to = middle }
        }
        from
    }

    fn step(rate: u32) -> usize {
        (f64::from(rate) * 0.023).round() as usize
    }

    fn stretched(rate: u32, tempo: Tempo, source: &[f32], piece: usize) -> Vec<f32> {
        let mut stretch = Stretch::new(rate, tempo);
        let mut out = Vec::new();
        for piece in source.chunks(piece) {
            stretch.push(piece, &mut out);
        }
        stretch.finish(&mut out);
        out
    }

    /// The same sound left and, half as loud, right.
    fn stereo(rate: u32, seconds: f64, sample: impl Fn(f64) -> f64) -> Vec<f32> {
        let frames = (seconds * f64::from(rate)) as usize;
        (0..frames).map(|frame| sample(frame as f64 / f64::from(rate)) as f32).flat_map(|value| [value, value / 2.0]).collect()
    }

    pub fn noise(frames: usize) -> Vec<f32> {
        let mut state = 0x2545_f491_u32;
        std::iter::repeat_with(|| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            (f64::from(state) / f64::from(u32::MAX) - 0.5) as f32
        })
        .take(frames * 2)
        .collect()
    }

    fn left(stereo: &[f32]) -> Vec<f64> {
        stereo.iter().step_by(2).map(|&sample| f64::from(sample)).collect()
    }

    fn level(samples: &[f64]) -> f64 {
        10.0 * (samples.iter().map(|s| s * s).sum::<f64>() / samples.len() as f64).log10()
    }

    #[test]
    fn a_tone_keeps_its_pitch_and_its_level() {
        let source = stereo(RATE, 10.0, |t| (t * 1000.0 * TAU).sin() * 0.5);
        for speed in [0.93, 1.08] {
            let tempo = Tempo { speed, hold: 60.0, glide: 16.0 };
            let out = stretched(RATE, tempo, &source, 2304);
            let expected = 10.0 / speed * f64::from(RATE);
            assert!((out.len() as f64 / 2.0 - expected).abs() <= step(RATE) as f64, "{speed}: {} of {expected}", out.len() / 2);

            let tone = left(&out);
            let rises: Vec<f64> = tone.windows(2).enumerate().filter(|(_, w)| w[0] < 0.0 && w[1] >= 0.0).map(|(i, w)| i as f64 - w[0] / (w[1] - w[0])).collect();
            let hz = (rises.len() - 1) as f64 / (rises[rises.len() - 1] - rises[0]) * f64::from(RATE);
            assert!((hz - 1000.0).abs() <= 2.0, "{speed}: {hz} Hz");
            let own = level(&left(&source));
            for (i, part) in tone.as_chunks::<441>().0.iter().enumerate() {
                assert!((level(part) - own).abs() <= 0.5, "{speed}: {} dB off after {i} x 10 ms", level(part) - own);
            }
        }
    }

    /// The level of the quietest window of so many seconds.
    fn quietest(samples: &[f64], window: f64) -> f64 {
        samples.windows((window * f64::from(RATE)).round() as usize).step_by(44).map(level).fold(f64::MAX, f64::min)
    }

    /// Notes that are held, in Hz, and the seconds over which their level is even.
    const HELD: [(&[f64], f64); 6] = [
        (&[440.0], 0.005),
        (&[1000.0], 0.005),
        (&[2500.0], 0.005),
        (&[4000.0], 0.005),
        (&[110.0, 220.0, 330.0, 440.0], 1.0 / 110.0),
        (&[55.0], 1.0 / 55.0),
    ];

    fn held(hz: &[f64], seconds: f64, phase: f64) -> Vec<f32> {
        stereo(RATE, seconds, |t| hz.iter().map(|hz| ((t * hz + phase) * TAU).sin() * 0.2).sum())
    }

    #[test]
    fn a_held_note_has_no_hole_where_the_glide_ends() {
        for (hz, window) in HELD {
            for (i, speed) in [1.08, 0.92, 1.06, 0.95, 1.04, 0.97, 1.02, 0.985].into_iter().enumerate() {
                for glide in [8.0, 16.0] {
                    let tempo = Tempo { speed, hold: 0.31 + 0.017 * i as f64, glide };
                    let source = held(hz, glide + 2.0, 0.13 * i as f64);
                    let out = left(&stretched(RATE, tempo, &source, 2304));
                    let seam = ((tempo.hold + glide) * f64::from(RATE)) as usize;
                    let lost = quietest(&left(&source), window) - quietest(&out[seam - 110_250..seam + 4410], window);
                    assert!(lost <= 2.0, "{hz:?} Hz, {tempo:?}: {lost:.1} dB");
                }
            }
        }
    }

    #[test]
    fn a_held_note_has_no_hole_before_the_song_ends() {
        for (hz, window) in HELD {
            for (i, speed) in [1.08, 0.92, 1.05, 0.96].into_iter().enumerate() {
                for more in 0..12 {
                    let source = held(hz, 1.0 + 0.0037 * f64::from(more), 0.13 * i as f64);
                    let out = left(&stretched(RATE, Tempo { speed, hold: 60.0, glide: 16.0 }, &source, 2304));
                    let lost = quietest(&left(&source), window) - quietest(&out, window);
                    assert!(lost <= 2.0, "{hz:?} Hz at {speed}, {more}: {lost:.1} dB");
                }
            }
        }
    }

    #[test]
    fn what_is_only_in_the_difference_of_the_sides_keeps_its_level() {
        let frames = RATE as usize * 4;
        for speed in [1.08, 0.93, 1.03] {
            for hz in [440.0, 1000.0] {
                let mut source = noise(frames);
                for (frame, sides) in source.as_chunks_mut::<2>().0.iter_mut().enumerate() {
                    let t = frame as f64 / f64::from(RATE);
                    let middle = sides[0] * (-(t % 0.25) * 20.0).exp() as f32;
                    let tone = ((t * hz * TAU).sin() * 0.2) as f32;
                    *sides = [middle + tone, middle - tone];
                }
                let difference = |stereo: &[f32]| -> Vec<f64> { stereo.as_chunks::<2>().0.iter().map(|[l, r]| f64::from(l - r)).collect() };
                let out = stretched(RATE, Tempo { speed, hold: 60.0, glide: 0.0 }, &source, 2304);
                let lost = quietest(&difference(&source), 0.005) - quietest(&difference(&out), 0.005);
                assert!(lost <= 1.0, "{hz} Hz at {speed}: {lost:.1} dB");
            }
        }
    }

    #[test]
    fn clicks_are_heard_where_the_tempo_puts_them() {
        const LENGTH: f64 = 0.003;
        let source = stereo(RATE, 66.0, |t| {
            let since = t % 0.5;
            if since < LENGTH { (since * 2000.0 * TAU).cos() * (1.0 - since / LENGTH) } else { 0.0 }
        });
        for speed in [1.05, 0.93, 1.08] {
            let tempo = Tempo { speed, hold: 8.0, glide: 16.0 };
            let out = left(&stretched(RATE, tempo, &source, 2304));
            let second = |frame: usize| frame as f64 / f64::from(RATE);
            let expected: Vec<f64> = (0..132).map(|click| heard(tempo, f64::from(click) * 0.5)).collect();
            assert!(expected[131] > 60.0);
            for (click, &at) in expected.iter().enumerate() {
                let from = ((at - 0.1).max(0.0) * f64::from(RATE)) as usize;
                let near = &out[from..(from + 8820).min(out.len())];
                let found = near.iter().position(|s| s.abs() > 0.5).unwrap_or_else(|| panic!("{speed}: no click {click}"));
                assert!((second(from + found) - at).abs() <= 0.012, "{speed}: click {click} at {} instead of {at}", second(from + found));
            }
            for (frame, sample) in out.iter().enumerate().filter(|(_, s)| s.abs() > 0.01) {
                let at = second(frame);
                assert!(expected.iter().any(|&click| (click - 0.012..=click + 0.012 + LENGTH).contains(&at)), "{speed}: {sample} at {at}");
            }
        }
    }

    #[test]
    fn after_the_glide_the_samples_are_those_of_the_song() {
        for rate in [22_050, RATE, 96_000] {
            let source = noise(rate as usize * 5);
            for (speed, hold, glide) in [(1.08, 1.0, 2.0), (0.93, 1.0, 2.0), (1.05, 0.0, 1.7), (0.95, 1.3, 0.0)] {
                let tempo = Tempo { speed, hold, glide };
                let out = stretched(rate, tempo, &source, 2304);
                let own = ((hold + glide) * f64::from(rate)).ceil() as usize;
                let place = (tempo.passed(own as f64 / f64::from(rate)) * f64::from(rate)).round() as usize;
                let near = rate as usize / 190;
                assert!((place - near..=place + near).any(|place| out[own * 2..] == source[place * 2..]), "{tempo:?} at {rate} Hz");
                assert_ne!(out[..own * 2], source[..own * 2]);
            }
        }
    }

    #[test]
    fn the_size_of_the_pieces_does_not_matter() {
        let source = noise(150_001);
        for (hold, glide) in [(0.8, 1.0), (60.0, 0.0)] {
            let tempo = Tempo { speed: 1.07, hold, glide };
            let whole = stretched(RATE, tempo, &source, source.len());
            assert_ne!(whole, source);
            for piece in [1, 7, 1152, 65_536] {
                assert!(stretched(RATE, tempo, &source, piece) == whole, "{piece} samples");
            }
        }
    }

    #[test]
    fn a_song_that_is_hardly_slowed_ends_close_to_its_place() {
        let source = noise(RATE as usize * 44);
        for speed in [0.9998, 0.99977] {
            let tempo = Tempo { speed, hold: 13.5, glide: 27.5 };
            let out = stretched(RATE, tempo, &source, 2304);
            let own = 41 * RATE as usize;
            let place = (tempo.passed(41.0) * f64::from(RATE)).round() as usize;
            let near = RATE as usize / 190;
            assert!((place - near..=place + near).any(|place| out[own * 2..own * 2 + 2000] == source[place * 2..place * 2 + 2000]), "{speed}");
        }
    }

    #[test]
    fn the_size_of_the_pieces_does_not_matter_for_a_tone_without_a_glide() {
        for (hz, speed, hold) in [(3690.6, 0.9478, 0.4498), (5566.5, 0.9395, 0.4445), (5796.6, 0.9458, 0.5478), (5485.9, 0.9617, 0.3247)] {
            let source = stereo(RATE, 1.1, |t| (t * hz * TAU).sin() * 0.5);
            let tempo = Tempo { speed, hold, glide: 0.0 };
            assert!(stretched(RATE, tempo, &source, 333) == stretched(RATE, tempo, &source, source.len()), "{hz} Hz");
        }
    }

    #[test]
    fn sounds_that_are_not_alike_keep_their_level() {
        let source = noise(RATE as usize * 6);
        for speed in [1.08, 0.93] {
            let out = stretched(RATE, Tempo { speed, hold: 60.0, glide: 0.0 }, &source, 2304);
            let lost = quietest(&left(&source), 0.005) - quietest(&left(&out), 0.005);
            assert!(lost <= 0.7, "{speed}: {lost:.2} dB");
        }
    }

    #[test]
    fn a_song_at_full_scale_stays_there() {
        let (mut song, _) = dense(8.0);
        song.iter_mut().for_each(|sample| *sample = (*sample * 8.0).tanh().clamp(-1.0, 1.0));
        for speed in [0.93, 0.9762, 1.0118, 1.07] {
            let out = stretched(RATE, Tempo { speed, hold: 60.0, glide: 0.0 }, &song, 2304);
            let peak = out.iter().fold(0.0, |a: f32, b| a.max(b.abs()));
            assert!(peak <= 1.0, "{speed}: {peak}");
        }
    }

    #[test]
    fn a_song_is_handed_on_to_its_last_sample() {
        let step = step(RATE);
        let lengths = [0, 1, 10, step - 1, step, step + 1, 2 * step, 2 * step + 500, 100_000, 100_300, 100_600, 100_900, 200_000];
        for speed in [0.92, 1.08] {
            for (hold, glide) in [(60.0, 16.0), (0.5, 60.0), (1.0, 1.0), (0.0, 0.01)] {
                let tempo = Tempo { speed, hold, glide };
                for frames in lengths {
                    let source = noise(frames);
                    let out = stretched(RATE, tempo, &source, 2304);
                    let expected = heard(tempo, frames as f64 / f64::from(RATE)) * f64::from(RATE);
                    assert!((out.len() as f64 / 2.0 - expected).abs() <= step as f64, "{tempo:?}, {frames}: {} of {expected}", out.len() / 2);
                    let last = frames.min(100) * 2;
                    let ends = out[out.len() - last..].iter().zip(&source[source.len() - last..]);
                    assert!(ends.clone().all(|(a, b)| (a - b).abs() < 0.02), "{tempo:?}, {frames}: {ends:?}");
                }
            }
        }
    }

    #[test]
    fn it_never_holds_more_than_a_second() {
        for rate in [8000, RATE, 192_000] {
            let mut stretch = Stretch::new(rate, Tempo { speed: 1.08, hold: 2.0, glide: 2.0 });
            let mut out = Vec::new();
            for piece in noise(rate as usize * 6).chunks(65_536) {
                stretch.push(piece, &mut out);
                assert!(stretch.buffer.capacity() <= rate as usize * 2, "{} samples at {rate} Hz", stretch.buffer.capacity());
            }
        }
        let mut stretch = Stretch::new(RATE, Tempo { speed: 1.08, hold: 600.0, glide: 0.0 });
        let (mut pushed, mut out) = (0, Vec::new());
        for piece in noise(RATE as usize * 3).chunks(1000) {
            stretch.push(piece, &mut out);
            pushed += piece.len();
            let place = out.len() as f64 / 2.0 * 1.08;
            assert!(pushed as f64 / 2.0 - place < f64::from(RATE) * 0.5, "{pushed} samples in, {} out", out.len());
        }
        assert_ne!(out[..], noise(RATE as usize * 3)[..out.len()]);
    }

    #[test]
    fn odd_numbers_neither_panic_nor_hang() {
        let source = noise(30_000);
        let odd = [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, -1.0, 0.0, 1e-300, 0.01, 0.5, 2.0, 50.0, 1e300];
        for rate in [0, 1, 40, 8000, RATE, u32::MAX] {
            for speed in odd {
                for (hold, glide) in [(0.0, 0.0), (0.1, 0.1), (0.1, 0.0), (f64::NAN, 0.2), (0.2, f64::NAN), (-1.0, 3.0), (1e18, 1.0), (f64::INFINITY, 1.0), (0.1, f64::INFINITY)] {
                    let out = stretched(rate, Tempo { speed, hold, glide }, &source, 2304);
                    assert!((1..=source.len() * 3).contains(&out.len()), "{rate} {speed} {hold} {glide}: {}", out.len());
                    assert!(out.iter().all(|sample| sample.abs() <= 1.0));
                }
            }
        }
        let broken = stretched(RATE, Tempo { speed: 1.08, hold: 9.0, glide: 0.0 }, &[f32::NAN; 60_000], 2304);
        assert!(broken.len() > 50_000);
    }

    /// A dense song: a chord of rough notes that changes twice a second, and a drum every 90 ms.
    fn dense(seconds: f64) -> (Vec<f32>, Vec<f64>) {
        let hiss = noise((seconds * f64::from(RATE)) as usize);
        let mut song = stereo(RATE, seconds, |t| {
            let root = [55.0, 65.4, 49.0, 73.4][(t * 2.0) as usize % 4];
            let notes = [1.0, 1.498, 2.0, 2.994, 4.01].map(|times| (0..12).map(|over| (t * root * times * f64::from(over + 1) * TAU).sin() / f64::from(over + 2)).sum::<f64>());
            (notes.iter().sum::<f64>() * 0.6).tanh() * 0.25
        });
        let hits: Vec<f64> = (1..).map(|hit| f64::from(hit) * 0.09).take_while(|at| *at < seconds - 0.1).collect();
        for at in &hits {
            let from = (at * f64::from(RATE)) as usize;
            for i in 0..1300 {
                let fall = (-(i as f32) / 260.0).exp();
                for side in 0..2 {
                    song[(from + i) * 2 + side] += hiss[(from + i) * 2 + side] * fall * 1.2;
                }
            }
        }
        (song, hits)
    }

    /// For every 32 frames of `out`: the frame of the song they are a copy of.
    fn copied_from(out: &[f32], song: &[f32], tempo: Tempo) -> Vec<Option<usize>> {
        let (out, song) = (out.as_chunks::<2>().0, song.as_chunks::<2>().0);
        let mut ahead = 0isize;
        let copies = out.as_chunks::<32>().0.iter().enumerate().map(|(i, block)| {
            let is_copy = |at: usize| song.get(at..at + 32).is_some_and(|part| part == block);
            let middle = (tempo.passed((i * 32) as f64 / f64::from(RATE)) * f64::from(RATE)) as usize;
            let near = middle.saturating_sub(900)..middle + 900;
            let found = (i * 32).checked_add_signed(ahead).filter(|at| is_copy(*at)).or_else(|| near.into_iter().find(|at| is_copy(*at)));
            ahead = found.map_or(ahead, |at| at as isize - (i * 32) as isize);
            found
        });
        copies.collect()
    }

    #[test]
    fn a_dense_song_is_nearly_everywhere_a_copy_of_itself() {
        let (song, _) = dense(12.0);
        for (speed, least) in [(0.9444, 0.93), (0.9762, 0.96), (1.0118, 0.98), (1.06, 0.93)] {
            let tempo = Tempo { speed, hold: 5.0, glide: 5.0 };
            let copies = copied_from(&stretched(RATE, tempo, &song, 2304), &song, tempo);
            let share = copies.iter().flatten().count() as f64 / copies.len() as f64;
            assert!(share >= least, "{speed}: {share:.3}");
        }
    }

    #[test]
    fn no_hit_is_lost_or_heard_twice() {
        let (song, hits) = dense(12.0);
        for speed in [0.9444, 0.9762, 1.0118, 1.06] {
            let tempo = Tempo { speed, hold: 5.0, glide: 5.0 };
            let copies = copied_from(&stretched(RATE, tempo, &song, 2304), &song, tempo);
            for hit in &hits {
                let at = (hit * f64::from(RATE)) as usize;
                let times = copies.iter().flatten().filter(|from| (**from..**from + 32).contains(&at)).count();
                assert_eq!(times, 1, "{speed}: the hit at {hit:.2} s");
            }
        }
    }

    #[test]
    #[ignore = "measures, in a release build: --nocapture"]
    fn how_long_it_takes() {
        for rate in [RATE, 192_000] {
            for (name, source) in [("noise", noise(rate as usize * 30)), ("tone", stereo(rate, 30.0, |t| (t * 220.0 * TAU).sin()))] {
                let tempo = Tempo { speed: 1.08, hold: 60.0, glide: 0.0 };
                let times: Vec<f64> = (0..5)
                    .map(|_| {
                        let began = std::time::Instant::now();
                        std::hint::black_box(stretched(rate, tempo, &source, 8192));
                        began.elapsed().as_secs_f64()
                    })
                    .collect();
                let slowest = times.iter().fold(0.0, |a: f64, &b| a.max(b));
                println!("{rate} Hz, {name}: {:.1} ms for 30 s, {:.3} % of real time (slowest of 5)", slowest * 1000.0, slowest / 30.0 * 100.0);
            }
        }
    }
}
