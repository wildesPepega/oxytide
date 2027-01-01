//! Persisted user settings and session tokens.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer, Serialize};

use crate::eq::EqSettings;
use crate::model::{Playlist, Track};
use crate::scrobble::ListenHost;
use crate::transition::{Transition, TransitionMode};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub access_token: String,
    pub refresh_token: String,
    pub user_id: Option<u64>,
    pub user_name: String,
    pub user_picture: String,
    pub country_code: String,

    pub volume: f32,
    pub output_device: String,
    pub shuffle: bool,
    pub repeat: RepeatMode,
    /// When the queue runs out, TIDAL's radio of the last song keeps the music going.
    pub autoplay_radio: bool,
    pub discord: bool,
    /// Keep the song in Discord while it is paused (without the running clock).
    pub discord_when_paused: bool,
    /// The texts of the Discord status.
    pub discord_format: crate::presence::DiscordFormat,
    /// Media keys and the desktop's media controls (MPRIS / Windows SMTC).
    pub media_keys: bool,
    /// Tray icon.
    pub tray: bool,
    /// Handle `spotify:` and `tidal:` links (browsers offer to open them in oxytide).
    pub link_handler: bool,
    /// Colour the interface (accent, panels, menus) after the playing song's cover.
    pub theme_from_cover: bool,
    /// The blurred cover and its colours behind the app.
    pub cover_backdrop: bool,
    /// Play the looping videos that some albums have instead of their still cover.
    pub animated_covers: bool,
    /// The theme file in use (its id); empty = none picked, which is Flood.
    pub theme: String,
    #[serde(deserialize_with = "or_default")]
    pub motion: Motion,
    /// Load a small stream of the current song and the next one, to draw their loudness ahead of the music.
    #[serde(deserialize_with = "or_on")]
    pub whole_waveform: bool,
    /// Ask LRCLIB for lyrics. It is told title, artist, album and length of a song.
    #[serde(deserialize_with = "or_default")]
    pub word_lyrics: bool,
    /// The songs that show TIDAL's lyrics all the same, the oldest first. Changed by [`Settings::set_word_lyrics`].
    #[serde(deserialize_with = "or_default")]
    pub word_lyrics_off: Vec<u64>,
    /// The cover of the full-screen player rises in blocks with the music.
    #[serde(deserialize_with = "or_on")]
    pub cover_relief: bool,
    /// A mirror image below the cover in the full-screen player.
    pub cover_reflection: bool,
    /// A rainbow foil sheen on the cover that follows the mouse.
    pub cover_holo: bool,
    /// Drifting colour fields from the cover instead of the blurred cover as backdrop.
    pub fluid_backdrop: bool,
    /// Shifts the lyrics against the music (milliseconds, + = later), for latency of speakers or Bluetooth.
    pub lyric_offset_ms: i32,
    /// Lines far from the sung one are softly blurred.
    pub lyric_depth: bool,
    /// How large the whole interface is drawn (1.0 = 100 %).
    pub ui_scale: f32,
    /// How far a notch of the mouse wheel scrolls, against egui's own step (1.0).
    pub scroll_speed: f32,
    /// Scrobbling to Last.fm: the account name and its session key (a secret; empty: off).
    pub lastfm_user: String,
    pub lastfm_session: String,
    /// Scrobbling to `ListenBrainz`: the account name and its user token (a secret; empty: off).
    pub listenbrainz_user: String,
    pub listenbrainz_token: String,
    /// Who gets the listens instead, and the base address of that server (empty: listenbrainz.org).
    #[serde(deserialize_with = "or_default")]
    pub listenbrainz_host: ListenHost,
    pub listenbrainz_server: String,
    /// The Winamp look.
    pub winamp: WinampSettings,
    /// How the next cover takes over in the full-screen player.
    pub cover_effect: crate::cover3d::CoverEffect,
    /// Serve the now-playing overlay page on localhost, and the port for it.
    pub overlay: bool,
    pub overlay_port: u16,
    /// Listen on 0.0.0.0 so other devices on the network can reach the overlay and API.
    pub overlay_lan: bool,
    /// Web pages from any site, and pages opened as local files, may read the overlay API (off: only
    /// the overlay page itself and what is no web page, such as OBS browser sources and scripts).
    pub overlay_any_origin: bool,
    /// Serve the JSON API (`/api/now`, `/api/cover`).
    pub overlay_api: bool,
    /// The theme of the overlay page: the id of a built-in one or the name of an own file; empty = none picked,
    /// which is Waveform.
    #[serde(deserialize_with = "or_default")]
    pub overlay_theme: String,
    /// The overlay shows the line of the lyrics that is being sung.
    #[serde(deserialize_with = "or_default")]
    pub overlay_lyrics: bool,
    /// Look for a new version at startup (and every few hours).
    pub check_updates: bool,
    /// Download and install new versions without asking.
    pub auto_update: bool,
    /// Closing the window keeps oxytide running in the tray.
    pub close_to_tray: bool,
    /// A message of the desktop for each new song while the window is not in front (Linux).
    pub notify_songs: bool,
    /// How one track leads into the next. With `mix` it stays `Crossfade`: versions up to 1.6.0 drop the whole file for
    /// a mode they do not know. Read by [`Settings::transition`], changed by [`Settings::set_transition`].
    #[serde(deserialize_with = "or_default")]
    pub transition: TransitionMode,
    #[serde(deserialize_with = "or_default")]
    pub mix: bool,
    /// Playlists and mixes whose songs are mixed whatever `transition` says.
    #[serde(deserialize_with = "or_default")]
    pub mix_lists: Vec<String>,
    /// How lists are sorted that are not in their original order.
    #[serde(deserialize_with = "or_default")]
    pub list_orders: BTreeMap<String, String>,
    /// Crossfade length in seconds.
    pub crossfade_secs: f32,
    /// Make songs about equally loud (TIDAL's `ReplayGain` values).
    pub normalize: bool,
    /// … by album instead of by song: an album's quiet and loud songs stay as they are.
    pub normalize_album: bool,
    /// The best quality to stream (less needs less data).
    pub stream_quality: StreamQuality,
    /// The quality downloaded songs are saved in.
    pub download_quality: StreamQuality,
    /// Where downloads go (empty: `<data>/oxytide/downloads`).
    pub download_dir: String,
    /// Space downloads may take at most (GB, 0: no limit).
    pub download_limit_gb: f32,
    /// Space downloads always leave free on the disk (GB).
    pub download_min_free_gb: f32,
    /// Downloads wait until this is switched off again.
    pub downloads_paused: bool,
    /// Told once that there is no tray icon on this desktop.
    pub no_tray_noted: bool,
    /// Told once that Flood is the new look. A file from before the key says false.
    #[serde(default)]
    pub flood_noted: bool,
    /// The last year whose Rewind was opened (the settings button points to it until then).
    pub rewind_seen: i32,

    pub eq: EqSettings,
    pub recent_searches: Vec<String>,
    /// Library sidebar shows names (true) or only covers (false).
    pub sidebar_expanded: bool,
    /// The track that was playing when the app was last used.
    pub last_track: Option<Track>,
    /// Where in that track playback was when the app was closed (seconds).
    pub last_position: f64,
    /// Playlist/album/mix the last track was played from (`None` for single songs).
    pub last_source: Option<String>,
    /// That list with its name.
    #[serde(deserialize_with = "or_default")]
    pub last_list: Option<Playlist>,
    /// Where that track is in the kept queue, and in its shuffled order.
    pub last_index: usize,
    pub last_shuffle_pos: usize,
    /// Which search hint the last start showed (the next start shows another one).
    pub last_search_hint: usize,
    /// Jams: the server (`host:port`; empty: the built-in one, read through `jam_server()`), the name the others see (empty: the
    /// account's), and how much earlier this app's sound starts, for headphones that lag (ms,
    /// read through `jam_offset_ms()`).
    pub jam_server: String,
    pub jam_name: String,
    pub jam_offset_ms: i32,
    /// Jams: the start dialog's switch as last set (a preference, not jam data): friends connect
    /// straight to this app.
    pub jam_direct: bool,
}

/// The Winamp look: whether it is on and how it is set up.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WinampSettings {
    pub enabled: bool,
    /// The skin's file name in the skins folder; empty: Oxytide's own.
    pub skin: String,
    pub double: bool,
    pub equalizer: bool,
    pub playlist: bool,
    /// The main window rolled up to its title bar.
    pub shade: bool,
    /// The clock counts down.
    pub remaining: bool,
    /// Above other windows (Winamp's A); not every desktop allows it.
    pub on_top: bool,
    pub vis: VisMode,
    /// Left/right balance, -1 … 1 (only while the Winamp look is on).
    pub balance: f32,
}

impl Default for WinampSettings {
    fn default() -> Self {
        Self { enabled: false, skin: String::new(), double: false, equalizer: true, playlist: true, shade: false, remaining: false, on_top: false, vis: VisMode::Spectrum, balance: 0.0 }
    }
}

/// What the little display of the Winamp look shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum VisMode {
    #[default]
    Spectrum,
    Oscilloscope,
    Off,
}

/// How much of the interface moves with the music.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Motion {
    #[default]
    Full,
    Calm,
}

/// A value that this version does not know, which would otherwise cost all the other settings, is the default.
fn or_default<'de, D: Deserializer<'de>, T: DeserializeOwned + Default>(from: D) -> Result<T, D::Error> {
    let value = serde_json::Value::deserialize(from)?;
    Ok(serde_json::from_value(value).unwrap_or_default())
}

/// As `or_default`, for a switch that is on by default.
fn or_on<'de, D: Deserializer<'de>>(from: D) -> Result<bool, D::Error> {
    Ok(serde_json::Value::deserialize(from)?.as_bool().unwrap_or(true))
}

/// The best stream quality to ask TIDAL for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum StreamQuality {
    /// The best there is (in practice lossless FLAC, about 1 GB per 10 hours more than High).
    #[default]
    Lossless,
    /// AAC, 320 kbit/s.
    High,
    /// AAC, 96 kbit/s (for slow or metered connections).
    Low,
}

impl StreamQuality {
    /// TIDAL's name of the best quality to try.
    pub fn api(self) -> &'static str {
        match self {
            StreamQuality::Lossless => "HI_RES_LOSSLESS",
            StreamQuality::High => "HIGH",
            StreamQuality::Low => "LOW",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RepeatMode {
    Off,
    All,
    One,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            access_token: String::new(),
            refresh_token: String::new(),
            user_id: None,
            user_name: String::new(),
            user_picture: String::new(),
            country_code: "US".to_string(),
            volume: 0.8,
            output_device: String::new(),
            shuffle: false,
            repeat: RepeatMode::Off,
            autoplay_radio: true,
            discord: true,
            discord_when_paused: false,
            discord_format: crate::presence::DiscordFormat::default(),
            media_keys: true,
            tray: false,
            link_handler: true,
            theme_from_cover: true,
            cover_backdrop: true,
            animated_covers: true,
            theme: String::new(),
            motion: Motion::Full,
            whole_waveform: true,
            word_lyrics: false,
            word_lyrics_off: Vec::new(),
            cover_relief: true,
            cover_reflection: true,
            cover_holo: true,
            fluid_backdrop: false,
            lyric_offset_ms: 0,
            lyric_depth: true,
            ui_scale: 1.0,
            scroll_speed: 2.0,
            lastfm_user: String::new(),
            lastfm_session: String::new(),
            listenbrainz_user: String::new(),
            listenbrainz_token: String::new(),
            listenbrainz_host: ListenHost::ListenBrainz,
            listenbrainz_server: String::new(),
            winamp: WinampSettings::default(),
            cover_effect: crate::cover3d::CoverEffect::default(),
            overlay: false,
            overlay_port: 7788,
            overlay_lan: false,
            overlay_any_origin: false,
            overlay_api: false,
            overlay_theme: String::new(),
            overlay_lyrics: false,
            check_updates: true,
            auto_update: false,
            close_to_tray: false,
            notify_songs: false,
            transition: TransitionMode::Off,
            mix: false,
            mix_lists: Vec::new(),
            list_orders: BTreeMap::new(),
            crossfade_secs: 6.0,
            normalize: true,
            normalize_album: false,
            stream_quality: StreamQuality::Lossless,
            jam_server: String::new(),
            jam_name: String::new(),
            jam_offset_ms: 0,
            jam_direct: false,
            download_quality: StreamQuality::Lossless,
            download_dir: String::new(),
            download_limit_gb: 0.0,
            download_min_free_gb: 2.0,
            downloads_paused: false,
            no_tray_noted: false,
            flood_noted: true,
            rewind_seen: 0,
            eq: EqSettings::default(),
            recent_searches: Vec::new(),
            sidebar_expanded: false,
            last_track: None,
            last_position: 0.0,
            last_source: None,
            last_list: None,
            last_index: 0,
            last_shuffle_pos: 0,
            last_search_hint: usize::MAX,
        }
    }
}

impl Settings {
    pub fn transition(&self) -> Transition {
        let mode = if self.mix && self.transition == TransitionMode::Crossfade { TransitionMode::Mix } else { self.transition };
        Transition { mode, seconds: self.crossfade_secs }
    }

    pub fn set_transition(&mut self, mode: TransitionMode) {
        self.mix = mode == TransitionMode::Mix;
        self.transition = if self.mix { TransitionMode::Crossfade } else { mode };
    }

    pub fn mixes(&self, list: &str) -> bool {
        self.mix_lists.iter().any(|mixed| mixed == list)
    }

    pub fn set_mixes(&mut self, list: &str, is_on: bool) {
        self.mix_lists.retain(|mixed| mixed != list);
        if is_on {
            self.mix_lists.push(list.into());
        }
    }

    pub fn normalize(&self) -> crate::audio::Normalize {
        match (self.normalize, self.normalize_album) {
            (false, _) => crate::audio::Normalize::Off,
            (true, false) => crate::audio::Normalize::Track,
            (true, true) => crate::audio::Normalize::Album,
        }
    }

    /// The scrobbling accounts that are connected.
    pub fn scrobble_accounts(&self) -> crate::scrobble::Accounts {
        crate::scrobble::Accounts {
            lastfm_session: self.lastfm_session.clone(),
            listenbrainz_token: self.listenbrainz_token.clone(),
            listenbrainz_server: self.listenbrainz_server.clone(),
        }
    }

    pub fn is_logged_in(&self) -> bool {
        !self.refresh_token.is_empty()
    }

    pub fn load() -> Self {
        Self::load_from(&dir().join(FILE))
    }

    /// The jam server to start and join with: the one set, or else the built-in one.
    pub fn jam_server(&self) -> &str {
        match self.jam_server.trim() {
            "" => DEFAULT_JAM_SERVER,
            set => set,
        }
    }

    /// The jam offset within its range (±500 ms), whatever the file says.
    pub fn jam_offset_ms(&self) -> i32 {
        self.jam_offset_ms.clamp(-JAM_OFFSET_MAX_MS, JAM_OFFSET_MAX_MS)
    }

    /// Whether this song may show LRCLIB's lyrics, as far as the settings go.
    pub fn uses_word_lyrics(&self, song: u64) -> bool {
        self.word_lyrics && !self.word_lyrics_off.contains(&song)
    }

    /// The songs that would show LRCLIB's lyrics if they were not switched off.
    pub fn songs_without_lrclib(&self) -> &[u64] {
        if self.word_lyrics { &self.word_lyrics_off } else { &[] }
    }

    pub fn set_word_lyrics(&mut self, song: u64, is_on: bool) {
        self.word_lyrics_off.retain(|off| *off != song);
        if !is_on {
            self.word_lyrics_off.push(song);
            let surplus = self.word_lyrics_off.len().saturating_sub(WORD_LYRICS_OFF_MAX);
            self.word_lyrics_off.drain(..surplus);
        }
    }

    fn load_from(path: &std::path::Path) -> Self {
        let Ok(text) = std::fs::read_to_string(path) else { return Settings::default() };
        #[cfg(unix)]
        {
            // older versions wrote the file (it holds the sign-in) readable for everyone
            use std::os::unix::fs::PermissionsExt;
            if std::fs::metadata(path).is_ok_and(|m| m.permissions().mode() & 0o077 != 0) {
                let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
            }
        }
        serde_json::from_str(&text).unwrap_or_else(|e| {
            // keep the damaged file: the next save would otherwise throw away the sign-in and every setting
            let backup = path.with_extension("json.broken");
            let kept = crate::fsx::write_private(&backup, text.as_bytes()).is_ok();
            log::warn!("settings parse error ({e}), using defaults{}", if kept { format!("; the old file is kept as {}", backup.display()) } else { String::new() });
            Settings::default()
        })
    }

    pub fn save(&self) {
        if let Some(dir) = own_dir() {
            self.save_to(&dir.join(FILE));
        }
    }

    fn save_to(&self, path: &std::path::Path) {
        match serde_json::to_string_pretty(self) {
            // private (it holds the sign-in) and atomic (a crash while saving cannot leave half a file)
            Ok(text) => {
                if let Err(e) = crate::fsx::write_private(path, text.as_bytes()) {
                    log::warn!("failed to save settings: {e}");
                }
            }
            Err(e) => log::warn!("failed to serialize settings: {e}"),
        }
    }
}

const FILE: &str = "settings.json";

fn dir() -> PathBuf {
    dirs::config_dir().unwrap_or_else(|| PathBuf::from(".")).join("oxytide")
}

/// Where the settings and what lies beside them are written. Demo runs (screenshots) and tests without a folder of
/// their own have none: they work on made-up data, which must never replace the real one.
pub fn own_dir() -> Option<PathBuf> {
    #[cfg(test)]
    return TEST_DIR.with_borrow(Clone::clone);
    #[cfg(not(test))]
    {
        #[cfg(debug_assertions)]
        if crate::demo::enabled() {
            return None;
        }
        Some(dir())
    }
}

#[cfg(test)]
thread_local! {
    static TEST_DIR: std::cell::RefCell<Option<PathBuf>> = const { std::cell::RefCell::new(None) };
}

/// The folder of the settings for this thread's test, until it is dropped.
#[cfg(test)]
pub struct TestDir(pub PathBuf);

#[cfg(test)]
pub fn test_dir() -> TestDir {
    static MADE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = MADE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let path = std::env::temp_dir().join(format!("oxytide-settings-{}-{n}", std::process::id()));
    TEST_DIR.set(Some(path.clone()));
    TestDir(path)
}

#[cfg(test)]
impl Drop for TestDir {
    fn drop(&mut self) {
        TEST_DIR.set(None);
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The interface size that is used for `wanted`: between 50 and 200 %, 100 % for nonsense.
pub fn ui_scale(wanted: f32) -> f32 {
    if wanted.is_finite() { wanted.clamp(0.5, 2.0) } else { 1.0 }
}

/// egui's own step for a notch of the mouse wheel, in points.
pub const WHEEL_STEP: f32 = 40.0;

const WORD_LYRICS_OFF_MAX: usize = 5000;

pub const JAM_OFFSET_MAX_MS: i32 = 500;
/// The jam server used while none is set (replaceable in Settings, Jam).
pub const DEFAULT_JAM_SERVER: &str = "jam.nein.live:25660";

/// How far a notch of the mouse wheel scrolls (in points) at the speed `wanted`.
pub fn wheel_step(wanted: f32) -> f32 {
    WHEEL_STEP * if wanted.is_finite() { wanted.clamp(0.5, 5.0) } else { 2.0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_interface_size_stays_usable() {
        assert!((ui_scale(1.25) - 1.25).abs() < f32::EPSILON);
        assert!((ui_scale(0.2) - 0.5).abs() < f32::EPSILON);
        assert!((ui_scale(5.0) - 2.0).abs() < f32::EPSILON);
        assert!((ui_scale(f32::NAN) - 1.0).abs() < f32::EPSILON);
        // files written before the option existed open at 100 %
        let s: Settings = serde_json::from_str(r#"{"volume": 0.5}"#).unwrap();
        assert!((s.ui_scale - 1.0).abs() < f32::EPSILON);
    }

    #[test]
    fn the_wheel_scrolls_further_than_eguis_own_step_and_stays_sane() {
        // files written before the option existed scroll at the new speed
        let s: Settings = serde_json::from_str(r#"{"volume": 0.5}"#).unwrap();
        assert!((wheel_step(s.scroll_speed) - 80.0).abs() < f32::EPSILON);
        assert!((wheel_step(1.0) - WHEEL_STEP).abs() < f32::EPSILON);
        assert!((wheel_step(0.0) - 20.0).abs() < f32::EPSILON);
        assert!((wheel_step(99.0) - 200.0).abs() < f32::EPSILON);
        assert!((wheel_step(f32::NAN) - 80.0).abs() < f32::EPSILON);
    }

    #[test]
    fn old_settings_without_jam_fields_still_load() {
        let s: Settings = serde_json::from_str(r#"{"refresh_token": "r", "volume": 0.5}"#).unwrap();
        assert_eq!(s.refresh_token, "r");
        assert_eq!((s.jam_server.as_str(), s.jam_name.as_str(), s.jam_offset_ms()), ("", "", 0));
        let s: Settings = serde_json::from_str(r#"{"jam_offset_ms": 9000}"#).unwrap();
        assert_eq!(s.jam_offset_ms(), 500);
        let s: Settings = serde_json::from_str(r#"{"jam_offset_ms": -9000}"#).unwrap();
        assert_eq!(s.jam_offset_ms(), -500);
    }

    #[test]
    fn an_empty_jam_server_means_the_built_in_one() {
        assert_eq!(Settings::default().jam_server(), "jam.nein.live:25660");
        let s: Settings = serde_json::from_str(r#"{"jam_server": "  "}"#).unwrap();
        assert_eq!(s.jam_server(), DEFAULT_JAM_SERVER);
        let s: Settings = serde_json::from_str(r#"{"jam_server": " jam.example.org:9000 "}"#).unwrap();
        assert_eq!(s.jam_server(), "jam.example.org:9000");
    }

    #[test]
    fn old_settings_have_the_beta_switch_off() {
        let s: Settings = serde_json::from_str(r#"{"refresh_token": "r", "jam_server": "jam.example.org"}"#).unwrap();
        assert!(!s.jam_direct);
        assert!(!Settings::default().jam_direct);
    }

    #[test]
    fn a_listen_host_nobody_knows_costs_nothing_else() {
        let settings: Settings = serde_json::from_str(r#"{"listenbrainz_host": "Elsewhere", "refresh_token": "r"}"#).unwrap();
        assert_eq!((settings.listenbrainz_host, settings.refresh_token.as_str()), (ListenHost::ListenBrainz, "r"));
        let tidalwave: Settings = serde_json::from_str(r#"{"listenbrainz_host": "Tidalwave"}"#).unwrap();
        assert_eq!(tidalwave.listenbrainz_host, ListenHost::Tidalwave);
    }

    #[test]
    fn a_motion_nobody_knows_is_full_and_costs_nothing_else() {
        let motion = |text: &str| {
            let settings: Settings = serde_json::from_str(text).unwrap_or_else(|error| panic!("{text}: {error}"));
            assert_eq!(settings.refresh_token, "r", "{text}");
            settings.motion
        };
        assert_eq!(motion(r#"{"refresh_token": "r"}"#), Motion::Full);
        assert_eq!(motion(r#"{"refresh_token": "r", "motion": "Calm"}"#), Motion::Calm);
        for unknown in [r#""Wild""#, "3", "null", r#"{"Calm": 1}"#, "[]"] {
            assert_eq!(motion(&format!(r#"{{"motion": {unknown}, "refresh_token": "r"}}"#)), Motion::Full);
        }
        let calm = Settings { motion: Motion::Calm, refresh_token: "r".into(), ..Settings::default() };
        assert_eq!(motion(&serde_json::to_string(&calm).unwrap()), Motion::Calm);
    }

    #[test]
    fn a_waveform_setting_nobody_knows_is_on_and_costs_nothing_else() {
        let is_on = |text: &str| {
            let settings: Settings = serde_json::from_str(text).unwrap_or_else(|error| panic!("{text}: {error}"));
            assert_eq!((settings.refresh_token.as_str(), settings.motion), ("r", Motion::Calm), "{text}");
            settings.whole_waveform
        };
        assert!(is_on(r#"{"refresh_token": "r", "motion": "Calm"}"#));
        for unknown in [r#""Next""#, "3", "null", r#"{"songs": 1}"#, "[]", r#""false""#] {
            assert!(is_on(&format!(r#"{{"whole_waveform": {unknown}, "refresh_token": "r", "motion": "Calm"}}"#)), "{unknown}");
        }
        for chosen in [true, false] {
            let settings = Settings { whole_waveform: chosen, motion: Motion::Calm, refresh_token: "r".into(), ..Settings::default() };
            assert_eq!(is_on(&serde_json::to_string(&settings).unwrap()), chosen);
        }
    }

    #[test]
    fn a_file_with_mix_costs_older_versions_nothing() {
        #[derive(Debug, Default, PartialEq, serde::Deserialize)]
        enum OldMode {
            #[default]
            Off,
            #[serde(alias = "Automix")]
            Crossfade,
        }
        #[derive(Default, serde::Deserialize)]
        #[serde(default)]
        struct OldSettings {
            refresh_token: String,
            transition: OldMode,
            crossfade_secs: f32,
        }
        for (mode, old) in [(TransitionMode::Off, OldMode::Off), (TransitionMode::Crossfade, OldMode::Crossfade), (TransitionMode::Mix, OldMode::Crossfade)] {
            let mut settings = Settings { refresh_token: "r".into(), crossfade_secs: 4.5, ..Settings::default() };
            settings.set_transition(mode);
            assert_eq!(settings.transition(), Transition { mode, seconds: 4.5 });
            let file = serde_json::to_string_pretty(&settings).unwrap();
            let read: OldSettings = serde_json::from_str(&file).unwrap_or_else(|error| panic!("{mode:?}: {error}"));
            assert_eq!((read.refresh_token.as_str(), read.transition, read.crossfade_secs), ("r", old, 4.5), "{mode:?}");
            let read: Settings = serde_json::from_str(&file).unwrap();
            assert_eq!((read.refresh_token.as_str(), read.transition()), ("r", Transition { mode, seconds: 4.5 }));
        }
        // whatever the app has in memory
        assert_eq!(serde_json::to_string(&TransitionMode::Mix).unwrap(), "\"Crossfade\"");
    }

    #[test]
    fn a_transition_nobody_knows_costs_nothing_else() {
        let read = |text: &str| {
            let settings: Settings = serde_json::from_str(text).unwrap_or_else(|error| panic!("{text}: {error}"));
            assert_eq!(settings.refresh_token, "r", "{text}");
            settings.transition().mode
        };
        assert_eq!(read(r#"{"refresh_token": "r"}"#), TransitionMode::Off);
        assert_eq!(read(r#"{"refresh_token": "r", "transition": "Automix"}"#), TransitionMode::Crossfade);
        assert_eq!(read(r#"{"refresh_token": "r", "transition": "Crossfade", "mix": true}"#), TransitionMode::Mix);
        assert_eq!(read(r#"{"refresh_token": "r", "transition": "Off", "mix": true}"#), TransitionMode::Off);
        for unknown in [r#""Spin""#, "3", "null", "[]"] {
            assert_eq!(read(&format!(r#"{{"transition": {unknown}, "refresh_token": "r"}}"#)), TransitionMode::Off);
            assert_eq!(read(&format!(r#"{{"transition": "Crossfade", "mix": {unknown}, "refresh_token": "r"}}"#)), TransitionMode::Crossfade);
            assert_eq!(read(&format!(r#"{{"transition": "Crossfade", "mix_lists": {unknown}, "refresh_token": "r"}}"#)), TransitionMode::Crossfade);
        }
    }

    #[test]
    fn odd_list_orders_cost_no_other_setting() {
        let read = |text: &str| {
            let settings: Settings = serde_json::from_str(text).unwrap_or_else(|error| panic!("{text}: {error}"));
            assert_eq!(settings.refresh_token, "r", "{text}");
            settings.list_orders
        };
        assert!(read(r#"{"refresh_token": "r"}"#).is_empty());
        for odd in ["3", "null", r#"["added"]"#, r#"{"a": "added", "b": 3}"#] {
            assert!(read(&format!(r#"{{"list_orders": {odd}, "refresh_token": "r"}}"#)).is_empty(), "{odd}");
        }
        let orders: BTreeMap<String, String> = [("a".into(), "-added".into()), ("b".into(), "of a later version".into())].into();
        let settings = Settings { list_orders: orders.clone(), refresh_token: "r".into(), ..Settings::default() };
        assert_eq!(read(&serde_json::to_string(&settings).unwrap()), orders);
    }

    #[test]
    fn an_odd_last_list_costs_no_other_setting() {
        let read = |list: &str| {
            let settings: Settings = serde_json::from_str(&format!(r#"{{"last_list": {list}, "refresh_token": "r"}}"#)).unwrap_or_else(|error| panic!("{list}: {error}"));
            assert_eq!(settings.refresh_token, "r", "{list}");
            settings.last_list
        };
        for odd in ["3", "null", "[]", r#""Evening""#, r#"{"uuid": 3}"#] {
            assert!(read(odd).is_none_or(|list| list.uuid.is_empty()), "{odd}");
        }
        let list = Playlist { uuid: "a".into(), title: "Evening".into(), ..Playlist::default() };
        assert_eq!(read(&serde_json::to_string(&list).unwrap()).map(|list| (list.uuid, list.title)), Some(("a".into(), "Evening".into())));
    }

    #[test]
    fn lrclib_is_off_until_it_is_switched_on() {
        assert!(!Settings::default().word_lyrics);
        for text in ["{}", r#"{"word_lyrics": 1, "word_lyrics_off": "all"}"#, r#"{"word_lyrics": null, "word_lyrics_off": null}"#] {
            let settings: Settings = serde_json::from_str(text).unwrap();
            assert!(!settings.word_lyrics && settings.word_lyrics_off.is_empty(), "{text}");
        }
        let mut settings = Settings { word_lyrics: true, ..Settings::default() };
        settings.set_word_lyrics(7, false);
        let settings: Settings = serde_json::from_str(&serde_json::to_string(&settings).unwrap()).unwrap();
        assert!(settings.uses_word_lyrics(6) && !settings.uses_word_lyrics(7));
        assert!(!Settings::default().uses_word_lyrics(6));
    }

    #[test]
    fn of_5001_songs_without_lrclib_the_oldest_is_forgotten() {
        let mut settings = Settings::default();
        (1..=5000).for_each(|song| settings.set_word_lyrics(song, false));
        settings.set_word_lyrics(1, false);
        assert_eq!((settings.word_lyrics_off.len(), settings.word_lyrics_off[0]), (5000, 2), "it is the newest one now");
        settings.set_word_lyrics(5001, false);
        assert_eq!((settings.word_lyrics_off.len(), settings.word_lyrics_off[0]), (5000, 3));
        settings.set_word_lyrics(5001, true);
        assert_eq!((settings.word_lyrics_off.len(), settings.word_lyrics_off.last()), (4999, Some(&1)));
    }

    #[test]
    fn only_a_file_from_before_owes_the_note() {
        let before: Settings = serde_json::from_str(r#"{"volume": 0.5}"#).unwrap();
        assert!(!before.flood_noted);
        let new = Settings::default();
        assert!(new.flood_noted);
        assert!(serde_json::from_str::<Settings>(&serde_json::to_string(&new).unwrap()).unwrap().flood_noted);

        let dir = std::env::temp_dir().join(format!("oxytide-noted-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("settings.json");
        assert!(Settings::load_from(&path).flood_noted, "no file: a new user");
        // A file that cannot be read or understood gives the settings of a new user.
        for broken in [&b"\xff"[..], b"{\"volume\": oops"] {
            std::fs::write(&path, broken).unwrap();
            assert!(Settings::load_from(&path).flood_noted);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_damaged_file_is_kept_aside_and_saving_is_private() {
        let dir = std::env::temp_dir().join(format!("oxytide-config-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("settings.json");
        std::fs::write(&path, "{\"refresh_token\": \"abc\", oops").unwrap();
        let s = Settings::load_from(&path);
        assert_eq!(s.refresh_token, "");
        assert!(std::fs::read_to_string(dir.join("settings.json.broken")).unwrap().contains("abc"));

        let s = Settings { refresh_token: "xyz".into(), ..Settings::default() };
        s.save_to(&path);
        assert_eq!(Settings::load_from(&path).refresh_token, "xyz");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_old_settings_file_has_it_off() {
        let dir = std::env::temp_dir().join(format!("oxytide-config-songs-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("settings.json");
        std::fs::write(&path, r#"{"refresh_token": "r", "close_to_tray": true}"#).unwrap();
        let s = Settings::load_from(&path);
        assert!(s.close_to_tray && !s.notify_songs);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_theme_of_the_overlay_costs_no_other_setting() {
        for (field, theme) in [("", ""), (r#", "overlay_theme": 5"#, ""), (r#", "overlay_theme": null"#, ""), (r#", "overlay_theme": ["x"]"#, ""), (r#", "overlay_theme": "mine""#, "mine")] {
            let dir = test_dir();
            std::fs::create_dir_all(&dir.0).unwrap();
            let path = dir.0.join(FILE);
            std::fs::write(&path, format!(r#"{{"refresh_token": "r", "overlay_port": 7790{field}}}"#)).unwrap();
            let s = Settings::load_from(&path);
            assert_eq!((s.refresh_token.as_str(), s.overlay_port, s.overlay_theme.as_str()), ("r", 7790, theme), "{field}");
        }
    }

    #[test]
    fn the_lyrics_of_the_overlay_cost_no_other_setting() {
        for (field, is_on) in [("", false), (r#", "overlay_lyrics": null"#, false), (r#", "overlay_lyrics": "yes""#, false), (r#", "overlay_lyrics": true"#, true)] {
            let dir = test_dir();
            std::fs::create_dir_all(&dir.0).unwrap();
            let path = dir.0.join(FILE);
            std::fs::write(&path, format!(r#"{{"refresh_token": "r", "overlay_port": 7790{field}}}"#)).unwrap();
            let s = Settings::load_from(&path);
            assert_eq!((s.refresh_token.as_str(), s.overlay_port, s.overlay_lyrics), ("r", 7790, is_on), "{field}");
        }
    }

    #[test]
    fn settings_of_0_8_4_load_with_the_removed_options_ignored() {
        // the options that are gone (song cache, plugins, visualizer, glow, recorder) must not
        // cost the sign-in or any other setting
        let old = r#"{
            "access_token": "a", "refresh_token": "r", "user_id": 7, "user_name": "N",
            "volume": 0.5, "tray": true, "close_to_tray": true, "stream_quality": "High",
            "noctalia_visualizer": true, "plugins_enabled": true, "plugin_dev_mode": false,
            "plugin_cfg": {"x": {"y": 1}}, "lyric_glow": true, "overlay_recording": true,
            "cache_audio": true, "cache_limit_gb": 4.0, "overlay_port": 7790
        }"#;
        let dir = std::env::temp_dir().join(format!("oxytide-config-old-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("settings.json");
        std::fs::write(&path, old).unwrap();
        let s = Settings::load_from(&path);
        assert_eq!((s.access_token.as_str(), s.refresh_token.as_str(), s.user_id), ("a", "r", Some(7)));
        assert!(s.tray && s.close_to_tray);
        assert_eq!(s.stream_quality, StreamQuality::High);
        assert_eq!(s.overlay_port, 7790);
        assert!((s.volume - 0.5).abs() < f32::EPSILON);
        assert!(!dir.join("settings.json.broken").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}