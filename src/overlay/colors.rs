//! The colours of the overlay, made from a cover.

use eframe::egui::Color32;
use serde_json::Value;

use crate::theme::color::{contrast, duo_for, lerp_color, palette_from_rgba, Duo, READABLE};
use crate::theme::read::DEFAULT_DUO;

/// What can be seen of a shape, which needs less than text.
const VISIBLE: f32 = 3.0;

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Colors {
    pub dark: Color32,
    pub deep: Color32,
    pub mid: Color32,
    pub light: Color32,
    pub soft: Color32,
    pub mute: Color32,
}

impl Colors {
    pub fn of(Duo { dark, mid, light }: Duo) -> Self {
        Self {
            dark,
            deep: towards(dark, light, 10, |deep| contrast(light, deep) >= READABLE),
            mid,
            light,
            soft: towards(light, dark, 25, |soft| contrast(soft, dark) >= READABLE),
            mute: towards(light, dark, 50, |mute| contrast(mute, dark) >= VISIBLE),
        }
    }

    /// Those of Flood for a grey cover, and for a file that is no picture or too large a one.
    pub fn of_cover(file: &[u8]) -> Self {
        let duo = crate::net::decode_cover(file).and_then(|picture| duo_for(palette_from_rgba(&picture, picture.width() as usize, picture.height() as usize)));
        Self::of(duo.unwrap_or(DEFAULT_DUO))
    }

    pub fn json(&self) -> Value {
        let hex = |c: Color32| format!("#{:02x}{:02x}{:02x}", c.r(), c.g(), c.b());
        serde_json::json!({ "dark": hex(self.dark), "deep": hex(self.deep), "mid": hex(self.mid), "light": hex(self.light), "soft": hex(self.soft), "mute": hex(self.mute) })
    }
}

/// `from` moved `percent` of the way to `to`, or as much of that as `is_enough` allows.
fn towards(from: Color32, to: Color32, percent: u8, is_enough: impl Fn(Color32) -> bool) -> Color32 {
    (0..=percent).rev().map(|step| lerp_color(from, to, f32::from(step) / 100.0)).find(|color| is_enough(*color)).unwrap_or(from)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::color::tests::colours;
    use crate::theme::color::to_hsl;

    fn png(pixel: [u8; 3]) -> Vec<u8> {
        png_of(8, pixel)
    }

    fn png_of(width: u32, [r, g, b]: [u8; 3]) -> Vec<u8> {
        let mut file = Vec::new();
        image::RgbaImage::from_pixel(width, 8, image::Rgba([r, g, b, 255])).write_to(&mut std::io::Cursor::new(&mut file), image::ImageFormat::Png).unwrap();
        file
    }

    #[test]
    fn every_colour_can_be_read_on_its_ground() {
        let mut next = colours(11);
        let covers: Vec<Duo> = (0..800).filter_map(|_| duo_for([next(), next(), next()])).take(500).collect();
        assert_eq!(covers.len(), 500);
        for duo in covers.into_iter().chain([DEFAULT_DUO]) {
            let of = Colors::of(duo);
            assert_eq!([of.dark, of.mid, of.light], [duo.dark, duo.mid, duo.light]);
            assert!(contrast(of.soft, of.dark) >= 4.5, "{duo:?}");
            assert!(contrast(of.light, of.deep) >= 4.5, "{duo:?}");
            assert!(contrast(of.mute, of.dark) >= 3.0, "{duo:?}");
        }
    }

    #[test]
    fn colours_far_apart_keep_their_shares() {
        let of = Colors::of(Duo { dark: Color32::BLACK, mid: Color32::from_gray(128), light: Color32::WHITE });
        assert_eq!([of.soft, of.mute, of.deep], [191, 128, 26].map(Color32::from_gray));
        assert_eq!(of.json(), serde_json::json!({ "dark": "#000000", "deep": "#1a1a1a", "mid": "#808080", "light": "#ffffff", "soft": "#bfbfbf", "mute": "#808080" }));
    }

    #[test]
    fn a_colourful_cover_gets_its_own_colours() {
        let of = Colors::of_cover(&png([200, 40, 40]));
        let (hue, saturation, _) = to_hsl(of.mid);
        assert!((hue < 0.02 || hue > 0.98) && saturation > 0.5, "{of:?}");
        assert!(of != Colors::of(DEFAULT_DUO));
    }

    #[test]
    fn a_grey_cover_gets_the_colours_of_flood() {
        for grey in [8, 128, 250] {
            assert_eq!(Colors::of_cover(&png([grey; 3])), Colors::of(DEFAULT_DUO), "{grey}");
        }
    }

    #[test]
    fn a_picture_far_wider_than_any_cover_is_not_unpacked() {
        assert_eq!(Colors::of_cover(&png_of(5000, [200, 40, 40])), Colors::of(DEFAULT_DUO));
    }

    #[test]
    fn a_file_that_is_no_picture_gets_them_too() {
        for junk in [&b""[..], b"<html>not here</html>", &png([200, 40, 40])[..20]] {
            assert_eq!(Colors::of_cover(junk), Colors::of(DEFAULT_DUO), "{junk:?}");
        }
    }
}
