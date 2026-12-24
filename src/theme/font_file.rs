//! What is in a font file. egui panics over fonts that are broken or have huge letters, and a small file can
//! hold a letter that takes hours to draw. So everything is looked at first, and egui gets a file with only
//! what was looked at in it.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::RangeInclusive;

use ab_glyph::{Font as _, FontRef, GlyphId, Outline};
use eframe::egui::epaint::text::Fonts;
use eframe::egui::{Color32, FontData, FontDefinitions, FontFamily, FontId};

use super::font_steps::{check_screen, count_steps, length, Work, LETTER_LENGTH};

/// In font sizes, across and up or down. In no texture that a graphics card can have, the largest text of
/// the app is wider then or fills more than half of it, which is where egui panics.
pub const WIDEST: f32 = 7.0;
pub const HIGHEST: f32 = 3.5;
/// The height of a line in font sizes.
const LINE: RangeInclusive<f32> = 0.5..=3.0;
const MAX_LETTERS: usize = 200_000;
/// Icons of the app are here. Many fonts have others in the same places.
const ICONS: RangeInclusive<char> = '\u{e000}'..='\u{f8ff}';
/// So many letters that break a limit are left out. With more, the font is refused.
const MOST_LEFT_OUT: usize = 16;
/// What the app itself writes, besides ASCII and Latin-1.
const WRITTEN: &str = "–—’“”•…‹›←↑→↓−∞◻";

pub const UNREADABLE: &str = "it is damaged, or no font at all";
pub const TOO_COMPLICATED: &str = "its letters are too complicated";

pub type Checked<T> = Result<T, String>;
pub type Tables<'a> = BTreeMap<[u8; 4], &'a [u8]>;

/// The same font without anything that is not needed, and what is missing in it, or why it cannot be used.
pub fn clean(file: &[u8]) -> Checked<(Vec<u8>, Option<String>)> {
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
    let mut letters = Letters::of(&tables, &font)?;
    let left_out = [letters.leave_out()?, letters.leave_out_empty()].into_iter().flatten().collect::<Vec<_>>();
    let left_out = (!left_out.is_empty()).then(|| format!("left out {}", left_out.join(" and ")));

    // egui takes a letter that is not in the list from the next font.
    let letters = letter_list(&letters.all);
    let pairs = pair_list(pairs, &font);
    tables.insert(*b"cmap", &letters);
    if let Some(pairs) = &pairs {
        tables.insert(*b"kern", pairs);
    }
    let font = assemble(&tables);
    check(&font)?;
    write_alphabet(font.clone());
    Ok((font, left_out))
}

/// Looks at what egui gets.
fn check(font: &[u8]) -> Checked<()> {
    let tables = tables(font)?;
    let font = FontRef::try_from_slice(font).map_err(|_| UNREADABLE)?;
    let letters = Letters::of(&tables, &font)?;
    if let Some((letter, fault)) = letters.faults().next() {
        return Err(fault.of(letter));
    }
    if letters.is_empty {
        return Err("it has no letters".to_owned());
    }
    check_screen(&letters.all, &letters.work)
}

#[derive(Clone, Copy, PartialEq)]
enum Fault {
    TooLarge,
    TooComplicated,
}

impl Fault {
    fn of(self, letter: char) -> String {
        match self {
            Self::TooLarge if letter.is_alphanumeric() => format!("its letter \"{letter}\" ({}) is far too large", code(letter)),
            Self::TooLarge => format!("its letter {} is far too large", code(letter)),
            Self::TooComplicated => TOO_COMPLICATED.to_owned(),
        }
    }
}

fn code(letter: char) -> String {
    format!("U+{:04X}", u32::from(letter))
}

fn is_written_by_the_app(letter: char) -> bool {
    (' '..='~').contains(&letter) || ('\u{a0}'..='ÿ').contains(&letter) || WRITTEN.contains(letter)
}

/// The letters of a font with their glyphs.
struct Letters {
    all: Vec<(char, u16)>,
    work: BTreeMap<u16, Work>,
    /// Glyphs that are too large.
    large: BTreeSet<u16>,
    /// Nothing of them can be seen.
    is_empty: bool,
}

impl Letters {
    fn of(tables: &Tables, font: &FontRef) -> Checked<Self> {
        let all: Vec<(char, u16)> = ('\0'..=char::MAX)
            .filter(|letter| !ICONS.contains(letter))
            .map(|letter| (letter, font.glyph_id(letter).0))
            .filter(|(_, glyph)| *glyph != 0)
            .take(MAX_LETTERS + 1)
            .collect();
        if all.len() > MAX_LETTERS {
            return Err(TOO_COMPLICATED.to_owned());
        }
        let steps = count_steps(tables, &all)?;
        let size = check_lines(font)?;
        let mut letters = Self { all, work: BTreeMap::new(), large: BTreeSet::new(), is_empty: true };
        for (glyph, steps) in steps {
            // With too many steps, the outline could fill the memory.
            let outline = if steps.is_finite() { font.outline(GlyphId(glyph)) } else { None };
            letters.is_empty &= outline.is_none();
            if !fits(font, glyph, outline.as_ref(), size) {
                letters.large.insert(glyph);
            }
            let (length, area) = outline.map_or((0.0, 0.0), |outline| (length(&outline) / size, (outline.bounds.width() * outline.bounds.height()).abs() / size / size));
            letters.work.insert(glyph, Work { steps, length, area });
        }
        Ok(letters)
    }

    /// The letters that break a limit for one letter.
    fn faults(&self) -> impl Iterator<Item = (char, Fault)> + '_ {
        self.all.iter().filter_map(|(letter, glyph)| {
            let work = &self.work[glyph];
            if self.large.contains(glyph) {
                return Some((*letter, Fault::TooLarge));
            }
            (work.steps.is_infinite() || work.length > LETTER_LENGTH).then_some((*letter, Fault::TooComplicated))
        })
    }

    /// Removes these letters, and says which.
    fn leave_out(&mut self) -> Checked<Option<String>> {
        let faults: Vec<(char, Fault)> = self.faults().collect();
        let Some(first) = faults.first() else { return Ok(None) };
        let written = faults.iter().find(|(letter, _)| is_written_by_the_app(*letter));
        if let Some((letter, fault)) = written.or((faults.len() > MOST_LEFT_OUT).then_some(first)) {
            return Err(fault.of(*letter));
        }
        self.all.retain(|(letter, _)| !faults.iter().any(|(left_out, _)| left_out == letter));
        let has = |fault| faults.iter().any(|(_, other)| *other == fault);
        let why = match (has(Fault::TooLarge), has(Fault::TooComplicated)) {
            (true, true) => "far too large or complicated",
            (true, false) => "far too large",
            _ => "too complicated",
        };
        let letters: Vec<char> = faults.into_iter().map(|(letter, _)| letter).collect();
        Ok(Some(count_and_name(&letters, why)))
    }

    /// The same for those of which nothing can be seen, any number of them. Text would be gone without a word.
    /// Good fonts have a few empty ones too, in scripts that hardly anyone writes. Nobody has to know of these.
    fn leave_out_empty(&mut self) -> Option<String> {
        let mut empty = Vec::new();
        self.all.retain(|(letter, glyph)| {
            let stays = self.work[glyph].length > 0.0 || !should_be_visible(*letter);
            if !stays {
                empty.push(*letter);
            }
            stays
        });
        let matters = empty.len() > MOST_LEFT_OUT || empty.iter().any(|letter| is_written_by_the_app(*letter));
        matters.then(|| count_and_name(&empty, "empty"))
    }
}

fn should_be_visible(letter: char) -> bool {
    // Unicode counts these as letters, but they only fill a place.
    let is_filler = matches!(letter as u32, 0x115f | 0x1160 | 0x3164 | 0xffa0);
    (letter.is_alphanumeric() || letter.is_ascii_punctuation()) && !is_filler
}

fn count_and_name(letters: &[char], why: &str) -> String {
    const NAMED: usize = 4;
    let count = letters.len();
    let what = if count == 1 { "1 letter that is".to_owned() } else { format!("{count} letters that are") };
    let names: Vec<String> = letters.iter().take(NAMED).map(|letter| code(*letter)).collect();
    let more = if count > NAMED { format!(" and {} more", count - NAMED) } else { String::new() };
    format!("{what} {why} ({}{more})", names.join(", "))
}

/// Returns the font size.
fn check_lines(font: &FontRef) -> Checked<f32> {
    let size = font.units_per_em().filter(|size| (16.0..=16384.0).contains(size)).ok_or(UNREADABLE)?;
    let (up, down, gap) = (font.ascent_unscaled() / size, -font.descent_unscaled() / size, font.line_gap_unscaled() / size);
    let sides = 0.0..=*LINE.end();
    if LINE.contains(&(up + down)) && LINE.contains(&(up + down + gap)) && sides.contains(&up) && sides.contains(&down) {
        return Ok(size);
    }
    Err("its lines are far too low or too high".to_owned())
}

fn fits(font: &FontRef, glyph: u16, outline: Option<&Outline>, size: f32) -> bool {
    let (across, up) = (-WIDEST * size..=WIDEST * size, -HIGHEST * size..=HIGHEST * size);
    // y goes up here, and `min` is at the top.
    let outline_fits = outline.is_none_or(|Outline { bounds, .. }| {
        across.contains(&bounds.min.x) && across.contains(&bounds.max.x) && bounds.max.x - bounds.min.x <= WIDEST * size
            && up.contains(&bounds.min.y) && up.contains(&bounds.max.y) && bounds.min.y - bounds.max.y <= HIGHEST * size
    });
    outline_fits && font.h_advance_unscaled(GlyphId(glyph)) <= WIDEST * size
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

    /// The first ones can never be left out.
    fn letters(count: usize) -> Vec<(char, u16)> {
        ('a'..='z').chain('\u{4e00}'..).zip(1..).take(count).collect()
    }

    /// Whether egui draws these letters with `font`, and not with the next one.
    fn has(font: &[u8], letters: &str) -> Vec<bool> {
        let font = FontRef::try_from_slice(font).unwrap();
        letters.chars().map(|letter| font.glyph_id(letter).0 != 0).collect()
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
        let font = |rect: [i16; 4]| true_type(&[('a', 1), ('↔', 3), ('夜', 2)], &[outline(&[BOX]), outline(&[rect]), outline(&[BOX])]);
        let left_out = |font: &[u8]| clean(font).unwrap().1.unwrap_or_default();
        for fits in [BOX, [0, 0, 7000, 900], [0, 0, 900, 3500], [-3000, -1000, 4000, 2500]] {
            assert_eq!(left_out(&font(fits)), "", "{fits:?}");
        }
        for rect in [[0, 0, 7001, 900], [0, 0, 900, 3501], [-4000, 0, 3500, 900], [7100, 0, 7900, 900], [0, -3600, 900, -3000], [0, 3400, 900, 3600]] {
            assert_eq!(left_out(&font(rect)), "left out 1 letter that is far too large (U+591C)", "{rect:?}");
        }
        let wide = edited(&font(BOX), b"hmtx", |hmtx| hmtx[12..14].copy_from_slice(&7001_u16.to_be_bytes()));
        assert_eq!(left_out(&wide), "left out 1 letter that is far too large (U+2194)");
    }

    #[test]
    fn a_rare_letter_that_breaks_a_limit_is_left_out() {
        const WIDE: [i16; 4] = [0, 0, 7001, 900];
        let kinds = [
            ("far too large", vec![WIDE]),
            ("far too large", vec![[0, 0, 900, 3501]]),
            ("too complicated", vec![DOT; 910]),
            // Too long for a screen on its own.
            ("too complicated", vec![[0, 0, 7000, 100]; 600]),
        ];
        for (why, rects) in kinds {
            let font = true_type(&[('a', 1), ('\u{fdfc}', 1), ('\u{fdfd}', 2), ('\u{fdfe}', 1)], &[outline(&[BOX]), outline(&rects)]);
            let (clean, left_out) = clean(&font).unwrap();
            assert_eq!(left_out.unwrap(), format!("left out 1 letter that is {why} (U+FDFD)"));
            assert_eq!(has(&clean, "a\u{fdfc}\u{fdfd}\u{fdfe}"), [true, true, false, true]);
            assert_eq!(super::clean(&clean).unwrap(), (clean, None));
        }
        let wide = [short(0), short(0), vec![21], short(7001), short(900), short(-7001), vec![6, 14]].concat();
        let font = cff(&[('a', 1), ('\u{fdfd}', 2), ('\u{fdfe}', 1)], &[[drawn_box(), vec![14]].concat(), wide], &[], &[], false);
        let (clean, left_out) = clean(&font).unwrap();
        assert_eq!(left_out.unwrap(), "left out 1 letter that is far too large (U+FDFD)");
        assert_eq!(has(&clean, "a\u{fdfd}\u{fdfe}"), [true, false, true]);

        let of_both = true_type(&[('a', 1), ('ا', 2), ('ب', 3)], &[outline(&[BOX]), outline(&[WIDE]), outline(&[DOT; 910])]);
        assert_eq!(super::clean(&of_both).unwrap().1.unwrap(), "left out 2 letters that are far too large or complicated (U+0627, U+0628)");
    }

    #[test]
    fn only_a_few_letters_are_left_out_and_none_of_the_app() {
        let font = |large: &[char]| {
            let mut letters: BTreeMap<char, u16> = (' '..='~').map(|letter| (letter, 1)).collect();
            letters.extend(large.iter().map(|letter| (*letter, 2)));
            true_type(&letters.into_iter().collect::<Vec<_>>(), &[outline(&[BOX]), outline(&[[0, 0, 7001, 900]])])
        };
        let many: Vec<char> = ('\u{4e00}'..).take(MOST_LEFT_OUT + 1).collect();
        assert_eq!(clean(&font(&many[1..])).unwrap().1.unwrap(), "left out 16 letters that are far too large (U+4E01, U+4E02, U+4E03, U+4E04 and 12 more)");
        assert_eq!(refused(&font(&many)), "its letter \"\u{4e00}\" (U+4E00) is far too large");
        for letter in "a ~\u{a0}Äÿ…→".chars() {
            assert!(refused(&font(&['\u{3400}', letter])).contains(&code(letter)), "{letter}");
        }
    }

    #[test]
    fn letters_without_an_outline_are_left_out() {
        // Glyph 1 is a box, and nothing can be seen of the others.
        let font = |drawn: &str, letters: &str| {
            let letters: BTreeMap<char, u16> = letters.chars().map(|letter| (letter, 2)).chain(drawn.chars().map(|letter| (letter, 1))).collect();
            let glyphs = |empty: Vec<u8>| true_type(&letters.clone().into_iter().collect::<Vec<_>>(), &[outline(&[BOX]), empty]);
            [glyphs(vec![]), glyphs(made_of(&[2])), glyphs(outline(&[[0, 0, 900, 0]]))]
        };
        let ascii: String = (' '..='~').collect();
        for font in font("|", &ascii) {
            let (clean, left_out) = clean(&font).unwrap();
            assert_eq!(left_out.unwrap(), "left out 93 letters that are empty (U+0021, U+0022, U+0023, U+0024 and 89 more)");
            assert_eq!(has(&clean, " Aa0!|"), [true, false, false, false, false, true]);
            assert_eq!(super::clean(&clean).unwrap(), (clean, None));
        }
        for font in font("a", "7é夜") {
            assert_eq!(clean(&font).unwrap().1.unwrap(), "left out 3 letters that are empty (U+0037, U+00E9, U+591C)");
        }
        for font in font("a", "ʗᴽ夜") {
            let (clean, left_out) = clean(&font).unwrap();
            assert_eq!((has(&clean, "aʗᴽ夜"), left_out), (vec![true, false, false, false], None));
        }
        let of_nature = "\0\t \u{a0}\u{ad}\u{301}\u{115f}\u{1160}\u{2003}\u{200b}\u{200d}\u{2800}\u{3000}\u{3164}\u{fe0f}\u{feff}\u{ffa0}";
        for font in font("a", of_nature) {
            let (clean, left_out) = clean(&font).unwrap();
            assert_eq!(left_out, None);
            assert!(has(&clean, of_nature).into_iter().all(|is_there| is_there));
        }
        for font in font("", &ascii) {
            assert_eq!(refused(&font), "it has no letters");
        }

        let program = [vec![14], [drawn_box(), vec![14]].concat()];
        assert_eq!(clean(&cff(&[('a', 1), ('b', 2)], &program, &[], &[], false)).unwrap().1.unwrap(), "left out 1 letter that is empty (U+0061)");
        let of_both = true_type(&[('a', 1), ('b', 2), ('夜', 3)], &[outline(&[BOX]), vec![], outline(&[[0, 0, 7001, 900]])]);
        assert_eq!(clean(&of_both).unwrap().1.unwrap(), "left out 1 letter that is far too large (U+591C) and 1 letter that is empty (U+0062)");
    }

    #[test]
    fn any_number_of_letters_can_be_empty() {
        let letters: Vec<(char, u16)> = std::iter::once(('a', 1)).chain(('\u{20000}'..='\u{2ffff}').chain('\u{4e00}'..='\u{9fff}').map(|letter| (letter, 2))).collect();
        let mut letters = letters;
        letters.sort_unstable();
        let start = Instant::now();
        let left_out = clean(&true_type(&letters, &[outline(&[BOX]), vec![]])).unwrap().1.unwrap();
        assert!(left_out.starts_with("left out ") && left_out.contains(" letters that are empty (U+4E00, "), "{left_out}");
        assert!(start.elapsed() < Duration::from_secs(20), "{:?}", start.elapsed());
    }

    #[test]
    fn egui_gets_what_was_checked() {
        let large = true_type(&[('a', 1), ('夜', 2)], &[outline(&[BOX]), outline(&[[0, 0, 7001, 900]])]);
        assert_eq!(check(&large).unwrap_err(), "its letter \"夜\" (U+591C) is far too large");
        check(&clean(&large).unwrap().0).unwrap();
        let heavy = true_type(&letters(300), &vec![outline(&[[0, 0, 1800, 1800]]); 300]);
        assert_eq!(check(&heavy), clean(&heavy).map(|_| ()));
        assert!(check(&heavy).is_err());
    }

    #[test]
    fn every_character_in_the_texts_of_the_app_counts_as_its_own() {
        fn files(dir: &std::path::Path, found: &mut Vec<std::path::PathBuf>) {
            for entry in std::fs::read_dir(dir).unwrap().map(|entry| entry.unwrap().path()) {
                if entry.is_dir() {
                    files(&entry, found);
                } else if entry.extension().is_some_and(|end| end == "rs") {
                    found.push(entry);
                }
            }
        }
        let mut found = Vec::new();
        files(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut found);
        let sources: BTreeMap<_, String> = found.into_iter().map(|path| (path.clone(), std::fs::read_to_string(path).unwrap())).collect();
        // Modules for tests, in files of their own and at the end of others.
        let for_tests: BTreeSet<String> = sources
            .values()
            .flat_map(|source| source.split("#[cfg(test)]\n").skip(1))
            .filter_map(|after| Some(after.lines().next()?.strip_suffix(';')?.rsplit_once("mod ")?.1.to_owned()))
            .collect();
        let mut seen = BTreeSet::new();
        for (path, source) in sources.iter().filter(|(path, _)| !for_tests.contains(path.file_stem().unwrap().to_str().unwrap())) {
            let mut parts = source.split("\n#[cfg(test)]\n");
            let first = parts.next().unwrap();
            // Behind the item that is only for tests.
            let others = parts.filter_map(|part| part.split_once(if part.lines().next()?.ends_with(';') { ";\n" } else { "\n}\n" })).map(|(_, rest)| rest);
            for line in std::iter::once(first).chain(others).flat_map(str::lines).filter(|line| !line.trim_start().starts_with("//")) {
                let escaped = line.split("\\u{").skip(1).filter_map(|code| char::from_u32(u32::from_str_radix(code.split('}').next()?, 16).ok()?));
                for letter in line.chars().chain(escaped).filter(|letter| !letter.is_ascii()) {
                    // egui never draws the space without a width.
                    let is_own = is_written_by_the_app(letter) || ICONS.contains(&letter) || letter == '\u{200b}';
                    assert!(is_own, "{letter:?} in {} is missing in WRITTEN: {line}", path.display());
                    seen.insert(letter);
                }
            }
        }
        assert!(WRITTEN.chars().all(|letter| seen.contains(&letter)), "{seen:?}");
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
        let clean = clean(&font).unwrap().0;
        let left: Vec<&[u8; 4]> = tables(&clean).unwrap().into_keys().map(|tag| &*Box::leak(Box::new(tag))).collect();
        assert_eq!(left, [b"OS/2", b"cmap", b"glyf", b"head", b"hhea", b"hmtx", b"loca", b"maxp"]);
        assert_eq!(super::clean(&clean).unwrap().0, clean);
        let [before, after] = [&real(), &clean].map(|font| FontRef::try_from_slice(font).unwrap().glyph_id('Ж'));
        assert!(before.0 != 0 && before == after);
    }

    #[test]
    fn icons_stay_those_of_the_app() {
        let clean = clean(&boxes("a\u{e000}\u{e3d0}\u{f8ff}")).unwrap().0;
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
            let clean = clean(&with(&font, &[(b"kern", kern)])).unwrap().0;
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
