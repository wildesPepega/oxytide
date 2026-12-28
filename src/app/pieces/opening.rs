//! How the detail view opens at the front of the flood, to both sides, and closes there again.

use eframe::egui::{self, Id, LayerId, Pos2, Rangef, Rect, Sense, Ui, Vec2};

use super::drawer::SECONDS;
use super::has_stage;
use crate::app::sight::Sight;
use crate::app::{App, View};
use crate::flood::{Edge, Tide, EDGE_POINTS};
use crate::flood_gl::{State, SOFT};
use crate::lyrics::smoothstep;
use crate::theme::read::Background;
use crate::ui;

/// The share of the way that is left behind in a second.
const RATE: f32 = 4.2;
const NEAR: f32 = 0.004;
/// So far beyond the window both edges end: further than a wave reaches.
const BEYOND: f32 = 90.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Live {
    #[default]
    Main,
    Detail,
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum Way {
    #[default]
    Rest,
    /// The copy shows this view, and the other one is live.
    Flow(Live),
    /// Without a copy, the detail view fades in.
    Fade,
    /// The detail view fills the window, and its playhead still has a bit of its way to go.
    Arrive,
}

/// Which page the main view shows: the view, the artist, the playlist, and whether the wall is open over it.
type Page = (View, Option<u64>, Option<String>, bool);

#[derive(Default)]
pub struct Opening {
    /// 0 is closed, 1 is open.
    now: f32,
    goal: f32,
    way: Way,
    /// What the last frame drew.
    live: Live,
    /// The picture of this frame becomes the copy.
    keeps: bool,
    /// This view fills the window by now, and nothing of the other one can be seen.
    filled: Option<Live>,
    /// The page in a copy of the main view.
    page: Option<Page>,
    /// Where the front is in a copy of the main view.
    front: f32,
    /// The size of the window and the pixels per point that the copy was made in.
    screen: (Vec2, f32),
    /// The last of egui's passes that drew a view, and the first one of its frame.
    passes: Option<(u64, u64)>,
    /// What the copy lies over in this frame.
    covered: Vec<Rect>,
}

impl Opening {
    /// Whether it still is on its way.
    pub fn step(&mut self, dt: f32) -> bool {
        if self.way == Way::Fade {
            self.now += dt / SECONDS;
        } else {
            self.now += (self.goal - self.now) * (dt * RATE).min(1.0);
        }
        if (self.goal - self.now).abs() < NEAR || !(0.0..=1.0).contains(&self.now) {
            self.now = self.goal;
        }
        self.now != self.goal
    }

    /// The left and right edge of the opening: `front`, `wobble` (129 values around 0), `width`.
    pub fn edges(&self, front: f32, wobble: &Edge, width: f32) -> (Edge, Edge) {
        let (front, open) = (front.max(0.0).min(width), self.share());
        let edge = |way: f32| wobble.map(|wobble| front + wobble * (1.0 - open) + way * open);
        (edge(-(front + BEYOND)), edge(width - front + BEYOND))
    }

    pub fn share(&self) -> f32 {
        smoothstep(0.0, 1.0, self.now)
    }

    /// Whether there is more to see than one view at rest.
    pub fn moves(&self) -> bool {
        matches!(self.way, Way::Flow(_) | Way::Fade)
    }

    /// The detail view is on its way back to where it came from.
    pub fn is_turned_back(&self) -> bool {
        self.is_of_main() && self.goal == 0.0
    }

    /// The main view is drawn below a copy of the detail view, which can come back.
    pub fn keeps_detail(&self) -> bool {
        self.way == Way::Flow(Live::Detail)
    }

    fn is_of_main(&self) -> bool {
        self.way == Way::Flow(Live::Main)
    }

    /// The one copy that there is room for belongs to the opening.
    pub fn has_the_copy(&self) -> bool {
        matches!(self.way, Way::Flow(_)) && !self.keeps
    }

    pub fn opacity(&self) -> f32 {
        if self.way == Way::Fade { self.share() } else { 1.0 }
    }

    /// Where the playhead comes from, and how much of its way it has behind it.
    pub fn playhead(&self) -> Option<(f32, f32)> {
        // a copy made on the way has it where it is
        let is_on_its_way = matches!(self.way, Way::Flow(Live::Main) | Way::Arrive) || self.way == Way::Flow(Live::Detail) && self.keeps;
        (is_on_its_way && self.now < 1.0).then(|| (self.front, self.share()))
    }

    pub fn covers(&self, at: Pos2) -> bool {
        self.covered.iter().any(|part| part.contains(at))
    }

    fn rest(&mut self, view: Live) -> (Live, bool) {
        let at = if view == Live::Detail { 1.0 } else { 0.0 };
        *self = Self { now: at, goal: at, live: view, passes: self.passes, ..Self::default() };
        (view, false)
    }
}

impl App {
    /// Whether the detail view is the one that is drawn. [`Self::shows_detail`] is where it is going.
    pub(in crate::app) fn draws_detail(&self) -> bool {
        self.stage.opening.live == Live::Detail && self.current.is_some() && self.user.is_some()
    }

    /// Whether the detail view opens out of a flood that can be seen.
    fn opens_at_the_front(&self, ctx: &egui::Context) -> bool {
        let has_both = self.design.main.background == Background::Flood && has_stage(&self.design.detail, ctx.screen_rect().width());
        has_both && self.current.is_some() && self.user.is_some() && self.sight() != Sight::Hidden
    }

    /// Whether the next frame has another picture than this one.
    pub(in crate::app) fn is_opening(&self, ctx: &egui::Context) -> bool {
        self.stage.opening.way != Way::Rest || self.draws_detail() != self.shows_detail() && self.opens_at_the_front(ctx)
    }

    fn page(&self) -> Page {
        (self.view, self.current_artist, self.open_playlist.as_ref().map(|open| open.uuid.clone()), self.wall.is_open)
    }

    /// Which view this frame draws, and whether its picture is copied at the end.
    pub(in crate::app) fn stage_frame(&mut self, ctx: &egui::Context) -> (Live, bool) {
        let view = if self.shows_detail() { Live::Detail } else { Live::Main };
        let can_move = self.opens_at_the_front(ctx);
        let (state, can_keep, has_copy) = (self.flooded.painter.state(), self.flooded.painter.can_keep(), self.flooded.painter.has_page());
        let flows = state == State::Works && can_keep;
        let screen = (ctx.screen_rect().size(), ctx.pixels_per_point());
        let pass = ctx.cumulative_pass_nr();
        let first = pass.saturating_sub(ctx.output(|output| output.num_completed_passes) as u64);
        // a turned-back opening would bring back a page that is no longer there, and the search field only at the end
        let is_outdated = self.stage.opening.is_of_main() && view == Live::Main && (self.search_wanted || self.stage.opening.page != Some(self.page()));

        let opening = &mut self.stage.opening;
        let last = opening.passes.replace((pass, first));
        let is_seen = can_move && last.is_some_and(|(last, _)| pass <= last + 1) && (opening.way == Way::Rest || opening.screen == screen);
        if !is_seen || is_outdated {
            return opening.rest(view);
        }
        if opening.way != Way::Rest && last.is_some_and(|(_, of)| of == first) {
            // egui has thrown the last pass away, with the copy that it would have made
            return (opening.live, opening.keeps);
        }
        opening.keeps = false;
        opening.goal = if view == Live::Detail { 1.0 } else { 0.0 };
        match opening.filled.take() {
            Some(Live::Detail) if opening.is_of_main() => opening.way = Way::Arrive,
            Some(filled) => _ = opening.rest(filled),
            None => {}
        }
        if opening.way == Way::Arrive && opening.live == view && opening.step(ui::glide_time(ctx)) {
            return (view, false);
        }
        if !opening.moves() {
            if opening.live == view || state == State::Untried {
                return opening.rest(view);
            }
            opening.screen = screen;
            if flows {
                (opening.way, opening.keeps) = (Way::Flow(opening.live), true);
                let live = opening.live;
                self.stage.opening.page = (live == Live::Main).then(|| self.page());
                return (live, true);
            }
        }
        if !(flows && has_copy) || opening.way == Way::Fade {
            if view == Live::Main {
                return opening.rest(view);
            }
            opening.way = Way::Fade;
        }
        if !opening.step(ui::glide_time(ctx)) {
            return opening.rest(view);
        }
        opening.live = if opening.keeps_detail() { Live::Main } else { Live::Detail };
        (opening.live, false)
    }

    /// Finds the edges for this frame, and what the copy covers. `tide` is the flood of the main view.
    pub(super) fn place_opening(&mut self, ctx: &egui::Context, tide: Option<&Tide>) -> Option<(Edge, Edge)> {
        let opening = &mut self.stage.opening;
        opening.covered.clear();
        let live_front = tide.map(|tide| tide.front);
        if opening.live == Live::Main {
            opening.front = live_front.unwrap_or(opening.front);
        }
        if !opening.has_the_copy() {
            return None;
        }
        let screen = ctx.screen_rect();
        let wobble = tide.map_or([0.0; EDGE_POINTS], |tide| tide.edge.map(|x| x - tide.front));
        let (left, right) = opening.edges(opening.front, &wobble, screen.width());
        opening.filled = if opening.goal == 1.0 {
            let is_beyond = left.iter().all(|x| *x < -SOFT) && right.iter().all(|x| *x > screen.width() + SOFT);
            is_beyond.then_some(Live::Detail)
        } else {
            let is_shut = left.iter().zip(&right).all(|(left, right)| (right - left) * ctx.pixels_per_point() < 1.0);
            is_shut.then_some(Live::Main)
        };
        if opening.filled == Some(opening.live) {
            return None;
        }
        let (first, last) = (left.iter().copied().fold(f32::INFINITY, f32::min), right.iter().copied().fold(f32::NEG_INFINITY, f32::max));
        let parts = if opening.keeps_detail() {
            vec![Rangef::new(first, last)]
        } else {
            let (first, last) = (left.iter().copied().fold(first, f32::max), right.iter().copied().fold(last, f32::min));
            vec![Rangef::new(screen.left(), first), Rangef::new(last, screen.right())]
        };
        let parts = parts.into_iter().map(|part| Rect::from_x_y_ranges(part, screen.y_range()).intersect(screen));
        opening.covered = parts.filter(Rect::is_positive).collect();
        Some((left, right))
    }

    /// The keyboard could set off something below the copy that nobody sees.
    pub(super) fn take_covered_keyboard(&self, ui: &Ui) {
        for part in &self.stage.opening.covered {
            self.take_keyboard_from(ui, *part, true);
        }
    }

    /// After the live view is drawn and flooded, and below what lies above both.
    pub(super) fn paint_opening(&self, ui: &Ui, edges: Option<(Edge, Edge)>) {
        let (opening, painter) = (&self.stage.opening, &self.flooded.painter);
        for (i, part) in opening.covered.iter().enumerate() {
            // not `Sense::click_and_drag`: the keyboard has nothing to do here
            ui.interact(*part, Id::new(("opening", i)), Sense::CLICK | Sense::DRAG);
        }
        let below = ui.ctx().layer_painter(LayerId::background());
        if opening.keeps {
            painter.keep(&below, ui.ctx().screen_rect());
        } else if let Some((left, right)) = edges {
            painter.still_needs_page();
            painter.opening(&below, left, right, opening.keeps_detail());
        }
    }
}

#[cfg(test)]
mod tests {
    use eframe::egui::{pos2, vec2, Color32, Event, Key, Modifiers, MouseWheelUnit, PointerButton, Shape, Vec2};

    use super::super::detail::tests::{detailed, effects, load, play};
    use super::super::tests::{flood, glass, only, place, WINDOW};
    use super::super::{Drawer, WallKind};
    use super::*;
    use crate::app::test_app::{Drawn, TestApp};
    use crate::config::Motion;
    use crate::flood_gl::State;
    use crate::theme::read::{read, FLOOD_TEXT};
    use crate::timeline::{Level, Wish};
    use crate::ui::icons;

    const WIDTH: f32 = 1440.0;
    const FRAME: f32 = 1.0 / 60.0;

    fn waves() -> Edge {
        std::array::from_fn(|i| 80.0 * (i as f32 * 0.4).sin())
    }

    fn opening(now: f32, goal: f32) -> Opening {
        Opening { now, goal, ..Default::default() }
    }

    #[test]
    fn it_opens_from_the_front_to_both_sides() {
        let wobble = waves();
        for front in [0.0, 72.0, 720.0, 1368.0, WIDTH] {
            let (left, right) = opening(0.0, 1.0).edges(front, &wobble, WIDTH);
            assert!((0..EDGE_POINTS).all(|i| left[i] == front + wobble[i] && right[i] == left[i]), "{front}");
            let (left, right) = opening(1.0, 1.0).edges(front, &wobble, WIDTH);
            assert!(left.iter().all(|x| *x < 0.0) && right.iter().all(|x| *x > WIDTH), "{front}");
            for now in [0.01, 0.15, 0.5, 0.85, 0.99] {
                let (left, right) = opening(now, 1.0).edges(front, &wobble, WIDTH);
                assert!(left.iter().zip(&right).all(|(left, right)| left < right), "{front} at {now}");
            }
        }
    }

    #[test]
    fn it_is_open_after_about_a_second() {
        let mut opening = opening(0.0, 1.0);
        for _ in 0..60 {
            assert!(opening.step(FRAME));
        }
        assert!(opening.now > 0.98 && opening.now < 1.0, "{}", opening.now);
        let more = (0..60).take_while(|_| opening.step(FRAME)).count();
        assert!(more < 30 && opening.now == 1.0, "{more}");
    }

    #[test]
    fn closing_turns_around() {
        let mut opening = opening(0.0, 1.0);
        (0..10).for_each(|_| assert!(opening.step(FRAME)));
        let turned_at = opening.now;
        assert!((0.4..0.6).contains(&turned_at), "{turned_at}");
        opening.goal = 0.0;
        opening.step(FRAME);
        assert!(opening.now < turned_at && opening.now > turned_at - 0.05, "{} after {turned_at}", opening.now);
        assert!((0..200).any(|_| !opening.step(FRAME)) && opening.now == 0.0);
    }

    #[test]
    fn the_front_stays_inside_the_window() {
        let still = [0.0; EDGE_POINTS];
        for (front, inside) in [(-50.0, 0.0), (WIDTH + 50.0, WIDTH), (f32::NAN, 0.0)] {
            for now in [0.0, 0.5] {
                assert_eq!(opening(now, 1.0).edges(front, &still, WIDTH), opening(now, 1.0).edges(inside, &still, WIDTH));
            }
            assert_eq!(opening(0.0, 1.0).edges(front, &still, WIDTH).0[0], inside);
        }
    }

    #[test]
    fn it_is_as_fast_at_30_frames() {
        let [fast, slow] = [(30, FRAME), (15, 2.0 * FRAME)].map(|(count, dt)| {
            let mut opening = opening(0.0, 1.0);
            (0..count).for_each(|_| assert!(opening.step(dt)));
            opening.now
        });
        assert!(fast > 0.5 && (fast - slow).abs() < 0.01, "{fast} {slow}");
    }

    fn frames(test: &mut TestApp, count: usize) -> Drawn {
        for _ in 1..count {
            test.frame(vec![]);
        }
        test.frame(vec![])
    }

    fn key(key: Key) -> Event {
        Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE }
    }

    /// Flood with all covers there, everything at rest and shaders that work.
    fn ready_in(window: Vec2) -> TestApp {
        let mut test = flood(window);
        for id in 1..=4 {
            load(&mut test, id, 750);
            load(&mut test, id, 320);
        }
        test.app.flooded.painter.set_state(State::Works);
        test.open_songs(40);
        frames(&mut test, 30);
        test.step = f64::from(FRAME);
        frames(&mut test, 5);
        test
    }

    fn ready() -> TestApp {
        ready_in(WINDOW)
    }

    /// The key is pressed, and the card has the copy.
    fn press_f(test: &mut TestApp) -> Drawn {
        let drawn = test.frame(vec![key(Key::F)]);
        test.app.flooded.painter.hold_page();
        drawn
    }

    fn now(test: &TestApp) -> f32 {
        test.app.stage.opening.now
    }

    fn moves(test: &TestApp) -> bool {
        test.app.stage.opening.moves()
    }

    /// Goes on until it has come this far, in whatever direction.
    fn until(test: &mut TestApp, share: f32) -> Drawn {
        let from = now(test);
        for _ in 0..200 {
            let drawn = test.frame(vec![]);
            assert!(moves(test), "it has ended at {} on its way to {share}", now(test));
            if (now(test) - share) * (from - share) <= 0.0 {
                return drawn;
            }
        }
        panic!("it stands at {}", now(test));
    }

    fn to_the_end(test: &mut TestApp) -> Drawn {
        for _ in 0..200 {
            let drawn = test.frame(vec![]);
            if !moves(test) {
                return drawn;
            }
        }
        panic!("it stands at {}", now(test));
    }

    /// Opens or closes it as far as `share`.
    fn halfway(test: &mut TestApp, share: f32) -> Drawn {
        press_f(test);
        until(test, share)
    }

    fn open() -> TestApp {
        let mut test = ready();
        press_f(&mut test);
        to_the_end(&mut test);
        frames(&mut test, 60);
        test
    }

    fn has(test: &TestApp, name: &str) -> bool {
        test.app.rects.places.iter().any(|(own, _)| own == name)
    }

    /// The view that the last frame has drawn, and nothing of the other one.
    fn drawn_view(test: &TestApp, drawn: &Drawn) -> Live {
        let (nav, close) = (has(test, "nav"), has(test, "close"));
        assert!(nav != close, "nav: {nav}, close: {close}");
        assert_eq!((drawn.contains("Playlists"), drawn.contains(icons::ARROWS_IN_SIMPLE)), (nav, close));
        assert_eq!((test.app.front.is_some(), test.app.stage.is_open), (nav, close));
        if nav { Live::Main } else { Live::Detail }
    }

    fn screen() -> Rect {
        Rect::from_min_size(Pos2::ZERO, WINDOW)
    }

    #[test]
    fn one_more_frame_of_the_main_view_and_then_the_detail_view() {
        let mut test = ready();
        assert_eq!(effects(&test.frame(vec![])), [screen()], "the flood");
        let first = press_f(&mut test);
        assert_eq!(drawn_view(&test, &first), Live::Main);
        assert_eq!(effects(&first), [screen(); 2], "the flood and the copy");
        let second = test.frame(vec![]);
        assert_eq!(drawn_view(&test, &second), Live::Detail);
        let callbacks = effects(&second);
        assert!(callbacks.len() == 2 && callbacks[0] != screen() && callbacks[1] == screen(), "the relief and the opening: {callbacks:?}");
        assert!(now(&test) > 0.0 && now(&test) < 0.1);

        to_the_end(&mut test);
        assert_eq!(effects(&frames(&mut test, 60)).len(), 2, "the relief, and what frees the copy");

        let first = press_f(&mut test);
        assert_eq!(drawn_view(&test, &first), Live::Detail);
        assert!(effects(&first).len() == 2 && effects(&first)[1] == screen(), "the relief and the copy");
        let second = test.frame(vec![]);
        assert_eq!(drawn_view(&test, &second), Live::Main);
        assert_eq!(effects(&second)[..2], [screen(); 2], "the flood and the opening");
    }

    #[test]
    fn a_click_opens_it_like_the_key() {
        let mut test = ready();
        let cover = place(&test, "cover").center();
        test.frame(vec![Event::PointerMoved(cover)]);
        let button = |pressed| Event::PointerButton { pos: cover, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
        test.frame(vec![button(true)]);
        let clicked = test.frame(vec![button(false)]);
        assert!(test.app.now_open && !moves(&test) && clicked.repaint.as_secs_f32() < 0.05);
        let copied = test.frame(vec![]);
        assert!(drawn_view(&test, &copied) == Live::Main && moves(&test) && effects(&copied).len() == 2);
        test.app.flooded.painter.hold_page();
        let drawn = test.frame(vec![]);
        assert!(drawn_view(&test, &drawn) == Live::Detail && now(&test) < 0.1);
    }

    #[test]
    fn no_frame_draws_both_views() {
        let mut test = ready();
        for (goal, live) in [(Live::Detail, Live::Detail), (Live::Main, Live::Main), (Live::Detail, Live::Detail)] {
            let drawn = press_f(&mut test);
            assert!(drawn_view(&test, &drawn) != goal, "the copy is of the other one");
            for _ in 0..200 {
                let drawn = test.frame(vec![]);
                assert_eq!(drawn_view(&test, &drawn), live);
                if !moves(&test) {
                    break;
                }
            }
            assert!(!moves(&test));
        }
    }

    #[test]
    fn a_click_on_the_covered_part_reaches_nothing() {
        let mut test = ready();
        halfway(&mut test, 0.4);
        test.step = 1e-4;
        test.app.audio = crate::audio::Audio::silent();
        test.frame(vec![]);
        let line = place(&test, "timeline").center().y;
        let close = place(&test, "close").center();
        let (covered, seen) = (pos2(30.0, line), pos2(640.0, line));
        assert!(test.app.stage.opening.covers(covered) && test.app.stage.opening.covers(close) && !test.app.stage.opening.covers(seen));
        let place_of = |test: &TestApp| (test.app.position, test.app.queue_index);
        let before = place_of(&test);
        for at in [covered, close] {
            test.click(at);
            assert!(test.app.now_open && place_of(&test) == before, "{at}");
        }
        let zoom = test.app.stage.view.points_per_second();
        let wheel = |delta: f32| Event::MouseWheel { unit: MouseWheelUnit::Line, delta: vec2(0.0, delta), modifiers: Modifiers::NONE };
        test.frame(vec![Event::PointerMoved(covered), wheel(-9.0)]);
        test.step = f64::from(FRAME);
        test.frame(vec![]);
        assert!(test.app.stage.view.points_per_second() >= zoom, "the wheel has zoomed out");
        test.step = 1e-4;
        test.click(seen);
        assert!(place_of(&test) != before, "what can be seen takes clicks");

        // and closing: the main view lives below the copy
        let mut test = open();
        halfway(&mut test, 0.6);
        test.step = 1e-4;
        let drawn = test.frame(vec![]);
        let row = pos2(place(&test, "content").center().x, only(&drawn, "Song 4").center().y);
        assert!(test.app.stage.opening.covers(row));
        test.press(row, PointerButton::Secondary);
        assert!(!frames(&mut test, 2).contains("Play next"));
        let before = only(&drawn, "Song 4");
        test.frame(vec![Event::PointerMoved(row), wheel(-3.0)]);
        for _ in 0..30 {
            assert_eq!(only(&test.frame(vec![]), "Song 4"), before, "the page scrolls below the copy");
        }
        let home = only(&drawn, "Search").center();
        assert!(!test.app.stage.opening.covers(home));
        test.click(home);
        assert!(test.app.view == crate::app::View::Search);
    }

    #[test]
    fn the_seek_line_does_not_see_a_pointer_on_the_picture_over_it() {
        let mut test = open();
        let pointer = pos2(60.0, 821.0);
        test.frame(vec![Event::PointerMoved(pointer)]);
        press_f(&mut test);
        let mut seen = [0, 0];
        for _ in 0..120 {
            let is_covered = test.app.stage.opening.covers(pointer);
            if let Some(line) = &test.app.seek_line {
                seen[usize::from(is_covered)] += 1;
                assert_eq!((line.handle.is_some(), line.mark.is_some()), (!is_covered, !is_covered), "after {seen:?} frames");
            }
            test.frame(vec![]);
        }
        assert!(seen[0] > 0 && seen[1] > 0, "{seen:?}");
    }

    #[test]
    fn the_keyboard_sets_off_nothing_that_is_covered() {
        let mut test = open();
        halfway(&mut test, 0.6);
        test.step = 1e-4;
        for _ in 0..40 {
            test.frame(vec![key(Key::Tab)]);
            test.frame(vec![]);
            let focused = test.ctx.memory(|memory| memory.focused()).and_then(|id| test.ctx.read_response(id));
            let is_covered = focused.as_ref().is_some_and(|response| test.app.stage.opening.covers(response.rect.center()));
            assert!(!is_covered, "{focused:?}");
        }
    }

    #[test]
    fn escape_in_mid_opening_runs_it_back() {
        for press in [Key::Escape, Key::F] {
            let mut test = ready();
            halfway(&mut test, 0.5);
            let mut before = now(&test);
            for goes_up in [false, true, false] {
                for i in 0..6 {
                    let drawn = test.frame(if i == 0 { vec![key(press)] } else { vec![] });
                    assert!((now(&test) > before) == goes_up && (now(&test) - before).abs() < 0.1, "{press:?}: {} after {before}", now(&test));
                    assert!(drawn_view(&test, &drawn) == Live::Detail && effects(&drawn).len() == 2);
                    before = now(&test);
                }
                assert_eq!(test.app.now_open, goes_up);
            }
            let drawn = to_the_end(&mut test);
            assert!(drawn_view(&test, &drawn) == Live::Main && now(&test) == 0.0);
        }
    }

    #[test]
    fn the_close_button_turns_it_round_and_back() {
        let mut test = ready();
        halfway(&mut test, 0.78);
        test.step = 1e-4;
        let close = place(&test, "close").center();
        assert!(!test.app.stage.opening.covers(close));
        for is_open in [false, true, false] {
            test.click(close);
            assert_eq!(test.app.now_open, is_open);
        }
    }

    #[test]
    fn escape_while_it_closes_does_not_open_it_again() {
        let mut test = open();
        test.frame(vec![key(Key::Escape)]);
        test.app.flooded.painter.hold_page();
        until(&mut test, 0.5);
        test.frame(vec![key(Key::Escape)]);
        assert!(!test.app.now_open);
    }

    #[test]
    fn a_view_that_closes_and_turns_round_is_the_same_one() {
        let mut test = open();
        test.app.stage.view.wish(Wish::Level(Level::Queue));
        frames(&mut test, 240);
        let level = |test: &TestApp| test.app.stage.view.level(test.app.stage.scene.as_ref().expect("a timeline").zooms);
        let (zoom, live) = (test.app.stage.view.points_per_second(), test.app.stage.live);
        assert_eq!(level(&test), Level::Queue);
        halfway(&mut test, 0.5);
        test.frame(vec![key(Key::F)]);
        let drawn = to_the_end(&mut test);
        assert!(drawn_view(&test, &drawn) == Live::Detail && level(&test) == Level::Queue);
        assert!((test.app.stage.view.points_per_second() / zoom - 1.0).abs() < 0.01 && test.app.stage.live == live && !test.app.stage.opens);

        press_f(&mut test);
        to_the_end(&mut test);
        press_f(&mut test);
        test.frame(vec![]);
        assert!(test.app.stage.opens && level(&test) != Level::Queue, "one that was closed begins anew");
    }

    /// How opaque the strongest letter of a text is.
    fn opacity(drawn: &Drawn, text: &str) -> u8 {
        let of_text = |shape: &Shape| match shape {
            Shape::Text(shape) if shape.galley.text() == text => {
                let color = |vertex: Color32| shape.override_text_color.unwrap_or(if vertex == Color32::PLACEHOLDER { shape.fallback_color } else { vertex });
                shape.galley.rows.iter().flat_map(|row| &row.visuals.mesh.vertices).map(|vertex| color(vertex.color).a()).max()
            }
            _ => None,
        };
        drawn.shapes.iter().find_map(|clipped| of_text(&clipped.shape)).unwrap_or_else(|| panic!("no {text}"))
    }

    #[test]
    fn without_a_copy_the_view_fades_in() {
        type Break = fn(&TestApp);
        let ways: [(&str, Break); 2] = [("no copy", |test| test.app.flooded.painter.fail_to_keep()), ("no shaders", |test| test.app.flooded.painter.set_state(State::Failed))];
        for (name, fail) in ways {
            let mut test = TestApp::new(WINDOW);
            test.pick(read(FLOOD_TEXT).unwrap());
            test.wait_for_fonts();
            test.app.stage.painter.set_state(crate::relief_gl::State::Works);
            load(&mut test, 2, 750);
            test.app.flooded.painter.set_state(State::Works);
            fail(&test);
            frames(&mut test, 20);
            test.step = f64::from(FRAME);
            let mut before = 0;
            let mut count = 0;
            let mut drawn = test.frame(vec![key(Key::F)]);
            while moves(&test) {
                assert!(has(&test, "close") && effects(&drawn).len() == 1, "{name}: only the relief");
                let is_seen = opacity(&drawn, icons::ARROWS_IN_SIMPLE);
                assert!(is_seen > before || is_seen == 255, "{name}: {is_seen} after {before}");
                (before, count) = (is_seen, count + 1);
                assert!(count < 100, "{name}: it never ends");
                drawn = test.frame(vec![]);
            }
            assert!((12..=16).contains(&count), "{name}: {count} frames");
            assert_eq!(opacity(&drawn, icons::ARROWS_IN_SIMPLE), 255);
            let drawn = test.frame(vec![key(Key::F)]);
            assert!(has(&test, "nav") && !has(&test, "close") && !moves(&test) && drawn.contains("Playlists"), "{name}: closed at once");
        }
    }

    #[test]
    fn a_copy_that_was_never_made_lets_it_fade_in() {
        let mut test = ready();
        test.frame(vec![key(Key::F)]);
        let drawn = test.frame(vec![]);
        assert_eq!(drawn_view(&test, &drawn), Live::Detail);
        assert!(effects(&drawn).len() == 1 && opacity(&drawn, icons::ARROWS_IN_SIMPLE) < 100, "nothing hides that there is no copy");
    }

    #[test]
    fn a_window_opened_again_shows_the_view_at_rest() {
        for shares in [None, Some(0.5)] {
            let mut test = ready();
            press_f(&mut test);
            if let Some(share) = shares {
                until(&mut test, share);
            } else {
                to_the_end(&mut test);
            }
            test.app.closing_to_tray = true;
            test.app.detach();
            test.ctx = egui::Context::default();
            crate::ui::apply_theme(&test.ctx);
            test.app.egui_ctx = Some(test.ctx.clone());
            test.app.fonts.set_up(&test.ctx);
            test.wait_for_fonts();
            for _ in 0..3 {
                let drawn = test.frame(vec![]);
                assert!(has(&test, "close") && !moves(&test) && opacity(&drawn, icons::ARROWS_IN_SIMPLE) == 255);
            }
        }
    }

    /// The detail view and nothing over it. The copy is let go.
    fn is_at_rest(test: &TestApp, drawn: &Drawn) {
        assert!(!moves(test) && has(test, "close") && now(test) == 1.0);
        assert!(effects(drawn).iter().filter(|area| area.size() == drawn.window).count() <= 1 && test.app.stage.opening.covered.is_empty());
        assert_eq!(opacity(drawn, icons::ARROWS_IN_SIMPLE), 255);
    }

    #[test]
    fn a_resize_ends_the_movement() {
        type Change = fn(&mut TestApp);
        let changes: [Change; 2] = [|test| test.window = vec2(1000.0, 650.0), |test| test.pixels_per_point = 1.5];
        for change in changes {
            let mut test = ready();
            halfway(&mut test, 0.4);
            change(&mut test);
            let drawn = test.frame(vec![]);
            is_at_rest(&test, &drawn);
        }
    }

    #[test]
    fn a_song_change_in_mid_opening_does_not_move_the_edges() {
        let covered = |changes: bool| -> Vec<Vec<Rect>> {
            let mut test = ready();
            test.app.cfg.motion = Motion::Calm;
            frames(&mut test, 60);
            halfway(&mut test, 0.3);
            if changes {
                play(&mut test, 3);
                test.app.position = 0.0;
            }
            (0..10).map(|_| {
                test.frame(vec![]);
                assert_eq!(test.app.stage.opening.covered.len(), 2);
                test.app.stage.opening.covered.clone()
            }).collect()
        };
        assert_eq!(covered(false), covered(true));
    }

    #[test]
    fn nothing_opens_in_a_hidden_window() {
        for share in [None, Some(0.4)] {
            let mut test = ready();
            if let Some(share) = share {
                halfway(&mut test, share);
            }
            test.app.window_hidden = true;
            test.frame(if share.is_none() { vec![key(Key::F)] } else { vec![] });
            for _ in 0..3 {
                let drawn = test.frame(vec![]);
                assert!(!moves(&test) && drawn.repaint.as_secs_f32() > 0.4, "{:?}", drawn.repaint);
            }
            test.app.window_hidden = false;
            let drawn = test.frame(vec![]);
            is_at_rest(&test, &drawn);
        }
    }

    #[test]
    fn glass_opens_as_before() {
        // a view with a relief and no flood before it, and a flood before today's player
        let mut relief = detailed("layout = \"close relief\"\n");
        relief.app.now_open = false;
        let flooded = "format = 2\nname = \"Test\"\n[colors]\nrecipe = \"duo\"\n[main]\nbackground = \"flood\"\nlayout = \"nav content controls\"\n";
        let mut of_flood = TestApp::new(WINDOW);
        of_flood.pick(read(flooded).unwrap());
        for mut test in [glass(), relief, of_flood] {
            test.app.flooded.painter.set_state(State::Works);
            frames(&mut test, 30);
            for opens in [true, false] {
                let drawn = test.frame(vec![key(Key::F)]);
                assert_eq!((drawn.contains(icons::ARROWS_IN_SIMPLE), moves(&test)), (opens, false), "in the same frame");
                if opens {
                    assert_eq!(opacity(&drawn, icons::ARROWS_IN_SIMPLE), 255);
                }
                frames(&mut test, 3);
            }
        }
    }

    #[test]
    fn it_ends_when_its_views_are_gone() {
        type End = fn(&mut TestApp);
        let ends: [(&str, End); 4] = [
            ("no song", |test| test.app.current = None),
            ("signed out", |test| test.app.logout()),
            ("Glass", |test| test.app.cfg.theme = crate::theme::files::GLASS.into()),
            ("the look of WinAMP", |test| test.app.cfg.winamp.enabled = true),
        ];
        for (name, end) in ends {
            for closes in [false, true] {
                let mut test = if closes { open() } else { ready() };
                halfway(&mut test, 0.5);
                end(&mut test);
                test.frame(vec![]);
                if test.app.winamp.is_some() {
                    test.app.leave_winamp(&test.ctx.clone(), false);
                    test.app.cfg.winamp.enabled = false;
                    test.frame(vec![]);
                }
                assert!(!moves(&test) && test.app.stage.opening.covered.is_empty(), "{name}, closes: {closes}");
            }
        }
    }

    #[test]
    fn a_pass_that_egui_throws_away_changes_nothing() {
        let shares = |discards: bool| -> Vec<(f32, bool, usize)> {
            let mut test = ready();
            test.discards = discards;
            let mut all = Vec::new();
            for i in 0..8 {
                let drawn = test.frame(if i == 0 { vec![key(Key::F)] } else { vec![] });
                test.app.flooded.painter.hold_page();
                all.push((now(&test), has(&test, "close"), effects(&drawn).len()));
            }
            all
        };
        let (once, twice) = (shares(false), shares(true));
        assert!(once[0].1 != once[1].1 && once[7].0 > once[1].0, "{once:?}");
        assert_eq!(once, twice);
    }

    #[test]
    fn the_playhead_comes_from_the_front() {
        let mut test = ready();
        test.app.position = 180.0;
        frames(&mut test, 60);
        let front = test.app.front.unwrap();
        press_f(&mut test);
        let (mut before, mut last_step) = (front, f32::INFINITY);
        for _ in 0..200 {
            test.frame(vec![]);
            let stage = &test.app.stage;
            let scene = stage.scene.as_ref().unwrap();
            let head = scene.playhead(&stage.view);
            let sung = scene.reach(&stage.view, &scene.axis.spans[scene.axis.current]);
            let time = (f64::from(head - sung.min) / f64::from(stage.view.points_per_second())) as f32;
            assert!((time - 180.0).abs() < 1.0, "the song moves with it: {time}");
            assert!((scene.time_at(&stage.view, head) - 180.0).abs() < 1.0, "and so does the pointer");
            assert!(head <= before + 0.01 && before - head < 100.0, "{head} after {before}");
            (last_step, before) = (before - head, head);
            if test.app.stage.opening.way == Way::Rest {
                break;
            }
        }
        assert!((before - 0.34 * WINDOW.x).abs() < 0.01 && last_step < 1.0, "{before}, {last_step}");
        assert!((front - 1296.0).abs() < 2.0);
    }

    #[test]
    fn calm_has_no_waves() {
        let is_straight = |motion: Motion| {
            let mut test = ready();
            test.app.cfg.motion = motion;
            frames(&mut test, 120);
            halfway(&mut test, 0.3);
            // the two parts would meet at the edges, but with waves each has the room for its own
            let covered = &test.app.stage.opening.covered;
            let (left, right) = test.app.stage.opening.edges(720.0, &[0.0; EDGE_POINTS], WINDOW.x);
            (covered[0].right() - left[0]).abs() < 1.0 && (covered[1].left() - right[0]).abs() < 1.0
        };
        assert!(is_straight(Motion::Calm) && !is_straight(Motion::Full));
    }

    #[test]
    fn what_lies_above_the_views_is_in_no_copy() {
        let mut test = ready();
        for _ in 0..2 {
            test.app.toast = Some(("Saved".into(), std::time::Instant::now()));
            test.app.open_drawer(Drawer::Queue);
            test.app.settings_open = false;
            frames(&mut test, 30);
            let opens = !test.app.now_open;
            // the key would close the drawer
            test.app.now_open = opens;
            for i in 0..12 {
                let drawn = test.frame(vec![]);
                test.app.flooded.painter.hold_page();
                let at = |found: &dyn Fn(&Shape) -> bool| -> Vec<usize> { drawn.shapes.iter().enumerate().filter(|(_, clipped)| found(&clipped.shape)).map(|(at, _)| at).collect() };
                let text = |wanted: &'static str| at(&|shape| matches!(shape, Shape::Text(text) if text.galley.text() == wanted));
                let callbacks = at(&|shape| matches!(shape, Shape::Callback(callback) if callback.rect == screen()));
                assert_eq!(text("Saved").len(), 1, "opens {opens}, frame {i}");
                assert!(!callbacks.is_empty() && callbacks.last() < text("Saved").first(), "opens {opens}, frame {i}");
                let drawer = drawn.shapes.iter().position(|clipped| matches!(&clipped.shape, Shape::Rect(rect) if rect.rect.width() == 360.0 && rect.rect.height() == WINDOW.y));
                assert!(callbacks.last() < drawer.as_ref(), "opens {opens}, frame {i}: the drawer at {drawer:?}, {callbacks:?}");
            }
            test.app.drawer = None;
            to_the_end(&mut test);
        }
    }

    #[test]
    fn at_rest_it_costs_nothing() {
        let mut test = ready();
        test.app.playing = false;
        frames(&mut test, 240);
        for _ in 0..2 {
            press_f(&mut test);
            let drawn = test.frame(vec![]);
            assert_eq!(drawn.repaint, std::time::Duration::ZERO, "as often as the screen shows it");
            to_the_end(&mut test);
            test.app.flooded.painter.set_state(State::Works);
            let drawn = frames(&mut test, 240);
            assert!(drawn.repaint.as_secs_f32() > 0.45, "{:?}", drawn.repaint);
        }
        // the flood goes on below the view, but asks for no frames
        test.app.playing = true;
        test.app.cfg.motion = Motion::Calm;
        press_f(&mut test);
        to_the_end(&mut test);
        test.app.stage.view.wish(Wish::Level(Level::Song));
        let drawn = frames(&mut test, 300);
        assert!(test.app.stage.is_open && drawn.repaint.as_secs_f32() > 0.1, "{:?}", drawn.repaint);
    }

    #[test]
    fn it_closes_at_the_front_where_the_song_is_by_then() {
        let mut test = open();
        test.app.position = 150.0;
        frames(&mut test, 60);
        press_f(&mut test);
        test.frame(vec![]);
        assert!((test.app.front.unwrap() - 1080.0).abs() < 2.0, "{:?}", test.app.front);
    }

    #[test]
    fn a_wall_in_motion_waits_below_the_opening() {
        let mut test = ready();
        test.app.open_wall(WallKind::Playlists);
        while test.app.wall.t < 0.4 {
            test.frame(vec![]);
        }
        // the copy shows the wall as far as it has come, and the wall needs the page before
        let copied = press_f(&mut test);
        let t = test.app.wall.t;
        assert_eq!(effects(&copied).len(), 5, "page, curtain, two floods and the copy");
        assert_eq!(effects(&copied)[4], screen());
        until(&mut test, 0.5);
        assert_eq!(test.app.wall.t, t);
        test.frame(vec![key(Key::F)]);
        let drawn = to_the_end(&mut test);
        assert!(drawn_view(&test, &drawn) == Live::Main && test.app.wall.t > t && test.app.wall.t < t + 0.05, "it goes on from there");
        assert_eq!(effects(&drawn)[..4].len(), 4);

        press_f(&mut test);
        to_the_end(&mut test);
        assert_eq!(test.app.wall.t, 1.0);
    }

    #[test]
    fn a_wall_that_opens_below_the_copy_fades() {
        let mut test = open();
        halfway(&mut test, 0.6);
        test.app.open_wall(WallKind::Playlists);
        let mut before = 0.0;
        while test.app.wall.t < 1.0 {
            let drawn = test.frame(vec![]);
            assert!(test.app.wall.t > before);
            before = test.app.wall.t;
            assert_eq!(effects(&drawn)[..2], [screen(); 2], "the flood and the opening: the page would be the copy");
            assert!(effects(&drawn).len() == 2);
        }
        to_the_end(&mut test);
        test.app.close_wall();
        test.frame(vec![]);
        test.app.flooded.painter.hold_page();
        assert_eq!(effects(&test.frame(vec![])).len(), 4, "later it flows again");
    }

    #[test]
    fn the_copy_shows_the_main_view_as_it_was() {
        let mut test = ready();
        let texts = |drawn: &Drawn| -> Vec<(String, Rect)> {
            let text = |shape: &Shape| if let Shape::Text(text) = shape { Some((text.galley.text().to_owned(), text.visual_bounding_rect())) } else { None };
            drawn.shapes.iter().filter_map(|clipped| text(&clipped.shape)).collect()
        };
        test.app.playing = false;
        test.app.playlists = (0..20).map(|i| crate::model::Playlist { uuid: format!("list-{i}"), title: format!("List {i}"), ..Default::default() }).collect();
        test.app.open_wall(WallKind::Playlists);
        frames(&mut test, 120);
        let tile = test.frame(vec![]).texts("List 3").into_iter().last().unwrap().center();
        test.frame(vec![Event::PointerMoved(tile)]);
        let before = frames(&mut test, 60);
        assert!(before.texts("List 3").len() > 1, "the wall names it below");
        assert_eq!(texts(&press_f(&mut test)), texts(&before));
    }

    #[test]
    fn a_search_from_the_detail_view_gets_the_keyboard() {
        let mut test = open();
        test.frame(vec![Event::Key { key: Key::F, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::COMMAND }]);
        test.app.flooded.painter.hold_page();
        frames(&mut test, 10);
        assert!(moves(&test) && !test.app.now_open);
        test.frame(vec![Event::Text("neon".into())]);
        assert_eq!(test.app.search_query, "neon");
        to_the_end(&mut test);
        test.frame(vec![Event::Text("s".into())]);
        assert_eq!(test.app.search_query, "neons");
    }

    #[test]
    fn what_is_typed_after_a_search_goes_to_its_field() {
        type Start = fn() -> TestApp;
        fn at(share: f32) -> TestApp {
            let mut test = ready();
            halfway(&mut test, share);
            test
        }
        fn turned_back() -> TestApp {
            let mut test = at(0.6);
            test.frame(vec![key(Key::Escape)]);
            test
        }
        fn with_drawer(mut test: TestApp) -> TestApp {
            test.app.open_drawer(Drawer::Queue);
            frames(&mut test, 5);
            test
        }
        fn closing() -> TestApp {
            let mut test = open();
            halfway(&mut test, 0.6);
            test
        }
        let starts: [(&str, Start); 11] = [
            ("the main view", ready),
            ("just begun", || at(0.1)),
            ("half way", || at(0.5)),
            ("nearly open", || at(0.78)),
            ("the playhead still moves", || {
                let mut test = at(0.78);
                to_the_end(&mut test);
                test
            }),
            ("turned back", turned_back),
            ("open", open),
            ("closing", closing),
            ("half way with a drawer", || with_drawer(at(0.05))),
            ("open with a drawer", || with_drawer(open())),
            ("Glass", || {
                let mut test = glass();
                test.app.now_open = true;
                frames(&mut test, 20);
                test
            }),
        ];
        let command_f = Event::Key { key: Key::F, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::COMMAND };
        for (name, start) in starts {
            for find in [vec![command_f.clone()], vec![key(Key::Slash), Event::Text("/".into())]] {
                let mut test = start();
                let before = (test.app.cfg.volume, test.app.playing);
                test.frame(find);
                test.app.flooded.painter.hold_page();
                for (letter, text) in [(Key::M, "m"), (Key::U, "u"), (Key::S, "s"), (Key::Space, " "), (Key::F, "f")] {
                    test.frame(vec![key(letter), Event::Text(text.into())]);
                }
                assert_eq!((test.app.search_query.as_str(), test.app.now_open), ("mus f", false), "{name}");
                assert_eq!((test.app.cfg.volume, test.app.playing), before, "{name}");
            }
        }
    }

    #[test]
    fn a_search_ends_an_opening_that_it_turns_back() {
        let mut test = ready();
        halfway(&mut test, 0.5);
        let drawn = test.frame(vec![Event::Key { key: Key::F, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::COMMAND }]);
        assert!(!moves(&test) && drawn_view(&test, &drawn) == Live::Main && test.app.view == crate::app::View::Search);

        // from the open view it closes as ever
        let mut test = open();
        test.frame(vec![Event::Key { key: Key::F, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::COMMAND }]);
        test.app.flooded.painter.hold_page();
        frames(&mut test, 5);
        assert!(moves(&test) && test.app.stage.opening.keeps_detail());
    }

    #[test]
    fn the_queue_button_turns_a_closing_view_back_to_the_queue_level() {
        let mut test = open();
        halfway(&mut test, 0.5);
        assert!(test.app.stage.opening.keeps_detail(), "it still closes");
        test.app.carry_out(super::super::Want::Queue);
        to_the_end(&mut test);
        frames(&mut test, 60);
        assert!(test.app.now_open && test.app.is_on_queue_level());
    }

    #[test]
    fn another_page_ends_an_opening_that_is_turned_back() {
        type Choose = fn(&mut TestApp);
        let choices: [(&str, Choose, bool); 4] = [
            ("an artist", |test| test.app.open_artist(7, None), true),
            ("home", |test| test.app.go_home(), true),
            ("another list", |test| {
                test.app.now_open = false;
                test.app.open_playlist.as_mut().unwrap().uuid = "Evening".into();
            }, true),
            ("the same page", |test| test.app.show_page(), false),
        ];
        for (name, choose, ends) in choices {
            let mut test = ready();
            halfway(&mut test, 0.5);
            choose(&mut test);
            let drawn = test.frame(vec![]);
            assert_eq!(moves(&test), !ends, "{name}");
            assert!(drawn_view(&test, &drawn) == if ends { Live::Main } else { Live::Detail }, "{name}");

            let mut test = open();
            choose(&mut test);
            test.frame(vec![]);
            test.app.flooded.painter.hold_page();
            test.frame(vec![]);
            assert!(moves(&test), "{name}: the new page is the one that comes");
        }

        let mut test = ready();
        halfway(&mut test, 0.5);
        test.app.open_playlist.as_mut().unwrap().uuid = "Evening".into();
        test.frame(vec![]);
        assert!(moves(&test), "nobody goes back to that page");
    }

    fn moves_the_wall_at_once(was_open: bool, choose: fn(&mut App)) {
        let mut test = ready();
        test.app.go_home();
        if was_open {
            test.app.open_wall(WallKind::Playlists);
        }
        frames(&mut test, 120);
        halfway(&mut test, 0.6);
        choose(&mut test.app);
        let mut before = f32::from(u8::from(was_open));
        assert_eq!(test.app.wall.t, before);
        for i in 0..5 {
            let drawn = test.frame(vec![]);
            assert!(!moves(&test) && drawn_view(&test, &drawn) == Live::Main, "frame {i}");
            let step = (test.app.wall.t - before).abs();
            assert!(step > 0.0 && step < 0.1, "from {before} to {}", test.app.wall.t);
            before = test.app.wall.t;
            assert_eq!(effects(&drawn).len(), 4, "page, curtain and two floods in frame {i}");
        }
    }

    #[test]
    fn home_from_a_turned_back_opening_closes_the_wall_at_once() {
        moves_the_wall_at_once(true, App::go_home);
    }

    #[test]
    fn the_wall_opens_at_once_from_a_turned_back_opening() {
        moves_the_wall_at_once(false, |app| app.open_wall(WallKind::Playlists));
    }

    #[test]
    fn it_is_over_when_nothing_is_left_to_be_seen() {
        for (window, scale) in [(WINDOW, 1.0), (vec2(640.0, 400.0), 1.5)] {
            for (closes, turns) in [(false, false), (false, true), (true, false), (true, true)] {
                let mut test = ready_in(window);
                test.pixels_per_point = scale;
                frames(&mut test, 60);
                if closes {
                    press_f(&mut test);
                    to_the_end(&mut test);
                    frames(&mut test, 60);
                }
                press_f(&mut test);
                if turns {
                    until(&mut test, 0.5);
                    test.frame(vec![key(Key::F)]);
                }
                let mut frames_without = 0;
                while moves(&test) {
                    let opening = &test.app.stage.opening;
                    let waves = if opening.keeps { 0.0 } else { 20.0 * (1.0 - opening.share()) };
                    let is_shut = opening.goal == 0.0 && opening.share() * (window.x + 180.0) * scale < 1.0;
                    // by its front in the middle, either edge has as far to go
                    let is_open = opening.goal == 1.0 && opening.share() * (window.x / 2.0 + 90.0) > window.x / 2.0 + 8.0 + waves;
                    frames_without += usize::from(is_shut || is_open);
                    assert!(frames_without <= 1, "{window}, closes {closes}, turns {turns}: at {}", opening.now);
                    test.frame(vec![]);
                }
                assert!(closes == turns || frames_without == 1, "{window}, closes {closes}: over while there still was something to see");
                assert!(test.app.stage.opening.covered.is_empty() && test.app.stage.opening.live == if closes == turns { Live::Detail } else { Live::Main });
            }
        }
    }

    #[test]
    fn the_playhead_goes_on_without_the_copy() {
        let head = |test: &TestApp| test.app.stage.scene.as_ref().unwrap().playhead(&test.app.stage.view);
        let place = 0.34 * WINDOW.x;
        let arriving = || {
            let mut test = ready();
            test.app.playing = false;
            test.app.position = 180.0;
            frames(&mut test, 60);
            press_f(&mut test);
            until(&mut test, 0.75);
            let mut last = head(&test);
            loop {
                let drawn = test.frame(vec![]);
                assert!(last - head(&test) < 25.0, "{} after {last}", head(&test));
                last = head(&test);
                if !moves(&test) {
                    assert!(!test.app.stage.opening.has_the_copy() && drawn.repaint.as_secs_f32() < 0.04, "{:?}", drawn.repaint);
                    break;
                }
            }
            assert!(last > place + 5.0, "it is there already");
            test
        };
        let mut test = arriving();
        let mut last = head(&test);
        for _ in 0..90 {
            test.frame(vec![]);
            assert!(head(&test) <= last + 0.01 && last - head(&test) < 12.0, "{} after {last}", head(&test));
            last = head(&test);
        }
        assert!((last - place).abs() < 0.01);

        // closed on the way, it does not jump in the copy
        let mut test = arriving();
        let before = head(&test);
        press_f(&mut test);
        assert!(moves(&test) && (head(&test) - before).abs() < 1.0, "{} after {before}", head(&test));
    }

    #[test]
    fn a_song_below_the_copy_is_not_pointed_at() {
        let mut test = open();
        halfway(&mut test, 0.35);
        test.step = 1e-4;
        let drawn = test.frame(vec![]);
        let row = only(&drawn, "Song 4").center();
        let covered = test.app.stage.opening.covered[0];
        assert!(place(&test, "content").contains(row));
        for (x, is_seen) in [(covered.center().x, false), (covered.left() - 10.0, true)] {
            let at = pos2(x, row.y);
            assert!(place(&test, "content").contains(at) && test.app.stage.opening.covers(at) != is_seen, "{at} in {covered}");
            test.frame(vec![Event::PointerMoved(at)]);
            frames(&mut test, 2);
            assert_eq!(test.app.hover.is_some(), is_seen, "{at}");
        }
    }

    #[test]
    fn home_is_marked_in_the_copy_as_it_was() {
        let mut test = ready();
        test.pick(read(&FLOOD_TEXT.replace("style = \"text\"\nshow = [\"home\"", "style = \"covers\"\nshow = [\"home\"")).unwrap());
        test.app.cfg.sidebar_expanded = true;
        test.app.go_home();
        frames(&mut test, 90);
        let rows = |drawn: &Drawn| -> Vec<(Rect, Color32)> {
            let row = |shape: &Shape| if let Shape::Rect(row) = shape { Some((row.rect, row.fill)) } else { None };
            drawn.shapes.iter().filter_map(|clipped| row(&clipped.shape)).collect()
        };
        let before = rows(&frames(&mut test, 1));
        assert_eq!(rows(&press_f(&mut test)), before);
    }
}
