use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender};
use std::time::{Duration, Instant};

use eframe::egui::{vec2, Event, Key, Modifiers};

use super::*;
use crate::app::pieces::started;
use crate::app::pieces::waveform_tests::{answer, asked as waveforms_asked, pass, until_idle, wav};
use crate::app::sleep::Sleep;
use crate::app::test_app::{song, Drawn, TestApp};
use crate::app::LIKED_UUID;
use crate::audio::{test_server, Audio, AudioEv};
use crate::beat::{Grid, Shape};
use crate::config::StreamQuality;
use crate::discord::{Discord, DiscordCmd};
use crate::envelope::Envelope;
use crate::model::Lyrics;
use crate::net::{Ev, Purpose};
use crate::scrobble::{ScrobbleCmd, Scrobbler};
use crate::system::SysEvent;
use crate::theme::files::tests::Folder;
use crate::transition::own::Mixes;
use crate::transition::{Follow, Kind};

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

    /// Until the file has that many, without a save that would hide a write left out.
    #[track_caller]
    fn waits_for(&self, key: &str, count: usize) {
        let read = || serde_json::from_slice::<serde_json::Value>(&std::fs::read(self.file()).ok()?).ok()?[key].as_array().map(Vec::len);
        let deadline = Instant::now() + Duration::from_secs(10);
        while read() != Some(count) {
            assert!(Instant::now() < deadline, "{key}: {:?} and not {count}", read());
            std::thread::sleep(Duration::from_millis(2));
        }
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
fn a_sleep_timer_leaves_a_preview_alone() {
    let mut desk = Desk::listens("sleep");
    desk.hear(Some(180.0), None);
    let now = Instant::now();
    desk.test.app.set_sleep(Some(Sleep::At(now)));
    desk.test.app.look_at_sleep(now);
    assert!(desk.asked.try_iter().next().is_none(), "the song beside it is paused already");
    assert_eq!((desk.test.app.sleep, desk.test.app.fades_to_sleep), (None, false));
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
    let claims = std::iter::from_fn(|| desk.test.commands.try_recv().ok()).filter(|cmd| matches!(cmd, Cmd::Claim | Cmd::ResolveTrack { .. }));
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

type Way = (&'static str, fn(&mut Desk));

fn from_desktop(desk: &mut Desk, event: SysEvent) {
    desk.test.app.system.ask(event);
    desk.frame();
}

#[test]
fn the_user_comes_before_a_listen_that_waits_for_its_streams() {
    let ways: [Way; 14] = [
        ("play or pause", |desk| desk.test.app.toggle_play()),
        ("a seek", |desk| desk.test.app.seek(50.0)),
        ("next", |desk| desk.test.app.advance(false)),
        ("previous", |desk| desk.test.app.previous()),
        ("another song", |desk| desk.test.app.play_tracks(vec![song(8), song(9)], 1, None)),
        ("a song of the queue", |desk| desk.test.app.queue_jump(2)),
        ("undoing another queue", |desk| {
            desk.test.app.keep_replaced(&[song(8)], false);
            assert!(desk.test.app.undo_queue());
        }),
        ("play from the desktop", |desk| from_desktop(desk, SysEvent::Play)),
        ("pause from the desktop", |desk| from_desktop(desk, SysEvent::Pause)),
        ("stop from the desktop", |desk| from_desktop(desk, SysEvent::Stop)),
        ("a media key", |desk| from_desktop(desk, SysEvent::Toggle)),
        ("a seek from the desktop", |desk| from_desktop(desk, SysEvent::SeekTo(50.0))),
        ("another start of the app", |desk| desk.test.app.ipc_message("play-pause")),
        ("next at the end of the queue", |desk| {
            desk.test.app.queue.truncate(desk.test.app.queue_index + 1);
            desk.test.app.advance(false);
        }),
    ];
    for (what, act) in ways {
        for playing in [false, true] {
            let mut desk = Desk::open("first");
            desk.test.app.playing = playing;
            desk.click("Listen");
            assert!(desk.test.app.listening.is_some());
            act(&mut desk);
            assert!(desk.test.app.listening.is_none(), "{what}, playing: {playing}");
            assert!(desk.frame().contains("Listen"), "{what}, playing: {playing}");
            [31, 32].into_iter().for_each(|id| desk.stream(id));
            desk.test.app.loading = None;
            desk.frame();
            assert!(!desk.commands().iter().any(|cmd| cmd.starts_with("audition")), "{what}, playing: {playing}");
        }
    }

    // the same while the last preview still ends
    let mut desk = Desk::listens("first");
    desk.click("Stop");
    desk.click("Listen");
    desk.test.app.toggle_play();
    desk.over(None);
    assert!(desk.test.app.listening.is_none() && desk.requests().is_empty());
}

#[test]
fn a_song_that_begins_by_itself_waits_for_the_preview() {
    // the engine has the next one already
    let mut desk = Desk::open("itself");
    desk.click("Listen");
    desk.say(started(3));
    assert_eq!(desk.test.app.current.as_ref().map(|song| song.id), Some(3));
    [31, 32].into_iter().for_each(|id| desk.stream(id));
    assert_eq!(desk.commands().len(), 1);

    // it has to be loaded
    let mut desk = Desk::open("itself");
    desk.click("Listen");
    desk.say(AudioEv::Ended);
    assert_eq!((desk.test.app.loading, desk.test.app.playing), (Some(3), false));
    desk.commands();
    desk.discord.try_iter().for_each(drop);
    [31, 32].into_iter().for_each(|id| desk.stream(id));
    assert!(desk.commands().is_empty());
    desk.answer(Ev::Stream { track_id: 3, info: StreamInfo::default(), preload: false });
    let loads: Vec<(u64, bool)> = desk.asked.try_iter().filter_map(|cmd| if let AudioCmd::Load { track, play, .. } = cmd { Some((track.id, play)) } else { None }).collect();
    assert_eq!(loads, [(3, false)]);
    let mut begins = started(3);
    if let AudioEv::Started { auto, playing, .. } = &mut begins {
        (*auto, *playing) = (false, false);
    }
    desk.say(begins);
    let commands = desk.commands();
    assert!(commands.len() == 1 && commands[0].starts_with("audition"), "{commands:?}");
    assert!(!desk.discord.try_iter().any(|cmd| matches!(cmd, DiscordCmd::SetPlaying { playing: true, .. })));
    assert_eq!(desk.scrobbles.try_iter().count(), 0);
}

#[test]
fn songs_for_an_empty_queue_do_not_cut_a_preview_off() {
    let mut desk = Desk::listens("radio");
    let app = &mut desk.test.app;
    app.queue.truncate(app.queue_index + 1);
    (app.radio_for, app.finished, app.resume) = (Some(2), true, None);
    let count = app.queue.len();
    desk.answer(Ev::Radio { track_id: 2, tracks: vec![song(50)] });
    assert_eq!(desk.test.app.queue.len(), count + 1);
    assert!(desk.commands().is_empty() && desk.test.app.is_listening());
}

#[test]
fn quiet_is_quiet_while_a_preview_sounds() {
    let before: [Way; 3] = [
        ("the engine is still to say that the song is paused", |_| ()),
        ("a report from before", |desk| desk.say(AudioEv::Progress { position: 100.2, duration: 200.0 })),
        ("it has said so", |desk| desk.say(AudioEv::Paused(true))),
    ];
    for (when, happens) in before {
        for (event, expected) in [(SysEvent::Pause, &["end"][..]), (SysEvent::Stop, &["end"]), (SysEvent::Play, &["end", "toggle"]), (SysEvent::Toggle, &["end", "toggle"])] {
            let what = format!("{event:?}, {when}");
            let mut desk = Desk::listens("quiet");
            happens(&mut desk);
            assert!(!desk.test.app.playing, "{what}");
            from_desktop(&mut desk, event);
            assert_eq!(desk.commands(), expected, "{what}");
            desk.over(None);
            assert!(!desk.test.app.playing && desk.test.app.listening.is_none(), "{what}");
        }
    }

    // no song of the user's is there
    let mut desk = Desk::listens("quiet");
    (desk.test.app.current, desk.test.app.playing) = (None, false);
    desk.test.app.queue.clear();
    from_desktop(&mut desk, SysEvent::Toggle);
    assert_eq!(desk.commands(), ["end"]);

    // nothing follows, so nothing else would end it
    let mut desk = Desk::listens("quiet");
    desk.test.app.queue.truncate(desk.test.app.queue_index + 1);
    from_desktop(&mut desk, SysEvent::Next);
    assert_eq!(desk.commands(), ["end"]);
}

#[test]
fn lyrics_that_arrive_do_not_end_a_preview() {
    for sounds in [false, true] {
        let mut desk = Desk::open("lyrics");
        let before = desk.draft();
        assert!(before.is_auto);
        desk.click("Listen");
        if sounds {
            [31, 32].into_iter().for_each(|id| desk.stream(id));
        }
        desk.commands();
        let synced = (0..95).map(|line| (5.0 + 2.0 * f64::from(line), "la la la".to_owned())).collect();
        desk.answer(Ev::Lyrics { track_id: 31, lyrics: Some(Lyrics { plain: String::new(), synced, word_times: Vec::new() }) });
        desk.frame();
        assert!(desk.draft() == before && desk.test.app.listening.is_some(), "sounds: {sounds}");
        if !sounds {
            [31, 32].into_iter().for_each(|id| desk.stream(id));
            assert_eq!(desk.commands().len(), 1);
        }
        assert!(desk.commands().is_empty(), "sounds: {sounds}");
        desk.over(None);
        desk.frame();
        assert!(desk.draft() != before, "it learns them afterwards");
    }

    // what the user changes still counts at once
    let mut desk = Desk::listens("lyrics");
    desk.click("Auto");
    desk.over(None);
    desk.click("Listen");
    [31, 32].into_iter().for_each(|id| desk.stream(id));
    desk.commands();
    desk.click("First beat");
    assert_eq!(desk.commands(), ["end"]);
}

#[test]
fn another_device_plays_on() {
    let mut desk = Desk::open("elsewhere");
    desk.test.app.is_elsewhere = true;
    [31, 32].into_iter().for_each(|id| desk.test.app.net.know_stream(id));
    assert!(desk.frame().contains(ELSEWHERE));
    desk.press(Key::Space);
    assert_eq!(desk.toast(), ELSEWHERE);
    assert!(desk.requests().is_empty() && desk.test.app.listening.is_none());

    // what is on disk needs nobody's leave
    let save = |desk: &mut Desk| [31, 32].into_iter().for_each(|id| desk.test.app.downloads.save(&song(id), &wav()));
    save(&mut desk);
    desk.test.app.toast = None;
    assert!(!desk.frame().contains(ELSEWHERE));
    desk.click("Listen");
    assert_eq!(desk.commands().len(), 1);

    let takes_over = |desk: &mut Desk| desk.answer(Ev::PlaysElsewhere { device: Some("phone".into()) });
    let mut desk = Desk::listens("elsewhere");
    desk.say(AudioEv::Paused(true));
    takes_over(&mut desk);
    assert_eq!(desk.commands(), ["end"]);
    assert_eq!(desk.toast(), ELSEWHERE);
    desk.over(None);
    assert!(desk.test.app.listening.is_none() && !desk.test.app.playing);

    let mut desk = Desk::open("elsewhere");
    desk.click("Listen");
    takes_over(&mut desk);
    [31, 32].into_iter().for_each(|id| desk.stream(id));
    assert!(desk.test.app.listening.is_none() && !desk.commands().iter().any(|cmd| cmd.starts_with("audition")));

    let mut desk = Desk::open("elsewhere");
    save(&mut desk);
    desk.click("Listen");
    desk.say(AudioEv::Paused(true));
    desk.commands();
    takes_over(&mut desk);
    assert!(desk.commands().is_empty() && desk.test.app.listening.is_some());
}

#[test]
fn a_claim_that_waits_goes_with_the_music() {
    let dropped = |desk: &mut Desk| std::iter::from_fn(|| desk.test.commands.try_recv().ok()).filter(|cmd| matches!(cmd, Cmd::DropClaim)).count();
    let mut desk = Desk::open("claim");
    desk.click("Listen");
    assert_eq!(dropped(&mut desk), 0, "the music still plays");
    [31, 32].into_iter().for_each(|id| desk.stream(id));
    assert_eq!(dropped(&mut desk), 1);

    let mut desk = Desk::open("claim");
    (desk.test.app.loading, desk.test.app.autoplay, desk.test.app.playing) = (Some(2), true, true);
    desk.click("Listen");
    assert_eq!(dropped(&mut desk), 1);
}

#[test]
fn it_can_be_stopped_when_the_connection_goes() {
    let mut desk = Desk::listens("offline");
    desk.test.app.offline = true;
    desk.click("Stop");
    assert_eq!(desk.commands(), ["end"]);
}

/// Song 31 plays, and the engine knows the transition of the user's own into song 32.
fn plays_ones_own(name: &str) -> (Desk, Mix) {
    let mut desk = Desk::open(name);
    let app = &mut desk.test.app;
    (app.queue, app.queue_index, app.current, app.playing_from) = (vec![song(31), song(32)], 0, Some(song(31)), Some("Morning".into()));
    app.preload = None;
    desk.click("Echo");
    let mix = desk.draft().mix;
    desk.click("Done");
    desk.frame();
    desk.answer(Ev::Stream { track_id: 32, info: StreamInfo::default(), preload: true });
    desk.frame();
    desk.requests();
    desk.commands();
    (desk, mix)
}

/// How the engine is to go on to the next song, if it was told anew.
fn told_anew(desk: &Desk) -> Vec<Follow> {
    desk.asked.try_iter().filter_map(|cmd| if let AudioCmd::Refollow { follow, .. } = cmd { Some(follow) } else { None }).collect()
}

#[test]
fn the_engine_hears_of_the_mix_again_after_each_change() {
    let (mut desk, mix) = plays_ones_own("sought");
    desk.edit();
    desk.click("Listen");
    desk.stream(31);
    assert!(told_anew(&desk).is_empty());
    desk.stream(32);
    assert!(told_anew(&desk) == [Follow::Mix(mix)], "it has put the song aside");
    desk.frame();
    assert!(told_anew(&desk).is_empty());
    desk.over(None);
    assert!(told_anew(&desk) == [Follow::Mix(mix)], "it has loaded the song again");
}

#[test]
fn a_transition_counts_only_in_its_list() {
    let (mut desk, mix) = plays_ones_own("list");
    // else the choice waits for them, and is made anew when they come
    for track_id in [31, 32] {
        desk.answer(Ev::Lyrics { track_id, lyrics: Some(Lyrics::default()) });
    }
    assert!(told_anew(&desk).is_empty());
    desk.test.app.cfg.set_mixes("Evening", true);
    desk.test.app.playing_from = Some("Evening".into());
    desk.frame();
    let told = told_anew(&desk);
    assert!(told.len() == 1 && told[0] != Follow::Mix(mix));
}

/// What the engine is told when `new` follows on `old` in "Morning".
fn follows(desk: &mut Desk, old: &Track, new: &Track) -> Follow {
    let app = &mut desk.test.app;
    (app.queue, app.queue_index, app.current, app.playing_from) = (vec![old.clone(), new.clone()], 0, Some(old.clone()), Some("Morning".into()));
    (app.preload, app.position) = (None, 100.0);
    desk.frame();
    desk.asked.try_iter().for_each(drop);
    desk.answer(Ev::Stream { track_id: new.id, info: StreamInfo::default(), preload: true });
    let told = desk.asked.try_iter().find_map(|cmd| if let AudioCmd::Preload { follow, .. } = cmd { Some(follow) } else { None });
    told.expect("the engine gets the next song")
}

#[test]
fn the_automatic_transition_is_what_the_list_plays() {
    type Case = (&'static str, fn(&mut [Track; 2], &mut [Shape; 2]), f32, Option<(&'static str, Follow)>);
    let on_album: fn(&mut [Track; 2], &mut [Shape; 2]) = |songs, _| {
        for (song, number) in songs.iter_mut().zip(7..) {
            song.album.as_mut().unwrap().id = 5;
            song.track_number = Some(number);
        }
    };
    let short: fn(&mut [Track; 2], &mut [Shape; 2]) = |songs, shapes| {
        songs[1].duration = 50;
        (shapes[1].seconds, shapes[1].loud_to) = (50.0, 45.0);
    };
    let cases: [Case; 4] = [
        ("two songs", |_, _| (), 6.0, None),
        ("an album", on_album, 6.0, Some(("These songs follow each other on the album, so they play without a gap.", Follow::Gapless))),
        ("a short song", short, 6.0, Some(("One of these songs is shorter than a minute, so they get the crossfade from the settings.", Follow::AsSet))),
        ("a short song without a crossfade", short, 0.0, Some(("One of these songs is shorter than a minute, so they play without a gap.", Follow::AsSet))),
    ];
    for (what, change, crossfade, alone) in cases {
        // a writer may still be busy in the folder of the last one
        let mut desk = Desk::new(&format!("as-played-{}", what.replace(' ', "-")));
        desk.test.app.cfg.crossfade_secs = crossfade;
        let (mut songs, mut shapes) = ([song(31), song(32)], [shape(); 2]);
        change(&mut songs, &mut shapes);
        for (song, shape) in songs.iter().zip(shapes) {
            desk.test.app.mixing.shape_arrived(song.id, Some(shape));
            desk.test.app.envelopes.set_whole(song.id, Envelope::whole(vec![200; 20_000]).unwrap());
        }
        let [old, new] = songs;
        let open = |desk: &mut Desk| {
            desk.test.app.open_mix_editor("Morning", &old, &new);
            for track_id in [31, 32] {
                desk.answer(Ev::Lyrics { track_id, lyrics: Some(Lyrics::default()) });
            }
            (0..10).for_each(|_| drop(desk.frame()));
            desk.requests();
            desk.commands();
        };
        open(&mut desk);
        assert!(desk.draft().is_auto, "{what}");
        let Some((why, expected)) = alone else {
            let mix = desk.draft().mix;
            desk.click("Done");
            assert!(follows(&mut desk, &old, &new) == Follow::Mix(mix), "{what}");
            continue;
        };
        assert!(desk.frame().contains(why), "{what}");
        assert!(desk.frame().containing("Oxytide chose").is_empty(), "{what}");
        desk.test.app.toast = None;
        desk.press(Key::Space);
        assert_eq!(desk.toast(), why, "{what}");
        desk.click("Listen");
        assert!(desk.requests().is_empty() && desk.test.app.listening.is_none(), "{what}");
        desk.click("Done");
        assert!(desk.kept().is_empty() && follows(&mut desk, &old, &new) == expected, "{what}");

        // by hand it is possible, and played
        desk.test.app.toast = None;
        open(&mut desk);
        desk.click("Fade");
        assert!(!desk.frame().contains(why), "{what}");
        let mix = desk.draft().mix;
        desk.click("Listen");
        [31, 32].into_iter().for_each(|id| desk.stream(id));
        assert_eq!(desk.commands(), ["audition 31 32 Fade"], "{what}");
        // back to what is not a transition
        desk.click("Auto");
        assert_eq!(desk.commands(), ["end"], "{what}");
        desk.over(None);
        // also from the very transition that Oxytide would make, which looks the same to the engine
        let hidden = desk.draft().mix;
        desk.click(&format!("{:?}", hidden.kind));
        assert!(!desk.draft().is_auto && desk.draft().mix == hidden, "{what}");
        desk.click("Listen");
        [31, 32].into_iter().for_each(|id| desk.stream(id));
        assert_eq!(desk.commands().len(), 1, "{what}");
        desk.click("Auto");
        assert_eq!(desk.commands(), ["end"], "{what}");
        desk.over(None);
        desk.click("Fade");
        desk.click("Done");
        assert!(follows(&mut desk, &old, &new) == Follow::Mix(mix), "{what}");
    }
}

#[test]
fn a_transition_has_to_lie_in_the_songs_of_today() {
    let (old, new) = (song(31), song(32));
    // a song that was 200 s long, and lasts 198.6 s now
    for (leave, length, is_played) in [(150.0, 8.0, true), (189.0, 10.5, true), (190.0, 9.9, false), (198.7, 0.0, false)] {
        let mut desk = Desk::open(&format!("today-{leave}"));
        desk.click("Echo");
        let mix = Mix { leave, length, ..desk.draft().mix };
        desk.click("Done");
        desk.test.app.mixing.shape_arrived(31, Some(Shape { seconds: 198.6, ..shape() }));
        let own = Own { list: "Morning".into(), old: 31, new: 32, old_seconds: 200.0, new_seconds: 200.0, bars: 4, has_own_curves: false, mix };
        assert!(desk.test.app.mixing.mixes().put(own));
        assert_eq!(follows(&mut desk, &old, &new) == Follow::Mix(mix), is_played, "{leave} for {length} s");
        // the editor says the same
        desk.test.app.toast = None;
        desk.edit();
        assert_eq!((desk.draft().is_auto, desk.toast().contains("another length")), (!is_played, !is_played), "{leave} for {length} s");
    }

    // TIDAL tells whole seconds, so an echo at 200.4 s can lie in a song of "200 s"
    let mut desk = Desk::new("today");
    let mut echo = Desk::open("today-echo");
    echo.click("Echo");
    let mix = Mix { leave: 200.4, length: 0.0, ..echo.draft().mix };
    let own = Own { list: "Morning".into(), old: 31, new: 32, old_seconds: 200.9, new_seconds: 200.0, bars: 4, has_own_curves: false, mix };
    assert!(desk.test.app.mixing.mixes().put(own));
    assert!(follows(&mut desk, &old, &new) == Follow::Mix(mix));
}

#[test]
fn a_write_that_fails_is_told_of_once() {
    let mut desk = Desk::open("disk");
    // nobody can write into a folder that is a file
    let blocked = desk.folder.0.join("blocked");
    desk.test.app.mixing.mixes = Some(Mixes::load_from(&blocked.join("mixes.json")));
    std::fs::write(&blocked, "a file").unwrap();
    let is_told = |desk: &mut Desk| {
        let until = Instant::now() + Duration::from_secs(1);
        while desk.toast().is_empty() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(5));
            desk.frame();
        }
        desk.toast().to_owned()
    };
    let change = |desk: &mut Desk, kind: &str| {
        desk.test.app.toast = None;
        desk.edit();
        desk.click(kind);
        desk.click("Done");
    };
    change(&mut desk, "Echo");
    assert_eq!(is_told(&mut desk), NOT_WRITTEN);
    change(&mut desk, "Fade");
    assert_eq!(is_told(&mut desk), "", "it was told already");
    std::fs::remove_file(&blocked).unwrap();
    std::fs::create_dir(&blocked).unwrap();
    change(&mut desk, "Rise");
    assert_eq!(is_told(&mut desk), "");
    assert!(blocked.join("mixes.json").exists(), "all of it is there now");
    std::fs::remove_dir_all(&blocked).unwrap();
    std::fs::write(&blocked, "a file").unwrap();
    change(&mut desk, "Echo");
    assert_ne!(is_told(&mut desk), "", "it has worked in between");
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
    [31, 32].into_iter().for_each(|id| desk.test.app.net.know_stream(id));
    desk.over(Some("The stream could not be read."));
    assert_eq!(desk.toast(), "The stream could not be read.");
    assert!(desk.frame().contains("Listen"));
    assert!(![31, 32].into_iter().any(|id| desk.test.app.net.knows_stream(id)), "the address may be the reason");
}

#[test]
fn a_transition_that_cannot_be_kept_is_told_of() {
    let mut desk = Desk::open("refused");
    desk.click("Echo");
    // it leaves the song after its end now
    desk.test.app.mixing.shape_arrived(31, Some(Shape { seconds: 100.0, loud_to: 90.0, ..shape() }));
    desk.frame();
    desk.click("Done");
    assert_eq!(desk.toast(), "This transition cannot be kept.");
    assert!(desk.kept().is_empty());
}

#[test]
fn each_change_is_in_the_file_at_once() {
    let mut desk = Desk::open("at-once");
    desk.click("Echo");
    desk.click("Done");
    desk.waits_for("transitions", 1);
    desk.edit();
    desk.click("Back to automatic");
    desk.waits_for("transitions", 0);
    desk.click("First beat");
    desk.waits_for("first_beats", 1);
    desk.click("Echo");
    desk.click("Done");
    desk.waits_for("transitions", 1);
    desk.answer(Ev::Deleted { uuid: "Morning".into() });
    desk.waits_for("transitions", 0);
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
