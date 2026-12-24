//! Gives the page and the play button room in drawings whose sizes would leave them too little.
//!
//! Everything starts from the lengths that the drawing has by itself. Where the page has just enough, the
//! answer is that same drawing, so nothing jumps while a window is resized.

use eframe::egui::{vec2, Rect, Vec2};

use super::layout::{solve, Align, Cell, Drawing, Length, Size, Span, Spans, What};
use super::parts::{Element, GroupStyle, Piece};
use crate::ui;

/// With less, the search page does not show its field and the first row of a list.
pub const PAGE: Vec2 = Vec2::splat(240.0);
pub const PLAY: Vec2 = vec2(ui::PLAY_BUTTON, ui::ICON_BUTTON);

pub type Test = fn(&Piece) -> bool;

/// What the main view must have, and the room for it in this window. Together they never ask for more than
/// the window has.
pub fn needed(window: Vec2) -> [(Test, Vec2); 2] {
    [(|piece| piece.element == Element::Content, PAGE.min(window / 2.0)), (Piece::has_play, PLAY.min(window / 4.0))]
}

/// `drawing` with smaller sizes around these elements, by their names, for this `area` only.
pub fn make_room(
    drawing: &Drawing,
    needed: &[(&str, Vec2)],
    area: Rect,
    window: Vec2,
    measure: &mut dyn FnMut(&Cell, Vec2) -> Vec2,
) -> Drawing {
    let mut drawing = drawing.clone();
    // The width of a text or a cover decides about its height.
    for axis in [0, 1] {
        let part = Part::of(&drawing, needed, axis, area, window, measure);
        part.fit(&mut drawing, axis, area.size()[axis]);
    }
    drawing
}

/// The columns or rows of a drawing, with the lengths that they have before anything shrinks.
struct Part {
    padding: [f32; 2],
    gap: f32,
    tracks: Vec<Option<Track>>,
    align: Align,
    held: Vec<Held>,
    /// The drawing itself shrinks its tracks to this share before one of the `held` gets too short.
    own_share: f32,
}

struct Track {
    length: f32,
    is_auto: bool,
    /// Its part of what is left.
    weight: f32,
}

/// A cell that is one of the elements, or a group with one in it.
struct Held {
    cell: usize,
    /// Its tracks, and what each takes of the length that is missing.
    tracks: Vec<(usize, f32)>,
    inside: Inside,
}

enum Inside {
    Piece { least: f32, padding: [f32; 2] },
    Part(Part),
}

/// From 2, where everything is as long as it should be, down to 0, where only what is needed is left. Down to
/// 1 a drawing shrinks as it does by itself, and only below that its padding and what lies around it do too.
type Level = f32;
const NOTHING_SHRINKS: Level = 2.0;
const STEPS: usize = 32;

impl Part {
    fn of(drawing: &Drawing, needed: &[(&str, Vec2)], axis: usize, area: Rect, window: Vec2, measure: &mut dyn FnMut(&Cell, Vec2) -> Vec2) -> Self {
        let grid = solve(drawing, area, window, measure);
        let (own, sizes) = if axis == 0 { (&grid.columns, &drawing.columns) } else { (&grid.rows, &drawing.rows) };
        let track = |(size, length): (&Size, &Option<f32>)| {
            let is_auto = matches!(size, Size::Auto | Size::AutoOf(_));
            let weight = if let Size::Fr(weight) = size { *weight } else { 0.0 };
            length.map(|length| Track { length, is_auto, weight })
        };
        let mut tracks: Vec<Option<Track>> = sizes.iter().zip(&own.lengths).map(track).collect();
        let mut held = Vec::new();
        for (index, cell) in drawing.cells.iter().enumerate() {
            let rect = grid.rect_of(cell).unwrap_or(Rect::from_min_size(area.min, Vec2::ZERO));
            let inside = match &cell.what {
                What::Group(inner, _) if has_one(inner, needed) => Inside::Part(Self::of(inner, needed, axis, rect, window, measure)),
                What::Group(..) => continue,
                What::Piece(piece) => {
                    let Some((_, least)) = needed.iter().find(|(name, _)| *name == cell.name) else { continue };
                    Inside::Piece { least: least[axis], padding: around(&piece.style.padding, axis, rect.size()[axis], window) }
                }
            };
            let range = if axis == 0 { &cell.columns } else { &cell.rows };
            if tracks[range.clone()].iter().all(Option::is_none) {
                tracks[range.start] = Some(Track { length: 0.0, is_auto: true, weight: 0.0 });
            }
            held.push(Held { cell: index, tracks: growing(&tracks, range.clone()), inside });
        }
        let padding = around(&drawing.padding, axis, area.size()[axis], window);
        let align = if axis == 0 { drawing.align } else { drawing.valign };
        let mut part = Self { padding, gap: own.gap, tracks, align, held, own_share: 1.0 };
        let share = |held: &Held| {
            let length = part.length_of(held) + part.gap * (held.tracks.len() - 1) as f32;
            if length > 0.0 { held.inside.needs(1.0) / length } else { 1.0 }
        };
        part.own_share = part.held.iter().map(share).fold(0.0, f32::max).min(1.0);
        part
    }

    fn length_of(&self, held: &Held) -> f32 {
        held.tracks.iter().filter_map(|(index, _)| self.tracks[*index].as_ref()).map(|track| track.length).sum()
    }

    /// The shares that fixed lengths and `auto` keep. Texts are measured, so `auto` begins to shrink later.
    fn shares(&self, level: Level) -> [f32; 2] {
        if level >= 1.0 {
            [self.own_share + (level - 1.0) * (1.0 - self.own_share); 2]
        } else {
            [self.own_share * level, self.own_share * (4.0 * level).min(1.0)]
        }
    }

    fn lengths(&self, level: Level) -> Vec<Option<f32>> {
        let [fixed, auto] = self.shares(level);
        let shrunk = |track: &Track| track.length * if track.is_auto { auto } else { fixed };
        let mut lengths: Vec<Option<f32>> = self.tracks.iter().map(|track| track.as_ref().map(shrunk)).collect();
        for held in &self.held {
            let room = (held.inside.needs(level.min(1.0)) - self.gap * fixed * (held.tracks.len() - 1) as f32).max(0.0);
            let own = self.length_of(held);
            let share = if own > room { room / own } else { 1.0 };
            let kept = |index: usize| self.tracks[index].as_ref().map_or(0.0, |track| shrunk(track).max(track.length * share));
            let missing = (room - held.tracks.iter().map(|(index, _)| kept(*index)).sum::<f32>()).max(0.0);
            for (index, weight) in &held.tracks {
                let length = kept(*index) + missing * weight;
                lengths[*index] = lengths[*index].map(|other| other.max(length));
            }
        }
        lengths
    }

    fn needs(&self, level: Level) -> f32 {
        let lengths = self.lengths(level);
        let gaps = lengths.iter().flatten().count().saturating_sub(1) as f32;
        lengths.iter().flatten().sum::<f32>() + self.gap * self.shares(level)[0] * gaps + padding_at(level, self.padding)
    }

    /// Writes into `drawing`, which this comes from, where everything is in `total` points.
    fn fit(&self, drawing: &mut Drawing, axis: usize, total: f32) {
        let level = highest(total, |level| self.needs(level));
        let mut lengths = self.lengths(level);
        let gap = self.gap * self.shares(level)[0];
        let left = (total - self.needs(level)).max(0.0);
        let weights: f32 = self.tracks.iter().flatten().map(|track| track.weight).sum();
        let padding = self.padding.map(|length| length * level.min(1.0));
        let mut start = padding[0];
        if weights > 0.0 {
            for (length, track) in lengths.iter_mut().zip(&self.tracks) {
                *length = length.zip(track.as_ref()).map(|(length, track)| length + left * (track.weight / weights));
            }
        } else {
            start += match self.align {
                Align::Start => 0.0,
                Align::Center => left / 2.0,
                Align::End => left,
            };
        }
        let span = |length: Option<f32>| {
            let span = Span { start, length: length? };
            start += span.length + gap;
            Some(span)
        };
        let spans = Spans(lengths.into_iter().map(span).collect());
        for held in &self.held {
            let cell = &mut drawing.cells[held.cell];
            let range = if axis == 0 { &cell.columns } else { &cell.rows };
            let total = spans.extent(range).map_or(0.0, |span| span.length);
            match (&held.inside, &mut cell.what) {
                (Inside::Part(part), What::Group(inner, GroupStyle(style))) => {
                    part.fit(inner, axis, total);
                    style.padding = inner.padding;
                }
                (Inside::Piece { padding, .. }, What::Piece(piece)) => {
                    let level = highest(total, |level| held.inside.needs(level)).min(1.0);
                    set_around(&mut piece.style.padding, axis, padding.map(|length| length * level));
                }
                _ => {}
            }
        }
        set_around(&mut drawing.padding, axis, padding);
        drawing.fitted[axis] = Some(spans);
    }
}

impl Inside {
    fn needs(&self, level: Level) -> f32 {
        match self {
            Inside::Piece { least, padding } => least + padding_at(level, *padding),
            Inside::Part(part) => part.needs(level),
        }
    }
}

/// Not the sum times the level: it can be infinite, and that times 0 is not a number.
fn padding_at(level: Level, padding: [f32; 2]) -> f32 {
    padding.map(|length| length * level.min(1.0)).iter().sum()
}

/// The tracks in `range` that are there. What takes the rest anyway grows first, then what is measured.
fn growing(tracks: &[Option<Track>], range: std::ops::Range<usize>) -> Vec<(usize, f32)> {
    let there: Vec<(usize, &Track)> = range.filter_map(|index| Some((index, tracks[index].as_ref()?))).collect();
    let weight: fn(&Track) -> f32 = if there.iter().any(|(_, track)| track.weight > 0.0) {
        |track| track.weight
    } else if there.iter().any(|(_, track)| track.is_auto) {
        |track| f32::from(u8::from(track.is_auto))
    } else {
        |_| 1.0
    };
    let weights: f32 = there.iter().map(|(_, track)| weight(track)).sum();
    there.iter().map(|(index, track)| (*index, weight(track) / weights)).collect()
}

/// Where nothing `needs` more than `total`. Below a page that spans several tracks, every level can need the
/// same, and an error in the last digit would decide between them.
fn highest(total: f32, needs: impl Fn(Level) -> f32) -> Level {
    let total = total + 0.001;
    if needs(NOTHING_SHRINKS) <= total {
        return NOTHING_SHRINKS;
    }
    let (mut low, mut high) = (0.0, NOTHING_SHRINKS);
    for _ in 0..STEPS {
        let middle = (low + high) / 2.0;
        *if needs(middle) <= total { &mut low } else { &mut high } = middle;
    }
    low
}

fn has_one(drawing: &Drawing, needed: &[(&str, Vec2)]) -> bool {
    drawing.cells.iter().any(|cell| match &cell.what {
        What::Group(inner, _) => has_one(inner, needed),
        What::Piece(_) => needed.iter().any(|(name, _)| *name == cell.name),
    })
}

/// The indices of left and right, or of top and bottom.
const SIDES: [[usize; 2]; 2] = [[3, 1], [0, 2]];

fn around(padding: &[Length; 4], axis: usize, full: f32, window: Vec2) -> [f32; 2] {
    SIDES[axis].map(|side| padding[side].points(full, window))
}

fn set_around(padding: &mut [Length; 4], axis: usize, lengths: [f32; 2]) {
    for (side, length) in SIDES[axis].into_iter().zip(lengths) {
        padding[side] = Length::Points(length);
    }
}

#[cfg(test)]
mod tests {
    use eframe::egui::{Pos2, Rect};

    use super::super::layout::{arrange, inside};
    use super::super::read::read;
    use super::*;

    /// The places in the drawing of the file and in the one with room, and that one.
    fn both(main: &str, window: Vec2) -> ([Vec<(String, Rect)>; 2], Drawing) {
        both_of(&drawing(main), window)
    }

    fn drawing(main: &str) -> Drawing {
        read(&format!("format = 2\nname = \"Test\"\n[main]\n{main}")).unwrap().main.wide
    }

    fn both_of(drawing: &Drawing, window: Vec2) -> ([Vec<(String, Rect)>; 2], Drawing) {
        let area = Rect::from_min_size(Pos2::ZERO, window);
        let mut measure = |_: &Cell, _: Vec2| vec2(50.0, 18.0);
        let [(_, page), (_, play)] = needed(window);
        let made = make_room(drawing, &[("content", page), ("controls", play)], area, window, &mut measure);
        let places = [drawing, &made].map(|drawing| {
            let placed = arrange(drawing, area, window, &mut measure);
            placed.iter().map(|placed| (placed.cell.name.clone(), placed.rect)).collect()
        });
        (places, made)
    }

    fn place(places: &[(String, Rect)], name: &str) -> Rect {
        places.iter().find(|(other, _)| other == name).unwrap().1
    }

    #[test]
    fn a_direction_with_enough_room_stays_as_it_is() {
        let low = "rows = [\"1fr\", 450, 300]\nlayout = \"";
        let aligned = |align: &str| format!("align = \"{align}\"\ncolumns = [400]\npadding = [0, 30]\n{low}content\\ncontrols\\nsettings\"");
        let too_wide = format!(
            "columns = [300, \"1fr\"]\ncolumn_gap = 10\n{low}title body\\ncontrols controls\\nsettings settings\"\n\
             [main.body]\ncolumns = [400, 300]\ncolumn_gap = 20\npadding = [0, 5]\nlayout = \"content artist\""
        );
        for main in [aligned("start"), aligned("center"), aligned("end"), too_wide] {
            let ([own, made], _) = both(&main, vec2(900.0, 600.0));
            assert!(place(&made, "content").height() > 239.9 && place(&own, "content").height() < 1.0);
            for ((name, own), (_, made)) in own.iter().zip(&made) {
                let is_same = (own.left() - made.left()).abs() < 0.01 && (own.width() - made.width()).abs() < 0.01;
                assert!(is_same, "{name}: {own:?} became {made:?} in\n{main}");
            }
        }
    }

    #[test]
    fn groups_and_what_is_in_them_have_the_same_padding() {
        let main = "rows = [\"1fr\", 450]\nlayout = \"body\\nsettings\"\n\
                    [main.body]\nbackground = \"panel\"\nrows = [\"1fr\", 60]\npadding = 90\nlayout = \"content\\ncontrols\"";
        let window = vec2(900.0, 600.0);
        let ([_, places], made) = both(main, window);
        let What::Group(_, GroupStyle(style)) = &made.cells[0].what else { panic!("{:?}", made.cells[0]) };
        let body = inside(place(&places, "body"), &style.padding, window).expand(0.01);
        assert!(body.width() < 721.0, "{body:?}");
        for name in ["content", "controls"] {
            assert!(body.contains_rect(place(&places, name)), "{name}: {:?} in {body:?}", place(&places, name));
        }
    }

    fn padding_of(drawing: &Drawing, name: &str) -> Option<[Length; 4]> {
        drawing.cells.iter().find_map(|cell| match &cell.what {
            What::Group(inner, _) => padding_of(inner, name),
            What::Piece(piece) => (cell.name == name).then_some(piece.style.padding),
        })
    }

    #[test]
    fn a_length_at_the_end_of_f32_takes_no_room_from_the_page() {
        let window = vec2(960.0, 600.0);
        let huge = Length::Points(3e38);
        let main = "rows = [300, \"1fr\", 60, 44]\nlayout = \"title\\ncontent\\ncontrols\\nsettings\"";
        let mut padded = drawing(main);
        padded.padding = [huge; 4];
        let mut with_gaps = drawing(
            "rows = [300, 900]\nlayout = \"body\\nsettings\"\n\
             [main.body]\nrows = [300, \"1fr\", 60]\nlayout = \"title\\ncontent\\ncontrols\"",
        );
        let What::Group(body, _) = &mut with_gaps.cells[0].what else { panic!("{with_gaps:?}") };
        (body.column_gap, body.row_gap) = (huge, huge);
        let mut drawings = vec![padded, with_gaps];
        for name in ["content", "controls"] {
            let mut around = drawing(main);
            let cell = around.cells.iter_mut().find(|cell| cell.name == name).unwrap();
            let What::Piece(piece) = &mut cell.what else { panic!("{cell:?}") };
            piece.style.padding = [huge; 4];
            drawings.push(around);
        }
        for drawing in drawings {
            let ([_, places], made) = both_of(&drawing, window);
            for (name, (_, least)) in ["content", "controls"].into_iter().zip(needed(window)) {
                let room = inside(place(&places, name), &padding_of(&made, name).unwrap(), window).size();
                assert!(room.x > least.x - 0.1 && room.y > least.y - 0.1, "{name} has {room:?} in {made:?}");
                let around = places.iter().find(|(name, _)| name == "body").map_or(Rect::EVERYTHING, |(_, rect)| rect.expand(0.1));
                assert!(around.contains_rect(place(&places, name)), "{name} is not in {around:?}: {made:?}");
            }
        }
    }

    #[test]
    fn next_to_a_size_without_measure_the_page_takes_the_window() {
        let mut drawing = drawing("rows = [\"1fr\", 60, 9]\nlayout = \"content\\ncontrols\\nsettings\"");
        drawing.rows[2] = Size::Fixed(Length::Points(1e30));
        let ([_, made], _) = both_of(&drawing, vec2(900.0, 600.0));
        assert!(place(&made, "content").height() > 500.0, "{made:?}");
    }
}
