//! Background network worker. Owns the TIDAL client and runs it on a tokio
//! runtime, communicating with the UI thread over channels.

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::future::Future;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::runtime::Runtime;
use tokio::sync::mpsc::{self as tmpsc, Receiver as CmdReceiver, Sender as CmdSender};
use tokio::sync::{watch, Semaphore};

use crate::link::{self, Kind, Link, Service};
use crate::model::{Album, Brake, ImportTrack, ArtistPage, CreditGroup, Entry, ItemId, LikedStamp, Lyrics, Playlist, PutBack, Saved, SavedKind, SearchResults, Song, StreamInfo, Track};
use crate::streaming_right::StreamingRight;
use crate::tidal::{Added, Listing, Poll, TidalClient, Tokens};

pub enum Cmd {
    /// Begin the device-code login flow.
    Login,
    /// Forget the sign-in (also in requests still under way).
    Logout,
    /// The best stream quality to ask for (`HI_RES_LOSSLESS`, `LOSSLESS`, `HIGH`, `LOW`).
    SetQuality(String),
    /// Load the signed-in user, their name and playlists.
    LoadUser,
    LoadPlaylist {
        uuid: String,
    },
    SetLiked {
        track_id: u64,
        liked: bool,
    },
    /// Save a playlist of somebody else, a mix or an album to the library, or take it out.
    SetSaved {
        entry: Box<Saved>,
        is_saved: bool,
    },
    /// What the cache has of one that is saved takes over this name and picture.
    KeepSaved { entry: Box<Saved> },
    /// Songs go to the end of an own playlist, without those that are in it already.
    AddToPlaylist {
        uuid: String,
        title: String,
        songs: Vec<Song>,
    },
    /// Keep a list, to show and play it next time without asking.
    CacheList { uuid: String, tracks: Arc<Vec<Track>> },
    /// A removal made here: the kept list loses the entries.
    UncacheSongs { uuid: String, entries: Vec<Entry> },
    /// Take songs out of an own playlist. `order`, here and below: `app::order_of` the open page before it shows the
    /// change, so that TIDAL's list need not be read for it.
    RemoveFromPlaylist {
        uuid: String,
        title: String,
        entries: Vec<Entry>,
        order: Vec<ItemId>,
    },
    /// Move songs of an own playlist, in this order, before another one that is none of them (`None`: to the end).
    MoveInPlaylist {
        uuid: String,
        title: String,
        entries: Vec<Entry>,
        before: Option<Entry>,
        order: Vec<ItemId>,
    },
    /// Undo a removal. The first run is the one nearest to the top.
    PutBack {
        uuid: String,
        title: String,
        runs: Vec<PutBack>,
        order: Vec<ItemId>,
    },
    /// Change title, description and (optionally) the cover image of an own playlist.
    EditPlaylist {
        uuid: String,
        title: String,
        description: String,
        cover: Option<std::path::PathBuf>,
        /// Go back to the generated cover.
        remove_cover: bool,
    },
    DeletePlaylist {
        uuid: String,
    },
    CreatePlaylist {
        title: String,
    },
    /// Load personal mixes and editorial playlists.
    LoadHome,
    /// Tracks similar to this one, for autoplay.
    Radio {
        track_id: u64,
    },
    /// Load the liked-songs list (delivered as `PlaylistTracks` with uuid `liked`).
    LoadFavorites,
    /// Load the liked songs only if they are no longer as `known`; `songs` are those of that time.
    CheckLiked {
        known: Option<LikedStamp>,
        songs: Arc<Vec<Track>>,
        brake: Brake,
    },
    /// The list of the user's playlists, to see whether one has changed.
    CheckPlaylists,
    /// What is saved to the library besides songs.
    CheckSaved,
    /// `LoadPlaylist` that nobody waits for: a failure is not told.
    RefreshPlaylist {
        uuid: String,
    },
    Search(String),
    ResolveTrack {
        track_id: u64,
        /// For the next track (preloading), not for immediate playback.
        preload: bool,
        /// Comes back with a refusal: a song can be asked for again before the first answer.
        request: u64,
        /// The user has started it, and it does not just follow or load again.
        by_hand: bool,
    },
    /// The user has started music here: this takes the right to stream (see `streaming_right`).
    Claim,
    /// What the user has started plays no longer: a claim that has not gone out yet is not to.
    DropClaim,
    /// Whether there is a connection, as far as the app can tell.
    Online(bool),
    /// Look up the smallest stream of a song, to measure its loudness.
    ResolveEnvelope {
        track_id: u64,
    },
    /// Look up the stream of a song that a preview needs. As for a next song, this claims nothing.
    ResolveAudition {
        track_id: u64,
    },
    Image(String),
    /// The pointer rests on a song: fetch its stream address and open a connection to where its
    /// bytes come from, so a click starts it at once.
    Prepare {
        track_id: u64,
    },
    /// TIDAL's listening activity of a year (`None`: the newest).
    LoadRewind {
        year: Option<i32>,
    },
    /// Look up the stream of a song to save, in `quality` or below.
    ResolveDownload {
        track_id: u64,
        quality: String,
    },
    /// Load an artist page (top tracks and releases).
    LoadArtist {
        id: u64,
    },
    /// Read a public Spotify playlist and start matching it on TIDAL.
    ImportSpotify {
        id: String,
        job: u64,
    },
    /// Internal: match track `index` of an import, then queue the next one.
    ImportStep {
        job: u64,
        tracks: Arc<Vec<ImportTrack>>,
        index: usize,
    },
    /// Create a TIDAL playlist from the chosen tracks.
    ImportCreate {
        title: String,
        songs: Vec<Song>,
    },
    /// What kind of release an album is (single, EP, album), for Discord.
    AlbumInfo {
        id: u64,
    },
    /// The picture of an artist, for Discord.
    ArtistPicture {
        id: u64,
    },
    /// Lyrics and credits for the full-screen player.
    LoadTrackInfo {
        track_id: u64,
    },
    /// Ask LRCLIB for the lyrics of a song. A newer song takes the place of one that still waits, and that
    /// one gets no answer.
    WordLyrics {
        track_id: u64,
        ask: crate::lrclib::Ask,
    },
    /// Give up the song LRCLIB is being asked about and the one that waits. Neither gets an answer.
    WithdrawWordLyrics,
    /// Create a linkhop share link for a TIDAL URL and hand it back as `Ev::Copy`.
    Share {
        url: String,
        /// linkhop service id (`spotify`, `youtube_music`); empty for the page with all services.
        target: String,
    },
    /// Resolve a Spotify/TIDAL link to something we can open.
    OpenLink {
        link: Link,
        /// Show the result in the search view instead of opening/playing it.
        show: bool,
    },
}

/// What an external link points at, resolved on TIDAL.
pub enum Opened {
    Track(Box<Track>),
    Album(Box<Album>),
    Artist(Box<crate::model::Artist>),
    Playlist(Box<Playlist>),
}

/// What a stream was asked for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Purpose {
    Song { request: u64 },
    Preload,
    Prepare,
    Waveform,
    Download,
}

pub enum Ev {
    /// Another device of the account has taken the right to stream.
    PlaysElsewhere {
        device: Option<String>,
    },
    /// TIDAL gives no stream because another device plays. This says nothing about the song.
    NoRight {
        track_id: u64,
        purpose: Purpose,
    },
    DeviceCode {
        user_code: String,
        uri: String,
        uri_complete: Option<String>,
    },
    /// The tokens of a finished sign-in.
    SignedIn(Tokens),
    /// Those of the user who is signed in, renewed.
    Tokens(Tokens),
    LoggedIn {
        user_id: u64,
        user_name: String,
        picture: Option<String>,
        country_code: String,
    },
    /// `asked`, here and below: the number of the command that asked for this. Changes of the account and
    /// requests for lists are numbered in the order they are sent.
    Playlists(Vec<Playlist>, u64),
    /// What is saved to the library, by kind. One that is missing could not be read, or was not asked for.
    Saved(Vec<(SavedKind, Vec<Saved>)>, u64),
    /// As `LikedUnknown`, for what is saved.
    SavedUnknown,
    PlaylistTracks {
        uuid: String,
        tracks: Vec<Track>,
        /// With the liked songs.
        stamp: Option<LikedStamp>,
        /// Every song of the list is in `tracks`, as far as it can be shown: what is not may go.
        whole: bool,
        /// Songs that TIDAL does not list although they are in the playlist after the changes made here. Then `whole`
        /// is false.
        missing: Vec<ItemId>,
        asked: u64,
    },
    LikedUnchanged(u64),
    /// The numbers of the liked songs have changed, but the list has not.
    LikedNothingNew { stamp: LikedStamp, asked: u64 },
    /// What TIDAL has of the hearts is not known: a change failed, and reading them back did too.
    LikedUnknown,
    /// `liked` is what was asked for, `number` that of the command.
    LikeFailed { track_id: u64, liked: bool, number: u64 },
    /// TIDAL has taken a removal made here. It does not say if some of the entries were gone already. `number`,
    /// here and below: that of the command.
    Removed { uuid: String, title: String, entries: Vec<Entry>, number: u64 },
    /// TIDAL has moved songs in a playlist.
    Moved { title: String, number: u64 },
    /// Songs were put back into a playlist, and TIDAL has given them new ids: each old one with its new one. It takes a
    /// removal by an old id without a word and does nothing.
    PutBack { uuid: String, ids: Vec<(ItemId, ItemId)> },
    /// So long after the last change made here, TIDAL's list of a playlist counts as it is again, also where it looks
    /// like an old one.
    Settled { uuid: String },
    /// TIDAL has deleted the playlist.
    Deleted { uuid: String },
    /// A new playlist has its songs, or as many as TIDAL took.
    PlaylistsChanged,
    /// A `CheckLiked`, `CheckPlaylists`, `CheckSaved` or `RefreshPlaylist` had no answer; `what` is `liked`,
    /// `playlists`, `saved` or the playlist. What did come of `CheckSaved` follows as `Saved`.
    CheckFailed {
        what: String,
        is_refused: bool,
    },
    /// The songs of this list could not be loaded.
    TracksFailed {
        uuid: String,
        message: String,
    },
    Home(Vec<(String, Vec<Playlist>)>),
    HomeFailed,
    /// A short success message for the UI toast.
    Info(String),
    Radio {
        track_id: u64,
        tracks: Vec<Track>,
    },
    /// Results for `query` (searches run side by side: only the latest query's count).
    Search {
        query: String,
        results: SearchResults,
    },
    /// The sign-in was refused and could not be renewed: sign in again.
    SessionExpired,
    Stream {
        track_id: u64,
        info: StreamInfo,
        preload: bool,
    },
    EnvelopeStream {
        track_id: u64,
        info: StreamInfo,
    },
    /// `is_refused`: TIDAL wants no more of these requests for now. `is_lost`: no answer came, or a part of
    /// one, which says nothing about the song.
    EnvelopeFailed {
        track_id: u64,
        is_refused: bool,
        is_lost: bool,
    },
    AuditionStream {
        track_id: u64,
        info: StreamInfo,
    },
    AuditionFailed {
        track_id: u64,
        message: String,
        is_elsewhere: bool,
    },
    /// The stream of the track to play right now could not be fetched.
    StreamFailed {
        track_id: u64,
        message: String,
        /// For lack of a connection.
        is_lost: bool,
    },
    Image {
        url: String,
        width: usize,
        height: usize,
        rgba: Vec<u8>,
    },
    Artist(Box<ArtistPage>),
    ImportStart {
        job: u64,
        name: String,
        cover: Option<String>,
        tracks: Vec<ImportTrack>,
    },
    ImportMatch {
        job: u64,
        index: usize,
        track: Option<Box<Track>>,
        sure: bool,
    },
    Lyrics {
        track_id: u64,
        /// `None`: the request failed.
        lyrics: Option<Lyrics>,
    },
    WordLyrics {
        track_id: u64,
        answer: crate::lrclib::Answer,
    },
    Credits {
        track_id: u64,
        /// `None`: the request failed.
        groups: Option<Vec<CreditGroup>>,
    },
    /// What an album is (single, EP, album), when it came out and how many tracks it has;
    /// `None` if it could not be found out.
    /// An artist's picture (`None`: there is none, or it could not be loaded).
    ArtistPicture {
        id: u64,
        picture: Option<String>,
    },
    /// The next song could not be looked up for preloading.
    PreloadFailed {
        track_id: u64,
    },
    AlbumMeta {
        id: u64,
        meta: Option<crate::presence::AlbumMeta>,
    },
    /// Text for the clipboard.
    Copy(String),
    Open(Opened, bool),
    /// A link (e.g. a short link) turned out to be a Spotify playlist: import it.
    SpotifyPlaylist(String),
    Error(String),
    /// A request failed for lack of a connection.
    Offline,
    Rewind(Box<crate::model::Rewind>),
    /// The listening activity could not be loaded.
    RewindFailed(String),
    /// The stream of a song to save (or why there is none).
    DownloadStream {
        track_id: u64,
        info: Result<StreamInfo, String>,
    },
}

/// Commands waiting for the network worker at most; more means it is stuck, and the UI must not
/// pile up work behind it.
const QUEUED_COMMANDS: usize = 512;
/// Reads (stream addresses, pages, search) and cover downloads running at the same time.
const PARALLEL_READS: usize = 8;
const PARALLEL_IMAGES: usize = 6;

pub struct Net {
    tx: CmdSender<Cmd>,
    /// What is asked of LRCLIB does not go through `tx`: there it would wait behind TIDAL's edits.
    /// `None` where only the queue is read.
    word_lyrics: Option<watch::Sender<Wanted>>,
    rx: Receiver<Ev>,
    prepared: Prepared,
    numbered: AtomicU64,
    /// The number of the last sign-out: the worker drops what was asked for before it.
    signed_out: Arc<AtomicU64>,
    /// `None` where nobody makes changes.
    waiting: Option<Waiting>,
    rt: Runtime,
}

/// The changes of the account that are asked for and not made yet.
#[derive(Default)]
struct Waits {
    count: usize,
    is_closing: bool,
}

type Waiting = Arc<watch::Sender<Waits>>;

/// One of them. It waits until this is dropped.
struct Wait(Waiting);

impl Drop for Wait {
    fn drop(&mut self) {
        self.0.send_modify(|waits| waits.count = waits.count.saturating_sub(1));
    }
}

impl Cmd {
    /// Loads or checks a list.
    fn is_list(&self) -> bool {
        matches!(self, Self::LoadFavorites | Self::LoadPlaylist { .. } | Self::RefreshPlaylist { .. } | Self::CheckLiked { .. } | Self::CheckPlaylists | Self::CheckSaved)
    }

    /// App and worker count these alike, so that an answer says what had been sent when it was
    /// asked for.
    pub fn is_numbered(&self) -> bool {
        // (what is kept in the cache is numbered to be held against the last sign-out)
        self.is_change() || self.is_list() || matches!(self, Self::CacheList { .. } | Self::UncacheSongs { .. } | Self::KeepSaved { .. } | Self::Logout)
    }

    /// Changes something in the account: answers asked for before it may no longer hold, and the app waits for it
    /// before it ends.
    fn is_change(&self) -> bool {
        self.changed_playlist().is_some() || matches!(self, Self::SetLiked { .. } | Self::SetSaved { .. } | Self::CreatePlaylist { .. } | Self::ImportCreate { .. })
    }

    /// The playlist that this changes, unless it makes a new one.
    pub fn changed_playlist(&self) -> Option<&str> {
        match self {
            Self::AddToPlaylist { uuid, .. }
            | Self::RemoveFromPlaylist { uuid, .. }
            | Self::MoveInPlaylist { uuid, .. }
            | Self::PutBack { uuid, .. }
            | Self::EditPlaylist { uuid, .. }
            | Self::DeletePlaylist { uuid } => Some(uuid),
            _ => None,
        }
    }

    /// Loads or checks what this change of a playlist changes.
    fn shows(&self, change: &Unmade) -> bool {
        match self {
            Self::CheckPlaylists => true,
            Self::LoadPlaylist { uuid } | Self::RefreshPlaylist { uuid } => change.uuid.as_ref() == Some(uuid),
            _ => false,
        }
    }
}

impl Net {
    #[allow(clippy::needless_pass_by_value, reason = "the worker is handed its sign-in")]
    pub fn spawn(country_code: String, tokens: Tokens) -> anyhow::Result<Self> {
        let (ev_tx, ev_rx) = mpsc::channel::<Ev>();

        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()?;

        let mut client = TidalClient::new(country_code)?;
        client.set_tokens(&tokens);

        // a refreshed sign-in is saved at once, whichever request needed it
        let sink = ev_tx.clone();
        client.on_tokens(Arc::new(move |tokens| {
            let _ = sink.send(Ev::Tokens(tokens));
        }));

        rt.spawn_blocking(|| {
            prune_cover_cache();
            crate::cache::prune();
        });
        #[cfg(debug_assertions)]
        if crate::demo::enabled() {
            let (tx, commands) = tmpsc::channel(QUEUED_COMMANDS);
            rt.spawn(crate::demo::worker(commands, ev_tx));
            return Ok(Self { tx, word_lyrics: None, rx: ev_rx, prepared: Prepared::default(), numbered: Default::default(), signed_out: Default::default(), waiting: None, rt });
        }
        Ok(Self::with_clients(rt, client, crate::lrclib::Client::new()?, ev_tx, ev_rx))
    }

    fn with_clients(rt: Runtime, tidal: TidalClient, lrclib: crate::lrclib::Client, ev: Sender<Ev>, rx: Receiver<Ev>) -> Self {
        let (tx, commands) = tmpsc::channel(QUEUED_COMMANDS);
        let prepared = Prepared::default();
        let (wanted, receiver) = watch::channel(Wanted::default());
        rt.spawn(word_lyrics(lrclib, receiver, ev.clone()));
        let signed_out = Arc::<AtomicU64>::default();
        let waiting = Waiting::default();
        rt.spawn(worker(tidal, commands, tx.clone(), ev, prepared.clone(), signed_out.clone(), waiting.clone()));
        Self { tx, word_lyrics: Some(wanted), rx, prepared, numbered: Default::default(), signed_out, waiting: Some(waiting), rt }
    }

    /// The next request for the stream of this song gets a new address.
    pub fn forget_stream(&self, track_id: u64) {
        self.prepared.lock().remove(&track_id);
    }

    #[cfg(test)]
    pub fn know_stream(&self, track_id: u64) {
        self.prepared.put(track_id, StreamInfo::default());
    }

    #[cfg(test)]
    pub fn knows_stream(&self, track_id: u64) -> bool {
        self.prepared.get(track_id).is_some()
    }

    /// What was asked for comes out of the receiver, and only the sender answers.
    #[cfg(test)]
    pub fn silent() -> (Self, CmdReceiver<Cmd>, Sender<Ev>) {
        let (tx, commands) = tmpsc::channel(QUEUED_COMMANDS);
        let (events, rx) = mpsc::channel();
        let rt = tokio::runtime::Builder::new_current_thread().build().unwrap();
        (Self { tx, word_lyrics: None, rx, prepared: Prepared::default(), numbered: Default::default(), signed_out: Default::default(), waiting: None, rt }, commands, events)
    }

    /// Answers whether the request was taken. If not, no event will ever come of it.
    pub fn send(&self, cmd: Cmd) -> bool {
        let cmd = match (&self.word_lyrics, cmd) {
            (Some(wanted), Cmd::WordLyrics { track_id, ask }) => {
                wanted.send_modify(|wanted| wanted.song = Some((track_id, ask)));
                return !wanted.is_closed();
            }
            (Some(wanted), Cmd::WithdrawWordLyrics) => {
                wanted.send_modify(|wanted| {
                    wanted.song = None;
                    wanted.withdrawals += 1;
                });
                return true;
            }
            (_, cmd) => cmd,
        };
        let (is_numbered, is_logout) = (cmd.is_numbered(), matches!(cmd, Cmd::Logout));
        let waiting = self.waiting.as_ref().filter(|_| cmd.is_change());
        if let Some(waiting) = waiting {
            waiting.send_modify(|waits| waits.count += 1);
        }
        let sent = self.tx.try_send(cmd);
        if let Some(waiting) = waiting.filter(|_| sent.is_err()) {
            drop(Wait(waiting.clone()));
        }
        if let Err(e) = &sent {
            log::warn!("network worker busy, request dropped: {}", match e {
                tmpsc::error::TrySendError::Full(_) => "queue full",
                tmpsc::error::TrySendError::Closed(_) => "worker gone",
            });
        } else if is_numbered {
            let number = self.numbered.fetch_add(1, Ordering::Relaxed) + 1;
            if is_logout {
                self.signed_out.fetch_max(number, Ordering::Relaxed);
            }
        }
        sent.is_ok()
    }

    /// The number of the last command sent that has one.
    pub fn sent(&self) -> u64 {
        self.numbered.load(Ordering::Relaxed)
    }

    pub fn has_changes(&self) -> bool {
        self.waiting.as_ref().is_some_and(|waiting| waiting.borrow().count > 0)
    }

    /// The app ends: waits once until TIDAL has the changes of the account. Lists are no longer read after them.
    pub fn finish_changes(&self, at_most: Duration) {
        let Some(waiting) = self.waiting.as_ref().filter(|_| self.has_changes()) else { return };
        if waiting.borrow().is_closing {
            return;
        }
        waiting.send_modify(|waits| waits.is_closing = true);
        let mut waits = waiting.subscribe();
        let made = self.rt.block_on(async { tokio::time::timeout(at_most, waits.wait_for(|waits| waits.count == 0)).await.is_ok() });
        if !made {
            log::warn!("the app ends before TIDAL has all changes");
        }
    }

    pub fn try_recv(&self) -> Option<Ev> {
        self.rx.try_recv().ok()
    }
}

async fn worker(
    mut client: TidalClient,
    mut rx: CmdReceiver<Cmd>,
    tx: CmdSender<Cmd>,
    ev: Sender<Ev>,
    prepared: Prepared,
    signed_out: Arc<AtomicU64>,
    waiting: Waiting,
) {
    let mut import_job = 0u64;
    let mut number = 0u64;
    let mut waits = waiting.subscribe();
    let reads = Arc::new(Semaphore::new(PARALLEL_READS));
    let images = Arc::new(Semaphore::new(PARALLEL_IMAGES));
    let right = StreamingRight::spawn(client.clone(), ev.clone());
    let (line, changes) = tmpsc::unbounded_channel();
    let unmade = Arc::<watch::Sender<Vec<Unmade>>>::default();
    tokio::spawn(playlist_line(changes, ev.clone(), unmade.clone(), signed_out.clone(), waiting.clone()));
    // the worker is the only reader of its queue: it must never wait for room in it
    let requeue = |cmd: Cmd| {
        let tx = tx.clone();
        tokio::spawn(async move {
            let _ = tx.send(cmd).await;
        });
    };
    while let Some(cmd) = rx.recv().await {
        number += u64::from(cmd.is_numbered());
        let wait = cmd.is_change().then(|| Wait(waiting.clone()));
        // Reads that only fetch something run side by side on a copy of the client (it shares
        // the sign-in), so starting a song never waits for a slow artist page or an import.
        // Edits stay in this loop, one after the other, in the order they were made. Those of
        // playlists have a line of their own, and `ImportCreate` is not waited for at all.
        let cmd = match cmd {
            // covers: from disk at once, downloads a few at a time; never behind other commands
            Cmd::Image(url) => {
                tokio::spawn(fetch_image(client.http(), url, ev.clone(), images.clone()));
                continue;
            }
            // takes no turn from the reads: a song to play may be waiting for one
            Cmd::ResolveEnvelope { .. } => {
                let (client, ev, prepared, right, signed_out) = (client.clone(), ev.clone(), prepared.clone(), right.clone(), signed_out.clone());
                tokio::spawn(async move { read_only(client, cmd, ev, &prepared, &right, number, &signed_out).await });
                continue;
            }
            _ if cmd.changed_playlist().is_some() || matches!(cmd, Cmd::CreatePlaylist { .. }) => {
                let uuid = cmd.changed_playlist().map(str::to_string);
                unmade.send_modify(|unmade| unmade.push(Unmade { number, uuid }));
                if line.send((number, client.clone(), cmd, wait)).is_err() {
                    is_over(&unmade, number);
                    let _ = ev.send(Ev::Error(BROKEN_CHANGE.into()));
                }
                continue;
            }
            _ if cmd.is_list() => {
                let (client, ev, reads, signed_out) = (client.clone(), ev.clone(), reads.clone(), signed_out.clone());
                let mut unmade = unmade.subscribe();
                tokio::spawn(async move {
                    // The app takes the answer for one that has every change sent before it, so it waits for those
                    // that are still in the line.
                    let _ = unmade.wait_for(|unmade| !unmade.iter().any(|change| change.number < number && cmd.shows(change))).await;
                    let Ok(_turn) = reads.acquire_owned().await else { return };
                    read_list(client, cmd, ev, number, &signed_out).await;
                });
                continue;
            }
            Cmd::ResolveTrack { .. }
            | Cmd::ResolveAudition { .. }
            | Cmd::ResolveDownload { .. }
            | Cmd::LoadRewind { .. }
            | Cmd::LoadTrackInfo { .. }
            | Cmd::LoadArtist { .. }
            | Cmd::Radio { .. }
            | Cmd::AlbumInfo { .. }
            | Cmd::ArtistPicture { .. }
            | Cmd::OpenLink { .. }
            | Cmd::Prepare { .. }
            | Cmd::LoadHome
            | Cmd::Search(_) => {
                let (client, ev, reads, prepared, right, signed_out) = (client.clone(), ev.clone(), reads.clone(), prepared.clone(), right.clone(), signed_out.clone());
                tokio::spawn(async move {
                    let Ok(_turn) = reads.acquire_owned().await else { return };
                    read_only(client, cmd, ev, &prepared, &right, number, &signed_out).await;
                });
                continue;
            }
            other => other,
        };
        match cmd {
            Cmd::Login => login(&mut client, &ev, number, &signed_out).await,
            Cmd::Logout => {
                signed_out.fetch_max(number, Ordering::Relaxed);
                right.end();
                // (the app gives no import this number)
                import_job = u64::MAX;
                client.clear_tokens();
                // the app has cleared it already; a write that was under way then has ended by now
                crate::cache::clear();
            }
            // here, one after the other: a list is written in the order the app took it in
            Cmd::CacheList { uuid, tracks } => {
                if number >= signed_out.load(Ordering::Relaxed) {
                    crate::cache::write(&format!("tracks-{uuid}"), &*tracks);
                }
            }
            Cmd::UncacheSongs { uuid, entries } => {
                let name = format!("tracks-{uuid}");
                if number >= signed_out.load(Ordering::Relaxed) {
                    if let Some(mut tracks) = crate::cache::read::<Vec<Track>>(&name) {
                        crate::download::drop_entries(&mut tracks, &entries);
                        crate::cache::write(&name, &tracks);
                    }
                }
            }
            // here, behind the changes sent before it: one of them may just have put it there
            Cmd::KeepSaved { entry } if number >= signed_out.load(Ordering::Relaxed) => {
                let name = SavedKind::of(&entry.list.uuid).cache_name();
                let mut kept: Vec<Saved> = crate::cache::read(name).unwrap_or_default();
                if let Some(old) = kept.iter_mut().find(|old| old.list.uuid == entry.list.uuid) {
                    old.list = entry.list;
                    crate::cache::write(name, &kept);
                }
            }
            Cmd::KeepSaved { .. } => {}
            Cmd::Claim => right.claim(),
            Cmd::DropClaim => right.drop_claim(),
            Cmd::Online(is_online) => right.set_online(is_online),
            Cmd::SetQuality(quality) => {
                client.set_max_quality(&quality);
                prepared.clear();
            }
            Cmd::LoadUser => load_user(&mut client, &ev, number, &signed_out).await,
            Cmd::ResolveTrack { .. }
            | Cmd::ResolveEnvelope { .. }
            | Cmd::ResolveAudition { .. }
            | Cmd::ResolveDownload { .. }
            | Cmd::LoadRewind { .. }
            | Cmd::LoadTrackInfo { .. }
            | Cmd::LoadPlaylist { .. }
            | Cmd::LoadArtist { .. }
            | Cmd::Radio { .. }
            | Cmd::AlbumInfo { .. }
            | Cmd::ArtistPicture { .. }
            | Cmd::OpenLink { .. }
            | Cmd::Prepare { .. }
            | Cmd::LoadHome
            | Cmd::LoadFavorites
            | Cmd::CheckLiked { .. }
            | Cmd::CheckPlaylists
            | Cmd::CheckSaved
            | Cmd::RefreshPlaylist { .. }
            | Cmd::Image(_)
            | Cmd::AddToPlaylist { .. }
            | Cmd::RemoveFromPlaylist { .. }
            | Cmd::MoveInPlaylist { .. }
            | Cmd::PutBack { .. }
            | Cmd::EditPlaylist { .. }
            | Cmd::DeletePlaylist { .. }
            | Cmd::CreatePlaylist { .. }
            // answered on their own task above
            | Cmd::Search(_) => {}
            Cmd::WordLyrics { .. } | Cmd::WithdrawWordLyrics => log::error!("a command for LRCLIB came to TIDAL's worker"),
            Cmd::SetLiked { track_id, liked } => {
                let result = client.set_liked(track_id, liked).await;
                if result.is_ok() && !liked {
                    let entries = vec![Entry { track_id, item_id: None }];
                    send_removal(&ev, Ev::Removed { uuid: "liked".into(), title: "Liked Songs".into(), entries, number }, number, &signed_out);
                }
                if let Some(e) = result.err().filter(|_| number >= signed_out.load(Ordering::Relaxed)) {
                    let _ = ev.send(Ev::LikeFailed { track_id, liked, number });
                    send_error(&ev, &e);
                    drop(wait);
                    // resync the liked list so the hearts show the real state
                    if let Some(id) = client.user_id {
                        match unless_closing(&mut waits, client.favorite_tracks(id)).await {
                            Some(Ok((list, stamp))) => send_tracks(&ev, "liked".into(), list, Some(stamp), number, &signed_out),
                            Some(Err(_)) => {
                                let _ = ev.send(Ev::LikedUnknown);
                            }
                            None => {}
                        }
                    }
                }
            }
            Cmd::SetSaved { entry, is_saved } => {
                let kind = SavedKind::of(&entry.list.uuid);
                match client.set_saved(&entry.list.uuid, is_saved).await {
                    _ if number < signed_out.load(Ordering::Relaxed) => {}
                    Ok(()) => {
                        let mut kept: Vec<Saved> = crate::cache::read(kind.cache_name()).unwrap_or_default();
                        Saved::change(&mut kept, *entry, is_saved);
                        crate::cache::write(kind.cache_name(), &kept);
                    }
                    Err(e) => {
                        send_error(&ev, &e);
                        drop(wait);
                        match unless_closing(&mut waits, client.saved(kind)).await {
                            Some(Ok(all)) => send_saved(&ev, vec![(kind, all)], number, &signed_out),
                            Some(Err(_)) => {
                                let _ = ev.send(Ev::SavedUnknown);
                            }
                            None => {}
                        }
                    }
                }
            }
            Cmd::ImportSpotify { id, job } => {
                import_job = job;
                let fetched = crate::import::fetch_embed(&client.http(), "playlist", &id).await;
                match fetched {
                    Ok(embed) if embed.tracks.is_empty() => {
                        send_error(&ev, &anyhow::anyhow!("The Spotify playlist is empty or not public"));
                    }
                    Ok(embed) => {
                        let tracks = Arc::new(embed.tracks.clone());
                        let _ = ev.send(Ev::ImportStart {
                            job,
                            name: embed.name,
                            cover: embed.cover,
                            tracks: embed.tracks,
                        });
                        requeue(Cmd::ImportStep { job, tracks, index: 0 });
                    }
                    Err(e) => send_error(&ev, &e),
                }
            }
            Cmd::ImportStep { job, tracks, index } => {
                // a newer import replaced this one
                if job != import_job || index >= tracks.len() {
                    continue;
                }
                let src = &tracks[index];
                let found = find_on_tidal(&mut client, src).await;
                let sure = found.as_ref().is_some_and(|f| f.1);
                let _ = ev.send(Ev::ImportMatch {
                    job,
                    index,
                    track: found.map(|f| Box::new(f.0)),
                    sure,
                });
                requeue(Cmd::ImportStep { job, tracks, index: index + 1 });
            }
            // A task of its own: the songs of a long queue go up in many requests, which the next
            // song's address must not wait behind.
            Cmd::ImportCreate { title, songs } => {
                let making = create_filled_playlist(client.clone(), ev.clone(), title, songs, number, signed_out.clone());
                tokio::spawn(async move {
                    making.await;
                    drop(wait);
                });
            }
            Cmd::Share { url, target } => {
                let http = client.http();
                let ev = ev.clone();
                tokio::spawn(async move {
                    let shared = linkhop(&http, &url, target.is_empty()).await.and_then(|v| {
                        let found = if target.is_empty() {
                            v.pointer("/share/url")
                        } else if v.pointer(&format!("/targets/{target}/status")).and_then(|s| s.as_str()) == Some("ok") {
                            v.pointer(&format!("/targets/{target}/url"))
                        } else {
                            None
                        };
                        found
                            .and_then(|u| u.as_str())
                            .map(str::to_string)
                            .ok_or_else(|| anyhow::anyhow!("not found there"))
                    });
                    let _ = ev.send(match shared {
                        Ok(url) => Ev::Copy(url),
                        Err(e) => Ev::Error(format!("Sharing failed: {e}")),
                    });
                });
            }

        }
    }
}

/// Reads a list again after a change that failed. Nobody needs it when the app ends, and the changes behind it would
/// have to wait.
async fn unless_closing<T>(waits: &mut watch::Receiver<Waits>, reading: impl Future<Output = T>) -> Option<T> {
    tokio::select! {
        biased;
        _ = waits.wait_for(|waits| waits.is_closing) => None,
        list = reading => Some(list),
    }
}

/// What LRCLIB is to be asked next.
#[derive(Clone, Default)]
struct Wanted {
    song: Option<(u64, crate::lrclib::Ask)>,
    /// Counted, because a song that is asked for right after a withdrawal would hide it.
    withdrawals: u64,
}

async fn word_lyrics(mut client: crate::lrclib::Client, mut wanted: watch::Receiver<Wanted>, ev: Sender<Ev>) {
    while wanted.changed().await.is_ok() {
        let Wanted { song: Some((track_id, ask)), withdrawals } = wanted.borrow_and_update().clone() else { continue };
        // a receiver of its own: what this one has seen, `wanted` still finds changed
        let mut withdrawal = wanted.clone();
        tokio::select! {
            biased;
            _ = withdrawal.wait_for(|now| now.withdrawals != withdrawals) => {}
            answer = client.get(&ask) => {
                let _ = ev.send(Ev::WordLyrics { track_id, answer });
            }
        }
    }
}

/// Stream addresses fetched ahead of a click (and the last ones played), for a minute: the
/// addresses are signed for a limited time.
#[derive(Clone, Default)]
struct Prepared(Arc<std::sync::Mutex<HashMap<u64, (StreamInfo, std::time::Instant)>>>);

pub const PREPARED_FOR: Duration = Duration::from_secs(60);
const PREPARED_MAX: usize = 32;

impl Prepared {
    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<u64, (StreamInfo, std::time::Instant)>> {
        self.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn get(&self, track_id: u64) -> Option<StreamInfo> {
        self.lock().get(&track_id).filter(|(_, at)| at.elapsed() < PREPARED_FOR).map(|(info, _)| info.clone())
    }

    fn put(&self, track_id: u64, info: StreamInfo) {
        let mut map = self.lock();
        map.retain(|_, (_, at)| at.elapsed() < PREPARED_FOR);
        if map.len() >= PREPARED_MAX {
            if let Some(oldest) = map.iter().min_by_key(|(_, (_, at))| *at).map(|(id, _)| *id) {
                map.remove(&oldest);
            }
        }
        map.insert(track_id, (info, std::time::Instant::now()));
    }

    fn clear(&self) {
        self.lock().clear();
    }
}

/// How long a claim may take until TIDAL gives the stream: the wait before each further try.
const CLAIM_TAKES: [Duration; 2] = [Duration::from_millis(300), Duration::from_millis(1200)];

/// The stream of a song to play now. If the user has just claimed the right, for this song or to go on with the one
/// before, the claim and the first request go out side by side: a song waits for it only while another device plays.
async fn stream_to_play(client: &mut TidalClient, track_id: u64, by_hand: bool, prepared: &Prepared, right: &StreamingRight) -> anyhow::Result<StreamInfo> {
    right.listen();
    if let Some(info) = prepared.get(track_id) {
        return Ok(info);
    }
    let began = Instant::now();
    let mut answer = client.stream_info(track_id).await;
    for (n, wait) in CLAIM_TAKES.into_iter().enumerate() {
        if !answer.as_ref().is_err_and(crate::tidal::plays_elsewhere) {
            break;
        }
        let is_out = if n == 0 { right.is_sent().await } else { right.again(by_hand).await };
        if !is_out {
            break;
        }
        tokio::time::sleep(wait).await;
        answer = client.stream_info(track_id).await;
        log::info!("asked for the stream again after the claim: {} after {} ms", if answer.is_ok() { "TIDAL gives it" } else { "still refused" }, began.elapsed().as_millis());
    }
    answer.inspect(|info| prepared.put(track_id, info.clone()))
}

/// The commands that load or check a list. `asked` is the number of the command.
async fn read_list(mut client: TidalClient, cmd: Cmd, ev: Sender<Ev>, asked: u64, signed_out: &AtomicU64) {
    // an answer belongs to the sign-in that asked for it
    let is_over = || asked < signed_out.load(Ordering::Relaxed);
    match cmd {
        Cmd::LoadFavorites => {
            let list = match client.user_id {
                Some(id) => client.favorite_tracks(id).await,
                None => Err(anyhow::anyhow!("not signed in")),
            };
            match list {
                _ if is_over() => {}
                Ok((list, stamp)) => send_tracks(&ev, "liked".into(), list, Some(stamp), asked, signed_out),
                Err(e) => send_failure(&ev, &e, tracks_failed("liked".into())),
            }
        }
        Cmd::LoadPlaylist { uuid } => match client.collection_tracks(&uuid).await {
            _ if is_over() => {}
            Ok(list) => send_tracks(&ev, uuid, list, None, asked, signed_out),
            Err(e) => send_failure(&ev, &e, tracks_failed(uuid)),
        },
        Cmd::RefreshPlaylist { uuid } => match client.collection_tracks(&uuid).await {
            _ if is_over() => {}
            Ok(list) => send_tracks(&ev, uuid, list, None, asked, signed_out),
            Err(e) => check_failed(&ev, &e, uuid),
        },
        Cmd::CheckLiked { known, songs, brake } => match changed_likes(&mut client, known, &songs, &brake).await {
            _ if is_over() => {}
            Ok(Likes::Changed(list, stamp)) => send_tracks(&ev, "liked".into(), list, Some(stamp), asked, signed_out),
            Ok(Likes::NothingNew(stamp)) => {
                let _ = ev.send(Ev::LikedNothingNew { stamp, asked });
            }
            Ok(Likes::Same) => {
                let _ = ev.send(Ev::LikedUnchanged(asked));
            }
            Err(e) => check_failed(&ev, &e, "liked".into()),
        },
        Cmd::CheckPlaylists => {
            let list = match client.user_id {
                Some(id) => client.user_playlists(id).await,
                None => Err(anyhow::anyhow!("not signed in")),
            };
            match list {
                _ if is_over() => {}
                Ok(list) => send_playlists(&ev, list, asked, signed_out),
                Err(e) => check_failed(&ev, &e, "playlists".into()),
            }
        }
        Cmd::CheckSaved => read_saved(&client, &ev, asked, signed_out).await,
        _ => {}
    }
}

/// Reads each kind on its own, so that one that fails does not keep back the others.
async fn read_saved(client: &TidalClient, ev: &Sender<Ev>, asked: u64, signed_out: &AtomicU64) {
    let read = |kind| {
        let mut client = client.clone();
        async move { (kind, client.saved(kind).await) }
    };
    let [a, b, c, d] = SavedKind::ALL;
    let (a, b, c, d) = tokio::join!(read(a), read(b), read(c), read(d));
    if asked < signed_out.load(Ordering::Relaxed) {
        return;
    }
    let (mut came, mut failure) = (Vec::new(), None);
    for (kind, result) in [a, b, c, d] {
        match result {
            Ok(all) => came.push((kind, all)),
            // a refusal says more than anything else
            Err(e) if failure.is_none() || crate::tidal::refusal(&e).is_some() => failure = Some(e),
            Err(_) => {}
        }
    }
    if let Some(e) = failure {
        check_failed(ev, &e, "saved".into());
    }
    if !came.is_empty() {
        send_saved(ev, came, asked, signed_out);
    }
}

/// What a check of the liked songs has found.
enum Likes {
    Same,
    /// The numbers are others, the list is not.
    NothingNew(LikedStamp),
    Changed(Listing, LikedStamp),
}

/// Loads the liked songs if they are no longer as `known`.
async fn changed_likes(client: &mut TidalClient, known: Option<LikedStamp>, songs: &[Track], brake: &Brake) -> anyhow::Result<Likes> {
    let id = client.user_id.ok_or_else(|| anyhow::anyhow!("not signed in"))?;
    let now = client.liked_stamp(id).await?;
    let is_braked = brake.idle.contains(&now) || brake.held.is_some_and(|held| held.newest == now.newest);
    if known == Some(now) || (known.is_some() && is_braked) {
        return Ok(Likes::Same);
    }
    let mut joined = None;
    if let Some(known) = known.filter(|known| now.total > known.total) {
        // (songs put on top take nothing away, and what was loaded before may not have been whole)
        joined = client.liked_added_on_top(id, known, now, songs).await?.map(|tracks| Listing { tracks, whole: false, missing: Vec::new() });
    }
    let list = match joined {
        Some(list) => list,
        None => client.favorite_tracks(id).await?.0,
    };
    let is_same = known.is_some() && list.tracks.iter().map(|t| t.id).eq(songs.iter().map(|t| t.id));
    // stamped with the numbers of the check, not of the load: like is compared with like
    Ok(if is_same { Likes::NothingNew(now) } else { Likes::Changed(list, now) })
}

/// Nobody waits for a check: it fails without a word, and the next one that the user waits for says
/// what is wrong.
fn check_failed(ev: &Sender<Ev>, error: &anyhow::Error, what: String) {
    log::warn!("could not look for changes of {what}: {}", crate::http::describe(error));
    let _ = ev.send(Ev::CheckFailed { what, is_refused: crate::tidal::refusal(error).is_some() });
}

/// The commands that only read: each runs on its own copy of the client. `asked`: the number of the last command before
/// it that has one.
async fn read_only(mut client: TidalClient, cmd: Cmd, ev: Sender<Ev>, prepared: &Prepared, right: &StreamingRight, asked: u64, signed_out: &AtomicU64) {
    let no_right = |track_id, purpose| {
        log::info!("no stream for {track_id} ({purpose:?}): TIDAL is playing on another device");
        let _ = ev.send(Ev::NoRight { track_id, purpose });
    };
    match cmd {
        Cmd::OpenLink { link, show } => open_link(&mut client, &ev, link, show).await,
        Cmd::LoadHome => load_home(&mut client, &ev, asked, signed_out).await,
        Cmd::Prepare { track_id } => {
            let info = match prepared.get(track_id) {
                Some(info) => info,
                None => match client.stream_info(track_id).await {
                    Ok(info) => {
                        prepared.put(track_id, info.clone());
                        info
                    }
                    Err(e) if crate::tidal::plays_elsewhere(&e) => return no_right(track_id, Purpose::Prepare),
                    Err(e) => {
                        log::debug!("could not prepare {track_id}: {}", crate::http::describe(&e));
                        return;
                    }
                },
            };
            crate::audio::warm(&info.source);
        }
        Cmd::ResolveTrack { track_id, preload, request, by_hand } => match match prepared.get(track_id) {
            Some(info) if preload => Ok(info),
            None if preload => client.stream_info(track_id).await.inspect(|info| prepared.put(track_id, info.clone())),
            _ => stream_to_play(&mut client, track_id, by_hand, prepared, right).await,
        } {
            Ok(info) => {
                let _ = ev.send(Ev::Stream { track_id, info, preload });
            }
            Err(e) if crate::tidal::plays_elsewhere(&e) => no_right(track_id, if preload { Purpose::Preload } else { Purpose::Song { request } }),
            Err(e) if crate::tidal::is_session_expired(&e) => {
                let _ = ev.send(Ev::SessionExpired);
                if !preload {
                    let _ = ev.send(Ev::StreamFailed { track_id, message: crate::http::redact(&e.to_string()), is_lost: false });
                }
            }
            // the app tries again a little later
            Err(e) if preload => {
                log::warn!("preload resolve failed: {}", crate::http::describe(&e));
                if is_offline(&e) {
                    let _ = ev.send(Ev::Offline);
                }
                let _ = ev.send(Ev::PreloadFailed { track_id });
            }
            Err(e) => {
                log::warn!("stream failed: {}", crate::http::describe(&e));
                if is_offline(&e) {
                    let _ = ev.send(Ev::Offline);
                }
                let _ = ev.send(Ev::StreamFailed { track_id, message: crate::http::redact(&e.to_string()), is_lost: is_cut_off(&e) });
            }
        },
        Cmd::ResolveAudition { track_id } => {
            let info = match prepared.get(track_id) {
                Some(info) => Ok(info),
                None => client.stream_info(track_id).await.inspect(|info| prepared.put(track_id, info.clone())),
            };
            let _ = ev.send(match info {
                Ok(info) => Ev::AuditionStream { track_id, info },
                Err(e) => {
                    log::warn!("no stream for the preview of {track_id}: {}", crate::http::describe(&e));
                    if crate::tidal::is_session_expired(&e) {
                        let _ = ev.send(Ev::SessionExpired);
                    } else if is_offline(&e) {
                        let _ = ev.send(Ev::Offline);
                    }
                    Ev::AuditionFailed { track_id, message: crate::http::redact(&e.to_string()), is_elsewhere: crate::tidal::plays_elsewhere(&e) }
                }
            });
        }
        // an expired session is left to the next request the user waits for
        Cmd::ResolveEnvelope { track_id } => {
            let _ = ev.send(match client.envelope_info(track_id).await {
                Ok(info) => Ev::EnvelopeStream { track_id, info },
                Err(e) if crate::tidal::plays_elsewhere(&e) => return no_right(track_id, Purpose::Waveform),
                Err(e) => {
                    log::debug!("no stream for the waveform of {track_id}: {}", crate::http::describe(&e));
                    Ev::EnvelopeFailed { track_id, is_refused: crate::tidal::refusal(&e).is_some(), is_lost: is_cut_off(&e) }
                }
            });
        }
        Cmd::LoadRewind { year } => match client.rewind(year).await {
            _ if asked < signed_out.load(Ordering::Relaxed) => {}
            Ok(rewind) => {
                crate::cache::write(&format!("rewind-{}", rewind.year), &rewind);
                let _ = ev.send(Ev::Rewind(Box::new(rewind)));
            }
            Err(e) => {
                log::warn!("rewind failed: {}", crate::http::describe(&e));
                if is_offline(&e) {
                    let _ = ev.send(Ev::Offline);
                }
                let _ = ev.send(Ev::RewindFailed(crate::http::redact(&e.to_string())));
            }
        },
        Cmd::ResolveDownload { track_id, quality } => {
            let info = match client.download_info(track_id, &quality).await {
                Ok(info) => Ok(info),
                Err(e) if crate::tidal::plays_elsewhere(&e) => return no_right(track_id, Purpose::Download),
                Err(e) => {
                    log::warn!("download lookup failed: {}", crate::http::describe(&e));
                    if is_offline(&e) {
                        let _ = ev.send(Ev::Offline);
                    }
                    Err(crate::http::redact(&e.to_string()))
                }
            };
            let _ = ev.send(Ev::DownloadStream { track_id, info });
        }
        Cmd::LoadTrackInfo { track_id } => {
            let lyrics = client.lyrics(track_id).await;
            let lyrics = lyrics.inspect_err(|e| log::warn!("lyrics failed: {}", crate::http::describe(e))).ok();
            let _ = ev.send(Ev::Lyrics { track_id, lyrics });
            let groups = client.credits(track_id).await;
            let groups = groups.inspect_err(|e| log::warn!("credits failed: {}", crate::http::describe(e))).ok();
            let _ = ev.send(Ev::Credits { track_id, groups });
        }
        Cmd::LoadArtist { id } => load_artist(&mut client, &ev, id, asked, signed_out).await,
        Cmd::Radio { track_id } => match client.track_radio(track_id).await {
            Ok(tracks) => {
                let _ = ev.send(Ev::Radio { track_id, tracks });
            }
            Err(e) => log::warn!("radio failed: {}", crate::http::describe(&e)),
        },
        Cmd::AlbumInfo { id } => {
            let meta = match client.album_info(id).await {
                Ok(album) => Some(crate::presence::AlbumMeta {
                    year: album.year().unwrap_or_default().to_string(),
                    tracks: album.number_of_tracks.unwrap_or(0),
                    kind: album.kind,
                }),
                Err(e) => {
                    log::warn!("album info failed: {}", crate::http::describe(&e));
                    None
                }
            };
            let _ = ev.send(Ev::AlbumMeta { id, meta });
        }
        Cmd::ArtistPicture { id } => {
            let picture = match client.artist_info(id).await {
                Ok(artist) => artist.picture,
                Err(e) => {
                    log::warn!("artist picture failed: {}", crate::http::describe(&e));
                    None
                }
            };
            let _ = ev.send(Ev::ArtistPicture { id, picture });
        }
        Cmd::Search(query) => match client.search(&query).await {
            _ if asked < signed_out.load(Ordering::Relaxed) => {}
            Ok(results) => {
                let _ = ev.send(Ev::Search { query, results });
            }
            Err(e) => send_error(&ev, &e),
        },
        _ => {}
    }
}

/// Ask linkhop (<https://linkhop.paul.wtf>) to convert a music link.
async fn linkhop(http: &reqwest::Client, url: &str, share: bool) -> anyhow::Result<serde_json::Value> {
    let mut query = vec![("url", url)];
    if share {
        query.push(("share", "true"));
    }
    let resp = http
        .get("https://linkhop.paul.wtf/api/v1/convert")
        .query(&query)
        .timeout(Duration::from_secs(30))
        .send()
        .await?;
    if !resp.status().is_success() {
        anyhow::bail!("linkhop answered with {}", resp.status());
    }
    crate::http::json(resp, crate::http::MAX_API).await
}

/// Find the TIDAL track for a Spotify track: the most specific search first,
/// then looser ones, and a network hiccup gets one more try.
async fn find_on_tidal(client: &mut TidalClient, src: &ImportTrack) -> Option<(Track, bool)> {
    let mut best: Option<(Track, bool)> = None;
    for query in crate::import::search_queries(src) {
        let mut results = client.search(&query).await;
        if results.is_err() {
            tokio::time::sleep(Duration::from_millis(600)).await;
            results = client.search(&query).await;
        }
        let results = match results {
            Ok(r) => r,
            Err(e) => {
                log::warn!("import search failed: {}", crate::http::describe(&e));
                continue;
            }
        };
        if let Some((i, sure)) = crate::import::best_match(src, &results.tracks) {
            let found = (results.tracks[i].clone(), sure);
            if sure {
                return Some(found);
            }
            best.get_or_insert(found);
        }
    }
    best
}

/// Follow a short link (`spotify.link/…`) to the page it points at.
async fn resolve_short(http: &reqwest::Client, url: &str) -> anyhow::Result<Link> {
    let resp = http
        .get(url)
        .header("User-Agent", "Mozilla/5.0 (X11; Linux x86_64; rv:128.0) Gecko/20100101 Firefox/128.0")
        .timeout(Duration::from_secs(20))
        .send()
        .await?;
    if let Some(link) = link::parse(resp.url().as_str()) {
        if link.service != Service::SpotifyShort {
            return Ok(link);
        }
    }
    // some short links answer with a page that names the target
    let body = crate::http::text(resp, crate::http::MAX_PAGE).await.unwrap_or_default();
    body.split(|c: char| c == '"' || c == '\'' || c == '<' || c == '>' || c.is_whitespace())
        .filter(|w| w.contains("open.spotify.com/") || w.starts_with("spotify:"))
        .map(|w| w.replace("\\u002F", "/").replace("&amp;", "&"))
        .find_map(|w| link::parse(&w))
        .ok_or_else(|| anyhow::anyhow!("The short link leads nowhere"))
}

async fn open_link(client: &mut TidalClient, ev: &Sender<Ev>, link: Link, show: bool) {
    let link = if link.service == Service::SpotifyShort {
        match resolve_short(&client.http(), &link.id).await {
            Ok(l) => l,
            Err(e) => return send_error(ev, &e),
        }
    } else {
        link
    };
    if link.service == Service::Spotify && link.kind == Kind::Playlist {
        let _ = ev.send(Ev::SpotifyPlaylist(link.id));
        return;
    }
    let tidal = if link.service == Service::Tidal {
        link
    } else {
        let url = match link.service {
            Service::Linkhop => format!("https://linkhop.paul.wtf/api/v1/c/{}", link.id),
            _ => format!(
                "https://linkhop.paul.wtf/api/v1/convert?url={}",
                urlencode(&link.url())
            ),
        };
        let found = linkhop_get(&client.http(), &url).await.ok().and_then(|v| {
            // a link that already points at TIDAL needs no matching
            let tidal_url = if v.pointer("/source/service").and_then(|s| s.as_str()) == Some("tidal") {
                v.pointer("/source/url")?.as_str()?
            } else {
                let target = v.pointer("/targets/tidal")?;
                if target.get("status")?.as_str()? != "ok" {
                    return None;
                }
                target.get("url")?.as_str()?
            };
            link::parse(tidal_url)
        });
        if let Some(l) = found { l } else {
            // linkhop is down or doesn't know it: match it on TIDAL ourselves
            if link.service == Service::Spotify {
                match spotify_fallback(client, &link).await {
                    Ok(opened) => {
                        let _ = ev.send(Ev::Open(opened, show));
                        return;
                    }
                    Err(e) => log::warn!("spotify fallback failed: {}", crate::http::describe(&e)),
                }
            }
            let _ = ev.send(Ev::Error("This link was not found on TIDAL".into()));
            return;
        }
    };
    let opened = match (tidal.kind, tidal.id.parse::<u64>()) {
        (Kind::Playlist, _) => client.playlist(&tidal.id).await.map(|p| Opened::Playlist(Box::new(p))),
        (_, Err(_)) => Err(anyhow::anyhow!("invalid link")),
        (Kind::Track, Ok(id)) => client.track(id).await.map(|t| Opened::Track(Box::new(t))),
        (Kind::Album, Ok(id)) => client.album(id).await.map(|a| Opened::Album(Box::new(a))),
        (Kind::Artist, Ok(id)) => client.artist_info(id).await.map(|a| Opened::Artist(Box::new(a))),
    };
    match opened {
        Ok(o) => {
            let _ = ev.send(Ev::Open(o, show));
        }
        Err(e) => send_error(ev, &e),
    }
}

/// Read a Spotify track, album or artist from its embed page and look it up
/// on TIDAL by name.
async fn spotify_fallback(client: &mut TidalClient, link: &Link) -> anyhow::Result<Opened> {
    let embed = crate::import::fetch_embed(&client.http(), link.kind.word(), &link.id).await?;
    match link.kind {
        Kind::Track => {
            let src = embed.tracks.first().ok_or_else(|| anyhow::anyhow!("empty track page"))?;
            let (track, _) = find_on_tidal(client, src).await.ok_or_else(|| anyhow::anyhow!("no match"))?;
            Ok(Opened::Track(Box::new(track)))
        }
        Kind::Album => {
            let results = client.search(&format!("{} {}", embed.name, embed.subtitle)).await?;
            let i = crate::import::best_album(&embed.name, &embed.subtitle, &results.albums)
                .ok_or_else(|| anyhow::anyhow!("no match"))?;
            let album = client.album(results.albums[i].id).await?;
            Ok(Opened::Album(Box::new(album)))
        }
        Kind::Artist => {
            let results = client.search(&embed.name).await?;
            let i = crate::import::best_artist(&embed.name, &results.artists).ok_or_else(|| anyhow::anyhow!("no match"))?;
            let artist = client.artist_info(results.artists[i].id).await?;
            Ok(Opened::Artist(Box::new(artist)))
        }
        Kind::Playlist => Err(anyhow::anyhow!("playlists are imported, not opened")),
    }
}

/// GET a linkhop answer; network errors, 429 and 5xx are retried.
async fn linkhop_get(http: &reqwest::Client, url: &str) -> anyhow::Result<serde_json::Value> {
    let mut last = anyhow::anyhow!("linkhop unreachable");
    for attempt in 0..3u64 {
        if attempt > 0 {
            tokio::time::sleep(Duration::from_millis(600 * attempt)).await;
        }
        let resp = match http.get(url).timeout(Duration::from_secs(20)).send().await {
            Ok(r) => r,
            Err(e) => {
                last = e.into();
                continue;
            }
        };
        let status = resp.status();
        if status.is_success() {
            match crate::http::json(resp, crate::http::MAX_API).await {
                Ok(v) => return Ok(v),
                Err(e) => {
                    last = e;
                    continue;
                }
            }
        }
        last = anyhow::anyhow!("linkhop answered with {status}");
        if !(status.is_server_error() || status == reqwest::StatusCode::TOO_MANY_REQUESTS) {
            break;
        }
    }
    Err(last)
}

fn urlencode(text: &str) -> String {
    let mut out = String::new();
    for b in text.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            _ => { let _ = write!(out, "%{b:02X}"); }
        }
    }
    out
}

/// An artist page: its five parts are asked for at once (each on a copy of the client) and the
/// page is sent when all are there; the finished page is kept on disk for the next visit.
async fn load_artist(client: &mut TidalClient, ev: &Sender<Ev>, id: u64, asked: u64, signed_out: &AtomicU64) {
    let warn = |what: &str, e: &anyhow::Error| log::warn!("artist {what} failed: {}", crate::http::describe(e));
    let (mut a, mut b, mut c, mut d) = (client.clone(), client.clone(), client.clone(), client.clone());
    let top = format!("artist:{id}");
    let (artist, top_tracks, albums, eps_and_singles, compilations) = tokio::join!(
        client.artist_info(id),
        a.collection_tracks(&top),
        b.artist_albums(id, "ALBUMS"),
        c.artist_albums(id, "EPSANDSINGLES"),
        d.artist_albums(id, "COMPILATIONS"),
    );
    if asked < signed_out.load(Ordering::Relaxed) {
        return;
    }
    let mut page = ArtistPage {
        artist: artist.unwrap_or_else(|e| {
            warn("info", &e);
            crate::model::Artist { id, ..Default::default() }
        }),
        ..Default::default()
    };
    let mut complete = true;
    match top_tracks {
        Ok(list) => page.top_tracks = list.tracks,
        Err(e) => {
            warn("top tracks", &e);
            complete = false;
        }
    }
    match albums {
        Ok(list) => page.albums = list,
        Err(e) => {
            warn("albums", &e);
            complete = false;
        }
    }
    match eps_and_singles {
        Ok(list) => {
            let (singles, eps) = list.into_iter().partition(|a| a.kind.as_deref() == Some("SINGLE"));
            page.singles = singles;
            page.eps = eps;
        }
        Err(e) => {
            warn("EPs", &e);
            complete = false;
        }
    }
    match compilations {
        Ok(list) => page.compilations = list,
        Err(e) => {
            warn("compilations", &e);
            complete = false;
        }
    }
    page.done = true;
    // only a whole page replaces the one on disk
    if complete && !page.artist.name.is_empty() {
        crate::cache::write(&format!("artist-{id}"), &page);
    }
    let _ = ev.send(Ev::Artist(Box::new(page)));
}

async fn login(client: &mut TidalClient, ev: &Sender<Ev>, number: u64, signed_out: &Arc<AtomicU64>) {
    let device = match client.device_authorization().await {
        Ok(d) => d,
        Err(e) => return send_error(ev, &e),
    };
    let _ = ev.send(Ev::DeviceCode {
        user_code: device.user_code.clone(),
        uri: device.verification_uri.clone(),
        uri_complete: device.verification_uri_complete.clone(),
    });

    let mut interval = device.interval.max(1);
    let deadline = Instant::now() + Duration::from_secs(device.expires_in);
    loop {
        if Instant::now() > deadline {
            let _ = ev.send(Ev::Error(
                "Sign-in expired — please try again".into(),
            ));
            return;
        }
        tokio::time::sleep(Duration::from_secs(interval)).await;
        match client.poll_device_token(&device.device_code).await {
            Ok(Poll::Done(tokens)) => {
                let _ = ev.send(Ev::SignedIn(*tokens));
                load_user(client, ev, number, signed_out).await;
                return;
            }
            Ok(Poll::SlowDown) => interval += 2,
            Ok(Poll::Pending) => {}
            Err(e) => return send_error(ev, &e),
        }
    }
}

/// The session (which sets the account and country of the client) in order with the other
/// commands; the profile, the playlists and the home page then load on their own task, so the
/// commands behind this one do not wait for them.
async fn load_user(client: &mut TidalClient, ev: &Sender<Ev>, asked: u64, signed_out: &Arc<AtomicU64>) {
    match client.session_info().await {
        _ if asked < signed_out.load(Ordering::Relaxed) => {}
        Ok((user_id, country_code)) => {
            let (mut client, ev, signed_out) = (client.clone(), ev.clone(), signed_out.clone());
            tokio::spawn(async move {
                let (user_name, picture) = client.user_profile(user_id).await.unwrap_or_default();
                let tokens = client.current_tokens();
                if asked < signed_out.load(Ordering::Relaxed) {
                    return;
                }
                let _ = ev.send(Ev::LoggedIn { user_id, user_name, picture, country_code });
                // They may have been renewed since the sign-in, and the app takes no renewal before it knows the user.
                let _ = ev.send(Ev::Tokens(tokens));
                let (mut home_client, saved_client) = (client.clone(), client.clone());
                let (playlists, (), ()) =
                    tokio::join!(client.user_playlists(user_id), load_home(&mut home_client, &ev, asked, &signed_out), read_saved(&saved_client, &ev, asked, &signed_out));
                match playlists {
                    _ if asked < signed_out.load(Ordering::Relaxed) => {}
                    Ok(playlists) => send_playlists(&ev, playlists, asked, &signed_out),
                    Err(e) => send_error(&ev, &e),
                }
            });
        }
        Err(e) => {
            send_error(ev, &e);
            let _ = ev.send(Ev::HomeFailed);
            let _ = ev.send(Ev::SavedUnknown);
        }
    }
}

/// The app is left to look at the playlists afterwards: a list read here would carry the number of the command,
/// and lose to a look the app took while the songs went up.
async fn create_filled_playlist(mut client: TidalClient, ev: Sender<Ev>, title: String, songs: Vec<Song>, number: u64, signed_out: Arc<AtomicU64>) {
    // `None` while there is no playlist
    let mut added = None;
    let result = async {
        let uuid = client.create_playlist(&title).await?;
        client.add_songs(&uuid, &songs, added.insert(Added::default())).await
    }
    .await;
    // a sign-out takes the sign-in from under this, and what there is to say is about the account that is gone
    if number < signed_out.load(Ordering::Relaxed) {
        return;
    }
    match (result, added) {
        (Ok(()), added) => {
            let _ = ev.send(Ev::Info(created_message(&title, added.unwrap_or_default())));
        }
        (Err(e), Some(Added { asked, taken, .. })) => send_failure(&ev, &e, |why| Ev::Error(format!("Playlist “{title}” has only {taken} of {}: {why}", tracks(asked)))),
        (Err(e), None) => send_error(&ev, &e),
    }
    let _ = ev.send(Ev::PlaylistsChanged);
}

/// A change of a playlist that waits in the line or is under way there.
struct Unmade {
    number: u64,
    /// `None`: it makes a new one.
    uuid: Option<String>,
}

/// Makes the changes of playlists one after the other, in the order they were made here. A task of its own: a long
/// album goes up in many requests, which the next song's address must not wait behind.
async fn playlist_line(mut changes: tmpsc::UnboundedReceiver<(u64, TidalClient, Cmd, Option<Wait>)>, ev: Sender<Ev>, unmade: Arc<watch::Sender<Vec<Unmade>>>, signed_out: Arc<AtomicU64>, waiting: Waiting) {
    let mut waits = waiting.subscribe();
    // playlists whose songs have changed and were not read since
    let mut unread = HashSet::new();
    while let Some((number, client, cmd, wait)) = changes.recv().await {
        let is_signed_out = || number < signed_out.load(Ordering::Relaxed);
        if !is_signed_out() {
            let uuid = cmd.changed_playlist().map(str::to_string);
            if !matches!(cmd, Cmd::EditPlaylist { .. }) {
                unread.extend(uuid.clone());
            }
            // on tasks of their own, so that a panic ends neither the line nor the wait for this number
            let change = tokio::spawn(change_playlist(client.clone(), cmd, ev.clone(), number, signed_out.clone())).await;
            drop(wait);
            if !is_signed_out() {
                let is_gone = change.unwrap_or_else(|e| {
                    log::error!("a change of a playlist broke: {e}");
                    let _ = ev.send(Ev::Error(BROKEN_CHANGE.into()));
                    false
                });
                // the last of several changes of a playlist reads the lists for all of them
                if uuid.is_none() || !unmade.borrow().iter().any(|change| change.number > number && change.uuid == uuid) {
                    let uuid = uuid.filter(|uuid| unread.remove(uuid) && !is_gone);
                    let reading = tokio::spawn(read_again(client.clone(), uuid.clone(), ev.clone(), number, signed_out.clone()));
                    // (when the app ends, nobody needs the lists)
                    tokio::select! {
                        _ = reading => {}
                        _ = waits.wait_for(|waits| waits.is_closing) => {}
                    }
                    if let Some(uuid) = uuid {
                        tokio::spawn(settle(client, uuid, ev.clone(), number, signed_out.clone()));
                    }
                }
            }
        }
        is_over(&unmade, number);
    }
}

const BROKEN_CHANGE: &str = "The playlist could not be changed (internal error)";

fn is_over(unmade: &watch::Sender<Vec<Unmade>>, number: u64) {
    unmade.send_modify(|unmade| unmade.retain(|change| change.number != number));
}

/// Makes a change and tells of it. Is the playlist gone now?
async fn change_playlist(mut client: TidalClient, cmd: Cmd, ev: Sender<Ev>, number: u64, signed_out: Arc<AtomicU64>) -> bool {
    let is_deletion = matches!(cmd, Cmd::DeletePlaylist { .. });
    let (mut half, mut also) = (None, Vec::new());
    let result = make_change(&mut client, cmd, number, &mut half, &mut also).await;
    // a sign-out takes the sign-in from under this, and what there is to say is about the account that is gone
    if number < signed_out.load(Ordering::Relaxed) {
        return false;
    }
    let is_gone = is_deletion && result.is_ok();
    match result {
        Ok(events) => {
            for event in events {
                let _ = ev.send(event);
            }
        }
        Err(e) => send_failure(&ev, &e, |why| {
            Ev::Error(match half {
                Some(half) => format!("{half}: {why}"),
                None => why,
            })
        }),
    }
    for event in also {
        let _ = ev.send(event);
    }
    is_gone
}

/// The lists after a change, whatever came of it: the app may show the change already. `uuid`: of the playlist whose
/// songs may have changed.
async fn read_again(mut client: TidalClient, uuid: Option<String>, ev: Sender<Ev>, number: u64, signed_out: Arc<AtomicU64>) {
    if let Some(uuid) = uuid {
        if let Ok(tracks) = client.collection_tracks(&uuid).await {
            send_tracks(&ev, uuid, tracks, None, number, &signed_out);
        }
    }
    if let Some(id) = client.user_id {
        if let Ok(list) = client.user_playlists(id).await {
            send_playlists(&ev, list, number, &signed_out);
        }
    }
}

/// Has the playlist looked at once more when TIDAL's lists of it can be relied on again.
async fn settle(client: TidalClient, uuid: String, ev: Sender<Ev>, number: u64, signed_out: Arc<AtomicU64>) {
    let Some(left) = client.own_changes.settles_in(&uuid) else { return };
    tokio::time::sleep(left).await;
    // (not if there has been another change since)
    if client.own_changes.settle(&uuid) && number >= signed_out.load(Ordering::Relaxed) {
        let _ = ev.send(Ev::Settled { uuid });
    }
}

/// What there is to say of the change. `half`: what comes before the reason if it stopped on the way. `also`: what is
/// told in both cases.
async fn make_change(client: &mut TidalClient, cmd: Cmd, number: u64, half: &mut Option<String>, also: &mut Vec<Ev>) -> anyhow::Result<Vec<Ev>> {
    Ok(match cmd {
        Cmd::AddToPlaylist { uuid, title, songs } => {
            let mut added = Added::default();
            let result = client.add_songs(&uuid, &songs, &mut added).await;
            *half = (added.sent > 0).then(|| format!("Added only {} of {} to “{title}”", added.taken, tracks(added.asked)));
            result?;
            vec![Ev::Info(added_message(&title, added))]
        }
        Cmd::RemoveFromPlaylist { uuid, title, entries, order } => {
            let mut removed = 0;
            let result = client.remove_entries(&uuid, &entries, &order, &mut removed).await;
            *half = (removed > 0).then(|| format!("Removed only {removed} of {} from “{title}”", tracks(entries.len())));
            result?;
            vec![Ev::Removed { uuid, title, entries, number }]
        }
        Cmd::MoveInPlaylist { uuid, title, entries, before, order } => {
            let mut moved = 0;
            let result = client.move_entries(&uuid, &entries, before.as_ref(), &order, &mut moved).await;
            *half = (moved > 0).then(|| format!("Moved only {moved} of {} in “{title}”", tracks(entries.len())));
            result?;
            vec![Ev::Moved { title, number }]
        }
        Cmd::PutBack { uuid, title, runs, order } => {
            let mut back = Added::default();
            let mut ids = Vec::new();
            let result = client.put_back(&uuid, &runs, &order, &mut back, &mut ids).await;
            if !ids.is_empty() {
                also.push(Ev::PutBack { uuid, ids });
            }
            *half = (back.sent > 0).then(|| format!("Only {} of {} are back in “{title}”", back.taken, tracks(back.asked)));
            result?;
            vec![Ev::Info(match back {
                Added { taken: 0, gone: 1.., .. } => all_gone(back.gone),
                _ => with_gone(format!("Back in “{title}”"), back.gone),
            })]
        }
        Cmd::EditPlaylist { uuid, title, description, cover, remove_cover } => {
            client.update_playlist(&uuid, &title, &description).await?;
            if let Some(path) = cover {
                let bytes = tokio::fs::read(&path).await.map_err(|e| anyhow::anyhow!("Could not read the image ({e})"))?;
                client.set_playlist_cover(&uuid, &bytes).await?;
            } else if remove_cover {
                client.remove_playlist_cover(&uuid).await?;
            }
            vec![Ev::Info("Playlist updated".into())]
        }
        Cmd::DeletePlaylist { uuid } => {
            client.delete_playlist(&uuid).await?;
            vec![Ev::Deleted { uuid }, Ev::Info("Playlist deleted".into())]
        }
        Cmd::CreatePlaylist { title } => {
            client.create_playlist(&title).await?;
            vec![Ev::Info("Playlist created".into())]
        }
        _ => Vec::new(),
    })
}

fn tracks(count: usize) -> String {
    if count == 1 { "1 track".into() } else { format!("{count} tracks") }
}

pub fn added_message(title: &str, Added { sent, taken, gone, .. }: Added) -> String {
    let message = match (taken, sent.saturating_sub(taken + gone), gone) {
        (1, 0, 0) => format!("Added to “{title}”"),
        (0, 1, 0) => format!("Already in “{title}”"),
        (0, 0, 1..) => return all_gone(gone),
        (_, 0, _) => format!("Added {} to “{title}”", tracks(taken)),
        (0, _, 0) => format!("All {sent} tracks are already in “{title}”"),
        (0, there, _) => format!("{} {} already in “{title}”", tracks(there), if there == 1 { "is" } else { "are" }),
        (_, 1, _) => format!("Added {} to “{title}”, 1 was already in it", tracks(taken)),
        (_, there, _) => format!("Added {} to “{title}”, {there} were already in it", tracks(taken)),
    };
    with_gone(message, gone)
}

pub fn created_message(title: &str, Added { taken, gone, .. }: Added) -> String {
    with_gone(format!("Playlist “{title}” created with {}", tracks(taken)), gone)
}

fn with_gone(message: String, gone: usize) -> String {
    match gone {
        0 => message,
        1 => format!("{message}, 1 is no longer on TIDAL"),
        _ => format!("{message}, {gone} are no longer on TIDAL"),
    }
}

fn all_gone(count: usize) -> String {
    format!("{} no longer on TIDAL", if count == 1 { "It is" } else { "They are" })
}

fn send_tracks(ev: &Sender<Ev>, uuid: String, list: Listing, stamp: Option<LikedStamp>, asked: u64, signed_out: &AtomicU64) {
    if asked < signed_out.load(Ordering::Relaxed) {
        return;
    }
    let Listing { tracks, whole, missing } = list;
    let _ = ev.send(Ev::PlaylistTracks { uuid, tracks, stamp, whole, missing, asked });
}

/// What may take a saved song belongs to the sign-in that asked for it, as the lists do.
fn send_removal(ev: &Sender<Ev>, event: Ev, number: u64, signed_out: &AtomicU64) {
    if number >= signed_out.load(Ordering::Relaxed) {
        let _ = ev.send(event);
    }
}

fn send_playlists(ev: &Sender<Ev>, list: Vec<Playlist>, asked: u64, signed_out: &AtomicU64) {
    if asked < signed_out.load(Ordering::Relaxed) {
        return;
    }
    crate::cache::write("playlists", &list);
    let _ = ev.send(Ev::Playlists(list, asked));
}

fn send_saved(ev: &Sender<Ev>, kinds: Vec<(SavedKind, Vec<Saved>)>, asked: u64, signed_out: &AtomicU64) {
    if asked < signed_out.load(Ordering::Relaxed) {
        return;
    }
    for (kind, all) in &kinds {
        crate::cache::write(kind.cache_name(), all);
    }
    let _ = ev.send(Ev::Saved(kinds, asked));
}

async fn load_home(client: &mut TidalClient, ev: &Sender<Ev>, asked: u64, signed_out: &AtomicU64) {
    match client.home_sections().await {
        _ if asked < signed_out.load(Ordering::Relaxed) => {}
        Ok(sections) => {
            crate::cache::write("home", &sections);
            let _ = ev.send(Ev::Home(sections));
        }
        Err(e) => {
            log::warn!("home failed: {}", crate::http::describe(&e));
            let _ = ev.send(Ev::HomeFailed);
        }
    }
}

/// Raw bytes of a cover from the disk cache, if present.
pub fn cached_cover(url: &str) -> Option<Vec<u8>> {
    crate::fsx::read_limited(&cache_file(url)?, MAX_IMAGE_BYTES).ok()
}

/// Decode a cover, refusing pictures that would unpack to far more than any cover.
pub fn decode_cover(bytes: &[u8]) -> Option<image::RgbaImage> {
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format().ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_COVER_SIDE);
    limits.max_image_height = Some(MAX_COVER_SIDE);
    limits.max_alloc = Some(MAX_COVER_ALLOC);
    reader.limits(limits);
    match reader.decode() {
        Ok(img) => Some(img.to_rgba8()),
        Err(e) => {
            log::warn!("cover decode failed: {e}");
            None
        }
    }
}

/// TIDAL's biggest covers are 1280 px (artist pictures 750, videos 1280): room to spare.
const MAX_COVER_SIDE: u32 = 4096;
const MAX_COVER_ALLOC: u64 = 96 * 1024 * 1024;

/// Upper bound for the on-disk cover cache.
const CACHE_LIMIT_BYTES: u64 = 400 * 1024 * 1024;

/// `None` in tests, as in `cache::dir`.
pub fn cache_dir() -> Option<std::path::PathBuf> {
    if cfg!(test) {
        return None;
    }
    dirs::cache_dir().map(|d| d.join("oxytide").join("covers"))
}

/// The part of a picture's address that names the picture: mix covers come with a `token` that
/// changes from one answer to the next, while the picture stays the same.
pub fn picture_key(url: &str) -> &str {
    match url.split_once('?') {
        Some((base, query)) if query.split('&').all(|p| p.starts_with("token=")) => base,
        _ => url,
    }
}

/// Stable file name for a URL (FNV-1a, hex).
fn cache_file(url: &str) -> Option<std::path::PathBuf> {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in picture_key(url).bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    cache_dir().map(|d| d.join(format!("{hash:016x}.img")))
}

/// Keep the cover cache within its bound (call off the async threads).
pub fn prune_cover_cache() {
    if let Some(dir) = cache_dir() {
        crate::fsx::prune_dir(&dir, CACHE_LIMIT_BYTES);
    }
}

/// Covers written since the cache was last pruned.
static COVERS_WRITTEN: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// A cover from the disk cache, or else downloaded (only downloads wait for one of the few
/// download turns: covers on disk never queue behind slow ones).
async fn fetch_image(http: reqwest::Client, url: String, ev: Sender<Ev>, turns: Arc<Semaphore>) {
    let path = cache_file(&url);

    // 1) disk cache
    if let Some(path) = path.clone() {
        let read = path.clone();
        if let Ok(Ok(bytes)) = tokio::task::spawn_blocking(move || crate::fsx::read_limited(&read, MAX_IMAGE_BYTES)).await {
            if decode_and_send(&url, bytes, &ev).await {
                log::trace!("cover from disk");
                return;
            }
            let _ = tokio::fs::remove_file(path).await;
        }
    }

    // 2) network, then store
    let Ok(_turn) = turns.acquire_owned().await else { return };
    let bytes = match http.get(&url).send().await {
        Ok(resp) if resp.status().is_success() => match crate::http::body(resp, crate::http::MAX_IMAGE).await {
            Ok(b) => b,
            Err(_) => return,
        },
        _ => return,
    };
    if decode_and_send(&url, bytes.clone(), &ev).await {
        log::trace!("cover downloaded");
        if let Some(path) = path {
            let _ = tokio::task::spawn_blocking(move || {
                let _ = crate::fsx::write_cache(&path, &bytes);
                // now and then, see that the folder stays within its bound
                if COVERS_WRITTEN.fetch_add(1, std::sync::atomic::Ordering::Relaxed) % 256 == 255 {
                    prune_cover_cache();
                }
            })
            .await;
        }
    }
}

/// Covers are a few hundred kB; anything far bigger is not one.
const MAX_IMAGE_BYTES: u64 = 16 * 1024 * 1024;

/// Decode on a blocking thread: decoding takes milliseconds of CPU and would stall the few
/// threads that drive all network requests.
async fn decode_and_send(url: &str, bytes: Vec<u8>, ev: &Sender<Ev>) -> bool {
    let (url, ev) = (url.to_string(), ev.clone());
    tokio::task::spawn_blocking(move || send_image(&url, &bytes, &ev)).await.unwrap_or(false)
}

/// Decode and forward an image; false if the bytes are not a usable image.
fn send_image(url: &str, bytes: &[u8], ev: &Sender<Ev>) -> bool {
    let Some(rgba) = decode_cover(bytes) else { return false };
    let (width, height) = rgba.dimensions();
    let _ = ev.send(Ev::Image { url: url.to_string(), width: width as usize, height: height as usize, rgba: rgba.into_raw() });
    true
}

/// The error comes from having no connection (not from TIDAL refusing something).
pub fn is_offline(error: &anyhow::Error) -> bool {
    error.chain().any(|e| e.downcast_ref::<reqwest::Error>().is_some_and(|e| e.is_connect() || e.is_timeout()))
}

/// Without a connection, or with one that broke off before the answer was complete.
fn is_cut_off(error: &anyhow::Error) -> bool {
    error.chain().any(|e| {
        let is_unanswered = e.downcast_ref::<reqwest::Error>().is_some_and(|e| !e.is_builder() && !e.is_redirect());
        is_unanswered || e.downcast_ref::<serde_json::Error>().is_some_and(serde_json::Error::is_eof)
    })
}

fn send_error(ev: &Sender<Ev>, error: &anyhow::Error) {
    send_failure(ev, error, Ev::Error);
}

/// `failed` makes the event from what the user gets to read.
fn send_failure(ev: &Sender<Ev>, error: &anyhow::Error, failed: impl FnOnce(String) -> Ev) {
    log::warn!("network error: {}", crate::http::describe(error));
    if is_offline(error) {
        let _ = ev.send(Ev::Offline);
    }
    if crate::tidal::is_session_expired(error) {
        let _ = ev.send(Ev::SessionExpired);
        return;
    }
    let _ = ev.send(failed(crate::http::redact(&error.to_string())));
}

fn tracks_failed(uuid: String) -> impl FnOnce(String) -> Ev {
    |message| Ev::TracksFailed { uuid, message }
}

#[cfg(test)]
mod failure_tests {
    use super::{send_failure, tracks_failed, Ev};

    #[test]
    fn a_failed_list_is_told_once() {
        let told = |error: anyhow::Error| {
            let (sender, events) = std::sync::mpsc::channel();
            send_failure(&sender, &error, tracks_failed("a".into()));
            events.try_iter().collect::<Vec<Ev>>()
        };
        assert!(matches!(&told(anyhow::anyhow!("no route"))[..], [Ev::TracksFailed { uuid, message }] if uuid == "a" && message == "no route"));
        assert!(matches!(&told(crate::tidal::SessionExpired.into())[..], [Ev::SessionExpired]));
    }
}

#[cfg(test)]
mod lyrics_tests {
    use super::{load_user, read_only, AtomicU64, Cmd, Ev, Net, Prepared, Wanted};
    use crate::streaming_right::StreamingRight;
    use crate::tidal::test_server::{client, serve};

    #[test]
    fn a_failed_request_for_lyrics_or_credits_says_so() {
        for (status, is_answer) in [(200, true), (404, true), (500, false)] {
            let (address, _) = serve(move |_| (status, "{}".into()));
            let (sender, events) = std::sync::mpsc::channel();
            let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
            runtime.block_on(read_only(client(&address), Cmd::LoadTrackInfo { track_id: 7 }, sender, &Prepared::default(), &StreamingRight::none(), 0, &AtomicU64::default()));
            let told = events.try_iter().map(|ev| match ev {
                Ev::Lyrics { lyrics, .. } => ("lyrics", lyrics.is_some()),
                Ev::Credits { groups, .. } => ("credits", groups.is_some()),
                _ => ("another", false),
            });
            assert_eq!(told.collect::<Vec<_>>(), [("lyrics", is_answer), ("credits", is_answer)], "{status}");
        }
    }

    #[test]
    fn a_failed_home_is_reported() {
        let told = |status: u16, command: Cmd| {
            let (address, _) = serve(move |_| (status, "{}".into()));
            let (sender, events) = std::sync::mpsc::channel();
            let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
            let mut client = client(&address);
            match command {
                Cmd::LoadUser => runtime.block_on(load_user(&mut client, &sender, 1, &Default::default())),
                other => runtime.block_on(read_only(client, other, sender, &Prepared::default(), &StreamingRight::none(), 0, &AtomicU64::default())),
            }
            events.try_iter().collect::<Vec<Ev>>()
        };
        assert!(matches!(&told(500, Cmd::LoadHome)[..], [Ev::HomeFailed]));
        assert!(matches!(&told(200, Cmd::LoadHome)[..], [Ev::Home(sections)] if sections.is_empty()));
        assert!(matches!(&told(500, Cmd::LoadUser)[..], [Ev::Error(_), Ev::HomeFailed, Ev::SavedUnknown]), "without a session nobody asks for Home or what is saved");
    }

    #[test]
    fn a_request_to_a_dead_lrclib_task_is_not_taken() {
        let (mut net, ..) = Net::silent();
        let (wanted, task) = tokio::sync::watch::channel(Wanted::default());
        net.word_lyrics = Some(wanted);
        let ask = || Cmd::WordLyrics { track_id: 7, ask: crate::lrclib::Ask { title: "a".into(), artist: "b".into(), album: None, seconds: 1 } };
        assert!(net.send(ask()));
        drop(task);
        assert!(!net.send(ask()));
    }
}

#[cfg(test)]
mod waveform_tests {
    use super::{read_only, worker, AtomicU64, Cmd, Ev, Prepared, Purpose};
    use crate::manifest::Source;
    use crate::model::StreamInfo;
    use crate::streaming_right::second_device::{Do, State, Tidal};
    use crate::streaming_right::StreamingRight;
    use crate::tidal::test_server::{client, playback_info, serve};
    use std::sync::mpsc;
    use std::time::Duration;

    fn runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap()
    }

    fn answers(address: &str, prepared: &Prepared) -> Vec<Ev> {
        let (sender, events) = mpsc::channel();
        let mut client = client(address);
        let tokens = sender.clone();
        client.on_tokens(std::sync::Arc::new(move |new| {
            let _ = tokens.send(Ev::Tokens(new));
        }));
        runtime().block_on(read_only(client, Cmd::ResolveEnvelope { track_id: 7 }, sender, prepared, &StreamingRight::none(), 0, &AtomicU64::default()));
        events.try_iter().collect()
    }

    #[test]
    fn a_failed_stream_says_whether_the_connection_was_lost() {
        let failure = |address: &str| {
            let (sender, events) = mpsc::channel();
            let resolve = Cmd::ResolveTrack { track_id: 7, preload: false, request: 1, by_hand: false };
            runtime().block_on(read_only(client(address), resolve, sender, &Prepared::default(), &StreamingRight::none(), 0, &AtomicU64::default()));
            match events.try_iter().last() {
                Some(Ev::StreamFailed { track_id: 7, is_lost, .. }) => is_lost,
                _ => panic!("no failure"),
            }
        };
        assert!(failure("http://127.0.0.1:1"));
        assert!(!failure(&serve(|_| (404, "{}".into())).0));
    }

    #[test]
    fn a_waveform_request_leaves_prepared_alone() {
        let (audio, fetched) = serve(|_| (200, String::new()));
        let low = Source::File(format!("{audio}/low.mp4"));
        let (address, seen) = serve(move |_| (200, playback_info(&format!("{audio}/low.mp4"), "NONE")));
        let best = Source::File("https://a.example/best.flac".into());
        for known in [None, Some(best)] {
            let prepared = Prepared::default();
            if let Some(source) = known.clone() {
                prepared.put(7, StreamInfo { source, ..StreamInfo::default() });
            }
            let told = answers(&address, &prepared);
            assert!(matches!(&told[..], [Ev::EnvelopeStream { track_id: 7, info }] if info.source == low));
            assert_eq!(prepared.get(7).map(|info| info.source), known);
        }
        assert_eq!(seen.lock().unwrap().len(), 2);
        std::thread::sleep(Duration::from_millis(300));
        assert!(fetched.lock().unwrap().is_empty(), "the connection was warmed");
    }

    #[test]
    fn its_failure_is_silent() {
        for (status, refused) in [(404, false), (500, false), (429, true), (403, true)] {
            let (address, _) = serve(move |_| (status, "{}".into()));
            let told = answers(&address, &Prepared::default());
            assert!(matches!(&told[..], [Ev::EnvelopeFailed { track_id: 7, is_refused, is_lost: false }] if *is_refused == refused), "{status}");
        }
        // a 403 can be about this song alone
        for (body, refused) in [(r#"{"subStatus":4033}"#, false), (r#"{"subStatus":1002}"#, true)] {
            let (address, _) = serve(move |_| (403, body.into()));
            let told = answers(&address, &Prepared::default());
            assert!(matches!(&told[..], [Ev::EnvelopeFailed { track_id: 7, is_refused, is_lost: false }] if *is_refused == refused), "{body}");
        }
        // the sign-in is refused, and so is its renewal
        let (address, seen) = serve(|line| if line.contains("/token") { (400, r#"{"error":"invalid_grant"}"#.into()) } else { (401, "{}".into()) });
        let told = answers(&address, &Prepared::default());
        assert!(matches!(&told[..], [Ev::EnvelopeFailed { track_id: 7, is_refused: false, is_lost: false }]));
        assert_eq!(seen.lock().unwrap().len(), 2);
    }

    #[test]
    fn a_lost_connection_is_not_the_fault_of_the_song() {
        let hangs_up = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let hangs_up_at = hangs_up.local_addr().unwrap();
        std::thread::spawn(move || hangs_up.incoming().for_each(drop));
        let (cut_off, _) = serve(|_| (200, r#"{"manifest": "#.into()));
        for address in ["http://127.0.0.1:1".into(), format!("http://{hangs_up_at}"), cut_off] {
            let told = answers(&address, &Prepared::default());
            assert!(matches!(&told[..], [Ev::EnvelopeFailed { track_id: 7, is_refused: false, is_lost: true }]), "{address}");
        }
        // an encrypted song, one without a stream, and an answer nobody can read
        for body in [playback_info("https://a.example/a.mp4", "OLD_AES"), "{}".into(), "<html>".into()] {
            let (address, _) = serve(move |_| (200, body.clone()));
            let told = answers(&address, &Prepared::default());
            assert!(matches!(&told[..], [Ev::EnvelopeFailed { track_id: 7, is_refused: false, is_lost: false }]));
        }
    }

    #[test]
    fn a_refused_renewal_counts_as_a_refusal() {
        for status in [429, 403] {
            let (address, seen) = serve(move |line| (if line.contains("/token") { status } else { 401 }, "{}".into()));
            let told = answers(&address, &Prepared::default());
            assert!(matches!(&told[..], [Ev::EnvelopeFailed { track_id: 7, is_refused: true, .. }]), "{status}");
            assert_eq!(seen.lock().unwrap().len(), 2);
        }
    }

    #[test]
    fn a_song_after_a_silent_failure_still_tells_that_the_session_expired() {
        let (address, _) = serve(|line| if line.contains("/token") { (400, "invalid_grant".into()) } else { (401, "{}".into()) });
        let (client, prepared) = (client(&address), Prepared::default());
        let (sender, events) = mpsc::channel();
        runtime().block_on(async {
            let right = StreamingRight::none();
            read_only(client.clone(), Cmd::ResolveEnvelope { track_id: 7 }, sender.clone(), &prepared, &right, 0, &AtomicU64::default()).await;
            read_only(client.clone(), Cmd::ResolveTrack { track_id: 7, preload: false, request: 1, by_hand: false }, sender, &prepared, &right, 0, &AtomicU64::default()).await;
        });
        let told: Vec<Ev> = events.try_iter().collect();
        assert!(matches!(&told[..], [Ev::EnvelopeFailed { is_refused: false, .. }, Ev::SessionExpired, Ev::StreamFailed { track_id: 7, .. }]));
    }

    #[test]
    fn a_renewed_sign_in_is_still_saved() {
        let (address, seen) = serve(|line| {
            if line.contains("/token") {
                (200, r#"{"access_token":"new","refresh_token":"next"}"#.into())
            } else {
                (401, "{}".into())
            }
        });
        let told = answers(&address, &Prepared::default());
        assert!(matches!(&told[..], [Ev::Tokens(new), Ev::EnvelopeFailed { is_refused: false, .. }] if new.access_token == "new" && new.refresh_token == "next"));
        assert_eq!(seen.lock().unwrap().len(), 3);
    }

    /// What comes of a command, with the tries for a stream, their qualities, the claims and the connections.
    fn with_a_second_device(claims_needed: usize, by_hand: bool, cmd: Cmd, prepared: &Prepared) -> (Vec<Ev>, [usize; 4]) {
        let tidal = Tidal::new(State { claims_needed, is_elsewhere: true, ..State::default() });
        let (sender, events) = mpsc::channel();
        let is_song = matches!(cmd, Cmd::ResolveTrack { preload: false, .. });
        let is_there = |state: &State| state.claims.len() >= usize::from(by_hand) && (!is_song || state.requests.iter().any(|line| line.starts_with("GET /socket?")));
        runtime().block_on(async {
            let right = StreamingRight::spawn(client(&tidal.address), sender.clone());
            if by_hand {
                right.claim();
            }
            read_only(client(&tidal.address), cmd, sender, prepared, &right, 0, &AtomicU64::default()).await;
            // nobody has waited for these
            for _ in 0..1000 {
                if tidal.get(|state| is_there(state)) {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        });
        let mut tries = tidal.get(|state| state.requests.clone());
        tries.retain(|line| line.contains("/playbackinfopostpaywall"));
        let all = tries.len();
        tries.sort();
        tries.dedup();
        (events.try_iter().collect(), [all, tries.len(), tidal.get(|state| state.claims.len()), tidal.asked("GET /socket?")])
    }

    #[test]
    fn a_song_that_the_user_starts_is_taken_from_another_device() {
        let song = || Cmd::ResolveTrack { track_id: 7, preload: false, request: 5, by_hand: true };
        let (told, counts) = with_a_second_device(1, true, song(), &Prepared::default());
        assert!(matches!(&told[..], [Ev::Stream { track_id: 7, preload: false, .. }]));
        assert!(counts == [2, 1, 1, 1] || counts == [1, 1, 1, 1], "{counts:?}");
        // the first claim does not help
        let (told, counts) = with_a_second_device(2, true, song(), &Prepared::default());
        assert!(matches!(&told[..], [Ev::Stream { track_id: 7, preload: false, .. }]));
        assert_eq!(counts, [3, 1, 2, 2]);
        // and none does
        let (told, counts) = with_a_second_device(9, true, song(), &Prepared::default());
        assert!(matches!(&told[..], [Ev::NoRight { track_id: 7, purpose: Purpose::Song { request: 5 } }]));
        assert_eq!(counts, [3, 1, 2, 2]);
    }

    #[test]
    fn nothing_but_the_user_claims_the_right() {
        let track_id = 7;
        for (cmd, wanted) in [
            (Cmd::ResolveTrack { track_id, preload: false, request: 1, by_hand: false }, Purpose::Song { request: 1 }),
            (Cmd::ResolveTrack { track_id, preload: true, request: 0, by_hand: false }, Purpose::Preload),
            (Cmd::Prepare { track_id }, Purpose::Prepare),
            (Cmd::ResolveEnvelope { track_id }, Purpose::Waveform),
            (Cmd::ResolveDownload { track_id, quality: "HIGH".into() }, Purpose::Download),
        ] {
            let (told, counts) = with_a_second_device(1, false, cmd, &Prepared::default());
            assert!(matches!(&told[..], [Ev::NoRight { track_id: 7, purpose }] if *purpose == wanted), "{wanted:?}");
            // a song that plays listens for other devices
            assert_eq!(counts, [1, 1, 0, usize::from(wanted == Purpose::Song { request: 1 })], "{wanted:?}");
        }
    }

    #[test]
    fn a_preview_claims_nothing_and_is_told_apart_from_playback() {
        let ask = || Cmd::ResolveAudition { track_id: 7 };
        let (told, counts) = with_a_second_device(1, false, ask(), &Prepared::default());
        assert!(matches!(&told[..], [Ev::AuditionFailed { track_id: 7, is_elsewhere: true, .. }]));
        assert_eq!(counts, [1, 1, 0, 0]);
        // the user's own claim is still open, and the preview leaves it alone
        let prepared = Prepared::default();
        prepared.put(7, StreamInfo::default());
        let (told, counts) = with_a_second_device(1, false, ask(), &prepared);
        assert!(matches!(&told[..], [Ev::AuditionStream { track_id: 7, .. }]));
        assert_eq!(counts, [0, 0, 0, 0]);
    }

    #[test]
    fn a_prepared_song_is_claimed_as_well() {
        for by_hand in [true, false] {
            let prepared = Prepared::default();
            prepared.put(7, StreamInfo::default());
            let (told, counts) = with_a_second_device(1, by_hand, Cmd::ResolveTrack { track_id: 7, preload: false, request: 1, by_hand: false }, &prepared);
            assert!(matches!(&told[..], [Ev::Stream { track_id: 7, .. }]));
            assert_eq!(counts, [0, 0, usize::from(by_hand), 1]);
        }
    }

    #[test]
    fn a_song_waits_for_no_claim_while_no_other_device_plays() {
        for is_dead in [false, true] {
            let tidal = Tidal::new(State { holds: !is_dead, ..State::default() });
            let (sender, events) = mpsc::channel();
            let (commands, queue) = tokio::sync::mpsc::channel(64);
            let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
            rt.spawn(worker(client(&tidal.address), queue, commands.clone(), sender, Prepared::default(), Default::default(), Default::default()));
            if is_dead {
                assert!(commands.try_send(Cmd::Claim).is_ok());
                tidal.until("the first claim", |state| state.claims.len() == 1);
                tidal.goes_deaf();
            }
            let (claims, began) = (usize::from(is_dead), std::time::Instant::now());
            assert!(commands.try_send(Cmd::Claim).is_ok());
            assert!(commands.try_send(Cmd::ResolveTrack { track_id: 7, preload: false, request: 1, by_hand: false }).is_ok());
            assert!(matches!(events.recv_timeout(Duration::from_secs(10)), Ok(Ev::Stream { track_id: 7, .. })));
            assert!(began.elapsed() < Duration::from_secs(3), "dead: {is_dead}");
            assert_eq!(tidal.get(|state| state.claims.len()), claims, "dead: {is_dead}");
            assert_eq!(tidal.asked("GET /socket?"), claims);
            // and it goes out all the same
            tidal.get(|state| state.holds = false);
            tidal.until("the claim", |state| state.claims.len() == claims + 1);
            rt.shutdown_background();
        }
    }

    /// Music goes on over a connection that died in the meantime, breaks off at once and is loaded again.
    #[test]
    fn a_song_that_is_loaded_again_waits_for_the_claim_of_the_user() {
        let tidal = Tidal::new(State { claims_needed: 1, is_elsewhere: true, ..State::default() });
        let (sender, events) = mpsc::channel();
        runtime().block_on(async {
            let right = StreamingRight::spawn(client(&tidal.address), sender.clone());
            right.listen();
            while tidal.get(|state| state.open) == 0 {
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
            tidal.goes_deaf();
            right.claim();
            let song = Cmd::ResolveTrack { track_id: 7, preload: false, request: 1, by_hand: false };
            read_only(client(&tidal.address), song, sender, &Prepared::default(), &right, 0, &AtomicU64::default()).await;
        });
        let told: Vec<Ev> = events.try_iter().collect();
        assert!(matches!(&told[..], [Ev::Stream { track_id: 7, .. }]), "no stream");
        assert_eq!(tidal.get(|state| state.claims.len()), 1);
    }

    /// The phone takes the right while the connection that would tell of it is down.
    #[test]
    fn only_the_user_repeats_a_claim_that_has_arrived() {
        for (by_hand, claims) in [(false, 1), (true, 2)] {
            let tidal = Tidal::new(State { claims_needed: 2, ..State::default() });
            let (sender, events) = mpsc::channel();
            runtime().block_on(async {
                let right = StreamingRight::spawn(client(&tidal.address), sender.clone());
                right.claim();
                while tidal.get(|state| (state.claims.len(), state.pings)) != (1, 1) {
                    tokio::time::sleep(Duration::from_millis(2)).await;
                }
                // the answer to the ping
                tokio::time::sleep(Duration::from_millis(100)).await;
                tidal.get(|state| {
                    state.is_elsewhere = true;
                    state.next.push(Do::HangUp);
                });
                let song = Cmd::ResolveTrack { track_id: 7, preload: false, request: 1, by_hand };
                read_only(client(&tidal.address), song, sender, &Prepared::default(), &right, 0, &AtomicU64::default()).await;
            });
            let told: Vec<Ev> = events.try_iter().collect();
            assert_eq!((matches!(told[..], [Ev::Stream { .. }]), tidal.get(|state| state.claims.len())), (by_hand, claims), "by hand: {by_hand}");
        }
    }

    #[test]
    fn a_song_that_goes_on_claims_and_the_sign_out_ends_it() {
        let tidal = Tidal::new(State::default());
        let (sender, _events) = mpsc::channel();
        let (commands, queue) = tokio::sync::mpsc::channel(64);
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
        rt.spawn(worker(client(&tidal.address), queue, commands.clone(), sender, Prepared::default(), Default::default(), Default::default()));
        assert!(commands.try_send(Cmd::Claim).is_ok());
        tidal.until("the claim", |state| state.claims.len() == 1);
        // an answer that is still to come from TIDAL shows that there is a connection after all
        for _ in 0..500 {
            assert!(commands.try_send(Cmd::Online(false)).is_ok());
            std::thread::sleep(Duration::from_millis(20));
            if tidal.get(|state| state.open) == 0 {
                break;
            }
        }
        assert_eq!(tidal.get(|state| state.open), 0, "no connection offline");
        assert!(commands.try_send(Cmd::Online(true)).is_ok());
        tidal.until("a connection online", |state| state.open == 1);
        assert!(commands.try_send(Cmd::Logout).is_ok());
        tidal.until("no connection without a sign-in", |state| state.open == 0);
        assert_eq!(tidal.get(|state| state.claims.len()), 1);
        rt.shutdown_background();
    }

    #[test]
    fn a_song_does_not_wait_for_waveforms() {
        let gate = std::sync::Arc::new(std::sync::RwLock::new(()));
        let closed = gate.write().unwrap();
        let waiting = gate.clone();
        let (address, seen) = serve(move |line| {
            if line.contains("audioquality=LOW&") {
                drop(waiting.read());
            }
            (200, playback_info("https://a.example/a.flac", "NONE"))
        });
        let (sender, events) = mpsc::channel();
        let (commands, queue) = tokio::sync::mpsc::channel(64);
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
        rt.spawn(worker(client(&address), queue, commands.clone(), sender, Prepared::default(), Default::default(), Default::default()));
        for track_id in 0..super::PARALLEL_READS as u64 {
            assert!(commands.try_send(Cmd::ResolveEnvelope { track_id }).is_ok());
        }
        let began = std::time::Instant::now();
        while seen.lock().unwrap().len() < super::PARALLEL_READS {
            assert!(began.elapsed() < Duration::from_secs(10), "the waveforms were not asked for");
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(commands.try_send(Cmd::ResolveTrack { track_id: 100, preload: false, request: 1, by_hand: false }).is_ok());
        assert!(matches!(events.recv_timeout(Duration::from_secs(10)), Ok(Ev::Stream { track_id: 100, .. })));
        drop(closed);
        assert!(matches!(events.recv_timeout(Duration::from_secs(10)), Ok(Ev::EnvelopeStream { .. })));
        rt.shutdown_background();
    }
}

#[cfg(test)]
mod word_lyrics_tests {
    use super::{Cmd, Ev, Net};
    use crate::lrclib::{Answer, Ask, Client};
    use crate::tidal::test_server::{client, playback_info, serve, Seen};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{mpsc, Arc};
    use std::time::{Duration, Instant};

    const PATIENCE: Duration = Duration::from_secs(3);

    /// A TIDAL that has streams but never answers a like, and an LRCLIB that says `status` once it `may_answer`.
    struct Test {
        net: Net,
        may_answer: Arc<AtomicBool>,
        asked: Seen,
        asked_tidal: Seen,
    }

    impl Test {
        fn new() -> Self {
            Self::with_status(404)
        }

        fn with_status(status: u16) -> Self {
            let may_answer = Arc::new(AtomicBool::new(false));
            let is_open = may_answer.clone();
            let (lrclib, asked) = serve(move |_| {
                let began = Instant::now();
                while !is_open.load(Ordering::Relaxed) && began.elapsed() < 2 * PATIENCE {
                    std::thread::sleep(Duration::from_millis(1));
                }
                (status, "{}".into())
            });
            let (tidal, asked_tidal) = serve(|line| {
                if line.contains("/favorites/") {
                    std::thread::sleep(3 * PATIENCE);
                }
                (200, playback_info("https://a.example/a.flac", "NONE"))
            });
            let (sender, events) = mpsc::channel();
            let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
            let mut tidal = client(&tidal);
            tidal.user_id = Some(1);
            Self { net: Net::with_clients(rt, tidal, Client::at(&lrclib), sender, events), may_answer, asked, asked_tidal }
        }

        #[track_caller]
        fn send(&self, cmd: Cmd) {
            assert!(self.net.send(cmd), "it was not taken");
        }

        fn ask_with(&self, track_id: u64, album: Option<&str>) {
            let ask = Ask { title: format!("song{track_id}"), artist: "a".into(), album: album.map(str::to_string), seconds: 100 };
            self.send(Cmd::WordLyrics { track_id, ask });
        }

        fn ask(&self, track_id: u64) {
            self.ask_with(track_id, None);
        }

        #[track_caller]
        fn wait_until(is_there: impl Fn() -> bool, what: &str) {
            let began = Instant::now();
            while !is_there() {
                assert!(began.elapsed() < PATIENCE, "{what}");
                std::thread::sleep(Duration::from_millis(5));
            }
        }

        #[track_caller]
        fn wait_for_requests(&self, count: usize) {
            Self::wait_until(|| self.asked.lock().unwrap().len() >= count, "LRCLIB was not asked");
        }

        #[track_caller]
        fn keep_tidal_busy(&self) {
            self.send(Cmd::SetLiked { track_id: 9, liked: true });
            Self::wait_until(|| self.asked_tidal.lock().unwrap().iter().any(|line| line.contains("/favorites/")), "TIDAL was not asked");
        }

        /// TIDAL's answer comes while LRCLIB still owes its own.
        #[track_caller]
        fn assert_tidal_answers(&self) {
            self.send(Cmd::ResolveTrack { track_id: 100, preload: false, request: 1, by_hand: false });
            assert!(matches!(self.net.rx.recv_timeout(PATIENCE), Ok(Ev::Stream { track_id: 100, .. })));
        }

        #[track_caller]
        fn assert_next_answer_is_for(&self, song: u64) {
            match self.net.rx.recv_timeout(PATIENCE) {
                Ok(Ev::WordLyrics { track_id, answer: Answer::Missing }) => assert_eq!(track_id, song),
                _ => panic!("no answer for {song}"),
            }
        }

        #[track_caller]
        fn assert_asked(&self, songs: &[&str]) {
            let titles: Vec<String> = self.asked.lock().unwrap().iter().map(|line| line.split(['=', '&']).nth(1).unwrap().to_string()).collect();
            assert_eq!(titles, songs);
        }
    }

    #[test]
    fn of_the_songs_that_wait_for_lrclib_only_the_newest_is_asked_and_tidal_does_not_wait() {
        let test = Test::new();
        test.ask(1);
        test.wait_for_requests(1);
        test.ask(2);
        test.ask(3);
        test.assert_tidal_answers();
        test.may_answer.store(true, Ordering::Relaxed);
        test.assert_next_answer_is_for(1);
        test.assert_next_answer_is_for(3);
        test.ask(4);
        test.assert_next_answer_is_for(4);
        test.assert_asked(&["song1", "song3", "song4"]);
    }

    #[test]
    fn a_withdrawn_song_is_not_asked_a_second_time_and_the_next_one_is_answered() {
        let test = Test::new();
        test.ask_with(1, Some("b"));
        test.wait_for_requests(1);
        test.send(Cmd::WithdrawWordLyrics);
        test.assert_tidal_answers();
        test.may_answer.store(true, Ordering::Relaxed);
        test.ask(2);
        test.assert_next_answer_is_for(2);
        test.assert_asked(&["song1", "song2"]);
    }

    #[test]
    fn a_song_that_waits_is_withdrawn_with_the_one_that_runs() {
        let test = Test::new();
        test.ask(1);
        test.wait_for_requests(1);
        test.ask(2);
        test.send(Cmd::WithdrawWordLyrics);
        test.assert_tidal_answers();
        test.may_answer.store(true, Ordering::Relaxed);
        test.ask(3);
        test.assert_next_answer_is_for(3);
        test.assert_asked(&["song1", "song3"]);
    }

    #[test]
    fn a_song_asked_for_right_after_a_withdrawal_is_answered_once() {
        let test = Test::new();
        test.ask(1);
        test.wait_for_requests(1);
        test.send(Cmd::WithdrawWordLyrics);
        test.ask(1);
        test.wait_for_requests(2);
        test.may_answer.store(true, Ordering::Relaxed);
        test.assert_next_answer_is_for(1);
        test.ask(2);
        test.assert_next_answer_is_for(2);
        test.assert_asked(&["song1", "song1", "song2"]);
    }

    /// One song is under way, and one waits.
    #[track_caller]
    fn assert_withdraws(test: &Test) {
        test.send(Cmd::WithdrawWordLyrics);
        test.may_answer.store(true, Ordering::Relaxed);
        test.ask(3);
        test.assert_next_answer_is_for(3);
        test.assert_asked(&["song1", "song3"]);
    }

    fn with_two_songs_and_a_busy_tidal() -> Test {
        let test = Test::new();
        test.ask_with(1, Some("b"));
        test.wait_for_requests(1);
        test.ask(2);
        test.assert_tidal_answers();
        test.keep_tidal_busy();
        test
    }

    #[test]
    fn a_withdrawal_does_not_wait_for_tidal() {
        assert_withdraws(&with_two_songs_and_a_busy_tidal());
    }

    #[test]
    fn a_withdrawal_needs_no_place_in_the_queue() {
        let test = with_two_songs_and_a_busy_tidal();
        let taken = (0..=super::QUEUED_COMMANDS).take_while(|_| test.net.send(Cmd::SetQuality("LOW".into()))).count();
        assert_eq!(taken, super::QUEUED_COMMANDS);
        assert_withdraws(&test);
    }

    #[test]
    fn a_wait_stays_after_a_withdrawal() {
        let test = Test::with_status(429);
        test.may_answer.store(true, Ordering::Relaxed);
        for song in [1, 2] {
            test.ask(song);
            let answer = test.net.rx.recv_timeout(PATIENCE);
            assert!(matches!(answer, Ok(Ev::WordLyrics { track_id, answer: Answer::Wait(_) }) if track_id == song));
            test.send(Cmd::WithdrawWordLyrics);
        }
        test.assert_asked(&["song1"]);
    }
}

#[cfg(test)]
pub(crate) mod change_tests {
    use super::{worker, Cmd, Ev, Net, Prepared};
    use crate::model::{Brake, Entry, LikedStamp, PutBack, RemovedSong, Saved, SavedKind, Song};
    use crate::tidal::test_server::{client, serve, serve_playlist, writes, Held, Seen};
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::{mpsc, Arc, Mutex};
    use std::time::{Duration, Instant};

    fn page(ids: &[u64], offset: usize, limit: usize) -> String {
        let items: Vec<_> = ids.iter().skip(offset).take(limit).map(|id| serde_json::json!({ "item": { "id": id, "title": "t", "duration": 1 } })).collect();
        serde_json::json!({ "items": items, "totalNumberOfItems": ids.len() }).to_string()
    }

    fn number(line: &str, name: &str) -> Option<usize> {
        line.split(['?', '&', ' ']).find_map(|part| part.strip_prefix(name)?.strip_prefix('=')?.parse().ok())
    }

    /// TIDAL with these liked songs, newest first.
    fn favorites(ids: Vec<u64>) -> (String, Seen) {
        serve(move |line| {
            if line.starts_with("GET /v1/users/1/favorites/tracks?") {
                (200, page(&ids, number(line, "offset").unwrap(), number(line, "limit").unwrap()))
            } else {
                (404, "{}".into())
            }
        })
    }

    /// What the worker answers to these commands, each sent after the one before was answered with
    /// an event that `ends` it.
    fn answers(address: &str, commands: Vec<Cmd>, ends: impl Fn(&Ev) -> bool) -> Vec<Ev> {
        let mut client = client(address);
        client.user_id = Some(1);
        let (sender, events) = mpsc::channel();
        let (queue, receiver) = tokio::sync::mpsc::channel(64);
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
        rt.spawn(worker(client, receiver, queue.clone(), sender, Prepared::default(), Default::default(), Default::default()));
        let mut told = Vec::new();
        for command in commands {
            assert!(queue.try_send(command).is_ok());
            loop {
                let event = events.recv_timeout(Duration::from_secs(10)).expect("an answer");
                let is_last = ends(&event);
                told.push(event);
                if is_last {
                    break;
                }
            }
        }
        rt.shutdown_background();
        told
    }

    /// A worker that stays, for more than one exchange with it.
    pub struct Wire {
        queue: tokio::sync::mpsc::Sender<Cmd>,
        events: mpsc::Receiver<Ev>,
        _rt: tokio::runtime::Runtime,
        /// The numbered commands that `run` has sent.
        sent: AtomicU64,
        /// As `Net` has it: the number of the last sign-out, set when that is sent.
        pub signed_out: Arc<AtomicU64>,
    }

    impl Wire {
        pub fn new(address: &str) -> Self {
            Self::of(client(address))
        }

        fn of(mut client: crate::tidal::TidalClient) -> Self {
            client.user_id = Some(1);
            let (sender, events) = mpsc::channel();
            let (queue, receiver) = tokio::sync::mpsc::channel(64);
            let cache = crate::cache::dir();
            let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).on_thread_start(move || crate::cache::use_dir(cache.clone())).enable_all().build().unwrap();
            let signed_out = Arc::<AtomicU64>::default();
            rt.spawn(worker(client, receiver, queue.clone(), sender, Prepared::default(), signed_out.clone(), Default::default()));
            Self { queue, events, _rt: rt, sent: AtomicU64::default(), signed_out }
        }

        /// Sends those of the commands that load or check a list or change the account (the others
        /// would reach for the real covers), and gives the answer to each list asked for.
        pub fn run(&self, commands: Vec<Cmd>) -> Vec<Ev> {
            let is_wanted = |event: &Ev| is_answer(event) || matches!(event, Ev::Removed { .. } | Ev::Deleted { .. });
            let mut answers = Vec::new();
            let mut is_changing = false;
            for command in commands.into_iter().filter(Cmd::is_numbered) {
                let is_list = command.is_list();
                is_changing |= command.is_numbered() && !is_list;
                assert!(self.queue.try_send(command).is_ok());
                self.sent.fetch_add(1, Ordering::Relaxed);
                if !is_list {
                    continue;
                }
                loop {
                    let event = self.events.recv_timeout(Duration::from_secs(10)).expect("an answer");
                    let is_last = is_answer(&event);
                    if is_wanted(&event) {
                        answers.push(event);
                    }
                    if is_last {
                        break;
                    }
                }
            }
            if is_changing {
                // a check behind the changes: whatever they say comes before its answer
                assert!(self.queue.try_send(Cmd::CheckPlaylists).is_ok());
                let behind = self.sent.fetch_add(1, Ordering::Relaxed) + 1;
                loop {
                    match self.events.recv_timeout(Duration::from_secs(10)).expect("an answer") {
                        Ev::Playlists(_, asked) if asked == behind => break,
                        Ev::CheckFailed { what, .. } if what == "playlists" => break,
                        event if is_wanted(&event) => answers.push(event),
                        _ => {}
                    }
                }
            }
            answers
        }
    }

    /// The `n`-th entry of the test server's playlist, counted from 1.
    fn entry(n: u64) -> Entry {
        Entry { track_id: n, item_id: Some(format!("e{n}").into()) }
    }

    fn plain(ids: impl IntoIterator<Item = u64>) -> Vec<Song> {
        ids.into_iter().map(|id| Song { id, is_video: false }).collect()
    }

    fn add(ids: impl IntoIterator<Item = u64>) -> Cmd {
        Cmd::AddToPlaylist { uuid: "p".into(), title: "X".into(), songs: plain(ids) }
    }

    fn remove(entries: Vec<Entry>) -> Cmd {
        Cmd::RemoveFromPlaylist { uuid: "p".into(), title: "X".into(), entries, order: Vec::new() }
    }

    fn shift(entries: Vec<Entry>, before: Option<Entry>) -> Cmd {
        Cmd::MoveInPlaylist { uuid: "p".into(), title: "X".into(), entries, before, order: Vec::new() }
    }

    fn put_back(before: Option<Entry>, ids: impl IntoIterator<Item = u64>) -> Cmd {
        let song = |id: u64| RemovedSong { entry: Entry { track_id: id, item_id: Some(format!("old{id}").into()) }, is_video: false, date_added: None };
        Cmd::PutBack { uuid: "p".into(), title: "X".into(), runs: vec![PutBack { before, songs: ids.into_iter().map(song).collect() }], order: Vec::new() }
    }

    fn is_change(line: &str) -> bool {
        !line.starts_with("GET ") && line.contains(" /v2/")
    }

    /// Each change takes a while, so that the ones behind it have to wait.
    fn slow_change(line: &str, _: &Held) -> Option<u16> {
        if is_change(line) {
            std::thread::sleep(Duration::from_millis(300));
        }
        None
    }

    fn cache_list(uuid: &str, ids: &[u64]) -> Cmd {
        Cmd::CacheList { uuid: uuid.into(), tracks: songs(ids) }
    }

    fn cached(uuid: &str) -> Option<Vec<u64>> {
        crate::cache::read::<Vec<crate::model::Track>>(&format!("tracks-{uuid}")).map(|tracks| tracks.iter().map(|t| t.id).collect())
    }

    #[test]
    fn writes_of_a_list_keep_their_order() {
        let _cache = crate::cache::test_dir();
        let wire = Wire::new("http://127.0.0.1:1");
        // a long list takes longer to write than the short one behind it
        let long: Vec<u64> = (1..=20_000).collect();
        wire.run(vec![cache_list("a", &long), cache_list("a", &[1, 2, 3]), Cmd::UncacheSongs { uuid: "a".into(), entries: vec![Entry { track_id: 2, item_id: None }] }]);
        assert_eq!(cached("a"), Some(vec![1, 3]));
    }

    #[test]
    fn nothing_is_cached_for_a_sign_in_that_is_over() {
        let _cache = crate::cache::test_dir();
        let wire = Wire::new("http://127.0.0.1:1");
        wire.run(vec![cache_list("before", &[1])]);
        assert_eq!(cached("before"), Some(vec![1]));
        // as `Net::send` does with a sign-out, before the worker gets to what was queued ahead of it
        // (commands 1 and 2 are those above with the harness's own behind them; the write below is 3)
        wire.signed_out.store(4, Ordering::Relaxed);
        wire.run(vec![cache_list("a", &[1])]);
        assert_eq!(cached("a"), None);
    }

    #[test]
    fn a_sign_out_clears_what_was_written_while_it_was_made() {
        let _cache = crate::cache::test_dir();
        let wire = Wire::new("http://127.0.0.1:1");
        // a write that had passed the check before the sign-out, and ended after the app's own clearing
        crate::cache::write("tracks-a", &*songs(&[1]));
        wire.run(vec![Cmd::Logout]);
        assert_eq!(cached("a"), None);
    }

    pub fn is_answer(event: &Ev) -> bool {
        matches!(event, Ev::LikedUnchanged(_) | Ev::LikedNothingNew { .. } | Ev::PlaylistTracks { .. } | Ev::Playlists(..) | Ev::Saved(..) | Ev::CheckFailed { .. } | Ev::TracksFailed { .. } | Ev::Error(_))
    }

    /// Takes new playlists and answers each load of songs with the status of `load`.
    fn takes_playlists(load: impl Fn() -> u16 + Send + Sync + 'static) -> String {
        let (address, _) = serve(move |line| {
            if line.starts_with("POST /v1/users/1/playlists") {
                (200, r#"{"uuid":"new"}"#.into())
            } else if line.starts_with("POST /v2/playlists/new/relationships/items") {
                (load(), "{}".into())
            } else {
                (404, "{}".into())
            }
        });
        address
    }

    #[test]
    fn a_long_playlist_in_the_making_holds_back_no_song() {
        let wire = Wire::new(&takes_playlists(slowly(200)));
        let song = Cmd::ResolveTrack { track_id: 7, preload: false, request: 1, by_hand: false };
        for command in [Cmd::ImportCreate { title: "Evening".into(), songs: plain(1..=120) }, song] {
            assert!(wire.queue.try_send(command).is_ok());
        }
        let first = std::iter::from_fn(|| wire.events.recv_timeout(Duration::from_secs(10)).ok()).find(|event| matches!(event, Ev::StreamFailed { .. } | Ev::Info(_)));
        assert!(matches!(first, Some(Ev::StreamFailed { track_id: 7, .. })), "the song had to wait");
    }

    fn slowly(status: u16) -> impl Fn() -> u16 {
        move || {
            std::thread::sleep(Duration::from_millis(500));
            status
        }
    }

    #[test]
    fn a_song_starts_while_an_album_is_added() {
        let (address, _, _) = serve_playlist(&[], slow_change);
        let wire = Wire::new(&address);
        let song = Cmd::ResolveTrack { track_id: 7, preload: false, request: 1, by_hand: false };
        for command in [add(1..=120), song] {
            assert!(wire.queue.try_send(command).is_ok());
        }
        let first = std::iter::from_fn(|| wire.events.recv_timeout(Duration::from_secs(10)).ok()).find(|event| matches!(event, Ev::StreamFailed { .. } | Ev::Info(_)));
        assert!(matches!(first, Some(Ev::StreamFailed { track_id: 7, .. })), "the song had to wait");
    }

    #[test]
    fn changes_of_playlists_keep_their_order() {
        let (address, seen, held) = serve_playlist(&[1, 2], |line, held| {
            // the first one takes the longest
            if is_change(line) && held.lock().unwrap().items.len() == 2 {
                std::thread::sleep(Duration::from_millis(500));
            }
            None
        });
        let wire = Wire::new(&address);
        wire.run(vec![add([3]), shift(vec![entry(3)], Some(entry(1))), remove(vec![entry(1)]), put_back(None, [1]), add([4])]);
        assert_eq!(writes(&seen), ["POST 3 SKIP", "PATCH e3 before e1", "DELETE e1", "POST 1 ADD", "POST 4 SKIP"]);
        assert_eq!(held.lock().unwrap().tracks(), [3, 2, 1, 4]);
    }

    #[test]
    fn a_change_that_breaks_does_not_keep_back_the_others() {
        let is_first = std::sync::atomic::AtomicBool::new(true);
        let (address, _, held) = serve_playlist(&[1], move |line, _| (is_change(line) && is_first.swap(false, Ordering::Relaxed)).then_some(401));
        let mut client = client(&address);
        client.on_tokens(Arc::new(|_| panic!("on purpose")));
        let wire = Wire::of(client);
        assert!(wire.queue.try_send(add([2])).is_ok() && wire.queue.try_send(add([3])).is_ok());
        let mut told = Vec::new();
        while !matches!(told.last(), Some(Ev::Playlists(..))) {
            told.push(wire.events.recv_timeout(Duration::from_secs(5)).expect("an answer"));
        }
        let [Ev::Error(broken), Ev::Info(message), Ev::PlaylistTracks { tracks, .. }, Ev::Playlists(..)] = &told[..] else { panic!("{} events", told.len()) };
        assert_eq!((broken.as_str(), message.as_str()), ("The playlist could not be changed (internal error)", "Added to “X”"));
        assert_eq!(tracks.len(), 2);
        assert_eq!(held.lock().unwrap().tracks(), [1, 3]);
        // nothing is left that a list would wait for
        assert!(matches!(wire.run(vec![Cmd::CheckPlaylists])[..], [Ev::Playlists(..)]));
    }

    #[test]
    fn the_page_is_put_right_after_a_change_that_breaks() {
        let (address, _, _) = serve_playlist(&[1], |line, _| line.starts_with("DELETE ").then_some(401));
        let mut client = client(&address);
        client.on_tokens(Arc::new(|_| panic!("on purpose")));
        let wire = Wire::of(client);
        assert!(wire.queue.try_send(remove(vec![entry(1)])).is_ok());
        let told: Vec<Ev> = std::iter::from_fn(|| wire.events.recv_timeout(Duration::from_secs(2)).ok()).collect();
        assert!(matches!(&told[..], [Ev::Error(_), Ev::PlaylistTracks { tracks, .. }, Ev::Playlists(..)] if tracks.len() == 1));
    }

    #[test]
    fn the_page_shows_a_change_that_tidal_shows_late() {
        let (address, _, held) = serve_playlist(&[1], |_, _| None);
        held.lock().unwrap().lag = 3;
        let told = answers(&address, vec![add([2])], |event| matches!(event, Ev::Playlists(..)));
        assert!(matches!(&told[..], [Ev::Info(_), Ev::PlaylistTracks { tracks, .. }, Ev::Playlists(..)] if tracks.len() == 2));
    }

    #[test]
    fn a_playlist_is_looked_at_once_more_some_time_after_its_changes() {
        for is_signed_out in [false, true] {
            let (address, _, _) = serve_playlist(&[1, 2, 3], |_, _| None);
            let mut client = client(&address);
            client.own_changes = Arc::new(crate::own_changes::OwnChanges::lasting(Duration::from_millis(500)));
            let wire = Wire::of(client);
            for n in 1..=2 {
                assert!(wire.queue.try_send(remove(vec![entry(n)])).is_ok());
                std::thread::sleep(Duration::from_millis(200));
            }
            if is_signed_out {
                wire.signed_out.store(9, Ordering::Relaxed);
            }
            let told = std::iter::from_fn(|| wire.events.recv_timeout(Duration::from_secs(1)).ok());
            assert_eq!(told.filter(|event| matches!(event, Ev::Settled { uuid } if uuid == "p")).count(), usize::from(!is_signed_out));
        }
    }

    /// As the app has it, with the test server in place of TIDAL.
    pub fn net_at(address: &str) -> Net {
        let mut client = client(address);
        client.user_id = Some(1);
        let (sender, events) = mpsc::channel();
        client.on_tokens(Arc::new({
            let sender = sender.clone();
            move |tokens| drop(sender.send(Ev::Tokens(tokens)))
        }));
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
        Net::with_clients(rt, client, crate::lrclib::Client::new().unwrap(), sender, events)
    }

    /// How long closing the app takes.
    fn closes(net: &Net, at_most: Duration) -> Duration {
        let began = Instant::now();
        net.finish_changes(at_most);
        began.elapsed()
    }

    #[test]
    fn closing_waits_for_changes_and_not_for_the_reading_after_them() {
        let slow = |line: &str, _: &Held| {
            std::thread::sleep(Duration::from_millis(if is_change(line) { 200 } else { 3000 }));
            None
        };
        let (address, seen, _) = serve_playlist(&[1, 2, 3], slow);
        let net = net_at(&address);
        assert!(closes(&net, Duration::from_secs(3)) < Duration::from_millis(100), "nothing waits");
        assert!(net.send(remove(vec![entry(1)])));
        // the list is being read
        let is_told = || net.rx.recv_timeout(Duration::from_secs(5)).is_ok_and(|event| matches!(event, Ev::Removed { .. }));
        assert!(is_told());
        // it is told a moment before it counts as made
        let began = Instant::now();
        while net.has_changes() {
            assert!(began.elapsed() < Duration::from_secs(1), "a list is only read");
            std::thread::yield_now();
        }
        assert!(closes(&net, Duration::from_secs(3)) < Duration::from_millis(100), "a list is only read");
        assert!(net.send(remove(vec![entry(2)])) && net.send(add([4])));
        let took = closes(&net, Duration::from_secs(3));
        assert_eq!(writes(&seen), ["DELETE e1", "DELETE e2", "POST 4 SKIP"]);
        assert!((400..1500).contains(&took.as_millis()), "{took:?}");
    }

    #[test]
    fn closing_waits_for_a_new_playlist() {
        let (address, seen, _) = serve_playlist(&[], slow_change);
        let net = net_at(&address);
        assert!(net.send(Cmd::ImportCreate { title: "Evening".into(), songs: plain([1, 2]) }));
        closes(&net, Duration::from_secs(3));
        assert_eq!(writes(&seen), ["POST 1,2 SKIP"]);
    }

    /// TIDAL that takes its time for each change. What it has taken: the first lines of the requests.
    fn takes_changes(status: impl Fn(usize) -> u16 + Send + Sync + 'static) -> (String, Seen) {
        let taken = Seen::default();
        let list = taken.clone();
        let (address, _) = serve(move |line| {
            if line.starts_with("GET ") {
                std::thread::sleep(Duration::from_secs(4));
                return (200, page(&[1], 0, 100));
            }
            std::thread::sleep(Duration::from_millis(200));
            let mut taken = list.lock().unwrap();
            taken.push(line.split([' ', '?']).take(2).collect::<Vec<_>>().join(" "));
            (status(taken.len()), "{}".into())
        });
        (address, taken)
    }

    #[test]
    fn closing_waits_for_a_like() {
        let (address, taken) = takes_changes(|_| 200);
        let net = net_at(&address);
        for (track_id, liked) in [(7, true), (8, false), (9, true)] {
            assert!(net.send(Cmd::SetLiked { track_id, liked }));
        }
        assert!(closes(&net, Duration::from_secs(3)) < Duration::from_secs(2));
        let tracks = "/v1/users/1/favorites/tracks";
        assert_eq!(*taken.lock().unwrap(), [format!("POST {tracks}"), format!("DELETE {tracks}/8"), format!("POST {tracks}")]);
        assert!(closes(&net, Duration::from_secs(3)) < Duration::from_millis(100), "nothing waits");
    }

    #[test]
    fn closing_waits_for_a_saved_album() {
        let (address, taken) = takes_changes(|_| 200);
        let net = net_at(&address);
        for (uuid, is_saved) in [("album:7", true), ("album:8", false), ("mix:m", true)] {
            assert!(net.send(set_saved(uuid, is_saved)));
        }
        assert!(closes(&net, Duration::from_secs(3)) < Duration::from_secs(2));
        assert_eq!(*taken.lock().unwrap(), ["POST /v1/users/1/favorites/albums", "DELETE /v1/users/1/favorites/albums/8", "PUT /v2/favorites/mixes/add"]);
    }

    #[test]
    fn reading_the_likes_again_is_not_waited_for() {
        let like = |track_id| Cmd::SetLiked { track_id, liked: true };
        for changes in [[like(7), like(8)], [set_saved("album:7", true), set_saved("album:8", true)]] {
            // the second one is behind the reading that follows the first
            let (address, taken) = takes_changes(|n| if n == 1 { 500 } else { 200 });
            let net = net_at(&address);
            for change in changes {
                assert!(net.send(change));
            }
            let took = closes(&net, Duration::from_secs(3));
            assert_eq!(taken.lock().unwrap().len(), 2);
            assert!(took < Duration::from_secs(2), "{took:?}");
        }
        // while the list is read, nothing is left to wait for
        for change in [like(7), set_saved("album:7", true)] {
            let (address, _) = takes_changes(|_| 500);
            let net = net_at(&address);
            assert!(net.send(change));
            assert!(std::iter::from_fn(|| net.rx.recv_timeout(Duration::from_secs(5)).ok()).any(|event| matches!(event, Ev::Error(_))));
            let began = Instant::now();
            while net.has_changes() {
                assert!(began.elapsed() < Duration::from_secs(1), "a list is only read");
                std::thread::yield_now();
            }
        }
    }

    #[test]
    fn closing_without_a_connection_waits_for_no_like() {
        // nothing listens there
        let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
        let net = net_at(&format!("http://{closed}"));
        for track_id in 1..=3 {
            assert!(net.send(Cmd::SetLiked { track_id, liked: true }));
        }
        // Windows takes about 2 s to refuse each of them
        assert!(closes(&net, Duration::from_secs(30)) < Duration::from_secs(20));
        assert!(!net.has_changes());
    }

    #[test]
    fn closing_does_not_wait_for_ever() {
        let (address, _, _) = serve_playlist(&[1], |_, _| {
            std::thread::sleep(Duration::from_secs(4));
            None
        });
        let net = net_at(&address);
        assert!(net.send(add([2])));
        let took = closes(&net, Duration::from_millis(300));
        assert!((300..1500).contains(&took.as_millis()), "{took:?}");
        assert!(closes(&net, Duration::from_millis(300)) < Duration::from_millis(100), "it has waited already");
    }

    #[test]
    fn a_sign_out_drops_the_changes_that_wait() {
        let (address, seen, _) = serve_playlist(&[], slow_change);
        let wire = Wire::new(&address);
        for id in 1..=3 {
            assert!(wire.queue.try_send(add([id])).is_ok());
        }
        let started = std::iter::repeat_with(|| std::thread::sleep(Duration::from_millis(5))).take(1000).any(|()| !writes(&seen).is_empty());
        assert!(started);
        // as `Net::send` does with a sign-out
        wire.signed_out.store(4, Ordering::Relaxed);
        assert!(wire.queue.try_send(Cmd::Logout).is_ok());
        assert!(wire.events.recv_timeout(Duration::from_secs(2)).is_err(), "what there is to say is about the account that is gone");
        assert_eq!(writes(&seen).len(), 1);
    }

    /// The lines of the requests that read a list, after the first change.
    fn reads(seen: &Seen) -> Vec<String> {
        let is_read = |line: &&str| line.starts_with("GET /v1/playlists/p/items?") || line.starts_with("GET /v1/users/1/playlists?");
        seen.lock().unwrap().iter().filter_map(|request| request.lines().next().filter(is_read)).map(|line| line.split('?').next().unwrap().to_string()).collect()
    }

    #[test]
    fn the_playlist_is_read_once_after_three_changes() {
        let (address, seen, _) = serve_playlist(&[], slow_change);
        let wire = Wire::new(&address);
        for id in 1..=3 {
            assert!(wire.queue.try_send(add([id])).is_ok());
        }
        let is_list = |event: &Ev| matches!(event, Ev::Playlists(..));
        let mut told = Vec::new();
        while !told.last().is_some_and(is_list) {
            told.push(wire.events.recv_timeout(Duration::from_secs(10)).expect("an answer"));
        }
        assert!(matches!(&told[..], [Ev::Info(_), Ev::Info(_), Ev::Info(_), Ev::PlaylistTracks { tracks, asked: 3, .. }, Ev::Playlists(_, 3)] if tracks.len() == 3));
        assert_eq!(reads(&seen), ["GET /v1/playlists/p/items", "GET /v1/users/1/playlists"]);
    }

    #[test]
    fn a_new_name_does_not_read_the_songs() {
        let rename = || Cmd::EditPlaylist { uuid: "p".into(), title: "Dawn".into(), description: String::new(), cover: None, remove_cover: false };
        let (songs, lists) = ("GET /v1/playlists/p/items", "GET /v1/users/1/playlists");
        // (the app takes no list that was asked for before its last change)
        for (commands, asked, wanted) in [(vec![rename()], None, vec![lists]), (vec![add([1]), rename()], Some(2), vec![songs, lists]), (vec![rename(), add([1])], Some(2), vec![songs, lists])] {
            let (address, seen, _) = serve_playlist(&[], |line, _| {
                if !line.starts_with("GET ") {
                    std::thread::sleep(Duration::from_millis(300));
                }
                None
            });
            let wire = Wire::new(&address);
            for command in commands {
                assert!(wire.queue.try_send(command).is_ok());
            }
            let told: Vec<Ev> = std::iter::from_fn(|| wire.events.recv_timeout(Duration::from_secs(10)).ok().filter(|event| !matches!(event, Ev::Playlists(..)))).collect();
            assert_eq!(told.iter().find_map(|event| if let Ev::PlaylistTracks { asked, .. } = event { Some(*asked) } else { None }), asked);
            assert_eq!(reads(&seen), wanted);
        }
    }

    #[test]
    fn a_list_asked_for_behind_a_change_shows_it() {
        let lists = |uuid: &str| [Cmd::LoadPlaylist { uuid: uuid.into() }, Cmd::RefreshPlaylist { uuid: uuid.into() }];
        for list in lists("p") {
            let (address, _, _) = serve_playlist(&[1], slow_change);
            let wire = Wire::new(&address);
            assert!(wire.queue.try_send(add([2])).is_ok() && wire.queue.try_send(list).is_ok());
            let answer = std::iter::from_fn(|| wire.events.recv_timeout(Duration::from_secs(10)).ok()).find(|event| matches!(event, Ev::PlaylistTracks { asked: 2, .. }));
            assert!(matches!(answer, Some(Ev::PlaylistTracks { tracks, .. }) if tracks.len() == 2));
        }
        // another one does not have to wait
        for list in lists("album:7") {
            let (address, _, _) = serve_playlist(&[1], slow_change);
            let wire = Wire::new(&address);
            assert!(wire.queue.try_send(add([2])).is_ok() && wire.queue.try_send(list).is_ok());
            assert!(matches!(wire.events.recv_timeout(Duration::from_secs(10)), Ok(Ev::TracksFailed { .. } | Ev::CheckFailed { .. })));
        }
    }

    #[test]
    fn the_list_of_playlists_waits_for_every_change() {
        let (address, seen, _) = serve_playlist(&[], slow_change);
        let wire = Wire::new(&address);
        assert!(wire.queue.try_send(add([1])).is_ok() && wire.queue.try_send(Cmd::CheckPlaylists).is_ok());
        let answer = std::iter::from_fn(|| wire.events.recv_timeout(Duration::from_secs(10)).ok()).find(|event| matches!(event, Ev::Playlists(_, 2)));
        assert!(answer.is_some());
        let seen = seen.lock().unwrap().clone();
        let at = |start: &str| seen.iter().position(|request| request.starts_with(start)).unwrap();
        assert!(at("POST /v2/playlists/p/relationships/items") < at("GET /v1/users/1/playlists"), "{seen:?}");
    }

    /// The first thing that is said of a change of the playlist `X`.
    fn said(address: &str, command: Cmd) -> String {
        let told = answers(address, vec![command], |event| matches!(event, Ev::Playlists(..)));
        match told.into_iter().next() {
            Some(Ev::Info(message) | Ev::Error(message)) => message,
            Some(Ev::Removed { title, entries, number, .. }) => format!("removed {} of {title}, {number}", entries.len()),
            Some(Ev::Moved { title, number }) => format!("moved in {title}, {number}"),
            _ => "nothing".into(),
        }
    }

    #[test]
    fn each_message_of_adding() {
        let there: Vec<_> = (1..=12).collect();
        for (track_ids, message) in [
            (20..=20, "Added to “X”"),
            (1..=1, "Already in “X”"),
            (20..=31, "Added 12 tracks to “X”"),
            (10..=21, "Added 9 tracks to “X”, 3 were already in it"),
            (12..=14, "Added 2 tracks to “X”, 1 was already in it"),
            (11..=13, "Added 1 track to “X”, 2 were already in it"),
            (1..=12, "All 12 tracks are already in “X”"),
        ] {
            assert_eq!(said(&serve_playlist(&there, |_, _| None).0, add(track_ids)), message);
        }
        for (left, message) in [(50, "Added only 50 of 120 tracks to “X”: HTTP 429 Too Many Requests: {}"), (0, "HTTP 429 Too Many Requests: {}")] {
            let (address, _, _) = serve_playlist(&[], move |line, held| (is_change(line) && held.lock().unwrap().items.len() == left).then_some(429));
            assert_eq!(said(&address, add(1..=120)), message);
        }
        // the first fifty were in it already
        let there: Vec<_> = (1..=50).collect();
        let changes = AtomicU64::new(0);
        let (address, _, _) = serve_playlist(&there, move |line, _| (is_change(line) && changes.fetch_add(1, Ordering::Relaxed) == 1).then_some(429));
        assert_eq!(said(&address, add(1..=120)), "Added only 0 of 120 tracks to “X”: HTTP 429 Too Many Requests: {}");
    }

    /// The playlist holds the songs 1 to 12, and TIDAL no longer has those from 90 to 99.
    fn with_gone_songs() -> String {
        let there: Vec<_> = (1..=12).collect();
        let (address, _, held) = serve_playlist(&there, |_, _| None);
        held.lock().unwrap().gone = (90..=99).collect();
        address
    }

    #[test]
    fn songs_that_are_gone_are_named() {
        for (track_ids, message) in [
            ([10, 11, 12].into_iter().chain(20..=27).chain([90]).collect::<Vec<_>>(), "Added 8 tracks to “X”, 3 were already in it, 1 is no longer on TIDAL"),
            ((20..=30).chain([90]).collect(), "Added 11 tracks to “X”, 1 is no longer on TIDAL"),
            ((20..=30).chain([90, 91]).collect(), "Added 11 tracks to “X”, 2 are no longer on TIDAL"),
            (vec![20, 90], "Added 1 track to “X”, 1 is no longer on TIDAL"),
            (vec![1, 90], "1 track is already in “X”, 1 is no longer on TIDAL"),
            (vec![1, 2, 90, 91], "2 tracks are already in “X”, 2 are no longer on TIDAL"),
            (vec![90], "It is no longer on TIDAL"),
            (vec![90, 91], "They are no longer on TIDAL"),
        ] {
            assert_eq!(said(&with_gone_songs(), add(track_ids)), message);
        }
        for (track_ids, message) in [
            (vec![20, 90, 21], "Back in “X”, 1 is no longer on TIDAL"),
            (vec![20, 90, 91], "Back in “X”, 2 are no longer on TIDAL"),
            (vec![90], "It is no longer on TIDAL"),
        ] {
            assert_eq!(said(&with_gone_songs(), put_back(None, track_ids)), message);
        }
    }

    #[test]
    fn a_new_playlist_names_the_songs_that_are_gone() {
        let new = |track_ids: Vec<u64>| {
            let (address, _, held) = serve_playlist(&[], |_, _| None);
            held.lock().unwrap().gone = vec![90, 91];
            match making(&address, track_ids).into_iter().next() {
                Some(Ev::Info(message) | Ev::Error(message)) => message,
                _ => "nothing".into(),
            }
        };
        assert_eq!(new((1..=11).chain([90]).collect()), "Playlist “Evening” created with 11 tracks, 1 is no longer on TIDAL");
        assert_eq!(new(vec![1, 90, 91]), "Playlist “Evening” created with 1 track, 2 are no longer on TIDAL");
    }

    #[test]
    fn what_goes_back_half_way_is_told() {
        for (left, message) in [(53, "Only 50 of 120 tracks are back in “X”: HTTP 429 Too Many Requests: {}"), (3, "HTTP 429 Too Many Requests: {}")] {
            let refuses = move |line: &str, held: &Held| (is_change(line) && held.lock().unwrap().items.len() == left).then_some(429);
            let (address, _, _) = serve_playlist(&[1, 2, 3], refuses);
            assert_eq!(said(&address, put_back(Some(entry(2)), 101..=220)), message);
        }
    }

    #[test]
    fn the_new_ids_of_what_is_back_are_told() {
        let new_ids = |refused: u64, ids: Vec<u64>| {
            let changes = AtomicU64::new(0);
            let (address, _, held) = serve_playlist(&[1, 2, 3], move |line, _| (is_change(line) && changes.fetch_add(1, Ordering::Relaxed) == refused).then_some(429));
            held.lock().unwrap().gone = vec![90];
            let told = answers(&address, vec![put_back(Some(entry(2)), ids)], |event| matches!(event, Ev::Playlists(..)));
            told.into_iter().find_map(|event| if let Ev::PutBack { ids, .. } = event { Some(ids) } else { None })
        };
        let pairs = |from: u64, to: u64, first: u64| (from..=to).map(|id| (format!("old{id}").into(), format!("e{}", id - from + first).into())).collect::<Vec<_>>();
        assert_eq!(new_ids(9, vec![90, 20, 21]), Some(pairs(20, 21, 4)));
        assert_eq!(new_ids(1, (101..=220).collect()), Some(pairs(101, 150, 4)));
        assert_eq!(new_ids(0, vec![20]), None);
    }

    #[test]
    fn each_message_of_the_other_changes() {
        let nameless = || Entry { track_id: 1, item_id: None };
        for (command, message) in [
            (remove(vec![entry(2)]), "removed 1 of X, 1"),
            // (TIDAL does not say that one of them was gone)
            (remove(vec![entry(2), entry(9), entry(3)]), "removed 3 of X, 1"),
            (remove(vec![nameless()]), "The playlist is still loading, try again in a moment"),
            (shift(vec![entry(3), entry(2)], Some(entry(1))), "moved in X, 1"),
            (shift(vec![entry(9)], None), "The playlist was changed elsewhere"),
            (shift(vec![entry(1)], Some(entry(9))), "The playlist was changed elsewhere"),
            (put_back(None, [4]), "Back in “X”"),
        ] {
            assert_eq!(said(&serve_playlist(&[1, 2, 3], |_, _| None).0, command), message);
        }
    }

    #[test]
    fn a_change_that_stops_half_way_says_so_and_reads_the_list_again() {
        let there: Vec<_> = (1..=130).collect();
        let asked = || (1..=120).map(entry).collect();
        for (command, message, left) in [
            (remove(asked()), "Removed only 50 of 120 tracks from “X”: HTTP 429 Too Many Requests: {}", 80),
            (shift(asked(), None), "Moved only 20 of 120 tracks in “X”: HTTP 429 Too Many Requests: {}", 130),
        ] {
            let changes = AtomicU64::new(0);
            let (address, _, held) = serve_playlist(&there, move |line, _| (is_change(line) && changes.fetch_add(1, Ordering::Relaxed) == 1).then_some(429));
            let told = answers(&address, vec![command], |event| matches!(event, Ev::Playlists(..)));
            let [Ev::Error(said), Ev::PlaylistTracks { tracks, .. }, Ev::Playlists(..)] = &told[..] else { panic!("{} events", told.len()) };
            assert_eq!((said.as_str(), tracks.len()), (message, left));
            assert_eq!(tracks.iter().map(|track| track.id).collect::<Vec<_>>(), held.lock().unwrap().tracks());
        }
    }

    /// What is told of a new playlist of these songs.
    fn making(address: &str, ids: impl IntoIterator<Item = u64>) -> Vec<Ev> {
        answers(address, vec![Cmd::ImportCreate { title: "Evening".into(), songs: plain(ids) }], |event| matches!(event, Ev::PlaylistsChanged))
    }

    #[test]
    fn a_new_playlist_says_how_many_tracks_it_has() {
        let address = takes_playlists(|| 200);
        for (track_ids, said) in [(vec![1], "with 1 track"), (vec![1, 2], "with 2 tracks")] {
            let told = making(&address, track_ids);
            assert!(matches!(&told[..], [Ev::Info(message), Ev::PlaylistsChanged] if *message == format!("Playlist “Evening” created {said}")), "{said}");
        }
    }

    #[test]
    fn a_playlist_that_stops_halfway_says_how_much_is_in_it() {
        let loads = AtomicU64::new(0);
        let address = takes_playlists(move || if loads.fetch_add(1, Ordering::Relaxed) == 2 { 404 } else { 200 });
        let told = making(&address, 1..=500);
        assert!(matches!(&told[..], [Ev::Error(message), Ev::PlaylistsChanged] if message.starts_with("Playlist “Evening” has only 100 of 500 tracks: HTTP 404")));
    }

    #[test]
    fn a_playlist_that_was_not_made_says_only_why() {
        let (address, _) = serve(|_| (404, "{}".into()));
        let told = making(&address, vec![1]);
        assert!(matches!(&told[..], [Ev::Error(message), Ev::PlaylistsChanged] if message.starts_with("HTTP 404")));
    }

    #[test]
    fn nothing_is_said_of_a_playlist_after_a_sign_out() {
        // the songs still go up, or are refused because the sign-in is gone
        for status in [200, 401] {
            let wire = Wire::new(&takes_playlists(slowly(status)));
            assert!(wire.queue.try_send(Cmd::ImportCreate { title: "Evening".into(), songs: plain([1]) }).is_ok());
            // as `Net::send` does with a sign-out
            wire.signed_out.store(2, Ordering::Relaxed);
            assert!(wire.events.recv_timeout(Duration::from_secs(2)).is_err(), "{status}");
        }
    }

    fn songs(ids: &[u64]) -> Arc<Vec<crate::model::Track>> {
        Arc::new(ids.iter().map(|&id| serde_json::from_value(serde_json::json!({ "id": id })).unwrap()).collect())
    }

    fn check(known: &[u64]) -> Cmd {
        Cmd::CheckLiked { known: Some(LikedStamp { newest: known.first().copied(), total: known.len() as u64 }), songs: songs(known), brake: Brake::default() }
    }

    /// The songs and the stamp that came, and the `limit` of each request.
    fn loaded(there: &[u64], command: Cmd) -> (Vec<u64>, Option<LikedStamp>, Vec<usize>) {
        let (address, seen) = favorites(there.to_vec());
        let told = answers(&address, vec![command], is_answer);
        let requests = seen.lock().unwrap().iter().map(|line| number(line, "limit").unwrap()).collect();
        match &told[..] {
            [Ev::PlaylistTracks { uuid, tracks, stamp, .. }] if uuid == "liked" => (tracks.iter().map(|t| t.id).collect(), *stamp, requests),
            _ => panic!("no list"),
        }
    }

    #[test]
    fn unchanged_liked_songs_cost_one_small_request() {
        let ids: Vec<u64> = (1..=250).rev().collect();
        let (address, seen) = favorites(ids.clone());
        let told = answers(&address, vec![check(&ids)], is_answer);
        assert!(matches!(&told[..], [Ev::LikedUnchanged(_)]));
        let seen = seen.lock().unwrap().clone();
        assert_eq!(seen.len(), 1, "{seen:?}");
        assert!(seen[0].contains("limit=1&") && seen[0].contains("order=DATE&orderDirection=DESC"), "{seen:?}");
    }

    #[test]
    fn a_full_load_says_what_it_was() {
        let ids: Vec<u64> = (1..=150).rev().collect();
        let (got, stamp, requests) = loaded(&ids, Cmd::LoadFavorites);
        assert_eq!((got, stamp, requests), (ids, Some(LikedStamp { newest: Some(150), total: 150 }), vec![100, 100]));
    }

    #[test]
    fn songs_added_on_top_cost_one_page() {
        let known: Vec<u64> = (1..=250).rev().collect();
        for added in [1u64, 3, 98] {
            let there: Vec<u64> = (1..=250 + added).rev().collect();
            let (got, stamp, requests) = loaded(&there, check(&known));
            assert_eq!(got, there, "{added}");
            assert_eq!(stamp, Some(LikedStamp { newest: Some(250 + added), total: 250 + added }));
            assert_eq!(requests, [1, 100], "{added}");
        }
    }

    #[test]
    fn a_first_song_and_a_short_list_are_joined_too() {
        for known in [vec![], vec![1], vec![2, 1]] {
            let there: Vec<u64> = [9].into_iter().chain(known.clone()).collect();
            let (got, _, requests) = loaded(&there, check(&known));
            assert_eq!((got, requests), (there, vec![1, 100]));
        }
    }

    #[test]
    fn anything_but_songs_on_top_loads_the_whole_list() {
        let known: Vec<u64> = (1..=150).rev().collect();
        let without = |gone: u64| known.iter().copied().filter(|&id| id != gone).collect::<Vec<u64>>();
        let on_top = |new: &[u64], rest: Vec<u64>| new.iter().copied().chain(rest).collect::<Vec<u64>>();
        for (what, there) in [
            ("one removed", without(10)),
            ("the newest removed", without(150)),
            ("one removed, one added", on_top(&[151], without(10))),
            ("one far down removed, two added", on_top(&[152, 151], without(1))),
            ("one near the top removed, two added", on_top(&[152, 151], without(149))),
            ("one liked again", on_top(&[10], without(10))),
            ("the newest liked again after one more", on_top(&[150, 151], without(150))),
            ("too many for a page", (1..=249).rev().collect()),
        ] {
            let (got, stamp, _) = loaded(&there, check(&known));
            assert_eq!(got, there, "{what}");
            assert_eq!(stamp.unwrap().total, there.len() as u64, "{what}");
        }
    }

    #[test]
    fn a_list_that_was_never_loaded_is_loaded() {
        let (got, _, requests) = loaded(&[2, 1], Cmd::CheckLiked { known: None, songs: songs(&[]), brake: Brake::default() });
        assert_eq!((got, requests), (vec![2, 1], vec![1, 100]));
    }

    fn checks() -> [(Cmd, &'static str); 4] {
        [(check(&[1]), "liked"), (Cmd::CheckPlaylists, "playlists"), (Cmd::CheckSaved, "saved"), (Cmd::RefreshPlaylist { uuid: "a".into() }, "a")]
    }

    /// A list of `there` songs of which TIDAL sends only the first `sent`, under the total `total`.
    fn cut(there: u64, sent: usize, total: u64) -> (String, Seen) {
        serve(move |line| {
            let ids: Vec<u64> = (1..=there).collect();
            let items: Vec<_> = ids.iter().take(sent).skip(number(line, "offset").unwrap()).take(number(line, "limit").unwrap()).map(|id| serde_json::json!({ "item": { "id": id, "title": "t", "duration": 1 } })).collect();
            (200, serde_json::json!({ "items": items, "totalNumberOfItems": total }).to_string())
        })
    }

    fn every_list() -> [Cmd; 3] {
        [Cmd::LoadFavorites, Cmd::LoadPlaylist { uuid: "a".into() }, Cmd::LoadPlaylist { uuid: "album:5".into() }]
    }

    #[test]
    fn a_list_with_a_page_missing_has_not_ended() {
        for sent in [0, 100, 200] {
            for command in every_list() {
                let (address, _) = cut(250, sent, 250);
                let told = answers(&address, vec![command], is_answer);
                assert!(matches!(&told[..], [Ev::TracksFailed { .. }]), "{sent}");
            }
        }
    }

    #[test]
    fn an_entry_that_cannot_be_read_counts_and_leaves_the_list_not_whole() {
        for unread in [serde_json::json!({ "item": null }), serde_json::json!({ "item": { "title": "no id" } })] {
            for command in every_list() {
                let unread = unread.clone();
                let (address, _) = serve(move |line| {
                    let items: Vec<_> = (0..150)
                        .skip(number(line, "offset").unwrap())
                        .take(number(line, "limit").unwrap())
                        .map(|id| match id {
                            3 => unread.clone(),
                            _ => serde_json::json!({ "item": { "id": id + 1, "title": "t", "duration": 1 } }),
                        })
                        .collect();
                    (200, serde_json::json!({ "items": items, "totalNumberOfItems": 150 }).to_string())
                });
                let told = answers(&address, vec![command], is_answer);
                assert!(matches!(&told[..], [Ev::PlaylistTracks { tracks, whole: false, .. }] if tracks.len() == 149));
            }
        }
    }

    #[test]
    fn a_list_that_ends_before_its_total_is_shown_but_is_not_whole() {
        for command in every_list() {
            let (address, _) = cut(250, 250, 251);
            let told = answers(&address, vec![command], is_answer);
            assert!(matches!(&told[..], [Ev::PlaylistTracks { tracks, whole: false, .. }] if tracks.len() == 250));
        }
    }

    #[test]
    fn a_total_that_moves_while_the_list_is_read_leaves_it_not_whole() {
        for command in every_list() {
            let (address, _) = serve(|line| {
                let offset = number(line, "offset").unwrap();
                let ids: Vec<u64> = (1..=if offset == 0 { 150 } else { 149 }).collect();
                let mut answer: serde_json::Value = serde_json::from_str(&page(&ids, offset, 100)).unwrap();
                answer["totalNumberOfItems"] = serde_json::json!(ids.len());
                (200, answer.to_string())
            });
            let told = answers(&address, vec![command], is_answer);
            assert!(matches!(&told[..], [Ev::PlaylistTracks { whole: false, .. }]));
        }
    }

    #[test]
    fn a_check_stamps_the_list_with_its_own_numbers() {
        let (address, _) = serve(|line| {
            let limit = number(line, "limit").unwrap();
            let mut answer: serde_json::Value = serde_json::from_str(&page(&[3, 2, 1], number(line, "offset").unwrap(), limit)).unwrap();
            if limit == 1 {
                answer["totalNumberOfItems"] = serde_json::json!(4);
            }
            (200, answer.to_string())
        });
        let told = answers(&address, vec![check(&[2, 1])], is_answer);
        let stamp = LikedStamp { newest: Some(3), total: 4 };
        assert!(matches!(&told[..], [Ev::PlaylistTracks { stamp: Some(s), .. }] if *s == stamp));
    }

    #[test]
    fn an_answer_for_the_sign_in_before_is_dropped() {
        let gate = Arc::new(std::sync::RwLock::new(()));
        let closed = gate.write().unwrap();
        let waiting = gate.clone();
        let (address, seen) = serve(move |line| {
            if line.contains("favorites") {
                drop(waiting.read());
            }
            (200, page(&[2, 1], number(line, "offset").unwrap_or(0), 100))
        });
        let mut client = client(&address);
        client.user_id = Some(1);
        let (sender, events) = mpsc::channel();
        let (queue, receiver) = tokio::sync::mpsc::channel(64);
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
        rt.spawn(worker(client, receiver, queue.clone(), sender, Prepared::default(), Default::default(), Default::default()));
        for command in [Cmd::LoadFavorites, check(&[2, 1]), Cmd::CheckSaved] {
            assert!(queue.try_send(command).is_ok());
        }
        let began = std::time::Instant::now();
        while seen.lock().unwrap().len() < 5 {
            assert!(began.elapsed() < Duration::from_secs(10), "the lists were not asked for");
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(queue.try_send(Cmd::Logout).is_ok());
        // the sign-out has been taken in once a command behind it is answered
        assert!(queue.try_send(Cmd::LoadPlaylist { uuid: "a".into() }).is_ok());
        let first = events.recv_timeout(Duration::from_secs(10)).unwrap();
        assert!(matches!(&first, Ev::PlaylistTracks { uuid, .. } if uuid == "a"));
        drop(closed);
        let later = events.recv_timeout(Duration::from_secs(1));
        assert!(later.is_err(), "an answer of the old sign-in came");
    }

    /// TIDAL with a home page, a month of listening activity and an artist, for anybody who signs in.
    fn activity(status: impl Fn(&str) -> u16 + Send + Sync + 'static) -> (String, Seen) {
        serve(move |line| {
            let body = match line.split([' ', '?']).nth(1).unwrap_or_default() {
                "/v1/oauth2/device_authorization" => r#"{"deviceCode":"d","userCode":"u","verificationUri":"link.example","expiresIn":60,"interval":1}"#,
                "/v1/oauth2/token" => r#"{"access_token":"next","refresh_token":"next"}"#,
                "/v1/sessions" => r#"{"userId":2,"countryCode":"DE"}"#,
                "/v2/my-activity/timeline" => r#"{"timeline":[{"year":2026,"month":11,"title":"November"}]}"#,
                "/v1/artists/9" => r#"{"id":9,"name":"Nova"}"#,
                _ => r#"{"items":[],"totalNumberOfItems":0}"#,
            };
            (status(line), body.into())
        })
    }

    fn activity_files() -> [bool; 3] {
        ["home", "rewind-2026", "artist-9"].map(|name| crate::cache::read::<serde_json::Value>(name).is_some())
    }

    fn until_asked(seen: &Seen, paths: &[&str]) {
        let began = Instant::now();
        while !paths.iter().all(|path| seen.lock().unwrap().iter().any(|line| line.contains(path))) {
            assert!(began.elapsed() < Duration::from_secs(10), "not everything was asked for");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// What is told after a sign-out that is sent while the request for `path` is under way. `before`: so many events
    /// come without its answer.
    fn told_after_signing_out(path: &'static str, status: u16, command: Cmd, before: usize) -> Vec<Ev> {
        let gate = Arc::new(std::sync::RwLock::new(()));
        let closed = gate.write().unwrap();
        let waiting = gate.clone();
        let (address, seen) = activity(move |line| {
            if !line.contains(path) {
                return 200;
            }
            drop(waiting.read());
            status
        });
        let wire = Wire::new(&address);
        assert!(wire.queue.try_send(command).is_ok());
        until_asked(&seen, &[path]);
        for _ in 0..before {
            wire.events.recv_timeout(Duration::from_secs(10)).expect("an event before the sign-out");
        }
        wire.signed_out.store(2, Ordering::Relaxed);
        drop(closed);
        std::iter::from_fn(|| wire.events.recv_timeout(Duration::from_millis(500)).ok()).collect()
    }

    #[test]
    fn a_failure_from_before_signing_out_does_not_disturb_the_next_sign_in() {
        let like = |liked| Cmd::SetLiked { track_id: 7, liked };
        let cases = [
            ("/sessions", 200, Cmd::LoadUser, 0),
            ("/sessions", 500, Cmd::LoadUser, 0),
            // the user, the tokens, the home page and what is saved
            ("/users/2/playlists", 500, Cmd::LoadUser, 4),
            ("/favorites/tracks", 500, like(true), 0),
            ("/favorites/albums", 500, set_saved("album:7", true), 0),
            ("/search", 500, Cmd::Search("neon".into()), 0),
        ];
        let told: Vec<_> = cases.into_iter().map(|(path, status, command, before)| (path, status, told_after_signing_out(path, status, command, before).len())).filter(|(_, _, count)| *count > 0).collect();
        assert!(told.is_empty(), "{told:?}");
    }

    #[test]
    fn what_was_asked_before_signing_out_is_dropped() {
        for status in [200, 500] {
            let _cache = crate::cache::test_dir();
            let gate = Arc::new(std::sync::RwLock::new(()));
            let closed = gate.write().unwrap();
            let waiting = gate.clone();
            let (address, seen) = activity(move |line| {
                if line.contains("/sessions") {
                    return 200;
                }
                drop(waiting.read());
                status
            });
            let wire = Wire::new(&address);
            for command in [Cmd::LoadHome, Cmd::LoadRewind { year: None }, Cmd::LoadArtist { id: 9 }, Cmd::LoadUser] {
                assert!(wire.queue.try_send(command).is_ok());
            }
            until_asked(&seen, &["/pages/for_you", "/my-activity/timeline", "/artists/9?", "/users/2?"]);
            // as `Net::send` does with a sign-out. The worker does not have it yet, so the requests still succeed.
            wire.signed_out.store(1, Ordering::Relaxed);
            drop(closed);
            assert!(wire.events.recv_timeout(Duration::from_secs(1)).is_err(), "{status}: an answer of the old sign-in came");
            assert_eq!(activity_files(), [false; 3], "{status}");
        }
    }

    #[test]
    fn a_sign_out_ends_an_import() {
        let (address, _) = activity(|_| 200);
        let wire = Wire::new(&address);
        let tracks = Arc::new(vec![crate::model::ImportTrack { title: "Rain".into(), artists: "Nova".into(), duration: 200 }; 3]);
        for command in [Cmd::ImportStep { job: 0, tracks, index: 0 }, Cmd::Logout] {
            assert!(wire.queue.try_send(command).is_ok());
        }
        let is_match = |event: &Ev| matches!(event, Ev::ImportMatch { .. });
        assert!(is_match(&wire.events.recv_timeout(Duration::from_secs(10)).unwrap()));
        assert!(wire.events.recv_timeout(Duration::from_secs(3)).is_err(), "the next song was looked for");
    }

    #[test]
    fn the_next_account_gets_its_answers() {
        let _cache = crate::cache::test_dir();
        let (address, _) = activity(|_| 200);
        let wire = Wire::new(&address);
        let until = |is_last: &dyn Fn(&Ev) -> bool| while !is_last(&wire.events.recv_timeout(Duration::from_secs(10)).expect("an answer")) {};
        wire.signed_out.store(1, Ordering::Relaxed);
        for command in [Cmd::Logout, Cmd::Login] {
            assert!(wire.queue.try_send(command).is_ok());
        }
        until(&|event| matches!(event, Ev::SignedIn(tokens) if tokens.access_token == "next"));
        until(&|event| matches!(event, Ev::LoggedIn { user_id: 2, .. }));
        until(&|event| matches!(event, Ev::Tokens(tokens) if tokens.access_token == "next" && tokens.user_id == Some(2)));
        until(&|event| matches!(event, Ev::Home(_)));
        crate::cache::clear();
        assert!(wire.queue.try_send(Cmd::LoadHome).is_ok());
        until(&|event| matches!(event, Ev::Home(_)));
        assert!(wire.queue.try_send(Cmd::LoadRewind { year: None }).is_ok());
        until(&|event| matches!(event, Ev::Rewind(_)));
        assert!(wire.queue.try_send(Cmd::LoadArtist { id: 9 }).is_ok());
        until(&|event| matches!(event, Ev::Artist(_)));
        assert_eq!(activity_files(), [true; 3]);
    }

    /// TIDAL with one saved list of each kind and no own playlists. `status` answers for the first line of a
    /// request.
    fn library(status: impl Fn(&str) -> u16 + Send + Sync + 'static) -> (String, Seen) {
        serve(move |line| {
            let entry = |date: &str, item: serde_json::Value| serde_json::json!({ "items": [{ "created": date, "item": item }], "totalNumberOfItems": 1 }).to_string();
            let body = if line.contains("/sessions") {
                r#"{"userId":1,"countryCode":"DE"}"#.into()
            } else if line.starts_with("GET /v1/playlists/") {
                r#"{"uuid":"p","title":"p","creator":{"id":2}}"#.into()
            } else if line.contains("/favorites/playlists") {
                entry("2026-01-01", serde_json::json!({ "uuid": "p", "title": "p", "creator": { "id": 0 } }))
            } else if line.contains("/favorites/albums") {
                entry("2026-01-02", serde_json::json!({ "id": 7, "title": "a" }))
            } else if line.contains("/favorites/mixes?") {
                r#"{"items":[{"dateAdded":"2026-01-03","id":"m","title":"m"}],"cursor":null}"#.into()
            } else if line.contains("/favorites/artists") {
                entry("2026-01-04", serde_json::json!({ "id": 3, "name": "b" }))
            } else {
                r#"{"items":[],"totalNumberOfItems":0}"#.into()
            };
            (status(line), body)
        })
    }

    fn saved(uuid: &str) -> Saved {
        Saved { added: None, list: crate::model::Playlist { uuid: uuid.into(), title: uuid.into(), ..Default::default() } }
    }

    fn set_saved(uuid: &str, is_saved: bool) -> Cmd {
        Cmd::SetSaved { entry: Box::new(saved(uuid)), is_saved }
    }

    fn uuids(event: &Ev) -> Vec<&str> {
        let Ev::Saved(kinds, _) = event else { panic!("not what is saved") };
        kinds.iter().flat_map(|(_, all)| all).map(|saved| saved.list.uuid.as_str()).collect()
    }

    #[test]
    fn what_is_saved_comes_with_the_user() {
        let (address, _) = library(|_| 200);
        let told = answers(&address, vec![Cmd::LoadUser], |event| matches!(event, Ev::Saved(..)));
        assert_eq!(uuids(told.last().unwrap()), ["p", "mix:m", "album:7", "artist:3"]);
    }

    #[test]
    fn a_kind_that_fails_does_not_keep_back_the_others() {
        for (failing, status, came) in [("/playlists", 500, ["mix:m", "album:7", "artist:3"]), ("/mixes", 429, ["p", "album:7", "artist:3"]), ("/albums", 403, ["p", "mix:m", "artist:3"]), ("/artists", 500, ["p", "mix:m", "album:7"])] {
            let (address, _) = library(move |line| if line.contains(failing) { status } else { 200 });
            let told = answers(&address, vec![Cmd::CheckSaved], |event| matches!(event, Ev::Saved(..)));
            assert!(matches!(&told[..], [Ev::CheckFailed { what, is_refused }, Ev::Saved(..)] if what == "saved" && *is_refused == (status != 500)), "{failing}");
            assert_eq!(uuids(&told[1]), came, "{failing}");
        }
    }

    #[test]
    fn a_change_that_fails_reads_back_its_own_kind() {
        let (address, seen) = library(|line| if line.starts_with("PUT ") { 500 } else { 200 });
        let told = answers(&address, vec![set_saved("mix:x", true)], |event| matches!(event, Ev::Saved(..)));
        assert!(matches!(&told[..], [Ev::Error(_), Ev::Saved(kinds, 1)] if kinds.len() == 1));
        assert_eq!(uuids(&told[1]), ["mix:m"]);
        assert_eq!(seen.lock().unwrap().len(), 2);

        let (address, _) = library(|_| 500);
        let told = answers(&address, vec![set_saved("mix:x", true)], |event| matches!(event, Ev::SavedUnknown));
        assert!(matches!(&told[..], [Ev::Error(_), Ev::SavedUnknown]));
    }

    #[test]
    fn what_is_saved_is_kept_for_the_next_start() {
        let _cache = crate::cache::test_dir();
        let kept = |kind: SavedKind| {
            let all: Option<Vec<Saved>> = crate::cache::read(kind.cache_name());
            all.map(|all| all.into_iter().map(|saved| saved.list.uuid).collect::<Vec<_>>())
        };
        let (address, _) = library(|line| if line.starts_with("DELETE ") { 500 } else { 200 });
        let wire = Wire::new(&address);
        wire.run(vec![Cmd::CheckSaved]);
        assert_eq!(SavedKind::ALL.map(kept), [Some(vec!["p".to_string()]), Some(vec!["mix:m".into()]), Some(vec!["album:7".into()]), Some(vec!["artist:3".into()])]);
        wire.run(vec![set_saved("mix:x", true), set_saved("p", false), set_saved("album:7", false), set_saved("artist:4", true)]);
        assert_eq!(SavedKind::ALL.map(kept), [Some(vec![]), Some(vec!["mix:x".to_string(), "mix:m".into()]), Some(vec!["album:7".into()]), Some(vec!["artist:4".to_string(), "artist:3".into()])]);
        // a sign-out that is sent before the change is made: the changes above were 2 to 5, this one is 7, and
        // the harness has a command of its own behind each
        wire.signed_out.store(8, Ordering::Relaxed);
        wire.run(vec![set_saved("mix:y", true)]);
        assert_eq!(kept(SavedKind::Mix).unwrap(), ["mix:x", "mix:m"]);
    }

    #[test]
    fn what_is_learned_about_a_kept_one_is_written_behind_the_change() {
        let _cache = crate::cache::test_dir();
        let (address, seen) = library(|_| 200);
        let keep = |uuid: &str, title: &str| {
            let mut entry = saved(uuid);
            entry.list.title = title.into();
            Cmd::KeepSaved { entry: Box::new(entry) }
        };
        let wire = Wire::new(&address);
        wire.run(vec![set_saved("artist:4", true), keep("artist:4", "Four"), keep("artist:5", "Five")]);
        let kept: Vec<Saved> = crate::cache::read(SavedKind::Artist.cache_name()).unwrap();
        assert_eq!(kept.iter().map(|saved| (saved.list.uuid.as_str(), saved.list.title.as_str())).collect::<Vec<_>>(), [("artist:4", "Four")]);
        assert_eq!(seen.lock().unwrap().iter().filter(|line| line.starts_with("POST ")).count(), 1, "TIDAL hears of the follow alone");
    }

    #[test]
    fn a_refused_heart_that_cannot_be_read_back_is_told() {
        let (address, _) = serve(|_| (500, "{}".into()));
        let told = answers(&address, vec![Cmd::SetLiked { track_id: 7, liked: true }], |event| matches!(event, Ev::LikedUnknown));
        // (the song first: the app takes the heart back before the list is read, which takes its time)
        assert!(matches!(&told[..], [Ev::LikeFailed { track_id: 7, liked: true, number: 1 }, Ev::Error(_), Ev::LikedUnknown]));
    }

    #[test]
    fn a_refused_heart_is_told_and_the_list_is_read_back() {
        let (address, _) = serve(|line| if line.starts_with("DELETE ") { (500, "{}".into()) } else { (200, page(&[1], 0, 100)) });
        let told = answers(&address, vec![Cmd::SetLiked { track_id: 7, liked: false }], |event| matches!(event, Ev::PlaylistTracks { .. }));
        assert!(matches!(&told[..], [Ev::LikeFailed { track_id: 7, liked: false, number: 1 }, Ev::Error(_), Ev::PlaylistTracks { .. }]));
    }

    #[test]
    fn a_heart_without_a_connection_is_told_as_failed() {
        // nothing listens there
        let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
        let told = answers(&format!("http://{closed}"), vec![Cmd::SetLiked { track_id: 7, liked: true }], |event| matches!(event, Ev::LikedUnknown));
        assert!(matches!(&told[..], [Ev::LikeFailed { .. }, Ev::Offline, Ev::Error(_), Ev::LikedUnknown]));
    }

    #[test]
    fn a_failed_check_is_only_a_failed_check() {
        for (status, refused) in [(429, true), (500, false), (200, false)] {
            for (command, of) in checks() {
                let (address, _) = serve(move |_| (status, "{}".into()));
                let told = answers(&address, vec![command], is_answer);
                assert!(matches!(&told[..], [Ev::CheckFailed { what, is_refused }] if what == of && *is_refused == refused), "{status} {of}");
            }
        }
    }

    #[test]
    fn an_answer_that_is_no_list_is_not_an_empty_one() {
        for body in ["{}", r#"{"totalNumberOfItems":3}"#] {
            for command in [Cmd::LoadFavorites, Cmd::LoadPlaylist { uuid: "a".into() }] {
                let (address, _) = serve(move |_| (200, body.to_string()));
                let told = answers(&address, vec![command], is_answer);
                assert!(matches!(&told[..], [Ev::TracksFailed { .. }]), "{body}");
            }
        }
    }

    #[test]
    fn a_check_without_a_connection_or_a_session_says_nothing_else() {
        // nothing listens there
        let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
        for (command, of) in checks() {
            let told = answers(&format!("http://{closed}"), vec![command], is_answer);
            assert!(matches!(&told[..], [Ev::CheckFailed { what, is_refused: false }] if what == of), "{of}");
        }
        for (command, of) in checks() {
            let (address, _) = serve(|line| if line.contains("oauth2/token") { (400, r#"{"error":"invalid_grant"}"#.into()) } else { (401, "{}".into()) });
            let told = answers(&address, vec![command], is_answer);
            assert!(matches!(&told[..], [Ev::CheckFailed { what, .. }] if what == of), "{of}");
        }
    }

    #[test]
    fn an_answer_says_what_had_been_sent_when_it_was_asked_for() {
        let asked_for_favorites = Arc::new(Mutex::new(0));
        let count = asked_for_favorites.clone();
        let (address, _) = serve(move |line| {
            if line.starts_with("GET /v1/users/1/favorites/tracks?") {
                *count.lock().unwrap() += 1;
                (200, page(&[1], 0, 100))
            } else if line.starts_with("GET /v1/users/1/playlists?") {
                (200, r#"{"items":[],"totalNumberOfItems":0}"#.into())
            } else {
                (200, "{}".into())
            }
        });
        let commands = vec![
            Cmd::LoadFavorites,
            Cmd::SetLiked { track_id: 7, liked: true },
            Cmd::LoadFavorites,
            Cmd::DeletePlaylist { uuid: "a".into() },
            Cmd::CheckPlaylists,
        ];
        // (the change of a heart has no answer of its own)
        let mut asked = Vec::new();
        let mut client = client(&address);
        client.user_id = Some(1);
        let (sender, events) = mpsc::channel();
        let (queue, receiver) = tokio::sync::mpsc::channel(64);
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
        rt.spawn(worker(client, receiver, queue.clone(), sender, Prepared::default(), Default::default(), Default::default()));
        for (command, answered) in commands.into_iter().zip([true, false, true, true, true]) {
            assert!(queue.try_send(command).is_ok());
            if !answered {
                continue;
            }
            loop {
                if let Ev::PlaylistTracks { asked: n, .. } | Ev::Playlists(_, n) = events.recv_timeout(Duration::from_secs(10)).expect("an answer") {
                    asked.push(n);
                    break;
                }
            }
        }
        rt.shutdown_background();
        assert_eq!(asked, [1, 3, 4, 5]);
    }
}

#[cfg(test)]
mod picture_tests {
    use super::picture_key;

    #[test]
    fn a_changing_token_keeps_the_same_cache_file() {
        let a = "https://images.tidal.com/0/EIAFGIAF/CAEQCCID?token=db03d6ce";
        let b = "https://images.tidal.com/0/EIAFGIAF/CAEQCCID?token=68a07058";
        assert_eq!(picture_key(a), picture_key(b));
        assert_eq!(picture_key("https://resources.tidal.com/images/a/b/320x320.jpg"), "https://resources.tidal.com/images/a/b/320x320.jpg");
        // other queries may name another picture: kept
        assert_ne!(picture_key("https://x.example/p?size=1"), picture_key("https://x.example/p?size=2"));
    }
}
