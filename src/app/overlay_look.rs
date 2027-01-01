//! *Settings → Overlay & API → Look*: the theme of the overlay page and its lyrics.

use eframe::egui;

use super::settings_kit::{divider, row_below, section, switch_row};
use super::themes_ui::{about_file, file_buttons, message_lines, name_pill, FileButton};
use super::{open_url, pill, App};
use crate::overlay::looks::{self, News, BUILTIN};
use crate::theme::files::{self, is_valid, MAX_FILES, NO_FILE};
use crate::theme::look;
use crate::theme::reader::Problem;
use crate::ui;

/// Seconds.
const READ_EVERY: f64 = 2.0;
const ENDING: &str = ".css";

#[derive(Default)]
pub(super) struct State {
    /// When the folder was read for the section.
    read_at: Option<f64>,
    /// What was chosen when a copy was asked for that is still to come.
    copying: Option<String>,
}

impl App {
    pub(super) fn follow_overlay_looks(&mut self) {
        while let Some(news) = self.overlay.looks().news() {
            match news {
                News::Copied(copy) => {
                    let then = self.overlay_look.copying.take();
                    match copy {
                        Ok(id) => {
                            self.toast(format!("Copied to {id}{ENDING}"));
                            if then.is_some_and(|then| then == looks::chosen(&self.cfg.overlay_theme)) {
                                self.cfg.overlay_theme = id;
                                self.touch();
                            }
                            self.open_overlay_folder();
                        }
                        Err(why) => self.toast(format!("Could not copy the theme: {why}")),
                    }
                }
                News::Created(Ok(())) => self.open_overlay_folder(),
                News::Created(Err(why)) => self.toast(format!("Could not open the themes folder: {why}")),
            }
        }
    }

    fn open_overlay_folder(&self) {
        open_url(&self.overlay.looks().dir().to_string_lossy());
    }

    pub(super) fn overlay_look_settings(&mut self, ui: &mut egui::Ui) {
        let looks = self.overlay.looks().clone();
        let listed = looks.listed();
        let chosen = looks::chosen(&self.cfg.overlay_theme).to_owned();
        let is_gone = is_gone(listed.as_deref(), &chosen);
        let listed_or_none = listed.as_deref().unwrap_or_default();
        let mut own: Vec<&str> = listed_or_none.iter().filter(|(_, problem)| problem.is_none()).map(|(id, _)| id.as_str()).collect();
        let found = found_text(listed.as_deref(), own.len());
        // the one in use stays, whatever has become of its file
        if is_valid(&chosen) && !own.contains(&chosen.as_str()) {
            own.push(&chosen);
            own.sort_unstable();
        }
        let gone = is_gone.then(|| format!("{chosen}{ENDING}: {NO_FILE}. The overlay shows the last version that worked, or Waveform."));
        let faults = listed_or_none.iter().filter(|(id, _)| !(is_gone && *id == chosen)).filter_map(|(id, problem)| {
            let why = problem.as_ref()?.to_string();
            Some(about_file(id, files::ending(id, ENDING), &why))
        });
        let lines = gone.into_iter().chain(faults).map(|line| (line, look().danger)).collect();

        let mut choose = None;
        let mut clicked = None;
        let is_in_view = section(ui, "Look", |ui| {
            let help = "How the overlay page looks. A theme of your own is a CSS file (see API.md to make one).";
            row_below(ui, "Theme", help, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
                    for (id, name, _) in BUILTIN {
                        if pill(ui, name, chosen == *id, 90.0).on_hover_text("Built in").clicked() {
                            choose = Some((*id).to_owned());
                        }
                    }
                    for id in own {
                        if name_pill(ui, &format!("{id}{ENDING}"), chosen == id).clicked() {
                            choose = Some(id.to_owned());
                        }
                    }
                });
                message_lines(ui, "overlay_messages", lines);
            });
            divider(ui);
            let mut lyrics = self.cfg.overlay_lyrics;
            let help = "The line being sung above the card, for songs whose lyrics have times. With the lyrics from LRCLIB on, the songs you play are sent to lrclib.net while an overlay is open.";
            if switch_row(ui, &mut lyrics, "Lyrics", help) {
                self.cfg.overlay_lyrics = lyrics;
                self.touch();
            }
            divider(ui);
            row_below(ui, "Theme files", &found, |ui| clicked = file_buttons(ui));
            ui.is_rect_visible(ui.min_rect())
        });
        if is_in_view && self.is_window_up(ui.ctx()) {
            self.read_overlay_folder(ui.ctx());
        }
        if let Some(id) = choose {
            self.cfg.overlay_theme = id;
            self.touch();
        }
        let is_taken = match clicked {
            Some(FileButton::Copy) => {
                let is_taken = looks.copy(&chosen);
                if is_taken {
                    self.overlay_look.copying = Some(chosen);
                }
                is_taken
            }
            Some(FileButton::Open) => looks.create_folder(),
            Some(FileButton::Reload) => {
                looks.reload();
                true
            }
            None => true,
        };
        if !is_taken {
            self.toast("Still waiting for the themes folder to answer…".to_owned());
        }
    }

    /// Every two seconds while the section can be seen, so that new files and faults appear without a click.
    fn read_overlay_folder(&mut self, ctx: &egui::Context) {
        let now = ctx.input(|input| input.time);
        // a window that comes back from the tray starts its clock anew
        let due = self.overlay_look.read_at.filter(|at| (*at..at + READ_EVERY).contains(&now));
        let at = due.unwrap_or_else(|| {
            self.overlay.looks().read_folder();
            self.overlay_look.read_at = Some(now);
            now
        });
        ui::repaint_in(ctx, std::time::Duration::from_secs_f64(at + READ_EVERY - now));
    }
}

/// Whether the folder has told enough to say that the chosen theme has no file.
fn is_gone(listed: Option<&[(String, Option<Problem>)]>, chosen: &str) -> bool {
    let Some(listed) = listed.filter(|_| is_valid(chosen)) else { return false };
    match listed.iter().find(|(id, _)| id == chosen) {
        Some((_, problem)) => problem.as_ref().is_some_and(|problem| problem.text == NO_FILE),
        // one of a full list can be one too many for it
        None => listed.len() < MAX_FILES,
    }
}

fn found_text(listed: Option<&[(String, Option<Problem>)]>, usable: usize) -> String {
    const SEEN: &str = "A saved change shows in the overlay after about two seconds.";
    let Some(listed) = listed else { return SEEN.to_owned() };
    let files = listed.iter().filter(|(_, problem)| problem.as_ref().is_none_or(|problem| problem.text != NO_FILE)).count();
    match files {
        0 => "No theme files yet. Copy this theme to start from one that works.".to_owned(),
        _ if usable == 0 => "None of the theme files can be used, see above. Copy this theme to start from one that works.".to_owned(),
        _ if listed.len() >= MAX_FILES => format!("Only the first {MAX_FILES} theme files are listed."),
        1 => format!("One theme file found. {SEEN}"),
        n => format!("{n} theme files found. {SEEN}"),
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;
    use std::time::{Duration, Instant};

    use eframe::egui::{vec2, Event, Modifiers, MouseWheelUnit, Rect, Vec2};

    use super::super::test_app::{Drawn, TestApp};
    use super::super::{SettingsTab, OPENED};
    use crate::overlay::looks::BUILTIN;
    use crate::overlay::Overlay;
    use crate::theme::files::tests::Folder;

    const RED: &str = ".card { color: red; }";
    const SIX: [&str; 6] = ["Waveform", "Fill", "Handover", "Outline", "Sleeve", "Classic"];
    const BUTTONS: [&str; 3] = ["Copy this theme", "Reload", "Open folder"];
    const NO_SUCH: &str = "there is no such file";
    const LYRICS_HELP: &str = "The line being sung above the card, for songs whose lyrics have times. With the lyrics from LRCLIB on, the songs you play are sent to lrclib.net while an overlay is open.";

    /// The overlay page of the settings with the themes in `dir`.
    fn open(window: Vec2, dir: &Path, chosen: &str) -> TestApp {
        let mut test = TestApp::new(window);
        test.app.overlay = Overlay::new(dir.to_owned());
        test.app.cfg.overlay_theme = chosen.to_owned();
        test.app.settings_open = true;
        test.app.settings_tab = SettingsTab::Overlay;
        test
    }

    fn settings<T: AsRef<[u8]>>(name: &str, files: &[(&str, T)], chosen: &str) -> (TestApp, Folder) {
        let folder = Folder::new(name, files);
        let mut test = open(vec2(1440.0, 900.0), &folder.0, chosen);
        // the first frame of a new window only measures it
        test.frame(vec![]);
        test.frame(vec![]);
        wait(&mut test);
        (test, folder)
    }

    /// Draws once the themes folder has answered.
    #[track_caller]
    fn wait(test: &mut TestApp) -> Drawn {
        let start = Instant::now();
        while test.app.overlay.looks().jobs() > 0 {
            assert!(start.elapsed() < Duration::from_secs(60), "the themes folder still does not answer");
            std::thread::sleep(Duration::from_millis(1));
        }
        test.frame(vec![])
    }

    /// Clicks without waiting for the folder.
    #[track_caller]
    fn press(test: &mut TestApp, label: &str) {
        let drawn = test.frame(vec![]);
        let place = drawn.texts(label).first().unwrap_or_else(|| panic!("there is no \"{label}\"")).center();
        // as a hand does, it rests before it presses: a tooltip opens meanwhile
        test.frame(vec![Event::PointerMoved(place)]);
        test.frame(vec![]);
        test.click(place);
    }

    #[track_caller]
    fn click(test: &mut TestApp, label: &str) -> Drawn {
        press(test, label);
        wait(test);
        test.frame(vec![])
    }

    fn toast(test: &TestApp) -> &str {
        test.app.toast.as_ref().map_or("", |(text, _)| text)
    }

    fn opened() -> Vec<String> {
        OPENED.with_borrow_mut(std::mem::take)
    }

    /// All that the page shows on the way down.
    fn scrolled_through(test: &mut TestApp) -> Vec<Drawn> {
        let center = Rect::from_min_size(Default::default(), test.window).center();
        let step = |_| {
            let wheel = Event::MouseWheel { unit: MouseWheelUnit::Point, delta: vec2(0.0, -60.0), modifiers: Modifiers::NONE };
            test.frame(vec![Event::PointerMoved(center), wheel]);
            wait(test)
        };
        (0..200).map(step).collect()
    }

    #[track_caller]
    fn marked<'a>(test: &mut TestApp, labels: &[&'a str]) -> Vec<&'a str> {
        let drawn = test.frame(vec![]);
        labels.iter().copied().filter(|label| drawn.is_marked(label)).collect()
    }

    #[test]
    fn a_theme_for_the_overlay_can_be_picked() {
        let (mut test, _folder) = settings("overlay-pick", &[("mine.css", RED)], "");
        let all: Vec<_> = SIX.into_iter().chain(["mine.css"]).collect();
        assert_eq!(marked(&mut test, &all), ["Waveform"]);
        let ids = BUILTIN.iter().map(|(id, ..)| *id).chain(["mine"]);
        // the default comes last, or a click on it would change nothing
        let mut picks: Vec<_> = all.iter().copied().zip(ids).collect();
        picks.rotate_left(1);
        for (label, id) in picks {
            test.app.dirty = false;
            click(&mut test, label);
            assert_eq!((test.app.cfg.overlay_theme.as_str(), test.app.dirty), (id, true), "{label}");
            assert_eq!(test.app.overlay.chosen_theme(), id, "the server is told");
            assert_eq!(marked(&mut test, &all), [label]);
        }
        for unknown in ["builtin:none", "No Such Theme"] {
            test.app.cfg.overlay_theme = unknown.into();
            assert_eq!(marked(&mut test, &all), ["Waveform"], "{unknown}");
        }
    }

    #[test]
    fn the_overlay_can_show_lyrics() {
        let (mut test, _folder) = settings::<&str>("overlay-lyrics", &[], "");
        let page = test.frame(vec![]);
        let top = |label: &str| page.texts(label).first().unwrap_or_else(|| panic!("there is no \"{label}\"")).top();
        assert!(top("Theme") < top("Lyrics") && top("Lyrics") < top("Theme files"));
        assert_eq!(page.texts(LYRICS_HELP).len(), 1);
        for is_on in [true, false] {
            test.app.dirty = false;
            click(&mut test, "Lyrics");
            assert_eq!((test.app.cfg.overlay_lyrics, test.app.dirty), (is_on, true));
        }
    }

    #[test]
    fn the_lyrics_have_an_address() {
        const ADDRESS: &str = "http://127.0.0.1:27272/?show=lyrics";
        let folder = Folder::new::<&str>("overlay-address", &[]);
        let mut test = open(vec2(1440.0, 900.0), &folder.0, "");
        (test.app.cfg.overlay_api, test.app.cfg.overlay_port) = (true, 27272);
        let at_the_end = |test: &mut TestApp| {
            let center = Rect::from_min_size(Default::default(), test.window).center();
            let wheel = Event::MouseWheel { unit: MouseWheelUnit::Point, delta: vec2(0.0, -9000.0), modifiers: Modifiers::NONE };
            test.frame(vec![]);
            test.frame(vec![Event::PointerMoved(center), wheel]);
            (0..40).map(|_| wait(test)).last().unwrap()
        };
        let page = at_the_end(&mut test);
        assert!(page.contains("http://127.0.0.1:27272/api/now"), "{:?}", test.app.overlay.error);
        assert!(page.texts("Lyrics only").is_empty() && !page.contains(ADDRESS), "without the overlay page");

        test.app.cfg.overlay = true;
        let page = at_the_end(&mut test);
        let top = |text: &str| page.texts(text).first().unwrap_or_else(|| panic!("there is no \"{text}\"")).top();
        assert!(top("http://127.0.0.1:27272/") < top("Lyrics only") && top(ADDRESS) < top("http://127.0.0.1:27272/api/now"));
        let row = top("Lyrics only");
        let button = page.texts("Copy").into_iter().find(|button| (row..row + 36.0).contains(&button.center().y));
        test.click(button.expect("the row has no button").center());
        assert_eq!((test.copied.as_slice(), toast(&test)), ([ADDRESS.to_owned()].as_slice(), "Address copied"));
    }

    #[test]
    fn the_lyrics_address_fits_into_a_small_window() {
        const ADDRESS: &str = "http://127.0.0.1:27273/?show=lyrics";
        // not 480 × 300 too: the rows of the addresses are cut off there
        let window = vec2(700.0, 500.0);
        let folder = Folder::new::<&str>("overlay-address-small", &[]);
        let mut test = open(window, &folder.0, "");
        (test.app.cfg.overlay, test.app.cfg.overlay_port) = (true, 27273);
        test.frame(vec![]);
        wait(&mut test);
        let row = scrolled_through(&mut test).iter().find_map(|drawn| {
            let title = drawn.texts("Lyrics only").first().copied()?;
            let button = drawn.texts("Copy").into_iter().find(|button| (title.top()..title.top() + 36.0).contains(&button.center().y))?;
            Some([title, button, *drawn.texts(ADDRESS).first()?])
        });
        for rect in row.expect("the row cannot be reached") {
            assert!(rect.left() >= 0.0 && rect.right() <= window.x, "{rect:?}");
        }
    }

    #[test]
    fn own_files_and_their_faults_are_listed() {
        let broken = format!("{}.card {{", "\n".repeat(11));
        let files = [("mine.css", RED), ("my-card.css", &broken), ("notes.css.txt", RED), ("My Card.css", RED)];
        let (mut test, _folder) = settings("overlay-faults", &files, "");
        let page = test.frame(vec![]);
        assert_eq!(page.texts("mine.css").len(), 1);
        for name in ["my-card.css", "notes.css.txt", "My Card.css"] {
            assert!(page.texts(name).is_empty(), "{name} can be picked");
        }
        for fault in [
            "my-card.css: line 12: this \"{\" is never closed",
            "notes.css.txt: a theme file has to end in \".css\"",
            "My Card.css: the file name may only have small letters",
            "4 theme files found.",
        ] {
            assert!(page.contains(fault), "{fault}");
        }
        assert!(!page.contains(NO_SUCH));

        test.app.cfg.overlay_theme = "my-card".into();
        assert_eq!(marked(&mut test, &["mine.css", "my-card.css"]), ["my-card.css"], "the one in use stays");
    }

    #[test]
    fn a_chosen_file_that_is_gone_is_shown_and_named() {
        const GONE: &str = "gone.css: there is no such file. The overlay shows the last version that worked, or Waveform.";
        let (mut test, folder) = settings("overlay-gone", &[("mine.css", RED)], "gone");
        assert_eq!(marked(&mut test, &["gone.css", "mine.css"]), ["gone.css"]);
        assert!(test.frame(vec![]).contains(GONE));

        // one that a page is showing is told by the folder too
        test.app.cfg.overlay_theme = "mine".into();
        test.app.overlay.looks().css("mine");
        fs::remove_file(folder.0.join("mine.css")).unwrap();
        click(&mut test, "Reload");
        assert_eq!(marked(&mut test, &["mine.css"]), ["mine.css"]);
        let page = test.frame(vec![]);
        assert_eq!(page.containing(NO_SUCH).len(), 1);
        assert!(page.contains("mine.css: there is no such file. The overlay shows"));
    }

    #[test]
    fn no_file_is_called_gone_without_reason() {
        let folder = Folder::new("overlay-early", &[("mine.css", RED)]);
        let mut test = open(vec2(1440.0, 900.0), &folder.0, "mine");
        let looks = test.app.overlay.looks().clone();
        let hanging = looks.hang();
        test.frame(vec![]);
        assert_eq!(marked(&mut test, &["mine.css"]), ["mine.css"]);
        assert!(!test.frame(vec![]).contains(NO_SUCH), "before the folder has answered");
        drop(hanging);

        let mut files: Vec<(String, &str)> = (0..100).map(|i| (format!("a{i:03}.css"), RED)).collect();
        files.push(("zz.css".into(), RED));
        let files: Vec<(&str, &str)> = files.iter().map(|(name, text)| (name.as_str(), *text)).collect();
        let (mut test, _folder) = settings("overlay-many", &files, "zz");
        let page = scrolled_through(&mut test);
        let says = |text: &str| page.iter().any(|drawn| drawn.contains(text));
        assert!(says("Only the first 100 theme files are listed.") && says("zz.css"));
        assert!(!says(NO_SUCH), "it is one too many to be listed");
    }

    #[test]
    fn a_copy_is_picked_and_the_folder_opened() {
        let (mut test, folder) = settings("overlay-copy", &[("own.css", RED)], "builtin:fill");
        let dir = folder.0.join("new/overlay");
        test.app.overlay = Overlay::new(dir.clone());
        test.app.dirty = false;
        click(&mut test, "Copy this theme");
        assert_eq!(toast(&test), "Copied to fill-copy.css");
        assert_eq!((test.app.cfg.overlay_theme.as_str(), test.app.dirty), ("fill-copy", true));
        assert_eq!(test.app.overlay.chosen_theme(), "fill-copy");
        assert_eq!(opened(), [dir.to_string_lossy()]);
        assert_eq!(fs::read_to_string(dir.join("fill-copy.css")).unwrap(), BUILTIN[1].2);
        assert_eq!(marked(&mut test, &["Fill", "fill-copy.css"]), ["fill-copy.css"]);
        assert!(!test.frame(vec![]).contains(NO_SUCH));

        click(&mut test, "Copy this theme");
        assert_eq!(test.app.cfg.overlay_theme, "fill-copy-copy", "{}", toast(&test));
        opened();

        let empty = folder.0.join("empty");
        test.app.overlay = Overlay::new(empty.clone());
        click(&mut test, "Open folder");
        assert!(empty.is_dir());
        assert_eq!(opened(), [empty.to_string_lossy()]);

        test.app.overlay = Overlay::new(folder.0.join("own.css"));
        click(&mut test, "Copy this theme");
        assert!(toast(&test).starts_with("Could not copy the theme: "), "{}", toast(&test));
        click(&mut test, "Open folder");
        assert!(toast(&test).starts_with("Could not open the themes folder: "), "{}", toast(&test));
        assert_eq!((test.app.cfg.overlay_theme.as_str(), opened()), ("fill-copy-copy", Vec::new()));
    }

    #[test]
    fn a_choice_made_while_copying_stays() {
        for is_closed in [false, true] {
            let (mut test, folder) = settings::<&str>("overlay-meanwhile", &[], "");
            let looks = test.app.overlay.looks().clone();
            let hanging = looks.hang();
            press(&mut test, "Copy this theme");
            press(&mut test, "Sleeve");
            assert_eq!(toast(&test), "");
            press(&mut test, "Copy this theme");
            assert_eq!(toast(&test), "Still waiting for the themes folder to answer…");
            test.app.settings_open = !is_closed;
            drop(hanging);
            wait(&mut test);
            assert_eq!(toast(&test), "Copied to waveform-copy.css", "settings closed: {is_closed}");
            assert_eq!(test.app.cfg.overlay_theme, "builtin:sleeve");
            assert!(folder.0.join("waveform-copy.css").is_file() && !folder.0.join("sleeve-copy.css").exists());
            assert_eq!(opened(), [folder.0.to_string_lossy()]);
        }
    }

    #[test]
    fn the_folder_is_read_only_while_the_section_is_seen() {
        let (mut test, folder) = settings::<&str>("overlay-seen", &[], "");
        test.app.playing = false;
        test.step = 0.5;
        let save = |name: &str| fs::write(folder.0.join(name), RED).unwrap();
        let listed = |test: &TestApp| test.app.overlay.looks().listed().unwrap().len();
        let pass = |test: &mut TestApp, frames| (0..frames).for_each(|_| drop(wait(test)));

        save("late.css");
        pass(&mut test, 1);
        assert_eq!(listed(&test), 0, "it is not read all the time");
        pass(&mut test, 5);
        assert_eq!(listed(&test), 1);
        assert_eq!(wait(&mut test).texts("late.css").len(), 1);

        let leave: [fn(&mut TestApp); 4] = [
            |test| test.app.settings_tab = SettingsTab::System,
            |test| test.app.settings_open = false,
            |test| test.app.window_hidden = true,
            |test| test.viewport.minimized = Some(true),
        ];
        for (i, leave) in leave.into_iter().enumerate() {
            leave(&mut test);
            pass(&mut test, 1);
            save(&format!("other{i}.css"));
            pass(&mut test, 10);
            assert_eq!(listed(&test), i + 1, "nobody looks at the section: {i}");
            (test.app.settings_open, test.app.settings_tab) = (true, SettingsTab::Overlay);
            (test.app.window_hidden, test.viewport.minimized) = (false, None);
            pass(&mut test, 2);
            assert_eq!(listed(&test), i + 2, "{i}");
        }
    }

    #[test]
    fn the_folder_is_not_read_for_a_section_that_is_scrolled_away() {
        let folder = Folder::new("overlay-scrolled", &[("mine.css", RED)]);
        let mut test = open(vec2(700.0, 500.0), &folder.0, "");
        test.step = 0.5;
        test.frame(vec![]);
        wait(&mut test);
        let listed = |test: &TestApp| test.app.overlay.looks().listed().unwrap().len();
        let wheel = |test: &mut TestApp, by: f32| {
            let at = Rect::from_min_size(Default::default(), test.window).center();
            let turn = Event::MouseWheel { unit: MouseWheelUnit::Point, delta: vec2(0.0, by), modifiers: Modifiers::NONE };
            (0..20).for_each(|_| drop(test.frame(vec![Event::PointerMoved(at), turn.clone()])));
            (0..5).for_each(|_| drop(wait(test)));
        };

        wheel(&mut test, -400.0);
        assert!(!wait(&mut test).contains("Theme files"), "the section has to be out of sight");
        fs::write(folder.0.join("late.css"), RED).unwrap();
        (0..10).for_each(|_| drop(wait(&mut test)));
        assert_eq!(listed(&test), 1);

        wheel(&mut test, 400.0);
        assert_eq!(listed(&test), 2);
    }

    #[test]
    fn the_help_names_all_that_the_api_tells() {
        let (mut test, _folder) = settings::<&str>("overlay-look-help", &[], "");
        let page = scrolled_through(&mut test);
        assert!(page.iter().any(|drawn| drawn.contains("{playing, position, duration, progress, track, next, quality}")));
    }

    #[test]
    fn the_help_names_the_options_for_lyrics() {
        let (mut test, _folder) = settings::<&str>("overlay-lyrics-help", &[], "");
        let page = scrolled_through(&mut test);
        for options in ["?lyrics=1 or ?lyrics=0", "?show=lyrics"] {
            assert!(page.iter().any(|drawn| drawn.contains(options)), "{options}");
        }
    }

    #[test]
    fn the_section_fits_into_a_small_window() {
        let own: Vec<String> = (0..30).map(|i| format!("a-theme-with-a-very-long-file-name-{i:02}.css")).collect();
        let mut files: Vec<(&str, &str)> = own.iter().map(|name| (name.as_str(), RED)).collect();
        files.push(("broken-with-a-very-long-file-name-too.css", ".card {"));
        for window in [vec2(480.0, 300.0), vec2(700.0, 500.0)] {
            let folder = Folder::new("overlay-small", &files);
            let mut test = open(window, &folder.0, "");
            test.frame(vec![]);
            wait(&mut test);
            let labels: Vec<&str> = SIX.into_iter().chain(own.iter().map(String::as_str)).chain(BUTTONS).chain(["Lyrics", LYRICS_HELP]).collect();
            let page = scrolled_through(&mut test);
            for label in &labels {
                let rect = page.iter().find_map(|drawn| drawn.texts(label).first().copied());
                let rect = rect.unwrap_or_else(|| panic!("{window:?}: \"{label}\" cannot be reached"));
                assert!(rect.left() >= 0.0 && rect.right() <= window.x, "{window:?}: {label} at {rect:?}");
            }
            let fault = page.iter().find_map(|drawn| drawn.containing("broken-with-a-very-long").first().copied()).expect("the fault cannot be reached");
            assert!(fault.left() >= 0.0 && fault.right() <= window.x, "{window:?}: {fault:?}");
        }
    }
}
