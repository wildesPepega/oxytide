//! What the detail view keeps from frame to frame: how far everything in it is on its way.

use std::collections::HashMap;

use eframe::egui::{Color32, TextureHandle, Vec2};

use crate::lyrics::smoothstep;
use crate::model::Track;
use crate::relief::Ladder;
#[cfg(test)]
use crate::relief::Cover;
use crate::relief_gl::Painter;
use crate::timeline;

/// Belongs to one window.
#[derive(Default)]
pub struct Stage {
    pub painter: Painter,
    pub ladder: Ladder,
    /// 1 while a song plays.
    pub live: f32,
    /// The pointer in the window, from -1 to 1.
    pub mouse: Vec2,
    /// The place in the middle of the view, counted from the current song.
    pub focus: f32,
    /// How far the cover of each song has risen.
    pub rise: HashMap<u64, f32>,
    #[expect(dead_code, reason = "the timeline is not drawn yet")]
    pub view: timeline::View,
    /// Whether the detail view asked for the next frame at once.
    pub moves: bool,
    /// The same of the frame before.
    pub asked: bool,
    /// The pass in which it was last drawn.
    pub pass: Option<u64>,
    /// Whether this frame shows a view with a relief.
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

#[derive(Clone, Copy)]
pub struct Goal {
    pub is_live: bool,
    pub mouse: Vec2,
    /// How much of the movement the user and the design want.
    pub amount: f32,
}

/// How near something is to its goal when it is there.
const NEAR: f32 = 0.004;
/// The covers go by most of the window's width each, so for them that would be a jump of some pixels.
const NEAR_PLACE: f32 = 5e-4;
/// Covers further from the middle are never seen, in places.
const REACH: f32 = 1.5;

/// Whether it still is on its way.
fn follow(value: &mut f32, goal: f32, rate: f32, dt: f32, near: f32) -> bool {
    *value += (goal - *value) * timeline::share_of_way(rate, dt);
    if (goal - *value).abs() <= near || !value.is_finite() {
        *value = goal;
    }
    *value != goal
}

impl Stage {
    pub fn begin_frame(&mut self) {
        self.asked = std::mem::take(&mut self.moves);
        self.is_open = false;
    }

    /// Everything is where it belongs.
    pub fn settle(&mut self, song: &Track, goal: Goal) {
        self.lie_flat(song, goal);
        self.rise.insert(song.id, self.live);
        self.moves = self.is_moved_by_music(goal);
    }

    /// There is nothing to see of the relief. It rises from there when there is.
    pub fn lie_flat(&mut self, song: &Track, goal: Goal) {
        self.live = f32::from(goal.is_live);
        self.mouse = goal.mouse;
        self.focus = 0.0;
        self.rise.clear();
        self.passing.clear();
        self.song = Some(song.clone());
        self.moves = false;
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
        // the mouse turns nothing that lies flat
        if self.rise.values().any(|rise| *rise > 0.0) {
            moves |= follow(&mut self.mouse.x, goal.mouse.x, 4.0, dt, NEAR);
            moves |= follow(&mut self.mouse.y, goal.mouse.y, 4.0, dt, NEAR);
        } else {
            self.mouse = goal.mouse;
        }
        moves |= follow(&mut self.focus, 0.0, 5.0, dt, NEAR_PLACE);
        if self.focus == 0.0 {
            self.passing.clear();
        }
        self.moves = moves || self.is_moved_by_music(goal);
    }

    fn is_moved_by_music(&self, goal: Goal) -> bool {
        self.live > NEAR && goal.amount > 0.0
    }

    /// The places that can be seen, the current one last, so that it lies on top.
    pub fn places(&self) -> impl Iterator<Item = i32> {
        let (first, last) = ((self.focus - REACH).ceil() as i32, (self.focus + REACH).floor() as i32);
        (first..=last).filter(|away| *away != 0).chain((first <= 0 && last >= 0).then_some(0))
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

    const PLAYS: Goal = Goal { is_live: true, mouse: Vec2::ZERO, amount: 1.0 };
    const RESTS: Goal = Goal { is_live: false, ..PLAYS };

    fn stage(goal: Goal) -> Stage {
        let mut stage = Stage::default();
        stage.settle(&song(2), goal);
        stage
    }

    fn steps(stage: &mut Stage, seconds: f32, goal: Goal) {
        for _ in 0..(seconds * 60.0) as u32 {
            stage.step(1.0 / 60.0, goal);
        }
    }

    /// Where the covers are seen, from the middle of the view.
    fn seen(stage: &Stage) -> Vec<(i32, f32)> {
        stage.places().map(|away| (away, away as f32 - stage.focus)).collect()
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
        stage.step(1.0 / 60.0, calm);
        assert!(!stage.moves);
        let turned = Goal { mouse: Vec2::new(1.0, -0.5), ..calm };
        stage.step(1.0 / 60.0, turned);
        assert!(stage.moves && stage.mouse.x > 0.0 && stage.mouse.x < 1.0);
        steps(&mut stage, 3.0, turned);
        assert_eq!((stage.mouse, stage.moves), (turned.mouse, false));
    }

    #[test]
    fn the_mouse_over_a_flat_cover_costs_no_frames() {
        let mut stage = stage(RESTS);
        let turned = Goal { mouse: Vec2::new(1.0, -0.5), ..RESTS };
        stage.step(1.0 / 60.0, turned);
        assert_eq!((stage.mouse, stage.moves), (turned.mouse, false));
    }
}
