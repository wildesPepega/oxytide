//! MPRIS: the player interface that Linux desktops read ("now playing" widgets, media keys).
//!
//! The position runs on by itself between updates, and jumps are announced with `Seeked`.
//! Widgets that ask for the position (Noctalia, KDE, playerctl) depend on both.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};
use zbus::object_server::SignalEmitter;
use zbus::zvariant::{ObjectPath, OwnedValue, Value};

use crate::config::RepeatMode;
use crate::system::{Controls, NowPlaying, SysEvent};

const PATH: &str = "/org/mpris/MediaPlayer2";
const BUS_NAME: &str = "org.mpris.MediaPlayer2.oxytide";
/// A new position this far from the expected one is a jump.
const JUMP: f64 = 0.5;

type Send = Arc<dyn Fn(SysEvent) + std::marker::Send + Sync>;

struct State {
    now: Option<NowPlaying>,
    /// Counts the tracks, so that each gets its own id.
    serial: u64,
    playing: bool,
    position: f64,
    at: Instant,
    controls: Controls,
}

#[derive(Debug, Default, PartialEq)]
struct Changed {
    volume: bool,
    shuffle: bool,
    repeat: bool,
}

impl State {
    fn new() -> Self {
        let controls = Controls { volume: 1.0, shuffle: false, repeat: RepeatMode::Off };
        Self { now: None, serial: 0, playing: false, position: 0.0, at: Instant::now(), controls }
    }

    fn position_at(&self, now: Instant) -> f64 {
        let Some(track) = &self.now else { return 0.0 };
        let mut position = self.position;
        if self.playing {
            position += now.saturating_duration_since(self.at).as_secs_f64();
        }
        if track.duration > 0.0 {
            position = position.min(track.duration);
        }
        position.max(0.0)
    }

    fn set_track(&mut self, now: Option<NowPlaying>) {
        self.serial += 1;
        self.now = now;
        self.position = 0.0;
        self.at = Instant::now();
    }

    /// Returns whether this is a jump.
    fn set_playback(&mut self, playing: bool, position: f64, now: Instant) -> bool {
        let jump = self.now.is_some() && (position - self.position_at(now)).abs() > JUMP;
        self.playing = playing;
        self.position = position.max(0.0);
        self.at = now;
        jump
    }

    fn set_controls(&mut self, controls: Controls) -> Changed {
        let old = std::mem::replace(&mut self.controls, controls);
        Changed { volume: old.volume != controls.volume, shuffle: old.shuffle != controls.shuffle, repeat: old.repeat != controls.repeat }
    }

    fn status(&self) -> &'static str {
        match (&self.now, self.playing) {
            (None, _) => "Stopped",
            (_, true) => "Playing",
            (_, false) => "Paused",
        }
    }

    fn track_id(&self) -> String {
        if self.now.is_some() {
            format!("/dev/oxytide/track/{}", self.serial)
        } else {
            "/org/mpris/MediaPlayer2/TrackList/NoTrack".into()
        }
    }

    fn metadata(&self) -> HashMap<String, OwnedValue> {
        let mut values: Vec<(&str, Value<'static>)> = Vec::new();
        if let Ok(id) = ObjectPath::try_from(self.track_id()) {
            values.push(("mpris:trackid", Value::from(id)));
        }
        if let Some(now) = &self.now {
            if now.duration > 0.0 {
                values.push(("mpris:length", Value::from(micros(now.duration))));
            }
            for (key, text) in [("mpris:artUrl", &now.cover_url), ("xesam:title", &now.title), ("xesam:album", &now.album), ("xesam:url", &now.url)] {
                if !text.is_empty() {
                    values.push((key, Value::from(text.clone())));
                }
            }
            if !now.artist.is_empty() {
                values.push(("xesam:artist", Value::from(vec![now.artist.clone()])));
            }
        }
        values
            .into_iter()
            .filter_map(|(key, value)| Some((key.to_string(), OwnedValue::try_from(value).ok()?)))
            .collect()
    }
}

fn micros(secs: f64) -> i64 {
    (secs * 1e6) as i64
}

fn lock(state: &Mutex<State>) -> MutexGuard<'_, State> {
    state.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

struct Root {
    send: Send,
}

#[zbus::interface(name = "org.mpris.MediaPlayer2")]
#[allow(clippy::unused_self, clippy::needless_pass_by_value, reason = "D-Bus methods are called on the object and get owned arguments")]
impl Root {
    fn raise(&self) {
        (self.send)(SysEvent::Show);
    }
    fn quit(&self) {
        (self.send)(SysEvent::Quit);
    }
    #[zbus(property)]
    fn can_quit(&self) -> bool {
        true
    }
    #[zbus(property)]
    fn can_raise(&self) -> bool {
        true
    }
    #[zbus(property)]
    fn has_track_list(&self) -> bool {
        false
    }
    #[zbus(property)]
    fn identity(&self) -> String {
        "Oxytide".into()
    }
    #[zbus(property)]
    fn desktop_entry(&self) -> String {
        "oxytide".into()
    }
    #[zbus(property)]
    fn supported_uri_schemes(&self) -> Vec<String> {
        Vec::new()
    }
    #[zbus(property)]
    fn supported_mime_types(&self) -> Vec<String> {
        Vec::new()
    }
}

struct Player {
    send: Send,
    state: Arc<Mutex<State>>,
}

#[zbus::interface(name = "org.mpris.MediaPlayer2.Player")]
#[allow(clippy::unused_self, clippy::needless_pass_by_value, reason = "D-Bus methods are called on the object and get owned arguments")]
impl Player {
    fn next(&self) {
        (self.send)(SysEvent::Next);
    }
    fn previous(&self) {
        (self.send)(SysEvent::Previous);
    }
    fn pause(&self) {
        (self.send)(SysEvent::Pause);
    }
    fn play_pause(&self) {
        (self.send)(SysEvent::Toggle);
    }
    fn stop(&self) {
        (self.send)(SysEvent::Stop);
    }
    fn play(&self) {
        (self.send)(SysEvent::Play);
    }
    fn seek(&self, offset: i64) {
        (self.send)(SysEvent::SeekBy(offset as f64 / 1e6));
    }
    fn set_position(&self, track_id: ObjectPath<'_>, position: i64) {
        {
            let state = lock(&self.state);
            let length = state.now.as_ref().map_or(0.0, |n| n.duration);
            // meant for another track, or outside of this one
            if track_id.as_str() != state.track_id() || position < 0 || (length > 0.0 && position > micros(length)) {
                return;
            }
        }
        (self.send)(SysEvent::SeekTo(position as f64 / 1e6));
    }
    fn open_uri(&self, uri: String) {
        // links are opened through the desktop entry, not over MPRIS
        let _ = uri;
    }

    #[zbus(signal)]
    async fn seeked(emitter: &SignalEmitter<'_>, position: i64) -> zbus::Result<()>;

    #[zbus(property)]
    fn playback_status(&self) -> String {
        lock(&self.state).status().into()
    }
    #[zbus(property)]
    fn metadata(&self) -> HashMap<String, OwnedValue> {
        lock(&self.state).metadata()
    }
    #[zbus(property(emits_changed_signal = "false"))]
    fn position(&self) -> i64 {
        micros(lock(&self.state).position_at(Instant::now()))
    }
    #[zbus(property)]
    fn rate(&self) -> f64 {
        1.0
    }
    #[zbus(property)]
    fn minimum_rate(&self) -> f64 {
        1.0
    }
    #[zbus(property)]
    fn maximum_rate(&self) -> f64 {
        1.0
    }
    #[zbus(property)]
    fn volume(&self) -> f64 {
        lock(&self.state).controls.volume.into()
    }
    // zbus announces a property as soon as it is set, so the setters do not wait for the app.
    #[zbus(property)]
    fn set_volume(&mut self, volume: f64) {
        if volume.is_nan() {
            return;
        }
        let volume = volume.clamp(0.0, 1.0) as f32;
        lock(&self.state).controls.volume = volume;
        (self.send)(SysEvent::SetVolume(volume));
    }
    #[zbus(property)]
    fn shuffle(&self) -> bool {
        lock(&self.state).controls.shuffle
    }
    #[zbus(property)]
    fn set_shuffle(&mut self, on: bool) {
        lock(&self.state).controls.shuffle = on;
        (self.send)(SysEvent::SetShuffle(on));
    }
    #[zbus(property)]
    fn loop_status(&self) -> String {
        match lock(&self.state).controls.repeat {
            RepeatMode::Off => "None",
            RepeatMode::One => "Track",
            RepeatMode::All => "Playlist",
        }
        .into()
    }
    #[zbus(property)]
    fn set_loop_status(&mut self, status: String) -> zbus::fdo::Result<()> {
        let repeat = match status.as_str() {
            "None" => RepeatMode::Off,
            "Track" => RepeatMode::One,
            "Playlist" => RepeatMode::All,
            _ => return Err(zbus::fdo::Error::InvalidArgs(format!("no loop status: {status}"))),
        };
        lock(&self.state).controls.repeat = repeat;
        (self.send)(SysEvent::SetRepeat(repeat));
        Ok(())
    }
    #[zbus(property)]
    fn can_go_next(&self) -> bool {
        true
    }
    #[zbus(property)]
    fn can_go_previous(&self) -> bool {
        true
    }
    #[zbus(property)]
    fn can_play(&self) -> bool {
        true
    }
    #[zbus(property)]
    fn can_pause(&self) -> bool {
        true
    }
    #[zbus(property)]
    fn can_seek(&self) -> bool {
        true
    }
    #[zbus(property(emits_changed_signal = "false"))]
    fn can_control(&self) -> bool {
        true
    }
}

enum Update {
    Track(Option<NowPlaying>),
    Playback(bool, f64),
    /// Small corrections add up for a widget that counts on by itself.
    Announce,
    Controls(Controls),
}

/// The running MPRIS service; dropping it takes the player off the bus.
pub struct Mpris {
    updates: Option<UnboundedSender<Update>>,
    thread: Option<JoinHandle<()>>,
}

impl Mpris {
    pub fn start(send: impl Fn(SysEvent) + std::marker::Send + Sync + 'static) -> Option<Self> {
        let (tx, rx) = unbounded_channel();
        let send: Send = Arc::new(send);
        let thread = std::thread::Builder::new()
            .name("oxytide-mpris".into())
            .spawn(move || {
                let Ok(runtime) = tokio::runtime::Builder::new_current_thread().enable_all().build() else { return };
                if let Err(e) = runtime.block_on(serve(send, rx)) {
                    log::warn!("media controls unavailable: {e}");
                }
            })
            .ok()?;
        Some(Self { updates: Some(tx), thread: Some(thread) })
    }

    pub fn set_track(&self, now: Option<NowPlaying>) {
        self.update(Update::Track(now));
    }

    pub fn set_playback(&self, playing: bool, position: f64) {
        self.update(Update::Playback(playing, position));
    }

    pub fn announce_position(&self) {
        self.update(Update::Announce);
    }

    pub fn set_controls(&self, controls: Controls) {
        self.update(Update::Controls(controls));
    }

    fn update(&self, update: Update) {
        if let Some(tx) = &self.updates {
            let _ = tx.send(update);
        }
    }
}

impl Drop for Mpris {
    fn drop(&mut self) {
        self.updates = None;
        // the name has to be free again before the controls can be switched back on
        let until = Instant::now() + Duration::from_millis(300);
        while self.thread.as_ref().is_some_and(|t| !t.is_finished()) && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

async fn serve(send: Send, mut updates: UnboundedReceiver<Update>) -> zbus::Result<()> {
    let state = Arc::new(Mutex::new(State::new()));
    let connection = zbus::connection::Builder::session()?
        .serve_at(PATH, Root { send: send.clone() })?
        .serve_at(PATH, Player { send, state: state.clone() })?
        .name(BUS_NAME)?
        .build()
        .await?;
    let player = connection.object_server().interface::<_, Player>(PATH).await?;
    let emitter = player.signal_emitter();
    while let Some(update) = updates.recv().await {
        match update {
            Update::Track(now) => {
                lock(&state).set_track(now);
                player.get().await.metadata_changed(emitter).await?;
            }
            Update::Playback(playing, position) => {
                let (jump, at) = {
                    let mut state = lock(&state);
                    let now = Instant::now();
                    (state.set_playback(playing, position, now), state.position_at(now))
                };
                player.get().await.playback_status_changed(emitter).await?;
                if jump {
                    Player::seeked(emitter, micros(at)).await?;
                }
            }
            Update::Announce => {
                let at = lock(&state).position_at(Instant::now());
                Player::seeked(emitter, micros(at)).await?;
            }
            Update::Controls(controls) => {
                let changed = lock(&state).set_controls(controls);
                let player = player.get().await;
                if changed.volume {
                    player.volume_changed(emitter).await?;
                }
                if changed.shuffle {
                    player.shuffle_changed(emitter).await?;
                }
                if changed.repeat {
                    player.loop_status_changed(emitter).await?;
                }
            }
        }
    }
    connection.graceful_shutdown().await;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state() -> State {
        let mut s = State::new();
        s.set_track(Some(NowPlaying { title: "T".into(), duration: 100.0, ..Default::default() }));
        s
    }

    #[test]
    fn the_position_runs_only_while_playing_and_stops_at_the_end() {
        let mut s = state();
        let t = Instant::now();
        s.set_playback(true, 10.0, t);
        assert_eq!(s.position_at(t + Duration::from_secs(5)), 15.0);
        assert_eq!(s.position_at(t + Duration::from_secs(500)), 100.0);
        s.set_playback(false, 15.0, t + Duration::from_secs(5));
        assert_eq!(s.position_at(t + Duration::from_secs(50)), 15.0);
    }

    #[test]
    fn only_a_jump_counts_as_one() {
        let mut s = state();
        let t = Instant::now();
        s.set_playback(true, 0.0, t);
        assert!(!s.set_playback(true, 5.1, t + Duration::from_secs(5)));
        assert!(s.set_playback(true, 40.0, t + Duration::from_secs(6)));
        assert!(s.set_playback(true, 0.0, t + Duration::from_secs(7)));
    }

    #[test]
    fn every_track_has_its_own_id() {
        let mut s = state();
        let first = s.track_id();
        s.set_track(Some(NowPlaying::default()));
        assert_ne!(first, s.track_id());
        assert!(s.metadata().contains_key("mpris:trackid"));
        s.set_track(None);
        assert_eq!(s.status(), "Stopped");
        assert!(s.track_id().ends_with("NoTrack"));
    }

    fn player() -> (Player, Arc<Mutex<Vec<SysEvent>>>) {
        let sent = Arc::new(Mutex::new(Vec::new()));
        let log = sent.clone();
        let send: Send = Arc::new(move |event| log.lock().unwrap().push(event));
        (Player { send, state: Arc::new(Mutex::new(state())) }, sent)
    }

    #[test]
    fn volume_shuffle_and_repeat_can_be_set() {
        let (mut player, sent) = player();
        player.set_volume(0.25);
        player.set_shuffle(true);
        player.set_loop_status("Track".into()).unwrap();
        assert_eq!((player.volume(), player.shuffle(), player.loop_status()), (0.25, true, "Track".into()));
        assert_eq!(*sent.lock().unwrap(), [SysEvent::SetVolume(0.25), SysEvent::SetShuffle(true), SysEvent::SetRepeat(RepeatMode::One)]);
    }

    #[test]
    fn a_volume_out_of_range_is_brought_into_it() {
        let (mut player, sent) = player();
        for (asked, set) in [(-1.0, 0.0), (7.0, 1.0), (f64::INFINITY, 1.0)] {
            player.set_volume(asked);
            assert_eq!(player.volume(), set, "{asked}");
        }
        sent.lock().unwrap().clear();
        player.set_volume(f64::NAN);
        assert_eq!((player.volume(), sent.lock().unwrap().len()), (1.0, 0));
    }

    #[test]
    fn every_repeat_mode_has_its_mpris_name() {
        let (mut player, sent) = player();
        for (name, mode) in [("None", RepeatMode::Off), ("Track", RepeatMode::One), ("Playlist", RepeatMode::All)] {
            player.set_loop_status(name.into()).unwrap();
            assert_eq!(player.loop_status(), name);
            assert_eq!(sent.lock().unwrap().pop(), Some(SysEvent::SetRepeat(mode)));
        }
        assert!(player.set_loop_status("Sometimes".into()).is_err());
        assert_eq!((player.loop_status(), sent.lock().unwrap().len()), ("Playlist".into(), 0));
    }

    #[test]
    fn only_what_differs_is_announced() {
        let mut s = state();
        let controls = Controls { volume: 0.5, shuffle: true, repeat: RepeatMode::Off };
        assert_eq!(s.set_controls(controls), Changed { volume: true, shuffle: true, repeat: false });
        assert_eq!(s.set_controls(controls), Changed::default());
        assert_eq!(s.set_controls(Controls { repeat: RepeatMode::All, ..controls }), Changed { repeat: true, ..Changed::default() });
    }

    #[test]
    fn the_metadata_links_to_the_song() {
        let mut s = state();
        assert!(!s.metadata().contains_key("xesam:url"));
        s.set_track(Some(NowPlaying { url: "https://tidal.com/browse/track/7".into(), ..Default::default() }));
        assert_eq!(<&str>::try_from(&s.metadata()["xesam:url"]).unwrap(), "https://tidal.com/browse/track/7");
    }

    /// `dbus-run-session -- cargo test mpris::tests::live -- --ignored`, then look at it with `busctl`.
    #[test]
    #[ignore = "needs a D-Bus session"]
    fn live() {
        let m = Mpris::start(|e| eprintln!("{e:?}")).unwrap();
        m.set_track(Some(NowPlaying { title: "T".into(), artist: "A".into(), duration: 100.0, ..Default::default() }));
        m.set_playback(true, 10.0);
        std::thread::sleep(Duration::from_secs(4));
        m.set_playback(true, 50.0);
        std::thread::sleep(Duration::from_secs(4));
    }
}
