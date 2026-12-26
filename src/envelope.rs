//! The loudness of songs over time, `PER_SECOND` values a second, for the waveform.

use std::collections::HashMap;

pub const PER_SECOND: usize = 100;
/// The RMS that is drawn at full height.
pub const FULL: f32 = 0.5;
pub const SONGS: usize = 200;
pub const BYTES: usize = 8 * 1024 * 1024;

/// Values in 24 hours; nothing is kept beyond that.
const DAY: usize = 24 * 60 * 60 * PER_SECOND;

/// 0 where the loudness is not known, else 1..=255.
pub fn value(rms: f32) -> u8 {
    // the root lifts quiet passages; NaN gets through both steps and the cast makes it 0
    1 + (254.0 * (rms / FULL).clamp(0.0, 1.0).sqrt()).round() as u8
}

/// From a stored value to the share of the height, 0 to 1.
#[cfg(test)]
pub fn share(value: u8) -> f32 {
    f32::from(value.saturating_sub(1)) / 254.0
}

pub struct Meter {
    rate: u64,
    /// Grows by `PER_SECOND` a frame; a value is due each time it reaches the rate, so that windows
    /// which are no whole number of frames differ by one and never drift.
    phase: u64,
    sum: f64,
    samples: u32,
    /// The index of the next value in the song; NaN stays NaN, which `put` refuses.
    next: f64,
    done: Vec<u8>,
}

impl Meter {
    pub fn new(rate: u32, start: f64) -> Self {
        Self { rate: Self::usable(rate), phase: 0, sum: 0.0, samples: 0, next: (start * PER_SECOND as f64).round(), done: Vec::new() }
    }

    /// A lower rate would make more than one value of a frame.
    fn usable(rate: u32) -> u64 {
        u64::from(rate).max(PER_SECOND as u64)
    }

    /// Interleaved stereo.
    pub fn push(&mut self, stereo: &[f32]) {
        for &sample in stereo {
            let sample = if sample.is_finite() { f64::from(sample) } else { 0.0 };
            self.sum += sample * sample;
            self.samples += 1;
            // a slice may end between the two channels of a frame
            if self.samples % 2 == 1 {
                continue;
            }
            self.phase += PER_SECOND as u64;
            if self.phase >= self.rate {
                self.phase -= self.rate;
                self.done.push(value((self.sum / f64::from(self.samples)).sqrt() as f32));
                self.sum = 0.0;
                self.samples = 0;
                self.next += 1.0;
            }
        }
    }

    /// The value that has begun goes on: a new meter would begin at the next one and leave this one unknown.
    pub fn set_rate(&mut self, rate: u32) {
        let rate = Self::usable(rate);
        self.phase = self.phase * rate / self.rate;
        self.rate = rate;
    }

    pub fn finished(&self) -> usize {
        self.done.len()
    }

    /// The values finished since the last call and the second the first one begins at.
    pub fn take(&mut self) -> Option<(f64, Vec<u8>)> {
        if self.done.is_empty() {
            return None;
        }
        let from = (self.next - self.done.len() as f64) / PER_SECOND as f64;
        Some((from, std::mem::take(&mut self.done)))
    }
}

#[derive(Default)]
pub struct Envelope {
    values: Vec<u8>,
    is_whole: bool,
}

impl Envelope {
    /// Whether it took them.
    pub fn put(&mut self, from: f64, values: &[u8]) -> bool {
        let at = (from * PER_SECOND as f64).round();
        let fits_a_day = at >= 0.0 && at + values.len() as f64 <= DAY as f64;
        if self.is_whole || values.is_empty() || !fits_a_day {
            return false;
        }
        let at = at as usize;
        let end = at + values.len();
        if end > self.values.len() {
            self.values.resize(end, 0);
        }
        self.values[at..end].copy_from_slice(values);
        true
    }

    #[cfg_attr(not(any(test, debug_assertions)), expect(dead_code, reason = "for the loader of whole songs, and the demo"))]
    pub fn whole(mut values: Vec<u8>) -> Self {
        values.shrink_to_fit();
        Self { values, is_whole: true }
    }

    pub fn is_whole(&self) -> bool {
        self.is_whole
    }

    /// The mean share of the known values between two seconds, or `None` if none is known.
    pub fn level(&self, from: f64, to: f64) -> Option<f32> {
        if from.is_nan() || to <= from {
            return None;
        }
        // casts saturate: below zero and NaN become 0
        let first = (from * PER_SECOND as f64).floor() as usize;
        let end = ((to * PER_SECOND as f64).ceil() as usize).min(self.values.len());
        let (mut sum, mut known) = (0_u64, 0_u64);
        // blocks small enough for `u32` sums, which the compiler turns into vector code
        for block in self.values.get(first..end)?.chunks(1 << 16) {
            let (s, n) = block.iter().fold((0_u32, 0_u32), |(s, n), &v| (s + u32::from(v), n + u32::from(v != 0)));
            sum += u64::from(s);
            known += u64::from(n);
        }
        // `share` of the mean stored value; the unknown ones add nothing to either number
        (known > 0).then(|| ((sum - known) as f64 / known as f64 / 254.0) as f32)
    }

    /// The second up to which everything from the start is known.
    #[cfg_attr(not(test), expect(dead_code, reason = "for the loader of whole songs"))]
    pub fn known_to(&self) -> f64 {
        let known = self.values.iter().position(|&v| v == 0).unwrap_or(self.values.len());
        known as f64 / PER_SECOND as f64
    }
}

/// Not `Lru`: that one keeps whatever the last two frames read, and has a single budget.
#[derive(Default)]
pub struct Store {
    /// By song id, each with the number of its last use.
    songs: HashMap<u64, (Envelope, u64)>,
    uses: u64,
    bytes: usize,
}

impl Store {
    pub fn get(&mut self, song: u64) -> Option<&Envelope> {
        let (envelope, used) = self.songs.get_mut(&song)?;
        self.uses += 1;
        *used = self.uses;
        Some(envelope)
    }

    #[cfg_attr(not(any(test, debug_assertions)), expect(dead_code, reason = "for the loader of whole songs, and the demo"))]
    pub fn has_whole(&self, song: u64) -> bool {
        self.songs.get(&song).is_some_and(|(envelope, _)| envelope.is_whole())
    }

    pub fn put(&mut self, song: u64, from: f64, values: &[u8]) {
        let (envelope, used) = self.songs.entry(song).or_default();
        let before = envelope.values.len();
        if !envelope.put(from, values) {
            // uses count from 1, so this song was not here before
            if *used == 0 {
                self.songs.remove(&song);
            }
            return;
        }
        self.bytes += envelope.values.len() - before;
        self.uses += 1;
        *used = self.uses;
        self.trim(song);
    }

    #[cfg_attr(not(any(test, debug_assertions)), expect(dead_code, reason = "for the loader of whole songs, and the demo"))]
    pub fn set_whole(&mut self, song: u64, envelope: Envelope) {
        self.uses += 1;
        self.bytes += envelope.values.len();
        if let Some((old, _)) = self.songs.insert(song, (envelope, self.uses)) {
            self.bytes -= old.values.len();
        }
        self.trim(song);
    }

    fn trim(&mut self, written: u64) {
        while self.songs.len() > SONGS || self.bytes > BYTES {
            let others = self.songs.iter().filter(|(&song, _)| song != written);
            let Some(oldest) = others.min_by_key(|(_, (_, used))| *used).map(|(&song, _)| song) else { break };
            if let Some((envelope, _)) = self.songs.remove(&oldest) {
                self.bytes -= envelope.values.len();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Both channels alike.
    fn sine(rate: u32, seconds: f64, amplitude: f32) -> Vec<f32> {
        let frames = (f64::from(rate) * seconds).round() as usize;
        (0..frames)
            .flat_map(|i| {
                let s = amplitude * (std::f64::consts::TAU * 1000.0 * i as f64 / f64::from(rate)).sin() as f32;
                [s, s]
            })
            .collect()
    }

    fn measured(rate: u32, stereo: &[f32], chunk: usize) -> Vec<u8> {
        let mut meter = Meter::new(rate, 0.0);
        stereo.chunks(chunk).for_each(|c| meter.push(c));
        meter.take().map(|(_, values)| values).unwrap_or_default()
    }

    #[test]
    fn silence_is_known_and_low() {
        assert_eq!(value(0.0), 1);
        assert_eq!(value(0.125), 128);
        assert_eq!(value(0.5), 255);
        assert_eq!(value(2.0), 255);
        assert_eq!(value(f32::NAN), 1);
        assert_eq!(share(0), 0.0);
        assert_eq!(share(1), 0.0);
        assert_eq!(share(128), 0.5);
        assert_eq!(share(255), 1.0);
    }

    #[test]
    fn a_meter_gives_a_hundred_values_a_second() {
        let expected = value(0.353_55);
        for rate in [44_100, 48_000, 96_000] {
            let mut meter = Meter::new(rate, 0.0);
            meter.push(&sine(rate, 1.0, 0.5));
            let (from, values) = meter.take().expect("values");
            assert_eq!((from, values.len()), (0.0, 100), "at {rate} Hz");
            assert!(values.iter().all(|v| v.abs_diff(expected) <= 1), "at {rate} Hz: {values:?}");
            assert_eq!(meter.take(), None);
        }
    }

    #[test]
    fn a_meter_that_starts_inside_the_song_says_where() {
        let mut meter = Meter::new(44_100, 12.34);
        meter.push(&sine(44_100, 0.5, 0.5));
        let (from, values) = meter.take().expect("values");
        assert_eq!((from, values.len()), (12.34, 50));
        let mut envelope = Envelope::default();
        envelope.put(from, &values);
        assert_eq!(envelope.values.len(), 1284);
        assert_eq!(envelope.values.iter().position(|&v| v != 0), Some(1234));

        meter.push(&sine(44_100, 0.25, 0.5));
        let (from, values) = meter.take().expect("more values");
        assert_eq!((from, values.len()), (12.84, 25));
    }

    #[test]
    fn a_window_that_is_no_whole_number_of_frames_does_not_drift() {
        // 220.5 frames to a value; loud from the 30th second on
        let mut stereo = vec![0.0; 22_050 * 30 * 2];
        stereo.resize(22_050 * 60 * 2, 1.0);
        let values = measured(22_050, &stereo, 4096);
        assert_eq!(values.len(), 6000);
        assert_eq!(values.iter().position(|&v| v > 1), Some(3000));
        assert_eq!(values[3000], 255);
    }

    #[test]
    fn a_meter_whose_rate_changes_goes_on_inside_the_value() {
        let mut meter = Meter::new(22_050, 3.0);
        // the 101st value gets its first 110 frames at the old rate and 221 at the new one
        meter.push(&vec![0.0; (22_050 + 110) * 2]);
        meter.set_rate(44_100);
        meter.push(&vec![0.5; (44_100 + 220) * 2]);
        assert_eq!(meter.finished(), 200);
        meter.push(&[0.5; 2]);
        assert_eq!(meter.finished(), 201);
        let (from, values) = meter.take().expect("values");
        assert_eq!((from, values.len()), (3.0, 201));
        assert_eq!((values[99], values[101]), (1, 255));
        assert!((2..255).contains(&values[100]), "{}", values[100]);
        assert_eq!(meter.finished(), 0);

        // as in `new`, no rate may make it hang
        meter.set_rate(0);
        meter.push(&[0.1; 8]);
        assert!(meter.finished() <= 8);
    }

    #[test]
    fn a_meter_takes_any_slices_and_any_samples() {
        let clean = sine(44_100, 0.2, 0.3);
        let whole = measured(44_100, &clean, clean.len());
        assert_eq!(whole.len(), 20);
        for chunk in [1, 3, 881, 883] {
            assert_eq!(measured(44_100, &clean, chunk), whole, "in slices of {chunk}");
        }

        let mut silenced = clean.clone();
        let mut broken = clean;
        for (i, bad) in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY].into_iter().enumerate() {
            silenced[i * 1000 + 1] = 0.0;
            broken[i * 1000 + 1] = bad;
        }
        assert_eq!(measured(44_100, &broken, 512), measured(44_100, &silenced, 512));

        assert_eq!(measured(44_100, &vec![f32::MAX; 882], 882), [255]);
        // no rate of a real stream, but it must neither panic nor hang
        assert!(!measured(0, &[0.1; 8], 8).is_empty());
        assert!(measured(u32::MAX, &[0.1; 8], 8).is_empty());
    }

    #[test]
    fn pieces_join_and_gaps_stay_unknown() {
        let mut envelope = Envelope::default();
        assert_eq!(envelope.known_to(), 0.0);
        assert_eq!(envelope.level(0.0, 1.0), None);
        envelope.put(10.0, &[255; 200]);
        assert_eq!(envelope.known_to(), 0.0);
        envelope.put(0.0, &[128; 200]);
        assert_eq!(envelope.known_to(), 2.0);
        assert_eq!(envelope.level(4.0, 5.0), None);
        assert_eq!(envelope.level(1.0, 11.0), Some(0.75));
        assert_eq!(envelope.level(-5.0, 1.0), Some(0.5));
        assert_eq!(envelope.level(11.0, 1e9), Some(1.0));
        // narrower than one value
        assert_eq!(envelope.level(10.001, 10.002), Some(1.0));
        for (from, to) in [(11.0, 1.0), (12.0, 13.0), (-2.0, -1.0), (50.0, 60.0)] {
            assert_eq!(envelope.level(from, to), None, "{from} to {to}");
        }
        envelope.put(2.0, &[1; 800]);
        assert_eq!(envelope.known_to(), 12.0);
        assert!(!envelope.is_whole());
    }

    #[test]
    fn a_whole_envelope_is_not_overwritten() {
        let mut envelope = Envelope::whole(vec![128; 100]);
        assert!(envelope.is_whole());
        envelope.put(0.0, &[255; 200]);
        assert_eq!((envelope.known_to(), envelope.level(0.0, 2.0)), (1.0, Some(0.5)));

        let mut store = Store::default();
        store.put(7, 0.0, &[1; 50]);
        assert!(!store.has_whole(7));
        store.set_whole(7, Envelope::whole(vec![128; 100]));
        assert!(store.has_whole(7) && !store.has_whole(8));
        store.put(7, 0.0, &[255; 200]);
        let kept = store.get(7).expect("the song");
        assert_eq!((kept.known_to(), kept.level(0.0, 2.0)), (1.0, Some(0.5)));
    }

    #[test]
    fn the_store_forgets_the_song_used_longest_ago() {
        let mut store = Store::default();
        for song in 0..201 {
            store.put(song, 0.0, &[9; 10]);
        }
        assert!(store.get(0).is_none());
        assert!((1..201).all(|song| store.get(song).is_some()));

        // song 1 is the oldest now, until it is read again
        assert!(store.get(1).is_some());
        store.put(201, 0.0, &[9; 10]);
        assert!(store.get(1).is_some() && store.get(2).is_none());

        store.set_whole(500, Envelope::whole(vec![9; 9 * 1024 * 1024]));
        assert!(store.get(500).is_some());
        assert!((0..202).all(|song| store.get(song).is_none()));
        store.put(501, 0.0, &[9; 10]);
        assert!(store.get(500).is_none() && store.get(501).is_some());
    }

    #[test]
    fn no_values_change_nothing() {
        let mut envelope = Envelope::default();
        envelope.put(5.0, &[]);
        assert!(envelope.values.is_empty());

        let mut store = Store::default();
        store.put(1, 5.0, &[]);
        assert!(store.get(1).is_none());
        store.put(1, 0.0, &[9; 10]);
        store.put(1, 5.0, &[]);
        assert_eq!((store.songs[&1].0.values.len(), store.bytes), (10, 10));
    }

    #[test]
    fn a_refused_piece_is_no_use_of_the_song() {
        let mut store = Store::default();
        store.set_whole(0, Envelope::whole(vec![9; 10]));
        for song in 1..200 {
            store.put(song, 0.0, &[9; 10]);
        }
        store.put(0, 0.0, &[200; 10]);
        store.put(1, -1.0, &[200; 10]);
        store.put(2, 0.0, &[]);
        for (new, gone) in [(200, 0), (201, 1), (202, 2)] {
            store.put(new, 0.0, &[9; 10]);
            assert!(!store.songs.contains_key(&gone), "song {gone}");
        }

        // nothing is known of it, and that is known
        store.set_whole(300, Envelope::whole(Vec::new()));
        store.put(300, 0.0, &[9; 10]);
        assert!(store.has_whole(300));
    }

    #[test]
    fn the_store_counts_the_bytes_it_holds() {
        const MIB: usize = 1024 * 1024;
        let mut store = Store::default();
        for _ in 0..5 {
            store.set_whole(1, Envelope::whole(vec![9; 3 * MIB]));
        }
        store.set_whole(2, Envelope::whole(vec![9; 3 * MIB]));
        assert!(store.get(2).is_some() && store.get(1).is_some());

        // growing by pieces counts too; song 2 was read before song 1
        store.put(3, 0.0, &vec![9; MIB]);
        store.put(3, MIB as f64 / 100.0, &vec![9; 2 * MIB]);
        assert!(store.get(2).is_none());
        assert!(store.get(1).is_some() && store.get(3).is_some());
    }

    #[test]
    fn times_that_are_no_numbers_do_nothing() {
        let bad = [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, -1.0, 86_400.0, 1e300];
        let mut envelope = Envelope::default();
        envelope.put(0.0, &[9; 10]);
        let mut store = Store::default();
        for song in 0..200 {
            store.put(song, 0.0, &[9; 10]);
        }
        for from in bad {
            envelope.put(from, &[200; 10]);
            store.put(1000, from, &[200; 10]);
        }
        assert_eq!(envelope.values, [9; 10]);
        assert!(store.get(1000).is_none());
        assert!(store.get(0).is_some(), "nothing was added, so nothing had to go");
        assert_eq!(envelope.level(f64::NAN, 1.0), None);
        assert_eq!(envelope.level(0.0, f64::NAN), None);

        // the last second of a day still fits
        envelope.put(86_399.0, &[200; 100]);
        assert_eq!(envelope.level(86_399.0, 86_400.0), Some(share(200)));

        let mut meter = Meter::new(48_000, f64::NAN);
        meter.push(&sine(48_000, 0.1, 0.5));
        let (from, _) = meter.take().expect("values");
        assert!(from.is_nan());
    }
}
