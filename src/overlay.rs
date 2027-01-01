//! Optional "now playing" overlay for streaming and recording.
//!
//! A tiny HTTP server (localhost, or all interfaces if asked) with two independent parts:
//! - the overlay page (`/`, and what it loads from `/page/` and `/theme/`): a transparent card for a browser source,
//! - the API (`/api/now`, `/api/lyrics`, `/api/cover`): what plays now and next, as JSON.

use std::hash::{DefaultHasher, Hash as _, Hasher as _};
use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::model::Lyrics;
use crate::theme::shipped_fonts;

mod check;
mod colors;
pub mod looks;

use colors::Colors;
use looks::Looks;

const PAGE: &str = include_str!("overlay/page/index.html");
/// No code but its own, and no other address.
const PAGE_POLICY: &str = "Content-Security-Policy: default-src 'none'; script-src 'self'; style-src 'self' 'unsafe-inline'; \
    font-src 'self'; img-src 'self' data:; connect-src 'self'; base-uri 'none'; form-action 'none'\r\n";
/// Another website could find out what plays by trying which covers load.
const ONLY_FOR_THE_PAGE: &str = "Cross-Origin-Resource-Policy: same-origin\r\n";

/// One track as the API describes it.
#[derive(Clone, Default, PartialEq)]
pub struct Brief {
    pub id: u64,
    pub title: String,
    /// All artists, joined with ", ".
    pub artist: String,
    pub artists: Vec<String>,
    pub album: String,
    pub cover: String,
    pub duration: f64,
    pub url: String,
    pub liked: bool,
}

impl Brief {
    fn json(&self) -> serde_json::Value {
        serde_json::json!({
            "id": self.id,
            "title": self.title,
            "artist": self.artist,
            "artists": self.artists,
            "album": self.album,
            "duration": self.duration,
            "cover": self.cover,
            "url": self.url,
            "liked": self.liked,
        })
    }

}

/// What is playing now and what follows.
#[derive(Clone, Default, PartialEq)]
pub struct Song {
    pub now: Brief,
    pub next: Option<Brief>,
}

/// The audio values of the song that plays, each `None` if unknown.
#[derive(Clone, Copy, Default, PartialEq)]
pub struct Quality {
    pub bits: Option<u32>,
    pub rate: Option<u32>,
}

/// The lyrics of the song that plays.
#[derive(Clone, Copy)]
pub struct SongLyrics<'a> {
    pub song: u64,
    /// `None` while they are loading.
    pub lyrics: Option<&'a Lyrics>,
    pub is_of_lrclib: bool,
    /// Changes with `lyrics`.
    pub rev: u64,
    pub duration: f64,
    pub offset_ms: i32,
}

impl SongLyrics<'_> {
    fn json(&self) -> serde_json::Value {
        // to the millisecond, which hides what adding up floating numbers leaves behind
        let time = |seconds: f64| (seconds * 1000.0).round() / 1000.0;
        let known = self.lyrics.filter(|lyrics| !(lyrics.plain.trim().is_empty() && lyrics.synced.is_empty()));
        let lines = known.map_or_default(|lyrics| crate::lyrics::build(lyrics, self.duration));
        let lines = lines.iter().map(|line| {
            let words = line.words.iter().zip(line.sung.iter().flatten()).map(|(text, (start, end))| serde_json::json!({ "start": time(*start), "end": time(*end), "text": text }));
            serde_json::json!({ "start": time(line.start), "end": time(line.end), "text": line.words.join(" "), "words": words.collect::<Vec<_>>() })
        });
        serde_json::json!({
            "id": self.song,
            "status": if self.lyrics.is_none() { "loading" } else if known.is_some() { "ready" } else { "none" },
            "source": known.map(|_| if self.is_of_lrclib { "lrclib" } else { "tidal" }),
            "offset": f64::from(self.offset_ms) / 1000.0,
            "text": known.map_or("", |lyrics| &lyrics.plain),
            "lines": lines.collect::<Vec<_>>(),
        })
    }
}

/// The lyrics that were told last.
struct Told {
    /// Song, `rev` and offset.
    of: (u64, u64, i32),
    answer: serde_json::Value,
    /// Of the address where the page gets them. `None`: no line with a time has a text to show.
    number: Option<u64>,
}

/// Who asked for lyrics within this time wants those of the next song too.
const LYRICS_WANTED_FOR: Duration = Duration::from_secs(10);

/// Who asked for a waveform within this time wants that of the next song too.
const WAVE_WANTED_FOR: Duration = Duration::from_secs(10);
pub const WAVE_PARTS: usize = 240;

/// Which parts of the server answer.
#[derive(Clone, Copy, Default, PartialEq)]
pub struct Features {
    pub page: bool,
    pub api: bool,
    /// Pages from any site may read the answers (CORS for every origin).
    pub any_origin: bool,
}

impl Features {
    pub fn any(self) -> bool {
        self.page || self.api
    }
}

/// A downloaded cover: the file as TIDAL sent it, and its colours.
struct Cover {
    bytes: Vec<u8>,
    colors: Colors,
}

struct Failure {
    at: Instant,
    /// How long until the next try.
    wait: Duration,
}

type Fetched = Result<Arc<Cover>, Failure>;

/// Doubled after each failure.
const COVER_RETRY_AFTER: Duration = Duration::from_secs(10);
const COVER_RETRY_AT_MOST: Duration = Duration::from_secs(600);
/// Who asked for the page within this time needs the next cover too.
const PAGE_WANTED_FOR: Duration = Duration::from_secs(10);

#[derive(Default)]
struct Shared {
    song: Option<Song>,
    playing: bool,
    position: f64,
    since: Option<Instant>,
    speed: f64,
    features: Features,
    /// The id of the chosen one.
    theme: String,
    /// Whether the pages that say nothing about lyrics get them.
    page_lyrics: bool,
    quality: Quality,
    /// Those of the current and the next song, by address.
    covers: Vec<(String, Fetched)>,
    /// The addresses a thread is fetching.
    fetching: Vec<String>,
    /// When somebody asked for `/overlay.json` last.
    page_asked: Option<Instant>,
    lyrics: Option<Told>,
    /// When somebody asked for lyrics last.
    lyrics_asked: Option<Instant>,
    /// The waveform that was told last, and its song.
    wave: Option<(u64, Vec<u8>)>,
    /// When somebody asked for a waveform last.
    wave_asked: Option<Instant>,
}

impl Shared {
    fn wants_lyrics(&self) -> bool {
        self.lyrics_asked.is_some_and(|at| at.elapsed() < LYRICS_WANTED_FOR)
    }

    fn told_of_song(&self) -> Option<&Told> {
        let song = self.song.as_ref()?.now.id;
        self.lyrics.as_ref().filter(|told| told.of.0 == song)
    }

    fn wants_wave(&self) -> bool {
        self.wave_asked.is_some_and(|at| at.elapsed() < WAVE_WANTED_FOR)
    }

    fn cover_urls(&self) -> [&str; 2] {
        let Some(song) = &self.song else { return ["", ""] };
        [&song.now.cover, song.next.as_ref().map_or("", |next| &next.cover)]
    }

    fn cover(&self, url: &str) -> Option<&Arc<Cover>> {
        self.covers.iter().find(|(of, _)| of == url)?.1.as_ref().ok()
    }

    /// Fetch what is missing, and drop the covers of other songs. `shared` is what holds `self`.
    fn fetch_covers(&mut self, shared: &Arc<Mutex<Self>>) {
        let [now, next] = self.cover_urls().map(str::to_string);
        self.covers.retain(|(url, _)| *url == now || *url == next);
        let is_page_asking = self.page_asked.is_some_and(|at| at.elapsed() < PAGE_WANTED_FOR);
        for url in [Some(now), is_page_asking.then_some(next)].into_iter().flatten() {
            let is_settled = self.covers.iter().any(|(of, fetched)| *of == url && fetched.as_ref().err().is_none_or(|failure| failure.at.elapsed() < failure.wait));
            if url.is_empty() || is_settled || self.fetching.contains(&url) {
                continue;
            }
            self.fetching.push(url.clone());
            let shared = shared.clone();
            std::thread::spawn(move || {
                let mut fetch = Fetch { shared, url, cover: None };
                fetch.cover = fetch_cover(&fetch.url, crate::net::cached_cover);
            });
        }
    }
}

/// Tells the result when it is dropped, so that a panic counts as a failure.
struct Fetch {
    shared: Arc<Mutex<Shared>>,
    url: String,
    cover: Option<Cover>,
}

impl Drop for Fetch {
    fn drop(&mut self) {
        let Ok(mut s) = self.shared.lock() else { return };
        s.fetching.retain(|of| *of != self.url);
        if !s.cover_urls().contains(&self.url.as_str()) {
            return;
        }
        let last = s.covers.iter().position(|(of, _)| *of == self.url).and_then(|at| s.covers.swap_remove(at).1.err());
        let wait = last.map_or(COVER_RETRY_AFTER, |last| (last.wait * 2).min(COVER_RETRY_AT_MOST));
        let fetched = self.cover.take().map(Arc::new).ok_or_else(|| Failure { at: Instant::now(), wait });
        s.covers.push((std::mem::take(&mut self.url), fetched));
    }
}

/// The running server (or nothing, while the overlay is off).
pub struct Overlay {
    shared: Arc<Mutex<Shared>>,
    looks: Arc<Looks>,
    server: Option<(u16, bool, Arc<AtomicBool>)>,
    /// Why the last start failed.
    pub error: Option<String>,
}

impl Overlay {
    /// `dir`: the folder of the themes.
    pub fn new(dir: PathBuf) -> Self {
        Self { shared: Arc::default(), looks: Looks::new(dir), server: None, error: None }
    }

    pub fn looks(&self) -> &Arc<Looks> {
        &self.looks
    }

    /// Start, stop or move the server so it matches the setting.
    /// `all_interfaces`: listen on 0.0.0.0 (other devices can connect) instead of 127.0.0.1.
    pub fn apply(&mut self, enabled: bool, port: u16, all_interfaces: bool) {
        let mut restarting = false;
        if let Some((running, wide, stop)) = &self.server {
            if enabled && *running == port && *wide == all_interfaces {
                return;
            }
            stop.store(true, Ordering::Relaxed);
            self.server = None;
            restarting = true;
        }
        if !enabled {
            self.error = None;
            return;
        }
        let host = if all_interfaces { Ipv4Addr::UNSPECIFIED } else { Ipv4Addr::LOCALHOST };
        let addr = SocketAddr::from((host, port));
        let mut bound = TcpListener::bind(addr);
        // the old server lets go of its port within a moment
        for _ in 0..4 {
            if !restarting || bound.is_ok() {
                break;
            }
            std::thread::sleep(Duration::from_millis(60));
            bound = TcpListener::bind(addr);
        }
        match bound.and_then(|l| l.set_nonblocking(true).map(|()| l)) {
            Ok(listener) => {
                let stop = Arc::new(AtomicBool::new(false));
                let (shared, looks, flag) = (self.shared.clone(), self.looks.clone(), stop.clone());
                std::thread::spawn(move || serve(listener, shared, looks, flag));
                self.server = Some((port, all_interfaces, stop));
                self.error = None;
            }
            Err(e) => self.error = Some(format!("Port {port}: {e}")),
        }
    }

    pub fn set_features(&self, features: Features) {
        if let Ok(mut s) = self.shared.lock() {
            s.features = features;
        }
    }

    /// The theme of the pages that ask for none, by its id (cheap; call every frame).
    pub fn set_theme(&self, id: &str) {
        if let Ok(mut s) = self.shared.lock() {
            if s.theme != id {
                id.clone_into(&mut s.theme);
            }
        }
    }

    /// Whether the pages that say nothing about lyrics get them (cheap; call every frame).
    pub fn set_page_lyrics(&self, on: bool) {
        if let Ok(mut s) = self.shared.lock() {
            s.page_lyrics = on;
        }
    }

    pub fn running(&self) -> bool {
        self.server.is_some()
    }

    /// Tell the overlay what plays now (cheap; call every frame). The song runs on from `position`
    /// since `since` at `speed`, or stands there.
    pub fn set(&self, song: Option<Song>, playing: bool, position: f64, since: Option<Instant>, speed: f64, quality: Quality) {
        if self.server.is_none() {
            return;
        }
        if let Ok(mut s) = self.shared.lock() {
            s.song = song;
            s.playing = playing;
            s.position = position;
            s.since = since;
            s.speed = speed;
            s.quality = quality;
            s.fetch_covers(&self.shared);
        }
    }
}

impl Overlay {
    /// Somebody asks the API or a page for lyrics, which nothing else may load.
    pub fn wants_lyrics(&self) -> bool {
        self.shared.lock().is_ok_and(|s| s.wants_lyrics())
    }

    pub fn set_lyrics(&self, new: &SongLyrics) {
        let Ok(mut s) = self.shared.lock() else { return };
        let of = (new.song, new.rev, new.offset_ms);
        if s.lyrics.as_ref().is_none_or(|told| told.of != of) {
            let answer = new.json();
            let has_text = answer["lines"].as_array().into_iter().flatten().any(|line| line["text"] != "");
            let number = has_text.then(|| {
                let mut number = DefaultHasher::new();
                answer.to_string().hash(&mut number);
                number.finish()
            });
            s.lyrics = Some(Told { of, answer, number });
        }
    }

    /// An overlay asks for the waveform of the song that plays, and so wants that of the next one too.
    pub fn wants_wave(&self) -> bool {
        self.shared.lock().is_ok_and(|s| s.wants_wave())
    }

    /// `wave`: the heights of the [`WAVE_PARTS`] parts of the whole song, 0 to 100. Worked out only if the one of
    /// this song was not told last.
    pub fn set_wave(&self, song: u64, wave: impl FnOnce() -> Vec<u8>) {
        let Ok(mut s) = self.shared.lock() else { return };
        if s.wave.as_ref().is_none_or(|(told, _)| *told != song) {
            s.wave = Some((song, wave()));
        }
    }
}

#[cfg(test)]
impl Overlay {
    pub fn chosen_theme(&self) -> String {
        self.shared.lock().unwrap().theme.clone()
    }

    pub fn ask_for_lyrics(&self, ago: Duration) {
        self.shared.lock().unwrap().lyrics_asked = Instant::now().checked_sub(ago);
    }

    pub fn ask_for_wave(&self, ago: Duration) {
        self.shared.lock().unwrap().wave_asked = Instant::now().checked_sub(ago);
    }

    pub fn told_wave(&self) -> Option<(u64, Vec<u8>)> {
        self.shared.lock().unwrap().wave.clone()
    }

    pub fn is_fetching_covers(&self) -> bool {
        !self.shared.lock().unwrap().fetching.is_empty()
    }

    pub fn ask_as_page(&self, ago: Duration) {
        self.shared.lock().unwrap().page_asked = Instant::now().checked_sub(ago);
    }

    pub fn age_cover_failures(&self, ago: Duration) {
        for (_, fetched) in &mut self.shared.lock().unwrap().covers {
            if let Err(failure) = fetched {
                failure.at = Instant::now().checked_sub(ago).unwrap();
            }
        }
    }

    /// The answer to `/api/now`.
    pub fn told(&self) -> serde_json::Value {
        snapshot(&self.shared, false)
    }

    pub fn told_place(&self) -> f64 {
        self.told()["position"].as_f64().unwrap()
    }

    pub fn told_lyrics(&self) -> serde_json::Value {
        self.shared.lock().unwrap().lyrics.as_ref().map_or_default(|told| told.answer.clone())
    }
}

impl Drop for Overlay {
    fn drop(&mut self) {
        if let Some((_, _, stop)) = &self.server {
            stop.store(true, Ordering::Relaxed);
        }
    }
}

/// Connections answered at the same time; more are turned away (a flood of connections from the
/// network must not start thousands of threads).
const MAX_CONNECTIONS: usize = 16;

#[allow(clippy::needless_pass_by_value, reason = "the server thread owns what it serves")]
fn serve(listener: TcpListener, shared: Arc<Mutex<Shared>>, looks: Arc<Looks>, stop: Arc<AtomicBool>) {
    let open = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    while !stop.load(Ordering::Relaxed) {
        match listener.accept() {
            Ok((stream, _)) => {
                if open.fetch_add(1, Ordering::SeqCst) >= MAX_CONNECTIONS {
                    open.fetch_sub(1, Ordering::SeqCst);
                    drop(stream);
                    continue;
                }
                let (shared, looks, open) = (shared.clone(), looks.clone(), open.clone());
                std::thread::spawn(move || {
                    let _ = handle(stream, &shared, &looks);
                    open.fetch_sub(1, Ordering::SeqCst);
                });
            }
            Err(_) => std::thread::sleep(Duration::from_millis(100)),
        }
    }
}

fn handle(mut stream: TcpStream, shared: &Arc<Mutex<Shared>>, looks: &Arc<Looks>) -> std::io::Result<()> {
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(Duration::from_secs(3)))?;
    stream.set_write_timeout(Some(Duration::from_secs(3)))?;
    let mut buf = [0u8; 16 * 1024];
    let n = stream.read(&mut buf)?;
    let request = String::from_utf8_lossy(&buf[..n]);
    let mut parts = request.lines().next().unwrap_or("").split_whitespace();
    let (method, target) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    if method != "GET" && method != "HEAD" {
        return respond(&mut stream, "405 Method Not Allowed", "text/plain", None, "", "");
    }
    let features = shared.lock().map_or_default(|s| s.features);
    let header = |name: &str| {
        request.lines().skip(1).take_while(|l| !l.is_empty()).find_map(|l| {
            let (key, value) = l.split_once(':')?;
            key.trim().eq_ignore_ascii_case(name).then(|| value.trim().to_string())
        })
    };
    // a name that is not an address could point at us through someone else's DNS (rebinding)
    let Some(host) = header("Host").filter(|h| host_allowed(h)) else {
        return respond(&mut stream, "421 Misdirected Request", "text/plain", None, "", "use the address, not a name");
    };
    let origin = header("Origin");
    let cors = match origin.as_deref() {
        None => None,
        Some(o) if features.any_origin => Some(o.to_string()),
        Some(o) if o.strip_prefix("http://") == Some(host.as_str()) => Some(o.to_string()),
        // Also "null". Local files send it, but a sandboxed <iframe> does too, which any website can open.
        Some(_) => return respond(&mut stream, "403 Forbidden", "application/json", None, "", r#"{"error":"other websites and local files may not read this (see Oxytide's settings)"}"#),
    };
    let cors = cors.as_deref();
    // An <img> on another website sends no Origin. With a long address it could push this header out of `buf`.
    let is_whole = request.lines().any(str::is_empty);
    let may_load = features.any_origin || (is_whole && header("Sec-Fetch-Site").as_deref() != Some("cross-site"));
    let is_for_the_page = path == "/overlay.json" || path.starts_with("/page/") || path.starts_with("/theme/");
    let more = if is_for_the_page && !features.any_origin { ONLY_FOR_THE_PAGE } else { "" };
    let allowed = match path {
        "/" | "/index.html" => features.page,
        _ if is_for_the_page => features.page,
        p if p.starts_with("/api/") => features.api,
        _ => true,
    };
    if !allowed {
        return respond(&mut stream, "404 Not Found", "application/json", cors, more, r#"{"error":"switched off in Oxytide's settings"}"#);
    }
    match path {
        "/" | "/index.html" => respond(&mut stream, "200 OK", "text/html; charset=utf-8", cors, PAGE_POLICY, PAGE),
        "/overlay.json" => {
            if let Ok(mut s) = shared.lock() {
                s.page_asked = Some(Instant::now());
                s.fetch_covers(shared);
            }
            let mut told = snapshot(shared, true);
            told["theme"] = theme_address(shared, looks, query).into();
            told["lyrics"] = lyrics_address(shared, query, &told["track"], may_load).into();
            if query.split('&').any(|part| part == "wave=1") {
                add_wave(shared, &mut told["track"], may_load);
            }
            respond(&mut stream, "200 OK", "application/json", cors, more, &told.to_string())
        }
        "/api/now" => respond(&mut stream, "200 OK", "application/json", cors, more, &snapshot(shared, false).to_string()),
        "/api/lyrics" => {
            let body = lyrics_answer(shared, may_load).to_string();
            respond(&mut stream, "200 OK", "application/json", cors, more, &body)
        }
        "/api/cover" => respond_cover(&mut stream, shared, None, cors, more),
        p => {
            if let Some(song) = p.strip_prefix("/page/cover/").and_then(|id| id.parse().ok()) {
                return respond_cover(&mut stream, shared, Some(song), cors, more);
            }
            if let Some(number) = p.strip_prefix("/page/lyrics/").and_then(|number| number.parse().ok()) {
                return respond_lyrics(&mut stream, shared, number, cors, more);
            }
            if let Some((kind, file)) = p.strip_prefix("/page/").and_then(page_file) {
                return respond_bytes(&mut stream, "200 OK", kind, cors, more, file);
            }
            match p.strip_prefix("/theme/").map(unversioned).and_then(decode).and_then(|name| theme_file(looks, &name)) {
                Some((kind, file)) => respond_bytes(&mut stream, "200 OK", kind, cors, more, &file),
                None => respond(&mut stream, "404 Not Found", "text/plain", cors, more, "not found"),
            }
        }
    }
}

/// The type and the content of a file that the page itself needs.
fn page_file(name: &str) -> Option<(&'static str, &'static [u8])> {
    match name {
        "base.css" => Some(("text/css; charset=utf-8", include_bytes!("overlay/page/base.css"))),
        "overlay.js" => Some(("text/javascript; charset=utf-8", include_bytes!("overlay/page/overlay.js"))),
        _ => Some(("font/ttf", shipped_fonts::data(name.strip_suffix(".ttf")?)?)),
    }
}

/// Where the theme for a page is. The address changes with each version of it. `None` while it is not known what
/// to show: the page keeps what it has.
///
/// The version is a part of the path, so that a relative `url()` changes with it: a browser keeps a picture for as
/// long as its address is the same.
fn theme_address(shared: &Mutex<Shared>, looks: &Arc<Looks>, query: &str) -> Option<String> {
    let asked = query.split('&').find_map(|part| part.strip_prefix("theme=")).and_then(decode);
    let chosen = shared.lock().map_or_default(|s| s.theme.clone());
    let (id, version) = looks.pick(asked.as_deref(), &chosen)?;
    Some(format!("/theme/{version}/{id}.css"))
}

/// Without the version that stands before the name of a file in a theme's address.
fn unversioned(path: &str) -> &str {
    match path.split_once('/') {
        Some((version, name)) if !version.is_empty() && version.bytes().all(|byte| byte.is_ascii_digit()) => name,
        _ => path,
    }
}

/// The type and the content of a theme, or of a font or a picture beside the themes.
fn theme_file(looks: &Arc<Looks>, name: &str) -> Option<(&'static str, Vec<u8>)> {
    match name.strip_suffix(".css") {
        Some(id) => looks::is_id(id).then(|| looks.text(id))?.map(|css| ("text/css; charset=utf-8", css.into_bytes())),
        None => Some((looks::kind(name)?, looks.file(name)?)),
    }
}

/// A part of an address in which `%20` and the like stand for bytes.
fn decode(text: &str) -> Option<String> {
    let mut parts = text.split('%');
    let mut bytes = parts.next()?.as_bytes().to_vec();
    for part in parts {
        let (code, rest) = part.split_at_checked(2).filter(|(code, _)| code.bytes().all(|b| b.is_ascii_hexdigit()))?;
        bytes.push(u8::from_str_radix(code, 16).ok()?);
        bytes.extend_from_slice(rest.as_bytes());
    }
    String::from_utf8(bytes).ok()
}

/// The cover of the current song, or of the one of the current and the next with the id `song`.
fn respond_cover(stream: &mut TcpStream, shared: &Mutex<Shared>, song: Option<u64>, cors: Option<&str>, more: &str) -> std::io::Result<()> {
    let cover = shared.lock().ok().and_then(|s| {
        let told = s.song.as_ref()?;
        let of = [Some(&told.now), told.next.as_ref()].into_iter().flatten().find(|of| song.is_none_or(|id| of.id == id))?;
        s.cover(&of.cover).cloned()
    });
    match cover {
        Some(cover) => {
            let kind = if cover.bytes.starts_with(&[0x89, b'P', b'N', b'G']) { "image/png" } else { "image/jpeg" };
            respond_bytes(stream, "200 OK", kind, cors, more, &cover.bytes)
        }
        None => respond(stream, "404 Not Found", "application/json", cors, more, r#"{"error":"no cover"}"#),
    }
}

/// The lyrics of the current song, if `number` is that of their address.
fn respond_lyrics(stream: &mut TcpStream, shared: &Mutex<Shared>, number: u64, cors: Option<&str>, more: &str) -> std::io::Result<()> {
    let answer = shared.lock().ok().and_then(|s| s.told_of_song().filter(|told| told.number == Some(number)).map(|told| told.answer.to_string()));
    match answer {
        Some(answer) => respond(stream, "200 OK", "application/json", cors, more, &answer),
        None => respond(stream, "404 Not Found", "application/json", cors, more, r#"{"error":"no lyrics"}"#),
    }
}

/// A `Host` the server answers to: `localhost` or an IP address, with or without the port.
fn host_allowed(host: &str) -> bool {
    let name = if let Some(rest) = host.strip_prefix('[') {
        // [v6]:port
        return rest.split_once(']').is_some_and(|(ip, port)| ip.parse::<std::net::Ipv6Addr>().is_ok() && (port.is_empty() || port.strip_prefix(':').is_some_and(|p| p.parse::<u16>().is_ok())));
    } else {
        match host.rsplit_once(':') {
            Some((name, port)) if port.parse::<u16>().is_ok() => name,
            Some(_) => return false,
            None => host,
        }
    };
    name.eq_ignore_ascii_case("localhost") || name.parse::<Ipv4Addr>().is_ok()
}

/// `cached`: the file that Oxytide has on its disk for an address.
fn fetch_cover(url: &str, cached: impl FnOnce(&str) -> Option<Vec<u8>>) -> Option<Cover> {
    #[cfg(test)]
    assert!(!url.ends_with("/panic.png"), "the test wants it");
    if let Some(bytes) = cached(url).filter(|bytes| crate::net::decode_cover(bytes).is_some()) {
        let colors = Colors::of_cover(&bytes);
        return Some(Cover { bytes, colors });
    }
    // the songs of the tests have addresses at TIDAL
    if cfg!(test) && !url.starts_with("http://127.0.0.1:") {
        return None;
    }
    let resp = crate::http::blocking(Duration::from_secs(10)).ok()?.get(url).send().ok()?.error_for_status().ok()?;
    let bytes = crate::http::body_blocking(resp, crate::http::MAX_IMAGE).ok()?;
    // a picture, not an error page
    image::guess_format(&bytes).ok()?;
    let colors = Colors::of_cover(&bytes);
    Some(Cover { bytes, colors })
}

fn position_now(s: &Shared) -> f64 {
    s.position + s.since.map_or(0.0, |since| since.elapsed().as_secs_f64() * s.speed)
}

/// The answer to `/api/now`; `for_page`: to `/overlay.json`, which tells the colours too.
fn snapshot(shared: &Mutex<Shared>, for_page: bool) -> serde_json::Value {
    let Ok(s) = shared.lock() else {
        return serde_json::json!({ "active": false, "playing": false, "track": null, "next": null });
    };
    let Some(song) = &s.song else {
        return serde_json::json!({ "active": false, "playing": false, "track": null, "next": null });
    };
    let duration = song.now.duration.max(0.0);
    let position = position_now(&s).min(duration);
    let track = |of: &Brief| {
        let mut told = of.json();
        if for_page {
            told["colors"] = serde_json::json!(s.cover(&of.cover).map(|cover| cover.colors.json()));
        }
        told
    };
    serde_json::json!({
        "active": true,
        "playing": s.playing,
        "position": position,
        "duration": duration,
        "progress": if duration > 0.0 { position / duration } else { 0.0 },
        "track": track(&song.now),
        "next": song.next.as_ref().map(track),
        "quality": { "bits": s.quality.bits, "rate": s.quality.rate },
    })
}

/// Adds the waveform to the song `track` of an answer: `null` until it is there. With `may_load` the app hears that
/// somebody wants it.
fn add_wave(shared: &Mutex<Shared>, track: &mut serde_json::Value, may_load: bool) {
    let Ok(mut s) = shared.lock() else { return };
    let is_news = may_load && !s.wants_wave();
    if may_load {
        s.wave_asked = Some(Instant::now());
    }
    if track.is_object() {
        let wave = s.wave.as_ref().filter(|(song, _)| track["id"] == *song);
        track["wave"] = serde_json::json!(wave.map(|(_, wave)| wave));
    }
    drop(s);
    if is_news {
        crate::wake::wake();
    }
}

/// Somebody wants the lyrics, which the app has to hear of if it did not load them.
fn note_lyrics_asked(shared: &Mutex<Shared>) {
    let Ok(mut s) = shared.lock() else { return };
    let was_wanted = s.wants_lyrics();
    s.lyrics_asked = Some(Instant::now());
    drop(s);
    if !was_wanted {
        crate::wake::wake();
    }
}

/// Where the page gets the lyrics of the song `track` of an answer. `None` if it wants none or there are none to show.
/// `may_load`: see [`add_wave`].
fn lyrics_address(shared: &Mutex<Shared>, query: &str, track: &serde_json::Value, may_load: bool) -> Option<String> {
    let asked = query.split('&').find_map(|part| match part {
        "lyrics=1" => Some(true),
        "lyrics=0" => Some(false),
        _ => None,
    });
    if !asked.unwrap_or_else(|| shared.lock().is_ok_and(|s| s.page_lyrics)) {
        return None;
    }
    if may_load {
        note_lyrics_asked(shared);
    }
    let s = shared.lock().ok()?;
    let number = s.lyrics.as_ref().filter(|told| track["id"] == told.of.0)?.number?;
    Some(format!("/page/lyrics/{number}"))
}

fn lyrics_answer(shared: &Mutex<Shared>, may_load: bool) -> serde_json::Value {
    if may_load {
        note_lyrics_asked(shared);
    }
    let nothing = || serde_json::json!({ "id": null, "status": "none", "source": null, "offset": 0.0, "text": "", "lines": [] });
    let Ok(s) = shared.lock() else { return nothing() };
    s.song.as_ref().map_or_else(nothing, |song| {
        let loading = SongLyrics { song: song.now.id, lyrics: None, is_of_lrclib: false, rev: 0, duration: 0.0, offset_ms: 0 };
        s.told_of_song().map_or_else(|| loading.json(), |told| told.answer.clone())
    })
}

fn respond(stream: &mut TcpStream, status: &str, kind: &str, cors: Option<&str>, more: &str, body: &str) -> std::io::Result<()> {
    respond_bytes(stream, status, kind, cors, more, body.as_bytes())
}

/// `cors`: the origin that may read the answer (none: only pages from this server, OBS and tools). `more`: further
/// lines of the head.
fn respond_bytes(stream: &mut TcpStream, status: &str, kind: &str, cors: Option<&str>, more: &str, body: &[u8]) -> std::io::Result<()> {
    // the origin came from the request: keep it to one header line
    let cors = cors
        .filter(|o| o.bytes().all(|b| b.is_ascii_graphic())).map_or_else(|| "Vary: Origin\r\n".to_string(), |o| format!("Access-Control-Allow-Origin: {o}\r\nVary: Origin\r\n"));
    let head = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nCache-Control: no-store\r\n\
         X-Content-Type-Options: nosniff\r\n{more}{cors}Connection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(head.as_bytes())?;
    stream.write_all(body)?;
    stream.flush()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::files::tests::Folder;

    fn get(port: u16, path: &str) -> String {
        raw(port, &format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n"))
    }

    fn raw(port: u16, request: &str) -> String {
        let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
        s.write_all(request.as_bytes()).unwrap();
        let mut out = Vec::new();
        s.read_to_end(&mut out).unwrap();
        String::from_utf8_lossy(&out).into_owned()
    }

    fn brief(id: u64, title: &str) -> Brief {
        Brief { id, title: title.into(), artist: "A".into(), artists: vec!["A".into()], duration: 100.0, ..Default::default() }
    }

    // Ports below 32768: from there on Linux gives them to outgoing connections.
    #[test]
    fn serves_page_and_api_independently() {
        let mut o = Overlay::new(no_themes());
        o.set_features(Features { page: true, api: true, any_origin: false });
        o.apply(true, 27231, false);
        assert!(o.running(), "{:?}", o.error);
        assert!(get(27231, "/").contains("<title>"));
        assert!(get(27231, "/api/now").contains("\"active\":false"));
        o.set(Some(Song { now: brief(1, "T"), next: None }), true, 12.0, Instant::now().checked_sub(Duration::from_secs(10)), 0.92, Quality::default());
        let place = o.told_place();
        assert!((21.2..21.4).contains(&place), "it runs at its speed: {place}");
        o.set(Some(Song { now: brief(1, "T"), next: Some(brief(2, "N")) }), false, 12.0, None, 1.0, Quality::default());
        let json = get(27231, "/api/now");
        assert!(json.contains("\"title\":\"T\"") && json.contains("\"position\":12.0"), "{json}");
        o.set(Some(Song { now: Brief { liked: true, ..brief(1, "T") }, next: Some(brief(2, "N")) }), false, 12.0, None, 1.0, Quality::default());
        let liked = body(&get(27231, "/api/now"));
        assert_eq!((&liked["track"]["liked"], &liked["next"]["liked"]), (&true.into(), &false.into()));
        assert!(json.contains("\"next\":{") && json.contains("\"title\":\"N\"") && json.contains("\"progress\":0.12"), "{json}");
        assert!(get(27231, "/api/cover").starts_with("HTTP/1.1 404"), "no cover without url");
        assert!(get(27231, "/card.rgba").starts_with("HTTP/1.1 404"), "the recorder card is gone");
        assert!(get(27231, "/nope").starts_with("HTTP/1.1 404"));

        o.set_features(Features { page: false, api: true, any_origin: false });
        assert!(get(27231, "/").contains("switched off"));
        assert!(get(27231, "/overlay.json").contains("switched off"));
        assert!(get(27231, "/api/now").contains("\"title\":\"T\""));
        o.set_features(Features { page: true, api: false, any_origin: false });
        assert!(get(27231, "/api/now").contains("switched off"));
        assert!(get(27231, "/overlay.json").contains("\"title\":\"T\""));

        o.apply(false, 27231, false);
        std::thread::sleep(Duration::from_millis(300));
        assert!(TcpStream::connect(("127.0.0.1", 27231)).is_err());
    }

    #[test]
    fn listens_on_all_interfaces_only_when_asked() {
        // this computer's address on the network (skip where there is none)
        let lan = std::net::UdpSocket::bind("0.0.0.0:0")
            .and_then(|u| u.connect("192.0.2.1:9").map(|()| u))
            .and_then(|u| u.local_addr())
            .map(|a| a.ip());
        let Ok(lan) = lan.map(|ip| ip.to_string()) else { return };
        if lan.starts_with("127.") {
            return;
        }
        let mut o = Overlay::new(no_themes());
        o.set_features(Features { page: true, api: false, any_origin: false });
        o.apply(true, 27233, false);
        assert!(TcpStream::connect((lan.as_str(), 27233)).is_err(), "closed to the network by default");
        o.apply(true, 27233, true);
        assert!(TcpStream::connect((lan.as_str(), 27233)).is_ok(), "open on {lan}");
        assert!(TcpStream::connect(("127.0.0.1", 27233)).is_ok());
    }

    #[test]
    fn only_addresses_are_accepted_as_host() {
        for ok in ["127.0.0.1:4723", "localhost:4723", "LOCALHOST", "192.168.1.20:4723", "[::1]:4723", "[::1]"] {
            assert!(host_allowed(ok), "{ok}");
        }
        for bad in ["evil.example:4723", "evil.example", "127.0.0.1.nip.io:4723", "localhost:x", "", "[::1]x", "[evil]:1"] {
            assert!(!host_allowed(bad), "{bad}");
        }
    }

    #[test]
    fn other_websites_may_not_read_the_api() {
        let mut o = Overlay::new(no_themes());
        o.set_features(Features { page: true, api: true, any_origin: false });
        o.apply(true, 27234, false);
        let ask = |host: &str, origin: Option<&str>| {
            let origin = origin.map_or_else(String::new, |o| format!("Origin: {o}\r\n"));
            raw(27234, &format!("GET /api/now HTTP/1.1\r\nHost: {host}\r\n{origin}\r\n"))
        };
        // OBS, curl: no origin, no CORS header needed
        let plain = ask("127.0.0.1:27234", None);
        assert!(plain.starts_with("HTTP/1.1 200") && !plain.contains("Access-Control-Allow-Origin"), "{plain}");
        // the overlay page itself
        assert!(ask("127.0.0.1:27234", Some("http://127.0.0.1:27234")).contains("Access-Control-Allow-Origin: http://127.0.0.1:27234"));
        // a local file, but also a sandboxed <iframe> on any website
        let nameless = ask("127.0.0.1:27234", Some("null"));
        assert!(nameless.starts_with("HTTP/1.1 403") && !nameless.contains("Access-Control-Allow-Origin"), "{nameless}");
        // another site, and DNS rebinding
        assert!(ask("127.0.0.1:27234", Some("https://evil.example")).starts_with("HTTP/1.1 403"));
        assert!(ask("evil.example:27234", Some("http://evil.example:27234")).starts_with("HTTP/1.1 421"));
        assert!(raw(27234, "GET /api/now HTTP/1.1\r\n\r\n").starts_with("HTTP/1.1 421"), "no Host");
        // switched on in the settings
        o.set_features(Features { page: true, api: true, any_origin: true });
        assert!(ask("127.0.0.1:27234", Some("https://widgets.example")).contains("Access-Control-Allow-Origin: https://widgets.example"));
        assert!(ask("127.0.0.1:27234", Some("null")).contains("Access-Control-Allow-Origin: null"));
        assert!(ask("evil.example:27234", None).starts_with("HTTP/1.1 421"), "rebinding stays refused");
        o.apply(false, 27234, false);
    }

    fn body(answer: &str) -> serde_json::Value {
        serde_json::from_str(answer.split_once("\r\n\r\n").unwrap().1).unwrap()
    }

    #[test]
    fn lyrics_are_told_to_who_asks() {
        let mut o = Overlay::new(no_themes());
        o.set_features(Features { page: true, api: false, any_origin: false });
        o.apply(true, 27235, false);
        let ask = || body(&get(27235, "/api/lyrics"));
        assert!(get(27235, "/api/lyrics").starts_with("HTTP/1.1 404") && !o.wants_lyrics(), "the API is off");
        o.set_features(Features { page: false, api: true, any_origin: false });
        get(27235, "/api/now");
        assert!(!o.wants_lyrics(), "nobody asked for lyrics");
        assert_eq!(ask(), serde_json::json!({ "id": null, "status": "none", "source": null, "offset": 0.0, "text": "", "lines": [] }));
        assert!(o.wants_lyrics());

        o.set(Some(Song { now: brief(1, "T"), next: None }), false, 0.0, None, 1.0, Quality::default());
        assert_eq!((&ask()["id"], &ask()["status"]), (&1.into(), &"loading".into()));
        let lyrics = Lyrics { plain: "Hey you\n\nBye".into(), synced: vec![(1.0, "Hey you".into()), (3.0, String::new()), (5.0, "Bye".into())], word_times: vec![vec![(1.0, 1.2 + 0.3), (1.5, 0.1 + 0.2 + 1.7)], vec![], vec![]] };
        o.set_lyrics(&SongLyrics { song: 1, lyrics: Some(&lyrics), is_of_lrclib: true, rev: 1, duration: 100.0, offset_ms: -250 });
        let line = |start: f64, end: f64, text: &str, words: serde_json::Value| serde_json::json!({ "start": start, "end": end, "text": text, "words": words });
        let words = serde_json::json!([{ "start": 1.0, "end": 1.5, "text": "Hey" }, { "start": 1.5, "end": 2.0, "text": "you" }]);
        let empty = serde_json::json!([]);
        let lines = [line(1.0, 3.0, "Hey you", words), line(3.0, 5.0, "", empty.clone()), line(5.0, 100.0, "Bye", empty)];
        assert_eq!(ask(), serde_json::json!({ "id": 1, "status": "ready", "source": "lrclib", "offset": -0.25, "text": "Hey you\n\nBye", "lines": lines }));

        o.set_lyrics(&SongLyrics { song: 1, lyrics: Some(&Lyrics::default()), is_of_lrclib: false, rev: 2, duration: 100.0, offset_ms: 0 });
        assert_eq!((&ask()["status"], &ask()["source"]), (&"none".into(), &serde_json::Value::Null));
        o.set(Some(Song { now: brief(2, "N"), next: None }), false, 0.0, None, 1.0, Quality::default());
        assert_eq!((&ask()["id"], &ask()["status"]), (&2.into(), &"loading".into()), "not those of the song before");
        o.apply(false, 27235, false);
    }

    fn timed(lines: &[(f64, &str)]) -> Lyrics {
        Lyrics { synced: lines.iter().map(|&(at, text)| (at, text.into())).collect(), ..Lyrics::default() }
    }

    fn tell_lyrics(o: &Overlay, song: u64, lyrics: &Lyrics, rev: u64, offset_ms: i32) {
        o.set_lyrics(&SongLyrics { song, lyrics: Some(lyrics), is_of_lrclib: false, rev, duration: 100.0, offset_ms });
    }

    #[test]
    fn the_page_is_told_the_lyrics_it_wants() {
        let o = server(27265);
        o.set_features(Features { page: true, api: false, any_origin: false });
        let told = |query: &str| body(&get(27265, &format!("/overlay.json{query}")))["lyrics"].clone();
        let status = |path: &str| get(27265, path)["HTTP/1.1 ".len()..][..3].to_string();
        assert_eq!(body(&get(27265, "/overlay.json")).get("lyrics"), Some(&serde_json::Value::Null), "nothing plays");
        tell(&o, brief(1, "T"), None);
        assert!(told("").is_null() && told("?lyrics=0").is_null() && !o.wants_lyrics());
        assert!(told("?lyrics=1").is_null() && o.wants_lyrics(), "wanted, but still loading");

        let [first, other] = ["Hey you", "So long"].map(|text| timed(&[(1.0, text), (3.0, ""), (5.0, "Bye")]));
        tell_lyrics(&o, 1, &first, 1, 0);
        let mut address = told("?lyrics=1").as_str().unwrap().to_owned();
        assert!(address.starts_with("/page/lyrics/") && told("").is_null());
        assert_eq!(body(&get(27265, &address))["lines"][0]["text"], "Hey you");
        o.set_page_lyrics(true);
        for query in ["", "?lyrics", "?lyrics=2", "?lyrics=1"] {
            assert_eq!(told(query), address.as_str(), "{query}");
        }
        assert!(told("?lyrics=0").is_null() && told("?theme=fill&lyrics=0").is_null());

        tell(&o, brief(2, "N"), None);
        assert!(told("").is_null(), "not those of the song before");
        assert_eq!(status(&address), "404");
        tell(&o, brief(1, "T"), None);
        for (what, song, lyrics, rev) in [("shifted", 1, &first, 1), ("better", 1, &other, 2), ("another song", 2, &other, 3)] {
            tell(&o, brief(song, "T"), None);
            tell_lyrics(&o, song, lyrics, rev, 250);
            let before = std::mem::replace(&mut address, told("").as_str().unwrap().to_owned());
            assert_ne!(address, before, "{what}");
            assert_eq!((status(&before), status(&address)), ("404".into(), "200".into()), "{what}");
        }
        tell_lyrics(&o, 2, &other, 9, 250);
        assert_eq!(told(""), address.as_str(), "the same once more");

        o.set_features(Features { page: true, api: true, any_origin: false });
        assert_eq!(body(&get(27265, &address)), body(&get(27265, "/api/lyrics")));

        let plain = Lyrics { plain: "Hey you".into(), ..Lyrics::default() };
        let breaks = timed(&[(1.0, ""), (5.0, " ")]);
        for (rev, (what, lyrics)) in (10..).zip([("no times", &plain), ("none", &Lyrics::default()), ("only breaks", &breaks)]) {
            tell_lyrics(&o, 2, lyrics, rev, 250);
            assert!(told("").is_null(), "{what}");
            assert_eq!(status(&address), "404", "{what}");
        }

        tell_lyrics(&o, 2, &other, 13, 250);
        assert_eq!(told(""), address.as_str());
        o.set_features(Features { page: false, api: true, any_origin: false });
        assert!(get(27265, &address).contains("switched off"));
        assert_eq!(status("/api/lyrics"), "200");
    }

    #[test]
    fn a_page_without_lyrics_asks_for_none() {
        let o = server(27266);
        tell(&o, brief(1, "T"), None);
        get(27266, "/overlay.json");
        get(27266, "/overlay.json?lyrics=0");
        assert!(!o.wants_lyrics());
        get(27266, "/page/lyrics/1");
        assert!(!o.wants_lyrics(), "the address alone is no asking");
    }

    #[test]
    fn other_websites_cannot_have_lyrics_or_waves_loaded() {
        let o = server(27268);
        o.set_page_lyrics(true);
        tell(&o, brief(1, "T"), None);
        o.set_wave(1, || vec![7; WAVE_PARTS]);
        tell_lyrics(&o, 1, &timed(&[(1.0, "Hey you")]), 1, 0);
        // whether it counts as asking for lyrics and for a waveform, and the answer
        let ask = |path: &str, more: &str| {
            o.ask_for_lyrics(Duration::from_secs(11));
            o.ask_for_wave(Duration::from_secs(11));
            let answer = raw(27268, &format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1:27268\r\n{more}\r\n"));
            ((o.wants_lyrics(), o.wants_wave()), answer)
        };
        let foreign = "Sec-Fetch-Site: cross-site\r\n";
        let paths = [("/overlay.json?lyrics=1&wave=1", (true, true)), ("/overlay.json", (true, false)), ("/api/lyrics", (true, false))];
        for (path, wanted) in paths {
            let (asked, answer) = ask(path, "");
            assert_eq!(asked, wanted, "{path}");
            for site in ["same-origin", "same-site", "none"] {
                assert_eq!(ask(path, &format!("Sec-Fetch-Site: {site}\r\n")).0, wanted, "{path} {site}");
            }
            assert_eq!(ask(path, foreign), ((false, false), answer), "{path}");
        }
        let long = format!("/overlay.json?lyrics=1&wave=1&{}", "a".repeat(4000));
        assert_eq!((ask(&long, "").0, ask(&long, foreign).0), ((true, true), (false, false)), "a long address before the header");
        o.ask_for_lyrics(Duration::from_secs(11));
        raw(27268, "GET /overlay.json?lyrics=1 HTTP/1.1\r\nHost: 127.0.0.1:27268\r\nAccept: ");
        assert!(!o.wants_lyrics(), "cut off before the header");
        o.set_features(Features { page: true, api: true, any_origin: true });
        for (path, wanted) in paths {
            assert_eq!(ask(path, foreign).0, wanted, "{path}, any website allowed");
        }
    }

    fn png(pixel: [u8; 3]) -> Vec<u8> {
        let mut file = Vec::new();
        let [r, g, b] = pixel;
        image::RgbaImage::from_pixel(8, 8, image::Rgba([r, g, b, 255])).write_to(&mut std::io::Cursor::new(&mut file), image::ImageFormat::Png).unwrap();
        file
    }

    const RED: [u8; 3] = [200, 40, 40];
    const BLUE: [u8; 3] = [40, 60, 200];

    /// A server for pictures, in place of TIDAL. `answer` is told the path and how often it was asked for
    /// before. The paths asked for are kept.
    fn pictures(answer: impl Fn(&str, usize) -> (u16, Vec<u8>) + Send + 'static) -> (String, Arc<Mutex<Vec<String>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let asked = Arc::new(Mutex::new(Vec::new()));
        let seen = asked.clone();
        std::thread::spawn(move || {
            for mut stream in listener.incoming().flatten() {
                let mut buf = [0u8; 2048];
                let n = stream.read(&mut buf).unwrap_or(0);
                let path = String::from_utf8_lossy(&buf[..n]).split_whitespace().nth(1).unwrap_or("").to_string();
                let before = seen.lock().unwrap().iter().filter(|p| **p == path).count();
                seen.lock().unwrap().push(path.clone());
                let (status, body) = answer(&path, before);
                let _ = write!(stream, "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                let _ = stream.write_all(&body);
            }
        });
        (address, asked)
    }

    fn red_and_blue(path: &str, _: usize) -> (u16, Vec<u8>) {
        (200, png(if path == "/red.png" { RED } else { BLUE }))
    }

    fn with_cover(id: u64, pictures: &str, name: &str) -> Brief {
        Brief { cover: format!("{pictures}/{name}.png"), ..brief(id, name) }
    }

    fn no_themes() -> PathBuf {
        std::env::temp_dir().join("oxytide-no-overlay-themes")
    }

    fn server(port: u16) -> Overlay {
        server_with(port, no_themes())
    }

    fn server_with(port: u16, themes: PathBuf) -> Overlay {
        let mut o = Overlay::new(themes);
        // the files count as old ones
        o.looks().pass(Duration::from_secs(60));
        o.set_features(Features { page: true, api: true, any_origin: false });
        o.apply(true, port, false);
        assert!(o.running(), "{:?}", o.error);
        o
    }

    fn tell(o: &Overlay, now: Brief, next: Option<Brief>) {
        o.set(Some(Song { now, next }), false, 0.0, None, 1.0, Quality::default());
    }

    #[track_caller]
    fn until(is_done: impl Fn() -> bool) {
        let start = Instant::now();
        while !is_done() {
            assert!(start.elapsed() < Duration::from_secs(30), "still not there");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn get_bytes(port: u16, path: &str) -> (String, Vec<u8>) {
        let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
        s.write_all(format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n").as_bytes()).unwrap();
        let mut out = Vec::new();
        s.read_to_end(&mut out).unwrap();
        let end = out.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
        (String::from_utf8_lossy(&out[..end]).into_owned(), out.split_off(end + 4))
    }

    fn sorted(asked: &Mutex<Vec<String>>) -> Vec<String> {
        let mut asked = asked.lock().unwrap().clone();
        asked.sort();
        asked
    }

    #[test]
    fn the_page_gets_the_covers_of_both_songs() {
        let (address, asked) = pictures(red_and_blue);
        let o = server(27250);
        tell(&o, with_cover(1, &address, "red"), Some(with_cover(2, &address, "blue")));
        get(27250, "/overlay.json");
        until(|| !o.is_fetching_covers());
        assert_eq!(sorted(&asked), ["/blue.png", "/red.png"]);
        let told = body(&get(27250, "/overlay.json"));
        let colors = |pixel| colors::Colors::of_cover(&png(pixel)).json();
        assert_ne!(colors(RED), colors(BLUE));
        assert_eq!((&told["track"]["colors"], &told["next"]["colors"]), (&colors(RED), &colors(BLUE)));
        for (id, pixel) in [(1, RED), (2, BLUE)] {
            let (head, file) = get_bytes(27250, &format!("/page/cover/{id}"));
            assert!(head.starts_with("HTTP/1.1 200") && head.contains("Content-Type: image/png"), "{head}");
            assert_eq!(file, png(pixel), "{id}");
        }
        for path in ["/page/cover/3", "/page/cover/", "/page/cover/x"] {
            assert!(get(27250, path).starts_with("HTTP/1.1 404"), "{path}");
        }
        o.set_features(Features { page: false, api: true, any_origin: false });
        assert!(get(27250, "/page/cover/1").contains("switched off"));
        assert_eq!(get_bytes(27250, "/api/cover").1, png(RED));
    }

    #[test]
    fn the_next_cover_is_fetched_only_for_a_page() {
        let (address, asked) = pictures(red_and_blue);
        let o = server(27251);
        let song = || (with_cover(1, &address, "red"), Some(with_cover(2, &address, "blue")));
        tell(&o, song().0, song().1);
        until(|| !o.is_fetching_covers());
        get(27251, "/api/now");
        tell(&o, song().0, song().1);
        assert!(!o.is_fetching_covers());
        assert_eq!(sorted(&asked), ["/red.png"]);
        for (seconds, fetched) in [(11, &["/red.png"][..]), (9, &["/blue.png", "/red.png"])] {
            o.ask_as_page(Duration::from_secs(seconds));
            tell(&o, song().0, song().1);
            until(|| !o.is_fetching_covers());
            assert_eq!(sorted(&asked), fetched, "{seconds}");
        }
    }

    #[test]
    fn a_cover_that_failed_is_tried_again() {
        let (address, asked) = pictures(|path, before| if before == 0 { (500, png(RED)) } else { red_and_blue(path, before) });
        let o = server(27252);
        tell(&o, with_cover(1, &address, "red"), None);
        until(|| !o.is_fetching_covers());
        assert!(get(27252, "/api/cover").starts_with("HTTP/1.1 404"));
        assert_eq!(body(&get(27252, "/overlay.json"))["track"].get("colors"), Some(&serde_json::Value::Null));
        for (seconds, times) in [(9, 1), (11, 2)] {
            o.age_cover_failures(Duration::from_secs(seconds));
            tell(&o, with_cover(1, &address, "red"), None);
            until(|| !o.is_fetching_covers());
            assert_eq!(asked.lock().unwrap().len(), times, "{seconds}");
        }
        assert_eq!(get_bytes(27252, "/api/cover").1, png(RED));
    }

    #[test]
    fn a_cover_that_keeps_failing_is_asked_for_less_and_less() {
        let (address, asked) = pictures(|_, _| (404, Vec::new()));
        let o = server(27293);
        let ask = || {
            tell(&o, with_cover(1, &address, "red"), None);
            until(|| !o.is_fetching_covers());
            asked.lock().unwrap().len()
        };
        assert_eq!(ask(), 1);
        for (times, wait) in (1..).zip([10, 20, 40, 80, 160, 320, 600, 600, 600]) {
            o.age_cover_failures(Duration::from_secs(wait - 1));
            assert_eq!(ask(), times, "{wait}");
            o.age_cover_failures(Duration::from_secs(wait + 1));
            assert_eq!(ask(), times + 1, "{wait}");
        }
    }

    #[test]
    fn a_panic_while_fetching_leaves_no_address_behind() {
        let (address, _) = pictures(red_and_blue);
        let o = server(27294);
        tell(&o, with_cover(1, &address, "panic"), None);
        until(|| !o.is_fetching_covers());
        assert!(get(27294, "/page/cover/1").starts_with("HTTP/1.1 404"));
        tell(&o, with_cover(2, &address, "red"), None);
        until(|| !o.is_fetching_covers());
        assert_eq!(get_bytes(27294, "/page/cover/2").1, png(RED));
    }

    #[test]
    fn a_cover_on_the_disk_is_not_fetched() {
        let (address, asked) = pictures(red_and_blue);
        let red = format!("{address}/red.png");
        let blue = || png(BLUE);
        for url in [&red, "https://pictures.example/red.png"] {
            let cover = fetch_cover(url, |of| (of == url).then(blue)).unwrap();
            assert!(cover.bytes == blue() && cover.colors == Colors::of_cover(&blue()), "{url}");
        }
        assert!(asked.lock().unwrap().is_empty());
        for broken in [None, Some(Vec::new()), Some(b"<html>".to_vec()), Some(blue()[..blue().len() / 2].to_vec())] {
            assert_eq!(fetch_cover(&red, |_| broken).unwrap().bytes, png(RED));
        }
        assert_eq!(asked.lock().unwrap().len(), 4);
    }

    #[test]
    fn no_test_asks_an_outside_server_for_a_cover() {
        let (address, asked) = pictures(red_and_blue);
        // this computer too, but by another name
        let elsewhere = address.replace("127.0.0.1", "localhost");
        assert!(fetch_cover(&format!("{elsewhere}/red.png"), |_| None).is_none());
        assert!(asked.lock().unwrap().is_empty());
    }

    #[test]
    fn other_websites_cannot_embed_what_belongs_to_the_page() {
        const ONLY_HERE: &str = "\r\nCross-Origin-Resource-Policy: same-origin\r\n";
        let (address, _) = pictures(red_and_blue);
        let folder = Folder::new("overlay-embed", &[("mine.css", RED_CARD), ("p.png", "p")]);
        let o = server_with(27295, folder.0.clone());
        tell(&o, with_cover(1, &address, "red"), None);
        until(|| !o.is_fetching_covers());
        // what is not there has to look the same from outside
        let of_the_page = [
            "/overlay.json", "/overlay.json?wave=1", "/page/base.css", "/page/overlay.js", "/page/Onest-Regular.ttf", "/page/cover/1", "/page/cover/9", "/page/none",
            "/theme/builtin:waveform.css", "/theme/1/mine.css", "/theme/1/p.png", "/theme/none.png", "/theme/", "/overlay.json?lyrics=1", "/page/lyrics/1",
        ];
        let api = ["/api/now", "/api/lyrics", "/api/cover", "/api/none"];
        let head = |path: &str| format!("{}\r\n", get_bytes(27295, path).0);
        for has_page in [true, false] {
            o.set_features(Features { page: has_page, api: true, any_origin: false });
            for path in of_the_page {
                assert!(head(path).contains(ONLY_HERE), "{path}: {}", head(path));
            }
            for path in api {
                assert!(!head(path).contains("Cross-Origin"), "{path}: {}", head(path));
            }
        }
        assert_eq!(
            head("/api/cover"),
            format!("HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nContent-Length: {}\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nVary: Origin\r\nConnection: close\r\n", png(RED).len())
        );
        o.set_features(Features { page: true, api: true, any_origin: true });
        for path in of_the_page.into_iter().chain(api) {
            assert!(!head(path).contains("Cross-Origin"), "{path}: {}", head(path));
        }
    }

    #[test]
    fn the_next_cover_is_kept_when_its_song_begins() {
        let (address, asked) = pictures(red_and_blue);
        let o = server(27253);
        tell(&o, with_cover(1, &address, "red"), Some(with_cover(2, &address, "blue")));
        get(27253, "/overlay.json");
        until(|| !o.is_fetching_covers());
        tell(&o, with_cover(2, &address, "blue"), None);
        assert!(!o.is_fetching_covers());
        assert_eq!(get_bytes(27253, "/api/cover").1, png(BLUE));
        assert!(get(27253, "/page/cover/1").starts_with("HTTP/1.1 404"), "that song is over");
        assert_eq!(sorted(&asked), ["/blue.png", "/red.png"]);
    }

    #[test]
    fn the_audio_values_are_told() {
        let o = server(27254);
        for (quality, told) in [
            (Quality { bits: Some(24), rate: Some(96_000) }, serde_json::json!({ "bits": 24, "rate": 96_000 })),
            (Quality::default(), serde_json::json!({ "bits": null, "rate": null })),
        ] {
            o.set(Some(Song { now: brief(1, "T"), next: None }), false, 0.0, None, 1.0, quality);
            for path in ["/api/now", "/overlay.json"] {
                assert_eq!(body(&get(27254, path))["quality"], told, "{path}");
            }
        }
    }

    #[test]
    fn colours_are_no_part_of_the_api() {
        let (address, _) = pictures(red_and_blue);
        let o = server(27255);
        tell(&o, with_cover(1, &address, "red"), Some(with_cover(2, &address, "blue")));
        get(27255, "/overlay.json");
        until(|| !o.is_fetching_covers());
        let told = body(&get(27255, "/api/now"));
        assert!(told["track"].get("colors").is_none() && told["next"].get("colors").is_none(), "{told}");
        assert!(body(&get(27255, "/overlay.json"))["next"]["colors"].is_object());
    }

    #[test]
    fn who_stops_asking_wants_no_lyrics() {
        let o = Overlay::new(no_themes());
        for (seconds, wants) in [(0, true), (9, true), (11, false)] {
            o.ask_for_lyrics(Duration::from_secs(seconds));
            assert_eq!(o.wants_lyrics(), wants, "{seconds}");
        }
    }

    #[test]
    fn the_wave_is_told_only_to_who_asks() {
        let o = server(27270);
        let wave = |query: &str| body(&get(27270, &format!("/overlay.json{query}")))["track"].get("wave").cloned();
        assert!(body(&get(27270, "/overlay.json?wave=1"))["track"].is_null(), "nothing plays");
        o.ask_for_wave(Duration::from_secs(11));
        tell(&o, brief(1, "T"), Some(brief(2, "N")));
        o.set_wave(1, || vec![7; WAVE_PARTS]);
        for query in ["", "?wave", "?wave=", "?wave=0", "?wave=11", "?waves=1", "?theme=wave=1"] {
            assert_eq!(wave(query), None, "{query}");
        }
        get(27270, "/api/now?wave=1");
        assert!(!o.wants_wave());
        for query in ["?wave=1", "?theme=waveform&wave=1"] {
            o.ask_for_wave(Duration::from_secs(11));
            assert_eq!(wave(query), Some(vec![7; WAVE_PARTS].into()), "{query}");
            assert!(o.wants_wave(), "{query}");
        }
        let told = body(&get(27270, "/overlay.json?wave=1"));
        assert!(told["next"].is_object() && told["next"].get("wave").is_none());
        assert!(body(&get(27270, "/api/now?wave=1"))["track"].get("wave").is_none());

        o.ask_for_wave(Duration::from_secs(11));
        o.set_features(Features { page: false, api: true, any_origin: false });
        assert!(get(27270, "/overlay.json?wave=1").contains("switched off") && !o.wants_wave());
    }

    #[test]
    fn the_wave_of_another_song_is_not_told() {
        let o = server(27271);
        let wave = || body(&get(27271, "/overlay.json?wave=1"))["track"]["wave"].clone();
        tell(&o, brief(1, "T"), Some(brief(2, "N")));
        let told = body(&get(27271, "/overlay.json?wave=1"));
        assert_eq!(told["track"].get("wave"), Some(&serde_json::Value::Null), "it is not there yet");
        o.set_wave(1, || vec![7; WAVE_PARTS]);
        assert_eq!(wave(), serde_json::json!(vec![7; WAVE_PARTS]));
        tell(&o, brief(2, "N"), None);
        assert_eq!(wave(), serde_json::Value::Null);
        o.set_wave(2, || vec![9; WAVE_PARTS]);
        assert_eq!(wave(), serde_json::json!(vec![9; WAVE_PARTS]));
    }

    #[test]
    fn who_stops_asking_wants_no_wave() {
        let o = Overlay::new(no_themes());
        assert!(!o.wants_wave());
        for (seconds, wants) in [(0, true), (9, true), (11, false)] {
            o.ask_for_wave(Duration::from_secs(seconds));
            assert_eq!(o.wants_wave(), wants, "{seconds}");
        }
    }

    const RED_CARD: &str = ".card { color: red; }";

    fn theme_of(port: u16, query: &str) -> String {
        body(&get(port, &format!("/overlay.json{query}")))["theme"].as_str().unwrap().to_string()
    }

    /// The address without the version, and the theme that is there.
    fn css_of(port: u16, query: &str) -> (String, String) {
        let address = theme_of(port, query);
        let parts = address.strip_prefix("/theme/").and_then(|rest| rest.split_once('/'));
        let (version, name) = parts.unwrap_or_else(|| panic!("{address} has no version in its path"));
        assert!(version.parse::<u64>().is_ok() && !name.contains(['/', '?']), "{address}");
        let (head, css) = get_bytes(port, &address);
        assert!(head.starts_with("HTTP/1.1 200") && head.contains("Content-Type: text/css; charset=utf-8"), "{head}");
        (format!("/theme/{name}"), String::from_utf8(css).unwrap())
    }

    #[test]
    fn two_pages_can_have_different_themes() {
        let folder = Folder::new("overlay-two", &[("mine.css", RED_CARD), ("my-2nd_card.css", ".card { color: blue; }")]);
        let o = server_with(27260, folder.0.clone());
        let waveform = ("/theme/builtin:waveform.css".to_string(), looks::BUILTIN[0].2.to_string());
        let mine = ("/theme/mine.css".to_string(), RED_CARD.to_string());
        assert_eq!(css_of(27260, ""), waveform, "also while nothing plays");
        assert_eq!(css_of(27260, "?theme=mine"), mine);
        assert_eq!(css_of(27260, "?wave=1&theme=my-2nd%5Fcard&theme=mine").0, "/theme/my-2nd_card.css");
        o.set_theme("mine");
        tell(&o, brief(1, "T"), None);
        for query in ["", "?theme=", "?theme", "?themes=waveform", "?theme=none", "?theme=../mine", "?theme=%2e%2e%2Fmine", "?theme=%6", "?theme=%ff", "?theme=C:x"] {
            assert_eq!(css_of(27260, query), mine, "{query}");
        }
        assert_eq!(css_of(27260, "?theme=waveform"), waveform);
        assert_eq!(theme_of(27260, ""), theme_of(27260, "?theme=mine"));
        assert!(body(&get(27260, "/api/now")).get("theme").is_none());
        o.set_theme("");
        assert_eq!(css_of(27260, ""), waveform);
    }

    #[test]
    fn only_plain_files_of_the_folder_are_served() {
        const MOST: u64 = 10 * 1024 * 1024;
        let outside = Folder::new("overlay-files", &[("secret.png", "secret"), ("secret.css", RED_CARD)]);
        let dir = outside.0.join("overlay");
        std::fs::create_dir_all(dir.join("a")).unwrap();
        for name in ["font.ttf", "font.otf", "My Font.woff2", "p.png", "P.JPG", "p.webp", "100%.png", "\u{e4}.png"] {
            std::fs::write(dir.join(name), name).unwrap();
        }
        for name in ["notes.toml", "notes.txt", "page.html", "p.svg", ".hidden.png", "a/b.png", "png", ".png", "My.css", "mine.css.txt"] {
            std::fs::write(dir.join(name), "no").unwrap();
        }
        for (name, size) in [("edge.png", MOST), ("large.png", MOST + 1)] {
            std::fs::File::create(dir.join(name)).unwrap().set_len(size).unwrap();
        }
        std::fs::create_dir(dir.join("folder.png")).unwrap();
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("../secret.png", dir.join("out.png")).unwrap();
            std::os::unix::fs::symlink("p.png", dir.join("in.png")).unwrap();
            assert!(std::process::Command::new("mkfifo").arg(dir.join("pipe.png")).status().unwrap().success());
        }
        let _o = server_with(27261, dir.clone());
        #[cfg(unix)]
        assert_eq!(get_bytes(27261, "/theme/in.png").1, b"p.png");
        for (path, name, kind) in [
            ("font.ttf", "font.ttf", "font/ttf"),
            ("font.otf", "font.otf", "font/otf"),
            ("My%20Font.woff2?v=1", "My Font.woff2", "font/woff2"),
            ("p.png", "p.png", "image/png"),
            ("%70.png", "p.png", "image/png"),
            ("P.JPG", "P.JPG", "image/jpeg"),
            ("p.webp", "p.webp", "image/webp"),
            ("100%25.png", "100%.png", "image/png"),
            ("%C3%A4.png", "\u{e4}.png", "image/png"),
        ] {
            // a relative `url()` of a theme has the version of the theme before it
            for path in [path.to_string(), format!("18446744073709551615/{path}")] {
                let (head, file) = get_bytes(27261, &format!("/theme/{path}"));
                assert!(head.starts_with("HTTP/1.1 200") && head.contains(&format!("Content-Type: {kind}\r\n")), "{path}: {head}");
                assert_eq!(file, name.as_bytes(), "{path}");
            }
        }
        assert_eq!(get_bytes(27261, "/theme/7/builtin:waveform.css").1, looks::BUILTIN[0].2.as_bytes());
        assert_eq!(get_bytes(27261, "/theme/edge.png").1.len() as u64, MOST);
        let absolute = outside.0.join("secret.png");
        let absolute = absolute.to_str().unwrap();
        let long = "x".repeat(1500);
        for path in [
            "../secret.png", "%2e%2e%2fsecret.png", "%2E%2E/secret.png", "..%2fsecret.png", "%252e%252e%252fsecret.png", "..\\secret.png", "..%5csecret.png",
            "../secret.css", "%2e%2e%2fsecret.css", "a/b.png", "a%2fb.png", "a\\b.png", "./p.png", "p.png/", "/p.png", absolute, &absolute.replace('/', "%2f"),
            "notes.toml", "notes.txt", "page.html", "p.svg", ".hidden.png", "%2ehidden.png", ".png", "png", "", "%", "%2", "%zz.png", "%ff.png", "100%.png", "p.png%00", "p.png%00.png", "%00.png",
            "C:p.png", "p.png:x.png", "p.png::$DATA", "none.png", "folder.png", "out.png", "pipe.png", "large.png",
            "My.css", "mine.css.txt", ".css", "%2e.css", "builtin:none.css", "builtin%3awaveform.css.css", &format!("{long}.png"), &format!("{long}.css"),
        ] {
            #[cfg(not(unix))]
            if ["out.png", "pipe.png"].contains(&path) {
                continue;
            }
            for path in [path.to_string(), format!("1/{path}")] {
                let answer = get(27261, &format!("/theme/{path}"));
                assert!(answer.starts_with("HTTP/1.1 404") && !answer.contains("secret"), "{path}: {}", &answer[..answer.len().min(300)]);
            }
        }
        // only one part of digits is a version
        for path in ["1/2/p.png", "1a/p.png", "-1/p.png", "%31/p.png", "1%2fp.png", "/1/p.png", "1//p.png", "1/", "x/p.png"] {
            let answer = get(27261, &format!("/theme/{path}"));
            assert!(answer.starts_with("HTTP/1.1 404"), "{path}");
        }
    }

    #[test]
    fn an_import_never_gets_another_theme() {
        let folder = Folder::new("overlay-import", &[("mine.css", "@import \"part.css\";"), ("broken.css", ".card {")]);
        let mut o = Overlay::new(folder.0.clone());
        o.set_features(Features { page: true, api: false, any_origin: false });
        o.apply(true, 27290, false);
        // The clock is the real one here: this is about files that have just been saved.
        std::fs::write(folder.0.join("part.css"), RED_CARD).unwrap();
        let start = Instant::now();
        let mut was_unknown = false;
        loop {
            let (head, css) = get_bytes(27290, "/theme/1/part.css");
            if head.starts_with("HTTP/1.1 200") {
                assert_eq!(String::from_utf8(css).unwrap(), RED_CARD);
                break;
            }
            assert!(head.starts_with("HTTP/1.1 404") && start.elapsed() < Duration::from_secs(30), "{head}");
            was_unknown = true;
            std::thread::sleep(Duration::from_millis(100));
        }
        assert!(was_unknown, "it could still have been half saved");
        for name in ["none", "broken"] {
            until(|| get(27290, &format!("/theme/1/{name}.css")).starts_with("HTTP/1.1 200"));
            assert_eq!(get_bytes(27290, &format!("/theme/1/{name}.css")).1, b"", "{name}");
            assert_eq!(css_of(27290, &format!("?theme={name}")).0, "/theme/builtin:waveform.css");
            o.set_theme(name);
            assert_eq!(css_of(27290, ""), ("/theme/builtin:waveform.css".to_string(), looks::BUILTIN[0].2.to_string()), "{name}");
        }
        // what the page itself falls back to
        assert_eq!(get_bytes(27290, "/theme/builtin:fill.css").1, looks::BUILTIN[1].2.as_bytes());
        assert!(get(27290, "/theme/builtin:none.css").starts_with("HTTP/1.1 404"));
    }

    #[test]
    fn nothing_of_the_page_is_there_when_it_is_off() {
        let folder = Folder::new("overlay-off", &[("mine.css", RED_CARD), ("p.png", "p")]);
        let o = server_with(27262, folder.0.clone());
        let paths = [
            "/", "/index.html", "/overlay.json", "/overlay.json?theme=mine", "/theme/mine.css", "/theme/builtin:waveform.css", "/theme/p.png",
            "/page/base.css", "/page/overlay.js", "/page/Onest-Regular.ttf",
        ];
        for path in paths {
            assert!(get(27262, path).starts_with("HTTP/1.1 200"), "{path}");
        }
        o.set_features(Features { page: false, api: true, any_origin: true });
        for path in paths.into_iter().chain(["/page/cover/1", "/theme/none.png", "/theme/"]) {
            let answer = get(27262, path);
            assert!(answer.starts_with("HTTP/1.1 404") && answer.contains("switched off"), "{path}: {answer}");
        }
    }

    #[test]
    fn no_theme_is_told_before_the_folder_has_answered() {
        let folder = Folder::new("overlay-first", &[("mine.css", RED_CARD)]);
        let o = server_with(27264, folder.0.clone());
        let hanging = o.looks().hang();
        let theme = |query: &str| body(&get(27264, &format!("/overlay.json{query}"))).get("theme").cloned();
        assert_eq!(theme("?theme=mine"), Some(serde_json::Value::Null));
        assert!(theme("").unwrap().is_string());
        o.set_theme("mine");
        assert_eq!(theme(""), Some(serde_json::Value::Null));
        drop(hanging);
        until(|| theme("").unwrap().is_string());
        assert_eq!(css_of(27264, ""), ("/theme/mine.css".to_string(), RED_CARD.to_string()));
        assert_eq!(css_of(27264, "?theme=none").0, "/theme/mine.css");
    }

    #[test]
    fn a_folder_that_hangs_does_not_stop_the_server() {
        let folder = Folder::new("overlay-hangs", &[("mine.css", RED_CARD), ("p.png", "p")]);
        let o = server_with(27263, folder.0.clone());
        o.set_theme("mine");
        assert_eq!(css_of(27263, "").1, RED_CARD);
        let hanging = o.looks().hang();
        // more than there are connections
        let waiting: Vec<_> = (0..20)
            .map(|_| {
                let mut stream = TcpStream::connect(("127.0.0.1", 27263)).unwrap();
                stream.write_all(b"GET /theme/p.png HTTP/1.1\r\nHost: localhost\r\n\r\n").unwrap();
                stream
            })
            .collect();
        std::thread::sleep(Duration::from_millis(900));
        let start = Instant::now();
        for _ in 0..2 {
            assert_eq!(css_of(27263, "").1, RED_CARD);
            assert!(get(27263, "/api/now").starts_with("HTTP/1.1 200"));
        }
        // each request can take 100 ms, until the server looks for it
        assert!(start.elapsed() < Duration::from_millis(1500), "{:?}", start.elapsed());
        drop(waiting);
        drop(hanging);
        until(|| get(27263, "/theme/p.png").starts_with("HTTP/1.1 200"));
    }

    /// What a theme can use, as the design lists it: the parts, the classes of the body, the colours, and the
    /// properties it can set.
    const PARTS: &[&str] = &[
        "card", "cover", "title", "artist", "progress", "time", "position", "duration", "quality", "next", "next-title", "next-artist", "next-cover",
        "lyrics", "line", "next-line", "sung",
    ];
    const STATES: &[&str] = &["shown", "has-wave", "no-next", "no-quality", "has-lyrics", "only-lyrics", "card-at-top"];
    const COLORS: &[&str] = &["dark", "mid", "light", "soft", "mute", "deep"];
    const PROPERTIES: &[&str] = &["wave-bars", "wave-bar", "title-min", "title-lines", "line-min", "line-lines", "sung", "to-sing"];

    fn is_variable(name: &str) -> bool {
        ["progress", "played", "wave", "blur", "card-width", "card-height", "word-time"].contains(&name) || COLORS.contains(&name.strip_prefix("next-").unwrap_or(name))
    }

    /// The names that stand in `css` behind each `start`.
    fn names<'a>(css: &'a str, start: &'a str) -> impl Iterator<Item = &'a str> {
        let is_of_a_name = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_';
        let found = css.match_indices(start).filter(move |(at, _)| !(start == "--" && css[..*at].ends_with(is_of_a_name)));
        let found = found.map(move |(at, _)| css[at + start.len()..].split(|c| !is_of_a_name(c)).next().unwrap());
        found.filter(|name| name.starts_with(|c: char| c.is_ascii_alphabetic()))
    }

    /// CSS without its comments and with empty strings.
    fn bare(css: &str) -> String {
        let without_comments: String = css.split("/*").enumerate().map(|(i, part)| if i == 0 { part } else { part.split_once("*/").unwrap().1 }).collect();
        without_comments.split('"').step_by(2).collect::<Vec<_>>().join("\"\"")
    }

    /// The first thing in a theme that is not promised to work.
    fn unpromised(css: &str) -> Option<String> {
        if let Err(problem) = check::check(css) {
            return Some(problem.to_string());
        }
        let lower = css.to_ascii_lowercase();
        let addresses = lower.match_indices("url(").map(|(at, start)| lower[at + start.len()..].trim_start().trim_start_matches(['"', '\'']));
        if lower.contains("@import") || addresses.into_iter().any(|address| !address.starts_with("data:")) {
            return Some("an address".to_string());
        }
        let bare = bare(css);
        let class = names(&bare, ".").find(|name| !PARTS.contains(name) && !STATES.contains(name));
        let variable = || names(&bare, "--").find(|name| !is_variable(name) && !PROPERTIES.contains(name));
        class.or_else(variable).map(str::to_string)
    }

    #[test]
    fn the_built_in_themes_keep_to_what_is_promised() {
        for (css, what) in [
            (".card { color: var(--dark); opacity: .5; } .has-wave .next-title::before { content: \".none --none\"; } /* .none */", None),
            (".crad { }", Some("crad")),
            (".card { color: var(--next-soft, var( --drak)); }", Some("drak")),
            (".card { --mine: 1; }", Some("mine")),
            (".lyrics { --sung: gold; --to-sing: grey; } .line .sung { animation: none var(--word-time); }", None),
            (".card { background: url( 'data:image/png;base64,AA==' ); }", None),
            (".card { background: URL(a.png); }", Some("an address")),
            ("@import \"a.css\";", Some("an address")),
            (".card {", Some("line 1: this \"{\" is never closed")),
        ] {
            assert_eq!(unpromised(css).as_deref(), what, "{css}");
        }
        let themes = [("waveform", "Waveform"), ("fill", "Fill"), ("handover", "Handover"), ("outline", "Outline"), ("sleeve", "Sleeve"), ("classic", "Classic")];
        let told: Vec<_> = looks::BUILTIN.iter().map(|(id, name, _)| (id.strip_prefix("builtin:").unwrap(), *name)).collect();
        assert_eq!(told, themes);
        for (id, _, css) in looks::BUILTIN {
            assert_eq!(unpromised(css), None, "{id}");
            assert!(css.starts_with("/*") && css.contains("--progress"), "{id}");
        }
    }

    #[test]
    fn the_examples_in_the_docs_work() {
        let docs = include_str!("../API.md").replace("\r\n", "\n");
        let chapter = docs.split_once("\n## Overlay themes\n").expect("there is no chapter").1;
        let chapter = chapter.split("\n## ").next().unwrap();
        for (heading, moves_lyrics) in [("An example", false), ("Lyrics", true)] {
            let part = chapter.split_once(&format!("\n### {heading}\n")).unwrap_or_else(|| panic!("there is no \"{heading}\"")).1;
            let part = part.split("\n### ").next().unwrap();
            let css = part.split_once("```css\n").expect("there is no example").1.split_once("```").unwrap().0;
            assert_eq!(unpromised(css), None, "{css}");
            assert!(css.starts_with("/*") && css.contains("--progress"), "{css}");
            assert!(looks::BUILTIN.iter().all(|(.., own)| *own != css));
            assert_eq!(css.contains(".only-lyrics .lyrics"), moves_lyrics, "{css}");
        }
    }

    #[test]
    fn the_page_and_its_files_are_served() {
        let _o = server(27280);
        let file = |path: &str, kind: &str| {
            let (head, file) = get_bytes(27280, path);
            assert!(head.starts_with("HTTP/1.1 200") && head.contains(&format!("Content-Type: {kind}\r\n")), "{path}: {head}");
            (head, file)
        };
        let text = |path: &str, kind: &str| String::from_utf8(file(path, kind).1).unwrap();
        for path in ["/", "/index.html"] {
            let policy = "Content-Security-Policy: default-src 'none'; script-src 'self'; style-src 'self' 'unsafe-inline'; font-src 'self'; \
                img-src 'self' data:; connect-src 'self'; base-uri 'none'; form-action 'none'\r\n";
            let (head, _) = file(path, "text/html; charset=utf-8");
            assert!(head.contains(policy), "{head}");
        }
        for (path, data) in [
            ("/page/Onest-Regular.ttf", &include_bytes!("../assets/fonts/Onest-Regular.ttf")[..]),
            ("/page/Onest-SemiBold.ttf", include_bytes!("../assets/fonts/Onest-SemiBold.ttf")),
            ("/page/Onest-Bold.ttf", include_bytes!("../assets/fonts/Onest-Bold.ttf")),
            ("/page/Unbounded-Bold.ttf", include_bytes!("../assets/fonts/Unbounded-Bold.ttf")),
        ] {
            assert!(file(path, "font/ttf").1 == data, "{path}");
        }
        for path in ["/page/", "/page/index.html", "/page/base", "/page/Onest-Regular", "/page/None.ttf", "/page/../base.css", "/page/waveform.css"] {
            assert!(get(27280, path).starts_with("HTTP/1.1 404"), "{path}");
        }

        let page = text("/", "text/html; charset=utf-8");
        let base = text("/page/base.css", "text/css; charset=utf-8");
        let script = text("/page/overlay.js", "text/javascript; charset=utf-8");
        for text in [&page, &base, &script].into_iter().map(String::as_str).chain(looks::BUILTIN.iter().map(|(_, _, css)| *css)) {
            assert!(!text.contains("http://") && !text.contains("https://"), "{text}");
        }
        assert_eq!(page.matches("<script").count(), page.matches("<script src=\"/page/overlay.js\"").count());
        let is_handler = |word: &str| word.to_ascii_lowercase().starts_with("on") && word.contains('=');
        assert!(!page.split(|c: char| c.is_whitespace() || matches!(c, '<' | '"' | '\'')).any(is_handler), "{page}");
        // the script makes the words
        for part in PARTS.iter().filter(|part| **part != "sung") {
            assert_eq!(page.matches(&format!("class=\"{part}\"")).count(), 1, "{part}");
        }
        assert!(!script.contains("requestAnimationFrame") && !script.contains("innerHTML"));
        assert_eq!(check::check(&base), Ok(()));
        let duo = colors::Colors::of(crate::theme::read::DEFAULT_DUO).json();
        for name in COLORS {
            for name in [(*name).to_string(), format!("next-{name}")] {
                let color = duo[name.trim_start_matches("next-")].as_str().unwrap();
                assert!(base.contains(&format!("  --{name}: {color};\n")), "--{name}: {color}");
            }
        }
    }

    /// A cover for the scenes: a sun over waves.
    fn drawn_cover(sky: [u8; 3], sun: [u8; 3], waves: [[u8; 3]; 2]) -> Vec<u8> {
        let picture = image::RgbImage::from_fn(320, 320, |x, y| {
            let [x, y] = [x, y].map(|at| at as f32 / 320.0);
            let is_in_wave = |top: f32, length: f32| y > top + 0.03 * (x * length).sin();
            image::Rgb(if is_in_wave(0.82, 18.0) {
                sky
            } else if is_in_wave(0.68, 14.0) {
                waves[1]
            } else if is_in_wave(0.54, 11.0) {
                waves[0]
            } else if (x - 0.66).hypot(y - 0.32) < 0.18 {
                sun
            } else {
                sky
            })
        });
        let mut file = Vec::new();
        picture.write_to(&mut std::io::Cursor::new(&mut file), image::ImageFormat::Png).unwrap();
        file
    }

    /// Lines that are sung from `start` on, without a break. Their words take 0.2 to 0.6 seconds each.
    fn sung(start: f64, lines: &[&str]) -> Lyrics {
        let mut lyrics = Lyrics::default();
        let (mut at, mut count) = (start, 0.0_f64);
        for line in lines {
            lyrics.synced.push((at, (*line).into()));
            lyrics.word_times.push(line.split_whitespace().map(|_| {
                count += 1.0;
                let begin = at;
                at += 0.2 + 0.4 * (count * 0.37).fract();
                (begin, at)
            }).collect());
        }
        lyrics
    }

    /// The page with invented songs, one scene on each port. An own theme can be tried in the folder it names.
    #[test]
    #[ignore = "serves until it is stopped"]
    fn serves_scenes_to_look_at() {
        let (address, _) = pictures(|path, _| match path {
            "/lantern.png" => (200, drawn_cover([58, 17, 24], [255, 224, 174], [[226, 87, 47], [255, 154, 77]])),
            "/tide.png" => (200, drawn_cover([11, 59, 65], [233, 247, 216], [[31, 122, 120], [63, 174, 157]])),
            "/grey.png" => (200, drawn_cover([40; 3], [230; 3], [[110; 3], [170; 3]])),
            _ => (404, Vec::new()),
        });
        let song = |id: u64, title: &str, artist: &str, cover: &str, duration: f64| Brief { artist: artist.into(), duration, title: title.into(), ..with_cover(id, &address, cover) };
        let lanterns = || song(1, "Paper Lanterns", "The Harbour Lights", "lantern", 214.0);
        let slow_tide = || song(2, "Slow Tide", "Mira Voss", "tide", 187.0);
        let long = song(3, "Everything We Said Before the Lights Came Up (Live at Harbour Hall, Second Night)", "Mira Voss, The Harbour Lights, Nordkai, Ada Lindqvist", "tide", 4271.0);
        let long_next = song(4, "Paper Lanterns, Reprise for Two Pianos and a Very Small Orchestra", "The Harbour Lights, Ada Lindqvist", "lantern", 200.0);
        let no_spaces = song(5, "\u{591c}\u{306e}\u{6e2f}\u{3067}\u{5f85}\u{3063}\u{3066}\u{3044}\u{308b}\u{1f3ee}\u{6c34}\u{9762}\u{306b}\u{6620}\u{308b}\u{63d0}\u{706f}\u{306e}\u{3046}\u{305f}\u{304c}\u{805e}\u{3053}\u{3048}\u{308b}\u{307e}\u{3067}\u{7720}\u{3089}\u{306a}\u{3044}\u{8857}\u{306e}\u{9577}\u{3044}\u{7269}\u{8a9e}\u{305d}\u{3057}\u{3066}\u{671d}\u{304c}\u{6765}\u{308b}", "\u{0645}\u{0635}\u{0627}\u{0628}\u{064a}\u{062d} \u{0627}\u{0644}\u{0645}\u{064a}\u{0646}\u{0627}\u{0621} \u{1f30a}", "tide", 214.0);
        let arabic = song(6, "\u{0623}\u{063a}\u{0646}\u{064a}\u{0629} \u{0627}\u{0644}\u{0628}\u{062d}\u{0631} \u{1f319}", "\u{6e2f}\u{306e}\u{706f}", "lantern", 200.0);
        let cd = Quality { bits: Some(16), rate: Some(44_100) };
        let high = Quality { bits: Some(24), rate: Some(96_000) };
        let folder = std::env::temp_dir().join("oxytide-overlay-scenes");
        std::fs::create_dir_all(&folder).unwrap();
        let loud = |part: usize| [30.0, 55.0, 90.0, 60.0, 95.0, 70.0, 40.0][part * 7 / WAVE_PARTS];
        let wave = || (0..WAVE_PARTS).map(|part| (loud(part) * (0.75 + 0.25 * (part as f32 * 2.3).sin() * (part as f32 * 0.7).cos())) as u8).collect();
        let mut servers = Vec::new();
        for (port, (name, now, next, share, quality, has_wave)) in (27240..).zip([
            ("usual", lanterns(), Some(slow_tide()), 0.38, high, true),
            ("long", long, Some(long_next), 0.38, cd, true),
            ("other letters, no spaces", no_spaces, Some(arabic), 0.55, high, true),
            ("no next song", lanterns(), None, 0.38, high, true),
            ("no waveform", lanterns(), Some(slow_tide()), 0.7, high, false),
            ("no audio values", lanterns(), Some(slow_tide()), 0.38, Quality::default(), true),
            ("no cover", song(7, "Paper Lanterns", "The Harbour Lights", "none", 214.0), Some(song(8, "Slow Tide", "Mira Voss", "none", 187.0)), 0.38, high, true),
            ("a grey cover", song(9, "\u{c5}ngstr\u{f6}m Ypsilon", "The Harbour Lights", "grey", 214.0), Some(slow_tide()), 0.38, high, true),
            ("at the start", slow_tide(), Some(lanterns()), 0.0, high, true),
            ("at the end", slow_tide(), Some(lanterns()), 1.0, high, true),
        ]) {
            let o = server_with(port, folder.clone());
            let (id, place) = (now.id, now.duration * share);
            o.set(Some(Song { now, next }), true, place, None, 1.0, quality);
            if has_wave {
                o.set_wave(id, wave);
            }
            println!("http://127.0.0.1:{port}/?theme=fill  {name}");
            servers.push(o);
        }

        // All at 50 seconds into the song, where the last word has begun 2 seconds ago or begins in 2 seconds: the
        // clock of the page runs on for a second until the next answer has the same place.
        let lit = Lyrics {
            word_times: vec![vec![(46.0, 46.5), (46.5, 47.0), (47.0, 48.0), (52.0, 52.5), (52.5, 53.0), (53.0, 53.2), (53.2, 53.5)]],
            ..timed(&[(46.0, "We hung the lanterns over the water"), (54.0, "And nobody asked who would row")])
        };
        let of_lines = |text: &str| timed(&[(46.0, text), (54.0, "And nobody asked who would row")]);
        let scenes = [
            ("words", lit),
            ("lines", of_lines("We hung the lanterns over the water")),
            ("a long line", of_lines("And all the boats came back without their names, and all the names came back without their boats, and we stood counting both until the morning found the pier")),
            ("a line without spaces", of_lines(&"Lalalaleylalalaloo".repeat(9))),
            ("arabic", timed(&[(46.0, "\u{0639}\u{0644}\u{0642}\u{0646}\u{0627} \u{0627}\u{0644}\u{0645}\u{0635}\u{0627}\u{0628}\u{064a}\u{062d} \u{0641}\u{0648}\u{0642} \u{0627}\u{0644}\u{0645}\u{0627}\u{0621} \u{0648}\u{0627}\u{0646}\u{062a}\u{0638}\u{0631}\u{0646}\u{0627}"), (54.0, "\u{0648}\u{0644}\u{0645} \u{064a}\u{0633}\u{0623}\u{0644} \u{0623}\u{062d}\u{062f}")])),
            ("letters the fonts lack", timed(&[(46.0, "\u{6c34}\u{306e}\u{4e0a}\u{306b} \u{706f}\u{7c60}\u{3092} \u{639b}\u{3051}\u{305f} \u{1f3ee}"), (54.0, "\u{03ba}\u{03b1}\u{03b9} \u{03ba}\u{03b1}\u{03bd}\u{03b5}\u{03af}\u{03c2} \u{1f30a}")])),
            ("html", of_lines("<img src=x onerror=alert(1)> <b>row</b> &amp; on")),
            ("a break, the next line due", timed(&[(40.0, "We hung the lanterns over the water"), (45.0, ""), (54.0, "And nobody asked who would row")])),
            ("a break", timed(&[(40.0, "We hung the lanterns over the water"), (45.0, ""), (90.0, "And nobody asked who would row")])),
            ("lyrics without times", Lyrics { plain: "We hung the lanterns over the water".into(), ..Lyrics::default() }),
        ];
        // 27250 and the ports after it belong to other tests
        for (port, (name, lyrics)) in (27300..).zip(&scenes) {
            let o = server_with(port, folder.clone());
            o.set(Some(Song { now: lanterns(), next: Some(slow_tide()) }), true, 50.0, None, 1.0, high);
            o.set_wave(1, wave);
            tell_lyrics(&o, 1, lyrics, 1, 0);
            println!("http://127.0.0.1:{port}/?theme=fill&lyrics=1  {name}");
            servers.push(o);
        }

        let text = [
            "We hung the lanterns over the water", "And nobody asked who would row", "The tide was a letter that came without stamps", "I read it aloud to the boats",
            "Oh, slow down, harbour", "Keep one of the lights for me", "The ferryman counted his coins in the dark", "And gave us the smallest one back",
            "So we paid with a song that we only half knew", "And he hummed us the rest of the way", "Oh, slow down, harbour", "Keep one of the lights for me",
            "There is salt on the window and sand in the bread", "There is somebody's coat by the door", "We hung the lanterns over the water", "And nobody asks any more",
        ];
        let other = ["Slow tide, carry the morning", "Under the bridge and away", "Nothing we said was a warning", "Nothing we meant was to stay"].repeat(4);
        let mut runs = Vec::new();
        for (port, (name, has_words)) in (27310..).zip([("running words", true), ("running lines", false)]) {
            let o = server_with(port, folder.clone());
            let lyrics = [&text[..], &other[..]].map(|lines| {
                let all = sung(1.0, lines);
                if has_words { all } else { Lyrics { word_times: Vec::new(), ..all } }
            });
            println!("http://127.0.0.1:{port}/?theme=fill&lyrics=1  {name}");
            runs.push((o, lyrics));
        }
        let songs = [lanterns(), slow_tide()];
        let run = move |which: usize, place: f64| {
            for (o, lyrics) in &runs {
                let song = &songs[which];
                o.set(Some(Song { now: song.clone(), next: Some(songs[1 - which].clone()) }), true, place, Some(Instant::now()), 1.0, high);
                tell_lyrics(o, song.id, &lyrics[which], 1, 0);
            }
            (which, place, Instant::now())
        };
        let now = Mutex::new(run(0, 0.0));
        let (remote, _) = pictures(move |path, _| {
            let mut now = now.lock().unwrap();
            let (which, place, since) = *now;
            *now = match path {
                "/start" => run(0, 0.0),
                "/back" => run(which, (place + since.elapsed().as_secs_f64() - 20.0).max(0.0)),
                "/next" => run(1 - which, 0.0),
                _ => return (404, Vec::new()),
            };
            (200, Vec::new())
        });
        println!("remote: {remote}/start, /back (by 20 seconds) and /next, for what runs");
        println!("own themes: {}", folder.display());
        loop {
            std::thread::park();
        }
    }
}
