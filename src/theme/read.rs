//! Reads a theme file of format 2. Every problem names its line.

use std::collections::BTreeSet;
use std::fmt;
use std::ops::RangeInclusive;
use std::sync::OnceLock;

use eframe::egui::Color32;
use toml::de::{DeTable, DeValue};
use toml::Spanned;

use super::layout::{parse_layout, parse_size, Align, Area, Cell, Drawing, Length, Size, What};
use super::old::{self, CustomTheme};
use super::parts::{
    find, words, words_of, Button, Click, ColorRef, Element, GroupStyle, Options, Piece, Role, Word, LATER_COLORS,
};

#[derive(Clone, PartialEq, Debug)]
pub struct Design {
    pub name: String,
    pub author: String,
    pub description: String,
    pub colors: Colors,
    pub shape: Shape,
    pub main: View,
    pub detail: View,
    pub warnings: Vec<Problem>,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Problem {
    pub line: usize,
    pub text: String,
}

#[derive(Clone, PartialEq, Debug)]
pub enum Colors {
    /// `fixed` is also what a song without a cover gets.
    Glass { from_cover: bool, fixed: Option<CustomTheme> },
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Shape {
    pub radius: f32,
    pub gap: f32,
    pub border: f32,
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
    Color(ColorRef),
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "line {}: {}", self.line, self.text)
    }
}

impl Design {
    pub fn with_old_colors(theme: CustomTheme) -> Self {
        Self {
            name: theme.name.clone(),
            author: theme.author.clone(),
            description: theme.description.clone(),
            colors: Colors::Glass { from_cover: theme.follow_cover, fixed: Some(theme) },
            ..glass().clone()
        }
    }
}

impl View {
    pub fn drawing(&self, width: f32) -> &Drawing {
        self.narrow.iter().find(|(below, _)| width < *below).map_or(&self.wide, |(_, drawing)| drawing)
    }
}

pub fn glass() -> &'static Design {
    static GLASS: OnceLock<Design> = OnceLock::new();
    GLASS.get_or_init(|| read(include_str!("glass.toml")).unwrap_or_else(|problem| panic!("glass.toml, {problem}")))
}

pub type Read<T> = Result<T, Problem>;

const MAX_BYTES: usize = 64 * 1024;
const MAX_DEPTH: usize = 3;
pub const RADIUS: RangeInclusive<f32> = 0.0..=64.0;
const GAP: RangeInclusive<f32> = 0.0..=64.0;
pub const BORDER: RangeInclusive<f32> = 0.0..=8.0;

const FILE_KEYS: &[&str] =
    &["format", "name", "author", "description", "colors", "fonts", "shape", "motion", "main", "detail"];
const COLOR_KEYS: &[&str] = &["source", "recipe", "accent", "panel", "wallpaper", "light"];
const SHAPE_KEYS: &[&str] = &["radius", "gap", "border"];
const GRID_KEYS: &[&str] = &["layout", "columns", "rows", "column_gap", "row_gap"];
const NARROW_KEYS: &[&str] = &["below", "layout", "columns", "rows"];
/// For groups and elements alike.
pub const STYLE_KEYS: &[&str] =
    &["background", "radius", "border", "border_color", "padding", "align", "valign", "click", "drag"];
const TEXT_KEYS: &[&str] = &["color", "font", "size"];
const OPTION_KEYS: &[&str] = &["show", "buttons", "effects", "style"];

const LATER_ELEMENTS: &[&str] = &["relief", "timeline", "levels"];
const LATER_KEYS: &[&str] = &["follow", "playhead"];

pub fn read(text: &str) -> Result<Design, Problem> {
    if text.len() > MAX_BYTES {
        return Err(Problem { line: 1, text: "the file is larger than 64 KB".to_owned() });
    }
    let lines = std::iter::once(0).chain(text.match_indices('\n').map(|(at, _)| at + 1)).collect();
    let reader = Reader { text, lines, warnings: Vec::new() };
    let table = DeTable::parse(text)
        .map_err(|error| reader.problem(error.span().map_or(0, |span| span.start), error.message()))?;
    reader.design(&Section { path: "a theme".to_owned(), table: Some(table.get_ref()), at: 0 })
}

pub struct Reader<'a> {
    text: &'a str,
    /// Where each line starts.
    lines: Vec<usize>,
    warnings: Vec<Problem>,
}

#[derive(Clone, Copy)]
pub struct Entry<'a> {
    pub key: &'a str,
    pub key_at: usize,
    pub value: &'a Spanned<DeValue<'a>>,
}

#[derive(Clone)]
pub struct Section<'a> {
    /// As the file writes it, such as `[main.bar]`.
    path: String,
    /// `None` if the file has no such section.
    table: Option<&'a DeTable<'a>>,
    at: usize,
}

/// One view on its way through the drawings in it.
pub struct Walk<'a> {
    pub name: &'static str,
    section: Section<'a>,
    pub shape: Shape,
    /// In the current drawing with its groups.
    names: BTreeSet<String>,
    /// In any drawing of the view.
    drawn: BTreeSet<String>,
}

impl<'a> Entry<'a> {
    pub fn value_at(self) -> usize {
        self.value.span().start
    }

    fn table(self) -> Option<&'a DeTable<'a>> {
        self.value.get_ref().as_table()
    }

    fn number(self) -> Option<f32> {
        match self.value.get_ref() {
            DeValue::Integer(number) => {
                i64::from_str_radix(number.as_str(), number.radix()).ok().map(|number| number as f32)
            }
            DeValue::Float(number) => number.as_str().parse().ok(),
            _ => None,
        }
    }
}

impl<'a> Section<'a> {
    fn entries(&self) -> impl Iterator<Item = Entry<'a>> {
        self.table.into_iter().flatten().map(|(key, value)| Entry { key: key.get_ref(), key_at: key.span().start, value })
    }

    pub fn get(&self, key: &str) -> Option<Entry<'a>> {
        let (key, value) = self.table?.get_key_value(key)?;
        Some(Entry { key: key.get_ref(), key_at: key.span().start, value })
    }
}

/// Whole files, sections and drawings.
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
        for later in ["fonts", "motion"] {
            if let Some(entry) = file.get(later) {
                self.warnings.push(self.later(entry.key_at, later));
            }
        }
        let colors = self.colors(file, [&name, &author, &description])?;
        let shape = self.shape(file)?;
        let main = self.view(file, "main", shape)?.unwrap_or_else(|| glass().main.clone());
        let detail = self.view(file, "detail", shape)?.unwrap_or_else(|| glass().detail.clone());

        // Drawings can share a section, and its warnings with it.
        self.warnings.sort_by(|a, b| (a.line, &a.text).cmp(&(b.line, &b.text)));
        self.warnings.dedup();
        Ok(Design { name, author, description, colors, shape, main, detail, warnings: self.warnings })
    }

    fn colors(&mut self, file: &Section<'a>, [name, author, description]: [&str; 3]) -> Read<Colors> {
        words!(Source { Cover = "cover", Fixed = "fixed" });

        let Some(section) = self.section(file, "colors", "[colors]")? else {
            return Ok(glass().colors.clone());
        };
        self.only(&section, "recipe", "glass", &["duo"])?;
        let source = section.get("source");
        let from_cover = source.map_or(Ok(Source::Cover), |entry| self.word(entry, &[]))? == Source::Cover;
        let is_color = |key| LATER_COLORS.contains(&key) || find::<Role>(key).is_some();
        if let Some(entry) = section.entries().find(|e| is_color(e.key) && !COLOR_KEYS.contains(&e.key)) {
            return Err(self.later(entry.key_at, entry.key));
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
            Some(entry) => match self.string(entry)? {
                "cover" => Background::Cover,
                "fluid" => Background::Fluid,
                _ => Background::Color(self.color(entry)?),
            },
            None => Background::Cover,
        };
        let mut walk =
            Walk { name, section: section.clone(), shape, names: BTreeSet::new(), drawn: BTreeSet::new() };
        let wide = self.drawing(&mut walk, &section, None, 0)?;
        self.check_required(&walk, &section, &wide)?;
        let narrow = self.narrow(&mut walk)?;

        for entry in section.entries().filter(|e| e.table().is_some() && !walk.drawn.contains(e.key)) {
            self.warn(entry.key_at, format!("nothing in {} draws \"{}\"", section.path, entry.key));
        }
        let own_keys = [GRID_KEYS, &["narrow", "background", "padding", "align", "valign"]].concat();
        for entry in section.entries().filter(|e| e.table().is_none()) {
            self.check_key(&section, entry, &own_keys)?;
        }
        Ok(Some(View { background, wide, narrow }))
    }

    fn narrow(&mut self, walk: &mut Walk<'a>) -> Read<Vec<(f32, Drawing)>> {
        let Some(list) = walk.section.get("narrow") else { return Ok(Vec::new()) };
        let path = format!("[[{}.narrow]]", walk.name);
        let not_a_list = |reader: &Self| reader.problem(list.key_at, format!("write \"narrow\" as {path}"));
        let mut narrow: Vec<(f32, Drawing)> = Vec::new();
        for item in list.value.get_ref().as_array().ok_or_else(|| not_a_list(self))? {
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
            if section.get("layout").is_some() {
                self.check_required(walk, &section, &drawing)?;
            }
            narrow.push((below, drawing));
        }
        narrow.sort_by(|(a, _), (b, _)| a.total_cmp(b));
        Ok(narrow)
    }

    /// Without these a theme could lock the user out.
    fn check_required(&self, walk: &Walk<'a>, section: &Section<'a>, drawing: &Drawing) -> Read<()> {
        if walk.name != "main" {
            return Ok(());
        }
        let missing = if !has(drawing, &|piece| piece.element == Element::Content) {
            "no \"content\""
        } else if !has(drawing, &|piece| matches!(&piece.options, Options::Controls(b) if b.contains(&Button::Play))) {
            "no \"controls\" with a \"play\" button"
        } else if !has(drawing, &|piece| matches!(piece.element, Element::Nav | Element::Settings)) {
            "neither \"nav\" nor \"settings\""
        } else {
            return Ok(());
        };
        let at = section.get("layout").map_or(section.at, |layout| layout.key_at);
        Err(self.problem(at, format!("{} has {missing}", section.path)))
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
        }
        let layout = narrow
            .and_then(|narrow| narrow.get("layout"))
            .or_else(|| section.get("layout"))
            .ok_or_else(|| self.problem(section.at, format!("{} needs a \"layout\"", section.path)))?;
        let (width, height, areas) =
            parse_layout(self.string(layout)?).map_err(|text| self.problem(layout.key_at, text))?;
        let columns = self.tracks("columns", width, section, narrow, layout, &areas)?;
        let rows = self.tracks("rows", height, section, narrow, layout, &areas)?;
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
        Ok(Drawing { columns, rows, column_gap: column_gap?, row_gap: row_gap?, padding, align, valign, cells })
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
                Element::Tabs | Element::Close => walk.name == "detail",
                _ => true,
            };
            if !has_place {
                return Err(self.problem(at, format!("\"{name}\" has no place in {}", walk.section.path)));
            }
            let section = section.unwrap_or(Section { path, table: None, at });
            return self.piece(walk, element, &section).map(What::Piece);
        }

        let Some(section) = section.filter(|section| section.get("layout").is_some()) else {
            let text = match closest(first, words_of::<Element>()) {
                Some(word) => format!("did you mean \"{word}{}\"?", &name[first.len()..]),
                None => format!("and there is no {path} with a \"layout\""),
            };
            return Err(self.problem(at, format!("\"{name}\" is not an element, {text}")));
        };
        if depth == MAX_DEPTH {
            return Err(self.problem(at, format!("\"{name}\" is a group four deep, three are allowed")));
        }
        self.check_keys(&section, &[GRID_KEYS, STYLE_KEYS].concat())?;
        let mut style = self.style(&section, None, walk.shape)?;
        let inner = self.drawing(walk, &section, None, depth + 1)?;
        let is_controls = |cell: &Cell| matches!(&cell.what, What::Piece(p) if p.element == Element::Controls);
        if walk.name == "main" && inner.cells.iter().any(is_controls) {
            style.click = style.click.or(Some(Click::Detail));
        }
        Ok(What::Group(Box::new(inner), GroupStyle(style)))
    }

    pub fn placement(&self, section: &Section<'a>, valign: Align) -> Read<([Length; 4], Align, Align)> {
        let padding = section.get("padding").map_or(Ok([Length::Points(0.0); 4]), |entry| self.padding(entry))?;
        let align = section.get("align").map_or(Ok(Align::Start), |entry| self.word(entry, &[]))?;
        let valign = section.get("valign").map_or(Ok(valign), |entry| self.word(entry, &[]))?;
        Ok((padding, align, valign))
    }
}

/// Single values, and what to say about them.
impl<'a> Reader<'a> {
    pub fn problem(&self, at: usize, text: impl AsRef<str>) -> Problem {
        let line = self.lines.partition_point(|start| *start <= at);
        Problem { line, text: old::clip(text.as_ref(), 200) }
    }

    pub fn later(&self, at: usize, word: &str) -> Problem {
        self.problem(at, format!("\"{word}\" needs a newer version of Oxytide"))
    }

    pub fn warn(&mut self, at: usize, text: String) {
        self.warnings.push(self.problem(at, text));
    }

    /// The place of a word in a layout, or of the layout if escapes hide the word.
    fn word_at(&self, layout: Entry<'a>, word: &str) -> usize {
        let span = layout.value.span();
        let raw = &self.text[span.clone()];
        let ends = |c: Option<char>| c.is_none_or(|c| c.is_whitespace() || c == '"' || c == '\'');
        raw.match_indices(word)
            .find(|(at, _)| ends(raw[..*at].chars().next_back()) && ends(raw[at + word.len()..].chars().next()))
            .map_or(layout.key_at, |(at, _)| span.start + at)
    }

    pub fn check_keys(&mut self, section: &Section<'a>, known: &[&str]) -> Read<()> {
        section.entries().try_for_each(|entry| self.check_key(section, entry, known))
    }

    fn check_key(&mut self, section: &Section<'a>, entry: Entry<'a>, known: &[&str]) -> Read<()> {
        let key = entry.key;
        if known.contains(&key) {
            return Ok(());
        }
        if LATER_KEYS.contains(&key) {
            return Err(self.later(entry.key_at, key));
        }
        let elsewhere = [GRID_KEYS, STYLE_KEYS, TEXT_KEYS, OPTION_KEYS].concat();
        let text = if elsewhere.contains(&key) {
            format!("\"{key}\" does nothing in {}", section.path)
        } else {
            let hint = closest(key, known.iter().copied()).map(|word| format!(", did you mean \"{word}\"?"));
            format!("\"{key}\" is not a key of {}{}", section.path, hint.unwrap_or_default())
        };
        self.warn(entry.key_at, text);
        Ok(())
    }

    fn section(&self, parent: &Section<'a>, key: &str, path: &str) -> Read<Option<Section<'a>>> {
        let Some(entry) = parent.get(key) else { return Ok(None) };
        let table = entry
            .table()
            .ok_or_else(|| self.problem(entry.key_at, format!("\"{key}\" must be a section")))?;
        Ok(Some(Section { path: path.to_owned(), table: Some(table), at: entry.key_at }))
    }

    pub fn string(&self, entry: Entry<'a>) -> Read<&'a str> {
        let text = entry.value.get_ref().as_str();
        text.ok_or_else(|| self.problem(entry.value_at(), format!("\"{}\" must be text in quotes", entry.key)))
    }

    pub fn boolean(&self, entry: Entry<'a>) -> Read<bool> {
        let value = entry.value.get_ref().as_bool();
        value.ok_or_else(|| self.problem(entry.value_at(), format!("\"{}\" must be true or false", entry.key)))
    }

    pub fn number(&self, entry: Entry<'a>, limits: RangeInclusive<f32>) -> Read<f32> {
        entry.number().filter(|number| limits.contains(number)).ok_or_else(|| {
            let (from, to) = limits.into_inner();
            self.problem(entry.value_at(), format!("\"{}\" must be a number from {from} to {to}", entry.key))
        })
    }

    fn items(&self, entry: Entry<'a>) -> Read<Vec<Entry<'a>>> {
        let list = entry.value.get_ref().as_array();
        let list = list
            .ok_or_else(|| self.problem(entry.value_at(), format!("\"{}\" must be a list", entry.key)))?;
        Ok(list.iter().map(|value| Entry { value, ..entry }).collect())
    }

    fn pick(&self, entry: Entry<'a>, words: &[&str], later: &[&str]) -> Read<usize> {
        let text = self.string(entry)?;
        if let Some(at) = words.iter().position(|word| *word == text) {
            return Ok(at);
        }
        if later.contains(&text) {
            return Err(self.later(entry.value_at(), text));
        }
        let quoted: Vec<String> = words.iter().map(|word| format!("\"{word}\"")).collect();
        let choice = match quoted.split_last() {
            Some((last, rest)) if !rest.is_empty() => format!("{} or {last}", rest.join(", ")),
            _ => quoted.concat(),
        };
        Err(self.problem(entry.value_at(), format!("\"{text}\" is not a value of \"{}\", use {choice}", entry.key)))
    }

    pub fn word<T: Word>(&self, entry: Entry<'a>, later: &[&str]) -> Read<T> {
        let words: Vec<&str> = words_of::<T>().collect();
        Ok(T::WORDS[self.pick(entry, &words, later)?].1)
    }

    pub fn words<T: Word + PartialEq>(&self, entry: Entry<'a>, later: &[&str]) -> Read<Vec<T>> {
        let mut list = Vec::new();
        for item in self.items(entry)? {
            let word = self.word(item, later)?;
            if list.contains(&word) {
                let text = format!("\"{}\" is in \"{}\" twice", self.string(item)?, entry.key);
                return Err(self.problem(item.value_at(), text));
            }
            list.push(word);
        }
        Ok(list)
    }

    /// For a key that has one value so far.
    pub fn only(&self, section: &Section<'a>, key: &str, now: &str, later: &[&str]) -> Read<()> {
        section.get(key).map_or(Ok(()), |entry| self.pick(entry, &[now], later).map(drop))
    }

    pub fn size(&self, entry: Entry<'a>) -> Read<Size> {
        let text = match (entry.value.get_ref(), entry.number()) {
            (DeValue::String(text), _) => text.to_string(),
            (_, Some(number)) => number.to_string(),
            _ => {
                let text = format!("\"{}\" must be a size such as 12 or \"5vh\"", entry.key);
                return Err(self.problem(entry.value_at(), text));
            }
        };
        parse_size(&text).map_err(|text| self.problem(entry.value_at(), text))
    }

    fn length(&self, entry: Entry<'a>) -> Read<Length> {
        match self.size(entry)? {
            Size::Fixed(length) => Ok(length),
            _ => {
                let text = format!("\"{}\" is not a length, write it like 12, \"5vh\" or \"3%\"", self.string(entry)?);
                Err(self.problem(entry.value_at(), text))
            }
        }
    }

    fn padding(&self, entry: Entry<'a>) -> Read<[Length; 4]> {
        let items = if entry.value.get_ref().is_array() { self.items(entry)? } else { vec![entry] };
        let lengths = items.into_iter().map(|item| self.length(item)).collect::<Read<Vec<_>>>()?;
        match lengths[..] {
            [all] => Ok([all; 4]),
            [ends, sides] => Ok([ends, sides, ends, sides]),
            [top, right, bottom, left] => Ok([top, right, bottom, left]),
            _ => Err(self.problem(
                entry.key_at,
                "\"padding\" takes one value, two (top and bottom, sides) or four (top, right, bottom, left)",
            )),
        }
    }

    fn hex(&self, entry: Entry<'a>) -> Read<Color32> {
        let text = self.string(entry)?;
        old::parse_hex(text).map_err(|_| {
            self.problem(entry.value_at(), format!("\"{text}\" is not a colour, write it like \"#a6e3a1\""))
        })
    }
}

fn has(drawing: &Drawing, test: &dyn Fn(&Piece) -> bool) -> bool {
    drawing.cells.iter().any(|cell| match &cell.what {
        What::Group(inner, _) => has(inner, test),
        What::Piece(piece) => test(piece),
    })
}

/// The word at most two letters away.
fn closest<'w>(text: &str, words: impl Iterator<Item = &'w str>) -> Option<&'w str> {
    words
        .map(|word| (letters_apart(text, word), word))
        .filter(|(apart, _)| *apart <= 2)
        .min_by_key(|(apart, _)| *apart)
        .map(|(_, word)| word)
}

/// The Levenshtein distance.
fn letters_apart(a: &str, b: &str) -> usize {
    let mut row: Vec<usize> = (0..=b.chars().count()).collect();
    for (y, from) in a.chars().enumerate() {
        let mut corner = row[0];
        row[0] = y + 1;
        for (x, to) in b.chars().enumerate() {
            let changed = corner + usize::from(from != to);
            corner = row[x + 1];
            row[x + 1] = changed.min(corner + 1).min(row[x] + 1);
        }
    }
    row[b.chars().count()]
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use eframe::egui::{pos2, vec2, Color32, Rect, Vec2};

    use super::super::layout::{arrange, Align, Cell, Length, Size, What};
    use super::super::old;
    use super::super::parts::{Button, Click, ColorName, Drag, Element, Font, Note, Options, Piece, Role, Style, TextSize};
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
                Vec2::splat(size.fixed(room.min_elem(), window).expect("a cover has a size"))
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

    #[track_caller]
    fn compare(now: &BTreeMap<String, Rect>, before: &[(&str, Rect)], at: &str) {
        for (name, rect) in before {
            let now = now.get(*name).unwrap_or_else(|| panic!("{at}: {name} is missing"));
            assert!(near(*now, *rect, 0.01), "{at} {name}: {now:?}, was {rect:?}");
        }
    }

    const WINDOWS: [(f32, f32); 4] = [(960.0, 600.0), (1080.0, 720.0), (1440.0, 900.0), (1920.0, 1080.0)];

    /// Header, library, page, queue panel and player bar as `App::update` placed them before.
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

    /// `mid_rect`, `left_rect` and `right_rect` as `player_bar` had them, and what it put into the middle.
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

    /// `cover_rect`, `text_rect` and `right` as `now_playing_view` had them.
    fn now_playing_before(w: f32, h: f32) -> [(&'static str, Rect); 3] {
        let [(_, header), .., (_, bar)] = before(w, h, 0.0, false);
        let card = Rect::from_min_max(pos2(12.0, header.bottom() + 12.0), pos2(w - 12.0, bar.top() - 12.0));
        let mut area = card.shrink2(vec2(8.0 + 18.0, 18.0));
        // The row with the tabs, egui's space below it, and `add_space`.
        area.min.y += 38.0 + 7.0 + 6.0;

        let left_w = area.width() * 0.5;
        let size = (left_w - 40.0).min(area.height() - 110.0).clamp(180.0, 620.0);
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
        assert_eq!(group(main, "words").0.valign, Align::Center);
        assert_eq!(group(main, "top").1.radius, None);

        let cover = piece(main, "cover");
        assert_eq!(cover.options, Options::Cover { size: Size::Fixed(Length::Points(56.0)), effects: false });
        assert_eq!((cover.style.radius, cover.style.border), (Some(8.0), None));
        let status = piece(main, "status");
        assert_eq!(status.options, Options::Status(vec![Note::Crossfade, Note::Jam]));
        assert_eq!((status.style.size, status.style.color), (Some(TextSize::Points(10.5)), role(Role::Accent)));
        assert_eq!((status.style.align, status.style.valign), (Align::Start, Align::Center));
        assert_eq!(piece(main, "title").style.font, Some(Font::Strong));
        let side = piece(main, "controls-side");
        assert_eq!(side.options, Options::Controls(vec![Button::Like, Button::Volume, Button::Queue]));
        assert_eq!((side.element, side.style.align), (Element::Controls, Align::End));

        let detail = &glass.detail.wide;
        assert_eq!(group(detail, "card").1.background, role(Role::PanelClear));
        let size = Size::Clamp(Length::Points(180.0), Length::Percent(100.0), Length::Points(620.0));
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
        assert_eq!(
            refused(&format!("{}[main.titel]\nsize = 9", SMALL.replace("settings", "titel"))),
            "line 8: \"titel\" is not an element, did you mean \"title\"?"
        );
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
    fn a_view_needs_the_page() {
        assert_eq!(refused(&SMALL.replace("content\n", "")), "line 5: [main] has no \"content\"");
        assert_eq!(refused("format = 2\nname = \"x\"\n[main]\npadding = 3"), "line 3: [main] needs a \"layout\"");
        accepted("[detail]\nlayout = \"title\"");
    }

    #[test]
    fn unknown_keys_are_warnings() {
        let design = accepted(
            "paddding = 3\nradius = 4\n[main.controls]\ncolour = \"text\"\nfont = \"text\"\nwobble = 1\n\
             [main.settings]\nborder = 2\n[shape]\ngap = 3\nblur = 1\n[colors]\nhue = 3\n[motion]\namount = 1\n[fonts]\n[extra]\n",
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
                "line 23: \"motion\" needs a newer version of Oxytide",
                "line 25: \"fonts\" needs a newer version of Oxytide",
                "line 26: \"extra\" is not a key of a theme",
            ]
        );
        assert_eq!(design.shape, Shape { gap: 3.0, ..glass().shape });
        assert_eq!(piece(&design.main.wide, "settings").style.border, None);
    }

    #[test]
    fn a_section_that_two_drawings_share_warns_once() {
        let narrow = "[[main.narrow]]\nbelow = 900\nlayout = \"settings content controls\"\n";
        let design = accepted(&format!("{narrow}[main.settings]\nwobble = 1"));
        assert_eq!(warnings(&design), ["line 14: \"wobble\" is not a key of [main.settings]"]);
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
             [[main.narrow]]\nbelow = 900\nlayout = \"content controls settings\\ntitle title title\"\n\
             [[main.narrow]]\nbelow = 640\ncolumns = [\"30\", \"1fr\", \"50\"]\n";
        let main = read(&format!("{text}{more}")).unwrap().main;
        let [(_, small), (_, medium)] = &main.narrow[..] else { panic!("{:?}", main.narrow) };

        assert_eq!(names(medium), ["content", "controls", "settings", "title"]);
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
        let detail = |name: &str| (format!("[detail]\nlayout = \"{name}-2\""), 11, name.to_owned());
        let key = |section: &str, line: &str, word: &str| (format!("[{section}]\n{line}"), 11, word.to_owned());
        let cases = [
            detail("relief"),
            detail("timeline"),
            detail("levels"),
            ("background = \"flood\"".to_owned(), 10, "flood".to_owned()),
            key("main.content", "rows = \"covers\"", "covers"),
            key("main.settings", "follow = \"flood\"", "follow"),
            key("main.settings", "color = \"light 80%\"", "light"),
            key("colors", "recipe = \"duo\"", "duo"),
            key("colors", "dark = \"#123\"", "dark"),
            key("colors", "text = \"#123\"", "text"),
            ("[detail]\nlayout = \"tabs\"\n[detail.tabs]\nstyle = \"drawer\"".to_owned(), 13, "drawer".to_owned()),
            ("[detail]\nlayout = \"lyrics\"\n[detail.lyrics]\nstyle = \"line\"".to_owned(), 13, "line".to_owned()),
            ("[detail]\nlayout = \"title\"\n[detail.title]\nsize = \"fit\"".to_owned(), 13, "fit".to_owned()),
            ("[detail]\nlayout = \"cover\"\n[detail.cover]\nsize = \"fit\"".to_owned(), 13, "fit".to_owned()),
            ("[detail]\nlayout = \"status\"\n[detail.status]\nshow = [\"quality\"]".to_owned(), 13, "quality".to_owned()),
        ];
        for (more, line, word) in cases {
            assert_eq!(small_refused(&more), format!("line {line}: \"{word}\" needs a newer version of Oxytide"), "{more}");
        }
        for (line, word) in [("style = \"text\"", "text"), ("show = [\"home\"]", "show")] {
            let text = format!("{}[main.nav]\n{line}", SMALL.replace("settings", "nav"));
            assert_eq!(refused(&text), format!("line 11: \"{word}\" needs a newer version of Oxytide"));
        }
        assert_eq!(refused("format = 3\nname = \"x\""), "line 1: \"format = 3\" needs a newer version of Oxytide");
    }

    #[test]
    fn a_missing_view_comes_from_the_default_theme() {
        let nothing = read("format = 2\nname = \"Nothing\"").unwrap();
        assert_eq!(nothing, Design { name: "Nothing".into(), author: String::new(), description: String::new(), ..glass().clone() });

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
            small_refused(&format!("rows = [9, 9, 9]\n{narrow}{layout}")),
            "line 13: \"rows\" has 3 entries, the layout has 1 rows"
        );
        let sizes = accepted(&format!("{narrow}{layout}")).main;
        assert_eq!((sizes.wide.rows.len(), sizes.narrow[0].1.rows.len()), (3, 1));

        assert_eq!(small_refused("columns = \"1fr\""), "line 10: \"columns\" must be a list");
        assert_eq!(small_refused("rows = [\"1fr\",\n9,\n\"12px\"]"), "line 12: \"12px\" is not a size");
        assert_eq!(small_refused("rows = [9, 9, -4]"), "line 10: \"-4\" is not a size");
    }

    #[test]
    fn auto_of_a_name_must_find_it_in_the_same_drawing() {
        accepted("rows = [\"auto(controls)\", 9, 9]");
        let problem = "\"auto(title)\" names nothing in this layout";
        let foot = "[main.foot]\nlayout = \"title\"";
        let text = SMALL.replace("settings\n", "settings\nfoot\n");
        assert_eq!(refused(&format!("{text}rows = [9, 9, 9,\n\"auto(title)\"]\n{foot}")), format!("line 12: {problem}"));

        let text = SMALL.replace("settings\n", "settings\ntitle\n");
        let narrow = "[[main.narrow]]\nbelow = 900\nlayout = \"content\\ncontrols\\nsettings\\ncover\"";
        assert_eq!(refused(&format!("{text}rows = [9, 9, 9, \"auto(title)\"]\n{narrow}")), format!("line 14: {problem}"));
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
        assert_eq!(group(&main, "foot").1.click, Some(Click::Detail));
        assert_eq!(piece(&main, "cover").style.click, Some(Click::Detail));
        assert_eq!((piece(&main, "title").style.click, piece(&main, "title").style.drag), (None, None));

        let main = foot("click = \"none\"\ndrag = \"seek\"\n[main.cover]\nclick = \"play\"\ndrag = \"none\"");
        assert_eq!((group(&main, "foot").1.click, group(&main, "foot").1.drag), (Some(Click::None), Some(Drag::Seek)));
        assert_eq!(piece(&main, "cover").style.click, Some(Click::Play));
        assert_eq!(piece(&main, "cover").style.drag, Some(Drag::None));

        let detail = accepted("[detail]\nlayout = \"foot\"\n[detail.foot]\nlayout = \"controls cover\"").detail.wide;
        assert_eq!((group(&detail, "foot").1.click, piece(&detail, "cover").style.click), (None, None));
    }

    #[test]
    fn options_are_checked() {
        let controls = |line: &str| small(&format!("[main.controls]\n{line}"));
        let default = [Button::Shuffle, Button::Previous, Button::Play, Button::Next, Button::Repeat];
        assert_eq!(piece(&accepted("").main.wide, "controls").options, Options::Controls(default.to_vec()));
        assert_eq!(
            controls("buttons = [\"play\", \"stop\"]").unwrap_err().to_string(),
            "line 11: \"stop\" is not a value of \"buttons\", use \"shuffle\", \"previous\", \"play\", \"next\", \
             \"repeat\", \"like\", \"volume\" or \"queue\""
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
            "line 13: \"1fr\" is not the size of a cover, write it like 56, \"80%\" or \"clamp(180, 100%, 620)\""
        );
        assert_eq!(cover("effects = 1").unwrap_err().to_string(), "line 13: \"effects\" must be true or false");
        assert_eq!(
            detail("title", "size = 0").unwrap_err().to_string(),
            "line 13: \"size\" must be a number from 1 to 400"
        );
        detail("tabs", "style = \"switch\"").unwrap();
        detail("lyrics", "style = \"column\"").unwrap();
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

    #[test]
    fn broken_files_never_crash_the_reader() {
        let use_it = |text: &str| match read(text) {
            Ok(design) => {
                for view in [&design.main, &design.detail] {
                    place(view, 700.0, 500.0, 1.0, true);
                }
                true
            }
            Err(problem) => {
                assert!(problem.line >= 1 && problem.line <= 1 + text.matches('\n').count(), "{problem}");
                false
            }
        };
        for end in 0..GLASS.len() {
            if let Some(cut) = GLASS.get(..end) {
                use_it(cut);
            }
        }

        let mut state: u64 = 0x9e37_79b9_7f4a_7c15;
        let mut random = |below: usize| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state % below as u64) as usize
        };
        let mut still_good = 0;
        for _ in 0..20_000 {
            let mut bytes = GLASS.as_bytes().to_vec();
            for _ in 0..=random(4) {
                let at = random(bytes.len());
                // Bytes from the file itself get past the TOML parser more often than any others.
                bytes[at] = if random(4) == 0 { random(256) as u8 } else { GLASS.as_bytes()[random(GLASS.len())] };
            }
            still_good += usize::from(use_it(&String::from_utf8_lossy(&bytes)));
        }
        assert!((500..19_500).contains(&still_good), "{still_good} of 20,000 copies were accepted");
    }
}
