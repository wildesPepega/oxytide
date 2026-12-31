//! Reads a theme file of format 2. Every problem names its line.

use std::collections::BTreeSet;
use std::ops::{Range, RangeInclusive};
use std::sync::{Arc, OnceLock};

use eframe::egui::{vec2, Color32, Vec2};

use super::color::{lerp_color, Duo};
use super::fonts::{self, Family, FontChoice, Fonts};
use super::layout::{parse_layout, Align, Area, Cell, Drawing, Length, Size, What};
use super::{room, shipped_fonts};
use super::old::{self, CustomTheme};
use super::parts::{
    Click, ColorRef, Element, Font, GroupStyle, LyricsStyle, NavPart, Options, Piece, Role, Roles, Shade, Shape, TextSize, BORDER, FLOOD, RADIUS,
};
use super::reader::{
    self, closest, find, words, words_of, Entry, Problem, Read, Reader, Section, Word, GRID_KEYS, SCROLLED_KEY, STYLE_KEYS, TEXT_KEYS,
};

#[derive(Clone, PartialEq, Debug)]
pub struct Design {
    pub name: String,
    pub author: String,
    pub description: String,
    pub colors: Colors,
    pub fonts: Fonts,
    pub shape: Shape,
    /// How much moves in the flood, from 0 to 1.
    pub motion: f32,
    pub main: View,
    pub detail: View,
    /// For the page and the play button in small windows. Glass and the themes of format 1 keep their sizes.
    pub makes_room: bool,
    pub warnings: Vec<Problem>,
}

#[derive(Clone, PartialEq, Debug)]
pub enum Colors {
    /// `fixed` is also what a song without a cover gets.
    Glass { from_cover: bool, fixed: Option<CustomTheme> },
    /// `fixed` is also what a grey cover and a song without one get.
    Duo { from_cover: bool, fixed: Duo, roles: Roles },
}

impl Colors {
    pub fn follows_cover(&self) -> bool {
        match self {
            Self::Glass { from_cover, .. } | Self::Duo { from_cover, .. } => *from_cover,
        }
    }
}

#[derive(Clone, PartialEq, Debug)]
pub struct View {
    pub background: Background,
    pub wide: Drawing,
    /// Each for windows below its width, the smallest first.
    pub narrow: Vec<(f32, Drawing)>,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Background {
    /// The blurred cover.
    Cover,
    Fluid,
    /// Two colours, with a front between them where the song is. Only in the main view of a duo.
    Flood,
    Color(ColorRef),
}

impl Design {
    pub fn with_old_colors(theme: CustomTheme) -> Self {
        Self {
            name: theme.name.clone(),
            author: theme.author.clone(),
            description: theme.description.clone(),
            colors: Colors::Glass { from_cover: theme.follow_cover, fixed: Some(theme) },
            ..Design::clone(glass())
        }
    }
}

impl Design {
    pub fn shows_blurred_cover(&self) -> bool {
        [&self.main, &self.detail].iter().any(|view| view.background == Background::Cover)
    }

    pub fn has_relief(&self) -> bool {
        self.detail.has(&|piece| piece.element == Element::Relief)
    }

    pub fn has_cover_effects(&self) -> bool {
        self.detail.has(&|piece| matches!(piece.options, Options::Cover { effects: true, .. }))
    }

    pub fn has_lyrics_column(&self) -> bool {
        self.detail.has(&|piece| matches!(piece.options, Options::Lyrics(LyricsStyle::Column)))
    }
}

impl View {
    /// In any window.
    fn has(&self, test: &dyn Fn(&Piece) -> bool) -> bool {
        self.drawings().any(|drawing| has(drawing, test))
    }

    pub fn drawings(&self) -> impl Iterator<Item = &Drawing> {
        std::iter::once(&self.wide).chain(self.narrow.iter().map(|(_, drawing)| drawing))
    }

    pub fn drawing(&self, width: f32) -> &Drawing {
        self.narrow.iter().find(|(below, _)| width < *below).map_or(&self.wide, |(_, drawing)| drawing)
    }
}

pub const GLASS_TEXT: &str = include_str!("glass.toml");

pub fn glass() -> &'static Arc<Design> {
    static GLASS: OnceLock<Arc<Design>> = OnceLock::new();
    GLASS.get_or_init(|| match read(GLASS_TEXT) {
        Ok(design) => Arc::new(Design { makes_room: false, ..design }),
        Err(problem) => panic!("glass.toml, {problem}"),
    })
}

pub const FLOOD_TEXT: &str = include_str!("flood.toml");

pub fn flood() -> &'static Arc<Design> {
    static FLOOD: OnceLock<Arc<Design>> = OnceLock::new();
    FLOOD.get_or_init(|| match read(FLOOD_TEXT) {
        Ok(design) => Arc::new(design),
        Err(problem) => panic!("flood.toml, {problem}"),
    })
}

pub const MAX_BYTES: usize = 64 * 1024;
const MAX_DEPTH: usize = 3;
/// Each one reads and keeps all groups of the view again.
const MAX_NARROW: usize = 8;
/// Elements, and groups as well, in one drawing with its groups.
const MAX_CELLS: usize = 64;
/// egui keeps the letters of every size it has drawn in one texture, and large ones fill it quickly.
pub const LARGE_TEXT: f32 = 100.0;
pub const MAX_LARGE_SIZES: usize = 2;
const GAP: RangeInclusive<f32> = 0.0..=64.0;

const FILE_KEYS: &[&str] =
    &["format", "name", "author", "description", "colors", "fonts", "shape", "motion", "main", "detail"];
const COLOR_KEYS: &[&str] = &["source", "recipe", "accent", "panel", "wallpaper", "light"];
const FONT_KEYS: &[&str] = &["text", "strong", "display"];
const FACE_KEYS: &[&str] = &["family", "weight"];
/// As in CSS.
const FONT_WEIGHT: RangeInclusive<f32> = 1.0..=1000.0;
const SHAPE_KEYS: &[&str] = &["radius", "gap", "border"];
const MOTION_KEYS: &[&str] = &["amount"];
const VIEW_KEYS: &[&str] = &["narrow", "background", "padding", "align", "valign"];
const NARROW_KEYS: &[&str] = &["below", "layout", "columns", "rows"];
/// Used where a file leaves all to the cover, and there is none.
pub const DEFAULT_DUO: Duo = Duo {
    dark: Color32::from_rgb(0x1b, 0x10, 0x30),
    mid: Color32::from_rgb(0x5b, 0x3f, 0x9e),
    light: Color32::from_rgb(0xd9, 0xc8, 0xff),
};
const LATER_ELEMENTS: &[&str] = &[];

pub fn read(text: &str) -> Result<Design, Problem> {
    if text.len() > MAX_BYTES {
        return Err(Problem { line: 1, text: "the file is larger than 64 KB".to_owned() });
    }
    let reader = Reader::new(text);
    let (table, mistake) = reader::parse(text)?;
    if let Some(error) = mistake {
        return Err(reader.problem(error.span().map_or(0, |span| span.start), error.message()));
    }
    reader.design(&Section { path: "a theme".to_owned(), table: Some(&table), at: 0 })
}

words!(Source { Cover = "cover", Fixed = "fixed" });

words!(Recipe { Glass = "glass", Duo = "duo" });

words!(Wallpaper { Cover = "cover", Fluid = "fluid", Flood = "flood" });

/// One view on its way through the drawings in it.
struct Walk<'a> {
    name: &'static str,
    section: Section<'a>,
    shape: Shape,
    is_flooded: bool,
    /// In the current drawing with its groups.
    names: BTreeSet<String>,
    /// Also in the current drawing.
    elements: Vec<Element>,
    /// Where its layout says `timeline`.
    timeline_at: usize,
    groups: usize,
    /// In any drawing of the view.
    drawn: BTreeSet<String>,
    /// Also in any drawing of the view.
    large_sizes: Vec<LargeSize>,
}

/// A text size that is above [`LARGE_TEXT`], or can be, in its font.
#[derive(PartialEq)]
enum LargeSize {
    Points(f32, Font),
    /// Of the element with this name, which has only one font.
    Fit(String),
}

impl<'a> Reader<'a> {
    fn design(mut self, file: &Section<'a>) -> Read<Design> {
        let format = file.get("format").ok_or_else(|| self.problem(0, "\"format = 2\" is missing"))?;
        match format.number() {
            Some(2.0) => {}
            Some(number) if number > 2.0 => return Err(self.later(format.key_at, &format!("format = {number}"))),
            _ => return Err(self.problem(format.key_at, "\"format\" must be 2")),
        }
        let title = file.get("name").ok_or_else(|| self.problem(0, "\"name\" is missing"))?;
        let name = old::clip(self.string(title)?, 40);
        if name.is_empty() {
            return Err(self.problem(title.key_at, "\"name\" is empty"));
        }
        let author = file.get("author").map_or(Ok(""), |entry| self.string(entry))?;
        let author = old::clip(author, 60);
        let description = file.get("description").map_or(Ok(""), |entry| self.string(entry))?;
        let description = old::clip(description, 200);

        self.check_keys(file, FILE_KEYS)?;
        let colors = self.colors(file, [&name, &author, &description])?;
        let fonts = self.fonts(file)?;
        let shape = self.shape(file)?;
        let motion = self.motion(file)?;
        let main = self.view(file, "main", shape)?.unwrap_or_else(|| glass().main.clone());
        let detail = self.view(file, "detail", shape)?.unwrap_or_else(|| glass().detail.clone());

        let warnings = self.warnings.into_iter().collect();
        Ok(Design { name, author, description, colors, fonts, shape, motion, main, detail, makes_room: true, warnings })
    }

    fn motion(&mut self, file: &Section<'a>) -> Read<f32> {
        let Some(section) = self.section(file, "motion", "[motion]")? else { return Ok(1.0) };
        self.check_keys(&section, MOTION_KEYS)?;
        section.get("amount").map_or(Ok(1.0), |entry| self.number(entry, 0.0..=1.0))
    }

    fn fonts(&mut self, file: &Section<'a>) -> Read<Fonts> {
        let mut fonts = Fonts::default();
        let Some(section) = self.section(file, "fonts", "[fonts]")? else { return Ok(fonts) };
        self.check_keys(&section, FONT_KEYS)?;
        for (key, font) in FONT_KEYS.iter().zip([&mut fonts.text, &mut fonts.strong, &mut fonts.display]) {
            if let Some(entry) = section.get(key) {
                *font = self.font(entry)?;
            }
        }
        Ok(fonts)
    }

    fn font(&mut self, entry: Entry<'a>) -> Read<FontChoice> {
        let key = entry.key;
        let section = Section { path: format!("[fonts.{key}]"), table: entry.table(), at: entry.key_at };
        let family = section.get("family").ok_or_else(|| {
            self.problem(entry.key_at, format!("write \"{key}\" like {{ family = \"Default\", weight = 400 }}"))
        })?;
        self.check_keys(&section, FACE_KEYS)?;
        let weight = section.get("weight").map(|entry| self.number(entry, FONT_WEIGHT)).transpose()?;
        let weight = weight.map_or(FontChoice::default().weight, |weight| weight as u16);
        let name = self.string(family)?;
        let family = match shipped_fonts::nearest(name, weight) {
            Some(shipped) => Family::Shipped(shipped),
            None if name == "Default" => Family::Default,
            None => {
                fonts::check_name(name).map_err(|why| self.problem(family.value_at(), why))?;
                Family::File(name.to_owned())
            }
        };
        Ok(FontChoice { family, weight })
    }

    fn colors(&mut self, file: &Section<'a>, [name, author, description]: [&str; 3]) -> Read<Colors> {
        let Some(section) = self.section(file, "colors", "[colors]")? else {
            return Ok(glass().colors.clone());
        };
        self.duo = section.get("recipe").map_or(Ok(Recipe::Glass), |entry| self.word(entry))? == Recipe::Duo;
        let source = section.get("source");
        let from_cover = source.map_or(Ok(Source::Cover), |entry| self.word(entry))? == Source::Cover;
        if let Some(entry) = section.get(FLOOD) {
            return Err(self.flood_is_no_color(entry.key_at));
        }
        if self.duo {
            return self.duo(&section, source.filter(|_| !from_cover));
        }
        let is_color = |entry: &Entry| match entry.key {
            // For Glass, how light the backdrop is.
            "light" => entry.value.get_ref().is_str(),
            key => find::<Shade>(key).is_some() || (find::<Role>(key).is_some() && !COLOR_KEYS.contains(&key)),
        };
        if let Some(entry) = section.entries().find(is_color) {
            return Err(self.needs_duo(entry.key_at, entry.key));
        }
        self.check_keys(&section, COLOR_KEYS)?;

        let [accent, panel, wallpaper, light] =
            ["accent", "panel", "wallpaper", "light"].map(|key| section.get(key));
        let Some(accent) = accent else {
            return match panel.or(wallpaper).or(light).or(source.filter(|_| !from_cover)) {
                Some(entry) => Err(self.problem(entry.key_at, "[colors] needs an \"accent\"")),
                None => Ok(Colors::Glass { from_cover, fixed: None }),
            };
        };
        let accent = self.hex(accent)?;
        let panel = panel.map(|entry| self.hex(entry)).transpose()?;
        let wallpaper = wallpaper.map(|entry| {
            let colors = self.items(entry)?.into_iter().map(|item| self.hex(item)).collect::<Read<Vec<_>>>()?;
            let problem = || self.problem(entry.key_at, "\"wallpaper\" takes one to three colours");
            old::three_colors(&colors).ok_or_else(problem)
        });
        let light = light.map(|entry| self.number(entry, 0.0..=1.0)).transpose()?;
        let (song, wallpaper) = old::readable(accent, panel, wallpaper.transpose()?, light);
        let fixed = CustomTheme {
            id: String::new(),
            name: name.to_owned(),
            author: author.to_owned(),
            description: description.to_owned(),
            follow_cover: from_cover,
            accent: song.accent,
            tint: song.tint,
            light: song.light,
            wallpaper,
        };
        Ok(Colors::Glass { from_cover, fixed: Some(fixed) })
    }

    /// `fixed` is the entry that says the cover does not count.
    fn duo(&mut self, section: &Section<'a>, fixed: Option<Entry<'a>>) -> Read<Colors> {
        let keys: Vec<&str> = ["source", "recipe"].into_iter().chain(words_of::<Shade>()).chain(words_of::<Role>()).collect();
        self.check_keys(section, &keys)?;
        let shade = |key| section.get(key).map(|entry| self.hex(entry)).transpose();
        let (dark, mid, light) = (shade("dark")?, shade("mid")?, shade("light")?);
        if let Some(entry) = fixed {
            for (key, color) in [("dark", dark), ("light", light)] {
                if color.is_none() {
                    return Err(self.problem(entry.key_at, format!("[colors] needs a \"{key}\"")));
                }
            }
        }
        let default_mid = (dark.is_none() && light.is_none()).then_some(DEFAULT_DUO.mid);
        let (dark, light) = (dark.unwrap_or(DEFAULT_DUO.dark), light.unwrap_or(DEFAULT_DUO.light));
        let mid = mid.or(default_mid).unwrap_or_else(|| lerp_color(dark, light, 0.5));
        let mut roles = Roles::new();
        for (key, role) in Role::WORDS {
            if let Some(entry) = section.get(key) {
                roles.push((*role, self.role(entry)?));
            }
        }
        Ok(Colors::Duo { from_cover: fixed.is_none(), fixed: Duo { dark, mid, light }, roles })
    }

    fn shape(&mut self, file: &Section<'a>) -> Read<Shape> {
        let Some(section) = self.section(file, "shape", "[shape]")? else { return Ok(glass().shape) };
        self.check_keys(&section, SHAPE_KEYS)?;
        let number = |key, limits, default: fn(&Shape) -> f32| match section.get(key) {
            Some(entry) => self.number(entry, limits),
            None => Ok(default(&glass().shape)),
        };
        Ok(Shape {
            radius: number("radius", RADIUS, |shape| shape.radius)?,
            gap: number("gap", GAP, |shape| shape.gap)?,
            border: number("border", BORDER, |shape| shape.border)?,
        })
    }

    fn view(&mut self, file: &Section<'a>, name: &'static str, shape: Shape) -> Read<Option<View>> {
        let Some(section) = self.section(file, name, &format!("[{name}]"))? else { return Ok(None) };
        let background = match section.get("background") {
            Some(entry) => match find(self.string(entry)?) {
                Some(Wallpaper::Cover) => Background::Cover,
                Some(Wallpaper::Fluid) => Background::Fluid,
                Some(Wallpaper::Flood) if name != "main" => {
                    return Err(self.problem(entry.value_at(), format!("\"{FLOOD}\" is only for [main]")));
                }
                Some(Wallpaper::Flood) if !self.duo => return Err(self.needs_duo(entry.value_at(), FLOOD)),
                Some(Wallpaper::Flood) => Background::Flood,
                None => Background::Color(self.color(entry)?),
            },
            None => Background::Cover,
        };
        let mut walk = Walk {
            name,
            section: section.clone(),
            shape,
            is_flooded: background == Background::Flood,
            names: BTreeSet::new(),
            elements: Vec::new(),
            timeline_at: 0,
            groups: 0,
            drawn: BTreeSet::new(),
            large_sizes: Vec::new(),
        };
        let mut wide = self.drawing(&mut walk, &section, None, 0)?;
        self.check_required(&walk, &section, None, &wide, f32::INFINITY)?;
        let mut narrow = self.narrow(&mut walk)?;
        if name == "main" {
            default_clicks(&mut wide);
            narrow.iter_mut().for_each(|(_, drawing)| default_clicks(drawing));
        }

        for entry in section.entries().filter(|e| e.table().is_some() && !walk.drawn.contains(e.key)) {
            self.warn(entry.key_at, format!("nothing in {} draws \"{}\"", section.path, entry.key));
        }
        let own_keys = [GRID_KEYS, VIEW_KEYS].concat();
        for entry in section.entries().filter(|e| e.table().is_none()) {
            self.check_key(&section, entry, &own_keys)?;
        }
        Ok(Some(View { background, wide, narrow }))
    }

    fn narrow(&mut self, walk: &mut Walk<'a>) -> Read<Vec<(f32, Drawing)>> {
        let Some(list) = walk.section.get("narrow") else { return Ok(Vec::new()) };
        let path = format!("[[{}.narrow]]", walk.name);
        let not_a_list = |reader: &Self| reader.problem(list.key_at, format!("write \"narrow\" as {path}"));
        let items = list.value.get_ref().as_array().ok_or_else(|| not_a_list(self))?;
        if let Some(item) = items.get(MAX_NARROW) {
            let text = format!("{path} is there {} times, {MAX_NARROW} are allowed", items.len());
            return Err(self.problem(item.span().start, text));
        }
        let mut narrow: Vec<(f32, Drawing)> = Vec::new();
        for item in items.iter() {
            let table = item.get_ref().as_table().ok_or_else(|| not_a_list(self))?;
            let section = Section { path: path.clone(), table: Some(table), at: item.span().start };
            self.check_keys(&section, NARROW_KEYS)?;
            let entry = section
                .get("below")
                .ok_or_else(|| self.problem(section.at, format!("{path} needs a \"below\"")))?;
            let below = self.number(entry, 1.0..=10_000.0)?;
            if narrow.iter().any(|(other, _)| *other == below) {
                return Err(self.problem(entry.key_at, format!("there are two drawings below {below}")));
            }
            let wide = walk.section.clone();
            let drawing = self.drawing(walk, &wide, Some(&section), 0)?;
            self.check_required(walk, &wide, Some(&section), &drawing, below)?;
            narrow.push((below, drawing));
        }
        narrow.sort_by(|(a, _), (b, _)| a.total_cmp(b));
        Ok(narrow)
    }

    /// Without these a theme could lock the user out. The windows for this `drawing` are narrower than `below`.
    fn check_required(
        &self,
        walk: &Walk<'a>,
        section: &Section<'a>,
        narrow: Option<&Section<'a>>,
        drawing: &Drawing,
        below: f32,
    ) -> Read<()> {
        if walk.name != "main" {
            return Ok(());
        }
        type Test<'t> = &'t dyn Fn(&Piece) -> bool;
        let [(is_page, page), (has_play, play)] = room::needed(vec2(below, f32::INFINITY));
        let no_settings = if has(drawing, &|piece| piece.element == Element::Nav) {
            "no \"settings\", and its \"nav\" does not show them"
        } else {
            "neither \"nav\" nor \"settings\""
        };
        let required: [(&str, Test, Vec2); 3] = [
            ("no \"content\"", &is_page, page),
            ("no \"controls\" with a \"play\" button", &has_play, play),
            (no_settings, &|piece| piece.element == Element::Settings || piece.leads_to(NavPart::Settings), Vec2::ZERO),
        ];
        for (missing, test, _) in required {
            if !has(drawing, test) {
                let section = narrow.unwrap_or(section);
                let at = section.get("layout").map_or(section.at, |layout| layout.key_at);
                return Err(self.problem(at, format!("{} has {missing}", section.path)));
            }
        }
        let check = |drawing: &Drawing, is_scrolled: bool| {
            required.iter().try_for_each(|(_, test, least)| {
                let needs = Needs { test, least: *least, full: Vec2::INFINITY, is_scrolled, lowered_at: None };
                self.check_room(walk, section, narrow, drawing, &needs).map_err(|found| found.problem)
            })
        };
        check(drawing, false)?;
        if drawing.shrinks() { check(&drawing.fully_scrolled(), true) } else { Ok(()) }
    }

    /// One of the pieces must be where it can get the room that it needs.
    fn check_room(
        &self,
        walk: &Walk<'a>,
        section: &Section<'a>,
        narrow: Option<&Section<'a>>,
        drawing: &Drawing,
        needs: &Needs,
    ) -> Result<(), TooLittle> {
        let Needs { test, least, full, is_scrolled, .. } = *needs;
        let mut result = Ok(());
        for cell in drawing.cells.iter().filter(|cell| cell_has(cell, test)) {
            // [main] can have the key too, and there it means nothing.
            let has_both = is_scrolled && drawing.rows_scrolled.is_some();
            let own_lowered = if has_both { self.changed_at(section, &cell.rows)? } else { None };
            let lowered_at = own_lowered.or(needs.lowered_at);
            let most = |sizes: &[Size], own: &Range<usize>, gap: Length, full: f32| {
                let tracks: f32 = sizes[own.clone()].iter().map(|size| size.most(full)).sum();
                // Otherwise `inf * 0`.
                let gaps = if own.len() > 1 && tracks > 0.0 { gap.most(full) * (own.len() - 1) as f32 } else { 0.0 };
                (tracks + gaps).min(full)
            };
            let room = vec2(
                most(&drawing.columns, &cell.columns, drawing.column_gap, full.x),
                most(&drawing.rows, &cell.rows, drawing.row_gap, full.y),
            );
            let tracks = [("column", "columns", &cell.columns, room.x, least.x), ("row", "rows", &cell.rows, room.y, least.y)];
            let too_little = tracks.into_iter().find(|(.., room, least)| *room == 0.0 || room < least);
            let found = match (too_little, &cell.what) {
                (Some((kind, key, own, room, least)), what) => {
                    let own_entry = narrow.and_then(|narrow| narrow.get(key));
                    let lowered_at = lowered_at.filter(|_| kind == "row");
                    let at = match (own_entry.or_else(|| section.get(key)), narrow.and_then(|narrow| narrow.get("layout"))) {
                        (_, Some(layout)) if own_entry.is_none() => layout.key_at,
                        (Some(entry), _) => self.items(entry)?[own.start].value_at(),
                        (None, _) => section.at,
                    };
                    let at = lowered_at.unwrap_or(at);
                    let it = match what {
                        What::Piece(_) => "it".to_owned(),
                        What::Group(inner, _) => format!("the \"{}\" in it", name_of(inner, test).unwrap_or_default()),
                    };
                    let name = &cell.name;
                    let text = if room == 0.0 {
                        format!("\"{name}\" is in a {kind} of size 0, nobody could reach {it}")
                    } else {
                        let [room, least] = [room, least].map(|length| (length * 10.0).round());
                        let [room, least] = [room.min(least - 1.0), least].map(|tenths| tenths / 10.0);
                        format!("\"{name}\" is in a {kind} of at most {room} points, {it} needs {least}")
                    };
                    Err(TooLittle { is_at_rest: lowered_at.is_none(), problem: self.problem(at, text) })
                }
                (None, What::Group(inner, _)) => {
                    let table = walk.section.get(&cell.name).and_then(Entry::table);
                    let section = Section { path: String::new(), table, at: walk.section.at };
                    self.check_room(walk, &section, None, inner, &Needs { full: room, lowered_at, ..*needs })
                }
                (None, What::Piece(_)) => Ok(()),
            };
            let Err(found) = found else { return Ok(()) };
            result = match result {
                Err(first @ TooLittle { is_at_rest, .. }) if !is_at_rest || found.is_at_rest => Err(first),
                _ => Err(found),
            };
        }
        result
    }

    /// `section` holds the drawing; what `narrow` says goes first.
    fn drawing(
        &mut self,
        walk: &mut Walk<'a>,
        section: &Section<'a>,
        narrow: Option<&Section<'a>>,
        depth: usize,
    ) -> Read<Drawing> {
        if depth == 0 {
            walk.names.clear();
            walk.elements.clear();
            walk.groups = 0;
        }
        let layout = narrow
            .and_then(|narrow| narrow.get("layout"))
            .or_else(|| section.get("layout"))
            .ok_or_else(|| self.problem(section.at, format!("{} needs a \"layout\"", section.path)))?;
        let (width, height, areas) =
            parse_layout(self.string(layout)?).map_err(|text| self.problem(layout.key_at, text))?;
        let columns = self.tracks("columns", width, section, narrow, layout, &areas)?;
        let rows = self.tracks("rows", height, section, narrow, layout, &areas)?;
        let is_group_of_main = depth > 0 && walk.name == "main";
        let rows_scrolled = if is_group_of_main { self.rows_scrolled(section, &rows)? } else { None };
        let gap = Length::Points(if depth == 0 { walk.shape.gap } else { 0.0 });
        let [column_gap, row_gap] =
            ["column_gap", "row_gap"].map(|key| section.get(key).map_or(Ok(gap), |entry| self.length(entry)));
        let (padding, align, valign) = self.placement(section, Align::Start)?;
        let mut cells = Vec::with_capacity(areas.len());
        for (name, columns, rows) in areas {
            let at = self.word_at(layout, &name);
            let what = self.what(walk, &name, at, depth)?;
            cells.push(Cell { name, columns, rows, what });
        }
        let has = |element| walk.elements.contains(&element);
        if depth == 0 && has(Element::Timeline) && !has(Element::Levels) {
            return Err(self.problem(walk.timeline_at, "a \"timeline\" needs \"levels\" in the same drawing"));
        }
        self.check_fitted(walk, &cells, &columns, &rows)?;
        self.warn_of_shares(walk, depth, &cells, &columns, &rows);
        Ok(Drawing {
            columns,
            rows,
            rows_scrolled,
            column_gap: column_gap?,
            row_gap: row_gap?,
            padding,
            align,
            valign,
            cells,
            fitted: [None, None],
        })
    }

    fn tracks(
        &self,
        key: &str,
        count: usize,
        section: &Section<'a>,
        narrow: Option<&Section<'a>>,
        layout: Entry<'a>,
        areas: &[Area],
    ) -> Read<Vec<Size>> {
        let own = narrow.and_then(|narrow| narrow.get(key));
        let Some(entry) = own.or_else(|| section.get(key)) else { return Ok(vec![Size::Fr(1.0); count]) };
        // Sizes from the wide drawing were right there, so the narrow layout is what does not fit.
        let blame = |at| if narrow.is_some() && own.is_none() { layout.key_at } else { at };
        let items = self.items(entry)?;
        if items.len() != count {
            let text = format!("\"{key}\" has {} entries, the layout has {count} {key}", items.len());
            return Err(self.problem(blame(entry.key_at), text));
        }
        items
            .into_iter()
            .map(|item| match self.size(item)? {
                Size::AutoOf(name) if !areas.iter().any(|(area, ..)| *area == name) => {
                    let text = format!("\"auto({name})\" names nothing in this layout");
                    Err(self.problem(blame(item.value_at()), text))
                }
                size => Ok(size),
            })
            .collect()
    }

    fn rows_scrolled(&self, section: &Section<'a>, rows: &[Size]) -> Read<Option<Vec<Size>>> {
        let Some(entry) = rows_scrolled(section) else { return Ok(None) };
        if section.get("rows").is_none() {
            return Err(self.problem(entry.key_at, format!("\"{SCROLLED_KEY}\" needs \"rows\" in the same section")));
        }
        let items = self.items(entry)?;
        if items.len() != rows.len() {
            let text = format!("\"{SCROLLED_KEY}\" has {} entries, \"rows\" has {}", items.len(), rows.len());
            return Err(self.problem(entry.key_at, text));
        }
        let sizes = items.into_iter().zip(rows).enumerate().map(|(row, (item, rest))| {
            let size = self.size(item)?;
            if size == *rest || (size.is_of_window() && rest.is_of_window()) {
                return Ok(size);
            }
            let row = row + 1;
            let text = format!("\"{SCROLLED_KEY}\" changes row {row}, which needs a size in points, \"vw\" or \"vh\" in both lists");
            Err(self.problem(item.value_at(), text))
        });
        sizes.collect::<Read<_>>().map(Some)
    }

    /// The first entry of `rows_scrolled` that gives one of these rows another size than `rows`.
    fn changed_at(&self, section: &Section<'a>, own: &Range<usize>) -> Read<Option<usize>> {
        let (Some(rest), Some(scrolled)) = (section.get("rows"), rows_scrolled(section)) else { return Ok(None) };
        for (rest, scrolled) in self.items(rest)?.into_iter().zip(self.items(scrolled)?).take(own.end).skip(own.start) {
            if self.size(rest)? != self.size(scrolled)? {
                return Ok(Some(scrolled.value_at()));
            }
        }
        Ok(None)
    }

    /// `at` is where the layout says `name`, `depth` how many groups are around it.
    fn what(&mut self, walk: &mut Walk<'a>, name: &str, at: usize, depth: usize) -> Read<What> {
        let allowed = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_';
        if !name.starts_with(|c: char| c.is_ascii_lowercase()) || !name.chars().all(allowed) {
            let rule = "use small letters, digits, \"-\" and \"_\", with a letter first";
            return Err(self.problem(at, format!("\"{name}\" is not a name, {rule}")));
        }
        if [GRID_KEYS, STYLE_KEYS, TEXT_KEYS, &["narrow"]].concat().contains(&name) {
            return Err(self.problem(at, format!("\"{name}\" is a key, a group needs another name")));
        }
        if !walk.names.insert(name.to_owned()) {
            return Err(self.problem(at, format!("\"{name}\" is drawn twice")));
        }
        walk.drawn.insert(name.to_owned());

        let first = name.split('-').next().unwrap_or(name);
        if LATER_ELEMENTS.contains(&first) {
            return Err(self.later(at, first));
        }
        let path = format!("[{}.{name}]", walk.name);
        let section = self.section(&walk.section, name, &path)?;
        if let Some(element) = find::<Element>(first) {
            let has_place = match element {
                Element::Content | Element::Nav => walk.name == "main",
                Element::Relief | Element::Timeline | Element::Levels | Element::Tabs | Element::Close => walk.name == "detail",
                _ => true,
            };
            if !has_place {
                return Err(self.problem(at, format!("\"{name}\" has no place in {}", walk.section.path)));
            }
            let is_single = matches!(element, Element::Content | Element::Relief | Element::Timeline | Element::Levels);
            if is_single && walk.elements.contains(&element) {
                return Err(self.problem(at, format!("\"{name}\" is a second \"{first}\", one is allowed")));
            }
            if element == Element::Timeline {
                walk.timeline_at = at;
            }
            walk.elements.push(element);
            self.check_count(at, name, "element", walk.elements.len())?;
            let section = section.unwrap_or(Section { path, table: None, at });
            let piece = self.piece(element, &section, walk.shape, walk.is_flooded)?;
            self.check_large_text(walk, name, &section, &piece)?;
            return Ok(What::Piece(piece));
        }

        let similar = closest(first, words_of::<Element>())
            .map(|word| format!("did you mean \"{word}{}\"?", &name[first.len()..]));
        let Some(section) = section else {
            let text = similar.unwrap_or_else(|| format!("and there is no {path} with a \"layout\""));
            return Err(self.problem(at, format!("\"{name}\" is not an element, {text}")));
        };
        if section.get("layout").is_none() {
            let similar = similar.map(|text| format!(", {text}")).unwrap_or_default();
            let text = format!("{path} needs a \"layout\", because \"{name}\" is not an element{similar}");
            return Err(self.problem(section.at, text));
        }
        if depth == MAX_DEPTH {
            return Err(self.problem(at, format!("\"{name}\" is a group four deep, three are allowed")));
        }
        walk.groups += 1;
        self.check_count(at, name, "group", walk.groups)?;
        let mut known = [GRID_KEYS, STYLE_KEYS].concat();
        if walk.name == "main" && rows_scrolled(&section).is_some() {
            known.push(SCROLLED_KEY);
        }
        self.check_keys(&section, &known)?;
        let style = self.style(&section, None, walk.shape)?;
        let inner = self.drawing(walk, &section, None, depth + 1)?;
        Ok(What::Group(Box::new(inner), GroupStyle(style)))
    }

    fn check_count(&self, at: usize, name: &str, kind: &str, count: usize) -> Read<()> {
        if count <= MAX_CELLS {
            return Ok(());
        }
        Err(self.problem(at, format!("\"{name}\" is {kind} {count} of this drawing, {MAX_CELLS} are allowed")))
    }

    /// Sizes that are left out are `1fr`, and an `auto` track gives those all there is.
    fn warn_of_shares(&mut self, walk: &Walk<'a>, depth: usize, cells: &[Cell], columns: &[Size], rows: &[Size]) {
        for cell in cells {
            let What::Group(inner, _) = &cell.what else { continue };
            let Ok(Some(section)) = self.section(&walk.section, &cell.name, &format!("[{}.{}]", walk.name, cell.name)) else { continue };
            for (is_row, kind, key, sizes) in [(true, "row", "rows", rows), (false, "column", "columns", columns)] {
                let is_measured = sizes.iter().enumerate().any(|(track, size)| size.is_measured_by(track, &cell.name, cell.tracks(is_row)));
                if section.get(key).is_some() || !is_measured {
                    continue;
                }
                // In a group, a share would only move the question to the track around it.
                let is_alone = depth == 0 && sizes.len() == 1;
                let advice = if inner.can_be_auto(is_row) {
                    format!("write {key} = [{}]", vec!["\"auto\""; inner.tracks(is_row).len()].join(", "))
                } else if is_alone || has(inner, &|piece| piece.is_large(is_row) && (depth == 0 || piece.element == Element::Content)) {
                    format!("give the {kind} \"1fr\" instead")
                } else {
                    format!("give the {kind} a size in points instead, enough for all that is in the group")
                };
                let text = format!("{} has no \"{key}\", so it takes all the room of its \"auto\" {kind}; {advice}", section.path);
                self.warn(section.at, text);
            }
        }
    }

    /// An `auto` track is as large as what is in it, and a fitted text as large as its track.
    fn check_fitted(&self, walk: &Walk<'a>, cells: &[Cell], columns: &[Size], rows: &[Size]) -> Read<()> {
        let is_fitted = |cell: &&Cell| matches!(&cell.what, What::Piece(piece) if piece.style.size == Some(TextSize::Fit));
        for cell in cells.iter().filter(is_fitted) {
            for (kind, sizes, own) in [("column", columns, &cell.columns), ("row", rows, &cell.rows)] {
                if sizes.iter().enumerate().any(|(track, size)| size.is_measured_by(track, &cell.name, own)) {
                    let section = walk.section.get(&cell.name).and_then(Entry::table);
                    let entry = Section { path: String::new(), table: section, at: 0 }.get("size");
                    let text = format!("\"fit\" fills the area, so the {kind} of \"{}\" cannot be as large as the text", cell.name);
                    return Err(self.problem(entry.map_or(walk.section.at, Entry::value_at), text));
                }
            }
        }
        Ok(())
    }

    fn check_large_text(&self, walk: &mut Walk<'a>, name: &str, section: &Section<'a>, piece: &Piece) -> Read<()> {
        let Some(entry) = section.get("size") else { return Ok(()) };
        let size = match piece.style.size {
            Some(TextSize::Points(points)) if points > LARGE_TEXT => LargeSize::Points(points, piece.font()),
            Some(TextSize::Fit) => LargeSize::Fit(name.to_owned()),
            _ => return Ok(()),
        };
        if walk.large_sizes.contains(&size) {
            return Ok(());
        }
        walk.large_sizes.push(size);
        if walk.large_sizes.len() <= MAX_LARGE_SIZES {
            return Ok(());
        }
        let text = format!("\"size\" is the third pair of font and size above {LARGE_TEXT} in this view, two are allowed");
        Err(self.problem(entry.value_at(), text))
    }
}

/// The key of a group. A section of this name can only be an area in the wrong place.
fn rows_scrolled<'a>(section: &Section<'a>) -> Option<Entry<'a>> {
    section.get(SCROLLED_KEY).filter(|entry| entry.table().is_none())
}

/// The room that one of the pieces that pass the `test` needs, in an area that is never larger than `full`.
#[derive(Clone, Copy)]
struct Needs<'t> {
    test: &'t dyn Fn(&Piece) -> bool,
    least: Vec2,
    full: Vec2,
    is_scrolled: bool,
    /// The entry of `rows_scrolled` that made a row around this so low.
    lowered_at: Option<usize>,
}

struct TooLittle {
    /// Not because of `rows_scrolled`.
    is_at_rest: bool,
    problem: Problem,
}

impl From<Problem> for TooLittle {
    fn from(problem: Problem) -> Self {
        Self { is_at_rest: true, problem }
    }
}

pub fn has(drawing: &Drawing, test: &dyn Fn(&Piece) -> bool) -> bool {
    drawing.cells.iter().any(|cell| cell_has(cell, test))
}

pub fn cell_has(cell: &Cell, test: &dyn Fn(&Piece) -> bool) -> bool {
    match &cell.what {
        What::Group(inner, _) => has(inner, test),
        What::Piece(piece) => test(piece),
    }
}

fn name_of<'d>(drawing: &'d Drawing, test: &dyn Fn(&Piece) -> bool) -> Option<&'d str> {
    drawing.cells.iter().find_map(|cell| match &cell.what {
        What::Group(inner, _) => name_of(inner, test),
        What::Piece(piece) => test(piece).then_some(cell.name.as_str()),
    })
}

/// A click on a free spot of the player, or on a cover, opens the detail view if the file does not say otherwise.
fn default_clicks(drawing: &mut Drawing) {
    for cell in &mut drawing.cells {
        match &mut cell.what {
            What::Group(inner, GroupStyle(style)) if style.click.is_none() => {
                if has(inner, &|piece| piece.element == Element::Controls) {
                    style.click = Some(Click::Detail);
                } else {
                    default_clicks(inner);
                }
            }
            What::Piece(piece) if piece.element == Element::Cover => {
                piece.style.click.get_or_insert(Click::Detail);
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use eframe::egui::{pos2, vec2, Rect, Vec2};

    use super::super::files::{MAX_FILES, MAX_NAME};
    use super::super::layout::{arrange, Align, Cell, Length, Size, What, MAX_TRACKS, MOST_FR, MOST_POINTS, MOST_SHARE};
    use super::super::reader::MAX_NESTING;
    use super::super::{fonts, old};
    use super::super::parts::{
        Button, Click, ColorName, ControlsStyle, Drag, Element, Follow, Font, LyricsStyle, NavPart, NavStyle, Note, Options, Piece, Role, Rows, SeekStyle, Style, TabsStyle, TextSize,
        DEFAULT_BUTTONS, DEFAULT_NOTES, DEFAULT_SHOW, NAME_SIZE, PLAYHEAD_SHARES, TEXT_SIZE,
    };
    use super::*;

    const GLASS: &str = include_str!("glass.toml");

    /// The smallest file that is accepted. What a test adds starts in line 10, inside `[main]`.
    const SMALL: &str = r#"format = 2
name = "Small"

[main]
layout = """
content
controls
settings
"""
"#;

    fn small(more: &str) -> Result<Design, Problem> {
        read(&format!("{SMALL}{more}"))
    }

    #[track_caller]
    fn accepted(more: &str) -> Design {
        small(more).unwrap_or_else(|problem| panic!("{problem}"))
    }

    #[track_caller]
    fn refused(text: &str) -> String {
        read(text).expect_err("this file should be refused").to_string()
    }

    #[track_caller]
    fn small_refused(more: &str) -> String {
        refused(&format!("{SMALL}{more}"))
    }

    fn warnings(design: &Design) -> Vec<String> {
        design.warnings.iter().map(Problem::to_string).collect()
    }

    fn cell<'a>(drawing: &'a Drawing, name: &str) -> Option<&'a Cell> {
        drawing.cells.iter().find_map(|cell| match &cell.what {
            _ if cell.name == name => Some(cell),
            What::Group(inner, _) => self::cell(inner, name),
            What::Piece(_) => None,
        })
    }

    #[track_caller]
    fn piece<'a>(drawing: &'a Drawing, name: &str) -> &'a Piece {
        match &cell(drawing, name).expect(name).what {
            What::Piece(piece) => piece,
            What::Group(..) => panic!("{name} is a group"),
        }
    }

    #[track_caller]
    fn group<'a>(drawing: &'a Drawing, name: &str) -> (&'a Drawing, &'a Style) {
        match &cell(drawing, name).expect(name).what {
            What::Group(inner, style) => (inner, &style.0),
            What::Piece(_) => panic!("{name} is an element"),
        }
    }

    fn names(drawing: &Drawing) -> Vec<&str> {
        drawing.cells.iter().map(|cell| cell.name.as_str()).collect()
    }

    /// Elements as large as they are today: `open` is how far the library is folded out.
    fn place(view: &View, w: f32, h: f32, open: f32, queue: bool) -> BTreeMap<String, Rect> {
        let window = vec2(w, h);
        let mut measure = |cell: &Cell, room: Vec2| match &cell.what {
            What::Piece(Piece { element: Element::Nav, .. }) => vec2(72.0 + 164.0 * open, 0.0),
            What::Piece(Piece { element: Element::Queue, .. }) => vec2(if queue { 330.0 } else { 0.0 }, 0.0),
            What::Piece(Piece { options: Options::Cover { size, .. }, .. }) => {
                let side = room.min_elem();
                Vec2::splat(size.fixed(side, window).expect("a cover has a size").min(side))
            }
            _ => vec2(50.0, 18.0),
        };
        arrange(view.drawing(w), Rect::from_min_size(pos2(0.0, 0.0), window), window, &mut measure)
            .into_iter()
            .map(|placed| (placed.cell.name.clone(), placed.rect))
            .collect()
    }

    fn near(a: Rect, b: Rect, limit: f32) -> bool {
        (a.min - b.min).abs().max_elem() <= limit && (a.max - b.max).abs().max_elem() <= limit
    }

    #[test]
    fn flood_has_its_own_detail_view() {
        for width in [1440.0, 700.0, 480.0] {
            let drawing = flood().detail.drawing(width);
            for element in [Element::Relief, Element::Timeline, Element::Levels, Element::Close, Element::Controls] {
                assert!(has(drawing, &|piece| piece.element == element), "{element:?} at {width}");
            }
        }
        assert_eq!(warnings(flood()), Vec::<String>::new());
    }

    #[test]
    fn everything_in_floods_detail_view_has_room() {
        for (w, h) in [(480.0, 300.0), (639.0, 300.0), (640.0, 300.0), (640.0, 400.0), (700.0, 500.0), (899.0, 600.0), (900.0, 600.0), (960.0, 600.0), (1440.0, 900.0), (1920.0, 1080.0), (3840.0, 2160.0)] {
            let window = Rect::from_min_size(pos2(0.0, 0.0), vec2(w, h));
            for (name, rect) in place(&flood().detail, w, h, 0.0, false) {
                assert!(rect.width() >= 1.0 && rect.height() >= 1.0, "{w} × {h}: {name} is {rect:?}");
                assert!(window.expand(0.01).contains_rect(rect), "{w} × {h}: {name} is {rect:?}");
            }
        }
    }

    #[track_caller]
    fn compare(now: &BTreeMap<String, Rect>, before: &[(&str, Rect)], at: &str) {
        for (name, rect) in before {
            let now = now.get(*name).unwrap_or_else(|| panic!("{at}: {name} is missing"));
            assert!(near(*now, *rect, 0.01), "{at} {name}: {now:?}, was {rect:?}");
        }
    }

    const WINDOWS: [(f32, f32); 4] = [(960.0, 600.0), (1080.0, 720.0), (1440.0, 900.0), (1920.0, 1080.0)];

    /// Glass's cards, 12 points from each other and from the edges: a header 44 high, a player bar 88 high,
    /// and between them the library, 72 to 236 wide, the page and the queue panel, 330 wide.
    fn before(w: f32, h: f32, open: f32, queue: bool) -> [(&'static str, Rect); 5] {
        let g = 12.0;
        let header = Rect::from_min_max(pos2(g, g), pos2(w - g, g + 44.0));
        let bar = Rect::from_min_max(pos2(g, h - g - 88.0), pos2(w - g, h - g));
        let mut body = Rect::from_min_max(pos2(g, header.bottom() + g), pos2(w - g, bar.top() - g));
        let nav = Rect::from_min_size(body.min, vec2(72.0 + 164.0 * open, body.height()));
        body.min.x = nav.right() + g;
        let panel = Rect::from_min_max(pos2(body.right() - if queue { 330.0 } else { 0.0 }, body.top()), body.max);
        if queue {
            body.max.x = panel.left() - g;
        }
        [("top", header), ("nav", nav), ("content", body), ("queue", panel), ("bar", bar)]
    }

    #[test]
    fn glass_puts_everything_where_it_was() {
        for (w, h) in WINDOWS {
            for open in [0.0, 0.5, 1.0] {
                for queue in [false, true] {
                    let now = place(&glass().main, w, h, open, queue);
                    for (name, rect) in before(w, h, open, queue) {
                        match now.get(name) {
                            Some(r) => assert!(near(*r, rect, 0.01), "{w}×{h} {name}: {r:?}, was {rect:?}"),
                            None => assert!(name == "queue" && !queue, "{name} is missing"),
                        }
                    }
                    assert_eq!(now.contains_key("queue"), queue);
                }
            }
        }
    }

    #[test]
    fn the_buttons_in_the_header_stay_where_they_were() {
        for (w, h) in WINDOWS {
            let header = before(w, h, 0.0, false)[0].1;
            let size = vec2(44.0, 44.0);
            let home = Rect::from_min_size(header.left_top(), size);
            let settings = Rect::from_min_size(pos2(header.right() - size.x, header.top()), size);
            let width = (header.width() * 0.42).clamp(300.0, 520.0);
            let search = Rect::from_center_size(header.center(), vec2(width, header.height()));

            let main = place(&glass().main, w, h, 0.0, false);
            compare(&main, &[("search", search), ("settings", settings)], &format!("{w}×{h}"));
            assert_eq!(main.get("home"), None);
            let detail = place(&glass().detail, w, h, 0.0, false);
            compare(&detail, &[("home", home), ("search", search), ("settings", settings)], &format!("{w}×{h}"));
        }
    }

    /// The bar inside its padding of 18 and 10 points: a middle of 42 %, between 280 and 560 wide, with 16
    /// points to the song on its left and the buttons on its right. In the middle of its height lie the
    /// transport buttons, 42 high, and 2 points below them the seek bar, 20 high.
    fn player_bar_before(w: f32, h: f32) -> [(&'static str, Rect); 5] {
        let area = before(w, h, 0.0, false)[4].1.shrink2(vec2(18.0, 10.0));
        let h = area.height();
        let mid_w = (area.width() * 0.42).clamp(280.0, 560.0);
        let mid_rect = Rect::from_center_size(area.center(), vec2(mid_w, h));
        let left_rect = Rect::from_min_max(area.min, pos2(mid_rect.left() - 16.0, area.bottom()));
        let right_rect = Rect::from_min_max(pos2(mid_rect.right() + 16.0, area.top()), area.max);
        let block = 42.0 + 2.0 + 20.0;
        let top = mid_rect.top() + ((h - block) * 0.5).max(0.0);
        let controls = Rect::from_min_size(pos2(mid_rect.left(), top), vec2(mid_w, 42.0));
        let seek = Rect::from_min_size(pos2(mid_rect.left(), controls.bottom() + 2.0), vec2(mid_w, 20.0));
        [
            ("song", left_rect),
            ("transport", mid_rect),
            ("controls-side", right_rect),
            ("controls", controls),
            ("seek", seek),
        ]
    }

    #[test]
    fn the_player_bar_keeps_its_three_columns() {
        for (w, h) in WINDOWS {
            for view in [&glass().main, &glass().detail] {
                compare(&place(view, w, h, 0.0, false), &player_bar_before(w, h), &format!("{w}×{h}"));
            }
        }
    }

    /// The card inside its padding of 26 and 18 points, below a row 51 high with the tabs. The cover is a square
    /// in the left half, 20 points from its sides, at most 620, with 110 points of the height left for the
    /// rest: 16 between it and the words, 76 for the words, and the padding around them. The lyrics start
    /// 20 points into the right half.
    fn now_playing_before(w: f32, h: f32) -> [(&'static str, Rect); 3] {
        let [(_, header), .., (_, bar)] = before(w, h, 0.0, false);
        let card = Rect::from_min_max(pos2(12.0, header.bottom() + 12.0), pos2(w - 12.0, bar.top() - 12.0));
        let mut area = card.shrink2(vec2(8.0 + 18.0, 18.0));
        // The tabs, and the room below them.
        area.min.y += 38.0 + 13.0;

        let left_w = area.width() * 0.5;
        let size = (left_w - 40.0).min(area.height() - 110.0).min(620.0);
        let block_h = size + 96.0;
        let top = area.top() + ((area.height() - block_h) * 0.5).max(0.0);
        let cover_rect = Rect::from_min_size(pos2(area.left() + (left_w - size) * 0.5, top), vec2(size, size));
        let text_rect = Rect::from_min_size(pos2(cover_rect.left(), cover_rect.bottom() + 16.0), vec2(size, 76.0));
        let right = Rect::from_min_max(pos2(area.left() + left_w + 20.0, area.top()), area.max);
        [("cover-large", cover_rect), ("words-large", text_rect), ("lyrics", right)]
    }

    #[test]
    fn the_large_cover_stays_where_it_was() {
        for (w, h) in WINDOWS {
            compare(&place(&glass().detail, w, h, 0.0, false), &now_playing_before(w, h), &format!("{w}×{h}"));
        }
    }

    #[test]
    fn glass_has_no_warnings() {
        assert_eq!(warnings(glass()), Vec::<String>::new());
    }

    #[test]
    fn glass_is_read_as_it_is_written() {
        let glass = glass();
        assert_eq!((glass.name.as_str(), glass.author.as_str()), ("Glass", "oxytide"));
        assert_eq!(glass.description, "Dark glass over the blurred cover.");
        assert_eq!(glass.colors, Colors::Glass { from_cover: true, fixed: None });
        assert_eq!(glass.shape, Shape { radius: 16.0, gap: 12.0, border: 1.0 });
        assert_eq!([glass.main.background, glass.detail.background], [Background::Cover; 2]);

        let role = |role| Some(ColorRef { base: ColorName::Role(role), opacity: 1.0 });
        let main = &glass.main.wide;
        let (bar, style) = group(main, "bar");
        assert_eq!((bar.column_gap, bar.row_gap), (Length::Points(16.0), Length::Points(0.0)));
        assert_eq!(bar.padding, [10.0, 18.0, 10.0, 18.0].map(Length::Points));
        assert_eq!(style.padding, bar.padding);
        assert_eq!((style.background, style.radius, style.border), (role(Role::Panel), Some(16.0), Some(1.0)));
        assert_eq!(style.click, Some(Click::Detail));
        assert_eq!(group(main, "words").0.valign, Align::Start);
        assert_eq!(group(main, "transport").0.valign, Align::Center);
        assert_eq!(group(main, "top").1.radius, None);

        let cover = piece(main, "cover");
        assert_eq!(cover.options, Options::Cover { size: Size::Fixed(Length::Points(56.0)), effects: false });
        assert_eq!((cover.style.radius, cover.style.border), (Some(8.0), None));
        let status = piece(main, "status");
        assert_eq!(status.options, Options::Status(vec![Note::Rate, Note::Crossfade, Note::Jam]));
        assert_eq!((status.style.size, status.style.color), (Some(TextSize::Points(10.5)), role(Role::Accent)));
        assert_eq!((status.style.align, status.style.valign), (Align::Start, Align::Center));
        assert_eq!(piece(main, "title").style.font, Some(Font::Strong));
        let side = piece(main, "controls-side");
        let buttons = vec![Button::Like, Button::Volume, Button::Queue];
        assert_eq!(side.options, Options::Controls { buttons, style: ControlsStyle::Round });
        assert_eq!((side.element, side.style.align), (Element::Controls, Align::End));

        let detail = &glass.detail.wide;
        assert_eq!(group(detail, "card").1.background, role(Role::PanelClear));
        let size = Size::Fixed(Length::Points(620.0));
        assert_eq!(piece(detail, "cover-large").options, Options::Cover { size, effects: true });
    }

    #[test]
    fn the_player_bar_is_the_same_in_both_views() {
        let file: toml::Table = toml::from_str(GLASS).unwrap();
        let parts = [
            "bar", "song", "cover", "words", "title", "artist", "status", "transport", "controls", "controls-side",
        ];
        for part in parts {
            assert!(file["main"][part].is_table(), "{part}");
            assert_eq!(file["main"][part], file["detail"][part], "{part}");
        }
    }

    #[test]
    fn a_typo_names_the_line_and_the_right_word() {
        let text = format!("{}{}", "\n".repeat(17), SMALL.replace("content\n", "content\ntitel\n"));
        assert_eq!(refused(&text), "line 24: \"titel\" is not an element, did you mean \"title\"?");

        let text = GLASS.replacen("title-large\nartist", "titel-large\nartist", 1);
        let line = 1 + text.lines().position(|line| line == "titel-large").unwrap();
        let problem = format!("line {line}: \"titel-large\" is not an element, did you mean \"title-large\"?");
        assert_eq!(refused(&text), problem);

        assert_eq!(
            refused(&SMALL.replace("settings", "sidebar")),
            "line 8: \"sidebar\" is not an element, and there is no [main.sidebar] with a \"layout\""
        );
    }

    #[test]
    fn a_group_without_a_layout_says_so() {
        let with = |name: &str| {
            refused(&format!("{}[main.{name}]\nbackground = \"panel\"", SMALL.replace("settings", name)))
        };
        let problem = |name: &str| format!("line 10: [main.{name}] needs a \"layout\", because \"{name}\" is not an element");
        assert_eq!(with("sidebar"), problem("sidebar"));
        assert_eq!(with("titel"), format!("{}, did you mean \"title\"?", problem("titel")));
        assert_eq!(with("bar"), format!("{}, did you mean \"nav\"?", problem("bar")));
    }

    #[test]
    fn a_missing_play_button_is_refused() {
        let problem = "[main] has no \"controls\" with a \"play\" button";
        assert_eq!(refused(&SMALL.replace("controls\n", "")), format!("line 5: {problem}"));
        assert_eq!(small_refused("[main.controls]\nbuttons = [\"next\"]"), format!("line 5: {problem}"));
        accepted("[main.controls]\nbuttons = [\"play\"]");

        let narrow = "[[main.narrow]]\nbelow = 900\nlayout = \"content settings\"";
        assert_eq!(small_refused(narrow), format!("line 12: [{problem}").replace("[main]", "[main.narrow]]"));
        accepted("[[main.narrow]]\nbelow = 900\nlayout = \"content settings bar\"\n[main.bar]\nlayout = \"controls\"");
    }

    #[test]
    fn settings_must_be_reachable() {
        let problem = "[main] has neither \"nav\" nor \"settings\"";
        assert_eq!(refused(&SMALL.replace("settings\n", "")), format!("line 5: {problem}"));
        read(&SMALL.replace("settings", "nav")).unwrap();
        let narrow = "[[main.narrow]]\nbelow = 900\nlayout = \"content controls\"";
        assert_eq!(small_refused(narrow), format!("line 12: [{problem}").replace("[main]", "[main.narrow]]"));
    }

    #[test]
    fn what_a_theme_needs_must_have_room() {
        let rows = |rows: &str| refused(&format!("{SMALL}rows = [{rows}]"));
        assert_eq!(rows("\"0\", \"60\", \"44\""), "line 10: \"content\" is in a row of size 0, nobody could reach it");
        assert_eq!(rows("\"1fr\",\n0,\n\"44\""), "line 11: \"controls\" is in a row of size 0, nobody could reach it");
        for zero in ["\"0%\"", "\"0vh\"", "0.0", "\"clamp(0, 50%, 0)\"", "\"clamp(0, 0, 90)\""] {
            assert_eq!(rows(&format!("\"1fr\", \"60\", {zero}")), "line 10: \"settings\" is in a row of size 0, nobody could reach it", "{zero}");
        }
        accepted("rows = [\"1fr\", \"auto\", \"clamp(10, 0, 90)\"]");
        assert_eq!(refused(&format!("{SMALL}columns = [\"0vw\"]")), "line 10: \"content\" is in a column of size 0, nobody could reach it");

        let bar = |more: &str| refused(&format!("{}{more}", SMALL.replace("controls", "bar")));
        assert_eq!(
            bar("rows = [\"1fr\", 0, 44]\n[main.bar]\nlayout = \"controls\""),
            "line 10: \"bar\" is in a row of size 0, nobody could reach the \"controls\" in it"
        );
        assert_eq!(
            bar("[main.bar]\nlayout = \"title controls\"\ncolumns = [\"1fr\", 0]"),
            "line 12: \"controls\" is in a column of size 0, nobody could reach it"
        );

        let both = |more: &str| format!("{}{more}", SMALL.replace("settings", "settings\nsettings-2"));
        read(&both("rows = [\"1fr\", 60, 0, 44]")).unwrap();
        assert_eq!(refused(&both("rows = [\"1fr\", 60, 0, 0]")), "line 11: \"settings\" is in a row of size 0, nobody could reach it");
        read(&SMALL.replace("settings", ".\nsettings").replace("controls", "controls\ncontrols")).unwrap();
        accepted("[detail]\nlayout = \"controls\"\nrows = [0]");
    }

    #[test]
    fn the_page_and_play_must_be_able_to_get_enough_room() {
        let rows = |rows: &str| format!("rows = [{rows}]");
        let page = |size: &str| format!("line 10: \"content\" is in a row of at most {size} points, it needs 240");
        for (size, most) in [("40", "40"), ("\"clamp(0, 50%, 200)\"", "200"), ("\"clamp(9, 99, 200)\"", "99")] {
            assert_eq!(small_refused(&rows(&format!("{size}, 60, 44"))), page(most), "{size}");
        }
        for size in ["240", "\"1vh\"", "\"50%\"", "\"clamp(240, 5, 300)\"", "\"clamp(0, 50%, 240)\"", "\"auto\""] {
            accepted(&rows(&format!("{size}, 30, 1")));
        }
        assert_eq!(small_refused(&rows("\"1fr\",\n29, 44")), "line 11: \"controls\" is in a row of at most 29 points, it needs 30");
        assert_eq!(small_refused("columns = [239]"), "line 10: \"content\" is in a column of at most 239 points, it needs 240");
        for (size, most) in [("239.44", "239.4"), ("239.98", "239.9")] {
            assert_eq!(small_refused(&rows(&format!("{size}, 60, 44"))), page(most), "{size}");
        }
        let play = format!("{}rows = [\"1fr\", 88, 44]\n[main.bar]\nlayout = \"controls\"\nrows = [\"30%\"]", SMALL.replace("controls\n", "bar\n"));
        assert_eq!(refused(&play), "line 13: \"controls\" is in a row of at most 26.4 points, it needs 30");

        let two_rows = SMALL.replace("content\n", "content\ncontent\n");
        read(&format!("{two_rows}rows = [114, 114, 60, 44]\nrow_gap = 12")).unwrap();
        assert_eq!(
            refused(&format!("{two_rows}rows = [114, 114, 60, 44]\nrow_gap = 11")),
            "line 11: \"content\" is in a row of at most 239 points, it needs 240"
        );

        let groups = |outer: &str, inner: &str| {
            let text = SMALL.replace("content\n", "body\n");
            format!("{text}rows = [{outer}, 60, 44]\n[main.body]\nlayout = \"content\"\nrows = [{inner}]")
        };
        read(&groups("480", "\"50%\"")).unwrap();
        assert_eq!(refused(&groups("239", "\"1fr\"")), "line 10: \"body\" is in a row of at most 239 points, the \"content\" in it needs 240");
        assert_eq!(refused(&groups("400", "\"50%\"")), "line 13: \"content\" is in a row of at most 200 points, it needs 240");
        accepted("[detail]\nlayout = \"controls\"\nrows = [9]");
    }

    #[test]
    fn a_narrow_drawing_needs_less_width_for_the_page() {
        let narrow = |width: u32| format!("[[main.narrow]]\nbelow = 300\ncolumns = [{width}]");
        accepted(&narrow(150));
        assert_eq!(small_refused(&narrow(149)), "line 12: \"content\" is in a column of at most 149 points, it needs 150");
    }

    #[test]
    fn a_narrow_drawing_must_give_them_room_too() {
        let own = "[[main.narrow]]\nbelow = 900\nrows = [\"1fr\", \"60\", \"0\"]";
        assert_eq!(small_refused(own), "line 12: \"settings\" is in a row of size 0, nobody could reach it");
        let wide = format!("{}rows = [\"1fr\", \"0\", \"44\", 60]\n", SMALL.replace("content\n", "content\ntitle\n"));
        read(&wide).unwrap();
        let layout = "[[main.narrow]]\nbelow = 900\nlayout = \"\"\"\ncontent\nsettings\ntitle\ncontrols\n\"\"\"";
        assert_eq!(refused(&format!("{wide}{layout}")), "line 14: \"settings\" is in a row of size 0, nobody could reach it");
    }

    #[test]
    fn a_view_needs_the_page() {
        assert_eq!(refused(&SMALL.replace("content\n", "")), "line 5: [main] has no \"content\"");
        assert_eq!(refused("format = 2\nname = \"x\"\n[main]\npadding = 3"), "line 3: [main] needs a \"layout\"");
        accepted("[detail]\nlayout = \"title\"");
    }

    #[test]
    fn unknown_keys_are_warnings() {
        let design = accepted(
            "paddding = 3\nradius = 4\n[main.controls]\ncolour = \"text\"\nfont = \"text\"\nwobble = 1\n\
             [main.settings]\nborder = 2\n[shape]\ngap = 3\nblur = 1\n[colors]\nhue = 3\n[motion]\nspeed = 1\n[fonts]\n[extra]\n",
        );
        assert_eq!(
            warnings(&design),
            [
                "line 10: \"paddding\" is not a key of [main], did you mean \"padding\"?",
                "line 11: \"radius\" does nothing in [main]",
                "line 13: \"colour\" is not a key of [main.controls], did you mean \"color\"?",
                "line 14: \"font\" does nothing in [main.controls]",
                "line 15: \"wobble\" is not a key of [main.controls]",
                "line 17: \"border\" does nothing without a \"background\"",
                "line 20: \"blur\" is not a key of [shape]",
                "line 22: \"hue\" is not a key of [colors]",
                "line 24: \"speed\" is not a key of [motion]",
                "line 26: \"extra\" is not a key of a theme",
            ]
        );
        assert_eq!(design.shape, Shape { gap: 3.0, ..glass().shape });
        assert_eq!(piece(&design.main.wide, "settings").style.border, None);
    }

    #[test]
    fn a_section_in_the_wrong_place_is_shown_the_right_one() {
        let group = "[main]\nlayout = \"\"\"\ncontent\nbar\n\"\"\"\n[main.bar]\nlayout = \"controls settings\"\nrows = [30]\n";
        let found = |more: &str| warnings(&read(&format!("format = 2\nname = \"x\"\n{group}{more}")).unwrap());
        for (section, warning) in [
            ("[main.bar.title]", "\"title\" is not a key of [main.bar], write it as [main.title]"),
            ("[main.bar.inner]", "\"inner\" is not a key of [main.bar], write it as [main.inner]"),
            ("[main.controls.rows]", "\"rows\" does nothing in [main.controls]"),
            ("[main.bar.narrow]", "\"narrow\" is not a key of [main.bar]"),
            ("[main.controls.time]", "\"time\" is not a key of [main.controls], write it as [main.time]"),
            ("[color]", "\"color\" is not a key of a theme, did you mean \"colors\"?"),
            ("[font]", "\"font\" is not a key of a theme, did you mean \"fonts\"?"),
            ("[colours]", "\"colours\" is not a key of a theme, did you mean \"colors\"?"),
            ("[columns]", "\"columns\" does nothing in a theme"),
            ("[colors.title]", "\"title\" is not a key of [colors]"),
        ] {
            assert_eq!(found(section), [format!("line 11: {warning}")]);
        }
        assert_eq!(found("title.size = 20"), ["line 11: \"title\" is not a key of [main.bar], write it as [main.title]"]);
        assert_eq!(warnings(&read("format = 2\nname = \"x\"\ncolor = \"#ffffff\"").unwrap()), ["line 3: \"color\" does nothing in a theme"]);
        let narrow = "[[main.narrow]]\nbelow = 900\n[main.narrow.title]\nsize = 9";
        assert_eq!(found(narrow), ["line 13: \"title\" is not a key of [[main.narrow]], write it as [main.title]"]);
    }

    #[test]
    fn fonts_are_files_or_the_default() {
        let design = accepted(
            "[fonts]\ntext = { family = \"Hack.ttf\" }\nstrong = { family = \"Bold Face.OTF\", weight = 700 }\n",
        );
        let file = |name: &str, weight| FontChoice { family: Family::File(name.into()), weight };
        let fonts = Fonts { text: file("Hack.ttf", 400), strong: file("Bold Face.OTF", 700), ..Fonts::default() };
        assert_eq!(design.fonts, fonts);
        assert!(design.warnings.is_empty());
        for nothing in ["", "[fonts]", "[fonts.text]\nfamily = \"Default\""] {
            let design = accepted(nothing);
            assert_eq!(design.fonts, glass().fonts);
            assert!(!design.fonts.has_files() && design.warnings.is_empty());
        }

        let mixed = accepted("[fonts]\ndisplay = { family = \"Unbounded\", weight = 900 }\ntxt = 3\n[fonts.text]\nfamily = \"a.ttf\"\nsize = 3");
        assert_eq!(mixed.fonts.display, FontChoice { family: Family::Shipped("Unbounded-Bold"), weight: 900 });
        assert_eq!(mixed.fonts.file_names().into_iter().collect::<Vec<_>>(), ["a.ttf"]);
        assert_eq!(
            warnings(&mixed),
            [
                "line 12: \"txt\" is not a key of [fonts], did you mean \"text\"?",
                "line 15: \"size\" does nothing in [fonts.text]",
            ]
        );
    }

    #[test]
    fn a_font_that_cannot_be_one_is_refused() {
        for (font, problem) in [
            ("\"Hack.ttf\"", "write \"text\" like { family = \"Default\", weight = 400 }"),
            ("{ weight = 400 }", "write \"text\" like { family = \"Default\", weight = 400 }"),
            ("{ family = 3 }", "\"family\" must be text in quotes"),
            ("{ family = \"a.ttf\", weight = 0 }", "\"weight\" must be a number from 1 to 1000"),
            ("{ family = \"a.ttf\", weight = \"bold\" }", "\"weight\" must be a number from 1 to 1000"),
        ] {
            assert_eq!(small_refused(&format!("[fonts]\ntext = {font}")), format!("line 11: {problem}"));
        }
        for name in ["../a.ttf", "/etc/a.ttf", "C:a.ttf", ".a.ttf", "Arial", ""] {
            let problem = format!("line 13: \"{name}\" is not a font, use \"Default\", \"Onest\", \"Unbounded\" or the name of a .ttf or .otf file in the themes folder");
            assert_eq!(small_refused(&format!("\n[fonts]\n[fonts.strong]\nfamily = \"{name}\"")), problem);
        }
        assert_eq!(small_refused("[[fonts]]"), "line 10: \"fonts\" must be a section");
    }

    #[test]
    fn a_section_that_two_drawings_share_warns_once() {
        let narrow = "[[main.narrow]]\nbelow = 900\nlayout = \"settings content controls\"\n";
        let design = accepted(&format!("{narrow}[main.settings]\nwobble = 1"));
        assert_eq!(warnings(&design), ["line 14: \"wobble\" is not a key of [main.settings]"]);
    }

    #[test]
    fn a_ninth_narrow_drawing_is_refused() {
        let narrow = |count: usize, rest: &str| -> String {
            (1..=count).map(|i| format!("[[main.narrow]]\nbelow = {}{rest}\n", i * 100)).collect()
        };
        assert_eq!(accepted(&narrow(8, "")).main.narrow.len(), 8);
        let problem = "[[main.narrow]] is there 9 times, 8 are allowed";
        assert_eq!(small_refused(&narrow(9, "")), format!("line 26: {problem}"));
        assert_eq!(small_refused(&narrow(9, "\nlayout = 3")), format!("line 34: {problem}"));
        assert_eq!(small_refused("narrow = [1, 2, 3, 4, 5, 6, 7, 8, 9]"), format!("line 10: {problem}"));
    }

    #[test]
    fn warnings_do_not_pile_up() {
        let narrow: String = (1..=8).map(|i| format!("[[main.narrow]]\nbelow = {}\n", i * 100)).collect();
        let keys: String = (0..500).map(|i| format!("wobble{i} = 1\n")).collect();
        assert_eq!(accepted(&format!("{narrow}[main.settings]\n{keys}")).warnings.len(), 500);
    }

    #[test]
    fn sections_nobody_draws_are_warnings() {
        let design = accepted("[main.title]\nsize = 3\n[main.foot]\nlayout = \"oops\"\n[detail]\nlayout = \"close\"\n[detail.tabs]");
        assert_eq!(
            warnings(&design),
            [
                "line 10: nothing in [main] draws \"title\"",
                "line 12: nothing in [main] draws \"foot\"",
                "line 16: nothing in [detail] draws \"tabs\"",
            ]
        );
        let narrow = "[[main.narrow]]\nbelow = 900\nlayout = \"content controls settings title\"\n[main.title]\nsize = 9";
        assert_eq!(warnings(&accepted(narrow)), Vec::<String>::new());
    }

    #[test]
    fn a_group_four_deep_is_refused() {
        let deep = |last: &str| {
            let text = SMALL.replace("content\n", "one\n");
            let groups = "[main.one]\nlayout = \"two\"\n[main.two]\nlayout = \"three\"\n[main.three]\nlayout = ";
            read(&format!("{text}{groups}\"{last}\"\n[main.four]\nlayout = \"content\""))
        };
        assert_eq!(names(group(&deep("content").unwrap().main.wide, "three").0), ["content"]);
        assert_eq!(deep("four").unwrap_err().to_string(), "line 15: \"four\" is a group four deep, three are allowed");
    }

    #[test]
    fn a_narrow_drawing_takes_what_it_leaves_out_from_the_wide_one() {
        let text = SMALL.replace("content\ncontrols\nsettings", "settings content title\nsettings controls controls");
        let more = "columns = [\"40\", \"1fr\", \"90\"]\nrows = [\"1fr\", \"60\"]\npadding = 5\ncolumn_gap = 7\n\
             [[main.narrow]]\nbelow = 900\nlayout = \"settings content controls\\ntitle title title\"\n\
             [[main.narrow]]\nbelow = 640\ncolumns = [\"30\", \"1fr\", \"50\"]\n";
        let main = read(&format!("{text}{more}")).unwrap().main;
        let [(_, small), (_, medium)] = &main.narrow[..] else { panic!("{:?}", main.narrow) };

        assert_eq!(names(medium), ["settings", "content", "controls", "title"]);
        assert_eq!((&medium.columns, &medium.rows), (&main.wide.columns, &main.wide.rows));

        assert_eq!(small.columns, [Size::Fixed(Length::Points(30.0)), Size::Fr(1.0), Size::Fixed(Length::Points(50.0))]);
        assert_eq!((&small.rows, &small.cells), (&main.wide.rows, &main.wide.cells));
        for drawing in [small, medium] {
            assert_eq!(drawing.padding, [Length::Points(5.0); 4]);
            assert_eq!((drawing.column_gap, drawing.row_gap), (Length::Points(7.0), Length::Points(12.0)));
        }
    }

    #[test]
    fn the_narrowest_drawing_that_fits_is_used() {
        let narrow = |below: u32, first: &str| {
            let rest = "content controls settings".replace(first, "");
            format!("[[main.narrow]]\nbelow = {below}\nlayout = \"{first} {rest}\"\n")
        };
        for (one, two) in [((900, "controls"), (640, "settings")), ((640, "settings"), (900, "controls"))] {
            let main = accepted(&format!("{}{}", narrow(one.0, one.1), narrow(two.0, two.1))).main;
            let first = |width| main.drawing(width).cells[0].name.as_str();
            assert_eq!([1000.0, 900.0, 800.0, 640.0, 600.0].map(first), ["content", "content", "controls", "controls", "settings"]);
        }
        let twice = format!("{}{}", narrow(900, "controls"), narrow(900, "settings"));
        assert_eq!(small_refused(&twice), "line 14: there are two drawings below 900");
        assert_eq!(small_refused("[[main.narrow]]\nrows = [\"1fr\"]"), "line 10: [[main.narrow]] needs a \"below\"");
        assert_eq!(small_refused("[main.narrow]\nbelow = 9"), "line 10: write \"narrow\" as [[main.narrow]]");
    }

    #[test]
    fn parts_of_later_versions_say_so() {
        assert_eq!(refused("format = 3\nname = \"x\""), "line 1: \"format = 3\" needs a newer version of Oxytide");
        accepted("[detail]\nlayout = \"relief timeline levels\"\n[detail.timeline]\nplayhead = \"34%\"\n");
        let design = accepted("[main.settings]\nplayhead = \"34%\"\n");
        assert_eq!(warnings(&design), ["line 11: \"playhead\" does nothing in [main.settings]"]);
    }

    /// Line 11 has the layout, and what comes after `[detail.timeline]` starts in line 13.
    const STAGE: &str = "[detail]\nlayout = \"relief timeline levels\"\n[detail.timeline]\n";

    fn playhead(design: &Design) -> f32 {
        match piece(&design.detail.wide, "timeline").options {
            Options::Timeline { playhead } => playhead,
            ref other => panic!("{other:?}"),
        }
    }

    #[test]
    fn the_detail_view_takes_relief_timeline_and_levels() {
        let design = accepted(STAGE);
        assert_eq!(warnings(&design), Vec::<String>::new());
        let elements = ["relief", "timeline", "levels"].map(|name| piece(&design.detail.wide, name).element);
        assert_eq!(elements, [Element::Relief, Element::Timeline, Element::Levels]);
        assert_eq!(playhead(&design), 0.34);
        for (written, share) in [("25%", 0.25), ("20%", 0.2), ("50%", 0.5)] {
            assert_eq!(playhead(&accepted(&format!("{STAGE}playhead = \"{written}\""))), share);
        }
    }

    #[test]
    fn the_new_elements_are_refused_in_main() {
        for word in ["relief", "timeline", "levels"] {
            let text = SMALL.replace("settings\n", &format!("settings\n{word}\n"));
            assert_eq!(refused(&text), format!("line 9: \"{word}\" has no place in [main]"));
        }
    }

    #[test]
    fn a_timeline_needs_levels() {
        let needs = |line: usize| format!("line {line}: a \"timeline\" needs \"levels\" in the same drawing");
        assert_eq!(small_refused("[detail]\nlayout = \"relief timeline\""), needs(11));
        assert_eq!(small_refused("[detail]\nlayout = \"relief bar\"\n[detail.bar]\nlayout = \"timeline\""), needs(13));
        let narrow = |wide: &str, narrow: &str| {
            format!("[detail]\nlayout = \"{wide}\"\n[[detail.narrow]]\nbelow = 700\nlayout = \"{narrow}\"")
        };
        assert_eq!(small_refused(&narrow("timeline levels", "timeline")), needs(14));
        assert_eq!(small_refused(&narrow("timeline", "timeline levels")), needs(11));
        accepted(&narrow("timeline levels", "relief"));
        accepted("[detail]\nlayout = \"bar levels\"\n[detail.bar]\nlayout = \"timeline\"");
        accepted("[detail]\nlayout = \"levels\"");
    }

    #[test]
    fn each_of_them_only_once() {
        for word in ["relief", "timeline", "levels"] {
            let twice = format!("[detail]\nlayout = \"{word} {word}-2\"");
            assert_eq!(small_refused(&twice), format!("line 11: \"{word}-2\" is a second \"{word}\", one is allowed"));
        }
        let in_a_group = "[detail]\nlayout = \"relief bar\"\n[detail.bar]\nlayout = \"relief-2\"";
        assert_eq!(small_refused(in_a_group), "line 13: \"relief-2\" is a second \"relief\", one is allowed");
        assert_eq!(small_refused("[detail]\nlayout = \"relief . relief\""), "line 11: \"relief\" is not a rectangle");
        accepted("[detail]\nlayout = \"relief\"\n[[detail.narrow]]\nbelow = 700\nlayout = \"relief-2\"");
    }

    #[test]
    fn the_playhead_stays_between_a_fifth_and_a_half() {
        for written in ["\"10%\"", "\"19.9%\"", "\"50.1%\"", "\"60%\"", "\"34\"", "34", "0.34", "\"nan%\""] {
            assert_eq!(
                small_refused(&format!("{STAGE}playhead = {written}")),
                "line 13: \"playhead\" must be a share of the width from \"20%\" to \"50%\", such as \"34%\"",
                "{written}"
            );
        }
    }

    const FLOODED: &str = include_str!("testdata/flooded.toml");

    #[test]
    fn a_design_can_be_flooded() {
        let design = read(FLOODED).unwrap_or_else(|problem| panic!("{problem}"));
        assert_eq!(warnings(&design), Vec::<String>::new());
        assert_eq!((design.main.background, design.motion), (Background::Flood, 0.5));
        assert_eq!(design.detail, glass().detail);

        let main = &design.main.wide;
        let show = vec![NavPart::Home, NavPart::Search, NavPart::Playlists, NavPart::Settings, NavPart::Library];
        assert_eq!(piece(main, "nav").options, Options::Nav { style: NavStyle::Text, show });
        assert_eq!(piece(main, "time").options, Options::Time { follows_flood: true });
        assert_eq!(piece(main, "content").style.size, Some(TextSize::Points(34.0)));
        let Options::Controls { buttons, style } = &piece(main, "controls").options else { panic!("no buttons") };
        assert_eq!((buttons.len(), *style), (8, ControlsStyle::Plain));
    }

    #[test]
    fn a_file_without_the_new_words_is_as_before() {
        let design = read(&format!("{}[main.time]\nsize = 12", SMALL.replace("settings\n", "nav\ntime\n"))).unwrap();
        let main = &design.main.wide;
        assert_eq!(piece(main, "nav").options, Options::Nav { style: NavStyle::Covers, show: DEFAULT_SHOW.into() });
        assert_eq!(piece(main, "time").options, Options::Time { follows_flood: false });
        assert_eq!(piece(main, "content").style.size, None);
        assert!(matches!(piece(main, "controls").options, Options::Controls { style: ControlsStyle::Round, .. }));
        assert_eq!([design.motion, glass().motion, accepted("[motion]").motion, accepted("[motion]\namount = 0").motion], [1.0, 1.0, 1.0, 0.0]);
    }

    #[test]
    fn a_text_nav_without_show_has_no_mixes() {
        let design = read(&with_nav("style = \"text\"")).unwrap();
        assert_eq!(piece(&design.main.wide, "nav").options, Options::Nav { style: NavStyle::Text, show: DEFAULT_SHOW.into() });
        let design = read(&with_nav("show = [\"mixes\"]")).unwrap();
        assert_eq!(piece(&design.main.wide, "nav").options, Options::Nav { style: NavStyle::Covers, show: DEFAULT_SHOW.into() });
    }

    #[test]
    fn mixes_is_a_word_of_show() {
        let design = read(&with_nav("style = \"text\"\nshow = [\"mixes\", \"settings\"]")).unwrap();
        let show = vec![NavPart::Mixes, NavPart::Settings];
        assert_eq!(piece(&design.main.wide, "nav").options, Options::Nav { style: NavStyle::Text, show });
        let problem = refused(&with_nav("style = \"text\"\nshow = [\"mix\"]"));
        assert_eq!(problem, "line 12: \"mix\" is not a value of \"show\", use \"home\", \"search\", \"playlists\", \"mixes\", \"artists\", \"settings\" or \"library\"");
        let of_flood = &flood().main.wide;
        let show = vec![NavPart::Home, NavPart::Search, NavPart::Playlists, NavPart::Mixes, NavPart::Artists, NavPart::Settings, NavPart::Library];
        assert_eq!(piece(of_flood, "nav").options, Options::Nav { style: NavStyle::Text, show });
    }

    #[test]
    fn an_older_theme_file_reads_as_before() {
        let words = |show: &str| piece(&read(&with_nav(show)).unwrap().main.wide, "nav").options.clone();
        let show = vec![NavPart::Mixes, NavPart::Settings, NavPart::Library];
        assert_eq!(words("style = \"text\"\nshow = [\"mixes\", \"settings\", \"library\"]"), Options::Nav { style: NavStyle::Text, show });
        let show = vec![NavPart::Home, NavPart::Search, NavPart::Playlists, NavPart::Settings, NavPart::Library];
        assert_eq!(words("style = \"text\""), Options::Nav { style: NavStyle::Text, show });
    }

    #[test]
    fn a_seek_takes_a_style() {
        let with = |line: &str| read(&format!("{}[main.seek]\n{line}", SMALL.replace("settings\n", "settings\nseek\n")));
        let style = |line: &str| piece(&with(line).unwrap().main.wide, "seek").options.clone();
        assert_eq!(style(""), Options::Seek { style: SeekStyle::Bar });
        assert_eq!(style("style = \"bar\""), Options::Seek { style: SeekStyle::Bar });
        assert_eq!(style("style = \"line\""), Options::Seek { style: SeekStyle::Line });
        assert_eq!(with("style = \"lines\"").unwrap_err().to_string(), "line 12: \"lines\" is not a value of \"style\", use \"bar\" or \"line\"");
    }

    #[test]
    fn flood_has_a_line_in_every_drawing() {
        let main = &flood().main;
        assert_eq!(main.narrow.len(), 2);
        for drawing in main.narrow.iter().map(|(_, drawing)| drawing).chain([&main.wide]) {
            assert!(has(drawing, &|piece| piece.options == Options::Seek { style: SeekStyle::Line }));
        }
    }

    #[test]
    fn a_time_can_only_follow_a_flood() {
        let time = |more: &str| {
            let text = format!("{}{more}[main.time]\nfollow = \"flood\"", SMALL.replace("settings\n", "settings\ntime\n"));
            piece(&read(&text).unwrap().main.wide, "time").options.clone()
        };
        assert_eq!(time("background = \"flood\"\n[colors]\nrecipe = \"duo\"\n"), Options::Time { follows_flood: true });
        assert_eq!(time("background = \"cover\"\n"), Options::Time { follows_flood: false });
    }

    #[test]
    fn the_nearest_weight_is_taken() {
        let shipped = |family: &str, weight: u16| match accepted(&format!("[fonts]\ntext = {{ family = \"{family}\", weight = {weight} }}")).fonts.text.family {
            Family::Shipped(name) => name,
            other => panic!("{other:?}"),
        };
        for (family, weight, name) in [
            ("Onest", 1, "Onest-Regular"), ("Onest", 400, "Onest-Regular"), ("Onest", 500, "Onest-Regular"), ("Onest", 501, "Onest-SemiBold"),
            ("Onest", 600, "Onest-SemiBold"), ("Onest", 650, "Onest-SemiBold"), ("Onest", 651, "Onest-Bold"), ("Onest", 1000, "Onest-Bold"),
            ("Unbounded", 300, "Unbounded-Bold"), ("Unbounded", 900, "Unbounded-Bold"),
        ] {
            assert_eq!(shipped(family, weight), name, "{family} {weight}");
        }
    }

    #[test]
    fn the_flood_has_its_place() {
        const HEAD: &str = "format = 2\nname = \"Test\"\n";
        let in_detail = format!("{HEAD}[colors]\nrecipe = \"duo\"\n[main]\nlayout = \"content controls settings\"\n[detail]\nlayout = \"title\"\nbackground = \"flood\"");
        assert_eq!(refused(&in_detail), "line 9: \"flood\" is only for [main]");
        let in_glass = format!("{HEAD}author = \"me\"\ndescription = \"Test\"\n[colors]\nsource = \"cover\"\n[main]\nlayout = \"content controls settings\"\nbackground = \"flood\"");
        assert_eq!(refused(&in_glass), "line 9: \"flood\" needs recipe = \"duo\" in [colors]");
        assert_eq!(small_refused("background = \"flood\""), "line 10: \"flood\" needs recipe = \"duo\" in [colors]");

        let as_color = |line: &str| {
            let bar = "[main]\nlayout = \"bar settings\"\n[main.bar]\nlayout = \"content controls\"";
            refused(&format!("{HEAD}[colors]\nrecipe = \"duo\"\n{bar}\n{line}"))
        };
        let only = |line: usize| format!("line {line}: \"flood\" is only a background of [main]");
        assert_eq!(as_color("background = \"flood\""), only(9));
        assert_eq!(as_color("border_color = \"flood\""), only(9));
        assert_eq!(as_color("[main.settings]\ncolor = \"flood\""), only(10));
        for line in ["text = \"flood\"", "flood = \"#123\""] {
            assert_eq!(small_refused(&format!("[colors]\nrecipe = \"duo\"\n{line}")), only(12), "{line}");
        }
        assert_eq!(small_refused("[colors]\nflood = \"#123\""), only(11));
        for background in ["flood 50%", " flood", "flood dark"] {
            assert_eq!(
                small_refused(&format!("background = \"{background}\"\n[colors]\nrecipe = \"duo\"")),
                format!("line 10: \"{background}\" must be just \"flood\", and only as the background of [main]")
            );
        }
        let long = small_refused(&format!("background = \"flood {}\"", "x".repeat(500)));
        assert!(long.starts_with("line 10: \"flood xxx") && long.len() < 220, "{long}");
    }

    fn with_nav(more: &str) -> String {
        format!("{}[main.nav]\n{more}", SMALL.replace("settings", "nav"))
    }

    #[test]
    fn a_text_nav_without_settings_needs_the_settings_elsewhere() {
        let problem = "[main] has no \"settings\", and its \"nav\" does not show them";
        let shown = "style = \"text\"\nshow = [\"home\", \"library\"]";
        assert_eq!(refused(&with_nav(shown)), format!("line 5: {problem}"));
        assert_eq!(refused(&with_nav("style = \"text\"\nshow = []")), format!("line 5: {problem}"));
        let narrow = "[[main.narrow]]\nbelow = 900\nlayout = \"content controls nav\"";
        let wide = format!("{}[main.nav]\n{shown}\n{narrow}", SMALL.replace("settings", "nav\nsettings"));
        assert_eq!(refused(&wide), format!("line 16: [{problem}").replace("[main]", "[main.narrow]]"));

        read(&with_nav("style = \"text\"\nshow = [\"settings\"]")).unwrap();
        read(&with_nav("style = \"text\"")).unwrap();
        read(&format!("{}[main.nav]\n{shown}", SMALL.replace("settings", "nav\nsettings"))).unwrap();
        // Only the text can leave something out.
        read(&with_nav("show = [\"home\"]")).unwrap();
    }

    #[test]
    fn the_new_words_do_nothing_elsewhere() {
        let flooded = |layout: &str, more: &str| {
            let text = format!("{}background = \"flood\"\n[colors]\nrecipe = \"duo\"\n{more}", SMALL.replace("settings\n", &format!("settings\n{layout}\n")));
            warnings(&read(&text).unwrap_or_else(|problem| panic!("{problem}")))
        };
        assert_eq!(flooded("time", "[main.time]\nfollow = \"flood\""), Vec::<String>::new());
        assert_eq!(flooded("cover", "[main.cover]\nfollow = \"flood\""), ["line 15: \"follow\" does nothing in [main.cover]"]);
        assert_eq!(
            flooded("cover", "[main.cover]\neffects = true"),
            ["line 15: \"effects\" does nothing in [main.cover] while [main] has background = \"flood\""]
        );
        assert_eq!(flooded("cover", "[main.cover]\neffects = false"), Vec::<String>::new());

        let without = accepted("[main.time]\nfollow = \"flood\"\n[detail]\nlayout = \"time\"\n[detail.time]\nfollow = \"flood\"");
        assert_eq!(warnings(&without), ["line 10: nothing in [main] draws \"time\"", "line 15: \"follow\" does nothing in [detail.time]"]);
        let text = format!("{}[main.time]\nfollow = \"flood\"", SMALL.replace("settings\n", "settings\ntime\n"));
        assert_eq!(warnings(&read(&text).unwrap()), ["line 12: \"follow\" does nothing in [main.time] without background = \"flood\" in [main]"]);

        assert_eq!(warnings(&read(&with_nav("show = [\"home\"]")).unwrap()), ["line 11: \"show\" does nothing in [main.nav] without style = \"text\""]);
        assert_eq!(warnings(&accepted("[main.settings]\nshow = [\"home\"]")), ["line 11: \"show\" does nothing in [main.settings]"]);
        assert_eq!(warnings(&accepted("[detail]\nlayout = \"cover\"\n[detail.cover]\neffects = true")), Vec::<String>::new());
    }

    #[test]
    fn the_new_words_have_their_values() {
        for (text, problem) in [
            (with_nav("style = \"words\""), "line 11: \"words\" is not a value of \"style\", use \"covers\" or \"text\""),
            (
                with_nav("style = \"text\"\nshow = [\"queue\"]"),
                "line 12: \"queue\" is not a value of \"show\", use \"home\", \"search\", \"playlists\", \"mixes\", \"artists\", \"settings\" or \"library\"",
            ),
            (with_nav("style = \"text\"\nshow = [\"home\", \"home\"]"), "line 12: \"home\" is in \"show\" twice"),
            (with_nav("style = \"text\"\nshow = \"home\""), "line 12: \"show\" must be a list"),
            (format!("{SMALL}[main.controls]\nstyle = \"flat\""), "line 11: \"flat\" is not a value of \"style\", use \"round\" or \"plain\""),
            (format!("{SMALL}[detail]\nlayout = \"time\"\n[detail.time]\nfollow = \"moon\""), "line 13: \"moon\" is not a value of \"follow\", use \"flood\""),
            (format!("{SMALL}[main.content]\nsize = 65"), "line 11: \"size\" must be a number from 1 to 64"),
            (format!("{SMALL}[main.content]\nsize = \"fit\""), "line 11: \"size\" must be a number from 1 to 64"),
            (format!("{SMALL}[motion]\namount = 1.1"), "line 11: \"amount\" must be a number from 0 to 1"),
            (format!("{SMALL}[motion]\namount = nan"), "line 11: \"amount\" must be a number from 0 to 1"),
            (format!("{SMALL}[motion]\namount = \"much\""), "line 11: \"amount\" must be a number from 0 to 1"),
            (format!("{SMALL}[[motion]]"), "line 10: \"motion\" must be a section"),
        ] {
            assert_eq!(refused(&text), problem, "{text}");
        }
    }

    #[test]
    fn a_missing_view_comes_from_the_default_theme() {
        let nothing = read("format = 2\nname = \"Nothing\"").unwrap();
        let expected = Design { name: "Nothing".into(), author: String::new(), description: String::new(), makes_room: true, ..Design::clone(glass()) };
        assert_eq!(nothing, expected);

        let own_main = accepted("[shape]\nradius = 0\ngap = 0\nborder = 0");
        assert_eq!(own_main.detail, glass().detail);
        assert_eq!(names(&own_main.main.wide), ["content", "controls", "settings"]);
        assert_eq!(own_main.main.wide.row_gap, Length::Points(0.0));
        let own_detail = read("format = 2\nname = \"x\"\n[detail]\nlayout = \"title\"").unwrap();
        assert_eq!(own_detail.main, glass().main);
        assert_eq!(names(&own_detail.detail.wide), ["title"]);
    }

    #[test]
    fn old_files_keep_their_colours_and_get_glasss_drawings() {
        for file in [
            include_str!("../../examples/themes/cover-with-blue-fallback.toml"),
            include_str!("../../examples/themes/midnight.toml"),
            include_str!("../../examples/themes/sunset.toml"),
        ] {
            let theme = old::parse("t", file).unwrap();
            let design = Design::with_old_colors(theme.clone());
            assert_eq!(design.name, theme.name);
            assert_eq!((&design.main, &design.detail, design.shape), (&glass().main, &glass().detail, glass().shape));
            assert_eq!(design.colors, Colors::Glass { from_cover: theme.follow_cover, fixed: Some(theme) });
        }
    }

    #[test]
    fn fixed_colours_are_those_of_an_old_file() {
        let head = "name = \"Small\"\nauthor = \"me\"\n";
        for colors in [
            "accent = \"#8ab4f8\"\n",
            "accent = \"#202020\"\npanel = \"#fff\"\nwallpaper = [\"#1a2a6c\", \"#b21f1f\"]\nlight = 0.3\n",
        ] {
            let old = old::parse("", &format!("{head}[colors]\n{colors}")).unwrap();
            for (source, from_cover) in [("fixed", false), ("cover", true)] {
                let new = format!("format = 2\n{head}[colors]\nsource = \"{source}\"\nrecipe = \"glass\"\n{colors}");
                let fixed = Some(CustomTheme { follow_cover: from_cover, ..old.clone() });
                assert_eq!(read(&new).unwrap().colors, Colors::Glass { from_cover, fixed });
            }
        }
        let refused = |more: &str| small_refused(&format!("[colors]\n{more}"));
        assert_eq!(refused("source = \"fixed\""), "line 11: [colors] needs an \"accent\"");
        assert_eq!(refused("light = 0.5"), "line 11: [colors] needs an \"accent\"");
        assert_eq!(refused("accent = \"red\""), "line 11: \"red\" is not a colour, write it like \"#a6e3a1\"");
        assert_eq!(refused("accent = \"#fff\"\nwallpaper = []"), "line 12: \"wallpaper\" takes one to three colours");
        assert_eq!(refused("accent = \"#fff\"\nlight = 2"), "line 12: \"light\" must be a number from 0 to 1");
        assert_eq!(refused("source = \"moon\""), "line 11: \"moon\" is not a value of \"source\", use \"cover\" or \"fixed\"");
    }

    const EXAMPLE: Duo = Duo {
        dark: Color32::from_rgb(0x1b, 0x10, 0x30),
        mid: Color32::from_rgb(0x5b, 0x3f, 0x9e),
        light: Color32::from_rgb(0xd9, 0xc8, 0xff),
    };

    fn duo(more: &str) -> (bool, Duo, Roles) {
        match accepted(&format!("[colors]\nrecipe = \"duo\"\n{more}")).colors {
            Colors::Duo { from_cover, fixed, roles } => (from_cover, fixed, roles),
            Colors::Glass { .. } => panic!("not a duo: {more}"),
        }
    }

    #[test]
    fn a_duo_has_three_colours() {
        assert_eq!(duo(""), (true, EXAMPLE, vec![]));
        let [ink, paper] = ["#1b1a18", "#f4efe6"].map(|hex| old::parse_hex(hex).unwrap());
        let halfway = lerp_color(paper, ink, 0.5);
        let both = "dark = \"#f4efe6\"\nlight = \"#1b1a18\"\n";
        assert_eq!(duo(both), (true, Duo { dark: paper, mid: halfway, light: ink }, vec![]));
        assert_eq!(duo(&format!("source = \"fixed\"\n{both}mid = \"#fff\"")), (false, Duo { dark: paper, mid: Color32::WHITE, light: ink }, vec![]));
        let dark = duo("dark = \"#000\"").1;
        assert_eq!(dark, Duo { dark: Color32::BLACK, mid: lerp_color(Color32::BLACK, EXAMPLE.light, 0.5), light: EXAMPLE.light });

        let refused = |more: &str| small_refused(&format!("[colors]\nrecipe = \"duo\"\n{more}"));
        assert_eq!(refused("source = \"fixed\""), "line 12: [colors] needs a \"dark\"");
        assert_eq!(refused("source = \"fixed\"\ndark = \"#000\""), "line 12: [colors] needs a \"light\"");
        assert_eq!(refused("mid = \"dark\""), "line 12: \"dark\" is not a colour, write it like \"#a6e3a1\"");
        assert_eq!(refused("light = 0.5"), "line 12: \"light\" must be text in quotes");
    }

    #[test]
    fn a_duo_can_set_every_role() {
        let color = |base, opacity| ColorRef { base, opacity };
        let roles = duo("panel = \"mid 40%\"\ntext = \"#fff\"\naccent = \"light\"").2;
        let get = |role| roles.iter().find(|(other, _)| *other == role).map(|(_, color)| *color);
        assert_eq!(roles.len(), 3);
        assert_eq!(get(Role::Panel), Some(color(ColorName::Shade(Shade::Mid), 0.4)));
        assert_eq!(get(Role::Text), Some(color(ColorName::Hex(Color32::WHITE), 1.0)));
        assert_eq!(get(Role::Accent), Some(color(ColorName::Shade(Shade::Light), 1.0)));
        for (role, _) in Role::WORDS {
            assert_eq!(duo(&format!("{role} = \"dark\"")).2.len(), 1, "{role}");
        }

        let refused = |more: &str| small_refused(&format!("[colors]\nrecipe = \"duo\"\n{more}"));
        let bad = "is not a colour, write it like \"#a6e3a1\" or \"light 80%\"";
        assert_eq!(refused("text = \"accent\""), format!("line 12: \"accent\" {bad}"));
        assert_eq!(refused("text = \"light 180%\""), format!("line 12: \"light 180%\" {bad}"));
        let design = accepted("[colors]\nrecipe = \"duo\"\nwallpaper = [\"#fff\"]\ntextt = \"#fff\"");
        assert_eq!(warnings(&design), [
            "line 12: \"wallpaper\" is not a key of [colors]",
            "line 13: \"textt\" is not a key of [colors], did you mean \"text\"?",
        ]);
    }

    #[test]
    fn colours_of_a_duo_need_the_recipe() {
        let needs = |line: usize, word: &str| format!("line {line}: \"{word}\" needs recipe = \"duo\" in [colors]");
        for key in ["dark", "mid", "light", "text", "background", "ok"] {
            assert_eq!(small_refused(&format!("[colors]\n{key} = \"#123\"")), needs(11, key));
            assert_eq!(small_refused(&format!("[colors]\nrecipe = \"glass\"\naccent = \"#fff\"\n{key} = \"#123\"")), needs(13, key));
        }
        for word in ["dark", "mid", "light"] {
            assert_eq!(small_refused(&format!("background = \"{word} 50%\"")), needs(10, word));
            assert_eq!(small_refused(&format!("[main.settings]\ncolor = \"{word}\"")), needs(11, word));
        }
    }

    #[test]
    fn colours_take_an_opacity() {
        let duo = |color: &str| small(&format!("background = \"{color}\"\n[main.settings]\ncolor = \"{color}\"\n[colors]\nrecipe = \"duo\""));
        for (text, base, opacity) in [
            ("light 80%", ColorName::Shade(Shade::Light), 0.8),
            ("mid", ColorName::Shade(Shade::Mid), 1.0),
            ("#fff 50%", ColorName::Hex(Color32::WHITE), 0.5),
            ("panel 0%", ColorName::Role(Role::Panel), 0.0),
        ] {
            let main = duo(text).unwrap().main;
            let color = ColorRef { base, opacity };
            assert_eq!(main.background, Background::Color(color));
            let Some(Cell { what: What::Piece(settings), .. }) = cell(&main.wide, "settings") else { panic!("no settings") };
            assert_eq!(settings.style.color, Some(color));
        }
        assert_eq!(duo("light 180%").unwrap_err().to_string(), "line 10: \"light 180%\" is not a colour, write it like \"#a6e3a1\" or \"accent 80%\"");
    }

    #[test]
    fn colours_are_names_or_hex_with_an_opacity() {
        let background = |value: &str| small(&format!("background = \"{value}\"")).map(|design| design.main.background);
        let color = |base, opacity| Ok(Background::Color(ColorRef { base, opacity }));
        assert_eq!(background("cover"), Ok(Background::Cover));
        assert_eq!(background("fluid"), Ok(Background::Fluid));
        assert_eq!(background("text_dim"), color(ColorName::Role(Role::TextDim), 1.0));
        assert_eq!(background("accent  25%"), color(ColorName::Role(Role::Accent), 0.25));
        assert_eq!(background("#fff 50%"), color(ColorName::Hex(Color32::WHITE), 0.5));
        for bad in ["", "blue", "wallpaper", "#ff", "accent 180%", "accent 0.5", "accent -1%", "accent NaN%", "80%"] {
            assert_eq!(
                background(bad).unwrap_err().to_string(),
                format!("line 10: \"{bad}\" is not a colour, write it like \"#a6e3a1\" or \"accent 80%\"")
            );
        }
    }

    #[test]
    fn columns_and_rows_must_match_the_layout() {
        let columns = "\"columns\" has 2 entries, the layout has 1 columns";
        assert_eq!(small_refused("columns = [\"1fr\", \"1fr\"]"), format!("line 10: {columns}"));
        assert_eq!(small_refused("rows = [\"1fr\"]"), "line 10: \"rows\" has 1 entries, the layout has 3 rows");

        let narrow = "[[main.narrow]]\nbelow = 900\n";
        assert_eq!(small_refused(&format!("{narrow}columns = [9, 9]")), format!("line 12: {columns}"));
        let layout = "layout = \"content controls settings\"";
        assert_eq!(
            small_refused(&format!("rows = [300, 60, 9]\n{narrow}{layout}")),
            "line 13: \"rows\" has 3 entries, the layout has 1 rows"
        );
        let sizes = accepted(&format!("{narrow}{layout}")).main;
        assert_eq!((sizes.wide.rows.len(), sizes.narrow[0].1.rows.len()), (3, 1));

        assert_eq!(small_refused("columns = \"1fr\""), "line 10: \"columns\" must be a list");
        assert_eq!(small_refused("rows = [\"1fr\",\n9,\n\"12px\"]"), "line 12: \"12px\" is not a size");
        assert_eq!(small_refused("rows = [9, 9, -4]"), "line 10: \"-4\" is not a size");
    }

    /// A group with a title, an artist and the controls below each other. `more` starts in line 12, inside it.
    fn with_foot(more: &str) -> String {
        format!("{}[main.foot]\nlayout = \"title\\nartist\\ncontrols\"\n{more}", SMALL.replace("controls\n", "foot\n"))
    }

    #[test]
    fn a_group_takes_rows_scrolled() {
        let design = read(&with_foot("rows = [\"25vh\", 24, 48]\nrows_scrolled = [\"6vh\", 24.0, \"48\"]")).unwrap();
        let foot = group(&design.main.wide, "foot").0;
        let [title, artist, controls] = [Length::Vh(6.0), Length::Points(24.0), Length::Points(48.0)].map(Size::Fixed);
        assert_eq!(foot.rows_scrolled, Some(vec![title, artist, controls]));
        assert_eq!(foot.rows[0], Size::Fixed(Length::Vh(25.0)));
        assert_eq!(warnings(&design), Vec::<String>::new());
        assert!(design.main.wide.shrinks() && design.main.wide.rows_scrolled.is_none());
    }

    #[test]
    fn rows_scrolled_needs_as_many_entries_as_rows() {
        for scrolled in ["[\"6vh\", 24]", "[\"6vh\",\n24]"] {
            assert_eq!(
                refused(&with_foot(&format!("rows = [\"25vh\", 24, 48]\nrows_scrolled = {scrolled}"))),
                "line 13: \"rows_scrolled\" has 2 entries, \"rows\" has 3"
            );
        }
        assert_eq!(refused(&with_foot("rows = [\"25vh\", 24, 48]\nrows_scrolled = \"6vh\"")), "line 13: \"rows_scrolled\" must be a list");
        assert_eq!(refused(&with_foot("rows = [\"25vh\", 24, 48]\nrows_scrolled = [\"6vh\",\n24, \"12px\"]")), "line 14: \"12px\" is not a size");
    }

    #[test]
    fn rows_scrolled_needs_rows() {
        let problem = "line 12: \"rows_scrolled\" needs \"rows\" in the same section";
        assert_eq!(refused(&with_foot("rows_scrolled = [\"6vh\", 24, 48]")), problem);
        assert_eq!(refused(&with_foot("rows_scrolled = [\"1fr\", \"1fr\", \"1fr\"]")), problem);
    }

    #[test]
    fn rows_scrolled_changes_only_rows_of_the_window() {
        let rows = |rest: &str, scrolled: &str| read(&with_foot(&format!("rows = [48,\n24, {rest}]\nrows_scrolled = [48,\n24,\n{scrolled}]")));
        for (rest, scrolled) in [
            ("\"1fr\"", "\"6vh\""), ("\"25vh\"", "\"auto\""), ("\"25vh\"", "\"10%\""), ("\"25vh\"", "\"clamp(40, 6%, 80)\""),
            ("\"clamp(40, 6vh, 80%)\"", "40"), ("\"auto(controls)\"", "40"), ("\"1fr\"", "\"2fr\""),
        ] {
            assert_eq!(
                rows(rest, scrolled).unwrap_err().to_string(),
                "line 16: \"rows_scrolled\" changes row 3, which needs a size in points, \"vw\" or \"vh\" in both lists",
                "{rest} {scrolled}"
            );
        }
        for (rest, scrolled) in [
            ("\"1fr\"", "\"1fr\""), ("\"auto(controls)\"", "\"auto(controls)\""), ("\"25vh\"", "\"clamp(40, 6vh, 80)\""), ("\"50vw\"", "\"5vh\""),
        ] {
            rows(rest, scrolled).unwrap_or_else(|problem| panic!("{rest} {scrolled}: {problem}"));
        }
    }

    #[test]
    fn rows_scrolled_does_nothing_outside_a_group_of_main() {
        let detail = "[detail]\nlayout = \"foot\"\n[detail.foot]\nlayout = \"title\"\nrows = [20]\n";
        for (more, line, section) in [
            ("rows_scrolled = [\"1fr\", 40, 40]", 10, "[main]"),
            ("rows_scrolled = 3", 10, "[main]"),
            ("[[main.narrow]]\nbelow = 900\nrows_scrolled = [1]", 12, "[[main.narrow]]"),
            ("[main.controls]\nrows_scrolled = [1]", 11, "[main.controls]"),
            (&format!("{detail}rows_scrolled = [10]"), 15, "[detail.foot]"),
            (&format!("{detail}rows_scrolled = \"6vh\""), 15, "[detail.foot]"),
        ] {
            let design = accepted(more);
            assert_eq!(warnings(&design), [format!("line {line}: \"rows_scrolled\" does nothing in {section}")]);
            assert!(!design.main.wide.shrinks() && !design.detail.wide.shrinks());
        }
    }

    #[test]
    fn the_play_button_needs_room_in_the_scrolled_rows_too() {
        let foot = |rows: &str, scrolled: &str| refused(&with_foot(&format!("rows = [{rows}]\nrows_scrolled = [{scrolled}]")));
        assert_eq!(foot("24, 24, 60", "24,\n24,\n20"), "line 15: \"controls\" is in a row of at most 20 points, it needs 30");
        assert_eq!(foot("24, 24, 60", "24, 24, 0"), "line 13: \"controls\" is in a row of size 0, nobody could reach it");
        assert_eq!(foot("24,\n24, 20", "24, 24, 10"), "line 13: \"controls\" is in a row of at most 20 points, it needs 30", "the rows at rest go first");
        read(&with_foot("rows = [24, 24, 60]\nrows_scrolled = [0, 0, 30]")).unwrap();

        let two_rows = SMALL.replace("controls\n", "foot\n") + "[main.foot]\nlayout = \"controls\\ncontrols\"\nrows = [20, 20]\nrows_scrolled = [20,\n0]";
        assert_eq!(refused(&two_rows), "line 14: \"controls\" is in a row of at most 20 points, it needs 30");

        let inner = |rest: &str| {
            let text = SMALL.replace("controls\n", "foot\n");
            format!("rows_scrolled = 3\n[main.foot]\nlayout = \"title\\nbar\"\nrows = [24, 60]\nrows_scrolled = [24,\n40]\n[main.bar]\nlayout = \"controls\"\n{rest}")
                .lines().fold(text, |text, line| text + line + "\n")
        };
        read(&inner("")).unwrap();
        assert_eq!(refused(&inner("rows = [\"50%\"]")), "line 15: \"controls\" is in a row of at most 20 points, it needs 30", "the group around it made it so low");
        assert_eq!(
            refused(&inner("rows = [50]\nrows_scrolled = [20]")),
            "line 19: \"controls\" is in a row of at most 20 points, it needs 30"
        );

        // The first of the two could never be reached, but that is not what `rows_scrolled` changes.
        let two = "format = 2\nname = \"x\"\n[main]\nlayout = \"\"\"\ncontent content\nsettings controls\nfoot foot\n\"\"\"\ncolumns = [0,\n\"1fr\"]\n\
                   [main.foot]\nlayout = \"settings-2\"\nrows = [40]\nrows_scrolled = [0]";
        assert_eq!(refused(two), "line 14: \"settings-2\" is in a row of size 0, nobody could reach it");
        let two = "format = 2\nname = \"x\"\n[main]\nlayout = \"\"\"\ncontent\ncontrols\nfoot\n\"\"\"\nrows = [\"1fr\", 60, 80]\nrows_scrolled = 3\n\
                   [main.foot]\nlayout = \"settings title\\nsettings-2 settings-2\"\ncolumns = [0, \"1fr\"]\nrows = [40, 40]\nrows_scrolled = [20,\nLAST]";
        assert_eq!(refused(&two.replace("LAST", "0")), "line 16: \"settings-2\" is in a row of size 0, nobody could reach it");
        read(&two.replace("LAST", "9")).unwrap();
    }

    #[test]
    fn an_area_may_have_the_name_of_the_key() {
        let text = SMALL.replace("controls\n", "rows_scrolled\n");
        let design = read(&format!("{text}[main.rows_scrolled]\nlayout = \"controls\"")).unwrap();
        assert_eq!(warnings(&design), Vec::<String>::new());
        assert_eq!(names(group(&design.main.wide, "rows_scrolled").0), ["controls"]);

        let inside = with_foot("rows = [24, 24, 48]\n[main.foot.rows_scrolled]\nlayout = \"cover\"");
        assert_eq!(warnings(&read(&inside).unwrap()), ["line 13: \"rows_scrolled\" is not a key of [main.foot], write it as [main.rows_scrolled]"]);
    }

    #[test]
    fn auto_of_a_name_must_find_it_in_the_same_drawing() {
        accepted("rows = [\"1fr\", \"auto(controls)\", 9]");
        let problem = "\"auto(title)\" names nothing in this layout";
        let foot = "[main.foot]\nlayout = \"title\"";
        let text = SMALL.replace("settings\n", "settings\nfoot\n");
        assert_eq!(refused(&format!("{text}rows = [9, 9, 9,\n\"auto(title)\"]\n{foot}")), format!("line 12: {problem}"));

        let text = SMALL.replace("settings\n", "settings\ntitle\n");
        let narrow = "[[main.narrow]]\nbelow = 900\nlayout = \"content\\ncontrols\\nsettings\\ncover\"";
        assert_eq!(refused(&format!("{text}rows = [300, 60, 9, \"auto(title)\"]\n{narrow}")), format!("line 14: {problem}"));
    }

    #[test]
    fn a_name_is_drawn_once() {
        let text = SMALL.replace("settings\n", "settings\nfoot\n");
        assert_eq!(refused(&format!("{text}[main.foot]\nlayout = \"content\"")), "line 12: \"content\" is drawn twice");
        assert_eq!(refused(&format!("{text}[main.foot]\nlayout = \"foot\"")), "line 12: \"foot\" is drawn twice");
        let twice = read(&format!("{text}[main.foot]\nlayout = \"settings-2\"")).unwrap();
        assert_eq!(piece(&twice.main.wide, "settings-2").element, Element::Settings);
        assert_eq!(
            refused(&SMALL.replace("controls\n", "controls\ncontent\n")),
            "line 5: \"content\" is not a rectangle"
        );
    }

    #[test]
    fn names_have_rules() {
        for name in ["Foot", "9lives", "-", "_a", "fuß", "a.b"] {
            let text = SMALL.replace("settings\n", &format!("settings\n{name}\n"));
            let rule = "use small letters, digits, \"-\" and \"_\", with a letter first";
            assert_eq!(refused(&text), format!("line 9: \"{name}\" is not a name, {rule}"));
        }
        for name in ["layout", "rows", "columns", "narrow", "column_gap", "padding", "color", "click"] {
            let text = SMALL.replace("settings\n", &format!("settings\n{name}\n"));
            assert_eq!(refused(&text), format!("line 9: \"{name}\" is a key, a group needs another name"));
        }
        for (view, name) in [("main", "tabs"), ("main", "close"), ("detail", "nav"), ("detail", "content-2")] {
            let text = format!("format = 2\nname = \"x\"\n[{view}]\nlayout = \"{name}\"");
            assert_eq!(refused(&text), format!("line 4: \"{name}\" has no place in [{view}]"));
        }
    }

    #[test]
    fn padding_takes_one_two_or_four_values() {
        let padding = |value: &str| small(&format!("padding = {value}")).map(|design| design.main.wide.padding);
        assert_eq!(padding("12").unwrap(), [Length::Points(12.0); 4]);
        assert_eq!(padding("\"5vh\"").unwrap(), [Length::Vh(5.0); 4]);
        assert_eq!(padding("[1, 2.5]").unwrap(), [1.0, 2.5, 1.0, 2.5].map(Length::Points));
        let four = [Length::Vh(5.0), Length::Vw(3.2), Length::Points(14.0), Length::Percent(3.0)];
        assert_eq!(padding("[\"5vh\", \"3.2vw\", \"14\", \"3%\"]").unwrap(), four);
        for value in ["[]", "[1, 2, 3]", "[1, 2, 3, 4, 5]"] {
            assert_eq!(
                padding(value).unwrap_err().to_string(),
                "line 10: \"padding\" takes one value, two (top and bottom, sides) or four (top, right, bottom, left)"
            );
        }
        for value in ["\"1fr\"", "\"auto\""] {
            let problem = format!("line 10: {value} is not a length, write it like 12, \"5vh\" or \"3%\"");
            assert_eq!(padding(value).unwrap_err().to_string(), problem);
        }
        assert_eq!(padding("true").unwrap_err().to_string(), "line 10: \"padding\" must be a size such as 12 or \"5vh\"");
    }

    #[test]
    fn numbers_have_limits() {
        assert_eq!(small_refused("[shape]\nradius = 65"), "line 11: \"radius\" must be a number from 0 to 64");
        assert_eq!(small_refused("[shape]\ngap = -1"), "line 11: \"gap\" must be a number from 0 to 64");
        assert_eq!(small_refused("[shape]\nborder = nan"), "line 11: \"border\" must be a number from 0 to 8");
        assert_eq!(small_refused("[shape]\nborder = \"1\""), "line 11: \"border\" must be a number from 0 to 8");
        assert_eq!(accepted("[shape]\nradius = 0x10\ngap = 1_0.5").shape, Shape { radius: 16.0, gap: 10.5, border: 1.0 });
    }

    /// Every key that takes a number, as `key = ` after the sections before it, with a value just within its limit.
    const NUMBERS: &[(&str, &[&str])] = &[
        ("[shape]\nradius = ", &["64"]),
        ("[shape]\ngap = ", &["64"]),
        ("[shape]\nborder = ", &["8"]),
        ("column_gap = ", LENGTHS),
        ("row_gap = ", LENGTHS),
        ("padding = ", LENGTHS),
        ("[main.controls]\npadding = ", LENGTHS),
        ("[main.controls]\nradius = ", &["64"]),
        ("[main.controls]\nborder = ", &["8"]),
        ("[detail]\nlayout = \"title\"\n[detail.title]\nsize = ", &["400"]),
        ("[detail]\nlayout = \"cover\"\n[detail.cover]\nsize = ", LENGTHS),
        ("[[main.narrow]]\nbelow = ", &["10000"]),
    ];
    const LENGTHS: &[&str] = &["99999", "\"99999\"", "\"9999vw\"", "\"9999vh\"", "\"9999%\""];

    #[test]
    fn a_number_that_no_window_can_use_is_refused_with_its_line() {
        for (before, within) in NUMBERS {
            let line = 9 + before.lines().count();
            for value in *within {
                small(&format!("{before}{value}")).unwrap_or_else(|problem| panic!("{before}{value}: {problem}"));
            }
            for value in ["100001", "3e38", "1e39", "1e999", "inf", "nan", "-1", "99999999999999999999"] {
                let problem = small_refused(&format!("{before}{value}"));
                assert!(problem.starts_with(&format!("line {line}: \"")), "{before}{value}: {problem}");
            }
            for value in ["\"100001\"", "\"3e38\"", "\"10001vw\"", "\"3e38vh\"", "\"1e39%\"", "\"inf\"", "\"nan\"", "\"nan%\""] {
                let problem = small_refused(&format!("{before}{value}"));
                assert!(problem.starts_with(&format!("line {line}: \"")), "{before}{value}: {problem}");
            }
        }
        let limit = "is too large, the most is 100000, 100000fr, or 10000 for vw, vh and %";
        assert_eq!(small_refused("padding = 3e38"), format!("line 10: \"3e38\" {limit}"));
        assert_eq!(small_refused("padding = [1,\n100_001]"), format!("line 11: \"100001\" {limit}"));
        assert_eq!(small_refused("rows = [\"1fr\", 60,\n\"3e38fr\"]"), format!("line 11: \"3e38fr\" {limit}"));
        assert_eq!(small_refused("columns = [\"clamp(1, 1e39, 5)\"]"), format!("line 10: \"clamp(1, 1e39, 5)\" {limit}"));
    }

    #[test]
    fn a_view_has_two_text_sizes_above_100() {
        let sizes = |view: &str, sizes: &[f32]| -> String {
            let section = |(i, size): (usize, &f32)| format!("[{view}.title-{i}]\nsize = {size}\n");
            sizes.iter().enumerate().map(section).collect()
        };
        let detail = |layout: &str, all: &[f32]| small(&format!("[detail]\nlayout = \"{layout}\"\n{}", sizes("detail", all)));
        let three = "title-0 title-1 title-2";
        let problem = |line: usize| format!("line {line}: {THIRD}");

        assert_eq!(detail(three, &[400.0, 101.0, 100.5]).unwrap_err().to_string(), problem(17));
        // They count in the order of the layout.
        assert_eq!(detail("title-2 title-1 title-0", &[400.0, 101.0, 100.5]).unwrap_err().to_string(), problem(13));
        detail(three, &[400.0, 101.0, 100.0]).unwrap();
        detail(three, &[400.0, 101.0, 400.0]).unwrap();
        detail("title-0 title-1", &[400.0, 300.0, 200.0]).unwrap();

        let narrow = "layout = \"title-0 title-1\"\n[[detail.narrow]]\nbelow = 900\nlayout = \"title-2\"\n";
        let with_narrow = |size| small(&format!("[detail]\n{narrow}{}", sizes("detail", &[400.0, 300.0, size])));
        with_narrow(400.0).unwrap();
        assert_eq!(with_narrow(200.0).unwrap_err().to_string(), problem(20));

        let main = format!("{}{}", SMALL.replace("settings\n", "settings\ntitle-0\ntitle-1\n"), sizes("main", &[400.0, 300.0]));
        read(&format!("{main}[detail]\nlayout = \"title-0 title-1\"\n{}", sizes("detail", &[200.0, 150.0]))).unwrap();
    }

    #[test]
    fn a_drawing_has_at_most_64_elements_and_64_groups() {
        /// Eight in a row, starting in the line below `layout`.
        fn grid(name: &str, count: usize) -> String {
            let names: Vec<String> = (0..count.next_multiple_of(8)).map(|i| if i < count { format!("{name}-{i}") } else { ".".into() }).collect();
            let rows: Vec<String> = names.chunks(8).map(|row| row.join(" ")).collect();
            format!("layout = \"\"\"\n{}\n\"\"\"\n", rows.join("\n"))
        }
        let detail = |rest: String| small(&format!("[detail]\n{rest}"));
        detail(grid("title", 64)).unwrap();
        assert_eq!(
            detail(grid("title", 65)).unwrap_err().to_string(),
            "line 20: \"title-64\" is element 65 of this drawing, 64 are allowed"
        );
        let in_a_group = format!("layout = \"cover-1 group cover-2\"\n[detail.group]\n{}", grid("title", 63));
        assert_eq!(detail(in_a_group).unwrap_err().to_string(), "line 11: \"cover-2\" is element 65 of this drawing, 64 are allowed");

        let empty: String = (0..65).map(|i| format!("[detail.group-{i}]\nlayout = \".\"\n")).collect();
        detail(format!("{}{empty}", grid("group", 64))).unwrap();
        assert_eq!(
            detail(format!("{}{empty}", grid("group", 65))).unwrap_err().to_string(),
            "line 20: \"group-64\" is group 65 of this drawing, 64 are allowed"
        );

        detail(format!("{}[[detail.narrow]]\nbelow = 900\n{}", grid("title", 64), grid("artist", 64))).unwrap();
    }

    #[test]
    fn a_drawing_has_one_page() {
        let twice = SMALL.replace("settings\n", "settings\ncontent-2\n");
        assert_eq!(refused(&twice), "line 9: \"content-2\" is a second \"content\", one is allowed");
        let groups = "[main.a]\nlayout = \"content-2\"\n[main.b]\nlayout = \"content\"";
        assert_eq!(
            refused(&format!("{}{groups}", SMALL.replace("content\n", "a\nb\n"))),
            "line 14: \"content\" is a second \"content\", one is allowed"
        );
        accepted("[[main.narrow]]\nbelow = 900\nlayout = \"content-2 controls settings\"");
    }

    #[test]
    fn radius_and_border_come_from_the_shape() {
        let design = accepted(
            "[main.content]\nbackground = \"card\"\n[main.settings]\nbackground = \"card\"\nradius = 3\nborder = 2\n\
             border_color = \"line\"\n[shape]\nradius = 5\nborder = 1\n",
        );
        let style = |name| &piece(&design.main.wide, name).style;
        assert_eq!((style("content").radius, style("content").border), (Some(5.0), Some(1.0)));
        assert_eq!((style("settings").radius, style("settings").border), (Some(3.0), Some(2.0)));
        assert_eq!(style("settings").border_color.unwrap().base, ColorName::Role(Role::Line));
        assert_eq!((style("controls").radius, style("controls").border), (None, None));
    }

    #[test]
    fn clicks_and_drags() {
        let foot = |more: &str| {
            let text = SMALL.replace("controls\nsettings", "foot\nsettings");
            let more = format!("[main.foot]\nlayout = \"controls cover title\"\n{more}");
            read(&format!("{text}{more}")).unwrap_or_else(|problem| panic!("{problem}")).main.wide
        };
        let main = foot("");
        assert_eq!((piece(&main, "title").style.click, piece(&main, "title").style.drag), (None, None));

        let main = foot("click = \"none\"\ndrag = \"seek\"\n[main.cover]\nclick = \"play\"\ndrag = \"none\"");
        assert_eq!((group(&main, "foot").1.click, group(&main, "foot").1.drag), (Some(Click::None), Some(Drag::Seek)));
        assert_eq!(piece(&main, "cover").style.click, Some(Click::Play));
        assert_eq!(piece(&main, "cover").style.drag, Some(Drag::None));
    }

    /// Everything that has a `click`, in the order of the drawing.
    fn clicks(drawing: &Drawing) -> Vec<(&str, Click)> {
        let all = drawing.cells.iter().flat_map(|cell| {
            let (style, inner) = match &cell.what {
                What::Group(inner, style) => (&style.0, clicks(inner)),
                What::Piece(piece) => (&piece.style, Vec::new()),
            };
            style.click.map(|click| (cell.name.as_str(), click)).into_iter().chain(inner)
        });
        all.collect()
    }

    #[test]
    fn a_click_on_the_player_opens_the_detail_view_if_the_file_says_nothing() {
        assert_eq!(clicks(&glass().main.wide), [("bar", Click::Detail)]);
        assert_eq!(clicks(&glass().detail.wide), [("bar", Click::Detail)]);

        let layout = |view: &str| {
            format!(
                "[{view}.foot]\nlayout = \"art middle\"\n[{view}.art]\nlayout = \"cover title\"\n\
                 [{view}.middle]\nlayout = \"controls seek\"\n[{view}.side]\nlayout = \"cover-2 time\"\n"
            )
        };
        let main = |more: &str| {
            let text = SMALL.replace("controls\nsettings", "foot\nside\nsettings");
            let narrow = "[[main.narrow]]\nbelow = 900\n";
            read(&format!("{text}{narrow}{}{more}", layout("main"))).unwrap_or_else(|p| panic!("{p}")).main
        };
        let silent = main("");
        for drawing in [&silent.wide, &silent.narrow[0].1] {
            assert_eq!(clicks(drawing), [("foot", Click::Detail), ("cover-2", Click::Detail)]);
        }

        let controls = main("[main.controls]\nclick = \"play\"").wide;
        let expected = [("foot", Click::Detail), ("controls", Click::Play), ("cover-2", Click::Detail)];
        assert_eq!(clicks(&controls), expected);
        let detail = accepted(&format!("[detail]\nlayout = \"foot side\"\n{}", layout("detail"))).detail.wide;
        assert_eq!(clicks(&detail), []);
    }

    #[test]
    fn a_click_that_is_set_leaves_no_default_inside() {
        for (word, click) in [("none", Click::None), ("play", Click::Play), ("detail", Click::Detail)] {
            let text = SMALL.replace("controls\nsettings", "foot\nsettings");
            let groups = "[main.middle]\nlayout = \"controls cover\"\n[main.foot]\nlayout = \"middle\"\n";
            let main = read(&format!("{text}{groups}click = \"{word}\"")).unwrap().main.wide;
            assert_eq!(clicks(&main), [("foot", click)], "{word}");
        }
    }

    #[test]
    fn detail_is_a_button() {
        let has_it = |drawing: &Drawing| has(drawing, &|piece| matches!(&piece.options, Options::Controls { buttons, .. } if buttons.contains(&Button::Detail)));
        let everywhere = |design: &Design| {
            let views = [&design.main, &design.detail];
            views.map(|view| has_it(&view.wide) || view.narrow.iter().any(|(_, narrow)| has_it(narrow)))
        };
        let design = accepted("[main.controls]\nbuttons = [\"play\", \"detail\"]");
        assert_eq!(piece(&design.main.wide, "controls").options, Options::Controls { buttons: vec![Button::Play, Button::Detail], style: ControlsStyle::Round });
        assert_eq!(everywhere(flood()), [true, false]);
        let board = read(include_str!("../../examples/themes/board.toml")).unwrap();
        for design in [glass().as_ref(), &board, &accepted("")] {
            assert_eq!(everywhere(design),[false, false], "{}", design.name);
        }
    }

    #[test]
    fn options_are_checked() {
        let controls = |line: &str| small(&format!("[main.controls]\n{line}"));
        let default = [Button::Shuffle, Button::Previous, Button::Play, Button::Next, Button::Repeat];
        assert_eq!(piece(&accepted("").main.wide, "controls").options, Options::Controls { buttons: default.to_vec(), style: ControlsStyle::Round });
        assert_eq!(
            controls("buttons = [\"play\", \"stop\"]").unwrap_err().to_string(),
            "line 11: \"stop\" is not a value of \"buttons\", use \"shuffle\", \"previous\", \"play\", \"next\", \
             \"repeat\", \"like\", \"volume\", \"queue\" or \"detail\""
        );
        assert_eq!(
            controls("buttons = [\"play\", \"play\"]").unwrap_err().to_string(),
            "line 11: \"play\" is in \"buttons\" twice"
        );

        let detail = |name: &str, line: &str| small(&format!("[detail]\nlayout = \"{name}\"\n[detail.{name}]\n{line}"));
        let cover = |line: &str| detail("cover", line).map(|design| piece(&design.detail.wide, "cover").clone());
        let whole = Size::Fixed(Length::Percent(100.0));
        assert_eq!(cover("").unwrap().options, Options::Cover { size: whole, effects: false });
        assert_eq!(cover("").unwrap().style.radius, Some(16.0));
        assert_eq!(
            cover("size = \"1fr\"").unwrap_err().to_string(),
            "line 13: \"1fr\" is not the size of a cover, write it like 56, \"80%\" or \"clamp(180, 50%, 620)\""
        );
        assert_eq!(cover("effects = 1").unwrap_err().to_string(), "line 13: \"effects\" must be true or false");
        assert_eq!(
            detail("title", "size = 0").unwrap_err().to_string(),
            "line 13: \"size\" must be a number from 1 to 400"
        );
        assert_eq!(
            cover("size = \"fit\"").unwrap_err().to_string(),
            "line 13: \"fit\" is not the size of a cover, leave \"size\" out and it fills its area"
        );
        let tabs = |line: &str| piece(&detail("tabs", line).unwrap().detail.wide, "tabs").options.clone();
        assert_eq!(tabs(""), Options::Tabs(TabsStyle::Switch));
        assert_eq!(tabs("style = \"switch\""), Options::Tabs(TabsStyle::Switch));
        assert_eq!(tabs("style = \"drawer\""), Options::Tabs(TabsStyle::Drawer));

        let lyrics = |line: &str| piece(&detail("lyrics", line).unwrap().detail.wide, "lyrics").options.clone();
        assert_eq!(lyrics(""), Options::Lyrics(LyricsStyle::Column));
        assert_eq!(lyrics("style = \"column\""), Options::Lyrics(LyricsStyle::Column));
        assert_eq!(lyrics("style = \"line\""), Options::Lyrics(LyricsStyle::Line));

        let content = |line: &str| piece(&accepted(&format!("[main.content]\n{line}")).main.wide, "content").options.clone();
        assert_eq!(content(""), Options::Content(Rows::Text));
        assert_eq!(content("rows = \"text\""), Options::Content(Rows::Text));
        assert_eq!(content("rows = \"covers\""), Options::Content(Rows::Covers));

        let all = ["jam", "quality", "rate", "crossfade"];
        let status = detail("status", &format!("show = {all:?}")).unwrap();
        assert_eq!(piece(&status.detail.wide, "status").options, Options::Status(vec![Note::Jam, Note::Quality, Note::Rate, Note::Crossfade]));
    }

    #[test]
    fn title_artist_and_time_can_fill_their_area() {
        let detail = |name: &str, line: &str| small(&format!("[detail]\nlayout = \"{name}\"\n[detail.{name}]\n{line}"));
        for name in ["title", "artist", "time"] {
            let design = detail(name, "size = \"fit\"").unwrap();
            assert_eq!(piece(&design.detail.wide, name).style.size, Some(TextSize::Fit), "{name}");
        }
        for (name, line) in [("status", "size = \"fit\""), ("lyrics", "size = \"fit\"\nstyle = \"line\"")] {
            assert_eq!(
                detail(name, line).unwrap_err().to_string(),
                "line 13: \"fit\" is only for \"title\", \"artist\" and \"time\", write a number from 1 to 400"
            );
        }
    }

    #[test]
    fn a_track_cannot_ask_a_fitted_text_for_its_size() {
        let detail = |rest: &str| small(&format!("[detail]\nlayout = \"title cover\"\n{rest}\n[detail.title]\nsize = \"fit\"")).map(drop).map_err(|problem| problem.to_string());
        let problem = |track: &str| Err(format!("line 14: \"fit\" fills the area, so the {track} of \"title\" cannot be as large as the text"));
        assert_eq!(detail("columns = [\"auto\", \"1fr\"]"), problem("column"));
        assert_eq!(detail("columns = [\"1fr\", \"auto(title)\"]"), problem("column"));
        assert_eq!(detail("rows = [\"auto\"]"), problem("row"));
        assert_eq!(detail("rows = [\"auto(title)\"]"), problem("row"));
        assert_eq!(detail("columns = [\"40%\", \"auto\"]"), Ok(()));
        assert_eq!(detail("rows = [\"auto(cover)\"]"), Ok(()));

        // Over several tracks nothing is measured, and a group does not ask for more than it is given.
        accepted("[detail]\nlayout = \"title title\"\ncolumns = [\"auto\", \"1fr\"]\n[detail.title]\nsize = \"fit\"");
        accepted("[detail]\nlayout = \"foot\"\ncolumns = [\"auto\"]\n[detail.foot]\nlayout = \"title\"\n[detail.title]\nsize = \"fit\"");

        let narrow = "[detail]\nlayout = \"title cover\"\ncolumns = [\"1fr\", \"auto\"]\n[[detail.narrow]]\nbelow = 900\nlayout = \"cover title\"\n[detail.title]\nsize = \"fit\"";
        assert_eq!(small_refused(narrow), "line 17: \"fit\" fills the area, so the column of \"title\" cannot be as large as the text");
    }

    const THIRD: &str = "\"size\" is the third pair of font and size above 100 in this view, two are allowed";

    #[test]
    fn a_large_size_counts_once_for_every_font() {
        let detail = |layout: &str, sections: &str| small(&format!("[detail]\nlayout = \"{layout}\"\n{sections}")).map(drop).map_err(|problem| problem.to_string());
        let text = |name: &str, font: &str| format!("[detail.{name}]\nsize = 200\nfont = \"{font}\"\n");
        let [one, two, three] = [("title", "text"), ("title-2", "strong"), ("title-3", "display")].map(|(name, font)| text(name, font));
        assert_eq!(detail("title title-2", &[&*one, &two].concat()), Ok(()));
        assert_eq!(detail("title title-2 title-3", &[&*one, &two, &three].concat()), Err(format!("line 19: {THIRD}")));
        assert_eq!(detail("title title-2 title-3", &[&*one, &two, &text("title-3", "strong")].concat()), Ok(()));
        // Without one in the file, a title is "strong" and an artist "text".
        let plain = "[detail.title]\nsize = 200\n[detail.artist]\nsize = 200\n";
        assert_eq!(detail("title artist title-2", &[plain, &two].concat()), Ok(()));
        assert_eq!(detail("title artist title-3", &[plain, &three].concat()), Err(format!("line 17: {THIRD}")));
    }

    #[test]
    fn a_fitted_text_is_one_of_the_two_large_sizes() {
        let detail = |layout: &str, sections: &str| small(&format!("[detail]\nlayout = \"{layout}\"\n{sections}")).map(drop).map_err(|problem| problem.to_string());
        let size = |name: &str, size: &str| format!("[detail.{name}]\nsize = {size}\n");
        let fit = |name: &str| size(name, "\"fit\"");
        let third = |line: usize| Err(format!("line {line}: {THIRD}"));
        let narrow = "[[detail.narrow]]\nbelow = 900\nlayout = \"title\"\n[[detail.narrow]]\nbelow = 700\nlayout = \"artist title\"\n";

        assert_eq!(detail("title artist time", &[fit("title"), fit("artist"), size("time", "100")].concat()), Ok(()));
        assert_eq!(detail("title artist", &format!("{narrow}{}{}", fit("title"), fit("artist"))), Ok(()));
        assert_eq!(detail("title artist time", &[fit("title"), fit("artist"), fit("time")].concat()), third(17));
        assert_eq!(detail("title artist time", &[fit("title"), size("artist", "200"), size("time", "300")].concat()), third(17));
        assert_eq!(detail("title title-2 artist", &[fit("title"), fit("title-2"), size("artist", "101")].concat()), third(17));
        // The text of the lyrics counts as well.
        assert_eq!(
            detail("title artist lyrics", &[fit("title"), fit("artist"), size("lyrics", "101"), "style = \"line\"".into()].concat()),
            third(17)
        );
    }

    #[test]
    fn keys_that_do_nothing_here_are_warnings() {
        let text = SMALL.replace("settings", "nav queue").replace("content\ncontrols", "content content\ncontrols controls");
        let design = read(&format!(
            "{text}[main.nav]\nfont = \"strong\"\n[main.queue]\nsize = 20\n[main.content]\nstyle = \"line\"\n\
             [detail]\nlayout = \"lyrics lyrics-2 cover\"\n[detail.lyrics]\nsize = 30\nfont = \"display\"\n\
             [detail.lyrics-2]\nstyle = \"line\"\nsize = 30\nfont = \"display\"\n[detail.cover]\nrows = \"covers\"\n"
        ));
        assert_eq!(
            warnings(&design.unwrap_or_else(|problem| panic!("{problem}"))),
            [
                "line 11: \"font\" does nothing in [main.nav]",
                "line 13: \"size\" does nothing in [main.queue]",
                "line 15: \"style\" does nothing in [main.content]",
                "line 19: \"size\" does nothing in [detail.lyrics] without style = \"line\"",
                "line 20: \"font\" does nothing in [detail.lyrics] without style = \"line\"",
                "line 26: \"rows\" does nothing in [detail.cover]",
            ]
        );
    }

    #[test]
    fn a_group_in_an_auto_track_needs_sizes_of_its_own() {
        let main = |tracks: &str, bar: &str| {
            format!("format = 2\nname = \"Test\"\n[main]\n{tracks}\nlayout = \"\"\"\ncontent\nbar\n\"\"\"\n[main.bar]\n{bar}\n")
        };
        let found = |text: &str| warnings(&read(text).unwrap_or_else(|problem| panic!("{problem}\n{text}")));
        let two = "layout = \"\"\"\ncontrols\nsettings\n\"\"\"";
        let line = |text: &str| text.lines().position(|line| line == "[main.bar]").unwrap() + 1;

        let text = main("rows = [\"1fr\", \"auto\"]", two);
        let expected = format!("line {}: [main.bar] has no \"rows\", so it takes all the room of its \"auto\" row; write rows = [\"auto\", \"auto\"]", line(&text));
        for text in [text.replace("\"auto\"]", "\"auto(bar)\"]"), text] {
            assert_eq!(found(&text), [expected.as_str()]);
        }

        let text = main("columns = [\"auto\"]\nrows = [\"1fr\", \"60\"]", "layout = \"controls settings\"");
        let expected = format!("line {}: [main.bar] has no \"columns\", so it takes all the room of its \"auto\" column; write columns = [\"auto\", \"auto\"]", line(&text));
        assert_eq!(found(&text), [expected]);

        let auto = "rows = [\"1fr\", \"auto\"]";
        for fine in [
            main(auto, &format!("rows = [\"auto\", \"auto\"]\n{two}")),
            main(auto, &format!("rows = [\"1fr\", \"1fr\"]\n{two}")),
            main("rows = [\"1fr\", \"100\"]", two),
            main("", two),
        ] {
            assert_eq!(found(&fine), Vec::<String>::new(), "{fine}");
        }
        let narrow = format!("{}[[main.narrow]]\nbelow = 700\n{auto}\n", main("rows = [\"1fr\", \"100\"]", two));
        assert_eq!(found(&narrow).len(), 1, "only the narrow drawing has the \"auto\"");

        let advice = |text: &str| -> Vec<String> { found(text).iter().filter_map(|text| Some(text.split_once("; ")?.1.to_owned())).collect() };
        let column = "columns = [\"auto\"]\nrows = [\"1fr\", 90]";
        let wide = main(column, "layout = \"\"\"\nsearch search\ncontrols settings\n\"\"\"");
        const POINTS: &str = "a size in points instead, enough for all that is in the group";
        assert_eq!(advice(&wide), ["give the column \"1fr\" instead"], "it is the only column");
        let wide = wide.replace("columns = [\"auto\"]", "columns = [\"auto\", \"1fr\"]").replace("content\nbar", "content content\nbar title");
        assert_eq!(advice(&wide), [format!("give the column {POINTS}")], "two \"auto\" would be narrow for the search");
        let page = "format = 2\nname = \"Test\"\n[main]\ncolumns = [\"auto\", 90]\nlayout = \"bar title\"\n[main.bar]\nlayout = \"\"\"\ncontent content\ncontrols settings\n\"\"\"";
        assert_eq!(advice(page), ["give the column \"1fr\" instead"]);
        let rows = |first: &str| main(auto, &format!("layout = \"\"\"\n{first}\ncontrols\nsettings\n\"\"\""));
        assert_eq!(advice(&rows("cover")), [format!("give the row {POINTS}")]);
        for filling in ["nav", "queue", "lyrics"] {
            assert_eq!(advice(&rows(filling)), ["give the row \"1fr\" instead"], "{filling}");
        }

        let detail = |outer: &str, more: &str| format!("format = 2\nname = \"Test\"\n[detail]\n{outer}\n[detail.bar]\nlayout = \"\"\"\ncover\ntitle\ncontrols\n\"\"\"\n{more}");
        assert_eq!(advice(&detail("rows = [\"auto\"]\nlayout = \"bar\"", "")), ["give the row \"1fr\" instead"], "it fills the window, as it should");
        let nested = |filling: &str, page: &str| {
            let text = format!("format = 2\nname = \"Test\"\n[main]\n{auto}\nlayout = \"\"\"\n{page}\nouter\n\"\"\"\n[main.outer]\nrows = [\"auto\"]\nlayout = \"bar\"\n");
            advice(&format!("{text}[main.bar]\nlayout = \"\"\"\n{filling}\ncontrols\nsettings\n\"\"\""))
        };
        for filling in ["nav", "queue", "lyrics"] {
            assert_eq!(nested(filling, "content"), [format!("give the row {POINTS}")], "{filling}");
        }
        assert_eq!(nested("content", "title"), ["give the row \"1fr\" instead"]);
        // Around this one is another "auto", which would then take everything.
        let deeper = detail("rows = [\"auto\", \"1fr\"]\nlayout = \"\"\"\nouter\nlyrics\n\"\"\"", "[detail.outer]\nrows = [\"auto\"]\nlayout = \"bar\"");
        assert_eq!(advice(&deeper), [format!("give the row {POINTS}")]);
    }

    const DOCUMENTATION: &str = include_str!("../../API.md");

    /// Up to the next heading.
    #[track_caller]
    fn chapter(heading: &str) -> &'static str {
        let (_, rest) = DOCUMENTATION.split_once(&format!("\n{heading}\n")).unwrap_or_else(|| panic!("no \"{heading}\""));
        rest.split("\n#").next().unwrap_or(rest)
    }

    #[test]
    fn the_documentation_knows_every_key() {
        let mut missing = Vec::new();
        // The first cells say what a row is about, and the one after them has its values.
        let mut look_for = |heading: &str, about: &[&str], names: Vec<&str>, quote: &str| {
            let is_about = |row: &&str| {
                let mut cells = row.split('|').skip(1);
                about.iter().all(|word| cells.next().is_some_and(|cell| cell.split('`').any(|name| name == *word)))
            };
            let rows: Vec<&str> = chapter(heading).lines().filter(|line| line.starts_with('|')).filter(is_about).collect();
            for name in names {
                let cell = |row: &&str| row.split('|').nth(about.len() + 1).unwrap_or_default().to_owned();
                if !rows.iter().any(|row| cell(row).split('`').any(|word| word == format!("{quote}{name}{quote}"))) {
                    missing.push(format!("{heading} {about:?}: {name}"));
                }
            }
        };
        fn all<T: Word>() -> Vec<&'static str> {
            words_of::<T>().collect()
        }

        let elements = "### Elements";
        let everywhere = "### Keys for every element and group";
        let duo = "#### The recipe `duo`";
        for (heading, names) in [
            ("## Whole designs", FILE_KEYS.to_vec()),
            ("### The drawing", GRID_KEYS.to_vec()),
            ("### The drawing", vec![SCROLLED_KEY]),
            ("### The drawing", VIEW_KEYS.to_vec()),
            ("### Small windows", NARROW_KEYS.to_vec()),
            (elements, all::<Element>()),
            (everywhere, STYLE_KEYS.to_vec()),
            (everywhere, TEXT_KEYS.to_vec()),
            ("### Shape", SHAPE_KEYS.to_vec()),
            ("### Colours", vec!["source", "recipe"]),
            (duo, all::<Shade>()),
            (duo, all::<Role>()),
            ("#### The recipe `glass`", COLOR_KEYS.iter().copied().filter(|key| !["source", "recipe"].contains(key)).collect()),
            ("### Fonts", [FONT_KEYS, FACE_KEYS].concat()),
        ] {
            look_for(heading, &[], names, "");
        }
        look_for("## Whole designs", &["motion"], MOTION_KEYS.to_vec(), "");
        for (name, element) in Element::WORDS {
            look_for(elements, &[name], element.own_keys().to_vec(), "");
        }
        for (heading, about, words) in [
            ("### The drawing", &["background"][..], all::<Wallpaper>()),
            ("### Colours", &["source"], all::<Source>()),
            ("### Colours", &["recipe"], all::<Recipe>()),
            (everywhere, &["align"], all::<Align>()),
            (everywhere, &["valign"], all::<Align>()),
            (everywhere, &["click"], all::<Click>()),
            (everywhere, &["drag"], all::<Drag>()),
            (everywhere, &["font"], all::<Font>()),
            (elements, &["content", "rows"], all::<Rows>()),
            (elements, &["nav", "style"], all::<NavStyle>()),
            (elements, &["nav", "show"], all::<NavPart>()),
            (elements, &["time", "follow"], all::<Follow>()),
            (elements, &["status", "show"], all::<Note>()),
            (elements, &["controls", "buttons"], all::<Button>()),
            (elements, &["controls", "style"], all::<ControlsStyle>()),
            (elements, &["lyrics", "style"], all::<LyricsStyle>()),
            (elements, &["seek", "style"], all::<SeekStyle>()),
            (elements, &["tabs", "style"], all::<TabsStyle>()),
        ] {
            look_for(heading, about, words, "\"");
        }
        assert_eq!(missing, Vec::<String>::new());
    }

    #[test]
    fn the_documentation_states_every_limit() {
        let spelled = |number: usize| {
            let words = ["zero", "one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten"];
            words.get(number).map_or_else(|| number.to_string(), |word| (*word).to_owned())
        };
        let ordinal = |number: usize| {
            let words = ["zeroth", "first", "second", "third", "fourth", "fifth", "sixth", "seventh", "eighth", "ninth", "tenth"];
            words.get(number).map_or_else(|| format!("{number}th"), |word| (*word).to_owned())
        };
        let range = |range: RangeInclusive<f32>| format!("from {} to {}", range.start(), range.end());
        let grouped = |number: f32| {
            let number = number as u32;
            if number < 1000 { number.to_string() } else { format!("{},{:03}", number / 1000, number % 1000) }
        };
        let [least, most] = [*PLAYHEAD_SHARES.start(), *PLAYHEAD_SHARES.end()].map(|share| (share * 100.0).round());

        let drawing = "### The drawing";
        let shape = "### Shape";
        let keys = "### Keys for every element and group";
        let elements = "### Elements";
        let problems = "### Problems and limits";
        // The chapter, a part of the line that is about it, and what that line has to say.
        let limits = [
            ("### Where it goes", "theme's id", format!("up to {MAX_NAME} small letters")),
            (drawing, "Groups", format!("Groups can be {} deep", spelled(MAX_DEPTH))),
            ("### Small windows", "narrow", format!("A view can have {} of them", spelled(MAX_NARROW))),
            ("### Large text", "pairs", format!("{} different pairs of font and size above {LARGE_TEXT} points", spelled(MAX_LARGE_SIZES))),
            (shape, "| `radius`", range(RADIUS)),
            (shape, "| `gap`", range(GAP)),
            (shape, "| `border`", range(BORDER)),
            (keys, "| `radius`", range(RADIUS)),
            (keys, "| `border`", range(BORDER)),
            (keys, "| `size`", format!("{} points", range(TEXT_SIZE))),
            (elements, "| `content` | `size`", format!("{} points", range(NAME_SIZE))),
            (elements, "| `timeline` | `playhead`", format!("from `\"{least}%\"` to `\"{most}%\"`")),
            ("### Fonts", "| `weight`", format!("From {} to {}", FONT_WEIGHT.start(), FONT_WEIGHT.end())),
            ("### Fonts", "cannot be used", format!("files over {} MB", fonts::MAX_BYTES / (1024 * 1024))),
            (problems, "nested", format!("more than {MAX_NESTING} levels deep")),
            (problems, "narrow", format!("A group {} deep", spelled(MAX_DEPTH + 1))),
            (problems, "narrow", format!("a {} narrow drawing", ordinal(MAX_NARROW + 1))),
            (problems, "pair", format!("a {} pair of font and size above {LARGE_TEXT} points", ordinal(MAX_LARGE_SIZES + 1))),
            (problems, "drawing", format!("More than {MAX_TRACKS} columns or rows")),
            (problems, "drawing", format!("more than {MAX_CELLS} elements or {MAX_CELLS} groups")),
            (problems, "size above", format!("{} points", grouped(MOST_POINTS))),
            (problems, "size above", format!("{} `fr`", grouped(MOST_FR))),
            (problems, "size above", format!("{} `vw`", grouped(MOST_SHARE))),
            (problems, "**Files:**", format!("a design can be {} KB", MAX_BYTES / 1024)),
            (problems, "**Files:**", format!("a colour theme {} KB", old::MAX_BYTES / 1024)),
            (problems, "**Files:**", format!("the first {MAX_FILES} by name")),
        ];
        let is_said = |(heading, about, said): &&(&str, &str, String)| {
            // "from 0 to 6" is not said by "from 0 to 64".
            let ends_there = |line: &str| line.match_indices(said).any(|(at, _)| !line[at + said.len()..].starts_with(|c: char| c.is_ascii_digit()));
            chapter(heading).lines().any(|line| line.contains(about) && ends_there(line))
        };
        let missing: Vec<_> = limits.iter().filter(|limit| !is_said(limit)).collect();
        assert!(missing.is_empty(), "{missing:#?}");
    }

    #[test]
    fn the_documentation_states_the_default_lists() {
        fn listed<T: Word + PartialEq>(values: &[T]) -> String {
            let word = |value: &T| T::WORDS.iter().find(|(_, other)| other == value).map(|(word, _)| format!("\"{word}\""));
            format!("`[{}]`", values.iter().filter_map(word).collect::<Vec<_>>().join(", "))
        }
        let defaults = [
            ("| `controls` | `buttons` |", listed(&DEFAULT_BUTTONS)),
            ("| `status` | `show` |", listed(&DEFAULT_NOTES)),
            ("| `nav` | `show` |", listed(&DEFAULT_SHOW)),
        ];
        let is_said = |(row, default): &&(&str, String)| {
            chapter("### Elements").lines().any(|line| line.starts_with(row) && line.ends_with(&format!("| {default} |")))
        };
        let missing: Vec<_> = defaults.iter().filter(|default| !is_said(default)).collect();
        assert!(missing.is_empty(), "{missing:#?}");
    }

    fn documented_toml() -> impl Iterator<Item = &'static str> {
        DOCUMENTATION.split("\n```toml\n").skip(1).map(|rest| rest.split("\n```").next().unwrap_or(rest))
    }

    #[test]
    fn sections_in_the_documentation_stand_alone() {
        let kinds = ["[colors]", "[fonts]", "[shape]", "[motion]"];
        let mut found = BTreeSet::new();
        for block in documented_toml() {
            let Some(kind) = kinds.into_iter().find(|kind| block.lines().next() == Some(*kind)) else { continue };
            found.insert(kind);
            let design = read(&format!("format = 2\nname = \"x\"\n{block}\n")).unwrap_or_else(|problem| panic!("{problem}\n{block}"));
            assert_eq!(warnings(&design), Vec::<String>::new(), "{block}");
        }
        assert_eq!(found, BTreeSet::from(kinds), "a block of each kind");
    }

    #[test]
    fn the_examples_in_the_documentation_have_no_problems_and_no_warnings() {
        let complete: Vec<&str> = documented_toml().filter(|text| text.lines().any(|line| line.starts_with("name = "))).collect();
        let formats: Vec<bool> = complete.iter().map(|text| text.starts_with("format = 2\n")).collect();
        assert_eq!(formats, [true, true, false], "a whole design, one with a flood and a colour theme");
        for text in complete {
            let design = super::super::files::parse("example", text).unwrap_or_else(|problem| panic!("{problem}\n{text}"));
            assert_eq!(warnings(&design), Vec::<String>::new(), "{text}");
        }
    }

    #[test]
    fn a_file_needs_its_head() {
        assert_eq!(refused(""), "line 1: \"format = 2\" is missing");
        assert_eq!(refused("format = \"2\""), "line 1: \"format\" must be 2");
        assert_eq!(refused("format = 2"), "line 1: \"name\" is missing");
        assert_eq!(refused("format = 2\n\nname = \" \""), "line 3: \"name\" is empty");
        assert_eq!(refused("format = 2\nname = 3"), "line 2: \"name\" must be text in quotes");
        assert_eq!(refused("format = 2\nname = \"x\"\nshape = 3"), "line 3: \"shape\" must be a section");
        let long = read(&format!("format = 2\nname = \"{}\"", "ä".repeat(99))).unwrap();
        assert_eq!(long.name, "ä".repeat(40));
    }

    #[test]
    fn syntax_errors_have_their_line() {
        assert!(small_refused("\nrows = [\"1fr\"\n[main.nav]\n").starts_with("line 12: "));
        assert!(small_refused("ä = = 3").starts_with("line 10: "));
        assert!(small_refused("layout = \"again\"").starts_with("line 10: "));
    }

    #[test]
    fn files_have_a_limit() {
        let filled = |len: usize| format!("{SMALL}#{}", "x".repeat(len - SMALL.len() - 1));
        assert!(read(&filled(64 * 1024)).is_ok());
        assert_eq!(refused(&filled(64 * 1024 + 1)), "line 1: the file is larger than 64 KB");
    }

    #[test]
    fn a_problem_fits_into_one_short_line() {
        let problem = read(&format!("{SMALL}background = \"a\\nb{}\"", "c".repeat(9999))).unwrap_err();
        assert!(problem.text.chars().count() <= 200 && !problem.text.contains('\n'), "{problem}");
    }

    const STAGED: &str = r#"format = 2
name = "Stage"

[detail]
layout = """
relief relief
timeline levels
"""

[detail.timeline]
playhead = "34%"

[[detail.narrow]]
below = 700
layout = "relief timeline levels"
"#;

    const SHRINKING: &str = r#"format = 2
name = "Shrinking"

[main]
rows = ["1fr", "auto"]
layout = """
content
foot
"""

[main.foot]
rows = ["22vh", "24", "clamp(60, 9vh, 90)"]
rows_scrolled = ["6vh", "24", "clamp(40, 5vw, 80)"]
layout = """
title
bar
controls
"""

[main.bar]
rows = ["20", "10"]
rows_scrolled = ["0", "10"]
layout = """
artist
settings
"""

[main.title]
size = "fit"
"#;

    #[test]
    fn broken_files_never_crash_the_reader() {
        let use_it = |text: &str| match read(text) {
            Ok(design) => {
                for view in [&design.main, &design.detail] {
                    place(view, 700.0, 500.0, 1.0, true);
                }
                let window = vec2(700.0, 500.0);
                let half = design.main.drawing(window.x).scrolled(0.5, window);
                assert!(design.main.drawing(window.x).gives_up(window) >= 0.0);
                place(&View { wide: half, narrow: Vec::new(), ..design.main }, 700.0, 500.0, 1.0, true);
                true
            }
            Err(problem) => {
                assert!(problem.line >= 1 && problem.line <= 1 + text.matches('\n').count(), "{problem}");
                false
            }
        };
        for file in [GLASS, FLOODED, STAGED, SHRINKING] {
            for end in 0..file.len() {
                if let Some(cut) = file.get(..end) {
                    use_it(cut);
                }
            }
        }

        let mut state: u64 = 0x9e37_79b9_7f4a_7c15;
        let mut random = |below: usize| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state % below as u64) as usize
        };
        for file in [GLASS, FLOODED, STAGED, SHRINKING] {
            let mut still_good = 0;
            for _ in 0..20_000 {
                let mut bytes = file.as_bytes().to_vec();
                for _ in 0..=random(4) {
                    let at = random(bytes.len());
                    // Bytes from the file itself get past the TOML parser more often than any others.
                    bytes[at] = if random(4) == 0 { random(256) as u8 } else { file.as_bytes()[random(file.len())] };
                }
                still_good += usize::from(use_it(&String::from_utf8_lossy(&bytes)));
            }
            assert!((500..19_500).contains(&still_good), "{still_good} of 20,000 copies were accepted");
        }
    }
}
