//! The themes folder while the app runs. All that happens in it after the start happens on one thread of its
//! own: the folder can lie on a network that does not answer.

use std::io::ErrorKind;
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::fsx;
use crate::theme::files::{self, discover, find, themes_dir, Found, Watch, FLOOD};
use crate::theme::read::{flood, glass, Design, FLOOD_TEXT, GLASS_TEXT};
use crate::theme::reader::Problem;

enum Job {
    /// The theme `chosen` is read even if the folder has more files than are listed.
    Read { dir: PathBuf, chosen: String },
    Watch { dir: PathBuf, id: String, known: Option<Found> },
    Look(Instant),
    /// Without an id, the built-in design `chosen`. It comes back with the answer.
    Copy { dir: PathBuf, id: Option<String>, chosen: String },
    Create(PathBuf),
}

pub enum News {
    /// With the id of the chosen theme if it has no file. One that cannot be seen may still be there.
    Read(Vec<(String, Found)>, Option<String>),
    /// There is another version of the theme with this id.
    Looked(Option<(String, Result<Arc<Design>, Problem>)>),
    /// `chosen` was the choice when it was asked for.
    Copied { chosen: String, copy: Result<(String, Arc<Design>), String> },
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
    /// The first search has not ended. Clicks are carried out after it.
    is_starting: bool,
    /// The theme that had no file when the folder was read last.
    gone: Option<String>,
    is_looking: bool,
    /// With something that was clicked.
    is_busy: bool,
}

impl Themes {
    pub fn new(dir: PathBuf) -> Self {
        Self { dir, found: Vec::new(), own: None, worker: None, watched: None, looked: None, is_starting: false, gone: None, is_looking: false, is_busy: false }
    }

    /// With all that is in the folder, if it answers soon.
    pub fn load(chosen: &str) -> Self {
        Self::load_from(themes_dir(), chosen, Duration::from_secs(2))
    }

    pub(super) fn load_from(dir: PathBuf, chosen: &str, patience: Duration) -> Self {
        let mut themes = Self::new(dir);
        themes.is_starting = themes.send(Job::Read { dir: themes.dir.clone(), chosen: chosen.to_owned() });
        match themes.worker.as_ref().map(|(_, news)| news.recv_timeout(patience)) {
            Some(Ok(News::Read(found, gone))) => (themes.found, themes.gone, themes.is_starting) = (found, gone, false),
            Some(Err(RecvTimeoutError::Timeout)) => log::warn!("the themes folder does not answer"),
            _ => {}
        }
        themes
    }

    pub fn read(&mut self, chosen: &str) -> bool {
        self.start(Job::Read { dir: self.dir.clone(), chosen: chosen.to_owned() })
    }

    /// Of the theme in use.
    pub fn copy(&mut self, chosen: &str) -> bool {
        // Until the first search has ended, the built-in design stands in for the chosen one.
        let id = if self.is_starting { Some(chosen).filter(|id| files::is_valid(id)) } else { self.own() };
        let id = id.map(str::to_owned);
        self.start(Job::Copy { dir: self.dir.clone(), id, chosen: chosen.to_owned() })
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
            // `toml` itself drops what a broken file says twice, in thousands of steps inside each other.
            match std::thread::Builder::new().name("themes-folder".into()).stack_size(16 << 20).spawn(work) {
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
                (self.worker, self.watched) = (None, None);
                (self.is_starting, self.is_looking, self.is_busy) = (false, false, false);
                return None;
            }
        };
        if let News::Read(_, gone) = &news {
            self.gone.clone_from(gone);
        }
        match news {
            News::Looked(_) => self.is_looking = false,
            News::Read(..) if self.is_starting => self.is_starting = false,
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
        // An answer that is still under way can bring something else than what is known now.
        let is_waiting = self.is_starting || self.is_busy || self.is_looking;
        if !is_waiting && self.watched.as_ref().is_none_or(|(dir, other)| *dir != self.dir || other != id) {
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

    pub fn lacks(&self, id: &str) -> bool {
        self.gone.as_deref() == Some(id) && self.own() != Some(id) && !self.found.iter().any(|(other, _)| other == id)
    }

    pub fn problems(&self) -> impl Iterator<Item = (&str, &str)> {
        self.found.iter().filter_map(|(id, found)| match found {
            Found::Design(_) => None,
            Found::Problem(why) => Some((id.as_str(), why.as_str())),
        })
    }
}

fn work(jobs: &Receiver<Job>, send: &Sender<News>) {
    let mut watch = None;
    for job in jobs {
        let Some(news) = work_on(job, &mut watch) else { continue };
        let is_nothing = matches!(news, News::Looked(None));
        if send.send(news).is_err() {
            return;
        }
        if !is_nothing {
            crate::wake::wake();
        }
    }
}

fn work_on(job: Job, watch: &mut Option<Watch>) -> Option<News> {
    Some(match job {
        Job::Read { dir, chosen } => {
            let mut found = discover(&dir);
            if files::is_valid(&chosen) && files::path_of(&dir, &chosen).is_file() {
                if let Err(at) = found.binary_search_by(|(id, _)| id.cmp(&chosen)) {
                    let theme = find(&dir, &chosen);
                    found.insert(at, (chosen.clone(), theme));
                }
            }
            if let Some(watch) = watch.as_mut().filter(|watch| watch.dir() == dir) {
                match found.iter().find(|(id, _)| id == watch.id()) {
                    Some((_, theme)) => watch.reread(theme),
                    None => watch.is_gone(),
                }
            }
            let is_gone = files::is_valid(&chosen) && files::path_of(&dir, &chosen).metadata().is_err_and(|error| error.kind() == ErrorKind::NotFound);
            News::Read(found, is_gone.then_some(chosen))
        }
        Job::Watch { dir, id, known } => {
            *watch = Some(Watch::new(&dir, &id, known.as_ref()));
            return None;
        }
        Job::Look(now) => News::Looked(watch.as_mut().and_then(|watch| Some((watch.id().to_owned(), watch.check(now)?)))),
        Job::Copy { dir, id, chosen } => {
            let copy = copy(&dir, id.as_deref(), &chosen, watch.as_ref());
            News::Copied { chosen, copy }
        }
        Job::Create(dir) => News::Created(fsx::create_private_dir(&dir).map_err(|error| error.to_string())),
    })
}

fn copy(dir: &std::path::Path, id: Option<&str>, chosen: &str, watch: Option<&Watch>) -> Result<(String, Arc<Design>), String> {
    let new = match id {
        None if chosen == FLOOD => files::copy(dir, &flood().name, FLOOD_TEXT),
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
        self.is_starting || self.is_looking || self.is_busy
    }

    /// As if it were this late already.
    pub fn look_at(&mut self, now: Instant) {
        self.look(now);
    }

    pub fn come_back(&mut self) {
        (self.worker, self.watched) = (None, None);
        (self.is_starting, self.is_looking, self.is_busy) = (false, false, false);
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

#[cfg(test)]
mod tests {
    use std::fs;
    use std::time::SystemTime;

    use eframe::egui::vec2;

    use super::super::test_app::TestApp;
    use super::super::OPENED;
    use super::*;
    use crate::theme::files::tests::{nested, Folder};
    use crate::theme::files::GLASS;

    const OWN: &str = "format = 2\nname = \"Own\"\n[shape]\ngap = 20\n";

    #[test]
    fn a_click_before_the_folder_has_answered_is_carried_out_later() {
        let folder = Folder::new::<&str>("slow-start", &[]);
        for i in 0..100 {
            fs::write(folder.0.join(format!("t{i:02}.toml")), GLASS_TEXT).unwrap();
        }
        let mut test = TestApp::new(vec2(960.0, 600.0));
        test.app.themes = Themes::load_from(folder.0.clone(), GLASS, Duration::ZERO);
        assert!(test.app.themes.is_waiting() && test.app.themes.found.is_empty());
        assert!(test.app.themes.copy(GLASS), "nobody has clicked before");
        assert!(!test.app.themes.read(GLASS), "one is enough");
        test.wait_for_themes();
        assert_eq!((test.app.cfg.theme.as_str(), test.app.themes.found.len()), ("glass-copy", 101));
        OPENED.with_borrow_mut(std::mem::take);
    }

    #[test]
    fn a_deeply_nested_file_does_not_end_the_app() {
        for head in ["name = \"Old\"\n[colors]\naccent = \"#8ab4f8\"\n", OWN] {
            let deep = nested(80, 79);
            let again = deep.trim_start_matches("[extra]\n");
            // `toml` itself drops the second value of a key, one level inside the other.
            let folder = Folder::new("deep", &[("deep.toml", format!("{head}{deep}")), ("twice.toml", format!("{head}{deep}{again}")), ("own.toml", OWN.into())]);
            let mut themes = Themes::load_from(folder.0.clone(), "deep", Duration::from_secs(60));
            for round in 0..3 {
                assert_eq!(themes.problems().map(|(id, _)| id).collect::<Vec<_>>(), ["deep", "twice"]);
                assert!(themes.problems().all(|(_, why)| why.contains("nested too deeply")));
                assert_eq!(themes.usable().len(), 1);
                assert!(if round == 0 { themes.read("deep") } else { themes.copy("deep") });
                match themes.worker.as_ref().unwrap().1.recv_timeout(Duration::from_secs(60)).unwrap() {
                    News::Read(found, _) => themes.found = found,
                    News::Copied { copy, .. } => assert!(copy.is_ok(), "the built-in design is in use"),
                    _ => panic!("nobody asked for this"),
                }
                themes.is_busy = false;
            }
        }
    }

    #[test]
    fn a_copy_at_a_slow_start_is_one_of_the_chosen_theme() {
        for (chosen, copy) in [("own", "own-copy"), (GLASS, "glass-copy")] {
            let folder = Folder::new("slow-copy", &[("own.toml", OWN)]);
            for i in 0..99 {
                fs::write(folder.0.join(format!("t{i:02}.toml")), GLASS_TEXT).unwrap();
            }
            let mut test = TestApp::new(vec2(960.0, 600.0));
            test.app.cfg.theme = chosen.into();
            test.app.themes = Themes::load_from(folder.0.clone(), chosen, Duration::ZERO);
            assert!(test.app.themes.found.is_empty() && test.app.themes.copy(chosen));
            test.wait_for_themes();
            assert_eq!(test.app.cfg.theme, copy);
            assert_eq!(test.app.design, find_design(&folder, copy));
        }
        OPENED.with_borrow_mut(std::mem::take);
    }

    #[track_caller]
    fn find_design(folder: &Folder, id: &str) -> Arc<Design> {
        match find(&folder.0, id) {
            Found::Design(design) => design,
            Found::Problem(why) => panic!("{id}: {why}"),
        }
    }

    #[test]
    fn a_pick_made_during_a_copy_stays() {
        for (pick, stays) in [("two", "two"), (GLASS, GLASS), ("own", "own-copy")] {
            let folder = Folder::new("pick-during-copy", &[("own.toml", OWN), ("two.toml", OWN)]);
            let mut test = TestApp::new(vec2(960.0, 600.0));
            test.app.themes = Themes::new(folder.0.clone());
            test.app.themes.found = discover(&folder.0);
            test.app.cfg.theme = "own".into();
            let mut worker = ByHand::new(&mut test.app.themes);
            test.app.follow_chosen_theme(&test.ctx);
            assert!(test.app.themes.copy("own"));
            test.app.cfg.theme = pick.into();
            test.app.follow_chosen_theme(&test.ctx);
            while worker.work() {}
            test.app.follow_chosen_theme(&test.ctx);
            assert_eq!(test.app.cfg.theme, stays);
            assert_eq!(test.app.toast.as_ref().unwrap().0, "Copied to own-copy.toml");
            assert!(test.app.themes.usable().iter().any(|(id, _)| *id == "own-copy"), "it can be picked");
        }
        OPENED.with_borrow_mut(std::mem::take);
    }

    /// The worker, one job at a time.
    struct ByHand {
        jobs: Receiver<Job>,
        send: Sender<News>,
        watch: Option<Watch>,
    }

    impl ByHand {
        fn new(themes: &mut Themes) -> Self {
            let (jobs, new_jobs) = channel();
            let (send, news) = channel();
            themes.worker = Some((jobs, news));
            Self { jobs: new_jobs, send, watch: None }
        }

        fn work(&mut self) -> bool {
            let Ok(job) = self.jobs.try_recv() else { return false };
            if let Some(news) = work_on(job, &mut self.watch) {
                self.send.send(news).unwrap();
            }
            true
        }
    }

    fn save(file: &std::path::Path, text: &str, time: u64) {
        fs::write(file, text).unwrap();
        let time = SystemTime::UNIX_EPOCH + Duration::from_secs(time);
        fs::File::options().write(true).open(file).unwrap().set_modified(time).unwrap();
    }

    #[test]
    fn a_theme_picked_again_during_a_look_does_not_keep_what_that_look_brings() {
        let folder = Folder::new("picked-again", &[("own.toml", OWN)]);
        let file = folder.0.join("own.toml");
        let mut test = TestApp::new(vec2(960.0, 600.0));
        test.app.themes = Themes::new(folder.0.clone());
        test.app.themes.found = discover(&folder.0);
        let mut worker = ByHand::new(&mut test.app.themes);
        let mut now = Instant::now() + Duration::from_secs(3600);
        let draw = |test: &mut TestApp, theme: &str| {
            test.app.cfg.theme = theme.into();
            test.app.follow_chosen_theme(&test.ctx);
        };
        let mut look = |test: &mut TestApp| {
            now += Watch::EVERY;
            test.app.themes.look_at(now);
        };
        draw(&mut test, "own");
        while worker.work() {}
        draw(&mut test, "own");
        save(&file, &OWN.replace("20", "40"), 1);
        look(&mut test);
        while worker.work() {}
        draw(&mut test, "own");

        look(&mut test);
        draw(&mut test, GLASS);
        draw(&mut test, "own");
        assert!(worker.work());
        save(&file, OWN, 2);
        while worker.work() {}
        for _ in 0..4 {
            draw(&mut test, "own");
            look(&mut test);
            while worker.work() {}
        }
        draw(&mut test, "own");
        assert_eq!(test.app.design.shape.gap, 20.0);
    }

    /// Saves, moves, clicks and answers in any order. In the end the app draws and lists what is in the file.
    #[test]
    fn the_app_follows_the_file_in_any_order_of_events() {
        const ORDERS: u64 = 3000;
        let folder = Folder::new::<&str>("orders", &[]);
        let file = folder.0.join("own.toml");
        let mut test = TestApp::new(vec2(960.0, 600.0));
        for order in 0..ORDERS {
            let mut state = order.wrapping_mul(0x9e37_79b9_7f4a_7c15) + 1;
            let mut any = |below: usize| {
                // xorshift
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                (state >> 32) as usize % below
            };
            for old in fs::read_dir(&folder.0).unwrap().flatten() {
                fs::remove_file(old.path()).unwrap();
            }
            // Each version has a time of its own and keeps it when it comes back.
            let mut versions = vec![OWN.to_owned()];
            let put = |versions: &[String], at: usize| save(&file, &versions[at], at as u64 + 1);
            put(&versions, 0);
            let mut now = Instant::now() + Duration::from_secs(3600);
            test.app.themes = Themes::new(folder.0.clone());
            test.app.themes.found = discover(&folder.0);
            test.app.cfg.theme = "own".into();
            let mut worker = ByHand::new(&mut test.app.themes);
            let mut steps = Vec::new();
            for _ in 0..4 + any(28) {
                let step = match any(16) {
                    0 | 1 => {
                        versions.push(OWN.replace("20", ["20", "30", "40", "99"][any(4)]));
                        put(&versions, versions.len() - 1);
                        format!("save {}", versions.last().unwrap().lines().last().unwrap())
                    }
                    2 => {
                        let at = any(versions.len());
                        put(&versions, at);
                        format!("bring back version {at}: {}", versions[at].lines().last().unwrap())
                    }
                    3 => format!("remove: {}", fs::remove_file(&file).is_ok()),
                    4 => format!("reload: {}", test.app.themes.read(&test.app.cfg.theme.clone())),
                    5 if any(4) == 0 => format!("copy: {}", test.app.themes.copy(&test.app.cfg.theme.clone())),
                    5 | 6 => {
                        test.app.cfg.theme = ["own", GLASS][any(2)].into();
                        format!("pick {}", test.app.cfg.theme)
                    }
                    7 | 8 => {
                        now += Watch::EVERY;
                        test.app.themes.look_at(now);
                        "look".into()
                    }
                    9..=11 => {
                        test.app.follow_chosen_theme(&test.ctx);
                        "draw".into()
                    }
                    _ => format!("work: {}", worker.work()),
                };
                steps.push(step);
            }
            for _ in 0..5 {
                test.app.follow_chosen_theme(&test.ctx);
                while worker.work() {}
                test.app.follow_chosen_theme(&test.ctx);
                now += Watch::EVERY;
                test.app.themes.look_at(now);
                while worker.work() {}
            }
            test.app.follow_chosen_theme(&test.ctx);
            OPENED.with_borrow_mut(std::mem::take);

            let chosen = test.app.cfg.theme.clone();
            if !files::path_of(&folder.0, &chosen).exists() {
                continue;
            }
            let listed = test.app.themes.found.iter().find(|(id, _)| *id == chosen).map(|(_, found)| found);
            let say = |found: &Found| match found {
                Found::Design(design) => format!("gap {}", design.shape.gap),
                Found::Problem(why) => why.clone(),
            };
            let there = find(&folder.0, &chosen);
            assert_eq!(listed.map(say), Some(say(&there)), "what is listed after order {order}: {steps:#?}");
            if let Found::Design(there) = there {
                assert_eq!(test.app.design.shape.gap, there.shape.gap, "what is drawn after order {order}: {steps:#?}");
                assert_eq!(test.app.design, there);
            }
        }
    }
}
