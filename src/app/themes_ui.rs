//! The theme files in the interface: which one is in use, and the picker in
//! *Settings → Appearance → Theme*.

use std::sync::Arc;
use std::time::Instant;

use eframe::egui::{self, RichText};

use super::settings_kit::{divider, row_below};
use super::theme_folder::News;
use super::{ellipsize, icons, open_url, pill, ui, App, Sight, NEW_LOOK};
use crate::flood_gl::State;
use crate::theme::files::{self, Found, FLOOD, GLASS, MAX_FILES};
use crate::theme::look;
use crate::theme::read::{flood, glass, Background};

/// How many lines there can be about broken files and about the theme in use.
const MOST_LINES: usize = 100;

/// Seconds. A frame comes every 500 ms at the latest, and after a longer pause nobody knows what was to be seen.
const NOTE_PAUSE: f32 = 2.0;

impl App {
    pub(crate) fn theme_id(&self) -> &str {
        files::chosen(&self.cfg.theme)
    }

    /// The theme whose look is on the screen: Glass where that stands in for Flood.
    fn shown_theme_id(&self) -> &str {
        let id = self.theme_id();
        if id == FLOOD && self.lacks_flood() { GLASS } else { id }
    }

    pub(super) fn follow_chosen_theme(&mut self, ctx: &egui::Context) {
        while let Some(news) = self.themes.news() {
            self.take_theme_news(news);
        }
        // not `theme_id()`: `themes` is changed while the id is borrowed
        let id = files::chosen(&self.cfg.theme);
        self.design = self.themes.design(id);
        if id == FLOOD && self.lacks_flood() {
            self.design = glass().clone();
        }
        if self.is_window_up(ctx) {
            self.themes.watch(id, Instant::now());
        }
    }

    /// Neither hidden nor minimised: somebody can see the window.
    pub(super) fn is_window_up(&self, ctx: &egui::Context) -> bool {
        !self.window_hidden && ctx.input(|input| input.viewport().minimized) != Some(true)
    }

    /// The theme in use has a flood, and the graphics driver cannot draw it.
    fn lacks_flood(&self) -> bool {
        let wants_it = self.theme_id() == FLOOD || self.design.main.background == Background::Flood;
        wants_it && !self.has_flood(Background::Flood)
    }

    fn take_theme_news(&mut self, news: News) {
        match news {
            News::Read(found, _) => {
                self.themes.found = found;
                self.fonts.check_again();
            }
            News::Looked(None) => {}
            News::Looked(Some((id, version))) => {
                let found = match version {
                    Ok(design) => Found::Design(design),
                    Err(problem) => {
                        if id == self.theme_id() {
                            let place = if problem.line == 0 { ":" } else { "," };
                            self.toast(format!("{id}.toml{place} {problem}"));
                        }
                        Found::Problem(problem.to_string())
                    }
                };
                self.themes.put(id, found);
            }
            News::Copied { chosen, copy: Ok((id, design)) } => {
                self.toast(format!("Copied to {id}.toml"));
                self.themes.put(id.clone(), Found::Design(design));
                if self.shown_theme_id() == chosen {
                    self.cfg.theme = id;
                    self.touch();
                }
                open_url(&self.themes.dir.to_string_lossy());
            }
            News::Copied { copy: Err(why), .. } => self.toast(format!("Could not copy the theme: {why}")),
            News::Created(Ok(())) => open_url(&self.themes.dir.to_string_lossy()),
            News::Created(Err(why)) => self.toast(format!("Could not open the themes folder: {why}")),
        }
    }

    /// Whether somebody from before now sees Flood and has not been told where Glass is.
    fn owes_new_look(&self) -> bool {
        !self.cfg.flood_noted
            && self.cfg.theme.is_empty()
            && self.user.is_some()
            // the look of WinAMP scrolls messages in its title
            && !self.cfg.winamp.enabled
            && !self.window_hidden
            && self.sight != Sight::Hidden
            && Arc::ptr_eq(&self.design, flood())
            && self.flooded.painter.state() == State::Works
    }

    pub(super) fn tell_new_look(&mut self, ctx: &egui::Context) {
        let is_up = self.toast.as_ref().is_some_and(|(message, _)| message == NEW_LOOK);
        let was_away = ctx.input(|input| input.unstable_dt) > NOTE_PAUSE;
        if !self.owes_new_look() {
            if is_up {
                self.toast = None;
            }
        } else if self.toast.is_none() || is_up && was_away {
            self.toast(NEW_LOOK.to_owned());
        }
    }

    /// The rows of *Settings → Appearance → Theme*.
    pub(super) fn theme_settings(&mut self, ui: &mut egui::Ui) {
        let mut choose: Option<String> = None;
        let help = "The look of the whole app. Flood and Glass are built in and follow the cover; a theme file brings its own look \
                    (see API.md to make one).";
        row_below(ui, "Theme", help, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
                let own = self.themes.own();
                let has_flood = self.theme_id() == FLOOD;
                let about = format!("{}\nBuilt in", flood().description);
                if pill(ui, &flood().name, has_flood, 90.0).on_hover_text(about).clicked() {
                    choose = Some(FLOOD.to_owned());
                }
                if pill(ui, "Glass", own.is_none() && !has_flood, 90.0).on_hover_text("Built in").clicked() {
                    choose = Some(GLASS.to_owned());
                }
                for (id, theme) in self.themes.usable() {
                    let by = if theme.author.is_empty() { String::new() } else { format!(" (by {})", theme.author) };
                    let about = format!("{}{by}\n{id}.toml", theme.description);
                    if name_pill(ui, &theme.name, own == Some(id)).on_hover_text(about.trim_start()).clicked() {
                        choose = Some(id.to_owned());
                    }
                }
            });
            self.theme_messages(ui);
        });
        if let Some(id) = choose {
            self.cfg.theme = id;
            // whoever picks here knows where the looks are
            self.cfg.flood_noted = true;
            self.touch();
        }
        divider(ui);
        let found = match self.themes.usable().len() {
            0 if self.themes.found.is_empty() => "No theme files yet. Copy this theme to start from one that works.".to_string(),
            0 => "None of the theme files can be used, see above. Copy this theme to start from one that works.".to_string(),
            1 => "One theme file found. Save a change in it to see it here.".to_string(),
            _ if self.themes.found.len() >= MAX_FILES => format!("Only the first {MAX_FILES} theme files are listed."),
            n => format!("{n} theme files found. Save a change in the one in use to see it here."),
        };
        let mut is_taken = true;
        row_below(ui, "Theme files", &found, |ui| match file_buttons(ui) {
            Some(FileButton::Copy) => {
                let shown = self.shown_theme_id().to_owned();
                is_taken = self.themes.copy(&shown);
            }
            Some(FileButton::Reload) => is_taken = self.themes.read(files::chosen(&self.cfg.theme)),
            Some(FileButton::Open) => is_taken = self.themes.create_folder(),
            None => {}
        });
        if !is_taken {
            self.toast("Still waiting for the themes folder to answer…".to_owned());
        }
    }

    /// What the theme in use says that this version does not know, and what is wrong with other files.
    fn theme_messages(&self, ui: &mut egui::Ui) {
        let l = look();
        let own = self.themes.own().unwrap_or_default();
        let of_fonts = self.fonts.problems(&self.design);
        let hidden = (self.design.warnings.len() + of_fonts.len()).saturating_sub(MOST_LINES);
        let warnings = self.design.warnings.iter().map(ToString::to_string).chain(of_fonts).take(MOST_LINES);
        let warnings = warnings.map(|text| (about_file(own, files::ending(own, ".toml"), &text), l.warn));
        let problems = self.themes.problems().map(|(id, why)| (about_file(id, files::ending(id, ".toml"), why), l.danger));
        let more = (hidden > 0).then(|| (format!("… and {hidden} more"), l.warn));
        let flood = self.lacks_flood().then(|| {
            let instead = if self.theme_id() == FLOOD { "Flood looks like Glass here" } else { "this theme goes without it here" };
            (format!("The graphics driver cannot draw the flood, so {instead}."), l.warn)
        });
        let id = self.theme_id();
        let gone = self.themes.lacks(id).then(|| (about_file(id, files::ending(id, ".toml"), files::NO_FILE), l.danger));
        message_lines(ui, "theme_messages", flood.into_iter().chain(gone).chain(warnings).chain(more).chain(problems).collect());
    }
}

/// A pill as wide as its name needs.
pub(super) fn name_pill(ui: &mut egui::Ui, name: &str, is_on: bool) -> egui::Response {
    let width = 28.0 + name.chars().count() as f32 * 8.0;
    let width = width.min(ui.max_rect().width());
    pill(ui, name, is_on, width)
}

pub(super) enum FileButton {
    Copy,
    Reload,
    Open,
}

/// The buttons below a picker of theme files.
pub(super) fn file_buttons(ui: &mut egui::Ui) -> Option<FileButton> {
    let mut clicked = None;
    ui.horizontal_wrapped(|ui| {
        for (button, icon, label) in [
            (FileButton::Copy, icons::COPY, "Copy this theme"),
            (FileButton::Reload, icons::ARROW_CLOCKWISE, "Reload"),
            (FileButton::Open, icons::FOLDER_OPEN, "Open folder"),
        ] {
            if ui::glass_button(ui, icon, label).clicked() {
                clicked = Some(button);
            }
        }
    });
    clicked
}

/// What there is to say about theme files, in a box that scrolls when it is much.
pub(super) fn message_lines(ui: &mut egui::Ui, id: &str, lines: Vec<(String, egui::Color32)>) {
    if lines.is_empty() {
        return;
    }
    egui::ScrollArea::vertical().id_salt(id).max_height(160.0).auto_shrink([false, true]).show(ui, |ui| {
        for (text, color) in lines {
            ui.add(egui::Label::new(RichText::new(text).size(12.0).color(color)).wrap());
        }
    });
}

/// Both can come from strangers, with line breaks and as long as they like.
pub(super) fn about_file(id: &str, ending: &str, text: &str) -> String {
    let line = |text: &str, most| ellipsize(&text.chars().map(|c| if c.is_control() { ' ' } else { c }).collect::<String>(), most);
    format!("{}{ending}: {}", line(id, 60), line(text, 220))
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;
    use std::sync::Arc;
    use std::time::Duration;

    use eframe::egui::{vec2, Event, Modifiers, MouseWheelUnit, Rect, Shape, StrokeKind};

    use super::super::test_app::{song, Drawn, TestApp};
    use super::super::theme_folder::Themes;
    use super::super::{SettingsTab, NEW_LOOK, OPENED};
    use super::*;
    use crate::config::Motion;
    use crate::flood_gl::tests::{driver, ASKED};
    use crate::flood_gl::State;
    use crate::theme::color;
    use crate::theme::files::tests::Folder;
    use crate::theme::read::{read, Colors, Design, FLOOD_TEXT, GLASS_TEXT};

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

    /// Which built-in pills carry the mark, a pill in the accent colour behind the name.
    fn marked(test: &mut TestApp) -> Vec<&'static str> {
        let drawn = test.frame(vec![]);
        ["Flood", "Glass"].into_iter().filter(|name| drawn.is_marked(name)).collect()
    }

    #[test]
    fn motion_can_be_set_whatever_the_theme_is() {
        for theme in [GLASS, FLOOD] {
            let (mut test, _folder) = settings::<&str>("motion", &[], theme);
            assert!(test.frame(vec![]).contains("MOTION"), "{theme}");
            assert_eq!(test.app.cfg.motion, Motion::Full);
            test.app.dirty = false;
            click(&mut test, "Calm");
            assert_eq!((test.app.cfg.motion, test.app.dirty), (Motion::Calm, true), "{theme}");
            click(&mut test, "Full");
            assert_eq!(test.app.cfg.motion, Motion::Full);
        }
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
    fn no_choice_is_flood_and_stays_no_choice() {
        let mut early = TestApp::new(vec2(1440.0, 900.0));
        early.app.cfg.theme.clear();
        let _asked = early.app.themes.go_silent();
        early.frame(vec![]);
        assert!(Arc::ptr_eq(&early.app.design, flood()), "nothing has to be read for it");

        let (mut test, _folder) = settings("no-choice", &[("own.toml", OWN)], "");
        assert!(Arc::ptr_eq(&test.app.design, flood()));
        assert_eq!(marked(&mut test), ["Flood"]);
        test.after_seconds(3);
        assert_eq!(test.app.cfg.theme, "", "nobody has chosen anything");
        click(&mut test, "Glass");
        assert_eq!(test.app.cfg.theme, "builtin:glass");
        assert!(Arc::ptr_eq(&test.app.design, glass()));
        for theme in ["", "builtin:glass", "sunset", "my-own_2"] {
            let saved = serde_json::to_string(&crate::config::Settings { theme: theme.into(), ..Default::default() }).unwrap();
            assert_eq!(serde_json::from_str::<crate::config::Settings>(&saved).unwrap().theme, theme);
        }
    }

    /// Clicks *Copy this theme*, with the first search for theme files still running where `is_early`.
    fn copied(name: &str, chosen: &str, is_early: bool, shaders: State) -> (TestApp, Folder) {
        let folder = Folder::new(name, &[("own.toml", OWN)]);
        // Enough files that the first search is still running when the click comes.
        for i in 0..if is_early { 99 } else { 0 } {
            fs::write(folder.0.join(format!("t{i:02}.toml")), GLASS_TEXT).unwrap();
        }
        let mut test = TestApp::new(vec2(1440.0, 900.0));
        test.app.flooded.painter.set_state(shaders);
        test.app.cfg.theme = chosen.to_owned();
        test.app.settings_open = true;
        test.app.settings_tab = SettingsTab::Appearance;
        test.frame(vec![]);
        let patience = if is_early { Duration::ZERO } else { Duration::from_secs(60) };
        test.app.themes = Themes::load_from(folder.0.clone(), chosen, patience);
        let place = test.frame(vec![]).texts("Copy this theme")[0].center();
        assert_eq!(test.app.themes.is_waiting(), is_early, "at the click");
        test.click(place);
        test.wait_for_themes();
        OPENED.with_borrow_mut(std::mem::take);
        (test, folder)
    }

    #[test]
    fn a_copy_of_no_choice_is_a_copy_of_flood() {
        for is_early in [false, true] {
            let (test, folder) = copied("copy-default", "", is_early, State::Untried);
            assert_eq!(test.app.cfg.theme, "flood-copy", "before the folder has answered: {is_early}");
            let text = fs::read_to_string(folder.0.join("flood-copy.toml")).unwrap();
            assert_eq!(text, FLOOD_TEXT.replace("\"Flood\"", "\"Flood copy\""));
        }
    }

    #[test]
    fn a_copy_while_glass_stands_in_is_a_copy_of_glass() {
        for chosen in ["", FLOOD] {
            for is_early in [false, true] {
                let case = format!("{chosen:?}, before the folder has answered: {is_early}");
                let (test, folder) = copied("copy-stand-in", chosen, is_early, State::Failed);
                assert_eq!(test.app.cfg.theme, "glass-copy", "{case}");
                let text = fs::read_to_string(folder.0.join("glass-copy.toml")).unwrap();
                assert_eq!(text, GLASS_TEXT.replace("\"Glass\"", "\"Glass copy\""), "{case}");
            }
        }
    }

    #[test]
    fn a_broken_chosen_file_is_glass_not_the_default() {
        let (mut test, _folder) = settings("broken-chosen", &[("own.toml", OWN.replace("gap = 20", "gap = 99"))], "own");
        assert!(Arc::ptr_eq(&test.app.design, glass()));
        assert!(test.frame(vec![]).contains("own.toml: line 4: \"gap\""));
        assert_eq!(marked(&mut test), ["Glass"]);
        assert_eq!(test.app.cfg.theme, "own");
    }

    #[test]
    fn a_chosen_file_that_is_gone_is_named() {
        const GONE: &str = "own.toml: there is no such file";
        let (mut test, folder) = settings::<&str>("gone-chosen", &[], "own");
        assert!(Arc::ptr_eq(&test.app.design, glass()));
        assert!(test.frame(vec![]).contains(GONE));
        assert_eq!((marked(&mut test), test.app.cfg.theme.as_str()), (vec!["Glass"], "own"));

        fs::write(folder.0.join("own.toml"), OWN).unwrap();
        let page = test.after_seconds(3);
        assert!(!page.contains(GONE) && test.app.design.shape.gap == 20.0, "it is back");
        fs::remove_file(folder.0.join("own.toml")).unwrap();
        test.after_seconds(3);
        assert!(!click(&mut test, "Reload").contains(GONE), "it is still in use");

        for chosen in ["", FLOOD, GLASS] {
            let (mut test, _folder) = settings::<&str>("gone-built-in", &[], chosen);
            assert!(!test.frame(vec![]).contains("there is no such file"), "{chosen:?}");
        }
    }

    #[test]
    fn a_folder_that_does_not_exist_has_no_such_file() {
        let (mut test, folder) = settings::<&str>("no-folder", &[], GLASS);
        test.app.cfg.theme = "own".into();
        test.app.themes = Themes::load_from(folder.0.join("none"), "own", Duration::from_secs(60));
        assert!(test.frame(vec![]).contains("own.toml: there is no such file"));
    }

    #[cfg(unix)]
    #[test]
    fn no_file_is_called_gone_in_a_folder_that_cannot_be_read() {
        use std::os::unix::fs::PermissionsExt;
        let (mut test, folder) = settings("closed-folder", &[("own.toml", OWN)], GLASS);
        let allow = |mode| fs::set_permissions(&folder.0, fs::Permissions::from_mode(mode)).unwrap();
        allow(0o000);
        // root reads it all the same
        let is_closed = fs::read_dir(&folder.0).is_err();
        test.app.cfg.theme = "own".into();
        test.app.themes = Themes::load_from(folder.0.clone(), "own", Duration::from_secs(60));
        let page = test.frame(vec![]);
        allow(0o700);
        assert!(!is_closed || Arc::ptr_eq(&test.app.design, glass()));
        assert!(!page.contains("there is no such file"));
    }

    #[test]
    fn no_file_is_called_gone_before_the_folder_has_answered() {
        let (mut test, folder) = settings("gone-early", &[("own.toml", OWN)], GLASS);
        for i in 0..99 {
            fs::write(folder.0.join(format!("t{i:02}.toml")), GLASS_TEXT).unwrap();
        }
        test.app.cfg.theme = "own".into();
        test.app.themes = Themes::load_from(folder.0.clone(), "own", Duration::ZERO);
        assert!(test.app.themes.is_waiting() && test.app.themes.found.is_empty());
        let answers = test.app.themes.go_silent();
        assert!(!test.frame(vec![]).contains("there is no such file"));
        drop(answers);
    }

    #[test]
    fn without_shaders_no_choice_is_glass() {
        let (mut test, _folder) = settings::<&str>("no-shaders", &[], "");
        test.app.flooded.painter.set_state(State::Failed);
        test.frame(vec![]);
        assert!(Arc::ptr_eq(&test.app.design, glass()));
        assert!(test.frame(vec![]).contains("The graphics driver cannot draw the flood, so Flood looks like Glass here."));
        assert_eq!(test.app.cfg.theme, "");
    }

    #[test]
    fn an_old_driver_is_glass_from_the_first_frame() {
        let cases = [
            (c"2.1", glass()),
            (c"3.2", glass()),
            (c"OpenGL ES 2.0", glass()),
            (c"3.3", flood()),
            (c"OpenGL ES 3.0", flood()),
        ];
        for (version, design) in cases {
            let mut test = TestApp::new(vec2(1440.0, 900.0));
            test.app.cfg.theme.clear();
            test.app.meet_driver(&driver(version, true));
            test.frame(vec![]);
            assert!(Arc::ptr_eq(&test.app.design, design), "{version:?}");
        }
    }

    #[test]
    fn shaders_that_fail_are_glass_from_the_first_frame() {
        for chosen in ["", FLOOD] {
            let mut test = TestApp::new(vec2(1440.0, 900.0));
            test.app.cfg.theme = chosen.to_owned();
            for window in ["the first window", "the next one"] {
                test.app.flooded = Default::default();
                test.app.meet_driver(&driver(c"3.3", false));
                assert_eq!((ASKED.get().compiled, ASKED.get().programs, ASKED.get().bound), (1, 0, [0; 4]), "{window}");
                test.frame(vec![]);
                assert!(Arc::ptr_eq(&test.app.design, glass()), "{chosen:?}, {window}");
            }
        }
    }

    #[test]
    fn shaders_are_made_early_only_for_a_theme_with_a_flood() {
        let own_flood = FLOOD_TEXT.replace("\"Flood\"", "\"Own\"");
        for (chosen, is_winamp, compiled) in [("", false, 6), (FLOOD, false, 6), ("own-flood", false, 6), (GLASS, false, 0), ("own", false, 0), ("gone", false, 0), ("", true, 0)] {
            let (mut test, _folder) = settings("early-shaders", &[("own.toml", OWN), ("own-flood.toml", own_flood.as_str())], chosen);
            test.app.cfg.winamp.enabled = is_winamp;
            test.app.flooded = Default::default();
            test.app.meet_driver(&driver(c"3.3", true));
            assert_eq!(ASKED.get().compiled, compiled, "{chosen:?}, WinAMP: {is_winamp}");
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

    /// Saves `text`, as an editor does or as a backup that comes back with its old time.
    fn restore(file: &Path, text: &str, time: Option<std::time::SystemTime>) {
        fs::write(file, text).unwrap();
        if let Some(time) = time {
            fs::File::options().write(true).open(file).unwrap().set_modified(time).unwrap();
        }
    }

    #[test]
    fn a_version_taken_back_after_a_reload_is_seen() {
        for has_old_time in [false, true] {
            let (mut test, folder) = settings("taken-back", &[("own.toml", OWN)], "own");
            let file = folder.0.join("own.toml");
            let time = has_old_time.then(|| fs::metadata(&file).unwrap().modified().unwrap());
            test.after_seconds(2);
            fs::write(&file, OWN.replace("gap = 20", "gap = 30")).unwrap();
            click(&mut test, "Reload");
            assert_eq!(test.app.design.shape.gap, 30.0);
            restore(&file, OWN, time);
            test.after_seconds(3);
            assert_eq!(test.app.design.shape.gap, 20.0, "with its old time: {has_old_time}");
        }
    }

    #[test]
    fn a_version_repaired_after_a_reload_is_not_broken() {
        for has_old_time in [false, true] {
            let (mut test, folder) = settings("repaired", &[("own.toml", OWN)], "own");
            let file = folder.0.join("own.toml");
            let time = has_old_time.then(|| fs::metadata(&file).unwrap().modified().unwrap());
            test.after_seconds(2);
            fs::write(&file, OWN.replace("gap = 20", "gap = 99")).unwrap();
            assert!(click(&mut test, "Reload").contains("own.toml: line 4: "));
            restore(&file, OWN, time);
            assert!(!test.after_seconds(3).contains("own.toml: line 4: "), "with its old time: {has_old_time}");
        }
    }

    #[test]
    fn a_broken_version_that_was_reloaded_is_said_once() {
        let (mut test, folder) = settings("reloaded", &[("own.toml", OWN)], "own");
        test.after_seconds(2);
        fs::write(folder.0.join("own.toml"), OWN.replace("gap = 20", "gap = 99")).unwrap();
        click(&mut test, "Reload");
        test.after_seconds(2);
        assert!(toast(&test).starts_with("own.toml, line 4: "), "{}", toast(&test));
        test.app.toast = None;
        click(&mut test, "Reload");
        test.after_seconds(3);
        assert_eq!(toast(&test), "", "it was said already");
    }

    #[test]
    fn a_chosen_theme_that_is_broken_at_the_start_says_why_once() {
        let folder = Folder::new("broken-start", &[("own.toml", OWN.replace("gap = 20", "gap = 99"))]);
        let mut test = TestApp::new(vec2(1440.0, 900.0));
        test.app.cfg.theme = "own".into();
        test.app.themes = Themes::load_from(folder.0.clone(), "own", Duration::from_secs(60));
        test.after_seconds(1);
        assert!(Arc::ptr_eq(&test.app.design, glass()));
        assert_eq!(toast(&test), "own.toml, line 4: \"gap\" must be a number from 0 to 64");
        test.app.toast = None;
        test.after_seconds(3);
        assert_eq!(toast(&test), "", "it was said already");
    }

    #[test]
    fn a_file_with_another_ending_is_listed_by_its_name() {
        let (mut test, folder) = settings("ending", &[("mine.toml.txt", OWN)], "");
        let page = test.frame(vec![]);
        assert!(page.contains("mine.toml.txt: a theme file has to end in \".toml\"") && !page.contains("No theme files yet"));
        assert!(page.contains("None of the theme files can be used"));
        fs::rename(folder.0.join("mine.toml.txt"), folder.0.join("mine.toml")).unwrap();
        assert!(click(&mut test, "Reload").contains("One theme file found."));
    }

    #[test]
    fn what_a_reload_has_read_can_be_copied_when_its_file_breaks() {
        let (mut test, folder) = settings("reload-copy", &[("own.toml", OWN)], "own");
        let save = |gap: &str| fs::write(folder.0.join("own.toml"), OWN.replace("gap = 20", gap)).unwrap();
        save("gap = 30");
        click(&mut test, "Reload");
        save("gap = 99");
        click(&mut test, "Reload");
        click(&mut test, "Copy this theme");
        assert_eq!((test.app.cfg.theme.as_str(), test.app.design.shape.gap), ("no-library-copy", 30.0), "{}", toast(&test));
        OPENED.with_borrow_mut(std::mem::take);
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
        let (mut test, folder) = settings("copy-glass", &[("own.toml", OWN)], GLASS);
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
    fn flood_can_be_picked_and_copied() {
        let (mut test, folder) = settings("copy-flood", &[("own.toml", OWN)], GLASS);
        assert_eq!(marked(&mut test), ["Glass"]);
        let page = click(&mut test, "Flood");
        assert!(page.texts("Glass")[0].left() > page.texts("Flood")[0].right() && page.texts("No library")[0].left() > page.texts("Glass")[0].right());
        assert_eq!(test.app.cfg.theme, FLOOD);
        assert!(Arc::ptr_eq(&test.app.design, flood()));
        test.after_seconds(2);
        assert_eq!(marked(&mut test), ["Flood"]);

        let dir = folder.0.join("new/themes");
        test.app.themes.dir = dir.clone();
        click(&mut test, "Copy this theme");
        assert_eq!((test.app.cfg.theme.as_str(), test.app.design.name.as_str()), ("flood-copy", "Flood copy"));
        assert_eq!(test.app.design.main, flood().main);
        assert_eq!(fs::read_to_string(dir.join("flood-copy.toml")).unwrap(), FLOOD_TEXT.replace("\"Flood\"", "\"Flood copy\""));
        OPENED.with_borrow_mut(std::mem::take);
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
    fn a_click_that_has_to_wait_says_so() {
        let (mut test, _folder) = settings("says-so", &[("own.toml", OWN)], "own");
        for label in ["Reload", "Copy this theme", "Open folder"] {
            test.app.themes.come_back();
            let _asked = test.app.themes.go_silent();
            test.app.toast = None;
            let place = test.frame(vec![]).texts(label)[0].center();
            test.click(place);
            assert_eq!(toast(&test), "", "{label}: it may answer at once");
            test.click(place);
            assert_eq!(toast(&test), "Still waiting for the themes folder to answer…", "{label}");
        }
    }

    #[test]
    fn a_theme_picked_during_a_reload_is_watched_after_it() {
        let (mut test, _folder) = settings("picked-early", &[("other.toml", OWN), ("own.toml", OWN)], "own");
        test.app.themes.come_back();
        let asked = test.app.themes.go_silent();
        test.frame(vec![]);
        assert!(test.app.themes.read("own"));
        assert_eq!(asked(), 3, "to watch, to look and to read");
        test.app.cfg.theme = "other".into();
        test.frame(vec![]);
        assert_eq!(asked(), 0, "the reload can still find another version");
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
        let more = format!("… and {} more", test.app.design.warnings.len() - 100);
        let mut seen = Vec::new();
        for _ in 0..200 {
            for part in [more.as_str(), "b89.toml: ", ".toml: "] {
                if let Some(text) = test.frame(vec![]).containing(part).last() {
                    seen.push((part, *text));
                }
            }
            let wheel = Event::MouseWheel { unit: MouseWheelUnit::Point, delta: vec2(0.0, -400.0), modifiers: Modifiers::NONE };
            test.frame(vec![Event::PointerMoved(first.center()), wheel]);
        }
        for part in ["b89.toml: ", &more] {
            assert!(seen.iter().any(|(seen, _)| *seen == part), "\"{part}\" cannot be reached");
        }
        assert!(seen.iter().all(|(_, text)| text.height() < 80.0 && text.right() < 1440.0));
    }

    #[test]
    fn a_line_about_a_file_is_short_and_one_line() {
        let line = about_file(&"x\n".repeat(500), ".toml", &"y\r\u{7}".repeat(5000));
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
    fn letters_that_were_left_out_are_named_below_the_picker() {
        use crate::theme::test_fonts::{outline, true_type};
        let own = format!("{OWN}[fonts]\ntext = {{ family = \"a.ttf\" }}\n[main.controls]\nwobble = 1\n");
        let font = |right: i16| true_type(&[('a', 1), ('\u{fdfd}', 2)], &[outline(&[[0, 0, 500, 700]]), outline(&[[0, 0, right, 700]])]);
        let (mut test, folder) = settings("left-out-letter", &[("own.toml", own.as_bytes()), ("a.ttf", &font(7001))], "own");
        test.wait_for_fonts();
        let page = test.frame(vec![]);
        let place = |text: &str| page.containing(text).first().unwrap_or_else(|| panic!("no {text}")).top();
        assert!(place("own.toml: line 14: \"wobble\"") < place("own.toml: a.ttf: left out 1 letter that is far too large (U+FDFD)"));

        fs::write(folder.0.join("own.toml"), own.replace("gap = 20", "gap = 30")).unwrap();
        assert!(test.after_seconds(2).contains("a.ttf: left out 1 letter"), "other changes do not hide it");
        fs::write(folder.0.join("a.ttf"), font(900)).unwrap();
        test.after_seconds(2);
        test.wait_for_fonts();
        assert!(!test.frame(vec![]).contains("a.ttf: "));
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

    /// Signed in on a settings file from before, where the flood is drawn.
    fn updated(window: egui::Vec2) -> TestApp {
        let mut test = TestApp::new(window);
        test.app.cfg.theme.clear();
        test.app.cfg.flood_noted = false;
        test.app.flooded.painter.set_state(State::Works);
        test
    }

    fn two_frames(test: &mut TestApp) -> Drawn {
        test.frame(vec![]);
        test.frame(vec![])
    }

    /// As if the message had been there that much longer.
    fn age(test: &mut TestApp, seconds: f32) {
        test.app.toast.as_mut().expect("there is no message").1 -= Duration::from_secs_f32(seconds);
    }

    #[test]
    fn an_updated_user_reads_the_note_once() {
        let mut test = updated(vec2(1440.0, 900.0));
        test.app.playing = false;
        let before = serde_json::to_value(&test.app.cfg).unwrap();
        assert!(two_frames(&mut test).contains("New look: Flood."));
        assert_eq!(toast(&test), NEW_LOOK);
        age(&mut test, 11.5);
        test.frame(vec![]);
        assert_eq!((toast(&test), test.app.cfg.flood_noted), (NEW_LOOK, false), "it has not had its time");
        age(&mut test, 1.0);
        test.app.dirty = false;
        test.frame(vec![]);
        assert!(test.app.cfg.flood_noted && test.app.dirty);
        for _ in 0..20 {
            test.frame(vec![]);
            assert_eq!(toast(&test), "");
        }
        let mut after = serde_json::to_value(&test.app.cfg).unwrap();
        after["flood_noted"] = false.into();
        assert_eq!(after, before, "nothing else is written");
    }

    #[test]
    fn the_note_waits_behind_sign_in_and_winamp() {
        let mut test = updated(vec2(1440.0, 900.0));
        let user = test.app.user.take();
        two_frames(&mut test);
        assert_eq!(toast(&test), "", "on the login page");
        test.app.user = user;
        two_frames(&mut test);
        assert_eq!(toast(&test), NEW_LOOK);

        let user = test.app.user.take();
        test.frame(vec![]);
        assert_eq!(toast(&test), "", "signed out while it was up");
        test.app.user = user;
        two_frames(&mut test);
        assert_eq!(toast(&test), NEW_LOOK);

        test.app.cfg.winamp.enabled = true;
        two_frames(&mut test);
        assert!(test.app.winamp.is_some());
        assert_ne!(toast(&test), NEW_LOOK, "the look of WinAMP would scroll it in its title");
        assert!(!test.app.cfg.flood_noted);
        test.app.cfg.winamp.enabled = false;
        let ctx = test.ctx.clone();
        test.app.leave_winamp(&ctx, false);
        test.app.toast = None;
        two_frames(&mut test);
        assert_eq!(toast(&test), NEW_LOOK);
    }

    #[test]
    fn the_note_is_not_read_in_a_hidden_window() {
        let mut test = updated(vec2(1440.0, 900.0));
        test.app.window_hidden = true;
        two_frames(&mut test);
        assert_eq!(toast(&test), "");
        test.app.window_hidden = false;
        two_frames(&mut test);
        assert_eq!(toast(&test), NEW_LOOK);
        test.app.window_hidden = true;
        two_frames(&mut test);
        assert_eq!(toast(&test), "", "it waits");
        test.app.window_hidden = false;
        // on another workspace, or behind another window
        test.app.is_covered = Some(true);
        two_frames(&mut test);
        assert_eq!(toast(&test), "", "nobody can see the window");
        test.app.is_covered = None;
        two_frames(&mut test);
        // Its time runs out in the first frame that knows that nobody can see it.
        age(&mut test, 13.0);
        test.app.window_hidden = true;
        test.frame(vec![]);
        assert_eq!((toast(&test), test.app.cfg.flood_noted), ("", false));
    }

    #[test]
    fn the_note_starts_anew_after_the_tray() {
        let mut test = updated(vec2(1440.0, 900.0));
        two_frames(&mut test);
        age(&mut test, 2.0);
        // without the window here, so that no system is asked to hide one
        test.app.egui_ctx = None;
        test.app.hide_window();
        assert_eq!(toast(&test), "", "it is not read in the tray");
        test.reopen(|_| {});
        test.app.flooded.painter.set_state(State::Works);
        two_frames(&mut test);
        assert_eq!((toast(&test), test.app.cfg.flood_noted), (NEW_LOOK, false));
        assert!(age_of_message(&test) < 1.0);
    }

    fn age_of_message(test: &TestApp) -> f32 {
        test.app.toast.as_ref().expect("there is no message").1.elapsed().as_secs_f32()
    }

    #[test]
    fn the_note_is_not_read_while_no_frame_is_drawn() {
        let mut test = updated(vec2(1440.0, 900.0));
        two_frames(&mut test);
        // hidden and back again, and not one frame in between
        test.app.window_hidden = true;
        age(&mut test, 60.0);
        test.app.window_hidden = false;
        test.step = 3600.0;
        test.frame(vec![]);
        test.step = 0.1;
        test.frame(vec![]);
        assert_eq!((toast(&test), test.app.cfg.flood_noted), (NEW_LOOK, false));
        assert!(age_of_message(&test) < 1.0);

        // a shorter absence gives it its whole time again, too
        age(&mut test, 5.0);
        test.step = 30.0;
        test.frame(vec![]);
        assert!(age_of_message(&test) < 1.0);
    }

    #[test]
    fn the_note_is_not_read_when_its_time_ends_behind_another_window() {
        let mut test = updated(vec2(1440.0, 900.0));
        two_frames(&mut test);
        age(&mut test, 13.0);
        // known first in the frame in which the time has run out
        test.app.is_covered = Some(true);
        test.frame(vec![]);
        assert_eq!((toast(&test), test.app.cfg.flood_noted), ("", false));
    }

    #[test]
    fn the_note_ends_in_a_window_where_nothing_moves() {
        let mut test = updated(vec2(1440.0, 900.0));
        test.app.playing = false;
        test.step = 0.5;
        two_frames(&mut test);
        for _ in 0..25 {
            if let Some((_, at)) = &mut test.app.toast {
                *at -= Duration::from_millis(500);
            }
            test.frame(vec![]);
        }
        assert_eq!((toast(&test), test.app.cfg.flood_noted), ("", true));
    }

    #[test]
    fn the_note_comes_back_after_another_message() {
        let mut test = updated(vec2(1440.0, 900.0));
        two_frames(&mut test);
        test.app.toast("Copied to x.toml".to_owned());
        test.frame(vec![]);
        assert_eq!(toast(&test), "Copied to x.toml");
        age(&mut test, 4.0);
        two_frames(&mut test);
        assert_eq!((toast(&test), test.app.cfg.flood_noted), (NEW_LOOK, false));
    }

    #[test]
    fn the_note_stands_while_a_song_waits_for_the_connection() {
        let mut test = updated(vec2(1440.0, 900.0));
        test.app.current = Some(song(1));
        test.app.playing = true;
        test.app.loading = Some(1);
        two_frames(&mut test);
        age(&mut test, 6.0);
        test.app.silence.rewind(Duration::from_secs(4));
        test.frame(vec![]);
        assert_eq!(toast(&test), NEW_LOOK);
    }

    #[test]
    fn no_note_where_glass_is_shown() {
        type SetUp = fn(&mut TestApp);
        let cases: [(&str, SetUp); 6] = [
            ("the shaders fail", |test| test.app.flooded.painter.set_state(State::Failed)),
            ("nothing is known about the shaders", |test| test.app.flooded.painter.set_state(State::Untried)),
            ("Glass was picked", |test| test.app.cfg.theme = GLASS.to_owned()),
            ("Flood was picked before the update", |test| test.app.cfg.theme = FLOOD.to_owned()),
            ("a theme file was picked", |test| test.pick(read(OWN).unwrap())),
            ("a new user", |test| test.app.cfg.flood_noted = crate::config::Settings::default().flood_noted),
        ];
        for (what, set_up) in cases {
            let mut test = updated(vec2(1440.0, 900.0));
            set_up(&mut test);
            let was_noted = test.app.cfg.flood_noted;
            two_frames(&mut test);
            assert_eq!((toast(&test), test.app.cfg.flood_noted), ("", was_noted), "{what}");
        }
    }

    #[test]
    fn a_pick_in_the_list_settles_the_note() {
        for name in ["Flood", "Glass"] {
            let mut test = updated(vec2(1440.0, 900.0));
            test.app.settings_open = true;
            test.app.settings_tab = SettingsTab::Appearance;
            two_frames(&mut test);
            assert_eq!(toast(&test), NEW_LOOK);
            let place = test.frame(vec![]).texts(name)[0].center();
            test.click(place);
            test.frame(vec![]);
            assert_eq!((toast(&test), test.app.cfg.flood_noted), ("", true), "{name}");
        }
    }

    #[test]
    fn the_note_fits_the_smallest_window() {
        // 960 × 600 at 200 % are 480 × 300 points.
        for (window, scale) in [(vec2(480.0, 300.0), 1.0), (vec2(480.0, 300.0), 2.0), (vec2(1440.0, 900.0), 1.0)] {
            for is_detail in [false, true] {
                let mut test = updated(window);
                test.ctx.set_zoom_factor(scale);
                test.app.cfg.ui_scale = scale;
                test.app.now_open = is_detail;
                test.wait_for_fonts();
                for _ in 0..8 {
                    test.frame(vec![]);
                }
                // it has come all the way up
                age(&mut test, 1.0);
                let drawn = two_frames(&mut test);
                let case = format!("{window:?}, {scale}, detail view: {is_detail}");
                assert_eq!(test.app.draws_detail(), is_detail, "{case}");
                let note = drawn.containing("New look")[0];
                let controls = test.app.rects.controls.expect("there are no controls");
                let all = Rect::from_min_size(Default::default(), window);
                assert!(all.contains_rect(note) && note.bottom() <= controls.top(), "{case}: {note:?}, {controls:?}");
                let is_whole = drawn.shapes.iter().any(|clipped| matches!(&clipped.shape, Shape::Text(text) if text.galley.text() == NEW_LOOK && !text.galley.elided));
                assert!(is_whole, "{case}");
            }
        }
    }

    /// The box of the message and its edge: the two rectangles painted before the text, after what lies below.
    fn box_of_message(test: &mut TestApp) -> [egui::epaint::RectShape; 2] {
        let drawn = test.frame(vec![]);
        let message = toast(test);
        let is_message = |clipped: &egui::epaint::ClippedShape| matches!(&clipped.shape, Shape::Text(text) if text.galley.text() == message);
        let at = drawn.shapes.iter().position(is_message).expect("the message is not on the screen");
        let mut rects = drawn.shapes[..at].iter().rev().filter_map(|clipped| match &clipped.shape {
            Shape::Rect(rect) => Some(rect.clone()),
            _ => None,
        });
        let (edge, fill) = (rects.next().unwrap(), rects.next().unwrap());
        assert_eq!(edge.rect, fill.rect);
        [fill, edge]
    }

    fn with_message(theme: &str) -> TestApp {
        let mut test = TestApp::new(vec2(1440.0, 900.0));
        test.app.cfg.theme = theme.to_owned();
        test.wait_for_fonts();
        test.app.toast("Copied to x.toml".to_owned());
        two_frames(&mut test);
        // it has come all the way up
        age(&mut test, 1.0);
        test
    }

    #[test]
    fn a_message_has_an_edge_where_the_design_has_no_borders() {
        let mut test = with_message(FLOOD);
        let [fill, edge] = box_of_message(&mut test);
        assert_eq!(look().border, 0.0);
        assert_eq!((edge.stroke.width, edge.stroke_kind), (1.5, StrokeKind::Inside));
        // inside the box, so it shows wherever the flood stands
        let duo = look().duo.unwrap();
        let seen = fill.fill.blend(edge.stroke.color);
        for ground in [duo.dark, duo.light] {
            assert!(color::contrast(seen, ground) > 1.5, "{seen:?} on {ground:?}");
        }
        age(&mut test, 2.3);
        let [_, leaving] = box_of_message(&mut test);
        assert!(leaving.stroke.color.a() < edge.stroke.color.a(), "it goes with the message");
    }

    #[test]
    fn a_message_in_glass_has_the_edge_it_had() {
        let mut test = with_message(GLASS);
        let [_, edge] = box_of_message(&mut test);
        let l = look();
        assert_eq!((edge.stroke.width, edge.stroke.color), (l.border, color::with_alpha(l.text, 26)));
        assert_eq!(edge.stroke_kind, StrokeKind::Inside);
    }

    #[test]
    fn settings_that_do_nothing_are_hidden() {
        const COVER: [&str; 2] = ["Cover backdrop", "Fluid gradient"];
        const RELIEF: &str = "Cover moves with the music";
        const EFFECTS: [&str; 3] = ["Reflection", "Holo foil", "Transition when the song changes"];
        let view = |section: &str, background: &str, more: &str| {
            format!("[{section}]\nbackground = \"{background}\"\nlayout = \"\"\"\ncontent\ncontrols\nsettings\n\"\"\"\n{more}").replace("content", if section == "main" { "content" } else { "cover" })
        };
        let plain = |more: &str| format!("format = 2\nname = \"x\"\n{}{}", view("main", "#102030", ""), view("detail", "#102030", more));
        let narrow = "[[detail.narrow]]\nbelow = 600\nlayout = \"cover lyrics\"\n[detail.lyrics]\nstyle = \"column\"\n";
        let (without_detail, detail) = FLOOD_TEXT.split_at(FLOOD_TEXT.find("[detail]").unwrap());
        let on = |ground: &str| format!("{without_detail}{}", detail.replacen("background = \"dark\"", &format!("background = \"{ground}\""), 1));
        let effects = "[[detail.narrow]]\nbelow = 500\ncolumns = [\"1fr\", \"1fr\"]\nrows = [\"1fr\"]\nlayout = \"relief cover\"\n[detail.cover]\neffects = true\n";
        let cases = [
            ("Glass", GLASS_TEXT.to_owned(), [true; 4]),
            ("Flood", FLOOD_TEXT.to_owned(), [false; 4]),
            ("Flood with the detail view of Glass", without_detail.to_owned(), [true; 4]),
            ("Flood with the cover behind the relief", on("cover"), [true, false, false, true]),
            ("Flood with a fluid ground behind the relief", on("fluid"), [false, false, false, true]),
            ("the same in colours of its own", on("fluid").replace("source = \"cover\"", "source = \"fixed\""), [false; 4]),
            ("Flood with effects in small windows", FLOOD_TEXT.to_owned() + effects, [false, true, false, true]),
            ("nothing", plain(""), [false, false, false, true]),
            ("a cover behind the detail view", plain("").replacen("[detail]\nbackground = \"#102030\"", "[detail]\nbackground = \"cover\"", 1), [true, false, false, true]),
            ("a fluid ground", plain("").replacen("#102030", "fluid", 1), [false, false, false, true]),
            ("effects", plain("[detail.cover]\neffects = true\n"), [false, true, false, true]),
            ("a sung line", plain("").replace("cover\n", "cover\nlyrics\n") + "[detail.lyrics]\nstyle = \"line\"\n", [false, false, false, true]),
            ("a column in small windows", plain(narrow), [false, false, true, true]),
            ("a relief", plain("").replace("cover\n", "relief\n"), [false, false, false, true]),
            ("Glass on a plain ground", GLASS_TEXT.replace("background = \"cover\"", "background = \"#102030\""), [false, true, true, true]),
            ("Glass without cover effects", GLASS_TEXT.replace("effects = true", "effects = false"), [true, false, true, true]),
            ("Glass without a lyrics column", GLASS_TEXT.replace("style = \"column\"", "style = \"line\""), [true, true, false, true]),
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
            let [of_cover, of_effects, of_depth, of_video] = expected;
            let has_video = of_video && cfg!(feature = "animated-covers");
            assert_eq!([shows(&COVER), shows(&EFFECTS), shows(&["Depth blur"]), shows(&["Animated covers"])], [of_cover, of_effects, of_depth, has_video], "{what}");
            assert_eq!(shows(&[RELIEF]), text.contains("relief"), "{what}");
            assert_eq!(page.contains(WHERE_GLASS_IS), expected != [true; 4], "{what}");
            for stays in ["Match the interface to the cover", "Timing", "Interface size"] {
                assert!(shows(&[stays]), "{what}: {stays}");
            }
        }
    }

    const WHERE_GLASS_IS: &str = "Backdrop, animated covers, cover effects and depth blur are settings of Glass and of themes built like it. What this theme does not use is hidden here and stays as you set it.";

    /// The Appearance page with this theme, in a window that holds all of it.
    fn appearance_with(theme: &str) -> TestApp {
        let mut test = TestApp::new(vec2(1440.0, 4000.0));
        test.app.cfg.theme = theme.to_owned();
        test.app.settings_open = true;
        test.app.settings_tab = SettingsTab::Appearance;
        test.frame(vec![]);
        test
    }

    #[test]
    fn the_settings_say_where_the_rows_of_glass_are() {
        const ROWS: &[&str] = &["Cover backdrop", "Reflection", "Depth blur", #[cfg(feature = "animated-covers")] "Animated covers"];
        for (theme, has_rows) in [(FLOOD, false), ("", false), (GLASS, true)] {
            let mut test = appearance_with(theme);
            let page = appearance(&mut test);
            assert!(ROWS.iter().all(|row| page.contains(*row) == has_rows), "{theme:?}: {page:?}");
            assert_eq!(page.contains(WHERE_GLASS_IS), !has_rows, "{theme:?}");
        }
    }

    #[test]
    fn the_settings_of_glass_outlast_flood() {
        let mut test = appearance_with(GLASS);
        let cfg = &mut test.app.cfg;
        cfg.cover_backdrop = !cfg.cover_backdrop;
        cfg.fluid_backdrop = !cfg.fluid_backdrop;
        cfg.cover_relief = !cfg.cover_relief;
        cfg.animated_covers = !cfg.animated_covers;
        cfg.cover_reflection = !cfg.cover_reflection;
        cfg.cover_holo = !cfg.cover_holo;
        cfg.lyric_depth = !cfg.lyric_depth;
        cfg.cover_effect = crate::cover3d::CoverEffect::ALL.into_iter().find(|effect| *effect != cfg.cover_effect).unwrap();
        let before = serde_json::to_value(&test.app.cfg).unwrap();
        for (name, theme) in [("Flood", FLOOD), ("Glass", GLASS)] {
            let place = test.frame(vec![]).texts(name)[0].center();
            test.click(place);
            assert_eq!(test.app.cfg.theme, theme);
            appearance(&mut test);
            let up = Event::MouseWheel { unit: MouseWheelUnit::Point, delta: vec2(0.0, 10_000.0), modifiers: Modifiers::NONE };
            test.frame(vec![Event::PointerMoved(Rect::from_min_size(Default::default(), test.window).center()), up]);
            for _ in 0..30 {
                test.frame(vec![]);
            }
        }
        let mut after = serde_json::to_value(&test.app.cfg).unwrap();
        after["theme"] = before["theme"].clone();
        assert_eq!(after, before);
    }

    /// What the whole page says, by scrolling through it.
    fn appearance(test: &mut TestApp) -> std::collections::BTreeSet<String> {
        const ALL: [&str; 11] = [
            "Cover moves with the music", "Animated covers",
            "Cover backdrop", "Fluid gradient", "Reflection", "Holo foil", "Transition when the song changes", "Depth blur",
            "Match the interface to the cover", "Timing", "Interface size",
        ];
        let mut found = std::collections::BTreeSet::new();
        for _ in 0..30 {
            let drawn = test.frame(vec![]);
            found.extend(ALL.iter().filter(|text| !drawn.texts(text).is_empty()).map(|text| (*text).to_owned()));
            found.extend(drawn.contains(WHERE_GLASS_IS).then(|| WHERE_GLASS_IS.to_owned()));
            let wheel = Event::MouseWheel { unit: MouseWheelUnit::Point, delta: vec2(0.0, -200.0), modifiers: Modifiers::NONE };
            test.frame(vec![Event::PointerMoved(Rect::from_min_size(Default::default(), test.window).center()), wheel]);
        }
        found
    }
}
