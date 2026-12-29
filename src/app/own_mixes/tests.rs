use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender};

use eframe::egui::{vec2, Event, Key, Modifiers};

use super::*;
use crate::app::pieces::waveform_tests::{answer, asked as waveforms_asked, pass, until_idle, wav};
use crate::app::test_app::{song, Drawn, TestApp};
use crate::app::LIKED_UUID;
use crate::audio::{test_server, Audio, AudioEv};
use crate::beat::{Grid, Shape};
use crate::config::StreamQuality;
use crate::discord::{Discord, DiscordCmd};
use crate::envelope::Envelope;
use crate::net::{Ev, Purpose};
use crate::scrobble::{ScrobbleCmd, Scrobbler};
use crate::theme::files::tests::Folder;
use crate::transition::own::Mixes;
use crate::transition::Kind;

/// 200 s long, 120 beats a minute.
fn shape() -> Shape {
    Shape { seconds: 200.0, sound_from: 0.0, loud_from: 16.0, loud_to: 190.0, grid: Some(Grid { beat: 0.5, first: 0.0, head: 3.0, tail: 3.0 }) }
}

/// Song 2 plays at 100 s, and "Morning" with 40 songs is open and mixed.
struct Desk {
    test: TestApp,
    asked: Receiver<AudioCmd>,
    said: Sender<AudioEv>,
    discord: Receiver<DiscordCmd>,
    scrobbles: Receiver<ScrobbleCmd>,
    folder: Folder,
}

impl Desk {
    fn new(name: &str) -> Self {
        let mut test = TestApp::new(vec2(1440.0, 900.0));
        let (audio, asked, said) = Audio::watched();
        let (discord, told) = Discord::watched();
        let (scrobbler, scrobbles) = Scrobbler::watched();
        (test.app.audio, test.app.discord, test.app.scrobbler) = (audio, discord, scrobbler);
        test.app.cfg.set_mixes("Morning", true);
        test.open_songs(40);
        let mut desk = Self { test, asked, said, discord: told, scrobbles, folder: Folder::new(&format!("own-mixes-{name}"), &[] as &[(&str, &str)]) };
        desk.read_again();
        desk
    }

    /// With both shapes and waveforms, and the editor for the songs 31 and 32.
    fn open(name: &str) -> Self {
        let mut desk = Self::new(name);
        for id in [31, 32] {
            desk.test.app.mixing.shape_arrived(id, Some(shape()));
            desk.test.app.envelopes.set_whole(id, Envelope::whole(vec![200; 20_000]).unwrap());
        }
        desk.edit();
        desk.requests();
        desk.commands();
        desk
    }

    fn file(&self) -> PathBuf {
        self.folder.0.join("mixes.json")
    }

    /// As after the next start.
    fn read_again(&mut self) {
        self.test.app.mixing.mixes = Some(Mixes::load_from(&self.file()));
    }

    fn edit(&mut self) {
        self.edit_in("Morning");
    }

    /// Until the window has its size.
    fn edit_in(&mut self, list: &str) {
        self.test.app.open_mix_editor(list, &song(31), &song(32));
        (0..10).for_each(|_| drop(self.frame()));
    }

    fn frame(&mut self) -> Drawn {
        self.test.frame(vec![])
    }

    fn say(&mut self, event: AudioEv) {
        self.said.send(event).unwrap();
        self.frame();
    }

    fn hear(&mut self, old: Option<f64>, new: Option<f64>) {
        self.say(AudioEv::Audition(Audition::At { old, new }));
    }

    fn over(&mut self, message: Option<&str>) {
        self.say(AudioEv::Audition(Audition::Over { message: message.map(str::to_owned) }));
    }

    fn answer(&mut self, event: Ev) {
        self.test.events.send(event).unwrap();
        self.frame();
    }

    fn stream(&mut self, track_id: u64) {
        self.answer(Ev::AuditionStream { track_id, info: StreamInfo::default() });
    }

    #[track_caller]
    fn click(&mut self, label: &str) {
        let place = *self.frame().texts(label).last().unwrap_or_else(|| panic!("there is no {label:?}"));
        self.test.click(place.center());
    }

    fn press(&mut self, key: Key) {
        self.test.frame(vec![Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE }]);
        self.frame();
    }

    /// What the engine was told about previews, and about anything else that would touch the sound.
    fn commands(&self) -> Vec<String> {
        let named = |cmd| match cmd {
            AudioCmd::Audition { old, new, mix } => Some(format!("audition {} {} {:?}", old.track.id, new.track.id, mix.kind)),
            AudioCmd::EndAudition => Some("end".into()),
            AudioCmd::Toggle => Some("toggle".into()),
            AudioCmd::Load { track, .. } => Some(format!("load {}", track.id)),
            AudioCmd::Pause | AudioCmd::Halt | AudioCmd::Seek(_) | AudioCmd::Stop => Some("another".into()),
            _ => None,
        };
        self.asked.try_iter().filter_map(named).collect()
    }

    /// The songs whose stream was asked for to listen.
    fn requests(&mut self) -> Vec<u64> {
        let commands = std::iter::from_fn(|| self.test.commands.try_recv().ok());
        commands.filter_map(|cmd| if let Cmd::ResolveAudition { track_id } = cmd { Some(track_id) } else { None }).collect()
    }

    /// Listens until the preview sounds.
    fn listens(name: &str) -> Self {
        let mut desk = Self::open(name);
        desk.click("Echo");
        desk.click("Listen");
        [31, 32].into_iter().for_each(|id| desk.stream(id));
        assert_eq!(desk.requests(), [31, 32]);
        assert_eq!(desk.commands(), ["audition 31 32 Echo"]);
        desk
    }

    fn editor(&self) -> &MixEditor {
        self.test.app.mix_editor.as_ref().expect("the editor is open")
    }

    fn draft(&self) -> Draft {
        self.editor().draft().expect("a draft")
    }

    /// The transitions in the file.
    fn kept(&mut self) -> Vec<Own> {
        self.test.app.mixing.save();
        let Ok(bytes) = std::fs::read(self.file()) else { return Vec::new() };
        let file: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        serde_json::from_value(file["transitions"].clone()).unwrap()
    }

    fn toast(&self) -> &str {
        self.test.app.toast.as_ref().map_or("", |(message, _)| message)
    }
}

#[test]
fn only_what_is_not_saved_is_asked_for() {
    let mut desk = Desk::open("saved");
    desk.test.app.downloads.save(&song(31), &wav());
    desk.click("Listen");
    assert_eq!(desk.requests(), [32]);
    assert!(desk.commands().is_empty() && desk.frame().contains("Stop"));
    let kind = desk.draft().mix.kind;
    desk.stream(7);
    assert!(desk.commands().is_empty(), "another song");
    desk.stream(32);
    assert_eq!(desk.commands(), [format!("audition 31 32 {kind:?}")]);
    (0..5).for_each(|_| drop(desk.frame()));
    assert!(desk.commands().is_empty() && desk.requests().is_empty());
}

#[test]
fn a_preview_reaches_nobody_but_the_ears() {
    let mut desk = Desk::open("silent");
    (desk.test.app.cfg.overlay_api, desk.test.app.cfg.overlay_port, desk.test.app.cfg.lastfm_session) = (true, 27238, "a session".into());
    desk.click("Listen");
    let app = |desk: &Desk| {
        let app = &desk.test.app;
        let queue: Vec<u64> = app.queue.iter().map(|song| song.id).collect();
        let playing = (app.current.as_ref().map(|song| song.id), app.position, app.duration, app.cfg.last_position, app.finished);
        (playing, (queue, app.queue_index, app.playing_from.clone()), (app.lyrics_rev, app.info_for), app.is_elsewhere, app.claimed_at)
    };
    let before = app(&desk);
    desk.discord.try_iter().for_each(drop);
    [31, 32].into_iter().for_each(|id| desk.stream(id));
    assert_eq!(app(&desk), before);
    assert_eq!(desk.discord.try_iter().count(), 0);

    // the engine pauses what played
    desk.say(AudioEv::Paused(true));
    desk.discord.try_iter().for_each(drop);
    assert!(desk.test.app.overlay.running(), "{:?}", desk.test.app.overlay.error);
    let (now, desktop, before) = (desk.test.app.overlay.told(), desk.test.app.system.playback(), app(&desk));
    assert_eq!((&now["track"]["id"], &now["playing"]), (&2.into(), &false.into()));
    let leave = desk.draft().mix.leave;
    for step in 0..40 {
        let at = f64::from(step);
        desk.hear(Some(leave - 8.0 + at), (step >= 8).then_some(at - 8.0));
    }
    assert_eq!(app(&desk), before);
    assert_eq!((desk.test.app.overlay.told(), desk.test.app.system.playback()), (now, desktop));
    assert_eq!((desk.discord.try_iter().count(), desk.scrobbles.try_iter().count()), (0, 0));
    assert!(desk.test.app.system.announced.is_empty());

    desk.over(None);
    assert_eq!(app(&desk), before);
    assert!(!desk.test.app.playing && desk.frame().contains("Listen"));
    assert!(desk.commands().iter().all(|cmd| cmd.starts_with("audition")));
    let claims = std::iter::from_fn(|| desk.test.commands.try_recv().ok()).filter(|cmd| matches!(cmd, Cmd::Claim | Cmd::DropClaim | Cmd::ResolveTrack { .. }));
    assert_eq!(claims.count(), 0);
}

#[test]
fn a_change_ends_what_is_heard() {
    let mut desk = Desk::listens("change");
    let leave = desk.draft().mix.leave;
    desk.hear(Some(leave - 5.0), None);
    assert!(desk.frame().contains("Stop"));
    desk.click("Rise");
    assert_eq!(desk.commands(), ["end"]);
    let drawn = desk.frame();
    assert!(drawn.contains("Listen") && !drawn.contains("Stop"));
    // a report from before the engine heard of it
    desk.hear(Some(leave - 4.0), None);
    assert!(!desk.frame().contains("Stop"));

    // the engine gets no other one before it has said that this one is over
    desk.click("Listen");
    assert!(desk.commands().is_empty() && desk.requests().is_empty());
    assert!(desk.frame().contains("Stop"));
    desk.over(None);
    assert_eq!(desk.requests(), [31, 32]);
    [31, 32].into_iter().for_each(|id| desk.stream(id));
    assert_eq!(desk.commands(), ["audition 31 32 Rise"]);
    desk.click("Stop");
    desk.over(None);
    assert_eq!(desk.commands(), ["end"]);
    assert!(desk.test.app.listening.is_none() && desk.requests().is_empty());
}

#[test]
fn closing_ends_what_is_heard() {
    type Way = (&'static str, fn(&mut Desk));
    let ways: [Way; 4] = [
        ("done", |desk| desk.click("Done")),
        ("escape", |desk| desk.press(Key::Escape)),
        ("a jam", |desk| {
            desk.test.app.join_silent_jam();
            desk.frame();
        }),
        ("another pair", |desk| desk.test.app.open_mix_editor("Morning", &song(5), &song(6))),
    ];
    for (what, close) in ways {
        let mut desk = Desk::listens("closing");
        close(&mut desk);
        assert_eq!(desk.commands().iter().filter(|cmd| *cmd == "end").count(), 1, "{what}");
        desk.over(None);
        assert!(desk.test.app.listening.is_none(), "{what}");
    }

    // nothing sounds yet: there is nothing to end
    let mut desk = Desk::open("closing");
    desk.click("Listen");
    desk.click("Done");
    [31, 32].into_iter().for_each(|id| desk.stream(id));
    assert!(desk.commands().is_empty() && desk.test.app.listening.is_none());
}

#[test]
fn a_seek_around_a_preview_leaves_the_song_paused() {
    let answer = |position| AudioEv::Progress { position, duration: 200.0 };
    // the user is faster than the engine's word that the song is paused
    let mut desk = Desk::listens("seek");
    desk.test.app.seek(50.0);
    for event in [AudioEv::Paused(true), AudioEv::Audition(Audition::Over { message: None }), answer(50.0)] {
        desk.say(event);
    }
    assert_eq!((desk.test.app.playing, desk.test.app.position), (false, 50.0));

    // right after it
    desk.test.app.seek(60.0);
    desk.say(answer(60.0));
    assert_eq!((desk.test.app.playing, desk.test.app.position), (false, 60.0));
    assert!(!desk.test.app.system.playback().is_some_and(|(is_playing, _)| is_playing));
}

#[test]
fn a_song_on_its_way_waits_for_the_user() {
    let mut desk = Desk::open("loading");
    (desk.test.app.loading, desk.test.app.autoplay, desk.test.app.playing) = (Some(2), true, true);
    desk.click("Listen");
    [31, 32].into_iter().for_each(|id| desk.stream(id));
    // its load would take the sound from the preview
    assert!(desk.commands().is_empty());
    assert!(!desk.test.app.autoplay && !desk.test.app.playing);
    desk.test.app.loading = None;
    desk.frame();
    assert_eq!(desk.commands().len(), 1);
}

#[test]
fn it_says_why_there_is_nothing_to_hear() {
    let mut desk = Desk::open("reasons");
    desk.test.app.offline = true;
    assert!(desk.frame().contains(OFFLINE));
    desk.press(Key::Space);
    assert_eq!(desk.toast(), OFFLINE);
    desk.click("Listen");
    assert!(desk.requests().is_empty() && desk.test.app.listening.is_none());
    [31, 32].into_iter().for_each(|id| desk.test.app.downloads.save(&song(id), &wav()));
    desk.test.app.toast = None;
    assert!(!desk.frame().contains(OFFLINE));
    desk.click("Listen");
    assert_eq!(desk.commands().len(), 1);

    let mut desk = Desk::open("reasons");
    desk.test.app.join_silent_jam();
    assert!(desk.frame().contains(IN_A_JAM));

    let mut desk = Desk::open("reasons");
    desk.click("Listen");
    desk.answer(Ev::AuditionFailed { track_id: 31, message: "409".into(), is_elsewhere: true });
    assert_eq!(desk.toast(), ELSEWHERE);
    assert!(!desk.test.app.is_elsewhere && desk.frame().contains("Listen"));
    // the other answer is too late
    desk.stream(32);
    assert!(desk.commands().is_empty());

    let mut desk = Desk::listens("reasons");
    desk.test.app.net.know_stream(31);
    desk.over(Some("The stream could not be read."));
    assert_eq!(desk.toast(), "The stream could not be read.");
    assert!(desk.frame().contains("Listen"));
}

#[test]
fn a_changed_transition_is_there_the_next_time() {
    type Way = (&'static str, fn(&mut Desk));
    let ways: [Way; 5] = [
        ("done", |desk| desk.click("Done")),
        ("escape", |desk| desk.press(Key::Escape)),
        ("another pair", |desk| desk.test.app.open_mix_editor("Morning", &song(5), &song(6))),
        ("the app ends", |desk| desk.test.app.finish()),
        ("signing out", |desk| desk.test.app.logout()),
    ];
    for (what, close) in ways {
        let mut desk = Desk::open("kept");
        assert!(desk.draft().is_auto);
        desk.click("Echo");
        let draft = desk.draft();
        assert!(draft.mix.kind == Kind::Echo && desk.kept().is_empty(), "{what}");
        close(&mut desk);
        let kept = desk.kept();
        assert_eq!(kept.len(), 1, "{what}");
        assert_eq!((kept[0].list.as_str(), kept[0].old, kept[0].new, kept[0].mix), ("Morning", 31, 32, draft.mix), "{what}");
        assert_eq!((kept[0].old_seconds, kept[0].new_seconds), (200.0, 200.0), "{what}");
        if what == "done" {
            desk.read_again();
            desk.edit();
            assert_eq!(desk.draft(), draft);
            let revision = desk.test.app.mixing.mixes().revision();
            desk.click("Done");
            assert_eq!(desk.test.app.mixing.mixes().revision(), revision, "nothing was changed");
        }
    }
}

#[test]
fn an_automatic_transition_is_not_kept() {
    let mut desk = Desk::open("automatic");
    desk.click("Done");
    assert!(desk.kept().is_empty() && !desk.file().exists());

    desk.edit();
    desk.click("Echo");
    desk.click("Done");
    desk.edit();
    desk.click("Back to automatic");
    assert!(desk.draft().is_auto && desk.kept().is_empty());
    desk.click("Done");
    assert!(desk.test.app.mix_editor.is_none() && desk.kept().is_empty());

    // the same with the first of the kinds
    desk.edit();
    desk.click("Echo");
    desk.click("Done");
    assert_eq!(desk.kept().len(), 1);
    desk.edit();
    desk.click("Auto");
    desk.click("Done");
    assert!(desk.kept().is_empty());
}

#[test]
fn a_transition_for_songs_of_other_lengths_stays_until_it_is_replaced() {
    let mut desk = Desk::open("lengths");
    desk.click("Echo");
    desk.click("Done");
    desk.test.app.mixing.shape_arrived(32, Some(Shape { seconds: 203.0, ..shape() }));
    desk.edit();
    assert!(desk.draft().is_auto && desk.toast().contains("another length"));
    desk.click("Done");
    assert_eq!(desk.kept().len(), 1);
    desk.edit();
    desk.click("Fade");
    desk.click("Done");
    let kept = desk.kept();
    assert_eq!((kept.len(), kept[0].mix.kind, kept[0].new_seconds), (1, Kind::Fade, 203.0));
}

#[test]
fn a_first_beat_is_put_right() {
    let mut desk = Desk::open("first-beat");
    let first = |desk: &Desk, song| desk.test.app.mixing.shape(song).unwrap().grid.unwrap().first;
    desk.click("First beat");
    assert_eq!((first(&desk, 31), first(&desk, 32)), (0.0, 0.5));
    assert!(desk.test.app.mix_editor.is_some());
    // four of them are a bar
    for expected in [1.0, 1.5, 0.0, 0.5] {
        desk.click("First beat");
        assert_eq!(first(&desk, 32), expected);
    }
    desk.test.app.mixing.save();
    desk.read_again();
    assert_eq!(first(&desk, 32), 0.5);

    // the keys of the next frame are read before the window is drawn
    desk.frame();
    desk.test.app.move_first_beat(Deck::New);
    assert_eq!(desk.editor().grid(Deck::New).unwrap().first, 1.0);
}

#[test]
fn a_deleted_playlist_takes_its_transitions_along() {
    let mut desk = Desk::open("deleted");
    desk.click("Echo");
    desk.click("Done");
    for list in ["Evening", "liked:7"] {
        let own = Own { list: list.into(), ..desk.kept()[0].clone() };
        desk.test.app.mixing.mixes().put(own);
    }
    desk.edit();
    desk.click("Rise");
    desk.answer(Ev::Deleted { uuid: "Morning".into() });
    assert!(desk.test.app.mix_editor.is_none());
    let lists: Vec<String> = desk.kept().into_iter().map(|own| own.list).collect();
    assert_eq!(lists, ["Evening", "liked:7"]);

    let before = std::fs::read(desk.file()).unwrap();
    desk.test.app.logout();
    desk.frame();
    desk.test.app.mixing.save();
    assert_eq!(std::fs::read(desk.file()).unwrap(), before);
}

#[test]
fn the_liked_songs_are_kept_for_their_account() {
    let mut desk = Desk::open("liked");
    desk.test.app.cfg.user_id = Some(7);
    desk.edit_in(LIKED_UUID);
    desk.click("Echo");
    desk.click("Done");
    assert_eq!(desk.kept()[0].list, "liked:7");
    desk.test.app.cfg.user_id = Some(8);
    desk.edit_in(LIKED_UUID);
    assert!(desk.draft().is_auto);
}

#[test]
fn a_file_that_cannot_be_read_is_told_of() {
    let mut desk = Desk::open("told");
    assert_eq!(desk.toast(), "");
    desk.test.app.mixing.mixes = Some(Mixes::default());
    desk.edit();
    assert_eq!(desk.toast(), NOT_KEPT);
}

#[test]
fn the_editor_loads_both_songs() {
    type Case = (&'static str, fn(&mut App));
    let cases: [Case; 3] = [
        ("while another song plays", |_| ()),
        ("with Data saver", |app| app.cfg.stream_quality = StreamQuality::Low),
        ("with nothing playing", |app| (app.current, app.playing, app.queue) = (None, false, Vec::new())),
    ];
    for (what, change) in cases {
        let short = |id| Track { duration: 3, ..song(id) };
        let (url, _) = test_server(std::sync::Arc::new(wav()), true);
        let mut desk = Desk::new("loader");
        change(&mut desk.test.app);
        desk.frame();
        waveforms_asked(&mut desk.test);
        desk.test.app.open_mix_editor("Morning", &short(31), &short(32));
        for id in [31, 32] {
            desk.frame();
            assert_eq!(waveforms_asked(&mut desk.test), [id], "{what}");
            answer(&mut desk.test, id, &url);
            until_idle(&mut desk.test);
            assert!(desk.test.app.envelopes.has_whole(id), "{what}");
        }
        pass(&mut desk.test, 3600.0);
        let more = waveforms_asked(&mut desk.test);
        assert!(!more.contains(&31) && !more.contains(&32), "{what}: {more:?}");
    }

    let mut desk = Desk::open("loader");
    pass(&mut desk.test, 60.0);
    assert!(waveforms_asked(&mut desk.test).iter().all(|id| ![31, 32].contains(id)), "it has both");
}

#[test]
fn a_song_that_cannot_be_loaded_is_told_of() {
    let mut desk = Desk::new("failed");
    desk.edit();
    assert_eq!(waveforms_asked(&mut desk.test), [31]);
    desk.answer(Ev::EnvelopeFailed { track_id: 31, is_refused: false, is_lost: false });
    let drawn = desk.frame();
    assert_eq!(drawn.texts(NOT_LOADED).len(), 1);
    // the other one is loaded all the same
    assert_eq!(waveforms_asked(&mut desk.test), [32]);
    desk.click("Done");
    assert!(desk.test.app.mix_editor.is_none() && desk.kept().is_empty());

    // offline only what is saved can come
    let mut desk = Desk::new("failed");
    desk.test.app.offline = true;
    desk.edit();
    assert_eq!(desk.frame().texts(NOT_LOADED).len(), 2);
    assert!(waveforms_asked(&mut desk.test).is_empty());

    let mut desk = Desk::new("failed");
    desk.edit();
    waveforms_asked(&mut desk.test);
    desk.answer(Ev::NoRight { track_id: 31, purpose: Purpose::Waveform });
    assert_eq!(desk.frame().texts(ELSEWHERE).len(), 2);
    pass(&mut desk.test, 60.0);
    assert!(waveforms_asked(&mut desk.test).is_empty());
    desk.test.app.is_elsewhere = false;
    desk.frame();
    assert_eq!(waveforms_asked(&mut desk.test), [31]);
}

#[test]
fn a_draft_of_ones_own_is_what_plays() {
    let mut desk = Desk::open("plays");
    let app = &mut desk.test.app;
    (app.queue, app.queue_index, app.current, app.playing_from) = (vec![song(31), song(32)], 0, Some(song(31)), Some("Morning".into()));
    app.preload = None;
    desk.click("Echo");
    let leave = desk.draft().mix.leave;
    desk.click("Done");
    desk.frame();
    desk.answer(Ev::Stream { track_id: 32, info: StreamInfo::default(), preload: true });
    let told = desk.asked.try_iter().find_map(|cmd| if let AudioCmd::Preload { track, follow, .. } = cmd { Some((track.id, follow)) } else { None });
    let Some((32, crate::transition::Follow::Mix(mix))) = told else { panic!("a mix into song 32") };
    assert_eq!((mix.kind, mix.leave), (Kind::Echo, leave));
}
