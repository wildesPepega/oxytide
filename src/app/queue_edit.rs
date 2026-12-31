//! Changes of the queue by hand, and how they are taken back.

use std::collections::VecDeque;

use super::jam::SavedQueue;
use super::{App, By};
use crate::audio::AudioCmd;
use crate::model::Track;

const MOST_STEPS: usize = 10;
/// In all steps together.
const MOST_SONGS: usize = 20_000;

pub(super) enum Step {
    Added { indices: Vec<usize> },
    /// Where each song was in the queue and in the shuffled order, lowest index first.
    Removed { songs: Vec<(usize, Option<usize>, Track)> },
    /// Places in the order the songs play in.
    Moved { from: usize, to: usize },
    Replaced { queue: Box<SavedQueue>, was_playing: bool, was_shuffled: bool },
}

impl Step {
    fn songs(&self) -> usize {
        match self {
            Self::Added { .. } | Self::Moved { .. } => 0,
            Self::Removed { songs } => songs.len(),
            Self::Replaced { queue, .. } => queue.queue.len(),
        }
    }
}

struct Kept {
    /// No other one gets it.
    number: u64,
    step: Step,
    /// [`App::queue_edited`] before it.
    was_edited: bool,
}

/// What can be taken back, the last change at the end.
#[derive(Default)]
pub(super) struct Steps {
    steps: VecDeque<Kept>,
    number: u64,
}

impl Steps {
    fn push(&mut self, step: Step, was_edited: bool) {
        self.number += 1;
        self.steps.push_back(Kept { number: self.number, step, was_edited });
        let mut songs: usize = self.steps.iter().map(|kept| kept.step.songs()).sum();
        while self.steps.len() > MOST_STEPS || songs > MOST_SONGS {
            songs -= self.steps.pop_front().map_or(0, |kept| kept.step.songs());
        }
    }

    pub fn clear(&mut self) {
        self.steps.clear();
    }

    pub fn newest(&self) -> Option<u64> {
        self.steps.back().map(|kept| kept.number)
    }

    /// Those that an undo can bring back.
    pub fn songs_mut(&mut self) -> impl Iterator<Item = &mut Track> {
        self.steps.iter_mut().flat_map(|kept| {
            let (removed, replaced) = match &mut kept.step {
                Step::Added { .. } | Step::Moved { .. } => (None, None),
                Step::Removed { songs } => (Some(songs), None),
                Step::Replaced { queue, .. } => (None, Some(queue)),
            };
            removed.into_iter().flatten().map(|(.., song)| song).chain(replaced.into_iter().flat_map(|queue| queue.songs_mut()))
        })
    }

    /// Whether an undo can bring back a queue that was started from this list.
    pub fn has_list(&self, uuid: &str) -> bool {
        self.steps.iter().any(|kept| matches!(&kept.step, Step::Replaced { queue, .. } if queue.playing_from.as_deref() == Some(uuid)))
    }

    /// The songs play in a new order. A replaced queue has its own, and what came before it counts again with it.
    fn forget_order(&mut self) {
        while self.steps.pop_back_if(|kept| !matches!(kept.step, Step::Replaced { .. })).is_some() {}
    }
}

impl App {
    /// After a change by hand.
    pub(super) fn queue_changed(&mut self, step: Step) {
        self.queue_steps.push(step, self.queue_edited);
        self.queue_edited = true;
    }

    /// Whether there was something to undo.
    pub(super) fn undo_queue(&mut self) -> bool {
        let Some(Kept { step, was_edited, .. }) = self.queue_steps.steps.pop_back() else { return false };
        self.queue_edited = was_edited;
        match step {
            Step::Added { indices } => {
                let stays = indices.contains(&self.queue_index);
                self.take_out(&indices);
                if stays {
                    self.queue_edited = true;
                    self.queue_steps.clear();
                }
            }
            Step::Removed { songs } => self.bring_back(songs),
            Step::Moved { from, to } => self.move_song(to, from),
            Step::Replaced { queue, was_playing, was_shuffled } => {
                self.cfg.shuffle = was_shuffled;
                self.go_back_to(*queue, was_playing);
            }
        }
        true
    }

    /// Both are places in the order the songs play in, after the current one.
    pub(super) fn queue_move(&mut self, from: usize, to: usize) {
        if from == to || from.min(to) <= self.place() || from.max(to) >= self.queue.len() {
            return;
        }
        if self.in_jam() {
            return self.jam_move(from, to);
        }
        self.move_song(from, to);
        self.queue_changed(Step::Moved { from, to });
    }

    /// Removes songs, but never the current one. The answer is whether some went from a queue of one's own.
    pub(super) fn queue_remove_many(&mut self, indices: &[usize]) -> bool {
        if self.in_jam() {
            let mut indices: Vec<usize> = indices.iter().copied().filter(|index| *index != self.queue_index).collect();
            indices.sort_unstable_by(|a, b| b.cmp(a));
            indices.into_iter().for_each(|index| self.jam_remove(index));
            return false;
        }
        let songs = self.take_out(indices);
        if songs.is_empty() {
            return false;
        }
        self.queue_changed(Step::Removed { songs });
        true
    }

    /// Before `tracks` become the queue. The same songs again are no other queue.
    pub(super) fn keep_replaced(&mut self, tracks: &[Track], shuffle: bool) {
        if self.queue.is_empty() {
            return;
        }
        if self.queue.iter().map(|song| song.id).eq(tracks.iter().map(|song| song.id)) {
            if shuffle != self.cfg.shuffle {
                self.queue_steps.clear();
            } else if shuffle {
                self.queue_steps.forget_order();
            }
            return;
        }
        let is_over = self.finished && self.resume.is_none();
        let queue = SavedQueue {
            queue: std::mem::take(&mut self.queue),
            index: self.queue_index,
            shuffle_order: std::mem::take(&mut self.shuffle_order),
            shuffle_pos: self.shuffle_pos,
            current: self.current.clone(),
            position: if is_over { 0.0 } else { self.position },
            playing_from: self.playing_from.take(),
        };
        self.queue_steps.push(Step::Replaced { queue: Box::new(queue), was_playing: self.playing, was_shuffled: self.cfg.shuffle }, self.queue_edited);
        if self.queue_edited {
            self.toast_with_undo("Queue replaced");
        }
    }

    fn go_back_to(&mut self, queue: SavedQueue, plays: bool) {
        self.end_listening();
        self.forget_pending_music();
        // an answer that is still on its way belongs to the queue that goes
        self.radio_for = None;
        queue.restore(self);
        if plays {
            return self.start_current(By::Hand);
        }
        self.waits_at(self.position);
    }

    /// The current song is put in without a sound: Play begins at `at`.
    pub(super) fn waits_at(&mut self, at: f64) {
        self.audio.send(AudioCmd::Halt);
        self.mixing.left();
        (self.start_seek, self.broken, self.interrupted) = (None, None, None);
        self.now_quality.clear();
        self.now_signal = None;
        self.cfg.last_track.clone_from(&self.current);
        self.keep_source();
        self.wait_for_play(at);
        self.tell_transition();
        if let Some(track) = self.current.clone() {
            self.discord_track(&track, "");
        }
    }

    /// The songs that went, as [`Step::Removed`] has them. The current one stays.
    fn take_out(&mut self, indices: &[usize]) -> Vec<(usize, Option<usize>, Track)> {
        let mut goes = vec![false; self.queue.len()];
        for index in indices.iter().filter(|index| **index != self.queue_index) {
            if let Some(goes) = goes.get_mut(*index) {
                *goes = true;
            }
        }
        if !goes.contains(&true) {
            return Vec::new();
        }
        let is_shuffled = self.shuffled();
        let mut places = vec![None; goes.len()];
        if is_shuffled {
            self.shuffle_order.iter().enumerate().for_each(|(place, index)| places[*index] = Some(place));
        }
        let (mut songs, mut now_at) = (Vec::new(), Vec::with_capacity(goes.len()));
        for (index, song) in std::mem::take(&mut self.queue).into_iter().enumerate() {
            now_at.push(self.queue.len());
            if goes[index] {
                songs.push((index, places[index], song));
            } else {
                self.queue.push(song);
            }
        }
        self.queue_index -= goes.iter().take(self.queue_index).filter(|goes| **goes).count();
        if is_shuffled {
            self.shuffle_pos -= self.shuffle_order.iter().take(self.shuffle_pos).filter(|index| goes[**index]).count();
            self.shuffle_order.retain(|index| !goes[*index]);
            self.shuffle_order.iter_mut().for_each(|index| *index = now_at[*index]);
        } else if self.cfg.shuffle {
            self.rebuild_shuffle(self.queue_index);
        }
        songs
    }

    fn bring_back(&mut self, songs: Vec<(usize, Option<usize>, Track)>) {
        let is_shuffled = self.shuffled() && songs.iter().all(|(_, place, _)| place.is_some());
        let mut places: Vec<(usize, usize)> = songs.iter().filter_map(|(index, place, _)| Some(((*place)?, *index))).collect();
        places.sort_unstable();
        let old = merged((0..self.queue.len()).map(Some).collect(), songs.iter().map(|(index, ..)| (*index, None)));
        let now_at: Vec<usize> = old.iter().enumerate().filter_map(|(now, old)| old.map(|_| now)).collect();
        self.queue_index = now_at.get(self.queue_index).copied().unwrap_or(self.queue_index);
        self.queue = merged(std::mem::take(&mut self.queue), songs.into_iter().map(|(index, _, song)| (index, song)));
        if is_shuffled {
            self.shuffle_order.iter_mut().for_each(|index| *index = now_at[*index]);
            for (place, _) in &places {
                self.shuffle_pos += usize::from(*place <= self.shuffle_pos);
            }
            self.shuffle_order = merged(std::mem::take(&mut self.shuffle_order), places.into_iter());
        } else if self.cfg.shuffle {
            self.rebuild_shuffle(self.queue_index);
        }
    }

    /// Both are places in the order the songs play in. The current song stays the current one.
    fn move_song(&mut self, from: usize, to: usize) {
        if from.max(to) >= self.queue.len() {
            return;
        }
        let place = if self.shuffled() {
            let index = self.shuffle_order.remove(from);
            self.shuffle_order.insert(to, index);
            &mut self.shuffle_pos
        } else {
            let song = self.queue.remove(from);
            self.queue.insert(to, song);
            &mut self.queue_index
        };
        *place = match *place {
            place if place == from => to,
            place if from < place && place <= to => place - 1,
            place if to <= place && place < from => place + 1,
            place => place,
        };
    }
}

/// `back` has the places its items have in the result, lowest first.
fn merged<T>(stay: Vec<T>, back: impl Iterator<Item = (usize, T)>) -> Vec<T> {
    let mut all = Vec::with_capacity(stay.len() + back.size_hint().0);
    let mut stay = stay.into_iter();
    for (place, item) in back {
        all.extend(stay.by_ref().take(place.saturating_sub(all.len())));
        all.push(item);
    }
    all.extend(stay);
    all
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::Receiver;
    use std::time::Duration;

    use eframe::egui::{pos2, vec2, Event, Id, Key, LayerId, Modifiers, MouseWheelUnit, Order, Pos2, Rect, Shape, Stroke};

    use super::*;
    use crate::app::jam::tests::in_jam;
    use crate::app::pieces::started;
    use crate::app::test_app::{song, Drawn, TestApp};
    use crate::app::{Dialog, PlAction};
    use crate::audio::Audio;
    use crate::discord::{Discord, DiscordCmd};
    use crate::jam::room::Op;
    use crate::model::{Playlist, StreamInfo};
    use crate::net::{Cmd, Ev};

    /// In the middle of the song at `index`.
    fn playing(songs: &[u64], index: usize, shuffle: bool) -> TestApp {
        let mut test = TestApp::new(vec2(1440.0, 900.0));
        test.app.cfg.shuffle = shuffle;
        test.app.queue.clear();
        test.app.play_tracks(songs.iter().copied().map(song).collect(), index, Some("Morning".into()));
        hears(&mut test);
        test
    }

    fn hears(test: &mut TestApp) {
        test.app.loading = None;
        test.app.place_at(60.0);
        while test.commands.try_recv().is_ok() {}
    }

    fn songs(ids: std::ops::Range<u64>) -> Vec<Track> {
        ids.map(song).collect()
    }

    fn list(songs: &[Track]) -> Vec<u64> {
        songs.iter().map(|song| song.id).collect()
    }

    /// The ids in the order they play in and in the order of the queue, the index and the current id.
    fn queue_of(app: &App) -> (Vec<u64>, Vec<u64>, usize, Option<u64>) {
        let order = (0..app.queue.len()).map(|place| app.song_at(place).unwrap().1.id).collect();
        assert_eq!(app.song_at(app.place()).unwrap().0, app.queue_index, "the two places are of one song");
        (order, list(&app.queue), app.queue_index, app.current.as_ref().map(|song| song.id))
    }

    fn move_by_hand(app: &mut App, from: usize, to: usize) {
        app.move_song(from, to);
        app.queue_changed(Step::Moved { from, to });
    }

    fn key(key: Key, modifiers: Modifiers) -> Event {
        Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers }
    }

    fn presses_undo(test: &mut TestApp) {
        test.frame(vec![key(Key::Z, Modifiers::COMMAND)]);
        test.frame(vec![Event::Key { key: Key::Z, physical_key: None, pressed: false, repeat: false, modifiers: Modifiers::COMMAND }]);
    }

    fn message(test: &TestApp) -> &str {
        test.app.toast.as_ref().map_or("", |(text, _)| text)
    }

    fn ages(test: &mut TestApp, seconds: f32) -> Drawn {
        let at = &mut test.app.toast.as_mut().expect("a message").1;
        *at = at.checked_sub(Duration::from_secs_f32(seconds)).unwrap();
        test.frame(vec![]);
        test.frame(vec![])
    }

    fn button(drawn: &Drawn) -> Option<Rect> {
        drawn.texts("Undo").first().copied()
    }

    type Change = (&'static str, fn(&mut App));

    #[test]
    fn each_change_is_undone() {
        let changes: [Change; 11] = [
            ("add next", |app| app.queue_insert(song(9), true)),
            ("add last", |app| app.queue_insert(song(9), false)),
            ("add a list", |app| app.queue_all(songs(7..12), None)),
            ("remove the one before", |app| app.queue_remove(1)),
            ("remove the next one", |app| app.queue_remove(3)),
            ("remove the second copy", |app| app.queue_remove(5)),
            ("remove several, in any order", |app| assert!(app.queue_remove_many(&[6, 0, 3]))),
            ("clear", App::clear_queue),
            ("move back", |app| move_by_hand(app, 1, 5)),
            ("move to the front", |app| move_by_hand(app, 6, 0)),
            ("another list", |app| app.play_tracks(songs(7..12), 2, None)),
        ];
        for (what, change) in changes {
            for shuffle in [false, true] {
                let mut test = playing(&[1, 2, 3, 4, 5, 2, 6], 2, shuffle);
                test.app.advance(false);
                test.app.previous();
                let before = queue_of(&test.app);
                change(&mut test.app);
                assert_eq!(test.app.queue_edited, what != "another list", "{what}");
                if what != "clear" || before.0.last() != Some(&3) {
                    assert_ne!(queue_of(&test.app).0, before.0, "{what}, shuffle {shuffle}");
                }
                assert!(test.app.undo_queue(), "{what}, shuffle {shuffle}");
                assert_eq!(queue_of(&test.app), before, "{what}, shuffle {shuffle}");
                assert!(!test.app.queue_edited && !test.app.undo_queue(), "{what}, shuffle {shuffle}");
            }
        }
    }

    #[test]
    fn a_change_that_was_undone_does_not_count() {
        let mut test = playing(&[1, 2, 3], 1, false);
        test.app.queue_insert(song(8), false);
        test.app.queue_remove(0);
        assert!(test.app.undo_queue() && test.app.queue_edited, "one is left");
        assert!(test.app.undo_queue() && !test.app.queue_edited);
        test.app.play_single(song(9));
        assert_ne!(message(&test), "Queue replaced");

        test.app.queue_insert(song(8), true);
        test.app.advance(false);
        assert!(test.app.undo_queue() && test.app.queue_edited, "the song that was added is still there");
    }

    #[test]
    fn a_song_is_moved_and_moved_back() {
        for shuffle in [false, true] {
            let mut test = playing(&[1, 2, 3, 2, 4, 5], 1, shuffle);
            if shuffle {
                (test.app.shuffle_order, test.app.shuffle_pos) = (vec![4, 1, 3, 0, 5, 2], 1);
            }
            let before = queue_of(&test.app);
            // the second copy of the current song
            let from = before.0.iter().rposition(|id| *id == 2).unwrap();
            for to in (2..6).filter(|to| *to != from) {
                test.app.queue_edited = false;
                test.app.queue_move(from, to);
                let mut order = before.0.clone();
                let song = order.remove(from);
                order.insert(to, song);
                let after = queue_of(&test.app);
                assert_eq!((&after.0, after.2, after.3), (&order, 1, Some(2)), "to {to}, shuffle {shuffle}");
                assert!(!shuffle || after.1 == before.1, "the list behind the shuffled order stays");
                assert!(test.app.queue_edited);
                assert!(test.app.undo_queue() && !test.app.undo_queue(), "one step");
                assert_eq!(queue_of(&test.app), before, "to {to}, shuffle {shuffle}");
            }
        }
    }

    #[test]
    fn nothing_moves_to_or_before_the_current_song() {
        for shuffle in [false, true] {
            let mut test = playing(&[1, 2, 3, 4, 5], 2, shuffle);
            if shuffle {
                (test.app.shuffle_order, test.app.shuffle_pos) = (vec![4, 1, 2, 0, 3], 2);
            }
            let before = queue_of(&test.app);
            for (from, to) in [(3, 2), (4, 0), (2, 3), (0, 4), (1, 0), (3, 3), (3, 5), (5, 3), (9, 9)] {
                test.app.queue_move(from, to);
                assert_eq!(queue_of(&test.app), before, "{from} to {to}, shuffle {shuffle}");
                assert!(!test.app.queue_edited && !test.app.undo_queue(), "{from} to {to}, shuffle {shuffle}");
            }
        }
    }

    #[test]
    fn ten_changes_are_undone_in_a_row_and_no_more() {
        let mut test = playing(&[1, 2, 3], 1, false);
        for id in 11..=22 {
            test.app.queue_insert(song(id), false);
        }
        for left in (2..12).rev() {
            assert!(test.app.undo_queue());
            assert_eq!(test.app.queue.len(), 3 + left);
        }
        assert!(!test.app.undo_queue());
        assert_eq!(list(&test.app.queue), [1, 2, 3, 11, 12]);
    }

    #[test]
    fn the_steps_hold_a_limited_number_of_songs() {
        let mut test = playing(&[1, 2], 0, false);
        for first in [10_000, 20_000, 30_000, 40_000] {
            test.app.play_tracks(songs(first..first + 9_000), 0, None);
        }
        // the queue of two songs and the first long one had to go
        assert!(test.app.undo_queue() && test.app.undo_queue() && !test.app.undo_queue());
        assert_eq!(test.app.queue[0].id, 20_000);

        let mut test = playing(&[1], 0, false);
        test.app.queue_all(songs(100_000..120_001), None);
        test.app.clear_queue();
        assert_eq!((test.app.queue.len(), message(&test)), (1, "Queue cleared"));
        assert!(button(&ages(&mut test, 1.0)).is_none() && !test.app.undo_queue(), "more than all steps may hold");
    }

    struct Random(u64);

    impl Random {
        fn below(&mut self, count: usize) -> usize {
            self.0 = self.0.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            (self.0 >> 33) as usize % count
        }
    }

    #[test]
    fn random_changes_are_undone() {
        /// The copies of a song have titles of their own. Those of autoplay are left out.
        fn titles(app: &App) -> [Vec<String>; 2] {
            let title = |song: &Track| Some(song.title.clone()).filter(|title| !title.starts_with("Radio"));
            [(0..app.queue.len()).filter_map(|place| title(app.song_at(place)?.1)).collect(), app.queue.iter().filter_map(title).collect()]
        }
        let mut stayed = 0;
        for seed in 0..300 {
            let mut random = Random(seed);
            let mut number = 0;
            let mut new = |kind: &str, id: usize| {
                number += 1;
                Track { title: format!("{kind} {number}"), ..song(id as u64) }
            };
            let mut test = TestApp::new(vec2(960.0, 600.0));
            let app = &mut test.app;
            app.cfg.shuffle = random.below(2) == 1;
            let count = 1 + random.below(8);
            app.queue.clear();
            app.play_tracks((0..count).map(|_| new("Old", 1 + random.below(4))).collect(), random.below(count), None);
            let mut before = Vec::new();
            for _ in 0..random.below(11) {
                let (newest, now) = (app.queue_steps.newest(), titles(app));
                let count = app.queue.len();
                match random.below(6) {
                    0 => app.queue_insert(new("New", 1 + random.below(4)), true),
                    1 => app.queue_insert(new("New", 1 + random.below(4)), false),
                    2 => app.queue_all((0..1 + random.below(4)).map(|_| new("New", 1 + random.below(4))).collect(), None),
                    3 => app.queue_remove(random.below(count)),
                    4 => drop(app.queue_remove_many(&[random.below(count), random.below(count), random.below(count)])),
                    _ => move_by_hand(app, random.below(count), random.below(count)),
                }
                if app.queue_steps.newest() != newest {
                    before.push(now);
                }
                match random.below(6) {
                    0 | 1 => app.advance(false),
                    2 => app.queue_jump(random.below(app.queue.len())),
                    3 => {
                        app.radio_for = Some(77);
                        let tracks = (0..2).map(|_| new("Radio", 50 + random.below(1000))).collect();
                        test.events.send(Ev::Radio { track_id: 77, tracks }).unwrap();
                        app.handle_net_events();
                    }
                    _ => {}
                }
            }
            let current = app.current.as_ref().unwrap().title.clone();
            while let Some(mut before) = before.pop() {
                assert!(app.undo_queue(), "seed {seed}");
                let mut now = titles(app);
                let stays = !before[1].contains(&current) && !current.starts_with("Radio");
                if stays {
                    now.iter_mut().for_each(|titles| titles.retain(|title| *title != current));
                    before.iter_mut().for_each(|titles| titles.retain(|title| *title != current));
                    stayed += 1;
                }
                assert_eq!(now, before, "seed {seed}");
                assert_eq!((&app.queue[app.queue_index].title, &app.current.as_ref().unwrap().title), (&current, &current), "seed {seed}");
                queue_of(app);
                if stays {
                    break;
                }
            }
            assert!(!app.undo_queue(), "seed {seed}");
        }
        assert!((10..200).contains(&stayed), "{stayed} of 300 runs end with a song that stays");
    }

    /// The engine starts the song it was given, whatever has happened to the queue since the frame before.
    #[test]
    fn a_song_that_begins_in_the_frame_of_a_change_gets_its_place() {
        use crate::config::RepeatMode;
        use crate::transition::TransitionMode;

        fn check(app: &App, what: &str) {
            let mut order = app.shuffle_order.clone();
            order.sort_unstable();
            if app.cfg.shuffle {
                assert_eq!(order, (0..app.queue.len()).collect::<Vec<_>>(), "{what}");
                assert_eq!(app.shuffle_order.get(app.shuffle_pos), Some(&app.queue_index), "{what}");
            }
            assert_eq!(app.queue.get(app.queue_index).map(|song| song.id), app.current.as_ref().map(|song| song.id), "{what}");
        }

        let mut undone = 0;
        for seed in 0..1500 {
            let mut random = Random(seed);
            let count = 2 + random.below(7);
            let songs: Vec<u64> = (0..count).map(|_| 1 + random.below(4) as u64).collect();
            let mut test = playing(&songs, random.below(count), random.below(3) > 0);
            let (_asked, _told, said) = watched(&mut test);
            test.app.cfg.set_transition([TransitionMode::Off, TransitionMode::Crossfade, TransitionMode::Mix][random.below(3)]);
            test.app.cfg.repeat = [RepeatMode::Off, RepeatMode::All][random.below(2)];
            let app = &mut test.app;
            for step in 0..12 {
                (app.loading, app.finished) = (None, false);
                app.place_at(60.0);
                app.refresh_preload();
                let next = app.preload.map(|(_, _, id)| id);
                for _ in 0..1 + random.below(3) {
                    let count = app.queue.len();
                    let another = song(1 + random.below(4) as u64);
                    let what = random.below(6);
                    match what {
                        0 => app.queue_insert(another, true),
                        1 => app.queue_insert(another, false),
                        2 => app.queue_remove(random.below(count)),
                        3 => drop(app.queue_remove_many(&[random.below(count), random.below(count)])),
                        4 => move_by_hand(app, random.below(count), random.below(count)),
                        _ => undone += usize::from(app.undo_queue()),
                    }
                    check(app, &format!("seed {seed}, step {step}, change {what}"));
                }
                let mut before = list(&app.queue);
                if let Some(next) = next {
                    said.send(started(next)).unwrap();
                    app.handle_audio_events();
                    assert_eq!(app.current.as_ref().unwrap().id, next);
                    check(app, &format!("seed {seed}, step {step}, song {next} began"));
                    if !before.contains(&next) {
                        before.push(next);
                    }
                }
                let mut after = list(&app.queue);
                before.sort_unstable();
                after.sort_unstable();
                assert_eq!(after, before, "seed {seed}, step {step}: nothing is lost");
            }
        }
        assert!(undone > 1000, "{undone}");
    }

    #[test]
    fn the_next_song_does_not_play_twice() {
        type Case = (&'static str, fn(&mut App), fn(&mut App), &'static [u64], usize);
        let cases: [Case; 3] = [
            ("undone", |app| app.queue_remove(0), |app| assert!(app.undo_queue()), &[1, 2, 3, 4], 2),
            ("one before it is removed", |_| (), |app| app.queue_remove(0), &[2, 3, 4], 1),
            ("it is removed itself", |_| (), |app| app.queue_remove(2), &[1, 2, 3, 4], 2),
        ];
        for (what, before, change, songs, index) in cases {
            let mut test = playing(&[1, 2, 3, 4], 1, false);
            let (_asked, _told, said) = watched(&mut test);
            before(&mut test.app);
            test.app.refresh_preload();
            change(&mut test.app);
            said.send(started(3)).unwrap();
            test.app.handle_audio_events();
            assert_eq!((list(&test.app.queue).as_slice(), test.app.queue_index), (songs, index), "{what}");
        }
    }

    #[test]
    fn a_stream_that_comes_in_the_frame_of_a_change_is_of_its_song() {
        let preloaded = |change: fn(&mut App)| {
            let mut test = playing(&[1, 2, 3, 4], 1, false);
            let (asked, _told, _said) = watched(&mut test);
            test.app.refresh_preload();
            change(&mut test.app);
            test.app.stream_ready(3, StreamInfo::default(), true);
            asked.try_iter().filter_map(|cmd| if let AudioCmd::Preload { track, .. } = cmd { Some(track.id) } else { None }).collect::<Vec<_>>()
        };
        assert_eq!(preloaded(|app| app.queue_remove(0)), [3]);
        assert!(preloaded(|app| app.queue_remove(2)).is_empty());
    }

    #[test]
    fn a_saved_song_offline_has_its_place_in_the_shuffled_order() {
        let mut test = playing(&[1, 2, 3, 4], 0, true);
        test.app.downloads.save(&song(3), &[0; 64]);
        test.app.offline = true;
        test.app.start_current(By::Hand);
        assert_eq!(queue_of(&test.app).3, Some(3));
    }

    #[test]
    fn the_song_that_plays_stays() {
        for shuffle in [false, true] {
            let mut test = playing(&[1, 2, 3], 1, shuffle);
            test.app.queue_remove(0);
            test.app.queue_insert(song(9), true);
            test.app.advance(false);
            hears(&mut test);
            let before = queue_of(&test.app);
            assert_eq!(before.3, Some(9));
            assert!(test.app.undo_queue());
            assert_eq!(queue_of(&test.app), before);
            assert!(test.commands.try_recv().is_err() && test.app.loading.is_none(), "the music goes on");
            assert!(!test.app.undo_queue(), "the places of what came before are not known any more");

            // the others of a list go
            let mut test = playing(&[1, 2], 1, shuffle);
            test.app.queue_all(songs(7..10), None);
            let index = test.app.queue.iter().position(|song| song.id == 8).unwrap();
            test.app.queue_jump(index);
            assert!(test.app.undo_queue());
            assert_eq!((list(&test.app.queue), queue_of(&test.app).3), (vec![1, 2, 8], Some(8)));
        }
    }

    #[test]
    fn a_moved_song_goes_back_also_after_the_next_one_has_begun() {
        for shuffle in [false, true] {
            let mut test = playing(&[1, 2, 3, 4], 0, shuffle);
            let before = queue_of(&test.app);
            move_by_hand(&mut test.app, 3, 1);
            test.app.advance(false);
            assert_eq!(test.app.current.as_ref().unwrap().id, before.0[3], "shuffle {shuffle}");
            assert!(test.app.undo_queue());
            let after = queue_of(&test.app);
            assert_eq!((after.0, test.app.place(), after.3), (before.0.clone(), 3, Some(before.0[3])), "shuffle {shuffle}");
        }
    }

    /// What the engine and Discord are told, and what the engine says.
    fn watched(test: &mut TestApp) -> (Receiver<AudioCmd>, Receiver<DiscordCmd>, std::sync::mpsc::Sender<crate::audio::AudioEv>) {
        let (audio, asked, said) = Audio::watched();
        let (discord, told) = Discord::watched();
        (test.app.audio, test.app.discord) = (audio, discord);
        (asked, told, said)
    }

    #[test]
    fn the_old_queue_plays_on_where_it_was() {
        for by_key in [true, false] {
            let mut test = playing(&[1, 2, 3, 4], 1, false);
            let (asked, told, said) = watched(&mut test);
            test.app.queue_edited = true;
            test.open_songs(6);
            let row = |test: &mut TestApp| test.frame(vec![]).texts("Song 5")[0].center();
            test.frame(vec![]);
            test.app.place_at(73.0);
            let before = queue_of(&test.app);
            let place = row(&mut test);
            test.click(place);
            assert_eq!((queue_of(&test.app).3, test.app.playing_from.as_deref()), (Some(5), Some("Morning")));
            test.app.playing_from = None;
            test.claims();

            test.app.with_tracks_of(Playlist { uuid: "Evening".into(), ..Default::default() }, PlAction::Play);
            if by_key {
                presses_undo(&mut test);
            } else {
                let place = button(&ages(&mut test, 1.0)).unwrap().center();
                test.click(place);
            }
            assert_eq!(queue_of(&test.app), before);
            assert_eq!((test.app.playing_from.as_deref(), test.app.position, test.app.playing, test.app.queue_edited), (Some("Morning"), 73.0, true, true));
            assert!(test.app.pending.is_empty(), "the list that waited does not take the queue away again");
            assert_eq!(test.claims(), (vec![(2, true)], 0));
            test.events.send(Ev::Stream { track_id: 2, info: StreamInfo::default(), preload: false }).unwrap();
            test.frame(vec![]);
            let loads: Vec<_> = asked.try_iter().filter_map(|cmd| if let AudioCmd::Load { track, start_at, play, .. } = cmd { Some((track.id, start_at, play)) } else { None }).collect();
            assert_eq!(loads, [(2, 73.0, true)]);

            let mut event = started(2);
            if let crate::audio::AudioEv::Started { auto, start, .. } = &mut event {
                (*auto, *start) = (false, 73.0);
            }
            said.send(event).unwrap();
            test.frame(vec![]);
            assert_eq!((test.app.position, test.app.sys_sent), (73.0, Some((Some(2), true))));
            assert!(told.try_iter().any(|cmd| matches!(cmd, DiscordCmd::SetPlaying { playing: true, position } if position == 73.0)));
            assert_eq!((test.app.cfg.last_track.as_ref().unwrap().id, test.app.cfg.last_position), (2, 73.0));
        }
    }

    #[test]
    fn a_song_that_did_not_play_stands_ready() {
        type Case = (&'static str, fn(&mut App), bool, f64);
        let cases: [Case; 6] = [
            ("it plays", |_| (), true, 60.0),
            ("paused", |app| app.playing = false, false, 60.0),
            ("the queue was over", App::stop_at_end, false, 0.0),
            ("it waited for play", |app| app.wait_for_play(30.0), false, 30.0),
            ("it was loading", |app| app.queue_jump_to(1, 45.0), true, 45.0),
            ("paused while it was loading", |app| {
                app.queue_jump_to(1, 45.0);
                app.toggle_play();
            }, false, 45.0),
        ];
        for (what, state, plays, at) in cases {
            let mut test = playing(&[1, 2, 3], 1, false);
            let (asked, told, _said) = watched(&mut test);
            state(&mut test.app);
            test.app.play_tracks(songs(7..9), 0, Some("Evening".into()));
            test.app.now_quality = "of the other song".into();
            test.claims();
            let _ = (asked.try_iter().count(), told.try_iter().count());
            assert!(test.app.undo_queue(), "{what}");
            assert_eq!((test.app.playing, test.app.finished, test.app.position), (plays, !plays, at), "{what}");
            assert_eq!(test.app.loading, plays.then_some(2), "{what}");
            assert_eq!((test.app.cfg.last_track.as_ref().unwrap().id, test.app.cfg.last_source.as_deref(), test.app.cfg.last_position), (2, Some("Morning"), at), "{what}");
            assert!(asked.try_iter().any(|cmd| matches!(cmd, AudioCmd::Halt)), "{what}: the other song is silent");
            if !plays {
                assert_eq!(test.claims().0, [], "{what}");
                assert_eq!(test.app.now_quality, "", "{what}");
                test.app.album_meta_known(22, None);
                let told: Vec<_> = told.try_iter().collect();
                assert!(told.iter().any(|cmd| matches!(cmd, DiscordCmd::SetPlaying { playing: false, .. })), "{what}");
                assert!(told.iter().any(|cmd| matches!(cmd, DiscordCmd::SetTrack { info, .. } if info.title == "Song 2")), "{what}");
                test.app.toggle_play();
                assert_eq!((test.claims().0, test.app.start_seek), (vec![(2, true)], Some(at)), "{what}");
            }
        }
    }

    #[test]
    fn the_shuffle_button_of_a_list_is_one_step() {
        let mut test = playing(&[1, 2, 3, 4], 1, false);
        test.app.queue_insert(song(9), false);
        let before = queue_of(&test.app);
        test.app.shuffle_tracks(songs(11..31), Some("Evening".into()));
        assert!(test.app.cfg.shuffle && test.app.shuffled() && test.app.queue.len() == 20);
        assert!(test.app.undo_queue());
        assert!(!test.app.cfg.shuffle && test.app.shuffle_order.is_empty());
        assert_eq!(queue_of(&test.app), before);
        assert!(test.app.undo_queue(), "what came before it counts again");
        assert_eq!(list(&test.app.queue), [1, 2, 3, 4]);

        // with shuffle on already it stays on, in the order from before
        let mut test = playing(&[1, 2, 3, 4], 1, true);
        let before = queue_of(&test.app);
        test.app.shuffle_tracks(songs(11..31), None);
        assert!(test.app.undo_queue() && test.app.cfg.shuffle);
        assert_eq!(queue_of(&test.app), before);
    }

    #[test]
    fn another_song_of_the_same_list_is_no_step() {
        for shuffle in [false, true] {
            let mut test = playing(&[1, 2, 3, 4], 1, shuffle);
            test.app.play_tracks(songs(1..5), 3, Some("Morning".into()));
            assert!(!test.app.undo_queue(), "shuffle {shuffle}");

            // with shuffle, this gives the songs another order, and only a whole queue does not mind
            test.app.play_tracks(songs(7..10), 0, None);
            move_by_hand(&mut test.app, 1, 2);
            test.app.queue = songs(7..10);
            test.app.play_tracks(songs(7..10), 2, None);
            assert_eq!(test.app.undo_queue() && test.app.undo_queue(), !shuffle, "shuffle {shuffle}");
            assert_eq!(list(&test.app.queue), [1, 2, 3, 4]);
        }
        // the button that shuffles it changes the order
        let mut test = playing(&[1, 2, 3, 4], 1, false);
        test.app.queue_insert(song(5), false);
        test.app.shuffle_tracks(songs(1..6), None);
        assert!(test.app.cfg.shuffle && !test.app.undo_queue());
    }

    #[test]
    fn a_message_offers_it() {
        type Case = (&'static str, fn(&mut App), &'static str);
        let cases: [Case; 5] = [
            ("remove", |app| app.queue_remove(2), "Removed from queue"),
            ("clear", App::clear_queue, "Queue cleared"),
            ("a queue changed by hand is replaced", |app| {
                app.queue_edited = true;
                app.play_single(song(9));
            }, "Queue replaced"),
            ("another one is replaced", |app| app.play_single(song(9)), ""),
            ("the current song stays", |app| app.queue_remove(1), ""),
        ];
        for (what, change, text) in cases {
            for (width, height) in [(1440.0, 900.0), (480.0, 300.0)] {
                let mut test = playing(&[1, 2, 3, 4], 1, false);
                test.window = vec2(width, height);
                test.open_songs(40);
                test.frame(vec![]);
                let before = queue_of(&test.app);
                change(&mut test.app);
                assert_eq!(message(&test), text, "{what}");
                if text.is_empty() {
                    assert!(button(&test.frame(vec![])).is_none(), "{what}");
                    continue;
                }
                let drawn = ages(&mut test, 1.0);
                let (label, button) = (drawn.texts(text)[0], button(&drawn).unwrap());
                assert!(label.right() < button.left() && label.y_range().intersects(button.y_range()), "{what}: {label:?}, {button:?}");
                assert!(Rect::from_min_size(Pos2::ZERO, test.window).contains_rect(button), "{what}: {button:?}");
                test.click(button.center());
                assert_eq!((queue_of(&test.app), message(&test)), (before, ""), "{what}: the rows below hear nothing of it");
                assert!(test.app.queue_steps.newest().is_none(), "{what}");
            }
        }
    }

    /// A page of songs that goes on below the message.
    fn removed() -> (TestApp, Rect, Rect) {
        let mut test = playing(&[1, 2, 3, 4], 1, false);
        test.open_songs(40);
        test.frame(vec![]);
        test.app.queue_remove(2);
        let drawn = ages(&mut test, 1.0);
        let (label, button) = (drawn.texts("Removed from queue")[0], button(&drawn).unwrap());
        (test, label, button)
    }

    fn current(test: &TestApp) -> u64 {
        test.app.current.as_ref().unwrap().id
    }

    #[test]
    fn a_message_with_a_button_keeps_all_clicks() {
        let (_, label, button) = removed();
        let shown = Rect::from_min_max(pos2(label.left() - 39.0, button.top() - 9.0), button.max + vec2(17.0, 9.0));
        let beside = pos2(button.left() - 14.0, button.center().y);
        for place in [label.center(), beside, shown.min, shown.max, shown.right_top()] {
            let (mut test, ..) = removed();
            test.click(place);
            assert_eq!((current(&test), test.app.queue.len(), message(&test)), (2, 3, "Removed from queue"), "{place:?}");
            let hits = test.ctx.viewport(|view| (view.hits.click.as_ref().map(|hit| hit.layer_id), view.hits.drag.as_ref().map(|hit| hit.layer_id)));
            let layer = Some(LayerId::new(Order::Tooltip, Id::new("undo in a message")));
            assert_eq!(hits, (layer, layer), "{place:?}");
        }
        for corner in [button.expand2(vec2(11.0, 4.0)).min, button.expand2(vec2(11.0, 4.0)).max] {
            let (mut test, ..) = removed();
            test.click(corner);
            assert_eq!((current(&test), test.app.queue.len()), (2, 4), "{corner:?}");
        }
        // the list below still scrolls
        let (mut test, ..) = removed();
        let first = |test: &mut TestApp| test.frame(vec![]).texts("Song 1")[0].top();
        let before = first(&mut test);
        test.frame(vec![Event::PointerMoved(label.center())]);
        test.frame(vec![Event::MouseWheel { unit: MouseWheelUnit::Point, delta: vec2(0.0, -40.0), modifiers: Modifiers::NONE }]);
        (0..20).for_each(|_| drop(test.frame(vec![])));
        assert!(first(&mut test) < before);
    }

    #[test]
    fn a_message_without_a_button_lets_clicks_through() {
        for text in ["Playing next".to_owned(), "Saved ".repeat(20)] {
            let (mut test, label, button) = removed();
            test.app.toast(text);
            ages(&mut test, 1.0);
            test.click(label.center().lerp(button.center(), 0.5));
            assert_ne!(current(&test), 2, "a row lies there");
        }
    }

    #[test]
    fn the_keyboard_reaches_the_button() {
        for enter in [Key::Enter, Key::Space] {
            let (mut test, ..) = removed();
            let id = Id::new(("undo", test.app.toast_undoes.unwrap()));
            let ring = |drawn: &Drawn| {
                let label = button(drawn).unwrap();
                let is_ring = |shape: &Shape| matches!(shape, Shape::Rect(rect) if rect.rect.contains_rect(label) && rect.stroke == Stroke::new(2.0_f32, crate::theme::look().accent));
                drawn.shapes.iter().any(|clipped| is_ring(&clipped.shape))
            };
            assert!(!ring(&test.frame(vec![])));
            let has_focus = (0..300).any(|_| {
                test.frame(vec![key(Key::Tab, Modifiers::NONE)]);
                test.ctx.memory(|memory| memory.has_focus(id))
            });
            assert!(has_focus && ring(&test.frame(vec![])));
            test.frame(vec![key(enter, Modifiers::NONE)]);
            test.frame(vec![]);
            assert_eq!((test.app.queue.len(), message(&test), test.app.playing), (4, "", true), "{enter:?}");
            (0..2).for_each(|_| drop(test.frame(vec![])));
            assert_eq!(test.ctx.memory(|memory| memory.focused()), None, "the keys of the app work again");
        }
    }

    #[test]
    fn the_button_is_gone_with_its_message() {
        let (mut test, _, place) = removed();
        test.app.toast("Playing next".into());
        assert!(button(&ages(&mut test, 1.0)).is_none());
        test.click(place.center());
        assert_eq!(test.app.queue.len(), 40, "the row below plays, and nothing is undone");

        // it is there for eight seconds, and the other ones as long as before
        let (mut test, ..) = removed();
        assert!(button(&ages(&mut test, 6.3)).is_some());
        assert!(!ages(&mut test, 0.8).contains("Removed from queue") && test.app.undo_queue());
        test.app.toast("Playing next".into());
        assert!(!ages(&mut test, 3.7).contains("Playing next"));

        // it belongs to one change: neither that one undone nor a later one leaves it there
        let (mut test, ..) = removed();
        presses_undo(&mut test);
        assert_eq!((message(&test), test.app.queue.len()), ("", 4));
        let (mut test, ..) = removed();
        test.app.queue_edited = false;
        test.app.play_tracks(songs(7..9), 0, None);
        test.frame(vec![]);
        assert_eq!(message(&test), "");
    }

    #[test]
    fn a_song_without_data_leaves_the_button_its_time() {
        let (mut test, ..) = removed();
        (test.app.loading, test.app.playing) = (Some(2), true);
        test.frame(vec![]);
        test.app.silence.rewind(Duration::from_secs(5));
        assert!(button(&ages(&mut test, 4.0)).is_some());
        ages(&mut test, 4.0);
        assert_eq!(message(&test), crate::app::WAITING);
    }

    #[test]
    fn ctrl_z_belongs_to_a_text_field() {
        type Case = (&'static str, fn(&mut TestApp), bool);
        let cases: [Case; 5] = [
            ("the page", |_| (), true),
            ("the search", |test| drop(test.frame(vec![key(Key::F, Modifiers::COMMAND)])), false),
            ("the settings", |test| test.app.open_settings(), false),
            ("a dialog", |test| test.app.dialog = Some(Dialog::Create { text: "Name".into() }), false),
            ("the look of WinAMP", |test| test.app.cfg.winamp.enabled = true, false),
        ];
        for (what, open, is_undone) in cases {
            let mut test = playing(&[1, 2, 3], 1, false);
            test.app.queue_insert(song(9), false);
            open(&mut test);
            (0..3).for_each(|_| drop(test.frame(vec![])));
            presses_undo(&mut test);
            assert_eq!(test.app.queue.len(), if is_undone { 3 } else { 4 }, "{what}");
        }
        let mut test = playing(&[1, 2, 3], 1, false);
        test.app.queue_insert(song(9), false);
        test.frame(vec![key(Key::Z, Modifiers::COMMAND | Modifiers::SHIFT)]);
        assert_eq!(test.app.queue.len(), 4, "redo");
    }

    #[test]
    fn ctrl_z_works_while_a_button_has_the_focus() {
        let mut test = playing(&[1, 2, 3], 1, false);
        test.app.queue_insert(song(9), false);
        for _ in 0..3 {
            test.frame(vec![key(Key::Tab, Modifiers::NONE)]);
        }
        assert!(test.ctx.wants_keyboard_input());
        presses_undo(&mut test);
        assert_eq!(test.app.queue.len(), 3);
    }

    #[test]
    fn holding_ctrl_z_takes_back_one_change() {
        let mut test = playing(&[1, 2, 3], 1, false);
        (7..10).for_each(|id| test.app.queue_insert(song(id), false));
        for _ in 0..5 {
            test.frame(vec![key(Key::Z, Modifiers::COMMAND)]);
        }
        assert_eq!(test.app.queue.len(), 5);
        test.frame(vec![Event::Key { key: Key::Z, physical_key: None, pressed: false, repeat: false, modifiers: Modifiers::COMMAND }]);
        presses_undo(&mut test);
        assert_eq!(test.app.queue.len(), 4, "a second press takes back another one");
    }

    #[test]
    fn what_it_does_not_know_ends_it() {
        let cases: [Change; 8] = [
            ("shuffle", App::toggle_shuffle),
            ("sorting", |app| {
                let ctx = app.egui_ctx.clone().unwrap();
                app.enter_winamp(&ctx);
                let mut view = app.winamp.take().unwrap();
                app.sort_queue(&mut view);
            }),
            ("a song that has begun is moved", |app| app.go_on_with(&song(4))),
            ("a song that has begun is put back", |app| app.go_on_with(&song(8))),
            ("a song has begun without a queue", |app| {
                app.queue.clear();
                app.go_on_with(&song(8));
            }),
            ("a jam begins", App::join_silent_jam),
            ("a jam ends", |app| {
                app.join_silent_jam();
                app.queue_changed(Step::Added { indices: vec![0] });
                app.jam_leave(None);
            }),
            ("signing out", App::logout),
        ];
        for (what, change) in cases {
            for shuffle in [false, true] {
                let mut test = playing(&[1, 2, 3, 4, 5, 6], 1, shuffle);
                test.app.queue_remove(0);
                if what.contains("moved") {
                    (test.app.cfg.repeat, test.app.preload) = (crate::config::RepeatMode::Off, None);
                    let next = test.app.nav().next().and_then(|(index, _)| test.app.queue.get(index)).map(|song| song.id);
                    if next == Some(4) {
                        test.app.shuffle_order.swap(1, 2);
                    }
                }
                assert!(test.app.queue_steps.newest().is_some());
                change(&mut test.app);
                assert!(!test.app.undo_queue(), "{what}, shuffle {shuffle}");
            }
        }
        // but the next song does not
        let mut test = playing(&[1, 2, 3, 4], 1, false);
        test.app.queue_remove(0);
        test.app.go_on_with(&song(3));
        assert!(test.app.undo_queue());
        assert_eq!((list(&test.app.queue), test.app.queue_index), (vec![1, 2, 3, 4], 2));
    }

    #[test]
    fn a_sorted_queue_is_changed_by_hand() {
        let mut test = playing(&[3, 1, 2], 0, false);
        let ctx = test.ctx.clone();
        test.app.enter_winamp(&ctx);
        let mut view = test.app.winamp.take().unwrap();
        test.app.sort_queue(&mut view);
        let sorted = queue_of(&test.app);
        assert_eq!((&sorted.1, sorted.3), (&vec![1, 2, 3], Some(3)));
        test.app.play_single(song(9));
        assert_eq!(message(&test), "Queue replaced");
        assert!(test.app.undo_queue() && test.app.queue_edited);
        assert_eq!(queue_of(&test.app), sorted);
    }

    #[test]
    fn autoplay_songs_stay() {
        for shuffle in [false, true] {
            let mut test = playing(&[1, 2, 3], 1, shuffle);
            test.app.clear_queue();
            let cleared = test.app.queue.len();
            test.frame(vec![]);
            assert_eq!(test.app.radio_for, Some(2));
            test.events.send(Ev::Radio { track_id: 2, tracks: songs(31..34) }).unwrap();
            test.frame(vec![]);
            assert_eq!(test.app.queue.len(), cleared + 3);
            assert!(test.app.undo_queue());
            assert_eq!(list(&test.app.queue), [1, 2, 3, 31, 32, 33], "shuffle {shuffle}");
            assert!(!test.app.undo_queue(), "that was no change by hand");
        }
    }

    #[test]
    fn a_radio_that_answers_late_goes_into_no_other_queue() {
        let late = |test: &mut TestApp, track_id| {
            test.events.send(Ev::Radio { track_id, tracks: songs(31..34) }).unwrap();
            test.app.handle_net_events();
            list(&test.app.queue)
        };
        let mut test = playing(&[1, 2, 3], 1, false);
        test.app.play_single(song(9));
        assert!(test.app.undo_queue());
        assert_eq!(late(&mut test, 9), [1, 2, 3], "of the song that has gone");

        let mut test = playing(&[1, 2], 1, false);
        test.app.keep_queue_going();
        assert_eq!(test.app.radio_for, Some(2));
        test.app.play_tracks(vec![song(9)], 0, None);
        assert_eq!(late(&mut test, 2), [9], "of the queue that was replaced, by a list of one song");
        test.app.undo_queue();
        hears(&mut test);
        test.app.keep_queue_going();
        assert!(matches!(test.commands.try_recv(), Ok(Cmd::Radio { track_id: 2 })), "it is asked for again");
        assert_eq!(late(&mut test, 2), [1, 2, 31, 32, 33]);

        let mut test = playing(&[1, 2], 1, false);
        test.app.play_single(song(9));
        assert_eq!(late(&mut test, 9), [9, 31, 32, 33], "and the one of a song on its own still comes");
    }

    #[test]
    fn a_jam_has_no_undo() {
        let (mut test, mut ops) = in_jam(4);
        test.app.queue = songs(1..5);
        ops();
        test.app.queue_remove(2);
        assert_eq!((ops().len(), message(&test)), (1, ""));
        test.app.clear_queue();
        let removed: Vec<_> = ops().into_iter().map(|op| if let Op::Remove { entry } = op { entry.1 } else { panic!("{op:?}") }).collect();
        assert_eq!((removed, message(&test)), (vec![4, 3], ""));
        test.app.play_tracks(songs(7..9), 0, None);
        test.app.queue_insert(song(9), true);
        assert!(!test.app.undo_queue());
    }

    #[test]
    fn rows_of_the_look_of_winamp_go_in_one_step() {
        let mut test = playing(&[1, 2, 3, 4], 1, false);
        let ctx = test.ctx.clone();
        test.app.enter_winamp(&ctx);
        let mut view = test.app.winamp.take().unwrap();
        test.app.remove_rows(&mut view, |_, _| true);
        assert_eq!((list(&test.app.queue), message(&test)), (vec![2], ""), "its title shows no button");
        assert!(test.app.undo_queue() && !test.app.undo_queue());
        assert_eq!(list(&test.app.queue), [1, 2, 3, 4]);
    }
}
