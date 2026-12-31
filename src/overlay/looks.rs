//! The themes of the overlay: those that come with it, and the CSS files in its folder. All that happens in the
//! folder happens on one thread, which nobody waits for longer than a moment: it can lie on a network that does
//! not answer.

use std::collections::{HashMap, VecDeque};
use std::hash::{DefaultHasher, Hash as _, Hasher as _};
use std::io::ErrorKind;
use std::mem::discriminant;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use super::check::check;
use crate::fsx;
use crate::theme::files::{is_valid, list, read_text, write_copy, Watched, MAX_FILES, NO_FILE, WRONG_NAME};
use crate::theme::fonts::{is_plain, read_file};
use crate::theme::reader::Problem;

/// Id, name and CSS. The first one is the default. A file's id has no colon, so the two never clash.
pub const BUILTIN: &[(&str, &str, &str)] = &[
    ("builtin:waveform", "Waveform", include_str!("themes/waveform.css")),
    ("builtin:fill", "Fill", include_str!("themes/fill.css")),
    ("builtin:handover", "Handover", include_str!("themes/handover.css")),
    ("builtin:outline", "Outline", include_str!("themes/outline.css")),
    ("builtin:sleeve", "Sleeve", include_str!("themes/sleeve.css")),
    ("builtin:classic", "Classic", include_str!("themes/classic.css")),
];

const ENDING: &str = ".css";
const MAX_BYTES: usize = 256 * 1024;
/// Names without a file that are remembered.
const MAX_MISSING: usize = 100;
const MAX_FILE_BYTES: u64 = 10 * 1024 * 1024;
/// A page asks once a second, so each time it asks there is a look.
const LOOK_EVERY: Duration = Duration::from_millis(800);
/// A file that is new to the overlay counts at once if nobody has written to it for so long.
const SETTLED_AFTER: Duration = Duration::from_secs(2);
/// How long a request waits for a theme of which something is known, for one of which nothing is, and for a
/// font or a picture. It counts from when the folder was last seen to do something.
const LOOK_PATIENCE: Duration = Duration::from_millis(250);
const FIRST_PATIENCE: Duration = Duration::from_secs(1);
const FILE_PATIENCE: Duration = Duration::from_secs(3);
/// Fewer than the server has connections: some have to be left when all these wait for the folder.
const MAX_JOBS: usize = 12;
/// A lost file is only worth a word while a page shows it.
const IN_USE_FOR: Duration = Duration::from_secs(10);

pub enum News {
    /// The id of the copy, or why there is none.
    Copied(Result<String, String>),
    Created(Result<(), String>),
}

#[derive(Clone)]
enum Job {
    Look { id: String, done: Sender<()> },
    File { name: String, send: Sender<Option<Vec<u8>>> },
    Read,
    /// All that pages have asked for is read at once, or `is_again` what was being written then.
    Reload { is_again: bool },
    Copy(String),
    Create,
}

#[derive(Clone)]
struct Times {
    /// When the last look ended. `None`: it is time for another one.
    looked: Option<Instant>,
    asked: Instant,
}

impl Times {
    fn is_fresh(&self, now: Instant) -> bool {
        self.looked.is_some_and(|looked| now.saturating_duration_since(looked) < LOOK_EVERY)
    }
}

/// An own theme whose file has been there.
#[derive(Clone)]
struct Known {
    file: Watched,
    /// False while its first version may still be half saved.
    is_read: bool,
    /// The last version that can be used.
    good: Option<Arc<str>>,
    times: Times,
}

impl Known {
    fn new(path: PathBuf, times: Times) -> Self {
        Self { file: Watched::new(path, None), is_read: false, good: None, times }
    }

    fn take(&mut self, text: Result<String, Problem>) {
        self.is_read = true;
        match text {
            Ok(text) => self.good = Some(text.into()),
            Err(_) => self.file.forget(),
        }
    }
}

/// The files that somebody had just written to at a reload.
struct Unsettled {
    due: Instant,
    /// Their ids, and the texts that the pages were told of.
    files: Vec<(String, Option<Arc<str>>)>,
}

/// What can be said of an own theme.
enum Own {
    /// The folder has not answered yet, or the file may still be half saved.
    Unknown,
    Missing,
    /// With the last version that can be used.
    Found(Option<Arc<str>>),
}

enum Seen {
    /// It is not time for another look.
    Nothing,
    /// An error counts too: as far as anyone knows, there is no such file.
    Missing(Instant),
    File(Known),
}

#[derive(Default)]
struct State {
    known: HashMap<String, Known>,
    /// The names that had no file. They stay until there is one that can be told, and never push out a theme.
    missing: HashMap<String, Times>,
    /// `None` until the folder has been read.
    listed: Option<Vec<(String, Option<Problem>)>>,
    news: VecDeque<News>,
    /// The first one is being done.
    jobs: VecDeque<Job>,
    /// When the first one was begun.
    begun: Option<Instant>,
    reloads: u64,
    unsettled: Option<Unsettled>,
}

impl State {
    /// What is left of `patience` with the folder.
    fn left(&self, patience: Duration) -> Duration {
        patience.saturating_sub(self.begun.map_or_default(|begun| begun.elapsed()))
    }

    fn times_mut(&mut self, id: &str) -> Option<&mut Times> {
        self.known.get_mut(id).map(|known| &mut known.times).or_else(|| self.missing.get_mut(id))
    }

    fn told(&self, id: &str) -> Own {
        match self.known.get(id) {
            Some(known) if known.is_read => Own::Found(known.good.clone()),
            _ if self.missing.contains_key(id) => Own::Missing,
            _ => Own::Unknown,
        }
    }

    fn remember(&mut self, id: String, known: Known) {
        if known.is_read {
            self.missing.remove(&id);
        } else if let Some(times) = self.missing.get_mut(&id) {
            times.asked = known.times.asked;
        }
        insert(&mut self.known, MAX_FILES, id, known, |known| known.times.asked);
    }

    fn remember_missing(&mut self, id: String, looked: Instant) {
        self.known.remove(&id);
        let asked = self.missing.get(&id).map_or(looked, |times| times.asked);
        insert(&mut self.missing, MAX_MISSING, id, Times { looked: Some(looked), asked }, |times| times.asked);
    }
}

/// If there are too many, the one that nobody has asked for the longest goes.
fn insert<T>(map: &mut HashMap<String, T>, max: usize, id: String, new: T, asked: impl Fn(&T) -> Instant) {
    if map.len() >= max && !map.contains_key(&id) {
        let oldest = map.iter().min_by_key(|(_, one)| asked(one)).map(|(id, _)| id.clone());
        oldest.and_then(|id| map.remove(&id));
    }
    map.insert(id, new);
}

pub struct Looks {
    dir: PathBuf,
    state: Mutex<State>,
    /// Whoever holds it keeps the folder from answering.
    #[cfg(test)]
    gate: Mutex<()>,
    /// How far the clock is ahead of the real one.
    #[cfg(test)]
    ahead: Mutex<Duration>,
    /// The next job panics.
    #[cfg(test)]
    panics: std::sync::atomic::AtomicBool,
}

impl Looks {
    pub fn new(dir: PathBuf) -> Arc<Self> {
        Arc::new(Self {
            dir,
            state: Mutex::default(),
            #[cfg(test)]
            gate: Mutex::default(),
            #[cfg(test)]
            ahead: Mutex::default(),
            #[cfg(test)]
            panics: std::sync::atomic::AtomicBool::default(),
        })
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn ahead(&self) -> Duration {
        #[cfg(test)]
        return *self.ahead.lock().unwrap();
        #[cfg(not(test))]
        Duration::ZERO
    }

    fn now(&self) -> Instant {
        Instant::now() + self.ahead()
    }

    /// The text of the theme with this id: empty without a version that can be used, as only an `@import` asks for
    /// that. `None` while it is not known: a browser then drops the whole theme, and the page asks again.
    pub fn text(self: &Arc<Self>, id: &str) -> Option<String> {
        if let Some((.., css)) = BUILTIN.iter().find(|(other, ..)| *other == id) {
            return Some((*css).to_owned());
        }
        match self.own(id) {
            Own::Found(good) => Some(good.map_or_default(|good| good.to_string())),
            // one that has just appeared can still be half saved
            Own::Missing if !self.state().known.contains_key(id) => Some(String::new()),
            Own::Missing | Own::Unknown => None,
        }
    }

    fn version(&self, text: &str) -> u64 {
        let mut version = DefaultHasher::new();
        (text, self.state().reloads).hash(&mut version);
        version.finish()
    }

    /// The id and the version of the theme for a page: the one it asks for by name, if there is one, or else the
    /// chosen one. An own one without a version that can be used is Waveform. `None` while that is not known.
    pub fn pick(self: &Arc<Self>, asked: Option<&str>, chosen: &str) -> Option<(String, u64)> {
        let picked = self.wanted(asked, chosen);
        self.read_unsettled();
        picked
    }

    fn wanted(self: &Arc<Self>, asked: Option<&str>, chosen: &str) -> Option<(String, u64)> {
        let built_in = |id: &str| {
            let (id, _, css) = builtin(id);
            Some(((*id).to_owned(), self.version(css)))
        };
        let own = |id: &str, good: Option<Arc<str>>| good.map_or_else(|| built_in(id), |good| Some((id.to_owned(), self.version(&good))));
        if let Some(name) = asked.filter(|name| is_valid(name)) {
            match self.own(name) {
                Own::Unknown => return None,
                Own::Found(good) => return own(name, good),
                Own::Missing => {}
            }
            if let Some((id, ..)) = BUILTIN.iter().find(|(id, ..)| name_of(id) == name) {
                return built_in(id);
            }
        }
        if !is_valid(chosen) {
            return built_in(chosen);
        }
        match self.own(chosen) {
            Own::Unknown => None,
            Own::Found(good) => own(chosen, good),
            Own::Missing => built_in(chosen),
        }
    }

    /// No page asks again for an imported file, so the request for the theme has to start this.
    fn read_unsettled(self: &Arc<Self>) {
        let now = self.now();
        let mut state = self.state();
        let is_due = state.unsettled.as_ref().is_some_and(|unsettled| unsettled.due <= now);
        if is_due && !state.jobs.iter().any(|job| matches!(job, Job::Reload { .. })) {
            self.start(&mut state, Job::Reload { is_again: true });
        }
    }

    /// What is known of this own theme, after a look at its file if it is time for one.
    fn own(self: &Arc<Self>, id: &str) -> Own {
        if !is_valid(id) {
            return Own::Missing;
        }
        let now = self.now();
        let mut state = self.state();
        let is_idle = state.jobs.is_empty();
        let is_looking = state.jobs.iter().any(|job| matches!(job, Job::Look { id: other, .. } if other == id));
        let patience = match state.times_mut(id) {
            Some(times) => {
                times.asked = now;
                let is_fresh = times.is_fresh(now);
                let told = state.told(id);
                if is_looking || is_fresh {
                    return told;
                }
                match told {
                    Own::Unknown => state.left(FIRST_PATIENCE),
                    _ if is_idle => LOOK_PATIENCE,
                    _ => Duration::ZERO,
                }
            }
            None => {
                let left = state.left(FIRST_PATIENCE);
                if left.is_zero() {
                    return Own::Unknown;
                }
                left
            }
        };
        let answer = self.ask(&mut state, |done| Job::Look { id: id.to_owned(), done });
        drop(state);
        if let Some(answer) = answer {
            let _ = answer.recv_timeout(patience);
        }
        self.state().told(id)
    }

    /// A font or a picture of the folder.
    pub fn file(self: &Arc<Self>, name: &str) -> Option<Vec<u8>> {
        kind(name)?;
        let mut state = self.state();
        let patience = state.left(FILE_PATIENCE);
        if patience.is_zero() {
            return None;
        }
        let answer = self.ask(&mut state, |send| Job::File { name: name.to_owned(), send });
        drop(state);
        answer?.recv_timeout(patience).ok()?
    }

    /// `None` if too much is waiting already.
    fn ask<T>(self: &Arc<Self>, state: &mut State, job: impl FnOnce(Sender<T>) -> Job) -> Option<Receiver<T>> {
        let (send, answer) = channel();
        (state.jobs.len() < MAX_JOBS).then(|| self.start(state, job(send)))?;
        Some(answer)
    }

    fn start(self: &Arc<Self>, state: &mut State, job: Job) {
        state.jobs.push_back(job);
        if state.jobs.len() > 1 {
            return;
        }
        state.begun = Some(Instant::now());
        let looks = self.clone();
        if let Err(error) = std::thread::Builder::new().name("overlay-themes".into()).spawn(move || looks.work()) {
            log::warn!("overlay themes: {error}");
            state.jobs.clear();
            state.begun = None;
        }
    }

    fn work(&self) {
        let mut next = self.state().jobs.front().cloned();
        while let Some(job) = next {
            #[cfg(test)]
            drop(self.hang());
            let is_for_the_app = matches!(job, Job::Read | Job::Reload { .. } | Job::Copy(_) | Job::Create);
            // whoever waits for a job that panics is let go when it leaves the queue
            let tell = catch_unwind(AssertUnwindSafe(|| self.work_on(job)));
            let mut state = self.state();
            if let Ok(tell) = tell {
                tell(&mut state);
            }
            state.jobs.pop_front();
            next = state.jobs.front().cloned();
            state.begun = next.as_ref().map(|_| Instant::now());
            drop(state);
            if is_for_the_app {
                crate::wake::wake();
            }
        }
    }

    /// The answer tells what has come of it.
    fn work_on(&self, job: Job) -> Box<dyn FnOnce(&mut State)> {
        #[cfg(test)]
        assert!(!self.panics.swap(false, std::sync::atomic::Ordering::Relaxed), "the test wants it");
        match job {
            Job::Look { id, done } => {
                let seen = self.look(&id);
                Box::new(move |state| {
                    match seen {
                        Seen::Nothing => {}
                        Seen::Missing(looked) => state.remember_missing(id, looked),
                        Seen::File(known) => state.remember(id, known),
                    }
                    let _ = done.send(());
                })
            }
            Job::File { name, send } => {
                let file = read_file(&self.dir, &name, MAX_FILE_BYTES).ok();
                Box::new(move |_| drop(send.send(file)))
            }
            Job::Read => {
                let listed = self.search();
                Box::new(move |state| state.listed = Some(listed))
            }
            Job::Reload { is_again } => self.read_all(is_again),
            Job::Copy(id) => {
                let copy = self.write_copy_of(&id);
                // the new file is listed as soon as it is told
                let listed = self.search();
                Box::new(move |state| {
                    state.listed = Some(listed);
                    state.news.push_back(News::Copied(copy));
                })
            }
            Job::Create => {
                let created = fsx::create_private_dir(&self.dir).map_err(|error| error.to_string());
                Box::new(move |state| state.news.push_back(News::Created(created)))
            }
        }
    }

    fn look(&self, id: &str) -> Seen {
        let now = self.now();
        let known = {
            let mut state = self.state();
            if state.times_mut(id).is_some_and(|times| times.is_fresh(now)) {
                return Seen::Nothing;
            }
            state.known.get(id).cloned()
        };
        let is_first = known.is_none();
        let new = || Known::new(path_of(&self.dir, id), Times { looked: None, asked: now });
        let mut known = known.unwrap_or_else(new);
        let has_changed = known.file.has_changed();
        if !known.is_read && known.file.is_gone() {
            return Seen::Missing(self.now());
        }
        if has_changed || is_first && known.file.is_older_than(SETTLED_AFTER, SystemTime::now() + self.ahead()) {
            if let Some(text) = known.file.read(read) {
                known.take(text);
            }
        }
        // Not when it was asked for: a slow folder can have answered much later.
        known.times.looked = Some(self.now());
        Seen::File(known)
    }

    /// The version changes only when all are read: a page asks for all files of a theme at once, and only once for
    /// each version.
    fn read_all(&self, is_again: bool) -> Box<dyn FnOnce(&mut State)> {
        let files: Vec<(Option<Arc<str>>, String, Known)> = {
            let now = self.now();
            let mut state = self.state();
            let ids: Vec<(String, Option<Arc<str>>)> = if is_again {
                // another reload can have come first
                let Some(unsettled) = state.unsettled.take_if(|unsettled| unsettled.due <= now) else { return Box::new(|_| {}) };
                unsettled.files
            } else {
                state.unsettled = None;
                let missing = state.missing.keys().filter(|id| !state.known.contains_key(*id));
                state.known.keys().chain(missing).map(|id| (id.clone(), None)).collect()
            };
            let known = |id: &str| {
                let new = || state.missing.get(id).map(|times| Known::new(path_of(&self.dir, id), times.clone()));
                state.known.get(id).cloned().or_else(new)
            };
            ids.into_iter().filter_map(|(id, told)| known(&id).map(|known| (told, id, known))).collect()
        };
        let mut read = Vec::new();
        let mut waiting = Vec::new();
        let mut has_new_text = false;
        for (told, id, mut known) in files {
            let is_written = self.read_anew(&mut known, is_again);
            known.times.looked = Some(self.now());
            if known.file.is_gone() && !known.is_read {
                continue;
            }
            has_new_text |= is_again && known.good != told;
            if is_written {
                waiting.push((id.clone(), known.good.clone()));
            }
            read.push((id, known));
        }
        let listed = (!is_again).then(|| self.search());
        let due = self.now() + SETTLED_AFTER;
        Box::new(move |state| {
            for (id, mut known) in read {
                // a page can have asked meanwhile
                if let Some(times) = state.times_mut(&id) {
                    known.times.asked = times.asked;
                }
                state.remember(id, known);
            }
            // fonts and pictures are not watched, so the first time it changes in any case
            state.reloads += u64::from(!is_again || has_new_text);
            if let Some(listed) = listed {
                state.listed = Some(listed);
            }
            state.unsettled = (!waiting.is_empty()).then_some(Unsettled { due, files: waiting });
        })
    }

    /// True if somebody has just written to the file: then it may be half saved, and is not read.
    fn read_anew(&self, known: &mut Known, is_again: bool) -> bool {
        // the second time, a file that has stayed as it was counts, whatever its date says
        let is_still = is_again && known.file.has_changed();
        let is_other = !is_still && known.file.is_other();
        if !is_still && !known.file.is_older_than(SETTLED_AFTER, SystemTime::now() + self.ahead()) {
            return is_other;
        }
        match known.file.read(read) {
            Some(text) => {
                known.take(text);
                false
            }
            None => true,
        }
    }

    fn search(&self) -> Vec<(String, Option<Problem>)> {
        let found = list(&self.dir, ENDING);
        let is_used = |known: &Known| self.now().saturating_duration_since(known.times.asked) < IN_USE_FOR;
        let used: Vec<String> = self.state().known.iter().filter(|(_, known)| is_used(known)).map(|(id, _)| id.clone()).collect();
        let used = used.into_iter().filter(|id| !found.iter().any(|(other, _)| other == id)).map(|id| (id, None));
        let mut ids: Vec<_> = used.chain(found.iter().cloned()).take(MAX_FILES).collect();
        ids.sort();
        let one = |(id, wrong_name): (String, Option<String>)| {
            let why = match wrong_name {
                Some(why) => Some(Problem::of_file(why)),
                None if !is_valid(&id) => Some(Problem::of_file(WRONG_NAME)),
                None => read(&path_of(&self.dir, &id)).err(),
            };
            (id, why)
        };
        ids.into_iter().map(one).collect()
    }

    fn write_copy_of(&self, id: &str) -> Result<String, String> {
        let (name, text) = if is_valid(id) {
            let good = || self.state().known.get(id).and_then(|known| known.good.clone());
            let text = read(&path_of(&self.dir, id)).or_else(|problem| good().map(|text| text.to_string()).ok_or_else(|| problem.to_string()))?;
            (id, text)
        } else {
            let (id, _, css) = builtin(id);
            (name_of(id), (*css).to_owned())
        };
        write_copy(&self.dir, name, ENDING, |_, _| Ok(text.clone())).map_err(|error| error.to_string())
    }
}

/// For the settings.
impl Looks {
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// One at a time: clicks do not pile up before a folder that does not answer. False if one is still waiting.
    fn start_once(self: &Arc<Self>, job: Job) -> bool {
        let mut state = self.state();
        let is_free = !state.jobs.iter().any(|other| discriminant(other) == discriminant(&job));
        if is_free {
            self.start(&mut state, job);
        }
        is_free
    }

    /// Looks for what [`Self::listed`] tells.
    pub fn read_folder(self: &Arc<Self>) {
        self.start_once(Job::Read);
    }

    /// Everything is read again, by the pages too: fonts and pictures can have changed.
    pub fn reload(self: &Arc<Self>) {
        let mut state = self.state();
        // the one that is running may have read a file before its last change
        if !state.jobs.iter().skip(1).any(|job| matches!(job, Job::Reload { is_again: false })) {
            self.start(&mut state, Job::Reload { is_again: false });
        }
    }

    /// The own files by their ids, and what is wrong with them now. One whose name does not end as it has to
    /// comes with its whole name. `None` until the folder has been read.
    pub fn listed(&self) -> Option<Vec<(String, Option<Problem>)>> {
        self.state().listed.clone()
    }

    /// Writes a copy of this theme into the folder.
    pub fn copy(self: &Arc<Self>, id: &str) -> bool {
        self.start_once(Job::Copy(id.to_owned()))
    }

    pub fn create_folder(self: &Arc<Self>) -> bool {
        self.start_once(Job::Create)
    }

    pub fn news(&self) -> Option<News> {
        self.state().news.pop_front()
    }
}

/// The built-in theme with this id, or else the default.
fn builtin(id: &str) -> &'static (&'static str, &'static str, &'static str) {
    BUILTIN.iter().find(|(other, ..)| *other == id).unwrap_or(&BUILTIN[0])
}

/// The id of the theme that stands for this choice.
pub fn chosen(id: &str) -> &str {
    if is_valid(id) { id } else { builtin(id).0 }
}

/// Whether a theme can have this id.
pub fn is_id(id: &str) -> bool {
    is_valid(id) || BUILTIN.iter().any(|(other, ..)| *other == id)
}

fn name_of(builtin: &str) -> &str {
    builtin.trim_start_matches("builtin:")
}

fn path_of(dir: &Path, id: &str) -> PathBuf {
    dir.join(format!("{id}{ENDING}"))
}

fn read(path: &Path) -> Result<String, Problem> {
    if path.metadata().is_err_and(|error| error.kind() == ErrorKind::NotFound) {
        return Err(Problem::of_file(NO_FILE));
    }
    let text = read_text(path, MAX_BYTES).map_err(Problem::of_file)?;
    check(&text)?;
    Ok(text)
}

/// The type of a font or a picture that a theme can use, by its name.
pub fn kind(name: &str) -> Option<&'static str> {
    let (start, ending) = name.rsplit_once('.')?;
    let kind = match ending.to_ascii_lowercase().as_str() {
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        "woff2" => "font/woff2",
        "png" => "image/png",
        "jpg" => "image/jpeg",
        "webp" => "image/webp",
        _ => return None,
    };
    (!start.is_empty() && is_plain(name)).then_some(kind)
}

#[cfg(test)]
impl Looks {
    /// What a page shows that has this theme, and its version.
    pub fn css(self: &Arc<Self>, id: &str) -> (String, u64) {
        let text = self.text(id).filter(|text| !text.is_empty()).unwrap_or_else(|| builtin(id).2.to_owned());
        let version = self.version(&text);
        (text, version)
    }

    /// The folder does not answer until this is dropped.
    pub fn hang(&self) -> MutexGuard<'_, ()> {
        self.gate.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Lets time go by.
    pub fn pass(&self, time: Duration) {
        *self.ahead.lock().unwrap() += time;
    }

    pub fn jobs(&self) -> usize {
        self.state().jobs.len()
    }

    fn missing(&self) -> usize {
        self.state().missing.len()
    }

    fn remembered(&self) -> usize {
        self.state().known.len()
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use crate::theme::files::tests::Folder;

    const RED: &str = ".card { color: red; }";
    const GREEN: &str = ".card { color: green; }";
    const BROKEN: &str = ".card {\n  color: blue;\n";
    const WAVEFORM: &str = BUILTIN[0].2;
    const A_WHILE: Duration = Duration::from_secs(3600);

    /// A folder with old files, and a page that asks for its themes as if the seconds went by.
    struct Page {
        folder: Folder,
        looks: Arc<Looks>,
    }

    impl Page {
        fn new(name: &str, files: &[(&str, &str)]) -> Self {
            let folder = Folder::new(&format!("looks-{name}"), files);
            let looks = Looks::new(folder.0.clone());
            looks.pass(A_WHILE);
            Self { folder, looks }
        }

        fn write(&self, name: &str, text: impl AsRef<[u8]>) {
            let path = self.folder.0.join(name);
            fs::write(&path, text).unwrap();
            fs::File::options().write(true).open(path).unwrap().set_modified(SystemTime::now() + self.looks.ahead()).unwrap();
        }

        /// What is known a second later, when the look of that second has ended.
        fn ask(&self, id: &str) -> (String, u64) {
            self.looks.pass(Duration::from_secs(1));
            self.looks.css(id);
            settle(&self.looks);
            self.looks.css(id)
        }

        fn css(&self, id: &str) -> String {
            self.ask(id).0
        }

        /// The id that a page is told a second later.
        fn pick(&self, asked: Option<&str>, chosen: &str) -> Option<String> {
            self.looks.pass(Duration::from_secs(1));
            self.looks.pick(asked, chosen);
            settle(&self.looks);
            self.looks.pick(asked, chosen).map(|(id, _)| id)
        }

        fn listed(&self) -> Vec<(String, String)> {
            self.looks.read_folder();
            settle(&self.looks);
            self.looks.listed().unwrap_or_default().into_iter().map(|(id, problem)| (id, problem.map_or_default(|problem| problem.to_string()))).collect()
        }

        fn copy(&self, id: &str) -> Result<String, String> {
            self.looks.copy(id);
            settle(&self.looks);
            match self.looks.news() {
                Some(News::Copied(copy)) => copy,
                _ => panic!("no news of the copy"),
            }
        }

        fn read(&self, id: &str) -> String {
            fs::read_to_string(self.folder.0.join(format!("{id}.css"))).unwrap()
        }
    }

    #[track_caller]
    fn settle(looks: &Looks) {
        let start = Instant::now();
        while looks.jobs() > 0 {
            assert!(start.elapsed() < Duration::from_secs(30), "the folder does not answer");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    fn pairs(of: &[(&str, &str)]) -> Vec<(String, String)> {
        of.iter().map(|(id, problem)| ((*id).into(), (*problem).into())).collect()
    }

    #[test]
    fn a_saved_change_is_seen() {
        let page = Page::new("change", &[("mine.css", RED)]);
        let (css, version) = page.ask("mine");
        assert_eq!(css, RED, "the first look counts at once");
        assert_eq!(page.ask("mine"), (css, version));
        page.write("mine.css", GREEN);
        assert_eq!(page.css("mine"), RED, "it may still be half saved");
        page.looks.pass(Duration::from_millis(300));
        page.looks.css("mine");
        settle(&page.looks);
        assert_eq!(page.looks.css("mine").0, RED, "too early for another look");
        let (css, changed) = page.ask("mine");
        assert!(css == GREEN && changed != version);

        page.write("mine.css", "");
        assert_eq!(page.css("mine"), GREEN);
        page.write("mine.css", RED);
        assert_eq!((page.css("mine"), page.css("mine")), (GREEN.into(), RED.into()), "the empty moment is never shown");
        assert_eq!(page.ask("mine").1, version);
        let after_a_restart = Looks::new(page.folder.0.clone());
        after_a_restart.pass(2 * A_WHILE);
        assert_eq!(after_a_restart.css("mine").1, version);
    }

    #[test]
    fn the_last_good_version_stays_while_a_file_is_broken_or_gone() {
        let page = Page::new("broken", &[("mine.css", RED)]);
        let good = page.ask("mine");
        page.write("mine.css", BROKEN);
        assert_eq!([(); 3].map(|()| page.ask("mine")), [(); 3].map(|()| good.clone()));
        assert_eq!(page.listed(), pairs(&[("mine", "line 1: this \"{\" is never closed")]));
        fs::remove_file(page.folder.0.join("mine.css")).unwrap();
        assert_eq!([(); 3].map(|()| page.ask("mine")), [(); 3].map(|()| good.clone()));
        assert_eq!(page.listed(), pairs(&[("mine", "there is no such file")]));
        fs::remove_dir_all(&page.folder.0).unwrap();
        assert_eq!([(); 3].map(|()| page.ask("mine")), [(); 3].map(|()| good.clone()));
    }

    #[test]
    fn a_file_broken_from_the_start_shows_waveform() {
        let page = Page::new("broken-first", &[("mine.css", BROKEN)]);
        for id in ["mine", "none", "", "builtin:waveform", "builtin:none", "../mine", "My Card"] {
            assert_eq!(page.css(id), WAVEFORM, "{id}");
        }
        page.write("mine.css", RED);
        assert_eq!((page.css("mine"), page.css("mine")), (WAVEFORM.into(), RED.into()));
    }

    #[test]
    fn a_file_that_appears_is_never_shown_half_saved() {
        let page = Page::new("appears", &[]);
        assert_eq!((page.css("mine"), page.pick(None, "mine")), (WAVEFORM.into(), Some("builtin:waveform".into())));
        assert_eq!(page.pick(Some("mine"), ""), Some("builtin:waveform".into()));
        let before = page.looks.pick(None, "mine");
        for half in ["", ".card {", RED] {
            page.write("mine.css", half);
            assert_eq!((page.pick(Some("mine"), ""), page.looks.css("mine").0), (Some("builtin:waveform".into()), WAVEFORM.into()));
            assert_eq!(page.looks.pick(None, "mine"), before, "what is shown until now stays");
        }
        assert_eq!((page.pick(Some("mine"), ""), page.looks.css("mine").0), (Some("mine".into()), RED.into()));

        for (name, ago) in [("now", 0), ("just-now", 1)] {
            page.write(&format!("{name}.css"), GREEN);
            page.looks.pass(Duration::from_millis(ago * 500));
            assert_eq!((page.pick(Some(name), ""), page.pick(Some(name), "")), (None, Some(name.into())), "{name}");
        }
        let file = |name: &str, time: SystemTime| {
            page.write(&format!("{name}.css"), GREEN);
            fs::File::options().write(true).open(page.folder.0.join(format!("{name}.css"))).unwrap().set_modified(time).unwrap();
        };
        let now = SystemTime::now() + page.looks.ahead();
        file("late", now + Duration::from_secs(86400));
        assert_eq!((page.pick(Some("late"), ""), page.pick(Some("late"), "")), (None, Some("late".into())));
        file("old", now - Duration::from_secs(5));
        file("of-a-store", SystemTime::UNIX_EPOCH + Duration::from_secs(1));
        for name in ["old", "of-a-store"] {
            let id = page.looks.pick(Some(name), "").map(|(id, _)| id);
            assert_eq!((id, page.looks.css(name).0), (Some(name.into()), GREEN.into()), "{name}");
        }

        page.write("gone.css", "");
        assert_eq!(page.pick(Some("gone"), ""), None);
        fs::remove_file(page.folder.0.join("gone.css")).unwrap();
        assert_eq!(page.pick(Some("gone"), ""), Some("builtin:waveform".into()));
        page.write("broken.css", BROKEN);
        assert_eq!(page.pick(None, "broken"), None);
        assert_eq!((page.pick(None, "broken"), page.looks.css("broken").0), (Some("builtin:waveform".into()), WAVEFORM.into()));
    }

    #[test]
    fn an_import_gets_the_whole_file_or_nothing() {
        let page = Page::new("import-text", &[("old.css", RED), ("broken.css", BROKEN)]);
        let text = |id: &str| page.looks.text(id);
        assert_eq!(["old", "broken", "part"].map(text), [RED, "", ""].map(|css| Some(css.to_owned())));
        assert_eq!(["builtin:fill", "builtin:none", "../old"].map(text), [BUILTIN[1].2, "", ""].map(|css| Some(css.to_owned())));
        for (name, time) in [("part", 1), ("new", 0)] {
            page.write(&format!("{name}.css"), GREEN);
            page.looks.pass(Duration::from_secs(time));
            assert_eq!(text(name), None, "{name}: it can still be half saved");
            page.looks.pass(Duration::from_secs(1));
            assert_eq!(text(name), Some(GREEN.into()), "{name}");
        }
        page.looks.pass(Duration::from_secs(1));
        let _hanging = page.looks.hang();
        assert_eq!((text("other"), text("old")), (None, Some(RED.into())));
    }

    #[test]
    fn imported_files_that_have_just_been_saved_count_together() {
        let page = Page::new("import-many", &[]);
        for name in ["a", "b", "c"] {
            page.write(&format!("{name}.css"), GREEN);
            assert_eq!(page.looks.text(name), None);
        }
        page.looks.pass(Duration::from_secs(1));
        let hanging = page.looks.hang();
        let waiting: Vec<_> = ["a", "b", "c"].into_iter().map(|name| {
            let looks = page.looks.clone();
            std::thread::spawn(move || looks.text(name))
        }).collect();
        let start = Instant::now();
        while page.looks.jobs() < 3 && start.elapsed() < Duration::from_millis(100) {
            std::thread::sleep(Duration::from_millis(1));
        }
        drop(hanging);
        for answer in waiting {
            assert_eq!(answer.join().unwrap().as_deref(), Some(GREEN));
        }
    }

    #[test]
    fn a_folder_that_answers_late_shows_nothing_half_saved() {
        let page = Page::new("late", &[("mine.css", RED)]);
        page.css("mine");
        let hanging = page.looks.hang();
        page.looks.pass(Duration::from_secs(1));
        assert_eq!(page.looks.css("mine").0, RED);
        page.looks.pass(Duration::from_secs(5));
        page.write("mine.css", "");
        drop(hanging);
        settle(&page.looks);
        for _ in 0..3 {
            assert_eq!(page.looks.css("mine").0, RED, "both looks came at the same moment");
            settle(&page.looks);
        }
        page.write("mine.css", GREEN);
        assert_eq!((page.css("mine"), page.css("mine")), (RED.into(), GREEN.into()));
    }

    #[test]
    fn nothing_is_told_before_the_folder_has_answered() {
        let page = Page::new("no-answer-yet", &[("mine.css", RED), ("broken.css", BROKEN)]);
        let pick = |asked: Option<&str>, chosen: &str| page.looks.pick(asked, chosen).map(|(id, _)| id);
        let waveform = || Some("builtin:waveform".to_owned());
        let hanging = page.looks.hang();
        let start = Instant::now();
        for (asked, chosen) in [(Some("mine"), ""), (None, "mine"), (Some("none"), "mine"), (Some("waveform"), ""), (Some("broken"), "")] {
            assert_eq!(pick(asked, chosen), None, "{asked:?} {chosen}");
        }
        assert!(start.elapsed() < Duration::from_secs(2), "{:?}", start.elapsed());
        for chosen in ["", "builtin:waveform", "builtin:none", "My Card"] {
            assert_eq!((pick(None, chosen), pick(Some("../mine"), chosen)), (waveform(), waveform()), "{chosen}");
        }
        drop(hanging);
        settle(&page.looks);
        assert_eq!((pick(Some("mine"), ""), pick(None, "mine")), (Some("mine".into()), Some("mine".into())));
        assert_eq!((pick(Some("none"), "mine"), pick(Some("none"), ""), pick(Some("waveform"), "mine")), (Some("mine".into()), waveform(), waveform()));
        assert_eq!((pick(None, "none"), pick(None, "broken")), (waveform(), waveform()));

        let told = page.looks.pick(None, "mine");
        let _hanging = page.looks.hang();
        for _ in 0..30 {
            page.looks.pass(Duration::from_secs(1));
            assert_eq!((page.looks.pick(None, "mine"), page.looks.pick(Some("mine"), "")), (told.clone(), told.clone()));
        }
    }

    #[test]
    fn a_file_that_comes_back_is_used_again() {
        let page = Page::new("back", &[("mine.css", RED)]);
        page.css("mine");
        let [file, away] = ["mine.css", "away"].map(|name| page.folder.0.join(name));
        fs::rename(&file, &away).unwrap();
        assert_eq!((page.css("mine"), page.css("mine")), (RED.into(), RED.into()));
        fs::rename(&away, &file).unwrap();
        assert_eq!(page.css("mine"), RED);
        assert_eq!(page.listed(), pairs(&[("mine", "")]));
        fs::remove_file(&file).unwrap();
        page.css("mine");
        page.write("mine.css", GREEN);
        assert_eq!((page.css("mine"), page.css("mine")), (RED.into(), GREEN.into()));
    }

    #[test]
    fn an_own_file_goes_before_the_built_in_one_of_its_name() {
        let page = Page::new("own-first", &[("mine.css", RED)]);
        let pick = |asked: Option<&str>, chosen: &str| page.looks.pick(asked, chosen).unwrap().0;
        assert_eq!(pick(Some("waveform"), "mine"), "builtin:waveform");
        page.write("waveform.css", GREEN);
        page.looks.pass(A_WHILE);
        assert_eq!(pick(Some("waveform"), "mine"), "waveform");
        assert_eq!(page.looks.css("waveform").0, GREEN);
        assert_eq!(page.looks.css("builtin:waveform").0, WAVEFORM);
        assert_eq!(pick(Some("mine"), ""), "mine");
        let too_long = "x".repeat(5000);
        for asked in [None, Some("none"), Some(""), Some("../mine"), Some("mine.css"), Some("builtin:waveform"), Some("C:mine"), Some(&too_long)] {
            assert_eq!(pick(asked, "mine"), "mine", "{asked:?}");
        }
        for chosen in ["", "builtin:waveform", "builtin:none", "a/../b", "My Card"] {
            assert_eq!(pick(None, chosen), "builtin:waveform", "{chosen}");
        }
        assert_eq!(pick(None, "gone"), "builtin:waveform");
    }

    #[test]
    fn a_copy_gets_a_new_name_each_time() {
        let page = Page::new("copies", &[("waveform-copy-2.css", "mine"), ("my_card.css", RED)]);
        assert_eq!(["", "builtin:waveform"].map(|id| page.copy(id)), ["waveform-copy", "waveform-copy-3"].map(|id| Ok(id.into())));
        assert_eq!((page.read("waveform-copy"), page.read("waveform-copy-2")), (WAVEFORM.into(), "mine".into()));
        assert_eq!(page.copy("my_card"), Ok("my-card-copy".into()));
        assert_eq!(page.read("my-card-copy"), RED);
        assert_eq!(page.copy("gone"), Err("there is no such file".into()));

        let looks = Looks::new(page.folder.0.join("not/there"));
        looks.create_folder();
        settle(&looks);
        assert!(matches!(looks.news(), Some(News::Created(Ok(())))) && looks.news().is_none());
        assert!(page.folder.0.join("not/there").is_dir());
        let looks = Looks::new(page.folder.0.join("my_card.css"));
        looks.create_folder();
        looks.copy("");
        settle(&looks);
        assert!(matches!(looks.news(), Some(News::Created(Err(why))) if !why.is_empty()));
        assert!(matches!(looks.news(), Some(News::Copied(Err(why))) if !why.is_empty()));
    }

    #[test]
    fn a_copy_of_a_broken_file_is_its_last_good_version() {
        let page = Page::new("copy-broken", &[("mine.css", RED), ("other.css", BROKEN)]);
        page.css("mine");
        page.write("mine.css", GREEN);
        assert_eq!((page.copy("mine"), page.read("mine-copy")), (Ok("mine-copy".into()), GREEN.into()), "the file as it is now");
        page.write("mine.css", BROKEN);
        assert_eq!((page.copy("mine"), page.read("mine-copy-2")), (Ok("mine-copy-2".into()), RED.into()));
        fs::remove_file(page.folder.0.join("mine.css")).unwrap();
        assert_eq!((page.copy("mine"), page.read("mine-copy-3")), (Ok("mine-copy-3".into()), RED.into()));
        assert_eq!(page.copy("other"), Err("line 1: this \"{\" is never closed".into()));
    }

    #[test]
    fn too_large_or_no_text_is_reported() {
        let page = Page::new("large", &[("a.css", RED), ("b.css", RED), ("c.css", RED), ("notes.txt", "")]);
        for id in ["a", "b", "c"] {
            page.css(id);
        }
        let full = format!("{RED}{}", " ".repeat(MAX_BYTES - RED.len()));
        page.write("a.css", format!("{full} "));
        page.write("b.css", [0xff, 0xfe, 0x2e, 0x00]);
        page.write("c.css", &full);
        page.write("My Card.css", RED);
        page.write("d.css.txt", RED);
        fs::create_dir(page.folder.0.join("e.css")).unwrap();
        assert_eq!(page.listed(), pairs(&[
            ("My Card", "the file name may only have small letters, digits, - and _"),
            ("a", "the file is larger than 256 KB"),
            ("b", "stream did not contain valid UTF-8"),
            ("c", ""),
            ("d.css.txt", "a theme file has to end in \".css\" and nothing else, rename it to \"d.css\""),
        ]));
        for id in ["a", "b", "c", "a", "b"] {
            page.css(id);
        }
        assert_eq!((page.css("a"), page.css("b"), page.css("c")), (RED.into(), RED.into(), full));
    }

    #[cfg(unix)]
    #[test]
    fn a_linked_theme_works() {
        let store = Folder::new("looks-store", &[("one", RED), ("two", GREEN)]);
        let page = Page::new("linked", &[]);
        let link = page.folder.0.join("mine.css");
        std::os::unix::fs::symlink(store.0.join("one"), &link).unwrap();
        assert_eq!(page.css("mine"), RED);
        fs::remove_file(&link).unwrap();
        std::os::unix::fs::symlink(store.0.join("two"), &link).unwrap();
        assert_eq!((page.css("mine"), page.css("mine")), (RED.into(), GREEN.into()));
        assert!(std::process::Command::new("mkfifo").arg(page.folder.0.join("pipe.css")).status().unwrap().success());
        assert_eq!((page.css("pipe"), page.listed()), (WAVEFORM.into(), pairs(&[("mine", "")])));
    }

    #[test]
    fn many_names_do_not_stay_in_memory() {
        let page = Page::new("many", &[]);
        for i in 0..150 {
            page.write(&format!("t{i:03}.css"), RED);
        }
        page.looks.pass(A_WHILE);
        for i in 0..150 {
            assert_eq!(page.css(&format!("t{i:03}")), RED);
            page.css(&format!("none{i}"));
            assert_eq!(page.css("t000"), RED);
        }
        assert_eq!(page.looks.remembered(), 100);
        assert_eq!(page.listed().len(), 100);
        fs::remove_dir_all(&page.folder.0).unwrap();
        assert_eq!(page.css("t000"), RED, "the one in use is kept");
        assert_eq!(page.css("t001"), WAVEFORM);
    }

    #[test]
    fn a_folder_that_hangs_costs_no_answer() {
        let page = Page::new("hangs", &[("mine.css", RED), ("late.css", GREEN), ("a.png", "a picture")]);
        page.css("mine");
        page.write("mine.css", GREEN);
        let looks = page.looks.clone();
        let hanging = looks.hang();
        let start = Instant::now();
        for _ in 0..50 {
            page.looks.pass(Duration::from_secs(1));
            assert_eq!(page.looks.css("mine").0, RED);
        }
        assert!(start.elapsed() < Duration::from_secs(1), "{:?}", start.elapsed());
        assert_eq!(page.looks.css("late").0, WAVEFORM);
        assert!(start.elapsed() < Duration::from_secs(3), "{:?}", start.elapsed());
        std::thread::sleep(FILE_PATIENCE.saturating_sub(start.elapsed()));
        let start = Instant::now();
        for i in 0..1000 {
            assert_eq!(page.looks.css(&format!("late{i}")).0, WAVEFORM);
            assert_eq!(page.looks.file("a.png"), None);
            page.looks.read_folder();
            page.looks.copy("mine");
            page.looks.create_folder();
            page.looks.reload();
            assert!(page.looks.listed().is_none() && page.looks.news().is_none());
        }
        assert!(start.elapsed() < Duration::from_secs(1), "{:?}", start.elapsed());
        assert!(page.looks.jobs() <= MAX_JOBS + 3, "{}", page.looks.jobs());
        drop(hanging);
        settle(&page.looks);
        assert_eq!((page.css("late"), page.looks.file("a.png")), (GREEN.into(), Some(b"a picture".to_vec())));
        assert_eq!((page.css("mine"), page.css("mine")), (GREEN.into(), GREEN.into()));
        let news = std::iter::from_fn(|| page.looks.news()).count();
        assert_eq!(news, 2, "clicks do not pile up");
    }

    #[test]
    fn that_there_is_no_file_is_known_even_if_the_answer_came_late() {
        let page = Page::new("late-missing", &[("a-file", RED)]);
        let no_folder = Looks::new(page.folder.0.join("a-file"));
        for looks in [&page.looks, &no_folder] {
            let pick = |asked: Option<&str>, chosen: &str| looks.pick(asked, chosen).map(|(id, _)| id);
            let hanging = looks.hang();
            assert_eq!((pick(Some("waveform"), ""), pick(None, "gone")), (None, None), "nobody waits any longer");
            drop(hanging);
            settle(looks);
            looks.pick(None, "gone");
            settle(looks);
            let _hanging = looks.hang();
            let start = Instant::now();
            for _ in 0..30 {
                looks.pass(Duration::from_secs(1));
                assert_eq!(pick(Some("waveform"), "gone"), Some("builtin:waveform".into()));
                assert_eq!((pick(None, "gone"), looks.css("gone").0), (Some("builtin:waveform".into()), WAVEFORM.into()));
            }
            assert!(start.elapsed() < Duration::from_secs(1), "{:?}", start.elapsed());
        }
    }

    #[test]
    fn a_missing_name_is_looked_at_only_when_it_is_time() {
        let page = Page::new("missing-time", &[]);
        assert_eq!(page.pick(Some("mine"), ""), Some("builtin:waveform".into()));
        page.write("mine.css", RED);
        page.looks.pass(Duration::from_millis(300));
        page.looks.css("mine");
        assert_eq!((page.looks.jobs(), page.looks.remembered()), (0, 0));
        page.looks.reload();
        page.css("mine");
        assert_eq!(page.looks.remembered(), 1);
    }

    #[test]
    fn many_missing_names_push_out_no_theme() {
        let page = Page::new("many-missing", &[("mine.css", RED)]);
        assert_eq!(page.css("mine"), RED);
        page.looks.pick(Some("waveform"), "");
        for i in 0..3000 {
            page.looks.css(&format!("none{i}"));
            settle(&page.looks);
            if i % 50 == 0 {
                page.looks.pick(Some("waveform"), "");
            }
        }
        assert_eq!((page.looks.missing(), page.looks.remembered()), (MAX_MISSING, 1));
        let _hanging = page.looks.hang();
        page.looks.pass(Duration::from_secs(1));
        assert_eq!(page.looks.css("mine").0, RED);
        assert_eq!(page.looks.pick(Some("waveform"), "").map(|(id, _)| id), Some("builtin:waveform".into()), "the one in use is kept");
    }

    #[test]
    fn after_reload_a_changed_file_counts_at_the_first_look() {
        let page = Page::new("reload-first", &[("mine.css", RED), ("part.css", RED)]);
        page.css("mine");
        page.css("part");
        page.write("part.css", GREEN);
        page.looks.pass(Duration::from_secs(3));
        page.looks.reload();
        settle(&page.looks);
        // a page asks for an imported file once per version
        page.looks.css("part");
        settle(&page.looks);
        assert_eq!(page.looks.css("part").0, GREEN);
    }

    /// The version a page is told once the folder has nothing more to do.
    fn told(page: &Page) -> Option<(String, u64)> {
        page.looks.pick(None, "mine");
        settle(&page.looks);
        page.looks.pick(None, "mine")
    }

    #[test]
    fn a_page_that_is_told_of_a_reload_gets_all_new_texts_at_once() {
        let page = Page::new("reload-many", &[("mine.css", RED), ("a.css", RED), ("b.css", RED)]);
        for id in ["mine", "a", "b", "later"] {
            page.css(id);
        }
        let before = told(&page);
        for name in ["a.css", "b.css", "later.css"] {
            page.write(name, GREEN);
        }
        page.looks.pass(Duration::from_secs(3));
        page.looks.reload();
        let start = Instant::now();
        while page.looks.pick(None, "mine") == before {
            assert!(start.elapsed() < Duration::from_secs(30), "no new version");
            std::thread::sleep(Duration::from_millis(1));
        }
        // the worker is busy with whatever comes first, as when a page asks for several files at once
        let _hanging = page.looks.hang();
        page.looks.pass(Duration::from_secs(1));
        assert_eq!(["a", "b", "later"].map(|id| page.looks.css(id).0), [GREEN, GREEN, GREEN].map(String::from));
    }

    #[test]
    fn a_file_saved_just_before_reload_makes_another_version_once_it_counts() {
        let page = Page::new("reload-fresh", &[("mine.css", RED), ("part.css", RED)]);
        page.css("mine");
        page.css("part");
        page.write("part.css", GREEN);
        page.looks.pass(Duration::from_secs(1));
        let before = told(&page);
        page.looks.reload();
        settle(&page.looks);
        let reloaded = told(&page);
        assert_ne!(reloaded, before);
        assert_eq!(page.looks.state().known["part"].good.as_deref(), Some(RED), "it may still be half saved");

        // nobody asks for the file, only for the theme
        page.looks.pass(Duration::from_secs(2));
        let after = told(&page);
        settle(&page.looks);
        let after = told(&page).or(after);
        assert_ne!(after, reloaded, "the page has to ask for the imported file again");
        assert_eq!(page.looks.css("part").0, GREEN);
        for _ in 0..5 {
            page.looks.pass(Duration::from_secs(1));
            assert_eq!(told(&page), after);
        }
    }

    #[test]
    fn a_file_dated_ahead_counts_two_seconds_after_the_reload() {
        let page = Page::new("reload-ahead", &[("mine.css", RED), ("part.css", RED)]);
        page.css("mine");
        page.css("part");
        page.write("part.css", GREEN);
        let file = fs::File::options().write(true).open(page.folder.0.join("part.css")).unwrap();
        file.set_modified(SystemTime::now() + page.looks.ahead() + Duration::from_secs(86400)).unwrap();
        page.looks.reload();
        settle(&page.looks);
        let reloaded = told(&page);
        page.looks.pass(Duration::from_secs(2));
        told(&page);
        assert_ne!(told(&page), reloaded);
        assert_eq!(page.looks.css("part").0, GREEN);
    }

    #[test]
    fn a_reload_that_changes_nothing_makes_one_new_version() {
        let page = Page::new("reload-nothing", &[("mine.css", RED), ("broken.css", RED), ("gone.css", RED)]);
        for id in ["mine", "broken", "gone"] {
            page.css(id);
        }
        page.write("broken.css", BROKEN);
        fs::remove_file(page.folder.0.join("gone.css")).unwrap();
        page.looks.pass(Duration::from_secs(3));
        let before = told(&page);
        page.looks.reload();
        settle(&page.looks);
        let reloaded = told(&page);
        assert_ne!(reloaded, before, "pictures and fonts are not watched");
        for _ in 0..5 {
            page.looks.pass(Duration::from_secs(1));
            assert_eq!(told(&page), reloaded);
        }
        assert_eq!(["mine", "broken", "gone"].map(|id| page.css(id)), [RED, RED, RED].map(String::from));
    }

    #[test]
    fn reloads_in_a_row_leave_one_waiting() {
        let page = Page::new("reload-often", &[("mine.css", RED)]);
        page.css("mine");
        let before = told(&page);
        let hanging = page.looks.hang();
        for _ in 0..5 {
            page.looks.reload();
        }
        assert_eq!(page.looks.jobs(), 2, "one is running and one waits");
        drop(hanging);
        settle(&page.looks);
        let after = told(&page);
        assert_ne!(after, before);
        page.looks.pass(Duration::from_secs(5));
        assert_eq!(told(&page), after);
    }

    #[test]
    fn a_reload_of_a_folder_that_hangs_changes_nothing_yet() {
        let page = Page::new("reload-hangs", &[("mine.css", RED)]);
        page.css("mine");
        let before = told(&page);
        page.write("mine.css", GREEN);
        page.looks.pass(Duration::from_secs(3));
        let hanging = page.looks.hang();
        let start = Instant::now();
        page.looks.reload();
        for _ in 0..30 {
            page.looks.pass(Duration::from_secs(1));
            assert_eq!((page.looks.pick(None, "mine"), page.looks.css("mine").0), (before.clone(), RED.into()));
        }
        assert!(start.elapsed() < Duration::from_secs(1), "{:?}", start.elapsed());
        drop(hanging);
        settle(&page.looks);
        assert_ne!(told(&page), before);
        assert_eq!(page.looks.css("mine").0, GREEN);
    }

    #[test]
    fn a_file_that_is_being_written_at_a_reload_is_not_taken_right_after_it() {
        let page = Page::new("reload-half", &[("mine.css", RED)]);
        page.css("mine");
        page.looks.pass(Duration::from_secs(1));
        page.write("mine.css", "");
        page.looks.reload();
        settle(&page.looks);
        page.looks.css("mine");
        settle(&page.looks);
        assert_eq!(page.looks.css("mine").0, RED, "both looks came at the same moment");
        page.write("mine.css", GREEN);
        assert_eq!((page.css("mine"), page.css("mine")), (RED.into(), GREEN.into()));
    }

    #[test]
    fn a_panic_costs_only_its_own_job() {
        let page = Page::new("panic", &[("mine.css", RED), ("a.png", "a picture")]);
        page.css("mine");
        page.write("mine.css", GREEN);
        page.looks.panics.store(true, std::sync::atomic::Ordering::Relaxed);
        let hanging = page.looks.hang();
        let start = Instant::now();
        let waiting: Vec<_> = (0..3).map(|_| page.looks.clone()).map(|looks| std::thread::spawn(move || looks.file("a.png"))).collect();
        while page.looks.jobs() < 3 {
            std::thread::sleep(Duration::from_millis(1));
        }
        drop(hanging);
        let answers: Vec<_> = waiting.into_iter().map(|answer| answer.join().unwrap()).collect();
        assert_eq!(answers.iter().filter(|answer| answer.is_some()).count(), 2);
        assert!(start.elapsed() < FILE_PATIENCE, "{:?}", start.elapsed());
        assert_eq!((page.css("mine"), page.css("mine")), (RED.into(), GREEN.into()));
    }

    #[test]
    fn an_import_from_elsewhere_keeps_the_last_good_version() {
        const OUTSIDE: &str = "@import url(\"https://fonts.example/css\");\n.card { color: blue; }";
        let page = Page::new("import", &[("mine.css", RED), ("other.css", OUTSIDE)]);
        let good = page.ask("mine");
        page.write("mine.css", OUTSIDE);
        assert_eq!([(); 3].map(|()| page.ask("mine")), [(); 3].map(|()| good.clone()));
        assert_eq!(page.css("other"), WAVEFORM);
        let fault = "line 1: a theme cannot @import from another address";
        assert_eq!(page.listed(), pairs(&[("mine", fault), ("other", fault)]));
    }

    #[test]
    fn reload_makes_another_version() {
        let page = Page::new("reload", &[("mine.css", RED)]);
        let before = page.ask("mine");
        page.write("new.css", GREEN);
        page.looks.reload();
        settle(&page.looks);
        assert_eq!(page.looks.listed().unwrap().len(), 2);
        let after = page.ask("mine");
        assert!(after.0 == RED && after.1 != before.1, "its fonts and pictures are to be loaded again");
        assert_eq!(page.ask("mine"), after);
    }
}
