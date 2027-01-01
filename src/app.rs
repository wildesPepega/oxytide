//! The egui application: login, library, search, player, equaliser and settings.

mod between_rows;
mod controls;
mod elsewhere;
mod eq_view;
mod heard;
mod jam;
mod jam_view;
mod kept_queue;
mod list_order;
mod mix_view;
mod mixing;
mod overlay_look;
mod own_mixes;
mod pieces;
mod playing_list;
mod playlist_drag;
mod playlist_edit;
mod queue_edit;
mod refresh;
mod save_queue;
mod saved;
mod selection;
mod settings_kit;
mod settings_view;
mod sight;
mod silence;
mod sleep;
mod song_message;
#[cfg(test)]
pub(crate) mod test_app;
mod theme_folder;
mod theme_fonts;
mod themes_ui;
#[cfg(test)]
mod way_out;
mod winamp_view;

use std::collections::{HashMap, HashSet};

use crate::lru::Lru;
use std::ops::Range;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use eframe::egui::{self, Color32, RichText, TextureHandle};

use crate::audio::{Audio, AudioCmd, AudioEv, OutputDevice};
use crate::config::{RepeatMode, Settings};
use crate::system::{Controls, NowPlaying, SysEvent, System};
use crate::update::{self, Release, UpdateEv, Updater};
use crate::discord::{Discord, DiscordCmd};
use crate::scrobble::{ScrobbleCmd, ScrobbleEv, Service};
use crate::eq::EqShared;
use crate::link;
use crate::nav::shuffle_with;
use crate::model::{total_length, Album, Artist, ArtistPage, CreditGroup, Entry, ImportTrack, ItemId, Lyrics, Playlist, Saved, SearchResults, Song, Track};
use crate::net::{Cmd, Ev, Net, Opened};
use crate::own_changes::keep_shown;
use crate::pulse::Pulse;
use crate::theme::parts::Rows;
use crate::theme::read::{glass, Background, Colors, Design};
use crate::theme::{self, color, file_look, look, popup_look, set_look, with_look, Look};
use crate::timeline::Axis;
use crate::transition::Transition;
use crate::ui::{self, action_button, icons, pill, pointer_on_hover};
#[cfg(test)]
pub use pieces::covers_of_a_glide;
use controls::Control;
use elsewhere::{By, Pause};
use list_order::{list_rows, ListOrder, ListSort, ShownRows};
use pieces::{beside, WallKind, HEADER_HEIGHT};
use playlist_edit::{add_to_playlist_menu, Chosen, PlaylistStep, Songs, Undo};
use queue_edit::Step;
use sight::Sight;
use sleep::Sleep;

const COVER_ROW: u32 = 160;
const COVER_NOW: u32 = 320;

#[derive(Clone, Copy, PartialEq, Eq)]
enum View {
    Search,
    Playlists,
    Artist,
    Import,
    Rewind,
}

/// One track of a Spotify playlist being imported, and its TIDAL match.
struct ImportItem {
    src: ImportTrack,
    found: Option<Track>,
    /// The match agrees on title, artist and length.
    sure: bool,
    selected: bool,
    /// Matching for this track has finished.
    checked: bool,
}

struct ImportState {
    job: u64,
    cover: Option<String>,
    items: Vec<ImportItem>,
    /// The playlist itself has been read (matching may still be running).
    loaded: bool,
    /// Name of the TIDAL playlist to create.
    title: String,
}

/// A place the user can navigate back or forward to.
#[derive(Clone)]
enum Loc {
    Home,
    Search,
    Playlist(OpenPlaylist),
    Artist(u64),
    Import(u64),
    Rewind,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SearchTab {
    All,
    Tracks,
    Albums,
    Artists,
    Playlists,
}

/// How the last request for the page Home went, or that for the artists followed. What is known stays, whatever this says.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
enum HomeLoad {
    #[default]
    Waiting,
    Done,
    Failed,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum NowTab {
    Lyrics,
    Credits,
}

#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
enum SettingsTab {
    Playback,
    Equalizer,
    Downloads,
    Appearance,
    Discord,
    Jam,
    Scrobbling,
    Overlay,
    System,
    Shortcuts,
    Account,
}

const LIKED_UUID: &str = "liked";

/// A song in a jam that does not play here.
const JAM_UNAVAILABLE: &str = "This song isn't available for you, the others keep listening";

/// So many seconds have to be heard after a break before the same song is loaded again for another one.
const FURTHER: f64 = 10.0;

/// How long the app waits at its end for changes of playlists at most.
const CLOSING: Duration = Duration::from_secs(3);

/// The page of a song on the web.
fn song_page(track: &Track) -> String {
    track.url.clone().unwrap_or_else(|| format!("https://tidal.com/browse/track/{}", track.id))
}

/// A track as the overlay API describes it.
fn overlay_brief(t: &Track, liked: &HashSet<u64>) -> crate::overlay::Brief {
    crate::overlay::Brief {
        id: t.id,
        title: t.title.clone(),
        artist: t.artist_name(),
        artists: t.artist_list().iter().map(|a| a.name.clone()).collect(),
        album: t.album_title(),
        cover: t.cover_url(COVER_NOW).unwrap_or_default(),
        duration: f64::from(t.duration),
        url: song_page(t),
        liked: liked.contains(&t.id),
    }
}

#[derive(Clone, PartialEq, Eq)]
enum PlAction {
    Open,
    Play,
    Shuffle,
    /// To the end of the queue.
    Queue,
    AddTo(playlist_edit::Into),
    AddToNew,
    /// Keep it for offline, or let it go.
    Download(bool),
    /// Mix its songs, whatever the setting says.
    Mix(bool),
    /// Add it to the library, or take it out.
    Save(bool),
    Share(ShareTarget),
    /// Title, description and cover.
    Edit,
    Delete,
}

/// Which service's link "Share" copies.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ShareTarget {
    Tidal,
    Spotify,
    Youtube,
    /// linkhop page listing every service.
    All,
}

/// What a card or library row needs to know to draw its indicators and menu.
struct CardState<'a> {
    /// Of the playlist, album or artist.
    uuid: &'a str,
    id: egui::Id,
    /// The user's own.
    playlists: &'a [Playlist],
    playing_here: bool,
    playing: bool,
    own: bool,
    /// Albums and artists can be shared as a linkhop link.
    shareable: bool,
    /// Whether it is kept for offline, or `None` if it cannot be.
    download: Option<bool>,
    /// Whether its songs are mixed, or `None` if it has no say in that.
    mix: Option<bool>,
    /// Whether it is saved to the library, or `None` if it cannot be.
    saved: Option<bool>,
    bars: [f32; VIZ_BARS],
}

enum Dialog {
    Edit {
        uuid: String,
        title: String,
        description: String,
        /// Image chosen for the new cover.
        cover: Option<std::path::PathBuf>,
        /// The playlist's current cover, to show.
        current: Option<String>,
        /// Go back to the generated cover.
        remove: bool,
    },
    Delete { uuid: String, title: String },
    Create { text: String },
    /// A new playlist with these songs.
    NewWith { text: String, songs: Songs },
    SaveQueue { text: String },
    /// Join a jam: the code as typed, the server (empty: the local network), why it failed last.
    JamJoin { code: String, server: String, error: Option<String> },
    /// Start a jam: the name (asked only while there is none), the server (empty: the local
    /// network), and whether friends connect directly.
    JamStart { name: String, server: String, direct: bool },
    /// A name to go by in jams, asked before the first one; then what was asked for.
    JamName { name: String, then: jam::JamIntent },
    /// The creator removes someone (asked first).
    JamKick { sender: crate::jam::seal::SenderId, name: String },
}

/// What the update check and installation are doing.
#[derive(Default)]
struct UpdateState {
    /// A newer release, if one was found.
    available: Option<Release>,
    status: UpdateStatus,
    /// Seconds since start of the last check (None = never).
    last_check: Option<Instant>,
    started: Option<Instant>,
}

#[derive(Default, Clone, PartialEq)]
enum UpdateStatus {
    #[default]
    Idle,
    Checking,
    UpToDate,
    Downloading(f32),
    /// Installed; takes effect after a restart.
    Installed,
    Failed(String),
}

struct User {
    name: String,
    country: String,
}

struct DeviceCode {
    user_code: String,
    uri: String,
    uri_complete: Option<String>,
}

#[derive(Clone)]
struct OpenPlaylist {
    uuid: String,
    title: String,
    creator: String,
    creator_id: Option<u64>,
    description: String,
    cover: Option<String>,
    tracks: Arc<Vec<Track>>,
    loading: bool,
}

impl OpenPlaylist {
    fn as_playlist(&self) -> Playlist {
        Playlist {
            uuid: self.uuid.clone(),
            title: self.title.clone(),
            description: (!self.description.is_empty()).then(|| self.description.clone()),
            square_image: self.cover.clone(),
            // (the songs of a mix or an album are not counted anywhere)
            number_of_tracks: (!self.uuid.contains(':') && !self.loading).then(|| u32::try_from(self.tracks.len()).unwrap_or(u32::MAX)),
            creator: Some(crate::model::PlaylistCreator { id: self.creator_id, name: (!self.creator.is_empty()).then(|| self.creator.clone()) }),
            ..Default::default()
        }
    }
}

/// The song that plays as it comes in, and how it goes out to the sound server.
#[derive(Clone, Debug)]
struct Signal {
    song: u64,
    codec: Option<String>,
    rate: u32,
    channels: u16,
    bits: Option<u32>,
    decoded_rate: u32,
    loudness: Option<crate::audio::Loudness>,
    out_rate: u32,
    out_format: String,
}

pub struct App {
    cfg: Settings,
    net: Net,
    audio: Audio,
    /// What `audio` was told last about the way from one song to the next.
    told_transition: Transition,
    discord: Discord,
    /// Release types of albums found out so far (`None`: the lookup failed).
    album_meta: Lru<u64, Option<crate::presence::AlbumMeta>>,
    /// The audio quality of the song, for the status's {quality}.
    discord_quality: String,
    /// Which text field of the Discord settings was used last (a clicked variable goes there).
    discord_focus: usize,
    scrobbler: crate::scrobble::Scrobbler,
    /// The playing stream's sample rate and channels.
    now_format: (u32, u16),
    /// What the current song is and how it goes out (Settings › Playback › Signal path).
    now_signal: Option<Signal>,
    /// The Winamp look, while it is shown.
    winamp: Option<Box<winamp_view::WinampView>>,
    /// A skin file picked in the file dialog.
    winamp_pick: Option<std::sync::mpsc::Receiver<std::path::PathBuf>>,
    /// Leaving the Winamp look: the window size to go back to, while it is asked for.
    winamp_unsize: Option<(egui::Vec2, Option<winamp_view::SizeAsked>)>,
    /// How long the current song has really played (for scrobbling).
    listen: crate::scrobble::Listen,
    /// The song has not been heard yet since it began: its message is still to come.
    is_untold: bool,
    /// Linking Last.fm: the page where the listener allows it, while Oxytide waits.
    lastfm_page: Option<String>,
    /// The `ListenBrainz` token being typed, and whether it is being checked.
    listenbrainz_input: String,
    listenbrainz_checking: bool,
    /// The address of another server for it, as typed.
    listenbrainz_server_input: String,
    /// Why linking a scrobbling service failed last.
    scrobble_note: Option<(crate::scrobble::Service, String)>,
    album_asked: HashSet<u64>,
    /// Pictures of artists whose songs did not bring one along (`None`: asked, nothing there yet).
    artist_pics: Lru<u64, Option<String>>,
    /// A song whose Discord line waits for its album's type: (track id, since when).
    discord_wait: Option<(u64, Instant)>,

    user: Option<User>,
    device_code: Option<DeviceCode>,
    login_busy: bool,

    view: View,
    /// The user's own ones, and nothing else: they can be edited and deleted.
    playlists: Vec<Playlist>,
    playlists_loading: bool,
    /// Playlists of others, mixes and albums in the library, the one added last first.
    saved: Vec<Saved>,
    open_playlist: Option<OpenPlaylist>,
    search_query: String,
    results: Option<SearchResults>,
    search_loading: bool,
    search_pending: Option<Instant>,
    search_tab: SearchTab,
    history: Vec<Loc>,
    forward_history: Vec<Loc>,
    current_artist: Option<u64>,
    artist_pages: Lru<u64, ArtistPage>,
    artist_all_tracks: bool,
    link_rx: std::sync::mpsc::Receiver<String>,
    home: Vec<(String, Vec<Playlist>)>,
    home_load: HomeLoad,
    /// `Done` as soon as they are known, also if a later request fails.
    artists_load: HomeLoad,
    radio_for: Option<u64>,
    /// The open list shows only the songs with these words, in this order.
    list_filter: String,
    list_order: ListOrder,
    shown_rows: ShownRows,
    liked_ids: HashSet<u64>,
    /// The changes of hearts sent to TIDAL: only a failure is answered.
    like_changes: Vec<controls::LikeChange>,
    refresh: refresh::Refresh,
    playing_from: Option<String>,
    /// The lists that `playing_from` is or can be again, with their names.
    noted: Vec<Playlist>,
    sought: Option<playing_list::SoughtSong>,
    /// What to do with playlists as soon as their songs are there, in the order it was chosen.
    pending: Vec<(Playlist, PlAction)>,
    /// Saved songs, for playing without a connection.
    downloads: crate::download::Downloads,
    /// Requests fail for lack of a connection: only saved songs play.
    offline: bool,
    /// When to try the connection again while offline.
    offline_probe: Instant,
    /// Another device of the account plays: TIDAL is asked for nothing ahead until the user plays here.
    is_elsewhere: bool,
    /// When the user last took the right to stream.
    claimed_at: Option<Instant>,
    /// The number of the last request for a song to play, and who wanted it.
    asked: (u64, By),
    /// TIDAL refused a download because of another device: the next one is not tried before this.
    downloads_rest: Option<Instant>,
    /// The songs that the engine last got from disk and not from TIDAL.
    from_disk: HashSet<u64>,
    /// The library shows only what is downloaded.
    library_downloads: bool,
    /// "Delete all downloads" was clicked once: the next click deletes them.
    confirm_clear_downloads: bool,
    /// The listening year on show, whether it is loading, the month picked in it, and since when
    /// it is shown (its parts appear one after the other).
    rewind: Option<crate::model::Rewind>,
    rewind_loading: bool,
    rewind_month: Option<u32>,
    rewind_since: Instant,
    /// The open window's Wayland surface, and a token to bring it to the front with.
    #[cfg(target_os = "linux")]
    surface: Option<crate::activation::Surface>,
    /// Goes before the surface does.
    #[cfg(target_os = "linux")]
    frame_watch: Option<crate::activation::FrameWatch>,
    /// What a compositor would say in a test.
    #[cfg(test)]
    is_covered: Option<bool>,
    /// The surface of the window just closed, until it is off the screen.
    #[cfg(target_os = "linux")]
    closed_surface: Option<crate::activation::Surface>,
    /// When the window was opened (the settings button calls for the Rewind after that).
    window_opened: Instant,
    #[cfg(target_os = "linux")]
    activation_token: Option<String>,
    /// The desktop has no tray for the icon.
    no_tray: bool,
    /// The song row under the pointer, and since when.
    hover: Option<(u64, Instant)>,
    /// Songs made ready to play lately (see `prepare_hovered`).
    prepared: std::collections::VecDeque<(u64, Instant)>,
    /// The folder dialog for downloads, while it is open.
    download_pick: Option<std::sync::mpsc::Receiver<std::path::PathBuf>>,
    dialog: Option<Dialog>,
    /// The open window's context; `None` while there is no window.
    egui_ctx: Option<egui::Context>,
    /// A link that became ready while another window had the focus and could not be copied then.
    late_copy: Option<String>,
    /// Something asked for the window while there was none.
    window_wanted: bool,
    /// The window is closing because it goes to the tray, not because the app quits.
    closing_to_tray: bool,
    /// The GPU side of the window that closed, to give back once it is gone.
    #[cfg(target_os = "linux")]
    pub egl: crate::egl::Closing,
    sync_budget: u32,
    last_query: String,

    queue: Vec<Track>,
    queue_index: usize,
    shuffle_order: Vec<usize>,
    shuffle_pos: usize,
    /// Changed by hand since its songs were started.
    queue_edited: bool,
    queue_steps: queue_edit::Steps,
    keeper: kept_queue::Keeper,
    current: Option<Track>,
    playing: bool,
    finished: bool,
    position: f64,
    heard: heard::Heard,
    duration: f64,
    now_quality: String,
    /// Track whose stream is being resolved and loaded (rapid skips drop older ones).
    loading: Option<u64>,
    /// Tracks in a row that could not be played.
    stream_failures: u32,
    /// Where play goes on with a song: the one of the last session, or one that has stopped since.
    resume: Option<(u64, f64)>,
    /// Seek to this as soon as the song has loaded.
    start_seek: Option<f64>,
    /// The last seek, until the engine has answered it. It answers in a paused song too.
    unanswered_seek: Option<f64>,
    /// The song that is loaded again because its stream broke off, and where it goes on. Until it has come
    /// `FURTHER` than that.
    broken: Option<(u64, f64)>,
    /// The song that stopped in the middle, until it plays again: it is still the same listen, and it is asked for
    /// without a connection too.
    interrupted: Option<u64>,
    silence: silence::Silence,
    /// When the playing position was last written to the settings.
    position_saved: Instant,
    /// What the song cache takes on disk, and when that was measured.
    /// All caches together, for the System page.
    cache_total: Measured,
    /// Start the song that is being loaded as soon as it is ready (a pause meanwhile clears this).
    autoplay: bool,
    scrub: f64,
    scrubbing: bool,
    /// The song that `scrub` is a place in.
    scrub_song: Option<u64>,
    seek_drag: Option<pieces::SeekDrag>,
    /// Where `title`, `artist` and `status` were drawn: in the last frame, and so far in this one.
    song_links: Vec<egui::Rect>,
    song_links_now: Vec<egui::Rect>,
    /// The area of this frame that says `drag = "seek"` itself.
    seek_area: Option<egui::Rect>,
    /// Those of this frame, until everything beside them is drawn.
    seek_lines: Vec<pieces::LateLine>,
    /// What the seek line of this frame shows.
    #[cfg(test)]
    seek_line: Option<pieces::SeekLine>,
    large_text: pieces::LargeText,
    shrink: pieces::Shrink,
    /// How the page shows its songs.
    rows: Rows,
    /// The size of the page's name, if the file has one.
    name_size: Option<f32>,
    /// How far from the left the flood reaches: to the place in the song. `None` in a view without one.
    front: Option<f32>,
    flooded: pieces::Flooded,
    stage: pieces::Stage,

    devices: Vec<OutputDevice>,
    settings_open: bool,
    mix_editor: Option<mix_view::MixEditor>,
    listening: Option<own_mixes::Listening>,
    import: Option<ImportState>,
    import_job: u64,
    queue_open: bool,
    row_drag: Option<pieces::RowDrag>,
    song_drag: Option<playlist_drag::SongDrag>,
    /// Whether the last press was that of a finger.
    is_touched: bool,
    drawer: Option<pieces::Drawer>,
    /// What the drawer shows, also while it slides out.
    drawer_content: Option<pieces::Drawer>,
    /// The queue button that opened the drawer, until the pointer leaves it or the wheel turns.
    drawer_button: Option<egui::Rect>,
    /// The song that the menu of the title was opened for.
    menu_song: Option<Track>,
    queue_menu: Option<pieces::QueueMenu>,
    /// The press closed a menu, so letting go does nothing either.
    is_press_spent: bool,
    wall: pieces::Wall,
    pointed: Option<pieces::Pointed>,
    /// The cursor belongs in the search field as soon as a view is drawn.
    search_wanted: bool,
    /// Sidebar animation: 0 = covers only, 1 = with names.
    sidebar_t: f32,
    /// The search field that has the recent searches open.
    search_popup: Option<egui::Id>,
    search_popup_rect: egui::Rect,
    /// Volume to return to when unmuting.
    unmuted_volume: f32,
    /// The upcoming track handed to the audio engine: (queue index, shuffle position, track id).
    preload: Option<(usize, Option<usize>, u64)>,
    /// A jam being opened or joined (and whether this app opens it), and the jam once it is on.
    jam_pending: Option<jam::Pending>,
    jam: Option<Box<jam::JamState>>,
    /// The jam (code, people) the Discord status was last told of.
    discord_party: Option<(crate::jam::code::Code, usize)>,
    /// The queue panel shows the jam instead of the queue.
    jam_tab: bool,
    /// How long the output takes to play what it is given (ms), as the engine last said.
    out_latency_ms: u32,
    /// Preloading failed: not again before this moment.
    preload_retry: Option<Instant>,
    updater: Updater,
    update: UpdateState,
    overlay: crate::overlay::Overlay,
    overlay_look: overlay_look::State,
    /// The cover of the full-screen player and how long the next flood of it should take.
    cover3d: crate::cover3d::Cover3d,
    /// Animated covers (the looping videos some albums have).
    animated: crate::animcover::Covers,
    cover_flood_secs: f32,
    /// The line shown in the empty search field (index into `SEARCH_HINTS`), chosen once per start.
    search_hint: usize,
    /// When the song last changed (the cover transition runs from then on).
    track_changed: Instant,
    /// Cover image picked in the edit dialog: file dialog result and preview.
    cover_pick: Option<std::sync::mpsc::Receiver<std::path::PathBuf>>,
    cover_preview: Option<TextureHandle>,
    /// Last click on a playlist in the collapsed sidebar.
    lib_click: Option<(String, Instant)>,
    /// Media keys / tray integration.
    system: System,
    /// The window is hidden (in the tray).
    window_hidden: bool,
    has_focus: bool,
    minimized: sight::Minimized,
    sight: Sight,
    /// When the last frame began.
    frame_at: Instant,
    screen_gap: sight::ScreenGap,
    /// When the window was hidden last.
    hidden_at: Instant,
    /// Quit for real, even with "close to tray".
    quitting: bool,
    /// Starts the app again once this one is done.
    successor: Option<Box<dyn FnOnce()>>,
    /// What the desktop's media controls were last told: (track id, playing).
    sys_sent: Option<(Option<u64>, bool)>,
    /// The playback position jumped; tell the desktop again.
    sys_dirty: bool,
    now_open: bool,
    now_tab: NowTab,
    info_for: Option<u64>,
    /// The song whose lyrics were needed since the last tick, and by what.
    lyrics_needed: Option<(u64, pieces::Reader)>,
    /// What TIDAL has answered for `info_for`.
    tidal_lyrics: Option<Lyrics>,
    /// The request failed, and `tidal_lyrics` are empty for that reason.
    has_tidal_failed: bool,
    words: crate::words::Book,
    /// The song that `lyrics` belong to, and whose they are. `None` as long as there are none.
    shown: Option<(u64, crate::words::Shown)>,
    /// What every view shows. Changed by [`App::show_lyrics`].
    lyrics: Option<Lyrics>,
    /// Raised with every change of `lyrics`: a song can get a second answer.
    lyrics_rev: u64,
    credits: Option<Vec<CreditGroup>>,
    lyrics_view: crate::lyrics::View,
    drawer_lyrics: crate::lyrics::View,
    viz: [f32; VIZ_BARS],
    viz_ref: f32,
    /// Bass and bands, by the time since [`crate::audio::epoch`] at which they are heard.
    pulse: Pulse,
    /// How loud the songs are that were played or prepared.
    envelopes: crate::envelope::Store,
    waveforms: crate::envelope::Waveforms,
    mixing: mixing::Mixing,
    /// Playback has enough of its streams for others to load something too, see [`AudioEv::Fed`].
    fed: bool,
    design: Arc<Design>,
    fonts: theme_fonts::ThemeFonts,
    /// Where this frame has drawn what other things keep to.
    rects: pieces::PieceRects,
    /// The last frame had the main view with a cover that shows the 750-pixel picture.
    main_has_large_cover: bool,
    /// What waits until the whole view is drawn, such as clicks on the player. Closing the detail view,
    /// seeking and searching happen at once.
    wants: Vec<pieces::Want>,
    /// The size of large text was worked out for the song at the start of the view, so another one waits too.
    draws_view: bool,
    settings_tab: SettingsTab,
    /// The theme files.
    themes: theme_folder::Themes,
    /// The year and the month.
    today: fn() -> (i32, u32),
    profile_menu_open: bool,
    /// The settings button that was clicked last: the menu opens there.
    profile_menu_button: Option<egui::Id>,
    /// The list of the sleep timer is open beside that menu.
    sleep_list_open: bool,
    sleep: Option<Sleep>,
    /// The music fades out for the timer. A song that would begin by itself now waits for Play instead.
    fades_to_sleep: bool,
    /// The pause that is there or on its way to the engine.
    pause: Option<Pause>,
    liked_count: Option<usize>,

    eq_shared: Arc<EqShared>,
    eq_selected: usize,
    eq_new_name: String,

    textures: Textures,
    requested: HashSet<String>,
    /// Colours sampled from each loaded cover, used for the wallpaper.
    cover_colors: Lru<String, color::CoverColors>,
    /// The cover of a next song that was decoded for its colours last.
    colors_tried: Option<String>,
    /// Tiny blurred copies of covers, stretched behind the UI.
    blur_tex: Lru<String, TextureHandle>,
    /// The wallpaper colours currently shown (eased towards the song's).
    bg_colors: [Color32; 3],
    /// The interface colours currently shown (eased the same way).
    theme_glide: ui::Glide<theme::Song>,
    bg_glide: ui::Glide<[Color32; 3]>,
    /// Only while a theme with three colours is in use.
    duo_glide: Option<ui::Glide<color::Duo>>,
    /// The song of the last frame of this window.
    drawn_song: Option<u64>,
    /// The colours of the first song in this window have not been there yet. They do not glide when they come.
    awaits_colors: bool,
    /// The three colours of the file and the palette of the cover, and what came of them.
    own_duo: Option<(color::Duo, Option<[Color32; 3]>, color::Duo)>,
    /// What the large cover's reflection consists of, eased like the others.
    cover_ends: color::Ends,
    ends_glide: ui::Glide<color::Ends>,
    /// The last song colours found; kept while the next cover is still loading, so the colours
    /// do not flash to the defaults and back at every song change.
    last_cover_colors: Option<color::CoverColors>,
    /// The picture in each cover without effects: stays until the new one is loaded.
    shown_covers: HashMap<egui::Id, String>,
    /// Backdrop currently shown, the one fading out, and the fade progress.
    wall_url: Option<String>,
    wall_prev: Option<String>,
    wall_t: f32,
    wall_tried: HashSet<String>,

    toast: Option<(String, Instant)>,
    /// What the button in the message takes back.
    toast_undoes: Option<Undo>,
    /// What would have gone to the desktop as notifications.
    #[cfg(test)]
    notified: Vec<(&'static str, String, String)>,
    /// The last change of a playlist, until another one is sent.
    playlist_step: Option<PlaylistStep>,
    /// Of the open list.
    selection: Option<selection::Selection>,
    /// Ctrl+A was pressed, and the list knows which songs it shows.
    selects_all: bool,
    /// By how much the open list is about to grow above its rows, which stay where they are.
    page_grows: f32,
    #[cfg(debug_assertions)]
    shot: debug_shot::Shot,
    dirty: bool,
    last_save: Instant,
}

/// What reaches out of the app: to the network, the speakers, other programs and the disk.
struct Parts {
    net: Net,
    audio: Audio,
    eq_shared: Arc<EqShared>,
    discord: Discord,
    scrobbler: crate::scrobble::Scrobbler,
    downloads: crate::download::Downloads,
    link_rx: std::sync::mpsc::Receiver<String>,
    themes: theme_folder::Themes,
    overlay: crate::overlay::Overlay,
}

impl App {
    pub fn new(start_link: Option<String>) -> anyhow::Result<Self> {

        let cfg = Settings::load();
        #[cfg(debug_assertions)]
        let cfg = if crate::demo::enabled() { crate::demo::settings(cfg) } else { cfg };
        let tokens = crate::tidal::Tokens {
            access_token: cfg.access_token.clone(),
            refresh_token: cfg.refresh_token.clone(),
            expires_in: 0,
            token_type: "Bearer".to_string(),
            user_id: cfg.user_id,
        };
        let net = Net::spawn(cfg.country_code.clone(), tokens)?;
        net.send(Cmd::SetQuality(cfg.stream_quality.api().to_string()));
        let eq_shared = EqShared::new(cfg.eq.clone());
        let audio = Audio::spawn(cfg.volume, cfg.output_device.clone(), eq_shared.clone(), cfg.transition(), cfg.normalize());
        let discord = Discord::spawn(cfg.discord);
        discord.send(DiscordCmd::KeepWhenPaused(cfg.discord_when_paused));
        discord.send(DiscordCmd::SetFormat(cfg.discord_format.clone()));
        let scrobbler = crate::scrobble::Scrobbler::spawn(cfg.scrobble_accounts());

        let logged_in = cfg.is_logged_in();
        let mut downloads = crate::download::Downloads::new((!cfg.download_dir.is_empty()).then(|| std::path::PathBuf::from(&cfg.download_dir)));
        downloads.set_limits(cfg.download_limit_gb, cfg.download_min_free_gb);
        downloads.paused = cfg.downloads_paused;
        downloads.quality = cfg.download_quality.api().to_string();
        if let Some(id) = cfg.user_id.filter(|_| logged_in) {
            // saved songs play before (or without) the network answering
            downloads.sign_in(id);
        }
        let user = logged_in.then(|| User {
            name: cfg.user_name.clone(),
            country: cfg.country_code.clone(),
        });
        let link_rx = if cfg!(debug_assertions) && std::env::var_os("OXYTIDE_SHOT").is_some() {
            std::sync::mpsc::channel().1
        } else {
            crate::ipc::listen()
        };
        let themes = theme_folder::Themes::load(&cfg.theme);
        let overlay = crate::overlay::Overlay::new(crate::theme::files::themes_dir().join("overlay"));
        let app = Self::from_parts(cfg, user, Parts { net, audio, eq_shared, discord, scrobbler, downloads, link_rx, themes, overlay });
        Ok(app.begin(start_link))
    }

    fn from_parts(cfg: Settings, user: Option<User>, parts: Parts) -> Self {
        let Parts { net, audio, eq_shared, discord, scrobbler, downloads, link_rx, themes, overlay } = parts;
        Self {
            playlists_loading: user.is_some(),
            listenbrainz_server_input: Some(cfg.listenbrainz_server.clone()).filter(|server| server != crate::scrobble::TIDALWAVE).unwrap_or_default(),
            told_transition: cfg.transition(),
            cfg,
            net,
            audio,
            discord,
            album_meta: Lru::new(METADATA_ENTRIES),
            discord_quality: String::new(),
            discord_focus: 1,
            scrobbler,
            now_format: (0, 2),
            now_signal: None,
            winamp: None,
            winamp_pick: None,
            winamp_unsize: None,
            listen: crate::scrobble::Listen::default(),
            is_untold: false,
            lastfm_page: None,
            listenbrainz_input: String::new(),
            listenbrainz_checking: false,
            scrobble_note: None,
            album_asked: HashSet::new(),
            artist_pics: Lru::new(METADATA_ENTRIES),
            discord_wait: None,
            user,
            device_code: None,
            login_busy: false,
            view: View::Playlists,
            playlists: Vec::new(),
            saved: Vec::new(),
            open_playlist: None,
            search_query: String::new(),
            results: None,
            search_loading: false,
            search_pending: None,
            search_tab: SearchTab::All,
            history: Vec::new(),
            forward_history: Vec::new(),
            current_artist: None,
            artist_pages: Lru::new(ARTIST_PAGES),
            artist_all_tracks: false,
            link_rx,
            home: Vec::new(),
            home_load: HomeLoad::default(),
            artists_load: HomeLoad::default(),
            radio_for: None,
            list_filter: String::new(),
            list_order: ListOrder::default(),
            shown_rows: ShownRows::default(),
            liked_ids: HashSet::new(),
            like_changes: Vec::new(),
            refresh: refresh::Refresh::new(Instant::now()),
            playing_from: None,
            noted: Vec::new(),
            sought: None,
            pending: Vec::new(),
            downloads,
            offline: false,
            offline_probe: Instant::now(),
            is_elsewhere: false,
            claimed_at: None,
            asked: (0, By::Itself),
            downloads_rest: None,
            from_disk: HashSet::new(),
            library_downloads: false,
            confirm_clear_downloads: false,
            download_pick: None,
            no_tray: false,
            hover: None,
            prepared: std::collections::VecDeque::new(),
            #[cfg(target_os = "linux")]
            surface: None,
            #[cfg(target_os = "linux")]
            frame_watch: None,
            #[cfg(test)]
            is_covered: None,
            #[cfg(target_os = "linux")]
            closed_surface: None,
            window_opened: Instant::now(),
            #[cfg(target_os = "linux")]
            activation_token: None,
            rewind: None,
            rewind_loading: false,
            rewind_month: None,
            rewind_since: Instant::now(),
            dialog: None,
            egui_ctx: None,
            late_copy: None,
            window_wanted: true,
            closing_to_tray: false,
            #[cfg(target_os = "linux")]
            egl: crate::egl::Closing::default(),
            sync_budget: 0,
            last_query: String::new(),
            queue: Vec::new(),
            queue_index: 0,
            shuffle_order: Vec::new(),
            shuffle_pos: 0,
            queue_edited: false,
            queue_steps: queue_edit::Steps::default(),
            keeper: kept_queue::Keeper::default(),
            current: None,
            playing: false,
            finished: false,
            position: 0.0,
            heard: heard::Heard::default(),
            duration: 0.0,
            now_quality: String::new(),
            loading: None,
            stream_failures: 0,
            resume: None,
            start_seek: None,
            unanswered_seek: None,
            broken: None,
            interrupted: None,
            silence: silence::Silence::default(),
            position_saved: Instant::now(),
            cache_total: Measured::default(),
            autoplay: true,
            scrub: 0.0,
            scrubbing: false,
            scrub_song: None,
            seek_drag: None,
            song_links: Vec::new(),
            song_links_now: Vec::new(),
            seek_area: None,
            seek_lines: Vec::new(),
            #[cfg(test)]
            seek_line: None,
            large_text: pieces::LargeText::default(),
            shrink: pieces::Shrink::default(),
            rows: Rows::Text,
            name_size: None,
            front: None,
            flooded: pieces::Flooded::default(),
            stage: pieces::Stage::default(),
            devices: Vec::new(),
            settings_open: false,
            mix_editor: None,
            listening: None,
            import: None,
            import_job: 0,
            queue_open: false,
            row_drag: None,
            song_drag: None,
            is_touched: false,
            drawer: None,
            drawer_content: None,
            drawer_button: None,
            menu_song: None,
            queue_menu: None,
            is_press_spent: false,
            wall: pieces::Wall::default(),
            search_wanted: false,
            sidebar_t: 0.0,
            search_popup: None,
            search_popup_rect: egui::Rect::NOTHING,
            unmuted_volume: 0.8,
            preload: None,
            preload_retry: None,
            jam_pending: None,
            discord_party: None,
            jam_tab: false,
            jam: None,
            out_latency_ms: 0,
            now_open: false,
            now_tab: NowTab::Lyrics,
            info_for: None,
            lyrics_needed: None,
            tidal_lyrics: None,
            has_tidal_failed: false,
            words: crate::words::Book::default(),
            shown: None,
            lyrics: None,
            lyrics_rev: 0,
            credits: None,
            lyrics_view: crate::lyrics::View::default(),
            drawer_lyrics: crate::lyrics::View::default(),
            viz: [0.0; VIZ_BARS],
            viz_ref: -40.0,
            pulse: Pulse::default(),
            envelopes: crate::envelope::Store::default(),
            waveforms: crate::envelope::Waveforms::default(),
            mixing: mixing::Mixing::default(),
            fed: true,
            design: glass().clone(),
            fonts: theme_fonts::ThemeFonts::new(),
            rects: pieces::PieceRects::default(),
            main_has_large_cover: false,
            wants: Vec::new(),
            pointed: None,
            draws_view: false,
            settings_tab: SettingsTab::Playback,
            themes,
            lib_click: None,
            overlay,
            overlay_look: overlay_look::State::default(),
            cover3d: crate::cover3d::Cover3d::default(),
            animated: crate::animcover::Covers::default(),
            cover_flood_secs: 1.4,
            search_hint: 0,
            track_changed: Instant::now(),
            updater: Updater::new(),
            update: UpdateState::default(),
            cover_pick: None,
            cover_preview: None,
            system: System::new(),
            window_hidden: false,
            has_focus: false,
            minimized: sight::Minimized::default(),
            sight: Sight::Full,
            frame_at: Instant::now(),
            screen_gap: sight::ScreenGap::default(),
            hidden_at: Instant::now(),
            quitting: false,
            successor: None,
            sys_sent: None,
            sys_dirty: false,
            today,
            profile_menu_open: false,
            profile_menu_button: None,
            sleep_list_open: false,
            sleep: None,
            fades_to_sleep: false,
            pause: None,
            liked_count: None,
            eq_shared,
            eq_selected: 0,
            eq_new_name: String::new(),
            textures: Textures::new(TEXTURE_BYTES),
            requested: HashSet::new(),
            cover_colors: Lru::new(METADATA_ENTRIES),
            colors_tried: None,
            blur_tex: Lru::new(BACKDROPS),
            bg_colors: color::DEFAULT_PALETTE,
            theme_glide: ui::Glide::new(theme::Song::default()),
            bg_glide: ui::Glide::new(color::DEFAULT_PALETTE),
            duo_glide: None,
            drawn_song: None,
            awaits_colors: false,
            own_duo: None,
            cover_ends: color::any_cover(),
            ends_glide: ui::Glide::new(color::any_cover()),
            last_cover_colors: None,
            shown_covers: HashMap::new(),
            wall_url: None,
            wall_prev: None,
            wall_t: 1.0,
            wall_tried: HashSet::new(),
            toast: None,
            toast_undoes: None,
            #[cfg(test)]
            notified: Vec::new(),
            playlist_step: None,
            selection: None,
            selects_all: false,
            page_grows: 0.0,
            #[cfg(debug_assertions)]
            shot: debug_shot::Shot::from_env(),
            dirty: false,
            last_save: Instant::now(),
        }
    }

    /// Pick up where the last session stopped.
    fn begin(self, start_link: Option<String>) -> Self {
        let mut app = self;
        let logged_in = app.user.is_some();
        // a different hint in the search field at every start
        app.search_hint = next_search_hint(app.cfg.last_search_hint);
        app.cfg.last_search_hint = app.search_hint;
        app.dirty = true;
        if app.cfg.volume > 0.0 {
            app.unmuted_volume = app.cfg.volume;
        }
        app.system.set_media(app.cfg.media_keys);
        app.system.set_tray(app.cfg.tray);
        if logged_in {
            // Show the last known account data immediately; fresh data replaces it.
            if let Some(list) = crate::cache::read::<Vec<Playlist>>("playlists") {
                app.playlists = list;
            }
            app.read_saved();
            if let Some(home) = crate::cache::read::<Vec<(String, Vec<Playlist>)>>("home") {
                app.home = home;
            }
            if let Some(liked) = crate::cache::read::<Vec<Track>>("tracks-liked") {
                app.liked_count = Some(liked.len());
                app.liked_ids = liked.iter().map(|t| t.id).collect();
            }
            app.playlists_loading = app.playlists.is_empty();
        }
        if let Some(track) = app.cfg.last_track.clone() {
            // Show the last played track; pressing play continues where the last session stopped.
            app.duration = f64::from(track.duration);
            app.position = resume_position(app.cfg.last_position, track.duration).unwrap_or(0.0);
            app.resume = Some((track.id, app.position));
            app.queue = vec![track.clone()];
            app.queue_index = 0;
            app.noted.extend(app.cfg.last_list.clone());
            if !app.restore_queue(track.id) {
                // Restore the playlist/album the track came from, positioned at that track.
                let restored = app.cfg.last_source.clone().and_then(|src| {
                    let tracks = crate::cache::read::<Vec<Track>>(&format!("tracks-{src}"))?;
                    let index = tracks.iter().position(|t| t.id == track.id)?;
                    Some((src, tracks, index))
                });
                if let Some((src, tracks, index)) = restored {
                    app.queue = tracks;
                    app.queue_index = index;
                    app.playing_from = Some(src);
                    if app.cfg.shuffle {
                        app.rebuild_shuffle(index);
                    }
                }
            }
            if app.queue.len() == 1 && app.playing_from.is_none() {
                app.radio_for = Some(track.id);
                if logged_in {
                    app.net.send(Cmd::Radio { track_id: track.id });
                }
            }
            if logged_in && !app.downloads.is_saved(track.id) {
                // pressing play continues at once
                app.net.send(Cmd::Prepare { track_id: track.id });
            }
            app.current = Some(track);
            app.finished = true;
        }
        if logged_in {
            // (the home page comes with the user)
            app.net.send(Cmd::LoadUser);
            app.request_collection(LIKED_UUID);
        }
        if let Some(text) = start_link {
            app.open_external(&text);
        }
        #[cfg(windows)]
        if let Some(from) = std::env::var_os("OXYTIDE_INSTALLED_FROM") {
            app.toast(format!("Oxytide is installed. You can delete the downloaded file ({}).", std::path::Path::new(&from).display()));
        }
        app
    }

    // ---------------------------------------------------------------- events

    fn handle_net_events(&mut self) {
        while let Some(ev) = self.net.try_recv() {
            // an answer with content: the connection is there
            if matches!(ev, Ev::LoggedIn { .. } | Ev::Playlists(..) | Ev::Saved(..) | Ev::PlaylistTracks { .. } | Ev::LikedUnchanged(_) | Ev::LikedNothingNew { .. } | Ev::NoRight { .. } | Ev::PlaysElsewhere { .. } | Ev::Home(_) | Ev::Search { .. } | Ev::Stream { .. } | Ev::Artist(_)) && self.offline {
                self.offline = false;
                self.net.send(Cmd::Online(true));
                self.refresh.back_online();
                self.toast("Back online".into());
            }
            match ev {
                Ev::Offline => {
                    if !self.offline {
                        self.offline = true;
                        self.offline_probe = Instant::now() + Duration::from_secs(20);
                        self.net.send(Cmd::Online(false));
                    }
                }
                Ev::PlaysElsewhere { device } => self.taken_over(device.as_deref()),
                Ev::NoRight { track_id, purpose } => self.no_right(track_id, purpose),
                Ev::DownloadStream { track_id, info } => self.downloads.resolved(track_id, info),
                Ev::Rewind(_) | Ev::RewindFailed(_) if self.user.is_none() => {}
                Ev::Rewind(rewind) => {
                    if self.rewind.as_ref().is_none_or(|r| r.year != rewind.year) {
                        self.rewind_since = Instant::now();
                        self.rewind_month = None;
                    }
                    self.rewind = Some(*rewind);
                    self.rewind_loading = false;
                }
                Ev::RewindFailed(message) => {
                    self.rewind_loading = false;
                    if self.view == View::Rewind && self.rewind.is_none() {
                        self.toast(format!("Could not load your listening activity: {message}"));
                    }
                }
                Ev::DeviceCode {
                    user_code,
                    uri,
                    uri_complete,
                    ..
                } => {
                    self.device_code = Some(DeviceCode {
                        user_code,
                        uri,
                        uri_complete,
                    });
                }
                // after a sign-out, a request that was still under way must not sign the user in again
                Ev::Tokens(_) if self.user.is_none() => {}
                Ev::LoggedIn { .. } if self.user.is_none() && !self.login_busy && self.device_code.is_none() => {}
                Ev::SignedIn(tokens) | Ev::Tokens(tokens) => self.keep_tokens(tokens),
                Ev::LoggedIn {
                    user_id,
                    user_name,
                    picture,
                    country_code,
                } => {
                    self.cfg.user_picture = picture.clone().unwrap_or_default();
                    self.cfg.user_id = Some(user_id);
                    self.cfg.user_name.clone_from(&user_name);
                    self.cfg.country_code.clone_from(&country_code);
                    self.user = Some(User {
                        name: user_name,
                        country: country_code,
                    });
                    self.device_code = None;
                    self.login_busy = false;
                    self.downloads.sign_in(user_id);
                    self.downloads.verified();
                    self.playlists_loading = true;
                    self.view = View::Playlists;
                    self.dirty = true;
                    self.request_collection(LIKED_UUID);
                }
                // after a sign-out, lists that were still under way belong to nobody
                Ev::Playlists(..) | Ev::Saved(..) | Ev::SavedUnknown | Ev::PlaylistTracks { .. } | Ev::Removed { .. } | Ev::Moved { .. } | Ev::PutBack { .. } | Ev::Settled { .. } | Ev::Deleted { .. } | Ev::PlaylistsChanged | Ev::Home(_) | Ev::HomeFailed | Ev::Artist(_) | Ev::Open(..)
                    if self.user.is_none() => {}
                Ev::Saved(_, asked) if self.is_outdated(refresh::SAVED, asked) => {
                    self.refresh.arrived(refresh::SAVED, asked);
                    // it may have been what a change that failed has read back
                    self.refresh.saved_unknown();
                    self.ask_again_for_saved();
                }
                Ev::Playlists(_, asked) if self.is_outdated(refresh::PLAYLISTS, asked) => {
                    self.refresh.arrived(refresh::PLAYLISTS, asked);
                    self.ask_again_for_playlists();
                }
                Ev::PlaylistTracks { uuid, asked, .. } if self.is_outdated(&uuid, asked) => {
                    self.refresh.arrived(&uuid, asked);
                    self.ask_again_for_songs(&uuid);
                }
                Ev::LikedUnchanged(asked) | Ev::LikedNothingNew { asked, .. } if self.is_outdated(LIKED_UUID, asked) => {
                    self.refresh.arrived(LIKED_UUID, asked);
                    self.ask_again_for_songs(LIKED_UUID);
                }
                Ev::LikedUnchanged(asked) => {
                    if self.refresh.arrived(LIKED_UUID, asked) {
                        self.refresh.liked_unchanged();
                    }
                }
                Ev::LikedNothingNew { stamp, asked } => {
                    if self.refresh.arrived(LIKED_UUID, asked) {
                        self.refresh.liked_nothing_new(stamp);
                    }
                }
                Ev::Saved(kinds, asked) => {
                    if self.refresh.arrived(refresh::SAVED, asked) {
                        self.saved_arrived(kinds);
                    }
                }
                Ev::SavedUnknown => {
                    self.refresh.saved_unknown();
                    self.artists_failed();
                }
                Ev::LikedUnknown => self.refresh.forget_stamp(),
                Ev::LikeFailed { track_id, liked, number } => self.like_failed(track_id, liked, number),
                Ev::Removed { uuid, title, entries, number } => {
                    match entries.len() {
                        _ if uuid == LIKED_UUID => {}
                        1 => self.toast_change(format!("Removed from “{title}”"), number),
                        count => self.toast_change(format!("Removed {count} tracks from “{title}”"), number),
                    }
                    self.removed_here(&uuid, entries);
                }
                Ev::Moved { title, number } => self.toast_change(format!("Moved in “{title}”"), number),
                Ev::PutBack { uuid, ids } => self.ids_changed(&uuid, &ids.into_iter().collect()),
                Ev::Settled { uuid } => self.look_again(&uuid),
                // not `ask_again_for_playlists`: a look under way may be older than the last songs
                Ev::PlaylistsChanged => self.check_playlists(Instant::now()),
                Ev::Deleted { uuid } => self.forget_playlist(&uuid),
                Ev::CheckFailed { what, is_refused } => {
                    if what == refresh::SAVED && self.user.is_some() {
                        self.artists_failed();
                    }
                    if self.refresh.check_failed(&what, is_refused) {
                        if what == refresh::PLAYLISTS {
                            self.ask_again_for_playlists();
                        } else if what == refresh::SAVED {
                            self.ask_again_for_saved();
                        } else {
                            self.ask_again_for_songs(&what);
                        }
                    }
                    if !self.refresh.is_awaited(&what) {
                        self.sought_unchecked(&what);
                    }
                }
                Ev::Playlists(playlists, asked) => {
                    if !self.refresh.arrived(refresh::PLAYLISTS, asked) {
                        continue;
                    }
                    // an edit changes what the open playlist shows
                    if let Some(open) = &mut self.open_playlist {
                        if let Some(pl) = playlists.iter().find(|p| p.uuid == open.uuid) {
                            open.title = pl.title.clone();
                            open.description = pl.description.clone().unwrap_or_default();
                            open.cover = pl.cover_url();
                        }
                    }
                    self.refresh.playlists_loaded(&self.playlists, &playlists);
                    self.playlists = playlists;
                    self.playlists_loading = false;
                    self.settle_saved();
                    self.reload_open_playlist();
                }
                Ev::PlaylistTracks { uuid, tracks, stamp, whole, missing, asked } => {
                    if !self.refresh.arrived(&uuid, asked) {
                        continue;
                    }
                    let kind = collection_kind(&uuid);
                    let shown = self.open_playlist.as_ref().filter(|open| open.uuid == uuid);
                    let known = shown.map(|open| &**open.tracks).filter(|tracks| !tracks.is_empty()).or_else(|| self.downloads.collection(kind, &uuid).map(|kept| &*kept.tracks));
                    let is_whole = missing.is_empty();
                    let may_cache = is_whole || known.is_some();
                    let tracks = keep_shown(tracks, known.unwrap_or_default(), &missing);
                    self.downloads.sync(kind, &uuid, &tracks, whole);
                    // new likes put on top of the known ones come as not whole, although none may be left out
                    self.refresh.came(&uuid, whole || stamp.is_some_and(|stamp| stamp.total == tracks.len() as u64));
                    let is_same = shown.is_some_and(|open| open.tracks.iter().map(|t| t.id).eq(tracks.iter().map(|t| t.id)));
                    let is_short = self.playlists.iter().find(|p| p.uuid == uuid).is_some_and(|p| refresh::length(p) as usize != tracks.len());
                    if is_whole {
                        self.refresh.songs_loaded(&uuid, is_same, is_short);
                    } else {
                        self.refresh.songs_missing(&uuid);
                    }
                    let tracks = Arc::new(tracks);
                    // An empty list while songs are still kept of it is in doubt, and the cache stays. So it does if
                    // it may have what is missing here.
                    if may_cache && (!tracks.is_empty() || self.downloads.collection(kind, &uuid).is_none_or(|c| c.tracks.is_empty())) {
                        self.net.send(Cmd::CacheList { uuid: uuid.clone(), tracks: tracks.clone() });
                    }
                    if uuid == LIKED_UUID {
                        self.liked_count = Some(tracks.len());
                        self.liked_ids = tracks.iter().map(|t| t.id).collect();
                        self.refresh.liked_loaded(tracks.clone(), stamp);
                    }
                    for (pl, action) in self.take_pending(&uuid) {
                        self.use_tracks(&pl, action, tracks.to_vec());
                    }
                    if let Some(open) = &mut self.open_playlist {
                        if open.uuid == uuid {
                            self.refresh.keep_place(&uuid, &open.tracks, &tracks, &self.list_filter, self.list_order);
                            if is_whole {
                                self.refresh.moves_are_known();
                            }
                            open.tracks = tracks;
                            open.loading = false;
                            self.selection_follows();
                        }
                    }
                }
                Ev::TracksFailed { uuid, message } => self.tracks_failed(&uuid, message),
                Ev::AlbumMeta { id, meta } => self.album_meta_known(id, meta),
                Ev::ArtistPicture { id, picture } => self.artist_picture_known(id, picture),
                Ev::PreloadFailed { track_id } => self.preload_failed(track_id),
                Ev::Info(message) => self.toast(message),
                Ev::Home(sections) => {
                    self.home = sections;
                    self.home_load = HomeLoad::Done;
                }
                Ev::HomeFailed => self.home_load = HomeLoad::Failed,
                Ev::Radio { track_id, tracks } if self.in_jam() => {
                    if self.radio_for == Some(track_id) {
                        self.jam_radio(tracks);
                    }
                }
                Ev::Radio { track_id, tracks } => {
                    if self.radio_for == Some(track_id) {
                        let known: HashSet<u64> = self.queue.iter().map(|t| t.id).collect();
                        let from = self.queue.len();
                        let was_shuffled = self.shuffled();
                        self.queue
                            .extend(tracks.into_iter().filter(|t| !known.contains(&t.id)));
                        log::debug!("radio for {track_id}: {} new songs", self.queue.len() - from);
                        if was_shuffled {
                            // the songs already played stay played: the new ones come after the rest
                            self.shuffle_in(from);
                        } else if self.cfg.shuffle {
                            self.rebuild_shuffle(self.queue_index);
                        }
                        // the last song ran out before the answer came: go on with the new ones
                        if self.finished && self.resume.is_none() && self.queue.len() > from && self.current.as_ref().is_some_and(|c| c.id == track_id) && !self.is_song_aside() {
                            self.advance(true);
                        }
                    }
                }
                // an older search that finished late: the newer one counts
                Ev::Search { query, .. } if query != self.last_query => {}
                Ev::Search { results, .. } => {
                    self.search_tab = SearchTab::All;
                    self.results = Some(results);
                    self.search_loading = false;
                }
                Ev::Stream { track_id, info, preload } => self.stream_ready(track_id, info, preload),
                Ev::Image {
                    url,
                    width,
                    height,
                    rgba,
                } => {
                    if url.is_empty() {
                        continue;
                    }
                    // without a window there is nothing to show it in
                    let Some(ctx) = self.egui_ctx.clone() else { continue };
                    self.cover_arrived(&ctx, &url, &rgba, [width, height]);
                }
                Ev::Artist(page) => {
                    let id = page.artist.id;
                    self.artist_known(&page.artist);
                    self.artist_pages.insert(id, *page, 1);
                }
                Ev::ImportStart { job, name, cover, tracks } => {
                    if job == self.import_job {
                        self.import = Some(ImportState {
                            job,
                            title: name,
                            cover,
                            items: tracks
                                .into_iter()
                                .map(|src| ImportItem { src, found: None, sure: false, selected: false, checked: false })
                                .collect(),
                            loaded: true,
                        });
                    }
                }
                Ev::ImportMatch { job, index, track, sure } => {
                    if let Some(state) = self.import.as_mut().filter(|s| s.job == job) {
                        if let Some(item) = state.items.get_mut(index) {
                            item.checked = true;
                            item.sure = sure;
                            item.selected = track.is_some();
                            item.found = track.map(|t| *t);
                        }
                    }
                }
                Ev::Lyrics { track_id, lyrics } => {
                    self.mixing.lyrics_arrived(track_id, lyrics.as_ref());
                    if self.info_for == Some(track_id) && !self.repeats_info_of(track_id) {
                        self.tidal_lyrics_arrived(lyrics);
                    }
                }
                Ev::WordLyrics { track_id, answer } => {
                    if self.cfg.word_lyrics && self.user.is_some() {
                        self.words.answered(track_id, answer);
                    }
                }
                Ev::Credits { track_id, groups } => {
                    self.mixing.credits_arrived(track_id, groups.as_deref());
                    let has_news = groups.is_some() || self.credits.is_none();
                    if self.info_for == Some(track_id) && has_news && !self.repeats_info_of(track_id) {
                        self.credits = Some(groups.unwrap_or_default());
                    }
                }
                Ev::Copy(text) => self.copy_late(text, on_wayland()),
                Ev::Open(opened, true) => {
                    // a link typed into the search: show what it points to
                    let mut results = SearchResults::default();
                    match opened {
                        Opened::Track(track) => results.tracks.push(*track),
                        Opened::Album(album) => results.albums.push(*album),
                        Opened::Artist(artist) => results.artists.push(*artist),
                        Opened::Playlist(pl) => results.playlists.push(*pl),
                    }
                    self.search_tab = SearchTab::All;
                    self.results = Some(results);
                    self.search_loading = false;
                    // perform_search already opened the view; a late reply must not
                    // undo Back/Forward navigation in the meantime.
                }
                Ev::SpotifyPlaylist(id) => self.start_import(id),
                Ev::Open(opened, false) => match opened {
                    Opened::Track(track) => self.play_single(*track),
                    Opened::Album(album) => self.open_playlist_from(&album.as_playlist()),
                    Opened::Artist(artist) => self.open_artist(artist.id, Some(*artist)),
                    Opened::Playlist(pl) => self.open_playlist_from(&pl),
                },
                Ev::StreamFailed { track_id, message, is_lost } => {
                    if self.loading == Some(track_id) {
                        self.playback_failed(&message, is_lost);
                    }
                }
                Ev::AuditionStream { track_id, info } => self.audition_stream(track_id, info),
                Ev::AuditionFailed { track_id, message, is_elsewhere } => self.audition_failed(track_id, &message, is_elsewhere),
                Ev::EnvelopeStream { track_id, info } => self.waveforms.answered(track_id, info),
                Ev::EnvelopeFailed { track_id, is_refused, is_lost } => self.waveforms.not_answered(track_id, is_refused, is_lost || self.offline),
                Ev::SessionExpired => {
                    if self.user.is_some() {
                        self.logout();
                        self.toast("Your TIDAL session has expired. Please sign in again.".into());
                    }
                }
                Ev::Error(message) => self.request_failed(message),
            }
        }
    }

    fn request_failed(&mut self, message: String) {
        // (not `self.loading`: an unrelated failure, say of a search, must not drop the
        // song that is loading right now; a failed stream comes as `StreamFailed`)
        if self.import.as_ref().is_some_and(|s| !s.loaded) {
            // reading the playlist failed: leave the import view
            self.import = None;
            if self.view == View::Import {
                self.go_back();
            }
        }
        self.login_busy = false;
        self.playlists_loading = false;
        self.search_loading = false;
        if let Some(open) = &mut self.open_playlist {
            open.loading = false;
        }
        self.toast(message);
    }

    fn handle_audio_events(&mut self) {
        while let Some(ev) = self.audio.try_recv() {
            match ev {
                // A temporarily missing sink must not stop playback or erase the saved choice.
                AudioEv::Devices(devices) => self.devices = devices,
                // said before the engine lost its song
                AudioEv::Started { auto: true, .. } | AudioEv::Progress { .. } | AudioEv::Paused(_) | AudioEv::Ended | AudioEv::BrokeOff { .. }
                    if self.waits_for_play() => {}
                AudioEv::OutputFailed if self.in_jam() => {
                    self.loading = None;
                    self.preload = None;
                    self.jam_output_failed();
                    self.toast("Audio output stopped. Trying again in a moment.".into());
                }
                AudioEv::OutputFailed => {
                    // A broken output affects the entire queue. Retry this song on Play.
                    self.lose_output();
                    self.toast("Audio output stopped. Check the output device and press Play to retry.".into());
                }
                AudioEv::Started {
                    track,
                    duration,
                    quality,
                    auto,
                    fade,
                    playing: engine_playing,
                    start,
                    codec,
                    rate,
                    channels,
                    bits,
                    decoded_rate,
                    loudness,
                    out_rate,
                    out_format,
                } => {
                    // a start the user has already skipped past is stale
                    if auto && self.loading.is_some() || !auto && self.loading != Some(track.id) {
                        continue;
                    }
                    let track_id = track.id;
                    self.loading = None;
                    self.unanswered_seek = None;
                    let entered = self.mixing.started(track_id).filter(|_| auto);
                    let fade = entered.map_or(fade, |mix| fade * (1.0 - mix.takeover));
                    if auto {
                        // the engine moved on to the preloaded track by itself, at the end of the one before
                        self.stream_failures = 0;
                        self.broken = None;
                        if !self.in_jam() {
                            self.go_on_with(&track);
                        } else if let Some((idx, shuffle_pos, id)) = self.preload.take() {
                            if self.queue.get(idx).map(|t| t.id) == Some(id) {
                                self.queue_index = idx;
                                if let Some(pos) = shuffle_pos {
                                    self.shuffle_pos = pos;
                                }
                            }
                        }
                        // nothing of a jam goes to disk
                        if self.jam.is_none() {
                            self.cfg.last_track = Some((*track).clone());
                            self.keep_source();
                            self.cfg.last_position = 0.0;
                            self.dirty = true;
                        }
                        self.finished = false;
                    }
                    self.discord_track(&track, &quality);
                    // a jam loads its song again after a break, on another output and when it takes over
                    let goes_on = self.interrupted.take().is_some() || self.in_jam() && !auto && self.listen.is_of(track_id);
                    if !goes_on {
                        // the cover of the full-screen player floods over as long as the crossfade
                        self.cover_flood_secs = if auto && fade > 0.2 { fade.clamp(0.5, 20.0) } else { 1.4 };
                        self.track_changed = Instant::now();
                    }
                    self.current = Some(*track);
                    self.duration = duration;
                    self.place_at(0.0);
                    self.forget_seek();
                    self.now_quality = quality;
                    self.now_format = (rate, channels);
                    self.now_signal = Some(Signal { song: track_id, codec, rate, channels, bits, decoded_rate, loudness, out_rate, out_format });
                    // what the engine really does, not what was meant when the load was sent: a
                    // click on play/pause in between must not leave the button the wrong way round
                    self.playing = engine_playing;
                    if !auto && engine_playing != self.autoplay {
                        self.audio.send(AudioCmd::Toggle);
                    }
                    // picking up where the last session stopped: the engine began there already
                    let wanted = self.start_seek.take().filter(|_| !auto && self.jam.is_none());
                    // sought after the engine had been told where to begin: that seek is still on its way to it
                    let sought = wanted.filter(|wanted| (wanted - start).abs() > 1.0);
                    if let Some(sought) = sought {
                        self.note_seek(sought);
                    }
                    let start = sought.unwrap_or(start);
                    if start > 0.0 {
                        self.place_at(start);
                        if self.jam.is_none() {
                            self.cfg.last_position = start;
                        }
                    }
                    self.silence.begins_at(start);
                    self.jam_started(track_id, duration, engine_playing, out_rate);
                    self.discord.send(DiscordCmd::SetPlaying {
                        playing: self.playing,
                        position: self.position,
                    });
                    if !goes_on || self.listen.is_unannounced() {
                        self.listen_begins();
                        self.is_untold |= !goes_on;
                    }
                    // paused while it loaded, the engine may still begin it, and is told to stop
                    if engine_playing && (auto || self.autoplay) {
                        self.song_sounds();
                    }
                }
                AudioEv::Progress { position, duration } => {
                    let is_report = self.unanswered_seek.is_none();
                    self.unanswered_seek.take_if(|to| *to == position);
                    if self.loading.is_none() {
                        self.silence.plays_at(position);
                    }
                    self.broken.take_if(|(_, from)| position >= *from + FURTHER);
                    if self.listen.progress(position, duration) && self.cfg.scrobble_accounts().any() {
                        if let Some(track) = &self.current {
                            let song = crate::scrobble::Song::of(track, duration);
                            self.scrobbler.send(ScrobbleCmd::Scrobble { song, started: self.listen.started() });
                        }
                    }
                    if !self.scrubbing && self.loading.is_none() {
                        self.heard.follow(self.position);
                        self.heard.report(position, Instant::now());
                        self.position = position;
                        // apart from its answer to a seek, the engine only reports while it plays: the
                        // button must say so too (in a jam it shows the room's state)
                        if is_report && !self.playing && !self.finished && self.jam.is_none() && !self.is_song_aside() {
                            self.playing = true;
                        }
                    }
                    if duration > 0.0 {
                        self.duration = duration;
                    }
                }
                AudioEv::Paused(paused) if self.in_jam() => {
                    self.jam_paused(paused);
                    if !paused {
                        self.paused_song_begins();
                    }
                }
                AudioEv::Paused(paused) => {
                    if paused && self.ends_sleep() {
                        self.net.send(Cmd::DropClaim);
                    }
                    self.unanswered_seek.take_if(|_| !paused);
                    self.playing = !paused;
                    if self.loading.is_none() {
                        self.pause = paused.then(|| self.pause.unwrap_or(Pause::Holds));
                    }
                    if !paused {
                        self.paused_song_begins();
                        if self.loading.is_none() {
                            self.song_sounds();
                        }
                    }
                    self.remember_position();
                    self.discord.send(DiscordCmd::SetPlaying {
                        playing: !paused,
                        position: self.position,
                    });
                }
                AudioEv::Envelope { track_id, from, values } => self.envelopes.put(track_id, from, &values),
                AudioEv::Fed { is_fed, ran_short } => self.supply_changed(is_fed, ran_short),
                AudioEv::Entered { track_id } => self.entered(track_id),
                AudioEv::Audition(said) => self.audition_says(said),
                AudioEv::PreloadFailed { track_id } => self.preload_failed(track_id),
                AudioEv::Timing { position, audible_at } => {
                    self.heard.date(position, audible_at);
                    self.jam_timing(position, audible_at);
                }
                AudioEv::Buffered { track_id, secs, complete } => self.jam_buffered(track_id, secs, complete),
                // in a jam the room says when a song is over
                AudioEv::Ended if self.in_jam() => self.jam_ended(false),
                // the last word of a song that was left, as when a jam begins or ends
                AudioEv::BrokeOff { track_id, .. } if self.current.as_ref().is_none_or(|track| track.id != track_id) => {}
                AudioEv::BrokeOff { message, .. } if self.in_jam() => {
                    self.toast(message);
                    self.jam_ended(true);
                }
                AudioEv::Ended => {
                    if self.loading.is_none() {
                        self.stream_failures = 0;
                        self.song_is_over();
                        self.advance(true);
                    }
                }
                AudioEv::BrokeOff { track_id, at, message, is_saved, is_lost } => {
                    if self.loading.is_none() {
                        self.song_broke_off(track_id, at, message, is_saved, is_lost);
                    }
                }
                AudioEv::Error { message, is_lost } => {
                    if self.loading.is_some() {
                        self.playback_failed(&message, is_lost);
                    } else {
                        self.toast(message);
                    }
                }
            }
        }
    }

    // --------------------------------------------------------------- playback

    fn listen_begins(&mut self) {
        let Some(track) = &self.current else { return };
        self.listen.start(track.id, self.position);
        if !self.playing {
            return;
        }
        self.listen.announce();
        if self.cfg.scrobble_accounts().any() {
            self.scrobbler.send(ScrobbleCmd::NowPlaying(crate::scrobble::Song::of(track, self.duration)));
        }
    }

    /// The engine plays. If its song was paused when it began, it sounds only now.
    fn paused_song_begins(&mut self) {
        if self.playing && self.loading.is_none() && self.listen.is_unannounced() {
            self.listen_begins();
        }
    }

    /// The audio of a song is found (on the network or on disk): hand it to the engine.
    fn stream_ready(&mut self, track_id: u64, info: crate::model::StreamInfo, preload: bool) {
        let is_from_disk = matches!(info.source, crate::manifest::Source::Local(_));
        if preload {
            if let Some((_, _, id)) = self.preload {
                if id == track_id {
                    self.note_source(track_id, is_from_disk);
                    // its index can be from before the last change of the queue
                    if let Some(track) = self.queue.iter().find(|song| song.id == id).cloned() {
                        let follow = self.first_follow(track_id);
                        self.audio.send(AudioCmd::Preload {
                            loudness: crate::audio::Loudness::from_stream(&info),
                            source: info.source,
                            codec: info.codec,
                            track: Box::new(track),
                            quality: info.audio_quality.unwrap_or_default(),
                            follow,
                        });
                    }
                }
            }
            return;
        }
        // only the latest request counts: quick skips leave older streams behind
        if self.loading != Some(track_id) {
            return;
        }
        let Some(track) = self.current.clone().filter(|t| t.id == track_id) else { return };
        // without `autoplay`, the right may have gone since the song was asked for
        if self.autoplay || self.in_jam() {
            self.note_source(track_id, is_from_disk);
        }
        self.audio.send(AudioCmd::Load {
            loudness: crate::audio::Loudness::from_stream(&info),
            source: info.source,
            codec: info.codec,
            track: Box::new(track),
            play: self.autoplay,
            quality: info.audio_quality.unwrap_or_default(),
            start_at: self.start_seek.unwrap_or(0.0),
        });
    }

    /// Downloads: take the worker's news, look up the next songs' streams, and, while offline,
    /// try the connection now and then.
    fn handle_downloads(&mut self) {
        self.downloads.poll();
        if self.user.is_none() {
            return;
        }
        if self.offline {
            if Instant::now() >= self.offline_probe {
                self.offline_probe = Instant::now() + Duration::from_secs(30);
                self.net.send(Cmd::LoadHome);
            }
            return;
        }
        if self.downloads_rest.is_some_and(|until| Instant::now() < until) {
            return;
        }
        while let Some(track_id) = self.downloads.next_to_resolve() {
            self.net.send(Cmd::ResolveDownload { track_id, quality: self.downloads.quality.clone() });
        }
    }

    /// The track that was to start could not be played: nothing may keep playing under its
    /// title, and an unavailable track should not stop the music, so go on to the next one
    /// (a few times in a row at most, in case the whole connection is down).
    /// A song that is picked up stays if there is no connection.
    fn playback_failed(&mut self, message: &str, is_lost: bool) {
        if let Some(id) = self.current.as_ref().map(|t| t.id).filter(|id| self.downloads.is_saved(*id)) {
            if message.contains("damaged") {
                self.downloads.damaged(id);
            }
        }
        self.loading = None;
        self.audio.send(AudioCmd::Halt);
        let title = self.current.as_ref().map_or_default(|t| t.title.clone());
        if self.in_jam() {
            // the room goes on without it here, and on to the next song if nobody can play it
            self.jam_failed();
            self.toast(JAM_UNAVAILABLE.into());
            return;
        }
        // the next requests must not get the address that did not work
        if let Some(track) = &self.current {
            self.net.forget_stream(track.id);
        }
        if is_lost && self.is_picked_up() {
            self.wait_for_connection(self.position);
            return;
        }
        if self.interrupted.is_some() {
            self.song_is_over();
        }
        if !self.is_last_failure() && self.cfg.repeat != RepeatMode::One && self.nav().next().is_some() {
            self.toast(format!("Can't play “{title}” ({message}), skipping it"));
            self.advance(true);
        } else {
            // it may be the place that cannot be played
            self.wait_for_play(if is_lost { self.position } else { 0.0 });
            (self.broken, self.interrupted) = (None, None);
            self.toast(format!("Can't play “{title}”: {message}"));
        }
    }

    /// The engine has no song: play loads the current one again, at `at`.
    fn wait_for_play(&mut self, at: f64) {
        self.ends_sleep();
        self.net.send(Cmd::DropClaim);
        self.resume = self.current.as_ref().map(|track| (track.id, at));
        self.place_at(at);
        if self.jam.is_none() {
            self.cfg.last_position = at;
            self.dirty = true;
        }
        self.loading = None;
        self.preload = None;
        self.finished = true;
        self.playing = false;
        self.discord.send(DiscordCmd::SetPlaying { playing: false, position: at });
    }

    fn waits_for_play(&self) -> bool {
        self.finished && self.resume.is_some() && !self.in_jam()
    }

    /// The song that loads has a place to begin at (0 too) or broke off. Without a connection it waits for Play there.
    fn is_picked_up(&self) -> bool {
        self.interrupted.is_some() || self.start_seek.is_some()
    }

    fn wait_for_connection(&mut self, at: f64) {
        self.wait_for_play(at);
        let title = self.current.as_ref().map_or_default(|t| t.title.clone());
        self.toast(format!("Can't go on with “{title}”: the connection is gone. Press Play to try again."));
    }

    /// The engine has dropped the song with its output.
    fn lose_output(&mut self) {
        if self.finished {
            return;
        }
        if self.loading.is_none() {
            self.interrupted = self.current.as_ref().map(|track| track.id);
        }
        self.wait_for_play(self.position);
    }

    /// Goes on with the song from `at` over a new stream. If that has been tried already, the song waits for the
    /// connection, or the next one comes. A saved song has no other stream.
    fn song_broke_off(&mut self, id: u64, at: f64, message: String, is_saved: bool, is_lost: bool) {
        if is_saved {
            self.toast(message);
            self.song_is_over();
            if self.is_last_failure() {
                self.stop_at_end();
            } else {
                self.advance(true);
            }
            return;
        }
        self.net.forget_stream(id);
        self.interrupted = Some(id);
        if self.broken.is_none_or(|(song, _)| song != id) {
            log::info!("{message}: loading {id} again, from {at:.1} s");
            self.broken = Some((id, at));
            self.resume = Some((id, at));
            self.start_current(By::Itself);
        } else if is_lost {
            self.broken = Some((id, at));
            self.wait_for_connection(at);
        } else {
            self.toast(message);
            self.broken = None;
            self.song_is_over();
            if self.is_last_failure() || self.cfg.repeat != RepeatMode::One && self.nav().next().is_none() {
                self.wait_for_play(at);
            } else {
                self.advance(true);
            }
        }
    }

    /// Counts a song that did not load or broke off, and says whether the music is to stop there.
    fn is_last_failure(&mut self) -> bool {
        self.stream_failures += 1;
        self.stream_failures > 3
    }

    fn play_tracks(&mut self, tracks: Vec<Track>, index: usize, source: Option<String>) {
        if !tracks.is_empty() {
            self.forget_pending_music();
            self.start_tracks(tracks, index, source);
        }
    }

    fn start_tracks(&mut self, tracks: Vec<Track>, index: usize, source: Option<String>) {
        if self.in_jam() {
            return self.jam_play(tracks, index);
        }
        self.replace_queue(tracks, index, source, self.cfg.shuffle);
    }

    fn replace_queue(&mut self, tracks: Vec<Track>, index: usize, source: Option<String>, shuffle: bool) {
        self.keep_replaced(&tracks, shuffle);
        self.cfg.shuffle = shuffle;
        self.resume = None;
        self.playing_from = source;
        self.queue_edited = false;
        // only `play_single` has asked for the radio of the new queue
        self.radio_for.take_if(|song| tracks.len() > 1 || tracks.iter().any(|track| track.id != *song));
        self.queue = tracks;
        self.queue_index = index.min(self.queue.len() - 1);
        if self.cfg.shuffle {
            self.rebuild_shuffle(self.queue_index);
        }
        self.start_current(By::Hand);
    }

    /// Start a whole playlist/album from its beginning, or, with shuffle on,
    /// from a random track.
    fn play_collection_tracks(&mut self, tracks: Vec<Track>, source: Option<String>) {
        let start = self.start_among(tracks.len());
        self.play_tracks(tracks, start, source);
    }

    fn start_among(&self, count: usize) -> usize {
        if self.shuffle_on() { random_below(count) } else { 0 }
    }

    fn mark_liked(&mut self, track_id: u64, liked: bool) {
        if liked {
            self.liked_ids.insert(track_id);
        } else {
            self.liked_ids.remove(&track_id);
        }
        self.liked_count = Some(self.liked_ids.len());
    }

    fn set_liked(&mut self, track_id: u64, liked: bool) {
        let before = self.liked_ids.contains(&track_id);
        self.mark_liked(track_id, liked);
        if self.send_change(Cmd::SetLiked { track_id, liked }) {
            let number = self.net.sent();
            self.like_changes.push(controls::LikeChange { track_id, number, before, outside: None });
        }
        if self
            .open_playlist
            .as_ref()
            .is_some_and(|o| o.uuid == LIKED_UUID)
        {
            // refresh the open liked list after the server applied the change
            self.look_at_liked();
        } else if !liked {
            self.refresh.unliked(track_id);
        }
    }

    fn apply_track_action(&mut self, track: Track, action: TrackAction) {
        match action {
            TrackAction::Play => self.play_single(track),
            TrackAction::SetLiked(liked) => self.set_liked(track.id, liked),
            TrackAction::AddToPlaylist { uuid, title } => {
                self.add_songs(vec![Song::from(&track)], playlist_edit::Into::Existing { uuid, title });
            }
            TrackAction::AddToNewPlaylist => self.ask_for_new_playlist(String::new(), Songs::These(vec![Song::from(&track)])),
            TrackAction::Share(target) => {
                self.share_url(format!("https://tidal.com/track/{}", track.id), target);
            }
            TrackAction::OpenArtist(artist) => self.open_artist(artist.id, Some(artist)),
            TrackAction::OpenAlbum(album) => self.open_playlist_from(&album.as_playlist()),
            TrackAction::ShowInList => self.show_in_list(Entry::from(&track)),
            TrackAction::PlayNext => {
                self.queue_insert(track, true);
                self.toast("Playing next".into());
            }
            TrackAction::AddToQueue => {
                self.queue_insert(track, false);
                self.toast("Added to queue".into());
            }
            TrackAction::JumpInQueue(index) | TrackAction::MoveNext(index) | TrackAction::MoveToEnd(index) | TrackAction::RemoveFromQueue(index) if !self.has_song(index, track.id) => {}
            TrackAction::JumpInQueue(index) => self.queue_jump(index),
            TrackAction::MoveNext(index) => self.queue_move(self.place_of(index), self.place() + 1),
            TrackAction::MoveToEnd(index) => self.queue_move(self.place_of(index), self.queue.len() - 1),
            TrackAction::RemoveFromQueue(index) => self.queue_remove(index),
            TrackAction::Download(true) => {
                self.downloads.keep(crate::download::store::Collection {
                    kind: "tracks".into(),
                    id: "tracks".into(),
                    title: "Songs".into(),
                    cover: None,
                    tracks: vec![track],
                });
                self.toast("Downloading".into());
            }
            TrackAction::RemoveFromPlaylist(index) => {
                if self.open_playlist.as_ref().is_some_and(|open| open.tracks.get(index).is_some_and(|song| song.id == track.id)) {
                    self.remove_from_playlist(&[index]);
                }
            }
            TrackAction::MoveInPlaylist { from, to } => {
                if self.open_playlist.as_ref().is_some_and(|open| open.tracks.get(from).is_some_and(|song| song.item_id == track.item_id)) {
                    self.move_in_playlist(from, to);
                }
            }
            TrackAction::WordLyrics { track_id, is_on } => self.set_word_lyrics(track_id, is_on),
            TrackAction::EditTransition { next } => {
                if let Some(uuid) = self.open_playlist.as_ref().map(|open| open.uuid.clone()) {
                    self.open_mix_editor(&uuid, &track, &next);
                }
            }
            TrackAction::Download(false) => {
                if self.downloads.forget_track(track.id) {
                    self.toast("It stays downloaded: a downloaded album or playlist holds it".into());
                } else {
                    self.toast("Download removed".into());
                }
            }
        }
    }

    /// Play one track on its own; TIDAL's radio then keeps the music going.
    fn play_single(&mut self, track: Track) {
        if self.in_jam() {
            return self.play_tracks(vec![track], 0, None);
        }
        self.radio_for = Some(track.id);
        self.net.send(Cmd::Radio { track_id: track.id });
        self.play_tracks(vec![track], 0, None);
    }

    /// True when the play order follows `shuffle_order`.
    fn shuffled(&self) -> bool {
        self.cfg.shuffle && self.shuffle_order.len() == self.queue.len()
    }

    /// Indices into `queue` of the tracks that play after the current one.
    fn upcoming(&self) -> Vec<usize> {
        if self.shuffled() {
            self.shuffle_order.iter().skip(self.shuffle_pos + 1).copied().collect()
        } else {
            (self.queue_index + 1..self.queue.len()).collect()
        }
    }

    /// How many songs play after the current one.
    fn count_upcoming(&self) -> usize {
        self.queue.len().saturating_sub(self.place() + 1)
    }

    /// Where the current song is in the order they play in.
    fn place(&self) -> usize {
        if self.shuffled() { self.shuffle_pos } else { self.queue_index }
    }

    /// The song at that place in the order they play in, and its index in the queue.
    fn song_at(&self, place: usize) -> Option<(usize, &Track)> {
        let index = if self.shuffled() { *self.shuffle_order.get(place)? } else { place };
        Some((index, self.queue.get(index)?))
    }

    /// Where the song with this index is in the order they play in.
    fn place_of(&self, index: usize) -> usize {
        let place = || self.shuffle_order.iter().position(|other| *other == index);
        if self.shuffled() { place().unwrap_or(index) } else { index }
    }

    /// [`Self::place`] of the song that is heard: in a jam the room is at the next one before the engine is.
    fn heard_place(&self) -> Option<usize> {
        let current = self.current.as_ref()?;
        let place = self.place();
        let is_current = |place: &usize| self.song_at(*place).is_some_and(|(_, song)| song.id == current.id);
        let nearest = || (0..self.queue.len()).filter(is_current).min_by_key(|other| other.abs_diff(place));
        Some(place).filter(is_current).or_else(nearest)
    }

    /// The song before the current one, that one and up to [`AXIS_AHEAD`] after it, in the order they play in.
    fn axis(&self) -> Axis {
        let Some(current) = &self.current else { return Axis::default() };
        let Some(place) = self.heard_place() else {
            return Axis::new(&[(self.queue_index, current.id, self.duration)], 0);
        };
        let first = place.saturating_sub(1);
        let songs: Vec<(usize, u64, f64)> = (first..place + 1 + AXIS_AHEAD)
            .map_while(|at| {
                let (index, song) = self.song_at(at)?;
                Some((index, song.id, if at == place { self.duration } else { f64::from(song.duration) }))
            })
            .collect();
        Axis::new(&songs, place - first)
    }

    /// Put a track right after the current one (`next`) or at the end of the queue.
    fn queue_insert(&mut self, track: Track, next: bool) {
        if next {
            return self.queue_next(vec![track]);
        }
        if self.in_jam() {
            return self.jam_insert(vec![track], false);
        }
        if self.queue.is_empty() {
            self.play_single(track);
            return;
        }
        let at = self.queue.len();
        self.insert_at(at, self.shuffle_order.len(), vec![track]);
    }

    /// Puts songs right after the current one, in their order also with shuffle on. Without a queue they play.
    fn queue_next(&mut self, mut tracks: Vec<Track>) {
        if self.in_jam() {
            return self.jam_insert(tracks, true);
        }
        if self.queue.is_empty() {
            match tracks.pop() {
                Some(only) if tracks.is_empty() => self.play_single(only),
                last => {
                    tracks.extend(last);
                    self.play_collection_tracks(tracks, None);
                }
            }
            return;
        }
        self.insert_at((self.queue_index + 1).min(self.queue.len()), self.shuffle_pos + 1, tracks);
    }

    /// `place` is the one in the shuffled order.
    fn insert_at(&mut self, at: usize, place: usize, tracks: Vec<Track>) {
        let (count, is_shuffled) = (tracks.len(), self.shuffled());
        if count == 0 {
            return;
        }
        self.queue.splice(at..at, tracks);
        if is_shuffled {
            self.shuffle_order.iter_mut().filter(|index| **index >= at).for_each(|index| *index += count);
            self.shuffle_order.splice(place..place, at..at + count);
        } else if self.cfg.shuffle {
            self.rebuild_shuffle(self.queue_index);
        }
        self.queue_changed(Step::Added { indices: (at..at + count).collect() });
    }

    /// Puts a whole playlist at the end of the queue, or plays it if there is no queue.
    fn queue_all(&mut self, tracks: Vec<Track>, source: Option<String>) {
        if self.in_jam() {
            return self.jam_insert(tracks, false);
        }
        if self.queue.is_empty() {
            // Not chosen to be heard at once: a list that waits to be played still comes.
            self.stream_failures = 0;
            let start = self.start_among(tracks.len());
            return self.start_tracks(tracks, start, source);
        }
        let from = self.queue.len();
        let was_shuffled = self.shuffled();
        self.queue.extend(tracks);
        if was_shuffled {
            self.shuffle_in(from);
        } else if self.cfg.shuffle {
            self.rebuild_shuffle(self.queue_index);
        }
        self.queue_changed(Step::Added { indices: (from..self.queue.len()).collect() });
    }

    /// Drop an upcoming track (never the current one).
    fn queue_remove(&mut self, idx: usize) {
        if self.queue_remove_many(&[idx]) {
            self.toast_with_undo("Removed from queue");
        }
    }

    /// Skip ahead to a track in the queue.
    fn queue_jump(&mut self, idx: usize) {
        if idx < self.queue.len() {
            self.resume = None;
            self.jump(idx);
        }
    }

    /// Plays the song at `idx` from `at` seconds.
    fn queue_jump_to(&mut self, idx: usize, at: f64) {
        let Some(song) = self.queue.get(idx) else { return };
        self.resume = Some((song.id, at));
        self.jump(idx);
    }

    fn jump(&mut self, idx: usize) {
        self.forget_pending_music();
        if self.in_jam() {
            return self.jam_jump(idx);
        }
        self.go_to(idx);
        self.start_current(By::Hand);
    }

    fn go_to(&mut self, idx: usize) {
        if self.shuffled() {
            if let Some(pos) = self.shuffle_order.iter().position(|&i| i == idx) {
                self.shuffle_pos = pos;
            }
        }
        self.queue_index = idx;
    }

    fn rebuild_shuffle(&mut self, start: usize) {
        let n = self.queue.len();
        let mut order: Vec<usize> = (0..n).collect();
        let seed = clock_seed() ^ (n as u64) << 32;
        shuffle_with(&mut order, seed.wrapping_add(0x9E37_79B9_7F4A_7C15));
        if let Some(p) = order.iter().position(|&x| x == start) {
            order.swap(0, p);
        }
        self.shuffle_order = order;
        self.shuffle_pos = 0;
    }

    /// Songs appended to a shuffled queue (from `from` on) come after the ones still to come, in
    /// an order of their own.
    fn shuffle_in(&mut self, from: usize) {
        let mut fresh: Vec<usize> = (from..self.queue.len()).collect();
        shuffle_with(&mut fresh, clock_seed() ^ (from as u64) << 32);
        self.shuffle_order.extend(fresh);
    }

    /// Autoplay: while the last song of the queue plays, TIDAL's radio of it is fetched, so
    /// similar songs follow without a gap. Once per song, and not while a repeat mode is on.
    fn keep_queue_going(&mut self) {
        if self.in_jam() {
            return self.jam_keep_going();
        }
        if !self.cfg.autoplay_radio || self.offline || self.finished || self.cfg.repeat != RepeatMode::Off {
            return;
        }
        let Some(id) = self.current.as_ref().map(|t| t.id) else { return };
        if self.radio_for == Some(id) || self.nav().next().is_some() {
            return;
        }
        log::debug!("autoplay: the queue ends with {id}, asking for similar songs");
        self.radio_for = Some(id);
        self.net.send(Cmd::Radio { track_id: id });
    }

    fn start_current(&mut self, by: By) {
        self.load_current(true, by);
    }

    /// Loads the current song of the queue; `play`: it starts once ready (else it waits paused).
    fn load_current(&mut self, play: bool, by: By) {
        if self.draws_view {
            return self.wants.push(pieces::Want::Load(play, by));
        }
        if self.queue.is_empty() {
            return;
        }
        if by == By::Hand {
            self.wakes();
            self.end_listening();
        } else if self.holds_next() {
            return self.comes_up_waiting();
        }
        self.pause = None;
        // a song that begins by itself would be cut off by the preview after a moment
        let play = play && !self.is_listening();
        let track = self.queue[self.queue_index].clone();
        // nothing of a jam goes to disk
        if self.jam.is_none() {
            self.cfg.last_track = Some(track.clone());
            self.keep_source();
            self.cfg.last_position = self.resume.filter(|(id, _)| *id == track.id).map_or(0.0, |(_, at)| at);
            self.dirty = true;
        }
        // the song of the last session starts where that session stopped (once)
        self.start_seek = self.resume.take().filter(|(id, _)| *id == track.id).map(|(_, at)| at);
        let picked_up = self.start_seek.filter(|_| !self.in_jam()).map(|_| track.id);
        self.broken.take_if(|(id, _)| Some(*id) != picked_up);
        self.interrupted.take_if(|id| Some(*id) != picked_up);
        if self.interrupted.is_none() {
            self.silence = silence::Silence::default();
        }
        self.current = Some(track.clone());
        // a song that is picked up again shows its old position while it loads, not 0:00
        self.place_at(self.start_seek.unwrap_or(0.0));
        self.forget_seek();
        self.duration = f64::from(track.duration);
        if self.jam.is_none() {
            self.playing = play;
        }
        self.autoplay = play;
        self.finished = false;
        self.preload = None;
        self.mixing.left();
        self.loading = Some(track.id);
        // the old song must not play on while the new one loads
        self.audio.send(AudioCmd::Halt);
        self.tell_transition();
        let by_hand = by == By::Hand;
        if let Some(info) = self.downloads.local(track.id) {
            self.stream_ready(track.id, info, false);
            if by_hand {
                self.claim_if_streamed();
            }
            return;
        }
        if by_hand && self.offline {
            self.offline_probe = Instant::now();
        }
        if self.offline && self.in_jam() {
            // the room goes on without it here
            self.loading = None;
            self.jam_failed();
            self.toast(JAM_UNAVAILABLE.into());
            return;
        }
        if self.offline && !self.is_picked_up() {
            // without a connection only saved songs play: go on to the next one there is
            let n = self.queue.len();
            let from = self.queue_index;
            if let Some(i) = (1..n).map(|k| (from + k) % n).find(|&i| self.downloads.playable(self.queue[i].id)) {
                self.go_to(i);
                self.start_current(by);
            } else {
                self.wait_for_play(self.position);
                self.toast("You're offline, and no song in the queue is downloaded".into());
            }
            return;
        }
        if by_hand {
            self.claim();
        }
        self.from_disk.remove(&track.id);
        if self.offline {
            // an address from before the break would pass for a sign of life
            self.net.forget_stream(track.id);
        }
        self.asked = (self.asked.0 + 1, by);
        self.net.send(Cmd::ResolveTrack {
            track_id: track.id,
            preload: false,
            request: self.asked.0,
            by_hand,
        });
    }

    /// Tell Discord about a track. Its texts can use the kind of release, the year and the track
    /// count, which the track itself does not carry: ask for them first (the status waits a
    /// moment for the answer).
    fn discord_track(&mut self, track: &Track, quality: &str) {
        self.discord_quality = quality.to_string();
        // the artist's picture, if the song did not bring it along
        if let Some(artist) = track.artist_list().into_iter().next() {
            if artist.picture.is_none() && artist.id != 0 && !self.artist_pics.contains_key(&artist.id) {
                self.artist_pics.insert(artist.id, None, 1);
                self.net.send(Cmd::ArtistPicture { id: artist.id });
            }
        }
        let Some(album_id) = track.album.as_ref().map(|a| a.id).filter(|id| *id != 0) else {
            self.send_discord_track(track, None);
            return;
        };
        if let Some(meta) = self.album_meta.get(&album_id).cloned() { self.send_discord_track(track, meta.as_ref()) } else {
            if self.album_asked.len() >= METADATA_ENTRIES {
                self.album_asked.clear();
            }
            if self.album_asked.insert(album_id) {
                self.net.send(Cmd::AlbumInfo { id: album_id });
            }
            self.discord_wait = Some((track.id, Instant::now()));
            self.discord.send(DiscordCmd::Hold(true));
        }
    }

    /// What the status's `{variables}` can say about a track.
    fn presence_info(&self, track: &Track, meta: Option<&crate::presence::AlbumMeta>) -> crate::presence::Info {
        let artists = track.artist_list();
        crate::presence::Info {
            title: track.title.clone(),
            artist: track.artist_name(),
            main_artist: artists.first().map_or_default(|a| a.name.clone()),
            album: track.album_title(),
            duration: i64::from(track.duration),
            track_no: track.track_number.unwrap_or(0),
            quality: self.discord_quality.clone(),
            explicit: track.explicit.unwrap_or(false),
            meta: meta.cloned().unwrap_or_default(),
        }
    }

    fn send_discord_track(&self, track: &Track, meta: Option<&crate::presence::AlbumMeta>) {
        self.discord.send(DiscordCmd::Hold(false));
        self.discord.send(DiscordCmd::SetTrack {
            info: self.presence_info(track, meta),
            art_url: track.cover_url(COVER_NOW).unwrap_or_default(),
            artist_url: self.artist_picture(track).unwrap_or_default(),
            url: song_page(track),
        });
    }

    /// The picture of a song's main artist, as far as it is known.
    fn artist_picture(&self, track: &Track) -> Option<String> {
        let mut artist = track.artist_list().into_iter().next()?;
        if artist.picture.is_none() {
            artist.picture = self.artist_pics.get(&artist.id).cloned().flatten();
        }
        artist.picture_url(320)
    }

    /// An artist's picture arrived: add it to the status if that artist is playing.
    fn artist_picture_known(&mut self, id: u64, picture: Option<String>) {
        let Some(picture) = picture.filter(|p| !p.is_empty()) else {
            // nothing: ask again with the artist's next song
            self.artist_pics.remove(&id);
            return;
        };
        self.artist_pics.insert(id, Some(picture), 1);
        // (a song that still waits for its album's details is sent with the picture anyway)
        if self.discord_wait.is_some() || self.loading.is_some() {
            return;
        }
        if let Some(track) = self.current.clone().filter(|t| t.artist_list().first().map(|a| a.id) == Some(id)) {
            let meta = track.album.as_ref().and_then(|a| self.album_meta.get(&a.id)).cloned().flatten();
            self.send_discord_track(&track, meta.as_ref());
        }
    }

    /// The album's details arrived (or did not): send the waiting song now.
    fn album_meta_known(&mut self, id: u64, meta: Option<crate::presence::AlbumMeta>) {
        let waiting = self.discord_wait.map(|(t, _)| t);
        if let Some(track) = self.current.clone().filter(|t| Some(t.id) == waiting && t.album.as_ref().map(|a| a.id) == Some(id)) {
            self.discord_wait = None;
            self.send_discord_track(&track, meta.as_ref());
        }
        self.album_meta.insert(id, meta, 1);
    }

    /// The track `advance` would pick next, without moving there:
    /// (queue index, shuffle position).
    fn peek_next(&self) -> Option<(usize, Option<usize>)> {
        if self.cfg.repeat == RepeatMode::One {
            return None;
        }
        self.nav().next()
    }

    /// The queue position, for the rules in `nav`.
    fn nav(&self) -> crate::nav::Nav<'_> {
        crate::nav::Nav {
            len: self.queue.len(),
            index: self.queue_index,
            shuffle: self.shuffled().then_some((self.shuffle_order.as_slice(), self.shuffle_pos)),
            repeat: self.cfg.repeat,
        }
    }

    /// The next song could not be fetched ahead of time: try again in a moment, so there is no
    /// gap at the end of this one.
    fn preload_failed(&mut self, track_id: u64) {
        self.mixing.failed(track_id);
        if self.preload.is_some_and(|(_, _, id)| id == track_id) {
            self.preload = None;
            self.preload_retry = Some(Instant::now() + Duration::from_secs(5));
        }
    }

    /// Keep the audio engine's next track in line with the queue, so it can
    /// crossfade or play gaplessly into it.
    fn refresh_preload(&mut self) {
        if self.preload_retry.is_some_and(|at| Instant::now() < at) {
            return;
        }
        // the engine throws away what waits when it loads a song
        let is_loading = self.loading.is_some() && !self.in_jam();
        if self.current.is_none() || self.finished || is_loading || self.is_entering() {
            return;
        }
        let want = if self.in_jam() {
            self.jam_preload_want()
        } else if self.sleep == Some(Sleep::AfterSong) {
            None
        } else {
            self.peek_next().and_then(|(idx, pos)| self.queue.get(idx).map(|t| (idx, pos, t.id)))
        };
        if want == self.preload {
            return;
        }
        // the same song moved in the queue: it stays preloaded
        if want.is_some_and(|w| self.preload.is_some_and(|p| p.2 == w.2)) {
            self.preload = want;
            return;
        }
        if self.preload.take().is_some() {
            self.audio.send(AudioCmd::ClearPreload);
            self.mixing.unqueued();
        }
        // don't fetch while the user is still skipping through tracks
        let remaining = self.duration - self.position;
        let Some((_, _, id)) = want else { return };
        if self.position < 5.0 && remaining > 45.0 {
            return;
        }
        if let Some(info) = self.downloads.local(id) {
            self.preload = want;
            self.stream_ready(id, info, true);
            return;
        }
        if self.offline || self.is_elsewhere {
            return;
        }
        self.preload = want;
        self.net.send(Cmd::ResolveTrack {
            track_id: id,
            preload: true,
            request: 0,
            by_hand: false,
        });
    }

    fn advance(&mut self, auto: bool) {
        if self.in_jam() {
            // the end of a song comes from the room
            if !auto {
                self.jam_next();
            }
            return;
        }
        if !auto {
            self.wakes();
            self.end_listening();
        }
        if self.queue.is_empty() {
            return;
        }
        if auto && self.cfg.repeat == RepeatMode::One {
            self.start_current(By::Itself);
            return;
        }
        match self.nav().next() {
            Some((i, pos)) => {
                if !auto {
                    self.forget_pending_music();
                }
                if let Some(pos) = pos {
                    self.shuffle_pos = pos;
                }
                self.queue_index = i;
                self.start_current(if auto { By::Itself } else { By::Hand });
            }
            // the user pressing "next" on the last track: keep playing it
            None if !auto && !self.finished => self.toast("That was the last track in the queue".into()),
            None if self.waits_for_play() => {}
            None if self.holds_next() => self.comes_up_waiting(),
            None => self.stop_at_end(),
        }
    }

    /// The song is over and nothing follows: stop (pressing play starts it again).
    fn stop_at_end(&mut self) {
        self.ends_sleep();
        self.net.send(Cmd::DropClaim);
        self.playing = false;
        self.finished = true;
        self.cfg.last_position = 0.0;
        self.dirty = true;
        self.audio.send(AudioCmd::Pause);
        self.discord.send(DiscordCmd::SetPlaying {
            playing: false,
            position: self.position,
        });
    }

    fn previous(&mut self) {
        if self.in_jam() {
            return self.jam_previous();
        }
        self.end_listening();
        if self.queue.is_empty() {
            return;
        }
        // a few seconds in: back to the start of this track first
        if self.position > 3.0 && !self.finished && self.loading.is_none() {
            self.seek(0.0);
            return;
        }
        match self.nav().previous() {
            Some((i, pos)) => {
                self.forget_pending_music();
                if let Some(pos) = pos {
                    self.shuffle_pos = pos;
                }
                self.queue_index = i;
                self.start_current(By::Hand);
            }
            // already at the beginning of the queue: play this track again from its start
            None if self.finished || self.loading.is_some() => {
                self.forget_pending_music();
                let stays = self.waits_for_play() || self.loading.is_some() && self.is_picked_up();
                self.resume = self.current.as_ref().filter(|_| stays).map(|track| (track.id, 0.0));
                (self.broken, self.interrupted) = (None, None);
                self.start_current(By::Hand);
            }
            None => self.seek(0.0),
        }
    }

    /// The engine may not have answered the last press yet.
    fn is_to_play(&self) -> bool {
        self.playing && self.pause.is_none()
    }

    fn toggle_play(&mut self) {
        if self.in_jam() {
            return self.jam_toggle();
        }
        self.end_listening();
        if self.current.is_none() {
            return;
        }
        let is_to_play = self.is_to_play();
        if !is_to_play {
            self.forget_pending_music();
        }
        if self.finished {
            return self.start_current(By::Hand);
        }
        if is_to_play {
            self.net.send(Cmd::DropClaim);
        } else {
            self.claim_if_streamed();
        }
        let is_loading = self.loading.is_some();
        let pauses = if is_loading { self.autoplay } else { is_to_play };
        self.pause = pauses.then_some(Pause::Holds);
        if is_loading {
            // nothing plays yet: only decide whether the song starts once it has loaded
            self.autoplay = !self.autoplay;
            self.playing = self.autoplay;
        } else if self.fades_to_sleep {
            // the engine may have paused by now
            self.audio.send(AudioCmd::Pause);
            self.wakes();
        } else {
            self.audio.send(AudioCmd::Toggle);
        }
    }

    fn place_at(&mut self, position: f64) {
        self.position = position;
        self.heard.put(position);
    }

    fn seek(&mut self, pos: f64) {
        self.note_seek(pos);
        if self.in_jam() {
            return self.jam_seek(pos);
        }
        self.wakes();
        self.end_listening();
        if self.loading.is_some() {
            self.start_seek = Some(pos);
        }
        for (_, at) in self.resume.iter_mut().chain(&mut self.broken) {
            *at = pos;
        }
        self.place_at(pos);
        self.mixing.seeks(pos);
        self.cfg.last_position = pos;
        self.dirty = true;
        self.sys_dirty = true;
        self.audio.send(AudioCmd::Seek(pos));
        self.unanswered_seek = Some(pos);
        self.discord.send(DiscordCmd::Seek { position: pos });
    }

    fn set_volume(&mut self, vol: f32) {
        self.wakes();
        let vol = vol.clamp(0.0, 1.0);
        if vol > 0.0 {
            self.unmuted_volume = vol;
        }
        self.cfg.volume = vol;
        self.audio.send(AudioCmd::SetVolume(vol));
        self.touch();
    }

    fn toggle_mute(&mut self) {
        let vol = if self.cfg.volume > 0.0 { 0.0 } else { self.unmuted_volume.max(0.05) };
        self.set_volume(vol);
    }

    /// Jump forwards/backwards in the current track.
    fn seek_by(&mut self, secs: f64) {
        if self.current.is_none() || self.finished || self.duration <= 0.0 {
            return;
        }
        self.seek((self.position + secs).clamp(0.0, (self.duration - 0.5).max(0.0)));
    }

    fn shortcuts(&mut self, ctx: &egui::Context) {
        use egui::{Key, Modifiers};
        if self.mix_editor.is_some() && self.winamp.is_none() {
            if self.dialog.is_none() {
                self.mix_editor_keys(ctx);
            }
            return;
        }
        let shows_view = self.user.is_some() && self.winamp.is_none() && self.dialog.is_none() && !self.settings_open;
        // A search that was asked for gets its field within a few frames, and all keys are for it.
        if shows_view && self.search_wanted {
            return;
        }
        let has_text_field = ctx.memory(|memory| memory.focused()).is_some_and(|id| egui::TextEdit::load_state(ctx, id).is_some());
        if shows_view && !has_text_field && takes_undo(ctx) {
            self.undo();
        }
        if ctx.wants_keyboard_input() {
            return;
        }
        let pressed = |m: Modifiers, k: Key| ctx.input_mut(|i| i.consume_key(m, k));
        let slash = pressed(Modifiers::NONE, Key::Slash);
        if (pressed(Modifiers::COMMAND, Key::F) || slash) && shows_view {
            if slash {
                ctx.input_mut(|i| i.events.retain(|event| !matches!(event, egui::Event::Text(text) if text == "/")));
            }
            return self.focus_search(ctx);
        }
        if shows_view && self.has_list_in_view() && pressed(Modifiers::COMMAND, Key::A) {
            self.selects_all = true;
        }
        if pressed(Modifiers::NONE, Key::Space) {
            self.toggle_play();
        }
        // before all other arrows, which would take these too
        if takes_key(ctx, Key::ArrowLeft, Modifiers::ALT) && shows_view {
            self.go_back();
        }
        if takes_key(ctx, Key::ArrowRight, Modifiers::ALT) && shows_view {
            self.go_forward();
        }
        // `consume_key` overlooks an extra Alt: with it, the arrows do nothing else.
        ctx.input_mut(|i| {
            i.events.retain(|event| !matches!(event, egui::Event::Key { key: Key::ArrowLeft | Key::ArrowRight | Key::ArrowUp | Key::ArrowDown, modifiers, .. } if modifiers.alt));
        });
        // with Ctrl first, so the plain arrows below don't fire as well
        if pressed(Modifiers::COMMAND, Key::ArrowRight) {
            self.advance(false);
        }
        if pressed(Modifiers::COMMAND, Key::ArrowLeft) {
            self.previous();
        }
        if pressed(Modifiers::NONE, Key::ArrowRight) {
            self.seek_by(10.0);
        }
        if pressed(Modifiers::NONE, Key::ArrowLeft) {
            self.seek_by(-10.0);
        }
        if pressed(Modifiers::NONE, Key::ArrowUp) {
            self.step_volume(5);
        }
        if pressed(Modifiers::NONE, Key::ArrowDown) {
            self.step_volume(-5);
        }
        if pressed(Modifiers::NONE, Key::M) {
            self.toggle_mute();
        }
        if pressed(Modifiers::NONE, Key::W) {
            self.toggle_word_lyrics();
        }
        if !shows_view {
            return;
        }
        if takes_key(ctx, Key::J, Modifiers::NONE) {
            self.go_to_playing();
        }
        for (key, control) in [(Key::L, Control::Like), (Key::S, Control::Shuffle), (Key::R, Control::Repeat), (Key::Q, Control::Queue)] {
            // Without a song L says nothing: "Nothing is playing" is for those who cannot see the window.
            if takes_key(ctx, key, Modifiers::NONE) && (key != Key::L || self.current.is_some()) {
                if let Some(message) = self.control(control) {
                    self.toast(message);
                }
            }
        }
        if pressed(Modifiers::COMMAND, Key::Comma) {
            self.open_settings();
        }
        // Not `takes_key`: with Shift let go first the key comes up as "/", and egui calls the next press a repeat.
        if pressed(Modifiers::NONE, Key::Questionmark) {
            self.settings_tab = SettingsTab::Shortcuts;
            self.open_settings();
        }
        if pressed(Modifiers::NONE, Key::F) && self.current.is_some() {
            let opens = !self.now_open;
            self.show_view();
            self.now_open = opens;
        }
    }

    /// Shuffle on or off (in a jam: for the room).
    fn toggle_shuffle(&mut self) {
        if self.in_jam() {
            return self.jam_shuffle();
        }
        self.queue_steps.clear();
        self.cfg.shuffle = !self.cfg.shuffle;
        self.shuffle_changed();
    }

    fn shuffle_changed(&mut self) {
        if self.cfg.shuffle {
            self.rebuild_shuffle(self.queue_index);
        } else {
            self.shuffle_order.clear();
            self.shuffle_pos = 0;
        }
        self.dirty = true;
    }

    fn cycle_repeat(&mut self) {
        self.set_repeat(self.next_repeat_mode());
    }

    fn next_repeat_mode(&self) -> RepeatMode {
        match self.repeat_mode() {
            RepeatMode::Off => RepeatMode::All,
            RepeatMode::All => RepeatMode::One,
            RepeatMode::One => RepeatMode::Off,
        }
    }

    /// The repeat mode (in a jam: the room's).
    fn set_repeat(&mut self, mode: RepeatMode) {
        if self.in_jam() {
            return self.jam_repeat(mode);
        }
        self.cfg.repeat = mode;
        self.dirty = true;
    }

    // ------------------------------------------------------------ navigation

    fn current_loc(&self) -> Loc {
        match self.view {
            View::Search => Loc::Search,
            View::Artist => self.current_artist.map_or(Loc::Home, Loc::Artist),
            View::Import => Loc::Import(self.import_job),
            View::Rewind => Loc::Rewind,
            View::Playlists => self
                .open_playlist
                .clone()
                .map_or(Loc::Home, Loc::Playlist),
        }
    }

    /// Takes away what lies over the page.
    fn show_page(&mut self) {
        self.close_wall();
        self.show_view();
    }

    /// Takes away what lies over the main view.
    fn show_view(&mut self) {
        self.now_open = false;
        self.drawer = None;
        self.profile_menu_open = false;
        self.search_popup = None;
        if let Some(ctx) = &self.egui_ctx {
            // On a page of the same kind, both would stay open.
            ctx.memory_mut(|memory| memory.close_popup());
            Self::close_context_menu(ctx);
        }
    }

    fn push_history(&mut self) {
        self.show_page();
        self.forward_history.clear();
        let here = self.current_loc();
        self.history.push(here);
        if self.history.len() > 40 {
            self.history.remove(0);
        }
    }

    fn go_back(&mut self) {
        if let Some(loc) = self.history.pop() {
            self.forward_history.push(self.current_loc());
            self.restore_loc(loc);
        } else if !self.shows_detail() {
            self.close_wall();
        }
    }

    fn go_forward(&mut self) {
        if let Some(loc) = self.forward_history.pop() {
            self.history.push(self.current_loc());
            self.restore_loc(loc);
        }
    }

    fn restore_loc(&mut self, loc: Loc) {
        self.show_page();
        self.search_pending = None;
        match loc {
            Loc::Search => {
                self.view = View::Search;
                self.open_playlist = None;
            }
            Loc::Artist(id) => {
                self.view = View::Artist;
                self.current_artist = Some(id);
                self.open_playlist = None;
            }
            Loc::Playlist(open) => {
                let uuid = open.uuid.clone();
                if !self.shown_rows.are_of(&uuid) {
                    self.list_filter.clear();
                }
                self.list_order = self.order_of_list(&uuid);
                self.open_playlist = Some(open);
                self.view = View::Playlists;
                self.request_collection(&uuid);
            }
            Loc::Import(job) if self.import.as_ref().is_some_and(|state| state.job == job) => {
                self.view = View::Import;
                self.open_playlist = None;
            }
            Loc::Rewind => {
                self.view = View::Rewind;
                self.open_playlist = None;
            }
            Loc::Home | Loc::Import(_) => {
                self.view = View::Playlists;
                self.open_playlist = None;
            }
        }
    }

    fn go_home(&mut self) {
        if self.view != View::Playlists || self.open_playlist.is_some() {
            self.push_history();
        }
        self.restore_loc(Loc::Home);
    }

    fn go_search(&mut self) {
        if self.view != View::Search {
            self.push_history();
        }
        // Not `show_page`: a search starts a moment after the last letter and closes no menu opened since.
        (self.now_open, self.drawer) = (false, None);
        self.close_wall();
        self.view = View::Search;
        self.open_playlist = None;
    }

    fn open_artist(&mut self, id: u64, hint: Option<Artist>) {
        self.show_page();
        if self.view == View::Artist && self.current_artist == Some(id) {
            return;
        }
        self.push_history();
        self.open_playlist = None;
        self.view = View::Artist;
        self.current_artist = Some(id);
        self.artist_all_tracks = false;
        if !self.artist_pages.contains_key(&id) {
            // the page as it was last time, at once; the fresh one replaces it when it arrives
            let page = crate::cache::read::<ArtistPage>(&format!("artist-{id}"))
                .unwrap_or_else(|| ArtistPage { artist: hint.unwrap_or(Artist { id, ..Default::default() }), ..Default::default() });
            self.artist_pages.insert(id, page, 1);
        }
        self.net.send(Cmd::LoadArtist { id });
    }

    /// A message from a second instance: a command, an activation token, or a link.
    fn ipc_message(&mut self, text: &str) {
        match text {
            "focus" | "show" => self.show_window(),
            "play-pause" => self.toggle_play(),
            "next" => self.advance(false),
            "previous" => self.previous(),
            "quit" => self.quit(),
            "like" => self.control_from_outside(controls::Control::Like),
            "shuffle" => self.control_from_outside(controls::Control::Shuffle),
            "repeat" => self.control_from_outside(controls::Control::Repeat),
            "mute" => self.toggle_mute(),
            _ => {
                if let Some(value) = text.strip_prefix("volume ") {
                    return self.volume_command(value);
                }
                if let Some(token) = text.strip_prefix("activate ") {
                    #[cfg(target_os = "linux")]
                    if crate::activation::valid_token(token) {
                        self.activation_token = Some(token.to_string());
                    }
                    let _ = token;
                    return;
                }
                self.open_external(text);
            }
        }
    }

    /// End the app (after saving where the song was).
    fn quit(&mut self) {
        self.quitting = true;
        if let Some(ctx) = &self.egui_ctx {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }

    /// Bring the open window to the front with a token from the compositor (Wayland).
    #[cfg_attr(not(target_os = "linux"), allow(clippy::unused_self, reason = "only Wayland needs a token"))]
    fn activate_window(&mut self) {
        #[cfg(target_os = "linux")]
        if let (Some(surface), Some(token)) = (self.surface, self.activation_token.take()) {
            // SAFETY: `surface` is set while the window is open and cleared before it closes
            if let Err(e) = unsafe { crate::activation::activate(surface, &token) } {
                log::debug!("could not activate the window: {e}");
            }
        }
    }

    /// Open a Spotify or TIDAL link (pasted, passed on the command line or
    /// handed over by a second instance).
    fn open_external(&mut self, text: &str) {
        self.show_window();
        let Some(link) = link::parse(text) else { return };
        if link.service == link::Service::Spotify && link.kind == link::Kind::Playlist {
            self.start_import(link.id);
            return;
        }
        if self.user.is_none() {
            self.toast("Please sign in to TIDAL first".into());
            return;
        }
        self.toast("Opening link…".into());
        self.net.send(Cmd::OpenLink { link, show: false });
    }

    /// Copy a link for `tidal_url` on the chosen service (via linkhop for non-TIDAL).
    /// Read a public Spotify playlist and show the import preview.
    fn start_import(&mut self, id: String) {
        if self.user.is_none() {
            self.toast("Please sign in to TIDAL first".into());
            return;
        }
        self.push_history();
        self.import_job += 1;
        self.import = Some(ImportState {
            job: self.import_job,
            cover: None,
            items: Vec::new(),
            loaded: false,
            title: String::new(),
        });
        self.view = View::Import;
        self.search_loading = false;
        self.net.send(Cmd::ImportSpotify { id, job: self.import_job });
    }

    /// Copies a link that took a while: Wayland takes text only from the window with the focus, and the listener may
    /// be in another one by now.
    fn copy_late(&mut self, text: String, needs_focus: bool) {
        self.late_copy = None;
        let Some(ctx) = self.egui_ctx.as_ref().filter(|_| !needs_focus || self.has_focus) else {
            match offer_without_focus(&text) {
                Ok(()) => self.toast("Link copied".into()),
                Err(e) => {
                    log::info!("the link is copied when the window has the focus again: {e}");
                    self.late_copy = Some(text);
                }
            }
            return;
        };
        ctx.copy_text(text);
        self.toast("Link copied".into());
    }

    fn share_url(&mut self, tidal_url: String, target: ShareTarget) {
        let target = match target {
            ShareTarget::Tidal => {
                if let Some(ctx) = &self.egui_ctx {
                    ctx.copy_text(tidal_url);
                }
                self.toast("TIDAL link copied".into());
                return;
            }
            ShareTarget::Spotify => "spotify",
            ShareTarget::Youtube => "youtube_music",
            ShareTarget::All => "",
        };
        self.toast("Creating link…".into());
        self.net.send(Cmd::Share { url: tidal_url, target: target.to_string() });
    }

    // ----------------------------------------------------------- misc helpers

    /// Load covers that every view is about to need, before anything is drawn.
    /// A song the pointer has rested on for a moment is made ready to play: its stream address
    /// is fetched and the connection to its CDN opened, which saves about half a second when it
    /// is clicked. Each song at most once a minute; nothing while offline or for saved songs.
    fn prepare_hovered(&mut self, ctx: &egui::Context) {
        let hovered = ctx.data_mut(|d| d.remove_temp::<u64>(egui::Id::new(HOVERED_TRACK)));
        let Some(id) = hovered else {
            self.hover = None;
            return;
        };
        let since = match self.hover {
            Some((h, at)) if h == id => at,
            _ => {
                self.hover = Some((id, Instant::now()));
                ui::repaint_in(ctx, HOVER_PREPARE);
                return;
            }
        };
        if since.elapsed() < HOVER_PREPARE {
            ui::repaint_in(ctx, HOVER_PREPARE.saturating_sub(since.elapsed()));
            return;
        }
        self.prepared.retain(|(_, at)| at.elapsed() < PREPARED_AGAIN);
        let playing_it = self.current.as_ref().is_some_and(|t| t.id == id) && self.loading.is_none() && !self.finished;
        if self.offline || self.is_elsewhere || playing_it || self.downloads.is_saved(id) || self.prepared.iter().any(|(p, _)| *p == id) {
            return;
        }
        if self.prepared.len() >= 16 {
            self.prepared.pop_front();
        }
        self.prepared.push_back((id, Instant::now()));
        self.net.send(Cmd::Prepare { track_id: id });
    }

    fn prefetch_covers(&mut self) {
        let mut urls: Vec<String> = Vec::new();
        urls.extend(self.current.as_ref().and_then(|t| t.cover_url(COVER_NOW)));
        // the next song's covers too: its transition starts the moment it does
        if let Some(next) = self.peek_next().and_then(|(i, _)| self.queue.get(i)) {
            urls.extend(next.cover_url(COVER_NOW));
            if self.now_open || self.main_has_large_cover && self.winamp.is_none() {
                urls.extend(next.cover_url(750));
            }
        }
        // An open wall asks for those in sight, and more than there is room for would push them out.
        if self.wall.t < 1.0 {
            urls.extend(self.playlists.iter().filter_map(super::model::Playlist::cover_url));
            for (_, list) in &self.home {
                urls.extend(list.iter().filter_map(super::model::Playlist::cover_url));
            }
        }
        if let Some(open) = &self.open_playlist {
            urls.extend(open.cover.clone());
            urls.extend(open.tracks.iter().take(60).filter_map(|t| t.cover_url(COVER_ROW)));
        }
        if self.view == View::Artist {
            if let Some(page) = self.current_artist.and_then(|id| self.artist_pages.get(&id)) {
                urls.extend(page.artist.picture_url(320));
                urls.extend(page.top_tracks.iter().take(10).filter_map(|t| t.cover_url(COVER_ROW)));
                for list in [&page.albums, &page.eps, &page.singles, &page.compilations] {
                    urls.extend(list.iter().take(24).filter_map(|a| a.cover_url(320)));
                }
            }
        }
        for url in urls {
            if self.sync_budget == 0 {
                break;
            }
            self.request_cover(&url);
        }
        // at most one cover in a frame, and that of the song that plays goes first
        if self.has_duo() && !self.ensure_wallpaper() && self.frame_at.elapsed() < self.decode_time() {
            self.learn_next_colors(|url| {
                // the demo keeps no covers on the disk
                #[cfg(debug_assertions)]
                if crate::demo::enabled() {
                    return Some(crate::demo::cover_art(url, COVER_NOW));
                }
                crate::net::cached_cover(url).and_then(|bytes| crate::net::decode_cover(&bytes))
            });
        }
    }

    fn has_duo(&self) -> bool {
        matches!(self.design.colors, Colors::Duo { .. })
    }

    /// Where the animated cover of a track comes from, if its album has one.
    #[allow(clippy::unused_self, reason = "the demo build answers from the app's state")]
    fn video_source(&self, track: &Track) -> Option<String> {
        let id = track.album.as_ref()?.video_cover.clone()?;
        #[cfg(debug_assertions)]
        if crate::demo::enabled() {
            return std::env::var("OXYTIDE_DEMO_VIDEO").ok().map(|p| format!("file://{p}"));
        }
        Some(crate::model::tidal_video_url(&id, 640))
    }

    /// The cover the window background is made from.
    fn wallpaper_url(&self) -> Option<String> {
        self.current.as_ref().and_then(|t| t.cover_url(COVER_NOW))
    }

    /// Blurred backdrop and palette for the current cover (only that one:
    /// every other cover would just waste memory).
    fn make_wallpaper(&mut self, url: &str, rgba: &[u8], width: usize, height: usize) {
        let Some(ctx) = self.egui_ctx.clone() else { return };
        if self.blur_tex.contains_key(url) || self.wallpaper_url().as_deref() != Some(url) {
            return;
        }
        self.cover_colors.insert(url.to_string(), color::CoverColors::from_rgba(rgba, width, height), 1);
        let thumb = ui::blur_thumb(rgba, width, height);
        let tex = ctx.load_texture(format!("bg:{url}"), thumb, egui::TextureOptions::LINEAR);
        self.blur_tex.insert(url.to_string(), tex, 1);
    }

    /// The cover may have been loaded before it became the current one: build
    /// its backdrop from the disk cache then. Answers whether it had to be decoded.
    fn ensure_wallpaper(&mut self) -> bool {
        let Some(url) = self.wallpaper_url() else { return false };
        if self.wall_tried.len() > 256 {
            self.wall_tried.clear();
        }
        if self.blur_tex.contains_key(&url) || !self.textures.contains_key(&url) || !self.wall_tried.insert(url.clone()) {
            return false;
        }
        if let Some(rgba) = crate::net::cached_cover(&url).and_then(|b| crate::net::decode_cover(&b)) {
            self.make_wallpaper(&url, rgba.as_raw(), rgba.width() as usize, rgba.height() as usize);
        }
        true
    }

    fn next_cover(&self) -> Option<String> {
        let (next, _) = self.peek_next()?;
        self.queue.get(next)?.cover_url(COVER_NOW)
    }

    /// The picture of the next song can be there since before it was the next one. Then it is decoded
    /// once more for its colours, which have to be known when the song starts.
    fn learn_next_colors(&mut self, decode: impl FnOnce(&str) -> Option<image::RgbaImage>) {
        let Some(url) = self.next_cover() else { return };
        if self.cover_colors.contains_key(&url) || !self.textures.contains_key(&url) || self.colors_tried.as_ref() == Some(&url) {
            return;
        }
        if let Some(rgba) = decode(&url) {
            self.cover_colors.insert(url.clone(), color::CoverColors::from_rgba(rgba.as_raw(), rgba.width() as usize, rgba.height() as usize), 1);
        }
        self.colors_tried = Some(url);
    }

    fn request_cover(&mut self, url: &str) {
        let Some(ctx) = self.egui_ctx.clone() else { return };
        if url.is_empty() || self.textures.contains_key(url) {
            return;
        }
        // Covers already on disk are decoded right away (a few per frame) so
        // they are there on the first frame instead of popping in later.
        if self.sync_budget > 0 && self.frame_at.elapsed() < self.decode_time() && !self.requested.contains(url) {
            if let Some(bytes) = crate::net::cached_cover(url) {
                if let Some(rgba) = crate::net::decode_cover(&bytes) {
                    self.sync_budget -= 1;
                    log::trace!("cover decoded in the frame");
                    self.cover_arrived(&ctx, url, rgba.as_raw(), [rgba.width() as usize, rgba.height() as usize]);
                    self.requested.insert(url.to_string());
                    ctx.request_repaint();
                    return;
                }
            }
        }
        if self.requested.insert(url.to_string()) {
            log::trace!("cover asked of the network worker");
            self.net.send(Cmd::Image(url.to_string()));
        }
    }

    fn cover_arrived(&mut self, ctx: &egui::Context, url: &str, rgba: &[u8], size: [usize; 2]) {
        if self.has_duo() && !self.cover_colors.contains_key(url) && self.next_cover().as_deref() == Some(url) {
            self.cover_colors.insert(url.to_owned(), color::CoverColors::from_rgba(rgba, size[0], size[1]), 1);
        }
        self.make_wallpaper(url, rgba, size[0], size[1]);
        let image = egui::ColorImage::from_rgba_unmultiplied(size, rgba);
        let texture = ctx.load_texture(url, image, egui::TextureOptions::LINEAR);
        self.insert_texture(url, texture);
    }

    /// Keep a cover texture; covers that had to make room can be asked for again.
    fn insert_texture(&mut self, url: &str, texture: TextureHandle) {
        let [w, h] = texture.size();
        for dropped in self.textures.insert(url, texture, w * h * 4) {
            // `requested` holds whole addresses: forget every one of that picture
            self.requested.retain(|u| crate::net::picture_key(u) != dropped);
        }
    }

    fn toast(&mut self, message: String) {
        log::info!("{message}");
        (self.toast, self.toast_undoes) = (Some((message, Instant::now())), None);
    }

    /// With a button that takes back the last change of the queue.
    fn toast_with_undo(&mut self, message: &str) {
        self.toast(message.to_owned());
        self.toast_undoes = self.queue_steps.newest().map(Undo::Queue);
    }

    /// Says that a song makes no sound for want of data, unless another message is there.
    fn tell_silence(&mut self) {
        let now = Instant::now();
        let is_starved = self.loading.map_or(!self.fed, |id| !self.downloads.is_saved(id));
        let plays = self.playing && !self.finished && !self.jam_has_failed();
        let is_silent = self.silence.look(now, plays, is_starved);
        let has_undo = self.toast_undoes.is_some();
        let ago = |secs| now.checked_sub(Duration::from_secs_f32(secs)).unwrap_or(now);
        match &mut self.toast {
            // it neither ages while it holds nor stays for the rest of its life afterwards
            Some((text, at)) if text == WAITING => *at = if is_silent { (*at).max(ago(1.0)) } else { (*at).min(ago(TOAST_LIFE - TOAST_GOES)) },
            Some((text, at)) if at.elapsed().as_secs_f32() <= toast_life(text, has_undo) => {}
            _ if is_silent => self.toast(WAITING.into()),
            _ => {}
        }
    }

    /// A toast that shows a secret (a jam code): the log gets only `logged`.
    fn toast_secret(&mut self, message: String, logged: &str) {
        log::info!("{logged}");
        (self.toast, self.toast_undoes) = (Some((message, Instant::now())), None);
    }

    /// Look for new versions and install them when asked (or when automatic).
    fn handle_updates(&mut self) {
        let started = *self.update.started.get_or_insert_with(Instant::now);
        let due = match self.update.last_check {
            None => started.elapsed() > Duration::from_secs(4),
            Some(at) => at.elapsed() > Duration::from_hours(6),
        };
        if self.cfg.check_updates && due && self.update.status != UpdateStatus::Checking && update::supported() {
            self.update.last_check = Some(Instant::now());
            self.update.status = UpdateStatus::Checking;
            self.updater.check(false);
        }
        for ev in self.updater.poll() {
            match ev {
                UpdateEv::Checked { manual, result } => {
                    self.update.last_check = Some(Instant::now());
                    match result {
                        Ok(Some(release)) => {
                            let announce = self.update.available.as_ref().map(|r| r.version.clone()) != Some(release.version.clone());
                            self.update.status = UpdateStatus::Idle;
                            let auto = self.cfg.auto_update && release.asset.is_some() && update::cannot_self_update().is_none();
                            if announce {
                                let note = if auto {
                                    format!("Downloading Oxytide {}…", release.version)
                                } else {
                                    format!("Oxytide {} is available – see Settings → System", release.version)
                                };
                                self.toast(note);
                            }
                            self.update.available = Some(release.clone());
                            if auto {
                                self.start_update_install();
                            }
                        }
                        Ok(None) => {
                            self.update.available = None;
                            self.update.status = UpdateStatus::UpToDate;
                            if manual {
                                self.toast(format!("Oxytide {} is up to date", update::VERSION));
                            }
                        }
                        Err(e) => {
                            self.update.status = if manual { UpdateStatus::Failed(e) } else { UpdateStatus::Idle };
                        }
                    }
                }
                UpdateEv::Progress(p) => self.update.status = UpdateStatus::Downloading(p),
                UpdateEv::Installed => {
                    self.update.status = UpdateStatus::Installed;
                    self.toast("Update installed – restart Oxytide to use it".into());
                }
                UpdateEv::InstallFailed(e) => {
                    self.update.status = UpdateStatus::Failed(e.clone());
                    self.toast(format!("Update failed: {e}"));
                }
            }
        }
    }

    /// Keep the overlay server in step with the setting and with what plays.
    fn handle_overlay(&mut self) {
        let features = crate::overlay::Features {
            page: self.cfg.overlay,
            api: self.cfg.overlay_api,
            any_origin: self.cfg.overlay_any_origin,
        };
        self.overlay.apply(features.any(), self.cfg.overlay_port, self.cfg.overlay_lan);
        self.overlay.set_features(features);
        self.overlay.set_theme(&self.cfg.overlay_theme);
        self.overlay.set_page_lyrics(self.cfg.overlay_lyrics);
        let song = self.overlay_song();
        let place = self.heard_position();
        let speed = self.mixing.speed(place);
        // until the engine has the current song, the signal is still that of the one before
        let signal = self.now_signal.as_ref().filter(|signal| self.current.as_ref().is_some_and(|song| song.id == signal.song));
        let quality = signal.map_or_default(|signal| crate::overlay::Quality { bits: signal.bits, rate: Some(signal.rate) });
        self.overlay.set(song, self.playing && !self.finished, place, self.runs().then_some(self.frame_at), speed, quality);
        self.tell_wave();
    }

    fn overlay_song(&self) -> Option<crate::overlay::Song> {
        let brief = |t| overlay_brief(t, &self.liked_ids);
        self.current.as_ref().map(|t| crate::overlay::Song {
            now: brief(t),
            next: self.peek_next().and_then(|(i, _)| self.queue.get(i)).map(brief),
        })
    }

    fn start_update_install(&mut self) {
        if let Some(asset) = self.update.available.as_ref().and_then(|r| r.asset.clone()) {
            if !matches!(self.update.status, UpdateStatus::Downloading(_) | UpdateStatus::Installed) {
                self.update.status = UpdateStatus::Downloading(0.0);
                self.updater.install(asset);
            }
        }
    }

    /// Media keys, tray and close-to-tray.
    fn handle_system(&mut self) {
        // no answer about the album in time: show the song with what we can tell without it
        if let Some((id, since)) = self.discord_wait {
            if since.elapsed() > Duration::from_millis(2500) {
                self.discord_wait = None;
                if let Some(track) = self.current.clone().filter(|t| t.id == id) {
                    self.send_discord_track(&track, None);
                }
            }
        }

        for event in self.system.poll() {
            match event {
                SysEvent::Play if !self.is_to_play() => self.toggle_play(),
                SysEvent::Pause | SysEvent::Stop if self.is_to_play() => self.toggle_play(),
                // the song is as it is to be, and a preview is not what was asked for
                SysEvent::Play | SysEvent::Pause | SysEvent::Stop => {
                    self.wakes();
                    self.end_listening();
                }
                SysEvent::Toggle => self.toggle_play(),
                SysEvent::Next => self.advance(false),
                SysEvent::Previous => self.previous(),
                SysEvent::Like => self.control_from_outside(controls::Control::Like),
                SysEvent::SeekBy(secs) => self.seek_by(secs),
                SysEvent::SeekTo(pos) => {
                    if self.current.is_some() && !self.finished && self.duration > 0.0 {
                        self.seek(pos.clamp(0.0, (self.duration - 0.5).max(0.0)));
                    }
                }
                SysEvent::SetVolume(volume) => self.set_volume(volume),
                SysEvent::SetShuffle(on) if on != self.shuffle_on() => self.toggle_shuffle(),
                SysEvent::SetShuffle(_) => {}
                SysEvent::SetRepeat(mode) => self.set_repeat(mode),
                SysEvent::Show => self.show_window(),
                SysEvent::ToggleWindow => {
                    // an open window goes to the tray, whether it has the focus or not (a click on
                    // the icon takes the focus away from it first on KDE); a minimised or closed
                    // one comes back
                    let minimized = self.egui_ctx.as_ref().is_some_and(|c| c.input(|i| i.viewport().minimized == Some(true)));
                    if self.window_hidden || self.egui_ctx.is_none() || minimized {
                        self.show_window();
                    } else {
                        self.hide_window();
                    }
                }
                SysEvent::Quit => self.quit(),
                SysEvent::NoTray => self.no_tray = true,
            }
        }

        // keep the desktop's media widgets in step with what plays
        let id = self.current.as_ref().map(|t| t.id);
        let playing = self.playing && !self.finished;
        let has_drifted = self.system.drifted(self.position, self.mixing.is_at_own_tempo(self.position));
        let has_settled = self.mixing.has_settled(self.position);
        if self.sys_sent != Some((id, playing)) || self.sys_dirty || has_drifted || has_settled {
            if self.sys_sent.map(|(sent, _)| sent) != Some(id) {
                let now = self.current.as_ref().map(|t| NowPlaying {
                    title: t.title.clone(),
                    artist: t.artist_name(),
                    album: t.album_title(),
                    cover_url: t.cover_url(COVER_NOW).unwrap_or_default(),
                    url: song_page(t),
                    duration: f64::from(t.duration),
                });
                self.system.set_track(now);
            }
            self.system.set_playback(playing, self.position);
            self.sys_sent = Some((id, playing));
            self.sys_dirty = false;
        }
        if has_settled {
            self.system.announce_position();
            self.discord.send(DiscordCmd::Settled { position: self.position });
        }
        self.system.set_controls(Controls { volume: self.cfg.volume, shuffle: self.shuffle_on(), repeat: self.repeat_mode() });
        let song = self.current.as_ref().filter(|_| self.user.is_some());
        self.system.set_like(song.map(|track| self.liked_ids.contains(&track.id)));
    }

    fn show_window(&mut self) {
        self.window_hidden = false;
        match &self.egui_ctx {
            Some(ctx) => {
                ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
                ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
                ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                self.activate_window();
                #[cfg(target_os = "macos")]
                crate::macos::show();
            }
            None => self.window_wanted = true,
        }
    }

    /// Send the window to the tray. Where the window can be shown again as it was (Windows), it is
    /// only hidden; elsewhere it is closed, which also gives back everything it held (textures,
    /// the GPU context), and opened anew when needed.
    fn hide_window(&mut self) {
        self.window_hidden = true;
        self.hidden_at = Instant::now();
        // or the time in the tray counts as time it was read in
        self.toast.take_if(|(message, _)| message == NEW_LOOK);
        let Some(ctx) = &self.egui_ctx else { return };
        if KEEP_HIDDEN_WINDOW {
            // a hidden app comes back with its window through the Dock, Spotlight and the Finder
            #[cfg(target_os = "macos")]
            crate::macos::hide();
            #[cfg(not(target_os = "macos"))]
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
        } else {
            self.closing_to_tray = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }

    /// The window's own events: a request to close it, and (Windows) the desktop showing it again.
    fn window_events(&mut self, ctx: &egui::Context) {
        // a window we hid that has the focus again was brought back by the desktop itself
        if self.window_hidden && self.hidden_at.elapsed() > HIDE_SETTLE && ctx.input(|i| i.viewport().focused == Some(true)) {
            self.window_hidden = false;
        }
        if !ctx.input(|i| i.viewport().close_requested()) || self.quitting || self.closing_to_tray {
            return;
        }
        if self.cfg.close_to_tray && self.system.tray_active() && !session_ending() {
            if KEEP_HIDDEN_WINDOW {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            }
            if self.no_tray && !self.cfg.no_tray_noted {
                // no icon to come back through: say once how to get the window back
                self.cfg.no_tray_noted = true;
                self.touch();
                notify("Oxytide keeps playing", "There is no tray icon on this desktop. Start Oxytide again to open its window; the media controls work as before.", None);
            }
            self.hide_window();
        } else {
            self.quitting = true;
        }
    }

    /// A window was opened for this app.
    pub fn attach(&mut self, cc: &eframe::CreationContext<'_>) {
        ui::apply_theme(&cc.egui_ctx);
        self.fonts.set_up(&cc.egui_ctx);
        cc.egui_ctx.set_zoom_factor(crate::config::ui_scale(self.cfg.ui_scale));
        let step = crate::config::wheel_step(self.cfg.scroll_speed);
        cc.egui_ctx.options_mut(|o| o.line_scroll_speed = step);
        self.egui_ctx = Some(cc.egui_ctx.clone());
        crate::wake::set_window(Some(cc.egui_ctx.clone()));
        self.system.set_window(cc);
        if let Some(gl) = &cc.gl {
            // SAFETY: eframe has made the context current for this call
            let renderer = unsafe { eframe::glow::HasContext::get_parameter_string(&**gl, eframe::glow::RENDERER) };
            if crate::relief::is_software(&renderer) {
                self.stage.ladder.stay_plain(&renderer);
            }
            self.meet_driver(gl);
        }
        #[cfg(target_os = "linux")]
        {
            self.surface = crate::activation::Surface::of(cc, cc);
            self.frame_watch = self.surface.and_then(|surface| {
                let ctx = cc.egui_ctx.clone();
                // SAFETY: eframe calls `detach`, which drops the watch, before it closes this window
                unsafe { crate::activation::FrameWatch::new(surface, move || ctx.request_repaint()) }
                    .inspect_err(|e| log::warn!("could not ask whether the window can be seen: {e}"))
                    .ok()
            });
            // a window opened for a second instance comes to the front with its token
            self.activate_window();
        }
        self.window_wanted = false;
        self.window_hidden = false;
        self.sight = Sight::Full;
        self.closing_to_tray = false;
        self.window_opened = Instant::now();
        self.frame_at = Instant::now();
    }

    /// The window is gone: drop everything that belonged to it.
    pub fn detach(&mut self) {
        #[cfg(target_os = "linux")]
        {
            self.frame_watch = None;
            self.closed_surface = self.surface.take();
        }
        if !self.closing_to_tray {
            // closed in a way the app did not see coming: that ends it
            self.quitting = true;
        }
        crate::wake::set_window(None);
        self.egui_ctx = None;
        self.has_focus = false;
        // its textures belong to this window; it comes back with the next one
        self.winamp = None;
        self.textures.clear();
        self.blur_tex.clear();
        self.requested.clear();
        self.wall_tried.clear();
        self.cover_preview = None;
        self.cover3d = crate::cover3d::Cover3d::default();
        self.flooded = pieces::Flooded::default();
        self.tidy_waves(None);
        let ladder = std::mem::take(&mut self.stage.ladder).in_new_window();
        self.stage = pieces::Stage::default();
        self.stage.ladder = ladder;
        self.waveforms.stop();
        self.animated = crate::animcover::Covers::default();
        self.lyrics_view.clear();
        self.drawer_lyrics.clear();
        (self.awaits_colors, self.drawn_song) = (true, None);
        (self.pointed, self.wall.aimed) = Default::default();
        self.remember_position();
        self.maybe_save();
        crate::fsx::trim_heap();
    }

    /// After the window was closed (`run_native` has returned): take it off the screen (see
    /// `activation::unmap`).
    #[cfg(target_os = "linux")]
    pub fn release_closed_window(&mut self) {
        let Some(surface) = self.closed_surface.take() else { return };
        // SAFETY: called between the return of `run_native` and the next one, for the window
        // that has just closed: winit has not taken its surface down yet.
        if let Err(e) = unsafe { crate::activation::unmap(surface) } {
            log::warn!("could not take the closed window off the screen: {e}");
        }
    }

    /// Should the app end (instead of waiting in the tray)?
    pub fn quitting(&self) -> bool {
        self.quitting
    }

    fn turn_closed(&mut self) {
        self.frame_at = Instant::now();
        self.tick();
    }

    /// Keep playing without a window until one is wanted (`true`) or the app should end (`false`).
    pub fn run_closed(&mut self) -> bool {
        let mut waiter = crate::wake::Waiter::new();
        loop {
            self.turn_closed();
            if self.quitting {
                return false;
            }
            if self.window_wanted {
                return true;
            }
            // often enough for the next song and the desktop's position display, rarely otherwise
            let busy = self.playing || self.loading.is_some() || self.login_busy || self.import.is_some();
            waiter.wait(if busy { Duration::from_millis(200) } else { Duration::from_secs(2) });
        }
    }

    /// Everything that does not need a window: answers from the network and the audio engine, the
    /// desktop, updates, the overlay, links from other instances, saving.
    /// News from the scrobbling thread: accounts linked or no longer valid.
    fn handle_scrobbling(&mut self) {
        while let Some(ev) = self.scrobbler.try_recv() {
            match ev {
                ScrobbleEv::LastfmOpen(page) => {
                    open_url(&page);
                    self.lastfm_page = Some(page);
                }
                ScrobbleEv::LastfmLinked { user, session } => {
                    self.lastfm_page = None;
                    self.scrobble_note = None;
                    self.cfg.lastfm_user = user;
                    self.cfg.lastfm_session = session;
                    self.touch();
                }
                ScrobbleEv::ListenBrainzLinked { user, token, host, server } => {
                    self.listenbrainz_checking = false;
                    self.listenbrainz_input.clear();
                    self.cfg.listenbrainz_host = host;
                    self.cfg.listenbrainz_server = server;
                    self.scrobble_note = None;
                    self.cfg.listenbrainz_user = user;
                    self.cfg.listenbrainz_token = token;
                    self.touch();
                }
                ScrobbleEv::LinkFailed(service, why) => {
                    match service {
                        Service::Lastfm => self.lastfm_page = None,
                        Service::ListenBrainz => self.listenbrainz_checking = false,
                    }
                    self.scrobble_note = Some((service, why));
                }
                ScrobbleEv::SignedOut(service) => {
                    let name = match service {
                        Service::Lastfm => {
                            self.cfg.lastfm_user.clear();
                            self.cfg.lastfm_session.clear();
                            "Last.fm"
                        }
                        Service::ListenBrainz => {
                            self.cfg.listenbrainz_user.clear();
                            self.cfg.listenbrainz_token.clear();
                            self.cfg.listenbrainz_host.name()
                        }
                    };
                    self.touch();
                    self.toast(format!("{name} no longer accepts the sign-in. Connect it again in the settings under Scrobbling."));
                }
            }
        }
    }

    fn tick(&mut self) {
        // before any command: Play long after the time was up is not for a timer that nobody had looked at
        self.look_at_sleep(Instant::now());
        self.handle_net_events();
        self.check_for_changes(Instant::now());
        self.handle_audio_events();
        self.go_on_listening();
        #[cfg(debug_assertions)]
        self.jam_hook();
        self.handle_jam_events();
        self.jam_discord();
        self.jam_follow();
        self.tell_silence();
        self.handle_scrobbling();
        // before the desktop and the API are told, or they hear of a command a frame later
        while let Ok(text) = self.link_rx.try_recv() {
            self.ipc_message(&text);
        }
        self.handle_system();
        self.handle_updates();
        self.handle_overlay();
        self.handle_downloads();
        self.keep_queue_going();
        self.refresh_preload();
        if crate::wake::quit_requested() && !self.quitting {
            self.quit();
        }
        self.load_waveforms();
        self.tell_wave();
        self.plan_transition();
        self.tell_if_not_written();
        self.choose_lyrics();
        self.tell_lyrics();
        self.maybe_save();
    }

    /// The app ends: keep where the song was.
    pub fn finish(&mut self) {
        self.close_mix_editor();
        self.remember_position();
        self.finish_queue();
        self.cfg.save();
        self.mixing.save();
        if self.net.has_changes() {
            self.audio.send(AudioCmd::Stop);
            self.net.finish_changes(CLOSING);
            self.handle_last_events();
        }
        if let Some(start) = self.successor.take() {
            start();
        }
    }

    /// What came while the app was ending and has to be kept: a renewed sign-in, and which playlists are gone.
    fn handle_last_events(&mut self) {
        while let Some(event) = self.net.try_recv() {
            match event {
                _ if self.user.is_none() => {}
                Ev::Tokens(tokens) => self.keep_tokens(tokens),
                Ev::Deleted { uuid } => self.forget_playlist(&uuid),
                _ => {}
            }
        }
        self.cfg.save();
    }

    /// It is deleted at TIDAL: nothing of it stays here.
    fn forget_playlist(&mut self, uuid: &str) {
        self.set_mixes(uuid, false);
        self.set_list_order(uuid, ListOrder::default());
        self.forget_transitions_of(uuid);
        self.downloads.forget(collection_kind(uuid), uuid);
    }

    fn keep_tokens(&mut self, tokens: crate::tidal::Tokens) {
        self.cfg.access_token = tokens.access_token;
        self.cfg.refresh_token = tokens.refresh_token;
        self.cfg.user_id = tokens.user_id.or(self.cfg.user_id);
        self.dirty = true;
    }

    fn touch(&mut self) {
        self.dirty = true;
    }

    /// Note where in the song we are, so a restart can continue from there.
    fn remember_position(&mut self) {
        if self.current.is_some() && !self.finished && self.loading.is_none() && self.duration > 0.0 && self.jam.is_none() {
            self.cfg.last_position = self.position.clamp(0.0, self.duration);
            self.dirty = true;
        }
        self.position_saved = Instant::now();
    }

    fn maybe_save(&mut self) {
        if self.playing && self.position_saved.elapsed() > Duration::from_secs(8) {
            self.remember_position();
        }
        self.look_at_queue(Instant::now());
        if self.dirty && self.last_save.elapsed() > Duration::from_millis(900) {
            self.cfg.save();
            self.dirty = false;
            self.last_save = Instant::now();
        }
    }

    fn logout(&mut self) {
        self.close_mix_editor();
        self.drawer = None;
        self.wall = pieces::Wall::default();
        self.pending.clear();
        self.jam_leave(None);
        (self.sleep, self.fades_to_sleep) = (None, false);
        self.cfg.access_token.clear();
        self.cfg.refresh_token.clear();
        self.cfg.user_id = None;
        self.cfg.user_name.clear();
        self.cfg.user_picture.clear();
        self.cfg.last_track = None;
        self.cfg.recent_searches.clear();
        self.search_query.clear();
        self.last_query.clear();
        self.search_loading = false;
        self.artist_pages = Lru::new(ARTIST_PAGES);
        (self.rewind, self.rewind_month, self.rewind_loading) = (None, None, false);
        // with a new number, what still comes of the import belongs to none
        self.import = None;
        self.import_job += 1;
        (self.cfg.last_source, self.cfg.last_list) = (None, None);
        (self.playing_from, self.sought) = (None, None);
        self.noted.clear();
        self.forget_queue();
        self.radio_for = None;
        // the network side forgets the tokens too, and drops what was asked for until now; first, so that
        // no answer on its way writes to the cache after it is cleared
        self.net.send(Cmd::Logout);
        self.mixing.forget();
        crate::cache::clear();
        self.home.clear();
        (self.home_load, self.artists_load) = (HomeLoad::Waiting, HomeLoad::Waiting);
        self.liked_ids.clear();
        self.like_changes.clear();
        self.liked_count = None;
        self.refresh = refresh::Refresh::new(Instant::now());
        self.cfg.save();
        self.dirty = false;
        self.user = None;
        self.history.clear();
        self.forward_history.clear();
        self.playlists.clear();
        self.saved.clear();
        self.open_playlist = None;
        self.results = None;
        self.queue.clear();
        self.queue_steps.clear();
        self.playlist_step = None;
        self.current = None;
        self.playing = false;
        (self.resume, self.start_seek, self.broken, self.interrupted) = (None, None, None, None);
        self.stream_failures = 0;
        (self.is_elsewhere, self.claimed_at, self.downloads_rest) = (false, None, None);
        self.waveforms.forget();
        self.audio.send(AudioCmd::Stop);
        self.discord.send(DiscordCmd::Clear);
        // saved songs stay (only this account can play them); Settings can delete them
        self.downloads.sign_out(false);
        self.device_code = None;
        self.login_busy = false;
        self.loading = None;
        self.toast("Signed out".into());
    }

    // ------------------------------------------------------------------ draw

    /// Whether the detail view is open or opens. Which view is drawn meanwhile, `draws_detail` says.
    fn shows_detail(&self) -> bool {
        self.now_open && self.current.is_some() && self.user.is_some()
    }

    fn shown_view<'a>(&self, design: &'a Design) -> &'a theme::read::View {
        if self.draws_detail() { &design.detail } else { &design.main }
    }

    /// Where the first settings button is, or, where there is none (while signing in), would be in Glass.
    fn settings_place(&self, ctx: &egui::Context) -> egui::Rect {
        self.rects.settings.unwrap_or_else(|| {
            let size = egui::vec2(HEADER_HEIGHT, HEADER_HEIGHT);
            let corner = ctx.screen_rect().right_top() + egui::vec2(-look().gap - size.x, look().gap);
            egui::Rect::from_min_size(corner, size)
        })
    }

    fn open_settings(&mut self) {
        // Leave the sound server alone at startup and pick up newly connected devices.
        self.audio.send(AudioCmd::ListDevices);
        self.settings_open = true;
        self.profile_menu_open = false;
    }

    /// Spotify-style profile dropdown at the settings button.
    fn profile_menu(&mut self, ctx: &egui::Context) {
        let l = look();
        if !self.profile_menu_open || self.user.is_none() {
            self.sleep_list_open = false;
            return;
        }
        let Some(user) = self.user.as_ref() else { return };
        let (name, country) = (user.name.clone(), user.country.clone());
        let mut open_settings = false;
        let mut open_rewind = false;
        let mut open_winamp = false;
        let mut logout = false;
        let (mut open_jam, mut start_jam, mut join_jam) = (false, false, false);
        let (mut go_home, mut wall, mut search) = (false, None, false);
        let has_extras = self.extras_in_settings();
        let (in_jam, connecting) = (self.in_jam(), self.jam_connecting());
        let sleep_label = self.sleep_label();
        let mut sleep_entry = None;
        let button = self.rects.profile_menu_button.unwrap_or_else(|| self.settings_place(ctx));
        let (pos, corner) = beside(button, ctx.screen_rect());
        let area = egui::Area::new(egui::Id::new(sleep::MENU))
            .order(egui::Order::Foreground)
            .pivot(corner)
            .fixed_pos(pos)
            .show(ctx, |ui| {
                egui::Frame::popup(ui.style())
                    .fill(l.panel_solid)
                    .corner_radius(l.round(14.0))
                    .inner_margin(egui::Margin::same(8))
                    .show(ui, |ui| {
                        ui.set_width(sleep::entry_width(ui, &sleep_label).max(210.0));
                        ui.spacing_mut().item_spacing.y = 2.0;
                        let height = (ctx.screen_rect().height() - 48.0).max(0.0);
                        pieces::menu_scroll(height).show(ui, |ui| {
                            ui.add_space(4.0);
                            ui.horizontal(|ui| {
                                ui.add_space(8.0);
                                ui.vertical(|ui| {
                                    ui.label(ui::strong(RichText::new(&name).size(15.0)));
                                    ui.label(RichText::new(format!("Region {country}")).size(12.0).color(l.text_dim));
                                });
                            });
                            ui.add_space(4.0);
                            ui.separator();
                            let missing = &self.rects.missing;
                            if missing.nav || missing.is_home_covered {
                                go_home = menu_item(ui, icons::HOUSE, "Home").clicked();
                                wall = menu_item(ui, icons::PLAYLIST, "Playlists").clicked().then_some(WallKind::Playlists);
                            }
                            if missing.mixes && menu_item(ui, icons::STACK, "Mixes").clicked() {
                                wall = Some(WallKind::Mixes);
                            }
                            if missing.artists && menu_item(ui, icons::MICROPHONE_STAGE, "Artists").clicked() {
                                wall = Some(WallKind::Artists);
                            }
                            if missing.search_entry || missing.is_search_covered {
                                search = menu_item(ui, icons::MAGNIFYING_GLASS, "Search").clicked();
                            }
                            // the year in review: in December only
                            let (year, month) = (self.today)();
                            if month == 12 {
                                let label = format!("Your {year} Rewind");
                                let item = menu_item(ui, icons::SPARKLE, &label);
                                if self.cfg.rewind_seen != year {
                                    let dot = egui::pos2(item.rect.right() - 14.0, item.rect.center().y);
                                    ui.painter().circle_filled(dot, 4.0, l.accent);
                                }
                                if item.clicked() {
                                    open_rewind = true;
                                }
                            }
                            if in_jam {
                                let label = if self.queue_is_in_drawer() { "Open the jam" } else { "Jam" };
                                open_jam = menu_item(ui, icons::USERS_THREE, label).clicked();
                            } else if connecting {
                                ui.add_enabled_ui(false, |ui| menu_item(ui, icons::USERS_THREE, "Connecting to the jam…"));
                            } else {
                                start_jam = menu_item(ui, icons::USERS_THREE, "Start a jam").clicked();
                                join_jam = menu_item(ui, icons::SIGN_IN, "Join a jam").clicked();
                            }
                            sleep_entry = Some(self.sleep_entry(ui, &sleep_label));
                            if menu_item(ui, icons::GEAR, "Settings").clicked() {
                                open_settings = true;
                            }
                            if menu_item(ui, icons::LIGHTNING, "WinAMP look").clicked() {
                                open_winamp = true;
                            }
                            if menu_item(ui, icons::SIGN_OUT, "Sign out").clicked() {
                                logout = true;
                            }
                            if has_extras {
                                ui.separator();
                                ui.with_layout(egui::Layout::top_down_justified(egui::Align::Min), |ui| self.more_entries(ui, &[], true));
                            }
                        });
                    });
            });
        let sleep_list = sleep_entry.and_then(|entry| self.sleep_list(ctx, area.response.rect, &entry));
        // The song's menu among the extras opens beside this one.
        let in_submenu = |p| {
            sleep_list.is_some_and(|list| list.contains(p)) || has_extras && ctx.layer_id_at(p).is_some_and(|layer| layer.order == egui::Order::Foreground)
        };
        let clicked_away = ctx.input(|i| i.pointer.interact_pos().filter(|_| i.pointer.any_pressed()))
            .is_some_and(|p| !area.response.rect.contains(p) && !button.contains(p) && !in_submenu(p));
        let stays = |want: &pieces::Want| matches!(want, pieces::Want::Volume(_) | pieces::Want::Mute | pieces::Want::Repeat);
        if !self.wants.is_empty() {
            self.profile_menu_open = self.wants.iter().all(stays);
            self.carry_out_wants();
        }
        if go_home {
            self.profile_menu_open = false;
            self.go_home();
        } else if let Some(kind) = wall {
            self.profile_menu_open = false;
            self.open_wall(kind);
        } else if search {
            self.profile_menu_open = false;
            self.focus_search(ctx);
        } else if open_settings {
            self.open_settings();
        } else if open_winamp {
            self.profile_menu_open = false;
            self.enter_winamp(ctx);
        } else if open_rewind {
            self.profile_menu_open = false;
            self.open_rewind(None);
        } else if logout {
            self.profile_menu_open = false;
            self.logout();
        } else if open_jam {
            self.profile_menu_open = false;
            self.open_jam();
        } else if start_jam {
            self.profile_menu_open = false;
            self.dialog = Some(Dialog::JamStart { name: String::new(), server: self.cfg.jam_server().to_string(), direct: self.cfg.jam_direct });
        } else if join_jam {
            self.profile_menu_open = false;
            self.dialog = Some(Dialog::JamJoin { code: String::new(), server: self.cfg.jam_server().to_string(), error: None });
        } else if clicked_away {
            self.profile_menu_open = false;
        }
    }

    // ------------------------------------------------------------- view: search

    /// Recent searches open at the search field while it is focused
    /// and empty. It stays open while the pointer moves into it.
    fn recent_dropdown(&mut self, ctx: &egui::Context, field: egui::Rect, field_resp: &egui::Response) {
        let l = look();
        if field_resp.has_focus() && self.search_query.is_empty() {
            self.search_popup = Some(field_resp.id);
        }
        if self.search_popup != Some(field_resp.id) {
            return;
        }
        let pressed_outside = ctx.input(|i| {
            i.pointer.any_pressed()
                && i.pointer
                    .interact_pos()
                    .is_some_and(|p| !field.contains(p) && !self.search_popup_rect.contains(p))
        });
        if !self.search_query.is_empty() || pressed_outside || ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.search_popup = None;
        }
        if self.search_popup.is_none() || self.cfg.recent_searches.is_empty() {
            self.search_popup_rect = egui::Rect::NOTHING;
            return;
        }

        let recent = self.cfg.recent_searches.clone();
        let mut pick: Option<String> = None;
        let mut remove: Option<String> = None;
        let mut clear = false;
        let (pos, corner) = beside(field, ctx.screen_rect());
        let area = egui::Area::new(field_resp.id.with("recent"))
            .order(egui::Order::Foreground)
            .pivot(corner)
            .fixed_pos(pos)
            .show(ctx, |ui| {
                egui::Frame::new()
                    .fill(l.panel_solid)
                    .stroke(l.outline())
                    .corner_radius(l.round(16.0))
                    .inner_margin(egui::Margin::same(8))
                    .shadow(ui.visuals().popup_shadow)
                    .show(ui, |ui| {
                        ui.set_width((field.width() - 16.0).max(0.0));
                        ui.spacing_mut().item_spacing.y = 2.0;
                        ui.horizontal(|ui| {
                            ui.add_space(8.0);
                            ui.label(RichText::new("Recent searches").size(12.0).color(l.text_dim));
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                ui.add_space(8.0);
                                let all = ui.add(
                                    egui::Label::new(RichText::new("Clear all").size(12.0).color(l.text_dim))
                                        .sense(egui::Sense::click()),
                                );
                                pointer_on_hover(&all);
                                clear = all.clicked();
                            });
                        });
                        ui.add_space(4.0);
                        for q in recent.iter().take(8) {
                            let (row, resp) =
                                ui.allocate_exact_size(egui::vec2(ui.available_width(), 36.0), egui::Sense::click());
                            pointer_on_hover(&resp);
                            let hovered = ui.rect_contains_pointer(row);
                            if hovered {
                                ui.painter().rect_filled(row, l.round(10.0), l.card_hover);
                            }
                            let mid = row.center().y;
                            ui::paint_icon(
                                ui.painter(),
                                egui::pos2(row.left() + 20.0, mid),
                                icons::CLOCK_COUNTER_CLOCKWISE,
                                16.0,
                                l.text_dim,
                                egui::FontFamily::Proportional,
                            );
                            let text = ui.painter().layout_no_wrap(
                                ellipsize(q, 48),
                                egui::FontId::proportional(14.0),
                                l.text,
                            );
                            ui.painter().galley(egui::pos2(row.left() + 40.0, mid - text.size().y * 0.5), text, l.text);
                            let x_rect = egui::Rect::from_center_size(egui::pos2(row.right() - 18.0, mid), egui::vec2(26.0, 26.0));
                            let x = ui.interact(x_rect, resp.id.with("remove"), egui::Sense::click());
                            if hovered || x.hovered() {
                                pointer_on_hover(&x);
                                let color = if x.hovered() { l.text } else { l.text_dim };
                                ui::paint_icon(ui.painter(), x_rect.center(), icons::X, 14.0, color, egui::FontFamily::Proportional);
                            }
                            if x.clicked() {
                                remove = Some(q.clone());
                            } else if resp.clicked() {
                                pick = Some(q.clone());
                            }
                        }
                    });
            });
        self.search_popup_rect = area.response.rect;

        if clear {
            self.cfg.recent_searches.clear();
            self.search_popup = None;
            self.touch();
        }
        if let Some(q) = remove {
            self.cfg.recent_searches.retain(|r| r != &q);
            self.touch();
        }
        if let Some(q) = pick {
            self.search_popup = None;
            self.search_query = q;
            self.perform_search(true);
        }
    }

    fn perform_search(&mut self, remember: bool) {
        let query = self.search_query.trim().to_string();
        if query.is_empty() {
            self.results = None;
            self.search_loading = false;
            self.last_query.clear();
            return;
        }
        self.search_loading = true;
        self.go_search();
        if let Some(link) = link::parse(&query) {
            if link.service == link::Service::Spotify && link.kind == link::Kind::Playlist {
                self.last_query = query;
                self.start_import(link.id);
                return;
            }
            // a pasted Spotify/TIDAL/YouTube/linkhop link: look up the song it points to
            self.last_query = query;
            self.net.send(Cmd::OpenLink { link, show: true });
            return;
        }
        if remember {
            self.cfg.recent_searches.retain(|q| q != &query);
            self.cfg.recent_searches.insert(0, query.clone());
            self.cfg.recent_searches.truncate(10);
            self.dirty = true;
        }
        self.last_query = query.clone();
        self.net.send(Cmd::Search(query));
    }

    /// Search-as-you-type: fire once the user paused typing.
    fn auto_search(&mut self, ctx: &egui::Context) {
        let Some(at) = self.search_pending else { return };
        let wait = Duration::from_millis(350);
        let left = wait.saturating_sub(at.elapsed());
        if !left.is_zero() {
            ui::repaint_in(ctx, left);
            return;
        }
        self.search_pending = None;
        if self.search_query.trim() != self.last_query {
            self.perform_search(false);
        }
    }

    fn heading(&self, text: &str) -> RichText {
        let heading = RichText::new(text).heading();
        if let Some(size) = self.name_size { heading.size(size) } else { heading }
    }

    /// Whether a page adapts to a narrow room. In a theme without a `size` for its names it looks as it
    /// always did, and runs out of the window.
    fn page_adapts(&self) -> bool {
        self.name_size.is_some()
    }

    /// `width`, or less if the page does not have it with `beside` next to it.
    fn up_to(&self, ui: &egui::Ui, width: f32, beside: f32) -> f32 {
        if self.page_adapts() { width.min(ui.available_width() - beside).max(80.0) } else { width }
    }

    fn search_view(&mut self, ui: &mut egui::Ui) {
        ui.label(self.heading("Search"));
        ui.add_space(4.0);
        if self.rects.missing.search {
            self.page_search(ui);
            ui.add_space(8.0);
        }

        if self.search_loading {
            ui.horizontal(|ui| {
                ui::spinner(ui);
                ui.label("Searching…");
            });
        }

        if self.results.is_none() && !self.search_loading {
            ui.add_space(24.0);
            ui.label(
                RichText::new("Search for tracks, albums, artists or playlists – or paste a TIDAL, Spotify, YouTube or linkhop link.")
                    .color(look().text_dim),
            );
        }

        let Some(results) = self.results.clone() else {
            return;
        };
        if results.is_empty() {
            ui.add_space(16.0);
            ui.label(RichText::new("No results.").color(look().text_dim));
            return;
        }

        // tabs
        ui.add_space(8.0);
        side_by_side(ui, self.page_adapts(), |ui| {
            for (tab, label, count) in [
                (SearchTab::All, "All", usize::MAX),
                (SearchTab::Tracks, "Tracks", results.tracks.len()),
                (SearchTab::Albums, "Albums", results.albums.len()),
                (SearchTab::Artists, "Artists", results.artists.len()),
                (SearchTab::Playlists, "Playlists", results.playlists.len()),
            ] {
                if count == 0 {
                    continue;
                }
                if pill(ui, label, self.search_tab == tab, 22.0 + label.chars().count() as f32 * 8.0)
                    .clicked()
                {
                    self.search_tab = tab;
                }
            }
        });
        ui.add_space(10.0);

        let tab = self.search_tab;
        let all = tab == SearchTab::All;
        let mut play_single: Option<Track> = None;
        let mut menu_action: Option<(Track, TrackAction)> = None;
        let mut act: Option<(Playlist, PlAction)> = None;
        let mut want = Vec::new();
        let current_id = self.current.as_ref().map(|t| t.id);

        if (all || tab == SearchTab::Tracks) && !results.tracks.is_empty() {
            ui.label(ui::display(RichText::new("Tracks").size(18.0)));
            ui.add_space(4.0);
            let limit = if all { 5 } else { results.tracks.len() };
            for (i, track) in results.tracks.iter().take(limit).enumerate() {
                let is_current = current_id == Some(track.id);
                let ctx = TrackCtx { is_picked: None, playing_list: None, liked: &self.liked_ids, playlists: &self.playlists, playing: self.playing, bars: self.viz, downloads: &self.downloads, offline: self.offline, lrclib_off: self.cfg.songs_without_lrclib(), lrclib_shown: self.song_of_lrclib(), remove_at: None, can_move: false, last: 0, drags: false, list: None, in_queue: None, nth: None, next: None, notes: None, rows: self.rows };
                let resp = track_row(ui, &self.textures, i + 1, track, is_current, &mut want, &ctx, &mut menu_action);
                if resp.clicked() {
                    play_single = Some(track.clone());
                }
            }
            ui.add_space(14.0);
        }

        if (all || tab == SearchTab::Albums) && !results.albums.is_empty() {
            ui.label(ui::display(RichText::new("Albums").size(18.0)));
            ui.add_space(4.0);
            let limit = if all { 6 } else { results.albums.len() };
            ui.horizontal_wrapped(|ui| {
                for album in results.albums.iter().take(limit) {
                    let url = album.cover_url(320);
                    let sub = album.artist_names();
                    let pl = album.as_playlist();
                    let st = self.card_state(&pl);
                    if let Some(a) = media_card(ui, &self.textures, url.as_deref(), false, false, &album.title, &sub, &st) {
                        act = Some((pl, a));
                    }
                    if let Some(u) = url {
                        want.push(u);
                    }
                }
            });
            ui.add_space(14.0);
        }

        if (all || tab == SearchTab::Artists) && !results.artists.is_empty() {
            ui.label(ui::display(RichText::new("Artists").size(18.0)));
            ui.add_space(4.0);
            let limit = if all { 6 } else { results.artists.len() };
            ui.horizontal_wrapped(|ui| {
                for artist in results.artists.iter().take(limit) {
                    let url = artist.picture_url(320);
                    let pl = Playlist { title: format!("{} · Top tracks", artist.name), ..artist.as_list() };
                    let st = self.card_state(&pl);
                    if let Some(a) = media_card(ui, &self.textures, url.as_deref(), false, true, &artist.name, "Artists", &st) {
                        act = Some((pl, a));
                    }
                    if let Some(u) = url {
                        want.push(u);
                    }
                }
            });
            ui.add_space(14.0);
        }

        if (all || tab == SearchTab::Playlists) && !results.playlists.is_empty() {
            ui.label(ui::display(RichText::new("Playlists").size(18.0)));
            ui.add_space(4.0);
            let limit = if all { 6 } else { results.playlists.len() };
            ui.horizontal_wrapped(|ui| {
                for pl in results.playlists.iter().take(limit) {
                    let url = pl.cover_url();
                    let sub = format!("{} tracks", pl.track_count());
                    let st = self.card_state(pl);
                    if let Some(a) = media_card(ui, &self.textures, url.as_deref(), false, false, &pl.title, &sub, &st) {
                        act = Some((pl.clone(), a));
                    }
                    if let Some(u) = url {
                        want.push(u);
                    }
                }
            });
        }

        self.request_all(want);
        if let Some((track, action)) = menu_action {
            self.apply_track_action(track, action);
        } else if let Some(track) = play_single {
            self.play_single(track);
        }
        if let Some((pl, action)) = act {
            self.apply_pl_action(pl, action);
        }
    }

    // ---------------------------------------------------------- view: library

    fn playlists_view(&mut self, ui: &mut egui::Ui) {
        if self.open_playlist.is_some() {
            self.open_playlist_view(ui);
            return;
        }

        ui.horizontal(|ui| {
            ui.label(self.heading("Home"));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if action_button(ui, icons::ARROW_CLOCKWISE, "Refresh", false).clicked() {
                    self.playlists_loading = true;
                    self.net.send(Cmd::LoadUser);
                }
            });
        });
        ui.add_space(6.0);

        let mine = ("Your playlists".to_string(), self.all_playlists());
        let mut sections: Vec<(String, Vec<Playlist>)> = Vec::new();
        let (mixes, rest): (Vec<_>, Vec<_>) = self
            .home
            .iter()
            .cloned()
            .partition(|(_, list)| is_mix_section(list));
        sections.extend(mixes);
        sections.push(mine);
        sections.extend(rest);

        let mut want = Vec::new();
        let mut act: Option<(Playlist, PlAction)> = None;
        for (title, list) in &sections {
            ui.add_space(8.0);
            ui.label(ui::display(RichText::new(title).size(20.0)));
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                for pl in list {
                    let url = pl.cover_url();
                    let sub = match (&pl.description, &pl.creator) {
                        _ if pl.uuid == LIKED_UUID => "Your favorites".to_string(),
                        (Some(d), _) if pl.uuid.starts_with("mix:") => d.clone(),
                        (_, Some(c)) => c.name.clone().unwrap_or_default(),
                        _ => String::new(),
                    };
                    let st = self.card_state(pl);
                    if let Some(a) = media_card(
                        ui,
                        &self.textures,
                        url.as_deref(),
                        pl.uuid == LIKED_UUID,
                        false,
                        &pl.title,
                        &sub,
                        &st,
                    ) {
                        act = Some((pl.clone(), a));
                    }
                    if let Some(u) = url {
                        want.push(u);
                    }
                }
            });
        }
        if self.playlists_loading && self.playlists.is_empty() {
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui::spinner(ui);
                ui.label("Loading playlists…");
            });
        }
        self.request_all(want);
        if let Some((pl, action)) = act {
            self.apply_pl_action(pl, action);
        }
    }

    /// The mixes of Home, in its order, each once.
    fn mixes(&self) -> Vec<&Playlist> {
        let sections = self.home.iter().filter(|(_, list)| is_mix_section(list));
        let mut known = HashSet::new();
        sections.flat_map(|(_, list)| list).filter(|mix| known.insert(&mix.uuid)).collect()
    }

    /// The liked songs and the user's own playlists.
    fn all_playlists(&self) -> Vec<Playlist> {
        self.playlists_of_all(0..self.playlists.len() + 1)
    }

    fn liked_songs(&self) -> Playlist {
        Playlist {
            uuid: LIKED_UUID.to_string(),
            title: "Liked Songs".to_string(),
            number_of_tracks: self.liked_count.map(|n| n as u32),
            creator: Some(crate::model::PlaylistCreator {
                id: None,
                name: self.user.as_ref().map(|u| u.name.clone()),
            }),
            ..Default::default()
        }
    }

    /// These rows of the library: the liked songs, the user's own playlists, then what is saved to it.
    fn playlists_of_all(&self, rows: Range<usize>) -> Vec<Playlist> {
        let first = (rows.start == 0 && rows.end > 0).then(|| self.liked_songs());
        let others = rows.start.saturating_sub(1)..rows.end.saturating_sub(1);
        let all = self.playlists.iter().chain(self.saved_lists());
        first.into_iter().chain(all.skip(others.start).take(others.len()).cloned()).collect()
    }

    fn downloaded_lists(&self) -> impl Iterator<Item = &crate::download::store::Collection> {
        self.downloads.collections().iter().filter(|c| c.kind != "tracks")
    }

    /// These rows of the downloaded albums and playlists, as library entries.
    fn downloaded_playlists(&self, rows: Range<usize>) -> Vec<Playlist> {
        self.downloaded_lists()
            .skip(rows.start)
            .take(rows.len())
            .map(|c| Playlist {
                uuid: c.id.clone(),
                title: if c.kind == "liked" { "Liked Songs".into() } else { c.title.clone() },
                square_image: c.cover.clone(),
                number_of_tracks: Some(u32::try_from(c.tracks.len()).unwrap_or(u32::MAX)),
                ..Default::default()
            })
            .collect()
    }

    fn request_collection(&mut self, uuid: &str) {
        let cmd = if uuid == LIKED_UUID { Cmd::LoadFavorites } else { Cmd::LoadPlaylist { uuid: uuid.to_string() } };
        if self.net.send(cmd) {
            self.refresh.loading(uuid, self.net.sent());
        } else {
            self.tracks_failed(uuid, "too much is going on, try again in a moment".into());
        }
    }

    fn tracks_failed(&mut self, uuid: &str, message: String) {
        let waiting = self.take_pending(uuid);
        self.refresh.load_failed(uuid);
        self.sought_failed(uuid);
        self.request_failed(match waiting.first() {
            Some((pl, _)) => format!("Could not load “{}”: {message}", pl.title),
            None => message,
        });
    }

    fn take_pending(&mut self, uuid: &str) -> Vec<(Playlist, PlAction)> {
        self.pending.extract_if(.., |(pl, _)| pl.uuid == uuid).collect()
    }

    /// Music that is started by hand is what the user wants to hear, not a list that is still to come, whatever
    /// has failed before it.
    fn forget_pending_music(&mut self) {
        self.stream_failures = 0;
        self.pending.retain(|(_, action)| !matches!(action, PlAction::Play | PlAction::Shuffle));
    }

    /// Does what needs the songs of a playlist, album or mix, at once or as soon as they are loaded.
    fn with_tracks_of(&mut self, pl: Playlist, action: PlAction) {
        let is_requested = self.pending.iter().any(|(waiting, _)| waiting.uuid == pl.uuid);
        if matches!(action, PlAction::Play | PlAction::Shuffle) {
            self.forget_pending_music();
        }
        let is_stale = !self.offline && self.refresh.is_stale(&pl.uuid);
        let cached = crate::cache::read::<Vec<Track>>(&format!("tracks-{}", pl.uuid));
        let kept = self.downloads.collection(collection_kind(&pl.uuid), &pl.uuid).map(|c| c.tracks.clone());
        let known = refresh::known_tracks(cached, kept, is_stale);
        // What was read may be old, and what is kept follows only what is loaded.
        let is_wanted = known.is_none() || (matches!(action, PlAction::Download(_)) && !self.offline);
        if known.is_none() && !self.pending.iter().any(|(waiting, what)| waiting.uuid == pl.uuid && *what == action) {
            self.pending.push((pl.clone(), action.clone()));
        }
        if is_wanted && !is_requested {
            self.request_collection(&pl.uuid);
        } else if is_stale && !is_wanted {
            self.reload_beside(&pl.uuid);
        }
        if let Some(tracks) = known {
            self.use_tracks(&pl, action, tracks);
        }
    }

    fn shuffle_tracks(&mut self, mut tracks: Vec<Track>, source: Option<String>) {
        if self.in_jam() && self.jam_room_for(tracks.len()) == 0 {
            return;
        }
        if self.in_jam() {
            if !self.shuffle_on() {
                self.toggle_shuffle();
            }
            // A jam plays what is added in the order it comes in, also with shuffle on.
            shuffle_with(&mut tracks, clock_seed());
            self.play_tracks(tracks, 0, source);
        } else if !tracks.is_empty() {
            self.forget_pending_music();
            let start = random_below(tracks.len());
            self.replace_queue(tracks, start, source, true);
        }
    }

    fn use_tracks(&mut self, pl: &Playlist, action: PlAction, tracks: Vec<Track>) {
        if tracks.is_empty() {
            if action != PlAction::Play {
                self.toast(format!("“{}” has no songs", pl.title));
            }
            return;
        }
        let source = Some(pl.uuid.clone());
        let is_played = matches!(action, PlAction::Play | PlAction::Shuffle | PlAction::Queue);
        if is_played {
            self.note_list(pl);
        }
        let tracks = if is_played { self.in_order_of_list(&pl.uuid, tracks) } else { tracks };
        match action {
            PlAction::Shuffle => self.shuffle_tracks(tracks, source),
            PlAction::Queue => {
                // First, because a jam may have something to say about it.
                self.toast("Added to queue".into());
                self.queue_all(tracks, source);
            }
            PlAction::AddTo(into) => {
                self.add_songs(tracks.iter().map(Song::from).collect(), into);
            }
            PlAction::Download(_) => self.keep_collection(&pl.uuid, &pl.title, pl.cover_url(), tracks),
            _ => self.play_collection_tracks(tracks, source),
        }
    }

    fn keep_collection(&mut self, uuid: &str, title: &str, cover: Option<String>, tracks: Vec<Track>) {
        self.downloads.keep(crate::download::store::Collection {
            kind: collection_kind(uuid).into(),
            id: uuid.into(),
            title: title.into(),
            cover,
            tracks,
        });
        self.toast(format!("Downloading “{title}”"));
    }

    fn forget_collection(&mut self, uuid: &str) {
        self.pending.retain(|(pl, action)| pl.uuid != uuid || !matches!(action, PlAction::Download(_)));
        self.downloads.forget(collection_kind(uuid), uuid);
        self.toast("Download removed".into());
    }

    fn apply_pl_action(&mut self, pl: Playlist, action: PlAction) {
        match action {
            PlAction::Open => match pl.uuid.strip_prefix("artist:").and_then(|id| id.parse().ok()) {
                Some(id) => {
                    let name = pl.creator.and_then(|c| c.name).unwrap_or_default();
                    self.open_artist(id, Some(Artist { id, name, picture: None }));
                }
                None => self.open_playlist_from(&pl),
            },
            PlAction::Share(target) => {
                if let Some((kind, id)) = pl.uuid.split_once(':') {
                    self.share_url(format!("https://tidal.com/{kind}/{id}"), target);
                }
            }
            PlAction::Play if self.playing_from.as_ref() == Some(&pl.uuid) => self.toggle_play(),
            PlAction::Download(false) => self.forget_collection(&pl.uuid),
            PlAction::Mix(is_on) => self.set_mixes(&pl.uuid, is_on),
            PlAction::Save(is_saved) => self.set_saved(pl, is_saved),
            PlAction::Play | PlAction::Shuffle | PlAction::Queue | PlAction::Download(true) => self.with_tracks_of(pl, action),
            PlAction::AddTo(_) => {
                if self.can_change_playlists() {
                    let (uuid, title) = (pl.uuid.clone(), pl.title.clone());
                    self.with_tracks_of(pl, action);
                    if self.pending.iter().any(|(waiting, action)| waiting.uuid == uuid && matches!(action, PlAction::AddTo(_))) {
                        self.toast(format!("Loading “{title}”…"));
                    }
                }
            }
            PlAction::AddToNew => self.ask_for_new_playlist(pl.title.clone(), Songs::Of(pl)),
            PlAction::Edit => {
                self.cover_preview = None;
                let current = pl.cover_url();
                self.dialog = Some(Dialog::Edit {
                    uuid: pl.uuid,
                    title: pl.title.clone(),
                    description: pl.description.clone().unwrap_or_default(),
                    cover: None,
                    current,
                    remove: false,
                });
            }
            PlAction::Delete => {
                self.dialog = Some(Dialog::Delete { uuid: pl.uuid, title: pl.title });
            }
        }
    }

    fn dialog_ui(&mut self, ctx: &egui::Context) {
        let l = look();
        // an image picked in the file dialog
        if let Some(path) = self.cover_pick.as_ref().and_then(|rx| rx.try_recv().ok()) {
            self.cover_pick = None;
            if let Some(Dialog::Edit { cover, remove, .. }) = &mut self.dialog {
                *remove = false;
                self.cover_preview = std::fs::read(&path)
                    .ok()
                    .and_then(|bytes| image::load_from_memory(&bytes).ok())
                    .map(|img| {
                        let img = img.thumbnail(256, 256).to_rgba8();
                        let size = [img.width() as usize, img.height() as usize];
                        ctx.load_texture("cover_preview", egui::ColorImage::from_rgba_unmultiplied(size, img.as_raw()), egui::TextureOptions::default())
                    });
                *cover = Some(path);
            }
        }
        let Some(dialog) = self.dialog.take() else { return };
        let frame = ui::card().fill(l.panel_solid).inner_margin(ui::DIALOG_MARGIN);
        let mut keep: Option<Dialog> = None;
        let mut confirm: Option<Dialog> = None;
        let mut jam_done = None;
        let modal = egui::Modal::new(egui::Id::new("dialog_modal"))
            .frame(frame)
            .show(ctx, |ui| {
                let most = ctx.screen_rect().width() - 2.0 * (ui::DIALOG_MARGIN + l.border);
                ui.set_width(most.clamp(0.0, 360.0));
                match dialog {
                    Dialog::Edit { uuid, mut title, mut description, mut cover, current, mut remove } => {
                        ui::above_buttons(ui, |ui| {
                            ui.heading("Edit playlist");
                            ui.add_space(8.0);
                            ui.horizontal(|ui| {
                                // the new image if one is chosen, otherwise what the playlist shows now
                                let (rect, resp) = ui.allocate_exact_size(egui::vec2(96.0, 96.0), egui::Sense::click());
                                pointer_on_hover(&resp);
                                let shown = match (&self.cover_preview, &cover) {
                                    (Some(tex), Some(_)) => Some(tex.id()),
                                    _ if remove => None,
                                    _ => current.as_deref().and_then(|u| self.textures.get(u)).map(eframe::egui::TextureHandle::id),
                                };
                                if let Some(id) = shown {
                                    egui::Image::new(egui::load::SizedTexture::new(id, rect.size()))
                                        .corner_radius(l.round(10.0))
                                        .paint_at(ui, rect);
                                } else {
                                    ui.painter().rect_filled(rect, l.round(10.0), l.card_hover);
                                    ui::paint_icon(ui.painter(), rect.center(), icons::IMAGE, 30.0, l.text_dim, egui::FontFamily::Proportional);
                                }
                                if resp.hovered() {
                                    ui.painter().rect_filled(rect, l.round(10.0), Color32::from_black_alpha(90));
                                    ui::paint_icon(ui.painter(), rect.center(), icons::PENCIL_SIMPLE, 24.0, Color32::WHITE, egui::FontFamily::Proportional);
                                }
                                let mut pick = resp.on_hover_text("Choose a cover image").clicked();
                                ui.vertical(|ui| {
                                    ui.label(RichText::new("Cover").size(12.0).color(l.text_dim));
                                    if let Some(name) = cover.as_ref().and_then(|p| p.file_name()) {
                                        ui.label(RichText::new(ellipsize(&name.to_string_lossy(), 30)).size(13.0));
                                    } else if remove {
                                        ui.label(RichText::new("The custom cover will be removed").size(13.0).color(l.warn));
                                    }
                                    ui.add_space(2.0);
                                    pick |= ui.button(format!("{}  Choose image…", icons::IMAGE)).clicked();
                                    if (current.is_some() || cover.is_some())
                                        && !remove
                                        && ui.button(format!("{}  Remove custom cover", icons::TRASH)).clicked()
                                    {
                                        remove = true;
                                        cover = None;
                                        self.cover_preview = None;
                                    }
                                    if remove && ui.button("Undo").clicked() {
                                        remove = false;
                                    }
                                });
                                if pick && self.cover_pick.is_none() {
                                    let (tx, rx) = std::sync::mpsc::channel();
                                    self.cover_pick = Some(rx);
                                    let ctx = ui.ctx().clone();
                                    std::thread::spawn(move || {
                                        // the Linux portal dialog needs a Tokio runtime
                                        let picked = tokio::runtime::Builder::new_current_thread()
                                            .enable_all()
                                            .build()
                                            .ok()
                                            .and_then(|rt| {
                                                rt.block_on(
                                                    rfd::AsyncFileDialog::new()
                                                        .add_filter("Images (PNG, JPEG)", &["png", "jpg", "jpeg"])
                                                        .set_title("Choose a playlist cover")
                                                        .pick_file(),
                                                )
                                            });
                                        if let Some(file) = picked {
                                            let _ = tx.send(file.path().to_path_buf());
                                        }
                                        ctx.request_repaint();
                                    });
                                }
                            });
                            ui.add_space(8.0);
                            ui.label(RichText::new("Title").size(12.0).color(l.text_dim));
                            ui::glass_input(ui, egui::Id::new("edit_title"), &mut title, "", f32::INFINITY, 1, 15.0);
                            ui.add_space(6.0);
                            ui.label(RichText::new("Description").size(12.0).color(l.text_dim));
                            ui::glass_input(ui, egui::Id::new("edit_description"), &mut description, "What is this playlist about?", f32::INFINITY, 4, 14.5);
                            // A field with several lines paints 10 points more than it counts.
                            ui.add_space(10.0 - ui.spacing().item_spacing.y);
                        });
                        let ok = !title.trim().is_empty();
                        let (done, cancel) = ui::two_buttons(ui, "Save".into(), ok, "Cancel");
                        if done {
                            confirm = Some(Dialog::Edit { uuid, title, description, cover, current, remove });
                        } else if !cancel {
                            keep = Some(Dialog::Edit { uuid, title, description, cover, current, remove });
                        }
                    }
                    Dialog::Create { mut text } => {
                        let (done, cancel) = playlist_name_dialog(ui, "New playlist", "Create", &mut text);
                        if done {
                            confirm = Some(Dialog::Create { text });
                        } else if !cancel {
                            keep = Some(Dialog::Create { text });
                        }
                    }
                    Dialog::NewWith { mut text, songs } => {
                        let (done, cancel) = playlist_name_dialog(ui, "New playlist", "Create", &mut text);
                        if done {
                            confirm = Some(Dialog::NewWith { text, songs });
                        } else if !cancel {
                            keep = Some(Dialog::NewWith { text, songs });
                        }
                    }
                    Dialog::SaveQueue { mut text } => {
                        let (done, cancel) = playlist_name_dialog(ui, "Save queue as a playlist", "Save", &mut text);
                        if done {
                            confirm = Some(Dialog::SaveQueue { text });
                        } else if !cancel {
                            keep = Some(Dialog::SaveQueue { text });
                        }
                    }
                    Dialog::Delete { uuid, title } => {
                        ui::above_buttons(ui, |ui| {
                            ui.heading("Delete playlist?");
                            ui.add_space(8.0);
                            ui.label(format!("“{title}” will be deleted permanently."));
                        });
                        ui.add_space(10.0);
                        let (done, cancel) = ui::two_buttons(ui, RichText::new("Delete").color(l.danger), true, "Cancel");
                        if done {
                            confirm = Some(Dialog::Delete { uuid, title });
                        } else if !cancel {
                            keep = Some(Dialog::Delete { uuid, title });
                        }
                    }
                    d @ (Dialog::JamStart { .. } | Dialog::JamJoin { .. } | Dialog::JamName { .. } | Dialog::JamKick { .. }) => {
                        (keep, jam_done) = self.jam_dialog(ui, d);
                    }
                }
            });
        if modal.should_close() {
            keep = None;
        }
        self.dialog = keep;
        if let Some(done) = jam_done {
            self.jam_done(done);
        }
        match confirm {
            Some(Dialog::Edit { uuid, title, description, cover, remove, .. }) => {
                let title = title.trim().to_string();
                let description = description.trim().to_string();
                for pl in &mut self.playlists {
                    if pl.uuid == uuid {
                        pl.title.clone_from(&title);
                        pl.description = Some(description.clone());
                    }
                }
                if let Some(open) = &mut self.open_playlist {
                    if open.uuid == uuid {
                        open.title.clone_from(&title);
                        open.description.clone_from(&description);
                    }
                }
                // TIDAL needs a few seconds to process a new cover: show the
                // chosen image right away, until the real one replaces it
                if let (Some(_), Some(tex)) = (&cover, self.cover_preview.take()) {
                    let key = format!(
                        "https://local-cover.invalid/{uuid}/{}",
                        SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis())
                    );
                    self.insert_texture(&key, tex);
                    for pl in &mut self.playlists {
                        if pl.uuid == uuid {
                            pl.square_image = Some(key.clone());
                            pl.image = Some(key.clone());
                        }
                    }
                    if let Some(open) = &mut self.open_playlist {
                        if open.uuid == uuid {
                            open.cover = Some(key);
                        }
                    }
                    self.toast("Saving… the new cover is processed by TIDAL".into());
                }
                self.cover_preview = None;
                if remove && cover.is_none() {
                    self.toast("Removing the custom cover…".into());
                }
                self.send_change(Cmd::EditPlaylist { uuid, title, description, cover, remove_cover: remove });
            }
            Some(Dialog::Delete { uuid, .. }) => self.delete_playlist(uuid),
            Some(Dialog::Create { text }) => {
                self.send_change(Cmd::CreatePlaylist { title: text.trim().to_string() });
            }
            Some(Dialog::NewWith { text, songs }) => self.create_with(text.trim().to_string(), songs),
            Some(Dialog::SaveQueue { text }) => self.save_queue(text.trim().to_string()),
            // (the jam's dialogs decide through `jam_done`)
            Some(Dialog::JamStart { .. } | Dialog::JamJoin { .. } | Dialog::JamName { .. } | Dialog::JamKick { .. }) | None => {}
        }
    }

    fn delete_playlist(&mut self, uuid: String) {
        self.playlists.retain(|p| p.uuid != uuid);
        self.take_pending(&uuid);
        self.pending.retain(|(_, action)| !matches!(action, PlAction::AddTo(playlist_edit::Into::Existing { uuid: into, .. }) if *into == uuid));
        if self.open_playlist.as_ref().is_some_and(|o| o.uuid == uuid) {
            self.open_playlist = None;
        }
        if self.playing_from.as_deref() == Some(uuid.as_str()) {
            self.playing_from = None;
        }
        self.forget_list(&uuid);
        self.send_change(Cmd::DeletePlaylist { uuid });
    }

    /// Per-card state for the playing indicator and the right-click menu.
    fn card_state<'a>(&'a self, list: &'a Playlist) -> CardState<'a> {
        let uuid = list.uuid.as_str();
        CardState {
            uuid,
            id: egui::Id::new(uuid),
            playlists: &self.playlists,
            playing_here: self.playing_from.as_deref() == Some(uuid),
            playing: self.playing,
            own: self.owns(uuid),
            saved: self.is_saved(list),
            shareable: uuid.starts_with("album:") || uuid.starts_with("artist:"),
            download: (self.downloads.signed_in() && !uuid.starts_with("artist:")).then(|| self.downloads.collection(collection_kind(uuid), uuid).is_some()),
            mix: self.asks_for_mix(uuid),
            bars: self.viz,
        }
    }

    fn open_playlist_from(&mut self, pl: &Playlist) {
        self.show_page();
        let kept = self.downloads.collection(collection_kind(&pl.uuid), &pl.uuid).map(|c| c.tracks.clone());
        // (an empty cache is not to hide what is on the disk)
        let cached = crate::cache::read::<Vec<Track>>(&format!("tracks-{}", pl.uuid))
            .filter(|cached| !cached.is_empty() || kept.is_none())
            .or(kept);
        let same = self.view == View::Playlists
            && self.open_playlist.as_ref().is_some_and(|o| o.uuid == pl.uuid);
        if !same {
            self.push_history();
            self.list_filter.clear();
            self.list_order = self.order_of_list(&pl.uuid);
        }
        self.view = View::Playlists;
        let creator = pl
            .creator
            .as_ref()
            .and_then(|c| c.name.clone())
            .unwrap_or_default();
        self.open_playlist = Some(OpenPlaylist {
            uuid: pl.uuid.clone(),
            title: pl.title.clone(),
            creator,
            creator_id: pl.creator.as_ref().and_then(|c| c.id),
            description: pl.description.clone().unwrap_or_default(),
            cover: pl.cover_url(),
            loading: cached.is_none(),
            tracks: cached.unwrap_or_default().into(),
        });
        // songs that are still to come may be the picked ones
        if !self.open_playlist.as_ref().is_some_and(|open| open.loading) {
            self.selection_follows();
        }
        self.request_collection(&pl.uuid);
    }

    fn open_playlist_view(&mut self, ui: &mut egui::Ui) {
        let Some(open) = self.open_playlist.clone() else {
            return;
        };
        let selects_all = std::mem::take(&mut self.selects_all);
        let sought = self.find_sought(ui, &open);
        // the songs as shown (filtered, sorted): playing starts there and follows that order
        let rows = self.shown_rows.of(&open, &self.list_filter, self.list_order);
        let shown = || rows.iter().filter_map(|&i| open.tracks.get(i).cloned()).collect::<Vec<Track>>();

        ui.horizontal(|ui| {
            if action_button(ui, icons::ARROW_LEFT, "Back", false).clicked() {
                self.go_back();
            }
        });
        ui.add_space(6.0);

        ui.horizontal(|ui| {
            if open.uuid == LIKED_UUID {
                liked_art(ui, 140.0);
            } else {
                cover(ui, &self.textures, open.cover.as_deref(), 140.0);
            }
            ui.add_space(10.0);
            ui.vertical(|ui| {
                ui.add_space(8.0);
                ui.label(ui::display(RichText::new(&open.title).size(self.name_size.unwrap_or(24.0))));
                if !open.creator.is_empty() {
                    ui.label(RichText::new(&open.creator).color(look().text_weak));
                }
                if !open.description.is_empty() {
                    ui.add_space(4.0);
                    ui.scope(|ui| {
                        ui.set_max_width(ui.available_width().min(620.0));
                        ui.add(egui::Label::new(RichText::new(&open.description).color(look().text_dim).size(13.0)).wrap());
                    });
                }
                ui.add_space(6.0);
                let mut count = if rows.len() == open.tracks.len() { format!("{} tracks", open.tracks.len()) } else { format!("{} of {} tracks", rows.len(), open.tracks.len()) };
                if !rows.is_empty() && !open.loading {
                    let seconds = rows.iter().filter_map(|&i| open.tracks.get(i)).map(|track| u64::from(track.duration)).sum();
                    count = format!("{count} · {}", total_length(seconds));
                }
                ui.label(RichText::new(count).color(look().text_weak).size(12.0));
                ui.add_space(8.0);
                ui.horizontal_wrapped(|ui| {
                    if !rows.is_empty() && action_button(ui, icons::PLAY, "Play all", true).clicked() {
                        self.sought = None;
                        self.note_list(&open.as_playlist());
                        self.play_collection_tracks(shown(), Some(open.uuid.clone()));
                    }
                    if !rows.is_empty() && action_button(ui, icons::SHUFFLE, "Shuffle", false).clicked() {
                        self.sought = None;
                        self.note_list(&open.as_playlist());
                        self.shuffle_tracks(shown(), Some(open.uuid.clone()));
                    }
                    if let Some(is_on) = self.asks_for_mix(&open.uuid) {
                        let help = "Songs change like in a DJ set while this list plays: on the beat where the tempo allows it. For that, Oxytide loads a small version of each song (about 3 MB).";
                        if ui::toggle_button(ui, icons::VINYL_RECORD, if is_on { "Mix: on" } else { "Mix: off" }, is_on).on_hover_text(help).clicked() {
                            self.set_mixes(&open.uuid, !is_on);
                        }
                    }
                    let list = open.as_playlist();
                    if let Some(is_saved) = self.is_saved(&list) {
                        if ui::toggle_button(ui, icons::HEART, if is_saved { "Saved" } else { "Save" }, is_saved).clicked() {
                            self.set_saved(list, !is_saved);
                        }
                    }
                    self.collection_download_button(ui, &open);
                    if self.owns(&open.uuid) && action_button(ui, icons::PENCIL_SIMPLE, "Edit details", false).clicked() {
                        self.cover_preview = None;
                        self.dialog = Some(Dialog::Edit {
                            uuid: open.uuid.clone(),
                            title: open.title.clone(),
                            description: open.description.clone(),
                            cover: None,
                            current: open.cover.clone(),
                            remove: false,
                        });
                    }
                });
            });
        });
        ui.add_space(8.0);
        ui.separator();

        if open.loading {
            ui.horizontal(|ui| {
                ui::spinner(ui);
                ui.label("Loading tracks…");
            });
            return;
        }
        if open.tracks.is_empty() {
            ui.label(RichText::new("This playlist is empty.").color(look().text_weak));
            return;
        }

        if let Some(url) = &open.cover {
            self.request_cover(url);
        }
        let has_button_clicked = self.list_toolbar(ui, &open);
        let bar = self.place_bar(ui);
        if rows.is_empty() {
            ui.add_space(8.0);
            ui.label(RichText::new(format!("No songs with \u{201c}{}\u{201d} in them.", self.list_filter.trim())).color(look().text_weak));
            if let Some(act) = bar.and_then(|bar| self.selection_bar(ui, &bar, 0, 0)) {
                self.act_on_selection(act, &rows);
            } else if has_button_clicked {
                self.toggle_selection(ui, ui.cursor().top());
            }
            return;
        }
        let page = ui.clip_rect();
        if let Some(bar) = bar.as_ref().filter(|bar| bar.is_stuck) {
            ui.set_clip_rect(page.with_min_y(bar.bottom()));
        }
        // songs of the user's own playlists can be taken out
        let own = open.uuid != LIKED_UUID && self.owns(&open.uuid);
        let current_id = self.current.as_ref().map(|t| t.id);
        let mut clicked: Option<usize> = None;
        let mut count_picked = 0;
        let mut menu_action: Option<(Track, TrackAction)> = None;
        let mut want = Vec::new();
        let mut nths: HashMap<u64, usize> = HashMap::with_capacity(rows.len());
        let (mut head, mut pitch, mut first_seen, mut with_menu) = (0.0, None, None, None);
        let notes = self.is_mixed(&open.uuid).then(|| self.mixing.notes(&self.list_key(&open.uuid)));
        let editable = notes.as_ref().filter(|_| self.edits_transitions(&open.uuid));
        let focused = editable.and_then(|_| between_rows::focused(ui));
        let mut above: Option<between_rows::Row> = None;
        let can_move = self.can_move_songs(&open);
        let dragged = self.follow_song_drag(ui.ctx(), &open, can_move);
        let press = Press::new(ui).filter(|_| can_move);
        let mut pressed = None;
        let mut first_row = egui::Rect::NOTHING;
        for (pos, &i) in rows.iter().enumerate() {
            let Some(track) = open.tracks.get(i) else { continue };
            let is_current = current_id == Some(track.id);
            let nth = nths.entry(track.id).or_default();
            *nth += 1;
            let next = editable.and_then(|_| open.tracks.get(*rows.get(pos + 1)?)).filter(|next| next.id != track.id);
            let is_picked = self.selection.as_ref().map(|selection| selection.has(&selection::RowKey::of(track, *nth)));
            count_picked += usize::from(is_picked == Some(true));
            let ctx = TrackCtx { is_picked, playing_list: None, liked: &self.liked_ids, playlists: &self.playlists, playing: self.playing, bars: self.viz, downloads: &self.downloads, offline: self.offline, lrclib_off: self.cfg.songs_without_lrclib(), lrclib_shown: self.song_of_lrclib(), remove_at: own.then_some(i), can_move: can_move && track.item_id.is_some(), last: open.tracks.len() - 1, drags: dragged.is_some(), list: Some(&open.uuid), in_queue: None, nth: Some(*nth), next, notes: notes.as_deref(), rows: self.rows };
            let opacity = (dragged == Some(pos)).then(|| ui.opacity());
            if opacity.is_some() {
                ui.multiply_opacity(pieces::FADED);
            }
            let resp = track_row(ui, &self.textures, pos + 1, track, is_current, &mut want, &ctx, &mut menu_action);
            if let Some(opacity) = opacity {
                ui.set_opacity(opacity);
            }
            if ctx.can_move && press.as_ref().is_some_and(|press| lifts_row(ui, press, &resp)) {
                pressed = Some(pos);
            }
            if sought == Some(i) {
                Self::scroll_to_sought(ui, resp.rect);
            }
            let row = between_rows::Row { song: track, nth: *nth, rect: resp.rect };
            if let Some((notes, above)) = editable.zip(above.replace(row)).filter(|(_, above)| is_picked.is_none() && dragged.is_none() && above.song.id != track.id) {
                let own = notes.own.get(&(above.song.id, track.id)).map(|own| self.mixing.uses(own, above.song, track));
                if between_rows::transition_button(ui, self.rows, &above, &row, own, focused) {
                    menu_action = Some((above.song.clone(), TrackAction::EditTransition { next: Box::new(track.clone()) }));
                }
            }
            match pos {
                0 => (head, first_row) = (resp.rect.top(), resp.rect),
                1 => pitch = Some(resp.rect.top() - head),
                _ => {}
            }
            if first_seen.is_none() && resp.rect.bottom() > ui.clip_rect().top() {
                first_seen = Some(pos);
            }
            if resp.context_menu_opened() {
                with_menu = Some(pos);
            }
            if resp.clicked() {
                clicked = Some(pos);
            }
        }
        // What stays in place when the songs change: the row of an open menu, or else the first one in view. A
        // list read from its start shows what is added there.
        let kept = with_menu.or_else(|| first_seen.filter(|_| head < ui.clip_rect().top()));
        self.refresh.seen = pitch.zip(kept).map(|(pitch, row)| refresh::Seen { uuid: open.uuid.clone(), row, pitch, offset: 0.0 });
        self.request_all(want);
        if let Some(place) = pressed {
            self.press_song(ui.ctx(), &open, place);
        } else if let Some(pitch) = pitch {
            let list = first_row.with_max_y(first_row.bottom() + (rows.len() - 1) as f32 * pitch);
            self.show_song_drag(ui, pieces::RowPlaces { list, height: first_row.height(), gap: pitch - first_row.height(), count: rows.len() });
        }
        ui.set_clip_rect(page);
        if clicked.is_some() {
            self.sought = None;
        }
        let act = bar.and_then(|bar| self.selection_bar(ui, &bar, rows.len(), count_picked));
        let modifiers = ui.input(|input| input.modifiers);
        if let Some(act) = act {
            self.act_on_selection(act, &rows);
        } else if let Some((track, action)) = menu_action {
            self.apply_track_action(track, action);
        } else if has_button_clicked {
            self.toggle_selection(ui, head);
        } else if selects_all {
            self.select_all(ui, &rows, head);
        } else if let Some(row) = clicked.filter(|_| self.is_selecting() || modifiers.shift || modifiers.command) {
            self.select_row(ui, &rows, head, row, modifiers.shift);
        } else if let Some(row) = clicked {
            self.note_list(&open.as_playlist());
            self.play_tracks(shown(), row, Some(open.uuid.clone()));
        }
    }

    /// Above the songs of a playlist or album: a field that keeps only the songs with its words,
    /// and the order they are shown in. The answer is whether "Select" was clicked.
    fn list_toolbar(&mut self, ui: &mut egui::Ui, open: &OpenPlaylist) -> bool {
        let (mut is_clicked, mut has_room) = (false, true);
        let mut buttons = |ui: &mut egui::Ui, app: &mut Self| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                app.sort_button(ui, open);
                is_clicked = ui::toggle_button_with_id(ui, egui::Id::new(("list_toolbar", "Select")), icons::CHECK_SQUARE, "Select", app.is_selecting()).clicked();
            });
        };
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            let hint = format!("{}  Filter songs", icons::MAGNIFYING_GLASS);
            // the button that clears the field has its room before it is there
            let clear = egui::WidgetText::from(RichText::new(icons::X).size(15.0).color(look().text_dim)).into_galley(ui, None, f32::INFINITY, egui::TextStyle::Button);
            let gap = ui.spacing().item_spacing.x;
            let room = ui.available_width() - clear.size().x - gap;
            let [sort, select] = [(icons::SORT_ASCENDING, self.list_order.label()), (icons::CHECK_SQUARE, "Select".into())].map(|(icon, label)| ui::action_button_size(ui, icon, &label).x);
            let beside = room - sort - select - 2.0 * gap;
            has_room = beside >= 80.0;
            let width = if has_room { beside } else { room };
            ui::glass_input(ui, egui::Id::new("list_filter"), &mut self.list_filter, &hint, width.clamp(80.0, 280.0), 1, 14.0);
            if !self.list_filter.is_empty() {
                let clear = ui.add(egui::Button::new(clear).frame(false));
                pointer_on_hover(&clear);
                if clear.on_hover_text("Show all songs").clicked() {
                    self.list_filter.clear();
                }
            }
            if has_room {
                buttons(ui, self);
            }
        });
        if has_room {
            // As many as the second line takes, or the ids of the rows would change with it.
            ui.skip_ahead_auto_ids(1);
        } else {
            ui.horizontal(|ui| buttons(ui, self));
        }
        ui.add_space(6.0);
        is_clicked
    }

    /// Download a whole album or playlist, show how far that is, or let it go.
    fn collection_download_button(&mut self, ui: &mut egui::Ui, open: &OpenPlaylist) {
        if !self.downloads.signed_in() || open.uuid.starts_with("artist:") {
            return;
        }
        let kind = collection_kind(&open.uuid);
        match self.downloads.progress(kind, &open.uuid) {
            Some((saved, total)) => {
                let (icon, label) = if saved >= total { (icons::CHECK_CIRCLE, "Downloaded".to_string()) } else { (icons::DOWNLOAD_SIMPLE, format!("Downloading {saved}/{total}")) };
                if action_button(ui, icon, &label, false).on_hover_text("Click to remove the download").clicked() {
                    self.forget_collection(&open.uuid);
                }
                if saved < total {
                    ui::repaint_in(ui.ctx(), Duration::from_millis(500));
                }
            }
            None => {
                if !open.loading && !open.tracks.is_empty() && action_button(ui, icons::DOWNLOAD_SIMPLE, "Download", false).clicked() {
                    self.keep_collection(&open.uuid, &open.title, open.cover.clone(), open.tracks.to_vec());
                }
            }
        }
    }

    // ----------------------------------------------------------- view: rewind

    /// It is December and this year's Rewind has not been opened yet.
    fn rewind_waiting(&self) -> bool {
        let (year, month) = (self.today)();
        month == 12 && self.user.is_some() && self.cfg.rewind_seen != year
    }

    fn open_rewind(&mut self, year: Option<i32>) {
        self.show_page();
        if self.view != View::Rewind {
            self.push_history();
        }
        let (now, month) = (self.today)();
        if month == 12 && self.cfg.rewind_seen != now {
            self.cfg.rewind_seen = now;
            self.touch();
        }
        self.view = View::Rewind;
        self.open_playlist = None;
        let wanted = year.unwrap_or(now);
        if self.rewind.as_ref().is_none_or(|r| r.year != wanted) {
            // what was loaded before shows at once, also offline
            if let Some(cached) = crate::cache::read::<crate::model::Rewind>(&format!("rewind-{wanted}")) {
                self.rewind = Some(cached);
                self.rewind_month = None;
                self.rewind_since = Instant::now();
            }
        }
        self.rewind_loading = true;
        self.net.send(Cmd::LoadRewind { year });
    }

    fn rewind_view(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            if action_button(ui, icons::ARROW_LEFT, "Back", false).clicked() {
                self.go_back();
            }
        });
        ui.add_space(6.0);
        let Some(rewind) = self.rewind.clone() else {
            ui.horizontal(|ui| {
                if self.rewind_loading {
                    ui::spinner(ui);
                    ui.label("Loading your listening activity…");
                } else {
                    ui.label(RichText::new("No listening activity yet.").color(look().text_dim));
                }
            });
            return;
        };
        let mut pick_year = None;
        let mut year_pill = |ui: &mut egui::Ui, y: i32| {
            if pill(ui, &y.to_string(), y == rewind.year, 58.0).clicked() && y != rewind.year {
                pick_year = Some(y);
            }
        };
        let size = self.name_size.unwrap_or(26.0);
        let name = format!("Your {} in music", rewind.year);
        let years_below = self.page_adapts() && {
            let name = ui.painter().layout_no_wrap(name.clone(), egui::FontId::new(size, ui::display_family()), look().text);
            name.size().x + rewind.years.len() as f32 * 66.0 + 40.0 > ui.available_width()
        };
        let name = ui::display(RichText::new(name).size(size));
        if years_below {
            ui.label(name);
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                for y in &rewind.years {
                    year_pill(ui, *y);
                }
                if self.rewind_loading {
                    ui::spinner(ui);
                }
            });
        } else {
            ui.horizontal(|ui| {
                ui.label(name);
                if self.rewind_loading {
                    ui::spinner(ui);
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    for y in rewind.years.iter().rev() {
                        year_pill(ui, *y);
                    }
                });
            });
        }
        if let Some(y) = pick_year {
            self.open_rewind(Some(y));
            return;
        }
        ui.add_space(14.0);

        // the parts come in one after the other
        let age = self.rewind_since.elapsed().as_secs_f32();
        let grow = |i: f32| ((age - i * 0.25) / 0.45).clamp(0.0, 1.0);
        // a picture that is half there would be a dark square in the flood
        let is_flooded = look().is_flooded;
        let appear = |i: f32| if is_flooded { grow(i).ceil() } else { grow(i) };
        if age < 3.5 {
            ui::repaint_in(ui.ctx(), Duration::ZERO);
        }
        let top = rewind.top_artists();
        let total = rewind.streams();
        let mut open_artist: Option<Artist> = None;
        let mut want = Vec::new();

        // 1. how much
        ui.scope(|ui| {
            ui.multiply_opacity(appear(0.0));
            let shown = (total as f64 * f64::from(1.0 - (1.0 - (age / 1.4).min(1.0)).powi(3))).round() as u64;
            ui.label(ui::display(RichText::new(group_thousands(shown)).size(64.0).color(look().accent)));
            ui.label(RichText::new(format!("streams in {}", rewind.year)).size(16.0).color(look().text_dim));
        });
        ui.add_space(20.0);

        // 2. the artist of the year
        if let Some((artist, n)) = top.first() {
            ui.scope(|ui| {
                ui.multiply_opacity(appear(1.0));
                ui.horizontal(|ui| {
                    let url = artist.picture_url(320);
                    let (rect, resp) = ui.allocate_exact_size(egui::vec2(150.0, 150.0), egui::Sense::click());
                    paint_cover_r(ui, &self.textures, url.as_deref(), rect, look().disc(75.0));
                    pointer_on_hover(&resp);
                    if resp.clicked() {
                        open_artist = Some(artist.clone());
                    }
                    if let Some(u) = url {
                        want.push(u);
                    }
                    ui.add_space(18.0);
                    ui.vertical(|ui| {
                        ui.add_space(34.0);
                        ui.label(RichText::new("Your top artist").size(13.0).color(look().text_dim));
                        ui.label(ui::display(RichText::new(&artist.name).size(30.0)));
                        ui.label(RichText::new(format!("{} streams", group_thousands(*n))).size(14.0).color(look().accent));
                    });
                });
            });
            ui.add_space(20.0);
        }

        // 3. the next ones
        if top.len() > 1 {
            ui.scope(|ui| {
                ui.multiply_opacity(appear(2.0));
                section_title(ui, "Top artists");
                for (i, (artist, n)) in top.iter().take(5).enumerate() {
                    if let Some(a) = rewind_artist_row(ui, &self.textures, i + 1, artist, *n, &mut want) {
                        open_artist = Some(a);
                    }
                }
            });
            ui.add_space(20.0);
        }

        // 4. TIDAL's playlists of the year's and the months' most played songs
        let mut act: Option<(Playlist, PlAction)> = None;
        if !rewind.playlists.is_empty() {
            ui.scope(|ui| {
                ui.multiply_opacity(appear(3.0));
                section_title(ui, "Your most played songs");
                ui.horizontal_wrapped(|ui| {
                    for pl in &rewind.playlists {
                        let url = pl.cover_url();
                        let sub = pl.description.clone().unwrap_or_default();
                        let st = self.card_state(pl);
                        if let Some(a) = media_card(ui, &self.textures, url.as_deref(), false, false, &pl.title, &sub, &st) {
                            act = Some((pl.clone(), a));
                        }
                        want.extend(url);
                    }
                });
            });
            ui.add_space(20.0);
        }

        // 5. the months
        ui.scope(|ui| {
            ui.multiply_opacity(appear(4.0));
            section_title(ui, "Month by month");
            if let Some(m) = month_bars(ui, &rewind, self.rewind_month, grow(4.0)) {
                self.rewind_month = if self.rewind_month == Some(m) { None } else { Some(m) };
            }
            if let Some(month) = self.rewind_month.and_then(|m| rewind.months.iter().find(|x| x.month == m)) {
                ui.add_space(10.0);
                ui.label(ui::strong(RichText::new(format!("{} · {} streams", month.title, group_thousands(month.streams))).size(15.0)));
                for (i, (artist, n)) in month.artists.iter().take(10).enumerate() {
                    if let Some(a) = rewind_artist_row(ui, &self.textures, i + 1, artist, *n, &mut want) {
                        open_artist = Some(a);
                    }
                }
            }
        });
        ui.add_space(16.0);
        ui.label(
            RichText::new("Counted by TIDAL (My Activity). TIDAL does not give apps your genres or minutes, so they are not shown here.")
                .size(12.0)
                .color(look().text_dim),
        );
        self.request_all(want);
        if let Some(artist) = open_artist {
            self.open_artist(artist.id, Some(artist));
        }
        if let Some((pl, action)) = act {
            self.apply_pl_action(pl, action);
        }
    }

    // ----------------------------------------------------------- view: import

    fn import_view(&mut self, ui: &mut egui::Ui) {
        let l = look();
        let Some(mut st) = self.import.take() else { return };
        if action_button(ui, icons::ARROW_LEFT, "Back", false).clicked() {
            self.go_back();
            return;
        }
        ui.add_space(10.0);
        if !st.loaded {
            self.import = Some(st);
            ui.horizontal(|ui| {
                ui::spinner(ui);
                ui.label(RichText::new("Reading Spotify playlist…").color(l.text_dim));
            });
            return;
        }

        let total = st.items.len();
        let done = st.items.iter().filter(|i| i.checked).count();
        let found = st.items.iter().filter(|i| i.found.is_some()).count();
        let unsure = st.items.iter().filter(|i| i.found.is_some() && !i.sure).count();
        let missing = done - st.items.iter().filter(|i| i.checked && i.found.is_some()).count();
        let selected = st.items.iter().filter(|i| i.selected).count();

        let mut want = Vec::new();
        if let Some(url) = &st.cover {
            self.request_cover(url);
        }
        let mut create = false;
        ui.horizontal(|ui| {
            let (rect, _) = ui.allocate_exact_size(egui::vec2(130.0, 130.0), egui::Sense::hover());
            paint_cover_r(ui, &self.textures, st.cover.as_deref(), rect, l.round(10.0));
            ui.add_space(14.0);
            ui.vertical(|ui| {
                ui.add_space(4.0);
                ui.label(ui::strong(RichText::new("IMPORT SPOTIFY PLAYLIST").size(11.5).color(l.accent)));
                ui.add_space(2.0);
                let width = self.up_to(ui, 380.0, 0.0);
                ui::glass_input(ui, egui::Id::new("import_title"), &mut st.title, "", width, 1, 21.0);
                ui.add_space(4.0);
                if done < total {
                    ui.add(
                        ui::progress(done as f32 / total.max(1) as f32)
                            .desired_width(width)
                            .fill(l.accent),
                    );
                    ui.label(
                        RichText::new(format!("{done} / {total} tracks matched"))
                            .size(12.5)
                            .color(l.text_dim),
                    );
                } else {
                    ui.label(
                        RichText::new(format!(
                            "{found} of {total} matched · {unsure} unsure · {missing} not found"
                        ))
                        .color(l.text_dim),
                    );
                }
                ui.add_space(6.0);
                side_by_side(ui, self.page_adapts(), |ui| {
                    let ready = done == total && selected > 0 && !st.title.trim().is_empty();
                    ui.add_enabled_ui(ready, |ui| {
                        if action_button(ui, icons::PLUS, &format!("Create as TIDAL playlist ({selected})"), true)
                            .clicked()
                        {
                            create = true;
                        }
                    });
                    if unsure > 0
                        && action_button(ui, icons::X, "Deselect uncertain", false).clicked()
                    {
                        for item in st.items.iter_mut().filter(|i| !i.sure) {
                            item.selected = false;
                        }
                    }
                });
            });
        });
        if total >= 100 {
            ui.add_space(6.0);
            let note = "Spotify returns at most 100 tracks – the playlist may be longer.";
            let note = if l.is_flooded { format!("{}  {note}", icons::WARNING) } else { note.to_owned() };
            ui.label(RichText::new(note).size(12.5).color(l.warn));
        }
        ui.add_space(8.0);
        ui.separator();
        ui.add_space(4.0);

        for item in &mut st.items {
            if import_row(ui, &self.textures, item, &mut want) {
                item.selected = !item.selected;
            }
        }
        self.request_all(want);

        if create {
            let songs = st
                .items
                .iter()
                .filter(|i| i.selected)
                .filter_map(|i| i.found.as_ref().map(Song::from))
                .collect();
            self.send_change(Cmd::ImportCreate { title: st.title.trim().to_string(), songs });
            self.toast("Creating playlist…".into());
            self.go_home();
            return;
        }
        self.import = Some(st);
    }

    // ------------------------------------------------------------ view: artist

    fn artist_view(&mut self, ui: &mut egui::Ui) {
        let Some(page) = self.current_artist.and_then(|id| self.artist_pages.get(&id)).cloned() else {
            return;
        };
        let artist = &page.artist;

        if action_button(ui, icons::ARROW_LEFT, "Back", false).clicked() {
            self.go_back();
        }
        ui.add_space(10.0);

        // header
        let pic = artist.picture_url(320);
        if let Some(url) = &pic {
            self.request_cover(url);
        }
        let (mut play_top, mut shuffle_top) = (false, false);
        let mut share = false;
        let list = artist.as_list();
        let is_followed = self.is_saved(&list) == Some(true);
        let mut is_follow_clicked = false;
        ui.horizontal(|ui| {
            let (rect, _) = ui.allocate_exact_size(egui::vec2(150.0, 150.0), egui::Sense::hover());
            paint_cover_r(ui, &self.textures, pic.as_deref(), rect, look().disc(75.0));
            ui.add_space(14.0);
            ui.vertical(|ui| {
                ui.add_space(26.0);
                ui.label(ui::strong(RichText::new("ARTIST").size(11.5).color(look().accent)));
                ui.label(ui::display(RichText::new(&artist.name).size(self.name_size.unwrap_or(34.0))));
                ui.add_space(8.0);
                ui.horizontal_wrapped(|ui| {
                    if !page.top_tracks.is_empty()
                        && action_button(ui, icons::PLAY, "Play", true).clicked()
                    {
                        play_top = true;
                    }
                    if !page.top_tracks.is_empty() && action_button(ui, icons::SHUFFLE, "Shuffle", false).clicked() {
                        shuffle_top = true;
                    }
                    // the songs come after the page, and the button must stay the same one
                    let follow = egui::Id::new(("follow", artist.id));
                    is_follow_clicked = ui::toggle_button_with_id(ui, follow, icons::HEART, if is_followed { "Following" } else { "Follow" }, is_followed).clicked();
                    if action_button(ui, icons::SHARE_NETWORK, "Share", false).clicked() {
                        share = true;
                    }
                });
            });
        });
        ui.add_space(10.0);

        if page.top_tracks.is_empty() && !page.done {
            ui.horizontal(|ui| {
                ui::spinner(ui);
                ui.label(RichText::new("Loading…").color(look().text_dim));
            });
        }

        let mut want = Vec::new();
        let mut play: Option<usize> = None;
        let mut menu_action: Option<(Track, TrackAction)> = None;
        let mut act: Option<(Playlist, PlAction)> = None;
        let current_id = self.current.as_ref().map(|t| t.id);

        if !page.top_tracks.is_empty() {
            section_title(ui, "Popular tracks");
            let limit = if self.artist_all_tracks { page.top_tracks.len() } else { 5 };
            for (i, track) in page.top_tracks.iter().take(limit).enumerate() {
                let ctx = TrackCtx { is_picked: None, playing_list: None, liked: &self.liked_ids, playlists: &self.playlists, playing: self.playing, bars: self.viz, downloads: &self.downloads, offline: self.offline, lrclib_off: self.cfg.songs_without_lrclib(), lrclib_shown: self.song_of_lrclib(), remove_at: None, can_move: false, last: 0, drags: false, list: None, in_queue: None, nth: None, next: None, notes: None, rows: self.rows };
                let resp = track_row(
                    ui,
                    &self.textures,
                    i + 1,
                    track,
                    current_id == Some(track.id),
                    &mut want,
                    &ctx,
                    &mut menu_action,
                );
                if resp.clicked() {
                    play = Some(i);
                }
            }
            if page.top_tracks.len() > 5 {
                ui.add_space(4.0);
                let (icon, label) = if self.artist_all_tracks {
                    (icons::CARET_RIGHT, "Show less")
                } else {
                    (icons::CARET_RIGHT, "Show all")
                };
                if action_button(ui, icon, label, false).clicked() {
                    self.artist_all_tracks = !self.artist_all_tracks;
                }
            }
        }

        for (title, list) in [
            ("Albums", &page.albums),
            ("EPs", &page.eps),
            ("Singles", &page.singles),
            ("Compilations", &page.compilations),
        ] {
            if list.is_empty() {
                continue;
            }
            section_title(ui, title);
            ui.horizontal_wrapped(|ui| {
                for album in list {
                    let url = album.cover_url(320);
                    let sub = match album.year() {
                        Some(year) => format!("{year} · {}", album_kind(album)),
                        None => album_kind(album).to_string(),
                    };
                    let pl = album.as_playlist();
                    let st = self.card_state(&pl);
                    if let Some(a) = media_card(ui, &self.textures, url.as_deref(), false, false, &album.title, &sub, &st) {
                        act = Some((pl, a));
                    }
                    if let Some(u) = url {
                        want.push(u);
                    }
                }
            });
        }

        if page.done
            && page.top_tracks.is_empty()
            && page.albums.is_empty()
            && page.eps.is_empty()
            && page.singles.is_empty()
            && page.compilations.is_empty()
        {
            ui.label(RichText::new("No releases found.").color(look().text_dim));
        }

        self.request_all(want);
        if play_top || shuffle_top || play.is_some() {
            self.note_list(&Playlist { uuid: format!("artist:{}", artist.id), title: artist.name.clone(), ..Default::default() });
        }
        if play_top {
            self.play_collection_tracks(page.top_tracks.clone(), Some(format!("artist:{}", artist.id)));
        }
        if shuffle_top {
            self.shuffle_tracks(page.top_tracks.clone(), Some(format!("artist:{}", artist.id)));
        }
        if share {
            self.share_url(format!("https://tidal.com/artist/{}", artist.id), ShareTarget::All);
        }
        if is_follow_clicked {
            self.set_saved(list, !is_followed);
        }
        if let Some((track, action)) = menu_action {
            self.apply_track_action(track, action);
        } else if let Some(index) = play {
            self.play_tracks(page.top_tracks.clone(), index, Some(format!("artist:{}", artist.id)));
        }
        if let Some((pl, action)) = act {
            self.apply_pl_action(pl, action);
        }
    }

    fn request_all(&mut self, urls: Vec<String>) {
        for url in urls {
            self.request_cover(&url);
        }
    }

    // ------------------------------------------------------------ view: login

    /// The sign-in screen: the whole window, drifting colour clouds, and a little in the middle.
    fn login_view(&mut self, ui: &mut egui::Ui, area: egui::Rect) {
        use crate::login;
        let ctx = ui.ctx().clone();
        let time = ctx.input(|i| i.time) as f32;
        ui.painter().rect_filled(area, 0.0, look().background);
        login::backdrop(&ui.painter().with_clip_rect(area), area, time);
        ui::repaint_in(&ctx, Duration::from_millis(33));

        let rise = ctx.animate_bool_with_time(egui::Id::new("login-in"), true, 0.7);
        let column = egui::Rect::from_center_size(
            area.center() + egui::vec2(0.0, (1.0 - rise) * 16.0 - 10.0),
            egui::vec2(360.0_f32.min(area.width() - 32.0), 330.0),
        );
        let mut inner = ui.new_child(
            egui::UiBuilder::new().max_rect(column).layout(egui::Layout::top_down(egui::Align::Center)),
        );
        let ui = &mut inner;
        ui.set_opacity(rise);
        if let Some(logo) = login::logo(&ctx) {
            let (rect, _) = ui.allocate_exact_size(egui::vec2(84.0, 84.0), egui::Sense::hover());
            ui.painter().image(
                logo.id(),
                rect,
                egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                Color32::WHITE,
            );
        }
        ui.add_space(14.0);
        login::title(ui, "Oxytide", 38.0);
        ui.add_space(4.0);
        login::title(ui, "A fast, native TIDAL client", 15.5);
        ui.add_space(34.0);

        if let Some(code) = &self.device_code {
            login::code_tiles(ui, &code.user_code);
            ui.add_space(22.0);
            let url = code.uri_complete.clone().unwrap_or_else(|| code.uri.clone());
            ui.horizontal(|ui| {
                let w = 230.0 + 12.0 + 76.0;
                ui.add_space(((ui.available_width() - w) / 2.0).max(0.0));
                if login::primary_button(ui, "Open in browser", true).clicked() {
                    open_url(&url);
                }
                ui.add_space(4.0);
                if login::secondary_button(ui, "Copy").clicked() {
                    ui.ctx().copy_text(code.user_code.clone());
                    self.toast = Some(("Code copied".to_string(), Instant::now()));
                }
            });
            ui.add_space(14.0);
            if login::address(ui, &url).clicked() {
                open_url(&url);
            }
            ui.add_space(14.0);
            ui.horizontal(|ui| {
                let w = 200.0;
                ui.add_space(((ui.available_width() - w) / 2.0).max(0.0));
                ui::spinner(ui);
                ui.label(login::hint("Waiting for you to confirm…"));
            });
        } else {
            if login::primary_button(ui, "Sign in with TIDAL", !self.login_busy).clicked() {
                self.login_busy = true;
                self.net.send(Cmd::Login);
            }
            ui.add_space(18.0);
            if self.login_busy {
                ui.horizontal(|ui| {
                    let w = 170.0;
                    ui.add_space(((ui.available_width() - w) / 2.0).max(0.0));
                    ui::spinner(ui);
                    ui.label(login::hint("Preparing connection…"));
                });
            }
        }
    }

    // ------------------------------------------------------------------ shell

    /// The small notification at the bottom: a quiet glass pill with a small icon and the text.
    /// It slides up a little as it fades in and fades out again.
    /// A small note at the top while there is no connection.
    fn offline_pill(&self, ctx: &egui::Context) {
        let l = look();
        if !self.offline {
            return;
        }
        // beside the settings button, on the side with the room for it
        let button = self.settings_place(ctx);
        let (pos, side) = if self.rects.settings_is_a_word {
            (egui::pos2(button.left(), ctx.screen_rect().top() + 2.0), egui::Align2::LEFT_TOP)
        } else if button.center().x > ctx.screen_rect().center().x {
            (button.left_center() - egui::vec2(14.0, 0.0), egui::Align2::RIGHT_CENTER)
        } else {
            (button.right_center() + egui::vec2(14.0, 0.0), egui::Align2::LEFT_CENTER)
        };
        egui::Area::new(egui::Id::new("offline_pill"))
            .pivot(side)
            .fixed_pos(pos)
            .interactable(false)
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                let text = "Offline · downloads play";
                let galley = ui.painter().layout_no_wrap(text.into(), egui::FontId::proportional(12.5), l.text_dim);
                let size = egui::vec2(galley.size().x + 44.0, 26.0);
                let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
                let p = ui.painter();
                let round = l.pill(size.y);
                let is_opaque = l.duo.is_some() || self.rects.own_grounds.iter().any(|ground| ground.intersects(rect));
                p.rect_filled(rect, round, color::with_alpha(l.panel_solid, if is_opaque { 255 } else { 220 }));
                p.rect_stroke(rect, round, l.outline(), egui::StrokeKind::Inside);
                ui::paint_icon(p, egui::pos2(rect.left() + 17.0, rect.center().y), icons::WIFI_SLASH, 14.0, l.text_dim, egui::FontFamily::Proportional);
                p.galley(egui::pos2(rect.left() + 32.0, rect.center().y - galley.size().y / 2.0), galley, l.text_dim);
            });
    }

    fn status_toast(&mut self, ctx: &egui::Context) {
        let l = look();
        if matches!(self.toast_undoes, Some(Undo::Queue(step)) if self.queue_steps.newest() != Some(step)) {
            (self.toast, self.toast_undoes) = (None, None);
        }
        let Some((message, at)) = &self.toast else {
            return;
        };
        let age = at.elapsed().as_secs_f32();
        let life = toast_life(message, self.toast_undoes.is_some());
        if age > life {
            // `tell_new_look` had the sight of the frame before
            if message == NEW_LOOK && self.sight != Sight::Hidden {
                self.cfg.flood_noted = true;
                self.touch();
            }
            (self.toast, self.toast_undoes) = (None, None);
            return;
        }
        let smooth = |x: f32| {
            let t = x.clamp(0.0, 1.0);
            t * t * (3.0 - 2.0 * t)
        };
        let appear = smooth(age / TOAST_COMES);
        let goes_in = life - TOAST_GOES - age;
        let alpha = appear * (1.0 - smooth(-goes_in / TOAST_GOES));
        let (icon, tone) = toast_kind(message);
        let fade = |c: Color32, a: f32| color::with_alpha(c, (a * alpha).clamp(0.0, 255.0) as u8);
        // clear of the player where that lies at the lower edge, as it does in Glass
        let screen = ctx.screen_rect();
        let gap = l.gap.max(8.0);
        let lift = match self.rects.controls {
            None => 88.0 + gap * 3.0,
            Some(player) if player.bottom() > screen.bottom() - gap * 3.0 - 40.0 && player.height() < screen.height() / 2.0 => {
                screen.bottom() - player.top() + gap * 2.0
            }
            Some(_) => gap * 3.0,
        };
        // Painted without an area: egui gives a click on an area to nothing below it, even if it is not `interactable`.
        // The order keeps it above the settings and dialogs, which a click brings to the front.
        let p = ctx.layer_painter(egui::LayerId::new(egui::Order::Tooltip, egui::Id::new("toast")));
        let font = egui::FontId::proportional(13.5);
        let row = ctx.fonts(|fonts| fonts.row_height(&font));
        let undo = self.toast_undoes.map(|step| (step, p.layout_no_wrap("Undo".into(), font.clone(), Color32::PLACEHOLDER)));
        let button = undo.as_ref().map_or(egui::Vec2::ZERO, |(_, label)| label.size() + egui::vec2(24.0, 10.0));
        let beside = if undo.is_some() { 58.0 + button.x } else { 58.0 };
        let mut text = egui::text::LayoutJob::simple(message.clone(), font, fade(l.text, 255.0), (screen.width() - 82.0 - beside).clamp(160.0, 440.0));
        text.wrap.max_rows = ((screen.height() * 0.4 / row) as usize).clamp(1, 8);
        let galley = p.layout_job(text);
        let size = egui::vec2(galley.size().x + beside, galley.size().y.max(18.0) + 20.0);
        let corner = egui::Align2::CENTER_BOTTOM.align_size_within_rect(size, screen).min + egui::vec2(0.0, -lift + (1.0 - appear) * 10.0);
        let rect = egui::emath::GuiRounding::round_ui(egui::Rect::from_min_size(corner.max(screen.min), size));
        let round = l.round(14.0);
        let ground = fade(l.panel_solid, if l.duo.is_some() { 255.0 } else { 240.0 });
        p.rect_filled(rect, round, ground);
        let edge = if l.border > 0.0 {
            egui::Stroke::new(l.border, fade(l.text, 26.0))
        } else {
            // the box has the colour of the ground; the edge keeps its own opacity and only fades
            egui::Stroke::new(1.5_f32, l.menu_edge.gamma_multiply(alpha))
        };
        p.rect_stroke(rect, round, edge, egui::StrokeKind::Inside);
        ui::paint_icon(&p, egui::pos2(rect.left() + 22.0, rect.center().y), icon, 16.0, fade(tone, 255.0), egui::FontFamily::Proportional);
        p.galley(egui::pos2(rect.left() + 40.0, rect.center().y - galley.size().y / 2.0), galley, fade(l.text, 255.0));
        if let Some((step, label)) = undo {
            let place = egui::Align2::RIGHT_CENTER.align_size_within_rect(button, rect.shrink2(egui::vec2(6.0, 0.0)));
            // The whole message takes clicks, so that nobody who just misses the button starts a song. Without the
            // sense for drags egui would give those to what is below.
            let resp = egui::Area::new(egui::Id::new("undo in a message"))
                .fixed_pos(rect.min)
                .constrain(false)
                .interactable(false)
                .order(egui::Order::Tooltip)
                .show(ctx, |ui| {
                    ui.allocate_rect(rect, egui::Sense::CLICK | egui::Sense::DRAG);
                    ui.interact(place, egui::Id::new(("undo", step)), egui::Sense::click_and_drag())
                })
                .inner;
            resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Undo"));
            pointer_on_hover(&resp);
            let fill = if resp.hovered() { l.card_hover } else { l.card };
            let ink = l.ink(l.accent, l.panel_solid.blend(fill));
            p.rect_filled(place, l.round(9.0), fill.gamma_multiply(alpha));
            if resp.has_focus() {
                p.rect_stroke(place, l.round(9.0), egui::Stroke::new(2.0_f32, l.accent.gamma_multiply(alpha)), egui::StrokeKind::Inside);
            }
            p.galley_with_override_text_color(place.center() - label.size() / 2.0, label, fade(ink, 255.0));
            if resp.clicked() {
                self.undo();
                return ui::repaint_in(ctx, Duration::ZERO);
            }
        }
        let stands_for = if age < TOAST_COMES { 0.0 } else { goes_in.max(0.0) };
        ui::repaint_in(ctx, Duration::from_secs_f32(stands_for));
    }
}

/// How long a message is there, and how long it takes to come and to go (s).
const TOAST_LIFE: f32 = 3.6;
const TOAST_COMES: f32 = 0.25;
const TOAST_GOES: f32 = 0.4;
const WAITING: &str = "Waiting for the connection…";
pub(crate) const NEW_LOOK: &str = "New look: Flood. The one from before, Glass, is in Settings → Appearance → Theme.";
/// Two sentences with a path to remember take longer than other messages.
const NOTE_LIFE: f32 = 12.0;
const UNDO_LIFE: f32 = 8.0;

fn toast_life(message: &str, has_undo: bool) -> f32 {
    match message {
        _ if has_undo => UNDO_LIFE,
        NEW_LOOK => NOTE_LIFE,
        _ => TOAST_LIFE,
    }
}

/// Icon and colour of a notification, judged by what it says.
fn toast_kind(message: &str) -> (&'static str, Color32) {
    let m = message.to_lowercase();
    if ["can't", "cannot", "could not", "couldn't", "failed", "error", "please sign in", "not available", "unable", ".toml, line ", ".toml: "]
        .iter()
        .any(|w| m.contains(w))
    {
        (icons::WARNING_CIRCLE, look().danger)
    } else if m.ends_with('…') || m.ends_with("...") || m.starts_with("saving") || m.starts_with("removing") {
        (icons::INFO, look().accent)
    } else {
        (icons::CHECK_CIRCLE, look().accent)
    }
}

/// Closes a popup or context menu that the last frame did not draw. For egui it stays open: Esc then closes no
/// dialog, and the menu comes back with the row it belongs to.
fn close_lost_popup(ctx: &egui::Context) {
    if !pieces::shows_context_menu(ctx) {
        App::close_context_menu(ctx);
    }
    ctx.memory_mut(|memory| {
        // a popup draws in an area with its own id
        if memory.any_popup_open() && !memory.areas().visible_layer_ids().iter().any(|layer| memory.is_popup_open(layer.id)) {
            memory.close_popup();
        }
    });
}

/// Consume both edges before egui derives pointer/drag state from the events.
fn navigation_input(input: &mut egui::RawInput, mut navigate: impl FnMut(egui::PointerButton)) {
    input.events.retain(|event| {
        if let egui::Event::PointerButton {
            button: button @ (egui::PointerButton::Extra1 | egui::PointerButton::Extra2),
            pressed,
            ..
        } = event
        {
            if *pressed {
                navigate(*button);
            }
            false
        } else {
            true
        }
    });
}

/// The window of the app: lends the app to eframe for as long as the window is open.
pub struct Window<'a> {
    app: &'a mut App,
}

impl<'a> Window<'a> {
    pub fn new(app: &'a mut App) -> Self {
        Self { app }
    }
}

impl eframe::App for Window<'_> {
    fn raw_input_hook(&mut self, ctx: &egui::Context, input: &mut egui::RawInput) {
        self.app.raw_input_hook(ctx, input);
    }

    fn on_exit(&mut self, gl: Option<&eframe::glow::Context>) {
        #[cfg(target_os = "linux")]
        self.app.egl.note();
        self.app.on_exit(gl);
    }

    fn update(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        self.app.update(ctx, frame);
    }
}

impl eframe::App for App {
    fn raw_input_hook(&mut self, ctx: &egui::Context, input: &mut egui::RawInput) {
        self.await_screen(input, on_wayland());
        self.fonts.limit_texture(input);
        #[cfg(debug_assertions)]
        shot_clicks(input);
        navigation_input(input, |button| {
            if self.user.is_some() {
                match button {
                    egui::PointerButton::Extra1 => self.go_back(),
                    egui::PointerButton::Extra2 => self.go_forward(),
                    _ => {}
                }
            }
        });
        self.shield_menu(ctx, input);
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.detach();
        // Quit from the app menu, Cmd+Q and logging out end the process on macOS right after
        // this; `finish` in `main` is never reached.
        #[cfg(target_os = "macos")]
        if self.quitting {
            self.finish();
        }
    }

    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.follow_chosen_theme(ctx);
        self.follow_overlay_looks();
        self.tell_new_look(ctx);
        if self.follow_theme_fonts(ctx) {
            self.draw(ctx);
            self.tidy_flood(ctx);
            self.tidy_stage(ctx);
            self.check_font_texture(ctx);
        }
    }
}

impl App {
    fn follow_music(&mut self) {
        #[cfg(debug_assertions)]
        if crate::demo::is_silent() {
            crate::demo::play(&mut self.pulse, self.current.as_ref().map_or(0, |track| track.id), self.position);
            return;
        }
        let now = self.frame_at.saturating_duration_since(crate::audio::epoch()).as_secs_f64();
        self.pulse.follow(now, &self.eq_shared.take_runs());
    }

    fn draw(&mut self, ctx: &egui::Context) {
        self.front = None;
        self.stage.begin_frame(self.sight);
        self.find_sight(ctx);
        if let Some(text) = self.late_copy.take_if(|_| self.has_focus) {
            self.copy_late(text, true);
        }
        ui::set_least_gap(ctx, self.glide_gap(self.now_open));
        self.textures.next_frame();
        self.blur_tex.next_frame();
        #[cfg(debug_assertions)]
        self.debug_shot(ctx);
        self.sync_budget = 24;
        // Ctrl + Plus / Minus / 0 change the size too: keep it for the next start
        let zoom = crate::config::ui_scale(ctx.zoom_factor());
        if (zoom - ctx.zoom_factor()).abs() > 0.001 {
            ctx.set_zoom_factor(zoom);
        }
        if (zoom - self.cfg.ui_scale).abs() > 0.001 {
            self.cfg.ui_scale = zoom;
            self.touch();
        }
        close_lost_popup(ctx);
        self.window_events(ctx);
        self.tick();
        self.prepare_hovered(ctx);
        self.prefetch_covers();
        self.leave_covered_queue(ctx);
        self.leave_covered_song(ctx);
        // dialogs and open menus close by themselves
        let closes_itself = self.settings_open || self.mix_editor.is_some() || self.dialog.is_some() || self.rects.menu_open || pieces::shows_context_menu(ctx);
        let has_popup = ctx.memory(egui::Memory::any_popup_open);
        let escaped = ctx.input(|i| i.key_pressed(egui::Key::Escape));
        if escaped && !self.end_row_drag(ctx) && !self.end_song_drag(ctx) && !self.end_drag() && !ctx.wants_keyboard_input() && !closes_itself {
            if self.profile_menu_open {
                self.profile_menu_open = false;
            } else if self.drawer.is_some() {
                self.drawer = None;
            } else if self.shows_detail() {
                self.now_open = false;
            } else if self.stage.opening.is_turned_back() {
                self.now_open = true;
            } else if self.has_wall() {
                self.close_wall();
            } else if !has_popup {
                self.end_selection();
            }
        }
        self.viz = if self.playing {
            viz_bars(&self.eq_shared.spectrum(), &mut self.viz_ref, ui::frame_time(ctx))
        } else {
            [0.0; VIZ_BARS]
        };
        self.follow_music();
        #[cfg(debug_assertions)]
        if self.shot.play {
            self.viz = [0.9, 0.55, 0.75, 0.4, 0.6];
        }
        self.shortcuts(ctx);

        // the Winamp look replaces everything below while it is on
        if self.user.is_some() && self.cfg.winamp.enabled && self.winamp.is_none() {
            self.enter_winamp(ctx);
        }
        if self.winamp.is_some() {
            if self.user.is_some() {
                self.winamp_frame(ctx);
                return;
            }
            // signed out: the sign-in needs Oxytide's look; it comes back after signing in
            self.leave_winamp(ctx, true);
        }
        self.restore_size(ctx);

        // wallpaper: blurred cover + the palette of the current song
        let cover_url = self.current.as_ref().and_then(|t| t.cover_url(COVER_NOW));
        let mut cover_colors = cover_url.as_ref().and_then(|u| self.cover_colors.get(u)).copied();
        let colors_are_late = cover_url.is_some() && cover_colors.is_none();
        if cover_colors.is_some() {
            self.last_cover_colors = cover_colors;
        } else if cover_url.is_some() {
            // the cover is still on its way: keep the colours of the song before
            cover_colors = self.last_cover_colors;
        } else {
            self.last_cover_colors = None;
        }
        let palette = cover_colors.map(|colors| colors.palette);
        let design = self.design.clone();
        // a theme file sets the colours itself (and with `from_cover` still follows the cover)
        let mut duo = None;
        let (target, target_theme) = match &design.colors {
            Colors::Duo { from_cover, fixed, roles } => {
                let cover = palette.filter(|_| *from_cover && self.cfg.theme_from_cover);
                let own = match self.own_duo {
                    Some((of_file, of_cover, own)) if (of_file, of_cover) == (*fixed, cover) => own,
                    _ => color::duo_like(*fixed, cover),
                };
                self.own_duo = Some((*fixed, cover, own));
                duo = Some((own, roles));
                (own.wallpaper(), theme::Song::default())
            }
            Colors::Glass { from_cover, fixed: Some(c) } => {
                let cover = if *from_cover { palette } else { None };
                let theme = match cover {
                    Some(p) => {
                        let t = color::theme_for(p);
                        // a grey cover has nothing to follow: the theme's own colours stay
                        if t.accent == color::DEFAULT_ACCENT { theme::Song { light: t.light, ..c.theme() } } else { t }
                    }
                    None => c.theme(),
                };
                (cover.unwrap_or(c.wallpaper), theme)
            }
            Colors::Glass { fixed: None, .. } => (
                if self.cfg.cover_backdrop { palette.unwrap_or(color::DEFAULT_PALETTE) } else { color::DEFAULT_PALETTE },
                match palette {
                    Some(p) if self.cfg.theme_from_cover => color::theme_for(p),
                    _ => theme::Song::default(),
                },
            ),
        };
        // a theme with fixed colours has no blurred cover behind it
        let use_cover_backdrop = self.cfg.cover_backdrop && design.colors.follows_cover();
        let song = self.current.as_ref().map(|track| track.id);
        // a cover that never comes must not hold up the glides of the next songs
        self.awaits_colors &= self.drawn_song.is_none() || self.drawn_song == song;
        if self.awaits_colors {
            self.theme_glide.settle();
            self.bg_glide.settle();
            self.ends_glide.settle();
            self.duo_glide = None;
            self.awaits_colors = colors_are_late;
        }
        // The colours glide to the next song's over as long as its cover transition (the
        // crossfade, if there is one) and start with the song, not when the cover arrives.
        let now = ctx.input(|i| i.time);
        let age = self.track_changed.elapsed().as_secs_f32();
        let (secs, head) = if age < 2.5 { (self.cover_flood_secs.clamp(1.4, 10.0), age) } else { (1.0, 0.0) };
        let lerp3 = |a: [Color32; 3], b: [Color32; 3], t: f32| [color::lerp_color(a[0], b[0], t), color::lerp_color(a[1], b[1], t), color::lerp_color(a[2], b[2], t)];
        let is_animated = self.current.as_ref().is_some_and(|track| self.animated.texture(track.id).is_some());
        let ends = cover_colors.filter(|_| !is_animated).map_or_else(color::any_cover, |colors| colors.ends);
        let lerp_ends = |a: color::Ends, b: color::Ends, t: f32| std::array::from_fn(|depth| std::array::from_fn(|end| a[depth][end].lerp_to_gamma(b[depth][end], t)));
        self.cover_ends = self.ends_glide.at(now, ends, secs, head, lerp_ends);
        self.bg_colors = self.bg_glide.at(now, target, secs, head, lerp3);
        ui::set_wall_colors(&self.bg_colors);
        let theme = self.theme_glide.at(now, target_theme, secs, head, color::lerp_song);
        self.search_from_detail();
        self.stage_frame(ctx);
        let view = self.shown_view(&design);
        let has_flood = self.user.is_some() && self.has_flood(view.background);
        if has_flood {
            ui::set_least_gap(ctx, self.pace(false, true));
        }
        let has_stage = self.draws_detail() && pieces::has_stage(view, ctx.screen_rect().width());
        self.stage.is_open = has_stage;
        if has_stage || self.stage.opening.moves() {
            ui::set_least_gap(ctx, self.pace(true, true));
        }
        let is_new_song = std::mem::replace(&mut self.drawn_song, song) != song;
        let new_look = if let Some((goal, roles)) = duo {
            // The flood of the last song runs out over the colours of the new one.
            let glide = self.duo_glide.take().filter(|_| !(has_flood && is_new_song && !colors_are_late));
            let glide = self.duo_glide.insert(glide.unwrap_or_else(|| ui::Glide::new(goal)));
            let (secs, head) = if has_flood { (LATE_COLORS, 0.0) } else { (secs, head) };
            Look::duo(glide.at(now, goal, secs, head, color::lerp_duo), roles, &design.shape)
        } else {
            self.duo_glide = None;
            Look::glass(theme).shaped(design.shape)
        };
        let moving = !self.bg_glide.done(now) || !self.theme_glide.done(now) || self.duo_glide.as_ref().is_some_and(|glide| !glide.done(now) || !self.ends_glide.done(now));
        if new_look != file_look() {
            set_look(new_look);
            ui::apply_visuals(ctx);
        }
        if moving {
            ui::repaint_in(ctx, Duration::ZERO);
        }
        self.ensure_wallpaper();
        // animated cover: its pictures also move the backdrop a little
        let width = ctx.screen_rect().width();
        let shows_video = |view: &theme::read::View| self.shows_video(view, view.drawing(width), use_cover_backdrop);
        let (is_shown, is_ever_shown) = (shows_video(view), shows_video(&design.main) || shows_video(&design.detail));
        let video = self
            .current
            .as_ref()
            .filter(|_| is_ever_shown && self.cfg.animated_covers && !self.window_hidden && self.user.is_some())
            .and_then(|t| self.video_source(t));
        let thumb = self.animated.update(
            ctx,
            self.current.as_ref().map(|t| t.id),
            video,
            self.playing && !self.finished && self.sight() != Sight::Hidden && is_shown,
            self.cover_flood_secs + 1.5,
            use_cover_backdrop,
        );
        if let (Some(thumb), Some(url)) = (thumb, self.wallpaper_url()) {
            if let Some(tex) = self.blur_tex.get_mut(&url) {
                tex.set(thumb, egui::TextureOptions::LINEAR);
            }
        }
        // cross-fade the backdrop when the song (cover) changes
        let ready = cover_url.clone().filter(|u| self.blur_tex.contains_key(u));
        if ready.is_some() && ready != self.wall_url {
            self.wall_prev = self.wall_url.take();
            self.wall_url = ready;
            self.wall_t = 0.0;
        }
        if self.wall_t < 1.0 {
            self.wall_t = (self.wall_t + ui::glide_time(ctx) / self.bg_glide.secs().max(0.8)).min(1.0);
            ui::repaint_in(ctx, Duration::ZERO);
        }
        let tex = |u: &Option<String>| u.as_ref().and_then(|u| self.blur_tex.get(u)).map(eframe::egui::TextureHandle::id);
        let backdrop = use_cover_backdrop;
        if let Background::Color(_) | Background::Flood = view.background {
            let ground = theme::window_ground(view.background);
            ctx.layer_painter(egui::LayerId::background()).rect_filled(ctx.screen_rect(), 0.0, ground.color);
        } else {
            let fluid = self.cfg.fluid_backdrop || view.background == Background::Fluid;
            ui::paint_song_wallpaper(
                ctx,
                &self.bg_colors,
                if backdrop { tex(&self.wall_url) } else { None },
                if backdrop { tex(&self.wall_prev) } else { None },
                self.wall_t,
                ui::WallFx { fluid, time: now as f32 },
            );
            if fluid {
                ui::repaint_in(ctx, Duration::from_millis(33));
            }
        }

        egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(ctx, |ui| {
                self.rects = pieces::PieceRects::default();
                self.main_has_large_cover = false;
                if self.user.is_some() {
                    self.draw_view(ui, view);
                } else {
                    with_look(theme::element_look(None, theme::window_ground(Background::Cover)), || {
                        ui::use_look(ui);
                        self.login_view(ui, ui.max_rect());
                    });
                }
            });
        if !self.rects.effects {
            // closed: the next time it opens, no flood for a song that changed meanwhile
            self.cover3d.reset();
        }

        self.auto_search(ctx);
        self.drawer_ui(ctx);
        self.queue_menu_ui(ctx);
        self.dialog_ui(ctx);
        self.profile_menu(ctx);
        self.settings_modal(ctx);
        if let Some(ask) = self.mix_editor_modal(ctx) {
            self.answer_mix_editor(ask);
        }
        self.status_toast(ctx);
        self.offline_pill(ctx);

        let of_timeline = self.timeline_gap(ctx).filter(|_| has_stage);
        let interval = if self.playing && self.settings_open && self.settings_tab == SettingsTab::Equalizer {
            33
        } else if self.playing && (self.now_open && !has_stage || self.drawer == Some(pieces::Drawer::Text)) {
            16
        } else if of_timeline.is_some() {
            250
        } else if self.playing || self.login_busy || self.playlists_loading {
            150
        } else {
            500
        };
        let interval = Duration::from_millis(interval);
        let of_flood = self.flooded.moves.take().map(|moves| self.pace(false, moves || moving));
        let of_stage = has_stage.then(|| self.pace(true, self.stage.moves || moving));
        ui::repaint_in(ctx, [of_flood, of_stage, of_timeline].into_iter().flatten().fold(interval, Duration::min));
        if self.is_opening(ctx) {
            ui::repaint_in(ctx, Duration::ZERO);
        }
    }
}

// ------------------------------------------------------------- free helpers

/// Cover textures kept at most (bytes on the GPU); what is on screen stays regardless.
const TEXTURE_BYTES: usize = 96 * 1024 * 1024;
/// Songs this far (in points) above and below the visible part of a list get their covers already.
const COVERS_AHEAD: f32 = 800.0;
/// How long the pointer rests on a song before it is made ready to play.
const HOVER_PREPARE: Duration = Duration::from_millis(150);
/// A prepared stream address is kept a minute; prepare a song again after that.
const PREPARED_AGAIN: Duration = Duration::from_secs(50);
const HOVERED_TRACK: &str = "oxytide-hovered-track";
/// How many seconds a view with a flood takes for colours that were not known when their song started.
const LATE_COLORS: f32 = 0.3;
/// Blurred backdrops kept: the current one, the one fading out and a few for going back.
const BACKDROPS: usize = 4;
/// Small things kept per album, artist or cover (Discord details, pictures, palettes).
const METADATA_ENTRIES: usize = 2048;
/// Songs after the current one on the timeline. About twenty times as many as its queue level shows at once.
const AXIS_AHEAD: usize = 150;
/// Artist pages kept for going back.
const ARTIST_PAGES: usize = 32;

/// The cover textures, by picture: a mix cover whose address only got a new token is the same
/// texture (see `net::picture_key`).
struct Textures(crate::lru::Lru<String, TextureHandle>);

impl Textures {
    fn new(budget: usize) -> Self {
        Self(crate::lru::Lru::new(budget))
    }

    fn get(&self, url: &str) -> Option<&TextureHandle> {
        self.0.get(crate::net::picture_key(url))
    }

    fn contains_key(&self, url: &str) -> bool {
        self.0.contains_key(crate::net::picture_key(url))
    }

    /// Keep a texture; returns the (keys of the) ones that had to make room.
    fn insert(&mut self, url: &str, texture: TextureHandle, cost: usize) -> Vec<String> {
        self.0.insert(crate::net::picture_key(url).to_string(), texture, cost)
    }

    fn next_frame(&mut self) {
        self.0.next_frame();
    }

    fn clear(&mut self) {
        self.0.clear();
    }
}

/// Windows can hide a window and show it again as it was, macOS hides the whole app; elsewhere
/// going to the tray closes it. On both the tray icon needs the event loop, which a closed window
/// would end.
const KEEP_HIDDEN_WINDOW: bool = cfg!(any(windows, target_os = "macos"));
/// The settings button calls for the Rewind this long after the start, for this long.
const REWIND_CALL_AFTER: f32 = 1.5;
const REWIND_CALL_FOR: f32 = 3.0;
/// Hiding takes the desktop a moment; until then a second click on "close" can still arrive.
const HIDE_SETTLE: Duration = Duration::from_secs(2);

/// Does the window live on Wayland?
pub fn on_wayland() -> bool {
    cfg!(target_os = "linux") && std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty())
}

fn offer_without_focus(text: &str) -> Result<(), String> {
    #[cfg(all(target_os = "linux", not(test)))]
    return crate::clipboard::offer(text.to_owned());
    #[cfg(not(all(target_os = "linux", not(test))))]
    Err(format!("no way to copy {} bytes here", text.len()))
}

/// Is the desktop logging out or shutting down?
fn session_ending() -> bool {
    #[cfg(target_os = "linux")]
    if std::env::var("XDG_CURRENT_DESKTOP").is_ok_and(|d| d.split(':').any(|p| p.eq_ignore_ascii_case("KDE"))) {
        return crate::kwin::session_ending();
    }
    false
}

/// A size on disk, measured every few seconds on a thread of its own: walking a cache with
/// thousands of files must not stall the frame.
#[derive(Default)]
struct Measured {
    value: Arc<std::sync::atomic::AtomicU64>,
    busy: Arc<std::sync::atomic::AtomicBool>,
    at: Option<Instant>,
}

impl Measured {
    /// The last result (0 until there is one); starts a new measurement when it is due.
    fn get(&mut self, measure: impl FnOnce() -> u64 + Send + 'static) -> u64 {
        use std::sync::atomic::Ordering;
        let due = self.at.is_none_or(|at| at.elapsed() > Duration::from_secs(3));
        if due && !self.busy.swap(true, Ordering::SeqCst) {
            self.at = Some(Instant::now());
            let (value, busy) = (self.value.clone(), self.busy.clone());
            std::thread::spawn(move || {
                value.store(measure(), Ordering::Relaxed);
                busy.store(false, Ordering::SeqCst);
            });
        }
        self.value.load(Ordering::Relaxed)
    }

    /// Measure again at the next look (after the cache was cleared).
    fn reset(&mut self) {
        self.at = None;
    }
}

fn cover(
    ui: &mut egui::Ui,
    textures: &Textures,
    url: Option<&str>,
    size: f32,
) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(size, size), egui::Sense::hover());
    paint_cover(ui, textures, url, rect);
    resp
}

fn paint_cover(
    ui: &egui::Ui,
    textures: &Textures,
    url: Option<&str>,
    rect: egui::Rect,
) {
    paint_cover_r(ui, textures, url, rect, look().round(8.0));
}

fn paint_cover_r(
    ui: &egui::Ui,
    textures: &Textures,
    url: Option<&str>,
    rect: egui::Rect,
    radius: egui::CornerRadius,
) {
    match url.and_then(|u| textures.get(u)) {
        Some(tex) => {
            egui::Image::new(egui::load::SizedTexture::new(tex.id(), rect.size()))
                .corner_radius(radius)
                .paint_at(ui, rect);
            // where egui rounds it to
            ui::note_cover(ui, egui::emath::GuiRounding::round_to_pixels(rect, ui.pixels_per_point()), radius);
        }
        None => {
            ui.painter().rect_filled(rect, radius, look().card_hover);
        }
    }
}


enum TrackAction {
    Play,
    SetLiked(bool),
    AddToPlaylist { uuid: String, title: String },
    AddToNewPlaylist,
    PlayNext,
    AddToQueue,
    Share(ShareTarget),
    OpenArtist(Artist),
    OpenAlbum(Album),
    ShowInList,
    /// Keep the song downloaded (true) or let it go.
    Download(bool),
    /// Take it out of the open playlist, at this place in it.
    RemoveFromPlaylist(usize),
    /// Places in the open playlist.
    MoveInPlaylist { from: usize, to: usize },
    WordLyrics { track_id: u64, is_on: bool },
    /// Of the open playlist.
    EditTransition { next: Box<Track> },
    /// These have the index of the song in the queue.
    JumpInQueue(usize),
    MoveNext(usize),
    MoveToEnd(usize),
    RemoveFromQueue(usize),
}

/// What the menu of a song in the queue has in place of "Play", "Play next" and "Add to queue".
struct InQueue {
    index: usize,
    /// "Play next" and "Add to queue" add it once more, where one that follows is moved.
    was_played: bool,
    /// "Play", "Play next", "Move to the end" or "Add to queue", and "Remove from queue".
    shown: [bool; 4],
    /// The others are greyed out: the song has come to another place while the menu is open.
    works: [bool; 4],
}

struct TrackCtx<'a> {
    /// The name of the list that the song was started from, in the menu of the current one.
    playing_list: Option<&'a str>,
    liked: &'a HashSet<u64>,
    playlists: &'a [Playlist],
    playing: bool,
    bars: [f32; VIZ_BARS],
    downloads: &'a crate::download::Downloads,
    offline: bool,
    /// The songs for which LRCLIB's lyrics are switched off, and the one that shows them.
    lrclib_off: &'a [u64],
    lrclib_shown: Option<u64>,
    /// The row's place in the open playlist, when it is one of the user's own (it can be taken out).
    remove_at: Option<usize>,
    /// It can go to another place there.
    can_move: bool,
    /// The last place there.
    last: usize,
    /// A song of the list is dragged now.
    drags: bool,
    /// The list that the row is in, when it is open. Its songs are not offered to be added to it.
    list: Option<&'a str>,
    in_queue: Option<InQueue>,
    /// In a list whose songs can move: which of the rows with this song it is.
    nth: Option<usize>,
    /// The song of the row below, when the transition to it can be changed.
    next: Option<&'a Track>,
    /// In a list whose songs are mixed.
    notes: Option<&'a mixing::ListNotes>,
    /// `None` while no songs are selected.
    is_picked: Option<bool>,
    rows: Rows,
}

/// A desktop notification (Linux: `notify-send`, its arguments one by one). One with a `slot` takes the place of
/// the last one in that slot, where the desktop can do that.
fn notify(title: &str, body: &str, slot: Option<&str>) {
    #[cfg(target_os = "linux")]
    {
        static NOTES: std::sync::LazyLock<std::sync::mpsc::Sender<Vec<String>>> = std::sync::LazyLock::new(|| in_turn(send_notification));
        let mut args: Vec<String> = slot.map(|slot| format!("--hint=string:x-canonical-private-synchronous:{slot}")).into_iter().collect();
        args.extend(["--".to_string(), title.to_string(), notify_body(body)]);
        let _ = NOTES.send(args);
    }
    #[cfg(not(target_os = "linux"))]
    let _ = (title, body, slot);
}

/// One thread for all of them, so that the notification made last is the one that stays. It is not waited for.
#[cfg(target_os = "linux")]
fn in_turn<T: Send + 'static>(run: impl Fn(T) + Send + 'static) -> std::sync::mpsc::Sender<T> {
    let (sender, items) = std::sync::mpsc::channel();
    let _ = std::thread::Builder::new().name("oxytide-notify".into()).spawn(move || items.into_iter().for_each(run));
    sender
}

#[cfg(target_os = "linux")]
fn send_notification(args: Vec<String>) {
    let _ = std::process::Command::new("notify-send")
        .args(["--app-name=Oxytide", "--icon=oxytide"])
        .args(args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status();
}

/// Notification daemons read markup in the body, and `notify-send` reads backslash escapes there.
#[cfg(target_os = "linux")]
fn notify_body(body: &str) -> String {
    body.replace('\\', r"\\").replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

/// The entries of an open playlist, for a change of it. Empty if not all of them are known by id.
fn order_of(tracks: &[Track]) -> Vec<ItemId> {
    tracks.iter().map(|track| track.item_id.clone()).collect::<Option<_>>().unwrap_or_default()
}

/// Today's year and month (UTC), without a date library.
fn today() -> (i32, u32) {
    let days = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() / 86_400);
    civil_from_days(i64::try_from(days).unwrap_or(0))
}

/// Year and month of a day counted from 1970-01-01 (Howard Hinnant's algorithm).
fn civil_from_days(z: i64) -> (i32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    (i32::try_from(year).unwrap_or(1970), u32::try_from(month).unwrap_or(1))
}

/// `1234567` as `1,234,567`.
fn group_thousands(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}


/// One artist of a Rewind list; returns it when clicked.
fn rewind_artist_row(ui: &mut egui::Ui, textures: &Textures, rank: usize, artist: &Artist, streams: u64, want: &mut Vec<String>) -> Option<Artist> {
    let l = look();
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width().min(560.0), 50.0), egui::Sense::click());
    pointer_on_hover(&resp);
    let p = ui.painter();
    if resp.hovered() {
        p.rect_filled(rect, l.round(10.0), l.card);
    }
    let mid = rect.center().y;
    p.text(egui::pos2(rect.left() + 20.0, mid), egui::Align2::CENTER_CENTER, rank.to_string(), egui::FontId::proportional(14.0), l.text_dim);
    let url = artist.picture_url(160);
    paint_cover_r(ui, textures, url.as_deref(), egui::Rect::from_center_size(egui::pos2(rect.left() + 60.0, mid), egui::vec2(38.0, 38.0)), l.disc(19.0));
    if let Some(u) = url {
        want.push(u);
    }
    p.text(egui::pos2(rect.left() + 92.0, mid), egui::Align2::LEFT_CENTER, &artist.name, egui::FontId::proportional(14.5), l.text);
    p.text(egui::pos2(rect.right() - 14.0, mid), egui::Align2::RIGHT_CENTER, format!("{} streams", group_thousands(streams)), egui::FontId::proportional(12.5), l.text_dim);
    resp.clicked().then(|| artist.clone())
}

/// The months of a year as bars; returns the month clicked.
fn month_bars(ui: &mut egui::Ui, rewind: &crate::model::Rewind, picked: Option<u32>, grow: f32) -> Option<u32> {
    const NAMES: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let l = look();
    let width = ui.available_width().min(720.0);
    let (rect, _) = ui.allocate_exact_size(egui::vec2(width, 150.0), egui::Sense::hover());
    let most = rewind.months.iter().map(|m| m.streams).max().unwrap_or(0).max(1);
    let slot = rect.width() / 12.0;
    let mut clicked = None;
    for (i, name) in NAMES.iter().enumerate() {
        let month = u32::try_from(i + 1).unwrap_or(1);
        let streams = rewind.months.iter().find(|m| m.month == month).map_or(0, |m| m.streams);
        let x = rect.left() + slot * (i as f32 + 0.5);
        let full = (rect.height() - 26.0) * (streams as f32 / most as f32) * grow;
        let bar = egui::Rect::from_min_max(egui::pos2(x - slot * 0.32, rect.bottom() - 22.0 - full.max(2.0)), egui::pos2(x + slot * 0.32, rect.bottom() - 22.0));
        let hit = egui::Rect::from_min_max(egui::pos2(x - slot * 0.5, rect.top()), egui::pos2(x + slot * 0.5, rect.bottom()));
        let resp = ui.interact(hit, ui.id().with(("month_bar", i)), egui::Sense::click());
        let on = picked == Some(month) || resp.hovered();
        let color = if streams == 0 { color::with_alpha(l.text_dim, 40) } else if on { l.accent } else { color::with_alpha(l.accent, 150) };
        ui.painter().rect_filled(bar, l.round(5.0), color);
        ui.painter().text(egui::pos2(x, rect.bottom() - 9.0), egui::Align2::CENTER_CENTER, *name, egui::FontId::proportional(11.5), if on { l.text } else { l.text_dim });
        if streams > 0 {
            pointer_on_hover(&resp);
            let resp = resp.on_hover_text(format!("{} streams", group_thousands(streams)));
            if resp.clicked() {
                clicked = Some(month);
            }
        }
    }
    clicked
}

/// What kind of collection a playlist id is, for keeping it downloaded.
fn collection_kind(uuid: &str) -> &'static str {
    if uuid == LIKED_UUID {
        "liked"
    } else if uuid.starts_with("album:") {
        "album"
    } else {
        "playlist"
    }
}

/// The right-click menu of a track (list rows and the player).
fn track_menu(
    ui: &mut egui::Ui,
    track: &Track,
    liked: bool,
    ctx: &TrackCtx,
    action: &mut Option<(Track, TrackAction)>,
) {
    ui.set_min_width(230.0);
    let item = |icon: &str, label: &str| format!("{icon}  {label}");
    let (play, next, add) = ((icons::PLAY, "Play"), (icons::QUEUE, "Play next"), (icons::PLUS, "Add to queue"));
    let entries = if let Some(InQueue { index, was_played, shown, works }) = ctx.in_queue {
        let to_end = ((icons::ARROW_LINE_DOWN, "Move to the end"), TrackAction::MoveToEnd(index));
        let entries = [
            (play, TrackAction::JumpInQueue(index)),
            (next, if was_played { TrackAction::PlayNext } else { TrackAction::MoveNext(index) }),
            if was_played { (add, TrackAction::AddToQueue) } else { to_end },
            ((icons::MINUS_CIRCLE, "Remove from queue"), TrackAction::RemoveFromQueue(index)),
        ];
        entries.into_iter().zip(shown.into_iter().zip(works)).filter_map(|(entry, (is_shown, works))| is_shown.then_some((entry, works))).collect()
    } else {
        vec![((play, TrackAction::Play), true), ((next, TrackAction::PlayNext), true), ((add, TrackAction::AddToQueue), true)]
    };
    for (((icon, label), chosen), works) in entries {
        let text = RichText::new(item(icon, label));
        let text = if matches!(chosen, TrackAction::RemoveFromQueue(_)) { text.color(look().danger) } else { text };
        if ui.add_enabled(works, egui::Button::new(text)).clicked() {
            *action = Some((track.clone(), chosen));
            ui.close_menu();
        }
    }
    ui.separator();
    let like_label = if liked {
        "Remove from Liked Songs"
    } else {
        "Add to Liked Songs"
    };
    if ui.button(item(icons::HEART, like_label)).clicked() {
        *action = Some((track.clone(), TrackAction::SetLiked(!liked)));
        ui.close_menu();
    }
    let add_to = ui.menu_button(item(icons::LIST_PLUS, "Add to playlist"), |ui| add_to_playlist_menu(ui, ctx.playlists, ctx.list));
    if let Some(chosen) = add_to.inner.flatten() {
        let chosen = match chosen {
            Chosen::New => TrackAction::AddToNewPlaylist,
            Chosen::Existing { uuid, title } => TrackAction::AddToPlaylist { uuid, title },
        };
        *action = Some((track.clone(), chosen));
    }
    if let Some(next) = ctx.next {
        if ui.button(item(icons::INTERSECT, "Transition to the next song…")).clicked() {
            *action = Some((track.clone(), TrackAction::EditTransition { next: Box::new(next.clone()) }));
            ui.close_menu();
        }
    }
    if let Some(from) = ctx.remove_at.filter(|_| ctx.can_move) {
        for (icon, label, to) in [(icons::ARROW_LINE_UP, "Move to the top", 0), (icons::ARROW_LINE_DOWN, "Move to the end", ctx.last)] {
            if to != from && ui.button(item(icon, label)).clicked() {
                *action = Some((track.clone(), TrackAction::MoveInPlaylist { from, to }));
                ui.close_menu();
            }
        }
    }
    if let Some(index) = ctx.remove_at {
        if ui.button(RichText::new(item(icons::MINUS_CIRCLE, "Remove from this playlist")).color(look().danger)).clicked() {
            *action = Some((track.clone(), TrackAction::RemoveFromPlaylist(index)));
            ui.close_menu();
        }
    }
    if ctx.downloads.signed_in() {
        let kept = ctx.downloads.status(track.id).is_some();
        let (icon, label) = if kept { (icons::TRASH, "Remove download") } else { (icons::DOWNLOAD_SIMPLE, "Download") };
        if ui.button(item(icon, label)).clicked() {
            *action = Some((track.clone(), TrackAction::Download(!kept)));
            ui.close_menu();
        }
    }
    if let Some(is_on) = pieces::word_lyrics_switch(track.id, ctx.lrclib_off, ctx.lrclib_shown) {
        let (icon, label) = if is_on { (icons::SUBTITLES, "Use LRCLIB lyrics for this song") } else { (icons::SUBTITLES_SLASH, "Hide LRCLIB lyrics for this song") };
        if ui.button(item(icon, label)).clicked() {
            *action = Some((track.clone(), TrackAction::WordLyrics { track_id: track.id, is_on }));
            ui.close_menu();
        }
    }
    ui.separator();
    if let Some(list) = ctx.playing_list {
        if ui.button(item(icons::CROSSHAIR_SIMPLE, &format!("Show in “{list}”"))).clicked() {
            *action = Some((track.clone(), TrackAction::ShowInList));
            ui.close_menu();
        }
    } else {
        ui.skip_ahead_auto_ids(1);
    }
    if let Some(album) = album_of(track) {
        if ui.button(item(icons::VINYL_RECORD, "Go to album")).clicked() {
            *action = Some((track.clone(), TrackAction::OpenAlbum(album)));
            ui.close_menu();
        }
    }
    let artists = track.artist_list();
    match artists.as_slice() {
        [] => {}
        [only] => {
            if ui.button(item(icons::MICROPHONE_STAGE, "Go to artist")).clicked() {
                *action = Some((track.clone(), TrackAction::OpenArtist(only.clone())));
                ui.close_menu();
            }
        }
        many => {
            ui.menu_button(item(icons::MICROPHONE_STAGE, "Go to artist"), |ui| {
                for artist in many {
                    if ui.button(ellipsize(&artist.name, 32)).clicked() {
                        *action = Some((track.clone(), TrackAction::OpenArtist(artist.clone())));
                        ui.close_menu();
                    }
                }
            });
        }
    }
    ui.separator();
    let mut target = None;
    ui.menu_button(item(icons::SHARE_NETWORK, "Share"), |ui| share_menu(ui, &mut target));
    if let Some(t) = target {
        *action = Some((track.clone(), TrackAction::Share(t)));
    }
}

/// Hovering "Share" opens one button per service.
fn share_menu(ui: &mut egui::Ui, target: &mut Option<ShareTarget>) {
    ui.set_min_width(190.0);
    for (icon, label, t) in [
        (icons::WAVES, "TIDAL", ShareTarget::Tidal),
        (icons::SPOTIFY_LOGO, "Spotify", ShareTarget::Spotify),
        (icons::YOUTUBE_LOGO, "YouTube", ShareTarget::Youtube),
        (icons::LINK, "All services", ShareTarget::All),
    ] {
        if ui.button(format!("{icon}  {label}")).clicked() {
            *target = Some(t);
            ui.close_menu();
        }
    }
}

/// Ask for the cover of a song out of view if a little scrolling would show it.
fn want_cover_ahead(ui: &egui::Ui, row: egui::Rect, track: &Track, want: &mut Vec<String>) {
    if ui.is_rect_visible(row.expand2(egui::vec2(0.0, COVERS_AHEAD))) {
        want.extend(track.cover_url(COVER_ROW));
    }
}

fn track_row(
    ui: &mut egui::Ui,
    textures: &Textures,
    number: usize,
    track: &Track,
    is_current: bool,
    want: &mut Vec<String>,
    ctx: &TrackCtx,
    action: &mut Option<(Track, TrackAction)>,
) -> egui::Response {
    let l = look();
    let (_, rect) = match ctx.rows {
        Rows::Text => ui.allocate_space(egui::vec2(ui.available_width(), 54.0)),
        Rows::Covers => {
            let gap = std::mem::replace(&mut ui.spacing_mut().item_spacing.y, 0.0);
            let row = ui.allocate_space(egui::vec2(ui.available_width(), 46.0));
            ui.spacing_mut().item_spacing.y = gap;
            row
        }
    };
    // With the song in it, a menu closes instead of going over to the song that takes this place.
    let resp = ui.interact(rect, ui.id().with(("song", ctx.nth.unwrap_or(number), track.id)), egui::Sense::click());
    // an open menu stays while its song scrolls out of view
    if !ui.is_rect_visible(rect) && !resp.context_menu_opened() {
        want_cover_ahead(ui, rect, track, want);
        // As many as `new_child` takes below, or the ids of all that follows would change with the scrolling.
        ui.skip_ahead_auto_ids(1);
        return resp;
    }
    let ui = &mut ui.new_child(egui::UiBuilder::new().max_rect(rect));
    let url = track.cover_url(COVER_ROW);
    pointer_on_hover(&resp);
    // offline, songs that are not downloaded cannot play: they are shown faded
    if ctx.offline && !ctx.downloads.playable(track.id) {
        ui.multiply_opacity(0.4);
    }
    let hovered = !ctx.drags && ui::is_pointed_at(ui, rect);
    if hovered && ctx.is_picked.is_none() {
        // the app gets the song ready in case it is clicked (see `prepare_hovered`)
        ui.ctx().data_mut(|d| d.insert_temp(egui::Id::new(HOVERED_TRACK), track.id));
    }
    let mid = rect.center().y;
    let (artist, length_right, length_font) = match ctx.rows {
        Rows::Text => (text_row(ui, textures, url.as_deref(), &resp, number, track, is_current, hovered, ctx), rect.right() - 14.0, egui::FontId::monospace(12.5)),
        Rows::Covers => (cover_row(ui, textures, url.as_deref(), &resp, track, is_current, ctx), rect.right(), egui::FontId::proportional(COVER_ROW_SMALL)),
    };
    if let Some(artist) = artist {
        *action = Some((track.clone(), TrackAction::OpenArtist(artist)));
    }
    ui.painter().text(egui::pos2(length_right, mid), egui::Align2::RIGHT_CENTER, track.duration_label(), length_font, l.text_dim);

    // like heart (visible on hover or when liked)
    let liked = ctx.liked.contains(&track.id);
    let heart_rect = egui::Rect::from_center_size(
        egui::pos2(rect.right() - 92.0, mid),
        egui::vec2(30.0, 30.0),
    );
    let heart = ui.interact(heart_rect, resp.id.with("heart"), egui::Sense::click());
    if liked || hovered || heart.hovered() {
        pointer_on_hover(&heart);
        let color = if liked {
            l.accent
        } else if heart.hovered() {
            l.text
        } else {
            l.text_dim
        };
        ui::paint_heart(ui.painter(), heart_rect.center(), 17.0, color, liked);
    }
    if heart.clicked() {
        *action = Some((track.clone(), TrackAction::SetLiked(!liked)));
    }

    download_mark(ui, egui::pos2(rect.right() - 64.0, mid), ctx.downloads.status(track.id));

    let mut for_menu = resp.clone();
    // a finger points at nothing before it touches
    if ctx.can_move && (hovered || !ctx.drags && ui.input(egui::InputState::has_touch_screen)) {
        let handle = pieces::drag_handle(ui, egui::pos2(rect.right() - 122.0, mid), handle_id(&resp));
        for_menu |= handle;
    }
    let is_new = for_menu.secondary_clicked();
    for_menu.context_menu(|ui| {
        with_look(popup_look(), || {
            let height = (ui.ctx().screen_rect().height() - 32.0).max(0.0);
            let mut scroll = pieces::menu_scroll(height);
            if is_new {
                scroll = scroll.vertical_scroll_offset(0.0);
            }
            scroll.show(ui, |ui| track_menu(ui, track, liked, ctx, action));
        });
    });

    if let Some(url) = url {
        want.push(url);
    }
    resp
}

fn handle_id(row: &egui::Response) -> egui::Id {
    row.id.with("handle")
}

/// The button that went down in this frame.
struct Press {
    at: Option<egui::Pos2>,
    is_touch: bool,
}

impl Press {
    fn new(ui: &egui::Ui) -> Option<Self> {
        ui.input(|input| input.pointer.primary_pressed().then(|| Self { at: input.pointer.interact_pos(), is_touch: input.any_touches() }))
    }
}

/// Whether the button went down where the row can be dragged. A finger scrolls the page, except at the handle.
fn lifts_row(ui: &egui::Ui, press: &Press, row: &egui::Response) -> bool {
    if !ui::is_pointed_at(ui, row.rect) {
        return false;
    }
    let is_on_handle = ui.ctx().read_response(handle_id(row)).is_some_and(|handle| handle.is_pointer_button_down_on());
    // the names of the artists are links, but a drag may start there as well
    let text = row.rect.x_range().min + 50.0..=row.rect.right() - 118.0;
    is_on_handle || !press.is_touch && (row.is_pointer_button_down_on() || press.at.is_some_and(|at| text.contains(&at.x)))
}

/// The end of the text in a row, with room for the handle.
fn text_end(row: egui::Rect, ctx: &TrackCtx) -> f32 {
    row.right() - if ctx.can_move { 144.0 } else { 118.0 }
}

/// Else a click on an artist is one on the row: it picks the song.
fn opens_artists(ui: &egui::Ui, ctx: &TrackCtx) -> bool {
    ctx.is_picked.is_none() && !ctx.drags && !ui.input(|input| input.modifiers.shift || input.modifiers.command)
}

const MARK_GAP: f32 = 6.0;

/// The artist beside the title, and the length, in a row with `rows = "covers"`.
const COVER_ROW_SMALL: f32 = 14.5;

/// What lies left of the heart with `rows = "covers"`: the title and the artist on one line. Answers which
/// artist was clicked.
fn cover_row(ui: &mut egui::Ui, textures: &Textures, cover: Option<&str>, row: &egui::Response, track: &Track, is_current: bool, ctx: &TrackCtx) -> Option<Artist> {
    const TITLE: f32 = 16.5;
    const GAP: f32 = 9.0;
    const MARK: f32 = 13.0;
    let l = look();
    let (rect, mid) = (row.rect, row.rect.center().y);
    if let Some(is_picked) = ctx.is_picked {
        selection::paint_box(ui, ctx.rows, rect, is_picked);
    } else {
        paint_cover(ui, textures, cover, egui::Rect::from_center_size(egui::pos2(rect.left() + 18.0, mid), egui::Vec2::splat(36.0)));
    }

    let artists = track.artist_list();
    let small = |_: &egui::Ui, name: &str| RichText::new(name).size(COVER_ROW_SMALL).color(l.text_dim);
    let (left, right) = (rect.left() + 50.0, text_end(rect, ctx));
    let room = (right - left).max(1.0);
    let for_artists = links_width(ui, &artists, small);
    let is_explicit = track.explicit == Some(true);
    let marked = if is_explicit { MARK_GAP + MARK } else { 0.0 };
    let for_title = ((room - GAP - for_artists).max(room * 0.6) - marked).max(1.0);
    let title = RichText::new(&track.title).size(TITLE);
    let title = if is_current { ui::strong(title.color(l.accent)) } else { title.color(l.text) };
    let title = egui::WidgetText::from(title).into_galley(ui, Some(egui::TextWrapMode::Truncate), for_title, egui::TextStyle::Body);
    let baseline = |galley: &egui::Galley| galley.rows.first().and_then(|row| row.glyphs.first()).map_or(galley.size().y, |glyph| glyph.pos.y);
    let title_rect = egui::Rect::from_min_size(egui::pos2(left, mid - title.size().y / 2.0), title.size());
    let line = title_rect.top() + baseline(&title);
    ui.new_child(egui::UiBuilder::new().max_rect(title_rect)).add(egui::Label::new(title));
    if row.hovered() && !ctx.drags {
        underline(ui, title_rect);
    }
    if is_explicit {
        ui::explicit_mark(ui, row.id.with("explicit"), egui::pos2(title_rect.right() + MARK_GAP, title_rect.center().y), MARK);
    }

    let name = ui.painter().layout_no_wrap("A".into(), egui::FontId::proportional(COVER_ROW_SMALL), l.text_dim);
    let top = line - baseline(&name);
    let area = egui::Rect::from_min_max(egui::pos2(title_rect.right() + marked + GAP, top), egui::pos2(right, top + name.size().y));
    if !area.is_positive() {
        return None;
    }
    if let Some(notes) = ctx.notes {
        between_rows::paint_numbers(ui, row.id.with("numbers"), notes, track, [area.left() + for_artists, right], area.center().y, COVER_ROW_SMALL);
    }
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(area));
    child.spacing_mut().interact_size.y = area.height();
    artist_links(&mut child, &artists, true, opens_artists(ui, ctx), small)
}

/// What lies left of the heart with `rows = "text"`: the number, the cover, the title above the artist, and the
/// album if there is room. Answers which artist was clicked.
#[allow(clippy::too_many_arguments)]
fn text_row(
    ui: &mut egui::Ui,
    textures: &Textures,
    cover: Option<&str>,
    row: &egui::Response,
    number: usize,
    track: &Track,
    is_current: bool,
    hovered: bool,
    ctx: &TrackCtx,
) -> Option<Artist> {
    const MARK: f32 = 12.0;
    let (l, rect) = (look(), row.rect);
    let painter = ui.painter();
    if is_current {
        ui::paint_current_row(painter, rect);
    } else if hovered || ctx.is_picked == Some(true) {
        painter.rect_filled(rect, l.round(10.0), l.card);
    }
    let mid = rect.center().y;
    let num_pos = egui::pos2(rect.left() + 24.0, mid);
    if let Some(is_picked) = ctx.is_picked {
        selection::paint_box(ui, ctx.rows, rect, is_picked);
    } else if is_current {
        playing_bars(ui, num_pos, 16.0, l.accent, &ctx.bars, ctx.playing);
    } else if hovered {
        ui::paint_icon(painter, num_pos, icons::PLAY, 15.0, l.text, ui::fill_family());
    } else {
        painter.text(
            num_pos,
            egui::Align2::CENTER_CENTER,
            format!("{number}"),
            egui::FontId::proportional(12.5),
            l.text_dim,
        );
    }
    let cover_rect = egui::Rect::from_center_size(
        egui::pos2(rect.left() + 68.0, mid),
        egui::vec2(40.0, 40.0),
    );
    paint_cover(ui, textures, cover, cover_rect);

    // wide rows get a separate album column
    let text_left = rect.left() + 100.0;
    let text_right = text_end(rect, ctx).max(text_left + 1.0);
    let wide = rect.width() > 720.0;
    let title_right = if wide {
        text_left + (text_right - text_left) * 0.58
    } else {
        text_right
    };
    let text_rect = egui::Rect::from_min_max(
        egui::pos2(text_left, rect.top() + 7.0),
        egui::pos2(title_right, rect.bottom() - 7.0),
    );
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(text_rect)
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    child.spacing_mut().item_spacing.y = 1.0;
    let title = RichText::new(&track.title).size(14.5);
    let title = if is_current { ui::strong(title.color(l.accent)) } else { title };
    let is_explicit = track.explicit == Some(true);
    let marked = if is_explicit { MARK_GAP + MARK } else { 0.0 };
    child.set_max_width((text_rect.width() - marked).max(1.0));
    let title = child.add(egui::Label::new(title).truncate()).rect;
    child.set_max_width(text_rect.width());
    if is_explicit {
        ui::explicit_mark(&mut child, row.id.with("explicit"), egui::pos2(title.right() + MARK_GAP, title.center().y), MARK);
    }
    let (artists, small) = (track.artist_list(), |_: &egui::Ui, name: &str| RichText::new(name).size(12.5).color(l.text_dim));
    let top = child.cursor().top();
    let artist = artist_links(&mut child, &artists, false, opens_artists(ui, ctx), small);
    if let Some(notes) = ctx.notes {
        let (after, middle) = (text_left + links_width(ui, &artists, small), (top + child.min_rect().bottom()) / 2.0);
        between_rows::paint_numbers(ui, row.id.with("numbers"), notes, track, [after, title_right], middle, 12.5);
    }

    if wide {
        let album_rect = egui::Rect::from_min_max(
            egui::pos2(title_right + 16.0, rect.top()),
            egui::pos2(text_right, rect.bottom()),
        );
        let mut album_ui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(album_rect)
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
        );
        album_ui.add(
            egui::Label::new(RichText::new(track.album_title()).size(12.5).color(l.text_dim)).truncate(),
        );
    }
    artist
}

/// The small mark of a song's download beside its length.
fn download_mark(ui: &egui::Ui, center: egui::Pos2, status: Option<crate::download::Status>) {
    use crate::download::Status;
    let l = look();
    let painter = ui.painter();
    match status {
        None => {}
        Some(Status::Saved) => ui::paint_icon(painter, center, icons::ARROW_CIRCLE_DOWN, 13.0, l.accent, ui::fill_family()),
        Some(Status::Queued) => ui::paint_icon(painter, center, icons::CLOCK, 12.0, l.text_dim, egui::FontFamily::Proportional),
        Some(Status::Loading(f)) => {
            painter.circle_stroke(center, 5.5, egui::Stroke::new(1.5_f32, color::with_alpha(l.text_dim, 90)));
            let n = 24;
            let points: Vec<egui::Pos2> = (0..=n)
                .map(|i| {
                    let a = -std::f32::consts::FRAC_PI_2 + std::f32::consts::TAU * f.clamp(0.02, 1.0) * i as f32 / n as f32;
                    center + 5.5 * egui::vec2(a.cos(), a.sin())
                })
                .collect();
            painter.add(egui::Shape::line(points, egui::Stroke::new(1.8_f32, l.accent)));
            ui::repaint_in(ui.ctx(), Duration::from_millis(250));
        }
        Some(Status::Failed(why)) => {
            ui::paint_icon(painter, center, icons::WARNING_CIRCLE, 13.0, l.danger, egui::FontFamily::Proportional);
            let rect = egui::Rect::from_center_size(center, egui::vec2(16.0, 16.0));
            ui.interact(rect, ui.id().with(("dl_failed", center.x as i32, center.y as i32)), egui::Sense::hover()).on_hover_text(format!("Download failed: {why}"));
        }
    }
}

/// The album of a song, if it has a page (videos have none).
fn album_of(track: &Track) -> Option<Album> {
    let mut album = track.album.clone().filter(|a| a.id != 0)?;
    if album.artists.is_empty() {
        album.artists = track.artist_list();
    }
    Some(album)
}

fn underline(ui: &egui::Ui, rect: egui::Rect) {
    let y = rect.bottom() - 1.0;
    ui.painter().line_segment([egui::pos2(rect.left(), y), egui::pos2(rect.right(), y)], egui::Stroke::new(1.0_f32, look().text));
}

/// A song's title as a link to its album; also returns the album when it was clicked.
fn title_link(ui: &mut egui::Ui, title: impl Into<egui::WidgetText>, track: Option<&Track>, underlines: bool) -> (egui::Response, Option<Album>) {
    let label = egui::Label::new(title).truncate();
    let Some(album) = track.and_then(album_of) else {
        return (ui.add(label), None);
    };
    let resp = ui.add(label.sense(egui::Sense::click()));
    pointer_on_hover(&resp);
    if underlines && resp.hovered() {
        underline(ui, resp.rect);
    }
    let clicked = resp.clicked();
    (resp, clicked.then_some(album))
}

fn text_width(ui: &egui::Ui, text: impl Into<egui::WidgetText>) -> f32 {
    text.into().into_galley(ui, Some(egui::TextWrapMode::Extend), f32::INFINITY, egui::TextStyle::Body).size().x
}

/// Of all [`artist_links`].
fn links_width<T: Into<egui::WidgetText>>(ui: &egui::Ui, artists: &[Artist], text: impl Fn(&egui::Ui, &str) -> T) -> f32 {
    let names: f32 = artists.iter().map(|artist| text_width(ui, text(ui, &artist.name))).sum();
    names + artists.len().saturating_sub(1) as f32 * text_width(ui, text(ui, ", "))
}

/// Artist names as individual links; returns the artist that was clicked. Without room for all of them, the last
/// one ends in "…" or, unless `with_dots`, where the room does. Unless `are_links`, they are plain text.
fn artist_links<T: Into<egui::WidgetText>>(
    ui: &mut egui::Ui,
    artists: &[Artist],
    with_dots: bool,
    are_links: bool,
    text: impl Fn(&egui::Ui, &str) -> T,
) -> Option<Artist> {
    let mut clicked = None;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        ui.set_clip_rect(ui.clip_rect().intersect(ui.max_rect()));
        let with_dots = with_dots && links_width(ui, artists, &text) > ui.available_width() + 0.1;
        for (i, artist) in artists.iter().enumerate() {
            if i > 0 {
                ui.label(text(ui, ", "));
            }
            let rest = if i + 1 < artists.len() { ", …" } else { "" };
            let name = text_width(ui, text(ui, &artist.name));
            let is_last = with_dots && name + text_width(ui, text(ui, rest)) > ui.available_width();
            // Only a name that fits gets the rest: of a large text, `text` leaves out what cannot be seen, and it
            // knows that only for the name alone.
            let shown = if is_last && name <= ui.available_width() { text(ui, &format!("{}{rest}", artist.name)) } else { text(ui, &artist.name) };
            let label = egui::Label::new(shown);
            let label = if are_links { label.sense(egui::Sense::click()) } else { label };
            let resp = ui.add(if is_last { label.truncate() } else { label });
            if are_links {
                pointer_on_hover(&resp);
            }
            if are_links && resp.hovered() {
                underline(ui, resp.rect);
            }
            if resp.clicked() {
                clicked = Some(artist.clone());
            }
            if is_last {
                break;
            }
        }
    });
    clicked
}

/// Not with `consume_key`: that counts a key that is held down, and Shift, which is "Redo" in other apps.
fn takes_undo(ctx: &egui::Context) -> bool {
    let mut is_pressed = false;
    ctx.input_mut(|input| {
        input.events.retain(|event| {
            let egui::Event::Key { key: egui::Key::Z, pressed: true, repeat, modifiers, .. } = event else { return true };
            is_pressed |= modifiers.command && !modifiers.shift && !repeat;
            !modifiers.command
        });
    });
    is_pressed
}

/// Not with `consume_key`: that counts a key that is held down, and ignores an extra Shift or Alt.
fn takes_key(ctx: &egui::Context, key: egui::Key, modifiers: egui::Modifiers) -> bool {
    let mut is_pressed = false;
    ctx.input_mut(|input| {
        input.events.retain(|event| {
            let egui::Event::Key { key: of, pressed: true, repeat, modifiers: held, .. } = event else { return true };
            if *of != key || *held != modifiers {
                return true;
            }
            is_pressed |= !repeat;
            false
        });
    });
    is_pressed
}

const NAME_FIELD: &str = "create_name";

/// The answer is whether the name was confirmed, and whether "Cancel" was clicked.
fn playlist_name_dialog(ui: &mut egui::Ui, heading: &str, button: &str, text: &mut String) -> (bool, bool) {
    let resp = ui::above_buttons(ui, |ui| {
        ui.heading(heading);
        ui.add_space(8.0);
        let resp = ui::glass_input(ui, egui::Id::new(NAME_FIELD), text, "Playlist name", f32::INFINITY, 1, 15.0);
        if !resp.has_focus() && !resp.lost_focus() {
            resp.request_focus();
        }
        resp
    });
    let enter = resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
    ui.add_space(10.0);
    let ok = !text.trim().is_empty();
    let (done, cancel) = ui::two_buttons(ui, button.into(), ok, "Cancel");
    ((done || enter) && ok, cancel)
}

/// One import entry: checkbox, TIDAL match and status. True when clicked.
fn import_row(
    ui: &mut egui::Ui,
    textures: &Textures,
    item: &ImportItem,
    want: &mut Vec<String>,
) -> bool {
    let l = look();
    let (rect, resp) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 54.0), egui::Sense::click());
    let selectable = item.found.is_some();
    if selectable {
        pointer_on_hover(&resp);
        if resp.hovered() {
            ui.painter().rect_filled(rect, l.round(10.0), l.card);
        }
    }
    let mid = rect.center().y;
    let (glyph, family, color) = if item.selected {
        (icons::CHECK_SQUARE, ui::fill_family(), l.accent)
    } else {
        (icons::SQUARE, egui::FontFamily::Proportional, if selectable { l.text_dim } else { l.line })
    };
    ui::paint_icon(ui.painter(), egui::pos2(rect.left() + 22.0, mid), glyph, 21.0, color, family);

    let cover_rect = egui::Rect::from_center_size(egui::pos2(rect.left() + 66.0, mid), egui::vec2(40.0, 40.0));
    let url = item.found.as_ref().and_then(|t| t.cover_url(COVER_ROW));
    paint_cover(ui, textures, url.as_deref(), cover_rect);
    if let Some(u) = url {
        want.push(u);
    }

    let text_rect = egui::Rect::from_min_max(
        egui::pos2(rect.left() + 98.0, rect.top() + 7.0),
        egui::pos2((rect.right() - 130.0).max(rect.left() + 99.0), rect.bottom() - 7.0),
    );
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(text_rect)
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    child.spacing_mut().item_spacing.y = 1.0;
    let dim = if selectable { l.text } else { l.text_dim };
    let (title, sub) = match &item.found {
        Some(t) if !item.sure => (
            t.title.clone(),
            format!("Spotify: {} – {}", item.src.title, item.src.artists),
        ),
        Some(t) => (t.title.clone(), t.artist_name()),
        None => (item.src.title.clone(), item.src.artists.clone()),
    };
    child.add(egui::Label::new(RichText::new(title).size(14.5).color(dim)).truncate());
    let sub_color = if item.found.is_some() && !item.sure { l.warn } else { l.text_dim };
    child.add(egui::Label::new(RichText::new(sub).size(12.5).color(sub_color)).truncate());

    let (status, status_color) = match (&item.found, item.checked, item.sure) {
        (Some(_), _, true) => ("sure", l.ok),
        (Some(_), _, false) => ("unsure", l.warn),
        (None, true, _) => ("not found", l.danger),
        (None, false, _) => ("searching…", l.text_dim),
    };
    ui.painter().text(
        egui::pos2(rect.right() - 14.0, mid),
        egui::Align2::RIGHT_CENTER,
        status,
        egui::FontId::proportional(12.5),
        status_color,
    );
    resp.clicked() && selectable
}

fn section_title(ui: &mut egui::Ui, title: &str) {
    ui.add_space(18.0);
    ui.label(ui::display(RichText::new(title).size(20.0)));
    ui.add_space(6.0);
}

fn album_kind(album: &Album) -> &'static str {
    match album.kind.as_deref() {
        Some("EP") => "EP",
        Some("SINGLE") => "Single",
        _ => "Album",
    }
}

fn is_mix_section(playlists: &[Playlist]) -> bool {
    playlists.first().is_some_and(|first| first.uuid.starts_with("mix:"))
}

fn menu_item(ui: &mut egui::Ui, icon: &str, label: &str) -> egui::Response {
    let l = look();
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 34.0), egui::Sense::click());
    pointer_on_hover(&resp);
    if resp.hovered() {
        ui.painter().rect_filled(rect, l.round(8.0), l.card_hover);
    }
    ui::paint_icon(
        ui.painter(),
        egui::pos2(rect.left() + 22.0, rect.center().y),
        icon,
        17.0,
        l.text_dim,
        egui::FontFamily::Proportional,
    );
    ui.painter().text(
        egui::pos2(rect.left() + 42.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        label,
        egui::FontId::proportional(14.5),
        l.text,
    );
    resp
}

/// The green-to-cyan "liked songs" tile with a heart.
fn liked_art(ui: &mut egui::Ui, size: f32) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(size, size), egui::Sense::hover());
    paint_liked_art(ui, rect, look().round(12.0), 0);
    resp
}

/// The font texture keeps every size that a letter was drawn in. A tile of the wall can be large and changes
/// with the window, so its heart grows in steps and ends at 200 pixels.
fn heart_size(cover: f32, pixels_per_point: f32) -> f32 {
    let size = cover * 0.46;
    if size <= 67.0 { size } else { ((size / 8.0).floor() * 8.0).min(200.0 / pixels_per_point) }
}

/// The "liked songs" tile (the wallpaper's colours) with a heart, with rounded corners
/// like every other cover (so hover overlays line up with it).
/// `dim`: black overlay strength (0‥255), baked into the colours so it covers
/// exactly the same area as the art, down to the last edge pixel.
fn paint_liked_art(ui: &egui::Ui, rect: egui::Rect, radius: egui::CornerRadius, dim: u8) {
    let painter = ui.painter();
    ui::note_cover(ui, rect, radius);
    // the tile wears the colours of the wallpaper, so it follows the song like everything else
    let [a, mid, b] = ui::liked_colors();
    // colour at a point: bilinear blend of the four corner colours
    let color_at = |p: egui::Pos2, dim: u8| {
        let u = ((p.x - rect.left()) / rect.width()).clamp(0.0, 1.0);
        let v = ((p.y - rect.top()) / rect.height()).clamp(0.0, 1.0);
        let lerp = |x: Color32, y: Color32, t: f32| {
            Color32::from_rgb(
                (f32::from(x.r()) + (f32::from(y.r()) - f32::from(x.r())) * t) as u8,
                (f32::from(x.g()) + (f32::from(y.g()) - f32::from(x.g())) * t) as u8,
                (f32::from(x.b()) + (f32::from(y.b()) - f32::from(x.b())) * t) as u8,
            )
        };
        let c = lerp(lerp(a, mid, u), lerp(mid, b, u), v);
        let keep = 1.0 - f32::from(dim) / 255.0;
        Color32::from_rgb((f32::from(c.r()) * keep) as u8, (f32::from(c.g()) * keep) as u8, (f32::from(c.b()) * keep) as u8)
    };
    // outline of the rounded rectangle, as a fan around the centre
    let r = f32::from(radius.nw).min(rect.width() * 0.5);
    let corners = [
        (egui::pos2(rect.right() - r, rect.top() + r), -90.0f32),
        (egui::pos2(rect.right() - r, rect.bottom() - r), 0.0),
        (egui::pos2(rect.left() + r, rect.bottom() - r), 90.0),
        (egui::pos2(rect.left() + r, rect.top() + r), 180.0),
    ];
    let mut outline = Vec::new();
    for (centre, start) in corners {
        for step in 0..=8 {
            let angle = (start + step as f32 * 90.0 / 8.0).to_radians();
            outline.push(centre + egui::vec2(angle.cos(), angle.sin()) * r);
        }
    }
    let mut mesh = egui::Mesh::default();
    mesh.colored_vertex(rect.center(), color_at(rect.center(), dim));
    for p in &outline {
        mesh.colored_vertex(*p, color_at(*p, dim));
    }
    let n = outline.len() as u32;
    for i in 0..n {
        mesh.add_triangle(0, 1 + i, 1 + (i + 1) % n);
    }
    painter.add(egui::Shape::mesh(mesh));
    let heart = look().ink_on_cover(look().on_accent, color_at(rect.center(), 0));
    ui::paint_icon(painter, rect.center(), icons::HEART, heart_size(rect.width(), ui.pixels_per_point()), heart, ui::fill_family());
}

/// Round play/pause button drawn over covers.
fn overlay_play(ui: &mut egui::Ui, center: egui::Pos2, radius: f32, pause: bool, id: egui::Id) -> egui::Response {
    let rect = egui::Rect::from_center_size(center, egui::vec2(radius * 2.0, radius * 2.0));
    let resp = ui.interact(rect, id, egui::Sense::click());
    pointer_on_hover(&resp);
    let r = if resp.hovered() { radius + 1.5 } else { radius };
    let painter = ui.painter();
    ui::disc(painter, center + egui::vec2(0.0, 1.5), r, Color32::from_black_alpha(70));
    ui::disc(painter, center, r, look().accent);
    let glyph = if pause { icons::PAUSE } else { icons::PLAY };
    ui::paint_icon(painter, center, glyph, radius * 0.95, look().on_accent, ui::fill_family());
    resp
}

/// Bars shown by the playing indicator.
const VIZ_BARS: usize = 5;

/// Condense the analyser's log-spaced spectrum (dB) into a few 0‥1 bar heights.
///
/// `reference` is an automatic gain: the loudest recent bar level, falling
/// slowly, so quiet and loud tracks both use the full height without pinning.
fn viz_bars(spectrum: &[f32; crate::eq::SPEC_BINS], reference: &mut f32, dt: f32) -> [f32; VIZ_BARS] {
    const RANGE_DB: f32 = 30.0;
    let per_bar = crate::eq::SPEC_BINS / VIZ_BARS;
    let mut levels = [0.0_f32; VIZ_BARS];
    let mut loudest = -100.0_f32;
    for (i, level) in levels.iter_mut().enumerate() {
        let group = &spectrum[i * per_bar..(i + 1) * per_bar];
        // mean level of the group (not its peak), with a mild treble lift
        *level = group.iter().sum::<f32>() / group.len() as f32 + i as f32 * 2.5;
        loudest = loudest.max(*level);
    }
    // jump up to new peaks, fall ~4 dB/s
    *reference = if loudest > *reference { loudest } else { (*reference - 4.0 * dt).max(loudest.max(-90.0)) };
    let mut bars = [0.0; VIZ_BARS];
    for (bar, level) in bars.iter_mut().zip(levels) {
        let t = ((level - (*reference - RANGE_DB)) / RANGE_DB).clamp(0.0, 1.0);
        *bar = t * t;
    }
    bars
}

/// A small live spectrum: "this is playing". Paused shows flat, low bars.
fn playing_bars(ui: &egui::Ui, center: egui::Pos2, height: f32, color: Color32, bars: &[f32; VIZ_BARS], live: bool) {
    let step = height * 0.3;
    for (i, level) in bars.iter().enumerate() {
        let h = height * if live { 0.12 + 0.88 * level } else { 0.14 };
        let x = center.x + (i as f32 - (VIZ_BARS as f32 - 1.0) / 2.0) * step;
        ui.painter().rect_filled(
            egui::Rect::from_min_max(
                egui::pos2(x - height * 0.09, center.y + height * 0.5 - h),
                egui::pos2(x + height * 0.09, center.y + height * 0.5),
            ),
            look().round(1.0),
            color,
        );
    }
    if live {
        ui::repaint_in(ui.ctx(), Duration::from_millis(33));
    }
}

fn playlist_menu(ui: &mut egui::Ui, st: &CardState, action: &mut Option<PlAction>) {
    ui.set_min_width(190.0);
    let (play_icon, play_label) = if st.playing_here && st.playing {
        (icons::PAUSE, "Pause")
    } else {
        (icons::PLAY, "Play")
    };
    if ui.button(format!("{play_icon}  {play_label}")).clicked() {
        *action = Some(PlAction::Play);
        ui.close_menu();
    }
    let entry = |ui: &mut egui::Ui, action: &mut Option<PlAction>, icon: &str, label: &str, chosen: PlAction| {
        if ui.button(format!("{icon}  {label}")).clicked() {
            *action = Some(chosen);
            ui.close_menu();
        }
    };
    entry(ui, action, icons::SHUFFLE, "Shuffle", PlAction::Shuffle);
    entry(ui, action, icons::PLUS, "Add to queue", PlAction::Queue);
    if !st.uuid.starts_with("artist:") {
        let add_to = ui.menu_button(format!("{}  Add to playlist", icons::LIST_PLUS), |ui| add_to_playlist_menu(ui, st.playlists, Some(st.uuid)));
        if let Some(chosen) = add_to.inner.flatten() {
            *action = Some(match chosen {
                Chosen::New => PlAction::AddToNew,
                Chosen::Existing { uuid, title } => PlAction::AddTo(playlist_edit::Into::Existing { uuid, title }),
            });
        }
    }
    entry(ui, action, icons::FOLDER_OPEN, "Open", PlAction::Open);
    match st.mix {
        Some(true) => entry(ui, action, icons::VINYL_RECORD, "Turn Mix off", PlAction::Mix(false)),
        Some(false) => entry(ui, action, icons::VINYL_RECORD, "Turn Mix on", PlAction::Mix(true)),
        None => {}
    }
    let (add, remove) = if st.uuid.starts_with("artist:") { ("Follow", "Stop following") } else { ("Add to library", "Remove from library") };
    match st.saved {
        Some(true) => entry(ui, action, icons::HEART, remove, PlAction::Save(false)),
        Some(false) => entry(ui, action, icons::HEART, add, PlAction::Save(true)),
        None => {}
    }
    match st.download {
        Some(true) => entry(ui, action, icons::TRASH, "Remove download", PlAction::Download(false)),
        Some(false) => entry(ui, action, icons::DOWNLOAD_SIMPLE, "Download", PlAction::Download(true)),
        None => {}
    }
    if st.shareable {
        ui.separator();
        let mut target = None;
        ui.menu_button(format!("{}  Share", icons::SHARE_NETWORK), |ui| share_menu(ui, &mut target));
        if let Some(t) = target {
            *action = Some(PlAction::Share(t));
        }
    }
    if st.own {
        ui.separator();
        if ui.button(format!("{}  Edit details", icons::PENCIL_SIMPLE)).clicked() {
            *action = Some(PlAction::Edit);
            ui.close_menu();
        }
        if ui
            .button(RichText::new(format!("{}  Delete", icons::TRASH)).color(look().danger))
            .clicked()
        {
            *action = Some(PlAction::Delete);
            ui.close_menu();
        }
    }
}

fn side_by_side(ui: &mut egui::Ui, wraps: bool, add: impl FnOnce(&mut egui::Ui)) {
    if wraps { ui.horizontal_wrapped(add) } else { ui.horizontal(add) };
}

/// Room for something with a menu. When a list changes under the open menu, it closes instead of going over to
/// what takes this place.
fn allocate_for(ui: &mut egui::Ui, size: egui::Vec2, owner: egui::Id) -> (egui::Rect, egui::Response) {
    let (place, rect) = ui.allocate_space(size);
    (rect, ui.interact(rect, place.with(owner), egui::Sense::click()))
}

/// A square media card (album, playlist, mix) or a round one (artist).
fn media_card(
    ui: &mut egui::Ui,
    textures: &Textures,
    url: Option<&str>,
    liked: bool,
    round: bool,
    title: &str,
    subtitle: &str,
    st: &CardState,
) -> Option<PlAction> {
    let l = look();
    let card_w = 176.0;
    let img = card_w - 32.0;
    let (rect, resp) = allocate_for(ui, egui::vec2(card_w, img + 74.0), st.id);
    pointer_on_hover(&resp);
    let hovered = ui::is_pointed_at(ui, rect);
    // In the flood there is no card, and the cover begins where the texts and song rows do.
    let inset = if l.is_flooded { 0.0 } else { 16.0 };
    if hovered && !l.is_flooded {
        ui.painter().rect_filled(rect, l.round(14.0), l.card);
    }
    let art = egui::Rect::from_min_size(rect.min + egui::vec2(inset, 14.0), egui::vec2(img, img));
    if liked {
        paint_liked_art(ui, art, l.round(12.0), 0);
    } else {
        paint_cover_r(ui, textures, url, art, if round { l.disc(img / 2.0) } else { l.round(12.0) });
    }

    let mut action = None;
    let btn_center = egui::pos2(art.right() - 26.0, art.bottom() - 26.0);
    if hovered {
        let pause = st.playing_here && st.playing;
        if overlay_play(ui, btn_center, 20.0, pause, resp.id.with("play")).clicked() {
            action = Some(PlAction::Play);
        }
    } else if st.playing_here {
        ui::disc(ui.painter(), btn_center, 17.0, l.accent);
        playing_bars(ui, btn_center, 17.0, l.on_accent, &st.bars, st.playing);
    }

    let text_rect = egui::Rect::from_min_max(
        egui::pos2(art.left(), art.bottom() + 8.0),
        egui::pos2(art.right() + 4.0, rect.bottom() - 4.0),
    );
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(text_rect)
            .layout(egui::Layout::top_down(if round { egui::Align::Center } else { egui::Align::Min })),
    );
    child.spacing_mut().item_spacing.y = 1.0;
    let t = ui::strong(RichText::new(title).size(13.5));
    child.add(egui::Label::new(if st.playing_here { t.color(l.accent) } else { t }).truncate());
    child.add(egui::Label::new(RichText::new(subtitle).size(12.0).color(l.text_dim)).truncate());

    resp.context_menu(|ui| with_look(popup_look(), || playlist_menu(ui, st, &mut action)));
    if action.is_none() && resp.clicked() {
        action = Some(PlAction::Open);
    }
    action
}

/// Something different on every call (the clock's sub-second part).
fn clock_seed() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_nanos() as u64)
}

/// Screenshot runs (debug builds): `OXYTIDE_SHOT_CLICK=x,y[,right|,down|,press|,release|,move];x,y…` clicks at these
/// points (or turns the wheel down there, or only presses, lets go or goes there, for a drag) one after the other, the first 4 s after the start,
/// then every 1.5 s.
#[cfg(debug_assertions)]
fn shot_clicks(input: &mut egui::RawInput) {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    static STEP: AtomicUsize = AtomicUsize::new(0);
    let Ok(spec) = std::env::var("OXYTIDE_SHOT_CLICK") else { return };
    // the last one: whether it presses and lets go
    type Click = (egui::Pos2, Option<(egui::PointerButton, [bool; 2])>);
    let clicks: Vec<Click> = spec
        .split(';')
        .filter_map(|c| {
            let mut p = c.split(',');
            let (x, y) = (p.next()?.trim().parse().ok()?, p.next()?.trim().parse().ok()?);
            let button = match p.next().map(str::trim) {
                Some("right") => Some((egui::PointerButton::Secondary, [true, true])),
                Some("press") => Some((egui::PointerButton::Primary, [true, false])),
                Some("release") => Some((egui::PointerButton::Primary, [false, true])),
                Some("move") => Some((egui::PointerButton::Primary, [false, false])),
                Some("down") => None,
                _ => Some((egui::PointerButton::Primary, [true, true])),
            };
            Some((egui::pos2(x, y), button))
        })
        .collect();
    let elapsed = START.get_or_init(Instant::now).elapsed().as_secs_f32();
    let step = STEP.load(Ordering::Relaxed);
    let Some(&(pos, button)) = clicks.get(step / 3) else { return };
    if elapsed < 4.0 + 1.5 * (step / 3) as f32 {
        return;
    }
    // the pointer gets there first (a jump would count as a fling), then presses and releases
    input.events.push(egui::Event::PointerMoved(pos));
    match button {
        Some((button, wanted)) if !step.is_multiple_of(3) => {
            if wanted[step % 3 - 1] {
                input.events.push(egui::Event::PointerButton { pos, button, pressed: step % 3 == 1, modifiers: input.modifiers });
            }
        }
        None if step % 3 == 1 => {
            input.events.push(egui::Event::MouseWheel { unit: egui::MouseWheelUnit::Point, delta: egui::vec2(0.0, -800.0), modifiers: input.modifiers });
        }
        _ => {}
    }
    STEP.store(step + 1, Ordering::Relaxed);
}

/// A pseudo-random number in `0..n` (`0` for `n <= 1`).
/// Where to continue a song from after a restart: not for the first seconds (just start over) and
/// not for the last ones (it was over).
fn resume_position(saved: f64, duration: u32) -> Option<f64> {
    (duration > 0 && saved.is_finite() && saved > 2.0 && saved < f64::from(duration) - 3.0).then_some(saved)
}

/// 1.4 GB, 320 MB …
fn human_bytes(bytes: u64) -> String {
    let b = bytes as f64;
    if b >= 1e9 {
        format!("{:.1} GB", b / 1e9)
    } else if b >= 1e6 {
        format!("{:.0} MB", b / 1e6)
    } else if b >= 1e3 {
        format!("{:.0} kB", b / 1e3)
    } else {
        format!("{bytes} B")
    }
}

/// Lines for the empty search field.
const SEARCH_HINTS: &[&str] = &[
    "What do you want to listen to?",
    "Search songs, artists, albums…",
    "Paste a Spotify, YouTube or TIDAL link…",
    "What's stuck in your head today?",
    "Find your next favourite song…",
    "Who are we listening to?",
    "Type a song, an artist, a mood…",
    "Looking for a vibe?",
    "Drop a link and I'll find it on TIDAL…",
    "Start typing, the music will follow…",
    "What's the soundtrack for right now?",
    "That one song you can't remember…",
    "Search the whole catalogue…",
    "An artist you've never heard of?",
    "Playlist for a late night drive?",
    "Name a song, any song…",
    "Something loud? Something quiet?",
    "Search, paste, press Enter…",
    "Hum it in your head, then type it…",
    "What was that chorus again?",
    "Find a song for this moment…",
    "Turn it up: what's next?",
    "Your next obsession is one search away…",
    "Albums, tracks, artists, playlists…",
    "Fresh ears? Try a new genre…",
    "Ready when you are…",
    "Press / to search from anywhere…",
    "Which era of music today?",
    "Search for a feeling…",
    "Let's find something good…",
];

/// A search hint other than `last` (`usize::MAX`: none yet).
fn next_search_hint(last: usize) -> usize {
    let n = SEARCH_HINTS.len();
    let mut pick = random_below(n);
    if pick == last {
        pick = (pick + 1 + random_below(n - 1)) % n;
    }
    pick
}

fn random_below(n: usize) -> usize {
    if n <= 1 {
        return 0;
    }
    let mixed = clock_seed().wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
    (mixed >> 33) as usize % n
}

fn ellipsize(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        text.to_string()
    } else {
        let mut s: String = text.chars().take(max.saturating_sub(1)).collect();
        s.push('…');
        s
    }
}

/// May `target` be handed to the desktop to open? Web pages, and folders of our own (the themes
/// folder); never other schemes (`file:`, `javascript:`, custom handlers) that a link in release
/// notes or a theme could name.
fn openable(target: &str) -> bool {
    if let Ok(url) = reqwest::Url::parse(target) {
        if matches!(url.scheme(), "https" | "http") && url.host_str().is_some_and(|h| !h.is_empty()) {
            return true;
        }
    }
    let path = std::path::Path::new(target);
    path.is_absolute() && path.is_dir()
}

pub(crate) fn open_url(url: &str) {
    if !openable(url) {
        // the scheme only: the rest of an address can carry tokens
        let scheme = url.split_once(':').map_or("?", |(s, _)| s);
        log::warn!("not opening a {scheme:?} address: only web pages and folders are opened");
        return;
    }
    #[cfg(test)]
    OPENED.with_borrow_mut(|opened| opened.push(url.to_owned()));
    #[cfg(not(test))]
    hand_over(url);
}

#[cfg(test)]
thread_local! {
    /// What a test would have opened.
    pub(crate) static OPENED: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
}

#[cfg(not(test))]
fn hand_over(url: &str) {
    #[cfg(target_os = "linux")]
    let child = std::process::Command::new("xdg-open").arg(url).spawn();
    #[cfg(target_os = "macos")]
    let child = std::process::Command::new("open").arg(url).spawn();
    #[cfg(target_os = "windows")]
    let child = {
        // The URL goes straight to the shell's default browser handler: no
        // console window, and `&` in the query is not taken for a command separator.
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        std::process::Command::new("rundll32")
            .args(["url.dll,FileProtocolHandler", url])
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
    };
    match child {
        // collect the helper when it ends, so it does not linger as a zombie
        Ok(mut child) => {
            std::thread::spawn(move || child.wait());
        }
        Err(e) => log::warn!("could not open a link: {e}"),
    }
}

#[cfg(test)]
mod open_tests {
    #[test]
    fn opens_only_web_pages_and_folders() {
        assert!(super::openable("https://tidal.com/browse/track/1"));
        assert!(super::openable("http://example.com/"));
        assert!(super::openable(&std::env::temp_dir().to_string_lossy()));
        for bad in ["file:///etc/passwd", "javascript:alert(1)", "smb://host/share", "tidal://x", "https://", "relative/dir", "/no/such/folder/here"] {
            assert!(!super::openable(bad), "{bad}");
        }
    }
}

#[cfg(all(test, target_os = "linux"))]
mod notify_tests {
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    use super::{in_turn, notify_body};

    /// The last one stays on the screen, so a slow one must not be overtaken.
    #[test]
    fn one_leaves_after_the_other_and_nobody_waits_for_it() {
        let (done, left) = mpsc::channel();
        let queue = in_turn(move |(name, takes): (u8, u64)| {
            std::thread::sleep(Duration::from_millis(takes));
            done.send(name).unwrap();
        });
        let began = Instant::now();
        for item in [(1, 300), (2, 100), (3, 0)] {
            queue.send(item).unwrap();
        }
        assert!(began.elapsed() < Duration::from_millis(100), "the sender waited");
        let order: Vec<_> = (0..3).map(|_| left.recv_timeout(Duration::from_secs(5)).unwrap()).collect();
        assert_eq!(order, [1, 2, 3]);
    }

    /// The body is markup to notification daemons, and `notify-send` reads backslash escapes in it.
    #[test]
    fn a_title_in_the_body_stays_as_it_is_written() {
        assert_eq!(notify_body(r"Tom & Jerry <Live> AC\DC"), r"Tom &amp; Jerry &lt;Live&gt; AC\\DC");
        assert_eq!(notify_body("Song 2 – Artist 2"), "Song 2 – Artist 2");
    }
}

#[cfg(test)]
mod desktop_tests {
    use eframe::egui::vec2;

    use super::jam::tests::in_jam;
    use super::test_app::TestApp;
    use crate::config::RepeatMode;
    use crate::jam::room::Op;
    use crate::system::{Controls, SysEvent};

    fn asks(test: &mut TestApp, event: SysEvent) {
        test.app.system.ask(event);
        test.frame(vec![]);
    }

    #[test]
    fn the_desktop_sets_volume_shuffle_and_repeat() {
        let mut test = TestApp::new(vec2(1440.0, 900.0));
        asks(&mut test, SysEvent::SetVolume(0.3));
        asks(&mut test, SysEvent::SetShuffle(true));
        asks(&mut test, SysEvent::SetRepeat(RepeatMode::One));
        let set = Controls { volume: 0.3, shuffle: true, repeat: RepeatMode::One };
        assert_eq!((test.app.cfg.volume, test.app.cfg.shuffle, test.app.cfg.repeat), (0.3, true, RepeatMode::One));
        assert_eq!(test.app.system.controls(), Some(set));
        asks(&mut test, SysEvent::SetShuffle(false));
        assert!(!test.app.cfg.shuffle && test.app.shuffle_order.is_empty());
    }

    #[test]
    fn shuffle_that_is_on_already_keeps_its_order() {
        let mut test = TestApp::new(vec2(1440.0, 900.0));
        test.app.toggle_shuffle();
        test.app.shuffle_order = vec![1, 3, 0, 2];
        asks(&mut test, SysEvent::SetShuffle(true));
        assert_eq!(test.app.shuffle_order, [1, 3, 0, 2]);
    }

    #[test]
    fn the_desktop_hears_of_a_change_in_the_app() {
        let mut test = TestApp::new(vec2(1440.0, 900.0));
        test.frame(vec![]);
        test.app.set_volume(0.7);
        test.app.toggle_shuffle();
        test.app.set_repeat(RepeatMode::All);
        test.frame(vec![]);
        assert_eq!(test.app.system.controls(), Some(Controls { volume: 0.7, shuffle: true, repeat: RepeatMode::All }));
    }

    #[test]
    fn in_a_jam_the_desktop_asks_the_room() {
        let (mut test, mut ops) = in_jam(3);
        asks(&mut test, SysEvent::SetShuffle(false));
        assert_eq!(ops().len(), 0, "the room does not shuffle already");
        asks(&mut test, SysEvent::SetShuffle(true));
        assert!(matches!(ops()[..], [Op::SetShuffle { on: true, .. }]));
        asks(&mut test, SysEvent::SetRepeat(RepeatMode::All));
        assert!(matches!(ops()[..], [Op::SetRepeat(RepeatMode::All)]));
        assert_eq!((test.app.cfg.shuffle, test.app.cfg.repeat), (false, RepeatMode::Off));
        let room = test.app.system.controls().unwrap();
        assert_eq!((room.shuffle, room.repeat), (false, RepeatMode::Off), "the room has not answered yet");
    }
}

/// Debug builds only: `OXYTIDE_SHOT=out.png` saves a screenshot of the app
/// window after a few seconds and quits. `OXYTIDE_SHOT_SEARCH=<text>` types
/// a search first; `OXYTIDE_SHOT_SETTINGS`, `_NOW` and `_QUEUE` open the
/// settings, the full-screen player and the queue; `_PLAY` pretends to play,
/// `_ARTIST=<id>` opens an artist page and `_PROFILE` the profile menu.
/// `_MIX=<n>` opens the editor for the transition from song `n` of the opened
/// playlist, counted from 0, to the one after it.
#[cfg(debug_assertions)]
mod debug_shot {
    use std::time::{Duration, Instant};

    use eframe::egui;

    use crate::ui;

    #[derive(Default)]
    pub struct Shot {
        pub path: Option<String>,
        pub search: Option<String>,
        pub settings: bool,
        pub now: bool,
        pub queue: bool,
        pub play: bool,
        /// `OXYTIDE_SHOT_OPEN=<n>`: open the n-th playlist of the library (0 = liked songs).
        pub open: Option<usize>,
        /// `OXYTIDE_SHOT_AT=<seconds>`: where in the song the demo pretends to be.
        pub at: f64,
        pub mix: Option<usize>,
        pub started_play: bool,
        /// `OXYTIDE_SHOT_MOUSE=0.8,0.3`: the mouse over the full-screen cover, as a fraction of it.
        pub mouse: Option<(f32, f32)>,
        /// `OXYTIDE_SHOT_SKIP=<seconds>`: skip to the next song after this long (shows the liquid).
        pub skip_at: Option<f32>,
        pub skipped: bool,
        pub skip_by: usize,
        pub artist: Option<u64>,
        pub profile: bool,
        /// `OXYTIDE_SHOT_SIDEBAR=open|closed`
        pub sidebar: Option<bool>,
        /// `OXYTIDE_SHOT_WALL=<0..1>`: open the wall this far.
        pub wall: Option<f32>,
        pub started: Option<Instant>,
        pub requested: bool,
        pub prepared: bool,
    }

    impl Shot {
        pub fn from_env() -> Self {
            Self {
                path: std::env::var("OXYTIDE_SHOT").ok(),
                search: std::env::var("OXYTIDE_SHOT_SEARCH").ok(),
                settings: std::env::var("OXYTIDE_SHOT_SETTINGS").is_ok(),
                now: std::env::var("OXYTIDE_SHOT_NOW").is_ok(),
                queue: std::env::var("OXYTIDE_SHOT_QUEUE").is_ok(),
                play: std::env::var("OXYTIDE_SHOT_PLAY").is_ok(),
                open: std::env::var("OXYTIDE_SHOT_OPEN").ok().and_then(|v| v.parse().ok()),
                mouse: std::env::var("OXYTIDE_SHOT_MOUSE").ok().and_then(|v| {
                    let (a, b) = v.split_once(',')?;
                    Some((a.parse().ok()?, b.parse().ok()?))
                }),
                skip_by: std::env::var("OXYTIDE_SHOT_SKIPBY").ok().and_then(|v| v.parse().ok()).unwrap_or(1),
                skip_at: std::env::var("OXYTIDE_SHOT_SKIP").ok().and_then(|v| v.parse().ok()),
                at: std::env::var("OXYTIDE_SHOT_AT").ok().and_then(|v| v.parse().ok()).unwrap_or(0.0),
                mix: std::env::var("OXYTIDE_SHOT_MIX").ok().and_then(|v| v.parse().ok()),
                artist: std::env::var("OXYTIDE_SHOT_ARTIST").ok().and_then(|v| v.parse().ok()),
                profile: std::env::var("OXYTIDE_SHOT_PROFILE").is_ok(),
                sidebar: std::env::var("OXYTIDE_SHOT_SIDEBAR").ok().map(|v| v == "open"),
                wall: std::env::var("OXYTIDE_SHOT_WALL").ok().and_then(|v| v.parse().ok()),
                ..Default::default()
            }
        }
    }

    impl super::App {
        pub(super) fn debug_shot(&mut self, ctx: &egui::Context) {
            let path = self.shot.path.clone();
            if path.is_none() && !crate::demo::enabled() {
                return;
            }
            let started = *self.shot.started.get_or_insert_with(Instant::now);
            if !self.shot.prepared && started.elapsed() > Duration::from_secs(2) {
                self.shot.prepared = true;
                // `OXYTIDE_SHOT_SCALE=1.25`: the interface size
                if let Some(scale) = std::env::var("OXYTIDE_SHOT_SCALE").ok().and_then(|v| v.parse().ok()) {
                    ctx.set_zoom_factor(scale);
                }
                // `OXYTIDE_SHOT_WINAMP=builtin|<skin.wsz>`, `OXYTIDE_SHOT_WINAMP_OPTS=double,shade,noeq,nopl,scope,remaining,menu`
                if let Ok(skin) = std::env::var("OXYTIDE_SHOT_WINAMP") {
                    if skin != "builtin" {
                        match crate::winamp::install(std::path::Path::new(&skin)) {
                            Ok(name) => self.cfg.winamp.skin = name,
                            Err(e) => log::warn!("shot skin: {e:#}"),
                        }
                    }
                    let opts = std::env::var("OXYTIDE_SHOT_WINAMP_OPTS").unwrap_or_default();
                    let w = &mut self.cfg.winamp;
                    w.double = opts.contains("double");
                    w.shade = opts.contains("shade");
                    w.equalizer = !opts.contains("noeq");
                    w.playlist = !opts.contains("nopl");
                    w.remaining = opts.contains("remaining");
                    if opts.contains("scope") {
                        w.vis = crate::config::VisMode::Oscilloscope;
                    }
                    self.cfg.eq.apply_gains(&[5.0, 4.0, 2.0, 0.0, -2.0, -1.0, 1.0, 3.0, 4.5, 5.0]);
                    self.cfg.eq.enabled = true;
                    self.enter_winamp(ctx);
                    if opts.contains("menu") {
                        if let Some(view) = self.winamp.as_mut() {
                            view.show_options(egui::pos2(12.0, 10.0));
                        }
                    }
                }
                if let Some(q) = self.shot.search.clone() {
                    self.search_query = q;
                    self.perform_search(false);
                    self.focus_search(ctx);
                }
                if let Ok(mode) = std::env::var("OXYTIDE_SHOT_LOGIN") {
                    // the sign-in screen (`code`: with a device code, `busy`: preparing)
                    self.user = None;
                    self.login_busy = mode == "busy";
                    if mode == "code" {
                        self.device_code = Some(super::DeviceCode {
                            user_code: "KQ7XM".into(),
                            uri: "https://link.tidal.com/KQ7XM".into(),
                            uri_complete: None,
                        });
                    }
                }
                if std::env::var_os("OXYTIDE_SHOT_EDIT").is_some() {
                    if let Some(pl) = self.playlists.iter().find(|p| p.uuid != super::LIKED_UUID).cloned() {
                        self.apply_pl_action(pl, super::PlAction::Edit);
                    }
                }
                self.settings_tab = match std::env::var("OXYTIDE_SHOT_TAB").as_deref() {
                    Ok("equalizer") => super::SettingsTab::Equalizer,
                    Ok("appearance") => super::SettingsTab::Appearance,
                    Ok("discord") => super::SettingsTab::Discord,
                    Ok("scrobbling") => super::SettingsTab::Scrobbling,
                    Ok("overlay") => super::SettingsTab::Overlay,
                    Ok("system") => super::SettingsTab::System,
                    Ok("downloads") => super::SettingsTab::Downloads,
                    Ok("jam") => super::SettingsTab::Jam,
                    Ok("shortcuts") => super::SettingsTab::Shortcuts,
                    Ok("account") => super::SettingsTab::Account,
                    _ => self.settings_tab,
                };
                if let Some(n) = self.shot.open {
                    if let Some(pl) = self.playlists_of_all(n..n + 1).pop() {
                        self.open_playlist_from(&pl);
                    }
                }
                if let Ok(filter) = std::env::var("OXYTIDE_SHOT_FILTER") {
                    self.list_filter = filter;
                }
                self.settings_open = self.shot.settings;
                self.now_open = self.shot.now;
                self.queue_open = self.shot.queue;
                if self.shot.queue && self.queue_is_in_drawer() {
                    self.open_drawer(super::pieces::Drawer::Queue);
                }
                self.profile_menu_open = self.shot.profile;
                self.wall.is_open |= self.shot.wall.is_some();
                // `OXYTIDE_SHOT_JAMTAB`: the queue panel on its jam tab (once a jam is on)
                self.jam_tab = std::env::var_os("OXYTIDE_SHOT_JAMTAB").is_some();
                match std::env::var("OXYTIDE_SHOT_DIALOG").as_deref() {
                    Ok("jamjoin") => self.dialog = Some(super::Dialog::JamJoin { code: "7K3M-Q9XA-B2CD-".into(), server: self.cfg.jam_server().to_string(), error: None }),
                    Ok("jamname") => self.dialog = Some(super::Dialog::JamName { name: String::new(), then: super::jam::JamIntent::Start { server: self.cfg.jam_server().to_string(), settings: crate::jam::room::Settings::default() } }),
                    Ok("jamstart") => self.dialog = Some(super::Dialog::JamStart { name: String::new(), server: self.cfg.jam_server().to_string(), direct: true }),
                    _ => {}
                }
                if let Some(open) = self.shot.sidebar {
                    // only for this run; not saved
                    self.cfg.sidebar_expanded = open;
                }
                if let Some(id) = self.shot.artist {
                    self.open_artist(id, None);
                }
                if std::env::var_os("OXYTIDE_SHOT_REWIND").is_some() {
                    self.open_rewind(Some(2026));
                    self.rewind_month = Some(11);
                }
                if self.shot.play && !crate::demo::enabled() {
                    // pretend to play (no sound): "playing" from the last source
                    self.playing = true;
                    self.playing_from = self.cfg.last_source.clone();
                }
            }
            if self.shot.prepared && std::env::var_os("OXYTIDE_SHOT_OFFLINE").is_some() {
                // (the demo's answers would count as being online again)
                self.offline = true;
            }
            if self.shot.prepared && std::env::var_os("OXYTIDE_SHOT_DOWNLOADS").is_some() && self.downloads.collections().is_empty() {
                // the open playlist kept for offline (once its songs are there): some songs saved,
                // two loading, the rest waiting
                if let Some(open) = self.open_playlist.clone().filter(|o| !o.tracks.is_empty()) {
                    let kind = super::collection_kind(&open.uuid);
                    self.downloads.demo(&open.tracks[..open.tracks.len().min(5)], &[]);
                    self.downloads.keep(crate::download::store::Collection { kind: kind.into(), id: open.uuid.clone(), title: open.title.clone(), cover: open.cover.clone(), tracks: open.tracks.to_vec() });
                    let loading: Vec<(u64, f32)> = open.tracks.iter().skip(5).take(2).zip([0.62, 0.18]).map(|(t, f)| (t.id, f)).collect();
                    self.downloads.demo(&[], &loading);
                }
            }
            if let Some(n) = self.shot.mix {
                if let Some(open) = self.open_playlist.clone() {
                    if let [old, new, ..] = open.tracks.get(n..).unwrap_or_default() {
                        self.shot.mix = None;
                        self.open_mix_editor(&open.uuid, old, new);
                    }
                }
            }
            // `OXYTIDE_SHOT_REALPLAY` with `OXYTIDE_DEMO_STREAM`: really play the open playlist
            if crate::demo::enabled() && std::env::var_os("OXYTIDE_SHOT_REALPLAY").is_some() && !self.shot.started_play && started.elapsed() > Duration::from_secs(2) {
                if let Some(open) = self.open_playlist.as_ref().filter(|o| !o.tracks.is_empty()) {
                    self.shot.started_play = true;
                    self.playing_from = Some(open.uuid.clone());
                    self.queue = open.tracks.to_vec();
                    // `last`: from the last song of the playlist (autoplay)
                    let last = std::env::var("OXYTIDE_SHOT_REALPLAY").is_ok_and(|v| v == "last");
                    self.queue_jump(if last { self.queue.len() - 1 } else { 0 });
                }
            }
            if crate::demo::enabled() && self.shot.play && !self.shot.started_play && started.elapsed() > Duration::from_secs(3) {
                // demo: queue what is on screen (`OXYTIDE_SHOT_PLAY=liked`: the liked songs) and stand in the
                // middle of a song, without sound
                self.shot.started_play = true;
                let (uuid, tracks) = match &self.open_playlist {
                    _ if std::env::var("OXYTIDE_SHOT_PLAY").is_ok_and(|v| v == "liked") => (super::LIKED_UUID.to_string(), crate::demo::tracks_for("liked")),
                    Some(open) => (open.uuid.clone(), open.tracks.to_vec()),
                    None => (super::LIKED_UUID.to_string(), Vec::new()),
                };
                if !tracks.is_empty() {
                    self.playing_from = Some(uuid);
                    self.queue = tracks;
                    self.queue_index = 1.min(self.queue.len() - 1);
                    let track = self.queue[self.queue_index].clone();
                    self.duration = f64::from(track.duration);
                    self.position = self.shot.at;
                    self.current = Some(track);
                    self.playing = true;
                    self.finished = false;
                    self.loading = None;
                    self.now_quality = "HI_RES_LOSSLESS".into();
                    self.now_signal = Some(super::Signal {
                        song: self.queue[self.queue_index].id,
                        codec: Some("FLAC".into()),
                        rate: 96_000,
                        channels: 2,
                        bits: Some(24),
                        decoded_rate: 96_000,
                        loudness: None,
                        out_rate: if std::env::var_os("OXYTIDE_SHOT_CONVERTED").is_some() { 48_000 } else { 96_000 },
                        out_format: "f32".into(),
                    });
                }
            }
            if let Ok(n) = std::env::var("OXYTIDE_SHOT_EFFECT").unwrap_or_default().parse::<usize>() {
                self.cfg.cover_effect = crate::cover3d::CoverEffect::ALL[n % crate::cover3d::CoverEffect::ALL.len()];
            }
            if std::env::var_os("OXYTIDE_SHOT_UPDATE").is_some() && self.update.available.is_none() {
                // an update with release notes (screenshots of the update dialog)
                self.update.available = Some(crate::update::Release {
                    version: "9.9.9".into(),
                    notes: "## New\n- **Ink** cover transition: ink drops into the old cover and spreads in dark tendrils.\n- *Reflection* under the cover, plus a [holo foil](https://example.com) sheen.\n  - nested point with `inline code`\n- [x] Done thing\n- [ ] Open thing\n\n## Fixes\n1. The wave runs to the end.\n2. ~~Old bug~~ fixed.\n\n> Optional: switch the new effects off in Settings → Appearance.\n\n```\noxytide --version\n```\n\n| Platform | File |\n|---|---|\n| Linux | oxytide-linux-x86_64 |\n| Windows | oxytide-windows-x86_64.exe |\n".into(),
                    page: "https://example.com".into(),
                    asset: None,
                });
            }
            if let Ok(text) = std::env::var("OXYTIDE_SHOT_TOAST") {
                static SHOWN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
                if started.elapsed() > Duration::from_secs(2) && !SHOWN.swap(true, std::sync::atomic::Ordering::Relaxed) {
                    self.toast = Some((text, Instant::now()));
                }
            }
            // `OXYTIDE_SHOT_UNDO` with `OXYTIDE_SHOT_PLAY`: the message after the last song was removed (`playlist`: after
            // three songs were removed from the open playlist)
            if let (Some(of), true) = (std::env::var_os("OXYTIDE_SHOT_UNDO"), self.shot.started_play) {
                if of != "playlist" {
                    if self.queue_steps.newest().is_none() {
                        self.queue_remove(self.queue.len().saturating_sub(1));
                    }
                } else if self.playlist_step.is_none() && self.open_playlist.as_ref().is_some_and(|open| open.tracks.len() > 5) {
                    self.remove_from_playlist(&[1, 2, 5]);
                }
            }
            // `OXYTIDE_SHOT_SELECT=0,2`: the songs at these places of the open list are selected
            if let (Ok(places), false) = (std::env::var("OXYTIDE_SHOT_SELECT"), self.is_selecting()) {
                self.select_places(&places.split(',').filter_map(|place| place.parse().ok()).collect::<Vec<_>>());
            }
            if let Ok(id) = std::env::var("OXYTIDE_SHOT_THEME") {
                self.cfg.theme = id;
            }
            if std::env::var_os("OXYTIDE_SHOT_FLUID").is_some() {
                self.cfg.fluid_backdrop = true;
            }
            if let Some((x, y)) = self.shot.mouse {
                self.cover3d.debug_pointer = Some(egui::vec2(x, y));
            }
            if let Some(at) = self.shot.skip_at {
                if !self.shot.skipped && started.elapsed().as_secs_f32() > at && !self.queue.is_empty() {
                    self.shot.skipped = true;
                    self.queue_index = (self.queue_index + self.shot.skip_by).min(self.queue.len() - 1);
                    let track = self.queue[self.queue_index].clone();
                    self.duration = f64::from(track.duration);
                    self.place_at(0.0);
                    self.current = Some(track);
                    self.cover_flood_secs = 3.0;
                    self.track_changed = Instant::now();
                }
            }
            // without a real stream nothing feeds the meters: the demo moves them itself
            let fake_meters = crate::demo::is_silent() && self.playing;
            if fake_meters {
                // moving bars on the "playing" indicators
                let t = started.elapsed().as_secs_f32();
                for (i, bar) in self.viz.iter_mut().enumerate() {
                    let x = i as f32 / super::VIZ_BARS as f32;
                    *bar = (0.35 + 0.55 * ((t * 3.1 + i as f32 * 0.9).sin() * 0.5 + 0.5)) * (1.0 - x * 0.5);
                }
            }
            let Some(path) = path else {
                // no picture to take: frames only while the demo sets up or moves the meters
                if fake_meters || !self.shot.prepared {
                    ui::repaint_in(ctx, Duration::from_millis(100));
                }
                return;
            };
            let wait = std::env::var("OXYTIDE_SHOT_WAIT").ok().and_then(|v| v.parse::<u64>().ok()).unwrap_or(6);
            if !self.shot.requested && started.elapsed() > Duration::from_secs(wait) {
                self.shot.requested = true;
                // `OXYTIDE_SHOT_FLOOD=<folder>`: the same frame without and with the flood, and where it is
                self.flooded.pictures = std::env::var_os("OXYTIDE_SHOT_FLOOD").map(Into::into);
                ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::UserData::default()));
            }
            let image = ctx.input(|i| {
                i.raw.events.iter().find_map(|e| match e {
                    egui::Event::Screenshot { image, .. } => Some(image.clone()),
                    _ => None,
                })
            });
            if let Some(image) = image {
                let [w, h] = image.size;
                let rgba: Vec<u8> = image.pixels.iter().flat_map(eframe::egui::Color32::to_array).collect();
                if let Some(buf) = image::RgbaImage::from_raw(w as u32, h as u32, rgba) {
                    let _ = buf.save(&path);
                }
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            ui::repaint_in(ctx, Duration::from_millis(100));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::mix_tests::{Second, Stage, MODES};
    use crate::transition::TransitionMode;

    #[test]
    fn a_frame_copies_no_songs_of_the_open_playlist() {
        let of_a_frame = |songs| {
            let mut test = test_app::TestApp::new(egui::vec2(1440.0, 900.0));
            test.open_songs(songs);
            for _ in 0..5 {
                test.frame(vec![]);
            }
            let before = test_app::allocations();
            test.frame(vec![]);
            test_app::allocations() - before
        };
        let (few, many) = (of_a_frame(100), of_a_frame(1100));
        assert!(many < few + 100, "{few} allocations with 100 songs, {many} with 1100");
    }

    #[test]
    fn the_overlay_never_tells_the_audio_values_of_the_song_before() {
        let mut evening = Evening::new(RepeatMode::Off, 3);
        (evening.test.app.cfg.overlay_api, evening.test.app.cfg.overlay_port) = (true, 27256);
        let told = |evening: &mut Evening| {
            evening.say(vec![]);
            let answer = evening.test.app.overlay.told();
            (answer["track"]["id"].as_u64().unwrap(), answer["quality"].clone())
        };
        let values = |rate: Option<u32>| serde_json::json!({ "bits": null, "rate": rate });
        evening.begins();
        assert_eq!(told(&mut evening), (1, values(Some(44100))));
        evening.test.app.queue_jump(1);
        assert_eq!(told(&mut evening), (2, values(None)), "while it loads");
        evening.begins();
        assert_eq!(told(&mut evening), (2, values(Some(44100))));
        // without a connection it only waits
        evening.test.app.offline = true;
        evening.test.app.queue_jump(2);
        assert_eq!((evening.test.app.loading, told(&mut evening)), (None, (3, values(None))));
    }

    /// Plays songs whose streams break off, as the engine would report it.
    pub(super) struct Evening {
        pub test: test_app::TestApp,
        pub asked: std::sync::mpsc::Receiver<AudioCmd>,
        said: std::sync::mpsc::Sender<AudioEv>,
    }

    impl Evening {
        pub fn new(repeat: RepeatMode, songs: u64) -> Self {
            let mut test = test_app::TestApp::new(egui::vec2(1440.0, 900.0));
            let (audio, asked, said) = Audio::watched();
            test.app.audio = audio;
            test.app.cfg.repeat = repeat;
            test.app.play_tracks((1..=songs).map(test_app::song).collect(), 0, None);
            Self { test, asked, said }
        }

        pub fn say(&mut self, events: Vec<AudioEv>) {
            for event in events {
                self.said.send(event).unwrap();
            }
            self.test.frame(vec![]);
        }

        /// The song that loads begins where it was to begin.
        #[track_caller]
        pub fn begins(&mut self) -> u64 {
            let id = self.test.app.loading.expect("a song to load");
            self.starts(id, false);
            id
        }

        pub fn starts(&mut self, id: u64, auto: bool) {
            self.starts_as(id, auto, auto || self.test.app.autoplay);
        }

        fn starts_as(&mut self, id: u64, auto: bool, playing: bool) {
            let start = self.test.app.start_seek.filter(|_| !auto).unwrap_or(0.0);
            self.say(vec![AudioEv::Started {
                track: Box::new(test_app::song(id)),
                duration: 200.0,
                quality: String::new(),
                auto,
                fade: 0.0,
                playing,
                start,
                codec: None,
                rate: 44100,
                channels: 2,
                bits: None,
                decoded_rate: 44100,
                loudness: None,
                out_rate: 44100,
                out_format: String::new(),
            }]);
        }

        pub fn plays_to(&mut self, position: f64) {
            self.say(vec![AudioEv::Progress { position, duration: 200.0 }]);
        }

        pub fn breaks_off(&mut self, at: f64) {
            self.say(vec![self.a_break(at, false)]);
        }

        fn loses_its_connection(&mut self, at: f64) {
            self.say(vec![self.a_break(at, true)]);
        }

        fn a_break(&self, at: f64, is_lost: bool) -> AudioEv {
            let track_id = self.test.app.current.as_ref().map_or(1, |track| track.id);
            AudioEv::BrokeOff { track_id, at, message: "Playback failed: gone".into(), is_saved: false, is_lost }
        }

        /// The song that loads begins and breaks off, and so again.
        fn is_given_up(&mut self) {
            let id = self.begins();
            self.breaks_off(50.0);
            assert_eq!(self.begins(), id);
            self.breaks_off(50.0);
        }

        /// The stream of the song that loads cannot be had.
        fn is_refused(&mut self, is_lost: bool) {
            let track_id = self.test.app.loading.expect("a song to load");
            if is_lost {
                self.test.events.send(Ev::Offline).unwrap();
            }
            self.test.events.send(Ev::StreamFailed { track_id, message: "none".into(), is_lost }).unwrap();
            self.test.frame(vec![]);
        }

        /// How many songs in a row are given up until the music stops, at most ten.
        fn broken(&mut self) -> usize {
            for n in 0..10 {
                if self.test.app.loading.is_none() {
                    return n;
                }
                self.is_given_up();
            }
            10
        }

        /// The songs whose stream was asked for, for now and not ahead.
        pub fn requests(&mut self) -> Vec<u64> {
            std::iter::from_fn(|| self.test.commands.try_recv().ok())
                .filter_map(|cmd| if let Cmd::ResolveTrack { track_id, preload: false, .. } = cmd { Some(track_id) } else { None })
                .collect()
        }

        /// What the engine is to load, from where, and whether it plays then.
        fn loads(&mut self) -> Vec<(u64, f64, bool)> {
            self.asked
                .try_iter()
                .filter_map(|cmd| if let AudioCmd::Load { track, start_at, play, .. } = cmd { Some((track.id, start_at, play)) } else { None })
                .collect()
        }

        pub fn is_answered(&mut self, track_id: u64) {
            self.test.events.send(Ev::Stream { track_id, info: crate::model::StreamInfo::default(), preload: false }).unwrap();
            self.test.frame(vec![]);
        }

        fn waits(&mut self, secs: f32) {
            self.test.frame(vec![]);
            let by = Duration::from_secs_f32(secs);
            self.test.app.silence.rewind(by);
            if let Some((_, at)) = &mut self.test.app.toast {
                *at = at.checked_sub(by).unwrap();
            }
            self.test.frame(vec![]);
        }

        pub fn message(&self) -> Option<&str> {
            self.test.app.toast.as_ref().map(|(text, _)| text.as_str())
        }

        /// The song that plays, whether it is to play, whether play has to load it, and its place.
        pub fn now(&self) -> (u64, bool, bool, f64) {
            let app = &self.test.app;
            (app.current.as_ref().unwrap().id, app.playing, app.finished, app.position)
        }
    }

    impl Evening {
        /// The second of four songs plays.
        pub fn under_way() -> Self {
            let mut evening = Self::new(RepeatMode::Off, 4);
            evening.test.app.queue_jump(1);
            evening.is_answered(2);
            evening.begins();
            evening.plays_to(100.0);
            evening.commands();
            evening.loads();
            evening.test.app.toast = None;
            evening.long_after_the_last_click();
            evening
        }

        pub fn commands(&mut self) -> Vec<Cmd> {
            std::iter::from_fn(|| self.test.commands.try_recv().ok()).collect()
        }

        /// The songs asked for, with whether this claims the right to stream, and the claims without a song.
        fn claims(&mut self) -> (Vec<(u64, bool)>, usize) {
            self.test.claims()
        }

        fn long_after_the_last_click(&mut self) {
            self.test.app.claimed_at = Instant::now().checked_sub(Duration::from_secs(60));
        }

        /// The last request for this song, as a refusal names it. The other commands are gone afterwards.
        #[track_caller]
        fn asked_for(&mut self, id: u64) -> crate::net::Purpose {
            let request = self.commands().iter().rev().find_map(|cmd| match cmd {
                Cmd::ResolveTrack { track_id, request, preload: false, .. } if *track_id == id => Some(*request),
                _ => None,
            });
            crate::net::Purpose::Song { request: request.expect("a request for the song") }
        }

        /// The song that was asked for last is refused.
        fn song_is_denied(&mut self, track_id: u64) {
            self.is_denied(track_id, crate::net::Purpose::Song { request: self.test.app.asked.0 });
        }

        fn is_taken_over(&mut self, device: Option<&str>) {
            self.test.events.send(Ev::PlaysElsewhere { device: device.map(Into::into) }).unwrap();
            self.test.frame(vec![]);
        }

        fn is_denied(&mut self, track_id: u64, purpose: crate::net::Purpose) {
            self.test.events.send(Ev::NoRight { track_id, purpose }).unwrap();
            self.test.frame(vec![]);
        }

        fn is_paused(&self) -> bool {
            self.asked.try_iter().filter(|cmd| matches!(cmd, AudioCmd::Pause)).count() == 1
        }
    }

    #[test]
    fn only_the_user_claims_the_right_to_stream() {
        type Step = (&'static str, (Vec<(u64, bool)>, usize), fn(&mut Evening));
        let steps: [Step; 20] = [
            ("a song", (vec![(9, true)], 0), |evening| evening.test.app.apply_track_action(test_app::song(9), TrackAction::Play)),
            ("a list", (vec![(9, true)], 0), |evening| evening.test.app.play_tracks(vec![test_app::song(8), test_app::song(9)], 1, None)),
            ("a link", (vec![(9, true)], 0), |evening| {
                evening.test.events.send(Ev::Open(Opened::Track(Box::new(test_app::song(9))), false)).unwrap();
                evening.test.frame(vec![]);
            }),
            ("a song of the queue", (vec![(4, true)], 0), |evening| evening.test.app.queue_jump(3)),
            ("next", (vec![(3, true)], 0), |evening| evening.test.app.advance(false)),
            ("previous", (vec![(1, true)], 0), |evening| {
                evening.test.app.position = 1.0;
                evening.test.app.previous();
            }),
            ("resume", (vec![], 1), |evening| {
                evening.say(vec![AudioEv::Paused(true)]);
                evening.test.app.toggle_play();
            }),
            ("a song that waited for play", (vec![(2, true)], 0), |evening| {
                evening.say(vec![AudioEv::OutputFailed]);
                evening.test.app.toggle_play();
            }),
            ("play while the song loads", (vec![(3, true)], 1), |evening| {
                evening.test.app.advance(false);
                evening.test.app.toggle_play();
                evening.test.app.toggle_play();
            }),
            ("next while offline", (vec![], 0), |evening| {
                evening.test.app.offline = true;
                evening.test.app.advance(false);
            }),
            ("pause", (vec![], 0), |evening| evening.test.app.toggle_play()),
            ("back to the start", (vec![], 0), |evening| evening.test.app.previous()),
            ("a seek", (vec![], 0), |evening| evening.test.app.seek(20.0)),
            ("the end of a song", (vec![(3, false)], 0), |evening| evening.say(vec![AudioEv::Ended])),
            ("the end of a song that repeats", (vec![(2, false)], 0), |evening| {
                evening.test.app.cfg.repeat = RepeatMode::One;
                evening.say(vec![AudioEv::Ended]);
            }),
            ("the next one is fetched ahead and follows", (vec![(3, false)], 0), |evening| {
                evening.plays_to(170.0);
                evening.starts(3, true);
            }),
            ("a break", (vec![(2, false)], 0), |evening| evening.breaks_off(100.0)),
            ("songs that cannot be had", (vec![(3, false), (4, false)], 0), |evening| {
                evening.say(vec![AudioEv::Ended]);
                evening.is_refused(false);
            }),
            ("another device", (vec![], 0), |evening| evening.is_taken_over(None)),
            ("the connection is back", (vec![], 0), |evening| {
                evening.test.events.send(Ev::Offline).unwrap();
                evening.test.frame(vec![]);
                evening.test.events.send(Ev::Home(vec![])).unwrap();
                evening.test.frame(vec![]);
            }),
        ];
        for (what, wanted, step) in steps {
            let mut evening = Evening::under_way();
            // not fetched ahead unless the step gets there
            evening.test.app.preload = None;
            evening.test.app.preload_retry = (what != "the next one is fetched ahead and follows").then(|| Instant::now() + Duration::from_secs(60));
            step(&mut evening);
            assert_eq!(evening.claims(), wanted, "{what}");
        }
    }

    #[test]
    fn another_device_pauses_the_music_until_the_user_wants_it_back() {
        for (device, message) in [(Some("Paul's phone"), "Playing on Paul's phone now"), (None, "Playing on another device now")] {
            let mut evening = Evening::under_way();
            evening.is_taken_over(device);
            assert!(evening.is_paused());
            assert_eq!(evening.message(), Some(message));
            evening.say(vec![AudioEv::Paused(true)]);
            assert_eq!(evening.now(), (2, false, false, 100.0));

            // nothing is fetched ahead meanwhile
            evening.test.app.preload_retry = None;
            evening.test.app.position = 170.0;
            evening.test.frame(vec![]);
            assert_eq!(evening.claims(), (vec![], 0));

            evening.test.app.toggle_play();
            assert!(evening.asked.try_iter().any(|cmd| matches!(cmd, AudioCmd::Toggle)));
            evening.say(vec![AudioEv::Paused(false)]);
            assert_eq!(evening.claims(), (vec![(3, false)], 1));
        }
    }

    /// The engine and its mixer under the app.
    fn runs(evening: &mut Evening, stage: &mut Stage) -> test_app::Drawn {
        for cmd in evening.asked.try_iter() {
            stage.ask(cmd);
        }
        stage.tick();
        evening.test.frame(vec![])
    }

    #[test]
    fn one_press_goes_on_with_a_song_that_was_paused_before_it_began() {
        use crate::ui::icons;
        for is_there in [false, true] {
            let mut evening = Evening::new(RepeatMode::Off, 3);
            evening.begins();
            evening.asked.try_iter().for_each(drop);
            let is_told = announced(&mut evening.test);
            let is_told = || is_told().len();
            let second = if is_there { Second::IsThere } else { Second::Loads };
            let (mut stage, gate) = Stage::between_two_songs(TransitionMode::Off, second, evening.said.clone());

            evening.test.app.toggle_play();
            runs(&mut evening, &mut stage);
            if let Some(gate) = gate {
                assert_eq!(evening.now().0, 1, "the next song still loads");
                gate.wait();
            }
            let deadline = Instant::now() + Duration::from_secs(30);
            while evening.now().0 == 1 {
                assert!(Instant::now() < deadline);
                runs(&mut evening, &mut stage);
                std::thread::sleep(Duration::from_millis(1));
            }
            let drawn = runs(&mut evening, &mut stage);
            assert_eq!(evening.now(), (2, false, false, 0.0), "{is_there}");
            assert!(drawn.texts(icons::PAUSE).is_empty() && !drawn.texts(icons::PLAY).is_empty(), "{is_there}: the button says Play");
            assert_eq!(is_told(), 0, "{is_there}: it does not play yet");

            evening.test.app.toggle_play();
            let mut drawn = runs(&mut evening, &mut stage);
            // the decks are fed by threads of their own, so how many callbacks it takes is open
            let deadline = Instant::now() + Duration::from_secs(30);
            while evening.now().3 <= 0.2 {
                let now = evening.now();
                assert!(Instant::now() < deadline, "{is_there}: {now:?}");
                stage.hear(441);
                drawn = runs(&mut evening, &mut stage);
                std::thread::sleep(Duration::from_millis(1));
            }
            let (id, is_playing, ..) = evening.now();
            assert_eq!((id, is_playing), (2, true), "{is_there}");
            assert!(!drawn.texts(icons::PAUSE).is_empty(), "{is_there}");
            assert_eq!(is_told(), 1, "{is_there}");
        }
    }

    #[test]
    fn a_pause_that_comes_twice_from_outside_holds() {
        use SysEvent::{Pause, Play, Stop, Toggle};
        // each list comes in one look, before the engine has answered
        let cases: [(&[&[SysEvent]], bool); 11] = [
            (&[&[Pause]], false),
            (&[&[Pause, Pause]], false),
            (&[&[Pause, Stop]], false),
            (&[&[Stop, Pause, Pause]], false),
            (&[&[Toggle, Pause]], false),
            (&[&[Pause], &[Pause]], false),
            (&[&[Pause, Pause], &[Play]], true),
            (&[&[Pause, Stop], &[Play]], true),
            (&[&[Pause, Play]], true),
            (&[&[Pause, Pause, Play]], true),
            (&[&[Toggle, Toggle]], true),
        ];
        for falls_asleep in [false, true] {
            for (looks, plays) in cases {
                let what = format!("{looks:?}, during the fade: {falls_asleep}");
                let mut evening = Evening::new(RepeatMode::Off, 1);
                evening.begins();
                evening.asked.try_iter().for_each(drop);
                let mut stage = Stage::under_way(evening.said.clone());
                let mut goes_on = |evening: &mut Evening, buffers| {
                    for _ in 0..buffers {
                        runs(evening, &mut stage);
                        stage.play(441);
                    }
                    stage.loudest(441)
                };
                goes_on(&mut evening, 20);
                if falls_asleep {
                    evening.test.app.set_sleep(Some(sleep::Sleep::At(Instant::now())));
                    let level = goes_on(&mut evening, 100);
                    assert!(evening.test.app.fades_to_sleep && (0.2..0.24).contains(&level), "{what}: {level}");
                }
                evening.commands();
                for events in looks {
                    events.iter().for_each(|event| evening.test.app.system.ask(event.clone()));
                    evening.test.frame(vec![]);
                    goes_on(&mut evening, 1);
                }
                let level = goes_on(&mut evening, 30);
                assert_eq!((evening.now().1, evening.test.app.sleep), (plays, None), "{what}");
                assert!((level - if plays { 0.25 } else { 0.0 }).abs() < 1e-3, "{what}: {level}");
                let commands = evening.commands();
                let claim = commands.iter().rfind(|cmd| matches!(cmd, Cmd::Claim | Cmd::DropClaim));
                assert_eq!(matches!(claim, Some(Cmd::Claim)), plays, "{what}");
            }
        }
    }

    #[test]
    fn a_pause_holds_in_the_moment_another_device_takes_over() {
        use SysEvent::{Pause, Play, Stop, Toggle};
        let cases: [(&[SysEvent], bool); 7] = [
            (&[], false),
            (&[Pause], false),
            (&[Stop], false),
            (&[Pause, Pause], false),
            (&[Play], true),
            (&[Toggle], true),
            (&[Play, Pause], false),
        ];
        for (events, plays) in cases {
            let mut evening = Evening::new(RepeatMode::Off, 1);
            evening.begins();
            evening.asked.try_iter().for_each(drop);
            let mut stage = Stage::under_way(evening.said.clone());
            let mut goes_on = |evening: &mut Evening, buffers| {
                for _ in 0..buffers {
                    runs(evening, &mut stage);
                    stage.play(441);
                }
                stage.loudest(441)
            };
            goes_on(&mut evening, 20);
            evening.test.app.claimed_at = None;
            evening.test.app.taken_over(None);
            assert_eq!(evening.test.app.pause, Some(super::Pause::Yields));
            events.iter().for_each(|event| evening.test.app.system.ask(event.clone()));
            evening.test.frame(vec![]);
            let level = goes_on(&mut evening, 30);
            assert_eq!(evening.now().1, plays, "{events:?}");
            assert!((level - if plays { 0.25 } else { 0.0 }).abs() < 1e-3, "{events:?}: {level}");
        }
    }

    /// The songs that the services were told to be playing.
    pub(super) fn announced(test: &mut test_app::TestApp) -> impl Fn() -> Vec<u64> {
        let (scrobbler, told) = crate::scrobble::Scrobbler::watched();
        (test.app.scrobbler, test.app.cfg.lastfm_session) = (scrobbler, "session".into());
        move || told.try_iter().filter_map(|cmd| if let ScrobbleCmd::NowPlaying(song) = cmd { Some(song.id) } else { None }).collect()
    }

    fn no_song() -> AudioEv {
        AudioEv::Error { message: "none".into(), is_lost: false }
    }

    impl Evening {
        /// Nothing loads by itself, and Play begins with this song.
        #[track_caller]
        fn waits_for_play(&mut self, id: u64, at: f64, what: &str) {
            (0..3).for_each(|_| drop(self.test.frame(vec![])));
            assert_eq!((self.now(), self.requests()), ((id, false, true, at), vec![]), "{what}");
            self.test.app.toggle_play();
            assert_eq!((self.now(), self.requests()), ((id, true, false, at), vec![id]), "{what}: Play");
            self.is_answered(id);
            self.begins();
            assert_eq!(self.now(), (id, true, false, at), "{what}: Play");
        }
    }

    #[test]
    fn a_pause_at_the_end_of_a_song_holds_without_a_next_one() {
        for mode in MODES {
            for (second, repeat, next) in [
                (Second::Fails, RepeatMode::Off, 2),
                (Second::Fails, RepeatMode::All, 2),
                (Second::Missing, RepeatMode::Off, 2),
                (Second::Missing, RepeatMode::One, 1),
                (Second::Missing, RepeatMode::All, 2),
            ] {
                let what = format!("{mode:?}, {second:?}, {repeat:?}");
                let mut evening = Evening::new(repeat, 3);
                evening.test.app.cfg.set_transition(mode);
                evening.begins();
                evening.requests();
                evening.asked.try_iter().for_each(drop);
                let (mut stage, gate) = Stage::between_two_songs(mode, second, evening.said.clone());
                evening.test.app.toggle_play();
                runs(&mut evening, &mut stage);
                if let Some(gate) = gate {
                    assert_eq!(evening.now(), (1, false, false, 0.0), "{what}: the next song still loads");
                    gate.wait();
                }
                let deadline = Instant::now() + Duration::from_secs(30);
                while evening.test.app.loading.is_none() && !evening.test.app.finished {
                    assert!(Instant::now() < deadline, "{what}");
                    runs(&mut evening, &mut stage);
                    std::thread::sleep(Duration::from_millis(1));
                }
                evening.waits_for_play(next, 0.0, &what);
            }
        }
    }

    #[test]
    fn a_song_that_comes_up_during_a_pause_waits_at_its_start() {
        type Said = (&'static str, fn() -> Vec<AudioEv>);
        let endings: [Said; 3] = [
            ("it ends", || vec![AudioEv::Paused(true), AudioEv::Ended]),
            ("the next one fails", || vec![AudioEv::Paused(true), no_song(), AudioEv::Ended]),
            ("it had ended before the press", || vec![AudioEv::Ended]),
        ];
        let places = [(RepeatMode::Off, 1, 3), (RepeatMode::Off, 3, 4), (RepeatMode::One, 1, 2), (RepeatMode::One, 3, 4), (RepeatMode::All, 1, 3), (RepeatMode::All, 3, 1)];
        for (when, said) in endings {
            for (repeat, index, next) in places {
                let what = format!("{when}, {repeat:?}, song {}", index + 1);
                let mut evening = Evening::under_way();
                evening.test.app.cfg.repeat = repeat;
                evening.test.app.queue_jump(index);
                evening.is_answered(index as u64 + 1);
                evening.begins();
                evening.plays_to(199.9);
                evening.requests();
                let timer = Some(sleep::Sleep::At(Instant::now() + Duration::from_secs(1800)));
                evening.test.app.set_sleep(timer);
                evening.test.app.toggle_play();
                evening.say(said());
                assert_eq!(evening.test.app.sleep, timer, "{what}");
                evening.waits_for_play(next, 0.0, &what);
                assert_eq!(evening.test.app.sleep, timer, "{what}: after Play");
                // the pause is over with it
                evening.test.app.cfg.repeat = RepeatMode::All;
                evening.say(vec![AudioEv::Ended]);
                assert!(evening.now().1 && evening.test.app.loading.is_some(), "{what}: the song after it");
            }
        }
    }

    #[test]
    fn the_last_press_counts_at_the_end_of_a_song() {
        type Presses = (&'static str, bool, fn(&mut Evening));
        let presses: [Presses; 6] = [
            ("pause and play, both too late", true, |evening| (0..2).for_each(|_| evening.test.app.toggle_play())),
            ("play, too late", true, |evening| {
                evening.test.app.toggle_play();
                evening.say(vec![AudioEv::Paused(true)]);
                evening.test.app.toggle_play();
            }),
            ("pause and play", true, |evening| {
                (0..2).for_each(|_| evening.test.app.toggle_play());
                evening.say(vec![AudioEv::Paused(true), AudioEv::Paused(false)]);
            }),
            ("pause, play and pause", false, |evening| {
                evening.test.app.toggle_play();
                evening.say(vec![AudioEv::Paused(true)]);
                (0..2).for_each(|_| evening.test.app.toggle_play());
                evening.say(vec![AudioEv::Paused(false), AudioEv::Paused(true)]);
            }),
            ("pause, and the timer runs out", false, |evening| {
                evening.test.app.set_sleep(Some(sleep::Sleep::At(Instant::now())));
                evening.test.app.look_at_sleep(Instant::now());
                evening.say(vec![AudioEv::Paused(true)]);
            }),
            // its answer comes when the next song loads already
            ("pause and next", true, |evening| {
                evening.test.app.queue_jump(0);
                evening.is_answered(1);
                evening.begins();
                evening.test.app.toggle_play();
                evening.test.app.advance(false);
                evening.say(vec![AudioEv::Paused(true)]);
                evening.is_answered(2);
                evening.begins();
                evening.requests();
            }),
        ];
        for (what, goes_on, press) in presses {
            let mut evening = Evening::under_way();
            press(&mut evening);
            evening.say(vec![no_song(), AudioEv::Ended]);
            if goes_on {
                assert_eq!((evening.now(), evening.requests()), ((3, true, false, 0.0), vec![3]), "{what}");
            } else {
                evening.waits_for_play(3, 0.0, what);
            }
        }
    }

    #[test]
    fn a_pause_holds_for_a_song_that_fails() {
        // while it loads
        let mut evening = Evening::under_way();
        evening.test.app.advance(false);
        evening.test.app.toggle_play();
        evening.requests();
        evening.is_refused(false);
        evening.waits_for_play(4, 0.0, "it does not load");
        // it has broken off, which the app does not know yet
        let mut evening = Evening::under_way();
        evening.test.app.toggle_play();
        let told = announced(&mut evening.test);
        let since = evening.test.app.track_changed;
        evening.breaks_off(100.0);
        evening.waits_for_play(2, 100.0, "it breaks off");
        assert!(told().is_empty() && evening.test.app.track_changed == since, "the same listen");
    }

    #[test]
    fn a_pause_for_another_device_does_not_hold_the_next_song() {
        for said in [vec![AudioEv::Paused(true), no_song(), AudioEv::Ended], vec![AudioEv::Ended]] {
            let mut evening = Evening::under_way();
            evening.is_taken_over(Some("phone"));
            evening.say(said);
            assert_eq!((evening.now(), evening.claims()), ((3, true, false, 0.0), (vec![(3, false)], 0)));
        }
        // the user was there first
        let mut evening = Evening::under_way();
        evening.test.app.toggle_play();
        evening.is_taken_over(Some("phone"));
        evening.say(vec![AudioEv::Paused(true), AudioEv::Paused(true), AudioEv::Ended]);
        evening.waits_for_play(3, 0.0, "the user was there first");
    }

    #[test]
    fn a_song_is_announced_once_when_it_begins_to_sound() {
        type Begin = (&'static str, usize, fn(&mut Evening));
        const PAUSE_AND_PLAY: fn() -> Vec<AudioEv> = || vec![AudioEv::Paused(true), AudioEv::Paused(false)];
        let begins: [Begin; 9] = [
            ("it plays", 1, |evening| evening.starts(3, true)),
            ("pause and play in the first moment", 1, |evening| {
                evening.starts(3, true);
                evening.say(PAUSE_AND_PLAY());
                evening.say(PAUSE_AND_PLAY());
            }),
            ("it begins paused", 0, |evening| evening.starts_as(3, true, false)),
            ("it begins paused, then play", 1, |evening| {
                evening.starts_as(3, true, false);
                evening.say(vec![AudioEv::Paused(false)]);
                evening.say(PAUSE_AND_PLAY());
            }),
            ("a short way on before play", 1, |evening| {
                evening.starts_as(3, true, false);
                evening.test.app.seek(1.5);
                evening.plays_to(1.5);
                evening.say(vec![AudioEv::Paused(false)]);
            }),
            ("a long way on before play", 1, |evening| {
                evening.starts_as(3, true, false);
                evening.test.app.seek(60.0);
                evening.plays_to(60.0);
                evening.say(vec![AudioEv::Paused(false)]);
            }),
            ("the output fails before play", 1, |evening| {
                evening.starts_as(3, true, false);
                evening.say(vec![AudioEv::OutputFailed]);
                evening.test.app.toggle_play();
                evening.is_answered(3);
                evening.begins();
            }),
            ("it breaks off and goes on", 1, |evening| {
                evening.starts(3, true);
                evening.breaks_off(50.0);
                evening.is_answered(3);
                evening.begins();
                evening.say(PAUSE_AND_PLAY());
            }),
            ("it repeats", 2, |evening| {
                evening.starts(3, true);
                evening.test.app.cfg.repeat = RepeatMode::One;
                evening.say(vec![AudioEv::Ended]);
                evening.is_answered(3);
                evening.begins();
                evening.say(PAUSE_AND_PLAY());
            }),
        ];
        for (what, times, begin) in begins {
            let mut evening = Evening::under_way();
            let told = announced(&mut evening.test);
            begin(&mut evening);
            assert_eq!(told(), vec![3; times], "{what}");
        }
    }

    #[test]
    fn another_device_is_no_news_to_music_that_does_not_play() {
        let mut evening = Evening::under_way();
        evening.say(vec![AudioEv::Paused(true)]);
        evening.is_taken_over(Some("phone"));
        assert!(!evening.is_paused());
        assert_eq!((evening.message(), evening.now()), (None, (2, false, false, 100.0)));
    }

    #[test]
    fn a_song_that_loads_waits_for_play_once_another_device_plays() {
        let mut evening = Evening::under_way();
        evening.test.app.advance(false);
        evening.long_after_the_last_click();
        evening.is_taken_over(Some("phone"));
        assert_eq!(evening.message(), Some("Playing on phone now"));
        evening.test.app.toast = None;
        evening.is_answered(3);
        assert_eq!(evening.loads(), [(3, 0.0, false)]);
        assert!(evening.test.app.is_elsewhere);

        let mut evening = Evening::under_way();
        evening.test.app.advance(false);
        evening.long_after_the_last_click();
        evening.is_taken_over(Some("phone"));
        evening.test.app.toast = None;
        evening.song_is_denied(3);
        assert_eq!((evening.message(), evening.now()), (None, (3, false, true, 0.0)));
    }

    fn is_claimed(commands: &[Cmd]) -> bool {
        commands.iter().any(|cmd| matches!(cmd, Cmd::Claim))
    }

    #[test]
    fn saved_songs_claim_the_right_for_the_streamed_ones_behind_them() {
        // the songs that are saved, repeat, whether the radio goes on, the song that is started, and whether that claims
        type Case = (&'static str, &'static [u64], RepeatMode, bool, usize, bool);
        let cases: [Case; 9] = [
            ("nothing is streamed", &[1, 2, 3, 4], RepeatMode::Off, false, 0, false),
            ("the last one is", &[1, 2, 3], RepeatMode::Off, false, 0, true),
            ("the one before is", &[2, 3, 4], RepeatMode::Off, false, 1, false),
            ("the one before comes again", &[2, 3, 4], RepeatMode::All, false, 1, true),
            ("one song again and again", &[1], RepeatMode::One, true, 0, false),
            ("one streamed song again and again", &[2], RepeatMode::One, true, 0, true),
            ("the radio follows by itself", &[1, 2, 3, 4], RepeatMode::Off, true, 0, false),
            ("no radio behind a list that repeats", &[1, 2, 3, 4], RepeatMode::All, true, 0, false),
            ("the song itself is", &[2, 3, 4], RepeatMode::Off, false, 0, true),
        ];
        for (what, saved, repeat, radio, start, wanted) in cases {
            let mut evening = Evening::new(repeat, 4);
            evening.test.app.cfg.autoplay_radio = radio;
            for id in saved {
                evening.test.app.downloads.save(&test_app::song(*id), &[0; 100]);
            }
            evening.commands();
            evening.test.app.queue_jump(start);
            assert_eq!(is_claimed(&evening.commands()), wanted, "{what}: started");
            if evening.test.app.loading.is_some() && !saved.contains(&(start as u64 + 1)) {
                evening.is_answered(start as u64 + 1);
            }
            evening.begins();
            evening.say(vec![AudioEv::Paused(true)]);
            evening.commands();
            evening.test.app.toggle_play();
            assert_eq!(is_claimed(&evening.commands()), wanted, "{what}: resumed");
        }
        // without a connection only the saved ones play
        let mut evening = Evening::new(RepeatMode::Off, 4);
        evening.test.app.downloads.save(&test_app::song(1), &[0; 100]);
        evening.test.app.offline = true;
        evening.commands();
        evening.test.app.queue_jump(0);
        assert!(!is_claimed(&evening.commands()));
        // the radio of a saved song stops if another device plays by then
        let mut evening = Evening::new(RepeatMode::Off, 1);
        evening.test.app.downloads.save(&test_app::song(9), &[0; 100]);
        evening.commands();
        evening.test.app.play_single(test_app::song(9));
        evening.begins();
        evening.test.events.send(Ev::Radio { track_id: 9, tracks: vec![test_app::song(8)] }).unwrap();
        evening.test.frame(vec![]);
        assert_eq!(evening.claims(), (vec![], 0));
        evening.say(vec![AudioEv::Ended]);
        assert_eq!(evening.claims(), (vec![(8, false)], 0));
        evening.song_is_denied(8);
        assert_eq!((evening.message(), evening.now()), (Some("Playing on another device now"), (8, false, true, 0.0)));
        // music that takes nothing from others has no use for the claim of the song before
        let mut evening = Evening::new(RepeatMode::Off, 4);
        evening.test.app.downloads.save(&test_app::song(4), &[0; 100]);
        assert!(is_claimed(&evening.commands()));
        evening.test.app.queue_jump(3);
        let commands = evening.commands();
        assert!(!is_claimed(&commands) && commands.iter().any(|cmd| matches!(cmd, Cmd::DropClaim)));
        // the streamed song itself comes without a claim
        let mut evening = Evening::new(RepeatMode::Off, 2);
        evening.test.app.downloads.save(&test_app::song(1), &[0; 100]);
        evening.test.app.queue_jump(0);
        evening.begins();
        evening.commands();
        evening.say(vec![AudioEv::Ended]);
        assert_eq!(evening.claims(), (vec![(2, false)], 0));
    }

    #[test]
    fn the_songs_ahead_follow_the_shuffled_order() {
        for (order, wanted) in [(vec![0, 1, 2], true), (vec![1, 0, 2], true), (vec![2, 1, 0], false)] {
            let mut evening = Evening::new(RepeatMode::Off, 3);
            evening.test.app.cfg.autoplay_radio = false;
            for id in [1, 2] {
                evening.test.app.downloads.save(&test_app::song(id), &[0; 100]);
            }
            evening.test.app.cfg.shuffle = true;
            evening.test.app.shuffle_order.clone_from(&order);
            evening.test.app.shuffle_pos = 1;
            evening.commands();
            evening.test.app.queue_jump(order[1]);
            assert_eq!(is_claimed(&evening.commands()), wanted, "{order:?}");
        }
    }

    #[test]
    fn play_does_not_wait_until_the_app_knows_of_the_connection() {
        let offline = || {
            let mut evening = Evening::under_way();
            evening.test.events.send(Ev::Offline).unwrap();
            evening.test.frame(vec![]);
            evening.commands();
            evening
        };
        let mut evening = offline();
        evening.say(vec![AudioEv::Paused(true)]);
        evening.test.app.toggle_play();
        assert_eq!(evening.claims(), (vec![], 1), "a song that is there");

        // a song that is not there finds out about the connection at once
        let mut evening = offline();
        evening.test.app.user = Some(User { name: String::new(), country: String::new() });
        evening.test.app.queue_jump(3);
        evening.test.frame(vec![]);
        assert!(evening.commands().iter().any(|cmd| matches!(cmd, Cmd::LoadHome)));

        // a refusal is an answer
        let mut evening = offline();
        evening.is_denied(4, crate::net::Purpose::Waveform);
        assert!(!evening.test.app.offline);
        assert!(evening.commands().iter().any(|cmd| matches!(cmd, Cmd::Online(true))));
    }

    #[test]
    fn a_refusal_from_before_a_click_does_not_stop_the_song() {
        let mut evening = Evening::under_way();
        evening.say(vec![AudioEv::Ended]);
        let first = evening.asked_for(3);
        evening.test.app.queue_jump(2);
        let second = evening.asked_for(3);
        evening.is_denied(3, first);
        assert_eq!((evening.message(), evening.now()), (None, (3, true, false, 0.0)));
        evening.is_denied(3, second);
        assert_eq!(evening.now(), (3, false, true, 0.0));
    }

    #[test]
    fn a_notice_from_before_a_click_does_not_count() {
        let mut evening = Evening::under_way();
        evening.test.app.advance(false);
        evening.is_taken_over(Some("phone"));
        assert_eq!((evening.message(), evening.now()), (None, (3, true, false, 0.0)));
        assert!(!evening.test.app.is_elsewhere);
    }

    #[test]
    fn music_that_stops_needs_no_claim_any_more() {
        type Stop = (&'static str, bool, fn(&mut Evening));
        let stops: [Stop; 7] = [
            ("pause", true, |evening| evening.test.app.toggle_play()),
            ("pause while a song loads", true, |evening| {
                evening.test.app.advance(false);
                evening.test.app.toggle_play();
            }),
            ("a refusal", true, |evening| {
                evening.test.app.advance(false);
                let purpose = evening.asked_for(3);
                evening.is_denied(3, purpose);
            }),
            ("no connection", true, |evening| {
                evening.test.app.stream_failures = 3;
                evening.test.app.advance(true);
                evening.is_refused(true);
            }),
            ("the end of the queue", true, |evening| {
                evening.test.app.queue_index = 3;
                evening.say(vec![AudioEv::Ended]);
            }),
            ("the next song", false, |evening| evening.test.app.advance(false)),
            ("play", false, |evening| {
                evening.say(vec![AudioEv::Paused(true)]);
                evening.test.app.toggle_play();
            }),
        ];
        for (what, wanted, stop) in stops {
            let mut evening = Evening::under_way();
            stop(&mut evening);
            let commands = evening.commands();
            assert_eq!(matches!(commands.iter().rfind(|cmd| matches!(cmd, Cmd::Claim | Cmd::DropClaim)), Some(Cmd::DropClaim)), wanted, "{what}");
        }
    }

    #[test]
    fn a_saved_song_plays_on_while_another_device_plays() {
        let mut evening = Evening::under_way();
        evening.test.app.downloads.save(&test_app::song(3), &[0; 100]);
        evening.test.app.advance(false);
        evening.begins();
        evening.plays_to(100.0);
        // the next one is not saved
        evening.plays_to(170.0);
        assert_eq!(evening.claims(), (vec![(4, false)], 1));
        evening.long_after_the_last_click();
        evening.asked.try_iter().for_each(drop);
        evening.is_taken_over(Some("phone"));
        assert!(!evening.is_paused());
        assert_eq!((evening.message(), evening.now()), (None, (3, true, false, 170.0)));
        assert!(evening.test.app.preload.is_none(), "the engine would go on to it");

        assert_eq!(evening.claims(), (vec![], 0));
        evening.say(vec![AudioEv::Ended]);
        evening.song_is_denied(4);
        assert_eq!((evening.message(), evening.now()), (Some("Playing on another device now"), (4, false, true, 0.0)));
    }

    #[test]
    fn a_song_that_is_not_given_because_of_another_device_is_not_skipped() {
        type End = (&'static str, u64, f64, fn(&mut Evening));
        let ends: [End; 3] = [
            ("the end of a song", 3, 0.0, |evening| evening.say(vec![AudioEv::Ended])),
            ("a break", 2, 100.0, |evening| evening.breaks_off(100.0)),
            ("next", 3, 0.0, |evening| evening.test.app.advance(false)),
        ];
        for (what, id, at, end) in ends {
            let mut evening = Evening::under_way();
            end(&mut evening);
            evening.claims();
            let by_hand = what == "next";
            evening.song_is_denied(id);
            let message = evening.message().unwrap();
            assert!(message.starts_with(if by_hand { "TIDAL still plays on another device" } else { "Playing on another device now" }), "{what}: {message}");
            for _ in 0..3 {
                evening.test.frame(vec![]);
            }
            assert_eq!((evening.now(), evening.claims()), ((id, false, true, at), (vec![], 0)), "{what}");
            assert_eq!(evening.test.app.stream_failures, 0, "{what}");
            evening.test.app.toggle_play();
            assert_eq!(evening.claims(), (vec![(id, true)], 0), "{what}");
            evening.is_answered(id);
            assert_eq!(evening.loads(), [(id, at, true)], "{what}");
        }
        // the answer for a song that was skipped
        let mut evening = Evening::under_way();
        evening.song_is_denied(1);
        assert_eq!((evening.message(), evening.now()), (None, (2, true, false, 100.0)));
    }

    #[test]
    fn nothing_is_fetched_ahead_while_another_device_plays() {
        use crate::net::Purpose;
        for (purpose, is_fresh) in [(Purpose::Preload, false), (Purpose::Prepare, false), (Purpose::Waveform, false), (Purpose::Download, false), (Purpose::Preload, true)] {
            let mut evening = Evening::under_way();
            if is_fresh {
                evening.test.app.claim();
                evening.commands();
            }
            evening.test.app.preload = None;
            evening.is_denied(3, purpose);
            evening.test.app.preload_retry = None;
            evening.test.frame(vec![]);
            // right after a claim, a refusal can be from before it
            assert_eq!(evening.claims(), (if is_fresh { vec![(3, false)] } else { vec![] }, 0), "{purpose:?}");
            assert_eq!(evening.now(), (2, true, false, 100.0), "{purpose:?}: the song plays on");
        }
        let mut evening = Evening::under_way();
        assert!(evening.test.app.preload.is_some());
        evening.is_denied(3, Purpose::Preload);
        assert!(evening.test.app.preload.is_none() && evening.test.app.preload_retry.is_some());
    }

    #[test]
    fn downloads_wait_for_the_other_device() {
        use crate::net::Purpose;
        let mut evening = Evening::under_way();
        evening.test.app.user = Some(User { name: String::new(), country: String::new() });
        evening.test.app.downloads.sign_in(1);
        evening.test.app.downloads.verified();
        let tracks = vec![test_app::song(8), test_app::song(9)];
        evening.test.app.downloads.keep(crate::download::store::Collection { kind: "tracks".into(), id: "single".into(), title: String::new(), cover: None, tracks });
        let lookups = |evening: &mut Evening| {
            evening.test.app.handle_downloads();
            let asked = evening.commands();
            asked.iter().filter_map(|cmd| if let Cmd::ResolveDownload { track_id, .. } = cmd { Some(*track_id) } else { None }).collect::<Vec<_>>()
        };
        assert_eq!(lookups(&mut evening), [8, 9]);
        for id in [9, 8] {
            evening.is_denied(id, Purpose::Download);
        }
        assert_eq!(evening.message(), Some("Downloads wait: TIDAL is playing on another device"));
        assert!(lookups(&mut evening).is_empty());
        assert!([8, 9].iter().all(|id| evening.test.app.downloads.status(*id) == Some(crate::download::Status::Queued)));
        // the first one after the rest finds out, without another message
        evening.test.app.toast = None;
        evening.test.app.downloads_rest = Instant::now().checked_sub(Duration::from_secs(1));
        assert_eq!(lookups(&mut evening), [8, 9]);
        evening.is_denied(8, Purpose::Download);
        assert_eq!(evening.message(), None);
        // a stream for this device ends the rest
        evening.test.app.advance(false);
        evening.is_answered(3);
        assert_eq!(lookups(&mut evening), [8]);
    }

    #[test]
    fn a_song_that_breaks_off_goes_on_at_its_place() {
        let mut evening = Evening::new(RepeatMode::Off, 3);
        evening.begins();
        evening.plays_to(99.9);
        evening.test.app.net.know_stream(1);
        let since = evening.test.app.track_changed;
        drop((evening.requests(), evening.loads()));

        evening.breaks_off(100.0);
        assert_eq!(evening.now(), (1, true, false, 100.0));
        assert_eq!(evening.test.app.cfg.last_position, 100.0);
        assert_eq!(evening.requests(), [1]);
        assert!(!evening.test.app.net.knows_stream(1), "the address that broke off");
        assert!(evening.test.app.toast.is_none() && evening.test.app.stream_failures == 0);
        evening.is_answered(1);
        assert_eq!(evening.loads(), [(1, 100.0, true)]);
        evening.begins();
        assert_eq!(evening.now(), (1, true, false, 100.0));
        assert_eq!(evening.test.app.track_changed, since, "no new song has begun");

        // each time ten seconds further on
        for at in [110.0, 120.0, 130.0] {
            evening.plays_to(at);
            evening.breaks_off(at);
            assert_eq!(evening.requests(), [1]);
            evening.begins();
            assert_eq!(evening.now(), (1, true, false, at));
        }
        evening.plays_to(139.9);
        evening.breaks_off(139.9);
        assert_eq!(evening.requests(), [2]);
        assert_eq!((evening.now(), evening.test.app.stream_failures), ((2, true, false, 0.0), 1));
        assert!(evening.test.app.toast.as_ref().unwrap().0.contains("gone"));
    }

    #[test]
    fn a_song_that_goes_on_counts_as_one_that_was_heard_through() {
        type Stop = fn(&mut Evening);
        let stops: [(&str, Stop); 3] = [
            ("a break", |evening| evening.breaks_off(59.0)),
            ("another output", |evening| {
                evening.test.app.pick_output("another".into());
                evening.test.app.toggle_play();
            }),
            ("the output is gone", |evening| {
                evening.say(vec![AudioEv::OutputFailed]);
                evening.test.app.toggle_play();
            }),
        ];
        let counted = |evening: &mut Evening, from| (from..200).find(|second| evening.test.app.listen.progress(f64::from(*second), 200.0));
        for (what, stop) in stops {
            let mut evening = Evening::new(RepeatMode::Off, 1);
            evening.begins();
            for second in 0..60 {
                assert!(!evening.test.app.listen.progress(f64::from(second), 200.0));
            }
            evening.plays_to(59.0);
            let since = evening.test.app.track_changed;
            stop(&mut evening);
            evening.begins();
            assert_eq!(evening.now(), (1, true, false, 59.0), "{what}");
            assert_eq!(evening.test.app.track_changed, since, "{what}");
            assert_eq!(counted(&mut evening, 60), Some(100), "{what}");
        }

        let mut evening = Evening::new(RepeatMode::Off, 1);
        evening.test.app.pick_output("another".into());
        evening.test.app.toggle_play();
        evening.begins();
        assert_eq!(counted(&mut evening, 0), Some(100), "a song that had not begun");
    }

    #[test]
    fn a_second_break_without_a_connection_waits_too() {
        for repeat in [RepeatMode::Off, RepeatMode::One, RepeatMode::All] {
            let mut evening = Evening::new(repeat, 3);
            evening.test.app.downloads.save(&test_app::song(2), &[0; 100]);
            evening.begins();
            evening.loses_its_connection(100.0);
            assert_eq!(evening.begins(), 1);
            drop(evening.requests());
            evening.test.app.net.know_stream(1);
            evening.loses_its_connection(103.0);
            assert_eq!((evening.now(), evening.requests()), ((1, false, true, 103.0), vec![]));
            assert!(!evening.test.app.net.knows_stream(1), "the address that broke off");
            assert_eq!((evening.test.app.loading, evening.test.app.stream_failures, evening.test.app.cfg.last_position), (None, 0, 103.0));
            assert!(evening.test.app.toast.as_ref().unwrap().0.contains("connection"));

            evening.test.app.offline = true;
            evening.test.app.toggle_play();
            assert_eq!((evening.now(), evening.requests()), ((1, true, false, 103.0), vec![1]));
            evening.begins();
            evening.plays_to(111.0);
            evening.loses_its_connection(111.0);
            assert_eq!(evening.now(), (1, false, true, 111.0));
        }

        let mut evening = Evening::new(RepeatMode::Off, 3);
        evening.begins();
        evening.loses_its_connection(100.0);
        evening.begins();
        evening.loses_its_connection(103.0);
        evening.test.app.toggle_play();
        evening.begins();
        evening.plays_to(111.0);
        evening.breaks_off(111.0);
        assert_eq!(evening.now(), (2, true, false, 0.0), "now it is the stream, less than ten seconds further");
    }

    #[test]
    fn the_last_song_that_is_given_up_keeps_its_place() {
        for repeat in [RepeatMode::Off, RepeatMode::One] {
            let mut evening = Evening::new(repeat, 1);
            while !evening.test.app.finished {
                evening.is_given_up();
            }
            assert_eq!((evening.now(), evening.test.app.cfg.last_position), ((1, false, true, 50.0), 50.0));
            assert!(evening.test.app.toast.as_ref().unwrap().0.contains("gone"));
            drop((evening.requests(), evening.loads()));
            evening.test.app.toggle_play();
            evening.is_answered(1);
            assert_eq!((evening.requests(), evening.loads()), (vec![1], vec![(1, 50.0, true)]));
            evening.begins();
            evening.breaks_off(53.0);
            assert_eq!(evening.requests(), [1], "with a try of its own");
        }
    }

    #[test]
    fn a_break_of_another_song_changes_nothing() {
        let mut evening = Evening::new(RepeatMode::Off, 3);
        evening.begins();
        evening.plays_to(20.0);
        drop(evening.requests());
        evening.say(vec![AudioEv::BrokeOff { track_id: 9, at: 150.0, message: "gone".into(), is_saved: false, is_lost: false }]);
        assert_eq!((evening.now(), evening.requests()), ((1, true, false, 20.0), vec![]));
    }

    #[test]
    fn what_the_engine_said_before_it_lost_its_song_is_too_late() {
        type Late = fn(&mut Evening);
        let news: [(&str, Late); 5] = [
            ("the next song begins", |evening| evening.starts(2, true)),
            ("its place", |evening| evening.plays_to(0.1)),
            ("it plays", |evening| evening.say(vec![AudioEv::Paused(false)])),
            ("the end", |evening| evening.say(vec![AudioEv::Ended])),
            ("a break", |evening| evening.breaks_off(41.0)),
        ];
        for (what, late) in news {
            let mut evening = Evening::new(RepeatMode::Off, 3);
            evening.begins();
            evening.plays_to(40.0);
            evening.test.app.pick_output("another".into());
            drop((evening.requests(), evening.loads()));
            late(&mut evening);
            assert_eq!((evening.now(), evening.requests()), ((1, false, true, 40.0), vec![]), "{what}");
            evening.test.app.toggle_play();
            evening.is_answered(1);
            assert_eq!((evening.requests(), evening.loads()), (vec![1], vec![(1, 40.0, true)]), "{what}");
        }
    }

    #[test]
    fn a_waiting_song_that_is_chosen_anew_begins_at_its_start() {
        type Choose = fn(&mut App);
        let choices: [(&str, f64, Choose); 5] = [
            ("in a list", 0.0, |app| app.play_tracks(vec![test_app::song(1), test_app::song(5)], 0, None)),
            ("alone", 0.0, |app| app.play_single(test_app::song(1))),
            ("in the queue", 0.0, |app| app.queue_jump(0)),
            ("play", 100.0, App::toggle_play),
            ("on the timeline", 70.0, |app| app.queue_jump_to(0, 70.0)),
        ];
        for (what, at, choose) in choices {
            let mut evening = Evening::new(RepeatMode::Off, 3);
            evening.begins();
            evening.breaks_off(100.0);
            evening.is_refused(true);
            evening.test.app.offline = false;
            drop((evening.requests(), evening.loads()));
            choose(&mut evening.test.app);
            assert_eq!(evening.now(), (1, true, false, at), "{what}");
            evening.is_answered(1);
            assert_eq!((evening.requests(), evening.loads()), (vec![1], vec![(1, at, true)]), "{what}");
        }
    }

    #[test]
    fn an_output_that_fails_after_the_music_has_stopped_changes_nothing() {
        let mut evening = Evening::new(RepeatMode::Off, 2);
        evening.begins();
        evening.plays_to(199.9);
        evening.say(vec![AudioEv::Ended]);
        evening.is_refused(false);
        assert_eq!(evening.now(), (2, false, true, 0.0));
        let since = evening.test.app.track_changed;
        evening.say(vec![AudioEv::OutputFailed]);
        evening.test.app.toggle_play();
        assert_eq!(evening.begins(), 2);
        assert!(evening.test.app.track_changed > since, "a song that never began is a new listen");

        evening.plays_to(199.9);
        evening.say(vec![AudioEv::Ended]);
        evening.say(vec![AudioEv::OutputFailed]);
        assert_eq!(evening.test.app.cfg.last_position, 0.0);
        let since = evening.test.app.track_changed;
        evening.test.app.toggle_play();
        evening.begins();
        assert_eq!(evening.now(), (2, true, false, 0.0), "a song that is over starts again");
        assert!(evening.test.app.track_changed > since);

        evening.plays_to(50.0);
        evening.breaks_off(50.0);
        evening.is_refused(true);
        let since = evening.test.app.track_changed;
        evening.say(vec![AudioEv::OutputFailed]);
        evening.test.app.toggle_play();
        evening.begins();
        assert_eq!(evening.now(), (2, true, false, 50.0), "a song that waits keeps its place");
        assert_eq!(evening.test.app.track_changed, since, "and its listen");
    }

    #[test]
    fn a_place_that_cannot_be_opened_is_dropped() {
        let mut evening = Evening::new(RepeatMode::Off, 1);
        evening.begins();
        evening.breaks_off(100.0);
        evening.test.app.seek(199.9);
        evening.say(vec![AudioEv::Error { message: "Playback failed: nothing there".into(), is_lost: false }]);
        assert_eq!((evening.now(), evening.test.app.cfg.last_position), ((1, false, true, 0.0), 0.0));
        drop((evening.requests(), evening.loads()));
        evening.test.app.toggle_play();
        evening.is_answered(1);
        assert_eq!((evening.requests(), evening.loads()), (vec![1], vec![(1, 0.0, true)]));
        let since = evening.test.app.track_changed;
        evening.begins();
        assert!(evening.test.app.track_changed > since, "it begins anew");
        evening.breaks_off(5.0);
        assert_eq!((evening.now(), evening.requests()), ((1, true, false, 5.0), vec![1]), "with a try of its own");

        let mut evening = Evening::new(RepeatMode::Off, 1);
        evening.test.app.queue_jump_to(0, 40.0);
        evening.is_refused(true);
        assert_eq!((evening.now(), evening.test.app.cfg.last_position), ((1, false, true, 40.0), 40.0), "it is the connection");
    }

    #[test]
    fn a_click_on_the_selected_output_does_nothing() {
        let mut evening = Evening::new(RepeatMode::Off, 1);
        evening.begins();
        evening.plays_to(40.0);
        for device in ["", "another"] {
            evening.test.app.cfg.output_device = device.into();
            evening.asked.try_iter().for_each(drop);
            evening.test.app.pick_output(device.into());
            assert_eq!(evening.now(), (1, true, false, 40.0));
            assert!(!evening.asked.try_iter().any(|cmd| matches!(cmd, AudioCmd::SetDevice(_))));
            assert!(evening.test.app.toast.is_none());
        }
    }

    #[test]
    fn a_song_without_an_output_is_tried_first_without_a_connection_too() {
        type Stop = fn(&mut Evening);
        let stops: [(&str, Stop); 2] =
            [("another output", |evening| evening.test.app.pick_output("another".into())), ("it is gone", |evening| evening.say(vec![AudioEv::OutputFailed]))];
        for (what, stop) in stops {
            let mut evening = Evening::new(RepeatMode::Off, 3);
            evening.test.app.downloads.save(&test_app::song(2), &[0; 100]);
            evening.begins();
            evening.plays_to(40.0);
            evening.test.app.offline = true;
            stop(&mut evening);
            drop(evening.requests());
            evening.test.app.toggle_play();
            assert_eq!((evening.now(), evening.requests()), ((1, true, false, 40.0), vec![1]), "{what}");
            evening.is_refused(true);
            assert_eq!(evening.now(), (1, false, true, 40.0), "{what}");
            assert!(evening.test.app.toast.as_ref().unwrap().0.contains("connection"), "{what}");
        }
    }

    #[test]
    fn missing_sound_is_told_until_it_is_back() {
        let mut evening = Evening::new(RepeatMode::Off, 3);
        evening.begins();
        evening.plays_to(40.0);
        evening.say(vec![AudioEv::Fed { is_fed: false, ran_short: true }]);
        evening.waits(2.0);
        assert_eq!(evening.message(), None);
        evening.waits(1.1);
        assert_eq!(evening.message(), Some(WAITING));
        for _ in 0..20 {
            evening.waits(2.0);
            assert_eq!(evening.message(), Some(WAITING), "as long as it takes");
        }
        assert!(evening.test.frame(vec![]).repaint >= Duration::from_millis(100), "it stands still");

        evening.plays_to(40.2);
        assert_eq!(evening.message(), Some(WAITING));
        for position in [40.4, 40.6, 40.8, 41.0, 41.2] {
            evening.waits(0.2);
            evening.plays_to(position);
        }
        evening.waits(0.5);
        assert_eq!(evening.message(), None, "it does not stay for the time of other messages");
    }

    #[test]
    fn a_song_that_loads_is_told_like_one_that_runs_dry() {
        let mut evening = Evening::new(RepeatMode::Off, 3);
        evening.waits(2.0);
        assert_eq!(evening.message(), None);
        evening.waits(1.1);
        assert_eq!(evening.message(), Some(WAITING));
        evening.test.app.queue_jump(1);
        evening.waits(0.5);
        evening.waits(1.5);
        assert_eq!(evening.message(), None, "another song was picked");
        evening.waits(1.1);
        assert_eq!(evening.message(), Some(WAITING));

        // the silence is as long as it is, whatever the app tries meanwhile
        let mut evening = Evening::new(RepeatMode::Off, 3);
        evening.begins();
        evening.plays_to(40.0);
        evening.say(vec![AudioEv::Fed { is_fed: false, ran_short: true }]);
        evening.waits(1.0);
        evening.breaks_off(40.1);
        evening.waits(1.0);
        evening.plays_to(40.05);
        evening.begins();
        evening.plays_to(40.1);
        evening.waits(1.1);
        assert_eq!(evening.message(), Some(WAITING));

        let mut evening = Evening::new(RepeatMode::Off, 3);
        evening.test.app.downloads.save(&test_app::song(2), &[0; 100]);
        evening.test.app.queue_jump(1);
        evening.waits(3.5);
        assert_eq!(evening.message(), None, "a saved song needs no connection");
    }

    #[test]
    fn missing_sound_gives_way_to_other_messages() {
        let mut evening = Evening::new(RepeatMode::Off, 3);
        evening.begins();
        evening.plays_to(40.0);
        evening.say(vec![AudioEv::Fed { is_fed: false, ran_short: true }]);
        evening.test.app.toast("Saved".into());
        evening.waits(3.1);
        assert_eq!(evening.message(), Some("Saved"));
        evening.waits(0.6);
        assert_eq!(evening.message(), Some(WAITING));
        evening.test.app.toast("Saved".into());
        evening.waits(1.0);
        assert_eq!(evening.message(), Some("Saved"));
        evening.waits(3.0);
        assert_eq!(evening.message(), Some(WAITING), "it is still silent");

        evening.breaks_off(40.0);
        assert_eq!(evening.message(), Some(WAITING), "it is loaded again");
        evening.is_refused(true);
        assert!(evening.message().unwrap().contains("Can't go on"));
        evening.waits(4.0);
        assert_eq!(evening.message(), None);
    }

    #[test]
    fn a_seek_in_a_paused_song_leaves_it_paused() {
        let mut evening = Evening::new(RepeatMode::Off, 3);
        evening.begins();
        evening.say(vec![AudioEv::Paused(true)]);
        // two answers that are still on their way
        evening.test.app.seek(70.0);
        evening.test.app.seek(80.0);
        evening.plays_to(70.0);
        assert!(!evening.test.app.playing);
        evening.plays_to(80.0);
        assert!(!evening.test.app.playing);
        assert_eq!(evening.test.app.position, 80.0);

        // anything after that is said only while it plays
        evening.plays_to(80.3);
        assert!(evening.test.app.playing);
        evening.say(vec![AudioEv::Paused(true)]);
        // the engine has lost the song and never answers
        evening.test.app.seek(90.0);
        evening.say(vec![AudioEv::Paused(false), AudioEv::Paused(true)]);
        evening.plays_to(90.3);
        assert!(evening.test.app.playing);
    }

    #[test]
    fn a_song_without_a_connection_waits_for_play() {
        for by_the_engine in [false, true] {
            for repeat in [RepeatMode::Off, RepeatMode::One, RepeatMode::All] {
                let mut evening = Evening::new(repeat, 3);
                evening.test.app.downloads.save(&test_app::song(2), &[0; 100]);
                evening.begins();
                evening.breaks_off(100.0);
                if by_the_engine {
                    evening.say(vec![AudioEv::Error { message: "Playback failed: nobody there".into(), is_lost: true }]);
                } else {
                    evening.is_refused(true);
                }
                evening.test.app.offline = true;
                (0..3).for_each(|_| drop(evening.test.frame(vec![])));
                assert_eq!(evening.now(), (1, false, true, 100.0));
                assert_eq!((evening.test.app.loading, evening.test.app.queue_index, evening.test.app.stream_failures), (None, 0, 0));
                assert_eq!(evening.test.app.cfg.last_position, 100.0);
                assert!(evening.test.app.toast.as_ref().unwrap().0.contains("connection"));
                drop((evening.requests(), evening.loads()));

                // still nobody there
                evening.test.app.toggle_play();
                assert_eq!((evening.requests(), evening.now()), (vec![1], (1, true, false, 100.0)));
                evening.is_refused(true);
                assert_eq!(evening.now(), (1, false, true, 100.0));

                evening.test.app.toggle_play();
                evening.is_answered(1);
                assert_eq!(evening.loads(), [(1, 100.0, true)]);
                evening.begins();
                assert_eq!(evening.now(), (1, true, false, 100.0));
            }
        }

        let mut evening = Evening::new(RepeatMode::Off, 1);
        evening.begins();
        evening.breaks_off(100.0);
        evening.is_refused(true);
        evening.test.app.offline = false;
        evening.test.app.previous();
        assert_eq!(evening.now(), (1, true, false, 0.0), "from its start");
    }

    const GONE: &str = "Can't go on with “Song 1”: the connection is gone. Press Play to try again.";

    /// After a start: song 1 was the last one, up to `position`. The third song of its list is saved.
    fn last_session(position: f64) -> Evening {
        let _cache = crate::cache::test_dir();
        crate::cache::write("tracks-Morning", &[1, 2, 3].map(test_app::song));
        begun(position, Some("Morning"))
    }

    fn begun(position: f64, source: Option<&str>) -> Evening {
        let mut evening = Evening::new(RepeatMode::Off, 1);
        let app = &mut evening.test.app;
        app.downloads.save(&test_app::song(3), &[0; 100]);
        (app.cfg.tray, app.playing, app.loading, app.autoplay) = (false, false, None, false);
        (app.cfg.last_track, app.cfg.last_position, app.cfg.last_source) = (Some(test_app::song(1)), position, source.map(Into::into));
        evening.test.app = evening.test.app.begin(None);
        drop((evening.commands(), evening.loads()));
        evening
    }

    fn list(evening: &Evening) -> Vec<u64> {
        evening.test.app.queue.iter().map(|song| song.id).collect()
    }

    #[test]
    fn the_last_song_waits_without_a_connection() {
        for (saved, at) in [(60.0, 60.0), (0.0, 0.0), (1.5, 0.0), (199.0, 0.0)] {
            for is_known in [false, true] {
                let what = format!("{saved} s, known: {is_known}");
                let mut evening = last_session(saved);
                assert_eq!((list(&evening), evening.now()), (vec![1, 2, 3], (1, false, true, at)), "{what}");
                evening.test.app.offline = is_known;
                // the second time it is known in any case
                for _ in 0..2 {
                    evening.test.app.toggle_play();
                    assert_eq!((evening.requests(), evening.now()), (vec![1], (1, true, false, at)), "{what}");
                    evening.is_refused(true);
                    (0..3).for_each(|_| drop(evening.test.frame(vec![])));
                    assert_eq!((evening.now(), evening.message()), ((1, false, true, at), Some(GONE)), "{what}");
                    let app = &evening.test.app;
                    assert_eq!((app.queue_index, app.loading, app.stream_failures), (0, None, 0), "{what}");
                    assert_eq!((app.cfg.last_track.as_ref().unwrap().id, app.cfg.last_position), (1, at), "{what}");
                    assert_eq!((evening.requests(), evening.loads()), (vec![], vec![]), "{what}: it does not try by itself");
                }
            }
        }
    }

    #[test]
    fn the_last_song_waits_when_the_engine_finds_no_connection() {
        for at in [0.0, 60.0] {
            let mut evening = last_session(at);
            evening.test.app.toggle_play();
            evening.is_answered(1);
            evening.test.app.net.know_stream(1);
            evening.say(vec![AudioEv::Error { message: "Playback failed: nobody there".into(), is_lost: true }]);
            assert_eq!((evening.now(), evening.message()), ((1, false, true, at), Some(GONE)));
            assert!(!evening.test.app.net.knows_stream(1), "the address that did not work");
        }
    }

    #[test]
    fn play_goes_on_once_the_connection_is_back() {
        for at in [0.0, 60.0] {
            let mut evening = last_session(at);
            evening.test.app.toggle_play();
            evening.is_refused(true);
            drop(evening.commands());
            evening.test.events.send(Ev::Saved(Vec::new(), 0)).unwrap();
            evening.test.frame(vec![]);
            assert!(!evening.test.app.offline);
            assert_eq!((evening.now(), evening.requests()), ((1, false, true, at), vec![]), "not by itself");
            let since = evening.test.app.track_changed;
            evening.test.app.toggle_play();
            evening.is_answered(1);
            assert_eq!((evening.requests(), evening.loads()), (vec![1], vec![(1, at, true)]));
            evening.begins();
            assert_eq!(evening.now(), (1, true, false, at));
            assert!(evening.test.app.track_changed > since, "a listen of its own");
        }
    }

    #[test]
    fn a_last_song_that_cannot_be_had_is_skipped() {
        for at in [0.0, 60.0] {
            let mut evening = last_session(at);
            evening.test.app.toggle_play();
            evening.is_refused(false);
            assert_eq!((evening.now(), evening.requests()), ((2, true, false, 0.0), vec![1, 2]));
        }
    }

    #[test]
    fn next_goes_to_a_downloaded_song() {
        for at in [0.0, 60.0] {
            for has_tried in [false, true] {
                let mut evening = last_session(at);
                evening.test.app.offline = true;
                if has_tried {
                    evening.test.app.toggle_play();
                    evening.is_refused(true);
                }
                drop(evening.requests());
                evening.test.app.advance(false);
                assert_eq!((evening.now(), evening.requests(), evening.loads()), ((3, true, false, 0.0), vec![], vec![(3, 0.0, true)]));
            }
        }
    }

    #[test]
    fn next_at_the_end_keeps_the_place_of_a_waiting_song() {
        for has_tried in [false, true] {
            let mut evening = begun(60.0, None);
            if has_tried {
                evening.test.app.toggle_play();
                evening.is_refused(true);
            }
            drop(evening.requests());
            let said = evening.message().map(str::to_owned);
            evening.test.app.advance(false);
            assert_eq!((evening.now(), evening.test.app.cfg.last_position), ((1, false, true, 60.0), 60.0), "tried: {has_tried}");
            assert_eq!((evening.requests(), evening.message()), (vec![], said.as_deref()), "tried: {has_tried}");
            evening.test.app.toggle_play();
            assert_eq!((evening.now(), evening.requests()), ((1, true, false, 60.0), vec![1]), "tried: {has_tried}");
        }
    }

    #[test]
    fn previous_at_the_start_waits_at_the_start_of_the_song() {
        type Before = fn(&mut Evening);
        let befores: [(&str, Before); 3] = [
            ("after the start", |_| ()),
            ("while it loads", |evening| evening.test.app.toggle_play()),
            ("after a try", |evening| {
                evening.test.app.toggle_play();
                evening.is_refused(true);
            }),
        ];
        for (when, before) in befores {
            for is_known in [false, true] {
                let what = format!("{when}, known: {is_known}");
                let mut evening = last_session(60.0);
                before(&mut evening);
                evening.test.app.offline = is_known;
                drop(evening.requests());
                evening.test.app.previous();
                assert_eq!((evening.now(), evening.requests()), ((1, true, false, 0.0), vec![1]), "{what}");
                evening.is_refused(true);
                assert_eq!((evening.now(), evening.message()), ((1, false, true, 0.0), Some(GONE)), "{what}");
                assert_eq!(evening.test.app.cfg.last_position, 0.0, "{what}");
            }
        }

        // one that broke off is a new listen from its start
        let mut evening = Evening::new(RepeatMode::Off, 1);
        evening.begins();
        evening.breaks_off(100.0);
        evening.is_refused(true);
        let since = evening.test.app.track_changed;
        evening.test.app.previous();
        evening.begins();
        assert!(evening.now() == (1, true, false, 0.0) && evening.test.app.track_changed > since);

        // a song that is over makes way for a downloaded one, as before
        let mut evening = Evening::new(RepeatMode::Off, 3);
        evening.test.app.downloads.save(&test_app::song(3), &[0; 100]);
        evening.test.app.stop_at_end();
        evening.test.app.loading = None;
        evening.test.app.offline = true;
        evening.test.app.previous();
        assert_eq!(evening.now(), (3, true, false, 0.0));
    }

    #[test]
    fn a_song_picked_offline_goes_on_to_a_downloaded_one() {
        type Pick = fn(&mut App);
        let picks: [(&str, Pick); 2] = [
            ("in a list", |app| app.play_tracks([1, 2, 3].map(test_app::song).into(), 0, None)),
            ("in the queue", |app| app.queue_jump(0)),
        ];
        for (what, pick) in picks {
            for at in [0.0, 60.0] {
                let mut evening = last_session(at);
                evening.test.app.offline = true;
                pick(&mut evening.test.app);
                assert_eq!((evening.now(), evening.loads()), ((3, true, false, 0.0), vec![(3, 0.0, true)]), "{what}");
            }
        }
    }

    #[test]
    fn a_downloaded_last_song_plays_at_its_place() {
        for at in [0.0, 60.0] {
            let mut evening = last_session(at);
            evening.test.app.downloads.save(&test_app::song(1), &[0; 100]);
            evening.test.app.offline = true;
            evening.test.app.toggle_play();
            assert_eq!((evening.now(), evening.requests(), evening.loads()), ((1, true, false, at), vec![], vec![(1, at, true)]));
        }
    }

    #[test]
    fn similar_songs_do_not_start_by_themselves() {
        for at in [0.0, 60.0] {
            let mut evening = begun(at, None);
            assert_eq!(evening.test.app.radio_for, Some(1));
            evening.test.events.send(Ev::Radio { track_id: 1, tracks: vec![test_app::song(8)] }).unwrap();
            evening.test.frame(vec![]);
            assert_eq!((list(&evening), evening.now(), evening.requests()), (vec![1, 8], (1, false, true, at), vec![]));
        }
    }

    #[test]
    fn songs_like_the_last_one_do_not_take_the_place_of_one_that_waits() {
        let mut evening = Evening::new(RepeatMode::Off, 1);
        evening.begins();
        evening.breaks_off(100.0);
        evening.is_refused(true);
        evening.test.app.radio_for = Some(1);
        evening.test.events.send(Ev::Radio { track_id: 1, tracks: vec![test_app::song(8)] }).unwrap();
        evening.test.frame(vec![]);
        assert_eq!((evening.now(), evening.test.app.queue.len()), ((1, false, true, 100.0), 2));
    }

    #[test]
    fn a_waiting_song_is_not_started_from_a_known_address_while_offline() {
        let mut evening = last_session(60.0);
        evening.test.app.offline = true;
        evening.test.app.net.know_stream(1);
        evening.test.app.toggle_play();
        assert_eq!((evening.now(), evening.requests()), ((1, true, false, 60.0), vec![1]));
        assert!(!evening.test.app.net.knows_stream(1), "it would be answered without a connection");
    }

    #[test]
    fn without_a_stream_for_a_song_that_broke_off_the_next_one_comes() {
        let mut evening = Evening::new(RepeatMode::Off, 2);
        evening.begins();
        evening.breaks_off(100.0);
        evening.is_refused(false);
        assert_eq!((evening.now(), evening.test.app.stream_failures), ((2, true, false, 0.0), 1));

        // nothing comes after it
        evening.begins();
        evening.breaks_off(70.0);
        evening.is_refused(false);
        assert_eq!(evening.now(), (2, false, true, 0.0));
        evening.test.app.toggle_play();
        assert_eq!(evening.now(), (2, true, false, 0.0));
    }

    #[test]
    fn the_user_decides_while_a_song_is_loaded_again() {
        let again = || {
            let mut evening = Evening::new(RepeatMode::Off, 3);
            evening.begins();
            evening.breaks_off(100.0);
            drop((evening.requests(), evening.loads()));
            evening
        };
        let mut evening = again();
        evening.test.app.toggle_play();
        evening.is_answered(1);
        assert_eq!(evening.loads(), [(1, 100.0, false)]);
        evening.begins();
        assert_eq!(evening.now(), (1, false, false, 100.0), "a pause");

        let mut evening = again();
        evening.test.app.toggle_play();
        evening.is_refused(true);
        assert_eq!(evening.now(), (1, false, true, 100.0), "a pause without a connection");

        let mut evening = again();
        evening.test.app.seek(30.0);
        evening.is_answered(1);
        assert_eq!(evening.loads(), [(1, 30.0, true)]);
        evening.begins();
        evening.plays_to(45.0);
        evening.breaks_off(45.0);
        assert_eq!((evening.now(), evening.requests()), ((1, true, false, 45.0), vec![1]), "ten seconds after the seek");

        let mut evening = again();
        evening.test.app.seek(30.0);
        evening.is_refused(true);
        assert_eq!(evening.now(), (1, false, true, 30.0), "a seek without a connection");
        evening.test.app.toggle_play();
        assert_eq!(evening.now(), (1, true, false, 30.0));

        type Skip = fn(&mut App);
        let skips: [(&str, Skip); 2] = [("next", |app| app.advance(false)), ("another song", |app| app.queue_jump(1))];
        for (what, skip) in skips {
            let mut evening = again();
            skip(&mut evening.test.app);
            evening.is_answered(1);
            assert_eq!((evening.now(), evening.loads()), ((2, true, false, 0.0), vec![]), "{what}");
            evening.begins();
            evening.breaks_off(5.0);
            assert_eq!(evening.now(), (2, true, false, 5.0), "{what}: it has its own try");
        }

        let mut evening = again();
        evening.test.app.logout();
        evening.is_answered(1);
        evening.breaks_off(100.0);
        let app = &evening.test.app;
        assert!(app.current.is_none() && app.loading.is_none() && app.resume.is_none() && !app.playing);
        assert_eq!((evening.requests(), evening.loads()), (vec![], vec![]));

        let mut evening = again();
        evening.is_refused(true);
        evening.test.app.logout();
        evening.test.app.offline = false;
        evening.test.app.play_tracks(vec![test_app::song(1)], 0, None);
        assert_eq!(evening.now(), (1, true, false, 0.0), "the next user hears it from the start");
        evening.begins();
        evening.breaks_off(5.0);
        assert_eq!((evening.now(), evening.test.app.stream_failures), ((1, true, false, 5.0), 0), "with a try of its own");
    }

    #[test]
    fn a_saved_song_that_breaks_off_is_not_tried_again() {
        let mut evening = Evening::new(RepeatMode::Off, 3);
        evening.begins();
        evening.say(vec![AudioEv::BrokeOff { track_id: 1, at: 100.0, message: "Playback failed: damaged".into(), is_saved: true, is_lost: false }]);
        assert_eq!((evening.now(), evening.test.app.stream_failures), ((2, true, false, 0.0), 1));

        // it was saved while it played from the net
        evening.begins();
        evening.test.app.downloads.save(&test_app::song(2), &[0; 100]);
        drop((evening.requests(), evening.loads()));
        evening.test.app.offline = true;
        evening.breaks_off(100.0);
        assert_eq!((evening.requests(), evening.loads()), (vec![], vec![(2, 100.0, true)]));
    }

    #[test]
    fn the_next_song_is_fetched_only_once_the_broken_one_is_back() {
        let mut evening = Evening::new(RepeatMode::Off, 3);
        evening.begins();
        evening.breaks_off(100.0);
        evening.is_answered(1);
        assert!(evening.test.app.preload.is_none(), "loading the song would throw it away");
        evening.begins();
        evening.test.frame(vec![]);
        assert!(evening.test.app.preload.is_some_and(|(_, _, id)| id == 2));

        let since = evening.test.app.track_changed;
        evening.starts(2, true);
        assert!(evening.test.app.track_changed > since && evening.test.app.broken.is_none(), "a new song has begun");
    }

    #[test]
    fn play_loads_the_song_whenever_the_engine_has_none() {
        type Stop = fn(&mut Evening);
        let stops: [(&str, f64, Stop); 5] = [
            ("the last song does not load", 0.0, |evening| {
                evening.test.app.net.know_stream(1);
                evening.is_refused(false);
                assert!(!evening.test.app.net.knows_stream(1), "the address that did not work");
            }),
            ("nothing can be loaded", 0.0, |evening| {
                evening.test.app.offline = true;
                evening.test.app.start_current(By::Hand);
            }),
            ("the output is gone", 40.0, |evening| {
                evening.begins();
                evening.plays_to(40.0);
                evening.say(vec![AudioEv::OutputFailed]);
            }),
            ("another output", 40.0, |evening| {
                evening.begins();
                evening.plays_to(40.0);
                evening.test.app.pick_output("another".into());
            }),
            ("another output while it loads", 0.0, |evening| evening.test.app.pick_output("another".into())),
        ];
        for (what, at, stop) in stops {
            let mut evening = Evening::new(RepeatMode::Off, 1);
            stop(&mut evening);
            assert_eq!((evening.now(), evening.test.app.loading), ((1, false, true, at), None), "{what}");
            evening.test.app.offline = false;
            drop(evening.requests());
            evening.test.app.toggle_play();
            assert_eq!((evening.now(), evening.requests()), ((1, true, false, at), vec![1]), "{what}");
        }

        let mut evening = Evening::new(RepeatMode::Off, 1);
        evening.begins();
        evening.say(vec![AudioEv::Ended]);
        evening.test.app.pick_output("another".into());
        assert_eq!(evening.test.app.resume, None, "a song that is over begins anew");
    }

    #[test]
    fn a_stream_that_always_breaks_off_is_given_up() {
        for (repeat, songs) in [(RepeatMode::One, 1), (RepeatMode::One, 3), (RepeatMode::All, 1), (RepeatMode::All, 3), (RepeatMode::Off, 10)] {
            let mut evening = Evening::new(repeat, songs);
            assert_eq!(evening.broken(), 4, "{repeat:?}, {songs} songs");
            assert_eq!(evening.requests().len(), 8, "{repeat:?}, {songs} songs");
            let (_, plays, is_finished, at) = evening.now();
            assert_eq!((plays, is_finished, at, evening.test.app.resume.is_some()), (false, true, 50.0, true));
            assert!(evening.test.app.toast.as_ref().unwrap().0.contains("gone"));

            // the user wants it all the same
            evening.test.app.toggle_play();
            assert!(evening.test.app.playing);
            assert_eq!(evening.broken(), 4, "{repeat:?}, {songs} songs");
        }
    }

    #[test]
    fn a_break_now_and_then_does_not_stop_the_music() {
        type Good = fn(&mut Evening, u64);
        let goods: [(&str, Good, usize); 2] = [
            (
                "the app starts the next one",
                |evening, _| {
                    evening.begins();
                    evening.say(vec![AudioEv::Ended]);
                },
                4,
            ),
            (
                "the engine starts the next one",
                |evening, id| {
                    evening.begins();
                    // far enough for the next one to be fetched
                    evening.plays_to(50.0);
                    evening.starts(id % 3 + 1, true);
                    evening.breaks_off(50.0);
                    evening.begins();
                    evening.breaks_off(50.0);
                },
                3,
            ),
        ];
        for (name, good, left) in goods {
            let mut evening = Evening::new(RepeatMode::All, 3);
            for round in 0..10 {
                for is_good in [false, false, true] {
                    let id = evening.test.app.loading.unwrap_or_else(|| panic!("{name}: silent in round {round}"));
                    if is_good {
                        good(&mut evening, id);
                    } else {
                        evening.is_given_up();
                    }
                }
            }
            assert_eq!(evening.broken(), left, "{name}");
        }
    }

    #[test]
    fn songs_that_break_off_and_songs_that_do_not_load_count_together() {
        let mut evening = Evening::new(RepeatMode::All, 3);
        for is_loaded in [true, false, true] {
            if is_loaded {
                evening.is_given_up();
            } else {
                evening.say(vec![AudioEv::Error { message: "Playback failed: nobody there".into(), is_lost: true }]);
            }
        }
        assert_eq!(evening.broken(), 1);
    }

    #[test]
    fn a_new_queue_and_a_new_user_have_all_tries() {
        let mut evening = Evening::new(RepeatMode::All, 3);
        assert_eq!(evening.broken(), 4);
        evening.test.app.queue.clear();
        evening.test.app.queue_all((1..=3).map(test_app::song).collect(), None);
        assert_eq!(evening.broken(), 4);
        evening.test.app.logout();
        assert_eq!(evening.test.app.stream_failures, 0);
    }

    #[test]
    fn a_break_does_not_get_in_the_way_of_another_song() {
        let mut evening = Evening::new(RepeatMode::Off, 5);
        evening.begins();
        evening.test.app.queue_jump(3);
        evening.asked.try_iter().for_each(drop);
        evening.breaks_off(50.0);
        assert_eq!((evening.test.app.loading, evening.test.app.stream_failures), (Some(4), 0));
        assert!(!evening.asked.try_iter().any(|cmd| matches!(cmd, AudioCmd::Halt)), "it goes on loading");
    }

    #[test]
    fn the_shuffle_button_of_a_page_plays_what_the_page_shows() {
        let click = |test: &mut test_app::TestApp| {
            let button = test.frame(vec![]).texts("Shuffle")[0].center();
            test.click(button);
        };
        let queued = |test: &test_app::TestApp| test.app.queue.iter().map(|track| track.id).collect::<std::collections::BTreeSet<u64>>();

        let mut test = test_app::TestApp::new(egui::vec2(1440.0, 900.0));
        test.open_songs(12);
        test.app.queue.clear();
        test.app.cfg.shuffle = false;
        click(&mut test);
        assert_eq!((queued(&test), test.app.cfg.shuffle), ((1..=12).collect(), true));
        assert_eq!(test.app.playing_from.as_deref(), Some("Morning"));

        test.app.list_filter = test_app::song(7).title;
        click(&mut test);
        assert_eq!((queued(&test), test.app.cfg.shuffle), ([7].into(), true), "only the songs that are shown, and shuffle stays on");

        test.app.list_filter = "no such song".into();
        assert!(!test.frame(vec![]).contains("Shuffle"));
    }

    #[test]
    fn the_page_of_a_playlist_has_a_switch_for_mix() {
        let mut test = test_app::TestApp::new(egui::vec2(1440.0, 900.0));
        test.open_songs(12);
        for (label, expected) in [("Mix: off", vec!["Morning"]), ("Mix: on", vec![])] {
            let button = test.frame(vec![]).texts(label)[0].center();
            test.click(button);
            assert_eq!(test.app.cfg.mix_lists, expected);
        }
        test.app.set_mixes("Morning", true);
        test.app.delete_playlist("Morning".into());
        assert_eq!(test.app.cfg.mix_lists, ["Morning"], "TIDAL can still refuse it");
        test.events.send(Ev::Deleted { uuid: "Morning".into() }).unwrap();
        test.frame(vec![]);
        assert!(test.app.cfg.mix_lists.is_empty(), "nothing is left of a deleted playlist");

        test.open_songs(12);
        test.app.cfg.set_transition(crate::transition::TransitionMode::Mix);
        assert!(!test.frame(vec![]).contains("Mix: "), "everything is mixed anyway");
        test.app.cfg.set_transition(crate::transition::TransitionMode::Off);
        test.app.open_playlist.as_mut().unwrap().uuid = "album:5".into();
        assert!(!test.frame(vec![]).contains("Mix: "), "an album");
    }

    #[test]
    fn the_shuffle_button_of_an_artist_plays_the_popular_songs() {
        let mut test = test_app::TestApp::new(egui::vec2(1440.0, 900.0));
        let page = ArtistPage { artist: Artist { id: 9, ..Default::default() }, top_tracks: (1..=6).map(test_app::song).collect(), done: true, ..Default::default() };
        test.app.artist_pages.insert(9, page, 1);
        (test.app.view, test.app.current_artist) = (View::Artist, Some(9));
        test.app.cfg.shuffle = false;
        let button = test.frame(vec![]).texts("Shuffle")[0].center();
        test.click(button);
        assert_eq!((test.app.queue.len(), test.app.cfg.shuffle), (6, true));
        assert_eq!(test.app.playing_from.as_deref(), Some("artist:9"));
    }

    #[test]
    fn a_song_taken_out_stays_in_what_has_the_list_already() {
        let mut test = test_app::TestApp::new(egui::vec2(1440.0, 900.0));
        test.open_songs(4);
        test.app.downloads.sign_in(1);
        let open = test.app.open_playlist.clone().unwrap();
        test.app.play_tracks(open.tracks.to_vec(), 0, None);
        test.app.keep_collection("Morning", "Morning", None, open.tracks.to_vec());
        test.app.push_history();
        test.app.remove_from_playlist(&[1]);

        let ids = |tracks: &[Track]| tracks.iter().map(|track| track.id).collect::<Vec<u64>>();
        let Some(Loc::Playlist(last)) = test.app.history.last() else { panic!("no page to go back to") };
        assert_eq!(ids(&last.tracks), [1, 2, 3, 4]);
        assert_eq!(ids(&test.app.queue), [1, 2, 3, 4]);
        assert_eq!(ids(&test.app.downloads.collection("playlist", "Morning").unwrap().tracks), [1, 2, 3, 4]);
        assert_eq!(ids(&test.app.open_playlist.as_ref().unwrap().tracks), [1, 3, 4]);
    }

    #[test]
    fn a_click_on_the_title_opens_the_album_if_there_is_one() {
        let click = |track: &Track| {
            let ctx = egui::Context::default();
            ui::setup_fonts(&ctx);
            let pos = egui::pos2(20.0, 16.0);
            let button = |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
            let mut opened = None;
            for events in [vec![], vec![egui::Event::PointerMoved(pos)], vec![button(true)], vec![button(false)]] {
                let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(400.0, 100.0))), events, ..Default::default() };
                let _ = ctx.run(input, |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        opened = opened.take().or(title_link(ui, RichText::new(&track.title).size(15.0), Some(track), true).1);
                    });
                });
            }
            opened
        };
        let mut song: Track = serde_json::from_value(serde_json::json!({"id": 1, "title": "Night Drive", "artist": {"id": 7, "name": "Marlow"}, "album": {"id": 5, "title": "Blue Hours"}})).unwrap();
        let album = click(&song).unwrap();
        assert_eq!((album.id, album.artist_names().as_str()), (5, "Marlow"));
        song.album = None;
        assert!(click(&song).is_none());
    }

    fn press_key(test: &mut test_app::TestApp, key: egui::Key, modifiers: egui::Modifiers) {
        test.frame(vec![egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers }]);
        test.frame(vec![]);
    }

    fn press_button(test: &mut test_app::TestApp, button: egui::PointerButton) {
        test.press(egui::pos2(700.0, 500.0), button);
    }

    #[test]
    fn escape_works_after_the_view_changed_under_an_open_popup() {
        type Way = (&'static str, fn(&mut test_app::TestApp));
        let ways: [Way; 4] = [
            ("F", |test| press_key(test, egui::Key::F, egui::Modifiers::NONE)),
            ("back", |test| press_button(test, egui::PointerButton::Extra1)),
            ("forward", |test| press_button(test, egui::PointerButton::Extra2)),
            ("a search", |test| test.app.go_search()),
        ];
        for (name, go) in ways {
            let mut test = test_app::TestApp::new(egui::vec2(1440.0, 900.0));
            test.open_songs(4);
            test.app.history = vec![Loc::Home];
            test.app.forward_history = vec![Loc::Home];
            test.frame(vec![]);
            let sort = test.frame(vec![]).texts("Sort")[0];
            assert!(test.click(sort.center()).contains("Length"), "{name}: the popup is not open");

            go(&mut test);
            assert!(test.app.now_open || test.app.open_playlist.is_none(), "{name}: the view is the same");
            press_key(&mut test, egui::Key::Comma, egui::Modifiers::COMMAND);
            assert!(test.app.settings_open, "{name}");
            press_key(&mut test, egui::Key::Escape, egui::Modifiers::NONE);
            assert!(!test.app.settings_open, "{name}: Esc does not close the settings");
        }
    }

    #[test]
    fn a_link_that_is_ready_while_another_window_has_the_focus_is_copied_later() {
        let copied = |drawn: &test_app::Drawn| matches!(&drawn.commands[..], [egui::OutputCommand::CopyText(text)] if text == "a link");
        let mut test = test_app::TestApp::new(egui::vec2(1440.0, 900.0));
        test.viewport.focused = Some(false);
        test.frame(vec![]);
        test.app.copy_late("a link".into(), true);
        assert!(test.frame(vec![]).commands.is_empty(), "a compositor drops text from a window without the focus");
        assert!(test.app.toast.is_none(), "it says that the link is copied");
        test.viewport.focused = Some(true);
        assert!(copied(&test.frame(vec![])));
        assert_eq!(test.app.toast.as_ref().map(|(text, _)| text.as_str()), Some("Link copied"));
        assert!(test.frame(vec![]).commands.is_empty(), "it is copied twice");
    }

    #[test]
    fn a_renewal_that_names_no_user_keeps_the_id() {
        let mut test = test_app::TestApp::new(egui::vec2(1440.0, 900.0));
        test.app.cfg.user_id = Some(1);
        let mut renewed = |user_id| {
            test.events.send(Ev::Tokens(crate::tidal::Tokens { access_token: "new".into(), refresh_token: "new".into(), user_id, ..Default::default() })).unwrap();
            test.app.handle_net_events();
            (test.app.cfg.refresh_token.clone(), test.app.cfg.user_id)
        };
        assert_eq!(renewed(None), ("new".into(), Some(1)));
        assert_eq!(renewed(Some(2)), ("new".into(), Some(2)));
        test.app.logout();
        assert!(test.app.cfg.user_id.is_none());
    }

    #[test]
    fn a_late_renewal_does_not_sign_the_old_account_in_again() {
        let tokens = |name: &str| crate::tidal::Tokens { access_token: name.into(), refresh_token: name.into(), user_id: Some(1), ..Default::default() };
        let mut test = test_app::TestApp::new(egui::vec2(1440.0, 900.0));
        let kept = |test: &mut test_app::TestApp, event| {
            test.events.send(event).unwrap();
            test.app.handle_net_events();
            test.app.cfg.refresh_token.clone()
        };
        assert_eq!(kept(&mut test, Ev::Tokens(tokens("renewed"))), "renewed");
        test.app.logout();
        test.app.login_busy = true;
        assert_eq!(kept(&mut test, Ev::Tokens(tokens("late"))), "");
        test.app.device_code = Some(DeviceCode { user_code: "u".into(), uri: "https://link.example".into(), uri_complete: None });
        assert_eq!(kept(&mut test, Ev::Tokens(tokens("late"))), "");
        assert!(test.app.cfg.user_id.is_none());
        assert_eq!(kept(&mut test, Ev::SignedIn(tokens("next"))), "next");
    }

    #[test]
    fn signing_out_forgets_what_the_account_did() {
        let rewind = || Box::new(crate::model::Rewind { year: 2026, ..Default::default() });
        let mut test = test_app::TestApp::new(egui::vec2(1440.0, 900.0));
        test.app.cfg.recent_searches = vec!["neon".into()];
        test.app.open_rewind(None);
        test.app.start_import("abc".into());
        let job = test.app.import_job;
        let import = || Ev::ImportStart { job, name: "Evening".into(), cover: None, tracks: Vec::new() };
        for event in [Ev::Rewind(rewind()), import()] {
            test.events.send(event).unwrap();
        }
        test.app.handle_net_events();
        test.app.rewind_month = Some(6);
        test.app.rewind_loading = true;
        let page = || ArtistPage { artist: Artist { id: 9, ..Default::default() }, ..Default::default() };
        test.app.artist_pages.insert(9, page(), 1);
        test.app.search_query = "neon".into();
        test.app.perform_search(true);
        assert!(test.app.rewind.is_some() && test.app.import.as_ref().is_some_and(|state| state.loaded));

        test.app.logout();
        let is_forgotten = |app: &App| app.rewind.is_none() && app.rewind_month.is_none() && !app.rewind_loading && app.import.is_none() && app.home.is_empty() && app.artist_pages.get(&9).is_none() && app.results.is_none() && app.search_query.is_empty() && !app.search_loading;
        assert!(is_forgotten(&test.app) && test.app.cfg.recent_searches.is_empty());
        let found = || Ev::Search { query: "neon".into(), results: SearchResults::default() };
        let opened = Ev::Open(Opened::Artist(Box::default()), true);
        for event in [found(), opened, Ev::Home(vec![("Mixes".into(), Vec::new())]), Ev::Rewind(rewind()), import(), Ev::Artist(Box::new(page()))] {
            test.events.send(event).unwrap();
        }
        test.app.handle_net_events();
        assert!(is_forgotten(&test.app) && test.app.home_load == HomeLoad::Waiting);
    }

    #[test]
    fn similar_songs_asked_for_before_signing_out_stay_away() {
        let mut evening = Evening::new(RepeatMode::Off, 1);
        evening.begins();
        evening.test.frame(vec![]);
        assert_eq!(evening.test.app.radio_for, Some(1));
        evening.test.app.logout();
        evening.test.events.send(Ev::Radio { track_id: 1, tracks: vec![test_app::song(8)] }).unwrap();
        evening.test.frame(vec![]);
        assert_eq!(list(&evening), Vec::<u64>::new());
    }

    #[test]
    fn escape_closes_the_settings_after_the_page_with_an_open_list_is_gone() {
        type Way = (&'static str, fn(&mut test_app::TestApp));
        let ways: [Way; 3] = [
            ("another page", |test| {
                let page = test.frame(vec![]).texts("Shortcuts")[0];
                test.click(page.center());
            }),
            ("closed and opened on another page", |test| {
                test.app.settings_open = false;
                test.frame(vec![]);
                (test.app.settings_open, test.app.settings_tab) = (true, SettingsTab::Shortcuts);
            }),
            ("signed out", |test| {
                test.app.settings_open = false;
                test.app.logout();
                test.frame(vec![]);
                (test.app.settings_open, test.app.settings_tab) = (true, SettingsTab::Shortcuts);
            }),
        ];
        let mut stuck = Vec::new();
        for tab in [SettingsTab::Playback, SettingsTab::Equalizer] {
            for (name, go) in ways {
                let mut test = test_app::TestApp::new(egui::vec2(1440.0, 900.0));
                (test.app.settings_open, test.app.settings_tab) = (true, tab);
                let label = if tab == SettingsTab::Playback { "Default device" } else { test.app.cfg.eq.bands[test.app.eq_selected].kind.label() };
                for _ in 0..3 {
                    test.frame(vec![]);
                }
                if test.frame(vec![]).texts(label).is_empty() {
                    let wheel = egui::Event::MouseWheel { unit: egui::MouseWheelUnit::Point, delta: egui::vec2(0.0, -400.0), modifiers: egui::Modifiers::NONE };
                    test.frame(vec![egui::Event::PointerMoved(egui::pos2(900.0, 200.0)), wheel]);
                    for _ in 0..20 {
                        test.frame(vec![]);
                    }
                }
                let list = test.frame(vec![]).texts(label)[0];
                test.click(list.center());
                assert!(test.ctx.memory(egui::Memory::any_popup_open), "{name}: the list is not open");

                go(&mut test);
                test.frame(vec![]);
                press_key(&mut test, egui::Key::Escape, egui::Modifiers::NONE);
                if test.app.settings_open {
                    stuck.push((tab as u8, name));
                }
            }
        }
        assert!(stuck.is_empty(), "Esc does not close the settings: {stuck:?}");
    }

    #[test]
    fn nothing_that_was_open_lies_over_the_page_one_goes_back_to() {
        let open = |test: &mut test_app::TestApp, what: &str| match what {
            "Length" => {
                let sort = test.frame(vec![]).texts("Sort")[0];
                test.click(sort.center());
            }
            "Add to queue" => {
                let song = test.frame(vec![]).texts("Song 3")[0];
                test.press(song.center(), egui::PointerButton::Secondary);
            }
            "neon" => {
                test.click(egui::pos2(720.0, 40.0));
                press_key(test, egui::Key::Tab, egui::Modifiers::NONE);
            }
            _ => test.app.profile_menu_open = true,
        };
        let mut left = Vec::new();
        for what in ["Length", "Add to queue", "neon", "Sign out"] {
            let mut test = test_app::TestApp::new(egui::vec2(1440.0, 900.0));
            test.app.cfg.recent_searches = vec!["neon".into()];
            test.open_songs(4);
            let list = test.app.open_playlist.clone().unwrap();
            test.frame(vec![]);
            open(&mut test, what);
            test.frame(vec![]);
            assert!(test.frame(vec![]).contains(what), "{what}: not open");

            test.app.history = vec![Loc::Playlist(OpenPlaylist { uuid: "Evening".into(), title: "Evening".into(), ..list })];
            press_button(&mut test, egui::PointerButton::Extra1);
            test.frame(vec![]);
            if test.frame(vec![]).contains(what) {
                left.push(what);
            }
        }
        assert!(left.is_empty(), "still there: {left:?}");
    }

    #[test]
    fn a_search_that_starts_late_leaves_the_menus_open() {
        for (is_context_menu, entry) in [(false, "Sign out"), (true, "Edit details")] {
            let mut test = test_app::TestApp::new(egui::vec2(1440.0, 900.0));
            test.open_songs(4);
            test.app.search_query = "neon".into();
            test.app.go_search();
            if is_context_menu {
                let playlist = test.frame(vec![]).texts("Evening")[0].center();
                test.press(egui::pos2(40.0, playlist.y), egui::PointerButton::Secondary);
            } else {
                test.app.profile_menu_open = true;
            }
            test.frame(vec![]);
            assert!(test.frame(vec![]).contains(entry));
            test.app.search_pending = Some(Instant::now() - Duration::from_secs(1));
            test.frame(vec![]);
            assert!(test.frame(vec![]).contains(entry), "{entry}");
            assert_eq!(test.app.last_query, "neon");
        }
    }

    #[test]
    fn the_key_for_the_full_screen_player_closes_the_settings_menu() {
        for now_open in [false, true] {
            let mut test = test_app::TestApp::new(egui::vec2(1440.0, 900.0));
            test.app.now_open = now_open;
            test.app.profile_menu_open = true;
            test.frame(vec![]);
            assert!(test.frame(vec![]).contains("Sign out"));
            press_key(&mut test, egui::Key::F, egui::Modifiers::NONE);
            assert_eq!(test.app.now_open, !now_open);
            assert!(!test.app.profile_menu_open && !test.frame(vec![]).contains("Sign out"), "over the view that F opens");
        }
    }

    #[test]
    fn a_long_list_draws_only_the_songs_in_view() {
        const SONGS: u32 = 2000;
        let tracks: Vec<Track> = (0..SONGS)
            .map(|i| serde_json::from_value(serde_json::json!({"id": i, "title": format!("Song {i}"), "album": {"id": i, "title": "Album", "cover": format!("cover-{i}")}})).unwrap())
            .collect();
        let downloads = crate::download::Downloads::new(Some(std::env::temp_dir().join("oxytide-row-test")));
        let (liked, textures) = (HashSet::new(), Textures::new(TEXTURE_BYTES));
        let row_ctx = TrackCtx { is_picked: None, playing_list: None, liked: &liked, playlists: &[], playing: true, bars: [0.0; VIZ_BARS], downloads: &downloads, offline: false, lrclib_off: &[], lrclib_shown: None, remove_at: None, can_move: false, last: 0, drags: false, list: None, in_queue: None, nth: None, next: None, notes: None, rows: Rows::Text };
        let ctx = egui::Context::default();
        ui::setup_fonts(&ctx);
        let draw = |offset: f32| {
            let mut want = Vec::new();
            let mut height = 0.0;
            let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1200.0, 800.0))), ..Default::default() };
            let _ = ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let list = egui::ScrollArea::vertical().vertical_scroll_offset(offset).show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        for (i, track) in tracks.iter().enumerate() {
                            track_row(ui, &textures, i + 1, track, false, &mut want, &row_ctx, &mut None);
                        }
                    });
                    height = list.content_size.y;
                });
            });
            (want, height)
        };
        for (offset, in_view) in [(0.0, 0), (54.0 * 1000.0, 1000)] {
            let (want, height) = draw(offset);
            assert!((height - 54.0 * SONGS as f32).abs() < 1.0, "the scroll bar still covers the whole list: {height}");
            assert!(want.contains(&tracks[in_view].cover_url(COVER_ROW).unwrap()));
            assert!(want.len() < 60, "{} covers asked for", want.len());
        }
    }

    #[test]
    fn songs_shuffled_in_later_come_after_the_rest_and_each_once() {
        let mut order: Vec<usize> = (0..50).collect();
        shuffle_with(&mut order, 12345);
        let mut sorted = order.clone();
        sorted.sort_unstable();
        assert_eq!(sorted, (0..50).collect::<Vec<_>>());
        assert_ne!(order, sorted);
    }

    #[test]
    fn side_buttons_navigate_once_without_leaking_pointer_state() {
        let ctx = egui::Context::default();
        let mut navigations = Vec::new();
        for button in [egui::PointerButton::Extra1, egui::PointerButton::Extra2] {
            // Press, hold/move, release: none of these may become a UI drag/click.
            for pressed in [Some(true), None, Some(false)] {
                let pos = egui::pos2(20.0, 30.0);
                let mut input = egui::RawInput::default();
                input.events.push(egui::Event::PointerMoved(pos));
                if let Some(pressed) = pressed {
                    input.events.push(egui::Event::PointerButton {
                        pos,
                        button,
                        pressed,
                        modifiers: egui::Modifiers::NONE,
                    });
                }
                navigation_input(&mut input, |button| navigations.push(button));
                let _ = ctx.run(input, |ctx| {
                    ctx.input(|i| {
                        assert!(!i.pointer.any_down());
                        assert!(!i.pointer.any_pressed());
                        assert!(!i.pointer.any_released());
                        assert!(!i.pointer.any_click());
                    });
                });
            }
        }
        assert_eq!(navigations, [egui::PointerButton::Extra1, egui::PointerButton::Extra2]);
    }

    #[test]
    fn side_button_filter_preserves_other_input_and_navigation_order() {
        let button_event = |button, pressed| egui::Event::PointerButton {
            pos: egui::pos2(20.0, 30.0),
            button,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        let ordinary = vec![
            button_event(egui::PointerButton::Primary, true),
            button_event(egui::PointerButton::Primary, false),
            button_event(egui::PointerButton::Secondary, true),
            button_event(egui::PointerButton::Middle, true),
            egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0.0, 40.0),
                modifiers: egui::Modifiers::NONE,
            },
            egui::Event::Text("search".into()),
        ];
        let mut input = egui::RawInput { events: ordinary.clone(), ..Default::default() };
        input.events.insert(1, button_event(egui::PointerButton::Extra2, true));
        input.events.insert(2, button_event(egui::PointerButton::Extra2, false));
        input.events.push(button_event(egui::PointerButton::Extra1, true));
        input.events.push(button_event(egui::PointerButton::Extra1, false));
        let mut navigations = Vec::new();
        navigation_input(&mut input, |button| navigations.push(button));
        assert_eq!(input.events, ordinary);
        assert_eq!(navigations, [egui::PointerButton::Extra2, egui::PointerButton::Extra1]);
    }

    #[test]
    fn the_gain_of_the_playing_bars_falls_equally_fast_however_often_they_are_drawn() {
        let fallen = |frames: u32, step: f64| {
            let mut test = test_app::TestApp::new(egui::vec2(1440.0, 900.0));
            test.open_songs(4);
            // until what comes to an end by itself no longer draws at full speed
            for _ in 0..60 {
                test.frame(vec![]);
            }
            test.step = step;
            test.app.viz_ref = -40.0;
            for _ in 0..frames {
                assert!(!test.frame(vec![]).repaint.is_zero(), "it is drawn at full speed");
            }
            -40.0 - test.app.viz_ref
        };
        let (often, seldom) = (fallen(20, 0.0165), fallen(10, 0.033));
        assert!((often - 4.0 * 0.33).abs() < 0.01 && (often - seldom).abs() < 0.01, "{often} and {seldom} dB");
        assert!(fallen(1, 0.5) <= 4.0 / 60.0 + 0.01, "it jumps after a pause");
    }

    #[test]
    fn the_app_follows_the_music_without_drawing_more_often() {
        let mut test = test_app::TestApp::new(egui::vec2(1080.0, 720.0));
        test.open_songs(4);
        // until what comes to an end by itself no longer draws at full speed
        for _ in 0..60 {
            test.frame(vec![]);
        }
        let now = crate::audio::epoch().elapsed().as_secs_f64();
        for ago in [0.5, 0.45, 0.4, 0.35, 0.3, 0.25] {
            test.app.eq_shared.add_run(crate::eq::Run { heard_at: now - ago, spectrum: [-20.0; crate::eq::SPEC_BINS] });
        }
        let repaint = test.frame(vec![]).repaint;
        assert!(test.app.pulse.kick(0.25) > 0.3, "{}", test.app.pulse.kick(0.25));
        // as the playing bars ask for it
        assert!(repaint > Duration::from_millis(32), "{repaint:?}");
    }

    #[test]
    fn sizes_read_naturally() {
        assert_eq!(human_bytes(0), "0 B");
        assert_eq!(human_bytes(1500), "2 kB");
        assert_eq!(human_bytes(320_000_000), "320 MB");
        assert_eq!(human_bytes(1_450_000_000), "1.4 GB");
    }

    #[test]
    fn a_song_of_low_quality_is_no_bit_perfect_one() {
        let mut test = test_app::TestApp::new(egui::vec2(1080.0, 2400.0));
        (test.app.settings_open, test.app.settings_tab) = (true, SettingsTab::Playback);
        test.app.cfg.volume = 1.0;
        test.app.cfg.normalize = false;
        let mut wrong = Vec::new();
        for (codec, rate, decoded_rate, out_rate, song, title, text) in [
            (Some("MP4A.40.2"), 44_100, 44_100, 44_100, "AAC · 44.1 kHz · stereo", "Bit-perfect", "Oxytide hands the song on unchanged."),
            (Some("MP4A.40.2"), 44_100, 44_100, 48_000, "AAC · 44.1 kHz · stereo", "Changed by Oxytide", "Converted from 44.1 kHz to 48 kHz."),
            (Some("MP4A.40.5"), 44_100, 22_050, 44_100, "AAC · 44.1 kHz, decoded at 22.1 kHz · stereo", "Changed by Oxytide", "Converted from 22.1 kHz to 44.1 kHz."),
            (Some("MP4A.40.5"), 44_100, 22_050, 48_000, "AAC · 44.1 kHz, decoded at 22.1 kHz · stereo", "Changed by Oxytide", "Converted from 22.1 kHz to 48 kHz."),
            (Some("MP4A.40.29"), 44_100, 22_050, 44_100, "AAC · 44.1 kHz, decoded at 22.1 kHz · stereo", "Changed by Oxytide", "Converted from 22.1 kHz to 44.1 kHz."),
            (None, 44_100, 22_050, 44_100, "44.1 kHz, decoded at 22.1 kHz · stereo", "Changed by Oxytide", "Converted from 22.1 kHz to 44.1 kHz."),
            (Some("MP4A.40.5"), 22_050, 22_050, 44_100, "AAC · 22.1 kHz · stereo", "Changed by Oxytide", "Converted from 22.1 kHz to 44.1 kHz."),
        ] {
            test.app.now_signal = Some(Signal { song: 2, codec: codec.map(str::to_string), rate, channels: 2, bits: None, decoded_rate, loudness: None, out_rate, out_format: "f32".into() });
            test.frame(vec![]);
            let drawn = test.frame(vec![]);
            for text in [song, title, text] {
                if !drawn.contains(text) {
                    wrong.push(format!("{codec:?} of {rate} Hz, decoded at {decoded_rate}, at {out_rate} Hz: no {text:?}"));
                }
            }
        }
        assert!(wrong.is_empty(), "{wrong:#?}");
    }

    #[test]
    fn a_restart_continues_the_song_unless_it_barely_began_or_was_over() {
        assert_eq!(resume_position(95.5, 240), Some(95.5));
        assert_eq!(resume_position(1.0, 240), None, "just start over");
        assert_eq!(resume_position(0.0, 240), None);
        assert_eq!(resume_position(238.0, 240), None, "it was over");
        assert_eq!(resume_position(100.0, 0), None, "no length known");
        assert_eq!(resume_position(f64::NAN, 240), None);
    }

    #[test]
    fn the_search_hint_changes_at_every_start() {
        assert!(SEARCH_HINTS.len() >= 20);
        let unique: std::collections::HashSet<&&str> = SEARCH_HINTS.iter().collect();
        assert_eq!(unique.len(), SEARCH_HINTS.len(), "no duplicates");
        let mut last = usize::MAX;
        for _ in 0..300 {
            let next = next_search_hint(last);
            assert!(next < SEARCH_HINTS.len());
            assert_ne!(next, last);
            last = next;
        }
    }

    #[test]
    fn random_start_stays_in_range_and_varies() {
        assert_eq!(random_below(0), 0);
        assert_eq!(random_below(1), 0);
        let picks: std::collections::HashSet<usize> = (0..200)
            .map(|_| {
                std::thread::sleep(std::time::Duration::from_micros(150));
                random_below(10)
            })
            .collect();
        assert!(picks.iter().all(|&i| i < 10));
        assert!(picks.len() > 3, "{picks:?}");
    }
}

#[cfg(test)]
mod rewind_view_tests {
    use super::*;

    #[test]
    fn dates_and_numbers_read_right() {
        assert_eq!(civil_from_days(0), (1970, 1));
        assert_eq!(civil_from_days(20_436), (2025, 12));
        assert_eq!(civil_from_days(11_016), (2000, 2));
        assert_eq!(group_thousands(0), "0");
        assert_eq!(group_thousands(999), "999");
        assert_eq!(group_thousands(1_234_567), "1,234,567");
    }
}

#[cfg(test)]
mod explicit_tests {
    use eframe::egui::{vec2, Color32, Event, Modifiers, MouseWheelUnit, PointerButton, Rect, Shape, Vec2};

    use super::*;
    use crate::app::pieces::tests::{flood, place, WINDOW};
    use crate::app::test_app::{song, Drawn, TestApp};
    use crate::theme::files::{FLOOD, GLASS};

    fn rated(id: u64, explicit: Option<bool>) -> Track {
        Track { explicit, ..song(id) }
    }

    fn themed(theme: &str, window: Vec2) -> TestApp {
        if theme == FLOOD { flood(window) } else { TestApp::new(window) }
    }

    /// "Morning", open, with these songs.
    fn opened(theme: &str, window: Vec2, tracks: Vec<Track>) -> TestApp {
        let mut test = themed(theme, window);
        test.open_songs(0);
        *test.songs() = tracks;
        test
    }

    fn rest(test: &mut TestApp) -> Drawn {
        for _ in 0..20 {
            test.frame(vec![]);
        }
        test.frame(vec![])
    }

    /// The small squares with an "E" in them.
    fn marks(drawn: &Drawn) -> Vec<Rect> {
        fn squares(shape: &Shape, clip: Rect, found: &mut Vec<Rect>) {
            match shape {
                Shape::Vec(shapes) => shapes.iter().for_each(|shape| squares(shape, clip, found)),
                Shape::Rect(shape) if (shape.rect.width() - shape.rect.height()).abs() < 0.1 && shape.rect.width() < 20.0 && clip.contains(shape.rect.center()) => found.push(shape.rect),
                _ => {}
            }
        }
        let mut found = Vec::new();
        drawn.shapes.iter().for_each(|clipped| squares(&clipped.shape, clipped.clip_rect, &mut found));
        let letters = drawn.texts("E");
        found.retain(|square| letters.iter().any(|letter| square.contains(letter.center())));
        found
    }

    #[track_caller]
    fn colour(drawn: &Drawn, text: &str) -> Color32 {
        fn find(shape: &Shape, text: &str) -> Option<Color32> {
            match shape {
                Shape::Vec(shapes) => shapes.iter().find_map(|shape| find(shape, text)),
                Shape::Text(shape) if shape.galley.text() == text => Some(shape.galley.job.sections[0].format.color),
                _ => None,
            }
        }
        drawn.shapes.iter().find_map(|clipped| find(&clipped.shape, text)).unwrap_or_else(|| panic!("no {text}"))
    }

    /// What can be clicked in the window, with its place.
    fn clickable(test: &TestApp) -> Vec<(egui::Id, Rect)> {
        test.ctx.viewport(|view| view.prev_pass.widgets.layers().flat_map(|(_, all)| all).filter(|widget| widget.sense.senses_click()).map(|widget| (widget.id, widget.rect)).collect())
    }

    fn wheel(test: &mut TestApp, at: egui::Pos2, by: f32) {
        test.frame(vec![Event::PointerMoved(at)]);
        test.frame(vec![Event::MouseWheel { unit: MouseWheelUnit::Point, delta: vec2(0.0, -by), modifiers: Modifiers::NONE }]);
    }

    #[test]
    fn explicit_songs_have_a_mark() {
        for theme in [GLASS, FLOOD] {
            for page in ["list", "search", "artist"] {
                let what = format!("{theme}, {page}");
                let songs = vec![rated(1, Some(true)), rated(3, Some(false)), rated(4, None)];
                let mut test = opened(theme, WINDOW, songs.clone());
                // neither the player nor the queue shows it
                test.app.current = Some(rated(2, Some(true)));
                test.app.queue = vec![rated(2, Some(true)); 3];
                test.app.queue_open = theme == GLASS;
                match page {
                    "search" => {
                        test.app.go_search();
                        test.app.results = Some(crate::model::SearchResults { tracks: songs, ..Default::default() });
                    }
                    "artist" => {
                        test.app.view = View::Artist;
                        test.app.current_artist = Some(9);
                        test.app.artist_pages.insert(9, ArtistPage { top_tracks: songs, done: true, ..Default::default() }, 1);
                    }
                    _ => {}
                }
                let drawn = rest(&mut test);
                let found = marks(&drawn);
                assert_eq!(found.len(), 1, "{what}: {found:?}");
                let (mark, title) = (found[0], drawn.texts("Song 1")[0]);
                assert!(mark.left() >= title.right() && title.y_range().contains(mark.center().y), "{what}: {mark:?} by {title:?}");
                let letter = drawn.texts("E")[0];
                assert!((letter.center() - mark.center()).length() < 0.75, "{what}: {letter:?} in {mark:?}");
                assert_eq!(colour(&drawn, "E"), colour(&drawn, "Artist 1"), "{what}");

                assert!(drawn.texts("Explicit").is_empty(), "{what}");
                test.frame(vec![Event::PointerMoved(mark.center())]);
                assert_eq!(rest(&mut test).texts("Explicit").len(), 1, "{what}");
            }
        }
    }

    #[test]
    fn a_long_title_is_cut_before_the_mark() {
        let title = "A rather long title ".repeat(12);
        for window in [vec2(480.0, 300.0), vec2(760.0, 440.0), WINDOW] {
            for theme in [GLASS, FLOOD] {
                for artist in ["Artist 1".to_string(), "Artist with a long name ".repeat(8)] {
                    let what = format!("{theme} at {window}, {} letters of artist", artist.len());
                    // one without a mark above, to compare with
                    let tracks = [(3, None), (1, Some(true))].map(|(id, is)| {
                        let mut track = Track { title: title.clone(), ..rated(id, is) };
                        track.artist.as_mut().unwrap().name.clone_from(&artist);
                        track
                    });
                    let mut test = opened(theme, window, tracks.into());
                    test.app.liked_ids.insert(1);
                    // room to scroll the row into a low window
                    test.songs().extend((4..20).map(song));
                    let mut drawn = rest(&mut test);
                    for _ in 0..20 {
                        let page = place(&test, "content");
                        // all of its row, not the upper half only
                        if marks(&drawn).first().is_some_and(|mark| mark.center().y < page.bottom() - 30.0) {
                            break;
                        }
                        wheel(&mut test, page.center(), 30.0);
                        drawn = rest(&mut test);
                    }
                    // else the tooltip of the title under it is found too
                    test.frame(vec![Event::PointerGone]);
                    drawn = rest(&mut test);
                    let found = marks(&drawn);
                    assert_eq!(found.len(), 1, "{what}: {found:?}");
                    let mark = found[0];
                    let row = clickable(&test).into_iter().map(|(_, rect)| rect).find(|rect| [46.0, 54.0].contains(&rect.height()) && rect.contains(mark.center()));
                    let row = row.unwrap_or_else(|| panic!("{what}: no row around {mark:?}"));
                    assert!(row.contains_rect(mark), "{what}: {mark:?} in {row:?}");
                    let [unmarked, title] = drawn.texts(&title)[..] else { panic!("{what}: not both titles") };
                    assert!(title.right() <= mark.left(), "{what}: {title:?} before {mark:?}");
                    // a title is cut at a letter, so it may end that much before its room does
                    assert!(mark.right() <= unmarked.right() + 10.0, "{what}: {mark:?} takes more than the room of {unmarked:?}");
                    for artist in drawn.texts(&artist) {
                        assert!(!mark.intersects(artist), "{what}: {mark:?} on {artist:?}");
                    }
                    let heart = drawn.texts(icons::HEART).into_iter().find(|heart| row.contains(heart.center())).unwrap_or_else(|| panic!("{what}: no heart"));
                    assert!(mark.right() < heart.left(), "{what}: {mark:?} before {heart:?}");
                }
            }
        }
    }

    #[test]
    fn a_click_on_the_mark_is_one_on_the_row() {
        for theme in [GLASS, FLOOD] {
            for button in [PointerButton::Primary, PointerButton::Secondary] {
                let mut test = opened(theme, WINDOW, vec![rated(1, Some(true)), rated(3, None)]);
                let found = marks(&rest(&mut test));
                assert_eq!(found.len(), 1, "{theme}: {found:?}");
                test.frame(vec![Event::PointerMoved(found[0].center())]);
                // the heart of a song that is not liked shows while its row is pointed at
                let drawn = rest(&mut test);
                assert!(drawn.texts(icons::HEART).iter().any(|heart| (heart.center().y - found[0].center().y).abs() < 20.0), "{theme}: the row is not pointed at");
                test.press(found[0].center(), button);
                let drawn = rest(&mut test);
                if button == PointerButton::Primary {
                    assert_eq!((test.app.queue[test.app.queue_index].id, test.app.playing_from.as_deref()), (1, Some("Morning")), "{theme}");
                } else {
                    assert!(drawn.contains("Go to album"), "{theme}: no menu");
                }
            }
        }
    }

    #[test]
    fn rows_keep_their_ids_with_the_mark() {
        for theme in [GLASS, FLOOD] {
            let [with, without] = [true, false].map(|is| {
                let mut test = opened(theme, WINDOW, (1..=4).map(|id| rated(id, Some(is))).collect());
                assert_eq!(marks(&rest(&mut test)).len(), if is { 4 } else { 0 }, "{theme}");
                let page = place(&test, "content");
                let mut ids: Vec<egui::Id> = clickable(&test).into_iter().filter(|(_, rect)| page.contains(rect.center())).map(|(id, _)| id).collect();
                ids.sort_by_key(|id| id.value());
                ids
            });
            assert_eq!(with, without, "{theme}");

            let mut test = opened(theme, WINDOW, (1..=100).map(|id| rated(id, Some(id % 2 == 1))).collect());
            let title = rest(&mut test).texts("Song 5")[0];
            test.press(title.center(), PointerButton::Secondary);
            assert!(rest(&mut test).contains("Go to album"), "{theme}");
            let page = place(&test, "content");
            wheel(&mut test, egui::pos2(page.right() - 30.0, page.center().y), 120.0);
            let drawn = rest(&mut test);
            assert!(drawn.texts("Song 5").first().is_none_or(|now| now.top() < title.top() - 60.0), "{theme}: the page did not scroll");
            assert!(!marks(&drawn).is_empty() && drawn.contains("Go to album"), "{theme}: the menu is gone");
        }
    }
}
