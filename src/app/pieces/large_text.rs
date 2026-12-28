//! Text that is as large as its area, and how large text can be before it fills egui's font texture.

use std::collections::{BTreeMap, BTreeSet};

use eframe::egui::epaint::text::Fonts;
use eframe::egui::{self, vec2, Color32, FontFamily, FontId, Vec2};

use super::font_texture::{self, Letter, Shapes, Texture, ALWAYS};
use crate::theme::parts::TEXT_SIZE;
use crate::theme::read::{LARGE_TEXT, MAX_LARGE_SIZES};

const SMALLEST: f32 = 12.0;
const STEP: f32 = 4.0;
/// Kerning can make a text narrower than all its letters, but no font comes close to this.
const KERNED: f32 = 0.8;

#[cfg(test)]
thread_local! {
    /// How often a size was looked for.
    static LOOKED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// The steps in which fitted texts were laid out.
    static TRIED: std::cell::RefCell<Vec<usize>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// What a text element shows: parts side by side.
pub type Parts = Vec<String>;

/// Parts side by side in one font and size.
#[derive(Clone, PartialEq)]
pub struct Text {
    pub family: FontFamily,
    pub size: f32,
    pub parts: Parts,
    /// At most this many times the width of the window can be seen of it.
    pub windows: f32,
}

#[derive(Default)]
pub struct LargeText {
    /// By the names of the elements.
    fitted: BTreeMap<String, Fitted>,
    shapes: Shapes,
    /// For the texts that have a size of their own, and for the fitted ones.
    limits: [Limit; 2],
    /// What was drawn into this texture since it was last emptied.
    held: BTreeSet<Letter>,
    texture: Option<Texture>,
}

struct Fitted {
    texts: Vec<Parts>,
    family: FontFamily,
    texture: Texture,
    step: usize,
    needed: Vec2,
    /// What the next larger size would need, unless this one is the largest.
    next: Option<Vec2>,
}

impl Fitted {
    fn new(ctx: &egui::Context, texts: Vec<Parts>, family: FontFamily, texture: Texture, room: Vec2, last_step: usize) -> Self {
        let (side, definitions) = ctx.fonts(|fonts| (fonts.max_texture_side(), fonts.lock().fonts.definitions().clone()));
        let lay_out = |step: usize| {
            #[cfg(test)]
            TRIED.with_borrow_mut(|tried| tried.push(step));
            // egui draws every letter that it measures. In fonts of their own, the sizes that are only tried
            // are gone afterwards.
            let fonts = Fonts::new(texture.pixels_per_point, side, definitions.clone());
            let width_and_height = |text: &String| fonts.layout_no_wrap(text.clone(), FontId::new(size_of(step), family.clone()), Color32::WHITE).size();
            let beside = |all: Vec2, one: Vec2| vec2(all.x + one.x, all.y.max(one.y));
            texts.iter().map(|parts| parts.iter().map(width_and_height).fold(Vec2::ZERO, beside)).fold(Vec2::ZERO, Vec2::max)
        };
        let mut known = BTreeMap::new();
        let mut needed = |step: usize| *known.entry(step).or_insert_with(|| lay_out(step));
        let mut step = 0;
        for _ in 0..2 {
            let share = (room / needed(step).max(Vec2::splat(1.0))).min_elem();
            step = (((size_of(step) * share - SMALLEST) / STEP).max(0.0) as usize).min(last_step);
        }
        while step > 0 && !fits(needed(step), room) {
            step -= 1;
        }
        while step < last_step && fits(needed(step + 1), room) {
            step += 1;
        }
        let next = (step < last_step).then(|| needed(step + 1));
        let needed = needed(step);
        Self { texts, family, texture, step, needed, next }
    }

    fn is_right(&self, texts: &[Parts], family: &FontFamily, texture: Texture, room: Vec2) -> bool {
        (&self.family, self.texture) == (family, texture)
            && self.texts == texts
            && (self.step == 0 || fits(self.needed, room))
            && self.next.is_none_or(|next| !fits(next, room))
    }
}

fn size_of(step: usize) -> f32 {
    SMALLEST + STEP * step as f32
}

fn fits(needed: Vec2, room: Vec2) -> bool {
    needed.x <= room.x && needed.y <= room.y
}

/// How some texts have to be drawn so that they fit into the font texture.
struct Limit {
    asked: Option<Asked>,
    /// No text is larger than this.
    size: f32,
    letters: BTreeSet<Letter>,
    /// Up to where a text can be seen in a font and size, if not to its end.
    seen: BTreeMap<(FontFamily, u32, String), usize>,
}

#[derive(PartialEq)]
struct Asked {
    texts: Vec<Text>,
    texture: Texture,
    /// Its width.
    window: f32,
    rows: usize,
    /// What else has to fit into the rows.
    others: BTreeSet<Letter>,
}

impl Default for Limit {
    fn default() -> Self {
        Self { asked: None, size: *TEXT_SIZE.end(), letters: BTreeSet::new(), seen: BTreeMap::new() }
    }
}

impl Limit {
    fn new(ctx: &egui::Context, shapes: &mut Shapes, asked: Asked) -> Self {
        if asked.is_little() {
            let large = asked.texts.iter().filter(|text| text.size > LARGE_TEXT);
            let letters = large.flat_map(|text| text.letters().map(|letter| (text.family.clone(), text.size.to_bits(), letter))).collect();
            return Self { asked: Some(asked), letters, ..Self::default() };
        }
        let limit = asked.largest(ctx, shapes);
        let mut letters = BTreeSet::new();
        let mut seen = BTreeMap::new();
        for text in &asked.texts {
            let size = text.size.min(limit);
            for (part, end) in text.parts.iter().zip(text.look(size, asked.window, shapes, &mut letters)) {
                // Another element may show more of the same text.
                let known = seen.entry((text.family.clone(), size.to_bits(), part.clone())).or_insert(end);
                *known = end.max(*known);
            }
        }
        seen.retain(|(_, _, text), end| *end < text.len());
        Self { asked: Some(asked), size: limit, letters, seen }
    }
}

impl Asked {
    /// Nothing has to be measured then.
    fn is_little(&self) -> bool {
        if self.texture.has_theme_fonts {
            return false;
        }
        let pixels = |text: &Text| text.size * self.texture.pixels_per_point;
        let area: f32 = self.texts.iter().map(|text| pixels(text).powi(2) * text.letters().count() as f32).sum();
        self.texts.iter().all(|text| pixels(text) <= self.rows as f32 / 4.0) && area <= self.texture.pixels() as f32 / 8.0
    }

    /// The largest size, in steps, at which the texts fit if none is larger.
    fn largest(&self, ctx: &egui::Context, shapes: &mut Shapes) -> f32 {
        #[cfg(test)]
        LOOKED.set(LOOKED.get() + 1);
        shapes.learn(ctx, self.texts.iter().flat_map(|text| text.letters().map(|letter| (&text.family, letter))));
        let fits = |step: usize| {
            let mut letters = self.others.clone();
            for text in &self.texts {
                text.look(text.size.min(STEP * step as f32), self.window, shapes, &mut letters);
            }
            shapes.rows(letters.iter(), self.texture).is_some_and(|needed| needed <= self.rows)
        };
        let (mut step, mut too_large) = (1, (TEXT_SIZE.end() / STEP) as usize + 1);
        while step + 1 < too_large {
            let middle = usize::midpoint(step, too_large);
            if fits(middle) {
                step = middle;
            } else {
                too_large = middle;
            }
        }
        STEP * step as f32
    }
}

impl Text {
    fn letters(&self) -> impl Iterator<Item = char> + '_ {
        self.parts.iter().flat_map(|part| part.chars()).chain(ALWAYS)
    }

    /// Adds the letters that can be seen in this size to `letters`, and says where each part ends.
    fn look(&self, size: f32, window: f32, shapes: &Shapes, letters: &mut BTreeSet<Letter>) -> Vec<usize> {
        let mut add = |letter| letters.insert((self.family.clone(), size.to_bits(), letter));
        for letter in ALWAYS {
            add(letter);
        }
        let mut x = 0.0;
        let mut end_of = |part: &String| {
            for (at, letter) in part.char_indices() {
                if x > self.windows * window {
                    return at;
                }
                add(letter);
                x += KERNED * size * shapes.advance(&self.family, letter);
            }
            part.len()
        };
        self.parts.iter().map(&mut end_of).collect()
    }
}

impl LargeText {
    /// Finds the size of the element `name` anew if it is not the right one any more. Of several `texts`
    /// each has to fit.
    pub fn fit(&mut self, ctx: &egui::Context, name: &str, texts: Vec<Parts>, family: FontFamily, room: Vec2) {
        let parts = texts.iter().map(Vec::len).max().unwrap_or(1);
        // egui rounds the width that a text may have, and every part starts on a whole pixel.
        let room = vec2(room.x.floor() - parts.saturating_sub(1) as f32, room.y);
        let texture = Texture::of(ctx);
        let known = self.fitted.get(name).is_some_and(|fitted| fitted.is_right(&texts, &family, texture, room));
        if !known {
            let whole = |parts: &Parts| Text { family: family.clone(), size: *TEXT_SIZE.end(), parts: parts.clone(), windows: f32::INFINITY };
            let alone = Asked { texts: texts.iter().map(whole).collect(), texture, window: 1.0, rows: texture.rows(), others: BTreeSet::new() };
            let last_step = ((alone.largest(ctx, &mut self.shapes) - SMALLEST) / STEP).max(0.0) as usize;
            self.fitted.insert(name.to_owned(), Fitted::new(ctx, texts, family, texture, room, last_step));
        }
    }

    /// About how large the widest of `texts` is, without a letter of it in the font texture.
    pub fn estimate(&mut self, ctx: &egui::Context, family: &FontFamily, size: f32, texts: &[Parts]) -> Vec2 {
        let letters = |parts: &Parts| parts.iter().flat_map(|part| part.chars()).collect::<Vec<char>>();
        self.shapes.learn(ctx, texts.iter().flat_map(letters).map(|letter| (family, letter)));
        let width = |parts: &Parts| letters(parts).into_iter().map(|letter| self.shapes.advance(family, letter)).sum::<f32>();
        let widest = texts.iter().map(width).fold(0.0, f32::max);
        if widest == 0.0 { Vec2::ZERO } else { size * vec2(widest, self.shapes.line(family)) }
    }

    /// About how wide each of `texts` is at a font size of 1, without a letter of it in the font texture.
    pub fn widths(&mut self, ctx: &egui::Context, family: &FontFamily, texts: &[String]) -> Vec<f32> {
        self.shapes.learn(ctx, texts.iter().flat_map(|text| text.chars()).map(|letter| (family, letter)));
        texts.iter().map(|text| text.chars().map(|letter| self.shapes.advance(family, letter)).sum()).collect()
    }

    /// The size at which the text of an element fills its area.
    pub fn fitted_size(&self, name: &str) -> f32 {
        self.fitted.get(name).map_or(SMALLEST, |fitted| size_of(fitted.step))
    }

    /// The size in which it is drawn.
    pub fn limited_fitted_size(&self, name: &str) -> f32 {
        self.fitted_size(name).min(self.limits[1].size)
    }

    /// The size in which a text is drawn that would like to have `size`.
    pub fn limited(&self, size: f32) -> f32 {
        size.min(self.limits[0].size)
    }

    /// How many bytes of `text` can be seen in the window. egui would draw the letters of the rest into its
    /// font texture as well.
    pub fn seen(&self, family: &FontFamily, size: f32, text: &str) -> usize {
        if self.limits.iter().all(|limit| limit.seen.is_empty()) {
            return text.len();
        }
        let key = (family.clone(), size.to_bits(), text.to_owned());
        self.limits.iter().find_map(|limit| limit.seen.get(&key)).copied().unwrap_or(text.len())
    }

    /// Forgets the sizes of all elements that are not there now.
    pub fn keep(&mut self, names: &BTreeSet<&str>) {
        self.fitted.retain(|name, _| names.contains(name.as_str()));
    }

    /// Before `texts` with a size of their own are laid out: finds out how large they can be, next to
    /// `fitted` ones or alone. See [`Self::make_room`] for what it returns.
    pub fn limit(&mut self, ctx: &egui::Context, texts: Vec<Text>, fitted: bool) -> bool {
        let rows = Texture::of(ctx).rows() / if fitted { 2 } else { 1 };
        self.update(ctx, 0, texts, rows, BTreeSet::new())
    }

    /// The same for the fitted ones, after that.
    pub fn limit_fitted(&mut self, ctx: &egui::Context, texts: Vec<Text>) -> bool {
        let others = self.limits[0].letters.clone();
        self.update(ctx, 1, texts, Texture::of(ctx).rows(), others)
    }

    fn update(&mut self, ctx: &egui::Context, which: usize, texts: Vec<Text>, rows: usize, others: BTreeSet<Letter>) -> bool {
        let asked = Asked { texts, texture: Texture::of(ctx), window: ctx.screen_rect().width(), rows, others };
        if self.limits[which].asked.as_ref() == Some(&asked) {
            return false;
        }
        let limit = Limit::new(ctx, &mut self.shapes, asked);
        let letters = limit.letters.iter().chain(limit.asked.iter().flat_map(|asked| &asked.others)).cloned().collect();
        self.limits[which] = limit;
        self.make_room(ctx, letters)
    }

    /// Before `letters` are drawn: empties the font texture if it holds others in more fonts and sizes than
    /// a view can have, or has no room for them. egui itself waits until it is 16,384 pixels wide and almost
    /// as high. If this returns true, everything that was laid out in this frame is void, and
    /// [`Self::draw_letters`] is next.
    fn make_room(&mut self, ctx: &egui::Context, letters: BTreeSet<Letter>) -> bool {
        let texture = Texture::of(ctx);
        if self.texture.replace(texture) != Some(texture) {
            self.held.clear();
        }
        let new: BTreeSet<Letter> = letters.difference(&self.held).cloned().collect();
        if new.is_empty() {
            return false;
        }
        self.shapes.learn(ctx, new.iter().map(|(family, _, letter)| (family, *letter)));
        let large = self.held.union(&letters).filter(|(_, size, _)| f32::from_bits(*size) > LARGE_TEXT);
        let sizes: BTreeSet<(&FontFamily, u32)> = large.map(|(family, size, _)| (family, *size)).collect();
        let needed = self.shapes.rows(new.iter(), texture);
        let is_full = sizes.len() > MAX_LARGE_SIZES || needed.is_none_or(|needed| font_texture::used_rows(ctx) + needed > texture.rows());
        if is_full {
            font_texture::empty(ctx);
            self.held = letters;
        } else {
            self.shapes.draw(ctx, &new);
            self.held.extend(new);
        }
        is_full
    }

    /// Everything has to be drawn again, in the order in which its room is worked out.
    pub fn texture_is_empty(&mut self) {
        self.held.clear();
        self.limits = Default::default();
    }

    #[cfg(test)]
    pub fn holds_letters(&self) -> bool {
        !self.held.is_empty()
    }

    /// In the order in which their room was worked out.
    pub fn draw_letters(&self, ctx: &egui::Context) {
        self.shapes.draw(ctx, &self.held);
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::sync::Arc;

    use eframe::egui::{vec2, Color32, Event, FontId, Galley, Modifiers, PointerButton, Rect, Shape, Vec2};

    use super::super::font_texture::TEXTURE_LIMIT;
    use super::super::shrink::tests::{frames, listed, scroll};
    use super::super::tests::{only, themed, WINDOW};
    use super::super::{Drawer, WallKind};
    use super::{LargeText, TRIED};
    use crate::app::test_app::{song, Drawn, TestApp};
    use crate::app::{App, View};
    use crate::model::{Artist, ArtistPage, Lyrics, Playlist, SearchResults, Track};
    use crate::net::Cmd;
    use crate::theme::read::read;
    use crate::transition::TransitionMode;
    use crate::ui;

    /// The title in 200 points below the header, with 20 points free on both sides.
    fn fitted(font: &str) -> TestApp {
        themed(&format!(
            "columns = [\"1fr\"]\nrows = [\"44\", \"200\", \"1fr\", \"88\"]\nrow_gap = 0\nlayout = \"\"\"\nsettings\ntitle\ncontent\ncontrols\n\"\"\"\n\
             [main.title]\nsize = \"fit\"\nfont = \"{font}\"\npadding = [0, 20]"
        ))
    }

    fn titled(title: &str) -> Option<Track> {
        Some(Track { title: title.into(), ..song(2) })
    }

    fn galley(drawn: &Drawn, text: &str) -> Arc<Galley> {
        fn find(shape: &Shape, text: &str) -> Option<Arc<Galley>> {
            match shape {
                Shape::Vec(shapes) => shapes.iter().find_map(|shape| find(shape, text)),
                Shape::Text(shape) if shape.galley.text() == text => Some(shape.galley.clone()),
                _ => None,
            }
        }
        drawn.shapes.iter().find_map(|clipped| find(&clipped.shape, text)).unwrap_or_else(|| panic!("no \"{text}\""))
    }

    fn font(galley: &Galley) -> FontId {
        galley.job.sections[0].format.font_id.clone()
    }

    fn pixels(test: &TestApp) -> usize {
        test.ctx.fonts(|fonts| fonts.font_image_size()).iter().product()
    }

    #[test]
    fn a_fitted_title_fills_its_area_and_never_leaves_it() {
        let area = |width: f32| Rect::from_min_size(egui::pos2(20.0, 44.0), vec2(width - 40.0, 200.0));
        for (name, family) in [("text", egui::FontFamily::Proportional), ("display", ui::display_family())] {
            for title in ["W".to_string(), "Twenty letters, here".into(), "Two hundred ".repeat(17)[..200].into(), "夜に駆ける 🎵".into()] {
                let mut test = fitted(name);
                test.app.current = titled(&title);
                for width in (480..=1920).step_by(160) {
                    test.window = vec2(width as f32, 900.0);
                    let drawn = test.frame(vec![]);
                    let galley = galley(&drawn, &title);
                    let FontId { size, family: drawn_in } = font(&galley);
                    let area = area(width as f32);
                    assert_eq!(drawn_in, family);
                    assert_eq!(size % 4.0, 0.0);
                    assert!((12.0..=400.0).contains(&size));
                    let shown = only(&drawn, &title);
                    assert!(area.expand2(vec2(size / 10.0, 0.1)).contains_rect(shown), "{title:.20} in {width}: {shown:?} leaves {area:?}");
                    if size > 12.0 {
                        assert!(!galley.elided, "{title:.20} in {width} ends in \"…\" at {size}");
                    }
                    let larger = test.ctx.fonts(|fonts| fonts.layout_no_wrap(title.clone(), FontId::new(size + 4.0, drawn_in), Color32::WHITE).size());
                    assert!(larger.x > area.width() - 1.0 || larger.y > area.height(), "{title:.20} in {width}: {} fits too", size + 4.0);
                }
            }
        }
    }

    #[test]
    fn a_fitted_text_is_laid_out_once_in_each_size() {
        let test = TestApp::new(vec2(1440.0, 900.0));
        let _ = test.ctx.run(Default::default(), |_| {});
        let mut steps = BTreeSet::new();
        for text in ["W", "Twenty letters, here", "夜に駆ける 🎵", "A longer title that needs a lot of room (Live at Home)"] {
            for (width, height) in [(5.0, 5.0), (200.0, 40.0), (700.0, 90.0), (1400.0, 250.0), (9000.0, 3000.0)] {
                let mut large = LargeText::default();
                TRIED.take();
                large.fit(&test.ctx, "title", vec![vec![text.into()]], ui::display_family(), vec2(width, height));
                let mut tried = TRIED.take();
                let count = tried.len();
                tried.sort_unstable();
                tried.dedup();
                assert_eq!(tried.len(), count, "{text} in {width} x {height}: {tried:?}");
                steps.insert(large.fitted["title"].step);
            }
        }
        assert!(steps.len() > 8, "{steps:?}");
    }

    #[test]
    fn fitted_artists_and_times_stay_in_their_areas() {
        let mut test = themed(
            "columns = [\"1fr\"]\nrows = [\"60\", \"60\", \"1fr\", \"88\", \"44\"]\nrow_gap = 0\nlayout = \"\"\"\nartist\ntime\ncontent\ncontrols\nsettings\n\"\"\"\n\
             [main.artist]\nsize = \"fit\"\n[main.time]\nsize = \"fit\"",
        );
        let names = ["Ada", "Grace Hopper", "Joan"].map(|name| Artist { id: 3, name: name.into(), picture: None });
        test.app.current = Some(Track { artists: Some(names.to_vec()), artist: None, ..song(2) });
        for width in [200.0, 300.0, 480.0, 1440.0] {
            test.window = vec2(width, 900.0);
            let drawn = test.frame(vec![]);
            let last = only(&drawn, "Joan");
            assert!(last.right() <= width + 0.1 && last.bottom() <= 60.1, "{width}: {last:?}");
            assert!(only(&drawn, "Ada").height() < 60.1);
            let size = font(&galley(&drawn, "Joan")).size;
            assert!(size > 12.0 && (last.right() > width * 0.8 || size >= 48.0), "{width}: {last:?} at {size}");

            let time = only(&drawn, "1:40 / 3:20");
            assert!(time.right() <= width && time.top() >= 59.9 && time.bottom() <= 120.1, "{width}: {time:?}");
            // The time does not jump to another size while the song goes on, and none is looked for.
            let size = font(&galley(&drawn, "1:40 / 3:20")).size;
            let looked = super::LOOKED.get();
            for position in [71.0, 88.0, 100.0] {
                test.app.position = position;
                let text = test.app.time().unwrap();
                assert_eq!(font(&galley(&test.frame(vec![]), &text)).size, size);
            }
            assert_eq!(super::LOOKED.get(), looked);
            test.app.position = 100.0;
        }
    }

    #[test]
    fn a_size_is_not_looked_for_again_in_every_frame() {
        let mut test = fitted("text");
        test.app.current = titled("Twenty letters, here");
        test.frame(vec![]);
        let looked = super::LOOKED.get();
        for _ in 0..20 {
            test.frame(vec![]);
        }
        assert_eq!(super::LOOKED.get(), looked);
        test.window.x = 700.0;
        test.frame(vec![]);
        assert_eq!(super::LOOKED.get(), looked + 1);
    }

    #[test]
    fn the_font_texture_stays_small_while_the_window_is_resized() {
        for side in [2048, 16384] {
            let mut test = fitted("display");
            test.texture_side = side;
            test.app.now_open = false;
            test.app.current = titled("Twenty letters, here");
            let mut largest = 0;
            let mut sizes = std::collections::BTreeSet::new();
            for width in (480..=1920).chain((480..=1920).rev()).step_by(8) {
                test.window = vec2(width as f32, 900.0);
                let drawn = test.frame(vec![]);
                sizes.insert(font(&galley(&drawn, "Twenty letters, here")).size as u32);
                largest = largest.max(pixels(&test));
                let held = test.app.large_text.held.iter().map(|(_, size, _)| f32::from_bits(*size) as u32);
                let held: std::collections::BTreeSet<u32> = held.filter(|size| *size > 100).collect();
                assert!(held.len() <= 2, "{} large sizes are kept", held.len());
            }
            assert!(sizes.len() > 15, "{sizes:?}");
            assert!(largest <= TEXTURE_LIMIT / 2, "{largest} pixels in {side}");
        }
    }

    #[test]
    fn many_songs_in_large_letters_do_not_fill_the_font_texture() {
        let sections = "[main.title]\nsize = 400\n";
        let text = format!("format = 2\nname = \"Test\"\n[main]\ncolumns = [\"1fr\"]\nrows = [\"1fr\", \"1fr\", \"88\", \"44\"]\nlayout = \"\"\"\ntitle\ncontent\ncontrols\nsettings\n\"\"\"\n{sections}");
        for side in [2048, 16384] {
            let mut test = TestApp::new(vec2(1440.0, 900.0));
            (test.texture_side, test.pixels_per_point) = (side, 2.0);
            test.pick(read(&text).unwrap());
            let mut largest = 0;
            for start in 0..60_u32 {
                // Letters of many scripts, most of which no font here has.
                let title: String = (0..12).filter_map(|i| char::from_u32(0xa1 + start * 12 + i)).collect();
                test.app.current = titled(&title);
                let drawn = test.frame(vec![]);
                galley(&drawn, &title);
                largest = largest.max(pixels(&test));
            }
            assert!(largest <= TEXTURE_LIMIT, "{largest} pixels in {side}");
        }
    }

    /// 86 letters, and 67 different ones.
    const TITLES: [&str; 2] = [
        "Symphony No. 9 in D Minor, Op. 125 \"Choral\": IV. Finale. Presto - Allegro assai - Rec",
        "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789&?!()",
    ];

    /// Every element that can have large letters, each in a row of its own: `others` in the size `other` and
    /// a font from another file, and the rest at 400.
    fn everywhere(others: &[&str], other: &str) -> TestApp {
        let style = |name| if others.contains(name) { (other, "display") } else { ("400", "strong") };
        let all = ["title", "artist", "lyrics", "title-2", "status", "time"];
        let sections: String = all.iter().map(|name| format!("[main.{name}]\nsize = {}\nfont = \"{}\"\n", style(name).0, style(name).1)).collect();
        let sections = sections.replace("[main.lyrics]", "[main.lyrics]\nstyle = \"line\"").replace("[main.status]", "[main.status]\nshow = [\"quality\", \"crossfade\"]");
        let mut test = themed(&format!(
            "columns = [\"1fr\"]\nrows = [\"1fr\", \"1fr\", \"1fr\", \"1fr\", \"1fr\", \"1fr\", \"1fr\", \"88\", \"44\"]\nrow_gap = 0\n\
             layout = \"\"\"\ntitle\nartist\nlyrics\ntitle-2\nstatus\ntime\ncontent\ncontrols\nsettings\n\"\"\"\n{sections}"
        ));
        test.app.cfg.transition = TransitionMode::Crossfade;
        let _ = test.ctx.run(Default::default(), |_| {});
        let mut fonts = test.ctx.fonts(|fonts| fonts.lock().fonts.definitions().clone());
        fonts.families.get_mut(&ui::display_family()).unwrap().insert(0, "Hack".into());
        test.ctx.set_fonts(fonts);
        test
    }

    /// `text` as the title, the artists and the sung line.
    fn say(test: &mut TestApp, text: &str) {
        let artists = [text, "Ada", &text.to_uppercase()].map(|name| Artist { id: 3, name: name.into(), picture: None });
        test.app.current = Some(Track { title: text.into(), artists: Some(artists.to_vec()), artist: None, ..song(2) });
        test.app.lyrics_view.clear();
        test.app.info_for = Some(2);
        test.app.lyrics = Some(Lyrics { word_times: Vec::new(), plain: String::new(), synced: vec![(0.0, text.to_lowercase())] });
    }

    /// The same as long as egui has not started anew.
    fn texture(test: &TestApp) -> usize {
        test.ctx.fonts(|fonts| Arc::as_ptr(&fonts.texture_atlas()) as usize)
    }

    #[test]
    fn one_view_never_fills_the_font_texture() {
        let mut largest = (0, String::new());
        let half = ["title-2", "status", "time"];
        for (others, other) in [(&half[..], "400"), (&half, "399"), (&half, "101"), (&half[..1], "\"fit\"")] {
            for side in [2048, 8192, 16384] {
                for pixels_per_point in [1.0, 2.0, 3.0, 4.0] {
                    for window in [vec2(1440.0, 900.0), vec2(2560.0, 4000.0)] {
                        let mut test = everywhere(others, other);
                        (test.texture_side, test.pixels_per_point, test.window) = (side, pixels_per_point, window);
                        for title in TITLES {
                            let case = format!("400 and {other}, {side} wide, {pixels_per_point} pixels per point, {window:?}, {title:.12}");
                            say(&mut test, title);
                            test.frame(vec![]);
                            test.frame(vec![]);
                            let (before, looked) = (texture(&test), super::LOOKED.get());
                            for _ in 0..3 {
                                test.frame(vec![]);
                                let full = test.ctx.fonts(|fonts| fonts.font_atlas_fill_ratio());
                                assert!(full <= 0.8, "{full} is full: {case}");
                            }
                            assert_eq!(texture(&test), before, "emptied in an unchanged frame: {case}");
                            assert_eq!(super::LOOKED.get(), looked, "looked again in an unchanged frame: {case}");
                            if pixels(&test) > largest.0 {
                                largest = (pixels(&test), case);
                            }
                        }
                    }
                }
            }
        }
        println!("largest: {} pixels, {} MB with {}", largest.0, largest.0 * 4 / 1_000_000, largest.1);
        assert!(largest.0 <= TEXTURE_LIMIT, "{largest:?}");
    }

    /// Clicks on `button` and looks at the font texture in every frame on the way.
    fn click_under_watch(test: &mut TestApp, button: &str, case: &str) {
        let drawn = test.frame(vec![]);
        let pos = drawn.texts(button).first().unwrap_or_else(|| panic!("no \"{button}\": {case}")).center();
        let press = |pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
        for events in [vec![Event::PointerMoved(pos)], vec![press(true)], vec![press(false)], vec![], vec![]] {
            let has_events = !events.is_empty();
            let drawn = test.frame(events);
            // The new song shows in the frame after the click.
            assert!(!has_events || drawn.repaint.is_zero(), "{:?}: {case}", drawn.repaint);
            assert_room(test, case);
        }
    }

    fn assert_room(test: &TestApp, case: &str) {
        let full = test.ctx.fonts(|fonts| fonts.font_atlas_fill_ratio());
        assert!(full <= 0.8 && pixels(test) <= TEXTURE_LIMIT, "{full} of {} pixels are full: {case}", pixels(test));
    }

    #[test]
    fn a_song_that_starts_in_the_middle_of_a_view_does_not_fill_the_font_texture() {
        type Page = (&'static str, fn(&mut App, Track));
        let pages: [Page; 4] = [
            ("search", |app, track| {
                app.view = View::Search;
                app.results = Some(SearchResults { tracks: vec![track], ..Default::default() });
            }),
            ("playlist", |app, track| app.open_playlist.as_mut().unwrap().tracks = vec![song(1), track].into()),
            ("artist", |app, track| {
                app.view = View::Artist;
                app.current_artist = Some(9);
                app.artist_pages.insert(9, ArtistPage { top_tracks: vec![track], done: true, ..Default::default() }, 1);
            }),
            ("queue", |app, track| {
                app.queue_open = true;
                app.queue[2] = track;
            }),
        ];
        for (page, open) in pages {
            for (side, pixels_per_point) in [(2048, 2.0), (8192, 4.0), (16384, 2.0), (16384, 4.0)] {
                for title in ["Bohemian Rhapsody", TITLES[1]] {
                    let case = format!("{page}, {side} wide, {pixels_per_point} pixels per point, {title}");
                    let mut test = list_first();
                    (test.texture_side, test.pixels_per_point) = (side, pixels_per_point);
                    test.open_songs(3);
                    open(&mut test.app, Track { id: 7, ..titled(title).unwrap() });
                    test.frame(vec![]);
                    click_under_watch(&mut test, title, &case);
                    assert_eq!(test.app.current.as_ref().unwrap().id, 7, "{case}");
                    let mut asked = std::iter::from_fn(|| test.commands.try_recv().ok());
                    assert!(asked.any(|cmd| matches!(cmd, Cmd::ResolveTrack { track_id: 7, .. })), "{case}");
                }
            }
        }
    }

    #[test]
    fn the_song_from_before_a_jam_does_not_fill_the_font_texture() {
        for (side, pixels_per_point) in [(2048, 2.0), (8192, 4.0), (16384, 2.0), (16384, 4.0)] {
            let mut test = list_first();
            (test.texture_side, test.pixels_per_point) = (side, pixels_per_point);
            test.app.current = titled(TITLES[1]);
            test.app.join_silent_jam();
            test.app.current = titled("Song 2");
            (test.app.queue_open, test.app.jam_tab) = (true, true);
            test.frame(vec![]);
            let leave = format!("{}  Leave jam", ui::icons::SIGN_OUT);
            click_under_watch(&mut test, &leave, &format!("{side} wide, {pixels_per_point} pixels per point"));
            assert!(!test.app.in_jam());
            assert_eq!(test.app.title(), TITLES[1]);
        }
    }

    #[test]
    fn a_click_in_the_drawer_does_not_fill_the_font_texture() {
        for (side, pixels_per_point) in [(2048, 2.0), (8192, 4.0), (16384, 2.0), (16384, 4.0)] {
            for title in ["Bohemian Rhapsody", TITLES[1]] {
                let case = format!("{side} wide, {pixels_per_point} pixels per point, {title}");
                let open = |what: Drawer| {
                    let mut test = without_queue();
                    (test.texture_side, test.pixels_per_point) = (side, pixels_per_point);
                    if what == Drawer::Jam {
                        test.app.current = titled(title);
                        test.app.join_silent_jam();
                        test.app.current = titled("Song 2");
                    } else {
                        test.app.queue[2] = Track { id: 7, ..titled(title).unwrap() };
                    }
                    test.app.open_drawer(what);
                    for _ in 0..20 {
                        test.frame(vec![]);
                        assert_room(&test, &case);
                    }
                    test
                };
                let mut test = open(Drawer::Queue);
                click_under_watch(&mut test, title, &case);
                assert_eq!(test.app.current.as_ref().unwrap().id, 7, "{case}");

                let mut test = open(Drawer::Jam);
                click_under_watch(&mut test, &format!("{}  Leave jam", ui::icons::SIGN_OUT), &case);
                assert!(!test.app.in_jam());
                assert_eq!(test.app.title(), title);
            }
        }
    }

    #[test]
    fn what_the_drawer_shows_fits_into_the_font_texture_beside_large_text() {
        let latin = format!("{} {}", TITLES[0], TITLES[1]);
        for (side, pixels_per_point) in [(2048, 1.0), (2048, 2.0), (8192, 4.0), (16384, 2.0), (16384, 4.0)] {
            for what in [Drawer::Queue, Drawer::Text, Drawer::Credits] {
                for is_timed in [true, false] {
                    let case = format!("{what:?}, {side} wide, {pixels_per_point} pixels per point, {is_timed}");
                    let mut test = without_queue();
                    (test.texture_side, test.pixels_per_point) = (side, pixels_per_point);
                    test.app.open_drawer(what);
                    for title in [TITLES[1], "Bohemian Rhapsody", TITLES[0]] {
                        say(&mut test, title);
                        let synced = if is_timed { vec![(0.0, latin.clone())] } else { Vec::new() };
                        test.app.lyrics = Some(Lyrics { word_times: Vec::new(), plain: latin.clone(), synced });
                        test.app.drawer_lyrics.clear();
                        for _ in 0..20 {
                            test.frame(vec![]);
                            assert_room(&test, &case);
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn what_the_wall_shows_fits_into_the_font_texture_beside_large_text() {
        for (side, pixels_per_point) in [(2048, 1.0), (2048, 2.0), (8192, 4.0), (16384, 2.0), (16384, 4.0)] {
            for name in [TITLES[1], "Bohemian Rhapsody", "Ночь после дождя и песни до утра"] {
                let case = format!("{side} wide, {pixels_per_point} pixels per point, {name}");
                let mut test = without_queue();
                (test.texture_side, test.pixels_per_point) = (side, pixels_per_point);
                test.app.playlists = vec![Playlist { uuid: "own".into(), title: name.into(), number_of_tracks: Some(3), ..Default::default() }];
                say(&mut test, TITLES[0]);
                test.app.open_wall(WallKind::Playlists);
                let mut at = None;
                for n in 0..40 {
                    let drawn = test.frame(at.filter(|_| n == 20).map(Event::PointerMoved).into_iter().collect());
                    at = drawn.texts(name).first().map(Rect::center);
                    assert_room(&test, &case);
                }
                assert_eq!(test.app.pointed.as_ref().map(|pointed| pointed.title.as_str()), Some(name), "{case}");
                test.app.close_wall();
                for _ in 0..20 {
                    test.frame(vec![]);
                    assert_room(&test, &case);
                }
            }
        }
    }

    /// Title and artist in 400 points. The queue is in the drawer.
    fn without_queue() -> TestApp {
        let mut test = themed(
            "columns = [\"1fr\"]\nrows = [\"1fr\", \"600\", \"600\", \"88\", \"44\"]\n\
             layout = \"\"\"\ncontent\ntitle\nartist\ncontrols\nsettings\n\"\"\"\n\
             [main.title]\nsize = 400\n[main.artist]\nsize = 400",
        );
        test.window = vec2(2560.0, 2400.0);
        test
    }

    /// Title and artist in 400 points, drawn after everything that can start a song.
    fn list_first() -> TestApp {
        let mut test = themed(
            "columns = [\"1fr\", \"auto\"]\nrows = [\"1fr\", \"600\", \"600\", \"88\", \"44\"]\n\
             layout = \"\"\"\ncontent queue\ntitle title\nartist artist\ncontrols controls\nsettings settings\n\"\"\"\n\
             [main.title]\nsize = 400\n[main.artist]\nsize = 400",
        );
        test.window = vec2(2560.0, 2400.0);
        test
    }

    #[test]
    fn large_text_keeps_its_size_from_line_to_line() {
        let lines = ["Is this the real life", "Oh", "Caught in a landslide", "", "MAMA, JUST KILLED A MAN", "Any way the wind blows (doesn't really matter)", "?"];
        for (others, other) in [(&["title-2", "status", "time"][..], "399"), (&["title-2"], "\"fit\"")] {
            for (side, pixels_per_point) in [(2048, 1.0), (16384, 2.0), (16384, 3.0)] {
                let mut test = everywhere(others, other);
                (test.texture_side, test.pixels_per_point) = (side, pixels_per_point);
                say(&mut test, "Bohemian Rhapsody");
                let synced = lines.iter().enumerate().map(|(i, line)| (10.0 * i as f64, (*line).into())).collect();
                test.app.lyrics = Some(Lyrics { word_times: Vec::new(), plain: String::new(), synced });
                test.app.playing = false;
                let mut at = |line: usize| {
                    test.app.position = 10.0 * line as f64 + 5.0;
                    let drawn = test.frame(vec![]);
                    if !lines[line].is_empty() {
                        galley(&drawn, lines[line]);
                    }
                    let mut sizes: Vec<u32> = drawn.shapes.iter().filter_map(|clipped| match &clipped.shape {
                        Shape::Text(shape) if shape.galley.text() == "Bohemian Rhapsody" => Some(font(&shape.galley).size as u32),
                        _ => None,
                    }).collect();
                    sizes.sort_unstable();
                    (sizes, texture(&test), super::LOOKED.get())
                };
                at(0);
                let first = at(0);
                assert!(first.0.len() > 1);
                for (i, line) in lines.iter().enumerate() {
                    assert_eq!(at(i), first, "\"{line}\", with {other}, {side} wide, {pixels_per_point} pixels per point");
                }
            }
        }
    }

    /// The size that `title` is laid out in, and the height that it has on the screen. It is in the list as well,
    /// but never as high.
    fn title_of(drawn: &Drawn, title: &str) -> (f32, f32) {
        let mut found: Vec<(f32, f32)> = Vec::new();
        for clipped in &drawn.shapes {
            if let Shape::Text(shape) = &clipped.shape {
                if shape.galley.text() == title {
                    found.push((font(&shape.galley).size, shape.visual_bounding_rect().height()));
                }
            }
        }
        found.into_iter().max_by(|a, b| a.1.total_cmp(&b.1)).expect(title)
    }

    fn tried() -> usize {
        TRIED.with_borrow_mut(std::mem::take).len()
    }

    #[test]
    fn no_size_is_laid_out_while_the_rows_glide() {
        // In the last one, the page takes room from the title already at rest.
        for window in [WINDOW, vec2(860.0, 640.0), vec2(860.0, 200.0)] {
            let mut test = listed(window, 40);
            let size = |test: &mut TestApp| title_of(&test.frame(vec![]), "Song 2").0;
            let large = size(&mut test);
            scroll(&mut test, 100.0);
            tried();
            for frame in 1..16 {
                assert_eq!((size(&mut test), tried()), (large, 0), "{frame} on the way down, {window:?}");
            }
            let small = size(&mut test);
            assert!(small < large && tried() > 0, "{small} and {large}, {window:?}");
            scroll(&mut test, -100.0);
            for frame in 1..=16 {
                assert_eq!(size(&mut test), large, "{frame} on the way up, {window:?}");
                assert_eq!(tried() > 0, frame == 1, "{frame} on the way up, {window:?}");
            }
        }
    }

    #[test]
    fn a_second_round_trip_empties_no_texture() {
        for pixels_per_point in [1.0, 2.0] {
            let mut test = listed(WINDOW, 40);
            test.pixels_per_point = pixels_per_point;
            frames(&mut test, 10);
            let texture = |test: &TestApp| test.ctx.fonts(|fonts| Arc::as_ptr(&fonts.texture_atlas()) as usize);
            for trip in 0..2 {
                let before = texture(&test);
                for by in [100.0, -100.0] {
                    scroll(&mut test, by);
                    for frame in 0..20 {
                        test.frame(vec![]);
                        assert!(trip == 0 || texture(&test) == before, "{frame} after {by}, {pixels_per_point}");
                    }
                }
            }
        }
    }

    #[test]
    fn the_scaled_title_ends_within_one_step_of_the_fitted_one() {
        for title in ["Song 2", "A song with a rather long name that fills its row"] {
            let mut test = listed(WINDOW, 40);
            test.app.current = titled(title);
            frames(&mut test, 4);
            let height = |drawn: &Drawn| title_of(drawn, title).1;
            let at_rest = height(&test.frame(vec![]));
            scroll(&mut test, 100.0);
            let first = height(&test.frame(vec![]));
            let scaled = height(&frames(&mut test, 14));
            let drawn = test.frame(vec![]);
            let step = height(&drawn) * super::STEP / title_of(&drawn, title).0;
            assert!((height(&drawn) - scaled).abs() < step, "{title}: {scaled} and {}, one step is {step}", height(&drawn));
            assert!((at_rest - first).abs() < 2.0 * step, "{title}: {at_rest} and {first}");
        }
    }

    #[test]
    fn letters_that_nobody_can_see_are_not_drawn() {
        let letters: String = ('!'..='~').chain('\u{a1}'..='\u{17e}').chain('\u{391}'..='\u{44f}').collect();
        let used = |title: &str| {
            let mut test = everywhere(&["title-2"], "399");
            (test.texture_side, test.pixels_per_point) = (8192, 2.0);
            say(&mut test, title);
            // All letters of the song count for the sung line.
            test.app.lyrics = None;
            let drawn = test.frame(vec![]);
            // The tooltip of a title that is cut off shows all of it.
            assert!(galley(&drawn, title).elided);
            test.ctx.fonts(|fonts| fonts.font_atlas_fill_ratio())
        };
        let start: String = letters.chars().take(40).collect();
        assert_eq!(used(&letters.repeat(20)), used(&start));
    }

    #[test]
    fn text_is_drawn_smaller_only_where_it_does_not_fit() {
        let size = |side: usize, pixels_per_point: f32| {
            let mut test = everywhere(&["title-2"], "400");
            (test.texture_side, test.pixels_per_point) = (side, pixels_per_point);
            say(&mut test, TITLES[0]);
            font(&galley(&test.frame(vec![]), TITLES[0])).size
        };
        assert_eq!(size(16384, 1.0), 400.0);
        assert_eq!(size(8192, 1.0), 400.0);
        assert!((300.0..=400.0).contains(&size(16384, 2.0)));
        assert!((40.0..200.0).contains(&size(2048, 4.0)));
    }

    #[test]
    fn a_fitted_text_is_not_tried_in_sizes_that_the_font_texture_cannot_hold() {
        let largest = |side: usize, pixels_per_point: f32| {
            let mut test = TestApp::new(vec2(1440.0, 900.0));
            (test.texture_side, test.pixels_per_point) = (side, pixels_per_point);
            test.frame(vec![]);
            let mut text = super::LargeText::default();
            text.fit(&test.ctx, "title", vec![vec![TITLES[1].into()]], ui::strong_family(), Vec2::splat(1e6));
            text.fitted_size("title")
        };
        assert_eq!(largest(16384, 1.0), 400.0);
        assert!((40.0..120.0).contains(&largest(2048, 4.0)), "{}", largest(2048, 4.0));
    }

    #[test]
    fn a_size_in_a_third_font_empties_the_font_texture() {
        let mut test = TestApp::new(vec2(1440.0, 900.0));
        test.texture_side = 16384;
        test.frame(vec![]);
        let mut text = super::LargeText::default();
        let mut draw = |family: egui::FontFamily, size: f32| {
            let emptied = text.make_room(&test.ctx, [(family, size.to_bits(), 'a')].into());
            (emptied, text.held.len())
        };
        assert_eq!(draw(ui::strong_family(), 200.0), (false, 1));
        assert_eq!(draw(ui::display_family(), 200.0), (false, 2));
        assert_eq!(draw(ui::strong_family(), 200.0), (false, 2));
        assert_eq!(draw(egui::FontFamily::Proportional, 200.0), (true, 1));
        assert_eq!(draw(egui::FontFamily::Proportional, 300.0), (false, 2));
        assert_eq!(draw(egui::FontFamily::Proportional, 100.0), (false, 3), "it is not large");
    }

    #[test]
    fn everything_can_still_be_read_after_the_font_texture_was_emptied() {
        let mut test = fitted("display");
        test.app.current = titled("Twenty letters, here");
        test.frame(vec![]);
        for width in [1800.0, 1200.0, 700.0] {
            test.window.x = width;
            let drawn = test.frame(vec![]);
            let [image_width, image_height] = test.ctx.fonts(|fonts| fonts.font_image_size());
            for clipped in &drawn.shapes {
                let Shape::Text(text) = &clipped.shape else { continue };
                for glyph in text.galley.rows.iter().flat_map(|row| &row.glyphs) {
                    let now = test.ctx.fonts(|fonts| fonts.layout_no_wrap(glyph.chr.to_string(), text.galley.job.sections[glyph.section_index as usize].format.font_id.clone(), Color32::WHITE));
                    assert_eq!(now.rows[0].glyphs[0].uv_rect, glyph.uv_rect, "'{}' of \"{}\" is from the texture before", glyph.chr, text.galley.text());
                    assert!(usize::from(glyph.uv_rect.max[0]) <= image_width && usize::from(glyph.uv_rect.max[1]) <= image_height);
                }
            }
        }
    }

    #[test]
    fn an_area_without_room_gets_the_smallest_size() {
        for window in [vec2(1.0, 1.0), vec2(50.0, 900.0), Vec2::splat(120.0)] {
            let mut test = fitted("text");
            test.window = window;
            test.app.current = titled("Twenty letters, here");
            test.frame(vec![]);
            assert_eq!(test.app.large_text.fitted_size("title"), 12.0, "{window:?}");
        }
    }
}
