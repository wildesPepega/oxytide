//! The loudness of songs over time, `PER_SECOND` values a second, for the waveform.

use std::collections::HashMap;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Result};

use crate::audio::{self, Halt};
use crate::manifest::Source;

pub const PER_SECOND: usize = 100;
/// The RMS that is drawn at full height.
pub const FULL: f32 = 0.5;
pub const SONGS: usize = 200;
pub const BYTES: usize = 8 * 1024 * 1024;

/// Seconds of the longest song that is loaded as a whole.
pub const LONGEST: f64 = 20.0 * 60.0;
/// The part of the time in which the loader works.
pub const WORK_SHARE: f32 = 0.25;

/// Values in 24 hours; nothing is kept beyond that.
const DAY: usize = 24 * 60 * 60 * PER_SECOND;
/// Values of a whole song: ten seconds more than `LONGEST`, because TIDAL gives whole seconds and streams
/// are padded.
const MOST: usize = (LONGEST as usize + 10) * PER_SECOND;
/// The loader works no longer than this without a rest, also where no audio comes out of it.
const SPELL: Duration = Duration::from_millis(50);
/// A computer that was suspended meanwhile looks like hours of work.
const LONGEST_REST: Duration = Duration::from_secs(5);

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

    /// `None` without any values, or with more than a day of them.
    pub fn whole(mut values: Vec<u8>) -> Option<Self> {
        values.shrink_to_fit();
        (1..=DAY).contains(&values.len()).then_some(Self { values, is_whole: true })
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

#[derive(Default)]
pub struct Collector {
    meter: Option<Meter>,
}

impl Collector {
    pub fn push(&mut self, rate: u32, stereo: &[f32]) {
        if !stereo.is_empty() && !self.is_over() {
            audio::measure(&mut self.meter, rate, 0.0, stereo);
        }
    }

    fn finished(&self) -> usize {
        self.meter.as_ref().map_or(0, Meter::finished)
    }

    /// Whether the song goes on where it should have ended long ago.
    fn is_over(&self) -> bool {
        self.finished() > MOST
    }

    /// `None` if fewer than 90 % of the promised seconds came, or far more than `LONGEST`.
    pub fn finish(self, promised: f64) -> Option<Envelope> {
        let seconds = self.finished() as f64 / PER_SECOND as f64;
        if self.is_over() || !(promised > 0.0 && seconds >= 0.9 * promised) {
            return None;
        }
        let (_, values) = self.meter?.take()?;
        Envelope::whole(values)
    }
}

#[cfg_attr(not(test), expect(dead_code, reason = "for the app, which decides when a song is loaded"))]
pub enum Loaded {
    Done { song: u64, envelope: Envelope },
    Failed { song: u64 },
}

/// Loads the loudness of one song at a time, on a thread of its own.
#[cfg_attr(not(test), expect(dead_code, reason = "for the app, which decides when a song is loaded"))]
#[derive(Default)]
pub struct Loader {
    run: Option<Run>,
}

struct Run {
    song: u64,
    halt: Halt,
    /// Of this thread alone, so nothing of a stopped one can get through.
    result: Receiver<Option<Envelope>>,
}

#[cfg_attr(not(test), expect(dead_code, reason = "for the app, which decides when a song is loaded"))]
impl Loader {
    /// Stops what it was loading. `seconds` is the length the song should have.
    pub fn load(&mut self, song: u64, source: Source, codec: Option<String>, seconds: f64) {
        self.stop();
        let halt = Halt::default();
        let halted = halt.clone();
        let (sender, result) = mpsc::channel();
        let spawned = std::thread::Builder::new().name("oxytide-envelope".into()).spawn(move || {
            let began = Instant::now();
            let loaded = whole_song(&source, codec.as_deref(), seconds, &halted);
            if halted.is_stopped() {
                return;
            }
            match &loaded {
                Ok(_) => log::debug!("waveform of {song} loaded in {:?}", began.elapsed()),
                Err(e) => log::warn!("no waveform of {song}: {}", crate::http::describe(e)),
            }
            if sender.send(loaded.ok()).is_ok() {
                crate::wake::wake();
            }
        });
        if let Err(e) = spawned {
            log::error!("no envelope thread: {e}");
        }
        self.run = Some(Run { song, halt, result });
    }

    /// Does not wait for the thread, which ends by itself.
    pub fn stop(&mut self) {
        if let Some(run) = self.run.take() {
            run.halt.stop();
        }
    }

    pub fn song(&self) -> Option<u64> {
        self.run.as_ref().map(|run| run.song)
    }

    /// What has become of the song, once.
    pub fn take(&mut self) -> Option<Loaded> {
        let run = self.run.as_ref()?;
        let song = run.song;
        let loaded = match run.result.try_recv() {
            Ok(Some(envelope)) => Loaded::Done { song, envelope },
            // without a result the thread never began, or it panicked
            Ok(None) | Err(TryRecvError::Disconnected) => Loaded::Failed { song },
            Err(TryRecvError::Empty) => return None,
        };
        self.run = None;
        Some(loaded)
    }
}

impl Drop for Loader {
    fn drop(&mut self) {
        self.stop();
    }
}

fn whole_song(source: &Source, codec: Option<&str>, seconds: f64, halt: &Halt) -> Result<Envelope> {
    if !(seconds > 0.0 && seconds <= LONGEST) {
        bail!("a song of {seconds} s is not loaded");
    }
    let mut collector = Collector::default();
    let mut worked = Duration::ZERO;
    let mut due = PER_SECOND;
    audio::read_all(source, codec, halt, &mut |piece| {
        let began = Instant::now();
        collector.push(piece.rate, piece.stereo);
        worked += piece.worked + began.elapsed();
        if collector.finished() >= due || worked >= SPELL {
            rest(rest_after(worked), halt);
            worked = Duration::ZERO;
            due = collector.finished() + PER_SECOND;
        }
        !collector.is_over()
    })?;
    let came = collector.finished() as f64 / PER_SECOND as f64;
    collector.finish(seconds).ok_or_else(|| anyhow!("{came} s came instead of {seconds} s"))
}

/// With this rest, `worked` was `WORK_SHARE` of the time.
fn rest_after(worked: Duration) -> Duration {
    worked.min(LONGEST_REST).mul_f32((1.0 - WORK_SHARE) / WORK_SHARE).min(LONGEST_REST)
}

fn rest(time: Duration, halt: &Halt) {
    let until = Instant::now() + time;
    while !halt.is_stopped() {
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            break;
        }
        std::thread::sleep(left.min(Duration::from_millis(50)));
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
    use std::sync::Arc;

    fn whole(values: Vec<u8>) -> Envelope {
        Envelope::whole(values).expect("values")
    }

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
        let mut envelope = whole(vec![128; 100]);
        assert!(envelope.is_whole());
        envelope.put(0.0, &[255; 200]);
        assert_eq!((envelope.known_to(), envelope.level(0.0, 2.0)), (1.0, Some(0.5)));

        let mut store = Store::default();
        store.put(7, 0.0, &[1; 50]);
        assert!(!store.has_whole(7));
        store.set_whole(7, whole(vec![128; 100]));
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

        store.set_whole(500, whole(vec![9; BYTES + 1]));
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
        store.set_whole(0, whole(vec![9; 10]));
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
    }

    #[test]
    fn a_whole_song_is_neither_empty_nor_endless() {
        assert!(Envelope::whole(Vec::new()).is_none());
        assert!(Envelope::whole(vec![9; DAY + 1]).is_none());
        assert!(Envelope::whole(vec![9; DAY]).is_some_and(|envelope| envelope.is_whole()));
    }

    /// `seconds` of a steady tone in packets of 1024 frames.
    fn collected(rate: u32, seconds: f64) -> Collector {
        let mut collector = Collector::default();
        for packet in vec![0.5; (f64::from(rate) * seconds) as usize * 2].chunks(2048) {
            collector.push(rate, packet);
        }
        collector
    }

    #[test]
    fn the_collector_goes_by_the_rate_of_the_packets() {
        let envelope = collected(22_050, 10.0).finish(10.0).expect("a whole song");
        assert_eq!(envelope.values, [255; 1000]);
        assert!(envelope.is_whole());

        // the same packets at the rate the container names are five seconds
        let mut collector = Collector::default();
        for packet in vec![0.5; 22_050 * 10 * 2].chunks(2048) {
            collector.push(44_100, packet);
        }
        assert_eq!(collector.finished(), 500);
        assert!(collector.finish(10.0).is_none());
    }

    #[test]
    fn the_collector_refuses_what_is_no_whole_song() {
        assert!(collected(8000, 9.0).finish(10.0).is_some());
        assert!(collected(8000, 8.98).finish(10.0).is_none());
        // TIDAL's length is not that of the stream
        assert!(collected(8000, 12.0).finish(10.0).is_some());
        for promised in [0.0, -1.0, f64::NAN, f64::INFINITY] {
            assert!(collected(8000, 1.0).finish(promised).is_none(), "{promised}");
        }

        let mut nothing = Collector::default();
        nothing.push(44_100, &[]);
        assert!(nothing.finish(0.001).is_none());

        // the longest one, with what an encoder adds, and one that does not end
        assert!(collected(100, LONGEST + 1.0).finish(LONGEST).is_some());
        let endless = collected(100, 3.0 * LONGEST);
        assert!(endless.is_over());
        assert!(endless.finished() < MOST + 2048);
        assert!(endless.finish(LONGEST).is_none());
    }

    #[test]
    fn packets_without_audio_do_not_disturb() {
        let mut collector = Collector::default();
        for packet in vec![0.5; 22_050 * 2].chunks(2048) {
            collector.push(22_050, packet);
            // a damaged packet comes with the rate of the container
            collector.push(48_000, &[]);
        }
        assert_eq!(collector.finished(), 100);
    }

    fn served(wav: Vec<u8>) -> Source {
        Source::File(audio::test_server(Arc::new(wav), true).0)
    }

    /// What `loader` ends with; as the app does, it is asked again and again.
    fn wait_for(loader: &mut Loader) -> Loaded {
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            if let Some(loaded) = loader.take() {
                assert_eq!(loader.song(), None);
                return loaded;
            }
            assert!(Instant::now() < deadline, "nothing came");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn load(source: Source, seconds: f64) -> Loaded {
        let mut loader = Loader::default();
        loader.load(7, source, None, seconds);
        assert_eq!(loader.song(), Some(7));
        wait_for(&mut loader)
    }

    fn done(loaded: Loaded) -> (u64, Vec<u8>) {
        let Loaded::Done { song, envelope } = loaded else { panic!("it failed") };
        assert!(envelope.is_whole());
        (song, envelope.values)
    }

    /// The loader's thread is gone, although nobody waited for it.
    fn assert_ends_soon(halt: &Halt) {
        let deadline = Instant::now() + Duration::from_secs(4);
        while halt.holders() > 1 {
            assert!(Instant::now() < deadline, "the thread is still there");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    const SOON: Duration = Duration::from_millis(500);

    #[test]
    fn a_whole_song_is_loaded() {
        // 440 Hz at 16000 on the left, frame numbers from 0 to 30000 on the right
        let (song, values) = done(load(served(audio::test_wav(44_100, 3.0)), 3.0));
        assert_eq!((song, values.len()), (7, 300));
        let left = 16_000.0 / 32_768.0 / 2_f32.sqrt();
        for (at, right) in [(0, 220.0), (30, 13_450.0), (60, 26_680.0)] {
            let right = right / 32_768.0;
            let expected = value(((left * left + right * right) / 2.0_f32).sqrt());
            assert!(values[at].abs_diff(expected) <= 2, "{at}: {} and {expected}", values[at]);
        }
    }

    #[test]
    fn it_matches_what_the_decoder_measures_while_playing() {
        for rate in [22_050, 44_100, 48_000] {
            let source = served(audio::test_wav(rate, 4.0));
            let heard: Vec<u8> = audio::test_pieces(source.clone(), 0.0, 48_000, true).into_iter().flat_map(|(_, values)| values).collect();
            let (_, loaded) = done(load(source, 4.0));
            assert_eq!((heard.len(), loaded.len()), (400, 400));
            assert!(heard.iter().zip(&loaded).all(|(a, b)| a.abs_diff(*b) <= 1), "at {rate} Hz");
        }
    }

    #[test]
    fn a_song_decoded_at_half_the_rate_keeps_its_length() {
        // 216 packets of 1024 frames at 22,050 Hz
        let (_, values) = done(load(served(audio::test_he_aac(216)), 10.0));
        assert_eq!(values, [1; 1003]);
    }

    #[test]
    fn a_saved_song_is_read_from_disk() {
        use crate::download::{crypto, Local};
        let dir = std::env::temp_dir().join(format!("oxytide-envelope-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let key = crypto::Key::derive(&[3; 32], 42);
        let path = dir.join("9.oxa");
        let wav = audio::test_wav(44_100, 3.0);
        let mut writer = crypto::Writer::open(&path, &key, 9).unwrap();
        writer.write(&wav).unwrap();
        writer.finish().unwrap();
        let streamed = done(load(served(wav), 3.0));
        let whole = Local { path, track_id: 9, key, segments: None };
        let segments = serde_json::json!({ "init_len": 44, "offsets": [44], "starts": [0.0] });
        let in_segments = Local { segments: serde_json::from_value(segments).unwrap(), ..whole.clone() };
        assert!(in_segments.segments.is_some());
        for local in [whole.clone(), in_segments] {
            assert_eq!(done(load(Source::Local(local), 3.0)), streamed);
        }

        std::fs::write(&whole.path, [0; 100]).unwrap();
        assert!(matches!(load(Source::Local(whole), 3.0), Loaded::Failed { song: 7 }));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_stream_that_breaks_off_is_a_failure() {
        let mut wav = audio::test_wav(44_100, 10.0);
        wav.truncate(44 + 5 * 44_100 * 4);
        assert!(matches!(load(served(wav.clone()), 10.0), Loaded::Failed { song: 7 }));
        // it is the promise that counts
        assert_eq!(done(load(served(wav), 5.0)).1.len(), 500);
    }

    #[test]
    fn a_file_that_is_no_audio_is_a_failure() {
        for junk in [Vec::new(), vec![0; 300_000], b"<html>not here</html>".repeat(100)] {
            assert!(matches!(load(served(junk), 3.0), Loaded::Failed { song: 7 }));
        }
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let nobody = format!("ftp://{}/t", listener.local_addr().unwrap());
        assert!(matches!(load(Source::File(nobody), 3.0), Loaded::Failed { song: 7 }));
    }

    #[test]
    fn nobody_is_asked_for_a_song_of_a_wrong_length() {
        let (url, requests) = audio::test_server(Arc::new(audio::test_wav(44_100, 1.0)), true);
        for seconds in [0.0, -1.0, f64::NAN, f64::INFINITY, LONGEST + 1.0] {
            assert!(matches!(load(Source::File(url.clone()), seconds), Loaded::Failed { song: 7 }));
        }
        assert_eq!(requests.load(std::sync::atomic::Ordering::Relaxed), 0);
    }

    #[test]
    fn a_thread_that_dies_is_a_failure() {
        let (sender, result) = mpsc::channel();
        let mut loader = Loader { run: Some(Run { song: 7, halt: Halt::default(), result }) };
        assert!(loader.take().is_none());
        drop(sender);
        assert!(matches!(loader.take(), Some(Loaded::Failed { song: 7 })));
        assert_eq!(loader.song(), None);
    }

    /// A server that never answers, and two that stop in the middle of a song, one of them inside a packet.
    fn silent_servers() -> [(String, Receiver<()>, Receiver<()>); 3] {
        let (wav, mp4) = (audio::test_wav(44_100, 10.0), audio::test_he_aac(216));
        let answers = [None, Some((wav.len(), wav[..500_000].to_vec())), Some((mp4.len(), mp4[..mp4.len() - 904].to_vec()))];
        answers.map(audio::test_silent_server)
    }

    #[test]
    fn a_stop_ends_it_soon() {
        for (url, asked, _gone) in silent_servers() {
            let mut loader = Loader::default();
            loader.load(7, Source::File(url), None, 10.0);
            asked.recv_timeout(Duration::from_secs(20)).unwrap();
            let halt = loader.run.as_ref().unwrap().halt.clone();
            let began = Instant::now();
            loader.stop();
            assert!(began.elapsed() < SOON, "{:?}", began.elapsed());
            assert_eq!(loader.song(), None);
            assert_ends_soon(&halt);
            assert!(loader.take().is_none());
        }
    }

    #[test]
    fn a_stopped_loader_closes_its_connection() {
        for is_dropped in [false, true] {
            for (url, asked, gone) in silent_servers() {
                let mut loader = Loader::default();
                loader.load(7, Source::File(url), None, 10.0);
                asked.recv_timeout(Duration::from_secs(20)).unwrap();
                assert!(gone.try_recv().is_err());
                if is_dropped {
                    drop(loader);
                } else {
                    loader.stop();
                }
                // left alone, the download would be patient for five seconds
                assert_eq!(gone.recv_timeout(Duration::from_secs(4)), Ok(()));
            }
        }
    }

    #[test]
    fn a_result_nobody_has_taken_goes_with_the_stop() {
        let mut loader = Loader::default();
        loader.load(7, served(audio::test_wav(44_100, 1.0)), None, 1.0);
        assert_ends_soon(&loader.run.as_ref().unwrap().halt);
        loader.stop();
        assert!(loader.take().is_none());

        loader.load(7, served(audio::test_wav(44_100, 1.0)), None, 1.0);
        assert_ends_soon(&loader.run.as_ref().unwrap().halt);
        loader.load(8, served(audio::test_wav(44_100, 2.0)), None, 2.0);
        assert_eq!(done(wait_for(&mut loader)).0, 8);
        assert!(loader.take().is_none());
    }

    #[test]
    fn a_new_song_replaces_the_one_loading() {
        for (url, asked, gone) in silent_servers() {
            let mut loader = Loader::default();
            loader.load(7, Source::File(url), None, 10.0);
            asked.recv_timeout(Duration::from_secs(20)).unwrap();
            let halt = loader.run.as_ref().unwrap().halt.clone();
            let began = Instant::now();
            loader.load(8, served(audio::test_wav(44_100, 2.0)), None, 2.0);
            assert!(began.elapsed() < SOON, "{:?}", began.elapsed());
            assert_eq!(loader.song(), Some(8));
            let (song, values) = done(wait_for(&mut loader));
            assert_eq!((song, values.len()), (8, 200));
            assert_eq!(gone.recv_timeout(Duration::from_secs(4)), Ok(()));
            assert_ends_soon(&halt);
            assert!(loader.take().is_none());
        }
    }

    #[test]
    fn a_stop_ends_the_rest() {
        let halt = Halt::default();
        let stopper = halt.clone();
        let (begins, begun) = mpsc::channel();
        let sleeper = std::thread::spawn(move || {
            begins.send(()).unwrap();
            let began = Instant::now();
            rest(Duration::from_secs(10), &halt);
            began.elapsed()
        });
        begun.recv().unwrap();
        stopper.stop();
        assert!(sleeper.join().unwrap() < Duration::from_secs(4));
    }

    #[test]
    fn a_rest_is_three_times_the_work() {
        assert_eq!(rest_after(Duration::ZERO), Duration::ZERO);
        assert_eq!(rest_after(Duration::from_millis(20)), Duration::from_millis(60));
        // a computer that slept in the middle has not worked for hours
        assert_eq!(rest_after(Duration::from_secs(36_000)), Duration::from_secs(5));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn it_rests_three_quarters_of_the_time() {
        /// The time this thread has spent on a processor.
        fn used() -> Duration {
            let stat = std::fs::read_to_string("/proc/thread-self/schedstat").unwrap();
            Duration::from_nanos(stat.split(' ').next().unwrap().parse().unwrap())
        }
        let source = served(audio::test_wav(44_100, 20.0));
        let (began, before) = (Instant::now(), used());
        assert!(whole_song(&source, None, 20.0, &Halt::default()).is_ok());
        let (used, wall) = (used() - before, began.elapsed());
        assert!(used > Duration::from_millis(20), "{used:?} are too little to tell");
        assert!(used.as_secs_f64() <= 0.4 * wall.as_secs_f64(), "{used:?} of {wall:?}");
    }

    #[test]
    fn the_store_counts_the_bytes_it_holds() {
        const MIB: usize = 1024 * 1024;
        let mut store = Store::default();
        for _ in 0..5 {
            store.set_whole(1, whole(vec![9; 3 * MIB]));
        }
        store.set_whole(2, whole(vec![9; 3 * MIB]));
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
