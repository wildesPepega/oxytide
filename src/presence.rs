//! What the Discord status says, and how to write it yourself: the texts are templates with
//! `{variables}` that are filled in from the song that plays.

use serde::{Deserialize, Serialize};

/// The texts of the status and what is shown around them. All of them are templates.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(from = "StoredFormat")]
pub struct DiscordFormat {
    /// "Listening to …" on the profile (and in the member list when `status` says so).
    pub name: String,
    /// First line.
    pub details: String,
    /// Second line.
    pub state: String,
    /// Shown when the mouse is on the cover.
    pub hover: String,
    pub button_label: String,
    pub show_button: bool,
    /// The running clock / progress bar.
    pub show_time: bool,
    /// Which text the member list shows after "Listening to".
    pub status: StatusLine,
}

impl Default for DiscordFormat {
    fn default() -> Self {
        Self {
            name: "TIDAL".into(),
            details: "{title}".into(),
            state: "{artist}".into(),
            hover: "{release}".into(),
            button_label: "Listen on TIDAL".into(),
            show_button: true,
            show_time: true,
            status: StatusLine::State,
        }
    }
}

/// The text the member list (and the friends list) shows after "Listening to".
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum StatusLine {
    /// The status name.
    Name,
    /// The first line.
    Details,
    /// The second line.
    State,
}

/// A format as the settings file holds it. Files from before `status` existed showed the name
/// in the member list and on the profile alike: they keep their member list line and say
/// "TIDAL" on the profile, unless the name is a text of its own.
#[derive(Deserialize)]
#[serde(default)]
struct StoredFormat {
    name: String,
    details: String,
    state: String,
    hover: String,
    button_label: String,
    show_button: bool,
    show_time: bool,
    /// Kept loose: a value this version does not know must not cost the whole settings file.
    status: Option<serde_json::Value>,
}

impl Default for StoredFormat {
    fn default() -> Self {
        let d = DiscordFormat::default();
        // what older versions used when the file had no name
        Self { name: "{artist}".into(), details: d.details, state: d.state, hover: d.hover, button_label: d.button_label, show_button: d.show_button, show_time: d.show_time, status: None }
    }
}

impl From<StoredFormat> for DiscordFormat {
    fn from(s: StoredFormat) -> Self {
        let known = s.status.and_then(|v| serde_json::from_value::<StatusLine>(v).ok());
        let (name, status) = match known {
            Some(status) => (s.name, status),
            None if s.name == s.state => ("TIDAL".into(), StatusLine::State),
            None if s.name == s.details => ("TIDAL".into(), StatusLine::Details),
            None => (s.name, StatusLine::Name),
        };
        Self { name, details: s.details, state: s.state, hover: s.hover, button_label: s.button_label, show_button: s.show_button, show_time: s.show_time, status }
    }
}

/// The texts of the status for one song, as Discord gets them.
#[derive(Debug, Clone, PartialEq)]
pub struct Texts {
    pub name: String,
    pub details: String,
    /// Empty: there is no second line.
    pub state: String,
    /// What the member list shows: never an empty line.
    pub status: StatusLine,
}

impl Texts {
    /// The text after "Listening to" in the member list.
    pub fn member_line(&self) -> &str {
        match self.status {
            StatusLine::Name => &self.name,
            StatusLine::Details => &self.details,
            StatusLine::State => &self.state,
        }
    }
}

impl DiscordFormat {
    /// Fills in the templates; an empty name or first line becomes the song title.
    pub fn texts(&self, info: &Info) -> Texts {
        let or_title = |template: &str| {
            let rendered = render(template, info);
            if rendered.is_empty() { info.title.clone() } else { rendered }
        };
        let state = render(&self.state, info);
        // Discord gets no second line when it is empty, so the member list shows the first
        let status = if self.status == StatusLine::State && state.is_empty() { StatusLine::Details } else { self.status };
        Texts { name: or_title(&self.name), details: or_title(&self.details), state, status }
    }
}

/// What is known about the album of a song besides what the song itself carries.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AlbumMeta {
    /// `SINGLE`, `EP`, `ALBUM` …
    pub kind: Option<String>,
    pub year: String,
    pub tracks: u32,
}

/// Everything the variables can say about a song.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Info {
    pub title: String,
    /// All artists, joined with ", ".
    pub artist: String,
    pub main_artist: String,
    pub album: String,
    pub duration: i64,
    pub track_no: u32,
    pub quality: String,
    pub explicit: bool,
    pub meta: AlbumMeta,
}

/// The variables with a short description, for the settings page.
pub const VARIABLES: &[(&str, &str)] = &[
    ("title", "Song title"),
    ("artist", "All artists, separated by commas"),
    ("main_artist", "The first artist"),
    ("album", "Album, EP or single name"),
    ("release", "Single, EP: name or Album: name"),
    ("type", "Single, EP or Album"),
    ("year", "Release year"),
    ("tracks", "Number of tracks on the release"),
    ("track_no", "Track number on the release"),
    ("duration", "Length, like 3:46"),
    ("quality", "Hi-Res, Lossless, High …"),
    ("explicit", "\"Explicit\" for explicit songs"),
];

/// "Single", "EP: Name" or "Album: Name". Without the release's type a release named like the
/// song counts as a single.
pub fn release_label(kind: Option<&str>, album: &str, track_title: &str) -> String {
    let album = album.trim();
    match kind_label(kind, album, track_title) {
        "Single" => "Single".to_string(),
        "EP" if !album.is_empty() => format!("EP: {album}"),
        "Album" if !album.is_empty() => format!("Album: {album}"),
        _ => String::new(),
    }
}

/// "Single", "EP" or "Album" ("" when there is no album at all).
pub fn kind_label(kind: Option<&str>, album: &str, track_title: &str) -> &'static str {
    let album = album.trim();
    let plain = |t: &str| {
        let t = t.to_lowercase();
        t.trim().trim_end_matches("- single").trim_end_matches("(single)").trim().to_string()
    };
    match kind.map(str::to_uppercase).as_deref() {
        Some("SINGLE") => "Single",
        Some("EP") => "EP",
        Some(_) if !album.is_empty() => "Album",
        Some(_) => "",
        None if album.is_empty() => "",
        None if plain(album) == plain(track_title) => "Single",
        None => "Album",
    }
}

/// A readable name for TIDAL's quality codes.
pub fn quality_label(code: &str) -> String {
    match code.to_uppercase().as_str() {
        "HI_RES_LOSSLESS" => "Hi-Res Lossless".into(),
        "HI_RES" => "Hi-Res".into(),
        "LOSSLESS" => "Lossless".into(),
        "HIGH" => "High".into(),
        "LOW" => "Low".into(),
        "" => String::new(),
        other => other.to_string(),
    }
}

fn value(name: &str, i: &Info) -> Option<String> {
    let duration = |secs: i64| format!("{}:{:02}", secs / 60, secs % 60);
    Some(match name {
        "title" => i.title.clone(),
        "artist" => i.artist.clone(),
        "main_artist" => i.main_artist.clone(),
        "album" => i.album.clone(),
        "release" => release_label(i.meta.kind.as_deref(), &i.album, &i.title),
        "type" => kind_label(i.meta.kind.as_deref(), &i.album, &i.title).to_string(),
        "year" => i.meta.year.clone(),
        "tracks" => if i.meta.tracks > 0 { i.meta.tracks.to_string() } else { String::new() },
        "track_no" => if i.track_no > 0 { i.track_no.to_string() } else { String::new() },
        "duration" => duration(i.duration.max(0)),
        "quality" => quality_label(&i.quality),
        "explicit" => if i.explicit { "Explicit".into() } else { String::new() },
        _ => return None,
    })
}

/// Fill the `{variables}` of a template. `{{` and `}}` are literal braces; a variable that does
/// not exist stays as it is, so a typo is visible in the preview.
pub fn render(template: &str, info: &Info) -> String {
    let mut out = String::with_capacity(template.len() + 16);
    let mut chars = template.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '{' if chars.peek() == Some(&'{') => {
                chars.next();
                out.push('{');
            }
            '}' if chars.peek() == Some(&'}') => {
                chars.next();
                out.push('}');
            }
            '{' => {
                let mut name = String::new();
                let mut closed = false;
                for n in chars.by_ref() {
                    if n == '}' {
                        closed = true;
                        break;
                    }
                    name.push(n);
                }
                if let Some(v) = closed.then(|| value(name.trim().to_lowercase().as_str(), info)).flatten() { out.push_str(&v) } else {
                    out.push('{');
                    out.push_str(&name);
                    if closed {
                        out.push('}');
                    }
                }
            }
            other => out.push(other),
        }
    }
    // tidy: no doubled or dangling spaces where a variable came out empty
    let mut tidy = String::with_capacity(out.len());
    let mut space = false;
    for c in out.trim().chars() {
        if c == ' ' {
            if !space {
                tidy.push(c);
            }
            space = true;
        } else {
            space = false;
            tidy.push(c);
        }
    }
    tidy
}

#[cfg(test)]
mod tests {
    use std::fmt::Write as _;
    use super::*;

    fn song() -> Info {
        Info {
            title: "Slow Voltage".into(),
            artist: "Neon Orchard, Kite Harbor".into(),
            main_artist: "Neon Orchard".into(),
            album: "Static Bloom".into(),
            duration: 226,
            track_no: 3,
            quality: "HI_RES_LOSSLESS".into(),
            explicit: false,
            meta: AlbumMeta { kind: Some("ALBUM".into()), year: "2024".into(), tracks: 11 },
        }
    }

    #[test]
    fn the_default_format_shows_artist_title_and_release() {
        let f = DiscordFormat::default();
        let i = song();
        assert_eq!(render(&f.name, &i), "TIDAL");
        assert_eq!(render(&f.details, &i), "Slow Voltage");
        assert_eq!(render(&f.state, &i), "Neon Orchard, Kite Harbor");
        assert_eq!(render(&f.hover, &i), "Album: Static Bloom");
    }

    #[test]
    fn fills_every_variable() {
        let i = song();
        let all: String = VARIABLES.iter().fold(String::new(), |mut all, (n, _)| {
            let _ = write!(all, "{{{n}}}|");
            all
        });
        assert_eq!(
            render(&all, &i),
            "Slow Voltage|Neon Orchard, Kite Harbor|Neon Orchard|Static Bloom|Album: Static Bloom|Album|2024|11|3|3:46|Hi-Res Lossless||"
        );
    }

    #[test]
    fn variables_are_case_insensitive_and_may_have_spaces() {
        assert_eq!(render("{ TITLE } ({Year})", &song()), "Slow Voltage (2024)");
    }

    #[test]
    fn unknown_variables_and_loose_braces_stay_visible() {
        assert_eq!(render("{titel} and {title", &song()), "{titel} and {title");
        assert_eq!(render("a } b", &song()), "a } b");
    }

    #[test]
    fn doubled_braces_are_literal() {
        assert_eq!(render("{{title}} = {title}", &song()), "{title} = Slow Voltage");
    }

    #[test]
    fn an_empty_variable_leaves_no_gaps() {
        let mut i = song();
        i.meta.year.clear();
        assert_eq!(render("{title}  ·  {year}  ·  {album}", &i), "Slow Voltage · · Static Bloom");
        assert_eq!(render("  {year}  ", &i), "");
        i.explicit = true;
        assert_eq!(render("{title} {explicit}", &i), "Slow Voltage Explicit");
    }

    #[test]
    fn the_release_line_says_single_ep_or_album() {
        assert_eq!(release_label(Some("SINGLE"), "Midnight Signals - Single", "Midnight Signals"), "Single");
        assert_eq!(release_label(Some("EP"), "Soft Circuitry", "Slow Voltage"), "EP: Soft Circuitry");
        assert_eq!(release_label(Some("ALBUM"), "Static Bloom", "Slow Voltage"), "Album: Static Bloom");
        assert_eq!(release_label(Some("album"), "Static Bloom", "x"), "Album: Static Bloom");
        assert_eq!(release_label(Some("COMPILATION"), "Best Of", "x"), "Album: Best Of");
        assert_eq!(release_label(None, "Paper Lanterns", "Paper Lanterns"), "Single");
        assert_eq!(release_label(None, "Paper Lanterns (Single)", "paper lanterns"), "Single");
        assert_eq!(release_label(None, "Static Bloom", "Golden Static"), "Album: Static Bloom");
        assert_eq!(release_label(None, "", "Golden Static"), "");
        assert_eq!(release_label(Some("EP"), "", "x"), "");
    }

    #[test]
    fn a_format_survives_the_settings_file_and_older_files_without_it() {
        let f = DiscordFormat { details: "{title} · {main_artist}".into(), show_time: false, ..DiscordFormat::default() };
        let text = serde_json::to_string(&f).unwrap();
        assert_eq!(serde_json::from_str::<DiscordFormat>(&text).unwrap(), f);
        // missing fields fall back to the defaults
        let partial: DiscordFormat = serde_json::from_str(r#"{"details":"x"}"#).unwrap();
        assert_eq!(partial.details, "x");
        assert_eq!(partial.state, "{artist}");
        assert!(partial.show_button);
    }

    #[test]
    fn the_default_says_tidal_on_the_profile_and_the_artist_in_the_member_list() {
        let f = DiscordFormat::default();
        assert_eq!(f.name, "TIDAL");
        assert_eq!(f.status, StatusLine::State);
        assert_eq!(f.state, "{artist}");
    }

    #[test]
    fn an_older_file_keeps_its_member_list_line_and_says_tidal_on_the_profile() {
        // the name was the second line: that line goes to the member list
        let f: DiscordFormat = serde_json::from_str(r#"{"name":"{artist}","details":"{title}","state":"{artist}"}"#).unwrap();
        assert_eq!((f.name.as_str(), f.status), ("TIDAL", StatusLine::State));
        // the name was the first line
        let f: DiscordFormat = serde_json::from_str(r#"{"name":"{title}","details":"{title}","state":"{artist}"}"#).unwrap();
        assert_eq!((f.name.as_str(), f.status), ("TIDAL", StatusLine::Details));
        // a text of its own stays the name, and the member list keeps showing it
        let f: DiscordFormat = serde_json::from_str(r#"{"name":"{album} on repeat","details":"{title}","state":"{artist}"}"#).unwrap();
        assert_eq!((f.name.as_str(), f.status), ("{album} on repeat", StatusLine::Name));
        // a file without any of them had the old defaults
        let f: DiscordFormat = serde_json::from_str("{}").unwrap();
        assert_eq!(f, DiscordFormat::default());
    }

    #[test]
    fn a_chosen_member_list_line_is_never_changed_again() {
        let f = DiscordFormat { name: "{artist}".into(), status: StatusLine::Name, ..DiscordFormat::default() };
        let text = serde_json::to_string(&f).unwrap();
        assert_eq!(serde_json::from_str::<DiscordFormat>(&text).unwrap(), f);
    }

    #[test]
    fn an_unknown_member_list_line_does_not_break_the_settings() {
        let f: DiscordFormat = serde_json::from_str(r#"{"name":"{artist}","state":"{artist}","status":"Sideways"}"#).unwrap();
        assert_eq!((f.name.as_str(), f.status), ("TIDAL", StatusLine::State));
        let f: DiscordFormat = serde_json::from_str(r#"{"status":7}"#).unwrap();
        assert_eq!(f.status, StatusLine::State);
    }

    #[test]
    fn the_member_list_falls_back_to_the_first_line_when_the_second_is_empty() {
        let f = DiscordFormat { state: String::new(), ..DiscordFormat::default() };
        let t = f.texts(&song());
        assert_eq!(t.status, StatusLine::Details);
        assert_eq!(t.member_line(), "Slow Voltage");
        let t = DiscordFormat::default().texts(&song());
        assert_eq!((t.name.as_str(), t.member_line()), ("TIDAL", "Neon Orchard, Kite Harbor"));
    }
}
