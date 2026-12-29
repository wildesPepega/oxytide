//! What a deck does while two songs sound at once: it follows the curves of its [`Voice`], and the end
//! of the old song may ring out as an echo.

use std::ops::Range;

use crate::eq::{Coeffs, Filter, FilterKind};
use crate::transition::{Curve, Voice};

/// Frames from one reading of the curves to the next.
const READING: u64 = 32;
/// A high-pass with its corner here is 6 dB down at the 150 Hz [`Voice::bass`] speaks of, and 21 dB at 60 Hz.
const BASS: f32 = 200.0;
/// Up to here the filter is mixed in little by little.
const FILTER_IN: f64 = 0.05;
/// The filter needs at least so many of the short ramps from open to its end. A curve that jumps would make it ring:
/// moved within one reading, it steps by up to the whole level of the song.
const FILTER_RAMPS: u64 = 4;
/// Added before a filter: in silence its state would shrink to numbers a processor is slow with.
const HUSH: f64 = 1e-25;
pub const REPEATS: u64 = 3;

/// Frames of the short ramp where a sound begins or ends.
pub fn ramp(rate: u32) -> u64 {
    u64::from(rate / 200).max(1)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Old,
    New,
}

/// How far two songs are into the time in which both sound.
#[derive(Clone, Copy)]
pub struct Place {
    /// Frames since the new song came in.
    pub at: u64,
    pub frames: u64,
    pub ramp: u64,
}

pub struct Part {
    pub side: Side,
    voice: Voice,
    now: Values,
    goal: Values,
    /// Frames until the curves are read again.
    left: u64,
    /// Frames until it is left out, and how many there were.
    leaves: Option<(u64, u64)>,
    rate: u32,
    bass: [Filter; 2],
    high: [Filter; 2],
    low: [Filter; 2],
}

#[derive(Clone, Copy, PartialEq)]
struct Values {
    volume: f64,
    /// How much of the bass is taken away.
    cut: f64,
    /// Like [`Voice::filter`].
    filter: f64,
}

impl Values {
    const PLAIN: Self = Self { volume: 1.0, cut: 0.0, filter: 0.0 };

    fn high_pass(self) -> f32 {
        20.0 * 60f32.powf(self.filter.max(0.0) as f32)
    }

    fn low_pass(self) -> f32 {
        17_500.0 * 50f32.powf(self.filter.min(0.0) as f32)
    }

    /// How much of the low-pass (below 0) or the high-pass is heard.
    fn mixed_in(self) -> f64 {
        (self.filter / FILTER_IN).clamp(-1.0, 1.0)
    }
}

impl Part {
    pub fn new(side: Side, voice: Voice, place: Place, rate: u32) -> Self {
        let now = aim(side, &voice, place);
        let filters = |kind, freq| [Filter::new(Coeffs::butterworth(kind, freq, rate)); 2];
        Self {
            side,
            voice,
            now,
            goal: now,
            left: 0,
            leaves: None,
            rate,
            bass: filters(FilterKind::LowCut, BASS),
            high: filters(FilterKind::LowCut, now.high_pass()),
            low: filters(FilterKind::HighCut, now.low_pass()),
        }
    }

    /// Whether there is something to be heard before the curves say anything.
    pub fn begins_loud(&self) -> bool {
        self.now.volume > 0.0
    }

    /// The overlap is over for it: from here on it would leave every sample as it is.
    pub fn is_over(&self, place: Place) -> bool {
        matches!(self.leaves, Some((0, _))) || self.side == Side::New && place.at >= place.frames + place.ramp && self.left == 0 && self.now == Values::PLAIN
    }

    /// The deck goes back to its own sound within the short ramp, whatever the curves say.
    pub fn leave(&mut self, ramp: u64) {
        self.leaves = Some((ramp, ramp));
    }

    pub fn process(&mut self, frame: [f32; 2], place: Place) -> [f32; 2] {
        if self.left == 0 {
            self.read(place);
        }
        let Values { volume, cut, .. } = self.now;
        let mixed_in = self.now.mixed_in();
        let mut out = frame;
        for (channel, sample) in out.iter_mut().enumerate() {
            let mut x = f64::from(*sample);
            let bassless = self.bass[channel].process(x + HUSH);
            if cut > 0.0 {
                x += cut * (bassless - x);
            }
            let high = self.high[channel].process(x + HUSH);
            let low = self.low[channel].process(x + HUSH);
            if mixed_in > 0.0 {
                x += mixed_in * (high - x);
            } else if mixed_in < 0.0 {
                x -= mixed_in * (low - x);
            }
            *sample = (x * volume) as f32;
        }
        self.glide();
        if let Some((left, of)) = &mut self.leaves {
            *left = left.saturating_sub(1);
            let share = *left as f32 / *of as f32;
            out = [0, 1].map(|channel| frame[channel] + (out[channel] - frame[channel]) * share);
        }
        out
    }

    fn read(&mut self, place: Place) {
        // a reading falls on the end of the overlap and on that of the ramp after it
        let ends = [place.frames, place.frames.saturating_add(place.ramp)];
        self.left = ends.iter().filter_map(|end| end.checked_sub(place.at)).filter(|left| *left > 0).fold(READING, u64::min);
        self.goal = aim(self.side, &self.voice, Place { at: place.at + self.left, ..place });
        let frames = self.left as f64;
        let furthest = frames / (FILTER_RAMPS * place.ramp) as f64;
        self.goal.filter = self.goal.filter.clamp(self.now.filter - furthest, self.now.filter + furthest);
        let (high, low) = (self.goal.high_pass(), self.goal.low_pass());
        for (filters, kind, freq) in [(&mut self.high, FilterKind::LowCut, high), (&mut self.low, FilterKind::HighCut, low)] {
            let coeffs = Coeffs::butterworth(kind, freq, self.rate);
            filters.iter_mut().for_each(|filter| filter.retarget(coeffs, frames));
        }
    }

    fn glide(&mut self) {
        let left = self.left as f64;
        self.left -= 1;
        if self.left == 0 {
            self.now = self.goal;
        } else {
            for (now, goal) in [(&mut self.now.volume, self.goal.volume), (&mut self.now.cut, self.goal.cut), (&mut self.now.filter, self.goal.filter)] {
                *now += (goal - *now) / left;
            }
        }
        self.high.iter_mut().chain(&mut self.low).for_each(Filter::advance);
    }
}

/// What the curves say at `place`. The old song comes from its own sound, the new one goes back to it: what
/// a curve is away from that at this edge is made up for within the short ramp.
fn aim(side: Side, voice: &Voice, place: Place) -> Values {
    if place.frames == 0 {
        return Values::PLAIN;
    }
    let through = (place.at as f64 / place.frames as f64).min(1.0) as f32;
    // how much of the way there is left
    let away = match side {
        Side::Old => 1.0 - place.at as f64 / place.ramp as f64,
        Side::New => place.at.saturating_sub(place.frames) as f64 / place.ramp as f64,
    }
    .clamp(0.0, 1.0);
    let edge = if side == Side::Old { 0.0 } else { 1.0 };
    let read = |curve: &Curve, [low, high]: [f32; 2], plain: f64| {
        let [value, at_edge] = [through, edge].map(|at| {
            let value = curve.at(at);
            if value.is_finite() { f64::from(value.clamp(low, high)) } else { plain }
        });
        value + (plain - at_edge) * away
    };
    Values {
        volume: read(&voice.volume, [0.0, 2.0], 1.0),
        cut: 1.0 - read(&voice.bass, [0.0, 1.0], 1.0),
        filter: read(&voice.filter, [-1.0, 1.0], 0.0),
    }
}

/// Keeps the end of the old song and plays it three times more, quieter each time.
#[derive(Default)]
pub struct Echo {
    room: Option<Box<[f32]>>,
    /// The frames of the piece that are there, counted from its beginning.
    kept: Range<u64>,
}

impl Echo {
    /// Takes the room for it; gives back one it has no use for.
    pub fn furnish(&mut self, room: Box<[f32]>) -> Option<Box<[f32]>> {
        if self.room.is_some() {
            return Some(room);
        }
        self.room = Some(room);
        None
    }

    pub fn forget(&mut self) {
        self.kept = 0..0;
    }

    fn every(&self, repeat: Option<(u32, f32)>) -> u64 {
        let room = self.room.as_ref().map_or(0, |room| room.len() / 2) as u64;
        repeat.map_or(0, |(every, _)| u64::from(every).min(room))
    }

    /// Keeps a frame that is heard `left` frames before the overlap is over.
    pub fn keep(&mut self, repeat: Option<(u32, f32)>, left: u64, frame: [f32; 2]) {
        let every = self.every(repeat);
        if left == 0 || left > every {
            return;
        }
        let at = every - left;
        if at != self.kept.end {
            self.kept.start = at;
        }
        self.kept.end = at + 1;
        if let Some(room) = &mut self.room {
            room[at as usize * 2..][..2].copy_from_slice(&frame);
        }
    }

    /// The frame `since` frames after the overlap; `None` once it is silent.
    pub fn play(&self, repeat: Option<(u32, f32)>, since: u64, ramp: u64) -> Option<[f32; 2]> {
        let every = self.every(repeat);
        let (_, level) = repeat.filter(|_| every > 0 && self.kept.end == every && since < every * REPEATS)?;
        let (round, at) = ((since / every) as i32, since % every);
        if at < self.kept.start {
            return Some([0.0; 2]);
        }
        let edge = (at - self.kept.start).min(every - 1 - at).min(ramp) as f32 / ramp as f32;
        let level = if level.is_finite() { level.clamp(0.0, 1.0) } else { 0.0 };
        let gain = level * 0.5f32.powi(round) * edge;
        let room = self.room.as_ref()?;
        Some([0, 1].map(|channel| room[at as usize * 2 + channel] * gain))
    }
}
