//! How much of the window can be seen, and how often it is drawn for that.

use std::time::{Duration, Instant};

use eframe::egui;

use super::{ui, App};
use crate::config::Motion;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sight {
    Full,
    /// It can be seen, but another window has the focus.
    Unfocused,
    /// It has no focus, and nothing says whether it can be seen.
    Unknown,
    Hidden,
}

impl Sight {
    /// `is_away` is what the app itself knows, `is_covered` what the compositor says, if it says anything.
    fn new(is_away: bool, is_covered: Option<bool>, has_focus: bool) -> Self {
        match is_covered {
            _ if is_away => Self::Hidden,
            Some(true) => Self::Hidden,
            _ if has_focus => Self::Full,
            Some(false) => Self::Unfocused,
            None => Self::Unknown,
        }
    }
}

/// The time from one frame of a view to the next, while something in it `moves` or not. Zero is as soon as the
/// screen takes another one.
fn pace(sight: Sight, motion: Motion, is_detail: bool, moves: bool) -> Duration {
    let of = |detail, main| if is_detail { detail } else { Duration::from_millis(main) };
    match (sight, motion) {
        _ if !moves => ui::IDLE_REPAINT,
        (Sight::Hidden, _) => ui::IDLE_REPAINT,
        (Sight::Unknown, _) => Duration::from_millis(150),
        (Sight::Full, Motion::Full) => Duration::ZERO,
        (Sight::Full, Motion::Calm) | (Sight::Unfocused, Motion::Full) => of(SIXTY_SOON, 33),
        (Sight::Unfocused, Motion::Calm) => of(Duration::from_millis(33), 66),
    }
}

/// The shortest time between two frames in Calm and without the focus.
const SIXTY: Duration = Duration::from_micros(16_667);
/// What is to be drawn sixty times a second is asked for this soon, so that [`App::await_screen`] can hold it
/// until a screen with 60 Hz is ready. A timer of 1/60 s misses that moment every now and then.
const SIXTY_SOON: Duration = Duration::from_millis(13);
/// The screen may be this much ahead of [`SIXTY`].
const EARLY: Duration = Duration::from_millis(2);
/// The shortest time on Wayland while the compositor does not say when it wants the next picture.
const UNTIMED: Duration = Duration::from_micros(6_900);
/// The same where the screen holds the frames back: a driver may have vsync switched off, and a compositor may ask
/// for the next picture at once.
const UNCHECKED: Duration = Duration::from_millis(2);
/// How long covers from the disk are decoded in a frame. At least 2 ms, which is four covers of tiles, or twenty of rows.
const DECODE_TIME: std::ops::RangeInclusive<Duration> = Duration::from_millis(2)..=Duration::from_millis(6);
/// How long a frame waits for the compositor. A screen with 24 Hz asks within that time. For a window that nobody
/// sees no answer comes, and this wait is the only one: see `FrameWatch::wait`.
#[cfg(target_os = "linux")]
const ANSWER: Duration = Duration::from_millis(50);

/// The time from one picture of the screen to the next, as the last frames had it.
pub(super) struct ScreenGap {
    gap: Duration,
    /// The last frame began with a picture of the screen, not with an event.
    was_timed: bool,
}

impl Default for ScreenGap {
    fn default() -> Self {
        Self { gap: SIXTY, was_timed: false }
    }
}

impl ScreenGap {
    /// A frame, and the time since the last one. Some pictures of the screen are missed, so the shortest time
    /// counts, until the window is on a slower screen.
    fn note(&mut self, gap: Duration, is_timed: bool) {
        if std::mem::replace(&mut self.was_timed, is_timed) && is_timed {
            self.gap = gap.min(self.gap.mul_f32(1.02)).clamp(Duration::from_millis(1), SIXTY);
        }
    }
}

/// Whether the window is minimized. On macOS egui goes on saying so when the user has restored it.
#[derive(Default)]
pub(super) struct Minimized {
    had_focus: bool,
    is_restored: bool,
}

impl Minimized {
    fn update(&mut self, is_said: bool, has_focus: bool) -> bool {
        let got_focus = has_focus && !self.had_focus;
        self.is_restored = is_said && (self.is_restored || got_focus);
        self.had_focus = has_focus;
        is_said && !has_focus && !self.is_restored
    }
}

impl App {
    pub fn sight(&self) -> Sight {
        self.sight
    }

    pub(super) fn pace(&self, is_detail: bool, moves: bool) -> Duration {
        pace(self.sight, self.cfg.motion, is_detail, moves)
    }

    /// The least time from one frame to the next for what glides in a view without a flood or a relief.
    pub(super) fn glide_gap(&self, is_detail: bool) -> Duration {
        match (self.sight, self.cfg.motion) {
            (Sight::Full, Motion::Calm) => SIXTY_SOON,
            (Sight::Full | Sight::Unfocused, _) => pace(self.sight, Motion::Full, is_detail, true),
            (Sight::Unknown | Sight::Hidden, _) => Duration::ZERO,
        }
    }

    /// The time that passes between two frames at least, whatever asks for them: egui draws at every movement of
    /// the mouse. `is_timed`: the compositor says when it wants the next picture.
    pub(super) fn shortest_gap(&self, on_wayland: bool, is_timed: bool) -> Duration {
        match (self.sight, self.cfg.motion) {
            (Sight::Full, Motion::Full) => if on_wayland && !is_timed { UNTIMED } else { UNCHECKED },
            _ if on_wayland => SIXTY,
            // vsync makes it the next picture of the screen
            _ => SIXTY - EARLY,
        }
    }

    /// Covers on the disk are decoded in the frame (no pop-in) only while the frame has not taken this long;
    /// the rest come from the network worker's threads.
    pub(super) fn decode_time(&self) -> Duration {
        (self.screen_gap.gap / 2).clamp(*DECODE_TIME.start(), *DECODE_TIME.end())
    }

    /// Before each frame: holds it until the screen can show another one, and tells egui the time after that.
    pub(super) fn await_screen(&mut self, input: &mut egui::RawInput, on_wayland: bool) {
        let start = Instant::now();
        #[cfg(target_os = "linux")]
        let answer = self.frame_watch.as_mut().map(|watch| watch.wait(ANSWER));
        #[cfg(not(target_os = "linux"))]
        let answer: Option<Option<bool>> = None;
        let (is_watched, answer) = (answer.is_some(), answer.flatten());
        let has_waited = answer == Some(true);
        let gap = self.shortest_gap(on_wayland, answer.is_some());
        let passed = self.frame_at.elapsed();
        let sleeps = passed < if has_waited { gap.saturating_sub(EARLY).max(UNCHECKED) } else { gap };
        if sleeps {
            std::thread::sleep(gap.saturating_sub(passed));
        }
        let last = std::mem::replace(&mut self.frame_at, Instant::now());
        let gap = self.frame_at - last;
        self.screen_gap.note(gap, has_waited || !on_wayland && gap < SIXTY * 2);
        if is_watched || sleeps {
            input.time = input.time.map(|time| time + (self.frame_at - start).as_secs_f64());
        }
        input.predicted_dt = self.screen_gap.gap.as_secs_f32();
    }

    /// Once at the start of each frame.
    pub(super) fn find_sight(&mut self, ctx: &egui::Context) {
        #[cfg(target_os = "linux")]
        let is_covered = self.frame_watch.as_mut().map(|watch| watch.is_hidden(self.frame_at));
        #[cfg(not(target_os = "linux"))]
        let is_covered = None;
        #[cfg(test)]
        let is_covered = is_covered.or(self.is_covered);
        let (is_minimized, has_focus) = ctx.input(|input| (input.viewport().minimized == Some(true), input.viewport().focused != Some(false)));
        let is_minimized = self.minimized.update(is_minimized, has_focus);
        self.has_focus = has_focus && !self.window_hidden;
        let sight = Sight::new(self.window_hidden || is_minimized, is_covered, has_focus);
        // The windows for pictures are on a hidden workspace.
        #[cfg(debug_assertions)]
        let sight = if self.shot.path.is_some() { Sight::Full } else { sight };
        if sight != self.sight {
            log::debug!("the window is {sight:?}");
        }
        self.sight = sight;
        ui::set_hidden(ctx, sight == Sight::Hidden);
        #[cfg(target_os = "linux")]
        if let Some(watch) = &mut self.frame_watch {
            watch.before_present(self.frame_at);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use eframe::egui::{ColorImage, TextureOptions};

    use super::super::test_app::{song, TestApp};
    use super::*;
    use crate::config::Motion;
    use crate::model::Lyrics;
    use crate::relief_gl::State;
    use crate::theme::files::{Found, FLOOD};
    use crate::theme::read::read;
    use crate::timeline::{Level, Wish};

    #[test]
    fn a_view_is_drawn_as_often_as_it_can_be_seen() {
        let views = |sight, motion| [false, true].map(|is_detail| pace(sight, motion, is_detail, true).as_millis());
        assert_eq!([Motion::Full, Motion::Calm].map(|motion| views(Sight::Full, motion)), [[0, 0], [33, 13]]);
        assert_eq!([Motion::Full, Motion::Calm].map(|motion| views(Sight::Unfocused, motion)), [[33, 13], [66, 33]]);
        assert_eq!((views(Sight::Unknown, Motion::Full), views(Sight::Hidden, Motion::Full)), ([150; 2], [500; 2]));
        assert_eq!(pace(Sight::Full, Motion::Full, true, false).as_millis(), 500, "at rest");
    }

    #[test]
    fn without_an_answer_from_the_compositor_only_the_focus_counts() {
        let sights = |is_away, is_covered| [true, false].map(|has_focus| Sight::new(is_away, is_covered, has_focus));
        assert_eq!(sights(false, None), [Sight::Full, Sight::Unknown]);
        assert_eq!(sights(false, Some(false)), [Sight::Full, Sight::Unfocused]);
        assert_eq!(sights(false, Some(true)), [Sight::Hidden; 2]);
        for is_covered in [None, Some(false), Some(true)] {
            assert_eq!(sights(true, is_covered), [Sight::Hidden; 2]);
        }
    }

    #[test]
    fn a_restored_window_is_seen_although_egui_still_calls_it_minimized() {
        let mut test = TestApp::new(egui::vec2(1080.0, 720.0));
        let mut sight = |is_minimized, has_focus| {
            (test.viewport.minimized, test.viewport.focused) = (Some(is_minimized), Some(has_focus));
            test.frame(vec![]);
            test.app.sight()
        };
        assert_eq!([sight(false, true), sight(false, false)], [Sight::Full, Sight::Unknown]);
        sight(false, true);
        // the focus goes a moment later
        assert_eq!([sight(true, true), sight(true, false), sight(true, false)], [Sight::Full, Sight::Hidden, Sight::Hidden]);
        // on macOS egui says it until the app itself restores the window
        assert_eq!([sight(true, true), sight(true, false)], [Sight::Full, Sight::Unknown]);
        assert_eq!([sight(false, false), sight(true, false)], [Sight::Unknown, Sight::Hidden]);
    }

    #[cfg(debug_assertions)]
    #[test]
    fn a_hidden_window_counts_as_seen_while_a_picture_is_taken() {
        let mut test = TestApp::new(egui::vec2(1080.0, 720.0));
        test.app.window_hidden = true;
        let mut sight = |path: Option<&str>| {
            test.app.shot.path = path.map(str::to_owned);
            test.frame(vec![]);
            test.app.sight()
        };
        assert_eq!([sight(None), sight(Some("picture.png")), sight(None)], [Sight::Hidden, Sight::Full, Sight::Hidden]);
    }

    fn open_relief(app: &mut App) {
        open_detail(app, "relief");
    }

    fn open_detail(app: &mut App, layout: &str) {
        let design = read(&format!("format = 2\nname = \"Test\"\n[detail]\nlayout = \"{layout}\"\n")).unwrap();
        (app.now_open, app.themes.found, app.cfg.theme) = (true, vec![("test".into(), Found::Design(Arc::new(design)))], "test".into());
        let cover = app.current.as_ref().unwrap().cover_url(750).unwrap();
        let texture = app.egui_ctx.as_ref().unwrap().load_texture("cover", ColorImage::example(), TextureOptions::LINEAR);
        app.textures.insert(&cover, texture, 4);
    }

    #[test]
    fn only_the_screen_holds_a_frame_back_unless_sixty_are_enough() {
        let mut test = TestApp::new(egui::vec2(1080.0, 720.0));
        let mut gaps = |motion, has_focus| {
            (test.app.cfg.motion, test.viewport.focused, test.app.is_covered) = (motion, Some(has_focus), Some(false));
            test.frame(vec![]);
            [(true, true), (true, false), (false, false)].map(|(on_wayland, is_timed)| test.app.shortest_gap(on_wayland, is_timed))
        };
        assert_eq!(gaps(Motion::Full, true), [UNCHECKED, UNTIMED, UNCHECKED]);
        for (motion, has_focus) in [(Motion::Calm, true), (Motion::Full, false), (Motion::Calm, false)] {
            assert_eq!(gaps(motion, has_focus), [SIXTY, SIXTY, SIXTY - EARLY], "{motion:?}, focus: {has_focus}");
        }
    }

    #[test]
    fn a_frame_that_waits_tells_egui_the_time_after_that() {
        let mut test = TestApp::new(egui::vec2(1080.0, 720.0));
        test.app.cfg.motion = Motion::Calm;
        let mut input = egui::RawInput { time: Some(5.0), ..Default::default() };
        test.app.frame_at = Instant::now();
        test.app.await_screen(&mut input, true);
        assert!((5.016..5.1).contains(&input.time.unwrap()), "{:?}", input.time);
        assert!(test.app.frame_at.elapsed() < Duration::from_millis(5));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_frame_begins_when_the_compositor_asks_for_it() {
        // a busy machine can hold up any try
        let tries: Vec<_> = (0..8).map_while(|_| frames_of_a_compositor()).take_while(|late| !late.is_empty()).collect();
        assert!(tries.len() < 8, "{tries:?}");
    }

    /// Answers what came too late, or nothing where libwayland is not installed.
    #[cfg(target_os = "linux")]
    fn frames_of_a_compositor() -> Option<Vec<String>> {
        use std::io::Write;

        let fake = crate::activation::tests::Fake::new()?;
        let late = std::cell::RefCell::new(Vec::new());
        let in_time = |is_in_time: bool, what: String| if !is_in_time { late.borrow_mut().push(what) };
        let mut test = TestApp::new(egui::vec2(1080.0, 720.0));
        test.frame(vec![]);
        let (mut callback, compositor) = (fake.callback(), fake.compositor.try_clone().unwrap());
        // SAFETY: `fake` holds the window and is dropped at the end, after the app has given back the watch.
        test.app.frame_watch = Some(unsafe { fake.watch() });
        // the time from the last frame to one whose answer comes after so many milliseconds
        let mut held = |test: &mut TestApp, answer: Option<u64>| {
            let last = Instant::now();
            test.app.frame_at = last;
            test.app.frame_watch.as_mut().unwrap().before_present(test.app.frame_at);
            let (mut to, id) = (compositor.try_clone().unwrap(), callback);
            let answer = answer.map(|after| {
                callback += 1;
                std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_millis(after));
                    to.write_all(&[id, 12 << 16, 0].map(u32::to_ne_bytes).concat()).unwrap();
                })
            });
            let mut input = egui::RawInput { time: Some(5.0), ..Default::default() };
            let start = Instant::now();
            test.app.await_screen(&mut input, true);
            let (told, waited) = (input.time.unwrap() - 5.0, (test.app.frame_at - start).as_secs_f64());
            in_time((told - waited).abs() < 0.01, format!("egui is told {told} s of {waited}"));
            answer.map(std::thread::JoinHandle::join);
            test.app.frame_at - last
        };
        for (after, least) in [(0, UNCHECKED), (10, Duration::from_millis(10))] {
            let held = held(&mut test, Some(after));
            assert!(held >= least, "{held:?} for {after} ms");
            in_time(held < ANSWER, format!("{held:?} for {after} ms"));
        }
        assert!(held(&mut test, None) >= ANSWER, "nobody answers");
        let unseen = held(&mut test, None);
        assert!(unseen >= UNTIMED, "{unseen:?} in a window that nobody sees");
        in_time(unseen < ANSWER, format!("{unseen:?} in a window that nobody sees"));
        test.app.frame_watch = None;
        Some(late.into_inner())
    }

    #[test]
    fn covers_are_decoded_for_half_a_picture_at_most() {
        let mut test = TestApp::new(egui::vec2(1080.0, 720.0));
        for (hertz, wanted) in [(60, 6.0), (165, 3.03), (240, 2.083), (500, 2.0)] {
            test.app.screen_gap.gap = Duration::from_secs(1) / hertz;
            let time = test.app.decode_time().as_secs_f64() * 1e3;
            assert!((time - wanted).abs() < 0.01, "{hertz}: {time} ms");
        }
    }

    #[test]
    fn the_time_of_a_picture_follows_the_window_to_another_screen() {
        let mut screen = ScreenGap::default();
        let mut on = |hertz: u32| {
            for frame in 0..200 {
                // every tenth picture is missed
                screen.note(Duration::from_secs(1) / hertz * if frame % 10 == 0 { 2 } else { 1 }, true);
            }
            // the mouse moves in between
            screen.note(Duration::from_millis(1), false);
            screen.note(Duration::from_millis(1), true);
            screen.gap.as_secs_f32() * hertz as f32
        };
        for hertz in [60, 240, 165, 60] {
            let pictures = on(hertz);
            assert!((pictures - 1.0).abs() < 0.03, "{hertz}: {pictures}");
        }
    }

    /// Flood's detail view on this level, at rest except for what the song moves.
    fn open_flood(level: Level) -> TestApp {
        let mut test = TestApp::new(egui::vec2(1440.0, 900.0));
        test.app.cfg.theme = FLOOD.into();
        test.step = 1.0 / 60.0;
        test.app.now_open = true;
        test.frame(vec![]);
        test.wait_for_fonts();
        for id in 1..=4 {
            let url = song(id).cover_url(750).unwrap();
            let texture = test.ctx.load_texture(url.clone(), ColorImage::example(), TextureOptions::LINEAR);
            test.app.textures.insert(&url, texture, 4);
        }
        test.app.stage.painter.set_state(State::Works);
        test.app.info_for = Some(2);
        test.app.lyrics = Some(Lyrics { word_times: Vec::new(), plain: String::new(), synced: vec![(0.0, "Alpha".into()), (150.0, "Beta".into())] });
        test.app.credits = Some(vec![]);
        test.app.stage.view.wish(Wish::Level(level));
        asked(&mut test);
        test
    }

    /// The longest wait of the last few of many frames, as egui is told.
    fn asked(test: &mut TestApp) -> Duration {
        for _ in 0..500 {
            test.frame(vec![]);
        }
        (0..5).map(|_| test.frame(vec![]).repaint).max().unwrap()
    }

    fn is_about(asked: Duration, seconds: f32) -> bool {
        (asked.as_secs_f32() - seconds).abs() < 0.002
    }

    #[test]
    fn the_detail_view_draws_all_frames_with_focus_and_60_without() {
        for level in [Level::Queue, Level::Song, Level::Lyrics] {
            let mut test = open_flood(level);
            let seen = asked(&mut test);
            assert!(is_about(seen, 0.0), "{level:?}: {seen:?}");
            test.viewport.focused = Some(false);
            // What the compositor says about the window, if it says anything.
            for (is_covered, sight, seconds) in [(Some(false), Sight::Unfocused, 0.013), (None, Sight::Unknown, 0.15)] {
                test.app.is_covered = is_covered;
                let seen = asked(&mut test);
                assert_eq!(test.app.sight(), sight);
                assert!(is_about(seen, seconds), "{level:?}, {sight:?}: {seen:?}");
            }
        }
    }

    #[test]
    fn a_paused_detail_view_wakes_twice_a_second() {
        for level in [Level::Queue, Level::Song, Level::Lyrics] {
            let mut test = open_flood(level);
            test.app.playing = false;
            let seen = asked(&mut test);
            assert!(is_about(seen, 0.5), "{level:?}: {seen:?}");
        }
    }

    #[test]
    fn calm_draws_the_song_level_a_few_times_a_second() {
        let of = |level| {
            let mut test = open_flood(level);
            test.app.cfg.motion = Motion::Calm;
            asked(&mut test).as_secs_f32()
        };
        let song = of(Level::Song);
        assert!((1.0 / 50.0..=0.252).contains(&song), "{song}");
        let lyrics = of(Level::Lyrics);
        assert!((lyrics - 0.013).abs() < 0.002, "{lyrics}");
    }

    #[test]
    fn nothing_moves_in_a_hidden_window_while_music_plays() {
        type Open = fn(&mut App);
        let views: [(&str, Open); 7] = [
            ("a relief", open_relief),
            ("a timeline", |app| open_detail(app, "levels timeline")),
            ("both", |app| open_detail(app, "relief levels timeline")),
            ("lyrics", |app| {
                (app.now_open, app.info_for) = (true, Some(2));
                app.lyrics = Some(Lyrics { word_times: Vec::new(), plain: String::new(), synced: vec![(0.0, "Alpha".into()), (150.0, "Beta".into())] });
            }),
            ("a spinner", |app| (app.now_open, app.lyrics) = (true, None)),
            ("a fluid backdrop", |app| app.cfg.fluid_backdrop = true),
            ("Winamp", |app| app.cfg.winamp.enabled = true),
        ];
        for (name, open) in views {
            let mut test = TestApp::new(egui::vec2(1080.0, 720.0));
            open(&mut test.app);
            // what comes to an end by itself, such as the colours of a new song
            let settle = |test: &mut TestApp| (0..60).map(|_| test.frame(vec![]).repaint).last().unwrap();
            let seen = settle(&mut test);
            assert!(seen < Duration::from_millis(100), "{name}: {seen:?}");
            assert_eq!(test.app.sight(), Sight::Full);

            test.app.window_hidden = true;
            let hidden = settle(&mut test);
            assert_eq!(test.app.sight(), Sight::Hidden);
            assert!(hidden.abs_diff(Duration::from_millis(500)) <= Duration::from_millis(1), "{name}: {hidden:?}");

            test.app.window_hidden = false;
            assert!(test.frame(vec![]).repaint < Duration::from_millis(100), "{name}");
        }
    }
}
