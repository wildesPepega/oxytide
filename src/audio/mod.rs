//! Audio playback engine.
//!
//! A track plays on a "deck": its stream is downloaded in a small window (`stream`), decoded on a
//! thread of its own into a ring buffer about a second long (`decode`), and mixed by the output
//! callback (`output`). Playback starts with the first decoded frames instead of the whole file,
//! the next track is prepared on its own deck while the current one plays, and a seek starts a new
//! deck at that point. This thread drives all of it from the UI's commands.
//!
//! The output runs at the rate the sound server plays at, and at a song's own rate when the server
//! takes that (see `server`): a song is converted at most once, and not at all where it can be
//! avoided. Songs that follow without a crossfade at another rate get the output opened again.

mod decode;
#[cfg(test)]
mod mix_tests;
mod output;
#[cfg(target_os = "linux")]
mod server;
mod stream;
mod stretch;
mod voice;

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::Result;
use cpal::traits::{DeviceTrait, HostTrait};

use crate::eq::EqShared;
use crate::manifest::Source;
use crate::model::Track;
use crate::transition::{self, Follow, Kind, Mix, Tempo, Transition, TransitionMode};
#[cfg(test)]
pub use decode::decode_some;
pub use decode::{measure, read_all, Halt};

/// Open a connection to where a track's bytes come from (see `stream::warm`).
pub fn warm(source: &Source) {
    match source {
        Source::File(url) => stream::warm(url),
        Source::Segments { init, .. } => stream::warm(init),
        Source::Local(_) => {}
    }
}
#[cfg(test)]
pub use decode::tests::{burst as test_burst, burst_in_fragments as test_burst_in_fragments, flac_of as test_flac, he_aac as test_he_aac, mp4 as test_mp4, padded as test_padded, pieces as test_pieces, wav as test_wav};
#[cfg(test)]
pub use stream::tests::{break_off as test_broken_server, hush as test_silent_server, serve as test_server, NOBODY as TEST_NOBODY};
use decode::Feed;
pub use output::epoch;
use output::{ClockSnap, MixCmd, MixEv, Output, Overlap, Slot};
use stream::{FED, HUNGRY};

/// How loud a song is mastered (from TIDAL), for volume normalization.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Loudness {
    /// `ReplayGain`: how much to change the level so songs sound equally loud (dB).
    pub gain_db: f32,
    /// The loudest sample (1.0 = full scale); the gain never pushes it past that.
    pub peak: f32,
    /// The same for the whole album (gain, peak), when TIDAL has it.
    pub album: Option<(f32, f32)>,
}

/// Which loudness songs are brought to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Normalize {
    /// As mastered.
    Off,
    /// Every song about equally loud.
    Track,
    /// Every album about equally loud; its songs keep their differences.
    Album,
}

impl Loudness {
    pub fn from_stream(info: &crate::model::StreamInfo) -> Option<Self> {
        let peak_of = |p: Option<f32>| p.filter(|p| p.is_finite() && *p > 0.0).unwrap_or(1.0);
        let gain_db = info.replay_gain.filter(|g| g.is_finite())?;
        let album = info.album_replay_gain.filter(|g| g.is_finite()).map(|g| (g, peak_of(info.album_peak)));
        Some(Self { gain_db, peak: peak_of(info.peak), album })
    }

    /// The factor for the volume: the gain, limited so the peak does not clip. By album, a song
    /// without album data takes its own.
    pub fn factor(self, normalize: Normalize) -> f32 {
        let (gain_db, peak) = match normalize {
            Normalize::Off => return 1.0,
            Normalize::Track => (self.gain_db, self.peak),
            Normalize::Album => self.album.unwrap_or((self.gain_db, self.peak)),
        };
        let gain = 10f32.powf(gain_db.clamp(-24.0, 12.0) / 20.0);
        let ceiling = if peak > 0.0 { 1.0 / peak } else { 1.0 };
        gain.min(ceiling).clamp(0.05, 4.0)
    }
}

/// One of the two songs of a preview: the fields that `AudioCmd::Preload` has for a song.
pub struct Heard {
    pub source: Source,
    pub codec: Option<String>,
    pub track: Box<Track>,
    pub quality: String,
    pub loudness: Option<Loudness>,
}

/// Seconds played before and after the overlap.
pub const AROUND: f64 = 8.0;

#[expect(clippy::large_enum_variant, reason = "only a few of them are ever on their way")]
pub enum AudioCmd {
    /// Play a track now (replaces whatever is playing).
    Load {
        source: Source,
        codec: Option<String>,
        track: Box<Track>,
        play: bool,
        quality: String,
        /// Begin this many seconds into the song (0: at the start).
        start_at: f64,
        loudness: Option<Loudness>,
    },
    /// Get the next track ready; the engine switches to it on its own.
    Preload {
        source: Source,
        codec: Option<String>,
        track: Box<Track>,
        quality: String,
        loudness: Option<Loudness>,
        follow: Follow,
    },
    /// The same next song with another transition. Does nothing if another song waits.
    Refollow { track_id: u64, follow: Follow },
    /// Make songs or albums about equally loud (`ReplayGain`), or play them as mastered.
    SetNormalize(Normalize),
    ClearPreload,
    /// Silence whatever plays right now (a skip is under way) without closing the device.
    Halt,
    SetTransition(Transition),
    Pause,
    Toggle,
    /// Pause at the end of a slow fade, told with `Paused(true)` once it is silent. If the song ends before that and
    /// the next one is not in the mixer, that does not begin: it ends with `Ended`. What starts, seeks or pauses ends
    /// the fade.
    FadeOut(Duration),
    /// Go on at full volume, if a `FadeOut` is under way.
    EndFade,
    Stop,
    Seek(f64),
    /// Play from `pos` (s) so that it is heard at `at`: a start on an exact frame (jams).
    StartAt { at: Instant, pos: f64 },
    SetVolume(f32),
    ListDevices,
    SetDevice(String),
    /// Play how `old` goes over into `new`, and then put back what is loaded now, paused.
    Audition { old: Heard, new: Heard, mix: Mix },
    EndAudition,
}

pub enum AudioEv {
    Devices(Vec<OutputDevice>),
    Started {
        track: Box<Track>,
        duration: f64,
        quality: String,
        /// The engine moved on to the preloaded track by itself.
        auto: bool,
        /// Length of the crossfade or the mix into this track in seconds (0: a cut).
        fade: f32,
        /// Whether it is playing (not paused) right now: what the engine really did.
        playing: bool,
        /// Where in the song it began (0 unless a song is picked up again), or was when it took over in a mix.
        start: f64,
        /// The stream: its codec, sample rate, channels, bits per sample (lossless only) and loudness.
        codec: Option<String>,
        rate: u32,
        channels: u16,
        bits: Option<u32>,
        /// Of HE-AAC only the core is decoded.
        decoded_rate: u32,
        loudness: Option<Loudness>,
        /// The output: its rate and sample format ("f32", "i16", …).
        out_rate: u32,
        out_format: String,
    },
    Progress {
        position: f64,
        duration: f64,
    },
    Paused(bool),
    /// Before every `Progress` while playing: its `position` is heard at `audible_at`.
    Timing { position: f64, audible_at: Instant },
    /// While the current track waits paused: how much of it is buffered (s), and whether all of it.
    Buffered { track_id: u64, secs: f64, complete: bool },
    /// How loud a song is from the second `from` on (see `envelope`), as its decoder reads it: ahead of what
    /// is heard, and for the next song before that plays.
    Envelope { track_id: u64, from: f64, values: Vec<u8> },
    /// Whether the streams that play are far enough ahead for others to load something too; true until told.
    /// `ran_short`: one of them had been ahead and no longer is. A stream that has only begun, as after every
    /// seek, says nothing about the connection.
    Fed { is_fed: bool, ran_short: bool },
    /// The next song has begun to sound under the current one, which stays the current one.
    Entered { track_id: u64 },
    /// The next track could not be prepared.
    PreloadFailed { track_id: u64 },
    /// The song is over.
    Ended,
    /// The song that played has ended at `at`, before its end. `is_lost`: for lack of a connection.
    BrokeOff { track_id: u64, at: f64, message: String, is_saved: bool, is_lost: bool },
    OutputFailed,
    /// A song could not begin. `is_lost`: for lack of a connection.
    Error { message: String, is_lost: bool },
    /// Until it is over, all that is said about the songs of a preview, besides `Envelope` and `Fed`.
    Audition(Audition),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Audition {
    /// Where the old song is, and the new one once it sounds.
    At { old: Option<f64>, new: Option<f64> },
    /// The song from before is back. `message`: why the preview could not play to its end.
    Over { message: Option<String> },
}

impl AudioEv {
    /// The window picks it up with its next frame, whenever that is: the position moves by itself there.
    fn is_quiet(&self) -> bool {
        matches!(self, Self::Progress { .. } | Self::Timing { .. } | Self::Buffered { .. } | Self::Envelope { .. } | Self::Audition(Audition::At { .. }))
    }
}

/// Handle used by the UI thread.
pub struct Audio {
    tx: Sender<AudioCmd>,
    rx: Receiver<AudioEv>,
}

impl Audio {
    pub fn spawn(volume: f32, device: String, eq: Arc<EqShared>, transition: Transition, normalize: Normalize) -> Self {
        let (cmd_tx, cmd_rx) = mpsc::channel();
        let (ev_tx, ev_rx) = mpsc::channel();
        let spawned = std::thread::Builder::new()
            .name("oxytide-audio".into())
            .spawn(move || audio_thread(&cmd_rx, &Events(ev_tx), volume, device, eq, transition, normalize));
        if let Err(e) = spawned {
            log::error!("no audio thread: {e}");
        }
        Self { tx: cmd_tx, rx: ev_rx }
    }

    #[cfg(test)]
    pub fn silent() -> Self {
        Self { tx: mpsc::channel().0, rx: mpsc::channel().1 }
    }

    /// Reports this and nothing else.
    #[cfg(test)]
    pub fn that_says(event: AudioEv) -> Self {
        let (events, rx) = mpsc::channel();
        events.send(event).unwrap();
        Self { tx: mpsc::channel().0, rx }
    }

    /// With what the app asks of it and what it reports.
    #[cfg(test)]
    pub fn watched() -> (Self, Receiver<AudioCmd>, Sender<AudioEv>) {
        let (tx, asked) = mpsc::channel();
        let (events, rx) = mpsc::channel();
        (Self { tx, rx }, asked, events)
    }

    pub fn send(&self, cmd: AudioCmd) {
        let _ = self.tx.send(cmd);
    }

    pub fn try_recv(&self) -> Option<AudioEv> {
        self.rx.try_recv().ok()
    }
}

/// Events for the app, which is woken for each.
struct Events(Sender<AudioEv>);

impl Events {
    fn send(&self, ev: AudioEv) {
        let quiet = ev.is_quiet();
        let _ = self.0.send(ev);
        if quiet {
            crate::wake::nudge();
        } else {
            crate::wake::wake();
        }
    }
}

/// What to play: a track and where its audio is.
#[derive(Clone)]
struct Request {
    source: Source,
    codec: Option<String>,
    track: Box<Track>,
    quality: String,
    loudness: Option<Loudness>,
}

/// A track on its way to the speakers.
struct Deck {
    id: u64,
    req: Request,
    feed: Feed,
    /// Frames the output has taken from this deck.
    played: Arc<AtomicU64>,
    /// The `Started` still to send once the decoder knows the track: (auto, fade, playing). Without the last one
    /// it says what the engine does by then.
    announce: Option<(bool, f32, Option<bool>)>,
    /// Where the deck began in the track, until the decoder says exactly.
    begin: f64,
    /// How long the track is, likewise.
    length: f64,
    /// The rate its decoder writes at; 0 until the engine picks it (see `Engine::settle`).
    out_rate: Arc<AtomicU32>,
    /// Its slot while the mixer does not have it: until its rate is picked, and for a next deck at
    /// another rate, until the current one has ended.
    held: Option<Slot>,
    /// Its stream was far enough ahead for others to load something too.
    was_ahead: bool,
    /// How it follows the song before it.
    follow: Follow,
    /// How long the crossfade takes with which it came in (s).
    fade: f32,
    /// How fast it runs from `begin` on.
    tempo: Tempo,
}

impl Deck {
    /// Whether its stream had been ahead and with this no longer is (see `Status::ahead`).
    fn runs_short(&mut self, ahead: Option<(u64, bool)>) -> bool {
        // before it is ready the decoder jumps in the stream, and what had arrived is gone
        let Some((ahead, has_end)) = ahead.filter(|_| self.feed.status.ready().is_some()) else { return false };
        self.was_ahead |= has_end || ahead >= FED;
        self.was_ahead && !has_end && ahead < HUNGRY
    }

    fn position(&self, rate: u32) -> f64 {
        let start = self.feed.status.ready().map_or(self.begin, |r| r.start);
        start + self.tempo.passed(self.played.load(Ordering::Relaxed) as f64 / f64::from(rate))
    }

    /// Whether its last sound is less than [`JUMP`] away. The length a song says it has can be wrong.
    fn runs_out(&self, rate: u32) -> bool {
        let status = &self.feed.status;
        status.finished() && status.written().saturating_sub(self.played.load(Ordering::Relaxed)) as f64 <= JUMP * f64::from(rate)
    }

    /// Where it was when it took over from the song before by itself.
    fn taken_over_at(&self, rate: u32) -> f64 {
        let (Follow::Mix(mix), Some(ready)) = (self.follow, self.feed.status.ready()) else { return 0.0 };
        let planned = ready.start + self.tempo.passed(mix.length * f64::from(mix.takeover.min(1.0)));
        // the engine hears of it a moment later, and it comes sooner if the song before ends
        self.position(rate).min(planned)
    }

    fn duration(&self) -> f64 {
        self.feed.status.ready().map_or(self.length, |r| r.duration)
    }
}

/// A song that is begun or sought less than this before a mix goes on without it (s).
const JUMP: f64 = 1.0;
/// From so long before a transition on it stays as it is (s).
const SETTLED: f64 = 3.0;
/// A beat where a mix does not say how long it is: at 120 a minute (s).
const BEAT: f64 = 0.5;
/// So long before its frame the mixer has to know of a mix to be on time: two of its longest buffers (s).
const NOTICE: f64 = 0.1;

/// What a preview has put aside, and which decks play it.
struct Aside {
    song: Option<Resting>,
    next: Option<(Request, Follow)>,
    transition: Transition,
    mix: Mix,
    old: u64,
    new: u64,
}

/// The current song during a preview.
struct Resting {
    req: Request,
    at: f64,
    length: f64,
    /// That of its deck, if the mixer had it.
    rate: Option<u32>,
    announce: Option<(bool, f32, Option<bool>)>,
}

impl Aside {
    fn preload(&mut self, req: Request, follow: Follow) {
        self.next = Some((req, follow));
        self.settle();
    }

    fn refollow(&mut self, track_id: u64, wanted: Follow) {
        if let Some((_, follow)) = self.next.as_mut().filter(|(req, _)| req.track.id == track_id) {
            *follow = wanted;
        }
        self.settle();
    }

    fn set(&mut self, transition: Transition) {
        self.transition = transition;
        self.settle();
    }

    /// As in `Engine::possible`; a later change back to `Mix` does not bring the wish back.
    fn settle(&mut self) {
        if let Some((_, follow)) = self.next.as_mut().filter(|_| self.transition.mode != TransitionMode::Mix) {
            *follow = Follow::AsSet;
        }
    }
}

/// Where a song begins that follows so, and how fast it runs.
fn beginning(follow: &Follow) -> (f64, Tempo) {
    match follow {
        Follow::Mix(mix) => (mix.enter, mix.tempo),
        Follow::AsSet | Follow::Gapless => (0.0, Tempo::SAME),
    }
}

/// Ring buffers hold a second of stereo at this rate (two at CD rate, half of one at 192 kHz).
const RING_RATE: u32 = 96_000;

/// Which rate a song is played at (see `server`).
#[derive(Default)]
struct Rates {
    /// The sound server's clock, and when it was asked (it is asked again after a while).
    #[cfg(target_os = "linux")]
    clock: Option<(Option<server::Clock>, Instant)>,
}

impl Rates {
    /// The output rate for a song at `rate` on `device`; `None`: the device's own.
    #[cfg(target_os = "linux")]
    fn for_song(&mut self, rate: u32, device: &str) -> Option<u32> {
        // a device of cpal's, without a sound server in between: it keeps its own rate
        if device.starts_with(CPAL_PREFIX) {
            return None;
        }
        if self.clock.as_ref().is_none_or(|(_, at)| at.elapsed() > Duration::from_secs(30)) {
            #[allow(unused_mut)]
            let mut clock = server::clock();
            // debug builds: `OXYTIDE_CLOCK=48000:44100,96000` stands in for the server's settings
            #[cfg(debug_assertions)]
            if let Some((default, allowed)) = std::env::var("OXYTIDE_CLOCK").ok().as_deref().and_then(|v| v.split_once(':')) {
                if let Ok(default) = default.parse() {
                    clock = Some(server::Clock { default, allowed: allowed.split(',').filter_map(|r| r.parse().ok()).collect() });
                }
            }
            log::debug!("sound server clock: {clock:?}");
            self.clock = Some((clock, Instant::now()));
        }
        self.clock.as_ref().and_then(|(clock, _)| clock.as_ref()).map(|c| c.rate_for(rate))
    }

    /// Elsewhere the system mixer converts to its own rate anyway: the device keeps it.
    #[cfg(not(target_os = "linux"))]
    #[allow(clippy::unused_self, reason = "only Linux asks its sound server")]
    fn for_song(&mut self, _rate: u32, _device: &str) -> Option<u32> {
        None
    }
}

struct Engine {
    output: Option<Output>,
    /// The rate the output was opened for (it may run at another if the device did not take it).
    asked: Option<u32>,
    rates: Rates,
    device_name: String,
    volume: f32,
    normalize: Normalize,
    eq: Arc<EqShared>,
    transition: Transition,
    cur: Option<Deck>,
    next: Option<Deck>,
    /// Decks that fade out after a crossfade, until the mixer is done with them.
    fading: Vec<Deck>,
    /// The crossfade or the mix into the next deck was sent to the mixer.
    planned: bool,
    /// The next deck sounds already, under the current one.
    entered: bool,
    /// Next decks that were taken back while the mixer may just have begun with them, until it hands them back.
    let_go: Vec<Deck>,
    paused: bool,
    /// A [`AudioCmd::FadeOut`] is under way.
    fades: bool,
    next_id: u64,
    last_progress: Instant,
    /// A start on an exact frame that waits for the current deck to reach the mixer.
    start_at: Option<Instant>,
    last_buffered: Instant,
    /// The buffer last told (deck, s, complete): only news is sent (a new deck is news).
    told_buffer: Option<(u64, f64, bool)>,
    /// As told last.
    fed: bool,
    /// During a preview.
    aside: Option<Aside>,
}

/// `decks`: what each deck's stream has ahead; `None` while it is not open. Saved songs are left out.
fn fed(was: bool, decks: &[Option<(u64, bool)>]) -> bool {
    let all = |is: fn(u64) -> bool| decks.iter().all(|deck| deck.is_some_and(|(ahead, has_end)| has_end || is(ahead)));
    all(|ahead| ahead >= FED) || (was && all(|ahead| ahead >= HUNGRY))
}

impl Engine {
    fn new(volume: f32, device_name: String, eq: Arc<EqShared>, transition: Transition, normalize: Normalize) -> Self {
        Self {
            output: None,
            asked: None,
            rates: Rates::default(),
            device_name,
            volume,
            normalize,
            eq,
            transition,
            cur: None,
            next: None,
            fading: Vec::new(),
            planned: false,
            entered: false,
            let_go: Vec::new(),
            paused: false,
            fades: false,
            next_id: 0,
            last_progress: Instant::now(),
            start_at: None,
            last_buffered: Instant::now(),
            told_buffer: None,
            fed: true,
            aside: None,
        }
    }

    fn level(&self, loudness: Option<Loudness>) -> f32 {
        loudness.map_or(1.0, |l| l.factor(self.normalize))
    }

    /// The output, opened for `rate` (the device's own for `None`) on first use.
    fn ensure_output(&mut self, rate: Option<u32>) -> Result<u32> {
        if let Some(out) = &self.output {
            return Ok(out.rate);
        }
        let device = output::device(&self.device_name)?;
        let out = Output::open(&device, rate, self.volume, &self.eq)?;
        #[cfg(target_os = "linux")]
        if !self.device_name.is_empty() && !self.device_name.starts_with(CPAL_PREFIX) {
            route(self.device_name.clone(), &out);
        }
        let opened = out.rate;
        self.output = Some(out);
        self.asked = rate;
        Ok(opened)
    }

    /// The output for `rate`, opened again if it was opened for another. Only while the mixer
    /// has nothing that is still to be heard: that goes with the old output.
    fn output_at(&mut self, rate: Option<u32>) -> Result<u32> {
        if let (Some(out), Some(rate)) = (&self.output, rate) {
            if out.rate != rate && self.asked != Some(rate) {
                log::info!("audio output opened again, for {rate} Hz");
                self.output = None;
                self.fading.clear();
                self.let_go.clear();
            }
        }
        self.ensure_output(rate)
    }

    /// The rate the output will run at when asked for `rate`: a rate the device did not take
    /// before gives what it gave then.
    fn expected(&self, rate: Option<u32>) -> Option<u32> {
        match &self.output {
            Some(out) if rate.is_none() || rate == self.asked => Some(out.rate),
            _ => rate,
        }
    }

    fn send(&mut self, cmd: MixCmd) {
        if let Some(out) = &mut self.output {
            out.send(cmd);
        }
    }

    /// A new deck for `req`, beginning `start_at` seconds in at `tempo`, and its slot for the mixer. With
    /// `rate` it decodes at that rate; without, the engine picks it once the stream is known.
    fn deck(&mut self, req: Request, start_at: f64, tempo: Tempo, rate: Option<u32>) -> (Deck, Slot) {
        self.next_id += 1;
        let id = self.next_id;
        let ring_rate = self.output.as_ref().map_or(0, |o| o.rate).max(RING_RATE);
        let (producer, consumer) = rtrb::RingBuffer::new(ring_rate as usize * 2);
        let out_rate = Arc::new(AtomicU32::new(rate.unwrap_or(0)));
        let length = f64::from(req.track.duration);
        let feed = Feed::start(req.source.clone(), req.codec.clone(), start_at, length, tempo, out_rate.clone(), producer);
        let played = Arc::new(AtomicU64::new(0));
        let slot = Slot::new(id, consumer, played.clone(), feed.status.clone(), self.level(req.loudness));
        let deck = Deck { id, req, feed, played, announce: None, begin: start_at, length, out_rate, held: None, was_ahead: false, follow: Follow::AsSet, fade: 0.0, tempo };
        (deck, slot)
    }

    /// Play `req` (it starts once its stream is known, see `settle`).
    fn load(&mut self, req: Request, play: bool, start_at: f64) {
        self.clear();
        let (mut deck, slot) = self.deck(req, start_at.max(0.0), Tempo::SAME, None);
        deck.announce = Some((false, 0.0, Some(play)));
        deck.held = Some(slot);
        self.paused = !play;
        self.cur = Some(deck);
    }

    /// In the overlap the song that has come in stays the next one.
    fn preload(&mut self, req: Request, follow: Follow) {
        if !self.entered {
            self.unqueue();
            self.prepare(req, follow);
        }
    }

    fn prepare(&mut self, req: Request, follow: Follow) {
        let follow = self.possible(follow, f64::from(req.track.duration));
        let (start_at, tempo) = beginning(&follow);
        let (mut deck, slot) = self.deck(req, start_at, tempo, None);
        deck.follow = follow;
        deck.held = Some(slot);
        self.next = Some(deck);
    }

    /// The next song again, to follow in another way.
    fn again(&mut self, follow: Follow) {
        let Some(next) = &self.next else { return };
        let possible = self.possible(follow, next.duration());
        let is_undecided = next.out_rate.load(Ordering::Acquire) == 0;
        if is_undecided && (next.begin, next.tempo) == (0.0, Tempo::SAME) && beginning(&possible) == (0.0, Tempo::SAME) {
            // over a slow network it may have come far already
            if let Some(next) = &mut self.next {
                next.follow = possible;
            }
            return;
        }
        let req = next.req.clone();
        self.unqueue();
        self.prepare(req, follow);
    }

    fn refollow(&mut self, track_id: u64, follow: Follow) {
        let Some(next) = self.next.as_ref().filter(|next| next.req.track.id == track_id && !self.entered) else { return };
        let (Some(cur), was) = (&self.cur, next.follow) else { return };
        if self.possible(follow, next.duration()) == was {
            return;
        }
        let place = self.place(cur);
        if [was, follow].iter().any(|follow| self.leaves_at(cur, follow) - place < SETTLED) {
            return;
        }
        self.again(follow);
    }

    /// Where the current song is.
    fn place(&self, cur: &Deck) -> f64 {
        self.output.as_ref().map_or(cur.begin, |out| cur.position(out.rate))
    }

    fn leaves_at(&self, cur: &Deck, follow: &Follow) -> f64 {
        match follow {
            Follow::Mix(mix) => mix.leave,
            Follow::Gapless => cur.duration(),
            Follow::AsSet => transition::plan(self.transition, cur.duration()).start_at,
        }
    }

    /// What the app asks for counts only with `Mix`, and a mix that cannot be is none.
    fn possible(&self, follow: Follow, duration: f64) -> Follow {
        match follow {
            _ if self.transition.mode != TransitionMode::Mix => Follow::AsSet,
            Follow::Mix(mix) if !self.fits(&mix, duration) => Follow::Gapless,
            follow => follow,
        }
    }

    /// Whether the current song can go over into one of `duration` seconds in this way.
    fn fits(&self, mix: &Mix, duration: f64) -> bool {
        let Some(cur) = &self.cur else { return false };
        // the mixer begins no mix before the last mix, with its repeats, or the last crossfade is over
        let lasts = match cur.follow {
            Follow::Mix(last) => last.length + last.repeat.map_or(0.0, |repeat| repeat.every.max(0.0) * voice::REPEATS as f64),
            _ => f64::from(cur.fade),
        };
        let alone_from = cur.begin + cur.tempo.passed(lasts);
        // until its stream is there the current song seems to end up to a second too early
        let ends = cur.feed.status.ready().map_or(f64::INFINITY, |ready| ready.duration);
        let is_sound = [mix.leave, mix.length, mix.enter, f64::from(mix.takeover)].iter().all(|number| number.is_finite() && *number >= 0.0);
        is_sound
            && mix.lies_in(ends, duration)
            && alone_from.max(cur.begin + JUMP) < mix.leave
            && self.place(cur) - mix.leave <= self.patience(mix)
    }

    /// How long after its place a mix may still begin (s).
    fn patience(&self, mix: &Mix) -> f64 {
        // beats that are to lie on each other clash if one song comes in at any other moment
        let is_on_the_beat = matches!(mix.kind, Kind::Blend | Kind::Rise) || mix.kind == Kind::Fade && mix.tempo != Tempo::SAME;
        if is_on_the_beat && !self.planned {
            return -NOTICE;
        }
        mix.repeat.map(|repeat| repeat.every).filter(|every| (0.0..=2.0).contains(every)).unwrap_or(BEAT)
    }

    fn unqueue(&mut self) {
        if let Some(next) = self.next.take() {
            if next.held.is_none() {
                self.send(MixCmd::Unqueue);
                self.let_go.push(next);
            }
        }
        self.planned = false;
    }

    /// The mixer had begun with a deck before it heard that it was taken back: it is the next one after all.
    fn recall(&mut self, id: u64) {
        if let Some(at) = self.let_go.iter().position(|deck| deck.id == id) {
            let deck = self.let_go.remove(at);
            self.unqueue();
            self.next = Some(deck);
            self.planned = true;
        }
    }

    /// Stop every deck (the device stays open).
    fn clear(&mut self) {
        self.send(MixCmd::Clear);
        // a planned start belongs to the song that goes
        self.start_at = None;
        self.fades = false;
        self.cur = None;
        self.next = None;
        self.fading.clear();
        self.planned = false;
        self.entered = false;
        self.let_go.clear();
    }

    fn release_output(&mut self) {
        self.clear();
        self.output = None;
        self.asked = None;
        self.eq.clear_meters();
    }

    fn fade_out(&mut self, over: Duration, ev: &Events) {
        let Some(cur) = self.cur.as_ref().filter(|_| !self.paused) else { return };
        if cur.held.is_some() {
            // the song before has ended, and this one has not begun
            self.clear();
            ev.send(AudioEv::Ended);
        } else if let Some(rate) = self.output.as_ref().map(|out| out.rate) {
            self.fades = true;
            self.send(MixCmd::PauseOver { frames: (over.as_secs_f64() * f64::from(rate)) as u32 });
        }
    }

    fn end_fade(&mut self) {
        if std::mem::take(&mut self.fades) {
            // the mixer may have come to its end already
            self.send(MixCmd::Pause(false));
        }
    }

    fn seek(&mut self, pos: f64, ev: &Events) {
        self.end_fade();
        let Some(cur) = self.cur.take() else { return };
        let playing = !self.paused;
        let started = cur.announce.is_none();
        // a deck the mixer has keeps the output's rate; one still waiting gets its rate like any
        let rate = if cur.held.is_none() { self.output.as_ref().map(|o| o.rate) } else { None };
        let from = self.place(&cur);
        let runs_out = rate.is_some_and(|rate| cur.runs_out(rate));
        let (mut deck, slot) = self.deck(cur.req.clone(), pos.max(0.0), Tempo::SAME, rate);
        // a seek before the track was announced still announces it
        deck.announce = cur.announce;
        if !started {
            deck.announce.get_or_insert((false, 0.0, Some(playing)));
        }
        if rate.is_some() {
            self.send(MixCmd::Start(slot));
        } else {
            deck.held = Some(slot);
        }
        self.fading.clear();
        self.cur = Some(deck);
        self.planned = false;
        let has_entered = std::mem::take(&mut self.entered);
        match self.next.as_ref().map(|next| (next.follow, next.held.is_none())) {
            Some((Follow::Mix(mix), _)) if has_entered || pos + JUMP >= mix.leave => self.again(Follow::Gapless),
            // the mixer may just have begun with it, and then it is gone
            Some((follow, true)) if runs_out || from + JUMP >= self.leaves_at(&cur, &follow) => self.again(follow),
            _ => {}
        }
        self.let_go.clear();
        ev.send(AudioEv::Progress { position: pos, duration: cur.duration() });
    }

    /// Decks whose stream has become known get their rate: the current one, waiting to start,
    /// starts (on an output opened again for its rate if need be); the next one goes to the mixer,
    /// or waits for the current one to end if it plays at another rate.
    fn settle(&mut self, ev: &Events) {
        self.start_current(ev);
        self.queue_next();
    }

    fn start_current(&mut self, ev: &Events) {
        let Some((ready, decided)) = self.cur.as_ref().filter(|c| c.held.is_some()).and_then(|c| Some((c.feed.status.ready()?, c.out_rate.load(Ordering::Acquire)))) else {
            return;
        };
        let want = if decided > 0 { Some(decided) } else { self.rates.for_song(ready.rate, &self.device_name) };
        let rate = match self.output_at(want) {
            Ok(rate) => rate,
            Err(e) => {
                self.fail_to_open(ev, &crate::http::describe(&e));
                return;
            }
        };
        let paused = self.paused;
        if decided > 0 && decided != rate {
            // decoded for a rate the device did not take: again from where it began, at its rate
            let Some(old) = self.cur.take() else { return };
            let (mut deck, slot) = self.deck(old.req.clone(), old.begin, old.tempo, Some(rate));
            deck.announce = old.announce;
            self.cur = Some(deck);
            self.send(MixCmd::Pause(paused));
            self.send(MixCmd::Start(slot));
            return;
        }
        let Some(slot) = self.cur.as_mut().and_then(|c| {
            c.out_rate.store(rate, Ordering::Release);
            c.held.take()
        }) else {
            return;
        };
        self.send(MixCmd::Pause(paused));
        self.send(MixCmd::Start(slot));
        if let Some(at) = self.start_at.take() {
            self.resume_at(at, rate);
        }
    }

    /// There is no output for the current song.
    fn fail_to_open(&mut self, ev: &Events, why: &str) {
        log::warn!("playback failed: {why}");
        let followed = self.cur.take().is_some_and(|cur| matches!(cur.announce, Some((true, ..))));
        ev.send(AudioEv::Error { message: format!("Playback failed: {why}"), is_lost: false });
        if followed {
            ev.send(AudioEv::Ended);
        }
    }

    /// Play from `pos` so that it is heard at `at`.
    fn start_at(&mut self, at: Instant, pos: f64, ev: &Events) {
        let Some(cur) = &self.cur else { return };
        let rate = self.output.as_ref().map(|o| o.rate).filter(|_| cur.held.is_none());
        let deck = rate.map(|r| cur.position(r));
        self.fades = false;
        self.paused = true;
        self.send(MixCmd::Pause(true));
        // a deck a few ms off starts that much later or sooner instead: a seek costs a moment
        let shifted = deck.and_then(|d| shifted_start(d, pos, at, Instant::now()));
        if shifted.is_none() {
            self.seek(pos, ev);
        }
        let at = shifted.unwrap_or(at);
        match self.output.as_ref().map(|o| o.rate).filter(|_| self.cur.as_ref().is_some_and(|c| c.held.is_none())) {
            Some(rate) => self.resume_at(at, rate),
            // the deck is not in the mixer yet: it starts this way once it is (see start_current)
            None => self.start_at = Some(at),
        }
        ev.send(AudioEv::Paused(false));
    }

    fn resume_at(&mut self, at: Instant, rate: u32) {
        let Some(snap) = self.output.as_ref().map(|o| o.clock.read()) else { return };
        if snap.latency_ns == 0 && snap.at_ns > 0 {
            log::debug!("the output reports no latency, a buffer's length stands in");
        }
        let frame = target_frame(snap, output::epoch(), at, rate, Instant::now());
        self.paused = false;
        self.send(MixCmd::ResumeAt(frame));
    }

    fn queue_next(&mut self) {
        // decided against the output the current deck plays on
        if self.cur.as_ref().is_none_or(|c| c.held.is_some()) {
            return;
        }
        let Some(out_rate) = self.output.as_ref().map(|o| o.rate) else { return };
        let Some(song_rate) = self.next.as_ref().filter(|n| n.out_rate.load(Ordering::Acquire) == 0).and_then(|n| n.feed.status.ready()).map(|r| r.rate) else {
            return;
        };
        let wanted = self.rates.for_song(song_rate, &self.device_name);
        let want = self.expected(wanted).unwrap_or(out_rate);
        // a crossfade or a mix has both songs in it, so they share the rate; without one the output is
        // opened again for the next song once the current one has ended
        let is_alone = self.transition.mode == TransitionMode::Off || self.next.as_ref().is_some_and(|next| next.follow == Follow::Gapless);
        let rate = if is_alone { want } else { out_rate };
        let Some(slot) = self.next.as_mut().and_then(|n| {
            n.out_rate.store(rate, Ordering::Release);
            if rate == out_rate { n.held.take() } else { None }
        }) else {
            return;
        };
        self.send(MixCmd::Queue(slot));
    }

    /// Plays `old` and `new` in place of what is loaded, which comes back in `end_audition`.
    fn audition(&mut self, old: Request, new: Request, mix: Mix, ev: &Events) {
        let (song, next, transition) = match self.aside.take() {
            Some(aside) => (aside.song, aside.next, aside.transition),
            None => (self.rest(ev), self.next.take().map(|next| (next.req, next.follow)), self.transition),
        };
        self.send(MixCmd::Hush);
        self.clear();
        self.paused = false;
        self.transition.mode = TransitionMode::Mix;
        let rate = self.output.as_ref().map(|out| out.rate);
        // `max` and `min` also make a number of what is none
        let from = (mix.leave - AROUND).max(0.0).min(f64::from(old.track.duration));
        let (mut deck, slot) = self.deck(old, from, Tempo::SAME, rate);
        deck.announce = Some((false, 0.0, None));
        deck.held = Some(slot);
        let old = deck.id;
        self.cur = Some(deck);
        self.prepare(new, Follow::Mix(mix));
        // the deck just made
        let new = self.next_id;
        self.aside = Some(Aside { song, next, transition, mix, old, new });
    }

    /// The current song, paused, as a preview puts it aside.
    fn rest(&mut self, ev: &Events) -> Option<Resting> {
        let cur = self.cur.take()?;
        let place = self.place(&cur);
        // with a start still to come the app was told that it plays
        if !self.paused || self.start_at.is_some() {
            ev.send(AudioEv::Paused(true));
        }
        let rate = self.output.as_ref().map(|out| out.rate).filter(|_| cur.held.is_none());
        let status = &cur.feed.status;
        let at = match (rate, status.ready()) {
            // a decoder that begins at the very end fails, and the song would count as broken off
            (Some(rate), Some(ready)) if status.finished() => {
                let end = ready.start + cur.tempo.passed(status.written() as f64 / f64::from(rate));
                place.min(end - 0.1).max(0.0)
            }
            _ => place,
        };
        Some(Resting { at, length: cur.duration(), rate, announce: cur.announce.map(|(auto, fade, _)| (auto, fade, None)), req: cur.req })
    }

    /// The pair goes. If `is_kept`, what was put aside is loaded as after a seek to its place, paused: a mix that
    /// had begun or was near does not fit any more, see `fits`.
    fn end_audition(&mut self, message: Option<String>, is_kept: bool, ev: &Events) {
        let Some(aside) = self.aside.take() else { return };
        self.collect(ev);
        self.send(MixCmd::Hush);
        self.clear();
        self.transition = aside.transition;
        self.paused = true;
        if let Some(song) = aside.song.filter(|_| is_kept) {
            let (mut deck, slot) = self.deck(song.req, song.at, Tempo::SAME, song.rate);
            deck.length = song.length;
            deck.announce = song.announce;
            if song.rate.is_some() {
                self.send(MixCmd::Start(slot));
            } else {
                deck.held = Some(slot);
            }
            self.cur = Some(deck);
            if let Some((req, follow)) = aside.next {
                self.prepare(req, follow);
            }
        }
        ev.send(AudioEv::Audition(Audition::Over { message }));
    }

    /// Does what `cmd` asks for during a preview. A command that is still to be carried out comes back.
    fn meanwhile(&mut self, cmd: AudioCmd, ev: &Events) -> Option<AudioCmd> {
        let Some(aside) = &mut self.aside else { return Some(cmd) };
        match cmd {
            AudioCmd::Preload { source, codec, track, quality, loudness, follow } => aside.preload(Request { source, codec, track, quality, loudness }, follow),
            AudioCmd::ClearPreload => aside.next = None,
            AudioCmd::Refollow { track_id, follow } => aside.refollow(track_id, follow),
            AudioCmd::SetTransition(transition) => aside.set(transition),
            // the song is paused
            AudioCmd::FadeOut(_) | AudioCmd::EndFade => {}
            AudioCmd::Audition { .. } | AudioCmd::EndAudition | AudioCmd::SetNormalize(_) | AudioCmd::SetVolume(_) | AudioCmd::ListDevices => return Some(cmd),
            AudioCmd::Load { .. } | AudioCmd::Halt | AudioCmd::Stop | AudioCmd::SetDevice(_) => {
                // they drop the song at once, so it is not fetched again
                self.end_audition(None, false, ev);
                return Some(cmd);
            }
            AudioCmd::Pause | AudioCmd::Toggle | AudioCmd::Seek(_) | AudioCmd::StartAt { .. } => {
                self.end_audition(None, true, ev);
                return Some(cmd);
            }
        }
        None
    }

    /// Why the pair cannot be heard to its end: a stream of it that is gone and has nothing left.
    fn lost(&self) -> Option<String> {
        let is_next = |deck: &Deck| self.next.as_ref().is_some_and(|next| next.id == deck.id);
        let decks = self.cur.iter().chain(&self.next).chain(&self.fading);
        decks.filter(|deck| is_next(deck) || deck.played.load(Ordering::Relaxed) >= deck.feed.status.written()).find_map(|deck| deck.feed.status.failed()).map(|failure| format!("Playback failed: {}", failure.message))
    }

    /// Called every few milliseconds.
    fn tick(&mut self, ev: &Events) {
        if self.aside.is_none() {
            self.turn(ev);
            return;
        }
        if let Some(message) = self.lost() {
            self.end_audition(Some(message), true, ev);
            return;
        }
        // The engine plays the pair like any other songs, but what it says about them ends here.
        let (tx, said) = mpsc::channel();
        self.turn(&Events(tx));
        let mut is_told = false;
        for event in said.try_iter() {
            match event {
                AudioEv::Envelope { .. } | AudioEv::Fed { .. } => ev.send(event),
                AudioEv::Progress { .. } => is_told = true,
                AudioEv::BrokeOff { message, .. } | AudioEv::Error { message, .. } => self.end_audition(Some(message), true, ev),
                AudioEv::PreloadFailed { .. } => self.end_audition(Some("Playback failed: the second song could not be loaded".into()), true, ev),
                AudioEv::Ended => self.end_audition(None, true, ev),
                AudioEv::OutputFailed => {
                    self.end_audition(Some("The audio output stopped".into()), false, ev);
                    ev.send(event);
                }
                _ => {}
            }
        }
        self.tell_audition(is_told, ev);
    }

    /// Says where the pair is, if it `is_told` now, and ends what is through.
    fn tell_audition(&mut self, is_told: bool, ev: &Events) {
        let Some(Aside { mix, old, new, .. }) = &self.aside else { return };
        let (mix, old, new) = (*mix, *old, *new);
        let is_mixed = |deck: &Option<Deck>| deck.as_ref().is_some_and(|deck| matches!(deck.follow, Follow::Mix(_)));
        if !is_mixed(&self.cur) && !is_mixed(&self.next) {
            let is_late = self.cur.as_ref().is_none_or(|cur| cur.id != old || self.place(cur) >= (mix.leave - NOTICE).max(JUMP));
            let message = if is_late { "The second song did not arrive in time" } else { "The transition does not fit these songs" };
            self.end_audition(Some(message.into()), true, ev);
            return;
        }
        let Some(out) = &self.output else { return };
        let sounds = self.cur.iter().chain(&self.fading).chain(self.next.iter().filter(|_| self.entered));
        let place = |id| sounds.clone().find(|deck| deck.id == id).map(|deck| deck.position(out.rate));
        let ((old, new), _) = out.clock.read_with(|| (place(old), place(new)));
        if is_told {
            ev.send(AudioEv::Audition(Audition::At { old, new }));
        }
        if new.is_some_and(|at| at >= mix.enter + mix.tempo.passed(mix.length + AROUND)) {
            self.end_audition(None, true, ev);
        }
    }

    /// Decoder news, the mixer's events, transitions, progress.
    fn turn(&mut self, ev: &Events) {
        self.tell_fed(ev);
        if self.output.as_ref().is_some_and(|o| o.broken.load(Ordering::Relaxed)) {
            log::warn!("audio output stopped responding");
            self.collect(ev);
            self.release_output();
            ev.send(AudioEv::OutputFailed);
            return;
        }
        self.follow(ev, |engine| {
            let mut events = Vec::new();
            if let Some(out) = &mut engine.output {
                while let Ok(e) = out.events.pop() {
                    events.push(e);
                }
            }
            events
        });
        self.play_on(ev);
    }

    /// Does what the mixer's events ask for; `read` gets them.
    fn follow(&mut self, ev: &Events, read: impl FnOnce(&mut Self) -> Vec<MixEv>) {
        let events = read(self);
        // after the events: a deck that has ended had handed over its rest before that
        self.collect(ev);
        for e in events {
            match e {
                MixEv::Unused(_) => {}
                MixEv::Faded => {
                    if std::mem::take(&mut self.fades) {
                        self.paused = true;
                        // a song that has just taken over is still to be told, and as paused
                        if let Some((.., playing)) = self.cur.as_mut().and_then(|cur| cur.announce.as_mut()) {
                            *playing = None;
                        }
                        ev.send(AudioEv::Paused(true));
                    }
                }
                MixEv::Entered { id } => {
                    self.recall(id);
                    if let Some(next) = self.next.as_ref().filter(|next| next.id == id) {
                        self.entered = true;
                        ev.send(AudioEv::Entered { track_id: next.req.track.id });
                    }
                }
                MixEv::Done(slot) => {
                    // the mixer is done with it: its decoder can go
                    self.fading.retain(|d| d.id != slot.id);
                    self.let_go.retain(|d| d.id != slot.id);
                }
                MixEv::Switched { id, fade } => {
                    self.recall(id);
                    if let Some(follow) = self.next.as_ref().filter(|n| n.id == id).map(|n| n.follow) {
                        let is_mix = matches!(follow, Follow::Mix(_));
                        let fade_secs = match follow {
                            _ if !fade => 0.0,
                            Follow::Mix(mix) => mix.length as f32,
                            _ => transition::plan(self.transition, self.cur.as_ref().map_or(0.0, Deck::duration)).fade,
                        };
                        if let Some(old) = self.cur.take() {
                            if fade {
                                self.fading.push(old);
                            }
                        }
                        let mut next = self.next.take();
                        if let Some(n) = &mut next {
                            n.announce = Some((true, fade_secs, Some(!(is_mix && self.paused))));
                            n.fade = fade_secs;
                        }
                        self.cur = next;
                        self.planned = false;
                        self.entered = false;
                        if self.transition.mode == TransitionMode::Mix {
                            // a plan does not say for which song it is: one for the last song may still be on its way
                            self.send(MixCmd::Crossfade { at: u64::MAX, frames: 0 });
                        }
                    }
                }
                MixEv::Ended { id } => {
                    if self.cur.as_ref().is_some_and(|c| c.id == id) {
                        if self.next.as_ref().is_some_and(|next| next.held.is_some() && matches!(next.follow, Follow::Mix(_))) {
                            self.again(Follow::Gapless);
                        }
                        match self.next.take() {
                            // the next song was not given to the mixer (another rate, or not
                            // known yet): it starts as the current one, see `settle`
                            Some(mut next) if next.held.is_some() && !self.fades => {
                                next.announce = Some((true, 0.0, Some(true)));
                                self.paused = false;
                                self.planned = false;
                                self.cur = Some(next);
                            }
                            next => {
                                self.next = next;
                                self.cur = None;
                                ev.send(AudioEv::Ended);
                            }
                        }
                    }
                }
            }
        }
    }

    fn play_on(&mut self, ev: &Events) {
        // the next deck failed before it was needed
        if let Some(failed) = self.next.as_ref().filter(|n| n.feed.status.failed().is_some()).map(|n| n.req.track.id) {
            if std::mem::take(&mut self.entered) {
                self.send(MixCmd::Dismiss);
                self.planned = false;
                self.let_go.extend(self.next.take());
            } else {
                self.unqueue();
            }
            ev.send(AudioEv::PreloadFailed { track_id: failed });
        }
        if let Some((Follow::Mix(mix), duration)) = self.next.as_ref().filter(|_| !self.entered).map(|next| (next.follow, next.duration())) {
            // it is too late for it, or a song turned out to be shorter
            if !self.fits(&mix, duration) {
                self.again(Follow::Gapless);
            }
        }
        self.settle(ev);
        let Some(cur) = &mut self.cur else { return };

        let announced = cur.announce.is_none();
        let failed = cur.feed.status.failed();
        // what has arrived of a song that has begun is still to be heard
        let has_rest = if announced {
            self.paused || cur.played.load(Ordering::Relaxed) < cur.feed.status.written()
        } else {
            // after a mix it has been heard already, so it is told first
            matches!(cur.follow, Follow::Mix(_))
        };
        if let Some(failure) = failed.clone().filter(|_| !has_rest) {
            if self.entered {
                self.send(MixCmd::TakeOver);
                return;
            }
            // the next song, taken over by the engine itself (see `MixEv::Ended`)
            let followed = matches!(cur.announce, Some((true, ..)));
            let at = self.output.as_ref().map_or(cur.begin, |out| cur.position(out.rate));
            let (track_id, is_saved) = (cur.req.track.id, matches!(cur.req.source, Source::Local(_)));
            self.cur = None;
            self.send(MixCmd::Clear);
            self.next = None;
            let message = format!("Playback failed: {}", failure.message);
            if announced {
                ev.send(AudioEv::BrokeOff { track_id, at, message, is_saved, is_lost: failure.is_lost });
                return;
            }
            ev.send(AudioEv::Error { message, is_lost: failure.is_lost });
            if followed {
                // the song before has ended: the app goes on
                ev.send(AudioEv::Ended);
            }
            return;
        }
        // still waiting for its stream
        if cur.held.is_some() {
            return;
        }
        let Some((rate, out_format)) = self.output.as_ref().map(|o| (o.rate, o.format.to_string())) else { return };
        if let (Some((auto, fade, playing)), Some(ready)) = (cur.announce, cur.feed.status.ready()) {
            cur.announce = None;
            ev.send(AudioEv::Started {
                track: cur.req.track.clone(),
                duration: ready.duration,
                quality: cur.req.quality.clone(),
                auto,
                fade,
                playing: playing.unwrap_or(!self.paused),
                start: if auto { cur.taken_over_at(rate) } else { ready.start },
                codec: cur.req.codec.clone(),
                rate: ready.rate,
                channels: ready.channels,
                bits: ready.bits,
                decoded_rate: ready.decoded_rate,
                loudness: cur.req.loudness,
                out_rate: rate,
                out_format,
            });
        }

        // a crossfade or a mix is planned once both ends are known (and the next deck is in the mixer)
        if !self.planned && self.transition.mode != TransitionMode::Off {
            if let (Some(ready), Some(next)) = (cur.feed.status.ready(), self.next.as_ref().filter(|n| n.held.is_none())) {
                let heard = |place: f64| cur.tempo.heard((place - ready.start).max(0.0)) * f64::from(rate);
                match next.follow {
                    Follow::AsSet => {
                        let plan = transition::plan(self.transition, ready.duration);
                        if plan.fade > 0.0 {
                            let at = heard(plan.start_at) as u64;
                            let frames = (f64::from(plan.fade) * f64::from(rate)) as u32;
                            self.planned = true;
                            self.send(MixCmd::Crossfade { at, frames });
                        }
                    }
                    Follow::Mix(mix) => {
                        let at = heard(mix.leave).round() as u64;
                        self.planned = true;
                        self.send_mix(&mix, at, rate);
                    }
                    Follow::Gapless => {}
                }
            }
        }

        if !self.paused && self.last_progress.elapsed() >= Duration::from_millis(200) {
            if let Some(cur) = &self.cur {
                if cur.announce.is_none() {
                    self.last_progress = Instant::now();
                    // the position and the clock of the same buffer
                    let (position, snap) = match &self.output {
                        Some(o) => {
                            let (p, s) = o.clock.read_with(|| cur.position(rate));
                            (p, Some(s))
                        }
                        None => (cur.position(rate), None),
                    };
                    if let Some(audible_at) = snap.and_then(|s| heard_at(s, output::epoch(), rate)) {
                        ev.send(AudioEv::Timing { position, audible_at });
                    }
                    ev.send(AudioEv::Progress { position, duration: cur.duration() });
                }
            }
        }
        if self.paused && self.last_buffered.elapsed() >= Duration::from_millis(100) {
            // (after its Started: the app takes a buffer only for the song it knows is there)
            if let Some(cur) = self.cur.as_ref().filter(|c| c.announce.is_none()) {
                let deck_rate = cur.out_rate.load(Ordering::Acquire);
                if deck_rate > 0 {
                    self.last_buffered = Instant::now();
                    #[allow(clippy::cast_precision_loss, reason = "a ring holds a few hundred thousand frames")]
                    let secs = cur.feed.status.filled() as f64 / f64::from(deck_rate);
                    let now = (cur.id, secs, cur.feed.status.finished() || failed.is_some());
                    // a full (or stalled) buffer says nothing: a long pause stays quiet
                    if buffer_news(self.told_buffer, now) {
                        self.told_buffer = Some(now);
                        ev.send(AudioEv::Buffered { track_id: cur.req.track.id, secs, complete: now.2 });
                    }
                }
            }
        }
    }

    fn send_mix(&mut self, mix: &Mix, at: u64, rate: u32) {
        let frames = |seconds: f64| (seconds * f64::from(rate)).round() as u32;
        let repeat = mix.repeat.map(|repeat| (frames(repeat.every), repeat.level));
        if let Some(out) = self.output.as_mut().filter(|_| repeat.is_some()) {
            out.furnish();
        }
        let takeover = frames(mix.length * f64::from(mix.takeover.min(1.0)));
        self.send(MixCmd::Overlap(Overlap { at, frames: frames(mix.length), takeover, old: mix.old, new: mix.new, repeat }));
    }

    /// Pass on what the decoders have measured. Before anything that can drop a deck: it goes with the deck.
    fn collect(&self, ev: &Events) {
        for deck in self.cur.iter().chain(&self.next).chain(&self.fading) {
            if let Some((from, values)) = deck.feed.status.take_measured() {
                let track_id = deck.req.track.id;
                log::debug!("loudness of {track_id} from {from:.2} s on: {} values", values.len());
                ev.send(AudioEv::Envelope { track_id, from, values });
            }
        }
    }

    fn tell_fed(&mut self, ev: &Events) {
        let streams = self.cur.iter_mut().chain(&mut self.next).filter(|deck| !matches!(deck.req.source, Source::Local(_)));
        let mut ran_short = false;
        let mut decks = Vec::with_capacity(2);
        for deck in streams {
            let ahead = deck.feed.status.ahead();
            ran_short |= deck.runs_short(ahead);
            decks.push(ahead);
        }
        let is_fed = fed(self.fed, &decks);
        if is_fed != self.fed {
            self.fed = is_fed;
            ev.send(AudioEv::Fed { is_fed, ran_short: ran_short && !is_fed });
        }
    }

    fn active(&self) -> bool {
        self.cur.is_some() || self.next.is_some() || !self.fading.is_empty()
    }
}

fn audio_thread(rx: &Receiver<AudioCmd>, ev: &Events, volume: f32, device: String, eq: Arc<EqShared>, transition: Transition, normalize: Normalize) {
    let mut engine = Engine::new(volume, device, eq, transition, normalize);
    loop {
        // tick often while something plays, so transitions and progress are on time
        let wait = if engine.active() { 25 } else { 250 };
        match rx.recv_timeout(Duration::from_millis(wait)) {
            Ok(cmd) => handle(cmd, &mut engine, ev),
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
        engine.tick(ev);
    }
}

fn handle(cmd: AudioCmd, engine: &mut Engine, ev: &Events) {
    engine.collect(ev);
    let Some(cmd) = engine.meanwhile(cmd, ev) else { return };
    match cmd {
        AudioCmd::Load { source, codec, track, play, quality, start_at, loudness } => engine.load(Request { source, codec, track, quality, loudness }, play, start_at),
        AudioCmd::Preload { source, codec, track, quality, loudness, follow } => engine.preload(Request { source, codec, track, quality, loudness }, follow),
        AudioCmd::Refollow { track_id, follow } => engine.refollow(track_id, follow),
        AudioCmd::SetNormalize(mode) => {
            engine.normalize = mode;
            let normalize = engine.normalize;
            let mut levels = Vec::new();
            for deck in engine.cur.iter_mut().chain(engine.next.iter_mut()).chain(engine.fading.iter_mut()) {
                let level = deck.req.loudness.map_or(1.0, |l| l.factor(normalize));
                // a slot the mixer does not have yet takes it along
                match &mut deck.held {
                    Some(slot) => slot.level = level,
                    None => levels.push((deck.id, level)),
                }
            }
            for (id, level) in levels {
                engine.send(MixCmd::Level { id, level });
            }
        }
        AudioCmd::ClearPreload if engine.entered => {}
        AudioCmd::ClearPreload => engine.unqueue(),
        AudioCmd::SetTransition(t) => {
            engine.transition = t;
            let follow = engine.next.as_ref().map(|next| next.follow);
            if engine.entered {
                // it plays on
            } else if matches!(follow, Some(Follow::Mix(_))) {
                if t.mode != TransitionMode::Mix {
                    engine.again(Follow::AsSet);
                }
            } else if engine.planned {
                // a crossfade already planned is taken back; the next tick plans the new one
                engine.send(MixCmd::Crossfade { at: u64::MAX, frames: 0 });
                engine.planned = false;
            }
            if let Some(next) = engine.next.as_mut().filter(|next| next.follow == Follow::Gapless && t.mode != TransitionMode::Mix) {
                next.follow = Follow::AsSet;
            }
        }
        AudioCmd::Pause => {
            engine.start_at = None;
            engine.fades = false;
            if engine.cur.is_some() {
                engine.paused = true;
                engine.send(MixCmd::Pause(true));
                ev.send(AudioEv::Paused(true));
            }
        }
        AudioCmd::Toggle => {
            engine.start_at = None;
            engine.fades = false;
            if engine.cur.is_some() {
                engine.paused = !engine.paused;
                let paused = engine.paused;
                engine.send(MixCmd::Pause(paused));
                ev.send(AudioEv::Paused(paused));
            }
        }
        AudioCmd::FadeOut(over) => engine.fade_out(over, ev),
        AudioCmd::EndFade => engine.end_fade(),
        AudioCmd::Halt => engine.clear(),
        AudioCmd::Stop => engine.release_output(),
        AudioCmd::Seek(pos) => {
            engine.start_at = None;
            engine.seek(pos, ev);
        }
        AudioCmd::StartAt { at, pos } => engine.start_at(at, pos, ev),
        AudioCmd::SetVolume(v) => {
            engine.volume = v;
            if let Some(out) = &engine.output {
                out.volume.store(v.to_bits(), Ordering::Relaxed);
            }
        }
        AudioCmd::ListDevices => ev.send(AudioEv::Devices(list_devices())),
        AudioCmd::SetDevice(name) => {
            engine.device_name = name;
            engine.release_output();
        }
        AudioCmd::Audition { old, new, mix } => {
            let request = |Heard { source, codec, track, quality, loudness }| Request { source, codec, track, quality, loudness };
            engine.audition(request(old), request(new), mix, ev);
        }
        AudioCmd::EndAudition => engine.end_audition(None, true, ev),
    }
}

/// Move our output stream to the PipeWire/PulseAudio sink `sink`. The stream opens on the
/// default device; until it is moved (or a moment has passed), the mixer plays nothing, so no
/// sound comes out of the wrong speakers. Programs are started with their arguments one by one.
#[cfg(target_os = "linux")]
fn route(sink: String, out: &Output) {
    out.gate.store(false, Ordering::Relaxed);
    let gate = out.gate.clone();
    let spawned = std::thread::Builder::new().name("oxytide-route".into()).spawn(move || {
        let pid = std::process::id().to_string();
        let deadline = Instant::now() + Duration::from_millis(1500);
        let mut moved = false;
        while !moved && Instant::now() < deadline {
            if let Some(index) = our_sink_input(&pid) {
                moved = std::process::Command::new("pactl")
                    .args(["move-sink-input", &index, &sink])
                    .stdin(std::process::Stdio::null())
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .status()
                    .is_ok_and(|s| s.success());
            }
            if !moved {
                std::thread::sleep(Duration::from_millis(30));
            }
        }
        if !moved {
            log::warn!("could not move the audio to {sink}; it plays on the default device");
        }
        gate.store(true, Ordering::Relaxed);
    });
    if spawned.is_err() {
        out.gate.store(true, Ordering::Relaxed);
    }
}

/// The index of this process's playback stream, as `pactl` lists it. Through `PipeWire`'s ALSA
/// plugin the process id is on the stream's client, under `PulseAudio` on the stream itself.
#[cfg(target_os = "linux")]
fn our_sink_input(pid: &str) -> Option<String> {
    let list = |what: &str| -> Option<Vec<serde_json::Value>> {
        let out = std::process::Command::new("pactl").args(["-f", "json", "list", what]).stdin(std::process::Stdio::null()).stderr(std::process::Stdio::null()).output().ok()?;
        serde_json::from_slice(&out.stdout).ok()
    };
    let ours = |v: &serde_json::Value| v.get("properties").and_then(|p| p.get("application.process.id")).and_then(serde_json::Value::as_str) == Some(pid);
    // pactl writes some numbers as strings
    let number = |v: &serde_json::Value| v.as_u64().or_else(|| v.as_str()?.parse().ok());
    let clients: Vec<u64> = list("clients")?.iter().filter(|c| ours(c)).filter_map(|c| c.get("index").and_then(number)).collect();
    list("sink-inputs")?
        .iter()
        .filter(|input| ours(input) || input.get("client").and_then(number).is_some_and(|c| clients.contains(&c)))
        // the newest stream is the one just opened
        .filter_map(|input| input.get("index").and_then(number))
        .max()
        .map(|i| i.to_string())
}

/// An output the user can pick: `id` is stored in the settings, `label` is shown.
#[derive(Clone, Debug)]
pub struct OutputDevice {
    pub id: String,
    pub label: String,
}

const CPAL_PREFIX: &str = "cpal:";

/// Output devices with their real names. On PipeWire/PulseAudio systems these are
/// the sinks ("`GoXLRMini` Music", …); otherwise the raw cpal devices are listed.
fn list_devices() -> Vec<OutputDevice> {
    let sinks = list_sinks();
    if !sinks.is_empty() {
        return sinks;
    }
    let host = cpal::default_host();
    let mut seen = std::collections::HashSet::new();
    host.output_devices()
        .map_or_default(|devices| {
            devices
                .filter_map(|d| d.description().ok())
                .filter(|desc| seen.insert(desc.to_string()))
                .map(|desc| OutputDevice {
                    id: format!("{CPAL_PREFIX}{desc}"),
                    label: device_label(&desc),
                })
                .collect()
        })
}

/// The name Windows shows for the device ("Music (`GoXLR` Mini)"), without the
/// type and interface suffixes cpal appends ("[Virtual] via Line").
fn device_label(desc: &cpal::DeviceDescription) -> String {
    let name = desc.name().to_string();
    desc.extended()
        .iter()
        .find(|line| line.starts_with(&name) || line.contains(&name))
        .cloned()
        .unwrap_or(name)
}

fn list_sinks() -> Vec<OutputDevice> {
    let Ok(out) = std::process::Command::new("pactl")
        .args(["-f", "json", "list", "sinks"])
        .output()
    else {
        return Vec::new();
    };
    if !out.status.success() {
        return Vec::new();
    }
    let Ok(value) = serde_json::from_slice::<serde_json::Value>(&out.stdout) else {
        return Vec::new();
    };
    value
        .as_array()
        .map_or_default(|sinks| {
            sinks
                .iter()
                .filter_map(|sink| {
                    let id = sink.get("name")?.as_str()?.to_string();
                    let label = sink
                        .get("description")
                        .and_then(|d| d.as_str())
                        .filter(|d| !d.is_empty())
                        .unwrap_or(&id)
                        .to_string();
                    Some(OutputDevice { id, label })
                })
                .collect()
        })
}


#[cfg(test)]
mod loudness_tests {
    use super::{Loudness, Normalize};

    #[test]
    fn the_gain_is_applied_but_never_past_the_peak() {
        let quiet_down = Loudness { gain_db: -6.0, peak: 1.0, album: None }.factor(Normalize::Track);
        assert!((quiet_down - 0.501).abs() < 0.01, "{quiet_down}");
        // +6 dB would clip a song whose peak is already at 0.9: it stops at 1/0.9
        let boost = Loudness { gain_db: 6.0, peak: 0.9, album: None }.factor(Normalize::Track);
        assert!((boost - 1.0 / 0.9).abs() < 0.001, "{boost}");
        assert!(Loudness { gain_db: 40.0, peak: 0.01, album: None }.factor(Normalize::Track) <= 4.0);
    }

    #[test]
    fn by_album_the_album_gain_counts_and_songs_without_one_keep_theirs() {
        let song = Loudness { gain_db: -9.0, peak: 1.0, album: Some((-6.0, 1.0)) };
        assert!((song.factor(Normalize::Album) - 0.501).abs() < 0.01);
        assert!((song.factor(Normalize::Track) - 0.355).abs() < 0.01);
        assert!((song.factor(Normalize::Off) - 1.0).abs() < f32::EPSILON);
        let alone = Loudness { album: None, ..song };
        assert!((alone.factor(Normalize::Album) - alone.factor(Normalize::Track)).abs() < f32::EPSILON);
    }
}

#[test]
fn startup_leaves_audio_devices_alone() {
    let (tx, rx) = mpsc::channel();
    let (events, received) = mpsc::channel();
    // An immediate shutdown runs startup synchronously without a timer or a sound server.
    drop(tx);
    let transition = Transition { mode: transition::TransitionMode::Off, seconds: 0.0 };
    audio_thread(&rx, &Events(events), 1.0, String::new(), EqShared::new(crate::eq::EqSettings::default()), transition, Normalize::Off);
    assert!(received.try_iter().next().is_none());
}

#[cfg(test)]
mod envelope_tests {
    use super::*;

    fn request(track_id: u64, url: &str) -> Request {
        let track = serde_json::from_value(serde_json::json!({ "id": track_id, "duration": 5 })).unwrap();
        Request { source: Source::File(url.into()), codec: None, track, quality: String::new(), loudness: None }
    }

    fn engine() -> Engine {
        let transition = Transition { mode: transition::TransitionMode::Off, seconds: 0.0 };
        Engine::new(1.0, String::new(), EqShared::new(crate::eq::EqSettings::default()), transition, Normalize::Off)
    }

    /// Plays `deck` to its end, as the mixer would, without any output.
    fn hear(deck: &mut Deck) {
        deck.out_rate.store(44_100, Ordering::Release);
        let ring = &mut deck.held.as_mut().unwrap().ring;
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            assert!(Instant::now() < deadline && deck.feed.status.failed().is_none());
            let is_over = deck.feed.status.finished();
            match ring.pop() {
                Ok(_) => {}
                Err(_) if is_over => break,
                Err(_) => std::thread::sleep(Duration::from_millis(1)),
            }
        }
    }

    /// Song, first second and number of values of each piece.
    fn told(events: &Receiver<AudioEv>) -> Vec<(u64, f64, usize)> {
        events.try_iter().filter_map(|ev| if let AudioEv::Envelope { track_id, from, values } = ev { Some((track_id, from, values.len())) } else { None }).collect()
    }

    #[test]
    fn loudness_does_not_wake_a_hidden_window() {
        assert!(AudioEv::Envelope { track_id: 7, from: 0.0, values: vec![9; 100] }.is_quiet());
        assert!(AudioEv::Progress { position: 1.0, duration: 2.0 }.is_quiet());
        assert!(!AudioEv::Paused(true).is_quiet() && !AudioEv::Ended.is_quiet());
        assert!(AudioEv::Audition(Audition::At { old: Some(1.0), new: None }).is_quiet());
        assert!(!AudioEv::Audition(Audition::Over { message: None }).is_quiet());
    }

    #[test]
    fn every_deck_tells_the_loudness_of_its_own_song() {
        let (tx, events) = mpsc::channel();
        let tx = Events(tx);
        let mut engine = engine();
        let [first, second, third] = [1.0, 2.0, 3.0].map(|secs| test_server(Arc::new(test_wav(44_100, secs)), true).0);
        engine.load(request(2, &second), true, 0.0);
        let (mut fading, slot) = engine.deck(request(1, &first), 0.0, Tempo::SAME, None);
        fading.held = Some(slot);
        engine.fading.push(fading);
        engine.preload(request(3, &third), Follow::AsSet);
        for deck in engine.fading.iter_mut().chain(&mut engine.cur).chain(&mut engine.next) {
            hear(deck);
        }
        engine.collect(&tx);
        let mut pieces = told(&events);
        pieces.sort_by_key(|piece| piece.0);
        assert_eq!(pieces, [(1, 0.0, 100), (2, 0.0, 200), (3, 0.0, 300)]);
        engine.collect(&tx);
        assert_eq!(told(&events), []);
    }

    #[test]
    fn a_deck_that_goes_tells_what_it_has_measured() {
        let (tx, events) = mpsc::channel();
        let tx = Events(tx);
        let (url, _) = test_server(Arc::new(test_wav(44_100, 5.0)), true);
        let mut engine = engine();
        engine.load(request(7, &url), true, 0.0);
        hear(engine.cur.as_mut().unwrap());
        handle(AudioCmd::Seek(2.0), &mut engine, &tx);
        assert_eq!(told(&events), [(7, 0.0, 500)]);

        hear(engine.cur.as_mut().unwrap());
        engine.preload(request(8, &url), Follow::AsSet);
        hear(engine.next.as_mut().unwrap());
        handle(AudioCmd::ClearPreload, &mut engine, &tx);
        assert_eq!(told(&events), [(7, 2.0, 300), (8, 0.0, 500)]);

        engine.preload(request(9, &url), Follow::AsSet);
        hear(engine.next.as_mut().unwrap());
        handle(AudioCmd::Stop, &mut engine, &tx);
        assert_eq!(told(&events), [(9, 0.0, 500)]);
    }

    #[test]
    fn a_deck_that_ends_while_the_events_are_read_loses_nothing() {
        let (tx, events) = mpsc::channel();
        let tx = Events(tx);
        let (url, _) = test_server(Arc::new(test_wav(44_100, 5.0)), true);
        let mut engine = engine();
        engine.load(request(7, &url), true, 0.0);
        // what is measured before this is there to be collected too early
        engine.follow(&tx, |engine| {
            let deck = engine.cur.as_mut().unwrap();
            hear(deck);
            vec![MixEv::Ended { id: deck.id }]
        });
        assert!(engine.cur.is_none());
        assert_eq!(told(&events), [(7, 0.0, 500)]);
    }

    #[test]
    fn playback_is_fed_or_it_is_not() {
        const MIB: u64 = 1024 * 1024;
        for was in [true, false] {
            assert!(fed(was, &[]));
            assert_eq!(fed(was, &[Some((5 * MIB / 2, false))]), was);
            assert!(!fed(was, &[Some((MIB, false))]));
            assert!(fed(was, &[Some((3 * MIB, false))]));
            assert!(fed(was, &[Some((100_000, true))]));
            assert!(!fed(was, &[Some((4 * MIB, false)), Some((MIB, false))]));
            assert!(!fed(was, &[Some((MIB, false)), Some((4 * MIB, false))]));
            assert_eq!(fed(was, &[Some((4 * MIB, false)), Some((2 * MIB, false))]), was);
            assert!(!fed(was, &[None]));
            assert!(!fed(was, &[Some((0, true)), None]));
        }
    }

    #[test]
    fn news_about_the_supply_wakes_a_window_that_rests() {
        assert!([true, false].iter().all(|is_fed| !AudioEv::Fed { is_fed: *is_fed, ran_short: false }.is_quiet()));
    }

    #[test]
    fn only_a_stream_that_had_been_ahead_runs_short() {
        let (tx, events) = mpsc::channel();
        let tx = Events(tx);
        let told = || events.try_iter().filter_map(|ev| if let AudioEv::Fed { is_fed, ran_short } = ev { Some((is_fed, ran_short)) } else { None }).collect::<Vec<_>>();
        let next = |engine: &mut Engine| {
            let deadline = Instant::now() + Duration::from_secs(20);
            loop {
                engine.tell_fed(&tx);
                let told = told();
                if !told.is_empty() {
                    return told;
                }
                assert!(Instant::now() < deadline, "nothing was told");
                std::thread::sleep(Duration::from_millis(2));
            }
        };
        let wav = test_wav(44_100, 40.0);
        let (url, ..) = test_silent_server(Some((wav.len(), wav[..4 * 1024 * 1024].to_vec())));
        let mut engine = engine();
        engine.load(request(7, &url), true, 0.0);
        assert_eq!(next(&mut engine), [(false, false)], "a new song");
        assert_eq!(next(&mut engine), [(true, false)]);
        handle(AudioCmd::Seek(1.0), &mut engine, &tx);
        assert_eq!(next(&mut engine), [(false, false)], "a seek");
        assert_eq!(next(&mut engine), [(true, false)]);
        let (silent, ..) = test_silent_server(None);
        engine.preload(request(8, &silent), Follow::AsSet);
        assert_eq!(next(&mut engine), [(false, false)], "the next song");
        // the first jump in a stream that is being opened
        let opens = engine.next.as_mut().unwrap();
        assert!(!opens.runs_short(Some((FED, false))) && !opens.runs_short(Some((0, false))));
        handle(AudioCmd::ClearPreload, &mut engine, &tx);
        assert_eq!(next(&mut engine), [(true, false)]);

        let deck = engine.cur.as_mut().unwrap();
        deck.out_rate.store(44_100, Ordering::Release);
        let ring = &mut deck.held.as_mut().unwrap().ring;
        let deadline = Instant::now() + Duration::from_secs(20);
        while deck.feed.status.ahead().unwrap().0 >= HUNGRY {
            assert!(Instant::now() < deadline);
            if ring.pop().is_err() {
                std::thread::sleep(Duration::from_millis(1));
            }
        }
        assert_eq!(next(&mut engine), [(false, true)]);
    }

    #[test]
    fn the_engine_tells_when_others_may_load() {
        let (tx, events) = mpsc::channel();
        let tx = Events(tx);
        let answers = |engine: &mut Engine| {
            engine.tick(&tx);
            events.try_iter().filter_map(|ev| if let AudioEv::Fed { is_fed, .. } = ev { Some(is_fed) } else { None }).collect::<Vec<_>>()
        };
        let mut engine = engine();
        assert!(answers(&mut engine).is_empty());
        let (silent, ..) = test_silent_server(None);
        engine.load(request(7, &silent), true, 0.0);
        assert_eq!(answers(&mut engine), [false]);
        assert!(answers(&mut engine).is_empty());
        handle(AudioCmd::Halt, &mut engine, &tx);
        assert_eq!(answers(&mut engine), [true]);
        assert!(answers(&mut engine).is_empty());
        engine.preload(request(8, &silent), Follow::AsSet);
        assert_eq!(answers(&mut engine), [false]);
        handle(AudioCmd::ClearPreload, &mut engine, &tx);
        assert_eq!(answers(&mut engine), [true]);

        // from disk, even if the file is not there; `tick` would open the sound card for one that is
        let key = crate::download::crypto::Key::derive(&[1; 32], 1);
        let saved = crate::download::Local { path: "/nowhere".into(), track_id: 9, key, segments: None };
        engine.load(Request { source: Source::Local(saved), ..request(9, "") }, true, 0.0);
        engine.tell_fed(&tx);
        assert!(engine.fed);
    }
}

/// The engine and its mixer, with a song whose server goes away in the middle.
#[cfg(test)]
mod broken_stream_tests {
    use super::output::Listener;
    use super::*;

    const RATE: u32 = 44_100;
    /// More than a ring holds.
    const ARRIVES: f64 = 3.0;

    struct Player {
        engine: Engine,
        listener: Listener,
        tx: Events,
        events: Receiver<AudioEv>,
    }

    fn request(track_id: u64, url: &str) -> Request {
        let track = serde_json::from_value(serde_json::json!({ "id": track_id, "duration": 10 })).unwrap();
        Request { source: Source::File(url.into()), codec: None, track, quality: String::new(), loudness: None }
    }

    fn breaks_off() -> String {
        let wav = test_wav(RATE, 10.0);
        test_broken_server(wav.len(), wav[..(ARRIVES * f64::from(RATE)) as usize * 4].to_vec())
    }

    fn good(seconds: f64) -> String {
        test_server(Arc::new(test_wav(RATE, seconds)), true).0
    }

    impl Player {
        fn new() -> Self {
            let transition = Transition { mode: transition::TransitionMode::Off, seconds: 0.0 };
            let mut engine = Engine::new(1.0, String::new(), EqShared::new(crate::eq::EqSettings::default()), transition, Normalize::Off);
            #[cfg(target_os = "linux")]
            {
                engine.rates.clock = Some((Some(server::Clock { default: RATE, allowed: Vec::new() }), Instant::now()));
            }
            let (output, listener) = Output::to_a_listener(RATE);
            engine.output = Some(output);
            let (tx, events) = mpsc::channel();
            Self { engine, listener, tx: Events(tx), events }
        }

        /// Plays the song that breaks off for a second.
        fn a_second_in() -> Self {
            let mut player = Self::new();
            player.engine.load(request(7, &breaks_off()), true, 0.0);
            assert_eq!(player.until_told(), ["started 7"]);
            let mut heard = 0;
            player.until("a second was heard", |player| {
                heard += player.listener.hear(441);
                heard >= RATE as usize
            });
            player
        }

        /// The download has given up, and what had arrived waits in the ring.
        fn given_up() -> Self {
            let mut player = Self::a_second_in();
            player.until_it_gives_up();
            player
        }

        fn until_it_gives_up(&mut self) {
            let status = self.engine.cur.as_ref().unwrap().feed.status.clone();
            self.until("it gives up", |_| status.failed().is_some());
        }

        fn told(&mut self) -> Vec<String> {
            self.engine.tick(&self.tx);
            let name = |ev| match ev {
                AudioEv::Started { track, .. } => Some(format!("started {}", track.id)),
                AudioEv::BrokeOff { track_id: 7 | 8, at, is_saved: false, is_lost, .. } => {
                    Some(format!("{} at {at:.1}", if is_lost { "lost" } else { "broke off" }))
                }
                AudioEv::Ended => Some("ended".into()),
                AudioEv::Error { is_lost, .. } => Some(if is_lost { "lost".into() } else { "error".into() }),
                AudioEv::PreloadFailed { track_id } => Some(format!("no {track_id}")),
                _ => None,
            };
            self.events.try_iter().filter_map(name).collect()
        }

        #[track_caller]
        fn until(&mut self, what: &str, mut holds: impl FnMut(&mut Self) -> bool) {
            let deadline = Instant::now() + Duration::from_secs(30);
            while !holds(self) {
                assert!(Instant::now() < deadline, "{what}");
                assert_eq!(self.told(), [""; 0], "{what}");
                std::thread::sleep(Duration::from_millis(1));
            }
        }

        #[track_caller]
        fn until_told(&mut self) -> Vec<String> {
            let deadline = Instant::now() + Duration::from_secs(30);
            loop {
                let told = self.told();
                if !told.is_empty() {
                    return told;
                }
                assert!(Instant::now() < deadline, "nothing was told");
                std::thread::sleep(Duration::from_millis(1));
            }
        }

        /// Listens until something is told; that and the seconds of music until then.
        #[track_caller]
        fn hear_on(&mut self) -> (Vec<String>, f64) {
            let deadline = Instant::now() + Duration::from_secs(30);
            let mut heard = 0;
            loop {
                heard += self.listener.hear(441);
                let told = self.told();
                if !told.is_empty() {
                    // the limiter looks ahead, so the last frames come a little later
                    heard += self.listener.hear(441);
                    return (told, heard as f64 / f64::from(RATE));
                }
                assert!(Instant::now() < deadline, "nothing was told after {heard} frames");
                std::thread::sleep(Duration::from_millis(1));
            }
        }

        /// Neither a sound nor news for as long as it could take.
        #[track_caller]
        fn stays_quiet(&mut self) {
            for _ in 0..200 {
                assert_eq!(self.told(), [""; 0]);
                assert_eq!(self.listener.hear(441), 0);
            }
        }
    }

    #[test]
    fn what_has_arrived_is_heard_before_a_song_is_given_up() {
        let mut player = Player::given_up();
        assert!(player.engine.cur.is_some());
        let (told, heard) = player.hear_on();
        assert_eq!(told, ["lost at 3.0"]);
        assert!((heard - (ARRIVES - 1.0)).abs() < 0.05, "{heard} s after the first");
        player.stays_quiet();
    }

    #[test]
    fn a_song_that_begins_in_the_middle_breaks_off_at_its_own_place() {
        let mut player = Player::new();
        player.engine.load(request(7, &breaks_off()), true, 1.5);
        assert_eq!(player.until_told(), ["started 7"]);
        assert_eq!(player.hear_on().0, ["lost at 3.0"]);
    }

    #[test]
    fn a_song_loaded_again_goes_on_where_the_sound_ended() {
        let mut player = Player::new();
        player.engine.load(request(7, &breaks_off()), true, 0.0);
        assert_eq!(player.until_told(), ["started 7"]);
        let (told, before) = player.hear_on();
        assert_eq!(told, ["lost at 3.0"]);
        player.engine.load(request(7, &good(10.0)), true, ARRIVES);
        assert_eq!(player.until_told(), ["started 7"]);
        let (told, after) = player.hear_on();
        assert_eq!(told, ["ended"]);
        assert!((before + after - 10.0).abs() < 0.1, "{before} s and {after} s");
    }

    #[test]
    fn a_place_the_server_does_not_give_any_more_is_a_break() {
        let wav = test_wav(RATE, 10.0);
        let (url, _) = crate::tidal::test_server::serve(|_| (403, String::new()));
        let mut player = Player::new();
        player.engine.load(request(7, &test_server(Arc::new(wav), true).0), true, 0.0);
        assert_eq!(player.until_told(), ["started 7"]);
        player.engine.cur.as_mut().unwrap().req.source = Source::File(url);
        handle(AudioCmd::Seek(8.0), &mut player.engine, &player.tx);
        assert_eq!(player.hear_on().0, ["broke off at 8.0"]);
    }

    /// A room says when a song is over by adding up the lengths that the engine tells.
    #[test]
    fn songs_that_follow_each_other_stay_with_the_clock_of_a_room() {
        // with the seconds that TIDAL would name; there, 434 frames follow a song
        let low = || (test_padded(true, 2 * (2500 + 481), 434, false), 9);
        let high = || (test_padded(false, 5000, 434, false), 5);
        let lossless = (test_flac(50, |_| 0), 5);
        for (name, files) in [("High", [high(), high(), high(), high()]), ("Low", [low(), low(), low(), low()]), ("Low, High, FLAC, Low", [low(), high(), lossless, low()])] {
            for fade in [0.0, 1.0] {
                follow_a_room(&format!("{name}, fade {fade}"), &files, fade);
            }
        }
    }

    #[test]
    fn the_app_hears_at_which_rate_a_song_is_decoded() {
        let mut player = Player::new();
        player.engine.load(request(7, &test_server(Arc::new(test_padded(true, 2 * (2500 + 481), 434, false)), true).0), true, 0.0);
        let deadline = Instant::now() + Duration::from_secs(30);
        let told = loop {
            assert!(Instant::now() < deadline, "nothing was told");
            player.engine.tick(&player.tx);
            if let Ok(AudioEv::Started { rate, decoded_rate, .. }) = player.events.recv_timeout(Duration::from_millis(1)) {
                break (rate, decoded_rate);
            }
        };
        assert_eq!(told, (44_100, 22_050));
    }

    /// With a crossfade each song begins that much sooner.
    #[track_caller]
    fn follow_a_room(name: &str, files: &[(Vec<u8>, u32)], fade: f32) {
        const FRAMES: usize = 441;
        let mut player = Player::new();
        if fade > 0.0 {
            player.engine.transition = Transition { mode: transition::TransitionMode::Crossfade, seconds: fade };
        }
        let mut songs = (1..).zip(files).map(|(id, (file, seconds))| {
            let mut song = request(id, &test_server(Arc::new(file.clone()), true).0);
            song.track.duration = *seconds;
            song
        });
        player.engine.load(songs.next().unwrap(), true, 0.0);
        let (mut mixed, mut begins, mut length, mut playing) = (0, None, 0.0, 0);
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            assert!(Instant::now() < deadline, "{name}: song {playing} does not end");
            player.engine.tick(&player.tx);
            for event in player.events.try_iter() {
                if let AudioEv::Started { track, duration, start, .. } = event {
                    assert_eq!((track.id, start), (playing + 1, 0.0), "{name}");
                    playing = track.id;
                    begins = begins.map(|begins| begins + length - f64::from(fade));
                    length = duration;
                    if let Some(next) = songs.next() {
                        player.engine.preload(next, Follow::AsSet);
                    }
                }
            }
            let Some(cur) = player.engine.cur.as_ref().filter(|_| playing > 0) else { continue };
            let played = cur.played.load(Ordering::Relaxed);
            let is_ready = |deck: &Deck, frames| deck.held.is_none() && deck.feed.status.written() >= frames;
            let is_next_ready = player.engine.next.as_ref().is_none_or(|next| is_ready(next, FRAMES as u64) && (fade == 0.0 || player.engine.planned));
            // an empty ring would be a pause
            let goes_on = is_next_ready && (is_ready(cur, played + FRAMES as u64) || cur.feed.status.finished());
            if played > 0 && cur.req.track.id == playing {
                let now = mixed as f64 / f64::from(RATE);
                let position = cur.position(RATE);
                let expected = now - *begins.get_or_insert(now - position);
                assert!((position - expected).abs() < 0.001, "{name}: song {playing} is at {position}, the room at {expected}");
                if playing == files.len() as u64 && position > 1.0 {
                    break;
                }
            }
            if goes_on {
                player.listener.hear(FRAMES);
                mixed += FRAMES;
            } else {
                std::thread::sleep(Duration::from_millis(1));
            }
        }
    }

    #[test]
    fn a_song_that_follows_goes_on_in_the_app_if_there_is_no_output() {
        let mut player = Player::new();
        player.engine.load(request(7, &good(1.0)), true, 0.0);
        assert_eq!(player.until_told(), ["started 7"]);
        player.engine.cur.as_mut().unwrap().announce = Some((true, 0.0, Some(true)));
        player.engine.fail_to_open(&player.tx, "no device");
        assert_eq!(player.events.try_iter().map(|ev| matches!(ev, AudioEv::Ended)).collect::<Vec<_>>(), [false, true]);
        assert!(player.engine.cur.is_none());
    }

    #[test]
    fn the_next_song_does_not_begin_by_itself_when_one_breaks_off() {
        let mut player = Player::a_second_in();
        player.engine.preload(request(8, &good(5.0)), Follow::AsSet);
        player.until("the mixer has it", |player| player.engine.next.as_ref().is_some_and(|next| next.held.is_none()));
        player.until_it_gives_up();
        assert_eq!(player.hear_on().0, ["lost at 3.0"]);
        assert!(player.engine.next.is_none());
        player.stays_quiet();
    }

    #[test]
    fn a_seek_or_another_song_takes_the_place_of_the_rest() {
        let mut player = Player::given_up();
        player.listener.hear(441);
        player.engine.cur.as_mut().unwrap().req.source = Source::File(good(3.0));
        handle(AudioCmd::Seek(1.0), &mut player.engine, &player.tx);
        let (told, heard) = player.hear_on();
        assert_eq!(told, ["ended"]);
        assert!((heard - 2.0).abs() < 0.05, "{heard}");
        player.stays_quiet();

        let mut player = Player::given_up();
        player.listener.hear(441);
        player.engine.load(request(8, &good(2.0)), true, 0.0);
        assert_eq!(player.hear_on().0, ["started 8"]);
        assert_eq!(player.hear_on().0, ["ended"]);

        // the server is still not there
        let mut player = Player::given_up();
        handle(AudioCmd::Seek(1.0), &mut player.engine, &player.tx);
        assert_eq!(player.hear_on().0, ["lost at 1.0"]);
        player.stays_quiet();
    }

    #[test]
    fn a_paused_song_that_breaks_off_waits_for_play() {
        let mut player = Player::a_second_in();
        handle(AudioCmd::Pause, &mut player.engine, &player.tx);
        // the ramp of the pause
        player.listener.hear(1000);
        player.until_it_gives_up();
        player.stays_quiet();
        handle(AudioCmd::Toggle, &mut player.engine, &player.tx);
        let (told, heard) = player.hear_on();
        assert_eq!(told, ["lost at 3.0"]);
        assert!((heard - (ARRIVES - 1.0)).abs() < 0.05, "{heard} s after the pause");

        // with nothing left to hear
        let mut player = Player::a_second_in();
        handle(AudioCmd::Pause, &mut player.engine, &player.tx);
        player.listener.hear(1000);
        player.engine.cur.as_mut().unwrap().req.source = Source::File(TEST_NOBODY.into());
        handle(AudioCmd::Seek(1.0), &mut player.engine, &player.tx);
        player.until_it_gives_up();
        player.stays_quiet();
        handle(AudioCmd::Toggle, &mut player.engine, &player.tx);
        assert_eq!(player.hear_on().0, ["lost at 1.0"]);
        player.stays_quiet();
    }

    #[test]
    fn a_song_that_never_began_is_given_up_at_once() {
        for play in [true, false] {
            let mut player = Player::new();
            player.engine.load(request(7, TEST_NOBODY), play, 0.0);
            assert_eq!(player.until_told(), ["lost"], "play: {play}");
        }
        let mut player = Player::a_second_in();
        handle(AudioCmd::Pause, &mut player.engine, &player.tx);
        player.engine.preload(request(8, TEST_NOBODY), Follow::AsSet);
        assert_eq!(player.until_told(), ["no 8"]);
        assert!(player.engine.cur.is_some());
    }

    #[test]
    fn a_song_was_not_broken_off_by_the_one_that_follows() {
        let mut player = Player::new();
        player.engine.load(request(7, &good(1.0)), true, 0.0);
        player.engine.preload(request(8, TEST_NOBODY), Follow::AsSet);
        assert_eq!(player.until_told(), ["started 7"]);
        assert_eq!(player.hear_on().0, ["lost", "ended"]);
        player.stays_quiet();
    }

    #[test]
    fn a_song_that_breaks_off_in_a_crossfade_is_gone_after_it() {
        let mut player = Player::new();
        player.engine.transition = Transition { mode: transition::TransitionMode::Crossfade, seconds: 2.0 };
        let wav = test_wav(RATE, 10.0);
        // half a second of it is left when the fade begins
        let url = test_broken_server(wav.len(), wav[..RATE as usize * 4 / 2 * 17].to_vec());
        player.engine.load(request(7, &url), true, 0.0);
        player.engine.preload(request(8, &good(5.0)), Follow::AsSet);
        assert_eq!(player.until_told(), ["started 7"]);
        player.until("the mixer has the next one", |player| player.engine.next.as_ref().is_some_and(|next| next.held.is_none()));
        assert_eq!(player.hear_on().0, ["started 8"]);
        assert_eq!(player.engine.fading.len(), 1);
        for _ in 0..210 {
            player.listener.hear(441);
            assert_eq!(player.told(), [""; 0]);
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(player.engine.fading.is_empty());
        assert_eq!(player.hear_on().0, ["ended"]);
        assert!(!player.engine.active());
    }

    /// A jam starts a song once enough of it, or all there is, waits in the buffer.
    #[test]
    fn nothing_more_comes_from_a_stream_that_broke_off() {
        let mut player = Player::new();
        let wav = test_wav(RATE, 10.0);
        let url = test_broken_server(wav.len(), wav[..RATE as usize].to_vec());
        player.engine.load(request(7, &url), false, 0.0);
        let deadline = Instant::now() + Duration::from_secs(30);
        let secs = loop {
            player.engine.tick(&player.tx);
            let complete = player.events.try_iter().find_map(|ev| if let AudioEv::Buffered { secs, complete: true, .. } = ev { Some(secs) } else { None });
            if let Some(secs) = complete {
                break secs;
            }
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(5));
        };
        assert!(secs > 0.1 && secs < 0.3, "{secs}");
    }
}

/// The latency of an output reading: as reported, or a buffer's length if nothing was (ns).
fn latency_ns(snap: ClockSnap, rate: u32) -> u64 {
    if snap.latency_ns > 0 {
        snap.latency_ns
    } else {
        snap.buffer.saturating_mul(1_000_000_000) / u64::from(rate.max(1))
    }
}

fn frames_in(d: Duration, rate: u32) -> u64 {
    u64::try_from(d.as_nanos() * u128::from(rate) / 1_000_000_000).unwrap_or(u64::MAX)
}

/// The output frame that is heard at `at`; a moment already past is the next frame.
fn target_frame(snap: ClockSnap, epoch: Instant, at: Instant, rate: u32, now: Instant) -> u64 {
    if snap.at_ns == 0 {
        // no callback yet: the first one comes about now
        return frames_in(at.saturating_duration_since(now), rate);
    }
    let first_heard = epoch + Duration::from_nanos(snap.at_ns + latency_ns(snap, rate));
    snap.frames + frames_in(at.saturating_duration_since(first_heard), rate)
}

/// Whether the buffer of a waiting deck changed enough to be told.
fn buffer_news(told: Option<(u64, f64, bool)>, now: (u64, f64, bool)) -> bool {
    told.is_none_or(|(id, secs, complete)| id != now.0 || complete != now.2 || (secs - now.1).abs() >= 0.05)
}

/// The start that has a deck standing at `deck` (s) heard at the spot `pos` would have been at
/// `at`: `None` if it is too far off for that, or too soon to start any sooner.
fn shifted_start(deck: f64, pos: f64, at: Instant, now: Instant) -> Option<Instant> {
    const MOST: f64 = 0.020;
    const LEAD: Duration = Duration::from_millis(100);
    let off = deck - pos;
    if !off.is_finite() || off.abs() > MOST {
        return None;
    }
    let by = Duration::from_secs_f64(off.abs());
    if off >= 0.0 {
        Some(at + by)
    } else {
        at.checked_sub(by).filter(|t| *t >= now + LEAD)
    }
}

/// When the end of the last callback's buffer (where a deck's position stands) is heard.
fn heard_at(snap: ClockSnap, epoch: Instant, rate: u32) -> Option<Instant> {
    if snap.at_ns == 0 {
        return None;
    }
    let buffer_ns = snap.buffer.saturating_mul(1_000_000_000) / u64::from(rate.max(1));
    Some(epoch + Duration::from_nanos(snap.at_ns + latency_ns(snap, rate) + buffer_ns))
}

#[cfg(test)]
mod start_tests {
    use super::*;
    use crate::audio::output::ClockSnap;

    #[test]
    fn start_at_converts_instants_to_frames() {
        let epoch = Instant::now();
        let snap = ClockSnap { frames: 48_000, at_ns: 1_000_000_000, latency_ns: 20_000_000, buffer: 960 };
        let at = epoch + Duration::from_millis(1520);
        assert_eq!(target_frame(snap, epoch, at, 48_000, Instant::now()), 48_000 + 24_000);
    }

    #[test]
    fn timing_without_timestamps_falls_back() {
        let epoch = Instant::now();
        // no latency reported: a buffer's worth (960 frames = 20 ms) stands in
        let snap = ClockSnap { frames: 48_000, at_ns: 1_000_000_000, latency_ns: 0, buffer: 960 };
        let at = epoch + Duration::from_millis(1520);
        assert_eq!(target_frame(snap, epoch, at, 48_000, Instant::now()), 48_000 + 24_000);
    }

    #[test]
    fn a_start_in_the_past_is_now() {
        let epoch = Instant::now();
        let snap = ClockSnap { frames: 48_000, at_ns: 1_000_000_000, latency_ns: 20_000_000, buffer: 960 };
        assert_eq!(target_frame(snap, epoch, epoch, 48_000, Instant::now()), 48_000);
    }

    #[test]
    fn before_the_first_callback_the_start_counts_from_now() {
        let now = Instant::now();
        let snap = ClockSnap::default();
        let at = now + Duration::from_millis(500);
        assert_eq!(target_frame(snap, now, at, 48_000, now), 24_000);
    }

    #[test]
    fn a_deck_a_little_off_moves_the_start_instead() {
        let now = Instant::now();
        let at = now + Duration::from_millis(500);
        // 10 ms ahead: the start waits those 10 ms, and the room's spot is heard at `at`
        assert_eq!(shifted_start(10.010, 10.0, at, now), Some(at + Duration::from_millis(10)));
        // 10 ms behind: it starts 10 ms sooner
        assert_eq!(shifted_start(9.990, 10.0, at, now), at.checked_sub(Duration::from_millis(10)));
        // too far off, or too soon to move it sooner: seek
        assert_eq!(shifted_start(10.5, 10.0, at, now), None);
        assert_eq!(shifted_start(9.990, 10.0, now + Duration::from_millis(30), now), None);
    }

    #[test]
    fn a_buffer_is_told_only_when_it_changed() {
        assert!(buffer_news(None, (1, 0.0, false)));
        assert!(!buffer_news(Some((1, 2.0, false)), (1, 2.0, false)), "a full or stalled buffer says nothing");
        assert!(!buffer_news(Some((1, 2.0, false)), (1, 2.01, false)));
        assert!(buffer_news(Some((1, 2.0, false)), (1, 2.1, false)));
        assert!(buffer_news(Some((1, 2.0, false)), (1, 2.0, true)));
        assert!(buffer_news(Some((1, 2.0, false)), (2, 2.0, false)));
    }

    #[test]
    fn heard_positions_are_dated() {
        let epoch = Instant::now();
        // the deck is 10 s in at the end of the last callback's buffer
        let snap = ClockSnap { frames: 48_000, at_ns: 1_000_000_000, latency_ns: 20_000_000, buffer: 960 };
        assert_eq!(heard_at(snap, epoch, 48_000), Some(epoch + Duration::from_millis(1040)));
        assert_eq!(heard_at(ClockSnap::default(), epoch, 48_000), None);
    }
}
