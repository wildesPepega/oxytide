//! The loudness of songs over time, `PER_SECOND` values a second, for the waveform.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Result};

use crate::audio::{self, Halt};
use crate::beat::Shape;
use crate::eq::LowPass;
use crate::manifest::Source;
use crate::model::StreamInfo;
use crate::net::PREPARED_FOR;
use crate::onsets;

pub const PER_SECOND: usize = 100;
/// The reference of a song is at least this RMS, so that silence and noise stay low.
pub const LEAST: f32 = 0.02;
/// The least reference of a song of which nothing is known yet: a quiet beginning says little about the rest.
/// It sinks to `LEAST` while `ENOUGH` values come in.
pub const USUAL: f32 = 0.25;
const ENOUGH: usize = 60 * PER_SECOND;
/// One in so many known values is louder than the reference. With 20 the loudest ten seconds of a song would
/// be a block, if they are in one place.
const LOUDER: usize = 100;
/// So many values share one sum of eight bytes. With 16 it takes twice the memory, with 64 a frame of the queue
/// level costs more.
const BLOCK: usize = 32;
/// Below so many Hz it is bass.
const BASS: f32 = 150.0;
pub const SONGS: usize = 200;
pub const BYTES: usize = 8 * 1024 * 1024;

/// Seconds of the longest song that is loaded as a whole.
pub const LONGEST: f64 = 20.0 * 60.0;
/// The part of the time in which the loader works.
pub const WORK_SHARE: f32 = 0.25;

/// Songs after the current one that are loaded before they play.
pub const AHEAD: usize = 1;
/// After so many stops because playback ran short, a song is left alone for the rest of the run.
pub const GIVE_WAY: u8 = 3;
/// When TIDAL has refused a request, nothing is asked for so long.
pub const REFUSED: Duration = Duration::from_secs(15 * 60);
/// A song must have been the current one for so long, or skipping through songs would cost a request each.
const SETTLED: Duration = Duration::from_secs(2);
/// When the connection was lost over a song, it is tried again after so long, and so many times.
const LOST: Duration = Duration::from_secs(60);
const LOST_AGAIN: u8 = 3;
/// More than an answer can take: a request, the renewal of the sign-in and the request again have 60 seconds each.
const UNANSWERED: Duration = Duration::from_secs(5 * 60);
/// Between two attempts to hand a request to a network thread that takes none.
const BUSY: Duration = Duration::from_secs(1);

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
    1 + (254.0 * rms.clamp(0.0, 1.0).sqrt()).round() as u8
}

/// The RMS of a stored value.
pub fn rms(value: u8) -> f32 {
    (f64::from(value.saturating_sub(1)) / 254.0).powi(2) as f32
}

/// 254⁴ times the sum of the squares of what `rms` gives.
fn power(values: &[u8]) -> u64 {
    let square = |value: u8| u32::from(value.saturating_sub(1)).pow(2);
    values.iter().map(|&value| u64::from(square(value) * square(value))).sum()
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

pub struct Envelope {
    values: Vec<u8>,
    /// The `power` of each `BLOCK` of values: a bar on the queue level covers hundreds of values, in every frame.
    powers: Vec<u64>,
    /// So many of the values come from a load of the whole song. It may lack the last ones.
    loaded: usize,
    /// How often each value occurs, so that the reference needs no pass over all of them.
    counts: Box<[u32; 256]>,
    reference: f32,
    /// What was known before the whole song came, until the drawn waveform has got from there to `values`.
    before: Option<Box<Self>>,
}

impl Default for Envelope {
    fn default() -> Self {
        Self { values: Vec::new(), powers: Vec::new(), loaded: 0, counts: Box::new([0; 256]), reference: USUAL, before: None }
    }
}

impl Envelope {
    /// Whether it took any of them. What was loaded stays as it is.
    pub fn put(&mut self, from: f64, values: &[u8]) -> bool {
        let at = (from * PER_SECOND as f64).round();
        let fits_a_day = at >= 0.0 && at + values.len() as f64 <= DAY as f64;
        if !fits_a_day {
            return false;
        }
        let at = at as usize;
        let Some(values) = values.get(self.loaded.saturating_sub(at)..).filter(|new| !new.is_empty()) else { return false };
        let at = at.max(self.loaded);
        let end = at + values.len();
        if end > self.values.len() {
            self.counts[0] += (end - self.values.len()) as u32;
            self.values.resize(end, 0);
        }
        for (known, &new) in self.values[at..end].iter_mut().zip(values) {
            self.counts[usize::from(*known)] -= 1;
            self.counts[usize::from(new)] += 1;
            *known = new;
        }
        self.add_up(at, end);
        self.weigh();
        true
    }

    /// After the values from `at` to `end` have changed.
    fn add_up(&mut self, at: usize, end: usize) {
        self.powers.resize(self.values.len().div_ceil(BLOCK), 0);
        let blocks = at / BLOCK..end.div_ceil(BLOCK);
        let values = self.values[blocks.start * BLOCK..].chunks(BLOCK);
        for (sum, block) in self.powers[blocks].iter_mut().zip(values) {
            *sum = power(block);
        }
    }

    fn weigh(&mut self) {
        let known = self.values.len() - self.counts[0] as usize;
        let mut louder = known / LOUDER;
        let is_reference = |value: &u8| {
            let left = louder.checked_sub(self.counts[usize::from(*value)] as usize);
            louder = left.unwrap_or(louder);
            left.is_none()
        };
        let found = (1..=u8::MAX).rev().find(is_reference).unwrap_or(0);
        let certainty = if self.is_whole() { 1.0 } else { (known as f32 / ENOUGH as f32).min(1.0) };
        self.reference = rms(found).max(USUAL * (LEAST / USUAL).powf(certainty));
    }

    /// The RMS that is drawn at full height.
    pub fn reference(&self) -> f32 {
        self.reference
    }

    /// Takes the place of `old` and keeps what that one knows beyond its own end.
    fn replace(&mut self, old: Self) {
        let end = self.values.len();
        for &value in old.values.iter().skip(end) {
            self.counts[usize::from(value)] += 1;
            self.values.push(value);
        }
        self.add_up(end, self.values.len());
        self.weigh();
        if !old.is_whole() {
            self.before = Some(Box::new(old));
        }
    }

    fn bytes(&self) -> usize {
        self.values.len() + size_of_val(self.powers.as_slice()) + self.before.as_ref().map_or(0, |before| before.bytes())
    }

    pub fn has_before(&self) -> bool {
        self.before.is_some()
    }

    /// `None` without any values, or with more than a day of them.
    pub fn whole(mut values: Vec<u8>) -> Option<Self> {
        values.shrink_to_fit();
        if !(1..=DAY).contains(&values.len()) {
            return None;
        }
        let mut envelope = Self { loaded: values.len(), values, ..Self::default() };
        for &value in &envelope.values {
            envelope.counts[usize::from(value)] += 1;
        }
        envelope.add_up(0, envelope.values.len());
        envelope.weigh();
        Some(envelope)
    }

    /// `PER_SECOND` of them a second, see [`value`].
    pub fn values(&self) -> &[u8] {
        &self.values
    }

    pub fn is_whole(&self) -> bool {
        self.loaded > 0
    }

    /// The RMS of the known values between two seconds, or `None` if none is known.
    pub fn level(&self, from: f64, to: f64) -> Option<f32> {
        if from.is_nan() || to <= from {
            return None;
        }
        // casts saturate: below zero and NaN become 0
        let first = (from * PER_SECOND as f64).floor() as usize;
        let end = ((to * PER_SECOND as f64).ceil() as usize).min(self.values.len());
        let values = self.values.get(first..end)?;
        // blocks small enough for `u32` counts, which the compiler turns into vector code
        let count = |block: &[u8]| block.iter().map(|&value| u32::from(value != 0)).sum::<u32>();
        let known: u64 = values.chunks(1 << 16).map(|block| u64::from(count(block))).sum();
        // the blocks that lie in it as a whole, and the values before and after them
        let (from, to) = (first.div_ceil(BLOCK), end / BLOCK);
        let sum = if from < to {
            let inside: u64 = self.powers[from..to].iter().sum();
            power(&self.values[first..from * BLOCK]) + inside + power(&self.values[to * BLOCK..end])
        } else {
            power(values)
        };
        (known > 0).then(|| ((sum as f64 / known as f64).sqrt() / 254_f64.powi(2)) as f32)
    }

    /// As [`Self::level`], before the whole song came.
    pub fn level_before(&self, from: f64, to: f64) -> Option<f32> {
        self.before.as_ref()?.level(from, to)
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

/// The loudness of what lies below `BASS` Hz.
#[derive(Default)]
pub struct BassCollector {
    meter: Option<Meter>,
    low: Option<(u32, LowPass)>,
    /// What the meter gets: both channels alike.
    stereo: Vec<f32>,
}

impl BassCollector {
    pub fn push(&mut self, rate: u32, stereo: &[f32]) {
        if stereo.is_empty() {
            return;
        }
        if self.low.as_ref().is_none_or(|(of, _)| *of != rate) {
            self.low = Some((rate, LowPass::new(BASS, Meter::usable(rate) as u32)));
        }
        let Some((_, low)) = &mut self.low else { return };
        self.stereo.clear();
        self.stereo.extend(stereo.as_chunks::<2>().0.iter().flat_map(|&[left, right]| {
            let sample = 0.5 * f64::from(left) + 0.5 * f64::from(right);
            [low.process(if sample.is_finite() { sample } else { 0.0 }) as f32; 2]
        }));
        audio::measure(&mut self.meter, rate, 0.0, &self.stereo);
    }

    /// `PER_SECOND` values a second, see [`value`].
    pub fn finish(self) -> Vec<u8> {
        self.meter.and_then(|mut meter| meter.take()).map(|(_, values)| values).unwrap_or_default()
    }
}

/// What is worked out besides the loudness.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Besides {
    #[default]
    Nothing,
    Onsets,
    /// And the onsets. With the tempo that the song is said to have, in beats a minute.
    Shape(Option<f32>),
}

pub enum Loaded {
    Done { song: u64, whole: Whole },
    /// `is_lost`: the connection broke off, which says nothing about the song.
    Failed { song: u64, is_lost: bool },
}

/// A song whose waveform has been loaded.
pub struct Arrived {
    pub song: u64,
    /// This was asked for. It can be missing all the same.
    pub besides: Besides,
    pub whole: Whole,
}

pub struct Whole {
    pub envelope: Envelope,
    pub onsets: Option<onsets::Curve>,
    pub shape: Option<Shape>,
    /// The loudness below 150 Hz, `PER_SECOND` values a second. Empty unless a shape was asked for.
    #[cfg(test)]
    pub bass: Vec<u8>,
}

/// Loads the loudness of one song at a time, on a thread of its own.
#[derive(Default)]
pub struct Loader {
    run: Option<Run>,
}

struct Run {
    song: u64,
    halt: Halt,
    /// A packet has come. Before that, a file whose index is at its end is read there, and the reader goes back.
    reads: Arc<AtomicBool>,
    /// Of this thread alone, so nothing of a stopped one can get through. Instead of an envelope: whether the
    /// connection was lost.
    result: Receiver<Result<Whole, bool>>,
}

impl Loader {
    /// Stops what it was loading. `seconds` is the length the song should have.
    pub fn load(&mut self, song: u64, source: Source, codec: Option<String>, seconds: f64, besides: Besides) {
        self.stop();
        let halt = Halt::default();
        let halted = halt.clone();
        let reads = Arc::new(AtomicBool::new(false));
        let has_read = reads.clone();
        let (sender, result) = mpsc::channel();
        let spawned = std::thread::Builder::new().name("oxytide-envelope".into()).spawn(move || {
            let began = Instant::now();
            let loaded = whole_song(&source, codec.as_deref(), seconds, besides, &halted, &has_read);
            if halted.is_stopped() {
                return;
            }
            match &loaded {
                Ok(_) => log::debug!("waveform of {song} loaded in {:?}", began.elapsed()),
                Err(e) => log::warn!("no waveform of {song}: {}", crate::http::describe(e)),
            }
            if sender.send(loaded.map_err(|_| halted.is_lost())).is_ok() {
                crate::wake::wake();
            }
        });
        if let Err(e) = spawned {
            log::error!("no envelope thread: {e}");
        }
        self.run = Some(Run { song, halt, reads, result });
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

    /// Whether what it loads has arrived completely, so that it needs the connection no more.
    pub fn has_arrived(&self) -> bool {
        self.run.as_ref().is_some_and(|run| run.reads.load(Ordering::Relaxed) && run.halt.has_end())
    }

    /// What has become of the song, once.
    pub fn take(&mut self) -> Option<Loaded> {
        let run = self.run.as_ref()?;
        let song = run.song;
        let loaded = match run.result.try_recv() {
            Ok(Ok(whole)) => Loaded::Done { song, whole },
            Ok(Err(is_lost)) => Loaded::Failed { song, is_lost },
            // the thread never began, or it panicked
            Err(TryRecvError::Disconnected) => Loaded::Failed { song, is_lost: false },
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

fn whole_song(source: &Source, codec: Option<&str>, seconds: f64, besides: Besides, halt: &Halt, reads: &AtomicBool) -> Result<Whole> {
    if !(seconds > 0.0 && seconds <= LONGEST) {
        bail!("a song of {seconds} s is not loaded");
    }
    let mut collector = Collector::default();
    let mut onsets = (besides != Besides::Nothing).then(onsets::Collector::new);
    let mut bass = matches!(besides, Besides::Shape(_)).then(BassCollector::default);
    let mut worked = Duration::ZERO;
    let mut due = PER_SECOND;
    audio::read_all(source, codec, seconds, halt, &mut |piece| {
        reads.store(true, Ordering::Relaxed);
        let began = Instant::now();
        collector.push(piece.rate, piece.stereo);
        if let Some(onsets) = &mut onsets {
            onsets.push(piece.rate, piece.stereo);
        }
        if let Some(bass) = &mut bass {
            bass.push(piece.rate, piece.stereo);
        }
        worked += piece.worked + began.elapsed();
        if collector.finished() >= due || worked >= SPELL {
            rest(rest_after(worked), halt);
            worked = Duration::ZERO;
            due = collector.finished() + PER_SECOND;
        }
        !collector.is_over()
    })?;
    let came = collector.finished() as f64 / PER_SECOND as f64;
    let envelope = collector.finish(seconds).ok_or_else(|| anyhow!("{came} s came instead of {seconds} s"))?;
    let onsets = onsets.and_then(onsets::Collector::finish);
    let bass = bass.map(BassCollector::finish).unwrap_or_default();
    let shape = match (besides, &onsets) {
        (Besides::Shape(tempo), Some(onsets)) if !halt.is_stopped() => Shape::of(&envelope, onsets, &bass, tempo),
        _ => None,
    };
    Ok(Whole {
        envelope,
        onsets,
        shape,
        #[cfg(test)]
        bass,
    })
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

/// What was asked for and loaded in this run, and what came of it. The app decides which song is next.
#[derive(Default)]
pub struct Waveforms {
    loader: Loader,
    /// What `loader` reads comes from disk.
    is_local: bool,
    /// What `loader` was asked for.
    besides: Besides,
    /// The one request that is under way, also when nobody wants its answer any more.
    asked: Option<Asked>,
    /// An answer of which the app has not yet said whether it still wants it.
    arrived: Option<(u64, StreamInfo)>,
    /// The last stream that was wanted, for a load that was stopped and starts again soon.
    address: Option<(u64, StreamInfo, Instant)>,
    past: HashMap<u64, Past>,
    refusals: u8,
    /// Nothing is asked before this.
    quiet_until: Option<Instant>,
    /// The current song, and since when it is.
    current: Option<(u64, Instant)>,
    /// How much time has passed here: in a test, as much as it says.
    #[cfg(test)]
    pub clock: Duration,
}

struct Asked {
    song: u64,
    at: Instant,
    /// The user has signed out since: of the answer, only a refusal counts.
    is_void: bool,
}

#[derive(Default)]
struct Past {
    has_failed: bool,
    /// Its request was: it is not asked for again, but can still come from disk.
    is_refused: bool,
    /// How often it was stopped because playback ran short.
    stops: u8,
    /// Its waveform came once more, for the sake of its onsets, or it has none.
    was_loaded_again: bool,
    /// How often the connection was lost over it.
    losses: u8,
    /// Not to be tried before this.
    again: Option<Instant>,
}

impl Waveforms {
    #[cfg(not(test))]
    fn now(&self) -> Instant {
        Instant::now()
    }

    #[cfg(test)]
    fn now(&self) -> Instant {
        static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
        *START.get_or_init(Instant::now) + self.clock
    }

    fn has_passed(&self, at: Option<Instant>) -> bool {
        at.is_none_or(|at| self.now() >= at)
    }

    /// `current`: unless it is only on its way.
    pub fn follow(&mut self, current: Option<u64>) {
        let now = self.now();
        if self.current.map(|(song, _)| song) != current {
            self.current = current.map(|song| (song, now));
        }
        self.asked.take_if(|asked| now.saturating_duration_since(asked.at) > UNANSWERED);
    }

    pub fn loads(&self) -> Option<u64> {
        self.loader.song()
    }

    #[cfg(test)]
    pub fn has_arrived(&self) -> bool {
        self.loader.has_arrived()
    }

    pub fn is_asked(&self) -> bool {
        self.asked.is_some()
    }

    /// Whether the current song has stayed for long enough to load anything.
    pub fn is_settled(&self) -> bool {
        self.current.is_some_and(|(_, since)| self.has_passed(Some(since + SETTLED)))
    }

    pub fn is_refused(&self, song: u64) -> bool {
        self.past.get(&song).is_some_and(|past| past.is_refused)
    }

    /// Whether this song may be tried (again) now.
    pub fn may_try(&self, song: u64) -> bool {
        self.past.get(&song).is_none_or(|past| !past.has_failed && past.stops < GIVE_WAY && self.has_passed(past.again))
    }

    /// Whether this song does not come any more, or not for a long time. TIDAL has no say in it if it `is_saved`.
    pub fn gives_up(&self, song: u64, is_saved: bool) -> bool {
        let is_quiet = self.refusals >= 2 || self.quiet_until.is_some_and(|until| until > self.now() + BUSY);
        let has_failed = self.past.get(&song).is_some_and(|past| past.has_failed || past.stops >= GIVE_WAY);
        has_failed || !is_saved && (is_quiet || self.is_refused(song))
    }

    pub fn was_loaded_again(&self, song: u64) -> bool {
        self.past.get(&song).is_some_and(|past| past.was_loaded_again)
    }

    pub fn note_loaded_again(&mut self, song: u64) {
        self.past.entry(song).or_default().was_loaded_again = true;
    }

    /// Every song may be loaded once more again.
    pub fn forget_loaded_again(&mut self) {
        self.past.values_mut().for_each(|past| past.was_loaded_again = false);
    }

    pub fn may_ask(&self) -> bool {
        self.refusals < 2 && self.has_passed(self.quiet_until)
    }

    pub fn note_asked(&mut self, song: u64) {
        self.asked = Some(Asked { song, at: self.now(), is_void: false });
    }

    /// The network took no request.
    pub fn ask_later(&mut self) {
        self.quiet_until = Some(self.now() + BUSY);
    }

    /// Another device plays: that is no fault of the song.
    pub fn not_allowed(&mut self, song: u64) {
        if self.take_asked(song).is_some() {
            self.ask_later();
        }
    }

    /// The request that this answers.
    fn take_asked(&mut self, song: u64) -> Option<Asked> {
        self.asked.take_if(|asked| asked.song == song)
    }

    pub fn answered(&mut self, song: u64, info: StreamInfo) {
        if self.take_asked(song).is_some_and(|asked| !asked.is_void) {
            self.arrived = Some((song, info));
        }
    }

    pub fn not_answered(&mut self, song: u64, is_refused: bool, is_lost: bool) {
        let Some(asked) = self.take_asked(song) else { return };
        if !is_refused {
            if !asked.is_void {
                self.fail(song, is_lost);
            }
            return;
        }
        if !asked.is_void {
            self.past.entry(song).or_default().is_refused = true;
        }
        self.refusals += 1;
        self.quiet_until = Some(self.now() + REFUSED);
        if self.refusals < 2 {
            log::warn!("TIDAL refused the stream for a waveform: none is asked for in the next {} minutes", REFUSED.as_secs() / 60);
        } else {
            log::warn!("TIDAL refused the stream for a waveform again: none is asked for until the next start");
        }
    }

    fn fail(&mut self, song: u64, is_lost: bool) {
        let again = self.now() + LOST;
        let past = self.past.entry(song).or_default();
        past.losses += u8::from(is_lost);
        past.has_failed |= !is_lost || past.losses > LOST_AGAIN;
        past.again = Some(again);
    }

    /// The answer that has come since the last call, if any.
    pub fn take_arrived(&mut self) -> Option<(u64, StreamInfo)> {
        self.arrived.take()
    }

    pub fn keep_address(&mut self, song: u64, info: StreamInfo) {
        self.address = Some((song, info, self.now()));
    }

    pub fn address(&self, song: u64) -> Option<StreamInfo> {
        let now = self.now();
        let known = self.address.as_ref().filter(|(of, _, since)| *of == song && now.saturating_duration_since(*since) < PREPARED_FOR);
        known.map(|(_, info, _)| info.clone())
    }

    pub fn load(&mut self, song: u64, info: StreamInfo, seconds: f64, besides: Besides) {
        self.is_local = matches!(info.source, Source::Local(_));
        self.besides = besides;
        self.loader.load(song, info.source, info.codec, seconds, besides);
    }

    /// What was loaded since the last call.
    pub fn take(&mut self, is_offline: bool) -> Option<Arrived> {
        match self.loader.take()? {
            Loaded::Done { song, whole } => {
                self.address = None;
                if !self.is_local {
                    self.refusals = 0;
                }
                Some(Arrived { song, besides: self.besides, whole })
            }
            Loaded::Failed { song, is_lost } => {
                self.address = None;
                self.fail(song, is_lost || is_offline && !self.is_local);
                None
            }
        }
    }

    pub fn stop(&mut self) {
        self.loader.stop();
    }

    pub fn stop_fetching(&mut self) {
        if !self.is_local && !self.loader.has_arrived() {
            self.stop();
        }
    }

    /// Playback needs the connection. If it `ran_short`, that counts against the song. A load that has its file
    /// takes nothing from it any more and goes on.
    pub fn give_way(&mut self, ran_short: bool) {
        if self.loader.has_arrived() {
            return;
        }
        let song = self.loads().or(self.asked.as_ref().filter(|asked| !asked.is_void).map(|asked| asked.song));
        self.stop();
        if let Some(song) = song.filter(|_| ran_short) {
            let past = self.past.entry(song).or_default();
            past.stops = past.stops.saturating_add(1);
        }
    }

    /// The user has signed out. A request that is under way stays the only one until it is answered, and what
    /// TIDAL refused is refused to the next user too.
    pub fn forget(&mut self) {
        let asked = self.asked.take().map(|asked| Asked { is_void: true, ..asked });
        *self = Self {
            asked,
            refusals: self.refusals,
            quiet_until: self.quiet_until,
            #[cfg(test)]
            clock: self.clock,
            ..Self::default()
        };
    }
}

/// Not `Lru`: that one keeps whatever the last two frames read, and has a single budget.
#[derive(Default)]
pub struct Store {
    /// By song id, each with the number of its last use.
    songs: HashMap<u64, (Envelope, u64)>,
    uses: u64,
    bytes: usize,
    /// The song that plays: nobody may read it for hours, and still it must not go.
    playing: Option<u64>,
}

impl Store {
    pub fn set_playing(&mut self, song: Option<u64>) {
        self.playing = song;
    }

    pub fn get(&mut self, song: u64) -> Option<&Envelope> {
        let (envelope, used) = self.songs.get_mut(&song)?;
        self.uses += 1;
        *used = self.uses;
        Some(envelope)
    }

    pub fn has_whole(&self, song: u64) -> bool {
        self.songs.get(&song).is_some_and(|(envelope, _)| envelope.is_whole())
    }

    pub fn put(&mut self, song: u64, from: f64, values: &[u8]) {
        let (envelope, used) = self.songs.entry(song).or_default();
        let before = envelope.bytes();
        if !envelope.put(from, values) {
            // uses count from 1, so this song was not here before
            if *used == 0 {
                self.songs.remove(&song);
            }
            return;
        }
        self.bytes += envelope.bytes() - before;
        self.uses += 1;
        *used = self.uses;
        self.trim(song);
    }

    /// Keeps what is known beyond the end of `envelope`.
    pub fn set_whole(&mut self, song: u64, mut envelope: Envelope) {
        if let Some((old, _)) = self.songs.remove(&song) {
            self.bytes -= old.bytes();
            envelope.replace(old);
        }
        self.uses += 1;
        self.bytes += envelope.bytes();
        self.songs.insert(song, (envelope, self.uses));
        self.trim(song);
    }

    /// Nothing needs [`Envelope::level_before`] of this song any more.
    pub fn forget_before(&mut self, song: u64) {
        if let Some((envelope, _)) = self.songs.get_mut(&song) {
            self.bytes -= envelope.before.take().map_or(0, |before| before.bytes());
        }
    }

    fn trim(&mut self, written: u64) {
        while self.songs.len() > SONGS || self.bytes > BYTES {
            let others = self.songs.iter().filter(|(&song, _)| song != written && Some(song) != self.playing);
            let Some(oldest) = others.min_by_key(|(_, (_, used))| *used).map(|(&song, _)| song) else { break };
            if let Some((envelope, _)) = self.songs.remove(&oldest) {
                self.bytes -= envelope.bytes();
            }
        }
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::sync::Arc;

    fn whole(values: Vec<u8>) -> Envelope {
        Envelope::whole(values).expect("values")
    }

    /// The bytes of so many values and their sums.
    fn cost(values: usize) -> usize {
        values + 8 * values.div_ceil(32)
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
        assert_eq!(value(0.25), 128);
        assert_eq!(value(1.0), 255);
        assert_eq!(value(2.0), 255);
        assert_eq!(value(f32::NAN), 1);
        assert_eq!([0, 1, 128, 255].map(rms), [0.0, 0.0, 0.25, 1.0]);
    }

    #[test]
    fn a_value_keeps_every_loudness() {
        let steps = [0.0, 0.0001, 0.0003, 0.001, 0.003, 0.01, 0.03, 0.1, 0.3, 0.45, 0.5, 0.55, 0.6, 0.7, 0.8, 0.9, 1.0];
        assert!(steps.windows(2).all(|pair| value(pair[0]) < value(pair[1])), "{:?}", steps.map(value));
        assert!(steps.iter().all(|&step| (rms(value(step)) - step).abs() < 0.004));
    }

    /// This many seconds between two loudnesses, up and down, ten seconds each way.
    fn swinging(seconds: usize, low: f32, high: f32) -> Vec<u8> {
        let share = |n: usize| 1.0 - ((n % 2000) as f32 / 1000.0 - 1.0).abs();
        (0..seconds * PER_SECOND).map(|n| value(low + (high - low) * share(n))).collect()
    }

    /// How high a song is drawn in this second.
    fn drawn(envelope: &Envelope, at: f64) -> f32 {
        envelope.level(at, at + 0.05).expect("a known second") / envelope.reference()
    }

    #[test]
    fn a_song_is_drawn_by_its_own_loudness() {
        for (low, high) in [(0.45, 0.8), (0.1, 0.35), (0.02, 0.08)] {
            let envelope = whole(swinging(200, low, high));
            let (quiet, loud) = (drawn(&envelope, 0.0), drawn(&envelope, 9.95));
            assert!((0.97..1.1).contains(&loud), "{low} to {high}: {loud}");
            assert!((quiet - low / high).abs() < 0.05, "{low} to {high}: {quiet}");
        }
        // 0, 6 and 20 dB below the reference
        let mut values = vec![value(0.6); 1000];
        values.extend([value(0.3); 100]);
        values.extend([value(0.06); 100]);
        let envelope = whole(values);
        for (at, wanted) in [(1.0, 1.0), (10.5, 0.5), (11.5, 0.1)] {
            assert!((drawn(&envelope, at) - wanted).abs() < 0.01, "{wanted}: {}", drawn(&envelope, at));
        }
    }

    #[test]
    fn silence_and_noise_stay_low() {
        for level in [0.0, 0.000_316] {
            let envelope = whole(vec![value(level); 20_000]);
            assert_eq!(envelope.reference(), LEAST);
            assert!(drawn(&envelope, 50.0) < 0.03, "{}", drawn(&envelope, 50.0));
        }
    }

    #[test]
    fn a_bang_does_not_flatten_a_song() {
        let calm = swinging(200, 0.05, 0.2);
        let mut banged = calm.clone();
        banged[5000..5100].fill(255);
        let (calm, banged) = (whole(calm), whole(banged));
        assert!((banged.reference() / calm.reference() - 1.0).abs() < 0.03, "{} {}", banged.reference(), calm.reference());
    }

    #[test]
    fn the_loudest_passage_keeps_its_shape() {
        let mut values = vec![value(0.2); 20_000];
        for (n, loud) in values[8000..9000].iter_mut().enumerate() {
            *loud = value(0.4 + 0.4 * n as f32 / 1000.0);
        }
        let envelope = whole(values);
        let (soft, middle, loud) = (drawn(&envelope, 80.0), drawn(&envelope, 84.0), drawn(&envelope, 87.5));
        assert!(soft < 0.6 && middle < 0.8 && loud <= 1.02, "{soft} {middle} {loud}");
    }

    #[test]
    fn the_reference_of_pieces_is_that_of_the_whole() {
        let values = swinging(200, 0.05, 0.6);
        let wanted = whole(values.clone()).reference();
        let mut envelope = Envelope::default();
        // some were wrong at first, and some come twice
        envelope.put(3.0, &[255; 5000]);
        for from in (0..values.len()).step_by(70).chain([500, 7000]) {
            let piece = &values[from..(from + 100).min(values.len())];
            assert!(envelope.put(from as f64 / PER_SECOND as f64, piece));
        }
        assert_eq!(envelope.values, values);
        assert_eq!(envelope.reference(), wanted);

        let mut store = Store::default();
        store.put(7, 0.0, &values);
        store.set_whole(7, whole(values[..19_000].to_vec()));
        assert_eq!(store.get(7).expect("the song").reference(), wanted);
    }

    #[test]
    fn a_quiet_beginning_does_not_fill_the_height() {
        let mut envelope = Envelope::default();
        let mut last = USUAL;
        for second in 0..60 {
            envelope.put(f64::from(second), &[value(0.02); PER_SECOND]);
            assert!(envelope.reference() < last && envelope.reference() >= LEAST, "{second}: {}", envelope.reference());
            last = envelope.reference();
            if second < 10 {
                assert!(drawn(&envelope, 0.0) < 0.16, "{second}: {}", drawn(&envelope, 0.0));
            }
        }
        assert!((drawn(&envelope, 0.0) - 1.0).abs() < 0.02);

        let mut envelope = Envelope::default();
        envelope.put(0.0, &[value(0.7); PER_SECOND]);
        assert!((drawn(&envelope, 0.0) - 1.0).abs() < 1e-3, "a loud one is what it is at once");
    }

    #[test]
    fn what_was_known_before_is_kept_until_nobody_needs_it() {
        let mut store = Store::default();
        store.put(7, 0.0, &[128; 50]);
        store.set_whole(7, whole(vec![255; 100]));
        let envelope = store.get(7).expect("the song");
        assert!(envelope.has_before());
        assert_eq!([envelope.level(0.0, 0.5), envelope.level_before(0.0, 0.5), envelope.level_before(0.5, 1.0)], [Some(1.0), Some(0.25), None]);
        assert_eq!(store.bytes, cost(100) + cost(50));
        store.forget_before(7);
        assert!(!store.get(7).expect("the song").has_before());
        store.forget_before(7);
        store.forget_before(8);
        assert_eq!(store.bytes, cost(100));

        store.put(9, 0.0, &[128; 50]);
        store.set_whole(9, whole(vec![255; 100]));
        store.set_whole(500, whole(vec![9; BYTES]));
        assert_eq!((store.songs.len(), store.bytes), (1, cost(BYTES)), "it counts no longer when the song is gone");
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
        meter.push(&vec![1.0; (44_100 + 220) * 2]);
        assert_eq!(meter.finished(), 200);
        meter.push(&[1.0; 2]);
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
        assert_eq!(envelope.level(0.0, 1.0), None);
        envelope.put(10.0, &[255; 200]);
        assert_eq!(envelope.level(0.0, 10.0), None);
        envelope.put(0.0, &[128; 200]);
        assert_eq!(envelope.level(2.0, 10.0), None);
        assert_eq!(envelope.level(4.0, 5.0), None);
        assert_eq!(envelope.level(1.0, 11.0), Some((0.5 * (1.0 + 0.0625_f32)).sqrt()));
        assert_eq!(envelope.level(-5.0, 1.0), Some(0.25));
        assert_eq!(envelope.level(11.0, 1e9), Some(1.0));
        // narrower than one value
        assert_eq!(envelope.level(10.001, 10.002), Some(1.0));
        for (from, to) in [(11.0, 1.0), (12.0, 13.0), (-2.0, -1.0), (50.0, 60.0)] {
            assert_eq!(envelope.level(from, to), None, "{from} to {to}");
        }
        envelope.put(2.0, &[1; 800]);
        assert!(!envelope.values.contains(&0) && envelope.values.len() == 1200);
        assert!(!envelope.is_whole());
    }

    #[test]
    fn hits_with_silence_between_them_keep_their_height() {
        // a hit of 40 ms every second
        let hits = whole((0..20_000).map(|n| value(if n % 100 < 4 { 0.6 } else { 0.0 })).collect());
        let steady = whole(vec![value(0.6); 20_000]);
        for (from, to) in [(0.0, 1.0), (10.0, 15.0), (20.5, 23.5), (0.0, 200.0)] {
            let share = hits.level(from, to).expect("a level") / steady.level(from, to).expect("a level");
            assert!((share - 0.2).abs() < 1e-3, "{from} to {to}: {share}");
        }
    }

    #[test]
    fn a_stretch_of_equal_values_has_their_rms() {
        for value in 1..=255 {
            let envelope = whole(vec![value; 1000]);
            for (from, to) in [(0.0, 0.01), (0.05, 0.4), (0.3, 7.77), (0.0, 10.0)] {
                assert_eq!(envelope.level(from, to), Some(rms(value)), "{value}, {from} to {to}");
            }
        }
    }

    #[test]
    fn unknown_values_count_for_nothing() {
        let mut envelope = Envelope::default();
        for at in (0..1000).step_by(7) {
            envelope.put(f64::from(at) / PER_SECOND as f64, &[128]);
        }
        assert_eq!(envelope.level(0.0, 9.0), Some(0.25));
        assert_eq!(envelope.level(0.015, 0.065), None);
        envelope.put(0.01, &[1]);
        assert!(envelope.level(0.0, 0.065).is_some_and(|level| (level - 0.25 / 2_f32.sqrt()).abs() < 1e-6));
    }

    #[test]
    fn a_day_at_full_loudness_has_a_level() {
        let envelope = whole(vec![255; DAY]);
        assert_eq!(envelope.level(0.0, 86_400.0), Some(1.0));
        assert_eq!(envelope.level(0.005, 86_399.995), Some(1.0));
    }

    /// The level value by value.
    fn slow_level(values: &[u8], first: usize, end: usize) -> Option<f32> {
        let known: Vec<f64> = values[first..end].iter().filter(|value| **value != 0).map(|value| f64::from(rms(*value))).collect();
        (!known.is_empty()).then(|| (known.iter().map(|rms| rms * rms).sum::<f64>() / known.len() as f64).sqrt() as f32)
    }

    #[test]
    fn a_level_is_the_rms_of_exactly_its_stretch() {
        let check = |envelope: &Envelope| {
            let count = envelope.values.len();
            for first in (0..count).step_by(5) {
                for end in (first + 1..=count).step_by(11) {
                    // the middle of the first and the last value, so that rounding picks no neighbour
                    let (from, to) = ((first as f64 + 0.5) / PER_SECOND as f64, (end as f64 - 0.4) / PER_SECOND as f64);
                    match (envelope.level(from, to), slow_level(&envelope.values, first, end)) {
                        (Some(is), Some(wanted)) => assert!((is - wanted).abs() < 1e-5, "{first} to {end}: {is}, not {wanted}"),
                        (is, wanted) => assert_eq!(is, wanted, "{first} to {end}"),
                    }
                }
            }
        };
        let values: Vec<u8> = (0..400_u32).map(|n| (n * 97 % 256) as u8).collect();
        let mut envelope = Envelope::default();
        // with a gap, over its end, and over what is there
        for (from, range) in [(0.0, 0..50), (1.3, 50..121), (1.9, 0..90), (0.33, 200..210), (2.8, 300..301)] {
            envelope.put(from, &values[range]);
            check(&envelope);
        }
        let mut loaded = whole(values[100..247].to_vec());
        check(&loaded);
        loaded.replace(envelope);
        assert_eq!(loaded.values.len(), 281);
        check(&loaded);
        let before = [&values[..33], &values[200..210], &values[43..50]].concat();
        let (is, wanted) = (loaded.level_before(0.0, 1.0).expect("a level"), slow_level(&before, 0, 50).expect("a level"));
        assert!((is - wanted).abs() < 1e-5, "{is}, not {wanted}");
    }

    #[test]
    fn a_whole_envelope_is_not_overwritten() {
        let mut envelope = whole(vec![128; 100]);
        assert!(envelope.is_whole());
        for (from, len) in [(0.0, 100), (0.0, 50), (0.5, 50), (0.99, 1)] {
            assert!(!envelope.put(from, &vec![255; len]), "{len} from {from} s on");
            assert_eq!(envelope.values, [128; 100]);
        }

        let mut store = Store::default();
        store.put(7, 0.0, &[1; 50]);
        assert!(!store.has_whole(7));
        store.set_whole(7, whole(vec![128; 100]));
        assert!(store.has_whole(7) && !store.has_whole(8));
        store.put(7, 0.0, &[255; 100]);
        assert_eq!(store.get(7).expect("the song").values, [128; 100]);
        store.forget_before(7);
        assert_eq!(store.bytes, cost(100));
    }

    #[test]
    fn what_a_whole_envelope_lacks_at_its_end_is_added() {
        let mut envelope = whole(vec![128; 100]);
        assert!(envelope.put(0.5, &[255; 60]));
        assert!(envelope.is_whole());
        assert_eq!(envelope.values, [[128; 100].as_slice(), &[255; 10]].concat());
        assert!(envelope.put(1.1, &[9; 5]));
        assert_eq!(envelope.values, [[128; 100].as_slice(), &[255; 10], &[9; 5]].concat());
        // after a seek
        assert!(envelope.put(1.2, &[7; 5]));
        assert_eq!(envelope.values[115..120], [0; 5]);
        assert_eq!((envelope.values.len(), &envelope.values[120..]), (125, [7; 5].as_slice()));
        // what was live before may come again, as it does without a whole envelope
        assert!(envelope.put(1.15, &[6; 20]));
        assert_eq!(&envelope.values[115..], [6; 20]);
        assert_eq!(envelope.values[..100], [128; 100]);
        assert!(!envelope.put(DAY as f64 / PER_SECOND as f64, &[9; 1]));

        let mut store = Store::default();
        store.set_whole(7, whole(vec![128; 100]));
        store.put(7, 0.5, &[255; 60]);
        assert!(store.has_whole(7));
        assert_eq!((store.get(7).expect("the song").values.len(), store.bytes), (110, cost(110)));

        // the end was heard before the load was done
        let mut store = Store::default();
        store.put(7, 0.0, &[255; 110]);
        store.set_whole(7, whole(vec![128; 100]));
        assert!(store.has_whole(7));
        assert_eq!(store.get(7).expect("the song").values, [[128; 100].as_slice(), &[255; 10]].concat());
        store.forget_before(7);
        assert_eq!(store.bytes, cost(110));
        store.put(7, 0.9, &[9; 15]);
        assert_eq!(store.get(7).expect("the song").values, [[128; 100].as_slice(), &[9; 5], &[255; 5]].concat());
    }

    #[test]
    fn the_song_that_plays_is_never_forgotten() {
        let mut store = Store::default();
        store.put(0, 0.0, &[9; 10]);
        store.set_playing(Some(0));
        for song in 1..500 {
            store.put(song, 0.0, &[9; 10]);
        }
        assert_eq!(store.songs.len(), SONGS);
        store.set_whole(500, whole(vec![9; BYTES]));
        assert!(store.songs.len() == 2 && store.songs.contains_key(&0));

        store.set_playing(None);
        store.put(501, 0.0, &[9; 10]);
        assert!(!store.songs.contains_key(&0));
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
        assert_eq!((store.songs[&1].0.values.len(), store.bytes), (10, cost(10)));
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
        assert_eq!(envelope.values, [value(0.5); 1000]);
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
        load_asking(source, seconds, Besides::Nothing)
    }

    fn load_asking(source: Source, seconds: f64, besides: Besides) -> Loaded {
        let mut loader = Loader::default();
        loader.load(7, source, None, seconds, besides);
        assert_eq!(loader.song(), Some(7));
        wait_for(&mut loader)
    }

    fn done(loaded: Loaded) -> (u64, Vec<u8>) {
        let Loaded::Done { song, whole: Whole { envelope, .. } } = loaded else { panic!("it failed") };
        assert!(envelope.is_whole());
        (song, envelope.values)
    }

    /// The curve of what `read_all` hands on.
    fn onsets_of(source: &Source) -> onsets::Curve {
        let mut collector = onsets::Collector::new();
        audio::read_all(source, None, 0.0, &Halt::default(), &mut |piece| {
            collector.push(piece.rate, piece.stereo);
            true
        })
        .expect("a song");
        collector.finish().expect("a curve")
    }

    #[test]
    fn a_song_comes_with_its_onsets_when_they_are_asked_for() {
        for rate in [22_050, 44_100] {
            let source = served(audio::test_wav(rate, 3.0));
            let Loaded::Done { whole, .. } = load_asking(source.clone(), 3.0, Besides::Onsets) else { panic!("it failed") };
            assert!(whole.shape.is_none() && whole.bass.is_empty(), "at {rate} Hz");
            let onsets = whole.onsets.expect("a curve");
            // one value per 10 ms, and half a frame beyond the end
            assert_eq!(onsets.values().len(), 302, "at {rate} Hz");
            assert!(onsets.values() == onsets_of(&source).values(), "at {rate} Hz");
            assert!(matches!(load(source, 3.0), Loaded::Done { whole: Whole { onsets: None, .. }, .. }), "at {rate} Hz");
        }
    }

    /// Clicks 0.8 s apart: 75 beats a minute, or 150 if that is what the song is said to have.
    pub fn clicks(seconds: f64) -> Vec<u8> {
        let mut wav = audio::test_wav(8000, seconds);
        for (frame, samples) in wav[44..].as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let since = (frame % 6400) as f32 / 8000.0;
            let level = (0.6 * (-since / 0.05).exp() + 0.02) * (since * 6000.0).sin();
            let [low, high] = ((level * 32_767.0) as i16).to_le_bytes();
            *samples = [low, high, low, high];
        }
        wav
    }

    #[test]
    fn the_shape_is_made_with_the_tempo_that_the_song_is_said_to_have() {
        let source = served(clicks(40.0));
        for tempo in [None, Some(75.0), Some(150.0)] {
            let Loaded::Done { whole, .. } = load_asking(source.clone(), 40.0, Besides::Shape(tempo)) else { panic!("it failed") };
            assert_eq!(whole.bass.len(), whole.envelope.values.len());
            let onsets = whole.onsets.expect("a curve");
            let shape = Shape::of(&whole.envelope, &onsets, &whole.bass, tempo);
            assert!(shape.is_some_and(|shape| shape.grid.is_some()), "{tempo:?}: {shape:?}");
            assert_eq!(whole.shape, shape, "{tempo:?}");
        }
        let [slow, fast] = [75.0, 150.0].map(|tempo| {
            let Loaded::Done { whole, .. } = load_asking(source.clone(), 40.0, Besides::Shape(Some(tempo))) else { panic!("it failed") };
            whole.shape.and_then(|shape| shape.grid).expect("a grid").beat
        });
        assert!((slow / fast - 2.0).abs() < 0.01, "{slow} and {fast}");
    }

    #[test]
    fn the_bass_is_what_lies_below_150_hz() {
        let level = |rate: u32, hz: f64| {
            let tone = (0..rate).flat_map(|i| [0.5 * (std::f64::consts::TAU * hz * f64::from(i) / f64::from(rate)).sin() as f32; 2]);
            let mut bass = BassCollector::default();
            tone.collect::<Vec<_>>().chunks(1000).for_each(|packet| bass.push(rate, packet));
            let bass = Envelope::whole(bass.finish()).expect("values");
            assert_eq!(bass.values.len(), 100);
            20.0 * (bass.level(0.2, 1.0).expect("a level") / (0.5 / 2_f32.sqrt())).log10()
        };
        for rate in [22_050, 44_100, 96_000] {
            for (hz, wanted) in [(50.0, -0.05), (150.0, -3.0), (600.0, -24.1), (2400.0, -48.2)] {
                let is = level(rate, hz);
                assert!((is - wanted).abs() < 1.0, "{hz} Hz at {rate}: {is} dB and not {wanted}");
            }
        }
        let mut bass = BassCollector::default();
        bass.push(44_100, &[f32::NAN, 0.5, f32::INFINITY, 0.5]);
        bass.push(0, &[0.5; 8]);
        bass.push(44_100, &[f32::NAN, 0.5, f32::INFINITY, 0.5]);
        bass.push(44_100, &[0.5; 2 * 44_100]);
        assert_eq!(bass.finish().last(), Some(&value(0.5)));
    }

    #[test]
    fn a_song_that_is_given_up_fails_also_when_its_onsets_are_asked_for() {
        let loaded = load_asking(served(audio::test_wav(44_100, 3.0)), 10.0, Besides::Shape(None));
        assert!(matches!(loaded, Loaded::Failed { song: 7, is_lost: false }));
    }

    #[test]
    fn the_app_gets_the_onsets_it_asks_for() {
        for besides in [Besides::Nothing, Besides::Onsets, Besides::Shape(Some(120.0))] {
            let mut waveforms = Waveforms::default();
            waveforms.load(5, StreamInfo { source: served(audio::test_wav(8000, 1.0)), ..StreamInfo::default() }, 1.0, besides);
            let deadline = Instant::now() + Duration::from_secs(60);
            let arrived = loop {
                if let Some(arrived) = waveforms.take(false) {
                    break arrived;
                }
                assert!(Instant::now() < deadline && waveforms.loads().is_some());
                std::thread::sleep(Duration::from_millis(2));
            };
            assert_eq!((arrived.song, arrived.besides, arrived.whole.onsets.is_some()), (5, besides, besides != Besides::Nothing));
        }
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

    /// The second at which the burst begins.
    fn place_of_burst(name: &str, values: &[u8]) -> f64 {
        let place = values.iter().position(|&v| v > value(0.1));
        place.unwrap_or_else(|| panic!("{name}: no burst in {} values up to {:?}", values.len(), values.iter().max())) as f64 / PER_SECOND as f64
    }

    /// Files with a burst: their name, the file, and the second the burst belongs to.
    fn bursts() -> Vec<(&'static str, Source, f64)> {
        let place = |lead: u32, rate: f64| f64::from(101 * 1024 - lead) / rate;
        let in_fragments = |is_he, edit| {
            let [init, media @ ..] = audio::test_burst_in_fragments(is_he, edit).map(|part| audio::test_server(Arc::new(part), true).0);
            let starts = vec![0.0, if is_he { 4.6 } else { 2.3 }];
            Source::Segments { init, media: media.into(), starts }
        };
        vec![
            ("AAC-LC", served(audio::test_burst(false, Some(5000))), place(5000, 44_100.0)),
            ("AAC-LC without an edit list", served(audio::test_burst(false, None)), place(2048, 44_100.0)),
            ("AAC-LC in fragments", in_fragments(false, Some(5000)), place(5000, 44_100.0)),
            ("AAC-LC in fragments without an edit list", in_fragments(false, None), place(2048, 44_100.0)),
            // the edit list counts at 44,100 Hz, and with the 481 frames by which a whole decoder is late
            ("HE-AAC", served(audio::test_burst(true, Some(2 * (5000 + 481)))), place(5000, 22_050.0)),
            ("HE-AAC without an edit list", served(audio::test_burst(true, None)), place(2048, 22_050.0)),
            ("HE-AAC in fragments", in_fragments(true, Some(2 * (5000 + 481))), place(5000, 22_050.0)),
            ("AAC-LC that begins at once", served(audio::test_burst(false, Some(0))), place(0, 44_100.0)),
            ("FLAC", served(audio::test_flac(50, |frame| if (98_424..98_824).contains(&frame) { 16_000 } else { 0 })), 98_424.0 / 44_100.0),
        ]
    }

    #[test]
    fn a_loaded_waveform_begins_with_the_song_and_not_with_what_the_encoder_put_before_it() {
        for (name, source, expected) in bursts() {
            let (_, values) = done(load(source, 4.0));
            let place = place_of_burst(name, &values);
            assert!((place - expected).abs() <= 0.01, "{name}: at {place} and not at {expected}");
        }
    }

    #[test]
    fn a_file_that_names_two_seconds_of_a_song_gives_a_whole_waveform() {
        let file = audio::test_padded(false, 5000, 204_800 - 88_200, false);
        let (_, values) = done(load(served(file), 5.0));
        assert_eq!(values.len(), ((204_800 - 5000) as f64 / 44_100.0 * PER_SECOND as f64) as usize);
    }

    #[test]
    fn what_is_heard_lies_where_the_loaded_waveform_has_it() {
        for (name, source, expected) in bursts() {
            for start_at in [0.0, 1.0] {
                let mut heard = Envelope::default();
                for (from, values) in audio::test_pieces(source.clone(), start_at, 44_100, true) {
                    assert!(heard.put(from, &values), "{name} from {start_at}: a piece at {from}");
                }
                let place = place_of_burst(name, &heard.values);
                assert!((place - expected).abs() <= 0.01, "{name} from {start_at}: at {place} and not at {expected}");
            }
        }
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
        assert!(matches!(load(Source::Local(whole), 3.0), Loaded::Failed { song: 7, is_lost: false }));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_stream_that_breaks_off_is_a_failure() {
        let mut wav = audio::test_wav(44_100, 10.0);
        wav.truncate(44 + 5 * 44_100 * 4);
        assert!(matches!(load(served(wav.clone()), 10.0), Loaded::Failed { song: 7, is_lost: false }));
        // it is the promise that counts
        assert_eq!(done(load(served(wav), 5.0)).1.len(), 500);
    }

    #[test]
    fn a_file_that_is_no_audio_is_a_failure() {
        for junk in [Vec::new(), vec![0; 300_000], b"<html>not here</html>".repeat(100)] {
            assert!(matches!(load(served(junk), 3.0), Loaded::Failed { song: 7, is_lost: false }));
        }
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let nobody = format!("ftp://{}/t", listener.local_addr().unwrap());
        assert!(matches!(load(Source::File(nobody), 3.0), Loaded::Failed { song: 7, is_lost: false }));
    }

    #[test]
    fn nobody_is_asked_for_a_song_of_a_wrong_length() {
        let (url, requests) = audio::test_server(Arc::new(audio::test_wav(44_100, 1.0)), true);
        for seconds in [0.0, -1.0, f64::NAN, f64::INFINITY, LONGEST + 1.0] {
            assert!(matches!(load(Source::File(url.clone()), seconds), Loaded::Failed { song: 7, is_lost: false }));
        }
        assert_eq!(requests.load(std::sync::atomic::Ordering::Relaxed), 0);
    }

    #[test]
    fn a_connection_that_is_lost_is_not_the_fault_of_the_song() {
        let nobody = audio::TEST_NOBODY.to_string();
        assert!(matches!(load(Source::File(nobody.clone()), 3.0), Loaded::Failed { song: 7, is_lost: true }));
        assert!(matches!(load(Source::Segments { init: nobody.clone(), media: vec![nobody], starts: vec![0.0] }, 3.0), Loaded::Failed { song: 7, is_lost: true }));
        // in the middle of the song
        let wav = audio::test_wav(44_100, 10.0);
        let url = audio::test_broken_server(wav.len(), wav[..500_000].to_vec());
        assert!(matches!(load(Source::File(url), 10.0), Loaded::Failed { song: 7, is_lost: true }));
        // the server answers that there is none
        let (refuses, _) = crate::tidal::test_server::serve(|_| (404, String::new()));
        assert!(matches!(load(Source::File(refuses), 3.0), Loaded::Failed { song: 7, is_lost: false }));
    }

    #[test]
    fn a_thread_that_dies_is_a_failure() {
        let (sender, result) = mpsc::channel();
        let mut loader = Loader { run: Some(Run { song: 7, halt: Halt::default(), reads: Arc::default(), result }) };
        assert!(loader.take().is_none());
        drop(sender);
        assert!(matches!(loader.take(), Some(Loaded::Failed { song: 7, is_lost: false })));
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
            loader.load(7, Source::File(url), None, 10.0, Besides::Nothing);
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
                loader.load(7, Source::File(url), None, 10.0, Besides::Nothing);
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
    fn only_a_load_that_costs_traffic_stops_with_data_saver() {
        for (is_local, goes_on) in [(true, Some(5)), (false, None)] {
            let mut waveforms = Waveforms::default();
            let source = Source::File(audio::test_silent_server(None).0);
            waveforms.load(5, StreamInfo { source, ..StreamInfo::default() }, 1.0, Besides::Nothing);
            waveforms.is_local = is_local;
            waveforms.stop_fetching();
            assert_eq!(waveforms.loads(), goes_on, "from disk: {is_local}");
        }
    }

    #[test]
    fn a_waveform_from_tidal_makes_up_for_refusals() {
        let refuse = |waveforms: &mut Waveforms, song| {
            waveforms.note_asked(song);
            waveforms.not_answered(song, true, false);
        };
        let load = |waveforms: &mut Waveforms, is_local| {
            waveforms.load(5, StreamInfo { source: served(audio::test_wav(8000, 1.0)), ..StreamInfo::default() }, 1.0, Besides::Nothing);
            waveforms.is_local = is_local;
            let deadline = Instant::now() + Duration::from_secs(60);
            while waveforms.take(false).is_none() {
                assert!(Instant::now() < deadline && waveforms.loads().is_some());
                std::thread::sleep(Duration::from_millis(2));
            }
        };
        for (is_local, may_ask) in [(false, true), (true, false)] {
            let mut waveforms = Waveforms::default();
            refuse(&mut waveforms, 1);
            load(&mut waveforms, is_local);
            assert!(!waveforms.may_ask(), "the quarter of an hour is not over");
            waveforms.clock += REFUSED;
            assert!(waveforms.may_ask());
            refuse(&mut waveforms, 2);
            waveforms.clock += REFUSED;
            assert_eq!(waveforms.may_ask(), may_ask, "from disk: {is_local}");
        }

        let mut waveforms = Waveforms::default();
        waveforms.note_asked(1);
        waveforms.forget();
        waveforms.not_answered(1, true, false);
        assert!(!waveforms.may_ask() && !waveforms.is_refused(1), "the next user may ask for it");
    }

    #[test]
    fn a_stop_ends_the_second_try() {
        let file = audio::test_mp4(3000, 1000, true, true);
        // the packets have begun, and their index does not come
        let (url, asked, gone) = audio::test_silent_server(Some((file.len(), file[..200_000].to_vec())));
        let mut loader = Loader::default();
        loader.load(7, Source::File(url), None, 139.0, Besides::Nothing);
        asked.recv_timeout(Duration::from_secs(20)).unwrap();
        asked.recv_timeout(Duration::from_secs(20)).expect("a second try");
        assert_eq!(gone.recv_timeout(Duration::from_secs(4)), Ok(()), "the first one is over");
        let halt = loader.run.as_ref().unwrap().halt.clone();
        loader.stop();
        assert_eq!(gone.recv_timeout(Duration::from_secs(4)), Ok(()));
        assert_ends_soon(&halt);
    }

    #[test]
    fn what_still_downloads_has_not_arrived() {
        let file = audio::test_wav(30, 300.0);
        let (url, ..) = audio::test_silent_server(Some((file.len(), file[..file.len() / 2].to_vec())));
        let mut loader = Loader::default();
        loader.load(7, Source::File(url), None, 30.0, Besides::Nothing);
        let deadline = Instant::now() + Duration::from_secs(10);
        while !loader.run.as_ref().unwrap().reads.load(Ordering::Relaxed) {
            assert!(Instant::now() < deadline, "no packet came");
            std::thread::yield_now();
        }
        assert!(!loader.has_arrived());
    }

    #[test]
    fn what_has_arrived_is_not_fetched_again() {
        // its index is at its end, so the first try reads all of it for nothing
        let (url, requests) = audio::test_server(Arc::new(audio::test_mp4(3000, 3200, true, true)), true);
        let requests = move || requests.load(std::sync::atomic::Ordering::Relaxed);
        let mut loader = Loader::default();
        loader.load(7, Source::File(url), None, 139.0, Besides::Nothing);
        let deadline = Instant::now() + Duration::from_secs(60);
        let mut when_arrived = None;
        while loader.take().is_none() {
            assert!(Instant::now() < deadline, "nothing came");
            if loader.has_arrived() {
                when_arrived.get_or_insert_with(&requests);
            }
            std::thread::yield_now();
        }
        assert_eq!(when_arrived, Some(requests()));
    }

    #[test]
    fn a_waveform_costs_one_request() {
        // more than twice `stream::AHEAD`: in a smaller file it depends on what has arrived whether a jump needs a request
        let load_mp4 = |is_index_last| {
            let (url, requests) = audio::test_server(Arc::new(audio::test_mp4(3000, 3200, true, is_index_last)), true);
            let (_, values) = done(load(Source::File(url), 139.0));
            assert_eq!(values.len(), 13_931);
            requests.load(std::sync::atomic::Ordering::Relaxed)
        };
        assert_eq!(load_mp4(false), 1);
        // the first try, the second one, its jump to the index and the one back to the packets
        assert_eq!(load_mp4(true), 4);
    }

    #[test]
    fn a_result_nobody_has_taken_goes_with_the_stop() {
        let mut loader = Loader::default();
        loader.load(7, served(audio::test_wav(44_100, 1.0)), None, 1.0, Besides::Nothing);
        assert_ends_soon(&loader.run.as_ref().unwrap().halt);
        loader.stop();
        assert!(loader.take().is_none());

        loader.load(7, served(audio::test_wav(44_100, 1.0)), None, 1.0, Besides::Nothing);
        assert_ends_soon(&loader.run.as_ref().unwrap().halt);
        loader.load(8, served(audio::test_wav(44_100, 2.0)), None, 2.0, Besides::Nothing);
        assert_eq!(done(wait_for(&mut loader)).0, 8);
        assert!(loader.take().is_none());
    }

    #[test]
    fn a_new_song_replaces_the_one_loading() {
        for (url, asked, gone) in silent_servers() {
            let mut loader = Loader::default();
            loader.load(7, Source::File(url), None, 10.0, Besides::Nothing);
            asked.recv_timeout(Duration::from_secs(20)).unwrap();
            let halt = loader.run.as_ref().unwrap().halt.clone();
            let began = Instant::now();
            loader.load(8, served(audio::test_wav(44_100, 2.0)), None, 2.0, Besides::Nothing);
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
        for besides in [Besides::Nothing, Besides::Onsets, Besides::Shape(None)] {
            let (began, before) = (Instant::now(), used());
            while used() - before < Duration::from_millis(50) {
                assert!(whole_song(&source, None, 20.0, besides, &Halt::default(), &AtomicBool::default()).is_ok());
            }
            let (used, wall) = (used() - before, began.elapsed());
            assert!(used.as_secs_f64() <= 0.4 * wall.as_secs_f64(), "{used:?} of {wall:?} with {besides:?}");
        }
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
        assert_eq!(envelope.level(86_399.0, 86_400.0), Some(rms(200)));

        let mut meter = Meter::new(48_000, f64::NAN);
        meter.push(&sine(48_000, 0.1, 0.5));
        let (from, _) = meter.take().expect("values");
        assert!(from.is_nan());
    }
}
