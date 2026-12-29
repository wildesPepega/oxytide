//! What the detail view keeps from frame to frame: how far everything in it is on its way.

use std::collections::{BTreeSet, HashMap};

use eframe::egui::{Color32, Pos2, Rangef, Rect, TextureHandle, Vec2};

use super::opening::Opening;
use super::queue_level::{Press, Shown, Target};
use super::ribbon::Ribbon;
use crate::app::sight::Sight;
use crate::lyrics::smoothstep;
use crate::model::Track;
use crate::relief::Ladder;
#[cfg(test)]
use crate::relief::Cover;
use crate::relief_gl::Painter;
use crate::timeline::{self, Axis, Now, Span, Wave, Zooms};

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
    /// The songs on the timeline, each with the pass in which it was last drawn.
    pub waves: HashMap<u64, (Wave, u64)>,
    pub grab: Option<Grab>,
    /// The mouse button went down on the covers of the queue level.
    pub press: Option<Press>,
    /// The cover on which a mouse button went down last, whichever it was.
    pub menu_on: Option<Target>,
    /// For the next opening of the view, in place of [`timeline::Wish::Auto`].
    pub opens_on: Option<timeline::Wish>,
    /// What the queue button took the view away from.
    pub before_queue: Option<timeline::Wish>,
    /// Where and when a click on a cover or in the list started its song.
    pub started: Option<(Pos2, f64)>,
    /// Where a click removed a song, until the pointer moves away.
    pub removed_at: Option<Pos2>,
    /// From where to where the relief reaches, inside its padding.
    pub relief: Option<Rangef>,
    /// Those covers in the last frame that had any.
    pub row: Vec<Shown>,
    pub ribbon: Ribbon,
    pub fade: Fade,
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

/// The seconds in which the text on the timeline goes out before it is exchanged, and in which the new one comes.
const FADE_OUT: f32 = 0.18;
const FADE_IN: f32 = 0.25;

/// The text on the timeline, on its way out or in.
#[derive(Default)]
pub struct Fade {
    /// From 0 to 1.
    gone: f32,
    /// When it moved last, while it is under way.
    since: Option<f64>,
    is_drawn: bool,
    /// In the frame before.
    was_drawn: bool,
}

impl Fade {
    pub fn note_drawn(&mut self) {
        self.is_drawn = true;
    }

    pub fn opacity(&self) -> f32 {
        1.0 - self.gone
    }

    pub fn is_under_way(&self) -> bool {
        self.since.is_some()
    }

    /// `is_outdated`: other lyrics are wanted than those that are shown. Returns whether they can be exchanged
    /// now. Text that is not drawn has nowhere to go from.
    pub fn step(&mut self, is_outdated: bool, clock: f64) -> bool {
        if !self.was_drawn {
            (self.gone, self.since) = (0.0, None);
            return is_outdated;
        }
        let passed = self.since.map_or(0.0, |since| (clock - since) as f32);
        let moved = if is_outdated { passed / FADE_OUT } else { -passed / FADE_IN };
        self.gone = (self.gone + moved).clamp(0.0, 1.0);
        self.since = (is_outdated || self.gone > 0.0).then_some(clock);
        is_outdated && self.gone == 1.0
    }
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
    /// Whether the cover rises at all.
    pub rises: bool,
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
        self.fade.was_drawn = std::mem::take(&mut self.fade.is_drawn);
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
        self.rise.insert(song.id, if goal.rises { self.live } else { 0.0 });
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
            moves |= follow(rise, if *id == song && goal.rises { self.live } else { 0.0 }, 3.6, dt, NEAR);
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
        self.live > NEAR && goal.amount > 0.0 && goal.rises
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::test_app::song;

    const PLAYS: Goal = Goal { is_live: true, rises: true, mouse: Vec2::ZERO, amount: 1.0, far: 0.0 };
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
    fn a_cover_that_may_not_rise_sinks_and_stays_down() {
        let flat = Goal { rises: false, ..PLAYS };
        let mut stage = stage(PLAYS);
        frame(&mut stage, flat);
        assert!((0.8..1.0).contains(&stage.risen(0, 2)) && stage.moves, "it jumps: {}", stage.risen(0, 2));
        steps(&mut stage, 3.0, flat);
        assert_eq!((stage.risen(0, 2), stage.live, stage.moves), (0.0, 1.0, false));
        stage.change(&song(3), true);
        steps(&mut stage, 3.0, flat);
        assert_eq!((stage.risen(0, 3), stage.moves), (0.0, false));
        stage.settle(&song(2), flat);
        assert_eq!(stage.risen(0, 2), 0.0);
        steps(&mut stage, 3.0, PLAYS);
        assert_eq!(stage.risen(0, 2), 1.0);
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
