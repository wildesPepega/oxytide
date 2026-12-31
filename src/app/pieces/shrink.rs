//! Rows that get lower while the page is scrolled, and the large text in them on its way there and back.

use std::collections::BTreeMap;
use std::time::Duration;

use eframe::egui::emath::TSTransform;
use eframe::egui::scroll_area::ScrollAreaOutput;
use eframe::egui::{self, Id, Rect, Ui, Vec2};

use super::{aligned, is_fit, with_a_hair};
use crate::app::sight::Sight;
use crate::app::{App, View};
use crate::theme::layout::{inside, Drawing, Length, Placed, What};
use crate::theme::parts::Piece;
use crate::ui;

/// The rows get low when the page is scrolled further than this, and high again when it is closer to its top than `UP`.
pub(super) const DOWN: f32 = 24.0;
pub(super) const UP: f32 = 1.0;
pub const SECONDS: f32 = 0.25;

/// How far the scroll area in front is scrolled, and how far it can be.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) struct Scrolled {
    pub offset: f32,
    pub most: f32,
}

#[derive(Default)]
pub struct Shrink {
    is_small: bool,
    /// 0 at rest, 1 fully scrolled, before easing.
    t: f32,
    /// What the last frame reported.
    seen: Option<Scrolled>,
    /// How much the rows of the drawing give up. `None` for one that keeps them.
    gives_up: Option<f32>,
    /// The scroll area that reported last, the height of all that is in it, and its offset.
    area: Option<(Id, f32, f32)>,
    /// The rooms of the fitted texts at rest, by name. Filled only while the rows glide.
    pub at_rest: BTreeMap<String, Vec2>,
}

/// A fitted text in the size that it has at rest, painted smaller.
pub(super) struct Smaller {
    /// Without its padding.
    pub piece: Piece,
    /// The room at rest, and what the text takes up in it.
    room: Vec2,
    text: Vec2,
    scale: f32,
    /// What it takes up now, with its padding.
    pub size: Vec2,
}

impl Shrink {
    /// How the scroll area `id` was drawn. The last one of a frame counts: an open wall is drawn after the page.
    pub(super) fn report<R>(&mut self, ctx: &egui::Context, id: Id, shown: &ScrollAreaOutput<R>) {
        let (all, height) = (shown.content_size.y, shown.inner_rect.height());
        let scrolled = Scrolled { offset: shown.state.offset.y, most: (all - height).max(0.0) };
        self.seen = Some(scrolled);
        self.area = Some((id, all, scrolled.offset));
        // Without this, a page that changes by itself in a paused app would glide only half a second later.
        let turns = |gives_up| Self::wants_small(self.is_small, self.seen, gives_up, eased(self.t)) != self.is_small;
        if self.gives_up.is_some_and(turns) {
            ui::repaint_in(ctx, Duration::ZERO);
        }
    }

    /// Whether the rows should be small. `share` is how far they are now, eased.
    fn wants_small(is_small: bool, seen: Option<Scrolled>, gives_up: f32, share: f32) -> bool {
        let Some(Scrolled { offset, most }) = seen else { return false };
        if is_small { offset >= UP } else { offset > DOWN && most - gives_up * (1.0 - share) >= DOWN }
    }

    /// The share of this frame, eased. Asks for the next frame while it moves.
    pub(super) fn step(&mut self, ctx: &egui::Context, gives_up: f32, is_hidden: bool) -> f32 {
        self.gives_up = Some(gives_up);
        self.is_small = Self::wants_small(self.is_small, self.seen.take(), gives_up, eased(self.t));
        let goal = if self.is_small { 1.0 } else { 0.0 };
        if is_hidden || gives_up <= 0.0 {
            self.t = goal;
        } else if self.t != goal {
            let step = ui::glide_time(ctx) / SECONDS;
            self.t = if self.is_small { (self.t + step).min(1.0) } else { (self.t - step).max(0.0) };
            if self.t != goal {
                ui::repaint_in(ctx, Duration::ZERO);
            }
        }
        eased(self.t)
    }

    /// For a drawing whose rows never change.
    pub(super) fn rest(&mut self) {
        if self.gives_up.is_some() {
            *self = Self::default();
        }
    }

    /// By how much a fitted text is scaled in the room `now`. `at_rest` is the size that it has there.
    pub(super) fn scale(now: Vec2, at_rest: Vec2) -> f32 {
        if at_rest.min_elem() <= 0.0 {
            return 1.0;
        }
        (now / at_rest).min_elem().min(1.0)
    }

    /// Where the scroll area starts if it was at its end and is higher now, with `height`. egui itself would leave
    /// a gap below the last row for one frame.
    pub(super) fn end_of(&self, id: Id, height: f32) -> Option<f32> {
        let (_, all, offset) = self.area.filter(|(area, ..)| *area == id)?;
        let end = (all - height).max(0.0);
        (offset > end).then_some(end)
    }

    /// Where the scroll area starts when the page has grown by this much above its rows, so that these stay where they
    /// are. At the top of a page that makes the rows of the drawing low when it is scrolled, nothing could hold them.
    pub(super) fn after_growth(&self, id: Id, by: f32, height: f32) -> Option<f32> {
        let (_, all, offset) = self.area.filter(|(area, ..)| *area == id)?;
        let is_held = by < 0.0 || offset > DOWN || self.gives_up.is_none_or(|gives_up| gives_up <= 0.0);
        (by != 0.0 && is_held).then(|| (offset + by).clamp(0.0, (all + by - height).max(0.0)))
    }
}

impl App {
    /// Of the page's scroll area. Each page has one of its own, so that it keeps its place.
    pub(super) fn page_id(&self) -> Id {
        let what = match self.view {
            View::Search => Id::new((&self.last_query, self.search_tab as u8)),
            View::Playlists => Id::new(self.open_playlist.as_ref().map(|open| &open.uuid)),
            View::Artist => Id::new(self.current_artist),
            View::Import => Id::new(self.import_job),
            View::Rewind => Id::new(self.rewind.as_ref().map(|rewind| rewind.year)),
        };
        Id::new(("main_scroll", self.view as u8, what))
    }

    /// `main` as it is now, if the page has made its rows lower.
    pub(super) fn main_shrunk(&self, main: &Drawing, window: Vec2) -> Option<Drawing> {
        let share = eased(self.shrink.t);
        (share > 0.0).then(|| main.scrolled(share, window))
    }
}

/// Slow at both ends.
fn eased(t: f32) -> f32 {
    t * t * (3.0 - 2.0 * t)
}

impl Smaller {
    /// Where it is laid out if it is painted in `content`: the room at rest, and its place in there. Both begin at
    /// the corner of `content`, and the transform keeps that corner.
    pub(super) fn place(&self, content: Rect) -> (Rect, Rect, TSTransform) {
        let room = Rect::from_min_size(content.min, self.room);
        let laid_out = Rect::from_min_size(content.min, aligned(room, self.text, &self.piece).size());
        (room, laid_out, TSTransform::new(content.min.to_vec2() * (1.0 - self.scale), self.scale))
    }
}

/// Lets `ui` draw with `add`, and moves all that it painted, and where that takes clicks, by `transform`.
/// Unlike `Ui::with_visual_transform` it gives the widgets the ids that they have without it.
pub(super) fn transformed(ui: &mut Ui, transform: TSTransform, add: impl FnOnce(&mut Ui)) {
    let (ctx, layer, clip) = (ui.ctx().clone(), ui.layer_id(), ui.clip_rect());
    let next_shape = || ctx.graphics_mut(|all| all.entry(layer).next_idx());
    let first_shape = next_shape();
    let widgets = |from: usize| -> Vec<_> { ctx.viewport(|view| view.this_pass.widgets.get_layer(layer).skip(from).copied().collect()) };
    let first_widget = ctx.viewport(|view| view.this_pass.widgets.get_layer(layer).count());
    ui.set_clip_rect(transform.inverse() * clip);
    add(ui);
    ui.set_clip_rect(clip);
    let end = next_shape();
    ctx.graphics_mut(|all| all.entry(layer).transform_range(first_shape, end, transform));
    // egui takes a widget that moves out of its old place for a second one with the same id.
    let warns = ctx.options_mut(|options| std::mem::replace(&mut options.warn_on_id_clash, false));
    for widget in widgets(first_widget) {
        ui.interact(transform * widget.rect, widget.id, widget.sense);
    }
    ctx.options_mut(|options| options.warn_on_id_clash = warns);
}

impl App {
    /// How far the rows of `drawing` have come. Zero is at rest.
    pub(super) fn step_shrink(&mut self, ctx: &egui::Context, drawing: &Drawing, window: Vec2) -> f32 {
        self.shrink.at_rest.clear();
        if drawing.shrinks() {
            let is_hidden = self.sight() == Sight::Hidden;
            return self.shrink.step(ctx, drawing.gives_up(window), is_hidden);
        }
        if !self.draws_detail() {
            self.shrink.rest();
        }
        0.0
    }

    /// The rooms of the fitted texts in `drawing`, which is the one at rest.
    pub(super) fn find_rooms_at_rest(&mut self, ui: &Ui, drawing: &Drawing) {
        let window = ui.ctx().screen_rect().size();
        let rooms = |placed: &[Placed]| {
            let room = |Placed { cell, rect }: &Placed| match &cell.what {
                What::Piece(piece) if is_fit(piece) => Some((cell.name.clone(), inside(*rect, &piece.style.padding, window).size())),
                _ => None,
            };
            placed.iter().filter_map(room).collect()
        };
        let placed = self.arranged(ui, drawing);
        self.shrink.at_rest = match self.with_room_for_page(ui, drawing, &placed, true) {
            Some(made) => rooms(&self.arranged(ui, &made)),
            None => rooms(&placed),
        };
    }

    /// For a fitted text whose room is not the one at rest. `cell` is its size now, with the padding.
    pub(super) fn smaller(&self, ui: &Ui, name: &str, piece: &Piece, cell: Vec2) -> Option<Smaller> {
        let at_rest = *self.shrink.at_rest.get(name)?;
        let window = ui.ctx().screen_rect().size();
        let now = inside(Rect::from_min_size(egui::Pos2::ZERO, cell), &piece.style.padding, window).size();
        if now == at_rest {
            return None;
        }
        let mut piece = piece.clone();
        piece.style.padding = [Length::Points(0.0); 4];
        // With the widest digits of a time, so that it does not change its size with them.
        let scale = Shrink::scale(now, self.measure(ui, name, &piece, at_rest));
        let text = self.drawn_size(ui, name, &piece, at_rest);
        let is_seen = text != Vec2::ZERO && scale > 0.0;
        let size = if is_seen { with_a_hair(text * scale, now.x) + cell - now } else { Vec2::ZERO };
        Some(Smaller { piece, room: at_rest, text, scale, size })
    }
}

#[cfg(test)]
pub(super) mod tests {
    use eframe::egui::{pos2, vec2, Context, Event, Key, Modifiers, MouseWheelUnit, Pos2, RawInput, Rect, Vec2, ViewportId};

    use super::super::player::tests::{after_drag, seeks, watched_flood, TENTH};
    use super::super::tests::{flood, glass, only, place, themed, WINDOW};
    use super::super::WallKind;
    use super::{Scrolled, Shrink};
    use crate::app::pieces::{Drawer, Want};
    use crate::app::test_app::{Drawn, TestApp};
    use crate::app::{SearchTab, View};
    use crate::config::Motion;
    use crate::model::{Artist, Playlist, Rewind, Track};
    use crate::relief_gl::State;
    use crate::theme::files::FLOOD;
    use crate::theme::read::read;
    use crate::ui;

    const REST: f32 = 198.0;
    const HALF: f32 = 130.5;
    const SMALL: f32 = 63.0;

    fn at(offset: f32, most: f32) -> Option<Scrolled> {
        Some(Scrolled { offset, most })
    }

    #[test]
    fn it_turns_small_past_24_and_large_below_1() {
        let wants = |is_small, offset| Shrink::wants_small(is_small, at(offset, 1000.0), 144.0, if is_small { 1.0 } else { 0.0 });
        for (is_small, offset, wanted) in
            [(false, 24.0, false), (false, 24.5, true), (true, 1.0, true), (true, 0.5, false), (true, 10.0, true), (false, 10.0, false)]
        {
            assert_eq!(wants(is_small, offset), wanted, "{is_small}, {offset}");
        }
    }

    #[test]
    fn a_short_list_keeps_the_large_title() {
        for (most, share, wanted) in [(167.0, 0.0, false), (168.0, 0.0, true), (96.0, 0.5, true), (95.0, 0.5, false)] {
            assert_eq!(Shrink::wants_small(false, at(100.0, most), 144.0, share), wanted, "{most}, {share}");
        }
        assert!(Shrink::wants_small(true, at(1.0, 24.0), 144.0, 0.0), "small once, it stays small");
    }

    #[test]
    fn no_report_means_large() {
        assert!(!Shrink::wants_small(false, None, 144.0, 0.0));
        assert!(!Shrink::wants_small(true, None, 144.0, 1.0));
    }

    #[test]
    fn a_frame_without_a_page_counts_as_not_scrolled() {
        let ctx = Context::default();
        let mut shrink = Shrink { seen: at(100.0, 1000.0), ..Default::default() };
        assert_eq!(shrink.step(&ctx, 144.0, true), 1.0);
        assert_eq!(shrink.step(&ctx, 144.0, true), 0.0);
    }

    #[test]
    fn frames_are_asked_for_only_on_the_way() {
        let (ctx, mut shrink, mut last) = (Context::default(), Shrink::default(), 0);
        for frame in 0..40 {
            let input = RawInput { time: Some(f64::from(frame) / 64.0), ..Default::default() };
            // The first frames of a window are egui's own.
            shrink.seen = at(if frame < 10 { 0.0 } else { 100.0 }, 1000.0);
            let mut share = 0.0;
            let output = ctx.run(input, |ctx| share = shrink.step(ctx, 144.0, false));
            let asks = output.viewport_output[&ViewportId::ROOT].repaint_delay.is_zero();
            if share > 0.0 && share < 1.0 {
                assert!(asks, "{frame}: {share}");
                last = frame;
            }
            // egui draws one frame more than it was asked for.
            assert!(!asks || frame < 5 || frame <= last + 1, "{frame}: {share}, the last was {last}");
        }
        assert_eq!((shrink.t, last), (1.0, 24));
    }

    #[test]
    fn rows_that_give_up_nothing_do_not_glide() {
        let mut shrink = Shrink { seen: at(100.0, 1000.0), ..Default::default() };
        assert_eq!(shrink.step(&Context::default(), 0.0, false), 1.0);
    }

    #[test]
    fn a_text_is_scaled_to_the_smaller_side() {
        assert_eq!(Shrink::scale(vec2(700.0, 54.0), vec2(1400.0, 198.0)), 54.0 / 198.0);
        assert_eq!(Shrink::scale(vec2(140.0, 190.0), vec2(1400.0, 198.0)), 0.1);
        assert_eq!(Shrink::scale(vec2(1400.0, 300.0), vec2(1400.0, 198.0)), 1.0);
        assert_eq!(Shrink::scale(vec2(10.0, 10.0), Vec2::ZERO), 1.0);
    }

    pub fn frames(test: &mut TestApp, count: usize) -> Drawn {
        for _ in 1..count {
            test.frame(vec![]);
        }
        test.frame(vec![])
    }

    /// Flood with this many songs in the open list, at 64 frames a second: a quarter of one is 16 frames.
    pub fn listed(window: Vec2, songs: u64) -> TestApp {
        listed_in(flood(window), songs)
    }

    fn listed_in(mut test: TestApp, songs: u64) -> TestApp {
        test.open_songs(songs);
        test.step = 1.0 / 64.0;
        frames(&mut test, 10);
        test
    }

    #[test]
    fn typing_goes_on_in_a_search_field_that_comes_back() {
        const DESIGN: &str = "columns = [\"1fr\", \"60\"]\nrows = [\"1fr\", \"auto\", \"60\"]\nlayout = \"\"\"\ncontent content\nside side\ncontrols settings\n\"\"\"\n\
            [main.side]\nrows = [\"120\", \"44\"]\nrows_scrolled = [\"0\", \"0\"]\nlayout = \"\"\"\ntitle\nsearch\n\"\"\"";
        // The frames between two letters: the field comes back at another letter each time.
        for pause in [1, 4, 8, 30] {
            let mut test = listed_in(themed(DESIGN), 60);
            let typed = |test: &mut TestApp, letters: &str| {
                for letter in letters.chars() {
                    test.frame(vec![Event::Text(letter.into())]);
                    frames(test, pause);
                }
            };
            let ctrl_f = Event::Key { key: Key::F, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::COMMAND };
            // It leaves the cursor of the theme's field after the second letter.
            test.frame(vec![ctrl_f.clone()]);
            frames(&mut test, 3);
            typed(&mut test, "ab");
            test.app.search_query.clear();
            test.ctx.memory_mut(|memory| memory.stop_text_input());
            test.app.go_home();
            test.open_songs(60);
            frames(&mut test, 30);
            scroll(&mut test, 200.0);
            frames(&mut test, 60);
            assert!(!test.app.rects.has_search, "it has shrunk away");
            test.frame(vec![ctrl_f]);
            frames(&mut test, 2);
            typed(&mut test, "neon orchard");
            assert_eq!((test.app.search_query.as_str(), test.app.rects.has_search), ("neon orchard", true), "{pause}");
        }
    }

    /// In one frame. egui spreads larger steps than these over several.
    fn wheel(test: &mut TestApp, pointer: Pos2, by: f32) -> Drawn {
        let steps = (by.abs() / 5.0).ceil();
        let turn = Event::MouseWheel { unit: MouseWheelUnit::Point, delta: vec2(0.0, -by / steps), modifiers: Modifiers::NONE };
        test.frame(vec![Event::PointerMoved(pointer)]);
        test.frame(vec![turn; steps as usize])
    }

    pub fn scroll(test: &mut TestApp, by: f32) -> Drawn {
        let pointer = place(test, "content").center();
        wheel(test, pointer, by)
    }

    /// The song's name in the title, not the one in the list.
    fn text(test: &TestApp, drawn: &Drawn, name: &str) -> Rect {
        let row = place(test, "title").expand(1.0);
        // a song of the list can reach into the row
        let found = drawn.texts(name).into_iter().filter(|text| row.contains(text.center())).max_by(|a, b| a.height().total_cmp(&b.height()));
        found.unwrap_or_else(|| panic!("no \"{name}\" in {row:?}"))
    }

    fn title(test: &TestApp) -> f32 {
        place(test, "title").height()
    }

    fn offset(test: &TestApp) -> f32 {
        test.app.shrink.area.expect("a page").2
    }

    fn most(test: &mut TestApp) -> f32 {
        let pointer = place(test, "content").center();
        wheel(test, pointer, 100_000.0);
        let end = offset(test);
        wheel(test, pointer, -100_000.0);
        frames(test, 64);
        end
    }

    fn small(window: Vec2, songs: u64) -> TestApp {
        let mut test = listed(window, songs);
        scroll(&mut test, 100.0);
        frames(&mut test, 64);
        test
    }

    #[test]
    fn the_title_shrinks_when_a_list_is_scrolled() {
        let mut test = listed(WINDOW, 40);
        let size = |test: &TestApp| test.app.large_text.fitted_size("title");
        let (page, large) = (place(&test, "content"), size(&test));
        assert_eq!(title(&test), REST);
        scroll(&mut test, 100.0);
        frames(&mut test, 64);
        assert_eq!((title(&test), offset(&test)), (SMALL, 100.0));
        let now = place(&test, "content");
        assert_eq!((now.top(), now.bottom()), (page.top(), page.bottom() + REST - SMALL));
        assert!(size(&test) < large, "{} and {large}", size(&test));
        scroll(&mut test, -100.0);
        frames(&mut test, 64);
        assert_eq!((title(&test), size(&test)), (REST, large));
        assert_eq!(place(&test, "content"), page);
    }

    #[test]
    fn the_glide_takes_time_not_frames() {
        for motion in [Motion::Full, Motion::Calm] {
            for rate in [64, 32] {
                let mut test = listed(WINDOW, 40);
                test.app.cfg.motion = motion;
                test.step = 1.0 / f64::from(rate);
                frames(&mut test, 4);
                scroll(&mut test, 100.0);
                assert_eq!(title(&test), REST);
                frames(&mut test, rate as usize / 8);
                assert!((title(&test) - HALF).abs() < 0.5, "{} at {rate}, {motion:?}", title(&test));
                frames(&mut test, rate as usize / 8);
                assert_eq!(title(&test), SMALL, "{rate}, {motion:?}");
            }
        }
    }

    #[test]
    fn the_list_holds_still_while_the_title_glides() {
        let mut test = listed(WINDOW, 40);
        for by in [100.0, -99.5] {
            scroll(&mut test, by);
            let at = offset(&test);
            // egui draws what the wheel did one frame later.
            let start = only(&test.frame(vec![]), "Song 5").top();
            for frame in 0..20 {
                let drawn = test.frame(vec![]);
                assert_eq!((only(&drawn, "Song 5").top(), offset(&test)), (start, at), "{frame} after {by}");
            }
        }
        assert_eq!(title(&test), REST);
    }

    #[test]
    fn the_last_row_follows_the_edge_at_the_end_of_a_list() {
        for songs in [20, 40] {
            let mut test = listed(WINDOW, songs);
            let last = format!("Song {songs}");
            scroll(&mut test, 10_000.0);
            assert_eq!(title(&test), REST);
            let below: Vec<f32> = (0..40)
                .map(|_| {
                    let drawn = test.frame(vec![]);
                    place(&test, "content").bottom() - only(&drawn, &last).bottom()
                })
                .collect();
            assert_eq!(title(&test), SMALL);
            // Text lies on whole pixels.
            assert!(below.iter().all(|gap| (gap - below[39]).abs() <= 1.0), "{songs}: {below:?}");
        }
    }

    #[test]
    fn a_list_that_would_fit_keeps_the_large_title() {
        let (mut test, room) = (1..40)
            .map(|songs| {
                let mut test = listed(WINDOW, songs);
                let room = most(&mut test);
                (test, room)
            })
            .find(|(_, room)| *room >= 100.0)
            .unwrap();
        assert!(room < 168.0, "{room}");
        scroll(&mut test, 60.0);
        for _ in 0..64 {
            assert_eq!((title(&test), offset(&test)), (REST, 60.0));
            test.frame(vec![]);
        }
    }

    #[test]
    fn between_the_thresholds_nothing_changes() {
        let mut test = listed(WINDOW, 40);
        scroll(&mut test, 10.0);
        frames(&mut test, 64);
        assert_eq!((title(&test), offset(&test)), (REST, 10.0));
        scroll(&mut test, 90.0);
        frames(&mut test, 64);
        scroll(&mut test, -90.0);
        frames(&mut test, 64);
        assert_eq!((title(&test), offset(&test)), (SMALL, 10.0));
    }

    #[test]
    fn a_page_scrolled_a_point_at_a_time_turns_once() {
        for songs in [15, 16, 17, 18, 40] {
            let mut test = listed(WINDOW, songs);
            for by in [1.0, -1.0] {
                let mut heights = vec![title(&test)];
                for _ in 0..200 {
                    scroll(&mut test, by);
                    heights.push(title(&test));
                }
                let turns = heights.windows(2).any(|two| (two[1] - two[0]) * by > 0.0);
                assert!(!turns, "{songs} songs, {by}: {heights:?}");
            }
            frames(&mut test, 64);
            assert_eq!(title(&test), REST, "{songs}");
        }
    }

    #[test]
    fn a_glide_that_turns_around_continues_from_where_it_is() {
        let mut test = listed(WINDOW, 40);
        scroll(&mut test, 100.0);
        // The wheel takes two frames, and the title goes on getting smaller in them.
        frames(&mut test, 6);
        scroll(&mut test, -100.0);
        let turned = title(&test);
        assert!((turned - HALF).abs() < 0.5, "{turned}");
        test.frame(vec![]);
        assert!(title(&test) > turned && title(&test) < turned + 20.0, "{} after {turned}", title(&test));
        frames(&mut test, 8);
        assert_eq!(title(&test), REST);
    }

    #[test]
    fn a_hidden_window_jumps() {
        let mut test = listed(WINDOW, 40);
        scroll(&mut test, 100.0);
        test.app.window_hidden = true;
        test.frame(vec![]);
        assert_eq!(title(&test), SMALL);
    }

    #[test]
    fn the_window_rests_after_the_glide() {
        let mut test = listed(WINDOW, 40);
        test.app.playing = false;
        frames(&mut test, 256);
        assert!(test.frame(vec![]).repaint >= ui::IDLE_REPAINT.mul_f32(0.9), "at rest");
        for by in [100.0, -100.0] {
            assert!(scroll(&mut test, by).repaint.is_zero());
            // The song under a pointer that rests is loaded soon, and that asks for a frame too.
            for frame in 1..16 {
                let drawn = test.frame(if frame == 1 { vec![Event::PointerGone] } else { vec![] });
                assert!(drawn.repaint.is_zero(), "{by}, {frame}: {:?}", drawn.repaint);
            }
            let drawn = frames(&mut test, 64);
            assert!(drawn.repaint >= ui::IDLE_REPAINT.mul_f32(0.9), "{by}: {:?}", drawn.repaint);
        }
    }

    #[test]
    fn a_list_that_gets_long_enough_shrinks_the_title_at_once() {
        let mut test = (1..40).map(|songs| listed(WINDOW, songs)).find_map(|mut test| (most(&mut test) >= 100.0).then_some(test)).unwrap();
        test.app.playing = false;
        scroll(&mut test, 60.0);
        test.frame(vec![Event::PointerGone]);
        let drawn = frames(&mut test, 256);
        assert!(!drawn.repaint.is_zero());
        test.open_songs(40);
        let drawn = test.frame(vec![]);
        assert_eq!((title(&test), offset(&test)), (REST, 60.0));
        assert!(drawn.repaint.is_zero(), "{:?}", drawn.repaint);
        frames(&mut test, 16);
        assert_eq!(title(&test), SMALL);
    }

    fn lists(count: usize) -> Vec<Playlist> {
        (1..=count).map(|n| Playlist { uuid: format!("p{n}"), title: format!("List {n}"), ..Default::default() }).collect()
    }

    #[test]
    fn home_and_the_wall_shrink_too() {
        let mut test = flood(WINDOW);
        test.app.playlists = lists(60);
        test.step = 1.0 / 64.0;
        frames(&mut test, 10);
        scroll(&mut test, 100.0);
        frames(&mut test, 64);
        assert_eq!((title(&test), offset(&test)), (SMALL, 100.0), "Home");

        test.app.open_wall(WallKind::Playlists);
        frames(&mut test, 64);
        assert_eq!(title(&test), REST, "a wall at its top over a scrolled page");
        let pointer = place(&test, "wall").center();
        wheel(&mut test, pointer, 100.0);
        let wall = place(&test, "wall");
        frames(&mut test, 64);
        assert_eq!((title(&test), offset(&test)), (SMALL, 100.0), "the wall");
        assert_eq!((place(&test, "wall").top(), place(&test, "wall").bottom()), (wall.top(), wall.bottom() + REST - SMALL));

        wheel(&mut test, pointer, -100_000.0);
        frames(&mut test, 64);
        wheel(&mut test, pointer, 100_000.0);
        assert_eq!(title(&test), REST);
        let below: Vec<f32> = (0..40)
            .map(|_| {
                let drawn = test.frame(vec![]);
                place(&test, "wall").bottom() - drawn.texts("List 60").last().unwrap().bottom()
            })
            .collect();
        assert_eq!(title(&test), SMALL, "at the end of the wall");
        assert!(below.iter().all(|gap| (gap - below[39]).abs() <= 1.0), "{below:?}");
        test.app.close_wall();
        frames(&mut test, 64);
        assert_eq!((title(&test), offset(&test)), (SMALL, 100.0), "the page again");
    }

    #[test]
    fn a_closing_wall_no_longer_counts() {
        let mut test = flood(WINDOW);
        test.app.playlists = lists(60);
        test.step = 1.0 / 64.0;
        test.app.open_wall(WallKind::Playlists);
        frames(&mut test, 80);
        let pointer = place(&test, "wall").center();
        wheel(&mut test, pointer, 100.0);
        frames(&mut test, 20);
        assert_eq!(title(&test), SMALL);
        test.app.close_wall();
        frames(&mut test, 20);
        assert!(test.app.wall.t > 0.0);
        assert_eq!(title(&test), REST);
    }

    /// Flood with `count` mixes, their wall, and 60 playlists.
    fn with_walls(count: usize) -> TestApp {
        let mut test = flood(WINDOW);
        test.app.playlists = lists(60);
        let mixes = lists(count).into_iter().map(|mix| Playlist { uuid: format!("mix:{}", mix.uuid), ..mix });
        test.app.home = vec![("Mixes for you".into(), mixes.collect())];
        let artist = |id| crate::model::Artist { id, name: format!("Name {id:02}"), picture: None };
        test.app.saved = (1..=60).map(|id| crate::model::Saved { added: None, list: artist(id).as_list() }).collect();
        test.step = 1.0 / 64.0;
        test.app.open_wall(WallKind::Mixes);
        frames(&mut test, 80);
        test
    }

    #[test]
    fn the_title_follows_the_wall_that_is_shown() {
        let mut test = with_walls(60);
        let pointer = place(&test, "wall").center();
        let show = |test: &mut TestApp, kind: Option<WallKind>, wanted: (f32, f32), what: &str| {
            match kind {
                Some(kind) => test.app.open_wall(kind),
                None => test.app.close_wall(),
            }
            frames(test, 64);
            assert_eq!((title(test), offset(test)), wanted, "{what}");
        };
        wheel(&mut test, pointer, 100.0);
        show(&mut test, Some(WallKind::Mixes), (SMALL, 100.0), "scrolled mixes");
        show(&mut test, Some(WallKind::Playlists), (REST, 0.0), "playlists at their top");
        show(&mut test, Some(WallKind::Mixes), (SMALL, 100.0), "back to the mixes");
        show(&mut test, None, (REST, 0.0), "the page below them");
        show(&mut test, Some(WallKind::Playlists), (REST, 0.0), "the other wall");
        wheel(&mut test, pointer, 10.0);
        show(&mut test, Some(WallKind::Playlists), (REST, 10.0), "not far enough");
        show(&mut test, Some(WallKind::Mixes), (SMALL, 100.0), "the mixes again");
        show(&mut test, Some(WallKind::Playlists), (SMALL, 10.0), "in between it stays what it is");
        wheel(&mut test, pointer, -10.0);
        show(&mut test, Some(WallKind::Playlists), (REST, 0.0), "at the top it does not");
        show(&mut test, Some(WallKind::Artists), (REST, 0.0), "artists at their top");
        wheel(&mut test, pointer, 100.0);
        show(&mut test, Some(WallKind::Artists), (SMALL, 100.0), "scrolled artists");
        show(&mut test, Some(WallKind::Mixes), (SMALL, 100.0), "the mixes keep theirs");
        show(&mut test, Some(WallKind::Artists), (SMALL, 100.0), "and the artists");
    }

    #[test]
    fn a_short_wall_after_a_scrolled_one_keeps_the_large_title() {
        let mut checked = 0;
        for count in 5..40 {
            let mut test = with_walls(count);
            let pointer = place(&test, "wall").center();
            wheel(&mut test, pointer, 100_000.0);
            frames(&mut test, 64);
            if title(&test) != REST || offset(&test) < 1.0 {
                continue;
            }
            let before = offset(&test);
            test.app.open_wall(WallKind::Playlists);
            frames(&mut test, 64);
            wheel(&mut test, pointer, 100.0);
            frames(&mut test, 64);
            assert_eq!(title(&test), SMALL);
            test.app.open_wall(WallKind::Mixes);
            frames(&mut test, 64);
            assert_eq!(title(&test), REST, "{count} mixes, scrolled by {before} at most");
            checked += 1;
        }
        assert!(checked > 0);
    }

    #[test]
    fn a_new_page_starts_large() {
        let songs_of = |test: &mut TestApp, name: &str| {
            test.open_songs(40);
            test.app.open_playlist.as_mut().unwrap().uuid = name.into();
        };
        let seen = |test: &mut TestApp| {
            frames(test, 64);
            (title(test), offset(test))
        };
        let mut test = flood(WINDOW);
        test.app.playlists = lists(60);
        test.step = 1.0 / 64.0;
        songs_of(&mut test, "Morning");
        assert_eq!(seen(&mut test), (REST, 0.0));
        scroll(&mut test, 100.0);
        assert_eq!(seen(&mut test), (SMALL, 100.0));

        songs_of(&mut test, "Evening");
        assert_eq!(seen(&mut test), (REST, 0.0), "another list whose songs are there at once");
        scroll(&mut test, 200.0);
        assert_eq!(seen(&mut test), (SMALL, 200.0));

        test.app.go_home();
        assert_eq!(seen(&mut test), (REST, 0.0), "Home");
        scroll(&mut test, 60.0);
        assert_eq!(seen(&mut test), (SMALL, 60.0));

        songs_of(&mut test, "Morning");
        assert_eq!(seen(&mut test), (SMALL, 100.0), "back in the first list");
        test.app.go_home();
        assert_eq!(seen(&mut test), (SMALL, 60.0), "back at Home");
    }

    #[test]
    fn every_kind_of_page_has_a_place_of_its_own() {
        let mut test = glass();
        let mut ids = vec![test.app.page_id()];
        let mut is_new = |test: &TestApp, what: &str| {
            let id = test.app.page_id();
            assert!(!ids.contains(&id), "{what}");
            ids.push(id);
        };
        test.open_songs(3);
        is_new(&test, "a list");
        test.app.open_playlist = None;
        test.app.view = View::Artist;
        for artist in [1, 2] {
            test.app.current_artist = Some(artist);
            is_new(&test, "an artist");
        }
        test.app.view = View::Search;
        for (query, tab) in [("one", SearchTab::All), ("two", SearchTab::All), ("two", SearchTab::Tracks)] {
            (test.app.last_query, test.app.search_tab) = (query.into(), tab);
            is_new(&test, "a search");
        }
        test.app.view = View::Import;
        for job in [1, 2] {
            test.app.import_job = job;
            is_new(&test, "an import");
        }
        test.app.view = View::Rewind;
        for year in [2025, 2026] {
            test.app.rewind = Some(Rewind { year, ..Default::default() });
            is_new(&test, "a year");
        }
    }

    /// `auto` rows that are empty take their gap with them, and the page would get it.
    #[test]
    fn a_list_stays_at_its_end_when_a_group_shrinks_to_nothing() {
        for gap in [24, 40, 64] {
            for height in [900.0, 915.0, 930.0, 945.0] {
                for songs in 1..=16 {
                    let test = themed(&format!(
                        "columns = [\"1fr\", 60]\nrows = [\"1fr\", \"auto\", 48]\nrow_gap = {gap}\nlayout = \"\"\"\ncontent content\nnames names\ncontrols settings\n\"\"\"\n\
                         [main.names]\nrows = [\"20vh\"]\nrows_scrolled = [0]\nlayout = \"title\"\n"
                    ));
                    let mut test = listed_in(test, songs);
                    test.window = vec2(1440.0, height);
                    frames(&mut test, 10);
                    let case = format!("gap {gap}, {height} high, {songs} songs");
                    for _ in 0..2 {
                        scroll(&mut test, 10_000.0);
                        frames(&mut test, 40);
                        let (_, all, offset) = test.app.shrink.area.unwrap();
                        let below = all - offset - place(&test, "content").height();
                        assert!(below <= 1.0, "{case}: {below} below the page");
                    }
                }
            }
        }
    }

    #[test]
    fn the_first_press_opens_a_queue_whose_group_is_gone() {
        let test = themed(
            "columns = [\"1fr\", 60, \"auto\"]\nrows = [\"1fr\", 48]\nlayout = \"\"\"\ncontent content side\ncontrols settings side\n\"\"\"\n\
             [main.side]\nrows = [\"60vh\"]\nrows_scrolled = [0]\nlayout = \"queue\"",
        );
        let mut test = listed_in(test, 40);
        test.app.carry_out(Want::Queue);
        frames(&mut test, 64);
        assert_eq!((test.app.queue_open, test.app.drawer), (true, None), "at the top it has room");
        test.app.carry_out(Want::Queue);
        scroll(&mut test, 100.0);
        frames(&mut test, 64);
        assert!(!test.app.queue_open);
        test.app.carry_out(Want::Queue);
        assert_eq!((test.app.queue_open, test.app.drawer), (false, Some(Drawer::Queue)));
    }

    #[test]
    fn egui_finds_no_id_twice_while_two_artists_glide() {
        for align in ["start", "center", "end"] {
            let test = themed(&format!(
                "columns = [\"1fr\", 60]\nrows = [\"1fr\", \"auto\", 48]\nlayout = \"\"\"\ncontent content\nnames names\ncontrols settings\n\"\"\"\n\
                 [main.names]\nrows = [\"20vh\"]\nrows_scrolled = [\"30\"]\nlayout = \"artist\"\n[main.artist]\nsize = \"fit\"\nalign = \"{align}\""
            ));
            let mut test = listed_in(test, 40);
            let artists = [7, 8].map(|id| Artist { id, name: format!("Artist {id}"), picture: None });
            test.app.current.as_mut().unwrap().artists = Some(artists.into());
            frames(&mut test, 10);
            for by in [100.0, -100.0] {
                scroll(&mut test, by);
                for frame in 0..20 {
                    assert!(!test.frame(vec![]).contains("widget ID"), "{align}, {by}, {frame}");
                    assert!(test.ctx.options(|options| options.warn_on_id_clash));
                }
            }
        }
    }

    #[test]
    fn no_row_is_cut_off_right_above_the_small_title() {
        for (window, least) in [(WINDOW, 15.0), (vec2(860.0, 640.0), 9.0)] {
            let mut test = small(window, 40);
            let drawn = test.frame(vec![]);
            let gap = text(&test, &drawn, "Song 2").top() - place(&test, "content").bottom();
            assert!(gap >= least, "{gap} at {window:?}");
        }
    }

    #[test]
    fn the_small_title_keeps_its_click_and_its_drag() {
        let (test, asked) = watched_flood();
        let mut test = listed_in(test, 40);
        scroll(&mut test, 100.0);
        let drawn = frames(&mut test, 64);
        let song = text(&test, &drawn, "Song 2");
        assert!(song.height() < 60.0, "{song:?}");
        asked.try_iter().count();
        after_drag(&mut test, song.center(), TENTH);
        assert_eq!((seeks(&asked), test.app.now_open), (vec![120.0], false));
        test.click(song.center());
        assert_eq!(test.app.open_playlist.as_ref().map(|open| open.title.as_str()), Some("Album 2"));
    }

    /// Where the text says it is, and where it takes clicks.
    #[test]
    fn a_gliding_title_takes_clicks_where_it_is_drawn() {
        let album = |test: &TestApp| test.app.open_playlist.as_ref().map(|open| open.title.clone());
        let glide = || {
            let mut test = listed(WINDOW, 40);
            scroll(&mut test, 100.0);
            let drawn = frames(&mut test, 11);
            let song = text(&test, &drawn, "Song 2");
            assert!(title(&test) < HALF && title(&test) > SMALL, "{}", title(&test));
            // It stands still there.
            test.step = 1e-6;
            (test, song)
        };
        let (mut test, song) = glide();
        let mut large = listed(WINDOW, 40);
        let drawn = large.frame(vec![]);
        let at_rest = text(&large, &drawn, "Song 2");
        assert!(song.width() < at_rest.width() * 0.6, "{song:?} and {at_rest:?}");
        test.click(song.center());
        assert_eq!(album(&test).as_deref(), Some("Album 2"));
        let (mut test, song) = glide();
        test.click(pos2(song.right() + 40.0, song.center().y));
        assert_eq!((album(&test).as_deref(), test.app.now_open), (Some("Morning"), true), "beside it");
    }

    #[test]
    fn glass_and_board_never_shrink() {
        let board = || {
            let mut test = TestApp::new(WINDOW);
            test.pick(read(include_str!("../../../examples/themes/board.toml")).unwrap());
            test.wait_for_fonts();
            test
        };
        for (name, test) in [("Glass", glass()), ("Board", board())] {
            let mut test = listed_in(test, 40);
            let before = test.app.rects.places.clone();
            scroll(&mut test, 100.0);
            for _ in 0..32 {
                test.frame(vec![]);
                assert_eq!(test.app.rects.places, before, "{name}");
            }
            assert_eq!(offset(&test), 100.0, "{name}");
        }
    }

    #[test]
    fn narrow_flood_shrinks_by_its_own_measure() {
        let mut test = listed(vec2(860.0, 640.0), 40);
        assert!((title(&test) - 140.8).abs() < 0.01, "{}", title(&test));
        scroll(&mut test, 100.0);
        frames(&mut test, 64);
        assert!((title(&test) - 44.8).abs() < 0.01, "{}", title(&test));
    }

    /// From one frame to the next, nothing about the title jumps: not where the scaled text takes over, nor where
    /// the fitted one does, nor for a title that its width makes small.
    #[test]
    fn the_title_never_jumps_on_its_way() {
        for (window, name) in [(WINDOW, "Song 2"), (WINDOW, "A song with a rather long name that fills its row"), (vec2(860.0, 640.0), "Song 2")] {
            let mut test = listed(window, 40);
            test.app.current = Some(Track { title: name.into(), ..test.app.current.clone().unwrap() });
            let drawn = frames(&mut test, 4);
            let mut before = text(&test, &drawn, name);
            scroll(&mut test, 100.0);
            for (by, frame) in [100.0, -100.0].into_iter().flat_map(|by| (0..20).map(move |frame| (by, frame))) {
                let drawn = if by < 0.0 && frame == 0 { scroll(&mut test, by) } else { test.frame(vec![]) };
                let now = text(&test, &drawn, name);
                let row = place(&test, "title");
                assert!(now.height() <= row.height() + 0.5, "{name}, {by}, {frame}: {now:?} in {row:?}");
                assert!((now.left() - before.left()).abs() < 3.0, "{name}, {by}, {frame}: {now:?} after {before:?}");
                // 135 points in 16 frames, 1.5 times as fast in the middle, and one step of 4 in the size.
                assert!((now.height() - before.height()).abs() < 20.0, "{name}, {by}, {frame}: {now:?} after {before:?}");
                before = now;
            }
        }
    }

    #[test]
    fn the_glide_goes_on_behind_nothing_that_shrinks() {
        let mut test = small(WINDOW, 40);
        test.app.cfg.theme = crate::theme::files::GLASS.into();
        frames(&mut test, 4);
        assert!(!test.app.shrink.is_small && test.app.shrink.t == 0.0);
        test.app.cfg.theme = FLOOD.into();
        test.wait_for_fonts();
        assert!(title(&test) > SMALL, "it starts large");
        frames(&mut test, 64);
        assert_eq!(title(&test), SMALL);
    }

    #[test]
    fn the_player_in_front_leaves_the_title_as_it_is() {
        let mut test = small(WINDOW, 40);
        test.app.now_open = true;
        frames(&mut test, 128);
        assert!(test.app.draws_detail());
        test.app.now_open = false;
        for _ in 0..128 {
            test.frame(vec![]);
            if !test.app.draws_detail() {
                assert_eq!(title(&test), SMALL);
            }
        }
        assert_eq!(offset(&test), 100.0);
    }

    #[test]
    fn every_fitted_text_stays_in_its_room_on_the_way() {
        let all = [("title", "Song 2"), ("title-2", "Song 2"), ("artist", "Artist 2"), ("time", "1:40 / 3:20")];
        // Two texts of a view can have more than 100 points.
        let sides = [("start", "start", "6vh"), ("center", "center", "12"), ("end", "end", "0")];
        for ((align, valign, last), texts) in sides.into_iter().flat_map(|side| all.chunks(2).map(move |two| (side, two))) {
            let style = |name: &str| {
                let size = if texts.iter().any(|(fitted, _)| *fitted == name) { "\"fit\"" } else { "12" };
                format!("[main.{name}]\nsize = {size}\nalign = \"{align}\"\nvalign = \"{valign}\"\npadding = [6, 9, 12, 20]\n")
            };
            let styles: String = all.iter().map(|(name, _)| style(name)).collect();
            let test = themed(&format!(
                "background = \"flood\"\ncolumns = [\"1fr\"]\nrows = [\"1fr\", \"auto\"]\nlayout = \"content\\nfoot\"\n\
                 [main.foot]\ncolumns = [\"1fr\", \"1fr\"]\nrows = [\"20vh\", \"150\", \"44\"]\nrows_scrolled = [\"40\", \"{last}\", \"44\"]\n\
                 layout = \"title inner\\nartist time\\ncontrols settings\"\n\
                 [main.inner]\nrows = [\"90\", \"60\"]\nrows_scrolled = [\"30\", \"60\"]\nlayout = \"title-2\\n.\"\n\
                 {styles}follow = \"flood\"\n[colors]\nrecipe = \"duo\""
            ));
            test.app.stage.painter.set_state(State::Works);
            let mut test = listed_in(test, 40);
            test.app.playing = false;
            for by in [100.0, -100.0] {
                let large = |drawn: &Drawn, words: &str| drawn.texts(words).iter().map(Rect::height).fold(0.0, f32::max);
                let at_rest = texts.iter().map(|(_, words)| large(&test.frame(vec![]), words)).collect::<Vec<f32>>();
                scroll(&mut test, by);
                if by > 0.0 {
                    let first = test.frame(vec![]);
                    for ((name, words), height) in texts.iter().zip(at_rest) {
                        assert!((large(&first, words) - height).abs() < 4.0, "{align}: {name} starts at {} from {height}", large(&first, words));
                    }
                }
                let mut seen = 0;
                for frame in 0..18 {
                    let drawn = test.frame(vec![]);
                    for (name, words) in texts.iter().copied() {
                        let cell = place(&test, name);
                        if cell.height() < 25.0 {
                            continue;
                        }
                        let found = drawn.texts(words);
                        // Kerning and the smallest size of 12 points take a little more.
                        assert!(found.iter().any(|text| cell.expand(3.0).contains_rect(*text)), "{align}, {by}, {frame}: {name} at {found:?} in {cell:?}");
                        seen += 1;
                    }
                }
                assert!(seen > 15, "{align}: {seen}");
            }
        }
    }

    #[test]
    fn a_window_of_any_size_can_glide() {
        for window in [vec2(1.0, 1.0), vec2(90.0, 60.0), vec2(300.0, 200.0), vec2(480.0, 300.0), vec2(960.0, 400.0), vec2(3840.0, 500.0)] {
            let mut test = listed(WINDOW, 40);
            scroll(&mut test, 100.0);
            frames(&mut test, 4);
            test.window = window;
            frames(&mut test, 20);
            test.window = WINDOW;
            frames(&mut test, 64);
            assert!([REST, SMALL].contains(&title(&test)), "{window:?}: {}", title(&test));
        }
    }

    #[test]
    fn a_window_dragged_to_another_height_does_not_flicker() {
        let mut test = small(WINDOW, 25);
        let mut turns = 0;
        for direction in [1.0, -1.0] {
            let mut was_small = test.app.shrink.is_small;
            for step in 0..400 {
                test.window.y = if direction > 0.0 { 900.0 + step as f32 * 2.0 } else { 1700.0 - step as f32 * 2.0 };
                test.frame(vec![]);
                turns += usize::from(std::mem::replace(&mut was_small, test.app.shrink.is_small) != test.app.shrink.is_small);
            }
        }
        assert!(turns <= 1, "{turns}");
    }
}
