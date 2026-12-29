//! The shapes of the songs heard last, kept on disk so that a song is analysed once.

use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use super::Shape;
use crate::cache;

/// With the number of the analysis: a shape from an older one is not used any more.
const FILE: &str = "shapes-1";
const SONGS: usize = 2000;
const WRITE_AFTER: Duration = Duration::from_secs(30);

pub struct Shapes {
    /// The newest last.
    songs: Vec<(u64, Shape)>,
    is_changed: bool,
    written: Instant,
    writer: Option<JoinHandle<()>>,
}

impl Shapes {
    pub fn load() -> Self {
        // one by one, so that a broken entry costs only itself
        let entries: Vec<serde_json::Value> = cache::read(FILE).unwrap_or_default();
        let mut store = Self { songs: Vec::new(), is_changed: false, written: Instant::now(), writer: None };
        let entries = entries.into_iter().filter_map(|entry| serde_json::from_value(entry).ok());
        for (song, shape) in entries {
            store.insert(song, shape);
        }
        store
    }

    /// Whether it was taken.
    fn insert(&mut self, song: u64, shape: Shape) -> bool {
        let makes_sense = shape.makes_sense();
        if makes_sense {
            self.songs.retain(|(known, _)| *known != song);
            self.songs.push((song, shape));
            let surplus = self.songs.len().saturating_sub(SONGS);
            self.songs.drain(..surplus);
        }
        makes_sense
    }

    pub fn get(&self, song: u64) -> Option<Shape> {
        self.songs.iter().rev().find(|(known, _)| *known == song).map(|(_, shape)| *shape)
    }

    /// Beats a minute of the songs that have a beat.
    pub fn tempos(&self) -> impl Iterator<Item = (u64, f64)> + '_ {
        self.songs.iter().filter_map(|(song, shape)| Some((*song, 60.0 / shape.grid?.beat)))
    }

    /// Writes on a thread of its own, because songs arrive while the window is drawn.
    pub fn put(&mut self, song: u64, shape: Shape) {
        self.is_changed |= self.insert(song, shape);
        if !self.is_changed || self.written.elapsed() < WRITE_AFTER {
            return;
        }
        self.wait();
        let songs = self.songs.clone();
        #[cfg(test)]
        let dir = cache::dir();
        let write = move || {
            #[cfg(test)]
            cache::use_dir(dir);
            cache::write(FILE, &songs);
        };
        match std::thread::Builder::new().name("oxytide-shapes".into()).spawn(write) {
            Ok(writer) => {
                self.writer = Some(writer);
                self.is_changed = false;
            }
            Err(e) => log::warn!("the shapes of the songs are not written: {e}"),
        }
        self.written = Instant::now();
    }

    /// Ends with the file written, for the end of the app.
    pub fn save(&mut self) {
        self.wait();
        if std::mem::take(&mut self.is_changed) {
            cache::write(FILE, &self.songs);
            self.written = Instant::now();
        }
    }

    /// Nothing is written any more when it returns.
    pub fn forget(&mut self) {
        self.wait();
        self.songs.clear();
        self.is_changed = false;
    }

    fn wait(&mut self) {
        if let Some(writer) = self.writer.take() {
            let _ = writer.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::Grid;
    use super::*;

    fn shape(seconds: f64) -> Shape {
        let grid = Grid { beat: 0.540_540_541, first: 0.123_456_789, head: 2.7, tail: 3.3 };
        Shape { seconds, sound_from: 0.1, loud_from: 16.2, loud_to: seconds / 2.0, grid: Some(grid) }
    }

    fn songs_in_file() -> Vec<u64> {
        let entries: Vec<serde_json::Value> = cache::read(FILE).unwrap_or_default();
        entries.iter().map(|entry| entry[0].as_u64().unwrap()).collect()
    }

    #[test]
    fn a_shape_comes_back_equal() {
        let _dir = cache::test_dir();
        let mut shapes = Shapes::load();
        assert_eq!(shapes.get(1), None);
        let without_beat = Shape { grid: None, ..shape(200.1) };
        shapes.put(1, shape(300.3));
        shapes.put(u64::MAX, without_beat);
        shapes.save();
        let shapes = Shapes::load();
        assert_eq!((shapes.get(1), shapes.get(u64::MAX), shapes.get(2)), (Some(shape(300.3)), Some(without_beat), None));
    }

    #[test]
    fn the_newest_2000_songs_are_kept() {
        let _dir = cache::test_dir();
        let mut shapes = Shapes::load();
        (1..=2000).for_each(|song| shapes.put(song, shape(100.0)));
        // song 1 is new again, so that 2 is the oldest
        shapes.put(1, shape(400.0));
        shapes.put(2001, shape(100.0));
        shapes.save();
        let kept = Shapes::load();
        for shapes in [shapes, kept] {
            assert_eq!(shapes.songs.len(), 2000);
            assert_eq!((shapes.get(1), shapes.get(2), shapes.get(3)), (Some(shape(400.0)), None, Some(shape(100.0))));
            assert_eq!(shapes.get(2001), Some(shape(100.0)));
        }
    }

    #[test]
    fn it_is_written_at_most_every_30_seconds() {
        let _dir = cache::test_dir();
        let mut shapes = Shapes::load();
        shapes.put(1, shape(100.0));
        assert!(songs_in_file().is_empty());
        shapes.written = shapes.written.checked_sub(WRITE_AFTER).unwrap();
        shapes.put(2, shape(100.0));
        assert!(shapes.writer.is_some(), "whoever draws does not wait for the disk");
        shapes.wait();
        assert_eq!(songs_in_file(), [1, 2]);
        shapes.put(3, shape(100.0));
        shapes.wait();
        assert_eq!(songs_in_file(), [1, 2]);
        shapes.save();
        assert_eq!(songs_in_file(), [1, 2, 3]);

        cache::clear();
        shapes.save();
        assert!(songs_in_file().is_empty(), "nothing has changed since");
    }

    #[test]
    fn nothing_comes_back_after_it_was_forgotten() {
        let _dir = cache::test_dir();
        let mut shapes = Shapes::load();
        (1..=2000).for_each(|song| shapes.put(song, shape(100.0)));
        shapes.written = shapes.written.checked_sub(WRITE_AFTER).unwrap();
        // so many are still being written when the user signs out
        shapes.put(2001, shape(100.0));
        shapes.forget();
        cache::clear();
        std::thread::sleep(Duration::from_millis(200));
        shapes.save();
        assert!(songs_in_file().is_empty() && shapes.get(1).is_none());
    }

    #[test]
    fn a_broken_file_is_an_empty_store() {
        let dir = cache::test_dir();
        for text in ["", "{", "null", "{\"1\":2}", "[[1,", "[1e999]", "\u{0}\u{0}"] {
            cache::write(FILE, &0);
            std::fs::write(cache::dir().unwrap().join(format!("{FILE}.json")), text).unwrap();
            assert!(Shapes::load().songs.is_empty(), "{text}");
        }
        drop(dir);
    }

    #[test]
    fn what_makes_no_sense_is_dropped_and_the_rest_stays() {
        let _dir = cache::test_dir();
        let good = serde_json::to_value(shape(300.0)).unwrap();
        let with = |field: &str, value: serde_json::Value| {
            let mut shape = good.clone();
            match field.strip_prefix("grid.") {
                Some(field) => shape["grid"][field] = value,
                None => shape[field] = value,
            }
            shape
        };
        let null = serde_json::Value::Null;
        let bad = [
            // what serde_json makes of a number that is not finite
            with("seconds", null.clone()),
            with("grid.beat", null.clone()),
            with("grid.head", 1e300.into()),
            with("seconds", (-1.0).into()),
            with("seconds", 1e300.into()),
            with("sound_from", (-0.1).into()),
            with("sound_from", 17.0.into()),
            with("loud_to", 16.0.into()),
            with("loud_to", 16.2.into()),
            with("loud_to", 301.0.into()),
            with("grid.beat", 0.19.into()),
            with("grid.beat", 1.51.into()),
            with("grid.beat", 0.0.into()),
            with("grid.first", (-0.1).into()),
            with("grid.first", 2.2.into()),
            with("grid.tail", (-1.0).into()),
            with("grid", 5.into()),
            null,
            "a text".into(),
        ];
        let count = bad.len() as u64;
        let mut entries: Vec<serde_json::Value> = (0..).zip(bad).map(|(song, shape)| serde_json::json!([song, shape])).collect();
        entries.push(serde_json::json!([count, good]));
        entries.push(serde_json::json!(["x", good]));
        entries.push(serde_json::json!([]));
        // a song that is there twice
        entries.push(serde_json::json!([count, shape(200.0)]));
        cache::write(FILE, &entries);
        assert_eq!(Shapes::load().songs, [(count, shape(200.0))]);

        let many: Vec<(u64, Shape)> = (0..5000).map(|song| (song, shape(100.0))).collect();
        cache::write(FILE, &many);
        let shapes = Shapes::load();
        assert_eq!((shapes.songs.len(), shapes.songs[0].0), (2000, 3000));
    }

    #[test]
    fn a_shape_that_makes_no_sense_is_not_taken() {
        let _dir = cache::test_dir();
        let mut shapes = Shapes::load();
        shapes.put(1, Shape { seconds: f64::NAN, ..shape(100.0) });
        assert_eq!(shapes.get(1), None);
        shapes.save();
        assert!(!cache::dir().unwrap().exists(), "nothing to write");
    }
}
