//! The covers of the detail view as fields of blocks that rise with the music.

use eframe::egui::{self, Color32, ColorImage, Id, LayerId, Pos2, Rect, Sense, TextureId, TextureOptions, Vec2};

use super::stage::Goal;
use super::Want;
use crate::app::sight::Sight;
use crate::app::{App, COVER_NOW};
use crate::config::Motion;
use crate::model::Track;
use crate::relief::{self, Cover, Rung, Scene};
use crate::relief_gl::{Frame, State};
use crate::theme::layout::{inside, Drawing};
use crate::theme::parts::{Element, Options, Piece};
use crate::theme::read::{has, Background, View};
use crate::theme::{look, window_ground};
use crate::timeline::TOUCHABLE_FAR;
use crate::ui;

fn has_relief(drawing: &Drawing) -> bool {
    has(drawing, &|piece| piece.element == Element::Relief)
}

/// Whether anything in it moves by itself: a relief or a timeline.
pub fn has_stage(view: &View, width: f32) -> bool {
    has(view.drawing(width), &|piece| matches!(piece.element, Element::Relief | Element::Timeline))
}

impl App {
    /// Whether an animated cover runs in one of the drawings of a view. The relief is made from the still picture.
    /// `has_backdrop`: a view that asks for it has the cover behind everything.
    pub(in crate::app) fn shows_video(&self, view: &View, drawing: &Drawing, has_backdrop: bool) -> bool {
        let shows_backdrop = has_backdrop && matches!(view.background, Background::Cover | Background::Fluid);
        let has_effects = |piece: &Piece| matches!(piece.options, Options::Cover { effects: true, .. });
        !self.has_flood(view.background) && (!has_relief(drawing) || shows_backdrop || has(drawing, &has_effects))
    }

    /// Whether one runs in some window, with the settings that the design has.
    pub(in crate::app) fn can_show_video(&self) -> bool {
        let design = &self.design;
        let runs = |view: &View| view.drawings().any(|drawing| self.shows_video(view, drawing, design.colors.follows_cover()));
        runs(&design.main) || runs(&design.detail)
    }

    /// How much the user and the design want of what moves with the music.
    pub(super) fn motion_amount(&self) -> f32 {
        match self.cfg.motion {
            Motion::Full => self.design.motion,
            Motion::Calm => 0.0,
        }
    }

    /// `cell` is the whole area, with the padding.
    pub(super) fn piece_relief(&mut self, ui: &mut egui::Ui, piece: &Piece, cell: Rect) {
        let Some(track) = self.current.clone() else { return self.piece_cover(ui, piece, false, false) };
        let ctx = ui.ctx().clone();
        let screen = ctx.screen_rect();
        let (time, gap, pointer) = ctx.input(|input| (input.time, input.unstable_dt, input.pointer.latest_pos()));
        let mouse = pointer.map_or(Vec2::ZERO, |at| (at - screen.min) / screen.size() * 2.0 - Vec2::splat(1.0));
        let goal = Goal {
            is_live: self.playing && !self.finished,
            rises: self.cfg.cover_relief,
            mouse: mouse.clamp(Vec2::splat(-1.0), Vec2::splat(1.0)),
            amount: self.motion_amount(),
            far: self.stage.far(),
        };

        let opens = self.stage.opens || self.stage.song.is_none();
        let place = self.place();
        let last_place = self.stage.place.replace(place);
        if self.stage.painter.take_failure() {
            self.stage.ladder.failed();
        }
        if opens {
            self.stage.ladder.opened(time);
        } else if self.stage.asked && self.sight() == Sight::Full {
            self.stage.ladder.note(gap, time);
        }

        let mut scene = Scene {
            window: screen.size(),
            area: inside(cell, &piece.style.padding, screen.size()).y_range(),
            focus: 0.0,
            closeness: self.stage.closeness(),
            far: goal.far,
            mouse: Vec2::ZERO,
            // it sways slowly, which is a movement too
            time: if goal.amount > 0.0 { time } else { 0.0 },
        };
        self.stage.relief = Some(scene.area);
        let risen = relief::cover(&scene, 0.0, 1.0, None, relief::Rung::Fine);
        self.load_cover(Rect::from_center_size(risen.center, Vec2::splat(risen.size)));
        let picture = self.relief_picture(&ctx, &track);
        let rung = self.stage.ladder.rung().filter(|_| self.stage.painter.state() != State::Failed);
        let is_row = scene.far > TOUCHABLE_FAR;
        let Some(rung) = rung.filter(|_| is_row || picture.is_some()) else {
            self.stage.lie_flat(&track, goal);
            if is_row {
                let covers = self.queue_covers(ui, &scene, None);
                Self::paint_flat(ui, &covers);
                return self.paint_remover(ui);
            }
            self.piece_cover(ui, piece, false, false);
            return self.click_relief(ui, ui.max_rect(), track.id);
        };
        // the flat cover takes over from here if the next one is late
        if let Some(url) = self.loaded_cover(&track).filter(|url| self.shown_covers.get(&ui.id()) != Some(url)) {
            self.shown_covers.insert(ui.id(), url);
        }

        if opens {
            self.stage.settle(&track, goal);
        } else {
            if let Some(last) = self.stage.song.as_ref().map(|song| song.id).filter(|last| *last != track.id) {
                // another queue is there if the last song is not at its place any more
                let last_place = last_place.filter(|place| self.song_at(*place).is_some_and(|(_, song)| song.id == last));
                self.stage.change(&track, last_place.is_none_or(|last| place >= last));
            }
            self.stage.step(ui::glide_time(&ctx), goal);
        }
        if self.stage.moves {
            ui::repaint_in(&ctx, std::time::Duration::ZERO);
        }

        (scene.focus, scene.mouse) = (self.stage.focus, self.stage.mouse);
        let covers = match picture.filter(|_| !is_row) {
            Some(picture) => self.place_covers(ui, &scene, rung, (&track, picture)),
            None => self.queue_covers(ui, &scene, Some(rung)),
        };
        let middle = Pos2::new(screen.center().x, risen.center.y);
        let half = covers.iter().fold(Vec2::splat(1.0), |half, (cover, _)| {
            let bounds = cover.bounds();
            half.max((bounds.min - middle).abs()).max((bounds.max - middle).abs())
        });
        let (rings, bands) = (relief::rings(&self.pulse, goal.amount), relief::bands(&self.pulse, goal.amount));
        self.stage.painter.paint(ui.painter(), Rect::from_center_size(middle, half * 2.0), Frame { covers, rings, bands, rung, time, opacity: ui.opacity() });
        self.stage.is_painted = true;
        if is_row {
            self.paint_remover(ui);
        }
    }

    /// All that can be seen, the `current` one last and with its click.
    fn place_covers(&mut self, ui: &egui::Ui, scene: &Scene, rung: Rung, current: (&Track, TextureId)) -> Vec<(Cover, TextureId)> {
        let mut covers = Vec::new();
        #[cfg(test)]
        self.stage.drawn.clear();
        for away in self.stage.places() {
            let song = if away == 0 {
                Some(current.0)
            } else {
                self.stage.passing(away).or_else(|| self.neighbour(away).filter(|song| !self.stage.is_passing(song.id)))
            };
            let Some(song) = song.cloned() else { continue };
            let on_axis = self.stage.on_axis(away, song.id);
            let cover = relief::cover(scene, away as f32, self.stage.risen(away, song.id), on_axis, rung);
            if away == 0 {
                self.click_relief(ui, cover.body(), song.id);
                covers.push((cover, current.1));
            } else {
                if let Some(url) = song.cover_url(COVER_NOW).filter(|_| self.loaded_cover(&song).is_none()) {
                    self.request_cover(&url);
                }
                covers.extend(self.relief_picture(ui.ctx(), &song).map(|picture| (cover, picture)));
            }
            #[cfg(test)]
            self.stage.drawn.push((song.id, cover));
        }
        covers
    }

    /// Once a frame, whatever has been drawn: the detail view may have been closed.
    pub(in crate::app) fn tidy_stage(&mut self, ctx: &egui::Context) {
        self.stage.opens_on.take_if(|_| !self.now_open);
        self.tidy_waves(Some(ctx.cumulative_pass_nr()));
        if !std::mem::take(&mut self.stage.is_painted) {
            self.stage.painter.free(&ctx.layer_painter(LayerId::background()));
        }
    }

    /// In the main view, so that the detail view does not begin with a stutter.
    pub(super) fn prepare_relief(&self, ui: &egui::Ui) {
        if self.stage.painter.state() == State::Untried && has_relief(self.design.detail.drawing(ui.ctx().screen_rect().width())) {
            self.stage.painter.prepare(ui.painter());
        }
    }

    fn click_relief(&mut self, ui: &egui::Ui, area: Rect, song: u64) {
        let resp = ui.interact(area, Id::new(("relief", song)), Sense::click());
        ui::pointer_on_hover(&resp);
        if resp.clicked() {
            self.wants.push(Want::Play);
        }
    }

    /// The song that many places from the current one.
    fn neighbour(&self, away: i32) -> Option<&Track> {
        self.song_at(self.heard_place()?.checked_add_signed(away as isize)?).map(|(_, song)| song)
    }

    pub(super) fn loaded_cover(&self, track: &Track) -> Option<String> {
        [750, COVER_NOW].into_iter().filter_map(|size| track.cover_url(size)).find(|url| self.textures.contains_key(url))
    }

    /// One colour for a song that has no cover, `None` for one that is not loaded.
    pub(super) fn relief_picture(&mut self, ctx: &egui::Context, track: &Track) -> Option<TextureId> {
        if track.cover_url(COVER_NOW).is_some() {
            return self.textures.get(&self.loaded_cover(track)?).map(egui::TextureHandle::id);
        }
        let color = window_ground(self.design.detail.background).color.blend(look().card_hover).to_opaque();
        let is_new = self.stage.blank.as_ref().is_none_or(|(of, _)| *of != color);
        if is_new {
            self.stage.blank = Some((color, one_color(ctx, color)));
        }
        self.stage.blank.as_ref().map(|(_, texture)| texture.id())
    }
}

fn one_color(ctx: &egui::Context, color: Color32) -> egui::TextureHandle {
    ctx.load_texture("no-cover", ColorImage::new([1, 1], color), TextureOptions::LINEAR)
}

#[cfg(test)]
pub mod tests {
    use std::time::Duration;

    use eframe::egui::{pos2, vec2, Event, Modifiers, PointerButton, Shape};

    use super::super::detail::tests::{detailed, effects, load, pictures, play};
    use super::super::tests::{flood, WINDOW};
    use super::*;
    use crate::app::test_app::{song, Drawn, TestApp};
    use crate::config::RepeatMode;
    use crate::net::Cmd;
    use crate::pulse::BANDS;
    use crate::timeline::{Level, Wish};

    const RELIEF: &str = "layout = \"relief\"\n";
    const ON_COVER: Pos2 = pos2(720.0, 340.0);

    /// Playing song 2 with music, all covers there and everything arrived.
    fn relief(detail: &str) -> TestApp {
        let mut test = detailed(detail);
        for id in 1..=4 {
            load(&mut test, id, 750);
        }
        test.app.stage.painter.set_state(State::Works);
        test.app.playing = true;
        test.step = 1.0 / 60.0;
        frames(&mut test, 240);
        test
    }

    fn frames(test: &mut TestApp, count: usize) -> Drawn {
        for _ in 1..count {
            test.frame(vec![]);
        }
        test.frame(vec![])
    }

    fn cover(test: &TestApp, song: u64) -> relief::Cover {
        test.app.stage.drawn.iter().find(|(id, _)| *id == song).unwrap_or_else(|| panic!("song {song} is not drawn")).1
    }

    /// The time and the covers of each frame, as the app draws them while these things happen.
    #[allow(clippy::type_complexity)]
    pub fn covers_of_a_glide(window: Vec2) -> Vec<(&'static str, Vec<(f64, Vec<relief::Cover>)>)> {
        type Do = fn(&mut TestApp);
        let events: [(&str, f32, Do); 8] = [
            ("open", 3.0, |_| {}),
            ("next", 3.0, |test| play(test, 3)),
            ("previous", 3.0, |test| play(test, 2)),
            ("pause", 5.0, |test| test.app.playing = false),
            ("resume", 5.0, |test| test.app.playing = true),
            ("pause for a moment", 0.7, |test| test.app.playing = false),
            ("and on", 3.0, |test| test.app.playing = true),
            ("a song far away", 3.0, |test| play(test, 4)),
        ];
        let mut test = relief(RELIEF);
        test.window = window;
        frames(&mut test, 2);
        let mut count = 0_u32;
        let mut record = |test: &mut TestApp, seconds: f32| {
            let frame = |_| {
                test.frame(vec![]);
                count += 1;
                (f64::from(count) / 60.0, test.app.stage.drawn.iter().map(|(_, cover)| *cover).collect())
            };
            (0..(seconds * 60.0) as u32).map(frame).collect()
        };
        events
            .into_iter()
            .map(|(name, seconds, happens)| {
                happens(&mut test);
                (name, record(&mut test, seconds))
            })
            .collect()
    }

    #[test]
    fn the_relief_is_one_callback_centred_on_the_window() {
        for detail in [RELIEF, "rows = [\"200\", \"1fr\"]\nlayout = \"title\\nrelief\"\n"] {
            let mut test = relief(detail);
            let places = effects(&test.frame(vec![]));
            assert_eq!(places.len(), 1, "{detail}");
            let middle = places[0].center();
            if detail == RELIEF {
                assert!((middle - pos2(720.0, 0.365 * WINDOW.y)).length() < 0.01, "{detail}: {middle}");
            } else {
                assert!((middle.x - 720.0).abs() < 0.01 && cover(&test, 2).body().top() > 199.9, "{detail}: {middle}");
            }
            assert!(places[0].expand(0.01).contains_rect(cover(&test, 2).bounds()));
        }
    }

    #[test]
    fn no_cover_lies_behind_floods_title_row() {
        for window in [vec2(480.0, 300.0), vec2(640.0, 400.0), vec2(720.0, 300.0), vec2(700.0, 500.0), vec2(899.0, 600.0), vec2(900.0, 600.0), WINDOW] {
            let mut test = flood(window);
            for id in 1..=4 {
                load(&mut test, id, 750);
            }
            test.app.now_open = true;
            test.step = 1.0 / 60.0;
            test.frame(vec![]);
            for (level, playing) in [Level::Queue, Level::Song, Level::Lyrics].into_iter().flat_map(|level| [(level, false), (level, true)]) {
                test.app.stage.view.wish(Wish::Level(level));
                test.app.playing = playing;
                for at in [pos2(window.x / 2.0, window.y / 2.0), pos2(window.x, 0.0), pos2(0.0, 0.0)] {
                    test.frame(vec![Event::PointerMoved(at)]);
                    for _ in 0..90 {
                        let drawn = test.frame(vec![]);
                        let rows: Vec<Rect> = test.app.rects.places.iter().filter(|(name, _)| ["title", "title-small", "artist", "tabs", "levels", "close"].contains(&name.as_str())).map(|(_, rect)| *rect).collect();
                        // a button reaches 8 points beyond its text
                        let texts = drawn.shapes.iter().filter_map(|clipped| if let Shape::Text(text) = &clipped.shape { Some(text.visual_bounding_rect()) } else { None });
                        let row: Vec<Rect> = texts.filter(|text| rows.iter().any(|row| row.contains(text.center()))).map(|text| text.expand(8.0)).collect();
                        assert!(row.len() > 3, "{window:?}: {row:?}");
                        for (song, cover) in &test.app.stage.drawn {
                            let cover = cover.body().shrink(0.5);
                            let hit = row.iter().find(|text| text.intersects(cover));
                            assert!(hit.is_none(), "{window:?}, {level:?}, playing {playing}, mouse at {at}: song {song} at {cover:?} meets {hit:?}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn a_click_on_the_relief_plays_or_pauses() {
        let mut test = relief(RELIEF);
        // nothing is heard in a test, but a song that still loads is told what to do then
        test.app.loading = Some(2);
        test.app.autoplay = true;
        test.click(ON_COVER);
        assert!(!test.app.playing);
        test.click(ON_COVER);
        assert!(test.app.playing);
        test.click(pos2(60.0, 340.0));
        assert!(test.app.playing, "beside the cover");
        test.app.stage.painter.set_state(State::Failed);
        test.frame(vec![]);
        test.click(ON_COVER);
        assert!(!test.app.playing, "without shaders");
    }

    #[test]
    fn a_click_never_reaches_another_song_than_the_one_pressed() {
        let mut test = relief(RELIEF);
        test.app.loading = Some(2);
        test.app.autoplay = true;
        let button = |pressed| Event::PointerButton { pos: ON_COVER, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
        test.frame(vec![Event::PointerMoved(ON_COVER)]);
        test.frame(vec![button(true)]);
        play(&mut test, 3);
        // the new cover is below the pointer by then, and egui still takes it for a click
        frames(&mut test, 30);
        assert!(cover(&test, 3).body().contains(ON_COVER));
        test.frame(vec![button(false)]);
        test.frame(vec![]);
        assert!(test.app.playing);
    }

    #[cfg(feature = "animated-covers")]
    #[test]
    fn an_animated_cover_runs_only_where_it_is_seen() {
        use crate::animcover::Covers;
        const SEEN: &str = "layout = \"relief cover\"\n[detail.cover]\neffects = true\n";
        let views = [
            ("a relief", "background = \"#123456\"\nlayout = \"relief\"\n", false),
            ("a small cover", "background = \"#123456\"\nlayout = \"relief cover\"\n", false),
            ("a cover with effects", &*format!("background = \"#123456\"\n{SEEN}"), true),
            ("a backdrop", "background = \"cover\"\nlayout = \"relief\"\n", true),
            ("no relief", "background = \"#123456\"\nlayout = \"cover\"\n", true),
        ];
        for (name, view, runs) in views {
            let mut test = detailed(view);
            test.app.playing = true;
            test.app.current.as_mut().unwrap().album.as_mut().unwrap().video_cover = Some("own".into());
            test.app.animated = Covers::of_song(2);
            for now_open in [true, false, true] {
                test.app.now_open = now_open;
                frames(&mut test, 2);
                assert_eq!(test.app.animated.is_paused(), Some(now_open && !runs), "{name}, open: {now_open}");
            }
            if name == "a backdrop" {
                test.app.cfg.cover_backdrop = false;
                frames(&mut test, 2);
                assert_eq!(test.app.animated.is_paused(), Some(true), "without its backdrop");
            }
        }
    }

    #[test]
    fn without_shaders_the_cover_stands_flat() {
        let mut test = relief(RELIEF);
        let picture = load(&mut test, 2, 750);
        test.app.stage.painter.set_state(State::Failed);
        let drawn = frames(&mut test, 2);
        assert_eq!(effects(&drawn), []);
        assert!(pictures(&drawn).contains(&(WINDOW.y, picture)), "{:?}", pictures(&drawn));

        let mut test = relief(RELIEF);
        for _ in 0..3 {
            assert_eq!(effects(&test.frame(vec![])).len(), 1);
            test.app.stage.painter.fail_target();
        }
        assert_eq!(effects(&test.frame(vec![])), [], "no rung is left");
    }

    #[test]
    fn only_frames_that_were_asked_for_at_full_speed_cost_a_rung() {
        type Before = fn(&mut TestApp, usize);
        let ways: [(&str, f64, bool, Before); 9] = [
            ("a slow card", 0.25, true, |_, _| {}),
            ("a very slow card", 0.9, true, |_, _| {}),
            ("a pause", 0.5, false, |test, _| test.app.playing = false),
            ("Calm", 0.1, false, |test, _| test.app.cfg.motion = Motion::Calm),
            ("hidden", 0.5, false, |test, _| test.app.window_hidden = true),
            ("no focus", 1.0 / 30.0, false, |test, _| (test.viewport.focused, test.app.is_covered) = (Some(false), Some(false))),
            ("nothing known", 0.15, false, |test, _| test.viewport.focused = Some(false)),
            ("hidden and back", 0.5, false, |test, frame| test.app.window_hidden = frame % 2 == 0),
            ("the focus goes and comes", 1.0 / 30.0, false, |test, frame| (test.viewport.focused, test.app.is_covered) = (Some(frame % 2 == 1), Some(false))),
        ];
        for (name, step, steps_down, before) in ways {
            let mut test = relief(RELIEF);
            test.step = step;
            for frame in 0..300 {
                before(&mut test, frame);
                test.frame(vec![]);
            }
            assert_eq!(test.app.stage.ladder.rung() != Some(Rung::Fine), steps_down, "{name}");
        }
    }

    #[test]
    fn a_paused_relief_comes_to_rest() {
        let mut test = relief(RELIEF);
        assert!(frames(&mut test, 1).repaint < Duration::from_millis(40));
        test.app.playing = false;
        assert!(frames(&mut test, 30).repaint < Duration::from_millis(40), "it still sinks");
        let drawn = frames(&mut test, 150);
        assert!(drawn.repaint >= ui::IDLE_REPAINT, "{:?}", drawn.repaint);
        assert_eq!((cover(&test, 2).pitch, cover(&test, 2).yaw), (0.0, 0.0));
    }

    #[test]
    fn a_finished_song_lies_down_like_a_paused_one() {
        let mut test = relief(RELIEF);
        test.app.finished = true;
        frames(&mut test, 240);
        assert!(!test.app.stage.moves && cover(&test, 2).rise == 0.0);
    }

    #[test]
    fn calm_only_turns_with_the_mouse() {
        let mut test = relief(RELIEF);
        test.app.pulse.put(1.0, 1.0, [1.0; BANDS]);
        test.app.cfg.motion = Motion::Calm;
        let still = frames(&mut test, 3);
        // only for the time in the other pieces, as in the main view
        assert!(!test.app.stage.moves && still.repaint >= Duration::from_millis(149), "{:?}", still.repaint);
        let before = cover(&test, 2);
        assert!(before.pitch > 0.8, "it stays tilted");
        frames(&mut test, 60);
        assert_eq!(cover(&test, 2), before);
        let moved = test.frame(vec![Event::PointerMoved(pos2(1300.0, 100.0))]);
        assert!(test.app.stage.moves && moved.repaint < Duration::from_millis(40), "{:?}", moved.repaint);
        assert_eq!(frames(&mut test, 180).repaint, still.repaint);
        assert!(cover(&test, 2).yaw > before.yaw && !test.app.stage.moves);
    }

    #[test]
    fn with_the_setting_off_the_cover_lies_flat_and_costs_no_frames() {
        let mut test = relief(RELIEF);
        test.app.pulse.put(1.0, 1.0, [1.0; BANDS]);
        test.app.cfg.cover_relief = false;
        let drawn = frames(&mut test, 240);
        let flat = cover(&test, 2);
        assert_eq!((flat.rise, flat.pitch, flat.yaw), (0.0, 0.0, 0.0));
        assert!(!test.app.stage.moves && drawn.repaint >= Duration::from_millis(149), "{:?}", drawn.repaint);
        play(&mut test, 3);
        frames(&mut test, 240);
        assert_eq!(cover(&test, 3).rise, 0.0);
        test.app.loading = Some(3);
        test.app.autoplay = true;
        test.click(ON_COVER);
        assert!(!test.app.playing, "a click still pauses");
    }

    #[test]
    fn a_design_without_movement_is_calm() {
        let mut test = relief(RELIEF);
        test.pick(crate::theme::read::read("format = 2\nname = \"Test\"\n[motion]\namount = 0\n[detail]\nlayout = \"relief\"\n").unwrap());
        frames(&mut test, 120);
        assert!(!test.app.stage.moves);
    }

    #[test]
    fn a_window_opened_again_has_a_new_painter() {
        let mut test = relief(RELIEF);
        test.app.closing_to_tray = true;
        test.app.detach();
        assert_eq!(test.app.stage.painter.state(), State::Untried);
        assert!(test.app.stage.pass.is_none() && test.app.stage.blank.is_none());
    }

    #[test]
    fn a_weak_card_stays_on_its_rung_over_the_tray() {
        let mut test = relief(RELIEF);
        test.step = 0.25;
        frames(&mut test, 130);
        assert_eq!(test.app.stage.ladder.rung(), Some(Rung::Coarse));
        test.step = 1.0 / 60.0;
        test.reopen(|_| {});
        for id in 1..=4 {
            load(&mut test, id, 750);
        }
        test.app.stage.painter.set_state(State::Works);
        frames(&mut test, 60);
        assert_eq!((test.app.stage.ladder.rung(), test.app.stage.drawn.is_empty()), (Some(Rung::Coarse), false));
    }

    #[test]
    fn the_target_goes_after_the_view_has_closed() {
        let mut test = relief(RELIEF);
        test.app.stage.painter.hold_target();
        assert_eq!(effects(&test.frame(vec![])).len(), 1, "only the relief");
        test.app.now_open = false;
        // nothing runs the callbacks here, so the target stays and each frame tries again
        for _ in 0..3 {
            assert_eq!(effects(&test.frame(vec![])).len(), 1);
        }
        test.app.stage.painter.drop_target();
        assert_eq!(effects(&test.frame(vec![])), []);
    }

    #[test]
    fn the_shaders_are_ready_before_the_view_opens() {
        let mut test = relief(RELIEF);
        test.app.now_open = false;
        assert_eq!(effects(&frames(&mut test, 2)), []);
        test.app.stage.painter.set_state(State::Untried);
        assert_eq!(effects(&test.frame(vec![])).len(), 1);
        test.app.cfg.theme = crate::theme::files::GLASS.into();
        assert_eq!(effects(&frames(&mut test, 2)), [], "a design without a relief needs none");
    }

    #[test]
    fn a_view_that_opens_is_there_at_once() {
        let mut test = relief(RELIEF);
        test.app.now_open = false;
        frames(&mut test, 5);
        play(&mut test, 3);
        test.app.now_open = true;
        test.frame(vec![]);
        assert_eq!((cover(&test, 3).rise, cover(&test, 3).center.x), (1.0, 720.0));
    }

    #[test]
    fn a_song_change_glides_and_each_song_keeps_its_cover() {
        // the next one, the one before, and one that is no neighbour
        for (to, way) in [(3, 1.0), (1, -1.0), (4, 1.0)] {
            let mut test = relief(RELIEF);
            let before = cover(&test, 2);
            play(&mut test, to);
            test.frame(vec![]);
            assert_eq!(test.app.stage.drawn.iter().filter(|(id, _)| *id == 2).count(), 1, "to {to}");
            let (last, new) = (cover(&test, 2), cover(&test, to));
            assert!((last.center.x - before.center.x).abs() < 150.0 && last.rise > 0.9, "to {to}: {last:?}");
            assert!((new.center.x - 720.0) * way > 1000.0 && new.rise < 0.1, "to {to}: {new:?}");
            frames(&mut test, 20);
            assert!((cover(&test, 2).center.x - 720.0) * way < -500.0, "to {to}");
            frames(&mut test, 240);
            assert_eq!((cover(&test, to).center.x, cover(&test, to).rise), (720.0, 1.0));
        }
    }

    #[test]
    fn a_song_that_comes_back_while_it_leaves_is_drawn_once() {
        let mut test = relief(RELIEF);
        for to in [3, 4, 2] {
            play(&mut test, to);
            for _ in 0..6 {
                test.frame(vec![]);
                let mut ids: Vec<u64> = test.app.stage.drawn.iter().map(|(id, _)| *id).collect();
                ids.sort_unstable();
                assert!(ids.windows(2).all(|two| two[0] != two[1]), "to {to}: {ids:?}");
            }
        }
    }

    #[test]
    fn a_song_comes_from_its_side_in_the_order_of_play() {
        let from = |queue: &[u64], shuffled: Option<Vec<usize>>, places: [usize; 2]| {
            let mut test = relief(RELIEF);
            test.app.queue = queue.iter().map(|id| song(*id)).collect();
            test.app.cfg.shuffle = shuffled.is_some();
            test.app.shuffle_order = shuffled.unwrap_or_default();
            for place in places {
                test.app.shuffle_pos = place;
                test.app.queue_index = if test.app.cfg.shuffle { test.app.shuffle_order[place] } else { place };
                test.app.current = Some(test.app.queue[test.app.queue_index].clone());
                frames(&mut test, if place == places[0] { 240 } else { 1 });
            }
            let current = test.app.current.as_ref().unwrap().id;
            // the current song is drawn last
            assert_eq!(test.app.stage.drawn.last().unwrap().0, current);
            (test.app.stage.drawn.last().unwrap().1.center.x - 720.0).signum()
        };
        assert_eq!([from(&[2, 3, 2], None, [2, 1]), from(&[2, 3, 2], None, [0, 1])], [-1.0, 1.0]);
        assert_eq!([from(&[2, 3, 2, 4], None, [2, 1]), from(&[3, 2, 4, 3], None, [1, 3])], [-1.0, 1.0]);
        let order = || Some(vec![2, 1, 0]);
        assert_eq!([from(&[2, 3, 2], order(), [2, 1]), from(&[2, 3, 2], order(), [0, 1])], [-1.0, 1.0]);
    }

    #[test]
    fn a_new_queue_comes_from_the_right() {
        let mut test = relief(RELIEF);
        test.app.queue = vec![song(7), song(8)];
        load(&mut test, 7, 750);
        (test.app.queue_index, test.app.current) = (0, Some(song(7)));
        test.frame(vec![]);
        assert!(cover(&test, 7).center.x > 1000.0);
    }

    #[test]
    fn a_song_that_the_queue_does_not_know_of_yet_comes_from_the_right() {
        let mut test = relief(RELIEF);
        test.app.current = Some(song(3));
        test.frame(vec![]);
        assert_eq!(test.app.queue_index, 1);
        assert!(cover(&test, 3).center.x > 1000.0);
    }

    #[test]
    fn neighbours_follow_the_order_of_play() {
        let ids = |test: &TestApp| {
            let mut drawn: Vec<(f32, u64)> = test.app.stage.drawn.iter().map(|(id, cover)| (cover.center.x, *id)).collect();
            drawn.sort_by(|a, b| a.0.total_cmp(&b.0));
            drawn.into_iter().map(|(_, id)| id).collect::<Vec<_>>()
        };
        let mut test = relief(RELIEF);
        assert_eq!(ids(&test), [1, 2, 3]);
        assert!([1, 3].iter().all(|id| cover(&test, *id).rise == 0.0 && cover(&test, *id).pitch == 0.0));
        (test.app.cfg.shuffle, test.app.shuffle_order, test.app.shuffle_pos) = (true, vec![3, 1, 0, 2], 1);
        test.frame(vec![]);
        assert_eq!(ids(&test), [4, 2, 1]);
        (test.app.cfg.shuffle, test.app.cfg.repeat) = (false, RepeatMode::All);
        play(&mut test, 1);
        frames(&mut test, 240);
        assert_eq!(ids(&test), [1, 2], "the axis does not wrap around");
        for queue in [vec![song(1)], vec![]] {
            test.app.queue = queue;
            test.frame(vec![]);
            assert_eq!(ids(&test), [1]);
        }
    }

    #[test]
    fn a_late_cover_costs_no_frames_and_rises_when_it_comes() {
        let mut test = relief(RELIEF);
        let last = load(&mut test, 2, 750);
        test.frame(vec![]);
        test.app.queue.push(song(9));
        play(&mut test, 5);
        test.app.current = Some(song(9));
        let drawn = frames(&mut test, 3);
        assert_eq!(effects(&drawn), []);
        assert!(pictures(&drawn).iter().any(|(_, id)| *id == last), "the last cover stays until then");
        assert!(!test.app.stage.moves && drawn.repaint >= Duration::from_millis(149), "{:?}", drawn.repaint);
        load(&mut test, 9, COVER_NOW);
        test.frame(vec![]);
        assert!(cover(&test, 9).rise < 0.1 && cover(&test, 9).center.x == 720.0);
        frames(&mut test, 240);
        assert_eq!(cover(&test, 9).rise, 1.0);
    }

    #[test]
    fn a_song_without_a_cover_is_a_relief_of_one_colour() {
        let mut test = relief(RELIEF);
        test.app.current.as_mut().unwrap().album = None;
        let drawn = frames(&mut test, 2);
        assert_eq!(effects(&drawn).len(), 1);
        let texture = test.app.stage.blank.as_ref().unwrap().1.id();
        frames(&mut test, 2);
        assert_eq!(test.app.stage.blank.as_ref().unwrap().1.id(), texture);
        assert_eq!(cover(&test, 2).rise, 1.0);
    }

    #[test]
    fn the_covers_of_the_neighbours_are_asked_for() {
        let mut test = detailed(RELIEF);
        for id in [2, 3] {
            load(&mut test, id, 750);
        }
        test.app.stage.painter.set_state(State::Works);
        frames(&mut test, 3);
        let asked: Vec<String> = std::iter::from_fn(|| test.commands.try_recv().ok()).filter_map(|cmd| if let Cmd::Image(url) = cmd { Some(url) } else { None }).collect();
        assert!(asked.contains(&song(1).cover_url(COVER_NOW).unwrap()), "{asked:?}");

        let mut test = detailed(RELIEF);
        frames(&mut test, 3);
        let asked: Vec<String> = std::iter::from_fn(|| test.commands.try_recv().ok()).filter_map(|cmd| if let Cmd::Image(url) = cmd { Some(url) } else { None }).collect();
        assert!([2, 3].iter().all(|id| asked.contains(&song(*id).cover_url(750).unwrap())), "{asked:?}");
    }

    #[test]
    fn late_frames_make_the_relief_coarser_only_while_the_window_is_seen() {
        let after = |focused: bool| {
            let mut test = relief(RELIEF);
            test.viewport.focused = Some(focused);
            test.step = 0.05;
            frames(&mut test, 125);
            cover(&test, 2).blocks
        };
        assert_eq!([after(true), after(false)], [44, 88]);
    }

    #[test]
    fn what_lies_on_the_relief_is_drawn_after_it() {
        for detail in ["layout = \"title bar\"\n[detail.bar]\nlayout = \"relief\"\n", "layout = \"bar\"\n[detail.bar]\nlayout = \"title\\nrelief\"\n"] {
            let mut test = relief(detail);
            let drawn = test.frame(vec![]);
            let callback = drawn.shapes.iter().position(|clipped| matches!(clipped.shape, Shape::Callback(_))).unwrap();
            let title = drawn.shapes.iter().position(|clipped| matches!(&clipped.shape, Shape::Text(shape) if shape.galley.text() == "Song 2")).unwrap();
            assert!(callback < title && drawn.shapes[callback].clip_rect.size() == WINDOW, "{detail}");
        }
    }
}
