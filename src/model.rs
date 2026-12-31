//! Data model shared between the TIDAL API client, the network worker and the UI.

use std::sync::Arc;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// A single playable track.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Track {
    pub id: u64,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub duration: u32,
    #[serde(default)]
    pub artist: Option<Artist>,
    #[serde(default)]
    pub artists: Option<Vec<Artist>>,
    #[serde(default)]
    pub album: Option<Album>,
    #[serde(default)]
    pub audio_quality: Option<String>,
    #[serde(default)]
    #[allow(clippy::struct_field_names, reason = "named as in TIDAL's answers and the caches on disk")]
    pub track_number: Option<u32>,
    /// Video thumbnail UUID (videos carry `imageId` instead of an album cover).
    #[serde(default)]
    pub image_id: Option<String>,
    #[serde(default)]
    pub explicit: Option<bool>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "tempo_or_none")]
    pub bpm: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "or_none")]
    pub key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "or_none")]
    pub key_scale: Option<String>,
    /// Only in a playlist.
    #[serde(default, rename = "itemUuid", skip_serializing_if = "Option::is_none", serialize_with = "item_id", deserialize_with = "item_id_or_none")]
    pub item_id: Option<ItemId>,
    /// To the playlist, as TIDAL writes it.
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "or_none")]
    pub date_added: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub is_video: bool,
}

/// TIDAL's name for one entry of a playlist. It stays the same when the entry is moved; an entry that is
/// removed and put back has a new one.
pub type ItemId = Arc<str>;

/// A song of a playlist, which can be in there more than once. Without an `item_id`, which the liked songs
/// do not have, it stands for the song wherever it is.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Entry {
    pub track_id: u64,
    pub item_id: Option<ItemId>,
}

impl From<&Track> for Entry {
    fn from(track: &Track) -> Self {
        Self { track_id: track.id, item_id: track.item_id.clone() }
    }
}

/// What goes into a playlist. TIDAL numbers songs and videos apart from each other.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Song {
    pub id: u64,
    pub is_video: bool,
}

impl From<&Track> for Song {
    fn from(track: &Track) -> Self {
        Self { id: track.id, is_video: track.is_video }
    }
}

/// A song that was taken out of a playlist.
#[derive(Clone, Debug, PartialEq)]
pub struct RemovedSong {
    /// As it was called before.
    pub entry: Entry,
    pub is_video: bool,
    pub date_added: Option<String>,
}

impl From<&Track> for RemovedSong {
    fn from(track: &Track) -> Self {
        Self { entry: track.into(), is_video: track.is_video, date_added: track.date_added.clone() }
    }
}

/// Songs that go back into a playlist together. `None`: to the end.
#[derive(Clone, Debug, PartialEq)]
pub struct PutBack {
    pub before: Option<Entry>,
    pub songs: Vec<RemovedSong>,
}

fn item_id<S: Serializer>(id: &Option<ItemId>, to: S) -> Result<S::Ok, S::Error> {
    id.as_deref().serialize(to)
}

fn item_id_or_none<'de, D: Deserializer<'de>>(from: D) -> Result<Option<ItemId>, D::Error> {
    Ok(or_none::<D, String>(from)?.map(ItemId::from))
}

/// A value of another kind than expected is as good as none: it must not cost the track.
fn or_none<'de, D: Deserializer<'de>, T: DeserializeOwned>(from: D) -> Result<Option<T>, D::Error> {
    Ok(serde_json::from_value(serde_json::Value::deserialize(from)?).ok())
}

fn tempo_or_none<'de, D: Deserializer<'de>>(from: D) -> Result<Option<f32>, D::Error> {
    Ok(or_none(from)?.filter(|bpm: &f32| bpm.is_finite() && *bpm > 0.0))
}

impl Track {
    /// All artists of the track (main and featured), without duplicates.
    pub fn artist_list(&self) -> Vec<Artist> {
        let mut list: Vec<Artist> = Vec::new();
        for a in self.artists.iter().flatten().chain(self.artist.iter()) {
            if !a.name.is_empty() && !list.iter().any(|x| x.id == a.id && x.name == a.name) {
                list.push(a.clone());
            }
        }
        list
    }

    /// Every artist name, comma separated.
    pub fn artist_name(&self) -> String {
        self.artist_list()
            .iter()
            .map(|a| a.name.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    }

    pub fn album_title(&self) -> String {
        self.album
            .as_ref()
            .map_or_default(|a| a.title.clone())
    }

    /// The cover UUID, taken from the album or a video thumbnail.
    fn cover_id(&self) -> Option<&str> {
        self.album
            .as_ref()
            .and_then(|a| a.cover.as_deref())
            .or(self.image_id.as_deref())
    }

    /// A `https://resources.tidal.com/images/...` URL for the given square size.
    pub fn cover_url(&self, size: u32) -> Option<String> {
        self.cover_id().map(|id| tidal_image_url(id, size))
    }

    pub fn duration_label(&self) -> String {
        format_duration(f64::from(self.duration))
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", from = "ArtistWire")]
pub struct Artist {
    pub id: u64,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub picture: Option<String>,
}

/// An artist as TIDAL sends it. An artist without a photo of their own has `picture: null` in
/// some answers (listening activity, the v2 pages) and the cover TIDAL shows for them in
/// `selectedAlbumCoverFallback`; other answers put that cover in `picture` already.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ArtistWire {
    id: u64,
    #[serde(default)]
    name: String,
    #[serde(default)]
    picture: Option<String>,
    #[serde(default)]
    selected_album_cover_fallback: Option<String>,
}

impl From<ArtistWire> for Artist {
    fn from(w: ArtistWire) -> Self {
        Self { id: w.id, name: w.name, picture: w.picture.or(w.selected_album_cover_fallback) }
    }
}

impl Artist {
    pub fn picture_url(&self, size: u32) -> Option<String> {
        self.picture.as_deref().map(|id| tidal_image_url(id, size))
    }

    pub fn as_list(&self) -> Playlist {
        Playlist {
            uuid: format!("artist:{}", self.id),
            title: self.name.clone(),
            square_image: self.picture_url(320),
            creator: Some(PlaylistCreator { id: None, name: Some(self.name.clone()) }),
            ..Default::default()
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Album {
    pub id: u64,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub cover: Option<String>,
    /// The id of the looping video that goes with the cover (only some albums have one).
    #[serde(default, rename = "videoCover")]
    pub video_cover: Option<String>,
    #[serde(default)]
    pub artists: Vec<Artist>,
    #[serde(default)]
    pub artist: Option<Artist>,
    #[serde(default)]
    pub number_of_tracks: Option<u32>,
    #[serde(default)]
    pub release_date: Option<String>,
    /// "ALBUM", "EP" or "SINGLE".
    #[serde(default, rename = "type")]
    pub kind: Option<String>,
    #[serde(default)]
    pub explicit: Option<bool>,
}

/// TIDAL lists one release several times (clean and explicit versions,
/// re-registrations under new ids). Keep one per title and type: preferably
/// the explicit one with the most tracks, otherwise the original (lowest id).
pub fn dedupe_albums(albums: Vec<Album>) -> Vec<Album> {
    let key = |a: &Album| {
        let title = a.title.to_lowercase().split_whitespace().collect::<Vec<_>>().join(" ");
        (title, a.kind.clone().unwrap_or_default())
    };
    let rank = |a: &Album| (a.explicit.unwrap_or(false), a.number_of_tracks.unwrap_or(0), std::cmp::Reverse(a.id));
    let mut best: std::collections::HashMap<(String, String), usize> = std::collections::HashMap::new();
    for (i, album) in albums.iter().enumerate() {
        best.entry(key(album))
            .and_modify(|j| {
                if rank(album) > rank(&albums[*j]) {
                    *j = i;
                }
            })
            .or_insert(i);
    }
    // keep the original order
    let keep: std::collections::HashSet<usize> = best.into_values().collect();
    albums.into_iter().enumerate().filter(|(i, _)| keep.contains(i)).map(|(_, a)| a).collect()
}

impl Album {
    /// The release year, if known.
    pub fn year(&self) -> Option<&str> {
        self.release_date.as_deref().and_then(|d| d.get(..4))
    }

    /// A playlist-shaped handle so albums can share the collection views.
    pub fn as_playlist(&self) -> Playlist {
        Playlist {
            uuid: format!("album:{}", self.id),
            title: self.title.clone(),
            square_image: self.cover_url(320),
            creator: Some(PlaylistCreator {
                id: None,
                name: Some(self.artist_names()),
            }),
            ..Default::default()
        }
    }

    pub fn cover_url(&self, size: u32) -> Option<String> {
        self.cover.as_deref().map(|id| tidal_image_url(id, size))
    }

    pub fn artist_names(&self) -> String {
        if self.artists.is_empty() {
            return self.artist.as_ref().map_or_default(|a| a.name.clone());
        }
        self.artists
            .iter()
            .map(|a| a.name.clone())
            .collect::<Vec<_>>()
            .join(", ")
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Playlist {
    pub uuid: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub image: Option<String>,
    #[serde(default)]
    pub square_image: Option<String>,
    #[serde(default)]
    pub number_of_tracks: Option<u32>,
    #[serde(default)]
    pub number_of_videos: Option<u32>,
    #[serde(default)]
    pub creator: Option<PlaylistCreator>,
    #[serde(default)]
    pub last_updated: Option<String>,
}

/// What tells cheaply whether the liked songs have changed: the newest one and how many there are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LikedStamp {
    pub newest: Option<u64>,
    pub total: u64,
}

/// Numbers of the liked songs that a check does not load the list for.
#[derive(Clone, Debug, Default)]
pub struct Brake {
    /// A load for these has brought nothing new.
    pub idle: Vec<LikedStamp>,
    /// Such a load was short ago: the next one waits, unless another song is the newest.
    pub held: Option<LikedStamp>,
}

impl Playlist {
    /// A ready-to-use square cover URL (playlist covers are already full URLs).
    pub fn cover_url(&self) -> Option<String> {
        normalize_image(self.square_image.as_deref().or(self.image.as_deref()))
    }

    pub fn track_count(&self) -> u32 {
        self.number_of_tracks.unwrap_or(0) + self.number_of_videos.unwrap_or(0)
    }

    pub fn known_track_count(&self) -> Option<u32> {
        self.number_of_tracks.or(self.number_of_videos).map(|_| self.track_count())
    }
}

/// What can be saved to the library besides songs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SavedKind {
    Playlist,
    Mix,
    Album,
    Artist,
}

impl SavedKind {
    pub const ALL: [Self; 4] = [Self::Playlist, Self::Mix, Self::Album, Self::Artist];

    pub fn of(uuid: &str) -> Self {
        if uuid.starts_with("mix:") {
            Self::Mix
        } else if uuid.starts_with("album:") {
            Self::Album
        } else if uuid.starts_with("artist:") {
            Self::Artist
        } else {
            Self::Playlist
        }
    }

    /// Where it is kept between two starts.
    pub fn cache_name(self) -> &'static str {
        match self {
            Self::Playlist => "saved-playlists",
            Self::Mix => "saved-mixes",
            Self::Album => "saved-albums",
            Self::Artist => "saved-artists",
        }
    }
}

/// A playlist of somebody else, a mix or an album that is saved to the library, or an artist that is followed.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Saved {
    /// When, as TIDAL writes it. `None`: here, since TIDAL was asked last.
    pub added: Option<String>,
    pub list: Playlist,
}

impl Saved {
    /// The one added last comes first.
    pub fn sort(all: &mut [Self]) {
        all.sort_by(|a, b| (b.added.is_none(), &b.added).cmp(&(a.added.is_none(), &a.added)));
    }

    /// Takes in a change made here.
    pub fn change(all: &mut Vec<Self>, entry: Self, is_saved: bool) {
        all.retain(|other| other.list.uuid != entry.list.uuid);
        if is_saved {
            all.insert(0, entry);
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlaylistCreator {
    #[serde(default)]
    pub id: Option<u64>,
    #[serde(default)]
    pub name: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchResults {
    #[serde(default)]
    pub tracks: Vec<Track>,
    #[serde(default)]
    pub albums: Vec<Album>,
    #[serde(default)]
    pub artists: Vec<Artist>,
    #[serde(default)]
    pub playlists: Vec<Playlist>,
}

impl SearchResults {
    pub fn is_empty(&self) -> bool {
        self.tracks.is_empty()
            && self.albums.is_empty()
            && self.artists.is_empty()
            && self.playlists.is_empty()
    }
}

/// A track of a playlist being imported from another service.
#[derive(Debug, Clone, Default)]
pub struct ImportTrack {
    pub title: String,
    /// Artist names, comma separated.
    pub artists: String,
    /// Length in seconds.
    pub duration: u32,
}

/// Song lyrics; `synced` holds (seconds, line) pairs when timestamps exist.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Lyrics {
    pub plain: String,
    pub synced: Vec<(f64, String)>,
    /// Start and end of every word of a line, one list per entry of `synced`. Empty if not known.
    pub word_times: Vec<Vec<(f64, f64)>>,
}

/// One credit role (Composer, Producer, …) and the people in it.
#[derive(Debug, Clone, Default)]
pub struct CreditGroup {
    pub role: String,
    pub people: Vec<(String, Option<u64>)>,
}

/// Everything shown on an artist page.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ArtistPage {
    pub artist: Artist,
    pub top_tracks: Vec<Track>,
    pub albums: Vec<Album>,
    pub eps: Vec<Album>,
    pub singles: Vec<Album>,
    pub compilations: Vec<Album>,
    /// False while further parts are still being fetched.
    pub done: bool,
}

/// Resolved stream information for a track.
#[derive(Debug, Clone, Default)]
#[allow(dead_code, reason = "bit depth and sample rate are not shown yet")]
pub struct StreamInfo {
    pub source: crate::manifest::Source,
    pub codec: Option<String>,
    pub audio_quality: Option<String>,
    pub bit_depth: Option<u32>,
    pub sample_rate: Option<u32>,
    /// `ReplayGain` of the track (dB) and its peak (1.0 = full scale), for volume normalization.
    pub replay_gain: Option<f32>,
    pub peak: Option<f32>,
    /// The same for its album.
    pub album_replay_gain: Option<f32>,
    pub album_peak: Option<f32>,
}

/// Turn `https://resources.tidal.com/images/<uuid>/<size>.jpg` from a raw
/// UUID, or pass through an already-complete URL.
pub fn tidal_image_url(id: &str, size: u32) -> String {
    let path = id.replace('-', "/");
    format!("https://resources.tidal.com/images/{path}/{size}x{size}.jpg")
}

/// Where TIDAL keeps the video of an animated cover (`size` 640 is plenty).
pub fn tidal_video_url(id: &str, size: u32) -> String {
    format!("https://resources.tidal.com/videos/{}/{size}x{size}.mp4", id.replace('-', "/"))
}

fn normalize_image(value: Option<&str>) -> Option<String> {
    let v = value?.trim();
    if v.is_empty() {
        None
    } else if v.starts_with("http") {
        Some(v.to_string())
    } else {
        Some(tidal_image_url(v, 320))
    }
}

pub fn format_duration(secs: f64) -> String {
    if !secs.is_finite() || secs < 0.0 {
        return "--:--".to_string();
    }
    let total = secs as u64;
    let m = total / 60;
    let s = total % 60;
    format!("{m}:{s:02}")
}

/// How long a whole list lasts, in minutes and never none.
pub fn total_length(seconds: u64) -> String {
    let minutes = ((seconds + 30) / 60).max(1);
    match (minutes / 60, minutes % 60) {
        (0, minutes) => format!("{minutes} min"),
        (hours, 0) => format!("{hours} h"),
        (hours, minutes) => format!("{hours} h {minutes} min"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_length_of_a_list_is_told_in_minutes() {
        let told = [(0, "1 min"), (29, "1 min"), (90, "2 min"), (3569, "59 min"), (3570, "1 h"), (3600, "1 h"), (6720, "1 h 52 min"), (93_900, "26 h 5 min")];
        assert_eq!(told.map(|(seconds, _)| total_length(seconds)), told.map(|(_, told)| told));
    }

    #[test]
    fn builds_the_url_from_the_video_id() {
        assert_eq!(
            tidal_video_url("e9e126a9-97b6-4f99-b7b6-c242cb6eb31d", 640),
            "https://resources.tidal.com/videos/e9e126a9/97b6/4f99/b7b6/c242cb6eb31d/640x640.mp4"
        );
    }

    fn album(id: u64, title: &str, kind: &str, tracks: u32, explicit: bool) -> Album {
        Album {
            id,
            title: title.into(),
            kind: Some(kind.into()),
            number_of_tracks: Some(tracks),
            explicit: Some(explicit),
            ..Default::default()
        }
    }

    #[test]
    fn duplicate_releases_collapse_to_one() {
        let list = vec![
            album(3, "Meteora", "ALBUM", 13, false),
            album(1, "Meteora", "ALBUM", 13, false),
            album(7, "Kamikaze", "ALBUM", 13, false),
            album(5, "Kamikaze", "ALBUM", 13, true),
            album(9, "Kamikaze ", "ALBUM", 13, true),
            album(8, "Houdini", "SINGLE", 1, true),
            album(2, "Houdini", "ALBUM", 12, true),
            album(4, "Waiting for the End", "SINGLE", 2, false),
            album(6, "waiting for the end", "SINGLE", 3, false),
        ];
        let ids: Vec<u64> = dedupe_albums(list).iter().map(|a| a.id).collect();
        // lowest id wins ties, explicit and longer versions win otherwise;
        // a single and an album of the same name stay apart
        assert_eq!(ids, vec![1, 5, 8, 2, 6]);
    }
}

/// One month of TIDAL's "My Activity": how much was played, and which artists most.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ActivityMonth {
    pub year: i32,
    pub month: u32,
    pub title: String,
    pub streams: u64,
    pub artists: Vec<(Artist, u64)>,
}

/// A year of listening, put together from the months TIDAL reports.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Rewind {
    pub year: i32,
    /// The years TIDAL has activity for, newest first.
    pub years: Vec<i32>,
    /// The months of the year, oldest first.
    pub months: Vec<ActivityMonth>,
    /// TIDAL's playlists of the songs played most: the year's, then its months' (newest first).
    #[serde(default)]
    pub playlists: Vec<Playlist>,
}

impl Rewind {
    pub fn streams(&self) -> u64 {
        self.months.iter().map(|m| m.streams).sum()
    }

    /// The year's artists by streams, most played first.
    pub fn top_artists(&self) -> Vec<(Artist, u64)> {
        let mut by_id: std::collections::HashMap<u64, (Artist, u64)> = std::collections::HashMap::new();
        for (artist, n) in self.months.iter().flat_map(|m| m.artists.iter()) {
            let entry = by_id.entry(artist.id).or_insert_with(|| (artist.clone(), 0));
            entry.1 += n;
            if entry.0.picture.is_none() {
                entry.0.picture.clone_from(&artist.picture);
            }
        }
        let mut list: Vec<(Artist, u64)> = by_id.into_values().collect();
        list.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.name.cmp(&b.0.name)));
        list
    }
}

#[cfg(test)]
mod track_tests {
    use super::*;

    #[test]
    fn tempo_and_key_are_read_and_kept() {
        let track: Track = serde_json::from_str(r#"{"id":1,"bpm":111,"key":"D","keyScale":"MAJOR"}"#).unwrap();
        assert_eq!((track.bpm, track.key.as_deref(), track.key_scale.as_deref()), (Some(111.0), Some("D"), Some("MAJOR")));
        let back: Track = serde_json::from_str(&serde_json::to_string(&track).unwrap()).unwrap();
        assert_eq!((back.bpm, back.key.as_deref(), back.key_scale.as_deref()), (Some(111.0), Some("D"), Some("MAJOR")));
    }

    #[test]
    fn what_an_entry_of_a_playlist_has_is_read_and_kept() {
        let track: Track = serde_json::from_str(r#"{"id":1,"itemUuid":"e1","dateAdded":"2026-12-01T00:00:00.059+0000","isVideo":true}"#).unwrap();
        let back: Track = serde_json::from_str(&serde_json::to_string(&track).unwrap()).unwrap();
        for track in [track, back] {
            let entry = Entry { track_id: 1, item_id: Some("e1".into()) };
            assert_eq!(RemovedSong::from(&track), RemovedSong { entry, is_video: true, date_added: Some("2026-12-01T00:00:00.059+0000".into()) });
        }
        let odd: Track = serde_json::from_str(r#"{"id":1,"itemUuid":7,"dateAdded":8}"#).unwrap();
        assert_eq!((odd.item_id, odd.date_added), (None, None));
    }

    #[test]
    fn a_track_without_tempo_and_key_is_written_as_before() {
        let before = r#"{"id":1,"title":"","duration":0,"artist":null,"artists":null,"album":null,"audioQuality":null,"trackNumber":null,"imageId":null,"explicit":null,"url":null}"#;
        let track: Track = serde_json::from_str(before).unwrap();
        assert_eq!(serde_json::to_string(&track).unwrap(), before);
    }

    #[test]
    fn a_tempo_or_key_of_another_kind_does_not_cost_the_track() {
        for odd in [r#""bpm":"fast""#, r#""bpm":null"#, r#""bpm":0"#, r#""bpm":1e300"#, r#""key":7"#, r#""keyScale":[1]"#] {
            let track: Track = serde_json::from_str(&format!(r#"{{"id":1,{odd}}}"#)).unwrap_or_else(|e| panic!("{odd}: {e}"));
            assert_eq!((track.id, track.bpm, track.key, track.key_scale), (1, None, None, None), "{odd}");
        }
    }
}

#[cfg(test)]
mod rewind_tests {
    use super::*;

    #[test]
    fn an_artist_without_a_photo_gets_the_cover_tidal_shows_for_them() {
        let own: Artist = serde_json::from_value(serde_json::json!({"id": 1, "name": "A", "picture": "p", "selectedAlbumCoverFallback": "c"})).unwrap();
        assert_eq!(own.picture.as_deref(), Some("p"));
        let none: Artist = serde_json::from_value(serde_json::json!({"id": 2, "name": "B", "picture": null, "selectedAlbumCoverFallback": "c"})).unwrap();
        assert_eq!(none.picture.as_deref(), Some("c"));
        let bare: Artist = serde_json::from_value(serde_json::json!({"id": 3})).unwrap();
        assert!(bare.picture.is_none() && bare.name.is_empty());
        // what is kept on disk reads back the same
        let back: Artist = serde_json::from_str(&serde_json::to_string(&none).unwrap()).unwrap();
        assert_eq!(back.picture.as_deref(), Some("c"));
    }

    #[test]
    fn the_year_adds_up_its_months() {
        let a = |id: u64, name: &str| Artist { id, name: name.into(), picture: None };
        let r = Rewind {
            year: 2026,
            years: vec![2026],
            months: vec![
                ActivityMonth { year: 2026, month: 1, title: "Jan".into(), streams: 10, artists: vec![(a(1, "A"), 6), (a(2, "B"), 4)] },
                ActivityMonth { year: 2026, month: 2, title: "Feb".into(), streams: 20, artists: vec![(a(2, "B"), 15), (a(3, "C"), 5)] },
            ],
            playlists: Vec::new(),
        };
        assert_eq!(r.streams(), 30);
        let top: Vec<(u64, u64)> = r.top_artists().iter().map(|(a, n)| (a.id, *n)).collect();
        assert_eq!(top, [(2, 19), (1, 6), (3, 5)]);
    }
}
