//! Text that is as large as its area, and the room that large letters take in egui's font texture.

use std::collections::{BTreeMap, BTreeSet};

use eframe::egui::epaint::text::Fonts;
use eframe::egui::{self, Color32, FontFamily, FontId, Vec2, vec2};

use crate::theme::parts::{Font, TEXT_SIZE};
use crate::theme::read::MAX_LARGE_SIZES;

const SMALLEST: f32 = 12.0;
const STEP: f32 = 4.0;
/// Pixels of the font texture. Each takes 4 bytes in memory and 4 more on the graphics card.
const TEXTURE_LIMIT: usize = 4096 * 4096;

#[cfg(test)]
thread_local! {
    /// How often a size was looked for.
    static LOOKED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// What a text element shows: parts side by side.
pub type Parts = Vec<String>;

/// A letter in a font and in a size, given in its bits.
pub type Letter = (FontFamily, u32, char);

#[derive(Default)]
pub struct LargeText {
    /// By the names of the elements.
    fitted: BTreeMap<String, Fitted>,
    /// What was drawn since the font texture was last emptied.
    held: BTreeSet<Letter>,
}

struct Fitted {
    texts: Vec<Parts>,
    font: Font,
    pixels_per_point: f32,
    step: usize,
    needed: Vec2,
    /// What the next larger size would need, unless this one is the largest.
    next: Option<Vec2>,
}

impl Fitted {
    fn new(ctx: &egui::Context, texts: Vec<Parts>, font: Font, room: Vec2) -> Self {
        #[cfg(test)]
        LOOKED.set(LOOKED.get() + 1);
        let (pixels_per_point, side, definitions) =
            ctx.fonts(|fonts| (fonts.pixels_per_point(), fonts.max_texture_side(), fonts.lock().fonts.definitions().clone()));
        // egui draws every letter that it measures. In fonts of their own, the sizes that are only tried
        // are gone afterwards.
        let fonts = Fonts::new(pixels_per_point, side, definitions);
        let needed = |step: usize| {
            let width_and_height = |text: &String| fonts.layout_no_wrap(text.clone(), FontId::new(size_of(step), super::family(font)), Color32::WHITE).size();
            let beside = |all: Vec2, one: Vec2| vec2(all.x + one.x, all.y.max(one.y));
            texts.iter().map(|parts| parts.iter().map(width_and_height).fold(Vec2::ZERO, beside)).fold(Vec2::ZERO, Vec2::max)
        };
        let guess = |step: usize| {
            let share = (room / needed(step).max(Vec2::splat(1.0))).min_elem();
            (((size_of(step) * share - SMALLEST) / STEP).max(0.0) as usize).min(last_step())
        };
        let mut step = guess(guess(0));
        while step > 0 && !fits(needed(step), room) {
            step -= 1;
        }
        while step < last_step() && fits(needed(step + 1), room) {
            step += 1;
        }
        let next = (step < last_step()).then(|| needed(step + 1));
        let needed = needed(step);
        Self { texts, font, pixels_per_point, step, needed, next }
    }

    fn is_right(&self, texts: &[Parts], font: Font, pixels_per_point: f32, room: Vec2) -> bool {
        (self.font, self.pixels_per_point) == (font, pixels_per_point)
            && self.texts == texts
            && (self.step == 0 || fits(self.needed, room))
            && self.next.is_none_or(|next| !fits(next, room))
    }
}

fn size_of(step: usize) -> f32 {
    SMALLEST + STEP * step as f32
}

fn last_step() -> usize {
    ((TEXT_SIZE.end() - SMALLEST) / STEP) as usize
}

fn fits(needed: Vec2, room: Vec2) -> bool {
    needed.x <= room.x && needed.y <= room.y
}

impl LargeText {
    /// Finds the size of the element `name` anew if it is not the right one any more. Of several `texts`
    /// each has to fit.
    pub fn fit(&mut self, ctx: &egui::Context, name: &str, texts: Vec<Parts>, font: Font, room: Vec2) {
        let parts = texts.iter().map(Vec::len).max().unwrap_or(1);
        // egui rounds the width that a text may have, and every part starts on a whole pixel.
        let room = vec2(room.x.floor() - parts.saturating_sub(1) as f32, room.y);
        let known = self.fitted.get(name).is_some_and(|fitted| fitted.is_right(&texts, font, ctx.pixels_per_point(), room));
        if !known {
            self.fitted.insert(name.to_owned(), Fitted::new(ctx, texts, font, room));
        }
    }

    pub fn size(&self, name: &str) -> f32 {
        self.fitted.get(name).map_or(SMALLEST, |fitted| size_of(fitted.step))
    }

    /// Forgets the sizes of all elements that are not there now.
    pub fn keep(&mut self, names: &BTreeSet<&str>) {
        self.fitted.retain(|name, _| names.contains(name.as_str()));
    }

    /// Before `letters` are drawn: empties the font texture if it holds others in more sizes than a view
    /// can have, or has grown too large. egui itself waits until it is 16,384 pixels wide and almost as
    /// high. Everything that was laid out in this frame is void if this returns true.
    pub fn make_room(&mut self, ctx: &egui::Context, letters: BTreeSet<Letter>) -> bool {
        if letters.is_subset(&self.held) {
            return false;
        }
        let sizes: BTreeSet<u32> = self.held.union(&letters).map(|(_, size, _)| *size).collect();
        let [width, height] = ctx.fonts(Fonts::font_image_size);
        let is_full = sizes.len() > MAX_LARGE_SIZES || width * height > TEXTURE_LIMIT;
        let empties = is_full && !self.held.is_subset(&letters);
        if empties {
            self.held.clear();
            empty_font_texture(ctx);
        }
        self.held.extend(letters);
        empties
    }
}

/// egui starts anew when the limit of the texture changes, and has no other way to ask for it.
fn empty_font_texture(ctx: &egui::Context) {
    ctx.fonts(|fonts| {
        let (pixels_per_point, side) = (fonts.pixels_per_point(), fonts.max_texture_side());
        for side in [side + 1, side] {
            fonts.begin_pass(pixels_per_point, side);
        }
    });
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use eframe::egui::{vec2, Color32, FontId, Galley, Rect, Shape, Vec2};

    use super::super::tests::{only, themed};
    use super::TEXTURE_LIMIT;
    use crate::app::test_app::{song, Drawn, TestApp};
    use crate::model::{Artist, Track};
    use crate::theme::read::read;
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
        let mut test = fitted("display");
        test.app.now_open = false;
        test.app.current = titled("Twenty letters, here");
        let mut largest = 0;
        let mut sizes = std::collections::BTreeSet::new();
        for width in (480..=1920).chain((480..=1920).rev()).step_by(8) {
            test.window = vec2(width as f32, 900.0);
            let drawn = test.frame(vec![]);
            sizes.insert(font(&galley(&drawn, "Twenty letters, here")).size as u32);
            largest = largest.max(pixels(&test));
            let held: std::collections::BTreeSet<u32> = test.app.large_text.held.iter().map(|(_, size, _)| *size).collect();
            assert!(held.len() <= 2, "{} large sizes are kept", held.len());
        }
        assert!(sizes.len() > 15, "{sizes:?}");
        assert!(largest <= TEXTURE_LIMIT / 2, "{largest} pixels");
    }

    #[test]
    fn many_songs_in_large_letters_do_not_fill_the_font_texture() {
        let sections = "[main.title]\nsize = 400\n";
        let text = format!("format = 2\nname = \"Test\"\n[main]\ncolumns = [\"1fr\"]\nrows = [\"1fr\", \"1fr\", \"88\", \"44\"]\nlayout = \"\"\"\ntitle\ncontent\ncontrols\nsettings\n\"\"\"\n{sections}");
        let mut test = TestApp::new(vec2(1440.0, 900.0));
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
        assert!(largest <= 2 * TEXTURE_LIMIT, "{largest} pixels");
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
            assert_eq!(test.app.large_text.size("title"), 12.0, "{window:?}");
        }
    }
}
