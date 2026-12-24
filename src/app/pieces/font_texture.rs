//! The room that letters take in egui's font texture, worked out before egui draws them.

use std::collections::{BTreeMap, BTreeSet};

use eframe::egui::epaint::text::Fonts;
use eframe::egui::{self, FontFamily, FontId, Vec2};

use crate::theme::fonts::are_of_a_theme;

/// Pixels of the font texture. Each takes 4 bytes in memory and 4 more on the graphics card.
pub const TEXTURE_LIMIT: usize = 4096 * 4096;
/// egui starts anew in the next frame when more of the texture is full.
pub const FULL: f32 = 0.8;
/// The size in pixels at which the shape of a letter is measured.
const MEASURED: f32 = 128.0;
/// The height of a line in font sizes, about the same in all of today's fonts.
const LINE: f32 = 1.2;
/// egui draws it for every letter that a font does not have.
const MISSING: char = '◻';

/// A letter in a font and in a size, given in its bits.
pub type Letter = (FontFamily, u32, char);

#[derive(Clone, Copy, PartialEq)]
pub struct Texture {
    pub pixels_per_point: f32,
    width: usize,
    /// Its letters can be several times as large as the font size.
    pub has_theme_fonts: bool,
}

impl Texture {
    pub fn of(ctx: &egui::Context) -> Self {
        ctx.fonts(|fonts| Self {
            pixels_per_point: fonts.pixels_per_point(),
            width: fonts.font_image_size()[0],
            has_theme_fonts: are_of_a_theme(fonts.lock().fonts.definitions()),
        })
    }

    /// Rows of pixels for the texts of a view. The rest of the app took up to 42 rows of a texture that is
    /// 2048 wide, times the square of the pixels per point.
    pub fn rows(self) -> usize {
        let all = (self.width as f32 * FULL).min((TEXTURE_LIMIT / self.width) as f32);
        let rest = 45.0 * self.pixels_per_point * (1.0 + self.pixels_per_point * 2048.0 / self.width as f32);
        let rows = (all - rest).max(all / 4.0) as usize;
        // When the texture is full, egui starts again after a third of it, and panics if the next letter is
        // higher than what follows.
        if self.has_theme_fonts { rows.min(self.width / 2) } else { rows }
    }

    pub fn pixels(self) -> usize {
        self.rows() * self.width
    }
}

pub fn used_rows(ctx: &egui::Context) -> usize {
    ctx.fonts(|fonts| {
        let [width, height] = fonts.font_image_size();
        (fonts.font_atlas_fill_ratio() * width.max(height) as f32).ceil() as usize
    })
}

/// egui starts anew when the limit of the texture changes, and has no other way to ask for it.
pub fn empty(ctx: &egui::Context) {
    ctx.fonts(|fonts| {
        let (pixels_per_point, side) = (fonts.pixels_per_point(), fonts.max_texture_side());
        for side in [side + 1, side] {
            fonts.begin_pass(pixels_per_point, side);
        }
    });
}

/// How wide and high letters and lines are, as shares of the font size.
#[derive(Default)]
pub struct Shapes {
    families: BTreeMap<FontFamily, Family>,
}

#[derive(Default)]
struct Family {
    letters: BTreeMap<char, Shape>,
    line: f32,
}

#[derive(Clone, Copy)]
struct Shape {
    advance: f32,
    size: Vec2,
}

impl Shapes {
    /// `letters` have to be here before anything else is asked about them.
    pub fn learn<'a>(&mut self, ctx: &egui::Context, letters: impl Iterator<Item = (&'a FontFamily, char)>) {
        let new: BTreeSet<(&FontFamily, char)> =
            letters.filter(|(family, letter)| self.families.get(*family).is_none_or(|known| !known.letters.contains_key(letter))).collect();
        if new.is_empty() {
            return;
        }
        let definitions = ctx.fonts(|fonts| fonts.lock().fonts.definitions().clone());
        // egui draws every letter that it measures, here into a texture that is gone afterwards.
        let fonts = Fonts::new(1.0, 2048, definitions);
        let mut fonts = fonts.lock();
        for (family, letter) in new {
            let font = fonts.fonts.font(&FontId::new(MEASURED, family.clone()));
            let advance = font.glyph_width(letter) / MEASURED;
            let has_own = letter == MISSING || font.has_glyph(letter);
            let size = if has_own { font.uv_rect(letter).size / MEASURED } else { Vec2::ZERO };
            let line = font.row_height() / MEASURED;
            let known = self.families.entry(family.clone()).or_default();
            known.line = line;
            known.letters.insert(letter, Shape { advance, size });
        }
    }

    fn shape(&self, family: &FontFamily, letter: char) -> Shape {
        self.families[family].letters[&letter]
    }

    pub fn advance(&self, family: &FontFamily, letter: char) -> f32 {
        self.shape(family, letter).advance
    }

    /// The height of a line.
    pub fn line(&self, family: &FontFamily) -> f32 {
        self.families.get(family).map_or(LINE, |known| known.line.max(LINE))
    }

    /// `letters` as [`Self::draw`] draws them, with their sizes in points. The one for missing letters comes
    /// first, because egui draws it as soon as it uses a font in a size. The others go from high to low: where
    /// one is narrower than it was measured, a row can start later than expected, but never get higher.
    fn in_order<'a>(&self, letters: impl Iterator<Item = &'a Letter>) -> Vec<(&'a Letter, Vec2)> {
        let sized = |letter: &'a Letter| (letter, self.shape(&letter.0, letter.2).size * f32::from_bits(letter.1));
        let mut letters: Vec<(&Letter, Vec2)> = letters.map(sized).collect();
        letters.sort_by(|(a, a_size), (b, b_size)| (a.2 != MISSING).cmp(&(b.2 != MISSING)).then(b_size.y.total_cmp(&a_size.y)));
        letters
    }

    /// Draws `letters` so that they take the room that [`Self::rows`] says.
    pub fn draw(&self, ctx: &egui::Context, letters: &BTreeSet<Letter>) {
        ctx.fonts(|fonts| {
            // How full the current row is cannot be asked, but after a line across the texture the next one starts.
            let width = fonts.font_image_size()[0];
            fonts.texture_atlas().lock().allocate((width, 1));
            for ((family, size, letter), _) in self.in_order(letters.iter()) {
                fonts.glyph_width(&FontId::new(f32::from_bits(*size), family.clone()), *letter);
            }
        });
    }

    /// The rows of the texture that `letters` fill, packed like egui does it: side by side, and a row is as
    /// high as its highest letter. `None` if one of them is wider than the texture, where egui panics.
    pub fn rows<'a>(&self, letters: impl Iterator<Item = &'a Letter>, texture: Texture) -> Option<usize> {
        // The line that `draw` begins with, and the row that it ends.
        let (mut x, mut above, mut height) = (0, 3, 0);
        for (_, size) in self.in_order(letters) {
            // egui rounds sizes to whole pixels, here and where the shape was measured.
            let size = (size * texture.pixels_per_point * 1.01).ceil();
            if size == Vec2::ZERO {
                continue;
            }
            let [wide, high] = [size.x, size.y].map(|side| side as usize + 2);
            if wide > texture.width {
                return None;
            }
            if x + wide > texture.width {
                above += height + 1;
                (x, height) = (0, 0);
            }
            x += wide;
            height = height.max(high);
        }
        Some(above + height)
    }
}

/// What egui draws of its own accord in every font and size: for missing letters, and at the end of a text
/// that is cut off.
pub const ALWAYS: [char; 2] = [MISSING, '…'];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn letters_take_no_more_rows_than_expected() {
        let letters: Vec<char> = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyzÄÖÜß&?()|_夜🎵".chars().chain(ALWAYS).collect();
        for (width, sizes) in [
            (2048, vec![(1.0, 101.0), (1.25, 100.0), (4.0, 12.0)]),
            (8192, vec![(1.25, 300.0), (2.0, 400.0), (4.0, 140.0)]),
            (16384, vec![(1.0, 101.0), (2.0, 400.0), (4.0, 400.0)]),
        ] {
            for (pixels_per_point, size) in sizes {
                let ctx = egui::Context::default();
                crate::ui::apply_theme(&ctx);
                let mut input = egui::RawInput { max_texture_side: Some(width), ..Default::default() };
                input.viewports.entry(input.viewport_id).or_default().native_pixels_per_point = Some(pixels_per_point);
                let _ = ctx.run(input, |ctx| {
                    let family = crate::ui::strong_family();
                    let mut shapes = Shapes::default();
                    shapes.learn(ctx, letters.iter().map(|letter| (&family, *letter)));
                    let all: BTreeSet<Letter> = letters.iter().map(|letter| (family.clone(), f32::to_bits(size), *letter)).collect();
                    let expected = shapes.rows(all.iter(), Texture::of(ctx)).unwrap();
                    empty(ctx);
                    // Something is in the current row already.
                    ctx.fonts(|fonts| fonts.layout_no_wrap("Some other text".into(), FontId::proportional(30.0), egui::Color32::WHITE));
                    let before = used_rows(ctx);
                    shapes.draw(ctx, &all);
                    let used = used_rows(ctx) - before;
                    assert!(used <= expected, "{used} rows instead of {expected}: {size} at {pixels_per_point} in {width}");
                    assert!(expected as f32 <= used as f32 * 1.3 + 10.0, "{expected} rows expected for {used}: {size} at {pixels_per_point} in {width}");
                });
            }
        }
    }

    #[test]
    fn letters_are_counted_in_the_order_in_which_egui_draws_them() {
        let letters: Vec<char> = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyzÄÖÜß0123456789&?()|_".chars().collect();
        let mut seed = 0x9e37_79b9_u64;
        let mut below = |end: usize| {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            (seed >> 33) as usize % end
        };
        let ctx = egui::Context::default();
        crate::ui::apply_theme(&ctx);
        let input = egui::RawInput { max_texture_side: Some(2048), ..Default::default() };
        let mut short = Vec::new();
        let _ = ctx.run(input, |ctx| {
            let families = [crate::ui::strong_family(), FontFamily::Proportional];
            let mut shapes = Shapes::default();
            shapes.learn(ctx, families.iter().flat_map(|family| letters.iter().chain(&ALWAYS).map(move |letter| (family, *letter))));
            for set in 0..400 {
                let mut all: BTreeSet<Letter> = BTreeSet::new();
                for family in &families[..1 + below(2)] {
                    let size = f32::to_bits((101 + below(300)) as f32);
                    all.extend(ALWAYS.map(|letter| (family.clone(), size, letter)));
                    all.extend((0..5 + below(12)).map(|_| (family.clone(), size, letters[below(letters.len())])));
                }
                let expected = shapes.rows(all.iter(), Texture::of(ctx)).unwrap();
                empty(ctx);
                let before = used_rows(ctx);
                shapes.draw(ctx, &all);
                let used = used_rows(ctx) - before;
                if used > expected {
                    short.push((set, used, expected));
                }
            }
        });
        assert!(short.is_empty(), "{} of 400 sets need more rows than expected: {short:?}", short.len());
    }

    #[test]
    fn a_letter_wider_than_the_texture_is_refused() {
        let texture = Texture { pixels_per_point: 4.0, width: 2048, has_theme_fonts: false };
        let mut shapes = Shapes::default();
        let letters = BTreeMap::from([('m', Shape { advance: 1.0, size: egui::vec2(1.3, 0.5) })]);
        shapes.families.insert(FontFamily::Proportional, Family { letters, line: LINE });
        let rows = |size: f32| shapes.rows([(FontFamily::Proportional, size.to_bits(), 'm')].iter(), texture);
        assert_eq!(rows(400.0), None);
        assert!(rows(300.0).is_some());
    }
}
