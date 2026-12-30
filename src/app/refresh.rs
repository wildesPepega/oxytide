//! Changes made in another TIDAL client: now and then a cheap look, and a list is loaded only if it
//! has changed.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::playlist_edit::Undo;
use super::selection::RowKey;
use super::{list_rows, App, ListOrder, Sight, LIKED_UUID};
use crate::model::{Brake, Entry, ItemId, LikedStamp, Playlist, Track};
use crate::net::Cmd;

/// A window that is looked at again is checked at once, but not after every switch back and forth.
const WOKEN: Duration = Duration::from_secs(15);
const EVERY: Duration = Duration::from_secs(60);
const SLOWEST: Duration = Duration::from_secs(10 * 60);
/// An answer that has not come for so long never will.
const LOST: Duration = Duration::from_secs(5 * 60);
/// From a load of the liked songs that brought nothing new to the next one for new numbers.
const APART: Duration = Duration::from_secs(5 * 60);
/// What is saved changes seldom, and each look takes three requests, or more for a large library.
const SAVED_EVERY: Duration = Duration::from_secs(5 * 60);
const SAVED_WOKEN: Duration = Duration::from_secs(60);
/// The list of the user's playlists, where a list is named by its id.
pub(super) const PLAYLISTS: &str = "playlists";
/// What is saved to the library besides songs.
pub(super) const SAVED: &str = "saved";

/// The songs of a playlist that can be used without asking. What is kept plays from disk at once; what
/// was only cached before a change that has been seen since is not taken.
pub(super) fn known_tracks(cached: Option<Vec<Track>>, kept: Option<Vec<Track>>, is_stale: bool) -> Option<Vec<Track>> {
    let known = match kept {
        // (an empty cache is not to hide what is on the disk)
        Some(kept) => cached.filter(|cached| !cached.is_empty()).or(Some(kept)),
        None => cached.filter(|_| !is_stale),
    };
    known.filter(|tracks| !tracks.is_empty())
}

/// What a playlist looks like in the list of playlists: another one means other songs.
type State = (Option<String>, Option<u32>, Option<u32>);

fn state(playlist: &Playlist) -> State {
    (playlist.last_updated.clone(), playlist.number_of_tracks, playlist.number_of_videos)
}

pub(super) fn length(playlist: &Playlist) -> u32 {
    playlist.number_of_tracks.unwrap_or(0) + playlist.number_of_videos.unwrap_or(0)
}

/// When one of the three things was last looked at.
struct Watched {
    asked: Instant,
    every: Duration,
    woken: Duration,
    /// What is shown may be wrong.
    is_unsure: bool,
    failures: u32,
    quiet_until: Option<Instant>,
}

impl Watched {
    fn new(now: Instant, every: Duration, woken: Duration) -> Self {
        Self { asked: now, every, woken, is_unsure: false, failures: 0, quiet_until: None }
    }

    fn is_due(&self, now: Instant, is_woken: bool) -> bool {
        if self.quiet_until.is_some_and(|until| now < until) {
            return false;
        }
        let since = now.saturating_duration_since(self.asked);
        let (every, failures) = if self.is_unsure { (EVERY, self.failures.saturating_sub(1)) } else { (self.every, self.failures) };
        since >= (every * (1 << failures.min(8))).min(SLOWEST) || is_woken && self.failures == 0 && since >= self.woken
    }

    fn answered(&mut self) {
        self.failures = 0;
    }

    fn failed(&mut self) {
        self.failures += 1;
    }

    /// TIDAL wants no more requests for a while.
    fn refused(&mut self) {
        self.quiet_until = Some(self.asked + crate::envelope::REFUSED);
    }
}

/// The rows of the open list as they were drawn last, if it is scrolled into its songs.
pub(super) struct Seen {
    pub uuid: String,
    /// The first row that can be seen.
    pub row: usize,
    /// From one row to the next.
    pub pitch: f32,
    /// Of the page's scroll area.
    pub offset: f32,
}

/// What is known of the lists, by their ids ("liked", "playlists", "saved" or a playlist's).
pub(super) struct Refresh {
    liked: Watched,
    playlists: Watched,
    saved: Watched,
    /// Whether the window could be seen, and had the focus, at the last look.
    was: (bool, bool),
    /// The liked songs as TIDAL sent them last, and what they were then.
    songs: Arc<Vec<Track>>,
    stamp: Option<LikedStamp>,
    /// The number of the newest request under way, and since when. At most one is made on its own;
    /// its answer says whether another is needed.
    under_way: HashMap<String, (u64, Instant)>,
    /// The number of the newest answer taken.
    taken: HashMap<String, u64>,
    /// The number of the last own change that touched the list.
    changed: HashMap<String, u64>,
    /// Playlists that are no longer as their songs were loaded.
    stale: HashSet<String>,
    /// Lists that did not come with all of their songs the last time.
    partial: HashSet<String>,
    /// How many songs were removed here since the last list of playlists, less those put back. That is no news.
    removed: HashMap<String, i64>,
    /// What a playlist has changed from and to, until its songs are loaded.
    news: HashMap<String, (State, State)>,
    /// The states of a playlist that a load has brought nothing new for.
    idle_states: HashMap<String, Vec<State>>,
    brake: Brake,
    held_until: Option<Instant>,
    /// Numbers that one load has brought nothing new for.
    once: Vec<LikedStamp>,
    /// Playlists whose songs lag behind their count: what they were for, and when they are loaded once
    /// more.
    again: HashMap<String, (State, Option<Instant>)>,
    pub seen: Option<Seen>,
    /// Songs of the open list that were moved since it came. What becomes of their moves is not known.
    moved: HashSet<ItemId>,
    /// How far the page has to scroll to keep its rows where they are.
    shift: f32,
}

impl Refresh {
    pub fn new(now: Instant) -> Self {
        Self {
            liked: Watched::new(now, EVERY, WOKEN),
            playlists: Watched::new(now, EVERY, WOKEN),
            saved: Watched::new(now, SAVED_EVERY, SAVED_WOKEN),
            was: (true, true),
            songs: Arc::default(),
            stamp: None,
            under_way: HashMap::new(),
            taken: HashMap::new(),
            changed: HashMap::new(),
            stale: HashSet::new(),
            partial: HashSet::new(),
            removed: HashMap::new(),
            news: HashMap::new(),
            idle_states: HashMap::new(),
            brake: Brake::default(),
            held_until: None,
            once: Vec::new(),
            again: HashMap::new(),
            seen: None,
            moved: HashSet::new(),
            shift: 0.0,
        }
    }

    /// What failed for lack of a connection says nothing about the next look.
    pub fn back_online(&mut self) {
        for watched in [&mut self.liked, &mut self.playlists, &mut self.saved] {
            watched.failures = 0;
        }
    }

    pub fn is_stale(&self, uuid: &str) -> bool {
        self.stale.contains(uuid)
    }

    fn is_under_way(&self, what: &str, now: Instant) -> bool {
        self.under_way.get(what).is_some_and(|&(_, since)| now < since + LOST)
    }

    /// Whether TIDAL is still to say what is in this list.
    pub fn is_awaited(&self, uuid: &str) -> bool {
        self.is_under_way(uuid, Instant::now())
    }

    /// Whether the list may have songs that are not known here, for all that TIDAL has said. A request that is still under
    /// way got no answer.
    pub fn is_in_doubt(&self, uuid: &str) -> bool {
        let is_short = self.again.get(uuid).is_some_and(|(_, due)| due.is_some());
        is_short || self.is_stale(uuid) || self.partial.contains(uuid) || self.under_way.contains_key(uuid)
    }

    pub fn came(&mut self, uuid: &str, is_whole: bool) {
        if is_whole {
            self.partial.remove(uuid);
        } else {
            self.partial.insert(uuid.to_string());
        }
    }

    fn sent(&mut self, what: &str, number: u64, now: Instant) {
        self.under_way.insert(what.to_string(), (number, now));
    }

    /// An answer has come. False if a newer one has overtaken it.
    pub fn arrived(&mut self, what: &str, asked: u64) -> bool {
        if self.under_way.get(what).is_some_and(|&(number, _)| number <= asked) {
            self.under_way.remove(what);
        }
        let taken = self.taken.entry(what.to_string()).or_default();
        let is_newest = asked >= *taken;
        *taken = asked.max(*taken);
        is_newest
    }

    /// A load that was asked for by hand, or at the start.
    pub fn loading(&mut self, uuid: &str, number: u64) {
        self.sent(uuid, number, Instant::now());
        self.stale.remove(uuid);
    }

    pub fn load_failed(&mut self, uuid: &str) {
        self.under_way.remove(uuid);
        if uuid == LIKED_UUID {
            self.liked.failed();
        } else {
            self.stale.insert(uuid.to_string());
        }
    }

    /// True if a change made here is still to be looked for: the request that has failed was older.
    pub fn check_failed(&mut self, what: &str, is_refused: bool) -> bool {
        let number = self.under_way.remove(what).map(|(number, _)| number);
        match what {
            LIKED_UUID => self.liked.failed(),
            PLAYLISTS => self.playlists.failed(),
            SAVED => self.saved.failed(),
            uuid => {
                self.stale.insert(uuid.to_string());
                self.playlists.failed();
            }
        }
        if is_refused {
            self.liked.refused();
            self.playlists.refused();
            self.saved.refused();
        }
        !is_refused && number.is_some_and(|number| self.changed.get(what).is_some_and(|&last| last > number))
    }

    /// Every kind of what is saved has come.
    pub fn saved_loaded(&mut self) {
        self.saved.answered();
        self.saved.is_unsure = false;
    }

    /// The library may show a change that TIDAL has not taken.
    pub fn saved_unknown(&mut self) {
        self.saved.is_unsure = true;
    }

    pub fn liked_unchanged(&mut self) {
        self.liked.answered();
    }

    /// The numbers are new and the list is not. The list may only be behind them, so there is one
    /// more load for them, later; after that they are taken for its own.
    pub fn liked_nothing_new(&mut self, stamp: LikedStamp) {
        self.liked.answered();
        if self.once.contains(&stamp) {
            self.brake.idle.push(stamp);
            self.stamp = Some(stamp);
        } else {
            self.once.push(stamp);
        }
        self.brake.held = Some(stamp);
        self.held_until = Some(self.liked.asked + APART);
    }

    fn release_brake(&mut self) {
        self.brake = Brake::default();
        self.held_until = None;
        self.once.clear();
    }

    pub fn liked_loaded(&mut self, songs: Arc<Vec<Track>>, stamp: Option<LikedStamp>) {
        self.liked.answered();
        if !songs.iter().map(|t| t.id).eq(self.songs.iter().map(|t| t.id)) {
            self.release_brake();
        }
        (self.songs, self.stamp) = (songs, stamp);
    }

    /// What TIDAL has of the hearts is not known: the next look loads them.
    pub fn forget_stamp(&mut self) {
        self.stamp = None;
    }

    /// So that the next check finds nothing new. If the write fails, the list is loaded again anyway.
    pub fn unliked(&mut self, id: u64) {
        let Some(stamp) = &mut self.stamp else { return };
        let before = self.songs.len();
        Arc::make_mut(&mut self.songs).retain(|song| song.id != id);
        if self.songs.len() < before {
            stamp.total = stamp.total.saturating_sub((before - self.songs.len()) as u64);
            stamp.newest = self.songs.first().map(|song| song.id);
        }
    }

    /// `is_same`: the songs are those that were there before. `is_short`: they are not as many as the
    /// list of playlists says.
    pub fn songs_loaded(&mut self, uuid: &str, is_same: bool, is_short: bool) {
        if uuid == LIKED_UUID {
            return;
        }
        self.playlists.failures = 0;
        let Some((from, to)) = self.news.remove(uuid) else { return };
        if is_short && self.again.get(uuid).is_none_or(|(state, _)| *state != to) {
            self.again.insert(uuid.to_string(), (to.clone(), Some(self.playlists.asked + APART)));
            self.news.insert(uuid.to_string(), (from, to));
        } else if is_same {
            self.idle_states.entry(uuid.to_string()).or_default().extend([from, to]);
        } else {
            self.idle_states.remove(uuid);
        }
    }

    /// TIDAL does not list all songs yet: the next look loads them again, whatever it finds.
    pub fn songs_missing(&mut self, uuid: &str) {
        self.playlists.failures = 0;
        self.stale.insert(uuid.to_string());
    }

    /// The second load of a playlist that was short is due.
    fn wake_short_lists(&mut self) {
        for (uuid, (_, due)) in &mut self.again {
            if due.is_some_and(|due| self.playlists.asked >= due) {
                *due = None;
                self.stale.insert(uuid.clone());
            }
        }
    }

    pub fn playlists_loaded(&mut self, before: &[Playlist], now: &[Playlist]) {
        let before: HashMap<&str, &Playlist> = before.iter().map(|p| (p.uuid.as_str(), p)).collect();
        // The first list after a removal here is the one that says it.
        let removed = std::mem::take(&mut self.removed);
        for playlist in now {
            let Some(old) = before.get(playlist.uuid.as_str()) else { continue };
            let (from, to) = (state(old), state(playlist));
            let is_news = match removed.get(&playlist.uuid) {
                Some(&gone) => i64::from(length(playlist)) != (i64::from(length(old)) - gone).max(0),
                None => from != to,
            };
            if is_news && !self.idle_states.get(&playlist.uuid).is_some_and(|idle| idle.contains(&to)) {
                self.stale.insert(playlist.uuid.clone());
                self.news.insert(playlist.uuid.clone(), (from, to));
            }
        }
    }

    /// The open list has come with all its songs.
    pub fn moves_are_known(&mut self) {
        self.moved.clear();
    }

    /// The offset that keeps the rows of the open list where they are, once after they have changed. The page has grown
    /// by `grows` above them.
    pub fn take_scroll(&mut self, open: Option<&str>, grows: f32) -> Option<f32> {
        let shift = std::mem::take(&mut self.shift);
        // another page is drawn: the list keeps its offset, whatever its songs are when it is opened again
        self.seen.take_if(|seen| Some(seen.uuid.as_str()) != open);
        self.seen.as_ref().filter(|_| shift != 0.0).map(|seen| (seen.offset + shift + grows).max(0.0))
    }

    pub fn scrolled_to(&mut self, open: Option<&str>, offset: f32) {
        if let Some(seen) = self.seen.as_mut().filter(|seen| Some(seen.uuid.as_str()) == open) {
            seen.offset = offset;
        }
    }

    /// Takes in where the new songs of an open list have moved the rows that are seen.
    pub fn keep_place(&mut self, uuid: &str, old: &[Track], new: &[Track], filter: &str, order: ListOrder) {
        let Some(seen) = self.seen.as_mut().filter(|seen| seen.uuid == uuid) else { return };
        // a cache of an older version has no ids
        let has_ids = old.iter().chain(new).all(|track| track.item_id.is_some());
        // a song can be in a list more than once
        let keys = |tracks: &[Track], rows: &[usize]| {
            let mut count: HashMap<u64, usize> = HashMap::new();
            let mut key = |track: &Track| {
                let nth = count.entry(track.id).or_default();
                *nth += 1;
                if has_ids { RowKey::of(track, *nth) } else { RowKey::Copy { track_id: track.id, nth: *nth } }
            };
            rows.iter().map(|&i| key(&tracks[i])).collect::<Vec<_>>()
        };
        let before = keys(old, &list_rows(old, filter, order, uuid == LIKED_UUID));
        let after = keys(new, &list_rows(new, filter, order, uuid == LIKED_UUID));
        let after: HashMap<RowKey, usize> = after.into_iter().enumerate().map(|(row, key)| (key, row)).collect();
        // a song that goes back to where it was does not take the page along
        let is_moved = |key: &RowKey| matches!(key, RowKey::Entry(id) if self.moved.contains(id));
        let stays = before.iter().enumerate().skip(seen.row).filter(|(_, key)| !is_moved(key)).find_map(|(was, key)| Some((was, *after.get(key)?)));
        if let Some((was, is)) = stays {
            self.shift += (is as f32 - was as f32) * seen.pitch;
            seen.row = (seen.row + is).saturating_sub(was);
        }
    }
}

impl App {
    /// The songs of the open list were `before`.
    pub(super) fn keep_place(&mut self, before: &[Track]) {
        if let Some(open) = &self.open_playlist {
            self.refresh.keep_place(&open.uuid, before, &open.tracks, &self.list_filter, self.list_order);
        }
    }

    /// A removal made here that TIDAL has taken: saved songs and the cache follow at once.
    pub(super) fn removed_here(&mut self, uuid: &str, entries: Vec<Entry>) {
        // liked again meanwhile
        if uuid == LIKED_UUID && entries.iter().any(|entry| self.liked_ids.contains(&entry.track_id)) {
            return;
        }
        self.downloads.take_out(super::collection_kind(uuid), uuid, &entries);
        self.net.send(Cmd::UncacheSongs { uuid: uuid.to_string(), entries });
    }

    /// Looks whether the liked songs or the playlists have changed, if it is time to.
    pub(super) fn check_for_changes(&mut self, now: Instant) {
        let is_seen = self.egui_ctx.is_some() && !self.window_hidden && self.sight != Sight::Hidden;
        let is_focused = is_seen && self.sight == Sight::Full;
        let was = std::mem::replace(&mut self.refresh.was, (is_seen, is_focused));
        if !is_seen || self.offline || self.user.is_none() {
            return;
        }
        let is_woken = !was.0 || is_focused && !was.1;
        if self.refresh.liked.is_due(now, is_woken) && !self.refresh.is_under_way(LIKED_UUID, now) {
            self.check_liked(now);
        }
        // a playlist that comes in above an open menu of another one closes it
        let has_menu = self.egui_ctx.as_ref().is_some_and(super::pieces::shows_context_menu);
        if !has_menu && self.refresh.playlists.is_due(now, is_woken) && !self.refresh.is_under_way(PLAYLISTS, now) {
            self.check_playlists(now);
        }
        if !has_menu && self.refresh.saved.is_due(now, is_woken) && !self.refresh.is_under_way(SAVED, now) {
            self.check_saved(now);
        }
    }

    fn check_saved(&mut self, now: Instant) {
        if self.net.send(Cmd::CheckSaved) {
            self.refresh.saved.asked = now;
            self.refresh.sent(SAVED, self.net.sent(), now);
        }
    }

    pub(super) fn ask_again_for_saved(&mut self) {
        let now = Instant::now();
        if !self.refresh.is_under_way(SAVED, now) {
            self.check_saved(now);
        }
    }

    fn check_liked(&mut self, now: Instant) {
        let brake = if self.refresh.held_until.is_some_and(|until| now < until) {
            self.refresh.brake.clone()
        } else {
            Brake { held: None, ..self.refresh.brake.clone() }
        };
        if self.net.send(Cmd::CheckLiked { known: self.refresh.stamp, songs: self.refresh.songs.clone(), brake }) {
            self.refresh.liked.asked = now;
            self.refresh.sent(LIKED_UUID, self.net.sent(), now);
        }
    }

    pub(super) fn check_playlists(&mut self, now: Instant) {
        if self.net.send(Cmd::CheckPlaylists) {
            self.refresh.playlists.asked = now;
            self.refresh.sent(PLAYLISTS, self.net.sent(), now);
        }
    }

    /// A look at the liked songs after an own change; if a request is under way, its answer will tell.
    pub(super) fn look_at_liked(&mut self) {
        let now = Instant::now();
        if !self.refresh.is_under_way(LIKED_UUID, now) {
            self.check_liked(now);
        }
    }

    /// Sends what changes something in the account, and notes which answers it makes old. False if it was not sent.
    pub(super) fn send_change(&mut self, cmd: Cmd) -> bool {
        let touched: Vec<String> = match &cmd {
            Cmd::SetLiked { .. } => vec![LIKED_UUID.into()],
            Cmd::SetSaved { .. } => vec![SAVED.into()],
            _ => cmd.changed_playlist().into_iter().chain([PLAYLISTS]).map(String::from).collect(),
        };
        let removed = match &cmd {
            Cmd::RemoveFromPlaylist { uuid, entries, .. } => Some((uuid.clone(), entries.len() as i64)),
            Cmd::PutBack { uuid, runs, .. } => Some((uuid.clone(), -(runs.iter().map(|run| run.songs.len()).sum::<usize>() as i64))),
            _ => None,
        };
        let moved: Vec<ItemId> = match &cmd {
            Cmd::MoveInPlaylist { entries, .. } => entries.iter().filter_map(|entry| entry.item_id.clone()).collect(),
            _ => Vec::new(),
        };
        if !self.net.send(cmd) {
            return false;
        }
        self.refresh.moved.extend(moved);
        if touched.iter().any(|what| what == PLAYLISTS) {
            self.playlist_step = None;
            self.toast_undoes.take_if(|undo| matches!(undo, Undo::Playlist(_)));
        }
        if let Some((uuid, count)) = removed {
            *self.refresh.removed.entry(uuid).or_default() += count;
        }
        for what in touched {
            if what == LIKED_UUID {
                self.refresh.release_brake();
            }
            self.refresh.idle_states.remove(&what);
            self.refresh.changed.insert(what, self.net.sent());
        }
        true
    }

    /// The answer was asked for before the last own change of this list: it may undo it.
    pub(super) fn is_outdated(&self, what: &str, asked: u64) -> bool {
        self.refresh.changed.get(what).is_some_and(|&last| asked < last)
    }

    /// Loads a list of songs again if it is in use, else when it is opened.
    pub(super) fn look_again(&mut self, uuid: &str) {
        self.refresh.stale.insert(uuid.to_string());
        self.ask_again_for_songs(uuid);
    }

    /// In place of an outdated list of songs, unless a newer request is under way already.
    pub(super) fn ask_again_for_songs(&mut self, uuid: &str) {
        let now = Instant::now();
        if self.refresh.is_under_way(uuid, now) {
            return;
        }
        let is_open = self.open_playlist.as_ref().is_some_and(|open| open.uuid == uuid);
        let is_awaited = self.pending.iter().any(|(pl, _)| pl.uuid == uuid) || self.open_playlist.as_ref().is_some_and(|open| open.uuid == uuid && open.loading);
        if is_awaited {
            self.request_collection(uuid);
        } else if uuid == LIKED_UUID {
            self.check_liked(now);
        } else if is_open || self.downloads.collection(super::collection_kind(uuid), uuid).is_some() {
            self.reload(uuid.to_string());
        }
    }

    pub(super) fn ask_again_for_playlists(&mut self) {
        let now = Instant::now();
        if !self.refresh.is_under_way(PLAYLISTS, now) {
            self.check_playlists(now);
        }
    }

    /// Loads a list again that is in use as it was, without a word if that fails.
    pub(super) fn reload_beside(&mut self, uuid: &str) {
        if !self.refresh.is_under_way(uuid, Instant::now()) {
            self.reload(uuid.to_string());
        }
    }

    fn reload(&mut self, uuid: String) {
        if self.net.send(Cmd::RefreshPlaylist { uuid: uuid.clone() }) {
            self.refresh.stale.remove(&uuid);
            self.refresh.sent(&uuid, self.net.sent(), Instant::now());
        }
    }

    /// After a new list of playlists: the open one is loaded again if it has changed.
    pub(super) fn reload_open_playlist(&mut self) {
        self.refresh.wake_short_lists();
        let open = self.open_playlist.as_ref().map(|open| &open.uuid);
        let is_stale = |uuid: &&String| self.refresh.is_stale(uuid) && self.playlists.iter().any(|p| p.uuid == **uuid);
        match open.filter(is_stale).cloned() {
            Some(uuid) if !self.refresh.is_under_way(&uuid, Instant::now()) => self.reload(uuid),
            Some(_) => {}
            None => self.refresh.playlists.failures = 0,
        }
    }

    #[cfg(test)]
    fn age_checks(&mut self, by: Duration) {
        for watched in [&mut self.refresh.liked, &mut self.refresh.playlists, &mut self.refresh.saved] {
            watched.asked = watched.asked.checked_sub(by).unwrap();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    use eframe::egui::{self, Event, Modifiers, MouseWheelUnit, PointerButton};

    use super::super::test_app::{song, Drawn, TestApp};
    use super::super::{order_of, ListOrder, ListSort, PlAction, View, LIKED_UUID};
    use super::known_tracks;
    use crate::model::{Entry, LikedStamp, Playlist, SavedKind, Song, Track};
    use crate::net::change_tests::Wire;
    use crate::net::{Cmd, Ev};
    use crate::tidal::test_server::{serve, serve_bodies, Seen};

    const MINUTE: Duration = Duration::from_secs(60);

    /// What TIDAL has.
    struct There {
        liked: Vec<u64>,
        lists: Vec<Playlist>,
        songs: HashMap<String, Vec<u64>>,
    }

    fn list(uuid: &str, updated: &str, count: u32) -> Playlist {
        Playlist { uuid: uuid.into(), title: uuid.into(), number_of_tracks: Some(count), last_updated: Some(updated.into()), ..Default::default() }
    }

    impl There {
        /// `count` liked songs, the newest first, and one playlist of two songs. (Ids from 1000 on, so that
        /// none is the title of a song of the queue.)
        fn new(count: u64) -> Self {
            Self {
                liked: (1000..1000 + count).rev().collect(),
                lists: vec![list("Morning", "monday", 2)],
                songs: HashMap::from([("Morning".to_string(), vec![500, 501])]),
            }
        }

        fn stamp(&self) -> LikedStamp {
            LikedStamp { newest: self.liked.first().copied(), total: self.liked.len() as u64 }
        }

        fn liked_answer(&self, asked: u64) -> Ev {
            Ev::PlaylistTracks { uuid: LIKED_UUID.into(), tracks: self.liked.iter().map(|&id| song(id)).collect(), stamp: Some(self.stamp()), whole: true, missing: Vec::new(), asked }
        }

        fn songs_answer(&self, uuid: &str, asked: u64) -> Ev {
            let ids = self.songs.get(uuid).cloned().unwrap_or_default();
            Ev::PlaylistTracks { uuid: uuid.into(), tracks: ids.into_iter().map(song).collect(), stamp: None, whole: true, missing: Vec::new(), asked }
        }

        /// Answers what the app has asked for and says what that was.
        fn answer(&self, test: &mut TestApp) -> Vec<String> {
            let mut asked = Vec::new();
            let n = test.app.net.sent();
            while let Ok(cmd) = test.commands.try_recv() {
                let (what, answer) = match cmd {
                    Cmd::LoadFavorites => ("load liked".to_string(), self.liked_answer(n)),
                    Cmd::CheckLiked { known, .. } if known == Some(self.stamp()) => ("check liked".into(), Ev::LikedUnchanged(n)),
                    Cmd::CheckLiked { .. } => ("check liked".into(), self.liked_answer(n)),
                    Cmd::CheckPlaylists => ("check lists".into(), Ev::Playlists(self.lists.clone(), n)),
                    Cmd::LoadPlaylist { uuid } => (format!("load {uuid}"), self.songs_answer(&uuid, n)),
                    Cmd::RefreshPlaylist { uuid } => (format!("reload {uuid}"), self.songs_answer(&uuid, n)),
                    _ => continue,
                };
                asked.push(what);
                test.events.send(answer).unwrap();
            }
            test.app.handle_net_events();
            asked
        }
    }

    fn removed(uuid: &str, ids: &[u64]) -> Ev {
        let entries = ids.iter().map(|&track_id| Entry { track_id, item_id: None }).collect();
        Ev::Removed { uuid: uuid.into(), title: uuid.into(), entries, number: 1 }
    }

    /// The app with what is there loaded, and the time the checks count from.
    fn started(there: &There) -> (TestApp, Instant) {
        let mut test = TestApp::new(egui::vec2(1080.0, 720.0));
        test.app.playlists.clone_from(&there.lists);
        test.app.request_collection(LIKED_UUID);
        there.answer(&mut test);
        (test, Instant::now())
    }

    fn check(test: &mut TestApp, there: &There, at: Instant) -> Vec<String> {
        test.app.check_for_changes(at);
        let mut asked = there.answer(test);
        // what an answer made the app ask for
        asked.extend(there.answer(test));
        asked
    }

    /// The names of what the app has asked for, without answering.
    fn asked(test: &mut TestApp) -> Vec<String> {
        std::iter::from_fn(|| test.commands.try_recv().ok())
            .filter_map(|cmd| match cmd {
                Cmd::LoadFavorites => Some("load liked".to_string()),
                Cmd::CheckLiked { .. } => Some("check liked".into()),
                Cmd::CheckPlaylists => Some("check lists".into()),
                Cmd::LoadPlaylist { uuid } => Some(format!("load {uuid}")),
                Cmd::RefreshPlaylist { uuid } => Some(format!("reload {uuid}")),
                _ => None,
            })
            .collect()
    }

    fn open(test: &mut TestApp, there: &There, uuid: &str) {
        let pl = there.lists.iter().find(|p| p.uuid == uuid).cloned().unwrap_or_else(|| list(uuid, "", 0));
        test.app.open_playlist_from(&pl);
        there.answer(test);
    }

    fn open_ids(test: &TestApp) -> Vec<u64> {
        test.app.open_playlist.as_ref().unwrap().tracks.iter().map(|t| t.id).collect()
    }

    #[test]
    fn a_list_is_in_doubt_until_all_of_it_has_come() {
        let mut there = There::new(3);
        let (mut test, start) = started(&there);
        open(&mut test, &there, "Morning");
        assert!(!test.app.refresh.is_in_doubt("Morning"));
        there.lists = vec![list("Morning", "tuesday", 3)];
        assert_eq!(check(&mut test, &there, start + MINUTE), ["check liked", "check lists", "reload Morning"]);
        assert!(test.app.refresh.is_in_doubt("Morning"), "two of three songs");
        assert_eq!(check(&mut test, &there, start + 10 * MINUTE), ["check liked", "check lists", "reload Morning"]);
        assert!(!test.app.refresh.is_in_doubt("Morning"), "the same songs again, so the count is wrong");

        let long_ago = Instant::now().checked_sub(super::LOST).unwrap();
        test.app.refresh.sent("Morning", test.app.net.sent(), long_ago);
        assert!(!test.app.refresh.is_awaited("Morning") && test.app.refresh.is_in_doubt("Morning"), "no answer has come");
    }

    #[test]
    fn songs_put_on_top_leave_the_liked_songs_in_no_doubt() {
        let (mut test, _) = started(&There::new(3));
        let mut is_in_doubt_after = |ids: &[u64], total| {
            let stamp = Some(LikedStamp { newest: ids.first().copied(), total });
            let tracks = ids.iter().map(|&id| song(id)).collect();
            test.events.send(Ev::PlaylistTracks { uuid: LIKED_UUID.into(), tracks, stamp, whole: false, missing: Vec::new(), asked: test.app.net.sent() }).unwrap();
            test.app.handle_net_events();
            test.app.refresh.is_in_doubt(LIKED_UUID)
        };
        assert!(is_in_doubt_after(&[1002, 1001, 1000], 4), "one is left out");
        assert!(!is_in_doubt_after(&[2000, 1002, 1001, 1000], 4), "on top of the known ones, which were all");
    }

    #[test]
    fn nothing_changed_loads_no_list() {
        let there = There::new(3);
        let (mut test, start) = started(&there);
        open(&mut test, &there, "Morning");
        assert_eq!(check(&mut test, &there, start + MINUTE / 2), Vec::<String>::new());
        assert_eq!(check(&mut test, &there, start + MINUTE), ["check liked", "check lists"]);
        assert_eq!(check(&mut test, &there, start + 2 * MINUTE), ["check liked", "check lists"]);
        assert!(test.app.toast.is_none());
    }

    #[test]
    fn a_song_liked_elsewhere_shows_up_after_a_minute() {
        let mut there = There::new(3);
        let (mut test, start) = started(&there);
        open(&mut test, &there, LIKED_UUID);
        test.app.queue = test.app.open_playlist.as_ref().unwrap().tracks.to_vec();
        let queue: Vec<u64> = test.app.queue.iter().map(|t| t.id).collect();
        there.liked.insert(0, 2000);
        check(&mut test, &there, start + MINUTE);
        assert_eq!(open_ids(&test), [2000, 1002, 1001, 1000]);
        assert!(test.app.liked_ids.contains(&2000));
        assert_eq!(test.app.liked_count, Some(4));
        assert_eq!(test.app.queue.iter().map(|t| t.id).collect::<Vec<_>>(), queue);
        assert!(test.app.toast.is_none() && !test.app.open_playlist.as_ref().unwrap().loading);
        // and the next check compares with what is shown now
        assert_eq!(check(&mut test, &there, start + 2 * MINUTE), ["check liked", "check lists"]);
    }

    #[test]
    fn a_song_that_was_unliked_elsewhere_goes() {
        let mut there = There::new(3);
        let (mut test, start) = started(&there);
        open(&mut test, &there, LIKED_UUID);
        there.liked.remove(1);
        check(&mut test, &there, start + MINUTE);
        assert_eq!(open_ids(&test), [1002, 1000]);
        assert!(!test.app.liked_ids.contains(&1001));
        assert_eq!(test.app.liked_count, Some(2));
    }

    #[test]
    fn the_window_that_gets_the_focus_looks_at_once() {
        for minimized in [false, true] {
            for (age, looks) in [(10, false), (20, true)] {
                let there = There::new(3);
                let (mut test, _) = started(&there);
                test.viewport.focused = Some(false);
                test.viewport.minimized = Some(minimized);
                test.frame(vec![]);
                test.app.age_checks(Duration::from_secs(age));
                test.frame(vec![]);
                assert_eq!(asked(&mut test), Vec::<String>::new(), "no news: {minimized} {age}");
                test.viewport.focused = Some(true);
                test.viewport.minimized = Some(false);
                test.frame(vec![]);
                let looked = asked(&mut test);
                assert_eq!(looked == ["check liked", "check lists"], looks, "{minimized} {age}: {looked:?}");
                assert_eq!(looked.is_empty(), !looks, "{looked:?}");
            }
        }
    }

    #[test]
    fn a_window_that_can_be_seen_again_looks_without_the_focus() {
        let there = There::new(3);
        let (mut test, _) = started(&there);
        test.viewport.focused = Some(false);
        test.app.is_covered = Some(true);
        test.frame(vec![]);
        test.app.age_checks(Duration::from_secs(20));
        assert_eq!(asked(&mut test), Vec::<String>::new());
        test.app.is_covered = Some(false);
        test.frame(vec![]);
        assert_eq!(asked(&mut test), ["check liked", "check lists"]);
    }

    #[test]
    fn hidden_offline_and_signed_out_ask_nothing() {
        for case in ["minimized", "covered", "in the tray", "without a window", "offline", "signed out", "without focus"] {
            let there = There::new(3);
            let (mut test, start) = started(&there);
            match case {
                "minimized" => {
                    test.viewport.minimized = Some(true);
                    test.viewport.focused = Some(false);
                }
                "covered" => test.app.is_covered = Some(true),
                "offline" => test.app.offline = true,
                "signed out" => test.app.user = None,
                "without focus" => test.viewport.focused = Some(false),
                _ => {}
            }
            if case == "offline" {
                test.app.offline_probe = start + 1000 * MINUTE;
            }
            test.frame(vec![]);
            test.app.window_hidden = case == "in the tray";
            if case == "without a window" {
                test.app.closing_to_tray = true;
                test.app.detach();
            }
            asked(&mut test);
            let looked = check(&mut test, &there, start + 10 * MINUTE);
            assert_eq!(looked.is_empty(), case != "without focus", "{case}: {looked:?}");
        }
    }

    #[test]
    fn an_hour_is_sixty_looks_at_each() {
        let there = There::new(250);
        let (mut test, start) = started(&there);
        open(&mut test, &there, "Morning");
        let mut all = Vec::new();
        for second in 1..=3600 {
            all.extend(check(&mut test, &there, start + Duration::from_secs(second)));
        }
        let count = |what: &str| all.iter().filter(|asked| *asked == what).count();
        assert_eq!((count("check liked"), count("check lists"), all.len()), (60, 60, 120));
    }

    /// The seconds in an hour at which something is asked, with `answer` to everything.
    fn times(refused: bool) -> Vec<u64> {
        let there = There::new(3);
        let (mut test, start) = started(&there);
        let mut times = Vec::new();
        for second in 1..=3600 {
            test.app.check_for_changes(start + Duration::from_secs(second));
            for what in asked(&mut test) {
                let what = match what.as_str() {
                    "check liked" => LIKED_UUID,
                    "check lists" => "playlists",
                    other => panic!("{other}"),
                };
                if what == LIKED_UUID {
                    times.push(second);
                }
                test.events.send(Ev::CheckFailed { what: what.into(), is_refused: refused }).unwrap();
            }
            test.app.handle_net_events();
        }
        assert!(test.app.toast.is_none());
        times
    }

    /// The seconds in an hour at which what is saved is looked at, with this answer to each look.
    fn saved_times(answer: impl Fn(u64) -> Ev) -> Vec<u64> {
        let (mut test, start) = started(&There::new(3));
        let mut times = Vec::new();
        for second in 1..=3600 {
            test.app.check_for_changes(start + Duration::from_secs(second));
            while let Ok(cmd) = test.commands.try_recv() {
                if matches!(cmd, Cmd::CheckSaved) {
                    times.push(second);
                    test.events.send(answer(test.app.net.sent())).unwrap();
                }
            }
            test.app.handle_net_events();
        }
        assert!(test.app.toast.is_none());
        times
    }

    #[test]
    fn what_is_saved_is_looked_at_every_five_minutes() {
        let all = |asked| Ev::Saved(SavedKind::ALL.map(|kind| (kind, Vec::new())).into(), asked);
        assert_eq!(saved_times(all), (1..=12).map(|n| n * 300).collect::<Vec<u64>>());
        let failed = |is_refused| move |_| Ev::CheckFailed { what: "saved".into(), is_refused };
        assert_eq!(saved_times(failed(false)), [300, 900, 1500, 2100, 2700, 3300]);
        assert_eq!(saved_times(failed(true)), [300, 1200, 2100, 3000]);
    }

    #[test]
    fn a_refusal_of_what_is_saved_holds_back_the_others() {
        let (mut test, start) = started(&There::new(3));
        test.app.check_for_changes(start + 5 * MINUTE);
        assert_eq!(asked(&mut test), ["check liked", "check lists"]);
        for event in [Ev::LikedUnchanged(test.app.net.sent()), Ev::Playlists(Vec::new(), test.app.net.sent()), Ev::CheckFailed { what: "saved".into(), is_refused: true }] {
            test.events.send(event).unwrap();
        }
        test.app.handle_net_events();
        test.app.check_for_changes(start + 7 * MINUTE);
        assert_eq!(asked(&mut test), Vec::<String>::new());
    }

    #[test]
    fn what_is_saved_is_looked_at_when_the_window_is_and_not_while_it_is_hidden() {
        for (age, looks) in [(20, 0), (50, 0), (61, 1)] {
            let (mut test, _) = started(&There::new(3));
            test.viewport.focused = Some(false);
            test.app.is_covered = Some(true);
            test.frame(vec![]);
            test.app.age_checks(Duration::from_secs(age));
            test.frame(vec![]);
            let count = |test: &mut TestApp| std::iter::from_fn(|| test.commands.try_recv().ok()).filter(|cmd| matches!(cmd, Cmd::CheckSaved)).count();
            assert_eq!(count(&mut test), 0);
            test.app.is_covered = Some(false);
            test.viewport.focused = Some(true);
            test.frame(vec![]);
            assert_eq!(count(&mut test), looks, "{age}");
        }
    }

    #[test]
    fn a_failed_look_after_two_changes_is_repeated_after_a_minute() {
        let (mut test, start) = started(&There::new(3));
        let list = |uuid: &str| Playlist { uuid: uuid.into(), ..Default::default() };
        test.app.set_saved(list("mix:1"), true);
        let first = test.app.net.sent();
        test.app.set_saved(list("mix:2"), true);
        // the first one fails, what is read back is older than the second one, and the look in its place fails too
        test.events.send(Ev::Saved(vec![(SavedKind::Mix, Vec::new())], first)).unwrap();
        test.app.handle_net_events();
        test.events.send(Ev::CheckFailed { what: "saved".into(), is_refused: false }).unwrap();
        test.app.handle_net_events();
        while test.commands.try_recv().is_ok() {}
        let next = (1..=900).find(|&second| {
            test.app.check_for_changes(start + Duration::from_secs(second));
            std::iter::from_fn(|| test.commands.try_recv().ok()).any(|cmd| matches!(cmd, Cmd::CheckSaved))
        });
        assert!(next.is_some_and(|second| (60..65).contains(&second)), "{next:?}");
    }

    #[test]
    fn a_change_that_could_not_be_read_back_is_looked_for_soon() {
        let (mut test, start) = started(&There::new(3));
        test.events.send(Ev::SavedUnknown).unwrap();
        test.app.handle_net_events();
        let mut looks = Vec::new();
        for minute in 1..=12 {
            test.app.check_for_changes(start + minute * MINUTE);
            while let Ok(cmd) = test.commands.try_recv() {
                if matches!(cmd, Cmd::CheckSaved) {
                    looks.push(minute);
                    let all = SavedKind::ALL.map(|kind| (kind, Vec::new())).into();
                    test.events.send(Ev::Saved(all, test.app.net.sent())).unwrap();
                }
            }
            test.app.handle_net_events();
        }
        assert_eq!(looks, [1, 6, 11], "and then as before");
    }

    #[test]
    fn after_failures_the_wait_grows_to_ten_minutes() {
        let times = times(false);
        let waits: Vec<u64> = times.windows(2).map(|pair| pair[1] - pair[0]).collect();
        assert_eq!((times[0], &waits[..]), (60, &[120, 240, 480, 600, 600, 600, 600][..]));
    }

    #[test]
    fn a_refusal_is_quiet_for_a_quarter_of_an_hour() {
        let times = times(true);
        assert_eq!(times, [60, 960, 1860, 2760]);
    }

    #[test]
    fn a_refusal_of_one_holds_back_both_even_with_the_focus() {
        let there = There::new(3);
        let (mut test, start) = started(&there);
        test.app.check_for_changes(start + MINUTE);
        asked(&mut test);
        test.events.send(Ev::LikedUnchanged(test.app.net.sent())).unwrap();
        test.events.send(Ev::CheckFailed { what: "playlists".into(), is_refused: true }).unwrap();
        test.app.handle_net_events();
        test.viewport.focused = Some(false);
        test.frame(vec![]);
        test.app.age_checks(10 * MINUTE);
        test.viewport.focused = Some(true);
        test.frame(vec![]);
        assert_eq!(asked(&mut test), Vec::<String>::new());
    }

    #[test]
    fn nothing_is_asked_twice_while_an_answer_is_out() {
        let there = There::new(3);
        let (mut test, start) = started(&there);
        test.app.check_for_changes(start + MINUTE);
        assert_eq!(asked(&mut test), ["check liked", "check lists"]);
        test.app.check_for_changes(start + 3 * MINUTE);
        assert_eq!(asked(&mut test), Vec::<String>::new());
        // an answer that never comes does not end the checks
        test.app.check_for_changes(start + 7 * MINUTE);
        assert_eq!(asked(&mut test), ["check liked", "check lists"]);
    }

    #[test]
    fn a_list_on_its_way_is_not_checked() {
        let there = There::new(3);
        let (mut test, start) = started(&there);
        test.app.request_collection(LIKED_UUID);
        asked(&mut test);
        test.app.check_for_changes(start + MINUTE);
        assert_eq!(asked(&mut test), ["check lists"]);
        test.events.send(there.liked_answer(test.app.net.sent())).unwrap();
        test.app.handle_net_events();
        test.app.check_for_changes(start + 2 * MINUTE);
        assert_eq!(asked(&mut test), ["check liked"]);
    }

    #[test]
    fn an_older_answer_does_not_take_a_heart_back() {
        let there = There::new(3);
        for command in ["a check", "a load"] {
            let (mut test, start) = started(&there);
            if command == "a check" {
                test.app.check_for_changes(start + MINUTE);
            } else {
                test.app.request_collection(LIKED_UUID);
            }
            asked(&mut test);
            let before = test.app.net.sent();
            test.app.set_liked(2000, true);
            asked(&mut test);
            test.events.send(there.liked_answer(before)).unwrap();
            test.app.handle_net_events();
            assert!(test.app.liked_ids.contains(&2000), "{command}");
            assert_eq!(test.app.liked_count, Some(4), "{command}");
            // asked for again, and what comes now counts
            let again = asked(&mut test);
            assert_eq!(again, ["check liked"], "{command}");
            let n = test.app.net.sent();
            test.events.send(there.liked_answer(n)).unwrap();
            test.app.handle_net_events();
            assert!(!test.app.liked_ids.contains(&2000), "{command}");
        }
    }

    #[test]
    fn an_older_answer_does_not_bring_back_what_was_taken_out() {
        let there = There::new(3);
        let (mut test, start) = started(&there);
        open(&mut test, &there, "Morning");
        test.app.check_for_changes(start + MINUTE);
        asked(&mut test);
        let before = test.app.net.sent();
        test.app.remove_from_playlist(&[0]);
        asked(&mut test);
        test.events.send(there.songs_answer("Morning", before)).unwrap();
        test.app.handle_net_events();
        assert_eq!(open_ids(&test), [501]);
        assert_eq!(asked(&mut test), ["reload Morning"]);
    }

    #[test]
    fn an_older_answer_does_not_bring_back_a_deleted_playlist() {
        let there = There::new(3);
        let (mut test, start) = started(&there);
        test.app.check_for_changes(start + MINUTE);
        asked(&mut test);
        let before = test.app.net.sent();
        test.app.delete_playlist("Morning".into());
        asked(&mut test);
        test.events.send(Ev::Playlists(there.lists.clone(), before)).unwrap();
        test.app.handle_net_events();
        assert!(test.app.playlists.is_empty());
        assert_eq!(asked(&mut test), ["check lists"]);
    }

    #[test]
    fn a_look_taken_while_a_playlist_filled_is_not_the_last_one() {
        for is_answered in [true, false] {
            let mut there = There::new(3);
            let (mut test, start) = started(&there);
            test.app.send_change(Cmd::ImportCreate { title: "Evening".into(), songs: vec![Song::from(&song(500)), Song::from(&song(501))] });
            asked(&mut test);
            there.lists.push(list("Evening", "monday", 100));
            test.app.check_for_changes(start + MINUTE);
            if is_answered {
                there.answer(&mut test);
            } else {
                asked(&mut test);
            }
            there.lists[1] = list("Evening", "monday", 300);
            test.events.send(Ev::PlaylistsChanged).unwrap();
            test.app.handle_net_events();
            assert!(there.answer(&mut test).contains(&"check lists".to_string()), "answered: {is_answered}");
            let count = test.app.playlists.iter().find(|playlist| playlist.uuid == "Evening").and_then(|playlist| playlist.number_of_tracks);
            assert_eq!(count, Some(300), "answered: {is_answered}");
        }
        let (mut test, _) = started(&There::new(3));
        test.app.user = None;
        test.events.send(Ev::PlaylistsChanged).unwrap();
        test.app.handle_net_events();
        assert_eq!(asked(&mut test), Vec::<String>::new(), "nobody is signed in");
    }

    #[test]
    fn every_change_of_the_account_outdates_older_answers() {
        let there = There::new(3);
        let add = |test: &mut TestApp| test.app.apply_track_action(song(9), super::super::TrackAction::AddToPlaylist { uuid: "Morning".into(), title: "Morning".into() });
        let (mut test, _) = started(&there);
        let before = test.app.net.sent();
        add(&mut test);
        asked(&mut test);
        test.events.send(there.songs_answer("Morning", before)).unwrap();
        test.events.send(Ev::Playlists(Vec::new(), before)).unwrap();
        test.app.handle_net_events();
        assert_eq!(test.app.playlists.len(), 1);
        // a list that the change does not touch is not held up
        assert!(!test.app.is_outdated("Evening", before));
        assert!(test.app.is_outdated("Morning", before) && !test.app.is_outdated("Morning", before + 1));
    }

    #[test]
    fn a_changed_own_playlist_that_is_open_is_loaded_again() {
        for how in ["its date", "its number of songs", "nothing"] {
            let mut there = There::new(3);
            let (mut test, start) = started(&there);
            open(&mut test, &there, "Morning");
            there.songs.get_mut("Morning").unwrap().push(502);
            match how {
                "its date" => there.lists[0].last_updated = Some("tuesday".into()),
                "its number of songs" => there.lists[0].number_of_tracks = Some(3),
                _ => {}
            }
            let looked = check(&mut test, &there, start + MINUTE);
            if how == "nothing" {
                assert_eq!((looked.len(), open_ids(&test)), (2, vec![500, 501]));
            } else {
                assert_eq!(looked, ["check liked", "check lists", "reload Morning"], "{how}");
                assert_eq!(open_ids(&test), [500, 501, 502], "{how}");
                assert_eq!(check(&mut test, &there, start + 2 * MINUTE).len(), 2, "{how}");
            }
        }
    }

    #[test]
    fn the_sidebar_follows_and_another_one_s_playlist_is_left_alone() {
        let mut there = There::new(3);
        let (mut test, start) = started(&there);
        open(&mut test, &there, "theirs");
        there.lists[0].title = "Early".into();
        there.lists[0].number_of_tracks = Some(7);
        there.lists.push(list("Night", "today", 1));
        assert_eq!(check(&mut test, &there, start + MINUTE), ["check liked", "check lists"]);
        let shown: Vec<(&str, Option<u32>)> = test.app.playlists.iter().map(|p| (p.title.as_str(), p.number_of_tracks)).collect();
        assert_eq!(shown, [("Early", Some(7)), ("Night", Some(1))]);
    }

    #[test]
    fn a_reload_that_fails_is_silent_and_tried_again() {
        let mut there = There::new(3);
        let (mut test, start) = started(&there);
        open(&mut test, &there, "Morning");
        there.lists[0].last_updated = Some("tuesday".into());
        there.songs.get_mut("Morning").unwrap().push(502);
        test.app.check_for_changes(start + MINUTE);
        there.answer(&mut test);
        assert_eq!(asked(&mut test), ["reload Morning"]);
        test.events.send(Ev::CheckFailed { what: "Morning".into(), is_refused: false }).unwrap();
        test.app.handle_net_events();
        assert!(test.app.toast.is_none());
        assert_eq!(open_ids(&test), [500, 501]);
        assert!(check(&mut test, &there, start + 2 * MINUTE).iter().all(|what| what != "check lists"), "it waits longer");
        let looked = check(&mut test, &there, start + 4 * MINUTE);
        assert!(looked.contains(&"reload Morning".into()), "{looked:?}");
        assert_eq!(open_ids(&test), [500, 501, 502]);
    }

    #[test]
    fn an_own_removal_is_not_loaded_twice() {
        let mut there = There::new(3);
        let (mut test, start) = started(&there);
        open(&mut test, &there, "Morning");
        test.app.remove_from_playlist(&[0]);
        asked(&mut test);
        // the worker answers a removal with the songs and then the lists
        there.songs.get_mut("Morning").unwrap().remove(0);
        there.lists[0] = list("Morning", "tuesday", 1);
        let n = test.app.net.sent();
        test.events.send(there.songs_answer("Morning", n)).unwrap();
        test.events.send(Ev::Playlists(there.lists.clone(), n)).unwrap();
        test.app.handle_net_events();
        assert_eq!(asked(&mut test), Vec::<String>::new());
        assert_eq!(check(&mut test, &there, start + MINUTE), ["check liked", "check lists"]);
    }

    #[test]
    fn what_is_known_of_a_playlist_without_asking() {
        let ids = |tracks: Option<Vec<crate::model::Track>>| tracks.map(|tracks| tracks.iter().map(|t| t.id).collect::<Vec<_>>());
        let list = |id| Some(vec![song(id)]);
        assert_eq!(ids(known_tracks(list(1), None, false)), Some(vec![1]));
        // only cached, and TIDAL has another one by now
        assert_eq!(ids(known_tracks(list(1), None, true)), None);
        assert_eq!(ids(known_tracks(list(1), list(2), true)), Some(vec![1]));
        assert_eq!(ids(known_tracks(None, list(2), true)), Some(vec![2]));
        assert_eq!(ids(known_tracks(Some(Vec::new()), None, false)), None);
    }

    #[test]
    fn kept_liked_songs_follow_and_a_failed_check_takes_none() {
        let mut there = There::new(3);
        let (mut test, start) = started(&there);
        test.app.downloads.sign_in(1);
        let songs = there.liked.iter().map(|&id| song(id)).collect();
        test.app.keep_collection(LIKED_UUID, "Liked Songs", None, songs);
        let kept = |test: &TestApp| test.app.downloads.collection("liked", LIKED_UUID).unwrap().tracks.iter().map(|t| t.id).collect::<Vec<_>>();
        test.app.check_for_changes(start + MINUTE);
        asked(&mut test);
        test.events.send(Ev::CheckFailed { what: LIKED_UUID.into(), is_refused: false }).unwrap();
        test.app.handle_net_events();
        assert_eq!(kept(&test), [1002, 1001, 1000]);
        there.liked.insert(0, 2000);
        check(&mut test, &there, start + 10 * MINUTE);
        assert_eq!(kept(&test), [2000, 1002, 1001, 1000]);
    }

    #[test]
    fn an_own_unlike_leaves_the_next_check_nothing_to_load() {
        let mut there = There::new(5);
        let (mut test, start) = started(&there);
        // one that was liked since the list was loaded is not in what is known
        for gone in [there.liked[0], there.liked[2], 9999] {
            test.app.set_liked(gone, false);
            there.liked.retain(|&id| id != gone);
        }
        asked(&mut test);
        test.app.check_for_changes(start + MINUTE);
        let sent = std::iter::from_fn(|| test.commands.try_recv().ok()).find_map(|cmd| match cmd {
            Cmd::CheckLiked { known, songs, .. } => Some((known, songs.iter().map(|t| t.id).collect::<Vec<_>>())),
            _ => None,
        });
        assert_eq!(sent, Some((Some(there.stamp()), there.liked.clone())));
    }

    #[test]
    fn kept_liked_songs_follow_an_own_unlike() {
        let mut there = There::new(3);
        let (mut test, start) = started(&there);
        test.app.downloads.sign_in(1);
        let songs = there.liked.iter().map(|&id| song(id)).collect();
        test.app.keep_collection(LIKED_UUID, "Liked Songs", None, songs);
        test.app.set_liked(1001, false);
        there.liked.retain(|&id| id != 1001);
        test.events.send(removed(LIKED_UUID, &[1001])).unwrap();
        test.app.handle_net_events();
        let kept: Vec<u64> = test.app.downloads.collection("liked", LIKED_UUID).unwrap().tracks.iter().map(|t| t.id).collect();
        assert_eq!(kept, [1002, 1000]);
        assert_eq!(check(&mut test, &there, start + MINUTE), ["check liked", "check lists"]);
    }

    #[test]
    fn an_answer_after_signing_out_changes_nothing() {
        let there = There::new(3);
        let (mut test, _) = started(&there);
        test.app.logout();
        let n = test.app.net.sent();
        test.events.send(there.liked_answer(n)).unwrap();
        test.events.send(Ev::Playlists(there.lists.clone(), n)).unwrap();
        test.app.handle_net_events();
        assert!(test.app.liked_ids.is_empty() && test.app.playlists.is_empty() && test.app.liked_count.is_none());
    }

    #[test]
    fn a_connection_that_is_back_ends_the_long_wait() {
        let there = There::new(3);
        let (mut test, start) = started(&there);
        for minute in [1, 3, 7, 15] {
            test.app.check_for_changes(start + minute * MINUTE);
            asked(&mut test);
            test.events.send(Ev::CheckFailed { what: LIKED_UUID.into(), is_refused: false }).unwrap();
            test.events.send(Ev::CheckFailed { what: "playlists".into(), is_refused: false }).unwrap();
            test.app.handle_net_events();
        }
        test.events.send(Ev::Offline).unwrap();
        test.events.send(Ev::Home(Vec::new())).unwrap();
        test.app.handle_net_events();
        assert_eq!(check(&mut test, &there, start + 16 * MINUTE), ["check liked", "check lists"]);
    }

    #[test]
    fn signing_in_at_the_start_does_not_forget_an_own_like() {
        let there = There::new(3);
        let (mut test, _) = started(&there);
        test.app.request_collection(LIKED_UUID);
        asked(&mut test);
        let before = test.app.net.sent();
        test.app.set_liked(2000, true);
        test.events.send(Ev::LoggedIn { user_id: 1, user_name: "Alex".into(), picture: None, country_code: "US".into() }).unwrap();
        test.events.send(there.liked_answer(before)).unwrap();
        test.app.handle_net_events();
        assert!(test.app.liked_ids.contains(&2000));
    }

    #[test]
    fn a_change_of_details_that_failed_hides_no_later_news() {
        let mut there = There::new(3);
        let (mut test, start) = started(&there);
        open(&mut test, &there, "Morning");
        test.app.send_change(Cmd::EditPlaylist { uuid: "Morning".into(), title: "Dawn".into(), description: String::new(), cover: None, remove_cover: false });
        asked(&mut test);
        let n = test.app.net.sent();
        test.events.send(Ev::Playlists(there.lists.clone(), n)).unwrap();
        test.app.handle_net_events();
        there.lists[0].last_updated = Some("tuesday".into());
        there.songs.get_mut("Morning").unwrap().push(502);
        check(&mut test, &there, start + MINUTE);
        assert_eq!(open_ids(&test), [500, 501, 502]);
    }

    #[test]
    fn an_old_answer_for_a_list_that_was_left_holds_up_no_check() {
        let mut there = There::new(3);
        let (mut test, start) = started(&there);
        open(&mut test, &there, "Morning");
        there.lists[0].last_updated = Some("tuesday".into());
        test.app.check_for_changes(start + MINUTE);
        there.answer(&mut test);
        assert_eq!(asked(&mut test), ["reload Morning"]);
        let before = test.app.net.sent();
        test.app.remove_from_playlist(&[0]);
        test.app.open_playlist = None;
        asked(&mut test);
        test.events.send(there.songs_answer("Morning", before)).unwrap();
        test.app.handle_net_events();
        assert_eq!(check(&mut test, &there, start + 2 * MINUTE), ["check liked", "check lists"]);
    }

    #[test]
    fn the_lists_are_not_looked_at_under_an_open_menu() {
        let there = There::new(3);
        let (mut test, start) = started(&there);
        test.frame(vec![]);
        let title = test.frame(vec![]).texts("Morning")[0];
        let nav = test.app.rects.places.iter().find(|(name, _)| name == "nav").unwrap().1.center().x;
        test.press(egui::pos2(nav, title.center().y), PointerButton::Secondary);
        assert!(test.frame(vec![]).contains("Add to queue"));
        asked(&mut test);
        assert_eq!(check(&mut test, &there, start + MINUTE), ["check liked"]);
    }

    fn wheel(test: &mut TestApp, up: f32) -> Drawn {
        test.frame(vec![Event::PointerMoved(egui::pos2(560.0, 400.0))]);
        test.frame(vec![Event::MouseWheel { unit: MouseWheelUnit::Point, delta: egui::vec2(0.0, up), modifiers: Modifiers::NONE }]);
        for _ in 0..30 {
            test.frame(vec![]);
        }
        test.frame(vec![])
    }

    /// Where the titles of the songs from 1000 on stand, top down.
    fn titles(drawn: &Drawn) -> Vec<(u64, f32)> {
        let mut titles: Vec<(u64, f32)> = (1000..1200).chain(2000..2010).flat_map(|id| drawn.texts(&format!("Song {id}")).into_iter().map(move |rect| (id, rect.top()))).collect();
        titles.sort_by(|a, b| a.1.total_cmp(&b.1));
        titles
    }

    /// The liked songs, open and drawn.
    fn shown(there: &There) -> (TestApp, Instant) {
        let (mut test, start) = started(there);
        test.app.view = View::Playlists;
        open(&mut test, there, LIKED_UUID);
        test.frame(vec![]);
        test.frame(vec![]);
        (test, start)
    }

    #[test]
    fn a_song_added_above_does_not_move_what_is_seen() {
        for (change, sort, filter) in [
            ("on top", ListSort::Original.into(), ""),
            ("two on top", ListSort::Original.into(), ""),
            ("one above gone", ListSort::Original.into(), ""),
            ("the top rows gone", ListSort::Original.into(), ""),
            ("on top", ListSort::Title.into(), ""),
            ("on top", ListOrder { by: ListSort::Title, is_reversed: true }, ""),
            ("on top", ListSort::Added.into(), ""),
            ("on top", ListOrder { by: ListSort::Added, is_reversed: true }, ""),
            ("on top", ListSort::Original.into(), "song 1"),
        ] {
            let mut there = There::new(80);
            let (mut test, start) = shown(&there);
            test.app.list_order = sort;
            test.app.list_filter = filter.into();
            let before = titles(&wheel(&mut test, -900.0));
            assert!(before.len() > 4, "{change} {sort:?}: {before:?}");
            let (top, at) = before[1];
            match change {
                "on top" if sort == ListSort::Title.into() => there.liked.insert(0, 100),
                "on top" if !filter.is_empty() => there.liked.insert(0, 1999),
                "on top" => there.liked.insert(0, 2000),
                "two on top" => drop(there.liked.splice(0..0, [2001, 2000])),
                "one above gone" => drop(there.liked.remove(1)),
                // the first title in view and the row above it, a sliver of which is still in view
                _ => there.liked.retain(|&id| id != before[0].0 && id != before[0].0 + 1),
            }
            check(&mut test, &there, start + MINUTE);
            assert_eq!(test.app.open_playlist.as_ref().unwrap().tracks.len() as u64, there.stamp().total);
            test.frame(vec![]);
            let after = titles(&test.frame(vec![]));
            let now = after.iter().find(|(id, _)| *id == top).unwrap_or_else(|| panic!("{change} {sort:?} {filter}: {top} is gone: {after:?}"));
            assert!((now.1 - at).abs() < 1.0, "{change} {sort:?} {filter}: {top} was at {at}, is at {}", now.1);
            assert_eq!((test.app.list_order, test.app.list_filter.as_str()), (sort, filter));
        }
    }

    #[test]
    fn a_list_read_from_its_start_shows_the_new_song() {
        let mut there = There::new(80);
        let (mut test, start) = shown(&there);
        let before = titles(&test.frame(vec![]));
        there.liked.insert(0, 2000);
        check(&mut test, &there, start + MINUTE);
        test.frame(vec![]);
        let after = titles(&test.frame(vec![]));
        assert_eq!(after[0], (2000, before[0].1));
    }

    #[test]
    fn a_list_opened_again_is_where_it_was_left() {
        let mut there = There::new(80);
        let (mut test, _) = shown(&there);
        let left = titles(&wheel(&mut test, -900.0));
        test.app.go_home();
        test.frame(vec![]);
        test.app.open_playlist_from(&list(LIKED_UUID, "", 0));
        asked(&mut test);
        let song = |id| super::super::test_app::song(id);
        test.app.open_playlist.as_mut().unwrap().tracks = std::sync::Arc::new(there.liked.iter().map(|&id| song(id)).collect());
        test.app.open_playlist.as_mut().unwrap().loading = false;
        there.liked.insert(0, 2000);
        test.events.send(there.liked_answer(test.app.net.sent())).unwrap();
        test.app.handle_net_events();
        test.frame(vec![]);
        let after = titles(&test.frame(vec![]));
        // the song that came meanwhile moves the others down, as nobody was looking
        assert_eq!(after[1], (left[0].0, left[1].1));
    }

    #[test]
    fn an_open_menu_stays_over_its_song() {
        for change in ["a song on top", "a song above it gone"] {
            let mut there = There::new(20);
            let (mut test, start) = shown(&there);
            let (id, y) = titles(&test.frame(vec![]))[2];
            test.press(egui::pos2(700.0, y + 10.0), PointerButton::Secondary);
            assert!(test.frame(vec![]).contains("Play next"));
            if change == "a song on top" {
                there.liked.insert(0, 2000);
            } else {
                there.liked.remove(1);
            }
            check(&mut test, &there, start + MINUTE);
            test.frame(vec![]);
            let drawn = test.frame(vec![]);
            let choice = drawn.containing("Play next");
            assert_eq!(choice.len(), 1, "{change}: the menu is gone");
            // at the top of the list, only a scroll can keep the row there: with nothing to scroll back to, it moves
            if change == "a song on top" {
                assert!(titles(&drawn).iter().any(|&(other, now)| other == id && (now - y).abs() < 1.0), "{change}: {:?}", titles(&drawn));
            }
            test.click(choice[0].center());
            assert_eq!(test.app.queue[test.app.queue_index + 1].id, id, "{change}");
        }
    }

    /// Keeps a list with its songs saved on disk.
    fn keep(test: &mut TestApp, uuid: &str, ids: &[u64]) {
        test.app.downloads.sign_in(1);
        test.app.keep_collection(uuid, uuid, None, ids.iter().map(|&id| song(id)).collect());
        for &id in ids {
            test.app.downloads.save(&song(id), b"audio");
        }
    }

    /// Those of the songs whose file is on the disk.
    fn on_disk(test: &TestApp, ids: &[u64]) -> Vec<u64> {
        ids.iter().copied().filter(|&id| test.app.downloads.file(id).exists()).collect()
    }

    /// What the app has asked for goes through the worker to the server, and the answers come back.
    fn relay(test: &mut TestApp, wire: &Wire) {
        for _ in 0..5 {
            let commands: Vec<Cmd> = std::iter::from_fn(|| test.commands.try_recv().ok()).collect();
            for event in wire.run(commands) {
                test.events.send(event).unwrap();
            }
            test.app.handle_net_events();
        }
    }

    /// Songs 1 to `sent` of a list that says it has `total`.
    fn server(sent: Arc<AtomicUsize>, total: Arc<AtomicUsize>) -> (String, Seen) {
        serve(move |line| {
            if !line.contains("/items?") && !line.contains("favorites") {
                return (200, r#"{"items":[],"totalNumberOfItems":0}"#.into());
            }
            let number = |name: &str| line.split(['?', '&', ' ']).find_map(|part| part.strip_prefix(name)?.strip_prefix('=')?.parse::<usize>().ok()).unwrap();
            let ids: Vec<usize> = (1..=sent.load(Relaxed)).collect();
            let items: Vec<_> = ids.iter().skip(number("offset")).take(number("limit")).map(|id| serde_json::json!({ "item": { "id": id, "title": "t", "duration": 1 } })).collect();
            (200, serde_json::json!({ "items": items, "totalNumberOfItems": total.load(Relaxed) }).to_string())
        })
    }

    #[test]
    fn an_answer_that_was_cut_takes_no_saved_file() {
        let songs: Vec<u64> = (1..=150).collect();
        for (uuid, sent) in [(LIKED_UUID, 0), (LIKED_UUID, 100), ("Morning", 0), ("Morning", 100), ("album:5", 100)] {
            let mut test = TestApp::new(egui::vec2(1080.0, 720.0));
            keep(&mut test, uuid, &songs);
            let (address, _) = server(Arc::new(AtomicUsize::new(sent)), Arc::new(AtomicUsize::new(150)));
            let wire = Wire::new(&address);
            test.app.request_collection(uuid);
            relay(&mut test, &wire);
            assert_eq!(on_disk(&test, &songs), songs, "{uuid} cut at {sent}");
        }
    }

    #[test]
    fn a_list_that_is_not_whole_adds_songs_and_takes_none() {
        let mut test = TestApp::new(egui::vec2(1080.0, 720.0));
        keep(&mut test, "Morning", &[900, 1]);
        let (address, _) = server(Arc::new(AtomicUsize::new(3)), Arc::new(AtomicUsize::new(4)));
        let wire = Wire::new(&address);
        test.app.request_collection("Morning");
        relay(&mut test, &wire);
        let kept: Vec<u64> = test.app.downloads.collection("playlist", "Morning").unwrap().tracks.iter().map(|t| t.id).collect();
        assert_eq!(kept, [1, 2, 3, 900]);
        assert_eq!(on_disk(&test, &[900, 1]), [900, 1]);
    }

    /// An hour of a liked list of 3 songs where `limit=1` says another total than the list does;
    /// `of_one` gives it for each such request. How often the whole list was asked for.
    fn loads_in_an_hour(of_one: impl Fn(usize) -> usize + Send + Sync + 'static) -> usize {
        let checks = AtomicUsize::new(0);
        let (address, seen) = serve(move |line| {
            if !line.contains("favorites") {
                return (200, r#"{"items":[],"totalNumberOfItems":0}"#.into());
            }
            let is_check = line.contains("limit=1&");
            let total = if is_check { of_one(checks.fetch_add(1, Relaxed)) } else { 3 };
            let ids = if is_check { vec![1] } else { vec![1, 2, 3] };
            let items: Vec<_> = ids.iter().map(|id| serde_json::json!({ "item": { "id": id, "title": "t", "duration": 1 } })).collect();
            let items = if line.contains("offset=0") { items } else { Vec::new() };
            (200, serde_json::json!({ "items": items, "totalNumberOfItems": total }).to_string())
        });
        let wire = Wire::new(&address);
        let mut test = TestApp::new(egui::vec2(1080.0, 720.0));
        let start = Instant::now();
        test.app.request_collection(LIKED_UUID);
        relay(&mut test, &wire);
        for minute in 1..=60 {
            test.app.check_for_changes(start + minute * MINUTE);
            relay(&mut test, &wire);
        }
        let seen = seen.lock().unwrap();
        let favorites = seen.iter().filter(|line| line.contains("favorites"));
        assert_eq!(favorites.clone().filter(|line| line.contains("limit=1&")).count(), 60);
        // (a load tries to join with the first page, then takes the whole list)
        (favorites.filter(|line| line.contains("limit=100&offset=0")).count() - 1) / 2
    }

    #[test]
    fn numbers_that_never_agree_cost_two_loads() {
        assert_eq!(loads_in_an_hour(|_| 4), 2);
    }

    #[test]
    fn numbers_that_alternate_stop_being_loaded() {
        assert_eq!(loads_in_an_hour(|n| 4 + n % 2), 4);
    }

    #[test]
    fn numbers_that_drift_are_loaded_every_five_minutes_at_most() {
        assert_eq!(loads_in_an_hour(|n| 4 + n), 12);
    }

    #[test]
    fn a_like_that_the_list_shows_late_still_arrives() {
        let has_caught_up = Arc::new(AtomicUsize::new(0));
        let caught_up = has_caught_up.clone();
        let (address, _) = serve(move |line| {
            if !line.contains("favorites") {
                return (200, r#"{"items":[],"totalNumberOfItems":0}"#.into());
            }
            let is_ahead = line.contains("limit=1&") || caught_up.load(Relaxed) == 1;
            let ids = if is_ahead { vec![9, 1, 2] } else { vec![1, 2] };
            let items: Vec<_> = ids.iter().map(|id| serde_json::json!({ "item": { "id": id, "title": "t", "duration": 1 } })).collect();
            let items = if line.contains("offset=0") { items } else { Vec::new() };
            (200, serde_json::json!({ "items": items, "totalNumberOfItems": ids.len() }).to_string())
        });
        let wire = Wire::new(&address);
        let mut test = TestApp::new(egui::vec2(1080.0, 720.0));
        let start = Instant::now();
        test.app.request_collection(LIKED_UUID);
        relay(&mut test, &wire);
        test.app.check_for_changes(start + MINUTE);
        relay(&mut test, &wire);
        assert!(!test.app.liked_ids.contains(&9));
        has_caught_up.store(1, Relaxed);
        for minute in 2..=7 {
            test.app.check_for_changes(start + minute * MINUTE);
            relay(&mut test, &wire);
        }
        assert!(test.app.liked_ids.contains(&9));
    }

    #[test]
    fn a_new_like_does_not_wait_out_the_brake() {
        let there = There::new(3);
        let (mut test, start) = started(&there);
        test.app.check_for_changes(start + MINUTE);
        asked(&mut test);
        let stamp = LikedStamp { newest: Some(1002), total: 4 };
        test.events.send(Ev::LikedNothingNew { stamp, asked: test.app.net.sent() }).unwrap();
        test.app.handle_net_events();
        test.app.check_for_changes(start + 2 * MINUTE);
        let brake = std::iter::from_fn(|| test.commands.try_recv().ok()).find_map(|cmd| match cmd {
            Cmd::CheckLiked { brake, .. } => Some(brake),
            _ => None,
        });
        let brake = brake.unwrap();
        // one more load is left for these numbers, in five minutes
        assert_eq!((brake.held, brake.idle), (Some(stamp), Vec::new()));
    }

    #[test]
    fn a_playlist_whose_date_alternates_is_loaded_once() {
        let mut there = There::new(3);
        let (mut test, start) = started(&there);
        open(&mut test, &there, "Morning");
        let mut reloads = 0;
        for minute in 1..=10 {
            there.lists[0].last_updated = Some(if minute % 2 == 1 { "tuesday" } else { "monday" }.into());
            reloads += check(&mut test, &there, start + minute * MINUTE).iter().filter(|what| *what == "reload Morning").count();
        }
        assert_eq!(reloads, 1);
    }

    #[test]
    fn ten_unlikes_in_the_open_list_end_in_one_more_load() {
        let mut there = There::new(20);
        let (mut test, _) = started(&there);
        open(&mut test, &there, LIKED_UUID);
        let old = there.liked_answer(test.app.net.sent() + 2);
        for id in there.liked.drain(..10).collect::<Vec<_>>() {
            test.app.set_liked(id, false);
        }
        assert_eq!(asked(&mut test), ["check liked"]);
        test.events.send(old).unwrap();
        test.app.handle_net_events();
        assert_eq!(there.answer(&mut test), ["check liked"]);
        assert_eq!(there.answer(&mut test), Vec::<String>::new());
        assert_eq!(open_ids(&test), there.liked);
    }

    #[test]
    fn ten_removals_end_in_one_reload() {
        let mut there = There::new(3);
        there.songs.insert("Morning".into(), (500..512).collect());
        there.lists[0].number_of_tracks = Some(12);
        let (mut test, _) = started(&there);
        open(&mut test, &there, "Morning");
        let mut answers = Vec::new();
        for _ in 500..510 {
            test.app.remove_from_playlist(&[0]);
            // what the worker sends after each removal
            answers.push(there.songs_answer("Morning", test.app.net.sent()));
            answers.push(Ev::Playlists(there.lists.clone(), test.app.net.sent()));
        }
        asked(&mut test);
        there.songs.insert("Morning".into(), (510..512).collect());
        there.lists[0].number_of_tracks = Some(2);
        for answer in answers.drain(..18) {
            test.events.send(answer).unwrap();
        }
        test.app.handle_net_events();
        assert_eq!(asked(&mut test), ["reload Morning", "check lists"]);
    }

    #[test]
    fn a_change_here_hides_no_song_added_elsewhere() {
        for change in ["rename", "removal"] {
            let mut there = There::new(3);
            let (mut test, start) = started(&there);
            open(&mut test, &there, "Morning");
            there.songs.get_mut("Morning").unwrap().push(502);
            there.lists[0].number_of_tracks = Some(3);
            there.lists[0].last_updated = Some("tuesday".into());
            if change == "rename" {
                test.app.send_change(Cmd::EditPlaylist { uuid: "Morning".into(), title: "Dawn".into(), description: String::new(), cover: None, remove_cover: false });
            } else {
                // the worker's own look at the songs fails here, so only the list of playlists can tell
                test.app.remove_from_playlist(&[0]);
                there.songs.get_mut("Morning").unwrap().remove(0);
                there.lists[0].number_of_tracks = Some(2);
            }
            asked(&mut test);
            check(&mut test, &there, start + MINUTE);
            assert!(open_ids(&test).contains(&502), "{change}");
        }
    }

    #[test]
    fn a_heart_nobody_knows_about_is_read_again() {
        let there = There::new(3);
        let (mut test, start) = started(&there);
        test.events.send(Ev::LikedUnknown).unwrap();
        test.app.handle_net_events();
        test.app.check_for_changes(start + MINUTE);
        let known = std::iter::from_fn(|| test.commands.try_recv().ok()).find_map(|cmd| match cmd {
            Cmd::CheckLiked { known, .. } => Some(known),
            _ => None,
        });
        assert_eq!(known, Some(None));
    }

    #[test]
    fn a_kept_playlist_plays_at_once_whatever_has_changed() {
        let mut there = There::new(3);
        let (mut test, start) = started(&there);
        keep(&mut test, "Morning", &[500, 501]);
        there.lists[0].last_updated = Some("tuesday".into());
        check(&mut test, &there, start + MINUTE);
        let morning = there.lists[0].clone();
        test.app.apply_pl_action(morning, PlAction::Play);
        assert_eq!(test.app.queue.iter().map(|t| t.id).collect::<Vec<_>>(), [500, 501]);
        assert_eq!(asked(&mut test).iter().filter(|what| *what == "reload Morning").count(), 1);
    }

    #[test]
    fn an_answer_that_comes_after_a_newer_one_is_dropped() {
        let mut there = There::new(3);
        let (mut test, _) = started(&there);
        open(&mut test, &there, "Morning");
        test.app.request_collection("Morning");
        let older = there.songs_answer("Morning", test.app.net.sent());
        test.app.request_collection("Morning");
        there.songs.get_mut("Morning").unwrap().push(502);
        test.events.send(there.songs_answer("Morning", test.app.net.sent())).unwrap();
        test.events.send(older).unwrap();
        test.app.handle_net_events();
        assert_eq!(open_ids(&test), [500, 501, 502]);
    }

    /// TIDAL with these songs in every list that is asked for; `null` entries where `unread` says so.
    struct Served {
        songs: Arc<Mutex<Vec<u64>>>,
        unread: Arc<Mutex<Vec<u64>>>,
        /// Said on top of what is sent.
        extra: Arc<AtomicUsize>,
        writes: Arc<AtomicUsize>,
        wire: Wire,
    }

    impl Served {
        fn new(songs: &[u64]) -> Self {
            let songs = Arc::new(Mutex::new(songs.to_vec()));
            let unread: Arc<Mutex<Vec<u64>>> = Arc::default();
            let extra: Arc<AtomicUsize> = Arc::default();
            let writes: Arc<AtomicUsize> = Arc::new(AtomicUsize::new(200));
            let (there, hidden, more, status) = (songs.clone(), unread.clone(), extra.clone(), writes.clone());
            // the entries are called `1-0`, `1-1` and so on: the first of song 1, the second
            let names = |songs: &[u64]| -> Vec<String> { songs.iter().enumerate().map(|(at, id)| format!("{id}-{}", songs[..at].iter().filter(|other| *other == id).count())).collect() };
            let (address, _) = serve_bodies(move |line, body| {
                if line.starts_with("POST") || line.starts_with("DELETE") {
                    let status = status.load(Relaxed) as u16;
                    if status == 200 && line.starts_with("DELETE") {
                        let mut songs = there.lock().unwrap();
                        let path = line.split(['?', ' ']).nth(1).unwrap();
                        if line.contains("favorites") {
                            songs.retain(|id| !path.ends_with(&format!("/{id}")));
                        } else if line.contains("/relationships/items") {
                            let body: serde_json::Value = serde_json::from_str(body).unwrap();
                            let gone: Vec<&str> = body["data"].as_array().unwrap().iter().map(|entry| entry["meta"]["itemId"].as_str().unwrap()).collect();
                            let mut names = names(&songs).into_iter();
                            songs.retain(|_| !gone.contains(&names.next().unwrap().as_str()));
                        }
                    }
                    return (status, "{}".into());
                }
                if !line.contains("/items?") && !line.contains("favorites") {
                    // (the playlist itself, or the list of playlists)
                    return (200, r#"{"items":[],"totalNumberOfItems":0,"numberOfTracks":3}"#.into());
                }
                let number = |name: &str| line.split(['?', '&', ' ']).find_map(|part| part.strip_prefix(name)?.strip_prefix('=')?.parse::<usize>().ok()).unwrap();
                let songs = there.lock().unwrap().clone();
                let hidden = hidden.lock().unwrap().clone();
                let entry = |(id, name): (&u64, String)| match hidden.contains(id) {
                    true => serde_json::json!({ "item": null }),
                    false if line.contains("favorites") => serde_json::json!({ "item": { "id": id, "title": "t", "duration": 1 } }),
                    false => serde_json::json!({ "item": { "id": id, "title": "t", "duration": 1, "itemUuid": name } }),
                };
                let items: Vec<_> = songs.iter().zip(names(&songs)).skip(number("offset")).take(number("limit")).map(entry).collect();
                (200, serde_json::json!({ "items": items, "totalNumberOfItems": songs.len() + more.load(Relaxed) }).to_string())
            });
            let wire = Wire::new(&address);
            Self { songs, unread, extra, writes, wire }
        }

        fn set(&self, songs: &[u64]) {
            *self.songs.lock().unwrap() = songs.to_vec();
        }

        /// One load of the list, as opening it makes.
        fn load(&self, test: &mut TestApp, uuid: &str) {
            test.app.request_collection(uuid);
            relay(test, &self.wire);
        }
    }

    fn app() -> TestApp {
        let mut test = TestApp::new(egui::vec2(1080.0, 720.0));
        test.app.user = Some(super::super::User { name: "Ann".into(), country: "DE".into() });
        test
    }

    #[test]
    fn a_song_unliked_here_goes_from_the_disk_at_once_whatever_the_total_says() {
        let there = Served::new(&[1, 2, 3]);
        there.extra.store(1, Relaxed);
        let mut test = app();
        keep(&mut test, LIKED_UUID, &[1, 2, 3]);
        keep(&mut test, "Morning", &[3]);
        there.load(&mut test, LIKED_UUID);
        there.set(&[1]);
        test.app.set_liked(2, false);
        test.app.set_liked(3, false);
        relay(&mut test, &there.wire);
        // 3 is still in a kept playlist
        assert_eq!(on_disk(&test, &[1, 2, 3]), [1, 3]);
    }

    #[test]
    fn a_removal_that_tidal_refuses_takes_no_file() {
        let there = Served::new(&[1, 2]);
        there.writes.store(500, Relaxed);
        let mut test = app();
        keep(&mut test, LIKED_UUID, &[1, 2]);
        keep(&mut test, "Morning", &[3, 4]);
        there.load(&mut test, LIKED_UUID);
        test.app.set_liked(2, false);
        relay(&mut test, &there.wire);
        test.app.delete_playlist("Morning".into());
        relay(&mut test, &there.wire);
        assert_eq!(on_disk(&test, &[1, 2, 3, 4]), [1, 2, 3, 4]);
        assert!(test.app.downloads.collection("playlist", "Morning").is_some());
    }

    #[test]
    fn nothing_goes_before_tidal_has_confirmed_and_nothing_without_a_connection() {
        let there = Served::new(&[1, 2]);
        let mut test = app();
        keep(&mut test, LIKED_UUID, &[1]);
        keep(&mut test, "Morning", &[2, 3]);
        keep(&mut test, "Evening", &[4]);
        test.app.open_playlist_from(&list("Morning", "monday", 2));
        relay(&mut test, &there.wire);
        keep(&mut test, "Morning", &[2, 3]);
        test.app.set_liked(1, false);
        test.app.remove_from_playlist(&[1]);
        test.app.delete_playlist("Evening".into());
        test.app.handle_net_events();
        assert_eq!(on_disk(&test, &[1, 2, 3, 4]), [1, 2, 3, 4], "on the click");
        // nobody listens there
        relay(&mut test, &Wire::new("http://127.0.0.1:1"));
        assert_eq!(on_disk(&test, &[1, 2, 3, 4]), [1, 2, 3, 4], "without a connection");
    }

    #[test]
    fn a_song_liked_again_before_the_removal_is_confirmed_stays() {
        let mut test = app();
        keep(&mut test, LIKED_UUID, &[1, 2]);
        test.app.set_liked(2, false);
        test.app.set_liked(2, true);
        test.events.send(removed(LIKED_UUID, &[2])).unwrap();
        test.app.handle_net_events();
        assert_eq!(on_disk(&test, &[1, 2]), [1, 2]);
    }

    #[test]
    fn the_entries_that_were_removed_leave_the_kept_list() {
        let named = |(track_id, name): (u64, &str)| Track { item_id: Some(name.into()), ..song(track_id) };
        let there = [(1, "a"), (2, "b"), (1, "c"), (3, "d"), (1, "e")].map(named);
        for (gone, left) in [(vec![2], "abde"), (vec![0, 2], "bde")] {
            let mut test = app();
            test.app.downloads.sign_in(1);
            test.app.keep_collection("Morning", "Morning", None, there.to_vec());
            let entries = gone.iter().map(|&at: &usize| Entry::from(&there[at])).collect();
            test.events.send(Ev::Removed { uuid: "Morning".into(), title: "Morning".into(), entries, number: 1 }).unwrap();
            test.app.handle_net_events();
            let kept: String = test.app.downloads.collection("playlist", "Morning").unwrap().tracks.iter().filter_map(|t| t.item_id.as_deref()).collect();
            assert_eq!(kept, left);
        }
    }

    #[test]
    fn a_list_kept_by_an_older_version_gets_the_ids_of_its_entries() {
        let there = [(1, "a"), (2, "b"), (3, "c")].map(|(id, name): (u64, &str)| Track { item_id: Some(name.into()), ..song(id) });
        let mut test = app();
        test.app.downloads.sign_in(1);
        test.app.keep_collection("Morning", "Morning", None, vec![song(1), song(2), song(3)]);
        test.events.send(Ev::PlaylistTracks { uuid: "Morning".into(), tracks: there.to_vec(), stamp: None, whole: true, missing: Vec::new(), asked: u64::MAX }).unwrap();
        test.events.send(Ev::Removed { uuid: "Morning".into(), title: "Morning".into(), entries: vec![Entry::from(&there[1])], number: 1 }).unwrap();
        test.app.handle_net_events();
        let kept: Vec<u64> = test.app.downloads.collection("playlist", "Morning").unwrap().tracks.iter().map(|t| t.id).collect();
        assert_eq!(kept, [1, 3]);
    }

    #[test]
    fn a_removal_names_the_entry_and_tells_the_order_of_the_page() {
        let there = There::new(3);
        let (mut test, _) = started(&there);
        open(&mut test, &there, "Morning");
        asked(&mut test);
        let named = |(track_id, name): (u64, &str)| Track { item_id: Some(name.into()), ..song(track_id) };
        test.app.open_playlist.as_mut().unwrap().tracks = Arc::new([(1, "a"), (2, "b"), (1, "c")].map(named).to_vec());
        test.app.remove_from_playlist(&[2]);
        let sent = std::iter::from_fn(|| test.commands.try_recv().ok()).find_map(|cmd| if let Cmd::RemoveFromPlaylist { entries, order, .. } = cmd { Some((entries, order)) } else { None });
        assert_eq!(sent, Some((vec![Entry { track_id: 1, item_id: Some("c".into()) }], vec!["a".into(), "b".into(), "c".into()])));
        assert!(order_of(&[named((1, "a")), song(2)]).is_empty());
    }

    #[test]
    fn the_open_page_takes_over_new_ids() {
        let there = There::new(3);
        let (mut test, _) = started(&there);
        open(&mut test, &there, "Morning");
        let named = |(track_id, name): (u64, &str)| Track { item_id: Some(name.into()), ..song(track_id) };
        test.app.open_playlist.as_mut().unwrap().tracks = Arc::new([(1, "a"), (2, "b"), (1, "c")].map(named).to_vec());
        for uuid in ["Evening", "Morning"] {
            let ids = vec![("c".into(), "C".into()), ("a".into(), "A".into()), ("gone".into(), "x".into())];
            test.events.send(Ev::PutBack { uuid: uuid.into(), ids }).unwrap();
            test.app.handle_net_events();
            let order = order_of(&test.app.open_playlist.as_ref().unwrap().tracks).concat();
            assert_eq!(order, if uuid == "Morning" { "AbC" } else { "abc" });
        }
    }

    fn named(names: &str) -> Vec<Track> {
        names.split_whitespace().map(|name| Track { item_id: Some(name.into()), ..song(u64::from(name.to_ascii_lowercase().as_bytes()[0])) }).collect()
    }

    fn names(tracks: &[Track]) -> String {
        tracks.iter().filter_map(|track| track.item_id.as_deref()).collect::<Vec<_>>().join(" ")
    }

    /// TIDAL lists these, without the `missing`.
    fn tell(test: &mut TestApp, tracks: &str, missing: &str) {
        let missing = missing.split_whitespace().map(Into::into).collect::<Vec<_>>();
        let whole = missing.is_empty();
        test.events.send(Ev::PlaylistTracks { uuid: "Morning".into(), tracks: named(tracks), stamp: None, whole, missing, asked: u64::MAX }).unwrap();
        test.app.handle_net_events();
    }

    fn cached(test: &mut TestApp) -> Option<String> {
        std::iter::from_fn(|| test.commands.try_recv().ok()).filter_map(|cmd| if let Cmd::CacheList { tracks, .. } = cmd { Some(names(&tracks)) } else { None }).last()
    }

    #[test]
    fn songs_stay_on_the_page_until_tidal_lists_them() {
        let there = There::new(3);
        let (mut test, _) = started(&there);
        test.app.downloads.sign_in(1);
        test.app.keep_collection("Morning", "Morning", None, named("a c"));
        open(&mut test, &there, "Morning");
        test.app.open_playlist.as_mut().unwrap().tracks = Arc::new(named("a b c d"));
        test.events.send(Ev::PutBack { uuid: "Morning".into(), ids: vec![("b".into(), "B".into())] }).unwrap();
        // z was added at another place of the app, and e by someone else
        tell(&mut test, "a c e", "B d z");
        let shown = |test: &TestApp| names(&test.app.open_playlist.as_ref().unwrap().tracks);
        let kept = |test: &TestApp| names(&test.app.downloads.collection("playlist", "Morning").unwrap().tracks);
        assert_eq!((shown(&test).as_str(), kept(&test).as_str()), ("a B c d e", "a B c d e"));
        assert_eq!(cached(&mut test).as_deref(), Some("a B c d e"));

        // nothing has changed in the list of playlists
        test.events.send(Ev::Playlists(there.lists.clone(), u64::MAX)).unwrap();
        test.app.handle_net_events();
        assert_eq!(asked(&mut test), ["reload Morning"]);
        tell(&mut test, "a c d e", "");
        assert_eq!((shown(&test).as_str(), cached(&mut test).as_deref()), ("a c d e", Some("a c d e")), "a whole list counts");
        test.events.send(Ev::Playlists(there.lists.clone(), u64::MAX)).unwrap();
        test.app.handle_net_events();
        assert!(asked(&mut test).is_empty());
    }

    #[test]
    fn a_list_that_lacks_songs_does_not_take_them_from_where_it_is_kept() {
        let there = There::new(3);
        let (mut test, _) = started(&there);
        asked(&mut test);
        tell(&mut test, "a c", "b");
        assert_eq!(cached(&mut test), None, "the cache may have it");
        assert!(test.app.refresh.is_stale("Morning"));
        test.app.downloads.sign_in(1);
        test.app.keep_collection("Morning", "Morning", None, named("a b c"));
        tell(&mut test, "a c", "b");
        assert_eq!(names(&test.app.downloads.collection("playlist", "Morning").unwrap().tracks), "a b c");
        assert_eq!(cached(&mut test).as_deref(), Some("a b c"));
    }

    #[test]
    fn a_list_that_is_not_whole_for_another_reason_counts_as_it_is() {
        let there = There::new(3);
        let (mut test, _) = started(&there);
        open(&mut test, &there, "Morning");
        test.app.open_playlist.as_mut().unwrap().tracks = Arc::new(named("a b c"));
        test.events.send(Ev::PlaylistTracks { uuid: "Morning".into(), tracks: named("a c"), stamp: None, whole: false, missing: Vec::new(), asked: u64::MAX }).unwrap();
        test.app.handle_net_events();
        assert_eq!(names(&test.app.open_playlist.as_ref().unwrap().tracks), "a c");
        assert_eq!(cached(&mut test).as_deref(), Some("a c"));
        assert!(!test.app.refresh.is_stale("Morning"));
    }

    #[test]
    fn a_playlist_is_read_once_more_when_tidal_has_settled() {
        let there = There::new(3);
        let (mut test, _) = started(&there);
        let settles = |test: &mut TestApp| {
            asked(test);
            test.events.send(Ev::Settled { uuid: "Morning".into() }).unwrap();
            test.app.handle_net_events();
            asked(test)
        };
        assert!(settles(&mut test).is_empty() && test.app.refresh.is_stale("Morning"), "when it is opened");
        open(&mut test, &there, "Morning");
        assert_eq!(settles(&mut test), ["reload Morning"]);
    }

    #[test]
    fn a_change_of_a_playlist_that_tidal_has_taken_is_told() {
        let mut test = app();
        for (event, said) in [
            (removed("Morning", &[1]), "Removed from “Morning”"),
            (removed("Morning", &[1, 2, 3]), "Removed 3 tracks from “Morning”"),
            (Ev::Moved { title: "Morning".into(), number: 1 }, "Moved in “Morning”"),
        ] {
            test.events.send(event).unwrap();
            test.app.handle_net_events();
            assert_eq!(test.app.toast.take().map(|toast| toast.0), Some(said.to_string()));
        }
        test.events.send(removed(LIKED_UUID, &[1])).unwrap();
        test.app.handle_net_events();
        assert!(test.app.toast.is_none(), "a heart says it itself");
    }

    #[test]
    fn several_songs_removed_here_are_no_news() {
        let mut there = There::new(3);
        there.songs.insert("Morning".into(), (500..505).collect());
        there.lists[0].number_of_tracks = Some(5);
        let (mut test, start) = started(&there);
        open(&mut test, &there, "Morning");
        let entries = [500, 502].map(|track_id| Entry { track_id, item_id: None }).to_vec();
        test.app.send_change(Cmd::RemoveFromPlaylist { uuid: "Morning".into(), title: "Morning".into(), entries, order: Vec::new() });
        asked(&mut test);
        there.lists[0] = list("Morning", "tuesday", 3);
        assert_eq!(check(&mut test, &there, start + MINUTE), ["check liked", "check lists"]);
    }

    #[test]
    fn a_removal_that_was_undone_is_no_news() {
        for is_answered in [false, true] {
            let there = There::new(3);
            let (mut test, start) = started(&there);
            open(&mut test, &there, "Morning");
            test.app.open_playlist.as_mut().unwrap().tracks = Arc::new([500, 501].map(|id| Track { item_id: Some(format!("{id}").into()), ..song(id) }).to_vec());
            test.app.remove_from_playlist(&[0]);
            let number = test.app.net.sent();
            if is_answered {
                test.events.send(Ev::Playlists(vec![list("Morning", "tuesday", 1)], number)).unwrap();
            }
            test.events.send(Ev::Removed { uuid: "Morning".into(), title: "Morning".into(), entries: vec![Entry { track_id: 500, item_id: Some("500".into()) }], number }).unwrap();
            test.app.handle_net_events();
            assert!(test.app.undo_playlist());
            asked(&mut test);
            assert_eq!(check(&mut test, &there, start + MINUTE), ["check liked", "check lists"], "the count was told in between: {is_answered}");
            assert_eq!(open_ids(&test), [500, 501]);
        }
    }

    #[test]
    fn a_song_removed_from_a_playlist_goes_at_once_also_when_the_page_is_left() {
        let there = Served::new(&[1, 2, 1]);
        let mut test = app();
        keep(&mut test, "Morning", &[1, 2, 1]);
        test.app.open_playlist_from(&list("Morning", "monday", 3));
        relay(&mut test, &there.wire);
        there.extra.store(1, Relaxed);
        // one of the two entries of song 1: its file stays
        test.app.remove_from_playlist(&[2]);
        relay(&mut test, &there.wire);
        assert_eq!(on_disk(&test, &[1, 2]), [1, 2]);
        test.app.open_playlist_from(&list("Morning", "monday", 3));
        relay(&mut test, &there.wire);
        let index = open_ids(&test).iter().position(|&id| id == 2).unwrap();
        test.app.remove_from_playlist(&[index]);
        test.app.go_home();
        relay(&mut test, &there.wire);
        assert_eq!(on_disk(&test, &[1, 2]), [1]);
    }

    #[test]
    fn a_playlist_deleted_here_takes_its_files() {
        let there = Served::new(&[1, 2]);
        let mut test = app();
        keep(&mut test, "Morning", &[1, 2]);
        keep(&mut test, "album:5", &[2]);
        test.app.delete_playlist("Morning".into());
        relay(&mut test, &there.wire);
        assert_eq!(on_disk(&test, &[1, 2]), [2]);
        assert!(test.app.downloads.collection("playlist", "Morning").is_none());
    }

    #[test]
    fn a_song_goes_when_two_whole_answers_lack_it() {
        for uuid in [LIKED_UUID, "Morning", "album:5"] {
            for after in [vec![1, 3], vec![]] {
                let there = Served::new(&[1, 2, 3]);
                let mut test = app();
                keep(&mut test, uuid, &[1, 2, 3]);
                test.app.open_playlist_from(&list(uuid, "", 3));
                relay(&mut test, &there.wire);
                there.set(&after);
                there.load(&mut test, uuid);
                assert_eq!(on_disk(&test, &[1, 2, 3]), [1, 2, 3], "{uuid}: after one");
                assert_eq!(open_ids(&test), after, "{uuid}");
                there.load(&mut test, uuid);
                assert_eq!(on_disk(&test, &[1, 2, 3]), after, "{uuid}: after the second");
            }
        }
    }

    #[test]
    fn an_entry_that_cannot_be_read_takes_no_file() {
        for uuid in [LIKED_UUID, "Morning"] {
            let there = Served::new(&[1, 2, 3]);
            there.unread.lock().unwrap().push(2);
            let mut test = app();
            keep(&mut test, uuid, &[1, 2, 3]);
            there.load(&mut test, uuid);
            there.load(&mut test, uuid);
            there.load(&mut test, uuid);
            assert_eq!(on_disk(&test, &[1, 2, 3]), [1, 2, 3], "{uuid}");
        }
    }

    #[test]
    fn an_answer_that_is_not_whole_neither_clears_the_doubt_nor_confirms_it() {
        let there = Served::new(&[1]);
        let mut test = app();
        keep(&mut test, "Morning", &[1, 2]);
        there.load(&mut test, "Morning");
        // not whole, without song 2: confirms nothing
        there.extra.store(1, Relaxed);
        there.load(&mut test, "Morning");
        assert_eq!(on_disk(&test, &[1, 2]), [1, 2]);
        // not whole, with it: clears nothing
        there.set(&[1, 2]);
        there.load(&mut test, "Morning");
        there.extra.store(0, Relaxed);
        there.set(&[1]);
        there.load(&mut test, "Morning");
        assert_eq!(on_disk(&test, &[1, 2]), [1]);
    }

    #[test]
    fn a_whole_answer_with_the_song_ends_the_doubt_and_so_do_a_restart_and_a_new_download() {
        let there = Served::new(&[1]);
        let mut test = app();
        keep(&mut test, "Morning", &[1, 2]);
        there.load(&mut test, "Morning");
        there.set(&[1, 2]);
        there.load(&mut test, "Morning");
        there.set(&[1]);
        there.load(&mut test, "Morning");
        assert_eq!(on_disk(&test, &[1, 2]), [1, 2], "the song was there in between");
        test.app.downloads.sign_out(false);
        test.app.downloads.sign_in(1);
        there.load(&mut test, "Morning");
        assert_eq!(on_disk(&test, &[1, 2]), [1, 2], "after a restart it takes two again");
        test.app.forget_collection("Morning");
        keep(&mut test, "Morning", &[1, 2]);
        there.load(&mut test, "Morning");
        assert_eq!(on_disk(&test, &[1, 2]), [1, 2], "a new download");
        there.load(&mut test, "Morning");
        assert_eq!(on_disk(&test, &[1, 2]), [1]);
    }

    fn queued(test: &TestApp) -> Vec<u64> {
        test.app.queue.iter().map(|t| t.id).collect()
    }

    fn play(test: &mut TestApp, uuid: &str) {
        test.app.queue.clear();
        test.app.current = None;
        test.app.with_tracks_of(list(uuid, "monday", 2), PlAction::Queue);
    }

    #[test]
    fn a_kept_list_plays_after_one_empty_answer_without_a_connection() {
        let _cache = crate::cache::test_dir();
        let there = Served::new(&[1, 2]);
        let mut test = app();
        keep(&mut test, "Morning", &[1, 2]);
        there.load(&mut test, "Morning");
        there.set(&[]);
        there.load(&mut test, "Morning");
        test.app.offline = true;
        play(&mut test, "Morning");
        assert_eq!(queued(&test), [1, 2]);
        test.app.open_playlist = None;
        test.app.open_playlist_from(&list("Morning", "monday", 2));
        assert_eq!(open_ids(&test), [1, 2]);
    }

    #[test]
    fn play_after_one_empty_answer_takes_nothing() {
        let _cache = crate::cache::test_dir();
        let there = Served::new(&[1, 2]);
        let mut test = app();
        keep(&mut test, "Morning", &[1, 2]);
        there.load(&mut test, "Morning");
        there.set(&[]);
        there.load(&mut test, "Morning");
        play(&mut test, "Morning");
        relay(&mut test, &there.wire);
        assert_eq!(queued(&test), [1, 2]);
        assert_eq!(on_disk(&test, &[1, 2]), [1, 2]);
    }

    #[test]
    fn an_empty_answer_and_a_restart_leave_nothing_waiting() {
        let _cache = crate::cache::test_dir();
        let there = Served::new(&[1, 2]);
        let mut test = app();
        keep(&mut test, "Morning", &[1, 2]);
        there.load(&mut test, "Morning");
        there.set(&[]);
        there.load(&mut test, "Morning");
        test.app.downloads.sign_out(false);
        test.app.downloads.sign_in(1);
        play(&mut test, "Morning");
        there.load(&mut test, "Morning");
        assert!(test.app.pending.is_empty());
        assert_eq!(on_disk(&test, &[1, 2]), [1, 2]);
        play(&mut test, "Morning");
        assert_eq!(queued(&test), [1, 2]);
    }

    #[test]
    fn a_second_empty_answer_empties_the_cache_too() {
        let _cache = crate::cache::test_dir();
        let there = Served::new(&[1, 2]);
        let mut test = app();
        keep(&mut test, "Morning", &[1, 2]);
        there.load(&mut test, "Morning");
        let cached = || crate::cache::read::<Vec<crate::model::Track>>("tracks-Morning").map(|tracks| tracks.len());
        assert_eq!(cached(), Some(2));
        there.set(&[]);
        there.load(&mut test, "Morning");
        assert_eq!(cached(), Some(2), "an answer in doubt is not cached");
        there.load(&mut test, "Morning");
        assert_eq!(cached(), Some(0));
        assert_eq!(on_disk(&test, &[1, 2]), Vec::<u64>::new());
    }

    #[test]
    fn an_empty_cache_does_not_hide_what_is_kept() {
        let _cache = crate::cache::test_dir();
        let mut test = app();
        keep(&mut test, "Morning", &[1, 2]);
        crate::cache::write("tracks-Morning", &Vec::<crate::model::Track>::new());
        play(&mut test, "Morning");
        assert_eq!(queued(&test), [1, 2]);
        test.app.open_playlist_from(&list("Morning", "monday", 2));
        assert_eq!(open_ids(&test), [1, 2]);
    }

    #[test]
    fn a_song_unliked_here_is_not_played_from_the_liked_songs() {
        let _cache = crate::cache::test_dir();
        let there = Served::new(&[1, 2, 3]);
        let mut test = app();
        there.load(&mut test, LIKED_UUID);
        test.app.set_liked(2, false);
        there.set(&[1, 3]);
        relay(&mut test, &there.wire);
        play(&mut test, LIKED_UUID);
        assert_eq!(queued(&test), [1, 3]);
    }

    #[test]
    fn an_answer_that_is_dropped_is_not_cached() {
        let _cache = crate::cache::test_dir();
        let mut there = There::new(3);
        let (mut test, _) = started(&there);
        test.app.request_collection("Morning");
        let old = there.songs_answer("Morning", test.app.net.sent());
        there.songs.get_mut("Morning").unwrap().push(502);
        test.app.send_change(Cmd::AddToPlaylist { uuid: "Morning".into(), title: "Morning".into(), songs: vec![Song::from(&song(502))] });
        asked(&mut test);
        test.events.send(old).unwrap();
        test.app.handle_net_events();
        assert!(std::iter::from_fn(|| test.commands.try_recv().ok()).all(|cmd| !matches!(cmd, Cmd::CacheList { .. })));
    }

    #[test]
    fn the_interface_writes_and_reads_no_list_for_the_cache() {
        let _cache = crate::cache::test_dir();
        let there = There::new(3);
        let mut test = app();
        test.app.request_collection("Morning");
        asked(&mut test);
        test.events.send(there.songs_answer("Morning", test.app.net.sent())).unwrap();
        test.events.send(removed("Morning", &[500])).unwrap();
        test.app.handle_net_events();
        assert!(crate::cache::read::<Vec<crate::model::Track>>("tracks-Morning").is_none());
        let left: Vec<String> = std::iter::from_fn(|| test.commands.try_recv().ok())
            .filter_map(|cmd| match cmd {
                Cmd::CacheList { uuid, tracks } => Some(format!("keep {uuid} {}", tracks.len())),
                Cmd::UncacheSongs { uuid, entries } => Some(format!("take {} from {uuid}", entries[0].track_id)),
                _ => None,
            })
            .collect();
        assert_eq!(left, ["keep Morning 2", "take 500 from Morning"]);
    }

    #[test]
    fn a_playlist_whose_songs_lag_behind_its_count_is_loaded_once_more() {
        for catches_up in [true, false] {
            let mut there = There::new(3);
            let (mut test, start) = started(&there);
            open(&mut test, &there, "Morning");
            there.lists[0].last_updated = Some("tuesday".into());
            there.lists[0].number_of_tracks = Some(3);
            let mut reloads = Vec::new();
            for minute in 1..=30 {
                if catches_up && minute == 3 {
                    there.songs.get_mut("Morning").unwrap().push(502);
                }
                if check(&mut test, &there, start + minute * MINUTE).contains(&"reload Morning".to_string()) {
                    reloads.push(minute);
                }
            }
            assert_eq!(reloads, [1, 6], "catches up: {catches_up}");
            assert_eq!(open_ids(&test).len(), if catches_up { 3 } else { 2 });
        }
    }

    #[test]
    fn a_look_noted_behind_one_that_fails_is_made_at_once() {
        let there = There::new(3);
        let (mut test, start) = started(&there);
        open(&mut test, &there, LIKED_UUID);
        test.app.check_for_changes(start + MINUTE);
        asked(&mut test);
        test.app.set_liked(1001, false);
        assert_eq!(asked(&mut test), Vec::<String>::new());
        let fail = |test: &mut TestApp| {
            test.events.send(Ev::CheckFailed { what: LIKED_UUID.into(), is_refused: false }).unwrap();
            test.app.handle_net_events();
        };
        fail(&mut test);
        assert_eq!(asked(&mut test), ["check liked"]);
        fail(&mut test);
        assert_eq!(asked(&mut test), Vec::<String>::new());
    }
}
