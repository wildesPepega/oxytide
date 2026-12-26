//! The sound card side: one cpal output stream whose callback mixes the decks.
//!
//! The callback runs on the system's real-time audio thread. It must never allocate, free, lock
//! (other than `try_lock`) or touch files: commands come in and events go out through wait-free
//! ring buffers, and a deck it is done with is handed back to the engine to be dropped there.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Instant;

use anyhow::{anyhow, Context, Result};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};

use crate::eq::{EqChain, EqShared};
use crate::transition::equal_power;

/// The moment output times are counted from (see [`OutClock`]); set before any stream starts.
static EPOCH: OnceLock<Instant> = OnceLock::new();

pub fn epoch() -> Instant {
    *EPOCH.get_or_init(Instant::now)
}

/// When the output plays what: written by the callback once per buffer, read by the engine to
/// start a song on an exact frame and to date the position it reports.
///
/// A sequence lock spans the whole callback, so that a deck's position read in between (see
/// [`OutClock::read_with`]) and the clock always belong to the same buffer: otherwise a position
/// read mid-callback would be dated a buffer off.
///
/// Measured on 2026-12-22 (`PipeWire` through ALSA's default device, 44.1 kHz, 1024-sample
/// buffers): cpal reports the playback instant 27–39 ms after the callback, which fits the buffer
/// plus the sound server's quantum. Where a host reports nothing (0), a buffer's length stands in.
#[derive(Default)]
pub struct OutClock {
    /// Odd while the callback writes (a sequence lock: readers retry, nobody waits).
    gen: AtomicU64,
    frames: AtomicU64,
    at_ns: AtomicU64,
    latency_ns: AtomicU64,
    buffer: AtomicU64,
}

/// One reading of an [`OutClock`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ClockSnap {
    /// Output frames before this buffer: the index of its first frame.
    pub frames: u64,
    /// When the callback ran, in ns after [`epoch`]; 0 before the first one.
    pub at_ns: u64,
    /// From the callback to the moment its first frame is heard (0: not reported).
    pub latency_ns: u64,
    /// Frames in the buffer.
    pub buffer: u64,
}

impl OutClock {
    /// A callback begins: what it changes is not to be read until it ends.
    fn begin(&self) {
        self.gen.fetch_add(1, Ordering::AcqRel);
    }

    /// A callback ends: `s` is its buffer.
    fn end(&self, s: ClockSnap) {
        self.frames.store(s.frames, Ordering::Relaxed);
        self.at_ns.store(s.at_ns, Ordering::Relaxed);
        self.latency_ns.store(s.latency_ns, Ordering::Relaxed);
        self.buffer.store(s.buffer, Ordering::Relaxed);
        self.gen.fetch_add(1, Ordering::Release);
    }

    pub fn read(&self) -> ClockSnap {
        self.read_with(|| ()).1
    }

    /// Reads with `f` what the callback changes (a deck's position) and the clock of the same
    /// buffer. Never waits for long: a callback takes a few hundred microseconds, and one that
    /// never ended (its thread died) is given up on after a moment.
    pub fn read_with<T>(&self, f: impl Fn() -> T) -> (T, ClockSnap) {
        const GIVE_UP: std::time::Duration = std::time::Duration::from_millis(50);
        let began = Instant::now();
        loop {
            let before = self.gen.load(Ordering::Acquire);
            let late = began.elapsed() > GIVE_UP;
            if !before.is_multiple_of(2) && !late {
                std::thread::yield_now();
                continue;
            }
            let value = f();
            let s = ClockSnap {
                frames: self.frames.load(Ordering::Relaxed),
                at_ns: self.at_ns.load(Ordering::Relaxed),
                latency_ns: self.latency_ns.load(Ordering::Relaxed),
                buffer: self.buffer.load(Ordering::Relaxed),
            };
            std::sync::atomic::fence(Ordering::Acquire);
            if self.gen.load(Ordering::Relaxed) == before || late {
                return (value, s);
            }
        }
    }
}

/// One deck as the mixer sees it.
pub struct Slot {
    pub id: u64,
    pub ring: rtrb::Consumer<f32>,
    /// Frames taken from the ring (= heard), for the deck's position.
    pub played: Arc<AtomicU64>,
    /// The decoder has put every frame into the ring.
    pub finished: Arc<crate::audio::decode::Status>,
    /// Loudness normalisation factor of the track (1 = as mastered).
    pub level: f32,
    fade: Fade,
}

impl Slot {
    pub fn new(id: u64, ring: rtrb::Consumer<f32>, played: Arc<AtomicU64>, finished: Arc<crate::audio::decode::Status>, level: f32) -> Self {
        Self { id, ring, played, finished, level, fade: Fade::None }
    }

    fn gain(&mut self) -> f32 {
        match &mut self.fade {
            Fade::None => 1.0,
            Fade::In { at, len } | Fade::Out { at, len } => {
                let p = *at as f32 / (*len).max(1) as f32;
                *at = (*at + 1).min(*len);
                let (out, inn) = equal_power(p);
                if matches!(self.fade, Fade::In { .. }) { inn } else { out }
            }
        }
    }

    fn faded_out(&self) -> bool {
        matches!(self.fade, Fade::Out { at, len } if at >= len)
    }

    /// Everything decoded has been heard.
    fn drained(&self) -> bool {
        self.ring.is_empty() && self.finished.finished()
    }
}

#[derive(Clone, Copy)]
enum Fade {
    None,
    In { at: u32, len: u32 },
    Out { at: u32, len: u32 },
}

pub enum MixCmd {
    /// Play this deck now, instead of the current one (a queued deck stays).
    Start(Slot),
    /// The deck that follows the current one, without a gap, when that ends.
    Queue(Slot),
    /// Forget the queued deck.
    Unqueue,
    /// Once the current deck has played `at` frames, fade into the queued one over `frames`.
    Crossfade { at: u64, frames: u32 },
    /// Stay paused until output frame `at` (see [`OutClock`]), then play: a start on an exact
    /// frame. A `Pause` takes it back.
    ResumeAt(u64),
    /// Stop all decks.
    Clear,
    Pause(bool),
    /// Change a deck's normalisation factor.
    Level { id: u64, level: f32 },
}

pub enum MixEv {
    /// The queued deck took over (at the end of the current one, or by a crossfade).
    Switched { id: u64, fade: bool },
    /// The current deck has ended and nothing followed.
    Ended { id: u64 },
    /// A deck the mixer no longer needs, to be dropped outside the callback.
    Done(Slot),
}

/// Fade-out and fade-in on pause and play, so neither clicks.
const PAUSE_RAMP: f32 = 1.0 / 480.0;

struct Mixer {
    cmds: rtrb::Consumer<MixCmd>,
    events: rtrb::Producer<MixEv>,
    current: Option<Slot>,
    queued: Option<Slot>,
    fading: Option<Slot>,
    /// Decks to hand back once there is room in the event ring.
    spare: [Option<Slot>; 4],
    crossfade: Option<(u64, u32)>,
    paused: bool,
    pause_gain: f32,
    volume: Arc<AtomicU32>,
    /// Until the stream is routed to the chosen device, nothing is played.
    gate: Arc<AtomicBool>,
    eq: EqChain,
    /// Frames of the current deck taken in this callback (published at its end).
    taken: u64,
    /// Output frames so far.
    index: u64,
    resume_at: Option<u64>,
    clock: Arc<OutClock>,
}

impl Mixer {
    fn new(cmds: rtrb::Consumer<MixCmd>, events: rtrb::Producer<MixEv>, volume: Arc<AtomicU32>, gate: Arc<AtomicBool>, eq: EqChain, clock: Arc<OutClock>) -> Self {
        Self {
            cmds,
            events,
            current: None,
            queued: None,
            fading: None,
            spare: [None, None, None, None],
            crossfade: None,
            paused: false,
            pause_gain: 0.0,
            volume,
            gate,
            eq,
            taken: 0,
            index: 0,
            resume_at: None,
            clock,
        }
    }

    /// A callback begins, `at_ns` after the epoch: its buffer of `buffer` frames is heard
    /// `latency_ns` later.
    fn begin(&mut self, at_ns: u64, latency_ns: u64, buffer: u64) -> ClockSnap {
        self.clock.begin();
        let snap = ClockSnap { frames: self.index, at_ns, latency_ns, buffer };
        let rate = self.eq.sample_rate() as u32;
        self.eq.begin(self.index, at_ns.saturating_add(super::latency_ns(snap, rate)) as f64 / 1e9);
        snap
    }

    /// The callback that began with `snap` is done.
    fn end(&self, snap: ClockSnap) {
        self.clock.end(snap);
    }

    fn retire(&mut self, slot: Slot) {
        if let Err(rtrb::PushError::Full(MixEv::Done(slot))) = self.events.push(MixEv::Done(slot)) {
            if let Some(free) = self.spare.iter_mut().find(|s| s.is_none()) {
                *free = Some(slot);
            } else {
                // nowhere to put it: keeping it is better than freeing memory here
                std::mem::forget(slot);
            }
        }
    }

    fn emit(&mut self, ev: MixEv) {
        let _ = self.events.push(ev);
    }

    fn publish(&mut self) {
        if let Some(cur) = &self.current {
            cur.played.fetch_add(self.taken, Ordering::Relaxed);
        }
        self.taken = 0;
    }

    fn commands(&mut self) {
        for i in 0..self.spare.len() {
            if let Some(slot) = self.spare[i].take() {
                self.retire(slot);
            }
        }
        while let Ok(cmd) = self.cmds.pop() {
            match cmd {
                MixCmd::Start(slot) => {
                    self.publish();
                    self.crossfade = None;
                    // a deck put in during a pause is not heard (nor moved on) by the pause's ramp:
                    // a planned start begins it exactly where it was put
                    if self.paused {
                        self.pause_gain = 0.0;
                    }
                    if let Some(old) = self.current.replace(slot) {
                        self.retire(old);
                    }
                    if let Some(old) = self.fading.take() {
                        self.retire(old);
                    }
                }
                MixCmd::Queue(slot) => {
                    if let Some(old) = self.queued.replace(slot) {
                        self.retire(old);
                    }
                }
                MixCmd::Unqueue => {
                    self.crossfade = None;
                    if let Some(old) = self.queued.take() {
                        self.retire(old);
                    }
                }
                MixCmd::Crossfade { at, frames } => self.crossfade = Some((at, frames)),
                MixCmd::Clear => {
                    self.publish();
                    self.crossfade = None;
                    for slot in [self.current.take(), self.queued.take(), self.fading.take()].into_iter().flatten() {
                        self.retire(slot);
                    }
                }
                MixCmd::Pause(p) => {
                    self.paused = p;
                    self.resume_at = None;
                }
                MixCmd::ResumeAt(at) => {
                    self.paused = true;
                    self.resume_at = Some(at);
                }
                MixCmd::Level { id, level } => {
                    for slot in [&mut self.current, &mut self.queued, &mut self.fading].into_iter().flatten() {
                        if slot.id == id {
                            slot.level = level;
                        }
                    }
                }
            }
        }
    }

    /// The queued deck takes over.
    fn switch(&mut self, fade_frames: u32) {
        self.publish();
        let Some(mut next) = self.queued.take() else { return };
        let fade = fade_frames > 0;
        if fade {
            next.fade = Fade::In { at: 0, len: fade_frames };
        }
        let id = next.id;
        if let Some(mut old) = self.current.replace(next) {
            if fade {
                old.fade = Fade::Out { at: 0, len: fade_frames };
                if let Some(older) = self.fading.replace(old) {
                    self.retire(older);
                }
            } else {
                self.retire(old);
            }
        }
        self.emit(MixEv::Switched { id, fade });
    }

    /// One output frame.
    #[allow(clippy::float_cmp, reason = "the ramp is clamped to its target, so it reaches it exactly")]
    fn frame(&mut self) -> [f32; 2] {
        let i = self.index;
        self.index += 1;
        if self.resume_at.is_some_and(|at| i >= at) {
            self.resume_at = None;
            self.paused = false;
        }
        let mut mix = [0.0f32; 2];
        let target = if self.paused || !self.gate.load(Ordering::Relaxed) { 0.0 } else { 1.0 };
        if self.pause_gain != target {
            self.pause_gain = if self.pause_gain < target { (self.pause_gain + PAUSE_RAMP).min(target) } else { (self.pause_gain - PAUSE_RAMP).max(target) };
        }
        if self.pause_gain == 0.0 && target == 0.0 {
            // paused: nothing is taken from the decks
            return mix;
        }
        // a planned crossfade begins on its exact frame
        if let (Some((at, frames)), Some(cur)) = (self.crossfade, &self.current) {
            if cur.played.load(Ordering::Relaxed) + self.taken >= at && self.queued.is_some() {
                self.crossfade = None;
                self.switch(frames);
            }
        }
        // the current deck ran out: the queued one follows without a gap
        if self.current.as_ref().is_some_and(Slot::drained) {
            if self.queued.is_some() {
                self.crossfade = None;
                self.switch(0);
            } else if let Some(cur) = self.current.take() {
                self.publish_slot(&cur);
                self.emit(MixEv::Ended { id: cur.id });
                self.retire(cur);
            }
        }
        if let Some(cur) = &mut self.current {
            if cur.ring.slots() >= 2 {
                let g = cur.gain() * cur.level;
                mix[0] += cur.ring.pop().unwrap_or(0.0) * g;
                mix[1] += cur.ring.pop().unwrap_or(0.0) * g;
                self.taken += 1;
            }
        }
        if let Some(old) = &mut self.fading {
            if !old.faded_out() {
                // also without anything to play: a deck whose stream broke off never says that it is finished
                let g = old.gain() * old.level;
                if old.ring.slots() >= 2 {
                    mix[0] += old.ring.pop().unwrap_or(0.0) * g;
                    mix[1] += old.ring.pop().unwrap_or(0.0) * g;
                    old.played.fetch_add(1, Ordering::Relaxed);
                }
            }
            if old.faded_out() || old.drained() {
                if let Some(old) = self.fading.take() {
                    self.retire(old);
                }
            }
        }
        let volume = f32::from_bits(self.volume.load(Ordering::Relaxed)) * self.pause_gain;
        mix[0] *= volume;
        mix[1] *= volume;
        self.eq.process(&mut mix, i);
        mix
    }

    fn publish_slot(&mut self, slot: &Slot) {
        slot.played.fetch_add(self.taken, Ordering::Relaxed);
        self.taken = 0;
    }
}

/// The open output: dropping it closes the stream.
pub struct Output {
    /// `None` only in tests, see [`Listener`].
    _stream: Option<cpal::Stream>,
    pub rate: u32,
    /// How the device takes its samples.
    pub format: cpal::SampleFormat,
    pub cmds: rtrb::Producer<MixCmd>,
    pub events: rtrb::Consumer<MixEv>,
    pub volume: Arc<AtomicU32>,
    #[cfg_attr(not(target_os = "linux"), allow(dead_code, reason = "only moving streams between sinks closes it"))]
    pub gate: Arc<AtomicBool>,
    /// The device disappeared or its callback stopped making progress.
    pub broken: Arc<AtomicBool>,
    pub clock: Arc<OutClock>,
}

impl Output {
    /// Open `device` at `rate` if it takes that rate, else at its own default.
    pub fn open(device: &cpal::Device, rate: Option<u32>, volume: f32, eq: &Arc<EqShared>) -> Result<Self> {
        let default = device.default_output_config().context("asking the device for its format")?;
        let supported = rate.and_then(|r| at_rate(device, &default, r)).unwrap_or(default);
        let config = supported.config();
        // CPAL's ALSA backend doubles the period for its buffer. The default 512-frame
        // period can leave no headroom at a PipeWire quantum of 1024, stalling playback.
        #[cfg(target_os = "linux")]
        if let cpal::SupportedBufferSize::Range { min, max } = *supported.buffer_size() {
            let period = period_for(config.sample_rate);
            if (min..=max).contains(&period) {
                let buffered = cpal::StreamConfig { buffer_size: cpal::BufferSize::Fixed(period), ..config };
                match Self::open_stream(device, &buffered, supported.sample_format(), volume, eq) {
                    Ok(out) => return Ok(out),
                    Err(e) => log::warn!("could not open buffered audio output, trying device defaults: {e:#}"),
                }
            }
        }
        Self::open_stream(device, &config, supported.sample_format(), volume, eq)
    }

    fn open_stream(device: &cpal::Device, config: &cpal::StreamConfig, format: cpal::SampleFormat, volume: f32, eq: &Arc<EqShared>) -> Result<Self> {
        let rate = config.sample_rate;
        let (cmd_tx, cmd_rx) = rtrb::RingBuffer::new(64);
        let (ev_tx, ev_rx) = rtrb::RingBuffer::new(64);
        let volume = Arc::new(AtomicU32::new(volume.to_bits()));
        let gate = Arc::new(AtomicBool::new(true));
        let broken = Arc::new(AtomicBool::new(false));
        let clock = Arc::new(OutClock::default());
        // set before the callback can ask for it, so that it never initialises it there
        let _ = epoch();
        let mixer = Mixer::new(cmd_rx, ev_tx, volume.clone(), gate.clone(), EqChain::new(eq.clone(), rate), clock.clone());
        let channels = usize::from(config.channels).max(1);
        let stream = match format {
            cpal::SampleFormat::F32 => build::<f32>(device, config, channels, mixer, broken.clone()),
            cpal::SampleFormat::I16 => build::<i16>(device, config, channels, mixer, broken.clone()),
            cpal::SampleFormat::I32 => build::<i32>(device, config, channels, mixer, broken.clone()),
            cpal::SampleFormat::U16 => build::<u16>(device, config, channels, mixer, broken.clone()),
            other => return Err(anyhow!("the device wants samples as {other}, which is not supported")),
        }?;
        stream.play().context("starting the output stream")?;
        log::info!("audio output opened: {config:?}, {format}");
        Ok(Self { _stream: Some(stream), rate, format, cmds: cmd_tx, events: ev_rx, volume, gate, broken, clock })
    }

    #[cfg(test)]
    pub fn to_a_listener(rate: u32) -> (Self, Listener) {
        let (cmds, cmd_rx) = rtrb::RingBuffer::new(64);
        let (ev_tx, events) = rtrb::RingBuffer::new(64);
        let (volume, gate) = (Arc::new(AtomicU32::new(1.0f32.to_bits())), Arc::new(AtomicBool::new(true)));
        let clock = Arc::new(OutClock::default());
        let eq = EqShared::new(crate::eq::EqSettings::default());
        let mixer = Mixer::new(cmd_rx, ev_tx, volume.clone(), gate.clone(), EqChain::new(eq, rate), clock.clone());
        let output = Self { _stream: None, rate, format: cpal::SampleFormat::F32, cmds, events, volume, gate, broken: Arc::default(), clock };
        (output, Listener(mixer))
    }

    pub fn send(&mut self, cmd: MixCmd) {
        // the ring holds 64 commands and the callback takes them every few milliseconds
        if self.cmds.push(cmd).is_err() {
            log::warn!("audio output is not taking commands");
        }
    }
}

/// Stands in for a device.
#[cfg(test)]
pub struct Listener(Mixer);

#[cfg(test)]
impl Listener {
    /// The next `frames` frames; how many of them were not silent.
    pub fn hear(&mut self, frames: usize) -> usize {
        self.0.commands();
        let heard = (0..frames).filter(|_| self.0.frame() != [0.0; 2]).count();
        self.0.publish();
        heard
    }
}

fn build<T>(device: &cpal::Device, config: &cpal::StreamConfig, channels: usize, mut mixer: Mixer, broken: Arc<AtomicBool>) -> Result<cpal::Stream>
where
    T: cpal::SizedSample + cpal::FromSample<f32>,
{
    // ALSA can keep reporting POLLERR without calling the mixer again. Limit logging
    // and let the engine drop that stream instead of spinning indefinitely.
    const MAX_CONSECUTIVE_ERRORS: u32 = 8;
    let errors = Arc::new(AtomicU32::new(0));
    let reset = errors.clone();
    device
        .build_output_stream(
            config,
            move |out: &mut [T], info: &cpal::OutputCallbackInfo| {
                reset.store(0, Ordering::Relaxed);
                let stamp = info.timestamp();
                let latency_ns = stamp.playback.duration_since(&stamp.callback).map_or(0, |d| u64::try_from(d.as_nanos()).unwrap_or(0));
                // set when the stream was opened, so this only reads it
                let at_ns = EPOCH.get().map_or(0, |e| u64::try_from(Instant::now().saturating_duration_since(*e).as_nanos()).unwrap_or(0).max(1));
                let snap = mixer.begin(at_ns, latency_ns, (out.len() / channels) as u64);
                mixer.commands();
                for frame in out.chunks_exact_mut(channels) {
                    let [l, r] = mixer.frame();
                    if channels == 1 {
                        frame[0] = T::from_sample(f32::midpoint(l, r));
                    } else {
                        frame[0] = T::from_sample(l);
                        frame[1] = T::from_sample(r);
                        for s in &mut frame[2..] {
                            *s = T::from_sample(0.0);
                        }
                    }
                }
                mixer.publish();
                mixer.end(snap);
            },
            move |e| {
                if broken.load(Ordering::Relaxed) {
                    return;
                }
                let previous = errors.fetch_add(1, Ordering::Relaxed);
                if previous == 0 {
                    log::warn!("audio output error: {e}");
                }
                if previous + 1 >= MAX_CONSECUTIVE_ERRORS || matches!(e, cpal::StreamError::DeviceNotAvailable | cpal::StreamError::StreamInvalidated) {
                    broken.store(true, Ordering::Relaxed);
                    crate::wake::wake();
                }
            },
            None,
        )
        .context("opening the output stream")
}

/// Sample formats the mixer can write.
const FORMATS: [cpal::SampleFormat; 4] = [cpal::SampleFormat::F32, cpal::SampleFormat::I32, cpal::SampleFormat::I16, cpal::SampleFormat::U16];

/// The device's configuration at `rate`: its default sample format and channels if they go with
/// that rate, else the first that does.
fn at_rate(device: &cpal::Device, default: &cpal::SupportedStreamConfig, rate: u32) -> Option<cpal::SupportedStreamConfig> {
    if default.sample_rate() == rate {
        return Some(default.clone());
    }
    let fits: Vec<cpal::SupportedStreamConfigRange> = device
        .supported_output_configs()
        .ok()?
        .filter(|c| c.min_sample_rate() <= rate && rate <= c.max_sample_rate() && FORMATS.contains(&c.sample_format()))
        .collect();
    let same = |c: &&cpal::SupportedStreamConfigRange| c.channels() == default.channels();
    fits.iter()
        .find(|c| same(c) && c.sample_format() == default.sample_format())
        .or_else(|| fits.iter().find(same))
        .or_else(|| fits.first())
        .map(|c| c.with_sample_rate(rate))
}

/// The device to open for a setting: `cpal:<name>` is a device cpal lists by that name; anything
/// else (a PipeWire/PulseAudio sink, or empty for the default) opens the default device, which is
/// then moved to the sink (see `route`).
pub fn device(name: &str) -> Result<cpal::Device> {
    let host = cpal::default_host();
    let found = match name.strip_prefix(super::CPAL_PREFIX) {
        Some(cpal_name) => host
            .output_devices()
            .ok()
            .and_then(|mut devices| devices.find(|d| d.description().is_ok_and(|s| s.to_string() == cpal_name))),
        None => None,
    };
    found.or_else(|| host.default_output_device()).ok_or_else(|| anyhow!("no output device found"))
}

/// The ALSA period to ask for: about 50 ms as a power of two, like rodio chose before 1.0,
/// and never below the 2048 frames that keep up with `PipeWire` at 44.1 and 48 kHz.
#[cfg(target_os = "linux")]
fn period_for(rate: u32) -> u32 {
    let n = (rate / 20).max(1);
    let next = n.next_power_of_two();
    let prev = next >> 1;
    let nearest = if n - prev <= next - n { prev } else { next };
    nearest.max(2048)
}

#[cfg(target_os = "linux")]
#[test]
fn the_period_holds_about_50_ms() {
    assert_eq!(period_for(44_100), 2048);
    assert_eq!(period_for(48_000), 2048);
    assert_eq!(period_for(88_200), 4096);
    assert_eq!(period_for(96_000), 4096);
    assert_eq!(period_for(192_000), 8192);
    // low rates keep the size that is known to work
    assert_eq!(period_for(22_050), 2048);
    assert_eq!(period_for(0), 2048);
}

/// Run against a virtual output with a 1024-frame `PipeWire` quantum and a second stream.
/// A stalled ALSA callback used to consume only the initial buffer and then report POLLERR.
#[test]
#[ignore = "requires a running audio server"]
fn output_keeps_consuming_frames() {
    let mut output = Output::open(&device("").unwrap(), None, 1.0, &EqShared::new(crate::eq::EqSettings::default())).unwrap();
    let rate = output.rate;
    let (mut tx, rx) = rtrb::RingBuffer::new(rate as usize * 8);
    while tx.push(0.0).is_ok() {}
    let played = Arc::new(AtomicU64::new(0));
    output.send(MixCmd::Start(Slot::new(1, rx, played.clone(), Arc::default(), 1.0)));
    std::thread::sleep(std::time::Duration::from_secs(1));
    let before = played.load(Ordering::Relaxed);
    std::thread::sleep(std::time::Duration::from_secs(2));
    let frames = played.load(Ordering::Relaxed) - before;
    assert!(frames.abs_diff(u64::from(rate) * 2) < u64::from(rate) / 5, "{frames} frames in two seconds at {rate} Hz");
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A mixer without a device, with a deck of `frames` frames of full-scale samples.
    fn mixer(frames: usize) -> (Mixer, rtrb::Producer<MixCmd>, Arc<OutClock>) {
        let (mixer, tx, clock, _) = mixer_of(frames, |_| 0.5);
        (mixer, tx, clock)
    }

    fn mixer_of(frames: usize, sample: fn(usize) -> f32) -> (Mixer, rtrb::Producer<MixCmd>, Arc<OutClock>, Arc<EqShared>) {
        let eq = EqShared::new(crate::eq::EqSettings::default());
        let (mixer, tx, clock) = mixer_at(48_000, &eq, deck(1, frames, sample));
        (mixer, tx, clock, eq)
    }

    fn mixer_at(rate: u32, eq: &Arc<EqShared>, slot: Slot) -> (Mixer, rtrb::Producer<MixCmd>, Arc<OutClock>) {
        let (mut tx, cmd_rx) = rtrb::RingBuffer::new(64);
        let (ev_tx, _ev_rx) = rtrb::RingBuffer::new(64);
        let clock = Arc::new(OutClock::default());
        let mut m = Mixer::new(cmd_rx, ev_tx, Arc::new(AtomicU32::new(1.0f32.to_bits())), Arc::new(AtomicBool::new(true)), EqChain::new(eq.clone(), rate), clock.clone());
        let _ = tx.push(MixCmd::Pause(true));
        let _ = tx.push(MixCmd::Start(slot));
        m.commands();
        (m, tx, clock)
    }

    fn deck(id: u64, frames: usize, sample: impl Fn(usize) -> f32) -> Slot {
        let (mut producer, consumer) = rtrb::RingBuffer::new(frames * 2);
        for i in 0..frames * 2 {
            let _ = producer.push(sample(i / 2));
        }
        // the ring buffer keeps its producer alive for as long as the test needs the samples
        std::mem::forget(producer);
        Slot::new(id, consumer, Arc::default(), Arc::default(), 1.0)
    }

    #[test]
    fn resume_at_starts_on_the_exact_frame() {
        let (mut m, mut tx, _) = mixer(8192);
        let _ = tx.push(MixCmd::ResumeAt(1000));
        let mut first = None;
        for i in 0..4 * 512 {
            if i % 512 == 0 {
                m.commands();
            }
            m.frame();
            // the first frame taken from the deck (what is heard comes out of the equalizer's
            // look-ahead limiter a constant 2 ms later)
            if m.taken > 0 && first.is_none() {
                first = Some(i);
            }
        }
        assert_eq!(first, Some(1000));
    }

    #[test]
    fn a_new_deck_in_a_pause_is_not_touched() {
        let (mut m, mut tx, _) = mixer(8192);
        let _ = tx.push(MixCmd::Pause(false));
        m.commands();
        for _ in 0..1000 {
            m.frame();
        }
        // playing: paused, and a new deck comes in (a seek before a planned start)
        let (mut producer, consumer) = rtrb::RingBuffer::new(8192);
        for _ in 0..8192 {
            let _ = producer.push(0.5f32);
        }
        let played = Arc::new(AtomicU64::new(0));
        let _ = tx.push(MixCmd::Pause(true));
        let _ = tx.push(MixCmd::Start(Slot::new(2, consumer, played.clone(), Arc::default(), 1.0)));
        m.commands();
        assert!((0..2000).all(|_| m.frame() == [0.0, 0.0]), "not a sound of it");
        m.publish();
        assert_eq!(played.load(Ordering::Relaxed), 0, "it begins where it was put");
    }

    #[test]
    fn pausing_drops_a_planned_start() {
        let (mut m, mut tx, _) = mixer(8192);
        let _ = tx.push(MixCmd::ResumeAt(100));
        let _ = tx.push(MixCmd::Pause(true));
        m.commands();
        assert!((0..1000).all(|_| m.frame()[0] == 0.0));
    }

    #[test]
    fn each_callback_stamps_the_clock() {
        let (mut m, _tx, clock) = mixer(8192);
        for at in [1_000_000_000, 1_010_000_000] {
            let snap = m.begin(at, 21_000_000, 512);
            for _ in 0..512 {
                m.frame();
            }
            m.publish();
            m.end(snap);
        }
        // the last buffer began at frame 512
        assert_eq!(clock.read(), ClockSnap { frames: 512, at_ns: 1_010_000_000, latency_ns: 21_000_000, buffer: 512 });
    }

    /// 60 Hz.
    fn bass(frame: usize) -> f32 {
        (frame as f32 * 60.0 * std::f32::consts::TAU / 48_000.0).sin() * 0.8
    }

    #[test]
    fn a_beat_is_dated_by_when_it_is_heard() {
        // no latency reported: a buffer's length stands in
        for (reported, latency) in [(60_000_000, 0.06), (0, 2048.0 / 48_000.0)] {
            let (mut m, mut tx, _, eq) = mixer_of(48_000, |frame| if frame < 10_000 { 0.0 } else { bass(frame) });
            let _ = tx.push(MixCmd::Pause(false));
            let mut pulse = crate::pulse::Pulse::default();
            for callback in 0..10 {
                let at_ns = 1_000_000_000 + callback * 2048 * 1_000_000_000 / 48_000;
                let snap = m.begin(at_ns, reported, 2048);
                m.commands();
                (0..2048).for_each(|_| {
                    m.frame();
                });
                m.publish();
                m.end(snap);
                pulse.follow(at_ns as f64 / 1e9, &eq.take_runs());
            }
            let heard = 1.0 + latency + 10_000.0 / 48_000.0;
            let mut seen = heard - 0.2;
            loop {
                pulse.follow(seen, &[]);
                if pulse.kick(0.0) > 0.5 || seen > heard + 0.3 {
                    break;
                }
                seen += 0.001;
            }
            assert!((0.0..0.03).contains(&(seen - heard)), "seen {} s after it was heard", seen - heard);
        }
    }

    #[test]
    fn beats_keep_their_order_and_time_from_song_to_song_at_any_rate() {
        let eq = EqShared::new(crate::eq::EqSettings::default());
        let mut pulse = crate::pulse::Pulse::default();
        let (mut begin, mut last) = (1.0, 0.0);
        let mut delays = Vec::new();
        for rate in [44_100, 192_000, 48_000, 96_000, 88_200, 44_100] {
            // half a second of silence, and without a gap a song with bass after 0.3 seconds
            let half = rate as usize / 2;
            let beat = rate as usize * 3 / 10;
            let tone = |frame: usize, hz: f32| (frame as f32 * hz * std::f32::consts::TAU / rate as f32).sin() * 0.3;
            let song = deck(2, half * 2, |frame| if frame < beat { 0.0 } else { tone(frame, 50.0) + tone(frame, 80.0) + tone(frame, 110.0) });
            let (mut m, mut tx, _) = mixer_at(rate, &eq, deck(1, half, |_| 0.0));
            let _ = tx.push(MixCmd::Pause(false));
            let _ = tx.push(MixCmd::Queue(song));
            let _ = tx.push(MixCmd::Crossfade { at: half as u64, frames: 0 });
            let buffer = 2048.0 / f64::from(rate);
            let buffers = (1.1 / buffer) as usize;
            let mut dates = Vec::new();
            for i in 0..buffers {
                let at = begin + i as f64 * buffer;
                let snap = m.begin((at * 1e9) as u64, 60_000_000, 2048);
                m.commands();
                (0..2048).for_each(|_| {
                    m.frame();
                });
                m.publish();
                m.end(snap);
                let runs = eq.take_runs();
                dates.extend(runs.iter().map(|run| run.heard_at));
                pulse.follow(at, &runs);
            }
            let gap = if rate < 88_200 { buffer / 2.0 } else { buffer };
            assert!(dates[0] > last, "{} after {last} at {rate} Hz", dates[0]);
            // the middle of the window is half of it before the end of the run
            assert!((dates[0] - (begin + 0.06 + gap - buffer)).abs() < 1e-6, "{} at {rate} Hz", dates[0]);
            assert!(dates.windows(2).all(|pair| (pair[1] - pair[0] - gap).abs() < 1e-6), "{rate} Hz: {dates:?}");
            last = dates[dates.len() - 1];

            let heard = begin + 0.06 + (half + beat) as f64 / f64::from(rate);
            let mut kick = |at: f64| {
                pulse.follow(at, &[]);
                pulse.kick(0.0)
            };
            assert!(kick(heard - 0.1) < 0.01, "the last song's bass at {rate} Hz");
            delays.push((-100..200).find(|ms| kick(heard + f64::from(*ms) / 1000.0) > 0.5).unwrap_or(1000));
            // the next output is opened
            begin += buffers as f64 * buffer + 0.05;
        }
        // The first beat of all is measured against silence and seen sooner. The rest of the difference
        // is the window, which is 93 ms long at 44.1 kHz and 21 ms at 192.
        let (soonest, latest) = (delays[1..].iter().min().unwrap(), delays[1..].iter().max().unwrap());
        assert!(latest - soonest <= 25 && *latest < 100, "{delays:?} ms");
    }

    /// A deck of another song: a quiet tone of 110 Hz.
    fn quiet_song() -> Slot {
        let (mut producer, consumer) = rtrb::RingBuffer::new(65_536);
        for i in 0..65_536 {
            let _ = producer.push((((i / 2) as f32) * 110.0 * std::f32::consts::TAU / 48_000.0).sin() * 0.05);
        }
        std::mem::forget(producer);
        Slot::new(2, consumer, Arc::default(), Arc::default(), 1.0)
    }

    /// Four of the meters' bins in each buffer after a pause in which another place was chosen.
    fn meters_after_a_seek_in_a_pause() -> Vec<[f32; 4]> {
        let (mut m, mut tx, _, eq) = mixer_of(48_000, |frame| (frame as f32 * 440.0 * std::f32::consts::TAU / 48_000.0).sin() * 0.8);
        let buffers = |m: &mut Mixer, count: usize| {
            let mut meters = Vec::new();
            for _ in 0..count {
                m.commands();
                (0..2048).for_each(|_| {
                    m.frame();
                });
                meters.push([20, 30, 53, 80].map(|bin| eq.spectrum()[bin]));
            }
            meters
        };
        let _ = tx.push(MixCmd::Pause(false));
        buffers(&mut m, 10);
        let _ = tx.push(MixCmd::Pause(true));
        buffers(&mut m, 10);
        let _ = tx.push(MixCmd::Start(quiet_song()));
        let _ = tx.push(MixCmd::Pause(false));
        buffers(&mut m, 10)
    }

    #[test]
    fn the_meters_know_nothing_of_a_pause() {
        // written down with the analyser that ran every 2048 samples
        let expected = [
            [-68.4, -62.7, -3.7, -91.8],
            [-61.9, -41.4, -11.6, -93.3],
            [-62.9, -32.7, -27.5, -94.5],
            [-63.8, -29.2, -40.5, -95.5],
            [-64.4, -27.8, -51.2, -96.3],
            [-65.0, -27.2, -60.0, -97.0],
            [-65.4, -27.0, -67.2, -97.5],
            [-65.8, -26.9, -73.1, -98.0],
            [-66.1, -26.9, -78.0, -98.3],
            [-66.4, -26.9, -81.9, -98.6],
        ];
        let meters = meters_after_a_seek_in_a_pause();
        let largest = meters.iter().flatten().zip(expected.iter().flatten()).map(|(now, then): (&f32, &f32)| (now - then).abs()).fold(0.0, f32::max);
        assert!(largest < 0.1, "{largest} dB: {meters:?}");
    }

    const BUFFER: f64 = 2048.0 / 48_000.0;

    /// Plays bass, pauses for `pause` buffers, gives the mixer `then` and plays on. The moments from
    /// then on, in seconds after the first new frame is heard, with the kick that is seen.
    fn kicks_after_a_pause(pause: usize, then: impl IntoIterator<Item = MixCmd>) -> Vec<(f64, f32)> {
        let (mut m, mut tx, _, eq) = mixer_of(48_000, bass);
        let mut pulse = crate::pulse::Pulse::default();
        let mut kicks = Vec::new();
        let (begin, resume) = (10, 10 + pause);
        let _ = tx.push(MixCmd::Pause(false));
        let mut then = Some(then);
        for buffer in 0..resume + 10 {
            if buffer == begin {
                let _ = tx.push(MixCmd::Pause(true));
            }
            if buffer == resume {
                then.take().into_iter().flatten().for_each(|cmd| drop(tx.push(cmd)));
            }
            let at = 1.0 + buffer as f64 * BUFFER;
            let snap = m.begin((at * 1e9) as u64, 0, 2048);
            m.commands();
            (0..2048).for_each(|_| {
                m.frame();
            });
            m.publish();
            m.end(snap);
            let runs = eq.take_runs();
            for (i, runs) in [&runs[..], &[], &[], &[]].into_iter().enumerate() {
                let now = at + i as f64 * BUFFER / 4.0;
                pulse.follow(now, runs);
                if buffer >= resume {
                    // a buffer's length stands in for the latency
                    kicks.push((now - (1.0 + (resume + 1) as f64 * BUFFER), pulse.kick(0.0)));
                }
            }
        }
        kicks
    }

    #[test]
    fn another_song_after_a_pause_starts_without_the_beats_of_the_last_one() {
        let silent_song = || {
            let (mut producer, consumer) = rtrb::RingBuffer::new(65_536);
            while producer.push(0.0f32).is_ok() {}
            std::mem::forget(producer);
            MixCmd::Start(Slot::new(2, consumer, Arc::default(), Arc::default(), 1.0))
        };
        // a third of a second and 1.7 seconds
        for pause in [8, 40] {
            // a seek in a pause, and a song chosen in one
            let orders = [vec![silent_song(), MixCmd::Pause(false)], vec![MixCmd::Pause(false), silent_song()]];
            for (order, commands) in orders.into_iter().enumerate() {
                let kicks = kicks_after_a_pause(pause, commands);
                let at_first = kicks[0].1;
                assert!(kicks.iter().all(|(_, kick)| *kick <= at_first + 1e-3), "{pause} buffers, order {order}: {kicks:.2?}");
            }
        }
    }

    #[test]
    fn a_song_that_goes_on_is_soon_followed_again() {
        let kicks = kicks_after_a_pause(40, [MixCmd::Pause(false)]);
        let settled = kicks[kicks.len() - 1].1;
        let seen = kicks.iter().find(|(_, kick)| *kick > settled / 2.0).map(|(at, _)| *at);
        assert!(settled > 0.2 && seen.is_some_and(|at| (0.0..0.2).contains(&at)), "{kicks:.2?}");
    }

    #[test]
    fn a_callback_that_never_ended_does_not_hang_the_reader() {
        let clock = OutClock::default();
        clock.begin();
        let began = std::time::Instant::now();
        let _ = clock.read();
        assert!(began.elapsed() < std::time::Duration::from_millis(500));
    }

    #[test]
    fn a_reading_during_a_callback_is_taken_again() {
        let clock = OutClock::default();
        let first = ClockSnap { frames: 0, at_ns: 1, latency_ns: 2, buffer: 3 };
        let second = ClockSnap { frames: 3, at_ns: 4, latency_ns: 5, buffer: 3 };
        clock.begin();
        clock.end(first);
        let calls = std::cell::Cell::new(0);
        let (n, snap) = clock.read_with(|| {
            calls.set(calls.get() + 1);
            // a callback runs while the deck's position is read
            if calls.get() == 1 {
                clock.begin();
                clock.end(second);
            }
            calls.get()
        });
        assert_eq!((n, snap), (2, second), "read again, both from the same callback");
    }
}
