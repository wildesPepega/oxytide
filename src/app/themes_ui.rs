//! The theme files in the interface: which one is in use, and the picker in
//! *Settings → Appearance → Theme*.

use std::time::Instant;

use eframe::egui::{self, RichText};

use super::settings_kit::{divider, row_below};
use super::theme_folder::News;
use super::{ellipsize, icons, open_url, pill, ui, App};
use crate::theme::files::{Found, GLASS, MAX_FILES};
use crate::theme::look;

/// How many lines there can be about broken files and about the theme in use.
const MOST_LINES: usize = 100;

impl App {
    pub(super) fn follow_chosen_theme(&mut self, ctx: &egui::Context) {
        while let Some(news) = self.themes.news() {
            self.take_theme_news(news);
        }
        self.design = self.themes.design(&self.cfg.theme);
        let is_visible = !self.window_hidden && ctx.input(|input| input.viewport().minimized) != Some(true);
        if is_visible {
            self.themes.watch(&self.cfg.theme, Instant::now());
        }
    }

    fn take_theme_news(&mut self, news: News) {
        match news {
            News::Read(found) => self.themes.found = found,
            News::Looked(None) => {}
            News::Looked(Some((id, version))) => {
                let found = match version {
                    Ok(design) => Found::Design(design),
                    Err(problem) => {
                        if id == self.cfg.theme {
                            let place = if problem.line == 0 { ":" } else { "," };
                            self.toast(format!("{id}.toml{place} {problem}"));
                        }
                        Found::Problem(problem.to_string())
                    }
                };
                self.themes.put(id, found);
            }
            News::Copied(Ok((id, design))) => {
                self.toast(format!("Copied to {id}.toml"));
                self.themes.put(id.clone(), Found::Design(design));
                self.cfg.theme = id;
                self.touch();
                open_url(&self.themes.dir.to_string_lossy());
            }
            News::Copied(Err(why)) => self.toast(format!("Could not copy the theme: {why}")),
            News::Created(Ok(())) => open_url(&self.themes.dir.to_string_lossy()),
            News::Created(Err(why)) => self.toast(format!("Could not open the themes folder: {why}")),
        }
    }

    /// The rows of *Settings → Appearance → Theme*.
    pub(super) fn theme_settings(&mut self, ui: &mut egui::Ui) {
        let mut choose: Option<String> = None;
        let help = "The look of the whole app. Glass is built in and follows the cover; a theme file brings its own look \
                    (see API.md to make one).";
        row_below(ui, "Theme", help, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
                let own = self.themes.own();
                if pill(ui, "Glass", own.is_none(), 90.0).on_hover_text("Built in").clicked() {
                    choose = Some(GLASS.to_owned());
                }
                for (id, theme) in self.themes.usable() {
                    let width = 28.0 + theme.name.chars().count() as f32 * 8.0;
                    let by = if theme.author.is_empty() { String::new() } else { format!(" (by {})", theme.author) };
                    let about = format!("{}{by}\n{id}.toml", theme.description);
                    let width = width.min(ui.max_rect().width());
                    if pill(ui, &theme.name, own == Some(id), width).on_hover_text(about.trim_start()).clicked() {
                        choose = Some(id.to_owned());
                    }
                }
            });
            self.theme_messages(ui);
        });
        if let Some(id) = choose {
            self.cfg.theme = id;
            self.touch();
        }
        divider(ui);
        let found = match self.themes.usable().len() {
            0 => "No theme files yet. Copy this theme to start from one that works.".to_string(),
            1 => "One theme file found. Save a change in it to see it here.".to_string(),
            _ if self.themes.found.len() >= MAX_FILES => format!("Only the first {MAX_FILES} theme files are listed."),
            n => format!("{n} theme files found. Save a change in the one in use to see it here."),
        };
        row_below(ui, "Theme files", &found, |ui| {
            ui.horizontal_wrapped(|ui| {
                if ui::glass_button(ui, icons::COPY, "Copy this theme").clicked() {
                    self.themes.copy();
                }
                if ui::glass_button(ui, icons::ARROW_CLOCKWISE, "Reload").clicked() {
                    self.themes.read(&self.cfg.theme);
                }
                if ui::glass_button(ui, icons::FOLDER_OPEN, "Open folder").clicked() {
                    self.themes.create_folder();
                }
            });
        });
    }

    /// What the theme in use says that this version does not know, and what is wrong with other files.
    fn theme_messages(&self, ui: &mut egui::Ui) {
        let l = look();
        let own = self.themes.own().unwrap_or_default();
        let warnings = self.design.warnings.iter().map(ToString::to_string).chain(self.fonts.problems(&self.design));
        let warnings = warnings.map(|text| (about_file(own, &text), l.warn));
        let problems = self.themes.problems().map(|(id, why)| (about_file(id, why), l.danger));
        let (shown, hidden) = (warnings.clone().take(MOST_LINES), warnings.count().saturating_sub(MOST_LINES));
        let more = (hidden > 0).then(|| (format!("… and {hidden} more"), l.warn));
        let lines: Vec<_> = shown.chain(more).chain(problems).collect();
        if lines.is_empty() {
            return;
        }
        egui::ScrollArea::vertical().id_salt("theme_messages").max_height(160.0).auto_shrink([false, true]).show(ui, |ui| {
            for (text, color) in lines {
                ui.add(egui::Label::new(RichText::new(text).size(12.0).color(color)).wrap());
            }
        });
    }
}

/// Both can come from strangers, with line breaks and as long as they like.
fn about_file(id: &str, text: &str) -> String {
    let line = |text: &str, most| ellipsize(&text.chars().map(|c| if c.is_control() { ' ' } else { c }).collect::<String>(), most);
    format!("{}.toml: {}", line(id, 60), line(text, 220))
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;
    use std::sync::Arc;

    use eframe::egui::{vec2, Event, Modifiers, MouseWheelUnit, Rect};

    use super::super::test_app::{Drawn, TestApp};
    use super::super::{SettingsTab, OPENED};
    use super::*;
    use crate::theme::files::tests::Folder;
    use crate::theme::read::{glass, read, Colors, Design, GLASS_TEXT};

    const OWN: &str = "format = 2\nname = \"No library\"\n[shape]\ngap = 20\n[main]\nlayout = \"\"\"\ncontent\ncontrols\nsettings\n\"\"\"\n";

    /// The page of the settings with the theme `chosen`, and with these files.
    fn settings<T: AsRef<[u8]>>(name: &str, files: &[(&str, T)], chosen: &str) -> (TestApp, Folder) {
        let folder = Folder::new(name, files);
        let mut test = TestApp::new(vec2(1440.0, 900.0));
        test.app.themes.dir = folder.0.clone();
        test.app.cfg.theme = chosen.to_owned();
        test.app.themes.read(chosen);
        test.app.settings_open = true;
        test.app.settings_tab = SettingsTab::Appearance;
        test.wait_for_themes();
        test.frame(vec![]);
        (test, folder)
    }

    #[track_caller]
    fn click(test: &mut TestApp, label: &str) -> Drawn {
        let drawn = test.frame(vec![]);
        let place = drawn.texts(label).first().unwrap_or_else(|| panic!("there is no \"{label}\"")).center();
        test.click(place);
        test.wait_for_themes();
        test.frame(vec![])
    }

    fn toast(test: &TestApp) -> &str {
        test.app.toast.as_ref().map_or("", |(text, _)| text)
    }

    #[test]
    fn a_design_from_the_folder_can_be_picked_and_left_again() {
        let broken = "format = 2\nname = \"x\"\n[main]\nlayout = \"titel\"";
        let (mut test, _folder) = settings("pick", &[("bad.toml", broken), ("own.toml", OWN)], "");
        let page = test.frame(vec![]);
        assert!(page.contains("bad.toml: line 4: \"titel\"") && page.contains("One theme file found."));

        click(&mut test, "No library");
        assert_eq!(test.app.cfg.theme, "own");
        assert_eq!(*test.app.design, read(OWN).unwrap());
        test.app.settings_open = false;
        test.frame(vec![]);
        assert!(!test.frame(vec![]).contains("Song 2"), "this theme does not name the song");

        test.app.settings_open = true;
        test.frame(vec![]);
        click(&mut test, "Glass");
        assert!(Arc::ptr_eq(&test.app.design, glass()));
    }

    #[test]
    fn no_choice_and_glass_are_two_things() {
        let (mut test, _folder) = settings("no-choice", &[("own.toml", OWN)], "");
        test.after_seconds(3);
        assert_eq!(test.app.cfg.theme, "", "nobody has chosen anything");
        assert!(Arc::ptr_eq(&test.app.design, glass()));
        click(&mut test, "Glass");
        assert_eq!(test.app.cfg.theme, "builtin:glass");
        assert!(Arc::ptr_eq(&test.app.design, glass()));
        for theme in ["", "builtin:glass", "sunset", "my-own_2"] {
            let saved = serde_json::to_string(&crate::config::Settings { theme: theme.into(), ..Default::default() }).unwrap();
            assert_eq!(serde_json::from_str::<crate::config::Settings>(&saved).unwrap().theme, theme);
        }
    }

    #[test]
    fn a_saved_file_changes_what_is_drawn() {
        let (mut test, folder) = settings("saved", &[("own.toml", OWN)], "own");
        let save = |text: &str| fs::write(folder.0.join("own.toml"), text).unwrap();
        let gap = |test: &TestApp| test.app.design.shape.gap;
        assert_eq!(gap(&test), 20.0);
        save(&OWN.replace("gap = 20", "gap = 30"));
        test.after_seconds(1);
        assert_eq!(gap(&test), 20.0, "it may still be written");
        test.after_seconds(1);
        assert_eq!(gap(&test), 30.0);
        assert_eq!(toast(&test), "");

        save(&OWN.replace("gap = 20", "gap = 99"));
        let page = test.after_seconds(2);
        assert_eq!(gap(&test), 30.0);
        assert_eq!(toast(&test), "own.toml, line 4: \"gap\" must be a number from 0 to 64");
        assert!(page.contains("own.toml: line 4: ") && page.texts("No library").len() == 1, "it is still in use");
        test.app.toast = None;
        test.after_seconds(4);
        assert_eq!(toast(&test), "", "it was said already");

        click(&mut test, "Reload");
        assert_eq!(gap(&test), 30.0, "the last good one is still better than another theme");
        fs::remove_file(folder.0.join("own.toml")).unwrap();
        test.after_seconds(4);
        click(&mut test, "Reload");
        assert_eq!((gap(&test), test.app.cfg.theme.as_str()), (30.0, "own"));

        save(OWN);
        let page = test.after_seconds(2);
        assert_eq!(gap(&test), 20.0);
        assert!(!page.contains("line 4: "));
    }

    #[test]
    fn a_colour_theme_is_watched_as_well() {
        let old = "name = \"Mini\"\n[colors]\naccent = \"#8ab4f8\"\n";
        let (mut test, folder) = settings("saved-old", &[("own.toml", old)], "own");
        let accent = |test: &TestApp| match &test.app.design.colors {
            Colors::Glass { fixed: Some(colors), .. } => colors.accent,
            other => panic!("{other:?}"),
        };
        let before = accent(&test);
        fs::write(folder.0.join("own.toml"), old.replace("#8ab4f8", "#ffb86c")).unwrap();
        test.after_seconds(2);
        assert_ne!(accent(&test), before);
        fs::write(folder.0.join("own.toml"), old.replace("#8ab4f8", "blue")).unwrap();
        test.after_seconds(2);
        assert_eq!(toast(&test), "own.toml, line 3: “blue” is not a colour (write it like #a6e3a1)");
    }

    #[test]
    fn a_theme_that_is_not_in_use_is_not_watched() {
        let (mut test, folder) = settings("others", &[("other.toml", OWN), ("own.toml", OWN)], "own");
        fs::write(folder.0.join("other.toml"), "broken").unwrap();
        test.after_seconds(4);
        assert_eq!(toast(&test), "");

        test.app.themes.come_back();
        let asked = test.app.themes.go_silent();
        test.app.window_hidden = true;
        test.frame(vec![]);
        assert_eq!(asked(), 0, "nobody looks while the window is hidden");
        test.app.window_hidden = false;
        test.frame(vec![]);
        assert!(asked() > 0);
    }

    #[test]
    fn a_copy_is_picked_and_its_folder_opened() {
        let (mut test, folder) = settings("copy-glass", &[("own.toml", OWN)], "");
        let dir = folder.0.join("new/themes");
        test.app.themes.dir = dir.clone();
        click(&mut test, "Copy this theme");
        assert_eq!(test.app.cfg.theme, "glass-copy");
        assert_eq!(test.app.design.name, "Glass copy");
        assert_eq!(*test.app.design, Design { name: "Glass copy".into(), makes_room: true, ..Design::clone(glass()) });
        assert_eq!(toast(&test), "Copied to glass-copy.toml");
        let opened = || OPENED.with_borrow_mut(std::mem::take);
        assert_eq!(opened(), [dir.to_string_lossy()]);
        assert_eq!(fs::read_to_string(dir.join("glass-copy.toml")).unwrap(), GLASS_TEXT.replace("\"Glass\"", "\"Glass copy\""));

        fs::write(dir.join("glass-copy.toml"), "broken").unwrap();
        test.after_seconds(2);
        click(&mut test, "Copy this theme");
        assert_eq!(test.app.cfg.theme, "glass-copy-copy", "of what is drawn: {}", toast(&test));
        assert_eq!(test.app.design.shape, glass().shape);
        opened();

        let blocked = folder.0.join("own.toml");
        test.app.themes.dir = blocked;
        click(&mut test, "Copy this theme");
        assert!(toast(&test).starts_with("Could not copy the theme: "), "{}", toast(&test));
        assert_eq!(test.app.cfg.theme, "glass-copy-copy");
        click(&mut test, "Open folder");
        assert_eq!(opened(), Vec::<String>::new());
    }

    #[test]
    fn the_open_button_creates_the_folder() {
        let (mut test, folder) = settings::<&str>("open", &[], "");
        let dir = folder.0.join("themes");
        test.app.themes.dir = dir.clone();
        click(&mut test, "Open folder");
        assert!(dir.is_dir());
        assert_eq!(OPENED.with_borrow_mut(std::mem::take), [dir.to_string_lossy()]);
    }

    #[test]
    fn the_chosen_theme_is_read_among_any_number() {
        let folder = Folder::new::<&str>("many-chosen", &[]);
        for i in 0..150 {
            fs::write(folder.0.join(format!("t{i:03}.toml")), OWN).unwrap();
        }
        let mut test = TestApp::new(vec2(1440.0, 900.0));
        test.app.themes.dir = folder.0.clone();
        test.app.cfg.theme = "t149".into();
        test.app.themes.read("t149");
        test.wait_for_themes();
        assert_eq!(test.app.design.name, "No library");
        assert_eq!(test.app.themes.found.len(), 101);
    }

    #[test]
    fn a_folder_that_does_not_answer_stops_nothing() {
        let (mut test, _folder) = settings("silent", &[("own.toml", OWN)], "own");
        let asked = test.app.themes.go_silent();
        for _ in 0..20 {
            for label in ["Reload", "Copy this theme", "Open folder"] {
                let place = test.frame(vec![]).texts(label)[0].center();
                test.click(place);
            }
        }
        assert!(asked() <= 3, "the jobs pile up");
        let page = test.frame(vec![]);
        test.click(page.texts("Glass")[0].center());
        assert!(Arc::ptr_eq(&test.app.design, glass()));
    }

    #[test]
    fn many_long_messages_leave_the_page_usable() {
        let mut own = OWN.to_owned();
        for i in 0..700 {
            own += &format!("[main.\"{i}\\n{}\"]\nx = 1\n", "ü".repeat(20));
        }
        let long = format!("format = 2\nname = \"{}\"\n[main]\nlayout = \"{}\"", "W".repeat(5000), "W".repeat(9000));
        let mut files: Vec<(String, String)> = (0..90).map(|i| (format!("b{i:02}.toml"), long.clone())).collect();
        files.push(("own.toml".into(), own));
        #[cfg(unix)]
        files.push((format!("A\n\u{202e}{}.toml", "W".repeat(200)), OWN.into()));
        let files: Vec<(&str, &str)> = files.iter().map(|(name, text)| (name.as_str(), text.as_str())).collect();
        let (mut test, _folder) = settings("long", &files, "own");
        assert!(test.app.design.warnings.len() >= 700);

        let page = test.frame(vec![]);
        let [first, reload] = [page.containing("own.toml: line ")[0], page.texts("Reload")[0]];
        assert!(reload.top() - first.top() < 300.0, "{first:?}, {reload:?}");
        let mut seen = Vec::new();
        for _ in 0..200 {
            for part in ["and ", "b89.toml: ", ".toml: "] {
                if let Some(text) = test.frame(vec![]).containing(part).last() {
                    seen.push((part, *text));
                }
            }
            let wheel = Event::MouseWheel { unit: MouseWheelUnit::Point, delta: vec2(0.0, -400.0), modifiers: Modifiers::NONE };
            test.frame(vec![Event::PointerMoved(first.center()), wheel]);
        }
        assert!(seen.iter().any(|(part, _)| *part == "b89.toml: "), "the last one cannot be reached");
        assert!(seen.iter().all(|(_, text)| text.height() < 80.0 && text.right() < 1440.0));
    }

    #[test]
    fn a_line_about_a_file_is_short_and_one_line() {
        let line = about_file(&"x\n".repeat(500), &"y\r\u{7}".repeat(5000));
        assert!(line.chars().count() < 300 && !line.contains(char::is_control), "{line}");
    }

    #[test]
    fn warnings_stand_below_the_picker() {
        let own = format!("{OWN}[fonts]\ntext = {{ family = \"gone.ttf\" }}\n[main.controls]\nwobble = 1\n");
        let (mut test, _folder) = settings("warnings", &[("own.toml", own)], "own");
        test.wait_for_fonts();
        let page = test.frame(vec![]);
        let place = |text: &str| page.containing(text).first().unwrap_or_else(|| panic!("no {text}")).top();
        let [picker, key, font, files] =
            ["No library", "own.toml: line 14: \"wobble\"", "own.toml: gone.ttf: there is no such file", "Theme files"].map(place);
        assert!(picker < key && key < font && font < files);
        click(&mut test, "Glass");
        assert!(!test.frame(vec![]).contains("wobble"));
    }

    #[test]
    fn a_new_font_file_is_taken_without_a_click() {
        let own = format!("{OWN}[fonts]\ntext = {{ family = \"a.ttf\" }}\n");
        let (mut test, folder) = settings("new-font", &[("own.toml", own)], "own");
        test.wait_for_fonts();
        let is_own = |test: &TestApp| crate::theme::fonts::are_of_a_theme(&test.ctx.fonts(|fonts| fonts.lock().fonts.definitions().clone()));
        assert!(!is_own(&test) && test.frame(vec![]).contains("a.ttf: "));
        fs::write(folder.0.join("a.ttf"), crate::theme::test_fonts::real()).unwrap();
        test.after_seconds(2);
        test.wait_for_fonts();
        assert!(is_own(&test) && !test.frame(vec![]).contains("a.ttf: "));
    }

    #[test]
    fn settings_that_do_nothing_are_hidden() {
        const COVER: [&str; 2] = ["Cover backdrop", "Fluid gradient"];
        const EFFECTS: [&str; 3] = ["Reflection", "Holo foil", "Transition when the song changes"];
        let view = |section: &str, background: &str, more: &str| {
            format!("[{section}]\nbackground = \"{background}\"\nlayout = \"\"\"\ncontent\ncontrols\nsettings\n\"\"\"\n{more}").replace("content", if section == "main" { "content" } else { "cover" })
        };
        let plain = |more: &str| format!("format = 2\nname = \"x\"\n{}{}", view("main", "#102030", ""), view("detail", "#102030", more));
        let narrow = "[[detail.narrow]]\nbelow = 600\nlayout = \"cover lyrics\"\n[detail.lyrics]\nstyle = \"column\"\n";
        let cases = [
            ("Glass", GLASS_TEXT.to_owned(), [true; 3]),
            ("nothing", plain(""), [false; 3]),
            ("a cover behind the detail view", plain("").replacen("[detail]\nbackground = \"#102030\"", "[detail]\nbackground = \"cover\"", 1), [true, false, false]),
            ("a fluid ground", plain("").replacen("#102030", "fluid", 1), [false; 3]),
            ("effects", plain("[detail.cover]\neffects = true\n"), [false, true, false]),
            ("a sung line", plain("").replace("cover\n", "cover\nlyrics\n") + "[detail.lyrics]\nstyle = \"line\"\n", [false; 3]),
            ("a column in small windows", plain(narrow), [false, false, true]),
        ];
        for (what, text, expected) in cases {
            let mut test = TestApp::new(vec2(1440.0, 4000.0));
            test.pick(read(&text).unwrap_or_else(|problem| panic!("{what}: {problem}\n{text}")));
            test.app.settings_open = true;
            test.app.settings_tab = SettingsTab::Appearance;
            test.frame(vec![]);
            let page = appearance(&mut test);
            let shows = |labels: &[&str]| {
                let shown = labels.iter().filter(|label| page.contains(**label)).count();
                assert!(shown == 0 || shown == labels.len(), "{what}: {shown} of {labels:?}");
                shown > 0
            };
            assert_eq!([shows(&COVER), shows(&EFFECTS), shows(&["Depth blur"])], expected, "{what}");
            for stays in ["Match the interface to the cover", "Timing", "Interface size"] {
                assert!(shows(&[stays]), "{what}: {stays}");
            }
        }
    }

    /// What the whole page says, by scrolling through it.
    fn appearance(test: &mut TestApp) -> std::collections::BTreeSet<String> {
        const ALL: [&str; 9] = [
            "Cover backdrop", "Fluid gradient", "Reflection", "Holo foil", "Transition when the song changes", "Depth blur",
            "Match the interface to the cover", "Timing", "Interface size",
        ];
        let mut found = std::collections::BTreeSet::new();
        for _ in 0..30 {
            let drawn = test.frame(vec![]);
            found.extend(ALL.iter().filter(|text| !drawn.texts(text).is_empty()).map(|text| (*text).to_owned()));
            let wheel = Event::MouseWheel { unit: MouseWheelUnit::Point, delta: vec2(0.0, -200.0), modifiers: Modifiers::NONE };
            test.frame(vec![Event::PointerMoved(Rect::from_min_size(Default::default(), test.window).center()), wheel]);
        }
        found
    }

    #[test]
    fn nothing_was_opened_or_written_beside_the_tests() {
        assert_ne!(TestApp::new(vec2(960.0, 600.0)).app.themes.dir, crate::theme::files::themes_dir());
        assert!(!Path::new("glass-copy.toml").exists());
    }
}
