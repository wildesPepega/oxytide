//! What the detail view keeps from frame to frame: how far everything in it is on its way.

use std::collections::{BTreeSet, HashMap};

use eframe::egui::{Color32, Pos2, Rangef, Rect, TextureHandle, Vec2};

use super::opening::Opening;
use super::ribbon::Ribbon;
use crate::app::sight::Sight;
use crate::app::App;
use crate::config::RepeatMode;
use crate::envelope::{AHEAD, LONGEST};
use crate::lyrics::smoothstep;
use crate::model::{StreamInfo, Track};
use crate::nav::Nav;
use crate::net::Cmd;
use crate::relief::Ladder;
#[cfg(test)]
use crate::relief::Cover;
use crate::relief_gl::Painter;
use crate::timeline::{self, Axis, Level, Now, Span, Zooms};

/// Belongs to one window.
#[derive(Default)]
pub struct Stage {
    pub painter: Painter,
    pub opening: Opening,
    pub ladder: Ladder,
    /// 1 while a song plays.
    pub live: f32,
    /// The pointer in the window, from -1 to 1.
    pub mouse: Vec2,
    /// The place in the middle of the view, counted from the current song.
    pub focus: f32,
    /// How far the cover of each song has risen.
    pub rise: HashMap<u64, f32>,
    pub view: timeline::View,
    /// What `view` was asked last, unless there is no timeline.
    pub scene: Option<Scene>,
    pub grab: Option<Grab>,
    pub ribbon: Ribbon,
    /// Whether the song has timed lyrics, and the zoom of its words. While they are awaited: those of the song before.
    pub lyrics: (bool, Option<f32>),
    /// The song whose lyrics have not arrived, and since when.
    awaited: Option<(u64, f64)>,
    /// Whether the detail view asked for the next frame at once.
    pub moves: bool,
    /// Whether the frame before asked for this one at full speed.
    pub asked: bool,
    /// The pass in which it was last drawn.
    pub pass: Option<u64>,
    /// It was not drawn in the pass before this one.
    pub opens: bool,
    /// Whether this frame shows a view with a relief or a timeline.
    pub is_open: bool,
    /// The one in the middle in the last frame.
    pub song: Option<Track>,
    /// Where that one was in the order of play.
    pub place: Option<usize>,
    /// Songs that were in the middle and are on their way out, each at its place from the current one. The
    /// queue can have others there.
    passing: Vec<(i32, Track)>,
    pub is_painted: bool,
    /// Stands in for a cover that a song does not have.
    pub blank: Option<(Color32, TextureHandle)>,
    #[cfg(test)]
    pub drawn: Vec<(u64, Cover)>,
}

/// The timeline of one frame. `area` is where it lies; the `x` of [`timeline::View`] count from its left.
pub struct Scene {
    pub axis: Axis,
    pub now: Now,
    pub zooms: Zooms,
    pub area: Rect,
    /// A cover can lie behind the timeline.
    pub has_relief: bool,
}

impl Scene {
    /// From where to where a song reaches in the window.
    pub fn reach(&self, view: &timeline::View, span: &Span) -> Rangef {
        let x = |time| self.area.left() + view.x_of(time, &self.now, self.zooms);
        Rangef::new(x(span.start), x(span.start + span.length))
    }

    pub fn playhead(&self, view: &timeline::View) -> f32 {
        self.area.left() + view.playhead_x(&self.now, self.zooms)
    }

    pub fn time_at(&self, view: &timeline::View, x: f32) -> f64 {
        view.time_at(x - self.area.left(), &self.now, self.zooms)
    }

    pub fn far(&self, view: &timeline::View) -> f32 {
        view.far(self.zooms)
    }

    /// The song that many places from the current one.
    pub fn span(&self, away: i32) -> Option<&Span> {
        self.axis.spans.get(self.axis.current.checked_add_signed(away as isize)?)
    }
}

/// The mouse button went down on the timeline.
pub struct Grab {
    pub at: Pos2,
    /// What lay there: a song's index in the queue, its id and the seconds into it.
    pub on: Option<(usize, u64, f64)>,
    /// Where a drag is on the axis, once it is one.
    pub place: Option<f64>,
    /// Where the pointer was then.
    pub pointer: f32,
}

#[derive(Clone, Copy)]
pub struct Goal {
    pub is_live: bool,
    pub mouse: Vec2,
    /// How much of the movement the user and the design want.
    pub amount: f32,
    /// As in [`timeline::View::far`].
    pub far: f32,
}

/// How near something is to its goal when it is there.
const NEAR: f32 = 0.004;
/// The covers go by most of the window's width each, so for them that would be a jump of some pixels.
const NEAR_PLACE: f32 = 5e-4;
/// Covers further from the middle are never seen, in places.
const REACH: f32 = 1.5;
/// After so many seconds a song whose lyrics have not arrived is one without.
const LYRICS_WAIT: f64 = 4.0;

/// Whether it still is on its way.
fn follow(value: &mut f32, goal: f32, rate: f32, dt: f32, near: f32) -> bool {
    *value += (goal - *value) * timeline::share_of_way(rate, dt);
    if (goal - *value).abs() <= near || !value.is_finite() {
        *value = goal;
    }
    *value != goal
}

impl Stage {
    /// `last`: how much of the window could be seen in the frame before.
    pub fn begin_frame(&mut self, last: Sight) {
        self.asked = std::mem::take(&mut self.moves) && last == Sight::Full;
        self.is_open = false;
    }

    /// `awaited`: the song, if nobody has said yet whether it has lyrics.
    pub fn note_lyrics(&mut self, awaited: Option<u64>, clock: f64) {
        let since = |song| self.awaited.filter(|(of, _)| *of == song).map_or(clock, |(_, since)| since);
        self.awaited = awaited.map(|song| (song, since(song)));
        if !self.awaits_lyrics(clock) {
            self.lyrics = (self.ribbon.has_lyrics(), self.ribbon.zoom());
        }
    }

    pub fn awaits_lyrics(&self, clock: f64) -> bool {
        self.awaited.is_some_and(|(_, since)| clock - since < LYRICS_WAIT)
    }

    /// Everything is where it belongs.
    pub fn settle(&mut self, song: &Track, goal: Goal) {
        self.lie_flat(song, goal);
        self.rise.insert(song.id, self.live);
        self.moves |= self.is_moved_by_music(goal);
    }

    /// There is nothing to see of the relief. It rises from there when there is.
    pub fn lie_flat(&mut self, song: &Track, goal: Goal) {
        self.live = f32::from(goal.is_live);
        self.mouse = goal.mouse;
        self.focus = 0.0;
        self.rise.clear();
        self.passing.clear();
        self.song = Some(song.clone());
    }

    /// The part of [`Self::step`] that a timeline without a relief needs.
    pub fn step_live(&mut self, dt: f32, goal: Goal) {
        self.moves |= follow(&mut self.live, f32::from(goal.is_live), 3.2, dt, NEAR);
        self.moves |= self.is_moved_by_music(goal);
    }

    /// Another song is the current one. It comes from the right if `is_later`.
    pub fn change(&mut self, song: &Track, is_later: bool) {
        let way = if is_later { 1 } else { -1 };
        let last = self.song.replace(song.clone());
        self.passing.extend(last.map(|last| (0, last)));
        for (away, _) in &mut self.passing {
            *away -= way;
        }
        self.focus -= way as f32;
        let focus = self.focus;
        self.passing.retain(|(away, passing)| *away != 0 && passing.id != song.id && (*away as f32 - focus).abs() <= REACH);
    }

    pub fn step(&mut self, dt: f32, goal: Goal) {
        let Some(song) = self.song.as_ref().map(|song| song.id) else { return };
        let mut moves = follow(&mut self.live, f32::from(goal.is_live), 3.2, dt, NEAR);
        self.rise.entry(song).or_default();
        for (id, rise) in &mut self.rise {
            moves |= follow(rise, if *id == song { self.live } else { 0.0 }, 3.6, dt, NEAR);
        }
        self.rise.retain(|id, rise| *id == song || *rise > 0.0);
        // the mouse turns nothing that lies flat, and in the row everything is tilted
        if goal.far > 0.0 || self.rise.values().any(|rise| *rise > 0.0) {
            moves |= follow(&mut self.mouse.x, goal.mouse.x, 4.0, dt, NEAR);
            moves |= follow(&mut self.mouse.y, goal.mouse.y, 4.0, dt, NEAR);
        } else {
            self.mouse = goal.mouse;
        }
        moves |= follow(&mut self.focus, 0.0, 5.0, dt, NEAR_PLACE);
        if self.focus == 0.0 {
            self.passing.clear();
        }
        self.moves |= moves || self.is_moved_by_music(goal);
    }

    fn is_moved_by_music(&self, goal: Goal) -> bool {
        self.live > NEAR && goal.amount > 0.0
    }

    /// The places that can be seen, the current one last, so that it lies on top.
    pub fn places(&self) -> Vec<i32> {
        let mut places: BTreeSet<i32> = ((self.focus - REACH).ceil() as i32..=(self.focus + REACH).floor() as i32).collect();
        if let Some(scene) = self.scene.as_ref().filter(|_| self.far() > 0.0) {
            let seen = |away: &i32| scene.span(*away).is_some_and(|span| scene.reach(&self.view, span).intersects(scene.area.x_range()));
            let current = scene.axis.current as i32;
            places.extend((-current..scene.axis.spans.len() as i32 - current).filter(seen));
        }
        let has_current = places.remove(&0);
        places.into_iter().chain(has_current.then_some(0)).collect()
    }

    /// As in [`timeline::View::far`], 0 without a timeline.
    pub fn far(&self) -> f32 {
        self.scene.as_ref().map_or(0.0, |scene| scene.far(&self.view))
    }

    /// As in [`timeline::View::closeness`], 1 without a timeline.
    pub fn closeness(&self) -> f32 {
        self.scene.as_ref().map_or(1.0, |scene| self.view.closeness(scene.zooms))
    }

    /// The middle of the song `away` places from the current one in the window and how wide it is, if it is
    /// this `song`.
    pub fn on_axis(&self, away: i32, song: u64) -> Option<(f32, f32)> {
        let scene = self.scene.as_ref()?;
        let reach = scene.reach(&self.view, scene.span(away).filter(|span| span.id == song)?);
        Some((reach.center(), reach.span()))
    }

    pub fn passing(&self, away: i32) -> Option<&Track> {
        self.passing.iter().find(|(place, _)| *place == away).map(|(_, song)| song)
    }

    /// Whether a song is on its way out, so that the queue must not show it a second time.
    pub fn is_passing(&self, song: u64) -> bool {
        self.passing.iter().any(|(_, passing)| passing.id == song)
    }

    /// For [`crate::relief::cover`]. The queue can have the current song a second time.
    pub fn risen(&self, away: i32, song: u64) -> f32 {
        let is_twin = away != 0 && self.song.as_ref().is_some_and(|current| current.id == song);
        let rise = self.rise.get(&song).copied().filter(|_| !is_twin).unwrap_or_default();
        smoothstep(0.0, 1.0, rise)
    }
}

/// The song whose waveform is next.
struct Turn {
    song: u64,
    seconds: f64,
    /// `None` if TIDAL has to be asked for it.
    stream: Option<StreamInfo>,
}

impl App {
    /// Loads the waveforms that the timeline shows ahead of the music, one after the other, as long as somebody
    /// can see them and playback does not need the connection. Once in each tick.
    pub(in crate::app) fn load_waveforms(&mut self) {
        self.take_waveform();
        let current = self.current.as_ref().map(|song| song.id);
        self.envelopes.set_playing(current);
        self.waveforms.follow(current.filter(|_| self.loading.is_none()));
        let arrived = self.waveforms.take_arrived();
        if !self.shows_waveforms() {
            self.waveforms.stop();
            return;
        }
        if self.waveforms.loads().is_some_and(|id| !self.wants_waveform(id)) {
            self.waveforms.stop();
        }
        if !self.fed {
            return;
        }
        if let Some((id, info)) = arrived.filter(|(id, _)| self.wants_waveform(*id)) {
            self.waveforms.keep_address(id, info);
        }
        if self.waveforms.loads().is_some() {
            return;
        }
        let Some(Turn { song, seconds, stream }) = self.next_waveform() else { return };
        if let Some(info) = stream {
            self.waveforms.load(song, info, seconds);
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
        if let Some((song, envelope)) = self.waveforms.take(self.offline) {
            self.envelopes.set_whole(song, envelope);
        }
    }

    fn shows_waveforms(&self) -> bool {
        let is_seen = self.egui_ctx.is_some() && !self.window_hidden && self.sight != Sight::Hidden;
        let is_shown = is_seen && self.cfg.whole_waveform && self.shows_detail() && self.winamp.is_none() && self.stage.scene.is_some();
        // nobody would answer there
        #[cfg(debug_assertions)]
        let is_shown = is_shown && !crate::demo::is_silent();
        is_shown
    }

    /// In the order in which they are loaded, each with whether TIDAL may be asked for it.
    fn waveform_songs(&self) -> impl Iterator<Item = (&Track, bool)> {
        let ahead = self.songs_ahead().take(AHEAD);
        let in_row = self.songs_in_row().filter(|song| self.downloads.is_saved(song.id));
        self.current.iter().chain(ahead).map(|song| (song, true)).chain(in_row.map(|song| (song, false)))
    }

    fn wants_waveform(&self, id: u64) -> bool {
        self.waveform_songs().any(|(song, _)| song.id == id)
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
        if !self.waveforms.is_settled() {
            return None;
        }
        let may_ask_now = self.waveforms.may_ask() && !self.offline;
        for (song, may_ask) in self.waveform_songs() {
            let seconds = f64::from(song.duration);
            if self.envelopes.has_whole(song.id) || !(seconds > 0.0 && seconds <= LONGEST) || !self.waveforms.may_try(song.id) {
                continue;
            }
            let stream = self.downloads.local(song.id).or_else(|| self.waveforms.address(song.id));
            if stream.is_some() || may_ask && may_ask_now {
                // one request at a time
                let can_begin = stream.is_some() || !self.waveforms.is_asked();
                return can_begin.then_some(Turn { song: song.id, seconds, stream });
            }
        }
        None
    }
}

#[cfg(test)]
mod waveform_tests {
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
    use crate::audio::{test_server, test_silent_server, test_wav, Audio, AudioEv};
    use crate::config::RepeatMode;
    use crate::envelope::{Envelope, GIVE_WAY, LONGEST, REFUSED};
    use crate::manifest::Source;
    use crate::model::{StreamInfo, Track};
    use crate::net::{Cmd, Ev};
    use crate::theme::read::read;
    use crate::timeline::{Level, Wish};

    const LENGTH: u32 = 3;

    /// Short enough to be loaded in a test.
    fn short(id: u64) -> Track {
        Track { duration: LENGTH, ..song(id) }
    }

    /// The second of four songs has just begun, in a view with a timeline.
    fn listening() -> (TestApp, Sender<AudioEv>) {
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

    fn pass(test: &mut TestApp, seconds: f64) -> Drawn {
        test.app.waveforms.clock += Duration::from_secs_f64(seconds);
        test.frame(vec![])
    }

    /// The songs whose stream was asked for since the last call.
    fn asked(test: &mut TestApp) -> Vec<u64> {
        std::iter::from_fn(|| test.commands.try_recv().ok()).filter_map(|cmd| if let Cmd::ResolveEnvelope { track_id } = cmd { Some(track_id) } else { None }).collect()
    }

    fn answer(test: &mut TestApp, track_id: u64, url: &str) {
        let info = StreamInfo { source: Source::File(url.into()), ..StreamInfo::default() };
        test.events.send(Ev::EnvelopeStream { track_id, info }).unwrap();
        test.frame(vec![]);
    }

    fn fail(test: &mut TestApp, track_id: u64, is_refused: bool, is_lost: bool) {
        test.events.send(Ev::EnvelopeFailed { track_id, is_refused, is_lost }).unwrap();
        test.frame(vec![]);
    }

    /// A song of the length they all have, and how often it was fetched.
    fn served() -> (String, Arc<AtomicUsize>) {
        test_server(Arc::new(wav()), true)
    }

    fn wav() -> Vec<u8> {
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
    fn until_idle(test: &mut TestApp) {
        let deadline = Instant::now() + Duration::from_secs(60);
        while test.app.waveforms.loads().is_some() {
            assert!(Instant::now() < deadline, "it still loads");
            std::thread::sleep(Duration::from_millis(2));
            test.frame(vec![]);
        }
    }

    fn know(test: &mut TestApp, id: u64) {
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
        ends_loading(|test| test.app.cfg.theme = String::new());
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
        let nobody = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
        answer(&mut test, 2, &format!("http://{nobody}/t"));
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
        test.app.downloads.save(&short(3), &wav());
        test.frame(vec![]);
        assert_eq!(test.app.waveforms.loads(), Some(3), "from disk");
        until_idle(&mut test);
        pass(&mut test, 1.0);
        assert_eq!(asked(&mut test), [2]);
        pass(&mut test, 10.0);
        assert!(asked(&mut test).is_empty());
    }

    #[test]
    fn a_second_refusal_stops_them_for_the_run() {
        let (mut test, _) = listening();
        pass(&mut test, 2.0);
        for _ in 0..2 {
            assert_eq!(asked(&mut test), [2]);
            fail(&mut test, 2, true, false);
            pass(&mut test, REFUSED.as_secs_f64());
        }
        pass(&mut test, 1e6);
        assert!(asked(&mut test).is_empty());
        test.app.downloads.save(&short(2), &wav());
        test.frame(vec![]);
        assert_eq!(test.app.waveforms.loads(), Some(2));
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
        let (high, flat) = ahead(&mut test);
        assert!(high > 20 && flat == 0, "{high} {flat}");
    }

    #[test]
    fn the_setting_is_in_appearance_in_every_theme() {
        for theme in [Some(VIEW), None] {
            let mut test = theme.map_or_else(|| TestApp::new(vec2(1440.0, 900.0)), detailed);
            (test.app.settings_open, test.app.settings_tab) = (true, SettingsTab::Appearance);
            test.window.y = 3000.0;
            let drawn = (0..20).map(|_| test.frame(vec![])).last().unwrap();
            assert!(drawn.contains("about 3 MB each"));
            let row = drawn.texts("Waveform of the whole song")[0].center();
            test.click(row);
            assert!(!test.app.cfg.whole_waveform);
            test.click(row);
            assert!(test.app.cfg.whole_waveform);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::test_app::song;

    const PLAYS: Goal = Goal { is_live: true, mouse: Vec2::ZERO, amount: 1.0, far: 0.0 };
    const RESTS: Goal = Goal { is_live: false, ..PLAYS };

    fn stage(goal: Goal) -> Stage {
        let mut stage = Stage::default();
        stage.settle(&song(2), goal);
        stage
    }

    fn frame(stage: &mut Stage, goal: Goal) {
        stage.begin_frame(Sight::Full);
        stage.step(1.0 / 60.0, goal);
    }

    fn steps(stage: &mut Stage, seconds: f32, goal: Goal) {
        for _ in 0..(seconds * 60.0) as u32 {
            frame(stage, goal);
        }
    }

    /// Where the covers are seen, from the middle of the view.
    fn seen(stage: &Stage) -> Vec<(i32, f32)> {
        stage.places().into_iter().map(|away| (away, away as f32 - stage.focus)).collect()
    }

    #[test]
    fn a_pause_lays_the_cover_down_in_about_two_seconds() {
        let mut stage = stage(PLAYS);
        assert_eq!((stage.risen(0, 2), stage.moves), (1.0, true));
        steps(&mut stage, 0.5, RESTS);
        assert!((0.1..0.9).contains(&stage.risen(0, 2)) && stage.moves, "{}", stage.risen(0, 2));
        steps(&mut stage, 2.5, RESTS);
        assert_eq!((stage.risen(0, 2), stage.live, stage.moves), (0.0, 0.0, false));
    }

    #[test]
    fn it_is_as_fast_at_30_frames_as_at_60() {
        let [fast, slow] = [(60, 1.0 / 60.0), (30, 1.0 / 30.0)].map(|(count, dt)| {
            let mut stage = stage(RESTS);
            (0..count).for_each(|_| stage.step(dt, PLAYS));
            stage
        });
        assert!((fast.live - slow.live).abs() < 1e-3 && (fast.rise[&2] - slow.rise[&2]).abs() < 0.03, "{} {}", fast.rise[&2], slow.rise[&2]);
    }

    #[test]
    fn a_new_song_glides_in_and_the_last_one_out() {
        for (is_later, way) in [(true, 1), (false, -1)] {
            let mut stage = stage(PLAYS);
            stage.change(&song(3), is_later);
            // nothing has moved yet: the last song is in the middle and the new one beside it
            assert!(seen(&stage).contains(&(-way, 0.0)) && seen(&stage).contains(&(0, way as f32)), "{:?}", seen(&stage));
            assert_eq!(stage.passing(-way).map(|song| song.id), Some(2));
            assert_eq!((stage.risen(-way, 2), stage.risen(0, 3)), (1.0, 0.0));
            steps(&mut stage, 3.0, PLAYS);
            assert_eq!((stage.focus, stage.risen(0, 3)), (0.0, 1.0));
            assert!(stage.passing(-way).is_none() && stage.rise.len() == 1);
        }
    }

    #[test]
    fn there_and_back_again_shows_each_song_once() {
        let mut stage = stage(PLAYS);
        stage.change(&song(3), true);
        steps(&mut stage, 0.1, PLAYS);
        let before = stage.focus;
        stage.change(&song(2), false);
        assert_eq!(stage.focus, before + 1.0);
        assert!(stage.passing(0).is_none() && stage.passing(-1).is_none());
        assert_eq!(stage.passing(1).map(|song| song.id), Some(3));
    }

    #[test]
    fn many_quick_skips_leave_a_handful_of_songs() {
        for (seconds, count) in [(1.0, 300), (0.1, 300), (1.0 / 60.0, 300)] {
            let mut stage = stage(PLAYS);
            for id in 3..3 + count {
                stage.change(&song(id), true);
                steps(&mut stage, seconds, PLAYS);
                assert!(stage.passing.len() <= 4, "{} after {id}, {seconds} s each", stage.passing.len());
            }
            // with quicker skips the view is still further back
            assert!(seconds < 1.0 || stage.passing(-1).is_some_and(|song| song.id == 1 + count));
        }
    }

    #[test]
    fn a_song_that_comes_twice_rises_once() {
        let stage = stage(PLAYS);
        assert_eq!([0, 1].map(|away| stage.risen(away, 2)), [1.0, 0.0]);
    }

    #[test]
    fn without_movement_only_the_mouse_moves_it() {
        let calm = Goal { amount: 0.0, ..PLAYS };
        let mut stage = stage(calm);
        frame(&mut stage, calm);
        assert!(!stage.moves);
        let turned = Goal { mouse: Vec2::new(1.0, -0.5), ..calm };
        frame(&mut stage, turned);
        assert!(stage.moves && stage.mouse.x > 0.0 && stage.mouse.x < 1.0);
        steps(&mut stage, 3.0, turned);
        assert_eq!((stage.mouse, stage.moves), (turned.mouse, false));
    }

    #[test]
    fn the_mouse_over_a_flat_cover_costs_no_frames() {
        let mut stage = stage(RESTS);
        let turned = Goal { mouse: Vec2::new(1.0, -0.5), ..RESTS };
        frame(&mut stage, turned);
        assert_eq!((stage.mouse, stage.moves), (turned.mouse, false));
    }

    #[test]
    fn the_mouse_turns_the_flat_covers_of_the_row() {
        let mut stage = stage(RESTS);
        let turned = Goal { mouse: Vec2::new(1.0, -0.5), far: 1.0, ..RESTS };
        frame(&mut stage, turned);
        assert!(stage.moves && stage.mouse.x > 0.0 && stage.mouse.x < 1.0);
        steps(&mut stage, 3.0, turned);
        assert_eq!((stage.mouse, stage.moves), (turned.mouse, false));
    }

    #[test]
    fn a_frame_that_already_moves_goes_on_moving() {
        let mut stage = stage(RESTS);
        stage.begin_frame(Sight::Full);
        stage.moves = true;
        stage.step(1.0 / 60.0, RESTS);
        assert!(stage.moves, "the timeline has asked for the next frame");
        stage.settle(&song(2), RESTS);
        assert!(stage.moves);
    }
}
