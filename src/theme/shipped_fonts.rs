//! The fonts that a theme can name without a file in the themes folder.

struct Face {
    name: &'static str,
    weight: u16,
    data: &'static [u8],
}

macro_rules! face {
    ($name:literal, $weight:literal) => {
        Face { name: $name, weight: $weight, data: include_bytes!(concat!("../../assets/fonts/", $name, ".ttf")) }
    };
}

/// Each with its weights from light to bold.
const FAMILIES: &[(&str, &[Face])] = &[
    ("Unbounded", &[face!("Unbounded-Bold", 700)]),
    ("Onest", &[face!("Onest-Regular", 400), face!("Onest-SemiBold", 600), face!("Onest-Bold", 700)]),
];

/// The name of the face in `family` that comes closest to `weight`, the lighter one of two.
pub fn nearest(family: &str, weight: u16) -> Option<&'static str> {
    let (_, faces) = FAMILIES.iter().find(|(name, _)| *name == family)?;
    faces.iter().min_by_key(|face| face.weight.abs_diff(weight)).map(|face| face.name)
}

pub fn data(name: &str) -> Option<&'static [u8]> {
    FAMILIES.iter().flat_map(|(_, faces)| *faces).find(|face| face.name == name).map(|face| face.data)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use ab_glyph::{Font as _, FontRef};

    use super::super::font_file;
    use super::*;

    fn letters(font: &[u8]) -> BTreeSet<char> {
        let font = FontRef::try_from_slice(font).unwrap();
        ('\0'..=char::MAX).filter(|letter| font.glyph_id(*letter).0 != 0).collect()
    }

    #[test]
    fn the_shipped_fonts_pass_the_check_for_theme_fonts() {
        let icons = crate::ui::default_fonts().font_data["phosphor"].font.to_vec();
        let icons = letters(&icons);
        let faces: Vec<&Face> = FAMILIES.iter().flat_map(|(_, faces)| *faces).collect();
        assert_eq!(faces.len(), 4);
        for Face { name, data, .. } in faces {
            let (checked, left_out) = font_file::clean(data).unwrap_or_else(|why| panic!("{name}: {why}"));
            assert_eq!(left_out, None, "{name}");
            // egui gets them as they are, so nothing that the check takes out may matter.
            let gone: Vec<char> = letters(data).difference(&letters(&checked)).copied().collect();
            assert!(gone.iter().all(|letter| !icons.contains(letter)), "{name}: {gone:?}");
            assert!(gone.len() <= 1, "{name}: {gone:?}");
        }
    }

    #[test]
    fn every_font_comes_with_its_licence() {
        for (family, licence) in
            [("Unbounded", include_str!("../../assets/fonts/OFL-Unbounded.txt")), ("Onest", include_str!("../../assets/fonts/OFL-Onest.txt"))]
        {
            assert!(licence.starts_with("Copyright") && licence.contains("SIL OPEN FONT LICENSE Version 1.1"), "{family}");
        }
    }
}
