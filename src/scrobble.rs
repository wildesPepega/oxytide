//! Scrobbling: tells Last.fm and `ListenBrainz` which songs were listened to, but only once the
//! listener connected an account there. Oxytide keeps no history of its own: a listen that
//! could not be sent waits in memory (a bounded number of them) and is gone when the app quits.
//!
//! A song counts once half of it or four minutes have really played (jumps do not count), and
//! songs under 30 seconds never count, as both services ask.

use std::collections::VecDeque;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender, TrySendError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// Last.fm's address for desktop apps.
const LASTFM_API: &str = "https://ws.audioscrobbler.com/2.0/";
/// Where the listener allows Oxytide to scrobble.
const LASTFM_AUTH: &str = "https://www.last.fm/api/auth/";
const LISTENBRAINZ_API: &str = "https://api.listenbrainz.org";
/// Where a tidalwave takes listens, below its own address.
const TIDALWAVE_PATH: &str = "/listenbrainz";
pub const TIDALWAVE: &str = "https://tidalwave.paul.wtf/listenbrainz";
/// The key Oxytide has at Last.fm, given at build time; without it, Last.fm is not offered.
const LASTFM_KEY: Option<&str> = option_env!("OXYTIDE_LASTFM_KEY");
const LASTFM_SECRET: Option<&str> = option_env!("OXYTIDE_LASTFM_SECRET");

/// Listens that wait for the network at most (the oldest go first).
const MAX_WAITING: usize = 200;
/// How long the listener has to allow access on Last.fm's page.
const LINK_TIME: Duration = Duration::from_secs(300);
/// An answer of these services is small.
const MAX_ANSWER: usize = 256 * 1024;

/// Is Last.fm offered in this build?
pub fn lastfm_available() -> bool {
    LASTFM_KEY.zip(LASTFM_SECRET).is_some_and(|(k, s)| !k.is_empty() && !s.is_empty())
}

/// A song as the services want it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Song {
    pub id: u64,
    pub title: String,
    /// Main artist first.
    pub artists: Vec<String>,
    pub album: String,
    /// Seconds.
    pub duration: u32,
    pub track_no: Option<u32>,
}

impl Song {
    pub fn of(track: &crate::model::Track, duration: f64) -> Self {
        let mut artists: Vec<String> = track.artist.iter().map(|a| a.name.clone()).filter(|n| !n.is_empty()).collect();
        for a in track.artist_list() {
            if !artists.contains(&a.name) {
                artists.push(a.name);
            }
        }
        let duration = if track.duration > 0 { track.duration } else { duration.max(0.0).round() as u32 };
        Self { id: track.id, title: track.title.clone(), artists, album: track.album_title(), duration, track_no: track.track_number }
    }
}

/// The signed-in accounts (secrets: never logged, so no `Debug`).
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Accounts {
    pub lastfm_session: String,
    pub listenbrainz_token: String,
    /// The base address of another server, empty for listenbrainz.org.
    pub listenbrainz_server: String,
}

impl Accounts {
    pub fn any(&self) -> bool {
        !self.lastfm_session.is_empty() || !self.listenbrainz_token.is_empty()
    }
}

/// Who takes the listens that are sent the way `ListenBrainz` wants them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ListenHost {
    #[default]
    ListenBrainz,
    Tidalwave,
    Other,
}

impl ListenHost {
    pub fn name(self) -> &'static str {
        match self {
            Self::ListenBrainz => "ListenBrainz",
            Self::Tidalwave => "tidalwave",
            Self::Other => "The server",
        }
    }

    /// The base address for a typed one (empty: listenbrainz.org), or why there is none.
    fn base(self, typed: &str) -> Result<String, String> {
        let typed = typed.trim();
        match self {
            Self::ListenBrainz => return Ok(String::new()),
            Self::Tidalwave if typed.is_empty() => return Ok(TIDALWAVE.into()),
            Self::Other if typed.is_empty() => return Err("The address of the server is missing.".into()),
            Self::Tidalwave | Self::Other => {}
        }
        let refused = || format!("{typed} is not the address of a server.");
        let address = if typed.contains("://") { typed.into() } else { format!("https://{typed}") };
        let url = reqwest::Url::parse(&address).map_err(|_| refused())?;
        let is_plain = url.username().is_empty() && url.password().is_none() && url.query().is_none() && url.fragment().is_none();
        if !matches!(url.scheme(), "http" | "https") || !is_plain {
            return Err(refused());
        }
        let mut base = url.as_str().trim_end_matches('/');
        for end in ["/submit-listens", "/validate-token", "/1"] {
            base = base.strip_suffix(end).unwrap_or(base);
        }
        let path = if self == Self::Tidalwave && !base.ends_with(TIDALWAVE_PATH) { TIDALWAVE_PATH } else { "" };
        Ok(format!("{base}{path}"))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Service {
    Lastfm,
    ListenBrainz,
}

pub enum ScrobbleCmd {
    Accounts(Accounts),
    NowPlaying(Song),
    /// The song counts as listened; `started` is when it began (Unix seconds).
    Scrobble { song: Song, started: u64 },
    /// Ask Last.fm for access (a page opens in the browser).
    LinkLastfm,
    CancelLastfm,
    /// Check a token of `host` and connect with it. The server is as typed.
    LinkListenBrainz { token: String, host: ListenHost, server: String },
}

pub enum ScrobbleEv {
    /// Open this page: there the listener allows access. The worker waits for it.
    LastfmOpen(String),
    LastfmLinked { user: String, session: String },
    ListenBrainzLinked { user: String, token: String, host: ListenHost, server: String },
    /// Linking did not work (the reason, for the screen).
    LinkFailed(Service, String),
    /// The service no longer accepts the stored sign-in.
    SignedOut(Service),
}

pub struct Scrobbler {
    tx: SyncSender<ScrobbleCmd>,
    rx: Receiver<ScrobbleEv>,
}

impl Scrobbler {
    pub fn spawn(accounts: Accounts) -> Self {
        let (tx, commands) = mpsc::sync_channel(64);
        let (events, rx) = mpsc::sync_channel(16);
        let spawned = std::thread::Builder::new().name("oxytide-scrobble".into()).spawn(move || {
            Worker::new(accounts, events, LASTFM_API, LISTENBRAINZ_API).run(&commands);
        });
        if let Err(e) = spawned {
            log::warn!("no scrobbling thread: {e}");
        }
        Self { tx, rx }
    }

    #[cfg(test)]
    pub fn silent() -> Self {
        Self { tx: mpsc::sync_channel(1).0, rx: mpsc::sync_channel(1).1 }
    }

    /// With what it is told.
    #[cfg(test)]
    pub fn watched() -> (Self, Receiver<ScrobbleCmd>) {
        let (tx, told) = mpsc::sync_channel(64);
        (Self { tx, rx: mpsc::sync_channel(1).1 }, told)
    }

    pub fn send(&self, cmd: ScrobbleCmd) {
        if let Err(TrySendError::Full(_)) = self.tx.try_send(cmd) {
            log::warn!("scrobbling is behind; a message was dropped");
        }
    }

    pub fn try_recv(&self) -> Option<ScrobbleEv> {
        self.rx.try_recv().ok()
    }
}

/// How long the current song has really played, and whether it counts yet.
#[derive(Default)]
pub struct Listen {
    track: Option<u64>,
    started: u64,
    last: f64,
    heard: f64,
    counted: bool,
    is_announced: bool,
}

impl Listen {
    /// A song begins (at `position`, when playback picks up an earlier session).
    pub fn start(&mut self, track_id: u64, position: f64) {
        *self = Self { track: Some(track_id), started: unix_now(), last: position, heard: 0.0, counted: false, is_announced: false };
    }

    /// The song is over, or what comes next begins from the top: the same song is a new listen then.
    pub fn end(&mut self) {
        *self = Self::default();
    }

    pub fn is_of(&self, track_id: u64) -> bool {
        self.track == Some(track_id)
    }

    /// The engine reports `position`. True once, when the song has played long enough to count.
    pub fn progress(&mut self, position: f64, duration: f64) -> bool {
        if self.track.is_none() {
            return false;
        }
        let step = position - self.last;
        self.last = position;
        // forward in small steps: playing; anything else is a jump
        if (0.0..=2.0).contains(&step) {
            self.heard += step;
        }
        if self.counted || duration < 30.0 || self.heard < (duration / 2.0).min(240.0) {
            return false;
        }
        self.counted = true;
        true
    }

    /// The song sounds, and that is told now.
    pub fn announce(&mut self) {
        self.is_announced = true;
    }

    /// A song has begun, and paused until now.
    pub fn is_unannounced(&self) -> bool {
        self.track.is_some() && !self.is_announced
    }

    /// When the song began (Unix seconds).
    pub fn started(&self) -> u64 {
        self.started
    }
}

fn unix_now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// Why a request failed, which decides what happens to the listen.
#[derive(Debug, PartialEq, Eq)]
enum Failure {
    /// The network or the service is down for now: keep it and try again later.
    Later(String),
    /// The service refuses this listen: drop it.
    Refused(String),
    /// The sign-in is no longer valid.
    SignedOut,
}

struct Waiting {
    service: Service,
    song: Song,
    started: u64,
}

struct Link {
    token: String,
    until: Instant,
    next: Instant,
}

struct Worker {
    http: Option<reqwest::blocking::Client>,
    accounts: Accounts,
    events: SyncSender<ScrobbleEv>,
    waiting: VecDeque<Waiting>,
    retry_at: Option<Instant>,
    backoff: Duration,
    link: Option<Link>,
    lastfm_api: String,
    listenbrainz_api: String,
}

impl Worker {
    fn new(accounts: Accounts, events: SyncSender<ScrobbleEv>, lastfm_api: &str, listenbrainz_api: &str) -> Self {
        let http = crate::http::blocking(Duration::from_secs(20))
            .inspect_err(|e| log::warn!("scrobbling has no HTTP client: {}", crate::http::describe(e)))
            .ok();
        Self {
            http,
            accounts,
            events,
            waiting: VecDeque::new(),
            retry_at: None,
            backoff: Duration::from_secs(30),
            link: None,
            lastfm_api: lastfm_api.into(),
            listenbrainz_api: listenbrainz_api.into(),
        }
    }

    fn run(mut self, commands: &Receiver<ScrobbleCmd>) {
        loop {
            let now = Instant::now();
            let due = [self.retry_at, self.link.as_ref().map(|l| l.next)].into_iter().flatten().min();
            let wait = due.map_or(Duration::from_secs(3600), |d| d.saturating_duration_since(now));
            match commands.recv_timeout(wait) {
                Ok(cmd) => self.handle(cmd),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
            if self.link.as_ref().is_some_and(|l| l.next <= Instant::now()) {
                self.poll_link();
            }
            if self.retry_at.is_some_and(|t| t <= Instant::now()) {
                self.retry_at = None;
                self.flush();
            }
        }
    }

    fn emit(&self, ev: ScrobbleEv) {
        let _ = self.events.try_send(ev);
        crate::wake::wake();
    }

    fn handle(&mut self, cmd: ScrobbleCmd) {
        match cmd {
            ScrobbleCmd::Accounts(accounts) => {
                if accounts.lastfm_session.is_empty() {
                    self.waiting.retain(|w| w.service != Service::Lastfm);
                }
                if accounts.listenbrainz_token.is_empty() {
                    self.waiting.retain(|w| w.service != Service::ListenBrainz);
                }
                self.accounts = accounts;
            }
            ScrobbleCmd::NowPlaying(song) => {
                // only a hint for the profile page: not kept when it fails
                for service in self.services() {
                    if let Err(e) = self.now_playing(service, &song) {
                        self.react(service, &e);
                    }
                }
            }
            ScrobbleCmd::Scrobble { song, started } => {
                for service in self.services() {
                    if self.waiting.len() >= MAX_WAITING {
                        self.waiting.pop_front();
                    }
                    self.waiting.push_back(Waiting { service, song: song.clone(), started });
                }
                if self.retry_at.is_none() {
                    self.flush();
                }
            }
            ScrobbleCmd::LinkLastfm => self.start_link(),
            ScrobbleCmd::CancelLastfm => self.link = None,
            ScrobbleCmd::LinkListenBrainz { token, host, server } => self.link_listenbrainz(token.trim(), host, &server),
        }
    }

    fn services(&self) -> Vec<Service> {
        let mut out = Vec::new();
        if !self.accounts.lastfm_session.is_empty() && lastfm_available() {
            out.push(Service::Lastfm);
        }
        if !self.accounts.listenbrainz_token.is_empty() {
            out.push(Service::ListenBrainz);
        }
        out
    }

    /// Send what waits, oldest first, until something fails for now.
    fn flush(&mut self) {
        while let Some(next) = self.waiting.front() {
            let result = match next.service {
                Service::Lastfm => self.lastfm_scrobble(&next.song, next.started),
                Service::ListenBrainz => self.listenbrainz_submit(&next.song, Some(next.started)),
            };
            let service = next.service;
            match result {
                Ok(()) => {
                    self.waiting.pop_front();
                    self.backoff = Duration::from_secs(30);
                }
                Err(Failure::Later(why)) => {
                    log::info!("scrobbling waits ({} listens): {why}", self.waiting.len());
                    self.retry_at = Some(Instant::now() + self.backoff);
                    self.backoff = (self.backoff * 2).min(Duration::from_mins(30));
                    return;
                }
                Err(e) => {
                    self.waiting.pop_front();
                    self.react(service, &e);
                }
            }
        }
    }

    fn react(&mut self, service: Service, failure: &Failure) {
        match failure {
            Failure::SignedOut => {
                log::warn!("{service:?} no longer accepts the sign-in; scrobbling there stops");
                self.waiting.retain(|w| w.service != service);
                match service {
                    Service::Lastfm => self.accounts.lastfm_session.clear(),
                    Service::ListenBrainz => self.accounts.listenbrainz_token.clear(),
                }
                self.emit(ScrobbleEv::SignedOut(service));
            }
            Failure::Refused(why) => log::warn!("{service:?} refused a listen: {why}"),
            Failure::Later(why) => log::debug!("{service:?} not reached: {why}"),
        }
    }

    // ------------------------------------------------------------------ Last.fm

    fn lastfm(&self, method: &str, mut params: Vec<(&'static str, String)>) -> Result<Value, Failure> {
        let (Some(key), Some(secret)) = (LASTFM_KEY, LASTFM_SECRET) else {
            return Err(Failure::Refused("this build has no Last.fm key".into()));
        };
        let http = self.http.as_ref().ok_or_else(|| Failure::Later("no HTTP client".into()))?;
        params.push(("api_key", key.into()));
        params.push(("method", method.into()));
        let signature = sign(&params, secret);
        params.push(("api_sig", signature));
        params.push(("format", "json".into()));
        // everything in the body: addresses end up in error messages, the session must not
        let resp = http.post(&self.lastfm_api).form(&params).send().map_err(|e| Failure::Later(e.without_url().to_string()))?;
        let status = resp.status();
        let body = crate::http::body_blocking(resp, MAX_ANSWER).map_err(|e| Failure::Later(crate::http::describe(&e)))?;
        let value: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
        if let Some(code) = value.get("error").and_then(Value::as_u64) {
            let message = value.get("message").and_then(Value::as_str).unwrap_or("").to_string();
            return Err(lastfm_failure(code, &message));
        }
        if status.is_server_error() || status.as_u16() == 429 {
            return Err(Failure::Later(format!("HTTP {status}")));
        }
        if !status.is_success() {
            return Err(Failure::Refused(format!("HTTP {status}")));
        }
        Ok(value)
    }

    fn lastfm_song(song: &Song) -> Vec<(&'static str, String)> {
        let mut params = vec![("artist", song.artists.first().cloned().unwrap_or_default()), ("track", song.title.clone())];
        if !song.album.is_empty() {
            params.push(("album", song.album.clone()));
        }
        if song.duration > 0 {
            params.push(("duration", song.duration.to_string()));
        }
        if let Some(n) = song.track_no.filter(|n| *n > 0) {
            params.push(("trackNumber", n.to_string()));
        }
        params
    }

    fn lastfm_scrobble(&self, song: &Song, started: u64) -> Result<(), Failure> {
        let mut params = Self::lastfm_song(song);
        params.push(("timestamp", started.to_string()));
        params.push(("sk", self.accounts.lastfm_session.clone()));
        self.lastfm("track.scrobble", params).map(|_| ())
    }

    fn now_playing(&self, service: Service, song: &Song) -> Result<(), Failure> {
        match service {
            Service::Lastfm => {
                let mut params = Self::lastfm_song(song);
                params.push(("sk", self.accounts.lastfm_session.clone()));
                self.lastfm("track.updateNowPlaying", params).map(|_| ())
            }
            Service::ListenBrainz => self.listenbrainz_submit(song, None),
        }
    }

    fn start_link(&mut self) {
        match self.lastfm("auth.getToken", Vec::new()) {
            Ok(value) => {
                let Some(token) = value.get("token").and_then(Value::as_str).filter(|t| !t.is_empty()) else {
                    self.emit(ScrobbleEv::LinkFailed(Service::Lastfm, "Last.fm sent no token.".into()));
                    return;
                };
                let key = LASTFM_KEY.unwrap_or_default();
                let page = format!("{LASTFM_AUTH}?api_key={key}&token={token}");
                let now = Instant::now();
                self.link = Some(Link { token: token.to_string(), until: now + LINK_TIME, next: now + Duration::from_secs(3) });
                self.emit(ScrobbleEv::LastfmOpen(page));
            }
            Err(e) => self.emit(ScrobbleEv::LinkFailed(Service::Lastfm, reason(&e))),
        }
    }

    /// Has the listener allowed access yet?
    fn poll_link(&mut self) {
        let Some(link) = self.link.take() else { return };
        match self.lastfm("auth.getSession", vec![("token", link.token.clone())]) {
            Ok(value) => {
                let session = value.get("session");
                let user = session.and_then(|s| s.get("name")).and_then(Value::as_str).unwrap_or_default().to_string();
                let key = session.and_then(|s| s.get("key")).and_then(Value::as_str).unwrap_or_default().to_string();
                if key.is_empty() {
                    self.emit(ScrobbleEv::LinkFailed(Service::Lastfm, "Last.fm sent no session.".into()));
                } else {
                    self.accounts.lastfm_session.clone_from(&key);
                    self.emit(ScrobbleEv::LastfmLinked { user, session: key });
                }
            }
            // not allowed yet (14), or Last.fm is busy: ask again in a moment
            Err(Failure::Later(_)) if link.until > Instant::now() => {
                self.link = Some(Link { next: Instant::now() + Duration::from_secs(3), ..link });
            }
            Err(Failure::Later(_)) => self.emit(ScrobbleEv::LinkFailed(Service::Lastfm, "Access was not allowed in time.".into())),
            Err(e) => self.emit(ScrobbleEv::LinkFailed(Service::Lastfm, reason(&e))),
        }
    }

    // ------------------------------------------------------------- ListenBrainz

    fn listenbrainz(request: reqwest::blocking::RequestBuilder, token: &str) -> Result<Value, Failure> {
        let resp = request.header("Authorization", format!("Token {token}")).send().map_err(|e| Failure::Later(e.without_url().to_string()))?;
        let status = resp.status();
        let body = crate::http::body_blocking(resp, MAX_ANSWER).map_err(|e| Failure::Later(crate::http::describe(&e)))?;
        let value: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
        match status.as_u16() {
            200..=299 => Ok(value),
            401 => Err(Failure::SignedOut),
            429 | 500..=599 => Err(Failure::Later(format!("HTTP {status}"))),
            _ => Err(Failure::Refused(value.get("error").and_then(Value::as_str).map_or_else(|| format!("HTTP {status}"), str::to_string))),
        }
    }

    fn listenbrainz_url(&self, server: &str, path: &str) -> String {
        format!("{}/1/{path}", if server.is_empty() { &self.listenbrainz_api } else { server })
    }

    fn listenbrainz_submit(&self, song: &Song, started: Option<u64>) -> Result<(), Failure> {
        let http = self.http.as_ref().ok_or_else(|| Failure::Later("no HTTP client".into()))?;
        let url = self.listenbrainz_url(&self.accounts.listenbrainz_server, "submit-listens");
        Self::listenbrainz(http.post(url).json(&listen_json(song, started)), &self.accounts.listenbrainz_token).map(|_| ())
    }

    fn link_listenbrainz(&mut self, token: &str, host: ListenHost, typed: &str) {
        let server = match host.base(typed) {
            Ok(server) => server,
            Err(why) => return self.emit(ScrobbleEv::LinkFailed(Service::ListenBrainz, why)),
        };
        let Some(http) = self.http.as_ref() else {
            self.emit(ScrobbleEv::LinkFailed(Service::ListenBrainz, "No connection.".into()));
            return;
        };
        let url = self.listenbrainz_url(&server, "validate-token");
        match Self::listenbrainz(http.get(url), token) {
            Ok(value) if value.get("valid").and_then(Value::as_bool) == Some(true) => {
                let user = value.get("user_name").and_then(Value::as_str).unwrap_or_default().to_string();
                self.accounts.listenbrainz_token = token.to_string();
                self.accounts.listenbrainz_server.clone_from(&server);
                self.emit(ScrobbleEv::ListenBrainzLinked { user, token: token.to_string(), host, server });
            }
            Ok(_) | Err(Failure::SignedOut) => {
                self.emit(ScrobbleEv::LinkFailed(Service::ListenBrainz, format!("{} does not know this token.", host.name())));
            }
            Err(e) => self.emit(ScrobbleEv::LinkFailed(Service::ListenBrainz, reason(&e))),
        }
    }
}

fn reason(failure: &Failure) -> String {
    match failure {
        Failure::Later(why) => format!("Not reached: {why}"),
        Failure::Refused(why) => why.clone(),
        Failure::SignedOut => "The sign-in is no longer valid.".into(),
    }
}

/// What a Last.fm error code means for us.
fn lastfm_failure(code: u64, message: &str) -> Failure {
    match code {
        9 => Failure::SignedOut,
        // not allowed yet, service offline, temporary error, rate limit
        14 | 11 | 16 | 29 => Failure::Later(format!("Last.fm error {code}: {message}")),
        _ => Failure::Refused(format!("Last.fm error {code}: {message}")),
    }
}

/// Last.fm's signature: every parameter but `format` and `callback`, sorted by name, names and
/// values strung together, the secret behind them, and the MD5 of that as hex.
fn sign(params: &[(&str, String)], secret: &str) -> String {
    let mut sorted: Vec<&(&str, String)> = params.iter().filter(|(k, _)| *k != "format" && *k != "callback").collect();
    sorted.sort_by(|a, b| a.0.cmp(b.0));
    let mut text = String::new();
    for (k, v) in sorted {
        text.push_str(k);
        text.push_str(v);
    }
    text.push_str(secret);
    format!("{:x}", md5::compute(text.as_bytes()))
}

/// A `ListenBrainz` submission: a listen with its start time, or (without one) what plays now.
fn listen_json(song: &Song, started: Option<u64>) -> Value {
    let version = env!("CARGO_PKG_VERSION");
    let mut info = json!({
        "media_player": "Oxytide",
        "media_player_version": version,
        "submission_client": "Oxytide",
        "submission_client_version": version,
        "music_service": "tidal.com",
        "origin_url": format!("https://tidal.com/browse/track/{}", song.id),
        "artist_names": song.artists,
    });
    if song.duration > 0 {
        info["duration_ms"] = json!(u64::from(song.duration) * 1000);
    }
    if let Some(n) = song.track_no.filter(|n| *n > 0) {
        info["tracknumber"] = json!(n);
    }
    let mut metadata = json!({
        "artist_name": song.artists.join(", "),
        "track_name": song.title,
        "additional_info": info,
    });
    if !song.album.is_empty() {
        metadata["release_name"] = json!(song.album);
    }
    let mut listen = json!({ "track_metadata": metadata });
    if let Some(at) = started {
        listen["listened_at"] = json!(at);
    }
    json!({
        "listen_type": if started.is_some() { "single" } else { "playing_now" },
        "payload": [listen],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn song() -> Song {
        Song { id: 77, title: "Burning Carousel".into(), artists: vec!["Marlow".into(), "Tides".into()], album: "Night".into(), duration: 226, track_no: Some(3) }
    }

    #[test]
    fn a_song_counts_after_half_or_four_minutes_of_real_playing() {
        let mut l = Listen::default();
        l.start(1, 0.0);
        let mut counted = 0;
        let mut pos = 0.0;
        while pos < 100.0 {
            pos += 0.25;
            counted += u32::from(l.progress(pos, 226.0));
        }
        assert_eq!(counted, 0, "not yet half of 226 s");
        while pos < 114.0 {
            pos += 0.25;
            counted += u32::from(l.progress(pos, 226.0));
        }
        assert_eq!(counted, 1);
        // only once
        assert!(!l.progress(pos + 0.25, 226.0));

        // a jump to the end does not count as listening
        l.start(2, 0.0);
        assert!(!l.progress(200.0, 226.0));
        assert!(!l.progress(201.0, 226.0));

        // ten minutes: four of them are enough
        l.start(3, 0.0);
        let mut pos = 0.0;
        let mut at = None;
        while pos < 600.0 && at.is_none() {
            pos += 0.5;
            if l.progress(pos, 600.0) {
                at = Some(pos);
            }
        }
        assert_eq!(at, Some(240.0));

        // short songs never count
        l.start(4, 0.0);
        assert!(!(1..=60).any(|i| l.progress(f64::from(i) * 0.5, 29.0)));
    }

    #[test]
    fn the_lastfm_signature_follows_the_documented_recipe() {
        let params = [("method", "auth.getSession".to_string()), ("api_key", "KEY".to_string()), ("token", "TOK".to_string()), ("format", "json".to_string())];
        let expected = format!("{:x}", md5::compute(b"api_keyKEYmethodauth.getSessiontokenTOKSECRET"));
        assert_eq!(sign(&params, "SECRET"), expected);
    }

    #[test]
    fn listens_carry_what_listenbrainz_asks_for() {
        let v = listen_json(&song(), Some(1_700_000_000));
        assert_eq!(v["listen_type"], "single");
        let l = &v["payload"][0];
        assert_eq!(l["listened_at"], 1_700_000_000);
        assert_eq!(l["track_metadata"]["artist_name"], "Marlow, Tides");
        assert_eq!(l["track_metadata"]["release_name"], "Night");
        assert_eq!(l["track_metadata"]["additional_info"]["duration_ms"], 226_000);
        assert_eq!(l["track_metadata"]["additional_info"]["origin_url"], "https://tidal.com/browse/track/77");
        let now = listen_json(&song(), None);
        assert_eq!(now["listen_type"], "playing_now");
        assert!(now["payload"][0].get("listened_at").is_none());
    }

    #[test]
    fn lastfm_errors_decide_between_retry_drop_and_sign_out() {
        assert_eq!(lastfm_failure(9, ""), Failure::SignedOut);
        assert!(matches!(lastfm_failure(29, ""), Failure::Later(_)));
        assert!(matches!(lastfm_failure(14, ""), Failure::Later(_)));
        assert!(matches!(lastfm_failure(6, ""), Failure::Refused(_)));
    }

    /// A tiny HTTP server that answers each request with the next of `answers` and hands the
    /// requests it got to the test.
    fn server(answers: Vec<(u16, &'static str)>) -> (String, std::thread::JoinHandle<Vec<String>>) {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let handle = std::thread::spawn(move || {
            let mut seen = Vec::new();
            for (status, body) in answers {
                let (mut stream, _) = listener.accept().unwrap();
                stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
                let mut request = Vec::new();
                let mut buf = [0u8; 4096];
                // headers, then as much body as Content-Length says
                loop {
                    let n = stream.read(&mut buf).unwrap();
                    request.extend_from_slice(&buf[..n]);
                    let text = String::from_utf8_lossy(&request).to_string();
                    if let Some(end) = text.find("\r\n\r\n") {
                        let length = text
                            .lines()
                            .find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length: ").and_then(|v| v.trim().parse::<usize>().ok()))
                            .unwrap_or(0);
                        if request.len() >= end + 4 + length {
                            break;
                        }
                    }
                    if n == 0 {
                        break;
                    }
                }
                seen.push(String::from_utf8_lossy(&request).to_string());
                let reply = format!("HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len());
                stream.write_all(reply.as_bytes()).unwrap();
            }
            seen
        });
        (address, handle)
    }

    #[test]
    fn listens_wait_while_listenbrainz_is_down_and_go_out_in_order() {
        let (address, handle) = server(vec![(503, "{}"), (200, r#"{"status":"ok"}"#), (200, r#"{"status":"ok"}"#)]);
        let (events, _rx) = mpsc::sync_channel(16);
        let accounts = Accounts { listenbrainz_token: "tok".into(), ..Accounts::default() };
        let mut w = Worker::new(accounts, events, "http://127.0.0.1:9", &address);
        let mut first = song();
        first.title = "First".into();
        w.handle(ScrobbleCmd::Scrobble { song: first, started: 1 });
        assert_eq!(w.waiting.len(), 1, "kept while the service is down");
        assert!(w.retry_at.is_some());
        w.handle(ScrobbleCmd::Scrobble { song: song(), started: 2 });
        assert_eq!(w.waiting.len(), 2, "no request while waiting for the retry");
        w.retry_at = None;
        w.flush();
        assert!(w.waiting.is_empty());
        let seen = handle.join().unwrap();
        assert!(seen[0].contains("Authorization: Token tok") || seen[0].to_ascii_lowercase().contains("authorization: token tok"));
        assert!(seen[1].contains("\"First\"") && seen[1].contains("\"listened_at\":1"));
        assert!(seen[2].contains("Burning Carousel"));
    }

    #[test]
    fn a_rejected_token_signs_out() {
        let (address, handle) = server(vec![(401, r#"{"code":401,"error":"Invalid authorization token."}"#)]);
        let (events, rx) = mpsc::sync_channel(16);
        let accounts = Accounts { listenbrainz_token: "old".into(), ..Accounts::default() };
        let mut w = Worker::new(accounts, events, "http://127.0.0.1:9", &address);
        w.handle(ScrobbleCmd::Scrobble { song: song(), started: 5 });
        assert!(w.waiting.is_empty());
        assert_eq!(w.accounts.listenbrainz_token, "");
        assert!(matches!(rx.try_recv(), Ok(ScrobbleEv::SignedOut(Service::ListenBrainz))));
        handle.join().unwrap();
    }

    #[test]
    fn a_listenbrainz_token_is_checked_before_it_is_used() {
        let (address, handle) = server(vec![
            (200, r#"{"code":200,"message":"Token valid.","valid":true,"user_name":"alex"}"#),
            (200, r#"{"code":200,"message":"Token invalid.","valid":false}"#),
        ]);
        let (events, rx) = mpsc::sync_channel(16);
        let mut w = Worker::new(Accounts::default(), events, "http://127.0.0.1:9", &address);
        w.handle(ScrobbleCmd::LinkListenBrainz { token: " good ".into(), host: ListenHost::ListenBrainz, server: String::new() });
        assert!(matches!(rx.try_recv(), Ok(ScrobbleEv::ListenBrainzLinked { user, token, server, .. }) if user == "alex" && token == "good" && server.is_empty()));
        w.handle(ScrobbleCmd::LinkListenBrainz { token: "bad".into(), host: ListenHost::ListenBrainz, server: String::new() });
        assert!(matches!(rx.try_recv(), Ok(ScrobbleEv::LinkFailed(Service::ListenBrainz, _))));
        let seen = handle.join().unwrap();
        assert!(seen[0].starts_with("GET /1/validate-token"));
    }

    fn links(w: &mut Worker, rx: &Receiver<ScrobbleEv>, host: ListenHost, server: &str) -> Result<String, String> {
        w.handle(ScrobbleCmd::LinkListenBrainz { token: " mine ".into(), host, server: server.into() });
        match rx.try_recv() {
            Ok(ScrobbleEv::ListenBrainzLinked { user, token, host: linked, server }) => {
                assert_eq!((user.as_str(), token.as_str(), linked), ("alex", "mine", host));
                Ok(server)
            }
            Ok(ScrobbleEv::LinkFailed(Service::ListenBrainz, why)) => Err(why),
            _ => panic!("neither linked nor failed"),
        }
    }

    #[test]
    fn another_server_gets_the_token_and_the_listens() {
        for (host, typed) in [(ListenHost::Tidalwave, ""), (ListenHost::Other, "/listenbrainz/1/ ")] {
            let (address, handle) = server(vec![(200, r#"{"valid":true,"user_name":"alex"}"#), (200, r#"{"status":"ok"}"#)]);
            let (events, rx) = mpsc::sync_channel(16);
            let mut w = Worker::new(Accounts::default(), events, "http://127.0.0.1:9", "http://127.0.0.1:9");
            assert_eq!(links(&mut w, &rx, host, &format!(" {address}{typed}")), Ok(format!("{address}/listenbrainz")));
            w.handle(ScrobbleCmd::Scrobble { song: song(), started: 5 });
            assert!(w.waiting.is_empty());
            let seen = handle.join().unwrap();
            assert!(seen[0].starts_with("GET /listenbrainz/1/validate-token"), "{}", seen[0]);
            assert!(seen[1].starts_with("POST /listenbrainz/1/submit-listens"), "{}", seen[1]);
        }
    }

    #[test]
    fn a_token_goes_nowhere_when_the_address_is_none() {
        let (events, rx) = mpsc::sync_channel(16);
        let mut w = Worker::new(Accounts::default(), events, "http://127.0.0.1:9", "http://127.0.0.1:9");
        assert!(links(&mut w, &rx, ListenHost::Other, "ftp://example.com").unwrap_err().contains("ftp://example.com"));
        assert_eq!(links(&mut w, &rx, ListenHost::Other, " "), Err("The address of the server is missing.".into()));
        assert!(w.accounts.listenbrainz_token.is_empty());
    }

    #[test]
    fn who_does_not_know_a_token_is_named() {
        for (host, name) in [(ListenHost::ListenBrainz, "ListenBrainz"), (ListenHost::Tidalwave, "tidalwave"), (ListenHost::Other, "The server")] {
            let (address, handle) = server(vec![(200, r#"{"valid":false}"#)]);
            let (events, rx) = mpsc::sync_channel(16);
            let mut w = Worker::new(Accounts::default(), events, "http://127.0.0.1:9", &address);
            assert_eq!(links(&mut w, &rx, host, &address), Err(format!("{name} does not know this token.")));
            handle.join().unwrap();
        }
    }

    #[test]
    fn a_server_can_be_typed_in_many_ways() {
        use ListenHost::{ListenBrainz, Other, Tidalwave};
        for (host, typed, base) in [
            (ListenBrainz, "", ""),
            (ListenBrainz, "left over", ""),
            (Tidalwave, " ", TIDALWAVE),
            (Tidalwave, "https://tidalwave.paul.wtf", TIDALWAVE),
            (Tidalwave, "waves.example.com/", "https://waves.example.com/listenbrainz"),
            (Tidalwave, "https://waves.example.com/listenbrainz/", "https://waves.example.com/listenbrainz"),
            (Other, "example.com/lb", "https://example.com/lb"),
            (Other, "https://example.com/", "https://example.com"),
            (Other, "https://example.com/lb/1", "https://example.com/lb"),
            (Other, "https://example.com/lb/1/validate-token", "https://example.com/lb"),
            (Other, "http://192.168.1.5:8000/apis/listenbrainz/", "http://192.168.1.5:8000/apis/listenbrainz"),
            (Other, "localhost:8000", "https://localhost:8000"),
        ] {
            assert_eq!(host.base(typed).as_deref(), Ok(base), "{host:?} {typed:?}");
        }
        for typed in ["ftp://example.com", "https://", "https://user:pass@example.com", "two words"] {
            assert!(Other.base(typed).is_err() && Tidalwave.base(typed).is_err(), "{typed:?}");
        }
    }
}
