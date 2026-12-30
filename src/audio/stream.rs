//! The bytes of a track while they arrive: a window of at most `AHEAD` bytes before and `BEHIND`
//! bytes after the place the decoder reads, filled by a download task.
//!
//! A single file is fetched with HTTP range requests, so a read far away (a seek) starts a new
//! request there instead of downloading everything in between. The segments of a DASH stream are
//! fetched one after the other as one sequence of bytes; jumping in it is done by the deck, which
//! starts again at the segment it needs.

use std::collections::VecDeque;
use std::future::Future;
use std::io::{self, Read, Seek, SeekFrom};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock};
use std::time::Duration;

use tokio::sync::Notify;

/// Bytes kept ahead of the reader: about 20 s of hi-res FLAC, more of everything else.
pub const AHEAD: usize = 4 * 1024 * 1024;
/// Bytes kept behind the reader, for decoders that look back a little.
pub const BEHIND: usize = 1024 * 1024;
/// With this much ahead a deck has enough for others to load something too, until it has less than `HUNGRY`.
pub const FED: u64 = (AHEAD * 3 / 4) as u64;
pub const HUNGRY: u64 = (AHEAD / 2) as u64;
/// A reader waits this long for bytes that do not come before giving up.
const STALL: Duration = Duration::from_secs(30);
/// Connection failures in a row before the download gives up.
const RETRIES: u32 = 4;
/// A connection that says nothing for this long is given up, well before `AHEAD` has been played.
/// Every failure in a row adds as much again, for slow networks.
const SILENCE: Duration = Duration::from_secs(5);
const MAX_SILENCE: Duration = Duration::from_secs(15);

/// What to fetch.
#[derive(Clone, Debug)]
pub enum Plan {
    /// One file, with range requests.
    File(String),
    /// These addresses one after the other (no jumping around).
    Sequence(Vec<String>),
}

#[derive(Default)]
struct State {
    /// Where `buf` begins in the stream.
    base: u64,
    buf: VecDeque<u8>,
    /// Where the reader is.
    read_pos: u64,
    /// The reader wants bytes from here, outside the window: start again there.
    want: Option<u64>,
    /// Length of the whole stream, once known.
    len: Option<u64>,
    /// Everything up to the end has arrived.
    done: bool,
    error: Option<String>,
}

impl State {
    fn end(&self) -> u64 {
        self.base + self.buf.len() as u64
    }

    fn reaches_end(&self) -> bool {
        self.len.is_some_and(|len| self.end() >= len)
    }
}

struct Shared {
    state: Mutex<State>,
    /// Signalled when bytes arrive (or the download ends).
    arrived: Condvar,
    /// Signalled when the reader moved on or wants something else.
    moved: Notify,
    cancel: AtomicBool,
    /// Whether `cancel` also ends a download that waits for the server.
    hangs_up: bool,
    /// Signalled with `cancel`, for `hangs_up`.
    cancelled: Notify,
    /// It ended because nothing came any more, not because of what the server said.
    is_lost: AtomicBool,
}

impl Shared {
    fn new(hangs_up: bool) -> Self {
        Self {
            state: Mutex::default(),
            arrived: Condvar::new(),
            moved: Notify::new(),
            cancel: AtomicBool::new(false),
            hangs_up,
            cancelled: Notify::new(),
            is_lost: AtomicBool::new(false),
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn lose<E>(&self, error: E) -> E {
        self.is_lost.store(true, Ordering::Relaxed);
        error
    }

    /// Fails once the reader has gone.
    fn wanted(&self) -> Result<(), String> {
        if self.cancel.load(Ordering::Relaxed) { Err("stopped".into()) } else { Ok(()) }
    }

    /// One more failure in a row: pauses before the next request, or gives up. A seek and the end of the
    /// reader end the pause.
    async fn fail(&self, failures: &mut u32, error: String) -> Result<(), String> {
        *failures += 1;
        if *failures > RETRIES {
            return Err(self.lose(error));
        }
        let called = async {
            loop {
                let notified = self.moved.notified();
                if self.wanted().is_err() || self.lock().want.is_some() {
                    break;
                }
                notified.await;
            }
        };
        let _ = tokio::time::timeout(Duration::from_millis(250 << *failures), called).await;
        Ok(())
    }
}

/// The runtime all track downloads run on: one thread, however many decks there are.
fn runtime() -> Option<&'static tokio::runtime::Runtime> {
    static RT: OnceLock<Option<tokio::runtime::Runtime>> = OnceLock::new();
    RT.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .thread_name("oxytide-fetch")
            .enable_all()
            .build()
            .map_err(|e| log::error!("no download runtime: {e}"))
            .ok()
    })
    .as_ref()
}

/// The client all downloads share, and how many there were before it.
#[derive(Clone)]
struct Http {
    client: reqwest::Client,
    nth: u64,
}

static HTTP: Mutex<(u64, Option<reqwest::Client>)> = Mutex::new((0, None));

impl Http {
    fn get() -> Option<Self> {
        let mut http = HTTP.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if http.1.is_none() {
            http.1 = build_client();
        }
        Some(Self { client: http.1.clone()?, nth: http.0 })
    }

    /// Requests after this go over a new connection: a pool keeps sending them over the HTTP/2
    /// connection it has, even when that no longer answers.
    fn give_up(&self) {
        let mut http = HTTP.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if http.0 == self.nth {
            *http = (self.nth + 1, None);
        }
    }

    /// Wait for the server, but not for long.
    async fn hear<T>(&self, failures: u32, answer: impl Future<Output = reqwest::Result<T>>) -> Result<T, String> {
        let patience = (SILENCE * (failures + 1)).min(MAX_SILENCE);
        if let Ok(answer) = tokio::time::timeout(patience, answer).await {
            answer.map_err(|e| e.without_url().to_string())
        } else {
            self.give_up();
            Err(format!("nothing came for {patience:?}"))
        }
    }
}

fn build_client() -> Option<reqwest::Client> {
    reqwest::Client::builder()
        .user_agent(crate::http::USER_AGENT)
        .connect_timeout(Duration::from_secs(10))
        // no limit for the whole answer (a paused track holds it open), but for each read
        .read_timeout(Duration::from_secs(20))
        // a connection to the CDN costs about half a second to open: keep it for a while
        .pool_idle_timeout(Duration::from_secs(600))
        .http2_keep_alive_interval(Duration::from_secs(30))
        .http2_keep_alive_timeout(Duration::from_secs(10))
        .http2_keep_alive_while_idle(true)
        .https_only(!cfg!(debug_assertions))
        .redirect(reqwest::redirect::Policy::limited(3))
        .build()
        .map_err(|e| log::error!("no HTTP client for streams: {e}"))
        .ok()
}

/// Open a connection to where a track's bytes come from before it plays: the handshake with the
/// CDN (about half a second when cold) is then done when the track starts. Asks for one byte.
pub fn warm(url: &str) {
    let (Some(rt), Some(http)) = (runtime(), Http::get()) else { return };
    let request = http.client.get(url).header(reqwest::header::RANGE, "bytes=0-0");
    rt.spawn(async move {
        let began = std::time::Instant::now();
        match request.send().await {
            Ok(resp) => {
                let _ = resp.bytes().await;
                log::debug!("connection to the stream ready in {:?}", began.elapsed());
            }
            Err(e) => log::debug!("could not warm the stream: {}", crate::http::redact(&e.to_string())),
        }
    });
}

/// Reads a track's bytes for the decoder; dropping it ends the download.
pub struct StreamReader {
    shared: Arc<Shared>,
    pos: u64,
    seekable: bool,
}

impl StreamReader {
    /// Start downloading; `ready` waits for the first answer.
    ///
    /// Stopped while the server says nothing, the download waits on until `Http::hear` gives up: whoever
    /// skips sooner than that would otherwise never get away from a dead connection.
    pub fn start(plan: Plan) -> Self {
        Self::begin(plan, false)
    }

    /// Like `start`, for a stream that does not play: stopped, it closes its connection at once.
    pub fn start_aside(plan: Plan) -> Self {
        Self::begin(plan, true)
    }

    fn begin(plan: Plan, hangs_up: bool) -> Self {
        let shared = Arc::new(Shared::new(hangs_up));
        let seekable = matches!(plan, Plan::File(_));
        let checked = match &plan {
            Plan::File(url) => std::slice::from_ref(url),
            Plan::Sequence(urls) => urls.as_slice(),
        }
        .iter()
        .try_for_each(|url| crate::manifest::check_url(url).map_err(|e| e.to_string()));
        let started = checked.and_then(|()| {
            let rt = runtime().ok_or("no download runtime")?;
            rt.spawn(download(plan, shared.clone()));
            Ok::<(), String>(())
        });
        if let Err(e) = started {
            shared.lock().error = Some(e);
        }
        Self { shared, pos: 0, seekable }
    }

    /// Wait for the first answer: for a file, it gives the length (and with it, seeking).
    pub fn ready(&self) -> io::Result<()> {
        let state = self.wait(|s| s.len.is_some() || s.done || s.error.is_some() || !s.buf.is_empty())?;
        match &state.error {
            Some(e) => Err(io::Error::other(e.clone())),
            None => Ok(()),
        }
    }

    /// Start downloading and wait for the first answer.
    #[cfg(test)]
    pub fn open(plan: Plan) -> io::Result<Self> {
        let reader = Self::start(plan);
        reader.ready()?;
        Ok(reader)
    }

    /// Wait until `ready` holds, the download failed, or it was stopped.
    fn wait(&self, ready: impl Fn(&State) -> bool) -> io::Result<MutexGuard<'_, State>> {
        wait(&self.shared, ready)
    }

    /// Stop the download (also from another thread, through a clone of the handle).
    pub fn stopper(&self) -> Stopper {
        Stopper(self.shared.clone())
    }

    pub fn supply(&self) -> Supply {
        Supply(self.shared.clone())
    }
}

/// How much of a stream waits for its reader.
#[derive(Clone)]
pub struct Supply(Arc<Shared>);

impl Supply {
    /// The bytes that wait beyond the reader, and whether the end of the stream has arrived.
    pub fn ahead(&self) -> (u64, bool) {
        let state = self.0.lock();
        // what is there belongs to the place the reader has left
        if state.want.is_some() {
            return (0, false);
        }
        let has_end = state.done || state.len.is_some_and(|len| state.end() >= len);
        (state.end().saturating_sub(state.read_pos), has_end)
    }
}

/// Wait until `ready` holds, the download failed, or it was stopped.
fn wait(shared: &Shared, ready: impl Fn(&State) -> bool) -> io::Result<MutexGuard<'_, State>> {
    let mut state = shared.lock();
    // stalled means no bytes for a while, however often the reader was woken meanwhile
    let progress = |s: &State| (s.base, s.end(), s.done);
    let mut seen = progress(&state);
    let mut since = std::time::Instant::now();
    while !ready(&state) {
        if shared.cancel.load(Ordering::Relaxed) {
            // not `Interrupted`: symphonia would try again for ever
            return Err(io::Error::new(io::ErrorKind::ConnectionAborted, "stopped"));
        }
        if let Some(e) = &state.error {
            return Err(io::Error::other(e.clone()));
        }
        if progress(&state) != seen {
            seen = progress(&state);
            since = std::time::Instant::now();
        }
        if since.elapsed() >= STALL {
            return Err(shared.lose(io::Error::new(io::ErrorKind::TimedOut, "the stream stalled")));
        }
        state = shared.arrived.wait_timeout(state, Duration::from_millis(100)).unwrap_or_else(std::sync::PoisonError::into_inner).0;
    }
    Ok(state)
}

/// Ends a download and wakes its reader.
#[derive(Clone)]
pub struct Stopper(Arc<Shared>);

impl Stopper {
    pub fn stop(&self) {
        self.0.cancel.store(true, Ordering::Relaxed);
        self.0.moved.notify_one();
        self.0.cancelled.notify_one();
        self.0.arrived.notify_all();
    }

    /// See `Supply::ahead`.
    pub fn has_end(&self) -> bool {
        Supply(self.0.clone()).ahead().1
    }

    /// Whether the download gave up for lack of a connection.
    pub fn is_lost(&self) -> bool {
        self.0.is_lost.load(Ordering::Relaxed)
    }
}

impl Drop for StreamReader {
    fn drop(&mut self) {
        self.stopper().stop();
    }
}

impl Read for StreamReader {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if out.is_empty() {
            return Ok(0);
        }
        let pos = self.pos;
        let mut asked = false;
        let mut state = self.shared.lock();
        loop {
            if state.len.is_some_and(|len| pos >= len) {
                return Ok(0);
            }
            let (base, end) = (state.base, state.end());
            if pos >= base && pos < end {
                break;
            }
            if state.done && pos >= end && state.want.is_none() && asked {
                return Ok(0);
            }
            if !asked {
                // the download goes on from where the reader is now; far from what is there (or
                // coming soon), it starts again from here
                state.read_pos = pos;
                let coming = pos >= base && pos <= end + AHEAD as u64;
                if !coming || (state.done && pos >= end) {
                    if !self.seekable {
                        if state.done {
                            return Ok(0);
                        }
                        return Err(io::Error::new(io::ErrorKind::Unsupported, "cannot jump in this stream"));
                    }
                    state.want = Some(pos);
                }
                asked = true;
                self.shared.moved.notify_one();
            }
            drop(state);
            state = wait(&self.shared, |s| {
                s.want.is_none() && ((pos >= s.base && pos < s.end()) || s.done || s.len.is_some_and(|l| pos >= l))
            })?;
        }
        let offset = (pos - state.base) as usize;
        let (a, b) = state.buf.as_slices();
        let n = if offset < a.len() {
            let n = out.len().min(a.len() - offset);
            out[..n].copy_from_slice(&a[offset..offset + n]);
            n
        } else {
            let o = offset - a.len();
            let n = out.len().min(b.len() - o);
            out[..n].copy_from_slice(&b[o..o + n]);
            n
        };
        self.pos += n as u64;
        state.read_pos = self.pos;
        drop(state);
        self.shared.moved.notify_one();
        Ok(n)
    }
}

impl Seek for StreamReader {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let len = self.shared.lock().len;
        let target = match to {
            SeekFrom::Start(p) => Some(p),
            SeekFrom::Current(d) => self.pos.checked_add_signed(d),
            SeekFrom::End(d) => len.and_then(|l| l.checked_add_signed(d)),
        }
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "seek outside the stream"))?;
        if target != self.pos && !self.seekable && target < self.shared.lock().base {
            return Err(io::Error::new(io::ErrorKind::Unsupported, "cannot jump back in this stream"));
        }
        self.pos = target;
        Ok(target)
    }
}

impl symphonia::core::io::MediaSource for StreamReader {
    fn is_seekable(&self) -> bool {
        self.seekable
    }

    fn byte_len(&self) -> Option<u64> {
        if self.seekable { self.shared.lock().len } else { None }
    }
}

/// Fetch `plan` into the shared window until it is all there, stopped, or failed for good.
async fn download(plan: Plan, shared: Arc<Shared>) {
    let fetch = async {
        match plan {
            Plan::File(url) => fetch_file(&url, &shared).await,
            Plan::Sequence(urls) => fetch_sequence(&urls, &shared).await,
        }
    };
    let result = tokio::select! {
        result = fetch => result,
        () = shared.cancelled.notified(), if shared.hangs_up => Err("stopped".into()),
    };
    let mut state = shared.lock();
    match result {
        Ok(()) => state.done = true,
        Err(e) if shared.cancel.load(Ordering::Relaxed) => log::debug!("download stopped: {e}"),
        Err(e) => {
            let e = crate::http::redact(&e);
            log::warn!("stream download failed: {e}");
            state.error = Some(e);
        }
    }
    drop(state);
    shared.arrived.notify_all();
}

/// What a response chunk loop ended with.
enum Pass {
    /// The answer is over.
    End,
    /// The reader wants another place: request again from there.
    Restart,
}

/// Feed one answer's body into the window, keeping its size in bounds.
async fn pump(http: &Http, resp: &mut reqwest::Response, shared: &Shared, mut skip: u64, mut failures: u32) -> Result<Pass, String> {
    loop {
        // wait while the window ahead is full
        loop {
            let notified = shared.moved.notified();
            {
                let state = shared.lock();
                shared.wanted()?;
                if state.want.is_some() {
                    return Ok(Pass::Restart);
                }
                if state.end() < state.read_pos + AHEAD as u64 {
                    break;
                }
            }
            notified.await;
        }
        let Some(chunk) = http.hear(failures, resp.chunk()).await? else { return Ok(Pass::End) };
        failures = 0;
        let mut chunk = &chunk[..];
        if skip > 0 {
            // a server that ignored the range: drop what comes before it
            let n = skip.min(chunk.len() as u64) as usize;
            chunk = &chunk[n..];
            skip -= n as u64;
        }
        let mut state = shared.lock();
        if state.want.is_some() {
            return Ok(Pass::Restart);
        }
        state.buf.extend(chunk);
        // forget what lies well behind the reader
        let keep_from = state.read_pos.saturating_sub(BEHIND as u64);
        if keep_from > state.base {
            let drop_n = ((keep_from - state.base) as usize).min(state.buf.len());
            state.buf.drain(..drop_n);
            state.base += drop_n as u64;
        }
        drop(state);
        shared.arrived.notify_all();
    }
}

async fn fetch_file(url: &str, shared: &Shared) -> Result<(), String> {
    let mut failures = 0;
    loop {
        shared.wanted()?;
        let from = {
            let mut state = shared.lock();
            if let Some(want) = state.want.take() {
                state.base = want;
                state.buf.clear();
                state.done = false;
                failures = 0;
            }
            let all_there = state.reaches_end();
            state.done = all_there;
            (!all_there).then(|| state.end())
        };
        let Some(from) = from else {
            // all there: wait in case the reader goes back to a part already forgotten
            shared.arrived.notify_all();
            loop {
                let notified = shared.moved.notified();
                shared.wanted()?;
                if shared.lock().want.is_some() {
                    break;
                }
                notified.await;
            }
            continue;
        };
        let asked = std::time::Instant::now();
        let http = Http::get().ok_or("no HTTP client")?;
        let resp = http.hear(failures, http.client.get(url).header(reqwest::header::RANGE, format!("bytes={from}-")).send()).await;
        log::debug!("range from {from}: answer after {:?}", asked.elapsed());
        let mut resp = match resp {
            Ok(r) if r.status().is_success() => r,
            Ok(r) if r.status() == reqwest::StatusCode::RANGE_NOT_SATISFIABLE => {
                // past the end, whatever length was known; one that has this place in it would lead here again
                let len = len_in_range(&r).filter(|len| *len <= from).unwrap_or(from);
                shared.lock().len = Some(len);
                continue;
            }
            Ok(r) => return Err(format!("the stream answered with {}", r.status())),
            Err(e) => {
                shared.fail(&mut failures, e).await?;
                continue;
            }
        };
        let partial = resp.status() == reqwest::StatusCode::PARTIAL_CONTENT;
        let len = if partial { len_in_range(&resp) } else { resp.content_length() };
        {
            let mut state = shared.lock();
            if len.is_some() {
                state.len = len;
            }
        }
        shared.arrived.notify_all();
        let skip = if partial { 0 } else { from };
        let pass = pump(&http, &mut resp, shared, skip, failures).await;
        let has_more = shared.lock().end() > from;
        match pass {
            Ok(Pass::Restart) => {}
            Ok(Pass::End) => {
                set_len_to_end(shared);
                // all there now, or the server closed early (a long pause): the loop decides
                if has_more || shared.lock().reaches_end() {
                    failures = 0;
                } else {
                    shared.fail(&mut failures, "the answer was empty".into()).await?;
                }
            }
            Err(e) if shared.cancel.load(Ordering::Relaxed) => return Err(e),
            Err(e) if has_more => {
                failures = 1;
                log::debug!("stream interrupted ({e}), going on");
            }
            Err(e) => shared.fail(&mut failures, e).await?,
        }
    }
}

/// The length of the whole file as `Content-Range` gives it.
fn len_in_range(resp: &reqwest::Response) -> Option<u64> {
    resp.headers().get(reqwest::header::CONTENT_RANGE)?.to_str().ok()?.rsplit('/').next()?.parse().ok()
}

/// Without a length from the server, the stream ends where the bytes ended.
fn set_len_to_end(shared: &Shared) {
    let mut state = shared.lock();
    if state.len.is_none() {
        let end = state.end();
        state.len = Some(end);
    }
}

async fn fetch_sequence(urls: &[String], shared: &Shared) -> Result<(), String> {
    for url in urls {
        let mut failures = 0;
        // a segment that breaks off is fetched again from where it stopped
        let mut got: u64 = 0;
        loop {
            shared.wanted()?;
            let http = Http::get().ok_or("no HTTP client")?;
            let mut req = http.client.get(url);
            if got > 0 {
                req = req.header(reqwest::header::RANGE, format!("bytes={got}-"));
            }
            let result = match http.hear(failures, req.send()).await {
                Ok(mut r) if r.status().is_success() => {
                    let skip = if got > 0 && r.status() != reqwest::StatusCode::PARTIAL_CONTENT { got } else { 0 };
                    let before = shared.lock().end();
                    let pass = pump(&http, &mut r, shared, skip, failures).await;
                    let more = shared.lock().end() - before;
                    if more > 0 {
                        got += more;
                        failures = 0;
                    }
                    pass
                }
                Ok(r) => return Err(format!("the stream answered with {}", r.status())),
                Err(e) => Err(e),
            };
            match result {
                Ok(Pass::End) => break,
                Ok(Pass::Restart) => return Err("cannot jump in this stream".into()),
                Err(e) if shared.cancel.load(Ordering::Relaxed) => return Err(e),
                Err(e) => shared.fail(&mut failures, e).await?,
            }
        }
    }
    Ok(())
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::io::Write;
    use std::sync::atomic::AtomicUsize;
    use std::sync::mpsc::Receiver;

    /// A tiny HTTP server for tests: serves `data` with range support.
    pub fn serve(data: Arc<Vec<u8>>, ranges: bool) -> (String, Arc<AtomicUsize>) {
        answer(move |from| {
            let head = if ranges && from > 0 {
                format!("206 Partial Content\r\nContent-Length: {}\r\nContent-Range: bytes {from}-{}/{}", data.len() - from, data.len() - 1, data.len())
            } else {
                format!("200 OK\r\nContent-Length: {}", data.len())
            };
            (head, if ranges { data[from..].to_vec() } else { data.to_vec() })
        })
    }

    /// Answers each request with the status, headers and body that `with` has for the place it asks for, and
    /// hangs up. Counts the requests.
    fn answer(with: impl Fn(usize) -> (String, Vec<u8>) + Send + Sync + 'static) -> (String, Arc<AtomicUsize>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://127.0.0.1:{}/t", listener.local_addr().unwrap().port());
        let requests = Arc::new(AtomicUsize::new(0));
        let (count, with) = (requests.clone(), Arc::new(with));
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut s) = stream else { continue };
                let with = with.clone();
                count.fetch_add(1, Ordering::Relaxed);
                std::thread::spawn(move || {
                    let mut req = Vec::new();
                    let mut b = [0u8; 1];
                    while !req.ends_with(b"\r\n\r\n") && s.read(&mut b).is_ok_and(|n| n == 1) {
                        req.push(b[0]);
                    }
                    let text = String::from_utf8_lossy(&req).to_lowercase();
                    let from: usize = text.split("range: bytes=").nth(1).and_then(|r| r.split('-').next()?.trim().parse().ok()).unwrap_or(0);
                    let (head, body) = with(from);
                    let _ = s.write_all(format!("HTTP/1.1 {head}\r\nConnection: close\r\n\r\n").as_bytes());
                    let _ = s.write_all(&body);
                });
            }
        });
        (url, requests)
    }

    fn data(n: usize) -> Arc<Vec<u8>> {
        Arc::new((0..n).map(|i| (i % 251) as u8).collect())
    }

    #[test]
    fn reads_a_file_seeks_far_and_keeps_the_window_small() {
        let d = data(12 * 1024 * 1024);
        for ranges in [true, false] {
            let (url, requests) = serve(d.clone(), ranges);
            let mut r = StreamReader::open(Plan::File(url)).unwrap();
            assert_eq!(symphonia::core::io::MediaSource::byte_len(&r), Some(d.len() as u64));
            let mut buf = vec![0u8; 100_000];
            r.read_exact(&mut buf).unwrap();
            assert_eq!(buf[..], d[..100_000]);
            // far ahead: a new request there (or, without ranges, skipping to it)
            r.seek(SeekFrom::Start(10 * 1024 * 1024)).unwrap();
            r.read_exact(&mut buf).unwrap();
            assert_eq!(buf[..], d[10 * 1024 * 1024..10 * 1024 * 1024 + 100_000]);
            assert!(requests.load(Ordering::Relaxed) >= 2);
            // back to the start
            r.seek(SeekFrom::Start(5)).unwrap();
            r.read_exact(&mut buf[..10]).unwrap();
            assert_eq!(buf[..10], d[5..15]);
            // the window never holds much more than it should
            std::thread::sleep(Duration::from_millis(300));
            assert!(r.shared.lock().buf.len() <= AHEAD + BEHIND + 64 * 1024 + 16 * 1024);
            // to the end
            r.seek(SeekFrom::End(-3)).unwrap();
            let mut tail = Vec::new();
            r.read_to_end(&mut tail).unwrap();
            assert_eq!(tail[..], d[d.len() - 3..]);
        }
    }

    #[test]
    fn reads_segments_in_order() {
        let d = data(300_000);
        let (url, _) = serve(d.clone(), true);
        let mut r = StreamReader::open(Plan::Sequence(vec![url.clone(), url.clone(), url])).unwrap();
        let mut all = Vec::new();
        r.read_to_end(&mut all).unwrap();
        assert_eq!(all.len(), 3 * d.len());
        assert_eq!(all[d.len()..2 * d.len()], d[..]);

    }

    #[test]
    fn a_server_that_goes_silent_is_asked_again_over_a_new_connection() {
        let d = data(300_000);
        let (good, _) = serve(d.clone(), true);
        let good = good.trim_start_matches("http://").trim_end_matches("/t").to_owned();
        for file in [true, false] {
            // the first connection hands over 100 kB and then says nothing, the others work
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let url = format!("http://127.0.0.1:{}/t", listener.local_addr().unwrap().port());
            let (d2, good) = (d.clone(), good.clone());
            std::thread::spawn(move || {
                let (mut silent, _) = listener.accept().unwrap();
                let _ = silent.read(&mut [0u8; 4096]);
                let _ = silent.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n", d2.len()).as_bytes());
                let _ = silent.write_all(&d2[..100_000]);
                for s in listener.incoming() {
                    let (Ok(mut from), Ok(mut to)) = (s, std::net::TcpStream::connect(&good)) else { return };
                    let (mut back, mut answer) = (from.try_clone().unwrap(), to.try_clone().unwrap());
                    std::thread::spawn(move || std::io::copy(&mut from, &mut to));
                    std::thread::spawn(move || {
                        let _ = std::io::copy(&mut answer, &mut back);
                        let _ = back.shutdown(std::net::Shutdown::Both);
                    });
                }
            });
            let before = Http::get().unwrap().nth;
            let began = std::time::Instant::now();
            let mut r = StreamReader::open(if file { Plan::File(url) } else { Plan::Sequence(vec![url]) }).unwrap();
            let mut all = Vec::new();
            r.read_to_end(&mut all).unwrap();
            assert!(all == *d, "{} bytes", all.len());
            assert!(began.elapsed() < Duration::from_secs(10), "{:?}", began.elapsed());
            assert!(Http::get().unwrap().nth > before);
        }
    }

    /// Answers every request with a file of `length` bytes, sends `body` of it and then nothing more; without
    /// an `answer` it says nothing at all. Tells when it was asked and when the other side has gone.
    pub fn hush(answer: Option<(usize, Vec<u8>)>) -> (String, Receiver<()>, Receiver<()>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://127.0.0.1:{}/t", listener.local_addr().unwrap().port());
        let ((is_asked, asked), (is_gone, gone)) = (std::sync::mpsc::channel(), std::sync::mpsc::channel());
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut s) = stream else { continue };
                let (answer, is_asked, is_gone) = (answer.clone(), is_asked.clone(), is_gone.clone());
                std::thread::spawn(move || {
                    let mut request = Vec::new();
                    let mut b = [0u8; 1];
                    while !request.ends_with(b"\r\n\r\n") && s.read(&mut b).is_ok_and(|n| n == 1) {
                        request.push(b[0]);
                    }
                    let _ = is_asked.send(());
                    if let Some((length, body)) = answer {
                        let _ = s.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {length}\r\n\r\n").as_bytes());
                        let _ = s.write_all(&body);
                    }
                    let _ = s.read(&mut b);
                    let _ = is_gone.send(());
                });
            }
        });
        (url, asked, gone)
    }

    /// Refuses every connection. A port that a test has given back can belong to the server of another one.
    pub const NOBODY: &str = "http://127.0.0.1:1/t";

    /// Answers one request with `body` of a file of `length` bytes, and hangs up on all others.
    pub fn break_off(length: usize, body: Vec<u8>) -> String {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://127.0.0.1:{}/t", listener.local_addr().unwrap().port());
        std::thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            let mut request = Vec::new();
            let mut b = [0u8; 1];
            while !request.ends_with(b"\r\n\r\n") && s.read(&mut b).is_ok_and(|n| n == 1) {
                request.push(b[0]);
            }
            let _ = s.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {length}\r\n\r\n").as_bytes());
            let _ = s.write_all(&body);
            drop(s);
            listener.incoming().for_each(drop);
        });
        url
    }

    #[test]
    fn a_reader_hears_that_the_download_gave_up() {
        let mut reader = StreamReader::start(Plan::File(break_off(10_000, vec![7; 4000])));
        let (sender, heard) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut bytes = Vec::new();
            let is_error = reader.read_to_end(&mut bytes).is_err();
            let _ = sender.send((bytes.len(), is_error));
        });
        assert_eq!(heard.recv_timeout(Duration::from_secs(20)), Ok((4000, true)));
    }

    /// How often the client that all downloads of this process share has been replaced.
    pub fn replaced() -> u64 {
        Http::get().unwrap().nth
    }

    fn until(what: &str, holds: impl Fn() -> bool) {
        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        while !holds() {
            assert!(std::time::Instant::now() < deadline, "{what}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    const MIB: usize = 1024 * 1024;

    #[test]
    fn a_stream_tells_how_far_it_is_ahead() {
        for is_file in [true, false] {
            let plan = |url: String| if is_file { Plan::File(url) } else { Plan::Sequence(vec![url]) };
            let (long, _) = serve(data(6 * MIB), true);
            let reader = StreamReader::open(plan(long)).unwrap();
            let supply = reader.supply();
            until("the window is not filled", || supply.ahead().0 >= AHEAD as u64);
            let (ahead, has_end) = supply.ahead();
            assert!((FED..5 * MIB as u64).contains(&ahead) && !has_end, "{ahead}, {has_end}");

            let (short, _) = serve(data(MIB), true);
            let mut reader = StreamReader::open(plan(short)).unwrap();
            let supply = reader.supply();
            until("no end", || supply.ahead().1);
            assert_eq!(supply.ahead(), (MIB as u64, true));
            reader.read_to_end(&mut Vec::new()).unwrap();
            assert_eq!(supply.ahead(), (0, true));

            let (stalled, ..) = hush(Some((12 * MIB, data(4 * MIB).to_vec())));
            let mut reader = StreamReader::open(plan(stalled)).unwrap();
            let supply = reader.supply();
            until("the first 4 MiB are not there", || supply.ahead().0 == 4 * MIB as u64);
            reader.read_exact(&mut vec![0; 3 * MIB]).unwrap();
            assert_eq!(supply.ahead(), (MIB as u64, false));
            assert!(MIB as u64 <= HUNGRY);
        }
    }

    #[test]
    fn a_file_as_long_as_the_window_has_arrived() {
        // with a full window the download does not look whether that was all
        let reader = StreamReader::open(Plan::File(serve(data(AHEAD), true).0)).unwrap();
        let supply = reader.supply();
        until("no end", || supply.ahead() == (AHEAD as u64, true));
    }

    #[test]
    fn segments_together_fill_one_window() {
        let urls = (0..8).map(|_| serve(data(MIB), true).0).collect();
        let mut reader = StreamReader::open(Plan::Sequence(urls)).unwrap();
        let supply = reader.supply();
        for _ in 0..3 {
            until("the window is not filled", || supply.ahead().0 >= AHEAD as u64);
            std::thread::sleep(Duration::from_millis(50));
            let (ahead, has_end) = supply.ahead();
            assert!(ahead < 5 * MIB as u64 && !has_end, "{ahead}, {has_end}");
            reader.read_exact(&mut vec![0; MIB]).unwrap();
        }
        // one byte more: with a full window nobody looks whether the last segment is over
        reader.read_exact(&mut vec![0; MIB + 1]).unwrap();
        until("no end", || supply.ahead() == (4 * MIB as u64 - 1, true));
    }

    #[test]
    fn a_reader_that_jumps_has_nothing_ahead() {
        let (url, ..) = hush(Some((12 * MIB, data(8 * MIB).to_vec())));
        let mut reader = StreamReader::open(Plan::File(url)).unwrap();
        let supply = reader.supply();
        reader.read_exact(&mut vec![0; 6 * MIB]).unwrap();
        until("the first 8 MiB are not there", || supply.ahead().0 == 2 * MIB as u64);
        let stopper = reader.stopper();
        let jump = std::thread::spawn(move || {
            // back to what has been forgotten; the download does not hear of it while it waits for the server
            reader.seek(SeekFrom::Start(0)).unwrap();
            reader.read(&mut [0; 10]).is_err()
        });
        until("still ahead", || supply.ahead() == (0, false));
        stopper.stop();
        assert!(jump.join().unwrap());
    }

    #[test]
    fn a_stopped_reader_ends_a_read_that_has_begun() {
        use symphonia::core::io::{MediaSourceStream, ReadBytes as _};
        let (url, ..) = hush(Some((MIB, data(1000).to_vec())));
        let reader = StreamReader::open(Plan::File(url)).unwrap();
        let (supply, stopper) = (reader.supply(), reader.stopper());
        until("the first bytes are not there", || supply.ahead() == (1000, false));
        let (is_over, over) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            // as the MP4 reader takes a packet
            let packet = MediaSourceStream::new(Box::new(reader), Default::default()).read_boxed_slice_exact(5000);
            let _ = is_over.send(packet.is_err());
        });
        until("the reader does not wait", || supply.ahead() == (0, false));
        stopper.stop();
        assert_eq!(over.recv_timeout(Duration::from_secs(5)), Ok(true));
    }

    #[test]
    fn a_stopped_download_aside_hangs_up_on_a_silent_server() {
        for is_file in [true, false] {
            for answer in [None, Some((MIB, data(1000).to_vec()))] {
                let (url, asked, gone) = hush(answer);
                let reader = StreamReader::start_aside(if is_file { Plan::File(url) } else { Plan::Sequence(vec![url]) });
                asked.recv_timeout(Duration::from_secs(20)).unwrap();
                reader.stopper().stop();
                // left alone, the download would be patient for five seconds
                assert_eq!(gone.recv_timeout(Duration::from_secs(4)), Ok(()));
            }
        }
    }

    /// A file of `len` bytes whose server says that they are `said`. Behind its end it answers with 416 and `range`.
    fn misjudged(len: usize, said: usize, range: Option<String>) -> (String, Arc<AtomicUsize>) {
        answer(move |from| {
            if from < len {
                (format!("206 Partial Content\r\nContent-Length: {}\r\nContent-Range: bytes {from}-{}/{said}", len - from, len - 1), vec![7; len - from])
            } else {
                let range = range.as_ref().map(|range| format!("\r\nContent-Range: {range}")).unwrap_or_default();
                (format!("416 Range Not Satisfiable\r\nContent-Length: 0{range}"), Vec::new())
            }
        })
    }

    #[test]
    fn a_file_shorter_than_said_ends() {
        // the last one contradicts the answer it comes with
        for range in [Some("bytes */4000"), None, Some("bytes */*"), Some("4000 bytes"), Some("bytes */9000")] {
            let (url, requests) = misjudged(4000, 10_000, range.map(str::to_owned));
            let mut reader = StreamReader::open(Plan::File(url)).unwrap();
            let mut bytes = Vec::new();
            let end = reader.read_to_end(&mut bytes).map_err(|e| e.to_string());
            assert_eq!((end, requests.load(Ordering::Relaxed)), (Ok(4000), 2), "{range:?}");
            assert!(reader.supply().ahead() == (0, true) && !reader.stopper().is_lost());
        }
    }

    #[test]
    fn a_seek_behind_the_end_reads_nothing() {
        for (said, range) in [(MIB, None), (20 * MIB, None), (20 * MIB, Some(format!("bytes */{MIB}")))] {
            let (url, requests) = misjudged(MIB, said, range.clone());
            let mut reader = StreamReader::open(Plan::File(url)).unwrap();
            reader.seek(SeekFrom::Start(10 * MIB as u64)).unwrap();
            assert_eq!(reader.read(&mut [0; 10]).map_err(|e| e.to_string()), Ok(0), "{said}, {range:?}");
            reader.seek(SeekFrom::Start(0)).unwrap();
            let mut bytes = Vec::new();
            reader.read_to_end(&mut bytes).unwrap();
            assert_eq!(bytes.len(), MIB, "{said}, {range:?}");
            assert!(requests.load(Ordering::Relaxed) <= 5, "{requests:?}");
        }
    }

    #[test]
    fn an_answer_without_bytes_is_a_failure() {
        let empty = || ("206 Partial Content\r\nContent-Length: 0\r\nContent-Range: bytes 4000-9999/10000".to_owned(), Vec::new());
        let (url, requests) = answer(move |from| if from == 0 { ("206 Partial Content\r\nContent-Length: 4000\r\nContent-Range: bytes 0-3999/10000".into(), vec![7; 4000]) } else { empty() });
        let mut reader = StreamReader::open(Plan::File(url)).unwrap();
        let mut bytes = Vec::new();
        assert!(reader.read_to_end(&mut bytes).is_err());
        assert_eq!((bytes.len(), requests.load(Ordering::Relaxed)), (4000, 1 + 1 + RETRIES as usize));
        assert!(reader.stopper().is_lost());
    }

    #[test]
    fn only_failures_in_a_row_count() {
        const LEN: usize = RETRIES as usize + 2;
        let nth = AtomicUsize::new(0);
        // one byte, nothing, one byte
        let (url, _) = answer(move |from| {
            let count = (nth.fetch_add(1, Ordering::Relaxed) + 1) % 2;
            (format!("206 Partial Content\r\nContent-Length: {count}\r\nContent-Range: bytes {from}-{from}/{LEN}"), vec![7; count])
        });
        let mut reader = StreamReader::open(Plan::File(url)).unwrap();
        assert_eq!(reader.read_to_end(&mut Vec::new()).map_err(|e| e.to_string()), Ok(LEN));
    }

    #[test]
    fn a_seek_ends_the_pause_between_two_tries() {
        const FAR: usize = 10 * MIB;
        let (is_asked, asked) = std::sync::mpsc::channel();
        let (url, _) = answer(move |from| {
            let _ = is_asked.send(from);
            let body = vec![7; if from == 0 { 4000 } else { 0 }];
            (format!("206 Partial Content\r\nContent-Length: {}\r\nContent-Range: bytes {from}-{from}/{}", body.len(), 20 * MIB), body)
        });
        let mut reader = StreamReader::open(Plan::File(url)).unwrap();
        assert_eq!(asked.iter().take(4).collect::<Vec<_>>(), [0, 4000, 4000, 4000]);
        // the pause after the third failure in a row is two seconds long; it begins once the answer is there
        std::thread::sleep(Duration::from_millis(100));
        let read = std::thread::spawn(move || {
            reader.seek(SeekFrom::Start(FAR as u64)).unwrap();
            reader.read(&mut [0; 10]).is_err()
        });
        assert_eq!(asked.recv_timeout(Duration::from_secs(1)), Ok(FAR), "not at once");
        assert!(read.join().unwrap());
        assert_eq!(asked.try_iter().collect::<Vec<_>>(), [FAR; RETRIES as usize], "counted anew");
    }

    #[test]
    fn a_song_not_wanted_asks_nothing_more() {
        for is_file in [true, false] {
            let plan = |url: String| if is_file { Plan::File(url) } else { Plan::Sequence(vec![url]) };
            let (is_read, reader) = std::sync::mpsc::channel::<StreamReader>();
            let (reader, nth) = (Mutex::new(reader), AtomicUsize::new(0));
            // no answer at all, and the reader goes away during the second request
            let (url, requests) = answer(move |_| {
                if nth.fetch_add(1, Ordering::Relaxed) == 1 {
                    drop(reader.lock().unwrap().recv());
                }
                ("nonsense".into(), Vec::new())
            });
            let reader = StreamReader::start(plan(url.clone()));
            let running = Arc::downgrade(&reader.shared);
            is_read.send(reader).unwrap();
            until("the download goes on", || running.strong_count() == 0);
            assert_eq!(requests.load(Ordering::Relaxed), 2, "is a file: {is_file}");

            // gone before a request
            let shared = Arc::new(Shared::new(false));
            Stopper(shared.clone()).stop();
            runtime().unwrap().block_on(download(plan(url), shared));
            assert_eq!(requests.load(Ordering::Relaxed), 2, "is a file: {is_file}");
        }
    }

    #[test]
    fn a_reader_that_goes_ends_the_pause_between_two_tries() {
        let shared = Arc::new(Shared::new(false));
        Stopper(shared.clone()).stop();
        let began = std::time::Instant::now();
        // the last pause lasts four seconds
        assert_eq!(runtime().unwrap().block_on(shared.fail(&mut (RETRIES - 1), String::new())), Ok(()));
        assert!(began.elapsed() < Duration::from_secs(2), "{:?}", began.elapsed());
    }

    #[test]
    fn a_dead_server_ends_the_read_with_an_error() {
        assert!(StreamReader::open(Plan::File(NOBODY.into())).is_err());
    }
}
