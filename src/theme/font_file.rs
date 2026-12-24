//! What is in a font file. egui panics over fonts that are broken or have huge letters, and a small file can
//! hold a letter that takes hours to draw. So everything is looked at first, and egui gets a file with only
//! what was looked at in it.

use std::collections::BTreeMap;
use std::ops::RangeInclusive;

use ab_glyph::{Font as _, FontRef, GlyphId};
use eframe::egui::epaint::text::Fonts;
use eframe::egui::{Color32, FontData, FontDefinitions, FontFamily, FontId};

use super::font_steps::{check_outlines, check_steps};

/// In font sizes, across and up or down. In no texture that a graphics card can have, the largest text of
/// the app is wider then or fills more than half of it, which is where egui panics.
pub const WIDEST: f32 = 7.0;
pub const HIGHEST: f32 = 3.5;
/// The height of a line in font sizes.
const LINE: RangeInclusive<f32> = 0.5..=3.0;
const MAX_LETTERS: usize = 200_000;
/// Icons of the app are here. Many fonts have others in the same places.
const ICONS: RangeInclusive<char> = '\u{e000}'..='\u{f8ff}';

pub const UNREADABLE: &str = "it is damaged, or no font at all";
pub const TOO_COMPLICATED: &str = "its letters are too complicated";

pub type Checked<T> = Result<T, String>;
pub type Tables<'a> = BTreeMap<[u8; 4], &'a [u8]>;

/// The same font without anything that is not needed, or why it cannot be used.
pub fn clean(file: &[u8]) -> Checked<Vec<u8>> {
    let mut tables = tables(file)?;
    let is_true_type = tables.contains_key(b"glyf") && tables.contains_key(b"loca");
    let outlines: &[&[u8; 4]] = if is_true_type { &[b"glyf", b"loca"] } else { &[b"CFF "] };
    let needed = [&[b"head", b"hhea", b"maxp", b"hmtx", b"cmap"][..], outlines].concat();
    if needed.iter().any(|tag| !tables.contains_key(*tag)) {
        return Err(UNREADABLE.to_owned());
    }
    let pairs = tables.remove(b"kern").unwrap_or_default();
    tables.retain(|tag, _| needed.contains(&tag) || tag == b"OS/2");
    check_letter_lists(tables[b"cmap"]).ok_or(UNREADABLE)??;

    let font = assemble(&tables);
    let font = FontRef::try_from_slice(&font).map_err(|_| UNREADABLE)?;
    let letters: Vec<(char, u16)> = ('\0'..=char::MAX)
        .filter(|letter| !ICONS.contains(letter))
        .map(|letter| (letter, font.glyph_id(letter).0))
        .filter(|(_, glyph)| *glyph != 0)
        .take(MAX_LETTERS + 1)
        .collect();
    if letters.len() > MAX_LETTERS {
        return Err(TOO_COMPLICATED.to_owned());
    }
    // Each with one of its letters, to name it.
    let glyphs: BTreeMap<u16, char> = letters.iter().rev().map(|(letter, glyph)| (*glyph, *letter)).collect();
    check_steps(&tables, &letters)?;
    check_lines(&font)?;
    check_sizes(&font, &glyphs)?;
    check_outlines(&font, &letters)?;

    let letters = letter_list(&letters);
    let pairs = pair_list(pairs, &font);
    tables.insert(*b"cmap", &letters);
    if let Some(pairs) = &pairs {
        tables.insert(*b"kern", pairs);
    }
    let font = assemble(&tables);
    write_alphabet(font.clone());
    Ok(font)
}

fn check_lines(font: &FontRef) -> Checked<()> {
    let size = font.units_per_em().filter(|size| (16.0..=16384.0).contains(size)).ok_or(UNREADABLE)?;
    let (up, down, gap) = (font.ascent_unscaled() / size, -font.descent_unscaled() / size, font.line_gap_unscaled() / size);
    let sides = 0.0..=*LINE.end();
    if LINE.contains(&(up + down)) && LINE.contains(&(up + down + gap)) && sides.contains(&up) && sides.contains(&down) {
        return Ok(());
    }
    Err("its lines are far too low or too high".to_owned())
}

fn check_sizes(font: &FontRef, glyphs: &BTreeMap<u16, char>) -> Checked<()> {
    let size = font.units_per_em().ok_or(UNREADABLE)?;
    let mut is_empty = true;
    for (glyph, letter) in glyphs {
        let glyph = GlyphId(*glyph);
        let mut fits = font.h_advance_unscaled(glyph) <= WIDEST * size;
        if let Some(outline) = font.outline(glyph) {
            let bounds = outline.bounds;
            // y goes up here, and `min` is at the top.
            let (across, up) = (-WIDEST * size..=WIDEST * size, -HIGHEST * size..=HIGHEST * size);
            fits &= across.contains(&bounds.min.x) && across.contains(&bounds.max.x) && bounds.max.x - bounds.min.x <= WIDEST * size;
            fits &= up.contains(&bounds.min.y) && up.contains(&bounds.max.y) && bounds.min.y - bounds.max.y <= HIGHEST * size;
            is_empty = false;
        }
        if !fits {
            let code = u32::from(*letter);
            let shown = if letter.is_alphanumeric() { format!("\"{letter}\" (U+{code:04X})") } else { format!("U+{code:04X}") };
            return Err(format!("its letter {shown} is far too large"));
        }
    }
    if is_empty { Err("it has no letters".to_owned()) } else { Ok(()) }
}

/// The way that egui goes with it, for the letters that everybody needs.
fn write_alphabet(font: Vec<u8>) {
    let mut definitions = FontDefinitions::empty();
    definitions.font_data.insert("font".to_owned(), FontData::from_owned(font).into());
    for family in definitions.families.values_mut() {
        family.push("font".to_owned());
    }
    let fonts = Fonts::new(1.0, 2048, definitions);
    for size in [10.0, 32.0, 64.0] {
        fonts.layout_no_wrap((' '..='~').collect(), FontId::new(size, FontFamily::Proportional), Color32::WHITE);
    }
}

pub struct Bytes<'a>(pub &'a [u8]);

impl<'a> Bytes<'a> {
    pub fn at(data: &'a [u8], at: usize) -> Option<Self> {
        data.get(at..).map(Self)
    }

    pub fn take(&mut self, count: usize) -> Option<&'a [u8]> {
        let (taken, rest) = self.0.split_at_checked(count)?;
        self.0 = rest;
        Some(taken)
    }

    pub fn array<const N: usize>(&mut self) -> Option<[u8; N]> {
        self.take(N)?.try_into().ok()
    }

    pub fn u8(&mut self) -> Option<u8> {
        self.array().map(u8::from_be_bytes)
    }

    pub fn u16(&mut self) -> Option<u16> {
        self.array().map(u16::from_be_bytes)
    }

    pub fn i16(&mut self) -> Option<i16> {
        self.array().map(i16::from_be_bytes)
    }

    pub fn u32(&mut self) -> Option<u32> {
        self.array().map(u32::from_be_bytes)
    }

    pub fn i32(&mut self) -> Option<i32> {
        self.array().map(i32::from_be_bytes)
    }
}

pub fn u16_at(data: &[u8], at: usize) -> Option<u16> {
    Bytes::at(data, at)?.u16()
}

pub fn tables(file: &[u8]) -> Checked<Tables<'_>> {
    let mut start = Bytes(file);
    match &start.array().ok_or(UNREADABLE)? {
        [0, 1, 0, 0] | b"true" | b"OTTO" => {}
        b"ttcf" => return Err("it is a collection of fonts, only a single one can be used".to_owned()),
        _ => return Err(UNREADABLE.to_owned()),
    }
    let mut read = || {
        let count = start.u16()?;
        start.take(6)?;
        let mut tables = Tables::new();
        for _ in 0..count {
            let tag = start.array()?;
            start.take(4)?;
            let (from, length) = (start.u32()? as usize, start.u32()? as usize);
            // Many fonts have broken tables that nobody needs.
            if let Some(table) = file.get(from..from.checked_add(length)?) {
                tables.insert(tag, table);
            }
        }
        Some(tables)
    };
    read().ok_or_else(|| UNREADABLE.to_owned())
}

pub fn assemble(tables: &Tables) -> Vec<u8> {
    let version = if tables.contains_key(b"CFF ") { *b"OTTO" } else { [0, 1, 0, 0] };
    let mut file = [&version[..], &(tables.len() as u16).to_be_bytes(), &[0; 6]].concat();
    let mut at = file.len() + 16 * tables.len();
    for (tag, table) in tables {
        file.extend([&tag[..], &[0; 4], &(at as u32).to_be_bytes(), &(table.len() as u32).to_be_bytes()].concat());
        at += table.len().next_multiple_of(4);
    }
    for table in tables.values() {
        file.extend_from_slice(table);
        file.resize(file.len().next_multiple_of(4), 0);
    }
    file
}

/// Every letter is looked for in one list after the other, and in those of format 13 from the start to the end.
fn check_letter_lists(cmap: &[u8]) -> Option<Checked<()>> {
    let count = u16_at(cmap, 2)?;
    if count > 32 {
        return Some(Err(TOO_COMPLICATED.to_owned()));
    }
    for list in 0..usize::from(count) {
        let at = Bytes::at(cmap, 4 + 8 * list + 4)?.u32()? as usize;
        if u16_at(cmap, at) == Some(13) {
            return Some(Err("it only has signs that stand for missing letters".to_owned()));
        }
    }
    Some(Ok(()))
}

/// `letters` as a table of format 12, which has groups of letters whose glyphs follow each other as well.
pub fn letter_list(letters: &[(char, u16)]) -> Vec<u8> {
    let mut groups: Vec<[u32; 3]> = Vec::new();
    for (letter, glyph) in letters {
        let (letter, glyph) = (u32::from(*letter), u32::from(*glyph));
        match groups.last_mut() {
            Some([first, last, start]) if *last + 1 == letter && *start + (letter - *first) == glyph => *last = letter,
            _ => groups.push([letter, letter, glyph]),
        }
    }
    let list = [16 + 12 * groups.len() as u32, 0, groups.len() as u32];
    let numbers = list.into_iter().chain(groups.into_iter().flatten());
    let header: [u16; 8] = [0, 1, 3, 10, 0, 12, 12, 0];
    header.iter().flat_map(|number| number.to_be_bytes()).chain(numbers.flat_map(u32::to_be_bytes)).collect()
}

/// The distances between pairs of letters that make sense, as a table with one list. Without the others, a
/// line could be less than nothing wide.
fn pair_list(kern: &[u8], font: &FontRef) -> Option<Vec<u8>> {
    const HORIZONTAL: u16 = 1;
    let size = font.units_per_em()?;
    let mut start = Bytes(kern);
    if start.u16()? != 0 || start.u16()? == 0 {
        return None;
    }
    start.take(4)?;
    // The upper half is the format of the list, and the lower one what it is about.
    if start.u16()? != HORIZONTAL {
        return None;
    }
    let count = start.u16()?;
    start.take(6)?;
    let mut pairs = BTreeMap::new();
    for _ in 0..count {
        let Some((left, right, distance)) = start.u16().zip(start.u16()).zip(start.i16()).map(|((a, b), c)| (a, b, c)) else { break };
        let shift = f32::from(distance);
        if shift.abs() <= size && font.h_advance_unscaled(GlyphId(left)) + shift >= 0.0 {
            pairs.insert((left, right), distance);
        }
    }
    let count = pairs.len() as u16;
    let header = [0, 1, 0, count.wrapping_mul(6).wrapping_add(14), HORIZONTAL, count, 0, 0, 0];
    let pairs = pairs.into_iter().flat_map(|((left, right), distance)| [left, right, distance as u16]);
    Some(header.into_iter().chain(pairs).flat_map(u16::to_be_bytes).collect())
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::super::test_fonts::{boxes, cff, drawn_box, edited, made_of, outline, real, short, true_type, with};
    use super::*;

    const BOX: [i16; 4] = [20, -180, 980, 780];
    /// Five steps like any other, but next to no length.
    const DOT: [i16; 4] = [0, 0, 5, 5];

    #[track_caller]
    fn refused(font: &[u8]) -> String {
        let start = Instant::now();
        let why = clean(font).map(|_| "it is used").unwrap_err();
        assert!(start.elapsed() < Duration::from_secs(20), "{why}, after {:?}", start.elapsed());
        why
    }

    fn letters(count: usize) -> Vec<(char, u16)> {
        ('\u{4e00}'..).zip(1..).take(count).collect()
    }

    #[test]
    fn letters_made_of_letters_cannot_take_forever() {
        // Each has ten times as many boxes as the one before. Enough for the limit, but not for the memory.
        let glyphs: Vec<Vec<u8>> = std::iter::once(outline(&[BOX])).chain((1..6).map(|below| made_of(&[below; 10]))).collect();
        assert_eq!(refused(&true_type(&letters(6), &glyphs)), TOO_COMPLICATED);
        assert!(clean(&true_type(&letters(2), &glyphs)).is_ok());
        // Empty and cut off parts before the others do not hide them.
        let hidden = [vec![outline(&[BOX]), vec![], vec![0, 0]], (3..13).map(|below| made_of(&[2, 3, 1, below, below, below])).collect()].concat();
        assert_eq!(refused(&true_type(&letters(13), &hidden)), TOO_COMPLICATED);
        // Those that are made of themselves are empty.
        for parts in [vec![2], vec![2; 10], vec![1, 3], vec![3, 3]] {
            assert!(clean(&true_type(&letters(3), &[outline(&[BOX]), made_of(&parts), made_of(&[2])])).is_ok(), "{parts:?}");
        }

        let end = vec![14];
        let calls = |part: i16, command: u8| [short(part - 107), vec![command]].concat();
        let nested = |command: u8, first: Vec<u8>| {
            let deeper = (0..4).map(|below| [calls(below, command).repeat(20), vec![11]].concat());
            std::iter::once([first, vec![11]].concat()).chain(deeper).collect::<Vec<_>>()
        };
        for first in [vec![], drawn_box()] {
            for split in [false, true] {
                for (command, shared, own) in [(29, nested(29, first.clone()), vec![]), (10, vec![], nested(10, first.clone()))] {
                    let font = |part: i16| cff(&letters(1), &[[drawn_box(), calls(part, command), end.clone()].concat()], &shared, &own, split);
                    assert_eq!(refused(&font(4)), TOO_COMPLICATED, "{command} {split}");
                    clean(&font(0)).unwrap();
                }
            }
        }
        let forever = [calls(0, 29).repeat(20), vec![11]].concat();
        let font = cff(&letters(2), &[[drawn_box(), end.clone()].concat(), [calls(0, 29), end].concat()], &[forever], &[], false);
        assert!(clean(&font).is_ok());
    }

    #[test]
    fn one_letter_cannot_have_any_number_of_points() {
        assert!(clean(&true_type(&letters(1), &[outline(&[DOT; 890])])).is_ok());
        assert_eq!(refused(&true_type(&letters(1), &[outline(&[DOT; 910])])), TOO_COMPLICATED);
        // Moves start where the box before has ended.
        let same = [short(0), short(-5), vec![21], short(5), short(5), short(-5), vec![6]].concat();
        let font = |boxes: usize| cff(&letters(1), &[[drawn_box(), same.repeat(boxes), vec![14]].concat()], &[], &[], false);
        assert!(clean(&font(630)).is_ok());
        assert_eq!(refused(&font(650)), TOO_COMPLICATED);
    }

    #[test]
    fn many_letters_cannot_take_forever() {
        let glyphs = vec![made_of(&[2500]); 2499].into_iter().chain([outline(&[DOT; 890])]).collect::<Vec<_>>();
        assert_eq!(refused(&true_type(&letters(2500), &glyphs)), TOO_COMPLICATED);

        let every: Vec<(char, u16)> = ('\0'..='\u{3ffff}').map(|letter| (letter, 1)).collect();
        assert_eq!(refused(&true_type(&every, &[outline(&[BOX])])), TOO_COMPLICATED);
    }

    #[test]
    fn the_letters_of_a_screen_count_together() {
        const TOO_MANY: &str = "it has too many large or complicated letters";
        // All letters share one outline, which egui does not know.
        let same = |rects: &[[i16; 4]]| true_type(&letters(5000).into_iter().map(|(letter, _)| (letter, 1)).collect::<Vec<_>>(), &[outline(rects)]);
        assert!(clean(&same(&[DOT; 199])).is_ok());
        assert_eq!(refused(&same(&[DOT; 201])), TOO_MANY);
        // Only the heaviest ones count.
        let few = |heavy: usize| true_type(&letters(5000).into_iter().map(|(letter, at)| (letter, if usize::from(at) <= heavy { 1 } else { 2 })).collect::<Vec<_>>(), &[outline(&[DOT; 890]), outline(&[BOX])]);
        assert!(clean(&few(44)).is_ok());
        assert_eq!(refused(&few(45)), TOO_MANY);

        // Few steps, but lines as long as 20 font sizes in each.
        let long = |lines: usize| vec![[0, 0, 7000, 100]; lines];
        assert!(clean(&true_type(&letters(1), &[outline(&long(6))])).is_ok());
        assert_eq!(refused(&true_type(&letters(1), &[outline(&long(8))])), TOO_COMPLICATED);
        assert!(clean(&same(&long(2))).is_ok());
        assert_eq!(refused(&same(&long(3))), TOO_MANY);

        assert!(clean(&same(&[[0, 0, 1700, 1700]])).is_ok());
        assert_eq!(refused(&same(&[[0, 0, 1800, 1800]])), TOO_MANY);
    }

    #[test]
    fn lists_of_letters_cannot_take_forever() {
        let font = boxes("abc");
        let list = |count: u16, format: u16| {
            let places = (0..count).flat_map(|_| [0, 3, 0, 1, 0, 0, 0, 0]).collect::<Vec<u8>>();
            let mut cmap = [&[0, 0][..], &count.to_be_bytes(), &places].concat();
            let at = cmap.len() as u32;
            for place in cmap[4..].chunks_mut(8) {
                place[4..].copy_from_slice(&at.to_be_bytes());
            }
            cmap.extend(&letter_list(&[('a', 1)])[12..]);
            cmap[at as usize..][..2].copy_from_slice(&format.to_be_bytes());
            with(&font, &[(b"cmap", &cmap)])
        };
        assert!(clean(&list(32, 12)).is_ok());
        assert_eq!(refused(&list(33, 12)), TOO_COMPLICATED);
        assert_eq!(refused(&list(1, 13)), "it only has signs that stand for missing letters");
    }

    #[test]
    fn a_letter_of_any_script_can_be_too_large() {
        let font = |rect: [i16; 4]| true_type(&[('a', 1), ('↔', 3), ('夜', 2)],&[outline(&[BOX]), outline(&[rect]), outline(&[BOX])]);
        for fits in [BOX, [0, 0, 7000, 900], [0, 0, 900, 3500], [-3000, -1000, 4000, 2500]] {
            assert!(clean(&font(fits)).is_ok(), "{fits:?}");
        }
        for rect in [[0, 0, 7001, 900], [0, 0, 900, 3501], [-4000, 0, 3500, 900], [7100, 0, 7900, 900], [0, -3600, 900, -3000], [0, 3400, 900, 3600]] {
            assert_eq!(refused(&font(rect)), "its letter \"夜\" (U+591C) is far too large", "{rect:?}");
        }
        let wide = edited(&font(BOX), b"hmtx", |hmtx| hmtx[12..14].copy_from_slice(&7001_u16.to_be_bytes()));
        assert_eq!(refused(&wide), "its letter U+2194 is far too large");
    }

    #[test]
    fn lines_have_a_height_that_can_be_used() {
        let font = |up: i16, down: i16, gap: i16| {
            edited(&boxes("abc"), b"hhea", |hhea| {
                for (at, value) in [(4, up), (6, down), (8, gap)] {
                    hhea[at..at + 2].copy_from_slice(&value.to_be_bytes());
                }
            })
        };
        for (up, down, gap) in [(900, -200, 0), (1100, -400, 500), (500, 0, 0), (2000, -1000, 0)] {
            assert!(clean(&font(up, down, gap)).is_ok(), "{up} {down} {gap}");
        }
        for (up, down, gap) in [(0, 0, 0), (-200, -900, 0), (200, 900, 0), (32767, -32768, 0), (900, -200, 32767), (900, -200, -1000), (3500, 3000, 0)] {
            assert_eq!(refused(&font(up, down, gap)), "its lines are far too low or too high", "{up} {down} {gap}");
        }
        for size in [0, 15, 16385_u16] {
            let font = edited(&boxes("abc"), b"head", |head| head[18..20].copy_from_slice(&size.to_be_bytes()));
            assert_eq!(refused(&font), UNREADABLE, "{size}");
        }
    }

    #[test]
    fn only_what_was_looked_at_is_left() {
        let font = with(&real(), &[(b"gvar", b"broken"), (b"GSUB", b"anything"), (b"CFF ", b"broken")]);
        let clean = clean(&font).unwrap();
        let left: Vec<&[u8; 4]> = tables(&clean).unwrap().into_keys().map(|tag| &*Box::leak(Box::new(tag))).collect();
        assert_eq!(left, [b"OS/2", b"cmap", b"glyf", b"head", b"hhea", b"hmtx", b"loca", b"maxp"]);
        assert_eq!(super::clean(&clean).unwrap(), clean);
        let [before, after] = [&real(), &clean].map(|font| FontRef::try_from_slice(font).unwrap().glyph_id('Ж'));
        assert!(before.0 != 0 && before == after);
    }

    #[test]
    fn icons_stay_those_of_the_app() {
        let clean = clean(&boxes("a\u{e000}\u{e3d0}\u{f8ff}")).unwrap();
        let font = FontRef::try_from_slice(&clean).unwrap();
        assert_eq!("a\u{e000}\u{e3d0}\u{f8ff}".chars().map(|letter| font.glyph_id(letter).0).collect::<Vec<_>>(), [1, 0, 0, 0]);
        assert_eq!(refused(&boxes("\u{e000}")), "it has no letters");
    }

    #[test]
    fn pairs_of_letters_cannot_go_backwards() {
        let pairs = [(1, 1, -300_i16), (1, 2, -1001), (1, 3, 1001), (2, 1, 200), (9, 1, -1)];
        let list: Vec<u8> = pairs.iter().flat_map(|(left, right, distance)| [*left, *right, *distance as u16]).flat_map(u16::to_be_bytes).collect();
        let table = |format: u16| [&[0, 1, 0, 44, format, 5, 0, 0, 0].map(u16::to_be_bytes).concat()[..], &list].concat();
        let font = true_type(&[('a', 1), ('b', 2), ('c', 3)], &vec![outline(&[BOX]); 3]);
        let distances = |kern: &[u8]| {
            let clean = clean(&with(&font, &[(b"kern", kern)])).unwrap();
            let font = FontRef::try_from_slice(&clean).unwrap();
            pairs.map(|(left, right, _)| font.kern_unscaled(GlyphId(left), GlyphId(right)))
        };
        assert_eq!(distances(&table(1)), [-300.0, 0.0, 0.0, 200.0, 0.0]);
        assert_eq!(distances(&table(0x201)), [0.0; 5]);
        assert_eq!(distances(&table(1)[..20]), [0.0; 5]);
    }

    #[test]
    fn some_files_are_refused_as_a_whole() {
        assert_eq!(refused(b"ttcf\0\x01\0\0"), "it is a collection of fonts, only a single one can be used");
        // Two letters on top of each other.
        let old = [short(0), short(0), short(65), short(65), vec![14]].concat();
        assert_eq!(refused(&cff(&letters(1), &[old], &[], &[], false)), "it is built in an outdated way");
        assert_eq!(refused(&true_type(&letters(1), &[vec![]])), "it has no letters");
    }
}
