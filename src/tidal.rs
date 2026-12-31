//! TIDAL API client.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicI64, AtomicUsize, Ordering};
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use anyhow::{anyhow, Context, Result};
use base64::Engine;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::model::{
    Album, Artist, CreditGroup, Entry, ItemId, LikedStamp, Lyrics, Playlist, PlaylistCreator, PutBack, Saved, SavedKind, SearchResults, Song, StreamInfo, Track,
};
use crate::own_changes::OwnChanges;

const AUTH_URL: &str = "https://auth.tidal.com/v1/oauth2";
const API_URL: &str = "https://api.tidal.com/v1";
const OPENAPI_URL: &str = "https://openapi.tidal.com/v2";
const API_V2_URL: &str = "https://api.tidal.com/v2";
const CLIENT_VERSION: &str = "2026.9.15";

const PLAYBACKINFO_SUB_STATUS_RANGE: std::ops::RangeInclusive<u64> = 4000..=4999;
/// "Session does not have streaming privileges"
const NO_STREAMING_PRIVILEGES: u64 = 4006;

/// Device-code client credentials (decoded from SONE's embedded config).
pub const CLIENT_ID: &str = "fX2JxdmntZWK0ixT";
pub const CLIENT_SECRET: &str = "1Nn9AfDAjxrgJFJbKNWLeAyKGVGmINuXPPLHVXAvxAg=";

pub fn local_ms() -> i64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    i64::try_from(since.as_millis()).unwrap_or(0)
}

/// Centre-crop to a square, at most 1280 px, as JPEG.
fn square_jpeg(bytes: &[u8]) -> Result<Vec<u8>> {
    let img = image::load_from_memory(bytes).context("This file is not a readable image")?;
    let side = img.width().min(img.height());
    let mut square = img.crop_imm((img.width() - side) / 2, (img.height() - side) / 2, side, side);
    if side > 1280 {
        square = square.resize(1280, 1280, image::imageops::FilterType::Lanczos3);
    }
    let mut out = std::io::Cursor::new(Vec::new());
    square
        .to_rgb8()
        .write_with_encoder(image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 90))
        .context("encoding the cover")?;
    Ok(out.into_inner())
}

fn sub_status(body: &str) -> Option<u64> {
    serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|v| v.get("subStatus").cloned())
        .and_then(|s| match s.as_u64() {
            Some(n) => Some(n),
            None => s
                .as_f64()
                .filter(|f| f.is_finite() && f.fract() == 0.0 && *f >= 0.0)
                .map(|f| f as u64),
        })
}

fn is_playbackinfo_sub_status(body: &str) -> bool {
    sub_status(body).is_some_and(|s| PLAYBACKINFO_SUB_STATUS_RANGE.contains(&s))
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Tokens {
    #[serde(default)]
    pub access_token: String,
    #[serde(default)]
    pub refresh_token: String,
    #[serde(default)]
    pub expires_in: u64,
    #[serde(default)]
    pub token_type: String,
    #[serde(default)]
    pub user_id: Option<u64>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceAuth {
    pub device_code: String,
    pub user_code: String,
    pub verification_uri: String,
    #[serde(default)]
    pub verification_uri_complete: Option<String>,
    pub expires_in: u64,
    pub interval: u64,
}

impl DeviceAuth {
    fn parse(body: &str) -> Result<Self> {
        let mut device: Self = serde_json::from_str(body).context("parsing device_authorization")?;
        // TIDAL leaves out the scheme ("link.tidal.com/ABCDE")
        for uri in std::iter::once(&mut device.verification_uri).chain(&mut device.verification_uri_complete) {
            if !uri.contains("://") {
                uri.insert_str(0, "https://");
            }
        }
        Ok(device)
    }
}

pub enum Poll {
    Pending,
    SlowDown,
    Done(Box<Tokens>),
}

/// Qualities from best to smallest.
const QUALITIES: [&str; 4] = ["HI_RES_LOSSLESS", "LOSSLESS", "HIGH", "LOW"];

/// The sign-in could not be renewed (it was revoked or has run out): the user has to sign in again.
#[derive(Debug, thiserror::Error)]
#[error("Your TIDAL session has expired. Please sign in again.")]
pub struct SessionExpired;

/// Is `error` (or anything it was caused by) an expired session?
pub fn is_session_expired(error: &anyhow::Error) -> bool {
    error.chain().any(<dyn std::error::Error + 'static>::is::<SessionExpired>)
}

/// TIDAL refused a request with this status (403 or 429), whatever was asked for.
#[derive(Debug, thiserror::Error)]
#[error("refused by TIDAL")]
pub struct Refused(pub u16);

/// TIDAL answered a read with 404. The status, because a message holds the address and with it the id.
#[derive(Debug, thiserror::Error)]
#[error("not found at TIDAL")]
struct Missing;

fn is_missing(error: &anyhow::Error) -> bool {
    error.chain().any(<dyn std::error::Error + 'static>::is::<Missing>)
}

fn failed(status: reqwest::StatusCode, message: String) -> anyhow::Error {
    match status.as_u16() {
        refused @ (403 | 429) => anyhow::Error::new(Refused(refused)).context(message),
        _ => anyhow!(message),
    }
}

pub fn refusal(error: &anyhow::Error) -> Option<u16> {
    error.chain().find_map(|e| e.downcast_ref::<Refused>()).map(|refused| refused.0)
}

/// TIDAL answered a change with this status, one that says it has made none of it.
#[derive(Debug, thiserror::Error)]
#[error("TIDAL does not make this change")]
struct Declined(u16);

/// TIDAL also answers 400 if an entry that the change names is gone.
fn is_invalid(error: &anyhow::Error) -> bool {
    error.downcast_ref::<Declined>().is_some_and(|declined| declined.0 == 400)
}

/// Whether it is certain that nothing came of the request that ended with this error.
fn is_unmade(error: &anyhow::Error) -> bool {
    // (the last two: the sign-in had run out, and was not renewed)
    error.is::<Declined>() || error.is::<ChangedElsewhere>() || error.is::<Nameless>() || is_session_expired(error) || refusal(error).is_some()
}

#[derive(Debug, thiserror::Error)]
#[error("The playlist was changed elsewhere")]
struct ChangedElsewhere;

/// An entry has no id: its list is from the cache of an older version.
#[derive(Debug, thiserror::Error)]
#[error("The playlist is still loading, try again in a moment")]
struct Nameless;

/// Another device of the account plays now (see `streaming_right`), whatever song was asked for.
#[derive(Debug, thiserror::Error)]
#[error("TIDAL is playing on another device")]
pub struct PlaysElsewhere;

pub fn plays_elsewhere(error: &anyhow::Error) -> bool {
    error.chain().any(<dyn std::error::Error + 'static>::is::<PlaysElsewhere>)
}

/// The tokens, shared by every copy of the client (a refresh by one is seen by all).
#[derive(Default)]
struct Auth {
    access: String,
    refresh: String,
    /// rt/connect refused a token that was new: it gets no more of them until the next sign-in.
    is_right_refused: bool,
    /// Counts the sign-ins and sign-outs.
    sign_in: u64,
}

/// Called with the new tokens after every successful refresh (so they can be saved).
pub type TokenSink = Arc<dyn Fn(Tokens) + Send + Sync>;

/// Cheap to clone: the copies share the HTTP connection pool and the sign-in, so requests can
/// run side by side (a song starts while an artist page is still loading). A copy asks nothing more once somebody
/// has signed out or in with another one.
#[derive(Clone)]
pub struct TidalClient {
    http: reqwest::Client,
    auth: Arc<RwLock<Auth>>,
    /// The one in `auth` that this copy belongs to.
    sign_in: u64,
    /// Only one refresh at a time; the others wait for its result.
    refreshing: Arc<tokio::sync::Mutex<()>>,
    pub user_id: Option<u64>,
    pub country_code: String,
    /// Index into `QUALITIES` of the best quality to ask for.
    max_quality: Arc<AtomicUsize>,
    on_tokens: Option<TokenSink>,
    /// How far TIDAL's clock is ahead of this computer's (ms).
    clock_ahead: Arc<AtomicI64>,
    pub own_changes: Arc<OwnChanges>,
    /// Stands in for every host of TIDAL.
    #[cfg(test)]
    server: Option<String>,
}

impl TidalClient {
    pub fn new(country_code: String) -> Result<Self> {
        let http = crate::http::client(Duration::from_secs(60))?;
        Ok(Self {
            http,
            auth: Arc::default(),
            sign_in: 0,
            refreshing: Arc::default(),
            user_id: None,
            country_code,
            max_quality: Arc::new(AtomicUsize::new(0)),
            on_tokens: None,
            clock_ahead: Arc::default(),
            own_changes: Arc::default(),
            #[cfg(test)]
            server: None,
        })
    }

    #[cfg(not(test))]
    #[allow(clippy::unused_self, reason = "tests have a server of their own")]
    pub fn address<'a>(&self, url: &'a str) -> &'a str {
        url
    }

    #[cfg(test)]
    pub fn address(&self, url: &str) -> String {
        let Some(server) = &self.server else { return url.to_string() };
        let path = url.splitn(4, '/').nth(3).unwrap_or_default();
        format!("{server}/{path}")
    }

    pub fn http(&self) -> reqwest::Client {
        self.http.clone()
    }

    /// Where refreshed tokens are reported.
    pub fn on_tokens(&mut self, sink: TokenSink) {
        self.on_tokens = Some(sink);
    }

    /// The best quality to stream: `HI_RES_LOSSLESS`, `LOSSLESS`, `HIGH` or `LOW`.
    pub fn set_max_quality(&self, quality: &str) {
        let index = QUALITIES.iter().position(|q| *q == quality).unwrap_or(0);
        self.max_quality.store(index, Ordering::Relaxed);
    }

    fn access(&self) -> String {
        self.auth.read().map_or_default(|a| a.access.clone())
    }

    /// The access token for a request, unless the sign-in is another one by now.
    fn token(&self) -> Result<String> {
        let auth = self.auth.read().ok().filter(|auth| auth.sign_in == self.sign_in);
        auth.map(|auth| auth.access.clone()).ok_or_else(|| anyhow!("signed out"))
    }

    fn refresh_token(&self) -> String {
        self.auth.read().map_or_default(|a| a.refresh.clone())
    }

    pub fn set_tokens(&mut self, tokens: &Tokens) {
        if let Ok(mut auth) = self.auth.write() {
            auth.access.clone_from(&tokens.access_token);
            auth.refresh.clone_from(&tokens.refresh_token);
            auth.is_right_refused = false;
            auth.sign_in += 1;
            self.sign_in = auth.sign_in;
        }
        if tokens.user_id.is_some() {
            self.user_id = tokens.user_id;
        }
    }

    /// Forget the sign-in (every copy of the client).
    pub fn clear_tokens(&mut self) {
        if let Ok(mut auth) = self.auth.write() {
            *auth = Auth { sign_in: auth.sign_in + 1, ..Auth::default() };
            self.sign_in = auth.sign_in;
        }
        self.own_changes.clear();
        self.user_id = None;
    }

    pub fn has_refresh_token(&self) -> bool {
        !self.refresh_token().is_empty()
    }

    pub fn current_tokens(&self) -> Tokens {
        Tokens {
            access_token: self.access(),
            refresh_token: self.refresh_token(),
            expires_in: 0,
            token_type: "Bearer".to_string(),
            user_id: self.user_id,
        }
    }

    // ---- Authentication -------------------------------------------------

    pub async fn device_authorization(&self) -> Result<DeviceAuth> {
        let form = [
            ("client_id", CLIENT_ID),
            ("client_secret", CLIENT_SECRET),
            ("scope", "r_usr w_usr w_sub"),
        ];
        let resp = self
            .http
            .post(self.address(&format!("{AUTH_URL}/device_authorization")))
            .form(&form)
            .send()
            .await?;
        let status = resp.status();
        let body = crate::http::text(resp, crate::http::MAX_API).await.unwrap_or_default();
        if !status.is_success() {
            return Err(anyhow!("device_authorization failed ({status}): {}", truncate(&body, 200)));
        }
        DeviceAuth::parse(&body)
    }

    pub async fn poll_device_token(&mut self, device_code: &str) -> Result<Poll> {
        let form = [
            ("client_id", CLIENT_ID),
            ("client_secret", CLIENT_SECRET),
            ("device_code", device_code),
            ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
            ("scope", "r_usr w_usr w_sub"),
        ];
        let resp = self
            .http
            .post(self.address(&format!("{AUTH_URL}/token")))
            .form(&form)
            .send()
            .await?;
        let status = resp.status();
        let body = crate::http::text(resp, crate::http::MAX_API).await.unwrap_or_default();

        if status.as_u16() == 400 {
            if body.contains("authorization_pending") {
                return Ok(Poll::Pending);
            }
            if body.contains("slow_down") {
                return Ok(Poll::SlowDown);
            }
        }
        if !status.is_success() {
            return Err(anyhow!("token poll failed ({status}): {}", truncate(&body, 200)));
        }

        let tokens: Tokens = serde_json::from_str(&body).context("parsing tokens")?;
        self.set_tokens(&tokens);
        Ok(Poll::Done(Box::new(tokens)))
    }

    /// Get a new access token after `stale` was refused. If another copy of the client already
    /// did that meanwhile, its result is used instead of asking TIDAL again.
    async fn renew(&mut self, stale: &str) -> Result<()> {
        let lock = self.refreshing.clone();
        let _turn = lock.lock().await;
        let now = self.token()?;
        if now != stale && !now.is_empty() {
            return Ok(());
        }
        self.refresh().await.map(|_| ())
    }

    pub async fn refresh(&mut self) -> Result<Tokens> {
        let refresh_token = self.refresh_token();
        if refresh_token.is_empty() {
            return Err(anyhow!("no refresh token"));
        }
        // (read before this, so that it is not the one of another sign-in)
        self.token()?;
        let form = [
            ("client_id", CLIENT_ID),
            ("client_secret", CLIENT_SECRET),
            ("refresh_token", refresh_token.as_str()),
            ("grant_type", "refresh_token"),
            ("scope", "r_usr w_usr w_sub"),
        ];
        let resp = self
            .http
            .post(self.address(&format!("{AUTH_URL}/token")))
            .form(&form)
            .send()
            .await?;
        let status = resp.status();
        let body = crate::http::text(resp, crate::http::MAX_API).await.unwrap_or_default();
        if !status.is_success() {
            // the refresh token itself was refused: only a new sign-in helps, unless there has been one meanwhile
            let is_refused = status == reqwest::StatusCode::UNAUTHORIZED || (status == reqwest::StatusCode::BAD_REQUEST && body.contains("invalid_grant"));
            if is_refused && self.token().is_ok() {
                return Err(anyhow::Error::new(SessionExpired));
            }
            return Err(failed(status, format!("token refresh failed ({status}): {}", truncate(&body, 200))));
        }
        let tokens: Tokens = serde_json::from_str(&body).context("parsing refreshed tokens")?;
        if tokens.access_token.is_empty() {
            return Err(anyhow!("token refresh returned no access token"));
        }
        let merged = Tokens {
            refresh_token: if tokens.refresh_token.is_empty() { refresh_token } else { tokens.refresh_token.clone() },
            user_id: tokens.user_id.or(self.user_id),
            ..tokens
        };
        if let Ok(mut auth) = self.auth.write() {
            // signed out while the refresh was under way: don't bring the old sign-in back, nor put it in place of
            // the next one
            if auth.sign_in != self.sign_in {
                return Err(anyhow!("signed out"));
            }
            auth.access.clone_from(&merged.access_token);
            auth.refresh.clone_from(&merged.refresh_token);
        }
        if let Some(sink) = &self.on_tokens {
            sink(merged.clone());
        }
        Ok(merged)
    }

    // ---- The right to stream -------------------------------------------

    fn note_time(&self, resp: &reqwest::Response) {
        // an answer out of a cache has the date of long ago
        if resp.headers().contains_key("age") {
            return;
        }
        if let Some(seconds) = crate::http::date(resp) {
            // in the middle of that second
            self.clock_ahead.store(seconds * 1000 + 500 - local_ms(), Ordering::Relaxed);
        }
    }

    /// How far TIDAL's clock is ahead of this computer's (ms), to about a second.
    pub fn clock_ahead(&self) -> i64 {
        self.clock_ahead.load(Ordering::Relaxed)
    }

    /// Where TIDAL says which device may stream. The address lets in whoever has it: it is not for the log.
    pub async fn right_address(&mut self) -> Result<String> {
        #[derive(Deserialize)]
        struct Connect {
            url: String,
        }
        // this copy is kept from one sign-in to the next
        let now = self.auth.read().map_or(self.sign_in, |auth| auth.sign_in);
        if self.sign_in != now {
            (self.sign_in, self.user_id) = (now, None);
        }
        let mut refreshed = false;
        loop {
            let token = self.token()?;
            if token.is_empty() {
                return Err(anyhow!("not signed in"));
            }
            let resp = self
                .http
                .post(self.address(&format!("{API_URL}/rt/connect")))
                .header("Authorization", format!("Bearer {token}"))
                .header("Content-Type", "application/json")
                .body("")
                .send()
                .await?;
            self.note_time(&resp);
            let status = resp.status();
            let is_refused = self.auth.read().is_ok_and(|auth| auth.is_right_refused);
            if status == reqwest::StatusCode::UNAUTHORIZED && refreshed {
                if let Ok(mut auth) = self.auth.write() {
                    auth.is_right_refused = true;
                }
            } else if status == reqwest::StatusCode::UNAUTHORIZED && !is_refused && self.has_refresh_token() {
                refreshed = true;
                self.renew(&token).await?;
                continue;
            }
            if !status.is_success() {
                return Err(anyhow!("rt/connect answers HTTP {status}"));
            }
            if let Ok(mut auth) = self.auth.write() {
                auth.is_right_refused = false;
            }
            let answer: Connect = crate::http::json(resp, crate::http::MAX_ADDRESS).await.map_err(|_| anyhow!("rt/connect names no address"))?;
            return Ok(answer.url);
        }
    }

    // ---- Authenticated reads -------------------------------------------

    /// GET JSON with one automatic token refresh on 401.
    async fn get_value(&mut self, url: &str, query: &[(&str, &str)]) -> Result<Value> {
        let mut refreshed = false;
        loop {
            let token = self.token()?;
            let mut req = self.http.get(self.address(url)).query(query);
            if url.contains("/v2/") {
                req = req.header("x-tidal-client-version", CLIENT_VERSION);
            }
            if !token.is_empty() {
                req = req.header("Authorization", format!("Bearer {token}"));
            }
            let began = std::time::Instant::now();
            let resp = req.send().await?;
            let status = resp.status();
            self.note_time(&resp);
            // the address without its query (ids only; the token travels in a header)
            log::debug!("GET {url} -> {} in {:?}", status.as_u16(), began.elapsed());
            if status == reqwest::StatusCode::UNAUTHORIZED {
                let body = crate::http::text(resp, crate::http::MAX_API).await.unwrap_or_default();
                if sub_status(&body) == Some(NO_STREAMING_PRIVILEGES) {
                    return Err(PlaysElsewhere.into());
                }
                if is_playbackinfo_sub_status(&body) {
                    return Err(anyhow!("HTTP {status} for {url}: {}", truncate(&body, 200)));
                }
                if !refreshed && self.has_refresh_token() {
                    refreshed = true;
                    self.renew(&token).await?;
                    continue;
                }
                return Err(anyhow!("HTTP {status} for {url}: {}", truncate(&body, 200)));
            }
            let body = crate::http::text(resp, crate::http::MAX_API).await.unwrap_or_default();
            if !status.is_success() {
                let message = format!("HTTP {status} for {url}: {}", truncate(&body, 200));
                let is_about_the_song = status == reqwest::StatusCode::FORBIDDEN && is_playbackinfo_sub_status(&body);
                return Err(match status {
                    _ if is_about_the_song => anyhow!(message),
                    // not in `failed`, which also serves the token refresh
                    reqwest::StatusCode::NOT_FOUND => anyhow::Error::new(Missing).context(message),
                    _ => failed(status, message),
                });
            }
            return serde_json::from_str(&body).context("invalid JSON response");
        }
    }

    /// Authenticated write request (form body) with one token refresh on 401.
    async fn write(
        &mut self,
        method: reqwest::Method,
        url: &str,
        form: &[(&str, &str)],
        etag: Option<&str>,
    ) -> Result<String> {
        let mut refreshed = false;
        loop {
            let token = self.token()?;
            let mut req = self
                .http
                .request(method.clone(), self.address(url))
                .header("Authorization", format!("Bearer {token}"));
            if !form.is_empty() {
                req = req.form(form);
            } else if method == reqwest::Method::PUT {
                // reqwest sends none for an empty body, which some servers refuse with 411
                req = req.header("Content-Length", "0");
            }
            if url.contains("/v2/") {
                req = req.header("x-tidal-client-version", CLIENT_VERSION);
            }
            if let Some(etag) = etag {
                req = req.header("If-None-Match", etag);
            }
            let resp = req.send().await?;
            let status = resp.status();
            let body = crate::http::text(resp, crate::http::MAX_API).await.unwrap_or_default();
            if status == reqwest::StatusCode::UNAUTHORIZED && !refreshed && self.has_refresh_token() {
                refreshed = true;
                self.renew(&token).await?;
                continue;
            }
            if status == reqwest::StatusCode::PRECONDITION_FAILED && etag.is_some() {
                return Err(ChangedElsewhere.into());
            }
            if !status.is_success() {
                return Err(anyhow!("HTTP {status}: {}", truncate(&body, 200)));
            }
            return Ok(body);
        }
    }

    pub async fn set_liked(&mut self, track_id: u64, liked: bool) -> Result<()> {
        let user_id = self.user_id.ok_or_else(|| anyhow!("not signed in"))?;
        let cc = self.country_code.clone();
        if liked {
            self.write(
                reqwest::Method::POST,
                &format!("{API_URL}/users/{user_id}/favorites/tracks"),
                &[("trackIds", &track_id.to_string()), ("countryCode", &cc)],
                None,
            )
            .await?;
        } else {
            self.write(
                reqwest::Method::DELETE,
                &format!("{API_URL}/users/{user_id}/favorites/tracks/{track_id}?countryCode={cc}"),
                &[],
                None,
            )
            .await?;
        }
        Ok(())
    }

    /// The playlist's `ETag`, which TIDAL requires to rename or delete it.
    async fn playlist_etag(&mut self, uuid: &str) -> Result<String> {
        let cc = self.country_code.clone();
        let mut refreshed = false;
        loop {
            let token = self.token()?;
            let resp = self
                .http
                .get(self.address(&format!("{API_URL}/playlists/{uuid}")))
                .query(&[("countryCode", &cc)])
                .header("Authorization", format!("Bearer {token}"))
                .send()
                .await?;
            if resp.status() == reqwest::StatusCode::UNAUTHORIZED && !refreshed && self.has_refresh_token() {
                refreshed = true;
                self.renew(&token).await?;
                continue;
            }
            if !resp.status().is_success() {
                return Err(anyhow!("Could not read playlist ({})", resp.status()));
            }
            return resp
                .headers()
                .get("etag")
                .and_then(|v| v.to_str().ok())
                .map(str::to_string)
                .ok_or_else(|| anyhow!("no ETag from TIDAL"));
        }
    }

    /// Change a playlist's title and description.
    pub async fn update_playlist(&mut self, uuid: &str, title: &str, description: &str) -> Result<()> {
        self.write_playlist(reqwest::Method::POST, uuid, &[("title", title), ("description", description)]).await
    }

    /// A change of a playlist itself, not of its songs.
    async fn write_playlist(&mut self, method: reqwest::Method, uuid: &str, form: &[(&str, &str)]) -> Result<()> {
        let url = format!("{API_URL}/playlists/{uuid}?countryCode={}", self.country_code);
        let mut is_second = false;
        loop {
            let etag = self.playlist_etag(uuid).await?;
            match self.write(method.clone(), &url, form, Some(&etag)).await {
                // TIDAL can show an old tag right after a change
                Err(e) if !is_second && e.is::<ChangedElsewhere>() => is_second = true,
                result => return result.map(|_| ()),
            }
        }
    }

    /// One JSON:API request to TIDAL's `OpenAPI` (artworks and relationships).
    async fn openapi(&mut self, method: reqwest::Method, path: &str, body: Option<&Value>) -> Result<Value> {
        let mut refreshed = false;
        loop {
            let token = self.token()?;
            let mut req = self
                .http
                .request(method.clone(), self.address(&format!("{OPENAPI_URL}{path}")))
                .header("Authorization", format!("Bearer {token}"))
                .header("x-tidal-client-version", CLIENT_VERSION)
                .query(&[("countryCode", self.country_code.as_str())]);
            if let Some(body) = body {
                req = req.header("Content-Type", "application/vnd.api+json").json(body);
            }
            let resp = req.send().await?;
            let status = resp.status();
            let text = crate::http::text(resp, crate::http::MAX_API).await.unwrap_or_default();
            if status == reqwest::StatusCode::UNAUTHORIZED && !refreshed && self.has_refresh_token() {
                refreshed = true;
                self.renew(&token).await?;
                continue;
            }
            if !status.is_success() {
                log::debug!("{method} {path}: {status}");
                let answer: Value = serde_json::from_str(&text).unwrap_or_default();
                let detail = answer.pointer("/errors/0/detail").and_then(Value::as_str).filter(|detail| !detail.is_empty());
                let message = format!("HTTP {status}: {}", truncate(detail.unwrap_or(&text), 300));
                // a 408 can also come from something in between that has passed the request on
                let is_declined = status.is_client_error() && status != reqwest::StatusCode::REQUEST_TIMEOUT;
                return Err(if is_declined { anyhow::Error::new(Declined(status.as_u16())).context(message) } else { anyhow!(message) });
            }
            // 204 answers have no body
            return Ok(serde_json::from_str(&text).unwrap_or(Value::Null));
        }
    }

    /// Upload `image` (any format the decoder knows) as the playlist's cover.
    pub async fn set_playlist_cover(&mut self, uuid: &str, image: &[u8]) -> Result<()> {
        use base64::Engine;
        let jpeg = square_jpeg(image)?;
        let digest = md5::compute(&jpeg);
        let hex = format!("{digest:x}");
        let content_md5 = base64::engine::general_purpose::STANDARD.encode(digest.0);

        // 1. announce the artwork and get an upload link
        let created = self
            .openapi(
                reqwest::Method::POST,
                "/artworks",
                Some(&serde_json::json!({
                    "data": { "type": "artworks", "attributes": {
                        "mediaType": "IMAGE",
                        "sourceFile": { "md5Hash": hex, "size": jpeg.len() }
                    } }
                })),
            )
            .await?;
        let id = created
            .pointer("/data/id")
            .and_then(Value::as_str)
            .ok_or_else(|| anyhow!("TIDAL returned no artwork ID"))?
            .to_string();
        let href = created
            .pointer("/data/attributes/sourceFile/uploadLink/href")
            .and_then(Value::as_str)
            .ok_or_else(|| anyhow!("TIDAL returned no upload link"))?
            .to_string();

        // 2. upload the bytes (no authorization here)
        let put = self
            .http
            .put(self.address(&href))
            .header("content-md5", content_md5)
            .header("Content-Type", "image/jpeg")
            .timeout(Duration::from_secs(120))
            .body(jpeg)
            .send()
            .await?;
        if !put.status().is_success() {
            return Err(anyhow!("Image upload failed ({})", put.status()));
        }

        // 3. link it as the playlist's cover. TIDAL often accepts this right
        // away; if it isn't done processing yet, wait for it and try again.
        let link = serde_json::json!({ "data": [{ "type": "artworks", "id": id }] });
        let path = format!("/playlists/{uuid}/relationships/coverArt");
        let mut ready = false;
        for _ in 0..40 {
            let art = self.openapi(reqwest::Method::GET, &format!("/artworks/{id}"), None).await?;
            let status = art
                .pointer("/data/attributes/sourceFile/status/technicalFileStatus")
                .and_then(Value::as_str)
                .unwrap_or("");
            match status {
                "OK" => {
                    ready = true;
                    break;
                }
                "" | "UPLOAD_REQUESTED" | "PROCESSING" => tokio::time::sleep(Duration::from_millis(250)).await,
                other => return Err(anyhow!("TIDAL could not process the image ({other})")),
            }
        }
        if !ready {
            return Err(anyhow!("TIDAL took too long to process the image"));
        }
        self.openapi(reqwest::Method::PATCH, &path, Some(&link)).await?;
        Ok(())
    }

    /// Remove a custom cover: TIDAL goes back to the generated one.
    pub async fn remove_playlist_cover(&mut self, uuid: &str) -> Result<()> {
        self.openapi(
            reqwest::Method::PATCH,
            &format!("/playlists/{uuid}/relationships/coverArt"),
            Some(&serde_json::json!({ "data": [] })),
        )
        .await?;
        Ok(())
    }

    pub async fn delete_playlist(&mut self, uuid: &str) -> Result<()> {
        self.write_playlist(reqwest::Method::DELETE, uuid, &[]).await
    }

    /// Create an empty playlist and return its uuid.
    pub async fn create_playlist(&mut self, title: &str) -> Result<String> {
        let user_id = self.user_id.ok_or_else(|| anyhow!("not signed in"))?;
        let cc = self.country_code.clone();
        let body = self
            .write(
                reqwest::Method::POST,
                &format!("{API_URL}/users/{user_id}/playlists?countryCode={cc}"),
                &[("title", title), ("description", "")],
                None,
            )
            .await?;
        serde_json::from_str::<Value>(&body)
            .ok()
            .and_then(|v| v.get("uuid").and_then(Value::as_str).map(str::to_string))
            .ok_or_else(|| anyhow!("TIDAL returned no playlist ID"))
    }

    /// Append songs to one of the user's playlists, in order, without those that are in it already.
    /// `done` also counts what went up before a failure.
    pub async fn add_songs(&mut self, uuid: &str, songs: &[Song], done: &mut Added) -> Result<()> {
        // TIDAL takes a song twice that is in one request twice
        let mut seen = HashSet::new();
        let songs: Vec<Song> = songs.iter().copied().filter(|song| seen.insert(*song)).collect();
        done.asked += songs.len();
        let result = async {
            for part in songs.chunks(AT_ONCE) {
                let data: Vec<Value> = part.iter().map(|song| resource(song.id, song.is_video, Value::Null)).collect();
                let new: Vec<ItemId> = self.insert(uuid, &data, "SKIP", None, done).await?.into_iter().flatten().collect();
                if !new.is_empty() {
                    self.own_changes.note(uuid, &[], |known| known.add(&new, None));
                }
            }
            Ok(())
        }
        .await;
        self.or_failed(uuid, result)
    }

    /// Take songs out of one of the user's playlists. TIDAL does not say which of them were gone already.
    /// `order`, here and below: the playlist as the page had it before the change, or nothing. `removed` also counts
    /// those before a failure.
    pub async fn remove_entries(&mut self, uuid: &str, entries: &[Entry], order: &[ItemId], removed: &mut usize) -> Result<()> {
        let result = async {
            let ids = self.item_ids(uuid, entries)?;
            for (part, ids) in entries.chunks(AT_ONCE).zip(ids.chunks(AT_ONCE)) {
                let answer = self.change_items(reqwest::Method::DELETE, uuid, &named(part, ids), serde_json::Map::new(), None).await;
                if answer.as_ref().is_err_and(|e| !is_unmade(e)) {
                    self.own_changes.may_be_gone(uuid, ids);
                }
                answer?;
                *removed += part.len();
                self.own_changes.note(uuid, order, |known| known.remove(ids));
            }
            Ok(())
        }
        .await;
        self.or_failed(uuid, result)
    }

    /// Move songs of one of the user's playlists together, in the order given, before another one (`None`: to the end).
    pub async fn move_entries(&mut self, uuid: &str, entries: &[Entry], before: Option<&Entry>, order: &[ItemId], moved: &mut usize) -> Result<()> {
        let result = async {
            let ids = self.item_ids(uuid, entries)?;
            let before = before.map(|entry| self.item_id(uuid, entry)).transpose()?;
            for (part, ids) in entries.chunks(MOVED_AT_ONCE).zip(ids.chunks(MOVED_AT_ONCE)) {
                let answer = self.change_items(reqwest::Method::PATCH, uuid, &named(part, ids), serde_json::Map::new(), before.as_ref()).await;
                answer.map_err(|e| if is_invalid(&e) { ChangedElsewhere.into() } else { e })?;
                *moved += part.len();
                self.own_changes.note(uuid, order, |known| known.shift(ids, before.as_ref()));
            }
            Ok(())
        }
        .await;
        self.or_failed(uuid, result)
    }

    /// Put songs that were taken out of a playlist back where they were, or at the end if the song behind them is gone.
    /// The first run is the one nearest to the top. `new_ids`: each old id of what is back, with its new one.
    pub async fn put_back(&mut self, uuid: &str, runs: &[PutBack], order: &[ItemId], done: &mut Added, new_ids: &mut Vec<(ItemId, ItemId)>) -> Result<()> {
        done.asked += runs.iter().map(|run| run.songs.len()).sum::<usize>();
        let result = async {
            for entry in runs.iter().flat_map(|run| run.before.iter().chain(run.songs.iter().map(|song| &song.entry))) {
                self.item_id(uuid, entry)?;
            }
            // what is now where a song was: the song itself, or what follows it if it is gone (`None`: the end)
            let mut now: HashMap<ItemId, Option<ItemId>> = HashMap::new();
            // the first of the songs that had to go to the end
            let mut end: Option<ItemId> = None;
            // a run can go before a song of the one after it
            for run in runs.iter().rev() {
                let mut target = match &run.before {
                    Some(entry) => match entry.item_id.as_ref().and_then(|id| now.get(id)) {
                        Some(now) => now.clone(),
                        None => Some(self.item_id(uuid, entry)?),
                    },
                    None => None,
                };
                let mut before = target.clone().or_else(|| end.clone());
                let mut back = Vec::with_capacity(run.songs.len());
                let mut first_at_end = None;
                for part in run.songs.chunks(AT_ONCE) {
                    let added = |date: &Option<String>| date.as_deref().and_then(rfc3339).map_or(Value::Null, |date| serde_json::json!({ "addedAt": date }));
                    let data: Vec<Value> = part.iter().map(|song| resource(song.entry.track_id, song.is_video, added(&song.date_added))).collect();
                    let mut answer = self.insert(uuid, &data, "ADD", before.as_ref(), done).await;
                    if target.is_some() && answer.as_ref().is_err_and(is_invalid) {
                        target = None;
                        before.clone_from(&end);
                        answer = self.insert(uuid, &data, "ADD", before.as_ref(), done).await;
                    }
                    let answer = answer?;
                    let old: Vec<ItemId> = part.iter().filter_map(|song| song.entry.item_id.clone()).collect();
                    let new: Vec<ItemId> = answer.iter().flatten().cloned().collect();
                    let pairs: Vec<(ItemId, ItemId)> = old.iter().zip(&answer).filter_map(|(old, new)| Some((old.clone(), new.clone()?))).collect();
                    self.own_changes.note(uuid, order, |known| {
                        known.remove(&old);
                        known.add(&new, before.as_ref());
                        for (old, new) in &pairs {
                            known.rename(old.clone(), new.clone());
                        }
                    });
                    if target.is_none() && first_at_end.is_none() {
                        first_at_end = new.first().cloned();
                    }
                    new_ids.extend(pairs);
                    back.extend(old.into_iter().zip(answer));
                }
                let mut next = before;
                for (old, new) in back.into_iter().rev() {
                    next = new.or(next);
                    now.insert(old, next.clone());
                }
                end = first_at_end.or(end);
            }
            Ok(())
        }
        .await;
        self.or_failed(uuid, result)
    }

    fn or_failed(&self, uuid: &str, result: Result<()>) -> Result<()> {
        match &result {
            Ok(()) => {}
            Err(e) if is_unmade(e) => self.own_changes.refused(uuid),
            Err(_) => self.own_changes.failed(uuid),
        }
        result
    }

    fn item_id(&self, uuid: &str, entry: &Entry) -> Result<ItemId> {
        let id = entry.item_id.as_ref().ok_or(Nameless)?;
        Ok(self.own_changes.newest(uuid, id))
    }

    fn item_ids(&self, uuid: &str, entries: &[Entry]) -> Result<Vec<ItemId>> {
        entries.iter().map(|entry| self.item_id(uuid, entry)).collect()
    }

    /// Adds up to `AT_ONCE` songs before an entry (`None`: at the end). Gives the id of each one that TIDAL took.
    async fn insert(&mut self, uuid: &str, data: &[Value], duplicates: &str, before: Option<&ItemId>, done: &mut Added) -> Result<Vec<Option<ItemId>>> {
        let mut meta = serde_json::Map::new();
        meta.insert("onDuplicates".into(), duplicates.into());
        let answer = self.change_items(reqwest::Method::POST, uuid, data, meta, before).await?;
        done.sent += data.len();
        let Some(new) = answer["data"].as_array() else {
            log::warn!("TIDAL does not say what it has added to a playlist");
            self.own_changes.failed(uuid);
            done.taken += data.len();
            return Ok(vec![None; data.len()]);
        };
        let skipped = answer.pointer("/meta/skipped").and_then(Value::as_array);
        done.gone += skipped.map_or(0, |skipped| skipped.iter().filter(|song| song["reason"] != "ALREADY_PRESENT").count());
        done.taken += new.len();
        let mut new = new.iter().peekable();
        let id = |asked: &Value| {
            let new = new.next_if(|new| new["id"] == asked["id"] && new["type"] == asked["type"])?;
            new.pointer("/meta/itemId")?.as_str().map(ItemId::from)
        };
        Ok(data.iter().map(id).collect())
    }

    async fn change_items(&mut self, method: reqwest::Method, uuid: &str, data: &[Value], mut meta: serde_json::Map<String, Value>, before: Option<&ItemId>) -> Result<Value> {
        if let Some(before) = before {
            meta.insert("positionBefore".into(), (**before).into());
        }
        let mut body = serde_json::json!({ "data": data });
        if !meta.is_empty() {
            body["meta"] = meta.into();
        }
        self.openapi(method, &format!("/playlists/{uuid}/relationships/items"), Some(&body)).await
    }

    pub async fn session_info(&mut self) -> Result<(u64, String)> {
        let value = self.get_value(&format!("{API_URL}/sessions"), &[]).await?;
        let user_id = value
            .get("userId")
            .and_then(Value::as_u64)
            .ok_or_else(|| anyhow!("no userId in session"))?;
        let country = value
            .get("countryCode")
            .and_then(Value::as_str)
            .unwrap_or(&self.country_code)
            .to_string();
        self.user_id = Some(user_id);
        self.country_code.clone_from(&country);
        Ok((user_id, country))
    }

    /// Display name and (optional) profile picture UUID of a user.
    pub async fn user_profile(&mut self, user_id: u64) -> Result<(String, Option<String>)> {
        let cc = self.country_code.clone();
        let value = self
            .get_value(
                &format!("{API_URL}/users/{user_id}"),
                &[("countryCode", &cc)],
            )
            .await?;
        let name = value
            .get("profileName")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .or_else(|| value.get("username").and_then(Value::as_str))
            .or_else(|| value.get("firstName").and_then(Value::as_str))
            .unwrap_or("TIDAL User")
            .to_string();
        let picture = value
            .get("picture")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        Ok((name, picture))
    }

    /// A page of the liked songs, newest first, and how many there are.
    async fn liked_page(&mut self, user_id: u64, offset: u32, limit: u32) -> Result<(Vec<Value>, u64)> {
        let cc = self.country_code.clone();
        let mut value = self
            .get_value(
                &format!("{API_URL}/users/{user_id}/favorites/tracks"),
                &[
                    ("countryCode", &cc),
                    ("limit", &limit.to_string()),
                    ("offset", &offset.to_string()),
                    ("order", "DATE"),
                    ("orderDirection", "DESC"),
                ],
            )
            .await?;
        // an answer without these is no list, and must not pass for an empty one
        let total = value.get("totalNumberOfItems").and_then(Value::as_u64);
        match (value.get_mut("items").and_then(Value::as_array_mut), total) {
            (Some(items), Some(total)) => Ok((std::mem::take(items), total)),
            _ => Err(anyhow!("no list in the answer")),
        }
    }

    /// The user's liked tracks, newest first.
    pub async fn favorite_tracks(&mut self, user_id: u64) -> Result<(Listing, LikedStamp)> {
        let mut tracks = Vec::new();
        let mut pages = Pages::default();
        let mut stamp = None;
        loop {
            let (items, total) = self.liked_page(user_id, pages.sent as u32, LIKED_PAGE).await?;
            stamp.get_or_insert_with(|| liked_stamp(&items, total));
            let before = tracks.len();
            tracks.extend(items.iter().filter_map(parse_playlist_item));
            pages.unread |= tracks.len() - before < items.len();
            if pages.take(items.len(), Some(total), LIKED_PAGE)? {
                break;
            }
        }
        Ok((Listing { tracks, whole: pages.is_whole(), missing: Vec::new() }, stamp.unwrap_or(LikedStamp { newest: None, total: 0 })))
    }

    pub async fn liked_stamp(&mut self, user_id: u64) -> Result<LikedStamp> {
        let (items, total) = self.liked_page(user_id, 0, 1).await?;
        Ok(liked_stamp(&items, total))
    }

    /// The liked songs from the first page alone, if all that has happened since `songs` was loaded
    /// (when they were as `known`) is that songs were added on top, up to `now`; `None` if that is not
    /// certain.
    pub async fn liked_added_on_top(&mut self, user_id: u64, known: LikedStamp, now: LikedStamp, songs: &[Track]) -> Result<Option<Vec<Track>>> {
        let (items, total) = self.liked_page(user_id, 0, LIKED_PAGE).await?;
        if liked_stamp(&items, total).newest != now.newest {
            return Ok(None);
        }
        let page: Vec<Track> = items.iter().filter_map(parse_playlist_item).collect();
        Ok(added_on_top(known, songs, &page, items.len(), now.total))
    }

    pub async fn user_playlists(&mut self, user_id: u64) -> Result<Vec<Playlist>> {
        let cc = self.country_code.clone();
        let mut items: Vec<Value> = Vec::new();
        // in pages of 100 (people with more playlists than that saw only the first 100)
        for page in 0..20u32 {
            let offset = (page * 100).to_string();
            let value = self
                .get_value(
                    &format!("{API_URL}/users/{user_id}/playlists"),
                    &[("countryCode", &cc), ("limit", "100"), ("offset", &offset)],
                )
                .await?;
            let batch = value.get("items").and_then(Value::as_array).cloned().ok_or_else(|| anyhow!("no list in the answer"))?;
            let fetched = batch.len();
            items.extend(batch);
            let total = value.get("totalNumberOfItems").and_then(Value::as_u64).unwrap_or(0) as usize;
            if fetched < 100 || items.len() >= total {
                break;
            }
        }
        // Only playlists the user created themselves (not followed ones).
        Ok(items
            .into_iter()
            .filter_map(|v| parse_playlist(&v))
            .filter(|p| {
                p.creator
                    .as_ref()
                    .and_then(|c| c.id)
                    .is_none_or(|id| id == user_id || id == 0)
            })
            .collect())
    }

    /// What the user has saved of one kind, in the order it comes.
    pub async fn saved(&mut self, kind: SavedKind) -> Result<Vec<Saved>> {
        let user_id = self.user_id.ok_or_else(|| anyhow!("not signed in"))?;
        match kind {
            SavedKind::Playlist => self.saved_of_user(user_id, "playlists", saved_playlist).await,
            SavedKind::Album => self.saved_of_user(user_id, "albums", saved_album).await,
            SavedKind::Mix => self.saved_mixes().await,
            SavedKind::Artist => self.saved_of_user(user_id, "artists", saved_artist).await,
        }
    }

    async fn saved_of_user(&mut self, user_id: u64, what: &str, parse: fn(&Value) -> Option<Playlist>) -> Result<Vec<Saved>> {
        let cc = self.country_code.clone();
        let mut saved = Vec::new();
        let mut pages = Pages::default();
        loop {
            let (limit, offset) = (SAVED_PAGE.to_string(), pages.sent.to_string());
            let mut query = vec![("countryCode", cc.as_str()), ("limit", &limit), ("offset", &offset)];
            if what != "playlists" {
                query.extend([("order", "DATE"), ("orderDirection", "DESC")]);
            }
            let value = self.get_value(&format!("{API_URL}/users/{user_id}/favorites/{what}"), &query).await?;
            let items = value.get("items").and_then(Value::as_array).ok_or_else(|| anyhow!("no list in the answer"))?;
            saved.extend(items.iter().filter_map(|entry| Some(Saved { added: date_of(entry, "created"), list: parse(entry.get("item")?)? })));
            if pages.take(items.len(), value.get("totalNumberOfItems").and_then(Value::as_u64), SAVED_PAGE)? {
                return Ok(saved);
            }
        }
    }

    async fn saved_mixes(&mut self) -> Result<Vec<Saved>> {
        let (cc, limit) = (self.country_code.clone(), SAVED_PAGE.to_string());
        let mut saved = Vec::new();
        let mut cursor: Option<String> = None;
        loop {
            let mut query = vec![
                ("countryCode", cc.as_str()),
                ("limit", &limit),
                ("order", "DATE"),
                ("orderDirection", "DESC"),
                ("locale", "en_US"),
                ("deviceType", "BROWSER"),
            ];
            query.extend(cursor.as_deref().map(|cursor| ("cursor", cursor)));
            let value = self.get_value(&format!("{API_V2_URL}/favorites/mixes"), &query).await?;
            let items = value.get("items").and_then(Value::as_array).ok_or_else(|| anyhow!("no list in the answer"))?;
            saved.extend(items.iter().filter_map(|mix| Some(Saved { added: date_of(mix, "dateAdded"), list: parse_mix(mix)? })));
            let next = value.get("cursor").and_then(Value::as_str).map(str::to_string);
            if items.is_empty() || next.is_none() || next == cursor {
                return Ok(saved);
            }
            cursor = next;
        }
    }

    /// Saves a playlist of somebody else, a mix or an album to the library or follows an artist, or takes that back.
    pub async fn set_saved(&mut self, uuid: &str, is_saved: bool) -> Result<()> {
        use reqwest::Method;
        let user_id = self.user_id.ok_or_else(|| anyhow!("not signed in"))?;
        let cc = self.country_code.clone();
        if let Some(id) = uuid.strip_prefix("mix:") {
            let what = if is_saved { "add" } else { "remove" };
            self.write(Method::PUT, &format!("{API_V2_URL}/favorites/mixes/{what}?mixIds={id}&onArtifactNotFound=FAIL&countryCode={cc}"), &[], None).await?;
        } else if let Some((kind @ ("album" | "artist"), id)) = uuid.split_once(':') {
            let all = format!("{API_URL}/users/{user_id}/favorites/{kind}s");
            if is_saved {
                self.write(Method::POST, &all, &[(&format!("{kind}Ids"), id), ("countryCode", &cc)], None).await?;
            } else {
                self.write(Method::DELETE, &format!("{all}/{id}?countryCode={cc}"), &[], None).await?;
            }
        } else {
            let folders = format!("{API_V2_URL}/my-collection/playlists/folders");
            if is_saved {
                self.write(Method::PUT, &format!("{folders}/add-favorites?folderId=root&uuids={uuid}&countryCode={cc}"), &[], None).await?;
            } else {
                // TIDAL deletes an own playlist for good with the same request
                if self.is_own_playlist(user_id, uuid).await? {
                    return Err(anyhow!("This playlist is your own"));
                }
                self.write(Method::PUT, &format!("{folders}/remove?trns=trn:playlist:{uuid}&countryCode={cc}"), &[], None).await?;
            }
        }
        Ok(())
    }

    /// Whatever is not certain is an error.
    async fn is_own_playlist(&mut self, user_id: u64, uuid: &str) -> Result<bool> {
        let creator = match self.playlist(uuid).await {
            Ok(playlist) => playlist.creator.and_then(|creator| creator.id),
            Err(e) if is_missing(&e) => None,
            Err(e) => return Err(e),
        };
        match creator {
            Some(id) if id != 0 => Ok(id == user_id),
            _ => self.is_among_own_playlists(user_id, uuid).await,
        }
    }

    /// Reads what `user_playlists` reads, but a list that may lack an entry is an error here.
    async fn is_among_own_playlists(&mut self, user_id: u64, uuid: &str) -> Result<bool> {
        let cc = self.country_code.clone();
        let mut pages = Pages::default();
        let mut known = std::collections::HashSet::new();
        loop {
            let offset = pages.sent.to_string();
            let value = self
                .get_value(&format!("{API_URL}/users/{user_id}/playlists"), &[("countryCode", &cc), ("limit", "100"), ("offset", &offset)])
                .await?;
            let items = value.get("items").and_then(Value::as_array).ok_or_else(|| anyhow!("no list in the answer"))?;
            for entry in items {
                let Some(id) = entry.get("uuid").and_then(Value::as_str) else { continue };
                if id == uuid {
                    let creator = entry.pointer("/creator/id").and_then(Value::as_u64);
                    return Ok(creator.is_none_or(|creator| creator == user_id || creator == 0));
                }
                known.insert(id.to_string());
            }
            if pages.take(items.len(), value.get("totalNumberOfItems").and_then(Value::as_u64), 100)? {
                break;
            }
        }
        // fewer names than entries: one had none, or came twice because the list moved, and another may be missing
        if pages.is_whole() && known.len() as u64 == pages.sent {
            Ok(false)
        } else {
            Err(anyhow!("Could not make sure that this playlist is not your own"))
        }
    }

    pub async fn playlist_tracks(&mut self, uuid: &str) -> Result<Listing> {
        let until = Instant::now() + Duration::from_secs(5);
        let mut pause = Duration::from_millis(250);
        let mut last = None;
        loop {
            let mut list = match (self.paged_tracks(&format!("{API_URL}/playlists/{uuid}/items"), true, usize::MAX).await, last) {
                (Ok(list), _) => list,
                (Err(_), Some(last)) => return Ok(last),
                (Err(e), None) => return Err(e),
            };
            let missing;
            (list.tracks, missing) = self.own_changes.fit(uuid, list.tracks);
            let Some(missing) = missing else { return Ok(list) };
            list.whole = false;
            list.missing = missing;
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Ok(list);
            }
            last = Some(list);
            tokio::time::sleep(pause.min(left)).await;
            pause *= 2;
        }
    }

    /// Page through a track list endpoint. `wrapped` lists nest each track in `item`.
    async fn paged_tracks(&mut self, url: &str, wrapped: bool, max: usize) -> Result<Listing> {
        let cc = self.country_code.clone();
        let mut tracks = Vec::new();
        let mut pages = Pages::default();
        loop {
            let offset_s = pages.sent.to_string();
            let value = self
                .get_value(
                    url,
                    &[("countryCode", &cc), ("limit", "100"), ("offset", &offset_s)],
                )
                .await?;
            let items = value
                .get("items")
                .and_then(Value::as_array)
                .cloned()
                .ok_or_else(|| anyhow!("no list in the answer"))?;
            let total = value.get("totalNumberOfItems").and_then(Value::as_u64);
            let fetched = items.len();
            for entry in items {
                let entry = if wrapped { entry } else { serde_json::json!({ "item": entry }) };
                match parse_playlist_item(&entry) {
                    Some(track) => tracks.push(track),
                    None => pages.unread = true,
                }
            }
            if pages.take(fetched, total, 100)? || tracks.len() >= max {
                break;
            }
        }
        Ok(Listing { tracks, whole: pages.is_whole(), missing: Vec::new() })
    }

    /// Tracks of any collection: playlists, `mix:<id>`, `album:<id>`, `artist:<id>`.
    pub async fn collection_tracks(&mut self, uuid: &str) -> Result<Listing> {
        if let Some(id) = uuid.strip_prefix("mix:") {
            self.paged_tracks(&format!("{API_URL}/mixes/{id}/items"), true, 500).await
        } else if let Some(id) = uuid.strip_prefix("album:") {
            self.paged_tracks(&format!("{API_URL}/albums/{id}/items"), true, 500).await
        } else if let Some(id) = uuid.strip_prefix("artist:") {
            self.paged_tracks(&format!("{API_URL}/artists/{id}/toptracks"), false, 50).await
        } else {
            self.playlist_tracks(uuid).await
        }
    }

    pub async fn artist_info(&mut self, id: u64) -> Result<Artist> {
        let cc = self.country_code.clone();
        let value = self
            .get_value(&format!("{API_URL}/artists/{id}"), &[("countryCode", &cc)])
            .await?;
        serde_json::from_value(value).context("parsing artist")
    }

    /// An album's details (its type, track count, release date).
    pub async fn album_info(&mut self, id: u64) -> Result<Album> {
        let cc = self.country_code.clone();
        let value = self
            .get_value(&format!("{API_URL}/albums/{id}"), &[("countryCode", &cc)])
            .await?;
        serde_json::from_value(value).context("parsing album")
    }

    /// An artist's releases; `filter` is `ALBUMS`, `EPSANDSINGLES` or `COMPILATIONS`.
    /// Newest first.
    /// All releases of an artist for one filter, each release once. TIDAL
    /// hands them out in pages of 100 and lists many releases several times.
    pub async fn artist_albums(&mut self, id: u64, filter: &str) -> Result<Vec<Album>> {
        let cc = self.country_code.clone();
        let mut albums: Vec<Album> = Vec::new();
        // (the compilation list of a big artist runs into the thousands: first page only)
        let pages = if filter == "COMPILATIONS" { 1 } else { 6 };
        for page in 0..pages {
            let offset = (page * 100).to_string();
            let value = self
                .get_value(
                    &format!("{API_URL}/artists/{id}/albums"),
                    &[("countryCode", &cc), ("filter", filter), ("limit", "100"), ("offset", &offset)],
                )
                .await?;
            let items = value.get("items").and_then(Value::as_array).cloned().unwrap_or_default();
            let count = items.len();
            albums.extend(items.into_iter().filter_map(|v| serde_json::from_value(v).ok()));
            let total = value.get("totalNumberOfItems").and_then(Value::as_u64).unwrap_or(0) as usize;
            if count < 100 || (page + 1) * 100 >= total {
                break;
            }
        }
        let mut albums = crate::model::dedupe_albums(albums);
        albums.sort_by(|a, b| b.release_date.cmp(&a.release_date));
        Ok(albums)
    }

    /// Lyrics for a track; empty when TIDAL has none.
    pub async fn lyrics(&mut self, id: u64) -> Result<Lyrics> {
        let cc = self.country_code.clone();
        let value = match self
            .get_value(
                &format!("{API_URL}/tracks/{id}/lyrics"),
                &[("countryCode", &cc), ("deviceType", "BROWSER"), ("locale", "en_US")],
            )
            .await
        {
            Ok(v) => v,
            Err(e) if is_missing(&e) => return Ok(Lyrics::default()),
            Err(e) => return Err(e),
        };
        let plain = value.get("lyrics").and_then(Value::as_str).unwrap_or("").to_string();
        let synced = value
            .get("subtitles")
            .and_then(Value::as_str)
            .map_or_default(parse_synced_lyrics);
        Ok(Lyrics { plain, synced, word_times: Vec::new() })
    }

    /// Songwriters, performers, producers and engineers of a track.
    pub async fn credits(&mut self, id: u64) -> Result<Vec<CreditGroup>> {
        let cc = self.country_code.clone();
        let value = match self
            .get_value(&format!("{API_URL}/tracks/{id}/credits"), &[("countryCode", &cc)])
            .await
        {
            Ok(v) => v,
            Err(e) if is_missing(&e) => return Ok(Vec::new()),
            Err(e) => return Err(e),
        };
        Ok(value
            .as_array()
            .map_or_default(|groups| {
                groups
                    .iter()
                    .filter_map(|g| {
                        let role = g.get("type")?.as_str()?.to_string();
                        let people: Vec<_> = g
                            .get("contributors")?
                            .as_array()?
                            .iter()
                            .filter_map(|c| {
                                Some((c.get("name")?.as_str()?.to_string(), c.get("id").and_then(Value::as_u64)))
                            })
                            .collect();
                        (!people.is_empty()).then_some(CreditGroup { role, people })
                    })
                    .collect()
            }))
    }

    pub async fn track(&mut self, id: u64) -> Result<Track> {
        let cc = self.country_code.clone();
        let value = self
            .get_value(&format!("{API_URL}/tracks/{id}"), &[("countryCode", &cc)])
            .await?;
        parse_playlist_item(&serde_json::json!({ "item": value })).ok_or_else(|| anyhow!("Could not read track"))
    }

    pub async fn album(&mut self, id: u64) -> Result<Album> {
        let cc = self.country_code.clone();
        let value = self
            .get_value(&format!("{API_URL}/albums/{id}"), &[("countryCode", &cc)])
            .await?;
        serde_json::from_value(value).context("parsing album")
    }

    pub async fn playlist(&mut self, uuid: &str) -> Result<Playlist> {
        let cc = self.country_code.clone();
        let value = self
            .get_value(&format!("{API_URL}/playlists/{uuid}"), &[("countryCode", &cc)])
            .await?;
        parse_playlist(&value).ok_or_else(|| anyhow!("Could not read playlist"))
    }

    /// Similar tracks chosen by TIDAL's algorithm (used for autoplay).
    pub async fn track_radio(&mut self, track_id: u64) -> Result<Vec<Track>> {
        Ok(self.paged_tracks(&format!("{API_URL}/tracks/{track_id}/radio"), false, 100).await?.tracks)
    }

    /// Personal mixes (Daily Discovery, New Arrivals, My Mix …) and editorial
    /// playlists, as titled sections.
    /// TIDAL's "My Activity" for a year (the newest one with activity if `year` is `None`):
    /// the streams and top artists of each month. TIDAL offers no yearly figures, top songs or
    /// minutes to apps; the year is the sum of its months.
    pub async fn rewind(&mut self, year: Option<i32>) -> Result<crate::model::Rewind> {
        let cc = self.country_code.clone();
        let query = [("countryCode", cc.as_str()), ("locale", "en_US"), ("deviceType", "BROWSER")];
        let timeline = self.get_value(&format!("{API_V2_URL}/my-activity/timeline"), &query).await?;
        let periods: Vec<(i32, u32, String)> = timeline
            .get("timeline")
            .and_then(Value::as_array)
            .map_or_default(|list| {
                list.iter()
                    .filter_map(|p| {
                        let year = i32::try_from(p.get("year")?.as_i64()?).ok()?;
                        let month = u32::try_from(p.get("month")?.as_u64()?).ok().filter(|m| (1..=12).contains(m))?;
                        Some((year, month, p.get("title").and_then(Value::as_str).unwrap_or_default().to_string()))
                    })
                    .collect()
            });
        let mut years: Vec<i32> = periods.iter().map(|p| p.0).collect();
        years.sort_unstable_by(|a, b| b.cmp(a));
        years.dedup();
        let year = year.filter(|y| years.contains(y)).or_else(|| years.first().copied()).ok_or_else(|| anyhow!("TIDAL has no listening activity for this account yet"))?;
        let mut months = Vec::new();
        for (y, month, title) in periods.into_iter().filter(|p| p.0 == year) {
            let (y_s, m_s) = (y.to_string(), month.to_string());
            let q = [("countryCode", cc.as_str()), ("locale", "en_US"), ("deviceType", "BROWSER"), ("year", y_s.as_str()), ("month", m_s.as_str())];
            let v = match self.get_value(&format!("{API_V2_URL}/my-activity/top-artists"), &q).await {
                Ok(v) => v,
                Err(e) => {
                    log::debug!("no activity for {y}-{month}: {}", crate::http::describe(&e));
                    continue;
                }
            };
            let artists = v
                .get("artists")
                .and_then(Value::as_array)
                .map_or_default(|list| {
                    list.iter()
                        .filter_map(|a| {
                            let artist: crate::model::Artist = serde_json::from_value(a.get("artist")?.clone()).ok()?;
                            Some((artist, a.get("nrOfStreams").and_then(Value::as_u64).unwrap_or(0)))
                        })
                        .collect()
                });
            let streams = v.get("totalNrOfStreams").and_then(Value::as_u64).unwrap_or(0);
            months.push(crate::model::ActivityMonth { year: y, month, title, streams, artists });
        }
        months.sort_by_key(|m| m.month);
        let playlists = match self.history_mixes_dated().await {
            Ok(list) => {
                let y = year.to_string();
                list.into_iter().filter(|(date, _)| date.split('-').next() == Some(y.as_str())).map(|(_, p)| p).collect()
            }
            Err(e) => {
                log::debug!("no listening history playlists: {}", crate::http::describe(&e));
                Vec::new()
            }
        };
        Ok(crate::model::Rewind { year, years, months, playlists })
    }

    /// TIDAL's playlists of the songs the account played most: of all time, of each year and of
    /// each month, newest first (the "Your listening history" of TIDAL's home page).
    pub async fn history_mixes(&mut self) -> Result<Vec<Playlist>> {
        Ok(self.history_mixes_dated().await?.into_iter().map(|(_, p)| p).collect())
    }

    /// The same, each with its date: `2026-11`, `2026` or `alltime`.
    async fn history_mixes_dated(&mut self) -> Result<Vec<(String, Playlist)>> {
        let cc = self.country_code.clone();
        let query = [("countryCode", cc.as_str()), ("locale", "en_US"), ("deviceType", "BROWSER"), ("platform", "WEB"), ("limit", "50")];
        let page = self.get_value(&format!("{API_V2_URL}/home/pages/HISTORY_MIXES/view-all"), &query).await?;
        Ok(page.get("items").and_then(Value::as_array).map_or_default(|items| items.iter().filter_map(parse_history_mix).collect()))
    }

    pub async fn home_sections(&mut self) -> Result<Vec<(String, Vec<Playlist>)>> {
        let cc = self.country_code.clone();
        let query = [("countryCode", cc.as_str()), ("deviceType", "BROWSER"), ("locale", "en_US")];
        let mut sections: Vec<(String, Vec<Playlist>)> = Vec::new();

        let for_you = self.get_value(&format!("{API_URL}/pages/for_you"), &query).await?;
        let mut mixes = Vec::new();
        for module in page_modules(&for_you) {
            let title = module.get("title").and_then(Value::as_str).unwrap_or("");
            if module.get("type").and_then(Value::as_str) != Some("MIX_LIST")
                || !title.to_lowercase().contains("mix")
            {
                continue;
            }
            for item in module_items(module) {
                if let Some(mix) = parse_mix(item) {
                    if !mixes.iter().any(|m: &Playlist| m.uuid == mix.uuid) {
                        mixes.push(mix);
                    }
                }
            }
        }
        if !mixes.is_empty() {
            sections.push(("Mixes for you".to_string(), mixes));
        }
        match self.history_mixes().await {
            Ok(history) if !history.is_empty() => sections.push(("Your listening history".to_string(), history)),
            Ok(_) => {}
            Err(e) => log::debug!("no listening history playlists: {}", crate::http::describe(&e)),
        }

        if let Ok(home) = self.get_value(&format!("{API_URL}/pages/home"), &query).await {
            for module in page_modules(&home) {
                if module.get("type").and_then(Value::as_str) != Some("PLAYLIST_LIST") {
                    continue;
                }
                let title = module.get("title").and_then(Value::as_str).unwrap_or("Playlists");
                let mut list: Vec<Playlist> = module_items(module)
                    .into_iter()
                    .filter_map(|v| parse_playlist(&v.clone()))
                    .collect();
                for pl in &mut list {
                    if pl.creator.is_none() {
                        pl.creator = Some(PlaylistCreator { id: None, name: Some("TIDAL".into()) });
                    }
                }
                if !list.is_empty() {
                    sections.push((title.to_string(), list));
                }
            }
        }
        Ok(sections)
    }

    pub async fn search(&mut self, query: &str) -> Result<SearchResults> {
        let cc = self.country_code.clone();
        let value = self
            .get_value(
                &format!("{API_V2_URL}/search"),
                &[
                    ("query", query),
                    ("countryCode", &cc),
                    ("limit", "30"),
                    ("types", "ARTISTS,ALBUMS,TRACKS,PLAYLISTS"),
                    ("includeContributors", "true"),
                    ("includeUserPlaylists", "true"),
                    ("supportsUserData", "true"),
                    ("locale", "en_US"),
                    ("deviceType", "BROWSER"),
                ],
            )
            .await?;

        let section = |key: &str| -> Vec<Value> {
            value
                .get(key)
                .and_then(|s| s.get("items"))
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default()
        };

        let mut tracks: Vec<Track> = section("tracks")
            .into_iter()
            .filter_map(|v| serde_json::from_value(v).ok())
            .collect();
        for t in &mut tracks {
            backfill_artist(t);
        }
        let mut albums: Vec<Album> = section("albums")
            .into_iter()
            .filter_map(|v| serde_json::from_value(v).ok())
            .collect();
        let artists: Vec<Artist> = section("artists")
            .into_iter()
            .filter_map(|v| serde_json::from_value(v).ok())
            .collect();
        let playlists: Vec<Playlist> = section("playlists")
            .into_iter()
            .filter_map(|v| parse_playlist(&v))
            .collect();

        // v2 album entries carry `artists` (plural); our Album only keeps the
        // singular fields it needs, so nothing extra to backfill here.
        for _ in &mut albums {}

        Ok(SearchResults {
            tracks,
            albums,
            artists,
            playlists,
        })
    }

    /// Resolve the stream of a track in the best quality TIDAL offers.
    /// Hi-res streams come as DASH, which the player can't read, so they are
    /// skipped (for good, once seen) in favour of lossless FLAC.
    pub async fn stream_info(&mut self, track_id: u64) -> Result<StreamInfo> {
        let max = self.max_quality.load(Ordering::Relaxed);
        self.stream_info_from(track_id, max).await
    }

    /// The stream of a song to save, in `quality` (TIDAL's name) or the next one there is.
    pub async fn download_info(&mut self, track_id: u64, quality: &str) -> Result<StreamInfo> {
        let max = QUALITIES.iter().position(|q| *q == quality).unwrap_or(0);
        self.stream_info_from(track_id, max).await
    }

    /// The smallest stream of a song, to measure its loudness, or none at all.
    pub async fn envelope_info(&mut self, track_id: u64) -> Result<StreamInfo> {
        self.stream_info_at(track_id, "LOW").await
    }

    async fn stream_info_from(&mut self, track_id: u64, max: usize) -> Result<StreamInfo> {
        let mut last = anyhow!("no stream available");
        // the chosen quality and below; the better ones only if none of those exists
        let max = max.min(QUALITIES.len() - 1);
        let order = QUALITIES[max..].iter().chain(QUALITIES[..max].iter().rev());
        for &quality in order {
            match self.stream_info_at(track_id, quality).await {
                Ok(info) => return Ok(info),
                Err(e) => {
                    if is_session_expired(&e) || plays_elsewhere(&e) {
                        return Err(e);
                    }
                    log::debug!("stream in {quality} unavailable: {e:#}");
                    last = e;
                }
            }
        }
        Err(last)
    }

    async fn stream_info_at(&mut self, track_id: u64, quality: &str) -> Result<StreamInfo> {
        let cc = self.country_code.clone();
        let value = self
            .get_value(
                &format!("{API_URL}/tracks/{track_id}/playbackinfopostpaywall"),
                &[
                    ("countryCode", &cc),
                    ("audioquality", quality),
                    ("playbackmode", "STREAM"),
                    ("assetpresentation", "FULL"),
                ],
            )
            .await?;

        let mime = value
            .get("manifestMimeType")
            .and_then(Value::as_str)
            .unwrap_or("");
        let manifest_b64 = value
            .get("manifest")
            .and_then(Value::as_str)
            .ok_or_else(|| anyhow!("no manifest in playback info"))?;
        if manifest_b64.len() > crate::manifest::MAX_MPD.div_ceil(3) * 4 {
            return Err(anyhow!("stream manifest too large"));
        }
        let raw = base64::engine::general_purpose::STANDARD
            .decode(manifest_b64)
            .context("decoding manifest")?;
        let manifest = String::from_utf8(raw).context("manifest is not UTF-8")?;
        let parsed = crate::manifest::parse(mime, &manifest)?;
        log::debug!("stream of {track_id} in {quality}: {} ({})", parsed.source.host(), mime);

        Ok(StreamInfo {
            source: parsed.source,
            codec: parsed.codec,
            audio_quality: value
                .get("audioQuality")
                .and_then(Value::as_str)
                .map(str::to_string),
            bit_depth: value
                .get("bitDepth")
                .and_then(Value::as_u64)
                .map(|v| v as u32),
            sample_rate: value
                .get("sampleRate")
                .and_then(Value::as_u64)
                .map(|v| v as u32),
            replay_gain: value.get("trackReplayGain").and_then(Value::as_f64).map(|v| v as f32),
            peak: value.get("trackPeakAmplitude").and_then(Value::as_f64).map(|v| v as f32),
            album_replay_gain: value.get("albumReplayGain").and_then(Value::as_f64).map(|v| v as f32),
            album_peak: value.get("albumPeakAmplitude").and_then(Value::as_f64).map(|v| v as f32),
        })
    }
}

/// Parse LRC-style lines (`[mm:ss.xx] text`).
pub(crate) fn parse_synced_lyrics(text: &str) -> Vec<(f64, String)> {
    text.lines()
        .filter_map(|line| {
            let rest = line.trim().strip_prefix('[')?;
            let (stamp, text) = rest.split_once(']')?;
            let (min, sec) = stamp.split_once(':')?;
            let at = min.parse::<f64>().ok()? * 60.0 + sec.parse::<f64>().ok()?;
            Some((at, text.trim().to_string()))
        })
        .collect()
}

fn page_modules(page: &Value) -> Vec<&Value> {
    page.get("rows")
        .and_then(Value::as_array)
        .map_or_default(|rows| {
            rows.iter()
                .filter_map(|r| r.get("modules").and_then(Value::as_array))
                .flatten()
                .collect()
        })
}

fn module_items(module: &Value) -> Vec<&Value> {
    module
        .get("pagedList")
        .and_then(|p| p.get("items"))
        .and_then(Value::as_array)
        .map_or_default(|a| a.iter().collect())
}

/// A TIDAL-made mix, presented as a playlist with the id `mix:<id>`.
fn parse_mix(value: &Value) -> Option<Playlist> {
    let id = value.get("id")?.as_str()?;
    let mix_type = value.get("mixType").and_then(Value::as_str).unwrap_or("");
    if mix_type.contains("VIDEO") {
        return None;
    }
    let image = value
        .get("images")
        .and_then(|i| i.get("MEDIUM").or_else(|| i.get("SMALL")))
        .and_then(|i| i.get("url"))
        .and_then(Value::as_str)
        .map(str::to_string);
    Some(Playlist {
        uuid: format!("mix:{id}"),
        title: value.get("title")?.as_str()?.to_string(),
        description: value.get("subTitle").and_then(Value::as_str).map(str::to_string),
        square_image: image,
        creator: Some(PlaylistCreator { id: None, name: Some("TIDAL".into()) }),
        ..Default::default()
    })
}

const SAVED_PAGE: u32 = 50;

/// When an entry of the library was added. One that does not say comes last.
fn date_of(entry: &Value, name: &str) -> Option<String> {
    Some(entry.get(name).and_then(Value::as_str).unwrap_or_default().to_string())
}

fn saved_playlist(item: &Value) -> Option<Playlist> {
    let mut playlist = parse_playlist(item)?;
    // TIDAL gives no name for its own ones
    if let Some(creator) = playlist.creator.as_mut().filter(|creator| creator.id == Some(0)) {
        creator.name.get_or_insert_with(|| "TIDAL".into());
    }
    Some(playlist)
}

fn saved_album(item: &Value) -> Option<Playlist> {
    serde_json::from_value::<Album>(item.clone()).ok().map(|album| album.as_playlist())
}

fn saved_artist(item: &Value) -> Option<Playlist> {
    serde_json::from_value::<Artist>(item.clone()).ok().map(|artist| artist.as_list())
}

/// One of TIDAL's "most listened" mixes (of all time, a year or a month), with its date, as a
/// playlist with the id `mix:<id>`.
fn parse_history_mix(item: &Value) -> Option<(String, Playlist)> {
    if item.get("type").and_then(Value::as_str) != Some("MIX") {
        return None;
    }
    let data = item.get("data")?;
    let id = data.get("id")?.as_str()?;
    let date = data.get("mixDate").and_then(Value::as_str).unwrap_or_default().to_string();
    let shown = data.get("titleTextInfo").and_then(|t| t.get("text")).and_then(Value::as_str).filter(|t| !t.is_empty());
    let (title, description) = match data.get("type").and_then(Value::as_str)? {
        "HISTORY_ALLTIME_MIX" => (shown.unwrap_or("My Most Listened").to_string(), "Of all time".to_string()),
        "HISTORY_YEARLY_MIX" => (format!("Rewind {}", shown.unwrap_or(&date)), "Your most played of the year".to_string()),
        "HISTORY_MONTHLY_MIX" => (shown?.to_string(), "Your most played of the month".to_string()),
        _ => return None,
    };
    let image = data.get("mixImages").and_then(Value::as_array).and_then(|images| {
        images.iter().find(|i| i.get("size").and_then(Value::as_str) == Some("MEDIUM")).or_else(|| images.first())
    });
    let playlist = Playlist {
        uuid: format!("mix:{id}"),
        title,
        description: Some(description),
        square_image: image.and_then(|i| i.get("url")).and_then(Value::as_str).map(str::to_string),
        creator: Some(PlaylistCreator { id: None, name: Some("TIDAL".into()) }),
        ..Default::default()
    };
    Some((date, playlist))
}

const LIKED_PAGE: u32 = 100;

fn liked_stamp(items: &[Value], total: u64) -> LikedStamp {
    LikedStamp { newest: items.first().and_then(|entry| entry.pointer("/item/id")).and_then(Value::as_u64), total }
}

/// The songs of a list as TIDAL sent them.
pub struct Listing {
    pub tracks: Vec<Track>,
    /// TIDAL sent as many entries as it says the list has, and each could be read.
    pub whole: bool,
    /// Of a playlist changed here: the songs in it that TIDAL does not list, or not yet.
    pub missing: Vec<ItemId>,
}

/// Counts what TIDAL sends of a list page by page, entries that cannot be shown included.
#[derive(Default)]
struct Pages {
    sent: u64,
    total: Option<u64>,
    /// The pages did not agree on the total: the list changed while it was read.
    moved: bool,
    /// Entries of the last page.
    last: Option<usize>,
    /// An entry said that there is a song, not which.
    unread: bool,
}

impl Pages {
    /// Takes in a page of at most `limit`; true if there is no further one to ask for.
    fn take(&mut self, entries: usize, total: Option<u64>, limit: u32) -> Result<bool> {
        self.moved |= self.total.is_some() && total != self.total;
        self.total = total.or(self.total);
        // (after a page that is not full, nothing more means that TIDAL counts songs it does not list)
        if entries == 0 && self.total.is_some_and(|total| self.sent < total) && self.last.is_none_or(|last| last >= limit as usize) {
            return Err(anyhow!("only a part of the list came"));
        }
        self.sent += entries as u64;
        self.last = Some(entries);
        Ok(entries == 0 || self.total.map_or(entries < limit as usize, |total| self.sent >= total))
    }

    fn is_whole(&self) -> bool {
        !self.moved && !self.unread && self.total == Some(self.sent)
    }
}

/// The list of now, from the one before and the first `page`: the `total` grew by some songs, and behind
/// that many new ones the page goes on as the old list began. Had a song been taken out as well, the
/// total would have grown by less than the number of new songs on top.
fn added_on_top(known: LikedStamp, songs: &[Track], page: &[Track], items: usize, total: u64) -> Option<Vec<Track>> {
    let added = usize::try_from(total.checked_sub(known.total)?).ok()?;
    // two of the old songs show that nothing was put between the first ones
    if added == 0 || added + 2 > LIKED_PAGE as usize || page.len() != items || known.newest != songs.first().map(|t| t.id) {
        return None;
    }
    let (new, old) = page.split_at_checked(added)?;
    if old.len() > songs.len() || old.len() < songs.len().min(2) || !old.iter().zip(songs).all(|(a, b)| a.id == b.id) {
        return None;
    }
    let known_ids: std::collections::HashSet<u64> = songs.iter().map(|t| t.id).collect();
    if new.iter().any(|t| known_ids.contains(&t.id)) {
        return None;
    }
    Some(new.iter().chain(songs).cloned().collect())
}

fn parse_playlist(value: &Value) -> Option<Playlist> {
    let mut playlist: Playlist = serde_json::from_value(value.clone()).ok()?;
    if playlist.square_image.is_none() {
        playlist.square_image = value
            .get("squareImage")
            .and_then(Value::as_str)
            .map(str::to_string);
    }
    if playlist.creator.is_none() {
        if let Some(creator) = value.get("creator") {
            playlist.creator = serde_json::from_value::<PlaylistCreator>(creator.clone()).ok();
        }
    }
    Some(playlist)
}

/// The most entries of a playlist that TIDAL adds or removes, and moves, in one request.
const AT_ONCE: usize = 50;
const MOVED_AT_ONCE: usize = 20;

/// How far adding songs has come.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Added {
    /// Each song counts once, unless it is put back.
    pub asked: usize,
    pub sent: usize,
    /// Without those that were in the playlist already, and those that are gone.
    pub taken: usize,
    /// No longer on TIDAL.
    pub gone: usize,
}

/// An entry of a playlist as TIDAL's `OpenAPI` names it.
fn resource(id: u64, is_video: bool, meta: Value) -> Value {
    let mut resource = serde_json::json!({ "id": id.to_string(), "type": if is_video { "videos" } else { "tracks" } });
    if !meta.is_null() {
        resource["meta"] = meta;
    }
    resource
}

/// Entries to remove or to move. TIDAL takes videos as `tracks` here.
fn named(entries: &[Entry], ids: &[ItemId]) -> Vec<Value> {
    entries.iter().zip(ids).map(|(entry, id)| resource(entry.track_id, false, serde_json::json!({ "itemId": **id }))).collect()
}

/// The lists have `2026-12-01T00:00:00.059+0000`, and a request needs a colon in the offset.
fn rfc3339(date: &str) -> Option<String> {
    let (time, zone) = date.split_at_checked("2026-12-01T00:00:00".len())?;
    let zone = zone.trim_start_matches(|c: char| c == '.' || c.is_ascii_digit());
    let fraction = &date[time.len()..date.len() - zone.len()];
    let zone = match *zone.as_bytes() {
        [b'Z'] => "Z".to_string(),
        [b'+' | b'-', _, _, b':', _, _] => zone.to_string(),
        [b'+' | b'-', _, _, _, _] if zone.is_ascii() => format!("{}:{}", &zone[..3], &zone[3..]),
        _ => return None,
    };
    Some(format!("{time}{fraction}{zone}"))
}

fn parse_playlist_item(entry: &Value) -> Option<Track> {
    let mut inner = entry.get("item")?.clone();
    if inner.get("duration").is_none_or(Value::is_null) {
        if let Some(obj) = inner.as_object_mut() {
            obj.insert("duration".to_string(), Value::from(0u32));
        }
    }
    let mut track: Track = serde_json::from_value(inner.clone()).ok()?;
    if track.image_id.is_none() {
        track.image_id = inner
            .get("imageId")
            .and_then(Value::as_str)
            .map(str::to_string);
    }
    track.is_video = entry.get("type").and_then(Value::as_str) == Some("video");
    backfill_artist(&mut track);
    Some(track)
}

fn backfill_artist(track: &mut Track) {
    if track.artist.is_none() {
        if let Some(list) = &track.artists {
            track.artist = list.first().cloned();
        }
    }
}

fn truncate(text: &str, max: usize) -> String {
    text.chars().take(max).collect()
}

#[cfg(test)]
mod device_auth_tests {
    use super::DeviceAuth;

    fn addresses(uri: &str, complete: &str) -> (String, Option<String>) {
        let body = serde_json::json!({
            "deviceCode": "d", "userCode": "ABCDE", "verificationUri": uri,
            "verificationUriComplete": complete, "expiresIn": 300, "interval": 2,
        });
        let device = DeviceAuth::parse(&body.to_string()).unwrap();
        (device.verification_uri, device.verification_uri_complete)
    }

    #[test]
    fn the_sign_in_address_is_a_whole_web_address() {
        let whole = ("https://link.tidal.com".to_string(), Some("https://link.tidal.com/ABCDE".to_string()));
        // what TIDAL sends
        assert_eq!(addresses("link.tidal.com", "link.tidal.com/ABCDE"), whole);
        assert_eq!(addresses("https://link.tidal.com", "https://link.tidal.com/ABCDE"), whole);
    }
}

#[cfg(test)]
pub mod test_server {
    use super::{TidalClient, Tokens};
    use std::io::{Read, Write};
    use std::sync::{Arc, Mutex};

    /// The first lines of the requests that arrived.
    pub type Seen = Arc<Mutex<Vec<String>>>;

    /// `answer` makes status and body from the first line of a request; each has its own thread.
    pub fn serve(answer: impl Fn(&str) -> (u16, String) + Send + Sync + 'static) -> (String, Seen) {
        listen(always_tagged(answer), false)
    }

    /// The same, but what is seen are the whole requests.
    pub fn serve_whole(answer: impl Fn(&str) -> (u16, String) + Send + Sync + 'static) -> (String, Seen) {
        listen(always_tagged(answer), true)
    }

    /// `answer` is told the body, too.
    pub fn serve_bodies(answer: impl Fn(&str, &str) -> (u16, String) + Send + Sync + 'static) -> (String, Seen) {
        let answer = move |head: &str, body: &str| {
            let (status, answer) = answer(head.lines().next().unwrap_or_default(), body);
            (status, answer, 1)
        };
        listen(answer, false)
    }

    fn always_tagged(answer: impl Fn(&str) -> (u16, String)) -> impl Fn(&str, &str) -> Reply {
        move |head, _| {
            let (status, body) = answer(head.lines().next().unwrap_or_default());
            (status, body, 1)
        }
    }

    /// Status, body and `ETag`.
    type Reply = (u16, String, u64);

    #[derive(Clone, Debug, PartialEq)]
    pub struct Item {
        pub track: u64,
        pub id: String,
        pub added: String,
    }

    /// Numbers of videos start here in the playlist of the test server.
    pub const VIDEOS: u64 = 1_000_000;

    /// A playlist as TIDAL keeps it.
    #[derive(Default)]
    pub struct Kept {
        pub items: Vec<Item>,
        /// So many reads after a change still show the list that was shown before it.
        pub lag: usize,
        /// What the next reads show in place of the list, and how many of them.
        pub old: (Vec<Item>, usize),
        /// Songs TIDAL no longer has.
        pub gone: Vec<u64>,
        /// The `ETag`.
        pub tag: u64,
        made: usize,
    }

    impl Kept {
        /// Puts new entries in before the one with the id `before`, or at the end.
        pub fn add(&mut self, tracks: &[u64], before: Option<&str>) -> Vec<Item> {
            let new = |track: &u64| {
                self.made += 1;
                Item { track: *track, id: format!("e{}", self.made), added: "2026-12-01T00:00:00.059+0000".into() }
            };
            let new: Vec<Item> = tracks.iter().map(new).collect();
            let at = before.map_or(self.items.len(), |before| self.items.iter().position(|item| item.id == before).unwrap());
            self.items.splice(at..at, new.iter().cloned());
            new
        }

        /// A change here or elsewhere.
        pub fn change<T>(&mut self, change: impl FnOnce(&mut Self) -> T) -> T {
            if self.old.1 == 0 {
                self.old.0.clone_from(&self.items);
            }
            self.old.1 = self.lag;
            self.tag += 1000;
            change(self)
        }

        pub fn tracks(&self) -> Vec<u64> {
            self.items.iter().map(|item| item.track).collect()
        }

        fn read(&mut self) -> &[Item] {
            if self.old.1 == 0 {
                return &self.items;
            }
            self.old.1 -= 1;
            &self.old.0
        }
    }

    pub type Held = Arc<Mutex<Kept>>;

    /// The playlist `p` of user 1 with these songs, whose entries are `e1`, `e2` and so on. `first` sees each request
    /// before it is answered: it can change the playlist, or refuse with a status.
    pub fn serve_playlist(tracks: &[u64], first: impl Fn(&str, &Held) -> Option<u16> + Send + Sync + 'static) -> (String, Seen, Held) {
        let held = Held::default();
        held.lock().unwrap().add(tracks, None);
        let there = held.clone();
        let (address, seen) = listen(
            move |head, body| match first(head.lines().next().unwrap_or_default(), &there) {
                Some(status) => (status, "{}".into(), there.lock().unwrap().tag),
                None => playlist_answer(head, body, &mut there.lock().unwrap()),
            },
            true,
        );
        (address, seen, held)
    }

    fn playlist_answer(head: &str, body: &str, kept: &mut Kept) -> Reply {
        let line = head.lines().next().unwrap_or_default();
        let number = |name: &str| line.split(['?', '&', ' ']).find_map(|part| part.strip_prefix(name)?.strip_prefix('=')).unwrap().parse::<usize>().unwrap();
        let mut words = line.split([' ', '?']);
        let (method, path) = (words.next().unwrap(), words.next().unwrap());
        let (status, body) = match (method, path) {
            ("GET", "/v1/playlists/p") => (200, "{}".into()),
            ("GET", "/v1/playlists/p/items") => {
                let (offset, limit) = (number("offset"), number("limit"));
                let entry = |item: &Item| {
                    let song = serde_json::json!({ "id": item.track, "title": "t", "duration": 1, "itemUuid": item.id, "dateAdded": item.added });
                    serde_json::json!({ "item": song, "type": if item.track < VIDEOS { "track" } else { "video" } })
                };
                let items = kept.read();
                let page: Vec<_> = items.iter().skip(offset).take(limit).map(entry).collect();
                (200, serde_json::json!({ "items": page, "totalNumberOfItems": items.len() }).to_string())
            }
            ("POST" | "DELETE", "/v1/playlists/p") if !head.contains(&format!("if-none-match: \"{}\"", kept.tag)) => (412, r#"{"status":412,"subStatus":7002}"#.into()),
            ("POST" | "DELETE", "/v1/playlists/p") => {
                kept.change(|_| {});
                (200, "{}".into())
            }
            (_, "/v2/playlists/p/relationships/items") => change_items(method, &serde_json::from_str(body).unwrap(), kept).map_or((400, "{}".into()), |answer| (200, answer.to_string())),
            ("POST", "/v1/users/1/playlists") => (200, r#"{"uuid":"p"}"#.into()),
            ("GET", "/v1/users/1/playlists") => (200, r#"{"items":[],"totalNumberOfItems":0}"#.into()),
            ("POST", "/v1/oauth2/token") => (200, r#"{"access_token":"new"}"#.into()),
            _ => (404, "{}".into()),
        };
        (status, body, kept.tag)
    }

    /// `None`: 400, and nothing changes.
    fn change_items(method: &str, body: &serde_json::Value, kept: &mut Kept) -> Option<serde_json::Value> {
        let data = body["data"].as_array()?;
        let before = body.pointer("/meta/positionBefore").map(|id| id.as_str().unwrap());
        let is_there = |id: &str| kept.items.iter().any(|item| item.id == id);
        // a date needs a colon in its offset
        if data.iter().filter_map(|entry| entry.pointer("/meta/addedAt")).any(|date| !date.as_str().unwrap().ends_with("+00:00")) {
            return None;
        }
        let most = if method == "PATCH" { 20 } else { 50 };
        if data.is_empty() || data.len() > most || before.is_some_and(|before| !is_there(before)) {
            return None;
        }
        let ids: Vec<&str> = data.iter().filter_map(|entry| entry.pointer("/meta/itemId")?.as_str()).collect();
        if method == "POST" {
            let is_skipping = body["meta"]["onDuplicates"] == "SKIP";
            let there = kept.tracks();
            let (mut added, mut skipped) = (Vec::new(), Vec::new());
            kept.change(|kept| {
                for entry in data {
                    let track: u64 = entry["id"].as_str().unwrap().parse().unwrap();
                    let is_of_its_kind = entry["type"] == if track < VIDEOS { "tracks" } else { "videos" };
                    let reason = if kept.gone.contains(&track) || !is_of_its_kind {
                        "NOT_FOUND"
                    } else if is_skipping && there.contains(&track) {
                        "ALREADY_PRESENT"
                    } else {
                        let mut new = kept.add(&[track], before).remove(0);
                        if let Some(date) = entry.pointer("/meta/addedAt") {
                            // as TIDAL shows it afterwards
                            new.added = date.as_str().unwrap().replace("+00:00", "+0000");
                            *kept.items.iter_mut().find(|item| item.id == new.id).unwrap() = new.clone();
                        }
                        added.push(serde_json::json!({ "id": entry["id"], "type": entry["type"], "meta": { "itemId": new.id } }));
                        continue;
                    };
                    skipped.push(serde_json::json!({ "id": entry["id"], "type": entry["type"], "reason": reason }));
                }
            });
            return Some(serde_json::json!({ "data": added, "meta": { "skipped": skipped } }));
        }
        if ids.len() < data.len() || method == "PATCH" && !ids.iter().all(|id| is_there(id)) {
            return None;
        }
        kept.change(|kept| {
            let find = |id: &&str| kept.items.iter().find(|item| item.id == **id).cloned();
            let taken: Vec<Item> = ids.iter().filter_map(find).collect();
            kept.items.retain(|item| !taken.contains(item));
            if method == "PATCH" {
                let at = before.map_or(kept.items.len(), |before| kept.items.iter().position(|item| item.id == before).unwrap());
                kept.items.splice(at..at, taken);
            }
        });
        Some(serde_json::Value::Null)
    }

    /// The requests that change what is in the playlist, as `DELETE e3` or `POST 1,2 SKIP before e4`.
    pub fn writes(seen: &Seen) -> Vec<String> {
        let short = |request: &String| {
            let (head, body) = request.split_once("\r\n\r\n").unwrap();
            if !head.contains(" /v2/playlists/p/relationships/items?") {
                return None;
            }
            let method = head.split(' ').next().unwrap();
            let body: serde_json::Value = serde_json::from_str(body).unwrap();
            let name = |entry: &serde_json::Value| entry.pointer("/meta/itemId").unwrap_or(&entry["id"]).as_str().unwrap().to_string();
            let names: Vec<String> = body["data"].as_array().unwrap().iter().map(name).collect();
            let mode = body.pointer("/meta/onDuplicates").map(|mode| format!(" {}", mode.as_str().unwrap())).unwrap_or_default();
            let before = body.pointer("/meta/positionBefore").map(|id| format!(" before {}", id.as_str().unwrap())).unwrap_or_default();
            Some(format!("{method} {}{mode}{before}", names.join(",")))
        };
        seen.lock().unwrap().iter().filter_map(short).collect()
    }

    fn listen(answer: impl Fn(&str, &str) -> Reply + Send + Sync + 'static, is_whole: bool) -> (String, Seen) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let (seen, answer) = (Seen::default(), Arc::new(answer));
        let requests = seen.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let (requests, answer) = (requests.clone(), answer.clone());
                std::thread::spawn(move || {
                    let mut request = Vec::new();
                    let mut byte = [0u8; 1];
                    while !request.ends_with(b"\r\n\r\n") && stream.read(&mut byte).is_ok_and(|n| n == 1) {
                        request.push(byte[0]);
                    }
                    // (whoever asks can be gone before it has said all)
                    if !request.ends_with(b"\r\n\r\n") {
                        return;
                    }
                    let request = String::from_utf8_lossy(&request).into_owned();
                    let length = request.lines().find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length: ")?.parse::<usize>().ok());
                    let mut form = vec![0; length.unwrap_or(0)];
                    if stream.read_exact(&mut form).is_err() {
                        return;
                    }
                    let form = String::from_utf8_lossy(&form).into_owned();
                    let seen = if is_whole { format!("{request}{form}") } else { request.lines().next().unwrap_or_default().to_string() };
                    requests.lock().unwrap().push(seen);
                    let (status, body, tag) = answer(&request, &form);
                    let _ = write!(stream, "HTTP/1.1 {status} X\r\nETag: \"{tag}\"\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
                });
            }
        });
        (address, seen)
    }

    /// Signed in, with `address` in place of TIDAL.
    pub fn client(address: &str) -> TidalClient {
        let mut client = TidalClient::new("DE".into()).unwrap();
        client.set_tokens(&Tokens { access_token: "old".into(), refresh_token: "renewal".into(), ..Tokens::default() });
        client.server = Some(address.to_string());
        // whatever still asks a real host ends up at the test server, too
        client.http = reqwest::Client::builder().proxy(reqwest::Proxy::https(address).unwrap()).build().unwrap();
        client
    }

    pub fn playback_info(url: &str, encryption: &str) -> String {
        use base64::Engine;
        let manifest = serde_json::json!({ "codecs": "mp4a.40.5", "encryptionType": encryption, "urls": [url] });
        let manifest = base64::engine::general_purpose::STANDARD.encode(manifest.to_string());
        serde_json::json!({ "manifestMimeType": "application/vnd.tidal.bts", "manifest": manifest, "audioQuality": "LOW" }).to_string()
    }
}

#[cfg(test)]
mod waveform_tests {
    use super::test_server::{client, playback_info, serve};
    use super::*;

    fn wait<T>(future: impl std::future::Future<Output = T>) -> T {
        tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(future)
    }

    #[test]
    fn a_waveform_asks_for_low_and_nothing_better() {
        for (status, body) in [(200, playback_info("https://a.example/low.mp4", "NONE")), (404, "{}".into())] {
            let (address, seen) = serve(move |_| (status, body.clone()));
            let info = wait(client(&address).envelope_info(7));
            let seen = seen.lock().unwrap().clone();
            assert_eq!(seen.len(), 1, "{seen:?}");
            assert!(seen[0].starts_with("GET /v1/tracks/7/playbackinfopostpaywall?") && seen[0].contains("audioquality=LOW&"), "{seen:?}");
            assert_eq!(info.ok().map(|info| info.source), (status == 200).then(|| crate::manifest::Source::File("https://a.example/low.mp4".into())));
        }
    }

    #[test]
    fn an_encrypted_low_stream_is_a_failure() {
        let (address, seen) = serve(|_| (200, playback_info("https://a.example/low.mp4", "OLD_AES")));
        let error = wait(client(&address).envelope_info(7)).unwrap_err();
        assert!(error.to_string().contains("encrypted"), "{error}");
        assert_eq!(refusal(&error), None);
        assert_eq!(seen.lock().unwrap().len(), 1);
    }

    #[test]
    fn a_test_client_reaches_the_test_server_only() {
        let (address, seen) = serve(|_| (200, "{}".into()));
        let mut client = client(&address);
        client.user_id = Some(1);
        assert!(wait(client.http().get("https://a.example/").send()).is_err());
        assert!(seen.lock().unwrap()[0].starts_with("CONNECT a.example:443 "));
        wait(async {
            let _ = client.device_authorization().await;
            let _ = client.poll_device_token("d").await;
            let _ = client.set_liked(7, true).await;
            let _ = client.playlist_etag("u").await;
            let _ = client.openapi(reqwest::Method::GET, "/artworks/a", None).await;
        });
        let asked: Vec<String> = seen.lock().unwrap()[1..].iter().map(|line| line.split([' ', '?']).take(2).collect::<Vec<_>>().join(" ")).collect();
        assert_eq!(asked, ["POST /v1/oauth2/device_authorization", "POST /v1/oauth2/token", "POST /v1/users/1/favorites/tracks", "GET /v1/playlists/u", "GET /v2/artworks/a"]);
    }

    #[test]
    fn a_refused_renewal_is_a_refusal_and_a_rejected_one_is_not() {
        for (status, name, body, refused) in [
            (429, "429 Too Many Requests", "slow down", Some(429)),
            (403, "403 Forbidden", "invalid_grant", Some(403)),
            (400, "400 Bad Request", "no", None),
            (500, "500 Internal Server Error", "", None),
        ] {
            let (address, _) = serve(move |_| (status, body.into()));
            let error = wait(client(&address).refresh()).unwrap_err();
            assert_eq!(refusal(&error), refused, "{status}");
            assert_eq!(error.to_string(), format!("token refresh failed ({name}): {body}"));
            assert!(!is_session_expired(&error));
        }
        for (status, body) in [(401, "no"), (400, "invalid_grant")] {
            let (address, _) = serve(move |_| (status, body.into()));
            let error = wait(client(&address).refresh()).unwrap_err();
            assert!(is_session_expired(&error) && refusal(&error).is_none(), "{status}");
        }
    }

    #[test]
    fn an_old_renewal_does_not_replace_a_new_sign_in() {
        for (status, body) in [(200, r#"{"access_token":"late","refresh_token":"late"}"#), (400, "invalid_grant")] {
            let (arrived, is_asked) = std::sync::mpsc::channel();
            let (open, gate) = std::sync::mpsc::channel::<()>();
            let gate = std::sync::Mutex::new(gate);
            let (address, _) = serve(move |_| {
                arrived.send(()).unwrap();
                let _ = gate.lock().unwrap().recv();
                (status, body.into())
            });
            let mut client = client(&address);
            let (sink, told) = std::sync::mpsc::channel();
            client.on_tokens(Arc::new(move |tokens| drop(sink.send(tokens))));
            let mut old = client.clone();
            let renewal = std::thread::spawn(move || wait(old.refresh()));
            is_asked.recv_timeout(std::time::Duration::from_secs(10)).unwrap();
            client.clear_tokens();
            client.set_tokens(&Tokens { access_token: "next".into(), refresh_token: "next renewal".into(), ..Tokens::default() });
            drop(open);
            let error = renewal.join().unwrap().unwrap_err();
            assert!(!is_session_expired(&error), "{status}: the new sign-in has not expired");
            let now = client.current_tokens();
            assert_eq!((now.access_token.as_str(), now.refresh_token.as_str()), ("next", "next renewal"), "{status}");
            assert!(told.try_recv().is_err(), "{status}: the old one would be saved");
        }
    }

    #[test]
    fn no_request_goes_out_with_the_next_sign_in() {
        type Ask = fn(&mut TidalClient) -> Result<()>;
        let asks: [(&str, Ask); 3] = [
            ("read", |client| wait(client.session_info()).map(drop)),
            ("write", |client| wait(client.set_liked(7, true))),
            ("openapi", |client| wait(client.openapi(reqwest::Method::GET, "/artworks/a", None)).map(drop)),
        ];
        for (what, ask) in asks {
            let next: Arc<std::sync::Mutex<Option<TidalClient>>> = Arc::default();
            let signs_in = next.clone();
            // the next account signs in while the first request is under way
            let (address, seen) = super::test_server::serve_whole(move |_| {
                if let Some(mut client) = signs_in.lock().unwrap().take() {
                    client.clear_tokens();
                    client.set_tokens(&Tokens { access_token: "next".into(), refresh_token: "next renewal".into(), ..Tokens::default() });
                }
                (401, "{}".into())
            });
            let mut old = client(&address);
            old.user_id = Some(1);
            *next.lock().unwrap() = Some(old.clone());
            assert!(!is_session_expired(&ask(&mut old).unwrap_err()), "{what}");
            // the second request of something that takes several
            assert!(ask(&mut old).is_err(), "{what}");
            let seen = seen.lock().unwrap();
            assert!(seen.len() == 1 && seen[0].contains("Bearer old"), "{what}: {seen:?}");
        }
    }

    #[test]
    fn a_sign_in_renewed_by_another_copy_is_used() {
        let (address, seen) = super::test_server::serve_whole(|line| (if line.contains("/token") { 200 } else { 401 }, r#"{"access_token":"new","refresh_token":"next"}"#.into()));
        let mut one = client(&address);
        let mut other = one.clone();
        wait(one.renew("old")).unwrap();
        wait(other.renew("old")).unwrap();
        assert_eq!((seen.lock().unwrap().len(), other.access().as_str()), (1, "new"));
        wait(other.renew("new")).unwrap();
        assert_eq!(seen.lock().unwrap().len(), 2);
    }

    #[test]
    fn a_429_and_a_403_are_refusals() {
        let url = format!("{API_URL}/tracks/7");
        for (status, name, body, refused) in [
            (429, "429 Too Many Requests", "slow down", Some(429)),
            (403, "403 Forbidden", "no", Some(403)),
            (403, "403 Forbidden", r#"{"subStatus":4035}"#, None),
            (429, "429 Too Many Requests", r#"{"subStatus":4035}"#, Some(429)),
            (404, "404 Not Found", "{}", None),
            (500, "500 Internal Server Error", "", None),
            (401, "401 Unauthorized", r#"{"subStatus":4005}"#, None),
        ] {
            let (address, seen) = serve(move |_| (status, body.into()));
            let error = wait(client(&address).get_value(&url, &[])).unwrap_err();
            assert_eq!(refusal(&error), refused, "{status}");
            assert_eq!(error.to_string(), format!("HTTP {name} for {url}: {body}"));
            assert!(!is_session_expired(&error) && !crate::net::is_offline(&error));
            assert_eq!(seen.lock().unwrap().len(), 1);
        }
    }
}

#[cfg(test)]
mod saved_tests {
    use super::test_server::{client, serve, serve_whole};
    use super::*;

    fn wait<T>(future: impl std::future::Future<Output = T>) -> T {
        tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(future)
    }

    fn signed_in(address: &str) -> TidalClient {
        let mut client = client(address);
        client.user_id = Some(1);
        client
    }

    fn number(line: &str, name: &str) -> usize {
        line.split(['?', '&', ' ']).find_map(|part| part.strip_prefix(name)?.strip_prefix('=')?.parse().ok()).unwrap()
    }

    fn names(saved: &[Saved]) -> Vec<(&str, &str)> {
        saved.iter().map(|saved| (saved.list.uuid.as_str(), saved.list.title.as_str())).collect()
    }

    #[test]
    fn saved_playlists_are_read_page_by_page() {
        let (address, seen) = serve(|line| {
            let entry = |n: usize| serde_json::json!({ "created": format!("2026-12-01T00:00:00.{n:03}+0000"), "item": {
                "uuid": format!("p{n}"), "title": format!("List {n}"), "numberOfTracks": 24, "numberOfVideos": 1, "creator": { "id": 0 }, "type": "EDITORIAL",
            } });
            let items: Vec<_> = (0..60).skip(number(line, "offset")).take(number(line, "limit")).map(entry).collect();
            (200, serde_json::json!({ "limit": 50, "totalNumberOfItems": 60, "items": items }).to_string())
        });
        let saved = wait(signed_in(&address).saved(SavedKind::Playlist)).unwrap();
        assert_eq!(saved.len(), 60);
        let last = &saved[59];
        assert_eq!((last.list.uuid.as_str(), last.added.as_deref()), ("p59", Some("2026-12-01T00:00:00.059+0000")));
        assert_eq!((last.list.track_count(), last.list.creator.as_ref().unwrap().name.as_deref()), (25, Some("TIDAL")));
        let seen = seen.lock().unwrap().clone();
        assert_eq!(seen.len(), 2, "{seen:?}");
        assert!(seen.iter().all(|line| line.starts_with("GET /v1/users/1/favorites/playlists?") && line.contains("countryCode=DE") && line.contains("limit=50")), "{seen:?}");
    }

    #[test]
    fn saved_albums_come_as_albums() {
        let (address, seen) = serve(|_| {
            let items = serde_json::json!([
                { "created": "2026-12-02", "item": { "id": 7, "title": "Seven", "cover": "a-b", "artists": [{ "id": 3, "name": "Three" }], "numberOfTracks": 9 } },
                { "created": "2026-12-01", "item": null },
            ]);
            (200, serde_json::json!({ "totalNumberOfItems": 2, "items": items }).to_string())
        });
        let saved = wait(signed_in(&address).saved(SavedKind::Album)).unwrap();
        assert_eq!(names(&saved), [("album:7", "Seven")]);
        assert_eq!(saved[0].list.creator.as_ref().unwrap().name.as_deref(), Some("Three"));
        assert!(saved[0].list.cover_url().is_some());
        let seen = seen.lock().unwrap()[0].clone();
        assert!(seen.starts_with("GET /v1/users/1/favorites/albums?") && seen.contains("order=DATE&orderDirection=DESC"), "{seen}");
    }

    #[test]
    fn saved_mixes_go_on_at_the_cursor_and_leave_videos_out() {
        let (address, seen) = serve(|line| {
            let mix = |id: &str, kind: &str| serde_json::json!({ "dateAdded": "2026-12-03", "id": id, "mixType": kind, "title": id, "subTitle": "who", "images": { "MEDIUM": { "url": "https://a.example/m" } } });
            let (items, cursor) = if line.contains("cursor=next") {
                (vec![mix("c", "DISCOVERY_MIX")], serde_json::Value::Null)
            } else {
                (vec![mix("a", "HISTORY_ALLTIME_MIX"), mix("b", "VIDEO_DAILY_MIX")], "next".into())
            };
            (200, serde_json::json!({ "items": items, "cursor": cursor }).to_string())
        });
        let saved = wait(signed_in(&address).saved(SavedKind::Mix)).unwrap();
        assert_eq!(names(&saved), [("mix:a", "a"), ("mix:c", "c")]);
        assert_eq!(saved[0].added.as_deref(), Some("2026-12-03"));
        let seen = seen.lock().unwrap().clone();
        assert_eq!(seen.len(), 2, "{seen:?}");
        assert!(seen[0].starts_with("GET /v2/favorites/mixes?") && seen[0].contains("deviceType=BROWSER"), "{seen:?}");
    }

    #[test]
    fn a_cursor_that_stays_where_it_is_ends() {
        let (address, seen) = serve(|_| (200, r#"{"items":[{"id":"a","title":"a"}],"cursor":"same"}"#.into()));
        assert!(wait(signed_in(&address).saved(SavedKind::Mix)).is_ok());
        assert_eq!(seen.lock().unwrap().len(), 2);
    }

    #[test]
    fn no_list_is_a_failure_and_an_empty_one_is_not() {
        for kind in SavedKind::ALL {
            for (body, is_list) in [("{}", false), (r#"{"items":[],"totalNumberOfItems":0,"cursor":null}"#, true)] {
                let (address, _) = serve(move |_| (200, body.into()));
                let saved = wait(signed_in(&address).saved(kind));
                assert_eq!(saved.ok().map(|saved| saved.len()), is_list.then_some(0), "{kind:?} {body}");
            }
        }
    }

    /// The requests that change something, whole.
    fn changes(uuid: &str, is_saved: bool, playlist: serde_json::Value) -> Vec<String> {
        let (address, seen) = serve_whole(move |line| match line {
            line if line.starts_with("GET /v1/playlists/") => (200, playlist.to_string()),
            line if line.starts_with("GET ") => (200, r#"{"items":[],"totalNumberOfItems":0}"#.into()),
            _ => (200, "{}".into()),
        });
        wait(signed_in(&address).set_saved(uuid, is_saved)).unwrap();
        let seen = seen.lock().unwrap().clone();
        seen.into_iter().filter(|request| !request.starts_with("GET ")).collect()
    }

    #[test]
    fn each_kind_is_saved_and_removed_in_its_own_way() {
        for (uuid, is_saved, line, form) in [
            ("p-1", true, "PUT /v2/my-collection/playlists/folders/add-favorites?folderId=root&uuids=p-1&countryCode=DE ", ""),
            ("p-1", false, "PUT /v2/my-collection/playlists/folders/remove?trns=trn:playlist:p-1&countryCode=DE ", ""),
            ("mix:0a", true, "PUT /v2/favorites/mixes/add?mixIds=0a&onArtifactNotFound=FAIL&countryCode=DE ", ""),
            ("mix:0a", false, "PUT /v2/favorites/mixes/remove?mixIds=0a&onArtifactNotFound=FAIL&countryCode=DE ", ""),
            ("album:7", true, "POST /v1/users/1/favorites/albums ", "albumIds=7&countryCode=DE"),
            ("album:7", false, "DELETE /v1/users/1/favorites/albums/7?countryCode=DE ", ""),
        ] {
            let sent = changes(uuid, is_saved, serde_json::json!({ "uuid": uuid, "creator": { "id": 0 } }));
            assert_eq!(sent.len(), 1, "{uuid} {is_saved}: {sent:?}");
            let (head, body) = sent[0].split_once("\r\n\r\n").unwrap();
            assert!(head.starts_with(line), "{uuid} {is_saved}: {head}");
            assert_eq!(body, form, "{uuid} {is_saved}");
            let head = head.to_ascii_lowercase();
            assert_eq!(head.contains("x-tidal-client-version: "), line.contains(" /v2/"), "{head}");
            assert!(!line.starts_with("PUT ") || head.contains("content-length: 0"), "{head}");
        }
    }

    #[test]
    fn followed_artists_are_read_page_by_page() {
        let (address, seen) = serve(|line| {
            let entry = |n: usize| serde_json::json!({ "created": format!("2026-12-01T00:00:00.{n:03}+0000"), "item": { "id": 100 + n, "name": format!("Band {n}"), "picture": "a-b" } });
            let items: Vec<_> = (0..120).skip(number(line, "offset")).take(number(line, "limit")).map(entry).collect();
            (200, serde_json::json!({ "limit": 50, "totalNumberOfItems": 120, "items": items }).to_string())
        });
        let saved = wait(signed_in(&address).saved(SavedKind::Artist)).unwrap();
        assert_eq!(saved.len(), 120);
        let last = &saved[119];
        assert_eq!((last.list.uuid.as_str(), last.list.title.as_str(), last.added.as_deref()), ("artist:219", "Band 119", Some("2026-12-01T00:00:00.119+0000")));
        assert_eq!(last.list.cover_url().as_deref(), Some("https://resources.tidal.com/images/a/b/320x320.jpg"));
        let seen = seen.lock().unwrap().clone();
        assert_eq!(seen.len(), 3, "{seen:?}");
        assert!(seen.iter().all(|line| line.starts_with("GET /v1/users/1/favorites/artists?") && line.contains("countryCode=DE") && line.contains("limit=50")), "{seen:?}");
    }

    #[test]
    fn an_artist_without_a_picture_is_kept() {
        let (address, _) = serve(|_| {
            let items = serde_json::json!([
                { "created": "2026-12-03", "item": { "id": 3, "name": "Cover", "picture": null, "selectedAlbumCoverFallback": "c-d" } },
                { "created": "2026-12-02", "item": { "id": 4, "name": "Neither", "picture": null } },
                { "created": "2026-12-01", "item": null },
            ]);
            (200, serde_json::json!({ "totalNumberOfItems": 3, "items": items }).to_string())
        });
        let saved = wait(signed_in(&address).saved(SavedKind::Artist)).unwrap();
        assert_eq!(names(&saved), [("artist:3", "Cover"), ("artist:4", "Neither")]);
        assert_eq!(saved.iter().map(|saved| saved.list.cover_url().is_some()).collect::<Vec<_>>(), [true, false]);
    }

    #[test]
    fn following_and_stopping_ask_for_that_artist() {
        for (is_saved, line, form) in [(true, "POST /v1/users/1/favorites/artists ", "artistIds=3&countryCode=DE"), (false, "DELETE /v1/users/1/favorites/artists/3?countryCode=DE ", "")] {
            let sent = changes("artist:3", is_saved, serde_json::Value::Null);
            assert_eq!(sent.len(), 1, "{is_saved}: {sent:?}");
            let (head, body) = sent[0].split_once("\r\n\r\n").unwrap();
            assert!(head.starts_with(line), "{is_saved}: {head}");
            assert_eq!(body, form, "{is_saved}");
        }
    }

    #[test]
    fn no_other_request_is_made_for_it() {
        for is_saved in [true, false] {
            let (address, seen) = serve(|_| (200, "{}".into()));
            wait(signed_in(&address).set_saved("artist:3", is_saved)).unwrap();
            let seen = seen.lock().unwrap().clone();
            assert_eq!(seen.len(), 1, "{is_saved}: {seen:?}");
        }
    }

    #[test]
    fn an_own_playlist_is_never_taken_out_of_the_library() {
        let of = |creator: serde_json::Value| serde_json::json!({ "uuid": "p", "title": "p", "creator": creator });
        let nobody = serde_json::json!({ "uuid": "p", "title": "p" });
        for (what, status, playlist, is_listed, may_go) in [
            ("made by the user", 200, of(serde_json::json!({ "id": 1 })), false, false),
            ("made by the user and listed", 200, of(serde_json::json!({ "id": 1 })), true, false),
            ("without a name, listed", 200, of(serde_json::json!({ "id": 0 })), true, false),
            ("made by nobody, listed", 200, nobody.clone(), true, false),
            ("not found, listed", 404, nobody.clone(), true, false),
            ("not to be read", 500, nobody.clone(), false, false),
            ("made by somebody else", 200, of(serde_json::json!({ "id": 2 })), false, true),
            ("made by TIDAL", 200, of(serde_json::json!({ "id": 0 })), false, true),
            ("deleted by whoever made it", 404, nobody, false, true),
        ] {
            let (address, seen) = serve(move |line| {
                if line.starts_with("GET /v1/playlists/p?") {
                    (status, playlist.to_string())
                } else if line.starts_with("GET /v1/users/1/playlists?") {
                    let items = if is_listed { vec![serde_json::json!({ "uuid": "p", "title": "p", "creator": { "id": 0 } })] } else { vec![] };
                    (200, serde_json::json!({ "totalNumberOfItems": items.len(), "items": items }).to_string())
                } else {
                    (200, "{}".into())
                }
            });
            let result = wait(signed_in(&address).set_saved("p", false));
            let is_sent = seen.lock().unwrap().iter().any(|line| line.starts_with("PUT "));
            assert_eq!((result.is_ok(), is_sent), (may_go, may_go), "{what}");
        }
    }

    /// Removes the playlist `o110`, whose creator is not known, with own playlists `o0`, `o1` and so on, of which
    /// TIDAL sends the first `sent`. Gives whether that worked and whether the request went out.
    fn remove_with_own(sent: usize, total: Option<usize>, status: u16, entry: fn(usize) -> serde_json::Value) -> (bool, bool) {
        let (address, seen) = serve(move |line| {
            if line.starts_with("GET /v1/playlists/") {
                (status, r#"{"uuid":"o110","title":"o110","creator":{"id":0}}"#.into())
            } else if line.starts_with("GET /v1/users/1/playlists?") {
                let items: Vec<_> = (0..sent).skip(number(line, "offset")).take(number(line, "limit")).map(entry).collect();
                (200, serde_json::json!({ "totalNumberOfItems": total, "items": items }).to_string())
            } else {
                (200, "{}".into())
            }
        });
        let result = wait(signed_in(&address).set_saved("o110", false));
        let is_sent = seen.lock().unwrap().iter().any(|line| line.starts_with("PUT "));
        (result.is_ok(), is_sent)
    }

    #[test]
    fn nothing_is_removed_if_only_a_part_of_the_own_playlists_came() {
        let own = |n: usize| serde_json::json!({ "uuid": format!("o{n}"), "title": "own", "creator": { "id": 0 } });
        let nameless = |n: usize| if n == 5 { serde_json::json!({ "title": "own" }) } else { serde_json::json!({ "uuid": format!("o{n}") }) };
        let twice = |n: usize| serde_json::json!({ "uuid": format!("o{}", n.min(98)) });
        for status in [200, 404] {
            let remove = |sent, total, entry| remove_with_own(sent, total, status, entry);
            assert_eq!(remove(60, Some(120), own), (false, false), "{status}: 60 of 120");
            assert_eq!(remove(100, None, own), (false, false), "{status}: 100 without a total");
            assert_eq!(remove(0, Some(120), own), (false, false), "{status}: 0 of 120");
            assert_eq!(remove(0, None, own), (false, false), "{status}: none, without a total");
            assert_eq!(remove(100, Some(100), nameless), (false, false), "{status}: one that does not say which");
            assert_eq!(remove(100, Some(100), twice), (false, false), "{status}: one that came twice");
            assert_eq!(remove(120, Some(120), own), (false, false), "{status}: it is on the second page");
            assert_eq!(remove(110, Some(110), own), (true, true), "{status}: all, and it is not there");
        }
    }

    #[test]
    fn nothing_is_removed_while_the_own_playlists_are_not_known() {
        let (address, seen) = serve(|line| if line.starts_with("GET /v1/playlists/") { (200, r#"{"uuid":"p","creator":{"id":0}}"#.into()) } else { (500, "{}".into()) });
        assert!(wait(signed_in(&address).set_saved("p", false)).is_err());
        assert!(!seen.lock().unwrap().iter().any(|line| line.starts_with("PUT ")));
        let mut nobody = client(&address);
        assert!(wait(nobody.set_saved("p", false)).is_err(), "without a user, nobody knows whose it is");
    }
}

#[cfg(test)]
mod playlist_tests {
    use super::test_server::{client, serve_playlist, writes, Held, Seen, VIDEOS};
    use super::*;
    use std::sync::atomic::AtomicBool;

    fn wait<T>(future: impl std::future::Future<Output = T>) -> T {
        tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(future)
    }

    fn nothing_first(_: &str, _: &Held) -> Option<u16> {
        None
    }

    fn is_change(line: &str) -> bool {
        !line.starts_with("GET ") && line.contains("/v2/")
    }

    fn songs(ids: impl IntoIterator<Item = u64>) -> Vec<Song> {
        ids.into_iter().map(|id| Song { id, is_video: id >= VIDEOS }).collect()
    }

    fn entry(name: &str) -> Entry {
        Entry { track_id: 0, item_id: Some(name.into()) }
    }

    fn ids(tracks: &[Track]) -> Vec<ItemId> {
        tracks.iter().filter_map(|track| track.item_id.clone()).collect()
    }

    fn there(held: &Held) -> Vec<String> {
        held.lock().unwrap().items.iter().map(|item| item.id.clone()).collect()
    }

    fn tracks_there(held: &Held) -> Vec<u64> {
        held.lock().unwrap().tracks()
    }

    fn page(client: &mut TidalClient) -> Vec<Track> {
        wait(client.collection_tracks("p")).unwrap().tracks
    }

    /// The ids on the page and whether it is whole.
    fn read(client: &mut TidalClient) -> (Vec<String>, bool) {
        let list = wait(client.collection_tracks("p")).unwrap();
        (ids(&list.tracks).iter().map(ToString::to_string).collect(), list.whole)
    }

    fn list_reads(seen: &Seen) -> usize {
        seen.lock().unwrap().iter().filter(|request| request.starts_with("GET /v1/playlists/p/items")).count()
    }

    /// Takes the songs at these places off the page. How they go back is told as `App` tells it.
    fn take_out(page: &mut Vec<Track>, places: &[usize]) -> (Vec<Entry>, Vec<PutBack>) {
        let (mut entries, mut runs, mut left) = (Vec::new(), Vec::new(), Vec::new());
        let mut run: Vec<crate::model::RemovedSong> = Vec::new();
        for (place, track) in std::mem::take(page).into_iter().enumerate() {
            if places.contains(&place) {
                entries.push(Entry::from(&track));
                run.push((&track).into());
                continue;
            }
            if !run.is_empty() {
                runs.push(PutBack { before: Some((&track).into()), songs: std::mem::take(&mut run) });
            }
            left.push(track);
        }
        if !run.is_empty() {
            runs.push(PutBack { before: None, songs: run });
        }
        *page = left;
        (entries, runs)
    }

    #[test]
    fn a_stuck_list_never_changes_another_song() {
        let mut seed = 7_u64;
        let mut below = |n: usize| {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            (seed >> 33) as usize % n
        };
        // (with copies)
        let start: Vec<u64> = (0..40).map(|n| n % 11).collect();
        let (address, seen, held) = serve_playlist(&start, nothing_first);
        let mut client = client(&address);
        let mut shown = page(&mut client);
        held.lock().unwrap().lag = usize::MAX;
        let mut undo: Option<(Vec<Track>, Vec<PutBack>)> = None;
        for step in 0..150 {
            let known = ids(&shown);
            match (below(3), undo.take()) {
                // the page keeps the old ids until it is read again
                (0, Some((before, runs))) => {
                    wait(client.put_back("p", &runs, &known, &mut Added::default(), &mut Vec::new())).unwrap();
                    shown = before;
                }
                (1, _) if shown.len() > 10 => {
                    let before = shown.clone();
                    let places: Vec<usize> = (0..1 + below(6)).map(|_| below(before.len())).collect();
                    let (entries, runs) = take_out(&mut shown, &places);
                    wait(client.remove_entries("p", &entries, &known, &mut 0)).unwrap();
                    undo = Some((before, runs));
                }
                _ => {
                    let song = shown.remove(below(shown.len()));
                    let to = below(shown.len() + 1);
                    let before = shown.get(to).map(Entry::from);
                    wait(client.move_entries("p", &[(&song).into()], before.as_ref(), &known, &mut 0)).unwrap();
                    shown.insert(to, song);
                }
            }
            assert_eq!(tracks_there(&held), shown.iter().map(|track| track.id).collect::<Vec<_>>(), "step {step}");
        }
        assert_eq!(list_reads(&seen), 1, "no change reads the list");
        held.lock().unwrap().old.1 = 0;
        assert_eq!(read(&mut client), (there(&held), true));
    }

    #[test]
    fn the_page_is_right_while_the_list_is_stuck() {
        let (address, _, held) = serve_playlist(&(0..250).collect::<Vec<_>>(), nothing_first);
        let mut client = client(&address);
        let known = ids(&page(&mut client));
        held.lock().unwrap().lag = usize::MAX;
        let began = Instant::now();
        wait(client.move_entries("p", &[entry("e200")], Some(&entry("e3")), &known, &mut 0)).unwrap();
        assert_eq!(read(&mut client), (there(&held), true));
        wait(client.remove_entries("p", &[entry("e1"), entry("e200")], &[], &mut 0)).unwrap();
        wait(client.clone().move_entries("p", &[entry("e2")], None, &[], &mut 0)).unwrap();
        assert_eq!(read(&mut client), (there(&held), true));
        assert!(began.elapsed() < Duration::from_secs(2), "nothing has to be waited for: {:?}", began.elapsed());

        // someone else adds a song, and that is seen before the lists are done with being old
        held.lock().unwrap().change(|kept| kept.add(&[900], None));
        held.lock().unwrap().old.1 = 0;
        assert_eq!(read(&mut client), (there(&held), true));
    }

    #[test]
    fn a_change_elsewhere_brings_no_removed_song_back() {
        let (address, _, held) = serve_playlist(&[1, 2, 3], nothing_first);
        let mut client = client(&address);
        let known = ids(&page(&mut client));
        held.lock().unwrap().change(|kept| kept.add(&[9], None));
        held.lock().unwrap().lag = usize::MAX;
        wait(client.remove_entries("p", &[entry("e2")], &known, &mut 0)).unwrap();
        // the state between the two changes
        assert_eq!(held.lock().unwrap().old.0.len(), 4);
        assert_eq!(read(&mut client), (there(&held), true));
    }

    #[test]
    fn what_tidal_lists_counts_again_after_a_while() {
        let (address, _, held) = serve_playlist(&[1, 2, 3], nothing_first);
        let mut client = client(&address);
        client.own_changes = Arc::new(OwnChanges::lasting(Duration::from_millis(300)));
        let known = ids(&page(&mut client));
        wait(client.move_entries("p", &[entry("e3")], Some(&entry("e1")), &known, &mut 0)).unwrap();
        // someone puts the song back by hand: this cannot be told from an old list
        held.lock().unwrap().change(|kept| kept.items.rotate_left(1));
        assert_eq!(read(&mut client).0, ["e3", "e1", "e2"]);
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(read(&mut client).0, ["e1", "e2", "e3"]);
    }

    #[test]
    fn a_sign_out_forgets_the_changes() {
        let (address, _, held) = serve_playlist(&[1, 2], nothing_first);
        let mut client = client(&address);
        held.lock().unwrap().lag = usize::MAX;
        wait(client.remove_entries("p", &[entry("e1")], &[], &mut 0)).unwrap();
        assert_eq!(read(&mut client).0, ["e2"]);
        client.clear_tokens();
        assert_eq!(read(&mut client).0, ["e1", "e2"]);
    }

    #[test]
    fn the_page_waits_for_songs_that_were_added() {
        let (address, seen, held) = serve_playlist(&[1, 2], nothing_first);
        held.lock().unwrap().lag = 3;
        let mut client = client(&address);
        wait(client.clone().add_songs("p", &songs([3]), &mut Added::default())).unwrap();
        assert_eq!(read(&mut client), (there(&held), true));
        assert_eq!(list_reads(&seen), 4);

        held.lock().unwrap().lag = usize::MAX;
        wait(client.add_songs("p", &songs([4]), &mut Added::default())).unwrap();
        let (began, before) = (Instant::now(), list_reads(&seen));
        assert_eq!(read(&mut client), (vec!["e1".into(), "e2".into(), "e3".into()], false));
        assert!((5..8).contains(&began.elapsed().as_secs()), "{:?}", began.elapsed());
        assert_eq!(list_reads(&seen) - before, 6);
    }

    #[test]
    fn songs_that_tidal_does_not_list_yet_are_named() {
        let (address, _, held) = serve_playlist(&[1, 2, 3], nothing_first);
        let mut client = client(&address);
        let mut shown = page(&mut client);
        let known = ids(&shown);
        let (entries, runs) = take_out(&mut shown, &[0, 1]);
        wait(client.remove_entries("p", &entries, &known, &mut 0)).unwrap();
        held.lock().unwrap().lag = usize::MAX;
        wait(client.put_back("p", &runs, &ids(&shown), &mut Added::default(), &mut Vec::new())).unwrap();
        assert_eq!(there(&held), ["e4", "e5", "e3"]);
        let list = wait(client.collection_tracks("p")).unwrap();
        assert_eq!((ids(&list.tracks), list.whole, list.missing), (vec!["e3".into()], false, vec!["e4".into(), "e5".into()]));
        held.lock().unwrap().old.1 = 0;
        let list = wait(client.collection_tracks("p")).unwrap();
        assert_eq!((list.tracks.len(), list.whole, list.missing), (3, true, vec![]));
    }

    #[test]
    fn a_list_that_came_is_shown_if_it_cannot_be_read_again() {
        for reads in [0, 1] {
            let asked = AtomicUsize::new(0);
            let (address, _, held) = serve_playlist(&[1, 2], move |line, _| (line.starts_with("GET ") && asked.fetch_add(1, Ordering::Relaxed) >= reads).then_some(500));
            held.lock().unwrap().lag = usize::MAX;
            let mut client = client(&address);
            wait(client.add_songs("p", &songs([3]), &mut Added::default())).unwrap();
            let list = wait(client.collection_tracks("p")).ok().map(|list| (list.tracks.len(), list.whole));
            assert_eq!(list, (reads == 1).then_some((2, false)));
        }
    }

    #[test]
    fn a_refused_change_leaves_what_is_known() {
        let (address, _, held) = serve_playlist(&[1, 2, 3], nothing_first);
        let mut client = client(&address);
        let known = ids(&page(&mut client));
        held.lock().unwrap().lag = usize::MAX;
        wait(client.move_entries("p", &[entry("e3")], Some(&entry("e1")), &known, &mut 0)).unwrap();
        wait(client.move_entries("p", &[entry("e9")], None, &[], &mut 0)).unwrap_err();
        assert_eq!(read(&mut client), (there(&held), true));
        wait(client.remove_entries("p", &[Entry { track_id: 1, item_id: None }], &[], &mut 0)).unwrap_err();
        assert_eq!(read(&mut client), (there(&held), true));
    }

    #[test]
    fn what_tidal_says_of_a_refusal_is_told_without_its_wrapping() {
        for (body, said) in [
            (r#"{"errors":[{"id":"1","code":"FORBIDDEN","detail":"This is not your playlist"}]}"#, "This is not your playlist"),
            (r#"{"errors":[{"detail":""}]}"#, r#"{"errors":[{"detail":""}]}"#),
            (r#"{"errors":[]}"#, r#"{"errors":[]}"#),
            ("no", "no"),
        ] {
            let (address, _) = super::test_server::serve(move |_| (403, body.into()));
            let error = wait(client(&address).add_songs("p", &songs([1]), &mut Added::default())).unwrap_err();
            assert_eq!(error.to_string(), format!("HTTP 403 Forbidden: {said}"));
        }
    }

    #[test]
    fn pages_of_two_states_are_read_again() {
        let (address, _, held) = serve_playlist(&(0..150).collect::<Vec<_>>(), nothing_first);
        let mut client = client(&address);
        let known = ids(&page(&mut client));
        // the first page is old, the second is not
        held.lock().unwrap().lag = 1;
        wait(client.move_entries("p", &[entry("e150")], Some(&entry("e1")), &known, &mut 0)).unwrap();
        assert_eq!(read(&mut client), (there(&held), true));
    }

    #[test]
    fn songs_are_added_in_parts() {
        let (address, seen, held) = serve_playlist(&(1..=20).collect::<Vec<_>>(), nothing_first);
        held.lock().unwrap().gone = vec![30, 31, 140];
        let mut added = Added::default();
        // (the first ten come again at the end)
        let order: Vec<u64> = (11..=130).chain(136..=145).chain(11..=20).collect();
        wait(client(&address).add_songs("p", &songs(order), &mut added)).unwrap();
        assert_eq!(added, Added { asked: 130, sent: 130, taken: 117, gone: 3 });
        let wanted: Vec<u64> = (1..=130).chain(136..=145).filter(|id| ![30, 31, 140].contains(id)).collect();
        assert_eq!(tracks_there(&held), wanted);
        assert_eq!((writes(&seen).len(), seen.lock().unwrap().len()), (3, 3), "nothing is read for it");
        assert!(writes(&seen)[2].ends_with(",144,145 SKIP"), "{:?}", writes(&seen));
    }

    #[test]
    fn a_video_is_added_as_one() {
        let (address, _, held) = serve_playlist(&[1], nothing_first);
        let mut client = client(&address);
        let mut added = Added::default();
        wait(client.add_songs("p", &songs([VIDEOS, 2]), &mut added)).unwrap();
        assert_eq!((added.taken, tracks_there(&held)), (2, vec![1, VIDEOS, 2]));
        let mut shown = page(&mut client);
        assert_eq!(shown.iter().map(|track| track.is_video).collect::<Vec<_>>(), [false, true, false]);

        let known = ids(&shown);
        let (entries, runs) = take_out(&mut shown, &[1]);
        wait(client.remove_entries("p", &entries, &known, &mut 0)).unwrap();
        assert_eq!(tracks_there(&held), [1, 2]);
        wait(client.put_back("p", &runs, &known, &mut added, &mut Vec::new())).unwrap();
        assert_eq!((tracks_there(&held), added.gone), (vec![1, VIDEOS, 2], 0));
    }

    #[test]
    fn the_middle_one_of_three_copies_goes_and_comes_back() {
        let (address, seen, held) = serve_playlist(&[7, 1, 7, 2, 7], nothing_first);
        let mut client = client(&address);
        held.lock().unwrap().items[2].added = "2020-02-03T04:05:06.789+0000".into();
        let mut shown = page(&mut client);
        let known = ids(&shown);
        let (entries, runs) = take_out(&mut shown, &[2]);
        let mut removed = 0;
        wait(client.remove_entries("p", &entries, &known, &mut removed)).unwrap();
        assert_eq!((there(&held), removed), (vec!["e1".into(), "e2".into(), "e4".into(), "e5".into()], 1));
        let mut back = Added::default();
        let mut names = Vec::new();
        wait(client.put_back("p", &runs, &known, &mut back, &mut names)).unwrap();
        assert_eq!(names, [("e3".into(), "e6".into())]);
        assert_eq!(there(&held), ["e1", "e2", "e6", "e4", "e5"]);
        assert_eq!(back, Added { asked: 1, sent: 1, taken: 1, gone: 0 });
        assert_eq!(held.lock().unwrap().items[2].added, "2020-02-03T04:05:06.789+0000");
        assert_eq!(writes(&seen), ["DELETE e3", "POST 7 ADD before e4"]);

        // the page still has the old id
        wait(client.remove_entries("p", &[entry("e3")], &known, &mut 0)).unwrap();
        assert_eq!(there(&held), ["e1", "e2", "e4", "e5"]);
    }

    #[test]
    fn a_block_moves_in_its_order() {
        let (address, seen, held) = serve_playlist(&(1..=60).collect::<Vec<_>>(), nothing_first);
        let mut client = client(&address);
        let block: Vec<Entry> = (10..55).map(|n| entry(&format!("e{n}"))).collect();
        let mut moved = 0;
        wait(client.move_entries("p", &block, Some(&entry("e2")), &[], &mut moved)).unwrap();
        assert_eq!((tracks_there(&held), moved), ([1].into_iter().chain(10..55).chain(2..10).chain(55..=60).collect(), 45));
        assert_eq!(writes(&seen).len(), 3);
        wait(client.move_entries("p", &block, None, &[], &mut moved)).unwrap();
        assert_eq!(tracks_there(&held), (1..10).chain(55..=60).chain(10..55).collect::<Vec<_>>());
    }

    #[test]
    fn a_move_of_or_to_what_is_gone_is_refused() {
        let (address, _, held) = serve_playlist(&[1, 2, 3], nothing_first);
        let mut client = client(&address);
        for (song, before) in [("e9", Some(entry("e1"))), ("e1", Some(entry("e9")))] {
            let error = wait(client.move_entries("p", &[entry(song)], before.as_ref(), &[], &mut 0)).unwrap_err();
            assert_eq!(error.to_string(), "The playlist was changed elsewhere");
        }
        assert_eq!(tracks_there(&held), [1, 2, 3]);
    }

    #[test]
    fn an_entry_without_an_id_changes_nothing() {
        let (address, seen, _) = serve_playlist(&[1, 2], nothing_first);
        let mut client = client(&address);
        let nameless = Entry { track_id: 1, item_id: None };
        let run = PutBack { before: Some(nameless.clone()), songs: vec![(&Track { id: 3, ..Track::default() }).into()] };
        let errors = [
            wait(client.remove_entries("p", &[entry("e2"), nameless.clone()], &[], &mut 0)).unwrap_err(),
            wait(client.move_entries("p", std::slice::from_ref(&nameless), None, &[], &mut 0)).unwrap_err(),
            wait(client.move_entries("p", &[entry("e2")], Some(&nameless), &[], &mut 0)).unwrap_err(),
            wait(client.put_back("p", &[run], &[], &mut Added::default(), &mut Vec::new())).unwrap_err(),
        ];
        for error in errors {
            assert_eq!(error.to_string(), "The playlist is still loading, try again in a moment");
        }
        assert!(seen.lock().unwrap().is_empty());
    }

    #[test]
    fn what_was_done_before_a_refusal_is_counted() {
        let refuses = |left: usize| move |line: &str, held: &Held| (is_change(line) && held.lock().unwrap().items.len() == left).then_some(429);
        let many: Vec<u64> = (1..=130).collect();
        let (address, _, held) = serve_playlist(&many, refuses(80));
        let asked: Vec<Entry> = (1..=120).map(|n| entry(&format!("e{n}"))).collect();
        let mut removed = 0;
        let error = wait(client(&address).remove_entries("p", &asked, &[], &mut removed)).unwrap_err();
        assert!(error.to_string().starts_with("HTTP 429"), "{error}");
        assert_eq!((removed, tracks_there(&held)), (50, (51..=130).collect()));

        let (address, _, _) = serve_playlist(&[1, 2], refuses(52));
        let mut added = Added::default();
        wait(client(&address).add_songs("p", &songs(3..=120), &mut added)).unwrap_err();
        assert_eq!(added, Added { asked: 118, sent: 50, taken: 50, gone: 0 });

        let (address, _, _) = serve_playlist(&[1, 2], refuses(52));
        let mut back = Added::default();
        wait(client(&address).put_back("p", &[run(Some("e2"), 101..=220)], &[], &mut back, &mut Vec::new())).unwrap_err();
        assert_eq!(back, Added { asked: 120, sent: 50, taken: 50, gone: 0 });
    }

    /// Songs with these numbers that were the entries `old101` and so on.
    fn run(before: Option<&str>, tracks: impl IntoIterator<Item = u64>) -> PutBack {
        let song = |id: u64| crate::model::RemovedSong { entry: Entry { track_id: id, item_id: Some(format!("old{id}").into()) }, is_video: id >= VIDEOS, date_added: None };
        PutBack { before: before.map(entry), songs: tracks.into_iter().map(song).collect() }
    }

    #[test]
    fn many_songs_return_in_their_order() {
        let (address, seen, held) = serve_playlist(&[1, 2], nothing_first);
        wait(client(&address).put_back("p", &[run(Some("e2"), 101..=220)], &[], &mut Added::default(), &mut Vec::new())).unwrap();
        assert_eq!(tracks_there(&held), [1].into_iter().chain(101..=220).chain([2]).collect::<Vec<_>>());
        assert_eq!(writes(&seen).len(), 3);
    }

    #[test]
    fn runs_return_next_to_each_other() {
        // each goes before a song of the next one, which has another id by then
        let runs = [run(Some("old13"), [11, 12]), run(Some("old15"), [13, 14]), run(Some("e2"), [15, 16])];
        for (gone, wanted) in [(vec![], vec![1, 11, 12, 13, 14, 15, 16, 2]), (vec![13], vec![1, 11, 12, 14, 15, 16, 2]), (vec![13, 14, 15], vec![1, 11, 12, 16, 2])] {
            let (address, _, held) = serve_playlist(&[1, 2], nothing_first);
            held.lock().unwrap().gone.clone_from(&gone);
            let mut back = Added::default();
            wait(client(&address).put_back("p", &runs, &[], &mut back, &mut Vec::new())).unwrap();
            assert_eq!(tracks_there(&held), wanted);
            assert_eq!(back, Added { asked: 6, sent: 6, taken: 6 - gone.len(), gone: gone.len() });
        }
    }

    #[test]
    fn songs_go_to_the_end_if_what_followed_them_is_gone() {
        let runs = [run(Some("e9"), [11, 12]), run(Some("e2"), [13]), run(Some("e8"), [14]), run(None, [15])];
        let (address, _, held) = serve_playlist(&[1, 2], nothing_first);
        wait(client(&address).put_back("p", &runs, &[], &mut Added::default(), &mut Vec::new())).unwrap();
        assert_eq!(tracks_there(&held), [1, 13, 2, 11, 12, 14, 15]);
    }

    #[test]
    fn an_order_that_may_be_wrong_is_not_kept() {
        let (address, _, held) = serve_playlist(&[1, 2, 3], |line, held| {
            // TIDAL makes the change, and its answer gets lost
            let mut held = held.lock().unwrap();
            (is_change(line) && held.tag == 1000).then(|| held.change(|kept| kept.items.rotate_left(1))).map(|()| 500)
        });
        let mut client = client(&address);
        let known = ids(&page(&mut client));
        wait(client.move_entries("p", &[entry("e3")], Some(&entry("e1")), &known, &mut 0)).unwrap();
        wait(client.move_entries("p", &[entry("e3")], None, &[], &mut 0)).unwrap_err();
        assert_eq!(there(&held), ["e1", "e2", "e3"]);
        assert_eq!(read(&mut client).0, there(&held));
    }

    #[test]
    fn the_order_is_kept_if_tidal_refuses_a_change() {
        for status in [401, 403, 404, 409, 412, 422, 429] {
            // the second of three requests is refused
            let changes = AtomicUsize::new(0);
            let first = move |line: &str, _: &Held| (is_change(line) && changes.fetch_add(1, Ordering::Relaxed) >= 1).then_some(status);
            let (address, _, held) = serve_playlist(&(1..=130).collect::<Vec<_>>(), first);
            let mut client = client(&address);
            let known = ids(&page(&mut client));
            held.lock().unwrap().lag = usize::MAX;
            let asked: Vec<Entry> = (1..=50).map(|n| entry(&format!("e{n}"))).collect();
            let mut moved = 0;
            wait(client.move_entries("p", &asked, None, &known, &mut moved)).unwrap_err();
            assert_eq!((moved, there(&held)[0].as_str()), (20, "e21"));
            assert_eq!(read(&mut client), (there(&held), true), "{status}");
        }
    }

    #[test]
    fn songs_added_here_go_with_a_removal_whose_answer_is_lost() {
        for status in [500, 408] {
            let changes = AtomicUsize::new(0);
            // three requests add, and TIDAL makes the second of those that remove
            let (address, _, held) = serve_playlist(&[1], move |line, held| {
                let is_lost = is_change(line) && changes.fetch_add(1, Ordering::Relaxed) == 4;
                is_lost.then(|| held.lock().unwrap().change(|kept| kept.items.retain(|item| !(52..=101).contains(&item.track)))).map(|()| status)
            });
            let mut client = client(&address);
            wait(client.add_songs("p", &songs(2..=111), &mut Added::default())).unwrap();
            let known = ids(&page(&mut client));
            let asked: Vec<Entry> = (2..=111).map(|n| entry(&format!("e{n}"))).collect();
            let mut removed = 0;
            wait(client.remove_entries("p", &asked, &known, &mut removed)).unwrap_err();
            assert_eq!((removed, held.lock().unwrap().items.len()), (50, 11));
            assert_eq!(read(&mut client), (there(&held), true), "{status}");
            // the rest was not asked for, and lists without it are still old
            held.lock().unwrap().items.truncate(1);
            assert!(!read(&mut client).1, "{status}");
        }
    }

    #[test]
    fn a_sign_in_that_runs_out_half_way_is_renewed() {
        let is_done = AtomicBool::new(false);
        let (address, _, held) = serve_playlist(&(1..=130).collect::<Vec<_>>(), move |line, held| {
            (is_change(line) && held.lock().unwrap().items.len() == 80 && !is_done.swap(true, Ordering::Relaxed)).then_some(401)
        });
        let asked: Vec<Entry> = (1..=120).map(|n| entry(&format!("e{n}"))).collect();
        wait(client(&address).remove_entries("p", &asked, &[], &mut 0)).unwrap();
        assert_eq!(tracks_there(&held), (121..=130).collect::<Vec<_>>());
    }

    #[test]
    fn a_new_name_that_is_refused_is_sent_once_more() {
        // someone else is faster, so many times
        for (times, is_told) in [(0, false), (1, false), (2, true)] {
            let tries = AtomicUsize::new(0);
            let (address, seen, _) = serve_playlist(&[1], move |line, held| {
                if line.starts_with("POST ") && tries.fetch_add(1, Ordering::Relaxed) < times {
                    held.lock().unwrap().change(|_| {});
                }
                None
            });
            let result = wait(client(&address).update_playlist("p", "Title", ""));
            assert_eq!(result.err().map(|e| e.to_string()), is_told.then(|| "The playlist was changed elsewhere".into()));
            assert_eq!(seen.lock().unwrap().len(), if times == 0 { 2 } else { 4 });
        }
    }

    #[test]
    fn a_date_is_written_as_a_request_needs_it() {
        for (date, wanted) in [
            ("2026-12-01T00:00:00.059+0000", Some("2026-12-01T00:00:00.059+00:00")),
            ("2026-12-01T00:00:00-0530", Some("2026-12-01T00:00:00-05:30")),
            ("2026-12-01T00:00:00.059+01:00", Some("2026-12-01T00:00:00.059+01:00")),
            ("2026-12-01T00:00:00Z", Some("2026-12-01T00:00:00Z")),
            ("2026-12-01T00:00:00.059GMT", None),
            ("2026-12-01T00:00:00", None),
            ("2026-12-01", None),
            ("", None),
            ("2026-12-01T00:00:00+ü0", None),
        ] {
            assert_eq!(rfc3339(date).as_deref(), wanted, "{date}");
        }
    }
}

#[cfg(test)]
mod lyrics_tests {
    use super::test_server::{client, serve};
    use super::*;

    #[test]
    fn only_a_404_means_that_a_song_has_no_lyrics() {
        for (status, is_none) in [(404, true), (500, false)] {
            let (address, _) = serve(move |_| (status, "{}".into()));
            let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
            // the id is in the address and so in every message of a failure
            let lyrics = runtime.block_on(client(&address).lyrics(140404));
            assert_eq!(lyrics.ok(), is_none.then(Lyrics::default), "{status}");
        }
    }

    #[test]
    fn a_404_of_the_token_refresh_is_not_one_of_the_lyrics() {
        let (address, seen) = serve(|line| (if line.starts_with("POST ") { 404 } else { 401 }, "{}".into()));
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        assert_eq!(runtime.block_on(client(&address).lyrics(7)).ok(), None);
        assert_eq!(seen.lock().unwrap().len(), 2, "the read and the refresh");
    }
}

#[cfg(test)]
mod live_tests {
    use super::*;

    /// The year of listening: `cargo test live_rewind -- --ignored --nocapture`.
    #[test]
    #[ignore = "needs the network and a TIDAL sign-in"]
    fn live_rewind() {
        let cfg = crate::config::Settings::load();
        let tokens = Tokens { access_token: cfg.access_token.clone(), refresh_token: cfg.refresh_token.clone(), expires_in: 0, token_type: "Bearer".into(), user_id: cfg.user_id };
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(async {
            let mut c = TidalClient::new(cfg.country_code.clone()).unwrap();
            c.set_tokens(&tokens);
            let r = c.rewind(None).await.unwrap();
            println!("year {} of {:?}: {} months, {} streams, {} artists", r.year, r.years, r.months.len(), r.streams(), r.top_artists().len());
            println!("playlists {:?}", r.playlists.iter().map(|p| &p.title).collect::<Vec<_>>());
            let without: Vec<_> = r.top_artists().into_iter().filter(|(a, _)| a.picture.is_none()).map(|(a, _)| a.name).collect();
            println!("{} artists without a picture: {without:?}", without.len());
            assert!(!r.months.is_empty() && r.top_artists().iter().all(|(a, _)| a.id != 0 && !a.name.is_empty()));
        });
    }

    /// Manual smoke test against the real API: `cargo test live -- --ignored --nocapture`.
    #[test]
    #[ignore = "needs the network and a TIDAL sign-in"]
    fn live_home_radio_collections() {
        let cfg = crate::config::Settings::load();
        let tokens = Tokens {
            access_token: cfg.access_token.clone(),
            refresh_token: cfg.refresh_token.clone(),
            expires_in: 0,
            token_type: "Bearer".into(),
            user_id: cfg.user_id,
        };
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(async {
            let mut c = TidalClient::new(cfg.country_code.clone()).unwrap();
            c.set_tokens(&tokens);
            let sections = c.home_sections().await.unwrap();
            for (t, l) in &sections {
                println!("{t}: {} -> {:?}", l.len(), l.iter().take(3).map(|p| (&p.uuid, &p.title, p.cover_url())).collect::<Vec<_>>());
            }
            let mix = &sections[0].1[0];
            let t = c.collection_tracks(&mix.uuid).await.unwrap().tracks;
            println!("mix {} tracks, first {:?}", t.len(), t.first().map(|t| (&t.title, t.artist_name())));
            let r = c.track_radio(t[0].id).await.unwrap();
            println!("radio {} first {:?}", r.len(), r.first().map(|t| &t.title));
            let a = c.collection_tracks("album:573283").await.unwrap().tracks;
            println!("album {}", a.len());
            let ar = c.collection_tracks("artist:17275").await.unwrap().tracks;
            println!("artist {}", ar.len());
            let s = c.search("eminem").await.unwrap();
            println!("search a={} ar={} pl={} t={} first album cover {:?} artists {}", s.albums.len(), s.artists.len(), s.playlists.len(), s.tracks.len(), s.albums.first().map(|a| (a.cover_url(160), a.artist_names())), s.artists.first().is_some_and(|a| a.picture_url(160).is_some()));
        });
    }
}

#[cfg(test)]
mod live {
    use super::*;

    /// Creates a throw-away playlist, sets description and cover, reads it back
    /// and deletes it: `cargo test live_playlist_edit -- --ignored --nocapture`.
    #[test]
    #[ignore = "needs the network and a TIDAL sign-in"]
    fn live_playlist_edit() {
        let cfg = crate::config::Settings::load();
        let tokens = Tokens {
            access_token: cfg.access_token.clone(),
            refresh_token: cfg.refresh_token.clone(),
            user_id: cfg.user_id,
            ..Default::default()
        };
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(async {
            let mut c = TidalClient::new(cfg.country_code.clone()).unwrap();
            c.set_tokens(&tokens);
            let uuid = c.create_playlist("oxytide api test (deleted right away)").await.unwrap();
            println!("created {uuid}");
            let result = async {
                let t = std::time::Instant::now();
                c.update_playlist(&uuid, "oxytide api test (deleted right away)", "a test description").await?;
                println!("update_playlist {:?}", t.elapsed());
                let p = c.playlist(&uuid).await?;
                println!("description now: {:?}", p.description);
                let img = std::fs::read("assets/icon.png")?;
                let t = std::time::Instant::now();
                c.set_playlist_cover(&uuid, &img).await?;
                println!("set_playlist_cover {:?}", t.elapsed());
                let cc = c.country_code.clone();
                let v1 = c.get_value(&format!("{API_URL}/playlists/{uuid}"), &[("countryCode", &cc)]).await?;
                let sq = v1.get("squareImage").and_then(Value::as_str).unwrap_or("").replace('-', "/");
                let r = c.http.get(format!("https://resources.tidal.com/images/{sq}/320x320.jpg")).send().await?;
                println!("CDN {} {:?}", r.status(), r.headers().get("content-length"));
                println!("with cover: square {sq}");
                c.remove_playlist_cover(&uuid).await?;
                let after = c.playlist(&uuid).await?;
                println!("after removal: square {:?} image {:?}", after.square_image, after.image);
                let v2 = c.openapi(reqwest::Method::GET, &format!("/playlists/{uuid}?include=coverArt"), None).await?;
                println!("V2: {}", serde_json::to_string(&v2)?);
                anyhow::Ok(())
            }
            .await;
            c.delete_playlist(&uuid).await.unwrap();
            println!("deleted {uuid}");
            result.unwrap();
        });
    }

    /// `OXYTIDE_TRACKS=1,2,3 cargo test live_tempo_and_key -- --ignored --nocapture`
    #[test]
    #[ignore = "needs the network and a TIDAL sign-in"]
    fn live_tempo_and_key() {
        let ids = std::env::var("OXYTIDE_TRACKS").expect("OXYTIDE_TRACKS: track ids, comma separated");
        let cfg = crate::config::Settings::load();
        let tokens = Tokens { access_token: cfg.access_token.clone(), refresh_token: cfg.refresh_token.clone(), user_id: cfg.user_id, ..Default::default() };
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(async {
            let mut c = TidalClient::new(cfg.country_code.clone()).unwrap();
            c.set_tokens(&tokens);
            for id in ids.split(',') {
                let id: u64 = id.trim().parse().expect("a track id");
                let track = c.get_value(&format!("{API_URL}/tracks/{id}"), &[("countryCode", &cfg.country_code)]).await.unwrap();
                println!("{id} bpm {} key {} keyScale {}", track["bpm"], track["key"], track["keyScale"]);
            }
        });
    }

    /// Creates a throw-away playlist with three liked songs, takes the middle one out, adds it
    /// again (at the end), checks each step and deletes the playlist:
    /// `cargo test live_playlist_remove -- --ignored --nocapture`.
    #[test]
    #[ignore = "needs the network and a TIDAL sign-in"]
    fn live_playlist_remove() {
        let cfg = crate::config::Settings::load();
        let tokens = Tokens { access_token: cfg.access_token.clone(), refresh_token: cfg.refresh_token.clone(), user_id: cfg.user_id, ..Default::default() };
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(async {
            let mut c = TidalClient::new(cfg.country_code.clone()).unwrap();
            c.set_tokens(&tokens);
            let liked = c.favorite_tracks(cfg.user_id.unwrap()).await.unwrap().0.tracks;
            let songs: Vec<Song> = liked.iter().take(3).map(Song::from).collect();
            let ids: Vec<u64> = songs.iter().map(|song| song.id).collect();
            assert_eq!(ids.len(), 3, "needs three liked songs");
            let uuid = c.create_playlist("oxytide api test (deleted right away)").await.unwrap();
            let result = async {
                c.add_songs(&uuid, &songs, &mut Added::default()).await?;
                let there = c.playlist_tracks(&uuid).await?.tracks;
                let before: Vec<u64> = there.iter().map(|t| t.id).collect();
                println!("in it: {before:?}");
                c.remove_entries(&uuid, &[Entry::from(&there[1])], &[], &mut 0).await?;
                let after: Vec<u64> = c.playlist_tracks(&uuid).await?.tracks.iter().map(|t| t.id).collect();
                println!("left: {after:?}");
                // a song added later goes at the end
                let mut added = Added::default();
                c.add_songs(&uuid, &songs[1..2], &mut added).await?;
                let last: Vec<u64> = c.playlist_tracks(&uuid).await?.tracks.iter().map(|t| t.id).collect();
                println!("{added:?}, now: {last:?}");
                anyhow::ensure!(before == ids && after == [ids[0], ids[2]], "unexpected result");
                anyhow::ensure!(added.taken == 1 && last == [ids[0], ids[2], ids[1]], "not added at the end");
                anyhow::Ok(())
            }
            .await;
            c.delete_playlist(&uuid).await.unwrap();
            println!("deleted the test playlist");
            result.unwrap();
        });
    }

    /// Which artist pages show the same release more than once?
    /// `cargo test live_artist_dupes -- --ignored --nocapture`.
    /// `cargo test live_hires -- --ignored --nocapture`: finds a hi-res track among the favourites,
    /// fetches its DASH stream's first segments and decodes them. Prints no addresses or tokens.
    #[test]
    #[ignore = "needs the network and a TIDAL sign-in"]
    fn live_hires_dash() {
        let _ = env_logger::builder().is_test(true).format_timestamp_millis().try_init();
        let cfg = crate::config::Settings::load();
        let tokens = Tokens {
            access_token: cfg.access_token.clone(),
            refresh_token: cfg.refresh_token.clone(),
            expires_in: 0,
            token_type: "Bearer".into(),
            user_id: cfg.user_id,
        };
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(async {
            let mut c = TidalClient::new(cfg.country_code.clone()).unwrap();
            c.set_tokens(&tokens);
            let favs = c.favorite_tracks(cfg.user_id.unwrap()).await.unwrap().0.tracks;
            for track in favs.iter().take(25) {
                let Ok(info) = c.stream_info_at(track.id, "HI_RES_LOSSLESS").await else { continue };
                println!("{}: {:?} codec {:?} {:?} bit {:?} Hz", track.id, info.audio_quality, info.codec, info.bit_depth, info.sample_rate);
                let crate::manifest::Source::Segments { media, .. } = &info.source else { continue };
                println!("  DASH: {} segments", media.len());
                let (ready, pcm) = crate::audio::decode_some(info.source.clone(), info.codec.clone(), 0.0, 48_000, 200_000).unwrap();
                let samples = pcm.len();
                println!("  decoded {samples} samples, {:.1} s long; from 60 s:", ready.duration);
                let (ready, pcm) = crate::audio::decode_some(info.source.clone(), info.codec.clone(), 60.0, 48_000, 48_000).unwrap();
                println!("  began at {:.2} s, {} samples", ready.start, pcm.len());
                assert!(pcm.len() == 96_000 && (ready.start - 60.0).abs() < 0.1);
                // the same track as one FLAC file, and in AAC
                for quality in ["LOSSLESS", "HIGH"] {
                    let info = c.stream_info_at(track.id, quality).await.unwrap();
                    let kind = if matches!(info.source, crate::manifest::Source::File(_)) { "file" } else { "segments" };
                    let t = std::time::Instant::now();
                    let (ready, pcm) = crate::audio::decode_some(info.source.clone(), info.codec.clone(), 0.0, 48_000, 4800).unwrap();
                    let first = t.elapsed();
                    let t = std::time::Instant::now();
                    let (seeked, _) = crate::audio::decode_some(info.source.clone(), info.codec.clone(), 120.0, 48_000, 4800).unwrap();
                    println!("  {quality} ({kind}, {:?}): {:.1} s, first 100 ms after {first:?}, seek to {:.2} s after {:?}", info.codec, ready.duration, seeked.start, t.elapsed());
                    assert_eq!(pcm.len(), 9600);
                    assert!((seeked.start - 120.0).abs() < 0.1);
                }
                assert!(samples > 100_000);
                return;
            }
            panic!("no hi-res DASH track among the first 25 favourites");
        });
    }

    #[test]
    #[ignore = "needs the network and a TIDAL sign-in"]
    fn live_artist_dupes() {
        let cfg = crate::config::Settings::load();
        let tokens = Tokens {
            access_token: cfg.access_token.clone(),
            refresh_token: cfg.refresh_token.clone(),
            user_id: cfg.user_id,
            ..Default::default()
        };
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(async {
            let mut c = TidalClient::new(cfg.country_code.clone()).unwrap();
            c.set_tokens(&tokens);
            for name in ["Linkin Park", "Eminem", "Taylor Swift"] {
                let found = c.search(name).await.unwrap();
                let artist = &found.artists[0];
                println!("== {} ({})", artist.name, artist.id);
                for filter in ["ALBUMS", "EPSANDSINGLES", "COMPILATIONS"] {
                    let cc = c.country_code.clone();
                    let v = c
                        .get_value(
                            &format!("{API_URL}/artists/{}/albums", artist.id),
                            &[("countryCode", &cc), ("filter", filter), ("limit", "100")],
                        )
                        .await
                        .unwrap();
                    let items = v.get("items").and_then(Value::as_array).cloned().unwrap_or_default();
                    println!("-- {filter}: {} items (totalNumberOfItems {:?})", items.len(), v.get("totalNumberOfItems"));
                    let mut seen: std::collections::HashMap<String, Vec<String>> = std::collections::HashMap::new();
                    for a in &items {
                        let title = a.get("title").and_then(Value::as_str).unwrap_or("").to_lowercase();
                        seen.entry(title).or_default().push(format!(
                            "id={} type={} tracks={} explicit={} q={} date={}",
                            a.get("id").unwrap_or(&Value::Null),
                            a.get("type").unwrap_or(&Value::Null),
                            a.get("numberOfTracks").unwrap_or(&Value::Null),
                            a.get("explicit").unwrap_or(&Value::Null),
                            a.get("audioQuality").unwrap_or(&Value::Null),
                            a.get("releaseDate").unwrap_or(&Value::Null),
                        ));
                    }
                    for (title, list) in seen.iter().filter(|(_, l)| l.len() > 1).take(2) {
                        println!("   DUP {title}: {} entries", list.len());
                    }
                    let deduped = c.artist_albums(artist.id, filter).await.unwrap();
                    let mut titles: Vec<(String, String)> = deduped
                        .iter()
                        .map(|a| (a.title.to_lowercase().split_whitespace().collect::<Vec<_>>().join(" "), a.kind.clone().unwrap_or_default()))
                        .collect();
                    let before = titles.len();
                    titles.sort();
                    titles.dedup();
                    println!("   after dedupe: {} items for {} raw, {} distinct titles", before, items.len(), titles.len());
                    assert_eq!(before, titles.len());
                }
            }
        });
    }
}

#[cfg(test)]
mod history_tests {
    use super::parse_history_mix;
    use serde_json::json;

    #[test]
    fn listening_history_mixes_become_playlists() {
        let month = json!({"type": "MIX", "data": {"type": "HISTORY_MONTHLY_MIX", "id": "008f", "mixDate": "2026-11",
            "titleTextInfo": {"text": "November 2026"},
            "mixImages": [{"size": "SMALL", "url": "s"}, {"size": "MEDIUM", "url": "m"}]}});
        let (date, p) = parse_history_mix(&month).unwrap();
        assert_eq!((date.as_str(), p.uuid.as_str(), p.title.as_str(), p.square_image.as_deref()), ("2026-11", "mix:008f", "November 2026", Some("m")));
        let year = json!({"type": "MIX", "data": {"type": "HISTORY_YEARLY_MIX", "id": "0094", "mixDate": "2026", "titleTextInfo": {"text": "2026"}}});
        assert_eq!(parse_history_mix(&year).unwrap().1.title, "Rewind 2026");
        // other mixes and other items are not part of it
        assert!(parse_history_mix(&json!({"type": "MIX", "data": {"type": "TRACK_MIX", "id": "1"}})).is_none());
        assert!(parse_history_mix(&json!({"type": "PLAYLIST", "data": {}})).is_none());
    }
}
