//! Single values of a theme file, and what to say about them.

use std::collections::BTreeSet;
use std::fmt;
use std::ops::RangeInclusive;

use eframe::egui::Color32;
use toml::de::{DeTable, DeValue};
use toml::Spanned;

use super::layout::{parse_size, Align, Length, Size};
use super::old;

pub const GRID_KEYS: &[&str] = &["layout", "columns", "rows", "column_gap", "row_gap"];
/// Not one of the `GRID_KEYS`: those cannot be names of areas, and a file may have an area of this name.
pub const SCROLLED_KEY: &str = "rows_scrolled";
/// For groups and elements alike.
pub const STYLE_KEYS: &[&str] =
    &["background", "radius", "border", "border_color", "padding", "align", "valign", "click", "drag"];
pub const TEXT_KEYS: &[&str] = &["color", "font", "size"];
const OPTION_KEYS: &[&str] = &["show", "buttons", "effects", "style", "follow", "playhead"];
const LATER_KEYS: &[&str] = &[];

pub type Read<T> = Result<T, Problem>;

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub struct Problem {
    /// 0 for the whole file.
    pub line: usize,
    pub text: String,
}

impl Problem {
    pub fn of_file(text: impl AsRef<str>) -> Self {
        Self { line: 0, text: old::clip(text.as_ref(), 200) }
    }
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.line {
            0 => f.write_str(&self.text),
            line => write!(f, "line {line}: {}", self.text),
        }
    }
}

/// Sections and lists inside each other. Everything that walks through a file afterwards goes one step down
/// its stack for each.
pub(super) const MAX_NESTING: usize = 16;

/// The sections of a file, and the first mistake in its TOML.
pub fn parse(text: &str) -> Read<(DeTable<'_>, Option<toml::de::Error>)> {
    let (file, mistakes) = DeTable::parse_recoverable(text);
    let file = file.into_inner();
    if let Some(at) = too_deep(&file) {
        take_apart(file);
        let why = format!("sections and lists are nested too deeply here, {MAX_NESTING} levels are allowed");
        return Err(Reader::new(text).problem(at, why));
    }
    Ok((file, mistakes.into_iter().next()))
}

/// Where the first section or list is that is nested too deeply.
fn too_deep(file: &DeTable) -> Option<usize> {
    let mut level: Vec<&Spanned<DeValue>> = file.values().collect();
    for _ in 0..MAX_NESTING {
        level = level
            .into_iter()
            .flat_map(|value| match value.get_ref() {
                DeValue::Table(table) => table.values().collect(),
                DeValue::Array(list) => list.iter().collect(),
                _ => Vec::new(),
            })
            .collect();
    }
    level.into_iter().filter(|value| value.get_ref().is_table() || value.get_ref().is_array()).map(|value| value.span().start).min()
}

/// Level by level: `toml` allows thousands, and dropping them as a whole can overflow the stack.
fn take_apart(file: DeTable) {
    let mut level: Vec<Spanned<DeValue>> = file.into_iter().map(|(_, value)| value).collect();
    while !level.is_empty() {
        level = level
            .into_iter()
            .flat_map(|value| match value.into_inner() {
                DeValue::Table(table) => table.into_iter().map(|(_, value)| value).collect(),
                DeValue::Array(list) => list.into_iter().collect(),
                _ => Vec::new(),
            })
            .collect();
    }
}

/// A closed set of words that a theme file picks from.
pub trait Word: Copy + 'static {
    const WORDS: &'static [(&'static str, Self)];
}

macro_rules! words {
    ($(#[$note:meta])* $name:ident { $($variant:ident = $word:literal),+ $(,)? }) => {
        $(#[$note])*
        #[derive(Clone, Copy, PartialEq, Eq, Debug)]
        pub enum $name {
            $($variant),+
        }

        impl Word for $name {
            const WORDS: &'static [(&'static str, Self)] = &[$(($word, Self::$variant)),+];
        }
    };
}

pub(super) use words;

impl Word for Align {
    const WORDS: &'static [(&'static str, Self)] =
        &[("start", Self::Start), ("center", Self::Center), ("end", Self::End)];
}

pub fn words_of<T: Word>() -> impl Iterator<Item = &'static str> {
    T::WORDS.iter().map(|(word, _)| *word)
}

pub fn find<T: Word>(text: &str) -> Option<T> {
    T::WORDS.iter().find(|(word, _)| *word == text).map(|(_, value)| *value)
}

pub struct Reader<'a> {
    text: &'a str,
    /// Where each line starts.
    lines: Vec<usize>,
    /// Drawings can share a section, and its warnings with it.
    pub warnings: BTreeSet<Problem>,
    /// The file has the recipe "duo".
    pub duo: bool,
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
    pub path: String,
    /// `None` if the file has no such section.
    pub table: Option<&'a DeTable<'a>>,
    pub at: usize,
}

impl<'a> Entry<'a> {
    pub fn value_at(self) -> usize {
        self.value.span().start
    }

    pub fn table(self) -> Option<&'a DeTable<'a>> {
        self.value.get_ref().as_table()
    }

    pub fn number(self) -> Option<f32> {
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
    pub fn entries(&self) -> impl Iterator<Item = Entry<'a>> {
        self.table.into_iter().flatten().map(|(key, value)| Entry { key: key.get_ref(), key_at: key.span().start, value })
    }

    /// The view that this is one of the parts of. All of them are written side by side, whatever is in what.
    pub fn view(&self) -> Option<&str> {
        let (view, _) = self.path.trim_start_matches('[').split_once('.')?;
        ["main", "detail"].contains(&view).then_some(view)
    }

    pub fn get(&self, key: &str) -> Option<Entry<'a>> {
        let (key, value) = self.table?.get_key_value(key)?;
        Some(Entry { key: key.get_ref(), key_at: key.span().start, value })
    }
}

impl<'a> Reader<'a> {
    pub fn new(text: &'a str) -> Self {
        let lines = std::iter::once(0).chain(text.match_indices('\n').map(|(at, _)| at + 1)).collect();
        Self { text, lines, warnings: BTreeSet::new(), duo: false }
    }

    pub fn problem(&self, at: usize, text: impl AsRef<str>) -> Problem {
        let line = self.lines.partition_point(|start| *start <= at);
        Problem { line, text: old::clip(text.as_ref(), 200) }
    }

    pub fn later(&self, at: usize, word: &str) -> Problem {
        self.problem(at, format!("\"{word}\" needs a newer version of Oxytide"))
    }

    pub fn warn(&mut self, at: usize, text: String) {
        self.warnings.insert(self.problem(at, text));
    }

    /// The place of a word in a layout, or of the layout if escapes hide the word.
    pub fn word_at(&self, layout: Entry<'a>, word: &str) -> usize {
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

    pub fn check_key(&mut self, section: &Section<'a>, entry: Entry<'a>, known: &[&str]) -> Read<()> {
        let key = entry.key;
        if known.contains(&key) {
            return Ok(());
        }
        if LATER_KEYS.contains(&key) {
            return Err(self.later(entry.key_at, key));
        }
        let elsewhere = [GRID_KEYS, &[SCROLLED_KEY], STYLE_KEYS, TEXT_KEYS, OPTION_KEYS].concat();
        let is_section = entry.table().is_some();
        let can_be_named = is_section && key != "narrow" && (key == SCROLLED_KEY || !elsewhere.contains(&key));
        let place = section.view().filter(|_| can_be_named).map(|view| format!(", write it as [{view}.{key}]"));
        let similar = || closest(key, known.iter().copied()).map(|word| format!(", did you mean \"{word}\"?"));
        let hint = place.or_else(similar);
        let text = if elsewhere.contains(&key) && !(is_section && hint.is_some()) {
            format!("\"{key}\" does nothing in {}", section.path)
        } else {
            format!("\"{key}\" is not a key of {}{}", section.path, hint.unwrap_or_default())
        };
        self.warn(entry.key_at, text);
        Ok(())
    }

    pub fn section(&self, parent: &Section<'a>, key: &str, path: &str) -> Read<Option<Section<'a>>> {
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

    pub fn items(&self, entry: Entry<'a>) -> Read<Vec<Entry<'a>>> {
        let list = entry.value.get_ref().as_array();
        let list = list
            .ok_or_else(|| self.problem(entry.value_at(), format!("\"{}\" must be a list", entry.key)))?;
        Ok(list.iter().map(|value| Entry { value, ..entry }).collect())
    }

    fn pick(&self, entry: Entry<'a>, words: &[&str]) -> Read<usize> {
        let text = self.string(entry)?;
        if let Some(at) = words.iter().position(|word| *word == text) {
            return Ok(at);
        }
        let quoted: Vec<String> = words.iter().map(|word| format!("\"{word}\"")).collect();
        let choice = match quoted.split_last() {
            Some((last, rest)) if !rest.is_empty() => format!("{} or {last}", rest.join(", ")),
            _ => quoted.concat(),
        };
        Err(self.problem(entry.value_at(), format!("\"{text}\" is not a value of \"{}\", use {choice}", entry.key)))
    }

    pub fn word<T: Word>(&self, entry: Entry<'a>) -> Read<T> {
        let words: Vec<&str> = words_of::<T>().collect();
        Ok(T::WORDS[self.pick(entry, &words)?].1)
    }

    pub fn words<T: Word + PartialEq>(&self, entry: Entry<'a>) -> Read<Vec<T>> {
        let mut list = Vec::new();
        for item in self.items(entry)? {
            let word = self.word(item)?;
            if list.contains(&word) {
                let text = format!("\"{}\" is in \"{}\" twice", self.string(item)?, entry.key);
                return Err(self.problem(item.value_at(), text));
            }
            list.push(word);
        }
        Ok(list)
    }

    pub fn size(&self, entry: Entry<'a>) -> Read<Size> {
        let text = match (entry.value.get_ref(), entry.number()) {
            (DeValue::String(text), _) => text.to_string(),
            (DeValue::Float(number), _) => number.as_str().to_owned(),
            (_, Some(number)) => number.to_string(),
            _ => {
                let text = format!("\"{}\" must be a size such as 12 or \"5vh\"", entry.key);
                return Err(self.problem(entry.value_at(), text));
            }
        };
        parse_size(&text).map_err(|text| self.problem(entry.value_at(), text))
    }

    pub fn length(&self, entry: Entry<'a>) -> Read<Length> {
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

    pub fn placement(&self, section: &Section<'a>, valign: Align) -> Read<([Length; 4], Align, Align)> {
        let padding = section.get("padding").map_or(Ok([Length::Points(0.0); 4]), |entry| self.padding(entry))?;
        let align = section.get("align").map_or(Ok(Align::Start), |entry| self.word(entry))?;
        let valign = section.get("valign").map_or(Ok(valign), |entry| self.word(entry))?;
        Ok((padding, align, valign))
    }

    pub fn hex(&self, entry: Entry<'a>) -> Read<Color32> {
        let text = self.string(entry)?;
        old::parse_hex(text).map_err(|_| {
            self.problem(entry.value_at(), format!("\"{text}\" is not a colour, write it like \"#a6e3a1\""))
        })
    }
}

/// The word at most two letters away.
pub fn closest<'w>(text: &str, words: impl Iterator<Item = &'w str>) -> Option<&'w str> {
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
    use super::*;

    #[test]
    fn a_similar_word_is_at_most_two_letters_away() {
        for (a, b, apart) in [
            ("title", "title", 0), ("titel", "title", 2), ("bar", "nav", 2), ("bar", "tabs", 3), ("", "nav", 3),
            ("ab", "ba", 2), ("queue", "que", 2), ("seek", "seeks", 1), ("foot", "home", 3),
        ] {
            assert_eq!((letters_apart(a, b), letters_apart(b, a)), (apart, apart), "{a} {b}");
        }
        assert_eq!(closest("foot", ["home", "nav"].into_iter()), None);
        assert_eq!(closest("titl", ["tabs", "title"].into_iter()), Some("title"));
    }

    #[test]
    fn the_same_warning_is_kept_once() {
        let mut reader = Reader::new("a\nb");
        for at in [2, 0, 2, 2] {
            reader.warn(at, "again".to_owned());
        }
        assert_eq!(reader.warnings.len(), 2);
    }
}
