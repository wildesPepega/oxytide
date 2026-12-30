//! The order in which the songs of a list are shown and played, which each list keeps for itself.

use std::cmp::Reverse;
use std::sync::{Arc, Weak};

use eframe::egui::{self, Id, Ui};

use super::pieces::menu_scroll;
use super::{App, OpenPlaylist, LIKED_UUID};
use crate::model::Track;
use crate::transition::edit::on_camelot_wheel;
use crate::transition::key_of;
use crate::ui::{self, icons};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum ListSort {
    /// As the playlist or album has them.
    #[default]
    Original,
    Title,
    Artist,
    Album,
    Length,
    /// The newest first.
    Added,
    Tempo,
    /// Round the Camelot wheel, on which neighbours go well together.
    Key,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct ListOrder {
    pub by: ListSort,
    pub is_reversed: bool,
}

const WORDS: [(ListSort, &str); 7] = [
    (ListSort::Title, "title"),
    (ListSort::Artist, "artist"),
    (ListSort::Album, "album"),
    (ListSort::Length, "length"),
    (ListSort::Added, "added"),
    (ListSort::Tempo, "tempo"),
    (ListSort::Key, "key"),
];

impl ListSort {
    const ALL: [(Self, &'static str); 8] = [
        (Self::Original, "Original order"),
        (Self::Title, "Title"),
        (Self::Artist, "Artist"),
        (Self::Album, "Album"),
        (Self::Length, "Length"),
        (Self::Added, "Date added"),
        (Self::Tempo, "Tempo"),
        (Self::Key, "Key"),
    ];

    /// Whether it says anything about these songs.
    fn sorts(self, tracks: &[Track], is_liked: bool) -> bool {
        match self {
            Self::Original | Self::Title | Self::Artist | Self::Album | Self::Length => true,
            Self::Added => is_liked || tracks.iter().any(|track| added(track).is_some()),
            Self::Tempo => tracks.iter().any(|track| tempo(track).is_some()),
            Self::Key => tracks.iter().any(|track| key(track).is_some()),
        }
    }
}

impl From<ListSort> for ListOrder {
    fn from(by: ListSort) -> Self {
        Self { by, is_reversed: false }
    }
}

impl ListOrder {
    pub fn word(self) -> Option<String> {
        let (_, word) = WORDS.iter().find(|(by, _)| *by == self.by)?;
        Some(format!("{}{word}", if self.is_reversed { "-" } else { "" }))
    }

    /// The original order for a word that no version so far has written.
    pub fn from_word(word: &str) -> Self {
        let (is_reversed, word) = word.strip_prefix('-').map_or((false, word), |word| (true, word));
        WORDS.iter().find(|(_, known)| *known == word).map_or_else(Self::default, |(by, _)| Self { by: *by, is_reversed })
    }

    /// After a click on the entry `by` of the menu.
    fn picked(self, by: ListSort) -> Self {
        Self { by, is_reversed: by == self.by && by != ListSort::Original && !self.is_reversed }
    }

    /// Up where the least comes first.
    fn arrow(self) -> &'static str {
        if self.is_reversed == (self.by == ListSort::Added) { icons::ARROW_UP } else { icons::ARROW_DOWN }
    }

    pub fn label(self) -> String {
        match ListSort::ALL.iter().find(|(by, _)| *by == self.by) {
            Some((by, name)) if *by != ListSort::Original => format!("Sort: {name} {}", self.arrow()),
            _ => "Sort".into(),
        }
    }
}

#[cfg(test)]
thread_local! {
    /// How often this thread has put songs in order.
    static SORTED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The songs of a list as they are shown: the ones with every word of `filter` in their title, artist or album. Songs
/// that are equal in `order` stay as the list has them, and so do those without a value, after all others.
/// Indices into `tracks`.
pub(super) fn list_rows(tracks: &[Track], filter: &str, order: ListOrder, is_liked: bool) -> Vec<usize> {
    #[cfg(test)]
    SORTED.set(SORTED.get() + 1);
    let words: Vec<String> = filter.split_whitespace().map(str::to_lowercase).collect();
    let album = |t: &Track| t.album.as_ref().map_or_else(String::new, |a| a.title.to_lowercase());
    let mut rows: Vec<usize> = (0..tracks.len())
        .filter(|&i| {
            words.is_empty() || {
                let t = &tracks[i];
                let text = format!("{} {} {}", t.title.to_lowercase(), t.artist_name().to_lowercase(), album(t));
                words.iter().all(|w| text.contains(w.as_str()))
            }
        })
        .collect();
    let is_reversed = order.is_reversed;
    match order.by {
        ListSort::Original => {}
        ListSort::Title => sort(&mut rows, is_reversed, |i| Some(tracks[i].title.to_lowercase())),
        ListSort::Artist => sort(&mut rows, is_reversed, |i| Some((tracks[i].artist_name().to_lowercase(), album(&tracks[i])))),
        ListSort::Album => sort(&mut rows, is_reversed, |i| Some(album(&tracks[i]))),
        ListSort::Length => sort(&mut rows, is_reversed, |i| Some(tracks[i].duration)),
        // TIDAL sends the liked songs newest first
        ListSort::Added if is_liked => sort(&mut rows, is_reversed, Some),
        ListSort::Added => sort(&mut rows, !is_reversed, |i| added(&tracks[i])),
        ListSort::Tempo => sort(&mut rows, is_reversed, |i| tempo(&tracks[i])),
        ListSort::Key => sort(&mut rows, is_reversed, |i| key(&tracks[i])),
    }
    rows
}

/// The rows of the open list, kept until something about them changes.
#[derive(Default)]
pub(super) struct ShownRows {
    uuid: String,
    /// Weak, so that a change of the songs in place needs no copy of them. It then has another address too, because
    /// `Arc::make_mut` leaves this one behind.
    tracks: Weak<Vec<Track>>,
    filter: String,
    order: ListOrder,
    rows: Arc<[usize]>,
}

impl ShownRows {
    pub fn of(&mut self, open: &OpenPlaylist, filter: &str, order: ListOrder) -> Arc<[usize]> {
        let is_same = self.tracks.as_ptr() == Arc::as_ptr(&open.tracks) && self.order == order && self.filter == filter && self.uuid == open.uuid;
        if !is_same {
            let rows = list_rows(&open.tracks, filter, order, open.uuid == LIKED_UUID).into();
            *self = Self { uuid: open.uuid.clone(), tracks: Arc::downgrade(&open.tracks), filter: filter.into(), order, rows };
        }
        self.rows.clone()
    }

    /// Whether this list was the last one on the page.
    pub fn are_of(&self, uuid: &str) -> bool {
        self.uuid == uuid
    }
}

/// Rows without a value go last whichever way the others are sorted.
fn sort<T: Ord>(rows: &mut [usize], is_reversed: bool, value: impl Fn(usize) -> Option<T>) {
    if is_reversed {
        rows.sort_by_cached_key(|&i| value(i).map_or((true, None), |value| (false, Some(Reverse(value)))));
    } else {
        rows.sort_by_cached_key(|&i| value(i).map_or((true, None), |value| (false, Some(value))));
    }
}

fn added(track: &Track) -> Option<&str> {
    track.date_added.as_deref().filter(|date| !date.is_empty())
}

/// The bits of positive numbers are in the order of the numbers.
fn tempo(track: &Track) -> Option<u32> {
    track.bpm.filter(|bpm| *bpm > 0.0).map(f32::to_bits)
}

fn key(track: &Track) -> Option<(u8, char)> {
    key_of(track.key.as_deref(), track.key_scale.as_deref()).map(on_camelot_wheel)
}

impl App {
    pub(super) fn order_of_list(&self, uuid: &str) -> ListOrder {
        self.cfg.list_orders.get(&self.list_key(uuid)).map(|word| ListOrder::from_word(word)).unwrap_or_default()
    }

    pub(super) fn set_list_order(&mut self, uuid: &str, order: ListOrder) {
        let list = self.list_key(uuid);
        match order.word() {
            Some(word) => self.cfg.list_orders.insert(list, word),
            None => self.cfg.list_orders.remove(&list),
        };
        self.touch();
        if self.open_playlist.as_ref().is_some_and(|open| open.uuid == uuid) {
            self.list_order = order;
        }
    }

    /// The songs of a list that is not open, as it would show them.
    pub(super) fn in_order_of_list(&self, uuid: &str, tracks: Vec<Track>) -> Vec<Track> {
        let order = self.order_of_list(uuid);
        if order.by == ListSort::Original {
            return tracks;
        }
        list_rows(&tracks, "", order, uuid == LIKED_UUID).into_iter().map(|place| tracks[place].clone()).collect()
    }

    pub(super) fn sort_button(&mut self, ui: &mut Ui, open: &OpenPlaylist) {
        let order = self.list_order;
        let button = ui::toggle_button_with_id(ui, Id::new(("list_toolbar", "Sort")), icons::SORT_ASCENDING, &order.label(), false);
        let popup = ui.make_persistent_id("list_sort_menu");
        if button.clicked() {
            ui.memory_mut(|m| m.toggle_popup(popup));
        }
        egui::popup_below_widget(ui, popup, &button, egui::PopupCloseBehavior::CloseOnClick, |ui| {
            ui.set_min_width(170.0);
            let height = (ui.ctx().screen_rect().height() - 32.0).max(0.0);
            menu_scroll(height).show(ui, |ui| {
                for (by, name) in ListSort::ALL.into_iter().filter(|(by, _)| *by == order.by || by.sorts(&open.tracks, open.uuid == LIKED_UUID)) {
                    let is_chosen = by == order.by;
                    let name = if is_chosen && by != ListSort::Original { format!("{name} {}", order.arrow()) } else { name.into() };
                    if ui.selectable_label(is_chosen, name).clicked() {
                        self.set_list_order(&open.uuid, order.picked(by));
                    }
                }
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use eframe::egui::{vec2, Event, Key, Modifiers, MouseWheelUnit, Rect};

    use super::*;
    use crate::app::pieces::tests::{flood, WINDOW};
    use crate::app::playlist_edit::undo_tests::{answer, tell, There};
    use crate::app::test_app::{song, Drawn, TestApp};
    use crate::app::{collection_kind, playlist_edit, PlAction};
    use crate::model::Playlist;
    use crate::net::{Cmd, Ev};
    use crate::theme::files::{FLOOD, GLASS};
    use crate::ui::icons::{ARROW_DOWN, ARROW_UP};

    fn turned(by: ListSort) -> ListOrder {
        ListOrder { by, is_reversed: true }
    }

    fn sorted(tracks: &[Track], order: impl Into<ListOrder>) -> Vec<usize> {
        list_rows(tracks, "", order.into(), false)
    }

    fn named(title: &str, artist: &str, album: &str, duration: u32) -> Track {
        serde_json::from_value(serde_json::json!({"id": duration, "title": title, "duration": duration, "artist": {"id": 1, "name": artist}, "album": {"id": 1, "title": album}})).unwrap()
    }

    fn in_key(name: &str) -> Track {
        let (key, scale) = match name {
            "1A" => ("GSharp", "MINOR"),
            "1B" => ("B", "MAJOR"),
            "2A" => ("Eb", "MINOR"),
            "9B" => ("G", "MAJOR"),
            "10A" => ("B", "MINOR"),
            "12B" => ("E", "MAJOR"),
            _ => panic!("{name}"),
        };
        Track { key: Some(key.into()), key_scale: Some(scale.into()), ..song(1) }
    }

    #[test]
    fn a_list_shows_the_songs_with_every_word_in_the_order_picked() {
        let tracks = [
            named("Night Drive", "Marlow", "Blue Hours", 200),
            named("afterglow", "Kite Harbor", "Night Bloom", 150),
            named("Echo", "marlow", "Afterglow", 300),
            named("Static", "Velvet", "Blue Hours", 150),
        ];
        let rows = |filter: &str, by: ListSort| list_rows(&tracks, filter, by.into(), false);
        assert_eq!(rows("", ListSort::Original), [0, 1, 2, 3]);
        // any case, in title, artist or album; every word has to be there
        assert_eq!(rows("NIGHT", ListSort::Original), [0, 1]);
        assert_eq!(rows("marlow afterglow", ListSort::Original), [2]);
        assert_eq!(rows("  blue   hours ", ListSort::Original), [0, 3]);
        assert_eq!(rows("nothing", ListSort::Original), Vec::<usize>::new());
        assert_eq!(rows("", ListSort::Title), [1, 2, 0, 3]);
        // the same artist: by album
        assert_eq!(rows("", ListSort::Artist), [1, 2, 0, 3]);
        assert_eq!(rows("", ListSort::Album), [2, 0, 3, 1]);
        // equal lengths keep their order
        assert_eq!(rows("", ListSort::Length), [1, 3, 0, 2]);
        assert_eq!(rows("blue", ListSort::Length), [3, 0]);
    }

    #[test]
    fn each_order_and_its_reverse() {
        let track = |title: &str, artist: &str, album: &str, duration, added: &str, bpm, key: &str| {
            let of_key = in_key(key);
            Track { date_added: Some(added.into()), bpm: Some(bpm), key: of_key.key, key_scale: of_key.key_scale, ..named(title, artist, album, duration) }
        };
        let tracks = [
            track("b", "C", "a", 300, "2026-12-01T10:00:00.059+0000", 99.5, "10A"),
            track("C", "a", "b", 100, "2026-12-03T10:00:00.000+0000", 120.0, "9B"),
            track("a", "B", "C", 200, "2025-01-30T10:00:00.000+0000", 99.25, "1A"),
        ];
        for (by, forward, reversed) in [
            (ListSort::Original, [0, 1, 2], [0, 1, 2]),
            (ListSort::Title, [2, 0, 1], [1, 0, 2]),
            (ListSort::Artist, [1, 2, 0], [0, 2, 1]),
            (ListSort::Album, [0, 1, 2], [2, 1, 0]),
            (ListSort::Length, [1, 2, 0], [0, 2, 1]),
            (ListSort::Added, [1, 0, 2], [2, 0, 1]),
            (ListSort::Tempo, [2, 0, 1], [1, 0, 2]),
            (ListSort::Key, [2, 1, 0], [0, 1, 2]),
        ] {
            assert_eq!(sorted(&tracks, by), forward, "{by:?}");
            assert_eq!(sorted(&tracks, turned(by)), reversed, "{by:?} reversed");
        }
    }

    #[test]
    fn songs_without_a_value_come_last_both_ways() {
        let bare = || song(1);
        let dated = |date: &str| Track { date_added: Some(date.into()), ..song(1) };
        let fast = |bpm| Track { bpm: Some(bpm), ..song(1) };
        let odd_key = Track { key: Some("H".into()), key_scale: Some("DORIAN".into()), ..song(1) };
        for (by, tracks) in [
            (ListSort::Added, [bare(), dated("2026-12-02"), dated(""), dated("2026-12-01")]),
            (ListSort::Tempo, [bare(), fast(90.0), bare(), fast(120.0)]),
            (ListSort::Key, [bare(), in_key("1A"), odd_key, in_key("2A")]),
        ] {
            assert_eq!(sorted(&tracks, by), [1, 3, 0, 2], "{by:?}");
            assert_eq!(sorted(&tracks, turned(by)), [3, 1, 0, 2], "{by:?} reversed");
        }
    }

    #[test]
    fn equal_songs_keep_the_order_of_the_list_both_ways() {
        let same = || Track { date_added: Some("2026-12-01".into()), bpm: Some(100.0), ..in_key("9B") };
        let tracks = [same(), same(), same()];
        for (by, _) in ListSort::ALL {
            for order in [by.into(), turned(by)] {
                assert_eq!(sorted(&tracks, order), [0, 1, 2], "{order:?}");
            }
        }
    }

    #[test]
    fn keys_go_round_the_circle() {
        let tracks = ["10A", "12B", "2A", "1B", "9B", "1A"].map(in_key);
        assert_eq!(sorted(&tracks, ListSort::Key), [5, 3, 2, 4, 0, 1]);
    }

    #[test]
    fn liked_songs_are_dated_by_their_place() {
        let tracks = [Track { date_added: Some("2020-01-01".into()), ..song(1) }, song(2), Track { date_added: Some("2026-01-01".into()), ..song(3) }];
        assert_eq!(list_rows(&tracks, "", ListSort::Added.into(), true), [0, 1, 2]);
        assert_eq!(list_rows(&tracks, "", turned(ListSort::Added), true), [2, 1, 0]);
    }

    #[test]
    fn words_come_back_as_the_same_order() {
        let words = ListSort::ALL.map(|(by, _)| ListOrder::from(by).word());
        assert_eq!(words.each_ref().map(Option::as_deref), [None, Some("title"), Some("artist"), Some("album"), Some("length"), Some("added"), Some("tempo"), Some("key")]);
        assert_eq!(turned(ListSort::Added).word().as_deref(), Some("-added"));
        assert_eq!(turned(ListSort::Original).word(), None);
        for (by, _) in &ListSort::ALL[1..] {
            for order in [ListOrder::from(*by), turned(*by)] {
                assert_eq!(ListOrder::from_word(&order.word().unwrap()), order);
            }
        }
    }

    #[test]
    fn an_unknown_word_is_the_original_order() {
        for word in ["", "-", "--title", "tempo2", "Title", "original", "-original"] {
            assert_eq!(ListOrder::from_word(word), ListOrder::default(), "{word:?}");
        }
    }

    fn list(uuid: &str) -> Playlist {
        Playlist { uuid: uuid.into(), title: uuid.into(), ..Default::default() }
    }

    #[test]
    fn a_list_opens_in_its_own_order() {
        let mut test = TestApp::new(WINDOW);
        let opened = |test: &mut TestApp, uuid: &str| {
            test.app.open_playlist_from(&list(uuid));
            test.app.list_order
        };
        assert_eq!(opened(&mut test, "Morning"), ListOrder::default());
        test.app.set_list_order("Morning", turned(ListSort::Added));
        assert_eq!(test.app.list_order, turned(ListSort::Added), "at once");
        assert_eq!(opened(&mut test, "Evening"), ListOrder::default());
        test.app.set_list_order("Evening", ListSort::Tempo.into());
        assert_eq!(opened(&mut test, "album:5"), ListOrder::default());
        assert_eq!(opened(&mut test, "Morning"), turned(ListSort::Added));
        assert_eq!(opened(&mut test, "Evening"), ListSort::Tempo.into());

        test.app.go_back();
        assert_eq!(test.app.list_order, turned(ListSort::Added), "back");
        test.app.go_back();
        assert_eq!(test.app.list_order, ListOrder::default(), "back to the album");
        test.app.go_forward();
        test.app.go_forward();
        assert_eq!(test.app.list_order, ListSort::Tempo.into(), "forward");

        // that of a list that is not open
        test.app.set_list_order("Morning", ListSort::Key.into());
        assert_eq!(test.app.list_order, ListSort::Tempo.into());
        assert_eq!(opened(&mut test, "Morning"), ListSort::Key.into());
    }

    #[test]
    fn the_liked_songs_have_an_order_per_account() {
        let mut test = TestApp::new(WINDOW);
        test.app.cfg.user_id = Some(7);
        test.app.set_list_order(LIKED_UUID, ListSort::Artist.into());
        test.app.cfg.user_id = Some(8);
        assert_eq!(test.app.order_of_list(LIKED_UUID), ListOrder::default());
        test.app.set_list_order(LIKED_UUID, ListSort::Length.into());
        test.app.cfg.user_id = Some(7);
        assert_eq!(test.app.order_of_list(LIKED_UUID), ListSort::Artist.into());
        test.app.open_playlist_from(&list(LIKED_UUID));
        assert_eq!(test.app.list_order, ListSort::Artist.into());
    }

    #[test]
    fn the_original_order_leaves_the_settings() {
        let mut test = TestApp::new(WINDOW);
        test.app.dirty = false;
        test.app.set_list_order("Morning", turned(ListSort::Added));
        assert!(test.app.dirty, "it is written");
        assert_eq!(test.app.cfg.list_orders, [("Morning".to_string(), "-added".to_string())].into());
        test.app.set_list_order("Morning", ListOrder::default());
        assert!(test.app.cfg.list_orders.is_empty());

        test.app.set_list_order("Morning", ListSort::Title.into());
        test.events.send(Ev::Deleted { uuid: "Morning".into() }).unwrap();
        test.frame(vec![]);
        assert!(test.app.cfg.list_orders.is_empty(), "nothing is left of a deleted playlist");
    }

    fn settled(test: &mut TestApp) -> Drawn {
        (0..10).for_each(|_| drop(test.frame(vec![])));
        test.frame(vec![])
    }

    /// What the toolbar has under this name.
    #[track_caller]
    fn part(test: &TestApp, name: &str) -> Rect {
        let id = if name == "field" { Id::new("list_filter").with("frame") } else { Id::new(("list_toolbar", name)) };
        test.ctx.read_response(id).unwrap_or_else(|| panic!("no {name}")).rect
    }

    fn open_menu(test: &mut TestApp) -> Drawn {
        settled(test);
        let button = part(test, "Sort").center();
        test.click(button);
        settled(test)
    }

    /// The button is under this text afterwards.
    #[track_caller]
    fn choose(test: &mut TestApp, entry: &str, button: &str) {
        let drawn = open_menu(test);
        let place = drawn.texts(entry).last().unwrap_or_else(|| panic!("there is no \"{entry}\"")).center();
        test.click(place);
        assert_eq!(settled(test).texts(button).len(), 1, "{button}");
    }

    /// The songs of the page, top down. None plays, so that no title is anywhere else.
    fn rows(drawn: &Drawn) -> Vec<u64> {
        let mut rows: Vec<(u64, f32)> = (1..=12).filter_map(|id| Some((id, drawn.texts(&format!("Song {id}")).first()?.top()))).collect();
        rows.sort_by(|a, b| a.1.total_cmp(&b.1));
        rows.into_iter().map(|(id, _)| id).collect()
    }

    fn silent() -> TestApp {
        let mut test = TestApp::new(WINDOW);
        test.app.queue.clear();
        (test.app.current, test.app.playing) = (None, false);
        test
    }

    #[test]
    fn the_chosen_entry_turns_around() {
        let mut test = silent();
        test.open_songs(3);
        choose(&mut test, "Title", &format!("Sort: Title {ARROW_UP}"));
        assert_eq!(rows(&settled(&mut test)), [1, 2, 3]);
        choose(&mut test, &format!("Title {ARROW_UP}"), &format!("Sort: Title {ARROW_DOWN}"));
        assert_eq!(rows(&settled(&mut test)), [3, 2, 1]);
        assert_eq!(test.app.order_of_list("Morning"), turned(ListSort::Title), "it is remembered");
        choose(&mut test, &format!("Title {ARROW_DOWN}"), &format!("Sort: Title {ARROW_UP}"));
        choose(&mut test, &format!("Title {ARROW_UP}"), &format!("Sort: Title {ARROW_DOWN}"));
        choose(&mut test, "Artist", &format!("Sort: Artist {ARROW_UP}"));

        test.app.open_playlist.as_mut().unwrap().uuid = LIKED_UUID.into();
        choose(&mut test, "Date added", &format!("Sort: Date added {ARROW_DOWN}"));
        assert_eq!(rows(&settled(&mut test)), [1, 2, 3], "the newest first");
        choose(&mut test, &format!("Date added {ARROW_DOWN}"), &format!("Sort: Date added {ARROW_UP}"));
        assert_eq!(rows(&settled(&mut test)), [3, 2, 1]);
    }

    #[test]
    fn the_last_order_can_be_chosen_in_the_smallest_window() {
        for theme in [GLASS, FLOOD] {
            let window = vec2(480.0, 300.0);
            let mut test = if theme == FLOOD { flood(window) } else { TestApp::new(window) };
            test.open_songs(3);
            for track in test.songs() {
                *track = Track { date_added: Some("2026-12-01".into()), bpm: Some(100.0), ..in_key("1A") };
            }
            test.frame(vec![Event::PointerMoved(vec2(240.0, 120.0).to_pos2())]);
            let wheel = |y: f32| Event::MouseWheel { unit: MouseWheelUnit::Point, delta: vec2(0.0, y), modifiers: Modifiers::NONE };
            for _ in 0..40 {
                if settled(&mut test).texts("Sort").first().is_some_and(|text| text.bottom() < 170.0) {
                    break;
                }
                test.frame(vec![wheel(-15.0)]);
            }
            let drawn = open_menu(&mut test);
            let entry = drawn.texts("Album")[0].center();
            test.frame(vec![Event::PointerMoved(entry)]);
            test.frame(vec![wheel(-400.0)]);
            let place = settled(&mut test).texts("Key").last().copied().unwrap_or_else(|| panic!("{theme}: no Key"));
            assert!(place.bottom() + 6.0 <= window.y, "{theme}: {place:?}");
            test.click(place.center());
            assert_eq!(test.app.list_order, ListSort::Key.into(), "{theme}");
        }
    }

    #[test]
    fn nothing_is_sorted_while_nothing_changes() {
        let mut test = silent();
        test.open_songs(500);
        test.app.set_list_order("Morning", turned(ListSort::Title));
        test.app.list_filter = "song".into();
        settled(&mut test);
        let before = SORTED.get();
        assert!(before > 0);
        (0..20).for_each(|_| drop(test.frame(vec![])));
        assert_eq!(SORTED.get(), before);
        test.app.list_filter = "song 1".into();
        test.frame(vec![]);
        assert_eq!(SORTED.get(), before + 1);
    }

    #[test]
    fn every_change_of_the_list_is_seen_at_once() {
        let mut test = silent();
        let mut there = There::with(&[1, 2, 3, 4]);
        test.open_songs(0);
        *test.songs() = there.tracks();
        test.app.set_list_order("Morning", turned(ListSort::Title));
        let shown = |test: &mut TestApp| rows(&test.frame(vec![]));
        settled(&mut test);
        assert_eq!(shown(&mut test), [4, 3, 2, 1]);

        there.list.insert(0, (9, "new".into()));
        let asked = test.app.net.sent();
        tell(&mut test, Ev::PlaylistTracks { uuid: "Morning".into(), tracks: there.tracks(), stamp: None, whole: true, missing: Vec::new(), asked });
        assert_eq!(shown(&mut test), [9, 4, 3, 2, 1], "a song on top");

        test.app.remove_from_playlist(&[0]);
        assert_eq!(shown(&mut test), [4, 3, 2, 1], "a removal");
        answer(&mut test, &mut there);
        assert!(test.app.undo_playlist());
        assert_eq!(shown(&mut test), [9, 4, 3, 2, 1], "put back");
        answer(&mut test, &mut there);
        // the answer has changed the songs too
        assert_eq!(shown(&mut test), [9, 4, 3, 2, 1]);

        test.app.list_filter = "song 3".into();
        assert_eq!(shown(&mut test), [3], "a filter");
        test.app.list_filter.clear();
        test.app.set_list_order("Morning", ListSort::Title.into());
        assert_eq!(shown(&mut test), [1, 2, 3, 4, 9], "another direction");
        test.app.set_list_order("Morning", ListOrder::default());
        assert_eq!(shown(&mut test), [9, 1, 2, 3, 4], "another order");
        test.app.move_in_playlist(0, 2);
        assert_eq!(shown(&mut test), [1, 2, 9, 3, 4], "a move");

        // changed in place, with nobody else who has the songs
        test.songs().swap(0, 1);
        assert_eq!(shown(&mut test), [2, 1, 9, 3, 4], "in place");

        let songs = test.songs();
        for (song, date) in songs.iter_mut().zip(["2026-12-01", "2026-12-02", "2026-12-03", "2026-12-04", "2026-12-05"]) {
            song.date_added = Some(date.into());
        }
        test.app.list_order = ListSort::Added.into();
        assert_eq!(shown(&mut test), [4, 3, 9, 1, 2]);
        test.app.open_playlist.as_mut().unwrap().uuid = LIKED_UUID.into();
        assert_eq!(shown(&mut test), [2, 1, 9, 3, 4], "the same songs in another list");
    }

    #[test]
    fn a_song_put_back_above_does_not_move_a_sorted_page() {
        let mut test = silent();
        // the last one of the list is the first one shown
        let mut there = There::with(&(1..=8).chain(10..=80).chain([9]).collect::<Vec<_>>());
        test.open_songs(0);
        *test.songs() = there.tracks();
        test.app.set_list_order("Morning", turned(ListSort::Title));
        settled(&mut test);
        test.app.remove_from_playlist(&[79]);
        answer(&mut test, &mut there);
        test.frame(vec![Event::PointerMoved(vec2(700.0, 500.0).to_pos2())]);
        test.frame(vec![Event::MouseWheel { unit: MouseWheelUnit::Point, delta: vec2(0.0, -900.0), modifiers: Modifiers::NONE }]);
        let places = |drawn: &Drawn| (1..=80).filter_map(|id| Some((id, drawn.texts(&format!("Song {id}")).first()?.top()))).collect::<Vec<(u64, f32)>>();
        (0..20).for_each(|_| drop(test.frame(vec![])));
        let before = places(&settled(&mut test));
        assert!(before.len() > 4 && !before.iter().any(|(id, _)| *id == 80), "{before:?}");
        assert!(test.app.undo_playlist());
        let after = places(&settled(&mut test));
        let moved: Vec<_> = before.iter().zip(&after).filter(|(was, is)| was.0 != is.0 || (was.1 - is.1).abs() >= 1.0).collect();
        assert!(moved.is_empty(), "{moved:?}");
    }

    #[test]
    fn a_card_plays_the_list_as_it_is_sorted() {
        let ids = |songs: &[Track]| songs.iter().map(|song| song.id).collect::<Vec<_>>();
        for uuid in ["Evening", LIKED_UUID] {
            let loaded = |action: PlAction| {
                let mut test = silent();
                test.app.downloads.sign_in(1);
                test.app.set_list_order(uuid, turned(ListSort::Added));
                test.app.apply_pl_action(list(uuid), action);
                let tracks = [(5, "2026-12-03"), (7, "2026-12-02"), (6, "2026-12-01")].map(|(id, date)| Track { date_added: Some(date.into()), ..song(id) }).to_vec();
                let asked = test.app.net.sent();
                tell(&mut test, Ev::PlaylistTracks { uuid: uuid.into(), tracks, stamp: None, whole: true, missing: Vec::new(), asked });
                test
            };
            assert_eq!(ids(&loaded(PlAction::Play).app.queue), [6, 7, 5], "{uuid}");
            assert_eq!(ids(&loaded(PlAction::Queue).app.queue), [6, 7, 5], "{uuid}");
            let mut test = loaded(PlAction::Shuffle);
            assert!(test.app.cfg.shuffle);
            test.app.toggle_shuffle();
            assert_eq!(ids(&test.app.queue), [6, 7, 5], "{uuid}, shuffle off again");

            let test = loaded(PlAction::Download(true));
            assert_eq!(ids(&test.app.downloads.collection(collection_kind(uuid), uuid).unwrap().tracks), [5, 7, 6], "{uuid}");
            let mut test = loaded(PlAction::AddTo(playlist_edit::Into::Existing { uuid: "Morning".into(), title: "Morning".into() }));
            let added = std::iter::from_fn(|| test.commands.try_recv().ok()).find_map(|cmd| if let Cmd::AddToPlaylist { songs, .. } = cmd { Some(songs) } else { None });
            assert_eq!(added.unwrap().iter().map(|song| song.id).collect::<Vec<_>>(), [5, 7, 6], "{uuid}");
        }
    }

    #[test]
    fn original_order_does_not_turn() {
        let mut test = TestApp::new(WINDOW);
        test.open_songs(3);
        test.app.set_list_order("Morning", turned(ListSort::Title));
        for _ in 0..3 {
            choose(&mut test, "Original order", "Sort");
            assert_eq!(test.app.list_order, ListOrder::default());
            assert!(test.app.cfg.list_orders.is_empty());
        }
    }

    #[test]
    fn orders_no_song_has_are_not_offered() {
        const SOME: [&str; 3] = ["Date added", "Tempo", "Key"];
        let dated = |date: &str| Track { date_added: Some(date.into()), ..song(2) };
        let no_key = Track { key: Some("H".into()), key_scale: Some("DORIAN".into()), ..song(2) };
        for (uuid, track, offered) in [
            ("Morning", song(2), [false, false, false]),
            ("Morning", dated("2026-12-01"), [true, false, false]),
            ("Morning", dated(""), [false, false, false]),
            ("Morning", Track { bpm: Some(99.0), ..song(2) }, [false, true, false]),
            ("Morning", in_key("1A"), [false, false, true]),
            ("Morning", no_key, [false, false, false]),
            (LIKED_UUID, song(2), [true, false, false]),
        ] {
            let mut test = TestApp::new(WINDOW);
            test.open_songs(3);
            test.songs()[1] = track;
            test.app.open_playlist.as_mut().unwrap().uuid = uuid.into();
            let drawn = open_menu(&mut test);
            assert!(["Original order", "Title", "Artist", "Album", "Length"].iter().all(|name| drawn.contains(name)));
            assert_eq!(SOME.map(|name| !drawn.texts(name).is_empty()), offered, "{uuid}");
        }
    }

    #[test]
    fn the_chosen_order_is_offered_though_no_song_has_it() {
        let mut test = TestApp::new(WINDOW);
        test.open_songs(3);
        test.app.set_list_order("Morning", ListSort::Tempo.into());
        let drawn = open_menu(&mut test);
        assert_eq!(["Tempo ↑", "Key", "Date added"].map(|name| drawn.texts(&name.replace('↑', ARROW_UP)).len()), [1, 0, 0]);
    }

    #[test]
    fn an_artist_keeps_the_focus_when_the_toolbar_wraps() {
        let mut lost = vec![];
        for theme in [GLASS, FLOOD] {
            let window = vec2(480.0, 900.0);
            let mut test = if theme == FLOOD { flood(window) } else { TestApp::new(window) };
            test.open_songs(6);
            test.app.open_playlist.as_mut().unwrap().uuid = LIKED_UUID.into();
            let is_one_line = |test: &TestApp| (part(test, "field").center().y - part(test, "Sort").center().y).abs() < 1.0;
            let focused = |test: &TestApp| test.ctx.memory(|memory| memory.focused()).and_then(|id| test.ctx.read_response(id)).map(|link| link.rect);
            let artist = |test: &mut TestApp| settled(test).texts("Artist 3")[0].center();
            let place = artist(&mut test);
            assert!(is_one_line(&test), "{theme}");
            for _ in 0..80 {
                if focused(&test).is_some_and(|link| link.contains(place) && link.height() < 30.0) {
                    break;
                }
                test.frame(vec![Event::Key { key: Key::Tab, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE }]);
                test.frame(vec![]);
            }
            assert!(focused(&test).is_some_and(|link| link.contains(place) && link.height() < 30.0), "{theme}: Tab does not reach the artist");

            // the liked songs are in this order already
            test.app.set_list_order(LIKED_UUID, ListSort::Added.into());
            let place = artist(&mut test);
            assert!(!is_one_line(&test), "{theme}");
            let link = focused(&test);
            if !link.is_some_and(|link| link.contains(place) && link.height() < 30.0) {
                lost.push(format!("{theme}: {link:?}, not at {place:?}"));
            }
        }
        assert!(lost.is_empty(), "{lost:?}");
    }

    #[test]
    fn the_toolbar_fits_with_the_longest_order() {
        for window in [vec2(480.0, 300.0), vec2(760.0, 440.0), WINDOW] {
            for theme in [GLASS, FLOOD] {
                for filter in ["", "song"] {
                    let mut test = if theme == FLOOD { flood(window) } else { TestApp::new(window) };
                    test.open_songs(12);
                    test.app.open_playlist.as_mut().unwrap().uuid = LIKED_UUID.into();
                    test.app.set_list_order(LIKED_UUID, ListSort::Added.into());
                    test.app.list_filter = filter.into();
                    let what = format!("{theme} at {window}, {filter:?}");
                    settled(&mut test);
                    let [field, select, sort] = ["field", "Select", "Sort"].map(|name| part(&test, name));
                    let clear = if filter.is_empty() { 0.0 } else { 15.0 + 8.0 };
                    let with_clear = field.with_max_x(field.right() + clear);
                    assert!(!with_clear.intersects(select) && !with_clear.intersects(sort) && !select.intersects(sort), "{what}: {field:?}, {select:?}, {sort:?}");
                    assert!(select.left() >= field.left() - 0.5 && [with_clear, sort].iter().all(|part| part.right() <= window.x), "{what}: {field:?}, {select:?}, {sort:?}");
                    assert!(field.width() >= 80.0, "{what}: {field:?}");
                    let is_one_line = (field.center().y - sort.center().y).abs() < 1.0;
                    assert_eq!(is_one_line, window.x > 480.0, "{what}: {field:?}, {sort:?}");
                }
            }
        }
    }
}
