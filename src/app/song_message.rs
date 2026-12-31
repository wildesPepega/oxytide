//! A message of the desktop for each new song, while the window is not in front.

use super::App;
use crate::model::Track;

impl App {
    /// The song can be heard. Only the first time counts for each time it begins.
    pub(super) fn song_sounds(&mut self) {
        if std::mem::take(&mut self.is_untold) {
            if let Some(track) = self.current.clone() {
                self.tell_song(&track);
            }
        }
    }

    pub(super) fn tell_song(&mut self, track: &Track) {
        if !self.cfg.notify_songs || self.has_focus {
            return;
        }
        let about = [track.artist_name(), track.album_title()].into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join(" – ");
        self.tell_desktop("oxytide-song", &track.title, about);
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use eframe::egui::vec2;

    use super::super::jam::tests::{in_jam, joins, output_is_due, plays, room_plays};
    use super::super::pieces::started;
    use super::super::pieces::tests::WINDOW;
    use super::super::sleep::Sleep;
    use super::super::test_app::{song, TestApp};
    use super::super::tests::{announced, Evening};
    use crate::app::{App, SettingsTab};
    use crate::audio::{Audio, AudioEv};
    use crate::config::RepeatMode;
    use crate::jam::room::{EntryId, Play};
    use crate::net::Ev;
    use crate::scrobble::{ScrobbleCmd, Scrobbler};
    use crate::system::SysEvent;

    /// The switch is on and another window is in front.
    fn goes_behind(test: &mut TestApp) {
        test.app.cfg.notify_songs = true;
        test.viewport.focused = Some(false);
        test.frame(vec![]);
    }

    /// The second of four songs plays, and then the window goes behind another one.
    fn behind() -> Evening {
        let mut evening = Evening::under_way();
        goes_behind(&mut evening.test);
        evening
    }

    fn messages(test: &mut TestApp) -> Vec<(String, String)> {
        std::mem::take(&mut test.app.notified)
            .into_iter()
            .map(|(slot, title, body)| {
                assert_eq!(slot, "oxytide-song");
                (title, body)
            })
            .collect()
    }

    fn told(test: &mut TestApp) -> Vec<String> {
        messages(test).into_iter().map(|(title, _)| title).collect()
    }

    fn engine_starts(id: u64, is_playing: bool) -> AudioEv {
        let mut event = started(id);
        if let AudioEv::Started { auto, playing, .. } = &mut event {
            (*auto, *playing) = (false, is_playing);
        }
        event
    }

    #[test]
    fn a_new_song_is_told_while_the_window_is_not_in_front() {
        let mut evening = behind();
        evening.say(vec![AudioEv::Ended]);
        evening.begins();
        assert_eq!(told(&mut evening.test), ["Song 3"], "behind another window");
        evening.starts(4, true);
        assert_eq!(told(&mut evening.test), ["Song 4"], "by itself");
        evening.test.app.system.ask(SysEvent::Previous);
        evening.test.frame(vec![]);
        evening.begins();
        assert_eq!(told(&mut evening.test), ["Song 3"], "by a media key");

        (evening.test.app.window_hidden, evening.test.app.hidden_at) = (true, Instant::now());
        evening.test.viewport.focused = Some(true);
        evening.test.frame(vec![]);
        evening.say(vec![AudioEv::Ended]);
        evening.begins();
        assert_eq!(told(&mut evening.test), ["Song 4"], "hidden");
    }

    #[test]
    fn a_song_is_told_while_there_is_no_window() {
        let mut test = TestApp::new(WINDOW);
        let (audio, _asked, said) = Audio::watched();
        test.app.audio = audio;
        test.app.cfg.notify_songs = true;
        test.viewport.focused = Some(true);
        test.frame(vec![]);
        // closed to the tray: no frame is drawn any more
        test.app.hide_window();
        test.app.detach();
        said.send(started(3)).unwrap();
        test.app.turn_closed();
        assert_eq!(told(&mut test), ["Song 3"]);
    }

    #[test]
    fn not_in_front_and_not_when_switched_off() {
        let mut evening = behind();
        evening.test.viewport.focused = Some(true);
        evening.test.frame(vec![]);
        evening.say(vec![AudioEv::Ended]);
        evening.begins();
        assert!(told(&mut evening.test).is_empty(), "in front");
        // nor later, when another window comes in front of it
        evening.test.viewport.focused = Some(false);
        evening.say(vec![AudioEv::Paused(true)]);
        evening.say(vec![AudioEv::Paused(false)]);
        assert!(told(&mut evening.test).is_empty(), "it began in front");

        evening.test.app.cfg.notify_songs = false;
        evening.say(vec![AudioEv::Ended]);
        evening.begins();
        assert!(told(&mut evening.test).is_empty(), "switched off");

        evening.test.app.cfg.notify_songs = true;
        evening.starts(1, true);
        assert_eq!(told(&mut evening.test), ["Song 1"]);
    }

    #[test]
    fn a_song_is_told_once() {
        let mut evening = behind();
        evening.say(vec![AudioEv::Ended]);
        evening.begins();
        assert_eq!(told(&mut evening.test), ["Song 3"]);

        // before the engine has said where the song is
        evening.say(vec![AudioEv::Paused(true)]);
        evening.say(vec![AudioEv::Paused(false)]);
        assert!(told(&mut evening.test).is_empty(), "pause and play at once");
        evening.plays_to(50.0);
        evening.say(vec![AudioEv::Paused(true)]);
        evening.say(vec![AudioEv::Paused(false)]);
        evening.test.app.seek(20.0);
        evening.plays_to(20.0);
        assert!(told(&mut evening.test).is_empty(), "pause, play and a seek");

        evening.breaks_off(20.0);
        evening.begins();
        assert!(told(&mut evening.test).is_empty(), "a new stream for it");

        evening.test.app.pick_output("another".into());
        evening.test.app.toggle_play();
        evening.begins();
        assert!(told(&mut evening.test).is_empty(), "another output");
    }

    #[test]
    fn a_song_that_began_paused_is_told_once_it_plays() {
        let mut evening = behind();
        evening.say(vec![AudioEv::Ended]);
        evening.test.app.toggle_play();
        evening.begins();
        assert!(told(&mut evening.test).is_empty(), "it waits");
        evening.say(vec![AudioEv::Paused(false)]);
        assert_eq!(told(&mut evening.test), ["Song 3"]);
        evening.say(vec![AudioEv::Paused(true)]);
        evening.say(vec![AudioEv::Paused(false)]);
        assert!(told(&mut evening.test).is_empty());

        // a new output takes it over before it was heard
        evening.say(vec![AudioEv::Ended]);
        evening.test.app.toggle_play();
        evening.begins();
        evening.test.app.pick_output("another".into());
        evening.test.app.toggle_play();
        assert!(told(&mut evening.test).is_empty(), "it loads");
        evening.begins();
        assert_eq!(told(&mut evening.test), ["Song 4"]);
    }

    #[test]
    fn the_same_song_again_is_told_again() {
        let mut evening = behind();
        evening.test.app.cfg.repeat = RepeatMode::One;
        for round in 1..=2 {
            evening.say(vec![AudioEv::Ended]);
            evening.begins();
            assert_eq!(told(&mut evening.test), ["Song 2"], "repeat one, {round}");
        }

        evening.test.app.cfg.repeat = RepeatMode::Off;
        evening.test.app.play_tracks(vec![song(7), song(7)], 0, None);
        evening.begins();
        assert_eq!(told(&mut evening.test), ["Song 7"]);
        evening.starts(7, true);
        assert_eq!(told(&mut evening.test), ["Song 7"], "twice in the queue, without a gap");
        evening.test.app.play_tracks(vec![song(7), song(7)], 0, None);
        evening.begins();
        evening.say(vec![AudioEv::Ended]);
        evening.begins();
        assert_eq!(told(&mut evening.test), ["Song 7", "Song 7"], "twice in the queue, loaded anew");
    }

    #[test]
    fn a_song_that_only_loads_is_not_told() {
        let mut evening = behind();
        evening.say(vec![AudioEv::Ended]);
        evening.is_answered(3);
        assert!(told(&mut evening.test).is_empty(), "it loads");

        // paused too late for the engine, which began to play and is told to stop at once
        evening.test.app.toggle_play();
        evening.say(vec![engine_starts(3, true)]);
        evening.say(vec![AudioEv::Paused(true)]);
        assert!(told(&mut evening.test).is_empty(), "paused while it loaded");

        // left before it was heard
        evening.test.app.advance(false);
        evening.say(vec![AudioEv::Paused(false)]);
        assert!(told(&mut evening.test).is_empty(), "what the engine says of the one before");
        evening.begins();
        assert_eq!(told(&mut evening.test), ["Song 4"]);

        evening.test.app.play_tracks((1..=3).map(song).collect(), 0, None);
        evening.begins();
        evening.test.app.set_sleep(Some(Sleep::AfterSong));
        told(&mut evening.test);
        evening.say(vec![AudioEv::Ended]);
        assert_eq!(evening.now().0, 2);
        assert!(told(&mut evening.test).is_empty(), "put in by the sleep timer");
        evening.test.app.toggle_play();
        evening.begins();
        assert_eq!(told(&mut evening.test), ["Song 2"]);
    }

    #[test]
    fn a_song_that_loads_again_when_the_sleep_timer_runs_out_is_told_once() {
        let mut evening = behind();
        let now_playing = announced(&mut evening.test);
        evening.say(vec![AudioEv::Ended]);
        evening.begins();
        assert_eq!((told(&mut evening.test), now_playing()), (vec!["Song 3".to_owned()], vec![3]));
        let started = evening.test.app.track_changed;
        evening.breaks_off(60.0);
        evening.test.app.set_sleep(Some(Sleep::At(Instant::now())));
        evening.test.frame(vec![]);
        assert_eq!(evening.now(), (3, false, true, 60.0));
        evening.test.app.toggle_play();
        evening.begins();
        assert_eq!(evening.now(), (3, true, false, 60.0));
        assert_eq!((told(&mut evening.test), now_playing()), (vec![], vec![]));
        assert_eq!(evening.test.app.track_changed, started, "it is the same listen");
    }

    #[test]
    fn the_songs_of_a_jam_are_told() {
        let (mut test, _ops) = in_jam(3);
        let (audio, _asked, said) = Audio::watched();
        test.app.audio = audio;
        goes_behind(&mut test);
        let say = |test: &mut TestApp, event| {
            said.send(event).unwrap();
            test.frame(vec![]);
        };
        room_plays(&mut test, plays, 3);
        // the engine of a jam loads a song paused and starts it at the time of the room
        say(&mut test, engine_starts(3, false));
        assert!(told(&mut test).is_empty(), "it waits");
        say(&mut test, AudioEv::Paused(false));
        assert_eq!(told(&mut test), ["Song 3"]);
        say(&mut test, AudioEv::Paused(true));
        say(&mut test, AudioEv::Paused(false));
        assert!(told(&mut test).is_empty(), "the room paused it");
        say(&mut test, started(1));
        assert_eq!(told(&mut test), ["Song 1"], "without a gap");
    }

    /// In a jam that plays the third song, which has been told.
    fn jam_behind() -> (TestApp, impl FnMut(&mut TestApp, AudioEv)) {
        let (mut test, _ops) = in_jam(3);
        let (audio, _asked, said) = Audio::watched();
        test.app.audio = audio;
        goes_behind(&mut test);
        let say = move |test: &mut TestApp, event| {
            said.send(event).unwrap();
            (0..3).for_each(|_| drop(test.frame(vec![])));
        };
        room_plays(&mut test, plays, 3);
        say(&mut test, engine_starts(3, false));
        say(&mut test, AudioEv::Paused(false));
        assert_eq!(told(&mut test), ["Song 3"]);
        (test, say)
    }

    /// What the services hear from now on: the song that plays now, and those that were heard.
    fn services(test: &mut TestApp) -> impl Fn() -> Vec<(&'static str, u64)> {
        let (scrobbler, said) = Scrobbler::watched();
        (test.app.scrobbler, test.app.cfg.lastfm_session) = (scrobbler, "session".into());
        move || {
            said.try_iter()
                .filter_map(|cmd| match cmd {
                    ScrobbleCmd::NowPlaying(song) => Some(("now", song.id)),
                    ScrobbleCmd::Scrobble { song, .. } => Some(("heard", song.id)),
                    _ => None,
                })
                .collect()
        }
    }

    /// The engine loads what the jam has it load, and the room starts it.
    fn loads_and_plays(test: &mut TestApp, say: &mut impl FnMut(&mut TestApp, AudioEv)) {
        let id = test.app.loading.expect("a song to load");
        say(test, engine_starts(id, false));
        say(test, AudioEv::Paused(false));
    }

    #[test]
    fn a_jam_that_loads_a_song_again_tells_it_once() {
        let (mut test, mut say) = jam_behind();
        say(&mut test, AudioEv::BrokeOff { track_id: 3, at: 30.0, message: "Playback failed: gone".into(), is_saved: false, is_lost: true });
        loads_and_plays(&mut test, &mut say);
        assert!(told(&mut test).is_empty(), "a new stream for it");
        say(&mut test, started(3));
        assert_eq!(told(&mut test), ["Song 3"], "twice in the queue, without a gap");

        room_plays(&mut test, |entry, _| Play::Preparing { prep: 1, entry, pos: 0.0, play: true, ready: Default::default(), missing: Default::default(), since: 0 }, 3);
        loads_and_plays(&mut test, &mut say);
        assert_eq!(told(&mut test), ["Song 3"], "the room starts it anew");

        room_plays(&mut test, plays, 3);
        say(&mut test, AudioEv::Ended);
        loads_and_plays(&mut test, &mut say);
        assert_eq!(told(&mut test), ["Song 3"], "it is over and begins again");
    }

    #[test]
    fn a_listen_in_a_jam_goes_on_when_the_song_is_loaded_again() {
        let breaks = || AudioEv::BrokeOff { track_id: 3, at: 60.0, message: "Playback failed: gone".into(), is_saved: false, is_lost: true };
        for (what, event) in [("a break", breaks()), ("a failed output", AudioEv::OutputFailed)] {
            let (mut test, mut say) = jam_behind();
            let services = services(&mut test);
            let plays = |test: &mut TestApp, say: &mut dyn FnMut(&mut TestApp, AudioEv), from: u32, to: u32| {
                (from..=to).for_each(|at| say(test, AudioEv::Progress { position: at.into(), duration: 200.0 }));
            };
            plays(&mut test, &mut say, 0, 60);
            say(&mut test, event);
            output_is_due(&mut test);
            loads_and_plays(&mut test, &mut say);
            assert!(told(&mut test).is_empty(), "{what}");
            assert_eq!(services(), [], "{what}: now playing");
            plays(&mut test, &mut say, 60, 99);
            assert_eq!(services(), [], "{what}: not half of it yet");
            plays(&mut test, &mut say, 100, 101);
            assert_eq!(services(), [("heard", 3)], "{what}: both parts count");

            // once it has counted, it does not count again
            say(&mut test, breaks());
            loads_and_plays(&mut test, &mut say);
            plays(&mut test, &mut say, 60, 199);
            assert_eq!(services(), [], "{what}: twice");
        }
    }

    fn from_the_top(entry: EntryId, at: u64) -> Play {
        Play::Playing { entry, pos: 0.0, at }
    }

    fn hears_up_to(test: &mut TestApp, say: &mut impl FnMut(&mut TestApp, AudioEv), from: u32, to: u32) {
        (from..=to).for_each(|at| say(test, AudioEv::Progress { position: at.into(), duration: 200.0 }));
    }

    #[test]
    fn a_song_that_the_room_begins_again_without_sound_here_is_a_new_listen() {
        for is_output in [true, false] {
            let what = if is_output { "a failed output" } else { "another device" };
            let (mut test, mut say) = jam_behind();
            let services = services(&mut test);
            hears_up_to(&mut test, &mut say, 0, 101);
            assert_eq!(services(), [("heard", 3)]);
            if is_output {
                say(&mut test, AudioEv::OutputFailed);
                room_plays(&mut test, from_the_top, 3);
                output_is_due(&mut test);
            } else {
                // the other device's claim is not one that crossed this app's own
                test.app.claimed_at = None;
                test.events.send(Ev::PlaysElsewhere { device: None }).unwrap();
                test.frame(vec![]);
                assert!(!test.app.playing);
                room_plays(&mut test, from_the_top, 3);
                test.app.toggle_play();
                test.frame(vec![]);
            }
            loads_and_plays(&mut test, &mut say);
            assert_eq!((told(&mut test), services()), (vec!["Song 3".to_owned()], vec![("now", 3)]), "{what}");
            hears_up_to(&mut test, &mut say, 0, 101);
            assert_eq!(services(), [("heard", 3)], "{what}");
        }
    }

    #[test]
    fn a_room_update_that_does_not_begin_the_song_again_keeps_the_listen() {
        let (mut test, mut say) = jam_behind();
        let services = services(&mut test);
        // twice in the queue: the engine is at the second one before the room says so
        say(&mut test, started(3));
        let mut said = Play::Idle;
        room_plays(
            &mut test,
            |entry, at| {
                said = from_the_top(entry, at);
                said.clone()
            },
            3,
        );
        assert_eq!((told(&mut test), services()), (vec!["Song 3".to_owned()], vec![("now", 3)]));
        hears_up_to(&mut test, &mut say, 0, 60);

        say(&mut test, AudioEv::OutputFailed);
        room_plays(&mut test, |_, _| said, 3);
        room_plays(&mut test, |entry, _| Play::Paused { entry, pos: 60.0 }, 3);
        room_plays(&mut test, |entry, at| Play::Playing { entry, pos: 60.0, at }, 3);
        output_is_due(&mut test);
        loads_and_plays(&mut test, &mut say);
        assert_eq!((told(&mut test), services()), (vec![], vec![]));
        hears_up_to(&mut test, &mut say, 60, 101);
        assert_eq!(services(), [("heard", 3)], "both parts count");
    }

    #[test]
    fn a_song_that_comes_again_in_a_jam_is_a_new_listen() {
        let (mut test, mut say) = jam_behind();
        let services = services(&mut test);
        for song in [1, 3] {
            room_plays(&mut test, plays, song);
            loads_and_plays(&mut test, &mut say);
            assert_eq!((told(&mut test), services()), (vec![format!("Song {song}")], vec![("now", song.into())]));
        }
        // the one between cannot be played here
        room_plays(&mut test, plays, 1);
        test.events.send(Ev::StreamFailed { track_id: 1, message: "none".into(), is_lost: false }).unwrap();
        test.frame(vec![]);
        assert!(test.app.loading.is_none() && test.app.jam_has_failed());
        room_plays(&mut test, plays, 3);
        loads_and_plays(&mut test, &mut say);
        assert_eq!((told(&mut test), services()), (vec!["Song 3".to_owned()], vec![("now", 3)]));
    }

    #[test]
    fn a_jam_that_takes_over_the_song_does_not_tell_it_again() {
        assert!(told_by_a_jam_that_takes_up(|_| {}).is_empty());
        let loads_again = |app: &mut App| (app.loading, app.interrupted) = (Some(2), Some(2));
        assert!(told_by_a_jam_that_takes_up(loads_again).is_empty(), "after a break");
    }

    #[test]
    fn a_song_that_does_not_play_when_the_jam_opens_is_told() {
        assert_eq!(told_by_a_jam_that_takes_up(|app| app.loading = Some(2)), ["Song 2"], "it still loads");
        assert_eq!(told_by_a_jam_that_takes_up(|app| app.finished = true), ["Song 2"], "it is over");
    }

    /// What is told when a jam takes up the second song in its middle. The third one is told in any case.
    fn told_by_a_jam_that_takes_up(is_at: fn(&mut App)) -> Vec<String> {
        let mut test = TestApp::new(WINDOW);
        let (audio, _asked, said) = Audio::watched();
        test.app.audio = audio;
        goes_behind(&mut test);
        let mut say = move |test: &mut TestApp, event| {
            said.send(event).unwrap();
            test.frame(vec![]);
        };
        // the second song was heard here before the jam begins
        test.app.listen_begins();
        is_at(&mut test.app);
        let _ops = joins(&mut test, &[2, 3], None);
        let prepares = |entry, _| Play::Preparing { prep: 1, entry, pos: 100.0, play: true, ready: Default::default(), missing: Default::default(), since: 0 };
        room_plays(&mut test, prepares, 2);
        loads_and_plays(&mut test, &mut say);
        let taken_up = told(&mut test);
        room_plays(&mut test, plays, 3);
        loads_and_plays(&mut test, &mut say);
        assert_eq!(told(&mut test), ["Song 3"]);
        taken_up
    }

    #[test]
    fn the_message_has_title_artists_and_album() {
        let mut test = TestApp::new(WINDOW);
        goes_behind(&mut test);
        let mut both = song(3);
        both.artists = Some(vec![song(3).artist.unwrap(), song(2).artist.unwrap()]);
        let mut unnamed = song(3);
        unnamed.album.as_mut().unwrap().title.clear();
        let mut single = song(3);
        single.album = None;
        for track in [song(3), both, unnamed, single] {
            test.app.tell_song(&track);
        }
        let message = |body: &str| ("Song 3".to_owned(), body.to_owned());
        let wanted = ["Artist 3 – Album 3", "Artist 3, Artist 2 – Album 3", "Artist 3", "Artist 3"];
        assert_eq!(messages(&mut test), wanted.map(message));
    }

    #[test]
    fn the_switch_is_only_there_on_linux() {
        const TITLE: &str = "Show each new song";
        let mut test = TestApp::new(vec2(1440.0, 900.0));
        (test.app.settings_open, test.app.settings_tab) = (true, SettingsTab::System);
        test.frame(vec![]);
        let drawn = test.frame(vec![]);
        let count = usize::from(cfg!(target_os = "linux"));
        assert_eq!(drawn.texts(TITLE).len(), count);
        assert_eq!(drawn.texts("A message of the desktop with title and artist, while the window is not in front.").len(), count);
        if let Some(title) = drawn.texts(TITLE).first() {
            test.click(title.center());
            assert!(test.app.cfg.notify_songs);
        }
    }
}
