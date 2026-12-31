//! Playlists of others, mixes and albums that are saved to the library, and artists that are followed.

use std::collections::HashSet;

use super::refresh::SAVED;
use super::{App, HomeLoad, LIKED_UUID};
use crate::model::{Artist, Playlist, Saved, SavedKind};
use crate::net::Cmd;

impl App {
    /// Whether this is one of the user's own playlists, which can be edited and deleted.
    pub(super) fn owns(&self, uuid: &str) -> bool {
        self.playlists.iter().any(|own| own.uuid == uuid)
    }

    fn is_by_user(&self, list: &Playlist) -> bool {
        let creator = list.creator.as_ref().and_then(|creator| creator.id);
        self.owns(&list.uuid) || creator.is_some() && creator == self.cfg.user_id
    }

    /// Whether it is saved to the library, or `None` if it cannot be.
    pub(super) fn is_saved(&self, list: &Playlist) -> Option<bool> {
        if list.uuid == LIKED_UUID || self.is_by_user(list) {
            return None;
        }
        if self.saved.iter().any(|saved| saved.list.uuid == list.uuid) {
            return Some(true);
        }
        // one that does not say whose it is may be the user's own, and those are not known yet
        let is_doubtful = SavedKind::of(&list.uuid) == SavedKind::Playlist
            && list.creator.as_ref().is_none_or(|creator| creator.id.is_none())
            && self.playlists.is_empty()
            && (self.playlists_loading || self.offline);
        (!is_doubtful).then_some(false)
    }

    /// What of it counts among the playlists.
    pub(super) fn saved_lists(&self) -> impl Iterator<Item = &Playlist> {
        self.saved.iter().map(|saved| &saved.list).filter(|list| SavedKind::of(&list.uuid) != SavedKind::Artist)
    }

    /// The artists followed, sorted by name.
    pub(super) fn followed(&self) -> impl Iterator<Item = &Playlist> {
        self.saved.iter().map(|saved| &saved.list).filter(|list| SavedKind::of(&list.uuid) == SavedKind::Artist)
    }

    pub(super) fn set_saved(&mut self, mut list: Playlist, is_saved: bool) {
        // taking an own playlist out of the library would delete it
        if self.is_saved(&list).is_none() {
            return;
        }
        // the card of an artist in the search is called after what it plays
        if let Some(name) = list.creator.as_ref().and_then(|creator| creator.name.as_ref()).filter(|_| SavedKind::of(&list.uuid) == SavedKind::Artist) {
            list.title.clone_from(name);
        }
        let entry = Saved { added: None, list };
        Saved::change(&mut self.saved, entry.clone(), is_saved);
        self.settle_saved();
        self.send_change(Cmd::SetSaved { entry: Box::new(entry), is_saved });
    }

    /// A follow keeps what was known of the artist then, which can be less than their page says.
    pub(super) fn artist_known(&mut self, artist: &Artist) {
        let page = artist.as_list();
        let Some(saved) = self.saved.iter_mut().find(|saved| saved.list.uuid == page.uuid) else { return };
        let list = &mut saved.list;
        let is_renamed = !artist.name.is_empty() && list.title != artist.name;
        let is_pictured = page.square_image.is_some() && list.square_image != page.square_image;
        if is_renamed {
            (list.title, list.creator) = (page.title, page.creator);
        }
        if is_pictured {
            list.square_image = page.square_image;
        }
        if is_renamed || is_pictured {
            let entry = Box::new(saved.clone());
            self.net.send(Cmd::KeepSaved { entry });
            self.settle_saved();
        }
    }

    /// What was known at the end of the last session.
    pub(super) fn read_saved(&mut self) {
        self.saved.clear();
        for kind in SavedKind::ALL {
            let Some(kept) = crate::cache::read::<Vec<Saved>>(kind.cache_name()) else { continue };
            self.kind_known(kind);
            self.saved.extend(kept);
        }
        self.settle_saved();
    }

    /// Takes in the kinds that have come; the others stay as they are.
    pub(super) fn saved_arrived(&mut self, kinds: Vec<(SavedKind, Vec<Saved>)>) {
        if kinds.len() == SavedKind::ALL.len() {
            self.refresh.saved_loaded();
        }
        for (kind, all) in kinds {
            self.saved.retain(|saved| SavedKind::of(&saved.list.uuid) != kind);
            self.saved.extend(all);
            self.kind_known(kind);
        }
        self.settle_saved();
    }

    fn kind_known(&mut self, kind: SavedKind) {
        if kind == SavedKind::Artist {
            self.artists_load = HomeLoad::Done;
        }
    }

    pub(super) fn artists_failed(&mut self) {
        if self.artists_load != HomeLoad::Done {
            self.artists_load = HomeLoad::Failed;
        }
    }

    /// Why no artists are there.
    pub(super) fn artists_state(&self) -> HomeLoad {
        match self.artists_load {
            HomeLoad::Done => HomeLoad::Done,
            _ if self.offline => HomeLoad::Failed,
            _ if self.refresh.is_awaited(SAVED) => HomeLoad::Waiting,
            load => load,
        }
    }

    /// Puts the lists in order, the artists by name behind the others, each once, without those that turn out to be the
    /// user's own.
    pub(super) fn settle_saved(&mut self) {
        let mut saved = std::mem::take(&mut self.saved);
        Saved::sort(&mut saved);
        // one can come on two pages if another is added while they are read
        let mut known = HashSet::new();
        saved.retain(|saved| !self.is_by_user(&saved.list) && known.insert(saved.list.uuid.clone()));
        saved.sort_by_cached_key(|saved| (SavedKind::of(&saved.list.uuid) == SavedKind::Artist).then(|| saved.list.title.to_lowercase()));
        self.saved = saved;
    }
}

#[cfg(test)]
mod tests {
    use eframe::egui::{pos2, vec2, Event, FontId, Key, Modifiers, MouseWheelUnit, PointerButton, Pos2, Rect, Shape, Vec2};

    use super::super::pieces::tests::place;
    use super::super::pieces::WallKind;
    use super::super::test_app::{song, Drawn, TestApp};
    use super::super::{PlAction, View, LIKED_UUID};
    use crate::download::store::Collection;
    use crate::model::{Artist, ArtistPage, Playlist, PlaylistCreator, Saved, SavedKind, SearchResults};
    use crate::net::{Cmd, Ev};
    use crate::relief_gl::State;
    use crate::theme::files::FLOOD;
    use crate::theme::read::read;
    use crate::ui::icons;

    fn by(uuid: &str, title: &str, creator: (Option<u64>, &str)) -> Playlist {
        let creator = Some(PlaylistCreator { id: creator.0, name: Some(creator.1.into()) });
        Playlist { uuid: uuid.into(), title: title.into(), creator, ..Default::default() }
    }

    fn theirs() -> Playlist {
        Playlist { number_of_tracks: Some(24), ..by("theirs", "Rainy Days", (Some(0), "TIDAL")) }
    }

    fn mix() -> Playlist {
        by("mix:1", "Daily Mix", (None, "TIDAL"))
    }

    fn album() -> Playlist {
        by("album:7", "Seven", (None, "Three"))
    }

    fn at(added: &str, list: Playlist) -> Saved {
        Saved { added: Some(added.into()), list }
    }

    /// One of each kind, the album first.
    fn all_kinds() -> Vec<(SavedKind, Vec<Saved>)> {
        vec![
            (SavedKind::Playlist, vec![at("2026-01-01", theirs())]),
            (SavedKind::Mix, vec![at("2026-01-02", mix())]),
            (SavedKind::Album, vec![at("2026-01-03", album())]),
            (SavedKind::Artist, vec![]),
        ]
    }

    fn tell(test: &mut TestApp, event: Ev) {
        test.events.send(event).unwrap();
        test.app.handle_net_events();
    }

    /// Glass with the library open and one saved list of each kind.
    fn with_library() -> TestApp {
        let mut test = TestApp::new(vec2(1440.0, 900.0));
        test.app.cfg.user_id = Some(5);
        test.app.cfg.sidebar_expanded = true;
        let asked = test.app.net.sent();
        tell(&mut test, Ev::Saved(all_kinds(), asked));
        settled(&mut test);
        test
    }

    fn settled(test: &mut TestApp) -> Drawn {
        for _ in 0..14 {
            test.frame(vec![]);
        }
        test.frame(vec![])
    }

    fn uuids(test: &TestApp) -> Vec<&str> {
        test.app.saved.iter().map(|saved| saved.list.uuid.as_str()).collect()
    }

    /// The changes and looks that were sent since the last time.
    fn sent(test: &mut TestApp) -> Vec<String> {
        std::iter::from_fn(|| test.commands.try_recv().ok())
            .filter_map(|cmd| match cmd {
                Cmd::SetSaved { entry, is_saved } => Some(format!("{} {}", if is_saved { "save" } else { "remove" }, entry.list.uuid)),
                Cmd::CheckSaved => Some("check".into()),
                Cmd::KeepSaved { entry } => Some(format!("keep {} {}", entry.list.uuid, entry.list.title)),
                _ => None,
            })
            .collect()
    }

    /// The font of the heart that stands beside this text.
    fn heart_beside(drawn: &Drawn, label: &str) -> Option<FontId> {
        let label = drawn.texts(label)[0];
        drawn.shapes.iter().find_map(|clipped| match &clipped.shape {
            Shape::Text(text) if text.galley.text() == icons::HEART => {
                let rect = text.visual_bounding_rect();
                let is_beside = (rect.center().y - label.center().y).abs() < 6.0 && (0.0..30.0).contains(&(label.left() - rect.left()));
                is_beside.then(|| text.galley.job.sections[0].format.font_id.clone())
            }
            _ => None,
        })
    }

    #[test]
    fn the_button_of_a_page_saves_and_takes_out_again() {
        for list in [theirs(), mix(), album()] {
            let mut test = TestApp::new(vec2(1440.0, 900.0));
            test.app.open_playlist_from(&list);
            let drawn = settled(&mut test);
            assert_eq!(heart_beside(&drawn, "Save").unwrap().family, eframe::egui::FontFamily::Proportional);
            sent(&mut test);
            test.click(drawn.texts("Save")[0].center());
            assert_eq!(sent(&mut test), [format!("save {}", list.uuid)]);
            assert_eq!(uuids(&test), [list.uuid.as_str()]);
            let drawn = settled(&mut test);
            assert!(drawn.texts("Save").is_empty());
            assert_eq!(heart_beside(&drawn, "Saved").unwrap().family, crate::ui::fill_family());
            test.click(drawn.texts("Saved")[0].center());
            assert_eq!(sent(&mut test), [format!("remove {}", list.uuid)]);
            assert!(test.app.saved.is_empty());
        }
    }

    #[test]
    fn the_buttons_of_a_page_fit_into_a_narrow_window() {
        let mut test = TestApp::new(vec2(700.0, 800.0));
        test.app.cfg.sidebar_expanded = true;
        test.app.downloads.sign_in(5);
        test.app.open_playlist_from(&theirs());
        let open = test.app.open_playlist.as_mut().unwrap();
        (open.tracks, open.loading) = (std::sync::Arc::new((1..=3).map(song).collect()), false);
        let drawn = settled(&mut test);
        for label in ["Play all", "Shuffle", "Save", "Download", "Sort"] {
            let right = drawn.texts(label).first().map(|text| text.right());
            assert!(right.is_some_and(|right| right < 680.0), "{label}: {right:?}");
        }
    }

    #[test]
    fn a_page_saves_what_the_library_shows_of_it() {
        let mut test = TestApp::new(vec2(1440.0, 900.0));
        test.app.open_playlist_from(&theirs());
        let open = test.app.open_playlist.as_mut().unwrap();
        (open.tracks, open.loading) = (std::sync::Arc::new((1..=3).map(song).collect()), false);
        let page = settled(&mut test).texts("Save")[0].center();
        test.click(page);
        let list = &test.app.saved[0].list;
        assert_eq!((list.title.as_str(), list.track_count()), ("Rainy Days", 3));
        assert_eq!(list.creator.as_ref().unwrap().name.as_deref(), Some("TIDAL"));
    }

    #[test]
    fn what_is_the_user_s_own_cannot_be_saved_or_taken_out() {
        let mut test = TestApp::new(vec2(1440.0, 900.0));
        test.app.cfg.user_id = Some(5);
        let listed = test.app.playlists[0].clone();
        let not_listed_yet = by("new", "New", (Some(5), "Alex"));
        for list in [listed, not_listed_yet, by(LIKED_UUID, "Liked Songs", (None, "Alex"))] {
            assert_eq!(test.app.is_saved(&list), None, "{}", list.uuid);
            test.app.open_playlist_from(&list);
            let drawn = settled(&mut test);
            assert!(drawn.texts("Save").is_empty() && drawn.texts("Saved").is_empty(), "{}", list.uuid);
            // whatever asks for it
            for is_saved in [true, false] {
                test.app.apply_pl_action(list.clone(), PlAction::Save(is_saved));
            }
            assert_eq!(sent(&mut test), Vec::<String>::new(), "{}", list.uuid);
            assert!(test.app.saved.is_empty());
        }
        assert_eq!(test.app.is_saved(&theirs()), Some(false), "the test asks the right thing");
    }

    #[test]
    fn a_playlist_of_nobody_waits_until_the_own_ones_are_known() {
        let mut test = TestApp::new(vec2(1440.0, 900.0));
        let list = Playlist { creator: None, ..theirs() };
        assert_eq!(test.app.is_saved(&list), Some(false));
        test.app.playlists.clear();
        test.app.playlists_loading = true;
        assert_eq!(test.app.is_saved(&list), None);
        assert_eq!((test.app.is_saved(&theirs()), test.app.is_saved(&mix())), (Some(false), Some(false)));
        test.app.playlists_loading = false;
        assert_eq!(test.app.is_saved(&list), Some(false), "there are none");
        test.app.offline = true;
        assert_eq!(test.app.is_saved(&list), None);
    }

    #[test]
    fn saved_lists_stand_below_the_own_ones_and_say_what_they_are() {
        let mut test = with_library();
        assert_eq!(uuids(&test), ["album:7", "mix:1", "theirs"]);
        assert_eq!(test.app.playlists.len(), 2, "they are not among the own ones");
        let drawn = settled(&mut test);
        // (Home shows the own ones too)
        let row = |text: &str| drawn.texts(text).into_iter().filter(|text| text.left() < 200.0).map(|text| text.top()).fold(f32::NAN, f32::min);
        let tops = ["Liked Songs", "Morning", "Evening", "Seven", "Album · Three", "Daily Mix", "Mix", "Rainy Days", "Playlist · 24 tracks"].map(row);
        assert!(tops.is_sorted_by(|a, b| a < b), "{tops:?}");
        assert_eq!(test.app.all_playlists().len(), 3, "\"Your playlists\" on Home are the own ones");
    }

    #[test]
    fn a_long_library_loads_only_the_covers_around_those_in_sight() {
        let mut test = with_library();
        let many = |n: u32| at("2026-02-01", Playlist { square_image: Some(format!("https://covers/{n}")), ..by(&format!("album:{n}"), "One", (None, "Three")) });
        let asked = test.app.net.sent();
        tell(&mut test, Ev::Saved(vec![(SavedKind::Album, (100..500).map(many).collect())], asked));
        settled(&mut test);
        let covers = std::iter::from_fn(|| test.commands.try_recv().ok()).filter(|cmd| matches!(cmd, Cmd::Image(url) if url.contains("//covers/"))).count();
        assert!((10..60).contains(&covers), "{covers}");
    }

    #[test]
    fn a_list_that_came_on_two_pages_is_shown_once() {
        let mut test = with_library();
        let asked = test.app.net.sent();
        tell(&mut test, Ev::Saved(vec![(SavedKind::Album, vec![at("2026-01-05", album()), at("2026-01-04", by("album:8", "Eight", (None, "Three"))), at("2026-01-05", album())])], asked));
        assert_eq!(uuids(&test), ["album:7", "album:8", "mix:1", "theirs"]);
    }

    #[test]
    fn enter_opens_every_row_of_the_sidebar() {
        let mut test = with_library();
        test.app.home.clear();
        let asked = test.app.net.sent();
        let many = (100..140).map(|n| at("2026-02-01", by(&format!("album:{n}"), &format!("Record {n}"), (None, "Three")))).collect();
        tell(&mut test, Ev::Saved(vec![(SavedKind::Album, many)], asked));
        settled(&mut test);
        let key = |key| Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE };
        let mut opened = Vec::new();
        for _ in 0..70 {
            test.frame(vec![key(Key::Tab)]);
            let row = test.ctx.memory(|memory| memory.focused()).and_then(|id| test.ctx.read_response(id)).map(|row| row.rect);
            // Enter right away, before the list has scrolled
            test.frame(vec![key(Key::Enter)]);
            if row.is_some_and(|row| row.height() == 58.0) {
                opened.extend(test.app.open_playlist.take().map(|open| open.uuid));
                let drawn = settled(&mut test);
                let focused = test.ctx.memory(|memory| memory.focused()).and_then(|id| test.ctx.read_response(id)).unwrap().rect;
                assert!(drawn.shapes.iter().any(|clipped| clipped.clip_rect.contains_rect(focused.shrink(1.0)) && matches!(clipped.shape, Shape::Text(_))), "{opened:?}");
            }
        }
        let expected: Vec<String> = (100..140).map(|n| format!("album:{n}")).collect();
        assert_eq!(opened.into_iter().filter(|uuid| uuid.starts_with("album:1")).collect::<Vec<_>>(), expected);
    }

    #[test]
    fn enter_opens_the_row_with_the_focus_after_the_wheel_has_moved_it_away() {
        let mut test = with_library();
        test.app.home.clear();
        let asked = test.app.net.sent();
        let many = (100..140).map(|n| at("2026-02-01", by(&format!("album:{n}"), &format!("Record {n}"), (None, "Three")))).collect();
        tell(&mut test, Ev::Saved(vec![(SavedKind::Album, many)], asked));
        let row = settled(&mut test).texts("Record 100")[0].center();
        let key = |key| Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE };
        let has_focus = |test: &TestApp| test.ctx.memory(|memory| memory.focused()).and_then(|id| test.ctx.read_response(id)).is_some_and(|focused| focused.rect.height() == 58.0 && focused.rect.contains(row));
        for _ in 0..30 {
            if !has_focus(&test) {
                test.frame(vec![key(Key::Tab)]);
                settled(&mut test);
            }
        }
        assert!(has_focus(&test));
        test.frame(vec![Event::PointerMoved(row), Event::MouseWheel { unit: MouseWheelUnit::Point, delta: vec2(0.0, -1500.0), modifiers: Modifiers::NONE }]);
        assert!(!settled(&mut test).contains("Record 100"), "it is out of sight");
        test.frame(vec![key(Key::Enter)]);
        assert_eq!(test.app.open_playlist.as_ref().map(|open| open.uuid.as_str()), Some("album:100"));
    }

    #[test]
    fn a_long_description_does_not_wrap_the_buttons_of_a_wide_page() {
        let mut test = TestApp::new(vec2(1440.0, 900.0));
        let mut own = test.app.playlists[0].clone();
        own.description = Some("Everything that was on while the kitchen was being painted, and then some. ".repeat(6));
        test.app.downloads.sign_in(5);
        test.app.downloads.keep(Collection { kind: "playlist".into(), id: own.uuid.clone(), title: own.title.clone(), cover: None, tracks: (1..=456).map(song).collect() });
        test.app.open_playlist_from(&own);
        let open = test.app.open_playlist.as_mut().unwrap();
        (open.tracks, open.loading) = (std::sync::Arc::new((1..=456).map(song).collect()), false);
        let drawn = settled(&mut test);
        let [play, download, edit] = ["Play all", "Downloading 0/456", "Edit details"].map(|label| drawn.texts(label)[0]);
        assert!((play.center().y - edit.center().y).abs() < 2.0 && (play.center().y - download.center().y).abs() < 2.0, "{play:?} {download:?} {edit:?}");
    }

    #[test]
    fn a_library_of_saved_lists_alone_is_not_empty() {
        let mut test = with_library();
        test.app.cfg.theme = FLOOD.into();
        test.app.playlists.clear();
        test.app.open_wall(WallKind::Playlists);
        for is_offline in [false, true] {
            test.app.offline = is_offline;
            for _ in 0..10 {
                settled(&mut test);
            }
            let drawn = settled(&mut test);
            assert!(drawn.contains("Seven"), "{is_offline}");
            assert!(!drawn.contains("You have no playlists yet") && !drawn.contains("Nothing is downloaded yet"), "{is_offline}");
        }
    }

    #[test]
    fn the_wall_and_the_text_navigation_show_them_too() {
        let mut test = with_library();
        test.app.cfg.theme = FLOOD.into();
        settled(&mut test);
        test.wait_for_fonts();
        let drawn = settled(&mut test);
        let tops = ["Evening", "Seven", "Daily Mix", "Rainy Days"].map(|name| drawn.texts(name)[0].top());
        assert!(tops.is_sorted_by(|a, b| a < b), "text navigation: {tops:?}");
        let before = ["Seven", "Daily Mix", "Rainy Days"].map(|name| drawn.texts(name).len());
        test.app.open_wall(WallKind::Playlists);
        for _ in 0..10 {
            settled(&mut test);
        }
        let drawn = settled(&mut test);
        assert_eq!(["Seven", "Daily Mix", "Rainy Days"].map(|name| drawn.texts(name).len()), before.map(|count| count + 1), "wall");
    }

    #[test]
    fn the_menu_of_a_saved_list_takes_it_out_and_cannot_delete_it() {
        let mut test = with_library();
        let row = |test: &mut TestApp, name: &str| settled(test).texts(name)[0].center();
        for (name, uuid) in [("Seven", "album:7"), ("Daily Mix", "mix:1"), ("Rainy Days", "theirs")] {
            let at = row(&mut test, name);
            let menu = test.press(at, PointerButton::Secondary);
            assert!(!menu.contains("Edit details") && !menu.contains("Delete") && !menu.contains("Add to library"), "{name}");
            let entry = menu.texts(&format!("{}  Remove from library", icons::HEART))[0].center();
            sent(&mut test);
            test.click(entry);
            assert_eq!(sent(&mut test), [format!("remove {uuid}")]);
            assert!(!uuids(&test).contains(&uuid));
        }
        let own = row(&mut test, "Evening");
        let menu = test.press(own, PointerButton::Secondary);
        assert!(menu.contains("Edit details") && !menu.contains("  Remove from library") && !menu.contains("  Add to library"));
    }

    #[test]
    fn the_menu_of_a_card_adds_it() {
        let mut test = TestApp::new(vec2(1440.0, 900.0));
        test.app.home = vec![("Popular".into(), vec![theirs()])];
        let card = settled(&mut test).texts("Rainy Days")[0].center();
        let menu = test.press(card, PointerButton::Secondary);
        let entry = menu.texts(&format!("{}  Add to library", icons::HEART))[0].center();
        sent(&mut test);
        test.click(entry);
        assert_eq!((sent(&mut test), uuids(&test)), (vec!["save theirs".to_string()], vec!["theirs"]));
    }

    #[test]
    fn what_is_added_here_comes_first() {
        let mut test = with_library();
        test.app.set_saved(by("mix:2", "Second", (None, "TIDAL")), true);
        test.app.set_saved(by("album:8", "Eight", (None, "Three")), true);
        assert_eq!(uuids(&test), ["album:8", "mix:2", "album:7", "mix:1", "theirs"]);
        // one that is saved already stays one
        test.app.set_saved(theirs(), true);
        assert_eq!(uuids(&test), ["theirs", "album:8", "mix:2", "album:7", "mix:1"]);
    }

    #[test]
    fn a_kind_that_is_missing_stays_and_an_empty_one_goes() {
        let mut test = with_library();
        let asked = test.app.net.sent();
        tell(&mut test, Ev::Saved(vec![(SavedKind::Mix, vec![])], asked));
        assert_eq!(uuids(&test), ["album:7", "theirs"]);
        tell(&mut test, Ev::Saved(vec![(SavedKind::Playlist, vec![]), (SavedKind::Album, vec![])], asked));
        assert_eq!(uuids(&test), Vec::<&str>::new());
    }

    #[test]
    fn an_older_answer_does_not_undo_a_change() {
        let mut test = with_library();
        let before = test.app.net.sent();
        test.app.set_saved(mix(), false);
        test.app.set_saved(by("album:8", "Eight", (None, "Three")), true);
        assert_eq!(sent(&mut test), ["remove mix:1", "save album:8"]);
        tell(&mut test, Ev::Saved(all_kinds(), before));
        assert_eq!(uuids(&test), ["album:8", "album:7", "theirs"]);
        assert_eq!(sent(&mut test), ["check"], "asked for again");
        let now = test.app.net.sent();
        tell(&mut test, Ev::Saved(all_kinds(), now));
        assert_eq!(uuids(&test), ["album:7", "mix:1", "theirs"], "what comes now counts");
        assert_eq!(sent(&mut test), Vec::<String>::new());
    }

    #[test]
    fn a_change_that_failed_is_undone_and_told() {
        let mut test = with_library();
        test.app.set_saved(mix(), false);
        let change = test.app.net.sent();
        assert_eq!(uuids(&test), ["album:7", "theirs"]);
        // what the worker sends then
        tell(&mut test, Ev::Error("HTTP 500".into()));
        tell(&mut test, Ev::Saved(vec![(SavedKind::Mix, vec![at("2026-01-02", mix())])], change));
        assert_eq!(uuids(&test), ["album:7", "mix:1", "theirs"]);
        assert!(test.app.toast.as_ref().unwrap().0.contains("HTTP 500"));
    }

    #[test]
    fn a_list_that_turns_out_to_be_an_own_one_is_shown_once() {
        let mut test = with_library();
        let mut own = test.app.playlists.clone();
        own.push(theirs());
        let asked = test.app.net.sent();
        tell(&mut test, Ev::Playlists(own, asked));
        assert_eq!(uuids(&test), ["album:7", "mix:1"]);
        tell(&mut test, Ev::Saved(all_kinds(), asked));
        assert_eq!(uuids(&test), ["album:7", "mix:1"], "in either order");
    }

    #[test]
    fn a_sign_out_empties_it_for_good() {
        let mut test = with_library();
        let asked = test.app.net.sent();
        test.app.logout();
        assert!(test.app.saved.is_empty());
        tell(&mut test, Ev::Saved(all_kinds(), asked));
        assert!(test.app.saved.is_empty());
    }

    #[test]
    fn it_is_there_at_the_next_start_and_without_a_connection() {
        let _cache = crate::cache::test_dir();
        for (kind, all) in all_kinds() {
            crate::cache::write(kind.cache_name(), &all);
        }
        let mut test = TestApp::new(vec2(1440.0, 900.0));
        test.app.offline = true;
        test.app.playlists.clear();
        test.app.read_saved();
        assert_eq!(uuids(&test), ["album:7", "mix:1", "theirs"]);
        assert!(["Seven", "Daily Mix", "Rainy Days"].iter().all(|name| settled(&mut test).contains(name)));
    }

    #[test]
    fn a_saved_list_is_kept_and_played_like_any_other() {
        let mut test = with_library();
        test.app.downloads.sign_in(5);
        for (list, kind) in [(theirs(), "playlist"), (mix(), "playlist"), (album(), "album")] {
            sent(&mut test);
            test.app.apply_pl_action(list.clone(), PlAction::Download(true));
            test.app.apply_pl_action(list.clone(), PlAction::Play);
            let asked = test.app.net.sent();
            tell(&mut test, Ev::PlaylistTracks { uuid: list.uuid.clone(), tracks: (1..=3).map(song).collect(), stamp: None, whole: true, missing: Vec::new(), asked });
            assert!(test.app.downloads.collection(kind, &list.uuid).is_some(), "{}", list.uuid);
            assert_eq!(test.app.playing_from.as_deref(), Some(list.uuid.as_str()));
        }
    }

    const BOARD: &str = include_str!("../../examples/themes/board.toml");

    fn marlow() -> Artist {
        Artist { id: 7, name: "Marlow".into(), picture: Some("a-b".into()) }
    }

    /// The page of an artist in this theme.
    fn page_of(theme: &str, window: Vec2) -> TestApp {
        let mut test = TestApp::new(window);
        match theme {
            "Flood" => test.app.cfg.theme = FLOOD.into(),
            "Board" => test.pick(read(BOARD).unwrap_or_else(|problem| panic!("{problem}"))),
            _ => {}
        }
        test.app.stage.painter.set_state(State::Works);
        test.wait_for_fonts();
        test.app.view = View::Artist;
        test.app.current_artist = Some(7);
        let page = ArtistPage { artist: marlow(), top_tracks: (1..=6).map(song).collect(), done: true, ..Default::default() };
        test.app.artist_pages.insert(7, page, 1);
        settled(&mut test);
        test
    }

    /// Scrolls the page until this can be seen.
    #[track_caller]
    fn scrolled_to(test: &mut TestApp, label: &str) -> Drawn {
        for _ in 0..30 {
            let drawn = settled(test);
            if !drawn.texts(label).is_empty() {
                return drawn;
            }
            let pointer = place(test, "content").center();
            let wheel = Event::MouseWheel { unit: MouseWheelUnit::Point, delta: vec2(0.0, -20.0), modifiers: Modifiers::NONE };
            test.frame(vec![Event::PointerMoved(pointer), wheel]);
        }
        panic!("no \"{label}\"");
    }

    #[test]
    fn the_button_on_the_page_follows_and_stops() {
        for theme in ["Glass", "Flood", "Board"] {
            for window in [vec2(1440.0, 900.0), vec2(480.0, 300.0)] {
                let what = format!("{theme} at {window:?}");
                let mut test = page_of(theme, window);
                for (label, change) in [("Follow", "save artist:7"), ("Following", "remove artist:7")] {
                    let drawn = scrolled_to(&mut test, label);
                    let family = if label == "Follow" { eframe::egui::FontFamily::Proportional } else { crate::ui::fill_family() };
                    assert_eq!(heart_beside(&drawn, label).map(|font| font.family), Some(family), "{what}");
                    sent(&mut test);
                    test.click(drawn.texts(label)[0].center());
                    assert_eq!(sent(&mut test), [change], "{what}");
                }
                assert!(test.app.saved.is_empty(), "{what}");
            }
        }
    }

    /// Tall, so that all of the header can be seen at once.
    #[test]
    fn the_buttons_of_an_artist_fit_into_a_narrow_window() {
        for theme in ["Glass", "Flood", "Board"] {
            let mut test = page_of(theme, vec2(480.0, 900.0));
            for after in ["Follow", "Following"] {
                let drawn = settled(&mut test);
                let page = place(&test, "content");
                let buttons = ["Play", "Shuffle", after, "Share"].map(|label| {
                    let found = drawn.texts(label).into_iter().find(|found| page.contains_rect(*found));
                    found.unwrap_or_else(|| panic!("{theme}: no {label} inside {page:?}"))
                });
                for (n, button) in buttons.iter().enumerate() {
                    assert!(buttons[n + 1..].iter().all(|other| !other.intersects(*button)), "{theme}: {buttons:?}");
                }
                if after == "Follow" {
                    test.click(buttons[2].center());
                }
            }
        }
    }

    /// The search has found an artist.
    fn searched() -> TestApp {
        let mut test = TestApp::new(vec2(1440.0, 900.0));
        test.app.view = View::Search;
        (test.app.search_query, test.app.last_query) = ("marlow".into(), "marlow".into());
        test.app.results = Some(SearchResults { artists: vec![marlow()], ..Default::default() });
        test
    }

    fn menu_of_the_card(test: &mut TestApp) -> Drawn {
        // (the narrow library has the name too, out of sight)
        let card = settled(test).texts("Marlow").into_iter().find(|name| name.left() > 100.0).unwrap().center();
        test.press(card, PointerButton::Secondary)
    }

    /// What TIDAL says about the artist, as far as it did.
    fn page_arrives(test: &mut TestApp, name: &str, picture: Option<&str>) {
        let artist = Artist { id: 7, name: name.into(), picture: picture.map(str::to_owned) };
        tell(test, Ev::Artist(Box::new(ArtistPage { artist, done: true, ..Default::default() })));
    }

    /// The name, the artist of it and the picture that are kept of the first saved entry.
    fn kept_of(test: &TestApp) -> (&str, &str, Option<String>) {
        let list = &test.app.saved[0].list;
        (&list.title, list.creator.as_ref().unwrap().name.as_deref().unwrap(), list.cover_url())
    }

    #[test]
    fn the_page_of_a_followed_artist_gives_its_name_and_picture() {
        let mut test = TestApp::new(vec2(1440.0, 900.0));
        // followed before TIDAL has said anything about the artist
        test.app.set_saved(Artist { id: 7, ..Default::default() }.as_list(), true);
        sent(&mut test);
        page_arrives(&mut test, "Marlow", Some("a-b"));
        assert_eq!(kept_of(&test), ("Marlow", "Marlow", marlow().picture_url(320)));
        assert_eq!(sent(&mut test), ["keep artist:7 Marlow"]);
        page_arrives(&mut test, "Marlow", Some("a-b"));
        assert_eq!(sent(&mut test), Vec::<String>::new(), "there is nothing new");
    }

    #[test]
    fn an_artist_page_that_lacks_something_takes_nothing_away() {
        let mut test = TestApp::new(vec2(1440.0, 900.0));
        test.app.set_saved(marlow().as_list(), true);
        sent(&mut test);
        page_arrives(&mut test, "", None);
        assert_eq!(kept_of(&test), ("Marlow", "Marlow", marlow().picture_url(320)));
        assert_eq!(sent(&mut test), Vec::<String>::new());
        page_arrives(&mut test, "Marlowe", None);
        assert_eq!(kept_of(&test), ("Marlowe", "Marlowe", marlow().picture_url(320)));
    }

    #[test]
    fn the_page_of_an_artist_who_is_not_followed_adds_nothing() {
        let mut test = with_library();
        sent(&mut test);
        page_arrives(&mut test, "Marlow", Some("a-b"));
        assert_eq!(uuids(&test), ["album:7", "mix:1", "theirs"]);
        assert_eq!(sent(&mut test), Vec::<String>::new());
    }

    #[test]
    fn the_menu_of_an_artist_follows() {
        let mut test = searched();
        for (label, change) in [("Follow", "save artist:7"), ("Stop following", "remove artist:7")] {
            let menu = menu_of_the_card(&mut test);
            let entry = menu.texts(&format!("{}  {label}", icons::HEART))[0].center();
            sent(&mut test);
            test.click(entry);
            assert_eq!(sent(&mut test), [change]);
            if let Some(kept) = test.app.saved.first() {
                assert_eq!((kept.list.title.as_str(), kept.list.cover_url()), ("Marlow", marlow().picture_url(320)), "the name, not what the card is about");
            }
        }
        assert!(test.app.saved.is_empty());
    }

    #[test]
    fn an_artist_has_no_entries_for_playlists() {
        let mut test = searched();
        test.app.downloads.sign_in(5);
        for is_followed in [false, true] {
            if is_followed {
                test.app.set_saved(marlow().as_list(), true);
            }
            let menu = menu_of_the_card(&mut test);
            assert!(menu.contains("Add to queue") && menu.contains(if is_followed { "Stop following" } else { "Follow" }), "{is_followed}");
            for entry in ["Add to playlist", "Download", "Turn Mix", "Edit details", "Delete", "to library", "from library"] {
                assert!(!menu.contains(entry), "{is_followed}: {entry}");
            }
            test.frame(vec![Event::Key { key: Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE }]);
        }
    }

    #[test]
    fn a_refused_change_goes_back_and_is_told() {
        let mut test = page_of("Glass", vec2(1440.0, 900.0));
        let button = scrolled_to(&mut test, "Follow").texts("Follow")[0].center();
        test.click(button);
        let change = test.app.net.sent();
        assert!(settled(&mut test).contains("Following"));
        // what the worker sends then
        tell(&mut test, Ev::Error("HTTP 403".into()));
        tell(&mut test, Ev::Saved(vec![(SavedKind::Artist, vec![])], change));
        let drawn = settled(&mut test);
        assert!(!drawn.contains("Following") && !drawn.texts("Follow").is_empty());
        assert!(drawn.contains("HTTP 403"));
    }

    #[test]
    fn artists_are_not_among_the_playlists() {
        let mut test = with_library();
        follows(&mut test, &[marlow()]);
        assert_eq!(test.app.playlists_of_all(0..100).len(), 6);
        test.app.cfg.theme = FLOOD.into();
        settled(&mut test);
        test.wait_for_fonts();
        assert!(!settled(&mut test).contains("Marlow"), "the names");
        test.app.open_wall(WallKind::Playlists);
        for _ in 0..10 {
            settled(&mut test);
        }
        assert!(!settled(&mut test).contains("Marlow"), "the wall");

        test.app.playlists.clear();
        follows(&mut test, &[marlow()]);
        test.app.saved.retain(|saved| SavedKind::of(&saved.list.uuid) == SavedKind::Artist);
        assert!(settled(&mut test).contains("You have no playlists yet"));
        test.app.offline = true;
        assert!(settled(&mut test).contains("Nothing is downloaded yet"));
    }

    fn artist(id: u64, name: &str) -> Artist {
        Artist { id, name: name.into(), picture: Some(format!("pic-{id}")) }
    }

    /// Added in this order, which is not that of the names.
    fn three() -> [Artist; 3] {
        [artist(9, "zoe"), artist(7, "Marlow"), artist(8, "alex")]
    }

    /// TIDAL says that exactly these are followed.
    fn follows(test: &mut TestApp, artists: &[Artist]) {
        let all = artists.iter().enumerate().map(|(n, artist)| at(&format!("2026-01-01T{n:04}"), artist.as_list())).collect();
        let asked = test.app.net.sent();
        tell(test, Ev::Saved(vec![(SavedKind::Artist, all)], asked));
    }

    /// The first text that is exactly this in the library, which is at the left.
    #[track_caller]
    fn in_library(drawn: &Drawn, text: &str) -> Rect {
        let found = drawn.texts(text).into_iter().filter(|found| found.left() < 220.0).min_by(|a, b| a.top().total_cmp(&b.top()));
        found.unwrap_or_else(|| panic!("no \"{text}\" in the library"))
    }

    /// Where the picture of the row with this name is.
    fn picture_beside(name: Rect) -> Pos2 {
        pos2(name.left() - 33.0, name.center().y + 11.0)
    }

    #[test]
    fn artists_come_last_under_their_word() {
        let mut test = with_library();
        follows(&mut test, &three());
        assert_eq!(test.app.followed().map(|artist| artist.title.as_str()).collect::<Vec<_>>(), ["alex", "Marlow", "zoe"]);
        let drawn = settled(&mut test);
        let tops = ["Rainy Days", "Artists", "alex", "Marlow", "zoe"].map(|text| in_library(&drawn, text).top());
        assert!(tops.is_sorted_by(|a, b| a < b), "{tops:?}");
        assert_eq!(drawn.texts("Artist").iter().filter(|text| text.left() < 220.0).count(), 3);
    }

    fn names(test: &TestApp) -> Vec<&str> {
        test.app.followed().map(|artist| artist.title.as_str()).collect()
    }

    #[test]
    fn whatever_changes_the_artists_sorts_them() {
        let _cache = crate::cache::test_dir();
        let kept: Vec<Saved> = three().iter().map(|artist| at("2026-01-01", artist.as_list())).collect();
        crate::cache::write(SavedKind::Artist.cache_name(), &kept);
        let mut test = with_library();
        test.app.read_saved();
        assert_eq!(names(&test), ["alex", "Marlow", "zoe"], "kept from the last start");

        test.app.set_saved(artist(3, "Neon Orchard").as_list(), true);
        assert_eq!(names(&test), ["alex", "Marlow", "Neon Orchard", "zoe"], "a follow");
        page_arrives(&mut test, "Yarrow", None);
        assert_eq!(names(&test), ["alex", "Neon Orchard", "Yarrow", "zoe"], "a name from the page");
        test.app.set_saved(artist(8, "alex").as_list(), false);
        assert_eq!(names(&test), ["Neon Orchard", "Yarrow", "zoe"], "the end of a follow");

        test.app.logout();
        test.app.login_busy = true;
        tell(&mut test, Ev::LoggedIn { user_id: 6, user_name: "Sam".into(), picture: None, country_code: "US".into() });
        assert!(names(&test).is_empty());
        follows(&mut test, &[artist(5, "Quill"), artist(4, "birch"), artist(6, "Ash")]);
        assert_eq!(names(&test), ["Ash", "birch", "Quill"], "another account");
    }

    #[test]
    fn a_frame_does_not_sort_the_artists() {
        let mut test = with_library();
        follows(&mut test, &three());
        test.app.saved.reverse();
        let drawn = settled(&mut test);
        let tops = ["zoe", "Marlow", "alex"].map(|name| in_library(&drawn, name).top());
        assert!(tops.is_sorted_by(|a, b| a < b), "{tops:?}");
    }

    #[test]
    fn without_any_there_is_no_word() {
        let mut test = with_library();
        let word = |test: &mut TestApp| !settled(test).texts("Artists").is_empty();
        assert!(!word(&mut test), "nobody is followed");
        follows(&mut test, &three());
        assert!(word(&mut test));
        test.app.downloads.sign_in(5);
        test.app.library_downloads = true;
        assert!(!word(&mut test) && !settled(&mut test).contains("Marlow"), "they are not downloads");
        test.app.library_downloads = false;
        follows(&mut test, &[]);
        assert!(!word(&mut test));
    }

    #[test]
    fn a_row_opens_the_artist_and_plays_the_popular_tracks() {
        let mut test = with_library();
        follows(&mut test, &three());
        let name = in_library(&settled(&mut test), "Marlow");
        while test.commands.try_recv().is_ok() {}
        test.click(name.center());
        assert_eq!((test.app.view == View::Artist, test.app.current_artist), (true, Some(7)));
        assert!(std::iter::from_fn(|| test.commands.try_recv().ok()).any(|cmd| matches!(cmd, Cmd::LoadArtist { id: 7 })));

        // the row of the page that is shown is the heavy one
        let heavy = |drawn: &Drawn, name: &str| {
            let at = in_library(drawn, name).center();
            drawn.shapes.iter().any(|clipped| matches!(&clipped.shape, Shape::Text(text) if text.galley.text() == name && text.visual_bounding_rect().contains(at) && text.galley.job.sections[0].format.font_id.family == crate::ui::strong_family()))
        };
        let drawn = settled(&mut test);
        assert_eq!(["alex", "Marlow"].map(|name| heavy(&drawn, name)), [false, true]);

        test.click(picture_beside(in_library(&drawn, "Marlow")));
        let asked = test.app.net.sent();
        assert!(std::iter::from_fn(|| test.commands.try_recv().ok()).any(|cmd| matches!(cmd, Cmd::LoadPlaylist { uuid } if uuid == "artist:7")));
        tell(&mut test, Ev::PlaylistTracks { uuid: "artist:7".into(), tracks: (1..=3).map(song).collect(), stamp: None, whole: true, missing: Vec::new(), asked });
        assert_eq!(test.app.playing_from.as_deref(), Some("artist:7"));
    }

    #[test]
    fn the_menu_of_a_row_is_that_of_an_artist() {
        let mut test = with_library();
        test.app.downloads.sign_in(5);
        follows(&mut test, &three());
        let row = in_library(&settled(&mut test), "Marlow").center();
        let menu = test.press(row, PointerButton::Secondary);
        for entry in ["Add to playlist", "Download", "Turn Mix", "Edit details", "Delete", "from library"] {
            assert!(!menu.contains(entry), "{entry}");
        }
        let entry = menu.texts(&format!("{}  Stop following", icons::HEART))[0].center();
        sent(&mut test);
        test.click(entry);
        assert_eq!(sent(&mut test), ["remove artist:7"]);
        assert!(!settled(&mut test).contains("Marlow"));
    }

    fn five_hundred(test: &mut TestApp) {
        let many: Vec<Artist> = (0..500).map(|n| artist(1000 + n, &format!("Name {n:03}"))).collect();
        follows(test, &many);
    }

    #[test]
    fn five_hundred_artists_ask_only_for_covers_near_the_view() {
        let mut test = with_library();
        test.app.home.clear();
        while test.commands.try_recv().is_ok() {}
        five_hundred(&mut test);
        settled(&mut test);
        let asked = |test: &mut TestApp| std::iter::from_fn(|| test.commands.try_recv().ok()).filter(|cmd| matches!(cmd, Cmd::Image(url) if url.contains("/images/pic/"))).count();
        let first = asked(&mut test);
        assert!((1..60).contains(&first), "{first}");
        let pointer = place(&test, "nav").center();
        let wheel = Event::MouseWheel { unit: MouseWheelUnit::Point, delta: vec2(0.0, -100_000.0), modifiers: Modifiers::NONE };
        test.frame(vec![Event::PointerMoved(pointer), wheel]);
        // (egui scrolls there over some frames)
        for _ in 0..10 {
            settled(&mut test);
        }
        assert!(settled(&mut test).contains("Name 499"));
        let all = first + asked(&mut test);
        assert!(all < 200, "{all}");
    }

    #[test]
    fn an_artist_keeps_the_keyboard_while_the_list_scrolls() {
        let mut test = with_library();
        test.app.home.clear();
        five_hundred(&mut test);
        let row = in_library(&settled(&mut test), "Name 000").center();
        let key = |key| Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE };
        let has_focus = |test: &TestApp| test.ctx.memory(|memory| memory.focused()).and_then(|id| test.ctx.read_response(id)).is_some_and(|focused| focused.rect.height() == 58.0 && focused.rect.contains(row));
        for _ in 0..30 {
            if !has_focus(&test) {
                test.frame(vec![key(Key::Tab)]);
                settled(&mut test);
            }
        }
        assert!(has_focus(&test));
        // the word above the artists goes out of sight too
        test.frame(vec![Event::PointerMoved(row), Event::MouseWheel { unit: MouseWheelUnit::Point, delta: vec2(0.0, -1500.0), modifiers: Modifiers::NONE }]);
        let drawn = settled(&mut test);
        assert!(!drawn.contains("Name 000"), "it is out of sight");
        test.frame(vec![key(Key::Enter)]);
        assert_eq!(test.app.current_artist, Some(1000));
    }

    #[test]
    fn the_narrow_library_shows_round_pictures() {
        // Board has square corners, and the artists are round there too.
        for is_board in [false, true] {
            let mut test = with_library();
            if is_board {
                test.pick(read(BOARD).unwrap_or_else(|problem| panic!("{problem}")));
                test.wait_for_fonts();
            }
            test.app.cfg.sidebar_expanded = false;
            test.app.home.clear();
            follows(&mut test, &[marlow()]);
            let drawn = settled(&mut test);
            assert!(!drawn.contains("Artists"), "covers alone");
            let nav = place(&test, "nav");
            let mut pictures: Vec<(Rect, u8)> = drawn.shapes.iter().filter_map(|clipped| match &clipped.shape {
                Shape::Rect(shape) if shape.rect.size() == vec2(46.0, 46.0) && nav.contains_rect(shape.rect) => Some((shape.rect, shape.corner_radius.nw)),
                _ => None,
            }).collect();
            pictures.sort_by(|a, b| a.0.top().total_cmp(&b.0.top()));
            let (last, others) = pictures.split_last().unwrap();
            assert!(last.1 == 23 && others.iter().all(|other| other.1 < 23), "board {is_board}: {pictures:?}");

            let at = last.0.center();
            test.click(at);
            assert_eq!(test.app.current_artist, Some(7), "board {is_board}");
            test.click(at);
            assert!(matches!(&test.app.pending[..], [(list, PlAction::Play)] if list.uuid == "artist:7"), "the second click plays it");
        }
    }

    #[test]
    fn offline_the_kept_artists_are_there() {
        let _cache = crate::cache::test_dir();
        crate::cache::write(SavedKind::Artist.cache_name(), &vec![at("2026-01-01", marlow().as_list())]);
        let mut test = TestApp::new(vec2(1440.0, 900.0));
        test.app.cfg.sidebar_expanded = true;
        test.app.home.clear();
        test.app.offline = true;
        test.app.playlists.clear();
        test.app.downloads.sign_in(5);
        test.app.downloads.keep(Collection { kind: "playlist".into(), id: "kept".into(), title: "On the disk".into(), cover: None, tracks: (1..=2).map(song).collect() });
        test.app.read_saved();
        let drawn = settled(&mut test);
        let tops = ["On the disk", "Artists", "Marlow"].map(|text| in_library(&drawn, text).top());
        assert!(tops.is_sorted_by(|a, b| a < b), "{tops:?}");
    }
}
