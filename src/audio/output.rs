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

use super::voice::{ramp, Echo, Part, Place, Side};
use crate::eq::{EqChain, EqShared};
use crate::transition::{equal_power, Voice};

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
    /// While it sounds together with another song.
    part: Option<Part>,
    /// How far it is closed, in frames of the short ramp at its beginning or end; 0 is open.
    closed: u64,
}

impl Slot {
    pub fn new(id: u64, ring: rtrb::Consumer<f32>, played: Arc<AtomicU64>, finished: Arc<crate::audio::decode::Status>, level: f32) -> Self {
        Self { id, ring, played, finished, level, fade: Fade::None, part: None, closed: 0 }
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

    fn has_frame(&self) -> bool {
        self.ring.slots() >= 2
    }

    fn pull(&mut self) -> Option<[f32; 2]> {
        if !self.has_frame() {
            return None;
        }
        let g = self.gain() * self.level;
        Some([self.ring.pop().unwrap_or(0.0) * g, self.ring.pop().unwrap_or(0.0) * g])
    }

    /// Closes or opens by one frame of the short ramp; the factor for this frame.
    fn edge(&mut self, closes: bool, ramp: u64) -> f32 {
        self.closed = if closes { (self.closed + 1).min(ramp) } else { self.closed.saturating_sub(1) };
        1.0 - self.closed as f32 / ramp as f32
    }

    fn is(&self, side: Side) -> bool {
        self.part.as_ref().is_some_and(|part| part.side == side)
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

/// Two songs over each other. All lengths are in output frames.
#[derive(Clone, Copy)]
pub struct Overlap {
    /// Frame of the current deck at which the queued one comes in; at once if it is over already.
    pub at: u64,
    /// How long both sound. Less than 5 ms is a cut, in which the curves say nothing.
    pub frames: u32,
    /// After this many the queued deck becomes the current one, at the latest at the end.
    pub takeover: u32,
    pub old: Voice,
    pub new: Voice,
    /// The last so many frames of the old song are played three times more, the first time at this level.
    pub repeat: Option<(u32, f32)>,
}

impl Overlap {
    /// The old song would end with a click.
    fn ends_loud(&self) -> bool {
        self.frames == 0 || self.old.volume.at(1.0) != 0.0
    }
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
    /// Once the current deck has played `at` frames, the queued one sounds with it. If none is queued
    /// by then, the plan is dropped. Takes the place of a planned crossfade, and the other way round.
    Overlap(Overlap),
    /// Room for the repeats: two seconds of stereo. Sent once for each output.
    Room(Box<[f32]>),
    /// The song that has come in becomes the current one now and not at its planned place. Its curves go on.
    TakeOver,
    /// Take out the song that has come in; the current one goes on at its own full sound within 5 ms.
    Dismiss,
    /// Stay paused until output frame `at` (see [`OutClock`]), then play: a start on an exact
    /// frame. A `Pause` takes it back.
    ResumeAt(u64),
    /// Pause, and take the commands behind this one only once the fade is over and the limiter is empty. The
    /// equalizer may still ring then, under whatever follows.
    Hush,
    /// Stop all decks.
    Clear,
    Pause(bool),
    /// Pause at the end of a linear ramp of so many frames, see [`MixEv::Faded`]. A `Pause`, `Hush`, `Start` or
    /// `ResumeAt` before that counts instead, with the usual ramp from the gain that is reached.
    PauseOver { frames: u32 },
    /// Change a deck's normalisation factor.
    Level { id: u64, level: f32 },
}

#[expect(clippy::large_enum_variant, reason = "a box would have to be made in the callback")]
pub enum MixEv {
    /// The queued deck has begun to sound; the current one stays the current one.
    Entered { id: u64 },
    /// The queued deck took over (at the end of the current one, by a crossfade, or within an overlap).
    Switched { id: u64, fade: bool },
    /// The current deck has ended and nothing followed.
    Ended { id: u64 },
    /// A [`MixCmd::PauseOver`] has come to its end, and the mixer is paused.
    Faded,
    /// A deck the mixer no longer needs, to be dropped outside the callback.
    Done(Slot),
    /// Room the mixer has no use for, likewise.
    Unused(#[cfg_attr(not(test), expect(dead_code, reason = "it is only dropped"))] Box<[f32]>),
}

/// Fade-out and fade-in on pause and play, so neither clicks.
const PAUSE_RAMP: f32 = 1.0 / PAUSE_FRAMES as f32;
const PAUSE_FRAMES: u32 = 480;
/// The most that the limiter of [`EqChain`] holds back, which it does at 256 kHz and more.
const HELD_BACK: u32 = 512;
/// How long a [`MixCmd::Hush`] lasts.
pub(super) const HUSH_FRAMES: u32 = PAUSE_FRAMES + HELD_BACK;

/// -90 dB.
const INAUDIBLE: f32 = 3.2e-5;

/// So many commands can come between two callbacks, and as many may wait behind a [`MixCmd::Hush`].
const ROOM: usize = 64;

/// An overlap that has begun.
struct Running {
    overlap: Overlap,
    place: Place,
    /// The song that had come in is taken out again: it is the one that fades, and nothing takes over.
    is_off: bool,
}

/// A [`MixCmd::PauseOver`] under way.
#[derive(Clone, Copy)]
struct Falling {
    left: u32,
    frames: u32,
}

struct Mixer {
    cmds: rtrb::Consumer<MixCmd>,
    events: rtrb::Producer<MixEv>,
    current: Option<Slot>,
    queued: Option<Slot>,
    fading: Option<Slot>,
    /// The queued deck in an overlap, until it takes over.
    entering: Option<Slot>,
    /// Decks to hand back once there is room in the event ring.
    spare: [Option<Slot>; 4],
    crossfade: Option<(u64, u32)>,
    planned: Option<Overlap>,
    running: Option<Running>,
    echo: Echo,
    /// Frames of the short ramps in an overlap.
    ramp: u64,
    paused: bool,
    pause_gain: f32,
    falling: Option<Falling>,
    /// Frames that the limiter may still hold once the pause has faded out.
    held_back: u32,
    /// Frames for which the equalizer may still ring after that fade, a quarter of a second at most.
    ringing: u32,
    /// Frames in a row in which nothing of it could be heard.
    quiet: u32,
    /// Frames for which commands still wait, see [`MixCmd::Hush`].
    hush: u32,
    /// The output frame at which the mixer last looked for commands.
    looked_at: u64,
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
            entering: None,
            spare: [None, None, None, None],
            crossfade: None,
            planned: None,
            running: None,
            echo: Echo::default(),
            ramp: ramp(eq.sample_rate() as u32),
            paused: false,
            pause_gain: 0.0,
            falling: None,
            held_back: 0,
            ringing: 0,
            quiet: 0,
            hush: 0,
            looked_at: 0,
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
        if self.looked_at == self.index {
            // an output that takes no frames would keep them waiting for good
            self.hush = 0;
        }
        self.looked_at = self.index;
        while self.hush == 0 || self.cmds.slots() > ROOM {
            self.hush = 0;
            let Ok(cmd) = self.cmds.pop() else { break };
            if matches!(cmd, MixCmd::Pause(_) | MixCmd::Hush | MixCmd::Start(_) | MixCmd::ResumeAt(_)) {
                self.falling = None;
            }
            match cmd {
                MixCmd::Start(slot) => {
                    self.publish();
                    self.running = None;
                    self.unplan();
                    // a deck put in during a pause is not heard (nor moved on) by the pause's ramp:
                    // a planned start begins it exactly where it was put
                    if self.paused {
                        self.pause_gain = 0.0;
                    }
                    for old in [self.current.replace(slot), self.entering.take(), self.fading.take()].into_iter().flatten() {
                        self.retire(old);
                    }
                }
                MixCmd::Queue(slot) => {
                    if let Some(old) = self.queued.replace(slot) {
                        self.retire(old);
                    }
                }
                MixCmd::Unqueue => {
                    self.unplan();
                    if let Some(old) = self.queued.take() {
                        self.retire(old);
                    }
                }
                // until the takeover a plan can only be a late one for the song that is leaving
                MixCmd::Crossfade { .. } | MixCmd::Overlap(_) if self.entering.is_some() => {}
                MixCmd::Crossfade { at, frames } => {
                    self.unplan();
                    self.crossfade = Some((at, frames));
                }
                MixCmd::Overlap(overlap) => {
                    self.crossfade = None;
                    let frames = if u64::from(overlap.frames) < self.ramp { 0 } else { overlap.frames };
                    self.planned = Some(Overlap { frames, ..overlap });
                }
                MixCmd::Room(room) => {
                    if let Some(unused) = self.echo.furnish(room) {
                        if let Err(rtrb::PushError::Full(ev)) = self.events.push(MixEv::Unused(unused)) {
                            // as in `retire`
                            std::mem::forget(ev);
                        }
                    }
                }
                MixCmd::TakeOver => {
                    if self.entering.is_some() {
                        self.hand_over();
                    }
                }
                MixCmd::Dismiss => {
                    if let (Some(run), Some(entering)) = (&mut self.running, self.entering.take()) {
                        run.is_off = true;
                        self.fading = Some(entering);
                        self.echo.forget();
                        if let Some(part) = self.current.as_mut().and_then(|cur| cur.part.as_mut()) {
                            part.leave(self.ramp);
                        }
                    }
                }
                MixCmd::Clear => {
                    self.publish();
                    self.running = None;
                    self.unplan();
                    for slot in [self.current.take(), self.queued.take(), self.entering.take(), self.fading.take()].into_iter().flatten() {
                        self.retire(slot);
                    }
                }
                MixCmd::Pause(p) => {
                    self.paused = p;
                    self.resume_at = None;
                }
                MixCmd::Hush => {
                    self.paused = true;
                    self.resume_at = None;
                    self.hush = if self.pause_gain > 0.0 { HUSH_FRAMES } else { self.held_back };
                }
                MixCmd::ResumeAt(at) => {
                    self.paused = true;
                    self.resume_at = Some(at);
                }
                MixCmd::PauseOver { frames } => {
                    self.resume_at = None;
                    if !self.paused {
                        self.falling.get_or_insert(Falling { left: frames, frames });
                    }
                }
                MixCmd::Level { id, level } => {
                    for slot in [&mut self.current, &mut self.queued, &mut self.entering, &mut self.fading].into_iter().flatten() {
                        if slot.id == id {
                            slot.level = level;
                        }
                    }
                }
            }
        }
    }

    /// Forgets what was planned for the current deck.
    fn unplan(&mut self) {
        self.crossfade = None;
        self.planned = None;
        if self.running.is_none() {
            self.echo.forget();
        }
    }

    /// Begins, hands over and ends an overlap, whatever is due before the next frame.
    fn overlap_turns(&mut self) {
        if self.running.is_none() && self.fading.is_none() {
            let plan = self.planned.filter(|plan| self.current.as_ref().is_some_and(|cur| self.heard(cur) >= plan.at));
            if let Some(plan) = plan {
                self.planned = None;
                self.enter(plan);
            }
        }
        let Some(Running { overlap, place, is_off }) = &self.running else { return };
        let (place, ends_loud, is_off) = (*place, overlap.ends_loud(), *is_off);
        let is_due = place.at >= u64::from(overlap.takeover) || self.current.as_ref().is_none_or(Slot::drained);
        if is_due && self.entering.is_some() {
            self.hand_over();
        }
        let is_through = is_off || place.at >= place.frames;
        let is_gone = |old: &Slot| if is_off { old.closed >= place.ramp || !old.has_frame() } else { old.drained() || (is_through && (!ends_loud || old.closed >= place.ramp)) };
        if self.fading.as_ref().is_some_and(is_gone) {
            if let Some(old) = self.fading.take() {
                self.retire(old);
            }
        }
        if let Some(cur) = &mut self.current {
            if cur.part.as_ref().is_some_and(|part| part.is_over(place)) {
                cur.part = None;
            }
        }
        let is_quiet = is_off || (is_through && self.echo.play(self.running.as_ref().and_then(|run| run.overlap.repeat), place.at - place.frames, place.ramp).is_none());
        let is_plain = self.fading.is_none() && self.entering.is_none() && self.current.as_ref().is_none_or(|cur| cur.part.is_none());
        if is_quiet && is_plain {
            self.running = None;
            self.echo.forget();
        }
    }

    fn enter(&mut self, plan: Overlap) {
        let Some(mut next) = self.queued.take() else {
            self.echo.forget();
            return;
        };
        let rate = self.eq.sample_rate() as u32;
        let place = Place { at: 0, frames: u64::from(plan.frames), ramp: self.ramp };
        let part = Part::new(Side::New, plan.new, place, rate);
        next.closed = if part.begins_loud() { place.ramp } else { 0 };
        next.part = Some(part);
        if let Some(cur) = &mut self.current {
            cur.part = Some(Part::new(Side::Old, plan.old, place, rate));
        }
        self.emit(MixEv::Entered { id: next.id });
        self.entering = Some(next);
        let takeover = plan.takeover.min(plan.frames);
        self.running = Some(Running { overlap: Overlap { takeover, ..plan }, place, is_off: false });
    }

    /// The song that has come in becomes the current one.
    fn hand_over(&mut self) {
        self.publish();
        let Some(next) = self.entering.take() else { return };
        let id = next.id;
        self.fading = self.current.replace(next);
        self.emit(MixEv::Switched { id, fade: true });
    }

    fn heard(&self, cur: &Slot) -> u64 {
        cur.played.load(Ordering::Relaxed) + self.taken
    }

    fn overlapped(&mut self) -> [f32; 2] {
        let Some(Running { overlap, place, is_off }) = &mut self.running else { return [0.0; 2] };
        let left = place.frames.saturating_sub(place.at);
        let repeated = if left == 0 && !*is_off { self.echo.play(overlap.repeat, place.at - place.frames, place.ramp) } else { None };
        // While all of them wait for the network, so do the curves. A deck whose stream broke off never says
        // that it is finished, so it does not count once nothing else is left.
        let sounds = [&self.current, &self.entering, &self.fading].into_iter().flatten().any(Slot::has_frame);
        if !sounds && repeated.is_none() && self.current.is_some() {
            return [0.0; 2];
        }
        let mut mix = repeated.unwrap_or_default();
        let mut last = [0.0; 2];
        for (slot, is_current) in [(&mut self.current, true), (&mut self.entering, false), (&mut self.fading, false)] {
            let Some(slot) = slot else { continue };
            let is_old = slot.is(Side::Old);
            let frame = slot.pull();
            let closes = if *is_off { !is_current } else { is_old && left <= place.ramp && overlap.ends_loud() };
            let gain = if is_old || frame.is_some() { slot.edge(closes, place.ramp) } else { 0.0 };
            let Some(mut frame) = frame else { continue };
            if is_current {
                self.taken += 1;
            } else {
                slot.played.fetch_add(1, Ordering::Relaxed);
            }
            if let Some(part) = &mut slot.part {
                frame = part.process(frame, *place);
            }
            if is_old {
                last = frame;
            }
            mix[0] += frame[0] * gain;
            mix[1] += frame[1] * gain;
        }
        if !*is_off {
            self.echo.keep(overlap.repeat, left, last);
        }
        place.at += 1;
        mix
    }

    /// What a planned overlap asks of the current deck's next frame before it begins: the end of a song that
    /// is cut off, and what will be repeated of it.
    fn lead_up(&mut self, frame: [f32; 2]) -> [f32; 2] {
        let will_begin = self.queued.is_some() && self.fading.is_none();
        let Some(cur) = &mut self.current else { return frame };
        let mut closes = false;
        if let Some(plan) = &self.planned {
            let heard = cur.played.load(Ordering::Relaxed) + self.taken;
            let left = plan.at.saturating_add(u64::from(plan.frames)).saturating_sub(heard);
            if heard < plan.at {
                self.echo.keep(plan.repeat, left, frame);
            } else {
                // a crossfade still holds it up, and what was kept is no longer the end of the song
                self.echo.forget();
            }
            closes = will_begin && left <= self.ramp && plan.ends_loud();
        }
        let gain = cur.edge(closes, self.ramp);
        frame.map(|sample| sample * gain)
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
        if let Some(Falling { left, .. }) = &mut self.falling {
            *left = left.saturating_sub(1);
            if *left == 0 {
                self.falling = None;
                self.paused = true;
                self.emit(MixEv::Faded);
            }
        }
        // the gain follows a long fade exactly, which falls by less than the usual ramp in each frame
        let open = self.falling.map_or(1.0, |fade| fade.left as f32 / fade.frames as f32);
        let target = if self.paused || !self.gate.load(Ordering::Relaxed) { 0.0 } else { open };
        if self.pause_gain != target {
            self.pause_gain = if self.pause_gain < target { (self.pause_gain + PAUSE_RAMP).min(target) } else { (self.pause_gain - PAUSE_RAMP).max(target) };
        }
        self.hush = self.hush.saturating_sub(1);
        if self.pause_gain == 0.0 && target == 0.0 {
            // paused: nothing is taken from the decks
            if self.held_back == 0 && self.ringing == 0 {
                return [0.0; 2];
            }
            let mut rest = [0.0; 2];
            if HELD_BACK - self.held_back < self.eq.held_back() {
                // still the end of the fade
                self.eq.process(&mut rest, i);
            } else {
                rest = self.eq.rest();
            }
            self.held_back = self.held_back.saturating_sub(1);
            self.ringing = self.ringing.saturating_sub(1);
            self.quiet = if rest.iter().any(|sample| sample.abs() > INAUDIBLE) { 0 } else { self.quiet + 1 };
            // a low tone also comes near zero twice in each period, but not for 8 ms
            if self.quiet >= self.eq.sample_rate() as u32 / 125 {
                self.ringing = 0;
            }
            return rest;
        }
        self.held_back = HELD_BACK;
        self.ringing = self.eq.sample_rate() as u32 / 4;
        self.quiet = 0;
        self.overlap_turns();
        // a planned crossfade begins on its exact frame
        if let (Some((at, frames)), Some(cur), None) = (self.crossfade, &self.current, &self.running) {
            if self.heard(cur) >= at && self.queued.is_some() {
                self.unplan();
                self.switch(frames);
            }
        }
        // the current deck ran out: the queued one follows without a gap
        if self.current.as_ref().is_some_and(Slot::drained) {
            if self.queued.is_some() {
                self.unplan();
                self.switch(0);
            } else if let Some(cur) = self.current.take() {
                self.publish_slot(&cur);
                self.emit(MixEv::Ended { id: cur.id });
                self.retire(cur);
            }
        }
        self.eq.limit(self.running.is_some());
        let mut mix = if self.running.is_some() { self.overlapped() } else { self.one_after_the_other() };
        let volume = f32::from_bits(self.volume.load(Ordering::Relaxed)) * self.pause_gain;
        mix[0] *= volume;
        mix[1] *= volume;
        self.eq.process(&mut mix, i);
        mix
    }

    /// The next frame of the current deck, and of one that is crossfaded out.
    fn one_after_the_other(&mut self) -> [f32; 2] {
        let mut mix = [0.0f32; 2];
        if let Some(cur) = &mut self.current {
            if let Some(frame) = cur.pull() {
                let frame = self.lead_up(frame);
                mix[0] += frame[0];
                mix[1] += frame[1];
                self.taken += 1;
            }
        }
        if let Some(old) = &mut self.fading {
            if !old.faded_out() {
                // also without anything to play: a deck whose stream broke off never says that it is finished
                // it was already closing if a cut had been planned
                let g = old.gain() * old.level * old.edge(false, self.ramp);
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
    is_furnished: bool,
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
        let (cmd_tx, cmd_rx) = rtrb::RingBuffer::new(2 * ROOM);
        let (ev_tx, ev_rx) = rtrb::RingBuffer::new(2 * ROOM);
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
        Ok(Self { _stream: Some(stream), rate, format, cmds: cmd_tx, events: ev_rx, volume, gate, broken, clock, is_furnished: false })
    }

    #[cfg(test)]
    pub fn to_a_listener(rate: u32) -> (Self, Listener) {
        let (cmds, cmd_rx) = rtrb::RingBuffer::new(2 * ROOM);
        let (ev_tx, events) = rtrb::RingBuffer::new(2 * ROOM);
        let (volume, gate) = (Arc::new(AtomicU32::new(1.0f32.to_bits())), Arc::new(AtomicBool::new(true)));
        let clock = Arc::new(OutClock::default());
        let eq = EqShared::new(crate::eq::EqSettings::default());
        let mixer = Mixer::new(cmd_rx, ev_tx, volume.clone(), gate.clone(), EqChain::new(eq, rate), clock.clone());
        let output = Self { _stream: None, rate, format: cpal::SampleFormat::F32, cmds, events, volume, gate, broken: Arc::default(), clock, is_furnished: false };
        (output, Listener(mixer))
    }

    /// Gives the mixer its room for repeats, if it has none yet.
    pub fn furnish(&mut self) {
        if !self.is_furnished {
            self.is_furnished = true;
            // no zeros: those come from the system without memory behind them, which the callback would then wait for
            self.send(MixCmd::Room(vec![1.0; self.rate as usize * 4].into()));
        }
    }

    pub fn send(&mut self, cmd: MixCmd) {
        // there is room for 64 commands, and the callback takes them every few milliseconds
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
        self.listen(frames).into_iter().filter(|frame| *frame != [0.0; 2]).count()
    }

    pub fn listen(&mut self, frames: usize) -> Vec<[f32; 2]> {
        self.0.commands();
        let heard = (0..frames).map(|_| self.0.frame()).collect();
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
    use crate::transition::{Curve, Kind};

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
            let _ = producer.push(-0.5f32);
        }
        let played = Arc::new(AtomicU64::new(0));
        let _ = tx.push(MixCmd::Pause(true));
        let _ = tx.push(MixCmd::Start(Slot::new(2, consumer, played.clone(), Arc::default(), 1.0)));
        m.commands();
        let heard: Vec<f32> = (0..2000).map(|_| m.frame()[0]).collect();
        assert!(heard.iter().all(|sample| *sample >= 0.0), "not a sound of it");
        assert!(heard[HELD_BACK as usize..].iter().all(|sample| *sample == 0.0), "the old one ends");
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
            [-69.8, -63.4, -3.7, -91.8],
            [-62.0, -41.8, -11.6, -93.3],
            [-63.0, -32.8, -27.5, -94.5],
            [-63.8, -29.2, -40.5, -95.5],
            [-64.5, -27.8, -51.2, -96.3],
            [-65.0, -27.2, -60.0, -97.0],
            [-65.5, -27.0, -67.2, -97.5],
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

    // ------------------------------------------------------------- overlaps

    const RATE: u32 = 48_000;
    /// What the limiter holds back.
    const DELAY: usize = 95;
    const AT: u64 = 5000;
    const LONG: u32 = 24_000;

    fn tone(hz: f32, level: f32) -> impl Fn(usize) -> f32 {
        move |frame| (f64::from(hz) * frame as f64 / f64::from(RATE) * std::f64::consts::TAU).sin() as f32 * level
    }

    fn noise(level: f32) -> impl Fn(usize) -> f32 {
        move |frame| ((frame.wrapping_mul(7919) % 2001) as f32 / 1000.0 - 1.0) * level
    }

    /// A deck whose song ends after its `frames`.
    fn song(id: u64, frames: usize, sample: impl Fn(usize) -> f32) -> Slot {
        let slot = deck(id, frames, sample);
        slot.finished.finish();
        slot
    }

    fn plan(kind: Kind, frames: u32) -> Overlap {
        let (curve, plain) = (Curve::new, Voice::PLAIN);
        let (old, new, takeover, repeat) = match kind {
            Kind::Blend => (
                Voice { volume: curve(&[(0.0, 1.0), (0.5, 1.0), (0.65, 0.891), (0.8, 0.588), (0.9, 0.309), (1.0, 0.0)]), bass: curve(&[(0.0, 1.0), (0.48, 1.0), (0.52, 0.0), (1.0, 0.0)]), ..plain },
                Voice { volume: curve(&[(0.0, 0.0), (0.1, 0.309), (0.2, 0.588), (0.35, 0.891), (0.5, 1.0), (1.0, 1.0)]), bass: curve(&[(0.0, 0.0), (0.48, 0.0), (0.52, 1.0), (1.0, 1.0)]), ..plain },
                0.5,
                None,
            ),
            Kind::Rise => (
                Voice { volume: curve(&[(0.0, 1.0), (1.0, 0.75)]), filter: curve(&[(0.0, 0.0), (1.0, 1.0)]), ..plain },
                Voice {
                    volume: curve(&[(0.0, 0.0), (0.2, 0.426), (0.4, 0.771), (0.55, 0.935), (0.714, 1.0), (1.0, 1.0)]),
                    filter: curve(&[(0.0, -1.0), (0.95, 0.0), (1.0, 0.0)]),
                    ..plain
                },
                0.6,
                None,
            ),
            Kind::Drop => (
                Voice { volume: curve(&[(0.0, 1.0), (1.0, 0.55)]), filter: curve(&[(0.0, 0.0), (0.5, 0.0), (1.0, 0.73)]), ..plain },
                Voice { volume: curve(&[(0.0, 0.0), (0.25, 1.6), (1.0, 1.6)]), bass: Curve::flat(0.0), ..plain },
                1.0,
                Some((3000, 0.3)),
            ),
            Kind::Echo => (plain, plain, 0.0, Some((3000, 0.6))),
            Kind::Crossfade | Kind::Fade => {
                let places = [0.0, 0.2, 0.4, 0.6, 0.8, 1.0];
                (Voice { volume: curve(&places.map(|p| (p, equal_power(p).0))), ..plain }, Voice { volume: curve(&places.map(|p| (p, equal_power(p).1))), ..plain }, 0.5, None)
            }
        };
        let frames = if kind == Kind::Echo { 0 } else { frames };
        Overlap { at: AT, frames, takeover: (frames as f32 * takeover) as u32, old, new, repeat }
    }

    const KINDS: [Kind; 6] = [Kind::Blend, Kind::Rise, Kind::Drop, Kind::Echo, Kind::Crossfade, Kind::Fade];

    /// A mixer that plays, and what it has told.
    struct Stage {
        mixer: Mixer,
        cmds: rtrb::Producer<MixCmd>,
        events: rtrb::Consumer<MixEv>,
        eq: Arc<EqShared>,
        heard: Vec<[f32; 2]>,
        /// The left channel without the frames after the fade of a pause.
        flow: Vec<f32>,
        /// The frame before which each event was there, and the event.
        told: Vec<(usize, String)>,
        done: Vec<u64>,
    }

    impl Stage {
        fn empty(rate: u32, is_equalized: bool) -> Self {
            let mut settings = crate::eq::EqSettings::default();
            settings.apply_gains(&[6.0, 4.0, 2.0, 0.0, -2.0, -1.0, 1.0, 3.0, 4.5, 5.5]);
            settings.enabled = is_equalized;
            Self::with(rate, settings)
        }

        fn with(rate: u32, settings: crate::eq::EqSettings) -> Self {
            let eq = EqShared::new(settings);
            let (cmds, rx) = rtrb::RingBuffer::new(64);
            let (tx, events) = rtrb::RingBuffer::new(64);
            let mut mixer = Mixer::new(rx, tx, Arc::new(AtomicU32::new(1.0f32.to_bits())), Arc::new(AtomicBool::new(true)), EqChain::new(eq.clone(), rate), Arc::default());
            mixer.pause_gain = 1.0;
            Self { mixer, cmds, events, eq, heard: Vec::new(), flow: Vec::new(), told: Vec::new(), done: Vec::new() }
        }

        /// Deck 1 plays, deck 2 is queued, the overlap is planned.
        fn new(old: Slot, new: Slot, overlap: Overlap) -> Self {
            let mut stage = Self::empty(RATE, false);
            stage.send(MixCmd::Room(vec![0.0; RATE as usize * 4].into()));
            stage.send(MixCmd::Start(old));
            stage.send(MixCmd::Queue(new));
            stage.send(MixCmd::Overlap(overlap));
            stage
        }

        fn send(&mut self, cmd: MixCmd) {
            assert!(self.cmds.push(cmd).is_ok());
        }

        /// One callback.
        fn play(&mut self, frames: usize) {
            self.mixer.commands();
            for _ in 0..frames {
                let frame = self.mixer.frame();
                self.heard.push(frame);
                if self.mixer.pause_gain > 0.0 {
                    self.flow.push(frame[0]);
                }
            }
            self.mixer.publish();
            while let Ok(event) = self.events.pop() {
                let told = match event {
                    MixEv::Entered { id } => format!("entered {id}"),
                    MixEv::Switched { id, fade } => format!("switched {id} {fade}"),
                    MixEv::Ended { id } => format!("ended {id}"),
                    MixEv::Faded => "faded".into(),
                    MixEv::Unused(room) => format!("unused {}", room.len()),
                    MixEv::Done(slot) => {
                        self.done.push(slot.id);
                        continue;
                    }
                };
                self.told.push((self.heard.len(), told));
            }
        }

        fn play_all(&mut self, frames: usize, buffer: usize) {
            (0..frames.div_ceil(buffer)).for_each(|_| self.play(buffer));
        }

        /// The left channel without what the limiter holds back.
        fn left(&self) -> Vec<f32> {
            self.heard[DELAY..].iter().map(|frame| frame[0]).collect()
        }

        fn told(&self) -> Vec<&str> {
            self.told.iter().map(|(_, event)| &event[..]).collect()
        }

        fn is_idle(&self) -> bool {
            let m = &self.mixer;
            m.running.is_none() && m.entering.is_none() && m.fading.is_none() && m.current.as_ref().is_none_or(|cur| cur.part.is_none() && cur.closed == 0)
        }
    }

    /// Two notes, the second much weaker, so that the steps of both together stay near those of the first.
    fn notes() -> (Slot, Slot) {
        (song(1, 60_000, tone(220.0, 0.5)), song(2, 90_000, tone(110.0, 0.25)))
    }

    fn largest_step(sound: &[f32]) -> f32 {
        sound.windows(2).map(|pair| (pair[1] - pair[0]).abs()).fold(0.0, f32::max)
    }

    #[test]
    fn songs_without_an_overlap_are_played_bit_for_bit() {
        for (is_equalized, fade, buffer) in [false, true].into_iter().flat_map(|on| [None, Some(0), Some(1), Some(4000)].map(|fade| (on, fade))).flat_map(|(on, fade)| [1, 64, 441, 1024].map(|buffer| (on, fade, buffer))) {
            let mut stage = Stage::empty(RATE, is_equalized);
            let mut second = song(2, 9000, noise(0.95));
            second.level = 0.8;
            stage.mixer.volume.store(0.37f32.to_bits(), Ordering::Relaxed);
            stage.send(MixCmd::Room(vec![0.0; 96_000].into()));
            stage.send(MixCmd::Start(song(1, 9000, tone(440.0, 0.9))));
            stage.send(MixCmd::Queue(second));
            if let Some(frames) = fade {
                stage.send(MixCmd::Crossfade { at: AT, frames });
            }
            stage.play_all(20_000, buffer);
            let (first, second) = (tone(440.0, 0.9), noise(0.95));
            let (begin, len) = fade.map_or((9000, 0), |frames| (AT as usize, frames as usize));
            let mut chain = EqChain::new(stage.eq.clone(), RATE);
            for (i, heard) in stage.heard.iter().enumerate() {
                let mut mix = 0.0f32;
                if i < begin {
                    mix += first(i) * (1.0 * 1.0);
                } else {
                    let (out, inn) = if len == 0 { (0.0, 1.0) } else { equal_power((i - begin).min(len) as f32 / len as f32) };
                    if i - begin < 9000 {
                        mix += second(i - begin) * (inn * 0.8);
                    }
                    if i - begin < len && i < 9000 {
                        mix += first(i) * (out * 1.0);
                    }
                }
                let mut frame = [mix * 0.37; 2];
                chain.process(&mut frame, i as u64);
                assert_eq!(heard.map(f32::to_bits), frame.map(f32::to_bits), "frame {i}, equalizer {is_equalized}, fade {fade:?}, buffer {buffer}");
            }
        }
    }

    #[test]
    fn the_sum_of_two_songs_follows_the_curves() {
        let overlap = plan(Kind::Blend, LONG);
        let mut stage = Stage::new(song(1, 60_000, |_| 0.3), song(2, 60_000, |_| 0.4), overlap);
        stage.play_all(40_000, 512);
        for (i, sample) in stage.left().into_iter().enumerate().take(39_000) {
            let expected = match (i as u64).checked_sub(AT) {
                None => 0.3,
                Some(place) if place >= u64::from(LONG) => 0.4,
                Some(place) => {
                    let place = place as f32 / LONG as f32;
                    // all of a signal that never changes is bass
                    0.3 * overlap.old.volume.at(place) * overlap.old.bass.at(place) + 0.4 * overlap.new.volume.at(place) * overlap.new.bass.at(place)
                }
            };
            assert!((sample - expected).abs() < 0.004, "{sample}, not {expected} at frame {i}");
        }
    }

    /// How much a voice takes away from a tone, in dB.
    fn loss(hz: f32, voice: Voice) -> f32 {
        let mut part = Part::new(Side::New, voice, Place { at: 0, frames: 48_000, ramp: 240 }, RATE);
        let tone = tone(hz, 0.5);
        let power = |from: &dyn Fn(usize) -> f32| (24_000..48_000).map(|i| f64::from(from(i)).powi(2)).sum::<f64>();
        let out: Vec<f32> = (0..48_000).map(|i| part.process([tone(i); 2], Place { at: i as u64, frames: 48_000, ramp: 240 })[0]).collect();
        (power(&tone) / power(&|i| out[i])).log10() as f32 * 10.0
    }

    #[test]
    fn bass_and_filter_take_away_what_they_say() {
        let filter = |x| Voice { filter: Curve::flat(x), ..Voice::PLAIN };
        let bassless = Voice { bass: Curve::flat(0.0), ..Voice::PLAIN };
        let losses = [loss(60.0, bassless), loss(150.0, bassless), loss(2000.0, bassless)];
        assert!(losses[0] >= 20.0 && (losses[1] - 6.0).abs() < 0.5 && losses[2].abs() < 0.5, "{losses:?}");
        let losses = [loss(60.0, filter(1.0)), loss(8000.0, filter(1.0)), loss(8000.0, filter(-1.0)), loss(60.0, filter(-1.0))];
        assert!(losses[0] >= 24.0 && losses[1] < 0.5 && losses[2] >= 24.0 && losses[3] < 0.5, "{losses:?}");
    }

    #[test]
    fn an_open_voice_changes_no_bit() {
        let mut part = Part::new(Side::Old, Voice::PLAIN, Place { at: 0, frames: 9000, ramp: 240 }, RATE);
        let noise = noise(1.0);
        for i in 0..10_000 {
            let frame = [noise(i), -0.0];
            assert_eq!(part.process(frame, Place { at: i as u64, frames: 9000, ramp: 240 }).map(f32::to_bits), frame.map(f32::to_bits), "frame {i}");
        }
    }

    #[test]
    fn the_takeover_falls_on_its_frame_and_each_deck_counts_its_own() {
        for buffer in [1, 64, 441, 1024] {
            let (old, new) = notes();
            let played = [old.played.clone(), new.played.clone()];
            let mut stage = Stage::new(old, new, plan(Kind::Rise, 10_001));
            let end = AT + 10_001;
            while stage.heard.len() < 30_000 {
                stage.play(buffer);
                let heard = stage.heard.len() as u64;
                let counted = [0, 1].map(|i| played[i].load(Ordering::Relaxed));
                assert_eq!(counted, [heard.min(end), heard.saturating_sub(AT)], "after {heard} frames, buffer {buffer}");
            }
            // an event is there after the callback with its frame
            let after = |frame: u64| (frame as usize / buffer + 1) * buffer;
            let takeover = u64::from(plan(Kind::Rise, 10_001).takeover);
            assert_eq!(stage.told, [(after(AT), "entered 2".to_owned()), (after(AT + takeover), "switched 2 true".to_owned())]);
            assert_eq!(stage.done, [1]);
            assert!(stage.is_idle());
        }
    }

    #[test]
    fn a_cut_leaves_nothing_out_and_nothing_silent() {
        let overlap = Overlap { repeat: None, ..plan(Kind::Echo, 0) };
        let mut stage = Stage::new(song(1, 60_000, |_| 0.5), song(2, 60_000, |_| -0.25), overlap);
        stage.play_all(20_000, 64);
        let (sound, at) = (stage.left(), AT as usize);
        for (i, sample) in sound.iter().enumerate().take(at + 1000) {
            let expected = if i < at {
                0.5 * ((at - 1 - i) as f32 / 240.0).min(1.0)
            } else {
                -0.25 * ((i + 1 - at) as f32 / 240.0).min(1.0)
            };
            assert!((sample - expected).abs() < 1e-6, "{sample}, not {expected} at frame {i}");
        }
        assert_eq!(stage.told(), ["entered 2", "switched 2 true"]);
        assert_eq!(stage.told[0].0, stage.told[1].0);
        assert_eq!(stage.done, [1]);
    }

    #[test]
    fn the_end_rings_out_three_times() {
        // the piece before the cut says where in it one is
        let piece = |frame: usize| 0.1 + (frame % 3000) as f32 / 5000.0;
        let mut stage = Stage::new(song(1, 60_000, move |i| piece(i + 1000)), song(2, 60_000, |_| 0.0), plan(Kind::Echo, 0));
        stage.play_all(30_000, 441);
        let sound = stage.left();
        for (i, sample) in sound[AT as usize..].iter().enumerate().take(20_000) {
            let (round, at) = (i / 3000, i % 3000);
            let level = [0.6, 0.3, 0.15].get(round).copied().unwrap_or(0.0);
            let edge = (at.min(2999 - at) as f32 / 240.0).min(1.0);
            assert!((sample - piece(at) * level * edge).abs() < 1e-3, "{sample} at frame {at} of repeat {round}");
        }
        assert!(sound[AT as usize + 9000..].iter().all(|sample| *sample == 0.0));
        assert!(stage.is_idle());
    }

    #[test]
    fn no_transition_clicks() {
        for kind in KINDS {
            for name in ["notes", "noise"] {
                let songs = || if name == "notes" { notes() } else { (song(1, 60_000, noise(0.4)), song(2, 90_000, noise(0.3))) };
                let loudest: Vec<f32> = if name == "notes" { (0..9000).map(tone(220.0, 0.5)).collect() } else { (0..9000).map(noise(0.4)).collect() };
                let limit = largest_step(&loudest);
                for pause in [None, Some(7000), Some(15_000)] {
                    let (old, new) = songs();
                    let mut stage = Stage::new(old, new, plan(kind, LONG));
                    while stage.heard.len() < 60_000 {
                        if pause.is_some_and(|at| stage.heard.len() / 100 == at / 100) {
                            stage.send(MixCmd::Pause(true));
                        }
                        if pause.is_some_and(|at| stage.heard.len() / 100 == at / 100 + 20) {
                            stage.send(MixCmd::Pause(false));
                        }
                        stage.play(100);
                    }
                    let step = largest_step(&stage.left());
                    assert!(step <= limit * 1.5, "{kind:?}, {name}, pause {pause:?}: {} times the sources' largest", step / limit);
                    assert!(stage.is_idle() && stage.done == [1], "{kind:?}");
                }
            }
        }
    }

    #[test]
    fn a_jump_in_a_curve_does_not_click() {
        let jump = |from, to| Curve::new(&[(0.0, from), (0.5, from), (0.5, to), (1.0, to)]);
        for old in [
            Voice { volume: jump(1.0, 0.0), ..Voice::PLAIN },
            Voice { volume: jump(0.0, 1.0), ..Voice::PLAIN },
            Voice { bass: jump(1.0, 0.0), ..Voice::PLAIN },
            Voice { filter: jump(1.0, -1.0), ..Voice::PLAIN },
            Voice { filter: jump(-1.0, 1.0), ..Voice::PLAIN },
        ] {
            let overlap = Overlap { old, new: Voice { volume: Curve::flat(0.0), ..Voice::PLAIN }, ..plan(Kind::Blend, 9000) };
            let mut stage = Stage::new(song(1, 60_000, tone(100.0, 0.5)), song(2, 60_000, |_| 0.0), overlap);
            stage.play_all(20_000, 64);
            let step = largest_step(&stage.flow);
            // the largest step of the tone, and its whole level within 32 frames
            assert!(step < 0.0066 + 0.5 / 32.0, "{step}: {old:?}");
        }
    }

    #[test]
    fn curves_end_with_the_overlap_however_long_it_is() {
        let fall = Voice { volume: Curve::new(&[(0.0, 1.0), (1.0, 0.0)]), ..Voice::PLAIN };
        for frames in [250, 1000, 1023] {
            let overlap = Overlap { old: fall, new: Voice { volume: Curve::flat(0.0), ..Voice::PLAIN }, repeat: None, ..plan(Kind::Blend, frames) };
            let mut stage = Stage::new(song(1, 60_000, |_| 0.5), song(2, 60_000, |_| 0.0), overlap);
            stage.play_all(9000, 64);
            let end = AT as usize + frames as usize;
            let step = largest_step(&stage.left()[..end + 10]);
            assert!(step < 0.5 / frames as f32 * 1.01, "{step} with {frames} frames");
            assert!((stage.left()[end - 1] - 0.5 / frames as f32).abs() < 1e-5, "{frames} frames");
        }
    }

    #[test]
    fn two_loud_songs_stay_below_full_scale() {
        for kind in KINDS {
            let mut stage = Stage::new(song(1, 60_000, noise(1.0)), song(2, 250_000, noise(1.0)), plan(kind, LONG));
            // a little more than the limiter's release after the overlap
            stage.play_all(200_000, 441);
            let sound = stage.left();
            let end = AT as usize + if kind == Kind::Echo { 9000 } else { LONG as usize };
            // where the limiter already takes the peaks back
            assert!(sound[AT as usize + DELAY..end].iter().all(|sample| sample.abs() < 0.99), "{kind:?}");
            assert!(sound.iter().all(|sample| sample.abs() <= 1.0), "{kind:?}");
            let (old, new) = (noise(1.0), noise(1.0));
            let is_same = |i: usize, sample: f32| sound[i].to_bits() == sample.to_bits();
            // a cut fades out before its frame, and the limiter begins as much earlier as it looks ahead
            assert!((0..AT as usize - 240 - DELAY).all(|i| is_same(i, old(i))), "{kind:?}");
            assert!((190_000..199_000).all(|i| is_same(i, new(i - AT as usize))), "{kind:?}");
        }
    }

    #[test]
    fn a_song_that_ends_early_is_followed_at_once() {
        for kind in [Kind::Blend, Kind::Rise, Kind::Drop, Kind::Crossfade] {
            let mut stage = Stage::new(song(1, 6000, tone(220.0, 0.5)), notes().1, plan(kind, LONG));
            stage.play_all(60_000, 1);
            assert_eq!(stage.told, [(AT as usize + 1, "entered 2".to_owned()), (6001, "switched 2 true".to_owned())], "{kind:?}");
            assert_eq!(stage.done, [1]);
            assert!(stage.is_idle());
        }
    }

    #[test]
    fn a_new_song_shorter_than_the_overlap_ends_in_it() {
        for (kind, third) in KINDS.into_iter().flat_map(|kind| [(kind, false), (kind, true)]) {
            let mut stage = Stage::new(notes().0, song(2, 1000, tone(110.0, 0.2)), plan(kind, LONG));
            stage.play(AT as usize + 10);
            if third {
                stage.send(MixCmd::Queue(song(3, 40_000, tone(110.0, 0.2))));
            }
            stage.play_all(40_000, 64);
            let last = if third { "switched 3 false" } else { "ended 2" };
            assert_eq!(stage.told(), ["entered 2", "switched 2 true", last], "{kind:?}");
            stage.done.sort_unstable();
            assert_eq!(stage.done, [1, 2]);
            assert!(stage.is_idle(), "{kind:?}");
        }
    }

    #[test]
    fn every_deck_comes_back_once_whenever_the_mix_is_broken_off() {
        for kind in KINDS {
            // among them the first and the last frames of the overlap, of the takeover and of the repeats
            let takeover = AT as usize + plan(kind, 2400).takeover as usize;
            let end = AT as usize + plan(kind, 2400).frames as usize;
            for at in [AT as usize - 100, takeover - 1, takeover, takeover + 1, end - 1, end, end + 1, end + 100, end + 3000, end + 8999, end + 9000, end + 9001, 5001, 6000] {
                for is_start in [false, true] {
                    let mut stage = Stage::new(notes().0, notes().1, plan(kind, 2400));
                    stage.play(at);
                    let mut expected = vec![1, 2];
                    if is_start {
                        stage.send(MixCmd::Start(song(3, 90_000, |_| 0.0)));
                        // one that has not come in yet stays queued
                        if stage.told.is_empty() {
                            expected.pop();
                        }
                    } else {
                        stage.send(MixCmd::Clear);
                    }
                    stage.play(1);
                    assert!(stage.is_idle(), "{kind:?} at {at}");
                    stage.play(3000);
                    assert!(stage.heard[at + 1 + DELAY..].iter().all(|frame| *frame == [0.0; 2]), "{kind:?} at {at}: something is left");
                    stage.done.sort_unstable();
                    assert_eq!(stage.done, expected, "{kind:?} at {at}, start {is_start}");
                }
            }
        }
    }

    #[test]
    fn a_pause_stops_curves_and_repeats() {
        for kind in KINDS {
            let whole = {
                let mut stage = Stage::new(notes().0, notes().1, plan(kind, LONG));
                stage.play_all(50_000, 100);
                stage
            };
            for at in [5100, 5300, 8000, 11_000, 17_000, 29_000, 31_000] {
                let mut stage = Stage::new(notes().0, notes().1, plan(kind, LONG));
                stage.play_all(at, 100);
                stage.send(MixCmd::Pause(true));
                stage.play_all(20_000, 100);
                stage.send(MixCmd::Pause(false));
                stage.play_all(50_000, 100);
                // the ramps of the pause aside, the same sound: 480 frames down, 480 up
                let after = at + 2 * 480 + DELAY + 2;
                assert!(stage.flow[after..48_000].iter().zip(&whole.flow[after..]).all(|(a, b)| (a - b).abs() < 1e-6), "{kind:?}, pause at {at}");
                assert_eq!(stage.told(), whole.told());
            }
        }
    }

    #[test]
    fn what_comes_too_late_or_makes_no_sense_does_no_harm() {
        let mut late = Stage::new(notes().0, notes().1, Overlap { at: 0, ..plan(Kind::Rise, 9000) });
        late.play_all(20_000, 64);
        assert_eq!(late.told[0], (64, "entered 2".to_owned()));
        for (frames, takeover) in [(0, 0), (1, 0), (239, 0), (240, 240), (9000, 9000)] {
            // a place that is over: at once, with the curves from their beginning, and no click
            let mut stage = Stage::new(notes().0, notes().1, Overlap { at: u64::MAX, ..plan(Kind::Rise, frames) });
            stage.play(3000);
            stage.send(MixCmd::Overlap(Overlap { at: 20, takeover: u32::MAX, ..plan(Kind::Rise, frames) }));
            stage.play_all(20_000, 1);
            assert_eq!(stage.told, [(3001, "entered 2".to_owned()), (3001 + takeover, "switched 2 true".to_owned())]);
            assert!(largest_step(&stage.flow) < 0.0144 * 1.5, "{frames} frames: {}", largest_step(&stage.flow));
            assert!(stage.is_idle() && stage.done == [1]);
        }

        // nothing is queued: the plan is gone, and a song that comes later follows as it would
        let mut stage = Stage::new(song(1, 9000, tone(220.0, 0.5)), notes().1, plan(Kind::Blend, 3000));
        stage.send(MixCmd::Unqueue);
        stage.send(MixCmd::Overlap(plan(Kind::Blend, 3000)));
        stage.play(6000);
        stage.send(MixCmd::Queue(notes().1));
        stage.play_all(9000, 64);
        assert_eq!(stage.told(), ["switched 2 false"]);

        let odd = [f32::NAN, f32::INFINITY, -1e30, 1e30, 0.0];
        for (value, every) in odd.into_iter().flat_map(|value| [0, 1, 700, u32::MAX].map(|every| (value, every))) {
            let voice = Voice { volume: Curve::new(&[(0.0, value), (1.0, value)]), bass: Curve::flat(value), filter: Curve::flat(value) };
            let overlap = Overlap { old: voice, new: voice, repeat: Some((every, value)), ..plan(Kind::Drop, 3000) };
            let mut stage = Stage::new(notes().0, notes().1, overlap);
            stage.play_all(20_000, 441);
            assert!(stage.heard.iter().flatten().all(|sample| sample.abs() <= 1.0), "{value}, {every}");
            assert_eq!(stage.told(), ["entered 2", "switched 2 true"]);
        }
    }

    #[test]
    fn a_running_overlap_goes_on_whatever_is_planned() {
        let run = |disturbed: bool| {
            let mut stage = Stage::new(notes().0, notes().1, plan(Kind::Blend, 9000));
            stage.play(7000);
            if disturbed {
                stage.send(MixCmd::Unqueue);
                stage.send(MixCmd::Overlap(plan(Kind::Echo, 0)));
                stage.send(MixCmd::Crossfade { at: 0, frames: 100 });
                stage.send(MixCmd::Queue(song(3, 40_000, |_| 0.0)));
            }
            stage.play_all(20_000, 64);
            (stage.heard.clone(), stage.told.clone(), stage.done.clone())
        };
        assert_eq!(run(true), run(false));
    }

    #[test]
    fn a_plan_can_be_taken_back_until_it_begins() {
        // also when the end of the old song is already fading
        for at in [100, AT as usize - 100] {
            for cmd in [MixCmd::Unqueue, MixCmd::Crossfade { at: u64::MAX, frames: 0 }] {
                let mut stage = Stage::new(notes().0, notes().1, plan(Kind::Echo, 0));
                stage.play(at);
                stage.send(cmd);
                stage.play_all(9000, 64);
                assert!(stage.told.is_empty());
                assert!(largest_step(&stage.flow) < 0.0144 * 1.5);
                let old = tone(220.0, 0.5);
                assert!((6000..8000).all(|i| stage.left()[i].to_bits() == old(i).to_bits()), "at {at}");
            }
        }
    }

    #[test]
    fn a_cut_that_becomes_a_crossfade_while_it_closes_does_not_click() {
        for before in [239, 120, 10, 1] {
            let mut stage = Stage::new(notes().0, notes().1, plan(Kind::Echo, 0));
            stage.play(AT as usize - before);
            assert!(stage.mixer.current.as_ref().unwrap().closed > 0);
            stage.send(MixCmd::Crossfade { at: 0, frames: 4000 });
            stage.play_all(9000, 64);
            assert_eq!(stage.told(), ["switched 2 true"]);
            let step = largest_step(&stage.flow);
            assert!(step <= 0.0144 * 1.5, "{before} frames before the cut: {step}");
            assert!(stage.is_idle() && stage.done == [1]);
        }
    }

    #[test]
    fn a_cut_that_had_to_wait_repeats_nothing() {
        let mut stage = Stage::empty(RATE, false);
        stage.send(MixCmd::Room(vec![0.0; RATE as usize * 4].into()));
        stage.send(MixCmd::Start(notes().0));
        stage.send(MixCmd::Queue(song(2, 60_000, tone(110.0, 0.25))));
        stage.send(MixCmd::Crossfade { at: AT, frames: 10_000 });
        stage.play(AT as usize + 1);
        // due while song 1 still fades out
        stage.send(MixCmd::Queue(song(3, 60_000, |_| 0.0)));
        stage.send(MixCmd::Overlap(Overlap { at: 3000, ..plan(Kind::Echo, 0) }));
        stage.play_all(30_000, 1);
        assert_eq!(stage.told(), ["switched 2 true", "entered 3", "switched 3 true"]);
        let cut = stage.told[2].0;
        assert!(cut.abs_diff(AT as usize + 10_000) <= 2, "{cut}");
        assert!(stage.left()[cut + 240..].iter().all(|sample| *sample == 0.0));
        assert!(largest_step(&stage.flow) <= 0.0144 * 1.5);
        assert!(stage.is_idle());
    }

    #[test]
    fn four_songs_follow_each_other() {
        let mut stage = Stage::new(notes().0, song(2, 60_000, tone(110.0, 0.25)), plan(Kind::Blend, 9000));
        let mut told = Vec::new();
        for (id, kind) in [(2, Kind::Blend), (3, Kind::Drop), (4, Kind::Echo)] {
            if id > 2 {
                // planned while the song before is still ringing out
                stage.send(MixCmd::Queue(song(id, 60_000, tone(110.0, 0.25))));
                stage.send(MixCmd::Overlap(Overlap { at: 20_000, ..plan(kind, 9000) }));
            }
            while !stage.told().contains(&&format!("switched {id} true")[..]) {
                stage.play(64);
                assert!(stage.heard.len() < 200_000, "{:?}", stage.told);
            }
            told.extend([format!("entered {id}"), format!("switched {id} true")]);
        }
        stage.play_all(20_000, 64);
        assert_eq!(stage.told(), told);
        assert_eq!(stage.done, [1, 2, 3]);
        assert!(stage.is_idle());
    }

    /// A deck that has `there` frames for now, and what feeds it.
    fn slow(id: u64, there: usize) -> (Slot, rtrb::Producer<f32>) {
        let (mut producer, consumer) = rtrb::RingBuffer::new(200_000);
        feed(&mut producer, there);
        (Slot::new(id, consumer, Arc::default(), Arc::default(), 1.0), producer)
    }

    fn feed(ring: &mut rtrb::Producer<f32>, frames: usize) {
        (0..frames * 2).for_each(|_| assert!(ring.push(0.25).is_ok()));
    }

    #[test]
    fn a_slow_network_holds_the_curves_only_while_nothing_sounds() {
        let (old, mut more_old) = slow(1, 6000);
        let (new, mut more_new) = slow(2, 1000);
        let mut stage = Stage::new(old, new, plan(Kind::Blend, 9000));
        let place = |stage: &Stage| stage.mixer.running.as_ref().map(|run| run.place.at);
        stage.play(20_000);
        assert_eq!(place(&stage), Some(1000), "both are dry");
        feed(&mut more_new, 500);
        stage.play(5000);
        assert_eq!(place(&stage), Some(1500), "one goes on");
        feed(&mut more_old, 9000);
        stage.play(2999);
        assert_eq!(stage.told(), ["entered 2"]);
        stage.play(2);
        assert_eq!(stage.told(), ["entered 2", "switched 2 true"]);
        feed(&mut more_new, 20_000);
        stage.play(9000);
        assert_eq!(stage.done, [1]);
        assert!(stage.is_idle());
    }

    #[test]
    fn a_stream_that_broke_off_keeps_no_deck() {
        // the old one gives nothing more and never says that it is finished, the new one ends within the overlap
        let mut stage = Stage::new(slow(1, 6000).0, song(2, 7000, |_| 0.2), plan(Kind::Rise, 9000));
        stage.play_all(30_000, 64);
        assert_eq!(stage.told(), ["entered 2", "switched 2 true", "ended 2"]);
        stage.done.sort_unstable();
        assert_eq!(stage.done, [1, 2]);
        assert!(stage.is_idle());
    }

    #[test]
    fn a_song_that_has_come_in_can_take_over_at_once() {
        for kind in [Kind::Blend, Kind::Rise, Kind::Drop, Kind::Crossfade] {
            let run = |asks: bool| {
                let mut stage = Stage::new(slow(1, 6500).0, notes().1, plan(kind, 9000));
                stage.play(7000);
                if asks {
                    stage.send(MixCmd::TakeOver);
                }
                stage.play_all(30_000, 1);
                stage
            };
            let (stage, undisturbed) = (run(true), run(false));
            assert_eq!(stage.told, [(7000, "entered 2".to_owned()), (7001, "switched 2 true".to_owned())], "{kind:?}");
            assert!(stage.heard == undisturbed.heard, "{kind:?}: the curves go on");
            assert_eq!(stage.done, [1]);
            assert!(stage.is_idle());
        }
        // nothing has come in, or it has taken over already
        for at in [100, 20_000] {
            let mut stage = Stage::new(notes().0, notes().1, plan(Kind::Blend, 9000));
            stage.play(at);
            let told = stage.told.len();
            stage.send(MixCmd::TakeOver);
            stage.play(10);
            assert_eq!(stage.told.len(), told, "at {at}");
        }
    }

    #[test]
    fn a_song_that_has_come_in_can_be_taken_out() {
        let songs = || (song(1, 40_000, tone(220.0, 0.5)), song(2, 90_000, tone(110.0, 0.25)));
        for kind in [Kind::Blend, Kind::Rise, Kind::Drop, Kind::Crossfade] {
            let takeover = AT as usize + plan(kind, LONG).takeover as usize;
            let end = AT as usize + LONG as usize;
            for at in [AT as usize + 1, 5100, 9000, takeover - 1, end - 100].into_iter().filter(|at| *at < takeover) {
                let (old, new) = songs();
                let played = new.played.clone();
                let mut stage = Stage::new(old, new, plan(kind, LONG));
                stage.play(at);
                stage.send(MixCmd::Dismiss);
                stage.play(240);
                stage.send(MixCmd::Queue(song(3, 1000, tone(110.0, 0.25))));
                stage.play_all(45_000 - at, 64);
                assert_eq!(stage.told(), ["entered 2", "switched 3 false", "ended 3"], "{kind:?} at {at}");
                assert_eq!(stage.done, [2, 1, 3]);
                assert!((at as u64 + 240 - AT).abs_diff(played.load(Ordering::Relaxed)) <= 1, "{kind:?} at {at}: it is silent and rests");
                let (sound, old) = (stage.left(), tone(220.0, 0.5));
                assert!((at + 241..40_000).all(|i| sound[i].to_bits() == old(i).to_bits()), "{kind:?} at {at}: its own full sound");
                let step = largest_step(&stage.flow[..40_000]);
                assert!(step <= 0.0144 * 1.5, "{kind:?} at {at}: {step}");
                assert!(stage.is_idle());
            }
        }
    }

    #[test]
    fn taking_a_song_out_stands_every_moment() {
        // nothing has come in, or it has taken over already
        for (at, current) in [(100, 1), (20_000, 2)] {
            let mut stage = Stage::new(notes().0, notes().1, plan(Kind::Blend, 9000));
            stage.play(at);
            stage.send(MixCmd::Dismiss);
            stage.play(1000);
            assert_eq!(stage.mixer.current.as_ref().unwrap().id, current);
            assert_eq!(stage.mixer.queued.is_some(), at == 100);
        }
        // its stream gave nothing more
        let mut stage = Stage::new(notes().0, slow(2, 1000).0, plan(Kind::Blend, 9000));
        stage.play(7000);
        stage.send(MixCmd::Dismiss);
        stage.play(1);
        assert_eq!(stage.done, [2]);
        stage.play(300);
        assert!(stage.is_idle());
        // the current one ends while it is taken out
        for next in [false, true] {
            let mut stage = Stage::new(song(1, 6000, tone(220.0, 0.5)), notes().1, plan(Kind::Blend, 9000));
            stage.play(5900);
            stage.send(MixCmd::Dismiss);
            if next {
                stage.send(MixCmd::Queue(song(3, 1000, |_| 0.2)));
            }
            stage.play_all(3000, 64);
            assert_eq!(stage.told()[1..], if next { vec!["switched 3 false", "ended 3"] } else { vec!["ended 1"] });
            stage.done.sort_unstable();
            assert_eq!(stage.done, if next { vec![1, 2, 3] } else { vec![1, 2] });
            if next {
                // the last frames of the one that is taken out are under it
                assert!(stage.left()[6000..6999].iter().all(|sample| (sample - 0.2).abs() < 0.15) && stage.left()[6200..6999].iter().all(|sample| *sample == 0.2));
            }
            assert!(stage.is_idle());
        }
        // a pause in between: the rest of it is heard after that
        let mut stage = Stage::new(notes().0, notes().1, plan(Kind::Rise, 9000));
        stage.play(8000);
        stage.send(MixCmd::Pause(true));
        stage.play(1000);
        stage.send(MixCmd::Dismiss);
        stage.play(1000);
        stage.send(MixCmd::Pause(false));
        stage.play(1000);
        assert!(largest_step(&stage.left()) <= 0.0144 * 1.5, "{}", largest_step(&stage.left()));
        assert!(stage.is_idle() && stage.done == [2]);
    }

    #[test]
    fn a_second_room_comes_back() {
        let mut stage = Stage::new(notes().0, notes().1, plan(Kind::Echo, 0));
        stage.send(MixCmd::Room(vec![0.0; 10].into()));
        stage.play(10);
        assert_eq!(stage.told(), ["unused 10"]);
    }

    #[test]
    fn an_output_gets_its_room_once_and_written_to() {
        let (mut output, mut listener) = Output::to_a_listener(RATE);
        output.furnish();
        output.furnish();
        let rooms: Vec<_> = std::iter::from_fn(|| listener.0.cmds.pop().ok()).filter_map(|cmd| if let MixCmd::Room(room) = cmd { Some(room) } else { None }).collect();
        assert_eq!(rooms.iter().map(|room| room.len()).collect::<Vec<_>>(), [RATE as usize * 4], "two seconds of stereo");
        // from the system zeros come without memory behind them
        assert!(rooms[0].iter().all(|sample| *sample != 0.0));
    }

    const RATES: [u32; 4] = [44_100, 48_000, 96_000, 384_000];

    /// What the limiter holds back at `rate`.
    fn delay(rate: u32) -> usize {
        (rate as usize / 500).min(512) - 1
    }

    /// A deck with a tone of 1000 Hz plays for 3000 frames at `rate`.
    fn playing(rate: u32) -> Stage {
        let mut stage = Stage::empty(rate, false);
        stage.send(MixCmd::Start(deck(1, 20_000, tone(1000.0 * RATE as f32 / rate as f32, 0.3))));
        stage.play(3000);
        stage
    }

    /// The largest step of that tone, also while it fades.
    fn step_of_the_tone(rate: u32) -> f32 {
        largest_step(&playing(rate).left()) + PAUSE_RAMP
    }

    fn assert_fades_to_its_end(stops: impl Fn(&mut Stage)) {
        let mut clicks = Vec::new();
        // a cut where the tone is near zero would not be noticed
        for (rate, later) in RATES.into_iter().flat_map(|rate| [0, 1, 2, 3].map(|part| (rate, rate as usize * part / 8000))) {
            let mut stage = playing(rate);
            stage.play(later);
            let from = stage.heard.len();
            stops(&mut stage);
            stage.play(5000);
            let left: Vec<f32> = stage.heard[from - 1..].iter().map(|frame| frame[0]).collect();
            if largest_step(&left) > step_of_the_tone(rate) {
                clicks.push((rate, largest_step(&left)));
            }
            let envelope: Vec<f32> = left[1..].chunks(rate as usize / 1000).map(|part| part.iter().fold(0.0, |most: f32, sample| most.max(sample.abs()))).collect();
            // at 44.1 kHz not every period has a sample at its peak
            assert!(envelope.windows(2).all(|pair| pair[1] <= pair[0] + 1e-3), "{rate}: {envelope:?}");
            assert!(left[1 + HUSH_FRAMES as usize..].iter().all(|sample| *sample == 0.0), "{rate}");
        }
        assert!(clicks.is_empty(), "{clicks:?}");
    }

    #[test]
    fn a_pause_fades_to_its_end() {
        assert_fades_to_its_end(|stage| stage.send(MixCmd::Pause(true)));
        assert_fades_to_its_end(|stage| stage.send(MixCmd::Hush));
    }

    #[test]
    fn a_closed_gate_fades_to_its_end() {
        assert_fades_to_its_end(|stage| stage.mixer.gate.store(false, Ordering::Relaxed));
    }

    #[test]
    fn nothing_of_the_pause_is_left_for_play() {
        for rate in RATES {
            let mut stage = playing(rate);
            stage.send(MixCmd::Pause(true));
            stage.play(1000);
            stage.send(MixCmd::Pause(false));
            stage.play(1000);
            assert!(stage.heard[4000..4000 + delay(rate)].iter().all(|frame| *frame == [0.0; 2]), "a rest at {rate}");
        }
    }

    #[test]
    fn the_limiter_takes_no_song() {
        for (rate, is_hush) in RATES.into_iter().flat_map(|rate| [(rate, false), (rate, true)]) {
            // Play comes when the fade is just over, while the limiter empties itself, and later
            for pause in [481, 482, 600, 991, 992, 993, 5000] {
                let mut stage = playing(rate);
                stage.send(if is_hush { MixCmd::Hush } else { MixCmd::Pause(true) });
                stage.play(481);
                let played = |stage: &Stage| stage.mixer.current.as_ref().unwrap().played.load(Ordering::Relaxed);
                let faded = played(&stage);
                assert!((3479..=3480).contains(&faded), "{faded} at {rate}");
                stage.play(pause - 481);
                assert_eq!(played(&stage), faded, "{pause} at {rate}, hush {is_hush}");
                if is_hush && pause < HUSH_FRAMES as usize {
                    continue;
                }
                stage.send(MixCmd::Pause(false));
                stage.play(2000);
                assert_eq!(played(&stage), faded + 2000, "{pause} at {rate}, hush {is_hush}");
                let left: Vec<f32> = stage.heard.iter().map(|frame| frame[0]).collect();
                assert!(largest_step(&left) <= step_of_the_tone(rate), "a click of {} at {rate}, {pause}", largest_step(&left));
            }
        }
    }

    #[test]
    fn a_planned_start_does_not_wait_for_the_limiter() {
        for at in [3001, 3100, 3511, 3512, 4000] {
            let mut stage = playing(384_000);
            for cmd in [MixCmd::Pause(true), MixCmd::Start(deck(2, 9000, |_| 0.25)), MixCmd::ResumeAt(at)] {
                stage.send(cmd);
            }
            stage.play(5000);
            assert_eq!(stage.mixer.current.as_ref().unwrap().played.load(Ordering::Relaxed), 8000 - at);
        }
    }

    #[test]
    fn a_hush_after_a_pause_waits_for_what_the_limiter_holds() {
        let mut stage = playing(384_000);
        stage.send(MixCmd::Pause(true));
        stage.play(500);
        stage.send(MixCmd::Hush);
        stage.send(MixCmd::Clear);
        stage.play(490);
        stage.play(10);
        assert!(stage.done.is_empty());
        stage.play(1);
        assert_eq!(stage.done, [1]);
    }

    /// An equalizer that is on, with these gains.
    fn equalizer(gains: [f32; crate::eq::NUM_BANDS]) -> crate::eq::EqSettings {
        let mut settings = crate::eq::EqSettings { enabled: true, ..Default::default() };
        settings.apply_gains(&gains);
        settings
    }

    /// A deck with a tone of `hz` has played for a while.
    fn equalized(rate: u32, hz: f32, settings: crate::eq::EqSettings) -> Stage {
        let mut stage = Stage::with(rate, settings);
        stage.send(MixCmd::Start(deck(1, 60_000, tone(hz * RATE as f32 / rate as f32, 0.3))));
        stage.play(30_000);
        stage
    }

    fn played(stage: &Stage) -> u64 {
        stage.mixer.current.as_ref().unwrap().played.load(Ordering::Relaxed)
    }

    #[test]
    fn the_equalizer_rings_out_in_a_pause() {
        let usual = equalizer([6.0, 4.0, 2.0, 0.0, -2.0, -1.0, 1.0, 3.0, 4.5, 5.5]);
        let most = equalizer([15.0, 15.0, 15.0, 15.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]);
        let loudest = crate::eq::EqSettings { auto_headroom: false, ..most.clone() };
        let mut cuts = Vec::new();
        for (name, settings) in [("usual", usual), ("most bass", most), ("most bass at full level", loudest)] {
            for (rate, hz) in RATES.into_iter().flat_map(|rate| [(rate, 50.0), (rate, 1000.0)]) {
                let mut cut = 0.0f32;
                // a cut where the tone is near zero would not be noticed
                for part in 0..4 {
                    let mut stage = equalized(rate, hz, settings.clone());
                    stage.play((rate as f32 / hz) as usize * part / 8);
                    let from = stage.heard.len();
                    stage.send(MixCmd::Pause(true));
                    stage.play(481);
                    let faded = played(&stage);
                    stage.play(rate as usize / 4);
                    assert_eq!(played(&stage), faded, "{name}, {hz} Hz at {rate}");
                    assert_eq!(stage.heard[stage.heard.len() - 1], [0.0; 2], "{name}, {hz} Hz at {rate}");
                    let left: Vec<f32> = stage.heard[from..].iter().map(|frame| frame[0]).collect();
                    let last = left.iter().rposition(|sample| *sample != 0.0).unwrap();
                    cut = cut.max(left[last].abs());
                    stage.send(MixCmd::Pause(false));
                    stage.play(1000);
                    assert_eq!(played(&stage), faded + 1000, "{name}, {hz} Hz at {rate}");
                }
                if cut > 1e-4 {
                    cuts.push((name, rate, hz, cut));
                }
            }
        }
        assert!(cuts.is_empty(), "{cuts:?}");
    }

    #[test]
    fn the_meters_stand_still_while_the_equalizer_rings() {
        let mut stage = equalized(RATE, 50.0, equalizer([6.0, 4.0, 2.0, 0.0, -2.0, -1.0, 1.0, 3.0, 4.5, 5.5]));
        stage.send(MixCmd::Pause(true));
        stage.play(481 + DELAY);
        let meters = stage.eq.spectrum();
        stage.play(20_000);
        assert_eq!(stage.eq.spectrum(), meters);
    }

    #[test]
    fn a_filter_that_rings_for_long_is_silent_after_a_quarter_of_a_second() {
        let mut settings = equalizer([0.0; crate::eq::NUM_BANDS]);
        settings.bands[1] = crate::eq::Band { gain_db: 15.0, freq: 30.0, q: 10.0, ..settings.bands[1] };
        for rate in RATES {
            let mut stage = equalized(rate, 30.0, settings.clone());
            stage.send(MixCmd::Pause(true));
            stage.play(481);
            let faded = played(&stage);
            stage.play(rate as usize);
            let end = 30_000 + 480 + rate as usize / 4;
            let last = stage.heard.iter().rposition(|frame| *frame != [0.0; 2]).unwrap() + 1;
            assert!(last.abs_diff(end) <= 1, "{last}, not {end} at {rate}");
            assert_eq!(played(&stage), faded);
        }
    }

    #[test]
    fn what_follows_a_hush_does_not_wait_for_the_equalizer_or_cut_it_off() {
        for rate in RATES {
            let mut stage = equalized(rate, 50.0, equalizer([6.0, 4.0, 2.0, 0.0, -2.0, -1.0, 1.0, 3.0, 4.5, 5.5]));
            let step = largest_step(&stage.left()) + PAUSE_RAMP;
            for cmd in [MixCmd::Hush, MixCmd::Clear, MixCmd::Start(deck(2, 60_000, |_| 0.0)), MixCmd::Pause(false)] {
                stage.send(cmd);
            }
            stage.play(HUSH_FRAMES as usize);
            assert!(stage.done.is_empty());
            stage.play(20_000);
            assert!(stage.done == [1] && played(&stage) == 20_000, "at {rate}");
            assert!(largest_step(&stage.left()) <= step, "a click of {} at {rate}", largest_step(&stage.left()));
        }
    }

    #[test]
    fn what_follows_a_hush_comes_after_the_last_sound() {
        for rate in [44_100, 384_000] {
            let mut stage = Stage::empty(rate, false);
            stage.send(MixCmd::Start(deck(1, 9000, |_| 0.5)));
            stage.play(3000);
            for cmd in [MixCmd::Hush, MixCmd::Clear, MixCmd::Start(deck(2, 9000, |_| 0.0))] {
                stage.send(cmd);
            }
            stage.play(HUSH_FRAMES as usize - 1);
            assert_eq!(stage.mixer.current.as_ref().unwrap().id, 1);
            stage.play(1);
            stage.play(100);
            assert_eq!(stage.done, [1]);
            let after = stage.heard.len();
            stage.send(MixCmd::Pause(false));
            stage.play(2000);
            let steps = stage.heard[2000..].windows(2).map(|pair| (pair[1][0] - pair[0][0]).abs());
            assert!(steps.fold(0.0, f32::max) < 0.51 * PAUSE_RAMP, "a click at {rate}");
            assert!(stage.heard[after..].iter().all(|frame| *frame == [0.0; 2]), "a rest at {rate}");
        }
    }

    #[test]
    fn a_hush_does_not_wait_where_nothing_can_be_heard() {
        let playing = || {
            let mut stage = Stage::empty(RATE, false);
            stage.send(MixCmd::Start(deck(1, 9000, |_| 0.5)));
            stage.play(1000);
            stage
        };
        // paused before
        let mut stage = playing();
        stage.send(MixCmd::Pause(true));
        stage.play(1000);
        stage.send(MixCmd::Hush);
        stage.send(MixCmd::Clear);
        stage.play(0);
        assert_eq!(stage.done, [1]);

        // twice, as when one preview takes the place of another
        let mut stage = playing();
        for cmd in [MixCmd::Hush, MixCmd::Clear, MixCmd::Hush, MixCmd::Clear, MixCmd::Start(deck(2, 9000, |_| 0.5))] {
            stage.send(cmd);
        }
        stage.play(HUSH_FRAMES as usize);
        assert!(stage.done.is_empty());
        stage.play(0);
        assert!(stage.done == [1] && stage.mixer.current.as_ref().is_some_and(|slot| slot.id == 2));

        // the output is not routed any more
        let mut stage = playing();
        stage.mixer.gate.store(false, Ordering::Relaxed);
        stage.send(MixCmd::Hush);
        stage.send(MixCmd::Clear);
        stage.play(HUSH_FRAMES as usize);
        stage.play(0);
        assert_eq!(stage.done, [1]);

        // the output takes no frames
        let mut stage = playing();
        stage.send(MixCmd::Hush);
        stage.send(MixCmd::Clear);
        stage.play(0);
        assert!(stage.done.is_empty());
        stage.play(0);
        assert_eq!(stage.done, [1]);
    }

    #[test]
    fn a_planned_start_before_a_hush_is_off_and_one_behind_it_is_on_time() {
        let mut stage = Stage::empty(RATE, false);
        for cmd in [MixCmd::Pause(true), MixCmd::Start(deck(1, 9000, |_| 0.5)), MixCmd::ResumeAt(3000)] {
            stage.send(cmd);
        }
        stage.play(1000);
        stage.send(MixCmd::Hush);
        stage.play(5000);
        assert!(stage.heard[1000..].iter().all(|frame| *frame == [0.0; 2]));

        // in time, and when the frame is over before the hush is
        for (at, begins) in [(3000, 3000), (1500, 2000)] {
            let mut stage = Stage::empty(RATE, false);
            stage.send(MixCmd::Start(deck(1, 9000, |_| 0.5)));
            stage.play(1000);
            for cmd in [MixCmd::Hush, MixCmd::Clear, MixCmd::Start(deck(2, 9000, |_| 0.25)), MixCmd::ResumeAt(at)] {
                stage.send(cmd);
            }
            stage.play(1000);
            for _ in 0..10 {
                stage.play(200);
            }
            let first = stage.heard.iter().rposition(|frame| *frame == [0.0; 2]).unwrap() + 1;
            assert_eq!(first, begins + DELAY);
            assert_eq!(stage.mixer.current.as_ref().unwrap().played.load(Ordering::Relaxed), 4000 - begins as u64);
        }
    }

    /// A tone that has played for a while, and then a pause over so many frames.
    fn falling_asleep(frames: u32) -> Stage {
        let mut stage = playing(RATE);
        stage.send(MixCmd::PauseOver { frames });
        stage
    }

    #[test]
    fn a_long_fade_ends_in_a_pause() {
        for (rate, frames) in RATES.into_iter().flat_map(|rate| [(rate, 100), (rate, 480), (rate, 12_000)]) {
            let mut stage = playing(rate);
            stage.send(MixCmd::PauseOver { frames });
            stage.play(1);
            // asked for twice, it still ends when it was to
            stage.send(MixCmd::PauseOver { frames });
            stage.play(15_999);
            let left: Vec<f32> = stage.heard.iter().map(|frame| frame[0]).collect();
            assert!(largest_step(&left) <= step_of_the_tone(rate), "a step of {} at {rate}, {frames}", largest_step(&left));
            let end = 3000 + frames.max(PAUSE_FRAMES) as usize;
            if frames == 12_000 {
                for (share, wanted) in [(0.25, 0.225), (0.5, 0.15), (0.75, 0.075)] {
                    let from = 3000 + (12_000.0 * share) as usize + delay(rate);
                    let found = left[from..from + rate as usize / 500].iter().fold(0.0, |most: f32, sample| most.max(sample.abs()));
                    assert!((found - wanted).abs() < 0.01, "{found} after {share} at {rate}");
                }
            }
            assert!(left[end + HELD_BACK as usize..].iter().all(|sample| *sample == 0.0), "{rate}, {frames}");
            assert!(played(&stage).abs_diff(end as u64) <= 1, "{} at {rate}, {frames}", played(&stage));
            assert_eq!(stage.told(), ["faded"], "{rate}, {frames}");

            let stopped = played(&stage);
            stage.send(MixCmd::Pause(false));
            stage.play(1500);
            assert_eq!(played(&stage), stopped + 1500, "{rate}, {frames}");
            let loudest = stage.heard[20_000..].iter().fold(0.0, |most: f32, frame| most.max(frame[0].abs()));
            assert!((loudest - 0.3).abs() < 1e-2, "{loudest}: as loud as before");
        }
    }

    #[test]
    fn a_long_fade_rings_out_like_a_pause() {
        let mut stage = equalized(RATE, 50.0, equalizer([6.0, 4.0, 2.0, 0.0, -2.0, -1.0, 1.0, 3.0, 4.5, 5.5]));
        stage.send(MixCmd::PauseOver { frames: 600 });
        stage.play(601 + DELAY);
        let faded = played(&stage);
        assert!(stage.heard.last().unwrap()[0].abs() > INAUDIBLE, "the filters still ring");
        stage.play(RATE as usize / 4);
        let last = stage.heard.iter().rfind(|frame| **frame != [0.0; 2]).unwrap();
        assert!(last[0].abs() < 1e-4 && *stage.heard.last().unwrap() == [0.0; 2], "{last:?}");
        assert!(played(&stage) == faded && faded.abs_diff(30_600) <= 1);
    }

    #[test]
    fn play_during_a_long_fade_is_loud_again() {
        for later in [1, 100, 6000, 11_999] {
            let mut stage = falling_asleep(12_000);
            stage.play(later);
            stage.send(MixCmd::Pause(false));
            stage.play(16_000 - later);
            let left = stage.left();
            assert!(largest_step(&left) <= step_of_the_tone(RATE), "{later}: a click");
            assert_eq!(played(&stage), 19_000, "{later}: it does not pause");
            let loudest = left[3000 + later + PAUSE_FRAMES as usize..].iter().take(500).fold(0.0, |most: f32, sample| most.max(sample.abs()));
            assert!((loudest - 0.3).abs() < 1e-3, "{later}: {loudest}");
            assert!(stage.told().is_empty(), "{later}");
        }
    }

    #[test]
    fn a_pause_during_a_long_fade_is_a_quick_one() {
        for cmd in [|| MixCmd::Pause(true), || MixCmd::Hush, || MixCmd::ResumeAt(u64::MAX)] {
            let mut stage = falling_asleep(12_000);
            stage.play(6000);
            stage.send(cmd());
            stage.play(3000);
            // half of the volume is gone already
            assert!(played(&stage).abs_diff(9000 + 240) <= 2, "{}", played(&stage));
            stage.play(12_000);
            assert!(stage.told().is_empty() && *stage.heard.last().unwrap() == [0.0; 2]);
            assert!(largest_step(&stage.left()) <= step_of_the_tone(RATE));
        }
    }

    #[test]
    fn a_new_song_after_a_long_fade_has_its_volume() {
        let has_its_volume = |stage: &Stage, from: usize| {
            assert_eq!(played(stage), 20_000);
            let from = from + PAUSE_FRAMES as usize + 100;
            assert!(stage.left()[from..].iter().all(|sample| (sample - 0.25).abs() < 1e-3), "from {from}");
        };
        for later in [6000, 13_000] {
            let mut stage = falling_asleep(12_000);
            stage.play(later);
            stage.send(MixCmd::Pause(false));
            stage.send(MixCmd::Start(deck(2, 40_000, |_| 0.25)));
            stage.play(20_000);
            has_its_volume(&stage, 3000 + later);
        }
        // as after a seek
        let mut stage = falling_asleep(12_000);
        stage.play(6000);
        stage.send(MixCmd::Start(deck(2, 40_000, |_| 0.25)));
        stage.play(20_000);
        assert!(stage.told().is_empty());
        has_its_volume(&stage, 9000);
    }

    #[test]
    fn a_crossfade_goes_on_under_a_long_fade() {
        for kind in [None, Some(Kind::Blend), Some(Kind::Drop)] {
            let stage = |fades: bool| {
                let mut stage = Stage::new(notes().0, notes().1, plan(kind.unwrap_or(Kind::Fade), 10_000));
                if kind.is_none() {
                    stage.send(MixCmd::Crossfade { at: AT, frames: 10_000 });
                }
                stage.play(4000);
                if fades {
                    stage.send(MixCmd::PauseOver { frames: 20_000 });
                }
                stage.play(30_000);
                stage
            };
            let (whole, faded) = (stage(false), stage(true));
            for at in (4000..24_000).step_by(100) {
                let share = 1.0 - (at - 4000) as f32 / 20_000.0;
                let (is, wanted) = (faded.left()[at], whole.left()[at] * share);
                assert!((is - wanted).abs() < 1e-3, "{kind:?}: {is}, not {wanted} at {at}");
            }
            assert!(faded.left()[24_000 + HELD_BACK as usize..].iter().all(|sample| *sample == 0.0));
            assert_eq!(faded.told()[..whole.told().len()], whole.told()[..], "{kind:?}");
            assert_eq!(faded.told().last(), Some(&"faded"));
        }
    }

    #[test]
    fn a_long_fade_leaves_paused_music_as_it_is() {
        let mut stage = playing(RATE);
        stage.send(MixCmd::Pause(true));
        stage.play(1000);
        let stopped = played(&stage);
        stage.send(MixCmd::PauseOver { frames: 3000 });
        stage.play(5000);
        assert_eq!((played(&stage), stage.told().len()), (stopped, 0));
        stage.send(MixCmd::Pause(false));
        stage.play(5000);
        assert_eq!((played(&stage), stage.told().len()), (stopped + 5000, 0), "nothing of the fade is left");
    }

    #[test]
    fn a_hush_keeps_room_for_commands() {
        let (mut output, mut listener) = Output::to_a_listener(RATE);
        output.send(MixCmd::Start(deck(1, 9000, |_| 0.5)));
        listener.hear(1000);
        output.send(MixCmd::Hush);
        output.send(MixCmd::Clear);
        listener.hear(1);
        for sent in 1..=500 {
            assert!(output.cmds.push(MixCmd::Level { id: 1, level: 1.0 }).is_ok(), "{sent}");
            listener.hear(1);
            assert_eq!(listener.0.current.is_some(), sent < ROOM, "{sent}");
        }
        // even if as many as ever come before the next callback
        output.send(MixCmd::Start(deck(2, 9000, |_| 0.5)));
        output.send(MixCmd::Pause(false));
        listener.hear(1000);
        output.send(MixCmd::Hush);
        listener.hear(1);
        for _ in 0..2 {
            assert!((0..ROOM).all(|_| output.cmds.push(MixCmd::Level { id: 2, level: 1.0 }).is_ok()));
            listener.hear(1);
        }
    }

    #[test]
    fn no_order_of_commands_loses_a_deck() {
        let mut seed = 1u64;
        let mut random = |below: u64| {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            (seed >> 33) % below
        };
        for _ in 0..60 {
            let mut stage = Stage::empty(RATE, false);
            stage.send(MixCmd::Room(vec![0.0; 3000].into()));
            let mut sent = 0;
            for _ in 0..150 {
                let cmd = match random(13) {
                    kind @ 0..=2 => {
                        sent += 1;
                        let slot = deck(sent, 1 + random(3000) as usize, |_| 0.5);
                        if random(4) > 0 {
                            slot.finished.finish();
                        }
                        if kind == 0 { MixCmd::Start(slot) } else { MixCmd::Queue(slot) }
                    }
                    3 | 4 => {
                        let frames = [0, 1, 100, 240, 2000][random(5) as usize];
                        MixCmd::Overlap(Overlap { at: random(2500), takeover: random(2500) as u32, ..plan(KINDS[random(5) as usize], frames) })
                    }
                    5 => MixCmd::Crossfade { at: random(2500), frames: random(1000) as u32 },
                    6 => MixCmd::Unqueue,
                    7 => MixCmd::Pause(random(3) == 0),
                    8 => MixCmd::TakeOver,
                    9 => MixCmd::Dismiss,
                    10 => MixCmd::Hush,
                    11 => MixCmd::PauseOver { frames: random(4000) as u32 },
                    _ if random(4) == 0 => MixCmd::Clear,
                    _ => MixCmd::Level { id: sent, level: 0.5 },
                };
                stage.send(cmd);
                stage.play(random(900) as usize);
            }
            assert!(stage.heard.iter().flatten().all(|sample| sample.abs() <= 1.0));
            stage.send(MixCmd::Clear);
            // a hush may still last
            stage.play(HUSH_FRAMES as usize);
            stage.play(1);
            stage.done.sort_unstable();
            assert_eq!(stage.done, (1..=sent).collect::<Vec<_>>());
        }
    }

    #[test]
    fn the_callback_neither_allocates_nor_frees() {
        use crate::app::test_app::{allocations, freed};
        for kind in KINDS {
            for (breaks_off, then) in [(false, None), (true, None), (false, Some(MixCmd::TakeOver)), (false, Some(MixCmd::Dismiss))] {
                let mut then = then;
                let mut stage = Stage::new(notes().0, notes().1, plan(kind, 9000));
                stage.send(MixCmd::Room(vec![0.0; 10].into()));
                let mut third = Some(notes().0);
                let before = (allocations(), freed());
                for callback in 0..30 {
                    let snap = stage.mixer.begin(1 + callback, 0, 1024);
                    if breaks_off && callback == 10 {
                        let _ = stage.cmds.push(MixCmd::Start(third.take().unwrap()));
                    }
                    if let Some(cmd) = then.take_if(|_| callback == 6) {
                        let _ = stage.cmds.push(cmd);
                    }
                    if !breaks_off && callback == 12 {
                        let _ = stage.cmds.push(MixCmd::PauseOver { frames: 9000 });
                    }
                    if breaks_off && callback == 20 {
                        let _ = stage.cmds.push(MixCmd::Hush);
                        let _ = stage.cmds.push(MixCmd::Clear);
                    }
                    stage.mixer.commands();
                    for _ in 0..1024 {
                        std::hint::black_box(stage.mixer.frame());
                    }
                    stage.mixer.publish();
                    stage.mixer.end(snap);
                }
                assert_eq!((allocations(), freed()), before, "{kind:?}");
            }
        }
    }

    #[test]
    #[ignore = "measures, in a release build: --nocapture"]
    fn how_long_a_callback_takes() {
        const FRAMES: usize = 1024;
        let rate = 192_000;
        for is_equalized in [false, true] {
            for kind in [None, Some(Kind::Rise), Some(Kind::Drop)] {
                let mut stage = Stage::empty(rate, is_equalized);
                stage.send(MixCmd::Start(song(1, 400_000, noise(0.9))));
                if let Some(kind) = kind {
                    stage.send(MixCmd::Room(vec![0.0; rate as usize * 4].into()));
                    stage.send(MixCmd::Queue(song(2, 400_000, noise(0.8))));
                    stage.send(MixCmd::Overlap(Overlap { at: 0, repeat: Some((90_000, 0.3)), ..plan(kind, 300_000) }));
                }
                let mut times: Vec<f64> = (0..280)
                    .map(|_| {
                        stage.mixer.commands();
                        let began = Instant::now();
                        for _ in 0..FRAMES {
                            std::hint::black_box(stage.mixer.frame());
                        }
                        began.elapsed().as_secs_f64() * 1e6
                    })
                    .collect();
                times.sort_by(f64::total_cmp);
                let whole = FRAMES as f64 / f64::from(rate) * 1e6;
                println!("equalizer {is_equalized}, {kind:?}: median {:.0} us, slowest {:.0} us of {whole:.0}", times[140], times[279]);
            }
        }
    }
}
