//! Which waveforms are loaded ahead of the music, and when.

use crate::app::App;
use crate::config::{RepeatMode, StreamQuality};
use crate::envelope::{Arrived, Besides, Whole, AHEAD, LONGEST};
use crate::model::{StreamInfo, Track};
use crate::nav::Nav;
use crate::net::Cmd;
use crate::overlay::WAVE_PARTS;
use crate::timeline::{self, Level};
use crate::transition::TransitionMode;

/// The song whose waveform is next.
struct Turn {
    song: u64,
    seconds: f64,
    /// `None` if TIDAL has to be asked for it.
    stream: Option<StreamInfo>,
    besides: Besides,
}

impl App {
    /// Loads the waveforms that the timeline shows ahead of the music, one after the other, as long as somebody
    /// can see them, an overlay asks for them or a mix needs them, and playback does not need the connection. Once in
    /// each tick.
    pub(in crate::app) fn load_waveforms(&mut self) {
        self.take_waveform();
        let current = self.current.as_ref().map(|song| song.id);
        self.envelopes.set_playing(current);
        self.waveforms.follow(current.filter(|_| self.loading.is_none()));
        let arrived = self.waveforms.take_arrived();
        let is_mix = self.transition().mode == TransitionMode::Mix;
        let lacks_shapes = is_mix && self.waveform_songs().any(|(song, plays_soon)| plays_soon && self.lacks_shape(song.id));
        let is_for_overlay = self.overlay.wants_wave() && self.waveform_songs().any(|(song, plays_soon)| plays_soon && self.is_for_overlay(song.id));
        if !lacks_shapes && !is_for_overlay && !self.is_waveform_needed() && self.songs_to_edit().next().is_none() {
            self.waveforms.stop();
            return;
        }
        if self.waveforms.loads().is_some_and(|id| !self.wants_waveform(id)) {
            self.waveforms.stop();
        }
        if !self.may_fetch_waveforms() && !self.waveforms.loads().is_some_and(|id| self.is_to_edit(id)) {
            self.waveforms.stop_fetching();
        }
        if let Some((id, info)) = arrived.filter(|(id, _)| self.wants_waveform(*id)) {
            self.waveforms.keep_address(id, info);
        }
        if !self.fed || self.waveforms.loads().is_some() {
            return;
        }
        let Some(Turn { song, seconds, stream, besides }) = self.next_waveform() else { return };
        if let Some(info) = stream {
            self.waveforms.load(song, info, seconds, besides);
        } else if self.net.send(Cmd::ResolveEnvelope { track_id: song }) {
            self.waveforms.note_asked(song);
        } else {
            self.waveforms.ask_later();
        }
    }

    pub(in crate::app) fn supply_changed(&mut self, is_fed: bool, ran_short: bool) {
        self.fed = is_fed;
        if !is_fed {
            // what is complete needs no connection any more
            self.take_waveform();
            self.waveforms.give_way(ran_short);
        }
    }

    fn take_waveform(&mut self) {
        if let Some(Arrived { song, besides, whole: Whole { envelope, onsets, shape, .. } }) = self.waveforms.take(self.offline) {
            if matches!(besides, Besides::Shape(_)) {
                self.mixing.shape_arrived(song, shape);
            }
            if self.uses_lrclib(song) {
                if self.envelopes.has_whole(song) || besides != Besides::Nothing && onsets.is_none() {
                    self.waveforms.note_loaded_again(song);
                }
                if let Some(curve) = onsets {
                    self.words.put_curve(song, curve);
                }
            }
            self.envelopes.set_whole(song, envelope);
            if !self.stage.waves.contains_key(&song) {
                self.envelopes.forget_before(song);
            }
        }
    }

    fn is_waveform_needed(&self) -> bool {
        let reads_lyrics = self.is_asked_for_lyrics() || self.is_drawn() && self.reads_lyrics();
        let is_needed = self.shows_waveforms() || self.cfg.word_lyrics && reads_lyrics;
        // nobody would answer there
        #[cfg(debug_assertions)]
        let is_needed = is_needed && !crate::demo::is_silent();
        is_needed
    }

    fn is_drawn(&self) -> bool {
        self.egui_ctx.is_some() && self.is_seen() && self.winamp.is_none()
    }

    /// On a timeline. Elsewhere only the check of LRCLIB's words needs them.
    fn shows_waveforms(&self) -> bool {
        self.is_drawn() && self.cfg.whole_waveform && self.shows_detail() && self.stage.scene.is_some()
    }

    /// An overlay asks for it, and the settings allow it to load this song.
    fn is_for_overlay(&self, song: u64) -> bool {
        let is_for_overlay = self.overlay.wants_wave() && self.cfg.whole_waveform && (self.cfg.stream_quality != StreamQuality::Low || self.downloads.is_saved(song));
        // nobody would answer there
        #[cfg(debug_assertions)]
        let is_for_overlay = is_for_overlay && !crate::demo::is_silent();
        is_for_overlay
    }

    /// Right after the overlay was told what plays, and again once waveforms have arrived.
    pub(in crate::app) fn tell_wave(&mut self) {
        let Some(song) = self.current.as_ref().filter(|song| self.overlay.wants_wave() && self.envelopes.has_whole(song.id)) else { return };
        if let Some(envelope) = self.envelopes.get(song.id) {
            self.overlay.set_wave(song.id, || timeline::heights(envelope, song.duration.into(), WAVE_PARTS));
        }
    }

    fn may_fetch_waveforms(&self) -> bool {
        self.cfg.stream_quality != StreamQuality::Low || self.cfg.word_lyrics && self.is_waveform_needed()
    }

    /// In the order in which they are loaded, each with whether it plays now or next. Only then may TIDAL be asked
    /// for it, and may it need onsets.
    fn waveform_songs(&self) -> impl Iterator<Item = (&Track, bool)> {
        let ahead = self.songs_ahead().take(AHEAD);
        let in_row = self.songs_in_row().filter(|song| self.downloads.is_saved(song.id));
        self.current.iter().chain(ahead).map(|song| (song, true)).chain(in_row.map(|song| (song, false)))
    }

    /// Those in the editor of transitions whose shape or waveform is not there. The user waits for them, so they come
    /// first and also with Data saver.
    fn songs_to_edit(&self) -> impl Iterator<Item = &Track> {
        let editor = self.mix_editor.as_ref();
        // nobody would answer there
        #[cfg(debug_assertions)]
        let editor = editor.filter(|_| !crate::demo::is_silent());
        let is_missing = |song: &&Track| !self.mixing.is_without(song.id) && (self.mixing.shape(song.id).is_none() || !self.envelopes.has_whole(song.id));
        editor.into_iter().flat_map(|editor| [&editor.old, &editor.new]).filter(is_missing)
    }

    fn is_to_edit(&self, id: u64) -> bool {
        self.songs_to_edit().any(|song| song.id == id)
    }

    fn wants_waveform(&self, id: u64) -> bool {
        let is_needed = self.is_waveform_needed();
        self.is_to_edit(id) || self.waveform_songs().any(|(song, plays_soon)| song.id == id && (is_needed || plays_soon && (self.lacks_shape(id) || self.is_for_overlay(id))))
    }

    /// The songs that play after the current one.
    fn songs_ahead(&self) -> impl Iterator<Item = &Track> {
        let repeat = self.repeat_mode();
        let mut nav = Nav { repeat, ..self.nav() };
        if self.in_jam() {
            nav.index = self.heard_place().unwrap_or(nav.index);
        }
        std::iter::from_fn(move || {
            let (index, place) = nav.next().filter(|_| repeat != RepeatMode::One)?;
            nav.index = index;
            if let (Some((_, at)), Some(place)) = (&mut nav.shuffle, place) {
                *at = place;
            }
            self.queue.get(index)
        })
    }

    /// Those that can be seen on the queue level, from the current one outwards.
    fn songs_in_row(&self) -> impl Iterator<Item = &Track> {
        let view = &self.stage.view;
        let scene = self.stage.scene.as_ref().filter(|scene| view.level(scene.zooms) == Level::Queue);
        scene.into_iter().flat_map(move |scene| {
            let places = (1..scene.axis.spans.len() as i32).flat_map(|away| [away, -away]);
            let seen = places.filter_map(|away| scene.span(away)).filter(|span| scene.reach(view, span).intersects(scene.area.x_range()));
            seen.filter_map(|span| self.queue.get(span.index).filter(|song| song.id == span.id))
        })
    }

    fn next_waveform(&self) -> Option<Turn> {
        let may_ask_now = self.waveforms.may_ask() && !self.offline && !self.is_elsewhere;
        for song in self.songs_to_edit() {
            let seconds = f64::from(song.duration);
            if !(seconds > 0.0 && seconds <= LONGEST) || !self.waveforms.may_try(song.id) {
                continue;
            }
            let stream = self.downloads.local(song.id).or_else(|| self.waveforms.address(song.id).filter(|_| !self.offline));
            if stream.is_some() || may_ask_now && !self.waveforms.is_refused(song.id) {
                let can_begin = stream.is_some() || !self.waveforms.is_asked();
                return can_begin.then_some(Turn { song: song.id, seconds, stream, besides: Besides::Shape(song.bpm) });
            }
        }
        if !self.waveforms.is_settled() {
            return None;
        }
        let is_needed = self.is_waveform_needed();
        for (song, plays_soon) in self.waveform_songs() {
            let seconds = f64::from(song.duration);
            let with_onsets = is_needed && plays_soon && self.uses_lrclib(song.id) && self.words.wants_onsets(song.id);
            let has_enough = self.envelopes.has_whole(song.id) || !self.shows_waveforms();
            let is_seen = has_enough && (!with_onsets || self.envelopes.has_whole(song.id) && self.waveforms.was_loaded_again(song.id));
            let lacks_shape = plays_soon && self.lacks_shape(song.id);
            let is_for_overlay = plays_soon && !self.envelopes.has_whole(song.id) && self.is_for_overlay(song.id);
            if is_seen && !lacks_shape && !is_for_overlay || !(seconds > 0.0 && seconds <= LONGEST) || !self.waveforms.may_try(song.id) {
                continue;
            }
            let may_fetch = self.may_fetch_waveforms() && (!is_seen || self.cfg.stream_quality != StreamQuality::Low);
            let stream = self.downloads.local(song.id).or_else(|| self.waveforms.address(song.id).filter(|_| may_fetch));
            if stream.is_some() || plays_soon && may_fetch && may_ask_now && !self.waveforms.is_refused(song.id) {
                // one request at a time
                let can_begin = stream.is_some() || !self.waveforms.is_asked();
                let besides = match with_onsets {
                    _ if lacks_shape => Besides::Shape(song.bpm),
                    true => Besides::Onsets,
                    false => Besides::Nothing,
                };
                return can_begin.then_some(Turn { song: song.id, seconds, stream, besides });
            }
        }
        None
    }
}

#[cfg(test)]
pub mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::mpsc::Sender;
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use eframe::egui::vec2;

    use super::super::detail::tests::{detailed, play};
    use super::super::timeline::tests::{started, strips, VIEW};
    use crate::app::jam::tests::in_jam;
    use crate::app::test_app::{allocations, song, Drawn, TestApp};
    use crate::app::SettingsTab;
    use crate::audio::{test_server, test_silent_server, test_wav, Audio, AudioEv, TEST_NOBODY};
    use crate::config::{RepeatMode, StreamQuality};
    use crate::envelope::{value, Envelope, GIVE_WAY, LONGEST, REFUSED};
    use crate::manifest::Source;
    use crate::model::{StreamInfo, Track};
    use crate::net::{Cmd, Ev};
    use crate::theme::read::read;
    use crate::timeline::{Level, Wish};

    const LENGTH: u32 = 3;

    /// Short enough to be loaded in a test.
    pub fn short(id: u64) -> Track {
        Track { duration: LENGTH, ..song(id) }
    }

    /// The second of four songs has just begun, in a view with a timeline.
    pub fn listening() -> (TestApp, Sender<AudioEv>) {
        let mut test = detailed(VIEW);
        test.app.queue = (1..=4).map(short).collect();
        test.app.current = Some(short(2));
        (test.app.duration, test.app.position, test.app.playing) = (LENGTH.into(), 1.0, true);
        let (audio, _, said) = Audio::watched();
        test.app.audio = audio;
        test.frame(vec![]);
        assert!(test.app.stage.scene.is_some() && asked(&mut test).is_empty());
        (test, said)
    }

    /// As above, and the song was there for two seconds. There is no next one.
    fn settled() -> (TestApp, Sender<AudioEv>) {
        let (mut test, said) = listening();
        test.app.cfg.repeat = RepeatMode::One;
        pass(&mut test, 2.0);
        (test, said)
    }

    pub fn pass(test: &mut TestApp, seconds: f64) -> Drawn {
        test.app.waveforms.clock += Duration::from_secs_f64(seconds);
        test.frame(vec![])
    }

    /// The songs whose stream was asked for since the last call.
    pub fn asked(test: &mut TestApp) -> Vec<u64> {
        std::iter::from_fn(|| test.commands.try_recv().ok()).filter_map(|cmd| if let Cmd::ResolveEnvelope { track_id } = cmd { Some(track_id) } else { None }).collect()
    }

    pub fn answer(test: &mut TestApp, track_id: u64, url: &str) {
        let info = StreamInfo { source: Source::File(url.into()), ..StreamInfo::default() };
        test.events.send(Ev::EnvelopeStream { track_id, info }).unwrap();
        test.frame(vec![]);
    }

    fn fail(test: &mut TestApp, track_id: u64, is_refused: bool, is_lost: bool) {
        test.events.send(Ev::EnvelopeFailed { track_id, is_refused, is_lost }).unwrap();
        test.frame(vec![]);
    }

    #[test]
    fn another_device_is_no_fault_of_the_waveform() {
        let (mut test, _said) = settled();
        assert_eq!(asked(&mut test), [2]);
        // right after a claim: the refusal can be from before it
        test.app.claim();
        test.events.send(Ev::NoRight { track_id: 2, purpose: crate::net::Purpose::Waveform }).unwrap();
        test.frame(vec![]);
        assert!(asked(&mut test).is_empty());
        pass(&mut test, 3600.0);
        assert_eq!(asked(&mut test), [2], "neither the song nor the others are marked");
        // and long after it
        test.app.claimed_at = None;
        test.events.send(Ev::NoRight { track_id: 2, purpose: crate::net::Purpose::Waveform }).unwrap();
        test.frame(vec![]);
        pass(&mut test, 3600.0);
        assert!(asked(&mut test).is_empty());
        test.app.claim();
        test.frame(vec![]);
        assert_eq!(asked(&mut test), [2]);
    }

    /// A song of the length they all have, and how often it was fetched.
    fn served() -> (String, Arc<AtomicUsize>) {
        test_server(Arc::new(wav()), true)
    }

    pub fn wav() -> Vec<u8> {
        test_wav(8000, LENGTH.into())
    }

    /// A load of this song that does not end by itself.
    fn endless(test: &mut TestApp, id: u64) {
        assert_eq!(asked(test), [id]);
        answer_endlessly(test, id);
    }

    fn answer_endlessly(test: &mut TestApp, id: u64) {
        answer(test, id, &test_silent_server(None).0);
        assert_eq!(test.app.waveforms.loads(), Some(id));
    }

    fn supply(test: &mut TestApp, said: &Sender<AudioEv>, is_fed: bool, ran_short: bool) {
        said.send(AudioEv::Fed { is_fed, ran_short }).unwrap();
        test.frame(vec![]);
    }

    #[track_caller]
    pub fn until_idle(test: &mut TestApp) {
        let deadline = Instant::now() + Duration::from_secs(60);
        while test.app.waveforms.loads().is_some() {
            assert!(Instant::now() < deadline, "it still loads");
            std::thread::sleep(Duration::from_millis(2));
            test.frame(vec![]);
        }
    }

    pub fn know(test: &mut TestApp, id: u64) {
        test.app.envelopes.set_whole(id, Envelope::whole(vec![200; LENGTH as usize * 100]).unwrap());
    }

    fn known(test: &TestApp) -> Vec<u64> {
        (1..=4).filter(|id| test.app.envelopes.has_whole(*id)).collect()
    }

    #[test]
    fn nothing_is_asked_for_in_the_first_two_seconds() {
        let (mut test, _) = listening();
        pass(&mut test, 1.9);
        assert!(asked(&mut test).is_empty());
        pass(&mut test, 0.2);
        assert_eq!(asked(&mut test), [2]);
        pass(&mut test, 60.0);
        assert!(asked(&mut test).is_empty(), "one request is under way");

        // the two seconds begin when the song is there
        let (mut test, _) = listening();
        test.app.loading = Some(2);
        pass(&mut test, 30.0);
        test.app.loading = None;
        pass(&mut test, 1.9);
        pass(&mut test, 0.0);
        assert!(asked(&mut test).is_empty());
        pass(&mut test, 2.0);
        assert_eq!(asked(&mut test), [2]);
    }

    #[test]
    fn a_song_that_goes_on_by_itself_has_two_seconds_too() {
        let (mut test, said) = settled();
        asked(&mut test);
        fail(&mut test, 2, false, false);
        said.send(started(3)).unwrap();
        test.frame(vec![]);
        test.app.current = Some(short(3));
        pass(&mut test, 1.9);
        assert!(asked(&mut test).is_empty());
        pass(&mut test, 0.2);
        assert_eq!(asked(&mut test), [3]);
    }

    #[test]
    fn skipping_through_songs_asks_for_nothing() {
        let (mut test, _) = listening();
        for id in [3, 4, 1, 2, 3] {
            play(&mut test, id);
            test.app.current = Some(short(id));
            test.frame(vec![]);
            pass(&mut test, 1.0);
        }
        assert!(asked(&mut test).is_empty());
        pass(&mut test, 1.0);
        assert_eq!(asked(&mut test), [3]);
    }

    #[test]
    fn the_next_song_follows_the_current_one_and_no_third() {
        let (mut test, _) = listening();
        let (url, _) = served();
        pass(&mut test, 2.0);
        for id in [2, 3] {
            assert_eq!(asked(&mut test), [id]);
            answer(&mut test, id, &url);
            until_idle(&mut test);
        }
        pass(&mut test, 100.0);
        assert!(asked(&mut test).is_empty() && !test.app.waveforms.is_asked());
        assert_eq!(known(&test), [2, 3]);
    }

    #[test]
    fn the_next_song_is_the_one_that_will_play() {
        type Queue = (&'static str, fn(&mut TestApp), Option<u64>);
        let queues: [Queue; 6] = [
            ("in order", |_| {}, Some(3)),
            ("repeat one", |test| test.app.cfg.repeat = RepeatMode::One, None),
            ("the last one", |test| test.app.queue_index = 3, None),
            ("repeat all", |test| (test.app.queue_index, test.app.cfg.repeat) = (3, RepeatMode::All), Some(1)),
            ("shuffled", |test| (test.app.cfg.shuffle, test.app.shuffle_order, test.app.shuffle_pos) = (true, vec![2, 1, 3, 0], 1), Some(4)),
            ("the end of the queue", |test| (test.app.queue_index, test.app.finished, test.app.playing) = (3, true, false), None),
        ];
        for (what, change, next) in queues {
            let (mut test, _) = listening();
            change(&mut test);
            let current = test.app.queue_index as u64 + 1;
            test.app.current = Some(short(current));
            know(&mut test, current);
            test.frame(vec![]);
            pass(&mut test, 2.0);
            assert_eq!(asked(&mut test), Vec::from_iter(next), "{what}");
        }
    }

    #[test]
    fn nothing_is_loaded_for_a_hidden_window() {
        type Hide = (&'static str, fn(&mut TestApp, bool));
        let ways: [Hide; 3] = [
            ("covered", |test, is_hidden| test.app.is_covered = Some(is_hidden)),
            ("hidden", |test, is_hidden| test.app.window_hidden = is_hidden),
            ("minimized", |test, is_hidden| (test.viewport.minimized, test.viewport.focused) = (Some(is_hidden), Some(!is_hidden))),
        ];
        for (what, hide) in ways {
            let hide = |test: &mut TestApp, is_hidden| {
                hide(test, is_hidden);
                test.frame(vec![]);
            };
            let (mut test, _) = listening();
            test.app.cfg.repeat = RepeatMode::One;
            hide(&mut test, true);
            pass(&mut test, 10.0);
            assert!(asked(&mut test).is_empty(), "{what}");
            hide(&mut test, false);
            assert_eq!(asked(&mut test), [2], "{what}");
            // the answer comes too late
            hide(&mut test, true);
            answer(&mut test, 2, &test_silent_server(None).0);
            assert_eq!(test.app.waveforms.loads(), None, "{what}");
            hide(&mut test, false);
            endless(&mut test, 2);
            hide(&mut test, true);
            assert_eq!(test.app.waveforms.loads(), None, "{what}");
            pass(&mut test, 10.0);
            assert!(asked(&mut test).is_empty() && test.app.waveforms.loads().is_none(), "{what}");
            hide(&mut test, false);
            assert_eq!(test.app.waveforms.loads(), Some(2), "{what}");
        }
    }

    /// After `change` nothing is asked for, and a load that was under way has stopped.
    #[track_caller]
    fn ends_loading(change: fn(&mut TestApp)) {
        let change = |test: &mut TestApp| {
            change(test);
            (0..3).for_each(|_| drop(test.frame(vec![])));
        };
        let (mut test, _) = listening();
        change(&mut test);
        pass(&mut test, 10.0);
        assert!(asked(&mut test).is_empty() && test.app.waveforms.loads().is_none());

        let (mut test, _) = settled();
        endless(&mut test, 2);
        change(&mut test);
        assert_eq!(test.app.waveforms.loads(), None);
        pass(&mut test, 100.0);
        assert!(asked(&mut test).is_empty() && test.app.waveforms.loads().is_none());
    }

    #[test]
    fn nothing_is_loaded_with_the_view_closed() {
        ends_loading(|test| test.app.now_open = false);
        // it does not wait until the view has moved out of the window
        let (mut test, _) = settled();
        endless(&mut test, 2);
        test.app.now_open = false;
        test.app.load_waveforms();
        assert!(test.app.stage.scene.is_some() && test.app.waveforms.loads().is_none());
    }

    #[test]
    fn nothing_is_loaded_in_glass() {
        ends_loading(|test| test.app.cfg.theme = crate::theme::files::GLASS.into());
    }

    #[test]
    fn nothing_is_loaded_in_board() {
        ends_loading(|test| test.pick(read(include_str!("../../../examples/themes/board.toml")).unwrap()));
    }

    #[test]
    fn nothing_is_loaded_in_the_winamp_look() {
        ends_loading(|test| {
            test.app.enter_winamp(&test.ctx.clone());
            // what the view left behind is still there
            test.app.now_open = true;
            assert!(test.app.stage.scene.is_some());
        });
    }

    #[test]
    fn nothing_is_loaded_with_the_setting_off() {
        ends_loading(|test| test.app.cfg.whole_waveform = false);
        let (mut test, _) = settled();
        endless(&mut test, 2);
        test.app.cfg.whole_waveform = false;
        test.frame(vec![]);
        test.app.cfg.whole_waveform = true;
        test.frame(vec![]);
        assert_eq!(test.app.waveforms.loads(), Some(2), "it is on again");
    }

    #[test]
    fn data_saver_fetches_no_waveform() {
        ends_loading(|test| test.app.cfg.stream_quality = StreamQuality::Low);
        // the quality changes while TIDAL is asked, and back
        let (mut test, _) = settled();
        assert_eq!(asked(&mut test), [2]);
        test.app.cfg.stream_quality = StreamQuality::Low;
        answer(&mut test, 2, &test_silent_server(None).0);
        pass(&mut test, 10.0);
        assert_eq!(test.app.waveforms.loads(), None);
        test.app.cfg.stream_quality = StreamQuality::High;
        test.frame(vec![]);
        assert_eq!(test.app.waveforms.loads(), Some(2));
        assert!(asked(&mut test).is_empty(), "the answer is still good");
    }

    #[test]
    fn data_saver_leaves_saved_songs_their_waveform() {
        let (mut test, _) = listening();
        test.app.cfg.stream_quality = StreamQuality::Low;
        test.app.downloads.save(&short(3), &wav());
        pass(&mut test, 2.1);
        assert_eq!(test.app.waveforms.loads(), Some(3));
        until_idle(&mut test);
        pass(&mut test, 10.0);
        assert!(asked(&mut test).is_empty());
        assert_eq!(known(&test), [3]);
    }

    #[test]
    fn words_from_lrclib_need_the_waveform_with_data_saver_too() {
        let (mut test, _) = listening();
        (test.app.cfg.stream_quality, test.app.cfg.word_lyrics) = (StreamQuality::Low, true);
        pass(&mut test, 2.1);
        endless(&mut test, 2);
        test.app.cfg.word_lyrics = false;
        test.frame(vec![]);
        assert_eq!(test.app.waveforms.loads(), None);
    }

    #[test]
    fn a_waveform_that_has_arrived_is_finished_with_data_saver() {
        let (mut test, _) = settled();
        assert_eq!(asked(&mut test), [2]);
        answer(&mut test, 2, &served().0);
        let deadline = Instant::now() + Duration::from_secs(60);
        while !test.app.waveforms.has_arrived() {
            assert!(Instant::now() < deadline, "it does not arrive");
            std::thread::sleep(Duration::from_micros(100));
        }
        test.app.cfg.stream_quality = StreamQuality::Low;
        test.frame(vec![]);
        until_idle(&mut test);
        assert_eq!(known(&test), [2]);
    }

    #[test]
    fn nothing_is_loaded_in_the_demo() {
        ends_loading(|test| test.app.cfg = crate::demo::settings(test.app.cfg.clone()));
    }

    #[test]
    fn nothing_is_loaded_offline() {
        let (mut test, _) = listening();
        test.app.offline = true;
        pass(&mut test, 10.0);
        assert!(asked(&mut test).is_empty());
        test.app.offline = false;
        test.frame(vec![]);
        assert_eq!(asked(&mut test), [2]);
    }

    #[test]
    fn a_saved_song_needs_no_request() {
        for is_offline in [false, true] {
            let (mut test, _) = listening();
            test.app.offline = is_offline;
            test.app.downloads.save(&short(2), &wav());
            test.app.downloads.save(&short(3), &wav());
            pass(&mut test, 1.9);
            assert_eq!(test.app.waveforms.loads(), None);
            pass(&mut test, 0.2);
            assert_eq!(test.app.waveforms.loads(), Some(2));
            until_idle(&mut test);
            assert_eq!(known(&test), [2, 3]);
            assert!(asked(&mut test).is_empty());
        }
    }

    #[test]
    fn a_waveform_for_a_song_out_of_view_does_not_glide() {
        let (mut test, _) = listening();
        // so long that the next one is far away
        test.app.queue[1].duration = 600;
        (test.app.current, test.app.duration) = (Some(test.app.queue[1].clone()), 600.0);
        test.app.stage.view.wish(Wish::Level(Level::Song));
        know(&mut test, 2);
        test.app.downloads.save(&short(3), &wav());
        test.app.envelopes.put(3, 0.0, &[9; 100]);
        for _ in 0..400 {
            test.frame(vec![]);
        }
        assert!(!test.app.stage.waves.contains_key(&3));
        pass(&mut test, 2.1);
        until_idle(&mut test);
        assert!(test.app.envelopes.has_whole(3) && !test.app.stage.waves.contains_key(&3));
        assert!(!test.app.envelopes.get(3).unwrap().has_before());
    }

    #[test]
    fn a_saved_song_that_cannot_be_read_is_not_a_lost_connection() {
        let (mut test, _) = listening();
        test.app.cfg.repeat = RepeatMode::One;
        test.app.offline = true;
        test.app.downloads.save(&short(2), &[0; 5000]);
        pass(&mut test, 2.0);
        assert_eq!(test.app.waveforms.loads(), Some(2));
        until_idle(&mut test);
        pass(&mut test, 1000.0);
        assert_eq!(test.app.waveforms.loads(), None);
    }

    #[test]
    fn saved_songs_in_the_row_come_last_and_the_nearest_first() {
        let (mut test, _) = listening();
        for id in [1, 4] {
            test.app.downloads.save(&short(id), &wav());
        }
        for id in [2, 3] {
            know(&mut test, id);
        }
        // the end of the last song can be seen, but it is not the row
        test.app.playing = false;
        test.app.position = 0.05;
        test.app.stage.view.wish(Wish::Level(Level::Song));
        (0..400).for_each(|_| drop(test.frame(vec![])));
        let scene = test.app.stage.scene.as_ref().unwrap();
        assert!(scene.reach(&test.app.stage.view, scene.span(-1).unwrap()).intersects(scene.area.x_range()));
        pass(&mut test, 10.0);
        assert_eq!(test.app.waveforms.loads(), None, "the row is not there");
        // until the row has come to rest
        test.app.fed = false;
        test.app.stage.view.wish(Wish::Level(Level::Queue));
        (0..400).for_each(|_| drop(test.frame(vec![])));
        test.app.fed = true;
        let mut loaded = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(60);
        while known(&test) != [1, 2, 3, 4] {
            assert!(Instant::now() < deadline, "{loaded:?}");
            loaded.extend(test.app.waveforms.loads().filter(|id| loaded.last() != Some(id)));
            std::thread::sleep(Duration::from_millis(1));
            test.frame(vec![]);
        }
        assert_eq!(loaded, [1, 4]);
        assert!(asked(&mut test).is_empty());
    }

    #[test]
    fn a_song_that_failed_is_not_asked_for_again() {
        let (mut test, _) = settled();
        assert_eq!(asked(&mut test), [2]);
        fail(&mut test, 2, false, false);
        pass(&mut test, 10_000.0);
        assert!(asked(&mut test).is_empty());

        // it has a stream, which is not what TIDAL said
        let (mut test, _) = settled();
        assert_eq!(asked(&mut test), [2]);
        answer(&mut test, 2, &test_server(Arc::new(test_wav(8000, 1.0)), true).0);
        until_idle(&mut test);
        pass(&mut test, 10_000.0);
        assert!(asked(&mut test).is_empty() && test.app.waveforms.loads().is_none());

        // the next song has its turn all the same
        test.app.cfg.repeat = RepeatMode::Off;
        test.frame(vec![]);
        assert_eq!(asked(&mut test), [3]);
    }

    #[test]
    fn after_a_lost_connection_a_song_is_asked_for_three_times_more() {
        for is_offline in [false, true] {
            let (mut test, _) = settled();
            let lose = |test: &mut TestApp| {
                test.app.offline = is_offline;
                fail(test, 2, false, !is_offline);
                test.app.offline = false;
            };
            assert_eq!(asked(&mut test), [2]);
            for _ in 0..3 {
                lose(&mut test);
                pass(&mut test, 59.0);
                assert!(asked(&mut test).is_empty());
                pass(&mut test, 1.0);
                assert_eq!(asked(&mut test), [2]);
            }
            lose(&mut test);
            pass(&mut test, 10_000.0);
            assert!(asked(&mut test).is_empty());
        }
    }

    #[test]
    fn a_load_whose_connection_is_lost_is_tried_again() {
        let (mut test, _) = settled();
        assert_eq!(asked(&mut test), [2]);
        answer(&mut test, 2, TEST_NOBODY);
        until_idle(&mut test);
        pass(&mut test, 59.0);
        assert!(asked(&mut test).is_empty() && test.app.waveforms.loads().is_none());
        pass(&mut test, 1.0);
        assert_eq!(asked(&mut test), [2]);
    }

    #[test]
    fn the_loader_waits_until_the_playing_stream_is_ahead() {
        let (mut test, said) = listening();
        pass(&mut test, 0.5);
        supply(&mut test, &said, false, false);
        pass(&mut test, 4.5);
        assert!(asked(&mut test).is_empty());
        supply(&mut test, &said, true, false);
        assert_eq!(asked(&mut test), [2]);
        pass(&mut test, 5.0);
        assert!(asked(&mut test).is_empty());
    }

    #[test]
    fn a_playing_stream_that_stalls_stops_the_load() {
        let (mut test, said) = settled();
        endless(&mut test, 2);
        supply(&mut test, &said, false, true);
        assert_eq!(test.app.waveforms.loads(), None);
        pass(&mut test, 10.0);
        assert!(asked(&mut test).is_empty());

        // an answer that comes just then
        let (mut test, said) = settled();
        assert_eq!(asked(&mut test), [2]);
        said.send(AudioEv::Fed { is_fed: false, ran_short: true }).unwrap();
        answer(&mut test, 2, &served().0);
        pass(&mut test, 10.0);
        assert!(test.app.waveforms.loads().is_none() && asked(&mut test).is_empty());

        // and one from disk
        let (mut test, said) = listening();
        test.app.downloads.save(&short(2), &test_wav(8000, 200.0));
        test.app.current = Some(Track { duration: 200, ..short(2) });
        pass(&mut test, 2.0);
        assert_eq!(test.app.waveforms.loads(), Some(2));
        supply(&mut test, &said, false, false);
        assert_eq!(test.app.waveforms.loads(), None);
    }

    /// A load whose file is there as a whole, and which still has it to compute.
    fn computing() -> (TestApp, Sender<AudioEv>) {
        let (mut test, said) = settled();
        assert_eq!(asked(&mut test), [2]);
        // it fits into the window of a download, and is a thousand seconds of sound
        answer(&mut test, 2, &test_server(Arc::new(test_wav(1000, 1000.0)), true).0);
        let deadline = Instant::now() + Duration::from_secs(60);
        while !test.app.waveforms.has_arrived() {
            assert!(Instant::now() < deadline, "it did not arrive");
            std::thread::yield_now();
        }
        (test, said)
    }

    #[test]
    fn a_load_whose_file_has_arrived_goes_on() {
        for ran_short in [false, true] {
            let (mut test, said) = computing();
            supply(&mut test, &said, false, ran_short);
            assert_eq!(test.app.waveforms.loads(), Some(2), "ran short: {ran_short}");
            until_idle(&mut test);
            assert_eq!(known(&test), [2]);
        }

        // what nobody can see is stopped all the same
        let (mut test, said) = computing();
        supply(&mut test, &said, false, false);
        test.app.now_open = false;
        test.app.load_waveforms();
        assert_eq!((test.app.waveforms.loads(), known(&test)), (None, vec![]));
    }

    #[test]
    fn the_loader_stops_before_the_tick_is_over() {
        let (mut test, said) = settled();
        endless(&mut test, 2);
        // it runs short and recovers between two frames
        for is_fed in [false, true] {
            said.send(AudioEv::Fed { is_fed, ran_short: !is_fed }).unwrap();
        }
        test.app.handle_audio_events();
        assert_eq!(test.app.waveforms.loads(), None);
    }

    #[test]
    fn the_load_goes_on_when_the_stream_is_ahead_again() {
        let (mut test, said) = settled();
        endless(&mut test, 2);
        supply(&mut test, &said, false, true);
        pass(&mut test, 5.0);
        supply(&mut test, &said, true, false);
        assert_eq!(test.app.waveforms.loads(), Some(2));
        assert!(asked(&mut test).is_empty(), "the address is still good");

        supply(&mut test, &said, false, true);
        pass(&mut test, 60.0);
        supply(&mut test, &said, true, false);
        assert_eq!(asked(&mut test), [2], "it is too old");
        answer(&mut test, 2, &served().0);
        until_idle(&mut test);
        assert_eq!(known(&test), [2]);
    }

    #[test]
    fn after_three_stops_a_song_is_left_alone() {
        let (mut test, said) = settled();
        endless(&mut test, 2);
        for stop in 1..=GIVE_WAY {
            assert_eq!(test.app.waveforms.loads(), Some(2), "before stop {stop}");
            supply(&mut test, &said, false, true);
            supply(&mut test, &said, true, false);
        }
        pass(&mut test, 10_000.0);
        assert!(test.app.waveforms.loads().is_none() && asked(&mut test).is_empty());
        test.app.cfg.repeat = RepeatMode::Off;
        test.frame(vec![]);
        assert_eq!(asked(&mut test), [3], "another song");
    }

    #[test]
    fn fetching_the_next_song_ahead_holds_the_loader_too() {
        let (mut test, said) = settled();
        endless(&mut test, 2);
        for _ in 0..2 * GIVE_WAY {
            supply(&mut test, &said, false, false);
            assert_eq!(test.app.waveforms.loads(), None);
            supply(&mut test, &said, true, false);
            assert_eq!(test.app.waveforms.loads(), Some(2), "it counts for nothing");
        }
    }

    #[test]
    fn ten_seeks_do_not_cost_a_song_its_waveform() {
        let (mut test, said) = settled();
        assert_eq!(asked(&mut test), [2]);
        answer_endlessly(&mut test, 2);
        for _ in 0..10 {
            assert_eq!(test.app.waveforms.loads(), Some(2));
            supply(&mut test, &said, false, false);
            assert_eq!(test.app.waveforms.loads(), None);
            pass(&mut test, 1.0);
            supply(&mut test, &said, true, false);
        }
        assert!(asked(&mut test).is_empty(), "one request is enough");
        supply(&mut test, &said, false, false);
        pass(&mut test, 60.0);
        supply(&mut test, &said, true, false);
        assert_eq!(asked(&mut test), [2]);
        answer(&mut test, 2, &served().0);
        until_idle(&mut test);
        assert_eq!(known(&test), [2]);
    }

    #[test]
    fn a_refusal_stops_all_requests_for_a_quarter_of_an_hour() {
        let (mut test, _) = listening();
        pass(&mut test, 2.0);
        assert_eq!(asked(&mut test), [2]);
        fail(&mut test, 2, true, false);
        pass(&mut test, REFUSED.as_secs_f64() - 1.0);
        assert!(asked(&mut test).is_empty() && test.app.toast.is_none());
        pass(&mut test, 1.0);
        assert_eq!(asked(&mut test), [3], "not the song that was refused");
        pass(&mut test, 10.0);
        assert!(asked(&mut test).is_empty());
        test.app.downloads.save(&short(2), &wav());
        test.frame(vec![]);
        assert_eq!(test.app.waveforms.loads(), Some(2), "from disk");
    }

    #[test]
    fn an_answer_is_kept_while_playback_is_not_ahead() {
        let (mut test, said) = settled();
        assert_eq!(asked(&mut test), [2]);
        supply(&mut test, &said, false, false);
        answer(&mut test, 2, &test_silent_server(None).0);
        assert_eq!(test.app.waveforms.loads(), None);
        pass(&mut test, 59.0);
        supply(&mut test, &said, true, false);
        assert_eq!(test.app.waveforms.loads(), Some(2));
        assert!(asked(&mut test).is_empty());

        let (mut test, said) = settled();
        assert_eq!(asked(&mut test), [2]);
        supply(&mut test, &said, false, false);
        answer(&mut test, 2, &test_silent_server(None).0);
        pass(&mut test, 60.0);
        supply(&mut test, &said, true, false);
        assert_eq!(asked(&mut test), [2], "it is too old");
    }

    #[test]
    fn a_second_refusal_stops_them_for_the_run() {
        let (mut test, _) = listening();
        pass(&mut test, 2.0);
        for id in [2, 3] {
            assert_eq!(asked(&mut test), [id]);
            fail(&mut test, id, true, false);
            pass(&mut test, REFUSED.as_secs_f64());
        }
        (test.app.queue_index, test.app.current) = (3, Some(short(4)));
        pass(&mut test, 1.0);
        pass(&mut test, 1e6);
        assert!(asked(&mut test).is_empty());
        test.app.downloads.save(&short(4), &wav());
        test.frame(vec![]);
        assert_eq!(test.app.waveforms.loads(), Some(4));
    }

    #[test]
    fn a_long_mix_and_a_song_without_a_length_are_not_loaded() {
        for (duration, is_loaded) in [(0, false), (LONGEST as u32 + 1, false), (LONGEST as u32, true)] {
            let (mut test, _) = listening();
            test.app.current = Some(Track { duration, ..song(2) });
            pass(&mut test, 2.0);
            assert_eq!(asked(&mut test), [if is_loaded { 2 } else { 3 }], "{duration} s");
        }
    }

    #[test]
    fn a_song_that_is_known_is_not_loaded_twice() {
        let (mut test, _) = listening();
        for id in [2, 3] {
            know(&mut test, id);
            test.app.downloads.save(&short(id), &wav());
        }
        pass(&mut test, 100.0);
        assert!(asked(&mut test).is_empty() && test.app.waveforms.loads().is_none());
    }

    #[test]
    fn a_stream_that_arrives_for_a_skipped_song_is_dropped() {
        let (mut test, _) = settled();
        assert_eq!(asked(&mut test), [2]);
        play(&mut test, 4);
        test.app.current = Some(short(4));
        test.frame(vec![]);
        pass(&mut test, 30.0);
        assert!(asked(&mut test).is_empty(), "there is one already");
        let (url, fetched) = served();
        answer(&mut test, 2, &url);
        assert_eq!(asked(&mut test), [4]);
        assert!(test.app.waveforms.loads().is_none() && fetched.load(Ordering::Relaxed) == 0);
        // twice, or without a question
        for id in [2, 3] {
            answer(&mut test, id, &url);
            assert!(test.app.waveforms.loads().is_none() && asked(&mut test).is_empty());
        }
        answer_endlessly(&mut test, 4);
        play(&mut test, 1);
        test.app.current = Some(short(1));
        test.frame(vec![]);
        assert_eq!(test.app.waveforms.loads(), None, "the song that loads was skipped");
    }

    #[test]
    fn a_dropped_answer_is_gone() {
        let (mut test, _) = settled();
        assert_eq!(asked(&mut test), [2]);
        play(&mut test, 4);
        test.app.current = Some(short(4));
        test.frame(vec![]);
        let (url, _) = served();
        answer(&mut test, 2, &url);
        play(&mut test, 2);
        test.app.current = Some(short(2));
        test.frame(vec![]);
        pass(&mut test, 2.0);
        assert_eq!(asked(&mut test), [2]);
        assert_eq!(test.app.waveforms.loads(), None);
        // and one that nobody waits for any more
        fail(&mut test, 2, true, false);
        answer(&mut test, 2, &url);
        assert_eq!(test.app.waveforms.loads(), None);
    }

    #[test]
    fn a_load_goes_on_when_its_song_begins() {
        let (mut test, _) = listening();
        know(&mut test, 2);
        pass(&mut test, 2.0);
        endless(&mut test, 3);
        play(&mut test, 3);
        test.app.current = Some(short(3));
        test.frame(vec![]);
        assert_eq!(test.app.waveforms.loads(), Some(3));
    }

    #[test]
    fn an_answer_that_never_comes_does_not_block_for_ever() {
        let (mut test, _) = settled();
        assert_eq!(asked(&mut test), [2]);
        pass(&mut test, 299.0);
        assert!(asked(&mut test).is_empty());
        pass(&mut test, 2.0);
        assert_eq!(asked(&mut test), [2]);
    }

    #[test]
    fn a_request_that_the_network_does_not_take_is_not_under_way() {
        let (mut test, _) = listening();
        test.commands.close();
        pass(&mut test, 2.0);
        assert!(!test.app.waveforms.is_asked());
        assert!(!test.app.waveforms.may_ask());
        test.app.waveforms.clock += Duration::from_secs(1);
        assert!(test.app.waveforms.may_ask());
    }

    #[test]
    fn closing_to_the_tray_stops_the_load_and_keeps_what_is_known() {
        let (mut test, _) = listening();
        know(&mut test, 2);
        pass(&mut test, 2.0);
        endless(&mut test, 3);
        test.reopen(|test| {
            assert_eq!(test.app.waveforms.loads(), None);
            test.app.waveforms.clock += Duration::from_secs(100);
            test.app.tick();
            assert!(asked(test).is_empty() && test.app.waveforms.loads().is_none());
        });
        assert_eq!(known(&test), [2]);
        test.app.now_open = true;
        (0..5).for_each(|_| drop(test.frame(vec![])));
        assert_eq!(asked(&mut test), [3]);
    }

    #[test]
    fn signing_out_ends_everything_but_the_one_request() {
        let sign_in = |test: &mut TestApp| {
            test.app.user = Some(crate::app::User { name: "Alex".into(), country: "US".into() });
            test.app.queue = (1..=4).map(short).collect();
            test.app.current = Some(short(2));
            test.app.now_open = true;
            (0..3).for_each(|_| drop(test.frame(vec![])));
        };
        let (mut test, _) = settled();
        endless(&mut test, 2);
        test.app.logout();
        assert_eq!(test.app.waveforms.loads(), None);

        // what failed or gave way does not count any more
        let (mut test, said) = settled();
        know(&mut test, 1);
        assert_eq!(asked(&mut test), [2]);
        for _ in 0..GIVE_WAY {
            supply(&mut test, &said, false, true);
            supply(&mut test, &said, true, false);
        }
        fail(&mut test, 2, false, false);
        test.app.logout();
        sign_in(&mut test);
        pass(&mut test, 2.0);
        assert_eq!(asked(&mut test), [2]);
        assert_eq!(known(&test), [1], "how loud a song is belongs to nobody");

        // the answer to the old session
        test.app.logout();
        sign_in(&mut test);
        pass(&mut test, 10.0);
        assert!(asked(&mut test).is_empty(), "the request of the last session is under way");
        fail(&mut test, 2, false, false);
        assert_eq!(asked(&mut test), [2], "the failure was not of this session");
        test.app.logout();
        sign_in(&mut test);
        pass(&mut test, 10.0);
        answer(&mut test, 2, &served().0);
        assert!(test.app.waveforms.loads().is_none());
        assert_eq!(asked(&mut test), [2]);

        // a refusal is for the run
        fail(&mut test, 2, true, false);
        test.app.logout();
        sign_in(&mut test);
        pass(&mut test, REFUSED.as_secs_f64() - 1.0);
        assert!(asked(&mut test).is_empty(), "refused less than 15 minutes ago");
        pass(&mut test, 1.0);
        assert_eq!(asked(&mut test), [2]);
        // also one that comes only after the user has gone
        test.app.logout();
        fail(&mut test, 2, true, false);
        sign_in(&mut test);
        pass(&mut test, 2.0 * REFUSED.as_secs_f64());
        assert!(asked(&mut test).is_empty(), "refused twice");
    }

    #[test]
    fn the_song_that_plays_keeps_what_is_known_of_it() {
        let mut test = TestApp::new(vec2(1080.0, 720.0));
        let (audio, _, said) = Audio::watched();
        test.app.audio = audio;
        said.send(AudioEv::Envelope { track_id: 2, from: 0.0, values: vec![9; 100] }).unwrap();
        test.frame(vec![]);
        for track_id in 100..400 {
            said.send(AudioEv::Envelope { track_id, from: 0.0, values: vec![9; 100] }).unwrap();
        }
        test.frame(vec![]);
        assert!(test.app.envelopes.get(2).is_some());
    }

    #[test]
    fn a_jam_loads_the_same_and_tells_nobody() {
        let (mut test, mut ops) = in_jam(4);
        test.pick(read(&format!("format = 2\nname = \"Test\"\n[detail]\n{VIEW}")).unwrap());
        test.app.queue = (1..=4).map(short).collect();
        test.app.current = Some(short(2));
        test.app.now_open = true;
        (0..5).for_each(|_| drop(test.frame(vec![])));
        ops();
        // the room is at the next song before the engine is
        test.app.queue_index = 2;
        pass(&mut test, 2.0);
        assert_eq!(asked(&mut test), [2]);
        answer(&mut test, 2, &served().0);
        until_idle(&mut test);
        assert_eq!((asked(&mut test), known(&test)), (vec![3], vec![2]));
        assert!(ops().is_empty());
    }

    #[test]
    fn a_tick_with_nothing_to_load_costs_nothing() {
        let (mut test, said) = listening();
        test.app.stage.view.wish(Wish::Level(Level::Queue));
        for id in 1..=4 {
            test.app.downloads.save(&short(id), &wav());
            know(&mut test, id);
        }
        (0..200).for_each(|_| drop(test.frame(vec![])));
        pass(&mut test, 2.0);
        let mut cost = |what: &str| {
            let before = allocations();
            (0..100).for_each(|_| test.app.load_waveforms());
            assert_eq!(allocations() - before, 0, "{what}");
            test.app.now_open = false;
        };
        cost("everything is known");
        cost("the view is closed");

        let (mut test, _) = settled();
        let before = allocations();
        (0..100).for_each(|_| test.app.load_waveforms());
        assert_eq!(allocations() - before, 0, "a request is under way");
        drop(said);
    }

    /// Nothing else reminds the app of a song that has to wait.
    #[test]
    fn a_paused_view_is_drawn_often_enough_to_load() {
        let (mut test, _) = listening();
        test.app.playing = false;
        test.app.cfg.repeat = RepeatMode::One;
        let waits = (0..200).map(|_| test.frame(vec![]).repaint).last().unwrap();
        assert!(waits <= Duration::from_secs(1), "{waits:?}");
        pass(&mut test, 2.0);
        assert_eq!(asked(&mut test), [2]);
    }

    #[test]
    fn the_waveform_ahead_is_drawn_once_it_is_there() {
        let (mut test, _) = settled();
        test.app.playing = false;
        test.app.stage.view.wish(Wish::Level(Level::Song));
        (0..400).for_each(|_| drop(test.frame(vec![])));
        let ahead = |test: &mut TestApp| {
            let drawn = test.frame(vec![]);
            let scene = test.app.stage.scene.as_ref().unwrap();
            let head = scene.playhead(&test.app.stage.view);
            let end = scene.reach(&test.app.stage.view, scene.span(0).unwrap()).max;
            let y = scene.area.center().y;
            // the band and the playhead are higher
            let bars = strips(&drawn).into_iter().map(|(rect, _)| rect).filter(|rect| rect.height() < 240.0 && (rect.center().y - y).abs() < 0.6);
            bars.filter(|bar| bar.center().x > head + 5.0 && bar.center().x < end - 5.0).map(|bar| bar.height()).fold((0, 0), |(high, flat), height| if height > 5.0 { (high + 1, flat) } else { (high, flat + 1) })
        };
        let (high, flat) = ahead(&mut test);
        assert!(high == 0 && flat > 0, "{high} {flat}");
        assert_eq!(asked(&mut test), [2]);
        answer(&mut test, 2, &served().0);
        until_idle(&mut test);
        (0..200).for_each(|_| drop(test.frame(vec![])));
        let (high, flat) = ahead(&mut test);
        assert!(high > 20 && flat == 0, "{high} {flat}");
    }

    /// As `listening`, with the detail view closed.
    fn unseen() -> TestApp {
        let (mut test, _) = listening();
        test.app.now_open = false;
        (0..5).for_each(|_| drop(test.frame(vec![])));
        test
    }

    /// An overlay with a waveform asks, again and again.
    fn pass_asked(test: &mut TestApp, seconds: f64) {
        test.app.overlay.ask_for_wave(Duration::ZERO);
        pass(test, seconds);
    }

    #[test]
    fn an_overlay_that_asks_gets_the_waveforms_of_this_song_and_the_next() {
        let mut test = unseen();
        let (url, _) = served();
        pass_asked(&mut test, 1.9);
        assert!(asked(&mut test).is_empty(), "the song has just begun");
        pass_asked(&mut test, 0.2);
        for id in [2, 3] {
            assert_eq!(asked(&mut test), [id]);
            answer(&mut test, id, &url);
            until_idle(&mut test);
            assert_eq!(test.app.overlay.told_wave().map(|(song, wave)| (song, wave.len())), Some((2, 240)), "in the tick that took it");
        }
        pass_asked(&mut test, 100.0);
        assert!(asked(&mut test).is_empty());
        assert_eq!(known(&test), [2, 3]);
    }

    #[test]
    fn the_same_with_the_window_hidden() {
        let (mut test, _) = listening();
        test.app.playing = false;
        test.app.stage.view.wish(Wish::Level(Level::Queue));
        (0..400).for_each(|_| drop(test.frame(vec![])));
        for id in [1, 4] {
            test.app.downloads.save(&short(id), &wav());
        }
        test.app.window_hidden = true;
        assert!(test.app.waveform_songs().any(|(_, plays_soon)| !plays_soon), "the row is still there");
        let (url, _) = served();
        pass_asked(&mut test, 2.1);
        for id in [2, 3] {
            assert_eq!(asked(&mut test), [id]);
            answer(&mut test, id, &url);
            until_idle(&mut test);
        }
        pass_asked(&mut test, 100.0);
        assert_eq!(known(&test), [2, 3], "nobody sees the row");

        let mut test = unseen();
        test.reopen(|test| {
            test.app.waveforms.clock += Duration::from_secs(3);
            test.app.overlay.ask_for_wave(Duration::ZERO);
            test.app.tick();
            assert_eq!(asked(test), [2], "without a window");
        });
    }

    #[test]
    fn nobody_asks_nothing_is_loaded() {
        let mut test = unseen();
        test.app.overlay.ask_for_wave(Duration::from_secs(11));
        pass(&mut test, 10.0);
        assert!(asked(&mut test).is_empty());
        pass_asked(&mut test, 0.0);
        endless(&mut test, 2);
        test.app.overlay.ask_for_wave(Duration::from_secs(9));
        pass(&mut test, 0.0);
        assert_eq!(test.app.waveforms.loads(), Some(2));
        test.app.overlay.ask_for_wave(Duration::from_secs(11));
        pass(&mut test, 0.0);
        assert_eq!(test.app.waveforms.loads(), None);
    }

    #[test]
    fn the_overlay_loads_nothing_with_the_setting_off() {
        let mut test = unseen();
        test.app.cfg.whole_waveform = false;
        for id in [2, 3] {
            test.app.downloads.save(&short(id), &wav());
        }
        pass_asked(&mut test, 10.0);
        assert!(asked(&mut test).is_empty() && test.app.waveforms.loads().is_none());
        test.app.cfg.whole_waveform = true;
        pass_asked(&mut test, 0.0);
        assert_eq!(test.app.waveforms.loads(), Some(2));
        test.app.cfg.whole_waveform = false;
        pass_asked(&mut test, 0.0);
        assert_eq!(test.app.waveforms.loads(), None);
    }

    #[test]
    fn with_data_saver_the_overlay_gets_only_downloaded_songs() {
        for word_lyrics in [false, true] {
            let mut test = unseen();
            (test.app.cfg.stream_quality, test.app.cfg.word_lyrics) = (StreamQuality::Low, word_lyrics);
            test.app.downloads.save(&short(3), &wav());
            pass_asked(&mut test, 2.1);
            assert_eq!([2, 3].map(|id| test.app.is_for_overlay(id)), [false, true], "{word_lyrics}");
            assert_eq!(test.app.waveforms.loads(), Some(3), "{word_lyrics}");
            until_idle(&mut test);
            pass_asked(&mut test, 10.0);
            assert!(asked(&mut test).is_empty() && test.app.waveforms.loads().is_none(), "{word_lyrics}");
            assert_eq!(known(&test), [3], "{word_lyrics}");
        }

        // somebody reads the lyrics, but these songs have none to check
        let mut test = unseen();
        (test.app.cfg.stream_quality, test.app.cfg.word_lyrics, test.app.cfg.word_lyrics_off) = (StreamQuality::Low, true, vec![2, 3]);
        test.app.overlay.ask_for_lyrics(Duration::ZERO);
        pass_asked(&mut test, 2.1);
        assert!(test.app.may_fetch_waveforms() && asked(&mut test).is_empty());

        // Data saver comes on while a song is fetched
        let mut test = unseen();
        pass_asked(&mut test, 2.1);
        endless(&mut test, 2);
        test.app.cfg.stream_quality = StreamQuality::Low;
        pass_asked(&mut test, 0.0);
        assert_eq!(test.app.waveforms.loads(), None);
    }

    #[test]
    fn lyrics_still_load_with_data_saver_beside_an_overlay() {
        let mut test = unseen();
        (test.app.cfg.stream_quality, test.app.cfg.word_lyrics) = (StreamQuality::Low, true);
        test.app.overlay.ask_for_lyrics(Duration::ZERO);
        pass_asked(&mut test, 2.1);
        endless(&mut test, 2);
        test.app.overlay.ask_for_lyrics(Duration::from_secs(11));
        pass_asked(&mut test, 0.0);
        assert_eq!(test.app.waveforms.loads(), None, "the overlay alone may not fetch it");
        pass_asked(&mut test, 10.0);
        assert!(asked(&mut test).is_empty() && test.app.waveforms.loads().is_none());
    }

    #[test]
    fn an_overlay_does_not_get_past_the_other_rules() {
        type Change = (&'static str, fn(&mut TestApp));
        let ways: [Change; 3] = [("offline", |test| test.app.offline = true), ("another device plays", |test| test.app.is_elsewhere = true), ("playback is not ahead", |test| test.app.fed = false)];
        for (what, change) in ways {
            let mut test = unseen();
            change(&mut test);
            pass_asked(&mut test, 10.0);
            assert!(asked(&mut test).is_empty() && test.app.waveforms.loads().is_none(), "{what}");
        }
    }

    #[test]
    fn a_refusal_and_a_length_that_does_not_fit_count_for_the_overlay_too() {
        let mut test = unseen();
        pass_asked(&mut test, 2.1);
        assert_eq!(asked(&mut test), [2]);
        fail(&mut test, 2, true, false);
        pass_asked(&mut test, REFUSED.as_secs_f64() - 1.0);
        assert!(asked(&mut test).is_empty());
        pass_asked(&mut test, 1.0);
        assert_eq!(asked(&mut test), [3], "not the song that was refused");
        pass_asked(&mut test, 10.0);
        assert!(asked(&mut test).is_empty());
        test.app.downloads.save(&short(2), &wav());
        pass_asked(&mut test, 0.0);
        assert_eq!(test.app.waveforms.loads(), Some(2), "from disk");

        for (duration, is_loaded) in [(0, false), (LONGEST as u32 + 1, false), (LONGEST as u32, true)] {
            let mut test = unseen();
            test.app.current = Some(Track { duration, ..song(2) });
            pass_asked(&mut test, 2.1);
            assert_eq!(asked(&mut test), [if is_loaded { 2 } else { 3 }], "{duration} s");
        }
    }

    #[test]
    fn a_waveform_that_is_there_is_told_in_any_case() {
        let mut test = unseen();
        (test.app.cfg.stream_quality, test.app.cfg.whole_waveform) = (StreamQuality::Low, false);
        let half = LENGTH as usize * 50;
        test.app.envelopes.set_whole(2, Envelope::whole([vec![value(0.4); half], vec![value(0.1); half]].concat()).unwrap());
        pass(&mut test, 0.0);
        assert_eq!(test.app.overlay.told_wave(), None, "nobody asks");
        pass_asked(&mut test, 0.0);
        let (song, wave) = test.app.overlay.told_wave().unwrap();
        assert_eq!((song, wave.len()), (2, 240));
        assert!(wave[..119].iter().all(|height| *height == 100), "{wave:?}");
        assert!(wave[121..].iter().all(|height| (24..=26).contains(height)), "{wave:?}");

        // what was heard is not the whole song
        test.app.envelopes.put(3, 0.0, &[200; 100]);
        for (id, told) in [(3, 2), (4, 4)] {
            if id == 4 {
                know(&mut test, 4);
            }
            play(&mut test, id);
            test.app.current = Some(short(id));
            pass_asked(&mut test, 0.0);
            assert_eq!(test.app.overlay.told_wave().unwrap().0, told);
        }
    }

    #[test]
    fn a_waveform_is_worked_out_once() {
        let mut test = unseen();
        for id in [2, 3] {
            know(&mut test, id);
        }
        pass_asked(&mut test, 3.0);
        let told = test.app.overlay.told_wave();
        assert_eq!(told.as_ref().unwrap().0, 2);
        test.app.overlay.set_wave(2, || panic!("it was told"));
        let before = allocations();
        for _ in 0..100 {
            test.app.load_waveforms();
            test.app.tell_wave();
        }
        assert_eq!(allocations() - before, 0);
        assert_eq!(test.app.overlay.told_wave(), told);
    }

    #[test]
    fn the_setting_is_in_appearance_in_every_theme() {
        for theme in [Some(VIEW), None] {
            let mut test = theme.map_or_else(|| TestApp::new(vec2(1440.0, 900.0)), detailed);
            (test.app.settings_open, test.app.settings_tab) = (true, SettingsTab::Appearance);
            test.window.y = 3000.0;
            let drawn = (0..20).map(|_| test.frame(vec![])).last().unwrap();
            assert!(drawn.contains("about 3 MB each"));
            assert!(drawn.contains("With Data saver, only downloaded songs are loaded. With the lyrics from LRCLIB on, songs are loaded all the same to check the words, and with Mix between songs to find the beat."));
            let row = drawn.texts("Waveform of the whole song")[0].center();
            test.click(row);
            assert!(!test.app.cfg.whole_waveform);
            test.click(row);
            assert!(test.app.cfg.whole_waveform);
        }
    }
}
