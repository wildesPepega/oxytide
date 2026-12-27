use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};
use reqwest::header::{HeaderMap, RETRY_AFTER, USER_AGENT};
use reqwest::{Response, StatusCode};

use super::Record;

const ADDRESS: &str = "https://lrclib.net";
const AGENT: &str = concat!("Oxytide v", env!("CARGO_PKG_VERSION"), " (https://github.com/wildesPepega/oxytide)");

const WITHOUT_RETRY_AFTER: Duration = Duration::from_secs(60);
const LONGEST_RETRY_AFTER: Duration = Duration::from_secs(60 * 60);
const REFUSED: Duration = Duration::from_secs(15 * 60);
const REST_OF_THE_RUN: Duration = Duration::from_secs(365 * 24 * 60 * 60);

#[derive(Clone, Debug, PartialEq)]
pub struct Ask {
    pub title: String,
    pub artist: String,
    pub album: Option<String>,
    pub seconds: u32,
}

pub enum Answer {
    Found(Box<Record>),
    Missing,
    /// Nobody is to be asked for this long.
    Wait(Duration),
    /// This song can be tried again later.
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Pace {
    timeout: Duration,
    /// Between the starts of two requests.
    gap: Duration,
}

const PACE: Pace = Pace { timeout: Duration::from_secs(15), gap: Duration::from_millis(500) };

pub struct Client {
    http: reqwest::Client,
    address: String,
    pace: Pace,
    last_start: Option<Instant>,
    quiet_until: Option<Instant>,
    was_refused: bool,
    /// How far a test is ahead of the real time.
    #[cfg(test)]
    clock: Duration,
}

impl Client {
    pub fn new() -> Result<Self> {
        Self::with(ADDRESS, PACE)
    }

    #[cfg(test)]
    pub fn at(base: &str) -> Self {
        Self::with(base, Pace { gap: Duration::ZERO, ..PACE }).unwrap()
    }

    fn with(address: &str, pace: Pace) -> Result<Self> {
        Ok(Self {
            http: crate::http::single_host(pace.timeout).build().context("building HTTP client")?,
            address: address.to_string(),
            pace,
            last_start: None,
            quiet_until: None,
            was_refused: false,
            #[cfg(test)]
            clock: Duration::ZERO,
        })
    }

    #[cfg(not(test))]
    fn now(&self) -> Instant {
        Instant::now()
    }

    #[cfg(test)]
    fn now(&self) -> Instant {
        Instant::now() + self.clock
    }

    pub async fn get(&mut self, ask: &Ask) -> Answer {
        let rest = time_until(self.quiet_until, self.now());
        if !rest.is_zero() {
            return Answer::Wait(rest);
        }
        self.ask(ask).await.unwrap_or_else(|error| {
            log::warn!("LRCLIB: {}", crate::http::describe(&error));
            Answer::Failed
        })
    }

    async fn ask(&mut self, ask: &Ask) -> Result<Answer> {
        let mut resp = self.request(ask, ask.album.as_deref()).await?;
        if resp.status() == StatusCode::NOT_FOUND && ask.album.is_some() {
            resp = self.request(ask, None).await?;
        }
        let status = resp.status();
        let wait = match status.as_u16() {
            200 => return read(&crate::http::body(resp, super::BODY).await?),
            400 | 404 => return Ok(Answer::Missing),
            429 | 503 => retry_after(resp.headers()),
            401..=499 if self.was_refused => REST_OF_THE_RUN,
            401..=499 => {
                self.was_refused = true;
                REFUSED
            }
            _ => bail!("it answered with {status}"),
        };
        log::warn!("LRCLIB: it answered with {status}, nobody asks it for {} s", wait.as_secs());
        self.quiet_until = Some(self.now() + wait);
        Ok(Answer::Wait(wait))
    }

    async fn request(&mut self, ask: &Ask, album: Option<&str>) -> Result<Response> {
        tokio::time::sleep(self.pause()).await;
        self.last_start = Some(self.now());
        let request = self
            .http
            .get(format!("{}/api/get", self.address))
            .header(USER_AGENT, AGENT)
            .query(&[("track_name", &ask.title), ("artist_name", &ask.artist)])
            .query(&[("duration", ask.seconds)])
            .query(&album.map(|album| [("album_name", album)]));
        // the address holds title and artist
        request.send().await.map_err(|error| error.without_url().into())
    }

    fn pause(&self) -> Duration {
        time_until(self.last_start.map(|start| start + self.pace.gap), self.now())
    }
}

fn time_until(at: Option<Instant>, now: Instant) -> Duration {
    at.map_or(Duration::ZERO, |at| at.saturating_duration_since(now))
}

fn read(body: &[u8]) -> Result<Answer> {
    if let Some(record) = super::read(body) {
        return Ok(Answer::Found(Box::new(record)));
    }
    serde_json::from_slice::<serde_json::Value>(body).context("the answer is no JSON")?;
    Ok(Answer::Missing)
}

fn retry_after(headers: &HeaderMap) -> Duration {
    let seconds = headers.get(RETRY_AFTER).and_then(|value| value.to_str().ok()).filter(|text| !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit()));
    let Some(seconds) = seconds else { return WITHOUT_RETRY_AFTER };
    let seconds: u64 = seconds.parse().unwrap_or(u64::MAX);
    Duration::from_secs(seconds.saturating_add(1)).min(LONGEST_RETRY_AFTER)
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};

    use super::super::tests::EXAMPLE;
    use super::*;

    const MINUTE: Duration = Duration::from_secs(60);
    const HOUR: Duration = Duration::from_secs(60 * 60);
    const YEAR: Duration = Duration::from_secs(365 * 24 * 60 * 60);

    struct Request {
        line: String,
        /// Names in small letters, sorted.
        headers: Vec<(String, String)>,
        at: Instant,
    }

    type Seen = Arc<Mutex<Vec<Request>>>;

    /// `answer` writes what the request with this number gets.
    fn serve_with(answer: impl Fn(usize, &mut TcpStream) + Send + Sync + 'static) -> (String, Seen) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let (seen, answer) = (Seen::default(), Arc::new(answer));
        let requests = seen.clone();
        std::thread::spawn(move || {
            for mut stream in listener.incoming().flatten() {
                let (requests, answer) = (requests.clone(), answer.clone());
                std::thread::spawn(move || {
                    let at = Instant::now();
                    let (mut head, mut byte) = (Vec::new(), [0]);
                    while !head.ends_with(b"\r\n\r\n") && stream.read(&mut byte).is_ok_and(|n| n == 1) {
                        head.push(byte[0]);
                    }
                    let head = String::from_utf8(head).unwrap();
                    let mut lines = head.trim_end().lines().map(str::to_string);
                    let line = lines.next().unwrap_or_default();
                    let mut headers: Vec<_> = lines.filter_map(|line| line.split_once(": ").map(|(name, value)| (name.to_ascii_lowercase(), value.to_string()))).collect();
                    headers.sort();
                    let number = {
                        let mut requests = requests.lock().unwrap();
                        requests.push(Request { line, headers, at });
                        requests.len() - 1
                    };
                    answer(number, &mut stream);
                });
            }
        });
        (address, seen)
    }

    /// The answers in turn; the last one stays.
    fn serve(answers: Vec<Vec<u8>>) -> (String, Seen) {
        serve_with(move |number, stream| {
            let _ = stream.write_all(answers.get(number).unwrap_or_else(|| answers.last().unwrap()));
        })
    }

    /// `headers`: each ends with a line break.
    fn reply(status: u16, headers: &str, body: &str) -> Vec<u8> {
        format!("HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n{headers}\r\n{body}", body.len()).into_bytes()
    }

    fn unmeasured(body: &str) -> Vec<u8> {
        format!("HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n{body}").into_bytes()
    }

    fn padded(size: usize) -> String {
        EXAMPLE.to_string() + &" ".repeat(size - EXAMPLE.len())
    }

    fn song() -> Ask {
        Ask { title: "Paper Boats".into(), artist: "Nobody".into(), album: Some("Examples".into()), seconds: 181 }
    }

    fn single() -> Ask {
        Ask { album: None, ..song() }
    }

    fn run<T>(future: impl std::future::Future<Output = T>) -> T {
        let limited = async { tokio::time::timeout(Duration::from_secs(10), future).await.expect("it hangs") };
        tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(limited)
    }

    fn get(client: &mut Client, ask: &Ask) -> Answer {
        run(client.get(ask))
    }

    fn count(seen: &Seen) -> usize {
        seen.lock().unwrap().len()
    }

    #[track_caller]
    fn assert_waits(answer: Answer, time: Duration) {
        let Answer::Wait(wait) = answer else { panic!("no wait") };
        assert_eq!(wait, time);
    }

    #[test]
    fn title_artist_album_and_length_leave_the_machine_and_nothing_else() {
        let (address, seen) = serve(vec![reply(404, "Set-Cookie: a=b\r\n", "{}"), reply(200, "", EXAMPLE)]);
        let ask = Ask { title: "Möwen & a+b #1".into(), artist: "Hall & Öl".into(), album: Some("50% = ?".into()), seconds: 181 };
        assert!(matches!(get(&mut Client::at(&address), &ask), Answer::Found(_)));

        let seen = seen.lock().unwrap();
        let lines: Vec<&str> = seen.iter().map(|request| request.line.as_str()).collect();
        let song = "GET /api/get?track_name=M%C3%B6wen+%26+a%2Bb+%231&artist_name=Hall+%26+%C3%96l&duration=181";
        assert_eq!(lines, [format!("{song}&album_name=50%25+%3D+%3F HTTP/1.1"), format!("{song} HTTP/1.1")]);
        let agent = concat!("Oxytide v", env!("CARGO_PKG_VERSION"), " (https://github.com/wildesPepega/oxytide)");
        let headers = [("accept", "*/*"), ("host", address.trim_start_matches("http://")), ("user-agent", agent)];
        for request in seen.iter() {
            assert_eq!(request.headers, headers.map(|(name, value)| (name.to_string(), value.to_string())));
        }
    }

    #[test]
    fn a_found_song_has_its_words() {
        let (address, seen) = serve(vec![reply(200, "", EXAMPLE)]);
        let Answer::Found(record) = get(&mut Client::at(&address), &song()) else { panic!("not found") };
        assert_eq!(record.words.expect("words").starts, [12.5, 13.01, 13.64]);
        assert_eq!(count(&seen), 1);
    }

    #[test]
    fn a_song_is_missing_when_nothing_fits_it_or_there_is_nothing_to_show() {
        let (not_found, bad, empty) = (reply(404, "", "{}"), reply(400, "", "{}"), reply(200, "", r#"{"instrumental": true}"#));
        for (answers, ask, requests) in [
            (vec![not_found.clone()], song(), 2),
            (vec![not_found.clone()], single(), 1),
            (vec![bad.clone()], song(), 1),
            (vec![not_found, bad], song(), 2),
            (vec![empty], song(), 1),
        ] {
            let (address, seen) = serve(answers);
            assert!(matches!(get(&mut Client::at(&address), &ask), Answer::Missing));
            assert_eq!(count(&seen), requests);
        }
    }

    #[test]
    fn two_requests_do_not_start_right_after_each_other() {
        let gap = Duration::from_millis(200);
        let (address, seen) = serve(vec![reply(404, "", "{}"), reply(200, "", EXAMPLE)]);
        let mut client = Client::with(&address, Pace { gap, ..PACE }).unwrap();
        let began = Instant::now();
        get(&mut client, &song());
        get(&mut client, &single());
        let seen = seen.lock().unwrap();
        assert!(seen[1].at >= began + gap && seen[2].at >= began + 2 * gap);
    }

    #[test]
    fn a_request_that_is_given_up_counts_too() {
        let gap = Duration::from_millis(200);
        let (address, seen) = serve_with(|number, stream| {
            let _ = if number == 0 { stream.read(&mut [0]).map(drop) } else { stream.write_all(&reply(404, "", "{}")) };
        });
        let mut client = Client::with(&address, Pace { gap, ..PACE }).unwrap();
        let (began, song) = (Instant::now(), single());
        run(async {
            let given_up = async {
                while count(&seen) == 0 {
                    tokio::time::sleep(Duration::from_millis(1)).await;
                }
            };
            tokio::select! {
                _ = client.get(&song) => panic!("it was answered"),
                () = given_up => {}
            }
        });
        assert!(matches!(get(&mut client, &song), Answer::Missing));
        assert!(seen.lock().unwrap()[1].at >= began + gap);
    }

    #[test]
    fn it_asks_lrclib_with_these_limits() {
        let mut client = Client::new().unwrap();
        assert_eq!(client.address, "https://lrclib.net");
        assert_eq!(client.pace, Pace { timeout: Duration::from_secs(15), gap: Duration::from_millis(500) });
        assert_eq!(client.pause(), Duration::ZERO);
        client.last_start = Some(client.now());
        client.clock += Duration::from_millis(500);
        assert_eq!(client.pause(), Duration::ZERO);
    }

    #[test]
    fn nobody_is_asked_while_a_wait_runs() {
        let (address, seen) = serve(vec![reply(429, "Retry-After: 7\r\n", ""), reply(200, "", EXAMPLE)]);
        let mut client = Client::at(&address);
        assert_waits(get(&mut client, &song()), Duration::from_secs(8));
        client.clock += Duration::from_secs(5);
        let Answer::Wait(rest) = get(&mut client, &single()) else { panic!("it asked") };
        assert!(rest <= Duration::from_secs(3) && rest > Duration::from_secs(1), "{rest:?}");
        assert_eq!(count(&seen), 1);
        client.clock += Duration::from_secs(3);
        assert!(matches!(get(&mut client, &song()), Answer::Found(_)));
    }

    #[test]
    fn a_wait_is_as_long_as_the_server_says_within_an_hour() {
        for (header, seconds) in [
            ("", 60),
            ("Retry-After: \r\n", 60),
            ("Retry-After: -1\r\n", 60),
            ("Retry-After: +1\r\n", 60),
            ("Retry-After: 1.5\r\n", 60),
            ("Retry-After: 1e9\r\n", 60),
            ("Retry-After: Sun, 27 Dec 2026 12:00:00 GMT\r\n", 60),
            ("Retry-After: 0\r\n", 1),
            ("Retry-After: 3598\r\n", 3599),
            ("Retry-After: 3600\r\n", 3600),
            ("Retry-After: 1000000000\r\n", 3600),
            ("Retry-After: 99999999999999999999999\r\n", 3600),
        ] {
            for status in [429, 503] {
                let (address, _) = serve(vec![reply(status, header, "")]);
                assert_waits(get(&mut Client::at(&address), &song()), Duration::from_secs(seconds));
            }
        }
    }

    #[test]
    fn a_second_refusal_ends_it_for_this_run() {
        for status in [401, 403, 410, 451] {
            let (address, seen) = serve(vec![reply(status, "", ""), reply(200, "", EXAMPLE), reply(status, "", "")]);
            let mut client = Client::at(&address);
            assert_waits(get(&mut client, &song()), 15 * MINUTE);
            client.clock += 15 * MINUTE;
            assert!(matches!(get(&mut client, &song()), Answer::Found(_)));
            assert_waits(get(&mut client, &song()), YEAR);
            client.clock += 24 * HOUR;
            assert!(matches!(get(&mut client, &song()), Answer::Wait(_)));
            assert_eq!(count(&seen), 3);
        }
    }

    /// Says nothing of the song, because the log gets the reason.
    #[track_caller]
    fn assert_fails((address, seen): (String, Seen), pace: Pace) {
        let ask = Ask { title: "Geheim".into(), artist: "Niemand".into(), album: Some("Verborgen".into()), seconds: 181 };
        let mut client = Client::with(&address, pace).unwrap();
        assert!(matches!(get(&mut client, &ask), Answer::Failed));
        let error = run(client.ask(&ask)).err().expect("a reason");
        assert_eq!(count(&seen), 2);
        for told in [format!("{error:#}"), format!("{error:?}")] {
            assert!(!["Geheim", "Niemand", "Verborgen"].iter().any(|word| told.contains(word)), "{told}");
        }
    }

    #[test]
    fn a_broken_answer_fails() {
        let pace = Client::at("").pace;
        for answer in [
            reply(500, "", EXAMPLE),
            reply(502, "", ""),
            reply(204, "", ""),
            Vec::new(),
            b"HTTP/1.1 200 OK\r\nContent-Length: 900\r\n\r\n{".to_vec(),
            reply(200, "", ""),
            reply(200, "", "<html>"),
            reply(200, "", &EXAMPLE[..EXAMPLE.len() - 1]),
            reply(200, "", &padded(2 * 1024 * 1024)),
            unmeasured(&padded(2 * 1024 * 1024)),
        ] {
            assert_fails(serve(vec![answer]), pace);
        }
    }

    #[test]
    fn a_server_that_cannot_be_reached_fails() {
        // does not listen, and keeps the port from the servers of other tests
        let closed = tokio::net::TcpSocket::new_v4().unwrap();
        closed.bind("127.0.0.1:0".parse().unwrap()).unwrap();
        let closed = &closed.local_addr().unwrap();
        assert!(matches!(get(&mut Client::at(&format!("http://{closed}")), &song()), Answer::Failed));
    }

    #[test]
    fn the_largest_answer_is_one_mebibyte() {
        for (size, is_found) in [(1024 * 1024, true), (1024 * 1024 + 1, false)] {
            for answer in [reply(200, "", &padded(size)), unmeasured(&padded(size))] {
                let (address, _) = serve(vec![answer]);
                assert_eq!(matches!(get(&mut Client::at(&address), &song()), Answer::Found(_)), is_found, "{size}");
            }
        }
    }

    #[test]
    fn an_answer_that_takes_too_long_fails() {
        let silent = serve_with(|_, stream| {
            let _ = stream.read(&mut [0]);
        });
        let endless = serve_with(|_, stream| {
            let _ = stream.write_all(&unmeasured(""));
            while stream.write_all(b" ").is_ok() {
                std::thread::sleep(Duration::from_millis(10));
            }
        });
        for server in [silent, endless] {
            assert_fails(server, Pace { timeout: Duration::from_millis(200), gap: Duration::ZERO });
        }
    }

    /// Speaks HTTP/2 without TLS, answers every request with `refusal`, which gets its stream, and counts them.
    fn refuse_http2(refusal: impl Fn([u8; 4]) -> Vec<u8> + Send + 'static) -> (String, Arc<AtomicUsize>) {
        const SETTINGS: [u8; 9] = [0, 0, 0, 4, 0, 0, 0, 0, 0];
        const HEADERS: u8 = 1;
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let count = Arc::new(AtomicUsize::new(0));
        let requests = count.clone();
        std::thread::spawn(move || {
            for mut stream in listener.incoming().flatten() {
                let mut preface = [0; 24];
                let _ = stream.read_exact(&mut preface).and_then(|()| stream.write_all(&SETTINGS));
                let mut head = [0; 9];
                while stream.read_exact(&mut head).is_ok() {
                    let [a, b, c, kind, _, id @ ..] = head;
                    let _ = stream.read_exact(&mut vec![0; u32::from_be_bytes([0, a, b, c]) as usize]);
                    if kind == HEADERS {
                        requests.fetch_add(1, Ordering::Relaxed);
                        let _ = stream.write_all(&refusal(id));
                    }
                }
            }
        });
        (address, count)
    }

    #[test]
    fn a_refused_request_is_not_repeated() {
        let refused_stream = |id: [u8; 4]| [&[0, 0, 4, 3, 0], &id[..], &[0, 0, 0, 7]].concat();
        let graceful_goaway = |_: [u8; 4]| [&[0, 0, 8, 7, 0][..], &[0; 12]].concat();
        let requests = [refuse_http2(refused_stream), refuse_http2(graceful_goaway)].map(|(address, requests)| {
            let mut client = Client::at(&address);
            client.http = crate::http::single_host(PACE.timeout).http2_prior_knowledge().build().unwrap();
            assert!(matches!(get(&mut client, &single()), Answer::Failed));
            requests.load(Ordering::Relaxed)
        });
        assert_eq!(requests, [1, 1]);
    }

    #[test]
    fn no_redirect_is_followed() {
        for status in [301, 302, 303, 307, 308] {
            let (elsewhere, seen_elsewhere) = serve(vec![reply(200, "", EXAMPLE)]);
            for target in [format!("{elsewhere}/api/get?track_name=Geheim"), "/other".to_string()] {
                let (address, seen) = serve(vec![reply(status, &format!("Location: {target}\r\n"), ""), reply(200, "", EXAMPLE)]);
                assert!(matches!(get(&mut Client::at(&address), &song()), Answer::Failed));
                assert_eq!((count(&seen), count(&seen_elsewhere)), (1, 0), "{status}");
            }
        }
    }
}
