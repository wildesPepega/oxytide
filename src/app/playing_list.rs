//! The list that the playing song was started from, and the way to the song in it.

use std::time::Duration;

use eframe::egui::style::ScrollAnimation;
use eframe::egui::{self, Ui};

use super::pieces::SHRINK_SECONDS;
use super::{ellipsize, App, OpenPlaylist, View, LIKED_UUID};
use crate::model::{Artist, Entry, Playlist, Track};
use crate::ui;

/// The page changes its height while the rows of the view get lower, so the song is kept in the middle for longer
/// than that takes.
const HELD: f64 = 2.0 * SHRINK_SECONDS as f64;

/// The song that the page is to be scrolled to.
pub(super) struct SoughtSong {
    list: String,
    pub entry: Entry,
    /// What the page showed only. Another one is what the user wants to see now.
    filter: String,
    /// Whether the songs known before were in doubt.
    was_in_doubt: bool,
    /// A look for changes of the list has failed since. The liked songs have no other trace of that.
    is_unchecked: bool,
    /// Since when it is in the middle of the page. `None` while its list is not there yet.
    found: Option<f64>,
    /// How far the page was scrolled.
    offset: f32,
}

/// Where the entry is, or else the first copy of its song.
fn place_in(tracks: &[Track], entry: &Entry) -> Option<usize> {
    let is_entry = |track: &Track| entry.item_id.is_some() && track.item_id == entry.item_id;
    tracks.iter().position(is_entry).or_else(|| tracks.iter().position(|track| track.id == entry.track_id))
}

impl App {
    /// Before the songs of `list` start to play.
    pub(super) fn note_list(&mut self, list: &Playlist) {
        // the card of an artist is about the popular songs
        let artist = list.creator.as_ref().filter(|_| list.uuid.starts_with("artist:")).and_then(|artist| artist.name.clone());
        let list = Playlist { title: artist.unwrap_or_else(|| list.title.clone()), ..list.clone() };
        let of_jam = self.jam.as_ref().and_then(|jam| jam.saved.playing_from.as_deref());
        let (now, steps) = (self.playing_from.as_deref(), &self.queue_steps);
        let can_play = |uuid: &str| now == Some(uuid) || of_jam == Some(uuid) || steps.has_list(uuid);
        self.noted.retain(|noted| noted.uuid != list.uuid && can_play(&noted.uuid));
        self.noted.push(list);
    }

    pub(super) fn forget_list(&mut self, uuid: &str) {
        self.noted.retain(|noted| noted.uuid != uuid);
        self.cfg.last_list.take_if(|last| last.uuid == uuid);
        self.touch();
    }

    /// Goes to the settings with the song.
    pub(super) fn keep_source(&mut self) {
        self.cfg.last_source.clone_from(&self.playing_from);
        self.cfg.last_list = self.playing_from.as_deref().and_then(|uuid| self.named_list(uuid));
    }

    /// The list that the current song was started from, if it has a name.
    pub(super) fn playing_list(&self) -> Option<Playlist> {
        if self.in_jam() || self.current.is_none() {
            return None;
        }
        self.named_list(self.playing_from.as_deref()?)
    }

    /// What the menu of the current song calls the list. The menu has the artist already.
    pub(super) fn list_in_menu(&self) -> Option<String> {
        self.playing_list().filter(|list| !list.uuid.starts_with("artist:")).map(|list| ellipsize(&list.title, 32))
    }

    /// Opens the list that the current song was started from, at that song.
    pub(super) fn go_to_playing(&mut self) {
        if let Some(entry) = self.current.as_ref().map(Entry::from) {
            self.show_in_list(entry);
        }
    }

    /// The same for a song that was the current one when its menu opened.
    pub(super) fn show_in_list(&mut self, entry: Entry) {
        let Some(list) = self.playing_list() else {
            return self.toast("This song was not started from a list".into());
        };
        if let Some(id) = list.uuid.strip_prefix("artist:").and_then(|id| id.parse().ok()) {
            return self.open_artist(id, Some(Artist { id, name: list.title, ..Default::default() }));
        }
        let was_in_doubt = self.refresh.is_in_doubt(&list.uuid);
        // before the list is asked for, which can fail at once
        self.sought = Some(SoughtSong { list: list.uuid.clone(), entry, filter: String::new(), was_in_doubt, is_unchecked: false, found: None, offset: 0.0 });
        // without songs, the last load may have failed
        let is_there = |open: &OpenPlaylist| open.uuid == list.uuid && (open.loading || !open.tracks.is_empty());
        if self.view == View::Playlists && self.open_playlist.as_ref().is_some_and(is_there) {
            self.show_page();
        } else {
            self.open_playlist_from(&list);
        }
        if let Some(sought) = &mut self.sought {
            sought.filter.clone_from(&self.list_filter);
        }
        if let Some(ctx) = &self.egui_ctx {
            ui::repaint_in(ctx, Duration::ZERO);
        }
    }

    /// Before the page is drawn. Another page and the wheel call the way to the song off.
    pub(super) fn leave_sought(&mut self, ui: &Ui, list: Option<&str>) {
        let is_turned = || ui.input(|input| input.raw_scroll_delta.y != 0.0) && ui.rect_contains_pointer(ui.max_rect());
        self.sought.take_if(|sought| Some(sought.list.as_str()) != list || is_turned());
    }

    /// After the page was drawn: so does the scroll bar.
    pub(super) fn sought_scrolled_to(&mut self, ctx: &egui::Context, offset: f32) {
        self.sought.take_if(|sought| {
            let was = std::mem::replace(&mut sought.offset, offset);
            was != offset && ctx.input(|input| input.pointer.any_down())
        });
    }

    /// Which song of the open list the page is to show in its middle.
    pub(super) fn find_sought(&mut self, ui: &Ui, open: &OpenPlaylist) -> Option<usize> {
        let now = ui.input(|input| input.time);
        self.sought.take_if(|sought| sought.filter != self.list_filter || sought.found.is_some_and(|found| now > found + HELD));
        let sought = self.sought.as_mut()?;
        let Some(index) = place_in(&open.tracks, &sought.entry) else {
            let is_awaited = self.refresh.is_awaited(&open.uuid);
            if open.loading || is_awaited && !self.offline {
                return None;
            }
            let is_in_doubt = sought.is_unchecked || if is_awaited { sought.was_in_doubt } else { self.refresh.is_in_doubt(&open.uuid) };
            self.sought = None;
            let said = if is_in_doubt { "Could not find this song in" } else { "This song is not in" };
            self.toast(format!("{said} “{}”", open.title));
            return None;
        };
        if sought.found.is_none() {
            sought.found = Some(now);
            if !self.shown_rows.of(open, &self.list_filter, self.list_order).contains(&index) {
                self.list_filter.clear();
                sought.filter.clear();
            }
        }
        Some(index)
    }

    pub(super) fn sought_unchecked(&mut self, uuid: &str) {
        if let Some(sought) = self.sought.as_mut().filter(|sought| sought.list == uuid) {
            sought.is_unchecked = true;
        }
    }

    /// Its songs could not be loaded.
    pub(super) fn sought_failed(&mut self, uuid: &str) {
        self.sought.take_if(|sought| sought.list == uuid && sought.found.is_none());
    }

    /// Not with an animation, which would ask for the cover of every row on the way.
    pub(super) fn scroll_to_sought(ui: &Ui, row: egui::Rect) {
        ui.scroll_to_rect_animation(row, Some(egui::Align::Center), ScrollAnimation::none());
    }

    fn named_list(&self, uuid: &str) -> Option<Playlist> {
        if uuid == LIKED_UUID {
            return Some(self.liked_songs());
        }
        let mut known = self.playlists.iter().chain(self.saved.iter().map(|saved| &saved.list)).chain(&self.noted);
        known.find(|list| list.uuid == uuid && !list.title.is_empty()).cloned()
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use eframe::egui::{pos2, vec2, Event, Modifiers, MouseWheelUnit, PointerButton, Pos2, Rect};

    use super::*;
    use crate::app::jam::tests::in_jam;
    use crate::app::pieces::tests::{flood, place, COVER, WINDOW};
    use crate::app::pieces::Drawer;
    use crate::app::test_app::{song, Drawn, TestApp};
    use crate::app::{ListSort, PlAction, View};
    use crate::config::{self, Settings};
    use crate::model::{Artist, ArtistPage, PlaylistCreator, Track};
    use crate::net::{Cmd, Ev};
    use crate::theme::read::read;
    use crate::ui::icons;

    fn app() -> TestApp {
        TestApp::new(vec2(1440.0, 900.0))
    }

    fn songs(ids: std::ops::Range<u64>) -> Vec<Track> {
        ids.map(song).collect()
    }

    fn list(uuid: &str, title: &str) -> Playlist {
        Playlist { uuid: uuid.into(), title: title.into(), ..Default::default() }
    }

    fn plays(test: &mut TestApp, uuid: &str, title: &str, ids: std::ops::Range<u64>) {
        test.app.use_tracks(&list(uuid, title), PlAction::Play, songs(ids));
    }

    /// The name of the list that plays.
    fn name(test: &TestApp) -> Option<String> {
        test.app.playing_list().map(|list| list.title)
    }

    fn click(test: &mut TestApp, text: &str) {
        let at = test.frame(vec![]).texts(text)[0].center();
        test.click(at);
    }

    fn start(dir: &Path) -> TestApp {
        let mut test = app();
        test.app.cfg = serde_json::from_slice::<Settings>(&std::fs::read(dir.join("settings.json")).unwrap()).unwrap();
        test.app.playlists.clear();
        test.app.playing = false;
        test.app = test.app.begin(None);
        test
    }

    #[test]
    fn a_list_is_known_by_name() {
        let mut test = app();
        assert_eq!(name(&test), None, "the queue came from nowhere");
        plays(&mut test, "album:5", "Blue Hours", 10..14);
        assert_eq!(name(&test).as_deref(), Some("Blue Hours"), "a card, which may be gone from the page by now");

        let artist = Playlist { creator: Some(PlaylistCreator { id: None, name: Some("Marlow".into()) }), ..list("artist:9", "Marlow · Top tracks") };
        test.app.use_tracks(&artist, PlAction::Shuffle, songs(10..14));
        assert_eq!(name(&test).as_deref(), Some("Marlow"), "the card of an artist");

        for (what, button) in [("a row", "Song 23"), ("all", "Play all"), ("shuffled", "Shuffle")] {
            let mut test = app();
            test.open_songs(4);
            let open = test.app.open_playlist.as_mut().unwrap();
            (open.uuid, open.title, open.tracks) = ("mix:1".into(), "Rainy Day".into(), songs(20..30).into());
            click(&mut test, button);
            assert_eq!(name(&test).as_deref(), Some("Rainy Day"), "{what} of the open list");
        }

        for button in ["Play", "Shuffle", "Song 23"] {
            let mut test = app();
            let page = ArtistPage { artist: Artist { id: 9, name: "Marlow".into(), ..Default::default() }, top_tracks: songs(20..24), done: true, ..Default::default() };
            test.app.artist_pages.insert(9, page, 1);
            (test.app.view, test.app.current_artist) = (View::Artist, Some(9));
            click(&mut test, button);
            assert_eq!(name(&test).as_deref(), Some("Marlow"), "{button} on the page of an artist");
        }

        let mut test = app();
        test.app.playing_from = Some(LIKED_UUID.into());
        assert_eq!(name(&test).as_deref(), Some("Liked Songs"));
        test.app.play_tracks(songs(10..14), 0, None);
        assert_eq!(name(&test), None, "a song of the search");
        plays(&mut test, "Morning", "Morning", 20..24);
        test.app.current = None;
        assert_eq!(name(&test), None, "nothing plays");
    }

    #[test]
    fn the_first_songs_of_an_empty_queue_have_a_list_too() {
        let mut test = app();
        test.app.queue.clear();
        test.app.current = None;
        test.app.use_tracks(&list("album:5", "Blue Hours"), PlAction::Queue, songs(10..14));
        assert_eq!(name(&test).as_deref(), Some("Blue Hours"));
        test.app.use_tracks(&list("album:6", "Night Bloom"), PlAction::Queue, songs(20..24));
        assert_eq!(name(&test).as_deref(), Some("Blue Hours"), "songs added behind it change nothing");
    }

    #[test]
    fn a_renamed_playlist_has_its_new_name() {
        let mut test = app();
        plays(&mut test, "Evening", "Evening", 10..14);
        assert_eq!(name(&test).as_deref(), Some("Evening"));
        test.app.playlists[1].title = "Late Evening".into();
        assert_eq!(name(&test).as_deref(), Some("Late Evening"));
    }

    #[test]
    fn the_name_is_there_after_a_restart() {
        let dir = config::test_dir();
        let mut test = app();
        test.app.cfg.tray = false;
        plays(&mut test, "album:5", "Blue Hours", 10..14);
        test.app.finish();
        let mut test = start(&dir.0);
        assert_eq!(test.app.playing_from.as_deref(), Some("album:5"));
        assert_eq!(name(&test).as_deref(), Some("Blue Hours"));

        plays(&mut test, "album:6", "Night Bloom", 20..24);
        assert!(test.app.undo_queue());
        assert_eq!(name(&test).as_deref(), Some("Blue Hours"), "with the queue of the last session");

        // a file of the version before
        test.app.cfg.last_list = None;
        test.app.finish();
        let test = start(&dir.0);
        assert_eq!((test.app.playing_from.as_deref(), name(&test)), (Some("album:5"), None));
    }

    #[test]
    fn the_name_goes_to_the_settings_with_the_song() {
        let mut test = app();
        plays(&mut test, "album:5", "Blue Hours", 10..14);
        let kept = |test: &TestApp| (test.app.cfg.last_source.clone(), test.app.cfg.last_list.as_ref().map(|list| list.uuid.clone()));
        assert_eq!(kept(&test), (Some("album:5".into()), Some("album:5".into())));
        test.app.play_tracks(songs(20..24), 0, None);
        assert_eq!(kept(&test), (None, None));
        test.app.playing = false;
        assert!(test.app.undo_queue());
        assert_eq!(kept(&test), (Some("album:5".into()), Some("album:5".into())));
    }

    #[test]
    fn undo_brings_back_the_list_of_the_old_queue() {
        let mut test = app();
        for n in 0..12 {
            plays(&mut test, &format!("album:{n}"), &format!("Album {n}"), 10 * n + 10..10 * n + 14);
        }
        for n in (1..11).rev() {
            assert!(test.app.undo_queue(), "{n}");
            assert_eq!(name(&test), Some(format!("Album {n}")));
        }
        assert!(test.app.noted.len() <= 12, "a list that cannot come back is forgotten: {}", test.app.noted.len());
        plays(&mut test, "album:50", "Album 50", 700..704);
        plays(&mut test, "album:51", "Album 51", 710..714);
        assert!(test.app.noted.len() <= 4, "{}", test.app.noted.len());
    }

    #[test]
    fn a_jam_has_no_list() {
        let (mut test, _) = in_jam(3);
        test.app.playing_from = Some("Morning".into());
        assert_eq!(name(&test), None);
        test.app.use_tracks(&list("album:6", "Night Bloom"), PlAction::Play, songs(20..24));
        assert_eq!(name(&test), None);
        test.app.jam_leave(None);
        test.app.playing_from = Some("Morning".into());
        assert_eq!(name(&test).as_deref(), Some("Morning"));
    }

    #[test]
    fn the_list_from_before_a_jam_has_its_name() {
        let (mut test, _) = in_jam(3);
        let before = list("album:5", "Blue Hours");
        test.app.jam_leave(None);
        test.app.use_tracks(&before, PlAction::Play, songs(10..14));
        let _asked = crate::app::jam::tests::joins(&mut test, &[1, 2], Some(1));
        for n in 20..24 {
            test.app.use_tracks(&list(&format!("album:{n}"), "Other"), PlAction::Queue, songs(n..n + 1));
        }
        test.app.jam_leave(None);
        assert_eq!(name(&test).as_deref(), Some("Blue Hours"));
    }

    #[test]
    fn signing_out_forgets_the_list() {
        let mut test = app();
        plays(&mut test, "album:5", "Blue Hours", 10..14);
        test.app.logout();
        assert!(test.app.cfg.last_list.is_none() && test.app.noted.is_empty() && test.app.playing_from.is_none());
    }

    #[test]
    fn a_deleted_playlist_is_no_list() {
        let mut test = app();
        plays(&mut test, "Evening", "Evening", 10..14);
        assert_eq!((name(&test).as_deref(), test.app.cfg.last_list.is_some()), (Some("Evening"), true));
        test.app.delete_playlist("Evening".into());
        assert_eq!((name(&test), test.app.cfg.last_list.is_none()), (None, true));

        let mut test = app();
        plays(&mut test, "Evening", "Evening", 10..14);
        test.app.play_tracks(songs(20..24), 0, None);
        test.app.delete_playlist("Evening".into());
        test.events.send(Ev::Deleted { uuid: "Evening".into() }).unwrap();
        test.app.handle_net_events();
        assert!(test.app.undo_queue());
        assert_eq!((name(&test), test.app.cfg.last_list.is_none()), (None, true), "its queue has come back, but not the playlist");
    }

    const BOARD: &str = include_str!("../../examples/themes/board.toml");

    fn themed(theme: &str) -> TestApp {
        let mut test = if theme == "Flood" { flood(WINDOW) } else { app() };
        if theme == "Board" {
            test.pick(read(BOARD).unwrap());
        }
        test.step = 1.0 / 60.0;
        rest(&mut test);
        test
    }

    fn rest(test: &mut TestApp) -> Drawn {
        for _ in 0..60 {
            test.frame(vec![]);
        }
        test.frame(vec![])
    }

    /// What TIDAL says to the last thing it was asked.
    fn answer(test: &mut TestApp, uuid: &str, tracks: Vec<Track>) {
        let asked = test.app.net.sent();
        test.events.send(Ev::PlaylistTracks { uuid: uuid.into(), tracks, stamp: None, whole: true, missing: Vec::new(), asked }).unwrap();
        test.frame(vec![]);
    }

    /// Each with the id of its entry.
    fn entries(ids: impl IntoIterator<Item = u64>) -> Vec<Track> {
        ids.into_iter().enumerate().map(|(n, id)| Track { item_id: Some(format!("entry {n}").as_str().into()), ..song(id) }).collect()
    }

    /// The song at `index` of "Evening", which has these songs, plays.
    fn plays_at(test: &mut TestApp, tracks: Vec<Track>, index: usize) {
        test.app.play_tracks(tracks, index, Some("Evening".into()));
        test.app.loading = None;
    }

    /// "Evening" is shown with these songs before TIDAL has said anything.
    fn knows(test: &mut TestApp, tracks: Vec<Track>) {
        test.app.downloads.sign_in(1);
        test.app.keep_collection("Evening", "Evening", None, tracks);
        test.app.toast = None;
    }

    fn open(test: &mut TestApp, uuid: &str, tracks: Vec<Track>) {
        test.app.open_playlist_from(&list(uuid, uuid));
        answer(test, uuid, tracks);
        rest(test);
    }

    /// The rows with this title on the page, not the song in the player.
    fn rows(test: &TestApp, drawn: &Drawn, title: &str) -> Vec<Rect> {
        let page = place(test, "content");
        drawn.texts(title).into_iter().filter(|text| page.contains(text.center())).collect()
    }

    /// Where the row with this title is on the page, from 0 at its top to 1 at its bottom.
    #[track_caller]
    fn height(test: &mut TestApp, title: &str) -> f32 {
        let drawn = rest(test);
        let found = rows(test, &drawn, title);
        assert_eq!(found.len(), 1, "{title}: {found:?}");
        let page = place(test, "content");
        (found[0].center().y - page.top()) / page.height()
    }

    #[track_caller]
    fn is_in_the_middle(test: &mut TestApp, title: &str, what: &str) {
        let at = height(test, title);
        assert!((1.0 / 3.0..=2.0 / 3.0).contains(&at), "{what}: {title} is at {at}");
    }

    fn wheel(test: &mut TestApp, by: f32) {
        let at = place(test, "content").center();
        test.frame(vec![Event::PointerMoved(at)]);
        test.frame(vec![Event::MouseWheel { unit: MouseWheelUnit::Point, delta: vec2(0.0, -by), modifiers: Modifiers::NONE }]);
    }

    fn said(test: &TestApp) -> Option<&str> {
        test.app.toast.as_ref().map(|(text, _)| text.as_str())
    }

    #[test]
    fn the_page_scrolls_to_the_song() {
        for theme in ["Glass", "Flood", "Board"] {
            for from in ["home", "another list", "the list itself", "the full-screen player", "the full-screen player over the list"] {
                let what = format!("{theme}, from {from}");
                let mut test = themed(theme);
                plays_at(&mut test, songs(1..1001), 699);
                match from {
                    "another list" => open(&mut test, "Morning", songs(1..101)),
                    "the list itself" | "the full-screen player over the list" => open(&mut test, "Evening", songs(1..1001)),
                    _ => {}
                }
                test.app.now_open = from.contains("player");
                rest(&mut test);
                test.app.go_to_playing();
                if !from.contains("list") || from == "another list" {
                    test.frame(vec![]);
                    answer(&mut test, "Evening", songs(1..1001));
                }
                is_in_the_middle(&mut test, "Song 700", &what);
                assert!(!test.app.now_open, "{what}");
                assert_eq!(said(&test), None, "{what}");
                // and the page is free again
                let before = height(&mut test, "Song 700");
                wheel(&mut test, 100.0);
                assert!(height(&mut test, "Song 700") < before - 0.05, "{what}: the page is held");
            }
        }
    }

    #[test]
    fn the_first_and_the_last_song_come_into_view() {
        for (index, title) in [(0, "Song 1"), (999, "Song 1000")] {
            let mut test = themed("Glass");
            plays_at(&mut test, songs(1..1001), index);
            open(&mut test, "Evening", songs(1..1001));
            wheel(&mut test, 3000.0);
            rest(&mut test);
            test.app.go_to_playing();
            height(&mut test, title);
        }
    }

    #[test]
    fn it_goes_to_the_row_in_the_order_shown() {
        let mut test = themed("Glass");
        plays_at(&mut test, songs(1..1001), 9);
        open(&mut test, "Evening", songs(1..1001));
        test.app.set_list_order("Evening", ListSort::Title.into());
        rest(&mut test);
        test.app.go_to_playing();
        is_in_the_middle(&mut test, "Song 10", "by title");
        let drawn = test.frame(vec![]);
        assert_eq!((rows(&test, &drawn, "Song 1").len(), rows(&test, &drawn, "Song 100").len()), (1, 1), "its neighbours by title");

        test.app.set_list_order("Evening", super::super::ListOrder { by: ListSort::Title, is_reversed: true });
        rest(&mut test);
        test.app.go_to_playing();
        height(&mut test, "Song 10");
        let drawn = test.frame(vec![]);
        assert_eq!(rows(&test, &drawn, "Song 1").len(), 1, "the last one, so the page is at its end");
    }

    #[test]
    fn a_filter_that_hides_the_song_is_cleared() {
        let mut test = themed("Glass");
        plays_at(&mut test, songs(1..1001), 699);
        open(&mut test, "Evening", songs(1..1001));
        test.app.list_filter = "song 3".into();
        rest(&mut test);
        test.app.go_to_playing();
        for _ in 0..3 {
            test.frame(vec![]);
        }
        assert!(test.app.sought.is_some(), "the page is still held");
        is_in_the_middle(&mut test, "Song 700", "hidden before");
        assert_eq!(test.app.list_filter, "");

        test.app.list_filter = "nothing".into();
        rest(&mut test);
        test.app.go_to_playing();
        is_in_the_middle(&mut test, "Song 700", "no song shown before");
    }

    #[test]
    fn one_that_shows_it_stays() {
        let mut test = themed("Glass");
        plays_at(&mut test, songs(1..1001), 699);
        open(&mut test, "Evening", songs(1..1001));
        test.app.list_filter = "7".into();
        rest(&mut test);
        test.app.go_to_playing();
        is_in_the_middle(&mut test, "Song 700", "one of 271 rows");
        assert_eq!(test.app.list_filter, "7");
    }

    #[test]
    fn the_copy_that_plays_is_found() {
        let twice = || entries((1..=500).chain([7]).chain(501..=999));
        for (index, neighbour) in [(6, "Song 8"), (500, "Song 501")] {
            let mut test = themed("Glass");
            plays_at(&mut test, twice(), index);
            open(&mut test, "Evening", twice());
            wheel(&mut test, 10_000.0);
            rest(&mut test);
            test.app.go_to_playing();
            height(&mut test, neighbour);
            let drawn = test.frame(vec![]);
            assert_eq!(rows(&test, &drawn, "Song 7").len(), 1, "{index}");
        }

        // no ids: the first one
        let mut test = themed("Glass");
        let bare: Vec<Track> = (1..=500).chain([7]).chain(501..=999).map(song).collect();
        plays_at(&mut test, bare.clone(), 500);
        open(&mut test, "Evening", bare);
        wheel(&mut test, 10_000.0);
        rest(&mut test);
        test.app.go_to_playing();
        height(&mut test, "Song 8");
    }

    #[test]
    fn a_copy_put_back_by_undo_is_found() {
        let twice = || entries((1..=500).chain([7]).chain(501..=999));
        let mut test = themed("Glass");
        plays_at(&mut test, twice(), 500);
        open(&mut test, "Evening", twice());
        let new = std::collections::HashMap::from([("entry 500".into(), "new 1".into())]);
        test.app.ids_changed("Evening", &new);
        rest(&mut test);
        test.app.go_to_playing();
        height(&mut test, "Song 501");

        // on the way there
        let mut test = themed("Glass");
        plays_at(&mut test, twice(), 500);
        knows(&mut test, songs(600..1000));
        test.app.go_to_playing();
        test.app.ids_changed("Evening", &new);
        let mut now = twice();
        now[500].item_id = Some("new 1".into());
        answer(&mut test, "Evening", now.clone());
        height(&mut test, "Song 501");

        // in a queue that comes back
        let mut test = themed("Glass");
        plays_at(&mut test, twice(), 500);
        test.app.play_tracks(songs(2000..2010), 0, None);
        test.app.ids_changed("Evening", &new);
        assert!(test.app.undo_queue());
        open(&mut test, "Evening", now);
        test.app.go_to_playing();
        height(&mut test, "Song 501");
        assert_eq!(test.app.queue[500].item_id.as_deref(), Some("new 1"));
    }

    #[test]
    fn songs_and_queues_that_come_back_have_the_new_ids() {
        let new = std::collections::HashMap::from([("entry 2".into(), "new 1".into())]);
        let mut test = app();
        plays_at(&mut test, entries(1..5), 0);
        assert!(test.app.queue_remove_many(&[2]));
        test.app.ids_changed("Evening", &new);
        assert!(test.app.undo_queue());
        assert_eq!(test.app.queue[2].item_id.as_deref(), Some("new 1"), "a song removed from the queue");

        let (mut test, _) = in_jam(3);
        let saved = &mut test.app.jam.as_mut().unwrap().saved;
        (saved.queue, saved.current) = (entries(1..5), entries(1..5).pop());
        saved.current.as_mut().unwrap().item_id = Some("entry 2".into());
        test.app.ids_changed("Evening", &new);
        let saved = &test.app.jam.as_ref().unwrap().saved;
        assert_eq!([&saved.queue[2], saved.current.as_ref().unwrap()].map(|song| song.item_id.as_deref()), [Some("new 1"); 2], "the queue from before a jam");
    }

    #[test]
    fn a_loading_list_scrolls_when_it_is_there() {
        let mut test = themed("Glass");
        plays_at(&mut test, songs(1..1001), 699);
        test.app.go_to_playing();
        assert!(rest(&mut test).contains("Loading tracks…"));
        assert_eq!(said(&test), None, "nobody knows yet");
        answer(&mut test, "Evening", songs(1..1001));
        is_in_the_middle(&mut test, "Song 700", "loaded");

        // known from before, without the song, which was added elsewhere
        let mut test = themed("Glass");
        plays_at(&mut test, songs(1..1001), 699);
        knows(&mut test, songs(1..600));
        test.app.go_to_playing();
        let drawn = rest(&mut test);
        assert_eq!((rows(&test, &drawn, "Song 1").len(), said(&test)), (1, None), "what is known is shown");
        answer(&mut test, "Evening", songs(1..1001));
        is_in_the_middle(&mut test, "Song 700", "new songs");
    }

    #[test]
    fn songs_that_come_on_the_way_there_do_not_push_it_out() {
        for new in [songs(1..1001), [songs(2000..2040), songs(1..1001)].concat(), songs(100..1001)] {
            for frames in 0..6 {
                let mut test = themed("Flood");
                plays_at(&mut test, songs(1..1001), 699);
                knows(&mut test, songs(1..1001));
                test.app.go_to_playing();
                for _ in 0..frames {
                    test.frame(vec![]);
                }
                answer(&mut test, "Evening", new.clone());
                is_in_the_middle(&mut test, "Song 700", &format!("{} songs after {frames} frames", new.len()));
            }
        }
    }

    #[test]
    fn another_page_or_a_scroll_calls_it_off() {
        for what in ["home and back", "another list and back", "a scroll", "a scroll of what is known", "the scroll bar", "nothing"] {
            let mut test = themed("Glass");
            plays_at(&mut test, songs(1..1001), 699);
            if what.contains("known") || what.contains("bar") {
                knows(&mut test, songs(1..600));
            }
            test.app.go_to_playing();
            rest(&mut test);
            match what {
                "home and back" => {
                    test.app.go_home();
                    test.frame(vec![]);
                    test.app.go_back();
                }
                "another list and back" => {
                    test.app.open_playlist_from(&list("Morning", "Morning"));
                    test.frame(vec![]);
                    test.app.go_back();
                }
                "a scroll" | "a scroll of what is known" => wheel(&mut test, 40.0),
                "the scroll bar" => {
                    let page = place(&test, "content");
                    let bar = |y: f32| pos2(page.right() - 13.0, page.top() + y);
                    let button = |pos, pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
                    test.frame(vec![Event::PointerMoved(bar(100.0))]);
                    test.frame(vec![button(bar(100.0), true)]);
                    test.frame(vec![Event::PointerMoved(bar(150.0))]);
                    test.frame(vec![Event::PointerMoved(bar(200.0))]);
                    test.frame(vec![button(bar(200.0), false)]);
                }
                _ => {}
            }
            rest(&mut test);
            answer(&mut test, "Evening", songs(1..1001));
            let drawn = rest(&mut test);
            assert_eq!(rows(&test, &drawn, "Song 700").len(), usize::from(what == "nothing"), "{what}");
            assert_eq!(said(&test), None, "{what}");
        }
    }

    #[test]
    fn a_click_in_the_list_calls_it_off() {
        for what in ["a row", "a row while selecting", "Play all", "Shuffle", "Select", "Ctrl+A", "a drag"] {
            let mut test = themed("Glass");
            plays_at(&mut test, songs(1..1001), 699);
            // only songs with the id of their entry can be dragged
            knows(&mut test, entries(1..600));
            test.app.go_to_playing();
            rest(&mut test);
            if what == "a row while selecting" {
                click(&mut test, "Select");
                test.app.go_to_playing();
                rest(&mut test);
            }
            assert!(test.app.sought.is_some(), "{what}");
            let drawn = rest(&mut test);
            let row = rows(&test, &drawn, "Song 3")[0].center();
            match what {
                "a row" => {
                    test.click(row);
                    assert_eq!(test.app.current.as_ref().map(|track| track.id), Some(3));
                }
                "a row while selecting" => drop(test.click(row)),
                "Ctrl+A" => test.app.selects_all = true,
                "a drag" => {
                    let button = |pos, pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
                    let below = row + vec2(0.0, 100.0);
                    test.frame(vec![Event::PointerMoved(row)]);
                    test.frame(vec![button(row, true)]);
                    test.frame(vec![Event::PointerMoved(below)]);
                    assert!(test.app.song_drag.is_some(), "it is held");
                    test.frame(vec![button(below, false)]);
                }
                _ => click(&mut test, what),
            }
            rest(&mut test);
            assert!(test.app.sought.is_none(), "{what}");
            test.app.toast = None;
            answer(&mut test, "Evening", songs(1..1001));
            let drawn = rest(&mut test);
            assert!(rows(&test, &drawn, "Song 700").is_empty(), "{what}");
            assert_eq!(said(&test), None, "{what}");
        }
    }

    #[test]
    fn a_song_that_is_not_there_is_told() {
        const NOT_THERE: Option<&str> = Some("This song is not in “Evening”");
        let mut test = themed("Glass");
        plays_at(&mut test, songs(1..1001), 699);
        test.app.go_to_playing();
        rest(&mut test);
        assert_eq!(said(&test), None);
        answer(&mut test, "Evening", songs(1..600));
        let drawn = rest(&mut test);
        assert_eq!((said(&test), rows(&test, &drawn, "Song 1").len()), (NOT_THERE, 1));

        test.app.toast = None;
        test.app.go_to_playing();
        rest(&mut test);
        assert_eq!(said(&test), NOT_THERE, "the open list, which has come from TIDAL");

        for is_offline in [false, true] {
            let mut test = themed("Glass");
            plays_at(&mut test, songs(1..1001), 699);
            knows(&mut test, songs(1..600));
            test.app.offline = is_offline;
            test.app.go_to_playing();
            rest(&mut test);
            assert_eq!(said(&test), NOT_THERE.filter(|_| is_offline), "offline: {is_offline}");
        }
    }

    #[test]
    fn a_list_that_cannot_be_loaded_says_only_that() {
        for is_known in [false, true] {
            let mut test = themed("Glass");
            plays_at(&mut test, songs(1..1001), 699);
            if is_known {
                knows(&mut test, songs(1..600));
            }
            test.app.go_to_playing();
            rest(&mut test);
            test.events.send(Ev::TracksFailed { uuid: "Evening".into(), message: "Not now".into() }).unwrap();
            rest(&mut test);
            assert_eq!(said(&test), Some("Not now"), "known: {is_known}");
            answer(&mut test, "Evening", songs(1..1001));
            let drawn = rest(&mut test);
            assert!(rows(&test, &drawn, "Song 700").is_empty(), "known: {is_known}: much later, the page moves");
            // the next time asks again
            open(&mut test, "Morning", songs(1..5));
            test.app.go_to_playing();
            answer(&mut test, "Evening", songs(1..1001));
            is_in_the_middle(&mut test, "Song 700", "asked again");
        }
    }

    #[test]
    fn a_filter_typed_on_the_way_there_calls_it_off() {
        for (typed, is_found) in [("song 3", false), ("7", false), ("song 3", true), ("", true)] {
            let what = format!("\"{typed}\", found before: {is_found}");
            let mut test = themed("Glass");
            plays_at(&mut test, songs(1..1001), 699);
            if is_found {
                open(&mut test, "Evening", songs(1..1001));
                test.app.list_filter = "7".into();
                rest(&mut test);
            } else {
                knows(&mut test, songs(1..600));
            }
            test.app.go_to_playing();
            for _ in 0..3 {
                test.frame(vec![]);
            }
            assert!(test.app.sought.is_some(), "{what}");
            test.app.list_filter = typed.into();
            test.frame(vec![]);
            assert!(test.app.sought.is_none(), "{what}");
            answer(&mut test, "Evening", songs(1..1001));
            rest(&mut test);
            assert_eq!((test.app.list_filter.as_str(), said(&test)), (typed, None), "{what}");
        }
    }

    #[test]
    fn a_list_that_cannot_be_asked_for_says_only_that() {
        for uuid in ["Evening", LIKED_UUID] {
            let mut test = themed("Glass");
            test.app.play_tracks(songs(1..1001), 699, Some(uuid.into()));
            test.app.loading = None;
            while test.app.net.send(Cmd::CheckSaved) {}
            test.app.go_to_playing();
            assert!(test.app.sought.is_none(), "{uuid}");
            rest(&mut test);
            assert_eq!(said(&test), Some("too much is going on, try again in a moment"), "{uuid}");
        }
    }

    #[test]
    fn a_list_in_doubt_says_that_the_song_could_not_be_found() {
        let tells = |test: &mut TestApp, uuid: &str, event: Option<Ev>| {
            test.app.toast = None;
            test.events.send(event.unwrap_or_else(|| Ev::CheckFailed { what: uuid.into(), is_refused: false })).unwrap();
            rest(test);
            assert_eq!((said(test), test.app.sought.is_some()), (Some(NOT_FOUND), false), "{uuid}: on the way there");
            test.app.toast = None;
            test.app.go_to_playing();
            rest(test);
            assert_eq!((said(test), test.app.sought.is_some()), (Some(NOT_FOUND), false), "{uuid}: the next time");
        };
        let some = |whole, missing, asked| Ev::PlaylistTracks { uuid: "Evening".into(), tracks: songs(1..600), stamp: None, whole, missing, asked };
        for what in ["a check that fails", "songs that are left out", "a list that ends too soon"] {
            let mut test = themed("Glass");
            plays_at(&mut test, songs(1..1001), 699);
            open(&mut test, "Evening", songs(1..600));
            test.app.look_again("Evening");
            test.app.go_to_playing();
            rest(&mut test);
            assert_eq!((said(&test), test.app.sought.is_some()), (None, true), "{what}: still awaited");
            let asked = test.app.net.sent();
            tells(&mut test, "Evening", match what {
                "a check that fails" => None,
                "songs that are left out" => Some(some(false, vec!["entry 1".into()], asked)),
                _ => Some(some(false, Vec::new(), asked)),
            });
            // all of it, at last
            test.app.look_again("Evening");
            test.app.go_to_playing();
            answer(&mut test, "Evening", songs(1..600));
            rest(&mut test);
            assert_eq!(said(&test), Some("This song is not in “Evening”"), "{what}");
        }

        // the liked songs, which have no mark for that
        let mut test = themed("Glass");
        test.app.play_tracks(songs(1..1001), 699, Some(LIKED_UUID.into()));
        test.app.loading = None;
        test.app.open_playlist_from(&list(LIKED_UUID, "Liked Songs"));
        answer(&mut test, LIKED_UUID, songs(1..600));
        rest(&mut test);
        test.app.look_at_liked();
        test.app.go_to_playing();
        rest(&mut test);
        assert!(test.app.sought.is_some());
        test.events.send(Ev::CheckFailed { what: LIKED_UUID.into(), is_refused: false }).unwrap();
        rest(&mut test);
        assert_eq!((said(&test), test.app.sought.is_some()), (Some("Could not find this song in “Liked Songs”"), false));
    }

    #[test]
    fn a_failed_load_leaves_the_open_list_in_doubt() {
        for (uuid, is_offline) in [("Evening", true), ("album:7", false)] {
            let mut test = themed("Glass");
            test.app.note_list(&list(uuid, "Evening"));
            test.app.play_tracks(songs(1..1001), 699, Some(uuid.into()));
            test.app.loading = None;
            test.app.open_playlist_from(&list(uuid, "Evening"));
            answer(&mut test, uuid, songs(1..600));
            rest(&mut test);
            test.app.request_collection(uuid);
            test.app.offline = is_offline;
            test.app.go_to_playing();
            rest(&mut test);
            // offline, no answer is awaited
            assert_eq!(said(&test), is_offline.then_some(NOT_FOUND), "{uuid}: under way");
            test.events.send(Ev::TracksFailed { uuid: uuid.into(), message: "Not now".into() }).unwrap();
            rest(&mut test);
            test.app.toast = None;
            test.app.go_to_playing();
            rest(&mut test);
            assert_eq!((said(&test), test.app.sought.is_some()), (Some(NOT_FOUND), false), "{uuid}");
        }
    }

    #[test]
    fn offline_a_list_that_was_old_already_may_have_the_song() {
        let mut test = themed("Glass");
        plays_at(&mut test, songs(1..1001), 699);
        knows(&mut test, songs(1..600));
        test.app.refresh.songs_missing("Evening");
        test.app.offline = true;
        test.app.go_to_playing();
        let drawn = rest(&mut test);
        assert_eq!((rows(&test, &drawn, "Song 1").len(), said(&test)), (1, Some(NOT_FOUND)));
    }

    #[test]
    fn the_liked_songs_are_the_same_page_as_from_the_library() {
        let mut test = themed("Glass");
        test.app.user = Some(crate::app::User { name: "Alex".into(), country: "US".into() });
        test.app.liked_count = Some(4);
        test.app.play_tracks(songs(1..5), 1, Some(LIKED_UUID.into()));
        let liked = test.app.all_playlists().remove(0);
        test.app.open_playlist_from(&liked);
        let page = |test: &TestApp| test.app.open_playlist.as_ref().map(|open| (open.title.clone(), open.creator.clone()));
        let before = page(&test);
        test.app.go_home();
        test.app.go_to_playing();
        assert_eq!((page(&test), before), (Some(("Liked Songs".into(), "Alex".into())), Some(("Liked Songs".into(), "Alex".into()))));
    }

    #[test]
    fn a_page_that_could_not_be_loaded_is_loaded_again() {
        let mut test = themed("Glass");
        plays_at(&mut test, songs(1..1001), 699);
        test.app.go_to_playing();
        test.events.send(Ev::TracksFailed { uuid: "Evening".into(), message: "Not now".into() }).unwrap();
        rest(&mut test);
        let before = test.app.net.sent();
        test.app.go_to_playing();
        assert!(test.app.net.sent() > before);
        answer(&mut test, "Evening", songs(1..1001));
        is_in_the_middle(&mut test, "Song 700", "asked again");
    }

    #[test]
    fn an_artist_opens_the_page_of_the_artist() {
        let mut test = themed("Glass");
        test.app.use_tracks(&list("artist:9", "Marlow"), PlAction::Play, songs(10..14));
        test.app.now_open = true;
        test.app.go_to_playing();
        assert_eq!((test.app.view == View::Artist, test.app.current_artist, test.app.now_open), (true, Some(9), false));
        assert!(rest(&mut test).contains("Marlow"), "its name is there before the page has come");
        assert_eq!(said(&test), None);
    }

    #[test]
    fn without_a_list_it_says_so() {
        let mut test = themed("Glass");
        test.app.play_tracks(songs(10..14), 0, None);
        test.app.go_to_playing();
        assert_eq!(said(&test), Some("This song was not started from a list"));
        assert!(test.app.open_playlist.is_none());
        let (mut test, _) = in_jam(3);
        test.app.playing_from = Some("Morning".into());
        test.app.go_to_playing();
        assert_eq!(said(&test), Some("This song was not started from a list"));
    }

    #[test]
    fn back_returns() {
        let mut test = themed("Glass");
        plays_at(&mut test, songs(1..1001), 699);
        open(&mut test, "Morning", songs(2000..2010));
        test.app.go_to_playing();
        answer(&mut test, "Evening", songs(1..1001));
        rest(&mut test);
        test.app.go_to_playing();
        rest(&mut test);
        test.app.list_filter = "song 7".into();
        rest(&mut test);
        test.app.go_back();
        let drawn = rest(&mut test);
        assert_eq!(rows(&test, &drawn, "Song 2000").len(), 1, "the list from before, with all of its songs");
        test.app.go_back();
        assert!(test.app.open_playlist.is_none(), "one step for each page");
    }

    #[test]
    fn a_filter_waits_for_its_list() {
        let mut test = themed("Glass");
        open(&mut test, "Morning", songs(1..10));
        test.app.list_filter = "song 7".into();
        rest(&mut test);
        test.app.go_home();
        rest(&mut test);
        test.app.go_back();
        assert_eq!(test.app.list_filter, "song 7");
    }

    const NOT_FOUND: &str = "Could not find this song in “Evening”";

    const ENTRY: &str = "Show in “Evening”";

    /// The menu that a right click there opens.
    fn menu(test: &mut TestApp, at: Pos2) -> Drawn {
        test.press(at, PointerButton::Secondary);
        for _ in 0..5 {
            test.frame(vec![]);
        }
        test.frame(vec![])
    }

    #[test]
    fn the_menu_shows_the_song_in_its_list() {
        type Open = fn(&mut TestApp) -> Drawn;
        let menus: [(&str, &str, Open); 5] = [
            ("the player of Glass", "Glass", |test| menu(test, COVER)),
            ("the player of Flood", "Flood", |test| {
                let title = place(test, "title").center();
                menu(test, title)
            }),
            ("the row in the queue", "Glass", |test| {
                test.app.queue_open = true;
                let drawn = rest(test);
                let heading = drawn.texts("Now playing")[0];
                let row = drawn.texts("Song 2").into_iter().find(|row| row.left() > heading.left()).unwrap();
                menu(test, row.center())
            }),
            ("the row in the drawer", "Flood", |test| {
                test.app.open_drawer(Drawer::Queue);
                let drawn = rest(test);
                let heading = drawn.texts("Now playing")[0];
                let row = drawn.texts("Song 2").into_iter().find(|row| row.left() > heading.left()).unwrap();
                menu(test, row.center())
            }),
            ("the menu for what has no room", "Flood", |test| {
                (test.window, test.app.now_open) = (vec2(480.0, 600.0), true);
                let more = *rest(test).texts(icons::DOTS_THREE).last().unwrap();
                test.click(more.center());
                let song = rest(test).containing("  Song")[0];
                test.click(song.center());
                rest(test)
            }),
        ];
        for (what, theme, open) in menus {
            let start = || {
                let mut test = themed(theme);
                test.app.stage.painter.set_state(crate::relief_gl::State::Works);
                plays_at(&mut test, songs(1..5), 1);
                rest(&mut test);
                test
            };
            let mut test = start();
            let drawn = open(&mut test);
            let [entry, album] = [ENTRY, "Go to album"].map(|text| *drawn.containing(text).first().unwrap_or_else(|| panic!("{what}: no {text}")));
            assert!(entry.bottom() <= album.top() && album.top() - entry.bottom() < 30.0, "{what}: {entry:?} over {album:?}");
            test.click(entry.center());
            assert_eq!(test.app.open_playlist.as_ref().map(|open| open.uuid.as_str()), Some("Evening"), "{what}");
            assert!(test.app.sought.is_some(), "{what}");

            let mut test = start();
            test.app.playing_from = None;
            let drawn = open(&mut test);
            assert!(drawn.contains("Go to album") && !drawn.contains("Show in"), "{what}, without a list");

            let mut test = start();
            test.app.use_tracks(&list("artist:9", "Marlow"), PlAction::Play, songs(1..5));
            test.app.queue_jump(1);
            let drawn = open(&mut test);
            assert!(drawn.contains("Go to artist") && !drawn.contains("Show in"), "{what}, from an artist");
        }
    }

    #[test]
    fn nothing_in_the_menu_is_another_one_with_a_list() {
        let [without, with] = [None, Some("Evening")].map(|list| {
            let mut test = themed("Glass");
            plays_at(&mut test, songs(1..5), 1);
            test.app.playing_from = list.map(Into::into);
            assert!(menu(&mut test, COVER).contains("Go to album"));
            test.ctx.viewport(|view| view.prev_pass.widgets.layers().filter(|(layer, _)| layer.order == egui::Order::Foreground).flat_map(|(_, all)| all).filter(|widget| widget.sense.senses_click()).map(|widget| widget.id).collect::<Vec<_>>())
        });
        assert_eq!((with.len(), without.len() > 3), (without.len() + 1, true));
        assert!(without.iter().all(|id| with.contains(id)));
    }

    #[test]
    fn other_songs_have_no_such_entry() {
        let mut test = themed("Glass");
        plays_at(&mut test, songs(1..5), 1);
        test.app.queue_open = true;
        let next = rest(&mut test).texts("Song 3")[0];
        let drawn = menu(&mut test, next.center());
        assert!(drawn.contains("Go to album") && !drawn.contains("Show in"), "a song that follows");

        let mut test = themed("Glass");
        plays_at(&mut test, songs(1..5), 1);
        open(&mut test, "Evening", songs(1..5));
        for title in ["Song 2", "Song 3"] {
            let drawn = rest(&mut test);
            let row = rows(&test, &drawn, title)[0];
            let drawn = menu(&mut test, row.center());
            assert!(drawn.contains("Go to album") && !drawn.contains("Show in"), "{title} on the page");
            test.click(pos2(5.0, 5.0));
        }
    }

    #[test]
    fn the_entry_stays_on_the_song_of_its_menu() {
        let mut test = themed("Glass");
        plays_at(&mut test, songs(1..1001), 699);
        menu(&mut test, COVER);
        test.app.queue_jump(9);
        let entry = rest(&mut test).containing(ENTRY)[0];
        test.click(entry.center());
        answer(&mut test, "Evening", songs(1..1001));
        is_in_the_middle(&mut test, "Song 700", "the next song has started meanwhile");
    }

    #[test]
    fn a_long_name_does_not_widen_the_menu() {
        let mut test = themed("Glass");
        plays_at(&mut test, songs(1..5), 1);
        test.app.playlists[1].title = "Songs for a very long evening ".repeat(8);
        let entry = menu(&mut test, COVER).containing("Show in “Songs")[0];
        assert!(entry.width() < 340.0, "{entry:?}");
    }
}
