//! The engine and its mixer while one song goes over into the next as a [`Mix`] says.

use super::output::Listener;
use super::*;
use crate::eq::{EqChain, EqSettings};
use crate::transition::{Curve, Kind, Mix, Repeat, TransitionMode, Voice};

const RATE: u32 = 44_100;
/// What the limiter holds back, at most.
const DELAY: usize = 96;
/// Frames of each callback.
const BUFFER: usize = 441;
/// So much later comes what follows a [`MixCmd::Hush`] while something sounds: 992 frames, and up to the next callback.
const HUSH: usize = (output::HUSH_FRAMES as usize).div_ceil(BUFFER) * BUFFER;

/// What the engine said, without what depends on the clock on the wall.
#[derive(Clone, Debug, PartialEq)]
enum Said {
    Entered(u64),
    Started { id: u64, fade: f32, start: f64, playing: bool },
    PreloadFailed(u64),
    BrokeOff(u64),
    Ended,
    Paused(bool),
    OutputFailed,
    Error,
    /// A preview is, and whether there was a message.
    Over(bool),
}
use Said::{Ended, Entered, Over, PreloadFailed};

pub struct Stage {
    engine: Engine,
    listener: Listener,
    tx: Events,
    events: Receiver<AudioEv>,
    /// Everything heard, and at which frame of it each thing was said.
    heard: Vec<[f32; 2]>,
    said: Vec<(usize, Said)>,
    /// The frame, the position and the length of each `Progress`.
    progress: Vec<(usize, f64, f64)>,
    /// The frame of each `Audition::At`, with the places of the old and the new song.
    places: Vec<(usize, Option<f64>, Option<f64>)>,
    /// The songs whose loudness was told.
    measured: Vec<u64>,
    /// What was said about the supply during a preview.
    fed: Vec<bool>,
    is_preview: bool,
    wire: Option<Wire>,
}

/// Lies between the engine and the mixer and counts the slots that go there and come back.
struct Wire {
    from_engine: rtrb::Consumer<MixCmd>,
    to_mixer: rtrb::Producer<MixCmd>,
    from_mixer: rtrb::Consumer<MixEv>,
    to_engine: rtrb::Producer<MixEv>,
    given: Vec<u64>,
    back: Vec<u64>,
}

impl Wire {
    fn new(output: &mut Output) -> Self {
        let (cmds, from_engine) = rtrb::RingBuffer::new(64);
        let (to_engine, events) = rtrb::RingBuffer::new(64);
        let to_mixer = std::mem::replace(&mut output.cmds, cmds);
        let from_mixer = std::mem::replace(&mut output.events, events);
        Self { from_engine, to_mixer, from_mixer, to_engine, given: Vec::new(), back: Vec::new() }
    }

    fn carry(&mut self) {
        while let Ok(cmd) = self.from_engine.pop() {
            if let MixCmd::Start(slot) | MixCmd::Queue(slot) = &cmd {
                self.given.push(slot.id);
            }
            assert!(self.to_mixer.push(cmd).is_ok());
        }
        while let Ok(event) = self.from_mixer.pop() {
            if let MixEv::Done(slot) = &event {
                self.back.push(slot.id);
            }
            assert!(self.to_engine.push(event).is_ok());
        }
    }
}

fn level(value: f32) -> impl Fn(u32) -> i16 {
    move |_| (value * 32_768.0) as i16
}

/// A song of so many seconds, about, in FLAC.
fn song(id: u64, seconds: f64, sample: impl Fn(u32) -> i16) -> Request {
    let blocks = (seconds * f64::from(RATE) / 4096.0).ceil() as u8;
    served(id, test_flac(blocks, sample), seconds)
}

fn served(id: u64, file: Vec<u8>, seconds: f64) -> Request {
    at(id, &test_server(Arc::new(file), true).0, seconds)
}

fn at(id: u64, url: &str, seconds: f64) -> Request {
    let track = serde_json::from_value(serde_json::json!({ "id": id, "duration": seconds.ceil() as u32 })).unwrap();
    Request { source: Source::File(url.into()), codec: None, track, quality: String::new(), loudness: None }
}

/// The first seconds of a song of 10, after which its server is gone. A ring holds 2.2 s.
fn breaks_off(id: u64, after: f64, value: f32) -> Request {
    let file = test_flac(108, level(value));
    at(id, &test_broken_server(file.len(), file[..(after * f64::from(RATE)) as usize * 4].to_vec()), 10.0)
}

/// The same, but the server goes when the sender does. Until then the rest comes byte by byte, as the loader gives up a
/// silent server.
fn breaks_off_when_told(id: u64, after: f64, value: f32) -> (Request, Sender<()>) {
    use std::io::{Read as _, Write as _};
    let file = test_flac(108, level(value));
    let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/t", server.local_addr().unwrap());
    let (stays, told) = mpsc::channel();
    std::thread::spawn(move || {
        let (mut stream, _) = server.accept().unwrap();
        let mut request = Vec::new();
        let mut byte = [0u8; 1];
        while !request.ends_with(b"\r\n\r\n") && stream.read(&mut byte).is_ok_and(|n| n == 1) {
            request.push(byte[0]);
        }
        let (there, rest) = file.split_at((after * f64::from(RATE)) as usize * 4);
        let _ = stream.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n", file.len()).as_bytes());
        let _ = stream.write_all(there);
        for byte in rest.chunks(1) {
            if told.recv_timeout(Duration::from_millis(100)) != Err(mpsc::RecvTimeoutError::Timeout) {
                break;
            }
            let _ = stream.write_all(byte);
        }
        drop(stream);
        server.incoming().for_each(drop);
    });
    (at(id, &url, 10.0), stays)
}

fn mix(kind: Kind, leave: f64) -> Mix {
    let voice = |from, to| Voice { volume: Curve::new(&[(0.0, from), (1.0, to)]), ..Voice::PLAIN };
    let tempo = Tempo { speed: 1.06, hold: 2.0, glide: 1.5 };
    let whole = Mix { kind, leave, length: 2.0, takeover: 0.5, old: voice(1.0, 0.0), new: voice(0.0, 1.0), repeat: None, enter: 1.25, tempo };
    match kind {
        Kind::Blend | Kind::Fade => whole,
        Kind::Rise => Mix { takeover: 0.6, ..whole },
        Kind::Drop => Mix { takeover: 1.0, tempo: Tempo::SAME, repeat: Some(Repeat { every: 0.4, level: 0.3 }), ..whole },
        Kind::Echo => Mix { length: 0.0, takeover: 0.0, old: Voice::PLAIN, new: Voice::PLAIN, tempo: Tempo::SAME, repeat: Some(Repeat { every: 0.4, level: 0.6 }), ..whole },
        Kind::Crossfade => Mix { tempo: Tempo::SAME, ..whole },
    }
}

const KINDS: [Kind; 6] = [Kind::Blend, Kind::Rise, Kind::Drop, Kind::Echo, Kind::Crossfade, Kind::Fade];

fn frames(seconds: f64) -> usize {
    (seconds * f64::from(RATE)).round() as usize
}

impl Stage {
    fn new(mode: TransitionMode) -> Self {
        Self::at_rate(mode, RATE)
    }

    fn at_rate(mode: TransitionMode, rate: u32) -> Self {
        let transition = Transition { mode, seconds: 1.0 };
        let mut engine = Engine::new(1.0, String::new(), EqShared::new(EqSettings::default()), transition, Normalize::Off);
        let (output, listener) = Output::to_a_listener(rate);
        engine.output = Some(output);
        let (tx, events) = mpsc::channel();
        let mut stage = Self {
            engine,
            listener,
            tx: Events(tx),
            events,
            heard: Vec::new(),
            said: Vec::new(),
            progress: Vec::new(),
            places: Vec::new(),
            measured: Vec::new(),
            fed: Vec::new(),
            is_preview: false,
            wire: None,
        };
        stage.allow(&[]);
        stage
    }

    /// The rates the sound server takes besides its own.
    fn allow(&mut self, rates: &[u32]) {
        #[cfg(target_os = "linux")]
        {
            self.engine.rates.clock = Some((Some(server::Clock { default: RATE, allowed: rates.to_vec() }), Instant::now()));
        }
    }

    /// Song 1 has begun, song 2 waits.
    fn with(first: Request, second: Request, follow: Follow) -> Self {
        Self::within(TransitionMode::Mix, first, second, follow)
    }

    fn within(mode: TransitionMode, first: Request, second: Request, follow: Follow) -> Self {
        let mut stage = Self::new(mode);
        stage.engine.load(first, true, 0.0);
        stage.until("song 1 begins", |stage| stage.count("started") == 1);
        stage.preload(second, follow);
        stage
    }

    /// Two songs of 8 s; that of the first is 0.25, that of the second 0.125.
    fn of(follow: Follow) -> Self {
        Self::with(song(1, 8.0, level(0.25)), song(2, 8.0, level(0.125)), follow)
    }

    fn preload(&mut self, Request { source, codec, track, quality, loudness }: Request, follow: Follow) {
        self.ask(AudioCmd::Preload { source, codec, track, quality, loudness, follow });
    }

    pub fn ask(&mut self, cmd: AudioCmd) {
        handle(cmd, &mut self.engine, &self.tx);
    }

    pub fn tick(&mut self) {
        // so that every tick tells the position
        self.engine.last_progress = Instant::now().checked_sub(Duration::from_secs(1)).unwrap();
        self.engine.tick(&self.tx);
        self.read();
    }

    /// Begins a preview, or another one in its place.
    #[track_caller]
    fn listen(&mut self, [old, new]: [Request; 2], mix: Mix) {
        self.read();
        let song = |Request { source, codec, track, quality, loudness }| Heard { source, codec, track, quality, loudness };
        self.ask(AudioCmd::Audition { old: song(old), new: song(new), mix });
        if !std::mem::replace(&mut self.is_preview, true) {
            let pauses = self.events.try_iter().filter(|event| !matches!(event, AudioEv::Envelope { .. })).map(|event| assert!(matches!(event, AudioEv::Paused(true)))).count();
            assert!(pauses <= 1);
            self.said.extend((0..pauses).map(|_| (self.heard.len(), Said::Paused(true))));
        }
    }

    #[track_caller]
    fn read(&mut self) {
        let now = self.heard.len();
        for event in self.events.try_iter() {
            let is_allowed = matches!(event, AudioEv::Audition(_) | AudioEv::Envelope { .. } | AudioEv::Fed { .. });
            assert!(is_allowed || !self.is_preview, "it is not said that this is about a preview, after {:?}", self.said);
            let said = match event {
                AudioEv::Audition(Audition::At { old, new }) => {
                    assert!(self.is_preview);
                    self.places.push((now, old, new));
                    continue;
                }
                AudioEv::Audition(Audition::Over { message }) => {
                    assert!(std::mem::take(&mut self.is_preview), "over twice");
                    Over(message.is_some())
                }
                AudioEv::Envelope { track_id, .. } => {
                    self.measured.push(track_id);
                    continue;
                }
                AudioEv::Fed { is_fed, .. } => {
                    self.fed.extend(self.is_preview.then_some(is_fed));
                    continue;
                }
                AudioEv::Entered { track_id } => Entered(track_id),
                AudioEv::Started { track, fade, start, playing, .. } => Said::Started { id: track.id, fade, start, playing },
                AudioEv::PreloadFailed { track_id } => PreloadFailed(track_id),
                AudioEv::BrokeOff { track_id, .. } => Said::BrokeOff(track_id),
                AudioEv::Ended => Ended,
                AudioEv::Paused(is_paused) => Said::Paused(is_paused),
                AudioEv::OutputFailed => Said::OutputFailed,
                AudioEv::Error { .. } => Said::Error,
                AudioEv::Progress { position, duration } => {
                    self.progress.push((now, position, duration));
                    continue;
                }
                _ => continue,
            };
            self.said.push((now, said));
        }
    }

    #[track_caller]
    fn until(&mut self, what: &str, holds: impl Fn(&Self) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            self.tick();
            if holds(self) {
                return;
            }
            assert!(Instant::now() < deadline, "{what}: {:?}", self.said);
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    /// Whether every deck has what the next callback takes, and the mixer knows what to do with it.
    fn is_ready(&self) -> bool {
        let engine = &self.engine;
        let is_fed = |deck: &Deck| {
            let status = &deck.feed.status;
            status.finished() || status.failed().is_some() || status.written() >= deck.played.load(Ordering::Relaxed) + BUFFER as u64
        };
        let has_plan = engine.transition.mode != TransitionMode::Off && engine.next.as_ref().is_some_and(|next| next.follow != Follow::Gapless && next.held.is_none());
        engine.cur.as_ref().is_none_or(|cur| cur.held.is_none() && cur.announce.is_none() && is_fed(cur))
            && engine.next.as_ref().is_none_or(|next| next.out_rate.load(Ordering::Acquire) > 0 && is_fed(next))
            && engine.fading.iter().all(is_fed)
            && (!has_plan || engine.planned)
    }

    /// One callback, whatever is there.
    pub fn hear(&mut self, frames: usize) {
        self.wire.iter_mut().for_each(Wire::carry);
        self.heard.extend(self.listener.listen(frames));
        self.wire.iter_mut().for_each(Wire::carry);
    }

    /// So many frames more, with a tick after each callback.
    #[track_caller]
    pub fn play(&mut self, frames: usize) {
        self.play_to(self.heard.len() + frames);
    }

    #[track_caller]
    fn play_to(&mut self, end: usize) {
        while self.heard.len() < end {
            self.until("the decks are ready", Self::is_ready);
            self.hear(BUFFER.min(end - self.heard.len()));
            self.tick();
        }
    }

    #[track_caller]
    fn play_until(&mut self, what: &str, holds: impl Fn(&Self) -> bool) {
        let end = self.heard.len() + frames(40.0);
        while !holds(self) {
            assert!(self.heard.len() < end, "{what}: {:?}", self.said);
            self.play(BUFFER);
        }
    }

    #[track_caller]
    fn play_until_said(&mut self, said: &Said) {
        self.play_until(&format!("{said:?}"), |stage| stage.said.iter().any(|(_, was)| was == said));
    }

    #[track_caller]
    fn play_until_started(&mut self, id: u64) {
        self.play_until(&format!("started {id}"), |stage| stage.start(id).is_some());
    }

    /// The frame of it, its fade and its place.
    fn start(&self, wanted: u64) -> Option<(usize, f32, f64)> {
        self.said.iter().find_map(|(at, said)| match said {
            Said::Started { id, fade, start, .. } if *id == wanted => Some((*at, *fade, *start)),
            _ => None,
        })
    }

    fn count(&self, name: &str) -> usize {
        self.names().iter().filter(|said| said.starts_with(name)).count()
    }

    /// All that was said, in short.
    fn names(&self) -> Vec<String> {
        let name = |said: &Said| match said {
            Entered(id) => format!("entered {id}"),
            Said::Started { id, .. } => format!("started {id}"),
            PreloadFailed(id) => format!("no {id}"),
            Said::BrokeOff(id) => format!("broke off {id}"),
            Ended => "ended".into(),
            Said::Paused(is_paused) => format!("paused {is_paused}"),
            Said::OutputFailed => "output failed".into(),
            Said::Error => "error".into(),
            Over(false) => "over".into(),
            Over(true) => "over, with a message".into(),
        };
        self.said.iter().map(|(_, said)| name(said)).collect()
    }

    fn entered_at(&self) -> Option<usize> {
        self.said.iter().find_map(|(at, said)| matches!(said, Entered(_)).then_some(*at))
    }

    fn next(&self) -> &Deck {
        self.engine.next.as_ref().unwrap()
    }

    /// The left channel at a frame, without the delay of the limiter.
    fn left(&self, frame: usize) -> f32 {
        self.heard[frame + DELAY][0]
    }

    /// Whether nothing but this value was heard from `from` on.
    fn is_level(&self, from: usize, value: f32) -> bool {
        from + DELAY < self.heard.len() && self.heard[from + DELAY..].iter().all(|frame| (frame[0] - value).abs() < 1e-3)
    }
}

#[test]
fn a_mix_takes_over_at_its_place() {
    for kind in KINDS {
        let plan = mix(kind, 5.0);
        let mut stage = Stage::of(Follow::Mix(plan));
        stage.play_until_started(2);
        stage.play(frames(1.0));
        assert_eq!(stage.names(), ["started 1", "entered 2", "started 2"], "{kind:?}");
        let (at, fade, start) = stage.start(2).unwrap();
        let taken = plan.length * f64::from(plan.takeover);
        assert!(stage.entered_at().unwrap().abs_diff(frames(5.0)) <= BUFFER, "{kind:?}");
        assert!(at.abs_diff(frames(5.0 + taken)) <= BUFFER, "{kind:?}: {at}");
        assert_eq!(fade, plan.length as f32);
        let expected = plan.enter + plan.tempo.passed(taken);
        assert!((start - expected).abs() < 0.03, "{kind:?}: {start}, not {expected}");

        let whole = 87.0 * 4096.0 / f64::from(RATE);
        for (now, position, duration) in &stage.progress {
            let now = *now as f64 / f64::from(RATE);
            let place = if now < at as f64 / f64::from(RATE) { now } else { plan.enter + plan.tempo.passed(now - 5.0) };
            assert!((position - place).abs() < 1e-3, "{kind:?}: {position}, not {place}");
            assert!((duration - whole).abs() < 1e-6);
        }
        assert!(stage.left(frames(4.9)) == 0.25);
        if kind != Kind::Echo {
            assert!((stage.left(frames(6.0)) - 0.1875).abs() < 1e-3, "{kind:?}: half of both");
        }
        if kind == Kind::Echo {
            // 0.1 s into the first repeat
            assert!((stage.left(frames(5.1)) - (0.125 + 0.25 * 0.6)).abs() < 1e-3, "{}", stage.left(frames(5.1)));
        }
    }
}

#[test]
fn a_seek_well_before_a_mix_keeps_it() {
    for (from, to) in [(3.0, 1.0), (1.0, 3.9), (3.0, 0.0), (4.5, 1.0), (4.98, 0.0)] {
        let mut stage = Stage::of(Follow::Mix(mix(Kind::Blend, 5.0)));
        stage.play_to(frames(from));
        let id = stage.next().id;
        stage.ask(AudioCmd::Seek(to));
        assert_eq!(stage.next().follow, Follow::Mix(mix(Kind::Blend, 5.0)));
        if from < 4.0 {
            assert_eq!(stage.next().id, id, "nothing is loaded again");
        }
        stage.play_until_started(2);
        assert_eq!(stage.names(), ["started 1", "entered 2", "started 2"]);
        let begins = frames(from + 5.0 - to);
        assert!(stage.entered_at().unwrap().abs_diff(begins) <= BUFFER, "from {from} to {to}: {}, not {begins}", stage.entered_at().unwrap());
        assert!((stage.start(2).unwrap().2 - (1.25 + 1.06)).abs() < 0.03);
    }
}

#[test]
fn a_seek_keeps_a_mix_that_lies_in_the_last_second() {
    // TIDAL tells whole seconds, so until its stream is there the song seems to end before the mix
    let whole = 106.0 * 4096.0 / f64::from(RATE);
    let echo = mix(Kind::Echo, 9.4);
    assert!(whole > 9.4 && whole < 10.0);
    for is_told_again in [false, true] {
        let mut old = song(1, 9.8, level(0.5));
        old.track.duration = 9;
        let mut stage = Stage::with(old, song(2, 6.0, level(0.25)), Follow::Mix(echo));
        assert_eq!(stage.next().follow, Follow::Mix(echo));
        stage.ask(AudioCmd::Seek(3.0));
        // the app does so in its next tick
        if is_told_again {
            stage.ask(AudioCmd::Refollow { track_id: 2, follow: Follow::Mix(echo) });
        }
        stage.tick();
        assert_eq!(stage.next().follow, Follow::Mix(echo));
        stage.play_until_started(2);
        assert_eq!(stage.names(), ["started 1", "entered 2", "started 2"]);
    }
}

#[test]
fn a_seek_into_a_mix_or_shortly_before_it_leaves_it_out() {
    let whole = 87.0 * 4096.0 / f64::from(RATE);
    for kind in KINDS {
        let plan = mix(kind, 5.0);
        // from before it, and from its overlap to three places
        for (from, to) in [(2.0, 4.0), (2.0, 4.5), (2.0, 5.5), (2.0, 7.0), (5.5, 5.2), (5.5, 7.0), (5.5, 0.0)] {
            if kind == Kind::Echo && from > 5.0 {
                continue;
            }
            let mut stage = Stage::of(Follow::Mix(plan));
            stage.play_to(frames(from));
            assert_eq!(stage.count("entered") > 0, from > 5.0);
            stage.said.clear();
            stage.ask(AudioCmd::Seek(to));
            let begin = stage.heard.len();
            stage.play_until_started(2);
            stage.play(frames(0.5));
            assert_eq!(stage.names(), ["started 2"], "{kind:?} from {from} to {to}");
            let (at, fade, start) = stage.start(2).unwrap();
            assert_eq!((fade, start), (0.0, 0.0));
            assert!(at.abs_diff(begin + frames(whole - to)) <= BUFFER, "{kind:?} from {from} to {to}: song 1 is heard to its end");
            assert!((begin + DELAY + 10..at - BUFFER).all(|i| stage.heard[i][0] == 0.25), "{kind:?} from {from} to {to}: only song 1");
            assert!(stage.is_level(at, 0.125));
        }
    }
}

#[test]
fn a_seek_after_the_takeover_is_one_in_the_new_song() {
    let mut stage = Stage::of(Follow::Mix(mix(Kind::Blend, 5.0)));
    stage.play_until_started(2);
    assert_eq!(stage.engine.fading.len(), 1);
    stage.said.clear();
    stage.ask(AudioCmd::Seek(3.0));
    let begin = stage.heard.len();
    stage.play_until_said(&Ended);
    assert!(stage.heard[begin + DELAY + 1..stage.heard.len() - 2 * BUFFER].iter().all(|frame| frame[0] == 0.125), "the old one is gone");
    let whole = 87.0 * 4096.0 / f64::from(RATE);
    assert!((stage.heard.len() - begin).abs_diff(frames(whole - 3.0)) <= 2 * BUFFER);
    assert_eq!(stage.names(), ["ended"]);
    let (now, position, _) = stage.progress.iter().rfind(|(now, ..)| *now == begin + 10 * BUFFER).unwrap();
    assert!((position - (3.0 + (now - begin) as f64 / f64::from(RATE))).abs() < 1e-3, "at its own tempo");
}

#[test]
fn a_pause_in_a_mix_stops_both_songs() {
    for (kind, at) in [(Kind::Blend, 5.5), (Kind::Blend, 6.5), (Kind::Drop, 6.0), (Kind::Echo, 5.3)] {
        let run = |pauses: bool| {
            let mut stage = Stage::of(Follow::Mix(mix(kind, 5.0)));
            stage.play_to(frames(at));
            if pauses {
                stage.ask(AudioCmd::Pause);
                stage.play(1000);
                let places = |stage: &Stage| [&stage.engine.cur, &stage.engine.next].map(|deck| deck.as_ref().map(|deck| deck.played.load(Ordering::Relaxed)));
                let there = places(&stage);
                let from = stage.heard.len();
                stage.play(20_000);
                assert_eq!(places(&stage), there);
                assert!(stage.heard[from..].iter().all(|frame| *frame == [0.0; 2]));
                stage.ask(AudioCmd::Toggle);
            }
            stage.play_until_started(2);
            stage.play_until_said(&Ended);
            stage
        };
        let (paused, whole) = (run(true), run(false));
        let without_pauses: Vec<_> = paused.names().into_iter().filter(|name| !name.starts_with("paused")).collect();
        assert_eq!(without_pauses, whole.names(), "{kind:?}");
        assert!((paused.start(2).unwrap().2 - whole.start(2).unwrap().2).abs() < 0.011, "{kind:?}");
        assert!((paused.heard.len() - whole.heard.len()).abs_diff(21_000) <= 2 * BUFFER, "{kind:?}: as much is heard");
    }
}

#[test]
fn another_song_in_a_mix_is_heard_alone() {
    for at in [5.5, 6.5] {
        let mut stage = Stage::of(Follow::Mix(mix(Kind::Blend, 5.0)));
        stage.play_to(frames(at));
        stage.said.clear();
        stage.engine.load(song(3, 3.0, level(0.5)), true, 0.0);
        let begin = stage.heard.len();
        stage.play_until_said(&Ended);
        assert_eq!(stage.names(), ["started 3", "ended"]);
        assert!(stage.heard[begin + DELAY..stage.heard.len() - 2 * BUFFER].iter().all(|frame| frame[0] == 0.5));
        assert!(!stage.engine.active() && stage.engine.let_go.is_empty());
    }
}

#[test]
fn four_songs_count_their_places_by_what_is_heard() {
    let kinds = [Kind::Blend, Kind::Drop, Kind::Echo];
    let songs = [0.25, 0.2, 0.15, 0.1];
    let mut stage = Stage::with(song(1, 8.0, level(songs[0])), song(2, 8.0, level(songs[1])), Follow::Mix(mix(kinds[0], 5.0)));
    // where each song came in, in frames heard, with its first second and its tempo
    let mut begins = vec![(0, 0.0, Tempo::SAME)];
    for id in 2..=4 {
        let plan = mix(kinds[id - 2], 5.0);
        if id > 2 {
            // this one leaves while the song before still runs at another tempo
            stage.preload(song(id as u64, 8.0, level(songs[id - 1])), Follow::Mix(plan));
        }
        let (begin, first, tempo) = begins[id - 2];
        let entry = begin + frames(tempo.heard(5.0 - first));
        begins.push((entry, plan.enter, plan.tempo));
        stage.play_until_started(id as u64);
    }
    stage.play(frames(1.0));
    let starts: Vec<usize> = (1..=4).map(|id| stage.start(id).unwrap().0).collect();
    for (now, position, _) in &stage.progress {
        let playing = starts.iter().rposition(|start| now >= start).unwrap();
        let (begin, first, tempo) = begins[playing];
        let expected = first + tempo.passed((now - begin) as f64 / f64::from(RATE));
        assert!((position - expected).abs() < 1e-3, "song {}: {position}, not {expected}", playing + 1);
    }
    assert_eq!(stage.names(), ["started 1", "entered 2", "started 2", "entered 3", "started 3", "entered 4", "started 4"]);
}

#[test]
fn a_mix_begins_by_the_place_in_a_song_that_is_still_stretched() {
    let slow = Mix { tempo: Tempo { speed: 0.93, hold: 3.0, glide: 3.0 }, ..mix(Kind::Blend, 3.0) };
    let mut stage = Stage::with(song(1, 5.5, level(0.25)), song(2, 8.0, level(0.125)), Follow::Mix(slow));
    stage.play_until_started(2);
    let begin = stage.entered_at().unwrap();
    stage.said.clear();
    // 1.25 s + 0.93 · 3 s, and then in the glide
    stage.preload(song(3, 8.0, level(0.2)), Follow::Mix(mix(Kind::Crossfade, 5.0)));
    stage.play_until_said(&Entered(3));
    let expected = begin + frames(slow.tempo.heard(3.75));
    assert!(expected > begin + frames(3.95));
    assert!(stage.entered_at().unwrap().abs_diff(expected) <= 2 * BUFFER, "{}, not {expected}", stage.entered_at().unwrap());
}

#[test]
fn only_gapless_opens_the_output_again() {
    for (first, second) in [(44_100, 96_000), (96_000, 44_100)] {
        for follow in [Follow::Mix(mix(Kind::Blend, 5.0)), Follow::AsSet, Follow::Gapless] {
            let mut stage = Stage::new(TransitionMode::Mix);
            // the output stands at 44.1 kHz, and a song at 96 is played at that when it is the first
            stage.engine.load(served(1, test_wav(first, 8.0), 8.0), true, 0.0);
            stage.until("song 1 begins", |stage| stage.count("started") == 1);
            stage.allow(&[96_000, 48_000]);
            if second == 44_100 {
                // as if the server had another rate of its own
                #[cfg(target_os = "linux")]
                {
                    stage.engine.rates.clock = Some((Some(server::Clock { default: 48_000, allowed: Vec::new() }), Instant::now()));
                }
            }
            stage.preload(served(2, test_wav(second, 8.0), 8.0), follow);
            stage.until("the rate is chosen", |stage| stage.next().out_rate.load(Ordering::Acquire) > 0);
            let chosen = stage.next().out_rate.load(Ordering::Acquire);
            if follow == Follow::Gapless && cfg!(target_os = "linux") {
                assert!(chosen != RATE && stage.next().held.is_some(), "{chosen}");
                // from here on it is as with Off; a tick would open the sound card
                let id = stage.engine.cur.as_ref().unwrap().id;
                stage.engine.follow(&stage.tx, |_| vec![MixEv::Ended { id }]);
                let cur = stage.engine.cur.as_ref().unwrap();
                assert_eq!((cur.req.track.id, cur.out_rate.load(Ordering::Acquire)), (2, chosen));
                assert!(cur.held.is_some() && matches!(cur.announce, Some((true, ..))));
            } else {
                assert_eq!(chosen, RATE);
                stage.play_until_started(2);
                assert!(stage.engine.output.as_ref().unwrap().rate == RATE);
            }
        }
    }
}

#[test]
fn another_transition_makes_the_next_song_again() {
    let mut stage = Stage::of(Follow::AsSet);
    stage.play_to(frames(1.0));
    let id = stage.next().id;
    let blend = Follow::Mix(mix(Kind::Blend, 5.0));
    stage.ask(AudioCmd::Refollow { track_id: 3, follow: blend });
    stage.ask(AudioCmd::Refollow { track_id: 2, follow: Follow::AsSet });
    assert_eq!(stage.next().id, id, "another song waits, or nothing is new");
    stage.ask(AudioCmd::Refollow { track_id: 2, follow: blend });
    assert_eq!((stage.next().follow, stage.next().begin), (blend, 1.25));
    let id = stage.next().id;
    stage.play_to(frames(1.5));
    stage.ask(AudioCmd::Refollow { track_id: 2, follow: blend });
    assert_eq!(stage.next().id, id);
    // later than the first, which is taken back
    let later = Follow::Mix(mix(Kind::Rise, 5.6));
    stage.ask(AudioCmd::Refollow { track_id: 2, follow: later });
    assert!(stage.next().id != id);
    stage.play_until_started(2);
    assert_eq!(stage.names(), ["started 1", "entered 2", "started 2"]);
    assert!(stage.entered_at().unwrap().abs_diff(frames(5.6)) <= BUFFER);
    // no next song, no harm
    stage.ask(AudioCmd::Refollow { track_id: 2, follow: blend });
    assert!(stage.engine.next.is_none());
}

#[test]
fn a_mix_stands_from_three_seconds_before_it() {
    let at = |leave| Follow::Mix(mix(Kind::Blend, leave));
    // at 2 s: before the old place, before the new one, and once with time for both
    for (old, new, is_new) in [(at(4.9), at(5.9), false), (at(5.9), at(4.9), false), (at(4.9), Follow::Gapless, false), (Follow::AsSet, at(4.9), false), (Follow::Gapless, at(1.0), false), (at(5.1), at(5.9), true), (at(5.1), Follow::AsSet, true), (at(5.1), Follow::Gapless, true)] {
        let mut stage = Stage::of(old);
        stage.play_to(frames(2.0));
        let id = stage.next().id;
        stage.ask(AudioCmd::Refollow { track_id: 2, follow: new });
        assert_eq!(stage.next().id != id, is_new, "{old:?}, {new:?}");
        assert_eq!(stage.next().follow, if is_new { new } else { old });
    }
}

#[test]
fn what_is_asked_in_the_overlap_does_not_change_the_next_song() {
    let blend = Follow::Mix(mix(Kind::Blend, 5.0));
    let whole = {
        let mut stage = Stage::of(blend);
        stage.play_to(frames(9.0));
        stage
    };
    let ask: [fn(&mut Stage); 6] = [
        |stage| stage.ask(AudioCmd::ClearPreload),
        |stage| stage.preload(song(3, 5.0, level(0.5)), Follow::AsSet),
        |stage| stage.ask(AudioCmd::Refollow { track_id: 2, follow: Follow::Gapless }),
        |stage| stage.ask(AudioCmd::SetTransition(Transition { mode: TransitionMode::Off, seconds: 1.0 })),
        |stage| stage.ask(AudioCmd::SetTransition(Transition { mode: TransitionMode::Crossfade, seconds: 3.0 })),
        |stage| stage.ask(AudioCmd::SetTransition(Transition { mode: TransitionMode::Mix, seconds: 3.0 })),
    ];
    for (i, ask) in ask.into_iter().enumerate() {
        // the engine has heard of it, or the mixer has begun and the engine does not know yet
        for is_known in [true, false] {
            let mut stage = Stage::of(blend);
            if is_known {
                stage.play_to(frames(5.5));
            } else {
                stage.play_to(frames(4.995));
                stage.hear(BUFFER);
                assert!(!stage.engine.entered);
            }
            let deck = stage.next().id;
            ask(&mut stage);
            stage.tick();
            assert_eq!((stage.engine.entered, stage.next().id), (true, deck), "{i}, is known: {is_known}");
            stage.play_to(frames(9.0));
            assert_eq!(stage.names(), whole.names(), "{i}, is known: {is_known}");
            assert!((stage.start(2).unwrap().2 - whole.start(2).unwrap().2).abs() < 0.011);
            assert!(stage.heard == whole.heard, "{i}, is known: {is_known}");
            assert!(stage.engine.next.is_none() && stage.engine.let_go.is_empty(), "{i}, is known: {is_known}");
        }
    }
}

#[test]
fn the_next_song_cannot_be_cleared_in_the_overlap() {
    for asks in [|stage: &mut Stage| stage.ask(AudioCmd::ClearPreload), |stage: &mut Stage| stage.preload(song(3, 5.0, level(0.5)), Follow::AsSet)] {
        let mut stage = Stage::of(Follow::Mix(mix(Kind::Blend, 5.0)));
        stage.play_to(frames(5.5));
        asks(&mut stage);
        // before the takeover, which would bring it back
        stage.ask(AudioCmd::Seek(6.0));
        stage.play_until_started(2);
        assert_eq!(stage.names(), ["started 1", "entered 2", "started 2"]);
    }
}

#[test]
fn a_song_that_was_to_follow_gaplessly_gets_the_crossfade_that_is_chosen() {
    let mut stage = Stage::of(Follow::Gapless);
    stage.play_to(frames(1.0));
    stage.ask(AudioCmd::SetTransition(Transition { mode: TransitionMode::Crossfade, seconds: 1.0 }));
    stage.play_until_started(2);
    let (at, fade, start) = stage.start(2).unwrap();
    assert_eq!((fade, start), (1.0, 0.0));
    assert!(at.abs_diff(87 * 4096 - frames(1.0)) <= BUFFER, "{at}");
}

#[test]
fn a_cut_that_has_just_been_made_stands() {
    let mut stage = Stage::of(Follow::Mix(mix(Kind::Echo, 5.0)));
    stage.play_to(frames(4.995));
    stage.hear(BUFFER);
    stage.preload(song(3, 5.0, level(0.5)), Follow::AsSet);
    stage.play(frames(1.0));
    assert_eq!(stage.names(), ["started 1", "entered 2", "started 2"]);
    assert_eq!(stage.engine.cur.as_ref().unwrap().req.track.id, 2);
    assert!(stage.engine.next.is_none());
    assert!((stage.progress.last().unwrap().1 - 2.25).abs() < 0.02);
}

#[test]
fn a_mix_that_two_changes_missed_goes_on() {
    let mut stage = Stage::of(Follow::Mix(mix(Kind::Blend, 5.0)));
    stage.play_to(frames(4.995));
    stage.hear(BUFFER);
    // both before the engine hears that song 2 has come in
    for id in [3, 4] {
        stage.preload(song(id, 5.0, level(0.5)), Follow::AsSet);
        if id == 3 {
            let status = stage.next().feed.status.clone();
            let deadline = Instant::now() + Duration::from_secs(30);
            while status.ready().is_none() {
                assert!(Instant::now() < deadline);
                std::thread::sleep(Duration::from_millis(1));
            }
            stage.engine.queue_next();
            assert!(stage.next().held.is_none(), "the mixer has it");
        }
    }
    assert_eq!(stage.engine.let_go.len(), 2);
    stage.play_to(frames(9.0));
    assert_eq!(stage.names(), ["started 1", "entered 2", "started 2"]);
    assert!(stage.is_level(frames(7.1), 0.125) && stage.engine.let_go.is_empty());
}

#[test]
fn a_pause_at_the_takeover_is_told_with_the_song() {
    let mut stage = Stage::of(Follow::Mix(mix(Kind::Echo, 5.0)));
    stage.play_to(frames(4.995));
    stage.hear(BUFFER);
    stage.ask(AudioCmd::Pause);
    stage.tick();
    assert_eq!(stage.names(), ["started 1", "paused true", "entered 2", "started 2"]);
    assert!(matches!(stage.said[3].1, Said::Started { playing: false, .. }));
}

#[test]
fn a_song_asked_for_after_the_place_of_its_mix_begins_at_0() {
    let mut stage = Stage::of(Follow::Gapless);
    stage.play_to(frames(5.2));
    stage.preload(song(3, 8.0, level(0.125)), Follow::Mix(mix(Kind::Blend, 5.0)));
    let next = stage.next();
    assert_eq!((next.follow, next.begin, next.tempo), (Follow::Gapless, 0.0, Tempo::SAME));
}

#[test]
fn a_seek_finds_the_song_it_is_meant_for_whatever_the_mixer_does() {
    for kind in [Kind::Blend, Kind::Echo] {
        let mut stage = Stage::of(Follow::Mix(mix(kind, 5.0)));
        stage.play_to(frames(4.995));
        // the mixer goes over to song 2, of which the engine does not know yet
        stage.hear(BUFFER);
        stage.ask(AudioCmd::Seek(1.0));
        let begin = stage.heard.len();
        stage.play(frames(1.0));
        assert!(stage.is_level(begin + 1, 0.25), "{kind:?}");
        assert_eq!(stage.engine.cur.as_ref().unwrap().req.track.id, 1);
        assert_eq!(stage.names(), ["started 1"]);
        // it comes in when its time has come
        stage.play_until_started(2);
        assert_eq!(stage.names(), ["started 1", "entered 2", "started 2"]);
        assert!(stage.entered_at().unwrap().abs_diff(begin + frames(4.0)) <= BUFFER);
    }
}

/// Each way to follow without a mix, and the frame of song 1, 8 s long, at which song 2 takes over.
const WITHOUT_A_MIX: [(TransitionMode, Follow, usize); 4] = {
    let end = 87 * 4096;
    let faded = end - RATE as usize;
    [(TransitionMode::Mix, Follow::AsSet, faded), (TransitionMode::Mix, Follow::Gapless, end), (TransitionMode::Off, Follow::AsSet, end), (TransitionMode::Crossfade, Follow::AsSet, faded)]
};

#[test]
fn a_seek_at_a_takeover_without_a_mix_is_one_in_the_old_song() {
    for (mode, follow, leaves) in WITHOUT_A_MIX {
        let mut stage = Stage::within(mode, song(1, 8.0, level(0.25)), song(2, 8.0, level(0.125)), follow);
        stage.play_to(leaves - 10);
        // the mixer goes over to song 2, of which the engine does not know yet
        stage.hear(BUFFER);
        assert!(stage.next().played.load(Ordering::Relaxed) > 0, "{mode:?}, {follow:?}");
        stage.ask(AudioCmd::Seek(1.0));
        let begin = stage.heard.len();
        stage.play(frames(1.0));
        assert_eq!(stage.names(), ["started 1"], "{mode:?}, {follow:?}");
        assert!(stage.is_level(begin + 1, 0.25), "{mode:?}, {follow:?}");
        assert!((stage.progress.last().unwrap().1 - 2.0).abs() < 0.02, "{mode:?}, {follow:?}");
        stage.play_until_started(2);
        stage.play(frames(1.5));
        assert_eq!(stage.names(), ["started 1", "started 2"], "{mode:?}, {follow:?}");
        let (at, _, start) = stage.start(2).unwrap();
        assert!(at.abs_diff(begin + leaves - RATE as usize) <= BUFFER && start == 0.0, "{mode:?}, {follow:?}: {at}, {start}");
        assert!(stage.is_level(at + frames(1.1), 0.125), "{mode:?}, {follow:?}");
    }
}

/// 8 s of a song that says it has 11.
fn ends_early(id: u64) -> Request {
    let mut file = test_flac(87, level(0.25));
    // the last 32 of the 36 bits that count the frames
    file[22..26].copy_from_slice(&(11 * RATE).to_be_bytes());
    served(id, file, 11.0)
}

#[test]
fn a_seek_at_the_end_of_a_song_that_ends_early_is_one_in_it() {
    let end = 87 * 4096;
    let mixed = (TransitionMode::Mix, Follow::Mix(mix(Kind::Blend, 8.5)));
    for (mode, follow) in WITHOUT_A_MIX.map(|(mode, follow, _)| (mode, follow)).into_iter().chain([mixed]) {
        let begins = || {
            let stage = Stage::within(mode, ends_early(1), song(2, 8.0, level(0.125)), follow);
            assert!((stage.engine.cur.as_ref().unwrap().duration() - 11.0).abs() < 1e-6);
            stage
        };
        let mut stage = begins();
        stage.play_to(end - 10);
        // the mixer goes over to song 2, of which the engine does not know yet
        stage.hear(BUFFER);
        assert!(stage.next().played.load(Ordering::Relaxed) > 0, "{mode:?}, {follow:?}");
        stage.ask(AudioCmd::Seek(1.0));
        let begin = stage.heard.len();
        stage.play(frames(1.0));
        assert_eq!(stage.names(), ["started 1"], "{mode:?}, {follow:?}");
        assert!(stage.is_level(begin + 1, 0.25), "{mode:?}, {follow:?}");
        stage.play_until_started(2);
        stage.play(frames(0.5));
        let at = stage.start(2).unwrap().0;
        assert!(at.abs_diff(begin + end - RATE as usize) <= BUFFER, "{mode:?}, {follow:?}: {at}");
        assert!(stage.is_level(at, 0.125), "{mode:?}, {follow:?}");

        for (before, is_new) in [(1.2, false), (0.8, true)] {
            let mut stage = begins();
            stage.play_to(end - frames(before));
            stage.until("song 1 is decoded", |stage| stage.engine.cur.as_ref().unwrap().feed.status.finished());
            let id = stage.next().id;
            stage.ask(AudioCmd::Seek(1.0));
            assert_eq!((stage.next().id != id, stage.next().follow), (is_new, follow), "{mode:?}, {follow:?}, {before} s before");
        }
    }
}

#[test]
fn a_mix_inside_the_crossfade_before_is_left_out() {
    // a seek ends the crossfade
    for (leave, seeks, is_mixed) in [(2.7, false, false), (2.95, false, false), (3.1, false, true), (2.7, true, true)] {
        let mut stage = Stage::with(song(1, 10.0, level(0.25)), song(2, 8.0, level(0.125)), Follow::AsSet);
        stage.ask(AudioCmd::SetTransition(Transition { mode: TransitionMode::Mix, seconds: 3.0 }));
        stage.play_until_started(2);
        assert_eq!(stage.start(2).unwrap().1, 3.0);
        let mut begin = 108 * 4096 - frames(3.0);
        if seeks {
            stage.ask(AudioCmd::Seek(1.0));
            begin = stage.heard.len() - frames(1.0);
        }
        stage.said.clear();
        stage.preload(song(3, 8.0, level(0.2)), Follow::Mix(mix(Kind::Blend, leave)));
        stage.play_until_started(3);
        let came = stage.entered_at();
        if is_mixed {
            assert_eq!(stage.names(), ["entered 3", "started 3"], "{leave}");
            assert!(came.unwrap().abs_diff(begin + frames(leave)) <= 2 * BUFFER, "{came:?}, not {}", begin + frames(leave));
        } else {
            assert_eq!(stage.names(), ["started 3"], "{leave}: it came in at {came:?}, not {}", begin + frames(leave));
            let (at, fade, start) = stage.start(3).unwrap();
            assert_eq!((fade, start), (0.0, 0.0));
            assert!(at.abs_diff(begin + 87 * 4096) <= 2 * BUFFER, "{at}");
        }
    }
}

#[test]
fn only_a_seek_shortly_before_a_takeover_loads_the_next_song_again() {
    for (mode, follow, leaves) in WITHOUT_A_MIX {
        for (before, is_new) in [(1.2, false), (0.8, true)] {
            let mut stage = Stage::within(mode, song(1, 8.0, level(0.25)), song(2, 8.0, level(0.125)), follow);
            stage.play_to(leaves - frames(before));
            let id = stage.next().id;
            stage.ask(AudioCmd::Seek(1.0));
            assert_eq!((stage.next().id != id, stage.next().follow), (is_new, follow), "{mode:?}, {follow:?}, {before} s before");
        }
    }
}

#[test]
fn a_mix_inside_the_one_before_is_left_out() {
    let faster = mix(Kind::Blend, 5.0).tempo;
    // Drop and Echo repeat a beat of 0.4 s three times after it
    let cases = [(Kind::Blend, 2.0), (Kind::Drop, 2.0 + 1.2), (Kind::Echo, 1.2)];
    for (kind, lasts, off, is_mixed) in cases.into_iter().flat_map(|(kind, lasts)| [(-0.3, false), (-0.05, false), (0.1, true)].map(|(off, is_mixed)| (kind, lasts, off, is_mixed))) {
        let before = Mix { tempo: faster, ..mix(kind, 5.0) };
        let leave = before.enter + faster.passed(lasts) + off;
        let mut stage = Stage::of(Follow::Mix(before));
        stage.play_until_started(2);
        let begin = stage.entered_at().unwrap();
        stage.said.clear();
        stage.preload(song(3, 8.0, level(0.2)), Follow::Mix(mix(Kind::Blend, leave)));
        stage.play_until_started(3);
        let expected = begin + frames(before.tempo.heard(if is_mixed { leave } else { 87.0 * 4096.0 / f64::from(RATE) } - before.enter));
        if is_mixed {
            assert_eq!(stage.names(), ["entered 3", "started 3"], "after {kind:?}");
            assert!(stage.entered_at().unwrap().abs_diff(expected) <= 2 * BUFFER, "after {kind:?}: {}, not {expected}", stage.entered_at().unwrap());
        } else {
            assert_eq!(stage.names(), ["started 3"], "after {kind:?}, {off} s: it came in at {:?}, not {}", stage.entered_at(), begin + frames(before.tempo.heard(leave - before.enter)));
            let (at, fade, start) = stage.start(3).unwrap();
            assert_eq!((fade, start), (0.0, 0.0));
            assert!(at.abs_diff(expected) <= 2 * BUFFER, "{at}, not {expected}");
        }
    }
}

#[test]
fn a_new_length_of_the_crossfade_takes_the_place_of_the_planned_one() {
    let set = |seconds| AudioCmd::SetTransition(Transition { mode: TransitionMode::Crossfade, seconds });
    for (old, new) in [(1.0, 3.0), (3.0, 1.0)] {
        let mut stage = Stage::within(TransitionMode::Crossfade, song(1, 10.0, level(0.25)), song(2, 8.0, level(0.125)), Follow::AsSet);
        stage.ask(set(old));
        stage.play_to(frames(2.0));
        assert!(stage.engine.planned);
        stage.ask(set(new));
        stage.play_until_started(2);
        let (at, fade, _) = stage.start(2).unwrap();
        let expected = 108 * 4096 - frames(f64::from(new));
        assert!(at.abs_diff(expected) <= BUFFER, "from {old} to {new} s: {at}, not {expected}");
        assert_eq!(fade, new);
    }
}

#[test]
fn a_mix_that_has_not_begun_is_taken_back() {
    for (mode, starts) in [(TransitionMode::Off, 87.0 * 4096.0 / f64::from(RATE)), (TransitionMode::Crossfade, 87.0 * 4096.0 / f64::from(RATE) - 1.0)] {
        for at in [1.0, 4.9] {
            let mut stage = Stage::of(Follow::Mix(mix(Kind::Drop, 5.0)));
            stage.play_to(frames(at));
            stage.ask(AudioCmd::SetTransition(Transition { mode, seconds: 1.0 }));
            stage.play_until_started(2);
            assert_eq!(stage.names(), ["started 1", "started 2"], "{mode:?}");
            let (heard, fade, start) = stage.start(2).unwrap();
            assert_eq!((fade, start), (if mode == TransitionMode::Off { 0.0 } else { 1.0 }, 0.0));
            assert!(heard.abs_diff(frames(starts)) <= BUFFER, "{mode:?}: {heard}");
        }
    }
    // another length of the crossfade is none of its business
    let mut stage = Stage::of(Follow::Mix(mix(Kind::Drop, 5.0)));
    stage.play_to(frames(4.9));
    let id = stage.next().id;
    stage.ask(AudioCmd::SetTransition(Transition { mode: TransitionMode::Mix, seconds: 4.0 }));
    assert_eq!(stage.next().id, id);
    stage.play_until_started(2);
    assert_eq!(stage.count("entered"), 1);

    let mut stage = Stage::of(Follow::Mix(mix(Kind::Drop, 5.0)));
    stage.play_to(frames(4.0));
    stage.ask(AudioCmd::ClearPreload);
    stage.play_until_said(&Ended);
    assert_eq!(stage.names(), ["started 1", "ended"]);
}

#[test]
fn a_next_song_that_cannot_begin_is_told_before_the_mix() {
    let mut stage = Stage::with(song(1, 6.0, level(0.25)), at(2, TEST_NOBODY, 8.0), Follow::Mix(mix(Kind::Blend, 3.0)));
    stage.until("it is told", |stage| stage.count("no") == 1);
    stage.play_until_said(&Ended);
    assert_eq!(stage.names(), ["started 1", "no 2", "ended"]);
    assert!(stage.heard[480 + DELAY..stage.heard.len() - 2 * BUFFER].iter().all(|frame| frame[0] == 0.25));
}

#[test]
fn a_new_song_that_breaks_off_in_the_overlap_leaves_the_old_one() {
    let long = Mix { length: 4.0, takeover: 0.9, enter: 0.0, ..mix(Kind::Crossfade, 3.0) };
    let mut stage = Stage::with(song(1, 8.0, level(0.25)), breaks_off(2, 3.0, 0.125), Follow::Mix(long));
    stage.play_until_said(&PreloadFailed(2));
    let at = stage.heard.len();
    assert!((frames(3.0)..frames(6.6)).contains(&at), "{at}");
    stage.play_until_said(&Ended);
    assert_eq!(stage.names(), ["started 1", "entered 2", "no 2", "ended"]);
    let end = 87 * 4096;
    assert!((at + BUFFER + 220 + DELAY..end).all(|i| stage.heard[i][0] == 0.25), "in full");
    assert!(!stage.engine.active() && stage.engine.let_go.is_empty());
}

#[test]
fn a_new_song_that_breaks_off_at_the_takeover_is_told_as_the_current_one() {
    let long = Mix { length: 4.0, takeover: 0.9, enter: 0.0, ..mix(Kind::Crossfade, 3.0) };
    let (second, server) = breaks_off_when_told(2, 3.0, 0.125);
    let mut stage = Stage::with(song(1, 8.0, level(0.25)), second, Follow::Mix(long));
    stage.play_until_said(&Entered(2));
    let status = stage.next().feed.status.clone();
    stage.play(frames(2.0));
    drop(server);
    let deadline = Instant::now() + Duration::from_secs(30);
    while status.failed().is_none() {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(1));
    }
    stage.tick();
    assert_eq!(stage.said.last().unwrap().1, PreloadFailed(2));
    // the mixer had handed over before it heard that the song was to go
    let id = stage.engine.let_go[0].id;
    stage.engine.follow(&stage.tx, |_| vec![MixEv::Switched { id, fade: true }]);
    stage.tick();
    assert!(matches!(stage.said.last().unwrap().1, Said::Started { id: 2, .. }), "{:?}", stage.said);
}

#[test]
fn a_new_song_whose_stream_is_gone_at_the_takeover_is_heard_to_its_last_frame() {
    let long = Mix { length: 4.0, takeover: 0.5, enter: 0.0, ..mix(Kind::Crossfade, 3.0) };
    let (second, server) = breaks_off_when_told(2, 3.0, 0.125);
    let mut stage = Stage::with(song(1, 8.0, level(0.25)), second, Follow::Mix(long));
    stage.play_to(frames(3.1));
    let decks = [&stage.engine.cur, &stage.engine.next].map(|deck| deck.as_ref().map(|deck| (deck.feed.status.clone(), deck.played.clone())).unwrap());
    let deadline = Instant::now() + Duration::from_secs(30);
    // the engine hears of the lost stream and of the takeover at once
    while stage.heard.len() < frames(5.1) {
        while decks.iter().any(|(status, played)| status.failed().is_none() && status.written() < played.load(Ordering::Relaxed) + BUFFER as u64) {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(1));
        }
        stage.hear(BUFFER);
    }
    drop(server);
    while decks[1].0.failed().is_none() {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(1));
    }
    stage.play_until("it is over", |stage| !stage.engine.active());
    assert_eq!(stage.names(), ["started 1", "entered 2", "started 2", "broke off 2"]);
    let end = stage.said.last().unwrap().0;
    assert!(end.abs_diff(frames(6.0)) < frames(0.15), "{end}: when the last of song 2 was heard");
}

#[test]
fn the_new_song_takes_over_when_the_old_one_breaks_off() {
    let long = Mix { length: 4.0, takeover: 0.9, ..mix(Kind::Crossfade, 3.0) };
    let mut stage = Stage::with(breaks_off(1, 4.0, 0.25), song(2, 8.0, level(0.125)), Follow::Mix(long));
    stage.play_until_started(2);
    let (at, fade, start) = stage.start(2).unwrap();
    assert!(at.abs_diff(frames(4.0)) < frames(0.15), "{at}: when the last of song 1 was heard");
    assert_eq!(fade, 4.0);
    assert!((start - (1.25 + at as f64 / f64::from(RATE) - 3.0)).abs() < 0.03, "{start}");
    stage.play_until_said(&Ended);
    assert_eq!(stage.names(), ["started 1", "entered 2", "started 2", "ended"]);
    assert!(!stage.engine.active());
}

#[test]
fn when_both_songs_break_off_the_last_one_is_told() {
    let long = Mix { length: 4.0, takeover: 0.9, enter: 0.0, ..mix(Kind::Crossfade, 3.0) };
    let mut stage = Stage::with(breaks_off(1, 4.5, 0.25), breaks_off(2, 3.0, 0.125), Follow::Mix(long));
    stage.play_until("it is over", |stage| !stage.engine.active());
    let names = stage.names();
    assert!(names == ["started 1", "entered 2", "started 2", "broke off 2"] || names == ["started 1", "entered 2", "no 2", "broke off 1"], "{names:?}");
}

#[test]
fn without_an_output_nothing_plays_on() {
    let mut stage = Stage::of(Follow::Mix(mix(Kind::Blend, 5.0)));
    stage.play_to(frames(5.5));
    stage.engine.output.as_ref().unwrap().broken.store(true, Ordering::Relaxed);
    stage.said.clear();
    (0..5).for_each(|_| stage.tick());
    assert_eq!(stage.names(), ["output failed"]);
    let engine = &stage.engine;
    assert!(!engine.active() && engine.output.is_none() && !engine.entered && engine.let_go.is_empty());
}

/// A song whose server says nothing until it is told to; it takes the place of a slow network.
fn waits(id: u64) -> (Request, Arc<std::sync::Barrier>) {
    let file = test_flac(87, level(0.125));
    let head = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", file.len());
    answers(id, [head.into_bytes(), file].concat())
}

/// A song for which the server has only this answer, once the barrier lets it.
fn answers(id: u64, answer: Vec<u8>) -> (Request, Arc<std::sync::Barrier>) {
    use std::io::{Read as _, Write as _};
    let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/t", server.local_addr().unwrap());
    let gate = Arc::new(std::sync::Barrier::new(2));
    let opens = gate.clone();
    std::thread::spawn(move || {
        let mut is_first = true;
        for stream in server.incoming() {
            let Ok(mut stream) = stream else { continue };
            let mut request = Vec::new();
            let mut byte = [0u8; 1];
            while !request.ends_with(b"\r\n\r\n") && stream.read(&mut byte).is_ok_and(|n| n == 1) {
                request.push(byte[0]);
            }
            if std::mem::take(&mut is_first) {
                opens.wait();
            }
            let answer = answer.clone();
            std::thread::spawn(move || drop(stream.write_all(&answer)));
        }
    });
    (at(id, &url, 8.0), gate)
}

/// Plays song 1 to `at` while song 2 has not arrived, and then waits for song 2.
fn arrives_at(at: f64, plan: Mix) -> Stage {
    let (second, gate) = waits(2);
    let mut stage = Stage::with(song(1, 8.0, level(0.25)), second, Follow::Mix(plan));
    while stage.heard.len() < frames(at) {
        stage.until("song 1 is ready", |stage| {
            let cur = stage.engine.cur.as_ref().unwrap();
            let status = &cur.feed.status;
            cur.req.track.id == 2 || (cur.held.is_none() && (status.finished() || status.written() >= cur.played.load(Ordering::Relaxed) + BUFFER as u64))
        });
        stage.hear(BUFFER.min(frames(at) - stage.heard.len()));
        stage.tick();
    }
    gate.wait();
    stage
}

#[test]
fn a_song_that_arrives_too_late_follows_at_the_end() {
    let from_its_start = |kind| Mix { enter: 0.0, tempo: Tempo::SAME, ..mix(kind, 5.0) };
    // a beat of the echo is 0.4 s; where beats lie on each other nothing may be late
    for (at, plan) in [(5.5, from_its_start(Kind::Echo)), (5.1, from_its_start(Kind::Blend)), (5.1, from_its_start(Kind::Rise)), (6.0, from_its_start(Kind::Drop)), (5.6, from_its_start(Kind::Crossfade)), (7.0, from_its_start(Kind::Echo))] {
        let mut stage = arrives_at(at, plan);
        stage.play_until_started(2);
        assert_eq!(stage.names(), ["started 1", "started 2"], "{:?}", plan.kind);
        let (heard, fade, start) = stage.start(2).unwrap();
        assert_eq!((fade, start), (0.0, 0.0));
        assert!(heard.abs_diff(87 * 4096) <= BUFFER);
        stage.play(frames(0.5));
        assert!(stage.is_level(heard, 0.125), "from its beginning, without a curve");
    }
    let matched = Mix { tempo: Tempo { speed: 1.0, hold: 2.0, glide: 1.0 }, ..from_its_start(Kind::Fade) };
    let mut stage = arrives_at(5.1, matched);
    stage.play_until_started(2);
    assert_eq!(stage.names(), ["started 1", "started 2"], "a fade on the beat");
    // a little late does no harm there
    for kind in [Kind::Echo, Kind::Drop, Kind::Crossfade, Kind::Fade] {
        let mut stage = arrives_at(5.2, from_its_start(kind));
        stage.play_until_started(2);
        assert_eq!(stage.names(), ["started 1", "entered 2", "started 2"], "{kind:?}");
        assert!(stage.entered_at().unwrap().abs_diff(frames(5.2)) <= 2 * BUFFER);
    }
    // one that would have begun elsewhere is loaded again, from 0
    let (never, _gate) = waits(2);
    let mut stage = Stage::with(song(1, 8.0, level(0.25)), never, Follow::Mix(mix(Kind::Blend, 1.5)));
    let id = stage.next().id;
    for _ in 0..200 {
        stage.until("song 1 is ready", |stage| {
            let cur = stage.engine.cur.as_ref().unwrap();
            cur.feed.status.written() >= cur.played.load(Ordering::Relaxed) + BUFFER as u64
        });
        stage.hear(BUFFER);
        stage.tick();
    }
    let next = stage.next();
    assert!(next.id != id && next.follow == Follow::Gapless && next.begin == 0.0 && next.tempo == Tempo::SAME);
}

#[test]
fn a_song_that_arrives_after_the_end_begins_at_0() {
    // so near the end that the mix may still begin when song 1 is over
    let mut stage = arrives_at(8.3, Mix { leave: 7.9, ..mix(Kind::Echo, 5.0) });
    stage.play_until_started(2);
    let (at, fade, start) = stage.start(2).unwrap();
    assert_eq!((fade, start), (0.0, 0.0));
    stage.play(frames(0.5));
    assert!(stage.is_level(at + 1, 0.125) && (stage.progress.last().unwrap().1 - 0.5).abs() < 0.02);
}

#[test]
fn a_song_that_begins_shortly_before_the_mix_has_none() {
    for (start_at, is_mixed) in [(3.9, true), (4.0, false), (4.9, false)] {
        let mut stage = Stage::new(TransitionMode::Mix);
        stage.engine.load(song(1, 8.0, level(0.25)), true, start_at);
        stage.preload(song(2, 8.0, level(0.125)), Follow::Mix(mix(Kind::Drop, 5.0)));
        stage.play_until_started(2);
        assert_eq!(stage.count("entered") == 1, is_mixed, "{start_at}");
    }
}

#[test]
fn odd_numbers_end_as_gapless() {
    let good = mix(Kind::Blend, 5.0);
    let gone = [
        Mix { leave: f64::NAN, ..good },
        Mix { leave: -1.0, ..good },
        Mix { leave: f64::INFINITY, ..good },
        Mix { leave: 8.2, ..good },
        Mix { length: f64::NAN, ..good },
        Mix { length: -2.0, ..good },
        Mix { length: 1e9, ..good },
        Mix { length: 5.0, ..good },
        Mix { enter: f64::NAN, ..good },
        Mix { enter: -0.5, ..good },
        Mix { enter: 50.0, ..good },
        Mix { enter: 8.09, length: 0.5, ..good },
        Mix { enter: 7.5, ..good },
        Mix { takeover: f32::NAN, ..good },
        Mix { takeover: -0.5, ..good },
    ];
    for plan in gone {
        let mut stage = Stage::of(Follow::Mix(plan));
        stage.play_until_started(2);
        assert_eq!(stage.names(), ["started 1", "started 2"], "{plan:?}");
        let (heard, fade, start) = stage.start(2).unwrap();
        assert_eq!((fade, start), (0.0, 0.0), "{plan:?}");
        assert!(heard.abs_diff(87 * 4096) <= BUFFER, "{plan:?}: {heard}");
    }
    let (nan, endless) = (f64::NAN, f64::INFINITY);
    let odd = |value: f32| Voice { volume: Curve::flat(value), bass: Curve::flat(value), filter: Curve::flat(value) };
    let played = [
        Mix { takeover: 7.0, ..good },
        Mix { length: 1e-9, ..good },
        Mix { tempo: Tempo { speed: nan, hold: nan, glide: nan }, ..good },
        Mix { tempo: Tempo { speed: 1e9, hold: 0.5, glide: -3.0 }, ..good },
        Mix { tempo: Tempo { speed: -4.0, hold: endless, glide: endless }, ..good },
        Mix { repeat: Some(Repeat { every: nan, level: f32::NAN }), ..good },
        Mix { repeat: Some(Repeat { every: -1.0, level: -1.0 }), ..good },
        Mix { repeat: Some(Repeat { every: 1e30, level: f32::INFINITY }), ..good },
        Mix { old: odd(f32::NAN), new: odd(f32::INFINITY), ..good },
    ];
    for plan in played {
        let mut stage = Stage::of(Follow::Mix(plan));
        stage.play_until_started(2);
        assert_eq!(stage.names(), ["started 1", "entered 2", "started 2"], "{plan:?}");
        stage.play(frames(0.5));
        assert!(stage.heard.iter().flatten().all(|sample| sample.abs() <= 1.0));
        assert!(stage.progress.iter().all(|(_, position, _)| position.is_finite()));
    }
}

#[test]
fn a_plan_for_one_song_does_not_hit_the_next() {
    let mut stage = Stage::of(Follow::Gapless);
    stage.play_to(87 * 4096 - 10);
    // the mixer goes on to song 2, and a plan for song 1 comes too late
    stage.hear(BUFFER);
    let late = output::Overlap { at: 60_000, frames: 1000, takeover: 500, old: Voice::PLAIN, new: Voice::PLAIN, repeat: None };
    stage.engine.send(MixCmd::Overlap(late));
    stage.play_until_started(2);
    stage.preload(song(3, 5.0, level(0.5)), Follow::Gapless);
    stage.play_until_started(3);
    assert_eq!(stage.names(), ["started 1", "started 2", "started 3"]);
    assert!(stage.start(3).unwrap().0.abs_diff(2 * 87 * 4096) <= BUFFER);
}

/// Songs 8 and 9 for a preview, 11.7 s long; that of the first is 0.5, that of the second 0.0625.
fn pair() -> [Request; 2] {
    [(8, 0.5), (9, 0.0625)].map(|(id, value)| song(id, 11.7, level(value)))
}

/// Song 1 (11.7 s) plays since 3 s, song 2 waits, and a preview has begun a second ago.
fn a_second_into_a_preview() -> Stage {
    let mut stage = Stage::with(song(1, 11.7, level(0.25)), song(2, 8.0, level(0.125)), Follow::Mix(mix(Kind::Blend, 9.0)));
    stage.play_to(frames(3.0));
    stage.listen(pair(), mix(Kind::Blend, 9.0));
    stage.play(frames(1.0));
    assert_eq!(stage.names(), ["started 1", "paused true"]);
    assert!(stage.engine.cur.as_ref().unwrap().req.track.id == 8 && !stage.places.is_empty());
    stage.said.clear();
    stage.progress.clear();
    stage
}

impl Stage {
    /// Plays the preview to its end, which is `wanted`.
    #[track_caller]
    fn play_until_over(&mut self, wanted: bool) {
        self.play_until("the preview is over", |stage| !stage.is_preview);
        assert_eq!(self.said.last().unwrap().1, Over(wanted));
    }

    #[track_caller]
    fn is_back(&self, id: u64, at: f64) {
        let cur = self.engine.cur.as_ref().unwrap();
        let place = self.engine.place(cur);
        assert!(cur.req.track.id == id && (place - at).abs() < 0.3 && self.engine.paused, "song {} at {place}, not {id} at {at}", cur.req.track.id);
    }
}

#[test]
fn a_preview_plays_the_pair_and_puts_the_song_back() {
    let blend = Follow::Mix(mix(Kind::Blend, 44.0));
    let end = 46.0;
    // when song 2 comes in, and how long its fade is
    let cases = [(TransitionMode::Mix, blend, 44.0, 2.0), (TransitionMode::Mix, Follow::Gapless, end, 0.0), (TransitionMode::Mix, Follow::AsSet, end - 1.0, 1.0), (TransitionMode::Crossfade, Follow::AsSet, end - 1.0, 1.0), (TransitionMode::Off, Follow::AsSet, end, 0.0)];
    for (i, (mode, follow, leaves, fade)) in cases.into_iter().enumerate() {
        let mut stage = Stage::new(mode);
        stage.engine.load(served(1, test_wav(RATE, end), end), true, 41.0);
        stage.until("song 1 begins", |stage| stage.count("started") == 1);
        stage.preload(song(2, 8.0, level(0.125)), follow);
        stage.play(frames(1.0));
        let begin = stage.heard.len() + HUSH;
        stage.listen(pair(), mix(Kind::Blend, 9.0));
        if i == 0 {
            stage.play_until_over(false);
            assert_eq!(stage.left(begin + frames(4.0)), 0.5);
            assert!((stage.left(begin + frames(9.0)) - 0.28125).abs() < 1e-3, "half of both");
            assert_eq!(stage.left(begin + frames(12.0)), 0.0625);
            assert!(stage.measured.contains(&8) && stage.measured.contains(&9));
            assert_eq!(stage.fed.last(), Some(&true), "both have arrived");
        } else {
            stage.play(frames(1.0));
            stage.ask(AudioCmd::EndAudition);
            stage.tick();
        }
        assert_eq!(stage.names(), ["started 1", "paused true", "over"]);
        stage.is_back(1, 42.0);
        assert_eq!((stage.engine.transition.mode, stage.next().follow), (mode, follow));
        let over = stage.heard.len();
        stage.play(frames(0.5));
        assert!(stage.is_level(over + 480, 0.0), "it is paused");
        assert_eq!(stage.names(), ["started 1", "paused true", "over"]);

        stage.said.clear();
        stage.progress.clear();
        stage.ask(AudioCmd::Toggle);
        let begin = stage.heard.len();
        stage.play_until_started(2);
        let expected: &[&str] = if follow == blend { &["paused false", "entered 2", "started 2"] } else { &["paused false", "started 2"] };
        assert_eq!(stage.names(), expected, "{mode:?}, {follow:?}");
        assert!((stage.progress[0].1 - 42.0).abs() < 0.3, "{}", stage.progress[0].1);
        let (at, faded, _) = stage.start(2).unwrap();
        assert_eq!(faded, fade);
        let at = stage.entered_at().unwrap_or(at);
        assert!(at.abs_diff(begin + frames(leaves - 42.0)) <= 2 * BUFFER, "{mode:?}, {follow:?}: {at}");
    }
}

#[test]
fn a_preview_lasts_from_eight_seconds_before_the_overlap_to_eight_after_it() {
    for (kind, leave) in KINDS.map(|kind| (kind, 9.0)).into_iter().chain([(Kind::Blend, 3.0), (Kind::Echo, 3.0)]) {
        let plan = mix(kind, leave);
        let mut stage = Stage::new(TransitionMode::Off);
        stage.listen(pair(), plan);
        stage.play_until_over(false);
        let begins = (leave - AROUND).max(0.0);
        let all = frames(leave - begins + plan.length + AROUND);
        assert!(stage.heard.len().abs_diff(all) <= 3 * BUFFER, "{kind:?}: {}, not {all}", stage.heard.len());

        let (_, old, new) = stage.places[0];
        assert!((old.unwrap() - begins).abs() < 0.3 && new.is_none(), "{kind:?}: {old:?}, {new:?}");
        for &(now, old, new) in &stage.places {
            let place = begins + now as f64 / f64::from(RATE);
            assert!(old.is_none_or(|old| (old - place).abs() < 0.02), "{kind:?}: {old:?}, not {place}");
            assert!(new.is_none_or(|new| (new - plan.enter - plan.tempo.passed(place - leave)).abs() < 0.02), "{kind:?}: {new:?} at {place}");
            assert_eq!(old.is_some(), place < leave + plan.length + 0.015 && (old.is_some() || place < leave + plan.length - 0.015), "{kind:?}: the old one at {place}");
            assert_eq!(new.is_some(), place >= leave - 0.015 && (new.is_some() || place > leave + 0.015), "{kind:?}: the new one at {place}");
        }
        let end = stage.places.last().unwrap().2.unwrap();
        let expected = plan.enter + plan.tempo.passed(plan.length + AROUND);
        assert!((end - expected).abs() < 0.5, "{kind:?}: {end}, not {expected}");
    }
}

#[test]
fn the_places_of_the_pair_are_told_every_200_ms() {
    let mut stage = a_second_into_a_preview();
    stage.places.clear();
    for (ago, told) in [(0, 0), (150, 0), (200, 1), (0, 1)] {
        stage.engine.last_progress = Instant::now().checked_sub(Duration::from_millis(ago)).unwrap();
        stage.engine.tick(&stage.tx);
        stage.read();
        assert_eq!(stage.places.len(), told, "{ago} ms after the last");
    }
}

#[test]
fn a_song_that_is_shorter_ends_the_preview_sooner() {
    let mut stage = Stage::new(TransitionMode::Off);
    let [old, _] = pair();
    stage.listen([old, song(9, 5.0, level(0.0625))], mix(Kind::Blend, 3.0));
    stage.play_until_over(false);
    let heard = 3.0 + mix(Kind::Blend, 3.0).tempo.heard(54.0 * 4096.0 / f64::from(RATE) - 1.25);
    assert!(stage.heard.len().abs_diff(frames(heard)) <= 3 * BUFFER, "{}", stage.heard.len());
}

#[test]
fn a_preview_stays_at_the_rate_of_the_output() {
    let mut stage = Stage::at_rate(TransitionMode::Off, 48_000);
    #[cfg(target_os = "linux")]
    {
        stage.engine.rates.clock = Some((Some(server::Clock { default: 48_000, allowed: vec![44_100, 96_000] }), Instant::now()));
    }
    let clock = Arc::as_ptr(&stage.engine.output.as_ref().unwrap().clock);
    stage.engine.load(served(1, test_wav(48_000, 20.0), 20.0), true, 0.0);
    stage.until("song 1 begins", |stage| stage.count("started") == 1);
    stage.play(48_000);
    stage.listen(pair(), mix(Kind::Blend, 3.0));
    stage.play_until_over(false);
    stage.is_back(1, 1.0);
    stage.ask(AudioCmd::Toggle);
    stage.play(48_000);
    assert!((stage.progress.last().unwrap().1 - 2.0).abs() < 0.3);
    let output = stage.engine.output.as_ref().unwrap();
    assert!(Arc::as_ptr(&output.clock) == clock && output.rate == 48_000, "it was opened again");
}

#[test]
fn a_song_keeps_the_rate_it_was_played_at() {
    let mut stage = Stage::at_rate(TransitionMode::Crossfade, 48_000);
    #[cfg(target_os = "linux")]
    {
        stage.engine.rates.clock = Some((Some(server::Clock { default: 48_000, allowed: vec![44_100] }), Instant::now()));
    }
    stage.engine.load(served(1, test_wav(48_000, 4.0), 4.0), true, 0.0);
    stage.until("song 1 begins", |stage| stage.count("started") == 1);
    stage.preload(song(2, 8.0, level(0.125)), Follow::AsSet);
    stage.play_until_started(2);
    stage.play(2 * 48_000);
    stage.listen(pair(), mix(Kind::Blend, 3.0));
    stage.play(48_000);
    stage.ask(AudioCmd::EndAudition);
    // before the next tick, which would open a real output for another rate
    let cur = stage.engine.cur.as_ref().unwrap();
    assert!(cur.req.track.id == 2 && cur.held.is_none() && cur.out_rate.load(Ordering::Acquire) == 48_000);
    stage.ask(AudioCmd::Toggle);
    stage.play(48_000);
    assert!((stage.progress.last().unwrap().1 - 3.0).abs() < 0.3);
}

#[test]
fn nothing_of_a_preview_is_left_for_the_song() {
    for is_whole in [true, false] {
        let mut stage = Stage::with(song(1, 11.7, level(0.0)), song(2, 8.0, level(0.125)), Follow::Gapless);
        stage.play(frames(1.0));
        stage.listen([(8, 0.5), (9, 0.5)].map(|(id, value)| song(id, 11.7, level(value))), mix(Kind::Blend, 3.0));
        if is_whole {
            stage.play_until_over(false);
        } else {
            stage.play(frames(1.0));
            stage.ask(AudioCmd::EndAudition);
        }
        assert!(stage.heard.last().unwrap()[0] > 0.4);
        stage.play(frames(0.5));
        stage.ask(AudioCmd::Toggle);
        let begin = stage.heard.len();
        stage.play(frames(0.5));
        assert_eq!(stage.heard[begin..].iter().filter(|frame| **frame != [0.0; 2]).count(), 0, "frames of the preview");
    }
}

#[test]
fn a_preview_begins_and_ends_without_a_click() {
    let tone = |id| song(id, 11.7, |i| ((f64::from(i) * 440.0 * std::f64::consts::TAU / f64::from(RATE)).sin() * 16_384.0) as i16);
    let mut steps = Vec::new();
    for place in 0..12 {
        let mut stage = Stage::with(tone(1), tone(2), Follow::Gapless);
        // the cut falls anywhere in a wave of 100 frames
        stage.play(frames(0.5) + place * 9);
        let step = |stage: &Stage, from: usize| stage.heard[from..].windows(2).map(|pair| (pair[1][0] - pair[0][0]).abs()).fold(0.0, f32::max);
        let begin = stage.heard.len() - DELAY;
        let of_the_tone = step(&stage, BUFFER);
        stage.listen([tone(8), tone(9)], mix(Kind::Blend, 9.0));
        stage.play(frames(0.5) + place * 9);
        let end = stage.heard.len() - DELAY;
        let at_the_begin = step(&stage, begin);
        stage.ask(AudioCmd::EndAudition);
        stage.play(frames(0.2));
        stage.ask(AudioCmd::Toggle);
        stage.play(frames(0.2));
        steps.push([of_the_tone, at_the_begin, step(&stage, end)]);
    }
    assert!(steps.iter().all(|[tone, begin, end]| begin.max(*end) < tone * 1.05), "{steps:?}");
}

#[test]
fn commands_that_end_a_preview_are_carried_out_after_it() {
    let mut stage = a_second_into_a_preview();
    stage.ask(AudioCmd::Pause);
    stage.play(BUFFER);
    assert_eq!(stage.names(), ["over", "paused true"]);
    stage.is_back(1, 3.0);

    let mut stage = a_second_into_a_preview();
    stage.ask(AudioCmd::Toggle);
    let begin = stage.heard.len();
    stage.play(frames(1.0));
    assert_eq!(stage.names(), ["over", "paused false"]);
    assert!((stage.progress[0].1 - 3.0).abs() < 0.3 && stage.is_level(begin + HUSH + 480, 0.25));

    let mut stage = a_second_into_a_preview();
    stage.ask(AudioCmd::Seek(10.0));
    stage.play(BUFFER);
    assert_eq!((stage.names(), stage.progress.len(), stage.progress[0].1), (vec!["over".to_string()], 1, 10.0));
    // the 126 blocks of the file, not the whole seconds that the track says
    let length = 126.0 * 4096.0 / f64::from(RATE);
    assert!((stage.progress[0].2 - length).abs() < 1e-3, "{}, not {length}", stage.progress[0].2);
    stage.is_back(1, 10.0);

    let mut stage = a_second_into_a_preview();
    let Request { source, codec, track, quality, loudness } = song(3, 5.0, level(0.75));
    stage.ask(AudioCmd::Load { source, codec, track, play: true, quality, start_at: 0.0, loudness });
    let begin = stage.heard.len();
    stage.play(frames(1.0));
    assert_eq!(stage.names(), ["over", "started 3"]);
    assert!(stage.is_level(begin + HUSH + 480, 0.75) && stage.engine.next.is_none());

    let mut stage = a_second_into_a_preview();
    stage.ask(AudioCmd::StartAt { at: Instant::now(), pos: 5.0 });
    stage.tick();
    assert_eq!(stage.names(), ["over", "paused false"]);

    for (cmd, has_output) in [(AudioCmd::Halt, true), (AudioCmd::Stop, false), (AudioCmd::SetDevice("another".into()), false)] {
        let mut stage = a_second_into_a_preview();
        let decks = stage.engine.next_id;
        stage.ask(cmd);
        assert_eq!(stage.engine.next_id, decks, "a song that goes at once is not loaded again");
        (0..5).for_each(|_| stage.tick());
        assert_eq!(stage.names(), ["over"]);
        assert!(!stage.engine.active() && stage.engine.output.is_some() == has_output && stage.engine.transition.mode == TransitionMode::Mix);
    }
}

#[test]
fn what_is_asked_in_a_preview_holds_for_the_song_after_it() {
    let blend = |leave| Follow::Mix(mix(Kind::Blend, leave));
    let set = |mode| AudioCmd::SetTransition(Transition { mode, seconds: 1.0 });
    type Ask = fn(&mut Stage);
    // the next song and how it follows then
    let cases: [(Ask, Option<(u64, Follow)>); 9] = [
        (|_| {}, Some((2, blend(9.0)))),
        (
            |stage| {
                for mode in [TransitionMode::Crossfade, TransitionMode::Mix] {
                    stage.ask(AudioCmd::SetTransition(Transition { mode, seconds: 1.0 }));
                }
            },
            Some((2, Follow::AsSet)),
        ),
        (|stage| stage.preload(song(3, 8.0, level(0.75)), Follow::Mix(mix(Kind::Blend, 8.0))), Some((3, blend(8.0)))),
        (|stage| stage.preload(song(3, 8.0, level(0.75)), Follow::Mix(mix(Kind::Blend, 3.5))), Some((3, Follow::Gapless))),
        (|stage| stage.ask(AudioCmd::ClearPreload), None),
        (|stage| stage.ask(AudioCmd::Refollow { track_id: 2, follow: Follow::AsSet }), Some((2, Follow::AsSet))),
        (|stage| stage.ask(AudioCmd::Refollow { track_id: 9, follow: Follow::AsSet }), Some((2, blend(9.0)))),
        (|stage| stage.ask(AudioCmd::SetTransition(Transition { mode: TransitionMode::Mix, seconds: 7.0 })), Some((2, blend(9.0)))),
        (
            |stage| {
                stage.ask(AudioCmd::SetTransition(Transition { mode: TransitionMode::Off, seconds: 1.0 }));
                stage.preload(song(3, 8.0, level(0.75)), Follow::Gapless);
            },
            Some((3, Follow::AsSet)),
        ),
    ];
    for (i, (ask, expected)) in cases.into_iter().enumerate() {
        let mut stage = a_second_into_a_preview();
        ask(&mut stage);
        stage.play(frames(0.5));
        assert!(stage.is_preview && stage.names().is_empty(), "{i}: it goes on");
        stage.ask(AudioCmd::EndAudition);
        stage.tick();
        assert_eq!(stage.engine.next.as_ref().map(|next| (next.req.track.id, next.follow)), expected, "{i}");
    }

    // carrying it out would ask the sound server
    let mut stage = a_second_into_a_preview();
    assert!(matches!(stage.engine.meanwhile(AudioCmd::ListDevices, &stage.tx), Some(AudioCmd::ListDevices)));
    stage.tick();
    assert!(stage.is_preview);

    let mut stage = a_second_into_a_preview();
    stage.ask(set(TransitionMode::Off));
    stage.ask(AudioCmd::Toggle);
    let begin = stage.heard.len();
    stage.play_until_started(2);
    assert_eq!(stage.names(), ["over", "paused false", "started 2"]);
    let (at, fade, start) = stage.start(2).unwrap();
    assert_eq!((fade, start), (0.0, 0.0));
    assert!(at.abs_diff(begin + HUSH + 126 * 4096 - frames(3.0)) <= 2 * BUFFER, "{at}");

    let mut stage = a_second_into_a_preview();
    stage.ask(AudioCmd::ClearPreload);
    stage.ask(AudioCmd::Toggle);
    stage.play_until_said(&Ended);
    assert_eq!(stage.names(), ["over", "paused false", "ended"]);
}

#[test]
fn the_volume_and_the_loudness_reach_the_pair() {
    let quieter = Some(Loudness { gain_db: -6.020_6, peak: 1.0, album: None });
    let mut stage = Stage::new(TransitionMode::Off);
    stage.engine.load(Request { loudness: quieter, ..song(1, 8.0, level(0.25)) }, true, 0.0);
    stage.play(frames(1.0));
    stage.listen(pair().map(|song| Request { loudness: quieter, ..song }), mix(Kind::Blend, 9.0));
    let hears = |stage: &mut Stage, value| {
        stage.play(BUFFER);
        let from = stage.heard.len();
        stage.play(frames(0.2));
        assert!(stage.is_level(from, value), "{}, not {value}", stage.heard.last().unwrap()[0]);
    };
    stage.play(HUSH + 480);
    hears(&mut stage, 0.5);
    stage.ask(AudioCmd::SetNormalize(Normalize::Track));
    hears(&mut stage, 0.25);
    stage.ask(AudioCmd::SetVolume(0.5));
    hears(&mut stage, 0.125);
    assert!(stage.is_preview);
    stage.ask(AudioCmd::Toggle);
    stage.play(HUSH + 480);
    hears(&mut stage, 0.0625);
}

#[test]
fn without_a_song_nothing_is_loaded_after_a_preview() {
    for is_whole in [true, false] {
        let mut stage = Stage::new(TransitionMode::Mix);
        stage.listen(pair(), mix(Kind::Blend, 3.0));
        if is_whole {
            stage.play_until_over(false);
        } else {
            stage.play(frames(1.0));
            // there is nothing that it could follow
            stage.preload(song(3, 8.0, level(0.75)), Follow::AsSet);
            stage.ask(AudioCmd::EndAudition);
        }
        stage.tick();
        stage.ask(AudioCmd::Toggle);
        let over = stage.heard.len();
        stage.play(frames(0.5));
        assert_eq!(stage.names(), ["over"]);
        assert!(stage.progress.is_empty() && !stage.engine.active() && stage.is_level(over + 480, 0.0));
    }
    // and without a preview its end is none
    let mut stage = Stage::of(Follow::AsSet);
    stage.ask(AudioCmd::EndAudition);
    stage.play(frames(0.5));
    assert_eq!(stage.names(), ["started 1"]);
}

#[test]
fn a_paused_song_stays_paused_at_its_place() {
    let mut stage = Stage::new(TransitionMode::Off);
    stage.engine.load(song(1, 11.7, level(0.25)), true, 9.5);
    stage.play(frames(0.5));
    stage.ask(AudioCmd::Pause);
    stage.play(BUFFER);
    stage.listen(pair(), mix(Kind::Blend, 3.0));
    stage.play_until_over(false);
    let over = stage.heard.len();
    stage.play(frames(0.5));
    assert_eq!(stage.names(), ["started 1", "paused true", "over"], "it is not told again that it is paused");
    assert!(stage.is_level(over + 480, 0.0));
    stage.is_back(1, 10.0);
}

#[test]
fn a_preview_in_the_overlap_of_a_mix_leaves_that_out() {
    // the engine has heard that song 2 has come in, or not yet
    for is_known in [true, false] {
        let mut stage = Stage::of(Follow::Mix(mix(Kind::Blend, 5.0)));
        let place = if is_known {
            stage.play_to(frames(5.5));
            5.5
        } else {
            stage.play_to(frames(4.995));
            stage.hear(BUFFER);
            assert!(!stage.engine.entered);
            5.0
        };
        stage.said.clear();
        stage.listen(pair(), mix(Kind::Blend, 9.0));
        stage.play(frames(1.0));
        stage.ask(AudioCmd::EndAudition);
        stage.play(BUFFER);
        stage.is_back(1, place);
        stage.ask(AudioCmd::Toggle);
        let begin = stage.heard.len();
        stage.play_until_started(2);
        assert_eq!(stage.names(), ["paused true", "over", "paused false", "started 2"]);
        let (at, fade, start) = stage.start(2).unwrap();
        assert_eq!((fade, start), (0.0, 0.0));
        // one callback of the hush is over
        assert!(at.abs_diff(begin + HUSH - BUFFER + 87 * 4096 - frames(place)) <= 2 * BUFFER, "{at}");
    }
}

#[test]
fn a_preview_at_a_takeover_belongs_to_the_old_song() {
    for (mode, follow, leaves) in WITHOUT_A_MIX {
        let mut stage = Stage::within(mode, song(1, 8.0, level(0.25)), song(2, 8.0, level(0.125)), follow);
        stage.play_to(leaves - 10);
        // the mixer goes over to song 2, of which the engine does not know yet
        stage.hear(BUFFER);
        assert!(stage.next().played.load(Ordering::Relaxed) > 0);
        stage.listen(pair(), mix(Kind::Blend, 9.0));
        stage.play(frames(1.0));
        stage.ask(AudioCmd::EndAudition);
        stage.play(BUFFER);
        stage.is_back(1, leaves as f64 / f64::from(RATE));
        stage.ask(AudioCmd::Toggle);
        stage.play_until_started(2);
        stage.play(frames(1.1));
        assert_eq!(stage.names(), ["started 1", "paused true", "over", "paused false", "started 2"], "{mode:?}, {follow:?}");
        let from = stage.heard.len();
        stage.play(frames(0.2));
        assert!(stage.is_level(from, 0.125));
    }
    // the last song has been heard, and the engine does not know yet
    let mut stage = Stage::new(TransitionMode::Off);
    stage.engine.load(song(1, 8.0, level(0.25)), true, 0.0);
    stage.play_to(87 * 4096 - 10);
    stage.hear(BUFFER);
    stage.listen(pair(), mix(Kind::Blend, 9.0));
    stage.play(frames(1.0));
    stage.ask(AudioCmd::Toggle);
    stage.play_until_said(&Ended);
    assert_eq!(stage.names(), ["started 1", "paused true", "over", "paused false", "ended"]);
}

#[test]
fn what_the_mixer_does_with_the_pair_does_not_reach_the_song() {
    for (kind, at) in [(Kind::Blend, 3.0), (Kind::Blend, 4.0), (Kind::Blend, 5.0), (Kind::Echo, 3.0)] {
        let mut stage = Stage::of(Follow::AsSet);
        stage.play_to(frames(2.0));
        stage.listen(pair(), mix(kind, 3.0));
        stage.play(HUSH + frames(at) - 10);
        // the pair goes on by a step of which the engine does not know yet
        stage.hear(BUFFER);
        stage.ask(AudioCmd::EndAudition);
        stage.play(BUFFER);
        stage.is_back(1, 2.0);
        assert_eq!(stage.next().req.track.id, 2);
        stage.ask(AudioCmd::Toggle);
        let begin = stage.heard.len();
        stage.play(frames(1.0));
        assert!(stage.is_level(begin + HUSH - BUFFER + 480, 0.25), "{kind:?}");
        stage.play_until_started(2);
        assert_eq!(stage.names(), ["started 1", "paused true", "over", "paused false", "started 2"], "{kind:?}");
        assert!(stage.engine.let_go.is_empty() && !stage.engine.entered);
    }
}

#[test]
fn a_song_that_was_still_loading_is_told_after_the_preview() {
    for plays in [false, true] {
        let (first, gate) = waits(1);
        let mut stage = Stage::new(TransitionMode::Off);
        stage.engine.load(first, true, 0.0);
        stage.tick();
        stage.listen(pair(), mix(Kind::Blend, 3.0));
        stage.play(frames(1.0));
        stage.ask(if plays { AudioCmd::Toggle } else { AudioCmd::EndAudition });
        gate.wait();
        stage.until("song 1 begins", |stage| stage.count("started") == 1);
        let expected: &[&str] = if plays { &["paused true", "over", "paused false", "started 1"] } else { &["paused true", "over", "started 1"] };
        assert_eq!(stage.names(), expected);
        assert!(matches!(stage.said.last().unwrap().1, Said::Started { playing, start: 0.0, .. } if playing == plays));
        assert_eq!(stage.engine.paused, !plays);
    }
}

#[test]
fn a_start_that_was_still_to_come_is_a_song_that_plays() {
    let mut stage = Stage::new(TransitionMode::Off);
    let (first, gate) = waits(1);
    stage.engine.load(first, true, 0.0);
    stage.ask(AudioCmd::StartAt { at: Instant::now() + Duration::from_secs(1), pos: 2.0 });
    stage.listen(pair(), mix(Kind::Blend, 3.0));
    gate.wait();
    stage.play(frames(1.0));
    stage.ask(AudioCmd::EndAudition);
    stage.until("song 1 begins", |stage| stage.count("started") == 1);
    assert_eq!(stage.names(), ["paused false", "paused true", "over", "started 1"]);
    stage.is_back(1, 2.0);
}

#[test]
fn a_preview_that_cannot_go_on_says_so() {
    let long = Mix { length: 4.0, takeover: 0.9, enter: 0.0, ..mix(Kind::Crossfade, 3.0) };
    let good = |id| song(id, 11.7, level(0.5));
    let cases = [
        ("the new one is not there", [good(8), at(9, TEST_NOBODY, 11.0)], long),
        ("the old one is not there", [at(8, TEST_NOBODY, 11.0), good(9)], long),
        ("the new one breaks off", [good(8), breaks_off(9, 3.0, 0.125)], long),
        ("the new one breaks off after the overlap", [good(8), breaks_off(9, 6.0, 0.125)], long),
        ("the old one breaks off before the overlap", [breaks_off(8, 2.5, 0.125), good(9)], long),
        ("the old one breaks off in the overlap", [breaks_off(8, 4.5, 0.125), good(9)], long),
        ("it does not fit the old song", [good(8), good(9)], Mix { leave: 40.0, ..long }),
        ("it does not fit the new song", [good(8), good(9)], Mix { enter: 40.0, ..long }),
        ("not a number", [good(8), good(9)], Mix { leave: f64::NAN, ..long }),
        ("no number", [good(8), good(9)], Mix { leave: f64::INFINITY, ..long }),
        ("too long", [good(8), good(9)], Mix { length: f64::NAN, ..long }),
    ];
    for (what, pair, plan) in cases {
        let mut stage = Stage::of(Follow::Mix(mix(Kind::Blend, 5.0)));
        stage.play_to(frames(2.0));
        stage.listen(pair, plan);
        let deadline = Instant::now() + Duration::from_secs(40);
        while stage.is_preview {
            assert!(Instant::now() < deadline, "{what}");
            stage.play(BUFFER);
        }
        assert_eq!(stage.names(), ["started 1", "paused true", "over, with a message"], "{what}");
        stage.is_back(1, 2.0);
        stage.ask(AudioCmd::Toggle);
        stage.play_until_started(2);
        assert_eq!(stage.count("entered"), 1, "{what}");
    }
}

#[test]
fn a_new_song_that_comes_too_late_ends_the_preview() {
    let (second, _gate) = waits(9);
    let mut stage = Stage::new(TransitionMode::Off);
    let [old, _] = pair();
    stage.listen([old, second], mix(Kind::Blend, 3.0));
    while stage.is_preview {
        assert!(stage.heard.len() < frames(4.0));
        stage.until("the old one is ready", |stage| {
            let cur = stage.engine.cur.as_ref();
            cur.is_none_or(|cur| cur.held.is_none() && cur.feed.status.written() >= cur.played.load(Ordering::Relaxed) + BUFFER as u64)
        });
        stage.hear(BUFFER);
        stage.tick();
    }
    assert_eq!(stage.names(), ["over, with a message"]);
    assert!(stage.heard.len().abs_diff(frames(3.0)) < frames(0.2) && !stage.engine.active());
}

#[test]
fn another_preview_takes_the_place_of_the_first() {
    // before, in and after the overlap of the first
    for at in [1.0, 4.5, 7.0] {
        let mut stage = Stage::of(Follow::AsSet);
        stage.play_to(frames(2.0));
        stage.listen(pair(), mix(Kind::Blend, 3.0));
        stage.play(frames(at));
        stage.places.clear();
        let begin = stage.heard.len() + HUSH;
        stage.listen([song(18, 11.7, level(0.75)), song(19, 11.7, level(0.375))], mix(Kind::Echo, 3.0));
        stage.play(frames(2.0));
        assert!(stage.is_level(begin + 480, 0.75));
        assert!(stage.places.iter().all(|(now, old, new)| (old.unwrap() - now.saturating_sub(begin) as f64 / f64::from(RATE)).abs() < 0.02 && new.is_none()));
        stage.play_until_over(false);
        assert_eq!(stage.names(), ["started 1", "paused true", "over"]);
        stage.is_back(1, 2.0);
        stage.ask(AudioCmd::Toggle);
        stage.play_until_started(2);
        assert_eq!(stage.names(), ["started 1", "paused true", "over", "paused false", "started 2"]);
    }
}

#[test]
fn an_output_that_fails_ends_a_preview() {
    for at in [1.0, 4.5] {
        let mut stage = Stage::of(Follow::Mix(mix(Kind::Blend, 5.0)));
        stage.listen(pair(), mix(Kind::Blend, 3.0));
        stage.play(frames(at));
        stage.engine.output.as_ref().unwrap().broken.store(true, Ordering::Relaxed);
        (0..5).for_each(|_| stage.tick());
        assert_eq!(stage.names(), ["started 1", "paused true", "over, with a message", "output failed"]);
        assert!(!stage.engine.active() && stage.engine.output.is_none());
    }
}

/// Song 1 (0.25) fades out over two seconds, from its second on. Song 2 (0.125) follows after 8 s.
fn falling_asleep(follow: Follow) -> Stage {
    let mut stage = Stage::of(follow);
    stage.play_to(frames(1.0));
    stage.ask(AudioCmd::FadeOut(Duration::from_secs(2)));
    stage
}

impl Stage {
    fn is_asleep(&self) -> bool {
        self.engine.paused && self.names().last().is_some_and(|said| said == "paused true") && *self.heard.last().unwrap() == [0.0; 2]
    }
}

#[test]
fn a_fade_out_is_told_as_a_pause_once_it_is_silent() {
    let mut stage = falling_asleep(Follow::Gapless);
    stage.play(frames(1.0));
    assert!((stage.left(frames(1.99)) - 0.125).abs() < 2e-3, "half of it: {}", stage.left(frames(1.99)));
    stage.play_to(frames(2.99));
    assert_eq!(stage.names(), ["started 1"], "until then the song plays");
    stage.play_to(frames(3.05));
    assert_eq!(stage.names(), ["started 1", "paused true"]);
    let (_, place, _) = *stage.progress.last().unwrap();
    assert!((place - 3.0).abs() < 0.02, "{place}");
    stage.play(frames(1.0));
    assert!(stage.is_asleep());

    let begin = stage.heard.len();
    stage.ask(AudioCmd::Toggle);
    stage.play(frames(1.0));
    assert!(stage.names().last().unwrap() == "paused false" && stage.is_level(begin + BUFFER + 480, 0.25));
    assert!((stage.progress.last().unwrap().1 - 4.0).abs() < 0.02, "it goes on where it was");
}

#[test]
fn a_fade_out_that_is_ended_is_loud_again_and_tells_nothing() {
    type Do = fn(&mut Stage);
    let ends: [(&str, Do, &[&str], f32); 5] = [
        ("the end of the fade", |stage| stage.ask(AudioCmd::EndFade), &[], 0.25),
        ("a seek", |stage| stage.ask(AudioCmd::Seek(3.0)), &[], 0.25),
        ("a start on a frame", |stage| stage.ask(AudioCmd::StartAt { at: Instant::now(), pos: 3.0 }), &["paused false"], 0.25),
        (
            "another song",
            |stage| {
                let Request { source, codec, track, quality, loudness } = song(3, 8.0, level(0.5));
                stage.ask(AudioCmd::Load { source, codec, track, play: true, quality, start_at: 0.0, loudness });
            },
            &["started 3"],
            0.5,
        ),
        ("a pause and play", |stage| (0..2).for_each(|_| stage.ask(AudioCmd::Toggle)), &["paused true", "paused false"], 0.25),
    ];
    for (what, end, told, value) in ends {
        let mut stage = falling_asleep(Follow::Gapless);
        stage.play(frames(1.0));
        end(&mut stage);
        let begin = stage.heard.len();
        stage.play(frames(2.5));
        assert_eq!(stage.names()[1..], *told, "{what}");
        assert!(!stage.engine.paused && stage.is_level(begin + frames(0.5), value), "{what}");
    }

    // the mixer has just come to the end of it, and the engine does not know yet
    let mut stage = falling_asleep(Follow::Gapless);
    stage.play_to(frames(2.99));
    stage.hear(frames(0.05));
    stage.ask(AudioCmd::EndFade);
    let begin = stage.heard.len();
    stage.play(frames(1.0));
    assert!(stage.names() == ["started 1"] && stage.is_level(begin + BUFFER + 480, 0.25));

    // and after that it is a pause like any other
    let mut stage = falling_asleep(Follow::Gapless);
    stage.play(frames(2.5));
    stage.ask(AudioCmd::EndFade);
    stage.play(frames(0.5));
    assert!(stage.is_asleep());
}

#[test]
fn a_pause_in_a_fade_out_is_told_once() {
    let mut stage = falling_asleep(Follow::Gapless);
    stage.play(frames(1.0));
    stage.ask(AudioCmd::Pause);
    stage.play(frames(3.0));
    assert!(stage.names() == ["started 1", "paused true"] && stage.is_asleep());
    // paused music has nothing to fade
    stage.ask(AudioCmd::FadeOut(Duration::from_secs(1)));
    stage.play(frames(1.5));
    assert!(stage.names() == ["started 1", "paused true"] && stage.is_asleep());
    stage.ask(AudioCmd::Toggle);
    let begin = stage.heard.len();
    stage.play(frames(2.0));
    assert!(stage.names().last().unwrap() == "paused false" && stage.is_level(begin + BUFFER + 480, 0.25));
}

#[test]
fn the_next_song_goes_on_with_a_fade_out() {
    for follow in [Follow::Gapless, Follow::Mix(mix(Kind::Blend, 6.5))] {
        let mut stage = Stage::of(follow);
        stage.play_to(frames(6.6));
        stage.ask(AudioCmd::FadeOut(Duration::from_secs(3)));
        stage.play_until_started(2);
        assert!(!stage.engine.paused);
        stage.play_to(frames(10.0));
        assert!(stage.names().last().unwrap() == "paused true" && stage.is_asleep(), "{:?}", stage.names());
        assert_eq!(stage.count("paused"), 1);
        assert_eq!(stage.engine.cur.as_ref().unwrap().req.track.id, 2);
    }
}

pub const MODES: [TransitionMode; 3] = [TransitionMode::Off, TransitionMode::Crossfade, TransitionMode::Mix];

/// Song 1 (0.25) plays up to so many buffers before the end of the one in which song 2 (0.125) takes over.
fn just_before_the_takeover(mode: TransitionMode, buffers: usize) -> Stage {
    let follow = if mode == TransitionMode::Mix { Follow::Gapless } else { Follow::AsSet };
    let stage = || Stage::within(mode, song(1, 4.0, level(0.25)), song(2, 4.0, level(0.125)), follow);
    let mut whole = stage();
    whole.play_until_started(2);
    let mut stage = stage();
    stage.play_to(whole.start(2).unwrap().0 - buffers * BUFFER);
    assert_eq!(stage.names(), ["started 1"], "{mode:?}");
    stage
}

#[test]
fn a_fade_out_that_ends_with_a_takeover_is_a_pause_of_the_new_song() {
    for mode in MODES {
        let mut stage = just_before_the_takeover(mode, 10);
        // one frame before the end of the buffer with the takeover
        stage.ask(AudioCmd::FadeOut(Duration::from_secs_f64((10 * BUFFER - 1) as f64 / f64::from(RATE) + 1e-6)));
        stage.play(10 * BUFFER);
        stage.play(frames(1.0));
        assert_eq!((stage.count("paused true"), stage.count("started 2")), (1, 1), "{mode:?}: {:?}", stage.said);
        assert!(matches!(stage.said.last(), Some((_, Said::Started { id: 2, playing: false, .. }))), "{mode:?}: {:?}", stage.said);
        assert!(stage.engine.paused && *stage.heard.last().unwrap() == [0.0; 2], "{mode:?}");
        stage.ask(AudioCmd::Toggle);
        let begin = stage.heard.len();
        stage.play(frames(1.5));
        assert!(stage.names().last().unwrap() == "paused false" && stage.is_level(begin + frames(1.0), 0.125), "{mode:?}");
    }
}

/// Song 1 (0.25) has just ended, which the engine does not know yet, and song 2 (0.125) still loads. The barrier lets
/// it come.
fn ends_before_the_next(mode: TransitionMode) -> (Stage, Arc<std::sync::Barrier>) {
    let (second, gate) = waits(2);
    (ends_before(mode, Some(second)), gate)
}

fn ends_before(mode: TransitionMode, second: Option<Request>) -> Stage {
    let mut stage = Stage::new(mode);
    stage.engine.load(song(1, 2.0, level(0.25)), true, 0.0);
    stage.until("song 1 begins", |stage| stage.count("started") == 1);
    if let Some(second) = second {
        stage.preload(second, if mode == TransitionMode::Mix { Follow::Gapless } else { Follow::AsSet });
    }
    loop {
        stage.hear(BUFFER);
        if stage.engine.output.as_ref().unwrap().events.slots() > 0 {
            break;
        }
        assert!(stage.heard.len() < frames(4.0), "{mode:?}: song 1 does not end");
        stage.tick();
        std::thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(stage.names(), ["started 1"], "{mode:?}");
    stage
}

/// The song that the engine was given to follow.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Second {
    IsThere,
    Loads,
    /// It loads, and that will fail.
    Fails,
    Missing,
}

impl Stage {
    /// Song 1 (0.25) plays, and from here on the engine talks to `app`.
    pub fn under_way(app: Sender<AudioEv>) -> Self {
        let mut stage = Self::new(TransitionMode::Off);
        stage.engine.load(song(1, 8.0, level(0.25)), true, 0.0);
        stage.until("song 1 begins", |stage| stage.count("started") == 1);
        stage.tx = Events(app);
        stage
    }

    /// The loudest of the last so many frames.
    pub fn loudest(&self, frames: usize) -> f32 {
        self.heard[self.heard.len() - frames..].iter().fold(0.0, |loudest, frame| frame[0].abs().max(loudest))
    }

    /// Song 1 has just ended, or gone over into song 2. The engine does not know yet, and from here on it talks to
    /// `app`. The barrier, if any, lets song 2 come.
    pub fn between_two_songs(mode: TransitionMode, second: Second, app: Sender<AudioEv>) -> (Self, Option<Arc<std::sync::Barrier>>) {
        let (mut stage, gate) = match second {
            Second::IsThere => {
                let mut stage = just_before_the_takeover(mode, 1);
                stage.hear(BUFFER);
                (stage, None)
            }
            Second::Loads => {
                let (stage, gate) = ends_before_the_next(mode);
                (stage, Some(gate))
            }
            Second::Fails => {
                let (second, gate) = answers(2, b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".into());
                (ends_before(mode, Some(second)), Some(gate))
            }
            Second::Missing => (ends_before(mode, None), None),
        };
        stage.tx = Events(app);
        (stage, gate)
    }

    /// Song 2 was told as paused, nothing of it is heard, and one press of Play goes on with it.
    #[track_caller]
    fn waits_for_play(&mut self, what: &str) {
        let begin = self.heard.len();
        self.play(frames(1.0));
        let told = self.said.iter().filter(|(_, said)| matches!(said, Said::Started { id: 2, .. })).collect::<Vec<_>>();
        assert!(matches!(told[..], [(_, Said::Started { playing: false, .. })]), "{what}: {:?}", self.said);
        assert_eq!(self.count("paused"), 1, "{what}: {:?}", self.said);
        assert!(self.engine.paused && self.is_level(begin + BUFFER + 480, 0.0), "{what}");
        self.ask(AudioCmd::Toggle);
        let begin = self.heard.len();
        self.play(frames(1.5));
        assert!(self.names().last().unwrap() == "paused false" && self.is_level(begin + frames(1.0), 0.125), "{what}");
    }
}

#[test]
fn a_pause_while_the_next_song_loads_is_a_pause_of_that_song() {
    for mode in MODES {
        for pause in [AudioCmd::Pause, AudioCmd::Toggle] {
            let (mut stage, gate) = ends_before_the_next(mode);
            stage.tick();
            stage.ask(pause);
            (0..5).for_each(|_| stage.tick());
            assert_eq!(stage.names(), ["started 1", "paused true"], "{mode:?}");
            gate.wait();
            stage.until("song 2 is told", |stage| stage.count("started 2") == 1);
            stage.waits_for_play(&format!("{mode:?}"));
        }
        // and play again before it is there
        let (mut stage, gate) = ends_before_the_next(mode);
        stage.tick();
        (0..2).for_each(|_| stage.ask(AudioCmd::Toggle));
        gate.wait();
        stage.until("song 2 is told", |stage| stage.count("started 2") == 1);
        assert!(matches!(stage.said.last(), Some((_, Said::Started { id: 2, playing: true, .. }))), "{mode:?}: {:?}", stage.said);
        let begin = stage.heard.len();
        stage.play(frames(1.0));
        assert!(stage.is_level(begin + 480, 0.125), "{mode:?}");
    }
}

#[test]
fn a_pause_that_comes_with_the_end_of_a_song_holds() {
    for mode in MODES {
        let (mut stage, gate) = ends_before_the_next(mode);
        stage.ask(AudioCmd::Pause);
        gate.wait();
        stage.until("song 2 is told", |stage| stage.count("started 2") == 1);
        stage.waits_for_play(&format!("{mode:?}"));
    }
}

#[test]
fn a_pause_that_comes_with_a_takeover_is_a_pause_of_the_new_song() {
    for mode in MODES {
        // the mixer has taken over, and the engine does not know yet
        let mut stage = just_before_the_takeover(mode, 1);
        stage.hear(BUFFER);
        stage.ask(AudioCmd::Pause);
        stage.tick();
        stage.waits_for_play(&format!("{mode:?}, after it"));

        // the mixer takes over while the sound fades out for the pause
        let mut stage = just_before_the_takeover(mode, 1);
        stage.ask(AudioCmd::Pause);
        stage.hear(BUFFER);
        stage.tick();
        stage.waits_for_play(&format!("{mode:?}, before it"));
    }
}

#[test]
fn a_song_that_is_taken_back_just_after_it_took_over_is_the_current_one() {
    type Do = fn(&mut Stage);
    let commands: [(&str, Do); 2] = [
        ("taken back", |stage| stage.ask(AudioCmd::ClearPreload)),
        ("another one instead", |stage| {
            stage.preload(song(3, 4.0, level(0.5)), Follow::AsSet);
            stage.ask(AudioCmd::ClearPreload);
        }),
    ];
    for mode in MODES {
        for (what, command) in commands {
            let mut stage = just_before_the_takeover(mode, 1);
            // the engine does not know yet
            stage.hear(BUFFER);
            command(&mut stage);
            stage.tick();
            assert_eq!(stage.names(), ["started 1", "started 2"], "{mode:?}, {what}");
            let begin = stage.heard.len();
            stage.play(frames(2.5));
            assert!(stage.is_level(begin + frames(1.0), 0.125), "{mode:?}, {what}");
            stage.play_until_said(&Ended);
            assert_eq!(stage.names(), ["started 1", "started 2", "ended"], "{mode:?}, {what}");
            assert!(stage.engine.let_go.is_empty() && stage.engine.fading.is_empty(), "{mode:?}, {what}: nothing is kept");
        }
    }
}

#[test]
fn a_song_that_would_have_to_be_started_does_not_begin_in_a_fade_out() {
    // the next one is not in the mixer when the song ends
    let first = song(1, 3.0, level(0.25));
    let (second, _gate) = waits(2);
    let mut stage = Stage::new(TransitionMode::Off);
    stage.engine.load(first, true, 0.0);
    stage.until("song 1 begins", |stage| stage.count("started") == 1);
    stage.preload(second, Follow::AsSet);
    while stage.count("ended") == 0 && stage.heard.len() < frames(4.0) {
        if stage.heard.len() > frames(2.0) {
            stage.ask(AudioCmd::FadeOut(Duration::from_secs(15)));
        }
        stage.hear(BUFFER);
        stage.tick();
        std::thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(stage.names(), ["started 1", "ended"]);
    assert!(stage.engine.cur.is_none());

    // it has ended already
    let mut stage = Stage::of(Follow::Gapless);
    let id = stage.engine.cur.as_ref().unwrap().id;
    let (mut next, slot) = stage.engine.deck(song(3, 3.0, level(0.5)), 0.0, Tempo::SAME, None);
    next.held = Some(slot);
    stage.engine.next = Some(next);
    stage.engine.follow(&stage.tx, |_| vec![MixEv::Ended { id }]);
    assert!(stage.engine.cur.as_ref().unwrap().held.is_some());
    stage.ask(AudioCmd::FadeOut(Duration::from_secs(15)));
    (0..5).for_each(|_| stage.tick());
    assert_eq!((stage.names(), stage.engine.active()), (vec!["started 1".to_string(), "ended".into()], false));
}

#[test]
fn a_preview_knows_no_fade_out() {
    // one that is asked for in a preview is not for the song that waits
    let mut stage = a_second_into_a_preview();
    stage.ask(AudioCmd::FadeOut(Duration::from_secs(1)));
    stage.play(frames(2.0));
    assert!(stage.names().is_empty() && (stage.left(stage.heard.len() - 2 * DELAY) - 0.5).abs() < 1e-3);
    stage.ask(AudioCmd::EndFade);
    stage.play(BUFFER);
    assert!(stage.is_preview);
    // and one that is under way ends with it
    let mut stage = falling_asleep(Follow::Gapless);
    stage.play(frames(1.0));
    stage.listen(pair(), mix(Kind::Blend, 9.0));
    let begin = stage.heard.len();
    stage.play(frames(3.0));
    assert!(stage.is_preview && stage.is_level(begin + HUSH + 480, 0.5));
    stage.ask(AudioCmd::EndAudition);
    stage.ask(AudioCmd::Toggle);
    let begin = stage.heard.len();
    stage.play(frames(1.5));
    assert_eq!(stage.names(), ["started 1", "paused true", "over", "paused false"]);
    assert!(stage.is_level(begin + HUSH + 480, 0.25));
}

#[test]
fn random_commands_around_previews_lose_nothing() {
    let songs: Vec<Request> = (1..=4).map(|id| song(id, 5.0, level(0.1 * id as f32))).collect();
    let [old, new] = [8, 9].map(|id| song(id, 6.0, level(0.05 * id as f32)));
    let mut previews = 0;
    for seed in 0..50u64 {
        let mut state = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) + 1;
        let mut any = |below: usize| {
            // xorshift
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state >> 32) as usize % below
        };
        let mut stage = Stage::new(TransitionMode::Mix);
        stage.wire = Some(Wire::new(stage.engine.output.as_mut().unwrap()));
        let (mut expected, mut read) = (None, 0);
        let mut done = Vec::new();
        for _ in 0..40 {
            // what the song that was asked for has done by itself
            let mut follow = |stage: &mut Stage, expected: &mut Option<u64>| {
                stage.read();
                for (_, said) in &stage.said[read..] {
                    match said {
                        Said::Started { id, .. } => *expected = Some(*id),
                        Ended => *expected = None,
                        _ => {}
                    }
                }
                read = stage.said.len();
            };
            follow(&mut stage, &mut expected);
            let plan = Follow::Mix(mix(KINDS[any(5)], 1.5 + any(4) as f64 * 0.5));
            let wanted = [plan, plan, Follow::AsSet, Follow::Gapless][any(4)];
            let song = songs[any(4)].clone();
            let what = any(20);
            done.push(what);
            match what {
                0..=4 => {
                    let Follow::Mix(plan) = plan else { unreachable!() };
                    stage.listen([old.clone(), new.clone()], plan);
                    previews += 1;
                }
                5 => stage.ask(AudioCmd::EndAudition),
                6 => stage.ask(AudioCmd::Pause),
                7 | 8 => stage.ask(AudioCmd::Toggle),
                9 => stage.ask(AudioCmd::Seek(any(45) as f64 / 10.0)),
                10 | 11 => {
                    expected = Some(song.track.id);
                    let Request { source, codec, track, quality, loudness } = song;
                    stage.ask(AudioCmd::Load { source, codec, track, play: any(4) > 0, quality, start_at: any(3) as f64, loudness });
                }
                // alone it would never get a rate, and `is_ready` waits for that
                12 | 13 if stage.engine.cur.is_some() => stage.preload(song, wanted),
                14 => stage.ask(AudioCmd::ClearPreload),
                15 => stage.ask(AudioCmd::Refollow { track_id: song.track.id, follow: wanted }),
                16 => stage.ask(AudioCmd::SetTransition(Transition { mode: [TransitionMode::Mix, TransitionMode::Mix, TransitionMode::Crossfade, TransitionMode::Off][any(4)], seconds: 1.0 })),
                17 => stage.ask(AudioCmd::FadeOut(Duration::from_millis(any(3000) as u64))),
                18 => stage.ask(AudioCmd::EndFade),
                _ if any(3) == 0 => {
                    expected = None;
                    stage.ask(AudioCmd::Halt);
                }
                _ => stage.ask(AudioCmd::SetNormalize(Normalize::Track)),
            }
            // with and without the engine knowing what the mixer does
            match any(4) {
                0 => stage.hear(any(2 * BUFFER)),
                1 => stage.tick(),
                _ => stage.play(any(frames(1.5))),
            }
            stage.hear(1);
        }
        stage.ask(AudioCmd::EndAudition);
        stage.play(BUFFER);
        for (_, said) in &stage.said[read..] {
            match said {
                Said::Started { id, .. } => expected = Some(*id),
                Ended => expected = None,
                _ => {}
            }
        }
        assert!(!stage.is_preview);
        assert_eq!(stage.engine.cur.as_ref().map(|cur| cur.req.track.id), expected, "seed {seed}: {done:?}, {:?}", stage.said);
        stage.ask(AudioCmd::Halt);
        (0..3).for_each(|_| stage.hear(BUFFER));
        let Wire { mut given, mut back, .. } = stage.wire.take().unwrap();
        given.sort_unstable();
        back.sort_unstable();
        assert_eq!(given, back, "seed {seed}: {done:?}");
        assert!(given.windows(2).all(|ids| ids[0] < ids[1]));
    }
    assert!(previews > 300, "{previews}");
}

/// The samples as they were before there was a mix, worked out here from what the decoders give.
#[test]
fn gapless_and_the_crossfade_are_played_bit_for_bit() {
    let tone = || test_flac(35, |i| ((f64::from(i) * 0.05).sin() * 25_000.0) as i16);
    let noise = || test_flac(30, |i| (i.wrapping_mul(7919) % 40_001) as i16);
    let aac = || test_padded(false, 2112, 434, false);
    let high = || test_wav(96_000, 2.5);
    for (name, songs) in [("FLAC", [("FLAC", tone()), ("FLAC", noise())]), ("AAC", [("MP4A.40.2", aac()), ("MP4A.40.2", aac())]), ("two rates", [("FLAC", high()), ("FLAC", tone())])] {
        for (mode, follow) in [(TransitionMode::Off, Follow::AsSet), (TransitionMode::Crossfade, Follow::AsSet), (TransitionMode::Mix, Follow::AsSet), (TransitionMode::Mix, Follow::Gapless), (TransitionMode::Off, Follow::Mix(mix(Kind::Blend, 1.5))), (TransitionMode::Crossfade, Follow::Mix(mix(Kind::Blend, 1.5)))] {
            let decoded = songs.clone().map(|(codec, file)| {
                let url = test_server(Arc::new(file), true).0;
                decode_some(Source::File(url), Some(codec.into()), 0.0, RATE, 1_000_000).unwrap()
            });
            let mut requests = (1..).zip(songs.clone()).map(|(id, (codec, file))| Request { codec: Some(codec.into()), ..served(id, file, 5.0) });
            let mut stage = Stage::new(mode);
            stage.engine.load(requests.next().unwrap(), true, 0.0);
            stage.preload(requests.next().unwrap(), follow);
            stage.play_until_said(&Ended);
            assert_eq!(stage.names(), ["started 1", "started 2", "ended"], "{name}, {mode:?}");

            let [first, second] = decoded.map(|(ready, samples)| (ready.duration, samples));
            let fades = mode == TransitionMode::Crossfade || (mode == TransitionMode::Mix && follow == Follow::AsSet);
            let length = if fades { (first.0 / 3.0).min(1.0) as f32 } else { 0.0 };
            let begin = if fades { ((first.0 - f64::from(length)) * f64::from(RATE)) as usize } else { first.1.len() / 2 };
            let fade = (f64::from(length) * f64::from(RATE)) as usize;
            let mut chain = EqChain::new(EqShared::new(EqSettings::default()), RATE);
            // the ramp of the beginning
            let mut gain = 0.0f32;
            for (i, heard) in stage.heard.iter().enumerate() {
                let mut frame = [0, 1].map(|side| {
                    let mut mix = 0.0f32;
                    let (out, inn) = if i < begin { (1.0, 0.0) } else if fade == 0 { (0.0, 1.0) } else { transition::equal_power((i - begin).min(fade) as f32 / fade as f32) };
                    if let Some(sample) = i.checked_sub(begin).and_then(|i| second.1.get(i * 2 + side)) {
                        mix += sample * inn;
                    }
                    if let Some(sample) = first.1.get(i * 2 + side).filter(|_| i < begin + fade) {
                        mix += sample * out;
                    }
                    mix
                });
                gain = (gain + 1.0 / 480.0).min(1.0);
                frame = frame.map(|sample| sample * gain);
                chain.process(&mut frame, i as u64);
                assert_eq!(heard.map(f32::to_bits), frame.map(f32::to_bits), "{name}, {mode:?}, {follow:?}: frame {i}");
            }
        }
    }
}
