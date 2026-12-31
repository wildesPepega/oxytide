//! The fonts of a theme: today's, shipped ones, or files in the themes folder.

use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::{self, Read as _};
use std::panic::{self, AssertUnwindSafe};
use std::path::Path;
use std::sync::{Arc, Once};

use eframe::egui::{Context, FontData, FontDefinitions, FontFamily};

use super::files::Stamp;
use super::read::Design;
use super::{font_file, old, shipped_fonts};
use crate::ui;

pub use font_file::WIDEST;

pub(super) const MAX_BYTES: u64 = 5 * 1024 * 1024;
/// How the names of their fonts begin for egui.
const OF_A_THEME: &str = "theme/";

#[derive(Clone, PartialEq, Debug)]
pub enum Family {
    Default,
    /// A file in the themes folder.
    File(String),
    /// One of [`shipped_fonts`], already for the weight.
    Shipped(&'static str),
}

#[derive(Clone, PartialEq, Debug)]
pub struct FontChoice {
    pub family: Family,
    /// Files are used as they are, whatever it says.
    pub weight: u16,
}

#[derive(Clone, PartialEq, Debug, Default)]
pub struct Fonts {
    pub text: FontChoice,
    pub strong: FontChoice,
    pub display: FontChoice,
    /// The versions of the files when the design was read, in the order of [`Self::file_names`]. Empty if
    /// nobody has looked.
    pub versions: Vec<Option<Stamp>>,
}

impl Default for FontChoice {
    fn default() -> Self {
        Self { family: Family::Default, weight: 400 }
    }
}

impl FontChoice {
    fn file(&self) -> Option<&str> {
        match &self.family {
            Family::Default | Family::Shipped(_) => None,
            Family::File(name) => Some(name),
        }
    }
}

impl Fonts {
    pub fn has_files(&self) -> bool {
        !self.file_names().is_empty()
    }

    pub fn has_shipped(&self) -> bool {
        self.choices().iter().any(|(_, choice)| matches!(choice.family, Family::Shipped(_)))
    }

    /// Whether these are the same files, and none of them has changed.
    pub fn are_known(&self, before: &Self) -> bool {
        !self.versions.is_empty() && self == before
    }

    pub fn file_names(&self) -> BTreeSet<&str> {
        self.choices().into_iter().filter_map(|(_, choice)| choice.file()).collect()
    }

    fn choices(&self) -> [(FontFamily, &FontChoice); 3] {
        [
            (FontFamily::Proportional, &self.text),
            (ui::strong_family(), &self.strong),
            (ui::display_family(), &self.display),
        ]
    }
}

/// The files that a design names, or why they cannot be used.
#[derive(Default)]
pub struct Loaded(BTreeMap<String, Result<Usable, String>>);

struct Usable {
    data: Arc<FontData>,
    left_out: Option<String>,
}

impl Loaded {
    pub fn new(dir: &Path, fonts: &Fonts) -> Self {
        let mut files = BTreeMap::new();
        for name in fonts.file_names() {
            files.insert(name.to_owned(), load(dir, name).map(|(data, left_out)| Usable { data: FontData::from_owned(data).into(), left_out }));
        }
        Self(files)
    }

    /// Whether today's fonts take the place of all of them.
    pub fn is_empty(&self) -> bool {
        self.0.values().all(Result::is_err)
    }

    pub fn problems(&self) -> impl Iterator<Item = String> + '_ {
        self.0.iter().filter_map(|(name, font)| {
            let what = match font {
                Ok(font) => font.left_out.as_ref()?,
                Err(why) => why,
            };
            Some(format!("{name}: {what}"))
        })
    }
}

pub fn are_of_a_theme(definitions: &FontDefinitions) -> bool {
    definitions.font_data.keys().any(|name| name.starts_with(OF_A_THEME))
}

/// Gives `ctx` other fonts from its next frame on, unless it has these already: that would empty its font
/// texture.
pub fn set(ctx: &Context, definitions: FontDefinitions) -> bool {
    let is_new = ctx.fonts(|fonts| *fonts.lock().fonts.definitions() != definitions);
    if is_new {
        ctx.set_fonts(definitions);
    }
    is_new
}

pub fn check_name(name: &str) -> Result<(), String> {
    let ends = [".ttf", ".otf"].iter().any(|end| name.len() > end.len() && name.to_ascii_lowercase().ends_with(end));
    if ends && is_plain(name) {
        return Ok(());
    }
    let name = old::clip(name, 60);
    Err(format!("\"{name}\" is not a font, use \"Default\", \"Onest\", \"Unbounded\" or the name of a .ttf or .otf file in the themes folder"))
}

/// Whether this is the name of a file and no path, stream or hidden file.
pub(crate) fn is_plain(name: &str) -> bool {
    !name.starts_with('.') && !name.contains(['/', '\\', ':']) && !name.contains(char::is_control)
}

/// The font in the file `name`, as far as egui may see it, and what is missing in it.
pub fn load(dir: &Path, name: &str) -> Result<(Vec<u8>, Option<String>), String> {
    check_name(name)?;
    let file = read_file(dir, name, MAX_BYTES)?;
    quietly(|| font_file::clean(&file)).unwrap_or_else(|| Err("it is damaged".to_owned()))
}

/// The file `name` of the folder, for a name that [`is_plain`].
pub(crate) fn read_file(dir: &Path, name: &str, max: u64) -> Result<Vec<u8>, String> {
    let text = |error: io::Error| error.to_string();
    let path = dir.join(name);
    if fs::symlink_metadata(&path).is_err_and(|error| error.kind() == io::ErrorKind::NotFound) {
        return Err("there is no such file in the themes folder".to_owned());
    }
    let path = path.canonicalize().map_err(text)?;
    if !path.starts_with(dir.canonicalize().map_err(text)?) {
        return Err("it is a link that leads out of the themes folder, copy the file itself there".to_owned());
    }
    // Opening a pipe can wait forever.
    if !path.is_file() {
        return Err("it is not a file".to_owned());
    }
    let mut data = Vec::new();
    File::open(&path).map_err(text)?.take(max + 1).read_to_end(&mut data).map_err(text)?;
    if data.len() as u64 > max { Err(format!("the file is larger than {} MB", max / (1024 * 1024))) } else { Ok(data) }
}

/// `None` if `work` panics, and then without a word about it on the terminal.
fn quietly<T>(work: impl FnOnce() -> T) -> Option<T> {
    thread_local! {
        static QUIET: Cell<bool> = const { Cell::new(false) };
    }
    static HOOK: Once = Once::new();
    HOOK.call_once(|| {
        let loud = panic::take_hook();
        panic::set_hook(Box::new(move |info| {
            if !QUIET.get() {
                loud(info);
            }
        }));
    });
    QUIET.set(true);
    let done = panic::catch_unwind(AssertUnwindSafe(work));
    QUIET.set(false);
    done.ok()
}

/// Today's fonts, with those of `design` before them.
pub fn definitions(design: &Design, files: &Loaded) -> FontDefinitions {
    let mut definitions = ui::default_fonts();
    for (family, choice) in design.fonts.choices() {
        let font = match &choice.family {
            Family::Default => None,
            Family::File(name) => files.0.get(name).and_then(|font| font.as_ref().ok()).map(|font| (name.as_str(), font.data.clone())),
            Family::Shipped(name) => shipped_fonts::data(name).map(|data| (*name, FontData::from_static(data).into())),
        };
        let Some((name, data)) = font else { continue };
        let key = format!("{OF_A_THEME}{name}");
        definitions.families.entry(family).or_default().insert(0, key.clone());
        definitions.font_data.insert(key, data);
    }
    definitions
}

#[cfg(test)]
mod tests {
    use eframe::egui::{self, Color32, FontId};

    use super::super::files::tests::Folder;
    use super::super::read::glass;
    use super::super::test_fonts::{self, real};
    use super::*;

    fn design(file: &str) -> Design {
        let choice = FontChoice { family: Family::File(file.to_owned()), ..FontChoice::default() };
        Design { fonts: Fonts { text: choice.clone(), strong: choice.clone(), display: choice, versions: Vec::new() }, ..Design::clone(glass()) }
    }

    fn families() -> [FontFamily; 3] {
        [FontFamily::Proportional, ui::strong_family(), ui::display_family()]
    }

    /// Everything that egui does with fonts, with those that the file `name` in `dir` leads to.
    fn draw(dir: &Path, name: &str) -> bool {
        let design = design(name);
        let files = Loaded::new(dir, &design.fonts);
        let ctx = egui::Context::default();
        ctx.set_fonts(definitions(&design, &files));
        let text: String = (' '..='ÿ').chain("ĀłŒ‐—…◻?✔夜🎵".chars()).chain(ui::icons::PLAY.chars()).collect();
        let mut input = egui::RawInput { max_texture_side: Some(2048), ..Default::default() };
        input.viewports.entry(input.viewport_id).or_default().native_pixels_per_point = Some(1.0);
        let _ = ctx.run(input, |ctx| {
            for font in families().into_iter().flat_map(|family| [10.0, 14.5, 64.0].map(|size| FontId::new(size, family.clone()))) {
                ctx.debug_painter().text(egui::Pos2::ZERO, egui::Align2::LEFT_TOP, &text, font, Color32::WHITE);
            }
        });
        files.0[name].is_ok()
    }

    /// Runs `test` on all numbers below `count`, on many threads.
    fn all(count: usize, test: impl Fn(usize) + Sync) {
        let next = std::sync::atomic::AtomicUsize::new(0);
        std::thread::scope(|scope| {
            for _ in 0..16 {
                scope.spawn(|| loop {
                    let at = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    if at >= count {
                        break;
                    }
                    test(at);
                });
            }
        });
    }

    #[test]
    fn a_broken_font_never_reaches_egui() {
        let folder = Folder::new("broken-fonts", &[("whole.ttf", real())]);
        assert!(draw(&folder.0, "whole.ttf"));
        let picture = include_bytes!("../../assets/icon.png");
        for (name, data) in [("empty.ttf", &b""[..]), ("picture.ttf", picture)] {
            fs::write(folder.0.join(name), data).unwrap();
            assert!(!draw(&folder.0, name), "{name}");
        }

        for font in [real(), test_fonts::outlined()] {
            let cuts: Vec<usize> = (0..font.len()).step_by(97).collect();
            all(cuts.len(), |at| {
                let name = format!("cut-{at}.ttf");
                fs::write(folder.0.join(&name), &font[..cuts[at]]).unwrap();
                draw(&folder.0, &name);
                fs::remove_file(folder.0.join(&name)).unwrap();
            });
            let used = std::sync::atomic::AtomicUsize::new(0);
            all(2000, |at| {
                let mut font = font.clone();
                let mut seed = at as u64;
                let mut below = |end: usize| {
                    seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
                    (seed >> 33) as usize % end
                };
                // Half of them where the lists of the file are, which are small in a large font.
                let end = if at % 2 == 0 { font.len() } else { font.len().min(2048) };
                for _ in 0..=below(8) {
                    let place = below(end);
                    font[place] = below(256) as u8;
                }
                let name = format!("damaged-{at}.ttf");
                fs::write(folder.0.join(&name), &font).unwrap();
                used.fetch_add(draw(&folder.0, &name).into(), std::sync::atomic::Ordering::Relaxed);
                fs::remove_file(folder.0.join(&name)).unwrap();
            });
            let used = used.into_inner();
            assert!((200..1990).contains(&used), "{used} of 2000 damaged fonts are used, so this says little");
        }
    }

    #[test]
    fn font_names_cannot_leave_the_folder() {
        let folder = Folder::new("font-names", &[("x.ttf", real())]);
        let inside = folder.0.join("themes");
        fs::create_dir_all(inside.join("a")).unwrap();
        for name in ["a/b.ttf", ".x.ttf", "x.ttf", "own.TTF", "notes.txt"] {
            fs::write(inside.join(name), real()).unwrap();
        }
        assert!(load(&inside, "x.ttf").is_ok() && load(&inside, "own.TTF").is_ok());
        let outside = folder.0.join("x.ttf");
        for name in ["../x.ttf", outside.to_str().unwrap(), "/etc/x.ttf", "a/b.ttf", "a\\b.ttf", "C:x.ttf", ".x.ttf", "notes.txt", ".ttf", "", "x.ttf\0.ttf"] {
            let why = load(&inside, name).map(|_| "it is used").unwrap_err();
            assert!(why.contains("is not a font, use "), "{name}: {why}");
        }
        let missing = load(&inside, "missing.ttf").unwrap_err();
        assert_eq!(missing, "there is no such file in the themes folder");
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&outside, inside.join("out.ttf")).unwrap();
            assert_eq!(load(&inside, "out.ttf").unwrap_err(), "it is a link that leads out of the themes folder, copy the file itself there");
            std::os::unix::fs::symlink("x.ttf", inside.join("in.ttf")).unwrap();
            assert!(load(&inside, "in.ttf").is_ok());
            // The folder itself can be a link.
            std::os::unix::fs::symlink(&inside, folder.0.join("linked")).unwrap();
            assert!(load(&folder.0.join("linked"), "x.ttf").is_ok());
        }
    }

    #[test]
    fn a_font_without_a_letter_falls_back() {
        let folder = Folder::new("few-letters", &[("few.ttf", test_fonts::boxes("abc"))]);
        let design = design("few.ttf");
        let files = Loaded::new(&folder.0, &design.fonts);
        assert!(files.0["few.ttf"].is_ok());
        let ctx = egui::Context::default();
        ctx.set_fonts(definitions(&design, &files));
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            for family in families().into_iter().chain([ui::fill_family(), ui::bold_family()]) {
                let font = FontId::new(14.0, family);
                let has = |text: &str| ctx.fonts(|fonts| fonts.has_glyphs(&font, text));
                assert!(has("abcdÄ") && has("✔") && has(ui::icons::PLAY), "{font:?}");
            }
            let width = |family, letter| ctx.fonts(|fonts| fonts.glyph_width(&FontId::new(100.0, family), letter));
            assert_eq!(width(FontFamily::Proportional, 'a'), 100.0);
            assert_ne!(width(ui::bold_family(), 'a'), 100.0);
            // `font_texture` counts on this sign for letters that no font has.
            for family in families() {
                let [missing, sign, other] = ['\u{10fffd}', '◻', '?'].map(|letter| width(family.clone(), letter));
                assert!(missing == sign && missing != other, "{family:?}");
            }
        });
    }

    #[test]
    fn a_letter_that_was_left_out_comes_from_the_next_font() {
        // In the font of a theme, '✔' would be 7 font sizes wide.
        let letters = [('a', 1), ('✓', 1), ('✔', 2), ('✕', 1)];
        let [normal, wide] = [980, 7001].map(|right| test_fonts::outline(&[[20, 0, right, 700]]));
        let folder = Folder::new("left-out", &[("wide.ttf", test_fonts::true_type(&letters, &[normal, wide]))]);
        let design = design("wide.ttf");
        let files = Loaded::new(&folder.0, &design.fonts);
        assert!(!files.is_empty());
        assert_eq!(files.problems().collect::<Vec<_>>(), ["wide.ttf: left out 1 letter that is far too large (U+2714)"]);
        let sizes = |definitions: FontDefinitions| {
            let fonts = eframe::egui::epaint::text::Fonts::new(1.0, 2048, definitions);
            let mut fonts = fonts.lock();
            families().map(|family| {
                let font = fonts.fonts.font(&FontId::new(100.0, family));
                letters.map(|(letter, _)| {
                    font.glyph_width(letter);
                    font.uv_rect(letter).size
                })
            })
        };
        let [today, own] = [ui::default_fonts(), definitions(&design, &files)].map(sizes);
        for (today, own) in today.into_iter().zip(own) {
            assert!(own[2] == today[2] && own[2] != egui::Vec2::ZERO, "{own:?}");
            assert!(own[0] == own[1] && own[0] == own[3] && own[0] != today[0], "{own:?}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn only_files_of_up_to_5_mb_are_read() {
        let folder = Folder::new("font-files", &[("edge.ttf", vec![0; MAX_BYTES as usize])]);
        // Terabytes on paper: reading it would end the test run.
        File::create(folder.0.join("huge.ttf")).unwrap().set_len(1 << 40).unwrap();
        fs::create_dir(folder.0.join("folder.ttf")).unwrap();
        // Opening it would wait forever.
        assert!(std::process::Command::new("mkfifo").arg(folder.0.join("pipe.ttf")).status().unwrap().success());
        let why = ["edge.ttf", "huge.ttf", "folder.ttf", "pipe.ttf"].map(|name| load(&folder.0, name).unwrap_err());
        assert_eq!(why, ["it is damaged, or no font at all", "the file is larger than 5 MB", "it is not a file", "it is not a file"]);
    }

    #[test]
    fn a_caught_panic_is_quiet() {
        const CHILD: &str = "OXYTIDE_TEST_QUIET";
        if std::env::var_os(CHILD).is_some() {
            assert_eq!(quietly(|| 3), Some(3));
            assert_eq!(quietly(|| panic!("caught")), None::<()>);
            let _ = panic::catch_unwind(|| panic!("not caught"));
            return;
        }
        let name = "theme::fonts::tests::a_caught_panic_is_quiet";
        let output = std::process::Command::new(std::env::current_exe().unwrap()).args(["--exact", name, "--nocapture"]).env(CHILD, "1").output().unwrap();
        let errors = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "{errors}");
        assert_eq!((errors.matches("panicked at").count(), errors.contains("not caught")), (1, true), "{errors}");
    }

    #[test]
    fn the_same_fonts_are_not_set_again() {
        let folder = Folder::new("same-fonts", &[("a.ttf", test_fonts::boxes("abc"))]);
        let design = design("a.ttf");
        let ctx = egui::Context::default();
        ui::setup_fonts(&ctx);
        let mut set = Vec::new();
        for turn in 0..4 {
            if turn == 3 {
                fs::write(folder.0.join("a.ttf"), test_fonts::boxes("abd")).unwrap();
            }
            let files = Loaded::new(&folder.0, &design.fonts);
            let _ = ctx.run(egui::RawInput::default(), |ctx| set.push(super::set(ctx, definitions(&design, &files))));
        }
        assert_eq!(set, [true, false, false, true]);
    }
}
