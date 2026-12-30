//! Playlists of others, mixes and albums that are saved to the library.

use std::collections::HashSet;

use super::{App, LIKED_UUID};
use crate::model::{Playlist, Saved, SavedKind};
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
        if list.uuid == LIKED_UUID || list.uuid.starts_with("artist:") || self.is_by_user(list) {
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

    pub(super) fn set_saved(&mut self, list: Playlist, is_saved: bool) {
        // taking an own playlist out of the library would delete it
        if self.is_saved(&list).is_none() {
            return;
        }
        let entry = Saved { added: None, list };
        Saved::change(&mut self.saved, entry.clone(), is_saved);
        self.send_change(Cmd::SetSaved { entry: Box::new(entry), is_saved });
    }

    /// What was known at the end of the last session.
    pub(super) fn read_saved(&mut self) {
        self.saved = SavedKind::ALL.into_iter().filter_map(|kind| crate::cache::read::<Vec<Saved>>(kind.cache_name())).flatten().collect();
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
        }
        self.settle_saved();
    }

    /// Puts the lists in order, each once, without those that turn out to be the user's own.
    pub(super) fn settle_saved(&mut self) {
        let mut saved = std::mem::take(&mut self.saved);
        Saved::sort(&mut saved);
        // one can come on two pages if another is added while they are read
        let mut known = HashSet::new();
        saved.retain(|saved| !self.is_by_user(&saved.list) && known.insert(saved.list.uuid.clone()));
        self.saved = saved;
    }
}

#[cfg(test)]
mod tests {
    use eframe::egui::{vec2, Event, FontId, Key, Modifiers, MouseWheelUnit, PointerButton, Shape};

    use super::super::pieces::WallKind;
    use super::super::test_app::{song, Drawn, TestApp};
    use super::super::{PlAction, LIKED_UUID};
    use crate::download::store::Collection;
    use crate::model::{Playlist, PlaylistCreator, Saved, SavedKind};
    use crate::net::{Cmd, Ev};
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
        for list in [listed, not_listed_yet, by(LIKED_UUID, "Liked Songs", (None, "Alex")), by("artist:3", "Three", (None, "Three"))] {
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
        test.app.cfg.theme = crate::theme::files::FLOOD.into();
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
        test.app.cfg.theme = crate::theme::files::FLOOD.into();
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
}
