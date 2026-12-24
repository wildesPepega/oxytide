//! The themes folder while the app runs. All that happens in it after the start happens on one thread of its
//! own: the folder can lie on a network that does not answer.

use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::fsx;
use crate::theme::files::{self, discover, find, themes_dir, Found, Watch};
use crate::theme::read::{glass, Design, GLASS_TEXT};
use crate::theme::reader::Problem;

enum Job {
    /// The theme `chosen` is read even if the folder has more files than are listed.
    Read { dir: PathBuf, chosen: String },
    Watch { dir: PathBuf, id: String, known: Option<Found> },
    Look(Instant),
    /// Without an id, the built-in design.
    Copy { dir: PathBuf, id: Option<String> },
    Create(PathBuf),
}

pub enum News {
    Read(Vec<(String, Found)>),
    /// There is another version of the theme with this id.
    Looked(Option<(String, Result<Arc<Design>, Problem>)>),
    Copied(Result<(String, Arc<Design>), String>),
    Created(Result<(), String>),
}

pub struct Themes {
    pub dir: PathBuf,
    /// The themes in it, by the ids of their files.
    pub found: Vec<(String, Found)>,
    /// The theme in use, by its id. It stays when its file breaks or goes.
    own: Option<(String, Arc<Design>)>,
    worker: Option<(Sender<Job>, Receiver<News>)>,
    watched: Option<(PathBuf, String)>,
    looked: Option<Instant>,
    is_looking: bool,
    /// With something that was clicked.
    is_busy: bool,
}

impl Themes {
    pub fn new(dir: PathBuf) -> Self {
        Self { dir, found: Vec::new(), own: None, worker: None, watched: None, looked: None, is_looking: false, is_busy: false }
    }

    /// With all that is in the folder, if it answers soon.
    pub fn load(chosen: &str) -> Self {
        const PATIENCE: Duration = Duration::from_secs(2);
        let mut themes = Self::new(themes_dir());
        themes.read(chosen);
        match themes.worker.as_ref().map(|(_, news)| news.recv_timeout(PATIENCE)) {
            Some(Ok(News::Read(found))) => (themes.found, themes.is_busy) = (found, false),
            Some(Err(RecvTimeoutError::Timeout)) => log::warn!("the themes folder does not answer"),
            _ => {}
        }
        themes
    }

    pub fn read(&mut self, chosen: &str) -> bool {
        self.start(Job::Read { dir: self.dir.clone(), chosen: chosen.to_owned() })
    }

    /// Of the theme in use.
    pub fn copy(&mut self) -> bool {
        let id = self.own.as_ref().map(|(id, _)| id.clone());
        self.start(Job::Copy { dir: self.dir.clone(), id })
    }

    pub fn create_folder(&mut self) -> bool {
        self.start(Job::Create(self.dir.clone()))
    }

    /// One at a time: clicks do not pile up before a folder that does not answer. False if one is still waiting.
    fn start(&mut self, job: Job) -> bool {
        if self.is_busy {
            return false;
        }
        self.is_busy = self.send(job);
        true
    }

    fn send(&mut self, job: Job) -> bool {
        if self.worker.is_none() {
            let (jobs, new_jobs) = channel();
            let (send, news) = channel();
            let work = move || work(&new_jobs, &send);
            match std::thread::Builder::new().name("themes-folder".into()).spawn(work) {
                Ok(_) => self.worker = Some((jobs, news)),
                Err(error) => log::warn!("themes folder: {error}"),
            }
        }
        self.worker.as_ref().is_some_and(|(jobs, _)| jobs.send(job).is_ok())
    }

    pub fn news(&mut self) -> Option<News> {
        let news = match self.worker.as_ref()?.1.try_recv() {
            Ok(news) => news,
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => {
                (self.worker, self.watched, self.is_looking, self.is_busy) = (None, None, false, false);
                return None;
            }
        };
        match news {
            News::Looked(_) => self.is_looking = false,
            _ => self.is_busy = false,
        }
        Some(news)
    }

    pub fn put(&mut self, id: String, found: Found) {
        match self.found.binary_search_by(|(other, _)| other.cmp(&id)) {
            Ok(at) => self.found[at].1 = found,
            Err(at) => self.found.insert(at, (id, found)),
        }
    }

    /// Looks for a new version of the theme with this id, once a second.
    pub fn watch(&mut self, id: &str, now: Instant) {
        if !files::is_valid(id) {
            self.watched = None;
            return;
        }
        // A search that is still under way can find something else than what is known now.
        if !self.is_busy && self.watched.as_ref().is_none_or(|(dir, other)| *dir != self.dir || other != id) {
            let known = self.found.iter().find(|(other, _)| other == id).map(|(_, found)| found.clone());
            if self.send(Job::Watch { dir: self.dir.clone(), id: id.to_owned(), known }) {
                self.watched = Some((self.dir.clone(), id.to_owned()));
                self.looked = None;
            }
        }
        if self.looked.is_none_or(|last| now.saturating_duration_since(last) >= Watch::EVERY) {
            self.look(now);
        }
    }

    fn look(&mut self, now: Instant) {
        if !self.is_looking && self.send(Job::Look(now)) {
            self.is_looking = true;
            self.looked = Some(now);
        }
    }

    /// The design to draw for the theme with this id.
    pub fn design(&mut self, id: &str) -> Arc<Design> {
        let found = self.found.iter().find_map(|(other, found)| match found {
            Found::Design(design) if other == id => Some(design),
            _ => None,
        });
        match (&self.own, found) {
            (Some((own, design)), Some(new)) if own == id && Arc::ptr_eq(design, new) => {}
            (_, Some(new)) => self.own = Some((id.to_owned(), new.clone())),
            (Some((own, _)), None) if own == id => {}
            _ => self.own = None,
        }
        self.own.as_ref().map_or_else(|| files::choose(id, &self.found), |(_, design)| design.clone())
    }

    /// The id of the theme in use, if it is not the built-in one.
    pub fn own(&self) -> Option<&str> {
        self.own.as_ref().map(|(id, _)| id.as_str())
    }

    /// What can be picked.
    pub fn usable(&self) -> Vec<(&str, &Arc<Design>)> {
        let own = self.own.as_ref().map(|(id, design)| (id.as_str(), design));
        let found = self.found.iter().filter_map(|(id, found)| match found {
            Found::Design(design) => Some((id.as_str(), design)),
            Found::Problem(_) => None,
        });
        let mut usable: Vec<_> = found.filter(|(id, _)| Some(*id) != self.own()).chain(own).collect();
        usable.sort_by_key(|(id, _)| *id);
        usable
    }

    pub fn problems(&self) -> impl Iterator<Item = (&str, &str)> {
        self.found.iter().filter_map(|(id, found)| match found {
            Found::Design(_) => None,
            Found::Problem(why) => Some((id.as_str(), why.as_str())),
        })
    }
}

fn work(jobs: &Receiver<Job>, send: &Sender<News>) {
    let mut watch: Option<Watch> = None;
    for job in jobs {
        let news = match job {
            Job::Read { dir, chosen } => {
                let mut found = discover(&dir);
                if files::is_valid(&chosen) && files::path_of(&dir, &chosen).is_file() {
                    if let Err(at) = found.binary_search_by(|(id, _)| id.cmp(&chosen)) {
                        let theme = find(&dir, &chosen);
                        found.insert(at, (chosen, theme));
                    }
                }
                if let Some(watch) = watch.as_mut().filter(|watch| watch.dir() == dir) {
                    if let Some((_, theme)) = found.iter().find(|(id, _)| id == watch.id()) {
                        watch.reread(theme);
                    }
                }
                News::Read(found)
            }
            Job::Watch { dir, id, known } => {
                watch = Some(Watch::new(&dir, &id, known.as_ref()));
                continue;
            }
            Job::Look(now) => {
                let version = watch.as_mut().and_then(|watch| Some((watch.id().to_owned(), watch.check(now)?)));
                News::Looked(version)
            }
            Job::Copy { dir, id } => News::Copied(copy(&dir, id.as_deref(), watch.as_ref())),
            Job::Create(dir) => News::Created(fsx::create_private_dir(&dir).map_err(|error| error.to_string())),
        };
        let is_nothing = matches!(news, News::Looked(None));
        if send.send(news).is_err() {
            return;
        }
        if !is_nothing {
            crate::wake::wake();
        }
    }
}

fn copy(dir: &std::path::Path, id: Option<&str>, watch: Option<&Watch>) -> Result<(String, Arc<Design>), String> {
    let new = match id {
        None => files::copy(dir, &glass().name, GLASS_TEXT),
        Some(id) => {
            // If the present file is broken or gone, there may be the text of the design that is still drawn.
            let before = || watch.filter(|watch| watch.id() == id).and_then(Watch::good);
            let (name, text) = match files::load(dir, id) {
                Ok((design, text)) => (design.name, text),
                Err(problem) => before().ok_or_else(|| problem.to_string())?,
            };
            files::copy(dir, &name, &text)
        }
    };
    let id = new.map_err(|error| error.to_string())?;
    match find(dir, &id) {
        Found::Design(design) => Ok((id, design)),
        Found::Problem(why) => Err(why),
    }
}

#[cfg(test)]
impl Themes {
    pub fn is_waiting(&self) -> bool {
        self.is_looking || self.is_busy
    }

    /// As if it were this late already.
    pub fn look_at(&mut self, now: Instant) {
        self.look(now);
    }

    pub fn come_back(&mut self) {
        (self.worker, self.watched, self.is_looking, self.is_busy) = (None, None, false, false);
    }

    /// The folder never answers. What the app asks of it can be counted.
    pub fn go_silent(&mut self) -> Box<dyn Fn() -> usize> {
        let (jobs, new_jobs) = channel();
        let (send, news) = channel();
        self.worker = Some((jobs, news));
        Box::new(move || {
            let _keep_open = &send;
            new_jobs.try_iter().count()
        })
    }
}
