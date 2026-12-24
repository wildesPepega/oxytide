//! The fonts of the design in use: when egui gets them, and what happens if it has no room for them.

use std::num::NonZeroUsize;
use std::path::Path;
use std::sync::mpsc::{channel, Receiver, TryRecvError};
use std::sync::Arc;

use eframe::egui::{self, FontDefinitions};

use super::pieces::{empty_texture, used_rows, LargeText, TEXTURE_LIMIT};
use super::App;
use crate::theme::fonts::{self, Loaded, WIDEST};
use crate::theme::read::{glass, Design};

/// The largest text of the app itself, in points. The sizes in a theme file are limited one by one.
const LARGEST: f32 = 64.0;
/// Pixels of the font texture that one frame can use with the fonts of a theme.
const MOST: usize = 2 * TEXTURE_LIMIT;

pub(super) struct ThemeFonts {
    design: Arc<Design>,
    files: Loaded,
    /// Large files take longer than a frame.
    next: Option<(Arc<Design>, Receiver<Loaded>)>,
    /// egui uses them from its next pass on.
    are_new: bool,
    /// Pixels per point, and the largest texture that the graphics card can have.
    screen: (f32, usize),
    /// The font texture of this screen is too small for them.
    no_room: bool,
    /// What the last pass has left of the texture.
    rows: usize,
    was_full: bool,
}

impl ThemeFonts {
    pub fn new() -> Self {
        Self {
            design: glass().clone(),
            files: Loaded::default(),
            next: None,
            are_new: false,
            screen: (1.0, 2048),
            no_room: false,
            rows: 0,
            was_full: false,
        }
    }

    /// For a window that has not drawn anything yet.
    pub fn set_up(&mut self, ctx: &egui::Context) {
        ctx.set_fonts(self.definitions());
        self.have_changed(ctx);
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
        let has_own = !self.no_room && !self.files.is_empty();
        // Two to find out that there is no room for them, and one more to draw without them.
        let passes = if has_own { 4 } else { 2 };
        ctx.options_mut(|options| {
            options.max_passes = NonZeroUsize::new(passes).unwrap_or(NonZeroUsize::MIN);
            // egui would draw letters on a new screen before anyone can look at its size.
            options.preload_font_glyphs = !has_own;
        });
        ctx.request_repaint();
    }

    /// Whether the fonts of `design` have arrived in this pass.
    fn follow(&mut self, ctx: &egui::Context, design: &Arc<Design>, dir: &Path) -> bool {
        let wanted = self.next.as_ref().map_or(&self.design, |(next, _)| next);
        if !Arc::ptr_eq(wanted, design) {
            let (send, files) = channel();
            if design.fonts.has_files() {
                let (dir, fonts, ctx) = (dir.to_owned(), design.fonts.clone(), ctx.clone());
                let check = move || {
                    let _ = send.send(Loaded::new(&dir, &fonts));
                    ctx.request_repaint();
                };
                if let Err(error) = std::thread::Builder::new().name("theme-fonts".into()).spawn(check) {
                    eprintln!("Theme fonts: {error}");
                }
            } else {
                let _ = send.send(Loaded::default());
            }
            self.next = Some((design.clone(), files));
        }
        let files = match self.next.as_ref().map(|(_, files)| files.try_recv()) {
            None | Some(Err(TryRecvError::Empty)) => return false,
            Some(files) => files.unwrap_or_default(),
        };
        if let Some((design, _)) = self.next.take() {
            (self.design, self.files) = (design, files);
        }
        true
    }

    #[cfg(test)]
    pub fn are_loading(&self) -> bool {
        self.next.is_some() || self.are_new
    }

    /// What is wrong with the fonts of `design`.
    pub fn problems(&self, design: &Arc<Design>) -> Vec<String> {
        if !Arc::ptr_eq(design, &self.design) {
            return Vec::new();
        }
        let no_room = (self.no_room && !self.files.is_empty())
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
            self.fonts.was_full = false;
            self.large_text = LargeText::default();
            self.lyrics_view.forget_layout();
            self.drawer_lyrics.forget_layout();
        }
        let screen = ctx.fonts(|fonts| (fonts.pixels_per_point(), fonts.max_texture_side()));
        let has_arrived = self.fonts.follow(ctx, &self.design, &self.themes.dir);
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
        let rows = used_rows(ctx);
        let is_large = rows * width(ctx) > TEXTURE_LIMIT;
        if is_large {
            empty_texture(ctx);
        }
        if is_large || rows < self.fonts.rows {
            self.large_text.texture_is_empty();
        }
        true
    }

    /// After everything is drawn. When the texture is full, egui draws over the letters that are in it.
    pub(super) fn check_font_texture(&mut self, ctx: &egui::Context) {
        if !has_theme_fonts(ctx) {
            return;
        }
        self.fonts.rows = used_rows(ctx);
        let is_full = ctx.fonts(|fonts| fonts.font_atlas_fill_ratio()) >= 1.0 || self.fonts.rows * width(ctx) > MOST;
        // The pass after a full one begins with an empty texture.
        if is_full && self.fonts.was_full {
            self.fonts.no_room = true;
            self.fonts.set(ctx);
        } else {
            self.fonts.was_full = is_full;
        }
        if is_full {
            ctx.request_discard("the font texture was full");
        }
    }
}

/// Of the font texture.
fn width(ctx: &egui::Context) -> usize {
    ctx.fonts(|fonts| fonts.font_image_size()[0])
}

fn has_theme_fonts(ctx: &egui::Context) -> bool {
    ctx.fonts(|fonts| fonts::are_of_a_theme(fonts.lock().fonts.definitions()))
}

#[cfg(test)]
mod tests {
    use eframe::egui::{vec2, Color32, FontFamily, FontId, Shape};

    use super::super::pieces::Drawer;
    use super::super::test_app::{song, Drawn, TestApp};
    use super::super::SettingsTab;
    use super::*;
    use crate::model::{Lyrics, Track};
    use crate::theme::files::tests::Folder;
    use crate::theme::read::read;
    use crate::theme::test_fonts::{boxes, outline, outlined, real, true_type};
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
        let today = families.clone().map(|family| letter_width(&without, &family, 'A'));
        test.wait_for_fonts();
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

        test.app.cfg.theme.clear();
        test.wait_for_fonts();
        assert!(!has_own(&test) && letter_width(&test, &FontFamily::Proportional, 'A') == today[0]);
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
    fn other_fonts_make_everything_be_measured_again() {
        let fit = VIEWS.replace("size = 40", "size = \"fit\"") + "[main.controls]\n";
        let (mut test, folder) = with_fonts("measured-again", &[("text.ttf", real()), ("strong.ttf", real())], &fit);
        let lines = |test: &mut TestApp| {
            (test.app.now_open, test.app.info_for) = (true, Some(2));
            test.app.lyrics = Some(Lyrics { plain: String::new(), synced: vec![(0.0, "iiii iiii iiii".into()), (150.0, "iiii".into())] });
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
                test.app.open_playlist.as_mut().unwrap().tracks = (100..140).map(chinese_song).collect();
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
                    test.app.lyrics = Some(Lyrics { plain, synced: if round % 2 == 0 { synced } else { Vec::new() } });
                    look(&mut test, "the main view");
                    test.app.now_open = true;
                    look(&mut test, "the detail view");
                    test.app.now_open = false;
                    for what in [Drawer::Queue, Drawer::Text, Drawer::Library] {
                        test.app.open_drawer(what);
                        look(&mut test, &format!("{what:?} in the drawer"));
                    }
                    test.app.drawer = None;
                }
                if side >= 8192 {
                    assert!(has_own(&test), "the theme's fonts are not used: {case}");
                }
                assert!(largest <= MOST, "{largest} pixels: {case}");
            }
        }
    }

    #[test]
    fn fonts_that_the_texture_cannot_hold_are_left_out() {
        let huge = true_type(&(' '..='\u{17f}').zip(1..).collect::<Vec<_>>(), &vec![outline(&[[0, -700, 6900, 2700]]); 0x160]);
        let files = [("a.ttf", huge.clone()), ("b.ttf", huge.clone()), ("c.ttf", huge)];
        for (size, side, pixels_per_point, fits) in [
            ("400", 2048, 1.0, true),
            ("400", 2048, 4.0, false),
            ("400", 16384, 4.0, true),
            ("90", 8192, 4.0, true),
            ("\"fit\"", 2048, 2.0, false),
            ("\"fit\"", 8192, 3.0, true),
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
        // The same window on another screen.
        (test.texture_side, test.pixels_per_point) = (2048, 16.0);
        test.frame(vec![]);
        test.frame(vec![]);
        assert!(!has_own(&test));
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
            // One frame can go beyond the limit.
            let most = TEXTURE_LIMIT / 16384 * 5 / 4;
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
        test.app.lyrics = Some(Lyrics { plain, synced: Vec::new() });
        test.frame(vec![]);
        assert!(!has_own(&test));
        assert!(problems(&mut test).contains("do not fit into the font texture"));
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
        test.app.cfg.theme.clear();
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
