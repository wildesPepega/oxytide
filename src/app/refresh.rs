//! Changes made in another TIDAL client: now and then a cheap look, and a list is loaded only if it
//! has changed.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::{list_rows, App, ListSort, Sight, LIKED_UUID};
use crate::model::{LikedStamp, Playlist, Track};
use crate::net::Cmd;

/// A window that is looked at again is checked at once, but not after every switch back and forth.
const WOKEN: Duration = Duration::from_secs(15);
const EVERY: Duration = Duration::from_secs(60);
const SLOWEST: Duration = Duration::from_secs(10 * 60);
/// An answer that has not come for so long never will.
const LOST: Duration = Duration::from_secs(5 * 60);
/// The list of the user's playlists, where a list is named by its id.
pub(super) const PLAYLISTS: &str = "playlists";

/// When one of the two things was last looked at.
struct Watched {
    asked: Instant,
    waiting: Option<Instant>,
    failures: u32,
    quiet_until: Option<Instant>,
}

impl Watched {
    fn new(now: Instant) -> Self {
        Self { asked: now, waiting: None, failures: 0, quiet_until: None }
    }

    fn is_due(&self, now: Instant, is_woken: bool) -> bool {
        if self.waiting.is_some_and(|since| now < since + LOST) || self.quiet_until.is_some_and(|until| now < until) {
            return false;
        }
        let since = now.saturating_duration_since(self.asked);
        since >= (EVERY * (1 << self.failures.min(8))).min(SLOWEST) || is_woken && self.failures == 0 && since >= WOKEN
    }

    fn sent(&mut self, now: Instant) {
        self.asked = now;
        self.waiting = Some(now);
    }

    fn answered(&mut self) {
        self.waiting = None;
        self.failures = 0;
    }

    fn failed(&mut self) {
        self.waiting = None;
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

pub(super) struct Refresh {
    liked: Watched,
    playlists: Watched,
    /// Whether the window could be seen, and had the focus, at the last look.
    was: (bool, bool),
    /// The liked songs as TIDAL sent them last, and what they were then.
    songs: Arc<Vec<Track>>,
    stamp: Option<LikedStamp>,
    /// For each list the number of the last own change that touched it.
    changed: HashMap<String, u64>,
    /// Playlists that are no longer as their songs were loaded.
    stale: HashSet<String>,
    /// Changed here: the new date of these is no news.
    edited: HashSet<String>,
    reloading: Option<(String, Instant)>,
    pub seen: Option<Seen>,
    /// How far the page has to scroll to keep its rows where they are.
    shift: f32,
}

impl Refresh {
    pub fn new(now: Instant) -> Self {
        Self {
            liked: Watched::new(now),
            playlists: Watched::new(now),
            was: (true, true),
            songs: Arc::default(),
            stamp: None,
            changed: HashMap::new(),
            stale: HashSet::new(),
            edited: HashSet::new(),
            reloading: None,
            seen: None,
            shift: 0.0,
        }
    }

    /// What failed for lack of a connection says nothing about the next look.
    pub fn back_online(&mut self) {
        self.liked.failures = 0;
        self.playlists.failures = 0;
    }

    pub fn is_stale(&self, uuid: &str) -> bool {
        self.stale.contains(uuid)
    }

    /// A load that was asked for by hand, or at the start.
    pub fn loading(&mut self, uuid: &str) {
        if uuid == LIKED_UUID {
            self.liked.waiting = Some(Instant::now());
        }
        self.stale.remove(uuid);
    }

    pub fn load_failed(&mut self, uuid: &str) {
        if uuid == LIKED_UUID {
            self.liked.failed();
        } else {
            self.stale.insert(uuid.to_string());
        }
    }

    pub fn check_failed(&mut self, what: &str, is_refused: bool) {
        match what {
            LIKED_UUID => self.liked.failed(),
            PLAYLISTS => self.playlists.failed(),
            uuid => {
                self.reloading = None;
                self.stale.insert(uuid.to_string());
                self.playlists.failed();
            }
        }
        if is_refused {
            self.liked.refused();
            self.playlists.refused();
        }
    }

    pub fn liked_unchanged(&mut self) {
        self.liked.answered();
    }

    pub fn liked_loaded(&mut self, songs: Arc<Vec<Track>>, stamp: Option<LikedStamp>) {
        self.liked.answered();
        (self.songs, self.stamp) = (songs, stamp);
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

    pub fn songs_loaded(&mut self, uuid: &str) {
        if self.reloading.take_if(|(waited, _)| waited == uuid).is_some() {
            self.playlists.failures = 0;
        }
    }

    pub fn playlists_loaded(&mut self, before: &[Playlist], now: &[Playlist]) {
        let stamp = |p: &Playlist| (p.last_updated.clone(), p.number_of_tracks, p.number_of_videos);
        let before: HashMap<&str, &Playlist> = before.iter().map(|p| (p.uuid.as_str(), p)).collect();
        // The first list after an own change is the one that says it.
        let edited = std::mem::take(&mut self.edited);
        for playlist in now {
            let is_news = before.get(playlist.uuid.as_str()).is_some_and(|old| stamp(old) != stamp(playlist));
            if is_news && !edited.contains(&playlist.uuid) {
                self.stale.insert(playlist.uuid.clone());
            }
        }
        self.playlists.waiting = None;
    }

    /// The offset that keeps the rows of the open list where they are, once after they have changed.
    pub fn take_scroll(&mut self, open: Option<&str>) -> Option<f32> {
        let shift = std::mem::take(&mut self.shift);
        // another page is drawn: where the list was left says nothing about where it is opened again
        self.seen.take_if(|seen| Some(seen.uuid.as_str()) != open);
        self.seen.as_ref().filter(|_| shift != 0.0).map(|seen| seen.offset + shift)
    }

    pub fn scrolled_to(&mut self, open: Option<&str>, offset: f32) {
        if let Some(seen) = self.seen.as_mut().filter(|seen| Some(seen.uuid.as_str()) == open) {
            seen.offset = offset;
        }
    }

    /// Takes in where the new songs of an open list have moved the rows that are seen.
    pub fn keep_place(&mut self, uuid: &str, old: &[Track], new: &[Track], filter: &str, sort: ListSort) {
        let Some(seen) = self.seen.as_mut().filter(|seen| seen.uuid == uuid) else { return };
        // a song can be in a list more than once
        let keys = |tracks: &[Track], rows: &[usize]| {
            let mut count: HashMap<u64, u32> = HashMap::new();
            let mut key = |id| {
                let nth = count.entry(id).or_default();
                *nth += 1;
                (id, *nth)
            };
            rows.iter().map(|&i| key(tracks[i].id)).collect::<Vec<_>>()
        };
        let before = keys(old, &list_rows(old, filter, sort));
        let after = keys(new, &list_rows(new, filter, sort));
        let after: HashMap<(u64, u32), usize> = after.into_iter().enumerate().map(|(row, key)| (key, row)).collect();
        let stays = before.iter().enumerate().skip(seen.row).find_map(|(was, key)| Some((was, *after.get(key)?)));
        if let Some((was, is)) = stays {
            self.shift += (is as f32 - was as f32) * seen.pitch;
            seen.row = (seen.row + is).saturating_sub(was);
        }
    }
}

impl App {
    /// Looks whether the liked songs or the playlists have changed, if it is time to.
    pub(super) fn check_for_changes(&mut self, now: Instant) {
        let is_seen = self.egui_ctx.is_some() && !self.window_hidden && self.sight != Sight::Hidden;
        let is_focused = is_seen && self.sight == Sight::Full;
        let was = std::mem::replace(&mut self.refresh.was, (is_seen, is_focused));
        if !is_seen || self.offline || self.user.is_none() {
            return;
        }
        let is_woken = !was.0 || is_focused && !was.1;
        if self.refresh.liked.is_due(now, is_woken) && self.net.send(self.liked_check()) {
            self.refresh.liked.sent(now);
        }
        let is_reloading = self.refresh.reloading.as_ref().is_some_and(|(_, since)| now < *since + LOST);
        // a playlist that comes in above an open menu of another one closes it
        let has_menu = self.egui_ctx.as_ref().is_some_and(super::pieces::shows_context_menu);
        if !is_reloading && !has_menu && self.refresh.playlists.is_due(now, is_woken) && self.net.send(Cmd::CheckPlaylists) {
            self.refresh.playlists.sent(now);
        }
    }

    fn liked_check(&self) -> Cmd {
        Cmd::CheckLiked { known: self.refresh.stamp, songs: self.refresh.songs.clone() }
    }

    /// Sends what changes something in the account, and notes which answers it makes old.
    pub(super) fn send_change(&mut self, cmd: Cmd) {
        let touched: Vec<String> = match &cmd {
            Cmd::SetLiked { .. } => vec![LIKED_UUID.into()],
            Cmd::AddToPlaylist { uuid, .. } | Cmd::RemoveFromPlaylist { uuid, .. } | Cmd::EditPlaylist { uuid, .. } | Cmd::DeletePlaylist { uuid } => {
                vec![uuid.clone(), PLAYLISTS.into()]
            }
            _ => vec![PLAYLISTS.into()],
        };
        if let Cmd::RemoveFromPlaylist { uuid, .. } | Cmd::EditPlaylist { uuid, .. } = &cmd {
            self.refresh.edited.insert(uuid.clone());
        }
        if self.net.send(cmd) {
            let number = self.net.changes();
            self.refresh.changed.extend(touched.into_iter().map(|what| (what, number)));
        }
    }

    /// The answer was asked for before the last own change of this list: it may undo it.
    pub(super) fn is_outdated(&self, what: &str, asked: u64) -> bool {
        self.refresh.changed.get(what).is_some_and(|&last| asked < last)
    }

    /// In place of an outdated list of songs.
    pub(super) fn ask_again_for_songs(&mut self, uuid: &str) {
        let is_open = self.open_playlist.as_ref().is_some_and(|open| open.uuid == uuid);
        let is_awaited = self.pending.iter().any(|(pl, _)| pl.uuid == uuid) || self.open_playlist.as_ref().is_some_and(|open| open.uuid == uuid && open.loading);
        if uuid == LIKED_UUID {
            self.refresh.liked.waiting = None;
        }
        self.refresh.reloading.take_if(|(waited, _)| waited == uuid);
        if is_awaited {
            self.request_collection(uuid);
        } else if uuid == LIKED_UUID {
            if self.net.send(self.liked_check()) {
                self.refresh.liked.sent(Instant::now());
            }
        } else if is_open || self.downloads.collection(super::collection_kind(uuid), uuid).is_some() {
            self.reload(uuid.to_string());
        }
    }

    pub(super) fn ask_again_for_playlists(&mut self) {
        if self.net.send(Cmd::CheckPlaylists) {
            self.refresh.playlists.sent(Instant::now());
        }
    }

    fn reload(&mut self, uuid: String) {
        self.refresh.stale.remove(&uuid);
        if self.net.send(Cmd::RefreshPlaylist { uuid: uuid.clone() }) {
            self.refresh.reloading = Some((uuid, Instant::now()));
        }
    }

    /// After a new list of playlists: the open one is loaded again if it has changed.
    pub(super) fn reload_open_playlist(&mut self) {
        let open = self.open_playlist.as_ref().map(|open| &open.uuid);
        let is_stale = |uuid: &&String| self.refresh.is_stale(uuid) && self.playlists.iter().any(|p| p.uuid == **uuid);
        match open.filter(is_stale).cloned() {
            Some(uuid) => self.reload(uuid),
            None => self.refresh.playlists.failures = 0,
        }
    }

    #[cfg(test)]
    fn age_checks(&mut self, by: Duration) {
        for watched in [&mut self.refresh.liked, &mut self.refresh.playlists] {
            watched.asked = watched.asked.checked_sub(by).unwrap();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::time::{Duration, Instant};

    use eframe::egui::{self, Event, Modifiers, MouseWheelUnit, PointerButton};

    use super::super::test_app::{song, Drawn, TestApp};
    use super::super::{ListSort, PlAction, View, LIKED_UUID};
    use crate::model::{LikedStamp, Playlist};
    use crate::net::{Cmd, Ev};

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
            Ev::PlaylistTracks { uuid: LIKED_UUID.into(), tracks: self.liked.iter().map(|&id| song(id)).collect(), stamp: Some(self.stamp()), asked }
        }

        fn songs_answer(&self, uuid: &str, asked: u64) -> Ev {
            let ids = self.songs.get(uuid).cloned().unwrap_or_default();
            Ev::PlaylistTracks { uuid: uuid.into(), tracks: ids.into_iter().map(song).collect(), stamp: None, asked }
        }

        /// Answers what the app has asked for and says what that was.
        fn answer(&self, test: &mut TestApp) -> Vec<String> {
            let mut asked = Vec::new();
            let n = test.app.net.changes();
            while let Ok(cmd) = test.commands.try_recv() {
                let (what, answer) = match cmd {
                    Cmd::LoadFavorites => ("load liked".to_string(), self.liked_answer(n)),
                    Cmd::CheckLiked { known, .. } if known == Some(self.stamp()) => ("check liked".into(), Ev::LikedUnchanged),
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
        test.events.send(Ev::LikedUnchanged).unwrap();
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
        test.events.send(there.liked_answer(0)).unwrap();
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
            let before = test.app.net.changes();
            test.app.set_liked(2000, true);
            asked(&mut test);
            test.events.send(there.liked_answer(before)).unwrap();
            test.app.handle_net_events();
            assert!(test.app.liked_ids.contains(&2000), "{command}");
            assert_eq!(test.app.liked_count, Some(4), "{command}");
            // asked for again, and what comes now counts
            let again = asked(&mut test);
            assert_eq!(again, ["check liked"], "{command}");
            let n = test.app.net.changes();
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
        let before = test.app.net.changes();
        test.app.remove_from_open_playlist(&song(500), 0);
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
        let before = test.app.net.changes();
        test.app.delete_playlist("Morning".into());
        asked(&mut test);
        test.events.send(Ev::Playlists(there.lists.clone(), before)).unwrap();
        test.app.handle_net_events();
        assert!(test.app.playlists.is_empty());
        assert_eq!(asked(&mut test), ["check lists"]);
    }

    #[test]
    fn every_change_of_the_account_outdates_older_answers() {
        let there = There::new(3);
        let add = |test: &mut TestApp| test.app.apply_track_action(song(9), super::super::TrackAction::AddToPlaylist { uuid: "Morning".into(), title: "Morning".into() });
        let (mut test, _) = started(&there);
        let before = test.app.net.changes();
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
        test.app.remove_from_open_playlist(&song(500), 0);
        asked(&mut test);
        // the worker answers a removal with the songs and then the lists
        there.songs.get_mut("Morning").unwrap().remove(0);
        there.lists[0] = list("Morning", "tuesday", 1);
        let n = test.app.net.changes();
        test.events.send(there.songs_answer("Morning", n)).unwrap();
        test.events.send(Ev::Playlists(there.lists.clone(), n)).unwrap();
        test.app.handle_net_events();
        assert_eq!(asked(&mut test), Vec::<String>::new());
        assert_eq!(check(&mut test, &there, start + MINUTE), ["check liked", "check lists"]);
    }

    #[test]
    fn a_changed_playlist_is_not_played_from_what_was_kept() {
        let mut there = There::new(3);
        let (mut test, start) = started(&there);
        test.app.downloads.sign_in(1);
        test.app.keep_collection("Morning", "Morning", None, vec![song(500), song(501)]);
        there.lists[0].last_updated = Some("tuesday".into());
        there.songs.get_mut("Morning").unwrap().push(502);
        check(&mut test, &there, start + MINUTE);
        test.app.queue.clear();
        test.app.current = None;
        test.app.with_tracks_of(there.lists[0].clone(), PlAction::Queue);
        assert!(test.app.queue.is_empty(), "the old songs were taken");
        assert_eq!(there.answer(&mut test), ["load Morning"]);
        assert_eq!(test.app.queue.iter().map(|t| t.id).collect::<Vec<_>>(), [500, 501, 502]);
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
            Cmd::CheckLiked { known, songs } => Some((known, songs.iter().map(|t| t.id).collect::<Vec<_>>())),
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
        check(&mut test, &there, start + MINUTE);
        let kept: Vec<u64> = test.app.downloads.collection("liked", LIKED_UUID).unwrap().tracks.iter().map(|t| t.id).collect();
        assert_eq!(kept, [1002, 1000]);
    }

    #[test]
    fn an_answer_after_signing_out_changes_nothing() {
        let there = There::new(3);
        let (mut test, _) = started(&there);
        test.app.logout();
        let n = test.app.net.changes();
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
        let before = test.app.net.changes();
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
        let n = test.app.net.changes();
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
        let before = test.app.net.changes();
        test.app.remove_from_open_playlist(&song(500), 0);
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
            ("on top", ListSort::Original, ""),
            ("two on top", ListSort::Original, ""),
            ("one above gone", ListSort::Original, ""),
            ("the top rows gone", ListSort::Original, ""),
            ("on top", ListSort::Title, ""),
            ("on top", ListSort::Original, "song 1"),
        ] {
            let mut there = There::new(80);
            let (mut test, start) = shown(&there);
            test.app.list_sort = sort;
            test.app.list_filter = filter.into();
            let before = titles(&wheel(&mut test, -900.0));
            assert!(before.len() > 4, "{change} {sort:?}: {before:?}");
            let (top, at) = before[1];
            match change {
                "on top" if sort == ListSort::Title => there.liked.insert(0, 100),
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
            assert_eq!((test.app.list_sort, test.app.list_filter.as_str()), (sort, filter));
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
    fn a_list_opened_again_is_not_scrolled_to_where_it_was_left() {
        let mut there = There::new(80);
        let (mut test, _) = shown(&there);
        let top = titles(&test.frame(vec![]))[0].1;
        wheel(&mut test, -900.0);
        test.app.go_home();
        test.frame(vec![]);
        test.app.open_playlist_from(&list(LIKED_UUID, "", 0));
        asked(&mut test);
        let song = |id| super::super::test_app::song(id);
        test.app.open_playlist.as_mut().unwrap().tracks = std::sync::Arc::new(there.liked.iter().map(|&id| song(id)).collect());
        test.app.open_playlist.as_mut().unwrap().loading = false;
        there.liked.insert(0, 2000);
        test.events.send(there.liked_answer(0)).unwrap();
        test.app.handle_net_events();
        test.frame(vec![]);
        assert_eq!(titles(&test.frame(vec![]))[0], (2000, top));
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
}
