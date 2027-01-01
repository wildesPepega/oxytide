//! Asks LRCLIB about the current song and picks the lyrics that are shown.

use super::Drawer;
use crate::app::sight::Sight;
use crate::app::App;
use crate::lrclib::Ask;
use crate::model::{Lyrics, Track};
use crate::net::Cmd;
use crate::overlay::SongLyrics;
use crate::theme::parts::Element;
use crate::theme::read::has;
use crate::words::{Shown, Tidal};

/// What needs the lyrics of a song.
#[derive(Clone, Copy, PartialEq)]
pub enum Reader {
    Main,
    Detail,
    Drawer,
}

/// LRCLIB knows no song outside of this many seconds.
const LENGTHS: std::ops::RangeInclusive<u32> = 1..=3600;

/// `None` if the song has too little to be found by.
fn ask_for(track: &Track) -> Option<Ask> {
    let artist = track.artist.as_ref().or_else(|| track.artists.as_ref()?.first())?;
    let ask = Ask {
        title: track.title.clone(),
        artist: artist.name.clone(),
        album: track.album.as_ref().map(|album| album.title.clone()).filter(|title| !title.trim().is_empty()),
        seconds: track.duration,
    };
    (!ask.title.trim().is_empty() && !ask.artist.trim().is_empty() && LENGTHS.contains(&ask.seconds)).then_some(ask)
}

/// What can be switched for this song: LRCLIB's lyrics on (`true`) or off, or nothing. `shown` is the song that
/// shows them.
pub fn word_lyrics_switch(song: u64, off: &[u64], shown: Option<u64>) -> Option<bool> {
    if off.contains(&song) { Some(true) } else { (shown == Some(song)).then_some(false) }
}

impl App {
    /// Once in each tick, after the answers of the network.
    pub(in crate::app) fn choose_lyrics(&mut self) {
        let is_asked_for = self.is_asked_for_lyrics();
        if is_asked_for {
            self.load_track_info();
        }
        let needed = self.lyrics_needed.take();
        let current = self.current.as_ref().map(|song| song.id);
        if self.cfg.word_lyrics {
            self.words.follow(current);
        }
        // also with the setting off, which can be switched on in a pause
        let plays = self.playing && !self.finished && self.loading.is_none() && !self.jam_has_failed();
        if let Some(song) = current.filter(|_| plays) {
            self.words.note_playing(song);
        }
        if let Some(asked) = self.words.waits_for() {
            // `needed` is still the song before when the song has just changed
            let is_read = is_asked_for || needed.is_some_and(|(_, reader)| self.is_open(reader));
            let may_go_on = is_read && self.may_name_to_lrclib(asked);
            if !may_go_on && self.net.send(Cmd::WithdrawWordLyrics) {
                self.words.note_withdrawn();
            }
        }
        let Some(song) = current else { return };
        if is_asked_for || needed.is_some_and(|(of, reader)| of == song && self.is_open(reader)) {
            self.ask_lrclib(song);
        }
        let new = (self.info_for == Some(song)).then(|| self.wanted_lyrics(song)).filter(|wanted| *wanted != self.shown);
        let clock = self.egui_ctx.as_ref().map(|ctx| ctx.input(|input| input.time));
        let may_exchange = clock.is_none_or(|clock| self.stage.fade.step(new.is_some(), clock));
        if let Some(wanted) = new.filter(|_| may_exchange) {
            self.show_lyrics(wanted);
        }
    }

    /// Once in each tick, after they were chosen.
    pub(in crate::app) fn tell_lyrics(&self) {
        let Some(song) = self.current.as_ref().filter(|_| self.is_asked_for_lyrics()) else { return };
        self.overlay.set_lyrics(&SongLyrics {
            song: song.id,
            lyrics: self.lyrics.as_ref().filter(|_| self.info_for == Some(song.id)),
            is_of_lrclib: self.song_of_lrclib().is_some(),
            rev: self.lyrics_rev,
            duration: song.duration.into(),
            offset_ms: self.cfg.lyric_offset_ms,
        });
    }

    /// By another program, which needs no window of ours.
    pub(super) fn is_asked_for_lyrics(&self) -> bool {
        self.overlay.wants_lyrics() && self.user.is_some()
    }

    /// It was drawn in the last frame, but a click in that frame may have closed it, and a drawer is still drawn
    /// while it slides out. The Text drawer can also lie over the `reader`.
    fn is_open(&self, reader: Reader) -> bool {
        let is_shown = match reader {
            Reader::Main => true,
            Reader::Detail => self.shows_detail() || self.has_lyrics_below(),
            Reader::Drawer => false,
        };
        is_shown || self.drawer == Some(Drawer::Text)
    }

    /// Whether the main view shows them too when the detail view closes.
    fn has_lyrics_below(&self) -> bool {
        let width = self.egui_ctx.as_ref().map_or(0.0, |ctx| ctx.screen_rect().width());
        has(self.design.main.drawing(width), &|piece| piece.element == Element::Lyrics)
    }

    /// Whether lyrics could be seen in the last frame.
    pub(super) fn reads_lyrics(&self) -> bool {
        self.lyrics_needed.is_some_and(|(_, reader)| self.is_open(reader))
    }

    pub(super) fn uses_lrclib(&self, song: u64) -> bool {
        let is_used = self.cfg.uses_word_lyrics(song) && self.user.is_some();
        #[cfg(debug_assertions)]
        let is_used = is_used && !crate::demo::is_silent();
        is_used
    }

    pub(super) fn is_seen(&self) -> bool {
        !self.window_hidden && self.sight != Sight::Hidden
    }

    fn may_name_to_lrclib(&self, song: u64) -> bool {
        self.uses_lrclib(song) && !self.offline && (self.is_seen() || self.is_asked_for_lyrics())
    }

    fn tidal(&self) -> Tidal {
        match &self.tidal_lyrics {
            Some(_) if self.has_tidal_failed => Tidal::Failed,
            answer => Tidal::of(answer.as_ref()),
        }
    }

    fn ask_lrclib(&mut self, song: u64) {
        let tidal = if self.info_for == Some(song) { self.tidal() } else { Tidal::NotYet };
        if !(self.may_name_to_lrclib(song) && self.words.may_ask(song, tidal)) {
            return;
        }
        let Some(ask) = self.current.as_ref().and_then(ask_for) else { return };
        if self.net.send(Cmd::WordLyrics { track_id: song, ask }) {
            self.words.note_asked(song);
        }
    }

    /// For the song that `tidal_lyrics` belong to.
    fn wanted_lyrics(&self, song: u64) -> Option<(u64, Shown)> {
        let tidal = self.tidal();
        match if self.uses_lrclib(song) { self.words.choose(song, tidal) } else { Shown::Tidal } {
            Shown::Wait => self.shown,
            Shown::Tidal if tidal == Tidal::NotYet => None,
            shown => Some((song, shown)),
        }
    }

    /// The current song, if it shows LRCLIB's lyrics.
    pub(in crate::app) fn song_of_lrclib(&self) -> Option<u64> {
        let (song, _) = self.shown.filter(|(_, shown)| matches!(shown, Shown::Lrclib | Shown::Words))?;
        self.current.as_ref().map(|current| current.id).filter(|current| *current == song)
    }

    /// The setting, for all songs.
    pub(in crate::app) fn switch_lrclib(&mut self, is_on: bool) {
        self.cfg.word_lyrics = is_on;
        if !is_on {
            self.words.clear();
            self.waveforms.forget_loaded_again();
        }
        self.touch();
    }

    pub(in crate::app) fn set_word_lyrics(&mut self, song: u64, is_on: bool) {
        self.cfg.set_word_lyrics(song, is_on);
        self.touch();
    }

    /// What the song's menu offers, for the current song.
    pub(in crate::app) fn toggle_word_lyrics(&mut self) {
        let Some(song) = self.current.as_ref().map(|song| song.id) else { return };
        let Some(is_on) = word_lyrics_switch(song, self.cfg.songs_without_lrclib(), self.song_of_lrclib()) else { return };
        self.set_word_lyrics(song, is_on);
        self.toast(format!("LRCLIB lyrics {} for this song", if is_on { "on" } else { "off" }));
    }

    /// `None`: the request failed. The song then shows as one without lyrics, but is not taken for one.
    pub(in crate::app) fn tidal_lyrics_arrived(&mut self, answer: Option<Lyrics>) {
        // a failure takes the place of nothing that TIDAL has said
        if answer.is_none() && self.tidal_lyrics.is_some() {
            return;
        }
        self.has_tidal_failed = answer.is_none();
        let lyrics = answer.unwrap_or_default();
        // the same once more would fade out and in for nothing
        if self.tidal_lyrics.as_ref() == Some(&lyrics) {
            return;
        }
        self.tidal_lyrics = Some(lyrics);
        // a second answer takes the place of the first one
        self.shown.take_if(|(_, shown)| *shown == Shown::Tidal);
    }

    /// The only place where `lyrics` changes.
    pub(super) fn show_lyrics(&mut self, shown: Option<(u64, Shown)>) {
        self.lyrics = match shown {
            None => None,
            Some((_, Shown::Wait | Shown::Tidal)) => self.tidal_lyrics.clone(),
            Some((song, of_lrclib)) => self.words.lyrics(song, of_lrclib),
        };
        self.lyrics_rev += 1;
        self.shown = shown;
    }
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::net::TcpStream;
    use std::sync::mpsc::Sender;
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use eframe::egui::{pos2, vec2, Event, Key, Modifiers, MouseWheelUnit, Shape};

    use super::super::detail::tests::{detailed, play};
    use super::super::tests::{flood, glass, WINDOW};
    use super::super::timeline::tests::VIEW;
    use super::super::waveforms::tests::{answer, know, listening, short, until_idle, wav};
    use super::*;
    use crate::app::test_app::{Drawn, TestApp};
    use crate::app::SettingsTab;
    use crate::audio::{test_server, Audio, AudioEv};
    use crate::config::RepeatMode;
    use crate::lrclib::{Answer, Ask, Record, Words};
    use crate::model::Track;
    use crate::net::{Cmd, Ev};
    use crate::timeline::{Level, Wish};
    use crate::words::tests::{curve, with_lines, with_words};

    fn pass(test: &mut TestApp, seconds: f64) -> Drawn {
        test.app.waveforms.clock += Duration::from_secs_f64(seconds);
        test.app.words.clock += Duration::from_secs_f64(seconds);
        test.frame(vec![])
    }

    /// What LRCLIB was asked since the last call, a withdrawal as `None`.
    fn told(test: &mut TestApp) -> Vec<Option<u64>> {
        let commands = std::iter::from_fn(|| test.commands.try_recv().ok());
        let of_lrclib = commands.filter_map(|cmd| match cmd {
            Cmd::WordLyrics { track_id, .. } => Some(Some(track_id)),
            Cmd::WithdrawWordLyrics => Some(None),
            _ => None,
        });
        of_lrclib.collect()
    }

    fn of_tidal() -> Lyrics {
        Lyrics { plain: "Of TIDAL".into(), synced: vec![(0.0, "Of TIDAL".into())], word_times: Vec::new() }
    }

    fn tidal_answers(test: &mut TestApp, track_id: u64, lyrics: Lyrics) {
        test.events.send(Ev::Lyrics { track_id, lyrics: Some(lyrics) }).unwrap();
        test.frame(vec![]);
    }

    fn tidal_fails(test: &mut TestApp, track_id: u64) {
        test.events.send(Ev::Lyrics { track_id, lyrics: None }).unwrap();
        test.frame(vec![]);
    }

    fn lrclib_answers(test: &mut TestApp, track_id: u64, answer: Answer) {
        test.events.send(Ev::WordLyrics { track_id, answer }).unwrap();
        test.frame(vec![]);
        fade_through(test);
    }

    /// Lyrics that are on the timeline go out before they are exchanged.
    fn fade_through(test: &mut TestApp) {
        for _ in 0..20 {
            if !test.app.stage.fade.is_under_way() {
                return;
            }
            test.frame(vec![]);
        }
        panic!("the fade does not end");
    }

    /// The first line that is shown.
    fn line(test: &TestApp) -> &str {
        test.app.lyrics.as_ref().map_or("none", |lyrics| lyrics.synced.first().map_or("no line", |(_, line)| line))
    }

    fn has_word_times(test: &TestApp) -> bool {
        test.app.lyrics.as_ref().is_some_and(|lyrics| !lyrics.word_times.is_empty())
    }

    /// Its waveform and its curve are there.
    fn hear(test: &mut TestApp, song: u64) {
        know(test, song);
        test.app.words.put_curve(song, curve());
    }

    /// The second of four songs has begun, in a view with a timeline. TIDAL has lines for it, and nothing
    /// is loaded or asked yet.
    fn begun() -> (TestApp, Sender<AudioEv>) {
        let (mut test, said) = listening();
        test.app.cfg.word_lyrics = true;
        test.app.cfg.repeat = RepeatMode::One;
        tidal_answers(&mut test, 2, of_tidal());
        assert!(told(&mut test).is_empty());
        (test, said)
    }

    /// As above, and the song was there for 5 seconds. Its curve is there from the next frame on.
    fn ready() -> TestApp {
        let (mut test, _) = begun();
        know(&mut test, 2);
        pass(&mut test, 5.0);
        test.app.words.put_curve(2, curve());
        test
    }

    /// As above, and LRCLIB was asked just now.
    fn asked() -> TestApp {
        let mut test = ready();
        test.frame(vec![]);
        assert_eq!(told(&mut test), [Some(2)]);
        test
    }

    #[test]
    fn with_the_setting_off_nobody_asks_or_listens() {
        let (mut test, _) = listening();
        assert!(!test.app.cfg.word_lyrics);
        test.app.cfg.repeat = RepeatMode::One;
        tidal_answers(&mut test, 2, Lyrics::default());
        pass(&mut test, 2.0);
        answer(&mut test, 2, &test_server(Arc::new(wav()), true).0);
        until_idle(&mut test);
        assert!(test.app.envelopes.has_whole(2) && !test.app.words.has_curve(2));
        for _ in 0..200 {
            pass(&mut test, 1.0);
        }
        assert!(told(&mut test).is_empty());
        lrclib_answers(&mut test, 2, with_lines());
        assert_eq!(line(&test), "no line");
        test.app.cfg.word_lyrics = true;
        test.frame(vec![]);
        assert_eq!(line(&test), "no line", "the answer was not kept");
    }

    #[test]
    fn lrclib_is_asked_once_the_waveform_is_there() {
        let (mut test, _) = begun();
        pass(&mut test, 2.0);
        assert!(told(&mut test).is_empty());
        answer(&mut test, 2, &test_server(Arc::new(wav()), true).0);
        until_idle(&mut test);
        test.frame(vec![]);
        let asks: Vec<(u64, Ask)> = std::iter::from_fn(|| test.commands.try_recv().ok())
            .filter_map(|cmd| if let Cmd::WordLyrics { track_id, ask } = cmd { Some((track_id, ask)) } else { None })
            .collect();
        let ask = Ask { title: "Song 2".into(), artist: "Artist 2".into(), album: Some("Album 2".into()), seconds: 3 };
        assert_eq!(asks, [(2, ask)]);
        for _ in 0..50 {
            pass(&mut test, 1.0);
        }
        assert!(told(&mut test).is_empty());
    }

    #[test]
    fn the_first_artist_stands_in_for_a_missing_main_artist() {
        let mut test = ready();
        let artists = [7, 8].map(|id| crate::model::Artist { id, name: format!("Artist {id}"), picture: None });
        test.app.current = Some(Track { artist: None, artists: Some(artists.into()), album: None, ..short(2) });
        test.frame(vec![]);
        let ask = std::iter::from_fn(|| test.commands.try_recv().ok()).find_map(|cmd| if let Cmd::WordLyrics { ask, .. } = cmd { Some(ask) } else { None });
        assert_eq!(ask, Some(Ask { title: "Song 2".into(), artist: "Artist 7".into(), album: None, seconds: 3 }));
    }

    #[test]
    fn words_that_fit_take_the_place_of_tidals_lines_once() {
        let mut test = asked();
        assert_eq!((line(&test), has_word_times(&test)), ("Of TIDAL", false));
        let rev = test.app.lyrics_rev;
        lrclib_answers(&mut test, 2, with_words(true));
        assert_eq!((line(&test), has_word_times(&test)), ("Word0", true));
        assert_eq!(test.app.lyrics_view.lines[0].words, ["Word0"]);
        for _ in 0..20 {
            pass(&mut test, 1.0);
        }
        assert_eq!(test.app.lyrics_rev, rev + 1);
        assert!(told(&mut test).is_empty());
    }

    #[test]
    fn words_that_do_not_fit_leave_tidals_lines() {
        for answer in [|| with_words(false), with_lines, || Answer::Missing, || Answer::Failed, || Answer::Wait(Duration::from_secs(60))] {
            let mut test = asked();
            let rev = test.app.lyrics_rev;
            lrclib_answers(&mut test, 2, answer());
            pass(&mut test, 5.0);
            assert_eq!((line(&test), has_word_times(&test), test.app.lyrics_rev), ("Of TIDAL", false, rev));
        }
    }

    /// Loud for a moment at each of these times, and quiet otherwise.
    fn beats(starts: &[f64]) -> Vec<u8> {
        let mut sound = wav();
        let mut noise = 1_u32;
        for (i, frame) in sound[44..].as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let at = i as f64 / 8000.0;
            let since = starts.iter().map(|start| at - start).filter(|since| *since >= 0.0).fold(f64::INFINITY, f64::min);
            noise = noise.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let loudness = 200.0 + 12_000.0 * (1.0 - since / 0.08).max(0.0);
            let sample = ((f64::from(noise >> 16) / 32_768.0 - 1.0) * loudness) as i16;
            frame[..2].copy_from_slice(&sample.to_le_bytes());
            frame[2..].copy_from_slice(&sample.to_le_bytes());
        }
        sound
    }

    const STARTS: [f64; 9] = [0.31, 0.52, 0.83, 1.04, 1.42, 1.61, 1.99, 2.31, 2.55];

    /// Words for the sound of `beats(&STARTS)`, this many seconds late.
    fn words_of_beats(late: f64) -> Answer {
        let starts = STARTS.map(|start| start + late);
        let synced = vec![(starts[0], "Word".into())];
        let word_times = vec![starts.map(|start| (start, start + 0.1)).into()];
        let words = Words { starts: starts.into(), short_gaps: 0.0 };
        Answer::Found(Box::new(Record { lyrics: Lyrics { plain: String::new(), synced, word_times }, words: Some(words) }))
    }

    #[test]
    fn the_sound_that_was_loaded_decides() {
        for (late, wanted) in [(0.0, "Word"), (0.12, "Of TIDAL")] {
            let (mut test, _) = begun();
            pass(&mut test, 2.0);
            answer(&mut test, 2, &test_server(Arc::new(beats(&STARTS)), true).0);
            until_idle(&mut test);
            lrclib_answers(&mut test, 2, words_of_beats(late));
            assert_eq!(line(&test), wanted, "{late} s late");
        }
    }

    /// How often a waveform was asked for since the last call.
    fn streams(test: &mut TestApp) -> usize {
        std::iter::from_fn(|| test.commands.try_recv().ok()).filter(|cmd| matches!(cmd, Cmd::ResolveEnvelope { .. })).count()
    }

    #[test]
    fn the_words_come_back_each_time_the_setting_is_switched_on() {
        let (mut test, _) = begun();
        let (url, _) = test_server(Arc::new(beats(&STARTS)), true);
        for round in 0..4 {
            pass(&mut test, 20.0);
            assert_eq!(streams(&mut test), 1, "round {round}");
            answer(&mut test, 2, &url);
            until_idle(&mut test);
            test.frame(vec![]);
            assert_eq!(told(&mut test), [Some(2)], "round {round}");
            lrclib_answers(&mut test, 2, words_of_beats(0.0));
            assert_eq!(line(&test), "Word", "round {round}");
            test.app.switch_lrclib(false);
            test.frame(vec![]);
            fade_through(&mut test);
            assert_eq!(line(&test), "Of TIDAL", "round {round}");
            test.app.switch_lrclib(true);
        }
    }

    #[test]
    fn a_waveform_that_comes_while_the_setting_is_off_does_not_count() {
        let (mut test, _) = begun();
        know(&mut test, 2);
        pass(&mut test, 2.0);
        assert_eq!(streams(&mut test), 1);
        answer(&mut test, 2, &test_server(Arc::new(wav()), true).0);
        assert!(test.app.waveforms.loads().is_some());
        test.app.switch_lrclib(false);
        until_idle(&mut test);
        test.app.switch_lrclib(true);
        pass(&mut test, 20.0);
        assert_eq!(streams(&mut test), 1);
    }

    /// Song 3 comes after song 2, and its waveform and curve were loaded ahead.
    fn next_song() -> TestApp {
        let mut test = asked();
        hear(&mut test, 3);
        test.frame(vec![]);
        play(&mut test, 3);
        test.app.current = Some(short(3));
        test.frame(vec![]);
        test
    }

    #[test]
    fn a_song_change_goes_straight_to_the_words() {
        let mut test = next_song();
        let mut lines = vec![line(&test).to_owned()];
        test.frame(vec![]);
        assert_eq!(told(&mut test), [Some(3)]);
        tidal_answers(&mut test, 3, of_tidal());
        for _ in 0..14 {
            lines.push(line(&test).to_owned());
            pass(&mut test, 0.1);
        }
        assert!(lines.iter().all(|line| line == "none"), "{lines:?}");
        lrclib_answers(&mut test, 3, with_words(true));
        assert_eq!((line(&test), has_word_times(&test)), ("Word0", true));
    }

    #[test]
    fn a_song_that_loads_for_a_moment_goes_straight_to_the_words_too() {
        for (loads_for, shown) in [(1.0, "none"), (1.6, "Of TIDAL")] {
            let mut test = asked();
            hear(&mut test, 3);
            play(&mut test, 3);
            (test.app.current, test.app.loading) = (Some(short(3)), Some(3));
            test.frame(vec![]);
            tidal_answers(&mut test, 3, of_tidal());
            pass(&mut test, loads_for);
            assert_eq!(line(&test), shown, "{loads_for} s");
            assert!(told(&mut test).is_empty());
            test.app.loading = None;
            test.frame(vec![]);
            assert_eq!(told(&mut test), [Some(3)], "{loads_for} s");
            assert_eq!(line(&test), shown, "{loads_for} s");
            lrclib_answers(&mut test, 3, with_words(true));
            assert_eq!(line(&test), "Word0", "{loads_for} s");
        }
    }

    #[test]
    fn tidals_lines_are_not_held_back_for_longer() {
        let mut test = next_song();
        tidal_answers(&mut test, 3, of_tidal());
        pass(&mut test, 1.4);
        assert_eq!(line(&test), "none");
        pass(&mut test, 0.1);
        assert_eq!(line(&test), "Of TIDAL");

        let mut test = next_song();
        tidal_answers(&mut test, 3, of_tidal());
        lrclib_answers(&mut test, 3, Answer::Wait(Duration::from_secs(60)));
        assert_eq!(line(&test), "Of TIDAL", "LRCLIB wants to be left alone");
    }

    #[test]
    fn a_song_that_plays_again_has_its_words_at_once() {
        let mut test = next_song();
        tidal_answers(&mut test, 3, of_tidal());
        lrclib_answers(&mut test, 2, with_words(true));
        assert_eq!(line(&test), "none");
        play(&mut test, 2);
        test.app.current = Some(short(2));
        test.frame(vec![]);
        told(&mut test);
        test.frame(vec![]);
        assert_eq!((line(&test), has_word_times(&test)), ("Word0", true));
        assert!(told(&mut test).is_empty());
    }

    #[test]
    fn a_closed_view_asks_nobody() {
        let (mut test, _) = begun();
        pass(&mut test, 1.0);
        test.app.now_open = false;
        (0..5).for_each(|_| drop(test.frame(vec![])));
        test.app.words.put_curve(2, curve());
        for _ in 0..30 {
            pass(&mut test, 1.0);
        }
        assert!(told(&mut test).is_empty());
        test.app.now_open = true;
        (0..5).for_each(|_| drop(test.frame(vec![])));
        assert_eq!(told(&mut test), [Some(2)]);
    }

    /// Glass with its lyrics column open. TIDAL has not answered for the song.
    fn waiting_for_tidal() -> TestApp {
        let mut test = glass();
        (test.app.now_open, test.app.cfg.word_lyrics, test.app.playing) = (true, true, true);
        test.app.current = Some(short(2));
        test.frame(vec![]);
        test
    }

    /// As above, for a song without lyrics at TIDAL.
    fn without_lyrics() -> TestApp {
        let mut test = waiting_for_tidal();
        tidal_answers(&mut test, 2, Lyrics::default());
        assert!(told(&mut test).is_empty());
        test
    }

    #[test]
    fn a_failed_request_at_tidal_is_not_a_song_without_lyrics() {
        let mut test = waiting_for_tidal();
        tidal_fails(&mut test, 2);
        for _ in 0..10 {
            pass(&mut test, 1.0);
        }
        assert!(told(&mut test).is_empty());
        assert!(test.frame(vec![]).contains("No lyrics available"));
        tidal_answers(&mut test, 2, Lyrics::default());
        test.frame(vec![]);
        assert_eq!(told(&mut test), [Some(2)], "now it is known");
    }

    #[test]
    fn a_saved_song_that_starts_offline_is_not_named_once_the_connection_is_back() {
        let mut test = waiting_for_tidal();
        test.app.offline = true;
        tidal_fails(&mut test, 2);
        for _ in 0..5 {
            pass(&mut test, 1.0);
        }
        test.app.offline = false;
        for _ in 0..10 {
            pass(&mut test, 1.0);
        }
        assert!(told(&mut test).is_empty());
    }

    #[test]
    fn a_heard_song_is_asked_about_although_tidal_failed() {
        for (what, answer, has_words) in [("lines", with_lines(), false), ("words that fit", with_words(true), true)] {
            let (mut test, _) = listening();
            (test.app.cfg.word_lyrics, test.app.cfg.repeat) = (true, RepeatMode::One);
            tidal_fails(&mut test, 2);
            know(&mut test, 2);
            pass(&mut test, 5.0);
            test.app.words.put_curve(2, curve());
            test.frame(vec![]);
            assert_eq!(told(&mut test), [Some(2)], "{what}");
            lrclib_answers(&mut test, 2, answer);
            assert_eq!(has_word_times(&test), has_words, "{what}");
            assert_eq!(line(&test) == "no line", !has_words, "lines that nothing vouches for do not stand in: {what}");
        }
    }

    #[test]
    fn a_failure_after_an_answer_takes_nothing_away() {
        let (mut test, _) = begun();
        tidal_fails(&mut test, 2);
        fade_through(&mut test);
        assert_eq!(line(&test), "Of TIDAL");
    }

    #[test]
    fn a_song_without_lyrics_gets_those_of_lrclib_in_every_design() {
        let mut test = without_lyrics();
        pass(&mut test, 1.9);
        assert!(told(&mut test).is_empty());
        assert!(test.frame(vec![]).contains("No lyrics available"));
        pass(&mut test, 0.1);
        assert_eq!(told(&mut test), [Some(2)]);
        lrclib_answers(&mut test, 2, with_lines());
        assert_eq!(line(&test), "Of LRCLIB");
        test.frame(vec![]);
        assert!(test.frame(vec![]).contains("LRCLIB"));
        for _ in 0..50 {
            pass(&mut test, 1.0);
        }
        assert!(told(&mut test).is_empty());

        // nobody checks its words without a waveform, so they are lines
        let mut test = without_lyrics();
        pass(&mut test, 2.0);
        lrclib_answers(&mut test, 2, with_words(true));
        assert_eq!((line(&test), has_word_times(&test)), ("Word0", false));
    }

    #[test]
    fn a_song_without_lyrics_is_not_named_with_the_view_closed() {
        let mut test = without_lyrics();
        pass(&mut test, 1.0);
        test.app.now_open = false;
        for _ in 0..30 {
            pass(&mut test, 1.0);
        }
        assert!(told(&mut test).is_empty());
        test.app.now_open = true;
        (0..2).for_each(|_| drop(test.frame(vec![])));
        assert_eq!(told(&mut test), [Some(2)]);
    }

    type Change = (&'static str, fn(&mut TestApp));

    /// While one of these holds, the song does not play.
    const SILENT: [Change; 3] = [
        ("paused", |test| test.app.playing = false),
        ("loading", |test| test.app.loading = Some(2)),
        ("at its end", |test| test.app.finished = true),
    ];

    /// Nothing is known to have played yet, and the song does not play for one of the reasons of `SILENT`.
    fn silent(mut test: TestApp, change: fn(&mut TestApp)) -> TestApp {
        change(&mut test);
        test.app.words = crate::words::Book::default();
        test
    }

    fn start_playing(test: &mut TestApp) {
        (test.app.playing, test.app.loading, test.app.finished) = (true, None, false);
    }

    #[test]
    fn a_song_without_lyrics_is_named_after_two_seconds_of_playing() {
        for (what, change) in SILENT {
            let mut test = silent(without_lyrics(), change);
            for _ in 0..30 {
                pass(&mut test, 1.0);
            }
            assert!(told(&mut test).is_empty(), "{what}");
            start_playing(&mut test);
            test.frame(vec![]);
            pass(&mut test, 1.9);
            assert!(told(&mut test).is_empty(), "{what}");
            pass(&mut test, 0.1);
            assert_eq!(told(&mut test), [Some(2)], "{what}");
        }
    }

    #[test]
    fn a_song_with_a_curve_is_named_once_it_plays() {
        for (what, change) in SILENT {
            let mut test = silent(ready(), change);
            test.frame(vec![]);
            hear(&mut test, 2);
            for _ in 0..30 {
                pass(&mut test, 1.0);
            }
            assert!(told(&mut test).is_empty(), "{what}");
            start_playing(&mut test);
            (0..5).for_each(|_| drop(test.frame(vec![])));
            assert_eq!(told(&mut test), [Some(2)], "{what}");
        }
    }

    #[test]
    fn a_pause_changes_nothing_once_the_song_has_played() {
        for (mut test, has_curve) in [(without_lyrics(), false), (ready(), true)] {
            test.app.cfg.word_lyrics = false;
            test.app.now_open = false;
            pass(&mut test, 1.0);
            test.app.playing = false;
            pass(&mut test, 5.0);
            test.app.cfg.word_lyrics = true;
            pass(&mut test, 1.0);
            assert!(told(&mut test).is_empty(), "with a curve: {has_curve}");
            test.app.now_open = true;
            (0..3).for_each(|_| drop(test.frame(vec![])));
            assert_eq!(told(&mut test), [Some(2)], "with a curve: {has_curve}");
        }
    }

    #[test]
    fn a_drawer_that_slides_out_is_closed() {
        let mut test = without_lyrics();
        (test.app.now_open, test.step) = (false, 1.0 / 60.0);
        test.app.open_drawer(Drawer::Text);
        (0..30).for_each(|_| drop(test.frame(vec![])));
        pass(&mut test, 2.0);
        assert_eq!(told(&mut test), [Some(2)]);
        test.app.drawer = None;
        test.frame(vec![]);
        assert_eq!(told(&mut test), [None]);
    }

    #[test]
    fn the_request_goes_on_as_long_as_one_view_of_the_lyrics_is_open() {
        let closed: [Change; 2] = [("the drawer", |test| test.app.drawer = None), ("the view below", |test| test.app.now_open = false)];
        for (what, close) in closed {
            let mut test = asked();
            test.step = 1.0 / 60.0;
            test.app.open_drawer(Drawer::Text);
            (0..30).for_each(|_| drop(test.frame(vec![])));
            close(&mut test);
            (0..60).for_each(|_| drop(test.frame(vec![])));
            assert!(told(&mut test).is_empty(), "{what} was closed");
        }
    }

    /// Too few samples a second for a curve.
    #[test]
    fn a_song_whose_curve_cannot_be_made_is_not_loaded_again() {
        let (mut test, _) = begun();
        pass(&mut test, 2.0);
        assert_eq!(streams(&mut test), 1);
        answer(&mut test, 2, &test_server(Arc::new(crate::audio::test_wav(4000, 3.0)), true).0);
        until_idle(&mut test);
        assert!(test.app.envelopes.has_whole(2) && !test.app.words.has_curve(2));
        for _ in 0..100 {
            pass(&mut test, 1.0);
        }
        assert_eq!(streams(&mut test), 0);
    }

    #[test]
    fn the_text_drawer_asks_too() {
        let mut test = without_lyrics();
        test.app.now_open = false;
        pass(&mut test, 5.0);
        for drawer in [Drawer::Queue, Drawer::Credits] {
            test.app.open_drawer(drawer);
            (0..5).for_each(|_| drop(test.frame(vec![])));
        }
        assert!(told(&mut test).is_empty(), "nobody reads lyrics there");
        test.app.open_drawer(Drawer::Text);
        test.frame(vec![]);
        test.app.drawer = None;
        (0..5).for_each(|_| drop(test.frame(vec![])));
        assert!(told(&mut test).is_empty(), "it was closed at once");
        test.app.open_drawer(Drawer::Text);
        (0..2).for_each(|_| drop(test.frame(vec![])));
        assert_eq!(told(&mut test), [Some(2)]);
    }

    #[test]
    fn the_credits_over_a_timeline_do_not_interrupt_the_request() {
        let mut test = asked();
        test.app.open_drawer(Drawer::Credits);
        (0..5).for_each(|_| drop(test.frame(vec![])));
        test.app.drawer = None;
        (0..5).for_each(|_| drop(test.frame(vec![])));
        assert!(told(&mut test).is_empty());
    }

    /// Every place without a timeline where lyrics are seen.
    fn places() -> [(&'static str, TestApp); 4] {
        let [mut column, mut drawer] = [glass(), glass()];
        column.app.now_open = true;
        drawer.app.open_drawer(Drawer::Text);
        let mut board = glass();
        board.pick(crate::theme::read::read(include_str!("../../../examples/themes/board.toml")).unwrap());
        let mut places = [("the column of Glass", column), ("the drawer", drawer), ("the sung line of Flood", flood(WINDOW)), ("Board", board)];
        for (_, test) in &mut places {
            test.app.queue = (1..=4).map(short).collect();
            test.app.current = Some(short(2));
            (test.app.duration, test.app.position, test.app.playing) = (3.0, 1.0, true);
            (test.app.cfg.word_lyrics, test.app.cfg.repeat) = (true, RepeatMode::One);
            (0..3).for_each(|_| drop(test.frame(vec![])));
            tidal_answers(test, 2, of_tidal());
        }
        places
    }

    #[test]
    fn words_that_fit_are_shown_wherever_there_are_lyrics() {
        for whole_waveform in [true, false] {
            for (place, mut test) in places() {
                test.app.cfg.whole_waveform = whole_waveform;
                pass(&mut test, 2.1);
                assert_eq!(streams(&mut test), 1, "{place}");
                answer(&mut test, 2, &test_server(Arc::new(wav()), true).0);
                until_idle(&mut test);
                test.app.words.put_curve(2, curve());
                test.frame(vec![]);
                assert_eq!(told(&mut test), [Some(2)], "{place}");
                lrclib_answers(&mut test, 2, with_words(true));
                assert!(has_word_times(&test), "{place}");
            }
        }
    }

    #[test]
    fn nothing_is_loaded_for_words_that_nobody_sees() {
        let ends: [Change; 3] = [
            ("the setting is off", |test| test.app.cfg.word_lyrics = false),
            ("signed out", |test| test.app.user = None),
            ("hidden", |test| test.app.window_hidden = true),
        ];
        for (what, change) in ends {
            for (place, mut test) in places() {
                change(&mut test);
                (0..20).for_each(|_| drop(pass(&mut test, 1.0)));
                assert_eq!(streams(&mut test), 0, "{what}, {place}");
            }
        }
        let [(_, mut column), (_, mut drawer), ..] = places();
        (column.app.now_open, drawer.app.drawer) = (false, None);
        for mut test in [column, drawer] {
            (0..20).for_each(|_| drop(pass(&mut test, 1.0)));
            assert_eq!(streams(&mut test), 0, "the main view of Glass has no lyrics");
        }
    }

    #[test]
    fn a_song_whose_words_are_judged_is_not_loaded_without_a_timeline() {
        for (place, mut test) in places() {
            test.app.words.answered(2, with_words(true));
            test.app.words.put_curve(2, curve());
            (0..20).for_each(|_| drop(pass(&mut test, 1.0)));
            assert_eq!(streams(&mut test), 0, "{place}");
            assert!(has_word_times(&test), "{place}");
        }
    }

    #[test]
    fn a_load_for_the_words_ends_when_the_lyrics_are_closed() {
        let [(_, mut test), ..] = places();
        pass(&mut test, 2.1);
        answer(&mut test, 2, &crate::audio::test_silent_server(None).0);
        assert_eq!(test.app.waveforms.loads(), Some(2));
        test.app.now_open = false;
        (0..3).for_each(|_| drop(test.frame(vec![])));
        assert_eq!(test.app.waveforms.loads(), None);
    }

    #[test]
    fn nothing_is_loaded_while_other_things_cover_the_lyrics() {
        let [(_, mut credits), _, (_, mut wall), _] = places();
        credits.app.now_tab = crate::app::NowTab::Credits;
        wall.app.open_wall(crate::app::WallKind::Playlists);
        (0..200).for_each(|_| drop(wall.frame(vec![])));
        assert_eq!(wall.app.wall.t, 1.0);
        for (what, mut test) in [("the credits", credits), ("the wall", wall)] {
            (0..20).for_each(|_| drop(pass(&mut test, 1.0)));
            assert_eq!(streams(&mut test), 0, "{what}");
        }
    }

    #[test]
    fn a_load_goes_on_when_the_view_below_shows_the_lyrics_too() {
        let [.., (_, flood), (_, board)] = places();
        for mut test in [flood, board] {
            test.step = 1.0 / 60.0;
            test.app.now_open = true;
            (0..60).for_each(|_| drop(test.frame(vec![])));
            pass(&mut test, 2.1);
            answer(&mut test, 2, &crate::audio::test_silent_server(None).0);
            assert_eq!(test.app.waveforms.loads(), Some(2));
            test.app.now_open = false;
            for frame in 0..60 {
                test.frame(vec![]);
                assert_eq!(test.app.waveforms.loads(), Some(2), "frame {frame}");
            }
        }
    }

    /// `needed` is of the song before in the first frame of a new one.
    #[test]
    fn the_next_song_is_loaded_ahead_and_goes_on_loading_when_it_starts() {
        let [(_, mut test), ..] = places();
        test.app.cfg.repeat = RepeatMode::Off;
        test.app.words.answered(2, with_words(true));
        test.app.words.put_curve(2, curve());
        pass(&mut test, 2.1);
        answer(&mut test, 3, &crate::audio::test_silent_server(None).0);
        assert_eq!(test.app.waveforms.loads(), Some(3));
        play(&mut test, 3);
        assert_eq!(test.app.waveforms.loads(), Some(3));
    }

    /// Each of these alone keeps every song from LRCLIB.
    const ENDS: [Change; 9] = [
        ("the setting is off", |test| test.app.cfg.word_lyrics = false),
        ("the song is switched off", |test| test.app.cfg.word_lyrics_off = vec![2]),
        ("signed out", |test| test.app.user = None),
        ("offline", |test| test.app.offline = true),
        ("covered", |test| test.app.is_covered = Some(true)),
        ("hidden", |test| test.app.window_hidden = true),
        ("minimized", |test| (test.viewport.minimized, test.viewport.focused) = (Some(true), Some(false))),
        ("the view is closed", |test| test.app.now_open = false),
        ("the WinAMP look", |test| test.app.enter_winamp(&test.ctx.clone())),
    ];

    #[test]
    fn each_condition_alone_keeps_a_song_from_lrclib() {
        let of_the_song: [Change; 5] = [
            ("no title", |test| test.app.current.as_mut().unwrap().title = " ".into()),
            ("no artist", |test| test.app.current.as_mut().unwrap().artist = None),
            ("an empty artist", |test| test.app.current.as_mut().unwrap().artist.as_mut().unwrap().name.clear()),
            ("no length", |test| test.app.current.as_mut().unwrap().duration = 0),
            ("over an hour", |test| test.app.current.as_mut().unwrap().duration = 3601),
        ];
        for (what, change) in ENDS.into_iter().chain(of_the_song) {
            let mut test = ready();
            change(&mut test);
            for _ in 0..30 {
                pass(&mut test, 1.0);
            }
            assert!(told(&mut test).is_empty(), "{what}");
        }
        let mut test = ready();
        test.frame(vec![]);
        assert_eq!(told(&mut test), [Some(2)], "with all of them met");
    }

    #[test]
    fn a_request_is_withdrawn_as_soon_as_a_condition_fails() {
        for (what, change) in ENDS {
            let mut test = asked();
            change(&mut test);
            (0..3).for_each(|_| drop(test.frame(vec![])));
            assert_eq!(told(&mut test), [None], "{what}");
            for _ in 0..200 {
                pass(&mut test, 1.0);
            }
            assert!(told(&mut test).is_empty(), "{what}");
        }
    }

    #[test]
    fn an_answered_request_is_not_withdrawn() {
        for (what, change) in ENDS {
            let mut test = asked();
            lrclib_answers(&mut test, 2, with_words(true));
            change(&mut test);
            (0..3).for_each(|_| drop(test.frame(vec![])));
            assert!(told(&mut test).is_empty(), "{what}");
        }
    }

    #[test]
    fn opening_and_closing_the_view_does_not_ask_each_time() {
        let mut test = asked();
        let mut sent = Vec::new();
        for _ in 0..20 {
            for is_open in [false, true] {
                test.app.now_open = is_open;
                (0..3).for_each(|_| drop(test.frame(vec![])));
                pass(&mut test, 0.2);
            }
            sent.extend(told(&mut test));
        }
        assert_eq!(sent, [None], "8 s");
        pass(&mut test, 2.0);
        assert_eq!(told(&mut test), [Some(2)]);
        lrclib_answers(&mut test, 2, with_words(true));
        assert_eq!(line(&test), "Word0");
    }

    #[test]
    fn a_song_change_does_not_withdraw_the_request() {
        let mut test = next_song();
        (0..5).for_each(|_| drop(test.frame(vec![])));
        assert_eq!(told(&mut test), [Some(3)]);

        // the song after it is not asked about, and the view closes while the first answer is under way
        let mut test = asked();
        play(&mut test, 4);
        (0..5).for_each(|_| drop(test.frame(vec![])));
        assert!(told(&mut test).is_empty());
        test.app.now_open = false;
        (0..3).for_each(|_| drop(test.frame(vec![])));
        assert_eq!(told(&mut test), [None]);
    }

    #[test]
    fn an_answer_from_just_before_the_withdrawal_is_kept_unless_nobody_may_have_it() {
        for (what, is_kept) in [("the view is closed", true), ("offline", true), ("the song is switched off", true), ("the setting is off", false), ("signed out", false)] {
            let change = ENDS.into_iter().find(|(name, _)| *name == what).unwrap().1;
            let mut test = asked();
            change(&mut test);
            (0..2).for_each(|_| drop(test.frame(vec![])));
            lrclib_answers(&mut test, 2, with_words(true));
            assert_eq!(test.app.words.lyrics(2, Shown::Words).is_some(), is_kept, "{what}");
        }
    }

    #[test]
    fn nothing_is_asked_in_the_frame_after_signing_out() {
        // the main window has Flood's sung line, which stays open without a user, unlike the detail view
        for (signs_out, wanted) in [(false, &[Some(2)][..]), (true, &[])] {
            let mut test = flood(WINDOW);
            (test.app.cfg.word_lyrics, test.app.playing) = (true, true);
            test.app.current = Some(short(2));
            test.frame(vec![]);
            tidal_answers(&mut test, 2, Lyrics::default());
            pass(&mut test, 1.9);
            assert!(told(&mut test).is_empty());
            if signs_out {
                test.app.user = None;
            }
            pass(&mut test, 0.1);
            assert_eq!(told(&mut test), wanted, "signs out: {signs_out}");
        }
    }

    #[test]
    fn a_request_that_the_network_does_not_take_does_not_count() {
        let mut test = ready();
        test.commands.close();
        test.frame(vec![]);
        assert_eq!(test.app.words.waits_for(), None);
        assert!(test.app.words.may_ask(2, Tidal::Lines));

        let mut test = asked();
        test.commands.close();
        test.app.now_open = false;
        (0..3).for_each(|_| drop(test.frame(vec![])));
        assert_eq!(test.app.words.waits_for(), Some(2));
    }

    #[test]
    fn the_next_song_is_not_asked_about() {
        let mut test = ready();
        test.app.cfg.repeat = RepeatMode::Off;
        hear(&mut test, 3);
        for _ in 0..100 {
            pass(&mut test, 1.0);
        }
        let all = told(&mut test);
        assert!(!all.is_empty() && all.iter().all(|song| *song == Some(2)), "{all:?}");
    }

    #[test]
    fn a_waveform_that_came_without_its_curve_is_loaded_once_more() {
        let (mut test, _) = begun();
        test.app.cfg.word_lyrics = false;
        let (url, fetched) = test_server(Arc::new(wav()), true);
        pass(&mut test, 2.0);
        answer(&mut test, 2, &url);
        until_idle(&mut test);
        pass(&mut test, 100.0);
        assert_eq!(streams(&mut test), 1);
        let once = fetched.load(std::sync::atomic::Ordering::SeqCst);

        test.app.cfg.word_lyrics = true;
        test.frame(vec![]);
        assert_eq!(streams(&mut test), 1);
        assert!(test.app.envelopes.has_whole(2), "it stays until the new one is there");
        answer(&mut test, 2, &url);
        until_idle(&mut test);
        assert!(test.app.words.has_curve(2) && fetched.load(std::sync::atomic::Ordering::SeqCst) == 2 * once);

        test.app.words.clear();
        for _ in 0..100 {
            pass(&mut test, 1.0);
        }
        assert!(test.app.words.wants_onsets(2) && streams(&mut test) == 0);
    }

    #[test]
    fn a_waveform_whose_outcome_is_known_is_not_loaded_again() {
        for answer in [|| with_words(false), with_lines, || Answer::Missing] {
            let mut test = asked();
            lrclib_answers(&mut test, 2, answer());
            for _ in 0..100 {
                pass(&mut test, 1.0);
            }
            assert!(!std::iter::from_fn(|| test.commands.try_recv().ok()).any(|cmd| matches!(cmd, Cmd::ResolveEnvelope { .. })));
        }
    }

    #[test]
    fn only_the_current_and_the_next_song_get_a_curve() {
        let (mut test, _) = begun();
        test.app.cfg.repeat = RepeatMode::Off;
        // LRCLIB is not asked, so the curves stay
        test.app.offline = true;
        for id in 1..=4 {
            test.app.downloads.save(&short(id), &wav());
        }
        (test.app.playing, test.app.position) = (false, 0.05);
        test.app.stage.view.wish(Wish::Level(Level::Queue));
        (0..400).for_each(|_| drop(test.frame(vec![])));
        pass(&mut test, 3.0);
        for _ in 0..4 {
            until_idle(&mut test);
            test.frame(vec![]);
        }
        assert!((1..=4).all(|id| test.app.envelopes.has_whole(id)));
        assert_eq!([1, 2, 3, 4].map(|id| test.app.words.has_curve(id)), [false, true, true, false]);
    }

    #[test]
    fn the_flood_that_opens_the_view_does_not_interrupt_the_request() {
        let mut test = flood(WINDOW);
        test.app.cfg.word_lyrics = true;
        test.step = 1.0 / 60.0;
        (0..5).for_each(|_| drop(test.frame(vec![])));
        test.app.now_open = true;
        test.app.words.put_curve(2, curve());
        (0..120).for_each(|_| drop(test.frame(vec![])));
        assert_eq!(told(&mut test), [Some(2)]);
    }

    /// Everything but what the graphics card draws by itself, which is never equal to another one.
    fn shapes(drawn: Drawn) -> Vec<eframe::egui::epaint::ClippedShape> {
        drawn.shapes.into_iter().filter(|clipped| !matches!(clipped.shape, Shape::Callback(_))).collect()
    }

    #[test]
    fn the_setting_changes_no_picture_where_lrclib_has_no_say() {
        type Design = (&'static str, fn() -> TestApp);
        let designs: [Design; 3] = [("glass", glass), ("flood", || flood(WINDOW)), ("a timeline", || detailed(VIEW))];
        for (what, design) in designs {
            let mut pair = [false, true].map(|is_on| {
                let mut test = design();
                (test.app.cfg.word_lyrics, test.app.now_open, test.app.playing) = (is_on, true, false);
                test.app.track_changed -= Duration::from_secs(60);
                // the call of the Rewind moves with the real time
                test.app.window_opened -= Duration::from_secs(60);
                test
            });
            for frame in 0..60 {
                if frame == 5 {
                    pair.iter().for_each(|test| test.events.send(Ev::Lyrics { track_id: 2, lyrics: Some(of_tidal()) }).unwrap());
                }
                if frame == 30 && what != "glass" {
                    pair.iter_mut().for_each(|test| { hear(test, 2); test.app.words.note_playing(2); });
                }
                let [off, on] = pair.each_mut().map(|test| shapes(test.frame(vec![])));
                assert!(off == on, "{what}, frame {frame}");
            }
            let [off, on] = pair.each_mut().map(told);
            assert!(off.is_empty() && on.is_empty() == (what == "glass"), "{what}: {on:?}");
        }
    }

    fn press_w(test: &mut TestApp) {
        let event = Event::Key { key: Key::W, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE };
        test.frame(vec![event]);
        test.frame(vec![]);
        fade_through(test);
    }

    fn message(test: &TestApp) -> &str {
        test.app.toast.as_ref().map_or("", |(message, _)| message)
    }

    #[test]
    fn the_key_w_switches_the_song_that_shows_lrclibs_lyrics() {
        let mut test = asked();
        press_w(&mut test);
        assert!(message(&test).is_empty() && test.app.cfg.word_lyrics_off.is_empty(), "it shows TIDAL's");
        lrclib_answers(&mut test, 2, with_words(true));
        press_w(&mut test);
        assert_eq!((line(&test), message(&test)), ("Of TIDAL", "LRCLIB lyrics off for this song"));
        assert_eq!(test.app.cfg.word_lyrics_off, [2]);
        assert!(test.app.dirty);
        press_w(&mut test);
        assert_eq!((line(&test), message(&test)), ("Word0", "LRCLIB lyrics on for this song"));
        assert!(test.app.cfg.word_lyrics_off.is_empty());
        assert!(told(&mut test).is_empty(), "the answer is still there");

        let mut test = without_lyrics();
        pass(&mut test, 2.0);
        lrclib_answers(&mut test, 2, with_lines());
        press_w(&mut test);
        assert_eq!(line(&test), "no line");
        press_w(&mut test);
        assert_eq!(line(&test), "Of LRCLIB");
    }

    #[test]
    fn the_setting_is_the_first_of_the_lyrics_in_every_design() {
        const TITLE: &str = "Lyrics from LRCLIB, word by word";
        const HELP: &str = "Sends title, artist, album and length of songs you play while the full-screen player or their lyrics are open (in Flood also the main window), or while an overlay with lyrics is open or another program asks the API for lyrics, to lrclib.net, a free lyrics service that has nothing to do with TIDAL. Nothing about you or your account goes with them; like any website it sees your IP address. Words then light up one by one wherever lyrics are shown, if LRCLIB times them and they fit the sound of the song. To check that, Oxytide loads a small version of the current and the next song (about 3 MB each), with Data saver too. Where TIDAL has no lyrics, LRCLIB's are shown.";
        for mut test in [glass(), asked()] {
            test.app.cfg.word_lyrics = false;
            (test.app.settings_open, test.app.settings_tab) = (true, SettingsTab::Appearance);
            let page = pos2(test.window.x / 2.0 + 100.0, test.window.y / 2.0);
            // the section is the last one of its page
            let settled = |test: &mut TestApp| {
                test.frame(vec![Event::PointerMoved(page)]);
                test.frame(vec![Event::MouseWheel { unit: MouseWheelUnit::Point, delta: vec2(0.0, -9000.0), modifiers: Modifiers::NONE }]);
                (0..40).map(|_| test.frame(vec![])).last().unwrap()
            };
            let drawn = settled(&mut test);
            let row = drawn.texts(TITLE)[0];
            assert_eq!(drawn.texts(HELP).len(), 1);
            assert!(row.bottom() < drawn.texts("Timing")[0].top());
            assert!(drawn.texts("Depth blur").iter().all(|depth| row.bottom() < depth.top()));

            test.click(row.center());
            assert!(test.app.cfg.word_lyrics && test.app.dirty);

            test.app.words.answered(9, with_lines());
            let row = settled(&mut test).texts(TITLE)[0];
            test.click(row.center());
            assert!(!test.app.cfg.word_lyrics && test.app.words.lyrics(9, Shown::Lrclib).is_none());
        }
    }

    #[test]
    fn the_key_w_is_on_the_page_of_the_shortcuts() {
        let mut test = glass();
        (test.app.settings_open, test.app.settings_tab) = (true, SettingsTab::Shortcuts);
        let drawn = (0..20).map(|_| test.frame(vec![])).last().unwrap();
        let row = drawn.texts("LRCLIB lyrics for this song on / off")[0];
        assert!(drawn.texts("W").iter().any(|key| (key.center().y - row.center().y).abs() < 10.0));
    }

    #[test]
    fn a_song_that_is_switched_off_wants_no_curve_and_no_answer() {
        let (mut test, _) = begun();
        test.app.cfg.word_lyrics_off = vec![2];
        pass(&mut test, 2.0);
        answer(&mut test, 2, &test_server(Arc::new(wav()), true).0);
        until_idle(&mut test);
        pass(&mut test, 100.0);
        assert!(told(&mut test).is_empty() && !test.app.words.has_curve(2));
    }

    #[test]
    fn the_key_w_does_nothing_with_the_setting_off() {
        let mut test = asked();
        test.app.switch_lrclib(false);
        test.app.cfg.word_lyrics_off = vec![2];
        test.frame(vec![]);
        press_w(&mut test);
        assert_eq!((message(&test), test.app.cfg.word_lyrics_off.as_slice()), ("", &[2][..]));
    }

    #[test]
    fn the_key_w_does_nothing_while_typing() {
        let mut test = asked();
        lrclib_answers(&mut test, 2, with_words(true));
        test.app.now_open = false;
        (0..5).for_each(|_| drop(test.frame(vec![])));
        test.app.focus_search(&test.ctx.clone());
        (0..5).for_each(|_| drop(test.frame(vec![])));
        assert!(test.ctx.wants_keyboard_input());
        press_w(&mut test);
        assert!(message(&test).is_empty() && test.app.cfg.word_lyrics_off.is_empty());
    }

    /// A program asks the local API for the lyrics, again and again.
    fn pass_asked(test: &mut TestApp, seconds: f64) {
        test.app.overlay.ask_for_lyrics(Duration::ZERO);
        pass(test, seconds);
    }

    fn told_outside(test: &TestApp) -> (serde_json::Value, serde_json::Value) {
        let mut answer = test.app.overlay.told_lyrics();
        (answer["id"].take(), answer["lines"][0]["text"].take())
    }

    /// The local API is on, and song 2 of 200 seconds plays.
    fn asked_for_the_place(port: u16) -> (TestApp, Sender<AudioEv>) {
        let mut test = glass();
        play(&mut test, 2);
        let (audio, _, events) = Audio::watched();
        (test.app.audio, test.app.cfg.overlay_api, test.app.cfg.overlay_port) = (audio, true, port);
        (test.app.duration, test.app.loading) = (200.0, None);
        test.frame(vec![]);
        assert!(test.app.overlay.running(), "{:?}", test.app.overlay.error);
        (test, events)
    }

    fn report(events: &Sender<AudioEv>, position: f64, audible_at: Instant) {
        events.send(AudioEv::Timing { position, audible_at }).unwrap();
        events.send(AudioEv::Progress { position, duration: 200.0 }).unwrap();
    }

    #[test]
    fn a_program_that_asks_for_the_place_never_sees_it_go_back() {
        let (mut test, events) = asked_for_the_place(27236);
        for is_closed in [false, true] {
            let start = Instant::now();
            let (mut last, mut asked) = (0.0, start);
            for turn in 0..12 {
                // the player counts whole buffers and reports late
                if turn % 4 == 0 {
                    let audible_at = Instant::now() + Duration::from_millis(30);
                    report(&events, 100.0 + (audible_at - start).as_secs_f64(), audible_at);
                }
                if is_closed {
                    test.app.turn_closed();
                } else {
                    test.frame(vec![]);
                }
                for wait in [0, 50] {
                    std::thread::sleep(Duration::from_millis(wait));
                    let place = test.app.overlay.told_place();
                    // the shown time catches up by running up to a fifth slower
                    let slack = 0.005 + 0.2 * asked.elapsed().as_secs_f64();
                    assert!(place > last - slack, "{place} after {last}, turn {turn}, closed: {is_closed}");
                    (last, asked) = (place, Instant::now());
                }
            }
            let heard = 100.0 + start.elapsed().as_secs_f64();
            assert!((last - heard).abs() < 0.1, "{last}, {heard} is heard, closed: {is_closed}");
        }
    }

    #[test]
    fn a_program_that_asks_sees_a_song_stand_while_it_loads() {
        let (mut test, _events) = asked_for_the_place(27237);
        (test.app.playing, test.app.loading) = (true, Some(2));
        test.frame(vec![]);
        let place = test.app.overlay.told_place();
        std::thread::sleep(Duration::from_millis(30));
        assert_eq!(test.app.overlay.told_place(), place);
    }

    fn asks_tidal(test: &mut TestApp) -> bool {
        std::iter::from_fn(|| test.commands.try_recv().ok()).any(|cmd| matches!(cmd, Cmd::LoadTrackInfo { track_id: 2 }))
    }

    #[test]
    fn a_program_that_asks_gets_the_lyrics_without_a_view_of_them() {
        let ways: [Change; 3] = [("Glass", |_| ()), ("hidden", |test| test.app.window_hidden = true), ("the WinAMP look", |test| test.app.enter_winamp(&test.ctx.clone()))];
        for (what, change) in ways {
            let mut test = glass();
            play(&mut test, 2);
            change(&mut test);
            pass(&mut test, 1.0);
            assert!(!asks_tidal(&mut test), "{what}: nobody asked");
            pass_asked(&mut test, 1.0);
            assert!(asks_tidal(&mut test), "{what}");
            tidal_answers(&mut test, 2, of_tidal());
            assert_eq!(told_outside(&test), (2.into(), "Of TIDAL".into()), "{what}");
        }
        let mut test = glass();
        play(&mut test, 2);
        test.app.user = None;
        pass_asked(&mut test, 1.0);
        assert!(!asks_tidal(&mut test), "signed out");
    }

    #[test]
    fn an_overlay_with_lyrics_loads_them() {
        let page_asks = || {
            let mut page = TcpStream::connect(("127.0.0.1", 27267)).unwrap();
            page.write_all(b"GET /overlay.json HTTP/1.1\r\nHost: 127.0.0.1:27267\r\n\r\n").unwrap();
            page.read_to_end(&mut Vec::new()).unwrap();
        };
        let mut test = glass();
        play(&mut test, 2);
        test.app.window_hidden = true;
        (test.app.cfg.overlay, test.app.cfg.overlay_port) = (true, 27267);
        for is_on in [false, true] {
            test.app.cfg.overlay_lyrics = is_on;
            pass(&mut test, 1.0);
            assert!(test.app.overlay.running(), "{:?}", test.app.overlay.error);
            page_asks();
            pass(&mut test, 1.0);
            assert_eq!(asks_tidal(&mut test), is_on);
        }
        tidal_answers(&mut test, 2, of_tidal());
        assert_eq!(told_outside(&test), (2.into(), "Of TIDAL".into()));
    }

    #[test]
    fn a_program_that_asks_gets_the_words_of_lrclib() {
        for (what, change) in ENDS {
            let mut test = ready();
            change(&mut test);
            let keeps_from_lrclib = ["the setting is off", "the song is switched off", "signed out", "offline"].contains(&what);
            (0..5).for_each(|_| pass_asked(&mut test, 1.0));
            assert_eq!(told(&mut test), if keeps_from_lrclib { vec![] } else { vec![Some(2)] }, "{what}");
            if !keeps_from_lrclib {
                lrclib_answers(&mut test, 2, with_words(true));
                pass_asked(&mut test, 1.0);
                assert!(has_word_times(&test) && test.app.overlay.told_lyrics()["source"] == "lrclib", "{what}");
            }
        }
    }

    #[test]
    fn a_program_that_stops_asking_is_a_view_that_closes() {
        let mut test = ready();
        test.app.window_hidden = true;
        pass_asked(&mut test, 1.0);
        assert_eq!(told(&mut test), [Some(2)]);
        test.app.overlay.ask_for_lyrics(Duration::from_secs(60));
        pass(&mut test, 1.0);
        assert_eq!(told(&mut test), [None]);
    }

    #[test]
    fn songs_are_loaded_for_the_words_that_a_program_asks_for() {
        for (place, mut test) in places() {
            test.app.window_hidden = true;
            (0..20).for_each(|_| pass_asked(&mut test, 1.0));
            assert_eq!(streams(&mut test), 1, "{place}");
        }
        let (mut test, _) = listening();
        test.app.window_hidden = true;
        (0..20).for_each(|_| pass_asked(&mut test, 1.0));
        assert_eq!(streams(&mut test), 0, "without LRCLIB there is nothing to check, and nobody sees the timeline");
    }

    #[test]
    fn a_closed_window_does_not_hold_the_lyrics_back() {
        let mut test = ready();
        test.app.stage.fade.note_drawn();
        test.frame(vec![]);
        test.app.egui_ctx = None;
        test.app.words.answered(2, with_words(true));
        test.app.overlay.ask_for_lyrics(Duration::ZERO);
        (0..3).for_each(|_| test.app.tick());
        assert!(has_word_times(&test) && test.app.overlay.told_lyrics()["source"] == "lrclib");
    }
}
