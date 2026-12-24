//! What is in a font file. egui panics over fonts that are broken or have huge letters, and a small file can
//! hold a letter that takes hours to draw. So everything is looked at first, and egui gets a file with only
//! what was looked at in it.

use std::collections::BTreeMap;
use std::ops::RangeInclusive;

use ab_glyph::{Font as _, FontRef, GlyphId};
use eframe::egui::epaint::text::Fonts;
use eframe::egui::{Color32, FontData, FontDefinitions, FontFamily, FontId};

/// In font sizes, across and up or down. In no texture that a graphics card can have, the largest text of
/// the app is wider then or fills more than half of it, which is where egui panics.
pub const WIDEST: f32 = 7.0;
pub const HIGHEST: f32 = 3.5;
/// The height of a line in font sizes.
const LINE: RangeInclusive<f32> = 0.5..=3.0;
/// Points and calls in one letter. No letter in 370 common fonts has more than 4,005.
const LETTER_STEPS: usize = 10_000;
/// The same for all letters. A file of 5 MB has about two million.
const FONT_STEPS: usize = 10_000_000;
const MAX_LETTERS: usize = 200_000;
/// Icons of the app are here. Many fonts have others in the same places.
const ICONS: RangeInclusive<char> = '\u{e000}'..='\u{f8ff}';

const UNREADABLE: &str = "it is damaged, or no font at all";
const TOO_COMPLICATED: &str = "its letters are too complicated";

type Checked<T> = Result<T, String>;
type Tables<'a> = BTreeMap<[u8; 4], &'a [u8]>;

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
    check_steps(&tables, glyphs.keys().copied())?;
    check_lines(&font)?;
    check_sizes(&font, &glyphs)?;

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

struct Bytes<'a>(&'a [u8]);

impl<'a> Bytes<'a> {
    fn at(data: &'a [u8], at: usize) -> Option<Self> {
        data.get(at..).map(Self)
    }

    fn take(&mut self, count: usize) -> Option<&'a [u8]> {
        let (taken, rest) = self.0.split_at_checked(count)?;
        self.0 = rest;
        Some(taken)
    }

    fn array<const N: usize>(&mut self) -> Option<[u8; N]> {
        self.take(N)?.try_into().ok()
    }

    fn u8(&mut self) -> Option<u8> {
        self.array().map(u8::from_be_bytes)
    }

    fn u16(&mut self) -> Option<u16> {
        self.array().map(u16::from_be_bytes)
    }

    fn i16(&mut self) -> Option<i16> {
        self.array().map(i16::from_be_bytes)
    }

    fn u32(&mut self) -> Option<u32> {
        self.array().map(u32::from_be_bytes)
    }

    fn i32(&mut self) -> Option<i32> {
        self.array().map(i32::from_be_bytes)
    }
}

fn u16_at(data: &[u8], at: usize) -> Option<u16> {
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

/// Letters can be made of others, and those of others again. A few bytes are enough for more points than
/// fit into memory.
fn check_steps(tables: &Tables, glyphs: impl Iterator<Item = u16>) -> Checked<()> {
    let mut left = FONT_STEPS;
    let check = |count: &dyn Fn(u16, &mut Steps) -> Result<(), Stop>| {
        for glyph in glyphs {
            let mut steps = Steps(LETTER_STEPS.min(left));
            let before = steps.0;
            match count(glyph, &mut steps) {
                Ok(()) | Err(Stop::Broken) => left -= before - steps.0,
                Err(Stop::TooMany) => return Err(TOO_COMPLICATED.to_owned()),
                Err(Stop::Outdated) => return Err("it is built in an outdated way".to_owned()),
            }
        }
        Ok(())
    };
    if let Some(glyf) = tables.get(b"glyf") {
        let loca = tables.get(b"loca").ok_or(UNREADABLE)?;
        let is_long = tables.get(b"head").and_then(|head| u16_at(head, 50)) == Some(1);
        let outlines = TrueType { glyf, loca, is_long };
        check(&|glyph, steps| outlines.count(glyph, 0, steps))
    } else {
        let outlines = tables.get(b"CFF ").and_then(|cff| Cff::read(cff)).ok_or(UNREADABLE)?;
        check(&|glyph, steps| outlines.count(glyph, steps))
    }
}

/// How many are left.
struct Steps(usize);

enum Stop {
    /// The parser stops here as well.
    Broken,
    TooMany,
    Outdated,
}

impl Steps {
    fn spend(&mut self, count: usize) -> Result<(), Stop> {
        self.0 = self.0.checked_sub(count).ok_or(Stop::TooMany)?;
        Ok(())
    }
}

struct TrueType<'a> {
    glyf: &'a [u8],
    loca: &'a [u8],
    is_long: bool,
}

impl<'a> TrueType<'a> {
    fn glyph(&self, glyph: u16) -> Option<&'a [u8]> {
        let place = |index: usize| {
            if self.is_long {
                Bytes::at(self.loca, 4 * index)?.u32().map(|at| at as usize)
            } else {
                u16_at(self.loca, 2 * index).map(|at| 2 * usize::from(at))
            }
        };
        self.glyf.get(place(usize::from(glyph))?..place(usize::from(glyph) + 1)?)
    }

    fn count(&self, glyph: u16, depth: u8, steps: &mut Steps) -> Result<(), Stop> {
        const DEEPEST: u8 = 32;
        steps.spend(1)?;
        if depth == DEEPEST {
            return Err(Stop::Broken);
        }
        // The parser goes on with the next part after some that are cut off, so none of them ends the count.
        let Some(mut data) = self.glyph(glyph).map(Bytes) else { return Ok(()) };
        let Some(outlines) = data.i16() else { return Ok(()) };
        if data.take(8).is_none() {
            return Ok(());
        }
        if outlines >= 0 {
            // Each outline names its last point.
            let Some(ends) = data.take(2 * outlines as usize) else { return Ok(()) };
            let last = ends.len().checked_sub(2).and_then(|at| u16_at(ends, at)).unwrap_or(0);
            return steps.spend(ends.len() / 2 + usize::from(last));
        }
        loop {
            let Some((flags, part)) = data.u16().zip(data.u16()) else { return Ok(()) };
            self.count(part, depth + 1, steps)?;
            let is = |flag: u16| flags & flag != 0;
            let place = match (is(0x2), is(0x1)) {
                (false, _) => 0,
                (true, false) => 2,
                (true, true) => 4,
            };
            let scale = if is(0x80) { 8 } else if is(0x40) { 4 } else if is(0x8) { 2 } else { 0 };
            if !is(0x20) || data.take(place + scale).is_none() {
                return Ok(());
            }
        }
    }
}

/// Outlines as programs that can call shared parts.
struct Cff<'a> {
    glyphs: Index<'a>,
    shared: Index<'a>,
    /// The parts that only some glyphs share, and which glyph has which of these lists.
    own: Vec<Option<Index<'a>>>,
    choice: Choice<'a>,
}

enum Choice<'a> {
    First,
    /// A byte for each glyph.
    Each(&'a [u8]),
    /// From each first glyph to the next.
    Ranges(Vec<(u16, u8)>),
}

#[derive(Clone, Copy, Default)]
struct Index<'a> {
    offsets: &'a [u8],
    offset_size: usize,
    data: &'a [u8],
}

impl<'a> Index<'a> {
    fn read(from: &mut Bytes<'a>) -> Option<Self> {
        let count = usize::from(from.u16()?);
        if count == 0 {
            return Some(Self::default());
        }
        let offset_size = usize::from(from.u8()?);
        if !(1..=4).contains(&offset_size) {
            return None;
        }
        let mut index = Self { offsets: from.take((count + 1) * offset_size)?, offset_size, data: &[] };
        match index.offset(count) {
            Some(end) => index.data = from.take(end)?,
            None => return Some(Self::default()),
        }
        Some(index)
    }

    fn offset(&self, index: usize) -> Option<usize> {
        let bytes = self.offsets.get(index * self.offset_size..(index + 1) * self.offset_size)?;
        bytes.iter().fold(0, |all, byte| all << 8 | usize::from(*byte)).checked_sub(1)
    }

    fn len(&self) -> usize {
        (self.offsets.len() / self.offset_size.max(1)).saturating_sub(1)
    }

    fn get(&self, index: usize) -> Option<&'a [u8]> {
        self.data.get(self.offset(index)?..self.offset(index + 1)?)
    }
}

/// The offsets in a list of settings that `wanted` names, in this order. `None` if one is written in a way
/// that no font uses. The parser reads some of these lists for every letter again.
fn settings<const N: usize>(list: &[u8], wanted: [u16; N]) -> Option<[Option<Vec<usize>>; N]> {
    const LONGEST: usize = 4096;
    if list.len() > LONGEST {
        return None;
    }
    let mut found = [const { None }; N];
    let mut from = Bytes(list);
    let mut numbers = Vec::new();
    while let Some(byte) = from.u8() {
        let number = match byte {
            28 => from.i16().map(i32::from),
            29 => from.i32(),
            30 => {
                while from.u8()? & 0xf != 0xf {}
                // Not a whole number, and so no offset.
                Some(-1)
            }
            32..=246 => Some(i32::from(byte) - 139),
            247..=250 => from.u8().map(|low| (i32::from(byte) - 247) * 256 + i32::from(low) + 108),
            251..=254 => from.u8().map(|low| (251 - i32::from(byte)) * 256 - i32::from(low) - 108),
            _ => {
                let name = if byte == 12 { 1200 + u16::from(from.u8()?) } else { u16::from(byte) };
                let numbers = std::mem::take(&mut numbers);
                if let Some(at) = wanted.iter().position(|wanted| *wanted == name) {
                    if found[at].is_some() {
                        return None;
                    }
                    found[at] = Some(numbers.into_iter().map(usize::try_from).collect::<Result<_, _>>().ok()?);
                }
                continue;
            }
        };
        numbers.push(number?);
    }
    Some(found)
}

/// The list of shared parts that belongs to the settings at `place`, which is their size and offset.
fn own_parts<'a>(data: &'a [u8], place: Option<&[usize]>) -> Option<Option<Index<'a>>> {
    let Some(place) = place else { return Some(None) };
    let &[size, start] = place else { return None };
    let [parts] = settings(data.get(start..start.checked_add(size)?)?, [19])?;
    let Some(parts) = parts else { return Some(None) };
    let &[offset] = parts.as_slice() else { return None };
    Some(Some(Index::read(&mut Bytes::at(data, start.checked_add(offset)?)?)?))
}

impl<'a> Cff<'a> {
    fn read(data: &'a [u8]) -> Option<Self> {
        const MOST_RANGES: u16 = 4096;
        let mut from = Bytes(data);
        let [1, _, header, _] = from.array()? else { return None };
        from.take(usize::from(header).saturating_sub(4))?;
        let _names = Index::read(&mut from)?;
        let top = Index::read(&mut from)?.get(0)?;
        let _texts = Index::read(&mut from)?;
        let shared = Index::read(&mut from)?;
        let [glyphs, own, is_split, fonts, choice] = settings(top, [17, 18, 1230, 1236, 1237])?;
        let index_at = |place: Option<Vec<usize>>| match place?.as_slice() {
            [at] => Index::read(&mut Bytes::at(data, *at)?),
            _ => None,
        };
        let glyphs = index_at(glyphs)?;
        if is_split.is_none() {
            return Some(Self { glyphs, shared, own: vec![own_parts(data, own.as_deref())?], choice: Choice::First });
        }
        let fonts = index_at(fonts)?;
        let parts_of = |font: usize| {
            let [own] = settings(fonts.get(font)?, [18])?;
            own_parts(data, own.as_deref())
        };
        let own = (0..fonts.len().min(256)).map(parts_of).collect::<Option<_>>()?;
        let &[at] = choice?.as_slice() else { return None };
        let mut from = Bytes::at(data, at)?;
        let choice = match from.u8()? {
            0 => Choice::Each(from.take(glyphs.len())?),
            3 => {
                let count = from.u16().filter(|count| *count <= MOST_RANGES)?;
                Choice::Ranges((0..count).map(|_| from.u16().zip(from.u8())).collect::<Option<_>>()?)
            }
            _ => return None,
        };
        Some(Self { glyphs, shared, own, choice })
    }

    fn own(&self, glyph: u16) -> Option<Index<'a>> {
        let list = match &self.choice {
            Choice::First => 0,
            Choice::Each(lists) => *lists.get(usize::from(glyph))?,
            Choice::Ranges(ranges) => {
                // The first that fits, like the parser, in case they are not in order.
                let is_in = |at: &usize| ranges[*at].0 <= glyph && ranges.get(at + 1).is_none_or(|(next, _)| glyph < *next);
                ranges[(0..ranges.len()).find(is_in)?].1
            }
        };
        *self.own.get(usize::from(list))?
    }

    fn count(&self, glyph: u16, steps: &mut Steps) -> Result<(), Stop> {
        steps.spend(1)?;
        let code = self.glyphs.get(usize::from(glyph)).ok_or(Stop::Broken)?;
        let mut program = Program { shared: self.shared, own: self.own(glyph), numbers: Vec::new(), hints: 0, has_ended: false };
        program.run(code, 0, steps)
    }
}

struct Program<'a> {
    shared: Index<'a>,
    own: Option<Index<'a>>,
    numbers: Vec<f32>,
    /// They decide how long some commands are.
    hints: usize,
    has_ended: bool,
}

impl<'a> Program<'a> {
    fn push(&mut self, number: f32) -> Result<(), Stop> {
        const MOST: usize = 48;
        if self.numbers.len() == MOST {
            return Err(Stop::Broken);
        }
        self.numbers.push(number);
        Ok(())
    }

    fn part(&mut self, parts: Index<'a>) -> Option<&'a [u8]> {
        let bias = match parts.len() {
            0..1240 => 107,
            1240..33900 => 1131,
            _ => 32768,
        };
        parts.get(usize::try_from(self.numbers.pop()? as i32 + bias).ok()?)
    }

    fn run(&mut self, code: &'a [u8], depth: u8, steps: &mut Steps) -> Result<(), Stop> {
        const DEEPEST: u8 = 10;
        let mut code = Bytes(code);
        while let Some(command) = code.u8() {
            let count = self.numbers.len();
            match command {
                28 => self.push(f32::from(code.i16().ok_or(Stop::Broken)?))?,
                32..=246 => self.push(f32::from(command) - 139.0)?,
                247..=250 => {
                    let low = f32::from(code.u8().ok_or(Stop::Broken)?);
                    self.push((f32::from(command) - 247.0) * 256.0 + low + 108.0)?;
                }
                251..=254 => {
                    let low = f32::from(code.u8().ok_or(Stop::Broken)?);
                    self.push((251.0 - f32::from(command)) * 256.0 - low - 108.0)?;
                }
                255 => self.push(code.i32().ok_or(Stop::Broken)? as f32 / 65536.0)?,
                10 | 29 => {
                    steps.spend(1)?;
                    let parts = if command == 29 { Some(self.shared) } else { self.own };
                    let part = parts.and_then(|parts| self.part(parts)).ok_or(Stop::Broken)?;
                    if depth == DEEPEST {
                        return Err(Stop::Broken);
                    }
                    self.run(part, depth + 1, steps)?;
                    if self.has_ended {
                        return Ok(());
                    }
                }
                11 => return Ok(()),
                14 => {
                    // With four numbers more, it puts two letters on top of each other.
                    if count >= 4 {
                        return Err(Stop::Outdated);
                    }
                    self.has_ended = true;
                    return Ok(());
                }
                1 | 3 | 18 | 23 | 19 | 20 => {
                    steps.spend(1)?;
                    self.hints += count / 2;
                    self.numbers.clear();
                    if matches!(command, 19 | 20) {
                        code.take(self.hints.div_ceil(8)).ok_or(Stop::Broken)?;
                    }
                }
                4..=8 | 21 | 22 | 24..=27 | 30 | 31 => {
                    steps.spend(1 + count)?;
                    self.numbers.clear();
                }
                12 => {
                    steps.spend(2)?;
                    code.u8().filter(|flex| (34..=37).contains(flex)).ok_or(Stop::Broken)?;
                    self.numbers.clear();
                }
                0 | 2 | 9 | 13 | 15..=17 => return Err(Stop::Broken),
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::super::test_fonts::{boxes, cff, drawn_box, edited, made_of, outline, outlined, real, short, true_type, with};
    use super::*;

    const BOX: [i16; 4] = [20, -180, 980, 780];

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
        assert!(clean(&true_type(&letters(3), &glyphs)).is_ok());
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
        assert!(clean(&true_type(&letters(1), &[outline(&[BOX; 1900])])).is_ok());
        assert_eq!(refused(&true_type(&letters(1), &[outline(&[BOX; 2100])])), TOO_COMPLICATED);
        // Moves start where the box before has ended.
        let same = [short(0), short(-960), vec![21], short(960), short(960), short(-960), vec![6]].concat();
        let font = |boxes: usize| cff(&letters(1), &[[drawn_box(), same.repeat(boxes), vec![14]].concat()], &[], &[], false);
        assert!(clean(&font(1400)).is_ok());
        assert_eq!(refused(&font(1500)), TOO_COMPLICATED);
    }

    #[test]
    fn many_letters_cannot_take_forever() {
        let large = outline(&[BOX; 1900]);
        let glyphs = vec![made_of(&[1200]); 1199].into_iter().chain([large]).collect::<Vec<_>>();
        assert_eq!(refused(&true_type(&letters(1200), &glyphs)), TOO_COMPLICATED);
        assert!(clean(&true_type(&letters(500), &[vec![outline(&[BOX; 1900])], vec![made_of(&[1]); 499]].concat())).is_ok());

        let every: Vec<(char, u16)> = ('\0'..='\u{3ffff}').map(|letter| (letter, 1)).collect();
        assert_eq!(refused(&true_type(&every, &[outline(&[BOX])])), TOO_COMPLICATED);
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

    #[test]
    fn what_is_counted_is_never_less_than_what_is_drawn() {
        let mut seed = 0x9e37_79b9_u64;
        let mut below = |end: usize| {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            (seed >> 33) as usize % end
        };
        let whole = [outlined(), true_type(&letters(4), &[outline(&[BOX, BOX]), made_of(&[1, 1]), made_of(&[2, 1, 2]), outline(&[BOX])])];
        let mut drawn = [0, 0];
        for round in 0..40_000 {
            let kind = round % 2;
            let mut font = whole[kind].clone();
            let tag = if kind == 0 { b"CFF " } else { b"glyf" };
            let start = tables(&font).unwrap()[tag].as_ptr() as usize - font.as_ptr() as usize;
            for _ in 0..below(6) {
                let place = start + below(font.len() - start);
                font[place] = below(256) as u8;
            }
            let tables = tables(&font).unwrap();
            let outlines = tables.get(b"CFF ").map(|cff| Cff::read(cff));
            let is_long = u16_at(tables[b"head"], 50) == Some(1);
            let glyf = TrueType { glyf: tables.get(b"glyf").unwrap_or(&&[][..]), loca: tables.get(b"loca").unwrap_or(&&[][..]), is_long };
            let Ok(Ok(font)) = std::panic::catch_unwind(|| FontRef::try_from_slice(&font)) else { continue };
            for glyph in 1..=4 {
                let mut steps = Steps(LETTER_STEPS);
                let counted = match &outlines {
                    Some(None) => continue,
                    Some(Some(cff)) => cff.count(glyph, &mut steps),
                    None => glyf.count(glyph, 0, &mut steps),
                };
                if matches!(counted, Err(Stop::TooMany | Stop::Outdated)) {
                    continue;
                }
                let Some(outline) = std::panic::catch_unwind(|| font.outline(GlyphId(glyph))).ok().flatten() else { continue };
                let counted = LETTER_STEPS - steps.0;
                assert!(outline.curves.len() <= 2 * counted, "{} curves, but only {counted} steps in round {round}", outline.curves.len());
                drawn[kind] += 1;
            }
        }
        assert!(drawn.iter().all(|drawn| *drawn > 10_000), "{drawn:?}");
    }
}
