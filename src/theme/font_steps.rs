//! How much work it is to draw the letters of a font: the points and calls that lead to an outline, counted
//! without following them, and how long and large the outline is.
//!
//! The limits are about twice what the 419 fonts need that one computer had, but for single letters.

use std::collections::BTreeMap;

use ab_glyph::{Font as _, FontRef, GlyphId, OutlineCurve, Point};

use super::font_file::{u16_at, Bytes, Checked, Tables, TOO_COMPLICATED, UNREADABLE};

/// Points and calls in one letter. The most in those fonts are 4,005.
const LETTER_STEPS: usize = 4_500;
/// The same for all letters. A file of 5 MB has about two million.
const FONT_STEPS: usize = 10_000_000;
/// The heaviest letters count together as well, about as many as a screen can show. egui draws each of them
/// again in every size, also where letters share an outline.
const SCREEN: usize = 200;
/// Up to 104,700 in those fonts.
const SCREEN_STEPS: f32 = 200_000.0;
/// How long an outline is, in font sizes. That is what counts in large sizes. Up to 48, and 3,690 on a screen.
const LETTER_LENGTH: f32 = 100.0;
const SCREEN_LENGTH: f32 = 7_500.0;
/// The boxes around the outlines, in squares of the font size. Up to 262.
const SCREEN_AREA: f32 = 600.0;

const TOO_MUCH: &str = "it has too many large or complicated letters";

/// Letters can be made of others, and those of others again. A few bytes are enough for more points than
/// fit into memory.
pub fn check_steps(tables: &Tables, letters: &[(char, u16)]) -> Checked<()> {
    let mut left = FONT_STEPS;
    let mut counted = BTreeMap::new();
    let mut check = |count: &dyn Fn(u16, &mut Steps) -> Result<(), Stop>| {
        for (_, glyph) in letters {
            if counted.contains_key(glyph) {
                continue;
            }
            let mut steps = Steps(LETTER_STEPS.min(left));
            let before = steps.0;
            match count(*glyph, &mut steps) {
                Ok(()) | Err(Stop::Broken) => left -= before - steps.0,
                Err(Stop::TooMany) => return Err(TOO_COMPLICATED.to_owned()),
                Err(Stop::Outdated) => return Err("it is built in an outdated way".to_owned()),
            }
            counted.insert(*glyph, (before - steps.0) as f32);
        }
        Ok(())
    };
    if let Some(glyf) = tables.get(b"glyf") {
        let loca = tables.get(b"loca").ok_or(UNREADABLE)?;
        let is_long = tables.get(b"head").and_then(|head| u16_at(head, 50)) == Some(1);
        let outlines = TrueType { glyf, loca, is_long };
        check(&|glyph, steps| outlines.count(glyph, 0, steps))?;
    } else {
        let outlines = tables.get(b"CFF ").and_then(|cff| Cff::read(cff)).ok_or(UNREADABLE)?;
        check(&|glyph, steps| outlines.count(glyph, steps))?;
    }
    check_screen(letters, SCREEN_STEPS, |glyph| counted[&glyph])
}

/// `work` is that of a glyph.
fn check_screen(letters: &[(char, u16)], most: f32, work: impl Fn(u16) -> f32) -> Checked<()> {
    let mut heaviest: Vec<f32> = letters.iter().map(|(_, glyph)| work(*glyph)).collect();
    heaviest.sort_unstable_by(|a, b| b.total_cmp(a));
    if heaviest.iter().take(SCREEN).sum::<f32>() > most { Err(TOO_MUCH.to_owned()) } else { Ok(()) }
}

/// For a font whose steps were counted.
pub fn check_outlines(font: &FontRef, letters: &[(char, u16)]) -> Checked<()> {
    let size = font.units_per_em().ok_or(UNREADABLE)?;
    let line = |points: &[Point]| points.windows(2).map(|pair| (pair[1].x - pair[0].x).abs() + (pair[1].y - pair[0].y).abs()).sum::<f32>();
    let length_and_area = |glyph: u16| {
        let Some(outline) = font.outline(GlyphId(glyph)) else { return (0.0, 0.0) };
        let lengths = outline.curves.iter().map(|curve| match *curve {
            OutlineCurve::Line(a, b) => line(&[a, b]),
            OutlineCurve::Quad(a, b, c) => line(&[a, b, c]),
            OutlineCurve::Cubic(a, b, c, d) => line(&[a, b, c, d]),
        });
        (lengths.sum::<f32>() / size, (outline.bounds.width() * outline.bounds.height()).abs() / size / size)
    };
    let mut work = BTreeMap::new();
    for (_, glyph) in letters {
        if work.entry(*glyph).or_insert_with(|| length_and_area(*glyph)).0 > LETTER_LENGTH {
            return Err(TOO_COMPLICATED.to_owned());
        }
    }
    check_screen(letters, SCREEN_LENGTH, |glyph| work[&glyph].0)?;
    check_screen(letters, SCREEN_AREA, |glyph| work[&glyph].1)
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
    use super::super::font_file::tables;
    use super::super::test_fonts::{made_of, outline, outlined, true_type};
    use super::*;

    const BOX: [i16; 4] = [20, -180, 980, 780];

    #[test]
    fn what_is_counted_is_never_less_than_what_is_drawn() {
        let mut seed = 0x9e37_79b9_u64;
        let mut below = |end: usize| {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            (seed >> 33) as usize % end
        };
        let whole = [outlined(), true_type(&('\u{4e00}'..).zip(1..=4).collect::<Vec<_>>(), &[outline(&[BOX, BOX]), made_of(&[1, 1]), made_of(&[2, 1, 2]), outline(&[BOX])])];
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
