//! The queue as a new playlist.

use std::collections::HashSet;

use super::{App, Dialog};
use crate::model::Song;
use crate::net::Cmd;

impl App {
    pub(super) fn ask_to_save_queue(&mut self) {
        if self.offline {
            self.toast("You're offline: playlists can't be changed now".into());
            return;
        }
        self.dialog = Some(Dialog::SaveQueue { text: String::new() });
    }

    pub(super) fn save_queue(&mut self, title: String) {
        // each once: TIDAL skips the second, and the message counts what is sent
        let mut seen = HashSet::new();
        let songs = (0..self.queue.len()).filter_map(|place| self.song_at(place));
        let songs: Vec<Song> = songs.map(|(_, song)| Song::from(song)).filter(|song| seen.insert(song.id)).collect();
        // the room of a jam can empty it while the name is typed
        if songs.is_empty() {
            return;
        }
        self.send_change(Cmd::ImportCreate { title, songs });
        self.toast("Creating playlist…".into());
    }
}

#[cfg(test)]
mod tests {
    use eframe::egui::{vec2, Event, Rect};

    use crate::app::jam::tests::joins;
    use crate::app::pieces::tests::{flood, only, WINDOW};
    use crate::app::pieces::Drawer;
    use crate::app::test_app::{song, Drawn, TestApp};
    use crate::net::Cmd;
    use crate::theme::test_fonts::{largest, sized_boxes};
    use crate::ui::icons;

    fn settled(test: &mut TestApp) -> Drawn {
        for _ in 0..30 {
            test.frame(vec![]);
        }
        test.frame(vec![])
    }

    fn plays(test: &mut TestApp, ids: &[u64]) {
        test.step = 1.0 / 64.0;
        test.app.play_tracks(ids.iter().copied().map(song).collect(), 0, None);
    }

    /// The panel of Glass and the drawer of Flood.
    fn opens(ids: &[u64]) -> [TestApp; 2] {
        let mut glass = TestApp::new(WINDOW);
        glass.app.queue_open = true;
        plays(&mut glass, ids);
        let mut drawer = flood(WINDOW);
        plays(&mut drawer, ids);
        drawer.app.open_drawer(Drawer::Queue);
        [glass, drawer].map(|mut test| {
            settled(&mut test);
            while test.commands.try_recv().is_ok() {}
            test
        })
    }

    fn created(test: &mut TestApp) -> Vec<(String, Vec<u64>)> {
        std::iter::from_fn(|| test.commands.try_recv().ok()).filter_map(|cmd| if let Cmd::ImportCreate { title, songs } = cmd { Some((title, songs.iter().map(|song| song.id).collect())) } else { None }).collect()
    }

    fn message(test: &TestApp) -> &str {
        test.app.toast.as_ref().map_or("", |(text, _)| text)
    }

    /// Clicks "Save" at the head of the list and types a name.
    #[track_caller]
    fn asks(test: &mut TestApp, name: &str) {
        let save = only(&settled(test), "Save").center();
        test.click(save);
        assert!(settled(test).contains("Save queue as a playlist"));
        test.frame(vec![Event::Text(name.into())]);
    }

    fn confirms(test: &mut TestApp) {
        let save = settled(test).texts("Save").last().expect("the button of the dialog").center();
        test.click(save);
        settled(test);
    }

    #[test]
    fn the_whole_queue_is_saved_in_play_order() {
        for mut test in opens(&[1, 2, 2, 3, 4]) {
            test.app.cfg.shuffle = true;
            (test.app.shuffle_order, test.app.shuffle_pos, test.app.queue_index) = (vec![3, 0, 2, 4, 1], 2, 2);
            asks(&mut test, "  Evening mix ");
            assert_eq!(created(&mut test), [], "not before it has a name");
            test.app.queue_insert(song(9), false);
            confirms(&mut test);
            assert_eq!(created(&mut test), [("Evening mix".to_string(), vec![3, 1, 2, 4, 9])]);
            assert!(test.app.dialog.is_none());
            assert_eq!(message(&test), "Creating playlist…");
        }
    }

    #[test]
    fn the_last_song_of_a_queue_can_still_be_saved() {
        for mut test in opens(&[1, 2, 3]) {
            test.app.queue_jump(2);
            let drawn = settled(&mut test);
            assert!(!drawn.contains("Clear"), "nothing follows");
            asks(&mut test, "Evening mix");
            test.frame(vec![Event::Key { key: eframe::egui::Key::Enter, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() }]);
            assert_eq!(created(&mut test), [("Evening mix".to_string(), vec![1, 2, 3])]);
        }
    }

    #[test]
    fn a_playlist_without_a_name_is_not_saved() {
        let [mut test, _] = opens(&[1, 2, 3]);
        asks(&mut test, "   ");
        confirms(&mut test);
        assert_eq!(created(&mut test), []);
        assert!(test.app.dialog.is_some());
    }

    #[test]
    fn offline_it_says_why() {
        for mut test in opens(&[1, 2, 3]) {
            test.app.offline = true;
            let save = only(&settled(&mut test), "Save").center();
            test.click(save);
            assert!(test.app.dialog.is_none());
            assert_eq!(message(&test), "You're offline: playlists can't be changed now");
            assert_eq!(created(&mut test), []);
        }
    }

    #[test]
    fn there_is_nothing_to_save_in_an_empty_queue() {
        for mut test in opens(&[1]) {
            asks(&mut test, "Evening mix");
            test.app.queue.clear();
            test.app.current = None;
            confirms(&mut test);
            assert_eq!(created(&mut test), [], "it emptied while the name was typed");
            assert!(!settled(&mut test).contains("Save"));
        }
    }

    #[test]
    fn the_queue_of_a_jam_is_saved() {
        let mut test = TestApp::new(WINDOW);
        test.app.queue_open = true;
        test.app.cfg.shuffle = true;
        drop(joins(&mut test, &[1, 2, 3, 2], Some(2)));
        settled(&mut test);
        while test.commands.try_recv().is_ok() {}
        asks(&mut test, "Evening mix");
        confirms(&mut test);
        assert_eq!(created(&mut test), [("Evening mix".to_string(), vec![1, 2, 3])]);
        test.app.jam_tab = true;
        assert!(!settled(&mut test).contains("Save"), "the other tab is not the list");
    }

    /// Also in the narrow panel of Glass, between the tabs of a jam and with the widest letters.
    #[test]
    fn save_stays_clear_of_what_else_is_at_the_head() {
        for font in [None, Some(largest()), Some(sized_boxes(1000, 1200))] {
            for is_jam in [false, true] {
                for is_drawer in [false, true] {
                    let mut test = if is_drawer { flood(vec2(480.0, 300.0)) } else { TestApp::new(vec2(480.0, 300.0)) };
                    if let Some(font) = font.clone() {
                        test = test.in_font(font);
                    }
                    if is_jam {
                        drop(joins(&mut test, &[1, 2, 3], Some(1)));
                    } else {
                        plays(&mut test, &[1, 2, 3]);
                    }
                    if is_drawer {
                        test.app.open_drawer(Drawer::Queue);
                    } else {
                        test.app.queue_open = true;
                    }
                    let what = format!("font: {}, jam: {is_jam}, drawer: {is_drawer}", font.as_ref().map_or(0, Vec::len));
                    let drawn = settled(&mut test);
                    let save = only(&drawn, "Save");
                    let is_in_the_way = |other: &Rect| other.intersects(save);
                    let others = ["Queue", "Now playing", "Clear", icons::X].into_iter().flat_map(|text| drawn.texts(text)).chain(drawn.containing("Jam"));
                    assert_eq!(others.filter(is_in_the_way).collect::<Vec<_>>(), [], "{what}: {save:?}");
                    test.click(save.center());
                    assert!(test.app.dialog.is_some(), "{what}: {save:?}");
                }
            }
        }
    }
}
