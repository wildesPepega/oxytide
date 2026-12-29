//! The fonts of the design in use: when egui gets them, and what happens if it has no room for them.

use std::num::NonZeroUsize;
use std::path::Path;
use std::sync::mpsc::{channel, Receiver, TryRecvError};
use std::sync::Arc;

use eframe::egui::{self, FontDefinitions};

use super::pieces::{empty_texture, used_rows, LargeText, FULL, TEXTURE_LIMIT};
use super::App;
use crate::theme::fonts::{self, Loaded, WIDEST};
use crate::theme::read::{glass, Design};

/// The largest text of the app itself, in points. The sizes in a theme file are limited one by one.
const LARGEST: f32 = 64.0;
/// The font texture with the fonts of a theme is at most this wide and high. One frame can fill it before
/// anyone can look, so its square is what a theme can take in memory.
const LARGEST_SIDE: usize = 8192;
/// If this many frames in a row fill the texture, the second pass of each can hold the letters and the first
/// one of the next cannot. Nothing would end that. Fast scrolling fills it a few times as well.
const MOST_FILLED: usize = 8;

pub(super) struct ThemeFonts {
    design: Arc<Design>,
    files: Loaded,
    /// The check of a design's files, which can take longer than a frame. There is never more than one.
    check: Option<(Arc<Design>, Receiver<Loaded>)>,
    /// Even if they are the same files as before.
    must_check: bool,
    /// egui uses them from its next pass on.
    are_new: bool,
    /// The largest texture that the graphics card can have.
    card: usize,
    /// Pixels per point, and the largest side that the font texture can have.
    screen: (f32, usize),
    /// The font texture of this screen is too small for them.
    no_room: bool,
    was_full: bool,
    /// Frames in a row whose first pass has filled the texture.
    filled: usize,
}

impl ThemeFonts {
    pub fn new() -> Self {
        Self {
            design: glass().clone(),
            files: Loaded::default(),
            check: None,
            must_check: false,
            are_new: false,
            card: 2048,
            screen: (1.0, 2048),
            no_room: false,
            was_full: false,
            filled: 0,
        }
    }

    /// For a window that has not drawn anything yet.
    pub fn set_up(&mut self, ctx: &egui::Context) {
        ctx.set_fonts(self.definitions());
        self.have_changed(ctx);
    }

    /// egui hears about the graphics card in the first frame only.
    pub fn limit_texture(&mut self, input: &mut egui::RawInput) {
        if let Some(side) = &mut input.max_texture_side {
            self.card = *side;
            *side = self.side();
        }
    }

    fn has_own(&self) -> bool {
        !self.no_room && self.needs_room()
    }

    fn needs_room(&self) -> bool {
        !self.files.is_empty() || self.design.fonts.has_shipped()
    }

    fn side(&self) -> usize {
        if self.has_own() { self.card.min(LARGEST_SIDE) } else { self.card }
    }

    fn definitions(&self) -> FontDefinitions {
        if self.no_room { crate::ui::default_fonts() } else { fonts::definitions(&self.design, &self.files) }
    }

    fn set(&mut self, ctx: &egui::Context) {
        if fonts::set(ctx, self.definitions()) {
            self.have_changed(ctx);
        }
    }

    fn have_changed(&mut self, ctx: &egui::Context) {
        self.are_new = true;
        let has_own = self.has_own();
        // Two to find out that there is no room for them, one to draw without them, and one more each time
        // that a view asks for it.
        let passes = if has_own { 6 } else { 2 };
        let side = self.side();
        ctx.input_mut(|input| input.max_texture_side = side);
        ctx.options_mut(|options| {
            options.max_passes = NonZeroUsize::new(passes).unwrap_or(NonZeroUsize::MIN);
            // egui would draw letters on a new screen before anyone can look at its size.
            options.preload_font_glyphs = !has_own;
        });
        ctx.request_repaint();
    }

    /// Someone wants to be sure that the present files are used.
    pub fn check_again(&mut self) {
        self.must_check = true;
    }

    /// Whether the fonts of `design` have arrived in this pass.
    fn follow(&mut self, design: &Arc<Design>, dir: &Path) -> bool {
        if let Some((checked, files)) = &self.check {
            match files.try_recv() {
                Err(TryRecvError::Empty) => {}
                files if Arc::ptr_eq(checked, design) || design.fonts.are_known(&checked.fonts) => {
                    (self.design, self.files, self.check) = (design.clone(), files.unwrap_or_default(), None);
                    return true;
                }
                // Another one was picked since.
                _ => self.check = None,
            }
        }
        if !design.fonts.has_files() {
            self.must_check = false;
            if Arc::ptr_eq(&self.design, design) {
                return false;
            }
            (self.design, self.files) = (design.clone(), Loaded::default());
            return true;
        }
        if !self.must_check && (Arc::ptr_eq(&self.design, design) || design.fonts.are_known(&self.design.fonts)) {
            // There can be room for the same fonts in another design.
            let is_new = !Arc::ptr_eq(&self.design, design);
            self.design = design.clone();
            return is_new;
        }
        if self.check.is_none() {
            self.must_check = false;
            let (send, files) = channel();
            let (dir, fonts) = (dir.to_owned(), design.fonts.clone());
            let check = move || {
                let _ = send.send(Loaded::new(&dir, &fonts));
                crate::wake::wake();
            };
            if let Err(error) = std::thread::Builder::new().name("theme-fonts".into()).spawn(check) {
                log::warn!("theme fonts: {error}");
            }
            self.check = Some((design.clone(), files));
        }
        false
    }

    #[cfg(test)]
    pub fn are_loading(&self) -> bool {
        self.check.is_some() || self.are_new
    }

    /// What is wrong with the fonts of `design`.
    pub fn problems(&self, design: &Arc<Design>) -> Vec<String> {
        if !Arc::ptr_eq(design, &self.design) {
            return Vec::new();
        }
        let no_room = (self.no_room && self.needs_room())
            .then(|| "The letters of its fonts do not fit into the font texture of this graphics card".to_owned());
        self.files.problems().chain(no_room).collect()
    }
}

/// egui panics over a letter that is wider than its texture. It rounds font sizes to whole pixels, which can
/// make the widest one a little wider.
fn is_too_small((pixels_per_point, side): (f32, usize)) -> bool {
    const ROUNDED: f32 = 16.0;
    LARGEST * pixels_per_point * WIDEST + ROUNDED > side as f32
}

impl App {
    /// Before anything is drawn. If this returns false, nothing can be drawn in this pass.
    pub(super) fn follow_theme_fonts(&mut self, ctx: &egui::Context) -> bool {
        if std::mem::take(&mut self.fonts.are_new) {
            (self.fonts.was_full, self.fonts.filled) = (false, 0);
            self.large_text = LargeText::default();
            self.lyrics_view.forget_layout();
            self.drawer_lyrics.forget_layout();
            self.stage.ribbon = Default::default();
        }
        let screen = (ctx.pixels_per_point(), self.fonts.card.min(LARGEST_SIDE));
        let has_arrived = self.fonts.follow(&self.design, &self.themes.dir);
        if has_arrived || self.fonts.screen != screen {
            self.fonts.screen = screen;
            self.fonts.no_room = is_too_small(screen);
            self.fonts.set(ctx);
        }
        if !has_theme_fonts(ctx) {
            return true;
        }
        if is_too_small(screen) {
            ctx.request_discard("the theme's fonts are too large for this screen");
            return false;
        }
        true
    }

    /// After everything is drawn. When the texture is full, egui draws over the letters that are in it.
    pub(super) fn check_font_texture(&mut self, ctx: &egui::Context) {
        if !has_theme_fonts(ctx) {
            return;
        }
        let (rows, side) = (used_rows(ctx), ctx.fonts(|fonts| fonts.max_texture_side()));
        // egui draws everything again in every frame that starts with more than its own limit.
        let is_full = rows as f32 > FULL * side as f32 || rows * side > TEXTURE_LIMIT;
        if ctx.output(|output| output.num_completed_passes) == 0 {
            self.fonts.filled = if is_full { self.fonts.filled + 1 } else { 0 };
        }
        if !is_full {
            self.fonts.was_full = false;
            return;
        }
        // egui would upload the texture of this pass as well.
        empty_texture(ctx);
        self.large_text.texture_is_empty();
        ctx.request_discard("the font texture was full");
        if std::mem::replace(&mut self.fonts.was_full, true) || self.fonts.filled == MOST_FILLED {
            self.fonts.no_room = true;
            self.fonts.set(ctx);
        }
    }
}

fn has_theme_fonts(ctx: &egui::Context) -> bool {
    ctx.fonts(|fonts| fonts::are_of_a_theme(fonts.lock().fonts.definitions()))
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use eframe::egui::{vec2, Color32, Event, FontFamily, FontId, Shape};

    use super::super::pieces::{Drawer, WallKind};
    use super::super::test_app::{song, Drawn, TestApp};
    use super::super::SettingsTab;
    use super::*;
    use crate::model::{Lyrics, Playlist, Track};
    use crate::theme::files::tests::Folder;
    use crate::theme::read::read;
    use crate::theme::test_fonts::{boxes, edited, outline, outlined, real, sized_boxes, true_type};
    use crate::ui::{self, icons};

    const VIEWS: &str = r#"[main]
columns = ["1fr", "300"]
rows = ["1fr", "60", "60", "60", "88", "44"]
layout = """
content queue
title title
artist artist
time time
controls controls
settings settings
"""
[main.title]
font = "strong"
size = 40
[main.artist]
size = 20
[main.time]
font = "display"
size = 40
"#;

    /// With `files` in its themes folder, and a theme that uses the first three as text, strong and display.
    fn with_fonts(name: &str, files: &[(&str, Vec<u8>)], more: &str) -> (TestApp, Folder) {
        let folder = Folder::new(name, files);
        let fonts: String = ["text", "strong", "display"].iter().zip(files).map(|(role, (file, _))| format!("{role} = {{ family = \"{file}\" }}\n")).collect();
        let mut test = TestApp::new(vec2(1440.0, 900.0));
        test.app.themes.dir = folder.0.clone();
        test.pick(read(&format!("format = 2\nname = \"Fonts\"\n[fonts]\n{fonts}{more}")).unwrap());
        (test, folder)
    }

    fn chinese() -> Vec<u8> {
        let letters: Vec<(char, u16)> = ('\u{4e00}'..='\u{9fff}').map(|letter| (letter, 1)).collect();
        true_type(&letters, &[outline(&[[20, -180, 980, 780]])])
    }

    /// `count` letters of [`chinese`] that no other `start` has.
    fn words(start: usize, count: usize) -> String {
        let letter = |at: usize| char::from_u32(0x4e00 + (at % 0x5200) as u32).unwrap();
        (0..count).map(|at| letter(start * 1000 + at)).collect()
    }

    fn chinese_song(id: u64) -> Track {
        let artist = serde_json::from_value(serde_json::json!({"id": id, "name": words(id as usize * 3 + 1, 20)})).unwrap();
        Track { title: words(id as usize * 3, 40), artist: Some(artist), ..song(id) }
    }

    fn letter_width(test: &TestApp, family: &FontFamily, letter: char) -> f32 {
        test.ctx.fonts(|fonts| fonts.glyph_width(&FontId::new(100.0, family.clone()), letter))
    }

    fn has_own(test: &TestApp) -> bool {
        has_theme_fonts(&test.ctx)
    }

    /// No letter was drawn over another one.
    #[track_caller]
    fn assert_readable(test: &TestApp, case: &str) {
        let full = test.ctx.fonts(|fonts| fonts.font_atlas_fill_ratio());
        assert!(full < 1.0, "the font texture is full: {case}");
    }

    fn problems(test: &mut TestApp) -> Drawn {
        (test.app.settings_open, test.app.settings_tab) = (true, SettingsTab::Appearance);
        test.frame(vec![]);
        test.frame(vec![])
    }

    #[test]
    fn a_view_uses_three_fonts_from_the_folder() {
        let families = [FontFamily::Proportional, ui::strong_family(), ui::display_family()];
        let (mut test, _folder) = with_fonts("three-fonts", &[("text.ttf", boxes("Artis 2")), ("strong.ttf", real()), ("display.otf", outlined())], VIEWS);
        let mut without = TestApp::new(vec2(1440.0, 900.0));
        without.frame(vec![]);
        let settings = |test: &TestApp| test.ctx.options(|options| (options.preload_font_glyphs, options.max_passes.get()));
        assert_eq!((settings(&without), settings(&test)), ((true, 2), (true, 2)));
        let today = families.clone().map(|family| letter_width(&without, &family, 'A'));
        test.wait_for_fonts();
        assert!(!settings(&test).0 && settings(&test).1 > 2);
        let now = families.clone().map(|family| letter_width(&test, &family, 'A'));
        assert_eq!([now[0], now[2]], [100.0, 100.0]);
        assert!((now[1] - 60.2).abs() < 0.5 && (today[1] - now[1]).abs() > 3.0, "{now:?} instead of {today:?}");

        let drawn = test.frame(vec![]);
        // Boxes that are as wide as the font size.
        assert!((drawn.texts("Artist 2")[0].width() - 8.0 * 20.0).abs() < 1.0);
        // Without the empty sides of the outer letters, like `texts`.
        let title = test.ctx.fonts(|fonts| fonts.layout_no_wrap("Song 2".into(), FontId::new(40.0, ui::strong_family()), Color32::WHITE).mesh_bounds.width());
        assert!((drawn.texts("Song 2")[0].width() - title).abs() < 1.0);
        assert!((drawn.texts("1:40 / 3:20")[0].width() - 11.0 * 40.0).abs() < 1.0);
        for family in families.into_iter().chain([ui::fill_family(), ui::bold_family()]) {
            let font = FontId::new(20.0, family);
            assert!(test.ctx.fonts(|fonts| fonts.has_glyphs(&font, icons::PLAY) && fonts.has_glyphs(&font, "✔é")), "{font:?}");
        }

        test.app.cfg.theme = crate::theme::files::GLASS.into();
        test.wait_for_fonts();
        assert!(!has_own(&test) && letter_width(&test, &FontFamily::Proportional, 'A') == today[0]);
        assert_eq!(settings(&test), (true, 2));
    }

    #[test]
    fn shipped_fonts_are_there_at_once_for_a_design_that_names_them() {
        let own = |test: &TestApp| -> Vec<String> {
            test.ctx.fonts(|fonts| fonts.lock().fonts.definitions().font_data.keys().filter(|name| name.starts_with("theme/")).cloned().collect())
        };
        let widths = |test: &TestApp| [FontFamily::Proportional, ui::strong_family(), ui::display_family()].map(|family| letter_width(test, &family, 'M'));
        let settings = |test: &TestApp| test.ctx.options(|options| (options.preload_font_glyphs, options.max_passes.get()));
        let mut test = TestApp::new(vec2(1440.0, 900.0));
        test.frame(vec![]);
        assert_eq!((own(&test), settings(&test)), (vec![], (true, 2)));
        let today = widths(&test);

        let fonts = "[fonts]\ntext = { family = \"Onest\" }\nstrong = { family = \"Onest\", weight = 650 }\ndisplay = { family = \"Unbounded\" }\n";
        test.pick(read(&format!("format = 2\nname = \"Shipped\"\n{fonts}{VIEWS}")).unwrap());
        test.frame(vec![]);
        assert!(test.app.fonts.check.is_none(), "there is no file to wait for");
        test.frame(vec![]);
        assert_eq!(own(&test), ["theme/Onest-Regular", "theme/Onest-SemiBold", "theme/Unbounded-Bold"]);
        assert_eq!(settings(&test), (false, 6));
        let now = widths(&test);
        assert!(now.iter().zip(today).all(|(now, today)| (now - today).abs() > 0.2), "{now:?} instead of {today:?}");
        assert!(now[2] > now[1] && now[1] > now[0], "{now:?}");
        for family in [FontFamily::Proportional, ui::strong_family(), ui::display_family()] {
            assert!(test.ctx.fonts(|fonts| fonts.has_glyphs(&FontId::new(20.0, family.clone()), icons::PLAY)), "{family:?}");
        }
        assert!(!problems(&mut test).contains("font texture"));

        (test.texture_side, test.pixels_per_point) = (2048, 16.0);
        test.frame(vec![]);
        test.frame(vec![]);
        assert!(!has_own(&test) && problems(&mut test).contains("do not fit into the font texture"));
        (test.texture_side, test.pixels_per_point) = (8192, 1.0);
        test.app.cfg.theme = crate::theme::files::GLASS.into();
        test.wait_for_fonts();
        assert_eq!((own(&test), settings(&test), widths(&test)), (vec![], (true, 2), today));
    }

    #[test]
    fn a_shipped_font_goes_with_a_file() {
        let folder = Folder::new("shipped-and-file", &[("own.ttf", boxes("M"))]);
        let mut test = TestApp::new(vec2(1440.0, 900.0));
        test.app.themes.dir = folder.0.clone();
        test.pick(read(&format!("format = 2\nname = \"Both\"\n[fonts]\ntext = {{ family = \"own.ttf\" }}\ndisplay = {{ family = \"Unbounded\" }}\n{VIEWS}")).unwrap());
        test.wait_for_fonts();
        let width = |family: &FontFamily| letter_width(&test, family, 'M');
        assert_eq!(width(&FontFamily::Proportional), 100.0);
        assert!(width(&ui::display_family()) > width(&ui::strong_family()));
    }

    #[test]
    fn a_theme_without_fonts_of_its_own_changes_nothing() {
        let mut test = TestApp::new(vec2(1440.0, 900.0));
        let texture = |test: &TestApp| test.ctx.fonts(|fonts| Arc::as_ptr(&fonts.texture_atlas()) as usize);
        test.frame(vec![]);
        let before = texture(&test);
        test.pick(read(&format!("format = 2\nname = \"No fonts\"\n{VIEWS}")).unwrap());
        for _ in 0..5 {
            test.frame(vec![]);
        }
        assert_eq!(texture(&test), before);
        assert_eq!(test.ctx.options(|options| options.max_passes.get()), 2);
    }

    #[test]
    fn a_broken_font_is_named_and_the_default_takes_its_place() {
        let (mut test, _folder) = with_fonts("one-broken", &[("text.ttf", real()), ("strong.ttf", b"no font".to_vec())], VIEWS);
        test.wait_for_fonts();
        assert!((letter_width(&test, &FontFamily::Proportional, 'i') - 60.2).abs() < 0.5);
        assert!(letter_width(&test, &ui::strong_family(), 'i') < 40.0);
        let drawn = problems(&mut test);
        assert!(drawn.contains("strong.ttf: it is damaged, or no font at all") && !drawn.contains("text.ttf:"));
    }

    #[test]
    fn letters_that_a_font_leaves_empty_are_drawn_in_the_default_font() {
        let letters: Vec<(char, u16)> = (' '..='~').map(|letter| (letter, if letter == '|' { 1 } else { 2 })).collect();
        let (mut test, _folder) = with_fonts("empty-letters", &[("a.ttf", true_type(&letters, &[outline(&[[20, -180, 980, 780]]), vec![]]))], VIEWS);
        test.wait_for_fonts();
        let drawn = |test: &TestApp, text: &str| {
            let galley = test.ctx.fonts(|fonts| fonts.layout_no_wrap(text.into(), FontId::new(14.0, FontFamily::Proportional), Color32::WHITE));
            galley.rows.iter().map(|row| row.visuals.mesh.vertices.len() / 4).sum::<usize>()
        };
        assert!(has_own(&test));
        assert_eq!((drawn(&test, "Reload"), drawn(&test, "1:40"), drawn(&test, "|")), (6, 4, 1));
        assert!(problems(&mut test).contains("a.ttf: left out 93 letters that are empty"));
    }

    #[test]
    fn other_fonts_make_everything_be_measured_again() {
        let fit = VIEWS.replace("size = 40", "size = \"fit\"") + "[main.controls]\n";
        let (mut test, folder) = with_fonts("measured-again", &[("text.ttf", real()), ("strong.ttf", real())], &fit);
        let lines = |test: &mut TestApp| {
            (test.app.now_open, test.app.info_for) = (true, Some(2));
            test.app.lyrics = Some(Lyrics { word_times: Vec::new(), plain: String::new(), synced: vec![(0.0, "iiii iiii iiii".into()), (150.0, "iiii".into())] });
            test.frame(vec![]);
            let drawn = test.frame(vec![]);
            test.app.now_open = false;
            let mut words = drawn.texts("iiii");
            words.sort_by(|a, b| a.top().total_cmp(&b.top()).then(a.left().total_cmp(&b.left())));
            words
        };
        let check = |test: &mut TestApp, wide: bool| {
            test.wait_for_fonts();
            let title = test.frame(vec![]).texts("Song 2").iter().map(|rect| rect.height()).fold(0.0, f32::max);
            assert!((35.0..=60.1).contains(&title), "{title} of 60 points");
            let words = lines(test);
            let step = words.windows(2).map(|pair| pair[1].left() - pair[0].left()).fold(0.0, f32::max);
            let one = words[0].width();
            assert!(step > one && step < 1.7 * one, "a word is {one} wide and the next one {step} further");
            assert_eq!(one > 70.0, wide, "{one}");
        };
        check(&mut test, false);
        std::fs::write(folder.0.join("text.ttf"), boxes("i ")).unwrap();
        std::fs::write(folder.0.join("strong.ttf"), boxes("Song 2")).unwrap();
        let again = Design::clone(&test.app.design);
        test.pick(again);
        check(&mut test, true);
    }

    #[test]
    fn thousands_of_letters_stay_readable() {
        let (_, folder) = with_fonts("chinese", &[("a.ttf", chinese()), ("b.ttf", chinese()), ("c.ttf", chinese())], VIEWS);
        for side in [2048, 8192, 16384] {
            for pixels_per_point in [1.0, 2.0, 3.0, 4.0] {
                let case = format!("{side} wide, {pixels_per_point} pixels per point");
                let (mut test, own) = with_fonts("chinese-app", &[("a.ttf", vec![]), ("b.ttf", vec![]), ("c.ttf", vec![])], VIEWS);
                drop(own);
                test.app.themes.dir = folder.0.clone();
                (test.texture_side, test.pixels_per_point) = (side, pixels_per_point);
                test.wait_for_fonts();
                (test.app.cfg.sidebar_expanded, test.app.queue_open) = (true, true);
                test.open_songs(40);
                *test.songs() = (100..140).map(chinese_song).collect();
                test.app.queue = (1..40).map(chinese_song).collect();
                let mut largest = 0;
                let mut look = |test: &mut TestApp, what: &str| {
                    for _ in 0..4 {
                        test.frame(vec![]);
                        assert_readable(test, &format!("{what}, {case}"));
                        largest = largest.max(test.ctx.fonts(|fonts| fonts.font_image_size()).iter().product());
                    }
                };
                for round in 0..6 {
                    test.app.current = Some(chinese_song(round + 1));
                    test.app.info_for = test.app.current.as_ref().map(|track| track.id);
                    let line = |at: usize| (at as f64, [words(at * 7, 12), words(at * 7 + 1, 12), words(at * 7 + 2, 12)].join(" "));
                    let synced: Vec<(f64, String)> = (0..200).map(line).collect();
                    // All of it is laid out in every frame. No song has more different letters than this.
                    let plain = synced[..20].iter().map(|(_, line)| format!("{line}\n")).collect::<String>().repeat(10);
                    test.app.lyrics = Some(Lyrics { word_times: Vec::new(), plain, synced: if round % 2 == 0 { synced } else { Vec::new() } });
                    look(&mut test, "the main view");
                    test.app.now_open = true;
                    look(&mut test, "the detail view");
                    test.app.now_open = false;
                    for what in [Drawer::Queue, Drawer::Text] {
                        test.app.open_drawer(what);
                        look(&mut test, &format!("{what:?} in the drawer"));
                    }
                    test.app.drawer = None;
                    let list = |n: usize| Playlist { uuid: format!("p{n}"), title: words((round as usize * 40 + n) * 3 + 2, 40), ..Default::default() };
                    test.app.playlists = (0..40).map(list).collect();
                    test.app.open_wall(WallKind::Playlists);
                    look(&mut test, "the wall");
                    let name = test.app.playlists[0].title.clone();
                    let at = test.frame(vec![]).texts(&name)[0].center();
                    test.frame(vec![Event::PointerMoved(at)]);
                    look(&mut test, "a name on the wall");
                    assert_eq!(test.app.pointed.as_ref().map(|pointed| pointed.title.as_str()), Some(name.as_str()), "{case}");
                    test.frame(vec![Event::PointerGone]);
                    test.app.close_wall();
                    look(&mut test, "the wall closes");
                }
                if side >= 8192 {
                    assert!(has_own(&test), "the theme's fonts are not used: {case}");
                }
                assert!(largest <= TEXTURE_LIMIT, "{largest} pixels: {case}");
            }
        }
    }

    #[test]
    fn fonts_that_the_texture_cannot_hold_are_left_out() {
        // A font can have only a few that are this large.
        let glyph = |letter: char| if "The quick brown fox ÄÖÜßöü".contains(letter) { 1 } else { 2 };
        let huge = true_type(&('!'..='\u{17f}').map(|letter| (letter, glyph(letter))).collect::<Vec<_>>(), &[outline(&[[0, -700, 6900, 2700]]), outline(&[[0, 0, 300, 300]])]);
        let files = [("a.ttf", huge.clone()), ("b.ttf", huge.clone()), ("c.ttf", huge)];
        for (size, side, pixels_per_point, fits) in [
            ("400", 2048, 1.0, true),
            ("400", 2048, 4.0, false),
            ("400", 16384, 4.0, false),
            ("60", 16384, 2.0, true),
            ("90", 8192, 1.0, true),
            ("90", 8192, 4.0, false),
            ("\"fit\"", 2048, 2.0, false),
            ("\"fit\"", 8192, 1.0, true),
        ] {
            let (mut test, _folder) = with_fonts("huge-letters", &files, &VIEWS.replace("size = 40", &format!("size = {size}")));
            (test.texture_side, test.pixels_per_point) = (side, pixels_per_point);
            test.wait_for_fonts();
            test.open_songs(40);
            for round in 0..12 {
                test.app.current = Some(Track { title: format!("{} ÄÖÜ {round}", "The quick brown fox"), ..song(round) });
                (test.app.now_open, test.app.settings_open) = (round % 3 == 0, round % 4 == 3);
                test.frame(vec![]);
                assert_readable(&test, &format!("{size}, {side} wide, {pixels_per_point} pixels per point, round {round}"));
                assert!(has_own(&test) || !fits, "{size}, {side} wide, {pixels_per_point} pixels per point, round {round}");
            }
        }

        // Only a few letters, but each takes a row of the texture.
        let (mut test, _folder) = with_fonts("few-huge-letters", &files, &VIEWS.replacen("size = 40", "size = 170", 1).replace("size = 40", "size = 20"));
        test.wait_for_fonts();
        test.app.current = Some(Track { title: "Äßöü".into(), ..song(1) });
        for _ in 0..4 {
            test.frame(vec![]);
            assert!(has_own(&test));
            assert_readable(&test, "few huge letters");
        }

        let (mut test, _folder) = with_fonts("no-room", &files, VIEWS);
        (test.texture_side, test.pixels_per_point) = (8192, 2.0);
        test.wait_for_fonts();
        assert!(has_own(&test));
        // The same window on other screens. The second one could hold the letters if its texture was not limited.
        for screen in [(2048, 16.0), (16384, 30.0)] {
            (test.texture_side, test.pixels_per_point) = screen;
            test.frame(vec![]);
            test.frame(vec![]);
            assert!(!has_own(&test) && is_too_small(test.app.fonts.screen));
        }
        assert!(problems(&mut test).contains("do not fit into the font texture"));
        (test.texture_side, test.pixels_per_point) = (8192, 2.0);
        test.frame(vec![]);
        test.frame(vec![]);
        assert!(has_own(&test));
        assert!(!problems(&mut test).contains("do not fit into the font texture"));
    }

    #[test]
    fn lists_that_change_do_not_fill_the_texture() {
        for is_winamp in [false, true] {
            let (mut test, _folder) = with_fonts("other-lists", &[("a.ttf", chinese())], VIEWS);
            (test.texture_side, test.pixels_per_point) = (16384, 4.0);
            test.wait_for_fonts();
            (test.app.queue_open, test.app.cfg.winamp.enabled) = (true, is_winamp);
            let most = TEXTURE_LIMIT / LARGEST_SIDE;
            let mut drawn = 0;
            for round in 0..80 {
                test.app.queue = (round * 40 + 1..round * 40 + 40).map(chinese_song).collect();
                let before = used_rows(&test.ctx);
                test.frame(vec![]);
                let rows = used_rows(&test.ctx);
                drawn += rows.saturating_sub(before);
                assert!(has_own(&test) && rows <= most, "{rows} rows in round {round}, {is_winamp}");
            }
            assert!(drawn > most, "only {drawn} rows were drawn, {is_winamp}");
        }
    }

    #[test]
    fn a_frame_that_needs_too_much_of_a_large_texture_gets_the_default_fonts() {
        let (mut test, _folder) = with_fonts("whole-alphabet", &[("a.ttf", chinese())], VIEWS);
        (test.texture_side, test.pixels_per_point) = (16384, 4.0);
        test.wait_for_fonts();
        test.app.current = Some(song(2));
        (test.app.now_open, test.app.info_for) = (true, Some(2));
        let plain = (0..20).map(|line| words(line, 1000) + "\n").collect();
        test.app.lyrics = Some(Lyrics { word_times: Vec::new(), plain, synced: Vec::new() });
        test.frame(vec![]);
        assert!(!has_own(&test));
        assert!(problems(&mut test).contains("do not fit into the font texture"));
    }

    /// The app with letters that are all boxes of this size, in font sizes, and with large text and long lists.
    fn with_boxes(name: &str, wide: i16, high: i16, side: usize, pixels_per_point: f32) -> (TestApp, Folder) {
        let letters: Vec<(char, u16)> = ('!'..='\u{24f}').chain('\u{4e00}'..='\u{9fff}').map(|letter| (letter, 1)).collect();
        let font = true_type(&letters, &[outline(&[[20, 0, wide, high]])]);
        let (mut test, folder) = with_fonts(name, &[("a.ttf", font.clone()), ("b.ttf", font.clone()), ("c.ttf", font)], VIEWS);
        (test.texture_side, test.pixels_per_point) = (side, pixels_per_point);
        test.wait_for_fonts();
        assert_eq!(test.app.fonts.files.problems().next(), None);
        test.open_songs(40);
        (test.app.cfg.sidebar_expanded, test.app.queue_open) = (true, true);
        (test, folder)
    }

    #[test]
    fn letters_are_drawn_only_once_while_nothing_changes() {
        let mut own = 0;
        for (side, pixels_per_point) in [(2048, 1.0), (2048, 2.0), (2048, 3.0), (2048, 4.0), (4096, 2.0), (8192, 3.0), (16384, 1.5), (16384, 4.0)] {
            for size in (500..=1700).step_by(120) {
                let (mut test, _folder) = with_boxes("boxes-again", size, size, side, pixels_per_point);
                *test.songs() = (100..140).map(chinese_song).collect();
                test.app.current = Some(song(2));
                (test.app.now_open, test.app.info_for) = (true, Some(2));
                let plain = (0..60).map(|line| words(line, 20) + "\n").collect();
                test.app.lyrics = Some(Lyrics { word_times: Vec::new(), plain, synced: Vec::new() });
                test.frame(vec![]);
                test.frame(vec![]);
                own += usize::from(has_own(&test));
                for _ in 0..3 {
                    let again = test.frame(vec![]).font_images;
                    assert!(again.is_empty(), "{again:?} for boxes of {size}, {side} wide, {pixels_per_point} pixels per point");
                }
            }
        }
        assert!((40..88).contains(&own), "{own} of 88 have their own fonts");
    }

    /// Boxes that are `size` thousandths of the font size wide and high, each this far from the last one.
    fn overlapping(size: i16, advance: u16) -> Vec<u8> {
        let letters: Vec<(char, u16)> = ('!'..='\u{24f}').chain('\u{4e00}'..='\u{9fff}').map(|letter| (letter, 1)).collect();
        edited(&true_type(&letters, &[outline(&[[0, 0, size, size]])]), b"hmtx", |hmtx| {
            hmtx.chunks_mut(4).for_each(|glyph| glyph[..2].copy_from_slice(&advance.to_be_bytes()));
        })
    }

    #[test]
    fn letters_that_nearly_fit_are_not_drawn_twice_in_every_frame() {
        // On this screen, only the second pass of a frame can hold them.
        const LARGE: &str = r#"[main]
columns = ["1fr", "300"]
rows = ["1fr", "250", "250", "60", "60", "60", "44"]
layout = """
content queue
title title
artist artist
time time
lyrics lyrics
controls controls
settings settings
"""
[main.title]
font = "strong"
size = "fit"
[main.artist]
font = "display"
size = "fit"
[main.time]
font = "display"
size = 100
[main.lyrics]
style = "line"
font = "text"
size = 100
"#;
        let font = overlapping(1700, 50);
        let (mut test, _folder) = with_fonts("nearly", &[("a.ttf", font.clone()), ("b.ttf", font.clone()), ("c.ttf", font)], LARGE);
        // Found by trying: two letters more or fewer on the screen can call for another number.
        (test.texture_side, test.pixels_per_point) = (16384, 3.09);
        test.wait_for_fonts();
        test.open_songs(40);
        // the switch for Mix on the page of a playlist would take the room of some letters
        test.app.open_playlist.as_mut().unwrap().uuid = "album:1".into();
        (test.app.cfg.sidebar_expanded, test.app.queue_open) = (true, true);
        *test.songs() = (300..340).map(chinese_song).collect();
        test.app.queue = (400..440).map(chinese_song).collect();
        test.app.current = Some(chinese_song(200));
        let again = (0..MOST_FILLED + 6).map(|_| !test.frame(vec![]).font_images.is_empty()).collect::<Vec<_>>();
        assert_eq!(again[MOST_FILLED + 3..], [false; 3], "{again:?}");
        assert!(again[..MOST_FILLED - 1].iter().all(|again| *again), "another scene is needed here: {again:?}");
        assert!(!has_own(&test) && problems(&mut test).contains("do not fit into the font texture"));
    }

    #[test]
    fn a_change_of_the_theme_can_make_room_for_its_fonts() {
        let theme = |main: &str| format!("format = 2\nname = \"Own\"\n[fonts]\ntext = {{ family = \"a.ttf\" }}\n{main}");
        let large = theme(VIEWS);
        let small = theme(&VIEWS.replace("content queue", "content content"));
        let folder = Folder::new("makes-room", &[("own.toml", large.as_bytes()), ("a.ttf", &overlapping(1600, 300))]);
        let mut test = TestApp::new(vec2(1440.0, 900.0));
        (test.texture_side, test.pixels_per_point) = (2048, 3.0);
        test.app.themes.dir = folder.0.clone();
        test.app.cfg.theme = "own".into();
        test.app.themes.read("own");
        test.wait_for_themes();
        test.wait_for_fonts();
        test.open_songs(40);
        *test.songs() = (100..140).map(chinese_song).collect();
        test.app.queue = (1..40).map(chinese_song).collect();
        test.app.queue_open = true;
        test.after_seconds(2);
        test.frame(vec![]);
        assert!(!has_own(&test), "another scene is needed here");
        std::fs::write(folder.0.join("own.toml"), small).unwrap();
        test.after_seconds(2);
        for _ in 0..4 {
            test.frame(vec![]);
        }
        assert!(has_own(&test) && test.app.fonts.problems(&test.app.design).is_empty());
    }

    #[test]
    fn the_font_texture_takes_little_memory() {
        let mut given_up = 0;
        for (high, side, pixels_per_point) in [(2900, 2048, 4.0), (2900, 2048, 1.0), (900, 4096, 4.0), (2900, 16384, 4.0), (2900, 16384, 2.0), (900, 16384, 4.0)] {
            for wide in [1000, 200] {
                let (mut test, _folder) = with_boxes("boxes-memory", wide, high, side, pixels_per_point);
                for round in 0..6 {
                    *test.songs() = (round * 40..round * 40 + 40).map(chinese_song).collect();
                    test.app.now_open = round % 3 == 2;
                    let images = test.frame(vec![]).font_images;
                    let pixels: usize = images.iter().map(|[wide, high]| wide * high).sum();
                    assert!(pixels <= TEXTURE_LIMIT * 21 / 20, "{images:?} for boxes of {wide} x {high}, {side} wide, {pixels_per_point} pixels per point, round {round}");
                }
                given_up += usize::from(!has_own(&test));
            }
        }
        assert!((1..12).contains(&given_up), "{given_up} of 12 have the default fonts");
    }

    #[test]
    fn the_font_texture_is_never_higher_than_the_graphics_card_allows() {
        for side in [2048, 4096] {
            let (mut test, _folder) = with_boxes("boxes-height", 900, 900, side, 1.0);
            test.frame(vec![]);
            let rows = used_rows(&test.ctx);
            let height = |test: &TestApp| test.ctx.fonts(|fonts| fonts.font_image_size()[1]);
            // Up to the last row, where egui makes it twice as high.
            let atlas = test.ctx.fonts(|fonts| fonts.texture_atlas());
            atlas.lock().allocate((side, side - rows - 1));
            drop(atlas);
            assert_eq!(height(&test), 2 * side);
            let images = test.frame(vec![]).font_images;
            assert!(images.iter().all(|[_, high]| *high <= side), "{images:?}");
            assert!(height(&test) <= side && has_own(&test));
        }
    }

    #[test]
    fn no_letter_counts_as_drawn_after_the_texture_was_emptied() {
        let (mut test, _folder) = with_boxes("boxes-emptied", 900, 900, 2048, 1.0);
        assert!(has_own(&test) && test.app.large_text.holds_letters());
        let (rows, atlas) = (used_rows(&test.ctx), test.ctx.fonts(|fonts| fonts.texture_atlas()));
        atlas.lock().allocate((2048, 2048 - rows - 1));
        drop(atlas);
        test.app.check_font_texture(&test.ctx);
        assert!(used_rows(&test.ctx) < rows && !test.app.large_text.holds_letters());
    }

    #[test]
    fn only_themes_with_fonts_have_a_smaller_texture() {
        let (mut test, _folder) = with_fonts("side", &[("a.ttf", real())], VIEWS);
        test.texture_side = 16384;
        let side = |test: &TestApp| (test.ctx.fonts(|fonts| fonts.max_texture_side()), test.ctx.input(|input| input.max_texture_side));
        test.frame(vec![]);
        assert_eq!(side(&test), (16384, 16384));
        test.wait_for_fonts();
        assert_eq!(side(&test), (LARGEST_SIDE, LARGEST_SIDE));
        test.texture_side = 4096;
        test.frame(vec![]);
        assert_eq!(side(&test), (4096, 4096));
        test.texture_side = 16384;
        test.frame(vec![]);
        test.app.cfg.theme = crate::theme::files::GLASS.into();
        test.wait_for_fonts();
        assert_eq!(side(&test), (16384, 16384));
    }

    #[test]
    fn one_check_runs_and_only_the_last_pick_waits() {
        let (mut test, _folder) = with_fonts("picks", &[("a.ttf", real()), ("b.ttf", boxes("a"))], VIEWS);
        let named = |file: &str| read(&format!("format = 2\nname = \"F\"\n[fonts]\ntext = {{ family = \"{file}\" }}")).unwrap();
        // A check that takes as long as the test wants.
        let (slow, (send, files)) = (Arc::new(named("a.ttf")), channel());
        test.app.fonts.check = Some((slow.clone(), files));
        for file in ["a.ttf", "missing.ttf", "a.ttf", "b.ttf"] {
            test.pick(named(file));
            test.frame(vec![]);
            assert!(Arc::ptr_eq(&test.app.fonts.check.as_ref().unwrap().0, &slow), "a second check has started");
            assert!(!has_own(&test));
        }
        send.send(Loaded::new(&test.app.themes.dir, &slow.fonts)).unwrap();
        test.frame(vec![]);
        assert!(test.app.fonts.check.as_ref().is_none_or(|(design, _)| Arc::ptr_eq(design, &test.app.design)));
        test.wait_for_fonts();
        assert_eq!(letter_width(&test, &FontFamily::Proportional, 'a'), 100.0);

        // Today's fonts need no check, so they do not wait for one.
        let (_send, files) = channel();
        test.app.fonts.check = Some((slow, files));
        test.app.cfg.theme = crate::theme::files::GLASS.into();
        test.frame(vec![]);
        test.frame(vec![]);
        assert!(!has_own(&test));
    }

    #[test]
    fn a_check_wakes_the_window_that_is_open_at_its_end() {
        let (mut test, _folder) = with_fonts("wakes", &[("a.ttf", boxes("a"))], VIEWS);
        let new = egui::Context::default();
        let (send, woken) = channel();
        new.set_request_repaint_callback(move |_| {
            if std::thread::current().name() == Some("theme-fonts") {
                let _ = send.send(());
            }
        });
        let start = Instant::now();
        while woken.try_recv().is_err() {
            assert!(start.elapsed() < Duration::from_secs(10), "it waits for something else to draw");
            // Other tests open and close windows too, and egui says nothing if one of them has woken this one
            // just before, so there is more than one check.
            crate::wake::set_window(Some(new.clone()));
            test.app.fonts.check_again();
            test.frame(vec![]);
            let _ = new.run(Default::default(), |_| {});
            std::thread::sleep(Duration::from_millis(1));
        }
        crate::wake::set_window(None);
    }

    const COLORED: &str = "format = 2\nname = \"Own\"\n[fonts]\ntext = { family = \"a.ttf\" }\n[colors]\nrecipe = \"duo\"\nsource = \"fixed\"\ndark = \"#101010\"\nmid = \"#b8321a\"\nlight = \"#f0f0f0\"\n";

    /// The theme [`COLORED`] in a folder that the app looks at. Its font has letters `wide` thousandths of the
    /// font size wide.
    fn watched(name: &str, wide: u16) -> (TestApp, Folder) {
        let folder = Folder::new(name, &[("own.toml", COLORED.as_bytes()), ("a.ttf", &sized_boxes(wide, 1100))]);
        let mut test = TestApp::new(vec2(1440.0, 900.0));
        test.app.themes.dir = folder.0.clone();
        test.app.cfg.theme = "own".into();
        test.app.themes.read("own");
        test.wait_for_themes();
        test.wait_for_fonts();
        test.after_seconds(2);
        assert_eq!(width(&test), f32::from(wide) / 10.0);
        (test, folder)
    }

    fn width(test: &TestApp) -> f32 {
        letter_width(test, &FontFamily::Proportional, 'a')
    }

    #[test]
    fn new_colors_alone_check_no_font_and_keep_the_texture() {
        let (mut test, folder) = watched("new-colors", 500);
        // A check would find another font, but nobody can see from outside that the file has changed.
        let file = folder.0.join("a.ttf");
        let time = std::fs::metadata(&file).unwrap().modified().unwrap();
        std::fs::write(&file, sized_boxes(800, 1100)).unwrap();
        std::fs::File::options().write(true).open(&file).unwrap().set_modified(time).unwrap();
        let (before, rows) = (test.app.design.clone(), used_rows(&test.ctx));
        for color in ["#1ab832", "#321ab8"] {
            std::fs::write(folder.0.join("own.toml"), COLORED.replace("#b8321a", color)).unwrap();
            test.after_seconds(2);
            test.wait_for_fonts();
            assert!(test.app.design.colors != before.colors && Arc::ptr_eq(&test.app.fonts.design, &test.app.design));
            assert_eq!(width(&test), 50.0);
            assert!(used_rows(&test.ctx) >= rows, "the texture was emptied");
        }

        // Someone who asks for it gets the present file.
        test.app.themes.read("own");
        test.wait_for_themes();
        test.wait_for_fonts();
        assert_eq!(width(&test), 80.0);
    }

    #[test]
    fn a_font_that_changes_during_a_check_is_not_lost() {
        let (mut test, folder) = watched("change-in-check", 500);
        let save = |wide: u16, color: &str| {
            std::fs::write(folder.0.join("a.ttf"), sized_boxes(wide, 1100)).unwrap();
            std::fs::write(folder.0.join("own.toml"), COLORED.replace("#b8321a", color)).unwrap();
        };
        // With and without other colours at the same time.
        for (wide, color) in [(600, "#b8321a"), (700, "#1ab832")] {
            // A check of the font before, which takes as long as the test wants.
            let (checked, before) = (test.app.design.clone(), Loaded::new(&folder.0, &test.app.design.fonts));
            let (send, files) = channel();
            test.app.fonts.check = Some((checked.clone(), files));
            save(wide, color);
            test.after_seconds(2);
            assert!(!test.app.design.fonts.are_known(&checked.fonts));
            assert!(Arc::ptr_eq(&test.app.fonts.check.as_ref().unwrap().0, &checked), "a second check has started");
            send.send(before).unwrap();
            test.wait_for_fonts();
            assert_eq!(width(&test), f32::from(wide) / 10.0);
        }

        // Other colours alone take the answer of the check that is under way.
        let (checked, present) = (test.app.design.clone(), Loaded::new(&folder.0, &test.app.design.fonts));
        let (send, files) = channel();
        test.app.fonts.check = Some((checked, files));
        test.app.fonts.design = glass().clone();
        std::fs::write(folder.0.join("own.toml"), COLORED).unwrap();
        test.after_seconds(2);
        send.send(present).unwrap();
        test.frame(vec![]);
        assert!(test.app.fonts.check.is_none() && Arc::ptr_eq(&test.app.fonts.design, &test.app.design));
    }

    #[test]
    fn high_letters_are_measured_only_in_sizes_that_the_texture_can_hold() {
        // Two that are high and narrow, and low ones between them that fill a row of the texture.
        let glyphs = [vec![outline(&[[0, 0, 100, 3500]]); 2], vec![outline(&[[0, 0, 950, 50]]); 8]].concat();
        let (mut test, _folder) = with_fonts("high-letters", &[("a.ttf", true_type(&"acbdefghij".chars().zip(1..).collect::<Vec<_>>(), &glyphs))], VIEWS);
        test.wait_for_fonts();
        let mut text = LargeText::default();
        text.fit(&test.ctx, "title", vec![vec!["abdefghijc".into()]], FontFamily::Proportional, vec2(1e6, 1e6));
        assert!((100.0..400.0).contains(&text.fitted_size("title")), "{}", text.fitted_size("title"));
    }

    #[test]
    fn another_screen_and_another_theme_in_one_frame() {
        let (mut test, _folder) = with_fonts("two-changes", &[("a.ttf", real())], VIEWS);
        (test.texture_side, test.pixels_per_point) = (2048, 6.0);
        test.wait_for_fonts();
        assert!(!has_own(&test));
        (test.texture_side, test.pixels_per_point) = (8192, 2.0);
        test.app.cfg.theme = crate::theme::files::GLASS.into();
        for _ in 0..3 {
            test.frame(vec![]);
            assert!(!has_own(&test));
        }
    }

    #[test]
    fn winamps_look_works_with_the_fonts_of_a_theme() {
        let (mut test, _folder) = with_fonts("winamp", &[("a.ttf", chinese()), ("b.ttf", real())], VIEWS);
        test.app.queue = (1..30).map(|id| Track { title: words(id as usize, 4), ..song(id) }).collect();
        test.app.cfg.winamp.enabled = true;
        test.wait_for_fonts();
        let drawn = test.frame(vec![]);
        assert!(test.app.winamp.is_some() && has_own(&test));
        assert!(drawn.contains(&words(3, 4)));
        assert_readable(&test, "Winamp");
        assert!(drawn.shapes.iter().any(|clipped| matches!(clipped.shape, Shape::Mesh(_))));
    }
}
