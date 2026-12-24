//! Fonts for tests, and all that can be wrong with them.

use eframe::egui::FontDefinitions;

use super::font_file::{assemble, letter_list, tables};

/// 2048 to the font size, with 2,000 glyphs that have curves, and some that are made of others.
pub fn real() -> Vec<u8> {
    FontDefinitions::default().font_data["Hack"].font.to_vec()
}

/// `font` with other tables.
pub fn with(font: &[u8], changed: &[(&[u8; 4], &[u8])]) -> Vec<u8> {
    let mut all = tables(font).unwrap();
    all.extend(changed.iter().map(|(tag, table)| (**tag, *table)));
    assemble(&all)
}

/// With `change` made to one table.
pub fn edited(font: &[u8], tag: &[u8; 4], change: impl Fn(&mut Vec<u8>)) -> Vec<u8> {
    let mut table = tables(font).unwrap()[tag].to_vec();
    change(&mut table);
    with(font, &[(tag, &table)])
}

/// Every letter is a box that is almost as wide and high as the font size.
pub fn boxes(letters: &str) -> Vec<u8> {
    let letters: std::collections::BTreeSet<char> = letters.chars().collect();
    let letters: Vec<(char, u16)> = letters.into_iter().map(|letter| (letter, 1)).collect();
    true_type(&letters, &[outline(&[[20, -180, 980, 780]])])
}

/// Boxes for all of ASCII, `wide` and with lines as high as this, in thousandths of the font size.
pub fn sized_boxes(wide: u16, high: i16) -> Vec<u8> {
    let font = edited(&boxes(&(' '..='~').collect::<String>()), b"hhea", |hhea| {
        hhea[4..6].copy_from_slice(&(high - 200).to_be_bytes());
    });
    edited(&font, b"hmtx", |hmtx| hmtx.chunks_mut(4).for_each(|glyph| glyph[..2].copy_from_slice(&wide.to_be_bytes())))
}

/// The widest letters and the highest lines that a theme font can have.
pub fn largest() -> Vec<u8> {
    sized_boxes((super::fonts::WIDEST * 1000.0) as u16, 3000)
}

pub fn true_type(letters: &[(char, u16)], glyphs: &[Vec<u8>]) -> Vec<u8> {
    let mut glyf = Vec::new();
    // The first glyph stands for missing letters, and is empty here.
    let mut loca = vec![0_u32, 0];
    for glyph in glyphs {
        glyf.extend_from_slice(glyph);
        glyf.resize(glyf.len().next_multiple_of(4), 0);
        loca.push(glyf.len() as u32);
    }
    let loca: Vec<u8> = loca.into_iter().flat_map(u32::to_be_bytes).collect();
    font(letters, glyphs.len() + 1, &[(b"glyf", &glyf), (b"loca", &loca)])
}

/// 1000 to the font size, and as wide.
fn font(letters: &[(char, u16)], glyphs: usize, outlines: &[(&[u8; 4], &[u8])]) -> Vec<u8> {
    let words = |words: &[u16]| words.iter().flat_map(|word| word.to_be_bytes()).collect::<Vec<u8>>();
    let mut head = [0; 54];
    head[18..20].copy_from_slice(&1000_u16.to_be_bytes());
    head[51] = 1;
    let mut hhea = [0; 36];
    hhea[4..8].copy_from_slice(&words(&[900, -200_i16 as u16]));
    hhea[34..36].copy_from_slice(&(glyphs as u16).to_be_bytes());
    let maxp = words(&[1, 0, glyphs as u16]);
    let hmtx = words(&[1000, 0].repeat(glyphs));
    let cmap = letter_list(letters);
    let mut all = std::collections::BTreeMap::from([(*b"head", &head[..]), (*b"hhea", &hhea), (*b"maxp", &maxp), (*b"hmtx", &hmtx), (*b"cmap", &cmap)]);
    all.extend(outlines.iter().map(|(tag, table)| (**tag, *table)));
    assemble(&all)
}

/// Rectangles as left, bottom, right and top.
pub fn outline(rects: &[[i16; 4]]) -> Vec<u8> {
    let corners: Vec<[i16; 2]> = rects.iter().flat_map(|[l, b, r, t]| [[*l, *b], [*l, *t], [*r, *t], [*r, *b]]).collect();
    let steps = |axis: usize| {
        let places = corners.iter().map(move |corner| corner[axis]);
        std::iter::once(0).chain(places.clone()).zip(places).map(|(before, now)| now.wrapping_sub(before))
    };
    let ends = (1..=rects.len() as i16).map(|rect| rect * 4 - 1);
    let mut glyph: Vec<u8> = [rects.len() as i16, 0, 0, 0, 0].into_iter().chain(ends).chain([0]).flat_map(i16::to_be_bytes).collect();
    glyph.extend(corners.iter().map(|_| 1));
    glyph.extend(steps(0).chain(steps(1)).flat_map(i16::to_be_bytes));
    glyph
}

/// A glyph that is made of others.
pub fn made_of(parts: &[u16]) -> Vec<u8> {
    let mut glyph: Vec<u8> = [-1_i16, 0, 0, 0, 0].into_iter().flat_map(i16::to_be_bytes).collect();
    for (at, part) in parts.iter().enumerate() {
        let more = if at + 1 < parts.len() { 0x20 } else { 0 };
        glyph.extend([0x2 | more, *part].into_iter().flat_map(u16::to_be_bytes));
        glyph.extend([0, 0]);
    }
    glyph
}

fn index(items: &[Vec<u8>]) -> Vec<u8> {
    let mut index = (items.len() as u16).to_be_bytes().to_vec();
    if items.is_empty() {
        return index;
    }
    index.push(4);
    let ends = items.iter().scan(1_u32, |end, item| {
        *end += item.len() as u32;
        Some(*end)
    });
    index.extend(std::iter::once(1).chain(ends).flat_map(u32::to_be_bytes));
    index.extend(items.concat());
    index
}

fn number(number: i32) -> Vec<u8> {
    [&[29][..], &number.to_be_bytes()].concat()
}

/// A whole number in a glyph's program.
pub fn short(number: i16) -> Vec<u8> {
    [&[28][..], &number.to_be_bytes()].concat()
}

/// A font whose glyphs are programs, with the parts that they can call as shared ones and as their own.
/// With `split`, the way of large fonts, where the glyphs belong to groups with their own parts.
pub fn cff(letters: &[(char, u16)], glyphs: &[Vec<u8>], shared: &[Vec<u8>], own: &[Vec<u8>], split: bool) -> Vec<u8> {
    let glyphs = [&[vec![14]], glyphs].concat();
    let count = glyphs.len();
    let start = [vec![1, 0, 4, 4], index(&[b"Test".to_vec()])].concat();
    let shared = [index(&[]), index(shared)].concat();
    let table = |top: &[u8]| [&start[..], &index(&[top.to_vec()]), &shared].concat();
    // The private settings have only the place of the own parts, which follow them.
    let private = [number(6), vec![19]].concat();
    let after = |start: usize| {
        let (glyphs_at, glyphs) = (start, index(&glyphs));
        let private_at = glyphs_at + glyphs.len();
        let place = [number(private.len() as i32), number(private_at as i32), vec![18]].concat();
        let own = [&private[..], &index(own)].concat();
        let glyphs_place = [number(glyphs_at as i32), vec![17]].concat();
        if !split {
            return ([glyphs_place, place].concat(), [glyphs, own].concat());
        }
        let fonts_at = private_at + own.len();
        let fonts = index(&[place]);
        let choice_at = fonts_at + fonts.len();
        let choice = [&[3, 0, 1, 0, 0, 0][..], &(count as u16).to_be_bytes()].concat();
        let names_at = choice_at + choice.len();
        // The first one has no name, and the first with a name is not counted.
        let names = [&[2, 0, 1][..], &(count as u16 - 2).to_be_bytes()].concat();
        let top = [
            [number(1), number(2), number(0), vec![12, 30]].concat(),
            glyphs_place,
            [number(fonts_at as i32), vec![12, 36]].concat(),
            [number(choice_at as i32), vec![12, 37]].concat(),
            [number(names_at as i32), vec![15]].concat(),
        ];
        (top.concat(), [glyphs, own, fonts, choice, names].concat())
    };
    // Numbers take as much room whatever they are.
    let (top, _) = after(0);
    let (top, rest) = after(table(&top).len());
    let table = [table(&top), rest].concat();
    font(letters, count, &[(b"CFF ", &table)])
}

/// A box in a glyph's program, without the end.
pub fn drawn_box() -> Vec<u8> {
    [short(20), short(-180), vec![21], short(960), short(960), short(-960), vec![6]].concat()
}

/// A font with all kinds of commands in its programs, and with calls.
pub fn outlined() -> Vec<u8> {
    let calls = |part: i16, command: u8| [short(part - 107), vec![command]].concat();
    let shared = [[drawn_box(), vec![11]].concat(), [calls(0, 29), vec![11]].concat()];
    let curve = |command: u8, numbers: &[i16]| [numbers.iter().flat_map(|number| short(*number)).collect(), vec![command]].concat();
    let own = [[curve(8, &[10, 200, 30, 40, 50, -60]), curve(30, &[10, 20, 30, 40]), curve(31, &[40, 30, 20, 10]), vec![11]].concat()];
    let glyphs = [
        [calls(1, 29), vec![14]].concat(),
        [short(500), short(1), short(2), vec![18], short(3), short(4), vec![19, 0xc0], calls(0, 29), calls(0, 10), vec![14]].concat(),
        [curve(21, &[50, 60]), curve(26, &[9, 8, 200, 6]), curve(27, &[9, 8, 200, 6]), curve(24, &[9, 8, 200, 6, 5, 4, 3, 2]), curve(25, &[9, 8, 7, 6, 5, 4, 300, 2]), vec![14]].concat(),
        [curve(22, &[50]), [curve(12, &[9, 8, 7, 200, 5, 4, 3]), vec![34]].concat(), curve(7, &[5, 6]), curve(4, &[7]), curve(5, &[8, 300]), vec![14]].concat(),
    ];
    let letters: Vec<(char, u16)> = (' '..='~').zip((1..=4).cycle()).collect();
    cff(&letters, &glyphs, &shared, &own, true)
}
