//! The queue in a file of its own beside the settings, so that it is there again at the next start.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use super::App;
use crate::fsx;
use crate::model::Track;

const VERSION: u32 = 1;
const MAX_FILE: u64 = 64 * 1024 * 1024;
const LOOK_EVERY: Duration = Duration::from_secs(1);

fn file() -> Option<PathBuf> {
    crate::config::own_dir().map(|dir| dir.join("queue.json"))
}

#[derive(Serialize, Deserialize)]
pub(super) struct KeptQueue {
    version: u32,
    user_id: Option<u64>,
    songs: Vec<Track>,
    /// Indices into `songs`, empty without shuffle.
    order: Vec<usize>,
    is_edited: bool,
}

impl KeptQueue {
    pub fn read() -> Option<Self> {
        let bytes = fsx::read_limited(&file()?, MAX_FILE).ok()?;
        let kept: Self = serde_json::from_slice(&bytes).ok()?;
        (kept.version == VERSION).then_some(kept)
    }

    /// `index` if `song` is there, or else the nearest place with it.
    pub fn place(&self, index: usize, song: u64) -> Option<usize> {
        let places = self.songs.iter().enumerate().filter(|(_, other)| other.id == song);
        places.map(|(place, _)| place).min_by_key(|place| place.abs_diff(index))
    }

    fn has_whole_order(&self) -> bool {
        let mut is_there = vec![false; self.songs.len()];
        self.order.len() == self.songs.len() && self.order.iter().all(|index| is_there.get_mut(*index).is_some_and(|there| !std::mem::replace(there, true)))
    }
}

/// What the app has now of what the file keeps.
pub(super) struct State<'a> {
    user_id: Option<u64>,
    songs: &'a [Track],
    order: &'a [usize],
    is_edited: bool,
}

impl State<'_> {
    fn hash(&self) -> u64 {
        let mut hasher = DefaultHasher::new();
        (self.user_id, self.order, self.is_edited).hash(&mut hasher);
        self.songs.iter().for_each(|song| song.id.hash(&mut hasher));
        hasher.finish()
    }

    fn keep(&self) -> KeptQueue {
        KeptQueue { version: VERSION, user_id: self.user_id, songs: self.songs.to_vec(), order: self.order.to_vec(), is_edited: self.is_edited }
    }
}

#[derive(Default)]
pub(super) struct Keeper {
    looked: Option<Instant>,
    /// The hash of the queue that was handed over last.
    known: Option<u64>,
    /// The number of the write that was handed over last.
    number: u64,
    /// The number up to which nothing is to be written any more. Locked during a write.
    done: Arc<Mutex<u64>>,
}

struct Write {
    number: u64,
    done: Arc<Mutex<u64>>,
    path: PathBuf,
    queue: KeptQueue,
}

fn lock(done: &Mutex<u64>) -> MutexGuard<'_, u64> {
    done.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Write {
    fn run(self) {
        let mut done = lock(&self.done);
        if self.number <= *done {
            return;
        }
        let written = serde_json::to_vec(&self.queue).map_err(std::io::Error::from).and_then(|bytes| fsx::write_private(&self.path, &bytes));
        match written {
            Ok(()) => *done = self.number,
            Err(e) => log::warn!("the queue is not kept: {e}"),
        }
    }
}

impl Keeper {
    fn look(&mut self, state: &State<'_>, now: Instant) {
        if self.looked.is_some_and(|looked| now.saturating_duration_since(looked) < LOOK_EVERY) {
            return;
        }
        self.looked = Some(now);
        let Some(write) = self.next(state) else { return };
        if let Err(e) = std::thread::Builder::new().name("oxytide-queue".into()).spawn(move || write.run()) {
            log::warn!("the queue is not kept: {e}");
        }
    }

    /// Ends with the newest queue in the file.
    fn finish(&mut self, state: &State<'_>) {
        if *lock(&self.done) < self.number {
            self.known = None;
        }
        if let Some(write) = self.next(state) {
            write.run();
        }
    }

    /// Deletes the file. Nothing that was handed over until now is written any more.
    fn forget(&mut self) {
        self.known = None;
        let mut done = lock(&self.done);
        *done = self.number;
        match file().map(std::fs::remove_file) {
            Some(Err(e)) if e.kind() != std::io::ErrorKind::NotFound => log::warn!("the kept queue is not deleted: {e}"),
            _ => {}
        }
    }

    fn next(&mut self, state: &State<'_>) -> Option<Write> {
        let path = file()?;
        let hash = Some(state.hash());
        if self.known == hash {
            return None;
        }
        self.known = hash;
        self.number += 1;
        Some(Write { number: self.number, done: self.done.clone(), path, queue: state.keep() })
    }
}

impl App {
    pub(super) fn look_at_queue(&mut self, now: Instant) {
        if self.in_jam() {
            return;
        }
        if let Some((keeper, state)) = self.kept_state() {
            keeper.look(&state, now);
        }
    }

    /// Before a jam takes over the queue: looks however short ago the last time was.
    pub(super) fn look_before_jam(&mut self) {
        self.keeper.looked = None;
        self.look_at_queue(Instant::now());
    }

    pub(super) fn finish_queue(&mut self) {
        if let Some((keeper, state)) = self.kept_state() {
            keeper.finish(&state);
        }
    }

    pub(super) fn forget_queue(&mut self) {
        self.keeper.forget();
        (self.cfg.last_index, self.cfg.last_shuffle_pos) = (0, 0);
        self.queue_edited = false;
    }

    /// Notes the place in the settings. In a jam, all of it is about the own queue from before. `None` if there is
    /// nothing to keep.
    fn kept_state(&mut self) -> Option<(&mut Keeper, State<'_>)> {
        let saved = self.jam.as_ref().map(|jam| &jam.saved);
        if self.user.is_none() || saved.map_or(&self.queue, |saved| &saved.queue).is_empty() {
            return None;
        }
        let place = saved.map_or((self.queue_index, self.shuffle_pos), |saved| (saved.index, saved.shuffle_pos));
        if place != (self.cfg.last_index, self.cfg.last_shuffle_pos) {
            (self.cfg.last_index, self.cfg.last_shuffle_pos) = place;
            self.touch();
        }
        let (songs, order) = self.jam.as_ref().map_or((&self.queue, &self.shuffle_order), |jam| (&jam.saved.queue, &jam.saved.shuffle_order));
        let state = State { user_id: self.cfg.user_id, songs, order, is_edited: self.queue_edited };
        Some((&mut self.keeper, state))
    }

    /// Whether the kept queue is this account's and has `song` in it. If so, it is the queue now.
    pub(super) fn restore_queue(&mut self, song: u64) -> bool {
        let Some(kept) = KeptQueue::read().filter(|kept| kept.user_id == self.cfg.user_id) else { return false };
        let Some(index) = kept.place(self.cfg.last_index, song) else { return false };
        let has_order = kept.has_whole_order();
        (self.queue, self.queue_index) = (kept.songs, index);
        if self.cfg.shuffle && has_order {
            let is_here = |place: &usize| kept.order.get(*place) == Some(&index);
            let place = Some(self.cfg.last_shuffle_pos).filter(is_here).or_else(|| (0..kept.order.len()).find(is_here));
            self.shuffle_pos = place.unwrap_or(0);
            self.shuffle_order = kept.order;
        } else if self.cfg.shuffle {
            self.rebuild_shuffle(index);
        }
        self.playing_from.clone_from(&self.cfg.last_source);
        self.queue_edited = kept.is_edited;
        true
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;

    use eframe::egui::vec2;
    use serde_json::{json, Value};

    use super::*;
    use crate::app::test_app::{song, TestApp};
    use crate::config::{self, Settings};
    use crate::net::Cmd;

    fn app() -> TestApp {
        let mut test = TestApp::new(vec2(960.0, 600.0));
        (test.app.cfg.user_id, test.app.cfg.tray) = (Some(7), false);
        test
    }

    /// In the middle of the song at `index`, which is not loading any more.
    fn playing(songs: &[u64], index: usize) -> TestApp {
        let mut test = app();
        test.app.play_tracks(songs.iter().copied().map(song).collect(), index, Some("Morning".into()));
        hears(&mut test);
        test
    }

    fn hears(test: &mut TestApp) {
        (test.app.loading, test.app.position) = (None, 60.0);
    }

    fn start(dir: &Path) -> TestApp {
        let mut test = app();
        test.app.cfg = serde_json::from_slice::<Settings>(&fs::read(dir.join("settings.json")).unwrap()).unwrap();
        (test.app.playing, test.app.position) = (false, 0.0);
        test.app = test.app.begin(None);
        test
    }

    fn ids(test: &TestApp) -> Vec<u64> {
        test.app.queue.iter().map(|song| song.id).collect()
    }

    fn change(path: &Path, change: impl FnOnce(&mut Value)) {
        let mut value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
        change(&mut value);
        fs::write(path, value.to_string()).unwrap();
    }

    fn ids_in(file: &Path) -> Vec<u64> {
        let kept: KeptQueue = serde_json::from_slice(&fs::read(file).unwrap()).unwrap();
        kept.songs.iter().map(|song| song.id).collect()
    }

    /// Looks as if `seconds` had passed, and waits for the thread that writes.
    #[track_caller]
    fn look(test: &mut TestApp, seconds: u64) {
        look_at(test, Instant::now() + Duration::from_secs(seconds));
    }

    #[track_caller]
    fn look_at(test: &mut TestApp, now: Instant) {
        test.app.look_at_queue(now);
        wait(test);
    }

    #[track_caller]
    fn wait(test: &TestApp) {
        let begin = Instant::now();
        while *lock(&test.app.keeper.done) < test.app.keeper.number {
            assert!(begin.elapsed() < Duration::from_secs(60), "the queue is still not written");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    /// A write whose thread has not come to it yet.
    fn held_back(test: &mut TestApp) -> Write {
        let (keeper, state) = test.app.kept_state().unwrap();
        keeper.next(&state).expect("a change to write")
    }

    #[test]
    fn the_queue_comes_back_as_it_was() {
        let dir = config::test_dir();
        let mut test = playing(&[1, 2, 2], 2);
        test.app.queue_insert(song(3), false);
        test.app.finish();
        let mut test = start(&dir.0);
        assert_eq!((ids(&test), test.app.queue_index, test.app.queue_edited), (vec![1, 2, 2, 3], 2, true));
        assert_eq!((test.app.playing_from.as_deref(), test.app.playing, test.app.position), (Some("Morning"), false, 60.0));
        test.app.toggle_play();
        assert_eq!((test.claims().0, test.app.start_seek), (vec![(2, true)], Some(60.0)));
        assert_eq!(test.app.nav().next(), Some((3, None)));
    }

    #[test]
    fn the_shuffled_order_comes_back() {
        let dir = config::test_dir();
        let mut test = app();
        test.app.cfg.shuffle = true;
        test.app.play_tracks((1..=30).map(song).collect(), 4, None);
        for _ in 0..3 {
            test.app.advance(false);
        }
        hears(&mut test);
        test.app.finish();
        let again = start(&dir.0);
        assert_eq!((&again.app.shuffle_order, again.app.shuffle_pos), (&test.app.shuffle_order, 3));
        assert_eq!((again.app.queue_index, ids(&again)), (test.app.queue_index, ids(&test)));
        assert!(!again.app.queue_edited);
    }

    #[test]
    fn a_file_that_does_not_fit_is_left_alone() {
        type Harm = fn(&Path);
        let harms: [(&str, Harm); 5] = [
            ("no file", |file| fs::remove_file(file).unwrap()),
            ("half a file", |file| {
                let bytes = fs::read(file).unwrap();
                fs::write(file, &bytes[..bytes.len() / 2]).unwrap();
            }),
            ("another account", |file| change(file, |kept| kept["user_id"] = json!(8))),
            ("without the last song", |file| {
                change(file, |kept| kept["songs"].as_array_mut().unwrap().retain(|song| song["id"] != 2));
            }),
            ("another version", |file| change(file, |kept| kept["version"] = json!(2))),
        ];
        let _cache = crate::cache::test_dir();
        crate::cache::write("tracks-Morning", &[4, 3, 2, 1].map(song));
        for (what, harm) in harms {
            let dir = config::test_dir();
            playing(&[1, 2, 5, 6], 1).app.finish();
            let file = dir.0.join("queue.json");
            assert_eq!(ids(&start(&dir.0)), [1, 2, 5, 6], "{what}: before");
            harm(&file);
            let test = start(&dir.0);
            assert_eq!((ids(&test), test.app.queue_index), (vec![4, 3, 2, 1], 2), "{what}");
        }
    }

    #[test]
    fn a_place_that_moved_is_found_again() {
        for (at, found) in [(5, 4), (4, 4), (2, 1), (0, 1), (usize::MAX, 4)] {
            let dir = config::test_dir();
            playing(&[7, 2, 8, 9, 2, 6], 1).app.finish();
            change(&dir.0.join("settings.json"), |settings| settings["last_index"] = json!(at));
            assert_eq!(start(&dir.0).app.queue_index, found, "{at}");
        }
    }

    #[test]
    fn an_order_that_is_none_is_shuffled_anew() {
        for (songs, order) in [(vec![1, 2, 3], json!([0, 0, 1])), (vec![1, 2], json!([0, 9])), (vec![1, 2, 3], json!([]))] {
            let dir = config::test_dir();
            let mut test = app();
            test.app.cfg.shuffle = true;
            test.app.play_tracks(songs.iter().copied().map(song).collect(), 1, None);
            test.app.finish();
            change(&dir.0.join("queue.json"), |kept| kept["order"] = order.clone());
            let test = start(&dir.0);
            let mut sorted = test.app.shuffle_order.clone();
            sorted.sort_unstable();
            assert!(sorted.into_iter().eq(0..songs.len()), "{order}: {:?}", test.app.shuffle_order);
            assert_eq!((test.app.queue_index, test.app.shuffle_pos, test.app.shuffle_order[0]), (1, 0, 1), "{order}");
        }
    }

    #[test]
    fn an_order_is_nothing_without_shuffle() {
        let dir = config::test_dir();
        let mut test = app();
        test.app.cfg.shuffle = true;
        test.app.play_tracks((1..=5).map(song).collect(), 1, None);
        test.app.finish();
        change(&dir.0.join("settings.json"), |settings| settings["shuffle"] = json!(false));
        let test = start(&dir.0);
        assert_eq!((ids(&test).len(), test.app.shuffle_order.len(), test.app.nav().next()), (5, 0, Some((2, None))));
    }

    #[test]
    fn a_change_of_song_does_not_write_the_list() {
        let dir = config::test_dir();
        let file = dir.0.join("queue.json");
        let mut test = playing(&[1, 2, 3], 0);
        look(&mut test, 0);
        assert_eq!(ids_in(&file), [1, 2, 3]);
        fs::write(&file, "as it was").unwrap();
        test.app.advance(false);
        look(&mut test, 5);
        assert_eq!((test.app.cfg.last_index, test.app.dirty), (1, true));
        test.app.finish();
        assert_eq!(fs::read(&file).unwrap(), b"as it was");
        let settings: Value = serde_json::from_slice(&fs::read(dir.0.join("settings.json")).unwrap()).unwrap();
        assert_eq!((&settings["last_index"], &settings["last_track"]["id"]), (&json!(1), &json!(2)));
    }

    #[test]
    fn a_change_is_written_after_a_second() {
        let dir = config::test_dir();
        let file = dir.0.join("queue.json");
        let mut test = playing(&[1, 2, 3], 0);
        let begin = Instant::now();
        look_at(&mut test, begin);
        test.app.queue_remove(2);
        look_at(&mut test, begin + LOOK_EVERY / 2);
        assert_eq!(ids_in(&file), [1, 2, 3]);
        look_at(&mut test, begin + LOOK_EVERY);
        assert_eq!(ids_in(&file), [1, 2]);
    }

    #[test]
    fn signing_out_deletes_it_for_good() {
        let dir = config::test_dir();
        let file = dir.0.join("queue.json");
        let mut test = playing(&[1, 2, 3], 1);
        look(&mut test, 0);
        assert!(file.exists());
        test.app.queue_remove(2);
        let held = held_back(&mut test);
        test.app.logout();
        assert!(!file.exists());
        held.run();
        assert!(!file.exists(), "a write from before");
        look(&mut test, 5);
        test.app.finish();
        assert!(!file.exists());
        assert_eq!((test.app.cfg.last_index, test.app.cfg.last_shuffle_pos, test.app.queue_edited), (0, 0, false));
    }

    #[test]
    fn the_end_of_the_app_leaves_the_newest_queue() {
        let dir = config::test_dir();
        let file = dir.0.join("queue.json");
        for has_changed in [false, true] {
            let mut test = playing(&[1, 2, 3], 1);
            let held = held_back(&mut test);
            if has_changed {
                test.app.queue_remove(2);
            }
            test.app.finish();
            let expected: &[u64] = if has_changed { &[1, 2] } else { &[1, 2, 3] };
            assert_eq!(ids_in(&file), expected);
            held.run();
            assert_eq!(ids_in(&file), expected, "an older write that comes late");
        }
    }

    #[test]
    fn a_jam_writes_nothing() {
        let dir = config::test_dir();
        let file = dir.0.join("queue.json");
        let mut test = playing(&[1, 2, 3], 1);
        look(&mut test, 0);
        test.app.join_silent_jam();
        (test.app.queue, test.app.queue_index) = ([8, 9, 7].map(song).into(), 2);
        look(&mut test, 5);
        test.app.finish();
        assert_eq!((ids_in(&file), test.app.cfg.last_index), (vec![1, 2, 3], 1));
        test.app.jam_leave(None);
        test.app.finish();
        assert_eq!((ids_in(&file), test.app.cfg.last_index), (vec![1, 2, 3], 1));
    }

    #[test]
    fn a_change_right_before_a_jam_is_written() {
        type Edit = fn(&mut App);
        let edits: [(&str, Edit, &[u64], usize); 2] = [
            ("a song more", |app| app.queue_insert(song(9), false), &[1, 2, 3, 9], 1),
            ("other songs", |app| app.play_tracks([5, 6, 7].map(song).into(), 2, None), &[5, 6, 7], 2),
        ];
        for (what, edit, expected, index) in edits {
            let dir = config::test_dir();
            let mut test = playing(&[1, 2, 3], 1);
            // no other look is due before the jam
            look_at(&mut test, Instant::now() + Duration::from_secs(60));
            edit(&mut test.app);
            test.app.join_silent_jam();
            wait(&test);
            assert_eq!((ids_in(&dir.0.join("queue.json")), test.app.cfg.last_index), (expected.to_vec(), index), "{what}");
            (test.app.queue, test.app.queue_index) = ([8, 9].map(song).into(), 0);
            test.app.finish();
            let test = start(&dir.0);
            assert_eq!((ids(&test), test.app.queue_index), (expected.to_vec(), index), "{what}");
        }
    }

    #[test]
    fn the_end_of_the_app_in_a_jam_leaves_the_queue_from_before() {
        let dir = config::test_dir();
        let file = dir.0.join("queue.json");
        let mut test = playing(&[1, 2, 3], 1);
        let held = held_back(&mut test);
        test.app.join_silent_jam();
        (test.app.queue, test.app.queue_index) = ([8, 9].map(song).into(), 0);
        test.app.finish();
        assert_eq!((ids_in(&file), test.app.cfg.last_index), (vec![1, 2, 3], 1));
        fs::write(&file, "as it was").unwrap();
        held.run();
        test.app.finish();
        assert_eq!(fs::read(&file).unwrap(), b"as it was", "it is written once");
    }

    #[test]
    fn a_song_alone_gets_its_radio_at_the_start() {
        for (songs, expected) in [(&[2][..], vec![2]), (&[2, 3], vec![])] {
            let dir = config::test_dir();
            let mut test = app();
            test.app.play_tracks(songs.iter().copied().map(song).collect(), 0, None);
            test.app.finish();
            let mut test = start(&dir.0);
            assert_eq!(ids(&test), songs);
            let asked = std::iter::from_fn(|| test.commands.try_recv().ok());
            let radios: Vec<u64> = asked.filter_map(|cmd| if let Cmd::Radio { track_id } = cmd { Some(track_id) } else { None }).collect();
            assert_eq!(radios, expected);
        }
    }

    #[test]
    fn a_change_by_hand_is_known_until_other_songs_start() {
        type Edit = fn(&mut App);
        let edits: [(&str, Edit, bool); 5] = [
            ("play next", |app| app.queue_insert(song(9), true), true),
            ("a playlist at the end", |app| app.queue_all(vec![song(9)], None), true),
            ("removed", |app| app.queue_remove(2), true),
            ("the current song cannot be removed", |app| app.queue_remove(1), false),
            ("the next song", |app| app.advance(false), false),
        ];
        for (what, edit, is_edited) in edits {
            let mut test = playing(&[1, 2, 3], 1);
            edit(&mut test.app);
            assert_eq!(test.app.queue_edited, is_edited, "{what}");
            test.app.play_tracks(vec![song(4), song(5)], 0, None);
            assert!(!test.app.queue_edited, "{what}");
        }
        let mut test = app();
        test.app.queue.clear();
        test.app.queue_insert(song(9), false);
        assert!(!test.app.queue_edited, "it plays, and there was no queue to change");
    }

    #[test]
    fn a_test_without_a_folder_writes_nothing() {
        let mut test = playing(&[1, 2, 3], 1);
        look(&mut test, 0);
        test.app.finish();
        assert!(test.app.keeper.number == 0 && KeptQueue::read().is_none());
    }
}
