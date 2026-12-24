//! The themes folder: which files in it can be used, and which design is in use.

use std::fs::{self, File};
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use toml::de::DeTable;

use super::old;
use super::read::{glass, read, Design, MAX_BYTES};

const MAX_FILES: usize = 100;
/// A file's id has no colon, so the two never clash.
pub const GLASS: &str = "builtin:glass";

#[derive(Debug)]
pub enum Found {
    Design(Arc<Design>),
    Problem(String),
}

pub fn themes_dir() -> PathBuf {
    dirs::config_dir().unwrap_or_else(std::env::temp_dir).join("oxytide").join("themes")
}

/// All themes in a folder by their ids, which are the file names without `.toml`.
pub fn discover(dir: &Path) -> Vec<(String, Found)> {
    let Ok(entries) = fs::read_dir(dir) else { return Vec::new() };
    let mut files: Vec<(String, PathBuf)> = entries
        .flatten()
        .map(|entry| entry.path())
        // Links count as what they lead to. A pipe is no file: opening one can wait forever.
        .filter(|path| path.extension().is_some_and(|end| end == "toml") && path.is_file())
        .filter_map(|path| Some((path.file_stem()?.to_string_lossy().into_owned(), path)))
        .collect();
    files.sort();
    files.truncate(MAX_FILES);
    let load = |(id, path): (String, PathBuf)| {
        let found = load(&id, &path).map_or_else(Found::Problem, |design| Found::Design(Arc::new(design)));
        (id, found)
    };
    files.into_iter().map(load).collect()
}

fn load(id: &str, path: &Path) -> Result<Design, String> {
    if !is_valid(id) {
        return Err("the file name may only have small letters, digits, - and _".to_owned());
    }
    let text = read_text(path)?;
    let (file, _) = DeTable::parse_recoverable(&text);
    if file.get_ref().contains_key("format") {
        read(&text).map_err(|problem| problem.to_string())
    } else {
        old::parse(id, &text).map(Design::with_old_colors)
    }
}

fn is_valid(id: &str) -> bool {
    let allowed = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_';
    !id.is_empty() && id.len() <= 40 && id.chars().all(allowed)
}

fn read_text(path: &Path) -> Result<String, String> {
    let too_large = || "the file is larger than 64 KB".to_owned();
    let file = File::open(path).map_err(|error| error.to_string())?;
    let size = file.metadata().map_err(|error| error.to_string())?.len();
    if size > MAX_BYTES as u64 {
        return Err(too_large());
    }
    let mut text = String::new();
    // It can have grown since.
    file.take(MAX_BYTES as u64 + 1).read_to_string(&mut text).map_err(|error| error.to_string())?;
    if text.len() > MAX_BYTES { Err(too_large()) } else { Ok(text) }
}

/// The design with this id, or the default.
pub fn choose(id: &str, found: &[(String, Found)]) -> Arc<Design> {
    let own = found.iter().find_map(|(other, found)| match found {
        Found::Design(design) if other == id => Some(design),
        _ => None,
    });
    own.unwrap_or_else(|| glass()).clone()
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::theme::read::Colors;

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
        assert_eq!(found[4], problem("old", "“nope” is not a colour (write it like #a6e3a1)"));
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
    fn no_choice_an_unknown_one_and_glass_give_glass() {
        let own = Arc::new(read(NEW).unwrap());
        let found = [("own".to_owned(), Found::Design(own.clone())), ("bad".to_owned(), Found::Problem("why".into()))];
        for id in ["", "gone", "bad", GLASS] {
            assert!(Arc::ptr_eq(&choose(id, &found), glass()), "{id}");
        }
        assert!(Arc::ptr_eq(&choose("own", &found), &own));
    }

    #[test]
    fn the_example_themes_are_valid() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/themes");
        let found = discover(&dir);
        assert!(found.len() >= 3);
        for (id, found) in found {
            assert!(matches!(found, Found::Design(_)), "{id}: {found:?}");
        }
    }
}
