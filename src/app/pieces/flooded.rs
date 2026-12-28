//! The flood of the main view, from frame to frame.

use std::time::{Duration, Instant};

use eframe::egui::{self, LayerId};

use super::App;
#[cfg(debug_assertions)]
use crate::flood::Shore;
use crate::flood::{edge_at, mesh, Edge, Flood, Hole, Now, Side, Tide};
use crate::flood_gl::{Frame, Painter, State, SOFT};
use crate::theme::color::Duo;
use crate::theme::{file_look, files};
use crate::theme::read::Background;
use crate::ui;

/// How long the place that was sought holds against the old one, which the player can still report.
const SEEK: Duration = Duration::from_secs(2);
/// How long, in seconds, the length of a song can be missing before the flood goes.
const MISSING: f64 = 0.5;

/// Belongs to one window.
#[derive(Default)]
pub struct Flooded {
    pub painter: Painter,
    /// Whether the flood in this frame moves, if there is one.
    pub moves: Option<bool>,
    /// The front in this frame, if there is a flood.
    pub(super) edge: Option<Edge>,
    flood: Flood,
    /// Which of egui's passes drew the flood last.
    pass: Option<u64>,
    /// The song, how much of it was played and when that was known last.
    known: Option<(u64, f32, f64)>,
    sought: Option<Sought>,
    #[cfg(debug_assertions)]
    pub pictures: Option<std::path::PathBuf>,
    /// Those of this frame.
    #[cfg(test)]
    pub(super) holes: Vec<Hole>,
    /// The floods of this frame, each with its covers.
    #[cfg(test)]
    pub(super) sides: Vec<(Side, Vec<Hole>)>,
}

struct Sought {
    song: Option<u64>,
    position: f64,
    at: Instant,
    /// The seconds of music since then, up to the last frame, and when that was.
    played: f64,
    seen: Instant,
}

/// The two colours that a view with a flood is painted in, as [`crate::theme::Look::in_flood`] has them.
fn ground() -> Option<Duo> {
    file_look().duo.map(Duo::apart)
}

impl App {
    /// Whether a view with this background gets a flood.
    pub(in crate::app) fn has_flood(&self, background: Background) -> bool {
        background == Background::Flood && self.flooded.painter.state() != State::Failed
    }

    /// Before the first frame of a window, with its context current.
    pub(in crate::app) fn meet_driver(&mut self, gl: &eframe::glow::Context) {
        if let Err(why) = crate::cover3d::shader_header(gl) {
            self.flooded.painter.give_up(why);
        } else if !self.cfg.winamp.enabled && self.themes.design(files::chosen(&self.cfg.theme)).main.background == Background::Flood {
            self.flooded.painter.prepare(gl);
        }
    }

    pub(in crate::app) fn note_seek(&mut self, position: f64) {
        let now = Instant::now();
        self.flooded.sought = Some(Sought { song: self.song_id(), position, at: now, played: 0.0, seen: now });
    }

    /// A song starts, which can be the same one again.
    pub(in crate::app) fn forget_seek(&mut self) {
        self.flooded.sought = None;
    }

    /// Where the front of this frame crosses the height `y`. `None` without a flood.
    pub(super) fn front_at(&self, screen: egui::Rect, y: f32) -> Option<f32> {
        self.flooded.edge.as_ref().map(|edge| edge_at(edge, screen, y))
    }

    fn song_id(&self) -> Option<u64> {
        self.current.as_ref().map(|track| track.id)
    }

    /// The covers in the main view since the last call, but not what lies above it.
    pub(super) fn take_holes(&mut self) -> Vec<Hole> {
        self.egui_ctx.as_ref().map(ui::take_covers).unwrap_or_default()
    }

    /// Where the flood is now, in a view with this background.
    pub(super) fn step_flood(&mut self, ctx: &egui::Context, background: Background) -> Option<Tide> {
        if !self.has_flood(background) {
            return None;
        }
        let ground = ground()?;
        let pass = ctx.cumulative_pass_nr();
        if self.flooded.pass.is_none_or(|last| pass > last + 1) {
            self.flooded.flood = Flood::default();
            self.flooded.known = None;
        }
        self.flooded.pass = Some(pass);
        let (time, dt) = ctx.input(|input| (input.time, input.unstable_dt));
        let now = Now {
            song: self.song_id(),
            share: self.played_share(time),
            is_dragged: self.scrubbing,
            playing: self.playing && !self.finished,
            ground,
            amount: self.motion_amount(),
        };
        let tide = self.flooded.flood.step(now, dt, ctx.screen_rect(), &self.pulse);
        self.flooded.moves = Some(tide.moves);
        Some(tide)
    }

    /// Not a number while nobody knows how long the song is.
    fn played_share(&mut self, time: f64) -> f32 {
        let song = self.song_id();
        let share = (self.place_in_song() / self.duration).clamp(0.0, 1.0) as f32;
        if self.duration > 0.0 && share.is_finite() {
            self.flooded.known = song.map(|song| (song, share, time));
            return share;
        }
        let known = self.flooded.known.filter(|(of, _, at)| Some(*of) == song && time - at < MISSING);
        known.map_or(f32::NAN, |(_, share, _)| share)
    }

    fn place_in_song(&mut self) -> f64 {
        let heard = self.heard_position();
        if self.scrubbing { self.scrub } else { heard }
    }

    /// The place that was sought, until the player has reported one from there.
    pub(super) fn sought_place(&mut self) -> Option<f64> {
        let song = self.song_id();
        let mut sought = self.flooded.sought.take().filter(|sought| sought.song == song && sought.at.elapsed() < SEEK)?;
        let since = std::mem::replace(&mut sought.seen, Instant::now()).elapsed();
        if self.playing {
            sought.played += since.as_secs_f64();
        }
        // a stream that has to load first stands at the place that was sought
        let reach = sought.position - 1.0..=sought.position + sought.played + 1.0;
        let is_there = self.position != sought.position && reach.contains(&self.position);
        let place = (!is_there).then_some(sought.position);
        self.flooded.sought = Some(sought);
        place
    }

    /// Once a frame, whatever has been drawn: a wall that moved before may have left with its design.
    pub(in crate::app) fn tidy_flood(&mut self, ctx: &egui::Context) {
        self.flooded.painter.free_page(&ctx.layer_painter(LayerId::background()));
    }

    /// Goes over everything that the view has painted, and below what lies above it.
    pub(super) fn paint_flood(&mut self, ctx: &egui::Context, tide: &Tide, floods: Vec<(Side, Vec<Hole>)>) {
        #[cfg(test)]
        {
            self.flooded.holes = floods.iter().flat_map(|(_, holes)| holes.clone()).collect();
            self.flooded.sides = floods.clone();
        }
        let screen = ctx.screen_rect();
        // Without shaders the window is arranged differently, so that has to be known before a song plays.
        let is_needed = self.flooded.painter.state() == State::Untried || tide.edge.iter().any(|x| *x > screen.left());
        let Some(ground) = ground().filter(|_| is_needed) else { return };
        #[cfg(debug_assertions)]
        if let Some(folder) = self.flooded.pictures.take() {
            describe(&folder, ctx, tide, &floods, ground);
            self.flooded.painter.keep_pictures(folder);
        }
        for (side, holes) in floods {
            let mesh = mesh(&tide.edge.map(|x| x + SOFT), screen, &holes);
            self.flooded.painter.flood(&ctx.layer_painter(LayerId::background()), Frame { screen, edge: tide.edge, mesh, side, ground, flood: tide.flood });
        }
    }
}

/// Writes down where the flood is, for a script that checks the pictures of this frame.
#[cfg(debug_assertions)]
fn describe(folder: &std::path::Path, ctx: &egui::Context, tide: &Tide, floods: &[(Side, Vec<Hole>)], ground: Duo) {
    let duo = |duo: Duo|[duo.dark, duo.light].map(|color| [color.r(), color.g(), color.b()]);
    let rect = |rect: egui::Rect| [rect.left(), rect.top(), rect.right(), rect.bottom()];
    let size = ctx.screen_rect().size() * ctx.pixels_per_point();
    let floods = floods.iter().map(|(side, holes)| {
        let (name, shore) = match side {
            Side::Everywhere => ("everywhere", None),
            Side::LeftOf(shore) => ("left", Some(shore)),
            Side::RightOf(shore) => ("right", Some(shore)),
        };
        let tiles = |shore: &Shore| shore.tiles.iter().map(|tile| rect(*tile)).collect::<Vec<_>>();
        serde_json::json!({
            "side": name,
            "wall": shore.map(|shore| serde_json::json!({ "area": rect(shore.area), "edge": shore.edge.to_vec(), "mirrored": shore.mirrored, "tiles": tiles(shore) })),
            "holes": holes.iter().map(|hole| serde_json::json!({ "rect": rect(hole.rect), "radius": hole.radius, "clip": rect(hole.clip) })).collect::<Vec<_>>(),
        })
    });
    let text = serde_json::json!({
        "size": [size.x.round(), size.y.round()],
        "pixels_per_point": ctx.pixels_per_point(),
        "front": tide.front,
        "edge": tide.edge.to_vec(),
        "ground": duo(ground),
        "flood": duo(tide.flood),
        "floods": floods.collect::<Vec<_>>(),
    });
    if let Err(error) = std::fs::create_dir_all(folder).and_then(|()| std::fs::write(folder.join("flood.json"), text.to_string())) {
        log::warn!("{}: {error}", folder.display());
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use eframe::egui::{pos2, vec2, Color32, ColorImage, Event, Modifiers, MouseWheelUnit, Rect, Shape, TextureOptions};

    use super::super::drawer::Drawer;
    use super::super::own_colors::cover_arrives;
    use super::super::tests::{flood, glass, only, place, WINDOW};
    use super::*;
    use crate::animcover::Covers;
    use crate::app::test_app::{song, Drawn, TestApp};
    use crate::app::sight::Sight;
    use crate::app::{PlAction, View, COVER_NOW, COVER_ROW};
    use crate::audio::{Audio, AudioEv};
    use crate::config::Motion;
    use crate::jam::room::{Entry, Play, Room};
    use crate::model::{ActivityMonth, Artist, Lyrics, Rewind};
    use crate::theme::color::duo_for;
    use crate::theme::files::FLOOD;
    use crate::theme::look;
    use crate::theme::read::{self, read, Design};

    const RED: [Color32; 3] = [Color32::from_rgb(185, 60, 60), Color32::from_rgb(200, 90, 50), Color32::from_rgb(150, 40, 90)];
    const BLUE: [Color32; 3] = [Color32::from_rgb(60, 90, 185), Color32::from_rgb(100, 80, 185), Color32::from_rgb(60, 120, 170)];

    fn floods(drawn: &Drawn) -> Vec<usize> {
        let places = drawn.shapes.iter().enumerate().filter(|(_, clipped)| matches!(clipped.shape, Shape::Callback(_)));
        places.map(|(place, _)| place).collect()
    }

    fn frames(test: &mut TestApp, count: usize) -> Drawn {
        for _ in 1..count {
            test.frame(vec![]);
        }
        test.frame(vec![])
    }

    fn front(test: &TestApp) -> f32 {
        test.app.front.expect("the view has a flood")
    }

    /// What can be seen of each cover.
    fn holes(test: &TestApp) -> Vec<Rect> {
        test.app.flooded.holes.iter().map(|hole| hole.rect.intersect(hole.clip)).collect()
    }

    /// Every picture that is painted, with its opacity in the colour.
    fn pictures(drawn: &Drawn) -> Vec<(Rect, Color32)> {
        let picture = |shape: &Shape| match shape {
            Shape::Rect(rect) if rect.brush.is_some() => Some((rect.rect, rect.fill)),
            _ => None,
        };
        drawn.shapes.iter().filter_map(|clipped| picture(&clipped.shape)).collect()
    }

    fn load_url(test: &mut TestApp, url: &str) {
        let texture = test.ctx.load_texture(url, ColorImage::new([1, 1], Color32::RED), TextureOptions::LINEAR);
        test.app.insert_texture(url, texture);
    }

    /// Gives the app a picture of this song in this size.
    fn load(test: &mut TestApp, id: u64, size: u32) {
        load_url(test, &song(id).cover_url(size).unwrap());
    }

    /// The song's cover has these colours.
    fn paint(test: &mut TestApp, id: u64, palette: [Color32; 3]) {
        let now = test.app.current.replace(song(id));
        cover_arrives(test, palette);
        test.app.current = now;
    }

    fn play(test: &mut TestApp, id: u64) {
        test.app.queue_index = id as usize - 1;
        test.app.current = Some(song(id));
        test.app.position = 0.0;
        test.app.track_changed = Instant::now();
    }

    /// Song 2 plays, and everything has arrived.
    fn in_blue(mut test: TestApp) -> TestApp {
        paint(&mut test, 2, BLUE);
        frames(&mut test, 30);
        test
    }

    fn painted() -> Duo {
        file_look().duo.expect("the look of a duo")
    }

    /// Flood as a file of the user.
    fn own_flood(more: &str) -> Design {
        let text = read::FLOOD_TEXT.replace("[motion]\n", &format!("{more}[motion]\n"));
        read(&text).unwrap_or_else(|problem| panic!("{problem}"))
    }

    #[test]
    fn the_flood_is_the_last_thing_in_the_main_view() {
        let mut test = flood(WINDOW);
        test.open_songs(4);
        let drawn = frames(&mut test, 2);
        assert_eq!(floods(&drawn), [drawn.shapes.len() - 1]);

        test.app.toast = Some(("Saved".into(), Instant::now()));
        let drawn = frames(&mut test, 3);
        let is_toast = |shape: &Shape| matches!(shape, Shape::Text(text) if text.galley.text() == "Saved");
        let toast = drawn.shapes.iter().position(|clipped| is_toast(&clipped.shape)).expect("a note");
        assert!(matches!(floods(&drawn)[..], [flood] if flood < toast));

        test.app.toast = None;
        test.app.cover3d = Default::default();
        test.app.now_open = true;
        assert!(floods(&frames(&mut test, 2)).is_empty(), "in the detail view");
        assert!(floods(&frames(&mut glass(), 2)).is_empty(), "in Glass");
    }

    #[test]
    fn a_song_that_has_not_begun_has_no_flood() {
        let mut test = flood(WINDOW);
        test.app.flooded.painter.set_state(State::Works);
        (test.app.playing, test.app.position) = (false, 0.0);
        let drawn = frames(&mut test, 30);
        assert!(floods(&drawn).is_empty() && front(&test) == 0.0);
    }

    #[test]
    fn the_shaders_are_tried_in_the_first_frame_whatever_plays() {
        type Set = fn(&mut App);
        let scenes: [(&str, Set); 2] = [("no song", |app| app.current = None), ("at the start", |app| (app.playing, app.position) = (false, 0.0))];
        for (name, set) in scenes {
            let mut test = TestApp::new(WINDOW);
            test.app.cfg.theme = FLOOD.into();
            set(&mut test.app);
            let first = test.frame(vec![]);
            assert_eq!(floods(&first).len(), 2, "{name}: those of the relief as well");
            assert!(floods(&frames(&mut test, 3)).len() == 2, "{name}: nobody knows yet");
            test.app.flooded.painter.set_state(State::Works);
            test.app.stage.painter.set_state(State::Works);
            assert!(floods(&frames(&mut test, 2)).is_empty(), "{name}: there is nothing to draw");
        }
    }

    #[test]
    fn a_cover_that_is_not_there_has_no_hole() {
        let mut test = flood(WINDOW);
        test.open_songs(40);
        frames(&mut test, 2);
        assert_eq!(holes(&test), []);

        for id in 1..=40 {
            load(&mut test, id, COVER_ROW);
        }
        load(&mut test, 2, 750);
        let page = frames(&mut test, 2);
        let cover = place(&test, "cover");
        let row = only(&page, "Song 3").center().y;
        let found = holes(&test);
        let is_cover = |hole: &Rect| hole.min.distance(cover.min) < 1.0 && hole.max.distance(cover.max) < 1.0;
        assert!(found.iter().any(is_cover), "{cover:?} in {found:?}");
        assert!(found.iter().any(|hole| hole.size() == vec2(36.0, 36.0) && (hole.center().y - row).abs() < 3.0), "{found:?}");

        let wheel = Event::MouseWheel { unit: MouseWheelUnit::Point, delta: vec2(0.0, -180.0), modifiers: Modifiers::NONE };
        let pointer = place(&test, "content").center();
        test.frame(vec![Event::PointerMoved(pointer), wheel]);
        frames(&mut test, 10);
        // a list draws a little beyond its edge
        let content = place(&test, "content").expand(4.0);
        let rows: Vec<Rect> = holes(&test).into_iter().filter(|hole| !is_cover(hole)).collect();
        assert!(rows.iter().all(|hole| content.contains_rect(*hole)), "{rows:?} in {content:?}");
        assert!(rows.iter().any(|hole| hole.is_positive() && hole.height() < 35.0), "none is cut off: {rows:?}");

        let mut test = flood(WINDOW);
        test.app.open_playlist = None;
        frames(&mut test, 2);
        assert_eq!(holes(&test).len(), 1, "the liked songs on the first page: {:?}", holes(&test));
    }

    #[test]
    fn a_hole_lies_where_egui_paints_the_cover() {
        for scale in [1.0, 1.25, 1.5] {
            let mut test = flood(WINDOW);
            test.pixels_per_point = scale;
            test.open_songs(40);
            for id in 1..=40 {
                load(&mut test, id, COVER_ROW);
            }
            load(&mut test, 2, 750);
            frames(&mut test, 3);
            assert!(test.app.flooded.holes.len() > 5);
            for hole in &test.app.flooded.holes {
                let sides = [hole.rect.left(), hole.rect.top(), hole.rect.right(), hole.rect.bottom()].map(|side| side * scale);
                assert!(sides.iter().all(|side| (side - side.round()).abs() < 1e-3), "{sides:?} at {scale}");
            }
        }
    }

    /// The flood would show the ground that egui has mixed into it as a dark square.
    #[test]
    fn no_picture_of_the_rewind_fades_in_the_flood() {
        let artist = |id: u64| Artist { id, name: format!("Artist {id}"), picture: Some(format!("artist-{id}")) };
        let month = |month| ActivityMonth { year: 2026, month, title: "May".into(), streams: 40, artists: (1..=3).map(|id| (artist(id), 10 - id)).collect() };
        for (mut test, is_flooded) in [(flood(vec2(1440.0, 1800.0)), true), (glass(), false)] {
            test.app.playlists[0].square_image = Some("own".into());
            let urls = (1..=3).flat_map(|id| [320, 160].map(|size| artist(id).picture_url(size).unwrap()));
            for url in urls.chain(test.app.playlists[0].cover_url()) {
                load_url(&mut test, &url);
            }
            test.app.view = View::Rewind;
            test.app.rewind = Some(Rewind { year: 2026, years: vec![2026], months: vec![month(4), month(5)], playlists: vec![test.app.playlists[0].clone()] });
            let mut seen = Vec::new();
            let mut fades = false;
            for age in [10, 450, 600, 850, 1100, 3000] {
                test.app.rewind_since = Instant::now() - Duration::from_millis(age);
                let painted = pictures(&test.frame(vec![]));
                fades |= painted.iter().any(|(_, color)| *color != Color32::WHITE);
                let without = holes(&test).into_iter().find(|hole| !painted.iter().any(|(rect, _)| rect.expand(1.0).contains_rect(*hole)));
                assert_eq!(without, None, "nothing is painted there after {age} ms");
                seen.push(painted.len());
            }
            assert!(seen[0] < seen[1] && seen[1] < seen[5], "they come in one after the other: {seen:?}");
            assert_eq!(fades, !is_flooded);
        }
    }

    #[test]
    fn covers_in_menus_and_dialogs_make_no_holes() {
        let mut test = flood(WINDOW);
        test.app.playlists[0].square_image = Some("own".into());
        let url = test.app.playlists[0].cover_url().unwrap();
        load_url(&mut test, &url);
        frames(&mut test, 2);
        let before = holes(&test);
        assert_eq!(before.len(), 2);
        let playlist = test.app.playlists[0].clone();
        test.app.apply_pl_action(playlist, PlAction::Edit);
        let drawn = frames(&mut test, 3);
        assert!(test.app.dialog.is_some() && floods(&drawn).len() == 1);
        assert_eq!(holes(&test), before);

        test.app.dialog = None;
        for id in 1..=6 {
            load(&mut test, id, COVER_ROW);
        }
        frames(&mut test, 2);
        let before = holes(&test);
        test.app.open_drawer(Drawer::Queue);
        let drawn = frames(&mut test, 5);
        assert!(pictures(&drawn).len() > before.len(), "the queue has covers of its own");
        assert_eq!(holes(&test), before, "with the queue open");
    }

    #[test]
    fn the_colours_change_hard_with_the_song() {
        let mut test = in_blue(flood(WINDOW));
        paint(&mut test, 3, RED);
        assert_eq!(painted(), duo_for(BLUE).unwrap());
        play(&mut test, 3);
        test.frame(vec![]);
        assert_eq!((painted(), look().background), (duo_for(RED).unwrap(), duo_for(RED).unwrap().dark));
        let (shader, view) = (ground().unwrap(), file_look().in_flood().duo.unwrap());
        assert_eq!((shader.dark, shader.light), (view.dark, view.light));

        let mut test = in_blue(glass());
        paint(&mut test, 3, RED);
        let before = look().accent;
        play(&mut test, 3);
        frames(&mut test, 3);
        let between = look().accent;
        frames(&mut test, 30);
        assert!(before != between && between != look().accent, "Glass glides");
    }

    #[test]
    fn the_flood_of_the_last_song_keeps_its_colours() {
        let mut test = in_blue(flood(WINDOW));
        paint(&mut test, 3, RED);
        let settled = front(&test);
        play(&mut test, 3);
        let drawn = frames(&mut test, 4);
        assert!(front(&test) < settled && front(&test) > 100.0 && floods(&drawn).len() == 1);
        test.app.position = 100.0;
        frames(&mut test, 20);
        assert!((front(&test) - settled).abs() < 1.0);
    }

    #[test]
    fn the_colours_of_the_next_song_are_known_before_it_starts() {
        let pixels: Vec<u8> = (0..64 * 64).flat_map(|i| if i % 3 == 0 { [185, 60, 60, 255] } else { [90, 20, 40, 255] }).collect();
        let next = song(3).cover_url(COVER_NOW).unwrap();
        for (mut test, wanted) in [(flood(WINDOW), true), (glass(), false)] {
            let ctx = test.ctx.clone();
            test.app.cover_arrived(&ctx, &next, &pixels, [64, 64]);
            test.app.cover_arrived(&ctx, &song(4).cover_url(COVER_NOW).unwrap(), &pixels, [64, 64]);
            test.frame(vec![]);
            assert_eq!(test.app.cover_colors.get(&next).is_some(), wanted);
            assert!(test.app.cover_colors.get(&song(4).cover_url(COVER_NOW).unwrap()).is_none(), "that one is not next");
        }
    }

    #[test]
    fn a_cover_that_was_there_before_is_decoded_once_for_its_colours() {
        let mut test = flood(WINDOW);
        let asked = std::cell::RefCell::new(Vec::new());
        let decode = |url: &str| {
            asked.borrow_mut().push(url.to_owned());
            Some(image::RgbaImage::from_pixel(8, 8, image::Rgba([185, 60, 60, 255])))
        };
        test.app.learn_next_colors(decode);
        assert!(asked.borrow().is_empty(), "its picture has not come yet");
        load(&mut test, 3, COVER_NOW);
        test.app.learn_next_colors(|url| {
            decode(url);
            None
        });
        test.app.learn_next_colors(decode);
        assert_eq!(asked.borrow().len(), 1, "a picture that cannot be read is not tried again");
        test.app.queue_index = 2;
        load(&mut test, 4, COVER_NOW);
        test.app.learn_next_colors(decode);
        test.app.learn_next_colors(decode);
        assert_eq!(asked.borrow()[1..], [song(4).cover_url(COVER_NOW).unwrap()]);
        assert!(test.app.cover_colors.get(&asked.borrow()[1]).is_some());
    }

    #[test]
    fn every_frame_looks_for_the_colours_of_the_next_song() {
        for (mut test, wanted) in [(flood(WINDOW), true), (glass(), false)] {
            load(&mut test, 3, COVER_NOW);
            // a slow frame leaves it to the next one
            let is_asked = (0..50).any(|_| {
                test.frame(vec![]);
                test.app.colors_tried.is_some()
            });
            assert_eq!(is_asked, wanted);
        }
    }

    #[test]
    fn an_animated_cover_rests_where_nobody_sees_it() {
        // Flood does not show it in either view, and the other one has the detail view of Glass.
        let own = || {
            let mut test = TestApp::new(WINDOW);
            let (without_detail, _) = read::FLOOD_TEXT.split_once("[detail]").unwrap();
            test.pick(read(without_detail).unwrap());
            test.frame(vec![]);
            test
        };
        for (mut test, in_main, in_detail) in [(flood(WINDOW), None, None), (own(), Some(true), Some(false)), (glass(), Some(false), Some(false))] {
            test.app.current.as_mut().unwrap().album.as_mut().unwrap().video_cover = Some("own".into());
            test.app.animated = Covers::of_song(2);
            frames(&mut test, 2);
            assert_eq!(test.app.animated.is_paused(), in_main);
            test.app.now_open = true;
            frames(&mut test, 2);
            assert_eq!(test.app.animated.is_paused(), in_detail, "in the detail view");
        }
    }

    #[test]
    fn colours_that_come_late_glide() {
        let mut test = in_blue(flood(WINDOW));
        let before = painted();
        play(&mut test, 3);
        frames(&mut test, 3);
        assert_eq!(painted(), before, "nobody knows the new ones yet");
        paint(&mut test, 3, RED);
        frames(&mut test, 2);
        let (between, after) = (painted(), duo_for(RED).unwrap());
        assert!(between != before && between != after, "{between:?}");
        frames(&mut test, 2);
        assert_eq!(painted(), after, "0.3 seconds later");
    }

    #[test]
    fn a_window_opened_again_has_the_colours_of_its_song() {
        for (theme, start) in [("Glass", glass as fn() -> TestApp), ("Flood", || flood(WINDOW))] {
            for in_the_tray in [false, true] {
                let mut test = in_blue(start());
                frames(&mut test, 100);
                if !in_the_tray {
                    play(&mut test, 3);
                    frames(&mut test, 2);
                }
                paint(&mut test, 3, RED);
                frames(&mut test, 2);
                test.step = 0.001;
                test.reopen(|test| if in_the_tray { play(test, 3) });
                test.wait_for_fonts();
                let colors = |test: &TestApp| (test.app.bg_colors, test.app.cover_ends, file_look());
                let seen = colors(&test);
                test.step = 0.1;
                frames(&mut test, 200);
                assert!(seen == colors(&test), "{theme}, the song changed in the tray: {in_the_tray}");
            }
        }
    }

    #[test]
    fn colours_that_come_late_into_a_new_window_are_there_at_once() {
        for (theme, start) in [("Glass", glass as fn() -> TestApp), ("Flood", || flood(WINDOW))] {
            for frames_before in [1, 30] {
                let mut test = in_blue(start());
                frames(&mut test, 100);
                test.reopen(|test| play(test, 3));
                test.wait_for_fonts();
                frames(&mut test, frames_before);
                paint(&mut test, 3, RED);
                test.step = 0.001;
                frames(&mut test, 1);
                let colors = |test: &TestApp| (test.app.bg_colors, test.app.cover_ends, file_look());
                let seen = colors(&test);
                test.step = 0.1;
                frames(&mut test, 200);
                assert!(seen == colors(&test), "{theme}, after {frames_before} frames");
                glides_to(&mut test, 2, theme);
            }
        }
    }

    #[test]
    fn a_cover_that_never_comes_does_not_stop_the_glides_of_other_songs() {
        for (theme, start) in [("Glass", glass as fn() -> TestApp), ("Flood", || flood(WINDOW))] {
            for is_late in [false, true] {
                let mut test = in_blue(start());
                test.reopen(|test| play(test, 3));
                test.wait_for_fonts();
                frames(&mut test, 30);
                if is_late {
                    play(&mut test, 4);
                    frames(&mut test, 3);
                }
                paint(&mut test, 4, RED);
                glides_to(&mut test, 4, theme);
            }
        }
    }

    /// Plays a song whose colours are known.
    #[track_caller]
    fn glides_to(test: &mut TestApp, id: u64, theme: &str) {
        let before = test.app.bg_colors;
        play(test, id);
        test.step = 0.1;
        frames(test, 4);
        let between = test.app.bg_colors;
        frames(test, 200);
        assert!(between != before && between != test.app.bg_colors, "{theme}: it jumped");
    }

    #[test]
    fn a_new_window_tries_the_shaders_again() {
        let mut test = flood(WINDOW);
        test.app.flooded.painter.set_state(State::Failed);
        frames(&mut test, 2);
        test.app.closing_to_tray = true;
        test.app.detach();
        assert_eq!(test.app.flooded.painter.state(), State::Untried);
        test.app.attach(&eframe::CreationContext::_new_kittest(test.ctx.clone()));
        assert_eq!(floods(&frames(&mut test, 5)).len(), 2, "those of the relief as well");
    }

    #[test]
    fn without_shaders_flood_is_glass() {
        const NOTE: &str = "cannot draw the flood";
        let mut test = flood(WINDOW);
        test.app.settings_open = true;
        test.app.settings_tab = crate::app::SettingsTab::Appearance;
        assert!(!frames(&mut test, 3).contains(NOTE));
        test.app.flooded.painter.set_state(State::Failed);
        let drawn = frames(&mut test, 3);
        assert!(std::sync::Arc::ptr_eq(&test.app.design, read::glass()) && test.app.front.is_none());
        assert!(drawn.contains(NOTE) && floods(&drawn).is_empty());
        assert_eq!(test.app.cfg.theme, FLOOD);

        let mut test = TestApp::new(WINDOW);
        test.pick(own_flood(""));
        test.app.stage.painter.set_state(State::Works);
        frames(&mut test, 3);
        let places = test.app.rects.places.clone();
        test.app.flooded.painter.set_state(State::Failed);
        let drawn = frames(&mut test, 3);
        assert_eq!(test.app.rects.places, places);
        assert!(floods(&drawn).is_empty() && test.app.front.is_none());
        let ground = |clipped: &egui::epaint::ClippedShape| matches!(&clipped.shape, Shape::Rect(rect) if rect.rect.size() == WINDOW && rect.fill == painted().dark);
        assert!(drawn.shapes.iter().any(ground));
    }

    #[test]
    fn the_flood_goes_on_below_the_detail_view() {
        let mut test = flood(WINDOW);
        frames(&mut test, 20);
        assert!((front(&test) - 720.0).abs() < 1.0);
        test.app.now_open = true;
        test.app.position = 180.0;
        frames(&mut test, 20);
        assert_eq!((test.app.front, floods(&test.frame(vec![])).len()), (None, 0), "nobody sees it");
        test.app.now_open = false;
        test.frame(vec![]);
        assert!((front(&test) - 1296.0).abs() < 1.0, "{}", front(&test));
    }

    #[test]
    fn the_flood_starts_afresh_after_a_design_without_one() {
        let mut test = flood(WINDOW);
        frames(&mut test, 20);
        test.app.flooded.painter.set_state(State::Failed);
        test.app.position = 180.0;
        frames(&mut test, 5);
        assert_eq!(test.app.front, None);
        test.app.flooded.painter.set_state(State::Untried);
        test.step = 0.01;
        test.wait_for_fonts();
        assert!(front(&test) < 600.0, "it went on from where it was: {}", front(&test));
        frames(&mut test, 200);
        assert!((front(&test) - 1296.0).abs() < 1.0);
    }

    #[test]
    fn a_place_that_was_sought_holds_until_the_player_is_there() {
        let mut test = flood(WINDOW);
        frames(&mut test, 20);
        test.app.seek(180.0);
        frames(&mut test, 20);
        let there = front(&test);
        assert!((there - 1296.0).abs() < 5.0, "{there}");
        // reported before the player had read the seek
        test.app.position = 100.2;
        test.frame(vec![]);
        assert!((front(&test) - there).abs() < 5.0, "{}", front(&test));
        test.app.position = 180.3;
        test.frame(vec![]);
        assert!((front(&test) - there).abs() < 5.0);
        test.app.seek(20.0);
        play(&mut test, 3);
        frames(&mut test, 30);
        assert!(front(&test) < 5.0, "it was a place in another song: {}", front(&test));
    }

    /// As if the last seek had been this long ago.
    fn wait_after_seek(test: &mut TestApp, millis: u64) {
        let sought = test.app.flooded.sought.as_mut().expect("a place that was sought");
        sought.at -= Duration::from_millis(millis);
        sought.seen -= Duration::from_millis(millis);
    }

    #[test]
    fn a_place_that_was_sought_does_not_hold_for_ever() {
        let mut test = flood(WINDOW);
        test.app.seek(180.0);
        test.app.position = 100.0;
        frames(&mut test, 20);
        assert!((front(&test) - 1296.0).abs() < 5.0, "{}", front(&test));
        wait_after_seek(&mut test, 2000);
        frames(&mut test, 20);
        assert!((front(&test) - 720.0).abs() < 5.0, "{}", front(&test));
    }

    #[test]
    fn the_front_waits_for_a_slow_stream() {
        let mut test = flood(WINDOW);
        test.app.seek(180.0);
        frames(&mut test, 20);
        for (position, millis) in [(180.0, 1200), (100.0, 0), (180.0, 0)] {
            test.app.position = position;
            wait_after_seek(&mut test, millis);
            for _ in 0..10 {
                test.frame(vec![]);
                assert!((front(&test) - 1296.0).abs() < 1.0, "{} at {position}, {millis} ms later", front(&test));
            }
        }

        test.app.seek(180.0);
        wait_after_seek(&mut test, 1700);
        test.app.position = 180.5;
        frames(&mut test, 10);
        assert!((front(&test) - 1299.6).abs() < 1.0, "it plays now, a little late: {}", front(&test));
    }

    #[test]
    fn a_pause_soon_after_a_seek_leaves_the_front_where_it_is() {
        let mut test = flood(WINDOW);
        test.app.seek(180.0);
        frames(&mut test, 20);
        wait_after_seek(&mut test, 1500);
        test.app.position = 181.5;
        frames(&mut test, 20);
        let there = front(&test);
        assert!((there - 1306.8).abs() < 1.0, "{there}");
        test.app.playing = false;
        for _ in 0..10 {
            test.frame(vec![]);
            assert!((front(&test) - there).abs() < 0.5, "{} after {there}", front(&test));
        }
        test.app.position = 100.0;
        frames(&mut test, 10);
        assert!((front(&test) - 1296.0).abs() < 1.0, "an old report: {}", front(&test));
    }

    #[test]
    fn back_to_the_start_in_a_jam_is_a_place_that_was_sought() {
        let mut test = flood(WINDOW);
        test.app.join_silent_jam();
        let mut room = Room::new();
        room.queue.push(Entry { id: ([1; 8], 1), track: song(2), added_by: [1; 8], duration_ms: None });
        room.play = Play::Paused { entry: ([1; 8], 1), pos: 100.0 };
        test.app.jam.as_mut().unwrap().room = std::sync::Arc::new(room);
        test.app.seek(180.0);
        frames(&mut test, 20);
        assert!((front(&test) - 1296.0).abs() < 1.0);
        test.app.previous();
        frames(&mut test, 20);
        assert!(front(&test) < 5.0, "{}", front(&test));
    }

    #[test]
    fn a_song_that_starts_again_starts_at_the_edge() {
        type Start = fn(&mut App);
        let starts: [(&str, Start); 2] = [
            ("by the user", |app| app.start_current(crate::app::elsewhere::By::Hand)),
            ("by the player", |app| {
                app.audio = Audio::that_says(AudioEv::Started {
                    track: Box::new(song(2)),
                    duration: 200.0,
                    quality: String::new(),
                    auto: true,
                    fade: 0.0,
                    playing: true,
                    start: 0.0,
                    codec: None,
                    rate: 44100,
                    channels: 2,
                    bits: None,
                    decoded_rate: 44100,
                    loudness: None,
                    out_rate: 44100,
                    out_format: String::new(),
                });
            }),
        ];
        for (name, start) in starts {
            let mut test = flood(WINDOW);
            test.app.seek(199.0);
            frames(&mut test, 20);
            assert!(front(&test) > 1400.0);
            start(&mut test.app);
            frames(&mut test, 30);
            assert!(front(&test) < 5.0, "{name}: {}", front(&test));
        }
    }

    #[test]
    fn a_length_that_is_missing_for_a_moment_moves_nothing() {
        let mut test = flood(WINDOW);
        frames(&mut test, 20);
        let before = front(&test);
        test.app.duration = 0.0;
        frames(&mut test, 2);
        assert_eq!(front(&test), before);
        frames(&mut test, 20);
        assert!(front(&test) < 1.0, "nobody knows how long the song is");
    }

    #[test]
    fn the_flood_is_drawn_no_more_often_than_it_has_to_be() {
        type Set = fn(&mut App);
        let scenes: [(&str, Set); 5] = [
            ("a song", |_| {}),
            ("a note", |app| app.toast = Some(("Saved".into(), Instant::now()))),
            ("a spinner", |app| app.open_playlist.as_mut().unwrap().loading = true),
            ("colours that glide", |app| {
                app.cfg.theme_from_cover = !app.cfg.theme_from_cover;
            }),
            ("the rings around the settings", |app| {
                app.window_opened = Instant::now() - Duration::from_secs_f32(crate::app::REWIND_CALL_AFTER + 0.5);
                app.today = || (2026, 12);
            }),
        ];
        for (name, set) in scenes {
            for (sight, gap) in [(Some(true), 0), (Some(false), 150)] {
                let mut test = in_blue(flood(WINDOW));
                test.open_songs(0);
                test.app.cfg.sidebar_expanded = true;
                frames(&mut test, 20);
                test.viewport.focused = sight;
                frames(&mut test, 3);
                set(&mut test.app);
                // egui fades a new note in at full speed, for a twelfth of a second
                test.step = 0.033;
                let repaint = frames(&mut test, 5).repaint;
                assert!(repaint.abs_diff(Duration::from_millis(gap)) <= Duration::from_millis(1), "{name}, {sight:?}: {repaint:?}");
            }
        }
        let mut test = in_blue(flood(WINDOW));
        test.app.playing = false;
        let repaint = frames(&mut test, 30).repaint;
        assert!(repaint.abs_diff(Duration::from_millis(500)) <= Duration::from_millis(1), "at rest: {repaint:?}");

        let mut test = in_blue(flood(WINDOW));
        test.app.now_open = true;
        let repaint = frames(&mut test, 30).repaint;
        assert!(repaint < Duration::from_millis(20), "in the detail view after it: {repaint:?}");
    }

    /// The least seconds between two frames on a screen with 240 Hz.
    fn gap(test: &TestApp) -> f64 {
        test.app.shortest_gap(true, true).as_secs_f64().max(1.0 / 240.0)
    }

    /// Draws for a second as egui does: at each of so many movements of the mouse, and when the app has asked for it.
    fn frames_in_a_second(test: &mut TestApp, movements: u32) -> u32 {
        let mut due = test.frame(vec![]).repaint.as_secs_f64();
        let (mut now, mut moved, mut drawn) = (0.0, 0, 0);
        loop {
            let movement = |moved: u32| f64::from(moved) / f64::from(movements);
            let next = if moved < movements { due.min(movement(moved)) } else { due }.max(now + gap(test));
            if next > 1.0 {
                return drawn;
            }
            let mut events = Vec::new();
            while moved < movements && movement(moved) <= next {
                events.push(Event::PointerMoved(pos2(300.0 + moved as f32, 400.0)));
                moved += 1;
            }
            test.step = next - now;
            (now, due) = (next, next + test.frame(events).repaint.as_secs_f64());
            drawn += 1;
        }
    }

    /// Draws when it was asked for, and says when the next frame is.
    fn frame_after(test: &mut TestApp, due: Duration) -> Duration {
        test.step = due.as_secs_f64().max(gap(test));
        test.frame(vec![]).repaint
    }

    #[test]
    fn the_backdrop_of_another_song_fades_in_its_time_with_a_flood_in_view() {
        for (name, mut test) in [("Glass", glass()), ("Flood", flood(WINDOW))] {
            frames(&mut test, 30);
            test.app.wall_t = 0.0;
            let (mut due, mut passed) = (Duration::ZERO, 0.0);
            while test.app.wall_t < 1.0 && passed < 5.0 {
                due = frame_after(&mut test, due);
                passed += test.step;
            }
            let wanted = f64::from(test.app.bg_glide.secs());
            assert!((passed - wanted).abs() < 0.1, "{passed} s instead of {wanted} in {name}");
        }
    }

    #[test]
    fn the_backdrop_does_not_jump_when_something_wakes_the_window_after_a_rest() {
        for (name, mut test) in [("Glass", glass()), ("Flood", flood(WINDOW))] {
            test.app.playing = false;
            let mut due = Duration::ZERO;
            for _ in 0..600 {
                due = frame_after(&mut test, due);
            }
            assert!(due > Duration::from_millis(400), "{name} does not rest: {due:?}");
            test.app.wall_t = 0.0;
            test.ctx.request_repaint();
            frame_after(&mut test, due);
            let first = test.app.wall_t * test.app.bg_glide.secs().max(0.8);
            assert!((first - 1.0 / 60.0).abs() < 1e-4, "{first} s of the fade at once in {name}");
        }
    }

    /// The lyrics in the drawer go to a line 20 further on: the part of the way done in the first frame, and
    /// the seconds until 90 % of it are. With `is_woken`, the first frame comes from outside, as after a media key.
    fn glide(mut test: TestApp, has_focus: bool, playing: bool, is_woken: bool) -> (f32, f64) {
        test.app.lyrics = Some(Lyrics { word_times: Vec::new(), plain: String::new(), synced: (0..40).map(|i| (f64::from(i) * 5.0, format!("Line {i}"))).collect() });
        test.app.info_for = Some(2);
        test.app.open_drawer(Drawer::Text);
        test.app.position = 12.0;
        test.app.playing = playing;
        test.viewport.focused = Some(has_focus);
        let mut due = Duration::ZERO;
        for _ in 0..600 {
            due = frame_after(&mut test, due);
        }
        let from = test.app.drawer_lyrics.scroll();
        test.app.position = 112.0;
        if is_woken {
            test.ctx.request_repaint();
        }
        let (mut passed, mut places) = (0.0, Vec::new());
        while passed < 4.0 {
            due = frame_after(&mut test, due);
            passed += if places.is_empty() { 0.0 } else { test.step };
            places.push((passed, test.app.drawer_lyrics.scroll() - from));
        }
        let way = places[places.len() - 1].1;
        assert!(way > 500.0, "{way}");
        (places[0].1 / way, places.iter().find(|(_, done)| done / way > 0.9).unwrap().0)
    }

    #[test]
    fn lyrics_glide_over_a_flood_as_fast_as_in_glass() {
        for playing in [true, false] {
            for has_focus in [true, false] {
                let (in_glass, in_flood) = (glide(glass(), has_focus, playing, false).1, glide(flood(WINDOW), has_focus, playing, false).1);
                assert!((0.3..0.42).contains(&in_glass), "{in_glass} s in Glass, focus {has_focus}, playing {playing}");
                // without focus a frame comes every 150 ms
                let late = if has_focus { 0.05 } else { 0.2 };
                assert!((in_flood - in_glass).abs() < late, "{in_flood} s and {in_glass} s in Glass, focus {has_focus}, playing {playing}");
            }
        }
    }

    #[test]
    fn lyrics_do_not_jump_when_they_start_to_glide_after_a_rest() {
        for is_woken in [false, true] {
            for (name, test) in [("Glass", glass()), ("Flood", flood(WINDOW))] {
                let first = glide(test, true, false, is_woken).0;
                assert!(first < 0.15, "{first} of the way at once in {name}, woken {is_woken}");
            }
        }
    }

    #[test]
    fn calm_is_a_straight_front_that_still_moves_on() {
        let mut test = flood(WINDOW);
        frames(&mut test, 30);
        let ctx = test.ctx.clone();
        let tide = |test: &mut TestApp| {
            frames(test, 20);
            test.app.step_flood(&ctx, Background::Flood).unwrap()
        };
        let is_straight = |tide: &Tide| tide.edge.iter().all(|x| *x == tide.front);
        assert!(!is_straight(&tide(&mut test)), "Full is what a new user has");
        test.app.cfg.motion = Motion::Calm;
        for (position, wanted) in [(100.0, 720.0), (150.0, 1080.0)] {
            test.app.position = position;
            let tide = tide(&mut test);
            assert!(is_straight(&tide) && (tide.front - wanted).abs() < 1.0, "{} at {position} s", tide.front);
        }
    }

    #[test]
    fn a_drag_that_is_given_up_does_not_run_on_from_an_old_report() {
        let mut test = flood(WINDOW);
        (test.app.playing, test.app.position) = (true, 110.0);
        let now = Instant::now();
        test.app.heard.put(110.0);
        test.app.heard.date(110.0, now);
        test.app.heard.report(110.0, now);
        test.app.frame_at = now;
        test.app.place_in_song();
        (test.app.scrubbing, test.app.scrub) = (true, 150.0);
        assert_eq!(test.app.place_in_song(), 150.0);
        test.app.scrubbing = false;
        test.app.frame_at = now + Duration::from_millis(400);
        assert_eq!(test.app.place_in_song(), 110.0, "it stands until the next report");
    }

    #[test]
    fn a_settled_flood_asks_for_two_frames_a_second() {
        let mut test = in_blue(flood(WINDOW));
        assert!(frames_in_a_second(&mut test, 0) > 230, "while music plays");
        test.app.playing = false;
        frames_in_a_second(&mut test, 0);
        frames_in_a_second(&mut test, 0);
        assert_eq!(frames_in_a_second(&mut test, 0), 2);
        let repaint = test.frame(vec![]).repaint;
        assert!(repaint.abs_diff(Duration::from_millis(500)) <= Duration::from_millis(1), "{repaint:?}");
    }

    #[test]
    fn a_hidden_flood_is_drawn_twice_a_second() {
        let mut test = in_blue(flood(WINDOW));
        test.app.window_hidden = true;
        assert_eq!((frames_in_a_second(&mut test, 0), test.app.sight()), (2, Sight::Hidden));
        play(&mut test, 3);
        assert_eq!(frames_in_a_second(&mut test, 0), 2, "while the last flood runs out");
        test.app.window_hidden = false;
        assert!(frames_in_a_second(&mut test, 0) > 230);
    }

    #[test]
    fn in_calm_moving_the_mouse_draws_at_most_sixty_times() {
        let mut test = in_blue(flood(WINDOW));
        test.app.cfg.motion = Motion::Calm;
        let drawn = frames_in_a_second(&mut test, 144);
        assert!((55..=61).contains(&drawn), "{drawn}");
        test.app.playing = false;
        frames_in_a_second(&mut test, 144);
        let drawn = frames_in_a_second(&mut test, 1000);
        assert!((55..=61).contains(&drawn), "{drawn} while nothing plays");
        for mut test in [glass(), in_blue(flood(WINDOW))] {
            assert!(frames_in_a_second(&mut test, 1000) > 230);
        }
    }

    #[test]
    fn the_app_waits_between_two_frames_with_a_flood() {
        let mut test = flood(WINDOW);
        (test.is_live, test.app.cfg.motion) = (true, Motion::Calm);
        test.frame(vec![]);
        let start = test.app.frame_at;
        frames(&mut test, 6);
        let passed = test.app.frame_at - start;
        assert!(passed >= 6 * Duration::from_micros(14_600), "{passed:?}");
    }

    #[test]
    fn the_motion_of_a_theme_is_how_far_the_front_moves() {
        for (amount, is_straight) in [("1.0", false), ("0.0", true)] {
            let mut test = TestApp::new(WINDOW);
            test.pick(read(&read::FLOOD_TEXT.replace("amount = 1.0", &format!("amount = {amount}"))).unwrap());
            frames(&mut test, 30);
            let ctx = test.ctx.clone();
            let tide = test.app.step_flood(&ctx, Background::Flood).unwrap();
            assert_eq!(tide.edge.iter().all(|x| *x == tide.front), is_straight, "{amount}");
        }
    }
}
