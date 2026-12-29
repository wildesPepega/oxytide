//! Transitions made by hand and corrected first beats, kept in `mixes.json`.
//!
//! Every entry stays in the file the way it came until it is replaced or removed, also one that cannot be read.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::{Curve, Mix};
use crate::fsx;

const VERSION: u64 = 1;
const TRANSITIONS: &str = "transitions";
const FIRST_BEATS: &str = "first_beats";
/// By so many seconds a song may have become longer or shorter.
const SAME_LENGTH: f64 = 1.5;
/// A transition may reach so many seconds past the end of a song.
const PAST_THE_END: f64 = 1.0;
/// The longest time between two repeats of an echo.
const REPEAT_MOST: f64 = 2.0;
/// A song goes back to its own tempo within 32 beats of at most 2 s.
const GLIDE_MOST: f64 = 64.0;
const DAY: f64 = 86_400.0;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Own {
    pub list: String,
    pub old: u64,
    pub new: u64,
    pub old_seconds: f64,
    pub new_seconds: f64,
    pub bars: u8,
    pub has_own_curves: bool,
    pub mix: Mix,
}

/// The length of a song (s).
#[derive(Clone, Copy)]
pub enum Length {
    Measured(f64),
    /// By TIDAL, in whole seconds.
    Told(f64),
}

impl Length {
    /// Before which second everything has to be. The end of a song that was not measured is only found when it plays.
    fn end(self) -> f64 {
        if let Self::Measured(seconds) = self { seconds } else { f64::INFINITY }
    }
}

impl Own {
    /// Whether it is for songs of these lengths, and lies in them.
    pub fn fits(&self, old: Length, new: Length) -> bool {
        let is_same = |before: f64, (Length::Measured(now) | Length::Told(now)): Length| (before - now).abs() <= SAME_LENGTH;
        is_same(self.old_seconds, old) && is_same(self.new_seconds, new) && self.mix.lies_in(old.end(), new.end())
    }

    fn is_for(&self, list: &str, old: u64, new: u64) -> bool {
        self.list == list && self.old == old && self.new == new
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct FirstBeat {
    pub song: u64,
    pub first: f64,
    pub beat: f64,
}

/// What an entry of the file has to hold to be used.
trait Stored: PartialEq + Serialize + DeserializeOwned {
    fn is_sound(&self) -> bool;
}

fn is_time(seconds: f64) -> bool {
    seconds.is_finite() && seconds >= 0.0
}

impl Stored for Own {
    fn is_sound(&self) -> bool {
        let Mix { kind: _, leave, length, takeover, old, new, repeat, enter, tempo } = self.mix;
        // the places too, which only reading checks
        let lies_in = |curve: Curve, from: f32, to: f32| {
            !curve.points().is_empty() && curve.points().iter().all(|(place, value)| (0.0..=1.0).contains(place) && (from..=to).contains(value))
        };
        [self.old_seconds, self.new_seconds].into_iter().all(|seconds| is_time(seconds) && seconds > 0.0)
            && [leave, length, enter, tempo.hold, tempo.glide].into_iter().all(is_time)
            && leave + length <= self.old_seconds + PAST_THE_END
            && enter <= self.new_seconds + PAST_THE_END
            && tempo.hold <= self.new_seconds + PAST_THE_END
            && tempo.glide <= GLIDE_MOST
            && (0.9..=1.1).contains(&tempo.speed)
            && (0.0..=1.0).contains(&takeover)
            && [old, new].into_iter().all(|voice| lies_in(voice.volume, 0.0, 2.0) && lies_in(voice.bass, 0.0, 1.0) && lies_in(voice.filter, -1.0, 1.0))
            && repeat.is_none_or(|repeat| repeat.every > 0.0 && repeat.every <= REPEAT_MOST && (0.0..=1.0).contains(&repeat.level))
    }
}

impl Stored for FirstBeat {
    fn is_sound(&self) -> bool {
        (0.0..=DAY).contains(&self.first) && (0.2..=2.0).contains(&self.beat)
    }
}

struct Entry<T> {
    /// What goes into the file.
    raw: Value,
    /// `None` if it cannot be read.
    used: Option<T>,
}

impl<T: Stored> Entry<T> {
    fn read(raw: Value) -> Self {
        let is_known = raw.get("v").and_then(Value::as_u64) == Some(VERSION);
        let used = is_known.then(|| T::deserialize(&raw).ok()).flatten().filter(T::is_sound);
        Self { raw, used }
    }

    fn of(value: T) -> Self {
        let mut raw = serde_json::to_value(&value).expect("plain data");
        raw["v"] = VERSION.into();
        Self { raw, used: Some(value) }
    }

    fn is(&self, wanted: impl Fn(&T) -> bool) -> bool {
        self.used.as_ref().is_some_and(wanted)
    }
}

/// Puts `value` where the one it replaces is, or at the end. Whether that changed anything.
fn put<T: Stored>(entries: &mut Vec<Entry<T>>, value: T, is_same: impl Fn(&T) -> bool) -> bool {
    match entries.iter_mut().find(|entry| entry.is(&is_same)) {
        Some(entry) if entry.used.as_ref() == Some(&value) => return false,
        Some(entry) => *entry = Entry::of(value),
        None => entries.push(Entry::of(value)),
    }
    true
}

/// Takes out every entry that can be read and is `wanted`. Whether there was one.
fn take_out<T: Stored>(entries: &mut Vec<Entry<T>>, wanted: impl Fn(&T) -> bool) -> bool {
    let before = entries.len();
    entries.retain(|entry| !entry.is(&wanted));
    entries.len() != before
}

fn entries<T: Stored>(file: &mut Map<String, Value>, key: &str) -> serde_json::Result<Vec<Entry<T>>> {
    let raw: Vec<Value> = file.remove(key).map(serde_json::from_value).transpose()?.unwrap_or_default();
    Ok(raw.into_iter().map(Entry::read).collect())
}

/// Puts the bytes into a file beside `path` that holds nothing else. Whether they are in one now.
fn keep_aside(path: &Path, bytes: &[u8]) -> bool {
    // numbered, so that a file that breaks a second time does not cost what was in it the first time
    for number in 1..=100 {
        let backup = path.with_extension(if number == 1 { "json.broken".to_owned() } else { format!("json.broken.{number}") });
        match fsx::write_new(&backup, bytes) {
            Ok(()) => {
                log::warn!("the old file is kept as {}", backup.display());
                return true;
            }
            Err(e) if e.kind() == ErrorKind::AlreadyExists => {
                if std::fs::read(&backup).is_ok_and(|kept| kept == bytes) {
                    return true;
                }
            }
            Err(e) => {
                log::warn!("no copy of {} can be made: {e}", path.display());
                return false;
            }
        }
    }
    false
}

fn write_file(path: &Path, bytes: &[u8]) -> bool {
    let result = fsx::write_private(path, bytes);
    if let Err(e) = &result {
        log::warn!("failed to save the transitions: {e}");
    }
    result.is_ok()
}

/// What the caller and the writer thread share.
#[derive(Default)]
struct Outbox {
    /// The newest state that the writer has not taken yet, with its revision.
    next: Option<(u64, Vec<u8>)>,
    is_writing: bool,
    /// The revision that is in the file.
    written: u64,
    trouble: Trouble,
}

/// Whether the last write failed, and whether somebody has asked about that.
#[derive(Default, PartialEq)]
enum Trouble {
    #[default]
    None,
    New,
    Known,
}

impl Outbox {
    fn note(&mut self, revision: u64, is_written: bool) {
        if is_written {
            (self.written, self.trouble) = (revision, Trouble::None);
        } else if self.trouble == Trouble::None {
            self.trouble = Trouble::New;
        }
    }
}

fn lock(outbox: &Mutex<Outbox>) -> MutexGuard<'_, Outbox> {
    outbox.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Writes what is left in the outbox until there is nothing more. It is not locked while the disk is busy.
fn drain(outbox: &Mutex<Outbox>, write: impl Fn(&[u8]) -> bool) {
    loop {
        let mut shared = lock(outbox);
        let Some((revision, bytes)) = shared.next.take() else {
            shared.is_writing = false;
            return;
        };
        drop(shared);
        let is_written = write(&bytes);
        lock(outbox).note(revision, is_written);
        if !is_written {
            crate::wake::wake();
        }
    }
}

#[derive(Default)]
pub struct Mixes {
    /// `None`: nothing is ever written.
    path: Option<PathBuf>,
    transitions: Vec<Entry<Own>>,
    first_beats: Vec<Entry<FirstBeat>>,
    other_keys: Map<String, Value>,
    revision: u64,
    outbox: Arc<Mutex<Outbox>>,
    writer: Option<JoinHandle<()>>,
}

impl Mixes {
    pub fn load() -> Self {
        // tests and demo runs work on made-up songs: they must never touch the real file
        if cfg!(test) {
            return Self::default();
        }
        #[cfg(debug_assertions)]
        if crate::demo::enabled() {
            return Self::default();
        }
        let folder = dirs::config_dir().unwrap_or_else(|| PathBuf::from(".")).join("oxytide");
        Self::load_from(&folder.join("mixes.json"))
    }

    pub fn load_from(path: &Path) -> Self {
        let empty = || Self { path: Some(path.into()), ..Self::default() };
        let bytes = match std::fs::read(path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == ErrorKind::NotFound => return empty(),
            Err(e) => {
                log::warn!("{} cannot be read and will not be written: {e}", path.display());
                return Self::default();
            }
        };
        let parsed = serde_json::from_slice(&bytes).and_then(|mut file: Map<String, Value>| {
            Ok((entries(&mut file, TRANSITIONS)?, entries(&mut file, FIRST_BEATS)?, file))
        });
        match parsed {
            Ok((transitions, first_beats, other_keys)) => Self { transitions, first_beats, other_keys, ..empty() },
            Err(e) => {
                log::warn!("{} cannot be parsed: {e}", path.display());
                if keep_aside(path, &bytes) {
                    empty()
                } else {
                    Self::default()
                }
            }
        }
    }

    pub fn get(&self, list: &str, old: u64, new: u64) -> Option<&Own> {
        self.transitions.iter().filter_map(|entry| entry.used.as_ref()).find(|own| own.is_for(list, old, new))
    }

    /// Every transition of that list.
    pub fn of_list<'a>(&'a self, list: &'a str) -> impl Iterator<Item = &'a Own> {
        self.transitions.iter().filter_map(|entry| entry.used.as_ref()).filter(move |own| own.list == list)
    }

    /// `false`: refused, because it would not be read again. What is there stays.
    pub fn put(&mut self, own: Own) -> bool {
        if !own.is_sound() {
            log::warn!("a transition is not taken, it would not be read again: {own:?}");
            return false;
        }
        let (list, old, new) = (own.list.clone(), own.old, own.new);
        let changed = put(&mut self.transitions, own, |known| known.is_for(&list, old, new));
        self.revision += u64::from(changed);
        true
    }

    pub fn remove(&mut self, list: &str, old: u64, new: u64) -> bool {
        let changed = take_out(&mut self.transitions, |own| own.is_for(list, old, new));
        self.revision += u64::from(changed);
        changed
    }

    pub fn forget_list(&mut self, list: &str) {
        let changed = take_out(&mut self.transitions, |own| own.list == list);
        self.revision += u64::from(changed);
    }

    pub fn first_beat(&self, song: u64) -> Option<FirstBeat> {
        self.first_beats.iter().filter_map(|entry| entry.used).find(|beat| beat.song == song)
    }

    /// `false`: refused, as in `put`.
    pub fn set_first_beat(&mut self, beat: FirstBeat) -> bool {
        if !beat.is_sound() {
            log::warn!("a first beat is not taken, it would not be read again: {beat:?}");
            return false;
        }
        let changed = put(&mut self.first_beats, beat, |known| known.song == beat.song);
        self.revision += u64::from(changed);
        true
    }

    /// Raised by every change.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// `false`: changes last until the app ends only. So in tests and the demo too.
    pub fn is_kept(&self) -> bool {
        self.path.is_some()
    }

    /// Writes on a thread of its own if something has changed.
    pub fn write(&mut self) {
        self.write_by(write_file);
    }

    fn write_by(&mut self, write: impl Fn(&Path, &[u8]) -> bool + Send + 'static) {
        let Some((path, bytes)) = self.unwritten() else { return };
        let mut outbox = lock(&self.outbox);
        outbox.next = Some((self.revision, bytes));
        // one writer at a time, so that the newer state is the one that stays
        if std::mem::replace(&mut outbox.is_writing, true) {
            return;
        }
        drop(outbox);
        let shared = Arc::clone(&self.outbox);
        match std::thread::Builder::new().name("oxytide-mixes".into()).spawn(move || drain(&shared, |bytes| write(&path, bytes))) {
            Ok(writer) => self.writer = Some(writer),
            Err(e) => {
                let mut outbox = lock(&self.outbox);
                outbox.is_writing = false;
                outbox.note(self.revision, false);
                log::warn!("the transitions are not written: {e}");
            }
        }
    }

    /// Ends with the file written, for the end of the app.
    pub fn save(&mut self) {
        if let Some(writer) = self.writer.take() {
            let _ = writer.join();
        }
        if let Some((path, bytes)) = self.unwritten() {
            let is_written = write_file(&path, &bytes);
            lock(&self.outbox).note(self.revision, is_written);
        }
    }

    /// Whether a write has failed. Says so once until one succeeds again.
    pub fn has_new_trouble(&self) -> bool {
        let mut outbox = lock(&self.outbox);
        let is_new = outbox.trouble == Trouble::New;
        if is_new {
            outbox.trouble = Trouble::Known;
        }
        is_new
    }

    fn unwritten(&self) -> Option<(PathBuf, Vec<u8>)> {
        let written = lock(&self.outbox).written;
        let path = self.path.clone().filter(|_| self.revision != written)?;
        let mut file = self.other_keys.clone();
        file.insert(TRANSITIONS.into(), self.transitions.iter().map(|entry| entry.raw.clone()).collect());
        file.insert(FIRST_BEATS.into(), self.first_beats.iter().map(|entry| entry.raw.clone()).collect());
        Some((path, serde_json::to_vec_pretty(&file).expect("plain data")))
    }
}

#[cfg(test)]
mod tests {
    use super::super::mix::{of_kind, Place};
    use super::super::{Curve, Kind, Tempo};
    use super::*;
    use serde_json::json;
    use std::sync::mpsc::{channel, Receiver, Sender};
    use std::time::Duration;

    /// A folder of its own for each test, gone when it ends.
    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("oxytide-mixes-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        fn file(&self) -> PathBuf {
            self.0.join("mixes.json")
        }

        fn names(&self) -> Vec<String> {
            let mut names: Vec<String> = std::fs::read_dir(&self.0).unwrap().map(|entry| entry.unwrap().file_name().into_string().unwrap()).collect();
            names.sort();
            names
        }

        fn json(&self) -> Value {
            serde_json::from_slice(&std::fs::read(self.file()).unwrap()).unwrap()
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(&self.0, std::fs::Permissions::from_mode(0o700));
            }
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn own(list: &str, old: u64, new: u64, kind: Kind) -> Own {
        let place = Place { leave: 210.25, length: if kind == Kind::Echo { 0.0 } else { 16.0 }, enter: 1.0 / 3.0 };
        let tempo = Tempo { speed: 1.0 + 1.0 / 30.0, hold: 16.0, glide: 17.3 };
        let mix = of_kind(kind, place, 60.0 / 123.0, tempo);
        Own { list: list.into(), old, new, old_seconds: 240.0, new_seconds: 200.0, bars: 8, has_own_curves: false, mix }
    }

    fn entry(own: &Own) -> Value {
        let mut value = serde_json::to_value(own).unwrap();
        value["v"] = 1.into();
        value
    }

    const BEAT: FirstBeat = FirstBeat { song: u64::MAX, first: 0.75, beat: 60.0 / 123.0 };

    #[test]
    fn what_was_put_comes_back_from_a_private_file() {
        let folder = Folder::new("back");
        let kinds = [Kind::Blend, Kind::Rise, Kind::Drop, Kind::Echo, Kind::Crossfade, Kind::Fade];
        let mut owns: Vec<Own> = (0..).zip(kinds).map(|(song, kind)| own("list", song, song + 1, kind)).collect();
        owns[0].has_own_curves = true;
        owns[0].mix.old.volume = Curve::new(&[(0.0, 2.0), (0.5, 0.1), (1.0, 0.0)]);
        let mut mixes = Mixes::load_from(&folder.file());
        for own in &owns {
            mixes.put(own.clone());
        }
        mixes.set_first_beat(BEAT);
        mixes.save();
        let mixes = Mixes::load_from(&folder.file());
        for own in &owns {
            assert_eq!(mixes.get("list", own.old, own.new), Some(own));
        }
        assert_eq!((mixes.first_beat(u64::MAX), mixes.first_beat(1)), (Some(BEAT), None));
        assert_eq!((mixes.get("list", 1, 0), mixes.get("other", 0, 1)), (None, None));
        assert_eq!(folder.json()["transitions"][0]["v"], 1);
        assert_eq!(folder.json()["first_beats"][0]["v"], 1);
        assert_eq!(folder.names(), ["mixes.json"]);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(folder.file()).unwrap().permissions().mode() & 0o777, 0o600);
        }
    }

    #[test]
    fn a_filter_may_go_below_zero() {
        let folder = Folder::new("filter");
        let mut low = own("list", 1, 2, Kind::Blend);
        low.mix.new.filter = Curve::new(&[(0.0, 0.0), (1.0, -1.0)]);
        let mut mixes = Mixes::load_from(&folder.file());
        mixes.put(low.clone());
        mixes.save();
        assert_eq!(Mixes::load_from(&folder.file()).get("list", 1, 2), Some(&low));
    }

    fn unreadable() -> Vec<Value> {
        let changes: [(&str, Value); 17] = [
            // `Curve::at` makes NaN of values like this
            ("/mix/old/volume", json!([[0, -3e38], [1, 3e38]])),
            ("/v", 2.into()),
            ("/v", Value::Null),
            ("/mix/leave", "210".into()),
            ("/mix/leave", (-1.0).into()),
            ("/mix/length", (-1.0).into()),
            ("/mix/enter", (-0.1).into()),
            ("/mix/tempo/speed", 3.into()),
            ("/mix/tempo/speed", 0.89.into()),
            ("/mix/tempo/hold", (-1.0).into()),
            // more than an f32 holds, so it is read as infinite
            ("/mix/takeover", 1e300.into()),
            ("/mix/old/volume", json!([[0, 2.1]])),
            ("/mix/new/bass", json!([[0, -0.1]])),
            ("/mix/new/filter", json!([[0, -1.1]])),
            ("/mix/old/bass", json!(vec![[0, 1]; 7])),
            ("/mix/kind", "Scratch".into()),
            ("/old_seconds", (-240.0).into()),
        ];
        (0..)
            .zip(changes)
            .map(|(song, (place, value))| {
                let mut entry = entry(&own("list", song, 100, Kind::Blend));
                *entry.pointer_mut(place).unwrap() = value;
                entry
            })
            .collect()
    }

    #[test]
    fn the_limits_of_a_transition() {
        // 240 and 200 s long, the overlap 16 s from second 210.25 on
        let good = entry(&own("a", 1, 2, Kind::Blend));
        let is_used = |changes: &[(&str, Value)]| {
            let mut raw = good.clone();
            for (place, value) in changes {
                *raw.pointer_mut(place).unwrap() = value.clone();
            }
            Entry::<Own>::read(raw).used.is_some()
        };
        assert!(is_used(&[]));
        let repeat = |every: f64, level: f64| json!({"every": every, "level": level});
        let cases: [(&str, Vec<Value>, Vec<Value>); 17] = [
            ("/mix/old/volume", vec![json!([[0, 0]]), json!([[1, 2]])], vec![json!([[0, -0.01]]), json!([[0, 2.01]]), json!([[0, 3e38]]), json!([[1.01, 1]]), json!([[-0.01, 1]])]),
            ("/mix/new/volume", vec![json!([[0, 2]])], vec![json!([[0, 3e38]])]),
            ("/mix/old/bass", vec![json!([[0, 0]]), json!([[0, 1]])], vec![json!([[0, -0.01]]), json!([[0, 1.01]])]),
            ("/mix/new/filter", vec![json!([[0, -1]]), json!([[0, 1]])], vec![json!([[0, -1.01]]), json!([[0, 1.01]])]),
            ("/mix/takeover", vec![0.into(), 1.into()], vec![(-0.01).into(), 1.01.into()]),
            ("/mix/repeat", vec![Value::Null, repeat(2.0, 0.0), repeat(0.01, 1.0)], vec![repeat(0.0, 0.5), repeat(-0.5, 0.5), repeat(2.01, 0.5), repeat(1e300, 0.5)]),
            ("/mix/repeat", vec![], vec![repeat(0.5, -0.01), repeat(0.5, 1.01), repeat(0.5, 1e300)]),
            ("/mix/leave", vec![0.into(), 225.0.into()], vec![(-0.01).into(), 225.01.into(), 1e300.into()]),
            ("/mix/length", vec![0.into(), 30.75.into()], vec![(-0.01).into(), 30.76.into(), 1e300.into()]),
            ("/mix/enter", vec![0.into(), 201.0.into()], vec![(-0.01).into(), 201.01.into()]),
            ("/mix/tempo/speed", vec![0.9.into(), 1.1.into()], vec![0.899.into(), 1.101.into()]),
            ("/mix/tempo/hold", vec![0.into(), 201.0.into()], vec![(-0.01).into(), 201.01.into(), 1e300.into()]),
            ("/mix/tempo/glide", vec![0.into(), 64.0.into()], vec![(-0.01).into(), 64.01.into(), 1e300.into()]),
            ("/old_seconds", vec![225.25.into()], vec![225.24.into(), (-240.0).into()]),
            // the hold of 16 s has to lie in the new song
            ("/new_seconds", vec![15.0.into()], vec![14.99.into(), 0.into(), (-0.5).into()]),
            ("/mix/kind", vec!["Fade".into()], vec!["Scratch".into()]),
            ("/v", vec![1.into()], vec![2.into(), "1".into()]),
        ];
        for (place, good, bad) in cases {
            for (values, wanted) in [(good, true), (bad, false)] {
                for value in values {
                    assert_eq!(is_used(&[(place, value.clone())]), wanted, "{place} {value}");
                }
            }
        }
        // without the lengths, nothing else would tell these apart
        let nowhere = |old: f64, new: f64| is_used(&[("/mix/leave", 0.into()), ("/mix/length", 0.into()), ("/mix/enter", 0.into()), ("/mix/tempo/hold", 0.into()), ("/old_seconds", old.into()), ("/new_seconds", new.into())]);
        assert_eq!([nowhere(0.1, 0.1), nowhere(0.0, 0.1), nowhere(0.1, 0.0)], [true, false, false]);
    }

    #[test]
    fn the_limits_of_a_first_beat() {
        for (first, beat, wanted) in [(0.0, 0.2, true), (86_400.0, 2.0, true), (-0.01, 0.5, false), (86_400.1, 0.5, false), (1.0, 0.19, false), (1.0, 2.01, false), (1.0, 0.0, false), (1.0, -0.5, false)] {
            let raw = json!({"v": 1, "song": 1, "first": first, "beat": beat});
            assert_eq!(Entry::<FirstBeat>::read(raw).used.is_some(), wanted, "{first} {beat}");
        }
    }

    #[test]
    fn every_kind_that_is_made_can_be_read_again() {
        use super::super::edit::{Deck, Draft, Pair, LENGTHS};
        use super::super::mix::tests::{song, Dice, C_MAJOR, FALLBACK};
        use super::super::Side;
        use crate::beat::Shape;

        const KINDS: [Kind; 6] = [Kind::Blend, Kind::Rise, Kind::Drop, Kind::Echo, Kind::Crossfade, Kind::Fade];
        fn pair<'a>(old: &'a Shape, new: &'a Shape) -> Pair<'a> {
            let side = |shape| Side { shape, key: C_MAJOR, sung: &[] };
            Pair { old: side(old), new: side(new), fallback: FALLBACK }
        }
        let mut seen = [0; 6];
        let mut check = |old: &Shape, new: &Shape, draft: &Draft| {
            let own = Own { old_seconds: old.seconds, new_seconds: new.seconds, bars: draft.bars, has_own_curves: draft.has_own_curves, mix: draft.mix, ..own("a", 1, 2, Kind::Blend) };
            // through the text, as from the file
            let raw = serde_json::from_str(&Entry::of(own.clone()).raw.to_string()).unwrap();
            assert_eq!(Entry::<Own>::read(raw).used.as_ref(), Some(&own), "{old:?} {new:?}");
            seen[own.mix.kind as usize] += 1;
        };

        // an Echo that begins where the old song ends
        let ends_loud = Shape { loud_to: 240.0, ..song(120.0, 0.0) };
        let echo = Draft::automatic(&pair(&ends_loud, &song(160.0, 0.0)));
        assert_eq!((echo.mix.kind, echo.mix.leave, echo.mix.length), (Kind::Echo, 240.0, 0.0));
        check(&ends_loud, &song(160.0, 0.0), &echo);

        let mut dice = Dice(7);
        for _ in 0..2000 {
            let [old, new] = [(); 2].map(|()| dice.song());
            let pair = pair(&old, &new);
            let automatic = Draft::automatic(&pair);
            check(&old, &new, &automatic);
            for kind in KINDS {
                let mut draft = automatic;
                if draft.choose(&pair, kind).is_err() {
                    continue;
                }
                check(&old, &new, &draft);
                for bars in LENGTHS {
                    if draft.last(&pair, bars) {
                        check(&old, &new, &draft);
                    }
                }
                for second in [-1e9, 1e9] {
                    for is_free in [false, true] {
                        draft.slide(&pair, Deck::Old, second, is_free);
                        draft.slide(&pair, Deck::New, second, is_free);
                        check(&old, &new, &draft);
                    }
                }
            }
        }
        // a chosen Crossfade is a Fade, so that one comes from the automatic choice only
        assert!(seen.iter().all(|&count| count > 0), "{seen:?}");
    }

    #[test]
    fn what_cannot_be_read_is_written_back_as_it_came() {
        let folder = Folder::new("unreadable");
        let bad_beats = [json!({"v": 2, "song": 1, "first": 0.5, "beat": 0.5}), json!({"v": 1, "song": 2, "first": -0.5, "beat": 0.5}), json!("a text")];
        let file = json!({"transitions": unreadable(), "first_beats": bad_beats, "later": {"b": [1, null, 0.1], "a": 18446744073709551615_u64}});
        std::fs::write(folder.file(), file.to_string()).unwrap();
        let mut mixes = Mixes::load_from(&folder.file());
        for song in 0..unreadable().len() as u64 {
            assert_eq!(mixes.get("list", song, 100), None, "{}", unreadable()[song as usize]);
        }
        assert_eq!((mixes.first_beat(1), mixes.first_beat(2)), (None, None));
        let other = own("list", 500, 501, Kind::Rise);
        mixes.put(other.clone());
        mixes.save();
        let mut wanted = file;
        wanted["transitions"].as_array_mut().unwrap().push(entry(&other));
        assert_eq!(folder.json(), wanted);

        // the same pair, and everything that takes entries away
        let same = own("list", 0, 100, Kind::Fade);
        mixes.put(same.clone());
        mixes.set_first_beat(FirstBeat { song: 1, ..BEAT });
        mixes.save();
        assert_eq!(Mixes::load_from(&folder.file()).get("list", 0, 100), Some(&same));
        assert!(mixes.remove("list", 0, 100));
        assert!(!mixes.remove("list", 1, 100));
        mixes.forget_list("list");
        mixes.save();
        assert_eq!(folder.json()["transitions"], json!(unreadable()));
        assert_eq!(folder.json()["first_beats"].as_array().unwrap()[..3], bad_beats);
    }

    #[test]
    fn a_put_takes_the_place_of_the_one_before() {
        let folder = Folder::new("place");
        let mut newer = entry(&own("list", 3, 4, Kind::Blend));
        newer["v"] = 2.into();
        let mut noted = entry(&own("list", 5, 6, Kind::Blend));
        noted["note"] = "kept until it is replaced".into();
        let first = entry(&own("list", 1, 2, Kind::Blend));
        std::fs::write(folder.file(), json!({"transitions": [first, newer, noted]}).to_string()).unwrap();
        let mut mixes = Mixes::load_from(&folder.file());
        let replaced = own("list", 1, 2, Kind::Echo);
        mixes.put(replaced.clone());
        mixes.put(own("list", 5, 6, Kind::Blend));
        mixes.save();
        assert_eq!(folder.json()["transitions"], json!([entry(&replaced), newer, noted]));
    }

    #[test]
    fn a_file_that_is_no_json_is_kept_aside() {
        let folder = Folder::new("broken");
        let mut texts = vec!["{\"transitions\": [ {\"v\": 1,".to_owned()];
        texts.extend(["", "[]", "null", "{\"transitions\": {\"1\": 2}}", "{\"first_beats\": 7}"].map(str::to_owned));
        for (number, text) in (1..).zip(&texts) {
            std::fs::write(folder.file(), text).unwrap();
            // a second start finds the same file and keeps no second copy of it
            for _ in 0..2 {
                let mixes = Mixes::load_from(&folder.file());
                assert!(mixes.transitions.is_empty() && mixes.first_beats.is_empty() && mixes.is_kept(), "{text}");
            }
            let backup = if number == 1 { "mixes.json.broken".to_owned() } else { format!("mixes.json.broken.{number}") };
            assert_eq!(std::fs::read_to_string(folder.0.join(backup)).unwrap(), *text);
        }
        assert_eq!(std::fs::read_to_string(folder.0.join("mixes.json.broken")).unwrap(), texts[0]);
        assert_eq!(folder.names().len(), texts.len() + 1);
        let mut mixes = Mixes::load_from(&folder.file());
        mixes.put(own("list", 1, 2, Kind::Blend));
        mixes.save();
        assert_eq!(Mixes::load_from(&folder.file()).get("list", 1, 2), Some(&own("list", 1, 2, Kind::Blend)));
    }

    #[cfg(unix)]
    fn chmod(path: &Path, mode: u32) {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn a_file_that_cannot_be_read_is_never_written_over() {
        let folder = Folder::new("locked");
        std::fs::write(folder.file(), "work").unwrap();
        chmod(&folder.file(), 0o000);
        // root reads it anyway
        if std::fs::read(folder.file()).is_ok() {
            return;
        }
        let mut mixes = Mixes::load_from(&folder.file());
        mixes.put(own("list", 1, 2, Kind::Blend));
        mixes.write();
        mixes.save();
        assert!(mixes.get("list", 1, 2).is_some(), "it holds for as long as the app runs");
        assert!(!mixes.is_kept());
        chmod(&folder.file(), 0o600);
        assert_eq!(std::fs::read_to_string(folder.file()).unwrap(), "work");
        assert_eq!(folder.names(), ["mixes.json"]);
    }

    #[cfg(unix)]
    #[test]
    fn a_broken_file_that_cannot_be_copied_is_never_written_over() {
        let folder = Folder::new("no-copy");
        std::fs::write(folder.file(), "{half").unwrap();
        chmod(&folder.0, 0o500);
        // root writes anyway
        if std::fs::write(folder.0.join("probe"), "").is_ok() {
            return;
        }
        let mut mixes = Mixes::load_from(&folder.file());
        chmod(&folder.0, 0o700);
        mixes.put(own("list", 1, 2, Kind::Blend));
        mixes.save();
        assert_eq!(std::fs::read_to_string(folder.file()).unwrap(), "{half");
        assert!(!mixes.is_kept());
    }

    #[test]
    fn there_is_one_of_each_for_a_pair_and_a_song() {
        let folder = Folder::new("pairs");
        let mut mixes = Mixes::load_from(&folder.file());
        mixes.put(own("a", 1, 2, Kind::Blend));
        mixes.put(own("a", 1, 2, Kind::Echo));
        assert_eq!((mixes.transitions.len(), mixes.get("a", 1, 2).map(|own| own.mix.kind)), (1, Some(Kind::Echo)));
        assert!(mixes.remove("a", 1, 2));
        assert!(!mixes.remove("a", 1, 2));
        assert_eq!(mixes.get("a", 1, 2), None);

        for (list, old) in [("a", 1), ("b", 1), ("a", 2)] {
            mixes.put(own(list, old, 9, Kind::Rise));
        }
        mixes.forget_list("a");
        assert_eq!([("a", 1), ("b", 1), ("a", 2)].map(|(list, old)| mixes.get(list, old, 9).is_some()), [false, true, false]);

        mixes.set_first_beat(BEAT);
        mixes.set_first_beat(FirstBeat { song: 1, ..BEAT });
        mixes.set_first_beat(FirstBeat { first: 1.25, ..BEAT });
        assert_eq!(mixes.first_beats.len(), 2);
        assert_eq!(mixes.first_beat(u64::MAX), Some(FirstBeat { first: 1.25, ..BEAT }));
        assert_eq!(mixes.first_beat(1), Some(FirstBeat { song: 1, ..BEAT }));
    }

    #[test]
    fn a_pair_that_is_in_the_file_twice_is_removed_at_once() {
        let folder = Folder::new("twice");
        let [one, two] = [Kind::Blend, Kind::Echo].map(|kind| own("a", 1, 2, kind));
        std::fs::write(folder.file(), json!({"transitions": [entry(&one), entry(&two)]}).to_string()).unwrap();
        let mut mixes = Mixes::load_from(&folder.file());
        assert_eq!(mixes.get("a", 1, 2), Some(&one));
        assert!(mixes.remove("a", 1, 2));
        assert_eq!(mixes.get("a", 1, 2), None);
    }

    #[test]
    fn a_transition_fits_songs_of_about_the_same_length() {
        let own = own("a", 1, 2, Kind::Blend);
        for (old, new, fits) in [(240.0, 200.0, true), (240.9, 200.0, true), (238.5, 201.5, true), (243.0, 200.0, false), (240.0, 198.0, false)] {
            assert_eq!(own.fits(Length::Measured(old), Length::Measured(new)), fits, "{old} {new}");
            assert_eq!(own.fits(Length::Told(old), Length::Told(new)), fits, "{old} {new}");
        }
    }

    #[test]
    fn only_changes_are_written() {
        let folder = Folder::new("changes");
        let text = json!({"transitions": [entry(&own("a", 1, 2, Kind::Blend))]}).to_string();
        std::fs::write(folder.file(), &text).unwrap();
        let mut mixes = Mixes::load_from(&folder.file());
        mixes.put(own("a", 1, 2, Kind::Blend));
        assert!(!mixes.remove("a", 2, 1));
        mixes.forget_list("b");
        mixes.write();
        mixes.save();
        assert_eq!((mixes.revision(), std::fs::read_to_string(folder.file()).unwrap()), (0, text));

        mixes.put(own("a", 3, 4, Kind::Blend));
        assert_eq!(mixes.revision(), 1);
        mixes.write();
        assert!(mixes.writer.is_some(), "whoever draws does not wait for the disk");
        mixes.set_first_beat(BEAT);
        mixes.write();
        mixes.put(own("a", 5, 6, Kind::Blend));
        mixes.save();
        assert_eq!(mixes.revision(), 3);
        assert_eq!((folder.json()["transitions"].as_array().unwrap().len(), folder.json()["first_beats"].as_array().unwrap().len()), (3, 1));
        mixes.set_first_beat(BEAT);
        assert_eq!(mixes.revision(), 3);
        std::fs::remove_file(folder.file()).unwrap();
        mixes.write();
        mixes.save();
        assert!(!folder.file().exists(), "nothing has changed since");
        for (change, revision) in [(0, 4), (1, 5)] {
            match change {
                0 => assert!(mixes.remove("a", 3, 4)),
                _ => mixes.forget_list("a"),
            }
            assert_eq!(mixes.revision(), revision);
        }
    }

    #[test]
    fn what_could_not_be_written_is_tried_again() {
        let folder = Folder::new("again");
        let path = folder.0.join("sub").join("mixes.json");
        let mut mixes = Mixes::load_from(&path);
        // a file where the folder should be
        std::fs::write(folder.0.join("sub"), "").unwrap();
        mixes.put(own("a", 1, 2, Kind::Blend));
        mixes.write();
        mixes.write();
        mixes.save();
        std::fs::remove_file(folder.0.join("sub")).unwrap();
        mixes.save();
        assert!(Mixes::load_from(&path).get("a", 1, 2).is_some());
    }

    #[test]
    fn what_would_not_be_read_again_is_refused() {
        let folder = Folder::new("refused");
        let good = own("a", 1, 2, Kind::Blend);
        let beat = FirstBeat { song: 1, ..BEAT };
        let mut mixes = Mixes::load_from(&folder.file());
        assert!(mixes.put(good.clone()) && mixes.set_first_beat(beat));
        let changes: [fn(&mut Own); 6] = [
            |own| own.old_seconds = 0.0,
            |own| own.old_seconds = f64::NAN,
            |own| own.mix.tempo.hold = 1e300,
            |own| own.mix.old.volume = Curve::flat(f32::NAN),
            |own| own.mix.old.bass = Curve::new(&[(1.5, 1.0)]),
            |own| own.mix.new.filter = Curve::new(&[]),
        ];
        for (number, change) in changes.into_iter().enumerate() {
            let mut bad = good.clone();
            change(&mut bad);
            assert!(!mixes.put(bad.clone()), "{number}");
            // nor is it added for another pair
            assert!(!mixes.put(Own { old: 3, ..bad }), "{number}");
        }
        for bad in [FirstBeat { first: -0.001, ..beat }, FirstBeat { beat: f64::NAN, ..beat }, FirstBeat { song: 3, beat: 0.0, ..beat }] {
            assert!(!mixes.set_first_beat(bad), "{bad:?}");
        }
        assert_eq!((mixes.revision(), mixes.transitions.len(), mixes.first_beats.len()), (2, 1, 1));
        assert!(mixes.put(good.clone()) && mixes.set_first_beat(beat), "what is there already is not refused");
        mixes.save();
        let mixes = Mixes::load_from(&folder.file());
        assert_eq!((mixes.get("a", 1, 2), mixes.first_beat(1)), (Some(&good), Some(beat)));
    }

    /// Writes with a writer that stops before each of its writes. The first channel gets what it is about to write, and it
    /// goes on when the second one says so.
    fn write_gated(mixes: &mut Mixes) -> (Receiver<Value>, Sender<()>) {
        let (arrive, arrived) = channel();
        let (go, gone) = channel();
        mixes.write_by(move |path, bytes| {
            let _ = arrive.send(serde_json::from_slice(bytes).unwrap());
            // gives up in the end, so that a caller who waits for the writer fails the test instead of hanging it
            let _ = gone.recv_timeout(PATIENCE);
            write_file(path, bytes)
        });
        (arrived, go)
    }

    const PATIENCE: Duration = Duration::from_secs(10);

    fn counts(file: &Value) -> [usize; 2] {
        ["transitions", "first_beats"].map(|key| file[key].as_array().unwrap().len())
    }

    #[test]
    fn nobody_waits_for_the_disk_and_the_last_state_wins() {
        let folder = Folder::new("order");
        let mut mixes = Mixes::load_from(&folder.file());
        mixes.put(own("a", 1, 2, Kind::Blend));
        let (arrived, go) = write_gated(&mut mixes);
        assert_eq!(counts(&arrived.recv_timeout(PATIENCE).unwrap()), [1, 0]);
        mixes.put(own("a", 3, 4, Kind::Blend));
        mixes.write();
        mixes.set_first_beat(BEAT);
        mixes.write();
        assert!(!folder.file().exists(), "whoever draws does not wait for the disk");
        go.send(()).unwrap();
        // the same writer takes the newest state, and only that one
        assert_eq!(counts(&arrived.recv_timeout(PATIENCE).expect("one writer at a time")), [2, 1]);
        assert_eq!(counts(&folder.json()), [1, 0]);
        go.send(()).unwrap();
        mixes.save();
        assert_eq!(counts(&folder.json()), [2, 1]);
        assert!(arrived.recv_timeout(PATIENCE).is_err(), "nothing is written a second time");
    }

    #[test]
    fn a_change_made_while_a_write_is_under_way_reaches_the_disk() {
        let folder = Folder::new("meanwhile");
        let mut mixes = Mixes::load_from(&folder.file());
        mixes.put(own("a", 1, 2, Kind::Blend));
        let (arrived, go) = write_gated(&mut mixes);
        arrived.recv_timeout(PATIENCE).unwrap();
        mixes.set_first_beat(BEAT);
        go.send(()).unwrap();
        mixes.save();
        assert_eq!(counts(&folder.json()), [1, 1]);
    }

    #[test]
    fn a_folder_without_the_file_stays_without_it() {
        let folder = Folder::new("none");
        let mut mixes = Mixes::load_from(&folder.file());
        assert!(mixes.transitions.is_empty() && mixes.first_beats.is_empty() && mixes.is_kept());
        mixes.write();
        mixes.save();
        assert!(folder.names().is_empty());
    }

    #[test]
    fn a_test_never_has_the_real_file() {
        let mut mixes = Mixes::load();
        assert_eq!(mixes.path, None);
        assert!(!mixes.is_kept());
        mixes.put(own("a", 1, 2, Kind::Blend));
        mixes.save();
    }
}
