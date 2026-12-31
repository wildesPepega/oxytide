//! What a drawing is made of: the elements, their style and their options, and how a file says them.

use std::ops::RangeInclusive;

use eframe::egui::Color32;

use super::layout::{Align, Length, Size};
use super::old::parse_hex;
use super::reader::{find, words, Entry, Problem, Read, Reader, Section, Word, STYLE_KEYS};

pub const RADIUS: RangeInclusive<f32> = 0.0..=64.0;
pub const BORDER: RangeInclusive<f32> = 0.0..=8.0;
pub const TEXT_SIZE: RangeInclusive<f32> = 1.0..=400.0;
/// The name of a page. A theme's own fonts have room for letters as large as this in the font texture.
pub(super) const NAME_SIZE: RangeInclusive<f32> = 1.0..=64.0;
/// The background that is no colour.
pub const FLOOD: &str = "flood";
pub const PLAYHEAD: f32 = 0.34;
pub(super) const PLAYHEAD_SHARES: RangeInclusive<f32> = 0.2..=0.5;

words!(Element {
    Content = "content",
    Nav = "nav",
    Home = "home",
    Search = "search",
    Settings = "settings",
    Cover = "cover",
    Title = "title",
    Artist = "artist",
    Time = "time",
    Status = "status",
    Controls = "controls",
    Seek = "seek",
    Lyrics = "lyrics",
    Queue = "queue",
    Relief = "relief",
    Timeline = "timeline",
    Levels = "levels",
    Tabs = "tabs",
    Close = "close",
});

words!(Font { Text = "text", Strong = "strong", Display = "display" });

words!(Click { Detail = "detail", Play = "play", None = "none" });

words!(Drag { Seek = "seek", None = "none" });

words!(Button {
    Shuffle = "shuffle",
    Previous = "previous",
    Play = "play",
    Next = "next",
    Repeat = "repeat",
    Like = "like",
    Volume = "volume",
    Queue = "queue",
    Detail = "detail",
});

words!(Note { Quality = "quality", Rate = "rate", Crossfade = "crossfade", Jam = "jam" });

pub(super) const DEFAULT_BUTTONS: [Button; 5] = [Button::Shuffle, Button::Previous, Button::Play, Button::Next, Button::Repeat];
pub(super) const DEFAULT_NOTES: [Note; 2] = [Note::Crossfade, Note::Jam];

words!(
    /// The songs of a page: today's list, or lower rows with smaller covers.
    Rows { Text = "text", Covers = "covers" }
);

words!(
    /// The library with its covers, folded or with names, or only words.
    NavStyle { Covers = "covers", Text = "text" }
);

words!(
    /// What a `nav` of words leads to. The library is a few playlists of it.
    NavPart {
        Home = "home",
        Search = "search",
        Playlists = "playlists",
        Mixes = "mixes",
        Artists = "artists",
        Settings = "settings",
        Library = "library",
    }
);

/// What a text `nav` shows when its section has no `show`.
pub const DEFAULT_SHOW: [NavPart; 5] = [NavPart::Home, NavPart::Search, NavPart::Playlists, NavPart::Settings, NavPart::Library];

words!(
    /// Fields around the buttons, or only icons.
    ControlsStyle { Round = "round", Plain = "plain" }
);

words!(Follow { Flood = "flood" });

words!(SeekStyle { Bar = "bar", Line = "line" });

words!(LyricsStyle { Column = "column", Line = "line" });

words!(
    /// Lyrics or credits: in the `lyrics` column of the view, or in the drawer.
    TabsStyle { Switch = "switch", Drawer = "drawer" }
);

words!(
    /// The colours of a [`Look`](super::Look).
    Role {
        Background = "background",
        OnAccent = "on_accent",
        Text = "text",
        TextDim = "text_dim",
        TextWeak = "text_weak",
        Card = "card",
        CardHover = "card_hover",
        Line = "line",
        Edge = "edge",
        Glare = "glare",
        Accent = "accent",
        AccentDim = "accent_dim",
        Panel = "panel",
        PanelClear = "panel_clear",
        PanelSolid = "panel_solid",
        Danger = "danger",
        Warn = "warn",
        Ok = "ok",
        MenuEdge = "menu_edge",
        CodeGround = "code_ground",
        SignInText = "sign_in_text",
    }
);

words!(
    /// The colours of a [`Duo`](super::color::Duo).
    Shade { Dark = "dark", Mid = "mid", Light = "light" }
);

/// What a file says about the roles in `[colors]`.
pub type Roles = Vec<(Role, ColorRef)>;

/// What a file says once for all backgrounds and gaps.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Shape {
    pub radius: f32,
    pub gap: f32,
    pub border: f32,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum ColorName {
    Hex(Color32),
    Role(Role),
    /// Only with the recipe "duo".
    Shade(Shade),
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct ColorRef {
    pub base: ColorName,
    /// 0 to 1, on top of the opacity the colour has itself.
    pub opacity: f32,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum TextSize {
    Points(f32),
    /// The largest one that fits into the area.
    Fit,
    /// [`Fit`](Self::Fit) once the area is known.
    Fitted(f32),
}

#[derive(Clone, PartialEq, Debug)]
pub struct Style {
    pub font: Option<Font>,
    pub size: Option<TextSize>,
    pub color: Option<ColorRef>,
    pub background: Option<ColorRef>,
    pub border_color: Option<ColorRef>,
    /// Set if there is a `background`, and always for a cover.
    pub radius: Option<f32>,
    /// Set if there is a `background`.
    pub border: Option<f32>,
    /// Top, right, bottom, left.
    pub padding: [Length; 4],
    pub align: Align,
    pub valign: Align,
    /// `None` leaves the click to the group around it, `Some(Click::None)` swallows it.
    pub click: Option<Click>,
    pub drag: Option<Drag>,
}

/// Padding and alignment are the same as in the group's [`Drawing`](super::layout::Drawing).
#[derive(Clone, PartialEq, Debug)]
pub struct GroupStyle(pub Style);

#[derive(Clone, PartialEq, Debug)]
pub struct Piece {
    pub element: Element,
    pub style: Style,
    pub options: Options,
}

#[derive(Clone, PartialEq, Debug)]
pub enum Options {
    None,
    Cover {
        /// The longest side, never `auto` or `fr`; `%` is of the smaller side of the room, and a cover
        /// does not get larger than that.
        size: Size,
        effects: bool,
    },
    Status(Vec<Note>),
    Controls {
        buttons: Vec<Button>,
        style: ControlsStyle,
    },
    Content(Rows),
    Nav {
        style: NavStyle,
        /// Always [`DEFAULT_SHOW`] with [`NavStyle::Covers`].
        show: Vec<NavPart>,
    },
    Time {
        /// It goes with the front of the flood.
        follows_flood: bool,
    },
    Seek {
        style: SeekStyle,
    },
    Lyrics(LyricsStyle),
    Tabs(TabsStyle),
    Timeline {
        /// Its share of the width, where it stands still.
        playhead: f32,
    },
}

impl Element {
    /// Besides the ones that others have too.
    pub fn own_keys(self) -> &'static [&'static str] {
        match self {
            Element::Cover => &["size", "effects"],
            Element::Status => &["show"],
            Element::Controls => &["buttons", "style"],
            Element::Nav => &["style", "show"],
            Element::Tabs | Element::Lyrics | Element::Seek => &["style"],
            Element::Content => &["rows", "size"],
            Element::Time => &["follow"],
            Element::Timeline => &["playhead"],
            _ => &[],
        }
    }
}

impl Piece {
    pub fn has_play(&self) -> bool {
        matches!(&self.options, Options::Controls { buttons, .. } if buttons.contains(&Button::Play))
    }

    /// Whether this is a `nav` with that part in it.
    pub fn leads_to(&self, part: NavPart) -> bool {
        matches!(&self.options, Options::Nav { show, .. } if show.contains(&part))
    }

    /// Whether it gets as high (`is_row`) or as wide as its area, whatever that is.
    pub fn fills(&self, is_row: bool) -> bool {
        self.is_large(is_row)
            || match (self.element, &self.options) {
                (Element::Relief | Element::Timeline, _) => true,
                (Element::Cover, Options::Cover { size, .. }) => size.is_share(),
                (Element::Search | Element::Seek, _) => !is_row,
                _ => self.style.size == Some(TextSize::Fit),
            }
    }

    /// Whether it should get all the room there is, because it is a list or a page.
    pub fn is_large(&self, is_row: bool) -> bool {
        match (self.element, &self.options) {
            (Element::Content, _) | (Element::Lyrics, Options::Lyrics(LyricsStyle::Column)) => true,
            (Element::Nav | Element::Queue, _) => is_row,
            _ => false,
        }
    }

    pub fn font(&self) -> Font {
        let default = if matches!(self.element, Element::Title | Element::Lyrics) { Font::Strong } else { Font::Text };
        self.style.font.unwrap_or(default)
    }
}

impl Style {
    pub fn plain(valign: Align) -> Self {
        Self {
            font: None,
            size: None,
            color: None,
            background: None,
            border_color: None,
            radius: None,
            border: None,
            padding: [Length::Points(0.0); 4],
            align: Align::Start,
            valign,
            click: None,
            drag: None,
        }
    }
}

impl<'a> Reader<'a> {
    /// `is_flooded`: the view has the flood behind it.
    pub fn piece(&mut self, element: Element, section: &Section<'a>, shape: Shape, is_flooded: bool) -> Read<Piece> {
        let can_fit = matches!(element, Element::Title | Element::Artist | Element::Time);
        let is_text = can_fit || matches!(element, Element::Status | Element::Lyrics);
        let mut keys = STYLE_KEYS.to_vec();
        if element != Element::Cover {
            keys.push("color");
        }
        if is_text {
            keys.extend(["font", "size"]);
        }
        keys.extend(element.own_keys());
        self.check_keys(section, &keys)?;

        let mut style = self.style(section, Some(element), shape)?;
        if element != Element::Cover {
            style.color = section.get("color").map(|entry| self.color(entry)).transpose()?;
        }
        if is_text {
            style.font = section.get("font").map(|entry| self.word(entry)).transpose()?;
            style.size = section.get("size").map(|entry| self.text_size(entry, can_fit)).transpose()?;
        }
        if element == Element::Content {
            style.size = section.get("size").map(|entry| self.number(entry, NAME_SIZE)).transpose()?.map(TextSize::Points);
        }
        let options = self.options(section, element, is_flooded)?;
        if options == Options::Lyrics(LyricsStyle::Column) {
            for entry in ["font", "size"].into_iter().filter_map(|key| section.get(key)) {
                self.warn(entry.key_at, format!("\"{}\" does nothing in {} without style = \"line\"", entry.key, section.path));
            }
            (style.font, style.size) = (None, None);
        }
        Ok(Piece { element, style, options })
    }

    fn options(&mut self, section: &Section<'a>, element: Element, is_flooded: bool) -> Read<Options> {
        let path = &section.path;
        match element {
            Element::Cover => {
                let whole = Size::Fixed(Length::Percent(100.0));
                let size = section.get("size").map_or(Ok(whole), |entry| self.cover_size(entry))?;
                let effects = section.get("effects").map_or(Ok(false), |entry| self.boolean(entry))?;
                if let Some(entry) = section.get("effects").filter(|_| effects && is_flooded) {
                    let text = format!("\"effects\" does nothing in {path} while [main] has background = \"flood\"");
                    self.warn(entry.key_at, text);
                }
                Ok(Options::Cover { size, effects: effects && !is_flooded })
            }
            Element::Status => {
                let notes = section.get("show").map(|entry| self.words(entry)).transpose()?;
                Ok(Options::Status(notes.unwrap_or_else(|| DEFAULT_NOTES.to_vec())))
            }
            Element::Controls => {
                let buttons = section.get("buttons").map(|entry| self.words(entry)).transpose()?;
                let buttons = buttons.unwrap_or_else(|| DEFAULT_BUTTONS.to_vec());
                let style = section.get("style").map_or(Ok(ControlsStyle::Round), |entry| self.word(entry))?;
                Ok(Options::Controls { buttons, style })
            }
            Element::Nav => {
                let style = section.get("style").map_or(Ok(NavStyle::Covers), |entry| self.word(entry))?;
                let show = section.get("show").map(|entry| Ok((entry, self.words(entry)?))).transpose()?;
                let all = || DEFAULT_SHOW.to_vec();
                let show = match show {
                    Some((entry, _)) if style == NavStyle::Covers => {
                        self.warn(entry.key_at, format!("\"show\" does nothing in {path} without style = \"text\""));
                        all()
                    }
                    Some((_, show)) => show,
                    None => all(),
                };
                Ok(Options::Nav { style, show })
            }
            Element::Time => {
                let follow = section.get("follow").map(|entry| self.word(entry).map(|Follow::Flood| entry)).transpose()?;
                if let Some(entry) = follow.filter(|_| !is_flooded) {
                    let needed = if section.view() == Some("main") { " without background = \"flood\" in [main]" } else { "" };
                    self.warn(entry.key_at, format!("\"follow\" does nothing in {path}{needed}"));
                }
                Ok(Options::Time { follows_flood: follow.is_some() && is_flooded })
            }
            Element::Timeline => {
                let playhead = section.get("playhead").map_or(Ok(PLAYHEAD), |entry| self.playhead(entry))?;
                Ok(Options::Timeline { playhead })
            }
            Element::Content => {
                Ok(Options::Content(section.get("rows").map_or(Ok(Rows::Text), |entry| self.word(entry))?))
            }
            Element::Tabs => {
                Ok(Options::Tabs(section.get("style").map_or(Ok(TabsStyle::Switch), |entry| self.word(entry))?))
            }
            Element::Seek => {
                let style = section.get("style").map_or(Ok(SeekStyle::Bar), |entry| self.word(entry))?;
                Ok(Options::Seek { style })
            }
            Element::Lyrics => {
                Ok(Options::Lyrics(section.get("style").map_or(Ok(LyricsStyle::Column), |entry| self.word(entry))?))
            }
            _ => Ok(Options::None),
        }
    }

    /// `element` is `None` for a group.
    pub fn style(&mut self, section: &Section<'a>, element: Option<Element>, shape: Shape) -> Read<Style> {
        let plain = Style::plain(if element.is_some() { Align::Center } else { Align::Start });
        let (padding, align, valign) = self.placement(section, plain.valign)?;
        let background = section.get("background").map(|entry| self.color(entry)).transpose()?;
        let border_color = section.get("border_color").map(|entry| self.color(entry)).transpose()?;
        let radius = section.get("radius").map_or(Ok(shape.radius), |entry| self.number(entry, RADIUS))?;
        let border = section.get("border").map_or(Ok(shape.border), |entry| self.number(entry, BORDER))?;
        let is_filled = background.is_some();
        let is_round = is_filled || element == Some(Element::Cover);
        for (key, counts) in [("radius", is_round), ("border", is_filled), ("border_color", is_filled)] {
            if let Some(entry) = section.get(key).filter(|_| !counts) {
                self.warn(entry.key_at, format!("\"{key}\" does nothing without a \"background\""));
            }
        }
        Ok(Style {
            background,
            border_color: border_color.filter(|_| is_filled),
            radius: is_round.then_some(radius),
            border: is_filled.then_some(border),
            padding,
            align,
            valign,
            click: section.get("click").map(|entry| self.word(entry)).transpose()?,
            drag: section.get("drag").map(|entry| self.word(entry)).transpose()?,
            ..plain
        })
    }

    fn text_size(&self, entry: Entry<'a>, can_fit: bool) -> Read<TextSize> {
        let (from, to) = TEXT_SIZE.into_inner();
        match entry.value.get_ref().as_str() {
            Some("fit") if can_fit => Ok(TextSize::Fit),
            Some("fit") => {
                let text = format!("\"fit\" is only for \"title\", \"artist\" and \"time\", write a number from {from} to {to}");
                Err(self.problem(entry.value_at(), text))
            }
            _ => self.number(entry, TEXT_SIZE).map(TextSize::Points),
        }
    }

    fn playhead(&self, entry: Entry<'a>) -> Read<f32> {
        let share = entry.value.get_ref().as_str().and_then(percent);
        share.filter(|share| PLAYHEAD_SHARES.contains(share)).ok_or_else(|| {
            let text = "\"playhead\" must be a share of the width from \"20%\" to \"50%\", such as \"34%\"";
            self.problem(entry.value_at(), text)
        })
    }

    fn cover_size(&self, entry: Entry<'a>) -> Read<Size> {
        if entry.value.get_ref().as_str() == Some("fit") {
            let text = "\"fit\" is not the size of a cover, leave \"size\" out and it fills its area";
            return Err(self.problem(entry.value_at(), text));
        }
        match self.size(entry)? {
            size @ (Size::Fixed(_) | Size::Clamp(..)) => Ok(size),
            _ => {
                let example = "write it like 56, \"80%\" or \"clamp(180, 50%, 620)\"";
                let text = format!("\"{}\" is not the size of a cover, {example}", self.string(entry)?);
                Err(self.problem(entry.value_at(), text))
            }
        }
    }

    pub fn color(&self, entry: Entry<'a>) -> Read<ColorRef> {
        self.color_of(entry, |name| find(name).map(ColorName::Role), "accent")
    }

    /// A colour in `[colors]`, where the roles are only being made.
    pub fn role(&self, entry: Entry<'a>) -> Read<ColorRef> {
        self.color_of(entry, |_| None, "light")
    }

    pub fn needs_duo(&self, at: usize, word: &str) -> Problem {
        self.problem(at, format!("\"{word}\" needs recipe = \"duo\" in [colors]"))
    }

    pub fn flood_is_no_color(&self, at: usize) -> Problem {
        self.problem(at, format!("\"{FLOOD}\" is only a background of [main]"))
    }

    fn color_of(&self, entry: Entry<'a>, role: impl Fn(&str) -> Option<ColorName>, example: &str) -> Read<ColorRef> {
        let text = self.string(entry)?;
        if text == FLOOD {
            return Err(self.flood_is_no_color(entry.value_at()));
        }
        let (name, opacity) = match text.trim().split_once(char::is_whitespace) {
            Some((name, opacity)) => (name, percent(opacity.trim())),
            None => (text.trim(), Some(1.0)),
        };
        if name == FLOOD {
            let problem = format!("\"{text}\" must be just \"{FLOOD}\", and only as the background of [main]");
            return Err(self.problem(entry.value_at(), problem));
        }
        let shade = find(name).map(ColorName::Shade);
        if shade.is_some() && !self.duo {
            return Err(self.needs_duo(entry.value_at(), name));
        }
        let hex = || parse_hex(name).ok().map(ColorName::Hex);
        match (shade.or_else(|| role(name)).or_else(hex), opacity) {
            (Some(base), Some(opacity)) => Ok(ColorRef { base, opacity }),
            _ => {
                let example = format!("write it like \"#a6e3a1\" or \"{example} 80%\"");
                Err(self.problem(entry.value_at(), format!("\"{text}\" is not a colour, {example}")))
            }
        }
    }
}

fn percent(text: &str) -> Option<f32> {
    let share: f32 = text.strip_suffix('%')?.parse().ok()?;
    (0.0..=100.0).contains(&share).then_some(share / 100.0)
}
