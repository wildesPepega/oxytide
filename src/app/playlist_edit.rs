//! Songs that go into a playlist of the user's own.

use std::collections::HashSet;

use eframe::egui::text::{CCursor, CCursorRange};
use eframe::egui::text_edit::TextEditState;
use eframe::egui::{self, Id, Ui};

use super::{ellipsize, App, Dialog, PlAction, NAME_FIELD};
use crate::model::{Playlist, Song};
use crate::net::Cmd;
use crate::ui::icons;

#[derive(Clone, PartialEq, Eq)]
pub(super) enum Into {
    /// With this name.
    New(String),
    Existing { uuid: String, title: String },
}

pub(super) enum Songs {
    These(Vec<Song>),
    /// Loaded once the new playlist has its name.
    Of(Playlist),
}

/// What was clicked in the menu "Add to playlist".
pub(super) enum Chosen {
    New,
    Existing { uuid: String, title: String },
}

/// What the menu "Add to playlist" shows. `without`: a playlist that is not offered.
pub(super) fn add_to_playlist_menu(ui: &mut Ui, playlists: &[Playlist], without: Option<&str>) -> Option<Chosen> {
    ui.set_min_width(200.0);
    let mut chosen = ui.button(format!("{}  New playlist…", icons::PLUS)).clicked().then_some(Chosen::New);
    let mut own = playlists.iter().filter(|playlist| without != Some(playlist.uuid.as_str())).peekable();
    if own.peek().is_some() {
        ui.separator();
        egui::ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
            for playlist in own {
                // a click does not go over to the one that takes this place
                if ui.push_id(&playlist.uuid, |ui| ui.button(ellipsize(&playlist.title, 32))).inner.clicked() {
                    chosen = Some(Chosen::Existing { uuid: playlist.uuid.clone(), title: playlist.title.clone() });
                }
            }
        });
    }
    if chosen.is_some() {
        ui.close_menu();
    }
    chosen
}

impl App {
    /// Whether playlists can be changed now. If not, it says why.
    pub(super) fn can_change_playlists(&mut self) -> bool {
        if self.offline {
            self.toast("You're offline: playlists can't be changed now".into());
        }
        !self.offline
    }

    /// Asks for the name of a new playlist with these songs. `text` is what the field has at first, to be typed over.
    pub(super) fn ask_for_new_playlist(&mut self, text: String, songs: Songs) {
        if !self.can_change_playlists() {
            return;
        }
        if let Some(ctx) = &self.egui_ctx {
            let mut state = TextEditState::default();
            state.cursor.set_char_range(Some(CCursorRange::two(CCursor::new(0), CCursor::new(text.chars().count()))));
            state.store(ctx, Id::new(NAME_FIELD));
        }
        self.dialog = Some(Dialog::NewWith { text, songs });
    }

    pub(super) fn create_with(&mut self, title: String, songs: Songs) {
        match songs {
            Songs::These(songs) => self.add_songs(songs, Into::New(title)),
            Songs::Of(list) => self.apply_pl_action(list, PlAction::AddTo(Into::New(title))),
        }
    }

    pub(super) fn add_songs(&mut self, mut songs: Vec<Song>, into: Into) {
        // each once: TIDAL skips the second, and the message counts what is sent
        let mut seen = HashSet::new();
        songs.retain(|song| seen.insert(*song));
        if songs.is_empty() || !self.can_change_playlists() {
            return;
        }
        match into {
            Into::New(title) => {
                self.send_change(Cmd::ImportCreate { title, songs });
                self.toast("Creating playlist…".into());
            }
            Into::Existing { uuid, title } => self.send_change(Cmd::AddToPlaylist { uuid, title, songs }),
        }
    }
}

#[cfg(test)]
mod tests {
    use eframe::egui::{vec2, Event, Key, Modifiers, MouseWheelUnit, PointerButton, Pos2, Rect};

    use crate::app::pieces::tests::{flood, only, WINDOW};
    use crate::app::test_app::{song, Drawn, TestApp};
    use crate::app::View;
    use crate::download::store::Collection;
    use crate::model::{ArtistPage, Playlist, Track};
    use crate::net::{Cmd, Ev};
    use crate::ui::icons;

    const OFFLINE: &str = "You're offline: playlists can't be changed now";
    const NEW: &str = "New playlist…";

    fn settled(test: &mut TestApp) -> Drawn {
        for _ in 0..8 {
            test.frame(vec![]);
        }
        test.frame(vec![])
    }

    /// Clicks the topmost text with `label` in it.
    #[track_caller]
    fn choose(test: &mut TestApp, label: &str) -> Drawn {
        let place = settled(test).containing(label).last().unwrap_or_else(|| panic!("there is no \"{label}\"")).center();
        test.click(place);
        settled(test)
    }

    /// Opens "Add to playlist" in the menu of the last thing with this name.
    #[track_caller]
    fn opens_menu_of(test: &mut TestApp, name: &str) -> Drawn {
        let place = settled(test).texts(name).last().unwrap_or_else(|| panic!("there is no \"{name}\"")).center();
        test.press(place, PointerButton::Secondary);
        point_at(test, "Add to playlist")
    }

    /// Opens a menu in a menu.
    #[track_caller]
    fn point_at(test: &mut TestApp, label: &str) -> Drawn {
        let place = settled(test).containing(label).last().unwrap_or_else(|| panic!("there is no \"{label}\"")).center();
        test.frame(vec![Event::PointerMoved(place)]);
        settled(test)
    }

    fn types(test: &mut TestApp, name: &str) {
        test.frame(vec![Event::Text(name.into())]);
        settled(test);
    }

    fn key(test: &mut TestApp, key: Key) {
        test.frame(vec![Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE }]);
        settled(test);
    }

    /// Where songs were sent to, and which. A new playlist has no id.
    fn sent(test: &mut TestApp) -> Vec<(Option<String>, String, Vec<u64>)> {
        let ids = |songs: Vec<crate::model::Song>| songs.iter().map(|song| song.id).collect();
        let sent = std::iter::from_fn(|| test.commands.try_recv().ok());
        sent.filter_map(|cmd| match cmd {
            Cmd::ImportCreate { title, songs } => Some((None, title, ids(songs))),
            Cmd::AddToPlaylist { uuid, title, songs } => Some((Some(uuid), title, ids(songs))),
            _ => None,
        })
        .collect()
    }

    fn created(name: &str, ids: &[u64]) -> Vec<(Option<String>, String, Vec<u64>)> {
        vec![(None, name.into(), ids.to_vec())]
    }

    fn added(name: &str, ids: &[u64]) -> Vec<(Option<String>, String, Vec<u64>)> {
        vec![(Some(name.into()), name.into(), ids.to_vec())]
    }

    fn message(test: &TestApp) -> &str {
        test.app.toast.as_ref().map_or("", |(text, _)| text)
    }

    /// The page of an artist with the albums of the songs 1 to 3.
    fn albums() -> TestApp {
        let mut test = TestApp::new(WINDOW);
        let albums = (1..=3).filter_map(|id| crate::app::album_of(&song(id))).collect();
        test.app.view = View::Artist;
        test.app.current_artist = Some(7);
        test.app.artist_pages.insert(7, ArtistPage { albums, done: true, ..Default::default() }, 1);
        test
    }

    /// The songs of "Album 2".
    fn arrive(test: &mut TestApp, tracks: Vec<Track>) {
        test.events.send(Ev::PlaylistTracks { uuid: "album:22".into(), tracks, stamp: None, whole: true, missing: Vec::new(), asked: u64::MAX }).unwrap();
        settled(test);
    }

    #[test]
    fn a_new_playlist_starts_with_the_song() {
        let mut row = TestApp::new(WINDOW);
        row.open_songs(5);
        opens_menu_of(&mut row, "Song 4");
        let mut queue = TestApp::new(WINDOW);
        queue.app.queue_open = true;
        opens_menu_of(&mut queue, "Song 4");
        let mut player = TestApp::new(vec2(300.0, 500.0));
        player.app.now_open = true;
        choose(&mut player, icons::DOTS_THREE);
        point_at(&mut player, "  Song");
        point_at(&mut player, "Add to playlist");
        for (place, mut test, id) in [("row", row, 4), ("queue", queue, 4), ("player", player, 2)] {
            choose(&mut test, NEW);
            assert!(settled(&mut test).contains("Playlist name"), "{place}: nothing is typed yet");
            types(&mut test, "  Mine ");
            assert_eq!(sent(&mut test), [], "{place}: not before it has a name");
            choose(&mut test, "Create");
            assert_eq!(sent(&mut test), created("Mine", &[id]), "{place}");
            assert_eq!(message(&test), "Creating playlist…", "{place}");
            assert!(test.app.dialog.is_none());
        }
    }

    #[test]
    fn a_song_goes_into_a_playlist_that_is_there() {
        let mut test = TestApp::new(WINDOW);
        test.open_songs(5);
        test.songs()[3].is_video = true;
        opens_menu_of(&mut test, "Song 4");
        choose(&mut test, "Evening");
        let cmd = std::iter::from_fn(|| test.commands.try_recv().ok()).find_map(|cmd| if let Cmd::AddToPlaylist { uuid, songs, .. } = cmd { Some((uuid, songs)) } else { None });
        assert_eq!(cmd, Some(("Evening".into(), vec![crate::model::Song { id: 4, is_video: true }])));
        assert!(!settled(&mut test).contains(NEW), "the menu is closed");
    }

    #[test]
    fn a_whole_album_goes_into_a_playlist() {
        let songs = || [5, 6, 5, 7].map(song).to_vec();
        for is_known in [true, false] {
            for is_new in [false, true] {
                let case = format!("known: {is_known}, new: {is_new}");
                let mut test = albums();
                if is_known {
                    test.app.downloads.sign_in(1);
                    test.app.downloads.keep(Collection { kind: "album".into(), id: "album:22".into(), title: "Album 2".into(), cover: None, tracks: songs() });
                }
                opens_menu_of(&mut test, "Album 2");
                choose(&mut test, if is_new { NEW } else { "Evening" });
                if is_new {
                    assert_eq!(sent(&mut test), [], "{case}");
                    choose(&mut test, "Create");
                }
                if !is_known {
                    let asked = std::iter::from_fn(|| test.commands.try_recv().ok()).filter(|cmd| matches!(cmd, Cmd::LoadPlaylist { uuid } if uuid == "album:22"));
                    assert_eq!(asked.count(), 1, "{case}");
                    arrive(&mut test, songs());
                }
                let wanted = if is_new { created("Album 2", &[5, 6, 7]) } else { added("Evening", &[5, 6, 7]) };
                assert_eq!(sent(&mut test), wanted, "{case}");
                arrive(&mut test, songs());
                assert_eq!(sent(&mut test), [], "{case}: only once");
            }
        }
    }

    #[test]
    fn a_list_that_is_still_loaded_is_told() {
        for into in ["Evening", NEW] {
            let mut test = albums();
            opens_menu_of(&mut test, "Album 2");
            choose(&mut test, into);
            if into == NEW {
                assert_eq!(message(&test), "");
                choose(&mut test, "Create");
            }
            assert_eq!(message(&test), "Loading “Album 2”…", "{into}");
            arrive(&mut test, vec![song(5)]);
            assert_eq!(message(&test), if into == NEW { "Creating playlist…" } else { "Loading “Album 2”…" });
        }
    }

    #[test]
    fn a_deleted_playlist_gets_no_songs_that_were_on_their_way() {
        let mut test = albums();
        for into in ["Evening", "Morning"] {
            opens_menu_of(&mut test, "Album 2");
            choose(&mut test, into);
        }
        test.app.delete_playlist("Evening".into());
        arrive(&mut test, vec![song(5)]);
        assert_eq!(sent(&mut test), added("Morning", &[5]));
    }

    #[test]
    fn typing_replaces_the_name_of_the_list() {
        let mut test = albums();
        test.app.downloads.sign_in(1);
        test.app.downloads.keep(Collection { kind: "album".into(), id: "album:22".into(), title: "Album 2".into(), cover: None, tracks: vec![song(5)] });
        for name in ["Mine", "Ours"] {
            opens_menu_of(&mut test, "Album 2");
            choose(&mut test, NEW);
            types(&mut test, &name[..1]);
            types(&mut test, &name[1..]);
            key(&mut test, Key::Enter);
            assert_eq!(sent(&mut test), created(name, &[5]));
        }
    }

    #[test]
    fn a_playlist_is_not_offered_itself() {
        let names = |drawn: &Drawn| ["Morning", "Evening"].map(|name| drawn.texts(name).len());
        let mut list = flood(WINDOW);
        let [morning, evening] = names(&settled(&mut list));
        assert_eq!(names(&opens_menu_of(&mut list, "Evening")), [morning + 1, evening]);
        let mut row = flood(WINDOW);
        row.open_songs(5);
        let [morning, evening] = names(&settled(&mut row));
        assert_eq!(names(&opens_menu_of(&mut row, "Song 4")), [morning, evening + 1]);
    }

    #[test]
    fn an_artist_is_not_added() {
        let mut test = TestApp::new(WINDOW);
        let artist = |id| Playlist { uuid: format!("artist:{id}"), title: format!("Band {id}"), ..Default::default() };
        test.app.home = vec![("Artists".into(), vec![artist(1)])];
        let place = settled(&mut test).texts("Band 1")[0].center();
        test.press(place, PointerButton::Secondary);
        let drawn = settled(&mut test);
        assert!(drawn.contains("Add to queue") && !drawn.contains("Add to playlist"));
    }

    #[test]
    fn without_own_playlists_there_is_still_a_new_one() {
        let mut test = albums();
        test.app.playlists.clear();
        opens_menu_of(&mut test, "Album 2");
        choose(&mut test, NEW);
        assert!(test.app.dialog.is_some());
    }

    #[test]
    fn a_name_is_needed() {
        let mut test = TestApp::new(WINDOW);
        test.open_songs(5);
        opens_menu_of(&mut test, "Song 4");
        choose(&mut test, NEW);
        types(&mut test, "   ");
        choose(&mut test, "Create");
        key(&mut test, Key::Enter);
        assert_eq!(sent(&mut test), []);
        assert!(test.app.dialog.is_some());
    }

    #[test]
    fn escape_creates_nothing() {
        let mut test = TestApp::new(WINDOW);
        test.open_songs(5);
        opens_menu_of(&mut test, "Song 4");
        choose(&mut test, NEW);
        types(&mut test, "Mine");
        assert!(test.app.dialog.is_some());
        key(&mut test, Key::Escape);
        assert!(test.app.dialog.is_none());
        assert_eq!(sent(&mut test), []);
        assert!(test.app.open_playlist.is_some(), "the page stays");
    }

    #[test]
    fn offline_nothing_is_sent() {
        let row = || {
            let mut test = TestApp::new(WINDOW);
            test.open_songs(5);
            test
        };
        for (mut test, of, into) in [(row(), "Song 4", "Evening"), (row(), "Song 4", NEW), (albums(), "Album 2", "Evening"), (albums(), "Album 2", NEW)] {
            test.app.offline = true;
            while test.commands.try_recv().is_ok() {}
            opens_menu_of(&mut test, of);
            choose(&mut test, into);
            assert_eq!(message(&test), OFFLINE, "{of} into {into}");
            assert!(test.app.dialog.is_none() && test.app.pending.is_empty(), "{of} into {into}");
            assert_eq!(sent(&mut test), []);
        }
        // the connection goes while the name is typed
        for (mut test, of) in [(row(), "Song 4"), (albums(), "Album 2")] {
            opens_menu_of(&mut test, of);
            choose(&mut test, NEW);
            types(&mut test, "Mine");
            test.app.offline = true;
            choose(&mut test, "Create");
            assert_eq!(message(&test), OFFLINE, "{of}");
            assert!(test.app.pending.is_empty());
            assert_eq!(sent(&mut test), []);
        }
    }

    #[test]
    fn a_click_does_not_go_over_to_another_playlist() {
        let mut test = TestApp::new(WINDOW);
        test.app.queue_open = true;
        let drawn = opens_menu_of(&mut test, "Song 4");
        let pos = drawn.texts("Evening").last().unwrap().center();
        let press = |pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
        test.frame(vec![Event::PointerMoved(pos)]);
        test.frame(vec![press(true)]);
        test.app.playlists.insert(0, Playlist { uuid: "New".into(), title: "New".into(), ..Default::default() });
        test.frame(vec![press(false)]);
        settled(&mut test);
        assert_eq!(sent(&mut test), []);
    }

    /// Also with more playlists than a small window has room for, and with the last of them in view.
    #[test]
    fn the_menu_stays_in_the_window() {
        for window in [WINDOW, vec2(480.0, 300.0)] {
            for mut test in [TestApp::new(window), flood(window)] {
                test.app.playlists = (0..60).map(|n| Playlist { uuid: format!("list {n}"), title: format!("List {n}"), ..Default::default() }).collect();
                test.open_songs(30);
                settled(&mut test);
                let wheel = Event::MouseWheel { unit: MouseWheelUnit::Point, delta: vec2(0.0, -500.0), modifiers: Modifiers::NONE };
                test.frame(vec![Event::PointerMoved(window.to_pos2() / 2.0), wheel]);
                let drawn = settled(&mut test);
                let row = (3..=30).rev().map(|n| format!("Song {n}")).find(|name| !drawn.texts(name).is_empty()).expect("a row in view");
                let drawn = opens_menu_of(&mut test, &row);
                let is_seen = |drawn: &Drawn, text: &str| drawn.containing(text).last().is_some_and(|place| Rect::from_min_size(Pos2::ZERO, window).contains_rect(*place));
                let at = drawn.containing(NEW).last().expect("the new one").center();
                assert!(is_seen(&drawn, NEW) && is_seen(&drawn, "List 0"), "{window:?}");
                for _ in 0..60 {
                    let wheel = Event::MouseWheel { unit: MouseWheelUnit::Point, delta: vec2(0.0, -100.0), modifiers: Modifiers::NONE };
                    test.frame(vec![Event::PointerMoved(at + vec2(0.0, 50.0)), wheel]);
                }
                let drawn = settled(&mut test);
                assert!(is_seen(&drawn, NEW) && is_seen(&drawn, "List 59"), "{window:?}: {:?}", drawn.containing("List 59"));
            }
        }
    }

    #[test]
    fn the_page_says_how_long_it_lasts() {
        let mut test = TestApp::new(WINDOW);
        test.open_songs(30);
        only(&settled(&mut test), "30 tracks · 1 h 40 min");
        test.app.list_filter = "song 2".into();
        only(&settled(&mut test), "12 of 30 tracks · 40 min");
        test.app.list_filter = "nothing".into();
        only(&settled(&mut test), "0 of 30 tracks");
        test.app.list_filter.clear();
        test.open_songs(0);
        only(&settled(&mut test), "0 tracks");
        test.app.open_playlist.as_mut().unwrap().loading = true;
        only(&settled(&mut test), "0 tracks");
    }
}
