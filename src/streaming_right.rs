//! The right to stream. TIDAL plays on one device of an account at a time: the one that told it last, over a
//! websocket, that its user has started something. The others are told there that they have lost the right.
//!
//! Only [`StreamingRight::claim`] claims it. A connection that comes back, or one opened for a song that follows
//! by itself, only listens.

use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::Sender;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{bail, Context, Result};
use base64::Engine;
use futures_util::{SinkExt, StreamExt};
use reqwest::header;
use serde_json::Value;
use tokio::sync::{mpsc, oneshot};
use tokio::time::Instant;
use tokio_tungstenite::tungstenite::protocol::{Role, WebSocketConfig};
use tokio_tungstenite::tungstenite::{Error, Message};
use tokio_tungstenite::WebSocketStream;

use crate::net::Ev;
use crate::tidal::TidalClient;

/// Of the waits between two tries: tests do not take that long.
const SECOND: Duration = Duration::from_millis(if cfg!(test) { 1 } else { 1000 });
const LONGEST_WAIT: u32 = 300;
/// Tries in a row before the next song or claim has to ask for the connection.
const TRIES: u32 = 10;
/// A connection that has held for so long starts the waits over.
const HELD: Duration = Duration::from_secs(60);
/// After a failure, claims do not try again at once either.
const CLAIM_REST: Duration = SECOND.saturating_mul(5);
const OPENING: Duration = Duration::from_secs(15);
const SENDING: Duration = Duration::from_secs(5);
/// How long a song waits for its claim to go out.
const SENT_WITHIN: Duration = Duration::from_secs(6);
/// What arrives so soon after a claim was sent before TIDAL knew of it.
const CROSSED: Duration = Duration::from_millis(if cfg!(test) { 300 } else { 1000 });
/// Its messages have a few hundred bytes.
const MAX_MESSAGE: usize = 64 * 1024;
const MAX_NAME: usize = 40;

type Socket = WebSocketStream<reqwest::Upgraded>;

enum Order {
    Claim,
    Listen,
    /// Answers once the claim is out, with whether it is.
    IsSent(oneshot::Sender<bool>),
    /// Claims for the same action of the user, over a new connection.
    Again(Claim, oneshot::Sender<bool>),
    Online(bool),
    End,
}

/// An action of the user. It is worth nothing any more once another device has taken the right.
#[derive(Clone, Copy, PartialEq)]
pub struct Claim(u64);

#[derive(Clone)]
pub struct StreamingRight {
    orders: mpsc::UnboundedSender<Order>,
    losses: Arc<AtomicU64>,
}

impl StreamingRight {
    pub fn spawn(client: TidalClient, ev: Sender<Ev>) -> Self {
        let (orders, queue) = mpsc::unbounded_channel();
        let losses = Arc::<AtomicU64>::default();
        let keeper = Keeper {
            client,
            ev,
            losses: losses.clone(),
            link: Link::Closed,
            is_wanted: false,
            is_online: true,
            is_claiming: false,
            is_claimed: false,
            waiting: Vec::new(),
            failures: 0,
            failed_at: None,
            claimed_at: None,
            has_complained: false,
            has_heard_else: false,
        };
        tokio::spawn(keeper.run(queue));
        Self { orders, losses }
    }

    /// Nobody hears it.
    #[cfg(test)]
    pub fn none() -> Self {
        Self { orders: mpsc::unbounded_channel().0, losses: Arc::default() }
    }

    /// The user has started music here.
    pub fn claim(&self) -> Claim {
        let claim = Claim(self.losses.load(Ordering::Relaxed));
        self.order(Order::Claim);
        claim
    }

    /// Music plays: hear when another device takes the right.
    pub fn listen(&self) {
        self.order(Order::Listen);
    }

    pub fn set_online(&self, is_online: bool) {
        self.order(Order::Online(is_online));
    }

    pub fn end(&self) {
        self.losses.fetch_add(1, Ordering::Relaxed);
        self.order(Order::End);
    }

    pub async fn is_sent(&self) -> bool {
        self.ask(Order::IsSent).await
    }

    pub async fn again(&self, claim: Claim) -> bool {
        self.ask(|answer| Order::Again(claim, answer)).await
    }

    fn order(&self, order: Order) {
        let _ = self.orders.send(order);
    }

    async fn ask(&self, order: impl FnOnce(oneshot::Sender<bool>) -> Order) -> bool {
        let (sender, answer) = oneshot::channel();
        self.order(order(sender));
        matches!(tokio::time::timeout(SENT_WITHIN, answer).await, Ok(Ok(true)))
    }
}

enum Link {
    Closed,
    /// Until the next try.
    Rests(Instant),
    Opens(Pin<Box<dyn Future<Output = Result<Box<Socket>>> + Send>>),
    Open { socket: Box<Socket>, since: Instant },
}

enum News {
    Rested,
    Opened(Result<Box<Socket>>),
    Said(Option<Result<Message, Error>>),
}

impl Link {
    async fn news(&mut self) -> News {
        match self {
            Self::Closed => std::future::pending().await,
            Self::Rests(until) => {
                tokio::time::sleep_until(*until).await;
                News::Rested
            }
            Self::Opens(opening) => News::Opened(opening.await),
            Self::Open { socket, .. } => News::Said(socket.next().await),
        }
    }
}

struct Keeper {
    client: TidalClient,
    ev: Sender<Ev>,
    losses: Arc<AtomicU64>,
    link: Link,
    /// Something was played since the sign-in.
    is_wanted: bool,
    is_online: bool,
    /// The claim goes out as soon as there is a connection.
    is_claiming: bool,
    /// The last claim has gone out.
    is_claimed: bool,
    waiting: Vec<oneshot::Sender<bool>>,
    failures: u32,
    failed_at: Option<Instant>,
    claimed_at: Option<Instant>,
    has_complained: bool,
    has_heard_else: bool,
}

impl Keeper {
    async fn run(mut self, mut orders: mpsc::UnboundedReceiver<Order>) {
        loop {
            tokio::select! {
                order = orders.recv() => match order {
                    Some(order) => self.obey(order).await,
                    None => return,
                },
                news = self.link.news() => self.hear(news).await,
            }
        }
    }

    async fn obey(&mut self, order: Order) {
        match order {
            Order::Claim => self.claim().await,
            Order::Listen => {
                self.is_wanted = true;
                if matches!(self.link, Link::Closed) {
                    self.open();
                }
            }
            Order::IsSent(answer) if self.is_claiming => self.waiting.push(answer),
            Order::IsSent(answer) => {
                let _ = answer.send(self.is_claimed);
            }
            Order::Again(claim, answer) => {
                if claim != Claim(self.losses.load(Ordering::Relaxed)) {
                    let _ = answer.send(false);
                    return;
                }
                log::info!("the claim to stream has not helped: claiming again over a new connection");
                self.waiting.push(answer);
                if !matches!(self.link, Link::Opens(_)) {
                    self.link = Link::Closed;
                }
                self.claim().await;
            }
            Order::Online(is_online) => {
                let is_news = std::mem::replace(&mut self.is_online, is_online) != is_online;
                if !is_online {
                    self.link = Link::Closed;
                    self.give_up_claim();
                } else if is_news && self.is_wanted && matches!(self.link, Link::Closed) {
                    self.failures = 0;
                    self.open();
                }
            }
            Order::End => {
                self.link = Link::Closed;
                self.give_up_claim();
                (self.is_wanted, self.failures, self.failed_at, self.claimed_at, self.has_complained) = (false, 0, None, None, false);
            }
        }
    }

    async fn claim(&mut self) {
        (self.is_wanted, self.is_claiming, self.is_claimed) = (true, true, false);
        match self.link {
            Link::Open { .. } => self.send_claim().await,
            Link::Opens(_) => {}
            Link::Closed | Link::Rests(_) if self.failed_at.is_some_and(|at| at.elapsed() < CLAIM_REST) => self.give_up_claim(),
            Link::Closed | Link::Rests(_) => self.open(),
        }
    }

    fn open(&mut self) {
        if !self.is_online {
            self.link = Link::Closed;
            return self.give_up_claim();
        }
        let client = self.client.clone();
        self.link = Link::Opens(Box::pin(async move { tokio::time::timeout(OPENING, connect(client)).await.context("no answer in time")? }));
    }

    async fn hear(&mut self, news: News) {
        match news {
            News::Rested => self.open(),
            News::Opened(Ok(socket)) => {
                log::info!("connected to TIDAL to hear which device plays");
                self.has_complained = false;
                self.link = Link::Open { socket, since: Instant::now() };
                if self.is_claiming {
                    self.send_claim().await;
                }
            }
            News::Opened(Err(error)) => {
                let level = if std::mem::replace(&mut self.has_complained, true) { log::Level::Debug } else { log::Level::Warn };
                log::log!(level, "TIDAL does not say which device plays, music goes on without: {}", crate::http::describe(&error));
                self.failed_at = Some(Instant::now());
                self.give_up_claim();
                self.rest(false);
            }
            News::Said(Some(Ok(Message::Text(text)))) => self.told(&text),
            News::Said(Some(Ok(Message::Close(frame)))) => {
                log::info!("TIDAL closes the connection about devices ({})", frame.map_or(0, |frame| u16::from(frame.code)));
                self.rest(false);
            }
            // tungstenite answers a ping by itself with the next read
            News::Said(Some(Ok(_))) => {}
            News::Said(Some(Err(error))) => {
                log::info!("the connection about devices broke off: {error}");
                self.rest(false);
            }
            News::Said(None) => self.rest(false),
        }
    }

    fn told(&mut self, text: &str) {
        let Ok(message) = serde_json::from_str::<Value>(text) else {
            log::debug!("a message about devices that cannot be read");
            return;
        };
        match message.get("type").and_then(Value::as_str) {
            Some("PRIVILEGED_SESSION_NOTIFICATION") => {
                let since_claim = self.claimed_at.map(|at| at.elapsed());
                if since_claim.is_some_and(|since| since < CROSSED) {
                    log::info!("a notice about another device crossed the own claim and does not count");
                    return;
                }
                log::info!("another device has taken the right to stream{}", since_claim.map_or_default(|since| format!(", {} s after it was claimed here", since.as_secs())));
                self.losses.fetch_add(1, Ordering::Relaxed);
                let device = message.pointer("/payload/clientDisplayName").and_then(Value::as_str).and_then(shown);
                let _ = self.ev.send(Ev::PlaysElsewhere { device });
            }
            Some("RECONNECT") => {
                log::info!("TIDAL asks for a new connection about devices");
                self.rest(true);
            }
            kind => {
                // it can be one that comes again and again
                let level = if std::mem::replace(&mut self.has_heard_else, true) { log::Level::Debug } else { log::Level::Info };
                log::log!(level, "TIDAL says something else about devices: {}", kind.and_then(shown).as_deref().unwrap_or("without a type"));
            }
        }
    }

    /// The connection is gone, or did not come about.
    fn rest(&mut self, is_asked: bool) {
        if matches!(self.link, Link::Open { since, .. } if since.elapsed() >= HELD) {
            self.failures = 0;
        }
        if !self.is_online || self.failures >= TRIES {
            self.link = Link::Closed;
            return;
        }
        let wait = if is_asked && self.failures == 0 { Duration::ZERO } else { SECOND * (1 << self.failures).min(LONGEST_WAIT) };
        self.failures += 1;
        self.link = Link::Rests(Instant::now() + wait);
    }

    async fn send_claim(&mut self) {
        let Link::Open { socket, .. } = &mut self.link else { return };
        // by TIDAL's clock: with this computer's, a wrong one would lose against every other device
        let action = serde_json::json!({ "type": "USER_ACTION", "payload": { "startedAt": self.client.server_ms() } });
        match tokio::time::timeout(SENDING, socket.send(Message::text(action.to_string()))).await {
            Ok(Ok(())) => {
                log::info!("claimed the right to stream (TIDAL's clock is {} s ahead)", self.client.clock_ahead() / 1000);
                self.claimed_at = Some(Instant::now());
                (self.is_claiming, self.is_claimed) = (false, true);
                self.tell_waiting(true);
            }
            _ if self.failures < 2 => {
                self.failures += 1;
                self.open();
            }
            _ => {
                self.failed_at = Some(Instant::now());
                self.give_up_claim();
                self.rest(false);
            }
        }
    }

    fn give_up_claim(&mut self) {
        self.is_claiming = false;
        self.tell_waiting(false);
    }

    fn tell_waiting(&mut self, is_sent: bool) {
        for waits in self.waiting.drain(..) {
            let _ = waits.send(is_sent);
        }
    }
}

/// The errors must not name the address.
async fn connect(mut client: TidalClient) -> Result<Box<Socket>> {
    let address = web_address(&client.right_address().await?)?;
    let mut key = [0; 16];
    getrandom::fill(&mut key).map_err(|e| anyhow::anyhow!("no random numbers: {e}"))?;
    let resp = crate::http::upgrading()?
        .get(client.address(address.as_str()))
        .header(header::CONNECTION, "Upgrade")
        .header(header::UPGRADE, "websocket")
        .header(header::SEC_WEBSOCKET_VERSION, "13")
        .header(header::SEC_WEBSOCKET_KEY, base64::engine::general_purpose::STANDARD.encode(key))
        .send()
        .await
        .map_err(reqwest::Error::without_url)?;
    if resp.status() != reqwest::StatusCode::SWITCHING_PROTOCOLS {
        bail!("HTTP {} instead of a websocket", resp.status());
    }
    let upgraded = resp.upgrade().await.map_err(reqwest::Error::without_url)?;
    let config = WebSocketConfig::default().read_buffer_size(4096).max_message_size(Some(MAX_MESSAGE)).max_frame_size(Some(MAX_MESSAGE));
    Ok(Box::new(WebSocketStream::from_raw_socket(upgraded, Role::Client, Some(config)).await))
}

/// The address of the websocket for an HTTP client, if it is an encrypted one of TIDAL.
fn web_address(address: &str) -> Result<reqwest::Url> {
    let Some(rest) = address.strip_prefix("wss://") else { bail!("the address is not one of wss") };
    let url = reqwest::Url::parse(&format!("https://{rest}")).map_err(|_| anyhow::anyhow!("the address cannot be read"))?;
    let is_tidal = url.domain().is_some_and(|host| host == "tidal.com" || host.ends_with(".tidal.com"));
    if !is_tidal || !url.username().is_empty() || url.password().is_some() {
        bail!("the address is not under tidal.com");
    }
    Ok(url)
}

/// A name from outside, fit to be shown and logged.
fn shown(name: &str) -> Option<String> {
    // among them those that turn the direction of the text around
    let is_invisible = |c: char| matches!(u32::from(c), 0xad | 0x61c | 0x200b..=0x200f | 0x2028..=0x202e | 0x2060..=0x206f | 0xfeff);
    let clean: String = name.chars().take(MAX_NAME * 4).filter(|c| !c.is_control() && !is_invisible(*c)).collect();
    let mut name: String = clean.trim().chars().take(MAX_NAME).collect();
    if clean.trim().chars().count() > MAX_NAME {
        name.push('…');
    }
    Some(name).filter(|name| !name.is_empty())
}

/// TIDAL with a second device on the account.
#[cfg(test)]
pub mod second_device {
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    use serde_json::{json, Value};
    use tokio_tungstenite::tungstenite::protocol::{Role, WebSocket};
    use tokio_tungstenite::tungstenite::{Error, Message};

    use crate::tidal::test_server::playback_info;

    pub const TICKET: &str = "a-secret-ticket";
    const REFUSED: &str = r#"{"status":401,"subStatus":4006,"userMessage":"Session does not have streaming privileges"}"#;

    pub enum Do {
        Say(Message),
        HangUp,
    }

    #[derive(Default)]
    pub struct State {
        /// Method and path of every request.
        pub requests: Vec<String>,
        pub signed: Vec<String>,
        /// `startedAt` of the claims that have come.
        pub claims: Vec<i64>,
        /// The claims that it takes until there is a stream.
        pub claims_needed: usize,
        pub is_elsewhere: bool,
        /// The websockets that are open.
        pub open: usize,
        pub pongs: usize,
        pub next: Vec<Do>,
        /// Status and body for rt/connect, else an address on tidal.com.
        pub connect: Option<(u16, String)>,
        pub date: Option<&'static str>,
    }

    #[derive(Clone)]
    pub struct Tidal {
        pub address: String,
        pub state: Arc<Mutex<State>>,
    }

    impl Tidal {
        pub fn new(state: State) -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let tidal = Self { address: format!("http://{}", listener.local_addr().unwrap()), state: Arc::new(Mutex::new(state)) };
            let server = tidal.clone();
            std::thread::spawn(move || {
                for stream in listener.incoming().flatten() {
                    let server = server.clone();
                    std::thread::spawn(move || server.answer(stream));
                }
            });
            tidal
        }

        pub fn get<T>(&self, what: impl FnOnce(&mut State) -> T) -> T {
            what(&mut self.state.lock().unwrap())
        }

        pub fn say(&self, message: impl Into<Message>) {
            self.get(|state| state.next.push(Do::Say(message.into())));
        }

        pub fn plays_on(&self, device: &Value) {
            self.get(|state| state.is_elsewhere = true);
            self.say(json!({ "type": "PRIVILEGED_SESSION_NOTIFICATION", "payload": device }).to_string());
        }

        pub fn asked(&self, path: &str) -> usize {
            self.get(|state| state.requests.iter().filter(|line| line.contains(path)).count())
        }

        #[track_caller]
        pub fn until(&self, what: &str, holds: impl Fn(&State) -> bool) {
            let began = Instant::now();
            while !self.get(|state| holds(state)) {
                assert!(began.elapsed() < Duration::from_secs(10), "never: {what}");
                std::thread::sleep(Duration::from_millis(2));
            }
        }

        fn answer(&self, mut stream: TcpStream) {
            let (mut request, mut byte) = (Vec::new(), [0u8; 1]);
            while !request.ends_with(b"\r\n\r\n") && stream.read(&mut byte).is_ok_and(|n| n == 1) {
                request.push(byte[0]);
            }
            let request = String::from_utf8_lossy(&request).into_owned();
            let line = request.lines().next().unwrap_or_default().to_string();
            if line.starts_with("GET /hang-up?") {
                return;
            }
            let signed = request.lines().filter(|line| line.to_ascii_lowercase().starts_with("authorization:")).map(|_| line.clone());
            let (status, body, date) = self.get(|state| {
                state.requests.push(line.clone());
                state.signed.extend(signed);
                let (status, body) = if line.starts_with("POST /v1/rt/connect ") {
                    state.connect.clone().unwrap_or_else(|| (200, json!({ "url": format!("wss://rt.tidal.com/socket?ticket={TICKET}") }).to_string()))
                } else if line.starts_with("GET /socket?") {
                    (101, String::new())
                } else if line.contains("/playbackinfopostpaywall") && state.is_elsewhere {
                    (401, REFUSED.into())
                } else if line.contains("/playbackinfopostpaywall") {
                    (200, playback_info("https://a.example/a.flac", "NONE"))
                } else {
                    (404, "{}".into())
                };
                (status, body, state.date.map(|date| format!("Date: {date}\r\n")).unwrap_or_default())
            });
            if status == 101 {
                assert!(request.to_ascii_lowercase().contains("\r\nsec-websocket-version: 13\r\n"), "{request}");
                write!(stream, "HTTP/1.1 101 X\r\nConnection: Upgrade\r\nUpgrade: websocket\r\n\r\n").unwrap();
                self.get(|state| state.open += 1);
                self.talk(stream);
                self.get(|state| state.open -= 1);
                return;
            }
            let _ = write!(stream, "HTTP/1.1 {status} X\r\n{date}Content-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
        }

        fn talk(&self, stream: TcpStream) {
            stream.set_read_timeout(Some(Duration::from_millis(2))).unwrap();
            let mut socket = WebSocket::from_raw_socket(stream, Role::Server, None);
            loop {
                for next in self.get(|state| std::mem::take(&mut state.next)) {
                    let Do::Say(message) = next else { return };
                    // the other side may hang up in the middle of a huge message
                    let _ = socket.send(message);
                }
                match socket.read() {
                    Ok(Message::Text(text)) => {
                        let said: Value = serde_json::from_str(&text).unwrap();
                        assert_eq!(said["type"], "USER_ACTION");
                        self.get(|state| {
                            state.claims.push(said["payload"]["startedAt"].as_i64().unwrap());
                            state.is_elsewhere &= state.claims.len() < state.claims_needed;
                        });
                    }
                    Ok(Message::Pong(_)) => self.get(|state| state.pongs += 1),
                    Err(Error::Io(error)) if matches!(error.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {}
                    Ok(_) => {}
                    Err(_) => return,
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::{channel, Receiver};

    use serde_json::json;

    use super::second_device::{Do, State, Tidal, TICKET};
    use super::*;
    use crate::tidal::test_server::client;

    struct Here {
        rt: tokio::runtime::Runtime,
        tidal: Tidal,
        right: StreamingRight,
        events: Receiver<Ev>,
    }

    impl Here {
        fn new(state: State) -> Self {
            let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(1).enable_all().build().unwrap();
            let tidal = Tidal::new(state);
            let (ev, events) = channel();
            let right = rt.block_on(async { StreamingRight::spawn(client(&tidal.address), ev) });
            Self { rt, tidal, right, events }
        }

        fn listening() -> Self {
            let here = Self::new(State::default());
            here.right.listen();
            here.tidal.until("a connection", |state| state.open == 1);
            here
        }

        fn taken_by(&self) -> Option<String> {
            match self.events.recv_timeout(Duration::from_secs(10)) {
                Ok(Ev::PlaysElsewhere { device }) => device,
                _ => panic!("no word of another device"),
            }
        }

        fn claims(&self) -> usize {
            self.tidal.get(|state| state.claims.len())
        }

        /// Whatever is under way has come by now.
        fn settle(&self) {
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    #[test]
    fn nothing_is_asked_before_music_is() {
        let here = Here::new(State::default());
        here.right.set_online(true);
        here.settle();
        assert_eq!(here.tidal.asked(""), 0);
        here.right.claim();
        here.tidal.until("the claim", |state| state.claims.len() == 1);
        assert_eq!((here.tidal.asked("POST /v1/rt/connect "), here.tidal.asked("GET /socket?")), (1, 1));
    }

    #[test]
    fn a_claim_has_the_time_of_the_server() {
        // for this clock, hours or years away
        let here = Here::new(State { date: Some("Sat, 01 Jan 2000 00:00:00 GMT"), ..State::default() });
        here.right.claim();
        here.tidal.until("the claim", |state| state.claims.len() == 1);
        let late = here.tidal.get(|state| state.claims[0]) - 946_684_800_000;
        assert!((0..10_000).contains(&late), "{late} ms");
    }

    #[test]
    fn another_device_is_told_of_and_nothing_is_claimed_back() {
        let here = Here::listening();
        let long = "x".repeat(500);
        for (device, name) in [
            (json!({ "clientDisplayName": "Paul's phone" }), Some("Paul's phone".to_string())),
            (json!({ "clientDisplayName": " a\u{202e}b\n\u{0}\u{200b}c " }), Some("abc".into())),
            (json!({ "clientDisplayName": long }), Some(format!("{}…", "x".repeat(40)))),
            (json!({ "clientDisplayName": "\u{7}\n " }), None),
            (json!({ "clientDisplayName": 7 }), None),
            (json!({}), None),
            (json!(null), None),
        ] {
            here.tidal.plays_on(&device);
            assert_eq!(here.taken_by(), name, "{device}");
        }
        here.settle();
        assert_eq!((here.claims(), here.tidal.asked("GET /socket?")), (0, 1));
    }

    #[test]
    fn a_notice_from_before_the_claim_does_not_count() {
        let here = Here::new(State::default());
        here.right.claim();
        here.tidal.until("the claim", |state| state.claims.len() == 1);
        here.tidal.plays_on(&json!({ "clientDisplayName": "before" }));
        std::thread::sleep(CROSSED + Duration::from_millis(50));
        here.tidal.plays_on(&json!({ "clientDisplayName": "after" }));
        assert_eq!(here.taken_by().as_deref(), Some("after"));
    }

    #[test]
    fn a_connection_that_ends_comes_back_without_a_claim() {
        type End = (&'static str, fn() -> Do);
        let ends: [End; 4] = [
            ("dropped", || Do::HangUp),
            ("closed", || Do::Say(Message::Close(None))),
            ("asked to reconnect", || Do::Say(Message::text(r#"{"type":"RECONNECT"}"#))),
            ("a huge message", || Do::Say(Message::text(" ".repeat(MAX_MESSAGE + 1)))),
        ];
        let here = Here::new(State::default());
        here.right.claim();
        here.tidal.until("the claim", |state| state.claims.len() == 1);
        for (n, (case, end)) in ends.into_iter().enumerate() {
            here.tidal.get(|state| state.next.push(end()));
            here.tidal.until(case, |state| state.requests.iter().filter(|line| line.starts_with("GET /socket?")).count() == n + 2 && state.open == 1);
        }
        here.settle();
        assert_eq!(here.claims(), 1);
        assert!(here.events.try_recv().is_err());
        here.tidal.plays_on(&json!({ "clientDisplayName": "phone" }));
    }

    #[test]
    fn what_cannot_be_read_is_ignored() {
        let here = Here::listening();
        for text in ["", "{", "[]", "null", r#"{"type":7}"#, r#"{"type":"SOMETHING_ELSE"}"#, r#"{"payload":{}}"#] {
            here.tidal.say(text);
        }
        here.tidal.say(vec![0u8, 255, 7]);
        here.tidal.say(Message::Ping(vec![1].into()));
        here.tidal.until("an answer to the ping", |state| state.pongs == 1);
        here.tidal.plays_on(&json!({ "clientDisplayName": "phone" }));
        assert_eq!(here.taken_by().as_deref(), Some("phone"));
        assert_eq!(here.tidal.asked("GET /socket?"), 1);
    }

    #[test]
    fn a_refusal_is_not_repeated_without_end() {
        let foreign = |url: &str| (200, json!({ "url": url }).to_string());
        for connect in [(403, "{}".into()), (200, "<html>".into()), foreign("wss://rt.example/socket?x"), foreign("ws://rt.tidal.com/socket?x")] {
            let here = Here::new(State { connect: Some(connect.clone()), ..State::default() });
            here.right.claim();
            assert!(!here.rt.block_on(here.right.is_sent()), "{connect:?}");
            let tries = TRIES as usize + 1;
            here.tidal.until("the last try", |state| state.requests.len() == tries);
            std::thread::sleep(SECOND * LONGEST_WAIT * 2);
            assert_eq!((here.tidal.asked(""), here.tidal.asked("/socket")), (tries, 0), "{connect:?}");
            // the next song asks once more
            here.right.listen();
            here.tidal.until("another try", |state| state.requests.len() == tries + 1);
            here.settle();
            assert_eq!(here.tidal.asked(""), tries + 1);
        }
    }

    #[test]
    fn the_connection_ends_with_the_sign_in_and_the_network() {
        let here = Here::listening();
        here.right.set_online(false);
        here.tidal.until("no connection offline", |state| state.open == 0);
        here.right.listen();
        here.right.claim();
        assert!(!here.rt.block_on(here.right.is_sent()));
        assert_eq!(here.tidal.asked("GET /socket?"), 1);
        here.right.set_online(true);
        here.tidal.until("a connection online", |state| state.open == 1);
        here.right.end();
        here.tidal.until("no connection without a sign-in", |state| state.open == 0);
        here.right.set_online(false);
        here.right.set_online(true);
        here.settle();
        assert_eq!((here.tidal.asked("GET /socket?"), here.claims()), (2, 0));
    }

    #[test]
    fn a_claim_that_has_been_overtaken_is_not_repeated() {
        let here = Here::listening();
        let old = here.right.claim();
        assert!(here.rt.block_on(here.right.is_sent()));
        std::thread::sleep(CROSSED);
        here.tidal.plays_on(&json!({}));
        here.taken_by();
        assert!(!here.rt.block_on(here.right.again(old)));
        here.settle();
        assert_eq!(here.claims(), 1);
        let new = here.right.claim();
        assert!(here.rt.block_on(here.right.again(new)));
        here.tidal.until("both claims", |state| state.claims.len() == 3);
        assert_eq!(here.tidal.asked("GET /socket?"), 2);
    }

    #[test]
    fn the_token_goes_to_the_api_only_and_no_error_tells_the_address() {
        let here = Here::listening();
        assert_eq!(here.tidal.get(|state| state.signed.clone()), ["POST /v1/rt/connect HTTP/1.1"]);
        assert!(here.tidal.get(|state| state.requests.iter().all(|line| !line.contains("old"))));
        for (url, status) in [("wss://rt.example/socket?ticket=", 200), ("wss://rt.tidal.com/nothing?ticket=", 200), ("wss://rt.tidal.com/hang-up?ticket=", 200), ("wss://[/socket?ticket=", 200), ("wss://rt.tidal.com/?ticket=", 500)] {
            here.tidal.get(|state| state.connect = Some((status, json!({ "url": format!("{url}{TICKET}") }).to_string())));
            let error = here.rt.block_on(connect(client(&here.tidal.address))).expect_err(url);
            let texts = [format!("{error:#}"), format!("{error:?}"), crate::http::describe(&error)];
            assert!(texts.iter().all(|text| !text.contains(TICKET) && !text.contains("old")), "{texts:?}");
        }
    }

    #[test]
    fn only_encrypted_addresses_of_tidal_are_taken() {
        for address in ["wss://rt.tidal.com/a?b=c", "wss://tidal.com", "wss://a.b.tidal.com:8443/", "wss://RT.TIDAL.COM/"] {
            assert!(web_address(address).is_ok_and(|url| url.scheme() == "https"), "{address}");
        }
        for address in [
            "ws://rt.tidal.com/",
            "https://rt.tidal.com/",
            "wss://nottidal.com/",
            "wss://tidal.com.example/",
            "wss://rt.tidal.com@example.com/",
            "wss://user@rt.tidal.com/",
            "wss://:secret@rt.tidal.com/",
            "wss://example.com/?.tidal.com",
            "wss://example.com#.tidal.com",
            "wss://example.com\\.tidal.com/",
            "wss://127.0.0.1/",
            "wss://[::1]/",
            "wss://",
            "",
        ] {
            assert!(web_address(address).is_err(), "{address}");
        }
    }
}
