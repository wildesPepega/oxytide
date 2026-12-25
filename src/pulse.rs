//! The bass and eight bands of the last moments, for shapes that move with the music.

use std::collections::VecDeque;

use crate::eq::{Run, MAX_FREQ, MIN_FREQ, SPEC_BINS};

pub const BANDS: usize = 8;

/// The seconds that can be looked back, and those that the analyser may be ahead of the speakers.
const KEEP: f64 = 0.8;
const AHEAD: f64 = 0.5;
/// Values closer together than this count as one, which bounds the history. The analyser's are 5.3 ms
/// apart at 192 kHz.
const STEP: f64 = 0.005;
/// Without a new value for this long the music has stopped, and the last one fades.
const HOLD: f64 = 0.2;
const FADE: f64 = 0.25;
/// The first step after a pause.
const FIRST_STEP: f64 = 1.0 / 60.0;
/// How far a value moves in a second at most. The reference follows a louder sound at once, so a
/// beat would otherwise jump from 0 to 1.
const SPEED: f64 = 12.0;

/// The levels below the loudest that can be seen, as in the playing bars.
const RANGE_DB: f32 = 30.0;
/// The reference falls no further, or silence would be as loud as music.
const QUIETEST_DB: f32 = -60.0;
/// How fast it falls per second.
const RECOVERY_DB: f64 = 4.0;
/// Music is quieter towards the top: added per band, as much per octave as in the playing bars.
const LIFT_DB: f32 = 1.3;

/// The bass, then the bands.
type Levels = [f32; 1 + BANDS];

struct Point {
    at: f64,
    levels: Levels,
}

pub struct Pulse {
    /// In the order of time, the last ones may lie ahead of `now`.
    points: VecDeque<Point>,
    now: f64,
    /// The loudest recent level in dB.
    reference: f32,
}

impl Default for Pulse {
    fn default() -> Self {
        Self { points: VecDeque::new(), now: 0.0, reference: QUIETEST_DB }
    }
}

impl Pulse {
    /// Takes what the analyser has found since the last call. `ago` counts from `now` afterwards, in
    /// seconds like the runs.
    pub fn follow(&mut self, now: f64, runs: &[Run]) {
        if !now.is_finite() {
            return;
        }
        for run in runs {
            self.push(run.heard_at.min(now + AHEAD), &run.spectrum);
        }
        self.now = now;
    }

    /// `spectrum` in dB is heard at `now`.
    pub fn push(&mut self, now: f64, spectrum: &[f32; SPEC_BINS]) {
        let Some(passed) = self.make_room(now) else { return };
        let loudness = loudness(spectrum);
        let loudest = loudness.into_iter().fold(QUIETEST_DB, f32::max);
        self.reference = loudest.max(self.reference - (RECOVERY_DB * passed) as f32);
        let most = (SPEED * passed) as f32;
        let last = self.points.back().map_or([0.0; 1 + BANDS], |point| point.levels);
        let [kick, bands @ ..]: Levels = std::array::from_fn(|i| {
            let share = ((loudness[i] - self.reference) / RANGE_DB + 1.0).clamp(0.0, 1.0);
            (share * share).clamp(last[i] - most, last[i] + most)
        });
        self.put(now, kick, bands);
    }

    /// Finished levels from 0 to 1, heard at `now`.
    pub fn put(&mut self, now: f64, kick: f32, bands: [f32; BANDS]) {
        if self.make_room(now).is_none() {
            return;
        }
        let levels = std::array::from_fn(|i| if i == 0 { kick } else { bands[i - 1] });
        self.points.push_back(Point { at: now, levels: levels.map(|level: f32| if level.is_finite() { level.clamp(0.0, 1.0) } else { 0.0 }) });
        while self.points.get(1).is_some_and(|point| point.at < now - KEEP - AHEAD) {
            self.points.pop_front();
        }
    }

    /// Prepares the history for a value at `now` and tells the time since the last one, or `None` if
    /// there is no place for it.
    fn make_room(&mut self, now: f64) -> Option<f64> {
        if !now.is_finite() {
            return None;
        }
        self.now = now;
        let Some(last) = self.points.back() else {
            self.points.push_back(Point { at: now - FIRST_STEP, levels: [0.0; 1 + BANDS] });
            return Some(FIRST_STEP);
        };
        let (at, levels) = (last.at, last.levels);
        let passed = now - at;
        if passed.abs() < STEP {
            return None;
        }
        if passed < 0.0 {
            // the time was set back: what was heard before it is as long ago as before
            self.points.iter_mut().for_each(|point| point.at += passed);
            return None;
        }
        if passed <= HOLD + FIRST_STEP {
            return Some(passed);
        }
        let begin = now - FIRST_STEP;
        for corner in [at + HOLD, at + HOLD + FADE, begin] {
            if corner <= begin {
                self.points.push_back(Point { at: corner, levels: levels.map(|level| level * fade(corner - at)) });
            }
        }
        Some(FIRST_STEP)
    }

    /// The loudness of the bass (40 to 120 Hz) `ago` seconds ago, from 0 to 1 for up to 0.8 seconds.
    #[cfg_attr(not(test), expect(dead_code, reason = "the front of the flood is the first to use it"))]
    pub fn kick(&self, ago: f32) -> f32 {
        self.level(0, ago)
    }

    /// The same for one of the [`BANDS`] from 40 Hz to 16 kHz.
    #[cfg_attr(not(test), expect(dead_code, reason = "the front of the flood is the first to use it"))]
    pub fn band(&self, band: usize, ago: f32) -> f32 {
        self.level(1 + band.min(BANDS - 1), ago)
    }

    fn level(&self, index: usize, ago: f32) -> f32 {
        let at = self.now - if ago > 0.0 { f64::from(ago).min(KEEP) } else { 0.0 };
        let next = self.points.partition_point(|point| point.at <= at);
        let Some(point) = next.checked_sub(1).map(|last| &self.points[last]) else { return 0.0 };
        let level = point.levels[index];
        match self.points.get(next) {
            Some(next) => level + (next.levels[index] - level) * ((at - point.at) / (next.at - point.at)) as f32,
            None => level * fade(at - point.at),
        }
    }
}

/// What is left of a value `passed` seconds after it if none follows.
fn fade(passed: f64) -> f32 {
    (1.0 - (passed - HOLD) / FADE).clamp(0.0, 1.0) as f32
}

fn loudness(spectrum: &[f32; SPEC_BINS]) -> Levels {
    let mean = |from: f32, to: f32| {
        let bin_of = |freq: f32| ((freq / MIN_FREQ).ln() / (MAX_FREQ / MIN_FREQ).ln() * SPEC_BINS as f32).round() as usize;
        let bins = &spectrum[bin_of(from)..bin_of(to)];
        bins.iter().map(|db| if db.is_finite() { db.clamp(-100.0, 6.0) } else { -100.0 }).sum::<f32>() / bins.len() as f32
    };
    let edge = |band: usize| 40.0 * 400.0_f32.powf(band as f32 / BANDS as f32);
    std::array::from_fn(|i| match i {
        0 => mean(40.0, 120.0),
        _ => mean(edge(i - 1), edge(i)) + (i - 1) as f32 * LIFT_DB,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The analyser's runs at 44.1 kHz.
    const RUN: f64 = 1024.0 / 44_100.0;
    const FRAME: f64 = 1.0 / 60.0;
    const SILENCE: [f32; SPEC_BINS] = [-100.0; SPEC_BINS];

    /// `db` from 40 to 120 Hz.
    fn bass(db: f32) -> [f32; SPEC_BINS] {
        std::array::from_fn(|bin| if (12..31).contains(&bin) { db } else { -100.0 })
    }

    /// Twice a second a tenth of a second of bass.
    fn beats(at: f64, db: f32) -> [f32; SPEC_BINS] {
        if at.rem_euclid(0.5) < 0.1 { bass(db) } else { bass(db - 40.0) }
    }

    fn play(pulse: &mut Pulse, from: f64, to: f64, spectrum: impl Fn(f64) -> [f32; SPEC_BINS]) {
        for run in 0..((to - from) / RUN) as usize {
            let at = from + run as f64 * RUN;
            pulse.push(at, &spectrum(at));
        }
    }

    fn all(pulse: &Pulse) -> Vec<f32> {
        (0..=16).map(|i| i as f32 * 0.05).flat_map(|ago| (0..BANDS).map(move |band| pulse.band(band, ago)).chain([pulse.kick(ago)])).collect()
    }

    fn loudest_kick(pulse: &Pulse) -> f32 {
        (0..=80).map(|i| pulse.kick(i as f32 * 0.01)).fold(0.0, f32::max)
    }

    #[test]
    fn silence_is_zero_and_nothing_leaves_its_range() {
        let mut pulse = Pulse::default();
        assert!(all(&pulse).iter().all(|v| *v == 0.0));
        play(&mut pulse, 0.0, 30.0, |_| SILENCE);
        assert!(all(&pulse).iter().all(|v| *v == 0.0), "{:?}", all(&pulse));
        play(&mut pulse, 30.0, 32.0, |_| [6.0; SPEC_BINS]);
        assert!(all(&pulse).iter().all(|v| (0.0..=1.0).contains(v)), "{:?}", all(&pulse));
        assert!(pulse.band(BANDS - 1, 0.0) > 0.9 && pulse.kick(0.0) > 0.1);
    }

    #[test]
    fn a_beat_can_be_looked_up_later() {
        let mut pulse = Pulse::default();
        play(&mut pulse, 0.0, 1.45, |at| if (1.0..1.1).contains(&at) { bass(-20.0) } else { SILENCE });
        assert!(pulse.kick(0.0) < 0.1 && pulse.kick(0.35) > 0.8, "{} {}", pulse.kick(0.0), pulse.kick(0.35));
        assert!(pulse.kick(0.6) < 0.1 && pulse.kick(0.8) < 0.1);
    }

    #[test]
    fn values_glide_between_two_runs() {
        let mut pulse = Pulse::default();
        let mut runs = 0;
        let mut last: Option<Vec<f32>> = None;
        for frame in 0..600 {
            let now = f64::from(frame) * FRAME;
            while f64::from(runs) * RUN <= now {
                let at = f64::from(runs) * RUN;
                pulse.push(at, &if at.rem_euclid(0.3) < 0.15 { [-10.0; SPEC_BINS] } else { SILENCE });
                runs += 1;
            }
            pulse.follow(now, &[]);
            let values = all(&pulse);
            if let Some(last) = last {
                let step = last.iter().zip(&values).map(|(a, b)| (a - b).abs()).fold(0.0, f32::max);
                assert!(step <= 0.35, "{step} at {now}");
            }
            last = Some(values);
        }
        assert!(loudest_kick(&pulse) > 0.4);
    }

    #[test]
    fn quiet_music_moves_too() {
        let mut pulse = Pulse::default();
        play(&mut pulse, 0.0, 3.0, |at| beats(at, -15.0));
        let loud = loudest_kick(&pulse);
        play(&mut pulse, 3.0, 8.2, |at| beats(at, -35.0));
        let quiet = loudest_kick(&pulse);
        assert!(loud > 0.8 && (loud - quiet).abs() < 0.1, "{loud} and {quiet}");
    }

    #[test]
    fn the_bands_share_the_range_evenly_by_octaves() {
        // 40 Hz to 16 kHz are 8.64 octaves, and the spectrum has about twelve bins in each
        let bin_of = |freq: f32| ((freq / 20.0).ln() / 1000.0_f32.ln() * SPEC_BINS as f32) as usize;
        for band in 0..BANDS {
            let middle = 40.0 * 400.0_f32.powf((band as f32 + 0.5) / BANDS as f32);
            let mut spectrum = SILENCE;
            spectrum[bin_of(middle) - 5..=bin_of(middle) + 5].fill(-10.0);
            let mut pulse = Pulse::default();
            play(&mut pulse, 0.0, 1.0, |_| spectrum);
            let values: Vec<f32> = (0..BANDS).map(|band| pulse.band(band, 0.0)).collect();
            assert!(values.iter().enumerate().all(|(i, v)| if i == band { *v > 0.9 } else { *v < 0.1 }), "{band}: {values:?}");
        }
    }

    #[test]
    fn what_comes_ahead_of_the_speakers_waits() {
        let run = |heard_at, spectrum| Run { heard_at, spectrum };
        let mut pulse = Pulse::default();
        pulse.follow(10.0, &[run(10.0, SILENCE), run(10.1, SILENCE), run(10.2, bass(-20.0)), run(10.3, bass(-20.0))]);
        assert!(pulse.kick(0.0) == 0.0);
        pulse.follow(10.1, &[]);
        assert!(pulse.kick(0.0) < 0.05);
        pulse.follow(10.3, &[]);
        assert!(pulse.kick(0.0) > 0.9 && pulse.kick(0.2) < 0.05);
    }

    #[test]
    fn after_a_pause_the_last_beat_does_not_come_back() {
        let mut pulse = Pulse::default();
        play(&mut pulse, 0.0, 1.0, |_| bass(-20.0));
        let mut last = pulse.kick(0.0);
        assert!(last > 0.9);
        // nothing new for ten seconds
        for frame in 0..600 {
            pulse.follow(1.0 + f64::from(frame) * FRAME, &[]);
            assert!((last - pulse.kick(0.0)).abs() < 0.35);
            last = pulse.kick(0.0);
        }
        assert!(all(&pulse).iter().all(|v| *v == 0.0));
        pulse.push(11.0, &bass(-20.0));
        assert!((0.05..0.35).contains(&pulse.kick(0.0)), "{}", pulse.kick(0.0));
        assert!((1..=16).all(|i| pulse.kick(i as f32 * 0.05) < 1e-6));
    }

    #[test]
    fn going_back_in_time_changes_nothing_at_once() {
        let mut pulse = Pulse::default();
        play(&mut pulse, 100.0, 103.0, |at| beats(at, -20.0));
        let before = all(&pulse);
        pulse.push(5.0, &SILENCE);
        let step = before.iter().zip(all(&pulse)).map(|(a, b)| (a - b).abs()).fold(0.0, f32::max);
        assert!(step < 0.01, "{step}");
        play(&mut pulse, 5.0, 6.5, |_| SILENCE);
        assert!(all(&pulse).iter().all(|v| *v < 0.01));
    }

    #[test]
    fn the_history_is_bounded_and_finite_whatever_comes() {
        let mut pulse = Pulse::default();
        let mut most = 0;
        let mut seed = 1_u32;
        let mut random = || {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            f64::from(seed >> 8) / f64::from(1 << 24)
        };
        let mut check = |pulse: &Pulse| {
            most = most.max(pulse.points.len());
            assert!([0.0, 0.35, 0.8, -1.0, 9.0, f32::NAN].iter().all(|ago| (0.0..=1.0).contains(&pulse.kick(*ago))));
            assert!((0.0..=1.0).contains(&pulse.band(usize::MAX, 0.1)));
        };
        let strange = [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, f32::MAX, -20.0];
        for i in 0..200_000 {
            pulse.push(f64::from(i) * 1e-4, &[strange[i as usize % 5]; SPEC_BINS]);
            check(&pulse);
        }
        for i in 0..50_000 {
            pulse.push(20.0 - f64::from(i) * 0.003, &bass(-20.0));
            check(&pulse);
        }
        for _ in 0..50_000 {
            let now = random() * [0.01, 1.0, 1e12][(random() * 3.0) as usize];
            pulse.put(now, strange[(random() * 5.0) as usize], [strange[(random() * 5.0) as usize]; BANDS]);
            pulse.follow(random() * 1e3, &[Run { heard_at: random() * 1e6, spectrum: SILENCE }]);
            check(&pulse);
        }
        for now in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, f64::MAX, f64::MIN] {
            pulse.push(now, &bass(-20.0));
            pulse.follow(now, &[Run { heard_at: now, spectrum: bass(-20.0) }]);
            check(&pulse);
        }
        assert!((100..400).contains(&most), "{most}");
        // and it still works
        play(&mut pulse, 50.0, 51.0, |_| bass(-20.0));
        assert!(pulse.kick(0.0) > 0.9);
    }
}
