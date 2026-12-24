//! The grid a theme lays a view out on: named areas, as in CSS.

use std::ops::Range;

use eframe::egui::{Rangef, Rect, Vec2, pos2, vec2};

use super::parts::{GroupStyle, Piece};

const MAX_TRACKS: usize = 32;

/// A name with its columns and rows.
pub type Area = (String, Range<usize>, Range<usize>);

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Length {
    Points(f32),
    Vw(f32),
    Vh(f32),
    Percent(f32),
}

#[derive(Clone, PartialEq, Debug)]
pub enum Size {
    Fixed(Length),
    /// Smallest, wanted, largest.
    Clamp(Length, Length, Length),
    Fr(f32),
    Auto,
    AutoOf(String),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Align {
    Start,
    Center,
    End,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Drawing {
    pub columns: Vec<Size>,
    pub rows: Vec<Size>,
    pub column_gap: Length,
    pub row_gap: Length,
    /// Top, right, bottom, left.
    pub padding: [Length; 4],
    /// Where the grid lies if it is smaller than its area.
    pub align: Align,
    pub valign: Align,
    pub cells: Vec<Cell>,
    /// Never from the file.
    pub room: Option<Room>,
}

/// Makes room for what a view cannot do without.
#[derive(Clone, PartialEq, Debug)]
pub struct Room {
    /// The least length of every column, in points.
    pub columns: Vec<f32>,
    pub rows: Vec<f32>,
    /// The share that `auto` gets of what it measures.
    pub measured: f32,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Cell {
    pub name: String,
    pub columns: Range<usize>,
    pub rows: Range<usize>,
    pub what: What,
}

#[derive(Clone, PartialEq, Debug)]
pub enum What {
    Group(Box<Drawing>, GroupStyle),
    Piece(Piece),
}

#[derive(Clone, Copy, Debug)]
pub struct Placed<'a> {
    pub cell: &'a Cell,
    pub rect: Rect,
}

impl Length {
    /// `full` is what `%` refers to.
    fn points(self, full: f32, window: Vec2) -> f32 {
        let points = match self {
            Length::Points(points) => points,
            Length::Vw(share) => share / 100.0 * window.x,
            Length::Vh(share) => share / 100.0 * window.y,
            Length::Percent(share) => share / 100.0 * full,
        };
        points.min(f32::MAX)
    }

    pub fn times(self, factor: f32) -> Self {
        match self {
            Length::Points(points) => Length::Points(points * factor),
            Length::Vw(share) => Length::Vw(share * factor),
            Length::Vh(share) => Length::Vh(share * factor),
            Length::Percent(share) => Length::Percent(share * factor),
        }
    }

    /// See [`Size::most`].
    pub fn most(self, full: f32) -> f32 {
        match self {
            Length::Points(points) => points,
            Length::Vw(share) | Length::Vh(share) | Length::Percent(share) if share == 0.0 => 0.0,
            Length::Vw(_) | Length::Vh(_) => f32::INFINITY,
            Length::Percent(share) => share / 100.0 * full,
        }
    }
}

impl Size {
    /// `fr` and `auto` stay what they are.
    pub fn times(&self, factor: f32) -> Self {
        match self {
            Size::Fixed(length) => Size::Fixed(length.times(factor)),
            Size::Clamp(smallest, wanted, largest) => Size::Clamp(smallest.times(factor), wanted.times(factor), largest.times(factor)),
            Size::Fr(_) | Size::Auto | Size::AutoOf(_) => self.clone(),
        }
    }

    /// The most that it can be in any window, in an area that is never larger than `full`.
    pub fn most(&self, full: f32) -> f32 {
        let most = match self {
            Size::Fixed(length) => length.most(full),
            Size::Clamp(smallest, wanted, largest) => wanted.most(full).min(largest.most(full)).max(smallest.most(full)),
            Size::Fr(_) | Size::Auto | Size::AutoOf(_) => full,
        };
        most.min(full)
    }

    /// `None` for `fr` and `auto`, which depend on the other tracks.
    pub fn fixed(&self, full: f32, window: Vec2) -> Option<f32> {
        match self {
            Size::Fixed(length) => Some(length.points(full, window)),
            Size::Clamp(smallest, wanted, largest) => {
                let [smallest, wanted, largest] = [smallest, wanted, largest].map(|l| l.points(full, window));
                // Not `f32::clamp`: with mixed units the ends can cross, and it panics then.
                Some(wanted.min(largest).max(smallest))
            }
            Size::Fr(_) | Size::Auto | Size::AutoOf(_) => None,
        }
    }

    pub fn is_measured_by(&self, track: usize, name: &str, tracks: &Range<usize>) -> bool {
        match self {
            Size::Auto => *tracks == (track..track + 1),
            Size::AutoOf(of) => of == name,
            Size::Fixed(_) | Size::Clamp(..) | Size::Fr(_) => false,
        }
    }
}

pub fn parse_size(text: &str) -> Result<Size, String> {
    let bad = || format!("\"{text}\" is not a size");
    let size = text.trim();
    if size == "auto" {
        return Ok(Size::Auto);
    }
    if let Some(name) = arguments(size, "auto") {
        let name = name.trim();
        let one_word = !name.is_empty() && !name.contains(|c: char| c.is_whitespace() || "(),".contains(c));
        return if one_word { Ok(Size::AutoOf(name.to_owned())) } else { Err(bad()) };
    }
    if let Some(lengths) = arguments(size, "clamp") {
        let lengths: Option<Vec<Length>> = lengths.split(',').map(|l| parse_length(l.trim())).collect();
        let Some([smallest, wanted, largest]) = lengths.as_deref() else {
            return Err(format!("\"{text}\" needs three lengths: smallest, wanted, largest"));
        };
        if is_longer(*smallest, *largest) {
            return Err(format!("\"{text}\" has a smallest size above its largest"));
        }
        return Ok(Size::Clamp(*smallest, *wanted, *largest));
    }
    if let Some(weight) = size.strip_suffix("fr") {
        return parse_number(weight).filter(|weight| *weight > 0.0).map(Size::Fr).ok_or_else(bad);
    }
    parse_length(size).map(Size::Fixed).ok_or_else(bad)
}

fn arguments<'a>(text: &'a str, function: &str) -> Option<&'a str> {
    text.strip_prefix(function)?.strip_prefix('(')?.strip_suffix(')')
}

fn parse_length(text: &str) -> Option<Length> {
    if let Some(share) = text.strip_suffix("vw") {
        parse_number(share).map(Length::Vw)
    } else if let Some(share) = text.strip_suffix("vh") {
        parse_number(share).map(Length::Vh)
    } else if let Some(share) = text.strip_suffix('%') {
        parse_number(share).map(Length::Percent)
    } else {
        parse_number(text).map(Length::Points)
    }
}

fn parse_number(text: &str) -> Option<f32> {
    text.parse().ok().filter(|number: &f32| number.is_finite() && *number >= 0.0)
}

/// Lengths of different units only compare once the window is known.
fn is_longer(a: Length, b: Length) -> bool {
    use Length::*;
    match (a, b) {
        (Points(a), Points(b)) | (Vw(a), Vw(b)) | (Vh(a), Vh(b)) | (Percent(a), Percent(b)) => a > b,
        _ => false,
    }
}

/// The numbers of columns and rows, and the areas.
pub fn parse_layout(text: &str) -> Result<(usize, usize, Vec<Area>), String> {
    let rows: Vec<Vec<&str>> = text.trim().lines().map(|row| row.split_whitespace().collect()).collect();
    let Some(width) = rows.first().map(Vec::len) else {
        return Err("the layout is empty".to_owned());
    };
    for (count, what) in [(rows.len(), "rows"), (width, "columns")] {
        if count > MAX_TRACKS {
            return Err(format!("the layout has {count} {what}, {MAX_TRACKS} are allowed"));
        }
    }
    let mut areas: Vec<Area> = Vec::new();
    for (y, row) in rows.iter().enumerate() {
        if row.len() != width {
            return Err(format!("row {} has {} cells, row 1 has {width}", y + 1, row.len()));
        }
        for (x, name) in row.iter().enumerate().filter(|(_, name)| **name != ".") {
            match areas.iter_mut().find(|(area, ..)| area == name) {
                Some((_, columns, rows)) => {
                    *columns = columns.start.min(x)..columns.end.max(x + 1);
                    rows.end = y + 1;
                }
                None => areas.push(((*name).to_owned(), x..x + 1, y..y + 1)),
            }
        }
    }
    for (name, columns, area_rows) in &areas {
        if rows[area_rows.clone()].iter().any(|row| row[columns.clone()].iter().any(|cell| cell != name)) {
            return Err(format!("\"{name}\" is not a rectangle"));
        }
    }
    Ok((width, rows.len(), areas))
}

/// Parents come before their children. `measure` gets an element and the room left for it,
/// and answers with the size it needs; zero means that it is not there now.
pub fn arrange<'a>(
    drawing: &'a Drawing,
    area: Rect,
    window: Vec2,
    measure: &mut dyn FnMut(&Cell, Vec2) -> Vec2,
) -> Vec<Placed<'a>> {
    let mut placed = Vec::new();
    place(drawing, area, window, measure, &mut placed);
    placed
}

fn place<'a>(
    drawing: &'a Drawing,
    area: Rect,
    window: Vec2,
    measure: &mut dyn FnMut(&Cell, Vec2) -> Vec2,
    placed: &mut Vec<Placed<'a>>,
) {
    let grid = solve(drawing, area, window, measure);
    for cell in &drawing.cells {
        let (Some(x), Some(y)) = (grid.columns.extent(&cell.columns), grid.rows.extent(&cell.rows)) else {
            continue;
        };
        let rect = Rect::from_min_size(pos2(x.start, y.start), vec2(x.length, y.length));
        placed.push(Placed { cell, rect });
        if let What::Group(inner, _) = &cell.what {
            place(inner, rect, window, measure, placed);
        }
    }
}

struct Grid {
    columns: Tracks,
    rows: Tracks,
    /// What the whole drawing needs with its padding, before anything shrinks.
    needed: Vec2,
}

/// Not a `Rangef`: `max - min` is not exactly the length that went in, and text could be cut off.
#[derive(Clone, Copy)]
struct Span {
    start: f32,
    length: f32,
}

struct Tracks {
    /// `None` for an `auto` track that is not there now.
    spans: Vec<Option<Span>>,
    needed: f32,
}

impl Tracks {
    fn extent(&self, tracks: &Range<usize>) -> Option<Span> {
        let mut there = self.spans[tracks.clone()].iter().flatten();
        let first = there.next()?;
        let last = there.last().unwrap_or(first);
        Some(Span { start: first.start, length: last.start - first.start + last.length })
    }
}

fn solve(drawing: &Drawing, area: Rect, window: Vec2, measure: &mut dyn FnMut(&Cell, Vec2) -> Vec2) -> Grid {
    let [top, right, bottom, left] = drawing.padding;
    let (x, padding_x) = without_padding(area.x_range(), left, right, window);
    let (y, padding_y) = without_padding(area.y_range(), top, bottom, window);
    let column_gap = drawing.column_gap.points(x.span(), window);
    let row_gap = drawing.row_gap.points(y.span(), window);

    // Any number of tracks can name the same cell, and measuring a group measures all that is in it.
    let mut widths: Vec<Option<f32>> = vec![None; drawing.cells.len()];
    let room = drawing.room.as_ref();
    let measured = room.map_or(1.0, |room| room.measured);
    let column_sizes = Sizes { all: &drawing.columns, least: room.map_or(&[], |room| &room.columns), measured };
    let row_sizes = Sizes { all: &drawing.rows, least: room.map_or(&[], |room| &room.rows), measured };
    let columns = solve_tracks(&column_sizes, column_gap, x, drawing.align, window, |track, width| {
        let size = &drawing.columns[track];
        let cells = drawing.cells.iter().zip(&mut widths);
        cells
            .filter(|(cell, _)| size.is_measured_by(track, &cell.name, &cell.columns))
            .map(|(cell, known)| {
                *known.get_or_insert_with(|| {
                    let height = room_before_solving(&row_sizes, &cell.rows, row_gap, y.span(), window);
                    size_of(cell, vec2(width, height), window, measure).x
                })
            })
            .fold(0.0, f32::max)
    });
    let mut heights: Vec<Option<f32>> = vec![None; drawing.cells.len()];
    let rows = solve_tracks(&row_sizes, row_gap, y, drawing.valign, window, |track, height| {
        let size = &drawing.rows[track];
        let cells = drawing.cells.iter().zip(&mut heights);
        cells
            .filter(|(cell, _)| size.is_measured_by(track, &cell.name, &cell.rows))
            .filter_map(|(cell, known)| {
                let width = columns.extent(&cell.columns)?.length;
                Some(*known.get_or_insert_with(|| size_of(cell, vec2(width, height), window, measure).y))
            })
            .fold(0.0, f32::max)
    });

    let nothing_there = [&columns, &rows].iter().any(|tracks| tracks.spans.iter().all(Option::is_none));
    let needed = if nothing_there {
        Vec2::ZERO
    } else {
        vec2(columns.needed + padding_x, rows.needed + padding_y).min(Vec2::splat(f32::MAX))
    };
    Grid { columns, rows, needed }
}

pub fn inside(rect: Rect, padding: &[Length; 4], window: Vec2) -> Rect {
    let [top, right, bottom, left] = *padding;
    let (x, _) = without_padding(rect.x_range(), left, right, window);
    let (y, _) = without_padding(rect.y_range(), top, bottom, window);
    Rect::from_x_y_ranges(x, y)
}

/// The range inside the padding, and how much padding there should be.
fn without_padding(range: Rangef, before: Length, after: Length, window: Vec2) -> (Rangef, f32) {
    let full = range.span().max(0.0);
    let [before, after] = [before, after].map(|length| length.points(full, window));
    let padding = before + after;
    let scale = if padding > full { full / padding } else { 1.0 };
    let start = range.min + before * scale;
    (Rangef::new(start, start + (full - padding).max(0.0)), padding)
}

fn size_of(cell: &Cell, room: Vec2, window: Vec2, measure: &mut dyn FnMut(&Cell, Vec2) -> Vec2) -> Vec2 {
    match &cell.what {
        What::Group(inner, _) => solve(inner, Rect::from_min_size(Default::default(), room), window, measure).needed,
        What::Piece(_) => {
            let size = measure(cell, room);
            let or_zero = |length: f32| if length.is_finite() { length.max(0.0) } else { 0.0 };
            vec2(or_zero(size.x), or_zero(size.y))
        }
    }
}

/// The columns or rows of a drawing.
struct Sizes<'a> {
    all: &'a [Size],
    /// Empty if no track has one.
    least: &'a [f32],
    /// See [`Room::measured`].
    measured: f32,
}

impl Sizes<'_> {
    fn least(&self, track: usize) -> f32 {
        self.least.get(track).copied().unwrap_or(0.0)
    }

    fn fixed(&self, track: usize, total: f32, window: Vec2) -> Option<f32> {
        self.all[track].fixed(total, window).map(|length| length.max(self.least(track)))
    }
}

/// The room in `tracks` as far as it is known before anything in this direction is measured.
fn room_before_solving(sizes: &Sizes, tracks: &Range<usize>, gap: f32, total: f32, window: Vec2) -> f32 {
    let fixed = |tracks: Range<usize>| tracks.filter_map(|track| sizes.fixed(track, total, window)).sum::<f32>();
    let count = sizes.all.len();
    if tracks.clone().all(|track| sizes.fixed(track, total, window).is_some()) {
        return (fixed(tracks.clone()) + gap * (tracks.len() - 1) as f32).min(total);
    }
    let others = fixed(0..tracks.start) + fixed(tracks.end..count);
    (total - others - gap * (count - tracks.len()) as f32).max(0.0)
}

/// What each `fr` track gets of `room`: its share, but not less than its least.
fn share(sizes: &Sizes, room: f32) -> Vec<f32> {
    let mut at_least = vec![false; sizes.all.len()];
    loop {
        let weight = |track: usize| match &sizes.all[track] {
            Size::Fr(weight) if !at_least[track] => *weight,
            _ => 0.0,
        };
        let tracks = 0..sizes.all.len();
        let weights: f32 = tracks.clone().map(weight).sum();
        let taken: f32 = tracks.clone().filter(|track| at_least[*track]).map(|track| sizes.least(track)).sum();
        let left = (room - taken).max(0.0);
        let lengths: Vec<f32> = tracks
            .map(|track| match weight(track) {
                0.0 => sizes.least(track),
                weight => left * (weight / weights),
            })
            .collect();
        let short: Vec<usize> = (0..lengths.len()).filter(|track| weight(*track) > 0.0 && lengths[*track] < sizes.least(*track)).collect();
        if short.is_empty() {
            return lengths;
        }
        short.into_iter().for_each(|track| at_least[track] = true);
    }
}

/// `measure` gets an `auto` track and the room left for it.
fn solve_tracks(
    sizes: &Sizes,
    gap: f32,
    range: Rangef,
    align: Align,
    window: Vec2,
    mut measure: impl FnMut(usize, f32) -> f32,
) -> Tracks {
    let total = range.span();
    let count = sizes.all.len();
    let mut lengths: Vec<Option<f32>> =
        (0..count).map(|track| Some(sizes.fixed(track, total, window).unwrap_or_else(|| sizes.least(track)))).collect();
    let mut taken: f32 = lengths.iter().flatten().sum();
    let mut there = count;
    for (track, size) in sizes.all.iter().enumerate() {
        if matches!(size, Size::Auto | Size::AutoOf(_)) {
            let least = sizes.least(track);
            let room = (total - (taken - least) - gap * (there - 1) as f32).max(0.0);
            let length = measure(track, room).max(least);
            if length > 0.0 {
                let length = (length * sizes.measured).max(least);
                lengths[track] = Some(length);
                taken += length - least;
            } else {
                lengths[track] = None;
                there -= 1;
            }
        }
    }

    let needed = taken + gap * there.saturating_sub(1) as f32;
    let scale = if needed > total { total / needed } else { 1.0 };
    let left_over = (total - needed).max(0.0);
    let is_shared = |track: &usize| matches!(sizes.all[*track], Size::Fr(_));
    let has_shares = (0..count).any(|track| is_shared(&track));
    let (shared, unused) = if has_shares { (left_over, 0.0) } else { (0.0, left_over) };
    let shares = share(sizes, shared + (0..count).filter(is_shared).map(|track| sizes.least(track)).sum::<f32>());
    let mut position = range.min
        + match align {
            Align::Start => 0.0,
            Align::Center => unused / 2.0,
            Align::End => unused,
        };
    let spans = lengths.into_iter().enumerate().map(|(track, length)| {
        let length = if is_shared(&track) { shares[track] } else { length? } * scale;
        let start = position;
        position += length + gap * scale;
        Some(Span { start, length })
    });
    Tracks { spans: spans.collect(), needed: needed + shared }
}

#[cfg(test)]
mod tests {
    use super::super::parts::{Element, Options, Style};
    use super::*;

    fn window(w: f32, h: f32) -> Rect {
        Rect::from_min_size(pos2(0.0, 0.0), vec2(w, h))
    }

    /// No gaps and no padding; a name in `groups` is a group, every other one an element.
    fn drawing(columns: &[&str], rows: &[&str], layout: &str, groups: &[(&str, Drawing)]) -> Drawing {
        let sizes = |texts: &[&str]| texts.iter().map(|t| parse_size(t).unwrap()).collect::<Vec<_>>();
        let (width, height, areas) = parse_layout(layout).unwrap();
        assert_eq!((width, height), (columns.len(), rows.len()));
        let style = Style::plain(Align::Start);
        let cells = areas.into_iter().map(|(name, columns, rows)| {
            let what = match groups.iter().find(|(group, _)| *group == name) {
                Some((_, inner)) => What::Group(Box::new(inner.clone()), GroupStyle(style.clone())),
                None => What::Piece(Piece {
                    element: Element::Title,
                    style: style.clone(),
                    options: Options::None,
                }),
            };
            Cell { name, columns, rows, what }
        });
        Drawing {
            columns: sizes(columns),
            rows: sizes(rows),
            column_gap: Length::Points(0.0),
            row_gap: Length::Points(0.0),
            padding: [Length::Points(0.0); 4],
            align: Align::Start,
            valign: Align::Start,
            cells: cells.collect(),
            room: None,
        }
    }

    fn gaps(gap: f32, drawing: Drawing) -> Drawing {
        Drawing { column_gap: Length::Points(gap), row_gap: Length::Points(gap), ..drawing }
    }

    fn padded(padding: f32, drawing: Drawing) -> Drawing {
        Drawing { padding: [Length::Points(padding); 4], ..drawing }
    }

    fn find(placed: &[Placed], name: &str) -> Option<Rect> {
        placed.iter().find(|p| p.cell.name == name).map(|p| p.rect)
    }

    /// Left and right edge of every area in a window of 100 × 100.
    fn across(drawing: &Drawing, width_of: fn(&str) -> f32) -> Vec<(&str, f32, f32)> {
        arrange(drawing, window(100.0, 100.0), vec2(100.0, 100.0), &mut |cell, _| vec2(width_of(&cell.name), 10.0))
            .iter()
            .map(|p| (p.cell.name.as_str(), p.rect.left(), p.rect.right()))
            .collect()
    }

    #[test]
    fn sizes_are_read() {
        use Length::*;
        for (text, size) in [
            ("190", Size::Fixed(Points(190.0))),
            ("1fr", Size::Fr(1.0)),
            ("2.5fr", Size::Fr(2.5)),
            ("30vh", Size::Fixed(Vh(30.0))),
            ("3.2vw", Size::Fixed(Vw(3.2))),
            ("42%", Size::Fixed(Percent(42.0))),
            ("auto", Size::Auto),
            ("auto(cover-large)", Size::AutoOf("cover-large".into())),
            ("clamp(280, 42%, 560)", Size::Clamp(Points(280.0), Percent(42.0), Points(560.0))),
            (" 0 ", Size::Fixed(Points(0.0))),
        ] {
            assert_eq!(parse_size(text), Ok(size), "{text}");
        }
    }

    #[test]
    fn bad_sizes_are_refused() {
        for text in [
            "", "-4", "NaN", "inf", "1e39", "0fr", "-1fr", "NaNfr", "fr", "%", "12px", "1 fr", "auto()", "auto(a b)",
            "auto(a", "clamp(1, 2)", "clamp(1, 2, 3, 4)", "clamp(auto, 1, 2)", "clamp(1, 1fr, 2)", "clamp(9, 5, 1)",
            "clamp(9%, 5, 1%)", "clamp(1, 2, 3",
        ] {
            let problem = parse_size(text).expect_err(text);
            assert!(problem.contains(&format!("\"{text}\"")), "{text}: {problem}");
        }
    }

    #[test]
    fn a_name_in_neighbouring_cells_is_one_area() {
        let layout = "\ntop top     top\nnav content queue\nnav .       queue\n";
        let areas = vec![
            ("top".to_owned(), 0..3, 0..1),
            ("nav".to_owned(), 0..1, 1..3),
            ("content".to_owned(), 1..2, 1..2),
            ("queue".to_owned(), 2..3, 1..3),
        ];
        assert_eq!(parse_layout(layout), Ok((3, 3, areas)));
    }

    #[test]
    fn areas_must_be_rectangles() {
        for layout in ["a a\na b", "a b a", "a .\n. a", "a a a\na . a\na a a"] {
            assert_eq!(parse_layout(layout), Err("\"a\" is not a rectangle".to_owned()), "{layout}");
        }
    }

    #[test]
    fn every_row_needs_the_same_number_of_cells() {
        assert_eq!(parse_layout("a b\na b c"), Err("row 2 has 3 cells, row 1 has 2".to_owned()));
        assert_eq!(parse_layout("a b\n\na b"), Err("row 2 has 0 cells, row 1 has 2".to_owned()));
        assert!(parse_layout(" \n ").is_err());
    }

    #[test]
    fn more_than_32_rows_or_columns_are_refused() {
        assert_eq!(parse_layout(&"a ".repeat(32)), Ok((32, 1, vec![("a".to_owned(), 0..32, 0..1)])));
        assert_eq!(parse_layout(&"a\n".repeat(32)), Ok((1, 32, vec![("a".to_owned(), 0..1, 0..32)])));
        assert_eq!(parse_layout(&"a ".repeat(33)), Err("the layout has 33 columns, 32 are allowed".to_owned()));
        assert_eq!(parse_layout(&"a\n".repeat(33)), Err("the layout has 33 rows, 32 are allowed".to_owned()));
    }

    #[test]
    fn an_empty_auto_column_takes_its_gap_with_it() {
        let auto = gaps(10.0, drawing(&["20", "auto", "1fr"], &["1fr"], "a b c", &[]));
        assert_eq!(across(&auto, |_| 15.0), [("a", 0.0, 20.0), ("b", 30.0, 45.0), ("c", 55.0, 100.0)]);
        assert_eq!(across(&auto, |_| 0.0), [("a", 0.0, 20.0), ("c", 30.0, 100.0)]);

        let nothing_in_it = gaps(10.0, drawing(&["20", "auto", "1fr"], &["1fr"], "a . c", &[]));
        assert_eq!(across(&nothing_in_it, |_| 15.0), [("a", 0.0, 20.0), ("c", 30.0, 100.0)]);

        let fixed = gaps(10.0, drawing(&["20", "15", "1fr"], &["1fr"], "a . c", &[]));
        assert_eq!(across(&fixed, |_| 0.0), [("a", 0.0, 20.0), ("c", 55.0, 100.0)]);
    }

    #[test]
    fn an_area_ends_with_its_last_track_that_is_there() {
        let layout = "top top top\nnav content queue\nbar bar bar";
        let view = padded(12.0, gaps(12.0, drawing(&["auto", "1fr", "auto"], &["44", "1fr", "88"], layout, &[])));
        let place = |nav: f32, queue: f32| {
            arrange(&view, window(960.0, 600.0), vec2(960.0, 600.0), &mut |cell, _| match cell.name.as_str() {
                "nav" => vec2(nav, 0.0),
                "queue" => vec2(queue, 0.0),
                name => panic!("{name} is in no auto track"),
            })
        };
        let rect = |x0, y0, x1, y1| Some(Rect::from_min_max(pos2(x0, y0), pos2(x1, y1)));

        let open = place(72.0, 330.0);
        assert_eq!(find(&open, "top"), rect(12.0, 12.0, 948.0, 56.0));
        assert_eq!(find(&open, "content"), rect(96.0, 68.0, 606.0, 488.0));
        assert_eq!(find(&open, "queue"), rect(618.0, 68.0, 948.0, 488.0));

        let closed = place(72.0, 0.0);
        assert_eq!(find(&closed, "top"), rect(12.0, 12.0, 948.0, 56.0));
        assert_eq!(find(&closed, "content"), rect(96.0, 68.0, 948.0, 488.0));
        assert_eq!(find(&closed, "bar"), rect(12.0, 500.0, 948.0, 588.0));
        assert_eq!(find(&closed, "queue"), None);

        let only_content = place(0.0, 0.0);
        assert_eq!(find(&only_content, "top"), rect(12.0, 12.0, 948.0, 56.0));
        assert_eq!(find(&only_content, "content"), rect(12.0, 68.0, 948.0, 488.0));

        // No `fr` track here that would fill the gap up again.
        let fixed = gaps(10.0, drawing(&["auto", "20", "auto", "30"], &["1fr"], "a a a b", &[]));
        assert_eq!(across(&fixed, |_| 5.0), [("a", 0.0, 20.0), ("b", 30.0, 60.0)]);
    }

    #[test]
    fn fr_shares_what_is_left() {
        let shares = drawing(&["20", "1fr", "3fr"], &["1fr"], "a b c", &[]);
        assert_eq!(across(&shares, |_| 0.0), [("a", 0.0, 20.0), ("b", 20.0, 40.0), ("c", 40.0, 100.0)]);
    }

    #[test]
    fn percent_is_of_the_surrounding_drawing() {
        let inner = drawing(&["25%", "10vw"], &["50%"], "c d", &[]);
        let outer = padded(10.0, drawing(&["50%", "1fr"], &["1fr"], "a b", &[("a", inner)]));
        let placed = arrange(&outer, window(100.0, 100.0), vec2(300.0, 100.0), &mut |_, _| Vec2::ZERO);
        assert_eq!(find(&placed, "a"), Some(Rect::from_min_size(pos2(10.0, 10.0), vec2(40.0, 80.0))));
        assert_eq!(find(&placed, "c"), Some(Rect::from_min_size(pos2(10.0, 10.0), vec2(10.0, 40.0))));
        assert_eq!(find(&placed, "d"), Some(Rect::from_min_size(pos2(20.0, 10.0), vec2(30.0, 40.0))));
    }

    #[test]
    fn a_clamp_stays_between_its_ends() {
        let clamp = drawing(&["clamp(20, 42%, 50)"], &["1fr"], "a", &[]);
        for (width, expected) in [(10.0, 10.0), (30.0, 20.0), (100.0, 42.0), (500.0, 50.0)] {
            let placed = arrange(&clamp, window(width, 9.0), vec2(width, 9.0), &mut |_, _| Vec2::ZERO);
            assert_eq!(placed[0].rect.width(), expected, "{width}");
        }
        let crossed = drawing(&["clamp(40, 50%, 10vw)"], &["1fr"], "a", &[]);
        assert_eq!(across(&crossed, |_| 0.0), [("a", 0.0, 40.0)]);
    }

    #[test]
    fn too_much_shrinks_in_proportion() {
        let fixed = drawing(&["150", "50"], &["1fr"], "a b", &[]);
        assert_eq!(across(&fixed, |_| 0.0), [("a", 0.0, 75.0), ("b", 75.0, 100.0)]);

        let with_gaps = gaps(10.0, drawing(&["150", "1fr", "30"], &["1fr"], "a b c", &[]));
        assert_eq!(across(&with_gaps, |_| 0.0), [("a", 0.0, 75.0), ("b", 80.0, 80.0), ("c", 85.0, 100.0)]);

        let with_auto = drawing(&["50", "auto"], &["1fr"], "a b", &[]);
        assert_eq!(across(&with_auto, |_| 150.0), [("a", 0.0, 25.0), ("b", 25.0, 100.0)]);

        let inner = drawing(&["auto"], &["1fr"], "c", &[]);
        let with_group = drawing(&["50", "auto"], &["1fr"], "a b", &[("b", inner)]);
        assert_eq!(across(&with_group, |_| 150.0), [("a", 0.0, 25.0), ("b", 25.0, 100.0), ("c", 25.0, 100.0)]);

        let mut wide_padding = drawing(&["1fr"], &["1fr"], "a", &[]);
        wide_padding.padding[1] = Length::Points(50.0);
        wide_padding.padding[3] = Length::Points(150.0);
        assert_eq!(across(&wide_padding, |_| 0.0), [("a", 75.0, 75.0)]);
    }

    #[test]
    fn a_group_is_measured_by_what_is_in_it() {
        let inner = padded(3.0, gaps(5.0, drawing(&["20", "auto"], &["auto"], "x y", &[])));
        let outer = drawing(&["auto", "1fr"], &["auto", "1fr"], "g .\n. rest", &[("g", inner)]);
        let place = |y: Vec2| {
            arrange(&outer, window(200.0, 100.0), vec2(200.0, 100.0), &mut |cell, _| match cell.name.as_str() {
                "y" => y,
                _ => vec2(1.0, 7.0),
            })
        };
        let there = place(vec2(30.0, 12.0));
        assert_eq!(there.iter().map(|p| p.cell.name.as_str()).collect::<Vec<_>>(), ["g", "x", "y", "rest"]);
        assert_eq!(find(&there, "g"), Some(window(61.0, 18.0)));
        assert_eq!(find(&there, "y"), Some(Rect::from_min_size(pos2(28.0, 3.0), vec2(30.0, 12.0))));
        assert_eq!(find(&there, "rest"), Some(Rect::from_min_max(pos2(61.0, 18.0), pos2(200.0, 100.0))));

        let without_y = place(Vec2::ZERO);
        assert_eq!(find(&without_y, "g"), Some(window(26.0, 13.0)));
        assert_eq!(find(&without_y, "y"), None);
    }

    #[test]
    fn a_group_that_shares_with_fr_takes_the_room_it_gets() {
        let inner = drawing(&["10", "1fr"], &["1fr"], "x y", &[]);
        let outer = drawing(&["30", "auto"], &["1fr"], "a g", &[("g", inner)]);
        assert_eq!(
            across(&outer, |_| 5.0),
            [("a", 0.0, 30.0), ("g", 30.0, 100.0), ("x", 30.0, 40.0), ("y", 40.0, 100.0)]
        );
    }

    #[test]
    fn a_group_goes_with_the_last_thing_in_it() {
        let card = padded(8.0, drawing(&["auto"], &["1fr"], "queue", &[]));
        let view = gaps(10.0, drawing(&["1fr", "auto"], &["1fr"], "content card", &[("card", card)]));
        assert_eq!(
            across(&view, |_| 20.0),
            [("content", 0.0, 54.0), ("card", 64.0, 100.0), ("queue", 72.0, 92.0)]
        );
        assert_eq!(across(&view, |_| 0.0), [("content", 0.0, 100.0)]);
    }

    #[test]
    fn auto_of_a_name_looks_at_that_cell_only() {
        let art = drawing(&["1fr", "auto(cover)", "1fr"], &["auto", "20"], ". cover .\n. words .", &[]);
        let width_of: fn(&str) -> f32 = |name| if name == "cover" { 40.0 } else { 90.0 };
        assert_eq!(across(&art, width_of), [("cover", 30.0, 70.0), ("words", 30.0, 70.0)]);
    }

    #[test]
    fn elements_learn_how_much_room_there_is() {
        let view = gaps(5.0, drawing(&["20", "auto", "auto", "1fr"], &["30", "1fr"], ". b . .\n. . c .", &[]));
        let mut rooms = Vec::new();
        arrange(&view, window(200.0, 100.0), vec2(200.0, 100.0), &mut |cell, room| {
            rooms.push((cell.name.clone(), room));
            vec2(40.0, 10.0)
        });
        assert_eq!(rooms, [("b".to_owned(), vec2(165.0, 30.0)), ("c".to_owned(), vec2(125.0, 65.0))]);
    }

    #[test]
    fn a_row_is_measured_with_the_width_its_cell_has() {
        let view = drawing(&["50", "1fr"], &["auto", "1fr"], "text .\n. .", &[]);
        let placed = arrange(&view, window(200.0, 100.0), vec2(200.0, 100.0), &mut |_, room| {
            vec2(room.x, 1000.0 / room.x)
        });
        assert_eq!(find(&placed, "text"), Some(window(50.0, 20.0)));
    }

    #[test]
    fn a_cell_is_measured_once_however_many_tracks_name_it() {
        let calls = |tracks: usize| {
            let nest = |name: &str, inner: &[(&str, Drawing)]| {
                let size = format!("auto({name})");
                let sizes = vec![size.as_str(); tracks];
                let empty = " .".repeat(tracks - 1);
                let layout = format!("{name}{empty}{}", format!("\n.{empty}").repeat(tracks - 1));
                drawing(&sizes, &sizes, &layout, inner)
            };
            let view = nest("a", &[("a", nest("b", &[("b", nest("c", &[("c", nest("x", &[]))]))]))]);
            let mut calls = 0;
            arrange(&view, window(900.0, 900.0), vec2(900.0, 900.0), &mut |_, _| {
                calls += 1;
                vec2(1.0, 1.0)
            });
            calls
        };
        assert_eq!(calls(1), 30);
        assert_eq!(calls(32), 30);
    }

    #[test]
    fn a_row_is_measured_with_no_less_than_its_cell_asked_for() {
        let view = drawing(&["61.7", "auto"], &["auto"], ". text", &[]);
        let differing: Vec<_> = (0..1000)
            .filter_map(|i| {
                let asked = 10.0 + i as f32 * 0.137;
                let mut offered = Vec::new();
                let placed = arrange(&view, window(900.0, 100.0), vec2(900.0, 100.0), &mut |_, room| {
                    offered.push(room.x);
                    vec2(asked, 10.0)
                });
                assert!((placed[0].rect.width() - asked).abs() < 1e-4, "{asked}: {:?}", placed[0].rect);
                assert_eq!(offered.len(), 2);
                (offered[1] != asked).then_some((asked, offered[1]))
            })
            .collect();
        assert!(differing.is_empty(), "{} of 1000, such as {:?}", differing.len(), differing[0]);
    }

    #[test]
    fn a_small_grid_lies_where_align_says() {
        for (align, left) in [(Align::Start, 0.0), (Align::Center, 30.0), (Align::End, 60.0)] {
            let view = Drawing { align, valign: align, ..drawing(&["40"], &["40"], "a", &[]) };
            let placed = arrange(&view, window(100.0, 100.0), vec2(100.0, 100.0), &mut |_, _| Vec2::ZERO);
            assert_eq!(placed[0].rect, Rect::from_min_size(pos2(left, left), vec2(40.0, 40.0)));
        }
    }

    #[test]
    fn a_track_is_never_shorter_than_its_least_length() {
        let with_room = |sizes: [&str; 3], least: [f32; 3], measured: f32| {
            let room = Some(Room { columns: least.into(), rows: vec![0.0], measured });
            let view = gaps(10.0, Drawing { room, ..drawing(&sizes, &["1fr"], "a b c", &[]) });
            across(&view, |_| 30.0).iter().map(|(name, left, right)| (name.to_string(), right - left)).collect::<Vec<_>>()
        };
        let named = |a: f32, b: f32, c: f32| vec![("a".to_owned(), a), ("b".to_owned(), b), ("c".to_owned(), c)];

        assert_eq!(with_room(["1fr", "1fr", "2fr"], [0.0; 3], 1.0), named(20.0, 20.0, 40.0));
        assert_eq!(with_room(["1fr", "1fr", "3fr"], [40.0, 0.0, 0.0], 1.0), named(40.0, 10.0, 30.0));
        assert_eq!(with_room(["1fr", "1fr", "3fr"], [40.0, 12.0, 0.0], 1.0), named(40.0, 12.0, 28.0));
        assert_eq!(with_room(["5", "20", "1fr"], [30.0, 0.0, 0.0], 1.0), named(30.0, 20.0, 30.0));
        assert_eq!(with_room(["auto", "auto", "1fr"], [50.0, 0.0, 0.0], 1.0), named(50.0, 30.0, 0.0));
        assert_eq!(with_room(["auto", "auto", "1fr"], [20.0, 0.0, 0.0], 0.5), named(20.0, 15.0, 45.0));
        assert_eq!(with_room(["100", "1fr", "20"], [0.0, 40.0, 0.0], 1.0).len(), 3, "more than there is shrinks together");
    }

    #[test]
    fn a_broken_measurement_counts_as_zero() {
        let view = gaps(10.0, drawing(&["auto", "1fr"], &["1fr"], "a b", &[]));
        for width_of in [(|_| f32::NAN) as fn(&str) -> f32, |_| f32::INFINITY, |_| -5.0] {
            assert_eq!(across(&view, width_of), [("b", 0.0, 100.0)]);
        }
    }

    /// Every kind of size, and groups three deep.
    fn everything() -> Drawing {
        let third = drawing(&["auto(j)", "30%", "1fr"], &["auto", "2fr", "50vh"], "i i .\nj . k\nj . k", &[]);
        let second = Drawing {
            align: Align::End,
            valign: Align::Center,
            ..padded(9.0, gaps(7.0, drawing(&["40%", "auto"], &["auto", "25"], "g h\n. h", &[("h", third)])))
        };
        let first = Drawing {
            column_gap: Length::Vw(1.0),
            row_gap: Length::Percent(2.0),
            padding: [Length::Points(10.0), Length::Percent(3.0), Length::Vh(2.0), Length::Vw(1.0)],
            ..drawing(&["auto", "2.5fr", "3.2vw"], &["clamp(20, 30%, 90)", "auto"], "d e e\nd f .", &[("e", second)])
        };
        padded(12.0, gaps(12.0, drawing(
            &["190", "auto", "clamp(280, 42%, 560)", "1fr", "auto"],
            &["44", "30vh", "1fr", "auto(c)"],
            "a a a a a\nb first first first l\nb first first first l\nc c m m m",
            &[("first", first)],
        )))
    }

    #[test]
    fn nothing_ends_up_outside_the_window() {
        for (w, h) in
            [(480.0, 300.0), (960.0, 600.0), (1800.0, 640.0), (640.0, 1400.0), (3840.0, 2160.0), (1.0, 1.0), (0.0, 0.0)]
        {
            let everything = everything();
            let placed = arrange(&everything, window(w, h), vec2(w, h), &mut |_, _| vec2(200.0, 90.0));
            assert_eq!(placed.len(), 14, "{w}×{h}");
            for p in placed {
                assert!(p.rect.width() >= 0.0 && p.rect.height() >= 0.0, "{w}×{h}: {:?}", p.rect);
                assert!(window(w, h).expand(0.01).contains_rect(p.rect), "{w}×{h}: {} {:?}", p.cell.name, p.rect);
            }
        }
    }

    #[test]
    fn absurd_numbers_stay_inside_too() {
        let inner = drawing(&["3e38", "3e38vw"], &["3e38%"], "x y", &[]);
        let view = gaps(3e38, drawing(&["auto", "3e38", "3e38fr", "3e38fr"], &["auto"], "g a b c", &[("g", inner)]));
        for p in arrange(&view, window(900.0, 900.0), vec2(900.0, 900.0), &mut |_, _| Vec2::splat(f32::MAX)) {
            assert!(window(900.0, 900.0).expand(0.01).contains_rect(p.rect), "{} {:?}", p.cell.name, p.rect);
        }
    }
}
