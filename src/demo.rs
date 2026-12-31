//! Debug builds only: `OXYTIDE_DEMO=1` replaces the network with made-up
//! music (invented artists, albums, playlists, lyrics and generated cover art)
//! so the app can be photographed for the README without anyone's account.

use std::collections::HashMap;
use std::path::Path;
use std::sync::mpsc::Sender;
use std::sync::OnceLock;

use image::RgbaImage;
use tokio::sync::mpsc::Receiver as CmdReceiver;

use crate::beat::{Grid, Shape};
use crate::config::Settings;
use crate::envelope::{self, Envelope, PER_SECOND};
use crate::lrclib::{self, Answer};
use crate::model::{Album, Artist, ArtistPage, CreditGroup, Entry, Lyrics, Playlist, PlaylistCreator, Saved, SavedKind, SearchResults, Track};
use crate::net::{added_message, created_message, Cmd, Ev};
use crate::pulse::Pulse;
use crate::tidal::Added;

pub fn enabled() -> bool {
    std::env::var_os("OXYTIDE_DEMO").is_some()
}

/// Nothing is played, so nothing feeds what moves with the music.
pub fn is_silent() -> bool {
    enabled() && std::env::var_os("OXYTIDE_DEMO_STREAM").is_none()
}

/// The settings of the demo person: signed in, nothing that talks to the outside.
pub fn settings(mut cfg: Settings) -> Settings {
    cfg.access_token = "demo".into();
    cfg.refresh_token = "demo".into();
    cfg.user_id = Some(1);
    cfg.user_name = "Alex".into();
    cfg.country_code = "US".into();
    cfg.discord = false;
    cfg.media_keys = false;
    // `OXYTIDE_DEMO_TRAY=1`: with the tray icon, to try closing to the tray
    cfg.tray = std::env::var_os("OXYTIDE_DEMO_TRAY").is_some();
    cfg.link_handler = false;
    cfg.check_updates = false;
    cfg.auto_update = false;
    cfg.overlay = false;
    cfg.overlay_api = false;
    // without a test stream there is nothing to load
    cfg.whole_waveform &= std::env::var_os("OXYTIDE_DEMO_STREAM").is_some();
    cfg.shuffle = false;
    cfg.volume = 0.8;
    // a gentle smile curve, so the equalizer has something to show
    cfg.eq.enabled = true;
    for (band, gain) in cfg.eq.bands.iter_mut().zip([5.0, 4.0, 2.5, 0.5, -1.0, -0.5, 1.5, 3.0, 4.0, 4.5]) {
        band.gain_db = gain;
    }
    cfg.last_track = None;
    cfg.last_source = None;
    cfg.last_list = None;
    cfg
}

// ------------------------------------------------------------------ catalog

/// (artist, [(album title, kind)]) — all invented.
const ARTISTS: &[(&str, &[(&str, &str)])] = &[
    ("Neon Orchard", &[("Static Bloom", "ALBUM"), ("Afterglow Avenue", "ALBUM"), ("Soft Circuitry", "EP"), ("Paper Lanterns", "SINGLE")]),
    ("Velvet Static", &[("Night Shift", "ALBUM"), ("Low Light Love", "ALBUM"), ("Dial Tone", "SINGLE")]),
    ("Kite Harbor", &[("Salt & Signal", "ALBUM"), ("Harbor Lights", "EP"), ("Open Water", "SINGLE")]),
    ("Marlow & the Tides", &[("Slow Current", "ALBUM"), ("Undertow", "ALBUM"), ("Driftwood", "SINGLE")]),
    ("Glass Meridian", &[("Cartography of Rain", "ALBUM"), ("Quiet Machines", "EP"), ("Northbound", "SINGLE")]),
    ("Juniper Static", &[("Greenhouse Radio", "ALBUM"), ("Late Bloomers", "ALBUM"), ("Sunroom", "SINGLE")]),
    ("Night Bloom", &[("Midnight Garden", "ALBUM"), ("Moon Phases", "EP"), ("Petal Fall", "SINGLE")]),
    ("Cobalt Parade", &[("Brass & Neon", "ALBUM"), ("City Fireworks", "ALBUM"), ("Last Train Home", "SINGLE")]),
    ("Echo Valley", &[("Canyon Sessions", "ALBUM"), ("Long Way Round", "EP"), ("Dust & Gold", "SINGLE")]),
    ("Saffron Drive", &[("Highway Sunday", "ALBUM"), ("Windows Down", "ALBUM"), ("Golden Hour", "SINGLE")]),
];

const ADJECTIVES: &[&str] = &[
    "Silent", "Electric", "Golden", "Hollow", "Crimson", "Lazy", "Distant", "Burning", "Gentle", "Midnight", "Broken", "Endless", "Neon", "Faded",
    "Restless", "Quiet",
];
const NOUNS: &[&str] = &[
    "Harbor", "Skyline", "Garden", "Signal", "Compass", "River", "Mirage", "Carousel", "Lullaby", "Highway", "Horizon", "Whisper", "Orbit",
    "Meadow", "Engine", "Letters",
];

/// The n-th made-up song title (never the same twice).
fn title(n: usize) -> String {
    if n < TITLES.len() {
        TITLES[(n * 7) % TITLES.len()].to_string()
    } else {
        let k = n - TITLES.len();
        format!("{} {}", ADJECTIVES[k % ADJECTIVES.len()], NOUNS[(k / ADJECTIVES.len() + k) % NOUNS.len()])
    }
}

const TITLES: &[&str] = &[
    "Midnight Signals", "Glass Hours", "Paper Moons", "Slow Voltage", "Afterglow", "Satellite Heart", "Golden Static",
    "Tidal Pull", "Blue Hour", "Lanterns", "Wildflower Radio", "Coastline", "Neon Rain", "Quiet Machines", "Open Roads",
    "Lighthouse", "Parallel Lines", "Honey & Smoke", "Daydream Engine", "Skyline Drift", "Velvet Hours", "Echoes in Amber",
    "Moonlit Highway", "Soft Collapse", "Paper Planes", "Heatwave", "Northern Lights", "Fading Polaroids", "Orbit",
    "Slow Dancing in the Dark", "Warm Signal", "Static Bloom", "Evergreen", "City of Glass", "Low Tide", "Spark",
    "Summer Static", "Rooftops", "Afterhours", "Silver Linings", "Carousel", "Voltage", "Sundial", "Weightless",
    "Mirrors", "Wanderlight", "Late Bus Home", "Cherry Moon", "Polaroid Summer", "Meridian", "Ghost Frequencies",
    "Thunder Tea", "Canvas Sky", "Salt Air", "Backseat Stars", "Hologram", "Firefly Season", "Underwater Light",
    "Pale Gold", "Starting Over Again",
];

/// The songs come after this number.
const FIRST_SONG: u64 = 5_000_000;

struct Catalog {
    artists: Vec<Artist>,
    albums: Vec<Album>,
    /// Tracks of each album, same order as `albums`.
    album_tracks: Vec<Vec<Track>>,
}

fn cover_id(kind: char, n: u64) -> String {
    format!("{kind}{n:07x}-0000-4000-8000-00000000{n:04x}")
}

fn catalog() -> &'static Catalog {
    static CATALOG: OnceLock<Catalog> = OnceLock::new();
    CATALOG.get_or_init(|| {
        let mut artists = Vec::new();
        let mut albums = Vec::new();
        let mut album_tracks = Vec::new();
        let mut track_id = FIRST_SONG;
        let mut title_ix = 0usize;
        for (a, (name, list)) in ARTISTS.iter().enumerate() {
            let artist = Artist { id: 100 + a as u64, name: (*name).into(), picture: Some(cover_id('p', 100 + a as u64)) };
            for (b, (title, kind)) in list.iter().enumerate() {
                let id = 9_000 + (a * 10 + b) as u64;
                let count = match *kind {
                    "ALBUM" => 9 + (a + b) % 4,
                    "EP" => 5,
                    _ => 1,
                };
                let album = Album {
                    id,
                    title: (*title).into(),
                    cover: Some(cover_id('c', id)),
                    video_cover: (*kind == "ALBUM").then(|| format!("demo-video-{id}")),
                    artists: vec![artist.clone()],
                    artist: Some(artist.clone()),
                    number_of_tracks: Some(count as u32),
                    release_date: Some(format!("{}-0{}-1{}", 2019 + (a + b * 2) % 7, 1 + (a + b) % 9, b)),
                    kind: Some((*kind).into()),
                    explicit: Some(false),
                };
                let tracks = (0..count)
                    .map(|n| {
                        track_id += 1;
                        let title = if *kind == "SINGLE" { (*title).to_string() } else { self::title(title_ix) };
                        title_ix += 1;
                        Track {
                            id: track_id,
                            title,
                            duration: 150 + ((track_id * 37) % 120) as u32,
                            artist: Some(artist.clone()),
                            artists: Some(vec![artist.clone()]),
                            album: Some(album.clone()),
                            audio_quality: Some(if track_id.is_multiple_of(3) { "HI_RES_LOSSLESS" } else { "LOSSLESS" }.into()),
                            track_number: Some(n as u32 + 1),
                            image_id: None,
                            explicit: Some(track_id.is_multiple_of(7)),
                            url: None,
                            bpm: Some(tempo(track_id) as f32),
                            key: Some(key(track_id).0.into()),
                            key_scale: Some(key(track_id).1.into()),
                            ..Track::default()
                        }
                    })
                    .collect();
                albums.push(album);
                album_tracks.push(tracks);
            }
            artists.push(artist);
        }
        Catalog { artists, albums, album_tracks }
    })
}

fn all_tracks() -> Vec<Track> {
    catalog().album_tracks.iter().flatten().cloned().collect()
}

fn hash(text: &str) -> u64 {
    text.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3))
}

/// A stable pick of `count` tracks for a playlist, starting somewhere depending on its name.
fn pick_tracks(key: &str, count: usize) -> Vec<Track> {
    let all = all_tracks();
    let start = hash(key) as usize % all.len();
    let step = 3 + (hash(key) >> 8) as usize % 4;
    (0..count).map(|i| all[(start + i * step) % all.len()].clone()).collect()
}

fn playlist(uuid: &str, title: &str, description: &str, tracks: u32, creator: &str, art: u64) -> Playlist {
    Playlist {
        uuid: uuid.into(),
        title: title.into(),
        description: Some(description.into()),
        image: None,
        square_image: Some(cover_id('l', art)),
        number_of_tracks: Some(tracks),
        number_of_videos: None,
        creator: Some(PlaylistCreator { id: Some(u64::from(creator == "Alex")), name: Some(creator.into()) }),
        last_updated: None,
    }
}

/// `OXYTIDE_DEMO_PLAYLISTS=<n>`: this many more, to have something to scroll.
fn own_playlists() -> Vec<Playlist> {
    const MORE: [&str; 8] = [
        "Rainy Day Reading", "Night Bus", "Kitchen Radio", "Everything I listened to while the kitchen was being painted", "Long Way Home", "Vinyl Finds",
        "Focus II", "Slow Mornings",
    ];
    let count = std::env::var("OXYTIDE_DEMO_PLAYLISTS").ok().and_then(|count| count.parse().ok()).unwrap_or(0);
    let more = MORE.iter().cycle().zip(8..).take(count).map(|(title, n)| playlist(&format!("demo-more-{n}"), title, "", n as u32, "Alex", n));
    let mut all = vec![
        playlist("demo-late-night", "Late Night Drive", "Neon streets and slow synths", 24, "Alex", 1),
        playlist("demo-focus", "Deep Focus", "Instrumental calm for getting things done", 31, "Alex", 2),
        playlist("demo-gym", "Gym Energy", "Heavy hitters for the last set", 28, "Alex", 3),
        playlist("demo-sunday", "Sunday Morning", "Coffee, sunlight and soft guitars", 19, "Alex", 4),
        playlist("demo-roadtrip", "Road Trip 2026", "Windows down, volume up", 42, "Alex", 5),
        playlist("demo-chill", "Chill Vibes", "Easy listening for lazy afternoons", 36, "Alex", 6),
        playlist("demo-throwbacks", "Throwbacks", "The songs we never got tired of", 33, "Alex", 7),
    ];
    all.extend(more);
    all
}

pub fn home_sections() -> Vec<(String, Vec<Playlist>)> {
    let mixes = (1..=5)
        .map(|n| {
            let mut p = playlist(&format!("mix:demo{n}"), &format!("Daily Mix {n}"), ["Neon Orchard, Velvet Static and more", "Kite Harbor, Glass Meridian and more", "Night Bloom, Echo Valley and more", "Cobalt Parade, Saffron Drive and more", "Fresh finds picked for you"][n - 1], 0, "Mix", 20 + n as u64);
            p.number_of_tracks = None;
            p.creator = Some(PlaylistCreator { id: None, name: Some("Made for you".into()) });
            p
        })
        .collect();
    let popular = vec![
        playlist("demo-ed-1", "Fresh Finds", "New music worth your time", 40, "Editorial", 31),
        playlist("demo-ed-2", "Indie Chill", "Soft guitars and dreamy synths", 60, "Editorial", 32),
        playlist("demo-ed-3", "Electro Sunrise", "Warm electronics for early hours", 45, "Editorial", 33),
        playlist("demo-ed-4", "Hi-Res Highlights", "Lossless favorites, in full quality", 35, "Editorial", 34),
        playlist("demo-ed-5", "Rainy Day Jazz", "Brushed drums and low lights", 50, "Editorial", 35),
    ];
    let albums = catalog().albums.iter().filter(|a| a.kind.as_deref() == Some("ALBUM")).take(6).map(Album::as_playlist).collect();
    vec![("Made for you".into(), mixes), ("Popular playlists".into(), popular), ("New albums".into(), albums)]
}

/// One playlist, one mix and one album of those on Home, and an artist that is followed.
fn saved_lists() -> Vec<Saved> {
    let sections = home_sections();
    let entry = |section: usize, n: usize| Saved { added: Some(format!("2026-01-0{}", 3 - section)), list: sections[section].1[n].clone() };
    let artist = Saved { added: Some("2026-01-01".into()), list: catalog().artists[1].as_list() };
    vec![entry(1, 1), entry(0, 0), entry(2, 0), artist]
}

fn by_kind(saved: &[Saved]) -> Vec<(SavedKind, Vec<Saved>)> {
    SavedKind::ALL.map(|kind| (kind, saved.iter().filter(|saved| SavedKind::of(&saved.list.uuid) == kind).cloned().collect())).into()
}

pub fn tracks_for(uuid: &str) -> Vec<Track> {
    let cat = catalog();
    if let Some(id) = uuid.strip_prefix("album:").and_then(|v| v.parse::<u64>().ok()) {
        return cat.albums.iter().position(|a| a.id == id).map_or_default(|i| cat.album_tracks[i].clone());
    }
    if let Some(id) = uuid.strip_prefix("artist:").and_then(|v| v.parse::<u64>().ok()) {
        return artist_tracks(id, 10);
    }
    let count = match uuid {
        "liked" => 36,
        _ => own_playlists().iter().chain(home_sections().iter().flat_map(|(_, l)| l.iter())).find(|p| p.uuid == uuid).map_or(20, |p| p.known_track_count().unwrap_or(30).min(30) as usize),
    };
    pick_tracks(uuid, count)
}

fn artist_tracks(id: u64, count: usize) -> Vec<Track> {
    let cat = catalog();
    // a few from each release, so the list shows different covers
    let lists: Vec<&Vec<Track>> = cat
        .album_tracks
        .iter()
        .filter(|l| l.first().and_then(|t| t.artist.as_ref()).is_some_and(|a| a.id == id))
        .collect();
    (0..)
        .flat_map(|n| lists.iter().filter_map(move |l| l.get(n)))
        .take(count.min(lists.iter().map(|l| l.len()).sum()))
        .cloned()
        .collect()
}

fn search(query: &str) -> SearchResults {
    let cat = catalog();
    let q = query.to_lowercase();
    let tracks: Vec<Track> = all_tracks()
        .into_iter()
        .filter(|t| t.title.to_lowercase().contains(&q) || t.artist_name().to_lowercase().contains(&q) || t.album_title().to_lowercase().contains(&q))
        .take(12)
        .collect();
    let albums: Vec<Album> = cat.albums.iter().filter(|a| a.title.to_lowercase().contains(&q) || a.artist_names().to_lowercase().contains(&q)).take(8).cloned().collect();
    let artists: Vec<Artist> = cat.artists.iter().filter(|a| a.name.to_lowercase().contains(&q)).take(6).cloned().collect();
    let playlists: Vec<Playlist> = own_playlists().into_iter().chain(home_sections().into_iter().flat_map(|(_, l)| l)).filter(|p| !p.uuid.starts_with("mix:") && p.title.to_lowercase().contains(&q)).take(6).collect();
    SearchResults { tracks, albums, artists, playlists }
}

fn artist_page(id: u64) -> ArtistPage {
    let cat = catalog();
    let artist = cat.artists.iter().find(|a| a.id == id).cloned().unwrap_or_default();
    let mine = |kind: &str| -> Vec<Album> {
        cat.albums.iter().filter(|a| a.artist.as_ref().is_some_and(|x| x.id == id) && a.kind.as_deref() == Some(kind)).cloned().collect()
    };
    ArtistPage {
        top_tracks: artist_tracks(id, 6),
        albums: mine("ALBUM"),
        eps: mine("EP"),
        singles: mine("SINGLE"),
        compilations: Vec::new(),
        done: true,
        artist,
    }
}

/// `OXYTIDE_DEMO_LYRICS=lines`: without times for the words, as TIDAL delivers them.
fn lyrics() -> Lyrics {
    lyrics_with(std::env::var_os("OXYTIDE_DEMO_LYRICS").is_none_or(|mode| mode != "lines"))
}

pub(crate) fn lyrics_with(has_word_times: bool) -> Lyrics {
    const LINES: &[&str] = &[
        "The city hums its low electric tune",
        "while I count the lights along the avenue",
        "Every window holds a different room",
        "and every room is quietly glowing blue",
        "",
        "So send a signal, send it through the night",
        "I'll be the static that you tune into",
        "We don't need words, we don't need the light",
        "just the pulse of a song that carries us through",
        "",
        "Slow voltage in the afterglow",
        "carry me wherever the radio goes",
        "Paper moons above the overpass",
        "we are golden, we are made of glass",
        "",
        "The road goes on beyond the final sign",
        "and the dashboard paints your face in amber",
        "Hold the moment, let it overflow",
        "we'll remember it in slow motion",
        "",
        "So send a signal, send it through the night",
        "I'll be the static that you tune into",
        "Slow voltage in the afterglow",
        "carry me wherever the radio goes",
    ];
    let synced: Vec<(f64, String)> = LINES.iter().enumerate().map(|(i, l)| (8.0 + i as f64 * 6.5, (*l).to_string())).collect();
    let plain = LINES.join("\n");
    let words_of = |(i, (start, line)): (usize, &(f64, String))| {
        let next = synced.get(i + 1).map_or(f64::INFINITY, |&(at, _)| at);
        let mut at = *start;
        let word = |word: &str| {
            let from = at.min(next);
            at = from + 0.18 + 0.05 * word.chars().count() as f64;
            (from, at.min(next))
        };
        line.split_whitespace().map(word).collect()
    };
    let word_times = if has_word_times { synced.iter().enumerate().map(words_of).collect() } else { Vec::new() };
    Lyrics { plain, synced, word_times }
}

/// `OXYTIDE_DEMO_LRCLIB=<file>`: what LRCLIB answers for every song.
fn word_lyrics(file: Option<&Path>) -> Answer {
    let record = file.and_then(|file| lrclib::read(&std::fs::read(file).ok()?));
    record.map_or(Answer::Missing, |record| Answer::Found(Box::new(record)))
}

fn credits() -> Vec<CreditGroup> {
    let group = |role: &str, people: &[&str]| CreditGroup { role: role.into(), people: people.iter().map(|p| ((*p).to_string(), None)).collect() };
    vec![
        group("Artist", &["Neon Orchard"]),
        group("Songwriter", &["Mara Linden", "Theo Okafor"]),
        group("Producer", &["Theo Okafor"]),
        group("Mixing Engineer", &["Iris Calder"]),
        group("Mastering Engineer", &["Jonah Pike"]),
        group("Label", &["Orchard Lane Records"]),
    ]
}

/// A made-up year of listening.
fn rewind(year: i32) -> crate::model::Rewind {
    let cat = catalog();
    let months = (1..=12u32)
        .map(|month| {
            let artists: Vec<(Artist, u64)> = cat
                .artists
                .iter()
                .enumerate()
                .map(|(i, a)| (a.clone(), ((cat.artists.len() - i) as u64 * 7 + u64::from(month * 13 + i as u32 * 5) % 23) * if year == 2026 { 2 } else { 1 }))
                .collect();
            let streams = artists.iter().map(|(_, n)| n).sum::<u64>() + u64::from((month * 37) % 90);
            crate::model::ActivityMonth { year, month, title: format!("Month {month}"), streams, artists }
        })
        .collect();
    crate::model::Rewind { year, years: vec![2026, 2025], months, playlists: Vec::new() }
}

/// The playlists of the demo person. Changes last until the app is closed.
struct Own {
    lists: Vec<Playlist>,
    /// Those that have been changed.
    songs: HashMap<String, Vec<Track>>,
    made: u64,
}

impl Own {
    fn new() -> Self {
        Self { lists: own_playlists(), songs: HashMap::new(), made: 0 }
    }

    fn tracks(&self, uuid: &str) -> Vec<Track> {
        let mut tracks = self.songs.get(uuid).cloned().unwrap_or_else(|| tracks_for(uuid));
        if self.lists.iter().any(|list| list.uuid == uuid) {
            for (n, track) in tracks.iter_mut().enumerate() {
                track.item_id.get_or_insert_with(|| format!("{uuid}-{n}").into());
            }
        }
        tracks
    }

    /// Makes a change of a playlist and gives the answers. None for any other command.
    fn change(&mut self, cmd: Cmd, number: u64) -> Vec<Ev> {
        let changed = cmd.changed_playlist().map(str::to_string);
        let mut songs = changed.as_deref().map(|uuid| self.tracks(uuid)).unwrap_or_default();
        let before = songs.len();
        let all = all_tracks();
        let known = |id: u64| all.iter().find(|track| track.id == id).cloned();
        let place = |songs: &[Track], next: Option<Entry>| songs.iter().position(|track| Some(Entry::from(track)) == next).unwrap_or(songs.len());
        let mut told = vec![match cmd {
            Cmd::AddToPlaylist { title, songs: asked, .. } => {
                for song in asked.iter().filter_map(|song| known(song.id)) {
                    if !songs.iter().any(|track| track.id == song.id) {
                        self.made += 1;
                        songs.push(Track { item_id: Some(format!("new-{}", self.made).into()), ..song });
                    }
                }
                Ev::Info(added_message(&title, Added { asked: asked.len(), sent: asked.len(), taken: songs.len() - before, gone: 0 }))
            }
            Cmd::RemoveFromPlaylist { uuid, title, entries, .. } => {
                crate::download::drop_entries(&mut songs, &entries);
                Ev::Removed { uuid, title, entries, number }
            }
            Cmd::MoveInPlaylist { title, entries, before: next, .. } => {
                let block: Vec<Track> = entries.iter().filter_map(|entry| songs.iter().find(|track| Entry::from(*track) == *entry).cloned()).collect();
                crate::download::drop_entries(&mut songs, &entries);
                let at = place(&songs, next);
                songs.splice(at..at, block);
                Ev::Moved { title, number }
            }
            Cmd::PutBack { title, runs, .. } => {
                // a run can go before a song of the next one
                for run in runs.into_iter().rev() {
                    let at = place(&songs, run.before);
                    let back: Vec<Track> = run.songs.into_iter().filter_map(|song| Some(Track { item_id: song.entry.item_id, ..known(song.entry.track_id)? })).collect();
                    songs.splice(at..at, back);
                }
                Ev::Info(format!("Back in “{title}”"))
            }
            Cmd::EditPlaylist { uuid, title, description, .. } => {
                if let Some(list) = self.lists.iter_mut().find(|list| list.uuid == uuid) {
                    (list.title, list.description) = (title, Some(description));
                }
                Ev::Info("Playlist updated".into())
            }
            Cmd::DeletePlaylist { uuid } => {
                self.lists.retain(|list| list.uuid != uuid);
                self.songs.remove(&uuid);
                return vec![Ev::Deleted { uuid }, Ev::Info("Playlist deleted".into()), Ev::Playlists(self.lists.clone(), u64::MAX)];
            }
            Cmd::CreatePlaylist { title } => {
                self.made += 1;
                let uuid = format!("demo-new-{}", self.made);
                self.lists.insert(0, playlist(&uuid, &title, "", 0, "Alex", 100 + self.made));
                self.songs.insert(uuid, Vec::new());
                Ev::Info("Playlist created".into())
            }
            Cmd::ImportCreate { title, songs: asked } => {
                self.made += 1;
                let uuid = format!("demo-new-{}", self.made);
                let filled: Vec<Track> = asked.iter().filter_map(|song| known(song.id)).collect();
                let added = Added { asked: asked.len(), sent: asked.len(), taken: filled.len(), gone: asked.len() - filled.len() };
                self.lists.insert(0, playlist(&uuid, &title, "", filled.len() as u32, "Alex", 100 + self.made));
                self.songs.insert(uuid, filled);
                Ev::Info(created_message(&title, added))
            }
            _ => return Vec::new(),
        }];
        if let Some(uuid) = changed {
            if let Some(list) = self.lists.iter_mut().find(|list| list.uuid == uuid) {
                list.number_of_tracks = Some((list.track_count() + songs.len() as u32).saturating_sub(before as u32));
            }
            self.songs.insert(uuid.clone(), songs.clone());
            told.push(Ev::PlaylistTracks { uuid, tracks: songs, stamp: None, whole: true, missing: Vec::new(), asked: u64::MAX });
        }
        told.push(Ev::Playlists(self.lists.clone(), u64::MAX));
        told
    }
}

// ------------------------------------------------------------------- worker

pub async fn worker(mut rx: CmdReceiver<Cmd>, ev: Sender<Ev>) {
    let mut saved = saved_lists();
    let mut own = Own::new();
    let mut number = 0;
    while let Some(cmd) = rx.recv().await {
        number += u64::from(cmd.is_numbered());
        match cmd {
            Cmd::LoadUser => {
                let _ = ev.send(Ev::LoggedIn { user_id: 1, user_name: "Alex".into(), picture: None, country_code: "US".into() });
                let _ = ev.send(Ev::Playlists(own.lists.clone(), u64::MAX));
                let _ = ev.send(Ev::Saved(by_kind(&saved), u64::MAX));
                let _ = ev.send(Ev::Home(home_sections()));
            }
            Cmd::CheckSaved => {
                let _ = ev.send(Ev::Saved(by_kind(&saved), u64::MAX));
            }
            Cmd::SetSaved { entry, is_saved } => Saved::change(&mut saved, *entry, is_saved),
            Cmd::LoadHome => {
                let _ = ev.send(Ev::Home(home_sections()));
            }
            Cmd::LoadFavorites => {
                let _ = ev.send(Ev::PlaylistTracks { uuid: "liked".into(), tracks: tracks_for("liked"), stamp: None, whole: true, missing: Vec::new(), asked: u64::MAX });
            }
            Cmd::CheckLiked { .. } => {
                let _ = ev.send(Ev::LikedUnchanged(u64::MAX));
            }
            Cmd::CheckPlaylists => {
                let _ = ev.send(Ev::Playlists(own.lists.clone(), u64::MAX));
            }
            Cmd::RefreshPlaylist { uuid } | Cmd::LoadPlaylist { uuid } => {
                let tracks = own.tracks(&uuid);
                let _ = ev.send(Ev::PlaylistTracks { uuid, tracks, stamp: None, whole: true, missing: Vec::new(), asked: u64::MAX });
            }
            Cmd::Search(query) => {
                let _ = ev.send(Ev::Search { results: search(&query), query });
            }
            Cmd::LoadArtist { id } => {
                let _ = ev.send(Ev::Artist(Box::new(artist_page(id))));
            }
            Cmd::Radio { track_id } => {
                let tracks = pick_tracks(&track_id.to_string(), 20);
                let _ = ev.send(Ev::Radio { track_id, tracks });
            }
            Cmd::AlbumInfo { id } => {
                let meta = catalog().albums.iter().find(|a| a.id == id).map(|a| crate::presence::AlbumMeta {
                    kind: a.kind.clone(),
                    year: a.year().unwrap_or_default().to_string(),
                    tracks: a.number_of_tracks.unwrap_or(0),
                });
                let _ = ev.send(Ev::AlbumMeta { id, meta });
            }
            Cmd::LoadTrackInfo { track_id } => {
                let _ = ev.send(Ev::Lyrics { track_id, lyrics: Some(lyrics()) });
                let _ = ev.send(Ev::Credits { track_id, groups: Some(credits()) });
            }
            Cmd::WordLyrics { track_id, .. } => {
                let file = std::env::var_os("OXYTIDE_DEMO_LRCLIB");
                let _ = ev.send(Ev::WordLyrics { track_id, answer: word_lyrics(file.as_deref().map(Path::new)) });
            }
            Cmd::Image(url) => {
                let size = url
                    .rsplit('/')
                    .next()
                    .and_then(|f| f.split('x').next())
                    .and_then(|n| n.parse::<u32>().ok())
                    .unwrap_or(320)
                    .clamp(64, 640);
                let img = cover_art(&url, size);
                let (width, height) = img.dimensions();
                let _ = ev.send(Ev::Image { url, width: width as usize, height: height as usize, rgba: img.into_raw() });
            }
            Cmd::LoadRewind { year } => {
                let _ = ev.send(Ev::Rewind(Box::new(rewind(year.unwrap_or(2026)))));
            }
            // a link opens the first demo track (with a demo stream, it plays)
            Cmd::OpenLink { show, .. } => {
                if let Some(track) = catalog().album_tracks.first().and_then(|t| t.first()).cloned() {
                    let _ = ev.send(Ev::Open(crate::net::Opened::Track(Box::new(track)), show));
                }
            }
            // a local test stream (`OXYTIDE_DEMO_STREAM=http://127.0.0.1:…/file.flac`), to try
            // playback without an account; several (separated by commas or spaces) take turns
            Cmd::ResolveTrack { track_id, preload, .. } => {
                if let Some(info) = stream_to_try(track_id) {
                    log::info!("demo stream for {track_id} (preload {preload})");
                    let _ = ev.send(Ev::Stream { track_id, info, preload });
                }
            }
            Cmd::ResolveAudition { track_id } => {
                let _ = ev.send(match stream_to_try(track_id) {
                    Some(info) => Ev::AuditionStream { track_id, info },
                    None => Ev::AuditionFailed { track_id, message: "The demo has no sound.".into(), is_elsewhere: false },
                });
            }
            // `OXYTIDE_DEMO_WAVEFORM_STREAM`: another address than for playback, so that a test
            // server can tell the two apart
            Cmd::ResolveEnvelope { track_id } => {
                let [waveform, stream] = ["OXYTIDE_DEMO_WAVEFORM_STREAM", "OXYTIDE_DEMO_STREAM"].map(|name| std::env::var(name).ok());
                let urls = waveform.or(stream).unwrap_or_default();
                if let Some(url) = stream_of(track_id, &urls, &mut STREAMED.lock().unwrap()) {
                    let source = crate::manifest::Source::File(url.to_string());
                    let info = crate::model::StreamInfo { source, audio_quality: Some("LOW".into()), ..Default::default() };
                    let _ = ev.send(Ev::EnvelopeStream { track_id, info });
                }
            }
            cmd => {
                for event in own.change(cmd, number) {
                    let _ = ev.send(event);
                }
            }
        }
    }
}

fn stream_to_try(song: u64) -> Option<crate::model::StreamInfo> {
    let urls = std::env::var("OXYTIDE_DEMO_STREAM").unwrap_or_default();
    let url = stream_of(song, &urls, &mut STREAMED.lock().unwrap())?.to_string();
    Some(crate::model::StreamInfo {
        source: crate::manifest::Source::File(url),
        codec: None,
        audio_quality: Some("LOSSLESS".into()),
        bit_depth: Some(16),
        sample_rate: Some(44_100),
        ..Default::default()
    })
}

/// The songs that have an address, in the order in which they got it.
static STREAMED: std::sync::Mutex<Vec<u64>> = std::sync::Mutex::new(Vec::new());

/// The address of a song among several: they take turns, and a song keeps the one it got.
fn stream_of<'a>(song: u64, urls: &'a str, songs: &mut Vec<u64>) -> Option<&'a str> {
    let urls: Vec<&str> = urls.split([',', ' ']).filter(|url| !url.is_empty()).collect();
    let turn = songs.iter().position(|known| *known == song).unwrap_or_else(|| {
        songs.push(song);
        songs.len() - 1
    });
    urls.get(turn % urls.len().max(1)).copied()
}

// -------------------------------------------------------------------- music

/// Always the same at the same place of a song.
struct Beat {
    seed: f32,
    /// Beats per second.
    tempo: f32,
}

/// Beats a minute of a made-up song.
fn tempo(song: u64) -> f64 {
    const TEMPI: [f64; 7] = [111.0, 116.0, 112.0, 124.0, 120.0, 131.0, 118.0];
    if song < FIRST_SONG { 112.0 } else { TEMPI[(song % 7) as usize] }
}

fn key(song: u64) -> (&'static str, &'static str) {
    const KEYS: [(&str, &str); 5] = [("Bb", "MAJOR"), ("G", "MINOR"), ("F", "MAJOR"), ("D", "MINOR"), ("C", "MAJOR")];
    KEYS[(song % 5) as usize]
}

/// The bars before a made-up song gets loud.
const INTRO: f64 = 8.0;
/// Seconds at its end in which it fades out.
const OUTRO: f64 = 6.0;

/// Fits [`envelope`].
pub fn shape(song: u64, seconds: f64) -> Option<Shape> {
    let beat = 60.0 / tempo(song);
    let bar = 4.0 * beat;
    let (loud_from, loud_to) = (INTRO * bar, ((seconds - OUTRO) / bar).floor() * bar);
    let grid = Grid { beat, first: 0.0, head: 3.0, tail: 3.0 };
    (loud_from < loud_to).then_some(Shape { seconds, sound_from: 0.0, loud_from, loud_to, grid: Some(grid) })
}

impl Beat {
    fn of(song: u64) -> Self {
        Self { seed: (song % 97) as f32, tempo: (tempo(song) / 60.0) as f32 }
    }

    fn noise(n: f32) -> f32 {
        ((n * 127.1 + 11.7).sin() * 43_758.547).rem_euclid(1.0)
    }

    fn smooth(from: f32, to: f32, x: f32) -> f32 {
        let x = ((x - from) / (to - from)).clamp(0.0, 1.0);
        x * x * (3.0 - 2.0 * x)
    }

    /// Louder and quieter parts of the song.
    fn energy(&self, at: f32) -> f32 {
        let part = at / 14.0 + self.seed * 7.0;
        let (this, next) = (Self::noise(part.floor()), Self::noise(part.floor() + 1.0));
        let noise = this + (next - this) * Self::smooth(0.0, 1.0, part.fract());
        (0.3 + 0.7 * Self::smooth(0.25, 0.7, noise)) * Self::smooth(0.0, 3.0, at)
    }

    fn kick(&self, at: f32) -> f32 {
        let beat = at * self.tempo;
        let passed = beat.rem_euclid(1.0);
        let accent = if beat.floor().rem_euclid(4.0) == 3.0 { 0.55 } else { 1.0 };
        self.energy(at) * Self::smooth(0.0, 0.13, passed) * 1.25 * (-5.0 * passed).exp() * (1.0 - Self::smooth(0.85, 1.0, passed)) * accent
    }

    fn band(&self, at: f32, band: usize) -> f32 {
        let step = at * self.tempo * [1.0, 1.0, 2.0, 2.0, 2.0, 4.0, 4.0, 4.0][band];
        let passed = step.rem_euclid(1.0);
        let fall = if band < 2 { (-4.0 * passed).exp() } else { Self::noise(step.floor() * 17.0 + band as f32 * 5.0 + self.seed) * (-2.4 * passed).exp() };
        self.energy(at) * Self::smooth(0.0, 0.16, passed) * (1.0 - Self::smooth(0.8, 1.0, passed)) * fall
    }
}

/// `pulse` as if the made-up music of `song` had been played up to `position`.
/// `OXYTIDE_DEMO_LEVELS=<0..1>`: the same loudness all the time instead.
pub fn play(pulse: &mut Pulse, song: u64, position: f64) {
    let beat = Beat::of(song);
    let level: Option<f32> = std::env::var("OXYTIDE_DEMO_LEVELS").ok().and_then(|level| level.parse().ok());
    *pulse = Pulse::default();
    for step in (0..=100).rev() {
        let at = position - f64::from(step) * 0.01;
        let kick = level.unwrap_or_else(|| beat.kick(at as f32));
        pulse.put(at, kick, std::array::from_fn(|band| level.unwrap_or_else(|| beat.band(at as f32, band))));
    }
}

/// The loudness of the made-up music of `song`, at most an hour of it.
pub fn envelope(song: u64, seconds: f64) -> Option<Envelope> {
    let beat = Beat::of(song);
    let count = (seconds.clamp(0.0, 3600.0) * PER_SECOND as f64) as usize;
    let shape = shape(song, seconds);
    let share = |n: usize| {
        let at = n as f32 / PER_SECOND as f32;
        let noise = Beat::noise((at * 9.0).floor() + beat.seed);
        let loud = (beat.energy(at) * (0.3 + 0.4 * noise) + 0.45 * beat.kick(at)).min(1.0);
        let is_intro = shape.is_some_and(|shape| f64::from(at) < shape.loud_from);
        let end = shape.map_or(1.0, |shape| 1.0 - Beat::smooth(shape.loud_to as f32, seconds as f32, at));
        loud * end * if is_intro { 0.5 } else { 1.0 }
    };
    Envelope::whole((0..count).map(|n| envelope::value(share(n) * 0.5)).collect())
}

// ----------------------------------------------------------------- cover art

fn hsv(h: f32, s: f32, v: f32) -> [f32; 3] {
    let h = h.rem_euclid(1.0) * 6.0;
    let i = h.floor();
    let f = h - i;
    let (p, q, t) = (v * (1.0 - s), v * (1.0 - s * f), v * (1.0 - s * (1.0 - f)));
    match i as i32 {
        0 => [v, t, p],
        1 => [q, v, p],
        2 => [p, v, t],
        3 => [p, q, v],
        4 => [t, p, v],
        _ => [v, p, q],
    }
}

fn mix(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t]
}

/// Abstract artwork for a cover URL: a gradient with one bold shape, always the same for the same URL.
pub fn cover_art(url: &str, size: u32) -> RgbaImage {
    let mut h = hash(url.rsplit_once('/').map_or(url, |(base, _)| base));
    // spread the bits (splitmix64 finalizer)
    h = (h ^ (h >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    h = (h ^ (h >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    h ^= h >> 31;
    let unit = |shift: u32| ((h >> shift) & 0xff) as f32 / 255.0;
    let hue = unit(0);
    let (c1, c2) = (hsv(hue, 0.65, 0.95), hsv(hue + 0.12 + unit(8) * 0.25, 0.8, 0.45));
    let accent = hsv(hue + 0.5 + unit(16) * 0.1, 0.45, 1.0);
    let style = (h >> 24) % 6;
    let (cx, cy) = (0.3 + unit(32) * 0.4, 0.3 + unit(40) * 0.4);
    let mut img = RgbaImage::new(size, size);
    for (px, py, pixel) in img.enumerate_pixels_mut() {
        let (x, y) = (px as f32 / size as f32, py as f32 / size as f32);
        let mut col = mix(c1, c2, (x * 0.4 + y * 0.9).clamp(0.0, 1.0));
        let (dx, dy) = (x - cx, y - cy);
        let d = (dx * dx + dy * dy).sqrt();
        let blend = |col: &mut [f32; 3], with: [f32; 3], a: f32| *col = mix(*col, with, a.clamp(0.0, 1.0));
        match style {
            0 => blend(&mut col, accent, (0.2 - d) * 60.0),
            1 => blend(&mut col, accent, (((d * 28.0).sin() * 0.5 + 0.5) - 0.55) * 6.0 * (1.0 - d * 1.6).max(0.0)),
            2 => blend(&mut col, accent, (((x + y) * 9.0).sin() * 0.5 + 0.5 - 0.6) * 5.0),
            3 => {
                let (gx, gy) = ((x * 7.0).fract() - 0.5, (y * 7.0).fract() - 0.5);
                blend(&mut col, accent, (0.28 - (gx * gx + gy * gy).sqrt()) * 25.0 * 0.7);
            }
            4 => blend(&mut col, accent, (0.025 - (y - 0.5 - 0.18 * (x * 11.0 + cx * 9.0).sin()).abs()) * 40.0),
            _ => {
                // a diamond
                let diamond = (x - cx).abs() + (y - cy).abs();
                blend(&mut col, accent, (0.28 - diamond) * 40.0);
            }
        }
        // soft vignette
        let v = 1.0 - f32::midpoint((x - 0.5).powi(2), (y - 0.5).powi(2));
        *pixel = image::Rgba([(col[0] * v * 255.0) as u8, (col[1] * v * 255.0) as u8, (col[2] * v * 255.0) as u8, 255]);
    }
    img
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{PutBack, Song};

    #[test]
    fn mixes_are_like_those_of_tidal() {
        let sections = home_sections();
        let mixes: Vec<&Playlist> = sections.iter().flat_map(|(_, list)| list).filter(|list| list.uuid.starts_with("mix:")).collect();
        assert_eq!(mixes.len(), 5);
        assert!(mixes.iter().all(|mix| mix.known_track_count().is_none() && mix.description.is_some()));
        assert_eq!(tracks_for("mix:demo1").len(), 30);
        assert!(search("Daily Mix").playlists.is_empty());
        assert!(!search("Indie Chill").playlists.is_empty());
    }

    #[test]
    fn the_catalog_is_consistent() {
        let cat = catalog();
        assert_eq!(cat.artists.len(), ARTISTS.len());
        assert!(all_tracks().len() > 150);
        let ids: std::collections::HashSet<u64> = all_tracks().iter().map(|t| t.id).collect();
        assert_eq!(ids.len(), all_tracks().len(), "unique track ids");
        let titles: std::collections::HashSet<String> = (0..200).map(title).collect();
        assert_eq!(titles.len(), 200, "unique song titles");
        let page = artist_page(100);
        assert!(page.top_tracks.windows(2).any(|w| w[0].album_title() != w[1].album_title()), "top tracks from several releases");
        assert!(!search("night").tracks.is_empty());
        assert_eq!(artist_page(100).albums.len(), 2);
        assert_eq!(tracks_for("album:9000").len(), cat.album_tracks[0].len());
        assert_eq!(tracks_for("liked").len(), 36);
    }

    #[test]
    fn playlists_can_be_changed() {
        let mut own = Own::new();
        let uuid = "demo-focus".to_string();
        let title = || "Deep Focus".to_string();
        let tracks = own.tracks(&uuid);
        let before: Vec<u64> = tracks.iter().map(|track| track.id).collect();
        let new = all_tracks().into_iter().find(|track| !before.contains(&track.id)).unwrap();
        let entry = |n: usize| Entry::from(&tracks[n]);
        let count = |own: &Own| own.lists.iter().find(|list| list.uuid == uuid).unwrap().track_count();
        // what is said, the songs and the number of songs in the list of playlists
        let mut change = |cmd| {
            let told = own.change(cmd, 7);
            let [first, Ev::PlaylistTracks { tracks, .. }, Ev::Playlists(..)] = &told[..] else { panic!("{} events", told.len()) };
            let said = match first {
                Ev::Info(message) => message.clone(),
                Ev::Removed { entries, number: 7, .. } => format!("removed {}", entries.len()),
                Ev::Moved { number: 7, .. } => "moved".into(),
                _ => panic!("nothing is said"),
            };
            let ids: Vec<u64> = tracks.iter().map(|track| track.id).collect();
            assert_eq!(ids, own.tracks(&uuid).iter().map(|track| track.id).collect::<Vec<_>>());
            (said, ids, count(&own))
        };
        let (said, ids, count) = change(Cmd::AddToPlaylist { uuid: uuid.clone(), title: title(), songs: vec![Song::from(&tracks[0]), Song::from(&new)] });
        assert_eq!((said.as_str(), &ids, count), ("Added 1 track to “Deep Focus”, 1 was already in it", &[&before[..], &[new.id]].concat(), 32));
        let added = Entry { track_id: new.id, item_id: Some("new-1".into()) };
        let (said, ids, count) = change(Cmd::RemoveFromPlaylist { uuid: uuid.clone(), title: title(), entries: vec![added, entry(0), entry(2)], order: Vec::new() });
        assert_eq!((said.as_str(), &ids[..], count), ("removed 3", &[&before[1..2], &before[3..]].concat()[..], 29));
        let runs = [0, 2].map(|n| PutBack { before: Some(entry(n + 1)), songs: vec![(&tracks[n]).into()] }).to_vec();
        let (said, ids, _) = change(Cmd::PutBack { uuid: uuid.clone(), title: title(), runs, order: Vec::new() });
        assert_eq!((said.as_str(), &ids), ("Back in “Deep Focus”", &before));
        let (said, ids, _) = change(Cmd::MoveInPlaylist { uuid: uuid.clone(), title: title(), entries: vec![entry(0), entry(1)], before: None, order: Vec::new() });
        assert_eq!((said.as_str(), &ids), ("moved", &[&before[2..], &before[..2]].concat()));

        assert!(matches!(&own.change(Cmd::CreatePlaylist { title: "Mine".into() }, 8)[..], [Ev::Info(_), Ev::Playlists(lists, _)] if lists[0].title == "Mine"));
        let mine = own.lists[0].uuid.clone();
        assert!(own.tracks(&mine).is_empty());
        own.change(Cmd::EditPlaylist { uuid: mine.clone(), title: "Ours".into(), description: "Both".into(), cover: None, remove_cover: false }, 9);
        assert_eq!((own.lists[0].title.as_str(), own.lists[0].description.as_deref()), ("Ours", Some("Both")));
        let told = own.change(Cmd::DeletePlaylist { uuid: mine.clone() }, 10);
        assert!(matches!(&told[..], [Ev::Deleted { uuid }, Ev::Info(_), Ev::Playlists(lists, _)] if *uuid == mine && lists[0].uuid == "demo-late-night"));
        assert!(own.change(Cmd::LoadHome, 10).is_empty());
    }

    #[test]
    fn a_new_playlist_comes_with_its_songs() {
        let mut own = Own::new();
        let songs: Vec<Song> = all_tracks()[..3].iter().map(Song::from).collect();
        let told = own.change(Cmd::ImportCreate { title: "Mine".into(), songs: songs.clone() }, 7);
        let [Ev::Info(said), Ev::Playlists(lists, _)] = &told[..] else { panic!("{} events", told.len()) };
        assert_eq!((said.as_str(), lists[0].title.as_str(), lists[0].track_count()), ("Playlist “Mine” created with 3 tracks", "Mine", 3));
        let tracks = own.tracks(&lists[0].uuid);
        assert_eq!(tracks.iter().map(Song::from).collect::<Vec<_>>(), songs);
        // a song that is added later gets an id of its own
        own.change(Cmd::AddToPlaylist { uuid: lists[0].uuid.clone(), title: "Mine".into(), songs: vec![Song::from(&all_tracks()[4])] }, 8);
        let ids: std::collections::HashSet<_> = own.tracks(&lists[0].uuid).into_iter().map(|track| track.item_id).collect();
        assert_eq!(ids.len(), 4);
    }

    #[test]
    fn the_shape_of_a_song_fits_its_loudness() {
        let song = FIRST_SONG + 1;
        let (shape, envelope) = (shape(song, 200.0).unwrap(), envelope(song, 200.0).unwrap());
        let Grid { beat, first, .. } = shape.grid.unwrap();
        let level = |from: f64, to: f64| envelope.level(from, to).unwrap();
        let near = (20..300).filter(|n| level(first + f64::from(*n) * beat, first + (f64::from(*n) + 0.4) * beat) > level(first + (f64::from(*n) + 0.5) * beat, first + (f64::from(*n) + 0.9) * beat)).count();
        assert!(near > 230, "{near} of 280 beats are louder than what follows");
        assert!(level(0.0, shape.loud_from) < 0.75 * level(shape.loud_from, shape.loud_to));
        assert!(level(shape.loud_to + 4.0, 200.0) < 0.5 * level(shape.loud_from, shape.loud_to));
        assert!(super::shape(song, 10.0).is_none());
    }

    #[test]
    fn songs_take_turns_with_the_test_streams_and_keep_theirs() {
        for urls in ["a,b", "a b", " a, b "] {
            let mut songs = Vec::new();
            let mut turn = |song| stream_of(song, urls, &mut songs).map(str::to_owned);
            assert_eq!([7, 8, 9, 8, 7].map(&mut turn), ["a", "b", "a", "b", "a"].map(|url| Some(url.to_owned())), "{urls}");
        }
        assert_eq!(stream_of(7, "", &mut Vec::new()), None);
    }

    #[test]
    fn a_file_can_stand_in_for_lrclib() {
        let file = std::env::temp_dir().join(format!("oxytide-demo-lrclib-{}", std::process::id()));
        std::fs::write(&file, lrclib::tests::EXAMPLE).unwrap();
        let answer = word_lyrics(Some(&file));
        std::fs::write(&file, "{}").unwrap();
        let empty = word_lyrics(Some(&file));
        std::fs::remove_file(&file).unwrap();
        let Answer::Found(record) = answer else { panic!("not found") };
        assert_eq!(record.words.expect("words").starts.len(), 3);
        for answer in [empty, word_lyrics(Some(&file)), word_lyrics(None)] {
            assert!(matches!(answer, Answer::Missing));
        }
    }

    #[test]
    fn cover_art_is_stable_and_varied() {
        let a = cover_art("https://resources.tidal.com/images/c0000001/x/320x320.jpg", 64);
        let b = cover_art("https://resources.tidal.com/images/c0000001/x/640x640.jpg", 64);
        assert_eq!(a.as_raw(), b.as_raw(), "same art at every size");
        let c = cover_art("https://resources.tidal.com/images/c0000002/x/320x320.jpg", 64);
        assert_ne!(a.as_raw(), c.as_raw());
    }

    #[test]
    fn a_place_of_a_song_always_has_the_same_beat() {
        let values = |pulse: &Pulse| (0..=16).map(|i| i as f32 * 0.05).map(|ago| (pulse.kick(ago), [0, 3, 7].map(|band| pulse.band(band, ago)))).collect::<Vec<_>>();
        let at = |song, position| {
            let mut pulse = Pulse::default();
            play(&mut pulse, song, position);
            values(&pulse)
        };
        // however it came there
        let mut pulse = Pulse::default();
        for position in [60.0, 60.03, 9.0, 60.06, 60.06, 95.5] {
            play(&mut pulse, 1, position);
        }
        assert_eq!(values(&pulse), at(1, 95.5));
        assert_ne!(at(1, 95.5), at(2, 95.5));
        assert_ne!(at(1, 95.5), at(1, 95.8));

        let kicks: Vec<f32> = (0..400).map(|i| at(1, 10.0 + f64::from(i) * 0.02)[0].0).collect();
        assert!(kicks.iter().copied().fold(0.0, f32::max) > 0.4 && kicks.iter().copied().fold(1.0, f32::min) < 0.05);
        // 112 a minute
        let beats = kicks.windows(3).filter(|k| k[1] > 0.1 && k[1] >= k[0] && k[1] > k[2]).count();
        assert!((14..=16).contains(&beats), "{beats} beats in 8 s");
        // what was heard 0.35 s ago
        assert!((at(1, 60.35)[7].0 - at(1, 60.0)[0].0).abs() < 0.02);
    }
}
