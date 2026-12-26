//! How much of the window can be seen, and how often it is drawn for that.

use std::time::Duration;

use eframe::egui;

use super::{ui, App};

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

/// The time from one frame of a view to the next, while something in it `moves` or not.
pub fn pace(sight: Sight, is_detail: bool, moves: bool) -> Duration {
    match sight {
        _ if !moves => ui::IDLE_REPAINT,
        Sight::Hidden => ui::IDLE_REPAINT,
        Sight::Unknown => Duration::from_millis(150),
        Sight::Full => Duration::from_millis(if is_detail { 16 } else { 33 }),
        Sight::Unfocused => Duration::from_millis(if is_detail { 33 } else { 66 }),
    }
}

/// The shortest time between two frames on Wayland, where the app draws without vsync (see `main`): no
/// faster than a screen can show.
const SCREEN_GAP: Duration = Duration::from_micros(6_900);
/// The shortest time with a flood or a relief, on every system: egui draws at every movement of the mouse,
/// and each frame has its price.
const EFFECT_GAP: Duration = Duration::from_micros(16_667);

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

    /// The time that passes between two frames at least, whatever asks for them.
    pub(super) fn shortest_gap(&self, on_wayland: bool) -> Duration {
        let of_screen = if on_wayland { SCREEN_GAP } else { Duration::ZERO };
        if self.front.is_some() || self.stage.is_open { EFFECT_GAP } else { of_screen }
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
    use std::time::Instant;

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
        let ms = |sight, is_detail, moves| pace(sight, is_detail, moves).as_millis();
        assert_eq!((ms(Sight::Full, false, true), ms(Sight::Full, true, true)), (33, 16));
        assert_eq!((ms(Sight::Unfocused, false, true), ms(Sight::Unfocused, true, true)), (66, 33));
        assert_eq!(ms(Sight::Unknown, true, true), 150);
        assert_eq!((ms(Sight::Hidden, true, true), ms(Sight::Full, true, false)), (500, 500));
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
    fn the_mouse_over_a_relief_draws_at_most_sixty_times() {
        let mut test = TestApp::new(egui::vec2(1080.0, 720.0));
        test.frame(vec![]);
        let of_glass = [true, false].map(|on_wayland| test.app.shortest_gap(on_wayland));
        assert_eq!(of_glass, [SCREEN_GAP, Duration::ZERO]);
        open_relief(&mut test.app);
        test.frame(vec![]);
        assert_eq!([true, false].map(|on_wayland| test.app.shortest_gap(on_wayland)), [Duration::from_micros(16_667); 2]);
        test.app.now_open = false;
        test.frame(vec![]);
        assert_eq!([true, false].map(|on_wayland| test.app.shortest_gap(on_wayland)), of_glass);
        test.app.now_open = true;
        test.frame(vec![]);
        test.app.cfg.winamp.enabled = true;
        test.frame(vec![]);
        assert_eq!(test.app.shortest_gap(false), Duration::ZERO, "the WinAMP look has no relief");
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

    /// The longest wait of the last few of many frames.
    fn asked(test: &mut TestApp) -> Duration {
        for _ in 0..500 {
            test.frame(vec![]);
        }
        (0..5).map(|_| { test.app.position_at = Instant::now(); test.frame(vec![]).repaint }).max().unwrap()
    }

    fn is_about(asked: Duration, seconds: f32) -> bool {
        (asked.as_secs_f32() - seconds).abs() < 0.002
    }

    #[test]
    fn the_detail_view_draws_60_frames_with_focus_and_30_without() {
        for level in [Level::Queue, Level::Song, Level::Lyrics] {
            let mut test = open_flood(level);
            let seen = asked(&mut test);
            assert!(is_about(seen, 1.0 / 60.0), "{level:?}: {seen:?}");
            test.viewport.focused = Some(false);
            // What the compositor says about the window, if it says anything.
            for (is_covered, sight, seconds) in [(Some(false), Sight::Unfocused, 1.0 / 30.0), (None, Sight::Unknown, 0.15)] {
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
        assert!((lyrics - 1.0 / 60.0).abs() < 0.002, "{lyrics}");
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
