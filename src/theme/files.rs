//! The themes folder: which files in it can be used, and which design is in use.

use std::fs::{self, File};
use std::io::{self, Read as _};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use super::old;
use super::read::{flood, glass, read, Design, MAX_BYTES};
use super::reader::{self, Problem, Reader};
use crate::fsx;

pub const MAX_FILES: usize = 100;
/// Letters in a name.
pub(super) const MAX_NAME: usize = 40;
pub const NO_FILE: &str = "there is no such file";
pub(crate) const WRONG_NAME: &str = "the file name may only have small letters, digits, - and _";
/// A file's id has no colon, so the two never clash.
pub const GLASS: &str = "builtin:glass";
pub const FLOOD: &str = "builtin:flood";

#[derive(Clone, Debug)]
pub enum Found {
    Design(Arc<Design>),
    Problem(String),
}

pub fn themes_dir() -> PathBuf {
    dirs::config_dir().unwrap_or_else(std::env::temp_dir).join("oxytide").join("themes")
}

/// All themes in a folder by their ids, which are the file names without `.toml`. A file with another ending
/// that was meant to be this one has its whole name as its id.
pub fn discover(dir: &Path) -> Vec<(String, Found)> {
    let one = |(id, wrong_name): (String, Option<String>)| {
        let found = wrong_name.map_or_else(|| find(dir, &id), Found::Problem);
        (id, found)
    };
    let mut found: Vec<_> = list(dir, ".toml").into_iter().map(one).collect();
    found.sort_by(|(a, _), (b, _)| a.cmp(b));
    found
}

/// The files with this ending by their ids, at most [`MAX_FILES`]. One with another ending that was meant to be
/// this one comes with its whole name, and with what is wrong with that.
pub(crate) fn list(dir: &Path, ending: &str) -> Vec<(String, Option<String>)> {
    let Ok(entries) = fs::read_dir(dir) else { return Vec::new() };
    let mut ids: Vec<(bool, String)> = entries
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            let (is_misnamed, id) = match (misnamed(&name, ending), name.strip_suffix(ending)) {
                (Some(_), _) => (true, name),
                (None, Some(id)) if !id.is_empty() => (false, id.to_owned()),
                _ => return None,
            };
            // Links count as what they lead to.
            entry.path().is_file().then_some((is_misnamed, id))
        })
        .collect();
    ids.sort();
    ids.truncate(MAX_FILES);
    let one = |(is_misnamed, id): (bool, String)| {
        let wrong_name = is_misnamed.then(|| right_name(&id, ending));
        (id, wrong_name)
    };
    ids.into_iter().map(one).collect()
}

/// What a file name has before an end that only looks like `ending`. Windows hides the last one of two.
fn misnamed<'a>(name: &'a str, ending: &str) -> Option<&'a str> {
    let small = name.to_ascii_lowercase();
    let end = [format!("{ending}.txt"), ending.repeat(2), ending.to_owned()].into_iter().find(|end| small.ends_with(end.as_str()))?;
    let (start, own_end) = name.split_at(name.len() - end.len());
    (own_end != ending && !start.is_empty()).then_some(start)
}

fn right_name(name: &str, ending: &str) -> String {
    let start = misnamed(name, ending).unwrap_or(name);
    let id = if is_valid(start) { start.to_owned() } else { id_for(&old::clip(start, MAX_NAME)) };
    let id = if id.is_empty() { "my-theme" } else { &id };
    format!("a theme file has to end in \"{ending}\" and nothing else, rename it to \"{id}{ending}\"")
}

/// The theme with this id.
pub fn find(dir: &Path, id: &str) -> Found {
    if let Some(design) = builtin(id) {
        return Found::Design(design.clone());
    }
    match load(dir, id) {
        Ok((design, _)) => Found::Design(Arc::new(design)),
        Err(problem) => Found::Problem(problem.to_string()),
    }
}

pub fn load(dir: &Path, id: &str) -> Result<(Design, String), Problem> {
    if !is_valid(id) {
        return Err(Problem::of_file(WRONG_NAME));
    }
    let text = read_text(&path_of(dir, id), MAX_BYTES).map_err(Problem::of_file)?;
    let mut design = parse(id, &text)?;
    design.fonts.versions = design.fonts.file_names().into_iter().map(|name| Stamp::of(&dir.join(name))).collect();
    Ok((design, text))
}

pub(super) fn parse(id: &str, text: &str) -> Result<Design, Problem> {
    if text.len() > MAX_BYTES {
        return Err(Problem::of_file(too_large(MAX_BYTES)));
    }
    let (file, _) = reader::parse(text)?;
    if file.contains_key("format") {
        return read(text);
    }
    const HINT: &str = "without \"format = 2\" at the top, only the colours count";
    let is_of_a_design = |key: &str| ["format", "main", "detail", "fonts", "shape"].iter().any(|word| key.eq_ignore_ascii_case(word));
    let first = file.keys().filter(|key| is_of_a_design(key.get_ref())).map(|key| key.span().start).min();
    match (old::parse(id, text), first) {
        (colors, None) => colors.map(Design::with_old_colors),
        (Ok(colors), Some(at)) => Ok(Design { warnings: vec![Reader::new(text).problem(at, HINT)], ..Design::with_old_colors(colors) }),
        (Err(problem), Some(_)) => Err(Problem { text: format!("{}; {HINT}", old::clip(&problem.text, 140)), ..problem }),
    }
}

pub fn path_of(dir: &Path, id: &str) -> PathBuf {
    dir.join(format!("{id}.toml"))
}

/// What the name of a file has after its `id`.
pub fn ending(id: &str, of: &'static str) -> &'static str {
    if misnamed(id, of).is_some() { "" } else { of }
}

pub fn is_valid(id: &str) -> bool {
    let allowed = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_';
    !id.is_empty() && id.len() <= MAX_NAME && id.chars().all(allowed)
}

fn too_large(max: usize) -> String {
    format!("the file is larger than {} KB", max / 1024)
}

pub(crate) fn read_text(path: &Path, max: usize) -> Result<String, String> {
    let file = fs::metadata(path).map_err(|error| error.to_string())?;
    // Opening a pipe can wait forever.
    if !file.is_file() {
        return Err("it is not a file".to_owned());
    }
    if file.len() > max as u64 {
        return Err(too_large(max));
    }
    let mut text = String::new();
    let file = File::open(path).map_err(|error| error.to_string())?;
    // It can have grown since.
    file.take(max as u64 + 1).read_to_string(&mut text).map_err(|error| error.to_string())?;
    if text.len() > max { Err(too_large(max)) } else { Ok(text) }
}

/// Where a file is, and as much of it as can be seen without reading it.
#[derive(Clone, PartialEq, Debug)]
pub struct Stamp {
    /// What a link leads to. In a Nix store all files have the same time, and often the same size.
    place: PathBuf,
    changed: Option<SystemTime>,
    size: u64,
}

impl Stamp {
    pub(crate) fn of(path: &Path) -> Option<Self> {
        let place = path.canonicalize().ok()?;
        let file = fs::metadata(&place).ok().filter(fs::Metadata::is_file)?;
        Some(Self { place, changed: file.modified().ok(), size: file.len() })
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Watched {
    path: PathBuf,
    /// The version in use, if that is known.
    seen: Option<Stamp>,
    last: Option<Stamp>,
}

impl Watched {
    pub(crate) fn new(path: PathBuf, seen: Option<Stamp>) -> Self {
        Self { path, last: seen.clone(), seen }
    }

    /// Whether there is another version, and it was already there at the last check: some editors write in
    /// two steps. A file that is gone changes nothing.
    pub(crate) fn has_changed(&mut self) -> bool {
        let now = Stamp::of(&self.path);
        let has_changed = now.is_some() && now == self.last && now != self.seen;
        if has_changed {
            self.seen.clone_from(&now);
        }
        self.last = now;
        has_changed
    }

    pub(crate) fn is_gone(&self) -> bool {
        self.last.is_none()
    }

    /// Looks at the file. Whether there is another version than the one in use, which this does not replace.
    pub(crate) fn is_other(&mut self) -> bool {
        self.last = Stamp::of(&self.path);
        self.last.is_some() && self.last != self.seen
    }

    /// Whether the version of the last check was as old as this at the time `now`.
    pub(crate) fn is_older_than(&self, age: Duration, now: SystemTime) -> bool {
        let changed = self.last.as_ref().and_then(|last| last.changed);
        changed.and_then(|changed| now.duration_since(changed).ok()).is_some_and(|old| old >= age)
    }

    /// What `read` makes of the version of the last check, which is then the one in use. `None` if the file has
    /// changed since: then that has to be there at two checks as well.
    pub(crate) fn read<T>(&mut self, read: impl FnOnce(&Path) -> T) -> Option<T> {
        let made = read(&self.path);
        let now = Stamp::of(&self.path);
        let is_same = now == self.last;
        self.seen = now.clone().filter(|_| is_same);
        self.last = now;
        is_same.then_some(made)
    }

    /// The version in use counts as another one at the next check.
    pub(crate) fn forget(&mut self) {
        self.seen = None;
    }
}

/// The theme in use, looked at once a second for a new version of its file or its fonts.
#[derive(Debug)]
pub struct Watch {
    dir: PathBuf,
    id: String,
    file: Watched,
    fonts: Vec<Watched>,
    /// The last version that can be used.
    design: Option<Arc<Design>>,
    text: Option<String>,
    /// Why the present version cannot be used.
    problem: Option<String>,
    next: Option<Instant>,
}

impl Watch {
    pub const EVERY: Duration = Duration::from_secs(1);

    /// `known` is what the search in the folder has found, which can be long ago.
    pub fn new(dir: &Path, id: &str, known: Option<&Found>) -> Self {
        let file = Watched { path: path_of(dir, id), seen: None, last: None };
        let mut watch = Self { dir: dir.to_owned(), id: id.to_owned(), file, fonts: Vec::new(), design: None, text: None, problem: None, next: None };
        if let Some(known) = known {
            watch.compare_with(known);
        }
        // The first check says what is wrong with it.
        if watch.problem.is_some() {
            watch.file.seen = None;
        }
        watch
    }

    /// Another search has found this. A broken version is still to be reported if no check has done so.
    pub fn reread(&mut self, found: &Found) {
        let reported = self.file.seen.clone();
        self.compare_with(found);
        if self.problem.is_some() && self.file.seen != reported {
            self.file.seen = None;
        }
    }

    /// Another search has not found it. If it comes back, that is to be reported, even with its old time.
    pub fn is_gone(&mut self) {
        self.file.seen = None;
        self.problem = Some(NO_FILE.to_owned());
    }

    /// From now on, a version is another one if it differs from `known`.
    fn compare_with(&mut self, known: &Found) {
        let now = Stamp::of(&self.file.path);
        let now_there = load(&self.dir, &self.id);
        let is_known = match (&now_there, known) {
            (Ok((design, _)), Found::Design(known)) => *design == **known,
            (Err(problem), Found::Problem(known)) => problem.to_string() == *known,
            _ => false,
        };
        (self.file.seen, self.file.last) = if is_known { (now.clone(), now) } else { (None, None) };
        match known {
            Found::Design(design) => {
                (self.design, self.problem) = (Some(design.clone()), None);
                self.text = now_there.ok().filter(|_| is_known).map(|(_, text)| text);
            }
            Found::Problem(why) => self.problem = Some(why.clone()),
        }
        self.watch_fonts();
    }

    fn watch_fonts(&mut self) {
        let fonts = self.design.iter().map(|design| &design.fonts);
        let files = fonts.flat_map(|fonts| fonts.file_names().into_iter().zip(&fonts.versions));
        self.fonts = files.map(|(name, seen)| Watched::new(self.dir.join(name), seen.clone())).collect();
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    /// The name and the text of the last version that could be used.
    pub fn good(&self) -> Option<(String, String)> {
        Some((self.design.as_ref()?.name.clone(), self.text.clone()?))
    }

    /// Another version of the theme or of its fonts, once.
    pub fn check(&mut self, now: Instant) -> Option<Result<Arc<Design>, Problem>> {
        if self.next.is_some_and(|next| now < next) {
            return None;
        }
        self.next = Some(now + Self::EVERY);
        let has_new_fonts = self.fonts.iter_mut().map(Watched::has_changed).filter(|is_new| *is_new).count() > 0;
        if !self.file.has_changed() {
            // While the file is broken, its problem stays. Repairing it loads the fonts again.
            return self.design.as_mut().filter(|_| has_new_fonts && self.problem.is_none()).map(|design| {
                let mut new = Design::clone(design);
                new.fonts.versions = self.fonts.iter().map(|font| font.seen.clone()).collect();
                *design = Arc::new(new);
                Ok(design.clone())
            });
        }
        match load(&self.dir, &self.id) {
            Ok((design, text)) => {
                self.text = Some(text);
                let is_known = self.problem.take().is_none() && self.design.as_deref() == Some(&design);
                if is_known && !has_new_fonts {
                    return None;
                }
                let design = Arc::new(design);
                self.design = Some(design.clone());
                self.watch_fonts();
                Some(Ok(design))
            }
            Err(problem) => {
                self.problem = Some(problem.to_string());
                Some(Err(problem))
            }
        }
    }
}

/// Writes `text`, the theme `name`, under another name into the folder. The answer is the new id.
pub fn copy(dir: &Path, name: &str, text: &str) -> io::Result<String> {
    write_copy(dir, name, ".toml", |name, id| {
        let text = renamed(text, name).map_err(io::Error::other)?;
        parse(id, &text).map_err(|problem| io::Error::other(problem.to_string()))?;
        Ok(text)
    })
}

/// Writes a copy of the theme `name` under the first name that is free. `text` is told that name and its id.
pub(crate) fn write_copy(dir: &Path, name: &str, ending: &str, text: impl Fn(&str, &str) -> io::Result<String>) -> io::Result<String> {
    // Far more than anyone has, and fewer than would take long.
    const MOST: usize = 1000;
    fsx::create_private_dir(dir)?;
    for number in 1..=MOST {
        let end = if number == 1 { " copy".to_owned() } else { format!(" copy {number}") };
        let name = old::clip(name, MAX_NAME - end.len()) + &end;
        let id = id_for(&name);
        let path = dir.join(format!("{id}{ending}"));
        if fs::symlink_metadata(&path).is_ok() {
            continue;
        }
        match fsx::write_new(&path, text(&name, &id)?.as_bytes()) {
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            written => return written.map(|()| id),
        }
    }
    Err(io::ErrorKind::AlreadyExists.into())
}

fn renamed(text: &str, name: &str) -> Result<String, String> {
    let (file, _) = reader::parse(text).map_err(|problem| problem.to_string())?;
    let old = file.get("name").ok_or("it has no name")?.span();
    Ok(format!("{}{}{}", &text[..old.start], toml::Value::from(name), &text[old.end..]))
}

fn id_for(name: &str) -> String {
    let words = name.split(|c: char| !c.is_ascii_alphanumeric()).filter(|word| !word.is_empty());
    words.map(str::to_ascii_lowercase).collect::<Vec<_>>().join("-")
}

fn builtin(id: &str) -> Option<&'static Arc<Design>> {
    match id {
        GLASS => Some(glass()),
        FLOOD => Some(flood()),
        _ => None,
    }
}

pub fn chosen(id: &str) -> &str {
    if id.is_empty() { FLOOD } else { id }
}

/// The design of the theme with this id. Glass where it cannot be had.
pub fn choose(id: &str, found: &[(String, Found)]) -> Arc<Design> {
    let id = chosen(id);
    let own = found.iter().find_map(|(other, found)| match found {
        Found::Design(design) if other == id => Some(design),
        _ => None,
    });
    own.or_else(|| builtin(id)).unwrap_or_else(|| glass()).clone()
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::theme::read::{Colors, GLASS_TEXT};

    const OLD: &str = "name = \"Mini\"\n[colors]\naccent = \"#8ab4f8\"\n";
    const NEW: &str = "format = 2\nname = \"Whole\"\n[shape]\ngap = 30\n";

    pub struct Folder(pub PathBuf);

    impl Folder {
        pub fn new<T: AsRef<[u8]>>(name: &str, files: &[(&str, T)]) -> Self {
            let dir = std::env::temp_dir().join(format!("oxytide-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            for (file, text) in files {
                fs::write(dir.join(file), text).unwrap();
            }
            Self(dir)
        }

        /// Ids with the name of the design or the problem.
        fn found(&self) -> Vec<(String, Result<String, String>)> {
            let one = |found| match found {
                Found::Design(design) => Ok(design.name.clone()),
                Found::Problem(why) => Err(why),
            };
            discover(&self.0).into_iter().map(|(id, found)| (id, one(found))).collect()
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn ok(id: &str, name: &str) -> (String, Result<String, String>) {
        (id.into(), Ok(name.into()))
    }

    fn problem(id: &str, why: &str) -> (String, Result<String, String>) {
        (id.into(), Err(why.into()))
    }

    #[test]
    fn both_formats_are_found_and_sorted_by_id() {
        let folder = Folder::new("both", &[("whole.toml", NEW), ("b-1.toml", OLD), ("b.toml", OLD), ("notes.txt", "hello")]);
        fs::create_dir(folder.0.join("folder.toml")).unwrap();
        assert_eq!(folder.found(), [ok("b", "Mini"), ok("b-1", "Mini"), ok("whole", "Whole")]);

        let found = discover(&folder.0);
        assert_eq!(*choose("whole", &found), read(NEW).unwrap());
        assert_eq!(*choose("b", &found), Design::with_old_colors(old::parse("b", OLD).unwrap()));
        assert!(matches!(&choose("b", &found).colors, Colors::Glass { fixed: Some(theme), .. } if theme.id == "b"));
    }

    #[test]
    fn broken_files_say_what_is_wrong() {
        let folder = Folder::new("broken", &[
            ("Bad Name.toml", OLD),
            ("cut.toml", "format = 2\nname = \"x\"\n[main\n"),
            ("line.toml", "format = 2\nname = \"x\"\n[shape]\ngap = 99\n"),
            ("old.toml", "name = \"x\"\n[colors]\naccent = \"nope\"\n"),
        ]);
        fs::write(folder.0.join("latin.toml"), b"name = \"\xe4\"").unwrap();
        let found = folder.found();
        assert_eq!(found[0], problem("Bad Name", "the file name may only have small letters, digits, - and _"));
        assert!(matches!(&found[1], (id, Err(why)) if id == "cut" && why.starts_with("line 3: ")), "{:?}", found[1]);
        assert!(matches!(&found[2], (id, Err(why)) if id == "latin" && why.contains("UTF-8")), "{:?}", found[2]);
        assert_eq!(found[3], problem("line", "line 4: \"gap\" must be a number from 0 to 64"));
        assert_eq!(found[4], problem("old", "line 3: “nope” is not a colour (write it like #a6e3a1)"));
    }

    /// Braces in braces, with a key of `parts` before each: that many times `parts` levels.
    pub fn nested(parts: usize, braces: usize) -> String {
        format!("[extra]\nq = {}1{}\n", format!("{{{} = ", vec!["a"; parts].join(".")).repeat(braces), "}".repeat(braces))
    }

    #[test]
    fn a_design_without_its_format_is_told_so() {
        const HINT: &str = "without \"format = 2\" at the top, only the colours count";
        let board = include_str!("../../examples/themes/board.toml");
        let below = "name = \"x\"\n[shape]\nformat = 2\ngap = 3\n";
        for text in [board.replace("format = 2\n", ""), board.replace("format = 2\n", "Format = 2\n"), below.into(), format!("Format = 2\n{below}")] {
            let problem = parse("x", &text).unwrap_err().to_string();
            assert!(problem.starts_with("line ") && problem.ends_with(&format!("; {HINT}")), "{problem}\n{text}");
        }
        let long = format!("name = \"x\"\ncolors = \"{}\"\n[fonts]\n", "x".repeat(999));
        let problem = parse("x", &long).unwrap_err();
        assert!(problem.text.chars().count() <= 200 && problem.text.ends_with(HINT), "{problem}");

        for (more, line) in [("[main]\nlayout = \"content\"\n", 4), ("[motion]\n[detail]\n", 5), ("[Shape]\n", 4)] {
            let design = parse("x", &format!("{OLD}{more}")).unwrap();
            assert_eq!(design.warnings, [Problem { line, text: HINT.into() }], "{more}");
        }
        for fine in [OLD.to_owned(), format!("{OLD}[motion]\n"), format!("mood = 3\n{OLD}")] {
            assert_eq!(parse("x", &fine).unwrap().warnings, []);
        }
        assert_eq!(parse("x", "name = \"x\"\n").unwrap_err().to_string(), "line 1: missing field `colors`");
    }

    #[test]
    fn files_with_another_ending_say_how_to_name_them() {
        let names = ["mine.toml.txt", "Other.TOML", "My Own.Toml", "twice.toml.toml", "good.toml", "notes.txt", "old.toml.bak", ".toml", "toml.txt"];
        let folder = Folder::new("endings", &names.map(|name| (name, OLD)));
        fs::create_dir(folder.0.join("folder.TOML")).unwrap();
        let rename = |file: &str, new: &str| problem(file, &format!("a theme file has to end in \".toml\" and nothing else, rename it to \"{new}.toml\""));
        assert_eq!(
            folder.found(),
            [
                rename("My Own.Toml", "my-own"),
                rename("Other.TOML", "other"),
                ok("good", "Mini"),
                rename("mine.toml.txt", "mine"),
                rename("twice.toml.toml", "twice"),
            ]
        );
        assert_eq!(["good", "Bad Name", "mine.toml.txt", "Other.TOML"].map(|id| ending(id, ".toml")), [".toml", ".toml", "", ""]);

        for i in 0..MAX_FILES {
            fs::write(folder.0.join(format!("a{i}.toml.txt")), OLD).unwrap();
        }
        let found = folder.found();
        assert_eq!(found.len(), MAX_FILES);
        assert!(found.contains(&ok("good", "Mini")), "files that can be used go first");
        assert!(found.is_sorted_by(|(a, _), (b, _)| a < b));
    }

    #[test]
    fn a_deeply_nested_file_is_refused() {
        const WHY: &str = "sections and lists are nested too deeply here, 16 levels are allowed";
        let deepest = nested(80, 79);
        let (file, mistakes) = toml::de::DeTable::parse_recoverable(&deepest);
        assert!(mistakes.is_empty(), "`toml` allows it");
        // Dropping it would overflow the stack.
        std::mem::forget(file);
        for head in [OLD, NEW] {
            let line = head.lines().count() + 2;
            // With 81, `toml` finds a mistake as well.
            for (parts, braces) in [(80, 79), (80, 81), (1, 79), (16, 1), (1, 16)] {
                assert_eq!(parse("deep", &format!("{head}{}", nested(parts, braces))).unwrap_err().to_string(), format!("line {line}: {WHY}"), "{parts} {braces}");
            }
            let lists = |count: usize| format!("{head}[extra]\nq = {}1{}", "[".repeat(count), "]".repeat(count));
            let sections = |count: usize| format!("{head}\n[{}]\na = 1", vec!["a"; count].join("."));
            for fits in [nested(15, 1), nested(1, 15)].map(|end| format!("{head}{end}")).into_iter().chain([lists(15), sections(16)]) {
                assert!(parse("deep", &fits).is_ok(), "{fits}");
            }
            for deep in [lists(16), sections(17)] {
                assert_eq!(parse("deep", &deep).unwrap_err().line, line, "{deep}");
            }
        }
    }

    #[test]
    fn a_large_file_is_not_read() {
        let folder = Folder::new("large", &[("edge.toml", &format!("{NEW}#{}", "x".repeat(MAX_BYTES - NEW.len() - 1)))]);
        // Terabytes on paper: reading it would end the test run.
        File::create(folder.0.join("huge.toml")).unwrap().set_len(1 << 40).unwrap();
        assert_eq!(folder.found(), [ok("edge", "Whole"), problem("huge", "the file is larger than 64 KB")]);
    }

    #[cfg(unix)]
    #[test]
    fn a_pipe_does_not_hang_the_search() {
        let folder = Folder::new("pipe", &[("a.toml", OLD)]);
        let made = std::process::Command::new("mkfifo").arg(folder.0.join("b.toml")).status().unwrap();
        assert!(made.success());
        assert_eq!(folder.found(), [ok("a", "Mini")]);
    }

    #[test]
    fn at_most_a_hundred_files_are_read() {
        let folder = Folder::new::<&str>("many", &[]);
        for i in 0..105 {
            fs::write(folder.0.join(format!("t{i:03}.toml")), OLD).unwrap();
        }
        let found = folder.found();
        assert_eq!((found.len(), &found[99]), (100, &ok("t099", "Mini")));
    }

    #[test]
    fn a_missing_folder_has_no_themes() {
        assert!(discover(Path::new("/nowhere/at/all")).is_empty());
    }

    #[test]
    fn no_choice_gives_flood_and_an_unknown_one_glass() {
        let own = Arc::new(read(NEW).unwrap());
        let found = [("own".to_owned(), Found::Design(own.clone())), ("bad".to_owned(), Found::Problem("why".into()))];
        assert!(Arc::ptr_eq(&choose("", &[]), flood()));
        for id in ["gone", "bad", GLASS] {
            assert!(Arc::ptr_eq(&choose(id, &found), glass()), "{id}");
        }
        assert!(Arc::ptr_eq(&choose("own", &found), &own));
    }

    #[test]
    fn the_built_in_designs_are_found_without_a_folder() {
        for (id, design) in [(GLASS, glass()), (FLOOD, flood())] {
            assert!(Arc::ptr_eq(&choose(id, &[]), design), "{id}");
            assert!(matches!(find(Path::new("/nowhere/at/all"), id), Found::Design(found) if Arc::ptr_eq(&found, design)), "{id}");
        }
        assert!(flood().warnings.is_empty(), "{:?}", flood().warnings);
        assert_eq!((flood().name.as_str(), flood().makes_room), ("Flood", true));
    }

    const SECOND: Duration = Duration::from_secs(1);
    const BROKEN: &str = "format = 2\nname = \"Whole\"\n[shape]\ngap = 99\n";
    const WHY: &str = "line 4: \"gap\" must be a number from 0 to 64";

    /// A folder whose theme `used` is in use, looked at once a second.
    struct Used {
        folder: Folder,
        watch: Watch,
        now: Instant,
    }

    impl Used {
        fn new(name: &str, files: &[(&str, &[u8])]) -> Self {
            let folder = Folder::new(name, files);
            let known = find(&folder.0, "used");
            let mut watch = Watch::new(&folder.0, "used", Some(&known));
            let now = Instant::now();
            if let Found::Problem(why) = known {
                assert_eq!(watch.check(now).unwrap().unwrap_err().to_string(), why, "nobody has said it yet");
            }
            for second in 1..3 {
                assert!(watch.check(now + SECOND * second).is_none(), "nothing has changed");
            }
            Self { folder, watch, now: now + SECOND * 2 }
        }

        fn save(&self, file: &str, text: impl AsRef<[u8]>) {
            fs::write(self.folder.0.join(file), text).unwrap();
        }

        /// A second later.
        fn check(&mut self) -> Option<Result<Arc<Design>, String>> {
            self.now += SECOND;
            Some(self.watch.check(self.now)?.map_err(|problem| problem.to_string()))
        }

        #[track_caller]
        fn stays(&mut self) {
            for _ in 0..3 {
                assert_eq!(self.check(), None);
            }
        }

        /// What a file is once it has stayed the same for one more check.
        #[track_caller]
        fn settled(&mut self) -> Result<Arc<Design>, String> {
            assert_eq!(self.check(), None, "it may still be written");
            self.check().expect("nothing has changed")
        }
    }

    #[test]
    fn saving_changes_the_running_theme() {
        let mut used = Used::new("saving", &[("used.toml", NEW.as_bytes())]);
        used.save("used.toml", NEW.replace("30", "8"));
        assert_eq!(used.settled().unwrap().shape.gap, 8.0);
        used.stays();
        used.save("used.toml", OLD);
        assert_eq!(used.settled().unwrap().name, "Mini");
        used.save("used.toml", NEW);
        let early = used.now + SECOND / 2;
        assert!(used.watch.check(early).is_none() && used.watch.check(early).is_none(), "once a second is enough");
        assert_eq!(used.settled().unwrap().shape.gap, 30.0);
    }

    #[test]
    fn a_half_written_file_is_not_a_problem_yet() {
        let mut used = Used::new("half", &[("used.toml", NEW.as_bytes())]);
        for half in ["", "format = 2\nna", "format = 2\nname = \"Wh"] {
            used.save("used.toml", half);
            assert_eq!(used.check(), None, "{half:?}");
        }
        used.save("used.toml", NEW.replace("30", "8"));
        assert_eq!(used.settled().unwrap().shape.gap, 8.0);
    }

    #[test]
    fn a_broken_version_keeps_the_last_good_one_and_says_why_once() {
        let mut used = Used::new("broken-version", &[("used.toml", NEW.as_bytes())]);
        used.save("used.toml", BROKEN);
        assert_eq!(used.settled(), Err(WHY.to_owned()));
        used.stays();
        used.save("used.toml", format!("{BROKEN}# still\n"));
        assert_eq!(used.settled(), Err(WHY.to_owned()), "another version with the same problem");
        used.save("used.toml", NEW);
        assert_eq!(used.settled().unwrap().name, "Whole", "as it was before");
        used.stays();
    }

    #[test]
    fn a_theme_that_was_broken_at_the_start_can_be_repaired() {
        let mut used = Used::new("broken-start", &[("used.toml", BROKEN.as_bytes())]);
        used.save("used.toml", NEW);
        assert_eq!(used.settled().unwrap().name, "Whole");
    }

    #[test]
    fn a_change_between_the_search_and_the_choice_is_seen() {
        let folder = Folder::new("between", &[("used.toml", NEW)]);
        let old = find(&folder.0, "used");
        fs::write(folder.0.join("used.toml"), OLD).unwrap();
        let mut watch = Watch::new(&folder.0, "used", Some(&old));
        let now = Instant::now();
        assert!(watch.check(now).is_none());
        assert_eq!(watch.check(now + SECOND).expect("nothing has changed").unwrap().name, "Mini");
    }

    #[test]
    fn a_font_that_changes_between_the_search_and_the_choice_is_seen() {
        let theme = format!("{NEW}[fonts]\ntext = {{ family = \"a.ttf\" }}\n");
        let folder = Folder::new("font-between", &[("used.toml", theme.as_str()), ("a.ttf", "one")]);
        let old = find(&folder.0, "used");
        fs::write(folder.0.join("a.ttf"), "other").unwrap();
        let mut watch = Watch::new(&folder.0, "used", Some(&old));
        let now = Instant::now();
        assert!(watch.check(now).is_none());
        assert!(watch.check(now + SECOND).is_some_and(|version| version.is_ok()), "nothing has changed");
        assert!((2..5).all(|second| watch.check(now + SECOND * second).is_none()), "once is enough");
    }

    #[test]
    fn the_last_good_text_is_that_of_the_last_good_design() {
        let mut used = Used::new("good-text", &[("used.toml", NEW.as_bytes())]);
        assert_eq!(used.watch.good().unwrap().1, NEW);
        used.save("used.toml", OLD);
        let found = find(&used.folder.0, "used");
        used.save("used.toml", BROKEN);
        used.watch.reread(&found);
        assert_eq!(used.watch.good(), None, "nobody has the text of that design any more");
        used.save("used.toml", OLD);
        used.stays();
        assert_eq!(used.watch.good().unwrap().1, OLD);
    }

    #[test]
    fn a_deleted_theme_stays_until_the_next_start() {
        let mut used = Used::new("deleted", &[("used.toml", NEW.as_bytes())]);
        let path = used.folder.0.join("used.toml");
        fs::remove_file(&path).unwrap();
        used.stays();
        fs::create_dir(&path).unwrap();
        used.stays();
        fs::remove_dir(&path).unwrap();
        used.save("used.toml", OLD);
        assert_eq!(used.settled().unwrap().name, "Mini", "some editors delete a file and write it anew");
    }

    #[test]
    fn a_changed_font_reloads_the_theme() {
        let theme = format!("{NEW}[fonts]\ntext = {{ family = \"a.ttf\" }}\nstrong = {{ family = \"b.ttf\" }}\n");
        let mut used = Used::new("font", &[("used.toml", theme.as_bytes()), ("a.ttf", b"one")]);
        used.save("a.ttf", "other");
        let first = used.settled().unwrap();
        assert_eq!(first.name, "Whole");
        used.stays();
        used.save("b.ttf", "new");
        let second = used.settled().unwrap();
        assert!(!second.fonts.are_known(&first.fonts), "the app loads them again");
        assert_eq!((&second.fonts.text, &second.colors), (&first.fonts.text, &first.colors));
        fs::remove_file(used.folder.0.join("b.ttf")).unwrap();
        used.stays();

        used.save("used.toml", theme.replace("a.ttf", "c.ttf"));
        used.settled().unwrap();
        used.save("a.ttf", "nobody uses it now");
        used.stays();
        used.save("c.ttf", "new");
        used.settled().unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn a_link_to_another_file_of_the_same_time_and_size_is_a_change() {
        let store = Folder::new("store", &[("one", NEW), ("two", &NEW.replace("30", "31"))]);
        for file in ["one", "two"] {
            File::options().write(true).open(store.0.join(file)).unwrap().set_modified(std::time::UNIX_EPOCH + SECOND).unwrap();
        }
        let mut used = Used::new("links", &[("used.toml", b"")]);
        let link = used.folder.0.join("used.toml");
        let mut lead_to = |place: &str| {
            fs::remove_file(&link).unwrap();
            std::os::unix::fs::symlink(store.0.join(place), &link).unwrap();
            used.check().or_else(|| used.check())
        };
        assert_eq!(lead_to("one").expect("nothing has changed").unwrap().shape.gap, 30.0);
        assert_eq!(lead_to("two").expect("nothing has changed").unwrap().shape.gap, 31.0);
        assert_eq!(lead_to("nothing"), None);
    }

    #[test]
    fn a_save_that_begins_while_a_file_is_read_is_noticed() {
        let folder = Folder::new("read-between", &[("a", "one")]);
        let path = folder.0.join("a");
        let mut file = Watched::new(path.clone(), None);
        let read = |path: &Path| fs::read_to_string(path).unwrap();
        assert_eq!((file.has_changed(), file.has_changed()), (false, true));
        assert_eq!(file.read(read), Some("one".to_owned()));
        assert!(!file.has_changed());
        fs::write(&path, "three").unwrap();
        assert_eq!((file.has_changed(), file.has_changed()), (false, true));
        let cut_off = file.read(|path| {
            fs::write(path, "").unwrap();
            read(path)
        });
        assert_eq!(cut_off, None);
        fs::write(&path, "whole again").unwrap();
        assert_eq!((file.has_changed(), file.has_changed()), (false, true));
        assert_eq!(file.read(read), Some("whole again".to_owned()));
        assert_eq!(file.read(|path| fs::remove_file(path).unwrap()), None);
    }

    #[test]
    fn a_huge_version_is_not_read() {
        let mut used = Used::new("huge-version", &[("used.toml", NEW.as_bytes())]);
        File::options().write(true).open(used.folder.0.join("used.toml")).unwrap().set_len(1 << 40).unwrap();
        assert_eq!(used.settled(), Err("the file is larger than 64 KB".to_owned()));
    }

    #[track_caller]
    fn copied(folder: &Path, id: &str) -> Design {
        match discover(folder).into_iter().find(|(other, _)| other == id) {
            Some((_, Found::Design(design))) => Design::clone(&design),
            other => panic!("{id}: {other:?}"),
        }
    }

    #[test]
    fn a_copy_is_the_same_design_under_a_new_name() {
        let folder = Folder::new::<&str>("copy", &[]);
        let dir = folder.0.join("not/there/yet");
        for (id, text) in [("glass-copy", GLASS_TEXT), ("whole-copy", NEW), ("mini-copy", OLD), ("board-copy", include_str!("../../examples/themes/board.toml"))] {
            let before = parse(id, text).unwrap();
            assert_eq!(copy(&dir, &before.name, text).unwrap(), id);
            let copy = copied(&dir, id);
            assert_eq!(copy.name, format!("{} copy", before.name));
            let mut expected = Design { name: copy.name.clone(), ..before };
            if let Colors::Glass { fixed: Some(colors), .. } = &mut expected.colors {
                colors.name.clone_from(&copy.name);
            }
            assert_eq!(copy, expected);
        }
        let text = fs::read_to_string(dir.join("mini-copy.toml")).unwrap();
        assert_eq!(text, OLD.replace("Mini", "Mini copy"), "nothing else is touched");
    }

    #[test]
    fn a_copy_never_overwrites_a_file() {
        let folder = Folder::new("no-overwrite", &[("glass-copy.toml", "mine")]);
        fs::create_dir(folder.0.join("glass-copy-2.toml")).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink("/nowhere", folder.0.join("glass-copy-3.toml")).unwrap();
        #[cfg(not(unix))]
        fs::write(folder.0.join("glass-copy-3.toml"), "mine").unwrap();
        assert_eq!(copy(&folder.0, "Glass", GLASS_TEXT).unwrap(), "glass-copy-4");
        assert_eq!(fs::read_to_string(folder.0.join("glass-copy.toml")).unwrap(), "mine");
        assert_eq!(copied(&folder.0, "glass-copy-4").name, "Glass copy 4", "two themes of one name would look the same");
        assert_eq!(fs::read_dir(&folder.0).unwrap().count(), 4, "nothing else stays behind");
    }

    #[test]
    fn any_name_makes_a_file_name() {
        let names = [
            ("Ünder  the_Sea! ", "nder-the-sea-copy"),
            ("夜", "copy"),
            ("../../etc/x", "etc-x-copy"),
            ("1234567890123456789012345678901234567890", "12345678901234567890123456789012345-copy"),
            ("\\\"'''#", "copy-2"),
        ];
        let folder = Folder::new::<&str>("names", &[]);
        for (name, id) in names {
            let text = format!("name = {}\r\ncolors = {{ accent = \"#8ab4f8\" }}\r\n", toml::Value::from(name));
            assert_eq!(copy(&folder.0, name, &text).unwrap(), id, "{name}");
            let copy = copied(&folder.0, id).name;
            assert!(copy.contains(" copy") && copy.chars().count() <= 40, "{copy}");
        }
    }

    #[test]
    fn a_copy_that_could_not_be_used_is_not_written() {
        let folder = Folder::new("no-copy", &[("file", "")]);
        let full = format!("{NEW}#{}", "x".repeat(MAX_BYTES - NEW.len() - 1));
        assert_eq!(copy(&folder.0, "Whole", &full).unwrap_err().to_string(), "the file is larger than 64 KB");
        assert!(copy(&folder.0, "Whole", BROKEN).is_err());
        assert!(copy(&folder.0.join("file"), "Whole", NEW).is_err(), "that is no folder");
        assert_eq!(fs::read_dir(&folder.0).unwrap().count(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn a_folder_that_cannot_be_written_says_so() {
        use std::os::unix::fs::{symlink, PermissionsExt as _};
        let folder = Folder::new("read-only", &[("a.toml", OLD)]);
        symlink("/nowhere/at/all", folder.0.join("dangling")).unwrap();
        assert!(copy(&folder.0.join("dangling"), "Glass", GLASS_TEXT).is_err());
        let access = |mode| fs::set_permissions(&folder.0, fs::Permissions::from_mode(mode)).unwrap();
        access(0o500);
        let copy = copy(&folder.0, "Glass", GLASS_TEXT);
        access(0o700);
        assert_eq!(copy.unwrap_err().kind(), io::ErrorKind::PermissionDenied);
    }

    #[test]
    fn the_example_themes_have_no_problems_and_no_warnings() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/themes");
        let found = discover(&dir);
        assert_eq!(found.len(), 7);
        for (id, found) in found {
            assert!(matches!(&found, Found::Design(design) if design.warnings.is_empty()), "{id}: {found:?}");
        }
    }
}
